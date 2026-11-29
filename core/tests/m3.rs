//! The organizer and the rules through the facade, against Dovecot and the SMTP sink from
//! testdata/servers/start.sh, with the model played by a mock server. The tests are ignored
//! without the servers and run with `cargo test -- --include-ignored`.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD, Engine};
use common::{open, Events, Time};
use lazymail_core::{
    AccountSetup, AiEngineSpec, AiProvider, ConnectionSecurity, Core, CoreError, CoreEvent,
    DigestResult, OrganizePhase, PowerState, ProviderKind, RuleAction, RuleConditions, RuleInfo,
    ServerConfig, ServerRulesKind, UndoResult, UnsubscribeDone, UnsubscribeMethod,
};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

// Every test uses the same mailbox, so they take turns.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Folders the tests move mail into, emptied with the rest.
const FOLDERS: [&str; 6] = [
    "INBOX",
    "Sent",
    "Archive",
    "Receipts",
    "Newsletters",
    "Personal",
];

struct Servers {
    imap: (String, u16),
    smtp: (String, u16),
    sieve: Option<u16>,
    cert: Vec<u8>,
    _turn: MutexGuard<'static, ()>,
}

fn addr(var: &str) -> (String, u16) {
    let v = std::env::var(var).unwrap_or_else(|_| panic!("{var} is not set"));
    let (h, p) = v.rsplit_once(':').unwrap();
    (h.to_string(), p.parse().unwrap())
}

fn servers() -> Servers {
    let turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let sink = PathBuf::from(std::env::var("LAZYMAIL_TEST_SMTP_DIR").expect("servers are not up"));
    let pem = std::fs::read_to_string(sink.parent().unwrap().join("cert.pem")).unwrap();
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let servers = Servers {
        imap: addr("LAZYMAIL_TEST_IMAP"),
        smtp: addr("LAZYMAIL_TEST_SMTP"),
        sieve: std::env::var("LAZYMAIL_TEST_SIEVE")
            .ok()
            .map(|_| addr("LAZYMAIL_TEST_SIEVE").1),
        cert: STANDARD.decode(b64).unwrap(),
        _turn: turn,
    };
    servers.wipe();
    servers
}

impl Drop for Servers {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl Servers {
    fn setup(&self) -> AccountSetup {
        AccountSetup {
            address: "alice@example.test".into(),
            name: "Alice".into(),
            provider: Some(ProviderKind::Other),
            password: Some("alice-pass".into()),
            server: Some(ServerConfig {
                imap_host: self.imap.0.clone(),
                imap_port: self.imap.1,
                imap_security: ConnectionSecurity::StartTls,
                smtp_host: self.smtp.0.clone(),
                smtp_port: self.smtp.1,
                smtp_security: ConnectionSecurity::StartTls,
                login_is_local_part: true,
            }),
            pinned_certificate: Some(self.cert.clone()),
            use_graph: false,
        }
    }

    /// Puts a message in the Inbox with plain IMAP, so it carries the headers given.
    fn deliver(&self, raw: String) {
        let out = self.raw(&[format!("APPEND INBOX {{{}+}}\r\n{raw}", raw.len())]);
        assert!(out.last().unwrap().contains("OK"), "{out:?}");
    }

    fn raw(&self, commands: &[String]) -> Vec<String> {
        let stream = std::net::TcpStream::connect((self.imap.0.as_str(), self.imap.1)).unwrap();
        let mut out = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream);
        let mut greeting = String::new();
        lines.read_line(&mut greeting).unwrap();
        let mut got = Vec::new();
        let login = "LOGIN alice alice-pass".to_string();
        for (i, c) in std::iter::once(&login).chain(commands).enumerate() {
            write!(out, "t{i} {c}\r\n").unwrap();
            loop {
                let mut l = String::new();
                assert!(
                    lines.read_line(&mut l).unwrap() > 0,
                    "the server closed the connection during t{i}"
                );
                let done = l.starts_with(&format!("t{i} "));
                got.push(l.trim_end().to_string());
                if done {
                    break;
                }
            }
        }
        got
    }

