mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{open, Events, Time};
use lazymail_core::{
    AccountSetup, AiEngineClass, AiEngineSpec, AiEngineStatus, AiItem, AiItemKind, AiProvider,
    AiTaskRequest, Core, CoreError, CoreEvent, LazyAccountTokens, ProviderKind, TokenFailure,
};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk-ant-very-secret-0123456789";

struct Env {
    rt: Runtime,
    server: MockServer,
    dir: TempDir,
    time: Time,
}

impl Env {
    fn new() -> Env {
        let rt = Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        Env {
            rt,
            server,
            dir: TempDir::new().unwrap(),
            time: Time::now(),
        }
    }

    fn core(&self) -> Core {
        let core = open(self.dir.path(), "laptop", &self.time);
        core.set_ai_address_override(Some(self.server.uri()));
        core
    }

    fn mock(&self, route: &str, response: ResponseTemplate) {
        self.rt.block_on(
            Mock::given(method("POST"))
                .and(path(route))
                .respond_with(response)
                .mount(&self.server),
        );
    }

    fn requests(&self) -> Vec<String> {
        self.rt
            .block_on(self.server.received_requests())
            .unwrap()
            .into_iter()
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .collect()
    }
}

fn answer(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "content": [{"type": "text", "text": text}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 120, "output_tokens": 4}
    }))
}

fn hosted_answer() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "text": "fine",
        "usage": {"input_tokens": 50, "output_tokens": 2},
        "allowance": {"remaining_microusd": 312000, "resets_at": 1796000000}
    }))
}

fn anthropic() -> AiEngineSpec {
    AiEngineSpec {
        provider: AiProvider::Anthropic,
        label: String::new(),
        model: "claude-haiku-5-5".into(),
        address: None,
        key: Some(KEY.into()),
        confirmed_plain_http: false,
    }
}

fn mail(account: Option<&str>, text: &str) -> AiItem {
    AiItem {
        kind: AiItemKind::Mail,
        account_id: account.map(str::to_string),
        decrypted: false,
        title: "Subject".into(),
        text: text.into(),
    }
}

fn task(items: Vec<AiItem>, engine: Option<&str>) -> AiTaskRequest {
    AiTaskRequest {
        name: "sort".into(),
        instructions: "Sort these.".into(),
        items,
        schema_json: None,
        size_limit: 10_000,
        max_output_tokens: 100,
        engine_id: engine.map(str::to_string),
    }
}

fn code(e: CoreError) -> String {
    match e {
        CoreError::Ai { code, .. } => code,
        other => panic!("not an AI error: {other:?}"),
    }
}

