use async_trait::async_trait;
use serde_json::Value;

use crate::error::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineClass {
    /// A server on this computer.
    Local,
    /// Alazy's server, which forwards to Anthropic.
    Hosted,
    /// A provider the person brings a key for, or any other address.
    Cloud,
}

impl EngineClass {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineClass::Local => "local",
            EngineClass::Hosted => "hosted",
            EngineClass::Cloud => "cloud",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineInfo {
    pub class: EngineClass,
    pub name: String,
    pub model: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Message {
    pub role: Role,
    pub text: String,
}

/// What an engine is asked, after the filter and the trimming. Always ends with a user turn.
#[derive(Debug, Clone)]
pub struct Request {
    pub system: String,
    pub messages: Vec<Message>,
    pub schema: Option<Value>,
    pub max_output_tokens: u32,
    /// The task's name; only the hosted server reads it, for its own counts.
    pub task: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl Usage {
    pub fn add(&mut self, other: Usage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
    }
}

/// What is left of the free monthly allowance, as the hosted server reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Allowance {
    /// Millionths of a US dollar; None on the plan, which has no cap.
    pub remaining_microusd: Option<u64>,
    /// Unix seconds when the allowance is renewed.
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Answer {
    pub text: String,
    pub usage: Usage,
    pub allowance: Option<Allowance>,
}

pub type TextSink<'a> = &'a mut (dyn FnMut(&str) + Send);

/// One way of getting an answer. An engine never hands a request to another engine: when it is
/// down or refuses, the caller gets the error and the person decides what to do.
#[async_trait]
pub trait Engine: Send + Sync {
    fn info(&self) -> EngineInfo;

    /// With a schema the answer comes back whole. Without one, `sink` gets the text as it
    /// arrives, where the engine can stream it.
    async fn complete(&self, request: &Request, sink: Option<TextSink<'_>>) -> Result<Answer>;
}
