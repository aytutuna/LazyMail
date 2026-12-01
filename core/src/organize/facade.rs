use crate::error::CoreError;
use crate::facade::Core;

use super::*;

#[uniffi::export]
impl Core {
    // Organize: the settings

    /// The folders mail is sorted into and the edits to the protected list.
    pub fn organize_settings(&self, account_id: String) -> Result<OrganizeSettings, CoreError> {
        self.run(self.shared.organize_settings(&account_id))
    }

    pub fn organize_add_folder(
        &self,
        account_id: String,
        name: String,
    ) -> Result<OrganizeSettings, CoreError> {
        self.run(
            self.shared
                .organize_edit_config(&account_id, |c| c.add_folder(&name)),
        )
    }

    /// Renames a folder of the plan, and what was sorted into it.
    pub fn organize_rename_folder(
        &self,
        account_id: String,
        old: String,
        new: String,
    ) -> Result<OrganizeSettings, CoreError> {
        self.run(
            self.shared
                .organize_edit(&account_id, |o| o.rename_folder(&old, &new)),
        )
    }

    /// Takes a folder out of the plan; what was sorted into it goes back to Unsure.
    pub fn organize_remove_folder(
        &self,
        account_id: String,
        name: String,
    ) -> Result<OrganizeSettings, CoreError> {
        self.run(
            self.shared
                .organize_edit(&account_id, |o| o.remove_folder(&name)),
        )
    }

    /// Adds an address or a domain to the protected list.
    pub fn organize_protect(
        &self,
        account_id: String,
        entry: String,
    ) -> Result<OrganizeSettings, CoreError> {
        let at = self.shared.now();
        self.run(self.shared.organize_edit_config(&account_id, |c| {
            c.protect(&entry, at);
            Ok(())
        }))
    }

    /// Takes an address or a domain off the protected list, default entries included.
    pub fn organize_unprotect(
        &self,
        account_id: String,
        entry: String,
    ) -> Result<OrganizeSettings, CoreError> {
        let at = self.shared.now();
        self.run(self.shared.organize_edit_config(&account_id, |c| {
            c.unprotect(&entry, at);
            Ok(())
        }))
    }

    // Organize: looking and planning

    /// Asks the model once per sender about the Inbox mail that has no decision yet. Decisions
    /// are saved as they come, so a stopped or failed look continues when called again. With
    /// `through` (from the estimate the person saw) only mail that had arrived by then is sent;
    /// none takes everything there is.
    /// Progress comes as `OrganizeProgress` events.
    pub fn organize_look(
        &self,
        account_id: String,
        through: Option<i64>,
    ) -> Result<OrganizeLookReport, CoreError> {
        self.run(self.shared.organize_look(&account_id, through))
    }

    /// Stops the account's running organizer job at its next step; what was done stays done.
    pub fn organize_cancel(&self, account_id: String) {
        self.shared.organize.cancel(&account_id);
    }

    /// What a sorting would do, counted per folder. Nothing is changed.
    pub fn organize_plan(&self, account_id: String) -> Result<OrganizePlan, CoreError> {
        self.shared.organize_plan(&account_id)
    }

    /// The senders whose mail never moves, with the reason.
    pub fn organize_protected(
        &self,
        account_id: String,
    ) -> Result<Vec<ProtectedSenderInfo>, CoreError> {
        self.shared.organize_protected(&account_id)
    }

    /// Senders left in Unsure, for one tap each with `organize_correct_sender`.
    pub fn organize_unsure(&self, account_id: String) -> Result<Vec<UnsureSenderInfo>, CoreError> {
        self.shared.organize_unsure(&account_id)
    }

    /// The person's own answer for a sender. It wins over the model and teaches the next look.
    pub fn organize_correct_sender(
        &self,
        account_id: String,
        address: String,
        category: String,
    ) -> Result<(), CoreError> {
        self.shared
            .organize_correct_sender(&account_id, &address, &category)
    }

    pub fn organize_correct_message(
        &self,
        account_id: String,
        message_id: i64,
        category: String,
    ) -> Result<(), CoreError> {
        self.shared
            .organize_correct_message(&account_id, message_id, &category)
    }

    // Organize: labels, moves and Undo

    /// Puts each planned message's folder name on it as a label, before anything moves.
    pub fn organize_apply_labels(
        &self,
        account_id: String,
    ) -> Result<OrganizeLabelReport, CoreError> {
        self.run(self.shared.organize_apply_labels(&account_id))
    }

    /// Takes in the labels another device kept for an account whose server holds none, from the
    /// synced settings; returns how many it took.
    pub fn organize_adopt_labels(&self, account_id: String) -> Result<u32, CoreError> {
        self.run(self.shared.organize_adopt_labels(&account_id))
    }

