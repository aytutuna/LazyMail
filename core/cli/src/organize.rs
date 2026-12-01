use clap::Subcommand;
use lazymail_core::{Core, UndoResult};

use crate::Failure;

#[derive(Subcommand)]
pub enum OrganizeCmd {
    /// The folder set and the edits to the protected list
    Settings,
    AddFolder {
        name: String,
    },
    RenameFolder {
        old: String,
        new: String,
    },
    RemoveFolder {
        name: String,
    },
    /// Put an address or a domain on the protected list
    Protect {
        entry: String,
    },
    Unprotect {
        entry: String,
    },
    /// Who would receive a look and what it could cost, before it runs
    Estimate,
    /// Ask the model about the Inbox senders that have no decision yet
    Look {
        /// Only mail that had arrived by this arrival number, as the estimate printed
        #[arg(long)]
        through: Option<i64>,
    },
    /// What a sorting would do, counted per folder
    Plan,
    /// The senders whose mail never moves, with the reason
    Protected,
    /// Senders left in Unsure
    Unsure,
    /// Sort a sender yourself
    Correct {
        address: String,
        category: String,
    },
    /// Put each planned message's folder name on it as a label
    Labels,
    /// A few messages under one label
    Sample {
        label: String,
        #[arg(long, default_value_t = 5)]
        count: u32,
    },
    /// Queue the plan's moves as a run
    Queue,
    /// Runs with moves still waiting
    Runs,
    /// Do a run's moves
    Move {
        run: i64,
    },
    /// The sortings that can be undone
    UndoList,
    UndoOne {
        entry: i64,
    },
    /// Undo one run, or every run
    UndoAll {
        #[arg(long)]
        run: Option<i64>,
    },
    /// Propose a folder for each new email
    Propose {
        #[arg(long)]
        through: Option<i64>,
    },
    /// What proposing would send and cost
    EstimatePropose,
    Proposals,
    Confirm {
        messages: Vec<i64>,
    },
    Dismiss {
        messages: Vec<i64>,
    },
}

fn outcome(r: UndoResult) -> String {
    match r {
        UndoResult::Restored => "restored".into(),
        UndoResult::Skipped { reason } => format!("skipped: {reason}"),
    }
}

