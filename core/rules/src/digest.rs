//! The daily newsletter digest: the day's newsletters with a short summary each, kept as a
//! record in the store for the app to show. No email is sent.

use std::sync::Mutex;

use lazymail_ai::{
    background_allowed, execute, prepare, AiLog, Engine, Item, ItemKind, Origin, Policy,
    PowerSource, PriceTable, Task,
};
use lazymail_store::{Message, Store};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::Result;
use crate::model::plain_text;
use crate::ops::Lease;

/// Newsletters summarised in one day's digest; the rest are only counted.
const MAX_ENTRIES: usize = 40;
const MAX_SUMMARY: usize = 500;
/// Folders whose mail is not the day's reading.
const SKIPPED_ROLES: [&str; 4] = ["sent", "drafts", "trash", "junk"];

/// One day, in the person's time zone, as Unix seconds.
#[derive(Debug, Clone)]
pub struct DayRange {
    /// "2026-11-29", the name the digest is kept under.
    pub label: String,
    pub start: i64,
    pub end: i64,
    /// Only mail that had arrived by this arrival number is read, so a digest never sends more
    /// than the estimate the person saw. None reads the whole day.
    pub through: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DigestEntry {
    pub message_id: i64,
    pub sender: String,
    pub subject: String,
    /// None for a newsletter the engine did not read: its account does not allow this engine,
    /// or the engine left it out.
    pub summary: Option<String>,
    /// Names the newsletter itself, so one that the store inserts again under a new row is not
    /// listed twice. Empty in digests made before it was kept.
    #[serde(default)]
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Digest {
    pub account: String,
    pub day: String,
    /// Unix seconds.
    pub created: i64,
    /// Newest first.
    pub entries: Vec<DigestEntry>,
    /// Newsletters of the day beyond the ones listed.
    pub omitted: usize,
    /// The engine and model that wrote the summaries, when one did.
    pub written_by: Option<String>,
    /// The arrival number the digest covers. A later build for the day adds the newsletters
    /// that arrived after it. Digests made before this was kept have none and stay as they are.
    #[serde(default)]
    pub through: Option<i64>,
}

#[derive(Debug)]
pub enum DigestOutcome {
    Built(Digest),
    /// The day has its digest and no newsletter has come since.
    Exists,
    NotMainComputer,
    /// Model work waits for the charger.
    OnBattery,
}

/// Whether a message is from a mailing list: it says how to unsubscribe, names a list, or is
/// marked bulk.
pub fn is_newsletter(m: &Message) -> bool {
    let Some(h) = m.headers.as_deref() else {
        return false;
    };
    h.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("list-unsubscribe:")
            || l.starts_with("list-id:")
            || l.strip_prefix("precedence:")
                .is_some_and(|v| matches!(v.trim(), "bulk" | "list"))
    })
}

fn entry_key(m: &Message) -> String {
    match m.message_id.as_deref() {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => format!(
            "{}
{}
{}",
            m.from_addr.to_lowercase(),
            m.subject,
            m.date
        ),
    }
}

struct Selection {
    /// The arrival number the selection reads through.
    through: i64,
    /// Set when the day already has a digest: the arrival number it covers.
    after: Option<i64>,
    found: Vec<Message>,
    omitted: usize,
    /// The positions in `found` whose text may go to the engine.
    allowed: Vec<usize>,
    task: Option<Task>,
}

/// The day's newsletters and the one request that summarises the allowed ones.
fn select(
    store: &Mutex<Store>,
    account: &str,
    range: &DayRange,
    engine: &dyn Engine,
    policy: &Policy,
) -> Result<Selection> {
    let (through, after, mut found) = {
        let s = store.lock().unwrap();
        let through = match range.through {
            Some(t) => t,
            None => s.last_arrival()?,
        };
        // A day that has its digest only reads what came after it, and not what it already lists
        // under another row.
        let mut listed: Vec<String> = Vec::new();
        let after = match s.digest(&range.label)? {
            Some(b) => {
                let d = serde_json::from_slice::<Digest>(&b)?;
                for e in &d.entries {
                    if !e.key.is_empty() {
                        listed.push(e.key.clone());
                    } else if let Some(m) = s.message(e.message_id)? {
                        listed.push(entry_key(&m));
                    }
                }
                Some(d.through.unwrap_or(i64::MAX))
            }
            None => None,
        };
        let skipped: Vec<i64> = s
            .folders()?
            .into_iter()
            .filter(|f| {
                f.role
                    .as_deref()
                    .is_some_and(|r| SKIPPED_ROLES.contains(&r))
            })
            .map(|f| f.id)
            .collect();
        let mut found = Vec::new();
        for id in s.messages_between(range.start, range.end, after, Some(through))? {
            if let Some(m) = s.message(id)? {
                if !skipped.contains(&m.folder_id)
                    && is_newsletter(&m)
                    && !listed.contains(&entry_key(&m))
                {
                    found.push(m);
                }
            }
        }
        (through, after, found)
    };
    found.sort_by_key(|m| std::cmp::Reverse((m.date, m.id)));
    let omitted = found.len().saturating_sub(MAX_ENTRIES);
    found.truncate(MAX_ENTRIES);

    let info = engine.info();
    let items: Vec<Item> = found
        .iter()
        .map(|m| Item {
            kind: ItemKind::Mail,
            origin: Origin::Account(account.to_string()),
            decrypted: false,
            title: format!("{} - {}", m.from_name, m.subject),
            text: m
                .body_text
                .clone()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| m.body_html.as_deref().map(plain_text))
                .unwrap_or_else(|| m.preview.clone()),
        })
        .collect();
    // The filter is applied here, so the numbers the engine answers with are the numbers of
    // the entries.
    let allowed: Vec<usize> = (0..items.len())
        .filter(|i| policy.allows(info.class, &items[*i]))
        .collect();
    let task = (!allowed.is_empty()).then(|| Task {
        name: "newsletter_digest".into(),
        instructions: "Each item is a newsletter. Summarise each in one or two plain \
                       sentences: what it announces or argues, with the one thing worth \
                       knowing. Answer for every item, by its number n."
            .into(),
        items: allowed.iter().map(|i| items[*i].clone()).collect(),
        schema: Some(json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["summaries"],
            "properties": { "summaries": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["n", "summary"],
                    "properties": {
                        "n": { "type": "integer", "minimum": 1 },
                        "summary": { "type": "string", "maxLength": MAX_SUMMARY }
                    }
                }
            }}
        })),
        size_limit: allowed.len() * 3000,
        max_output_tokens: (allowed.len() as u32 * 150 + 100).min(4000),
    });
    Ok(Selection {
        through,
        after,
        found,
        omitted,
        allowed,
        task,
    })
}

