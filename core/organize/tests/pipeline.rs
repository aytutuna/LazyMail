mod common;

use std::sync::atomic::Ordering;

use common::*;
use lazymail_ai::Error as AiError;
use lazymail_organize::{
    Config, Error, LabelKind, Organizer, Phase, UndoOutcome, UndoStage, Why, UNSURE,
};
use lazymail_store::{Flags, Scope};

struct Shop {
    env: Env,
    receipts: Vec<i64>,
    news: Vec<i64>,
    bank: Vec<i64>,
    friend: Vec<i64>,
    mixed_receipts: Vec<i64>,
    mixed_sales: Vec<i64>,
    flagged_sender: Vec<i64>,
    one_flagged: Vec<i64>,
    mystery: Vec<i64>,
}

fn shop() -> Shop {
    let env = env();
    let i = env.inbox;
    let mut date = 1_000;
    let mut add = |from: &str, subject: &str, flags: Flags| {
        date += 10;
        env.add_with(i, from, subject, "body text here", date, flags)
    };
    let seen = Flags {
        seen: true,
        ..Flags::default()
    };
    let flagged = Flags {
        flagged: true,
        ..Flags::default()
    };
    let receipts = vec![
        add(
            "receipts@shopmart.example",
            "Your order 1001",
            Flags::default(),
        ),
        add("receipts@shopmart.example", "Your order 1002", seen),
        add(
            "receipts@shopmart.example",
            "Your order 1003",
            Flags::default(),
        ),
    ];
    let news = (1..=4)
        .map(|n| {
            add(
                "news@dailybrief.example",
                &format!("Brief no. {n}"),
                Flags::default(),
            )
        })
        .collect();
    let bank = vec![
        add("alerts@chase.com", "Statement ready", Flags::default()),
        add("alerts@chase.com", "Balance alert", Flags::default()),
    ];
    let friend = vec![
        add("pal@friends.example", "Saturday?", Flags::default()),
        add("pal@friends.example", "Photos", seen),
    ];
    let mixed_receipts = vec![
        add(
            "hello@bluepine.example",
            "Receipt for your order",
            Flags::default(),
        ),
        add(
            "hello@bluepine.example",
            "Receipt for your order",
            Flags::default(),
        ),
    ];
    let mixed_sales = vec![
        add("hello@bluepine.example", "Weekend sale", Flags::default()),
        add(
            "hello@bluepine.example",
            "Sale ends tonight",
            Flags::default(),
        ),
    ];
    let flagged_sender = (1..=3)
        .map(|n| add("boss@work.example", &format!("Task {n}"), flagged))
        .collect();
    let one_flagged = vec![
        add("deals@bigdeals.example", "Deal one", Flags::default()),
        add("deals@bigdeals.example", "Deal two", flagged),
        add("deals@bigdeals.example", "Deal three", Flags::default()),
    ];
    let mystery = vec![
        add("x1@odd.example", "Hmm", Flags::default()),
        add("x1@odd.example", "Hmm again", Flags::default()),
    ];
    env.sent_to("Pal <pal@friends.example>");
    Shop {
        env,
        receipts,
        news,
        bank,
        friend,
        mixed_receipts,
        mixed_sales,
        flagged_sender,
        one_flagged,
        mystery,
    }
}

fn by_sender(addr: &str) -> (&'static str, bool) {
    match addr.split('@').next().unwrap() {
        "receipts" => ("Receipts", false),
        "news" => ("Newsletters", false),
        "alerts" => ("Banking", false),
        "pal" => ("Personal", false),
        "hello" => ("Promotions", true),
        "deals" => ("Promotions", false),
        "boss" => ("Work", false),
        _ => ("Unsure", false),
    }
}

fn by_subject(subject: &str) -> &'static str {
    if subject.starts_with("Receipt") {
        "Receipts"
    } else {
        "Promotions"
    }
}

fn organizer(shop: &Shop) -> Organizer<'_> {
    Organizer::new(ACCOUNT, &shop.env.store, Config::default()).unwrap()
}

fn scope(shop: &Shop) -> Scope {
    Scope::Folders(vec![shop.env.inbox])
}

async fn look(shop: &Shop, o: &Organizer<'_>, engine: &Script) -> lazymail_organize::LookReport {
    let p = parts();
    o.look(&p.ai(engine), &scope(shop), 100, &stop(), &mut |_| {})
        .await
        .unwrap()
}

