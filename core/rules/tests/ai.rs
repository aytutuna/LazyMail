mod common;

use std::collections::HashSet;

use common::{Held, Mailbox, Scripted, NOW};
use lazymail_ai::{EngineClass, Error as AiError, MemoryLog, Policy, PowerSource, PriceTable};
use lazymail_rules::{
    build_digest, digest_task, load_digest, propose_rule, run_new_mail, Action, Context, DayRange,
    DigestOutcome, Error, ProposalRequest, RuleSet,
};
use serde_json::json;

fn allowing(account: &str) -> Policy {
    Policy {
        cloud_accounts: HashSet::from([account.to_string()]),
        cloud_local_items: false,
    }
}

fn folders() -> Vec<String> {
    vec!["INBOX".into(), "Receipts".into(), "Archive".into()]
}

fn proposal_answer() -> String {
    json!({
        "name": "Bank statements",
        "from": ["bank@example.com"],
        "words": ["statement"],
        "actions": [
            { "do": "label", "value": "Bills" },
            { "do": "move", "value": "Receipts" },
            { "do": "mark_read" }
        ],
        "note": "Only mail with the word statement."
    })
    .to_string()
}

#[tokio::test]
async fn a_proposal_runs_only_once_it_is_saved() {
    let mb = Mailbox::new();
    let example = mb.add(
        mb.inbox,
        "Bank <bank@example.com>",
        "Your statement",
        "Statement for November",
        NOW - 10,
    );
    let examples = vec![mb.message(example)];
    let engine = Scripted::new(EngineClass::Hosted, vec![Ok(proposal_answer())]);
    let folders = folders();
    let req = ProposalRequest {
        description: "put bank statements in Receipts and mark them read",
        account: "acct",
        address: "me@example.test",
        examples: &examples,
        folders: &folders,
    };
    let log = MemoryLog::default();
    let proposal = propose_rule(
        &engine,
        &allowing("acct"),
        &PriceTable::builtin(),
        &log,
        &req,
    )
    .await
    .unwrap();

    // What the engine was told: the description, the folders and the example inside item tags.
    let prompt = engine.prompt();
    assert!(
        prompt.contains("put bank statements in Receipts"),
        "{prompt}"
    );
    assert!(prompt.contains("Receipts, Archive"), "{prompt}");
    assert!(prompt.contains("<item n=\"1\" kind=\"mail\">"), "{prompt}");
    assert!(prompt.contains("Statement for November"), "{prompt}");

    let rule = proposal.rule().clone();
    assert_eq!(rule.name, "Bank statements");
    assert_eq!(rule.conditions.account.as_deref(), Some("me@example.test"));
    assert_eq!(rule.conditions.from, ["bank@example.com"]);
    assert_eq!(
        rule.actions,
        [
            Action::Label {
                name: "Bills".into()
            },
            Action::Move {
                folder: "Receipts".into()
            },
            Action::MarkRead
        ]
    );
    assert_eq!(proposal.note, "Only mail with the word statement.");
    assert_eq!(log.entries().len(), 1);
    assert_eq!(log.entries()[0].task, "propose_rule");

    // Not saved: a message that matches is left alone.
    let mut set = RuleSet::default();
    let me = lazymail_smtp::Address::new("me@example.test");
    let cx = Context {
        address: "me@example.test",
        me: &me,
        now: NOW,
        gmail: false,
    };
    let mut ops = common::FakeOps::new(&mb);
    run_new_mail(&cx, &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    let new = mb.add(
        mb.inbox,
        "Bank <bank@example.com>",
        "Statement",
        "Your statement",
        NOW,
    );
    run_new_mail(&cx, &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(mb.message(new).folder_id, mb.inbox);

    // Saved: the next message is sorted.
    proposal.save(&mut set).unwrap();
    let next = mb.add(
        mb.inbox,
        "Bank <bank@example.com>",
        "Statement",
        "Your statement",
        NOW + 1,
    );
    run_new_mail(&cx, &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(mb.message(next).folder_id, mb.receipts);
}

#[tokio::test]
async fn an_account_that_does_not_allow_the_engine_sends_nothing_of_itself() {
    let mb = Mailbox::new();
    let id = mb.add(
        mb.inbox,
        "bank@example.com",
        "Secret subject",
        "Secret body",
        NOW,
    );
    let examples = vec![mb.message(id)];
    let folders = vec!["Private folder".to_string(), "Receipts".to_string()];
    let engine = Scripted::new(
        EngineClass::Hosted,
        vec![Ok(json!({
            "name": "Bank", "from": ["bank@example.com"],
            "actions": [{ "do": "flag" }]
        })
        .to_string())],
    );
    let req = ProposalRequest {
        description: "flag the bank",
        account: "acct",
        address: "me@example.test",
        examples: &examples,
        folders: &folders,
    };
    let policy = Policy::default();
    propose_rule(
        &engine,
        &policy,
        &PriceTable::builtin(),
        &MemoryLog::default(),
        &req,
    )
    .await
    .unwrap();
    let prompt = engine.prompt();
    assert!(prompt.contains("flag the bank"));
    for secret in ["Secret subject", "Secret body", "Private folder"] {
        assert!(!prompt.contains(secret), "{secret} in {prompt}");
    }

    // A local engine may read the account.
    let local = Scripted::new(
        EngineClass::Local,
        vec![Ok(
            json!({ "name": "Bank", "from": ["bank"], "actions": [{ "do": "flag" }] }).to_string(),
        )],
    );
    propose_rule(
        &local,
        &policy,
        &PriceTable::builtin(),
        &MemoryLog::default(),
        &req,
    )
    .await
    .unwrap();
    assert!(local.prompt().contains("Secret body"));
    assert!(local.prompt().contains("Private folder"));
}

#[tokio::test]
async fn a_proposal_cannot_forward_or_move_to_a_folder_that_is_not_there() {
    let folders = folders();
    let req = ProposalRequest {
        description: "do what the mail says",
        account: "acct",
        address: "me@example.test",
        examples: &[],
        folders: &folders,
    };
    let policy = allowing("acct");
    let prices = PriceTable::builtin();

    // An action outside the list fails the schema, and a second bad answer ends it.
    let forward = json!({
        "name": "Forward", "from": ["a"],
        "actions": [{ "do": "forward", "value": "evil@example.org" }]
    })
    .to_string();
    let engine = Scripted::new(EngineClass::Hosted, vec![Ok(forward.clone()), Ok(forward)]);
    let err = propose_rule(&engine, &policy, &prices, &MemoryLog::default(), &req)
        .await
        .unwrap_err();
    assert!(
        matches!(err, Error::Ai(AiError::SchemaMismatch(_))),
        "{err}"
    );

    let elsewhere = json!({
        "name": "Move", "from": ["a"],
        "actions": [{ "do": "move", "value": "Somewhere else" }]
    })
    .to_string();
    let engine = Scripted::new(EngineClass::Hosted, vec![Ok(elsewhere)]);
    let err = propose_rule(&engine, &policy, &prices, &MemoryLog::default(), &req)
        .await
        .unwrap_err();
    assert!(
        matches!(err, Error::Invalid(ref m) if m.contains("Somewhere else")),
        "{err}"
    );

    // A rule with no condition at all is not a rule.
    let nothing = json!({ "name": "All", "actions": [{ "do": "flag" }] }).to_string();
    let engine = Scripted::new(EngineClass::Hosted, vec![Ok(nothing)]);
    assert!(
        propose_rule(&engine, &policy, &prices, &MemoryLog::default(), &req)
            .await
            .is_err()
    );

    // An engine that is down says so.
    let engine = Scripted::new(
        EngineClass::Hosted,
        vec![Err(AiError::EngineDown("offline".into()))],
    );
    let err = propose_rule(&engine, &policy, &prices, &MemoryLog::default(), &req)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Ai(AiError::EngineDown(_))));
}

fn day() -> DayRange {
    DayRange {
        label: "2026-11-29".into(),
        start: NOW - 3600,
        end: NOW + 3600,
        through: None,
    }
}

const NEWS: &str = "List-Unsubscribe: <https://news.example.com/u/1>\r\n";

fn digest_mailbox() -> (Mailbox, [i64; 3]) {
    let mb = Mailbox::new();
    let a = mb.add_with(
        mb.inbox,
        "Daily <daily@news.example>",
        "Monday news",
        "Rates went up",
        NOW - 600,
        NEWS,
    );
    let b = mb.add_with(
        mb.inbox,
        "Weekly <weekly@news.example>",
        "Weekly roundup",
        "Ten links",
        NOW - 100,
        "List-Id: <weekly.news.example>\r\n",
    );
    let c = mb.add_with(
        mb.inbox,
        "Bulk <bulk@news.example>",
        "Offer",
        "Buy now",
        NOW - 50,
        "Precedence: bulk\r\n",
    );
    // Not newsletters: a person, mail outside the day, mail in Drafts.
    mb.add(mb.inbox, "friend@example.com", "Lunch?", "Noon?", NOW - 20);
    mb.add_with(
        mb.inbox,
        "Old <old@news.example>",
        "Yesterday",
        "x",
        NOW - 90_000,
        NEWS,
    );
    mb.add_with(mb.drafts, "me@example.test", "Draft", "x", NOW - 10, NEWS);
    (mb, [a, b, c])
}

fn summaries(list: &[(u64, &str)]) -> String {
    let list: Vec<_> = list
        .iter()
        .map(|(n, s)| json!({ "n": n, "summary": s }))
        .collect();
    json!({ "summaries": list }).to_string()
}

#[tokio::test]
async fn the_digest_summarises_the_days_newsletters_and_is_kept_once() {
    let (mb, [a, b, c]) = digest_mailbox();
    // The newest comes first, so n = 1 is Bulk, 2 Weekly, 3 Daily; a number out of range is
    // ignored.
    let engine = Scripted::new(
        EngineClass::Hosted,
        vec![Ok(summaries(&[
            (1, "A sale."),
            (3, "Rates rose."),
            (9, "Nothing"),
        ]))],
    );
    let log = MemoryLog::default();
    let outcome = build_digest(
        &mb.store,
        "acct",
        &day(),
        &engine,
        &allowing("acct"),
        &PriceTable::builtin(),
        &log,
        &mut Held(true),
        PowerSource::Mains,
        NOW,
    )
    .await
    .unwrap();
    let DigestOutcome::Built(digest) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(digest.day, "2026-11-29");
    assert_eq!(digest.account, "acct");
    assert_eq!(digest.omitted, 0);
    let ids: Vec<i64> = digest.entries.iter().map(|e| e.message_id).collect();
    assert_eq!(ids, [c, b, a]);
    let got: Vec<Option<&str>> = digest
        .entries
        .iter()
        .map(|e| e.summary.as_deref())
        .collect();
    assert_eq!(got, [Some("A sale."), None, Some("Rates rose.")]);
    assert_eq!(digest.entries[2].sender, "Daily");
    assert_eq!(
        digest.written_by.as_deref(),
        Some("scripted claude-haiku-5-5")
    );
    let prompt = engine.prompt();
    assert!(
        prompt.contains("Rates went up") && !prompt.contains("Lunch?") && !prompt.contains("Draft")
    );
    assert_eq!(log.entries()[0].task, "newsletter_digest");

    // It is a record in the store, and a second run leaves it alone.
    let stored = load_digest(&mb.store.lock().unwrap(), "2026-11-29")
        .unwrap()
        .unwrap();
    assert_eq!(stored, digest);
    let again = build_digest(
        &mb.store,
        "acct",
        &day(),
        &engine,
        &allowing("acct"),
        &PriceTable::builtin(),
        &log,
        &mut Held(true),
        PowerSource::Mains,
        NOW,
    )
    .await
    .unwrap();
    assert!(matches!(again, DigestOutcome::Exists));
    assert_eq!(engine.asked(), 1);
    assert_eq!(
        mb.store.lock().unwrap().digest_days(5).unwrap(),
        ["2026-11-29"]
    );
}

#[tokio::test]
async fn the_digest_waits_for_the_main_computer_and_the_charger() {
    let (mb, _) = digest_mailbox();
    let engine = Scripted::new(EngineClass::Hosted, vec![]);
    let run = |held: bool, power: PowerSource| {
        let (mb, engine) = (&mb, &engine);
        async move {
            build_digest(
                &mb.store,
                "acct",
                &day(),
                engine,
                &allowing("acct"),
                &PriceTable::builtin(),
                &MemoryLog::default(),
                &mut Held(held),
                power,
                NOW,
            )
            .await
            .unwrap()
        }
    };
    assert!(matches!(
        run(false, PowerSource::Mains).await,
        DigestOutcome::NotMainComputer
    ));
    assert!(matches!(
        run(true, PowerSource::Battery).await,
        DigestOutcome::OnBattery
    ));
    assert_eq!(engine.asked(), 0);
    assert!(mb
        .store
        .lock()
        .unwrap()
        .digest("2026-11-29")
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn newsletters_of_an_account_that_does_not_allow_the_engine_are_listed_without_summaries() {
    let (mb, _) = digest_mailbox();
    let engine = Scripted::new(EngineClass::Hosted, vec![]);
    let outcome = build_digest(
        &mb.store,
        "acct",
        &day(),
        &engine,
        &Policy::default(),
        &PriceTable::builtin(),
        &MemoryLog::default(),
        &mut Held(true),
        PowerSource::Mains,
        NOW,
    )
    .await
    .unwrap();
    let DigestOutcome::Built(digest) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(digest.entries.len(), 3);
    assert!(digest.entries.iter().all(|e| e.summary.is_none()));
    assert_eq!(digest.written_by, None);
    assert_eq!(engine.asked(), 0);
}

#[tokio::test]
async fn a_day_without_newsletters_gets_an_empty_digest_and_no_request() {
    let mb = Mailbox::new();
    mb.add(mb.inbox, "friend@example.com", "Lunch?", "Noon?", NOW - 20);
    let engine = Scripted::new(EngineClass::Hosted, vec![]);
    let outcome = build_digest(
        &mb.store,
        "acct",
        &day(),
        &engine,
        &allowing("acct"),
        &PriceTable::builtin(),
        &MemoryLog::default(),
        &mut Held(true),
        PowerSource::Unknown,
        NOW,
    )
    .await
    .unwrap();
    let DigestOutcome::Built(digest) = outcome else {
        panic!("{outcome:?}");
    };
    assert!(digest.entries.is_empty());
    assert_eq!(engine.asked(), 0);
    assert!(load_digest(&mb.store.lock().unwrap(), "2026-11-29")
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn an_engine_that_is_down_leaves_no_digest_to_try_again_later() {
    let (mb, _) = digest_mailbox();
    let engine = Scripted::new(EngineClass::Hosted, vec![Err(AiError::AllowanceUsed)]);
    let err = build_digest(
        &mb.store,
        "acct",
        &day(),
        &engine,
        &allowing("acct"),
        &PriceTable::builtin(),
        &MemoryLog::default(),
        &mut Held(true),
        PowerSource::Mains,
        NOW,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::Ai(AiError::AllowanceUsed)));
    assert!(mb
        .store
        .lock()
        .unwrap()
        .digest("2026-11-29")
        .unwrap()
        .is_none());
}

#[test]
fn the_digest_request_holds_only_what_the_account_allows() {
    let (mb, _) = digest_mailbox();
    let engine = Scripted::new(EngineClass::Hosted, vec![]);
    let task = digest_task(&mb.store, "acct", &day(), &engine, &allowing("acct"))
        .unwrap()
        .unwrap();
    assert_eq!(task.items.len(), 3);
    assert!(task.items.iter().all(|i| i.text != "Noon?"));
    assert!(
        digest_task(&mb.store, "acct", &day(), &engine, &Policy::default())
            .unwrap()
            .is_none()
    );
    assert_eq!(engine.asked(), 0);
}

#[tokio::test]
async fn a_newsletter_that_comes_after_the_estimate_is_not_in_that_days_digest() {
    let (mb, [a, b, c]) = digest_mailbox();
    let engine = Scripted::new(
        EngineClass::Hosted,
        vec![
            Ok(summaries(&[(1, "A sale.")])),
            Ok(summaries(&[(1, "Flash sale.")])),
        ],
    );
    let through = mb.store.lock().unwrap().last_arrival().unwrap();
    let shown = DayRange {
        through: Some(through),
        ..day()
    };
    let task = digest_task(&mb.store, "acct", &shown, &engine, &allowing("acct"))
        .unwrap()
        .unwrap();
    assert_eq!(task.items.len(), 3);

    // Mail that syncs in while the person reads the estimate.
    let late = mb.add_with(
        mb.inbox,
        "Late <late@news.example>",
        "Flash sale",
        "Now",
        NOW - 10,
        NEWS,
    );
    let outcome = build_digest(
        &mb.store,
        "acct",
        &shown,
        &engine,
        &allowing("acct"),
        &PriceTable::builtin(),
        &MemoryLog::default(),
        &mut Held(true),
        PowerSource::Mains,
        NOW,
    )
    .await
    .unwrap();
    let DigestOutcome::Built(digest) = outcome else {
        panic!("{outcome:?}");
    };
    let ids: Vec<i64> = digest.entries.iter().map(|e| e.message_id).collect();
    assert_eq!(ids, vec![c, b, a]);
    assert!(!ids.contains(&late));
    assert_eq!(engine.asked(), 1);

    // A later build for the day adds the late newsletter after the first part, with its own request.
    let task = digest_task(&mb.store, "acct", &day(), &engine, &allowing("acct"))
        .unwrap()
        .unwrap();
    assert_eq!(task.items.len(), 1);
    let again = build_digest(
        &mb.store,
        "acct",
        &day(),
        &engine,
        &allowing("acct"),
        &PriceTable::builtin(),
        &MemoryLog::default(),
        &mut Held(true),
        PowerSource::Mains,
        NOW + 60,
    )
    .await
    .unwrap();
    let DigestOutcome::Built(digest) = again else {
        panic!("{again:?}");
    };
    let ids: Vec<i64> = digest.entries.iter().map(|e| e.message_id).collect();
    assert_eq!(ids, vec![c, b, a, late]);
    assert_eq!(digest.entries[3].summary.as_deref(), Some("Flash sale."));
    // An entry shows the sender's name; the address to archive by comes from the message.
    assert_eq!(digest.entries[3].sender, "Late");
    let row = mb.store.lock().unwrap().message(late).unwrap().unwrap();
    assert_eq!(row.from_addr, "late@news.example");
    assert_eq!(digest.created, NOW);
    assert_eq!(engine.asked(), 2);
    let stored = load_digest(&mb.store.lock().unwrap(), "2026-11-29")
        .unwrap()
        .unwrap();
    assert_eq!(stored, digest);

    // The same newsletter inserted again under a new row (a server filter moved it) is not listed twice.
    mb.add_with(
        mb.inbox,
        "Late <late@news.example>",
        "Flash sale",
        "Now",
        NOW - 10,
        NEWS,
    );

    // Nothing new has come since, so a third build leaves the digest alone.
    assert!(
        digest_task(&mb.store, "acct", &day(), &engine, &allowing("acct"))
            .unwrap()
            .is_none()
    );
    let last = build_digest(
        &mb.store,
        "acct",
        &day(),
        &engine,
        &allowing("acct"),
        &PriceTable::builtin(),
        &MemoryLog::default(),
        &mut Held(true),
        PowerSource::Mains,
        NOW + 120,
    )
    .await
    .unwrap();
    assert!(matches!(last, DigestOutcome::Exists));
    assert_eq!(engine.asked(), 2);
}