struct Token(Result<&'static str, ()>);

impl LazyAccountTokens for Token {
    fn bearer_token(&self) -> Result<String, TokenFailure> {
        self.0
            .map(str::to_string)
            .map_err(|_| TokenFailure::InteractionRequired)
    }
}

fn wait_for(events: &Events, wanted: impl Fn(&CoreEvent) -> bool) -> Vec<CoreEvent> {
    let until = Instant::now() + Duration::from_secs(5);
    let mut seen = Vec::new();
    while Instant::now() < until {
        seen.extend(events.taken());
        if seen.iter().any(&wanted) {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the event never came: {seen:?}");
}

#[test]
fn accounts_nobody_asked_stay_off_the_wire_and_the_cost_shows_first() {
    let env = Env::new();
    env.mock("/v1/messages", answer("done"));
    let core = env.core();
    let engine = core.ai_add_engine(anthropic()).unwrap();
    assert_eq!(engine.class, AiEngineClass::Cloud);

    // Never asked counts as no, for an account and for local items alike.
    assert_eq!(core.ai_account_allows_cloud("a1".into()).unwrap(), None);
    assert_eq!(core.ai_local_items_to_cloud().unwrap(), None);
    let items = vec![mail(Some("a1"), "A1MAIL"), mail(None, "LOCALITEM")];
    let err = core
        .ai_prepare(task(items.clone(), Some(&engine.id)))
        .unwrap_err();
    assert_eq!(code(err), "nothing_allowed");

    core.ai_set_account_allows_cloud("a1".into(), true).unwrap();
    core.ai_set_account_allows_cloud("a2".into(), false)
        .unwrap();
    let mut items = items;
    items.push(mail(Some("a2"), "A2MAIL"));
    let plan = core.ai_prepare(task(items, Some(&engine.id))).unwrap();
    assert_eq!((plan.items_sent, plan.items_dropped), (1, 2));
    assert_eq!(plan.accounts, ["a1"]);
    assert_eq!(plan.class, AiEngineClass::Cloud);
    assert!(plan.max_cost_usd.is_some_and(|c| c > 0.0));
    // The person has seen the cost, and nothing has been sent yet.
    assert!(env.requests().is_empty());

    let result = core.ai_run(plan.plan_id, None).unwrap();
    assert_eq!(result.text, "done");
    assert!(result.cost_usd.is_some());
    let sent = env.requests();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("A1MAIL"));
    for secret in ["A2MAIL", "LOCALITEM"] {
        assert!(!sent[0].contains(secret), "{secret} was sent");
    }
    // The plan is spent.
    assert!(matches!(
        core.ai_run(plan.plan_id, None).unwrap_err(),
        CoreError::NotFound { .. }
    ));
}

#[test]
fn a_boundary_changed_while_preparing_keeps_nothing_and_sends_nothing() {
    let env = Env::new();
    env.mock("/v1/messages", answer("done"));
    let core = std::sync::Arc::new(env.core());
    let engine = core.ai_add_engine(anthropic()).unwrap();
    core.ai_set_account_allows_cloud("a1".into(), true).unwrap();

    let other = core.clone();
    core.set_ai_prepare_hook(Some(std::sync::Arc::new(move || {
        other
            .ai_set_account_allows_cloud("a1".into(), false)
            .unwrap();
    })));
    let err = core
        .ai_prepare(task(vec![mail(Some("a1"), "A1MAIL")], Some(&engine.id)))
        .unwrap_err();
    assert_eq!(code(err), "boundary_changed");
    core.set_ai_prepare_hook(None);
    assert!(env.requests().is_empty());

    // Prepared again after the change, the account is out of the request.
    let err = core
        .ai_prepare(task(vec![mail(Some("a1"), "A1MAIL")], Some(&engine.id)))
        .unwrap_err();
    assert_eq!(code(err), "nothing_allowed");
}

#[test]
fn removing_an_account_while_a_plan_is_being_prepared_sends_nothing() {
    let env = Env::new();
    env.mock("/v1/messages", answer("done"));
    let core = std::sync::Arc::new(env.core());
    let engine = core.ai_add_engine(anthropic()).unwrap();
    let id = core
        .add_account(AccountSetup {
            address: "me@local.test".into(),
            name: "Me".into(),
            provider: Some(ProviderKind::Local),
            password: None,
            server: None,
            pinned_certificate: None,
            use_graph: false,
        })
        .unwrap()
        .account
        .id;
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();

    // The plan from before the removal stays kept until the removal's own drop.
    let before = core
        .ai_prepare(task(vec![mail(Some(&id), "ACCOUNTMAIL")], Some(&engine.id)))
        .unwrap();

    let other = core.clone();
    let removed = id.clone();
    core.set_ai_prepare_hook(Some(std::sync::Arc::new(move || {
        // The hook runs inside the runtime, which remove_account cannot enter from here.
        let (other, removed) = (other.clone(), removed.clone());
        std::thread::spawn(move || other.remove_account(removed).unwrap())
            .join()
            .unwrap();
    })));
    let err = core
        .ai_prepare(task(vec![mail(Some(&id), "ACCOUNTMAIL")], Some(&engine.id)))
        .unwrap_err();
    assert_eq!(code(err), "boundary_changed");
    core.set_ai_prepare_hook(None);

    assert!(matches!(
        core.ai_run(before.plan_id, None).unwrap_err(),
        CoreError::NotFound { .. }
    ));
    assert!(env.requests().is_empty());
}

#[test]
fn a_kept_plan_does_not_outlive_a_boundary_change() {
    let env = Env::new();
    env.mock("/v1/messages", answer("done"));
    let core = env.core();
    let engine = core.ai_add_engine(anthropic()).unwrap();
    core.ai_set_account_allows_cloud("a1".into(), true).unwrap();
    let plan = core
        .ai_prepare(task(vec![mail(Some("a1"), "A1MAIL")], Some(&engine.id)))
        .unwrap();
    core.ai_set_account_allows_cloud("a1".into(), false)
        .unwrap();
    assert!(matches!(
        core.ai_run(plan.plan_id, None).unwrap_err(),
        CoreError::NotFound { .. }
    ));
    assert!(env.requests().is_empty());
}

#[test]
fn a_run_checks_the_boundary_again_even_when_the_plan_was_kept() {
    let env = Env::new();
    env.mock("/v1/messages", answer("done"));
    let core = env.core();
    let engine = core.ai_add_engine(anthropic()).unwrap();
    core.ai_set_account_allows_cloud("a1".into(), true).unwrap();
    let plan = core
        .ai_prepare(task(vec![mail(Some("a1"), "A1MAIL")], Some(&engine.id)))
        .unwrap();
    core.ai_revoke_cloud_keeping_plans("a1".into()).unwrap();
    let err = core.ai_run(plan.plan_id, None).unwrap_err();
    assert_eq!(code(err), "boundary_changed");
    assert!(env.requests().is_empty());
}

#[test]
fn the_log_survives_a_restart_and_never_holds_text_or_keys() {
    let env = Env::new();
    env.mock("/v1/messages", answer("done"));
    {
        let core = env.core();
        let engine = core.ai_add_engine(anthropic()).unwrap();
        core.ai_set_account_allows_cloud("a1".into(), true).unwrap();
        let plan = core
            .ai_prepare(task(
                vec![mail(Some("a1"), "PRIVATE TEXT")],
                Some(&engine.id),
            ))
            .unwrap();
        core.ai_run(plan.plan_id, None).unwrap();
    }
    let core = env.core();
    let log = core.ai_log(0, 10).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].class, "cloud");
    assert_eq!(log[0].task, "sort");
    assert_eq!(log[0].accounts, ["a1"]);
    assert_eq!((log[0].tokens_in, log[0].tokens_out), (120, 4));
    assert_eq!(log[0].outcome, "ok");
    assert!(core.ai_month_cost(None).unwrap().cloud > 0.0);
    assert_eq!(core.ai_month_cost(None).unwrap().hosted, 0.0);

    // The engine and the account choice came back too, and the key is not handed out.
    let engines = core.ai_engines().unwrap();
    let added = engines.iter().find(|e| e.id == "e1").unwrap();
    assert!(added.has_key);
    assert_eq!(
        core.ai_account_allows_cloud("a1".into()).unwrap(),
        Some(true)
    );
    let export = core.ai_export_log().unwrap();
    let rows: Vec<Value> = serde_json::from_str(&export).unwrap();
    assert_eq!(rows.len(), 1);
    for text in [
        export.as_str(),
        &format!("{engines:?}"),
        &format!("{log:?}"),
    ] {
        assert!(!text.contains(KEY) && !text.contains("PRIVATE TEXT"));
    }
    // On disk the key is inside the encrypted store, never as plain text.
    assert!(!tree_contains(env.dir.path(), KEY.as_bytes()));

    core.ai_clear_log().unwrap();
    assert!(core.ai_log(0, 10).unwrap().is_empty());
}

