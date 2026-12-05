//! The AI side of the core: the engines the person has, which one each task uses, the account
//! boundaries, and the log of what was sent where. The engines themselves are `lazymail-ai`.

mod builtin;
mod facade;
mod log;
mod types;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lazymail_ai::{
    Anthropic, Endpoint, Engine, EngineClass, Gemini, Hosted, OpenAiStyle, Policy, Prepared,
    PriceTable, Task,
};
use lazymail_store::Store;
use serde::{Deserialize, Serialize};

use crate::callbacks::{AiTextListener, LazyAccountTokens, TokenFailure};
use crate::error::{invalid, not_found, CoreError, Result};
use crate::shared::Shared;
use crate::types::CoreEvent;

pub(crate) use log::StoreLog;
pub use types::*;

pub(crate) const HOSTED: &str = "hosted";
pub(crate) const BUILTIN: &str = "builtin";
/// The task `test_engine` runs. Task names are a lowercase letter, then letters, digits and
/// underscores, at most 32 characters, which is what the hosted server accepts.
pub(crate) const TEST_TASK: &str = "engine_test";

const CONFIG_SECRET: &str = "ai.config";
const MAX_PLANS: usize = 64;
/// Room for a model that thinks before it answers; 16 tokens would end inside the thinking.
const TEST_MAX_OUTPUT: u32 = 512;

#[derive(Serialize, Deserialize)]
struct EngineConf {
    id: String,
    provider: AiProvider,
    label: String,
    model: String,
    address: Option<String>,
    key: Option<String>,
    confirmed_plain_http: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct BuiltinChoice {
    path: String,
    label: String,
    licence_is_theirs: bool,
}

/// Everything the person set up for AI on this device. It is one secret in the AI store, so the
/// keys in it are wrapped by the device key like every other secret.
#[derive(Serialize, Deserialize, Default)]
struct Config {
    engines: Vec<EngineConf>,
    /// Task name to engine id. A task that is not here uses the hosted engine.
    tasks: BTreeMap<String, String>,
    /// Account id to whether hosted and cloud engines may receive its items. An account that
    /// was never asked is not here, and counts as not allowed.
    accounts: BTreeMap<String, bool>,
    local_items_cloud: Option<bool>,
    builtin: Option<BuiltinChoice>,
    allowance: Option<AiAllowance>,
    next_engine: u32,
}

impl Config {
    fn policy(&self) -> Policy {
        Policy {
            cloud_accounts: self
                .accounts
                .iter()
                .filter(|(_, allowed)| **allowed)
                .map(|(id, _)| id.clone())
                .collect(),
            cloud_local_items: self.local_items_cloud.unwrap_or(false),
        }
    }

    fn engine(&self, id: &str) -> Option<&EngineConf> {
        self.engines.iter().find(|e| e.id == id)
    }
}

/// What a crate that runs its own AI tasks needs from the AI side.
pub(crate) struct AiTools {
    pub engine: Box<dyn Engine>,
    pub policy: Policy,
    pub prices: PriceTable,
    pub log: StoreLog,
}

struct StoredPlan {
    prepared: Prepared,
    engine_id: String,
}

#[derive(Default)]
struct Plans {
    next: u64,
    /// Bumped whenever the kept plans are dropped, so a plan prepared before the change is not
    /// kept after it.
    generation: u64,
    kept: HashMap<u64, StoredPlan>,
}

#[derive(Default)]
pub(crate) struct AiState {
    store: Mutex<Option<Arc<Mutex<Store>>>>,
    plans: Mutex<Plans>,
    lazy_tokens: Mutex<Option<Arc<dyn LazyAccountTokens>>>,
    signed_out: AtomicBool,
    /// Tests point the hosted and provider engines at a server of their own.
    address_override: Mutex<Option<String>>,
    downloads: Mutex<HashMap<String, Arc<AtomicBool>>>,
    builtin: builtin::Slot,
    /// Held while a model loads, so two first uses do not load it twice.
    builtin_load: tokio::sync::Mutex<()>,
    /// Runs in `ai_prepare` between filtering and keeping the plan, so a test can change a
    /// boundary at that moment.
    #[cfg(feature = "dev-key")]
    prepare_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl AiState {
    pub(crate) fn set_lazy_tokens(&self, tokens: Option<Arc<dyn LazyAccountTokens>>) {
        *self.lazy_tokens.lock().unwrap() = tokens;
        self.signed_out.store(false, Ordering::Relaxed);
    }

    #[cfg(feature = "dev-key")]
    pub(crate) fn set_prepare_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.prepare_hook.lock().unwrap() = hook;
    }

