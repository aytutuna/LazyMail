mod common;

use common::{Mailbox, NOW};
use lazymail_rules::{Action, Conditions, Error, Rule, RuleSet, RunOn, Verdict};

fn rule(c: Conditions) -> Rule {
    Rule::new("r", c, vec![Action::Flag])
}

#[test]
fn conditions_all_have_to_hold_and_a_list_needs_one_entry() {
    let mb = Mailbox::new();
    let id = mb.add_with(
        mb.inbox,
        "Ann Shop <ann@shop.example>",
        "Your Order shipped",
        "Parcel is on its way",
        NOW,
        "",
    );
    let m = mb.message(id);
    let v = |c: Conditions| rule(c).verdict(&m, "acct");
    let from = |s: &str| Conditions {
        from: vec![s.into()],
        ..Conditions::default()
    };

    assert_eq!(v(from("SHOP.EXAMPLE")), Verdict::Yes);
    assert_eq!(v(from("ann shop")), Verdict::Yes);
    assert_eq!(v(from("bob")), Verdict::No);
    assert_eq!(
        v(Conditions {
            from: vec!["bob".into(), "ann@".into()],
            ..Conditions::default()
        }),
        Verdict::Yes
    );
    assert_eq!(
        v(Conditions {
            to: vec!["me@example.test".into()],
            ..Conditions::default()
        }),
        Verdict::Yes
    );
    assert_eq!(
        v(Conditions {
            subject: vec!["order".into()],
            words: vec!["parcel".into()],
            ..Conditions::default()
        }),
        Verdict::Yes
    );
    // One failing condition is enough.
    assert_eq!(
        v(Conditions {
            subject: vec!["order".into()],
            words: vec!["invoice".into()],
            ..Conditions::default()
        }),
        Verdict::No
    );
    assert_eq!(
        v(Conditions {
            attachment: Some(true),
            ..from("ann")
        }),
        Verdict::No
    );
    assert_eq!(
        v(Conditions {
            attachment: Some(false),
            ..from("ann")
        }),
        Verdict::Yes
    );
    assert_eq!(
        v(Conditions {
            account: Some("other".into()),
            ..from("ann")
        }),
        Verdict::No
    );
    assert_eq!(
        v(Conditions {
            account: Some("acct".into()),
            ..from("ann")
        }),
        Verdict::Yes
    );
}

#[test]
fn words_are_read_from_html_when_there_is_no_text() {
    let mb = Mailbox::new();
    let id = mb.add(mb.inbox, "a@example.com", "Hi", "", NOW);
    mb.store
        .lock()
        .unwrap()
        .set_bodies(id, None, Some("<p>Your <b>invoice</b> is ready</p>"))
        .unwrap();
    let m = mb.message(id);
    let words = |w: &str| {
        rule(Conditions {
            words: vec![w.into()],
            ..Conditions::default()
        })
        .verdict(&m, "acct")
    };
    assert_eq!(words("invoice"), Verdict::Yes);
    assert_eq!(words("<b>"), Verdict::No);
}

#[test]
fn a_rule_has_to_say_something_and_do_something() {
    let ok = rule(Conditions {
        from: vec!["a".into()],
        ..Conditions::default()
    });
    assert!(ok.validate().is_ok());

    let mut r = ok.clone();
    r.conditions = Conditions {
        account: Some("acct".into()),
        ..Conditions::default()
    };
    assert!(matches!(r.validate(), Err(Error::Invalid(_))));

    let mut r = ok.clone();
    r.actions.clear();
    assert!(r.validate().is_err());

    let mut r = ok.clone();
    r.name = " ".into();
    assert!(r.validate().is_err());

    let mut r = ok.clone();
    r.conditions.from = vec!["a\r\nBcc: x".into()];
    assert!(r.validate().is_err());

    for bad in [
        "nobody",
        "a@b",
        "a b@c.d",
        "a@b.c, d@e.f",
        "<a@b.c>",
        "a@b.c\r\nBcc: d@e.f",
    ] {
        let mut r = ok.clone();
        r.actions = vec![Action::ForwardDraft { to: bad.into() }];
        assert!(r.validate().is_err(), "{bad}");
    }
    let mut r = ok.clone();
    r.actions = vec![Action::ForwardDraft {
        to: "books@example.org".into(),
    }];
    assert!(r.validate().is_ok());
}

