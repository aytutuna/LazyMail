//! Demo data and stand-ins for UI tests and screenshots, which have no mail server to run
//! against. Built only with the `dev-fixture` feature, which no shipped build turns on; the
//! CI checks that the release library has none of it.

use std::sync::Mutex;

use async_trait::async_trait;
use lazymail_ai::Fixture;
use lazymail_organize::{find_folder, LabelKind, Mailbox, MailboxError};
use lazymail_rules::{DraftFate, DraftRef, MailOps};
use lazymail_store::{Flags, NewAttachment, NewMessage, Store};
use lazymail_sync::MemoryFolder;

use crate::ai::{AiEngineClass, AiEngineInfo, AiEngineStatus};
use crate::error::{invalid, CoreError, Result};
use crate::facade::Core;
use crate::shared::{AccountRt, Shared};
use crate::types::{CoreEvent, OutboxReport, SettingsState, SyncSummary};

/// Engine ids a test picks with `ai_set_task_engine`. They answer in this process.
pub(crate) const LOCAL_ENGINE: &str = "fixture-local";
pub(crate) const CLOUD_ENGINE: &str = "fixture-cloud";

pub(crate) fn engines() -> Vec<AiEngineInfo> {
    use lazymail_ai::Engine;
    [
        (LOCAL_ENGINE, Fixture::local().info(), AiEngineClass::Local),
        (CLOUD_ENGINE, Fixture::cloud().info(), AiEngineClass::Cloud),
    ]
    .into_iter()
    .map(|(id, info, class)| AiEngineInfo {
        id: id.into(),
        label: info.name,
        class,
        model: info.model,
        provider: None,
        address: None,
        has_key: class == AiEngineClass::Cloud,
        status: AiEngineStatus::Ready,
    })
    .collect()
}

/// The settings folder of the demo account, kept in memory since it has no mailbox.
#[derive(Default)]
pub(crate) struct FixtureState {
    folder: Mutex<Option<MemoryFolder>>,
    state: Mutex<Option<SettingsState>>,
}

impl FixtureState {
    pub(crate) fn state(&self) -> Option<SettingsState> {
        self.state.lock().unwrap().clone()
    }

    pub(crate) fn folder(&self, address: &str) -> MemoryFolder {
        self.folder
            .lock()
            .unwrap()
            .get_or_insert_with(|| MemoryFolder::with_scope(address))
            .clone()
    }
}

/// What rules do to the mail of an account with no server: the changes go to the local store
/// only. Moves leave no Undo rows, and a rule that writes a draft or files by Gmail label is
/// refused.
pub(crate) struct LocalOps<'a> {
    pub store: &'a Mutex<Store>,
}

fn refused(what: &str) -> lazymail_rules::Error {
    lazymail_rules::Error::Invalid(format!("the demo account cannot {what}"))
}

impl MailOps for LocalOps<'_> {
    async fn set_flags(&mut self, message_id: i64, flags: Flags) -> lazymail_rules::Result<()> {
        Ok(self.store.lock().unwrap().set_flags(message_id, flags)?)
    }

    async fn move_to(
        &mut self,
        message_id: i64,
        folder_id: i64,
        _now: i64,
    ) -> lazymail_rules::Result<()> {
        Ok(self
            .store
            .lock()
            .unwrap()
            .move_message(message_id, folder_id, None)?)
    }

    async fn move_back(&mut self, message_id: i64, folder_id: i64) -> lazymail_rules::Result<()> {
        Ok(self
            .store
            .lock()
            .unwrap()
            .move_message(message_id, folder_id, None)?)
    }

    async fn set_label(
        &mut self,
        message_id: i64,
        label: &str,
        on: bool,
    ) -> lazymail_rules::Result<()> {
        let store = self.store.lock().unwrap();
        let mut labels = store.labels(message_id)?;
        labels.retain(|l| l != label);
        if on {
            labels.push(label.to_string());
        }
        Ok(store.set_labels(message_id, &labels)?)
    }

    async fn save_draft(&mut self, _: &[u8], _: &str) -> lazymail_rules::Result<DraftRef> {
        Err(refused("save drafts"))
    }

    async fn trash_draft(&mut self, _: &DraftRef) -> lazymail_rules::Result<DraftFate> {
        Ok(DraftFate::Gone)
    }

    async fn leave_inbox(&mut self, _: i64, _: Option<&str>, _: i64) -> lazymail_rules::Result<()> {
        Err(refused("file mail by label"))
    }

    async fn return_to_inbox(&mut self, _: i64, _: Option<&str>) -> lazymail_rules::Result<()> {
        Err(refused("file mail by label"))
    }
}