    #[cfg(any(feature = "dev-key", feature = "dev-fixture"))]
    pub(crate) fn set_address_override(&self, address: Option<String>) {
        *self.address_override.lock().unwrap() = address;
    }
}

fn read_config(store: &Store) -> Result<Config> {
    match store.secret(CONFIG_SECRET)? {
        Some(b) => serde_json::from_slice(&b).map_err(|_| CoreError::Storage {
            detail: "the AI settings are damaged".into(),
        }),
        None => Ok(Config::default()),
    }
}

impl Shared {
    /// The AI store is opened on first use, so a core that never touches AI never makes it.
    pub(crate) fn ai_store(&self) -> Result<Arc<Mutex<Store>>> {
        let mut slot = self.ai.store.lock().unwrap();
        if let Some(s) = &*slot {
            return Ok(s.clone());
        }
        let dir = self.dir.join("ai");
        std::fs::create_dir_all(&dir)?;
        let store = Store::open(&dir, &self.store_key(&dir)?, self.wrapper.clone())?;
        let store = Arc::new(Mutex::new(store));
        *slot = Some(store.clone());
        Ok(store)
    }

    fn ai_config(&self) -> Result<Config> {
        read_config(&self.ai_store()?.lock().unwrap())
    }

    /// Reads, changes and writes the config while holding the store, so two changes never
    /// overwrite each other.
    fn ai_update<R>(&self, change: impl FnOnce(&mut Config) -> Result<R>) -> Result<R> {
        let store = self.ai_store()?;
        let store = store.lock().unwrap();
        let mut config = read_config(&store)?;
        let out = change(&mut config)?;
        let bytes = serde_json::to_vec(&config).expect("plain data");
        store.set_secret(CONFIG_SECRET, &bytes)?;
        Ok(out)
    }

    /// An engine's failure as the app sees it. The person is told when they are signed out, and
    /// no key the person entered can appear in the text.
    pub(crate) fn ai_error(&self, e: lazymail_ai::Error) -> CoreError {
        if e == lazymail_ai::Error::SignedOut {
            self.ai.signed_out.store(true, Ordering::Relaxed);
            self.events.emit(CoreEvent::AiSignedOut);
        }
        let mut error = CoreError::from(e);
        if let CoreError::Ai { code, detail } = &mut error {
            *detail = self.redact(detail);
            self.diag.add(None, "ai_error", code);
        }
        error
    }

    fn redact(&self, text: &str) -> String {
        let mut text = text.to_string();
        if let Ok(config) = self.ai_config() {
            for key in config.engines.iter().filter_map(|e| e.key.as_deref()) {
                if !key.is_empty() {
                    text = text.replace(key, "***");
                }
            }
        }
        text
    }

    // Engines

