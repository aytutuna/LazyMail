use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use lazymail_store::BatchCounts;

use crate::error::{Error, Result};
use crate::mailbox::{LabelKind, Mailbox, MailboxError};
use crate::plan::Plan;
use crate::undo::{record, Change, UndoStage};
use crate::{Organizer, Phase, Progress};

/// Moves made between two saves of the queue's progress and two progress reports.
const BATCH: usize = 100;

const INBOX_LABEL: &str = "\\Inbox";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveReport {
    pub moved: u32,
    /// Left alone because the mail was flagged, protected or gone by the time it was reached.
    pub skipped: u32,
    /// Refused by the server; the detail is on the queue row.
    pub failed: u32,
    /// Still waiting; run the queue again to continue.
    pub pending: u32,
    pub stopped: bool,
}

impl Organizer<'_> {
    /// Queues the plan's moves as a run, ready for `run_moves`. Nothing moves until that is
    /// called, and the person confirms in between. Unsure mail is not queued.
    pub fn queue_moves(&self, plan: &Plan) -> Result<Option<i64>> {
        let items: Vec<(i64, String)> = plan
            .items
            .iter()
            .filter(|i| i.moves)
            .map(|i| (i.message_id, i.category.clone()))
            .collect();
        if items.is_empty() {
            return Ok(None);
        }
        self.queue(&items).map(Some)
    }

    pub(crate) fn queue(&self, items: &[(i64, String)]) -> Result<i64> {
        let s = self.st();
        s.atomic(|s| {
            let run = s.organize_new_run()?;
            s.organize_enqueue(run, items)?;
            Ok(run)
        })
        .map_err(Into::into)
    }

    /// Runs that still have moves waiting, after a restart or a stop.
    pub fn unfinished_runs(&self) -> Result<Vec<BatchCounts>> {
        Ok(self
            .st()
            .organize_batches()?
            .into_iter()
            .filter(|b| b.pending > 0)
            .collect())
    }

    /// Does the queued moves of a run in batches. Each move is saved and put in the Undo list
    /// as it is made, so running it again after a stop, a failure or a restart continues where
    /// it was. A server or sign-in failure ends the run with an error and leaves the rest
    /// waiting.
    pub async fn run_moves<M: Mailbox>(
        &self,
        mailbox: &mut M,
        run: i64,
        now: i64,
        stop: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<MoveReport> {
        let mut report = MoveReport::default();
        let total = self.count(run)?;
        let mut folders: HashMap<String, i64> = HashMap::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                report.stopped = true;
                break;
            }
            let rows = self.st().organize_pending(run, BATCH)?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                match self
                    .move_one(mailbox, &mut folders, run, row.message_id, &row.dest, now)
                    .await?
                {
                    Moved::Done => report.moved += 1,
                    Moved::Skipped(why) => {
                        self.st().organize_mark(row.id, "skipped", Some(&why))?;
                        report.skipped += 1;
                        continue;
                    }
                    Moved::Failed(why) => {
                        self.st().organize_mark(row.id, "failed", Some(&why))?;
                        report.failed += 1;
                        continue;
                    }
                }
                self.st().organize_mark(row.id, "done", None)?;
            }
            progress(Progress {
                phase: Phase::Moves,
                done: (report.moved + report.skipped + report.failed) as usize,
                total,
            });
        }
        report.pending = self
            .st()
            .organize_batches()?
            .iter()
            .find(|b| b.batch == run)
            .map_or(0, |b| b.pending);
        Ok(report)
    }

    fn count(&self, run: i64) -> Result<usize> {
        Ok(self
            .st()
            .organize_batches()?
            .iter()
            .find(|b| b.batch == run)
            .map_or(0, |b| (b.pending + b.done + b.skipped + b.failed) as usize))
    }

    async fn move_one<M: Mailbox>(
        &self,
        mailbox: &mut M,
        folders: &mut HashMap<String, i64>,
        run: i64,
        message_id: i64,
        dest: &str,
        now: i64,
    ) -> Result<Moved> {
        let Some(m) = self.st().message(message_id)? else {
            return Ok(Moved::Skipped("the message is gone".into()));
        };
        if m.flags.flagged {
            return Ok(Moved::Skipped("the message was flagged since".into()));
        }
        let in_inbox = if mailbox.kind() == LabelKind::Gmail {
            m.labels.iter().any(|l| l == INBOX_LABEL)
        } else {
            self.st()
                .folder(m.folder_id)?
                .is_some_and(|f| f.role.as_deref() == Some("inbox"))
        };
        if self.protected.covers(&m.from_addr).is_some() {
            return Ok(Moved::Skipped("the sender is protected".into()));
        }
        let fatal = |e: MailboxError| match e {
            MailboxError::Fatal(t) => Error::Mailbox(t),
            other => Error::Mailbox(other.to_string()),
        };
        if mailbox.kind() == LabelKind::Gmail {
            let add: Vec<String> = (!m.labels.iter().any(|l| l == dest))
                .then(|| dest.to_string())
                .into_iter()
                .collect();
            let remove: Vec<String> = m
                .labels
                .iter()
                .filter(|l| *l == INBOX_LABEL)
                .cloned()
                .collect();
            if add.is_empty() && remove.is_empty() {
                return Ok(Moved::Skipped("the message is already there".into()));
            }
            if !in_inbox {
                return Ok(Moved::Skipped(
                    "the message is no longer in the Inbox".into(),
                ));
            }
            match mailbox.relabel(message_id, &add, &remove).await {
                Ok(()) => {}
                Err(MailboxError::Item(e)) => return Ok(Moved::Failed(e)),
                Err(e) => return Err(fatal(e)),
            }
            let s = self.st();
            s.atomic(|s| {
                record(
                    s,
                    run,
                    UndoStage::Moves,
                    message_id,
                    m.message_id.clone(),
                    Change::Labels {
                        added: add.clone(),
                        removed: remove.clone(),
                    },
                    now,
                )
            })?;
            return Ok(Moved::Done);
        }
        let folder = match folders.get(dest) {
            Some(id) => *id,
            None => match mailbox.ensure_folder(dest).await {
                Ok(id) => *folders.entry(dest.to_string()).or_insert(id),
                Err(MailboxError::Item(e)) => return Ok(Moved::Failed(e)),
                Err(e) => return Err(fatal(e)),
            },
        };
        if m.folder_id == folder {
            return Ok(Moved::Skipped("the message is already there".into()));
        }
        if !in_inbox {
            return Ok(Moved::Skipped(
                "the message is no longer in the Inbox".into(),
            ));
        }
        let uid = match mailbox.move_to_folder(message_id, folder).await {
            Ok(uid) => uid,
            Err(MailboxError::Item(e)) => return Ok(Moved::Failed(e)),
            Err(e) => return Err(fatal(e)),
        };
        let s = self.st();
        s.atomic(|s| {
            record(
                s,
                run,
                UndoStage::Moves,
                message_id,
                m.message_id.clone(),
                Change::Moved {
                    from_folder: m.folder_id,
                    to_folder: folder,
                    to_uid: uid,
                },
                now,
            )
        })?;
        Ok(Moved::Done)
    }
}

enum Moved {
    Done,
    Skipped(String),
    Failed(String),
}
