use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::SystemTime;

use base64::{engine::general_purpose::STANDARD, Engine};
use lazymail_accounts::{Account, AuthFailure, Event, MailAccess, SignIn};
use lazymail_graph::Graph;
use lazymail_imap::{Imap, Policy, Stop, Update};
use lazymail_store::{load_or_create_key, Store, Wrapper};
use lazymail_sync::{saved_in_conflict, Clock, Identity, Replica, SettingsKey};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};
use tokio::sync::Notify;

use crate::callbacks::{EventListener, Tokens, Wrap};
use crate::diag::DiagLog;
use crate::error::{CoreError, Result};
use crate::mailfolder::AccountFolder;
use crate::pin::pinned_config;
use crate::types::{
    AccountInfo, AccountStatus, CoreEvent, MailAccessKind, OutboxReport, SyncPhase, SyncSummary,
};

const DEVICE_FILE: &str = "device.bin";
const DEVICE_AAD: &[u8] = b"device";

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != N * 2 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// What this device keeps about itself, wrapped by the device key.
#[derive(Serialize, Deserialize)]
pub(crate) struct DeviceState {
    pub name: String,
    pub x_seed: [u8; 32],
    pub ed_seed: [u8; 32],
    /// The account whose mailbox carries the synced settings.
    pub sync_account: Option<String>,
    /// The settings key, base64 of `SettingsKey::to_secret`.
    pub settings_key: Option<String>,
    /// What the replica of the sync account's folder keeps besides the key, base64 of
    /// `Replica::save`.
    #[serde(default)]
    pub replica: Option<String>,
    /// Days of message bodies to keep; none keeps them all.
    #[serde(default)]
    pub body_days: Option<u32>,
}

