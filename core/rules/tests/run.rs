mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use common::{FakeOps, Held, Mailbox, NOW};
use lazymail_rules::{
    revert, run_new_mail, Action, Conditions, Context, DraftFate, Effect, Journal, Lease, Reverted,
    Rule, RuleSet, RunOn, Stopped,
};
use lazymail_smtp::Address;
use lazymail_sync::{Clock, Identity, MemoryFolder, Replica, MAIN_DEVICE};

fn me() -> Address {
    Address::named("Me", "me@example.test")
}

fn cx(me: &Address) -> Context<'_> {
    Context {
        address: "me@example.test",
        me,
        now: NOW,
        gmail: false,
    }
}

fn from(who: &str) -> Conditions {
    Conditions {
        from: vec![who.into()],
        ..Conditions::default()
    }
}

fn rules(list: Vec<Rule>) -> RuleSet {
    let mut set = RuleSet::default();
    for r in list {
        set.save(r).unwrap();
    }
    set
}

/// A mailbox that has had its first run, so only new mail counts.
async fn started(mb: &Mailbox, set: &RuleSet) {
    let me = me();
    let mut ops = FakeOps::new(mb);
    let report = run_new_mail(&cx(&me), &mb.store, set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert!(report.first_run);
}

#[tokio::test]
async fn mail_that_was_already_there_is_left_alone() {
    let mb = Mailbox::new();
    let old = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW - 100);
    let set = rules(vec![Rule::new(
        "shop",
        from("shop@"),
        vec![Action::MarkRead],
    )]);
    started(&mb, &set).await;
    assert!(!mb.message(old).flags.seen);
}

#[tokio::test]
async fn new_mail_gets_every_action_and_each_goes_in_the_undo_list() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "receipts",
        from("shop@"),
        vec![
            Action::Label {
                name: "Bills".into(),
            },
            Action::Flag,
            Action::MarkRead,
            Action::Notify,
            Action::ForwardDraft {
                to: "books@example.org".into(),
            },
            Action::Move {
                folder: "Receipts".into(),
            },
        ],
    )]);
    started(&mb, &set).await;
    let id = mb.add(
        mb.inbox,
        "Shop <shop@example.com>",
        "Your order",
        "Thanks",
        NOW,
    );
    let other = mb.add(mb.inbox, "friend@example.com", "Hi", "x", NOW);

    let me = me();
    let mut ops = FakeOps::new(&mb);
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(report.processed, 2);
    assert!(report.outcomes.iter().all(|o| o.effect == Effect::Done));
    assert_eq!(report.outcomes.len(), 6);
    assert_eq!(report.notices.len(), 1);
    assert_eq!(report.notices[0].subject, "Your order");
    assert_eq!(report.notices[0].from, "Shop <shop@example.com>");

    let m = mb.message(id);
    assert_eq!(m.folder_id, mb.receipts);
    assert!(m.flags.seen && m.flags.flagged);
    assert_eq!(m.labels, ["Bills"]);
    assert!(!mb.message(other).flags.seen);

    // The forward is a draft to the address in the rule, quoting the message.
    assert_eq!(ops.drafts.len(), 1);
    let draft = String::from_utf8(ops.drafts[0].clone()).unwrap();
    assert!(draft.contains("books@example.org"), "{draft}");
    assert!(draft.contains("Fwd: Your order"), "{draft}");
    assert!(draft.contains("Forwarded message"), "{draft}");

    let kinds: Vec<String> = mb
        .store
        .lock()
        .unwrap()
        .undo_entries(NOW)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    for kind in ["rule-label", "rule-flags", "rule-draft", "rule-move"] {
        assert!(kinds.iter().any(|k| k == kind), "{kind} in {kinds:?}");
    }
    // Flag and mark read are two changes and two entries.
    assert_eq!(kinds.iter().filter(|k| *k == "rule-flags").count(), 2);
}

#[tokio::test]
async fn a_message_is_never_run_twice() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "label",
        from("shop@"),
        vec![Action::ForwardDraft {
            to: "books@example.org".into(),
        }],
    )]);
    started(&mb, &set).await;
    mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    for _ in 0..3 {
        run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
            .await
            .unwrap();
    }
    assert_eq!(ops.drafts.len(), 1);
}

