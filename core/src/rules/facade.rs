use crate::error::CoreError;
use crate::facade::Core;
use crate::organize::UndoResult;

use super::*;

impl Core {
    /// Runs ManageSieve on a port of the test's own.
    #[doc(hidden)]
    #[cfg(feature = "dev-key")]
    pub fn set_sieve_port_override(&self, port: Option<u16>) {
        *self.shared.rules.sieve_port.lock().unwrap() = port;
    }
}

#[uniffi::export]
impl Core {
    // Rules

    /// The person's rules, in the order they run. They are one synced setting, so this needs the
    /// settings sync to be ready.
    pub fn rules(&self) -> Result<Vec<RuleInfo>, CoreError> {
        self.run(self.shared.rules())
    }

    /// Saves a rule, at the end of the list or in place of the one with its id. A rule with an
    /// empty id is new; the saved rule is returned with its id.
    pub fn rule_save(&self, rule: RuleInfo) -> Result<RuleInfo, CoreError> {
        self.run(self.shared.rule_save(rule))
    }

    pub fn rule_remove(&self, rule_id: String) -> Result<bool, CoreError> {
        self.run(self.shared.rule_remove(&rule_id))
    }

    pub fn rule_set_enabled(&self, rule_id: String, enabled: bool) -> Result<(), CoreError> {
        self.run(self.shared.rule_set_enabled(&rule_id, enabled))
    }

    /// Runs the rules on the Inbox mail that arrived since the last run, on the main computer
    /// only. Call it after an account's sync; `RuleNotice` events carry what to notify about.
    pub fn rules_run(&self, account_id: String) -> Result<RulesRunReport, CoreError> {
        self.run(self.shared.rules_run(&account_id))
    }

    /// The Undo entries that rules made, newest first.
    pub fn rules_undo_rows(&self, account_id: String) -> Result<Vec<RuleUndoRow>, CoreError> {
        self.shared.rules_undo_rows(&account_id)
    }

    pub fn rules_undo(&self, account_id: String, entry_id: i64) -> Result<UndoResult, CoreError> {
        self.run(self.shared.rules_undo(&account_id, entry_id))
    }

    /// Asks the AI for a rule that does what the person describes. It does not run until it is
    /// saved with `rule_save`. `example_ids` are messages the rule should catch.
    pub fn rule_propose(
        &self,
        account_id: String,
        description: String,
        example_ids: Vec<i64>,
    ) -> Result<RuleProposal, CoreError> {
        self.run(
            self.shared
                .rule_propose(&account_id, &description, &example_ids),
        )
    }

    // Rules on the server

    /// What would be written to the server for these rules, together with the ones it already
    /// runs. Nothing is written. It fails with `Unsupported` where the server cannot run rules.
    pub fn rules_server_plan(
        &self,
        account_id: String,
        rule_ids: Vec<String>,
        release_ids: Vec<String>,
    ) -> Result<ServerRulesPlan, CoreError> {
        self.run(
            self.shared
                .rules_server_plan(&account_id, &rule_ids, &release_ids),
        )
    }

    /// Writes the plan to the server, after the person confirmed it. An active script of the
    /// person's own is never replaced. `release_ids` are rules the server runs that go back to
    /// the computer; a rule has to be released before it can be changed, turned off or removed.
    /// Returns the names of old Outlook rules that could not be removed and still run there.
    pub fn rules_server_apply(
        &self,
        account_id: String,
        rule_ids: Vec<String>,
        release_ids: Vec<String>,
    ) -> Result<Vec<String>, CoreError> {
        self.run(
            self.shared
                .rules_server_apply(&account_id, &rule_ids, &release_ids),
        )
    }

    /// For a rule the server runs when the server plan cannot be written (the script was edited
    /// on the server, another script is active, the sign-in is gone): puts the rule back on the
    /// computer without touching the server. Returns what the person must remove there by hand.
    pub fn rule_release_here(&self, rule_id: String) -> Result<String, CoreError> {
        self.run(self.shared.rule_release_here(&rule_id))
    }

    /// The filters already on the server, read only.
    pub fn rules_server_filters(
        &self,
        account_id: String,
    ) -> Result<Vec<ServerFilterInfo>, CoreError> {
        self.run(self.shared.rules_server_filters(&account_id))
    }

    // Unsubscribe and archive

    /// How a message lets the person unsubscribe, or none when it is not a list message.
    pub fn unsubscribe_offer(
        &self,
        account_id: String,
        message_id: i64,
    ) -> Result<Option<UnsubscribeOffer>, CoreError> {
        self.shared.unsubscribe_offer(&account_id, message_id)
    }

    /// Does the `method_index`th way of the offer, once the person confirmed it.
    pub fn unsubscribe_perform(
        &self,
        account_id: String,
        message_id: i64,
        method_index: u32,
    ) -> Result<UnsubscribeDone, CoreError> {
        self.run(
            self.shared
                .unsubscribe_perform(&account_id, message_id, method_index as usize),
        )
    }

    /// What archiving a sender's Inbox mail would move.
    pub fn archive_offer(
        &self,
        account_id: String,
        sender: String,
    ) -> Result<ArchiveOffer, CoreError> {
        self.shared.archive_offer(&account_id, &sender)
    }

    pub fn archive_sender(
        &self,
        account_id: String,
        sender: String,
    ) -> Result<ArchiveResult, CoreError> {
        self.run(self.shared.archive_sender(&account_id, &sender))
    }

    // Digest

    /// Makes an account's digest of the newsletters of one day, on the main computer. `start`
    /// and `end` bound the day in the person's time zone, as Unix seconds. The core reads the
    /// power source itself; on battery nothing is built. With the `through` of the estimate the
    /// person saw, newsletters that came later are left out. A day that already has its digest
    /// gets the newsletters that arrived since added to it as a second part, with its own limit;
    /// when there are none the answer is `Exists`.
    pub fn digest_build(
        &self,
        account_id: String,
        day: String,
        start: i64,
        end: i64,
        through: Option<i64>,
    ) -> Result<DigestResult, CoreError> {
        self.run(
            self.shared
                .digest_build(&account_id, &day, start, end, through),
        )
    }

    /// The cost and recipient of building a day's digest, worked out without sending anything.
    /// `start` and `end` are as for `digest_build`. For a day that has its digest, only the
    /// newsletters that arrived since count.
    pub fn digest_estimate(
        &self,
        account_id: String,
        day: String,
        start: i64,
        end: i64,
    ) -> Result<DigestEstimate, CoreError> {
        self.run(self.shared.digest_estimate(&account_id, &day, start, end))
    }

    pub fn digest(&self, account_id: String, day: String) -> Result<Option<DigestInfo>, CoreError> {
        self.shared.digest(&account_id, &day)
    }

    /// The days that have a digest, newest first.
    pub fn digest_days(&self, account_id: String, limit: u32) -> Result<Vec<String>, CoreError> {
        self.shared.digest_days(&account_id, limit)
    }
}
