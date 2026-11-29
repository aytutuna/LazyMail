use wiremock::matchers::{header, method, path};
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

fn engine(server: &MockServer, model: &str) -> Anthropic {
    Anthropic::new("KEY", model).with_endpoint(Endpoint::cloud(&server.uri(), true).unwrap())
}

async fn sent(server: &MockServer) -> Value {
    server.received_requests().await.unwrap()[0]
        .body_json()
        .unwrap()
}

fn text_reply(text: &str, stop: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "content": [{"type": "text", "text": text}],
        "stop_reason": stop,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    }))
}

#[tokio::test]
async fn haiku_5_5_request_has_the_documented_shape_and_no_sampling() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", "KEY"))
        .and(header("anthropic-version", "2026-10-21"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": [
                {"type": "thinking", "thinking": "", "signature": "s"},
                {"type": "text", "text": "{\"a\":1}"}
            ],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 50, "output_tokens": 9}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let schema = json!({"type": "object"});
    let answer = engine(&server, "claude-haiku-5-5")
        .complete(&request(Some(schema.clone())), None)
        .await
        .unwrap();
    assert_eq!(answer.text, "{\"a\":1}");
    assert_eq!(
        answer.usage,
        Usage {
            input_tokens: 50,
            output_tokens: 9
        }
    );
    let body = sent(&server).await;
    assert_eq!(body["model"], "claude-haiku-5-5");
    assert_eq!(body["thinking"], json!({"type": "disabled"}));
    assert_eq!(
        body["output_config"]["format"],
        json!({"type": "json_schema", "schema": schema})
    );
    assert_eq!(body["system"], "Sort.");
    assert_eq!(
        body["messages"].as_array().unwrap().last().unwrap()["role"],
        "user"
    );
    for banned in [
        "temperature",
        "top_p",
        "top_k",
        "budget_tokens",
        "fallbacks",
    ] {
        assert!(!body.to_string().contains(banned), "{banned} sent");
    }
}

async fn body_for(model: &str, schema: Option<Value>) -> Value {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(text_reply("ok", "end_turn"))
        .mount(&server)
        .await;
    engine(&server, model)
        .complete(&request(schema), None)
        .await
        .unwrap();
    sent(&server).await
}

#[tokio::test]
async fn thinking_is_set_per_model() {
    for model in [
        "claude-haiku-5-5",
        "claude-haiku-5-5-20261001",
        "claude-opus-5",
        "claude-sonnet-5",
        "claude-sonnet-5-20261001",
    ] {
        let body = body_for(model, None).await;
        assert_eq!(body["thinking"], json!({"type": "disabled"}), "{model}");
        assert!(body.get("output_config").is_none(), "{model}");
    }
    let body = body_for("claude-sonnet-5-5", None).await;
    assert_eq!(body["thinking"], json!({"type": "between_tools"}));
    assert!(body.get("output_config").is_none());
}

#[tokio::test]
async fn models_that_keep_thinking_on_get_low_effort_instead() {
    for model in [
        "claude-opus-5-5",
        "claude-opus-5-5-20261001",
        "claude-fable-5",
        "claude-fable-5-1",
    ] {
        let body = body_for(model, None).await;
        assert!(body.get("thinking").is_none(), "{model}");
        assert_eq!(body["output_config"], json!({"effort": "low"}), "{model}");
    }
}

#[tokio::test]
async fn effort_and_schema_share_one_output_config() {
    let schema = json!({"type": "object"});
    let body = body_for("claude-opus-5-5", Some(schema.clone())).await;
    assert_eq!(body["output_config"]["effort"], "low");
    assert_eq!(body["output_config"]["format"]["schema"], schema);
    let body = body_for("claude-haiku-5-5", Some(schema)).await;
    assert!(body["output_config"].get("effort").is_none());
}

#[tokio::test]
async fn older_and_unknown_models_get_no_thinking_field() {
    for model in [
        "claude-haiku-4-5",
        "claude-haiku-4-5-20251001",
        "claude-future-9",
        "claude-opus-5-6",
    ] {
        let body = body_for(model, None).await;
        assert!(body.get("thinking").is_none(), "{model}");
        assert!(body.get("output_config").is_none(), "{model}");
    }
}

#[tokio::test]
async fn a_refusal_stop_reason_is_a_typed_error_with_its_category() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": [],
            "stop_reason": "refusal",
            "stop_details": {"category": "cyber"},
            "usage": {"input_tokens": 5, "output_tokens": 0}
        })))
        .mount(&server)
        .await;
    let err = engine(&server, "claude-haiku-5-5")
        .complete(&request(None), None)
        .await
        .unwrap_err();
    assert_eq!(err, Error::Refused("cyber".into()));
}

#[tokio::test]
async fn a_json_answer_cut_at_max_tokens_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(text_reply("{\"a\":", "max_tokens"))
        .mount(&server)
        .await;
    let err = engine(&server, "claude-haiku-5-5")
        .complete(&request(Some(json!({"type": "object"}))), None)
        .await
        .unwrap_err();
    assert_eq!(err, Error::CutOff);
}

#[tokio::test]
async fn a_wrong_key_and_a_down_server_are_typed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"error": {"message": "invalid"}})),
        )
        .mount(&server)
        .await;
    let e = engine(&server, "claude-haiku-5-5");
    assert_eq!(
        e.complete(&request(None), None).await.unwrap_err(),
        Error::BadKey
    );
    let down = Anthropic::new("KEY", "claude-haiku-5-5")
        .with_endpoint(Endpoint::cloud(&crate::http::dead_address(), true).unwrap());
    assert!(matches!(
        down.complete(&request(None), None).await.unwrap_err(),
        Error::EngineDown(_)
    ));
}

#[tokio::test]
async fn text_streams_with_usage_from_the_start_and_end_events() {
    let server = MockServer::start().await;
    let body = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":40,\"output_tokens\":1}}}\n\n\
                event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hel\"}}\n\n\
                event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"lo\"}}\n\n\
                event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":7}}\n\n";
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
        .mount(&server)
        .await;
    let mut pieces: Vec<String> = Vec::new();
    let mut push = |s: &str| pieces.push(s.to_string());
    let answer = engine(&server, "claude-haiku-5-5")
        .complete(&request(None), Some(&mut push))
        .await
        .unwrap();
    assert_eq!(answer.text, "Hello");
    assert_eq!(pieces, vec!["Hel", "lo"]);
    assert_eq!(
        answer.usage,
        Usage {
            input_tokens: 40,
            output_tokens: 7
        }
    );
    assert_eq!(sent(&server).await["stream"], true);
}

#[tokio::test]
async fn a_refusal_in_a_stream_is_an_error() {
    let server = MockServer::start().await;
    let body = "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\",\"stop_details\":{\"category\":\"bio\"}},\"usage\":{\"output_tokens\":0}}\n\n";
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
        .mount(&server)
        .await;
    let mut push = |_: &str| {};
    let err = engine(&server, "claude-haiku-5-5")
        .complete(&request(None), Some(&mut push))
        .await
        .unwrap_err();
    assert_eq!(err, Error::Refused("bio".into()));
}

#[tokio::test]
async fn an_answer_with_no_text_at_the_limit_is_cut_off() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": [{"type": "thinking", "thinking": "hm", "signature": "s"}],
            "stop_reason": "max_tokens",
            "usage": {"input_tokens": 1, "output_tokens": 300}
        })))
        .mount(&server)
        .await;
    let err = engine(&server, "claude-sonnet-5-5")
        .complete(&request(None), None)
        .await
        .unwrap_err();
    assert_eq!(err, Error::CutOff);
}