/// What the organizer asks of a server, for the demo account: moves happen in the store, and
/// labels are refused so the organizer keeps them itself, as it does for a server without any.
pub(crate) struct LocalMailbox<'a> {
    pub store: &'a Mutex<Store>,
}

fn store_failed(e: lazymail_store::Error) -> MailboxError {
    MailboxError::Fatal(e.to_string())
}

#[async_trait(?Send)]
impl Mailbox for LocalMailbox<'_> {
    fn kind(&self) -> LabelKind {
        LabelKind::Keyword
    }

    async fn ensure_folder(&mut self, name: &str) -> Result<i64, MailboxError> {
        let store = self.store.lock().unwrap();
        let known = find_folder(&store.folders().map_err(store_failed)?, name).map(|f| f.id);
        match known {
            Some(id) => Ok(id),
            None => Ok(store.upsert_folder(name, None).map_err(store_failed)?.id),
        }
    }

    async fn move_to_folder(
        &mut self,
        message_id: i64,
        folder_id: i64,
    ) -> Result<Option<u32>, MailboxError> {
        self.store
            .lock()
            .unwrap()
            .move_message(message_id, folder_id, None)
            .map_err(store_failed)?;
        Ok(None)
    }

    async fn relabel(&mut self, _: i64, _: &[String], _: &[String]) -> Result<(), MailboxError> {
        Err(MailboxError::Unsupported)
    }
}

const SENDERS: [(&str, &str); 10] = [
    ("Corner Shop", "orders@shop.example.test"),
    ("The Weekly Digest", "hello@news.example.test"),
    ("First Bank", "alerts@bank.example.test"),
    ("City Utilities", "billing@utility.example.test"),
    ("Big Sale", "deals@promo.example.test"),
    ("Campus Office", "registrar@school.example.test"),
    ("Sam", "sam@friends.example.test"),
    ("Priya", "priya@family.example.test"),
    ("Project Team", "team@work.example.test"),
    ("Pat Lee", "pat@elsewhere.example.test"),
];

/// A 1x1 transparent PNG, for the inline pictures.
const PIXEL: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xff, 0xff, 0x3f,
    0x00, 0x05, 0xfe, 0x02, 0xfe, 0xa7, 0x35, 0x81, 0x84, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

const PDF: &[u8] = b"%PDF-1.4\n% demo statement\n";

/// Where the demo mails' remote pictures point; a UI test sets it to a listener of its own.
fn picture_host() -> String {
    std::env::var("LAZYMAIL_DEMO_IMAGES").unwrap_or_else(|_| "https://images.example.test".into())
}

fn html_body(i: usize, subject: &str) -> String {
    let pictures = picture_host();
    format!(
        "<html><head><style>.hero{{background:url(https://tracker.example.test/bg-{i}.png)}}\
         p{{color:#333}}</style></head><body><div class=\"hero\"><h1>{subject}</h1>\
         <p>Thanks for being with us. Here is what happened this week.</p>\
         <img src=\"cid:logo{i}\" alt=\"Logo\">\
         <img src=\"{pictures}/banner-{i}.png\" width=\"600\" alt=\"Banner\">\
         <img src=\"http://images.example.test/open-{i}.gif\" width=\"1\" height=\"1\" alt=\"\">\
         <p><a href=\"https://shop.example.test/view/{i}\">View in your browser</a></p>\
         </div></body></html>"
    )
}

impl Shared {
    /// Fills a local account with `count` generated messages, in the Inbox, Sent and Archive
    /// folders, some in threads (one with a reply in the Trash), some with attachments, some as
    /// HTML with a picture inside the message and one fetched from the web. Then the account
    /// becomes the sync account with its settings folder in memory, so settings, rules, the
    /// lease and `automation_pass` work without a server.
    pub(crate) async fn seed_demo_mailbox(&self, account_id: &str, count: u32) -> Result<u32> {
        let acc = self.account(account_id)?;
        if acc.mode() != lazymail_accounts::MailAccess::None {
            return Err(invalid("the demo mailbox goes into a local account"));
        }
        self.fill_demo_store(&acc, count as usize)?;
        if self.sync_account_id().is_none() {
            self.set_sync_account(Some(acc.id.clone()))?;
            self.setup_settings().await;
        }
        // What a sync of the Inbox reports, so a shell reacts to the new mail as it would to real mail.
        self.events.emit(CoreEvent::FolderSynced {
            account_id: acc.id.clone(),
            folder: "INBOX".into(),
            summary: SyncSummary {
                added: count,
                removed: 0,
                changed: 0,
            },
        });
        self.events.emit(CoreEvent::NewMail {
            account_id: acc.id.clone(),
            count,
        });
        Ok(count)
    }

