use lazymail_store::Message;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The synced setting that holds the person's rules.
pub const SETTING_KEY: &str = "rules";

const VERSION: u32 = 1;
const MAX_PATTERNS: usize = 20;
const MAX_PATTERN: usize = 200;
const MAX_ACTIONS: usize = 8;

/// Where a rule runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunOn {
    /// On the main computer, as mail arrives.
    #[default]
    Computer,
    /// On the mail server, after the person confirmed writing it there.
    Server,
}

/// What a message has to have for a rule to apply: all the conditions that are set. A list
/// matches when any of its entries is found, ignoring case.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conditions {
    /// In the sender's name or address.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
    /// In a To or Cc name or address.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subject: Vec<String>,
    /// In the text of the message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<String>,
    /// With or without an attachment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<bool>,
    /// Only mail of the account with this address, in lower case. Rules are one synced setting,
    /// so this cannot be an account's id: every device makes its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Action {
    Label {
        name: String,
    },
    /// By the folder's name as the account lists it.
    Move {
        folder: String,
    },
    Flag,
    MarkRead,
    Notify,
    /// Saves a draft that forwards the message. Nothing is ever sent.
    ForwardDraft {
        to: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub on: RunOn,
    pub conditions: Conditions,
    pub actions: Vec<Action>,
}

/// How a rule fares against a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Yes,
    No,
    /// The rule looks at words and the message has no text yet.
    NeedsBody,
}

