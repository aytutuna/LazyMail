use rusqlite::{params, params_from_iter, types::Value, OptionalExtension};

use crate::messages::Flags;
use crate::{Result, Store};

/// Which mail the organizer looks at: the messages in some folders, or, for Gmail where one row
/// holds a message for every label, the ones that carry a label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Folders(Vec<i64>),
    Label(String),
}

impl Scope {
    pub(crate) fn clause(&self) -> (String, Vec<Value>) {
        match self {
            Scope::Folders(ids) if ids.is_empty() => ("0".into(), Vec::new()),
            Scope::Folders(ids) => {
                let list: Vec<String> = ids.iter().map(i64::to_string).collect();
                (format!("m.folder_id IN ({})", list.join(",")), Vec::new())
            }
            Scope::Label(l) => (
                "EXISTS (SELECT 1 FROM labels l WHERE l.message_id = m.id AND l.label = ?)".into(),
                vec![Value::Text(l.clone())],
            ),
        }
    }
}

/// All the mail of one sender address in a scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderGroup {
    /// Lower case.
    pub addr: String,
    /// The name on the newest message.
    pub name: String,
    pub count: u32,
    pub unread: u32,
    pub flagged: u32,
    pub newest: i64,
}

/// What the organizer needs to know about a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brief {
    pub id: i64,
    pub folder_id: i64,
    /// Lower case.
    pub addr: String,
    pub subject: String,
    pub preview: String,
    pub date: i64,
    pub flags: Flags,
    pub message_id: Option<String>,
    /// When the message reached the store; see `Store::last_arrival`.
    pub arrival: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganizeMove {
    pub id: i64,
    pub batch: i64,
    pub message_id: i64,
    pub dest: String,
    /// "pending", "done", "skipped" or "failed".
    pub state: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchCounts {
    pub batch: i64,
    pub pending: u32,
    pub done: u32,
    pub skipped: u32,
    pub failed: u32,
}

/// A decision about one sender: where its mail goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderDecision {
    pub addr: String,
    pub category: String,
    pub mixed: bool,
    /// "model" or "person".
    pub source: String,
    pub at: i64,
}

fn brief(r: &rusqlite::Row) -> rusqlite::Result<Brief> {
    Ok(Brief {
        id: r.get(0)?,
        folder_id: r.get(1)?,
        addr: r.get(2)?,
        subject: r.get(3)?,
        preview: r.get(4)?,
        date: r.get(5)?,
        flags: Flags::from_bits(r.get(6)?),
        message_id: r.get(7)?,
        arrival: r.get(8)?,
    })
}

const BRIEF: &str =
    "m.id, m.folder_id, lower(m.from_addr), m.subject, m.preview, m.date, m.flags, \
     m.message_id, m.arrival";

fn mv(r: &rusqlite::Row) -> rusqlite::Result<OrganizeMove> {
    Ok(OrganizeMove {
        id: r.get(0)?,
        batch: r.get(1)?,
        message_id: r.get(2)?,
        dest: r.get(3)?,
        state: r.get(4)?,
        detail: r.get(5)?,
    })
}

