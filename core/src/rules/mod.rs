//! The person's rules, the rules written to the mail server, unsubscribing, bulk archive and
//! the daily digest, as the apps call them. The work is `lazymail-rules`; this side finds the
//! account's server, engine and lease for it.

mod facade;
mod types;

use std::sync::Arc;

use lazymail_accounts::{tls_config, MailAccess, Provider};
use lazymail_imap::Server;
use lazymail_rules::{
    plan_server, run_new_mail, Context, Effect, GraphOps, ImapOps, Journal, Lease, ManageSieve,
    Rule, RuleSet, RunOn, ServerKind, Transport, Written, MANAGESIEVE_PORT, SETTING_KEY,
    UNDO_GMAIL_MOVE, UNDO_GRAPH_MOVE, UNDO_IMAP_MOVE,
};
use lazymail_smtp::Address;

use crate::error::{invalid, CoreError, Result};
use crate::onserver::on_server;
use crate::shared::{AccountRt, Shared};
use crate::types::CoreEvent;

pub use types::*;

const RULE_UNDO_KINDS: [&str; 6] = [
    "rule-flags",
    "rule-label",
    "rule-draft",
    lazymail_rules::UNDO_GRAPH_MOVE,
    lazymail_rules::UNDO_GMAIL_MOVE,
    lazymail_rules::UNDO_IMAP_MOVE,
];
/// The engine choices the person made for these kinds of task (`ai_set_task_engine`).
const PROPOSE_TASK: &str = "rules";
const DIGEST_TASK: &str = "digest";

/// The ids of `ids` that are rules only for this address. A rule for every account, or for
/// another one, is not this account's server's to take or give back.
fn only_for(set: &RuleSet, address: &str, ids: &[String]) -> Vec<String> {
    ids.iter()
        .filter(|id| set.get(id).is_some_and(|r| r.only_for(address)))
        .cloned()
        .collect()
}

#[derive(Default)]
pub(crate) struct RulesState {
    /// Tests run ManageSieve on a port of their own.
    #[cfg(feature = "dev-key")]
    pub(crate) sieve_port: std::sync::Mutex<Option<u16>>,
}

/// The lease for scheduled work, which only the main computer may use. A failure to reach the
/// settings folder is kept so the caller can report it as it is.
struct MainComputer<'a> {
    shared: &'a Shared,
    failed: Option<CoreError>,
    /// The answer to the first question, when the caller has just asked for the lease itself.
    known: Option<bool>,
}

impl MainComputer<'_> {
    fn keep<T>(&mut self, r: Result<T>) -> lazymail_rules::Result<T> {
        r.map_err(|e| {
            let text = e.to_string();
            self.failed = Some(e);
            lazymail_rules::Error::Io(std::io::Error::other(text))
        })
    }
}

impl Lease for MainComputer<'_> {
    async fn held(&mut self) -> lazymail_rules::Result<bool> {
        if let Some(held) = self.known.take() {
            return Ok(held);
        }
        let held = self.shared.hold_lease().await;
        self.keep(held)
    }
}

impl Journal for MainComputer<'_> {
    async fn read(&mut self, key: &str) -> lazymail_rules::Result<Option<String>> {
        let value = self.shared.setting(key).await;
        self.keep(value)
    }

    async fn write(&mut self, key: &str, value: &str) -> lazymail_rules::Result<()> {
        let done = self.shared.set_setting(key, Some(value)).await;
        self.keep(done)
    }
}

impl Shared {
    pub(crate) fn rules_error(&self, e: lazymail_rules::Error) -> CoreError {
        use lazymail_rules::Error as E;
        match e {
            E::Invalid(detail) | E::BadLink(detail) => invalid(detail),
            E::NoFolder(name) => crate::error::not_found(format!("folder {name}")),
            E::OtherScriptActive(name) => CoreError::Unsupported {
                detail: format!("another Sieve script is active on the server: {name}"),
            },
            E::ScriptChanged(name) => CoreError::Unsupported {
                detail: format!("the script {name} on the server was changed since Alazy wrote it"),
            },
            E::Sieve(detail) | E::Http(detail) => CoreError::Network { detail },
            E::Store(e) => e.into(),
            E::Imap(e) => e.into(),
            E::Graph(e) => e.into(),
            E::Sync(e) => e.into(),
            E::Ai(e) => self.ai_error(e),
            E::Draft(e) => e.into(),
            E::Io(e) => e.into(),
            E::Data(e) => CoreError::Storage {
                detail: e.to_string(),
            },
        }
    }

