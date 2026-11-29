//! The client for Alazy's server at https://alazy.ai/api and the contract it must keep. The
//! server forwards each request to Anthropic (claude-haiku-5-5) with zero data retention and
//! stores nothing but token counts per account. It is not built yet; these types are the
//! agreement it is built against.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::{
    Allowance, Answer, Engine, EngineClass, EngineInfo, Message, Request, TextSink, Usage,
};
use crate::error::{Error, Result};
use crate::http::{self, Endpoint};

pub const HOSTED_MODEL: &str = "claude-haiku-5-5";
pub const HOSTED_ADDRESS: &str = "https://alazy.ai/api";
/// The server's own limits; a request outside them is refused here, before it is sent.
pub const HOSTED_MAX_OUTPUT_TOKENS: u32 = 8192;
/// The largest request body the hosted server takes.
pub const HOSTED_MAX_BODY: usize = 256 * 1024;
pub const HOSTED_MAX_TASK_NAME: usize = 32;

/// Task names are a lowercase letter, then lowercase letters, digits and underscores.
pub fn valid_task_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= HOSTED_MAX_TASK_NAME
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// POST {address}/ai/complete with `Authorization: Bearer <account token>`.
///
/// The server picks the model and sampling itself and answers with `HostedResponse`. A request
/// with a schema must come back as JSON in `text`, already enforced by Anthropic's structured
/// output; the client checks it again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostedRequest {
    /// For the server's per-task counts, never for anything else.
    pub task: String,
    pub system: String,
    pub messages: Vec<Message>,
    pub schema: Option<Value>,
    pub max_output_tokens: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostedResponse {
    pub text: String,
    pub usage: Usage,
    pub allowance: Allowance,
}

/// The body of every non-200 answer.
///
/// Status and code pairs: 400 `bad_request` (`message` is a fixed reason that never repeats the
/// input), 401 `signed_out`, 402 `allowance_used`, 403 `plan_required`, 422 `refused`
/// (Anthropic's safeguards declined; `message` carries the category), 422 `cut_off` (the answer
/// hit `max_output_tokens`), 413 `too_large` (the body is over `HOSTED_MAX_BODY`), 429
/// `rate_limited`, and any 5xx for an engine that is down.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostedError {
    pub error: HostedErrorBody,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostedErrorBody {
    pub code: String,
    pub message: String,
}

pub struct Hosted {
    client: reqwest::Client,
    endpoint: Endpoint,
    token: String,
}

impl Hosted {
    /// `token` is the signed-in Alazy account's token; refreshing it is the caller's job.
    pub fn new(token: &str) -> Hosted {
        Hosted {
            client: http::client(),
            endpoint: Endpoint::cloud(HOSTED_ADDRESS, false).expect("fixed address"),
            token: token.to_string(),
        }
    }

    /// For tests that stand in for the provider; the core's integration tests use it too.
    #[doc(hidden)]
    pub fn with_endpoint(mut self, endpoint: Endpoint) -> Hosted {
        self.endpoint = endpoint;
        self
    }
}

fn typed_error(status: u16, body: &str) -> Error {
    let parsed = serde_json::from_str::<HostedError>(body).ok();
    match parsed.as_ref().map(|e| e.error.code.as_str()) {
        Some("signed_out") => Error::SignedOut,
        Some("allowance_used") => Error::AllowanceUsed,
        Some("plan_required") => Error::PlanRequired,
        Some("refused") => Error::Refused(parsed.map(|e| e.error.message).unwrap_or_default()),
        Some("rate_limited") => Error::RateLimited,
        Some("too_large") => Error::BadRequest(parsed.map(|e| e.error.message).unwrap_or_default()),
        Some("cut_off") => Error::CutOff,
        Some("bad_request") => {
            Error::BadRequest(parsed.map(|e| e.error.message).unwrap_or_default())
        }
        _ => match status {
            401 => Error::SignedOut,
            402 => Error::AllowanceUsed,
            403 => Error::PlanRequired,
            _ => http::status_error(status, body),
        },
    }
}

