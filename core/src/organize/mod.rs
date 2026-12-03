//! The organizer as the apps call it: one account's mail looked at, labelled, moved and put back,
//! with the engine, the server and the stored state of the account worked out here. The work
//! itself is `lazymail-organize`.

mod facade;
mod types;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lazymail_accounts::Provider;
use lazymail_organize::{
    inbox_scope, school_domains_of, Ai, Config, GraphMailbox, ImapMailbox, Organizer, Progress,
    Scope,
};

use crate::error::{invalid, not_found, CoreError, Result};
use crate::onserver::on_server;
use crate::shared::{AccountRt, Shared};
use crate::types::CoreEvent;

pub use types::*;

/// The server the organizer works on. The fixture build lets the demo account stand for one:
/// its moves and labels stay in the store.
#[cfg(feature = "dev-fixture")]
macro_rules! on_mailbox {
    ($sh:expr, $acc:expr, |$m:ident| $body:expr) => {
        if $acc.mode() == lazymail_accounts::MailAccess::None {
            let mut $m = crate::fixture::LocalMailbox { store: &$acc.store };
            $body
        } else {
            on_server!($sh, $acc, ImapMailbox, GraphMailbox, |$m| $body)
        }
    };
}

#[cfg(not(feature = "dev-fixture"))]
macro_rules! on_mailbox {
    ($sh:expr, $acc:expr, |$m:ident| $body:expr) => {
        on_server!($sh, $acc, ImapMailbox, GraphMailbox, |$m| $body)
    };
}

const CONFIG_KEY: &str = "config";
/// The engine choice the person made for this kind of task (`ai_set_task_engine`).
const TASK: &str = "organize";

#[derive(Default)]
pub(crate) struct OrganizeState {
    /// The stop flag of the account's running job.
    stops: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl OrganizeState {
    fn start(&self, account: &str) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        self.stops
            .lock()
            .unwrap()
            .insert(account.to_string(), flag.clone());
        flag
    }