    fn wipe(&self) {
        let mut commands = Vec::new();
        for folder in FOLDERS.into_iter().chain([lazymail_imap::SETTINGS_FOLDER]) {
            commands.push(format!("SELECT \"{folder}\""));
            commands.push(r"STORE 1:* +FLAGS.SILENT (\Deleted)".to_string());
            commands.push("EXPUNGE".to_string());
        }
        self.raw(&commands);
    }
}

fn mail(from: &str, subject: &str, extra: &str) -> String {
    format!(
        "From: {from}\r\nTo: alice@example.test\r\nSubject: {subject}\r\n\
         Date: Tue, 03 Jan 2023 10:00:00 +0000\r\nMessage-ID: <{}@example.test>\r\n{extra}\
         Content-Type: text/plain; charset=utf-8\r\n\r\nbody of {subject}\r\n",
        unique()
    )
}

fn unique() -> String {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    format!(
        "{ms}.{}",
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// The model: answers a look by the sender's address, and anything else with what it was
/// given.
struct Model {
    senders: Vec<(&'static str, &'static str)>,
    rule: Value,
    delay: Duration,
}

fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
        Value::Object(o) => o.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

impl Respond for Model {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let mut texts = Vec::new();
        strings(&body["messages"], &mut texts);
        let text = texts.join("\n");
        let answer = if text.contains("<item n=\"") {
            let answers: Vec<Value> = text
                .split("<item n=\"")
                .skip(1)
                .map(|part| {
                    let n: u64 = part.split('"').next().unwrap().parse().unwrap();
                    let title = part
                        .split("<title>")
                        .nth(1)
                        .and_then(|t| t.split("</title>").next())
                        .unwrap_or_default();
                    let category = self
                        .senders
                        .iter()
                        .find(|(a, _)| title.contains(a))
                        .map_or("Unsure", |(_, c)| c);
                    json!({"n": n, "category": category, "mixed": false})
                })
                .collect();
            json!({ "senders": answers })
        } else {
            self.rule.clone()
        };
        ResponseTemplate::new(200)
            .set_body_json(json!({
                "content": [{"type": "text", "text": answer.to_string()}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 100, "output_tokens": 20}
            }))
            .set_delay(self.delay)
    }
}

struct Env {
    rt: Runtime,
    server: MockServer,
    dir: TempDir,
    time: Time,
}

impl Env {
    fn new(model: Model) -> Env {
        let rt = Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start());
        rt.block_on(
            Mock::given(method("POST"))
                .and(path("/v1/messages"))
                .respond_with(model)
                .mount(&server),
        );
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

    fn model_calls(&self) -> usize {
        self.rt
            .block_on(self.server.received_requests())
            .unwrap()
            .len()
    }
}

/// Adds the account, makes the mock model the engine for the given tasks, and allows it to read
/// the account's mail when `allow` is set.
fn start(s: &Servers, core: &Core, tasks: &[&str], allow: bool) -> String {
    let id = core.add_account(s.setup()).unwrap().account.id;
    let engine = core
        .ai_add_engine(AiEngineSpec {
            provider: AiProvider::Anthropic,
            label: String::new(),
            model: "claude-haiku-5-5".into(),
            address: None,
            key: Some("sk-ant-test-key-0123456789".into()),
            confirmed_plain_http: false,
        })
        .unwrap();
    for t in tasks {
        core.ai_set_task_engine(t.to_string(), Some(engine.id.clone()))
            .unwrap();
    }
    core.ai_set_account_allows_cloud(id.clone(), allow).unwrap();
    id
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

fn in_folder(core: &Core, id: &str, name: &str) -> Vec<lazymail_core::MessageSummary> {
    let folder = core
        .folders(id.to_string())
        .unwrap()
        .into_iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no folder {name}"));
    core.messages(id.to_string(), folder.id, 0, 100).unwrap()
}

fn rule(name: &str, from: &str, account: Option<&str>, actions: Vec<RuleAction>) -> RuleInfo {
    RuleInfo {
        id: String::new(),
        name: name.into(),
        enabled: true,
        on_server: false,
        conditions: RuleConditions {
            from: vec![from.into()],
            account_address: account.map(str::to_string),
            ..RuleConditions::default()
        },
        actions,
    }
}

#[test]
#[ignore]
fn a_look_labels_moves_and_undoes_through_the_facade() {
    let s = servers();
    let env = Env::new(Model {
        senders: vec![
            ("shop@shop.example", "Receipts"),
            ("news@brief.example", "Newsletters"),
            ("pal@friends.example", "Personal"),
        ],
        rule: json!({}),
        delay: Duration::ZERO,
    });
    let core = env.core();
    let events = Events::default();
    core.set_listener(Some(Box::new(events.clone())));
    let id = start(&s, &core, &["organize"], true);

    s.deliver(mail("Shop <shop@shop.example>", "Your order 1", ""));
    s.deliver(mail("Shop <shop@shop.example>", "Your order 2", ""));
    s.deliver(mail("Brief <news@brief.example>", "Brief no. 1", ""));
    s.deliver(mail("Pal <pal@friends.example>", "Saturday?", ""));
    s.deliver(mail("Bank <alerts@chase.com>", "Statement ready", ""));
    core.sync_now(id.clone()).unwrap();

    let settings = core.organize_settings(id.clone()).unwrap();
    assert!(settings.folders.contains(&"Receipts".to_string()));
    assert_eq!(settings.folders.last().map(String::as_str), Some("Unsure"));

    let look = core.organize_look(id.clone()).unwrap();
    assert_eq!(
        (look.asked, look.decided, look.protected),
        (3, 3, 1),
        "{look:?}"
    );
    assert!(env.model_calls() >= 1);
    wait_for(&events, |e| {
        matches!(
            e,
            CoreEvent::OrganizeProgress {
                phase: OrganizePhase::Senders,
                ..
            }
        )
    });

    let plan = core.organize_plan(id.clone()).unwrap();
    let count = |name: &str| {
        plan.folders
            .iter()
            .find(|f| f.name == name)
            .unwrap()
            .messages
    };
    assert_eq!(
        (count("Receipts"), count("Newsletters"), count("Personal")),
        (2, 1, 1)
    );
    assert_eq!(plan.protected, 1);
    let protected = core.organize_protected(id.clone()).unwrap();
    assert_eq!(protected[0].address, "alerts@chase.com");

    let labels = core.organize_apply_labels(id.clone()).unwrap();
    assert_eq!(labels.labelled, 4, "{labels:?}");
    let sample = core
        .organize_sample(id.clone(), "Receipts".into(), 5)
        .unwrap();
    assert_eq!(sample.len(), 2);

    let run = core
        .organize_queue_moves(id.clone(), plan.through)
        .unwrap()
        .unwrap();
    assert_eq!(
        core.organize_unfinished_runs(id.clone()).unwrap()[0].pending,
        4
    );
    let moved = core.organize_run_moves(id.clone(), run).unwrap();
    assert_eq!(
        (moved.moved, moved.failed, moved.pending),
        (4, 0, 0),
        "{moved:?}"
    );
    assert!(core
        .organize_unfinished_runs(id.clone())
        .unwrap()
        .is_empty());
    core.sync_now(id.clone()).unwrap();
    assert_eq!(in_folder(&core, &id, "Receipts").len(), 2);
    assert_eq!(in_folder(&core, &id, "Newsletters").len(), 1);
    let inbox = in_folder(&core, &id, "INBOX");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].from_addr, "alerts@chase.com");

    let batches = core.organize_undo_batches(id.clone()).unwrap();
    assert!(batches.iter().any(|b| b.count == 4), "{batches:?}");
    let report = core.organize_undo_all(id.clone(), Some(run)).unwrap();
    assert!(report.restored >= 4, "{report:?}");
    core.sync_now(id.clone()).unwrap();
    assert_eq!(in_folder(&core, &id, "INBOX").len(), 5);

    // The person's own answer wins, and mail from a sorted sender needs no model.
    core.organize_correct_sender(id.clone(), "pal@friends.example".into(), "Receipts".into())
        .unwrap();
    s.deliver(mail("Pal <pal@friends.example>", "Another", ""));
    core.sync_now(id.clone()).unwrap();
    let calls = env.model_calls();
    let proposals = core.organize_propose(id.clone()).unwrap();
    assert_eq!(env.model_calls(), calls);
    assert!(proposals.iter().all(|p| p.known_sender));
    assert_eq!(proposals[0].category, "Receipts");
    let confirmed = core
        .organize_confirm_proposals(id.clone(), vec![proposals[0].message_id])
        .unwrap()
        .unwrap();
    core.organize_run_moves(id.clone(), confirmed).unwrap();
    core.sync_now(id.clone()).unwrap();
    assert!(in_folder(&core, &id, "Receipts")
        .iter()
        .any(|m| m.subject == "Another"));
}

