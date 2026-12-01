//! What the person does to mail on Gmail, played from a script written from Gmail's public
//! documentation, the settings messages the actions must leave alone, and Undo on an account
//! with no mail server.

use std::sync::{Arc, Mutex};

use lazymail_accounts::{Account, Provider};
use lazymail_imap::{Connection, Credential, Imap, Server, Transport, Update};
use lazymail_store::{NewMessage, StoreKey, TestWrapper};
use lazymail_sync::system_clock;
use lazymail_testserver::{ReplayServer, Transcript};
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::callbacks::{TokenFailure, TokenProvider, TokenResource};
use crate::{Core, DevKey};

const CAPS: &str = "IMAP4rev1 UNSELECT IDLE NAMESPACE ID CHILDREN X-GM-EXT-1 UIDPLUS \
                    ENABLE MOVE CONDSTORE ESEARCH LIST-EXTENDED SPECIAL-USE";

fn login() -> String {
    format!(
        "S: * OK server ready\n\
         C: <tag> LOGIN \"u\" \"pw\"\n\
         S: <tag> OK [CAPABILITY {CAPS}] u authenticated (Success)\n\
         C: <tag> CAPABILITY\n\
         S: * CAPABILITY {CAPS}\n\
         S: <tag> OK Success\n"
    )
}

fn select(name: &str, validity: u32) -> String {
    select_n(name, validity, 1)
}

fn select_n(name: &str, validity: u32, exists: u32) -> String {
    format!(
        "C: <tag> SELECT \"{name}\" (CONDSTORE)\n\
         S: * {exists} EXISTS\n\
         S: * OK [UIDVALIDITY {validity}] UIDs valid.\n\
         S: * OK [UIDNEXT 60] Predicted next UID.\n\
         S: * OK [HIGHESTMODSEQ 10] Highest\n\
         S: <tag> OK [READ-WRITE] {name} selected. (Success)\n"
    )
}

fn store() -> (tempfile::TempDir, Arc<Mutex<Store>>) {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(
        dir.path(),
        &StoreKey::generate(),
        Arc::new(TestWrapper::new()),
    )
    .unwrap();
    (dir, Arc::new(Mutex::new(s)))
}

async fn connect(replay: &ReplayServer) -> Connection {
    let server = Server {
        host: "127.0.0.1".into(),
        port: replay.addr().port(),
        transport: Transport::Plain,
        user: "u".into(),
        provider: Provider::Gmail,
        gmail: true,
    };
    let tls = Arc::new(lazymail_accounts::tls_config());
    Connection::open(&server, &Credential::Password("pw".into()), &tls, true)
        .await
        .unwrap()
}

/// A Gmail message that sits in All Mail with these labels, and the Trash folder.
fn message(store: &Mutex<Store>, labels: &[&str]) -> (i64, i64, i64) {
    let s = store.lock().unwrap();
    let all = s.upsert_folder("[Gmail]/All Mail", Some("all")).unwrap();
    let trash = s.upsert_folder("[Gmail]/Trash", Some("trash")).unwrap();
    let id = s
        .insert_message(&NewMessage {
            folder_id: all.id,
            uid: Some(38),
            subject: "old".into(),
            message_id: Some("g1@example.com".into()),
            gm_msgid: Some(77),
            labels: labels.iter().map(|l| l.to_string()).collect(),
            body_text: Some("hello".into()),
            ..Default::default()
        })
        .unwrap();
    (id, all.id, trash.id)
}

fn wrap(store: &Mutex<Store>, entry: &Entry) -> UndoEntry {
    let id = store
        .lock()
        .unwrap()
        .push_undo(KIND, &serde_json::to_vec(entry).unwrap(), 100)
        .unwrap();
    store.lock().unwrap().undo_entry(id, 101).unwrap().unwrap()
}

