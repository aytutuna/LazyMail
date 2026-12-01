use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use lazymail_ai::{execute, prepare, Task, Usage};
use lazymail_store::{Brief, Scope, SenderDecision, SenderGroup};

use crate::error::{Error, Result};
use crate::prompt::{
    answers, email_task, sender_task, EMAILS_PER_REQUEST, MIXED_EMAIL_CAP, SENDERS_PER_REQUEST,
};
use crate::{Ai, Organizer, Phase, Progress};

const MIXED_NOTE: &str =
    "Every item is one email, with its sender in the title. These senders send mail \
    that belongs in different folders, so judge each email on its own.";

/// What a look at the mail found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LookReport {
    /// Senders the model was asked about in this run.
    pub asked: usize,
    pub decided: usize,
    /// Senders the model marked mixed.
    pub mixed: usize,
    /// Single emails sorted for mixed senders.
    pub emails: usize,
    /// Senders left out because their mail never moves.
    pub protected: usize,
    /// Senders the model did not answer for; a second run asks again.
    pub unanswered: usize,
    pub requests: u32,
    pub usage: Usage,
    pub cost_usd: Option<f64>,
    pub stopped: bool,
}

struct Counter {
    usage: Usage,
    cost: Option<f64>,
    requests: u32,
}

/// The senders a look has still to ask about.
struct Pending {
    todo: Vec<SenderGroup>,
    /// Senders left out because their mail never moves.
    protected: usize,
    corrections: Vec<SenderDecision>,
}

