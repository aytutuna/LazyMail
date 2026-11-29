mod common;

use common::*;
use lazymail_accounts::{Resource, StaticTokens};
use lazymail_graph::Graph;
use lazymail_organize::{Config, GraphMailbox, Organizer};
use lazymail_store::{Flags, NewMessage, Scope};
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn reply(status: u16, body: serde_json::Value) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(body)
}

#[tokio::test]
async fn categories_folders_and_moves_go_through_graph() {
    let server = MockServer::start().await;
    let tokens = StaticTokens::default();
    tokens.set("acct", Resource::Graph, Ok("tok".into()));
    let graph = Graph::with_base_url("acct", tokens, &server.uri());

    let env = env();
    let handle = env.second_handle();
    let inbox = handle
        .upsert_remote_folder("inbox-id", "Inbox", Some("inbox"))
        .unwrap()
        .id;
    let id = env
        .store
        .lock()
        .unwrap()
        .insert_message(&NewMessage {
            folder_id: inbox,
            graph_id: Some("G1".into()),
            message_id: Some("g1@test".into()),
            subject: "Your order 1".into(),
            from_addr: "receipts@shop.example".into(),
            date: 10,
            flags: Flags::default(),
            body_text: Some("thanks".into()),
            ..Default::default()
        })
        .unwrap();

    Mock::given(method("GET"))
        .and(path("/me/messages/G1"))
        .and(query_param("$select", "categories"))
        .respond_with(reply(200, json!({ "categories": [] })))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/me/messages/G1"))
        .and(body_json(json!({ "categories": ["Receipts"] })))
        .respond_with(reply(200, json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/me/mailFolders"))
        .and(body_json(json!({ "displayName": "Receipts" })))
        .respond_with(reply(201, json!({ "id": "receipts-id" })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/me/messages/G1/move"))
        .respond_with(reply(201, json!({ "id": "G1" })))
        .expect(2)
        .mount(&server)
        .await;

    let o = Organizer::new(ACCOUNT, &env.store, Config::default()).unwrap();
    let engine = sorting(|_| ("Receipts", false), |_| "Receipts");
    let p = parts();
    let scope = Scope::Folders(vec![inbox]);
    o.look(&p.ai(&engine), &scope, 1, &stop(), &mut |_| {})
        .await
        .unwrap();
    let plan = o.plan(&scope).unwrap();
    assert_eq!(plan.items.len(), 1);

    let mut mb = GraphMailbox {
        graph: &graph,
        store: &handle,
    };
    let labels = o
        .apply_labels(&mut mb, &plan, 2, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!((labels.labelled, labels.local), (1, false));
    assert_eq!(env.message(id).labels, vec!["Receipts".to_string()]);

    let run = o.queue_moves(&plan).unwrap().unwrap();
    let moved = o
        .run_moves(&mut mb, run, 3, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(moved.moved, 1);
    assert_eq!(env.folder_of(id), "Receipts");

    let undone = o
        .undo_all(&mut mb, Some(run), 4, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(undone.restored, 1);
    assert_eq!(env.folder_of(id), "Inbox");
}
