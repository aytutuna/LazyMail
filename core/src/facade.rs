use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use lazymail_sync::{system_clock, Clock};

use crate::accounts;
use crate::callbacks::{EventListener, TokenProvider, Tokens, Wrap, WrappingKey};
use crate::error::{CoreError, Result};
use crate::shared::Shared;
use crate::types::{
    AccountInfo, AccountSetup, AccountThread, AddedAccount, AppPasswordHelp, ConnectionSecurity,
    DeviceInfo, Discovered, DraftInfo, FlagSet, FolderInfo, JoinOffer, JoinRequest, MailView,
    MessageDetail, MessageHtml, MessageSummary, NewKeyWarning, OutboxEntry, OutboxReport,
    OutgoingMessage, ProviderKind, PullResult, SavedDraft, SearchRequest, ServerCertificate,
    SettingEntry, SettingsSetup, SettingsState, SyncSummary, ThreadSummary, ViewInfo,
};

/// The mail core of one device: its accounts, their stores and the settings sync. Every call
/// blocks until it is done, so the apps call it from a background thread.
#[derive(uniffi::Object)]
pub struct Core {
    pub(crate) rt: tokio::runtime::Runtime,
    pub(crate) shared: Arc<Shared>,
}

impl Core {
    /// Like `new`, with the clock the settings sync and the lease read, for tests that move time.
    #[doc(hidden)]
    pub fn with_clock(
        data_dir: &Path,
        device_name: &str,
        wrapping_key: Box<dyn WrappingKey>,
        tokens: Box<dyn TokenProvider>,
        clock: Clock,
    ) -> Result<Core> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("lazymail")
            .enable_all()
            .build()?;
        let shared = Shared::open(
            data_dir,
            device_name,
            Wrap(wrapping_key),
            Tokens::new(Arc::from(tokens)),
            clock,
            rt.handle().clone(),
        )?;
        let accounts = shared.accounts.lock().unwrap().clone();
        for acc in &accounts {
            shared.recover_outbox(acc)?;
        }
        Ok(Core { rt, shared })
    }

    pub(crate) fn run<T>(&self, work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        self.rt.block_on(work)
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.stop_sync();
    }
}

