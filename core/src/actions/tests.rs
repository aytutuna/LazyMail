//! What the person does to mail on Gmail, played from a script written from Gmail's public
//! documentation, the settings messages the actions must leave alone, and Undo on an account
//! with no mail server.

use std::sync::{Arc, Mutex};

use lazymail_accounts::{Account, Provider};
use lazymail_imap::{Connection, Credential, Imap, Server, Transport, Update};
use lazymail_rules::{DraftFate, DraftRef};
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

/// The server's reply to a header fetch for one message.
fn id_line(uid: u32, id: &str, labels: &str) -> String {
    let n = format!("Message-ID: <{id}>\r\n\r\n").len();
    format!(
        "S: * {uid} FETCH (UID {uid} BODY[HEADER.FIELDS (MESSAGE-ID)] {{{n}}}\n\
         S: Message-ID: <{id}>\n\
         S: \n\
         S:  X-GM-LABELS ({labels}))\n"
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
            more: Vec::new(),
        },
    );

    let (entry, action) = inner(&outer);
    let mut ops = ImapOps {
        conn: &mut conn,
        store: &store,
    };
    let done = revert_action(&store, &mut ops, &entry, &action, 102)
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
            more: Vec::new(),
        },
    );

    let (entry, action) = inner(&outer);
    let mut ops = ImapOps {
        conn: &mut conn,
        store: &store,
    };
    let done = revert_action(&store, &mut ops, &entry, &action, 102)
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
    let done = local_revert(&store, &moved_to_trash, &[], 101).unwrap();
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
    let done = local_revert(&store, &stale, &[], 101).unwrap();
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

/// Moves back through the store only; the message whose id is `fail` is refused.
struct StoreOps<'a> {
    store: &'a Mutex<Store>,
    fail: Option<i64>,
    /// Another client of the core writes an Undo entry while this message is moved back.
    push_during: Option<i64>,
}

impl MailOps for StoreOps<'_> {
    async fn set_flags(&mut self, _: i64, _: lazymail_store::Flags) -> lazymail_rules::Result<()> {
        unreachable!()
    }
    async fn move_to(&mut self, _: i64, _: i64, _: i64) -> lazymail_rules::Result<()> {
        unreachable!()
    }
    async fn move_back(&mut self, message_id: i64, folder_id: i64) -> lazymail_rules::Result<()> {
        if self.fail == Some(message_id) {
            return Err(lazymail_rules::Error::Invalid("connection lost".into()));
        }
        if self.push_during == Some(message_id) {
            self.store
                .lock()
                .unwrap()
                .push_undo(KIND, b"newer", 100)
                .unwrap();
        }
        self.store
            .lock()
            .unwrap()
            .move_message(message_id, folder_id, None)?;
        Ok(())
    }
    async fn set_label(&mut self, _: i64, _: &str, _: bool) -> lazymail_rules::Result<()> {
        unreachable!()
    }
    async fn save_draft(&mut self, _: &[u8], _: &str) -> lazymail_rules::Result<DraftRef> {
        unreachable!()
    }
    async fn trash_draft(&mut self, _: &DraftRef) -> lazymail_rules::Result<DraftFate> {
        unreachable!()
    }
    async fn leave_inbox(&mut self, _: i64, _: Option<&str>, _: i64) -> lazymail_rules::Result<()> {
        unreachable!()
    }
    async fn return_to_inbox(&mut self, _: i64, _: Option<&str>) -> lazymail_rules::Result<()> {
        unreachable!()
    }
}

/// Three messages that a sender archive moved from the Inbox to Archive, and the entry for it.
fn archived(store: &Mutex<Store>) -> ([i64; 3], i64, i64, UndoEntry) {
    let s = store.lock().unwrap();
    let inbox = s.upsert_folder("INBOX", Some("inbox")).unwrap();
    let archive = s.upsert_folder("Archive", Some("archive")).unwrap();
    let ids: Vec<i64> = (0..3)
        .map(|n| {
            s.insert_message(&NewMessage {
                folder_id: archive.id,
                uid: Some(n + 1),
                subject: format!("news {n}"),
                message_id: Some(format!("n{n}@example.com")),
                ..Default::default()
            })
            .unwrap()
        })
        .collect();
    drop(s);
    let part = |id: i64| Part {
        kind: UNDO_GRAPH_MOVE.into(),
        payload: serde_json::to_value(GraphMoveUndo {
            message_id: id,
            from_folder: inbox.id,
            to_folder: archive.id,
        })
        .unwrap(),
    };
    let entry = Entry {
        what: ActionKind::Archive,
        message_id: ids[0],
        kind: part(ids[0]).kind,
        payload: part(ids[0]).payload,
        labels: Vec::new(),
        more: vec![part(ids[1]), part(ids[2])],
    };
    let outer = wrap(store, &entry);
    ([ids[0], ids[1], ids[2]], inbox.id, archive.id, outer)
}

fn folder_of(store: &Mutex<Store>, id: i64) -> i64 {
    store
        .lock()
        .unwrap()
        .message(id)
        .unwrap()
        .unwrap()
        .folder_id
}

#[tokio::test]
async fn undoing_a_sender_archive_goes_on_past_a_message_that_moved_since() {
    let (_dir, store) = store();
    let (ids, inbox, archive, outer) = archived(&store);
    let elsewhere = store.lock().unwrap().upsert_folder("Later", None).unwrap();
    store
        .lock()
        .unwrap()
        .move_message(ids[0], elsewhere.id, None)
        .unwrap();
    let (entry, action) = inner(&outer);
    let mut ops = StoreOps {
        store: &store,
        fail: None,
        push_during: None,
    };
    let done = revert_action(&store, &mut ops, &entry, &action, 102)
        .await
        .unwrap();
    assert!(matches!(done, Reverted::Skipped(_)), "{done:?}");
    assert_eq!(folder_of(&store, ids[0]), elsewhere.id);
    assert_eq!(folder_of(&store, ids[1]), inbox);
    assert_eq!(folder_of(&store, ids[2]), inbox);
    assert!(store.lock().unwrap().undo_entries(102).unwrap().is_empty());
    let _ = archive;
}