fn tree_contains(dir: &Path, needle: &[u8]) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|e| {
        let path = e.path();
        if path.is_dir() {
            tree_contains(&path, needle)
        } else {
            std::fs::read(&path)
                .map(|b| b.windows(needle.len()).any(|w| w == needle))
                .unwrap_or(false)
        }
    })
}

#[test]
fn an_engine_that_echoes_the_key_cannot_leak_it_through_an_error() {
    let env = Env::new();
    env.mock(
        "/v1/messages",
        ResponseTemplate::new(400).set_body_json(json!({
            "error": {"type": "invalid_request_error", "message": format!("bad request for {KEY}")}
        })),
    );
    let core = env.core();
    let engine = core.ai_add_engine(anthropic()).unwrap();
    let plan = core.ai_prepare(task(vec![], Some(&engine.id))).unwrap();
    let CoreError::Ai { code, detail } = core.ai_run(plan.plan_id, None).unwrap_err() else {
        panic!("not an AI error")
    };
    assert_eq!(code, "api_error");
    assert!(detail.contains("***") && !detail.contains(KEY), "{detail}");

    let tested = core.ai_test_engine(engine.id.clone()).unwrap();
    assert!(!tested.ok);
    assert_eq!(tested.failure_code.as_deref(), Some("api_error"));
    assert!(!tested.failure.unwrap().contains(KEY));
    let log = core.ai_log(0, 10).unwrap();
    assert_eq!(log.len(), 2);
    assert!(log.iter().all(|l| l.outcome == "api_error"));
    assert!(!core.ai_export_log().unwrap().contains(KEY));
}