#[tokio::test]
async fn only_the_main_computer_runs() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new("r", from("shop@"), vec![Action::Flag])]);
    started(&mb, &set).await;
    let id = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(false))
        .await
        .unwrap();
    assert_eq!(report.stopped, Some(Stopped::NotMainComputer));
    assert_eq!(report.processed, 0);
    assert!(ops.calls.is_empty());
    assert!(!mb.message(id).flags.flagged);

    // The mail is still waiting when this device becomes the main computer.
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert!(mb.message(id).flags.flagged);
}

struct LosesTheLease(u32);

impl Lease for LosesTheLease {
    async fn held(&mut self) -> lazymail_rules::Result<bool> {
        self.0 = self.0.saturating_sub(1);
        Ok(self.0 > 0)
    }
}

impl Journal for LosesTheLease {
    async fn read(&mut self, _: &str) -> lazymail_rules::Result<Option<String>> {
        Ok(None)
    }

    async fn write(&mut self, _: &str, _: &str) -> lazymail_rules::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_lease_lost_half_way_stops_the_run_and_the_next_device_takes_the_rest() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new("r", from("shop@"), vec![Action::Flag])]);
    started(&mb, &set).await;
    let ids: Vec<i64> = (0..25)
        .map(|i| mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW + i))
        .collect();
    let me = me();
    let mut ops = FakeOps::new(&mb);
    // Held at the start, gone when it is asked again after 20 messages.
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut LosesTheLease(2))
        .await
        .unwrap();
    assert_eq!(report.stopped, Some(Stopped::LeaseLost));
    assert_eq!(report.processed, 20);
    assert!(mb.message(ids[19]).flags.flagged && !mb.message(ids[20]).flags.flagged);

    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert!(ids.iter().all(|id| mb.message(*id).flags.flagged));
    assert_eq!(ops.calls.len(), 25);
}

/// The synced settings as one device sees them, with a count of what was written.
#[derive(Default)]
struct Settings {
    values: std::collections::HashMap<String, String>,
    writes: usize,
}

impl Lease for Settings {
    async fn held(&mut self) -> lazymail_rules::Result<bool> {
        Ok(true)
    }
}

impl Journal for Settings {
    async fn read(&mut self, key: &str) -> lazymail_rules::Result<Option<String>> {
        Ok(self.values.get(key).cloned())
    }

    async fn write(&mut self, key: &str, value: &str) -> lazymail_rules::Result<()> {
        self.values.insert(key.to_string(), value.to_string());
        self.writes += 1;
        Ok(())
    }
}

#[tokio::test]
async fn mail_a_sync_stored_newest_first_is_all_run_even_past_the_size_of_the_record() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new("r", from("shop@"), vec![Action::Flag])]);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let mut settings = Settings::default();
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut settings)
        .await
        .unwrap();
    let ids: Vec<i64> = (1..=450)
        .rev()
        .map(|i| mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW + i))
        .collect();
    let run = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut settings)
        .await
        .unwrap();
    assert_eq!(run.processed, 450);
    assert!(ids.iter().all(|&id| mb.message(id).flags.flagged));
}

#[tokio::test]
async fn the_synced_record_of_what_ran_stays_small_and_is_not_written_for_nothing() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new("r", from("shop@"), vec![Action::MarkRead])]);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let mut settings = Settings::default();
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut settings)
        .await
        .unwrap();
    for i in 0..1200 {
        mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW + i);
    }
    let mut processed = 0;
    while processed < 1200 {
        let run = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut settings)
            .await
            .unwrap();
        processed += run.processed;
    }
    let record = &settings.values["rules.done.me@example.test"];
    assert!(record.len() < 40_000, "{} bytes", record.len());

    let writes = settings.writes;
    let run = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut settings)
        .await
        .unwrap();
    assert_eq!(run.processed, 0);
    assert_eq!(settings.writes, writes);
}

