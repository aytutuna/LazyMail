use lazymail_accounts::{Resource, StaticTokens};
use lazymail_graph::Graph;
use lazymail_rules::{
    apply_graph, graph_filters, plan_server, Action, Conditions, Rule, RuleSet, RunOn, ServerKind,
    Written,
};
use lazymail_store::{Folder, SyncState};
use serde_json::json;
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn rule(id: &str, name: &str, c: Conditions, actions: Vec<Action>) -> Rule {
    let mut r = Rule::new(name, c, actions);
    r.id = id.into();
    r.conditions.account = Some("acct".into());
    r
}

fn from(who: &str) -> Conditions {
    Conditions {
        from: vec![who.into()],
        ..Conditions::default()
    }
}

fn folder(id: i64, name: &str, remote: Option<&str>) -> Folder {
    Folder {
        id,
        name: name.into(),
        remote_id: remote.map(str::to_string),
        role: None,
        sync: SyncState::default(),
    }
}

fn set() -> RuleSet {
    let mut set = RuleSet::default();
    for r in [
        rule(
            "bills",
            "Bills",
            Conditions {
                from: vec!["bank@example.com".into()],
                words: vec!["statement".into()],
                ..Conditions::default()
            },
            vec![
                Action::Label {
                    name: "Bills".into(),
                },
                Action::MarkRead,
                Action::Move {
                    folder: "Receipts".into(),
                },
            ],
        ),
        rule(
            "pdfs",
            "Attachments",
            Conditions {
                attachment: Some(true),
                ..from("shop")
            },
            vec![Action::MarkRead],
        ),
        rule("flag", "Flag boss", from("boss"), vec![Action::Flag]),
        rule(
            "tell",
            "Tell me",
            from("alerts"),
            vec![Action::Notify, Action::MarkRead],
        ),
        rule(
            "elsewhere",
            "Other account",
            from("x"),
            vec![Action::MarkRead],
        ),
        rule("off", "Off", from("y"), vec![Action::MarkRead]),
    ] {
        set.save(r).unwrap();
    }
    let mut elsewhere = set.get("elsewhere").unwrap().clone();
    elsewhere.conditions.account = Some("other".into());
    set.save(elsewhere).unwrap();
    set.set_enabled("off", false);
    set
}

fn chosen() -> Vec<String> {
    ["bills", "pdfs", "flag", "tell", "elsewhere", "off"]
        .map(String::from)
        .to_vec()
}

#[test]
fn a_sieve_plan_takes_what_a_script_can_do_and_says_why_for_the_rest() {
    let p = plan_server(ServerKind::Sieve, "acct", &set(), &chosen(), &[]);
    assert_eq!(p.rules, ["bills", "flag"]);
    let why = |id: &str| p.stays.iter().find(|(i, _)| i == id).unwrap().1.clone();
    assert!(why("pdfs").contains("attachment"));
    assert!(why("tell").contains("this computer"));
    assert!(why("elsewhere").contains("this account"));
    assert!(why("off").contains("turned off"));

    let script = p.script.unwrap();
    assert!(script.contains("require [\"body\", \"fileinto\", \"imap4flags\", \"mailbox\"]"));
    assert!(script.contains("header :contains \"from\" [\"bank@example.com\"]"));
    assert!(script.contains("body :text :contains [\"statement\"]"));
    assert!(script.contains("addflag \"Bills\";"));
    assert!(script.contains("addflag \"\\\\Seen\";"));
    assert!(script.contains("addflag \"\\\\Flagged\";"));
    // Flags come before the move, and a move stops the rules after it.
    let at = |s: &str| script.find(s).unwrap();
    assert!(at("addflag \"Bills\"") < at("fileinto :create \"Receipts\""));
    assert!(at("fileinto :create \"Receipts\"") < at("stop;"));
    assert!(at("stop;") < at("# Flag boss"));
    assert_eq!(p.back_to_computer, Vec::<String>::new());
}