#[test]
fn a_failing_engine_is_not_replaced_by_another() {
    let env = Env::new();
    env.mock("/v1/messages", ResponseTemplate::new(503));
    env.mock("/ai/complete", hosted_answer());
    let core = env.core();
    core.set_lazy_account(Some(Box::new(Token(Ok("TOKEN")))));
    let engine = core.ai_add_engine(anthropic()).unwrap();
    core.ai_set_task_engine("sort".into(), Some(engine.id.clone()))
        .unwrap();
    let plan = core.ai_prepare(task(vec![], None)).unwrap();
    assert_eq!(plan.engine_id, engine.id);
    assert_eq!(
        code(core.ai_run(plan.plan_id, None).unwrap_err()),
        "engine_down"
    );
    let hosted_hits = env
        .requests()
        .iter()
        .filter(|b| b.contains("max_output_tokens"))
        .count();
    assert_eq!(hosted_hits, 0);

    // Removing the engine sends its tasks back to the default, which is the hosted engine.
    core.ai_remove_engine(engine.id).unwrap();
    assert!(core.ai_task_engines().unwrap().is_empty());
    assert_eq!(
        core.ai_prepare(task(vec![], None)).unwrap().engine_id,
        "hosted"
    );
}

#[test]
fn hosted_asks_the_app_for_the_token_and_reports_signed_out_and_the_allowance() {
    let env = Env::new();
    env.mock("/ai/complete", hosted_answer());
    let events = Events::default();
    let core = env.core();
    core.set_listener(Some(Box::new(events.clone())));

    // Before the app hands over a way to sign in, the hosted engine says so.
    let hosted = || {
        core.ai_engines()
            .unwrap()
            .into_iter()
            .find(|e| e.id == "hosted")
            .unwrap()
    };
    assert_eq!(hosted().status, AiEngineStatus::SignedOut);
    assert_eq!(hosted().class, AiEngineClass::Hosted);

    core.set_lazy_account(Some(Box::new(Token(Err(())))));
    let plan = core.ai_prepare(task(vec![], None)).unwrap();
    assert_eq!(
        code(core.ai_run(plan.plan_id, None).unwrap_err()),
        "signed_out"
    );
    wait_for(&events, |e| matches!(e, CoreEvent::AiSignedOut));
    assert!(env.requests().is_empty());

    core.set_lazy_account(Some(Box::new(Token(Ok("TOKEN")))));
    assert_eq!(hosted().status, AiEngineStatus::Ready);
    assert_eq!(core.ai_hosted_allowance().unwrap(), None);
    let plan = core.ai_prepare(task(vec![], None)).unwrap();
    assert_eq!(plan.class, AiEngineClass::Hosted);
    let estimate = core.ai_estimate(task(vec![], None)).unwrap();
    assert_eq!(estimate.recipient, "Alazy's server, then Anthropic");
    let result = core.ai_run(plan.plan_id, None).unwrap();
    assert_eq!(result.text, "fine");
    let seen = wait_for(&events, |e| matches!(e, CoreEvent::AiAllowance { .. }));
    assert!(seen.contains(&CoreEvent::AiAllowance {
        remaining_microusd: Some(312_000),
        resets_at: Some(1_796_000_000),
    }));
    let allowance = core.ai_hosted_allowance().unwrap().unwrap();
    assert_eq!(allowance.remaining_microusd, Some(312_000));
    assert_eq!(allowance.resets_at, Some(1_796_000_000));
    assert_eq!(core.ai_log(0, 10).unwrap()[0].class, "hosted");
    drop(core);

    // The last allowance is still there after a restart.
    let core = env.core();
    assert_eq!(
        core.ai_hosted_allowance()
            .unwrap()
            .unwrap()
            .remaining_microusd,
        Some(312_000)
    );
}