#[test]
#[ignore]
fn the_folder_set_and_the_protected_list_can_be_edited() {
    let s = servers();
    let env = Env::new(Model {
        senders: vec![("shop@shop.example", "Receipts")],
        rule: json!({}),
        delay: Duration::ZERO,
    });
    let core = env.core();
    let id = start(&s, &core, &["organize"], true);
    s.deliver(mail("Shop <shop@shop.example>", "Your order 1", ""));
    core.sync_now(id.clone()).unwrap();

    let after = core
        .organize_add_folder(id.clone(), "Garden".into())
        .unwrap();
    assert!(after.folders.contains(&"Garden".to_string()));
    let after = core
        .organize_rename_folder(id.clone(), "Garden".into(), "Allotment".into())
        .unwrap();
    assert!(after.folders.contains(&"Allotment".to_string()));
    let after = core
        .organize_remove_folder(id.clone(), "Allotment".into())
        .unwrap();
    assert!(!after.folders.contains(&"Allotment".to_string()));
    let after = core
        .organize_protect(id.clone(), "shop.example".into())
        .unwrap();
    assert_eq!(after.protected_add, vec!["shop.example"]);
    assert!(matches!(
        core.organize_remove_folder(id.clone(), "Nowhere".into()),
        Err(CoreError::NotFound { .. })
    ));

    // A protected domain is never asked about.
    let look = core.organize_look(id.clone()).unwrap();
    assert_eq!((look.asked, look.protected), (0, 1), "{look:?}");
    core.organize_unprotect(id.clone(), "shop.example".into())
        .unwrap();
}

