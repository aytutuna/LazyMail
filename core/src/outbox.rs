use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use lazymail_accounts::{AuthFailure, Event, MailAccess};
use lazymail_imap::Imap;
use lazymail_smtp::{build, Address, Attachment, Auth, Draft, Outbox, SendError, SentBox, Smtp};
use lazymail_store::{Flags, OutboxState, Store};

use crate::callbacks::Tokens;
use crate::error::{invalid, not_found, CoreError, Result};
use crate::facade::Core;
use crate::shared::{AccountRt, Shared};
use crate::types::{MailAddress, OutboxEntry, OutboxReport, OutgoingMessage};

const FIRST_RETRY: i64 = 60;
const LONGEST_RETRY: i64 = 6 * 3600;
const GIVE_UP_AFTER: i64 = 3 * 24 * 3600;

fn address(a: &MailAddress) -> Address {
    match &a.name {
        Some(n) => Address::named(n, &a.email),
        None => Address::new(&a.email),
    }
}

/// The account's Sent folder, found in the store by its role.
struct ImapSentBox {
    imap: Arc<Imap<Tokens>>,
    store: Arc<Mutex<Store>>,
}

impl ImapSentBox {
    fn folder(&self) -> std::result::Result<String, String> {
        let sent = self
            .store
            .lock()
            .unwrap()
            .role_folder("sent")
            .map_err(|e| e.to_string())?;
        sent.map(|f| f.name)
            .ok_or_else(|| "the Sent folder is not known yet".to_string())
    }
}

impl SentBox for ImapSentBox {
    async fn contains(&self, message_id: &str) -> std::result::Result<bool, String> {
        let folder = self.folder()?;
        let mut conn = self.imap.connect().await.map_err(|e| e.to_string())?;
        let found = conn.find_by_message_id(&folder, message_id).await;
        conn.logout().await;
        found.map(|u| !u.is_empty()).map_err(|e| e.to_string())
    }

    async fn append(&self, raw: &[u8]) -> std::result::Result<(), String> {
        let folder = self.folder()?;
        let mut conn = self.imap.connect().await.map_err(|e| e.to_string())?;
        let seen = Flags {
            seen: true,
            ..Flags::default()
        };
        let done = conn.append_message(&folder, raw, seen).await;
        conn.logout().await;
        done.map(drop).map_err(|e| e.to_string())
    }
}

fn backoff(attempts: u32) -> i64 {
    (FIRST_RETRY << attempts.min(10)).min(LONGEST_RETRY)
}

impl Shared {
    /// The message as the SMTP builder takes it, from the account's first identity unless the
    /// message names a sender.
    pub(crate) fn outgoing(&self, acc: &AccountRt, m: OutgoingMessage) -> Draft {
        let own = {
            let a = acc.account.lock().unwrap();
            let id = &a.identities[0];
            Address::named(&id.name, &id.address)
        };
        Draft {
            from: Some(m.from.as_ref().map_or(own, address)),
            to: m.to.iter().map(address).collect(),
            cc: m.cc.iter().map(address).collect(),
            bcc: m.bcc.iter().map(address).collect(),
            subject: m.subject,
            text: m.text,
            text_flowed: m.text_flowed,
            html: m.html,
            attachments: m
                .attachments
                .into_iter()
                .map(|f| Attachment {
                    filename: f.filename,
                    content_type: f.content_type,
                    data: f.data,
                })
                .collect(),
            in_reply_to: m.in_reply_to,
            references: m.references,
            date: self.now(),
            ..Draft::default()
        }
    }

    /// Puts a message in the account's Outbox. It goes out on the next run of the Outbox.
    pub(crate) fn queue(&self, account_id: &str, m: OutgoingMessage) -> Result<OutboxEntry> {
        let acc = self.account(account_id)?;
        let draft = self.outgoing(&acc, m);
        let built = build(&draft)?;
        let store = acc.store.lock().unwrap();
        let id = store.outbox_enqueue(&built.message_id, &built.raw, self.now())?;
        let item = store
            .outbox_item(id)?
            .ok_or_else(|| not_found("outbox row"))?;
        drop(store);
        acc.wake.notify_one();
        Ok(item.into())
    }

    pub(crate) fn outbox(&self, account_id: &str) -> Result<Vec<OutboxEntry>> {
        let acc = self.account(account_id)?;
        let items = acc.store.lock().unwrap().outbox_list()?;
        Ok(items.into_iter().map(Into::into).collect())
    }

