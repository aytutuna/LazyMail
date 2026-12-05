//! Against Dovecot and the SMTP sink from testdata/servers/start.sh. The tests are ignored
//! without them and run with `cargo test -- --include-ignored`.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use base64::{engine::general_purpose::STANDARD, Engine};
use common::{open, Events, Time};
use lazymail_accounts::Provider;
use lazymail_core::{
    AccountSetup, AccountStatus, AutomationStop, ConnectionSecurity, Core, CoreError, CoreEvent,
    FlagSet, MailAddress, MailView, OutboxStatus, OutgoingMessage, ProviderKind, SearchRequest,
    ServerConfig, SettingsSetup, SettingsState,
};
use lazymail_imap::{Connection, Credential, Server, Transport};
use lazymail_store::Flags;
use tempfile::TempDir;

// Every test uses the same mailbox, so they take turns.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

struct Servers {
    imap: (String, u16),
    smtp: (String, u16),
    sink: PathBuf,
    cert: Vec<u8>,
    _turn: MutexGuard<'static, ()>,
}

fn addr(var: &str) -> (String, u16) {
    let v = std::env::var(var).unwrap_or_else(|_| panic!("{var} is not set"));
    let (h, p) = v.rsplit_once(':').unwrap();
    (h.to_string(), p.parse().unwrap())
}

fn servers() -> Servers {
    let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let sink = PathBuf::from(std::env::var("LAZYMAIL_TEST_SMTP_DIR").expect("servers are not up"));
    // start.sh puts the certificate next to the sink's mail directory.
    let pem = std::fs::read_to_string(sink.parent().unwrap().join("cert.pem")).unwrap();
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let servers = Servers {
        imap: addr("LAZYMAIL_TEST_IMAP"),
        smtp: addr("LAZYMAIL_TEST_SMTP"),
        sink,
        cert: STANDARD.decode(b64).unwrap(),
        _turn: turn,
    };
    servers.wipe();
    servers
}

// The other tests expect the INBOX they find to be empty, so every test leaves it that way.
impl Drop for Servers {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl Servers {
    fn setup(&self) -> AccountSetup {
        AccountSetup {
            address: "alice@example.test".into(),
            name: "Alice".into(),
            provider: Some(ProviderKind::Other),
            password: Some("alice-pass".into()),
            server: Some(ServerConfig {
                imap_host: self.imap.0.clone(),
                imap_port: self.imap.1,
                imap_security: ConnectionSecurity::StartTls,
                smtp_host: self.smtp.0.clone(),
                smtp_port: self.smtp.1,
                smtp_security: ConnectionSecurity::StartTls,
                login_is_local_part: true,
            }),
            pinned_certificate: Some(self.cert.clone()),
            use_graph: false,
        }
    }

    /// Talks to Dovecot directly, outside the core, to set up what a test starts from.
    fn mailbox<T>(&self, work: impl AsyncFnOnce(&mut Connection) -> T) -> T {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let server = Server {
                host: self.imap.0.clone(),
                port: self.imap.1,
                transport: Transport::Plain,
                user: "alice".into(),
                provider: Provider::Other,
                gmail: false,
            };
            let tls = Arc::new(lazymail_accounts::tls_config());
            let mut conn = Connection::open(
                &server,
                &Credential::Password("alice-pass".into()),
                &tls,
                true,
            )
            .await
            .unwrap();
            let out = work(&mut conn).await;
            conn.logout().await;
            out
        })
    }

    fn deliver(&self, raw: String) {
        self.mailbox(async |c| {
            c.append_message("INBOX", raw.as_bytes(), Flags::default())
                .await
                .unwrap();
        });
    }

    /// Sends plain IMAP commands as the first test user and returns every reply line. Used to
    /// empty folders whatever their messages are, which the core's own calls refuse to do.
    fn raw(&self, commands: &[String]) -> Vec<String> {
        self.raw_as("alice", "alice-pass", commands)
    }

    fn raw_as(&self, user: &str, pass: &str, commands: &[String]) -> Vec<String> {
        use std::io::{BufRead, BufReader, Write};
        let stream = std::net::TcpStream::connect((self.imap.0.as_str(), self.imap.1)).unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream);
        let mut greeting = String::new();
        lines.read_line(&mut greeting).unwrap();
        let mut got = Vec::new();
        let login = format!("LOGIN {user} {pass}");
        for (i, c) in std::iter::once(&login).chain(commands).enumerate() {
            write!(out, "t{i} {c}\r\n").unwrap();
            loop {
                let mut l = String::new();
                assert!(
                    lines.read_line(&mut l).unwrap() > 0,
                    "the server closed the connection during t{i}"
                );
                let done = l.starts_with(&format!("t{i} "));
                got.push(l.trim_end().to_string());
                if done {
                    break;
                }
            }
        }
        got
    }

    /// Empties what the tests fill, and the settings folder, so the next device starts first.
    fn wipe(&self) {
        let mut commands = Vec::new();
        for folder in ["INBOX", "Sent", "Archive", lazymail_imap::SETTINGS_FOLDER] {
            commands.push(format!("SELECT \"{folder}\""));
            commands.push(r"STORE 1:* +FLAGS.SILENT (\Deleted)".to_string());
            commands.push("EXPUNGE".to_string());
        }
        self.raw(&commands);
        // The second user only ever has a settings folder.
        let folder = lazymail_imap::SETTINGS_FOLDER;
        self.raw_as(
            "bob",
            "bob-pass",
            &[
                format!("SELECT \"{folder}\""),
                r"STORE 1:* +FLAGS.SILENT (\Deleted)".to_string(),
                "EXPUNGE".to_string(),
            ],
        );
    }

    /// How many messages the settings folder holds, whoever wrote them.
    fn settings_folder_count(&self) -> usize {
        let folder = lazymail_imap::SETTINGS_FOLDER;
        let got = self.raw(&[format!("SELECT \"{folder}\"")]);
        got.iter()
            .find_map(|l| l.strip_suffix(" EXISTS")?.strip_prefix("* ")?.parse().ok())
            .unwrap()
    }

    /// The files the sink took, whole.
    fn sunk(&self) -> Vec<String> {
        std::fs::read_dir(&self.sink)
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect()
    }
}

