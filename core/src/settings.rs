use std::sync::atomic::Ordering;

use base64::{engine::general_purpose::STANDARD, Engine};
use lazymail_accounts::MailAccess;
use lazymail_sync::{DeviceId, Folder, Replica, MAIN_DEVICE};
use tokio::sync::MutexGuard;

use crate::error::{invalid, CoreError, Result};
use crate::mailfolder::AccountFolder;
use crate::shared::{hex, unhex, AccountRt, Shared};
use crate::types::{
    CoreEvent, DeviceInfo, JoinOffer, JoinRequest, NewKeyWarning, PullResult, SettingEntry,
    SettingsSetup, SettingsState,
};

type Slot<'a> = MutexGuard<'a, Option<Replica<AccountFolder>>>;

fn sync_error(detail: &str) -> CoreError {
    CoreError::Sync {
        detail: detail.into(),
    }
}

fn device_id(s: &str) -> Result<DeviceId> {
    DeviceId::parse(s).ok_or_else(|| invalid("that is not a device id"))
}

/// The synced setting that blocks images loading on hover, click or print. Not set means off.
const BLOCK_LAZY_IMAGES: &str = "privacy.block_lazy_images";

impl Shared {
    fn folder_for(&self, acc: &AccountRt) -> Result<AccountFolder> {
        let address = acc.account.lock().unwrap().address.clone();
        match acc.mode() {
            MailAccess::Imap => {
                let imap = acc
                    .imap()
                    .ok_or_else(|| sync_error("the account has no mail server"))?;
                Ok(AccountFolder::imap(imap, &address))
            }
            MailAccess::Graph => Ok(AccountFolder::graph(acc.graph.clone(), &address)),
            #[cfg(feature = "dev-fixture")]
            MailAccess::None => Ok(AccountFolder::Memory(self.fixture.folder(&address))),
            #[cfg(not(feature = "dev-fixture"))]
            MailAccess::None => Err(sync_error("the sync account needs a mailbox")),
        }
    }

