use std::sync::Arc;

use lazymail_accounts::{Resource, StaticTokens};
use lazymail_graph::{DraftFate, Graph, MessageRule, SavedDraft};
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
            ResponseTemplate::new(201).set_body_raw(
                json!({
                    "id": "d1",
                    "lastModifiedDateTime": "2026-11-29T10:00:00Z",
                    "parentFolderId": "drafts-id"
                })
                .to_string(),
                "application/json",
            ),
        )
        .expect(1)
        .mount(&e.server)
        .await;
    let draft = e
        .graph
        .create_draft(b"Subject: Hi\r\n\r\nHello\r\n")
        .await
        .unwrap();
    assert_eq!(draft, saved());
}

fn saved() -> SavedDraft {
    SavedDraft {
        id: "d1".into(),
        last_modified_date_time: "2026-11-29T10:00:00Z".into(),
        parent_folder_id: "drafts-id".into(),
    }
}

async fn draft_now(e: &Env, is_draft: bool, modified: &str, parent: &str) {
    Mock::given(method("GET"))
        .and(path("/me/messages/d1"))
        .and(query_param(
            "$select",
            "isDraft,lastModifiedDateTime,parentFolderId",
        ))
        .respond_with(json_body(json!({
            "isDraft": is_draft,
            "lastModifiedDateTime": modified,
            "parentFolderId": parent
        })))
        .mount(&e.server)
        .await;
}

#[tokio::test]
async fn a_draft_with_a_known_message_id_is_found_and_not_made_again() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/me/mailFolders/drafts/messages"))
        .and(query_param(
            "$filter",
            "internetMessageId eq '<fwd.r1.abc@alazy.invalid>'",
        ))
        .respond_with(json_body(json!({ "value": [{
            "id": "d1",
            "lastModifiedDateTime": "2026-11-29T10:00:00Z",
            "parentFolderId": "drafts-id",
            "isDraft": true
        }]})))
        .expect(1)
        .mount(&e.server)
        .await;
    let found = e
        .graph
        .find_draft("fwd.r1.abc@alazy.invalid")
        .await
        .unwrap();
    assert_eq!(found, Some(saved()));
}

#[tokio::test]
async fn a_draft_that_is_not_there_is_not_found() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/me/mailFolders/drafts/messages"))
        .respond_with(json_body(json!({ "value": [] })))
        .mount(&e.server)
        .await;
    assert_eq!(
        e.graph.find_draft("none@alazy.invalid").await.unwrap(),
        None
    );
}

#[tokio::test]
async fn a_draft_as_it_was_saved_moves_to_deleted_items() {
    let e = env().await;
    draft_now(&e, true, "2026-11-29T10:00:00Z", "drafts-id").await;
    Mock::given(method("POST"))
        .and(path("/me/messages/d1/move"))
        .and(body_json(json!({ "destinationId": "deleteditems" })))
        .respond_with(json_body(json!({ "id": "d1" })))
        .expect(1)
        .mount(&e.server)
        .await;
    assert_eq!(
        e.graph.trash_draft(&saved()).await.unwrap(),
        DraftFate::Trashed
    );
}

#[tokio::test]
async fn a_draft_that_was_edited_sent_or_filed_is_left_alone() {
    for (is_draft, modified, parent) in [
        (true, "2026-11-29T10:05:00Z", "drafts-id"),
        (false, "2026-11-29T10:00:00Z", "drafts-id"),
        (true, "2026-11-29T10:00:00Z", "sent-id"),
    ] {
        let e = env().await;
        draft_now(&e, is_draft, modified, parent).await;
        Mock::given(method("POST"))
            .respond_with(json_body(json!({ "id": "d1" })))
            .expect(0)
            .mount(&e.server)
            .await;
        assert_eq!(
            e.graph.trash_draft(&saved()).await.unwrap(),
            DraftFate::Changed
        );
    }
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
async fn trashing_a_draft_that_is_gone_is_not_an_error() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/me/messages/d1"))
        .respond_with(ResponseTemplate::new(404).set_body_raw(
            json!({ "error": { "code": "ErrorItemNotFound" } }).to_string(),
            "application/json",
        ))
        .expect(1)
        .mount(&e.server)
        .await;
    assert_eq!(
        e.graph.trash_draft(&saved()).await.unwrap(),
        DraftFate::Gone
    );
}

#[tokio::test]
async fn an_earlier_draft_is_deleted_for_good_and_a_missing_one_is_let_be() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/me/mailFolders/drafts/messages"))
        .and(query_param(
            "$filter",
            "internetMessageId eq '<draft.1.a@x.test>'",
        ))
        .respond_with(json_body(json!({ "value": [{
            "id": "d1",
            "lastModifiedDateTime": "2026-11-29T10:00:00Z",
            "parentFolderId": "drafts-id",
            "isDraft": true
        }]})))
        .mount(&e.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/me/mailFolders/drafts/messages"))
        .and(query_param(
            "$filter",
            "internetMessageId eq '<draft.2.a@x.test>'",
        ))
        .respond_with(json_body(json!({ "value": [] })))
        .mount(&e.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/me/messages/d1/permanentDelete"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&e.server)
        .await;
    assert!(e.graph.delete_draft("draft.1.a@x.test").await.unwrap());
    assert!(e.graph.delete_draft("draft.2.a@x.test").await.unwrap());
}

#[tokio::test]
async fn a_message_that_is_no_longer_a_draft_is_not_deleted() {
    let e = env().await;
    Mock::given(method("GET"))
        .and(path("/me/mailFolders/drafts/messages"))
        .respond_with(json_body(json!({ "value": [{
            "id": "d1",
            "lastModifiedDateTime": "2026-11-29T10:00:00Z",
            "parentFolderId": "drafts-id",
            "isDraft": false
        }]})))
        .mount(&e.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/me/messages/d1/permanentDelete"))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&e.server)
        .await;
    assert!(!e.graph.delete_draft("draft.1.a@x.test").await.unwrap());
}