/// What `Shared::action_undo` makes of a stored entry before it asks `revert_action`.
fn inner(outer: &UndoEntry) -> (UndoEntry, Entry) {
    let action: Entry = serde_json::from_slice(&outer.payload).unwrap();
    let inner = UndoEntry {
        id: outer.id,
        kind: action.kind.clone(),
        payload: serde_json::to_vec(&action.payload).unwrap(),
        created: outer.created,
        expires: outer.expires,
    };
    (inner, action)
}

#[tokio::test]
async fn undoing_a_gmail_trash_moves_the_message_back_and_gives_it_its_labels_again() {
    let script = format!(
        "{}{}C: <tag> UID MOVE 38 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 38 41] Moved\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> UID MOVE 41 \"[Gmail]/All Mail\"\n\
         S: * OK [COPYUID 5 41 50] Moved\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> UID STORE 50 +X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK Success\n\
         C: <tag> UID STORE 50 +X-GM-LABELS (\"Receipts\")\n\
         S: <tag> OK Success\n",
        login(),
        select("[Gmail]/All Mail", 5),
        select("[Gmail]/Trash", 9),
        select("[Gmail]/All Mail", 5),
    );
    let replay = ReplayServer::start(Transcript::parse(&script).unwrap()).unwrap();
    let mut conn = connect(&replay).await;
    let (_dir, store) = store();
    let (id, all, trash) = message(&store, &["\\Inbox", "Receipts"]);

    // What `move_with_undo` does for Gmail's Trash.
    let (_, undo) = conn.move_unrecorded(&store, id, trash).await.unwrap();
    store.lock().unwrap().set_labels(id, &[]).unwrap();
    let outer = wrap(
        &store,
        &Entry {
            what: ActionKind::Trash,
            message_id: id,
            kind: UNDO_IMAP_MOVE.into(),
            payload: serde_json::to_value(undo).unwrap(),
            labels: vec!["\\Inbox".into(), "Receipts".into()],
        },
    );

    let (entry, action) = inner(&outer);
    let mut ops = ImapOps {
        conn: &mut conn,
        store: &store,
    };
    let done = revert_action(&store, &mut ops, &entry, id, &action.labels, 102)
        .await
        .unwrap();
    assert_eq!(done, Reverted::Restored);
    let s = store.lock().unwrap();
    let m = s.message(id).unwrap().unwrap();
    assert_eq!((m.folder_id, m.uid), (all, Some(50)));
    assert!(m.labels.contains(&"\\Inbox".to_string()));
    assert!(m.labels.contains(&"Receipts".to_string()));
    // The wrapped entry is used up.
    assert!(s.undo_entries(102).unwrap().is_empty());
    drop(s);
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn undoing_a_gmail_archive_puts_the_inbox_label_back() {
    let script = format!(
        "{}{}C: <tag> UID STORE 38 +X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK Success\n",
        login(),
        select("[Gmail]/All Mail", 5),
    );
    let replay = ReplayServer::start(Transcript::parse(&script).unwrap()).unwrap();
    let mut conn = connect(&replay).await;
    let (_dir, store) = store();
    let (id, _, _) = message(&store, &["Receipts"]);
    let outer = wrap(
        &store,
        &Entry {
            what: ActionKind::Archive,
            message_id: id,
            kind: UNDO_GMAIL_MOVE.into(),
            payload: serde_json::to_value(GmailMoveUndo {
                message_id: id,
                label: None,
            })
            .unwrap(),
            labels: Vec::new(),
        },
    );

    let (entry, action) = inner(&outer);
    let mut ops = ImapOps {
        conn: &mut conn,
        store: &store,
    };
    let done = revert_action(&store, &mut ops, &entry, id, &action.labels, 102)
        .await
        .unwrap();
    assert_eq!(done, Reverted::Restored);
    assert!(store
        .lock()
        .unwrap()
        .labels(id)
        .unwrap()
        .contains(&"\\Inbox".to_string()));
    drop(conn);
    replay.finish().unwrap();
}

#[test]
fn an_account_without_a_server_puts_a_move_back_unless_the_message_moved_again() {
    let (_dir, store) = store();
    let (id, all, trash) = message(&store, &[]);
    let entry = |from, to| UndoEntry {
        id: store.lock().unwrap().push_undo(KIND, b"{}", 100).unwrap(),
        kind: UNDO_GRAPH_MOVE.into(),
        payload: serde_json::to_vec(&GraphMoveUndo {
            message_id: id,
            from_folder: from,
            to_folder: to,
        })
        .unwrap(),
        created: 100,
        expires: 100 + 86_400,
    };

    store.lock().unwrap().move_message(id, trash, None).unwrap();
    let moved_to_trash = entry(all, trash);
    let done = local_revert(&store, &moved_to_trash, 101).unwrap();
    assert_eq!(done, Reverted::Restored);
    assert_eq!(
        store
            .lock()
            .unwrap()
            .message(id)
            .unwrap()
            .unwrap()
            .folder_id,
        all
    );

    // The message is in All Mail now, not where this entry says it went.
    let stale = entry(all, trash);
    let done = local_revert(&store, &stale, 101).unwrap();
    assert!(matches!(done, Reverted::Skipped(_)), "{done:?}");
    assert_eq!(
        store
            .lock()
            .unwrap()
            .message(id)
            .unwrap()
            .unwrap()
            .folder_id,
        all
    );
    assert!(store.lock().unwrap().undo_entries(101).unwrap().is_empty());
}

struct NoTokens;

impl TokenProvider for NoTokens {
    fn access_token(&self, _: String, _: String, _: TokenResource) -> Result<String, TokenFailure> {
        Err(TokenFailure::InteractionRequired)
    }
}

/// A core with one Gmail account whose mail server is a script, played to one connection.
struct Rig {
    _dir: tempfile::TempDir,
    core: Core,
    acc: Arc<AccountRt>,
    _updates: Vec<UnboundedReceiver<Update>>,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let core = Core::with_clock(
        &dir.path().join("data"),
        "test",
        Box::new(DevKey::open(dir.path().join("dev.key")).unwrap()),
        Box::new(NoTokens),
        system_clock(),
    )
    .unwrap();
    let account_dir = core.shared.dir.join("accounts").join("g1");
    std::fs::create_dir_all(&account_dir).unwrap();
    let acc = core
        .shared
        .make_account(
            &account_dir,
            Account::new("g1", Provider::Gmail, "me@gmail.example", "Me"),
            Some("pw".into()),
            None,
        )
        .unwrap();
    core.shared.accounts.lock().unwrap().push(acc.clone());
    Rig {
        _dir: dir,
        core,
        acc,
        _updates: Vec::new(),
    }
}

impl Rig {
    /// The next mail server call goes to this script.
    fn play(&mut self, script: &str) -> ReplayServer {
        let replay = ReplayServer::start(Transcript::parse(script).unwrap()).unwrap();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut imap = Imap::new(
            self.acc.account.clone(),
            self.acc.password(),
            Arc::new(self.core.shared.tokens.clone()),
            self.acc.store.clone(),
            self.acc.signin.clone(),
            tx,
        )
        .unwrap()
        .verified();
        imap.server = Server {
            host: "127.0.0.1".into(),
            port: replay.addr().port(),
            transport: Transport::Plain,
            user: "u".into(),
            provider: Provider::Gmail,
            gmail: true,
        };
        *self.acc.imap.lock().unwrap() = Some(Arc::new(imap));
        self._updates.push(rx);
        replay
    }

    fn entries(&self) -> Vec<Entry> {
        let now = self.core.shared.now();
        let rows = self.acc.store.lock().unwrap().undo_entries(now).unwrap();
        rows.iter()
            .filter(|e| e.kind == KIND)
            .map(|e| serde_json::from_slice(&e.payload).unwrap())
            .collect()
    }

    fn labels(&self, id: i64) -> Vec<String> {
        self.acc.store.lock().unwrap().labels(id).unwrap()
    }
}

const LOGOUT: &str = "C: <tag> LOGOUT\nS: * BYE bye\nS: <tag> OK Logout completed\n";

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn refused<T: std::fmt::Debug>(e: std::result::Result<T, CoreError>) -> String {
    match e {
        Err(CoreError::Invalid { detail }) => detail,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_gmail_trash_remembers_the_labels_and_undo_gives_them_back() {
    let mut r = rig();
    let (id, all, trash) = message(&r.acc.store, &["\\Inbox", "Receipts", "\\Important"]);

    let replay = r.play(&format!(
        "{}{}C: <tag> UID MOVE 38 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 38 41] Moved\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    r.core.trash_message("g1".into(), id).unwrap();
    replay.finish().unwrap();

    let entries = r.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].what, ActionKind::Trash);
    assert_eq!(entries[0].kind, UNDO_IMAP_MOVE);
    // Gmail's own system labels are not given back, the Inbox and the person's labels are.
    assert_eq!(
        sorted(entries[0].labels.clone()),
        vec!["Receipts".to_string(), "\\Inbox".to_string()]
    );
    let m = r.acc.store.lock().unwrap().message(id).unwrap().unwrap();
    assert_eq!((m.folder_id, m.uid), (trash, Some(41)));

    let replay = r.play(&format!(
        "{}{}C: <tag> UID MOVE 41 \"[Gmail]/All Mail\"\n\
         S: * OK [COPYUID 5 41 50] Moved\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> UID STORE 50 +X-GM-LABELS (\"Receipts\")\n\
         S: <tag> OK Success\n\
         C: <tag> UID STORE 50 +X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/Trash", 9),
        select("[Gmail]/All Mail", 5),
    ));
    assert_eq!(
        r.core.undo_last("g1".into()).unwrap(),
        Some(UndoResult::Restored)
    );
    replay.finish().unwrap();
    let m = r.acc.store.lock().unwrap().message(id).unwrap().unwrap();
    assert_eq!((m.folder_id, m.uid), (all, Some(50)));
    let labels = r.labels(id);
    assert!(labels.contains(&"\\Inbox".to_string()) && labels.contains(&"Receipts".to_string()));
    assert!(r.entries().is_empty());
}

#[test]
fn a_gmail_archive_takes_the_inbox_label_off_and_undo_puts_it_back() {
    let mut r = rig();
    let (id, _, _) = message(&r.acc.store, &["\\Inbox", "Receipts"]);

    let replay = r.play(&format!(
        "{}{}C: <tag> UID STORE 38 -X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    r.core.archive_message("g1".into(), id).unwrap();
    replay.finish().unwrap();
    assert_eq!(r.labels(id), vec!["Receipts".to_string()]);
    let entries = r.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].what, ActionKind::Archive);
    assert_eq!(entries[0].kind, UNDO_GMAIL_MOVE);

    // Out of the Inbox already: refused before the server is asked.
    let e = refused(r.core.archive_message("g1".into(), id));
    assert!(e.contains("Inbox"), "{e}");

    let replay = r.play(&format!(
        "{}{}C: <tag> UID STORE 38 +X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    assert_eq!(
        r.core.undo_last("g1".into()).unwrap(),
        Some(UndoResult::Restored)
    );
    replay.finish().unwrap();
    assert!(r.labels(id).contains(&"\\Inbox".to_string()));
}

#[test]
fn emptying_a_gmail_folder_asks_about_what_the_server_holds() {
    let mut r = rig();
    // The store has downloaded one of the two messages the server holds.
    let (id, _, trash) = message(&r.acc.store, &[]);
    r.acc
        .store
        .lock()
        .unwrap()
        .move_message(id, trash, Some(41))
        .unwrap();

    let replay = r.play(&format!(
        "{}{}{LOGOUT}",
        login(),
        select_n("[Gmail]/Trash", 9, 2),
    ));
    let e = refused(r.core.empty_folder("g1".into(), trash, false));
    assert!(e.contains("2 messages"), "{e}");
    replay.finish().unwrap();

    let replay = r.play(&format!(
        "{}{}{}C: <tag> STORE 1:* +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> EXPUNGE\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select_n("[Gmail]/Trash", 9, 2),
        select_n("[Gmail]/Trash", 9, 2),
    ));
    assert_eq!(r.core.empty_folder("g1".into(), trash, true).unwrap(), 1);
    replay.finish().unwrap();
    let left = r
        .acc
        .store
        .lock()
        .unwrap()
        .folder_message_ids(trash)
        .unwrap();
    assert!(left.is_empty());
}

#[test]
fn deleting_a_gmail_label_says_the_mail_stays() {
    let mut r = rig();
    let replay = r.play(&format!(
        "{}{}{LOGOUT}",
        login(),
        select_n("Receipts", 4, 3),
    ));
    let e = refused(r.core.delete_folder(
        "g1".into(),
        MailView::Label {
            name: "Receipts".into(),
        },
        false,
    ));
    assert!(
        e.contains("3 messages") && e.contains("the mail stays"),
        "{e}"
    );
    replay.finish().unwrap();
}

#[test]
fn a_gmail_label_goes_on_through_the_server_and_the_store() {
    let mut r = rig();
    let (id, _, _) = message(&r.acc.store, &[]);
    let replay = r.play(&format!(
        "{}{}C: <tag> UID STORE 38 +X-GM-LABELS (\"Receipts\")\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    r.core
        .edit_label("g1".into(), id, "Receipts".into(), true)
        .unwrap();
    replay.finish().unwrap();
    assert_eq!(r.labels(id), vec!["Receipts".to_string()]);
}

/// A message of Alazy's own settings, as the sync leaves it in the store.
fn settings_message(store: &Mutex<Store>, folder: &str, labels: &[&str]) -> i64 {
    let s = store.lock().unwrap();
    let f = s.upsert_folder(folder, None).unwrap();
    s.insert_message(&NewMessage {
        folder_id: f.id,
        uid: Some(3),
        subject: "Alazy settings, do not delete".into(),
        message_id: Some("ab12@alazy.invalid".into()),
        labels: labels.iter().map(|l| l.to_string()).collect(),
        body_text: Some("blob".into()),
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn the_persons_actions_leave_alazys_settings_messages_alone() {
    let r = rig();
    let (plain, _, trash) = message(&r.acc.store, &[]);
    let in_folder = settings_message(&r.acc.store, SETTINGS_FOLDER, &[]);
    let under_label = settings_message(&r.acc.store, "[Gmail]/Spam", &[SETTINGS_FOLDER]);

    // Nothing here reaches a server: the refusal comes first.
    let c = &r.core;
    for id in [in_folder, under_label] {
        for e in [
            refused(c.trash_message("g1".into(), id)),
            refused(c.archive_message("g1".into(), id)),
            refused(c.delete_forever("g1".into(), id)),
            refused(c.move_message("g1".into(), id, trash)),
            refused(c.delete_message("g1".into(), id)),
            refused(c.edit_label("g1".into(), id, "Receipts".into(), true)),
            refused(c.edit_label("g1".into(), id, "Receipts".into(), false)),
        ] {
            assert!(e.contains("settings"), "{e}");
        }
        assert!(r.acc.store.lock().unwrap().message(id).unwrap().is_some());
    }

    // The label itself is not the person's to put on or take off.
    let e = refused(c.edit_label("g1".into(), plain, SETTINGS_FOLDER.into(), true));
    assert!(e.contains("not a label"), "{e}");
}
