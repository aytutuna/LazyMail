//! Putting back what the person did on Gmail, played from a script written from Gmail's public
//! documentation, and on an account with no mail server.

use std::sync::{Arc, Mutex};

use lazymail_accounts::Provider;
use lazymail_imap::{Connection, Credential, Server, Transport};
use lazymail_store::{NewMessage, StoreKey, TestWrapper};
use lazymail_testserver::{ReplayServer, Transcript};

use super::*;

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
    format!(
        "C: <tag> SELECT \"{name}\" (CONDSTORE)\n\
         S: * 1 EXISTS\n\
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