#[tokio::test]
async fn one_answer_per_sender_and_single_emails_only_for_mixed_senders() {
    let s = shop();
    let o = organizer(&s);
    let engine = sorting(by_sender, by_subject);
    let report = look(&s, &o, &engine).await;

    // One request for every sender, one for the mixed sender's emails.
    assert_eq!(engine.count(), 2);
    assert_eq!(report.requests, 2);
    assert_eq!((report.asked, report.decided, report.mixed), (5, 5, 1));
    assert_eq!(report.emails, 4);
    // The bank, the person written to, and the sender with every message flagged stay unread
    // by the model.
    assert_eq!(report.protected, 2);
    let seen = engine.seen().join("\n");
    for hidden in ["chase.com", "friends.example", "boss@work.example"] {
        assert!(!seen.contains(hidden), "{hidden} was sent to the model");
    }
    let requests = engine.requests.lock().unwrap();
    let first = &requests[0];
    assert_eq!(first.task, "sort");
    assert!(first.system.contains("Accounts and security"));
    assert!(first.schema.is_some());
    assert_eq!(requests[1].task, "sort_emails");
    assert_eq!(items(&requests[1]).len(), 4);
    assert!(report.usage.input_tokens > 0);
}

#[tokio::test]
async fn the_plan_counts_each_folder_and_leaves_protected_and_flagged_mail_out() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();

    let count = |name: &str| {
        plan.folders
            .iter()
            .find(|f| f.name == name)
            .unwrap()
            .messages
    };
    assert_eq!(count("Receipts"), 3 + 2);
    assert_eq!(count("Newsletters"), 4);
    assert_eq!(count("Promotions"), 2 + 2);
    assert_eq!(count(UNSURE), 2);
    assert_eq!(count("Banking"), 0);
    // A folder that does not exist yet is still counted.
    assert!(plan
        .folders
        .iter()
        .all(|f| f.existing.is_none() || f.name == "Sent"));
    // Bank (2) and written-to (2) are protected; boss's three and the one flagged deal stay.
    assert_eq!(plan.protected, 4);
    assert_eq!(plan.flagged, 3 + 1);
    assert_eq!(plan.undecided, 0);
    let unsure = plan.folders.iter().find(|f| f.name == UNSURE).unwrap();
    assert!(!unsure.moves);
    assert_eq!(plan.items.iter().filter(|i| i.moves).count(), 13);
}

#[tokio::test]
async fn the_queue_holds_the_plan_the_person_saw_and_not_mail_that_came_after() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let shown = plan.items.iter().filter(|i| i.moves).count();

    // More mail from a sorted sender arrives while the person reads the plan.
    let late = s.env.add_with(
        s.env.inbox,
        "receipts@shopmart.example",
        "Your order 1004",
        "body text here",
        2_000,
        Flags::default(),
    );
    let again = o.plan_through(&scope(&s), Some(plan.through)).unwrap();
    assert_eq!(again.items.len(), plan.items.len());
    assert!(again.items.iter().all(|i| i.message_id != late));
    assert!(o
        .plan(&scope(&s))
        .unwrap()
        .items
        .iter()
        .any(|i| i.message_id == late));

    let run = o.queue_moves(&again).unwrap().unwrap();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    let report = o
        .run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(report.moved as usize, shown);
    assert_eq!(s.env.folder_of(late), "INBOX");
}

#[tokio::test]
async fn a_queued_message_that_left_the_inbox_is_not_moved() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let run = o.queue_moves(&plan).unwrap().unwrap();

    // The person filed one of them by hand after confirming.
    let taxes = s
        .env
        .store
        .lock()
        .unwrap()
        .upsert_folder("Taxes", None)
        .unwrap()
        .id;
    let filed = s.receipts[0];
    s.env
        .store
        .lock()
        .unwrap()
        .move_message(filed, taxes, None)
        .unwrap();

    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    let report = o
        .run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!((report.moved, report.skipped), (12, 1));
    assert_eq!(s.env.folder_of(filed), "Taxes");
}

