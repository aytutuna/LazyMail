use rusqlite::{params_from_iter, types::Value};

use crate::{Result, Scope, SearchHit, Store};

/// Senders listed for one thread.
const PARTICIPANTS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    pub total: u32,
    pub unread: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelCount {
    pub label: String,
    pub counts: Counts,
}

/// A conversation as one list row, made from the messages of it that are in the scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub thread_id: i64,
    pub newest: SearchHit,
    pub messages: u32,
    pub unread: u32,
    pub has_attachments: bool,
    /// Distinct senders as (name, address), the oldest message's first.
    pub participants: Vec<(String, String)>,
}

/// The scope as a condition on `messages m`. Mail in Junk and Trash is not part of a label, as
/// on Gmail's own pages; a folder shows what it holds.
fn clause(scope: &Scope) -> (String, Vec<Value>) {
    let (mut c, args) = scope.clause();
    if matches!(scope, Scope::Label(_)) {
        c.push_str(
            " AND m.folder_id NOT IN (SELECT id FROM folders WHERE role IN ('junk', 'trash'))",
        );
    }
    (c, args)
}

impl Store {
    /// Messages and unread messages of every folder that holds any.
    pub fn folder_counts(&self) -> Result<Vec<(i64, Counts)>> {
        let mut st = self.conn.prepare(
            "SELECT folder_id, count(*), sum((flags & 1) = 0) FROM messages GROUP BY folder_id",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get(0)?,
                Counts {
                    total: r.get(1)?,
                    unread: r.get(2)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Messages and unread messages under every label, outside Junk and Trash.
    pub fn label_counts(&self) -> Result<Vec<LabelCount>> {
        let mut st = self.conn.prepare(
            "SELECT l.label, count(*), sum((m.flags & 1) = 0)
             FROM labels l JOIN messages m ON m.id = l.message_id
             WHERE m.folder_id NOT IN (SELECT id FROM folders WHERE role IN ('junk', 'trash'))
             GROUP BY l.label",
        )?;
        let rows = st.query_map([], |r| {
            Ok(LabelCount {
                label: r.get(0)?,
                counts: Counts {
                    total: r.get(1)?,
                    unread: r.get(2)?,
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn scope_counts(&self, scope: &Scope) -> Result<Counts> {
        let (c, args) = clause(scope);
        Ok(self.conn.query_row(
            &format!(
                "SELECT count(*), coalesce(sum((m.flags & 1) = 0), 0) FROM messages m WHERE {c}"
            ),
            params_from_iter(args),
            |r| {
                Ok(Counts {
                    total: r.get(0)?,
                    unread: r.get(1)?,
                })
            },
        )?)
    }

    /// The messages of the scope, newest first.
    pub fn scope_page(&self, scope: &Scope, offset: usize, limit: usize) -> Result<Vec<SearchHit>> {
        let (c, mut args) = clause(scope);
        args.push(Value::Integer(limit as i64));
        args.push(Value::Integer(offset as i64));
        let ids: Vec<i64> = self
            .conn
            .prepare(&format!(
                "SELECT m.id FROM messages m WHERE {c}
                 ORDER BY m.date DESC, m.id DESC LIMIT ? OFFSET ?"
            ))?
            .query_map(params_from_iter(args), |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.into_iter().map(|id| self.hit(id)).collect()
    }

    /// The messages of one conversation, oldest first. A message kept in two folders is listed
    /// once, and Junk and Trash are left out unless nothing else of the conversation is left.
    pub fn thread_hits(&self, thread_id: i64) -> Result<Vec<SearchHit>> {
        let ids: Vec<i64> = self
            .conn
            .prepare(
                "SELECT id FROM messages WHERE id IN (
                     SELECT min(m.id) FROM messages m JOIN folders f ON f.id = m.folder_id
                     WHERE m.thread_id = ?1
                       AND (coalesce(f.role, '') NOT IN ('junk', 'trash')
                            OR NOT EXISTS (
                                SELECT 1 FROM messages x JOIN folders g ON g.id = x.folder_id
                                WHERE x.thread_id = ?1
                                  AND coalesce(g.role, '') NOT IN ('junk', 'trash')))
                     GROUP BY coalesce(m.message_id, m.id))
                 ORDER BY date, id",
            )?
            .query_map([thread_id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.into_iter().map(|id| self.hit(id)).collect()
    }

    /// The messages of one conversation that the scope holds, oldest first, a message kept in
    /// two folders once. This is what a list row acts on, so Junk and Trash copies are not
    /// swapped for the other messages of the conversation as `thread_hits` does. With
    /// `every_copy` the copies that share a Message-ID in the scope are all listed, for an action
    /// that has to reach each of them.
    pub fn scope_thread_hits(
        &self,
        scope: &Scope,
        thread_id: i64,
        every_copy: bool,
    ) -> Result<Vec<SearchHit>> {
        let (c, mut args) = clause(scope);
        args.push(Value::Integer(thread_id));
        // One id per Message-ID, or every id of the scope.
        let (pick, group) = if every_copy {
            ("m.id", "")
        } else {
            ("min(m.id)", "GROUP BY coalesce(m.message_id, m.id)")
        };
        let ids: Vec<i64> = self
            .conn
            .prepare(&format!(
                "SELECT id FROM messages WHERE id IN (
                     SELECT {pick} FROM messages m WHERE {c} AND m.thread_id = ? {group})
                 ORDER BY date, id"
            ))?
            .query_map(params_from_iter(args), |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        ids.into_iter().map(|id| self.hit(id)).collect()
    }

    /// The conversations of the scope, the one with the newest message first.
    pub fn scope_threads(
        &self,
        scope: &Scope,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<ThreadRow>> {
        let (c, mut args) = clause(scope);
        let mut page = args.clone();
        page.push(Value::Integer(limit as i64));
        page.push(Value::Integer(offset as i64));
        let threads: Vec<i64> = self
            .conn
            .prepare(&format!(
                "SELECT m.thread_id FROM messages m WHERE {c} GROUP BY m.thread_id
                 ORDER BY max(m.date) DESC, max(m.id) DESC LIMIT ? OFFSET ?"
            ))?
            .query_map(params_from_iter(page), |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;

        args.push(Value::Integer(0));
        let at = args.len() - 1;
        let mut rows = self.conn.prepare(&format!(
            "SELECT m.id, (m.flags & 1) = 0, m.has_attachments, m.from_name, m.from_addr
             FROM messages m WHERE {c} AND m.thread_id = ? ORDER BY m.date, m.id"
        ))?;
        let mut out = Vec::with_capacity(threads.len());
        for thread_id in threads {
            args[at] = Value::Integer(thread_id);
            let (mut newest, mut messages, mut unread, mut has_attachments) = (0, 0, 0, false);
            let mut participants: Vec<(String, String)> = Vec::new();
            let mut found = rows.query(params_from_iter(args.iter()))?;
            while let Some(r) = found.next()? {
                newest = r.get(0)?;
                messages += 1;
                unread += r.get::<_, bool>(1)? as u32;
                has_attachments |= r.get::<_, bool>(2)?;
                let (name, addr): (String, String) = (r.get(3)?, r.get(4)?);
                if participants.len() < PARTICIPANTS
                    && !participants
                        .iter()
                        .any(|(_, a)| a.eq_ignore_ascii_case(&addr))
                {
                    participants.push((name, addr));
                }
            }
            out.push(ThreadRow {
                thread_id,
                newest: self.hit(newest)?,
                messages,
                unread,
                has_attachments,
                participants,
            });
        }
        Ok(out)
    }
}
