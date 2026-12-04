use std::io::Read;

use clap::Subcommand;
use lazymail_core::{Core, MailAddress, OutgoingMessage};

use crate::Failure;

#[derive(Subcommand)]
pub enum DraftsCmd {
    /// The account's drafts as the last sync saw them
    List { account: String },
    /// Save a draft; the text comes from standard input when --text is left out
    Save {
        account: String,
        /// Names the draft; the answer of the first save gives it
        #[arg(long)]
        draft: Option<String>,
        /// The Message-ID of the copy the last save made
        #[arg(long)]
        replaces: Option<String>,
        #[arg(long)]
        to: Vec<String>,
        #[arg(long)]
        bcc: Vec<String>,
        #[arg(long, default_value = "")]
        subject: String,
        #[arg(long)]
        text: Option<String>,
    },
    /// Remove a draft by its Message-ID
    Remove { account: String, message_id: String },
}

pub fn drafts(core: &Core, cmd: DraftsCmd) -> Result<(), Failure> {
    match cmd {
        DraftsCmd::List { account } => {
            for d in core.drafts(account)? {
                println!(
                    "{}  {}  {}{}",
                    d.message_id.as_deref().unwrap_or("-"),
                    d.to,
                    d.summary.subject,
                    if d.older_version {
                        "  (older version)"
                    } else {
                        ""
                    }
                );
            }
        }
        DraftsCmd::Save {
            account,
            draft,
            replaces,
            to,
            bcc,
            subject,
            text,
        } => {
            let text = match text {
                Some(t) => t,
                None => {
                    let mut t = String::new();
                    std::io::stdin().read_to_string(&mut t)?;
                    t
                }
            };
            let addresses = |v: Vec<String>| {
                v.into_iter()
                    .map(|email| MailAddress { name: None, email })
                    .collect()
            };
            let saved = core.draft_save(
                account,
                draft,
                replaces,
                OutgoingMessage {
                    from: None,
                    to: addresses(to),
                    cc: Vec::new(),
                    bcc: addresses(bcc),
                    subject,
                    text: Some(text),
                    text_flowed: false,
                    html: None,
                    attachments: Vec::new(),
                    in_reply_to: None,
                    references: Vec::new(),
                },
            )?;
            println!("{} {}", saved.draft_id, saved.message_id);
        }
        DraftsCmd::Remove {
            account,
            message_id,
        } => core.draft_remove(account, message_id)?,
    }
    Ok(())
}