#[tokio::test]
async fn a_failed_action_is_reported_and_not_tried_again() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![
            Action::Move {
                folder: "Nowhere".into(),
            },
            Action::Flag,
        ],
    )]);
    started(&mb, &set).await;
    let id = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(report.outcomes.len(), 2);
    assert!(matches!(&report.outcomes[0].effect, Effect::Failed(why) if why.contains("Nowhere")));
    assert_eq!(report.outcomes[1].effect, Effect::Done);
    assert!(mb.message(id).flags.flagged);

    ops.fail = Some("flags");
    let again = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(again.processed, 0);
}

#[tokio::test]
async fn a_rule_that_moves_ends_the_rules_for_that_message() {
    let mb = Mailbox::new();
    let set = rules(vec![
        Rule::new(
            "to receipts",
            from("shop@"),
            vec![Action::Move {
                folder: "Receipts".into(),
            }],
        ),
        Rule::new(
            "to archive",
            from("shop@"),
            vec![Action::Move {
                folder: "Archive".into(),
            }],
        ),
        Rule::new("flag", from("shop@"), vec![Action::Flag]),
    ]);
    started(&mb, &set).await;
    let id = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    let m = mb.message(id);
    assert_eq!(m.folder_id, mb.receipts);
    assert!(!m.flags.flagged);
}

#[tokio::test]
async fn disabled_server_and_other_account_rules_do_not_run_here() {
    let mb = Mailbox::new();
    let mut off = Rule::new("off", from("shop@"), vec![Action::Flag]);
    off.enabled = false;
    let mut server = Rule::new("server", from("shop@"), vec![Action::Flag]);
    server.on = RunOn::Server;
    let mut elsewhere = Rule::new("elsewhere", from("shop@"), vec![Action::Flag]);
    elsewhere.conditions.account = Some("other".into());
    let set = rules(vec![off, server, elsewhere]);
    started(&mb, &set).await;
    let id = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert!(report.outcomes.is_empty());
    assert!(!mb.message(id).flags.flagged);
}

#[tokio::test]
async fn a_rule_about_words_waits_for_a_message_that_has_no_text_yet() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "words",
        Conditions {
            words: vec!["invoice".into()],
            ..Conditions::default()
        },
        vec![Action::Flag],
    )]);
    started(&mb, &set).await;
    let id = mb.add(mb.inbox, "a@example.com", "Hello", "x", NOW - 60);
    // The body has not arrived: only the header is stored.
    {
        let s = mb.store.lock().unwrap();
        s.set_bodies(id, None, None).unwrap();
    }
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(report.stopped, Some(Stopped::WaitingForBody));
    assert_eq!(report.processed, 0);

    // The text arrives and the rule applies.
    mb.store
        .lock()
        .unwrap()
        .set_bodies(id, Some("Your invoice is attached"), None)
        .unwrap();
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert!(mb.message(id).flags.flagged);

    // An hour on, a message that never got its text is let through.
    let late = mb.add(mb.inbox, "a@example.com", "Hello", "x", NOW - 7200);
    mb.store
        .lock()
        .unwrap()
        .set_bodies(late, None, None)
        .unwrap();
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    assert!(!mb.message(late).flags.flagged);
}