    fn provider_engine(&self, c: &EngineConf) -> lazymail_ai::Result<Box<dyn Engine>> {
        let key = c.key.as_deref().unwrap_or_default();
        let over = self.ai.address_override.lock().unwrap().clone();
        let at = || {
            over.as_deref()
                .map(|a| Endpoint::cloud(a, true))
                .transpose()
        };
        Ok(match c.provider {
            AiProvider::Anthropic => {
                let engine = Anthropic::new(key, &c.model);
                Box::new(match at()? {
                    Some(e) => engine.with_endpoint(e),
                    None => engine,
                })
            }
            AiProvider::Gemini => {
                let engine = Gemini::new(key, &c.model);
                Box::new(match at()? {
                    Some(e) => engine.with_endpoint(e),
                    None => engine,
                })
            }
            AiProvider::OpenAi | AiProvider::Mistral | AiProvider::OpenRouter => {
                let engine = match c.provider {
                    AiProvider::OpenAi => OpenAiStyle::openai(key, &c.model),
                    AiProvider::Mistral => OpenAiStyle::mistral(key, &c.model),
                    _ => OpenAiStyle::openrouter(key, &c.model),
                };
                Box::new(match at()? {
                    Some(e) => engine.with_endpoint(e),
                    None => engine,
                })
            }
            AiProvider::OpenAiCompatible => Box::new(OpenAiStyle::at_address(
                &c.label,
                c.address.as_deref().unwrap_or_default(),
                c.key.as_deref(),
                &c.model,
                c.confirmed_plain_http,
            )?),
        })
    }

    fn hosted_engine(&self, token: &str) -> Hosted {
        let engine = Hosted::new(token);
        let over = self.ai.address_override.lock().unwrap().clone();
        match over.and_then(|a| Endpoint::cloud(&a, true).ok()) {
            Some(e) => engine.with_endpoint(e),
            None => engine,
        }
    }

    async fn hosted_token(&self) -> Result<String> {
        let provider = self.ai.lazy_tokens.lock().unwrap().clone();
        let Some(provider) = provider else {
            return Err(self.ai_error(lazymail_ai::Error::SignedOut));
        };
        match tokio::task::spawn_blocking(move || provider.bearer_token()).await {
            Ok(Ok(token)) => Ok(token),
            Ok(Err(TokenFailure::InteractionRequired)) => {
                Err(self.ai_error(lazymail_ai::Error::SignedOut))
            }
            Ok(Err(TokenFailure::Failed { detail })) => {
                Err(self.ai_error(lazymail_ai::Error::EngineDown(detail)))
            }
            Err(e) => Err(self.ai_error(lazymail_ai::Error::EngineDown(e.to_string()))),
        }
    }

    /// The engine behind an id. `with_token` is for a request about to be sent; asking only what
    /// the engine is (to prepare a request) does not need the person's token.
    async fn ai_engine(&self, id: &str, with_token: bool) -> Result<Box<dyn Engine>> {
        match id {
            HOSTED => {
                let token = if with_token {
                    self.hosted_token().await?
                } else {
                    String::new()
                };
                Ok(Box::new(self.hosted_engine(&token)))
            }
            BUILTIN => self.builtin_engine().await,
            #[cfg(feature = "dev-fixture")]
            crate::fixture::LOCAL_ENGINE => Ok(Box::new(lazymail_ai::Fixture::local())),
            #[cfg(feature = "dev-fixture")]
            crate::fixture::CLOUD_ENGINE => Ok(Box::new(lazymail_ai::Fixture::cloud())),
            id => {
                let config = self.ai_config()?;
                let conf = config
                    .engine(id)
                    .ok_or_else(|| not_found(format!("AI engine {id}")))?;
                self.provider_engine(conf).map_err(|e| self.ai_error(e))
            }
        }
    }

    /// The engine the person chose for a kind of task, with the account boundaries and the log,
    /// for the organizer, the rules and the digest, which run their own tasks.
    pub(crate) async fn ai_tools(&self, task: &str) -> Result<AiTools> {
        let config = self.ai_config()?;
        let id = config
            .tasks
            .get(task)
            .cloned()
            .unwrap_or_else(|| HOSTED.to_string());
        Ok(AiTools {
            engine: self.ai_engine(&id, true).await?,
            policy: config.policy(),
            prices: PriceTable::builtin(),
            log: self.ai_log_sink()?,
        })
    }