#[test]
#[ignore]
fn a_look_stops_when_asked_and_goes_on_when_run_again() {
    let s = servers();
    let env = Env::new(Model {
        senders: vec![],
        rule: json!({}),
        delay: Duration::from_millis(900),
    });
    let core = env.core();
    let id = start(&s, &core, &["organize"], true);
    // More senders than one request holds, so there is a step to stop at.
    for n in 0..30 {
        s.deliver(mail(&format!("Bulk <s{n}@bulk.example>"), "Hello", ""));
    }
    core.sync_now(id.clone()).unwrap();

    let first = std::thread::scope(|scope| {
        let look = scope.spawn(|| core.organize_look(id.clone()).unwrap());
        std::thread::sleep(Duration::from_millis(350));
        core.organize_cancel(id.clone());
        look.join().unwrap()
    });
    assert!(first.stopped, "{first:?}");
    assert_eq!((first.requests, first.decided), (1, 25));
    let second = core.organize_look(id.clone()).unwrap();
    assert!(!second.stopped);
    assert_eq!((second.asked, second.decided), (5, 5), "{second:?}");
}

#[test]
#[ignore]
fn two_jobs_do_not_change_one_account_at_the_same_time() {
    let s = servers();
    let env = Env::new(Model {
        senders: vec![],
        rule: json!({}),
        delay: Duration::from_millis(900),
    });
    let core = env.core();
    let id = start(&s, &core, &["organize", "rules"], true);
    for n in 0..30 {
        s.deliver(mail(&format!("Bulk <s{n}@bulk.example>"), "Hello", ""));
    }
    core.sync_now(id.clone()).unwrap();

    std::thread::scope(|scope| {
        let look = scope.spawn(|| core.organize_look(id.clone()).unwrap());
        std::thread::sleep(Duration::from_millis(350));
        let busy = |e: CoreError| matches!(e, CoreError::Busy { .. });
        assert!(busy(core.rules_run(id.clone()).unwrap_err()));
        assert!(busy(core.organize_look(id.clone()).unwrap_err()));
        assert!(busy(core.organize_apply_labels(id.clone()).unwrap_err()));
        assert!(busy(
            core.archive_sender(id.clone(), "s1@bulk.example".into())
                .unwrap_err()
        ));
        core.organize_cancel(id.clone());
        look.join().unwrap();
    });
    // The look has finished, so the account is free again.
    core.rules_run(id.clone()).unwrap();
}

