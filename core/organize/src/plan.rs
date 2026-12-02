use std::collections::{HashMap, HashSet};

use lazymail_store::{Scope, SenderDecision};

use crate::config::UNSURE;
use crate::error::Result;
use crate::mailbox::find_folder;
use crate::protect::Why;
use crate::Organizer;

/// One message the plan would label and, except for Unsure, move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanItem {
    pub message_id: i64,
    pub addr: String,
    pub category: String,
    pub moves: bool,
}

/// What the plan holds for one folder of the set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPlan {
    pub name: String,
    /// The folder's row when the account already has it.
    pub existing: Option<i64>,
    pub senders: u32,
    /// Messages that will be labelled, and moved unless `moves` is false.
    pub messages: u32,
    /// Messages already in the folder.
    pub in_place: u32,
    /// False for Unsure: its mail is labelled and stays where it is.
    // TODO: plan section 36: whether mail the model cannot place moves into the Unsure folder.
    pub moves: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub folders: Vec<FolderPlan>,
    /// Messages of protected senders; they never move.
    pub protected: u32,
    /// Flagged messages of other senders; they never move either.
    pub flagged: u32,
    /// Messages whose sender has no decision yet, or a mixed sender's emails not yet read.
    pub undecided: u32,
    pub items: Vec<PlanItem>,
    /// The plan covers the mail that had arrived by this arrival number (`last_arrival`). Mail
    /// after it is new mail, which gets proposals and is not moved with this plan.
    pub through: i64,
    /// The mail the plan was made over; the queue moves only what is still in it.
    pub scope: Scope,
}

/// A sender whose mail never moves, for the protected list in Organize.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedSender {
    pub addr: String,
    pub name: String,
    pub count: u32,
    pub why: Why,
}

/// A sender left in Unsure, for the one-tap list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsureSender {
    pub addr: String,
    pub name: String,
    pub count: u32,
    pub subjects: Vec<String>,
}

impl Organizer<'_> {
    /// What would happen to the scope's mail, with a count for every folder. Nothing is changed.
    pub fn plan(&self, scope: &Scope) -> Result<Plan> {
        self.plan_through(scope, None)
    }

    /// The plan for the mail that had arrived by `through`, as a plan made then showed it, or
    /// for all of it.
    pub fn plan_through(&self, scope: &Scope, through: Option<i64>) -> Result<Plan> {
        let s = self.st();
        let through = through.map_or_else(|| s.last_arrival(), Ok)?;
        let messages: Vec<_> = s
            .scope_messages(scope)?
            .into_iter()
            .filter(|m| m.arrival <= through)
            .collect();
        let senders: HashMap<String, SenderDecision> = s
            .organize_decisions()?
            .into_iter()
            .map(|d| (d.addr.clone(), d))
            .collect();
        let emails: HashMap<i64, String> = s.organize_emails()?.into_iter().collect();
        let folders = s.folders()?;
        let by_label = matches!(scope, Scope::Label(_));
        let mut protected_senders: HashMap<&str, bool> = HashMap::new();

        let mut plan = Plan {
            folders: Vec::new(),
            protected: 0,
            flagged: 0,
            undecided: 0,
            items: Vec::new(),
            through,
            scope: scope.clone(),
        };
        let mut in_place: HashMap<String, u32> = HashMap::new();
        for m in &messages {
            let protected = *protected_senders
                .entry(m.addr.as_str())
                .or_insert_with(|| self.protected.covers(&m.addr).is_some());
            if protected {
                plan.protected += 1;
                continue;
            }
            if m.flags.flagged {
                plan.flagged += 1;
                continue;
            }
            let category = emails.get(&m.id).cloned().or_else(|| {
                senders
                    .get(&m.addr)
                    .filter(|d| !d.mixed)
                    .map(|d| d.category.clone())
            });
            let Some(category) = category.and_then(|c| self.config.canonical(&c).map(String::from))
            else {
                plan.undecided += 1;
                continue;
            };
            let there = if by_label {
                s.labels(m.id)?.contains(&category)
            } else {
                find_folder(&folders, &category).is_some_and(|f| f.id == m.folder_id)
            };
            if there && category != UNSURE {
                *in_place.entry(category).or_default() += 1;
                continue;
            }
            plan.items.push(PlanItem {
                message_id: m.id,
                addr: m.addr.clone(),
                moves: category != UNSURE,
                category,
            });
        }
        for name in &self.config.folders {
            let items = plan.items.iter().filter(|i| i.category == *name);
            let senders: HashSet<&str> = items.clone().map(|i| i.addr.as_str()).collect();
            plan.folders.push(FolderPlan {
                name: name.clone(),
                existing: if by_label {
                    None
                } else {
                    find_folder(&folders, name).map(|f| f.id)
                },
                senders: senders.len() as u32,
                messages: items.count() as u32,
                in_place: in_place.get(name).copied().unwrap_or(0),
                moves: name != UNSURE,
            });
        }
        Ok(plan)
    }

    /// The senders in the scope whose mail never moves, with the reason, the largest first.
    pub fn protected_senders(&self, scope: &Scope) -> Result<Vec<ProtectedSender>> {
        Ok(self
            .st()
            .sender_groups(scope, i64::MAX)?
            .into_iter()
            .filter_map(|g| {
                let why = self.protected.covers(&g.addr)?;
                Some(ProtectedSender {
                    addr: g.addr,
                    name: g.name,
                    count: g.count,
                    why,
                })
            })
            .collect())
    }

    /// The senders whose mail the model could not place, the largest first.
    pub fn unsure(&self, scope: &Scope) -> Result<Vec<UnsureSender>> {
        let s = self.st();
        let unsure: HashSet<String> = s
            .organize_decisions()?
            .into_iter()
            .filter(|d| d.category == UNSURE && !d.mixed)
            .map(|d| d.addr)
            .collect();
        let mut out = Vec::new();
        for g in s.sender_groups(scope, i64::MAX)? {
            if !unsure.contains(&g.addr) {
                continue;
            }
            out.push(UnsureSender {
                subjects: s
                    .sender_messages(scope, &g.addr, 3, i64::MAX)?
                    .into_iter()
                    .map(|m| m.subject)
                    .collect(),
                addr: g.addr,
                name: g.name,
                count: g.count,
            });
        }
        Ok(out)
    }

    /// The person's answer for a whole sender: one tap in the Unsure list, or a fix to the
    /// sample under a label. It wins over the model from now on and is shown to the model as an
    /// example. A protected sender is still never moved.
    pub fn correct_sender(&self, addr: &str, category: &str, now: i64) -> Result<()> {
        let category = self.folder(category)?;
        let addr = addr.trim().to_lowercase();
        let s = self.st();
        s.atomic(|s| {
            s.organize_clear_decision(&addr)?;
            s.organize_set_decision(&SenderDecision {
                addr,
                category,
                mixed: false,
                source: "person".into(),
                at: now,
            })
        })?;
        Ok(())
    }

    /// The person's answer for one message, which wins over its sender's decision.
    pub fn correct_message(&self, message_id: i64, category: &str) -> Result<()> {
        let category = self.folder(category)?;
        self.st().organize_set_email(message_id, &category)?;
        Ok(())
    }
}

/// The scope of the Inbox: its folder, or on Gmail, where one row serves every label, the mail
/// that carries the \Inbox label.
pub fn inbox_scope(store: &lazymail_store::Store, gmail: bool) -> Result<Scope> {
    Ok(store.inbox_scope(gmail)?)
}
