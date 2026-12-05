use std::sync::Mutex;

use lazymail_store::{Store, UndoEntry};
use serde::{Deserialize, Serialize};

use crate::error::Result;
use lazymail_imap::MoveUndo;

use crate::ops::{
    DraftFate, DraftRef, GmailMoveUndo, GraphMoveUndo, MailOps, INBOX_LABEL, UNDO_GMAIL_MOVE,
    UNDO_GRAPH_MOVE, UNDO_IMAP_MOVE,
};

/// Kinds of Undo entry this crate writes, with the move kinds of `ops`. "imap-move", the plain
/// moves of the rest of the app, is left to the code that makes them.
pub const FLAGS: &str = "rule-flags";
pub const LABEL: &str = "rule-label";
pub const DRAFT: &str = "rule-draft";
/// A label the person took off, to put back.
pub const LABEL_RESTORE: &str = "label-restore";

/// Read and flagged before and after a rule changed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagsUndo {
    pub rule: String,
    pub message_id: i64,
    pub before: (bool, bool),
    pub after: (bool, bool),
}

/// A label that was added, or with `LABEL_RESTORE` one that was taken off. A label the person
/// edited has no rule, so `rule` is empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelUndo {
    pub rule: String,
    pub message_id: i64,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftUndo {
    pub rule: String,
    pub message_id: i64,
    pub draft: DraftRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reverted {
    Restored,
    /// Left as it is: the person changed the message since, or it is gone.
    Skipped(&'static str),
    /// Not an entry of this crate.
    NotMine,
}

/// Undoes one entry of the Undo list. An entry that is restored or skipped leaves the list; one
/// that fails stays. Moves undone through `ops` make an entry of their own, as any move does.
pub async fn revert<O: MailOps>(
    store: &Mutex<Store>,
    ops: &mut O,
    entry: &UndoEntry,
    now: i64,
) -> Result<Reverted> {
    let outcome = match entry.kind.as_str() {
        FLAGS => {
            let e: FlagsUndo = serde_json::from_slice(&entry.payload)?;
            let current = store.lock().unwrap().message(e.message_id)?;
            match current {
                None => Reverted::Skipped("the message is gone"),
                Some(m) if (m.flags.seen, m.flags.flagged) != e.after => {
                    Reverted::Skipped("the message was changed since")
                }
                Some(m) => {
                    let mut flags = m.flags;
                    (flags.seen, flags.flagged) = e.before;
                    ops.set_flags(m.id, flags).await?;
                    Reverted::Restored
                }
            }
        }
        LABEL => {
            let e: LabelUndo = serde_json::from_slice(&entry.payload)?;
            let current = store.lock().unwrap().message(e.message_id)?;
            match current {
                None => Reverted::Skipped("the message is gone"),
                Some(m) if !m.labels.contains(&e.label) => {
                    Reverted::Skipped("the label was removed since")
                }
                Some(m) => {
                    ops.set_label(m.id, &e.label, false).await?;
                    Reverted::Restored
                }
            }
        }
        LABEL_RESTORE => {
            let e: LabelUndo = serde_json::from_slice(&entry.payload)?;
            let current = store.lock().unwrap().message(e.message_id)?;
            match current {
                None => Reverted::Skipped("the message is gone"),
                Some(m) if m.labels.contains(&e.label) => {
                    Reverted::Skipped("the label is back already")
                }
                Some(m) => {
                    ops.set_label(m.id, &e.label, true).await?;
                    Reverted::Restored
                }
            }
        }
        UNDO_GRAPH_MOVE => {
            let e: GraphMoveUndo = serde_json::from_slice(&entry.payload)?;
            let current = store.lock().unwrap().message(e.message_id)?;
            match current {
                None => Reverted::Skipped("the message is gone"),
                Some(m) if m.folder_id != e.to_folder => {
                    Reverted::Skipped("the message was moved since")
                }
                Some(m) => {
                    ops.move_back(m.id, e.from_folder).await?;
                    Reverted::Restored
                }
            }
        }
        UNDO_IMAP_MOVE => {
            let e: MoveUndo = serde_json::from_slice(&entry.payload)?;
            let (row, from_exists) = {
                let s = store.lock().unwrap();
                let mut row = s.message(e.message_id)?;
                if row.is_none() {
                    if let Some(rfc) = &e.rfc_message_id {
                        if let Some(id) = s.find_in_folder(e.to_folder, rfc)? {
                            row = s.message(id)?;
                        }
                    }
                }
                (row, s.folder(e.from_folder)?.is_some())
            };
            match row {
                None => Reverted::Skipped("the message is gone"),
                Some(m) if m.folder_id != e.to_folder => {
                    Reverted::Skipped("the message was moved again since")
                }
                Some(m) if e.to_uid.is_some_and(|u| m.uid.is_some_and(|now| now != u)) => {
                    Reverted::Skipped("the message changed on the server since")
                }
                Some(_) if !from_exists => Reverted::Skipped("the folder it came from is gone"),
                Some(m) => {
                    ops.move_back(m.id, e.from_folder).await?;
                    Reverted::Restored
                }
            }
        }
        UNDO_GMAIL_MOVE => {
            let e: GmailMoveUndo = serde_json::from_slice(&entry.payload)?;
            let current = store.lock().unwrap().message(e.message_id)?;
            match current {
                None => Reverted::Skipped("the message is gone"),
                Some(m) if m.labels.iter().any(|l| l == INBOX_LABEL) => {
                    Reverted::Skipped("the message is back in the Inbox")
                }
                Some(m) if e.label.as_ref().is_some_and(|l| !m.labels.contains(l)) => {
                    Reverted::Skipped("the label was removed since")
                }
                Some(m) => {
                    ops.return_to_inbox(m.id, e.label.as_deref()).await?;
                    Reverted::Restored
                }
            }
        }
        DRAFT => {
            let e: DraftUndo = serde_json::from_slice(&entry.payload)?;
            match ops.trash_draft(&e.draft).await? {
                DraftFate::Trashed => Reverted::Restored,
                DraftFate::Gone => Reverted::Skipped("the draft is gone"),
                DraftFate::Changed => Reverted::Skipped("the draft was changed or sent since"),
            }
        }
        _ => return Ok(Reverted::NotMine),
    };
    store.lock().unwrap().take_undo(entry.id, now)?;
    Ok(outcome)
}