fn token() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!("zq{ms}")
}

fn mail(subject: &str, body: &str) -> String {
    format!(
        "From: Ann <ann@example.com>\r\nTo: alice@example.test\r\nSubject: {subject}\r\n\
         Date: Tue, 03 Jan 2023 10:00:00 +0000\r\nMessage-ID: <{}@example.com>\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n",
        token()
    )
}

fn events_until(events: &Events, found: impl Fn(&CoreEvent) -> bool) -> Vec<CoreEvent> {
    let mut seen = Vec::new();
    for _ in 0..50 {
        seen.extend(events.taken());
        if seen.iter().any(&found) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    seen
}

#[test]
#[ignore]
fn first_download_search_flags_and_moves() {
    let s = servers();
    let t = token();
    s.deliver(mail(
        &format!("Quarterly {t}"),
        &format!("the budget is ready {t}"),
    ));
    s.deliver(mail(&format!("Lunch {t}"), &format!("pizza at noon {t}")));

    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let events = Events::default();
    core.set_listener(Some(Box::new(events.clone())));
    let account = core.add_account(s.setup()).unwrap().account;
    let id = account.id;

    let summary = core.sync_now(id.clone()).unwrap();
    assert!(summary.added >= 2, "{summary:?}");
    let seen = events_until(&events, |e| matches!(e, CoreEvent::FolderSynced { .. }));
    assert!(
        seen.iter().any(|e| matches!(e, CoreEvent::Progress { .. })),
        "{seen:?}"
    );

    let folders = core.folders(id.clone()).unwrap();
    let find = |name: &str| folders.iter().find(|f| f.name == name).unwrap().id;
    let inbox = find("INBOX");
    assert_eq!(
        folders
            .iter()
            .find(|f| f.id == inbox)
            .unwrap()
            .role
            .as_deref(),
        Some("inbox")
    );
    // The settings folder is mail like any other, except that its settings messages are not shown.
    let settings = core
        .search(
            id.clone(),
            SearchRequest {
                text: "do not delete".into(),
                ..SearchRequest::default()
            },
        )
        .unwrap();
    assert!(settings.is_empty(), "{settings:?}");

    let hits = core
        .search(
            id.clone(),
            SearchRequest {
                text: t.clone(),
                ..SearchRequest::default()
            },
        )
        .unwrap();
    assert_eq!(hits.len(), 2, "{hits:?}");
    let budget = hits
        .iter()
        .find(|h| h.subject.starts_with("Quarterly"))
        .unwrap();
    let detail = core.message(id.clone(), budget.id).unwrap();
    assert!(detail.body_text.unwrap().contains("the budget is ready"));
    assert!(!detail.summary.flags.seen);

    // The server is told, and still has the flag after another sync.
    core.set_flags(
        id.clone(),
        budget.id,
        FlagSet {
            seen: true,
            ..FlagSet::default()
        },
    )
    .unwrap();
    core.sync_now(id.clone()).unwrap();
    assert!(
        core.message(id.clone(), budget.id)
            .unwrap()
            .summary
            .flags
            .seen
    );

    let archive = find("Archive");
    core.move_message(id.clone(), budget.id, archive).unwrap();
    core.sync_now(id.clone()).unwrap();
    let in_archive = core
        .messages(id.clone(), MailView::Folder { id: archive }, 0, 50)
        .unwrap();
    assert!(in_archive.iter().any(|m| m.id == budget.id));
    let in_inbox = core.messages(id.clone(), MailView::Inbox, 0, 500).unwrap();
    assert!(in_inbox.iter().all(|m| m.id != budget.id));
    assert!(in_inbox.iter().any(|m| m.subject.starts_with("Lunch")));
}

#[test]
#[ignore]
fn mail_goes_out_through_the_outbox_and_a_copy_lands_in_sent() {
    let s = servers();
    let t = token();
    let dir = TempDir::new().unwrap();
    let time = Time::now();
    let core = open(dir.path(), "laptop", &time);
    let id = core.add_account(s.setup()).unwrap().account.id;
    core.sync_now(id.clone()).unwrap();

    let queued = core
        .send(
            id.clone(),
            OutgoingMessage {
                from: None,
                to: vec![MailAddress {
                    name: Some("Bob".into()),
                    email: "bob@example.test".into(),
                }],
                cc: vec![],
                bcc: vec![],
                subject: format!("Ping {t}"),
                text: Some(format!("see you {t}")),
                text_flowed: false,
                html: None,
                attachments: vec![],
                in_reply_to: None,
                references: vec![],
            },
        )
        .unwrap();
    assert_eq!(queued.status, OutboxStatus::Queued);

    let report = core.run_outbox(id.clone()).unwrap();
    assert_eq!(
        report.sent,
        1,
        "{report:?} {:?}",
        core.outbox(id.clone()).unwrap()
    );
    let delivered: Vec<_> = s
        .sunk()
        .into_iter()
        .filter(|f| f.contains(&format!("Message-ID: {}\r\n", queued.message_id)))
        .collect();
    assert_eq!(delivered.len(), 1);
    assert!(delivered[0].contains("X-Sink-From: <alice@example.test>"));
    assert!(delivered[0].contains("X-Sink-To: <bob@example.test>"));

    // The server does not file a Sent copy, so the app does once it has waited.
    let waiting = core.outbox(id.clone()).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].status, OutboxStatus::Sent);
    time.advance_secs(31);
    core.run_outbox(id.clone()).unwrap();
    assert!(core.outbox(id.clone()).unwrap().is_empty());

    core.sync_now(id.clone()).unwrap();
    let sent = core
        .folders(id.clone())
        .unwrap()
        .into_iter()
        .find(|f| f.role.as_deref() == Some("sent"))
        .unwrap();
    let copies = core
        .search(
            id.clone(),
            SearchRequest {
                text: t,
                folder_id: Some(sent.id),
                ..SearchRequest::default()
            },
        )
        .unwrap();
    assert_eq!(copies.len(), 1, "{copies:?}");
    assert!(copies[0].flags.seen);
}

