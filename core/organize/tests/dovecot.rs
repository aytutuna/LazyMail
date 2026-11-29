//! Against Dovecot from testdata/servers/start.sh. Without its variables the tests return at
//! once; with them, run `cargo test -- --include-ignored` as for the other crates.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use common::*;
use lazymail_accounts::Provider;
use lazymail_imap::{Connection, Credential, Server, Transport};
use lazymail_organize::{Config, ImapMailbox, Organizer};
use lazymail_store::{Flags, NewMessage, Scope, Store, StoreKey, SyncState, TestWrapper};

struct Servers {
    imap: (String, u16),
    user: String,
    pass: String,
}

fn servers() -> Option<Servers> {
    let v = std::env::var("LAZYMAIL_TEST_IMAP").ok()?;
    let (host, port) = v.rsplit_once(':')?;
    Some(Servers {
        imap: (host.to_string(), port.parse().ok()?),
        user: std::env::var("LAZYMAIL_TEST_USER2").ok()?,
        pass: std::env::var("LAZYMAIL_TEST_PASS2").ok()?,
    })
}

// The tests share one mailbox and the server allows few sessions per user.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

impl Servers {
    async fn open(&self) -> Connection {
        let server = Server {
            host: self.imap.0.clone(),
            port: self.imap.1,
            transport: Transport::Plain,
            user: self.user.clone(),
            provider: Provider::Other,
            gmail: false,
        };
        Connection::open(
            &server,
            &Credential::Password(self.pass.clone()),
            &Arc::new(lazymail_accounts::tls_config()),
            true,
        )
        .await
        .unwrap()
    }

    /// Plain IMAP commands outside the core, as the same user.
    fn raw(&self, commands: &[String]) -> Vec<String> {
        let stream = std::net::TcpStream::connect((self.imap.0.as_str(), self.imap.1)).unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream);
        let mut greeting = String::new();
        lines.read_line(&mut greeting).unwrap();
        let login = format!("LOGIN {} {}", self.user, self.pass);
        let mut got = Vec::new();
        for (i, c) in std::iter::once(&login).chain(commands).enumerate() {
            write!(out, "t{i} {c}\r\n").unwrap();
            loop {
                let mut l = String::new();
                assert!(lines.read_line(&mut l).unwrap() > 0, "server closed");
                let l = l.trim_end().to_string();
                let done = l.starts_with(&format!("t{i} "));
                got.push(l);
                if done {
                    break;
                }
            }
        }
        got
    }
}

fn unique() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        .to_string()
}

fn mail(id: &str, from: &str, subject: &str) -> Vec<u8> {
    format!(
        "From: {from}\r\nTo: bob@example.test\r\nSubject: {subject}\r\n\
         Date: Tue, 03 Jan 2023 10:00:00 +0000\r\nMessage-ID: <{id}>\r\n\r\nHello, this is {subject}.\r\n"
    )
    .into_bytes()
}

struct Case {
    store: Mutex<Store>,
    _dir: tempfile::TempDir,
    source: String,
    source_id: i64,
    ids: Vec<(i64, String)>,
}

/// A source folder on the server with four unread messages, and the same rows in a store.
async fn case(servers: &Servers, conn: &mut Connection) -> Case {
    let tag = unique();
    let dir = tempfile::TempDir::new().unwrap();
    let store = Store::open(
        dir.path(),
        &StoreKey::generate(),
        Arc::new(TestWrapper::new()),
    )
    .unwrap();
    let source = format!("OrgSrc{tag}");
    conn.create_folder(&source).await.unwrap();
    let mut ids = Vec::new();
    let mut source_id = 0;
    let rows = [
        ("shop", "Your order 1"),
        ("shop", "Your order 2"),
        ("news", "Brief no. 1"),
        ("news", "Brief no. 2"),
    ];
    for (i, (who, subject)) in rows.iter().enumerate() {
        let mid = format!("org{tag}-{i}@test");
        let from = format!("{who}@sender.example");
        let placed = conn
            .append_message(&source, &mail(&mid, &from, subject), Flags::default())
            .await
            .unwrap()
            .expect("the server reports APPENDUID");
        if source_id == 0 {
            source_id = store.upsert_folder(&source, None).unwrap().id;
            store
                .set_sync_state(
                    source_id,
                    &SyncState {
                        uidvalidity: Some(placed.uidvalidity),
                        ..SyncState::default()
                    },
                )
                .unwrap();
        }
        store
            .insert_message(&NewMessage {
                folder_id: source_id,
                uid: Some(placed.uid),
                message_id: Some(mid.clone()),
                subject: subject.to_string(),
                from_addr: from,
                date: 1_700_000_000 + i as i64,
                body_text: Some(format!("Hello, this is {subject}.")),
                ..Default::default()
            })
            .unwrap();
        ids.push((
            store.find_by_uid(source_id, placed.uid).unwrap().unwrap(),
            mid,
        ));
    }
    let _ = servers;
    Case {
        store: Mutex::new(store),
        _dir: dir,
        source,
        source_id,
        ids,
    }
}

