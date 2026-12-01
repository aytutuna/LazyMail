use std::sync::Arc;

use crate::callbacks::{AiTextListener, LazyAccountTokens};
use crate::error::{CoreError, Result};
use crate::facade::Core;

use super::*;

impl Core {
    /// Points the hosted engine and the providers at a server of the test's own. The fixture
    /// build exports its own copy of this (see fixture.rs).
    #[doc(hidden)]
    #[cfg(all(feature = "dev-key", not(feature = "dev-fixture")))]
    pub fn set_ai_address_override(&self, address: Option<String>) {
        self.shared.ai.set_address_override(address);
    }

    /// Runs inside `ai_prepare` after the filter, before the plan is kept.
    #[doc(hidden)]
    #[cfg(feature = "dev-key")]
    pub fn set_ai_prepare_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        self.shared.ai.set_prepare_hook(hook);
    }

    /// Turns an account's cloud permission off without dropping the kept plans, so a test can
    /// reach the check `ai_run` makes on its own.
    #[doc(hidden)]
    #[cfg(feature = "dev-key")]
    pub fn ai_revoke_cloud_keeping_plans(&self, account: String) -> Result<(), CoreError> {
        self.shared.ai_update(|config| {
            config.accounts.insert(account, false);
            Ok(())
        })?;
        Ok(())
    }
}

#[uniffi::export]
impl Core {
    // AI engines

    /// The hosted engine, the built-in one on computers, and the engines the person added.
    pub fn ai_engines(&self) -> Result<Vec<AiEngineInfo>, CoreError> {
        self.shared.ai_engines()
    }

    /// Looks for Ollama and LM Studio on this computer. Add one with `ai_add_engine` as an
    /// `OpenAiCompatible` engine at the address found.
    pub fn ai_find_local_servers(&self) -> Vec<AiLocalServer> {
        self.rt
            .block_on(lazymail_ai::discover())
            .into_iter()
            .map(|s| AiLocalServer {
                name: s.name,
                base: s.base,
                models: s.models,
            })
            .collect()
    }

    /// Adds an engine that uses the person's own key or address. The key is kept encrypted and
    /// never returned.
    pub fn ai_add_engine(&self, spec: AiEngineSpec) -> Result<AiEngineInfo, CoreError> {
        self.shared.ai_add_engine(spec)
    }

    /// Removes an added engine. Tasks that used it go back to the hosted engine.
    pub fn ai_remove_engine(&self, engine_id: String) -> Result<(), CoreError> {
        self.shared.ai_remove_engine(&engine_id)
    }

    /// Chooses the engine for a kind of task; `None` goes back to the hosted engine.
    pub fn ai_set_task_engine(
        &self,
        task: String,
        engine_id: Option<String>,
    ) -> Result<(), CoreError> {
        self.shared.ai_set_task_engine(&task, engine_id.as_deref())
    }

    pub fn ai_task_engines(&self) -> Result<Vec<AiTaskEngine>, CoreError> {
        self.shared.ai_task_engines()
    }

    /// Runs one tiny task on the engine. A failure comes back typed in the result, and the
    /// engine is not swapped for another.
    pub fn ai_test_engine(&self, engine_id: String) -> Result<AiTestResult, CoreError> {
        self.run(self.shared.ai_test_engine(&engine_id))
    }

    // Hosted engine

    /// Gives the core the way to get the signed-in Lazy account's token, or takes it away when
    /// the person signs out. Sign-in itself is the app's.
    pub fn set_lazy_account(&self, tokens: Option<Box<dyn LazyAccountTokens>>) {
        self.shared.ai.set_lazy_tokens(tokens.map(Arc::from));
    }

    /// What the hosted server said was left after the last hosted answer.
    pub fn ai_hosted_allowance(&self) -> Result<Option<AiAllowance>, CoreError> {
        self.shared.ai_hosted_allowance()
    }

    // Account boundaries

    /// Whether hosted and cloud engines may receive this account's mail. `None` means the
    /// person was never asked, which counts as no.
    pub fn ai_account_allows_cloud(&self, account_id: String) -> Result<Option<bool>, CoreError> {
        self.shared.ai_account_allows_cloud(&account_id)
    }

    pub fn ai_set_account_allows_cloud(
        &self,
        account_id: String,
        allowed: bool,
    ) -> Result<(), CoreError> {
        self.shared
            .ai_set_account_allows_cloud(&account_id, allowed)
    }

