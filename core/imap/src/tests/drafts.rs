use lazymail_accounts::Provider;

use super::transcripts::{login, open, select, serve, GMAIL_CAPS};

const LIST: &str = "C: <tag> LIST \"\" \"*\"\n\
    S: * LIST (\\HasNoChildren) \"/\" \"INBOX\"\n\
    S: * LIST (\\HasNoChildren \\Drafts) \"/\" \"[Gmail]/Drafts\"\n\
    S: * LIST (\\HasNoChildren \\Trash) \"/\" \"[Gmail]/Trash\"\n\
    S: <tag> OK Success\n";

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
         C: <tag> UID SEARCH DRAFT HEADER Message-ID \"old@x.test\"\n\
         S: * SEARCH 7\n\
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
         C: <tag> UID SEARCH DRAFT HEADER Message-ID \"old@x.test\"\n\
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