#[async_trait]
impl Engine for Hosted {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            class: EngineClass::Hosted,
            name: "Alazy".to_string(),
            model: HOSTED_MODEL.to_string(),
        }
    }

    /// The server answers whole; a sink gets the text in one piece.
    // TODO: stream hosted answers once the server's stream format is decided.
    async fn complete(&self, request: &Request, mut sink: Option<TextSink<'_>>) -> Result<Answer> {
        if !valid_task_name(&request.task) {
            return Err(Error::BadRequest(
                "the task name is not a short lowercase name".into(),
            ));
        }
        if request.max_output_tokens == 0 || request.max_output_tokens > HOSTED_MAX_OUTPUT_TOKENS {
            return Err(Error::BadRequest(format!(
                "max_output_tokens must be 1 to {HOSTED_MAX_OUTPUT_TOKENS}"
            )));
        }
        let body = HostedRequest {
            task: request.task.clone(),
            system: request.system.clone(),
            messages: request.messages.clone(),
            schema: request.schema.clone(),
            max_output_tokens: request.max_output_tokens,
        };
        // The server refuses a bigger body after the person has confirmed the cost.
        if serde_json::to_vec(&body).is_ok_and(|b| b.len() > HOSTED_MAX_BODY) {
            return Err(Error::BadRequest("the request is too large".into()));
        }
        let response = self
            .client
            .post(self.endpoint.url("/ai/complete"))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .map_err(|e| Error::EngineDown(e.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            return Err(typed_error(status.as_u16(), &text));
        }
        let answer: HostedResponse = response.json().await.map_err(http::json_error)?;
        http::emit(&mut sink, &answer.text);
        Ok(Answer {
            text: answer.text,
            usage: answer.usage,
            allowance: Some(answer.allowance),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::engine::Role;

    fn request() -> Request {
        Request {
            system: "Sort.".into(),
            messages: vec![Message {
                role: Role::User,
                text: "hello".into(),
            }],
            schema: Some(json!({"type": "object"})),
            max_output_tokens: 200,
            task: "sort".into(),
        }
    }

    async fn hosted(server: &MockServer) -> Hosted {
        Hosted::new("TOKEN").with_endpoint(Endpoint::cloud(&server.uri(), true).unwrap())
    }

    async fn failing(status: u16, body: Value) -> Error {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        hosted(&server)
            .await
            .complete(&request(), None)
            .await
            .unwrap_err()
    }

    fn err_body(code: &str) -> Value {
        json!({"error": {"code": code, "message": "m"}})
    }

    #[tokio::test]
    async fn answer_carries_token_counts_and_the_remaining_allowance() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/ai/complete"))
            .and(header("authorization", "Bearer TOKEN"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "text": "{\"a\":1}",
                "usage": {"input_tokens": 700, "output_tokens": 20},
                "allowance": {"remaining_microusd": 312000, "resets_at": 1796000000}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let answer = hosted(&server)
            .await
            .complete(&request(), None)
            .await
            .unwrap();
        assert_eq!(answer.text, "{\"a\":1}");
        assert_eq!(answer.usage.input_tokens, 700);
        let allowance = answer.allowance.unwrap();
        assert_eq!(allowance.remaining_microusd, Some(312_000));
        let sent: HostedRequest =
            serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
        assert_eq!(sent.task, "sort");
        assert_eq!(sent.schema, Some(json!({"type": "object"})));
    }

    #[tokio::test]
    async fn a_body_the_server_would_refuse_is_not_sent() {
        let server = MockServer::start().await;
        let mut big = request();
        big.messages[0].text = "x".repeat(HOSTED_MAX_BODY);
        let err = hosted(&server)
            .await
            .complete(&big, None)
            .await
            .unwrap_err();
        assert!(matches!(err, Error::BadRequest(_)));
        assert!(server.received_requests().await.unwrap().is_empty());
        let err = failing(413, err_body("too_large")).await;
        assert!(matches!(err, Error::BadRequest(_)));
    }

    #[tokio::test]
    async fn the_plan_has_no_cap_to_report() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "text": "hi",
                "usage": {"input_tokens": 1, "output_tokens": 1},
                "allowance": {"remaining_microusd": null, "resets_at": null}
            })))
            .mount(&server)
            .await;
        let answer = hosted(&server)
            .await
            .complete(&request(), None)
            .await
            .unwrap();
        assert_eq!(answer.allowance.unwrap().remaining_microusd, None);
    }

    #[tokio::test]
    async fn typed_errors_for_signed_out_used_up_and_plan_needed() {
        assert_eq!(failing(401, err_body("signed_out")).await, Error::SignedOut);
        assert_eq!(
            failing(402, err_body("allowance_used")).await,
            Error::AllowanceUsed
        );
        assert_eq!(
            failing(403, err_body("plan_required")).await,
            Error::PlanRequired
        );
        assert_eq!(
            failing(429, err_body("rate_limited")).await,
            Error::RateLimited
        );
        assert_eq!(
            failing(
                422,
                json!({"error": {"code": "refused", "message": "cyber"}})
            )
            .await,
            Error::Refused("cyber".into())
        );
    }

    #[tokio::test]
    async fn cut_off_and_bad_request_have_their_own_errors() {
        assert_eq!(failing(422, err_body("cut_off")).await, Error::CutOff);
        assert_eq!(
            failing(
                400,
                json!({"error": {"code": "bad_request", "message": "why"}})
            )
            .await,
            Error::BadRequest("why".into())
        );
    }

    #[tokio::test]
    async fn requests_the_server_would_refuse_are_not_sent() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let engine = hosted(&server).await;
        for task in ["Sort", "1sort", "", "sort-it", &"a".repeat(33)] {
            let mut r = request();
            r.task = task.to_string();
            assert!(
                matches!(engine.complete(&r, None).await, Err(Error::BadRequest(_))),
                "{task}"
            );
        }
        for tokens in [0, 8193] {
            let mut r = request();
            r.max_output_tokens = tokens;
            assert!(matches!(
                engine.complete(&r, None).await,
                Err(Error::BadRequest(_))
            ));
        }
    }

    #[test]
    fn task_names_at_the_limits() {
        assert!(valid_task_name("a"));
        assert!(valid_task_name(&format!("a{}", "_".repeat(31))));
        assert!(!valid_task_name("é"));
    }

    #[tokio::test]
    async fn the_status_decides_when_the_body_is_not_ours() {
        assert_eq!(failing(401, json!({})).await, Error::SignedOut);
        assert!(matches!(
            failing(502, json!({})).await,
            Error::EngineDown(_)
        ));
    }

    #[tokio::test]
    async fn an_unreachable_server_is_a_down_engine() {
        let engine = Hosted::new("TOKEN")
            .with_endpoint(Endpoint::cloud(&crate::http::dead_address(), true).unwrap());
        let err = engine.complete(&request(), None).await.unwrap_err();
        assert!(matches!(err, Error::EngineDown(_)));
    }

    #[tokio::test]
    async fn local_calendars_and_unallowed_accounts_stay_off_the_wire() {
        use crate::log::MemoryLog;
        use crate::prices::PriceTable;
        use crate::task::{Item, ItemKind, Origin, Policy, Task};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "text": "done",
                "usage": {"input_tokens": 100, "output_tokens": 2},
                "allowance": {"remaining_microusd": 5, "resets_at": null}
            })))
            .mount(&server)
            .await;
        let item = |kind, origin, text: &str| Item {
            kind,
            origin,
            decrypted: false,
            title: "t".into(),
            text: text.into(),
        };
        let task = Task {
            name: "briefing".into(),
            instructions: "Brief me.".into(),
            items: vec![
                item(ItemKind::Mail, Origin::Account("work".into()), "WORKMAIL"),
                item(ItemKind::Mail, Origin::Account("home".into()), "HOMEMAIL"),
                item(ItemKind::Event, Origin::Local, "LOCALEVENT"),
                item(ItemKind::Todo, Origin::Local, "LOCALTODO"),
            ],
            schema: None,
            size_limit: 10_000,
            max_output_tokens: 100,
        };
        let policy = Policy {
            cloud_accounts: ["work".to_string()].into(),
            cloud_local_items: false,
        };
        let engine = hosted(&server).await;
        let prices = PriceTable::builtin();
        let prepared = crate::run::prepare(&engine, &task, &policy, &prices).unwrap();
        let log = MemoryLog::default();
        crate::run::execute(&engine, &prepared, &prices, &log, None)
            .await
            .unwrap();
        let wire =
            String::from_utf8(server.received_requests().await.unwrap()[0].body.clone()).unwrap();
        assert!(wire.contains("WORKMAIL"));
        for secret in ["HOMEMAIL", "LOCALEVENT", "LOCALTODO"] {
            assert!(!wire.contains(secret), "{secret} was sent");
        }
        let entry = &log.entries()[0];
        assert_eq!((entry.items, entry.tokens_in), (1, 100));
        assert_eq!(entry.model, HOSTED_MODEL);
    }

    #[tokio::test]
    async fn the_sink_gets_the_whole_text() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "text": "whole",
                "usage": {"input_tokens": 1, "output_tokens": 1},
                "allowance": {"remaining_microusd": 1, "resets_at": null}
            })))
            .mount(&server)
            .await;
        let mut got = Vec::new();
        let mut push = |s: &str| got.push(s.to_string());
        let mut r = request();
        r.schema = None;
        hosted(&server)
            .await
            .complete(&r, Some(&mut push))
            .await
            .unwrap();
        assert_eq!(got, vec!["whole"]);
    }
}
