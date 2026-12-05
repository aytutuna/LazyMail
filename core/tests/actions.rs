//! Trash, archive, delete for good, folders, labels and Undo through the facade, against Dovecot
//! and the SMTP sink from testdata/servers/start.sh. The tests are ignored without them and run
//! with `cargo test -- --include-ignored`.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use base64::{engine::general_purpose::STANDARD, Engine};
use common::{open, Time};
use lazymail_core::{
    AccountSetup, ActionKind, ConnectionSecurity, Core, CoreError, FolderHolds, MailView,
    ProviderKind, SearchRequest, ServerConfig, UndoResult,
};
use tempfile::TempDir;

// Every test uses the same mailbox, so they take turns.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Folders the tests make, deleted with the rest.
const MADE: [&str; 5] = [
    "ZNest/Renamed",
    "ZWork/Renamed",
    "ZNest",
    "ZProjects",
    "ZWork",
];

struct Servers {
    imap: (String, u16),
    smtp: (String, u16),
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
    let pem = std::fs::read_to_string(sink.parent().unwrap().join("cert.pem")).unwrap();
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let servers = Servers {
        imap: addr("LAZYMAIL_TEST_IMAP"),
        smtp: addr("LAZYMAIL_TEST_SMTP"),
        cert: STANDARD.decode(b64).unwrap(),
        _turn: turn,
    };
    servers.wipe();
    servers
}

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

    /// Sends plain IMAP commands as the first test user and returns every reply line.
    fn raw(&self, commands: &[String]) -> Vec<String> {
        let stream = std::net::TcpStream::connect((self.imap.0.as_str(), self.imap.1)).unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream);
        let mut greeting = String::new();
        lines.read_line(&mut greeting).unwrap();
        let mut got = Vec::new();
        let login = "LOGIN alice alice-pass".to_string();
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

    fn deliver(&self, raw: String) {
        let n = raw.len();
        let stream = std::net::TcpStream::connect((self.imap.0.as_str(), self.imap.1)).unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream);
        let mut line = String::new();
        lines.read_line(&mut line).unwrap();
        write!(out, "a LOGIN alice alice-pass\r\n").unwrap();
        loop {
            line.clear();
            lines.read_line(&mut line).unwrap();
            if line.starts_with("a ") {
                break;
            }
        }
        write!(out, "b APPEND \"INBOX\" {{{n}}}\r\n").unwrap();
        line.clear();
        lines.read_line(&mut line).unwrap();
        assert!(line.starts_with('+'), "{line}");
        write!(out, "{raw}\r\n").unwrap();
        loop {
            line.clear();
            lines.read_line(&mut line).unwrap();
            if line.starts_with("b ") {
                assert!(line.starts_with("b OK"), "{line}");
                break;
            }
        }
    }

    /// Empties what the tests fill and deletes the folders they make.
    fn wipe(&self) {
        let mut commands = Vec::new();
        for folder in MADE {
            commands.push(format!("DELETE \"{folder}\""));
        }
        commands.push("CREATE \"Archive\"".to_string());
        for folder in ["INBOX", "Sent", "Archive", "Trash"] {
            commands.push(format!("SELECT \"{folder}\""));
            commands.push(r"STORE 1:* +FLAGS.SILENT (\Deleted)".to_string());
            commands.push("EXPUNGE".to_string());
        }
        self.raw(&commands);
    }

    fn exists(&self, folder: &str) -> usize {
        let got = self.raw(&[format!("SELECT \"{folder}\"")]);
        got.iter()
            .find_map(|l| l.strip_suffix(" EXISTS")?.strip_prefix("* ")?.parse().ok())
            .unwrap_or_else(|| panic!("no folder {folder}: {got:?}"))
    }

    fn lists(&self, folder: &str) -> bool {
        self.raw(&["LIST \"\" \"*\"".to_string()])
            .iter()
            .any(|l| l.starts_with("* LIST") && l.trim_end_matches('"').ends_with(folder))
    }
}

fn token() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!("zq{ms}n{}", COUNT.fetch_add(1, Ordering::Relaxed))
}