/// Adds the shared mailbox to a core that is not the first device.
fn second_device(s: &Servers, dir: &TempDir, time: &Time, name: &str) -> (Core, String) {
    let core = open(dir.path(), name, time);
    let added = core.add_account(s.setup()).unwrap();
    assert_eq!(added.settings, Some(SettingsSetup::MustJoin));
    (core, added.account.id)
}

#[test]
#[ignore]
fn a_setting_reaches_a_second_device_after_it_joins_with_the_code() {
    let s = servers();
    let time = Time::now();

    let dir_a = TempDir::new().unwrap();
    let a = open(dir_a.path(), "laptop", &time);
    let added = a.add_account(s.setup()).unwrap();
    let Some(SettingsSetup::Created { recovery_code }) = added.settings else {
        panic!("{:?}", added.settings);
    };
    assert!(added.account.is_sync_account);
    assert_eq!(a.settings_state(), SettingsState::Ready);
    a.set_setting("theme".into(), "dark".into()).unwrap();

    let dir_b = TempDir::new().unwrap();
    let (b, _) = second_device(&s, &dir_b, &time, "phone");
    assert_eq!(b.settings_state(), SettingsState::NoKey);
    assert!(b.setting("theme".into()).is_err());

    // The new device asks, the laptop offers, and each shows a code for the other.
    b.request_join().unwrap();
    let request = a.join_requests().unwrap().pop().unwrap();
    assert_eq!(request.name, "phone");
    a.offer_join(request.nonce.clone()).unwrap();
    assert_eq!(a.join_code(request.nonce.clone()).unwrap(), None);
    let offer = b.join_offers().unwrap().pop().unwrap();
    assert_eq!(offer.name, "laptop");
    let shown_on_laptop = a.join_code(request.nonce.clone()).unwrap().unwrap();
    assert_eq!(offer.code, shown_on_laptop);

    let wrong = if shown_on_laptop == "0000" {
        "1111"
    } else {
        "0000"
    };
    assert!(b
        .finish_join(offer.device_id.clone(), wrong.into())
        .is_err());
    a.approve_join(request.nonce, offer.code.clone()).unwrap();
    b.finish_join(offer.device_id, shown_on_laptop).unwrap();

    assert_eq!(b.settings_state(), SettingsState::Ready);
    assert_eq!(b.setting("theme".into()).unwrap().as_deref(), Some("dark"));
    b.set_setting("theme".into(), "light".into()).unwrap();
    b.set_setting("font".into(), "serif".into()).unwrap();
    a.pull_settings().unwrap();
    assert_eq!(a.setting("theme".into()).unwrap().as_deref(), Some("light"));
    assert_eq!(a.settings().unwrap().len(), 2);
    assert_eq!(a.devices().unwrap().len(), 2);
    assert!(a.devices().unwrap().iter().any(|d| d.name == "phone"));

    // The key survives a restart, and the printed code opens it on a third device.
    drop(b);
    let b = open(dir_b.path(), "phone", &time);
    assert_eq!(b.settings_state(), SettingsState::Ready);
    assert_eq!(b.setting("font".into()).unwrap().as_deref(), Some("serif"));

    let dir_c = TempDir::new().unwrap();
    let (c, _) = second_device(&s, &dir_c, &time, "tablet");
    assert!(c
        .recover("0000-0000-0000-0000-0000-0000-0000-0000".into())
        .is_err());
    c.recover(recovery_code).unwrap();
    assert_eq!(c.setting("font".into()).unwrap().as_deref(), Some("serif"));

    // Removing the phone ends its key; the laptop and the tablet carry on.
    let keep: Vec<String> = a
        .devices()
        .unwrap()
        .into_iter()
        .filter(|d| d.name != "phone")
        .map(|d| d.id)
        .collect();
    let phone = a
        .devices()
        .unwrap()
        .into_iter()
        .find(|d| d.name == "phone")
        .unwrap();
    a.remove_device(phone.id, keep).unwrap();
    a.set_setting("after".into(), "removal".into()).unwrap();
    c.pull_settings().unwrap();
    assert_eq!(
        c.setting("after".into()).unwrap().as_deref(),
        Some("removal")
    );
}

