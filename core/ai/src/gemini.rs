use async_trait::async_trait;
use serde_json::{json, Value};

use crate::engine::{Answer, Engine, EngineClass, EngineInfo, Request, Role, TextSink, Usage};
use crate::error::{Error, Result};
use crate::http::{self, Endpoint};

pub struct Gemini {
    client: reqwest::Client,
    endpoint: Endpoint,
    key: String,
    model: String,
}

impl Gemini {
    pub fn new(key: &str, model: &str) -> Gemini {
        Gemini {
            client: http::client(),
            endpoint: Endpoint::cloud("https://generativelanguage.googleapis.com/v1beta", false)
                .expect("fixed address"),
            key: key.to_string(),
            model: model.to_string(),
        }
    }

    /// For tests that stand in for the provider; the core's integration tests use it too.
    #[doc(hidden)]
    pub fn with_endpoint(mut self, endpoint: Endpoint) -> Gemini {
        self.endpoint = endpoint;
        self
    }

    fn body(&self, request: &Request) -> Value {
        let contents: Vec<Value> = request
            .messages
            .iter()
            .map(|m| {
                let role = match m.role {
                    Role::User => "user",
                    Role::Assistant => "model",
                };
                json!({"role": role, "parts": [{"text": m.text}]})
            })
            .collect();
        let mut config = json!({
            "temperature": 0,
            "maxOutputTokens": request.max_output_tokens,
        });
        if let Some(schema) = &request.schema {
            config["responseMimeType"] = json!("application/json");
            config["responseJsonSchema"] = schema.clone();
        }
        json!({
            "systemInstruction": {"parts": [{"text": request.system}]},
            "contents": contents,
            "generationConfig": config,
        })
    }
}

fn usage_of(v: &Value) -> Option<Usage> {
    let meta = v.get("usageMetadata")?;
    let n = |k: &str| meta.get(k).and_then(Value::as_u64).unwrap_or(0);
    Some(Usage {
        input_tokens: n("promptTokenCount"),
        // Thinking tokens are billed as output.
        output_tokens: n("candidatesTokenCount") + n("thoughtsTokenCount"),
    })
}

fn refusal(v: &Value, wants_json: bool) -> Option<Error> {
    if let Some(reason) = v
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
    {
        return Some(Error::Refused(reason.to_string()));
    }
    match v
        .pointer("/candidates/0/finishReason")
        .and_then(Value::as_str)?
    {
        "MAX_TOKENS" if wants_json => Some(Error::CutOff),
        "SAFETY" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" | "RECITATION" | "IMAGE_SAFETY" => {
            Some(Error::Refused(
                v.pointer("/candidates/0/finishReason")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            ))
        }
        _ => None,
    }
}

fn text_of(v: &Value) -> String {
    v.pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter(|p| p.get("thought").and_then(Value::as_bool) != Some(true))
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default()
}

