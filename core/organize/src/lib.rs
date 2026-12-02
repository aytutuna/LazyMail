//! The organizer of plan section 14: mail grouped by sender, one model answer per sender, labels
//! first, moves after confirmation, Undo, and proposals for new mail.
//!
//! State lives in the account's store (decisions, the move queue, the labels applied, the
//! pending proposals); the person's settings are a [`Config`] the caller keeps. The mail server
//! is reached through [`Mailbox`], with IMAP and Graph versions here.

mod config;
mod error;
mod labels;
mod look;
mod mailbox;
mod moves;
mod plan;
mod prompt;
mod propose;
mod protect;
#[cfg(feature = "testset")]
pub mod score;
mod undo;

use std::sync::{Mutex, MutexGuard};

use lazymail_ai::{AiLog, Engine, Policy, PriceTable};
use lazymail_store::Store;

pub use config::{Config, DEFAULT_FOLDERS, UNSURE};
pub use error::{Error, Result};
pub use labels::{LabelReport, LocalLabel, Sample};
pub use lazymail_store::{BatchCounts, Scope};
pub use look::LookReport;
pub use mailbox::{
    find_folder, keyword_of, GraphMailbox, ImapMailbox, LabelKind, Mailbox, MailboxError,
};
pub use moves::MoveReport;
pub use plan::{inbox_scope, FolderPlan, Plan, PlanItem, ProtectedSender, UnsureSender};
pub use propose::Proposal;
pub use protect::{addresses, school_domains_of, Protected, Why};
pub use undo::{Change, UndoBatch, UndoOutcome, UndoReport, UndoRow, UndoStage};

/// Which long job a progress report is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// One answer per sender.
    Senders,
    /// Single emails of mixed senders.
    Emails,
    Labels,
    Moves,
    Undo,
    /// New mail.
    Propose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub done: usize,
    pub total: usize,
}

/// The engine and what it may be sent, as the AI crate wants them.
pub struct Ai<'a> {
    pub engine: &'a dyn Engine,
    pub policy: &'a Policy,
    pub prices: &'a PriceTable,
    pub log: &'a dyn AiLog,
}

/// One account's organizer.
pub struct Organizer<'a> {
    pub(crate) account: String,
    pub(crate) store: &'a Mutex<Store>,
    pub(crate) config: Config,
    pub(crate) protected: Protected,
}

impl<'a> Organizer<'a> {
    /// Reads the protected list from the account's Sent mail and the config.
    pub fn new(account: &str, store: &'a Mutex<Store>, config: Config) -> Result<Organizer<'a>> {
        let protected = Protected::load(&config, &store.lock().unwrap())?;
        Ok(Organizer::with_protected(account, store, config, protected))
    }

    pub fn with_protected(
        account: &str,
        store: &'a Mutex<Store>,
        config: Config,
        protected: Protected,
    ) -> Organizer<'a> {
        Organizer {
            account: account.to_string(),
            store,
            config,
            protected,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn protected(&self) -> &Protected {
        &self.protected
    }

    pub(crate) fn st(&self) -> MutexGuard<'_, Store> {
        self.store.lock().unwrap()
    }

    /// The arrival number of the newest message in the store: what a look or a proposal
    /// covers when it is given no bound.
    pub fn last_arrival(&self) -> Result<i64> {
        Ok(self.st().last_arrival()?)
    }

    /// The set's own spelling of a folder name, or an error.
    pub(crate) fn folder(&self, name: &str) -> Result<String> {
        self.config
            .canonical(name)
            .map(str::to_string)
            .ok_or_else(|| Error::UnknownFolder(name.to_string()))
    }

    /// Takes a folder out of the plan; what was sorted into it goes to Unsure.
    pub fn remove_folder(&mut self, name: &str) -> Result<()> {
        let name = self.folder(name)?;
        self.config.remove_folder(&name)?;
        self.st().organize_rename_category(&name, UNSURE)?;
        Ok(())
    }

    /// Renames a folder of the plan and what was sorted into it.
    pub fn rename_folder(&mut self, old: &str, new: &str) -> Result<()> {
        let old = self.folder(old)?;
        self.config.rename_folder(&old, new)?;
        self.st().organize_rename_category(&old, new.trim())?;
        Ok(())
    }
}