#[tokio::test]
async fn nothing_moves_until_the_moves_are_queued_and_run_and_unread_stays_unread() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    assert!(mb.calls.is_empty());

    let run = o.queue_moves(&plan).unwrap().unwrap();
    let mut seen = Vec::new();
    let report = o
        .run_moves(&mut mb, run, 200, &stop(), &mut |p| seen.push(p))
        .await
        .unwrap();
    assert_eq!(
        (report.moved, report.skipped, report.failed, report.pending),
        (13, 0, 0, 0)
    );
    assert!(seen.iter().all(|p| p.phase == Phase::Moves));

    for id in &s.receipts {
        assert_eq!(s.env.folder_of(*id), "Receipts");
    }
    for id in &s.mixed_receipts {
        assert_eq!(s.env.folder_of(*id), "Receipts");
    }
    for id in &s.mixed_sales {
        assert_eq!(s.env.folder_of(*id), "Promotions");
    }
    for id in &s.news {
        assert_eq!(s.env.folder_of(*id), "Newsletters");
    }
    // Protected, flagged and Unsure mail stays where it was.
    for id in s
        .bank
        .iter()
        .chain(&s.friend)
        .chain(&s.flagged_sender)
        .chain(&s.mystery)
        .chain(&s.one_flagged[1..2])
    {
        assert_eq!(s.env.folder_of(*id), "INBOX");
    }
    // The unread stay unread and the read stay read.
    assert!(!s.env.message(s.receipts[0]).flags.seen);
    assert!(s.env.message(s.receipts[1]).flags.seen);
    // One folder made per category, not per message.
    assert_eq!(
        mb.calls.iter().filter(|c| c.starts_with("create")).count(),
        3
    );
}

#[tokio::test]
async fn undo_all_puts_everything_back_and_lists_what_changed_elsewhere() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    let run = o.queue_moves(&plan).unwrap().unwrap();
    o.run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap();

    let batches = o.undo_batches(300).unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(
        (batches[0].run, batches[0].stage, batches[0].count),
        (run, UndoStage::Moves, 13)
    );

    // Someone else moves one message on, and another is deleted.
    let elsewhere = s
        .env
        .store
        .lock()
        .unwrap()
        .upsert_folder("Archive", None)
        .unwrap()
        .id;
    s.env
        .store
        .lock()
        .unwrap()
        .move_message(s.news[0], elsewhere, Some(77))
        .unwrap();
    s.env
        .store
        .lock()
        .unwrap()
        .delete_message(s.news[1])
        .unwrap();

    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    let report = o
        .undo_all(&mut mb, Some(run), 300, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(report.restored, 11);
    assert_eq!(report.skipped.len(), 2);
    assert!(report.skipped.iter().any(|(id, _)| *id == s.news[0]));
    assert!(report.skipped.iter().any(|(id, _)| *id == s.news[1]));
    for id in s.receipts.iter().chain(&s.mixed_sales).chain(&s.news[2..]) {
        assert_eq!(s.env.folder_of(*id), "INBOX");
    }
    assert_eq!(s.env.folder_of(s.news[0]), "Archive");
    assert!(o.undo_rows(300).unwrap().is_empty());
}

#[tokio::test]
async fn a_lost_connection_ends_the_run_and_running_it_again_finishes_it() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let run = o.queue_moves(&plan).unwrap().unwrap();

    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    mb.fatal_from = Some(8);
    let err = o
        .run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Mailbox(_)));
    let waiting = o.unfinished_runs().unwrap();
    assert_eq!(waiting.len(), 1);
    assert!(waiting[0].pending > 0 && waiting[0].done > 0);
    let done_before = waiting[0].done;

    // A new session: the queue is in the store, and moves already made are not made again.
    let o2 = organizer(&s);
    let mut mb2 = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    let report = o2
        .run_moves(&mut mb2, run, 300, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(report.pending, 0);
    assert_eq!(mb2.moves() as u32 + done_before, 13);
    assert!(o2.unfinished_runs().unwrap().is_empty());
    assert_eq!(o2.undo_rows(300).unwrap().len(), 13);
}

