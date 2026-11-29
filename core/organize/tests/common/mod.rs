#![allow(dead_code)]

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use lazymail_ai::{
    Allowance, Answer, Engine, EngineClass, EngineInfo, Error as AiError, MemoryLog, Policy,
    PriceTable, Request, TextSink, Usage,
};
use lazymail_organize::{Ai, LabelKind, Mailbox, MailboxError};
use lazymail_store::{Flags, NewMessage, Store, StoreKey, TestWrapper};
use serde_json::{json, Value};
use tempfile::TempDir;

pub const ACCOUNT: &str = "acct";

pub struct Env {
    pub store: Mutex<Store>,
    pub inbox: i64,
    pub sent: i64,
    key: [u8; 32],
    dir: TempDir,
}

pub fn env() -> Env {
    let dir = TempDir::new().unwrap();
    let key = StoreKey::generate();
    let bytes = *key.as_bytes();
    let store = Store::open(dir.path(), &key, Arc::new(TestWrapper::new())).unwrap();
    let inbox = store.upsert_folder("INBOX", Some("inbox")).unwrap().id;
    let sent = store.upsert_folder("Sent", Some("sent")).unwrap().id;
    Env {
        store: Mutex::new(store),
        inbox,
        sent,
        key: bytes,
        dir,
    }
}

static COUNTER: AtomicU32 = AtomicU32::new(1);
static NEXT_UID: AtomicU32 = AtomicU32::new(100_000);

impl Env {
    /// Another handle on the same database, as the core opens for work that holds a store
    /// across awaits.
    pub fn second_handle(&self) -> Store {
        Store::open(
            self.dir.path(),
            &StoreKey::from_bytes(self.key),
            Arc::new(TestWrapper::new()),
        )
        .unwrap()
    }

    pub fn add(&self, folder: i64, from: &str, subject: &str, body: &str, date: i64) -> i64 {
        self.add_with(folder, from, subject, body, date, Flags::default())
    }

    pub fn add_with(
        &self,
        folder: i64,
        from: &str,
        subject: &str,
        body: &str,
        date: i64,
        flags: Flags,
    ) -> i64 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = from.split('@').next().unwrap_or("").to_string();
        self.store
            .lock()
            .unwrap()
            .insert_message(&NewMessage {
                folder_id: folder,
                uid: Some(n),
                message_id: Some(format!("m{n}@test")),
                subject: subject.into(),
                from_name: name,
                from_addr: from.into(),
                to: "me@example.test".into(),
                date,
                flags,
                body_text: Some(body.into()),
                ..Default::default()
            })
            .unwrap()
    }

    pub fn message(&self, id: i64) -> lazymail_store::Message {
        self.store.lock().unwrap().message(id).unwrap().unwrap()
    }

    pub fn folder_name(&self, id: i64) -> String {
        self.store.lock().unwrap().folder(id).unwrap().unwrap().name
    }

    pub fn folder_of(&self, id: i64) -> String {
        self.folder_name(self.message(id).folder_id)
    }
}

type Reply = Box<dyn Fn(&Request) -> Result<String, AiError> + Send + Sync>;

/// An engine that answers from a function and remembers what it was asked.
pub struct Script {
    pub requests: Mutex<Vec<Request>>,
    reply: Reply,
    latency: Duration,
    class: EngineClass,
}

impl Script {
    pub fn new(
        reply: impl Fn(&Request) -> Result<String, AiError> + Send + Sync + 'static,
    ) -> Script {
        Script {
            requests: Mutex::new(Vec::new()),
            reply: Box::new(reply),
            latency: Duration::ZERO,
            class: EngineClass::Local,
        }
    }

    pub fn with_latency(mut self, latency: Duration) -> Script {
        self.latency = latency;
        self
    }

    pub fn hosted(mut self) -> Script {
        self.class = EngineClass::Hosted;
        self
    }

    pub fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// Every title the engine was shown, over all requests.
    pub fn seen(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .flat_map(|r| items(r).into_iter().map(|(_, t)| t))
            .collect()
    }
}

#[async_trait]
impl Engine for Script {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            class: self.class,
            name: "script".into(),
            model: "script".into(),
        }
    }

    async fn complete(
        &self,
        request: &Request,
        _sink: Option<TextSink<'_>>,
    ) -> Result<Answer, AiError> {
        self.requests.lock().unwrap().push(request.clone());
        if !self.latency.is_zero() {
            tokio::time::sleep(self.latency).await;
        }
        Ok(Answer {
            text: (self.reply)(request)?,
            usage: Usage {
                input_tokens: 100,
                output_tokens: 10,
            },
            allowance: None::<Allowance>,
        })
    }
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The items of a request as (number, title).
pub fn items(request: &Request) -> Vec<(usize, String)> {
    let text = &request.messages[0].text;
    text.split("<item n=\"")
        .skip(1)
        .map(|part| {
            let (n, rest) = part.split_once('"').unwrap();
            let title = rest
                .split_once("<title>")
                .and_then(|(_, t)| t.split_once("</title>"))
                .map(|(t, _)| unescape(t))
                .unwrap_or_default();
            (n.parse().unwrap(), title)
        })
        .collect()
}

/// The address in a sender item's title, "Name <addr>, 3 emails".
pub fn sender_of(title: &str) -> String {
    let start = title.find('<').unwrap() + 1;
    let end = title.find('>').unwrap();
    title[start..end].to_string()
}

