//! Bulk archive by sender.

use lazymail_store::Store;

use crate::error::{Error, Result};
use crate::ops::MailOps;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivePlan {
    pub sender: String,
    pub folder_id: i64,
    pub folder: String,
    /// The account files mail by label, so archiving takes the message out of the Inbox label.
    pub gmail: bool,
    /// The Inbox messages from the sender that will move, newest first.
    pub messages: Vec<i64>,
    /// Flagged messages from the sender, which stay.
    pub kept_flagged: usize,
}

/// What would move: the Inbox mail from one address, except flagged mail. Nothing moves until
/// `archive` is called with the plan. Gmail has no Archive folder: archiving there only takes
/// the message out of the Inbox, and the plan names All Mail.
pub fn plan_archive(store: &Store, sender: &str, gmail: bool) -> Result<ArchivePlan> {
    if !gmail {
        store
            .role_folder("inbox")?
            .ok_or_else(|| Error::NoFolder("Inbox".into()))?;
    }
    let archive = if gmail {
        store
            .role_folder("all")?
            .ok_or_else(|| Error::NoFolder("All Mail".into()))?
    } else {
        store
            .role_folder("archive")?
            .ok_or_else(|| Error::NoFolder("Archive".into()))?
    };
    let scope = store.inbox_scope(gmail)?;
    let mut messages = Vec::new();
    let mut kept_flagged = 0;
    for id in store.messages_from(sender, &scope)? {
        match store.message(id)? {
            Some(m) if m.flags.flagged => kept_flagged += 1,
            Some(_) => messages.push(id),
            None => {}
        }
    }
    Ok(ArchivePlan {
        sender: sender.to_string(),
        folder_id: archive.id,
        folder: archive.name.clone(),
        gmail,
        messages,
        kept_flagged,
    })
}

#[derive(Debug, Default)]
pub struct ArchiveReport {
    pub moved: usize,
    /// Messages that did not move, with the reason.
    pub failed: Vec<(i64, String)>,
}

/// Moves the planned messages, one by one; each move is an entry in the Undo list. A message
/// that fails does not stop the others.
pub async fn archive<O: MailOps>(plan: &ArchivePlan, ops: &mut O, now: i64) -> ArchiveReport {
    let mut report = ArchiveReport::default();
    for id in &plan.messages {
        let moved = if plan.gmail {
            ops.leave_inbox(*id, None, now).await
        } else {
            ops.move_to(*id, plan.folder_id, now).await
        };
        match moved {
            Ok(()) => report.moved += 1,
            Err(e) => report.failed.push((*id, e.to_string())),
        }
    }
    report
}