    /// The replica of the sync account's folder, made when first needed and again when the
    /// account reads its mail another way or with a new password.
    async fn slot(&self) -> Result<Slot<'_>> {
        let id = self
            .sync_account_id()
            .ok_or_else(|| sync_error("there is no sync account"))?;
        let acc = self.account(&id)?;
        let mut slot = self.replica.lock().await;
        if slot.as_ref().is_none_or(|r| !r.folder().is_for(&acc)) {
            let folder = self.folder_for(&acc)?;
            let (identity, key, saved) = {
                let d = self.device.lock().unwrap();
                let saved = d.replica.as_ref().and_then(|s| STANDARD.decode(s).ok());
                (d.identity(), d.key(), saved)
            };
            let replica = match key {
                Some(k) => {
                    let mut r = Replica::with_key(folder, identity, self.clock.clone(), k);
                    if let Some(saved) = saved {
                        r.restore(&saved);
                    }
                    self.key_conflict.store(r.in_conflict(), Ordering::Relaxed);
                    r
                }
                None => {
                    let mut r = Replica::new(folder, identity, self.clock.clone());
                    if let Some(saved) = saved {
                        r.restore(&saved);
                    }
                    r
                }
            };
            *slot = Some(replica);
        }
        Ok(slot)
    }

    async fn with_replica<T>(
        &self,
        op: impl AsyncFnOnce(&mut Replica<AccountFolder>) -> lazymail_sync::Result<T>,
    ) -> Result<T> {
        let mut slot = self.slot().await?;
        let replica = slot.as_mut().expect("made above");
        let out = op(replica).await;
        self.keep_state(replica)?;
        Ok(out?)
    }

    /// Starts the settings sync on the sync account: the first device makes the key, any other
    /// has to be let in.
    pub(crate) async fn setup_settings(&self) -> SettingsSetup {
        let started = async {
            if self.device.lock().unwrap().key().is_some() {
                return Err(sync_error("settings sync is already set up on this device"));
            }
            let id = self
                .sync_account_id()
                .ok_or_else(|| sync_error("there is no sync account"))?;
            let acc = self.account(&id)?;
            let folder = self.folder_for(&acc)?;
            let identity = self.device.lock().unwrap().identity();
            let mut slot = self.replica.lock().await;
            match Replica::create(folder, identity, self.clock.clone()).await {
                Ok((replica, code)) => {
                    self.keep_state(&replica)?;
                    *slot = Some(replica);
                    Ok(SettingsSetup::Created {
                        recovery_code: code.to_string(),
                    })
                }
                Err(lazymail_sync::Error::FolderInUse) => {
                    // A request that is out belongs to the slot; dropping it would lose the answer.
                    if !slot.as_ref().is_some_and(|r| r.is_joining()) {
                        *slot = None;
                    }
                    Ok(SettingsSetup::MustJoin)
                }
                Err(e) => Err(e.into()),
            }
        };
        started
            .await
            .unwrap_or_else(|e: CoreError| SettingsSetup::Failed {
                detail: e.to_string(),
            })
    }

    pub(crate) fn settings_state(&self) -> SettingsState {
        #[cfg(feature = "dev-fixture")]
        if let Some(state) = self.fixture.state() {
            return state;
        }
        let d = self.device.lock().unwrap();
        if d.sync_account.is_none() {
            SettingsState::NoSyncAccount
        } else if d.settings_key.is_none() {
            SettingsState::NoKey
        } else if self.key_conflict.load(Ordering::Relaxed) {
            SettingsState::KeyConflict
        } else if self.needs_rejoin.load(Ordering::Relaxed) {
            SettingsState::NeedsRejoin
        } else {
            SettingsState::Ready
        }
    }

    pub(crate) async fn pull_settings(&self) -> Result<PullResult> {
        let p = self.with_replica(async |r| r.pull().await).await?;
        self.needs_rejoin.store(p.needs_rejoin, Ordering::Relaxed);
        self.key_conflict.store(p.conflict, Ordering::Relaxed);
        Ok(PullResult {
            changed: p.changed as u32,
            needs_rejoin: p.needs_rejoin,
            key_replaced: p.key_replaced,
            conflict: p.conflict,
            publish_failed: p.publish_failed,
        })
    }

    pub(crate) async fn settings(&self) -> Result<Vec<SettingEntry>> {
        self.with_replica(async |r| {
            read(r).await?;
            Ok(r.entries()
                .map(|(k, v)| SettingEntry {
                    key: k.to_string(),
                    value: v.to_string(),
                })
                .collect())
        })
        .await
    }

    pub(crate) async fn setting(&self, key: &str) -> Result<Option<String>> {
        self.with_replica(async |r| {
            read(r).await?;
            Ok(r.get(key).map(str::to_string))
        })
        .await
    }

    pub(crate) async fn set_setting(&self, key: &str, value: Option<&str>) -> Result<()> {
        self.with_replica(async |r| match value {
            Some(v) => r.set(key, v).await,
            None => r.remove(key).await,
        })
        .await
    }

    pub(crate) async fn block_lazy_images_on(&self) -> Result<bool> {
        Ok(self.setting(BLOCK_LAZY_IMAGES).await?.as_deref() == Some("on"))
    }

    pub(crate) async fn set_block_lazy_images(&self, on: bool) -> Result<()> {
        self.set_setting(BLOCK_LAZY_IMAGES, on.then_some("on"))
            .await
    }

    pub(crate) async fn request_join(&self) -> Result<()> {
        self.with_replica(async |r| r.request_join().await).await
    }

    pub(crate) async fn join_offers(&self) -> Result<Vec<JoinOffer>> {
        self.with_replica(async |r| {
            r.pull().await?;
            Ok(r.join_offers()
                .into_iter()
                .map(|o| JoinOffer {
                    device_id: o.device.to_string(),
                    name: o.name,
                    code: o.code,
                })
                .collect())
        })
        .await
    }

    pub(crate) async fn finish_join(&self, device: &str, shown: &str) -> Result<()> {
        let device = device_id(device)?;
        self.with_replica(async |r| {
            r.pull().await?;
            r.finish_join(device, shown).await
        })
        .await?;
        self.key_restored();
        Ok(())
    }

    pub(crate) async fn join_requests(&self) -> Result<Vec<JoinRequest>> {
        self.with_replica(async |r| {
            r.pull().await?;
            Ok(requests(r))
        })
        .await
    }

    /// The requests the last read saw, for a loop that has just pulled.
    pub(crate) async fn known_join_requests(&self) -> Result<Vec<JoinRequest>> {
        self.with_replica(async |r| Ok(requests(r))).await
    }

    pub(crate) async fn offer_join(&self, nonce: &str) -> Result<()> {
        let nonce = unhex::<16>(nonce).ok_or_else(|| invalid("that is not a request"))?;
        self.with_replica(async |r| r.offer_join(nonce).await).await
    }

    /// The code this device shows for a request, or None until the new device has answered its offer.
    /// A request this device never offered has no code, which is said without reading the folder.
    pub(crate) async fn join_code(&self, nonce: &str) -> Result<Option<String>> {
        let nonce = unhex::<16>(nonce).ok_or_else(|| invalid("that is not a request"))?;
        self.with_replica(async |r| {
            if !r.has_offered(nonce) {
                return Err(lazymail_sync::Error::NoOffer);
            }
            r.pull().await?;
            shown_code(r, nonce)
        })
        .await
    }

    /// Like `join_code`, from the last read: for a loop that has just pulled.
    pub(crate) async fn known_join_code(&self, nonce: &str) -> Result<Option<String>> {
        let nonce = unhex::<16>(nonce).ok_or_else(|| invalid("that is not a request"))?;
        self.with_replica(async |r| {
            if !r.has_offered(nonce) {
                return Ok(None);
            }
            shown_code(r, nonce)
        })
        .await
    }

    pub(crate) async fn approve_join(&self, nonce: &str, typed: &str) -> Result<()> {
        let nonce = unhex::<16>(nonce).ok_or_else(|| invalid("that is not a request"))?;
        self.with_replica(async |r| r.approve_join(nonce, typed).await)
            .await
    }

    pub(crate) async fn deny_join(&self, nonce: &str) -> Result<()> {
        let nonce = unhex::<16>(nonce).ok_or_else(|| invalid("that is not a request"))?;
        self.with_replica(async |r| r.deny_join(nonce).await).await
    }

    pub(crate) async fn recover(&self, code: &str) -> Result<()> {
        self.with_replica(async |r| r.recover(code).await).await?;
        self.key_restored();
        Ok(())
    }

    /// The device holds a working key again after a join or a recovery.
    fn key_restored(&self) {
        self.needs_rejoin.store(false, Ordering::Relaxed);
        self.key_conflict.store(false, Ordering::Relaxed);
    }

    pub(crate) async fn reissue_recovery(&self, keep: &[String]) -> Result<String> {
        let keep = keep
            .iter()
            .map(|k| device_id(k))
            .collect::<Result<Vec<_>>>()?;
        self.with_replica(async |r| Ok(r.reissue_recovery(&keep).await?.to_string()))
            .await
    }

    pub(crate) async fn devices(&self) -> Result<Vec<DeviceInfo>> {
        self.with_replica(async |r| {
            read(r).await?;
            let me = r.id();
            let main = r.get(MAIN_DEVICE).and_then(DeviceId::parse);
            let listed = r.devices();
            let mut rows: Vec<DeviceInfo> = listed
                .iter()
                .map(|d| DeviceInfo {
                    id: d.id.to_string(),
                    name: d.name.clone(),
                    is_this_device: d.id == me,
                    is_main_computer: main == Some(d.id),
                    address: d.address.clone(),
                    relay_group: d.relay_group.clone(),
                    updated: d.updated,
                    has_record: true,
                    look_alike: listed
                        .iter()
                        .any(|o| o.id != d.id && o.name.eq_ignore_ascii_case(&d.name)),
                })
                .collect();
            rows.extend(r.unlisted_devices().into_iter().map(|id| DeviceInfo {
                id: id.to_string(),
                name: String::new(),
                is_this_device: false,
                is_main_computer: main == Some(id),
                address: None,
                relay_group: None,
                updated: 0,
                has_record: false,
                look_alike: false,
            }));
            Ok(rows)
        })
        .await
    }

    /// Tells the other devices how to reach this one.
    pub(crate) async fn set_reach(
        &self,
        address: Option<String>,
        relay_group: Option<String>,
    ) -> Result<()> {
        self.with_replica(async |r| r.set_reach(address, relay_group).await)
            .await
    }

    /// A new key wipes the folder, so only a device with no working key may start one.
    fn check_key_is_lost(&self) -> Result<()> {
        match self.settings_state() {
            SettingsState::NoKey | SettingsState::NeedsRejoin | SettingsState::KeyConflict => {
                Ok(())
            }
            _ => Err(invalid("this device still has a working key")),
        }
    }

    /// What starting a new key would cost, for a device that has neither another device nor
    /// the recovery code.
    pub(crate) async fn new_key_warning(&self) -> Result<NewKeyWarning> {
        self.check_key_is_lost()?;
        let w = self
            .with_replica(async |r| r.lost_key_warning().await)
            .await?;
        let shown = NewKeyWarning {
            devices: w.devices.iter().map(|d| d.to_string()).collect(),
            changes: w.changes as u32,
        };
        *self.new_key.lock().unwrap() = Some(w);
        Ok(shown)
    }

    /// Starts a new key after the warning was shown, and returns its recovery code.
    pub(crate) async fn start_new_key(&self) -> Result<String> {
        self.check_key_is_lost()?;
        let warning = self
            .new_key
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| invalid("show the warning first"))?;
        let code = self
            .with_replica(async |r| Ok(r.replace_key(warning).await?.to_string()))
            .await?;
        self.key_restored();
        Ok(code)
    }

    /// Makes another account the sync account and carries the settings over. Other devices
    /// keep reading the old mailbox until they change too.
    pub(crate) async fn change_sync_account(&self, id: &str) -> Result<SettingsSetup> {
        let acc = self.account(id)?;
        if acc.mode() == MailAccess::None {
            return Err(invalid("this account has no mailbox"));
        }
        if self.sync_account_id().as_deref() == Some(id) {
            return Err(invalid("this is the sync account already"));
        }
        let entries = self.settings().await.unwrap_or_default();
        Ok(self.move_settings(id, entries).await)
    }

    /// Starts the settings sync on `to` with the settings the person already had.
    pub(crate) async fn move_settings(
        &self,
        to: &str,
        entries: Vec<SettingEntry>,
    ) -> SettingsSetup {
        // With no sync account left the old key is gone with it. Otherwise it stays until the
        // new folder has a key of its own.
        let old_gone = self.sync_account_id().is_none();
        let setup = match self.create_in(to).await {
            Ok((replica, code)) => {
                // The lease goes with the slot held, so the settings loop cannot take it again
                // in the old folder before the switch.
                let mut slot = self.replica.lock().await;
                if !old_gone {
                    if let Some(old) = slot.as_mut() {
                        let _ = old.drop_lease().await;
                    }
                    self.lease_dropped();
                }
                if let Err(e) = self.switch_sync_account(to, &replica) {
                    self.discard_first_key(to).await;
                    return SettingsSetup::Failed {
                        detail: e.to_string(),
                    };
                }
                *slot = Some(replica);
                SettingsSetup::Created {
                    recovery_code: code.to_string(),
                }
            }
            Err(lazymail_sync::Error::FolderInUse) => SettingsSetup::MustJoin,
            Err(e) => SettingsSetup::Failed {
                detail: CoreError::from(e).to_string(),
            },
        };
        match &setup {
            SettingsSetup::Created { .. } => {
                for e in entries {
                    // The key exists now, so a setting that cannot be written is not worth
                    // hiding the recovery code for.
                    let _ = self.set_setting(&e.key, Some(&e.value)).await;
                }
            }
            _ if old_gone => {
                if let Err(e) = self.set_sync_account(Some(to.to_string())) {
                    return SettingsSetup::Failed {
                        detail: e.to_string(),
                    };
                }
                *self.replica.lock().await = None;
            }
            _ => {}
        }
        setup
    }

    /// A first key in the settings folder of account `id`, made without touching what this
    /// device keeps.
    async fn create_in(
        &self,
        id: &str,
    ) -> lazymail_sync::Result<(Replica<AccountFolder>, lazymail_sync::RecoveryCode)> {
        let acc = self
            .account(id)
            .map_err(|e| lazymail_sync::Error::Folder(e.to_string()))?;
        let folder = self
            .folder_for(&acc)
            .map_err(|e| lazymail_sync::Error::Folder(e.to_string()))?;
        let identity = self.device.lock().unwrap().identity();
        Replica::create(folder, identity, self.clock.clone()).await
    }

    /// Ends a device. `keep` is the list of device ids the person saw and agreed should stay.
    pub(crate) async fn remove_device(&self, id: &str, keep: &[String]) -> Result<String> {
        let id = device_id(id)?;
        let keep = keep
            .iter()
            .map(|k| device_id(k))
            .collect::<Result<Vec<_>>>()?;
        self.with_replica(async |r| Ok(r.remove_device(id, &keep).await?.to_string()))
            .await
    }

    /// Starts a new key for exactly these devices.
    pub(crate) async fn keep_only(&self, keep: &[String]) -> Result<String> {
        let keep = keep
            .iter()
            .map(|k| device_id(k))
            .collect::<Result<Vec<_>>>()?;
        self.with_replica(async |r| Ok(r.keep_only(&keep).await?.to_string()))
            .await
    }

    pub(crate) async fn set_main_computer(&self, device: Option<&str>) -> Result<()> {
        let device = device.map(device_id).transpose()?;
        self.with_replica(async |r| match device {
            Some(d) => r.set(MAIN_DEVICE, &d.to_string()).await,
            None => r.remove(MAIN_DEVICE).await,
        })
        .await
    }

    pub(crate) async fn main_computer(&self) -> Result<Option<String>> {
        self.with_replica(async |r| {
            read(r).await?;
            Ok(r.get(MAIN_DEVICE).map(str::to_string))
        })
        .await
    }

    /// Claims or renews the lease for scheduled work; true when this device may do it now.
    pub(crate) async fn hold_lease(&self) -> Result<bool> {
        let held = self.with_replica(async |r| r.hold_lease().await).await?;
        if self.lease_held.swap(held, Ordering::Relaxed) != held {
            self.events.emit(CoreEvent::LeaseChanged { held });
        }
        Ok(held)
    }

    pub(crate) async fn drop_lease(&self) -> Result<()> {
        self.with_replica(async |r| r.drop_lease().await).await?;
        self.lease_dropped();
        Ok(())
    }

    fn lease_dropped(&self) {
        if self.lease_held.swap(false, Ordering::Relaxed) {
            self.events.emit(CoreEvent::LeaseChanged { held: false });
        }
    }

    /// Takes back what `create_in` wrote when the switch to that account did not happen, so the
    /// folder is not left holding a key that no device has.
    async fn discard_first_key(&self, id: &str) {
        let Ok(acc) = self.account(id) else { return };
        let Ok(folder) = self.folder_for(&acc) else {
            return;
        };
        for blob in folder.list().await.unwrap_or_default() {
            let _ = folder.delete(&blob).await;
        }
    }

    pub(crate) async fn lease_holder(&self) -> Result<Option<String>> {
        self.with_replica(async |r| {
            read(r).await?;
            Ok(r.lease_holder().map(|d| d.to_string()))
        })
        .await
    }
}

/// Reads what the other devices wrote. A device without the key has nothing to read, and one
/// that cannot reach the folder answers from what it kept.
async fn read(r: &mut Replica<AccountFolder>) -> lazymail_sync::Result<()> {
    if r.key().is_none() {
        return Err(lazymail_sync::Error::NoKey);
    }
    match r.pull().await {
        Err(lazymail_sync::Error::Folder(_)) => Ok(()),
        other => other.map(drop),
    }
}

fn requests(r: &Replica<AccountFolder>) -> Vec<JoinRequest> {
    r.join_requests()
        .into_iter()
        .map(|q| JoinRequest {
            nonce: hex(&q.nonce),
            device_id: q.device.to_string(),
            name: q.name,
            look_alike: q.look_alike,
            was_removed: q.was_removed,
        })
        .collect()
}

fn shown_code(
    r: &Replica<AccountFolder>,
    nonce: [u8; 16],
) -> lazymail_sync::Result<Option<String>> {
    match r.join_code(nonce) {
        Err(lazymail_sync::Error::NotRevealed) => Ok(None),
        code => code.map(Some),
    }
}