#[tokio::test]
async fn a_move_cut_off_half_way_leaves_one_undo_entry_not_none_or_two() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let run = o.queue_moves(&plan).unwrap().unwrap();

    // The connection dies in the first move, and nobody can tell whether the server did it: the
    // entry is already written and the queue still waits for the message.
    let first = plan.items.iter().find(|i| i.moves).unwrap().clone();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    mb.fatal_from = Some(2);
    let err = o
        .run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Mailbox(_)));
    // The call number 1 made the folder, number 2 was the move that never answered.
    let entry = o.undo_rows(200).unwrap();
    assert_eq!(entry.len(), 1, "{entry:?}");
    assert_eq!(entry[0].message_id, first.message_id);

    // On the next run the message is moved for real and the entry of the first try is replaced
    // by the entry of the move, so nothing is listed twice.
    let mut again = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    o.run_moves(&mut again, run, 300, &stop(), &mut |_| {})
        .await
        .unwrap();
    let rows = o.undo_rows(300).unwrap();
    assert_eq!(
        rows.iter()
            .filter(|r| r.message_id == first.message_id)
            .count(),
        1
    );
    assert_eq!(rows.len(), plan.items.iter().filter(|i| i.moves).count());
}

#[tokio::test]
async fn a_message_flagged_after_planning_is_skipped_and_a_refusal_fails_only_that_message() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let run = o.queue_moves(&plan).unwrap().unwrap();
    s.env
        .store
        .lock()
        .unwrap()
        .set_flags(
            s.news[0],
            Flags {
                flagged: true,
                ..Flags::default()
            },
        )
        .unwrap();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    mb.refuse.insert(s.receipts[0]);
    let report = o
        .run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!((report.moved, report.skipped, report.failed), (11, 1, 1));
    assert_eq!(s.env.folder_of(s.news[0]), "INBOX");
    assert_eq!(s.env.folder_of(s.receipts[0]), "INBOX");
}

#[tokio::test]
async fn an_interrupted_look_keeps_its_answers_and_asks_only_for_the_rest() {
    let s = shop();
    // Twenty-six more senders push the look to a second request.
    for n in 0..26 {
        s.env.add(
            s.env.inbox,
            &format!("receipts{n}@bulk.example"),
            "Order",
            "b",
            5_000 + n,
        );
    }
    let o = organizer(&s);
    let p = parts();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let flaky = Script::new(move |r| {
        if calls.fetch_add(1, Ordering::Relaxed) == 1 {
            return Err(AiError::EngineDown("gone".into()));
        }
        let rows = items(r);
        let out: Vec<_> = rows
            .iter()
            .map(|(n, _)| serde_json::json!({"n": n, "category": "Receipts", "mixed": false}))
            .collect();
        Ok(serde_json::json!({ "senders": out }).to_string())
    });
    let err = o
        .look(&p.ai(&flaky), &scope(&s), 100, &stop(), &mut |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Ai(AiError::EngineDown(_))));
    let saved = s
        .env
        .store
        .lock()
        .unwrap()
        .organize_decisions()
        .unwrap()
        .len();
    assert_eq!(saved, 25);

    let ok = sorting(by_sender, by_subject);
    let report = look(&s, &o, &ok).await;
    // Only senders without an answer are asked, and the 25 saved ones keep theirs.
    assert_eq!(report.asked, 6);
    assert_eq!(
        s.env
            .store
            .lock()
            .unwrap()
            .organize_decisions()
            .unwrap()
            .len(),
        5 + 26
    );
}

#[tokio::test]
async fn a_hosted_engine_is_sent_nothing_from_an_account_that_does_not_allow_it() {
    let s = shop();
    let o = organizer(&s);
    let engine = sorting(by_sender, by_subject).hosted();
    let mut p = parts();
    let err = o
        .look(&p.ai(&engine), &scope(&s), 100, &stop(), &mut |_| {})
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Ai(AiError::NothingAllowed)));
    assert_eq!(engine.count(), 0);

    p.policy.cloud_accounts.insert(ACCOUNT.to_string());
    o.look(&p.ai(&engine), &scope(&s), 100, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(engine.count(), 2);
}

