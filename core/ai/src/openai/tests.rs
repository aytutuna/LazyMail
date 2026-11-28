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

/// A server on the loopback address standing in for a provider.
fn engine(server: &MockServer, flavor: Flavor, key: Option<&str>) -> OpenAiStyle {
    OpenAiStyle::at_address("test", &format!("{}/v1", server.uri()), key, "m1", true)
        .unwrap()
        .with_flavor(flavor)
}

fn reply(content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 20, "completion_tokens": 4}
    }))
}

async fn sent(server: &MockServer) -> Value {
    server.received_requests().await.unwrap()[0]
        .body_json()
        .unwrap()
}

#[tokio::test]
async fn json_schema_mode_with_temperature_0_and_the_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer KEY"))
        .respond_with(reply("{\"a\":1}"))
        .expect(1)
        .mount(&server)
        .await;
    let schema = json!({"type": "object"});
    let answer = engine(&server, Flavor::Mistral, Some("KEY"))
        .complete(&request(Some(schema.clone())), None)
        .await
        .unwrap();
    assert_eq!(answer.text, "{\"a\":1}");
    assert_eq!(
        answer.usage,
        Usage {
            input_tokens: 20,
            output_tokens: 4
        }
    );
    let body = sent(&server).await;
    assert_eq!(body["temperature"], 0);
    assert_eq!(body["max_tokens"], 300);
    assert_eq!(body["response_format"]["json_schema"]["schema"], schema);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][1]["role"], "user");
}

#[tokio::test]
async fn openai_gets_no_temperature_and_the_newer_token_field() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(reply("hi"))
        .mount(&server)
        .await;
    engine(&server, Flavor::OpenAi, Some("KEY"))
        .complete(&request(None), None)
        .await
        .unwrap();
    let body = sent(&server).await;
    assert!(body.get("temperature").is_none());
    assert!(body.get("max_tokens").is_none());
    assert_eq!(body["max_completion_tokens"], 300);
}

#[tokio::test]
async fn a_local_server_sends_no_authorization() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(reply("hi"))
        .mount(&server)
        .await;
    let e = OpenAiStyle::local("Ollama", &format!("{}/v1", server.uri()), "qwen3").unwrap();
    assert_eq!(e.info().class, EngineClass::Local);
    e.complete(&request(None), None).await.unwrap();
    let received = &server.received_requests().await.unwrap()[0];
    assert!(!received.headers.contains_key("authorization"));
}

#[tokio::test]
async fn a_refusal_and_a_content_filter_are_typed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"content": null, "refusal": "no"}, "finish_reason": "stop"}]
        })))
        .mount(&server)
        .await;
    let err = engine(&server, Flavor::OpenAi, None)
        .complete(&request(None), None)
        .await
        .unwrap_err();
    assert_eq!(err, Error::Refused("no".into()));

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"content": ""}, "finish_reason": "content_filter"}]
        })))
        .mount(&server)
        .await;
    let err = engine(&server, Flavor::OpenAi, None)
        .complete(&request(None), None)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Refused(_)));
}

#[tokio::test]
async fn a_cut_json_answer_is_an_error_but_cut_text_is_kept() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"content": "{\"a\":"}, "finish_reason": "length"}]
        })))
        .mount(&server)
        .await;
    let e = engine(&server, Flavor::Other, None);
    let err = e
        .complete(&request(Some(json!({"type": "object"}))), None)
        .await
        .unwrap_err();
    assert_eq!(err, Error::CutOff);
    assert_eq!(
        e.complete(&request(None), None).await.unwrap().text,
        "{\"a\":"
    );
}

#[tokio::test]
async fn a_down_server_and_a_bad_key_are_typed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let e = engine(&server, Flavor::OpenAi, Some("bad"));
    assert_eq!(
        e.complete(&request(None), None).await.unwrap_err(),
        Error::BadKey
    );
    let down = OpenAiStyle::at_address(
        "x",
        &format!("{}/v1", crate::http::dead_address()),
        None,
        "m",
        true,
    )
    .unwrap();
    assert!(matches!(
        down.complete(&request(None), None).await.unwrap_err(),
        Error::EngineDown(_)
    ));
}

