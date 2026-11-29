mod common;

use std::collections::{BTreeMap, HashMap};

use common::*;
use lazymail_organize::score::{self, fixtures};
use lazymail_organize::{Config, UNSURE};
use serde_json::json;

#[test]
fn the_set_has_500_emails_in_the_eleven_folders() {
    let set = fixtures();
    assert_eq!(set.len(), 500);
    let mut per: BTreeMap<&str, usize> = BTreeMap::new();
    for f in &set {
        *per.entry(f.folder.as_str()).or_default() += 1;
    }
    let config = Config::default();
    assert_eq!(per.len(), config.folders.len());
    for folder in &config.folders {
        let want = if folder == UNSURE { 50 } else { 45 };
        assert_eq!(per[folder.as_str()], want, "{folder}");
    }
    let ids: std::collections::HashSet<u32> = set.iter().map(|f| f.id).collect();
    assert_eq!(ids.len(), 500);
    // Invented senders only, on reserved domains.
    assert!(set.iter().all(|f| f.from_addr.ends_with(".example")));
    // Some senders send mail that belongs in two folders.
    let mut folders_of: HashMap<&str, std::collections::HashSet<&str>> = HashMap::new();
    for f in &set {
        folders_of
            .entry(&f.from_addr)
            .or_default()
            .insert(&f.folder);
    }
    let mixed = folders_of.values().filter(|s| s.len() > 1).count();
    assert!(mixed >= 3, "{mixed} mixed senders");
}

/// Knows the answers: the folder most of a sender's mail belongs to, and for single emails the
/// folder of the subject.
fn oracle() -> Script {
    let set = fixtures();
    let mut by_addr: HashMap<String, HashMap<String, u32>> = HashMap::new();
    let mut by_subject: HashMap<String, String> = HashMap::new();
    for f in &set {
        *by_addr
            .entry(f.from_addr.clone())
            .or_default()
            .entry(f.folder.clone())
            .or_default() += 1;
        by_subject.insert(f.subject.clone(), f.folder.clone());
    }
    Script::new(move |r| {
        let rows = items(r);
        let out: Vec<_> = if r.task == "sort" {
            rows.iter()
                .map(|(n, t)| {
                    let counts = &by_addr[&sender_of(t)];
                    let best = counts
                        .iter()
                        .max_by_key(|(f, c)| (**c, f.as_str()))
                        .unwrap()
                        .0;
                    json!({"n": n, "category": best, "mixed": counts.len() > 1})
                })
                .collect()
        } else {
            rows.iter()
                .map(|(n, t)| {
                    let subject = t.split_once(": ").map_or(t.as_str(), |(_, s)| s);
                    json!({"n": n, "category": by_subject[subject]})
                })
                .collect()
        };
        let key = if r.task == "sort" {
            "senders"
        } else {
            "emails"
        };
        Ok(json!({ key: out }).to_string())
    })
}

#[tokio::test]
async fn an_engine_that_knows_the_answers_scores_every_email() {
    let engine = oracle();
    let p = parts();
    let report = score::run(&p.ai(&engine), &Config::default())
        .await
        .unwrap();
    assert_eq!(report.total, 500);
    assert_eq!(report.correct, 500, "{}", report.to_text());
    assert_eq!(
        (report.misfiled, report.left_unsure, report.unanswered),
        (0, 0, 0)
    );
    assert!((report.macro_f1 - 1.0).abs() < 1e-9);
    assert!(report.confusion.is_empty());
    // 107 senders in five requests, then the mixed senders' emails.
    assert!(report.requests >= 5);
    assert!(report.usage.input_tokens > 0);
}