#[test]
fn the_rule_set_round_trips_through_the_synced_setting() {
    let mut set = RuleSet::default();
    let mut a = rule(Conditions {
        from: vec!["shop".into()],
        ..Conditions::default()
    });
    a.actions = vec![
        Action::Label {
            name: "Bills".into(),
        },
        Action::Move {
            folder: "Receipts".into(),
        },
        Action::Notify,
    ];
    let b = rule(Conditions {
        words: vec!["invoice".into()],
        attachment: Some(true),
        ..Conditions::default()
    });
    set.save(a.clone()).unwrap();
    set.save(b.clone()).unwrap();
    let back = RuleSet::parse(&set.to_json()).unwrap();
    assert_eq!(back, set);
    assert_eq!(back.rules().len(), 2);

    // Saving with the same id replaces; the order stays.
    let mut changed = a.clone();
    changed.enabled = false;
    set.save(changed).unwrap();
    assert_eq!(set.rules().len(), 2);
    assert!(!set.get(&a.id).unwrap().enabled);
    assert_eq!(set.rules()[0].id, a.id);

    set.mark_on_server(&[a.id.clone()]);
    assert_eq!(set.get(&a.id).unwrap().on, RunOn::Server);
    set.mark_on_computer(&[a.id.clone()]);
    assert_eq!(set.get(&a.id).unwrap().on, RunOn::Computer);
    assert!(set.remove(&b.id));
    assert!(!set.remove(&b.id));
}

#[test]
fn rules_from_a_newer_version_or_with_nonsense_are_refused() {
    assert!(RuleSet::parse(r#"{"version":2,"rules":[]}"#).is_err());
    assert!(RuleSet::parse("not json").is_err());
    let empty = r#"{"version":1,"rules":[{"id":"a1","name":"x","enabled":true,
        "conditions":{},"actions":[{"do":"flag"}]}]}"#;
    assert!(RuleSet::parse(empty).is_err());
    assert!(RuleSet::parse(r#"{"version":1,"rules":[]}"#)
        .unwrap()
        .rules()
        .is_empty());
}

#[test]
fn an_account_condition_names_the_address_in_any_case() {
    let mut r = rule(named("ann"));
    r.conditions.account = Some("Me@Example.test".into());
    assert!(r.applies_to("me@example.test"));
    assert!(r.only_for("ME@EXAMPLE.TEST"));
    assert!(!r.applies_to("you@example.test"));
    assert!(!r.only_for("you@example.test"));
}

#[test]
fn rules_that_name_an_account_by_its_id_move_to_its_address() {
    let mut set = RuleSet::default();
    let mut r = rule(named("ann"));
    r.conditions.account = Some("a1b2c3".into());
    set.save(r.clone()).unwrap();
    let mut other = rule(named("bob"));
    other.id = "other".into();
    other.conditions.account = Some("ffff".into());
    set.save(other).unwrap();
    assert!(set.rename_account("a1b2c3", "Me@Example.test"));
    assert_eq!(
        set.get(&r.id).unwrap().conditions.account.as_deref(),
        Some("me@example.test")
    );
    assert_eq!(
        set.get("other").unwrap().conditions.account.as_deref(),
        Some("ffff")
    );
    assert!(!set.rename_account("a1b2c3", "me@example.test"));
}

fn named(who: &str) -> Conditions {
    Conditions {
        from: vec![who.into()],
        ..Conditions::default()
    }
}

#[test]
fn server_rules_for_lists_only_that_addresses_server_rules() {
    let mut set = RuleSet::default();
    let mut add = |id: &str, account: &str, on: RunOn| {
        let mut r = rule(named("x"));
        r.id = id.into();
        r.conditions.account = Some(account.into());
        r.on = on;
        set.save(r).unwrap();
    };
    add("a1", "me@example.test", RunOn::Server);
    add("a2", "Me@Example.test", RunOn::Server);
    add("b1", "you@example.test", RunOn::Server);
    add("c1", "me@example.test", RunOn::Computer);

    let ids: Vec<&str> = set
        .server_rules_for("me@example.test")
        .iter()
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(ids, ["a1", "a2"]);
}
