use rusqlite::{params, Row};

use crate::{Result, Store};

/// One AI request as the log keeps it: counts and names, never text.
#[derive(Debug, Clone, PartialEq)]
pub struct AiLogRow {
    pub id: i64,
    /// Unix seconds.
    pub time: i64,
    pub class: String,
    pub engine: String,
    pub model: String,
    pub task: String,
    pub items: u32,
    pub accounts: Vec<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: Option<f64>,
    pub outcome: String,
}

fn row(r: &Row) -> rusqlite::Result<AiLogRow> {
    Ok(AiLogRow {
        id: r.get(0)?,
        time: r.get(1)?,
        class: r.get(2)?,
        engine: r.get(3)?,
        model: r.get(4)?,
        task: r.get(5)?,
        items: r.get(6)?,
        tokens_in: r.get::<_, i64>(7)? as u64,
        tokens_out: r.get::<_, i64>(8)? as u64,
        cost_usd: r.get(9)?,
        outcome: r.get(10)?,
        accounts: Vec::new(),
    })
}

impl Store {
    pub fn add_ai_log(&self, e: &AiLogRow) -> Result<i64> {
        self.atomic(|s| {
            s.conn.execute(
                "INSERT INTO ai_log(time, class, engine, model, task, items, tokens_in, tokens_out,
                                    cost_usd, outcome)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    e.time,
                    e.class,
                    e.engine,
                    e.model,
                    e.task,
                    e.items,
                    e.tokens_in as i64,
                    e.tokens_out as i64,
                    e.cost_usd,
                    e.outcome
                ],
            )?;
            let id = s.conn.last_insert_rowid();
            for account in &e.accounts {
                s.conn.execute(
                    "INSERT INTO ai_log_accounts(log_id, account) VALUES (?1, ?2)",
                    params![id, account],
                )?;
            }
            Ok(id)
        })
    }

    /// Newest first.
    pub fn ai_log_page(&self, offset: u32, limit: u32) -> Result<Vec<AiLogRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, time, class, engine, model, task, items, tokens_in, tokens_out, cost_usd,
                    outcome
             FROM ai_log ORDER BY time DESC, id DESC LIMIT ?1 OFFSET ?2",
        )?;
        let mut rows: Vec<AiLogRow> = st
            .query_map(params![limit, offset], row)?
            .collect::<rusqlite::Result<_>>()?;
        let mut accounts = self
            .conn
            .prepare("SELECT account FROM ai_log_accounts WHERE log_id = ?1 ORDER BY account")?;
        for r in &mut rows {
            r.accounts = accounts
                .query_map([r.id], |a| a.get(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
        Ok(rows)
    }

    /// Estimated spend of one kind of engine from `from` up to but not including `to`.
    pub fn ai_log_cost(&self, class: &str, from: i64, to: i64) -> Result<f64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(cost_usd), 0.0) FROM ai_log
             WHERE class = ?1 AND time >= ?2 AND time < ?3",
            params![class, from, to],
            |r| r.get(0),
        )?)
    }

    pub fn clear_ai_log(&self) -> Result<usize> {
        Ok(self.conn.execute("DELETE FROM ai_log", [])?)
    }

    /// Removes every request that involved the account.
    pub fn delete_ai_log_for_account(&self, account: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM ai_log WHERE id IN
               (SELECT log_id FROM ai_log_accounts WHERE account = ?1)",
            [account],
        )?)
    }
}