fn mail(subject: &str) -> String {
    format!(
        "From: Ann <ann@example.com>\r\nTo: alice@example.test\r\nSubject: {subject}\r\n\
         Date: Tue, 03 Jan 2023 10:00:00 +0000\r\nMessage-ID: <{}@example.com>\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nbody of {subject}\r\n",
        token()
    )
}

/// An account that has downloaded the mailbox.
fn signed_in(s: &Servers, dir: &TempDir) -> (Core, String) {
    let core = open(dir.path(), "laptop", &Time::now());
    let id = core.add_account(s.setup()).unwrap().account.id;
    core.sync_now(id.clone()).unwrap();
    (core, id)
}

fn find(core: &Core, account: &str, word: &str) -> i64 {
    let hits = core
        .search(
            account.to_string(),
            SearchRequest {
                text: word.into(),
                ..SearchRequest::default()
            },
        )
        .unwrap();
    assert_eq!(hits.len(), 1, "{word}: {hits:?}");
    hits[0].id
}

fn folder_id(core: &Core, account: &str, name: &str) -> i64 {
    core.folders(account.to_string())
        .unwrap()
        .into_iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no folder {name}"))
        .id
}

fn holds(messages: u32, folders: u32) -> FolderHolds {
    FolderHolds { messages, folders }
}

fn everything() -> FolderHolds {
    holds(u32::MAX, u32::MAX)
}

fn invalid(e: Result<impl std::fmt::Debug, CoreError>) -> String {
    match e {
        Err(CoreError::Invalid { detail }) => detail,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
#[ignore]
fn a_nested_folder_is_made_and_renamed_by_its_full_path() {
    let s = servers();
    let dir = TempDir::new().unwrap();
    let (core, id) = signed_in(&s, &dir);

    core.create_folder(id.clone(), "ZNest".into()).unwrap();
    let inner = core
        .create_folder(id.clone(), "ZNest/Inner".into())
        .unwrap();
    assert_eq!(inner.name, "ZNest/Inner");
    core.rename_folder(id.clone(), inner.view.clone(), "ZNest/Renamed".into())
        .unwrap();
    assert!(s.lists("ZNest/Renamed") && !s.lists("ZNest/Inner"));
    let MailView::Folder { id: inner_id } = inner.view else {
        panic!("{inner:?}")
    };
    assert_eq!(folder_id(&core, &id, "ZNest/Renamed"), inner_id);

    // The folder inside follows its parent.
    let parent = folder_id(&core, &id, "ZNest");
    core.rename_folder(id.clone(), MailView::Folder { id: parent }, "ZWork".into())
        .unwrap();
    assert!(s.lists("ZWork/Renamed") && !s.lists("ZNest"));
    assert_eq!(folder_id(&core, &id, "ZWork/Renamed"), inner_id);
}

#[test]
#[ignore]
fn trash_keeps_the_mail_and_delete_forever_removes_it() {
    let s = servers();
    let t = token();
    s.deliver(mail(&format!("One {t}")));
    s.deliver(mail(&format!("Two {t}")));
    let dir = TempDir::new().unwrap();
    let (core, id) = signed_in(&s, &dir);
    let one = find(&core, &id, &format!("One {t}"));
    let two = find(&core, &id, &format!("Two {t}"));
    let trash = folder_id(&core, &id, "Trash");

    core.trash_message(id.clone(), one).unwrap();
    assert_eq!((s.exists("INBOX"), s.exists("Trash")), (1, 1));
    assert_eq!(
        core.message(id.clone(), one).unwrap().summary.folder_id,
        trash
    );
    // Still there after the server is read again.
    core.sync_now(id.clone()).unwrap();
    assert_eq!(
        core.message(id.clone(), one).unwrap().summary.folder_id,
        trash
    );
    let rows = core.action_undo_rows(id.clone()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].action, rows[0].message_id),
        (ActionKind::Trash, one)
    );
    assert!(invalid(core.trash_message(id.clone(), one)).contains("already"));

    assert_eq!(
        core.undo_last(id.clone()).unwrap(),
        Some(UndoResult::Restored)
    );
    assert_eq!((s.exists("INBOX"), s.exists("Trash")), (2, 0));
    assert_eq!(core.undo_last(id.clone()).unwrap(), None);

    // Delete for good, from the Inbox and from the Trash.
    core.delete_forever(id.clone(), one).unwrap();
    assert_eq!((s.exists("INBOX"), s.exists("Trash")), (1, 0));
    core.trash_message(id.clone(), two).unwrap();
    core.delete_forever(id.clone(), two).unwrap();
    assert_eq!((s.exists("INBOX"), s.exists("Trash")), (0, 0));
    assert!(matches!(
        core.message(id.clone(), one),
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.message(id, two),
        Err(CoreError::NotFound { .. })
    ));
}