#[tokio::test]
async fn undo_puts_back_what_the_rules_changed_unless_it_changed_since() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![
            Action::Label {
                name: "Bills".into(),
            },
            Action::MarkRead,
            Action::ForwardDraft {
                to: "books@example.org".into(),
            },
        ],
    )]);
    started(&mb, &set).await;
    let id = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();

    let entries = mb.store.lock().unwrap().undo_entries(NOW).unwrap();
    assert_eq!(entries.len(), 3);
    let by = |kind: &str| entries.iter().find(|e| e.kind == kind).unwrap().clone();

    // The person marked the message unread again themselves, so that entry is skipped.
    mb.store
        .lock()
        .unwrap()
        .set_flags(id, lazymail_store::Flags::default())
        .unwrap();
    assert_eq!(
        revert(&mb.store, &mut ops, &by("rule-flags"), NOW)
            .await
            .unwrap(),
        Reverted::Skipped("the message was changed since")
    );
    assert_eq!(
        revert(&mb.store, &mut ops, &by("rule-label"), NOW)
            .await
            .unwrap(),
        Reverted::Restored
    );
    assert!(mb.message(id).labels.is_empty());
    assert_eq!(
        revert(&mb.store, &mut ops, &by("rule-draft"), NOW)
            .await
            .unwrap(),
        Reverted::Restored
    );
    assert!(ops.drafts.is_empty());
    assert!(mb
        .store
        .lock()
        .unwrap()
        .undo_entries(NOW)
        .unwrap()
        .is_empty());

    let other = lazymail_store::UndoEntry {
        id: 1,
        kind: "imap-move".into(),
        payload: Vec::new(),
        created: NOW,
        expires: NOW + 1,
    };
    assert_eq!(
        revert(&mb.store, &mut ops, &other, NOW).await.unwrap(),
        Reverted::NotMine
    );
}

#[tokio::test]
async fn a_run_that_starts_over_after_a_crash_does_not_save_the_forward_twice() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![Action::ForwardDraft {
            to: "books@example.org".into(),
        }],
    )]);
    started(&mb, &set).await;
    mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let mark = mb.store.lock().unwrap().rules_watermark().unwrap().unwrap();
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(ops.drafts.len(), 1);

    // The process died after the draft was saved and before the mark moved.
    mb.store.lock().unwrap().set_rules_watermark(mark).unwrap();
    let again = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(again.processed, 1);
    assert_eq!(ops.drafts.len(), 1, "{:?}", ops.draft_ids);
    // The draft is the same message both times, dated as the mail it forwards.
    assert_eq!(
        ops.calls.iter().filter(|c| c.starts_with("draft ")).count(),
        2
    );
    assert_eq!(
        ops.calls
            .iter()
            .filter(|c| c.starts_with("draft "))
            .collect::<std::collections::HashSet<_>>()
            .len(),
        1
    );
}

#[tokio::test]
async fn an_action_that_fails_leaves_no_undo_entry_behind() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![
            Action::Label {
                name: "Bills".into(),
            },
            Action::Flag,
        ],
    )]);
    started(&mb, &set).await;
    mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    ops.fail = Some("flags");
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert!(matches!(report.outcomes[1].effect, Effect::Failed(_)));
    let kinds: Vec<String> = mb
        .store
        .lock()
        .unwrap()
        .undo_entries(NOW)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert_eq!(kinds, ["rule-label"]);
}