#[tokio::test]
async fn a_sender_archive_undo_that_fails_partway_keeps_the_rest_to_try_again() {
    let (_dir, store) = store();
    let (ids, inbox, archive, outer) = archived(&store);
    let (entry, action) = inner(&outer);
    let mut ops = StoreOps {
        store: &store,
        fail: Some(ids[1]),
        push_during: None,
    };
    revert_action(&store, &mut ops, &entry, &action, 102)
        .await
        .unwrap_err();
    assert_eq!(folder_of(&store, ids[0]), inbox);
    assert_eq!(folder_of(&store, ids[1]), archive);
    let left = store.lock().unwrap().undo_entries(102).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(
        (left[0].created, left[0].expires),
        (outer.created, outer.expires)
    );

    let (entry, action) = inner(&left[0]);
    let mut ops = StoreOps {
        store: &store,
        fail: None,
        push_during: None,
    };
    let done = revert_action(&store, &mut ops, &entry, &action, 103)
        .await
        .unwrap();
    assert_eq!(done, Reverted::Restored);
    assert_eq!(folder_of(&store, ids[1]), inbox);
    assert_eq!(folder_of(&store, ids[2]), inbox);
    assert!(store.lock().unwrap().undo_entries(103).unwrap().is_empty());
}

#[tokio::test]
async fn undoing_a_sender_archive_leaves_an_entry_made_between_its_parts() {
    let (_dir, store) = store();
    let (ids, inbox, _, outer) = archived(&store);
    let (entry, action) = inner(&outer);
    let mut ops = StoreOps {
        store: &store,
        fail: None,
        push_during: Some(ids[1]),
    };
    let done = revert_action(&store, &mut ops, &entry, &action, 102)
        .await
        .unwrap();
    assert_eq!(done, Reverted::Restored);
    assert_eq!(folder_of(&store, ids[2]), inbox);
    // The new entry got the id the archive entry had, and the last part did not take it.
    let left = store.lock().unwrap().undo_entries(102).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].payload, b"newer");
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

fn holds(messages: u32, folders: u32) -> FolderHolds {
    FolderHolds { messages, folders }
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
    let rows_in = |folder| {
        r.core
            .action_undo_rows_in_folder("g1".into(), folder)
            .unwrap()
    };
    assert_eq!(rows_in(trash).len(), 1);
    assert!(rows_in(all).is_empty());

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

/// A conversation of two messages on Gmail: the first in All Mail with the Inbox label, the
/// reply in the Trash. Returns the two ids, the Trash and the thread.
fn conversation_with_a_reply_in_the_trash(r: &Rig) -> (i64, i64, i64, i64) {
    let (root, _, trash) = message(&r.acc.store, &["\\Inbox"]);
    let s = r.acc.store.lock().unwrap();
    let reply = s
        .insert_message(&NewMessage {
            folder_id: trash,
            uid: Some(41),
            subject: "Re: old".into(),
            message_id: Some("g2@example.com".into()),
            in_reply_to: Some("g1@example.com".into()),
            gm_msgid: Some(78),
            labels: vec![],
            body_text: Some("again".into()),
            ..Default::default()
        })
        .unwrap();
    let thread = s.message(root).unwrap().unwrap().thread_id;
    (root, reply, trash, thread)
}

#[test]
fn a_gmail_conversation_with_one_message_in_the_trash_is_deleted_by_that_message() {
    let mut r = rig();
    let (root, reply, trash, thread) = conversation_with_a_reply_in_the_trash(&r);
    let in_trash = MailView::Folder { id: trash };
    let ids = |r: &Rig, view: &MailView| -> Vec<i64> {
        r.core
            .view_thread_messages("g1".into(), view.clone(), thread)
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect()
    };
    assert_eq!(ids(&r, &in_trash), [reply]);
    assert_eq!(ids(&r, &MailView::Inbox), [root]);

    let replay = r.play(&format!(
        "{}{}C: <tag> UID STORE 41 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/Trash", 9),
    ));
    for id in ids(&r, &in_trash) {
        r.core.delete_forever("g1".into(), id).unwrap();
    }
    replay.finish().unwrap();
    assert!(ids(&r, &in_trash).is_empty());
    assert_eq!(ids(&r, &MailView::Inbox), [root]);
}

