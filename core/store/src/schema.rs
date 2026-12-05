use rusqlite::Connection;

use crate::{Error, Result};

const MIGRATIONS: &[&str] = &[V1, V2, V3, V4, V5, V6, V7, V8, V9];

pub fn migrate(conn: &Connection) -> Result<()> {
    let current: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current as usize > MIGRATIONS.len() {
        return Err(Error::TooNew(current));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        conn.execute_batch(&format!(
            "BEGIN; {sql} PRAGMA user_version = {}; COMMIT;",
            i + 1
        ))?;
    }
    Ok(())
}

const V1: &str = "
CREATE TABLE folders(
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    remote_id TEXT,
    role TEXT,
    uidvalidity INTEGER,
    uidnext INTEGER,
    highestmodseq INTEGER,
    delta_link TEXT
);

CREATE UNIQUE INDEX folders_remote ON folders(remote_id) WHERE remote_id IS NOT NULL;
CREATE UNIQUE INDEX folders_name ON folders(name) WHERE remote_id IS NULL;

CREATE TABLE threads(id INTEGER PRIMARY KEY);

CREATE TABLE messages(
    id INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES folders(id),
    uid INTEGER,
    gm_msgid INTEGER,
    graph_id TEXT,
    message_id TEXT,
    in_reply_to TEXT,
    thread_id INTEGER NOT NULL REFERENCES threads(id),
    subject TEXT NOT NULL DEFAULT '',
    from_name TEXT NOT NULL DEFAULT '',
    from_addr TEXT NOT NULL DEFAULT '',
    from_text TEXT NOT NULL DEFAULT '',
    to_text TEXT NOT NULL DEFAULT '',
    cc_text TEXT NOT NULL DEFAULT '',
    date INTEGER NOT NULL,
    size INTEGER NOT NULL DEFAULT 0,
    flags INTEGER NOT NULL DEFAULT 0,
    has_attachments INTEGER NOT NULL DEFAULT 0,
    headers TEXT,
    body_text TEXT,
    body_html TEXT,
    preview TEXT NOT NULL DEFAULT '',
    cjk INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX messages_uid ON messages(folder_id, uid) WHERE uid IS NOT NULL;
CREATE UNIQUE INDEX messages_graph ON messages(graph_id) WHERE graph_id IS NOT NULL;
CREATE UNIQUE INDEX messages_gm ON messages(gm_msgid) WHERE gm_msgid IS NOT NULL;
CREATE INDEX messages_mid ON messages(message_id);
CREATE INDEX messages_thread ON messages(thread_id, date);
CREATE INDEX messages_date ON messages(date DESC);
CREATE INDEX messages_folder_date ON messages(folder_id, date DESC);

CREATE TABLE message_refs(
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    ref TEXT NOT NULL
);
CREATE INDEX message_refs_ref ON message_refs(ref);
CREATE INDEX message_refs_msg ON message_refs(message_id);

CREATE TABLE labels(
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    PRIMARY KEY(message_id, label)
) WITHOUT ROWID;
CREATE INDEX labels_label ON labels(label);

CREATE TABLE attachments(
    id INTEGER PRIMARY KEY,
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    filename TEXT NOT NULL,
    mime TEXT NOT NULL,
    size INTEGER NOT NULL,
    content_id TEXT,
    part TEXT NOT NULL,
    blob TEXT
);
CREATE INDEX attachments_msg ON attachments(message_id);

CREATE TABLE outbox(
    id INTEGER PRIMARY KEY,
    message_id TEXT NOT NULL UNIQUE,
    raw BLOB NOT NULL,
    state TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_try INTEGER NOT NULL,
    last_error TEXT,
    created INTEGER NOT NULL
);

CREATE TABLE settings_log(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    key TEXT NOT NULL,
    value BLOB,
    at INTEGER NOT NULL,
    device TEXT NOT NULL
);

CREATE TABLE undo_log(
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    payload BLOB NOT NULL,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL
);
CREATE INDEX undo_expires ON undo_log(expires);

CREATE TABLE secrets(
    name TEXT PRIMARY KEY,
    value BLOB NOT NULL
) WITHOUT ROWID;

CREATE VIRTUAL TABLE msg_fts USING fts5(
    subject, from_text, to_text, body_text,
    content='messages', content_rowid='id',
    tokenize='unicode61 remove_diacritics 2', prefix='2 3 4'
);
CREATE VIRTUAL TABLE cjk_idx USING fts5(
    grams, content='', contentless_delete=1, detail='none', tokenize='ascii'
);
CREATE VIRTUAL TABLE msg_tri USING fts5(
    subject, from_text, body_text,
    content='messages', content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
    INSERT INTO msg_fts(rowid, subject, from_text, to_text, body_text)
        VALUES (new.id, new.subject, new.from_text, new.to_text, new.body_text);
    INSERT INTO msg_tri(rowid, subject, from_text, body_text)
        SELECT new.id, new.subject, new.from_text, new.body_text WHERE new.cjk = 1;
END;
CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
    DELETE FROM cjk_idx WHERE rowid = old.id;
    INSERT INTO msg_fts(msg_fts, rowid, subject, from_text, to_text, body_text)
        VALUES ('delete', old.id, old.subject, old.from_text, old.to_text, old.body_text);
    INSERT INTO msg_tri(msg_tri, rowid, subject, from_text, body_text)
        SELECT 'delete', old.id, old.subject, old.from_text, old.body_text WHERE old.cjk = 1;
END;
CREATE TRIGGER messages_au AFTER UPDATE OF subject, from_text, to_text, body_text ON messages BEGIN
    INSERT INTO msg_fts(msg_fts, rowid, subject, from_text, to_text, body_text)
        VALUES ('delete', old.id, old.subject, old.from_text, old.to_text, old.body_text);
    INSERT INTO msg_tri(msg_tri, rowid, subject, from_text, body_text)
        SELECT 'delete', old.id, old.subject, old.from_text, old.body_text WHERE old.cjk = 1;
    INSERT INTO msg_fts(rowid, subject, from_text, to_text, body_text)
        VALUES (new.id, new.subject, new.from_text, new.to_text, new.body_text);
    INSERT INTO msg_tri(rowid, subject, from_text, body_text)
        SELECT new.id, new.subject, new.from_text, new.body_text WHERE new.cjk = 1;
END;
";

const V2: &str = "
ALTER TABLE outbox ADD COLUMN check_sent INTEGER NOT NULL DEFAULT 0;
ALTER TABLE outbox ADD COLUMN first_try INTEGER;
";

// One row per AI request, without any of its text.
const V3: &str = "
CREATE TABLE ai_log(
    id INTEGER PRIMARY KEY,
    time INTEGER NOT NULL,
    class TEXT NOT NULL,
    engine TEXT NOT NULL,
    model TEXT NOT NULL,
    task TEXT NOT NULL,
    items INTEGER NOT NULL,
    tokens_in INTEGER NOT NULL,
    tokens_out INTEGER NOT NULL,
    cost_usd REAL,
    outcome TEXT NOT NULL
);
CREATE INDEX ai_log_time ON ai_log(time DESC, id DESC);
CREATE TABLE ai_log_accounts(
    log_id INTEGER NOT NULL REFERENCES ai_log(id) ON DELETE CASCADE,
    account TEXT NOT NULL
);
CREATE INDEX ai_log_accounts_log ON ai_log_accounts(log_id);
CREATE INDEX ai_log_accounts_account ON ai_log_accounts(account);
";

// The organizer's queue of moves, its decisions per sender and per email, and a small key-value
// table for its other state.
const V4: &str = "
CREATE INDEX messages_from ON messages(lower(from_addr));
CREATE TABLE organize_moves(
    id INTEGER PRIMARY KEY,
    batch INTEGER NOT NULL,
    message_id INTEGER NOT NULL,
    dest TEXT NOT NULL,
    state TEXT NOT NULL,
    detail TEXT
);
CREATE INDEX organize_moves_batch ON organize_moves(batch, state);
CREATE TABLE organize_senders(
    addr TEXT PRIMARY KEY,
    category TEXT NOT NULL,
    mixed INTEGER NOT NULL,
    source TEXT NOT NULL,
    at INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE organize_emails(
    message_id INTEGER PRIMARY KEY,
    category TEXT NOT NULL
);
CREATE TABLE organize_labelled(
    message_id INTEGER PRIMARY KEY,
    label TEXT NOT NULL
);
CREATE TABLE organize_kv(
    key TEXT PRIMARY KEY,
    value BLOB NOT NULL
) WITHOUT ROWID;
";

// Where the rules runner has got to in new mail, and the daily newsletter digests.
const V5: &str = "
CREATE TABLE rules_state(
    id INTEGER PRIMARY KEY CHECK (id = 1),
    watermark INTEGER NOT NULL
);
-- A message row that is deleted last frees its number for the next message, so the mark never stays
-- above the newest row.
CREATE TRIGGER rules_watermark_clamp AFTER DELETE ON messages BEGIN
    UPDATE rules_state SET watermark = min(watermark, coalesce((SELECT max(id) FROM messages), 0));
END;
CREATE TABLE digests(
    id INTEGER PRIMARY KEY,
    day TEXT NOT NULL UNIQUE,
    created INTEGER NOT NULL,
    payload BLOB NOT NULL
);
";

// A number for each message that only ever grows, so a mark kept as "everything up to here" does
// not skip a new message that got the row number of a deleted one.
const V6: &str = "
ALTER TABLE messages ADD COLUMN arrival INTEGER NOT NULL DEFAULT 0;
UPDATE messages SET arrival = id;
CREATE TABLE arrivals(
    id INTEGER PRIMARY KEY CHECK (id = 1),
    last INTEGER NOT NULL
);
INSERT INTO arrivals(id, last) SELECT 1, coalesce(max(id), 0) FROM messages;
CREATE TRIGGER messages_arrival AFTER INSERT ON messages BEGIN
    UPDATE arrivals SET last = last + 1 WHERE id = 1;
    UPDATE messages SET arrival = (SELECT last FROM arrivals WHERE id = 1) WHERE id = new.id;
END;
DROP TRIGGER rules_watermark_clamp;
CREATE INDEX messages_arrival ON messages(folder_id, arrival);
";

// Whether a folder's role came from the server's SPECIAL-USE flag and not from its name.
const V7: &str = "
ALTER TABLE folders ADD COLUMN special_use INTEGER NOT NULL DEFAULT 0;
";

// The delimiter the server's listing gave for a folder, to tell nesting from a name with a '.' in it.
const V8: &str = "
ALTER TABLE folders ADD COLUMN delimiter TEXT;
";

// Labels made with no message under them yet, so Gmail's New folder shows up before mail is filed.
const V9: &str = "
CREATE TABLE label_names (label TEXT PRIMARY KEY) WITHOUT ROWID;
";