#[test]
#[ignore]
fn rules_run_on_new_mail_only_on_the_main_computer_and_can_be_undone() {
    let s = servers();
    let env = Env::new(Model {
        senders: vec![],
        rule: json!({
            "name": "Boss mail",
            "from": ["boss@work.example"],
            "actions": [{"do": "flag"}],
            "note": "done"
        }),
        delay: Duration::ZERO,
    });
    let core = env.core();
    let events = Events::default();
    core.set_listener(Some(Box::new(events.clone())));
    let id = start(&s, &core, &["rules", "digest"], false);

    s.deliver(mail("Boss <boss@work.example>", "Old", ""));
    core.sync_now(id.clone()).unwrap();
    let saved = core
        .rule_save(rule(
            "Boss",
            "boss@work.example",
            Some("Alice@Example.test"),
            vec![
                RuleAction::Label {
                    name: "Work".into(),
                },
                RuleAction::Flag,
                RuleAction::MarkRead,
                RuleAction::Notify,
            ],
        ))
        .unwrap();
    assert!(!saved.id.is_empty());
    // The rule names the account by its address, which is the same on every device.
    assert_eq!(
        saved.conditions.account_address.as_deref(),
        Some("alice@example.test")
    );
    assert_eq!(core.rules().unwrap(), vec![saved.clone()]);

    // The first run only notes where the Inbox stands.
    let first = core.rules_run(id.clone()).unwrap();
    assert!(first.first_run);
    assert_eq!(first.changed, 0);

    s.deliver(mail("Boss <boss@work.example>", "Report", ""));
    s.deliver(mail("Pal <pal@friends.example>", "Hello", ""));
    core.sync_now(id.clone()).unwrap();
    let run = core.rules_run(id.clone()).unwrap();
    assert_eq!(run.processed, 2, "{run:?}");
    assert!(run.failed.is_empty(), "{run:?}");
    assert!(run.changed >= 3);
    wait_for(
        &events,
        |e| matches!(e, CoreEvent::RuleNotice { subject, .. } if subject == "Report"),
    );

    let inbox = in_folder(&core, &id, "INBOX");
    let report = inbox.iter().find(|m| m.subject == "Report").unwrap();
    assert!(report.flags.seen && report.flags.flagged);
    let hello = inbox.iter().find(|m| m.subject == "Hello").unwrap();
    assert!(!hello.flags.seen && !hello.flags.flagged);
    let detail = core.message(id.clone(), report.id).unwrap();
    assert!(detail.labels.contains(&"Work".to_string()), "{detail:?}");

    let undo = core.rules_undo_rows(id.clone()).unwrap();
    assert!(undo.len() >= 2, "{undo:?}");
    for row in &undo {
        assert_eq!(
            core.rules_undo(id.clone(), row.entry_id).unwrap(),
            UndoResult::Restored
        );
    }
    let now = core.message(id.clone(), report.id).unwrap();
    assert!(!now.summary.flags.flagged && !now.summary.flags.seen);

    // A main computer that has never held the lease is off, so this device takes the work.
    core.set_main_computer(Some("0123456789abcdef0123456789abcdef".into()))
        .unwrap();
    s.deliver(mail("Boss <boss@work.example>", "Later", ""));
    core.sync_now(id.clone()).unwrap();
    let taken = core.rules_run(id.clone()).unwrap();
    assert_eq!(taken.stopped, None);
    assert_eq!(taken.processed, 1, "{taken:?}");
    core.set_main_computer(None).unwrap();

    // A proposal is only shown; it is not a rule until it is saved.
    let proposal = core
        .rule_propose(id.clone(), "flag mail from the boss".into(), vec![])
        .unwrap();
    assert_eq!(proposal.rule.name, "Boss mail");
    assert_eq!(proposal.rule.actions, vec![RuleAction::Flag]);
    assert_eq!(core.rules().unwrap().len(), 1);
    assert!(core.rule_remove(saved.id.clone()).unwrap());
    assert!(core.rules().unwrap().is_empty());
}