    pub(crate) fn ai_engines(&self) -> Result<Vec<AiEngineInfo>> {
        let config = self.ai_config()?;
        let hosted = self.hosted_engine("").info();
        let mut out = vec![AiEngineInfo {
            id: HOSTED.into(),
            label: hosted.name,
            class: AiEngineClass::Hosted,
            model: hosted.model,
            provider: None,
            address: None,
            has_key: false,
            status: if self.ai.lazy_tokens.lock().unwrap().is_none()
                || self.ai.signed_out.load(Ordering::Relaxed)
            {
                AiEngineStatus::SignedOut
            } else {
                AiEngineStatus::Ready
            },
        }];
        if let Some(info) = self.builtin_info(&config) {
            out.push(info);
        }
        #[cfg(feature = "dev-fixture")]
        out.extend(crate::fixture::engines());
        for c in &config.engines {
            let (class, status) = match self.provider_engine(c) {
                Ok(e) => (e.info().class.into(), AiEngineStatus::Ready),
                Err(e) => (
                    AiEngineClass::Cloud,
                    AiEngineStatus::Unavailable {
                        reason: e.to_string(),
                    },
                ),
            };
            out.push(AiEngineInfo {
                id: c.id.clone(),
                label: c.label.clone(),
                class,
                model: c.model.clone(),
                provider: Some(c.provider),
                address: c.address.clone(),
                has_key: c.key.is_some(),
                status,
            });
        }
        Ok(out)
    }

    pub(crate) fn ai_add_engine(&self, spec: AiEngineSpec) -> Result<AiEngineInfo> {
        let key = spec
            .key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string);
        let model = spec.model.trim().to_string();
        if model.is_empty() {
            return Err(invalid("choose a model"));
        }
        let compatible = spec.provider == AiProvider::OpenAiCompatible;
        if !compatible && key.is_none() {
            return Err(invalid("this provider needs a key"));
        }
        let address = spec
            .address
            .as_deref()
            .map(str::trim)
            .filter(|a| compatible && !a.is_empty())
            .map(str::to_string);
        if compatible && address.is_none() {
            return Err(invalid("enter the server's address"));
        }
        let label = match spec.label.trim() {
            "" => provider_name(spec.provider).to_string(),
            l => l.to_string(),
        };
        self.ai_update(|config| {
            config.next_engine += 1;
            let conf = EngineConf {
                id: format!("e{}", config.next_engine),
                provider: spec.provider,
                label,
                model,
                address,
                key,
                confirmed_plain_http: spec.confirmed_plain_http,
            };
            // A bad address is refused here, not when the first request fails.
            let class = self
                .provider_engine(&conf)
                .map_err(CoreError::from)?
                .info()
                .class;
            let info = AiEngineInfo {
                id: conf.id.clone(),
                label: conf.label.clone(),
                class: class.into(),
                model: conf.model.clone(),
                provider: Some(conf.provider),
                address: conf.address.clone(),
                has_key: conf.key.is_some(),
                status: AiEngineStatus::Ready,
            };
            config.engines.push(conf);
            Ok(info)
        })
    }

    /// Tasks that used the engine go back to the default, the hosted engine.
    pub(crate) fn ai_remove_engine(&self, id: &str) -> Result<()> {
        self.ai_update(|config| {
            let before = config.engines.len();
            config.engines.retain(|e| e.id != id);
            if config.engines.len() == before {
                return Err(not_found(format!("AI engine {id}")));
            }
            config.tasks.retain(|_, engine| engine != id);
            Ok(())
        })?;
        self.ai_drop_plans();
        Ok(())
    }

    pub(crate) fn ai_set_task_engine(&self, task: &str, engine: Option<&str>) -> Result<()> {
        if task.is_empty() {
            return Err(invalid("a task needs a name"));
        }
        self.ai_update(|config| {
            match engine {
                Some(id) => {
                    let known = id == HOSTED
                        || (id == BUILTIN && self.builtin_available())
                        || config.engine(id).is_some()
                        || is_fixture_engine(id);
                    if !known {
                        return Err(not_found(format!("AI engine {id}")));
                    }
                    config.tasks.insert(task.to_string(), id.to_string());
                }
                None => {
                    config.tasks.remove(task);
                }
            }
            Ok(())
        })
    }

    pub(crate) fn ai_task_engines(&self) -> Result<Vec<AiTaskEngine>> {
        Ok(self
            .ai_config()?
            .tasks
            .into_iter()
            .map(|(task, engine_id)| AiTaskEngine { task, engine_id })
            .collect())
    }