    /// Queues a failed or waiting item again, to go out now.
    pub(crate) fn outbox_retry(&self, account_id: &str, id: i64) -> Result<()> {
        let acc = self.account(account_id)?;
        acc.store.lock().unwrap().outbox_requeue(id, self.now())?;
        acc.wake.notify_one();
        Ok(())
    }

    pub(crate) fn outbox_remove(&self, account_id: &str, id: i64) -> Result<()> {
        let acc = self.account(account_id)?;
        let store = acc.store.lock().unwrap();
        match store.outbox_item(id)? {
            Some(i) if i.state == OutboxState::Sending => {
                Err(invalid("this message is being sent"))
            }
            Some(_) => Ok(store.outbox_remove(id)?),
            None => Err(not_found("outbox row")),
        }
    }

    /// Deals with mail a crash left in Sending. Call it once when the core starts.
    pub(crate) fn recover_outbox(&self, acc: &AccountRt) -> Result<()> {
        let store = self.open_store(acc)?;
        let account = acc.account.lock().unwrap().clone();
        match account.mail {
            MailAccess::Imap => {
                let sent_box = NoSentBox;
                let outbox = Outbox {
                    store: &store,
                    tokens: &self.tokens,
                    sent_box: &sent_box,
                    auth: Auth::OAuth,
                    pinned_cert: None,
                };
                outbox.recover(&account, self.now())?;
            }
            // Exchange files the copy itself, but nothing shows whether it took a request
            // that was cut off, so the person decides.
            MailAccess::Graph => {
                for item in store.outbox_list()? {
                    if item.state == OutboxState::Sending {
                        let note = "may already have been sent: the app stopped while sending it";
                        store.outbox_fail(item.id, note, None, true)?;
                    }
                }
            }
            MailAccess::None => {}
        }
        Ok(())
    }

    /// The largest message the account's mail server takes, for the warning before a message
    /// with big attachments is sent. None when the server names no limit, and for accounts that
    /// send through Graph or have no server.
    pub(crate) async fn smtp_size_limit(&self, account_id: &str) -> Result<Option<u64>> {
        let acc = self.account(account_id)?;
        if acc.mode() != MailAccess::Imap {
            return Ok(None);
        }
        let account = acc.account.lock().unwrap().clone();
        let auth = if account.provider.uses_microsoft_sign_in() {
            Auth::OAuth
        } else if let Some(p) = acc.password() {
            Auth::Password(p)
        } else {
            return Err(CoreError::SignIn {
                detail: AuthFailure::AppPasswordRequired.message().to_string(),
            });
        };
        let fail = |e: SendError| match e {
            SendError::Auth(f) => CoreError::SignIn {
                detail: f.message().to_string(),
            },
            SendError::Permanent(detail) => CoreError::Unsupported { detail },
            SendError::Temporary(detail)
            | SendError::Offline(detail)
            | SendError::Unsure(detail) => CoreError::Network { detail },
        };
        let mut smtp = Smtp::new(&account, &auth, &self.tokens, acc.pinned.as_deref())
            .await
            .map_err(fail)?;
        let limit = smtp.size_limit().await;
        smtp.close().await;
        limit.map_err(fail)
    }

    /// Sends what is due and files the Sent copies.
    pub(crate) async fn run_outbox(&self, acc: &AccountRt) -> Result<OutboxReport> {
        let report = match acc.mode() {
            MailAccess::Imap => self.run_imap_outbox(acc).await?,
            MailAccess::Graph => self.run_graph_outbox(acc).await?,
            #[cfg(feature = "dev-fixture")]
            MailAccess::None => self.run_demo_outbox(acc)?,
            #[cfg(not(feature = "dev-fixture"))]
            MailAccess::None => OutboxReport::default(),
        };
        self.emit_outbox(acc, report);
        Ok(report)
    }