    /// Adds `count` deleted messages to the demo account's Trash, as mail arriving there while
    /// a person reads the Empty Trash question would. Returns the Trash's new total.
    pub(crate) fn grow_demo_trash(&self, account_id: &str, count: u32) -> Result<u32> {
        let acc = self.account(account_id)?;
        if acc.mode() != lazymail_accounts::MailAccess::None {
            return Err(invalid("the demo mailbox is in a local account"));
        }
        let own = acc.account.lock().unwrap().address.clone();
        let now = self.now();
        let store = acc.store.lock().unwrap();
        let trash = store.upsert_folder("Trash", Some("trash"))?.id;
        let base = store.last_arrival()? as usize + 1000;
        for i in base..base + count as usize {
            store.insert_message(&NewMessage {
                folder_id: trash,
                uid: Some(i as u32),
                message_id: Some(format!("<trash-{i}@demo.invalid>")),
                subject: format!("Thrown away {i}"),
                from_name: "Sam".into(),
                from_addr: "sam@friends.example.test".into(),
                to: own.clone(),
                date: now,
                size: 2000,
                flags: Flags {
                    seen: true,
                    ..Flags::default()
                },
                body_text: Some("Deleted while the question was open.\n".into()),
                ..NewMessage::default()
            })?;
        }
        Ok(store
            .folder_counts()?
            .into_iter()
            .find(|(id, _)| *id == trash)
            .map_or(0, |(_, c)| c.total))
    }

    fn fill_demo_store(&self, acc: &AccountRt, count: usize) -> Result<()> {
        let own = acc.account.lock().unwrap().address.clone();
        let now = self.now();
        let store = acc.store.lock().unwrap();
        let inbox = store.upsert_folder("INBOX", Some("inbox"))?.id;
        let sent = store.upsert_folder("Sent", Some("sent"))?.id;
        let archive = store.upsert_folder("Archive", Some("archive"))?.id;
        store.upsert_folder("Drafts", Some("drafts"))?;
        let trash = store.upsert_folder("Trash", Some("trash"))?.id;
        // Seeding again adds to what is there, with ids that do not repeat.
        let base = store.last_arrival()? as usize;
        store.atomic(|s| {
            for (k, i) in (base..base + count).enumerate() {
                let (name, addr) = SENDERS[i % SENDERS.len()];
                // The newest message of a first seeding carries a stack of marks on a letter, so a
                // picture of the list shows how they are held.
                let marked = base == 0 && k + 1 == count;
                let stack = "\u{301}".repeat(30);
                let reply = i % 3 == 2 && !marked;
                let subject = if marked {
                    format!("a{stack} stacked marks")
                } else if base == 0 && (i - usize::from(reply)) % 12 == 4 && i + 12 >= count {
                    // One of the newest conversations: an unread message with a reply that is
                    // already read, so a read newest message does not stand for the whole of it.
                    "older mail still unread".into()
                } else {
                    format!("{} update {}", name, i / SENDERS.len() + 1)
                };
                let own_mail = i % 20 == 0;
                let html = i % 5 == 1;
                let mut attachments = Vec::new();
                if html {
                    attachments.push(NewAttachment {
                        filename: format!("logo{i}.png"),
                        mime: "image/png".into(),
                        size: PIXEL.len() as u32,
                        content_id: Some(format!("logo{i}")),
                        inline: true,
                        part: "2.1".into(),
                    });
                }
                if i % 7 == 3 {
                    attachments.push(NewAttachment {
                        filename: format!("statement-{i}.pdf"),
                        mime: "application/pdf".into(),
                        size: PDF.len() as u32,
                        content_id: None,
                        inline: false,
                        part: "3".into(),
                    });
                    // Sent as a file from a client that gives every attachment a content id.
                    attachments.push(NewAttachment {
                        filename: format!("photo{i}.png"),
                        mime: "image/png".into(),
                        size: PIXEL.len() as u32,
                        content_id: Some(format!("photo{i}")),
                        inline: false,
                        part: "4".into(),
                    });
                }
                let id = s.insert_message(&NewMessage {
                    folder_id: if own_mail {
                        sent
                    } else if i % 10 == 4 {
                        archive
                    } else if i % 30 == 11 {
                        // A reply deleted from a conversation that is otherwise in the Inbox.
                        trash
                    } else {
                        inbox
                    },
                    uid: Some(i as u32 + 1),
                    message_id: Some(format!("<demo-{i}@demo.invalid>")),
                    in_reply_to: reply.then(|| format!("<demo-{}@demo.invalid>", i - 1)),
                    subject: if reply {
                        format!("Re: {subject}")
                    } else {
                        subject.clone()
                    },
                    from_name: if own_mail {
                        "Me".into()
                    } else if marked {
                        format!("Z{stack}")
                    } else {
                        name.into()
                    },
                    from_addr: if own_mail { own.clone() } else { addr.into() },
                    to: if own_mail { addr.into() } else { own.clone() },
                    date: now - (count - k) as i64 * 1020,
                    size: 4000 + (i as u32 % 50) * 100,
                    flags: Flags {
                        // Every twelfth conversation has an unread message before its unread reply.
                        seen: own_mail || (i % 4 != 0 && i % 12 != 7),
                        flagged: i % 17 == 5,
                        ..Flags::default()
                    },
                    body_text: Some(format!(
                        "Hello,\n\nThis is message {i} of the demo mailbox, from {name}.\n"
                    )),
                    body_html: html.then(|| html_body(i, &subject)),
                    attachments,
                    ..NewMessage::default()
                })?;
                if let Some(m) = s.message(id)? {
                    for a in m.attachments {
                        let data = if a.mime == "image/png" { PIXEL } else { PDF };
                        s.put_attachment_data(a.id, data)?;
                    }
                }
            }
            Ok(())
        })?;
        Ok(())
    }

