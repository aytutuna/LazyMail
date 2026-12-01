use std::fmt;

use lazymail_ai::{EngineClass, Tier};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AiEngineClass {
    /// A server or model on this computer.
    Local,
    /// Alazy's server.
    Hosted,
    /// A provider the person brought a key for, or a network address.
    Cloud,
}

impl From<EngineClass> for AiEngineClass {
    fn from(c: EngineClass) -> Self {
        match c {
            EngineClass::Local => AiEngineClass::Local,
            EngineClass::Hosted => AiEngineClass::Hosted,
            EngineClass::Cloud => AiEngineClass::Cloud,
        }
    }
}

/// What kind of engine the person adds. Alazy's hosted engine and the built-in one are always
/// there and are not added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum AiProvider {
    OpenAi,
    Anthropic,
    Gemini,
    Mistral,
    OpenRouter,
    /// Any OpenAI-style address: Ollama, LM Studio, or a server the person runs or rents. A
    /// loopback address makes a local engine, any other a cloud engine.
    OpenAiCompatible,
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiEngineSpec {
    pub provider: AiProvider,
    /// Shown in the engine list; the provider's name when empty.
    pub label: String,
    pub model: String,
    /// Required for `OpenAiCompatible`, ignored for the others.
    pub address: Option<String>,
    /// The person's own key. Kept encrypted; the core never shows it again.
    pub key: Option<String>,
    /// The person confirmed that this plain-http network address is theirs.
    pub confirmed_plain_http: bool,
}

impl fmt::Debug for AiEngineSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AiEngineSpec")
            .field("provider", &self.provider)
            .field("label", &self.label)
            .field("model", &self.model)
            .field("address", &self.address)
            .field("key", &self.key.as_ref().map(|_| "<hidden>"))
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AiEngineStatus {
    Ready,
    /// The hosted engine has no Lazy account token, or the server said the person is signed out.
    SignedOut,
    /// The built-in engine has no model loaded.
    NeedsModel,
    Unavailable {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiEngineInfo {
    /// "hosted", "builtin" or an id the core made when the engine was added.
    pub id: String,
    pub label: String,
    pub class: AiEngineClass,
    pub model: String,
    /// None for the hosted and built-in engines.
    pub provider: Option<AiProvider>,
    pub address: Option<String>,
    pub has_key: bool,
    pub status: AiEngineStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiLocalServer {
    pub name: String,
    pub base: String,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiTaskEngine {
    pub task: String,
    pub engine_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AiItemKind {
    Mail,
    Event,
    Todo,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiItem {
    pub kind: AiItemKind,
    /// None for local calendars, subscriptions and local to-dos.
    pub account_id: Option<String>,
    /// Decrypted OpenPGP or S/MIME mail never goes to a hosted or cloud engine.
    pub decrypted: bool,
    pub title: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiTaskRequest {
    /// Short lowercase name, for the log: a letter, then letters, digits and underscores.
    pub name: String,
    pub instructions: String,
    pub items: Vec<AiItem>,
    /// A JSON Schema as text; the answer must validate against it.
    pub schema_json: Option<String>,
    /// Most bytes of item text sent.
    pub size_limit: u32,
    pub max_output_tokens: u32,
    /// None uses the engine chosen for this task name.
    pub engine_id: Option<String>,
}

/// What a request would do, before anything is sent.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AiPlan {
    pub plan_id: u64,
    pub engine_id: String,
    pub engine: String,
    pub model: String,
    pub class: AiEngineClass,
    pub items_sent: u32,
    pub items_dropped: u32,
    pub accounts: Vec<String>,
    pub input_tokens: u64,
    pub max_output_tokens: u64,
    /// The most the request can cost; None when the model has no known price (and always for a
    /// local engine, which costs nothing to ask).
    pub max_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AiAnswer {
    pub text: String,
    /// The validated answer, when the task had a schema.
    pub json: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
    /// The first answer failed the schema and the second passed.
    pub retried: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AiTestResult {
    pub ok: bool,
    /// The error's stable code when it failed.
    pub failure_code: Option<String>,
    pub failure: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
    pub millis: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AiAllowance {
    /// Millionths of a US dollar; None on the plan, which has no cap.
    pub remaining_microusd: Option<u64>,
    /// Unix seconds.
    pub resets_at: Option<u64>,
    /// Unix seconds of the answer this comes from.
    pub seen_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, uniffi::Record)]
pub struct AiLogItem {
    pub id: i64,
    /// Unix seconds.
    pub time: i64,
    /// "local", "hosted" or "cloud".
    pub class: String,
    pub engine: String,
    pub model: String,
    pub task: String,
    pub items: u32,
    pub accounts: Vec<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: Option<f64>,
    pub outcome: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AiMonthCost {
    pub month: String,
    pub local: f64,
    pub hosted: f64,
    pub cloud: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AiTier {
    Small,
    Medium,
    Large,
    Phone,
    Embedding,
    Vision,
}

impl From<Tier> for AiTier {
    fn from(t: Tier) -> Self {
        match t {
            Tier::Small => AiTier::Small,
            Tier::Medium => AiTier::Medium,
            Tier::Large => AiTier::Large,
            Tier::Phone => AiTier::Phone,
            Tier::Embedding => AiTier::Embedding,
            Tier::Vision => AiTier::Vision,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiHardware {
    /// Memory of a separate graphics card; None without one.
    pub gpu_total_bytes: Option<u64>,
    pub gpu_free_bytes: Option<u64>,
    /// The graphics chip shares main memory (Apple silicon).
    pub unified_memory: bool,
    pub ram_total_bytes: u64,
    pub ram_free_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiModelInfo {
    /// The catalogue id, or the file name of a model the person added.
    pub id: String,
    pub title: String,
    pub in_catalogue: bool,
    pub tier: Option<AiTier>,
    pub licence: String,
    pub bytes: u64,
    pub installed: bool,
    pub loaded: bool,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AiLoadedModel {
    pub label: String,
    pub context_tokens: u32,
    pub on_gpu: bool,
    /// A model that is not in the catalogue: its licence is the person's to follow.
    pub licence_is_theirs: bool,
}

/// What a request would cost and who would receive it, worked out without sending anything and
/// without keeping a plan.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AiEstimate {
    pub engine_id: String,
    pub engine: String,
    pub model: String,
    pub class: AiEngineClass,
    /// Who gets the text: the engine's name, which for a hosted request is Alazy's server and
    /// for a local one this computer. Show it with the class before the first hosted or cloud
    /// request.
    pub recipient: String,
    pub items_sent: u32,
    pub items_dropped: u32,
    pub accounts: Vec<String>,
    pub input_tokens: u64,
    pub max_output_tokens: u64,
    /// The most it can cost, retry included. None when the model has no known price (and for a
    /// local engine, which costs nothing).
    pub max_cost_usd: Option<f64>,
}
