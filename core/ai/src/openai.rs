use async_trait::async_trait;
use serde_json::{json, Value};

use crate::engine::{Answer, Engine, EngineClass, EngineInfo, Request, Role, TextSink, Usage};
use crate::error::{Error, Result};
use crate::http::{self, Endpoint};

/// Servers that speak OpenAI's chat completions: OpenAI itself, Mistral, OpenRouter, Ollama,
/// LM Studio and anything else that copies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    OpenAi,
    Mistral,
    OpenRouter,
    Other,
}

pub struct OpenAiStyle {
    client: reqwest::Client,
    endpoint: Endpoint,
    class: EngineClass,
    flavor: Flavor,
    name: String,
    model: String,
    key: Option<String>,
}

impl OpenAiStyle {
    pub fn openai(key: &str, model: &str) -> OpenAiStyle {
        Self::provider(
            "OpenAI",
            "https://api.openai.com/v1",
            Flavor::OpenAi,
            key,
            model,
        )
    }

    pub fn mistral(key: &str, model: &str) -> OpenAiStyle {
        Self::provider(
            "Mistral",
            "https://api.mistral.ai/v1",
            Flavor::Mistral,
            key,
            model,
        )
    }

    pub fn openrouter(key: &str, model: &str) -> OpenAiStyle {
        Self::provider(
            "OpenRouter",
            "https://openrouter.ai/api/v1",
            Flavor::OpenRouter,
            key,
            model,
        )
    }

    fn provider(name: &str, base: &str, flavor: Flavor, key: &str, model: &str) -> OpenAiStyle {
        OpenAiStyle {
            client: http::client(),
            endpoint: Endpoint::cloud(base, false).expect("fixed https address"),
            class: EngineClass::Cloud,
            flavor,
            name: name.to_string(),
            model: model.to_string(),
            key: Some(key.to_string()),
        }
    }

    /// A server at 127.0.0.1 or ::1, such as Ollama or LM Studio.
    pub fn local(name: &str, base: &str, model: &str) -> Result<OpenAiStyle> {
        Ok(OpenAiStyle {
            client: http::client(),
            endpoint: Endpoint::local(base)?,
            class: EngineClass::Local,
            flavor: Flavor::Other,
            name: name.to_string(),
            model: model.to_string(),
            key: None,
        })
    }

    /// Any OpenAI-compatible address: a loopback address is a local server, every other one a
    /// cloud engine that needs https or a confirmed network address.
    pub fn at_address(
        name: &str,
        base: &str,
        key: Option<&str>,
        model: &str,
        confirmed_plain_http: bool,
    ) -> Result<OpenAiStyle> {
        let (endpoint, class) = Endpoint::classify(base, confirmed_plain_http)?;
        Ok(OpenAiStyle {
            client: http::client(),
            endpoint,
            class,
            flavor: Flavor::Other,
            name: name.to_string(),
            model: model.to_string(),
            key: key.map(str::to_string),
        })
    }

    /// For tests that stand in for the provider; the core's integration tests use it too.
    #[doc(hidden)]
    pub fn with_endpoint(mut self, endpoint: Endpoint) -> OpenAiStyle {
        self.endpoint = endpoint;
        self
    }

    /// For a provider's address when it is not the usual one, such as an OpenRouter proxy.
    pub fn with_flavor(mut self, flavor: Flavor) -> OpenAiStyle {
        self.flavor = flavor;
        self
    }

    fn body(&self, request: &Request, stream: bool) -> Value {
        let mut messages = vec![json!({"role": "system", "content": request.system})];
        messages.extend(request.messages.iter().map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            json!({"role": role, "content": m.text})
        }));
        let mut body = json!({"model": self.model, "messages": messages});
        // OpenAI's newer models refuse max_tokens, and refuse a temperature other than their own.
        let limit = if self.flavor == Flavor::OpenAi {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        body[limit] = json!(request.max_output_tokens);
        if self.flavor != Flavor::OpenAi {
            body["temperature"] = json!(0);
        }
        if let Some(schema) = &request.schema {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": {"name": "answer", "schema": schema, "strict": false}
            });
        }
        if stream {
            body["stream"] = json!(true);
            body["stream_options"] = json!({"include_usage": true});
        }
        body
    }

    fn post(&self, body: &Value) -> reqwest::RequestBuilder {
        let mut request = self
            .client
            .post(self.endpoint.url("/chat/completions"))
            .json(body);
        if let Some(key) = &self.key {
            request = request.bearer_auth(key);
        }
        request
    }
}

fn usage_of(v: &Value) -> Usage {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    Usage {
        input_tokens: n("prompt_tokens"),
        output_tokens: n("completion_tokens"),
    }
}

fn finish_error(reason: &str, wants_json: bool) -> Option<Error> {
    match reason {
        "content_filter" => Some(Error::Refused("content filter".into())),
        "length" if wants_json => Some(Error::CutOff),
        _ => None,
    }
}

#[async_trait]
impl Engine for OpenAiStyle {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            class: self.class,
            name: self.name.clone(),
            model: self.model.clone(),
        }
    }

    async fn complete(&self, request: &Request, mut sink: Option<TextSink<'_>>) -> Result<Answer> {
        let wants_json = request.schema.is_some();
        if sink.is_none() || wants_json {
            let response = http::send(self.post(&self.body(request, false))).await?;
            let v: Value = response.json().await.map_err(http::json_error)?;
            let choice = v
                .pointer("/choices/0")
                .ok_or_else(|| Error::BadResponse("no choices".into()))?;
            if let Some(refusal) = choice.pointer("/message/refusal").and_then(Value::as_str) {
                return Err(Error::Refused(refusal.to_string()));
            }
            if let Some(e) = choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .and_then(|r| finish_error(r, wants_json))
            {
                return Err(e);
            }
            let text = choice
                .pointer("/message/content")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::BadResponse("no message content".into()))?;
            http::emit(&mut sink, text);
            return Ok(Answer {
                text: text.to_string(),
                usage: v.get("usage").map(usage_of).unwrap_or_default(),
                allowance: None,
            });
        }

        let response = http::send(self.post(&self.body(request, true))).await?;
        let mut text = String::new();
        let mut usage = Usage::default();
        let mut failure = None;
        http::read_sse(response, |data| {
            if data.trim() == "[DONE]" {
                return Ok(());
            }
            let v: Value = serde_json::from_str(data)
                .map_err(|e| Error::BadResponse(format!("stream event: {e}")))?;
            if let Some(e) = v.get("error") {
                return Err(Error::Api {
                    status: 0,
                    message: e
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("stream error")
                        .to_string(),
                });
            }
            if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
                usage = usage_of(u);
            }
            let Some(choice) = v.pointer("/choices/0") else {
                return Ok(());
            };
            if let Some(refusal) = choice.pointer("/delta/refusal").and_then(Value::as_str) {
                failure = Some(Error::Refused(refusal.to_string()));
            }
            if let Some(piece) = choice.pointer("/delta/content").and_then(Value::as_str) {
                text.push_str(piece);
                http::emit(&mut sink, piece);
            }
            if let Some(e) = choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .and_then(|r| finish_error(r, false))
            {
                failure = Some(e);
            }
            Ok(())
        })
        .await?;
        match failure {
            Some(e) => Err(e),
            None => Ok(Answer {
                text,
                usage,
                allowance: None,
            }),
        }
    }
}

#[cfg(test)]
mod tests;