impl Store {
    /// Every sender in the scope, the one with most mail first, counting only mail that had
    /// arrived by `through`. Drafts and mail without a sender address are left out.
    pub fn sender_groups(&self, scope: &Scope, through: i64) -> Result<Vec<SenderGroup>> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Integer(through));
        let mut st = self.conn.prepare(&format!(
            "SELECT lower(m.from_addr), m.from_name, count(*), sum((m.flags & 1) = 0),
                    sum((m.flags & 2) != 0), max(m.date)
             FROM messages m
             WHERE {clause} AND m.from_addr != '' AND (m.flags & 8) = 0 AND m.arrival <= ?
             GROUP BY lower(m.from_addr) ORDER BY count(*) DESC, lower(m.from_addr)"
        ))?;
        let rows = st.query_map(params_from_iter(args), |r| {
            Ok(SenderGroup {
                addr: r.get(0)?,
                name: r.get(1)?,
                count: r.get(2)?,
                unread: r.get(3)?,
                flagged: r.get(4)?,
                newest: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest messages of one sender in the scope that had arrived by `through`.
    pub fn sender_messages(
        &self,
        scope: &Scope,
        addr: &str,
        limit: usize,
        through: i64,
    ) -> Result<Vec<Brief>> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Text(addr.to_lowercase()));
        args.push(Value::Integer(through));
        args.push(Value::Integer(limit as i64));
        let mut st = self.conn.prepare(&format!(
            "SELECT {BRIEF} FROM messages m INDEXED BY messages_from
             WHERE {clause} AND lower(m.from_addr) = ? AND (m.flags & 8) = 0
               AND m.arrival <= ?
             ORDER BY m.date DESC, m.id DESC LIMIT ?"
        ))?;
        let rows = st.query_map(params_from_iter(args), brief)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every message in the scope that has a sender and is not a draft, for building moves.
    pub fn scope_messages(&self, scope: &Scope) -> Result<Vec<Brief>> {
        let (clause, args) = scope.clause();
        let mut st = self.conn.prepare(&format!(
            "SELECT {BRIEF} FROM messages m
             WHERE {clause} AND m.from_addr != '' AND (m.flags & 8) = 0 ORDER BY m.id"
        ))?;
        let rows = st.query_map(params_from_iter(args), brief)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Messages in the scope that arrived after `after` and by `through` (arrival numbers),
    /// oldest first.
    pub fn scope_messages_after(
        &self,
        scope: &Scope,
        after: i64,
        through: i64,
    ) -> Result<Vec<Brief>> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Integer(after));
        args.push(Value::Integer(through));
        let mut st = self.conn.prepare(&format!(
            "SELECT {BRIEF} FROM messages m
             WHERE {clause} AND m.from_addr != '' AND (m.flags & 8) = 0 AND m.arrival > ?
               AND m.arrival <= ? ORDER BY m.arrival"
        ))?;
        let rows = st.query_map(params_from_iter(args), brief)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The To and Cc texts of everything the person has sent: the Sent folders, and for Gmail the
    /// messages that carry the \Sent label.
    pub fn sent_recipients(&self) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "SELECT DISTINCT m.to_text || ', ' || m.cc_text FROM messages m
             WHERE m.folder_id IN (SELECT id FROM folders WHERE role = 'sent')
                OR EXISTS (SELECT 1 FROM labels l WHERE l.message_id = m.id AND l.label = '\\Sent')",
        )?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A row in the folder with this Message-ID, for finding a message again after its UID or
    /// row changed.
    pub fn find_in_folder(&self, folder_id: i64, message_id: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM messages WHERE folder_id = ?1 AND message_id = ?2 LIMIT 1",
                params![folder_id, message_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Rows with this Message-ID header, in any folder.
    pub fn find_by_rfc_id(&self, message_id: &str) -> Result<Vec<i64>> {
        let mut st = self
            .conn
            .prepare("SELECT id FROM messages WHERE message_id = ?1")?;
        let rows = st.query_map([message_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every message the organizer labelled, with the label and the Message-ID header.
    pub fn organize_labelled_all(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare(
            "SELECT m.message_id, o.label FROM organize_labelled o
             JOIN messages m ON m.id = o.message_id WHERE m.message_id IS NOT NULL
             ORDER BY o.message_id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_label(&self, id: i64, label: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO labels(message_id, label) VALUES (?1, ?2)",
            params![id, label],
        )?;
        Ok(())
    }

    pub fn remove_label(&self, id: i64, label: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM labels WHERE message_id = ?1 AND label = ?2",
            params![id, label],
        )?;
        Ok(())
    }

    /// A new number for a run of the organizer; moves and their undo entries carry it.
    pub fn organize_new_run(&self) -> Result<i64> {
        self.atomic(|s| {
            let n = s
                .organize_get("run")?
                .and_then(|v| String::from_utf8(v).ok()?.parse::<i64>().ok())
                .unwrap_or(0)
                + 1;
            s.organize_put("run", n.to_string().as_bytes())?;
            Ok(n)
        })
    }

    /// Queues moves for a run.
    pub fn organize_enqueue(&self, run: i64, items: &[(i64, String)]) -> Result<()> {
        self.atomic(|s| {
            let mut ins = s.conn.prepare_cached(
                "INSERT INTO organize_moves(batch, message_id, dest, state)
                 VALUES (?1, ?2, ?3, 'pending')",
            )?;
            for (id, dest) in items {
                ins.execute(params![run, id, dest])?;
            }
            Ok(())
        })
    }

    /// The label the organizer put on a message, or None.
    pub fn organize_labelled(&self, message_id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT label FROM organize_labelled WHERE message_id = ?1",
                [message_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn organize_set_labelled(&self, message_id: i64, label: Option<&str>) -> Result<()> {
        match label {
            Some(l) => self.conn.execute(
                "INSERT INTO organize_labelled(message_id, label) VALUES (?1, ?2)
                 ON CONFLICT(message_id) DO UPDATE SET label = ?2",
                params![message_id, l],
            )?,
            None => self.conn.execute(
                "DELETE FROM organize_labelled WHERE message_id = ?1",
                [message_id],
            )?,
        };
        Ok(())
    }

    /// Renames a category in the decisions. The record of applied labels keeps the old name, as the
    /// server still carries it.
    pub fn organize_rename_category(&self, old: &str, new: &str) -> Result<()> {
        self.atomic(|s| {
            s.conn.execute(
                "UPDATE organize_senders SET category = ?2 WHERE category = ?1",
                params![old, new],
            )?;
            s.conn.execute(
                "UPDATE organize_emails SET category = ?2 WHERE category = ?1",
                params![old, new],
            )?;
            Ok(())
        })
    }

    pub fn organize_pending(&self, batch: i64, limit: usize) -> Result<Vec<OrganizeMove>> {
        let mut st = self.conn.prepare(
            "SELECT id, batch, message_id, dest, state, detail FROM organize_moves
             WHERE batch = ?1 AND state = 'pending' ORDER BY id LIMIT ?2",
        )?;
        let rows = st.query_map(params![batch, limit as i64], mv)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn organize_rows(&self, batch: i64, state: &str) -> Result<Vec<OrganizeMove>> {
        let mut st = self.conn.prepare(
            "SELECT id, batch, message_id, dest, state, detail FROM organize_moves
             WHERE batch = ?1 AND state = ?2 ORDER BY id",
        )?;
        let rows = st.query_map(params![batch, state], mv)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn organize_mark(&self, id: i64, state: &str, detail: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE organize_moves SET state = ?2, detail = ?3 WHERE id = ?1",
            params![id, state, detail],
        )?;
        Ok(())
    }

    pub fn organize_batches(&self) -> Result<Vec<BatchCounts>> {
        let mut st = self.conn.prepare(
            "SELECT batch, sum(state = 'pending'), sum(state = 'done'),
                    sum(state = 'skipped'), sum(state = 'failed')
             FROM organize_moves GROUP BY batch ORDER BY batch",
        )?;
        let rows = st.query_map([], |r| {
            Ok(BatchCounts {
                batch: r.get(0)?,
                pending: r.get(1)?,
                done: r.get(2)?,
                skipped: r.get(3)?,
                failed: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forgets a batch's queue rows, once it is finished or abandoned.
    pub fn organize_drop_batch(&self, batch: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM organize_moves WHERE batch = ?1", [batch])?;
        Ok(())
    }

    pub fn organize_get(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM organize_kv WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn organize_put(&self, key: &str, value: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT INTO organize_kv(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = ?2",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn organize_set_decision(&self, d: &SenderDecision) -> Result<()> {
        self.conn.execute(
            "INSERT INTO organize_senders(addr, category, mixed, source, at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(addr) DO UPDATE SET category = ?2, mixed = ?3, source = ?4, at = ?5",
            params![d.addr, d.category, d.mixed, d.source, d.at],
        )?;
        Ok(())
    }

    pub fn organize_decisions(&self) -> Result<Vec<SenderDecision>> {
        let mut st = self.conn.prepare(
            "SELECT addr, category, mixed, source, at FROM organize_senders ORDER BY addr",
        )?;
        let rows = st.query_map([], |r| {
            Ok(SenderDecision {
                addr: r.get(0)?,
                category: r.get(1)?,
                mixed: r.get(2)?,
                source: r.get(3)?,
                at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forgets a sender's decision and the per-email answers of its messages.
    pub fn organize_clear_decision(&self, addr: &str) -> Result<()> {
        self.atomic(|s| {
            s.conn
                .execute("DELETE FROM organize_senders WHERE addr = ?1", [addr])?;
            s.conn.execute(
                "DELETE FROM organize_emails WHERE message_id IN
                 (SELECT id FROM messages WHERE lower(from_addr) = ?1)",
                [addr],
            )?;
            Ok(())
        })
    }

    pub fn organize_set_email(&self, message_id: i64, category: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO organize_emails(message_id, category) VALUES (?1, ?2)
             ON CONFLICT(message_id) DO UPDATE SET category = ?2",
            params![message_id, category],
        )?;
        Ok(())
    }

    pub fn organize_emails(&self) -> Result<Vec<(i64, String)>> {
        let mut st = self
            .conn
            .prepare("SELECT message_id, category FROM organize_emails")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