    // Account boundaries

    pub(crate) fn ai_account_allows_cloud(&self, account: &str) -> Result<Option<bool>> {
        Ok(self.ai_config()?.accounts.get(account).copied())
    }

    // TODO: these two settings are kept on this device only. The settings sync has no
    // per-account entries yet, and account ids differ between devices.
    pub(crate) fn ai_set_account_allows_cloud(&self, account: &str, allowed: bool) -> Result<()> {
        self.ai_update(|config| {
            config.accounts.insert(account.to_string(), allowed);
            Ok(())
        })?;
        self.ai_drop_plans();
        Ok(())
    }

    pub(crate) fn ai_local_items_to_cloud(&self) -> Result<Option<bool>> {
        Ok(self.ai_config()?.local_items_cloud)
    }

    pub(crate) fn ai_set_local_items_to_cloud(&self, allowed: bool) -> Result<()> {
        self.ai_update(|config| {
            config.local_items_cloud = Some(allowed);
            Ok(())
        })?;
        self.ai_drop_plans();
        Ok(())
    }

    // Running tasks

    /// Applies the account boundaries and prices the request. Nothing leaves the device until
    /// `ai_run`, so the app can show the cost of a cloud request first.
    pub(crate) async fn ai_prepare(&self, request: AiTaskRequest) -> Result<AiPlan> {
        let generation = self.ai.plans.lock().unwrap().generation;
        let (engine_id, info, prepared) = self.prepare_request(request).await?;
        let plan = plan_of(&engine_id, &info, &prepared);
        #[cfg(feature = "dev-key")]
        {
            let hook = self.ai.prepare_hook.lock().unwrap().clone();
            if let Some(hook) = hook {
                hook();
            }
        }
        let mut plans = self.ai.plans.lock().unwrap();
        if plans.generation != generation {
            return Err(CoreError::Ai {
                code: "boundary_changed".into(),
                detail: "an AI setting changed while the request was prepared; prepare it again"
                    .into(),
            });
        }
        plans.next += 1;
        let plan_id = plans.next;
        if plans.kept.len() >= MAX_PLANS {
            if let Some(oldest) = plans.kept.keys().min().copied() {
                plans.kept.remove(&oldest);
            }
        }
        plans.kept.insert(
            plan_id,
            StoredPlan {
                prepared,
                engine_id,
            },
        );
        Ok(AiPlan { plan_id, ..plan })
    }

    /// The same as `ai_prepare` without keeping the request: what it would cost and who would
    /// get it.
    pub(crate) async fn ai_estimate(&self, request: AiTaskRequest) -> Result<AiEstimate> {
        let (engine_id, info, prepared) = self.prepare_request(request).await?;
        Ok(estimate_of(&engine_id, &info, &prepared))
    }

    /// The estimate for a job that makes several requests on the engine chosen for `task`: the
    /// requests added together, nothing sent.
    pub(crate) async fn ai_estimate_tasks(
        &self,
        task: &str,
        requests: Vec<Task>,
    ) -> Result<AiEstimate> {
        self.ai_estimate_built(task, |_, _| Ok(requests)).await
    }