impl Rule {
    pub fn new(name: &str, conditions: Conditions, actions: Vec<Action>) -> Rule {
        Rule {
            id: new_id(),
            name: name.to_string(),
            enabled: true,
            on: RunOn::Computer,
            conditions,
            actions,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let bad = |why: &str| Err(Error::Invalid(why.to_string()));
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 64
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !id_ok {
            return bad("the rule has no usable id");
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 100 || has_control(&self.name)
        {
            return bad("the name must be 1 to 100 characters");
        }
        let c = &self.conditions;
        if c.from.is_empty()
            && c.to.is_empty()
            && c.subject.is_empty()
            && c.words.is_empty()
            && c.attachment.is_none()
        {
            return bad("a rule needs at least one condition besides the account");
        }
        for list in [&c.from, &c.to, &c.subject, &c.words] {
            if list.len() > MAX_PATTERNS {
                return bad("too many entries in one condition");
            }
            for p in list {
                if p.trim().is_empty() || p.chars().count() > MAX_PATTERN || has_control(p) {
                    return bad("each condition entry must be 1 to 200 characters");
                }
            }
        }
        if self.actions.is_empty() || self.actions.len() > MAX_ACTIONS {
            return bad("a rule needs 1 to 8 actions");
        }
        for a in &self.actions {
            match a {
                Action::Label { name }
                    if name.trim().is_empty()
                        || name.chars().count() > 100
                        || has_control(name) =>
                {
                    return bad("a label is 1 to 100 characters")
                }
                Action::Move { folder } if folder.trim().is_empty() || has_control(folder) => {
                    return bad("a move needs a folder")
                }
                Action::ForwardDraft { to } if !plausible_address(to) => {
                    return bad("the forwarding address is not an address")
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The account condition: a rule without one applies to every account.
    pub fn applies_to(&self, address: &str) -> bool {
        self.conditions
            .account
            .as_deref()
            .is_none_or(|a| a.eq_ignore_ascii_case(address))
    }

    /// Whether the rule is for this account and no other.
    pub fn only_for(&self, address: &str) -> bool {
        self.conditions
            .account
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case(address))
    }

    /// Whether the rule applies to a stored message of `account`.
    pub fn verdict(&self, m: &Message, account: &str) -> Verdict {
        let c = &self.conditions;
        if !self.applies_to(account) {
            return Verdict::No;
        }
        if !c.from.is_empty() && !any_in(&c.from, &[&m.from_name, &m.from_addr]) {
            return Verdict::No;
        }
        if !c.to.is_empty() && !any_in(&c.to, &[&m.to, &m.cc]) {
            return Verdict::No;
        }
        if !c.subject.is_empty() && !any_in(&c.subject, &[&m.subject]) {
            return Verdict::No;
        }
        if c.attachment.is_some_and(|want| want != m.has_attachments) {
            return Verdict::No;
        }
        if !c.words.is_empty() {
            let text = match (&m.body_text, &m.body_html) {
                (Some(t), _) if !t.trim().is_empty() => t.clone(),
                (_, Some(h)) => plain_text(h),
                (Some(t), None) => t.clone(),
                (None, None) => return Verdict::NeedsBody,
            };
            if !any_in(&c.words, &[&text]) {
                return Verdict::No;
            }
        }
        Verdict::Yes
    }

    /// Whether the rule moves mail; a rule that does ends the rules for that message.
    pub fn moves(&self) -> bool {
        self.actions
            .iter()
            .any(|a| matches!(a, Action::Move { .. }))
    }
}

fn any_in(patterns: &[String], fields: &[&str]) -> bool {
    let fields: Vec<String> = fields.iter().map(|f| f.to_lowercase()).collect();
    patterns.iter().any(|p| {
        let p = p.to_lowercase();
        fields.iter().any(|f| f.contains(&p))
    })
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

pub(crate) fn plausible_address(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && s.len() <= 254
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>,;\"()[]\\".contains(c))
        && !domain.contains('@')
}

pub(crate) fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

pub(crate) fn new_id() -> String {
    let mut b = [0u8; 8];
    getrandom::fill(&mut b).expect("the system has a random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Every rule the person has, in the order they run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleSet {
    rules: Vec<Rule>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    rules: Vec<Rule>,
}

impl RuleSet {
    pub fn parse(json: &str) -> Result<RuleSet> {
        let stored: Stored = serde_json::from_str(json)?;
        if stored.version != VERSION {
            return Err(Error::Invalid(format!(
                "rules of version {} need a newer Alazy",
                stored.version
            )));
        }
        for r in &stored.rules {
            r.validate()?;
        }
        Ok(RuleSet {
            rules: stored.rules,
        })
    }

    /// The text kept in the synced setting [`SETTING_KEY`].
    pub fn to_json(&self) -> String {
        serde_json::to_string(&Stored {
            version: VERSION,
            rules: self.rules.clone(),
        })
        .expect("rules serialize")
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// The rules the server runs for this account and no other.
    pub fn server_rules_for(&self, address: &str) -> Vec<&Rule> {
        self.rules
            .iter()
            .filter(|r| r.on == RunOn::Server && r.only_for(address))
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }

    /// Saves a rule at the end, or replaces the one with the same id.
    pub fn save(&mut self, rule: Rule) -> Result<()> {
        rule.validate()?;
        match self.rules.iter_mut().find(|r| r.id == rule.id) {
            Some(old) => *old = rule,
            None => self.rules.push(rule),
        }
        Ok(())
    }

    /// Names an account by its address in place of the id an older version stored; true when
    /// a rule changed.
    pub fn rename_account(&mut self, id: &str, address: &str) -> bool {
        let mut changed = false;
        for r in &mut self.rules {
            if r.conditions.account.as_deref() == Some(id) {
                r.conditions.account = Some(address.to_lowercase());
                changed = true;
            }
        }
        changed
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|r| r.id != id);
        self.rules.len() != before
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        if let Some(r) = self.rules.iter_mut().find(|r| r.id == id) {
            r.enabled = enabled;
        }
    }

    /// Notes that the server now runs these rules, once it has taken them.
    pub fn mark_on_server(&mut self, ids: &[String]) {
        for r in self.rules.iter_mut().filter(|r| ids.contains(&r.id)) {
            r.on = RunOn::Server;
        }
    }

    /// Puts rules back on the computer, for ones the server no longer has.
    pub fn mark_on_computer(&mut self, ids: &[String]) {
        for r in self.rules.iter_mut().filter(|r| ids.contains(&r.id)) {
            r.on = RunOn::Computer;
        }
    }
}