/// A message in the conversation of `parent`.
fn reply(subject: &str, parent: &str, hour: u32) -> String {
    format!(
        "From: Ann <ann@example.com>\r\nTo: alice@example.test\r\nSubject: {subject}\r\n\
         Date: Tue, 03 Jan 2023 {hour}:00:00 +0000\r\nMessage-ID: <{}@example.com>\r\n\
         In-Reply-To: <{parent}>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\
         body of {subject}\r\n",
        token()
    )
}

#[test]
#[ignore]
fn a_conversation_with_one_message_in_the_trash_is_deleted_and_restored_by_that_message() {
    let s = servers();
    let t = token();
    let root_id = format!("{t}root@example.com");
    s.deliver(format!(
        "From: Ann <ann@example.com>\r\nTo: alice@example.test\r\nSubject: Root {t}\r\n\
         Date: Tue, 03 Jan 2023 10:00:00 +0000\r\nMessage-ID: <{root_id}>\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nbody of Root {t}\r\n"
    ));
    s.deliver(reply(&format!("First {t}"), &root_id, 11));
    s.deliver(reply(&format!("Second {t}"), &root_id, 12));
    let dir = TempDir::new().unwrap();
    let (core, id) = signed_in(&s, &dir);
    let root = find(&core, &id, &format!("Root {t}"));
    let first = find(&core, &id, &format!("First {t}"));
    let second = find(&core, &id, &format!("Second {t}"));
    let thread = core.message(id.clone(), root).unwrap().summary.thread_id;
    let inbox = folder_id(&core, &id, "INBOX");
    let trash = MailView::Folder {
        id: folder_id(&core, &id, "Trash"),
    };
    let ids = |view: MailView| -> Vec<i64> {
        core.view_thread_messages(id.clone(), view, thread)
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect()
    };
    assert_eq!(ids(MailView::Inbox), [root, first, second]);

    // The Trash lists the conversation by the one message in it, and so do its actions.
    core.trash_message(id.clone(), first).unwrap();
    assert_eq!(ids(trash.clone()), [first]);
    assert_eq!(ids(MailView::Inbox), [root, second]);
    core.move_message(id.clone(), first, inbox).unwrap();
    assert_eq!((s.exists("INBOX"), s.exists("Trash")), (3, 0));
    assert!(ids(trash.clone()).is_empty());

    core.trash_message(id.clone(), second).unwrap();
    for m in ids(trash.clone()) {
        core.delete_forever(id.clone(), m).unwrap();
    }
    assert_eq!((s.exists("INBOX"), s.exists("Trash")), (2, 0));
    assert_eq!(ids(MailView::Inbox), [root, first]);
}

#[test]
#[ignore]
fn archive_files_the_mail_and_undo_brings_it_back() {
    let s = servers();
    let t = token();
    s.deliver(mail(&format!("Keep {t}")));
    let dir = TempDir::new().unwrap();
    let (core, id) = signed_in(&s, &dir);
    let keep = find(&core, &id, &format!("Keep {t}"));

    // The server's Archive goes first, and the core makes it again when it is gone or finds it.
    s.raw(&["DELETE \"Archive\"".to_string()]);
    core.sync_now(id.clone()).unwrap();
    core.archive_message(id.clone(), keep).unwrap();
    assert_eq!((s.exists("INBOX"), s.exists("Archive")), (0, 1));
    let archive = core
        .folders(id.clone())
        .unwrap()
        .into_iter()
        .find(|f| f.role.as_deref() == Some("archive"))
        .unwrap();
    assert_eq!(
        core.message(id.clone(), keep).unwrap().summary.folder_id,
        archive.id
    );
    assert_eq!(
        core.action_undo_rows(id.clone()).unwrap()[0].action,
        ActionKind::Archive
    );

    assert_eq!(
        core.undo_last(id.clone()).unwrap(),
        Some(UndoResult::Restored)
    );
    assert_eq!((s.exists("INBOX"), s.exists("Archive")), (1, 0));
    assert!(core.action_undo_rows(id).unwrap().is_empty());
}