#[tokio::test]
async fn labels_come_first_a_sample_shows_them_and_a_correction_relabels() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    let report = o
        .apply_labels(&mut mb, &plan, 200, &stop(), &mut |_| {})
        .await
        .unwrap();
    // The Unsure mail is labelled too; nothing is moved.
    assert_eq!(report.labelled, 15);
    assert_eq!(mb.moves(), 0);
    assert!(s
        .env
        .message(s.receipts[0])
        .labels
        .contains(&"Receipts".to_string()));
    assert_eq!(s.env.folder_of(s.receipts[0]), "INBOX");

    let sample = o.sample("Newsletters", 3).unwrap();
    assert_eq!(sample.len(), 3);
    assert!(sample.iter().all(|m| m.addr == "news@dailybrief.example"));
    let sample = o.sample("Receipts", 3).unwrap();
    let senders: std::collections::HashSet<_> = sample.iter().map(|m| m.addr.as_str()).collect();
    assert_eq!(senders.len(), 2);

    // The person says the newsletters are promotions: the next pass fixes the labels.
    o.correct_sender("news@dailybrief.example", "promotions", 250)
        .unwrap();
    let plan = o.plan(&scope(&s)).unwrap();
    let again = o
        .apply_labels(&mut mb, &plan, 260, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!((again.labelled, again.already), (4, 11));
    let labels = s.env.message(s.news[0]).labels;
    assert_eq!(labels, vec!["Promotions".to_string()]);

    // An undo of the first label pass is listed per message.
    assert_eq!(o.undo_batches(300).unwrap().len(), 2);
}

#[tokio::test]
async fn a_correction_is_shown_to_the_model_as_an_example() {
    let s = shop();
    let o = organizer(&s);
    o.correct_sender("news@dailybrief.example", "Promotions", 50)
        .unwrap();
    let engine = sorting(by_sender, by_subject);
    look(&s, &o, &engine).await;
    let requests = engine.requests.lock().unwrap();
    assert!(requests[0]
        .system
        .contains("news@dailybrief.example -> Promotions"));
    // The sender was already decided by the person, so it is not asked about.
    drop(requests);
    assert!(!engine.seen().join("\n").contains("dailybrief"));
}

#[tokio::test]
async fn a_server_without_keywords_gets_alazy_labels_that_travel_through_settings() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    mb.no_keywords = true;
    let report = o
        .apply_labels(&mut mb, &plan, 200, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert!(report.local);
    assert_eq!(report.labelled, 15);
    assert_eq!(mb.relabels(), 0);

    let local = o.local_labels().unwrap();
    assert_eq!(local.len(), 15);
    assert!(local.iter().any(|l| l.label == "Receipts"));

    // Another device with the same mail takes them in.
    for l in &local {
        let ids = s
            .env
            .store
            .lock()
            .unwrap()
            .find_by_rfc_id(&l.message_id)
            .unwrap();
        for id in ids {
            s.env.store.lock().unwrap().set_labels(id, &[]).unwrap();
        }
    }
    assert_eq!(o.adopt_labels(&local).unwrap(), 15);
    assert!(s
        .env
        .message(s.receipts[0])
        .labels
        .contains(&"Receipts".to_string()));
}

#[tokio::test]
async fn on_gmail_a_move_is_a_label_and_the_inbox_label_comes_off() {
    let s = shop();
    let o = organizer(&s);
    for ids in [&s.receipts, &s.news] {
        for id in ids {
            s.env
                .store
                .lock()
                .unwrap()
                .set_labels(*id, &["\\Inbox".to_string()])
                .unwrap();
        }
    }
    let scope = Scope::Label("\\Inbox".into());
    let p = parts();
    o.look(
        &p.ai(&sorting(by_sender, by_subject)),
        &scope,
        100,
        &stop(),
        &mut |_| {},
    )
    .await
    .unwrap();
    let plan = o.plan(&scope).unwrap();
    assert_eq!(plan.items.len(), 7);
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Gmail);
    let run = o.queue_moves(&plan).unwrap().unwrap();
    let report = o
        .run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(report.moved, 7);
    assert_eq!(
        s.env.message(s.receipts[0]).labels,
        vec!["Receipts".to_string()]
    );
    assert_eq!(
        s.env.message(s.news[0]).labels,
        vec!["Newsletters".to_string()]
    );
    assert!(mb.calls.iter().all(|c| c.starts_with("relabel")));

    let report = o
        .undo_all(&mut mb, Some(run), 300, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(report.restored, 7);
    assert_eq!(
        s.env.message(s.receipts[0]).labels,
        vec!["\\Inbox".to_string()]
    );
}

