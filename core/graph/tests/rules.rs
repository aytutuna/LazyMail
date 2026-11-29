use std::sync::Arc;

use lazymail_accounts::{Resource, StaticTokens};
use lazymail_graph::{Graph, MessageRule};
use lazymail_store::{NewMessage, Store, StoreKey, TestWrapper};
use serde_json::json;
use tempfile::TempDir;
use wiremock::matchers::{body_json, body_string, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Env {
    server: MockServer,
    store: Store,
    graph: Graph<StaticTokens>,
    _dir: TempDir,
}

async fn env() -> Env {
    let server = MockServer::start().await;
    let tokens = StaticTokens::default();
    tokens.set("acct", Resource::Graph, Ok("tok".into()));
    let dir = TempDir::new().unwrap();
    let store = Store::open(
        dir.path(),
        &StoreKey::generate(),
        Arc::new(TestWrapper::new()),
    )
    .unwrap();
    let graph = Graph::with_base_url("acct", tokens, &server.uri());
    Env {
        server,
        store,
        graph,
        _dir: dir,
    }
}

fn json_body(v: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(v.to_string(), "application/json")
}

#[tokio::test]
async fn inbox_rules_are_listed_created_and_deleted() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/me/mailFolders/inbox/messageRules"))
        .respond_with(json_body(json!({ "value": [{
            "id": "r1", "displayName": "From the boss", "sequence": 1, "isEnabled": true,
            "isReadOnly": false,
            "conditions": { "senderContains": ["boss@example.com"] },
            "actions": { "markAsRead": true }
        }]})))
        .mount(&e.server)
        .await;
    let rules = e.graph.message_rules().await.unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].id, "r1");
    assert_eq!(rules[0].conditions["senderContains"][0], "boss@example.com");

    Mock::given(method("POST"))
        .and(path("/me/mailFolders/inbox/messageRules"))
        .and(body_json(json!({
            "displayName": "Alazy: news", "sequence": 5, "isEnabled": true,
            "conditions": { "subjectContains": ["news"] },
            "actions": { "assignCategories": ["News"] }
        })))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_raw(json!({ "id": "r2" }).to_string(), "application/json"),
        )
        .expect(1)
        .mount(&e.server)
        .await;
    let rule = MessageRule {
        id: String::new(),
        display_name: "Alazy: news".into(),
        sequence: 5,
        is_enabled: true,
        is_read_only: false,
        conditions: json!({ "subjectContains": ["news"] }),
        actions: json!({ "assignCategories": ["News"] }),
    };
    assert_eq!(e.graph.create_message_rule(&rule).await.unwrap(), "r2");

    Mock::given(method("DELETE"))
        .and(path("/me/mailFolders/inbox/messageRules/r2"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&e.server)
        .await;
    e.graph.delete_message_rule("r2").await.unwrap();
}

#[tokio::test]
async fn a_draft_is_posted_as_base64_text() {
    let e = env().await;
    Mock::given(method("POST"))
        .and(path("/me/messages"))
        .and(header("content-type", "text/plain"))
        .and(body_string("U3ViamVjdDogSGkNCg0KSGVsbG8NCg=="))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_raw(json!({ "id": "d1" }).to_string(), "application/json"),
        )
        .expect(1)
        .mount(&e.server)
        .await;
    let id = e
        .graph
        .create_draft(b"Subject: Hi\r\n\r\nHello\r\n")
        .await
        .unwrap();
    assert_eq!(id, "d1");
}

#[tokio::test]
async fn a_category_is_added_to_the_ones_the_message_has() {
    let e = env().await;
    let inbox = e
        .store
        .upsert_remote_folder("inbox-id", "Inbox", Some("inbox"))
        .unwrap();
    let id = e
        .store
        .insert_message(&NewMessage {
            folder_id: inbox.id,
            graph_id: Some("M1".into()),
            ..Default::default()
        })
        .unwrap();
    e.store.add_label(id, "Red").unwrap();
    Mock::given(method("GET"))
        .and(path("/me/messages/M1"))
        .and(query_param("$select", "categories"))
        .respond_with(json_body(json!({ "categories": ["Red"] })))
        .mount(&e.server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/me/messages/M1"))
        .and(body_json(json!({ "categories": ["Red", "Bills"] })))
        .respond_with(json_body(json!({})))
        .expect(1)
        .mount(&e.server)
        .await;
    e.graph
        .set_category(&e.store, id, "Bills", true)
        .await
        .unwrap();
    assert_eq!(e.store.labels(id).unwrap(), vec!["Bills", "Red"]);
}

#[tokio::test]
async fn deleting_a_draft_that_is_gone_is_not_an_error() {
    let e = env().await;
    Mock::given(method("DELETE"))
        .and(path("/me/messages/d1"))
        .respond_with(ResponseTemplate::new(404).set_body_raw(
            json!({ "error": { "code": "ErrorItemNotFound" } }).to_string(),
            "application/json",
        ))
        .expect(1)
        .mount(&e.server)
        .await;
    e.graph.delete_draft("d1").await.unwrap();
}