#[test]
#[ignore]
fn the_lease_moves_to_another_device_when_the_main_computer_goes_quiet() {
    let s = servers();
    let time = Time::now();

    let dir_a = TempDir::new().unwrap();
    let a = open(dir_a.path(), "desktop", &time);
    a.add_account(s.setup()).unwrap();
    let dir_b = TempDir::new().unwrap();
    let (b, _) = second_device(&s, &dir_b, &time, "laptop");
    b.request_join().unwrap();
    let request = a.join_requests().unwrap().pop().unwrap();
    a.offer_join(request.nonce.clone()).unwrap();
    let offer = b.join_offers().unwrap().pop().unwrap();
    let shown = a.join_code(request.nonce.clone()).unwrap().unwrap();
    a.approve_join(request.nonce, offer.code).unwrap();
    b.finish_join(offer.device_id, shown).unwrap();

    let desktop = a
        .devices()
        .unwrap()
        .into_iter()
        .find(|d| d.is_this_device)
        .unwrap()
        .id;
    a.set_main_computer(Some(desktop.clone())).unwrap();
    assert_eq!(
        b.main_computer().unwrap().as_deref(),
        Some(desktop.as_str())
    );

    assert!(a.hold_lease().unwrap());
    assert!(!b.hold_lease().unwrap());
    assert_eq!(b.lease_holder().unwrap().as_deref(), Some(desktop.as_str()));

    // The desktop stops renewing; after the lease and its margin the laptop takes over.
    time.advance_secs(13 * 60);
    assert!(b.hold_lease().unwrap());

    // When the main computer is back it asks the holder to step aside and holds from its next call.
    assert!(!a.hold_lease().unwrap());
    assert!(!b.hold_lease().unwrap());
    assert!(a.hold_lease().unwrap());
    a.drop_lease().unwrap();
}

#[test]
#[ignore]
fn automation_runs_only_on_the_device_with_the_lease() {
    let s = servers();
    let time = Time::now();

    let dir_a = TempDir::new().unwrap();
    let a = open(dir_a.path(), "desktop", &time);
    let id_a = a.add_account(s.setup()).unwrap().account.id;
    let dir_b = TempDir::new().unwrap();
    let (b, id_b) = second_device(&s, &dir_b, &time, "laptop");
    b.request_join().unwrap();
    let request = a.join_requests().unwrap().pop().unwrap();
    a.offer_join(request.nonce.clone()).unwrap();
    let offer = b.join_offers().unwrap().pop().unwrap();
    let shown = a.join_code(request.nonce.clone()).unwrap().unwrap();
    a.approve_join(request.nonce, offer.code).unwrap();
    b.finish_join(offer.device_id, shown).unwrap();
    let desktop = a
        .devices()
        .unwrap()
        .into_iter()
        .find(|d| d.is_this_device)
        .unwrap()
        .id;
    a.set_main_computer(Some(desktop)).unwrap();

    let done = a.automation_pass(id_a).unwrap();
    assert_eq!(done.stopped, None);
    assert!(done.rules.is_some());
    let skipped = b.automation_pass(id_b.clone()).unwrap();
    assert_eq!(skipped.stopped, Some(AutomationStop::NotMainComputer));
    assert_eq!(skipped.rules, None);
    assert_eq!(skipped.model, None);
    // A pass that did not run does not hold the next one back.
    let again = b.automation_pass(id_b).unwrap();
    assert_eq!(again.stopped, Some(AutomationStop::NotMainComputer));
}

#[test]
#[ignore]
fn the_smtp_size_limit_comes_from_the_server() {
    let s = servers();
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let id = core.add_account(s.setup()).unwrap().account.id;
    // The sink in testdata/servers announces SIZE 10485760.
    assert_eq!(core.smtp_size_limit(id).unwrap(), Some(10_485_760));
}

#[test]
#[ignore]
fn background_sync_follows_the_inbox_and_empties_the_outbox() {
    let s = servers();
    let t = token();
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let events = Events::default();
    core.set_listener(Some(Box::new(events.clone())));
    let id = core.add_account(s.setup()).unwrap().account.id;
    core.start_sync();
    events_until(&events, |e| matches!(e, CoreEvent::FolderSynced { .. }));

    // New mail reaches the store without a call asking for it.
    s.deliver(mail(&format!("Arrived {t}"), "while syncing"));
    let search = || {
        core.search(
            id.clone(),
            SearchRequest {
                text: t.clone(),
                ..SearchRequest::default()
            },
        )
        .unwrap()
    };
    wait_for(|| !search().is_empty());

    let queued = core
        .send(
            id.clone(),
            OutgoingMessage {
                from: None,
                to: vec![MailAddress {
                    name: None,
                    email: "bob@example.test".into(),
                }],
                cc: vec![],
                bcc: vec![],
                subject: format!("Background {t}"),
                text: Some("hello".into()),
                text_flowed: false,
                html: None,
                attachments: vec![],
                in_reply_to: None,
                references: vec![],
            },
        )
        .unwrap();
    wait_for(|| {
        s.sunk()
            .iter()
            .any(|f| f.contains(&format!("Message-ID: {}\r\n", queued.message_id)))
    });
    core.stop_sync();
}