    /// A few messages from different senders under one label, for the person to check.
    pub fn organize_sample(
        &self,
        account_id: String,
        label: String,
        count: u32,
    ) -> Result<Vec<OrganizeSample>, CoreError> {
        self.shared.organize_sample(&account_id, &label, count)
    }

    /// Queues the moves of the plan the person saw, given by its `through`, as a run; nothing
    /// moves until `organize_run_moves`. Mail that arrived after that plan is not in it. None
    /// when there is nothing to move.
    pub fn organize_queue_moves(
        &self,
        account_id: String,
        through: i64,
    ) -> Result<Option<i64>, CoreError> {
        self.shared.organize_queue_moves(&account_id, through)
    }

    /// Runs that still have moves waiting, after a restart or a stop.
    pub fn organize_unfinished_runs(
        &self,
        account_id: String,
    ) -> Result<Vec<OrganizeRun>, CoreError> {
        self.shared.organize_unfinished_runs(&account_id)
    }

    /// Does a run's queued moves in batches; calling it again continues after a stop or a lost
    /// connection.
    pub fn organize_run_moves(
        &self,
        account_id: String,
        run: i64,
    ) -> Result<OrganizeMoveReport, CoreError> {
        self.run(self.shared.organize_run_moves(&account_id, run))
    }

    pub fn organize_undo_rows(
        &self,
        account_id: String,
    ) -> Result<Vec<OrganizeUndoRow>, CoreError> {
        self.shared.organize_undo_rows(&account_id)
    }

    pub fn organize_undo_batches(
        &self,
        account_id: String,
    ) -> Result<Vec<OrganizeUndoBatch>, CoreError> {
        self.shared.organize_undo_batches(&account_id)
    }

    pub fn organize_undo_one(
        &self,
        account_id: String,
        entry_id: i64,
    ) -> Result<UndoResult, CoreError> {
        self.run(self.shared.organize_undo_one(&account_id, entry_id))
    }

    /// Undoes one run, or everything the organizer did when `run` is none.
    pub fn organize_undo_all(
        &self,
        account_id: String,
        run: Option<i64>,
    ) -> Result<OrganizeUndoReport, CoreError> {
        self.run(self.shared.organize_undo_all(&account_id, run))
    }

    /// What a look at the mail would send and cost on the engine chosen for Organize, so the
    /// person sees who receives it before the first hosted or cloud request. `through` is what it
    /// counted; pass it to `organize_look`. It counts the sender
    /// requests, one for every 25 senders without a decision, and as the worst case the single
    /// emails of every sender that could come back mixed.
    pub fn organize_estimate(&self, account_id: String) -> Result<OrganizeEstimate, CoreError> {
        self.run(self.shared.organize_estimate(&account_id))
    }

    // Organize: new mail

    /// What `organize_propose` would send and cost, shown before it runs, with the `through` to
    /// pass it.
    pub fn organize_estimate_propose(
        &self,
        account_id: String,
    ) -> Result<OrganizeEstimate, CoreError> {
        self.run(self.shared.organize_estimate_propose(&account_id))
    }

    /// Proposes a folder for each new email since the last sort, up to `through` as for
    /// `organize_look`. Nothing moves until
    /// `organize_confirm_proposals` and `organize_run_moves`.
    pub fn organize_propose(
        &self,
        account_id: String,
        through: Option<i64>,
    ) -> Result<Vec<OrganizeProposal>, CoreError> {
        self.run(self.shared.organize_propose(&account_id, through))
    }

    pub fn organize_proposals(
        &self,
        account_id: String,
    ) -> Result<Vec<OrganizeProposal>, CoreError> {
        self.shared.organize_proposals(&account_id)
    }

    pub fn organize_change_proposal(
        &self,
        account_id: String,
        message_id: i64,
        category: String,
    ) -> Result<(), CoreError> {
        self.shared
            .organize_change_proposal(&account_id, message_id, &category)
    }

    pub fn organize_dismiss_proposals(
        &self,
        account_id: String,
        message_ids: Vec<i64>,
    ) -> Result<(), CoreError> {
        self.shared
            .organize_dismiss_proposals(&account_id, &message_ids)
    }

    /// Queues the confirmed proposals as a run for `organize_run_moves`.
    pub fn organize_confirm_proposals(
        &self,
        account_id: String,
        message_ids: Vec<i64>,
    ) -> Result<Option<i64>, CoreError> {
        self.shared
            .organize_confirm_proposals(&account_id, &message_ids)
    }
}
