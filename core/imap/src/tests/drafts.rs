use lazymail_accounts::Provider;

use super::transcripts::{literal, login, open, select, serve, GMAIL_CAPS};

const LIST: &str = "C: <tag> LIST \"\" \"*\"\n\
    S: * LIST (\\HasNoChildren) \"/\" \"INBOX\"\n\
    S: * LIST (\\HasNoChildren \\Drafts) \"/\" \"[Gmail]/Drafts\"\n\
    S: * LIST (\\HasNoChildren \\Trash) \"/\" \"[Gmail]/Trash\"\n\
    S: <tag> OK Success\n";

fn id_lines(uid: u32, id: &str) -> String {
    id_lines_with(uid, id, "\\Draft")
}

fn id_lines_with(uid: u32, id: &str, flags: &str) -> String {
    let (n, lit) = literal(&format!("Message-ID: {id}\n\n"));
    format!("S: * {uid} FETCH (UID {uid} FLAGS ({flags}) BODY[HEADER.FIELDS (MESSAGE-ID)] {{{n}}}\n{lit}\nS: )\n")
}

// Gmail keeps a draft under its Drafts label, so the draft goes into that folder with the
// \Draft flag, and the earlier copy leaves through Trash, since expunging from a label only
// takes the label off.
#[tokio::test]
async fn gmail_saves_a_draft_and_replaces_the_earlier_copy() {
    let raw = "Subject: plan\r\nMessage-ID: <new@x.test>\r\n\r\nhi";
    let script = format!(
        "{login}{LIST}\
         C: <tag> APPEND \"[Gmail]/Drafts\" (\\Seen \\Draft) {{{len}}}\n\
         S: + Ready\n\
         C: Subject: plan\n\
         C: Message-ID: <new@x.test>\n\
         C:\n\
         C: hi\n\
         S: <tag> OK [APPENDUID 5 77] Success\n\
         {drafts}\
         C: <tag> UID SEARCH HEADER Message-ID \"old@x.test\"\n\
         S: * SEARCH 7\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 7 (UID FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])\n\
         {old}\
         S: <tag> OK Success\n\
         {LIST}\
         C: <tag> UID MOVE 7 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 7 41] Moved\n\
         S: <tag> OK Success\n\
         {trash}\
         C: <tag> UID STORE 41 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41\n\
         S: <tag> OK Success\n\
         {drafts}",
        login = login(GMAIL_CAPS),
        len = raw.len(),
        old = id_lines(7, "<old@x.test>"),
        drafts = select("[Gmail]/Drafts", 5, 2, 78, 10),
        trash = select("[Gmail]/Trash", 9, 1, 42, 20),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    conn.save_draft(raw.as_bytes(), Some("<old@x.test>"))
        .await
        .unwrap();
    drop(conn);
    replay.finish().unwrap();
}

// A message that is not marked as a draft any more is the person's own and stays, so the search
// finds nothing to remove.
#[tokio::test]
async fn a_draft_that_was_sent_since_is_not_removed() {
    let script = format!(
        "{login}{LIST}{drafts}\
         C: <tag> UID SEARCH HEADER Message-ID \"old@x.test\"\n\
         S: * SEARCH\n\
         S: <tag> OK Success\n",
        login = login(GMAIL_CAPS),
        drafts = select("[Gmail]/Drafts", 5, 1, 78, 10),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    conn.remove_draft("old@x.test").await.unwrap();
    drop(conn);
    replay.finish().unwrap();
}
// What the HEADER search matches is part of a Message-ID, so a hit is read back and left alone
// unless its whole id is the one asked for.
#[tokio::test]
async fn a_draft_whose_id_only_contains_the_requested_one_is_left_alone() {
    let script = format!(
        "{login}{LIST}{drafts}\
         C: <tag> UID SEARCH HEADER Message-ID \"1@x.test\"\n\
         S: * SEARCH 7 8\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 7:8 (UID FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])\n\
         {longer}{exact}\
         S: <tag> OK Success\n\
         {LIST}\
         C: <tag> UID MOVE 8 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 8 41] Moved\n\
         S: <tag> OK Success\n\
         {trash}\
         C: <tag> UID STORE 41 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41\n\
         S: <tag> OK Success\n\
         {drafts}",
        login = login(GMAIL_CAPS),
        drafts = select("[Gmail]/Drafts", 5, 2, 78, 10),
        trash = select("[Gmail]/Trash", 9, 1, 42, 20),
        longer = id_lines(7, "<11@x.test>"),
        exact = id_lines(8, "<1@x.test>"),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    conn.remove_draft("<1@x.test>").await.unwrap();
    drop(conn);
    replay.finish().unwrap();
}

// An empty id would match every message in a header search, so it never reaches the server.
#[tokio::test]
async fn an_empty_message_id_removes_and_replaces_nothing() {
    let script = login(GMAIL_CAPS);
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    for id in ["", "<>", "  ", " < > "] {
        assert!(conn.remove_draft(id).await.is_err(), "{id:?}");
        assert!(
            conn.save_draft(b"Subject: x\r\n\r\nhi", Some(id))
                .await
                .is_err(),
            "{id:?}"
        );
    }
    drop(conn);
    replay.finish().unwrap();
}

// A message with that id that is not marked as a draft stays, and the answer says so, so the
// caller can tell the person why the row is still there.
#[tokio::test]
async fn a_message_that_is_not_marked_as_a_draft_stays_and_the_answer_says_so() {
    let script = format!(
        "{login}{LIST}{drafts}\
         C: <tag> UID SEARCH HEADER Message-ID \"old@x.test\"\n\
         S: * SEARCH 7\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 7 (UID FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])\n\
         {old}\
         S: <tag> OK Success\n",
        login = login(GMAIL_CAPS),
        drafts = select("[Gmail]/Drafts", 5, 1, 78, 10),
        old = id_lines_with(7, "<old@x.test>", "\\Seen"),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let out = conn.remove_draft("old@x.test").await.unwrap();
    assert!(out.kept && !out.removed);
    drop(conn);
    replay.finish().unwrap();
}

// The new draft is saved even when taking the earlier copy away fails, and the answer says the
// earlier copy is still there.
#[tokio::test]
async fn a_draft_is_saved_even_when_the_earlier_copy_cannot_be_removed() {
    let raw = "Subject: plan\r\nMessage-ID: <new@x.test>\r\n\r\nhi";
    let script = format!(
        "{login}{LIST}\
         C: <tag> APPEND \"[Gmail]/Drafts\" (\\Seen \\Draft) {{{len}}}\n\
         S: + Ready\n\
         C: Subject: plan\n\
         C: Message-ID: <new@x.test>\n\
         C:\n\
         C: hi\n\
         S: <tag> OK [APPENDUID 5 77] Success\n\
         {drafts}\
         C: <tag> UID SEARCH HEADER Message-ID \"old@x.test\"\n\
         S: <tag> NO try later\n",
        login = login(GMAIL_CAPS),
        len = raw.len(),
        drafts = select("[Gmail]/Drafts", 5, 2, 78, 10),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let removed = conn
        .save_draft(raw.as_bytes(), Some("<old@x.test>"))
        .await
        .unwrap();
    assert!(!removed);
    drop(conn);
    replay.finish().unwrap();
}

// Saving and removing look in the same Drafts folder as the list: the first by lower-cased name.
#[tokio::test]
async fn two_drafts_folders_are_told_apart_the_way_the_list_does() {
    let list = "C: <tag> LIST \"\" \"*\"\n\
        S: * LIST (\\HasNoChildren) \"/\" \"INBOX\"\n\
        S: * LIST (\\HasNoChildren \\Drafts) \"/\" \"Zeta\"\n\
        S: * LIST (\\HasNoChildren \\Drafts) \"/\" \"alpha\"\n\
        S: <tag> OK Success\n";
    let script = format!(
        "{login}{list}{drafts}\
         C: <tag> UID SEARCH HEADER Message-ID \"old@x.test\"\n\
         S: * SEARCH\n\
         S: <tag> OK Success\n",
        login = login(GMAIL_CAPS),
        drafts = select("alpha", 5, 1, 78, 10),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    assert!(!conn.remove_draft("old@x.test").await.unwrap().kept);
    drop(conn);
    replay.finish().unwrap();
}

// A folder only named like Drafts, even one sorting first, does not take the draft from the
// folder the server flagged.
#[tokio::test]
async fn a_flagged_drafts_folder_comes_before_one_only_named_like_it() {
    let list = "C: <tag> LIST \"\" \"*\"\n\
        S: * LIST (\\HasNoChildren) \"/\" \"INBOX\"\n\
        S: * LIST (\\HasNoChildren) \"/\" \"Archive/Drafts\"\n\
        S: * LIST (\\HasNoChildren \\Noselect \\Drafts) \"/\" \"Aaa\"\n\
        S: * LIST (\\HasNoChildren \\Drafts) \"/\" \"Zeta\"\n\
        S: <tag> OK Success\n";
    let script = format!(
        "{login}{list}{drafts}\
         C: <tag> UID SEARCH HEADER Message-ID \"old@x.test\"\n\
         S: * SEARCH\n\
         S: <tag> OK Success\n",
        login = login(GMAIL_CAPS),
        drafts = select("Zeta", 5, 1, 78, 10),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    conn.remove_draft("old@x.test").await.unwrap();
    drop(conn);
    replay.finish().unwrap();
}

// Two copies with the same id, one still a draft and one not: the draft goes, the other stays,
// and the answer says both so the local row of the removed draft is still forgotten.
#[tokio::test]
async fn a_draft_is_removed_when_another_copy_of_its_id_stays() {
    let script = format!(
        "{login}{LIST}{drafts}\
         C: <tag> UID SEARCH HEADER Message-ID \"1@x.test\"\n\
         S: * SEARCH 7 8\n\
         S: <tag> OK Success\n\
         C: <tag> UID FETCH 7:8 (UID FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])\n\
         {draft}{sent}\
         S: <tag> OK Success\n\
         {LIST}\
         C: <tag> UID MOVE 7 \"[Gmail]/Trash\"\n\
         S: * OK [COPYUID 9 7 41] Moved\n\
         S: <tag> OK Success\n\
         {trash}\
         C: <tag> UID STORE 41 +FLAGS.SILENT (\\Deleted)\n\
         S: <tag> OK Success\n\
         C: <tag> UID EXPUNGE 41\n\
         S: <tag> OK Success\n\
         {drafts}",
        login = login(GMAIL_CAPS),
        drafts = select("[Gmail]/Drafts", 5, 2, 78, 10),
        trash = select("[Gmail]/Trash", 9, 1, 42, 20),
        draft = id_lines(7, "<1@x.test>"),
        sent = id_lines_with(8, "<1@x.test>", "\\Seen"),
    );
    let replay = serve(&script);
    let mut conn = open(&replay, Provider::Gmail, true).await.unwrap();
    let out = conn.remove_draft("<1@x.test>").await.unwrap();
    assert!(out.removed && out.kept);
    drop(conn);
    replay.finish().unwrap();
}