#[tokio::test]
async fn undoing_a_forward_draft_that_was_edited_or_sent_leaves_it_alone() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![Action::ForwardDraft {
            to: "books@example.org".into(),
        }],
    )]);
    started(&mb, &set).await;
    for n in 0..3 {
        mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW + n);
    }
    let me = me();
    let mut ops = FakeOps::new(&mb);
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    let entries = mb.store.lock().unwrap().undo_entries(NOW).unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(ops.drafts.len(), 3);

    let mut results = Vec::new();
    for (e, fate) in entries
        .iter()
        .zip([DraftFate::Changed, DraftFate::Gone, DraftFate::Trashed])
    {
        ops.draft_fate = fate;
        results.push(revert(&mb.store, &mut ops, e, NOW).await.unwrap());
    }
    assert_eq!(
        results,
        [
            Reverted::Skipped("the draft was changed or sent since"),
            Reverted::Skipped("the draft is gone"),
            Reverted::Restored
        ]
    );
    // Only the draft that was still as saved went.
    assert_eq!(ops.drafts.len(), 2);
    assert!(mb
        .store
        .lock()
        .unwrap()
        .undo_entries(NOW)
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn an_imap_move_by_a_rule_is_in_the_rules_undo_list_and_goes_back() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![Action::Move {
            folder: "Receipts".into(),
        }],
    )]);
    started(&mb, &set).await;
    let id = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    let other = mb.add(mb.inbox, "shop@example.com", "Order 2", "x", NOW + 1);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(mb.message(id).folder_id, mb.receipts);
    let entries = mb.store.lock().unwrap().undo_entries(NOW).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|e| e.kind == "rule-move"));

    // One was moved again by the person since: left where it is.
    mb.store
        .lock()
        .unwrap()
        .move_message(other, mb.archive, None)
        .unwrap();
    let mut results = Vec::new();
    for e in &entries {
        results.push(revert(&mb.store, &mut ops, e, NOW).await.unwrap());
    }
    assert!(results.contains(&Reverted::Restored), "{results:?}");
    assert!(results.iter().any(|r| matches!(r, Reverted::Skipped(_))));
    assert_eq!(mb.message(id).folder_id, mb.inbox);
    assert_eq!(mb.message(other).folder_id, mb.archive);
    // Undoing leaves nothing in the list to undo again.
    assert!(mb
        .store
        .lock()
        .unwrap()
        .undo_entries(NOW)
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn mail_from_the_second_of_the_first_run_is_new_but_older_mail_is_not() {
    let (mut a, _, _) = two_devices().await;
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new("r", from("shop@"), vec![Action::Flag])]);
    let there = mb.add(mb.inbox, "shop@example.com", "There", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let first = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut a)
        .await
        .unwrap();
    assert!(first.first_run);
    let same = mb.add(mb.inbox, "shop@example.com", "Same second", "x", NOW);
    let older = mb.add(mb.inbox, "shop@example.com", "Older", "x", NOW - 5);
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut a)
        .await
        .unwrap();
    assert_eq!(report.processed, 1, "{report:?}");
    assert!(!mb.message(there).flags.flagged);
    assert!(mb.message(same).flags.flagged);
    assert!(!mb.message(older).flags.flagged);
}

// Two devices of one person, sharing the settings folder.

#[derive(Clone)]
struct Time(Arc<AtomicU64>);

impl Time {
    fn clock(&self) -> Clock {
        let t = self.0.clone();
        Arc::new(move || t.load(Ordering::SeqCst))
    }

    fn advance_minutes(&self, minutes: u64) {
        self.0.fetch_add(minutes * 60 * 1000, Ordering::SeqCst);
    }
}

async fn two_devices() -> (Replica<MemoryFolder>, Replica<MemoryFolder>, Time) {
    let time = Time(Arc::new(AtomicU64::new(1_800_000_000_000)));
    let folder = MemoryFolder::new();
    let time2 = time.clone();
    let (mut host, _) = Replica::create(folder.clone(), Identity::generate("laptop"), time.clock())
        .await
        .unwrap();
    let mut new = Replica::new(folder.clone(), Identity::generate("desktop"), time.clock());
    new.request_join().await.unwrap();
    host.pull().await.unwrap();
    let req = host.join_requests().pop().unwrap();
    host.offer_join(req.nonce).await.unwrap();
    new.pull().await.unwrap();
    let offer = new.join_offers().pop().unwrap();
    host.pull().await.unwrap();
    let shown = host.join_code(req.nonce).unwrap();
    host.approve_join(req.nonce, &offer.code).await.unwrap();
    new.pull().await.unwrap();
    new.finish_join(offer.device, &shown).await.unwrap();
    host.pull().await.unwrap();
    (host, new, time2)
}

#[tokio::test]
async fn of_two_computers_only_the_lease_holder_runs_the_rules() {
    let (mut a, mut b, _) = two_devices().await;
    let mut mailboxes = Vec::new();
    for _ in 0..2 {
        let mb = Mailbox::new();
        mailboxes.push(mb);
    }
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![Action::ForwardDraft {
            to: "books@example.org".into(),
        }],
    )]);
    for mb in &mailboxes {
        started(mb, &set).await;
        mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    }
    let me = me();
    // Both ask; the lease went to whoever asked first.
    let mut drafts = 0;
    for (mb, replica) in mailboxes.iter().zip([&mut a, &mut b]) {
        let mut ops = FakeOps::new(mb);
        run_new_mail(&cx(&me), &mb.store, &set, &mut ops, replica)
            .await
            .unwrap();
        drafts += ops.drafts.len();
    }
    assert_eq!(drafts, 1);
}

