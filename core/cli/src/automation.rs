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
    /// Make a local account the second device of a throwaway core's demo settings and print its state
    /// (demo build only)
    #[cfg(feature = "dev-fixture")]
    JoinDemo { account: String },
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
        #[cfg(feature = "dev-fixture")]
        AutomationCmd::JoinDemo { account } => join_demo(core, account)?,
    }
    Ok(())
}

// The demo settings folder lives in memory, so the first device is a core made here and dropped
// when the command ends.
#[cfg(feature = "dev-fixture")]
fn join_demo(core: &Core, account: String) -> Result<(), Failure> {
    use lazymail_core::{AccountSetup, DevKey, ProviderKind};

    let address = core
        .accounts()
        .into_iter()
        .find(|a| a.id == account)
        .ok_or("no such account")?
        .address;
    let dir = std::env::temp_dir().join(format!("lazymail-join-demo-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let first = Core::new(
        dir.join("data").to_string_lossy().into_owned(),
        "demo".to_string(),
        Box::new(DevKey::open(dir.join("dev.key"))?),
        Box::new(crate::NoTokens),
    );
    let result = first.map_err(Failure::from).and_then(|first| {
        let id = first
            .add_account(AccountSetup {
                address,
                name: "Demo".into(),
                provider: Some(ProviderKind::Local),
                password: None,
                server: None,
                pinned_certificate: None,
                use_graph: false,
            })?
            .account
            .id;
        first.seed_demo_mailbox(id, 1)?;
        core.join_demo_settings_of(account, first)?;
        println!("{:?}", core.settings_state());
        Ok(())
    });
    std::fs::remove_dir_all(&dir)?;
    result
}