/// A crude engine that looks for words, to show what a weaker one scores.
fn keywords() -> Script {
    const RULES: &[(&str, &[&str])] = &[
        (
            "Accounts and security",
            &[
                "verification code",
                "password",
                "sign-in",
                "security alert",
                "terms of service",
                "confirm your email",
            ],
        ),
        (
            "Travel",
            &[
                "flight",
                "hotel",
                "boarding",
                "train",
                "rental car",
                "reservation",
            ],
        ),
        (
            "School",
            &[
                "assignment",
                "grade",
                "parent-teacher",
                "course",
                "school closed",
                "field trip",
                "syllabus",
            ],
        ),
        (
            "Banking",
            &[
                "deposit",
                "transfer",
                "balance",
                "card ending",
                "account summary",
            ],
        ),
        (
            "Bills",
            &[
                "bill is ready",
                "payment due",
                "premium",
                "amount due",
                "rent for",
            ],
        ),
        ("Receipts", &["receipt", "order #", "your order"]),
        (
            "Promotions",
            &[
                "% off",
                "sale",
                "free shipping",
                "new arrivals",
                "exclusive offer",
                "members save",
            ],
        ),
        (
            "Newsletters",
            &["issue #", "this week in", "digest", "what we learned"],
        ),
        (
            "Work",
            &[
                "meeting notes",
                "review the",
                "planning",
                "timeline",
                "standup",
                "client call",
                "action items",
            ],
        ),
        (
            "Personal",
            &[
                "dinner",
                "photos from",
                "birthday",
                "call me",
                "weekend plans",
                "visit",
            ],
        ),
    ];
    let guess = |text: &str| {
        let text = text.to_lowercase();
        RULES
            .iter()
            .find(|(_, words)| words.iter().any(|w| text.contains(w)))
            .map_or("Unsure", |(f, _)| *f)
    };
    Script::new(move |r| {
        let rows = &r.messages[0].text;
        let parts: Vec<&str> = rows.split("<item n=\"").skip(1).collect();
        let out: Vec<_> = parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if r.task == "sort" {
                    json!({"n": i + 1, "category": guess(p), "mixed": false})
                } else {
                    json!({"n": i + 1, "category": guess(p)})
                }
            })
            .collect();
        let key = if r.task == "sort" {
            "senders"
        } else {
            "emails"
        };
        Ok(json!({ key: out }).to_string())
    })
}

#[tokio::test]
async fn a_crude_engine_scores_lower_and_the_report_says_where_it_went_wrong() {
    let engine = keywords();
    let p = parts();
    let report = score::run(&p.ai(&engine), &Config::default())
        .await
        .unwrap();
    println!("{}", report.to_text());
    assert!(
        report.accuracy > 0.4 && report.accuracy < 1.0,
        "{}",
        report.to_text()
    );
    assert_eq!(
        report.correct + report.misfiled + report.left_unsure + report.unanswered,
        500
    );
    assert!(!report.confusion.is_empty());
    let banking = report
        .folders
        .iter()
        .find(|f| f.folder == "Banking")
        .unwrap();
    assert_eq!(banking.expected, 45);
}

#[test]
fn scores_follow_the_definitions() {
    let pairs: Vec<(String, Option<String>)> = vec![
        ("Bills".into(), Some("Bills".into())),
        ("Bills".into(), Some("Banking".into())),
        ("Bills".into(), Some(UNSURE.into())),
        ("Banking".into(), Some("Banking".into())),
        ("Banking".into(), None),
    ];
    let folders = vec![
        "Bills".to_string(),
        "Banking".to_string(),
        UNSURE.to_string(),
    ];
    let r = score::score(&pairs, &folders, 2, Default::default());
    assert_eq!(
        (r.total, r.correct, r.misfiled, r.left_unsure, r.unanswered),
        (5, 2, 1, 1, 1)
    );
    let bills = &r.folders[0];
    assert_eq!((bills.expected, bills.predicted, bills.correct), (3, 1, 1));
    assert!((bills.precision - 1.0).abs() < 1e-9);
    assert!((bills.recall - 1.0 / 3.0).abs() < 1e-9);
    let banking = &r.folders[1];
    assert_eq!(
        (banking.expected, banking.predicted, banking.correct),
        (2, 2, 1)
    );
    assert_eq!(r.confusion.len(), 2);
}
