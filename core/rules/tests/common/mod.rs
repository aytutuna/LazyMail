#![allow(dead_code)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use lazymail_rules::{DraftRef, Lease, MailOps, Result};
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
                message_id: Some(format!("m{date}@example.test")),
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
    /// Calls with this word in them fail.
    pub fail: Option<&'static str>,
}

impl FakeOps {
    pub fn new(mb: &Mailbox) -> FakeOps {
        FakeOps {
            store: mb.store.clone(),
            calls: Vec::new(),
            drafts: Vec::new(),
            fail: None,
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
        s.move_message(message_id, folder_id, None)?;
        s.push_undo("imap-move", b"{}", now)?;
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
        self.drafts.push(raw.to_vec());
        Ok(DraftRef::Imap {
            folder: "Drafts".into(),
            message_id: message_id.into(),
        })
    }

    async fn delete_draft(&mut self, draft: &DraftRef) -> Result<()> {
        self.calls.push(format!("delete draft {draft:?}"));
        self.drafts.pop();
        Ok(())
    }
}

pub struct Held(pub bool);

impl Lease for Held {
    async fn held(&mut self) -> Result<bool> {
        Ok(self.0)
    }
}