#[tokio::test]
async fn with_a_main_computer_set_the_other_device_takes_over_after_ten_minutes_of_silence() {
    let (mut a, mut b, time) = two_devices().await;
    a.set(MAIN_DEVICE, &a.id().to_string()).await.unwrap();
    b.pull().await.unwrap();
    assert!(a.held().await.unwrap());
    assert!(!b.held().await.unwrap());
    time.advance_minutes(5);
    assert!(!b.held().await.unwrap());

    // The main computer went quiet; the lease it wrote has run out.
    time.advance_minutes(10);
    assert!(b.held().await.unwrap());

    // It comes back, writes its own lease and the other steps aside.
    assert!(!a.held().await.unwrap());
    assert!(!b.held().await.unwrap());
    assert!(a.held().await.unwrap());
}

fn drafts_made(ops: &[&FakeOps]) -> usize {
    ops.iter().map(|o| o.drafts.len()).sum()
}

#[tokio::test]
async fn of_two_computers_nothing_is_done_twice_when_the_lease_moves() {
    let (mut a, mut b, time) = two_devices().await;
    a.set(MAIN_DEVICE, &a.id().to_string()).await.unwrap();
    b.pull().await.unwrap();
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![
            Action::ForwardDraft {
                to: "books@example.org".into(),
            },
            Action::Flag,
        ],
    )]);
    // Two stores of one mailbox: the rows do not line up.
    let (mb_a, mb_b) = (Mailbox::new(), Mailbox::new());
    mb_b.add(mb_b.inbox, "pal@example.com", "Hi", "x", NOW - 2000);
    for mb in [&mb_a, &mb_b] {
        mb.add(mb.inbox, "shop@example.com", "Old order", "x", NOW - 1000);
    }
    let me = me();
    let (mut ops_a, mut ops_b) = (FakeOps::new(&mb_a), FakeOps::new(&mb_b));

    // The main computer starts the rules; the other one waits.
    let first = run_new_mail(&cx(&me), &mb_a.store, &set, &mut ops_a, &mut a)
        .await
        .unwrap();
    assert!(first.first_run);
    let waiting = run_new_mail(&cx(&me), &mb_b.store, &set, &mut ops_b, &mut b)
        .await
        .unwrap();
    assert_eq!(waiting.stopped, Some(Stopped::NotMainComputer));

    for mb in [&mb_a, &mb_b] {
        mb.add(mb.inbox, "shop@example.com", "Order 1", "x", NOW);
    }
    let run = run_new_mail(&cx(&me), &mb_a.store, &set, &mut ops_a, &mut a)
        .await
        .unwrap();
    assert_eq!(run.processed, 1);
    assert_eq!(drafts_made(&[&ops_a, &ops_b]), 1);

    // The main computer goes quiet and the other takes over once the lease it last wrote has
    // run out. It has never run the rules, and finds the mail the main computer has been
    // through in the settings.
    b.pull().await.unwrap();
    time.advance_minutes(13);
    let took = run_new_mail(&cx(&me), &mb_b.store, &set, &mut ops_b, &mut b)
        .await
        .unwrap();
    assert_eq!(took.stopped, None);
    assert_eq!(took.processed, 0);
    assert_eq!(drafts_made(&[&ops_a, &ops_b]), 1);
    for mb in [&mb_a, &mb_b] {
        mb.add(mb.inbox, "shop@example.com", "Order 2", "x", NOW + 10);
    }
    let run = run_new_mail(&cx(&me), &mb_b.store, &set, &mut ops_b, &mut b)
        .await
        .unwrap();
    assert_eq!(run.processed, 1);
    assert_eq!(drafts_made(&[&ops_a, &ops_b]), 2);

    // The main computer is back and has the second order in its own store too.
    for _ in 0..2 {
        run_new_mail(&cx(&me), &mb_a.store, &set, &mut ops_a, &mut a)
            .await
            .unwrap();
    }
    assert_eq!(drafts_made(&[&ops_a, &ops_b]), 2);
    assert_eq!(ops_a.drafts.len(), 1);
}