    /// The Outbox of an account with no server: what is due fails at once, saying why.
    pub(crate) fn run_demo_outbox(&self, acc: &AccountRt) -> Result<OutboxReport> {
        let store = acc.store.lock().unwrap();
        let now = self.now();
        let mut report = OutboxReport::default();
        for item in store.outbox_due(now)? {
            if store.outbox_begin_send(item.id, now).is_err() {
                continue;
            }
            store.outbox_fail(
                item.id,
                "this account has no mail server to send through",
                None,
                false,
            )?;
            report.failed += 1;
        }
        Ok(report)
    }
}

#[uniffi::export]
impl Core {
    /// Points the hosted engine and the providers at a server of the test's own.
    pub fn set_ai_address_override(&self, address: Option<String>) {
        self.shared.ai.set_address_override(address);
    }

    /// Fills a local account with `count` generated messages and gives it an in-memory settings
    /// folder (see `Shared::seed_demo_mailbox`). Returns how many messages it made.
    pub fn seed_demo_mailbox(&self, account_id: String, count: u32) -> Result<u32, CoreError> {
        self.run(self.shared.seed_demo_mailbox(&account_id, count))
    }

    /// Adds deleted messages to the demo account's Trash and returns its new total.
    pub fn grow_demo_trash(&self, account_id: String, count: u32) -> Result<u32, CoreError> {
        self.run(async { self.shared.grow_demo_trash(&account_id, count) })
    }

    /// Reports `event` to the listener as the core would, so a UI test can show a banner or a
    /// download without a server.
    pub fn emit_demo_event(&self, event: CoreEvent) {
        self.shared.events.emit(event);
    }

    /// Makes `settings_state` report `state` whatever the demo account's sync is really doing,
    /// so a UI test can reach the key states that need a second device. `None` goes back to the
    /// real state. Nothing is written to the settings folder.
    pub fn set_demo_settings_state(&self, state: Option<SettingsState>) {
        *self.shared.fixture.state.lock().unwrap() = state;
    }

