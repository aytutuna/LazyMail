//! Servers that cannot be run here (Gmail, Outlook.com, a server from before MOVE and UIDPLUS),
//! played from scripts written from their public documentation, not recorded from accounts.

use std::sync::{Arc, Mutex};

use lazymail_accounts::{
    xoauth2_base64, Account, AuthFailure, Event, MailAccess, Provider, Resource, SignIn,
    StaticTokens,
};
use lazymail_store::{Flags, NewMessage, Store, StoreKey, TestWrapper};
use lazymail_testserver::{ReplayServer, Transcript};
use tempfile::TempDir;

use super::{rows, sync_named, trust_anything};
use crate::conn::{Connection, Credential, Server, Transport};
use crate::folders;
use crate::{Error, Imap, Policy, Update};

pub(super) fn serve(script: &str) -> ReplayServer {
    ReplayServer::start(Transcript::parse(script).unwrap()).unwrap()
}

fn server_of(replay: &ReplayServer, provider: Provider, gmail: bool) -> Server {
    Server {
        host: "127.0.0.1".into(),
        port: replay.addr().port(),
        transport: Transport::Plain,
        user: "u".into(),
        provider,
        gmail,
    }
}

pub(super) async fn open(
    replay: &ReplayServer,
    provider: Provider,
    gmail: bool,
) -> crate::Result<Connection> {
    Connection::open(
        &server_of(replay, provider, gmail),
        &Credential::Password("pw".into()),
        &trust_anything(),
        true,
    )
    .await
}

pub(super) fn store() -> (TempDir, Arc<Mutex<Store>>) {
    let dir = TempDir::new().unwrap();
    let s = Store::open(
        dir.path(),
        &StoreKey::generate(),
        Arc::new(TestWrapper::new()),
    )
    .unwrap();
    (dir, Arc::new(Mutex::new(s)))
}

pub(super) const GMAIL_CAPS: &str =
    "IMAP4rev1 UNSELECT IDLE NAMESPACE ID CHILDREN X-GM-EXT-1 UIDPLUS \
                          ENABLE MOVE CONDSTORE ESEARCH LIST-EXTENDED SPECIAL-USE";

pub(super) fn login(caps: &str) -> String {
    format!(
        "S: * OK server ready\n\
         C: <tag> LOGIN \"u\" \"pw\"\n\
         S: <tag> OK [CAPABILITY {caps}] u authenticated (Success)\n\
         C: <tag> CAPABILITY\n\
         S: * CAPABILITY {caps}\n\
         S: <tag> OK Success\n"
    )
}

// A literal as transcript lines: the length goes in the prefix, the text follows line by line.
pub(super) fn literal(text: &str) -> (usize, String) {
    let body = text.replace('\n', "\r\n");
    let inner = text.strip_suffix('\n').unwrap_or(text);
    let lines: Vec<String> = inner.split('\n').map(|l| format!("S: {l}")).collect();
    (body.len(), lines.join("\n"))
}

const HEADER: &str = "From: Ann <ann@example.com>\nTo: bob@example.org\nSubject: Receipt\n\
                      Date: Tue, 03 Jan 2023 10:00:00 +0000\nMessage-ID: <g1@example.com>\n\n";
const TEXT_STRUCTURE: &str =
    "(\"TEXT\" \"PLAIN\" (\"CHARSET\" \"UTF-8\") NIL NIL \"7BIT\" 10 1 NIL NIL NIL)";

// "* n FETCH (UID u FLAGS (..) ... BODY[HEADER] {n}" and the rest of the reply for one message.
fn header_fetch(seq: u32, uid: u32, flags: &str, tail: &str) -> String {
    let (n, lit) = literal(HEADER);
    format!(
        "S: * {seq} FETCH (UID {uid} FLAGS ({flags}) RFC822.SIZE 321 \
         INTERNALDATE \"03-Jan-2023 10:00:00 +0000\" BODY[HEADER] {{{n}}}\n{lit}\n\
         S:  BODYSTRUCTURE {TEXT_STRUCTURE} {tail})"
    )
}

fn body_fetch(seq: u32, uid: u32) -> String {
    let (hn, header) = literal(HEADER);
    let (mn, mime) = literal("Content-Type: text/plain; charset=utf-8\n\n");
    format!(
        "S: * {seq} FETCH (UID {uid} BODY[1.MIME] {{{mn}}}\n{mime}\n\
         S:  BODY[1] {{11}}\nS: hello box\nS:  BODY[HEADER] {{{hn}}}\n{header}\nS: )"
    )
}

pub(super) fn select(name: &str, validity: u32, exists: u32, uidnext: u32, modseq: u32) -> String {
    format!(
        "C: <tag> SELECT \"{name}\" (CONDSTORE)\n\
         S: * {exists} EXISTS\n\
         S: * OK [UIDVALIDITY {validity}] UIDs valid.\n\
         S: * OK [UIDNEXT {uidnext}] Predicted next UID.\n\
         S: * OK [HIGHESTMODSEQ {modseq}] Highest\n\
         S: <tag> OK [READ-WRITE] {name} selected. (Success)\n"
    )
}

const HEADER_FETCH_ITEMS: &str =
    "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER] BODYSTRUCTURE X-GM-MSGID X-GM-LABELS)";

