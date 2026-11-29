//! Speed of the organizer's own work, with an engine that answers after a fixed delay, on a
//! generated mailbox. The model's time is not in these numbers; plan section 6's targets are
//! for a real model and are not checked here.

mod common;

use std::time::{Duration, Instant};

use common::*;
use lazymail_organize::{Config, LabelKind, Organizer};
use lazymail_store::{NewMessage, Scope};

const CATEGORIES: &[&str] = &[
    "Receipts",
    "Bills",
    "Banking",
    "Newsletters",
    "Promotions",
    "Accounts and security",
    "Travel",
    "School",
    "Work",
    "Personal",
];

fn category_of(addr: &str) -> usize {
    addr.trim_start_matches('s')
        .split('@')
        .next()
        .unwrap()
        .parse::<usize>()
        .unwrap()
        % CATEGORIES.len()
}

fn generate(env: &Env, emails: usize, senders: usize) {
    let s = env.store.lock().unwrap();
    s.atomic(|s| {
        for i in 0..emails {
            let sender = i % senders;
            s.insert_message(&NewMessage {
                folder_id: env.inbox,
                uid: Some(i as u32 + 1),
                message_id: Some(format!("g{i}@gen.example")),
                subject: format!("Message {i} from sender {sender}"),
                from_name: format!("Sender {sender}"),
                from_addr: format!("s{sender}@gen.example"),
                to: "me@example.test".into(),
                date: 1_700_000_000 + i as i64,
                body_text: Some(format!(
                    "This is generated message number {i}. It has a few sentences so that the \
                     preview and the search index have something to hold. Sender {sender}."
                )),
                ..Default::default()
            })?;
        }
        Ok(())
    })
    .unwrap();
}

async fn run(emails: usize, senders: usize, latency: Duration) {
    let env = env();
    let started = Instant::now();
    generate(&env, emails, senders);
    let generated = started.elapsed();

    // Every twentieth sender is mixed, so the second pass has work too.
    let engine = sorting(
        |addr| {
            let n: usize = addr
                .trim_start_matches('s')
                .split('@')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            (CATEGORIES[category_of(addr)], n.is_multiple_of(20))
        },
        |_| "Work",
    )
    .with_latency(latency);
    let p = parts();
    let o = Organizer::new(ACCOUNT, &env.store, Config::default()).unwrap();
    let scope = Scope::Folders(vec![env.inbox]);

    let t = Instant::now();
    let look = o
        .look(&p.ai(&engine), &scope, 1, &stop(), &mut |_| {})
        .await
        .unwrap();
    let look_time = t.elapsed();

    let t = Instant::now();
    let plan = o.plan(&scope).unwrap();
    let plan_time = t.elapsed();

    let mut mb = FakeMailbox::new(&env.store, LabelKind::Keyword);
    let t = Instant::now();
    let labels = o
        .apply_labels(&mut mb, &plan, 2, &stop(), &mut |_| {})
        .await
        .unwrap();
    let label_time = t.elapsed();

    let t = Instant::now();
    let run = o.queue_moves(&plan).unwrap().unwrap();
    let moves = o
        .run_moves(&mut mb, run, 3, &stop(), &mut |_| {})
        .await
        .unwrap();
    let move_time = t.elapsed();

    let t = Instant::now();
    let undone = o
        .undo_all(&mut mb, Some(run), 4, &stop(), &mut |_| {})
        .await
        .unwrap();
    let undo_time = t.elapsed();

    println!(
        "{emails} emails, {senders} senders, engine delay {latency:?}\n  \
         generate {generated:?}\n  \
         look {look_time:?} ({} requests, {} senders asked, {} mixed, {} single emails)\n  \
         plan {plan_time:?} ({} items)\n  \
         labels {label_time:?} ({} labelled)\n  \
         moves {move_time:?} ({} moved)\n  \
         undo all {undo_time:?} ({} restored)\n  \
         everything except the delay: {:?}",
        look.requests,
        look.asked,
        look.mixed,
        look.emails,
        plan.items.len(),
        labels.labelled,
        moves.moved,
        undone.restored,
        look_time + plan_time + label_time + move_time + undo_time - latency * look.requests,
    );

    assert_eq!(look.asked, senders);
    assert_eq!(look.unanswered, 0);
    assert_eq!(plan.items.len(), emails);
    assert_eq!(labels.labelled as usize, emails);
    assert_eq!(moves.moved as usize, emails);
    assert_eq!(undone.restored as usize, emails);
    assert!(undone.skipped.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn five_thousand_emails() {
    run(5_000, 500, Duration::from_millis(20)).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "25,000 emails take a minute or two; run with --include-ignored"]
async fn twenty_five_thousand_emails() {
    run(25_000, 2_500, Duration::from_millis(50)).await;
}