#[test]
fn the_server_saying_signed_out_reaches_the_app_as_an_event() {
    let env = Env::new();
    env.mock(
        "/ai/complete",
        ResponseTemplate::new(401)
            .set_body_json(json!({"error": {"code": "signed_out", "message": "m"}})),
    );
    let events = Events::default();
    let core = env.core();
    core.set_listener(Some(Box::new(events.clone())));
    core.set_lazy_account(Some(Box::new(Token(Ok("EXPIRED")))));
    let plan = core.ai_prepare(task(vec![], None)).unwrap();
    assert_eq!(
        code(core.ai_run(plan.plan_id, None).unwrap_err()),
        "signed_out"
    );
    wait_for(&events, |e| matches!(e, CoreEvent::AiSignedOut));
    let status = core.ai_engines().unwrap()[0].status.clone();
    assert_eq!(status, AiEngineStatus::SignedOut);
}

#[test]
fn the_hosted_engine_refuses_what_its_server_would_refuse() {
    let env = Env::new();
    env.mock("/ai/complete", hosted_answer());
    let core = env.core();
    core.set_lazy_account(Some(Box::new(Token(Ok("TOKEN")))));
    let mut bad_name = task(vec![], None);
    bad_name.name = "Sort mail".into();
    assert_eq!(code(core.ai_prepare(bad_name).unwrap_err()), "bad_request");
    let mut too_long = task(vec![], None);
    too_long.max_output_tokens = 9000;
    assert_eq!(code(core.ai_prepare(too_long).unwrap_err()), "bad_request");
    let mut none = task(vec![], None);
    none.max_output_tokens = 0;
    assert_eq!(code(core.ai_prepare(none).unwrap_err()), "bad_request");
    assert!(env.requests().is_empty());
}

