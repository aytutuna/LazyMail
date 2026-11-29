use std::sync::Mutex;

use lazymail_smtp::{Address, Draft};
use lazymail_store::{Flags, Message, Store};

use crate::done::{self, Done};
use crate::error::{Error, Result};
use crate::model::{plain_text, Action, Rule, RuleSet, RunOn, Verdict};
use crate::ops::{Journal, Lease, MailOps, INBOX_LABEL};
use crate::undo::{self, DraftUndo, FlagsUndo, LabelUndo};

/// Most messages one run looks at; the next run takes the rest.
const BATCH: usize = 500;

/// The lease is asked again after this many messages. The lease from the settings folder writes a
/// message to the mailbox each time it is renewed, so it is not asked for every message.
const LEASE_CHECK_EVERY: usize = 20;

/// A message that still has no text is waited for this long (seconds after its date) when a
/// rule looks at words, so a sync that has fetched the header but not the body yet does not
/// make the rule miss it.
const BODY_WAIT: i64 = 3600;

pub struct Context<'a> {
    /// The account's address in lower case: what a rule's account condition names, the same on
    /// every device, unlike the account's id.
    pub address: &'a str,
    /// The account's own address, which a forwarded draft comes from.
    pub me: &'a Address,
    /// Unix seconds.
    pub now: i64,
    /// A Gmail account files mail by label: its Inbox is the \Inbox label on All Mail rows, and
    /// a move is a label change.
    pub gmail: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Done,
    /// The message was already as the action wants it.
    Unchanged,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub rule: String,
    pub message_id: i64,
    pub action: Action,
    pub effect: Effect,
}

/// A message a rule wants the person told about; the app shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub rule: String,
    pub rule_name: String,
    pub message_id: i64,
    pub from: String,
    pub subject: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// Another device runs the rules.
    NotMainComputer,
    /// The lease went to another device in the middle of the run.
    LeaseLost,
    /// A message waits for its text and the next run looks again.
    WaitingForBody,
}

#[derive(Debug, Default)]
pub struct Report {
    /// Messages the rules have been through.
    pub processed: usize,
    pub outcomes: Vec<Outcome>,
    pub notices: Vec<Notice>,
    pub stopped: Option<Stopped>,
    /// This was the first run: mail already in the Inbox is left alone and the rules start
    /// with mail that arrives from now on.
    pub first_run: bool,
    /// More new mail is waiting than one run takes.
    pub more: bool,
}

/// Runs the person's rules on the Inbox mail that arrived since the last run.
///
/// Only the lease holder runs: the main computer, or another device once the main computer has
/// been silent for ten minutes. The rest return at once. Each message is marked done before the
/// next one starts, so a rule never runs twice on a message, even when a run stops half way,
/// and the mail the rules have been through is also written to the synced settings, so the
/// device that takes over does not run them again. The lease is checked again every 20
/// messages. An action that fails is reported and not tried again. Rules on the server
/// (`RunOn::Server`) are skipped: the server runs them.
pub async fn run_new_mail<O: MailOps, L: Lease + Journal>(
    cx: &Context<'_>,
    store: &Mutex<Store>,
    rules: &RuleSet,
    ops: &mut O,
    lease: &mut L,
) -> Result<Report> {
    let mut report = Report::default();
    if !lease.held().await? {
        report.stopped = Some(Stopped::NotMainComputer);
        return Ok(report);
    }
    let key = done::setting_key(cx.address);
    let mut done = lease
        .read(&key)
        .await?
        .map(|json| Done::parse(&json))
        .transpose()?;
    let ids = {
        let s = store.lock().unwrap();
        let scope = s.inbox_scope(cx.gmail)?;
        let mark = match (s.rules_watermark()?, &done) {
            (Some(mark), _) => mark,
            (None, None) => {
                s.set_rules_watermark(s.last_arrival()?)?;
                let floor = s.newest_date(&scope)?;
                let mut started = Done::starting_at(floor);
                // Mail dated the second of the floor cannot be told from mail that arrives
                // later in that second by its date, so the first is named.
                for id in s.ids_dated(&scope, floor)? {
                    if let Some(m) = s.message(id)? {
                        started.add(&m, floor);
                    }
                }
                done = Some(started);
                report.first_run = true;
                0
            }
            // Another device has started: mail dated before its floor is left alone here too,
            // which `Done::has` sees. Arrival order does not follow date order, so the start is
            // the first arrival of anything from the floor on.
            (None, Some(d)) => match s.first_arrival_from(&scope, d.floor())? {
                Some(first) => first - 1,
                None => s.last_arrival()?,
            },
        };
        if report.first_run {
            Vec::new()
        } else {
            s.messages_after(&scope, mark, BATCH + 1)?
        }
    };
    let mut done = done.unwrap_or_default();
    report.more = ids.len() > BATCH;
    let mine: Vec<&Rule> = rules
        .rules()
        .iter()
        .filter(|r| r.enabled && r.on == RunOn::Computer && r.applies_to(cx.address))
        .collect();
    let mut ceiling = i64::MAX;
    for (n, (id, arrival)) in ids.into_iter().take(BATCH).enumerate() {
        if n % LEASE_CHECK_EVERY == 0 {
            let s = store.lock().unwrap();
            let scope = s.inbox_scope(cx.gmail)?;
            let from = s.rules_watermark()?.unwrap_or(0);
            ceiling = s.oldest_date_after(&scope, from)?.unwrap_or(i64::MAX);
        }
        if n > 0 && n % LEASE_CHECK_EVERY == 0 {
            write_done(lease, &key, &mut done).await?;
            if !lease.held().await? {
                report.stopped = Some(Stopped::LeaseLost);
                break;
            }
        }
        let Some(m) = store.lock().unwrap().message(id)? else {
            store.lock().unwrap().set_rules_watermark(arrival)?;
            continue;
        };
        if done.has(&m) {
            store.lock().unwrap().set_rules_watermark(arrival)?;
            continue;
        }
        if waits_for_body(&mine, &m, cx) {
            report.stopped = Some(Stopped::WaitingForBody);
            break;
        }
        for rule in &mine {
            if rule.verdict(&m, cx.address) != Verdict::Yes {
                continue;
            }
            for action in &rule.actions {
                let effect = apply(cx, store, rule, &m, action, ops, &mut report.notices).await;
                report.outcomes.push(Outcome {
                    rule: rule.id.clone(),
                    message_id: id,
                    action: action.clone(),
                    effect,
                });
            }
            if rule.moves() {
                break;
            }
        }
        store.lock().unwrap().set_rules_watermark(arrival)?;
        done.add(&m, ceiling);
        report.processed += 1;
    }
    write_done(lease, &key, &mut done).await?;
    Ok(report)
}

