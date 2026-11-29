#![allow(dead_code)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use lazymail_imap::MoveUndo;
use lazymail_rules::{
    DraftFate, DraftRef, GmailMoveUndo, Journal, Lease, MailOps, Result, INBOX_LABEL,
    UNDO_GMAIL_MOVE, UNDO_IMAP_MOVE,
};
use lazymail_store::{Flags, NewMessage, Store, StoreKey, TestWrapper};
use tempfile::TempDir;

pub const NOW: i64 = 1_800_000_000;

static UID: AtomicU32 = AtomicU32::new(1);

pub struct Mailbox {
    pub store: Arc<Mutex<Store>>,
    pub inbox: i64,
    pub archive: i64,
    pub receipts: i64,
    pub drafts: i64,
    _dir: TempDir,
}

impl Mailbox {
    pub fn new() -> Mailbox {
        let dir = TempDir::new().unwrap();
        let store = Store::open(
            dir.path(),
            &StoreKey::generate(),
            Arc::new(TestWrapper::new()),
        )
        .unwrap();
        let folder = |name: &str, role: Option<&str>| store.upsert_folder(name, role).unwrap().id;
        let inbox = folder("INBOX", Some("inbox"));
        let archive = folder("Archive", Some("archive"));
        let receipts = folder("Receipts", None);
        let drafts = folder("Drafts", Some("drafts"));
        Mailbox {
            store: Arc::new(Mutex::new(store)),
            inbox,
            archive,
            receipts,
            drafts,
            _dir: dir,
        }
    }

    /// A Gmail account: no Inbox folder, all mail in All Mail, the Inbox a label on the rows.
    pub fn gmail() -> Mailbox {
        let mut mb = Mailbox::new();
        {
            let s = mb.store.lock().unwrap();
            s.remove_folder(mb.inbox).unwrap();
            s.remove_folder(mb.archive).unwrap();
        }
        let all = mb
            .store
            .lock()
            .unwrap()
            .upsert_folder("[Gmail]/All Mail", Some("all"))
            .unwrap()
            .id;
        mb.inbox = all;
        mb.archive = all;
        mb
    }

    pub fn label(&self, id: i64, labels: &[&str]) {
        let labels: Vec<String> = labels.iter().map(|l| l.to_string()).collect();
        self.store.lock().unwrap().set_labels(id, &labels).unwrap();
    }

    pub fn add(&self, folder: i64, from: &str, subject: &str, body: &str, date: i64) -> i64 {
        self.add_with(folder, from, subject, body, date, "")
    }

    /// A message with extra header lines such as "List-Unsubscribe: <...>\r\n".
    pub fn add_with(
        &self,
        folder: i64,
        from: &str,
        subject: &str,
        body: &str,
        date: i64,
        headers: &str,
    ) -> i64 {
        let (name, addr) = match from.split_once('<') {
            Some((n, a)) => (n.trim().to_string(), a.trim_end_matches('>').to_string()),
            None => (String::new(), from.to_string()),
        };
        self.store
            .lock()
            .unwrap()
            .insert_message(&NewMessage {
                folder_id: folder,
                uid: Some(UID.fetch_add(1, Ordering::Relaxed)),
                message_id: Some(format!("{date}.{subject}.{addr}@example.test")),
                subject: subject.into(),
                from_name: name,
                from_addr: addr,
                to: "me@example.test".into(),
                date,
                headers: Some(format!(
                    "From: {from}\r\nSubject: {subject}\r\n{headers}\r\n"
                )),
                body_text: Some(body.into()),
                ..Default::default()
            })
            .unwrap()
    }

    pub fn message(&self, id: i64) -> lazymail_store::Message {
        self.store.lock().unwrap().message(id).unwrap().unwrap()
    }
}

/// Does to the store what a mail server connection does, and writes down what it was asked.
pub struct FakeOps {
    pub store: Arc<Mutex<Store>>,
    pub calls: Vec<String>,
    pub drafts: Vec<Vec<u8>>,
    /// The Message-IDs of what is in `drafts`.
    pub draft_ids: Vec<String>,
    /// Calls with this word in them fail.
    pub fail: Option<&'static str>,
    /// What undoing a draft finds.
    pub draft_fate: DraftFate,
}

impl FakeOps {
    pub fn new(mb: &Mailbox) -> FakeOps {
        FakeOps {
            store: mb.store.clone(),
            calls: Vec::new(),
            drafts: Vec::new(),
            draft_ids: Vec::new(),
            fail: None,
            draft_fate: DraftFate::Trashed,
        }
    }

    fn check(&self, call: &str) -> Result<()> {
        match self.fail {
            Some(word) if call.contains(word) => {
                Err(lazymail_rules::Error::Invalid("refused".into()))
            }
            _ => Ok(()),
        }
    }
}

impl MailOps for FakeOps {
    async fn set_flags(&mut self, message_id: i64, flags: Flags) -> Result<()> {
        let call = format!(
            "flags {message_id} seen={} flagged={}",
            flags.seen, flags.flagged
        );
        self.check(&call)?;
        self.calls.push(call);
        self.store.lock().unwrap().set_flags(message_id, flags)?;
        Ok(())
    }