    /// As `ai_estimate_tasks`, for requests that depend on the engine and on what the
    /// accounts let it see.
    pub(crate) async fn ai_estimate_built(
        &self,
        task: &str,
        build: impl FnOnce(&dyn Engine, &Policy) -> Result<Vec<Task>>,
    ) -> Result<AiEstimate> {
        let config = self.ai_config()?;
        let engine_id = config
            .tasks
            .get(task)
            .cloned()
            .unwrap_or_else(|| HOSTED.to_string());
        let engine = self.ai_engine(&engine_id, false).await?;
        let info = engine.info();
        let requests = build(engine.as_ref(), &config.policy())?;
        let prices = PriceTable::builtin();
        let mut total = AiEstimate {
            engine_id: engine_id.clone(),
            engine: info.name.clone(),
            model: info.model.clone(),
            class: info.class.into(),
            recipient: recipient(&info),
            items_sent: 0,
            items_dropped: 0,
            accounts: Vec::new(),
            input_tokens: 0,
            max_output_tokens: 0,
            max_cost_usd: prices.cost(&info.model, lazymail_ai::Usage::default()),
        };
        for request in &requests {
            let prepared =
                lazymail_ai::prepare(engine.as_ref(), request, &config.policy(), &prices)
                    .map_err(|e| self.ai_error(e))?;
            let one = estimate_of(&engine_id, &info, &prepared);
            total.items_sent += one.items_sent;
            total.items_dropped += one.items_dropped;
            total.input_tokens += one.input_tokens;
            total.max_output_tokens += one.max_output_tokens;
            total.max_cost_usd = total.max_cost_usd.zip(one.max_cost_usd).map(|(a, b)| a + b);
            for a in one.accounts {
                if !total.accounts.contains(&a) {
                    total.accounts.push(a);
                }
            }
        }
        Ok(total)
    }

    /// The engine a task name uses, as a class, without loading anything.
    pub(crate) fn ai_task_class(&self, task: &str) -> Result<EngineClass> {
        let config = self.ai_config()?;
        let id = config.tasks.get(task).map_or(HOSTED, String::as_str);
        Ok(match id {
            HOSTED => EngineClass::Hosted,
            BUILTIN => EngineClass::Local,
            #[cfg(feature = "dev-fixture")]
            crate::fixture::LOCAL_ENGINE => EngineClass::Local,
            #[cfg(feature = "dev-fixture")]
            crate::fixture::CLOUD_ENGINE => EngineClass::Cloud,
            id => {
                let conf = config
                    .engine(id)
                    .ok_or_else(|| not_found(format!("AI engine {id}")))?;
                self.provider_engine(conf)
                    .map_err(|e| self.ai_error(e))?
                    .info()
                    .class
            }
        })
    }