/// The request a digest of this day would send, for the cost estimate; None when nothing
/// would be sent.
pub fn digest_task(
    store: &Mutex<Store>,
    account: &str,
    range: &DayRange,
    engine: &dyn Engine,
    policy: &Policy,
) -> Result<Option<Task>> {
    Ok(select(store, account, range, engine, policy)?.task)
}

/// Makes the digest of one account's day on the main computer. The text of a newsletter goes to
/// the engine only if the account allows it; the others are listed without a summary. A day that
/// has its digest gets the newsletters that arrived since added to it, as a second part with its
/// own limit; with none, the answer is `Exists`.
#[allow(clippy::too_many_arguments)]
pub async fn build_digest<L: Lease>(
    store: &Mutex<Store>,
    account: &str,
    range: &DayRange,
    engine: &dyn Engine,
    policy: &Policy,
    prices: &PriceTable,
    log: &dyn AiLog,
    lease: &mut L,
    power: PowerSource,
    now: i64,
) -> Result<DigestOutcome> {
    let Selection {
        through,
        after,
        found,
        omitted,
        allowed,
        task,
    } = select(store, account, range, engine, policy)?;
    if after.is_some() && found.is_empty() {
        return Ok(DigestOutcome::Exists);
    }
    if !lease.held().await? {
        return Ok(DigestOutcome::NotMainComputer);
    }
    if !background_allowed(power) {
        return Ok(DigestOutcome::OnBattery);
    }
    let mut summaries: Vec<Option<String>> = vec![None; found.len()];
    let mut written_by = None;
    if let Some(task) = task {
        let info = engine.info();
        let prepared = prepare(engine, &task, policy, prices)?;
        let result = execute(engine, &prepared, prices, log, None).await?;
        written_by = Some(format!("{} {}", info.name, info.model));
        let answer = result.json.unwrap_or_default();
        for s in answer["summaries"].as_array().into_iter().flatten() {
            let n = s["n"].as_u64().unwrap_or(0) as usize;
            let text = s["summary"].as_str().unwrap_or_default().trim();
            if n >= 1 && n <= allowed.len() && !text.is_empty() {
                summaries[allowed[n - 1]] = Some(text.to_string());
            }
        }
    }
    let mut digest = load_digest(&store.lock().unwrap(), &range.label)?.unwrap_or(Digest {
        account: account.to_string(),
        day: range.label.clone(),
        created: now,
        entries: Vec::new(),
        omitted: 0,
        written_by: None,
        through: None,
    });
    digest.omitted += omitted;
    digest.written_by = written_by.or(digest.written_by);
    digest.through = Some(digest.through.map_or(through, |t| t.max(through)));
    digest
        .entries
        .extend(found.iter().zip(summaries).map(|(m, summary)| DigestEntry {
            message_id: m.id,
            sender: if m.from_name.is_empty() {
                m.from_addr.clone()
            } else {
                m.from_name.clone()
            },
            subject: m.subject.clone(),
            summary,
            key: entry_key(m),
        }));
    store
        .lock()
        .unwrap()
        .put_digest(&range.label, &serde_json::to_vec(&digest)?, now)?;
    Ok(DigestOutcome::Built(digest))
}

/// The stored digest of a day.
pub fn load_digest(store: &Store, day: &str) -> Result<Option<Digest>> {
    store
        .digest(day)?
        .map(|b| serde_json::from_slice(&b).map_err(Into::into))
        .transpose()
}