impl DeviceState {
    fn load_or_create(dir: &Path, name: &str, wrapper: &Wrap) -> Result<DeviceState> {
        let path = dir.join(DEVICE_FILE);
        match std::fs::read(&path) {
            Ok(b) => {
                let plain = wrapper.unwrap(DEVICE_AAD, &b)?;
                serde_json::from_slice(&plain).map_err(|_| CoreError::Storage {
                    detail: "the device file is damaged".into(),
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut x_seed = [0u8; 32];
                let mut ed_seed = [0u8; 32];
                getrandom::fill(&mut x_seed)
                    .and(getrandom::fill(&mut ed_seed))
                    .map_err(|e| CoreError::Storage {
                        detail: e.to_string(),
                    })?;
                let state = DeviceState {
                    name: name.to_string(),
                    x_seed,
                    ed_seed,
                    sync_account: None,
                    settings_key: None,
                    replica: None,
                    body_days: None,
                };
                state.save(dir, wrapper)?;
                Ok(state)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self, dir: &Path, wrapper: &Wrap) -> Result<()> {
        let plain = serde_json::to_vec(self).expect("plain data serializes");
        let wrapped = wrapper.wrap(DEVICE_AAD, &plain)?;
        lazymail_store::write_durably(&dir.join(DEVICE_FILE), &wrapped)?;
        Ok(())
    }

    pub(crate) fn identity(&self) -> Identity {
        Identity::from_seeds(&self.name, self.x_seed, self.ed_seed)
    }

    pub(crate) fn key(&self) -> Option<SettingsKey> {
        let raw = STANDARD.decode(self.settings_key.as_ref()?).ok()?;
        SettingsKey::from_secret(&raw).ok()
    }
}

/// Delivers events from a thread of its own, outside any runtime, so a handler may call back
/// into the core.
#[derive(Clone)]
pub(crate) struct Events {
    tx: Sender<CoreEvent>,
    listener: Arc<Mutex<Option<Arc<dyn EventListener>>>>,
    diag: Arc<DiagLog>,
}

impl Events {
    fn new(diag: Arc<DiagLog>) -> Events {
        let (tx, rx) = std::sync::mpsc::channel::<CoreEvent>();
        let listener: Arc<Mutex<Option<Arc<dyn EventListener>>>> = Arc::default();
        let current = listener.clone();
        std::thread::Builder::new()
            .name("lazymail-events".into())
            .spawn(move || {
                for event in rx {
                    let l = current.lock().unwrap().clone();
                    if let Some(l) = l {
                        l.on_event(event);
                    }
                }
            })
            .expect("event thread");
        Events { tx, listener, diag }
    }

    pub(crate) fn set(&self, l: Option<Arc<dyn EventListener>>) {
        *self.listener.lock().unwrap() = l;
    }

    pub(crate) fn emit(&self, e: CoreEvent) {
        self.diag.event(&e);
        let _ = self.tx.send(e);
    }
}

/// One account at run time. Its store is opened twice: the shared handle is for short locks
/// and the IMAP crate, and `open_store` gives work that holds a store across awaits its own.
pub(crate) struct AccountRt {
    pub id: String,
    pub dir: PathBuf,
    pub account: Arc<Mutex<Account>>,
    pub signin: Arc<Mutex<SignIn>>,
    pub store: Arc<Mutex<Store>>,
    /// The newest arrival number already counted as new Inbox mail.
    pub inbox_mark: Mutex<i64>,
    /// Whether the Inbox was settled when `announce_inbox` last looked.
    pub inbox_ready: AtomicBool,
    /// The store's reset count when `announce_inbox` last looked.
    pub inbox_resets: AtomicU64,
    pub pinned: Option<Vec<u8>>,
    pub imap: Mutex<Option<Arc<Imap<Tokens>>>>,
    pub graph: Arc<Graph<Tokens>>,
    /// Rung when something is queued in the Outbox.
    pub wake: Arc<Notify>,
    /// One Graph sync at a time: the loop and Check mail now would both download the same mail.
    pub graph_sync: tokio::sync::Mutex<()>,
    pub stop: Mutex<Stop>,
    pub thread: Mutex<Option<JoinHandle<()>>>,
}

impl AccountRt {
    /// The account's address in lower case, the name every device knows it by.
    pub(crate) fn address(&self) -> String {
        self.account.lock().unwrap().address.to_lowercase()
    }

    pub(crate) fn mode(&self) -> MailAccess {
        self.account.lock().unwrap().mail
    }

    pub(crate) fn imap(&self) -> Option<Arc<Imap<Tokens>>> {
        self.imap.lock().unwrap().clone()
    }

    pub(crate) fn password(&self) -> Option<String> {
        let s = self.store.lock().unwrap();
        let p = s.secret("password").ok()??;
        String::from_utf8(p).ok()
    }

    /// Writes the account and its sign-in state to the store, so a restart keeps them.
    pub(crate) fn save(&self) -> Result<()> {
        let account = serde_json::to_vec(&*self.account.lock().unwrap()).expect("plain data");
        let signin = serde_json::to_vec(&*self.signin.lock().unwrap()).expect("plain data");
        let s = self.store.lock().unwrap();
        s.set_secret("account", &account)?;
        s.set_secret("signin", &signin)?;
        Ok(())
    }

    pub(crate) fn info(&self, sync_account: Option<&str>) -> AccountInfo {
        let a = self.account.lock().unwrap();
        let status = match self.signin.lock().unwrap().state(&a.id) {
            lazymail_accounts::AccountState::SignedIn => AccountStatus::SignedIn,
            lazymail_accounts::AccountState::NeedsSignIn { reason, .. } => {
                AccountStatus::NeedsSignIn {
                    reason: reason.message().to_string(),
                }
            }
        };
        AccountInfo {
            id: a.id.clone(),
            address: a.address.clone(),
            name: a.identities[0].name.clone(),
            provider: a.provider.into(),
            mail: match a.mail {
                MailAccess::Imap => MailAccessKind::Imap,
                MailAccess::Graph => MailAccessKind::Graph,
                MailAccess::None => MailAccessKind::Local,
            },
            status,
            is_sync_account: sync_account == Some(a.id.as_str()),
        }
    }
}

/// What every call and every background thread works on.
pub(crate) struct Shared {
    pub dir: PathBuf,
    /// Held for as long as the core is open, so a second one cannot start on the same folder.
    _lock: std::fs::File,
    pub wrapper: Arc<Wrap>,
    pub tokens: Tokens,
    pub events: Events,
    pub clock: Clock,
    pub handle: tokio::runtime::Handle,
    pub device: Mutex<DeviceState>,
    pub accounts: Mutex<Vec<Arc<AccountRt>>>,
    pub replica: tokio::sync::Mutex<Option<Replica<AccountFolder>>>,
    pub lease_held: AtomicBool,
    pub needs_rejoin: AtomicBool,
    pub key_conflict: AtomicBool,
    /// What `new_key_warning` last showed, for `start_new_key` to act on.
    pub new_key: Mutex<Option<lazymail_sync::NewKeyWarning>>,
    pub settings_thread: Mutex<Option<(Stop, JoinHandle<()>)>>,
    pub ai: crate::ai::AiState,
    pub organize: crate::organize::OrganizeState,
    pub rules: crate::rules::RulesState,
    pub automation: crate::automation::AutomationState,
    pub diag: Arc<DiagLog>,
    /// Settings, rules and the lease for the demo account, which has no mailbox to keep them in.
    #[cfg(feature = "dev-fixture")]
    pub fixture: crate::fixture::FixtureState,
    /// Accounts with a job that changes their mail running: rules, the organizer's look,
    /// labels, moves and Undo, and bulk archive. One at a time, or two would apply the same
    /// action twice.
    jobs: Mutex<std::collections::HashSet<String>>,
}

/// An account's mail is being changed by one job; the next one is refused until this is dropped.
pub(crate) struct Job<'a> {
    jobs: &'a Mutex<std::collections::HashSet<String>>,
    account: String,
}

impl Drop for Job<'_> {
    fn drop(&mut self) {
        self.jobs.lock().unwrap().remove(&self.account);
    }
}

impl Shared {
    /// Starts a job on the account, or says that one is already running.
    pub(crate) fn begin_job(&self, account: &str) -> Result<Job<'_>> {
        if !self.jobs.lock().unwrap().insert(account.to_string()) {
            return Err(CoreError::Busy {
                detail: "another job is changing this account's mail".into(),
            });
        }
        Ok(Job {
            jobs: &self.jobs,
            account: account.to_string(),
        })
    }

    /// Seconds since the epoch on the device's clock.
    pub(crate) fn now(&self) -> i64 {
        (self.clock)() as i64 / 1000
    }

    pub(crate) fn open(
        dir: &Path,
        device_name: &str,
        wrapper: Wrap,
        tokens: Tokens,
        clock: Clock,
        handle: tokio::runtime::Handle,
    ) -> Result<Arc<Shared>> {
        std::fs::create_dir_all(dir.join("accounts"))?;
        // Recovering the Outbox would requeue the other copy's mail that is being sent.
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("lock"))?;
        if let Err(e) = lock.try_lock() {
            return Err(match e {
                std::fs::TryLockError::WouldBlock => CoreError::Storage {
                    detail: "another copy of Lazy Mail is using this folder".into(),
                },
                std::fs::TryLockError::Error(e) => e.into(),
            });
        }
        let wrapper = Arc::new(wrapper);
        let diag = Arc::new(DiagLog::open(dir.join("diagnostic.jsonl"), clock.clone()));
        let device = DeviceState::load_or_create(dir, device_name, &wrapper)?;
        let in_conflict = device
            .replica
            .as_ref()
            .and_then(|s| STANDARD.decode(s).ok())
            .is_some_and(|s| saved_in_conflict(&s));
        let shared = Arc::new(Shared {
            dir: dir.to_path_buf(),
            _lock: lock,
            wrapper,
            tokens,
            events: Events::new(diag.clone()),
            clock,
            handle,
            device: Mutex::new(device),
            accounts: Mutex::default(),
            replica: tokio::sync::Mutex::new(None),
            lease_held: AtomicBool::new(false),
            needs_rejoin: AtomicBool::new(false),
            key_conflict: AtomicBool::new(in_conflict),
            new_key: Mutex::new(None),
            settings_thread: Mutex::new(None),
            ai: Default::default(),
            organize: Default::default(),
            rules: Default::default(),
            automation: Default::default(),
            diag,
            #[cfg(feature = "dev-fixture")]
            fixture: Default::default(),
            jobs: Default::default(),
        });
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir.join("accounts"))? {
            let path = entry?.path();
            if path.join("mail.db").exists() {
                found.extend(shared.open_account(&path)?);
            }
        }
        found.sort_by(|a, b| a.id.cmp(&b.id));
        *shared.accounts.lock().unwrap() = found;
        Ok(shared)
    }

    pub(crate) fn store_key(&self, dir: &Path) -> Result<lazymail_store::StoreKey> {
        Ok(load_or_create_key(
            &dir.join("store.key"),
            self.wrapper.as_ref(),
        )?)
    }

    /// Tells the app how many messages reached the Inbox since the last time. The count comes from
    /// the store and not from a folder's sync summary because Gmail has no Inbox folder: its Inbox
    /// is the mail that carries the \Inbox label, whichever folder row holds it. Mail that comes
    /// in while the Inbox is still being downloaded for the first time, or again after a reset,
    /// is not new, so the mark moves past it without a word; the sync that finishes the download
    /// does the same.
    pub(crate) fn announce_inbox(&self, acc: &AccountRt) {
        let gmail = crate::views::is_gmail(acc);
        let count = {
            let store = acc.store.lock().unwrap();
            let mut mark = acc.inbox_mark.lock().unwrap();
            let Ok(last) = store.last_arrival() else {
                return;
            };
            let settled = store.inbox_settled(gmail).unwrap_or(false);
            let was_ready = acc.inbox_ready.swap(settled, Ordering::SeqCst);
            let reset = acc.inbox_resets.swap(store.resets(), Ordering::SeqCst) != store.resets();
            if !settled || !was_ready || reset {
                *mark = last;
                return;
            }
            let Ok(scope) = store.inbox_scope(gmail) else {
                return;
            };
            // Mail already read on another device is not worth an alert.
            let Ok(count) = store.unseen_between(&scope, *mark, last) else {
                return;
            };
            *mark = last;
            count
        };
        if count > 0 {
            self.events.emit(CoreEvent::NewMail {
                account_id: acc.id.clone(),
                count,
            });
        }
    }

    /// Called on download progress: an Inbox that was reset or never finished is not new mail,
    /// even when the whole download ends inside one sync.
    pub(crate) fn hold_inbox(&self, acc: &AccountRt) {
        let store = acc.store.lock().unwrap();
        let mut mark = acc.inbox_mark.lock().unwrap();
        if !store
            .inbox_settled(crate::views::is_gmail(acc))
            .unwrap_or(false)
        {
            acc.inbox_ready.store(false, Ordering::SeqCst);
            if let Ok(last) = store.last_arrival() {
                *mark = last;
            }
        }
    }

    /// Opens a second handle on the account's store, for work that keeps it across awaits.
    pub(crate) fn open_store(&self, acc: &AccountRt) -> Result<Store> {
        let key = self.store_key(&acc.dir)?;
        let wrapper: Arc<dyn Wrapper> = self.wrapper.clone();
        Ok(Store::open(&acc.dir, &key, wrapper)?)
    }

    /// `None` for a folder whose account was never saved, left by a crash while adding it.
    fn open_account(self: &Arc<Self>, dir: &Path) -> Result<Option<Arc<AccountRt>>> {
        let key = self.store_key(dir)?;
        let wrapper: Arc<dyn Wrapper> = self.wrapper.clone();
        let store = Store::open(dir, &key, wrapper)?;
        let Some(saved) = store.secret("account")? else {
            drop(store);
            std::fs::remove_dir_all(dir)?;
            return Ok(None);
        };
        let account: Account = serde_json::from_slice(&saved).map_err(|_| CoreError::Storage {
            detail: "the account record is damaged".into(),
        })?;
        let signin: SignIn = store
            .secret("signin")?
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let pinned = store.secret("pin")?;
        let verified =
            store.secret("password")?.is_some() || account.provider.uses_microsoft_sign_in();
        Ok(Some(
            self.assemble(dir, account, signin, store, pinned, verified),
        ))
    }

    /// Wires up a loaded or new account: the IMAP side when it has one, Graph, and the task that
    /// passes the IMAP side's updates on as events.
    pub(crate) fn assemble(
        self: &Arc<Self>,
        dir: &Path,
        account: Account,
        signin: SignIn,
        store: Store,
        pinned: Option<Vec<u8>>,
        verified: bool,
    ) -> Arc<AccountRt> {
        let id = account.id.clone();
        self.tokens.remember(&id, &account.address);
        let inbox_mark = store.last_arrival().unwrap_or(0);
        let inbox_ready = store
            .inbox_settled(account.provider == lazymail_accounts::Provider::Gmail)
            .unwrap_or(false);
        let acc = Arc::new(AccountRt {
            id: id.clone(),
            dir: dir.to_path_buf(),
            account: Arc::new(Mutex::new(account)),
            signin: Arc::new(Mutex::new(signin)),
            store: Arc::new(Mutex::new(store)),
            inbox_mark: Mutex::new(inbox_mark),
            inbox_ready: AtomicBool::new(inbox_ready),
            inbox_resets: AtomicU64::new(0),
            pinned,
            imap: Mutex::new(None),
            graph: Arc::new(Graph::new(&id, self.tokens.clone())),
            wake: Arc::new(Notify::new()),
            graph_sync: tokio::sync::Mutex::new(()),
            stop: Mutex::new(Stop::new()),
            thread: Mutex::new(None),
        });
        self.build_imap(&acc, verified);
        acc
    }

    /// Makes the account's IMAP side with the password stored now. Does nothing for an account
    /// that has no IMAP server.
    pub(crate) fn build_imap(self: &Arc<Self>, acc: &Arc<AccountRt>, verified: bool) {
        let (tx, rx) = unbounded_channel();
        let Some(mut imap) = Imap::new(
            acc.account.clone(),
            acc.password(),
            Arc::new(self.tokens.clone()),
            acc.store.clone(),
            acc.signin.clone(),
            tx,
        ) else {
            *acc.imap.lock().unwrap() = None;
            return;
        };
        if let Some(der) = &acc.pinned {
            imap = imap.with_tls(pinned_config(der.clone()));
        }
        let body_days = self.device.lock().unwrap().body_days;
        imap = imap.with_policy(Policy { body_days });
        if verified {
            imap = imap.verified();
        }
        *acc.imap.lock().unwrap() = Some(Arc::new(imap));
        self.handle
            .spawn(forward(self.clone(), Arc::downgrade(acc), rx));
    }

    pub(crate) fn account(&self, id: &str) -> Result<Arc<AccountRt>> {
        self.accounts
            .lock()
            .unwrap()
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| crate::error::not_found(format!("account {id}")))
    }

    pub(crate) fn sync_account_id(&self) -> Option<String> {
        self.device.lock().unwrap().sync_account.clone()
    }

    /// Saves the settings key and the replica's state when they differ from what is kept.
    pub(crate) fn keep_state(&self, replica: &Replica<AccountFolder>) -> Result<()> {
        let key = replica
            .key()
            .map(|k| STANDARD.encode(k.to_secret().as_slice()));
        // A device that let go of its key to join again keeps its own settings, so a restart
        // before it has a key again does not lose them.
        let keeps = key.is_some() || replica.entries().next().is_some();
        let state = keeps.then(|| STANDARD.encode(replica.save()));
        let mut d = self.device.lock().unwrap();
        if d.settings_key != key || d.replica != state {
            d.settings_key = key;
            d.replica = state;
            d.save(&self.dir, &self.wrapper)?;
        }
        Ok(())
    }

    pub(crate) fn set_body_days(&self, days: Option<u32>) -> Result<()> {
        let mut d = self.device.lock().unwrap();
        d.body_days = days;
        d.save(&self.dir, &self.wrapper)
    }

    pub(crate) fn set_sync_account(&self, id: Option<String>) -> Result<()> {
        let mut d = self.device.lock().unwrap();
        d.sync_account = id;
        d.settings_key = None;
        d.replica = None;
        self.needs_rejoin.store(false, Ordering::Relaxed);
        self.key_conflict.store(false, Ordering::Relaxed);
        d.save(&self.dir, &self.wrapper)
    }

    /// Makes `id` the sync account with the key and state of its new replica, in one write.
    pub(crate) fn switch_sync_account(
        &self,
        id: &str,
        replica: &Replica<AccountFolder>,
    ) -> Result<()> {
        let mut d = self.device.lock().unwrap();
        let before = (
            d.sync_account.take(),
            d.settings_key.take(),
            d.replica.take(),
        );
        d.sync_account = Some(id.to_string());
        d.settings_key = replica
            .key()
            .map(|k| STANDARD.encode(k.to_secret().as_slice()));
        d.replica = Some(STANDARD.encode(replica.save()));
        if let Err(e) = d.save(&self.dir, &self.wrapper) {
            // What is in memory stays what is on disk.
            (d.sync_account, d.settings_key, d.replica) = before;
            return Err(e);
        }
        self.needs_rejoin.store(false, Ordering::Relaxed);
        self.key_conflict.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// Tells the sign-in state about a failure and passes on what the person should hear.
    pub(crate) fn report_failure(&self, acc: &AccountRt, failure: AuthFailure) {
        let event = {
            let mut account = acc.account.lock().unwrap();
            acc.signin
                .lock()
                .unwrap()
                .report_failure(&mut account, failure, SystemTime::now())
        };
        if let Some(e) = event {
            self.sign_in_event(acc, e);
        }
    }

    pub(crate) fn sign_in_event(&self, acc: &AccountRt, e: Event) {
        let _ = acc.save();
        self.events.emit(match e {
            Event::NeedsSignIn { account_id, reason } => CoreEvent::NeedsSignIn {
                account_id,
                reason: reason.message().to_string(),
            },
            Event::UsesGraph { account_id } => CoreEvent::UsesGraph { account_id },
        });
    }

    pub(crate) fn emit_outbox(&self, acc: &AccountRt, report: OutboxReport) {
        if report != OutboxReport::default() {
            self.events.emit(CoreEvent::OutboxRan {
                account_id: acc.id.clone(),
                report,
            });
        }
    }
}