#[test]
#[ignore]
fn unsubscribing_archiving_and_the_digest_work_through_the_facade() {
    let s = servers();
    let env = Env::new(Model {
        senders: vec![],
        rule: json!({}),
        delay: Duration::ZERO,
    });
    let core = env.core();
    let id = start(&s, &core, &["rules", "digest"], false);

    s.deliver(mail(
        "List <list@list.example>",
        "Weekly",
        "List-Unsubscribe: <mailto:leave@list.example?subject=stop>\r\nList-Id: <weekly.list.example>\r\n",
    ));
    s.deliver(mail("Store <promo@store.example>", "Sale 1", ""));
    s.deliver(mail("Store <promo@store.example>", "Sale 2", ""));
    core.sync_now(id.clone()).unwrap();
    let inbox = in_folder(&core, &id, "INBOX");
    let weekly = inbox.iter().find(|m| m.subject == "Weekly").unwrap();

    let offer = core
        .unsubscribe_offer(id.clone(), weekly.id)
        .unwrap()
        .unwrap();
    assert!(matches!(
        offer.methods[0],
        UnsubscribeMethod::Mailto { ref to, .. } if to == "leave@list.example"
    ));
    let done = core.unsubscribe_perform(id.clone(), weekly.id, 0).unwrap();
    let UnsubscribeDone::Queued { .. } = done else {
        panic!("{done:?}");
    };
    assert_eq!(core.outbox(id.clone()).unwrap().len(), 1);
    let plain = inbox.iter().find(|m| m.subject == "Sale 1").unwrap();
    assert_eq!(core.unsubscribe_offer(id.clone(), plain.id).unwrap(), None);

    let offer = core
        .archive_offer(id.clone(), "promo@store.example".into())
        .unwrap();
    assert_eq!((offer.count, offer.kept_flagged), (2, 0));
    let moved = core
        .archive_sender(id.clone(), "promo@store.example".into())
        .unwrap();
    assert_eq!((moved.moved, moved.failed.len()), (2, 0), "{moved:?}");
    core.sync_now(id.clone()).unwrap();
    assert_eq!(in_folder(&core, &id, "Archive").len(), 2);
    // Archiving is the rules' work: its moves are in their Undo list, not the organizer's.
    assert!(core.organize_undo_rows(id.clone()).unwrap().is_empty());
    let undo = core.rules_undo_rows(id.clone()).unwrap();
    assert_eq!(undo.len(), 2);
    assert_eq!(
        core.rules_undo(id.clone(), undo[0].entry_id).unwrap(),
        UndoResult::Restored
    );
    // The account does not allow the engine, so the newsletter is listed without a summary and
    // the model is never asked.
    let (start, end) = (1_672_704_000, 1_672_704_000 + 86_400);
    let built = core
        .digest_build(
            id.clone(),
            "2023-01-03".into(),
            start,
            end,
            PowerState::Mains,
        )
        .unwrap();
    let DigestResult::Built { digest } = built else {
        panic!("{built:?}");
    };
    assert_eq!(digest.entries.len(), 1);
    assert_eq!(digest.entries[0].summary, None);
    assert_eq!(env.model_calls(), 0);
    assert_eq!(
        core.digest_build(
            id.clone(),
            "2023-01-03".into(),
            start,
            end,
            PowerState::Mains
        )
        .unwrap(),
        DigestResult::Exists
    );
    assert_eq!(
        core.digest_days(id.clone(), 10).unwrap(),
        vec!["2023-01-03"]
    );
    assert_eq!(
        core.digest(id.clone(), "2023-01-03".into()).unwrap(),
        Some(digest)
    );
}

