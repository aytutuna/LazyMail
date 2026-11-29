use clap::{Subcommand, ValueEnum};
use lazymail_core::{
    ArchiveResult, Core, DigestResult, PowerState, RuleAction, RuleConditions, RuleInfo,
    UndoResult, UnsubscribeDone, UnsubscribeMethod,
};

use crate::Failure;

#[derive(Subcommand)]
pub enum RulesCmd {
    /// The rules, in the order they run
    List,
    /// Make a rule; every condition given has to hold, every action given is done
    Add {
        #[arg(long)]
        name: String,
        #[arg(long)]
        from: Vec<String>,
        #[arg(long)]
        to: Vec<String>,
        #[arg(long)]
        subject: Vec<String>,
        #[arg(long)]
        words: Vec<String>,
        /// Only mail of the account with this address
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        label: Option<String>,
        /// Move to this folder
        #[arg(long = "move")]
        move_to: Option<String>,
        #[arg(long)]
        flag: bool,
        #[arg(long)]
        read: bool,
        #[arg(long)]
        notify: bool,
    },
    Remove {
        rule: String,
    },
    /// Take a rule off the server in the rules only, when the server's copy cannot be rewritten.
    Release {
        rule: String,
    },
    Enable {
        rule: String,
    },
    Disable {
        rule: String,
    },
    /// Run the rules on new mail; the main computer only
    Run {
        account: String,
    },
    /// What rules have done that can be undone
    UndoList {
        account: String,
    },
    Undo {
        account: String,
        entry: i64,
    },
    /// Ask the AI for a rule that does what you describe
    Propose {
        account: String,
        description: String,
        /// Messages the rule should catch
        #[arg(long)]
        example: Vec<i64>,
    },
    /// What would be written to the mail server for these rules
    ServerPlan {
        account: String,
        rules: Vec<String>,
        /// Rules the server runs that go back to this computer
        #[arg(long)]
        release: Vec<String>,
    },
    ServerApply {
        account: String,
        rules: Vec<String>,
        #[arg(long)]
        release: Vec<String>,
    },
    /// The filters already on the server
    Filters {
        account: String,
    },
    /// How a message lets you unsubscribe, or do it with --use
    Unsubscribe {
        account: String,
        message: i64,
        /// The number of the way to use, from the list
        #[arg(long = "use")]
        method: Option<u32>,
    },
    /// Move a sender's Inbox mail to Archive, after showing the count
    Archive {
        account: String,
        sender: String,
        #[arg(long)]
        yes: bool,
    },
    /// Make the digest of a day's newsletters
    Digest {
        account: String,
        /// The day, 2026-11-29
        day: String,
        /// Start and end of the day as Unix seconds
        start: i64,
        end: i64,
        #[arg(long, value_enum, default_value = "mains")]
        power: Power,
    },
    /// Show a digest, or list the days that have one
    DigestShow {
        account: String,
        day: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Power {
    Battery,
    Mains,
    Unknown,
}

fn outcome(r: UndoResult) -> String {
    match r {
        UndoResult::Restored => "restored".into(),
        UndoResult::Skipped { reason } => format!("skipped: {reason}"),
    }
}

pub fn rules(core: &Core, cmd: RulesCmd) -> Result<(), Failure> {
    match cmd {
        RulesCmd::List => {
            for r in core.rules()? {
                println!(
                    "{}  {}{}{} -> {} action(s)",
                    r.id,
                    r.name,
                    if r.enabled { "" } else { " (off)" },
                    if r.on_server { " (on the server)" } else { "" },
                    r.actions.len()
                );
            }
        }
        RulesCmd::Add {
            name,
            from,
            to,
            subject,
            words,
            account,
            label,
            move_to,
            flag,
            read,
            notify,
        } => {
            let mut actions = Vec::new();
            actions.extend(label.map(|name| RuleAction::Label { name }));
            actions.extend(move_to.map(|folder| RuleAction::Move { folder }));
            actions.extend(flag.then_some(RuleAction::Flag));
            actions.extend(read.then_some(RuleAction::MarkRead));
            actions.extend(notify.then_some(RuleAction::Notify));
            let saved = core.rule_save(RuleInfo {
                id: String::new(),
                name,
                enabled: true,
                on_server: false,
                conditions: RuleConditions {
                    from,
                    to,
                    subject,
                    words,
                    attachment: None,
                    account_address: account,
                },
                actions,
            })?;
            println!("{}", saved.id);
        }
        RulesCmd::Remove { rule } => {
            if !core.rule_remove(rule)? {
                return Err("no such rule".into());
            }
        }
        RulesCmd::Release { rule } => println!("{}", core.rule_release_here(rule)?),
        RulesCmd::Enable { rule } => core.rule_set_enabled(rule, true)?,
        RulesCmd::Disable { rule } => core.rule_set_enabled(rule, false)?,
        RulesCmd::Run { account } => {
            let r = core.rules_run(account)?;
            println!(
                "{} messages, {} changes, {} failed{}{}{}",
                r.processed,
                r.changed,
                r.failed.len(),
                if r.first_run { ", first run" } else { "" },
                if r.more { ", more waiting" } else { "" },
                r.stopped
                    .map_or(String::new(), |s| format!(", stopped: {s:?}"))
            );
            for f in r.failed {
                println!("  rule {} on {}: {}", f.rule_id, f.message_id, f.detail);
            }
        }
        RulesCmd::UndoList { account } => {
            for r in core.rules_undo_rows(account)? {
                println!("{:>6} {}", r.entry_id, r.kind);
            }
        }
        RulesCmd::Undo { account, entry } => {
            println!("{}", outcome(core.rules_undo(account, entry)?))
        }
        RulesCmd::Propose {
            account,
            description,
            example,
        } => {
            let p = core.rule_propose(account, description, example)?;
            println!("{:#?}", p.rule);
            if !p.note.is_empty() {
                println!("note: {}", p.note);
            }
            println!("not saved; the person saves it with rule_save");
        }
        RulesCmd::ServerPlan {
            account,
            rules,
            release,
        } => {
            let p = core.rules_server_plan(account, rules, release)?;
            println!("{:?}: {} rule(s) on the server", p.kind, p.rules.len());
            if let Some(script) = p.script {
                println!("{script}");
            }
            for name in p.graph_rules {
                println!("rule {name}");
            }
            for s in p.stays {
                println!("stays on the computer: {} ({})", s.rule_id, s.reason);
            }
        }
        RulesCmd::ServerApply {
            account,
            rules,
            release,
        } => {
            for name in core.rules_server_apply(account, rules, release)? {
                println!("could not remove {name} from the server; the next apply tries again");
            }
        }
        RulesCmd::Filters { account } => {
            for f in core.rules_server_filters(account)? {
                println!(
                    "{}{}{}",
                    f.name,
                    if f.ours { " (ours)" } else { "" },
                    if f.enabled { "" } else { " (off)" }
                );
            }
        }
        RulesCmd::Unsubscribe {
            account,
            message,
            method,
        } => {
            let Some(offer) = core.unsubscribe_offer(account.clone(), message)? else {
                println!("not a list message");
                return Ok(());
            };
            match method {
                None => {
                    println!("{}", offer.sender);
                    for (i, m) in offer.methods.iter().enumerate() {
                        match m {
                            UnsubscribeMethod::OneClick { url } => {
                                println!("{i}: one click, {url}")
                            }
                            UnsubscribeMethod::Mailto { to, .. } => println!("{i}: email to {to}"),
                            UnsubscribeMethod::Link { url } => println!("{i}: open {url}"),
                        }
                    }
                }
                Some(i) => match core.unsubscribe_perform(account, message, i)? {
                    UnsubscribeDone::Posted => println!("done"),
                    UnsubscribeDone::Queued { outbox_id } => println!("queued as {outbox_id}"),
                    UnsubscribeDone::Open { url } => println!("open {url}"),
                },
            }
        }
        RulesCmd::Archive {
            account,
            sender,
            yes,
        } => {
            let offer = core.archive_offer(account.clone(), sender.clone())?;
            println!(
                "{} messages to {}, {} flagged stay",
                offer.count, offer.folder, offer.kept_flagged
            );
            if yes {
                let ArchiveResult { moved, failed } = core.archive_sender(account, sender)?;
                println!("{moved} moved, {} failed", failed.len());
            }
        }
        RulesCmd::Digest {
            account,
            day,
            start,
            end,
            power,
        } => {
            let power = match power {
                Power::Battery => PowerState::Battery,
                Power::Mains => PowerState::Mains,
                Power::Unknown => PowerState::Unknown,
            };
            match core.digest_build(account, day, start, end, power)? {
                DigestResult::Built { digest } => println!(
                    "{} newsletters, {} more not listed",
                    digest.entries.len(),
                    digest.omitted
                ),
                other => println!("{other:?}"),
            }
        }
        RulesCmd::DigestShow { account, day } => match day {
            None => {
                for d in core.digest_days(account, 30)? {
                    println!("{d}");
                }
            }
            Some(day) => match core.digest(account, day)? {
                None => println!("no digest"),
                Some(d) => {
                    for e in d.entries {
                        println!(
                            "{}: {} - {}",
                            e.sender,
                            e.subject,
                            e.summary.unwrap_or_default()
                        );
                    }
                }
            },
        },
    }
    Ok(())
}