    /// Whether local calendars, subscriptions and local to-dos may go to hosted and cloud
    /// engines. `None` means the person was never asked, which counts as no.
    pub fn ai_local_items_to_cloud(&self) -> Result<Option<bool>, CoreError> {
        self.shared.ai_local_items_to_cloud()
    }

    pub fn ai_set_local_items_to_cloud(&self, allowed: bool) -> Result<(), CoreError> {
        self.shared.ai_set_local_items_to_cloud(allowed)
    }

    // Running a task

    /// Applies the account boundaries and prices the request without sending anything. Show
    /// `max_cost_usd` for a cloud engine, then call `ai_run` or `ai_discard`.
    pub fn ai_prepare(&self, request: AiTaskRequest) -> Result<AiPlan, CoreError> {
        self.run(self.shared.ai_prepare(request))
    }

    /// Sends a prepared request to the engine it was prepared for. An engine that fails is not
    /// replaced by another; the error says why. `listener` gets the text as it arrives where
    /// the engine can stream.
    pub fn ai_run(
        &self,
        plan_id: u64,
        listener: Option<Box<dyn AiTextListener>>,
    ) -> Result<AiAnswer, CoreError> {
        self.run(self.shared.ai_run(plan_id, listener))
    }

    /// Prices a request and says who would get it, without keeping anything to run. For the
    /// person's own cloud key this is the number to show before each request.
    pub fn ai_estimate(&self, request: AiTaskRequest) -> Result<AiEstimate, CoreError> {
        self.run(self.shared.ai_estimate(request))
    }

    pub fn ai_discard(&self, plan_id: u64) {
        self.shared.ai_discard(plan_id);
    }

    // AI log

    /// Newest first.
    pub fn ai_log(&self, offset: u32, limit: u32) -> Result<Vec<AiLogItem>, CoreError> {
        self.shared.ai_log_page(offset, limit)
    }

    /// Estimated spend by kind of engine in a month such as "2026-11"; this month when none.
    pub fn ai_month_cost(&self, month: Option<String>) -> Result<AiMonthCost, CoreError> {
        self.shared.ai_month_cost(month)
    }

    pub fn ai_clear_log(&self) -> Result<(), CoreError> {
        self.shared.ai_clear_log()
    }

    /// The whole log as JSON text, for the person to save to a file.
    pub fn ai_export_log(&self) -> Result<String, CoreError> {
        self.shared.ai_export_log()
    }

    // Built-in engine (computers)

    pub fn ai_hardware(&self) -> Result<AiHardware, CoreError> {
        self.shared.ai_hardware().map(|(hardware, _)| hardware)
    }

    /// The model size that fits this computer.
    pub fn ai_recommended_tier(&self) -> Result<AiTier, CoreError> {
        self.shared.ai_hardware().map(|(_, tier)| tier)
    }

    pub fn ai_models(&self) -> Result<Vec<AiModelInfo>, CoreError> {
        self.run(self.shared.ai_models())
    }

    /// Downloads a catalogue model, sending `AiDownload` events. Stopped by
    /// `ai_cancel_download`; calling it again carries on from what arrived.
    pub fn ai_download_model(&self, model_id: String) -> Result<(), CoreError> {
        self.run(self.shared.ai_download_model(&model_id))
    }

    /// Downloads one GGUF file from a Hugging Face link and returns its file name, which then
    /// loads like any file in the models folder. Its licence is the person's to follow.
    pub fn ai_download_link(&self, link: String) -> Result<String, CoreError> {
        self.run(self.shared.ai_download_link(&link))
    }

    pub fn ai_cancel_download(&self, model_id: String) {
        self.shared.ai_cancel_download(&model_id);
    }

    /// Loads a downloaded model, by catalogue id or file name, and makes it the built-in
    /// engine's model.
    pub fn ai_load_model(&self, model_id: String) -> Result<AiLoadedModel, CoreError> {
        self.run(self.shared.ai_load_model(&model_id))
    }

    /// Loads a model file the person picked. `licence_is_theirs` is set in the answer.
    pub fn ai_load_model_file(&self, path: String) -> Result<AiLoadedModel, CoreError> {
        self.run(self.shared.ai_load_model_file(&path))
    }

    pub fn ai_delete_model(&self, model_id: String) -> Result<(), CoreError> {
        self.shared.ai_delete_model(&model_id)
    }
}
