use async_trait::async_trait;
use serde_json::{json, Value};

use crate::engine::{Answer, Engine, EngineClass, EngineInfo, Request, Role, TextSink, Usage};
use crate::error::{Error, Result};
use crate::http::{self, Endpoint};

/// The API version these request shapes come from. From this version on, any temperature, top_p
/// or top_k is a 400 on every model, so none is ever sent.
const API_VERSION: &str = "2026-10-21";

/// The person's own Anthropic key.
pub struct Anthropic {
    client: reqwest::Client,
    endpoint: Endpoint,
    key: String,
    model: String,
}

impl Anthropic {
    pub fn new(key: &str, model: &str) -> Anthropic {
        Anthropic {
            client: http::client(),
            endpoint: Endpoint::cloud("https://api.anthropic.com", false).expect("fixed address"),
            key: key.to_string(),
            model: model.to_string(),
        }
    }

    /// For tests that stand in for the provider; the core's integration tests use it too.
    #[doc(hidden)]
    pub fn with_endpoint(mut self, endpoint: Endpoint) -> Anthropic {
        self.endpoint = endpoint;
        self
    }
}

/// How a model is told to keep its thinking from spending the output limit on sorting and
/// extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Thinking {
    /// `thinking: {type: "disabled"}`, valid at effort high or below; no effort is sent.
    Disabled,
    /// Disabled is a 400 on these.
    BetweenTools,
    /// Thinking cannot be turned off, so the effort goes down instead.
    LowEffort,
    /// Older or unknown models: nothing is sent.
    Untouched,
}

/// Matches the id exactly, or with a date suffix such as `-20261001`, so that `claude-opus-5` is
/// not `claude-opus-5-5`.
fn thinking_for(model: &str) -> Thinking {
    let base = match model.rsplit_once('-') {
        Some((head, tail)) if tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => model,
    };
    match base {
        "claude-haiku-5-5" | "claude-opus-5" | "claude-sonnet-5" => Thinking::Disabled,
        "claude-sonnet-5-5" => Thinking::BetweenTools,
        "claude-opus-5-5" => Thinking::LowEffort,
        b if b.starts_with("claude-fable-5") => Thinking::LowEffort,
        _ => Thinking::Untouched,
    }
}

/// The body of a Messages request, shared with nothing else: Alazy's server builds its own.
pub(crate) fn messages_body(model: &str, request: &Request, stream: bool) -> Value {
    let messages: Vec<Value> = request
        .messages
        .iter()
        .map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            json!({"role": role, "content": m.text})
        })
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": request.max_output_tokens,
        "system": request.system,
        "messages": messages,
    });
    let mut output_config = json!({});
    match thinking_for(model) {
        Thinking::Disabled => body["thinking"] = json!({"type": "disabled"}),
        Thinking::BetweenTools => body["thinking"] = json!({"type": "between_tools"}),
        Thinking::LowEffort => output_config["effort"] = json!("low"),
        Thinking::Untouched => {}
    }
    if let Some(schema) = &request.schema {
        output_config["format"] = json!({"type": "json_schema", "schema": schema});
    }
    if output_config.as_object().is_some_and(|o| !o.is_empty()) {
        body["output_config"] = output_config;
    }
    if stream {
        body["stream"] = json!(true);
    }
    body
}

/// A refusal is a normal 200 with stop_reason "refusal".
fn stop_error(stop_reason: &str, details: Option<&Value>, wants_json: bool) -> Option<Error> {
    match stop_reason {
        "refusal" => {
            let category = details
                .and_then(|d| d.get("category"))
                .and_then(Value::as_str)
                .unwrap_or("unspecified");
            Some(Error::Refused(category.to_string()))
        }
        "max_tokens" if wants_json => Some(Error::CutOff),
        _ => None,
    }
}

#[async_trait]
impl Engine for Anthropic {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            class: EngineClass::Cloud,
            name: "Anthropic".to_string(),
            model: self.model.clone(),
        }
    }

    async fn complete(&self, request: &Request, mut sink: Option<TextSink<'_>>) -> Result<Answer> {
        let wants_json = request.schema.is_some();
        let stream = sink.is_some() && !wants_json;
        let post = self
            .client
            .post(self.endpoint.url("/v1/messages"))
            .header("x-api-key", &self.key)
            .header("anthropic-version", API_VERSION)
            .json(&messages_body(&self.model, request, stream));
        let response = http::send(post).await?;

        if !stream {
            let v: Value = response.json().await.map_err(http::json_error)?;
            if let Some(e) = v
                .get("stop_reason")
                .and_then(Value::as_str)
                .and_then(|r| stop_error(r, v.get("stop_details"), wants_json))
            {
                return Err(e);
            }
            // A reply can start with thinking blocks, so read the blocks by type.
            let text: String = v
                .get("content")
                .and_then(Value::as_array)
                .ok_or_else(|| Error::BadResponse("no content".into()))?
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect();
            // Thinking can use the whole limit and leave nothing to read.
            if text.is_empty() && v.get("stop_reason").and_then(Value::as_str) == Some("max_tokens")
            {
                return Err(Error::CutOff);
            }
            http::emit(&mut sink, &text);
            return Ok(Answer {
                text,
                usage: usage_of(v.get("usage")),
                allowance: None,
            });
        }

        let mut text = String::new();
        let mut usage = Usage::default();
        let mut failure = None;
        let mut hit_limit = false;
        http::read_sse(response, |data| {
            let v: Value = serde_json::from_str(data)
                .map_err(|e| Error::BadResponse(format!("stream event: {e}")))?;
            match v.get("type").and_then(Value::as_str) {
                Some("message_start") => {
                    usage.input_tokens = usage_of(v.pointer("/message/usage")).input_tokens;
                }
                Some("content_block_delta") => {
                    if v.pointer("/delta/type").and_then(Value::as_str) == Some("text_delta") {
                        if let Some(piece) = v.pointer("/delta/text").and_then(Value::as_str) {
                            text.push_str(piece);
                            http::emit(&mut sink, piece);
                        }
                    }
                }
                Some("message_delta") => {
                    usage.output_tokens = usage_of(v.get("usage")).output_tokens;
                    hit_limit = v.pointer("/delta/stop_reason").and_then(Value::as_str)
                        == Some("max_tokens");
                    if let Some(e) = v
                        .pointer("/delta/stop_reason")
                        .and_then(Value::as_str)
                        .and_then(|r| stop_error(r, v.pointer("/delta/stop_details"), false))
                    {
                        failure = Some(e);
                    }
                }
                Some("error") => {
                    let message = v
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("stream error");
                    return Err(Error::EngineDown(message.to_string()));
                }
                _ => {}
            }
            Ok(())
        })
        .await?;
        match failure {
            Some(e) => Err(e),
            None if hit_limit && text.is_empty() => Err(Error::CutOff),
            None => Ok(Answer {
                text,
                usage,
                allowance: None,
            }),
        }
    }
}

fn usage_of(v: Option<&Value>) -> Usage {
    let n = |k: &str| {
        v.and_then(|v| v.get(k))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    Usage {
        input_tokens: n("input_tokens"),
        output_tokens: n("output_tokens"),
    }
}

#[cfg(test)]
mod tests;