#[async_trait]
impl Engine for Gemini {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            class: EngineClass::Cloud,
            name: "Google Gemini".to_string(),
            model: self.model.clone(),
        }
    }

    async fn complete(&self, request: &Request, mut sink: Option<TextSink<'_>>) -> Result<Answer> {
        let wants_json = request.schema.is_some();
        let stream = sink.is_some() && !wants_json;
        let url = if stream {
            self.endpoint.url(&format!(
                "/models/{}:streamGenerateContent?alt=sse",
                self.model
            ))
        } else {
            self.endpoint
                .url(&format!("/models/{}:generateContent", self.model))
        };
        let post = self
            .client
            .post(url)
            .header("x-goog-api-key", &self.key)
            .json(&self.body(request));
        let response = http::send(post).await?;

        if !stream {
            let v: Value = response.json().await.map_err(http::json_error)?;
            if let Some(e) = refusal(&v, wants_json) {
                return Err(e);
            }
            let text = text_of(&v);
            http::emit(&mut sink, &text);
            return Ok(Answer {
                text,
                usage: usage_of(&v).unwrap_or_default(),
                allowance: None,
            });
        }

        let mut text = String::new();
        let mut usage = Usage::default();
        http::read_sse(response, |data| {
            let v: Value = serde_json::from_str(data)
                .map_err(|e| Error::BadResponse(format!("stream event: {e}")))?;
            if let Some(e) = refusal(&v, false) {
                return Err(e);
            }
            let piece = text_of(&v);
            if !piece.is_empty() {
                text.push_str(&piece);
                http::emit(&mut sink, &piece);
            }
            if let Some(u) = usage_of(&v) {
                usage = u;
            }
            Ok(())
        })
        .await?;
        Ok(Answer {
            text,
            usage,
            allowance: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::engine::Message;

    fn request(schema: Option<Value>) -> Request {
        Request {
            system: "Sort.".into(),
            messages: vec![Message {
                role: Role::User,
                text: "<item>x</item>".into(),
            }],
            schema,
            max_output_tokens: 300,
            task: "sort".into(),
        }
    }

    async fn engine(server: &MockServer) -> Gemini {
        Gemini::new("KEY", "gemini-test")
            .with_endpoint(Endpoint::cloud(&server.uri(), true).unwrap())
    }

    #[tokio::test]
    async fn json_answer_uses_the_schema_mode_and_key_header() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/models/gemini-test:generateContent"))
            .and(header("x-goog-api-key", "KEY"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "candidates": [{"content": {"parts": [{"text": "{\"a\":1}"}]}, "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": 12, "candidatesTokenCount": 5, "thoughtsTokenCount": 3}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let schema = json!({"type": "object"});
        let answer = engine(&server)
            .await
            .complete(&request(Some(schema.clone())), None)
            .await
            .unwrap();
        assert_eq!(answer.text, "{\"a\":1}");
        assert_eq!(
            answer.usage,
            Usage {
                input_tokens: 12,
                output_tokens: 8
            }
        );
        let sent: Value = server.received_requests().await.unwrap()[0]
            .body_json()
            .unwrap();
        assert_eq!(sent["generationConfig"]["responseJsonSchema"], schema);
        assert_eq!(
            sent["generationConfig"]["responseMimeType"],
            "application/json"
        );
        assert_eq!(sent["generationConfig"]["temperature"], 0);
        assert_eq!(sent["systemInstruction"]["parts"][0]["text"], "Sort.");
    }

    #[tokio::test]
    async fn a_blocked_prompt_is_a_refusal() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "promptFeedback": {"blockReason": "PROHIBITED_CONTENT"}
            })))
            .mount(&server)
            .await;
        let err = engine(&server)
            .await
            .complete(&request(None), None)
            .await
            .unwrap_err();
        assert_eq!(err, Error::Refused("PROHIBITED_CONTENT".into()));
    }

    #[tokio::test]
    async fn text_streams_through_the_sink() {
        let server = MockServer::start().await;
        let body = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hel\"}]}}]}\n\n\
                    data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"lo\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":4,\"candidatesTokenCount\":2}}\n\n";
        Mock::given(method("POST"))
            .and(path("/models/gemini-test:streamGenerateContent"))
            .and(query_param("alt", "sse"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
            .mount(&server)
            .await;
        let mut pieces: Vec<String> = Vec::new();
        let mut push = |s: &str| pieces.push(s.to_string());
        let answer = engine(&server)
            .await
            .complete(&request(None), Some(&mut push))
            .await
            .unwrap();
        assert_eq!(answer.text, "Hello");
        assert_eq!(pieces, vec!["Hel", "lo"]);
        assert_eq!(answer.usage.input_tokens, 4);
    }

    #[tokio::test]
    async fn a_cut_json_answer_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "candidates": [{"content": {"parts": [{"text": "{\"a\":"}]}, "finishReason": "MAX_TOKENS"}]
            })))
            .mount(&server)
            .await;
        let err = engine(&server)
            .await
            .complete(&request(Some(json!({"type": "object"}))), None)
            .await
            .unwrap_err();
        assert_eq!(err, Error::CutOff);
    }
}