    async fn run_imap_outbox(&self, acc: &AccountRt) -> Result<OutboxReport> {
        let Some(imap) = acc.imap() else {
            return Ok(OutboxReport::default());
        };
        let mut account = acc.account.lock().unwrap().clone();
        let auth = if account.provider.uses_microsoft_sign_in() {
            Auth::OAuth
        } else if let Some(p) = acc.password() {
            Auth::Password(p)
        } else {
            self.report_failure(acc, AuthFailure::AppPasswordRequired);
            return Ok(OutboxReport::default());
        };
        // The run answers to its own copy, which looks signed in once the hourly retry is due.
        // What it finds is applied to the shared state afterwards, so a sign-in that finished
        // meanwhile is not undone.
        let mut signin = {
            let mut s = acc.signin.lock().unwrap();
            if s.work_paused(&acc.id) && !s.try_retry(&acc.id, SystemTime::now()) {
                return Ok(OutboxReport::default());
            }
            let mut copy = s.clone();
            copy.report_success(&acc.id);
            copy
        };
        let store = self.open_store(acc)?;
        let sent_box = ImapSentBox {
            imap,
            store: acc.store.clone(),
        };
        let outbox = Outbox {
            store: &store,
            tokens: &self.tokens,
            sent_box: &sent_box,
            auth,
            pinned_cert: acc.pinned.clone(),
        };
        let report = outbox.run(&mut account, &mut signin, self.now()).await?;
        self.apply_outbox_events(acc, &report.events, report.sent > 0);
        Ok(OutboxReport {
            sent: report.sent as u32,
            retry: report.retry as u32,
            failed: report.failed as u32,
            copies_pending: report.copies_pending as u32,
        })
    }

    /// Puts what an Outbox run found on the account's shared sign-in state, which tells the
    /// person once.
    fn apply_outbox_events(&self, acc: &AccountRt, events: &[Event], sent: bool) {
        for e in events {
            self.report_failure(
                acc,
                match e {
                    Event::NeedsSignIn { reason, .. } => *reason,
                    Event::UsesGraph { .. } => AuthFailure::GraphNeeded,
                },
            );
        }
        if events.is_empty() && sent {
            acc.signin.lock().unwrap().report_success(&acc.id);
            let _ = acc.save();
        }
    }

    /// Exchange files the Sent copy itself. A retry after a reply that may have been lost looks
    /// for the Message-ID in Sent Items first, though Exchange may give the message another id.
    async fn run_graph_outbox(&self, acc: &AccountRt) -> Result<OutboxReport> {
        let store = self.open_store(acc)?;
        let now = self.now();
        let mut report = OutboxReport::default();
        let paused = {
            let mut s = acc.signin.lock().unwrap();
            s.work_paused(&acc.id) && !s.try_retry(&acc.id, SystemTime::now())
        };
        if paused {
            return Ok(report);
        }
        // Mail sent over SMTP before the account moved to Graph has no Sent copy to wait for.
        for item in store.outbox_list()? {
            if item.state == OutboxState::Sent {
                store.outbox_remove(item.id)?;
            }
        }
        for item in store.outbox_due(now)? {
            if store.outbox_begin_send(item.id, now).is_err() {
                continue;
            }
            if item.check_sent {
                match self
                    .graph_call(acc, acc.graph.sent_has(&item.message_id))
                    .await
                {
                    Ok(true) => {
                        store.outbox_mark_sent(item.id, now)?;
                        store.outbox_remove(item.id)?;
                        report.sent += 1;
                        continue;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        let text = format!("could not search Sent Items: {e}");
                        let retry = Some(now + backoff(item.attempts));
                        store.outbox_fail(item.id, &text, retry, true)?;
                        report.retry += 1;
                        continue;
                    }
                }
            }
            match self.graph_call(acc, acc.graph.send_mail(&item.raw)).await {
                Ok(()) => {
                    store.outbox_mark_sent(item.id, now)?;
                    store.outbox_remove(item.id)?;
                    report.sent += 1;
                }
                Err(crate::error::CoreError::SignIn { detail }) => {
                    store.outbox_fail(item.id, &detail, Some(now), false)?;
                    report.retry += 1;
                    break;
                }
                Err(e) => {
                    let first = item.first_try.unwrap_or(now);
                    let text = e.to_string();
                    let permanent = matches!(&e, crate::error::CoreError::Unsupported { .. })
                        || text.contains("message too large")
                        || now - first >= GIVE_UP_AFTER;
                    if permanent {
                        store.outbox_fail(item.id, &text, None, false)?;
                        report.failed += 1;
                    } else {
                        // A lost reply may hide a send that went through.
                        let unsure = matches!(e, crate::error::CoreError::Network { .. });
                        store.outbox_fail(
                            item.id,
                            &text,
                            Some(now + backoff(item.attempts)),
                            unsure,
                        )?;
                        report.retry += 1;
                    }
                }
            }
        }
        Ok(report)
    }
}

