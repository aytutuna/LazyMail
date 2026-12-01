//! A short log of what the core did in the background and what went wrong, for "Report a
//! problem". It keeps 14 days and holds no address, subject or mail text: it is written from the
//! events the core already sends, with the free text of an error scrubbed.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use lazymail_sync::Clock;
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::facade::Core;
use crate::shared::Shared;
use crate::types::CoreEvent;

const KEEP_SECS: i64 = 14 * 86_400;
const PRUNE_EVERY_SECS: i64 = 3600;
const MOST_LINES: usize = 20_000;
const MOST_TEXT: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DiagnosticLine {
    /// Seconds since the epoch.
    pub time: i64,
    pub account_id: Option<String>,
    /// A short word such as `task_failed`, `needs_sign_in` or `ai_error`.
    pub kind: String,
    pub text: String,
}

pub(crate) struct DiagLog {
    path: PathBuf,
    clock: Clock,
    state: Mutex<i64>,
}

impl DiagLog {
    pub(crate) fn open(path: PathBuf, clock: Clock) -> DiagLog {
        let log = DiagLog {
            path,
            clock,
            state: Mutex::new(0),
        };
        log.prune(&mut log.state.lock().unwrap());
        log
    }

    fn now(&self) -> i64 {
        (self.clock)() as i64 / 1000
    }

    pub(crate) fn add(&self, account_id: Option<&str>, kind: &str, text: &str) {
        let line = DiagnosticLine {
            time: self.now(),
            account_id: account_id.map(str::to_string),
            kind: kind.to_string(),
            text: scrub(text),
        };
        let mut pruned = self.state.lock().unwrap();
        // A log that cannot be written is not worth failing the work it describes.
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let json = serde_json::to_string(&line).expect("plain data");
            let _ = writeln!(f, "{json}");
        }
        if line.time - *pruned >= PRUNE_EVERY_SECS {
            self.prune(&mut pruned);
        }
    }

    pub(crate) fn lines(&self) -> Vec<DiagnosticLine> {
        let _held = self.state.lock().unwrap();
        self.read(self.now() - KEEP_SECS)
    }

    pub(crate) fn clear(&self) {
        let _held = self.state.lock().unwrap();
        let _ = std::fs::remove_file(&self.path);
    }

    fn read(&self, since: i64) -> Vec<DiagnosticLine> {
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        text.lines()
            .filter_map(|l| serde_json::from_str::<DiagnosticLine>(l).ok())
            .filter(|l| l.time >= since)
            .collect()
    }

    fn prune(&self, last: &mut i64) {
        let now = self.now();
        *last = now;
        let mut keep = self.read(now - KEEP_SECS);
        if keep.len() > MOST_LINES {
            keep.drain(..keep.len() - MOST_LINES);
        }
        if keep.is_empty() {
            let _ = std::fs::remove_file(&self.path);
            return;
        }
        let body: String = keep
            .iter()
            .map(|l| serde_json::to_string(l).expect("plain data") + "\n")
            .collect();
        let tmp = self.path.with_extension("tmp");
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }

    /// Writes what an event says about the core's health, if it says anything.
    pub(crate) fn event(&self, e: &CoreEvent) {
        match e {
            CoreEvent::FolderSynced {
                account_id,
                summary,
                ..
            } if summary.added + summary.removed + summary.changed > 0 => self.add(
                Some(account_id),
                "synced",
                &format!(
                    "{} added, {} removed, {} changed",
                    summary.added, summary.removed, summary.changed
                ),
            ),
            CoreEvent::FolderFailed {
                account_id, reason, ..
            } => self.add(Some(account_id), "folder_failed", reason),
            CoreEvent::NeedsSignIn { account_id, reason } => {
                self.add(Some(account_id), "needs_sign_in", reason)
            }
            CoreEvent::UsesGraph { account_id } => {
                self.add(Some(account_id), "uses_graph", "reading through Graph now")
            }
            CoreEvent::DownloadLimit { account_id, .. } => self.add(
                Some(account_id),
                "download_limit",
                "the provider's download limit was reached",
            ),
            CoreEvent::OutboxRan { account_id, report }
                if report.sent + report.retry + report.failed > 0 =>
            {
                self.add(
                    Some(account_id),
                    "outbox",
                    &format!(
                        "{} sent, {} to retry, {} failed",
                        report.sent, report.retry, report.failed
                    ),
                )
            }
            CoreEvent::TaskFailed { account_id, detail } => {
                self.add(account_id.as_deref(), "task_failed", detail)
            }
            CoreEvent::AiSignedOut => {
                self.add(None, "ai_signed_out", "the Lazy account is signed out")
            }
            CoreEvent::LeaseChanged { held } => self.add(
                None,
                "lease",
                if *held {
                    "this device now runs scheduled work"
                } else {
                    "this device no longer runs scheduled work"
                },
            ),
            CoreEvent::NeedsRejoin => {
                self.add(None, "needs_rejoin", "the settings key was replaced")
            }
            CoreEvent::KeyConflict => {
                self.add(None, "key_conflict", "two new settings keys were started")
            }
            CoreEvent::KeyReplaced => {
                self.add(None, "key_replaced", "the settings key was replaced")
            }
            _ => {}
        }
    }
}