#[test]
fn a_rule_on_the_server_that_it_can_no_longer_take_goes_back_to_the_computer() {
    let mut set = set();
    set.mark_on_server(&["bills".to_string(), "tell".to_string()]);
    let p = plan_server(ServerKind::Sieve, "acct", &set, &[], &[]);
    assert_eq!(p.rules, ["bills"]);
    assert_eq!(p.back_to_computer, ["tell"]);
    p.commit(&mut set);
    assert_eq!(set.get("bills").unwrap().on, RunOn::Server);
    assert_eq!(set.get("tell").unwrap().on, RunOn::Computer);

    // Nothing left for the server: an empty plan, which removes the script.
    let mut set = RuleSet::default();
    set.save(rule("a", "A", from("x"), vec![Action::MarkRead]))
        .unwrap();
    let p = plan_server(ServerKind::Sieve, "acct", &set, &[], &[]);
    assert!(p.rules.is_empty());
}

#[test]
fn a_graph_plan_maps_conditions_and_actions_to_outlook_rules() {
    let folders = [
        folder(1, "Inbox", Some("inbox-id")),
        folder(2, "Receipts", Some("receipts-id")),
    ];
    let p = plan_server(ServerKind::Graph, "acct", &set(), &chosen(), &folders);
    assert_eq!(p.rules, ["bills", "pdfs"]);
    let why = |id: &str| p.stays.iter().find(|(i, _)| i == id).unwrap().1.clone();
    assert!(why("flag").contains("flag"));
    assert!(why("tell").contains("this computer"));

    assert_eq!(p.graph[0].display_name, "Alazy: Bills");
    assert_eq!(
        p.graph[0].conditions,
        json!({ "senderContains": ["bank@example.com"], "bodyContains": ["statement"] })
    );
    assert_eq!(
        p.graph[0].actions,
        json!({
            "assignCategories": ["Bills"],
            "markAsRead": true,
            "moveToFolder": "receipts-id",
            "stopProcessingRules": true
        })
    );
    assert_eq!(
        p.graph[1].conditions,
        json!({ "senderContains": ["shop"], "hasAttachments": true })
    );

    // A folder the account does not have keeps the rule on the computer.
    let p = plan_server(
        ServerKind::Graph,
        "acct",
        &set(),
        &["bills".to_string()],
        &folders[..1],
    );
    assert!(p.rules.is_empty());
    assert!(p.stays[0].1.contains("Receipts"));
}

#[tokio::test]
async fn graph_rules_are_created_first_and_only_alazys_old_ones_are_removed() {
    let server = MockServer::start().await;
    let tokens = StaticTokens::default();
    tokens.set("acct", Resource::Graph, Ok("tok".into()));
    let graph = Graph::with_base_url("acct", tokens, &server.uri());
    let rules = "/me/mailFolders/inbox/messageRules";

    Mock::given(method("GET"))
        .and(path(rules))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            json!({ "value": [
                { "id": "mine", "displayName": "From the boss", "sequence": 1, "isEnabled": true,
                  "isReadOnly": false, "conditions": {}, "actions": { "markAsRead": true } },
                { "id": "old", "displayName": "Alazy: Old", "sequence": 2, "isEnabled": true,
                  "conditions": {}, "actions": {} },
                { "id": "lookalike", "displayName": "Alazy: Mine too", "sequence": 3,
                  "isEnabled": true, "conditions": {}, "actions": {} }
            ]})
            .to_string(),
            "application/json",
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(rules))
        .and(body_json(json!({
            "displayName": "Alazy: Bills", "sequence": 4, "isEnabled": true,
            "conditions": { "senderContains": ["bank@example.com"], "bodyContains": ["statement"] },
            "actions": {
                "assignCategories": ["Bills"], "markAsRead": true,
                "moveToFolder": "receipts-id", "stopProcessingRules": true
            }
        })))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_raw(json!({ "id": "new" }).to_string(), "application/json"),
        )
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{rules}/old")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{rules}/mine")))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&server)
        .await;
    // A rule the person named like Alazy's is not Alazy's.
    Mock::given(method("DELETE"))
        .and(path(format!("{rules}/lookalike")))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&server)
        .await;

    let folders = [folder(2, "Receipts", Some("receipts-id"))];
    let p = plan_server(
        ServerKind::Graph,
        "acct",
        &set(),
        &["bills".to_string()],
        &folders,
    );
    let mut written = Written {
        graph: vec!["old".into()],
        sieve: None,
    };
    assert!(apply_graph(&p, &graph, &mut written)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(written.graph, ["new"]);

    let filters = graph_filters(&graph).await.unwrap();
    assert_eq!(filters.len(), 3);
    assert!(!filters[0].ours && filters[1].ours);
    assert!(filters[0].detail.contains("markAsRead"));
}