    async fn prepare_request(
        &self,
        request: AiTaskRequest,
    ) -> Result<(String, lazymail_ai::EngineInfo, Prepared)> {
        let config = self.ai_config()?;
        let engine_id = request
            .engine_id
            .clone()
            .or_else(|| config.tasks.get(&request.name).cloned())
            .unwrap_or_else(|| HOSTED.to_string());
        let engine = self.ai_engine(&engine_id, false).await?;
        let info = engine.info();
        if info.class == EngineClass::Hosted && !lazymail_ai::valid_task_name(&request.name) {
            return Err(self.ai_error(lazymail_ai::Error::BadRequest(
                "the task name is not a short lowercase name".into(),
            )));
        }
        if info.class == EngineClass::Hosted
            && !(1..=lazymail_ai::HOSTED_MAX_OUTPUT_TOKENS).contains(&request.max_output_tokens)
        {
            return Err(self.ai_error(lazymail_ai::Error::BadRequest(
                "the answer length is outside what the server takes".into(),
            )));
        }
        let schema = request
            .schema_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| invalid("the schema is not JSON"))?;
        let task = Task {
            name: request.name,
            instructions: request.instructions,
            items: request.items.into_iter().map(to_item).collect(),
            schema,
            size_limit: request.size_limit as usize,
            max_output_tokens: request.max_output_tokens,
        };
        let prepared = lazymail_ai::prepare(
            engine.as_ref(),
            &task,
            &config.policy(),
            &PriceTable::builtin(),
        )
        .map_err(|e| self.ai_error(e))?;
        Ok((engine_id, info, prepared))
    }

    /// A kept plan holds mail text and the boundary decision of the moment it was prepared, so
    /// any change to the boundaries or the engines drops them all.
    pub(crate) fn ai_drop_plans(&self) {
        let mut plans = self.ai.plans.lock().unwrap();
        plans.generation += 1;
        plans.kept.clear();
    }

    pub(crate) fn ai_discard(&self, plan_id: u64) {
        self.ai.plans.lock().unwrap().kept.remove(&plan_id);
    }

    /// Sends a prepared request to the engine it was prepared for, and to no other.
    pub(crate) async fn ai_run(
        &self,
        plan_id: u64,
        listener: Option<Box<dyn AiTextListener>>,
    ) -> Result<AiAnswer> {
        let plan = self
            .ai
            .plans
            .lock()
            .unwrap()
            .kept
            .remove(&plan_id)
            .ok_or_else(|| not_found("that request was already sent or dropped"))?;
        let engine = self.ai_engine(&plan.engine_id, true).await?;
        // The plan was filtered against the boundaries of its day; check them again for what is
        // about to leave the device.
        if engine.info().class != EngineClass::Local {
            let policy = self.ai_config()?.policy();
            let accounts_ok = plan
                .prepared
                .accounts()
                .iter()
                .all(|a| policy.cloud_accounts.contains(a));
            if !accounts_ok || (plan.prepared.sends_local_items() && !policy.cloud_local_items) {
                return Err(CoreError::Ai {
                    code: "boundary_changed".into(),
                    detail: "an AI setting changed after the request was prepared".into(),
                });
            }
        }
        let log = self.ai_log_sink()?;
        let mut push = |piece: &str| {
            if let Some(l) = &listener {
                l.on_text(piece.to_string());
            }
        };
        let sink: Option<lazymail_ai::TextSink<'_>> = if listener.is_some() {
            Some(&mut push)
        } else {
            None
        };
        let result = lazymail_ai::execute(
            engine.as_ref(),
            &plan.prepared,
            &PriceTable::builtin(),
            &log,
            sink,
        )
        .await
        .map_err(|e| self.ai_error(e))?;
        if let Some(a) = result.allowance {
            self.ai_note_allowance(a);
        }
        if plan.engine_id == HOSTED {
            self.ai.signed_out.store(false, Ordering::Relaxed);
        }
        Ok(AiAnswer {
            text: result.text,
            json: result.json.map(|j| j.to_string()),
            input_tokens: result.usage.input_tokens,
            output_tokens: result.usage.output_tokens,
            cost_usd: result.cost_usd,
            retried: result.retried,
        })
    }

    /// Runs one tiny task on the engine. The failure, if any, comes back typed in the result.
    pub(crate) async fn ai_test_engine(&self, engine_id: &str) -> Result<AiTestResult> {
        let started = Instant::now();
        let request = AiTaskRequest {
            name: TEST_TASK.into(),
            instructions: "Reply with the single word ok.".into(),
            items: Vec::new(),
            schema_json: None,
            size_limit: 1000,
            max_output_tokens: TEST_MAX_OUTPUT,
            engine_id: Some(engine_id.to_string()),
        };
        let outcome = match self.ai_prepare(request).await {
            Ok(plan) => self.ai_run(plan.plan_id, None).await,
            Err(e) => Err(e),
        };
        let millis = started.elapsed().as_millis() as u64;
        Ok(match outcome {
            Ok(a) => AiTestResult {
                ok: true,
                failure_code: None,
                failure: None,
                input_tokens: a.input_tokens,
                output_tokens: a.output_tokens,
                cost_usd: a.cost_usd,
                millis,
            },
            Err(CoreError::Ai { code, detail }) => AiTestResult {
                ok: false,
                failure_code: Some(code),
                failure: Some(detail),
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: None,
                millis,
            },
            // A missing engine or a damaged store is the caller's problem, not a result.
            Err(e) => return Err(e),
        })
    }

    // Hosted allowance

    fn ai_note_allowance(&self, a: lazymail_ai::Allowance) {
        let allowance = AiAllowance {
            remaining_microusd: a.remaining_microusd,
            resets_at: a.resets_at,
            seen_at: self.now() as u64,
        };
        // A write that fails only loses what the settings page shows after a restart.
        let _ = self.ai_update(|config| {
            config.allowance = Some(allowance);
            Ok(())
        });
        self.events.emit(CoreEvent::AiAllowance {
            remaining_microusd: allowance.remaining_microusd,
            resets_at: allowance.resets_at,
        });
    }

    pub(crate) fn ai_hosted_allowance(&self) -> Result<Option<AiAllowance>> {
        Ok(self.ai_config()?.allowance)
    }

    /// Part of removing an account: what the AI log holds about it goes too.
    pub(crate) fn ai_forget_account(&self, account: &str) -> Result<()> {
        self.ai_drop_plans();
        if !self.dir.join("ai").join("mail.db").exists() {
            return Ok(());
        }
        self.ai_update(|config| {
            config.accounts.remove(account);
            Ok(())
        })?;
        // A plan prepared between the first drop and the config change still holds the account.
        self.ai_drop_plans();
        self.ai_store()?
            .lock()
            .unwrap()
            .delete_ai_log_for_account(account)?;
        Ok(())
    }
}

