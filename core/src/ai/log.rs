use std::sync::{Arc, Mutex};

use lazymail_ai::{month_of, AiLog, EngineClass, LogEntry};
use lazymail_store::{AiLogRow, Store};

use super::{AiLogItem, AiMonthCost};
use crate::error::{invalid, Result};
use crate::shared::Shared;

/// The AI log kept in the AI store.
pub(crate) struct StoreLog(Arc<Mutex<Store>>);

impl AiLog for StoreLog {
    fn record(&self, e: LogEntry) {
        let row = AiLogRow {
            id: 0,
            time: e.time as i64,
            class: e.class.as_str().to_string(),
            engine: e.engine,
            model: e.model,
            task: e.task,
            items: e.items as u32,
            accounts: e.accounts,
            tokens_in: e.tokens_in,
            tokens_out: e.tokens_out,
            cost_usd: e.cost_usd,
            outcome: e.outcome,
        };
        // The trait cannot fail a request that already went out, and a lost line in a log is
        // not worth losing the answer for.
        let _ = self.0.lock().unwrap().add_ai_log(&row);
    }

    fn month_cost(&self, month: &str, class: EngineClass) -> f64 {
        let Some((from, to)) = month_bounds(month) else {
            return 0.0;
        };
        self.0
            .lock()
            .unwrap()
            .ai_log_cost(class.as_str(), from, to)
            .unwrap_or(0.0)
    }
}

/// Unix seconds at the start of "2026-11" and of the month after it, in UTC.
fn month_bounds(month: &str) -> Option<(i64, i64)> {
    let (y, m) = month.split_once('-')?;
    let (y, m): (i64, i64) = (y.parse().ok()?, m.parse().ok()?);
    if !(1..=12).contains(&m) {
        return None;
    }
    let start = |y: i64, m: i64| {
        // Days from a civil date to 1970-01-01 (Howard Hinnant's algorithm).
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        (era * 146_097 + doe - 719_468) * 86_400
    };
    let next = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    Some((start(y, m), start(next.0, next.1)))
}

fn item(r: AiLogRow) -> AiLogItem {
    AiLogItem {
        id: r.id,
        time: r.time,
        class: r.class,
        engine: r.engine,
        model: r.model,
        task: r.task,
        items: r.items,
        accounts: r.accounts,
        tokens_in: r.tokens_in,
        tokens_out: r.tokens_out,
        cost_usd: r.cost_usd,
        outcome: r.outcome,
    }
}

impl Shared {
    pub(super) fn ai_log_sink(&self) -> Result<StoreLog> {
        Ok(StoreLog(self.ai_store()?))
    }

    pub(crate) fn ai_log_page(&self, offset: u32, limit: u32) -> Result<Vec<AiLogItem>> {
        let rows = self
            .ai_store()?
            .lock()
            .unwrap()
            .ai_log_page(offset, limit)?;
        Ok(rows.into_iter().map(item).collect())
    }

    /// `month` is "2026-11"; this month when none is given.
    pub(crate) fn ai_month_cost(&self, month: Option<String>) -> Result<AiMonthCost> {
        let month = month.unwrap_or_else(|| month_of(self.now() as u64));
        if month_bounds(&month).is_none() {
            return Err(invalid("a month looks like 2026-11"));
        }
        let log = self.ai_log_sink()?;
        Ok(AiMonthCost {
            local: log.month_cost(&month, EngineClass::Local),
            hosted: log.month_cost(&month, EngineClass::Hosted),
            cloud: log.month_cost(&month, EngineClass::Cloud),
            month,
        })
    }

    pub(crate) fn ai_clear_log(&self) -> Result<()> {
        self.ai_store()?.lock().unwrap().clear_ai_log()?;
        Ok(())
    }

    /// The whole log as JSON, newest first, for the person to save to a file.
    pub(crate) fn ai_export_log(&self) -> Result<String> {
        let mut all = Vec::new();
        loop {
            let page = self.ai_log_page(all.len() as u32, 500)?;
            if page.is_empty() {
                break;
            }
            all.extend(page);
        }
        Ok(serde_json::to_string_pretty(&all).expect("plain data"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_bounds_match_the_months_the_log_names() {
        for month in ["2026-11", "2026-12", "2024-02", "2026-01"] {
            let (from, to) = month_bounds(month).unwrap();
            assert_eq!(month_of(from as u64), month);
            assert_eq!(month_of(to as u64 - 1), month);
            assert_ne!(month_of(to as u64), month);
        }
        assert_eq!(month_bounds("2026-13"), None);
        assert_eq!(month_bounds("nope"), None);
    }
}
