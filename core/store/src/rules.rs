use rusqlite::{params, OptionalExtension};

use crate::{Result, Store};

impl Store {
    /// The newest message row the rules have been through, None before the first run.
    pub fn rules_watermark(&self) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row("SELECT watermark FROM rules_state WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn set_rules_watermark(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO rules_state(id, watermark) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET watermark = ?1",
            [id],
        )?;
        Ok(())
    }

    /// The highest message row, 0 for an empty store.
    pub fn last_message_row(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT coalesce(max(id), 0) FROM messages", [], |r| {
                r.get(0)
            })?)
    }

    /// Message rows after `id` in a folder, oldest row first.
    pub fn messages_after(&self, id: i64, folder_id: i64, limit: usize) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM messages WHERE id > ?1 AND folder_id = ?2 ORDER BY id LIMIT ?3",
        )?;
        let rows = st.query_map(params![id, folder_id, limit as i64], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Messages in a folder from one address, newest first.
    pub fn messages_from(&self, address: &str, folder_id: i64) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM messages WHERE folder_id = ?1 AND lower(from_addr) = lower(?2)
             ORDER BY date DESC, id DESC",
        )?;
        let rows = st.query_map(params![folder_id, address], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Messages dated in `from..to` (Unix seconds), oldest first, in every folder.
    pub fn messages_between(&self, from: i64, to: i64) -> Result<Vec<i64>> {
        let mut st = self
            .conn
            .prepare("SELECT id FROM messages WHERE date >= ?1 AND date < ?2 ORDER BY date, id")?;
        let rows = st.query_map(params![from, to], |r| r.get(0))?;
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