    pub(crate) fn cancel(&self, account: &str) {
        if let Some(flag) = self.stops.lock().unwrap().get(account) {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

fn labels_setting(address: &str) -> String {
    format!("organize.labels.{}", address.to_lowercase())
}

/// The account's folder set, protected-list edits and school domains, in the synced settings.
fn config_setting(address: &str) -> String {
    format!("organize.config.{}", address.to_lowercase())
}

impl Shared {
    pub(crate) fn org_error(&self, acc: &AccountRt, e: lazymail_organize::Error) -> CoreError {
        use lazymail_organize::Error as E;
        match e {
            E::Store(e) => e.into(),
            E::Ai(e) => self.ai_error(e),
            E::Mailbox(detail) => {
                if acc.signin.lock().unwrap().work_paused(&acc.id) {
                    CoreError::SignIn { detail }
                } else {
                    CoreError::Network { detail }
                }
            }
            E::UnknownFolder(name) => not_found(format!("folder {name}")),
            E::BadFolder(detail) => invalid(detail),
            E::Corrupt(detail) => CoreError::Storage { detail },
        }
    }

    fn org_result<T>(&self, acc: &AccountRt, r: lazymail_organize::Result<T>) -> Result<T> {
        r.map_err(|e| self.org_error(acc, e))
    }

    fn org_config(&self, acc: &AccountRt) -> Result<Config> {
        let s = acc.store.lock().unwrap();
        if let Some(bytes) = s.organize_get(CONFIG_KEY)? {
            return serde_json::from_slice(&bytes).map_err(|_| CoreError::Storage {
                detail: "the organizer settings are damaged".into(),
            });
        }
        let mut config = Config::merged_with(&s.folders()?);
        let own: Vec<String> = acc
            .account
            .lock()
            .unwrap()
            .identities
            .iter()
            .map(|i| i.address.clone())
            .collect();
        config.school_domains = school_domains_of(&own);
        s.organize_put(
            CONFIG_KEY,
            &serde_json::to_vec(&config).expect("plain data"),
        )?;
        Ok(config)
    }

    fn org_save_config(&self, acc: &AccountRt, config: &Config) -> Result<()> {
        let bytes = serde_json::to_vec(config).expect("plain data");
        acc.store.lock().unwrap().organize_put(CONFIG_KEY, &bytes)?;
        Ok(())
    }

    /// Joins this device's copy of the account's organizer settings with the one in the synced
    /// settings (`Config::merge`), so a sender protected on another computer is protected here
    /// before anything moves, and sends the result if the synced copy lacks something of it.
    /// Without synced settings the device's own copy stands.
    async fn organize_adopt_config(&self, acc: &AccountRt) -> Result<()> {
        let local = self.org_config(acc)?;
        let key = config_setting(&acc.address());
        let Ok(found) = self.setting(&key).await else {
            return Ok(());
        };
        let synced: Option<Config> = found.and_then(|json| serde_json::from_str(&json).ok());
        let merged = match &synced {
            Some(s) => local.merge(s),
            None => local.clone(),
        };
        if merged != local {
            self.org_save_config(acc, &merged)?;
        }
        if synced.as_ref() != Some(&merged) && merged.changed != 0 {
            self.organize_push_config(&key, &merged).await;
        }
        Ok(())
    }

    /// Writes the settings to the synced settings. A failure is reported and not fatal: the
    /// device's copy is the newer one, so the next adoption sends it again.
    async fn organize_push_config(&self, key: &str, config: &Config) {
        let json = serde_json::to_string(config).expect("plain data");
        if let Err(e) = self.set_setting(key, Some(&json)).await {
            self.events.emit(CoreEvent::TaskFailed {
                account_id: None,
                detail: e.to_string(),
            });
        }
    }

    async fn organize_save_changed(&self, acc: &AccountRt, config: &mut Config) -> Result<()> {
        config.changed = self.now().max(config.changed + 1);
        self.org_save_config(acc, config)?;
        self.organize_push_config(&config_setting(&acc.address()), config)
            .await;
        Ok(())
    }

    fn organizer<'a>(&self, acc: &'a AccountRt) -> Result<Organizer<'a>> {
        let config = self.org_config(acc)?;
        self.org_result(acc, Organizer::new(&acc.id, &acc.store, config))
    }

    fn org_scope(&self, acc: &AccountRt) -> Result<Scope> {
        let gmail = acc.account.lock().unwrap().provider == Provider::Gmail;
        let s = acc.store.lock().unwrap();
        self.org_result(acc, inbox_scope(&s, gmail))
    }

    fn org_progress<'a>(&'a self, account: &'a str) -> impl FnMut(Progress) + 'a {
        move |p| {
            self.events.emit(CoreEvent::OrganizeProgress {
                account_id: account.to_string(),
                phase: p.phase.into(),
                done: p.done as u32,
                total: p.total as u32,
            })
        }
    }

    pub(crate) async fn organize_settings(&self, account_id: &str) -> Result<OrganizeSettings> {
        let acc = self.account(account_id)?;
        self.organize_adopt_config(&acc).await?;
        Ok((&self.org_config(&acc)?).into())
    }

    pub(crate) async fn organize_edit_config(
        &self,
        account_id: &str,
        edit: impl FnOnce(&mut Config) -> lazymail_organize::Result<()>,
    ) -> Result<OrganizeSettings> {
        let acc = self.account(account_id)?;
        self.organize_adopt_config(&acc).await?;
        let mut config = self.org_config(&acc)?;
        self.org_result(&acc, edit(&mut config))?;
        self.organize_save_changed(&acc, &mut config).await?;
        Ok((&config).into())
    }

    /// Changes the settings with `edit`; for a rename or removal the stored decisions follow.
    pub(crate) async fn organize_edit(
        &self,
        account_id: &str,
        edit: impl FnOnce(&mut Organizer<'_>) -> lazymail_organize::Result<()>,
    ) -> Result<OrganizeSettings> {
        let acc = self.account(account_id)?;
        self.organize_adopt_config(&acc).await?;
        let mut org = self.organizer(&acc)?;
        self.org_result(&acc, edit(&mut org))?;
        let mut config = org.config().clone();
        self.organize_save_changed(&acc, &mut config).await?;
        Ok((&config).into())
    }

    pub(crate) async fn organize_look(
        &self,
        account_id: &str,
        through: Option<i64>,
    ) -> Result<OrganizeLookReport> {
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        self.organize_adopt_config(&acc).await?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        let tools = self.ai_tools(TASK).await?;
        let ai = Ai {
            engine: tools.engine.as_ref(),
            policy: &tools.policy,
            prices: &tools.prices,
            log: &tools.log,
        };
        let through = match through {
            Some(t) => t,
            None => self.org_result(&acc, org.last_arrival())?,
        };
        let stop = self.organize.start(account_id);
        let r = org
            .look_through(
                &ai,
                &scope,
                self.now(),
                through,
                &stop,
                &mut self.org_progress(account_id),
            )
            .await;
        Ok(self.org_result(&acc, r)?.into())
    }

    pub(crate) async fn organize_estimate(&self, account_id: &str) -> Result<OrganizeEstimate> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        let through = self.org_result(&acc, org.last_arrival())?;
        let tasks = self.org_result(&acc, org.look_tasks(&scope, through))?;
        let estimate = self.ai_estimate_tasks(TASK, tasks).await?;
        Ok(OrganizeEstimate { estimate, through })
    }

    pub(crate) async fn organize_estimate_propose(
        &self,
        account_id: &str,
    ) -> Result<OrganizeEstimate> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        let through = self.org_result(&acc, org.last_arrival())?;
        let tasks = self.org_result(&acc, org.propose_tasks(&scope, through))?;
        let estimate = self.ai_estimate_tasks(TASK, tasks).await?;
        Ok(OrganizeEstimate { estimate, through })
    }

