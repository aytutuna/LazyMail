use crate::error::CoreError;
use crate::facade::Core;
use crate::organize::UndoResult;
use crate::types::{MailView, ViewInfo};

use super::*;

#[uniffi::export]
impl Core {
    /// Moves the message to the account's Trash. Nothing is deleted for good; Gmail and IMAP
    /// servers keep it there until the Trash is emptied. Can be undone.
    pub fn trash_message(&self, account_id: String, message_id: i64) -> Result<(), CoreError> {
        self.run(self.shared.trash_message(&account_id, message_id))
    }

    /// Deletes the message for good. Ask first: there is no way back.
    pub fn delete_forever(&self, account_id: String, message_id: i64) -> Result<(), CoreError> {
        self.run(self.shared.delete_forever(&account_id, message_id))
    }

    /// Takes the message out of the Inbox: into the Archive folder, which is made when the
    /// account has none, or on Gmail off the Inbox label. Can be undone.
    pub fn archive_message(&self, account_id: String, message_id: i64) -> Result<(), CoreError> {
        self.run(self.shared.archive_message(&account_id, message_id))
    }

    /// Makes a folder; on Gmail a label. `name` is the full path with the server's separator,
    /// `/` on Graph, and the folder inside which it is made must exist.
    pub fn create_folder(&self, account_id: String, name: String) -> Result<ViewInfo, CoreError> {
        self.run(self.shared.create_folder(&account_id, &name))
    }

    /// Renames a folder or a Gmail label to `name`, the full new path as `views` shows names
    /// (not just the last part). Graph keeps the folder under its parent. The special folders
    /// (Inbox, Sent, Trash and the like) are refused.
    pub fn rename_folder(
        &self,
        account_id: String,
        view: MailView,
        name: String,
    ) -> Result<(), CoreError> {
        self.run(self.shared.rename_folder(&account_id, &view, &name))
    }

    /// Deletes a folder with the mail in it, or takes a Gmail label off its messages (the mail
    /// stays in All Mail). A folder or label that holds mail or folders on the server is not
    /// deleted unless `seen` says at least as much: the call then returns what the server holds,
    /// to be shown and passed back as `seen`. It returns nothing once the delete is done.
    pub fn delete_folder(
        &self,
        account_id: String,
        view: MailView,
        seen: Option<FolderHolds>,
    ) -> Result<Option<FolderHolds>, CoreError> {
        self.run(self.shared.delete_folder(&account_id, &view, seen))
    }

    /// Deletes every message in the account's Trash or Junk folder for good and returns how
    /// many. A folder that holds mail on the server is refused unless `confirm` is set.
    pub fn empty_folder(
        &self,
        account_id: String,
        folder_id: i64,
        confirm: bool,
    ) -> Result<u32, CoreError> {
        self.run(self.shared.empty_folder(&account_id, folder_id, confirm))
    }

    /// Puts a label on a message or takes it off: a Gmail label, an IMAP keyword or an Outlook
    /// category, as the account has them.
    pub fn edit_label(
        &self,
        account_id: String,
        message_id: i64,
        label: String,
        on: bool,
    ) -> Result<(), CoreError> {
        self.run(self.shared.edit_label(&account_id, message_id, &label, on))
    }

    /// Puts back the person's latest move, archive, trash or label edit; none when there is nothing to undo.
    pub fn undo_last(&self, account_id: String) -> Result<Option<UndoResult>, CoreError> {
        self.run(self.shared.undo_last(&account_id))
    }

    /// The person's own moves, archives and trashings that can still be undone, newest first.
    pub fn action_undo_rows(&self, account_id: String) -> Result<Vec<ActionUndoRow>, CoreError> {
        self.shared.action_undo_rows(&account_id)
    }

    /// The undo rows of messages that sit in one folder, as Empty Trash needs to forget them.
    pub fn action_undo_rows_in_folder(
        &self,
        account_id: String,
        folder_id: i64,
    ) -> Result<Vec<ActionUndoRow>, CoreError> {
        self.shared
            .action_undo_rows_in_folder(&account_id, folder_id)
    }

    pub fn action_undo(&self, account_id: String, entry_id: i64) -> Result<UndoResult, CoreError> {
        self.run(self.shared.action_undo(&account_id, entry_id))
    }
}