#[test]
fn removing_an_account_removes_its_log_entries_and_its_cloud_choice() {
    let env = Env::new();
    env.mock("/v1/messages", answer("done"));
    let core = env.core();
    let added = core
        .add_account(AccountSetup {
            address: "me@local.test".into(),
            name: "Me".into(),
            provider: Some(ProviderKind::Local),
            password: None,
            server: None,
            pinned_certificate: None,
            use_graph: false,
        })
        .unwrap();
    let id = added.account.id;
    let engine = core.ai_add_engine(anthropic()).unwrap();
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();
    core.ai_set_account_allows_cloud("other".into(), true)
        .unwrap();
    for account in [id.as_str(), "other"] {
        let plan = core
            .ai_prepare(task(vec![mail(Some(account), "text")], Some(&engine.id)))
            .unwrap();
        core.ai_run(plan.plan_id, None).unwrap();
    }
    assert_eq!(core.ai_log(0, 10).unwrap().len(), 2);

    core.remove_account(id.clone()).unwrap();
    let left = core.ai_log(0, 10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].accounts, ["other"]);
    assert_eq!(core.ai_account_allows_cloud(id).unwrap(), None);
    assert_eq!(
        core.ai_account_allows_cloud("other".into()).unwrap(),
        Some(true)
    );
}

#[test]
fn engines_are_checked_when_added_and_tested_on_request() {
    let env = Env::new();
    env.mock("/v1/messages", answer("ok"));
    let core = env.core();
    let mut no_key = anthropic();
    no_key.key = Some("  ".into());
    assert!(matches!(
        core.ai_add_engine(no_key).unwrap_err(),
        CoreError::Invalid { .. }
    ));
    let server = AiEngineSpec {
        provider: AiProvider::OpenAiCompatible,
        label: "My server".into(),
        model: "m".into(),
        address: Some("http://example.com/v1".into()),
        key: None,
        confirmed_plain_http: false,
    };
    // Plain http to a network address needs the person's confirmation.
    assert_eq!(
        code(core.ai_add_engine(server.clone()).unwrap_err()),
        "bad_address"
    );
    let confirmed = AiEngineSpec {
        confirmed_plain_http: true,
        ..server.clone()
    };
    let added = core.ai_add_engine(confirmed).unwrap();
    assert_eq!(added.class, AiEngineClass::Cloud);
    let local = AiEngineSpec {
        address: Some("http://127.0.0.1:11434/v1".into()),
        ..server
    };
    assert_eq!(
        core.ai_add_engine(local).unwrap().class,
        AiEngineClass::Local
    );

    let anthropic = core.ai_add_engine(anthropic()).unwrap();
    assert_eq!(anthropic.label, "Anthropic");
    let tested = core.ai_test_engine(anthropic.id).unwrap();
    assert!(tested.ok && tested.failure.is_none());
    assert_eq!(tested.input_tokens, 120);
    assert!(matches!(
        core.ai_test_engine("nope".into()).unwrap_err(),
        CoreError::NotFound { .. }
    ));
}

#[cfg(not(any(
    target_os = "ios",
    target_os = "android",
    all(windows, target_arch = "aarch64")
)))]
mod builtin {
    use super::*;

    const MODEL: &str = "stories15M_MOE-Q8_0.gguf";