#[tokio::test]
async fn gmail_keeps_all_mail_spam_and_trash_only() {
    let script = format!(
        "{}C: <tag> LIST \"\" \"*\"\n\
         S: * LIST (\\HasNoChildren) \"/\" \"INBOX\"\n\
         S: * LIST (\\HasNoChildren \\Important) \"/\" \"[Gmail]/Important\"\n\
         S: * LIST (\\HasNoChildren \\Sent) \"/\" \"[Gmail]/Sent Mail\"\n\
         S: * LIST (\\HasNoChildren \\Drafts) \"/\" \"[Gmail]/Drafts\"\n\
         S: * LIST (\\HasNoChildren \\Trash) \"/\" \"[Gmail]/Trash\"\n\
         S: * LIST (\\HasNoChildren \\Junk) \"/\" \"[Gmail]/Spam\"\n\
         S: * LIST (\\HasNoChildren) \"/\" \"Receipts\"\n\
         S: * LIST (\\HasChildren \\Noselect) \"/\" \"[Gmail]\"\n\
         S: * LIST (\\HasNoChildren \\All) \"/\" \"[Gmail]/All Mail\"\n\
         S: <tag> OK Success\n",
        login(GMAIL_CAPS)
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let kept = folders::refresh(&mut conn, &store).await.unwrap();
    let names: Vec<(&str, Option<&str>)> = kept
        .iter()
        .map(|f| (f.name.as_str(), f.role.as_deref()))
        .collect();
    assert_eq!(
        names,
        [
            ("[Gmail]/All Mail", Some("all")),
            ("[Gmail]/Spam", Some("junk")),
            ("[Gmail]/Trash", Some("trash")),
        ]
    );
    drop(conn);
    replay.finish().unwrap();
}

// Expunging from Gmail's label folder would leave the message in All Mail, so a settings
// message is moved to Trash and deleted there.
// What a delete asks first: the Message-ID and the labels of the message.
fn settings_check(uid: u32, message_id: &str, labels: &str) -> String {
    let text = format!("Subject: Alazy settings, do not delete\nMessage-ID: {message_id}\n\n");
    let (n, lit) = literal(&text);
    format!(
        "C: <tag> UID FETCH {uid} (BODY.PEEK[HEADER] X-GM-LABELS)\n\
         S: * 1 FETCH (UID {uid} BODY[HEADER] {{{n}}}\n{lit}\n\
         S:  X-GM-LABELS ({labels}))\n\
         S: <tag> OK Success\n"
    )
}

#[tokio::test]
async fn gmail_deletes_a_settings_message_through_trash() {
    for labels in ["Alazy", "", r"\Important"] {
        gmail_delete_with_labels(labels).await;
    }
}

async fn gmail_delete_with_labels(labels: &str) {
    let script = format!(
        "{}{}C: <tag> UID SEARCH UID 5\n\
         S: * SEARCH 5\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> LIST \"\" \"*\"\n\
         S: * LIST (\\HasNoChildren) \"/\" \"INBOX\"\n\
         S: * LIST (\\HasNoChildren \\Trash) \"/\" \"[Gmail]/Trash\"\n\
         S: <tag> OK Success\n\
         C: <tag> UID MOVE 5 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 5 41] Moved\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> UID STORE 41 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41\n\
         S: <tag> OK Success\n",
        login(GMAIL_CAPS),
        select("Alazy", 7, 1, 6, 10),
        settings_check(5, "<ab12@alazy.invalid>", labels),
        select("[Gmail]/Trash", 9, 1, 42, 20),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let at = crate::blobs::BlobRef {
        validity: 7,
        uid: 5,
    };
    conn.delete_blob("Alazy", at).await.unwrap();
    drop(conn);
    replay.finish().unwrap();
}

// Moving to Trash takes every label off and the expunge there is final, so a message that is
// not plainly a settings message is left alone: the person's own mail that was labelled Alazy,
// and one that carries the Alazy label next to others.
#[tokio::test]
async fn gmail_never_trashes_mail_that_is_not_a_settings_message() {
    for (message_id, labels) in [
        ("<mine@example.com>", "Alazy"),
        ("<mine@example.com>", "\\Inbox Alazy"),
        ("<ab12@alazy.invalid>", "\\Inbox Alazy"),
        ("<ab12@alazy.invalid>", "Receipts"),
    ] {
        let script = format!(
            "{}{}C: <tag> UID SEARCH UID 5\n\
             S: * SEARCH 5\n\
             S: <tag> OK Success\n\
             {}",
            login(GMAIL_CAPS),
            select("Alazy", 7, 1, 6, 10),
            settings_check(5, message_id, labels),
        );
        let replay = serve(&script);
        let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
        let at = crate::blobs::BlobRef {
            validity: 7,
            uid: 5,
        };
        conn.delete_blob("Alazy", at).await.unwrap();
        drop(conn);
        replay.finish().unwrap();
    }
}

// If Trash was made again between the move and the select, the new UID names another message.
#[tokio::test]
async fn gmail_does_not_expunge_in_a_trash_that_was_made_again() {
    let script = format!(
        "{}{}C: <tag> UID SEARCH UID 5\n\
         S: * SEARCH 5\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> LIST \"\" \"*\"\n\
         S: * LIST (\\HasNoChildren \\Trash) \"/\" \"[Gmail]/Trash\"\n\
         S: <tag> OK Success\n\
         C: <tag> UID MOVE 5 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 5 41] Moved\n\
         S: <tag> OK Success\n\
         {}",
        login(GMAIL_CAPS),
        select("Alazy", 7, 1, 6, 10),
        settings_check(5, "<ab12@alazy.invalid>", "Alazy"),
        select("[Gmail]/Trash", 10, 1, 42, 20),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let at = crate::blobs::BlobRef {
        validity: 7,
        uid: 5,
    };
    conn.delete_blob("Alazy", at).await.unwrap();
    drop(conn);
    replay.finish().unwrap();
}

// Only messages with a settings Message-ID are listed, so mail the person put in the folder
// or under the label is neither read as settings nor counted. The ids are read, not searched,
// since Gmail and Exchange match header searches on whole words.
#[tokio::test]
async fn listing_the_settings_folder_keeps_only_settings_message_ids() {
    let id_lines = |uid: u32, id: &str| {
        let (n, lit) = literal(&format!("Message-ID: {id}\n\n"));
        format!(
            "S: * {uid} FETCH (UID {uid} BODY[HEADER.FIELDS (MESSAGE-ID)] {{{n}}}\n{lit}\nS: )\n"
        )
    };
    let script = format!(
        "{}{}C: <tag> UID SEARCH ALL\n\
         S: * SEARCH 3 5 8 9\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])\n\
         {}{}{}{}\
         S: <tag> OK Success\n",
        login(GMAIL_CAPS),
        select("Alazy", 7, 4, 9, 10),
        id_lines(3, "<ab@alazy.invalid>"),
        id_lines(5, "<mine@example.com>"),
        id_lines(8, "<cd@alazy.invalid>"),
        id_lines(9, "<x@alazy.invalid.example.com>"),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let got = conn.list_blobs("Alazy").await.unwrap();
    let uids: Vec<u32> = got.iter().map(|b| b.uid).collect();
    assert_eq!(uids, [3, 8]);
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn listing_an_empty_settings_folder_fetches_nothing() {
    let script = format!(
        "{}{}C: <tag> UID SEARCH ALL\n\
         S: * SEARCH\n\
         S: <tag> OK Success\n",
        login(GMAIL_CAPS),
        select("Alazy", 7, 1, 1, 10),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    assert!(conn.list_blobs("Alazy").await.unwrap().is_empty());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn gmail_syncs_mail_of_the_person_that_carries_the_settings_label() {
    let script = all_mail_script("").replace("Receipts", "Alazy");
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let s = sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    assert_eq!(s.added, 1);
    let f = store.lock().unwrap().folders().unwrap().remove(0);
    let m = rows(&store, &f).remove(0);
    assert!(m.labels.iter().any(|l| l == "Alazy"));
    drop(conn);
    replay.finish().unwrap();
}

fn all_mail_script(extra: &str) -> String {
    all_mail_script_with(extra, "", "")
}

// `before` goes ahead of the header reply and `after` behind the body reply, as the server
// would send them when another client changes flags meanwhile.
fn all_mail_script_with(extra: &str, before: &str, after: &str) -> String {
    let labels = r#"X-GM-MSGID 1750000000000000011 X-GM-LABELS ("\\Inbox" Receipts "&AOQ-ssig")"#;
    format!(
        "{}{}C: <tag> UID SEARCH ALL\n\
         S: * SEARCH 1\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 1 {HEADER_FETCH_ITEMS}\n\
         {before}{}\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 1 (BODY.PEEK[1.MIME] BODY.PEEK[1] BODY.PEEK[HEADER])\n\
         {}\n{after}\
         S: <tag> OK Success\n{extra}",
        login(GMAIL_CAPS),
        select("[Gmail]/All Mail", 5, 1, 2, 1873),
        header_fetch(1, 1, "\\Seen", labels),
        body_fetch(1, 1),
    )
}

#[tokio::test]
async fn gmail_rows_are_keyed_by_msgid_with_their_labels() {
    let replay = serve(&all_mail_script(""));
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let s = sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    assert_eq!(s.added, 1);
    let f = store.lock().unwrap().folders().unwrap().remove(0);
    let m = rows(&store, &f).remove(0);
    assert_eq!(m.gm_msgid, Some(1_750_000_000_000_000_011));
    assert_eq!(m.labels.len(), 3);
    for l in ["\\Inbox", "Receipts", "ässig"] {
        assert!(m.labels.iter().any(|x| x == l), "{l} in {:?}", m.labels);
    }
    assert!(m.flags.seen);
    assert_eq!(m.body_text.as_deref().map(str::trim_end), Some("hello box"));
    assert_eq!(f.sync.highestmodseq, Some(1873));
    assert_eq!(f.sync.uidnext, Some(2));
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn gmail_mail_is_listed_in_the_inbox_and_under_its_label_after_a_sync() {
    let replay = serve(&all_mail_script(""));
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    let store = store.lock().unwrap();

    // The scope the core lists the Inbox through finds what the sync stored.
    let inbox = store.inbox_scope(true).unwrap();
    assert_eq!(store.scope_counts(&inbox).unwrap().total, 1);
    assert_eq!(store.scope_page(&inbox, 0, 50).unwrap().len(), 1);
    let threads = store.scope_threads(&inbox, 0, 50).unwrap();
    assert_eq!((threads.len(), threads[0].messages), (1, 1));

    let mut labels: Vec<_> = store
        .label_counts()
        .unwrap()
        .into_iter()
        .map(|l| (l.label, l.counts.total))
        .collect();
    labels.sort();
    assert_eq!(
        labels,
        [
            ("Receipts".to_string(), 1),
            ("\\Inbox".to_string(), 1),
            ("ässig".to_string(), 1)
        ]
    );
    let receipts = lazymail_store::Scope::Label("Receipts".into());
    assert_eq!(store.scope_page(&receipts, 0, 50).unwrap().len(), 1);
    drop(store);
    drop(conn);
    replay.finish().unwrap();
}
#[tokio::test]
async fn gmail_leaves_the_settings_label_out_of_the_store() {
    // The header of the message is one of ours, so its literal grows by the longer Message-ID.
    let n = literal(HEADER).0;
    let script = all_mail_script("")
        .replace("Receipts", "Alazy")
        .replace("g1@example.com", "g1@alazy.invalid")
        .replacen(&format!("{{{n}}}"), &format!("{{{}}}", n + 2), 1);
    let cut = script.find("C: <tag> UID FETCH 1 (BODY.PEEK").unwrap();
    let replay = serve(&script[..cut]);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let s = sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    assert_eq!(s.added, 0);
    let f = store.lock().unwrap().folders().unwrap().remove(0);
    assert!(rows(&store, &f).is_empty());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn flag_updates_that_arrive_mid_command_are_not_taken_for_answers() {
    // Another client marks UID 7 read while the headers load, and UID 1 while its body loads.
    let script = all_mail_script_with(
        "",
        "S: * 3 FETCH (UID 7 FLAGS (\\Seen))\n",
        "S: * 1 FETCH (UID 1 FLAGS (\\Seen \\Flagged))\n",
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let s = sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    assert_eq!(s.added, 1);
    let f = store.lock().unwrap().folders().unwrap().remove(0);
    let all = rows(&store, &f);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].subject, "Receipt");
    assert_eq!(
        all[0].body_text.as_deref().map(str::trim_end),
        Some("hello box")
    );
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_message_that_moves_folder_keeps_its_row() {
    // The same X-GM-MSGID turns up in Trash with its own UID.
    let trash = format!(
        "{}C: <tag> UID SEARCH ALL\nS: * SEARCH 4\nS: <tag> OK Success\n\
         C: <tag> UID FETCH 4 {HEADER_FETCH_ITEMS}\n{}\nS: <tag> OK Success\n",
        select("[Gmail]/Trash", 8, 1, 5, 99),
        header_fetch(
            1,
            4,
            "\\Seen \\Deleted",
            r#"X-GM-MSGID 1750000000000000011 X-GM-LABELS ("\\Trash")"#
        ),
    );
    let replay = serve(&all_mail_script(&trash));
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    let id = store
        .lock()
        .unwrap()
        .find_by_gm_msgid(1_750_000_000_000_000_011)
        .unwrap()
        .unwrap();
    sync_named(&mut conn, &store, "[Gmail]/Trash", &Policy::default()).await;
    let s = store.lock().unwrap();
    assert_eq!(
        s.find_by_gm_msgid(1_750_000_000_000_000_011).unwrap(),
        Some(id)
    );
    let m = s.message(id).unwrap().unwrap();
    let trash = s
        .folders()
        .unwrap()
        .into_iter()
        .find(|f| f.name == "[Gmail]/Trash")
        .unwrap();
    assert_eq!((m.folder_id, m.uid), (trash.id, Some(4)));
    assert_eq!(m.labels, ["\\Trash"]);
    assert!(m.flags.deleted);
    drop(s);
    drop(conn);
    replay.finish().unwrap();
}

// All Mail looked at again after the message left it (deleted in the web app, say).
fn all_mail_emptied() -> String {
    format!(
        "{}C: <tag> UID FETCH 1:* (FLAGS X-GM-LABELS) (CHANGEDSINCE 1873)\n\
         S: <tag> OK Success\n\
         C: <tag> UID SEARCH UID 2:*\n\
         S: * SEARCH\n\
         S: <tag> OK Success\n\
         C: <tag> UID SEARCH ALL\n\
         S: * SEARCH\n\
         S: <tag> OK Success\n",
        select("[Gmail]/All Mail", 5, 0, 2, 1900)
    )
}

#[tokio::test]
async fn a_message_deleted_elsewhere_keeps_its_row_when_trash_is_synced_after_all_mail() {
    let trash = format!(
        "{}{}C: <tag> UID SEARCH ALL\nS: * SEARCH 4\nS: <tag> OK Success\n\
         C: <tag> UID FETCH 4 {HEADER_FETCH_ITEMS}\n{}\nS: <tag> OK Success\n",
        all_mail_emptied(),
        select("[Gmail]/Trash", 8, 1, 5, 99),
        header_fetch(
            1,
            4,
            "\\Seen",
            r#"X-GM-MSGID 1750000000000000011 X-GM-LABELS ("\\Trash")"#
        ),
    );
    let replay = serve(&all_mail_script(&trash));
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    let id = store
        .lock()
        .unwrap()
        .find_by_gm_msgid(1_750_000_000_000_000_011)
        .unwrap()
        .unwrap();
    sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    sync_named(&mut conn, &store, "[Gmail]/Trash", &Policy::default()).await;
    assert_eq!(crate::sync::drop_unplaced(&store).unwrap(), 0);
    let s = store.lock().unwrap();
    let m = s.message(id).unwrap().unwrap();
    assert_eq!(m.uid, Some(4));
    assert_eq!(m.labels, ["\\Trash"]);
    drop(s);
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_gmail_message_found_in_no_folder_is_dropped_at_the_end() {
    let replay = serve(&all_mail_script(&all_mail_emptied()));
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    sync_named(&mut conn, &store, "[Gmail]/All Mail", &Policy::default()).await;
    let gm = 1_750_000_000_000_000_011;
    assert!(store
        .lock()
        .unwrap()
        .find_by_gm_msgid(gm)
        .unwrap()
        .is_some());
    assert_eq!(crate::sync::drop_unplaced(&store).unwrap(), 1);
    assert!(store
        .lock()
        .unwrap()
        .find_by_gm_msgid(gm)
        .unwrap()
        .is_none());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn gmails_download_limit_ends_the_sync_with_its_own_error() {
    let script = format!(
        "{}{}C: <tag> UID SEARCH ALL\nS: * SEARCH 1\nS: <tag> OK Success\n\
         C: <tag> UID FETCH 1 {HEADER_FETCH_ITEMS}\n\
         S: * BYE [ALERT] Account exceeded command or bandwidth limits. (Failure)\n",
        login(GMAIL_CAPS),
        select("[Gmail]/All Mail", 5, 1, 2, 1873),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let folder = store
        .lock()
        .unwrap()
        .upsert_folder("[Gmail]/All Mail", None)
        .unwrap();
    let err = crate::sync::sync_folder(
        &mut conn,
        &store,
        &folder,
        &Policy::default(),
        0,
        &mut |_| {},
    )
    .await
    .err()
    .unwrap();
    assert!(matches!(err, Error::DownloadLimit), "{err:?}");
    // Nothing is marked done, so the next day's run starts from what is stored.
    let state = store
        .lock()
        .unwrap()
        .folder(folder.id)
        .unwrap()
        .unwrap()
        .sync;
    assert_eq!(state.uidnext, None);
    drop(conn);
    replay.finish().unwrap();
}

type Rig = (
    Imap<StaticTokens>,
    Arc<Mutex<Account>>,
    tokio::sync::mpsc::UnboundedReceiver<Update>,
    Arc<Mutex<SignIn>>,
    TempDir,
);

fn outlook_imap(replay: &ReplayServer, tokens: StaticTokens) -> Rig {
    let account = Arc::new(Mutex::new(Account::new(
        "o1",
        Provider::Microsoft365,
        "u@contoso.example",
        "U",
    )));
    let (dir, store) = store();
    let signin = Arc::new(Mutex::new(SignIn::default()));
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut imap = Imap::new(
        account.clone(),
        None,
        Arc::new(tokens),
        store,
        signin.clone(),
        tx,
    )
    .unwrap()
    .with_tls(trust_anything())
    .verified();
    imap.server = Server {
        user: "u@contoso.example".into(),
        ..server_of(replay, Provider::Microsoft365, false)
    };
    (imap, account, rx, signin, dir)
}

fn xoauth_script(reply: &str) -> String {
    format!(
        "S: * OK The Microsoft Exchange IMAP4 service is ready.\n\
         C: <tag> AUTHENTICATE XOAUTH2\n\
         S: +\n\
         C: {}\n\
         S: <tag> NO {reply}\n",
        xoauth2_base64("u@contoso.example", "access-1")
    )
}

#[tokio::test]
async fn outlook_with_imap_switched_off_moves_the_account_to_graph() {
    let replay = serve(&xoauth_script("User is authenticated but not connected."));
    let tokens = StaticTokens::default();
    tokens.set("o1", Resource::Mail, Ok("access-1".into()));
    let (imap, account, mut rx, signin, _dir) = outlook_imap(&replay, tokens);
    let err = imap.connect().await.err().unwrap();
    assert!(
        matches!(err, Error::Auth(AuthFailure::GraphNeeded)),
        "{err:?}"
    );
    assert_eq!(account.lock().unwrap().mail, MailAccess::Graph);
    assert!(!signin.lock().unwrap().work_paused("o1"));
    match rx.try_recv().unwrap() {
        Update::SignIn(Event::UsesGraph { account_id }) => assert_eq!(account_id, "o1"),
        other => panic!("{other:?}"),
    }
    replay.finish().unwrap();
}

#[tokio::test]
async fn an_expired_microsoft_sign_in_needs_a_new_one_without_asking_the_server() {
    // No token to send: the server is never contacted.
    let replay = serve("S: * OK never used\n");
    let (imap, _account, mut rx, signin, _dir) = outlook_imap(&replay, StaticTokens::default());
    let err = imap.connect().await.err().unwrap();
    assert!(
        matches!(err, Error::Auth(AuthFailure::SignInExpired)),
        "{err:?}"
    );
    assert!(signin.lock().unwrap().work_paused("o1"));
    assert!(matches!(
        rx.try_recv().unwrap(),
        Update::SignIn(Event::NeedsSignIn {
            reason: AuthFailure::SignInExpired,
            ..
        })
    ));
    drop(replay);
}

#[tokio::test]
async fn a_rejected_token_is_a_sign_in_problem_of_the_account() {
    let replay = serve(&xoauth_script("AUTHENTICATE failed."));
    let tokens = StaticTokens::default();
    tokens.set("o1", Resource::Mail, Ok("access-1".into()));
    let (imap, _account, _rx, signin, _dir) = outlook_imap(&replay, tokens);
    let err = imap.connect().await.err().unwrap();
    assert!(matches!(err, Error::Auth(AuthFailure::Rejected)), "{err:?}");
    assert!(signin.lock().unwrap().work_paused("o1"));
    replay.finish().unwrap();
}

pub(super) fn old_server(then: &str) -> String {
    format!(
        "{}C: <tag> SELECT \"INBOX\"\n\
         S: * 3 EXISTS\n\
         S: * OK [UIDVALIDITY 14] UIDVALIDITY value\n\
         S: * OK [UIDNEXT 40] The next unique identifier value\n\
         S: <tag> OK [READ-WRITE] SELECT completed.\n{then}",
        login("IMAP4rev1")
    )
}

pub(super) fn with_message(store: &Arc<Mutex<Store>>, uid: u32) -> (i64, i64) {
    let s = store.lock().unwrap();
    let inbox = s.upsert_folder("INBOX", Some("inbox")).unwrap();
    let archive = s.upsert_folder("Archive", Some("archive")).unwrap();
    let id = s
        .insert_message(&NewMessage {
            folder_id: inbox.id,
            uid: Some(uid),
            subject: "old".into(),
            message_id: Some("g1@example.com".into()),
            body_text: Some("hello box".into()),
            flags: Flags::default(),
            ..Default::default()
        })
        .unwrap();
    (id, archive.id)
}

#[tokio::test]
async fn a_server_without_move_or_uidplus_copies_then_expunges() {
    // Such a server says nothing about the new UID, so the row waits in the new folder until
    // that folder is synced and shows the same Message-ID.
    let archive_sync = format!(
        "C: <tag> SELECT \"Archive\"\n\
         S: * 1 EXISTS\n\
         S: * OK [UIDVALIDITY 22] UIDVALIDITY value\n\
         S: * OK [UIDNEXT 8] The next unique identifier value\n\
         S: <tag> OK [READ-WRITE] SELECT completed.\n\
         C: <tag> UID SEARCH ALL\n\
         S: * SEARCH 7\n\
         S: <tag> OK SEARCH completed.\n\
         C: <tag> UID FETCH 7 (UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER] BODYSTRUCTURE)\n\
         {}\n\
         S: <tag> OK FETCH completed.\n",
        header_fetch(1, 7, "\\Seen", "")
    );
    let script = old_server(&format!(
        "C: <tag> UID SEARCH DELETED\n\
         S: * SEARCH\n\
         S: <tag> OK SEARCH completed.\n\
         C: <tag> UID COPY 38 \"Archive\"\n\
         S: <tag> OK COPY completed.\n\
         C: <tag> UID STORE 38 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK STORE completed.\n\
         C: <tag> EXPUNGE\n\
         S: * 3 EXPUNGE\n\
         S: <tag> OK EXPUNGE completed.\n{archive_sync}"
    ));
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let (_dir, store) = store();
    let (id, archive) = with_message(&store, 38);
    let moved = conn.move_message(&store, id, archive, 1000).await.unwrap();
    assert!(moved.is_none());
    let m = store.lock().unwrap().message(id).unwrap().unwrap();
    assert_eq!((m.folder_id, m.uid), (archive, None));
    let undo = store.lock().unwrap().undo_entries(1001).unwrap();
    let u: crate::MoveUndo = serde_json::from_slice(&undo[0].payload).unwrap();
    assert_eq!(u.rfc_message_id.as_deref(), Some("g1@example.com"));
    assert_eq!((u.from_uid, u.to_uid, u.to_uidvalidity), (38, None, None));

    let s = sync_named(&mut conn, &store, "Archive", &Policy::default()).await;
    assert_eq!(s.added, 0);
    let m = store.lock().unwrap().message(id).unwrap().unwrap();
    assert_eq!((m.folder_id, m.uid), (archive, Some(7)));
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn without_uidplus_other_deleted_messages_are_not_expunged_with_ours() {
    let script = old_server(
        "C: <tag> UID SEARCH DELETED\n\
         S: * SEARCH 12\n\
         S: <tag> OK SEARCH completed.\n",
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let (_dir, store) = store();
    let (id, archive) = with_message(&store, 38);
    let err = conn
        .move_message(&store, id, archive, 1000)
        .await
        .err()
        .unwrap();
    assert!(matches!(err, Error::Refused(_)), "{err:?}");
    // Nothing was copied, and the row stays where it was.
    assert_eq!(
        store.lock().unwrap().message(id).unwrap().unwrap().uid,
        Some(38)
    );
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_folder_that_answers_oddly_does_not_stop_the_others() {
    let script = format!(
        "S: * OK The Microsoft Exchange IMAP4 service is ready.\n\
         C: <tag> AUTHENTICATE XOAUTH2\n\
         S: +\n\
         C: {}\n\
         S: <tag> OK [CAPABILITY IMAP4rev1] authenticated\n\
         C: <tag> CAPABILITY\n\
         S: * CAPABILITY IMAP4rev1\n\
         S: <tag> OK done\n\
         C: <tag> LIST \"\" \"*\"\n\
         S: * LIST () \"/\" \"INBOX\"\n\
         S: * LIST () \"/\" \"Archive\"\n\
         S: <tag> OK done\n\
         C: <tag> SELECT \"INBOX\"\n\
         S: * 0 EXISTS\n\
         S: <tag> OK [READ-WRITE] done\n\
         C: <tag> SELECT \"Archive\"\n\
         S: * 0 EXISTS\n\
         S: * OK [UIDVALIDITY 5] ok\n\
         S: * OK [UIDNEXT 1] ok\n\
         S: <tag> OK [READ-WRITE] done\n\
         C: <tag> UID SEARCH ALL\n\
         S: * SEARCH\n\
         S: <tag> OK done\n",
        xoauth2_base64("u@contoso.example", "access-1")
    );
    let replay = serve(&script);
    let tokens = StaticTokens::default();
    tokens.set("o1", Resource::Mail, Ok("access-1".into()));
    let (imap, _account, mut rx, _signin, _dir) = outlook_imap(&replay, tokens);
    let mut conn = imap.connect().await.unwrap();
    imap.sync_all(&mut conn).await.unwrap();
    let mut seen = Vec::new();
    while let Ok(u) = rx.try_recv() {
        match u {
            Update::FolderFailed { folder, .. } => seen.push(format!("failed {folder}")),
            Update::Synced { folder, .. } => seen.push(format!("synced {folder}")),
            _ => {}
        }
    }
    assert_eq!(seen, ["failed INBOX", "synced Archive"]);
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn mail_announced_before_the_idle_go_ahead_is_not_slept_through() {
    let script = format!(
        "{}C: <tag> IDLE\n\
         S: * 5 EXISTS\n\
         S: + idling\n\
         C: DONE\n\
         S: <tag> OK Idle terminated\n",
        login(GMAIL_CAPS)
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let end = conn
        .idle(std::time::Duration::from_secs(30), &crate::Stop::new())
        .await
        .unwrap();
    assert_eq!(end, crate::conn::IdleEnd::Changed);
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_stop_ends_a_sync_that_is_waiting_on_the_server() {
    let script = format!(
        "S: * OK The Microsoft Exchange IMAP4 service is ready.\n\
         C: <tag> AUTHENTICATE XOAUTH2\n\
         S: +\n\
         C: {}\n\
         S: <tag> OK [CAPABILITY IMAP4rev1] authenticated\n\
         C: <tag> CAPABILITY\n\
         S: * CAPABILITY IMAP4rev1\n\
         S: <tag> OK done\n\
         C: <tag> SELECT \"INBOX\"\n\
         S: * 0 EXISTS\n\
         S: * OK [UIDVALIDITY 5] ok\n\
         S: * OK [UIDNEXT 1] ok\n\
         S: <tag> OK [READ-WRITE] done\n\
         C: <tag> LIST \"\" \"*\"\n\
         C: <tag> never answered\n",
        xoauth2_base64("u@contoso.example", "access-1")
    );
    let replay = serve(&script);
    let tokens = StaticTokens::default();
    tokens.set("o1", Resource::Mail, Ok("access-1".into()));
    let (imap, _account, _rx, _signin, _dir) = outlook_imap(&replay, tokens);
    let imap = Arc::new(imap);
    let stop = crate::Stop::new();
    let task = {
        let (imap, stop) = (imap.clone(), stop.clone());
        tokio::spawn(async move { imap.run(&stop).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    stop.stop();
    tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .expect("run ends while the server is silent")
        .unwrap();
    drop(replay);
}

#[tokio::test]
async fn gmails_download_limit_at_sign_in_waits_for_the_next_day() {
    let script = "S: * OK server ready\n\
                  C: <tag> LOGIN \"u\" \"pw\"\n\
                  S: <tag> NO [ALERT] Account exceeded command or bandwidth limits. (Failure)\n";
    let replay = serve(script);
    let err = open(&replay, Provider::Gmail, true).await.err().unwrap();
    assert!(matches!(err, Error::DownloadLimit), "{err:?}");
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_session_whose_inbox_will_not_select_still_syncs_the_other_folders() {
    let script = format!(
        "S: * OK The Microsoft Exchange IMAP4 service is ready.\n\
         C: <tag> AUTHENTICATE XOAUTH2\n\
         S: +\n\
         C: {}\n\
         S: <tag> OK [CAPABILITY IMAP4rev1] authenticated\n\
         C: <tag> CAPABILITY\n\
         S: * CAPABILITY IMAP4rev1\n\
         S: <tag> OK done\n\
         C: <tag> SELECT \"INBOX\"\n\
         S: * 0 EXISTS\n\
         S: <tag> OK [READ-WRITE] done\n\
         C: <tag> LIST \"\" \"*\"\n\
         S: * LIST () \"/\" \"INBOX\"\n\
         S: * LIST () \"/\" \"Archive\"\n\
         S: <tag> OK done\n\
         C: <tag> SELECT \"INBOX\"\n\
         S: * 0 EXISTS\n\
         S: <tag> OK [READ-WRITE] done\n\
         C: <tag> SELECT \"Archive\"\n\
         S: * 0 EXISTS\n\
         S: * OK [UIDVALIDITY 5] ok\n\
         S: * OK [UIDNEXT 1] ok\n\
         S: <tag> OK [READ-WRITE] done\n\
         C: <tag> UID SEARCH ALL\n\
         S: * SEARCH\n\
         S: <tag> OK done\n\
         C: <tag> SELECT \"INBOX\"\n\
         S: * 0 EXISTS\n\
         S: <tag> OK [READ-WRITE] done\n",
        xoauth2_base64("u@contoso.example", "access-1")
    );
    let replay = serve(&script);
    let tokens = StaticTokens::default();
    tokens.set("o1", Resource::Mail, Ok("access-1".into()));
    let (imap, _account, mut rx, _signin, _dir) = outlook_imap(&replay, tokens);
    let imap = Arc::new(imap);
    let stop = crate::Stop::new();
    let task = {
        let (imap, stop) = (imap.clone(), stop.clone());
        tokio::spawn(async move { imap.run(&stop).await })
    };
    let mut seen = Vec::new();
    while seen.len() < 2 {
        let update = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("the session syncs without waiting for a retry")
            .unwrap();
        match update {
            Update::FolderFailed { folder, .. } => seen.push(format!("failed {folder}")),
            Update::Synced { folder, .. } => seen.push(format!("synced {folder}")),
            _ => {}
        }
    }
    assert_eq!(seen, ["failed INBOX", "synced Archive"]);
    stop.stop();
    tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    drop(replay);
}

#[tokio::test]
async fn a_message_the_server_cannot_fetch_does_not_hold_back_the_folder() {
    let items = "BODY.PEEK[1.MIME] BODY.PEEK[1] BODY.PEEK[HEADER]";
    let script = format!(
        "{}C: <tag> SELECT \"Inbox\"\n\
         S: * 2 EXISTS\n\
         S: * OK [UIDVALIDITY 5] ok\n\
         S: * OK [UIDNEXT 3] ok\n\
         S: <tag> OK [READ-WRITE] done\n\
         C: <tag> UID SEARCH ALL\n\
         S: * SEARCH 1 2\n\
         S: <tag> OK done\n\
         C: <tag> UID FETCH 1:2 (UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER] BODYSTRUCTURE)\n\
         {}\n{}\n\
         S: <tag> OK done\n\
         C: <tag> UID FETCH 1:2 ({items})\n\
         S: <tag> NO The message could not be converted to an RFC-822 compatible format.\n\
         C: <tag> UID FETCH 2 ({items})\n\
         {}\n\
         S: <tag> OK done\n\
         C: <tag> UID FETCH 1 ({items})\n\
         S: <tag> NO The message could not be converted to an RFC-822 compatible format.\n",
        login("IMAP4rev1"),
        header_fetch(1, 1, "", ""),
        header_fetch(2, 2, "", ""),
        body_fetch(2, 2),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let (_dir, store) = store();
    let s = sync_named(&mut conn, &store, "Inbox", &Policy::default()).await;
    assert_eq!(s.added, 2);
    let f = store.lock().unwrap().folders().unwrap().remove(0);
    let mut m = rows(&store, &f);
    m.sort_by_key(|m| m.uid);
    assert_eq!(m[0].body_text, None);
    assert!(m[1].body_text.is_some());
    assert_eq!(f.sync.uidnext, Some(3));
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_moved_message_that_never_shows_up_in_its_new_folder_is_dropped() {
    // Another client emptied the folder before the move's UID was ever learned.
    let script = format!(
        "{}C: <tag> SELECT \"Archive\"\n\
         S: * 0 EXISTS\n\
         S: * OK [UIDVALIDITY 22] ok\n\
         S: * OK [UIDNEXT 8] ok\n\
         S: <tag> OK [READ-WRITE] done\n\
         C: <tag> UID SEARCH ALL\n\
         S: * SEARCH\n\
         S: <tag> OK done\n",
        login("IMAP4rev1")
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let (_dir, store) = store();
    let folder = store
        .lock()
        .unwrap()
        .upsert_folder("Archive", Some("archive"))
        .unwrap();
    for message_id in [Some("g1@example.com".to_string()), None] {
        store
            .lock()
            .unwrap()
            .insert_message(&NewMessage {
                folder_id: folder.id,
                uid: None,
                subject: "moved".into(),
                message_id,
                ..Default::default()
            })
            .unwrap();
    }
    let s = sync_named(&mut conn, &store, "Archive", &Policy::default()).await;
    assert_eq!(s.removed, 2);
    assert!(store
        .lock()
        .unwrap()
        .unplaced(folder.id)
        .unwrap()
        .is_empty());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_server_that_stops_answering_during_sign_in_times_out() {
    let script = "S: * OK server ready\n\
                  C: <tag> LOGIN \"u\" \"pw\"\n\
                  C: <tag> never answered\n";
    let replay = serve(script);
    let err = Connection::open_within(
        std::time::Duration::from_secs(1),
        &server_of(&replay, Provider::Other, false),
        &Credential::Password("pw".into()),
        &trust_anything(),
        true,
    )
    .await
    .err()
    .unwrap();
    assert!(
        matches!(&err, Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut),
        "{err:?}"
    );
    drop(replay);
}

#[tokio::test]
async fn gmails_download_limit_before_the_idle_go_ahead_is_not_a_plain_disconnect() {
    let script = format!(
        "{}C: <tag> IDLE\n\
         S: * BYE [ALERT] Account exceeded command or bandwidth limits.\n",
        login(GMAIL_CAPS)
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let err = conn
        .idle(std::time::Duration::from_secs(30), &crate::Stop::new())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::DownloadLimit), "{err:?}");
    drop(replay);
}

#[tokio::test]
async fn gmail_labels_are_added_and_removed_in_one_message_row() {
    let script = old_server(
        "C: <tag> UID STORE 38 +X-GM-LABELS.SILENT (\"Receipts\" \"Caf&AOk-\")\n\
         S: <tag> OK STORE completed.\n\
         C: <tag> UID STORE 38 -X-GM-LABELS.SILENT (\\Inbox)\n\
         S: <tag> OK STORE completed.\n",
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let (_dir, store) = store();
    let (id, _) = with_message(&store, 38);
    store
        .lock()
        .unwrap()
        .set_labels(id, &["\\Inbox".into()])
        .unwrap();
    conn.set_gmail_labels(
        &store,
        id,
        &["Receipts".into(), "Café".into()],
        &["\\Inbox".into()],
    )
    .await
    .unwrap();
    assert_eq!(
        store.lock().unwrap().labels(id).unwrap(),
        vec!["Café".to_string(), "Receipts".to_string()]
    );
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn keywords_are_set_and_cleared_and_bad_ones_refused() {
    let script = old_server(
        "C: <tag> UID STORE 38 +FLAGS.SILENT (Alazy-Receipts)\n\
         S: <tag> OK STORE completed.\n\
         C: <tag> UID STORE 38 -FLAGS.SILENT (Alazy-Receipts)\n\
         S: <tag> OK STORE completed.\n",
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let (_dir, store) = store();
    let (id, _) = with_message(&store, 38);
    conn.set_keyword(&store, id, "Alazy-Receipts", true)
        .await
        .unwrap();
    conn.set_keyword(&store, id, "Alazy-Receipts", false)
        .await
        .unwrap();
    assert!(conn
        .set_keyword(&store, id, "has space", true)
        .await
        .is_err());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn an_unrecorded_move_leaves_the_undo_log_alone() {
    let script = old_server(
        "C: <tag> UID SEARCH DELETED\n\
         S: * SEARCH\n\
         S: <tag> OK SEARCH completed.\n\
         C: <tag> UID COPY 38 \"Archive\"\n\
         S: <tag> OK COPY completed.\n\
         C: <tag> UID STORE 38 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK STORE completed.\n\
         C: <tag> EXPUNGE\n\
         S: * 3 EXPUNGE\n\
         S: <tag> OK EXPUNGE completed.\n",
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let (_dir, store) = store();
    let (id, archive) = with_message(&store, 38);
    let (_, undo) = conn.move_unrecorded(&store, id, archive).await.unwrap();
    assert_eq!((undo.from_uid, undo.to_folder), (38, archive));
    assert!(store.lock().unwrap().undo_entries(0).unwrap().is_empty());
    drop(conn);
    replay.finish().unwrap();
}