#[tokio::test]
async fn on_gmail_a_queued_message_that_left_the_inbox_label_is_not_moved() {
    let s = shop();
    let o = organizer(&s);
    for id in s.receipts.iter().chain(&s.news) {
        s.env
            .store
            .lock()
            .unwrap()
            .set_labels(*id, &["\\Inbox".to_string()])
            .unwrap();
    }
    let scope = Scope::Label("\\Inbox".into());
    let p = parts();
    o.look(
        &p.ai(&sorting(by_sender, by_subject)),
        &scope,
        100,
        &stop(),
        &mut |_| {},
    )
    .await
    .unwrap();
    let plan = o.plan(&scope).unwrap();
    let run = o.queue_moves(&plan).unwrap().unwrap();

    // The person archived one of them in the meantime.
    let archived = s.receipts[0];
    s.env
        .store
        .lock()
        .unwrap()
        .set_labels(archived, &[])
        .unwrap();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Gmail);
    let report = o
        .run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!((report.moved, report.skipped), (6, 1));
    assert!(s.env.message(archived).labels.is_empty());
}

#[tokio::test]
async fn the_unsure_list_takes_one_tap_per_sender() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let list = o.unsure(&scope(&s)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].addr.as_str(), list[0].count),
        ("x1@odd.example", 2)
    );
    assert_eq!(list[0].subjects.len(), 2);

    o.correct_sender("x1@odd.example", "Travel", 300).unwrap();
    assert!(o.unsure(&scope(&s)).unwrap().is_empty());
    let plan = o.plan(&scope(&s)).unwrap();
    assert_eq!(
        plan.items
            .iter()
            .filter(|i| i.category == "Travel" && i.moves)
            .count(),
        2
    );
    assert!(matches!(
        o.correct_sender("x1@odd.example", "Nowhere", 300),
        Err(Error::UnknownFolder(_))
    ));
}