#[test]
#[ignore]
fn an_undo_leaves_a_message_alone_that_was_moved_again() {
    let s = servers();
    let t = token();
    s.deliver(mail(&format!("Moved {t}")));
    let dir = TempDir::new().unwrap();
    let (core, id) = signed_in(&s, &dir);
    let moved = find(&core, &id, &format!("Moved {t}"));
    let archive = folder_id(&core, &id, "Archive");
    let sent = folder_id(&core, &id, "Sent");

    core.move_message(id.clone(), moved, archive).unwrap();
    core.move_message(id.clone(), moved, sent).unwrap();
    let rows = core.action_undo_rows(id.clone()).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.action == ActionKind::Move));
    // The older entry no longer describes where the message is.
    assert!(matches!(
        core.action_undo(id.clone(), rows[1].entry_id).unwrap(),
        UndoResult::Skipped { .. }
    ));
    assert_eq!((s.exists("Sent"), s.exists("Archive")), (1, 0));
    assert_eq!(
        core.undo_last(id.clone()).unwrap(),
        Some(UndoResult::Restored)
    );
    assert_eq!((s.exists("Sent"), s.exists("Archive")), (0, 1));
    assert_eq!(core.undo_last(id).unwrap(), None);
}

#[test]
#[ignore]
fn folders_are_made_renamed_and_deleted_and_a_folder_with_mail_asks_first() {
    let s = servers();
    let t = token();
    s.deliver(mail(&format!("Filed {t}")));
    let dir = TempDir::new().unwrap();
    let (core, id) = signed_in(&s, &dir);
    let filed = find(&core, &id, &format!("Filed {t}"));

    let made = core.create_folder(id.clone(), "ZProjects".into()).unwrap();
    let MailView::Folder { id: made_id } = made.view else {
        panic!("{made:?}")
    };
    assert!(s.lists("ZProjects"));
    core.rename_folder(id.clone(), made.view.clone(), "ZWork".into())
        .unwrap();
    assert!(s.lists("ZWork") && !s.lists("ZProjects"));
    assert_eq!(folder_id(&core, &id, "ZWork"), made_id);

    // The special folders are not for renaming or deleting.
    let trash = folder_id(&core, &id, "Trash");
    for view in [MailView::Inbox, MailView::Folder { id: trash }] {
        invalid(core.rename_folder(id.clone(), view.clone(), "Elsewhere".into()));
        invalid(core.delete_folder(id.clone(), view, Some(everything())));
    }
    invalid(core.create_folder(id.clone(), " padded ".into()));

    // A folder holding only another folder asks too: some servers delete the whole subtree.
    let inner = core
        .create_folder(id.clone(), "ZWork/Inner".into())
        .unwrap();
    let asked = core
        .delete_folder(id.clone(), made.view.clone(), None)
        .unwrap();
    assert_eq!(asked, Some(holds(0, 1)));
    assert!(s.lists("ZWork/Inner"));
    // Mail only in the folder inside is counted and a stale answer is refused.
    let MailView::Folder { id: inner_id } = inner.view else {
        panic!("{inner:?}")
    };
    core.move_message(id.clone(), filed, inner_id).unwrap();
    let asked = core
        .delete_folder(id.clone(), made.view.clone(), None)
        .unwrap();
    assert_eq!(asked, Some(holds(1, 1)));
    let stale = core
        .delete_folder(id.clone(), made.view.clone(), Some(holds(0, 1)))
        .unwrap();
    assert_eq!(stale, Some(holds(1, 1)));
    assert!(s.lists("ZWork/Inner"));
    core.move_message(id.clone(), filed, folder_id(&core, &id, "INBOX"))
        .unwrap();
    // What the person saw is out of date: the server holds a folder they were not told about.
    let stale = core
        .delete_folder(id.clone(), made.view.clone(), Some(holds(0, 0)))
        .unwrap();
    assert_eq!(stale, Some(holds(0, 1)));
    assert!(s.lists("ZWork/Inner"));

    // Once confirmed, the folders inside go first and then the folder itself.
    let done = core
        .delete_folder(id.clone(), made.view.clone(), Some(holds(0, 1)))
        .unwrap();
    assert_eq!(done, None);
    assert!(!s.lists("ZWork") && !s.lists("ZWork/Inner"));
    assert!(core
        .folders(id.clone())
        .unwrap()
        .iter()
        .all(|f| !f.name.starts_with("ZWork")));
    let made = core.create_folder(id.clone(), "ZWork".into()).unwrap();
    let MailView::Folder { id: made_id } = made.view else {
        panic!("{made:?}")
    };

    core.move_message(id.clone(), filed, made_id).unwrap();
    let asked = core
        .delete_folder(id.clone(), made.view.clone(), None)
        .unwrap();
    assert_eq!(asked, Some(holds(1, 0)));
    assert!(s.lists("ZWork"));
    let stale = core
        .delete_folder(id.clone(), made.view.clone(), Some(holds(0, 0)))
        .unwrap();
    assert_eq!(stale, Some(holds(1, 0)));
    assert!(s.lists("ZWork"));
    core.delete_folder(id.clone(), made.view, Some(holds(1, 0)))
        .unwrap();
    assert!(!s.lists("ZWork"));
    assert!(core
        .folders(id.clone())
        .unwrap()
        .iter()
        .all(|f| f.name != "ZWork"));
    assert!(matches!(
        core.message(id, filed),
        Err(CoreError::NotFound { .. })
    ));
}

