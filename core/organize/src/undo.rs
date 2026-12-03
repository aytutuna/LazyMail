use std::sync::atomic::{AtomicBool, Ordering};

use lazymail_imap::MoveUndo;
use lazymail_store::Store;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::mailbox::{Mailbox, MailboxError};
use crate::{Organizer, Phase, Progress};

/// The undo entries of the organizer's own changes. Plain IMAP moves made elsewhere in the app
/// before it kept its own Undo list are under "imap-move" and are listed and undone here too.
const KIND: &str = "organize";
const IMAP_MOVE: &str = "imap-move";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UndoStage {
    Labels,
    Moves,
}

/// What an entry puts back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change")]
pub enum Change {
    /// The message went from one folder to another; `to_uid` is where it landed.
    Moved {
        from_folder: i64,
        to_folder: i64,
        to_uid: Option<u32>,
    },
    /// Labels went on and off: `added` come off again and `removed` go back on. Gmail moves are
    /// of this kind too.
    Labels {
        added: Vec<String>,
        removed: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    run: i64,
    stage: UndoStage,
    message_id: i64,
    /// The Message-ID header, to find the message again when its row has been replaced.
    rfc_message_id: Option<String>,
    change: Change,
}

pub(crate) fn payload(
    run: i64,
    stage: UndoStage,
    message_id: i64,
    rfc_message_id: Option<String>,
    change: Change,
) -> Vec<u8> {
    serde_json::to_vec(&Record {
        run,
        stage,
        message_id,
        rfc_message_id,
        change,
    })
    .expect("plain data serializes")
}

/// Adds the entry for a change and returns its id. It is written before the server is changed,
/// so a crash in between cannot leave a change with no way back; an entry for a change that
/// turns out not to have happened is taken out again, and one for a move whose answer was lost
/// only fails to undo.
pub(crate) fn record(
    store: &Store,
    run: i64,
    stage: UndoStage,
    message_id: i64,
    rfc_message_id: Option<String>,
    change: Change,
    now: i64,
) -> lazymail_store::Result<i64> {
    store.push_undo(
        KIND,
        &payload(run, stage, message_id, rfc_message_id, change),
        now,
    )
}

/// One entry of the Undo list that the organizer can put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoRow {
    pub entry_id: i64,
    /// The organizer run that made it; None for a plain move made elsewhere.
    pub run: Option<i64>,
    pub stage: UndoStage,
    pub message_id: i64,
    pub created: i64,
    pub expires: i64,
}

