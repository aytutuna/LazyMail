use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use lazymail_store::Scope;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::mailbox::{Mailbox, MailboxError};
use crate::plan::Plan;
use crate::undo::{record, Change, UndoStage};
use crate::{Organizer, Phase, Progress};

/// Messages labelled between two progress reports.
const CHUNK: usize = 100;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabelReport {
    pub labelled: u32,
    /// Messages that already carried the label.
    pub already: u32,
    /// Messages that were gone, or that the server refused.
    pub skipped: u32,
    /// The server keeps no labels of this kind, so they are the organizer's own and have to
    /// travel through the settings folder (`local_labels`).
    pub local: bool,
    pub stopped: bool,
}

/// One message of a label's sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub message_id: i64,
    pub addr: String,
    pub subject: String,
}

/// A label that only Alazy keeps, as it is written to the settings folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLabel {
    pub message_id: String,
    pub label: String,
}

const LOCAL: &str = "local_labels";

impl Organizer<'_> {
    /// Puts each planned message's folder name on it as a label, before anything is moved.
    /// Gmail labels, Outlook categories and IMAP keywords go to the server; where it takes none
    /// the label is kept in the store and `LabelReport::local` says so. A message that carries
    /// an earlier label of the organizer's, from before a correction, loses it.
    pub async fn apply_labels<M: Mailbox>(
        &self,
        mailbox: &mut M,
        plan: &Plan,
        now: i64,
        stop: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<LabelReport> {
        let mut report = LabelReport {
            local: self.st().organize_get(LOCAL)?.is_some(),
            ..LabelReport::default()
        };
        let run = self.st().organize_new_run()?;
        let total = plan.items.len();
        for (i, chunk) in plan.items.chunks(CHUNK).enumerate() {
            if stop.load(Ordering::Relaxed) {
                report.stopped = true;
                break;
            }
            for item in chunk {
                let (message, applied) = {
                    let s = self.st();
                    (
                        s.message(item.message_id)?,
                        s.organize_labelled(item.message_id)?,
                    )
                };
                let Some(message) = message else {
                    report.skipped += 1;
                    continue;
                };
                if applied.as_deref() == Some(&item.category)
                    && message.labels.contains(&item.category)
                {
                    report.already += 1;
                    continue;
                }
                let add = vec![item.category.clone()];
                let remove: Vec<String> = applied
                    .iter()
                    .filter(|a| **a != item.category && message.labels.contains(*a))
                    .cloned()
                    .collect();
                let change = || Change::Labels {
                    added: add.clone(),
                    removed: remove.clone(),
                };
                // Written before the server is changed; see `record`.
                let mut entry = None;
                if !report.local {
                    entry = Some(record(
                        &self.st(),
                        run,
                        UndoStage::Labels,
                        item.message_id,
                        message.message_id.clone(),
                        change(),
                        now,
                    )?);
                    match mailbox.relabel(item.message_id, &add, &remove).await {
                        Ok(()) => {}
                        Err(MailboxError::Item(_)) => {
                            self.st().take_undo(entry.take().expect("just made"), now)?;
                            report.skipped += 1;
                            continue;
                        }
                        Err(MailboxError::Unsupported) => {
                            self.st().take_undo(entry.take().expect("just made"), now)?;
                            report.local = true;
                            self.st().organize_put(LOCAL, b"1")?;
                        }
                        Err(MailboxError::Fatal(e)) => return Err(Error::Mailbox(e)),
                    }
                }
                let s = self.st();
                s.atomic(|s| {
                    for l in &remove {
                        s.remove_label(item.message_id, l)?;
                    }
                    s.add_label(item.message_id, &item.category)?;
                    s.organize_set_labelled(item.message_id, Some(&item.category))?;
                    if entry.is_none() {
                        record(
                            s,
                            run,
                            UndoStage::Labels,
                            item.message_id,
                            message.message_id.clone(),
                            change(),
                            now,
                        )?;
                    }
                    Ok(())
                })?;
                report.labelled += 1;
            }
            progress(Progress {
                phase: Phase::Labels,
                done: ((i + 1) * CHUNK).min(total),
                total,
            });
        }
        Ok(report)
    }

    /// A few messages that carry a label, from different senders first, for the person to check.
    pub fn sample(&self, label: &str, n: usize) -> Result<Vec<Sample>> {
        let label = self.folder(label)?;
        let s = self.st();
        let mut rows = s.scope_messages(&Scope::Label(label))?;
        rows.sort_by_key(|m| std::cmp::Reverse(m.date));
        let mut seen = HashSet::new();
        let (first, rest): (Vec<_>, Vec<_>) =
            rows.into_iter().partition(|m| seen.insert(m.addr.clone()));
        Ok(first
            .into_iter()
            .chain(rest)
            .take(n)
            .map(|m| Sample {
                message_id: m.id,
                addr: m.addr,
                subject: m.subject,
            })
            .collect())
    }

    /// The labels only Alazy keeps, for writing to the settings folder; empty when the server
    /// takes labels itself.
    pub fn local_labels(&self) -> Result<Vec<LocalLabel>> {
        let s = self.st();
        if s.organize_get(LOCAL)?.is_none() {
            return Ok(Vec::new());
        }
        Ok(s.organize_labelled_all()?
            .into_iter()
            .map(|(message_id, label)| LocalLabel { message_id, label })
            .collect())
    }

    /// Takes in labels another device wrote to the settings folder, for the messages this
    /// device has. Returns how many were applied.
    pub fn adopt_labels(&self, labels: &[LocalLabel]) -> Result<usize> {
        let s = self.st();
        let mut n = 0;
        for l in labels {
            for id in s.find_by_rfc_id(&l.message_id)? {
                if !s.labels(id)?.contains(&l.label) {
                    s.add_label(id, &l.label)?;
                    s.organize_set_labelled(id, Some(&l.label))?;
                    n += 1;
                }
            }
        }
        Ok(n)
    }
}
