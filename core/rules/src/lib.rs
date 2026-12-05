//! The person's own rules, server rules, unsubscribing and the daily newsletter digest.
//!
//! Rules are kept as one synced setting ([`SETTING_KEY`]) and run by themselves on the main
//! computer, the device that holds the lease from `lazymail-sync`. Rules the server can run
//! are written there only after a plan has been shown and confirmed; the rest keep running
//! here. Nothing in this crate sends mail: forwards are drafts, and the one mail it queues,
//! an unsubscribe by `mailto:`, goes into the Outbox only when the person has confirmed it.

mod archive;
mod digest;
mod done;
mod error;
mod managesieve;
mod model;
mod ops;
mod propose;
mod run;
mod server;
mod sieve;
mod undo;
mod unsubscribe;

pub use archive::{archive, plan_archive, ArchivePlan, ArchiveReport};
pub use digest::{
    build_digest, digest_task, is_newsletter, load_digest, DayRange, Digest, DigestEntry,
    DigestOutcome,
};
pub use error::{Error, Result};
pub use managesieve::{Capabilities, ManageSieve, Script, Transport, PORT as MANAGESIEVE_PORT};
pub use model::{Action, Conditions, Rule, RuleSet, RunOn, Verdict, SETTING_KEY};
pub use ops::{
    DraftFate, DraftRef, GmailMoveUndo, GraphMoveUndo, GraphOps, ImapOps, Journal, Lease, MailOps,
    INBOX_LABEL, UNDO_GMAIL_MOVE, UNDO_GRAPH_MOVE, UNDO_IMAP_MOVE,
};
pub use propose::{propose_rule, Proposal, ProposalRequest};
pub use run::{run_new_mail, Context, Effect, Notice, Outcome, Report, Stopped};
pub use server::{
    apply_graph, apply_sieve, graph_filters, plan_server, sieve_filters, ServerFilter, ServerKind,
    ServerPlan, Written,
};
pub use sieve::SCRIPT_NAME;
pub use undo::{revert, DraftUndo, FlagsUndo, LabelUndo, Reverted, LABEL, LABEL_RESTORE};
pub use unsubscribe::{
    perform, plan as plan_unsubscribe, Done, HttpPost, MailtoContext, Method, Post, UnsubscribePlan,
};
