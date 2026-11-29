//! Rules the mail server can run itself, so they work with every device off.
//!
//! `plan` only works out what would be written, for the person to read and confirm. Nothing
//! reaches the server until `apply_sieve` or `apply_graph` is called with that plan. The
//! plan is always the whole desired state of the account: the rules already on the server
//! plus the ones just chosen.

use lazymail_accounts::TokenSource;
use lazymail_graph::{Graph, MessageRule};
use lazymail_store::Folder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::managesieve::ManageSieve;
use crate::model::{Action, Rule, RuleSet, RunOn};
use crate::sieve::{self, SCRIPT_NAME};

/// What Alazy's rules in Outlook are called, to show them apart from the person's own. A rule
/// is Alazy's to replace only when `Written` lists it: the person may name theirs the same.
const GRAPH_PREFIX: &str = "Alazy: ";

/// What Alazy last wrote to an account's mail server, kept in the synced settings so that any
/// device replaces exactly that and nothing the person made or edited there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    /// The ids of the Outlook rules Alazy made.
    #[serde(default)]
    pub graph: Vec<String>,
    /// The Sieve script Alazy put on the server.
    #[serde(default)]
    pub sieve: Option<String>,
}

impl Written {
    /// The synced setting for the account with this address.
    pub fn setting_key(address: &str) -> String {
        format!("rules.server.{}", address.to_lowercase())
    }

