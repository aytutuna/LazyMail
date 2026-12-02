use std::collections::HashMap;

use lazymail_ai::{execute, prepare, Task, Usage};
use lazymail_store::{Brief, Scope};
use serde::{Deserialize, Serialize};

use crate::config::UNSURE;
use crate::error::{Error, Result};
use crate::prompt::{answers, email_task, EMAILS_PER_REQUEST};
use crate::{Ai, Organizer};

const PROPOSALS: &str = "proposals";
const WATERMARK: &str = "watermark";

/// Where one new email would go, for the "Sort new mail" list. Nothing moves until the person
/// confirms it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub message_id: i64,
    pub addr: String,
    pub subject: String,
    pub category: String,
    /// True when the sender was already sorted and the model was not asked.
    pub known_sender: bool,
}

/// New mail split by whether the model is needed.
struct Fresh {
    /// The message, its folder and whether the sender was already sorted.
    made: Vec<(Brief, String, bool)>,
    ask: Vec<Brief>,
}

impl Organizer<'_> {
    /// Looks at the mail that arrived since the last look and adds a proposal for each message
    /// that is not protected or flagged. Senders already sorted need no model; the others'
    /// mail is read email by email. Mail the model calls Unsure is left out of the list. The
    /// list is kept until the person confirms or dismisses it, and the call returns all of it.
    pub async fn propose_new_mail(&self, ai: &Ai<'_>, scope: &Scope) -> Result<Vec<Proposal>> {
        let through = self.last_arrival()?;
        self.propose_through(ai, scope, through).await
    }

    /// Like `propose_new_mail`, but only for mail that had arrived by `through`; later mail
    /// stays for the next run.
    pub async fn propose_through(
        &self,
        ai: &Ai<'_>,
        scope: &Scope,
        through: i64,
    ) -> Result<Vec<Proposal>> {
        let Some(Fresh { mut made, ask }) = self.split_fresh(scope, through)? else {
            // Nothing has been sorted yet, so there is nothing new to propose.
            return self.proposals();
        };
        let mut usage = Usage::default();
        for chunk in ask.chunks(EMAILS_PER_REQUEST) {
            let task = self.ask_task(chunk);
            let prepared = prepare(ai.engine, &task, ai.policy, ai.prices)?;
            if prepared.items_sent() != chunk.len() {
                return Err(Error::Ai(lazymail_ai::Error::NothingAllowed));
            }
            let result = execute(ai.engine, &prepared, ai.prices, ai.log, None).await?;
            usage.add(result.usage);
            let json = result.json.unwrap_or(serde_json::Value::Null);
            for (n, category, _) in answers(&json, "emails", chunk.len()) {
                if let Some(category) = self.config.canonical(&category) {
                    made.push((chunk[n - 1].clone(), category.to_string(), false));
                }
            }
        }
        let mut list = self.proposals()?;
        for (m, category, known) in made {
            if category == UNSURE || list.iter().any(|p| p.message_id == m.id) {
                continue;
            }
            list.push(Proposal {
                message_id: m.id,
                addr: m.addr,
                subject: m.subject,
                category,
                known_sender: known,
            });
        }
        // A bound below the stored mark must not move it back, or dismissed mail returns.
        let mark = through.max(self.watermark()?.unwrap_or(through));
        let s = self.st();
        s.atomic(|s| {
            s.organize_put(PROPOSALS, &serde_json::to_vec(&list).expect("plain data"))?;
            s.organize_put(WATERMARK, mark.to_string().as_bytes())
        })?;
        Ok(list)
    }

    /// The requests `propose_new_mail` would make, for the cost to be shown before it starts.
    pub fn propose_tasks(&self, scope: &Scope, through: i64) -> Result<Vec<Task>> {
        let Some(Fresh { ask, .. }) = self.split_fresh(scope, through)? else {
            return Ok(Vec::new());
        };
        Ok(ask
            .chunks(EMAILS_PER_REQUEST)
            .map(|c| self.ask_task(c))
            .collect())
    }

    fn ask_task(&self, chunk: &[Brief]) -> Task {
        email_task(
            &self.config,
            &self.account,
            chunk,
            "Every item is one new email, with its sender in the title.",
            true,
        )
    }

    /// New mail since the watermark that is neither protected nor flagged: the messages of
    /// senders already sorted with their folder, and the ones the model has to be asked about.
    /// None until the first look has set the watermark.
    fn split_fresh(&self, scope: &Scope, through: i64) -> Result<Option<Fresh>> {
        let Some(watermark) = self.watermark()? else {
            return Ok(None);
        };
        let fresh = self.st().scope_messages_after(scope, watermark, through)?;
        let decisions: HashMap<String, (String, bool)> = self
            .st()
            .organize_decisions()?
            .into_iter()
            .map(|d| (d.addr, (d.category, d.mixed)))
            .collect();
        let mut made = Vec::new();
        let mut ask = Vec::new();
        for m in fresh {
            if m.flags.flagged || self.protected.covers(&m.addr).is_some() {
                continue;
            }
            match decisions.get(&m.addr) {
                Some((category, false)) if self.config.has(category) => {
                    made.push((m, category.clone(), true))
                }
                _ => ask.push(m),
            }
        }
        Ok(Some(Fresh { made, ask }))
    }

    /// The pending list, without messages that are gone, flagged or from a sender protected
    /// since.
    pub fn proposals(&self) -> Result<Vec<Proposal>> {
        let s = self.st();
        let Some(raw) = s.organize_get(PROPOSALS)? else {
            return Ok(Vec::new());
        };
        let list: Vec<Proposal> =
            serde_json::from_slice(&raw).map_err(|e| Error::Corrupt(e.to_string()))?;
        let mut out = Vec::new();
        for p in list {
            let live = s
                .message(p.message_id)?
                .is_some_and(|m| !m.flags.flagged && self.protected.covers(&m.from_addr).is_none());
            if live {
                out.push(p);
            }
        }
        Ok(out)
    }

    fn watermark(&self) -> Result<Option<i64>> {
        Ok(self
            .st()
            .organize_get(WATERMARK)?
            .and_then(|v| String::from_utf8(v).ok()?.parse().ok()))
    }

    /// The person picks another folder for a proposal.
    pub fn change_proposal(&self, message_id: i64, category: &str) -> Result<()> {
        let category = self.folder(category)?;
        let mut list = self.proposals()?;
        if let Some(p) = list.iter_mut().find(|p| p.message_id == message_id) {
            p.category = category;
        }
        self.save(&list)
    }

    /// Drops proposals the person does not want.
    pub fn dismiss_proposals(&self, message_ids: &[i64]) -> Result<()> {
        let mut list = self.proposals()?;
        list.retain(|p| !message_ids.contains(&p.message_id));
        self.save(&list)
    }

    /// Queues the chosen proposals as a run, to be done with `run_moves`; the rest stay in the
    /// list. Returns None when none of the messages is on it.
    pub fn confirm_proposals(&self, message_ids: &[i64]) -> Result<Option<i64>> {
        let list = self.proposals()?;
        let (chosen, rest): (Vec<Proposal>, Vec<Proposal>) = list
            .into_iter()
            .partition(|p| message_ids.contains(&p.message_id));
        if chosen.is_empty() {
            return Ok(None);
        }
        let items: Vec<(i64, String)> = chosen
            .into_iter()
            .map(|p| (p.message_id, p.category))
            .collect();
        let run = self.queue(&items)?;
        self.save(&rest)?;
        Ok(Some(run))
    }

    fn save(&self, list: &[Proposal]) -> Result<()> {
        self.st()
            .organize_put(PROPOSALS, &serde_json::to_vec(list).expect("plain data"))?;
        Ok(())
    }
}