    fn rules_result<T>(&self, r: lazymail_rules::Result<T>) -> Result<T> {
        r.map_err(|e| self.rules_error(e))
    }

    // The rule set

    /// The rules. Ones an older version tied to an account's id are tied to its address now,
    /// by the device that knows the id.
    async fn rule_set(&self) -> Result<RuleSet> {
        let Some(json) = self.setting(SETTING_KEY).await? else {
            return Ok(RuleSet::default());
        };
        let mut set = self.rules_result(RuleSet::parse(&json))?;
        let accounts = self.accounts.lock().unwrap().clone();
        let mut changed = false;
        for acc in &accounts {
            changed |= set.rename_account(&acc.id, &acc.address());
        }
        if changed {
            self.save_rule_set(&set).await?;
        }
        Ok(set)
    }

    async fn save_rule_set(&self, set: &RuleSet) -> Result<()> {
        self.set_setting(SETTING_KEY, Some(&set.to_json())).await
    }

    pub(crate) async fn rules(&self) -> Result<Vec<RuleInfo>> {
        Ok(self
            .rule_set()
            .await?
            .rules()
            .iter()
            .map(Into::into)
            .collect())
    }

    /// Saves a rule, or replaces the one with its id. Returns it with its id. A rule is put on
    /// the server only by `rules_server_apply`, so `on_server` of the rule given is ignored.
    pub(crate) async fn rule_save(&self, rule: RuleInfo) -> Result<RuleInfo> {
        let mut rule = Rule::from(rule);
        rule.on = RunOn::Computer;
        let mut set = self.rule_set().await?;
        self.not_on_server(&set, &rule.id)?;
        self.rules_result(set.save(rule.clone()))?;
        self.save_rule_set(&set).await?;
        Ok((&rule).into())
    }

    /// A rule the server runs cannot be changed, turned off or removed here: the copy on the
    /// server would go on running it. The server plan without the rule takes it off first, or
    /// `rule_release_here` when that cannot be written, on any device.
    fn not_on_server(&self, set: &RuleSet, id: &str) -> Result<()> {
        match set.get(id) {
            Some(r) if r.on == RunOn::Server => Err(invalid(
                "this rule runs on the server: write the server plan without it first",
            )),
            _ => Ok(()),
        }
    }

    /// Takes a rule off the server in the rules only, when the server's copy cannot be
    /// rewritten (the script was edited there, another script is active, the sign-in is gone).
    /// The rule runs on the computer from now on and can be changed or removed. Returns what the
    /// person has to remove on the server by hand, or the copy runs twice. A Sieve account's
    /// rules are all in one script, so they are all released together.
    pub(crate) async fn rule_release_here(&self, id: &str) -> Result<String> {
        let mut set = self.rule_set().await?;
        let rule = match set.get(id) {
            Some(r) if r.on == RunOn::Server => r.clone(),
            _ => return Err(invalid("this rule does not run on the server")),
        };
        let kind = {
            let accounts = self.accounts.lock().unwrap();
            accounts
                .iter()
                .find(|a| rule.only_for(&a.address()))
                .map(|a| a.mode())
        };
        let (ids, note) = match kind {
            Some(MailAccess::Graph) => (
                vec![rule.id.clone()],
                format!(
                    "Remove the Outlook rule \"Alazy: {}\" on the server yourself.",
                    rule.name
                ),
            ),
            Some(MailAccess::Imap) => {
                let account = rule.conditions.account.as_deref().unwrap_or_default();
                let all = set.server_rules_for(account);
                let names: Vec<&str> = all.iter().map(|r| r.name.as_str()).collect();
                (
                    all.iter().map(|r| r.id.clone()).collect(),
                    format!(
                        "Remove the Sieve script \"{}\" on the server yourself. It held all of this account's server rules ({}), which run on the computer from now on.",
                        lazymail_rules::SCRIPT_NAME,
                        names.join(", ")
                    ),
                )
            }
            _ => {
                // The account is not on this device, so its kind is unknown: release all of its
                // server rules, since removing the Sieve script would stop every one of them.
                let account = rule.conditions.account.as_deref().unwrap_or_default();
                let mut all = set.server_rules_for(account);
                if !all.iter().any(|r| r.id == rule.id) {
                    all.push(&rule);
                }
                let names: Vec<&str> = all.iter().map(|r| r.name.as_str()).collect();
                (
                    all.iter().map(|r| r.id.clone()).collect(),
                    format!(
                        "Remove it on the server yourself: the Sieve script \"{}\" or the Outlook rules \"Alazy: <name>\". All of this account's server rules ({}) run on the computer from now on.",
                        lazymail_rules::SCRIPT_NAME,
                        names.join(", ")
                    ),
                )
            }
        };
        set.mark_on_computer(&ids);
        self.save_rule_set(&set).await?;
        Ok(note)
    }