    pub fn parse(json: &str) -> Result<Written> {
        Ok(serde_json::from_str(json)?)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("plain data")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerKind {
    /// ManageSieve, on Fastmail, Dovecot and similar servers.
    Sieve,
    /// Microsoft 365 and Outlook.com Inbox rules.
    Graph,
}

#[derive(Debug, Clone)]
pub struct ServerPlan {
    pub kind: ServerKind,
    pub account: String,
    /// The rules that will run on the server, in order.
    pub rules: Vec<String>,
    /// Rules that were on the server and cannot be any more; they go back to the computer.
    pub back_to_computer: Vec<String>,
    /// For Sieve, the script that will be written.
    pub script: Option<String>,
    /// For Graph, the rules that will be created.
    pub graph: Vec<MessageRule>,
    /// Chosen rules that stay on the computer, and why.
    pub stays: Vec<(String, String)>,
}

impl ServerPlan {
    /// Records the result in the rules once the plan has been applied.
    pub fn commit(&self, set: &mut RuleSet) {
        set.mark_on_server(&self.rules);
        set.mark_on_computer(&self.back_to_computer);
    }
}

/// Works out the server's side for the account with this address: its rules already on the
/// server and the `chosen` ones. A rule goes only if it is for this account alone and the
/// server can do everything it asks.
pub fn plan_server(
    kind: ServerKind,
    account: &str,
    set: &RuleSet,
    chosen: &[String],
    folders: &[Folder],
) -> ServerPlan {
    let mut plan = ServerPlan {
        kind,
        account: account.to_string(),
        rules: Vec::new(),
        back_to_computer: Vec::new(),
        script: None,
        graph: Vec::new(),
        stays: Vec::new(),
    };
    let mut included: Vec<&Rule> = Vec::new();
    for rule in set.rules() {
        let wanted =
            chosen.contains(&rule.id) || (rule.on == RunOn::Server && rule.only_for(account));
        if !wanted {
            continue;
        }
        let why = if !rule.only_for(account) {
            Some("it is not only for this account".to_string())
        } else if !rule.enabled {
            Some("it is turned off".to_string())
        } else {
            match kind {
                ServerKind::Sieve => sieve::unsupported(rule).map(str::to_string),
                ServerKind::Graph => graph_rule(rule, folders, 0).err(),
            }
        };
        match why {
            None => included.push(rule),
            Some(why) => {
                if rule.on == RunOn::Server {
                    plan.back_to_computer.push(rule.id.clone());
                }
                plan.stays.push((rule.id.clone(), why));
            }
        }
    }
    plan.rules = included.iter().map(|r| r.id.clone()).collect();
    match kind {
        ServerKind::Sieve => plan.script = Some(sieve::script(&included)),
        ServerKind::Graph => {
            plan.graph = included
                .iter()
                .enumerate()
                .filter_map(|(i, r)| graph_rule(r, folders, i as u32).ok())
                .collect();
        }
    }
    plan
}

/// Writes the plan's script and makes it the active one. Stops with `OtherScriptActive`
/// instead of replacing a script the person or the provider has made active, and with
/// `ScriptChanged` instead of replacing Alazy's own script after it was edited on the server.
// TODO: plan section 36 does not say what to do on a server whose active script is not
// Alazy's; this leaves it alone and keeps the rules on the computer.
pub async fn apply_sieve(
    plan: &ServerPlan,
    client: &mut ManageSieve,
    written: &mut Written,
) -> Result<()> {
    let scripts = client.list().await?;
    if let Some(other) = scripts.iter().find(|s| s.active && s.name != SCRIPT_NAME) {
        return Err(Error::OtherScriptActive(other.name.clone()));
    }
    let ours = scripts.iter().any(|s| s.name == SCRIPT_NAME);
    if ours {
        let current = client.get(SCRIPT_NAME).await?;
        let unchanged = match &written.sieve {
            Some(last) => lines(&current) == lines(last),
            None => sieve::is_ours(&current),
        };
        if !unchanged {
            return Err(Error::ScriptChanged(SCRIPT_NAME.to_string()));
        }
    }
    if plan.rules.is_empty() {
        if ours {
            client.set_active("").await?;
            client.delete(SCRIPT_NAME).await?;
        }
        written.sieve = None;
        return Ok(());
    }
    let script = plan
        .script
        .as_deref()
        .ok_or_else(|| Error::Invalid("the plan has no script".into()))?;
    client.check(script).await?;
    client.put(SCRIPT_NAME, script).await?;
    client.set_active(SCRIPT_NAME).await?;
    written.sieve = Some(script.to_string());
    Ok(())
}

fn lines(script: &str) -> Vec<&str> {
    script.lines().collect()
}

/// Creates the plan's rules in the Inbox and then removes the ones Alazy made before, which
/// `written` lists. When one cannot be made the ones made in this call are taken away again and
/// the old ones stay. When an old one cannot be removed the new ones are in place anyway: the
/// call succeeds, `written` keeps the old one for the next call and its name is returned.
pub async fn apply_graph<T: TokenSource>(
    plan: &ServerPlan,
    graph: &Graph<T>,
    written: &mut Written,
) -> Result<Vec<String>> {
    let before = graph.message_rules().await?;
    let first = before.iter().map(|r| r.sequence).max().unwrap_or(0) + 1;
    let mut made = Vec::new();
    for rule in &plan.graph {
        let mut rule = rule.clone();
        rule.sequence += first;
        match graph.create_message_rule(&rule).await {
            Ok(id) => made.push(id),
            Err(e) => {
                for id in &made {
                    let _ = graph.delete_message_rule(id).await;
                }
                return Err(e.into());
            }
        }
    }
    let mut left = Vec::new();
    let mut stuck = false;
    for old in &written.graph {
        let Some(rule) = before.iter().find(|r| r.id == *old) else {
            continue;
        };
        if stuck || graph.delete_message_rule(old).await.is_err() {
            stuck = true;
            left.push((old.clone(), rule.display_name.clone()));
        }
    }
    made.extend(left.iter().map(|(id, _)| id.clone()));
    written.graph = made;
    Ok(left.into_iter().map(|(_, name)| name).collect())
}

/// Why a rule cannot be an Outlook rule, or the rule. `sequence` is its place among Alazy's.
fn graph_rule(
    rule: &Rule,
    folders: &[Folder],
    sequence: u32,
) -> std::result::Result<MessageRule, String> {
    let c = &rule.conditions;
    let mut conditions = serde_json::Map::new();
    let mut put = |key: &str, list: &[String]| {
        if !list.is_empty() {
            conditions.insert(key.into(), json!(list));
        }
    };
    put("senderContains", &c.from);
    put("recipientContains", &c.to);
    put("subjectContains", &c.subject);
    put("bodyContains", &c.words);
    match c.attachment {
        Some(true) => {
            conditions.insert("hasAttachments".into(), json!(true));
        }
        Some(false) => return Err("an Outlook rule cannot ask for no attachment".into()),
        None => {}
    }
    let mut actions = serde_json::Map::new();
    let mut categories = Vec::new();
    for a in &rule.actions {
        match a {
            Action::Label { name } => categories.push(name.clone()),
            Action::MarkRead => {
                actions.insert("markAsRead".into(), json!(true));
            }
            Action::Move { folder } => {
                let id = folders
                    .iter()
                    .find(|f| f.name == *folder)
                    .and_then(|f| f.remote_id.clone())
                    .ok_or_else(|| format!("the folder {folder} is not in this account"))?;
                actions.insert("moveToFolder".into(), json!(id));
                actions.insert("stopProcessingRules".into(), json!(true));
            }
            Action::Flag => return Err("an Outlook rule cannot flag mail".into()),
            Action::Notify => {
                return Err("telling you about mail only works on this computer".into())
            }
            Action::ForwardDraft { .. } => {
                return Err("saving a forwarding draft only works on this computer".into())
            }
        }
    }
    if !categories.is_empty() {
        actions.insert("assignCategories".into(), json!(categories));
    }
    Ok(MessageRule {
        id: String::new(),
        display_name: format!("{GRAPH_PREFIX}{}", rule.name),
        sequence,
        is_enabled: true,
        is_read_only: false,
        conditions: Value::Object(conditions),
        actions: Value::Object(actions),
    })
}

/// A filter that is already on the server, shown as it is and never changed from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFilter {
    pub name: String,
    pub enabled: bool,
    /// Written by Alazy.
    pub ours: bool,
    /// The script, or the rule's conditions and actions.
    pub detail: String,
}

pub async fn sieve_filters(client: &mut ManageSieve) -> Result<Vec<ServerFilter>> {
    let mut out = Vec::new();
    for s in client.list().await? {
        let detail = client.get(&s.name).await?;
        out.push(ServerFilter {
            ours: s.name == SCRIPT_NAME,
            name: s.name,
            enabled: s.active,
            detail,
        });
    }
    Ok(out)
}

pub async fn graph_filters<T: TokenSource>(graph: &Graph<T>) -> Result<Vec<ServerFilter>> {
    Ok(graph
        .message_rules()
        .await?
        .into_iter()
        .map(|r| ServerFilter {
            ours: r.display_name.starts_with(GRAPH_PREFIX),
            detail: json!({ "conditions": r.conditions, "actions": r.actions }).to_string(),
            enabled: r.is_enabled,
            name: r.display_name,
        })
        .collect())
}