#[test]
#[ignore]
fn only_the_trash_and_junk_can_be_emptied_and_only_after_a_yes() {
    let s = servers();
    let t = token();
    s.deliver(mail(&format!("A {t}")));
    s.deliver(mail(&format!("B {t}")));
    let dir = TempDir::new().unwrap();
    let (core, id) = signed_in(&s, &dir);
    let a = find(&core, &id, &format!("A {t}"));
    let b = find(&core, &id, &format!("B {t}"));
    core.trash_message(id.clone(), a).unwrap();
    core.trash_message(id.clone(), b).unwrap();
    let trash = folder_id(&core, &id, "Trash");

    let asked = invalid(core.empty_folder(id.clone(), trash, false));
    assert!(asked.contains("2 messages"), "{asked}");
    assert_eq!(s.exists("Trash"), 2);
    invalid(core.empty_folder(id.clone(), folder_id(&core, &id, "INBOX"), true));

    assert_eq!(core.empty_folder(id.clone(), trash, true).unwrap(), 2);
    assert_eq!(s.exists("Trash"), 0);
    assert!(matches!(
        core.message(id.clone(), a),
        Err(CoreError::NotFound { .. })
    ));
    // Nothing left, so nothing to confirm.
    assert_eq!(core.empty_folder(id, trash, false).unwrap(), 0);
}

#[test]
#[ignore]
fn a_label_goes_on_a_message_and_comes_off() {
    let s = servers();
    let t = token();
    s.deliver(mail(&format!("Tagged {t}")));
    let dir = TempDir::new().unwrap();
    let (core, id) = signed_in(&s, &dir);
    let tagged = find(&core, &id, &format!("Tagged {t}"));

    core.edit_label(id.clone(), tagged, "Zlabel".into(), true)
        .unwrap();
    assert!(core
        .message(id.clone(), tagged)
        .unwrap()
        .labels
        .contains(&"Zlabel".to_string()));
    core.edit_label(id.clone(), tagged, "Zlabel".into(), false)
        .unwrap();
    assert!(core.message(id.clone(), tagged).unwrap().labels.is_empty());
    invalid(core.edit_label(id, tagged, "\\Inbox".into(), false));
}