#[test]
#[ignore]
fn a_new_app_password_reaches_the_sync_that_is_running() {
    let s = servers();
    let t = token();
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let id = core.add_account(s.setup()).unwrap().account.id;

    // The old password stops working: the sync starts with it and turns the account red.
    assert!(core
        .set_app_password(id.clone(), "not-the-password".into())
        .is_err());
    core.start_sync();
    wait_for(|| matches!(core.accounts()[0].status, AccountStatus::NeedsSignIn { .. }));

    core.set_app_password(id.clone(), "alice-pass".into())
        .unwrap();
    assert_eq!(core.accounts()[0].status, AccountStatus::SignedIn);
    s.deliver(mail(&format!("Back {t}"), "after the new password"));
    wait_for(|| {
        !core
            .search(
                id.clone(),
                SearchRequest {
                    text: t.clone(),
                    ..SearchRequest::default()
                },
            )
            .unwrap()
            .is_empty()
    });
    assert_eq!(core.accounts()[0].status, AccountStatus::SignedIn);
    core.stop_sync();
}

#[test]
#[ignore]
fn the_certificate_a_server_shows_can_be_read_before_it_is_pinned() {
    let s = servers();
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let shown = core
        .server_certificate(s.imap.0.clone(), s.imap.1, ConnectionSecurity::StartTls)
        .unwrap();
    assert_eq!(shown.der, s.cert);
    assert_eq!(shown.sha256.len(), 32 * 3 - 1);
    assert!(core
        .server_certificate(s.imap.0.clone(), 1, ConnectionSecurity::StartTls)
        .is_err());
}

#[test]
#[ignore]
fn the_settings_follow_when_the_sync_account_goes() {
    let s = servers();
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let alice = core.add_account(s.setup()).unwrap().account.id;
    core.set_setting("theme".into(), "dark".into()).unwrap();
    let mut setup = s.setup();
    setup.address = "bob@example.test".into();
    setup.password = Some("bob-pass".into());
    let bob = core.add_account(setup).unwrap();
    assert_eq!(bob.settings, None);

    let moved = core.remove_account(alice).unwrap();
    assert!(
        matches!(moved, Some(SettingsSetup::Created { .. })),
        "{moved:?}"
    );
    let accounts = core.accounts();
    assert_eq!(accounts.len(), 1);
    assert!(accounts[0].is_sync_account);
    assert_eq!(core.settings_state(), SettingsState::Ready);
    assert_eq!(
        core.setting("theme".into()).unwrap().as_deref(),
        Some("dark")
    );
}

#[test]
#[ignore]
fn a_device_that_is_locked_out_of_a_used_folder_can_start_a_new_key() {
    let s = servers();
    // Someone with only the mailbox drops a message into an empty settings folder.
    s.mailbox(async |c| {
        let raw = "Subject: x
Message-ID: <junk@alazy.invalid>

junk
";
        c.append_blob(
            lazymail_imap::SETTINGS_FOLDER,
            raw.as_bytes(),
            "<junk@alazy.invalid>",
        )
        .await
        .unwrap();
    });
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let added = core.add_account(s.setup()).unwrap();
    assert_eq!(added.settings, Some(SettingsSetup::MustJoin));

    let warning = core.new_key_warning().unwrap();
    assert_eq!(warning.changes, 0);
    core.start_new_key().unwrap();
    assert_eq!(core.settings_state(), SettingsState::Ready);
    core.set_setting("theme".into(), "dark".into()).unwrap();
    core.set_reach(Some("192.168.1.5:52735".into()), None)
        .unwrap();
    let devices = core.devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].address.as_deref(), Some("192.168.1.5:52735"));
}

fn wait_for(done: impl Fn() -> bool) {
    for _ in 0..100 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("nothing happened within 10 seconds");
}

#[test]
#[ignore]
fn a_certificate_that_is_not_the_confirmed_one_is_refused() {
    let s = servers();
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let mut setup = s.setup();
    setup.pinned_certificate = Some(vec![1, 2, 3]);
    let err = core.add_account(setup).unwrap_err();
    assert!(matches!(err, CoreError::Network { .. }), "{err:?}");
    assert!(core.accounts().is_empty());

    let mut wrong_password = s.setup();
    wrong_password.password = Some("not-the-password".into());
    let err = core.add_account(wrong_password).unwrap_err();
    assert!(matches!(err, CoreError::SignIn { .. }), "{err:?}");
    assert!(core.accounts().is_empty());
}

// A person's own mail that ends up in the settings folder is not ours to remove, whatever
// happens to the keys around it.
#[test]
#[ignore]
fn mail_of_the_person_in_the_settings_folder_survives_key_changes() {
    let s = servers();
    let raw = "Subject: lunch\r\nMessage-ID: <mine@example.test>\r\n\r\nsee you at noon\r\n";
    s.mailbox(async |c| {
        c.append_blob(
            lazymail_imap::SETTINGS_FOLDER,
            raw.as_bytes(),
            "<mine@example.test>",
        )
        .await
        .unwrap();
    });
    let time = Time::now();
    let dir_a = TempDir::new().unwrap();
    let a = open(dir_a.path(), "laptop", &time);
    let added = a.add_account(s.setup()).unwrap();
    assert!(
        matches!(added.settings, Some(SettingsSetup::Created { .. })),
        "{:?}",
        added.settings
    );
    a.set_setting("theme".into(), "dark".into()).unwrap();
    assert!(s.settings_folder_count() > 1);

    let keep = a.devices().unwrap().into_iter().map(|d| d.id).collect();
    a.reissue_recovery(keep).unwrap();
    let mine = |s: &Servers| {
        s.mailbox(async |c| {
            c.find_by_message_id(lazymail_imap::SETTINGS_FOLDER, "mine@example.test")
                .await
                .unwrap()
                .len()
        })
    };
    assert_eq!(mine(&s), 1);
    assert_eq!(a.setting("theme".into()).unwrap().as_deref(), Some("dark"));

    let dir_b = TempDir::new().unwrap();
    let (b, _) = second_device(&s, &dir_b, &time, "phone");
    b.new_key_warning().unwrap();
    b.start_new_key().unwrap();
    assert_eq!(b.settings_state(), SettingsState::Ready);
    assert_eq!(mine(&s), 1);
}