    pub(crate) async fn rule_remove(&self, id: &str) -> Result<bool> {
        let mut set = self.rule_set().await?;
        self.not_on_server(&set, id)?;
        let removed = set.remove(id);
        if removed {
            self.save_rule_set(&set).await?;
        }
        Ok(removed)
    }

    pub(crate) async fn rule_set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let mut set = self.rule_set().await?;
        self.not_on_server(&set, id)?;
        set.set_enabled(id, enabled);
        self.save_rule_set(&set).await
    }

    // Running

    fn own_address(acc: &AccountRt) -> Address {
        let a = acc.account.lock().unwrap();
        Address::named(&a.identities[0].name, &a.identities[0].address)
    }

    /// Runs the rules on the Inbox mail that arrived since the last run. Only the main computer
    /// runs; the others return at once with `NotMainComputer`. Call it after each sync.
    pub(crate) async fn rules_run(&self, account_id: &str) -> Result<RulesRunReport> {
        self.rules_run_from(account_id, None).await
    }

    /// `rules_run` for a caller that has just got the lease.
    pub(crate) async fn rules_run_held(&self, account_id: &str) -> Result<RulesRunReport> {
        self.rules_run_from(account_id, Some(true)).await
    }

    async fn rules_run_from(
        &self,
        account_id: &str,
        known: Option<bool>,
    ) -> Result<RulesRunReport> {
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        let set = self.rule_set().await?;
        let me = Self::own_address(&acc);
        let address = acc.address();
        let cx = Context {
            address: &address,
            me: &me,
            now: self.now(),
            gmail: acc.account.lock().unwrap().provider == Provider::Gmail,
        };
        let mut lease = MainComputer {
            shared: self,
            failed: None,
            known,
        };
        #[cfg(feature = "dev-fixture")]
        let done = if acc.mode() == MailAccess::None {
            let mut ops = crate::fixture::LocalOps { store: &acc.store };
            run_new_mail(&cx, &acc.store, &set, &mut ops, &mut lease).await
        } else {
            on_server!(self, acc, ImapOps, GraphOps, |ops| run_new_mail(
                &cx, &acc.store, &set, &mut ops, &mut lease
            )
            .await)
        };
        #[cfg(not(feature = "dev-fixture"))]
        let done = on_server!(self, acc, ImapOps, GraphOps, |ops| run_new_mail(
            &cx, &acc.store, &set, &mut ops, &mut lease
        )
        .await);
        if let Some(e) = lease.failed {
            return Err(e);
        }
        let report = self.rules_result(done)?;
        for n in &report.notices {
            self.events.emit(CoreEvent::RuleNotice {
                account_id: acc.id.clone(),
                rule_id: n.rule.clone(),
                rule_name: n.rule_name.clone(),
                message_id: n.message_id,
                from: n.from.clone(),
                subject: n.subject.clone(),
            });
        }
        let mut changed = 0;
        let mut failed = Vec::new();
        for o in &report.outcomes {
            match &o.effect {
                Effect::Done => changed += 1,
                Effect::Unchanged => {}
                Effect::Failed(detail) => {
                    self.events.emit(CoreEvent::TaskFailed {
                        account_id: Some(acc.id.clone()),
                        detail: format!("a rule could not be applied: {detail}"),
                    });
                    failed.push(RuleFailure {
                        rule_id: o.rule.clone(),
                        message_id: o.message_id,
                        detail: detail.clone(),
                    });
                }
            }
        }
        Ok(RulesRunReport {
            processed: report.processed as u32,
            changed,
            failed,
            stopped: report.stopped.map(|s| match s {
                lazymail_rules::Stopped::NotMainComputer => RulesStopped::NotMainComputer,
                lazymail_rules::Stopped::LeaseLost => RulesStopped::LeaseLost,
                lazymail_rules::Stopped::WaitingForBody => RulesStopped::WaitingForBody,
            }),
            first_run: report.first_run,
            more: report.more,
        })
    }

    // Undo

    pub(crate) fn rules_undo_rows(&self, account_id: &str) -> Result<Vec<RuleUndoRow>> {
        let acc = self.account(account_id)?;
        let entries = acc.store.lock().unwrap().undo_entries(self.now())?;
        Ok(entries
            .into_iter()
            .filter(|e| RULE_UNDO_KINDS.contains(&e.kind.as_str()))
            .map(|e| RuleUndoRow {
                entry_id: e.id,
                message_id: serde_json::from_slice::<serde_json::Value>(&e.payload)
                    .ok()
                    .and_then(|p| p["message_id"].as_i64())
                    .unwrap_or(0),
                kind: e.kind,
                created: e.created,
                expires: e.expires,
            })
            .collect())
    }

    pub(crate) async fn rules_undo(
        &self,
        account_id: &str,
        entry_id: i64,
    ) -> Result<crate::organize::UndoResult> {
        use crate::organize::UndoResult;
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        let now = self.now();
        let entry = acc
            .store
            .lock()
            .unwrap()
            .undo_entry(entry_id, now)?
            .filter(|e| RULE_UNDO_KINDS.contains(&e.kind.as_str()))
            .ok_or_else(|| crate::error::not_found("undo entry"))?;
        #[cfg(feature = "dev-fixture")]
        let done = if acc.mode() == MailAccess::None {
            let mut ops = crate::fixture::LocalOps { store: &acc.store };
            lazymail_rules::revert(&acc.store, &mut ops, &entry, now).await
        } else {
            on_server!(self, acc, ImapOps, GraphOps, |ops| lazymail_rules::revert(
                &acc.store, &mut ops, &entry, now
            )
            .await)
        };
        #[cfg(not(feature = "dev-fixture"))]
        let done = on_server!(self, acc, ImapOps, GraphOps, |ops| lazymail_rules::revert(
            &acc.store, &mut ops, &entry, now
        )
        .await);
        Ok(match self.rules_result(done)? {
            lazymail_rules::Reverted::Restored => UndoResult::Restored,
            lazymail_rules::Reverted::Skipped(reason) => UndoResult::Skipped {
                reason: reason.to_string(),
            },
            lazymail_rules::Reverted::NotMine => {
                return Err(invalid("not an undo entry of a rule"))
            }
        })
    }

    // Rules on the server

    fn sieve_port(&self) -> u16 {
        #[cfg(feature = "dev-key")]
        if let Some(p) = *self.rules.sieve_port.lock().unwrap() {
            return p;
        }
        MANAGESIEVE_PORT
    }

    /// Where the account's rules can run: Graph for a Graph account, Sieve where the IMAP
    /// server offers ManageSieve, and neither for anything else.
    async fn rules_server_kind(&self, acc: &AccountRt) -> Result<ServerKind> {
        match acc.mode() {
            MailAccess::Graph => Ok(ServerKind::Graph),
            MailAccess::Imap => {
                let host = Server::of(&acc.account.lock().unwrap())
                    .map(|s| s.host)
                    .ok_or_else(|| invalid("no mail server"))?;
                match ManageSieve::probe(&host, self.sieve_port()).await {
                    Some(_) => Ok(ServerKind::Sieve),
                    None => Err(CoreError::Unsupported {
                        detail: "this server cannot run rules itself".into(),
                    }),
                }
            }
            MailAccess::None => Err(CoreError::Unsupported {
                detail: "this account has no mail server".into(),
            }),
        }
    }

    async fn sieve_client(&self, acc: &AccountRt) -> Result<ManageSieve> {
        let server =
            Server::of(&acc.account.lock().unwrap()).ok_or_else(|| invalid("no mail server"))?;
        let password = acc.password().ok_or_else(|| CoreError::Unsupported {
            detail: "rules on the server need an app password".into(),
        })?;
        let tls = match &acc.pinned {
            Some(der) => crate::pin::pinned_config(der.clone()),
            None => Arc::new(tls_config()),
        };
        self.rules_result(
            ManageSieve::connect(
                &server.host,
                self.sieve_port(),
                Transport::StartTls,
                &tls,
                &server.user,
                &password,
            )
            .await,
        )
    }

    /// The plan for the rules the server runs now, plus `chosen`, minus `release`: those go
    /// back to the computer and are left out of what is written.
    fn server_plan(
        &self,
        acc: &AccountRt,
        kind: ServerKind,
        set: &RuleSet,
        chosen: &[String],
        release: &[String],
    ) -> Result<lazymail_rules::ServerPlan> {
        let folders = acc.store.lock().unwrap().folders()?;
        let mut kept = set.clone();
        kept.mark_on_computer(release);
        let chosen: Vec<String> = chosen
            .iter()
            .filter(|id| !release.contains(id))
            .cloned()
            .collect();
        Ok(plan_server(kind, &acc.address(), &kept, &chosen, &folders))
    }

    pub(crate) async fn rules_server_plan(
        &self,
        account_id: &str,
        chosen: &[String],
        release: &[String],
    ) -> Result<ServerRulesPlan> {
        let acc = self.account(account_id)?;
        let set = self.rule_set().await?;
        let (chosen, release) = (
            only_for(&set, &acc.address(), chosen),
            only_for(&set, &acc.address(), release),
        );
        let (chosen, release) = (&chosen[..], &release[..]);
        let kind = self.rules_server_kind(&acc).await?;
        let plan = self.server_plan(&acc, kind, &set, chosen, release)?;
        let mut back_to_computer = plan.back_to_computer;
        back_to_computer.extend(
            release
                .iter()
                .filter(|id| set.get(id).is_some_and(|r| r.on == RunOn::Server))
                .cloned(),
        );
        Ok(ServerRulesPlan {
            kind: match kind {
                ServerKind::Sieve => ServerRulesKind::Sieve,
                ServerKind::Graph => ServerRulesKind::Graph,
            },
            rules: plan.rules,
            back_to_computer,
            script: plan.script,
            graph_rules: plan.graph.into_iter().map(|r| r.display_name).collect(),
            stays: plan
                .stays
                .into_iter()
                .map(|(rule_id, reason)| RuleStays { rule_id, reason })
                .collect(),
        })
    }

    /// Writes the plan for `chosen` to the server, after the person has seen
    /// `rules_server_plan`, and notes in the rules which ones the server now runs and which
    /// came back to the computer. Returns the names of old Outlook rules that could not be
    /// removed and still run on the server; the next call tries again.
    pub(crate) async fn rules_server_apply(
        &self,
        account_id: &str,
        chosen: &[String],
        release: &[String],
    ) -> Result<Vec<String>> {
        let acc = self.account(account_id)?;
        let kind = self.rules_server_kind(&acc).await?;
        let mut set = self.rule_set().await?;
        let (chosen, release) = (
            only_for(&set, &acc.address(), chosen),
            only_for(&set, &acc.address(), release),
        );
        let (chosen, release) = (&chosen[..], &release[..]);
        let plan = self.server_plan(&acc, kind, &set, chosen, release)?;
        let key = Written::setting_key(&acc.address());
        let mut written = match self.setting(&key).await? {
            Some(json) => self.rules_result(Written::parse(&json))?,
            None => Written::default(),
        };
        let before = written.clone();
        let done = match kind {
            ServerKind::Sieve => {
                let mut client = self.sieve_client(&acc).await?;
                let done = lazymail_rules::apply_sieve(&plan, &mut client, &mut written)
                    .await
                    .map(|()| Vec::new());
                client.logout().await;
                done
            }
            ServerKind::Graph => {
                lazymail_rules::apply_graph(&plan, &*acc.graph, &mut written).await
            }
        };
        // What was made is kept even when the call failed part way, so the next one cleans up.
        if written != before {
            self.set_setting(&key, Some(&written.to_json())).await?;
        }
        let left_behind = self.rules_result(done)?;
        plan.commit(&mut set);
        set.mark_on_computer(release);
        self.save_rule_set(&set).await?;
        Ok(left_behind)
    }

    pub(crate) async fn rules_server_filters(
        &self,
        account_id: &str,
    ) -> Result<Vec<ServerFilterInfo>> {
        let acc = self.account(account_id)?;
        let filters = match self.rules_server_kind(&acc).await? {
            ServerKind::Sieve => {
                let mut client = self.sieve_client(&acc).await?;
                let done = lazymail_rules::sieve_filters(&mut client).await;
                client.logout().await;
                done
            }
            ServerKind::Graph => lazymail_rules::graph_filters(&*acc.graph).await,
        };
        Ok(self
            .rules_result(filters)?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    // Proposals

    pub(crate) async fn rule_propose(
        &self,
        account_id: &str,
        description: &str,
        example_ids: &[i64],
    ) -> Result<RuleProposal> {
        let acc = self.account(account_id)?;
        let (examples, folders) = {
            let s = acc.store.lock().unwrap();
            let mut examples = Vec::new();
            for id in example_ids {
                examples.extend(s.message(*id)?);
            }
            let folders: Vec<String> = s.folders()?.into_iter().map(|f| f.name).collect();
            (examples, folders)
        };
        let tools = self.ai_tools(PROPOSE_TASK).await?;
        let request = lazymail_rules::ProposalRequest {
            description,
            account: &acc.id,
            address: &acc.address(),
            examples: &examples,
            folders: &folders,
        };
        let proposal = lazymail_rules::propose_rule(
            tools.engine.as_ref(),
            &tools.policy,
            &tools.prices,
            &tools.log,
            &request,
        )
        .await;
        let proposal = self.rules_result(proposal)?;
        Ok(RuleProposal {
            rule: proposal.rule().into(),
            note: proposal.note.clone(),
        })
    }

    // Unsubscribe and archive

    pub(crate) fn unsubscribe_offer(
        &self,
        account_id: &str,
        message_id: i64,
    ) -> Result<Option<UnsubscribeOffer>> {
        let acc = self.account(account_id)?;
        let message = acc
            .store
            .lock()
            .unwrap()
            .message(message_id)?
            .ok_or_else(|| crate::error::not_found("message"))?;
        Ok(
            lazymail_rules::plan_unsubscribe(&message).map(|p| UnsubscribeOffer {
                message_id: p.message_id,
                sender: p.sender,
                methods: p
                    .methods
                    .into_iter()
                    .map(|m| match m {
                        lazymail_rules::Method::OneClick { url } => {
                            UnsubscribeMethod::OneClick { url }
                        }
                        lazymail_rules::Method::Mailto { to, subject, body } => {
                            UnsubscribeMethod::Mailto { to, subject, body }
                        }
                        lazymail_rules::Method::Link { url } => UnsubscribeMethod::Link { url },
                    })
                    .collect(),
            }),
        )
    }

    /// Does what the person confirmed: the `index`th method of the offer. A failed one-click
    /// request is an error; the offer's link is then the way to finish.
    pub(crate) async fn unsubscribe_perform(
        &self,
        account_id: &str,
        message_id: i64,
        index: usize,
    ) -> Result<UnsubscribeDone> {
        let acc = self.account(account_id)?;
        let message = acc
            .store
            .lock()
            .unwrap()
            .message(message_id)?
            .ok_or_else(|| crate::error::not_found("message"))?;
        let method = lazymail_rules::plan_unsubscribe(&message)
            .and_then(|p| p.methods.into_iter().nth(index))
            .ok_or_else(|| invalid("the message offers no such way to unsubscribe"))?;
        let me = Self::own_address(&acc);
        let cx = lazymail_rules::MailtoContext {
            store: &acc.store,
            me: &me,
            now: self.now(),
        };
        let done = lazymail_rules::perform(&method, &lazymail_rules::HttpPost, &cx).await;
        Ok(match self.rules_result(done)? {
            lazymail_rules::Done::Posted => UnsubscribeDone::Posted,
            lazymail_rules::Done::Queued { outbox_id } => {
                acc.wake.notify_one();
                UnsubscribeDone::Queued { outbox_id }
            }
            lazymail_rules::Done::Open { url } => UnsubscribeDone::Open { url },
        })
    }

    pub(crate) fn archive_offer(&self, account_id: &str, sender: &str) -> Result<ArchiveOffer> {
        let acc = self.account(account_id)?;
        let gmail = acc.account.lock().unwrap().provider == Provider::Gmail;
        let plan = self.rules_result(lazymail_rules::plan_archive(
            &acc.store.lock().unwrap(),
            sender,
            gmail,
        ))?;
        Ok(ArchiveOffer {
            sender: plan.sender,
            folder: plan.folder,
            count: plan.messages.len() as u32,
            kept_flagged: plan.kept_flagged as u32,
        })
    }

    /// Moves the sender's Inbox mail to Archive, except flagged mail; one Undo entry puts them all back.
    pub(crate) async fn archive_sender(
        &self,
        account_id: &str,
        sender: &str,
    ) -> Result<ArchiveResult> {
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        let gmail = acc.account.lock().unwrap().provider == Provider::Gmail;
        let plan = self.rules_result(lazymail_rules::plan_archive(
            &acc.store.lock().unwrap(),
            sender,
            gmail,
        ))?;
        let now = self.now();
        let last_entry = acc
            .store
            .lock()
            .unwrap()
            .undo_entries(now)?
            .iter()
            .map(|e| e.id)
            .max()
            .unwrap_or(0);
        #[cfg(feature = "dev-fixture")]
        let was_in = {
            let s = acc.store.lock().unwrap();
            let mut was_in = Vec::new();
            for id in &plan.messages {
                if let Some(m) = s.message(*id)? {
                    was_in.push((*id, m.folder_id));
                }
            }
            was_in
        };
        #[cfg(feature = "dev-fixture")]
        let report = if acc.mode() == MailAccess::None {
            let mut ops = crate::fixture::LocalOps { store: &acc.store };
            lazymail_rules::archive(&plan, &mut ops, now).await
        } else {
            on_server!(self, acc, ImapOps, GraphOps, |ops| {
                lazymail_rules::archive(&plan, &mut ops, now).await
            })
        };
        #[cfg(not(feature = "dev-fixture"))]
        let report = on_server!(self, acc, ImapOps, GraphOps, |ops| {
            lazymail_rules::archive(&plan, &mut ops, now).await
        });
        // The demo account's moves leave no entry of their own.
        #[allow(unused_mut)]
        let mut own = Vec::new();
        #[cfg(feature = "dev-fixture")]
        if acc.mode() == MailAccess::None {
            for (id, from) in &was_in {
                if !report.failed.iter().any(|(f, _)| f == id) {
                    let undo = lazymail_rules::GraphMoveUndo {
                        message_id: *id,
                        from_folder: *from,
                        to_folder: plan.folder_id,
                    };
                    own.push((
                        *id,
                        UNDO_GRAPH_MOVE.to_string(),
                        serde_json::to_value(undo).expect("plain data serializes"),
                    ));
                }
            }
        }
        // Every move wrote its own entry; the person sees one archive, so they become one. The
        // old entries go and the new one comes in a single step, so a failure loses no Undo.
        acc.store.lock().unwrap().atomic(|s| {
            let mut parts = Vec::new();
            for e in s.undo_entries(now)?.into_iter().rev() {
                let move_kind = [UNDO_GRAPH_MOVE, UNDO_GMAIL_MOVE, UNDO_IMAP_MOVE];
                if e.id > last_entry && move_kind.contains(&e.kind.as_str()) {
                    s.take_undo(e.id, now)?;
                    // An entry that cannot be read is part of the archive too, but cannot be undone.
                    if let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&e.payload) {
                        let message_id = payload["message_id"].as_i64().unwrap_or(0);
                        parts.push((message_id, e.kind, payload));
                    }
                }
            }
            parts.append(&mut own);
            if !parts.is_empty() {
                s.push_undo(
                    crate::actions::KIND,
                    &Self::sender_archive_entry(parts),
                    now,
                )?;
            }
            Ok(())
        })?;
        Ok(ArchiveResult {
            moved: report.moved as u32,
            failed: report
                .failed
                .into_iter()
                .map(|(message_id, detail)| FailedMessage { message_id, detail })
                .collect(),
        })
    }

    // Digest

    /// Makes the digest of one account's day on the main computer, or adds the newsletters that
    /// arrived since to the digest the day has. `start` and `end` are the day in the person's
    /// time zone, as Unix seconds; with `through`, from the estimate the person saw, only
    /// newsletters that had arrived by then are read. An error leaves the digest as it was, so
    /// the next call tries again.
    pub(crate) async fn digest_build(
        &self,
        account_id: &str,
        day: &str,
        start: i64,
        end: i64,
        through: Option<i64>,
    ) -> Result<DigestResult> {
        let acc = self.account(account_id)?;
        let range = lazymail_rules::DayRange {
            label: day.to_string(),
            start,
            end,
            through,
        };
        let tools = self.ai_tools(DIGEST_TASK).await?;
        let mut lease = MainComputer {
            shared: self,
            failed: None,
            known: None,
        };
        let done = lazymail_rules::build_digest(
            &acc.store,
            &acc.id,
            &range,
            tools.engine.as_ref(),
            &tools.policy,
            &tools.prices,
            &tools.log,
            &mut lease,
            self.power(),
            self.now(),
        )
        .await;
        if let Some(e) = lease.failed {
            return Err(e);
        }
        Ok(match self.rules_result(done)? {
            lazymail_rules::DigestOutcome::Built(d) => DigestResult::Built { digest: d.into() },
            lazymail_rules::DigestOutcome::Exists => DigestResult::Exists,
            lazymail_rules::DigestOutcome::NotMainComputer => DigestResult::NotMainComputer,
            lazymail_rules::DigestOutcome::OnBattery => DigestResult::OnBattery,
        })
    }

    /// What building the day's digest would cost and who would get it, nothing sent.
    pub(crate) async fn digest_estimate(
        &self,
        account_id: &str,
        day: &str,
        start: i64,
        end: i64,
    ) -> Result<DigestEstimate> {
        let acc = self.account(account_id)?;
        let through = acc.store.lock().unwrap().last_arrival()?;
        let range = lazymail_rules::DayRange {
            label: day.to_string(),
            start,
            end,
            through: Some(through),
        };
        let estimate = self
            .ai_estimate_built(DIGEST_TASK, |engine, policy| {
                let task = self.rules_result(lazymail_rules::digest_task(
                    &acc.store, &acc.id, &range, engine, policy,
                ))?;
                Ok(task.into_iter().collect())
            })
            .await?;
        Ok(DigestEstimate { estimate, through })
    }

    pub(crate) fn digest(&self, account_id: &str, day: &str) -> Result<Option<DigestInfo>> {
        let acc = self.account(account_id)?;
        let digest = lazymail_rules::load_digest(&acc.store.lock().unwrap(), day);
        Ok(self.rules_result(digest)?.map(Into::into))
    }

    pub(crate) fn digest_days(&self, account_id: &str, limit: u32) -> Result<Vec<String>> {
        let acc = self.account(account_id)?;
        let days = acc.store.lock().unwrap().digest_days(limit as usize)?;
        Ok(days)
    }
}

#[cfg(test)]
mod tests {
    use lazymail_rules::{Action, Conditions};

    use super::*;

    fn rule(name: &str, account: Option<&str>) -> Rule {
        let conditions = Conditions {
            from: vec!["news.example".into()],
            account: account.map(str::to_string),
            ..Conditions::default()
        };
        Rule::new(name, conditions, vec![Action::Flag])
    }

    #[test]
    fn a_server_only_hears_of_the_rules_that_are_only_for_its_account() {
        let mut set = RuleSet::default();
        let a = rule("For a", Some("a@x.example"));
        let b = rule("For b", Some("b@x.example"));
        let all = rule("For all", None);
        let ids = [a.id.clone(), b.id.clone(), all.id.clone()];
        for r in [a.clone(), b, all] {
            set.save(r).unwrap();
        }
        assert_eq!(only_for(&set, "A@x.example", &ids), vec![a.id]);
        assert!(only_for(&set, "c@x.example", &ids).is_empty());
    }
}
