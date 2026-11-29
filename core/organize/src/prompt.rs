use lazymail_ai::{Item, ItemKind, Origin, Task};
use lazymail_store::{Brief, SenderDecision, SenderGroup};
use serde_json::{json, Value};

use crate::config::Config;

const SNIPPET_CHARS: usize = 140;

/// Senders in one request. Small enough for a 4B model's context, large enough that a mailbox
/// of a few thousand senders is a hundred requests.
pub const SENDERS_PER_REQUEST: usize = 25;

/// Emails in one request of the second pass.
pub const EMAILS_PER_REQUEST: usize = 40;

/// Most emails of one mixed sender that are read one by one; the newest come first.
// TODO: plan section 36: what happens to the older mail of a mixed sender with more than this.
// It stays where it is.
pub const MIXED_EMAIL_CAP: usize = 200;

/// Corrections shown to the model as examples.
const TAUGHT: usize = 20;

fn folder_list(config: &Config) -> String {
    config
        .folders
        .iter()
        .map(|f| format!("- {f}: {}", config.hint(f)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether an address is only plain characters, so it can stand in the instructions without
/// carrying text of its own.
pub fn plain_addr(addr: &str) -> bool {
    addr.chars()
        .all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c))
}

fn taught(corrections: &[SenderDecision]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for d in corrections.iter().rev().take(TAUGHT) {
        if plain_addr(&d.addr) {
            lines.push(format!("- {} -> {}", d.addr, d.category));
        }
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nThe person has already sorted these senders themselves; sort similar senders the same way:\n{}",
            lines.join("\n")
        )
    }
}

pub fn sender_task(
    config: &Config,
    account: &str,
    senders: &[(SenderGroup, Vec<Brief>)],
    corrections: &[SenderDecision],
) -> Task {
    let names: Vec<&String> = config.folders.iter().collect();
    let instructions = format!(
        "You sort a person's email into folders, one sender at a time. Each item is one sender \
         with their message count and a few recent subjects, some with the start of the message. \
         Pick the one folder that fits all or nearly all of that sender's mail. Set mixed to true \
         when the sender clearly sends different kinds of mail that belong in different folders \
         (a shop that sends both receipts and sales), and then give the folder most of it fits. \
         Use Unsure when you cannot tell. Answer for every item, using its number n.\n\n\
         Folders:\n{}{}",
        folder_list(config),
        taught(corrections)
    );
    let items: Vec<Item> = senders
        .iter()
        .map(|(g, sample)| Item {
            kind: ItemKind::Mail,
            origin: Origin::Account(account.to_string()),
            decrypted: false,
            title: format!("{} <{}>, {} emails", g.name, g.addr, g.count),
            text: sender_text(sample),
        })
        .collect();
    Task {
        name: "sort".into(),
        instructions,
        size_limit: items.len() * 1_200,
        max_output_tokens: 60 * items.len() as u32 + 100,
        items,
        schema: Some(json!({
            "type": "object",
            "properties": {
                "senders": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "n": { "type": "integer", "minimum": 1 },
                            "category": { "type": "string", "enum": names },
                            "mixed": { "type": "boolean" }
                        },
                        "required": ["n", "category", "mixed"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["senders"],
            "additionalProperties": false
        })),
    }
}

fn sender_text(sample: &[Brief]) -> String {
    let mut seen: Vec<&str> = Vec::new();
    let mut lines = Vec::new();
    for m in sample {
        if seen.contains(&m.subject.as_str()) {
            continue;
        }
        seen.push(&m.subject);
        let snippet: String = m.preview.chars().take(SNIPPET_CHARS).collect();
        lines.push(if lines.len() < 4 && !snippet.trim().is_empty() {
            format!("subject: {} | {}", m.subject, snippet.trim())
        } else {
            format!("subject: {}", m.subject)
        });
        if lines.len() == 6 {
            break;
        }
    }
    lines.join("\n")
}

/// A task for single emails. `intro` says where they come from; with `show_sender` each title
/// names its sender, for mail of senders the model has not seen.
pub fn email_task(
    config: &Config,
    account: &str,
    emails: &[Brief],
    intro: &str,
    show_sender: bool,
) -> Task {
    let names: Vec<&String> = config.folders.iter().collect();
    let instructions = format!(
        "You sort a person's email into folders. {intro} Pick the folder for each email on its \
         own. Use Unsure when you cannot tell. Answer for every item, using its number n.\n\n\
         Folders:\n{}",
        folder_list(config)
    );
    let items: Vec<Item> = emails
        .iter()
        .map(|m| Item {
            kind: ItemKind::Mail,
            origin: Origin::Account(account.to_string()),
            decrypted: false,
            title: if show_sender {
                format!("{}: {}", m.addr, m.subject)
            } else {
                m.subject.clone()
            },
            text: m.preview.chars().take(SNIPPET_CHARS * 2).collect(),
        })
        .collect();
    Task {
        name: "sort_emails".into(),
        instructions,
        size_limit: items.len() * 700,
        max_output_tokens: 30 * items.len() as u32 + 100,
        items,
        schema: Some(json!({
            "type": "object",
            "properties": {
                "emails": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "n": { "type": "integer", "minimum": 1 },
                            "category": { "type": "string", "enum": names }
                        },
                        "required": ["n", "category"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["emails"],
            "additionalProperties": false
        })),
    }
}

/// The answers as (item number, category, mixed), with the numbers checked against the request.
pub fn answers(json: &Value, key: &str, count: usize) -> Vec<(usize, String, bool)> {
    let mut out: Vec<(usize, String, bool)> = Vec::new();
    for a in json
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let n = a.get("n").and_then(Value::as_u64).unwrap_or(0) as usize;
        let category = a.get("category").and_then(Value::as_str).unwrap_or("");
        let mixed = a.get("mixed").and_then(Value::as_bool).unwrap_or(false);
        if (1..=count).contains(&n) && !out.iter().any(|(m, _, _)| *m == n) {
            out.push((n, category.to_string(), mixed));
        }
    }
    out
}