    pub(crate) fn organize_plan(&self, account_id: &str) -> Result<OrganizePlan> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        Ok(self.org_result(&acc, org.plan(&scope))?.into())
    }

    pub(crate) fn organize_protected(&self, account_id: &str) -> Result<Vec<ProtectedSenderInfo>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        Ok(self
            .org_result(&acc, org.protected_senders(&scope))?
            .into_iter()
            .map(|p| ProtectedSenderInfo {
                address: p.addr,
                name: p.name,
                count: p.count,
                reason: p.why.into(),
            })
            .collect())
    }

    pub(crate) fn organize_unsure(&self, account_id: &str) -> Result<Vec<UnsureSenderInfo>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        Ok(self
            .org_result(&acc, org.unsure(&scope))?
            .into_iter()
            .map(|u| UnsureSenderInfo {
                address: u.addr,
                name: u.name,
                count: u.count,
                subjects: u.subjects,
            })
            .collect())
    }

    pub(crate) fn organize_correct_sender(
        &self,
        account_id: &str,
        address: &str,
        category: &str,
    ) -> Result<()> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        self.org_result(&acc, org.correct_sender(address, category, self.now()))
    }

    pub(crate) fn organize_correct_message(
        &self,
        account_id: &str,
        message_id: i64,
        category: &str,
    ) -> Result<()> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        self.org_result(&acc, org.correct_message(message_id, category))
    }

    pub(crate) fn organize_sample(
        &self,
        account_id: &str,
        label: &str,
        count: u32,
    ) -> Result<Vec<OrganizeSample>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        Ok(self
            .org_result(&acc, org.sample(label, count as usize))?
            .into_iter()
            .map(|s| OrganizeSample {
                message_id: s.message_id,
                address: s.addr,
                subject: s.subject,
            })
            .collect())
    }

    /// Labels what the plan would sort. Where the server keeps no labels, they are written to
    /// the synced settings so the other devices have them.
    pub(crate) async fn organize_apply_labels(
        &self,
        account_id: &str,
    ) -> Result<OrganizeLabelReport> {
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        self.organize_adopt_config(&acc).await?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        let plan = self.org_result(&acc, org.plan(&scope))?;
        let stop = self.organize.start(account_id);
        let now = self.now();
        let mut progress = self.org_progress(account_id);
        let done = on_mailbox!(self, acc, |mb| org
            .apply_labels(&mut mb, &plan, now, &stop, &mut progress)
            .await);
        let report = self.org_result(&acc, done)?;
        if report.local {
            if let Err(e) = self.organize_push_labels(&acc, &org).await {
                self.events.emit(CoreEvent::TaskFailed {
                    account_id: Some(acc.id.clone()),
                    detail: e.to_string(),
                });
            }
        }
        Ok(report.into())
    }

    async fn organize_push_labels(&self, acc: &AccountRt, org: &Organizer<'_>) -> Result<()> {
        let labels = self.org_result(acc, org.local_labels())?;
        let address = acc.account.lock().unwrap().address.clone();
        let json = serde_json::to_string(&labels).expect("plain data");
        self.set_setting(&labels_setting(&address), Some(&json))
            .await
    }

    /// Takes in the labels another device kept for the account, from the synced settings.
    pub(crate) async fn organize_adopt_labels(&self, account_id: &str) -> Result<u32> {
        let acc = self.account(account_id)?;
        self.organize_adopt_config(&acc).await?;
        let address = acc.account.lock().unwrap().address.clone();
        let Some(json) = self.setting(&labels_setting(&address)).await? else {
            return Ok(0);
        };
        let labels: Vec<lazymail_organize::LocalLabel> =
            serde_json::from_str(&json).map_err(|_| CoreError::Sync {
                detail: "the labels in the settings are damaged".into(),
            })?;
        let org = self.organizer(&acc)?;
        Ok(self.org_result(&acc, org.adopt_labels(&labels))? as u32)
    }

    pub(crate) fn organize_queue_moves(
        &self,
        account_id: &str,
        through: i64,
    ) -> Result<Option<i64>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        let plan = self.org_result(&acc, org.plan_through(&scope, Some(through)))?;
        self.org_result(&acc, org.queue_moves(&plan))
    }

    pub(crate) fn organize_unfinished_runs(&self, account_id: &str) -> Result<Vec<OrganizeRun>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        Ok(self
            .org_result(&acc, org.unfinished_runs())?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub(crate) async fn organize_run_moves(
        &self,
        account_id: &str,
        run: i64,
    ) -> Result<OrganizeMoveReport> {
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        self.organize_adopt_config(&acc).await?;
        let org = self.organizer(&acc)?;
        let stop = self.organize.start(account_id);
        let now = self.now();
        let mut progress = self.org_progress(account_id);
        let done = on_mailbox!(self, acc, |mb| org
            .run_moves(&mut mb, run, now, &stop, &mut progress)
            .await);
        Ok(self.org_result(&acc, done)?.into())
    }

    pub(crate) fn organize_undo_rows(&self, account_id: &str) -> Result<Vec<OrganizeUndoRow>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        Ok(self
            .org_result(&acc, org.undo_rows(self.now()))?
            .into_iter()
            .map(|r| OrganizeUndoRow {
                entry_id: r.entry_id,
                run: r.run,
                stage: r.stage.into(),
                message_id: r.message_id,
                created: r.created,
                expires: r.expires,
            })
            .collect())
    }

    pub(crate) fn organize_undo_batches(&self, account_id: &str) -> Result<Vec<OrganizeUndoBatch>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        Ok(self
            .org_result(&acc, org.undo_batches(self.now()))?
            .into_iter()
            .map(|b| OrganizeUndoBatch {
                run: b.run,
                stage: b.stage.into(),
                count: b.count,
                created: b.created,
            })
            .collect())
    }

    pub(crate) async fn organize_undo_one(
        &self,
        account_id: &str,
        entry_id: i64,
    ) -> Result<UndoResult> {
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        let org = self.organizer(&acc)?;
        let now = self.now();
        let done = on_mailbox!(self, acc, |mb| org.undo_one(&mut mb, entry_id, now).await);
        Ok(match self.org_result(&acc, done)? {
            lazymail_organize::UndoOutcome::Restored => UndoResult::Restored,
            lazymail_organize::UndoOutcome::Skipped(reason) => UndoResult::Skipped { reason },
        })
    }

    pub(crate) async fn organize_undo_all(
        &self,
        account_id: &str,
        run: Option<i64>,
    ) -> Result<OrganizeUndoReport> {
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        let org = self.organizer(&acc)?;
        let stop = self.organize.start(account_id);
        let now = self.now();
        let mut progress = self.org_progress(account_id);
        let done = on_mailbox!(self, acc, |mb| org
            .undo_all(&mut mb, run, now, &stop, &mut progress)
            .await);
        let r = self.org_result(&acc, done)?;
        Ok(OrganizeUndoReport {
            restored: r.restored,
            skipped: r
                .skipped
                .into_iter()
                .map(|(message_id, reason)| OrganizeSkipped { message_id, reason })
                .collect(),
            stopped: r.stopped,
        })
    }

    pub(crate) async fn organize_propose(
        &self,
        account_id: &str,
        through: Option<i64>,
    ) -> Result<Vec<OrganizeProposal>> {
        let acc = self.account(account_id)?;
        self.organize_adopt_config(&acc).await?;
        let org = self.organizer(&acc)?;
        let scope = self.org_scope(&acc)?;
        let tools = self.ai_tools(TASK).await?;
        let ai = Ai {
            engine: tools.engine.as_ref(),
            policy: &tools.policy,
            prices: &tools.prices,
            log: &tools.log,
        };
        let through = match through {
            Some(t) => t,
            None => self.org_result(&acc, org.last_arrival())?,
        };
        let r = org.propose_through(&ai, &scope, through).await;
        Ok(self
            .org_result(&acc, r)?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub(crate) fn organize_proposals(&self, account_id: &str) -> Result<Vec<OrganizeProposal>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        Ok(self
            .org_result(&acc, org.proposals())?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub(crate) fn organize_change_proposal(
        &self,
        account_id: &str,
        message_id: i64,
        category: &str,
    ) -> Result<()> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        self.org_result(&acc, org.change_proposal(message_id, category))
    }

    pub(crate) fn organize_dismiss_proposals(
        &self,
        account_id: &str,
        message_ids: &[i64],
    ) -> Result<()> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        self.org_result(&acc, org.dismiss_proposals(message_ids))
    }

    pub(crate) fn organize_confirm_proposals(
        &self,
        account_id: &str,
        message_ids: &[i64],
    ) -> Result<Option<i64>> {
        let acc = self.account(account_id)?;
        let org = self.organizer(&acc)?;
        self.org_result(&acc, org.confirm_proposals(message_ids))
    }
}