/// A run's entries together, for "Undo all" of one sorting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoBatch {
    pub run: i64,
    pub stage: UndoStage,
    pub count: u32,
    pub created: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoOutcome {
    Restored,
    /// The mail was changed outside the organizer since, or is gone. The entry is used up.
    Skipped(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoReport {
    pub restored: u32,
    /// Changed elsewhere since: listed, not touched.
    pub skipped: Vec<(i64, String)>,
    pub stopped: bool,
}

fn decode(kind: &str, payload: &[u8]) -> Option<Record> {
    match kind {
        KIND => serde_json::from_slice(payload).ok(),
        IMAP_MOVE => {
            let m: MoveUndo = serde_json::from_slice(payload).ok()?;
            Some(Record {
                run: 0,
                stage: UndoStage::Moves,
                message_id: m.message_id,
                rfc_message_id: m.rfc_message_id,
                change: Change::Moved {
                    from_folder: m.from_folder,
                    to_folder: m.to_folder,
                    to_uid: m.to_uid,
                },
            })
        }
        _ => None,
    }
}

impl Organizer<'_> {
    /// The entries that can still be undone, newest first.
    pub fn undo_rows(&self, now: i64) -> Result<Vec<UndoRow>> {
        Ok(self
            .st()
            .undo_entries(now)?
            .into_iter()
            .filter_map(|e| {
                let r = decode(&e.kind, &e.payload)?;
                Some(UndoRow {
                    entry_id: e.id,
                    run: (r.run > 0).then_some(r.run),
                    stage: r.stage,
                    message_id: r.message_id,
                    created: e.created,
                    expires: e.expires,
                })
            })
            .collect())
    }

    pub fn undo_batches(&self, now: i64) -> Result<Vec<UndoBatch>> {
        let mut out: Vec<UndoBatch> = Vec::new();
        for row in self.undo_rows(now)? {
            let Some(run) = row.run else { continue };
            match out
                .iter_mut()
                .find(|b| b.run == run && b.stage == row.stage)
            {
                Some(b) => {
                    b.count += 1;
                    b.created = b.created.max(row.created);
                }
                None => out.push(UndoBatch {
                    run,
                    stage: row.stage,
                    count: 1,
                    created: row.created,
                }),
            }
        }
        Ok(out)
    }

    /// Puts one entry back, unless the mail was changed elsewhere since. A server or sign-in
    /// failure leaves the entry for another try.
    pub async fn undo_one<M: Mailbox>(
        &self,
        mailbox: &mut M,
        entry_id: i64,
        now: i64,
    ) -> Result<UndoOutcome> {
        let entry = self
            .st()
            .undo_entry(entry_id, now)?
            .ok_or(lazymail_store::Error::NotFound)?;
        let record = decode(&entry.kind, &entry.payload)
            .ok_or_else(|| Error::Corrupt(format!("undo entry {entry_id}")))?;
        let outcome = self.restore(mailbox, &record).await?;
        self.st().take_undo(entry_id, now)?;
        Ok(outcome)
    }

    /// Undoes every entry of one run, or of all the organizer's runs, newest first. Entries
    /// changed elsewhere are skipped and listed in the report.
    pub async fn undo_all<M: Mailbox>(
        &self,
        mailbox: &mut M,
        run: Option<i64>,
        now: i64,
        stop: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<UndoReport> {
        let rows: Vec<UndoRow> = self
            .undo_rows(now)?
            .into_iter()
            .filter(|r| match run {
                Some(n) => r.run == Some(n),
                // The list also shows older moves made elsewhere in the app; those are put back
                // one at a time, never by the organizer's "Undo all".
                None => r.run.is_some(),
            })
            .collect();
        let mut report = UndoReport::default();
        for (i, row) in rows.iter().enumerate() {
            if stop.load(Ordering::Relaxed) {
                report.stopped = true;
                break;
            }
            match self.undo_one(mailbox, row.entry_id, now).await? {
                UndoOutcome::Restored => report.restored += 1,
                UndoOutcome::Skipped(why) => report.skipped.push((row.message_id, why)),
            }
            if (i + 1) % 100 == 0 || i + 1 == rows.len() {
                progress(Progress {
                    phase: Phase::Undo,
                    done: i + 1,
                    total: rows.len(),
                });
            }
        }
        Ok(report)
    }

    async fn restore<M: Mailbox>(&self, mailbox: &mut M, r: &Record) -> Result<UndoOutcome> {
        let skip = |why: &str| Ok(UndoOutcome::Skipped(why.to_string()));
        match &r.change {
            Change::Moved {
                from_folder,
                to_folder,
                to_uid,
            } => {
                let (row, from_exists) = {
                    let s = self.st();
                    let mut row = s.message(r.message_id)?;
                    if row.is_none() {
                        if let Some(rfc) = &r.rfc_message_id {
                            if let Some(id) = s.find_in_folder(*to_folder, rfc)? {
                                row = s.message(id)?;
                            }
                        }
                    }
                    (row, s.folder(*from_folder)?.is_some())
                };
                let Some(row) = row else {
                    return skip("the message is gone");
                };
                if row.folder_id != *to_folder {
                    return skip("the message was moved again since");
                }
                if to_uid.is_some_and(|u| row.uid.is_some_and(|now| now != u)) {
                    return skip("the message changed on the server since");
                }
                if !from_exists {
                    return skip("the folder it came from is gone");
                }
                match mailbox.move_to_folder(row.id, *from_folder).await {
                    Ok(_) => Ok(UndoOutcome::Restored),
                    Err(MailboxError::Item(e)) => skip(&e),
                    Err(e) => Err(Error::Mailbox(e.to_string())),
                }
            }
            Change::Labels { added, removed } => {
                let Some(row) = self.st().message(r.message_id)? else {
                    return skip("the message is gone");
                };
                let off: Vec<String> = added
                    .iter()
                    .filter(|l| row.labels.contains(l))
                    .cloned()
                    .collect();
                let on: Vec<String> = removed
                    .iter()
                    .filter(|l| !row.labels.contains(l))
                    .cloned()
                    .collect();
                if off.is_empty() && on.is_empty() {
                    return skip("the labels were changed since");
                }
                let local = self.st().organize_get("local_labels")?.is_some();
                if !local {
                    match mailbox.relabel(row.id, &on, &off).await {
                        Ok(()) | Err(MailboxError::Unsupported) => {}
                        Err(MailboxError::Item(e)) => return skip(&e),
                        Err(e) => return Err(Error::Mailbox(e.to_string())),
                    }
                }
                let s = self.st();
                s.atomic(|s| {
                    for l in &off {
                        s.remove_label(row.id, l)?;
                    }
                    for l in &on {
                        s.add_label(row.id, l)?;
                    }
                    if r.stage == UndoStage::Labels {
                        s.organize_set_labelled(row.id, removed.first().map(String::as_str))?;
                    }
                    Ok(())
                })?;
                Ok(UndoOutcome::Restored)
            }
        }
    }
}