    /// Makes `account_id`, a local account with the same address as the other core's demo
    /// account, the sync account of this core on the other's settings folder and with no key,
    /// so this core is a second device that has to join or recover.
    pub fn join_demo_settings_of(
        &self,
        account_id: String,
        other: std::sync::Arc<Core>,
    ) -> Result<(), CoreError> {
        let folder = other
            .shared
            .fixture
            .folder
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| invalid("the other core has no demo settings folder"))?;
        *self.shared.fixture.folder.lock().unwrap() = Some(folder);
        self.shared.set_sync_account(Some(account_id))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::callbacks::{TokenFailure, TokenProvider, TokenResource};
    use crate::{AccountSetup, DevKey, ProviderKind};

    struct NoTokens;

    impl TokenProvider for NoTokens {
        fn access_token(
            &self,
            _: String,
            _: String,
            _: TokenResource,
        ) -> Result<String, TokenFailure> {
            Err(TokenFailure::InteractionRequired)
        }
    }

    fn core(dir: &std::path::Path, name: &str) -> (Core, String) {
        let core = Core::with_clock(
            &dir.join("data"),
            name,
            Box::new(DevKey::open(dir.join("dev.key")).unwrap()),
            Box::new(NoTokens),
            Arc::new(|| 1_800_000_000_000),
        )
        .unwrap();
        let id = core
            .add_account(AccountSetup {
                address: "me@demo.test".into(),
                name: "Me".into(),
                provider: Some(ProviderKind::Local),
                password: None,
                server: None,
                pinned_certificate: None,
                use_graph: false,
            })
            .unwrap()
            .account
            .id;
        (core, id)
    }

    #[test]
    fn the_demo_trash_grows_and_events_reach_the_listener() {
        let dir = tempfile::tempdir().unwrap();
        let (core, id) = core(dir.path(), "laptop");
        core.seed_demo_mailbox(id.clone(), 40).unwrap();
        let held = |core: &Core| {
            let folders = core.folders(id.clone()).unwrap();
            folders
                .iter()
                .find(|f| f.role.as_deref() == Some("trash"))
                .unwrap()
                .total
        };
        let before = held(&core);
        assert_eq!(core.grow_demo_trash(id.clone(), 3).unwrap(), before + 3);
        assert_eq!(held(&core), before + 3);

        struct Seen(std::sync::mpsc::Sender<CoreEvent>);
        impl crate::callbacks::EventListener for Seen {
            fn on_event(&self, event: CoreEvent) {
                let _ = self.0.send(event);
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        core.set_listener(Some(Box::new(Seen(tx))));
        core.emit_demo_event(CoreEvent::NeedsSignIn {
            account_id: id,
            reason: "the password was refused".into(),
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(matches!(got, CoreEvent::NeedsSignIn { .. }));
    }

    #[test]
    fn a_request_this_device_never_offered_costs_no_read() {
        let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (first, id) = core(dir_a.path(), "laptop");
        first.seed_demo_mailbox(id, 1).unwrap();
        let (second, id) = core(dir_b.path(), "phone");
        let first = Arc::new(first);
        second.join_demo_settings_of(id, first.clone()).unwrap();
        second.request_join().unwrap();
        let request = first.join_requests().unwrap().pop().unwrap();

        let folder = first.shared.fixture.folder.lock().unwrap().clone().unwrap();
        let before = folder.lists();
        assert!(first.join_code(request.nonce.clone()).is_err());
        assert_eq!(folder.lists(), before);

        // Once offered, the code is read for, and is not there until the new device has answered.
        first.offer_join(request.nonce.clone()).unwrap();
        assert_eq!(first.join_code(request.nonce).unwrap(), None);
        assert!(folder.lists() > before);
    }

    #[test]
    fn a_settings_pass_reads_the_folder_once() {
        let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (first, id) = core(dir_a.path(), "laptop");
        first.seed_demo_mailbox(id, 1).unwrap();
        let (second, id) = core(dir_b.path(), "phone");
        let first = Arc::new(first);
        second.join_demo_settings_of(id, first.clone()).unwrap();
        second.request_join().unwrap();
        let request = first.join_requests().unwrap().pop().unwrap();
        first.offer_join(request.nonce).unwrap();

        let folder = first.shared.fixture.folder.lock().unwrap().clone().unwrap();
        let mut pass = crate::run::SettingsPass::default();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // The first pass also takes the lease, which reads the folder for itself.
        runtime.block_on(pass.run(&first.shared));
        let before = folder.lists();
        runtime.block_on(pass.run(&first.shared));
        assert_eq!(folder.lists(), before + 1);
    }
}
