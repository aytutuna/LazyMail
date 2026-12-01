//! AI engines for Alazy: one request shape, the account boundaries, schema-checked answers and
//! a log without text. The facade and the CLI call into this later.

mod anthropic;
#[cfg(feature = "llama")]
mod builtin;
mod catalogue;
mod download;
mod engine;
mod error;
#[cfg(feature = "fixture")]
mod fixture;
mod gemini;
mod hosted;
mod http;
mod local;
mod log;
mod memory;
mod openai;
mod prices;
mod prompt;
mod run;
mod task;
mod trim;

pub use anthropic::Anthropic;
#[cfg(feature = "llama")]
pub use builtin::{backend_report, usable_hardware, BackendReport, Builtin};
pub use catalogue::{
    by_id, for_tier, CatalogueModel, FileRole, ModelFile, CATALOGUE, LICENCES_CHECKED,
};
pub use download::{download, is_installed, Downloaded, Fetch, Progress};
pub use engine::{
    Allowance, Answer, Engine, EngineClass, EngineInfo, Message, Request, Role, TextSink, Usage,
};
pub use error::{Error, Result};
#[cfg(feature = "fixture")]
pub use fixture::Fixture;
pub use gemini::Gemini;
pub use hosted::{
    valid_task_name, Hosted, HostedError, HostedErrorBody, HostedRequest, HostedResponse,
    HOSTED_ADDRESS, HOSTED_MAX_BODY, HOSTED_MAX_OUTPUT_TOKENS, HOSTED_MODEL,
};
pub use http::Endpoint;
pub use local::{discover, discover_at, FoundServer};
pub use log::{month_of, AiLog, LogEntry, MemoryLog};
pub use memory::{
    background_allowed, context_that_fits, kv_bytes_per_token, plan_load, power_source, Gpu,
    Hardware, LoadPlan, PowerSource, Shortfall, Tier, MIN_CONTEXT,
};
pub use openai::{Flavor, OpenAiStyle};
pub use prices::{estimate, Estimate, ModelPrice, Price, PriceTable, PRICES_CHECKED};
pub use run::{execute, prepare, Prepared, TaskResult};
pub use task::{Item, ItemKind, Origin, Policy, Task};
pub use trim::mail_body;
