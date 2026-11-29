//! A rule proposed by the AI. It is a proposal until the person saves it, and only saved rules
//! run.

use lazymail_ai::{
    execute, prepare, AiLog, Engine, Item, ItemKind, Origin, Policy, PriceTable, Task,
};
use lazymail_store::Message;
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::model::{plain_text, Action, Conditions, Rule, RuleSet};

const MAX_EXAMPLES: usize = 3;

pub struct ProposalRequest<'a> {
    /// What the person wrote: "put the bank's statements in Receipts and mark them read".
    pub description: &'a str,
    pub account: &'a str,
    /// The account's address, lower case, for the rule's account condition.
    pub address: &'a str,
    /// Mail the rule should catch, for the AI to look at. Left out when the account does not
    /// allow the chosen engine to see its mail.
    pub examples: &'a [Message],
    /// The account's folder names; a move can only go to one of them.
    pub folders: &'a [String],
}

/// A rule the person has not saved yet.
#[derive(Debug, Clone)]
pub struct Proposal {
    rule: Rule,
    /// A short remark from the AI, such as what it could not do.
    pub note: String,
}

impl Proposal {
    /// For showing; it does not run.
    pub fn rule(&self) -> &Rule {
        &self.rule
    }

    /// Saves the proposal, as it is or edited by the caller first, into the rule set. Only
    /// from here on does it run.
    pub fn save(self, set: &mut RuleSet) -> Result<Rule> {
        set.save(self.rule.clone())?;
        Ok(self.rule)
    }
}

fn schema() -> Value {
    let words = json!({
        "type": "array", "maxItems": 10,
        "items": { "type": "string", "minLength": 1, "maxLength": 200 }
    });
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "actions"],
        "properties": {
            "name": { "type": "string", "minLength": 1, "maxLength": 100 },
            "from": words,
            "to": words,
            "subject": words,
            "words": words,
            "attachment": { "type": ["boolean", "null"] },
            "actions": {
                "type": "array", "minItems": 1, "maxItems": 6,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["do"],
                    "properties": {
                        "do": { "enum": ["label", "move", "flag", "mark_read", "notify"] },
                        "value": { "type": "string", "maxLength": 100 }
                    }
                }
            },
            "note": { "type": "string", "maxLength": 300 }
        }
    })
}

/// Asks the engine for one rule. The account boundaries apply: example mail and the folder
/// names go only to an engine the account allows, and a rule never forwards: the AI cannot
/// propose that action.
pub async fn propose_rule(
    engine: &dyn Engine,
    policy: &Policy,
    prices: &PriceTable,
    log: &dyn AiLog,
    req: &ProposalRequest<'_>,
) -> Result<Proposal> {
    let info = engine.info();
    let account = || Origin::Account(req.account.to_string());
    let item = |title: String, text: String| Item {
        kind: ItemKind::Mail,
        origin: account(),
        decrypted: false,
        title,
        text,
    };
    // The folder names belong to the account like its mail does.
    let may_see_account = policy.allows(info.class, &item(String::new(), String::new()));
    let mut instructions = format!(
        "Write one email filter rule for what the person describes. A condition is a list of \
         words, and a message matches it when any of them is found, ignoring case: from (the \
         sender's name or address), to (the recipients), subject, words (the text of the \
         message). Give attachment only when the description says whether the mail has one. \
         Set only the conditions the description asks for, as narrowly as it says. Actions: \
         label (value is the label), move (value is a folder), flag, mark_read, notify. Do not \
         invent anything the description does not ask for. Put in note what you could not do.\n\n\
         The person wrote: {}",
        req.description.trim()
    );
    if may_see_account && !req.folders.is_empty() {
        instructions.push_str(&format!(
            "\n\nThe folders are: {}. A move must use one of them.",
            req.folders.join(", ")
        ));
    }
    let items: Vec<Item> = if may_see_account {
        req.examples
            .iter()
            .take(MAX_EXAMPLES)
            .map(|m| {
                let body = m
                    .body_text
                    .clone()
                    .or_else(|| m.body_html.as_deref().map(plain_text))
                    .unwrap_or_else(|| m.preview.clone());
                item(
                    m.subject.clone(),
                    format!(
                        "From: {} <{}>\nTo: {}\n\n{body}",
                        m.from_name, m.from_addr, m.to
                    ),
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let task = Task {
        name: "propose_rule".into(),
        instructions,
        items,
        schema: Some(schema()),
        size_limit: 12_000,
        max_output_tokens: 800,
    };
    let prepared = prepare(engine, &task, policy, prices)?;
    let result = execute(engine, &prepared, prices, log, None).await?;
    let answer = result
        .json
        .ok_or_else(|| Error::Invalid("the engine gave no rule".into()))?;
    proposal(&answer, req)
}

fn proposal(answer: &Value, req: &ProposalRequest<'_>) -> Result<Proposal> {
    let list = |key: &str| -> Vec<String> {
        answer[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut actions = Vec::new();
    for a in answer["actions"].as_array().into_iter().flatten() {
        let value = a["value"].as_str().map(|v| v.trim().to_string());
        let need = |what: &str| {
            value
                .clone()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| Error::Invalid(format!("the proposal has {what} without a value")))
        };
        actions.push(match a["do"].as_str() {
            Some("label") => Action::Label {
                name: need("a label")?,
            },
            Some("move") => {
                let folder = need("a move")?;
                if !req.folders.iter().any(|f| f == &folder) {
                    return Err(Error::Invalid(format!(
                        "the proposal moves mail to {folder}, which this account does not have"
                    )));
                }
                Action::Move { folder }
            }
            Some("flag") => Action::Flag,
            Some("mark_read") => Action::MarkRead,
            Some("notify") => Action::Notify,
            _ => {
                return Err(Error::Invalid(
                    "the proposal has an action nobody asked for".into(),
                ))
            }
        });
    }
    let name = answer["name"].as_str().unwrap_or_default().trim();
    let rule = Rule::new(
        name,
        Conditions {
            from: list("from"),
            to: list("to"),
            subject: list("subject"),
            words: list("words"),
            attachment: answer["attachment"].as_bool(),
            account: Some(req.address.to_lowercase()),
        },
        actions,
    );
    rule.validate()?;
    Ok(Proposal {
        rule,
        note: answer["note"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_string(),
    })
}