#[test]
fn a_gmail_reply_in_the_trash_is_moved_back_by_that_message() {
    let mut r = rig();
    let (_, reply, trash, thread) = conversation_with_a_reply_in_the_trash(&r);
    let all = r
        .acc
        .store
        .lock()
        .unwrap()
        .upsert_folder("[Gmail]/All Mail", Some("all"))
        .unwrap()
        .id;
    let replay = r.play(&format!(
        "{}{}C: <tag> UID MOVE 41 \"[Gmail]/All Mail\"\n\
         S: * OK [COPYUID 5 41 50] Moved\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/Trash", 9),
    ));
    let found = r
        .core
        .view_thread_messages("g1".into(), MailView::Folder { id: trash }, thread)
        .unwrap();
    assert_eq!(found.len(), 1);
    r.core.move_message("g1".into(), found[0].id, all).unwrap();
    replay.finish().unwrap();
    let m = r.acc.store.lock().unwrap().message(reply).unwrap().unwrap();
    assert_eq!((m.folder_id, m.uid), (all, Some(50)));
    let left = r
        .core
        .view_thread_messages("g1".into(), MailView::Folder { id: trash }, thread)
        .unwrap();
    assert!(left.is_empty());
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
fn undoing_a_gmail_move_to_a_label_takes_the_label_off_and_gives_back_the_inbox() {
    let mut r = rig();
    let (id, _, _) = message(&r.acc.store, &["\\Inbox"]);
    let replay = r.play(&label_script("+", "Receipts"));
    r.core
        .edit_label("g1".into(), id, "Receipts".into(), true)
        .unwrap();
    replay.finish().unwrap();
    let replay = r.play(&format!(
        "{}{}C: <tag> UID STORE 38 -X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    r.core.archive_message("g1".into(), id).unwrap();
    replay.finish().unwrap();
    assert_eq!(r.labels(id), vec!["Receipts".to_string()]);
    assert_eq!(r.entries().len(), 2);

    let replay = r.play(&format!(
        "{}{}C: <tag> UID STORE 38 +X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    r.core.undo_last("g1".into()).unwrap();
    replay.finish().unwrap();
    let replay = r.play(&label_script("-", "Receipts"));
    r.core.undo_last("g1".into()).unwrap();
    replay.finish().unwrap();
    assert_eq!(r.labels(id), vec!["\\Inbox".to_string()]);
    assert!(r.entries().is_empty());
}

#[test]
fn undoing_a_gmail_move_between_labels_puts_the_old_label_back() {
    let mut r = rig();
    let (id, _, _) = message(&r.acc.store, &["Receipts"]);
    let replay = r.play(&label_script("+", "Work"));
    r.core
        .edit_label("g1".into(), id, "Work".into(), true)
        .unwrap();
    replay.finish().unwrap();
    let replay = r.play(&label_script("-", "Receipts"));
    r.core
        .edit_label("g1".into(), id, "Receipts".into(), false)
        .unwrap();
    replay.finish().unwrap();
    assert_eq!(r.labels(id), vec!["Work".to_string()]);

    let replay = r.play(&label_script("+", "Receipts"));
    r.core.undo_last("g1".into()).unwrap();
    replay.finish().unwrap();
    let replay = r.play(&label_script("-", "Work"));
    r.core.undo_last("g1".into()).unwrap();
    replay.finish().unwrap();
    assert_eq!(r.labels(id), vec!["Receipts".to_string()]);
}

#[test]
fn emptying_gmail_spam_keeps_the_settings_messages() {
    let mut r = rig();
    let (spam, own, plain) = {
        let s = r.acc.store.lock().unwrap();
        let spam = s.upsert_folder("[Gmail]/Spam", Some("junk")).unwrap();
        let new = |uid, id: &str| NewMessage {
            folder_id: spam.id,
            uid: Some(uid),
            subject: "s".into(),
            message_id: Some(id.into()),
            body_text: Some("x".into()),
            ..Default::default()
        };
        let own = s.insert_message(&new(3, "ab12@alazy.invalid")).unwrap();
        let plain = s.insert_message(&new(41, "spam1@example.com")).unwrap();
        s.set_labels(own, &["Alazy".to_string()]).unwrap();
        (spam.id, own, plain)
    };
    let replay = r.play(&format!(
        "{}{}C: <tag> UID SEARCH ALL\n\
         S: * SEARCH 3 41\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)] X-GM-LABELS)\n\
         {}{}\
         S: <tag> OK Success\n\
         C: <tag> UID STORE 41 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select_n("[Gmail]/Spam", 9, 2),
        id_line(3, "ab12@alazy.invalid", "Alazy"),
        id_line(41, "spam1@example.com", "Spam"),
    ));
    assert_eq!(r.core.empty_folder("g1".into(), spam, true).unwrap(), 1);
    replay.finish().unwrap();
    let s = r.acc.store.lock().unwrap();
    assert!(s.message(own).unwrap().is_some());
    assert!(s.message(plain).unwrap().is_none());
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

    let search = "C: <tag> UID SEARCH ALL\n\
         S: * SEARCH 41 42\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)] X-GM-LABELS)\n";
    let replay = r.play(&format!(
        "{}{}{search}{}{}S: <tag> OK Success\n{LOGOUT}",
        login(),
        select_n("[Gmail]/Trash", 9, 2),
        id_line(41, "a@example.com", "Spam"),
        id_line(42, "b@example.com", "Spam"),
    ));
    let e = refused(r.core.empty_folder("g1".into(), trash, false));
    assert!(e.contains("2 messages"), "{e}");
    replay.finish().unwrap();

    let replay = r.play(&format!(
        "{}{}C: <tag> UID SEARCH ALL\n\
         S: * SEARCH 41 42\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)] X-GM-LABELS)\n\
         {}{}\
         S: <tag> OK Success\n\
         C: <tag> UID STORE 41:42 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41:42\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select_n("[Gmail]/Trash", 9, 2),
        id_line(41, "a@example.com", "Spam"),
        id_line(42, "b@example.com", "Spam"),
    ));
    assert_eq!(r.core.empty_folder("g1".into(), trash, true).unwrap(), 2);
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
    let held = r
        .core
        .delete_folder(
            "g1".into(),
            MailView::Label {
                name: "Receipts".into(),
            },
            None,
        )
        .unwrap();
    assert_eq!(held, Some(holds(3, 0)));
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

#[test]
fn a_label_made_with_no_mail_is_listed_with_nothing_in_it() {
    let r = rig();
    r.acc.store.lock().unwrap().add_label_name("Taxes").unwrap();
    let views = r.core.views("g1".into()).unwrap();
    let taxes = views.iter().find(|v| v.name == "Taxes").unwrap();
    assert_eq!(
        (&taxes.view, taxes.total),
        (
            &MailView::Label {
                name: "Taxes".into()
            },
            0
        )
    );
    message(&r.acc.store, &["Taxes"]);
    let views = r.core.views("g1".into()).unwrap();
    let all: Vec<_> = views.iter().filter(|v| v.name == "Taxes").collect();
    assert_eq!((all.len(), all[0].total), (1, 1));
}

fn label_script(sign: &str, label: &str) -> String {
    format!(
        "{}{}C: <tag> UID STORE 38 {sign}X-GM-LABELS (\"{label}\")\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    )
}

#[test]
fn undoing_a_label_edit_puts_the_label_back_the_way_it_was() {
    let mut r = rig();
    let (id, _, _) = message(&r.acc.store, &["Receipts"]);

    // Taking a label off leaves an entry, and undo puts it on again.
    let replay = r.play(&label_script("-", "Receipts"));
    r.core
        .edit_label("g1".into(), id, "Receipts".into(), false)
        .unwrap();
    replay.finish().unwrap();
    assert!(r.labels(id).is_empty());
    let rows = r.core.action_undo_rows("g1".into()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].action, ActionKind::LabelRemove);

    let replay = r.play(&label_script("+", "Receipts"));
    assert_eq!(
        r.core.action_undo("g1".into(), rows[0].entry_id).unwrap(),
        UndoResult::Restored
    );
    replay.finish().unwrap();
    assert_eq!(r.labels(id), vec!["Receipts".to_string()]);

    // Adding one, then undoing, takes it off.
    let replay = r.play(&label_script("+", "Work"));
    r.core
        .edit_label("g1".into(), id, "Work".into(), true)
        .unwrap();
    replay.finish().unwrap();
    let rows = r.core.action_undo_rows("g1".into()).unwrap();
    assert_eq!(rows[0].action, ActionKind::LabelAdd);
    let replay = r.play(&label_script("-", "Work"));
    assert_eq!(
        r.core.action_undo("g1".into(), rows[0].entry_id).unwrap(),
        UndoResult::Restored
    );
    replay.finish().unwrap();
    assert_eq!(r.labels(id), vec!["Receipts".to_string()]);
}

#[test]
fn undoing_a_label_edit_leaves_a_message_that_changed_since() {
    let mut r = rig();
    let (id, _, _) = message(&r.acc.store, &["Receipts"]);
    let replay = r.play(&label_script("-", "Receipts"));
    r.core
        .edit_label("g1".into(), id, "Receipts".into(), false)
        .unwrap();
    replay.finish().unwrap();
    // The label came back some other way before the undo.
    r.acc
        .store
        .lock()
        .unwrap()
        .set_labels(id, &["Receipts".to_string()])
        .unwrap();
    let rows = r.core.action_undo_rows("g1".into()).unwrap();
    let replay = r.play(&format!("{}{LOGOUT}", login()));
    assert!(matches!(
        r.core.action_undo("g1".into(), rows[0].entry_id).unwrap(),
        UndoResult::Skipped { .. }
    ));
    replay.finish().unwrap();
    assert!(r.core.action_undo_rows("g1".into()).unwrap().is_empty());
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

#[test]
fn a_message_cannot_be_moved_into_the_settings_folder() {
    let r = rig();
    let (plain, _, _) = message(&r.acc.store, &[]);
    let folder = r
        .acc
        .store
        .lock()
        .unwrap()
        .upsert_folder(SETTINGS_FOLDER, None)
        .unwrap();
    let e = refused(r.core.move_message("g1".into(), plain, folder.id));
    assert!(e.contains("settings"), "{e}");
}

struct GraphTokens;

impl TokenProvider for GraphTokens {
    fn access_token(&self, _: String, _: String, _: TokenResource) -> Result<String, TokenFailure> {
        Ok("tok".into())
    }
}

/// A core with one Graph account whose mail is a local mock server.
struct GraphRig {
    _dir: tempfile::TempDir,
    rt: tokio::runtime::Runtime,
    server: wiremock::MockServer,
    core: Core,
    acc: Arc<AccountRt>,
}

fn graph_rig() -> GraphRig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    let core = Core::with_clock(
        &dir.path().join("data"),
        "test",
        Box::new(DevKey::open(dir.path().join("dev.key")).unwrap()),
        Box::new(GraphTokens),
        system_clock(),
    )
    .unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(wiremock::MockServer::start());
    let account_dir = core.shared.dir.join("accounts").join("o1");
    std::fs::create_dir_all(&account_dir).unwrap();
    let mut account = Account::new("o1", Provider::Other, "me@outlook.example", "Me");
    account.mail = lazymail_accounts::MailAccess::Graph;
    let made = core
        .shared
        .make_account(&account_dir, account, None, None)
        .unwrap();
    let graph =
        lazymail_graph::Graph::with_base_url("o1", core.shared.tokens.clone(), &server.uri());
    let acc = Arc::new(AccountRt {
        id: made.id.clone(),
        dir: made.dir.clone(),
        account: made.account.clone(),
        signin: made.signin.clone(),
        store: made.store.clone(),
        inbox_mark: Mutex::new(0),
        inbox_ready: std::sync::atomic::AtomicBool::new(false),
        inbox_resets: std::sync::atomic::AtomicU64::new(0),
        pinned: None,
        imap: Mutex::new(None),
        graph: Arc::new(graph),
        wake: made.wake.clone(),
        graph_sync: tokio::sync::Mutex::new(()),
        stop: Mutex::new(lazymail_imap::Stop::new()),
        thread: Mutex::new(None),
    });
    core.shared.accounts.lock().unwrap().push(acc.clone());
    GraphRig {
        _dir: dir,
        rt,
        server,
        core,
        acc,
    }
}

impl GraphRig {
    fn answer(&self, verb: &str, p: &str, body: serde_json::Value) {
        use wiremock::matchers::{method, path};
        self.rt.block_on(
            wiremock::Mock::given(method(verb))
                .and(path(p))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(body))
                .mount(&self.server),
        );
    }

    fn requests(&self) -> Vec<(String, String)> {
        self.rt
            .block_on(self.server.received_requests())
            .unwrap()
            .iter()
            .map(|r| (r.method.to_string(), r.url.path().to_string()))
            .collect()
    }

    /// Inbox and Trash folders and one message in the Inbox.
    fn mailbox(&self) -> (i64, i64, i64) {
        let s = self.acc.store.lock().unwrap();
        let inbox = s
            .upsert_remote_folder("inbox-id", "Inbox", Some("inbox"))
            .unwrap();
        let trash = s
            .upsert_remote_folder("trash-id", "Deleted Items", Some("trash"))
            .unwrap();
        let id = s
            .insert_message(&NewMessage {
                folder_id: inbox.id,
                graph_id: Some("m1".into()),
                subject: "hello".into(),
                message_id: Some("m1@example.com".into()),
                body_text: Some("hello".into()),
                ..Default::default()
            })
            .unwrap();
        (id, inbox.id, trash.id)
    }

    fn folder_of(&self, id: i64) -> i64 {
        self.acc
            .store
            .lock()
            .unwrap()
            .message(id)
            .unwrap()
            .unwrap()
            .folder_id
    }
}

#[test]
fn a_graph_trash_is_undone_by_moving_the_message_back() {
    let r = graph_rig();
    let (id, inbox, trash) = r.mailbox();
    r.answer(
        "POST",
        "/me/messages/m1/move",
        serde_json::json!({ "id": "m1" }),
    );

    r.core.trash_message("o1".into(), id).unwrap();
    assert_eq!(r.folder_of(id), trash);
    assert_eq!(
        r.core.undo_last("o1".into()).unwrap(),
        Some(UndoResult::Restored)
    );
    assert_eq!(r.folder_of(id), inbox);
    let moves: Vec<_> = r
        .requests()
        .into_iter()
        .filter(|(m, _)| m == "POST")
        .collect();
    assert_eq!(moves.len(), 2);
}

#[test]
fn a_graph_archive_makes_the_archive_folder() {
    let r = graph_rig();
    let (id, _, _) = r.mailbox();
    r.answer(
        "POST",
        "/me/mailFolders",
        serde_json::json!({ "id": "arch-id" }),
    );
    r.answer(
        "POST",
        "/me/messages/m1/move",
        serde_json::json!({ "id": "m1" }),
    );

    r.core.archive_message("o1".into(), id).unwrap();
    let s = r.acc.store.lock().unwrap();
    let archive = s
        .folders()
        .unwrap()
        .into_iter()
        .find(|f| f.role.as_deref() == Some("archive"))
        .expect("an Archive folder");
    assert_eq!(archive.name, "Archive");
    assert_eq!(s.message(id).unwrap().unwrap().folder_id, archive.id);
}

#[test]
fn a_graph_folder_holding_mail_is_not_deleted_or_emptied_unasked() {
    let r = graph_rig();
    let (_, _, trash) = r.mailbox();
    let projects = r
        .acc
        .store
        .lock()
        .unwrap()
        .upsert_remote_folder("proj-id", "Projects", None)
        .unwrap();
    r.answer(
        "GET",
        "/me/mailFolders/proj-id",
        serde_json::json!({ "totalItemCount": 4 }),
    );
    r.answer(
        "GET",
        "/me/mailFolders/trash-id",
        serde_json::json!({ "totalItemCount": 2 }),
    );

    let held = r
        .core
        .delete_folder("o1".into(), MailView::Folder { id: projects.id }, None)
        .unwrap();
    assert_eq!(held, Some(holds(4, 0)));
    let e = refused(r.core.empty_folder("o1".into(), trash, false));
    assert!(e.contains("2 messages"), "{e}");

    let sent = r.requests();
    assert!(
        sent.iter()
            .all(|(m, p)| m == "GET" && !p.contains("permanentDelete")),
        "{sent:?}"
    );
    assert!(r
        .acc
        .store
        .lock()
        .unwrap()
        .folder(projects.id)
        .unwrap()
        .is_some());
}

#[test]
fn a_folder_cannot_be_renamed_into_itself_and_alazy_is_kept_in_any_case() {
    let r = rig();
    let (id, _, _) = message(&r.acc.store, &["Receipts"]);
    let view = MailView::Label {
        name: "Receipts".into(),
    };
    let e = refused(
        r.core
            .rename_folder("g1".into(), view.clone(), "Receipts/2024".into()),
    );
    assert!(e.contains("inside itself"), "{e}");
    assert_eq!(r.labels(id), vec!["Receipts".to_string()]);

    for name in ["alazy", "ALAZY"] {
        let e = refused(r.core.create_folder("g1".into(), name.into()));
        assert!(e.contains("settings"), "{e}");
        let e = refused(r.core.edit_label("g1".into(), id, name.into(), true));
        assert!(e.contains("not a label"), "{e}");
        let e = refused(r.core.rename_folder("g1".into(), view.clone(), name.into()));
        assert!(e.contains("settings"), "{e}");
        let label = MailView::Label { name: name.into() };
        let e = refused(r.core.delete_folder("g1".into(), label, None));
        assert!(e.contains("settings"), "{e}");
    }
}

#[test]
fn a_graph_folder_is_renamed_and_made_by_its_full_path() {
    let r = graph_rig();
    let (clients, acme) = {
        let s = r.acc.store.lock().unwrap();
        (
            s.upsert_remote_folder("clients-id", "Clients", None)
                .unwrap(),
            s.upsert_remote_folder("acme-id", "Clients/Acme", None)
                .unwrap(),
        )
    };
    r.answer("PATCH", "/me/mailFolders/acme-id", serde_json::json!({}));
    r.answer(
        "POST",
        "/me/mailFolders/clients-id/childFolders",
        serde_json::json!({ "id": "zed-id" }),
    );
    let view = MailView::Folder { id: acme.id };

    // A new parent would need a move, which is not built.
    let e = refused(
        r.core
            .rename_folder("o1".into(), view.clone(), "Acme".into()),
    );
    assert!(e.contains("parent"), "{e}");
    r.core
        .rename_folder("o1".into(), view, "Clients/Acme Ltd".into())
        .unwrap();
    let made = r
        .core
        .create_folder("o1".into(), "Clients/Zed".into())
        .unwrap();
    assert_eq!(made.name, "Clients/Zed");

    let names: Vec<String> = r
        .acc
        .store
        .lock()
        .unwrap()
        .folders()
        .unwrap()
        .into_iter()
        .map(|f| f.name)
        .collect();
    assert!(names.contains(&"Clients/Acme Ltd".to_string()), "{names:?}");
    assert!(names.contains(&"Clients/Zed".to_string()), "{names:?}");
    assert_eq!(clients.name, "Clients");

    let sent = r.rt.block_on(r.server.received_requests()).unwrap();
    let patch = sent.iter().find(|q| q.method.as_str() == "PATCH").unwrap();
    let body: serde_json::Value = serde_json::from_slice(&patch.body).unwrap();
    assert_eq!(body, serde_json::json!({ "displayName": "Acme Ltd" }));
    let post = sent.iter().find(|q| q.method.as_str() == "POST").unwrap();
    let body: serde_json::Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(body, serde_json::json!({ "displayName": "Zed" }));
}

#[test]
fn a_graph_folder_with_folders_inside_asks_before_it_is_deleted() {
    let r = graph_rig();
    let (clients, acme) = {
        let s = r.acc.store.lock().unwrap();
        (
            s.upsert_remote_folder("clients-id", "Clients", None)
                .unwrap(),
            s.upsert_remote_folder("acme-id", "Clients/Acme", None)
                .unwrap(),
        )
    };
    r.answer(
        "GET",
        "/me/mailFolders/clients-id",
        serde_json::json!({ "totalItemCount": 0, "childFolderCount": 1 }),
    );
    r.answer(
        "GET",
        "/me/mailFolders/clients-id/childFolders",
        serde_json::json!({ "value": [
            { "id": "acme-id", "totalItemCount": 4, "childFolderCount": 0 },
        ] }),
    );
    let view = MailView::Folder { id: clients.id };
    let held = r.core.delete_folder("o1".into(), view.clone(), None);
    assert_eq!(held.unwrap(), Some(holds(4, 1)));
    // The person was shown less than the server holds, so nothing goes.
    let held = r
        .core
        .delete_folder("o1".into(), view.clone(), Some(holds(0, 1)));
    assert_eq!(held.unwrap(), Some(holds(4, 1)));
    assert!(r.requests().iter().all(|(m, _)| m == "GET"));

    r.rt.block_on(
        wiremock::Mock::given(wiremock::matchers::method("DELETE"))
            .and(wiremock::matchers::path("/me/mailFolders/clients-id"))
            .respond_with(wiremock::ResponseTemplate::new(204))
            .expect(1)
            .mount(&r.server),
    );
    let done = r.core.delete_folder("o1".into(), view, Some(holds(4, 1)));
    assert_eq!(done.unwrap(), None);
    let s = r.acc.store.lock().unwrap();
    assert!(s.folder(clients.id).unwrap().is_none());
    assert!(s.folder(acme.id).unwrap().is_none());
}

#[test]
fn a_folder_with_a_role_folder_inside_is_not_deleted() {
    let r = graph_rig();
    let clients = {
        let s = r.acc.store.lock().unwrap();
        s.upsert_remote_folder("sent-id", "Clients/Sent", Some("sent"))
            .unwrap();
        s.upsert_remote_folder("clients-id", "Clients", None)
            .unwrap()
    };
    let view = MailView::Folder { id: clients.id };
    for seen in [None, Some(holds(9, 9))] {
        let e = refused(r.core.delete_folder("o1".into(), view.clone(), seen));
        assert!(e.contains("Clients/Sent"), "{e}");
    }
    assert!(r.requests().is_empty());
}

#[test]
fn a_graph_archive_uses_an_archive_folder_that_has_no_role_yet() {
    let r = graph_rig();
    let (id, _, _) = r.mailbox();
    let made = r
        .acc
        .store
        .lock()
        .unwrap()
        .upsert_remote_folder("arch-id", "Archive", None)
        .unwrap();
    r.answer(
        "POST",
        "/me/messages/m1/move",
        serde_json::json!({ "id": "m1" }),
    );

    r.core.archive_message("o1".into(), id).unwrap();
    assert_eq!(r.folder_of(id), made.id);
    assert!(r.requests().iter().all(|(_, p)| p != "/me/mailFolders"));
    let role = r
        .acc
        .store
        .lock()
        .unwrap()
        .folder(made.id)
        .unwrap()
        .unwrap()
        .role;
    assert_eq!(role.as_deref(), Some("archive"));
}

#[test]
fn a_graph_archive_survives_the_server_already_having_the_folder() {
    use wiremock::matchers::{method, path};
    let r = graph_rig();
    let (id, _, _) = r.mailbox();
    r.rt.block_on(
        wiremock::Mock::given(method("POST"))
            .and(path("/me/mailFolders"))
            .respond_with(
                wiremock::ResponseTemplate::new(409)
                    .set_body_json(serde_json::json!({ "error": { "code": "ErrorFolderExists" } })),
            )
            .mount(&r.server),
    );
    r.answer(
        "GET",
        "/me/mailFolders/delta",
        serde_json::json!({
            "value": [
                { "id": "inbox-id", "displayName": "Inbox" },
                { "id": "trash-id", "displayName": "Deleted Items" },
                { "id": "arch-id", "displayName": "Archive" },
            ],
            "@odata.deltaLink": format!("{}/me/mailFolders/delta?token=1", r.server.uri()),
        }),
    );
    r.answer(
        "POST",
        "/me/messages/m1/move",
        serde_json::json!({ "id": "m1" }),
    );

    r.core.archive_message("o1".into(), id).unwrap();
    let s = r.acc.store.lock().unwrap();
    let archive = s
        .folders()
        .unwrap()
        .into_iter()
        .find(|f| f.role.as_deref() == Some("archive"))
        .expect("an Archive folder");
    assert_eq!(archive.remote_id.as_deref(), Some("arch-id"));
    assert_eq!(s.message(id).unwrap().unwrap().folder_id, archive.id);
}

#[test]
fn a_gmail_trash_undo_that_fails_on_a_label_can_be_tried_again() {
    let mut r = rig();
    let (id, all, _) = message(&r.acc.store, &["\\Inbox", "Receipts"]);

    let replay = r.play(&format!(
        "{}{}C: <tag> UID MOVE 38 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 38 41] Moved\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    r.core.trash_message("g1".into(), id).unwrap();
    replay.finish().unwrap();

    // The move back works, the first label does not.
    let replay = r.play(&format!(
        "{}{}C: <tag> UID MOVE 41 \"[Gmail]/All Mail\"\n\
         S: * OK [COPYUID 5 41 50] Moved\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> UID STORE 50 +X-GM-LABELS (\"Receipts\")\n\
         S: <tag> NO try later\n",
        login(),
        select("[Gmail]/Trash", 9),
        select("[Gmail]/All Mail", 5),
    ));
    assert!(r.core.undo_last("g1".into()).is_err());
    drop(replay);
    let m = r.acc.store.lock().unwrap().message(id).unwrap().unwrap();
    assert_eq!((m.folder_id, m.uid), (all, Some(50)));
    // Something is left to retry.
    assert_eq!(r.entries().len(), 1);

    let replay = r.play(&format!(
        "{}{}C: <tag> UID STORE 50 +X-GM-LABELS (\"Receipts\")\n\
         S: <tag> OK Success\n\
         C: <tag> UID STORE 50 +X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    assert_eq!(
        r.core.undo_last("g1".into()).unwrap(),
        Some(UndoResult::Restored)
    );
    replay.finish().unwrap();
    let labels = r.labels(id);
    assert!(labels.contains(&"\\Inbox".to_string()) && labels.contains(&"Receipts".to_string()));
    assert!(r.entries().is_empty());
}

#[test]
fn emptying_a_gmail_folder_of_only_settings_messages_needs_no_confirm() {
    let mut r = rig();
    let trash = {
        let s = r.acc.store.lock().unwrap();
        s.upsert_folder("[Gmail]/Trash", Some("trash")).unwrap().id
    };
    let replay = r.play(&format!(
        "{}{}C: <tag> UID SEARCH ALL\n\
         S: * SEARCH 3\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)] X-GM-LABELS)\n\
         {}S: <tag> OK Success\n{LOGOUT}",
        login(),
        select_n("[Gmail]/Trash", 9, 1),
        id_line(3, "ab12@alazy.invalid", "Alazy"),
    ));
    assert_eq!(r.core.empty_folder("g1".into(), trash, false).unwrap(), 0);
    replay.finish().unwrap();
}

#[test]
fn only_an_existing_folder_counts_as_already_there() {
    assert!(is_already_exists("[ALREADYEXISTS] Mailbox exists"));
    assert!(is_already_exists("Folder already exists"));
    assert!(!is_already_exists("[NONEXISTENT] Unknown parent"));
    assert!(!is_already_exists("Mailbox doesn't exist"));
    assert!(!is_already_exists("parent does not exist"));
}

#[test]
fn a_folder_is_inside_another_only_by_the_servers_delimiter() {
    assert!(is_inside("Work", "Work/Acme", "/"));
    assert!(is_inside("INBOX.Work", "INBOX.Work.Acme", "."));
    assert!(!is_inside("Work", "Work.old", "/"));
    assert!(!is_inside("Work", "Work/Acme", "."));
    assert!(!is_inside("Work", "Workshop", "/"));
}

#[test]
fn a_gmail_label_may_start_with_the_name_of_another_without_being_inside_it() {
    let r = rig();
    message(&r.acc.store, &["a"]);
    let view = MailView::Label { name: "a".into() };
    // Not a '/' after "a", so not nesting on Gmail; the server is asked and the script is absent.
    let e = r.core.rename_folder("g1".into(), view, "a.b".into());
    assert!(!format!("{e:?}").contains("inside itself"), "{e:?}");
}

#[test]
fn a_gmail_move_to_spam_remembers_the_labels_and_undo_gives_them_back() {
    let mut r = rig();
    let (id, all, _) = message(&r.acc.store, &["\\Inbox", "Receipts"]);
    let spam = r
        .acc
        .store
        .lock()
        .unwrap()
        .upsert_folder("[Gmail]/Spam", Some("junk"))
        .unwrap()
        .id;

    let replay = r.play(&format!(
        "{}{}C: <tag> UID MOVE 38 \"[Gmail]/Spam\"\n\
         S: * OK [COPYUID 9 38 41] Moved\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    r.core.move_message("g1".into(), id, spam).unwrap();
    replay.finish().unwrap();
    let entries = r.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        sorted(entries[0].labels.clone()),
        vec!["Receipts".to_string(), "\\Inbox".to_string()]
    );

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
        select("[Gmail]/Spam", 9),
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
}

#[test]
fn labels_left_to_put_back_keep_the_old_expiry_and_end_when_the_message_is_gone() {
    let mut r = rig();
    let (id, _, _) = message(&r.acc.store, &["\\Inbox", "Receipts"]);
    let replay = r.play(&format!(
        "{}{}C: <tag> UID MOVE 38 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 38 41] Moved\n\
         S: <tag> OK Success\n{LOGOUT}",
        login(),
        select("[Gmail]/All Mail", 5),
    ));
    r.core.trash_message("g1".into(), id).unwrap();
    replay.finish().unwrap();
    let now = r.core.shared.now();
    let before = r.acc.store.lock().unwrap().undo_entries(now).unwrap();

    let replay = r.play(&format!(
        "{}{}C: <tag> UID MOVE 41 \"[Gmail]/All Mail\"\n\
         S: * OK [COPYUID 5 41 50] Moved\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> UID STORE 50 +X-GM-LABELS (\"Receipts\")\n\
         S: <tag> NO try later\n",
        login(),
        select("[Gmail]/Trash", 9),
        select("[Gmail]/All Mail", 5),
    ));
    assert!(r.core.undo_last("g1".into()).is_err());
    drop(replay);
    let after = r.acc.store.lock().unwrap().undo_entries(now).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(
        (after[0].created, after[0].expires),
        (before[0].created, before[0].expires)
    );

    r.acc.store.lock().unwrap().delete_message(id).unwrap();
    let replay = r.play(&format!("{}{LOGOUT}", login()));
    assert_eq!(
        r.core.undo_last("g1".into()).unwrap(),
        Some(UndoResult::Skipped {
            reason: "the message is gone".into()
        })
    );
    replay.finish().unwrap();
    assert!(r.entries().is_empty());
}

impl GraphRig {
    /// A second folder with the role that the server flagged, next to the one only named for it.
    fn flagged(&self, remote: &str, name: &str, role: &str) -> i64 {
        let s = self.acc.store.lock().unwrap();
        let f = s.upsert_remote_folder(remote, name, Some(role)).unwrap();
        s.set_special_use(f.id, true).unwrap();
        f.id
    }

    fn view_folder(&self, role: &str) -> i64 {
        match crate::views::role_view(&self.acc, role).unwrap() {
            Some(MailView::Folder { id }) => id,
            other => panic!("no folder view: {other:?}"),
        }
    }
}

#[test]
fn a_graph_trash_goes_to_the_folder_the_trash_view_shows() {
    let r = graph_rig();
    let (id, _, unflagged) = r.mailbox();
    let flagged = r.flagged("trash2-id", "Trash", "trash");
    r.answer(
        "POST",
        "/me/messages/m1/move",
        serde_json::json!({ "id": "m1" }),
    );

    assert_eq!(r.view_folder("trash"), flagged);
    r.core.trash_message("o1".into(), id).unwrap();
    assert_eq!(r.folder_of(id), flagged);
    assert_ne!(r.folder_of(id), unflagged);
}

#[test]
fn a_graph_archive_goes_to_the_folder_the_archive_view_shows() {
    let r = graph_rig();
    let (id, _, _) = r.mailbox();
    let named = {
        let s = r.acc.store.lock().unwrap();
        s.upsert_remote_folder("arch-id", "Archive", Some("archive"))
            .unwrap()
            .id
    };
    let flagged = r.flagged("arch2-id", "Archives", "archive");
    r.answer(
        "POST",
        "/me/messages/m1/move",
        serde_json::json!({ "id": "m1" }),
    );

    assert_eq!(r.view_folder("archive"), flagged);
    r.core.archive_message("o1".into(), id).unwrap();
    assert_eq!(r.folder_of(id), flagged);
    assert_ne!(r.folder_of(id), named);
}

#[test]
fn only_the_folder_holding_a_role_is_locked() {
    let r = graph_rig();
    let (top, nested) = {
        let s = r.acc.store.lock().unwrap();
        (
            s.upsert_remote_folder("archive-id", "Archive", Some("archive"))
                .unwrap(),
            s.upsert_remote_folder("old-id", "Clients/Archive", Some("archive"))
                .unwrap(),
        )
    };
    r.answer("PATCH", "/me/mailFolders/old-id", serde_json::json!({}));
    let e = refused(r.core.rename_folder(
        "o1".into(),
        MailView::Folder { id: top.id },
        "Old".into(),
    ));
    assert!(e.contains("special"), "{e}");
    r.core
        .rename_folder(
            "o1".into(),
            MailView::Folder { id: nested.id },
            "Clients/Old".into(),
        )
        .unwrap();
}

#[test]
fn a_graph_sync_waits_while_another_one_of_the_account_runs() {
    let r = graph_rig();
    r.rt.block_on(async {
        let held = r.acc.graph_sync.lock().await;
        let sync = r.core.shared.sync_graph(&r.acc);
        tokio::pin!(sync);
        let waited = tokio::time::timeout(std::time::Duration::from_millis(300), &mut sync).await;
        assert!(waited.is_err());
        assert!(r.server.received_requests().await.unwrap().is_empty());
        drop(held);
        let _ = sync.await;
        assert!(!r.server.received_requests().await.unwrap().is_empty());
    });
}