#[tokio::test]
async fn text_streams_and_usage_comes_in_the_last_chunk() {
    let server = MockServer::start().await;
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n\
                data: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\n\
                data: {\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2}}\n\n\
                data: [DONE]\n\n";
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
        .mount(&server)
        .await;
    let mut pieces: Vec<String> = Vec::new();
    let mut push = |s: &str| pieces.push(s.to_string());
    let answer = engine(&server, Flavor::Other, None)
        .complete(&request(None), Some(&mut push))
        .await
        .unwrap();
    assert_eq!(answer.text, "Hello");
    assert_eq!(pieces, vec!["Hel", "lo"]);
    assert_eq!(
        answer.usage,
        Usage {
            input_tokens: 9,
            output_tokens: 2
        }
    );
    let body = sent(&server).await;
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
}

#[test]
fn addresses_pick_the_class_and_enforce_https() {
    let at = |url: &str, confirmed| OpenAiStyle::at_address("x", url, None, "m", confirmed);
    assert_eq!(
        at("http://127.0.0.1:1234/v1", false).unwrap().info().class,
        EngineClass::Local
    );
    assert_eq!(
        at("http://[::1]:11434/v1", false).unwrap().info().class,
        EngineClass::Local
    );
    assert_eq!(
        at("https://example.com/v1", false).unwrap().info().class,
        EngineClass::Cloud
    );
    assert!(at("http://192.168.0.9:8080/v1", false).is_err());
    assert!(at("http://192.168.0.9:8080/v1", true).is_ok());
    assert!(OpenAiStyle::local("x", "http://192.168.0.9:8080/v1", "m").is_err());
    assert_eq!(
        OpenAiStyle::openai("k", "gpt").info().class,
        EngineClass::Cloud
    );
}

#[tokio::test]
async fn a_cloud_engine_never_puts_a_local_only_item_on_the_wire() {
    use crate::log::MemoryLog;
    use crate::prices::PriceTable;
    use crate::task::{Item, ItemKind, Origin, Policy, Task};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(reply("done"))
        .mount(&server)
        .await;
    let mut cloud = engine(&server, Flavor::Other, Some("KEY"));
    cloud.class = EngineClass::Cloud;
    let item = |origin, text: &str, decrypted| Item {
        kind: ItemKind::Mail,
        origin,
        decrypted,
        title: "t".into(),
        text: text.into(),
    };
    let task = Task {
        name: "sort".into(),
        instructions: "Sort.".into(),
        items: vec![
            item(Origin::Account("work".into()), "WORKTEXT", false),
            item(Origin::Account("home".into()), "HOMETEXT", false),
            item(Origin::Local, "LOCALTEXT", false),
            item(Origin::Account("work".into()), "DECRYPTEDTEXT", true),
        ],
        schema: None,
        size_limit: 10_000,
        max_output_tokens: 100,
    };
    let policy = Policy {
        cloud_accounts: ["work".to_string()].into(),
        cloud_local_items: false,
    };
    let prices = PriceTable::builtin();
    let prepared = crate::run::prepare(&cloud.info(), &task, &policy, &prices).unwrap();
    crate::run::execute(&cloud, &prepared, &prices, &MemoryLog::default(), None)
        .await
        .unwrap();
    let wire = server.received_requests().await.unwrap()[0]
        .body_json::<Value>()
        .unwrap()
        .to_string();
    assert!(wire.contains("WORKTEXT"));
    for secret in ["HOMETEXT", "LOCALTEXT", "DECRYPTEDTEXT"] {
        assert!(!wire.contains(secret), "{secret} was sent");
    }
}
