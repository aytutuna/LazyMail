use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use lazymail_store::{BatchCounts, Scope};

use crate::error::{Error, Result};
use crate::mailbox::{LabelKind, Mailbox, MailboxError};
use crate::plan::Plan;
use crate::undo::{payload, record, Change, UndoStage};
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
        self.queue_in(&items, Some(&plan.scope)).map(Some)
    }

    pub(crate) fn queue(&self, items: &[(i64, String)]) -> Result<i64> {
        self.queue_in(items, None)
    }

    /// Queues the moves of a run. With a scope, a message that has left it by the time its turn
    /// comes is not moved.
    fn queue_in(&self, items: &[(i64, String)], scope: Option<&Scope>) -> Result<i64> {
        let s = self.st();
        s.atomic(|s| {
            let run = s.organize_new_run()?;
            s.organize_enqueue(run, items)?;
            if let Some(scope) = scope {
                s.organize_put(&scope_key(run), encode(scope).as_bytes())?;
            }
            Ok(run)
        })
        .map_err(Into::into)
    }

    fn run_scope(&self, run: i64) -> Result<Option<Scope>> {
        Ok(self
            .st()
            .organize_get(&scope_key(run))?
            .and_then(|v| decode(&String::from_utf8_lossy(&v))))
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
        let mut seen = Seen {
            scope: self.run_scope(run)?,
            ..Seen::default()
        };
        for r in self.undo_rows(now)? {
            if r.run == Some(run) && r.stage == UndoStage::Moves {
                seen.stale.entry(r.message_id).or_default().push(r.entry_id);
            }
        }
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
                    .move_one(mailbox, &mut seen, run, row.message_id, &row.dest, now)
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

    /// An entry an earlier try of this run wrote before it was cut off is replaced by the one
    /// of the move made now.
    fn drop_stale(&self, seen: &mut Seen, message_id: i64, now: i64) -> Result<()> {
        for entry in seen.stale.remove(&message_id).unwrap_or_default() {
            self.st().take_undo(entry, now)?;
        }
        Ok(())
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
        seen: &mut Seen,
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
        let in_scope = match &seen.scope {
            None => true,
            Some(Scope::Folders(ids)) => ids.contains(&m.folder_id),
            Some(Scope::Label(label)) => m.labels.contains(label),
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
            if !in_scope {
                return Ok(Moved::Skipped(NOT_IN_SCOPE.into()));
            }
            self.drop_stale(seen, message_id, now)?;
            let entry = record(
                &self.st(),
                run,
                UndoStage::Moves,
                message_id,
                m.message_id.clone(),
                Change::Labels {
                    added: add.clone(),
                    removed: remove.clone(),
                },
                now,
            )?;
            match mailbox.relabel(message_id, &add, &remove).await {
                Ok(()) => {}
                Err(MailboxError::Item(e)) => {
                    self.st().take_undo(entry, now)?;
                    return Ok(Moved::Failed(e));
                }
                Err(e) => return Err(fatal(e)),
            }
            return Ok(Moved::Done);
        }
        let folder = match seen.folders.get(dest) {
            Some(id) => *id,
            None => match mailbox.ensure_folder(dest).await {
                Ok(id) => *seen.folders.entry(dest.to_string()).or_insert(id),
                Err(MailboxError::Item(e)) => return Ok(Moved::Failed(e)),
                Err(e) => return Err(fatal(e)),
            },
        };
        if m.folder_id == folder {
            return Ok(Moved::Skipped("the message is already there".into()));
        }
        if !in_scope {
            return Ok(Moved::Skipped(NOT_IN_SCOPE.into()));
        }
        self.drop_stale(seen, message_id, now)?;
        let entry = record(
            &self.st(),
            run,
            UndoStage::Moves,
            message_id,
            m.message_id.clone(),
            Change::Moved {
                from_folder: m.folder_id,
                to_folder: folder,
                to_uid: None,
            },
            now,
        )?;
        match mailbox.move_to_folder(message_id, folder).await {
            Ok(Some(uid)) => {
                let change = Change::Moved {
                    from_folder: m.folder_id,
                    to_folder: folder,
                    to_uid: Some(uid),
                };
                let landed = payload(
                    run,
                    UndoStage::Moves,
                    message_id,
                    m.message_id.clone(),
                    change,
                );
                self.st().set_undo_payload(entry, &landed)?;
            }
            Ok(None) => {}
            Err(MailboxError::Item(e)) => {
                self.st().take_undo(entry, now)?;
                return Ok(Moved::Failed(e));
            }
            Err(e) => return Err(fatal(e)),
        }
        Ok(Moved::Done)
    }
}

/// What a run of moves keeps between messages.
#[derive(Default)]
struct Seen {
    /// The folders already looked up or made, by name.
    folders: HashMap<String, i64>,
    /// Entries that earlier tries of the run left for messages, by message row.
    stale: HashMap<i64, Vec<i64>>,
    /// The mail the run was planned over.
    scope: Option<Scope>,
}

const NOT_IN_SCOPE: &str = "the message is no longer where the plan found it";

fn scope_key(run: i64) -> String {
    format!("scope.{run}")
}

fn encode(scope: &Scope) -> String {
    match scope {
        Scope::Folders(ids) => {
            let ids: Vec<String> = ids.iter().map(i64::to_string).collect();
            format!("folders:{}", ids.join(","))
        }
        Scope::Label(label) => format!("label:{label}"),
    }
}

fn decode(text: &str) -> Option<Scope> {
    if let Some(label) = text.strip_prefix("label:") {
        return Some(Scope::Label(label.to_string()));
    }
    let ids = text.strip_prefix("folders:")?;
    let ids: Option<Vec<i64>> = ids
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().ok())
        .collect();
    Some(Scope::Folders(ids?))
}

enum Moved {
    Done,
    Skipped(String),
    Failed(String),
}