#[uniffi::export]
impl Core {
    /// Opens the core on a folder of its own. The wrapping key protects every secret kept in it;
    /// the token provider hands out Microsoft access tokens.
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        device_name: String,
        wrapping_key: Box<dyn WrappingKey>,
        tokens: Box<dyn TokenProvider>,
    ) -> Result<Arc<Core>, CoreError> {
        Core::with_clock(
            Path::new(&data_dir),
            &device_name,
            wrapping_key,
            tokens,
            system_clock(),
        )
        .map(Arc::new)
    }

    /// How many days of message bodies this device keeps; none keeps them all. Phones keep
    /// 90. It applies to accounts opened from the next start.
    pub fn set_body_days(&self, days: Option<u32>) -> Result<(), CoreError> {
        self.shared.set_body_days(days)
    }

    pub fn body_days(&self) -> Option<u32> {
        self.shared.device.lock().unwrap().body_days
    }

    pub fn set_listener(&self, listener: Option<Box<dyn EventListener>>) {
        self.shared.events.set(listener.map(Arc::from));
    }

    // Accounts

    /// Finds the server settings for an address: the built-in table, then the provider's
    /// autoconfig and DNS. `None` means the person types them.
    pub fn discover(&self, address: String) -> Option<Discovered> {
        self.rt.block_on(accounts::discover_settings(&address))
    }

    /// The steps and link for making an app password, for the providers that need one.
    pub fn app_password_help(&self, provider: ProviderKind) -> Option<AppPasswordHelp> {
        accounts::password_help(provider)
    }

    /// Cleans up a pasted app password and checks its shape; returns the text to use.
    pub fn check_app_password(
        &self,
        provider: ProviderKind,
        input: String,
    ) -> Result<String, CoreError> {
        accounts::check_password(provider, &input)
    }

    /// Signs in once and saves the account only if that works. The first account with a
    /// mailbox becomes the sync account and starts the settings sync.
    pub fn add_account(&self, setup: AccountSetup) -> Result<AddedAccount, CoreError> {
        let added = self.run(self.shared.add_account(setup))?;
        if self.shared.is_running() {
            self.shared
                .start_account(&self.shared.account(&added.account.id)?);
        }
        Ok(added)
    }

    /// Deletes the account's mail, index and secrets on this device. It never revokes the
    /// provider's grant. When it was the sync account, the settings sync moves to the next
    /// account with a mailbox and what that came to is returned.
    pub fn remove_account(&self, account_id: String) -> Result<Option<SettingsSetup>, CoreError> {
        self.run(self.shared.remove_account(&account_id))
    }

    /// Makes another account the sync account and carries the settings over. Only `Created`
    /// changes anything; for `MustJoin` and `Failed` the old account and key stay.
    pub fn set_sync_account(&self, account_id: String) -> Result<SettingsSetup, CoreError> {
        self.run(self.shared.change_sync_account(&account_id))
    }

    /// Connects to a mail server far enough to read its certificate, for a server the system
    /// does not trust, such as Proton Mail Bridge on this computer. Show the fingerprint, and
    /// when the person confirms it pass `der` as the account's pinned certificate.
    pub fn server_certificate(
        &self,
        host: String,
        port: u16,
        security: ConnectionSecurity,
    ) -> Result<ServerCertificate, CoreError> {
        self.rt
            .block_on(accounts::server_certificate(&host, port, security))
    }

    pub fn accounts(&self) -> Vec<AccountInfo> {
        self.shared.account_infos()
    }

    /// Replaces the app password of an account that needs a new sign-in, and signs in with it.
    pub fn set_app_password(&self, account_id: String, password: String) -> Result<(), CoreError> {
        self.run(self.shared.set_password(&account_id, &password))
    }

    /// The person signed in again to an account that needed it, outside the core (Microsoft
    /// accounts: the token callback gives a fresh token now). Mail and the Outbox go on at once.
    pub fn signed_in_again(&self, account_id: String) -> Result<(), CoreError> {
        self.run(self.shared.signed_in_again(&account_id))
    }

    // Syncing

    /// Starts keeping every account up to date in the background; progress and changes come
    /// through the listener.
    pub fn start_sync(&self) {
        self.shared.start();
    }

    pub fn stop_sync(&self) {
        self.shared.stop();
        if self.shared.lease_held.load(Ordering::Relaxed) {
            let _ = self.rt.block_on(self.shared.drop_lease());
        }
    }

    /// One pass over the account: its mail, then its Outbox.
    pub fn sync_now(&self, account_id: String) -> Result<SyncSummary, CoreError> {
        self.run(self.shared.sync_account(&account_id))
    }

    // Reading

    /// The account's folders as the server has them, with their counts.
    pub fn folders(&self, account_id: String) -> Result<Vec<FolderInfo>, CoreError> {
        self.shared.folders(&account_id)
    }

    /// The account's folders in the order `views` lists them, with the names it shows, for a
    /// menu that needs no counts: `unread` and `total` are 0.
    pub fn folder_list(&self, account_id: String) -> Result<Vec<FolderInfo>, CoreError> {
        self.shared.folder_list(&account_id)
    }

    /// The Inbox, then the folders and labels of the account with their counts. Gmail has no
    /// folder for the Inbox or for a label, so lists are asked for through a view.
    pub fn views(&self, account_id: String) -> Result<Vec<ViewInfo>, CoreError> {
        self.shared.views(&account_id)
    }

    /// The view that holds a role ("inbox", "sent", "trash"...), found without counting, or
    /// nothing when the account has none. Opening a mailbox of 100,000 messages needs no counts.
    pub fn role_view(
        &self,
        account_id: String,
        role: String,
    ) -> Result<Option<MailView>, CoreError> {
        let acc = self.shared.account(&account_id)?;
        crate::views::role_view(&acc, &role)
    }

    /// The unread count of one view, without counting the others as `views` does.
    pub fn view_unread(&self, account_id: String, view: MailView) -> Result<u32, CoreError> {
        self.shared.view_unread(&account_id, &view)
    }

    /// A view's messages, newest first. `limit` 0 means 50.
    pub fn messages(
        &self,
        account_id: String,
        view: MailView,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        self.shared.messages(&account_id, &view, offset, limit)
    }

    /// A view's conversations, the one with the newest message first. A conversation is
    /// counted over its messages that are in the view. `limit` 0 means 50. The list is of one
    /// account; `all_threads` gives the page of every account together.
    pub fn threads(
        &self,
        account_id: String,
        view: MailView,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<ThreadSummary>, CoreError> {
        self.shared.threads(&account_id, &view, offset, limit)
    }

    /// The conversations of every account's view with this role ("inbox", "sent", "drafts",
    /// "trash" and so on), the one with the newest message first, as one list with one `offset`
    /// and `limit` (0 means 50). An account with no view of the role adds nothing.
    pub fn all_threads(
        &self,
        role: String,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<AccountThread>, CoreError> {
        self.shared.all_threads(&role, offset, limit)
    }

    /// The messages of a conversation, in every folder, oldest first. A message kept in two
    /// folders appears once, and Junk and Trash are left out unless nothing else is left.
    pub fn thread_messages(
        &self,
        account_id: String,
        thread_id: i64,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        self.shared.thread_messages(&account_id, thread_id)
    }

    /// The messages of a conversation that one view holds, oldest first: what a row of that
    /// view's list stands for. In the Trash and Junk it is the deleted mail itself, where
    /// `thread_messages` shows the rest of the conversation instead.
    pub fn view_thread_messages(
        &self,
        account_id: String,
        view: MailView,
        thread_id: i64,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        self.shared
            .view_thread_messages(&account_id, &view, thread_id, false)
    }

    /// `view_thread_messages` with every copy of a message the view holds, not one per
    /// Message-ID: what an action on a row has to reach.
    pub fn view_thread_copies(
        &self,
        account_id: String,
        view: MailView,
        thread_id: i64,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        self.shared
            .view_thread_messages(&account_id, &view, thread_id, true)
    }

    pub fn message(&self, account_id: String, message_id: i64) -> Result<MessageDetail, CoreError> {
        self.shared.message(&account_id, message_id)
    }

    /// The email's HTML made safe to show: images that come with the email are in place, and the
    /// images on the web are counted and left out, unless `allow_images` is set, which keeps
    /// them in image positions only, with http addresses upgraded to https. Tracking pixels are
    /// dropped either way and counted in `trackers`. `image_addresses` lists what the images
    /// would load from. Nothing else in it loads from the network either way. Images in style
    /// rules that load only on hover, click or print stay by default; `block_lazy_images`
    /// (the setting `block_lazy_images_on`) removes them without counting them.
    pub fn message_html(
        &self,
        account_id: String,
        message_id: i64,
        allow_images: bool,
        block_lazy_images: bool,
    ) -> Result<MessageHtml, CoreError> {
        self.run(
            self.shared
                .message_html(&account_id, message_id, allow_images, block_lazy_images),
        )
    }

    /// The `image_addresses` of `message_html` without the rest of it, for the command line: the
    /// images on the web in image positions only (img src and srcset, the background attribute,
    /// CSS url() in image properties), as https addresses, each once, trackers left out.
    pub fn message_image_addresses(
        &self,
        account_id: String,
        message_id: i64,
        block_lazy_images: bool,
    ) -> Result<Vec<String>, CoreError> {
        self.shared
            .message_image_addresses(&account_id, message_id, block_lazy_images)
    }

    /// The email's body for a reply or a forward: cleaned HTML that can only style itself, with
    /// the links' real addresses and no style blocks. None when the email has no HTML part.
    pub fn quote_html(
        &self,
        account_id: String,
        message_id: i64,
    ) -> Result<Option<String>, CoreError> {
        self.shared.quote_html(&account_id, message_id)
    }

    /// Downloads an attachment if this device does not have it yet.
    pub fn attachment(
        &self,
        account_id: String,
        message_id: i64,
        attachment_id: i64,
    ) -> Result<Vec<u8>, CoreError> {
        self.run(
            self.shared
                .attachment(&account_id, message_id, attachment_id),
        )
    }

    /// Keyword search in one account, newest first.
    pub fn search(
        &self,
        account_id: String,
        request: SearchRequest,
    ) -> Result<Vec<MessageSummary>, CoreError> {
        self.shared.search(&account_id, &request)
    }

    // Changing mail

    pub fn set_flags(
        &self,
        account_id: String,
        message_id: i64,
        flags: FlagSet,
    ) -> Result<(), CoreError> {
        self.run(self.shared.set_flags(&account_id, message_id, flags))
    }

    pub fn move_message(
        &self,
        account_id: String,
        message_id: i64,
        folder_id: i64,
    ) -> Result<(), CoreError> {
        self.run(self.shared.move_message(&account_id, message_id, folder_id))
    }

    /// Deletes for good over IMAP; over Graph the message goes to Deleted Items first. The apps
    /// call `trash_message` and `delete_forever`, which act the same on every account.
    pub fn delete_message(&self, account_id: String, message_id: i64) -> Result<(), CoreError> {
        self.run(self.shared.delete_message(&account_id, message_id))
    }

    // Sending

    /// Puts a message in the account's Outbox. It goes out on the next run of the Outbox, at
    /// once when syncing is started.
    pub fn send(
        &self,
        account_id: String,
        message: OutgoingMessage,
    ) -> Result<OutboxEntry, CoreError> {
        self.shared.queue(&account_id, message)
    }

    pub fn outbox(&self, account_id: String) -> Result<Vec<OutboxEntry>, CoreError> {
        self.shared.outbox(&account_id)
    }

    /// Sends what is due and files the Sent copies.
    pub fn run_outbox(&self, account_id: String) -> Result<OutboxReport, CoreError> {
        let acc = self.shared.account(&account_id)?;
        self.run(self.shared.run_outbox(&acc))
    }

    /// Queues a failed message again, to go out now.
    pub fn retry_outbox_item(&self, account_id: String, id: i64) -> Result<(), CoreError> {
        self.shared.outbox_retry(&account_id, id)
    }

    pub fn remove_outbox_item(&self, account_id: String, id: i64) -> Result<(), CoreError> {
        self.shared.outbox_remove(&account_id, id)
    }

    // Drafts

    /// Saves a message in the account's Drafts without sending it, and removes the copy of the
    /// last save. The first save leaves `draft_id` and `replaces` out; the next ones pass back
    /// what the last answer said (`draft_id`, and its `message_id` as `replaces`). A draft a
    /// person opens from `drafts` is passed on the same way. The message may lack recipients
    /// and body.
    pub fn draft_save(
        &self,
        account_id: String,
        draft_id: Option<String>,
        replaces: Option<String>,
        message: OutgoingMessage,
    ) -> Result<SavedDraft, CoreError> {
        self.run(
            self.shared
                .draft_save(&account_id, draft_id, replaces, message),
        )
    }

    /// The account's drafts, newest first, as the last sync saw them. When two devices saved
    /// the same draft, the older version is kept and marked.
    pub fn drafts(&self, account_id: String) -> Result<Vec<DraftInfo>, CoreError> {
        self.shared.drafts(&account_id)
    }

    /// Removes the draft with this Message-ID from the server. Call it when a draft is sent or
    /// thrown away.
    pub fn draft_remove(&self, account_id: String, message_id: String) -> Result<(), CoreError> {
        self.run(self.shared.draft_remove(&account_id, &message_id))
    }

    // Settings

    pub fn settings_state(&self) -> SettingsState {
        self.shared.settings_state()
    }

    /// Tries again to start the settings sync on the sync account.
    pub fn setup_settings(&self) -> SettingsSetup {
        self.rt.block_on(self.shared.setup_settings())
    }

    pub fn pull_settings(&self) -> Result<PullResult, CoreError> {
        self.run(self.shared.pull_settings())
    }

    pub fn settings(&self) -> Result<Vec<SettingEntry>, CoreError> {
        self.run(self.shared.settings())
    }

    pub fn setting(&self, key: String) -> Result<Option<String>, CoreError> {
        self.run(self.shared.setting(&key))
    }

    pub fn set_setting(&self, key: String, value: String) -> Result<(), CoreError> {
        self.run(self.shared.set_setting(&key, Some(&value)))
    }

    /// Whether images that load on hover, click or print are blocked (the privacy setting
    /// "Block images that load on hover, click or print"). Off until the person turns it on;
    /// pass it to `message_html`.
    pub fn block_lazy_images_on(&self) -> Result<bool, CoreError> {
        self.run(self.shared.block_lazy_images_on())
    }

    /// Needs the settings sync to be ready, since the choice is shared by every device.
    pub fn set_block_lazy_images(&self, on: bool) -> Result<(), CoreError> {
        self.run(self.shared.set_block_lazy_images(on))
    }

    pub fn remove_setting(&self, key: String) -> Result<(), CoreError> {
        self.run(self.shared.set_setting(&key, None))
    }

    // Devices

    pub fn devices(&self) -> Result<Vec<DeviceInfo>, CoreError> {
        self.run(self.shared.devices())
    }

    /// New device: asks the person's other devices to let it in.
    pub fn request_join(&self) -> Result<(), CoreError> {
        self.run(self.shared.request_join())
    }

    /// New device: the devices that answered, each with the code to type on that device.
    pub fn join_offers(&self) -> Result<Vec<JoinOffer>, CoreError> {
        self.run(self.shared.join_offers())
    }

    /// New device: takes the key from the device whose own screen showed `shown`.
    pub fn finish_join(&self, device_id: String, shown: String) -> Result<(), CoreError> {
        self.run(self.shared.finish_join(&device_id, &shown))
    }

    /// Device with the key: requests waiting for an answer.
    pub fn join_requests(&self) -> Result<Vec<JoinRequest>, CoreError> {
        self.run(self.shared.join_requests())
    }

    /// Device with the key: the requests the last pull saw, without reading the mail server.
    pub fn known_join_requests(&self) -> Result<Vec<JoinRequest>, CoreError> {
        self.run(self.shared.known_join_requests())
    }

    /// Device with the key: lets the new device see this one and its code.
    pub fn offer_join(&self, nonce: String) -> Result<(), CoreError> {
        self.run(self.shared.offer_join(&nonce))
    }

    /// Device with the key: the code to read out and type on the new device, or None until the
    /// new device has answered the offer.
    pub fn join_code(&self, nonce: String) -> Result<Option<String>, CoreError> {
        self.run(self.shared.join_code(&nonce))
    }

    /// Device with the key: `typed` is the code the new device shows.
    pub fn approve_join(&self, nonce: String, typed: String) -> Result<(), CoreError> {
        self.run(self.shared.approve_join(&nonce, &typed))
    }

    pub fn deny_join(&self, nonce: String) -> Result<(), CoreError> {
        self.run(self.shared.deny_join(&nonce))
    }

    /// Gets the settings key from the printed recovery code, with no other device.
    pub fn recover(&self, recovery_code: String) -> Result<(), CoreError> {
        self.run(self.shared.recover(&recovery_code))
    }

    /// Makes a new recovery code and a new key, for when the printed code is lost. `keep` is
    /// every device id the person saw and agreed should stay, as for `remove_device`; a device
    /// without a record in the settings folder is not on that list and loses access.
    pub fn reissue_recovery(&self, keep: Vec<String>) -> Result<String, CoreError> {
        self.run(self.shared.reissue_recovery(&keep))
    }

    /// Ends a device and gives the others a new key; returns the new recovery code. `keep` is
    /// every device id the person saw and agreed should stay. Only devices with a record in the
    /// settings folder can be on it, so one without a record loses access with the removed one.
    pub fn remove_device(&self, device_id: String, keep: Vec<String>) -> Result<String, CoreError> {
        self.run(self.shared.remove_device(&device_id, &keep))
    }

    /// Starts a new key for exactly these devices; returns the new recovery code.
    pub fn keep_only(&self, keep: Vec<String>) -> Result<String, CoreError> {
        self.run(self.shared.keep_only(&keep))
    }

    /// Tells the other devices how to reach this one: a local network address and a relay group.
    pub fn set_reach(
        &self,
        address: Option<String>,
        relay_group: Option<String>,
    ) -> Result<(), CoreError> {
        self.run(self.shared.set_reach(address, relay_group))
    }

    /// For a device with neither another device nor the recovery code: what a new key would
    /// cost the other devices. Show it before `start_new_key`.
    pub fn new_key_warning(&self) -> Result<NewKeyWarning, CoreError> {
        self.run(self.shared.new_key_warning())
    }

    /// Starts a new key with nothing from the folder; returns its recovery code.
    pub fn start_new_key(&self) -> Result<String, CoreError> {
        self.run(self.shared.start_new_key())
    }

    // Scheduled work

    /// Chooses the computer that does scheduled work, or none.
    pub fn set_main_computer(&self, device_id: Option<String>) -> Result<(), CoreError> {
        self.run(self.shared.set_main_computer(device_id.as_deref()))
    }

    pub fn main_computer(&self) -> Result<Option<String>, CoreError> {
        self.run(self.shared.main_computer())
    }

    /// Claims or renews the lease; true when this device may do scheduled work now. Another
    /// device takes over only after the main computer has been silent for 10 minutes.
    pub fn hold_lease(&self) -> Result<bool, CoreError> {
        self.run(self.shared.hold_lease())
    }

    pub fn drop_lease(&self) -> Result<(), CoreError> {
        self.run(self.shared.drop_lease())
    }

    pub fn lease_holder(&self) -> Result<Option<String>, CoreError> {
        self.run(self.shared.lease_holder())
    }
}