async fn write_done<J: Journal>(journal: &mut J, key: &str, done: &mut Done) -> Result<()> {
    if done.dirty {
        journal.write(key, &done.to_json()).await?;
        done.dirty = false;
    }
    Ok(())
}

fn waits_for_body(rules: &[&Rule], m: &Message, cx: &Context<'_>) -> bool {
    cx.now - m.date < BODY_WAIT
        && rules
            .iter()
            .any(|r| r.verdict(m, cx.address) == Verdict::NeedsBody)
}

async fn apply<O: MailOps>(
    cx: &Context<'_>,
    store: &Mutex<Store>,
    rule: &Rule,
    m: &Message,
    action: &Action,
    ops: &mut O,
    notices: &mut Vec<Notice>,
) -> Effect {
    match act(cx, store, rule, m, action, ops, notices).await {
        Ok(effect) => effect,
        Err(e) => Effect::Failed(e.to_string()),
    }
}

async fn act<O: MailOps>(
    cx: &Context<'_>,
    store: &Mutex<Store>,
    rule: &Rule,
    m: &Message,
    action: &Action,
    ops: &mut O,
    notices: &mut Vec<Notice>,
) -> Result<Effect> {
    // The message as it is now: an earlier rule may have changed it.
    let now = store
        .lock()
        .unwrap()
        .message(m.id)?
        .ok_or(lazymail_store::Error::NotFound)?;
    match action {
        Action::Label { name } => {
            if now.labels.contains(name) {
                return Ok(Effect::Unchanged);
            }
            let entry = LabelUndo {
                rule: rule.id.clone(),
                message_id: m.id,
                label: name.clone(),
            };
            // The entry is written first: a crash right after the change must not leave a
            // change that cannot be undone. One for a change that failed is taken out again.
            let undo = store.lock().unwrap().push_undo(
                undo::LABEL,
                &serde_json::to_vec(&entry)?,
                cx.now,
            )?;
            if let Err(e) = ops.set_label(m.id, name, true).await {
                store.lock().unwrap().take_undo(undo, cx.now)?;
                return Err(e);
            }
            Ok(Effect::Done)
        }
        Action::Move { folder } if cx.gmail => {
            let out = !now.labels.iter().any(|l| l == INBOX_LABEL);
            let has = now.labels.contains(folder);
            if out && has {
                return Ok(Effect::Unchanged);
            }
            // Only a label this rule put on is taken off again by Undo.
            let to = (!has).then_some(folder.as_str());
            ops.leave_inbox(m.id, to, cx.now).await?;
            Ok(Effect::Done)
        }
        Action::Move { folder } => {
            let target = folder_by_name(&store.lock().unwrap(), folder)?;
            if now.folder_id == target {
                return Ok(Effect::Unchanged);
            }
            ops.move_to(m.id, target, cx.now).await?;
            Ok(Effect::Done)
        }
        Action::Flag => change_flags(cx, store, rule, &now, ops, |f| f.flagged = true).await,
        Action::MarkRead => change_flags(cx, store, rule, &now, ops, |f| f.seen = true).await,
        Action::Notify => {
            notices.push(Notice {
                rule: rule.id.clone(),
                rule_name: rule.name.clone(),
                message_id: m.id,
                from: sender(m),
                subject: m.subject.clone(),
            });
            Ok(Effect::Done)
        }
        Action::ForwardDraft { to } => {
            let built = lazymail_smtp::build(&forward(&now, rule, to, cx.me))?;
            let draft = ops.save_draft(&built.raw, &built.message_id).await?;
            let entry = DraftUndo {
                rule: rule.id.clone(),
                message_id: m.id,
                draft,
            };
            store
                .lock()
                .unwrap()
                .push_undo(undo::DRAFT, &serde_json::to_vec(&entry)?, cx.now)?;
            Ok(Effect::Done)
        }
    }
}