#[test]
#[ignore]
fn rules_are_written_to_the_server_after_a_plan_and_listed_read_only() {
    let s = servers();
    let Some(port) = s.sieve else {
        eprintln!("no ManageSieve server; skipped");
        return;
    };
    let env = Env::new(Model {
        senders: vec![],
        rule: json!({}),
        delay: Duration::ZERO,
    });
    let core = env.core();
    core.set_sieve_port_override(Some(port));
    let id = start(&s, &core, &[], false);
    let saved = core
        .rule_save(rule(
            "Brief",
            "news@brief.example",
            Some("alice@example.test"),
            vec![
                RuleAction::Move {
                    folder: "Archive".into(),
                },
                RuleAction::MarkRead,
            ],
        ))
        .unwrap();
    core.sync_now(id.clone()).unwrap();

    let plan = core
        .rules_server_plan(id.clone(), vec![saved.id.clone()], vec![])
        .unwrap();
    assert_eq!(plan.kind, ServerRulesKind::Sieve);
    assert_eq!(plan.rules, vec![saved.id.clone()]);
    assert!(plan.script.unwrap().contains("fileinto"));
    assert!(core.rules_server_filters(id.clone()).unwrap().is_empty());

    core.rules_server_apply(id.clone(), vec![saved.id.clone()], vec![])
        .unwrap();
    let filters = core.rules_server_filters(id.clone()).unwrap();
    assert_eq!(filters.len(), 1);
    assert!(filters[0].ours && filters[0].enabled);
    assert!(core.rules().unwrap()[0].on_server);

    // The server runs it now, so the computer leaves it alone: the next plan keeps it there.
    let plan = core.rules_server_plan(id.clone(), vec![], vec![]).unwrap();
    assert_eq!(plan.rules, vec![saved.id.clone()]);

    // The server's copy would go on running a rule that is changed, turned off or removed here,
    // so none of that is done until the server plan has let it go.
    assert!(core.rule_remove(saved.id.clone()).is_err());
    assert!(core.rule_set_enabled(saved.id.clone(), false).is_err());
    let mut edited = core.rules().unwrap().remove(0);
    edited.name = "Brief again".into();
    assert!(core.rule_save(edited.clone()).is_err());
    // A new rule cannot claim to be on the server either.
    let mut claimed = rule("Claim", "x@example.test", None, vec![RuleAction::Flag]);
    claimed.on_server = true;
    assert!(!core.rule_save(claimed).unwrap().on_server);

    let release = core
        .rules_server_plan(id.clone(), vec![], vec![saved.id.clone()])
        .unwrap();
    assert!(release.rules.is_empty());
    assert_eq!(release.back_to_computer, vec![saved.id.clone()]);
    core.rules_server_apply(id.clone(), vec![], vec![saved.id.clone()])
        .unwrap();
    assert!(core.rules_server_filters(id.clone()).unwrap().is_empty());
    assert!(!core.rules().unwrap()[0].on_server);
    edited.on_server = false;
    assert_eq!(core.rule_save(edited).unwrap().name, "Brief again");
    assert!(core.rule_remove(saved.id).unwrap());

    clean_sieve(port, &s);
}

#[test]
#[ignore]
fn a_rule_stuck_on_a_server_that_was_edited_can_be_released_here() {
    let s = servers();
    let Some(port) = s.sieve else {
        eprintln!("no ManageSieve server; skipped");
        return;
    };
    let env = Env::new(Model {
        senders: vec![],
        rule: json!({}),
        delay: Duration::ZERO,
    });
    let core = env.core();
    core.set_sieve_port_override(Some(port));
    let id = start(&s, &core, &[], false);
    let saved = core
        .rule_save(rule(
            "Brief",
            "news@brief.example",
            Some("alice@example.test"),
            vec![RuleAction::MarkRead],
        ))
        .unwrap();
    core.sync_now(id.clone()).unwrap();
    core.rules_server_apply(id.clone(), vec![saved.id.clone()], vec![])
        .unwrap();
    edit_sieve(port, &s);

    // The script is not Alazy's any more, so the server plan cannot let the rule go.
    assert!(core
        .rules_server_apply(id.clone(), vec![], vec![saved.id.clone()])
        .is_err());
    assert!(core.rule_remove(saved.id.clone()).is_err());

    let note = core.rule_release_here(saved.id.clone()).unwrap();
    assert!(
        note.contains("alazy") && !note.contains("Outlook"),
        "{note}"
    );
    assert!(!core.rules().unwrap()[0].on_server);
    assert!(core.rule_release_here(saved.id.clone()).is_err());
    assert!(core.rule_remove(saved.id).unwrap());
    clean_sieve(port, &s);
}

