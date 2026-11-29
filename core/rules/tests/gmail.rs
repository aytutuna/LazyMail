mod common;

use common::{FakeOps, Held, Mailbox, NOW};
use lazymail_rules::{
    archive, plan_archive, revert, run_new_mail, Action, Conditions, Context, Reverted, Rule,
    RuleSet, INBOX_LABEL,
};
use lazymail_smtp::Address;

fn me() -> Address {
    Address::named("Me", "me@example.test")
}

fn cx(me: &Address) -> Context<'_> {
    Context {
        address: "me@example.test",
        me,
        now: NOW,
        gmail: true,
    }
}

fn shop_rule(actions: Vec<Action>) -> RuleSet {
    let mut set = RuleSet::default();
    let from = Conditions {
        from: vec!["shop@".into()],
        ..Conditions::default()
    };
    set.save(Rule::new("shop", from, actions)).unwrap();
    set
}

async fn started(mb: &Mailbox, set: &RuleSet) {
    let me = me();
    let mut ops = FakeOps::new(mb);
    let report = run_new_mail(&cx(&me), &mb.store, set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert!(report.first_run);
}

#[tokio::test]
async fn rules_run_on_the_mail_that_carries_the_inbox_label() {
    let mb = Mailbox::gmail();
    let set = shop_rule(vec![
        Action::Label {
            name: "Shops".into(),
        },
        Action::MarkRead,
    ]);
    started(&mb, &set).await;
    let inbox = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    mb.label(inbox, &[INBOX_LABEL]);
    // Mail that has left the Inbox, and mail in another label, are not the Inbox.
    let archived = mb.add(mb.inbox, "shop@example.com", "Old", "x", NOW + 1);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(report.processed, 1, "{report:?}");
    assert!(mb.message(inbox).labels.contains(&"Shops".to_string()));
    assert!(mb.message(inbox).flags.seen);
    assert!(!mb.message(archived).flags.seen);
}

#[tokio::test]
async fn a_move_on_gmail_changes_labels_and_can_be_undone() {
    let mb = Mailbox::gmail();
    let set = shop_rule(vec![Action::Move {
        folder: "Receipts".into(),
    }]);
    started(&mb, &set).await;
    let id = mb.add(mb.inbox, "shop@example.com", "Order", "x", NOW);
    mb.label(id, &[INBOX_LABEL, "Starred"]);
    let me = me();
    let mut ops = FakeOps::new(&mb);
    let report = run_new_mail(&cx(&me), &mb.store, &set, &mut ops, &mut Held(true))
        .await
        .unwrap();
    assert_eq!(report.processed, 1);
    let labels = mb.message(id).labels;
    assert!(labels.contains(&"Receipts".to_string()), "{labels:?}");
    assert!(!labels.contains(&INBOX_LABEL.to_string()), "{labels:?}");
    assert!(labels.contains(&"Starred".to_string()));

    let entry = mb
        .store
        .lock()
        .unwrap()
        .undo_entries(NOW)
        .unwrap()
        .remove(0);
    let back = revert(&mb.store, &mut ops, &entry, NOW).await.unwrap();
    assert_eq!(back, Reverted::Restored);
    let labels = mb.message(id).labels;
    assert!(labels.contains(&INBOX_LABEL.to_string()), "{labels:?}");
    assert!(!labels.contains(&"Receipts".to_string()), "{labels:?}");
}

#[tokio::test]
async fn archiving_a_sender_on_gmail_takes_the_inbox_label_off() {
    let mb = Mailbox::gmail();
    let a = mb.add(mb.inbox, "news@news.example", "One", "x", NOW - 2);
    let b = mb.add(mb.inbox, "news@news.example", "Two", "x", NOW - 1);
    let gone = mb.add(mb.inbox, "news@news.example", "Three", "x", NOW);
    for id in [a, b] {
        mb.label(id, &[INBOX_LABEL]);
    }
    mb.label(gone, &["Receipts"]);
    let plan = plan_archive(&mb.store.lock().unwrap(), "news@news.example", true).unwrap();
    assert_eq!(plan.messages, [b, a]);
    assert_eq!(plan.folder, "[Gmail]/All Mail");

    let mut ops = FakeOps::new(&mb);
    let report = archive(&plan, &mut ops, NOW).await;
    assert_eq!((report.moved, report.failed.len()), (2, 0));
    for id in [a, b] {
        assert!(mb.message(id).labels.is_empty());
    }
    assert_eq!(mb.store.lock().unwrap().undo_entries(NOW).unwrap().len(), 2);
}
