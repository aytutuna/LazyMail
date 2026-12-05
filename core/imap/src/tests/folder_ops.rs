//! Deleting for good, and making, renaming, emptying and deleting folders and Gmail labels.

use std::sync::{Arc, Mutex};

use lazymail_accounts::Provider;
use lazymail_store::{NewMessage, Store};

use super::transcripts::{login, old_server, open, select, serve, store, with_message, GMAIL_CAPS};
use crate::Error;

/// A Gmail message in All Mail with uid 38 and a Trash folder next to it.
fn gmail_message(store: &Arc<Mutex<Store>>) -> (i64, i64) {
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
            labels: vec!["\\Inbox".into()],
            body_text: Some("hello box".into()),
            ..Default::default()
        })
        .unwrap();
    (id, trash.id)
}

#[tokio::test]
async fn gmail_deletes_for_good_only_after_moving_the_message_to_trash() {
    let script = format!(
        "{}{}C: <tag> UID MOVE 38 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 38 41] Moved\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> UID STORE 41 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41\n\
         S: <tag> OK Success\n",
        login(GMAIL_CAPS),
        select("[Gmail]/All Mail", 5, 1, 39, 10),
        select("[Gmail]/Trash", 9, 1, 42, 20),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let (id, trash) = gmail_message(&store);
    conn.delete_forever(&store, id, Some(trash)).await.unwrap();
    assert!(store.lock().unwrap().message(id).unwrap().is_none());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn gmail_expunges_a_message_that_is_in_trash_without_moving_it() {
    let script = format!(
        "{}{}C: <tag> UID STORE 41 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41\n\
         S: <tag> OK Success\n",
        login(GMAIL_CAPS),
        select("[Gmail]/Trash", 9, 1, 42, 20),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let (id, trash) = gmail_message(&store);
    store
        .lock()
        .unwrap()
        .move_message(id, trash, Some(41))
        .unwrap();
    conn.delete_forever(&store, id, Some(trash)).await.unwrap();
    assert!(store.lock().unwrap().message(id).unwrap().is_none());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn gmail_without_a_trash_folder_deletes_nothing() {
    let replay = serve(&login(GMAIL_CAPS));
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let (id, _) = gmail_message(&store);
    let err = conn.delete_forever(&store, id, None).await.err().unwrap();
    assert!(matches!(err, Error::Refused(_)), "{err:?}");
    assert!(store.lock().unwrap().message(id).unwrap().is_some());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn other_servers_delete_for_good_where_the_message_is() {
    let script = old_server(
        "C: <tag> UID SEARCH DELETED\n\
         S: * SEARCH\n\
         S: <tag> OK SEARCH completed.\n\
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
    conn.delete_forever(&store, id, Some(archive))
        .await
        .unwrap();
    assert!(store.lock().unwrap().message(id).unwrap().is_none());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_gmail_label_is_made_renamed_and_deleted_on_the_server_and_on_its_messages() {
    let script = format!(
        "{}C: <tag> CREATE \"Receipts\"\n\
         S: <tag> OK Success\n\
         C: <tag> RENAME \"Receipts\" \"Bills\"\n\
         S: <tag> OK Success\n\
         C: <tag> DELETE \"Bills\"\n\
         S: <tag> OK Success\n",
        login(GMAIL_CAPS)
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let (id, _) = gmail_message(&store);
    store
        .lock()
        .unwrap()
        .set_labels(id, &["\\Inbox".into(), "Receipts".into()])
        .unwrap();

    // A label is not a folder of the store.
    assert!(conn
        .make_folder(&store, "Receipts")
        .await
        .unwrap()
        .is_none());
    let folders = store.lock().unwrap().folders().unwrap().len();
    // Until a message carries it, the label is kept by name.
    assert_eq!(store.lock().unwrap().label_names().unwrap(), ["Receipts"]);

    conn.rename_folder(&store, None, "Receipts", "Bills")
        .await
        .unwrap();
    assert_eq!(store.lock().unwrap().label_names().unwrap(), ["Bills"]);
    assert_eq!(
        store.lock().unwrap().labels(id).unwrap(),
        vec!["Bills".to_string(), "\\Inbox".to_string()]
    );
    conn.delete_folder(&store, None, "Bills").await.unwrap();
    assert_eq!(
        store.lock().unwrap().labels(id).unwrap(),
        vec!["\\Inbox".to_string()]
    );
    assert_eq!(store.lock().unwrap().folders().unwrap().len(), folders);
    assert!(store.lock().unwrap().label_names().unwrap().is_empty());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_folder_is_made_renamed_emptied_and_deleted() {
    let script = format!(
        "{}C: <tag> CREATE \"Archive\"\n\
         S: <tag> OK Success\n\
         C: <tag> LIST \"\" \"*\"\n\
         S: * LIST (\\HasChildren) \".\" \"Archive\"\n\
         S: * LIST (\\HasNoChildren) \".\" \"Archive.2024\"\n\
         S: <tag> OK Success\n\
         C: <tag> RENAME \"Archive\" \"Old\"\n\
         S: <tag> OK Success\n\
         {}\
         C: <tag> STORE 1:* +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> EXPUNGE\n\
         S: <tag> OK Success\n\
         C: <tag> LIST \"\" \"*\"\n\
         S: * LIST (\\HasChildren) \".\" \"Old\"\n\
         S: * LIST (\\HasNoChildren) \".\" \"Old.2024\"\n\
         S: <tag> OK Success\n\
         C: <tag> DELETE \"Old.2024\"\n\
         S: <tag> OK Success\n\
         C: <tag> DELETE \"Old\"\n\
         S: <tag> OK Success\n",
        login("IMAP4rev1"),
        select("Old", 3, 1, 40, 0).replace(" (CONDSTORE)", ""),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let (_dir, store) = store();
    let made = conn.make_folder(&store, "Archive").await.unwrap().unwrap();
    assert_eq!(made.role.as_deref(), Some("archive"));
    let kid = store
        .lock()
        .unwrap()
        .upsert_folder("Archive.2024", None)
        .unwrap();
    conn.rename_folder(&store, Some(made.id), "Archive", "Old")
        .await
        .unwrap();
    assert_eq!(
        store.lock().unwrap().folder(kid.id).unwrap().unwrap().name,
        "Old.2024"
    );
    let id = {
        let s = store.lock().unwrap();
        assert_eq!(s.folder(made.id).unwrap().unwrap().name, "Old");
        s.insert_message(&NewMessage {
            folder_id: made.id,
            uid: Some(40),
            subject: "kept".into(),
            body_text: Some("x".into()),
            ..Default::default()
        })
        .unwrap()
    };
    assert_eq!(
        conn.empty_folder(&store, made.id, true).await.unwrap(),
        Ok(1)
    );
    assert!(store.lock().unwrap().message(id).unwrap().is_none());
    conn.delete_folder(&store, Some(made.id), "Old")
        .await
        .unwrap();
    assert!(store.lock().unwrap().folder(made.id).unwrap().is_none());
    assert!(store.lock().unwrap().folder(kid.id).unwrap().is_none());
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn the_count_is_what_the_server_selects_and_a_folder_that_cannot_be_selected_holds_none() {
    let script = format!(
        "{}{}C: <tag> SELECT \"Parent\"\n\
         S: <tag> NO [NONEXISTENT] Mailbox doesn't exist\n",
        login("IMAP4rev1"),
        select("Trash", 3, 7, 40, 0).replace(" (CONDSTORE)", ""),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    assert_eq!(conn.message_count("Trash").await.unwrap(), 7);
    assert_eq!(conn.message_count("Parent").await.unwrap(), 0);
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn a_refusal_that_is_not_about_the_folder_is_not_taken_for_an_empty_folder() {
    let script = format!(
        "{}C: <tag> SELECT \"Trash\"\n\
         S: <tag> NO [INUSE] Mailbox is locked by another session\n\
         C: <tag> LIST \"\" \"*\"\n\
         S: * LIST (\\HasNoChildren) \".\" \"Trash\"\n\
         S: <tag> OK Success\n\
         C: <tag> SELECT \"Parent\"\n\
         S: <tag> NO Mailbox is not selectable\n\
         C: <tag> LIST \"\" \"*\"\n\
         S: * LIST (\\HasChildren \\Noselect) \".\" \"Parent\"\n\
         S: <tag> OK Success\n",
        login("IMAP4rev1"),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    let e = conn.message_count("Trash").await.unwrap_err();
    assert!(matches!(e, Error::Refused(_)), "{e:?}");
    // A folder that only holds other folders has no mail to ask about.
    assert_eq!(conn.message_count("Parent").await.unwrap(), 0);
    drop(conn);
    replay.finish().unwrap();
}

/// A header fetch reply whose literal is `text`, with the lines as the transcript wants them.
fn header_reply(uid: u32, text: &str, labels: &str) -> String {
    let n = text.replace('\n', "\r\n").len();
    let inner = text.strip_suffix('\n').unwrap_or(text);
    let lines: Vec<String> = inner.split('\n').map(|l| format!("S: {l}")).collect();
    format!(
        "S: * {uid} FETCH (UID {uid} BODY[HEADER.FIELDS (MESSAGE-ID)] {{{n}}}\n{}\nS:  X-GM-LABELS ({labels}))\n",
        lines.join("\n")
    )
}

fn plain_header(uid: u32) -> String {
    header_reply(
        uid,
        &format!("Message-ID: <m{uid}@example.com>\n\n"),
        "Spam",
    )
}

#[tokio::test]
async fn gmail_empties_a_big_trash_in_chunks_of_200_uids() {
    let uids: Vec<u32> = (1..=250).map(|n| n * 2_000_003).collect();
    let list = |u: &[u32]| u.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let mut script = format!(
        "{}{}C: <tag> UID SEARCH ALL\nS: * SEARCH {}\nS: <tag> OK Success\n\
         C: <tag> UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)] X-GM-LABELS)\n",
        login(GMAIL_CAPS),
        select("[Gmail]/Trash", 9, 250, 600_000_000, 10),
        uids.iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(" "),
    );
    for u in &uids {
        script += &plain_header(*u);
    }
    script += "S: <tag> OK Success\n";
    for chunk in uids.chunks(200) {
        let set = list(chunk);
        script += &format!(
            "C: <tag> UID STORE {set} +FLAGS.SILENT (\\Deleted)\nS: <tag> OK Success\n\
             C: <tag> UID EXPUNGE {set}\nS: <tag> OK Success\n"
        );
    }
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let trash = store
        .lock()
        .unwrap()
        .upsert_folder("[Gmail]/Trash", Some("trash"))
        .unwrap();
    assert_eq!(
        conn.empty_folder(&store, trash.id, true).await.unwrap(),
        Ok(250)
    );
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn gmail_deletes_a_message_with_an_empty_header_and_leaves_one_that_was_not_returned() {
    let script = format!(
        "{}{}C: <tag> UID SEARCH ALL\nS: * SEARCH 5 6 7\nS: <tag> OK Success\n\
         C: <tag> UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)] X-GM-LABELS)\n\
         {}{}S: <tag> OK Success\n\
         C: <tag> UID STORE 5 +FLAGS.SILENT (\\Deleted)\nS: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 5\nS: <tag> OK Success\n",
        login(GMAIL_CAPS),
        select("[Gmail]/Trash", 9, 3, 8, 10),
        header_reply(5, "\n", "Spam"),
        header_reply(7, "Message-ID: <ab12@alazy.invalid>\n\n", "Alazy"),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let trash = store
        .lock()
        .unwrap()
        .upsert_folder("[Gmail]/Trash", Some("trash"))
        .unwrap();
    assert_eq!(
        conn.empty_folder(&store, trash.id, true).await.unwrap(),
        Ok(1)
    );
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn gmail_empties_spam_of_a_message_with_a_forged_settings_id() {
    let script = format!(
        "{}{}C: <tag> UID SEARCH ALL\nS: * SEARCH 5 7\nS: <tag> OK Success\n\
         C: <tag> UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)] X-GM-LABELS)\n\
         {}{}S: <tag> OK Success\n\
         C: <tag> UID STORE 5 +FLAGS.SILENT (\\Deleted)\nS: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 5\nS: <tag> OK Success\n",
        login(GMAIL_CAPS),
        select("[Gmail]/Spam", 9, 2, 8, 10),
        header_reply(5, "Message-ID: <x@alazy.invalid>\n\n", "Spam"),
        header_reply(7, "Message-ID: <ab12@alazy.invalid>\n\n", "Spam Alazy"),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let (_dir, store) = store();
    let spam = store
        .lock()
        .unwrap()
        .upsert_folder("[Gmail]/Spam", Some("junk"))
        .unwrap();
    assert_eq!(
        conn.empty_folder(&store, spam.id, true).await.unwrap(),
        Ok(1)
    );
    drop(conn);
    replay.finish().unwrap();
}

#[tokio::test]
async fn folders_inside_are_counted_without_selecting_them() {
    let list = "S: * LIST (\\HasChildren) \".\" \"Work\"\n\
         S: * LIST (\\HasNoChildren) \".\" \"Work.Acme\"\n\
         S: * LIST (\\HasChildren \\Noselect) \".\" \"Work.Old\"\n\
         S: <tag> OK Success\n";
    let script = format!(
        "{}C: <tag> LIST \"\" \"*\"\n{list}\
         C: <tag> STATUS \"Work.Acme\" (MESSAGES)\n\
         S: * STATUS \"Work.Acme\" (MESSAGES 4)\n\
         S: <tag> OK Success\n\
         C: <tag> STATUS \"Work.Old\" (MESSAGES)\n\
         S: <tag> NO Mailbox is not selectable\n\
         C: <tag> LIST \"\" \"*\"\n{list}{}",
        login("IMAP4rev1"),
        select("Work", 3, 2, 40, 0).replace(" (CONDSTORE)", ""),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Other, false).await.unwrap();
    assert_eq!(conn.holds_inside("Work").await.unwrap(), (6, 2));
    drop(conn);
    replay.finish().unwrap();
}