#[tokio::test]
async fn new_mail_is_proposed_not_moved_and_confirmed_in_part() {
    let s = shop();
    let o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    let plan = o.plan(&scope(&s)).unwrap();
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    let run = o.queue_moves(&plan).unwrap().unwrap();
    o.run_moves(&mut mb, run, 200, &stop(), &mut |_| {})
        .await
        .unwrap();
    let before = mb.calls.len();

    // Mail arrives: from a known sender, from an unknown one, from the bank, and a flagged one.
    let i = s.env.inbox;
    let known = s
        .env
        .add(i, "news@dailybrief.example", "Brief no. 5", "b", 9_000);
    let stranger = s
        .env
        .add(i, "tickets@airline.example", "Boarding pass", "b", 9_001);
    let bank = s
        .env
        .add(i, "alerts@chase.com", "Transfer sent", "b", 9_002);
    s.env.add_with(
        i,
        "news@dailybrief.example",
        "Brief no. 6",
        "b",
        9_003,
        Flags {
            flagged: true,
            ..Flags::default()
        },
    );
    let engine = sorting(by_sender, |_| "Travel");
    let p = parts();
    let list = o
        .propose_new_mail(&p.ai(&engine), &scope(&s))
        .await
        .unwrap();
    assert_eq!(list.len(), 2);
    let known_p = list.iter().find(|x| x.message_id == known).unwrap();
    assert_eq!(
        (known_p.category.as_str(), known_p.known_sender),
        ("Newsletters", true)
    );
    let stranger_p = list.iter().find(|x| x.message_id == stranger).unwrap();
    assert_eq!(
        (stranger_p.category.as_str(), stranger_p.known_sender),
        ("Travel", false)
    );
    assert!(list.iter().all(|x| x.message_id != bank));
    // Only the unknown sender's mail went to the model, as one email.
    assert_eq!(engine.count(), 1);
    assert_eq!(items(&engine.requests.lock().unwrap()[0]).len(), 1);

    // Nothing has moved.
    assert_eq!(mb.calls.len(), before);
    assert_eq!(s.env.folder_of(known), "INBOX");
    assert_eq!(s.env.folder_of(stranger), "INBOX");

    // A second look finds nothing new and keeps the list.
    let again = o
        .propose_new_mail(&p.ai(&engine), &scope(&s))
        .await
        .unwrap();
    assert_eq!(again.len(), 2);
    assert_eq!(engine.count(), 1);

    // The person changes one and confirms only that one.
    o.change_proposal(stranger, "work").unwrap();
    let run = o.confirm_proposals(&[stranger]).unwrap().unwrap();
    assert!(o.confirm_proposals(&[bank]).unwrap().is_none());
    o.run_moves(&mut mb, run, 400, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(s.env.folder_of(stranger), "Work");
    assert_eq!(s.env.folder_of(known), "INBOX");
    let left = o.proposals().unwrap();
    assert_eq!(left.len(), 1);
    o.dismiss_proposals(&[known]).unwrap();
    assert!(o.proposals().unwrap().is_empty());
}

#[tokio::test]
async fn mail_that_arrives_after_the_bound_is_not_sent_and_waits_for_the_next_run() {
    let s = shop();
    let o = organizer(&s);
    let sc = scope(&s);
    let bound = o.last_arrival().unwrap();
    let i = s.env.inbox;
    s.env.add(i, "news@latecomer.example", "Hello", "b", 9_000);

    // A look bounded by the estimate leaves the late sender out, and the next one asks about it.
    let engine = sorting(by_sender, by_subject);
    let p = parts();
    o.look_through(&p.ai(&engine), &sc, 100, bound, &stop(), &mut |_| {})
        .await
        .unwrap();
    let asked = |engine: &Script| {
        engine
            .seen()
            .iter()
            .any(|t| t.contains("news@latecomer.example"))
    };
    assert!(!asked(&engine));
    assert_eq!(o.look_tasks(&sc, bound).unwrap().len(), 0);
    assert!(!o.look_tasks(&sc, i64::MAX).unwrap().is_empty());
    o.look(&p.ai(&engine), &sc, 100, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert!(asked(&engine));

    // The same for new mail: the watermark stops at the bound.
    o.propose_new_mail(&p.ai(&engine), &sc).await.unwrap();
    let before = o.last_arrival().unwrap();
    let early = s.env.add(i, "news@latecomer.example", "Two", "b", 9_001);
    let bound = o.last_arrival().unwrap();
    let later = s.env.add(i, "news@latecomer.example", "Three", "b", 9_002);
    assert!(before < bound);
    let list = o.propose_through(&p.ai(&engine), &sc, bound).await.unwrap();
    assert!(list.iter().any(|x| x.message_id == early));
    assert!(list.iter().all(|x| x.message_id != later));
    let list = o.propose_new_mail(&p.ai(&engine), &sc).await.unwrap();
    assert!(list.iter().any(|x| x.message_id == later));
}

#[tokio::test]
async fn a_bound_below_the_watermark_does_not_bring_dismissed_mail_back() {
    let s = shop();
    let o = organizer(&s);
    let sc = scope(&s);
    let engine = sorting(by_sender, by_subject);
    let p = parts();
    look(&s, &o, &engine).await;
    let i = s.env.inbox;
    let m = s
        .env
        .add(i, "news@dailybrief.example", "Brief no. 7", "b", 9_000);
    let list = o.propose_new_mail(&p.ai(&engine), &sc).await.unwrap();
    assert!(list.iter().any(|x| x.message_id == m));
    o.dismiss_proposals(&[m]).unwrap();

    o.propose_through(&p.ai(&engine), &sc, 0).await.unwrap();
    let list = o.propose_new_mail(&p.ai(&engine), &sc).await.unwrap();
    assert!(list.iter().all(|x| x.message_id != m));
}

#[tokio::test]
async fn folders_of_the_plan_can_be_edited_and_their_senders_handed_on() {
    let s = shop();
    let mut o = organizer(&s);
    look(&s, &o, &sorting(by_sender, by_subject)).await;
    o.rename_folder("Newsletters", "Reading").unwrap();
    assert!(o.config().has("Reading"));
    let plan = o.plan(&scope(&s)).unwrap();
    assert_eq!(
        plan.folders
            .iter()
            .find(|f| f.name == "Reading")
            .unwrap()
            .messages,
        4
    );
    o.remove_folder("Reading").unwrap();
    let plan = o.plan(&scope(&s)).unwrap();
    assert_eq!(
        plan.folders
            .iter()
            .find(|f| f.name == UNSURE)
            .unwrap()
            .messages,
        2 + 4
    );
    assert!(o.remove_folder(UNSURE).is_err());
    assert!(o.config().folders.last().unwrap() == UNSURE);
}

#[test]
fn existing_folders_join_the_default_set() {
    let s = shop();
    let store = s.env.store.lock().unwrap();
    store.upsert_folder("Taxes 2025", None).unwrap();
    store.upsert_folder("Receipts", None).unwrap();
    store.upsert_folder("Projects/Old", None).unwrap();
    let config = Config::merged_with(&store.folders().unwrap());
    assert_eq!(config.folders.last().unwrap(), UNSURE);
    assert!(config.has("Taxes 2025"));
    assert!(!config.has("Projects/Old"));
    assert!(!config.has("INBOX"));
    assert_eq!(
        config.folders.iter().filter(|f| *f == "Receipts").count(),
        1
    );
}

#[tokio::test]
async fn undo_also_restores_plain_imap_moves_recorded_by_the_app() {
    let s = shop();
    let o = organizer(&s);
    let archive = s
        .env
        .store
        .lock()
        .unwrap()
        .upsert_folder("Archive", None)
        .unwrap()
        .id;
    let id = s.receipts[0];
    s.env
        .store
        .lock()
        .unwrap()
        .move_message(id, archive, Some(90))
        .unwrap();
    let entry = lazymail_imap::MoveUndo {
        message_id: id,
        rfc_message_id: s.env.message(id).message_id,
        from_folder: s.env.inbox,
        from_uidvalidity: Some(1),
        from_uid: 4,
        to_folder: archive,
        to_uidvalidity: Some(1),
        to_uid: Some(90),
    };
    s.env
        .store
        .lock()
        .unwrap()
        .push_undo("imap-move", &serde_json::to_vec(&entry).unwrap(), 10)
        .unwrap();
    let rows = o.undo_rows(20).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].run, None);
    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    assert_eq!(
        o.undo_one(&mut mb, rows[0].entry_id, 20).await.unwrap(),
        UndoOutcome::Restored
    );
    assert_eq!(s.env.folder_of(id), "INBOX");
}

