//! AI engines for Alazy: one request shape, the account boundaries, schema-checked answers and
//! a log without text. The facade and the CLI call into this later.

mod engine;
mod error;
mod log;
mod prices;
mod prompt;
mod run;
mod task;
mod trim;

pub use engine::{
    Allowance, Answer, Engine, EngineClass, EngineInfo, Message, Request, Role, TextSink, Usage,
};
pub use error::{Error, Result};
pub use log::{month_of, AiLog, LogEntry, MemoryLog};
pub use prices::{estimate, Estimate, ModelPrice, Price, PriceTable, PRICES_CHECKED};
pub use run::{execute, prepare, Prepared, TaskResult};
pub use task::{Item, ItemKind, Origin, Policy, Task};
pub use trim::mail_body;
