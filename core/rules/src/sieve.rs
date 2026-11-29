//! Rules as a Sieve script (RFC 5228) for servers that take one through ManageSieve.

use crate::model::{Action, Rule};

/// The one script Alazy writes. A server runs a single active script, so Alazy does not
/// replace a script it did not write.
pub const SCRIPT_NAME: &str = "alazy";

const HEADER: &str =
    "# Written by Alazy. Alazy replaces this script when it writes its rules again.\r\n";

/// Whether a script on the server starts as one of Alazy's does.
pub(crate) fn is_ours(script: &str) -> bool {
    script.starts_with("# Written by Alazy.")
}

/// Why a rule cannot run in a Sieve script, if it cannot.
pub fn unsupported(rule: &Rule) -> Option<&'static str> {
    if rule.conditions.attachment.is_some() {
        return Some("a Sieve script cannot tell whether a message has an attachment");
    }
    for a in &rule.actions {
        match a {
            Action::Notify => return Some("telling you about mail only works on this computer"),
            Action::ForwardDraft { .. } => {
                return Some("saving a forwarding draft only works on this computer")
            }
            _ => {}
        }
    }
    None
}

/// The script for rules that passed `unsupported`, in the order they run. A rule that moves
/// ends with `stop`, as it does on the computer.
pub fn script(rules: &[&Rule]) -> String {
    let mut needs: Vec<&str> = Vec::new();
    let mut body = String::new();
    for rule in rules {
        let c = &rule.conditions;
        let mut tests = Vec::new();
        if !c.from.is_empty() {
            tests.push(format!("header :contains \"from\" {}", list(&c.from)));
        }
        if !c.to.is_empty() {
            tests.push(format!("header :contains [\"to\", \"cc\"] {}", list(&c.to)));
        }
        if !c.subject.is_empty() {
            tests.push(format!("header :contains \"subject\" {}", list(&c.subject)));
        }
        if !c.words.is_empty() {
            needs.push("body");
            tests.push(format!("body :text :contains {}", list(&c.words)));
        }
        body.push_str(&format!("# {}\r\n", comment(&rule.name)));
        body.push_str(&format!("if allof ({}) {{\r\n", tests.join(", ")));
        // Flags first, so a move carries them.
        for a in &rule.actions {
            let flag = match a {
                Action::Label { name } => Some(keyword(name)),
                Action::Flag => Some("\\\\Flagged".to_string()),
                Action::MarkRead => Some("\\\\Seen".to_string()),
                _ => None,
            };
            if let Some(flag) = flag {
                needs.push("imap4flags");
                body.push_str(&format!("    addflag \"{flag}\";\r\n"));
            }
        }
        for a in &rule.actions {
            if let Action::Move { folder } = a {
                needs.push("fileinto");
                needs.push("mailbox");
                body.push_str(&format!(
                    "    fileinto :create {};\r\n    stop;\r\n",
                    string(folder)
                ));
                break;
            }
        }
        body.push_str("}\r\n");
    }
    needs.sort_unstable();
    needs.dedup();
    let mut out = String::from(HEADER);
    if !needs.is_empty() {
        let names: Vec<String> = needs.iter().map(|n| format!("\"{n}\"")).collect();
        out.push_str(&format!("require [{}];\r\n", names.join(", ")));
    }
    out.push_str(&body);
    out
}

fn list(items: &[String]) -> String {
    let all: Vec<String> = items.iter().map(|s| string(s)).collect();
    format!("[{}]", all.join(", "))
}

/// A Sieve quoted string. Control characters cannot be in a rule, so only the quote and the
/// backslash need escaping.
fn string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The IMAP keyword a label becomes, the same as the IMAP connection makes it.
fn keyword(label: &str) -> String {
    label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.$".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn comment(name: &str) -> String {
    name.replace(['\r', '\n'], " ")
}