impl Organizer<'_> {
    fn pending_senders(&self, scope: &Scope, through: i64) -> Result<Pending> {
        let (groups, decisions) = {
            let s = self.st();
            (s.sender_groups(scope, through)?, s.organize_decisions()?)
        };
        let corrections: Vec<_> = decisions
            .iter()
            .filter(|d| d.source == "person" && self.config.has(&d.category))
            .cloned()
            .collect();
        let known: HashSet<&str> = decisions.iter().map(|d| d.addr.as_str()).collect();
        let mut todo = Vec::new();
        let mut protected = 0;
        for g in groups {
            if known.contains(g.addr.as_str()) || g.flagged >= g.count {
                continue;
            }
            if self.protected.covers(&g.addr).is_some() {
                protected += 1;
                continue;
            }
            todo.push(g);
        }
        Ok(Pending {
            todo,
            protected,
            corrections,
        })
    }

    /// The requests a look could make, for the cost to be shown before it starts: the sender
    /// requests, then the single emails of senders already marked mixed and, as the worst case,
    /// of every sender still to be asked about, since any of them may come back mixed.
    pub fn look_tasks(&self, scope: &Scope, through: i64) -> Result<Vec<Task>> {
        let Pending {
            todo, corrections, ..
        } = self.pending_senders(scope, through)?;
        let mut tasks = Vec::new();
        let mut addrs: Vec<String> = self
            .st()
            .organize_decisions()?
            .into_iter()
            .filter(|d| d.mixed)
            .map(|d| d.addr)
            .collect();
        addrs.extend(todo.iter().map(|g| g.addr.clone()));
        for chunk in todo.chunks(SENDERS_PER_REQUEST) {
            let with_samples = {
                let s = self.st();
                chunk
                    .iter()
                    .map(|g| Ok((g.clone(), s.sender_messages(scope, &g.addr, 12, through)?)))
                    .collect::<Result<Vec<_>>>()?
            };
            tasks.push(sender_task(
                &self.config,
                &self.account,
                &with_samples,
                &corrections,
            ));
        }
        for chunk in self
            .mixed_emails(scope, &addrs, through)?
            .chunks(EMAILS_PER_REQUEST)
        {
            tasks.push(email_task(
                &self.config,
                &self.account,
                chunk,
                MIXED_NOTE,
                true,
            ));
        }
        Ok(tasks)
    }

    /// Asks the model once per sender about every sender in the scope that has no decision yet,
    /// and reads the single emails of senders it marks mixed. Decisions are saved after every
    /// request, so a stopped or failed run is continued by running it again.
    ///
    /// Protected senders are never sent to the model. Only mail that had arrived by `through`
    /// is looked at, so mail that syncs in later waits for the next run; `look` takes what is
    /// there now.
    pub async fn look(
        &self,
        ai: &Ai<'_>,
        scope: &Scope,
        now: i64,
        stop: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<LookReport> {
        let through = self.last_arrival()?;
        self.look_through(ai, scope, now, through, stop, progress)
            .await
    }

    pub async fn look_through(
        &self,
        ai: &Ai<'_>,
        scope: &Scope,
        now: i64,
        through: i64,
        stop: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<LookReport> {
        let mut report = LookReport::default();
        let mut count = Counter {
            usage: Usage::default(),
            cost: Some(0.0),
            requests: 0,
        };
        let Pending {
            todo,
            protected,
            corrections,
        } = self.pending_senders(scope, through)?;
        report.protected = protected;
        let total = todo.len();
        for (i, chunk) in todo.chunks(SENDERS_PER_REQUEST).enumerate() {
            if stop.load(Ordering::Relaxed) {
                report.stopped = true;
                break;
            }
            let with_samples = {
                let s = self.st();
                chunk
                    .iter()
                    .map(|g| Ok((g.clone(), s.sender_messages(scope, &g.addr, 12, through)?)))
                    .collect::<Result<Vec<_>>>()?
            };
            let task = sender_task(&self.config, &self.account, &with_samples, &corrections);
            let json = self.ask(ai, &task, chunk.len(), &mut count).await?;
            report.asked += chunk.len();
            let given: Vec<_> = answers(&json, "senders", chunk.len())
                .into_iter()
                .filter(|(_, category, _)| self.config.canonical(category).is_some())
                .collect();
            let s = self.st();
            s.atomic(|s| {
                for (n, category, mixed) in &given {
                    let category = self.config.canonical(category).expect("checked above");
                    s.organize_set_decision(&SenderDecision {
                        addr: chunk[n - 1].addr.clone(),
                        category: category.to_string(),
                        mixed: *mixed,
                        source: "model".into(),
                        at: now,
                    })?;
                }
                Ok(())
            })?;
            drop(s);
            report.decided += given.len();
            report.unanswered += chunk.len() - given.len();
            report.mixed += given.iter().filter(|(_, _, m)| *m).count();
            progress(Progress {
                phase: Phase::Senders,
                done: (i * SENDERS_PER_REQUEST + chunk.len()).min(total),
                total,
            });
        }
        if !report.stopped {
            self.look_mixed(ai, scope, through, stop, &mut count, &mut report, progress)
                .await?;
        }
        if !report.stopped && self.st().organize_get("watermark")?.is_none() {
            self.st()
                .organize_put("watermark", through.to_string().as_bytes())?;
        }
        report.requests = count.requests;
        report.usage = count.usage;
        report.cost_usd = count.cost;
        Ok(report)
    }

    /// The emails of these senders that still need their own answer, newest first per sender.
    fn mixed_emails(&self, scope: &Scope, addrs: &[String], through: i64) -> Result<Vec<Brief>> {
        let s = self.st();
        let done: HashSet<i64> = s.organize_emails()?.into_iter().map(|(id, _)| id).collect();
        let mut emails = Vec::new();
        for addr in addrs {
            emails.extend(
                s.sender_messages(scope, addr, MIXED_EMAIL_CAP, through)?
                    .into_iter()
                    .filter(|m| !m.flags.flagged && !done.contains(&m.id)),
            );
        }
        Ok(emails)
    }

    /// Single emails of the senders marked mixed, newest first, those not yet answered.
    #[allow(clippy::too_many_arguments)]
    async fn look_mixed(
        &self,
        ai: &Ai<'_>,
        scope: &Scope,
        through: i64,
        stop: &AtomicBool,
        count: &mut Counter,
        report: &mut LookReport,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        let addrs: Vec<String> = self
            .st()
            .organize_decisions()?
            .into_iter()
            .filter(|d| d.mixed)
            .map(|d| d.addr)
            .collect();
        let emails = self.mixed_emails(scope, &addrs, through)?;
        let total = emails.len();
        let mut sorted = 0;
        for chunk in emails.chunks(EMAILS_PER_REQUEST) {
            if stop.load(Ordering::Relaxed) {
                report.stopped = true;
                return Ok(());
            }
            let task = email_task(&self.config, &self.account, chunk, MIXED_NOTE, true);
            let json = self.ask(ai, &task, chunk.len(), count).await?;
            let given: Vec<_> = answers(&json, "emails", chunk.len())
                .into_iter()
                .filter(|(_, category, _)| self.config.canonical(category).is_some())
                .collect();
            let s = self.st();
            s.atomic(|s| {
                for (n, category, _) in &given {
                    let category = self.config.canonical(category).expect("checked above");
                    s.organize_set_email(chunk[n - 1].id, category)?;
                }
                Ok(())
            })?;
            drop(s);
            report.emails += given.len();
            sorted += chunk.len();
            progress(Progress {
                phase: Phase::Emails,
                done: sorted,
                total,
            });
        }
        Ok(())
    }

    /// Sends one task and returns its validated answer.
    async fn ask(
        &self,
        ai: &Ai<'_>,
        task: &Task,
        items: usize,
        count: &mut Counter,
    ) -> Result<serde_json::Value> {
        let prepared = prepare(ai.engine, task, ai.policy, ai.prices)?;
        // The numbers in the answer are positions among the items sent.
        if prepared.items_sent() != items {
            return Err(Error::Ai(lazymail_ai::Error::NothingAllowed));
        }
        let result = execute(ai.engine, &prepared, ai.prices, ai.log, None).await?;
        count.requests += 1;
        count.usage.add(result.usage);
        count.cost = count.cost.zip(result.cost_usd).map(|(a, b)| a + b);
        Ok(result.json.unwrap_or(serde_json::Value::Null))
    }
}
