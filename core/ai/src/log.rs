use std::sync::Mutex;

use crate::engine::EngineClass;

/// One request, without any of its text.
#[derive(Debug, Clone, PartialEq)]
pub struct LogEntry {
    /// Unix seconds.
    pub time: u64,
    pub class: EngineClass,
    pub engine: String,
    pub model: String,
    pub task: String,
    pub items: usize,
    pub accounts: Vec<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: Option<f64>,
    /// "ok", "ok_after_retry" or the error's code.
    pub outcome: String,
}

/// The caller's store implements this later.
pub trait AiLog: Send + Sync {
    fn record(&self, entry: LogEntry);
    /// Estimated spend in a month ("2026-11") on one kind of engine.
    fn month_cost(&self, month: &str, class: EngineClass) -> f64;
}

#[derive(Default)]
pub struct MemoryLog {
    entries: Mutex<Vec<LogEntry>>,
}

impl MemoryLog {
    pub fn entries(&self) -> Vec<LogEntry> {
        self.entries.lock().unwrap().clone()
    }
}

impl AiLog for MemoryLog {
    fn record(&self, entry: LogEntry) {
        self.entries.lock().unwrap().push(entry);
    }

    fn month_cost(&self, month: &str, class: EngineClass) -> f64 {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.class == class && month_of(e.time) == month)
            .filter_map(|e| e.cost_usd)
            .sum()
    }
}

/// "2026-11" for a Unix time, in UTC.
pub fn month_of(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_from_unix_time() {
        assert_eq!(month_of(0), "1970-01");
        assert_eq!(month_of(1_793_145_600), "2026-10"); // 2026-10-28
        assert_eq!(month_of(1_795_900_000), "2026-11"); // 2026-11-28
        assert_eq!(month_of(1_782_864_000), "2026-07"); // 2026-07-01
        assert_eq!(month_of(1_709_164_800), "2024-02"); // 2024-02-29
        assert_eq!(month_of(1_709_251_200), "2024-03");
    }

    #[test]
    fn month_total_counts_one_month_and_one_class() {
        let log = MemoryLog::default();
        let entry = |time, class, cost| LogEntry {
            time,
            class,
            engine: "e".into(),
            model: "m".into(),
            task: "t".into(),
            items: 1,
            accounts: vec![],
            tokens_in: 1,
            tokens_out: 1,
            cost_usd: cost,
            outcome: "ok".into(),
        };
        log.record(entry(1_795_900_000, EngineClass::Cloud, Some(0.25)));
        log.record(entry(1_795_900_100, EngineClass::Cloud, Some(0.5)));
        log.record(entry(1_795_900_100, EngineClass::Cloud, None));
        log.record(entry(1_795_900_100, EngineClass::Hosted, Some(9.0)));
        log.record(entry(1_793_145_600, EngineClass::Cloud, Some(4.0)));
        assert_eq!(log.month_cost("2026-11", EngineClass::Cloud), 0.75);
        assert_eq!(log.month_cost("2026-10", EngineClass::Cloud), 4.0);
    }
}
