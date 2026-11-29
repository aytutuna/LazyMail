//! The sorting test set of plan section 33: 500 invented emails with the folder each belongs
//! in, and a scorer that runs any engine over them through the organizer's own look.
//!
//! The set is made by testdata/make_sorting.py. Senders are made up, on reserved example
//! domains; there is no real person's mail in it.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use lazymail_ai::Usage;
use lazymail_store::{Flags, NewMessage, Scope, Store, StoreKey, TestWrapper};
use serde::Deserialize;

use crate::config::{Config, UNSURE};
use crate::error::Result;
use crate::protect::Protected;
use crate::{Ai, Organizer};

const SET: &str = include_str!("../testdata/sorting.json");

#[derive(Debug, Clone, Deserialize)]
pub struct Fixture {
    pub id: u32,
    pub from_name: String,
    pub from_addr: String,
    pub subject: String,
    pub body: String,
    pub folder: String,
    pub date: i64,
}

pub fn fixtures() -> Vec<Fixture> {
    serde_json::from_str(SET).expect("the test set is valid")
}

#[derive(Debug, Clone, PartialEq)]
pub struct FolderScore {
    pub folder: String,
    pub expected: u32,
    pub predicted: u32,
    pub correct: u32,
    pub precision: f64,
    pub recall: f64,
    pub f1: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub total: u32,
    pub correct: u32,
    pub accuracy: f64,
    /// Put in a wrong folder other than Unsure: the mistakes that would move mail.
    pub misfiled: u32,
    /// Put in Unsure although it belongs in a folder.
    pub left_unsure: u32,
    /// The engine gave no answer for them.
    pub unanswered: u32,
    pub macro_f1: f64,
    pub folders: Vec<FolderScore>,
    /// (expected, got, count) for every mistake, most frequent first.
    pub confusion: Vec<(String, String, u32)>,
    pub requests: u32,
    pub usage: Usage,
}

impl Report {
    pub fn to_text(&self) -> String {
        let mut out = format!(
            "{} emails: {} correct ({:.1}%), {} misfiled, {} left in Unsure, {} unanswered, macro F1 {:.3}, {} requests, {} tokens in\n",
            self.total,
            self.correct,
            self.accuracy * 100.0,
            self.misfiled,
            self.left_unsure,
            self.unanswered,
            self.macro_f1,
            self.requests,
            self.usage.input_tokens,
        );
        for f in &self.folders {
            out.push_str(&format!(
                "{:<24} expected {:>3} got {:>3} precision {:.2} recall {:.2} F1 {:.2}\n",
                f.folder, f.expected, f.predicted, f.precision, f.recall, f.f1
            ));
        }
        for (expected, got, n) in self.confusion.iter().take(10) {
            out.push_str(&format!("  {n} x {expected} -> {got}\n"));
        }
        out
    }
}

/// Runs the engine over the set. Nobody is protected in this run, so the bank and school
/// mail goes to the model like the rest; the point is how well it sorts. The look uses the
/// organizer's own prompts, answers and mixed-sender pass.
pub async fn run(ai: &Ai<'_>, config: &Config) -> Result<Report> {
    let dir = std::env::temp_dir().join(format!(
        "alazy-sorting-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let outcome = run_in(&dir, ai, config).await;
    let _ = std::fs::remove_dir_all(&dir);
    outcome
}

async fn run_in(dir: &std::path::Path, ai: &Ai<'_>, config: &Config) -> Result<Report> {
    let store = Store::open(
        dir,
        &StoreKey::generate(),
        std::sync::Arc::new(TestWrapper::new()),
    )?;
    let inbox = store.upsert_folder("INBOX", Some("inbox"))?.id;
    let set = fixtures();
    let mut ids = Vec::new();
    for f in &set {
        ids.push(store.insert_message(&NewMessage {
            folder_id: inbox,
            uid: Some(f.id),
            message_id: Some(format!("fixture{}@test", f.id)),
            subject: f.subject.clone(),
            from_name: f.from_name.clone(),
            from_addr: f.from_addr.clone(),
            date: f.date,
            flags: Flags::default(),
            body_text: Some(f.body.clone()),
            ..Default::default()
        })?);
    }
    let store = Mutex::new(store);
    let organizer = Organizer::with_protected("score", &store, config.clone(), Protected::nobody());
    let look = organizer
        .look(
            ai,
            &Scope::Folders(vec![inbox]),
            0,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .await?;
    let (senders, emails) = {
        let s = store.lock().unwrap();
        (
            s.organize_decisions()?
                .into_iter()
                .map(|d| (d.addr.clone(), d))
                .collect::<BTreeMap<_, _>>(),
            s.organize_emails()?
                .into_iter()
                .collect::<BTreeMap<i64, String>>(),
        )
    };
    let mut pairs: Vec<(String, Option<String>)> = Vec::new();
    for (f, id) in set.iter().zip(&ids) {
        let got = emails.get(id).cloned().or_else(|| {
            senders
                .get(&f.from_addr.to_lowercase())
                .filter(|d| !d.mixed)
                .map(|d| d.category.clone())
        });
        pairs.push((f.folder.clone(), got));
    }
    Ok(score(&pairs, &config.folders, look.requests, look.usage))
}

fn ratio(a: u32, b: u32) -> f64 {
    if b == 0 {
        0.0
    } else {
        a as f64 / b as f64
    }
}

/// Scores (expected, got) pairs; a None answer counts as wrong.
pub fn score(
    pairs: &[(String, Option<String>)],
    folders: &[String],
    requests: u32,
    usage: Usage,
) -> Report {
    let mut report = Report {
        total: pairs.len() as u32,
        correct: 0,
        accuracy: 0.0,
        misfiled: 0,
        left_unsure: 0,
        unanswered: 0,
        macro_f1: 0.0,
        folders: Vec::new(),
        confusion: Vec::new(),
        requests,
        usage,
    };
    let mut wrong: BTreeMap<(String, String), u32> = BTreeMap::new();
    for (expected, got) in pairs {
        match got {
            Some(g) if g == expected => report.correct += 1,
            Some(g) => {
                if g == UNSURE {
                    report.left_unsure += 1;
                } else {
                    report.misfiled += 1;
                }
                *wrong.entry((expected.clone(), g.clone())).or_default() += 1;
            }
            None => report.unanswered += 1,
        }
    }
    report.accuracy = ratio(report.correct, report.total);
    for folder in folders {
        let expected = pairs.iter().filter(|(e, _)| e == folder).count() as u32;
        let predicted = pairs
            .iter()
            .filter(|(_, g)| g.as_deref() == Some(folder))
            .count() as u32;
        let correct = pairs
            .iter()
            .filter(|(e, g)| e == folder && g.as_deref() == Some(folder))
            .count() as u32;
        let precision = ratio(correct, predicted);
        let recall = ratio(correct, expected);
        let f1 = if precision + recall == 0.0 {
            0.0
        } else {
            2.0 * precision * recall / (precision + recall)
        };
        report.folders.push(FolderScore {
            folder: folder.clone(),
            expected,
            predicted,
            correct,
            precision,
            recall,
            f1,
        });
    }
    let scored: Vec<&FolderScore> = report.folders.iter().filter(|f| f.expected > 0).collect();
    report.macro_f1 = scored.iter().map(|f| f.f1).sum::<f64>() / scored.len().max(1) as f64;
    let mut confusion: Vec<_> = wrong.into_iter().map(|((e, g), n)| (e, g, n)).collect();
    confusion.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    report.confusion = confusion;
    report
}