fn bob_of(s: &Servers) -> AccountSetup {
    let mut setup = s.setup();
    setup.address = "bob@example.test".into();
    setup.password = Some("bob-pass".into());
    setup
}

#[test]
#[ignore]
fn setting_up_again_keeps_a_request_that_is_out() {
    let s = servers();
    let time = Time::now();
    let dir_a = TempDir::new().unwrap();
    let a = open(dir_a.path(), "laptop", &time);
    a.add_account(s.setup()).unwrap();
    let dir_b = TempDir::new().unwrap();
    let (b, _) = second_device(&s, &dir_b, &time, "phone");

    b.request_join().unwrap();
    assert_eq!(b.setup_settings(), SettingsSetup::MustJoin);

    let request = a.join_requests().unwrap().pop().unwrap();
    a.offer_join(request.nonce.clone()).unwrap();
    let offer = b.join_offers().unwrap().pop().unwrap();
    let code = a.join_code(request.nonce.clone()).unwrap().unwrap();
    a.approve_join(request.nonce, offer.code).unwrap();
    b.finish_join(offer.device_id, code).unwrap();
    assert_eq!(b.settings_state(), SettingsState::Ready);
}

// The old key is let go only once the new folder has a key of its own.
#[test]
#[ignore]
fn a_sync_account_that_cannot_take_over_leaves_the_old_key_alone() {
    let s = servers();
    let time = Time::now();
    let dir_c = TempDir::new().unwrap();
    let c = open(dir_c.path(), "desktop", &time);
    let first = c.add_account(bob_of(&s)).unwrap();
    assert!(matches!(
        first.settings,
        Some(SettingsSetup::Created { .. })
    ));

    let dir = TempDir::new().unwrap();
    let a = open(dir.path(), "laptop", &time);
    let alice = a.add_account(s.setup()).unwrap().account.id;
    a.set_setting("theme".into(), "dark".into()).unwrap();
    let bob = a.add_account(bob_of(&s)).unwrap().account.id;

    let moved = a.set_sync_account(bob).unwrap();
    assert_eq!(moved, SettingsSetup::MustJoin);
    let sync: Vec<String> = a
        .accounts()
        .into_iter()
        .filter(|i| i.is_sync_account)
        .map(|i| i.id)
        .collect();
    assert_eq!(sync, [alice]);
    assert_eq!(a.settings_state(), SettingsState::Ready);
    assert_eq!(a.setting("theme".into()).unwrap().as_deref(), Some("dark"));

    drop(a);
    let a = open(dir.path(), "laptop", &time);
    assert_eq!(a.settings_state(), SettingsState::Ready);
    assert_eq!(a.setting("theme".into()).unwrap().as_deref(), Some("dark"));
}

#[test]
#[ignore]
fn a_device_with_a_working_key_cannot_start_a_new_one() {
    let s = servers();
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    core.add_account(s.setup()).unwrap();
    core.set_setting("theme".into(), "dark".into()).unwrap();
    let before = s.settings_folder_count();
    assert!(core.new_key_warning().is_err());
    assert!(core.start_new_key().is_err());
    assert_eq!(s.settings_folder_count(), before);
    assert_eq!(core.settings_state(), SettingsState::Ready);
    assert_eq!(
        core.setting("theme".into()).unwrap().as_deref(),
        Some("dark")
    );
}

#[test]
#[ignore]
fn the_folder_set_and_the_protected_list_follow_the_account_to_another_computer() {
    let s = servers();
    let time = Time::now();
    let dir_a = TempDir::new().unwrap();
    let a = open(dir_a.path(), "laptop", &time);
    let id_a = a.add_account(s.setup()).unwrap().account.id;
    a.organize_add_folder(id_a.clone(), "Taxes".into()).unwrap();
    a.organize_protect(id_a.clone(), "Bank.Example".into())
        .unwrap();

    let dir_b = TempDir::new().unwrap();
    let (b, id_b) = second_device(&s, &dir_b, &time, "desktop");
    b.request_join().unwrap();
    let request = a.join_requests().unwrap().pop().unwrap();
    a.offer_join(request.nonce.clone()).unwrap();
    let offer = b.join_offers().unwrap().pop().unwrap();
    let code = a.join_code(request.nonce.clone()).unwrap().unwrap();
    a.approve_join(request.nonce, offer.code.clone()).unwrap();
    b.finish_join(offer.device_id, code).unwrap();

    // The second computer protects the same senders and sorts into the same folders.
    let seen = b.organize_settings(id_b.clone()).unwrap();
    assert!(seen.folders.contains(&"Taxes".to_string()), "{seen:?}");
    assert_eq!(seen.protected_add, ["bank.example"]);

    // A change made there reaches the first computer, and nothing made earlier is lost.
    time.advance_secs(5);
    b.organize_unprotect(id_b.clone(), "chase.com".into())
        .unwrap();
    let back = a.organize_settings(id_a.clone()).unwrap();
    assert_eq!(back.protected_remove, ["chase.com"]);
    assert_eq!(back.protected_add, ["bank.example"]);
    assert!(back.folders.contains(&"Taxes".to_string()));
}

