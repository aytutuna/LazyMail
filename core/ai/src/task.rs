use std::collections::HashSet;

use serde_json::Value;

use crate::engine::EngineClass;

/// Where an item comes from. Local calendars, subscriptions and local to-dos have no account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Account(String),
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Mail,
    Event,
    Todo,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Mail => "mail",
            ItemKind::Event => "event",
            ItemKind::Todo => "todo",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub kind: ItemKind,
    pub origin: Origin,
    /// Decrypted OpenPGP or S/MIME mail never leaves the device.
    pub decrypted: bool,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Task {
    /// Short name for the log, such as "sort" or "summarize".
    pub name: String,
    pub instructions: String,
    pub items: Vec<Item>,
    /// When set, the answer is JSON that must validate against it.
    pub schema: Option<Value>,
    /// Most bytes of item text sent, after trimming.
    pub size_limit: usize,
    pub max_output_tokens: u32,
}

/// What a hosted or cloud engine may receive, set per account on first run.
#[derive(Debug, Clone, Default)]
pub struct Policy {
    pub cloud_accounts: HashSet<String>,
    pub cloud_local_items: bool,
}

impl Policy {
    /// Local engines read everything the person has; the rest only what is allowed.
    pub fn allows(&self, class: EngineClass, item: &Item) -> bool {
        if class == EngineClass::Local {
            return true;
        }
        if item.decrypted {
            return false;
        }
        match &item.origin {
            Origin::Account(id) => self.cloud_accounts.contains(id),
            Origin::Local => self.cloud_local_items,
        }
    }
}
