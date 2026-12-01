use clap::Subcommand;
use lazymail_core::{AutomationModel, AutomationStop, Core};

use crate::{date, Failure};

#[derive(Subcommand)]
pub enum AutomationCmd {
    /// Run the rules and make proposals for new mail, as the app does after a sync
    Pass { account: String },
    /// Whether new mail gets proposals in the background; turn it on or off with an argument
    Proposals {
        #[arg(value_parser = ["on", "off"])]
        set: Option<String>,
    },
    /// Whether the computer is on battery, as the core reads it
    Power,
    /// The largest message the account's mail server takes
    SmtpSize { account: String },
    /// What the core logged in the last 14 days, without addresses, subjects or text
    Log {
        /// Print it as JSON instead
        #[arg(long)]
        json: bool,
        #[arg(long)]
        clear: bool,
    },
    /// Fill a local account with generated mail (demo build only)
    #[cfg(feature = "dev-fixture")]
    Seed {
        account: String,
        #[arg(default_value_t = 200)]
        count: u32,
    },
}

pub fn automation(core: &Core, cmd: AutomationCmd) -> Result<(), Failure> {
    match cmd {
        AutomationCmd::Pass { account } => {
            let r = core.automation_pass(account)?;
            match r.stopped {
                Some(AutomationStop::Debounced {
                    retry_after_seconds,
                }) => println!("a pass ran a moment ago; ask again in {retry_after_seconds} s"),
                Some(why) => println!("nothing ran: {why:?}"),
                None => {}
            }
            if let Some(rules) = r.rules {
                println!(
                    "rules: {} message(s) looked at, {} change(s), {} failed{}",
                    rules.processed,
                    rules.changed,
                    rules.failed.len(),
                    if rules.first_run { " (first run)" } else { "" },
                );
            }
            match r.model {
                Some(AutomationModel::Ran { pending }) => {
                    println!("proposals: {pending} waiting for you")
                }
                Some(other) => println!("proposals: {other:?}"),
                None => {}
            }
        }
        AutomationCmd::Proposals { set: None } => println!("{}", core.organize_proposals_on()?),
        AutomationCmd::Proposals { set: Some(s) } => core.set_organize_proposals(s == "on")?,
        AutomationCmd::Power => println!("{:?}", core.power_state()),
        AutomationCmd::SmtpSize { account } => match core.smtp_size_limit(account)? {
            Some(bytes) => println!("{bytes} bytes"),
            None => println!("no limit named"),
        },
        AutomationCmd::Log { json, clear } => {
            if clear {
                core.clear_diagnostic_log();
            } else if json {
                println!("{}", core.diagnostic_log_text()?);
            } else {
                for l in core.diagnostic_log() {
                    println!(
                        "{}  {}  {}  {}",
                        date(l.time),
                        l.account_id.as_deref().unwrap_or("-"),
                        l.kind,
                        l.text
                    );
                }
            }
        }
        #[cfg(feature = "dev-fixture")]
        AutomationCmd::Seed { account, count } => {
            println!(
                "{} message(s) made",
                core.seed_demo_mailbox(account, count)?
            )
        }
    }
    Ok(())
}