fn reply_to(root: &str, from: &str, subject: &str, date: &str) -> String {
    format!(
        "From: {from}\r\nTo: alice@example.test\r\nSubject: Re: {subject}\r\nDate: {date}\r\n\
         Message-ID: <{}@example.com>\r\nIn-Reply-To: {root}\r\nReferences: {root}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nme too\r\n",
        token()
    )
}

/// A removes C; C notices on its next pull.
fn removed_device(s: &Servers, time: &Time) -> (Core, Core, TempDir, TempDir) {
    let dir_a = TempDir::new().unwrap();
    let a = open(dir_a.path(), "laptop", time);
    a.add_account(s.setup()).unwrap();
    a.set_setting("theme".into(), "dark".into()).unwrap();
    let dir_c = TempDir::new().unwrap();
    let (c, _) = second_device(s, &dir_c, time, "tablet");
    c.request_join().unwrap();
    let request = a.join_requests().unwrap().pop().unwrap();
    a.offer_join(request.nonce.clone()).unwrap();
    let offer = c.join_offers().unwrap().pop().unwrap();
    let code = a.join_code(request.nonce.clone()).unwrap().unwrap();
    a.approve_join(request.nonce, offer.code).unwrap();
    c.finish_join(offer.device_id, code).unwrap();
    c.set_setting("tablet.only".into(), "yes".into()).unwrap();
    a.pull_settings().unwrap();
    let devices = a.devices().unwrap();
    let gone = devices
        .iter()
        .find(|d| d.name == "tablet")
        .unwrap()
        .id
        .clone();
    let keep = devices
        .iter()
        .filter(|d| d.id != gone)
        .map(|d| d.id.clone())
        .collect();
    a.remove_device(gone, keep).unwrap();
    assert!(c.pull_settings().unwrap().needs_rejoin);
    assert_eq!(c.settings_state(), SettingsState::NeedsRejoin);
    (a, c, dir_a, dir_c)
}

#[test]
#[ignore]
fn views_conversations_and_cleaned_html_follow_what_the_server_holds() {
    let s = servers();
    let t = token();
    let root = format!("<root-{t}@example.com>");
    s.deliver(format!(
        "From: Ann <ann@example.com>\r\nTo: alice@example.test\r\nSubject: Plans {t}\r\n\
         Date: Tue, 03 Jan 2023 10:00:00 +0000\r\nMessage-ID: {root}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nshall we\r\n"
    ));
    s.deliver(reply_to(
        &root,
        "Bob <bob@example.com>",
        &format!("Plans {t}"),
        "Tue, 03 Jan 2023 11:00:00 +0000",
    ));
    s.deliver(format!(
        "From: News <news@example.org>\r\nTo: alice@example.test\r\nSubject: Newsletter {t}\r\n\
         Date: Tue, 03 Jan 2023 12:00:00 +0000\r\nMessage-ID: <news-{t}@example.org>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"b1\"\r\n\r\n\
         --b1\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Hello <a href=\"https://example.org/x\">the site</a></p>\
         <img src=\"cid:logo@example.org\"><img src=\"http://tracker.example/p.gif\">\
         <script>alert(1)</script>\r\n\
         --b1\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\
         Content-ID: <logo@example.org>\r\nContent-Disposition: inline; filename=\"logo.png\"\r\n\r\n\
         iVBORw0KGgo=\r\n--b1--\r\n"
    ));
    s.deliver(mail(&format!("Lunch {t}"), "pizza"));

    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    let id = core.add_account(s.setup()).unwrap().account.id;
    core.sync_now(id.clone()).unwrap();

    let views = core.views(id.clone()).unwrap();
    assert_eq!(views[0].view, MailView::Inbox);
    assert_eq!((views[0].total, views[0].unread), (4, 4));
    assert_eq!(
        views
            .iter()
            .filter(|v| v.name.eq_ignore_ascii_case("inbox"))
            .count(),
        1
    );

    let threads = core.threads(id.clone(), MailView::Inbox, 0, 0).unwrap();
    assert_eq!(threads.len(), 3, "{threads:?}");
    let order: Vec<_> = threads.iter().map(|t| t.newest.subject.clone()).collect();
    assert_eq!(
        order,
        [
            format!("Newsletter {t}"),
            format!("Re: Plans {t}"),
            format!("Lunch {t}")
        ]
    );
    let plans = threads
        .iter()
        .find(|t| t.newest.subject.starts_with("Re: Plans"))
        .unwrap();
    assert_eq!((plans.messages, plans.unread), (2, 2));
    let who: Vec<_> = plans.participants.iter().map(|p| p.addr.as_str()).collect();
    assert_eq!(who, ["ann@example.com", "bob@example.com"]);
    let whole = core.thread_messages(id.clone(), plans.thread_id).unwrap();
    assert_eq!(whole.len(), 2);
    assert!(whole[0].date < whole[1].date);

    core.set_flags(
        id.clone(),
        whole[0].id,
        FlagSet {
            seen: true,
            ..FlagSet::default()
        },
    )
    .unwrap();
    let views = core.views(id.clone()).unwrap();
    assert_eq!((views[0].total, views[0].unread), (4, 3));
    let threads = core.threads(id.clone(), MailView::Inbox, 0, 0).unwrap();
    let plans = threads.iter().find(|t| t.messages == 2).unwrap();
    assert_eq!(plans.unread, 1);
    let inbox = core
        .folders(id.clone())
        .unwrap()
        .into_iter()
        .find(|f| f.name == "INBOX")
        .unwrap();
    assert_eq!((inbox.total, inbox.unread), (4, 3));

    // The newsletter's inline image is fetched when its HTML is asked for.
    let news = core
        .search(
            id.clone(),
            SearchRequest {
                text: format!("Newsletter {t}"),
                ..SearchRequest::default()
            },
        )
        .unwrap()[0]
        .id;
    assert!(!core.message(id.clone(), news).unwrap().attachments[0].stored);
    let page = core.message_html(id.clone(), news, false, false).unwrap();
    let html = page.html.unwrap();
    assert!(
        html.contains("src=\"data:image/png;base64,iVBORw0KGgo=\""),
        "{html}"
    );
    assert!(
        !html.contains("script") && !html.contains("tracker.example"),
        "{html}"
    );
    assert_eq!(page.remote_images, 1);
    assert_eq!(page.links.len(), 1);
    assert_eq!(page.links[0].url, "https://example.org/x");
    assert_eq!(page.links[0].text, "the site");
    assert!(core.message(id, news).unwrap().attachments[0].stored);
}

