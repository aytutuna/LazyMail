use clap::Subcommand;
use lazymail_core::{ActionKind, Core, FolderHolds, UndoResult};

use crate::{find_folder, find_view, Failure};

#[derive(Subcommand)]
pub enum ActCmd {
    /// Move a message to the Trash
    Trash {
        account: String,
        message: i64,
    },
    /// Delete a message for good
    DeleteForever {
        account: String,
        message: i64,
    },
    /// Take a message out of the Inbox
    Archive {
        account: String,
        message: i64,
    },
    /// Put a label on a message, or take it off
    Label {
        account: String,
        message: i64,
        label: String,
        #[arg(long)]
        remove: bool,
    },
    /// Make a folder, or on Gmail a label
    FolderNew {
        account: String,
        name: String,
    },
    /// Rename a folder; "label:NAME" for a Gmail label
    FolderRename {
        account: String,
        folder: String,
        name: String,
    },
    /// Delete a folder with its mail; "label:NAME" for a Gmail label
    FolderDelete {
        account: String,
        folder: String,
        #[arg(long)]
        yes: bool,
    },
    /// Delete everything in the Trash or Junk folder for good
    Empty {
        account: String,
        folder: String,
        #[arg(long)]
        yes: bool,
    },
    /// Put back the latest move, archive or trash
    UndoLast {
        account: String,
    },
    /// What can be undone
    UndoList {
        account: String,
    },
    Undo {
        account: String,
        entry: i64,
    },
}

fn outcome(r: UndoResult) -> String {
    match r {
        UndoResult::Restored => "restored".into(),
        UndoResult::Skipped { reason } => format!("skipped: {reason}"),
    }
}

pub fn act(core: &Core, cmd: ActCmd) -> Result<(), Failure> {
    match cmd {
        ActCmd::Trash { account, message } => core.trash_message(account, message)?,
        ActCmd::DeleteForever { account, message } => core.delete_forever(account, message)?,
        ActCmd::Archive { account, message } => core.archive_message(account, message)?,
        ActCmd::Label {
            account,
            message,
            label,
            remove,
        } => core.edit_label(account, message, label, !remove)?,
        ActCmd::FolderNew { account, name } => {
            let v = core.create_folder(account, name)?;
            println!("{:?}", v.view);
        }
        ActCmd::FolderRename {
            account,
            folder,
            name,
        } => {
            let view = find_view(core, &account, &folder)?;
            core.rename_folder(account, view, name)?;
        }
        ActCmd::FolderDelete {
            account,
            folder,
            yes,
        } => {
            let view = find_view(core, &account, &folder)?;
            let seen = yes.then_some(FolderHolds {
                messages: u32::MAX,
                folders: u32::MAX,
            });
            if let Some(h) = core.delete_folder(account, view, seen)? {
                return Err(format!(
                    "holds {} messages and {} folders; pass --yes to delete them too",
                    h.messages, h.folders
                )
                .into());
            }
        }
        ActCmd::Empty {
            account,
            folder,
            yes,
        } => {
            let id = find_folder(core, &account, &folder)?;
            let n = core.empty_folder(account, id, yes)?;
            println!("{n} deleted");
        }
        ActCmd::UndoLast { account } => match core.undo_last(account)? {
            Some(r) => println!("{}", outcome(r)),
            None => println!("nothing to undo"),
        },
        ActCmd::UndoList { account } => {
            for r in core.action_undo_rows(account)? {
                let what = match r.action {
                    ActionKind::Move => "move",
                    ActionKind::Archive => "archive",
                    ActionKind::Trash => "trash",
                    ActionKind::LabelAdd => "label-add",
                    ActionKind::LabelRemove => "label-remove",
                    ActionKind::ArchiveSender => "archive-sender",
                };
                println!("{} {what} message {}", r.entry_id, r.message_id);
            }
        }
        ActCmd::Undo { account, entry } => {
            println!("{}", outcome(core.action_undo(account, entry)?))
        }
    }
    Ok(())
}