async fn change_flags<O: MailOps>(
    cx: &Context<'_>,
    store: &Mutex<Store>,
    rule: &Rule,
    now: &Message,
    ops: &mut O,
    set: impl Fn(&mut Flags),
) -> Result<Effect> {
    let before = now.flags;
    let mut after = before;
    set(&mut after);
    if after == before {
        return Ok(Effect::Unchanged);
    }
    let entry = FlagsUndo {
        rule: rule.id.clone(),
        message_id: now.id,
        before: (before.seen, before.flagged),
        after: (after.seen, after.flagged),
    };
    let undo =
        store
            .lock()
            .unwrap()
            .push_undo(undo::FLAGS, &serde_json::to_vec(&entry)?, cx.now)?;
    if let Err(e) = ops.set_flags(now.id, after).await {
        store.lock().unwrap().take_undo(undo, cx.now)?;
        return Err(e);
    }
    Ok(Effect::Done)
}

pub(crate) fn folder_by_name(store: &Store, name: &str) -> Result<i64> {
    let folders = store.folders()?;
    folders
        .iter()
        .find(|f| f.name == name)
        .or_else(|| folders.iter().find(|f| f.name.eq_ignore_ascii_case(name)))
        .map(|f| f.id)
        .ok_or_else(|| Error::NoFolder(name.to_string()))
}

fn forward_id(rule: &Rule, m: &Message) -> String {
    let own = m
        .message_id
        .as_deref()
        .map(|id| id.trim_matches(|c| c == '<' || c == '>'))
        .filter(|id| !id.is_empty());
    let own = match own {
        Some(id) => id.to_string(),
        None => format!("row{}", m.id),
    };
    let own: String = own
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-+=".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("fwd.{}.{own}@alazy.invalid", rule.id)
}

fn sender(m: &Message) -> String {
    if m.from_name.is_empty() {
        m.from_addr.clone()
    } else {
        format!("{} <{}>", m.from_name, m.from_addr)
    }
}

/// An inline forward, like Outlook's: the original's headers and text under the new message.
/// Attachments are not carried; their names are listed.
///
/// The same message and rule give the same draft, down to its Message-ID and date, so one saved
/// before a crash is found again when the run starts over.
fn forward(m: &Message, rule: &Rule, to: &str, me: &Address) -> Draft {
    let body = match (&m.body_text, &m.body_html) {
        (Some(t), _) if !t.trim().is_empty() => t.clone(),
        (_, Some(h)) => plain_text(h),
        _ => m.preview.clone(),
    };
    let mut text = format!(
        "\n\n---------- Forwarded message ----------\nFrom: {}\nSubject: {}\nTo: {}\n",
        sender(m),
        m.subject,
        m.to
    );
    if !m.cc.is_empty() {
        text.push_str(&format!("Cc: {}\n", m.cc));
    }
    text.push('\n');
    text.push_str(&body);
    if !m.attachments.is_empty() {
        let names: Vec<&str> = m.attachments.iter().map(|a| a.filename.as_str()).collect();
        text.push_str(&format!("\n\n[Not included: {}]\n", names.join(", ")));
    }
    let subject = if m.subject.to_lowercase().starts_with("fwd:") {
        m.subject.clone()
    } else {
        format!("Fwd: {}", m.subject)
    };
    Draft {
        from: Some(me.clone()),
        to: vec![Address::new(to)],
        subject,
        text: Some(text),
        date: m.date,
        message_id: Some(forward_id(rule, m)),
        ..Draft::default()
    }
}