    /// The small MIT test model the AI crate's own tests use, fetched once and kept.
    fn model() -> std::path::PathBuf {
        let dir = std::env::var_os("LAZYMAIL_AI_TEST_MODELS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("lazymail-ai-test-models"));
        let fetch = lazymail_ai::Fetch {
            url: format!(
                "https://huggingface.co/ggml-org/stories15M_MOE/resolve/b6dd737497465570b5f5e962dbc9d9454ed1e0eb/{MODEL}"
            ),
            file_name: MODEL.to_string(),
            bytes: Some(39_390_272),
            sha256: Some(
                "c7aa6863f9a4b3cdf19716e2c95622dcbd3bd06989324bf1ac8e60486ef8e881".into(),
            ),
            licence_is_theirs: false,
        };
        Runtime::new()
            .unwrap()
            .block_on(lazymail_ai::download(
                &fetch,
                &dir,
                &std::sync::atomic::AtomicBool::new(false),
                &mut |_| {},
            ))
            .expect("the test model")
            .path
    }

    #[test]
    fn the_built_in_engine_loads_a_picked_file_and_runs_a_task() {
        let env = Env::new();
        let core = env.core();
        let hosted_and_builtin = core.ai_engines().unwrap();
        assert_eq!(hosted_and_builtin[1].id, "builtin");
        assert_eq!(hosted_and_builtin[1].status, AiEngineStatus::NeedsModel);
        assert_eq!(
            code(
                core.ai_prepare(task(vec![], Some("builtin")))
                    .map(|_| ())
                    .unwrap_err()
            ),
            "model_load"
        );
        let catalogue = core.ai_models().unwrap();
        assert!(catalogue.iter().all(|m| !m.installed && !m.loaded));
        assert!(catalogue.iter().any(|m| m.recommended));
        assert!(core.ai_hardware().unwrap().ram_total_bytes > 0);

        let loaded = core
            .ai_load_model_file(model().to_string_lossy().into_owned())
            .unwrap();
        assert!(loaded.licence_is_theirs && loaded.context_tokens > 0);
        // Local engines read everything, including mail from accounts nobody asked about.
        let plan = core
            .ai_prepare(task(
                vec![mail(Some("a1"), "Lunch tomorrow?")],
                Some("builtin"),
            ))
            .unwrap();
        assert_eq!(plan.class, AiEngineClass::Local);
        assert_eq!(plan.items_sent, 1);
        let result = core.ai_run(plan.plan_id, None).unwrap();
        assert!(!result.text.is_empty());
        assert_eq!(core.ai_log(0, 1).unwrap()[0].class, "local");
        drop(core);

        // The chosen model loads again by itself after a restart.
        let core = env.core();
        let plan = core.ai_prepare(task(vec![], Some("builtin"))).unwrap();
        assert!(core.ai_run(plan.plan_id, None).is_ok());
    }
}

#[test]
fn a_plan_made_before_a_boundary_changed_cannot_be_sent() {
    let env = Env::new();
    env.mock("/v1/messages", answer("done"));
    let core = env.core();
    let engine = core.ai_add_engine(anthropic()).unwrap();
    core.ai_set_account_allows_cloud("a1".into(), true).unwrap();
    core.ai_set_local_items_to_cloud(true).unwrap();
    let prepare = |core: &Core| {
        core.ai_prepare(task(
            vec![mail(Some("a1"), "A1MAIL"), mail(None, "LOCALITEM")],
            Some(&engine.id),
        ))
        .unwrap()
    };

    let plan = prepare(&core);
    core.ai_set_account_allows_cloud("a1".into(), false)
        .unwrap();
    assert!(matches!(
        core.ai_run(plan.plan_id, None).unwrap_err(),
        CoreError::NotFound { .. }
    ));

    core.ai_set_account_allows_cloud("a1".into(), true).unwrap();
    let plan = prepare(&core);
    core.ai_set_local_items_to_cloud(false).unwrap();
    assert!(matches!(
        core.ai_run(plan.plan_id, None).unwrap_err(),
        CoreError::NotFound { .. }
    ));

    let added = core
        .add_account(AccountSetup {
            address: "me@local.test".into(),
            name: "Me".into(),
            provider: Some(ProviderKind::Local),
            password: None,
            server: None,
            pinned_certificate: None,
            use_graph: false,
        })
        .unwrap();
    let id = added.account.id;
    core.ai_set_account_allows_cloud(id.clone(), true).unwrap();
    core.ai_set_local_items_to_cloud(true).unwrap();
    let plan = core
        .ai_prepare(task(vec![mail(Some(&id), "ACCOUNTMAIL")], Some(&engine.id)))
        .unwrap();
    core.remove_account(id).unwrap();
    assert!(matches!(
        core.ai_run(plan.plan_id, None).unwrap_err(),
        CoreError::NotFound { .. }
    ));

    let plan = prepare(&core);
    core.ai_remove_engine(engine.id.clone()).unwrap();
    assert!(matches!(
        core.ai_run(plan.plan_id, None).unwrap_err(),
        CoreError::NotFound { .. }
    ));
    assert!(env.requests().is_empty());
}