#[test]
fn a_device_with_another_account_id_plans_the_same_server_rules() {
    // The rule was written for the account from another device, which names it by address.
    let mut set = RuleSet::default();
    let mut r = rule("a", "A", from("x"), vec![Action::MarkRead]);
    r.conditions.account = Some("me@example.test".into());
    set.save(r).unwrap();
    set.mark_on_server(&["a".to_string()]);
    let p = plan_server(ServerKind::Sieve, "Me@Example.test", &set, &[], &[]);
    assert_eq!(p.rules, ["a"]);
    assert!(p.back_to_computer.is_empty());
    let other = plan_server(ServerKind::Sieve, "you@example.test", &set, &[], &[]);
    assert!(other.rules.is_empty());
}

#[tokio::test]
async fn a_graph_apply_that_fails_part_way_takes_back_what_it_made_and_keeps_the_old_rules() {
    let server = MockServer::start().await;
    let tokens = StaticTokens::default();
    tokens.set("acct", Resource::Graph, Ok("tok".into()));
    let graph = Graph::with_base_url("acct", tokens, &server.uri());
    let rules = "/me/mailFolders/inbox/messageRules";
    Mock::given(method("GET"))
        .and(path(rules))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(
                json!({ "value": [
                    { "id": "old", "displayName": "Alazy: Old", "sequence": 1, "isEnabled": true,
                      "conditions": {}, "actions": {} }
                ]})
                .to_string(),
                "application/json",
            ),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(rules))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_raw(json!({ "id": "n1" }).to_string(), "application/json"),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(rules))
        .respond_with(ResponseTemplate::new(400).set_body_raw(
            json!({ "error": { "code": "ErrorInvalidRule" } }).to_string(),
            "application/json",
        ))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{rules}/n1")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{rules}/old")))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&server)
        .await;

    let folders = [folder(2, "Receipts", Some("receipts-id"))];
    let p = plan_server(ServerKind::Graph, "acct", &set(), &chosen(), &folders);
    assert_eq!(p.graph.len(), 2);
    let mut written = Written {
        graph: vec!["old".into()],
        sieve: None,
    };
    assert!(apply_graph(&p, &graph, &mut written).await.is_err());
    assert_eq!(written.graph, ["old"]);
}

#[tokio::test]
async fn an_old_rule_that_cannot_be_removed_is_kept_in_the_record_for_the_next_apply() {
    let server = MockServer::start().await;
    let tokens = StaticTokens::default();
    tokens.set("acct", Resource::Graph, Ok("tok".into()));
    let graph = Graph::with_base_url("acct", tokens, &server.uri());
    let rules = "/me/mailFolders/inbox/messageRules";
    Mock::given(method("GET"))
        .and(path(rules))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(
                json!({ "value": [
                    { "id": "old1", "displayName": "Alazy: Old", "sequence": 1, "isEnabled": true,
                      "conditions": {}, "actions": {} },
                    { "id": "old2", "displayName": "Alazy: Older", "sequence": 2, "isEnabled": true,
                      "conditions": {}, "actions": {} }
                ]})
                .to_string(),
                "application/json",
            ),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(rules))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_raw(json!({ "id": "new" }).to_string(), "application/json"),
        )
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{rules}/old1")))
        .respond_with(ResponseTemplate::new(403).set_body_raw(
            json!({ "error": { "code": "ErrorAccessDenied" } }).to_string(),
            "application/json",
        ))
        .mount(&server)
        .await;

    let folders = [folder(2, "Receipts", Some("receipts-id"))];
    let p = plan_server(
        ServerKind::Graph,
        "acct",
        &set(),
        &["bills".to_string()],
        &folders,
    );
    let mut written = Written {
        graph: vec!["old1".into(), "old2".into()],
        sieve: None,
    };
    let left = apply_graph(&p, &graph, &mut written).await.unwrap();
    assert_eq!(left, ["Alazy: Old", "Alazy: Older"]);
    assert_eq!(written.graph, ["new", "old1", "old2"]);
}