#[tokio::test]
async fn undo_all_leaves_moves_made_elsewhere_in_the_app_alone() {
    let s = shop();
    let o = organizer(&s);
    let archive = s
        .env
        .store
        .lock()
        .unwrap()
        .upsert_folder("Archive", None)
        .unwrap()
        .id;
    // The person archived this mail by hand; it is in the Undo list as a plain move.
    let id = s.receipts[0];
    s.env
        .store
        .lock()
        .unwrap()
        .move_message(id, archive, Some(90))
        .unwrap();
    let entry = lazymail_imap::MoveUndo {
        message_id: id,
        rfc_message_id: s.env.message(id).message_id,
        from_folder: s.env.inbox,
        from_uidvalidity: Some(1),
        from_uid: 4,
        to_folder: archive,
        to_uidvalidity: Some(1),
        to_uid: Some(90),
    };
    s.env
        .store
        .lock()
        .unwrap()
        .push_undo("imap-move", &serde_json::to_vec(&entry).unwrap(), 10)
        .unwrap();
    assert_eq!(o.undo_rows(20).unwrap().len(), 1);

    let mut mb = FakeMailbox::new(&s.env.store, LabelKind::Keyword);
    let report = o
        .undo_all(&mut mb, None, 20, &stop(), &mut |_| {})
        .await
        .unwrap();
    assert_eq!(report.restored, 0);
    assert_eq!(s.env.folder_of(id), "Archive");
    assert_eq!(o.undo_rows(20).unwrap().len(), 1);
}

#[test]
fn the_inbox_scope_is_its_folder_or_the_inbox_label() {
    let s = shop();
    let store = s.env.store.lock().unwrap();
    assert_eq!(
        lazymail_organize::inbox_scope(&store, false).unwrap(),
        Scope::Folders(vec![s.env.inbox])
    );
    assert_eq!(
        lazymail_organize::inbox_scope(&store, true).unwrap(),
        Scope::Label("\\Inbox".into())
    );
}

#[test]
fn the_protected_list_shows_who_and_why() {
    let s = shop();
    let o = organizer(&s);
    let list = o.protected_senders(&scope(&s)).unwrap();
    let got: Vec<(&str, Why)> = list.iter().map(|p| (p.addr.as_str(), p.why)).collect();
    assert!(got.contains(&("alerts@chase.com", Why::Bank)));
    assert!(got.contains(&("pal@friends.example", Why::WrittenTo)));
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].count, 2);
}