/// Stands in where `Outbox::recover` needs a Sent folder it never reads.
struct NoSentBox;

impl SentBox for NoSentBox {
    async fn contains(&self, _: &str) -> std::result::Result<bool, String> {
        Err("no Sent folder".into())
    }

    async fn append(&self, _: &[u8]) -> std::result::Result<(), String> {
        Err("no Sent folder".into())
    }
}

#[uniffi::export]
impl Core {
    /// The largest message the account's mail server takes, in bytes, for a warning before a
    /// message with big attachments goes out. None when the server names no limit; it is also
    /// None for accounts that send through Graph or have no server.
    pub fn smtp_size_limit(&self, account_id: String) -> Result<Option<u64>, CoreError> {
        self.run(self.shared.smtp_size_limit(&account_id))
    }
}

#[cfg(test)]
mod tests {
    use lazymail_accounts::{Account, Provider};

    use super::*;
    use crate::callbacks::{TokenFailure, TokenProvider, TokenResource, Wrap};
    use crate::DevKey;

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

    // The tenant's refusal reaches the Outbox run as an event on a copy of the account, and
    // the account must be the one that changes.
    #[test]
    fn a_tenant_without_smtp_auth_moves_the_account_to_graph_for_good() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let shared = Shared::open(
            dir.path(),
            "laptop",
            Wrap(Box::new(DevKey::open(dir.path().join("dev.key")).unwrap())),
            Tokens::new(Arc::new(NoTokens)),
            lazymail_sync::system_clock(),
            rt.handle().clone(),
        )
        .unwrap();
        let account = Account::new("a1", Provider::Microsoft365, "me@contoso.test", "Me");
        let acc_dir = dir.path().join("accounts").join("a1");
        std::fs::create_dir_all(&acc_dir).unwrap();
        let acc = shared.make_account(&acc_dir, account, None, None).unwrap();
        acc.save().unwrap();
        assert_eq!(acc.mode(), MailAccess::Imap);

        let event = Event::UsesGraph {
            account_id: "a1".into(),
        };
        shared.apply_outbox_events(&acc, &[event], false);

        assert_eq!(acc.mode(), MailAccess::Graph);
        let saved: Account = serde_json::from_slice(
            &acc.store
                .lock()
                .unwrap()
                .secret("account")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(saved.mail, MailAccess::Graph);
    }

    #[test]
    fn a_queued_message_keeps_its_flowed_label_and_is_listed_by_subject() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let shared = Shared::open(
            dir.path(),
            "laptop",
            Wrap(Box::new(DevKey::open(dir.path().join("dev.key")).unwrap())),
            Tokens::new(Arc::new(NoTokens)),
            lazymail_sync::system_clock(),
            rt.handle().clone(),
        )
        .unwrap();
        let account = Account::new("a1", Provider::Microsoft365, "me@contoso.test", "Me");
        let acc_dir = dir.path().join("accounts").join("a1");
        std::fs::create_dir_all(&acc_dir).unwrap();
        let acc = shared.make_account(&acc_dir, account, None, None).unwrap();
        acc.save().unwrap();
        shared.accounts.lock().unwrap().push(acc.clone());
        let to = |email: &str| MailAddress {
            name: None,
            email: email.into(),
        };
        let queued = shared
            .queue(
                "a1",
                OutgoingMessage {
                    from: None,
                    to: vec![to("ann@x.test")],
                    cc: Vec::new(),
                    bcc: vec![to("hidden@x.test")],
                    subject: "Grüße".into(),
                    text: Some(
                        "a line 
b"
                        .into(),
                    ),
                    text_flowed: true,
                    html: Some("<p>a line b</p>".into()),
                    attachments: Vec::new(),
                    in_reply_to: None,
                    references: Vec::new(),
                },
            )
            .unwrap();
        assert_eq!(queued.subject, "Grüße");
        assert_eq!(queued.to, ["ann@x.test", "hidden@x.test"]);
        let raw = acc
            .store
            .lock()
            .unwrap()
            .outbox_item(queued.id)
            .unwrap()
            .unwrap()
            .raw;
        let raw = String::from_utf8(raw).unwrap();
        assert!(raw.contains("format=\"flowed\""), "{raw}");
    }
}