fn config(tag: &str) -> Config {
    Config {
        folders: vec![
            format!("Shop {tag}"),
            format!("News {tag}"),
            "Unsure".into(),
        ],
        ..Config::default()
    }
}

#[tokio::test]
async fn moves_labels_and_undo_work_on_a_real_server() {
    let Some(servers) = servers() else { return };
    let _turn = ONE_AT_A_TIME.lock().await;
    let mut conn = servers.open().await;
    let case = case(&servers, &mut conn).await;
    let tag = unique();
    let config = config(&tag);
    let (shop, news) = (config.folders[0].clone(), config.folders[1].clone());
    let o = Organizer::new(ACCOUNT, &case.store, config).unwrap();
    // Names that only this run uses, so a rerun finds no folder left from an earlier one.
    let (shop_name, news_name): (&'static str, &'static str) = (
        Box::leak(shop.clone().into_boxed_str()),
        Box::leak(news.clone().into_boxed_str()),
    );
    let engine = sorting(
        move |addr| {
            if addr.starts_with("shop") {
                (shop_name, false)
            } else {
                (news_name, false)
            }
        },
        |_| "Unsure",
    );
    let p = parts();
    let scope = Scope::Folders(vec![case.source_id]);
    o.look(&p.ai(&engine), &scope, 1, &stop(), &mut |_| {})
        .await
        .unwrap();
    let plan = o.plan(&scope).unwrap();
    assert_eq!(plan.items.len(), 4);

    // Labels first: IMAP keywords, and nothing has moved.
    let mut mb = ImapMailbox {
        conn: &mut conn,
        store: &case.store,
    };
    let labels = o
        .apply_labels(&mut mb, &plan, 2, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!((labels.labelled, labels.local), (4, false));
    let keyword = lazymail_organize::keyword_of(&shop);
    let found = servers.raw(&[
        format!("SELECT \"{}\"", case.source),
        format!("UID SEARCH KEYWORD {keyword}"),
    ]);
    let hits = found
        .iter()
        .find(|l| l.starts_with("* SEARCH"))
        .map_or(0, |l| l.split_whitespace().count() - 2);
    assert_eq!(hits, 2, "{found:?}");

    // Then the moves, which make the folders and keep mail unread.
    let run = o.queue_moves(&plan).unwrap().unwrap();
    let report = o
        .run_moves(&mut mb, run, 3, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!((report.moved, report.failed, report.pending), (4, 0, 0));
    for (id, mid) in &case.ids {
        let m = case.store.lock().unwrap().message(*id).unwrap().unwrap();
        let folder = case
            .store
            .lock()
            .unwrap()
            .folder(m.folder_id)
            .unwrap()
            .unwrap()
            .name;
        assert!(folder == shop || folder == news, "{folder}");
        assert!(!m.flags.seen);
        let on_server = mb.conn.find_by_message_id(&folder, mid).await.unwrap();
        assert_eq!(on_server.len(), 1);
        assert!(mb
            .conn
            .find_by_message_id(&case.source, mid)
            .await
            .unwrap()
            .is_empty());
    }

    // And everything back, by Message-ID and the new UID.
    let undone = o
        .undo_all(&mut mb, Some(run), 4, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!((undone.restored, undone.skipped.len()), (4, 0));
    for (id, mid) in &case.ids {
        let m = case.store.lock().unwrap().message(*id).unwrap().unwrap();
        assert_eq!(m.folder_id, case.source_id);
        assert_eq!(
            mb.conn
                .find_by_message_id(&case.source, mid)
                .await
                .unwrap()
                .len(),
            1
        );
    }
}