fn provider_name(p: AiProvider) -> &'static str {
    match p {
        AiProvider::OpenAi => "OpenAI",
        AiProvider::Anthropic => "Anthropic",
        AiProvider::Gemini => "Google Gemini",
        AiProvider::Mistral => "Mistral",
        AiProvider::OpenRouter => "OpenRouter",
        AiProvider::OpenAiCompatible => "OpenAI-style server",
    }
}

#[cfg(feature = "dev-fixture")]
fn is_fixture_engine(id: &str) -> bool {
    id == crate::fixture::LOCAL_ENGINE || id == crate::fixture::CLOUD_ENGINE
}

#[cfg(not(feature = "dev-fixture"))]
fn is_fixture_engine(_: &str) -> bool {
    false
}

fn plan_of(engine_id: &str, info: &lazymail_ai::EngineInfo, prepared: &Prepared) -> AiPlan {
    AiPlan {
        plan_id: 0,
        engine_id: engine_id.to_string(),
        engine: info.name.clone(),
        model: info.model.clone(),
        class: info.class.into(),
        items_sent: prepared.items_sent() as u32,
        items_dropped: prepared.items_dropped() as u32,
        accounts: prepared.accounts().to_vec(),
        input_tokens: prepared.estimate().input_tokens,
        max_output_tokens: prepared.estimate().output_tokens,
        max_cost_usd: prepared.estimate().max_cost_usd,
    }
}

fn recipient(info: &lazymail_ai::EngineInfo) -> String {
    match info.class {
        EngineClass::Cloud => info.name.clone(),
        EngineClass::Local | EngineClass::Hosted => String::new(),
    }
}

fn estimate_of(engine_id: &str, info: &lazymail_ai::EngineInfo, prepared: &Prepared) -> AiEstimate {
    let plan = plan_of(engine_id, info, prepared);
    AiEstimate {
        engine_id: plan.engine_id,
        engine: plan.engine,
        model: plan.model,
        class: plan.class,
        recipient: recipient(info),
        items_sent: plan.items_sent,
        items_dropped: plan.items_dropped,
        accounts: plan.accounts,
        input_tokens: plan.input_tokens,
        max_output_tokens: plan.max_output_tokens,
        max_cost_usd: plan.max_cost_usd,
    }
}

fn to_item(i: AiItem) -> lazymail_ai::Item {
    lazymail_ai::Item {
        kind: match i.kind {
            AiItemKind::Mail => lazymail_ai::ItemKind::Mail,
            AiItemKind::Event => lazymail_ai::ItemKind::Event,
            AiItemKind::Todo => lazymail_ai::ItemKind::Todo,
        },
        origin: match i.account_id {
            Some(id) => lazymail_ai::Origin::Account(id),
            None => lazymail_ai::Origin::Local,
        },
        decrypted: i.decrypted,
        title: i.title,
        text: i.text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_task_name_is_one_the_server_accepts() {
        assert!(lazymail_ai::valid_task_name(TEST_TASK));
    }

    #[test]
    fn an_account_nobody_asked_is_not_allowed() {
        let mut config = Config::default();
        assert!(config.policy().cloud_accounts.is_empty());
        assert!(!config.policy().cloud_local_items);
        config.accounts.insert("a".into(), false);
        config.accounts.insert("b".into(), true);
        let policy = config.policy();
        assert!(policy.cloud_accounts.contains("b") && !policy.cloud_accounts.contains("a"));
    }
}