/// Takes out what could name a person or a mail: addresses, and anything quoted or in angle
/// brackets, which is where servers put mailbox names and subjects. Cut to a short length.
fn scrub(text: &str) -> String {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| {
            if w.contains('@') {
                "<address>".to_string()
            } else {
                w.to_string()
            }
        })
        .collect();
    let mut out = String::new();
    let mut closing: Option<char> = None;
    for c in words.join(" ").chars() {
        match closing {
            Some(end) if c == end => {
                closing = None;
                out.push_str("...");
                out.push(c);
            }
            Some(_) => {}
            None => {
                closing = match c {
                    '"' => Some('"'),
                    '<' => Some('>'),
                    _ => None,
                };
                out.push(c);
            }
        }
    }
    if closing.is_some() {
        out.push_str("...");
    }
    out.chars().take(MOST_TEXT).collect()
}

impl Shared {
    /// What the core logged in the last 14 days, oldest first.
    pub(crate) fn diagnostic_log(&self) -> Vec<DiagnosticLine> {
        self.diag.lines()
    }

    /// The log as JSON text, for the person to read and save before sending it.
    pub(crate) fn diagnostic_log_text(&self) -> Result<String> {
        serde_json::to_string_pretty(&self.diag.lines()).map_err(|e| CoreError::Storage {
            detail: e.to_string(),
        })
    }

    pub(crate) fn diagnostic_log_clear(&self) {
        self.diag.clear();
    }
}

#[uniffi::export]
impl Core {
    /// What the core did in the background and what went wrong, for the last 14 days, oldest
    /// first. It holds no address, subject or mail text.
    pub fn diagnostic_log(&self) -> Vec<DiagnosticLine> {
        self.shared.diagnostic_log()
    }

    /// The same as JSON text, for the person to read and save before sending it.
    pub fn diagnostic_log_text(&self) -> Result<String, CoreError> {
        self.shared.diagnostic_log_text()
    }

    pub fn clear_diagnostic_log(&self) {
        self.shared.diagnostic_log_clear();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use super::*;

    fn log_at(dir: &tempfile::TempDir, ms: &Arc<AtomicU64>) -> DiagLog {
        let t = ms.clone();
        DiagLog::open(
            dir.path().join("diag.jsonl"),
            Arc::new(move || t.load(Ordering::SeqCst)),
        )
    }

    #[test]
    fn addresses_and_quoted_text_are_taken_out() {
        let out = scrub(
            r#"NO [CANNOT] cannot append "Re: tax return 2025" for ann@home.test <bob@x.test>"#,
        );
        assert!(!out.contains("tax"), "{out}");
        assert!(!out.contains("ann@"), "{out}");
        assert!(!out.contains("bob"), "{out}");
        assert!(out.contains("cannot append"));
    }

    #[test]
    fn an_open_quote_drops_the_rest() {
        assert_eq!(scrub("failed: \"Re: secret"), "failed: \"...");
    }

    #[test]
    fn text_is_cut() {
        assert_eq!(scrub(&"x".repeat(1000)).len(), MOST_TEXT);
    }

    #[test]
    fn lines_older_than_fourteen_days_go() {
        let dir = tempfile::tempdir().unwrap();
        let ms = Arc::new(AtomicU64::new(1_000_000_000_000));
        let log = log_at(&dir, &ms);
        log.add(Some("a1"), "task_failed", "old");
        ms.fetch_add(15 * 86_400 * 1000, Ordering::SeqCst);
        log.add(None, "lease", "new");
        let kept = log.lines();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].text, "new");
        // The old line is gone from the file too after the next prune.
        let again = log_at(&dir, &ms);
        assert_eq!(again.lines().len(), 1);
    }

    #[test]
    fn a_quiet_sync_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ms = Arc::new(AtomicU64::new(1_000_000_000_000));
        let log = log_at(&dir, &ms);
        log.event(&CoreEvent::FolderSynced {
            account_id: "a1".into(),
            folder: "INBOX".into(),
            summary: Default::default(),
        });
        assert!(log.lines().is_empty());
        log.event(&CoreEvent::TaskFailed {
            account_id: Some("a1".into()),
            detail: "network: reset by peer".into(),
        });
        assert_eq!(log.lines()[0].kind, "task_failed");
    }
}