#[test]
#[ignore]
fn releasing_a_rule_of_a_sieve_account_releases_the_whole_script() {
    let s = servers();
    let Some(port) = s.sieve else {
        eprintln!("no ManageSieve server; skipped");
        return;
    };
    let env = Env::new(Model {
        senders: vec![],
        rule: json!({}),
        delay: Duration::ZERO,
    });
    let core = env.core();
    core.set_sieve_port_override(Some(port));
    let id = start(&s, &core, &[], false);
    let first = core
        .rule_save(rule(
            "Brief",
            "news@brief.example",
            Some("alice@example.test"),
            vec![RuleAction::MarkRead],
        ))
        .unwrap();
    let second = core
        .rule_save(rule(
            "Shop",
            "shop@example.com",
            Some("alice@example.test"),
            vec![RuleAction::MarkRead],
        ))
        .unwrap();
    core.sync_now(id.clone()).unwrap();
    core.rules_server_apply(
        id.clone(),
        vec![first.id.clone(), second.id.clone()],
        vec![],
    )
    .unwrap();
    edit_sieve(port, &s);

    let note = core.rule_release_here(first.id.clone()).unwrap();
    assert!(
        note.contains("Sieve") && !note.contains("Outlook"),
        "{note}"
    );
    assert!(note.contains("Brief") && note.contains("Shop"), "{note}");
    assert!(core.rules().unwrap().iter().all(|r| !r.on_server));
    clean_sieve(port, &s);
}

#[test]
#[ignore]
fn releasing_a_rule_without_its_account_releases_every_rule_of_that_address() {
    let s = servers();
    let Some(port) = s.sieve else {
        eprintln!("no ManageSieve server; skipped");
        return;
    };
    let env = Env::new(Model {
        senders: vec![],
        rule: json!({}),
        delay: Duration::ZERO,
    });
    let core = env.core();
    core.set_sieve_port_override(Some(port));
    let id = start(&s, &core, &[], false);
    let first = core
        .rule_save(rule(
            "Brief",
            "news@brief.example",
            Some("alice@example.test"),
            vec![RuleAction::MarkRead],
        ))
        .unwrap();
    let second = core
        .rule_save(rule(
            "Shop",
            "shop@example.com",
            Some("alice@example.test"),
            vec![RuleAction::MarkRead],
        ))
        .unwrap();
    core.sync_now(id.clone()).unwrap();
    core.rules_server_apply(
        id.clone(),
        vec![first.id.clone(), second.id.clone()],
        vec![],
    )
    .unwrap();
    clean_sieve(port, &s);
    core.remove_account(id).unwrap();

    let note = core.rule_release_here(first.id.clone()).unwrap();
    assert!(note.contains("Brief") && note.contains("Shop"), "{note}");
    assert!(core.rules().unwrap().iter().all(|r| !r.on_server));
}

/// A ManageSieve sign-in like the core's.
async fn sieve_session(port: u16, s: &Servers) -> lazymail_rules::ManageSieve {
    use lazymail_rules::{ManageSieve, Transport};
    let tls = Arc::new(
        rustls::ClientConfig::builder_with_provider(
            rustls::crypto::aws_lc_rs::default_provider().into(),
        )
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert))
        .with_no_client_auth(),
    );
    ManageSieve::connect(
        &s.imap.0,
        port,
        Transport::StartTls,
        &tls,
        "alice",
        "alice-pass",
    )
    .await
    .unwrap()
}

/// Removes the script the test wrote, with the same sign-in the core used.
fn clean_sieve(port: u16, s: &Servers) {
    let rt = Runtime::new().unwrap();
    rt.block_on(async {
        let mut c = sieve_session(port, s).await;
        let _ = c.set_active("").await;
        for script in c.list().await.unwrap() {
            c.delete(&script.name).await.unwrap();
        }
        c.logout().await;
    });
}

/// Changes Alazy's script on the server the way the person's own edit in a web page would.
fn edit_sieve(port: u16, s: &Servers) {
    let rt = Runtime::new().unwrap();
    rt.block_on(async {
        let mut c = sieve_session(port, s).await;
        c.put(
            "alazy",
            "# edited by hand
keep;
",
        )
        .await
        .unwrap();
        c.logout().await;
    });
}

#[derive(Debug)]
struct AnyCert;

impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[test]
fn organizer_calls_on_an_unknown_account_say_so() {
    let dir = TempDir::new().unwrap();
    let core = open(dir.path(), "laptop", &Time::now());
    assert!(matches!(
        core.organize_plan("nope".into()),
        Err(CoreError::NotFound { .. })
    ));
    assert!(matches!(
        core.rules_undo_rows("nope".into()),
        Err(CoreError::NotFound { .. })
    ));
}