/// An engine that sorts by a rule on the sender address and, for single emails, on the subject.
pub fn sorting(
    by_sender: impl Fn(&str) -> (&'static str, bool) + Send + Sync + 'static,
    by_subject: impl Fn(&str) -> &'static str + Send + Sync + 'static,
) -> Script {
    Script::new(move |r| {
        let rows = items(r);
        let out: Vec<Value> = if r.task == "sort" {
            rows.iter()
                .map(|(n, t)| {
                    let (category, mixed) = by_sender(&sender_of(t));
                    json!({"n": n, "category": category, "mixed": mixed})
                })
                .collect()
        } else {
            rows.iter()
                .map(|(n, t)| {
                    let subject = t.split_once(": ").map_or(t.as_str(), |(_, s)| s);
                    json!({"n": n, "category": by_subject(subject)})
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

pub struct AiParts {
    pub policy: Policy,
    pub prices: PriceTable,
    pub log: MemoryLog,
}

pub fn parts() -> AiParts {
    AiParts {
        policy: Policy::default(),
        prices: PriceTable::builtin(),
        log: MemoryLog::default(),
    }
}

impl AiParts {
    pub fn ai<'a>(&'a self, engine: &'a dyn Engine) -> Ai<'a> {
        Ai {
            engine,
            policy: &self.policy,
            prices: &self.prices,
            log: &self.log,
        }
    }
}

/// A server that changes the store the way the real calls do and remembers what it was asked.
pub struct FakeMailbox<'a> {
    pub store: &'a Mutex<Store>,
    pub kind: LabelKind,
    pub calls: Vec<String>,
    /// The call number (counting from 1) from which every call fails as a lost connection.
    pub fatal_from: Option<usize>,
    pub refuse: HashSet<i64>,
    pub no_keywords: bool,
}

impl<'a> FakeMailbox<'a> {
    pub fn new(store: &'a Mutex<Store>, kind: LabelKind) -> FakeMailbox<'a> {
        FakeMailbox {
            store,
            kind,
            calls: Vec::new(),
            fatal_from: None,
            refuse: HashSet::new(),
            no_keywords: false,
        }
    }

    pub fn moves(&self) -> usize {
        self.calls.iter().filter(|c| c.starts_with("move")).count()
    }

    pub fn relabels(&self) -> usize {
        self.calls
            .iter()
            .filter(|c| c.starts_with("relabel"))
            .count()
    }

    fn call(&mut self, what: String) -> Result<(), MailboxError> {
        self.calls.push(what);
        match self.fatal_from {
            Some(n) if self.calls.len() >= n => Err(MailboxError::Fatal("connection lost".into())),
            _ => Ok(()),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl Mailbox for FakeMailbox<'_> {
    fn kind(&self) -> LabelKind {
        self.kind
    }

    async fn ensure_folder(&mut self, name: &str) -> Result<i64, MailboxError> {
        let known =
            lazymail_organize::find_folder(&self.store.lock().unwrap().folders().unwrap(), name)
                .map(|f| f.id);
        if let Some(id) = known {
            return Ok(id);
        }
        self.call(format!("create {name}"))?;
        Ok(self
            .store
            .lock()
            .unwrap()
            .upsert_folder(name, None)
            .unwrap()
            .id)
    }

    async fn move_to_folder(
        &mut self,
        message_id: i64,
        folder_id: i64,
    ) -> Result<Option<u32>, MailboxError> {
        self.call(format!("move {message_id} {folder_id}"))?;
        if self.refuse.contains(&message_id) {
            return Err(MailboxError::Item("refused".into()));
        }
        let uid = NEXT_UID.fetch_add(1, Ordering::Relaxed);
        self.store
            .lock()
            .unwrap()
            .move_message(message_id, folder_id, Some(uid))
            .unwrap();
        Ok(Some(uid))
    }

    async fn relabel(
        &mut self,
        message_id: i64,
        add: &[String],
        remove: &[String],
    ) -> Result<(), MailboxError> {
        if self.kind == LabelKind::Keyword && self.no_keywords {
            return Err(MailboxError::Unsupported);
        }
        self.call(format!(
            "relabel {message_id} +{} -{}",
            add.join(","),
            remove.join(",")
        ))?;
        if self.refuse.contains(&message_id) {
            return Err(MailboxError::Item("refused".into()));
        }
        let s = self.store.lock().unwrap();
        for l in remove {
            s.remove_label(message_id, l).unwrap();
        }
        for l in add {
            s.add_label(message_id, l).unwrap();
        }
        Ok(())
    }
}

pub fn stop() -> std::sync::atomic::AtomicBool {
    std::sync::atomic::AtomicBool::new(false)
}

pub fn nothing(_: lazymail_organize::Progress) {}

impl Env {
    /// A message the person sent to `to`.
    pub fn sent_to(&self, to: &str) {
        self.store
            .lock()
            .unwrap()
            .insert_message(&NewMessage {
                folder_id: self.sent,
                uid: Some(COUNTER.fetch_add(1, Ordering::Relaxed)),
                subject: "hello".into(),
                from_addr: "me@example.test".into(),
                to: to.into(),
                date: 1,
                flags: Flags {
                    seen: true,
                    ..Flags::default()
                },
                body_text: Some("hi".into()),
                ..Default::default()
            })
            .unwrap();
    }
}