#[tokio::test]
async fn a_device_that_takes_over_finds_mail_a_sync_stored_newest_first() {
    let (mut a, mut b, time) = two_devices().await;
    a.set(MAIN_DEVICE, &a.id().to_string()).await.unwrap();
    b.pull().await.unwrap();
    let set = rules(vec![Rule::new("r", from("shop@"), vec![Action::Flag])]);
    let (mb_a, mb_b) = (Mailbox::new(), Mailbox::new());
    mb_a.add(mb_a.inbox, "shop@example.com", "There", "x", NOW);
    let me = me();
    let mut ops_a = FakeOps::new(&mb_a);
    let first = run_new_mail(&cx(&me), &mb_a.store, &set, &mut ops_a, &mut a)
        .await
        .unwrap();
    assert!(first.first_run);

    // The other computer downloads the Inbox newest first, so the old mail gets the highest
    // arrival numbers. The main computer went offline before it ran any of this.
    let mut new = Vec::new();
    for (subject, date) in [
        ("C", NOW + 3),
        ("B", NOW + 2),
        ("A", NOW + 1),
        ("Same", NOW),
    ] {
        new.push(mb_b.add(mb_b.inbox, "shop@example.com", subject, "x", date));
    }
    let older = mb_b.add(mb_b.inbox, "shop@example.com", "Older", "x", NOW - 50);
    b.pull().await.unwrap();
    time.advance_minutes(13);
    let mut ops_b = FakeOps::new(&mb_b);
    let took = run_new_mail(&cx(&me), &mb_b.store, &set, &mut ops_b, &mut b)
        .await
        .unwrap();
    assert_eq!(took.stopped, None);
    assert_eq!(took.processed, 4, "{took:?}");
    for id in new {
        assert!(mb_b.message(id).flags.flagged);
    }
    assert!(!mb_b.message(older).flags.flagged);
}

#[tokio::test]
async fn a_folder_that_is_loaded_again_does_not_run_the_rules_again() {
    let (mut a, _, _) = two_devices().await;
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new(
        "r",
        from("shop@"),
        vec![Action::ForwardDraft {
            to: "books@example.org".into(),
        }],
    )]);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut a)
        .await
        .unwrap();
    let ids: Vec<i64> = (0..3)
        .map(|i| mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW + i))
        .collect();
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut a)
        .await
        .unwrap();
    assert_eq!(ops.drafts.len(), 3);

    // The server renumbers the folder: every row goes and comes back with new numbers.
    for id in ids {
        mb.store.lock().unwrap().delete_message(id).unwrap();
    }
    for i in 0..3 {
        mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW + i);
    }
    let again = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut a)
        .await
        .unwrap();
    assert_eq!(again.processed, 0);
    assert_eq!(ops.drafts.len(), 3);
}

#[tokio::test]
async fn mail_that_takes_the_number_of_a_deleted_message_is_still_new() {
    let mb = Mailbox::new();
    let set = rules(vec![Rule::new("r", from("shop@"), vec![Action::Flag])]);
    started(&mb, &set).await;
    let first = mb.add(mb.inbox, "shop@example.com", "One", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    mb.store.lock().unwrap().delete_message(first).unwrap();
    let second = mb.add(mb.inbox, "shop@example.com", "Two", "x", NOW + 1);
    assert_eq!(second, first);
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert!(mb.message(second).flags.flagged);
}

#[tokio::test]
async fn without_rules_the_mark_moves_on_and_a_new_rule_does_not_reach_back() {
    let mb = Mailbox::new();
    let none = RuleSet::default();
    started(&mb, &none).await;
    let before = mb.add(mb.inbox, "shop@example.com", "Before", "x", NOW);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let report = run_new_mail(&cx(&me), &mb.store, &none, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(report.processed, 1);

    let set = rules(vec![Rule::new("r", from("shop@"), vec![Action::Flag])]);
    let after = mb.add(mb.inbox, "shop@example.com", "After", "x", NOW + 1);
    run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert!(!mb.message(before).flags.flagged);
    assert!(mb.message(after).flags.flagged);
}
