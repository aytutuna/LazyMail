use rusqlite::{params, params_from_iter, types::Value, OptionalExtension};

use crate::{Result, Scope, Store};

impl Store {
    /// The newest arrival number the rules have been through, None before the first run.
    pub fn rules_watermark(&self) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row("SELECT watermark FROM rules_state WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set_rules_watermark(&self, arrival: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO rules_state(id, watermark) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET watermark = ?1",
            [arrival],
        )?;
        Ok(())
    }

    /// The arrival number of the newest message ever stored, 0 for a store that never had one.
    /// It does not step back when messages are deleted.
    pub fn last_arrival(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT last FROM arrivals WHERE id = 1", [], |r| r.get(0))?)
    }

    /// Messages in the scope that arrived after `arrival`, oldest first, as (row, arrival).
    pub fn messages_after(
        &self,
        scope: &Scope,
        arrival: i64,
        limit: usize,
    ) -> Result<Vec<(i64, i64)>> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Integer(arrival));
        args.push(Value::Integer(limit as i64));
        let mut st = self.conn.prepare(&format!(
            "SELECT m.id, m.arrival FROM messages m WHERE {clause} AND m.arrival > ?
             ORDER BY m.arrival LIMIT ?"
        ))?;
        let rows = st.query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many messages in the scope arrived after `arrival`, up to `upto`, and are still unread.
    pub fn unseen_between(&self, scope: &Scope, arrival: i64, upto: i64) -> Result<u32> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Integer(arrival));
        args.push(Value::Integer(upto));
        Ok(self.conn.query_row(
            &format!(
                "SELECT count(*) FROM messages m WHERE {clause} AND (m.flags & 1) = 0
                 AND m.arrival > ? AND m.arrival <= ?"
            ),
            params_from_iter(args),
            |r| r.get(0),
        )?)
    }

    /// The date of the newest message in the scope, 0 for none.
    pub fn newest_date(&self, scope: &Scope) -> Result<i64> {
        let (clause, args) = scope.clause();
        Ok(self.conn.query_row(
            &format!("SELECT coalesce(max(m.date), 0) FROM messages m WHERE {clause}"),
            params_from_iter(args),
            |r| r.get(0),
        )?)
    }

    /// The oldest date among the scope's messages that arrived after `arrival`, None for none.
    pub fn oldest_date_after(&self, scope: &Scope, arrival: i64) -> Result<Option<i64>> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Integer(arrival));
        Ok(self.conn.query_row(
            &format!("SELECT min(m.date) FROM messages m WHERE {clause} AND m.arrival > ?"),
            params_from_iter(args),
            |r| r.get(0),
        )?)
    }

    /// The messages in the scope dated exactly `date`.
    pub fn ids_dated(&self, scope: &Scope, date: i64) -> Result<Vec<i64>> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Integer(date));
        let mut st = self.conn.prepare(&format!(
            "SELECT m.id FROM messages m WHERE {clause} AND m.date = ?"
        ))?;
        let rows = st.query_map(params_from_iter(args), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The lowest arrival number among the scope's messages dated `date` or later. A sync stores
    /// the newest mail first, so arrival order says nothing about dates beyond this.
    pub fn first_arrival_from(&self, scope: &Scope, date: i64) -> Result<Option<i64>> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Integer(date));
        Ok(self.conn.query_row(
            &format!("SELECT min(m.arrival) FROM messages m WHERE {clause} AND m.date >= ?"),
            params_from_iter(args),
            |r| r.get(0),
        )?)
    }

    /// Messages in the scope from one address, newest first.
    pub fn messages_from(&self, address: &str, scope: &Scope) -> Result<Vec<i64>> {
        let (clause, mut args) = scope.clause();
        args.push(Value::Text(address.to_string()));
        let mut st = self.conn.prepare(&format!(
            "SELECT m.id FROM messages m WHERE {clause} AND lower(m.from_addr) = lower(?)
             ORDER BY m.date DESC, m.id DESC"
        ))?;
        let rows = st.query_map(params_from_iter(args), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The scope of the Inbox: its folder, or on Gmail, where one row serves every label, the
    /// mail that carries the \Inbox label.
    pub fn inbox_scope(&self, gmail: bool) -> Result<Scope> {
        if gmail {
            return Ok(Scope::Label("\\Inbox".into()));
        }
        let inboxes = self
            .folders()?
            .into_iter()
            .filter(|f| f.role.as_deref() == Some("inbox"))
            .map(|f| f.id)
            .collect();
        Ok(Scope::Folders(inboxes))
    }

    /// Whether the Inbox has been downloaded once, so that what arrives next is new mail. On Gmail
    /// the Inbox is a label, so it is All Mail's state that counts. A folder keeps no sync state
    /// until its first download is complete, and `reset_folder` takes it away again.
    pub fn inbox_settled(&self, gmail: bool) -> Result<bool> {
        let role = if gmail { "all" } else { "inbox" };
        let folders: Vec<_> = self
            .folders()?
            .into_iter()
            .filter(|f| f.role.as_deref() == Some(role))
            .collect();
        Ok(!folders.is_empty()
            && folders
                .iter()
                .all(|f| f.sync.uidnext.is_some() || f.sync.delta_link.is_some()))
    }

    /// Messages dated in `from..to` (Unix seconds), oldest first, in every folder. With
    /// `after`, only those that arrived after that arrival number; with `through`, only those that
    /// had arrived by it.
    pub fn messages_between(
        &self,
        from: i64,
        to: i64,
        after: Option<i64>,
        through: Option<i64>,
    ) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM messages WHERE date >= ?1 AND date < ?2
             AND arrival > coalesce(?3, -1) AND arrival <= coalesce(?4, arrival)
             ORDER BY date, id",
        )?;
        let rows = st.query_map(params![from, to, after, through], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores the digest of a day, replacing an earlier one.
    pub fn put_digest(&self, day: &str, payload: &[u8], now: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO digests(day, created, payload) VALUES (?1, ?2, ?3)
             ON CONFLICT(day) DO UPDATE SET created = ?2, payload = ?3",
            params![day, now, payload],
        )?;
        Ok(())
    }

    pub fn digest(&self, day: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row("SELECT payload FROM digests WHERE day = ?1", [day], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// The days that have a digest, newest first.
    pub fn digest_days(&self, limit: usize) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare("SELECT day FROM digests ORDER BY day DESC LIMIT ?1")?;
        let rows = st.query_map([limit as i64], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
