//! AI engines for Alazy: one request shape, the account boundaries, schema-checked answers and
//! a log without text. The facade and the CLI call into this later.

mod anthropic;
mod engine;
mod error;
mod gemini;
mod hosted;
mod http;
mod local;
mod log;
mod openai;
mod prices;
mod prompt;
mod run;
mod task;
mod trim;

pub use anthropic::Anthropic;
pub use engine::{
    Allowance, Answer, Engine, EngineClass, EngineInfo, Message, Request, Role, TextSink, Usage,
};
pub use error::{Error, Result};
pub use gemini::Gemini;
pub use hosted::{
    Hosted, HostedError, HostedErrorBody, HostedRequest, HostedResponse, HOSTED_ADDRESS,
    HOSTED_MODEL,
};
pub use http::Endpoint;
pub use local::{discover, discover_at, FoundServer};
pub use log::{month_of, AiLog, LogEntry, MemoryLog};
pub use openai::{Flavor, OpenAiStyle};
pub use prices::{estimate, Estimate, ModelPrice, Price, PriceTable, PRICES_CHECKED};
pub use run::{execute, prepare, Prepared, TaskResult};
pub use task::{Item, ItemKind, Origin, Policy, Task};
pub use trim::mail_body;