#[test]
#[ignore]
fn a_removed_device_asks_to_join_again() {
    let s = servers();
    let time = Time::now();
    let (a, c, _da, dir_c) = removed_device(&s, &time);

    c.request_join().unwrap();
    assert_eq!(c.settings_state(), SettingsState::NoKey);
    let request = a.join_requests().unwrap().pop().unwrap();
    assert_eq!(request.name, "tablet");
    a.offer_join(request.nonce.clone()).unwrap();
    let offer = c.join_offers().unwrap().pop().unwrap();
    let shown = a.join_code(request.nonce.clone()).unwrap().unwrap();
    a.approve_join(request.nonce, offer.code).unwrap();
    c.finish_join(offer.device_id, shown).unwrap();

    assert_eq!(c.settings_state(), SettingsState::Ready);
    assert_eq!(c.setting("theme".into()).unwrap().as_deref(), Some("dark"));
    drop(c);
    let c = open(dir_c.path(), "tablet", &time);
    assert_eq!(c.settings_state(), SettingsState::Ready);
}

#[test]
#[ignore]
fn a_removed_device_with_nothing_else_starts_a_new_key() {
    let s = servers();
    let time = Time::now();
    let (_a, c, _da, _dc) = removed_device(&s, &time);

    let warning = c.new_key_warning().unwrap();
    assert!(!warning.devices.is_empty());
    let code = c.start_new_key().unwrap();
    assert!(!code.is_empty());
    assert_eq!(c.settings_state(), SettingsState::Ready);
    // The folder was emptied: the old key's devices are gone from it.
    assert_eq!(c.devices().unwrap().len(), 1);
}

#[test]
#[ignore]
fn a_removed_device_keeps_its_own_settings_through_a_restart_while_asking_again() {
    let s = servers();
    let time = Time::now();
    let (_a, c, _da, dir_c) = removed_device(&s, &time);

    c.request_join().unwrap();
    assert_eq!(c.settings_state(), SettingsState::NoKey);
    drop(c);

    let c = open(dir_c.path(), "tablet", &time);
    assert_eq!(c.settings_state(), SettingsState::NoKey);
    // Setting up again finds the folder in use and must not drop what was kept.
    assert_eq!(c.setup_settings(), SettingsSetup::MustJoin);
    let warning = c.new_key_warning().unwrap();
    assert!(!warning.devices.is_empty());
    c.start_new_key().unwrap();
    assert_eq!(c.settings_state(), SettingsState::Ready);
    assert_eq!(
        c.setting("tablet.only".into()).unwrap().as_deref(),
        Some("yes")
    );
}

#[test]
#[ignore]
fn the_settings_loop_tells_when_a_new_device_has_answered_an_offer() {
    let s = servers();
    let time = Time::now();
    let dir_a = TempDir::new().unwrap();
    let a = open(dir_a.path(), "laptop", &time);
    a.add_account(s.setup()).unwrap();
    let dir_b = TempDir::new().unwrap();
    let (b, _) = second_device(&s, &dir_b, &time, "phone");
    b.request_join().unwrap();
    let request = a.join_requests().unwrap().pop().unwrap();
    a.offer_join(request.nonce.clone()).unwrap();

    let events = Events::default();
    a.set_listener(Some(Box::new(events.clone())));
    a.start_sync();
    // The phone has not pulled the offer, so no code exists yet.
    let mut seen = events_until(&events, |e| matches!(e, CoreEvent::JoinRequested { .. }));
    assert!(!seen
        .iter()
        .any(|e| matches!(e, CoreEvent::JoinAnswered { .. })));

    // Pulling the offer writes the phone's answer; the laptop's next pass reports it.
    assert_eq!(b.join_offers().unwrap().len(), 1);
    for _ in 0..80 {
        seen.extend(events.taken());
        if seen
            .iter()
            .any(|e| matches!(e, CoreEvent::JoinAnswered { nonce } if *nonce == request.nonce))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
    a.stop_sync();
    assert!(seen
        .iter()
        .any(|e| matches!(e, CoreEvent::JoinAnswered { nonce } if *nonce == request.nonce)));
}