    async fn move_to(&mut self, message_id: i64, folder_id: i64, now: i64) -> Result<()> {
        let call = format!("move {message_id} {folder_id}");
        self.check(&call)?;
        self.calls.push(call);
        let s = self.store.lock().unwrap();
        let before = s.message(message_id)?.expect("the message is stored");
        s.move_message(message_id, folder_id, None)?;
        let undo = MoveUndo {
            message_id,
            rfc_message_id: before.message_id,
            from_folder: before.folder_id,
            from_uidvalidity: None,
            from_uid: before.uid.unwrap_or(0),
            to_folder: folder_id,
            to_uidvalidity: None,
            to_uid: None,
        };
        s.push_undo(UNDO_IMAP_MOVE, &serde_json::to_vec(&undo).unwrap(), now)?;
        Ok(())
    }

    async fn move_back(&mut self, message_id: i64, folder_id: i64) -> Result<()> {
        let call = format!("move back {message_id} {folder_id}");
        self.check(&call)?;
        self.calls.push(call);
        self.store
            .lock()
            .unwrap()
            .move_message(message_id, folder_id, None)?;
        Ok(())
    }

    async fn set_label(&mut self, message_id: i64, label: &str, on: bool) -> Result<()> {
        let call = format!("label {message_id} {label} {on}");
        self.check(&call)?;
        self.calls.push(call);
        let s = self.store.lock().unwrap();
        let mut labels = s.labels(message_id)?;
        labels.retain(|l| l != label);
        if on {
            labels.push(label.to_string());
        }
        s.set_labels(message_id, &labels)?;
        Ok(())
    }

    async fn save_draft(&mut self, raw: &[u8], message_id: &str) -> Result<DraftRef> {
        self.check("draft")?;
        self.calls.push(format!("draft {message_id}"));
        if !self.draft_ids.iter().any(|id| id == message_id) {
            self.drafts.push(raw.to_vec());
            self.draft_ids.push(message_id.to_string());
        }
        Ok(DraftRef::Imap {
            folder: "Drafts".into(),
            message_id: message_id.into(),
            size: raw.len(),
        })
    }

    async fn leave_inbox(&mut self, message_id: i64, to: Option<&str>, now: i64) -> Result<()> {
        let call = format!("leave inbox {message_id} {to:?}");
        self.check(&call)?;
        self.calls.push(call);
        let s = self.store.lock().unwrap();
        let mut labels = s.labels(message_id)?;
        labels.retain(|l| l != INBOX_LABEL);
        labels.extend(to.map(str::to_string));
        s.set_labels(message_id, &labels)?;
        let undo = GmailMoveUndo {
            message_id,
            label: to.map(str::to_string),
        };
        s.push_undo(UNDO_GMAIL_MOVE, &serde_json::to_vec(&undo).unwrap(), now)?;
        Ok(())
    }

    async fn return_to_inbox(&mut self, message_id: i64, from: Option<&str>) -> Result<()> {
        self.calls
            .push(format!("return to inbox {message_id} {from:?}"));
        let s = self.store.lock().unwrap();
        let mut labels = s.labels(message_id)?;
        labels.retain(|l| Some(l.as_str()) != from);
        labels.push(INBOX_LABEL.to_string());
        s.set_labels(message_id, &labels)?;
        Ok(())
    }

    async fn trash_draft(&mut self, draft: &DraftRef) -> Result<DraftFate> {
        self.calls.push(format!("trash draft {draft:?}"));
        if self.draft_fate == DraftFate::Trashed {
            self.drafts.pop();
        }
        Ok(self.draft_fate)
    }
}

pub struct Held(pub bool);

impl Lease for Held {
    async fn held(&mut self) -> Result<bool> {
        Ok(self.0)
    }
}

impl Journal for Held {
    async fn read(&mut self, _: &str) -> Result<Option<String>> {
        Ok(None)
    }

    async fn write(&mut self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
}

/// An engine that answers from a list and keeps what it was asked.
pub struct Scripted {
    pub class: lazymail_ai::EngineClass,
    answers: Mutex<std::collections::VecDeque<lazymail_ai::Result<String>>>,
    pub seen: Mutex<Vec<lazymail_ai::Request>>,
}

impl Scripted {
    pub fn new(class: lazymail_ai::EngineClass, answers: Vec<lazymail_ai::Result<String>>) -> Self {
        Scripted {
            class,
            answers: Mutex::new(answers.into()),
            seen: Mutex::default(),
        }
    }

    pub fn asked(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    pub fn prompt(&self) -> String {
        let seen = self.seen.lock().unwrap();
        let r = seen.last().expect("the engine was asked");
        let mut text = r.system.clone();
        for m in &r.messages {
            text.push('\n');
            text.push_str(&m.text);
        }
        text
    }
}

#[async_trait::async_trait]
impl lazymail_ai::Engine for Scripted {
    fn info(&self) -> lazymail_ai::EngineInfo {
        lazymail_ai::EngineInfo {
            class: self.class,
            name: "scripted".into(),
            model: "claude-haiku-5-5".into(),
        }
    }

    async fn complete(
        &self,
        request: &lazymail_ai::Request,
        _: Option<lazymail_ai::TextSink<'_>>,
    ) -> lazymail_ai::Result<lazymail_ai::Answer> {
        self.seen.lock().unwrap().push(request.clone());
        let text = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("an answer is scripted")?;
        Ok(lazymail_ai::Answer {
            text,
            usage: lazymail_ai::Usage::default(),
            allowance: None,
        })
    }
}