pub fn organize(core: &Core, account: String, cmd: OrganizeCmd) -> Result<(), Failure> {
    let a = account;
    match cmd {
        OrganizeCmd::Settings => print_settings(core.organize_settings(a)?),
        OrganizeCmd::AddFolder { name } => print_settings(core.organize_add_folder(a, name)?),
        OrganizeCmd::RenameFolder { old, new } => {
            print_settings(core.organize_rename_folder(a, old, new)?)
        }
        OrganizeCmd::RemoveFolder { name } => print_settings(core.organize_remove_folder(a, name)?),
        OrganizeCmd::Protect { entry } => print_settings(core.organize_protect(a, entry)?),
        OrganizeCmd::Unprotect { entry } => print_settings(core.organize_unprotect(a, entry)?),
        OrganizeCmd::Estimate => print_estimate(core.organize_estimate(a)?),
        OrganizeCmd::Look { through } => {
            let r = core.organize_look(a, through)?;
            println!(
                "asked {} senders in {} requests: {} decided, {} mixed, {} emails read, {} protected, {} unanswered{}",
                r.asked,
                r.requests,
                r.decided,
                r.mixed,
                r.emails,
                r.protected,
                r.unanswered,
                if r.stopped { " (stopped)" } else { "" }
            );
            if let Some(cost) = r.cost_usd {
                println!(
                    "{} tokens in, {} out, about ${cost:.4}",
                    r.input_tokens, r.output_tokens
                );
            }
        }
        OrganizeCmd::Plan => {
            let p = core.organize_plan(a)?;
            for f in p.folders {
                println!(
                    "{:<24} {:>5} messages from {:>4} senders, {} already there{}",
                    f.name,
                    f.messages,
                    f.senders,
                    f.in_place,
                    if f.moves { "" } else { " (stays put)" }
                );
            }
            println!(
                "protected {}, flagged {}, undecided {}",
                p.protected, p.flagged, p.undecided
            );
        }
        OrganizeCmd::Protected => {
            for p in core.organize_protected(a)? {
                println!("{:<40} {:>5} {:?}", p.address, p.count, p.reason);
            }
        }
        OrganizeCmd::Unsure => {
            for u in core.organize_unsure(a)? {
                println!(
                    "{:<40} {:>5} {}",
                    u.address,
                    u.count,
                    u.subjects.join(" | ")
                );
            }
        }
        OrganizeCmd::Correct { address, category } => {
            core.organize_correct_sender(a, address, category)?
        }
        OrganizeCmd::Labels => {
            let r = core.organize_apply_labels(a)?;
            println!(
                "{} labelled, {} already, {} skipped{}{}",
                r.labelled,
                r.already,
                r.skipped,
                if r.local { ", kept by Alazy" } else { "" },
                if r.stopped { " (stopped)" } else { "" }
            );
        }
        OrganizeCmd::Sample { label, count } => {
            for s in core.organize_sample(a, label, count)? {
                println!("{:>6} {:<36} {}", s.message_id, s.address, s.subject);
            }
        }
        OrganizeCmd::Queue => {
            let through = core.organize_plan(a.clone())?.through;
            match core.organize_queue_moves(a, through)? {
                Some(run) => println!("run {run}"),
                None => println!("nothing to move"),
            }
        }
        OrganizeCmd::Runs => {
            for r in core.organize_unfinished_runs(a)? {
                println!(
                    "run {}: {} waiting, {} done, {} skipped, {} failed",
                    r.run, r.pending, r.done, r.skipped, r.failed
                );
            }
        }
        OrganizeCmd::Move { run } => {
            let r = core.organize_run_moves(a, run)?;
            println!(
                "{} moved, {} skipped, {} failed, {} waiting{}",
                r.moved,
                r.skipped,
                r.failed,
                r.pending,
                if r.stopped { " (stopped)" } else { "" }
            );
        }
        OrganizeCmd::UndoList => {
            for b in core.organize_undo_batches(a)? {
                println!("run {} {:?}: {} changes", b.run, b.stage, b.count);
            }
        }
        OrganizeCmd::UndoOne { entry } => {
            println!("{}", outcome(core.organize_undo_one(a, entry)?))
        }
        OrganizeCmd::UndoAll { run } => {
            let r = core.organize_undo_all(a, run)?;
            println!("{} restored, {} skipped", r.restored, r.skipped.len());
            for s in r.skipped {
                println!("  {}: {}", s.message_id, s.reason);
            }
        }
        OrganizeCmd::EstimatePropose => print_estimate(core.organize_estimate_propose(a)?),
        OrganizeCmd::Propose { through } => print_proposals(core.organize_propose(a, through)?),
        OrganizeCmd::Proposals => print_proposals(core.organize_proposals(a)?),
        OrganizeCmd::Confirm { messages } => match core.organize_confirm_proposals(a, messages)? {
            Some(run) => println!("run {run}"),
            None => println!("nothing to move"),
        },
        OrganizeCmd::Dismiss { messages } => core.organize_dismiss_proposals(a, messages)?,
    }
    Ok(())
}

fn print_settings(s: lazymail_core::OrganizeSettings) {
    println!("folders: {}", s.folders.join(", "));
    println!("protected, added: {}", s.protected_add.join(", "));
    println!("protected, removed: {}", s.protected_remove.join(", "));
    println!("school domains: {}", s.school_domains.join(", "));
}

fn print_proposals(list: Vec<lazymail_core::OrganizeProposal>) {
    for p in list {
        println!(
            "{:>6} {:<24} {:<32} {}{}",
            p.message_id,
            p.category,
            p.address,
            p.subject,
            if p.known_sender { "" } else { " (new sender)" }
        );
    }
}

fn print_estimate(e: lazymail_core::OrganizeEstimate) {
    crate::ai::print_estimate(&e.estimate);
    println!("through arrival {}", e.through);
}