/// Turns what an account's IMAP side reports into events, and keeps its sign-in state saved.
async fn forward(shared: Arc<Shared>, acc: Weak<AccountRt>, mut rx: UnboundedReceiver<Update>) {
    while let Some(update) = rx.recv().await {
        let Some(acc) = acc.upgrade() else { break };
        // An account that is still being added, or failed to be, is not one the app knows.
        if shared.account(&acc.id).is_err() {
            continue;
        }
        let account_id = acc.id.clone();
        match update {
            Update::SignIn(e) => shared.sign_in_event(&acc, e),
            Update::Progress(p) => {
                shared.hold_inbox(&acc);
                shared.events.emit(CoreEvent::Progress {
                    account_id,
                    folder: p.folder,
                    phase: match p.phase {
                        lazymail_imap::Phase::Headers => SyncPhase::Headers,
                        lazymail_imap::Phase::Bodies => SyncPhase::Bodies,
                    },
                    done: p.done,
                    total: p.total,
                    per_second: p.per_second,
                    remaining_seconds: p.remaining.map(|d| d.as_secs()),
                })
            }
            Update::Synced { folder, summary } => {
                shared.events.emit(CoreEvent::FolderSynced {
                    account_id,
                    folder,
                    summary: SyncSummary {
                        added: summary.added,
                        removed: summary.removed,
                        changed: summary.changed,
                    },
                });
                shared.announce_inbox(&acc);
            }
            Update::DownloadLimit { resume_at } => shared.events.emit(CoreEvent::DownloadLimit {
                account_id,
                resume_at: resume_at
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64),
            }),
            Update::FolderFailed { folder, reason } => {
                shared.events.emit(CoreEvent::FolderFailed {
                    account_id,
                    folder,
                    reason,
                })
            }
        }
    }
}
