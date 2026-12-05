//! What the person does to a message or a folder: move, archive, trash, delete for good, and
//! the folder and label edits. Each move leaves an entry in the Undo list under the kind
//! "action", which wraps the entry `lazymail-rules` already knows how to put back.

mod facade;
mod types;

use std::collections::HashSet;
use std::sync::Mutex;

use lazymail_accounts::MailAccess;
use lazymail_imap::{Connection, SETTINGS_FOLDER};
use lazymail_rules::{
    revert, GmailMoveUndo, GraphMoveUndo, GraphOps, ImapOps, LabelUndo, MailOps, Reverted,
    INBOX_LABEL, LABEL, LABEL_RESTORE, UNDO_GMAIL_MOVE, UNDO_GRAPH_MOVE, UNDO_IMAP_MOVE,
};
use lazymail_store::{Folder, Store, UndoEntry};
use serde::{Deserialize, Serialize};

use crate::error::{invalid, not_found, CoreError, Result};
use crate::onserver::on_server;
use crate::organize::UndoResult;
use crate::shared::{AccountRt, Shared};
use crate::types::{MailView, ViewInfo};
use crate::views::is_gmail;

pub use types::*;

pub(crate) const KIND: &str = "action";

/// An undo entry that only has labels left to put back.
const UNDO_LABELS: &str = "labels";

#[derive(Serialize, Deserialize)]
struct Entry {
    what: ActionKind,
    message_id: i64,
    /// The kind and payload of the entry that puts the change back.
    kind: String,
    payload: serde_json::Value,
    /// Gmail takes every label off a message in Trash; these go back on with it.
    #[serde(default)]
    labels: Vec<String>,
    /// Further moves put back with this one: the rest of a sender archive.
    #[serde(default)]
    more: Vec<Part>,
}

#[derive(Serialize, Deserialize)]
struct Part {
    kind: String,
    payload: serde_json::Value,
}

/// What a folder call works on: a folder of the store, or a Gmail label, which exists only on
/// messages.
enum Target {
    Folder(Folder),
    Label(String),
}

/// Whether `new` is a folder inside `old`.
fn is_inside(old: &str, new: &str, sep: &str) -> bool {
    new.strip_prefix(old)
        .is_some_and(|rest| rest.starts_with(sep))
}

impl Target {
    fn name(&self) -> &str {
        match self {
            Target::Folder(f) => &f.name,
            Target::Label(l) => l,
        }
    }

    fn folder_id(&self) -> Option<i64> {
        match self {
            Target::Folder(f) => Some(f.id),
            Target::Label(_) => None,
        }
    }
}

#[cfg_attr(feature = "dev-fixture", allow(dead_code))]
fn no_server() -> CoreError {
    CoreError::Unsupported {
        detail: "this account has no mail server".into(),
    }
}

/// The demo account has no server, so its folders are made in the store, through the same
/// mailbox the organizer uses on it.
#[cfg(feature = "dev-fixture")]
async fn demo_folder(acc: &AccountRt, name: &str) -> Result<i64> {
    use lazymail_organize::Mailbox;
    crate::fixture::LocalMailbox { store: &acc.store }
        .ensure_folder(name)
        .await
        .map_err(|e| invalid(e.to_string()))
}

fn role_folder(acc: &AccountRt, role: &str) -> Result<Option<Folder>> {
    Ok(acc.store.lock().unwrap().role_folder(role)?)
}

/// Marks a top-level folder called Archive as the archive, when the store has one without the role.
fn adopt_archive(store: &Store) -> Result<Option<i64>> {
    let found = store
        .folders()?
        .into_iter()
        .find(|f| f.name == "Archive" && f.role.is_none() && f.remote_id.is_some());
    match found {
        Some(f) => {
            let remote = f.remote_id.expect("checked above");
            Ok(Some(
                store
                    .upsert_remote_folder(&remote, &f.name, Some("archive"))?
                    .id,
            ))
        }
        None => Ok(None),
    }
}

/// The server's refusal to make a folder that is already there ([NONEXISTENT] is the opposite).
fn is_already_exists(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("[alreadyexists]") || t.contains("already exist")
}
async fn on_imap<T>(
    acc: &AccountRt,
    work: impl AsyncFnOnce(&mut Connection) -> lazymail_imap::Result<T>,
) -> Result<T> {
    let imap = acc.imap().ok_or_else(|| invalid("no mail server"))?;
    let mut conn = imap.connect().await?;
    let out = work(&mut conn).await;
    conn.logout().await;
    Ok(out?)
}

fn check_name(name: &str) -> Result<()> {
    if name.is_empty() || name != name.trim() || name.chars().any(char::is_control) {
        return Err(invalid("that is not a folder name"));
    }
    if name.eq_ignore_ascii_case(SETTINGS_FOLDER) {
        return Err(invalid("that name is kept for Alazy's own settings"));
    }
    Ok(())
}

/// The device sync keeps its messages in the Alazy folder, which syncs like any other mail; the
/// person's own actions must never move, delete or relabel one.
pub(crate) fn refuse_settings(store: &Mutex<Store>, message_id: i64) -> Result<()> {
    let s = store.lock().unwrap();
    let Some(m) = s.message(message_id)? else {
        return Ok(());
    };
    let ours = m
        .message_id
        .as_deref()
        .is_some_and(|i| i.trim().trim_end_matches('>').ends_with("@alazy.invalid"));
    let kept_there = m.labels.iter().any(|l| l == SETTINGS_FOLDER)
        || s.folder(m.folder_id)?
            .is_some_and(|f| f.name == SETTINGS_FOLDER);
    if ours && kept_there {
        return Err(invalid("that message holds Alazy's own settings"));
    }
    Ok(())
}

fn graph_move(message_id: i64, from_folder: i64, to_folder: i64) -> serde_json::Value {
    serde_json::to_value(GraphMoveUndo {
        message_id,
        from_folder,
        to_folder,
    })
    .expect("plain data serializes")
}

impl Shared {
    /// A move the person made, on any kind of account, with its Undo entry.
    pub(crate) async fn move_with_undo(
        &self,
        account_id: &str,
        message_id: i64,
        folder_id: i64,
        what: ActionKind,
    ) -> Result<()> {
        let acc = self.account(account_id)?;
        refuse_settings(&acc.store, message_id)?;
        let (from, to) = {
            let s = acc.store.lock().unwrap();
            let to = s.folder(folder_id)?.ok_or_else(|| not_found("folder"))?;
            let from = s.message(message_id)?.ok_or_else(|| not_found("message"))?;
            (from, to)
        };
        if to.name.eq_ignore_ascii_case(SETTINGS_FOLDER) {
            return Err(invalid("that folder is kept for Alazy's own settings"));
        }
        if from.folder_id == folder_id {
            return Err(invalid("the message is in that folder already"));
        }
        let labels = if matches!(to.role.as_deref(), Some("trash" | "junk")) && is_gmail(&acc) {
            from.labels
                .iter()
                .filter(|l| *l == INBOX_LABEL || !l.starts_with('\\'))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let (kind, payload) = match acc.mode() {
            MailAccess::Imap => {
                let (_, undo) = on_imap(&acc, async |c| {
                    c.move_unrecorded(&acc.store, message_id, folder_id).await
                })
                .await?;
                (
                    UNDO_IMAP_MOVE,
                    serde_json::to_value(undo).expect("plain data serializes"),
                )
            }
            MailAccess::Graph => {
                let store = self.open_store(&acc)?;
                self.graph_call(&acc, acc.graph.move_message(&store, message_id, folder_id))
                    .await?;
                (
                    UNDO_GRAPH_MOVE,
                    graph_move(message_id, from.folder_id, folder_id),
                )
            }
            MailAccess::None => {
                acc.store
                    .lock()
                    .unwrap()
                    .move_message(message_id, folder_id, None)?;
                (
                    UNDO_GRAPH_MOVE,
                    graph_move(message_id, from.folder_id, folder_id),
                )
            }
        };
        self.push_action(&acc, what, message_id, kind, payload, labels)
    }

    fn push_action(
        &self,
        acc: &AccountRt,
        what: ActionKind,
        message_id: i64,
        kind: &str,
        payload: serde_json::Value,
        labels: Vec<String>,
    ) -> Result<()> {
        let entry = Entry {
            what,
            message_id,
            kind: kind.to_string(),
            payload,
            labels,
            more: Vec::new(),
        };
        acc.store.lock().unwrap().push_undo(
            KIND,
            &serde_json::to_vec(&entry).expect("plain data serializes"),
            self.now(),
        )?;
        Ok(())
    }

    /// The payload of one entry for a whole sender archive, made of the move entries that each
    /// message got. `parts` are (message id, kind, payload) and must not be empty.
    pub(crate) fn sender_archive_entry(
        mut parts: Vec<(i64, String, serde_json::Value)>,
    ) -> Vec<u8> {
        let (message_id, kind, payload) = parts.remove(0);
        let entry = Entry {
            what: ActionKind::ArchiveSender,
            message_id,
            kind,
            payload,
            labels: Vec::new(),
            more: parts
                .into_iter()
                .map(|(_, kind, payload)| Part { kind, payload })
                .collect(),
        };
        serde_json::to_vec(&entry).expect("plain data serializes")
    }

    pub(crate) async fn trash_message(&self, account_id: &str, message_id: i64) -> Result<()> {
        let acc = self.account(account_id)?;
        let trash = role_folder(&acc, "trash")?.ok_or_else(|| not_found("the Trash folder"))?;
        self.move_with_undo(account_id, message_id, trash.id, ActionKind::Trash)
            .await
    }

    pub(crate) async fn archive_message(&self, account_id: &str, message_id: i64) -> Result<()> {
        let acc = self.account(account_id)?;
        refuse_settings(&acc.store, message_id)?;
        if acc.mode() == MailAccess::Imap && is_gmail(&acc) {
            let m = acc
                .store
                .lock()
                .unwrap()
                .message(message_id)?
                .ok_or_else(|| not_found("message"))?;
            if !m.labels.iter().any(|l| l == INBOX_LABEL) {
                return Err(invalid("the message is not in the Inbox"));
            }
            on_imap(&acc, async |c| {
                c.set_gmail_labels(&acc.store, message_id, &[], &[INBOX_LABEL.to_string()])
                    .await
            })
            .await?;
            let undo = GmailMoveUndo {
                message_id,
                label: None,
            };
            return self.push_action(
                &acc,
                ActionKind::Archive,
                message_id,
                UNDO_GMAIL_MOVE,
                serde_json::to_value(undo).expect("plain data serializes"),
                Vec::new(),
            );
        }
        let archive = self.archive_folder(&acc).await?;
        self.move_with_undo(account_id, message_id, archive, ActionKind::Archive)
            .await
    }

    /// The account's Archive folder, made when it has none.
    async fn archive_folder(&self, acc: &AccountRt) -> Result<i64> {
        if let Some(f) = role_folder(acc, "archive")? {
            return Ok(f.id);
        }
        const NAME: &str = "Archive";
        match acc.mode() {
            MailAccess::Imap => {
                let made = on_imap(acc, async |c| {
                    match c.make_folder(&acc.store, NAME).await {
                        // Made on another device since the last sync.
                        Err(lazymail_imap::Error::Refused(t)) if is_already_exists(&t) => Ok(Some(
                            acc.store
                                .lock()
                                .unwrap()
                                .upsert_folder(NAME, Some("archive"))?,
                        )),
                        other => other,
                    }
                })
                .await?;
                made.map(|f| f.id)
                    .ok_or_else(|| invalid("this account has no Archive folder"))
            }
            MailAccess::Graph => {
                let store = self.open_store(acc)?;
                // A folder called Archive made by hand or on another device has no role yet.
                if let Some(id) = adopt_archive(&store)? {
                    return Ok(id);
                }
                let made = self
                    .graph_call(acc, async {
                        match acc.graph.create_folder(&store, NAME).await {
                            // Made elsewhere since the last folder sync.
                            Err(lazymail_graph::Error::Api { status: 409, .. }) => {
                                acc.graph.sync_folders(&store).await?;
                                Ok(None)
                            }
                            r => r.map(Some),
                        }
                    })
                    .await?;
                match made {
                    Some(id) => {
                        let remote = store
                            .folder(id)?
                            .and_then(|f| f.remote_id)
                            .ok_or_else(|| not_found("folder"))?;
                        Ok(store
                            .upsert_remote_folder(&remote, NAME, Some("archive"))?
                            .id)
                    }
                    None => adopt_archive(&store)?
                        .ok_or_else(|| invalid("this account has no Archive folder")),
                }
            }
            #[cfg(feature = "dev-fixture")]
            MailAccess::None => demo_folder(acc, NAME).await,
            #[cfg(not(feature = "dev-fixture"))]
            MailAccess::None => Err(no_server()),
        }
    }

    pub(crate) async fn delete_forever(&self, account_id: &str, message_id: i64) -> Result<()> {
        let acc = self.account(account_id)?;
        refuse_settings(&acc.store, message_id)?;
        match acc.mode() {
            MailAccess::Imap => {
                let trash = role_folder(&acc, "trash")?.map(|t| t.id);
                on_imap(&acc, async |c| {
                    c.delete_forever(&acc.store, message_id, trash).await
                })
                .await
            }
            MailAccess::Graph => {
                let store = self.open_store(&acc)?;
                self.graph_call(&acc, acc.graph.delete_forever(&store, message_id))
                    .await
            }
            MailAccess::None => Ok(acc.store.lock().unwrap().delete_message(message_id)?),
        }
    }

    pub(crate) async fn edit_label(
        &self,
        account_id: &str,
        message_id: i64,
        label: &str,
        on: bool,
    ) -> Result<()> {
        if label.is_empty()
            || label.starts_with('\\')
            || label.eq_ignore_ascii_case(SETTINGS_FOLDER)
        {
            return Err(invalid("that is not a label the person can edit"));
        }
        let acc = self.account(account_id)?;
        refuse_settings(&acc.store, message_id)?;
        let had = acc.store.lock().unwrap().labels(message_id)?;
        #[cfg(feature = "dev-fixture")]
        let done = if acc.mode() == MailAccess::None
            && acc.store.lock().unwrap().message(message_id)?.is_some()
        {
            let mut ops = crate::fixture::LocalOps { store: &acc.store };
            ops.set_label(message_id, label, on).await
        } else {
            on_server!(self, acc, ImapOps, GraphOps, |ops| ops
                .set_label(message_id, label, on)
                .await)
        };
        #[cfg(not(feature = "dev-fixture"))]
        let done = on_server!(self, acc, ImapOps, GraphOps, |ops| ops
            .set_label(message_id, label, on)
            .await);
        done.map_err(|e| self.rules_error(e))?;
        if had.iter().any(|l| l == label) != on {
            let undo = serde_json::to_value(LabelUndo {
                rule: String::new(),
                message_id,
                label: label.to_string(),
            })
            .expect("plain data serializes");
            let (what, kind) = if on {
                (ActionKind::LabelAdd, LABEL)
            } else {
                (ActionKind::LabelRemove, LABEL_RESTORE)
            };
            self.push_action(&acc, what, message_id, kind, undo, Vec::new())?;
        }
        Ok(())
    }

    // Folders

    fn target(&self, acc: &AccountRt, view: &MailView) -> Result<Target> {
        let target = match view {
            MailView::Inbox => return Err(invalid("the Inbox cannot be changed")),
            MailView::Folder { id } => {
                let f = acc
                    .store
                    .lock()
                    .unwrap()
                    .folder(*id)?
                    .ok_or_else(|| not_found("folder"))?;
                // Only the folder that holds a role is special; a nested "Clients/Archive" is the
                // person's own.
                let special = match f.role.as_deref() {
                    Some(role) => role_folder(acc, role)?.is_some_and(|r| r.id == f.id),
                    None => false,
                };
                if special {
                    return Err(invalid("a special folder cannot be renamed or deleted"));
                }
                Target::Folder(f)
            }
            MailView::Label { name } => {
                if !is_gmail(acc) || name.starts_with('\\') {
                    return Err(invalid("that is not a label the person can edit"));
                }
                Target::Label(name.clone())
            }
        };
        if target.name().eq_ignore_ascii_case(SETTINGS_FOLDER) {
            return Err(invalid("that folder holds Alazy's own settings"));
        }
        Ok(target)
    }

    pub(crate) async fn create_folder(&self, account_id: &str, name: &str) -> Result<ViewInfo> {
        check_name(name)?;
        let acc = self.account(account_id)?;
        let (view, role) = match acc.mode() {
            MailAccess::Imap => {
                let made = on_imap(&acc, async |c| c.make_folder(&acc.store, name).await).await?;
                match made {
                    Some(f) => (MailView::Folder { id: f.id }, f.role),
                    None => (
                        MailView::Label {
                            name: name.to_string(),
                        },
                        None,
                    ),
                }
            }
            MailAccess::Graph => {
                let store = self.open_store(&acc)?;
                let id = self
                    .graph_call(&acc, acc.graph.create_folder(&store, name))
                    .await?;
                (MailView::Folder { id }, None)
            }
            #[cfg(feature = "dev-fixture")]
            MailAccess::None => {
                let taken = acc.store.lock().unwrap().folders()?;
                if taken.iter().any(|f| f.name.eq_ignore_ascii_case(name)) {
                    return Err(invalid("that folder exists already"));
                }
                (
                    MailView::Folder {
                        id: demo_folder(&acc, name).await?,
                    },
                    None,
                )
            }
            #[cfg(not(feature = "dev-fixture"))]
            MailAccess::None => return Err(no_server()),
        };
        Ok(ViewInfo {
            view,
            name: name.to_string(),
            role,
            unread: 0,
            total: 0,
            delimiter: None,
        })
    }

    pub(crate) async fn rename_folder(
        &self,
        account_id: &str,
        view: &MailView,
        name: &str,
    ) -> Result<()> {
        check_name(name)?;
        let acc = self.account(account_id)?;
        let target = self.target(&acc, view)?;
        let old = target.name();
        let sep = self.nest_sep(&acc, &target)?;
        if is_inside(old, name, &sep) {
            return Err(invalid("a folder cannot be moved inside itself"));
        }
        match (acc.mode(), &target) {
            (MailAccess::Imap, t) => {
                on_imap(&acc, async |c| {
                    c.rename_folder(&acc.store, t.folder_id(), t.name(), name)
                        .await
                })
                .await
            }
            (MailAccess::Graph, Target::Folder(f)) => {
                // Moving a folder under another parent is not built for Graph.
                if name.rsplit_once('/').map(|p| p.0) != old.rsplit_once('/').map(|p| p.0) {
                    return Err(invalid("a folder cannot change its parent yet"));
                }
                let store = self.open_store(&acc)?;
                self.graph_call(&acc, acc.graph.rename_folder(&store, f.id, name))
                    .await
            }
            #[cfg(feature = "dev-fixture")]
            (MailAccess::None, Target::Folder(f)) => {
                Ok(acc
                    .store
                    .lock()
                    .unwrap()
                    .rename_folder(f.id, name, Some("/"))?)
            }
            _ => Err(invalid("this account cannot rename that")),
        }
    }

    /// An IMAP folder nests by the delimiter its listing gave; Gmail and Graph use '/'.
    fn nest_sep(&self, acc: &AccountRt, target: &Target) -> Result<String> {
        Ok(match target {
            Target::Folder(f) if acc.mode() == MailAccess::Imap => acc
                .store
                .lock()
                .unwrap()
                .folder_delimiter(f.id)?
                .unwrap_or_else(|| "/".into()),
            _ => "/".into(),
        })
    }

    /// Deletes the folder when the server holds no more than `seen`, what the person was shown.
    /// Without `seen`, or when the server holds more, nothing is deleted and what it holds is
    /// returned.
    pub(crate) async fn delete_folder(
        &self,
        account_id: &str,
        view: &MailView,
        seen: Option<FolderHolds>,
    ) -> Result<Option<FolderHolds>> {
        let acc = self.account(account_id)?;
        let target = self.target(&acc, view)?;
        if let Target::Folder(f) = &target {
            // Deleting a folder takes the ones inside it along, and a role must not go that way.
            let sep = self.nest_sep(&acc, &target)?;
            let folders = acc.store.lock().unwrap().folders()?;
            if let Some(held) = folders
                .iter()
                .find(|g| g.role.is_some() && is_inside(&f.name, &g.name, &sep))
            {
                return Err(invalid(format!(
                    "{} holds {}, which has to stay; move it out first",
                    f.name, held.name
                )));
            }
        }
        let _job = self.begin_job(&acc.id)?;
        // The question is asked about what the server holds, which the store may not have
        // downloaded yet, so the count and the delete share one connection.
        let ok = |h: FolderHolds| {
            seen.is_some_and(|s| h.messages <= s.messages && h.folders <= s.folders)
        };
        match (acc.mode(), &target) {
            (MailAccess::Imap, t) => {
                on_imap(&acc, async |c| {
                    let (messages, folders) = match t {
                        Target::Folder(_) => c.holds_inside(t.name()).await?,
                        Target::Label(_) => (c.message_count(t.name()).await?, 0),
                    };
                    let held = FolderHolds { messages, folders };
                    if held != FolderHolds::default() && !ok(held) {
                        return Ok(Some(held));
                    }
                    c.delete_folder(&acc.store, t.folder_id(), t.name()).await?;
                    Ok(None)
                })
                .await
            }
            (MailAccess::Graph, Target::Folder(f)) => {
                let store = self.open_store(&acc)?;
                // Graph deletes the folders inside along with it, so their mail is counted too.
                let (messages, folders) = self
                    .graph_call(&acc, acc.graph.folder_counts(&store, f.id))
                    .await?;
                let held = FolderHolds { messages, folders };
                if held != FolderHolds::default() && !ok(held) {
                    return Ok(Some(held));
                }
                self.graph_call(&acc, acc.graph.delete_folder(&store, f.id))
                    .await?;
                Ok(None)
            }
            #[cfg(feature = "dev-fixture")]
            (MailAccess::None, Target::Folder(f)) => {
                let store = acc.store.lock().unwrap();
                let held = FolderHolds {
                    messages: store.folder_message_ids(f.id)?.len() as u32,
                    folders: 0,
                };
                if held.messages > 0 && !ok(held) {
                    return Ok(Some(held));
                }
                store.remove_folder(f.id)?;
                Ok(None)
            }
            _ => Err(invalid("this account cannot delete that")),
        }
    }

    pub(crate) async fn empty_folder(
        &self,
        account_id: &str,
        folder_id: i64,
        confirm: bool,
    ) -> Result<u32> {
        let acc = self.account(account_id)?;
        let folder = acc
            .store
            .lock()
            .unwrap()
            .folder(folder_id)?
            .ok_or_else(|| not_found("folder"))?;
        if !matches!(folder.role.as_deref(), Some("trash" | "junk")) {
            return Err(invalid("only the Trash and Junk folders can be emptied"));
        }
        let _job = self.begin_job(&acc.id)?;
        // Counted on the server, as in `delete_folder`; Err carries the count that was refused.
        let done: std::result::Result<usize, u32> = match acc.mode() {
            MailAccess::Imap => {
                on_imap(&acc, async |c| {
                    c.empty_folder(&acc.store, folder_id, confirm).await
                })
                .await?
            }
            MailAccess::Graph => {
                let store = self.open_store(&acc)?;
                let held = self
                    .graph_call(&acc, acc.graph.folder_total(&store, folder_id))
                    .await?;
                if held > 0 && !confirm {
                    Err(held)
                } else {
                    Ok(self
                        .graph_call(&acc, acc.graph.empty_folder(&store, folder_id))
                        .await?)
                }
            }
            MailAccess::None => {
                let s = acc.store.lock().unwrap();
                let ids = s.folder_message_ids(folder_id)?;
                if !ids.is_empty() && !confirm {
                    Err(ids.len() as u32)
                } else {
                    for id in &ids {
                        s.delete_message(*id)?;
                    }
                    Ok(ids.len())
                }
            }
        };
        match done {
            Ok(gone) => Ok(gone as u32),
            Err(held) => Err(invalid(format!(
                "the folder holds {held} messages; confirm to delete them for good"
            ))),
        }
    }

    // Undo

    pub(crate) fn action_undo_rows(&self, account_id: &str) -> Result<Vec<ActionUndoRow>> {
        let acc = self.account(account_id)?;
        let entries = acc.store.lock().unwrap().undo_entries(self.now())?;
        Ok(entries
            .into_iter()
            .filter(|e| e.kind == KIND)
            .filter_map(|e| {
                let a: Entry = serde_json::from_slice(&e.payload).ok()?;
                Some(ActionUndoRow {
                    entry_id: e.id,
                    action: a.what,
                    message_id: a.message_id,
                    count: 1 + a.more.len() as u32,
                    created: e.created,
                    expires: e.expires,
                })
            })
            .collect())
    }

    pub(crate) fn action_undo_rows_in_folder(
        &self,
        account_id: &str,
        folder_id: i64,
    ) -> Result<Vec<ActionUndoRow>> {
        let here: HashSet<i64> = self
            .account(account_id)?
            .store
            .lock()
            .unwrap()
            .folder_message_ids(folder_id)?
            .into_iter()
            .collect();
        let mut rows = self.action_undo_rows(account_id)?;
        rows.retain(|r| here.contains(&r.message_id));
        Ok(rows)
    }

    pub(crate) async fn undo_last(&self, account_id: &str) -> Result<Option<UndoResult>> {
        let latest = self.action_undo_rows(account_id)?.into_iter().next();
        let Some(row) = latest else {
            return Ok(None);
        };
        self.action_undo(account_id, row.entry_id).await.map(Some)
    }

    pub(crate) async fn action_undo(&self, account_id: &str, entry_id: i64) -> Result<UndoResult> {
        let acc = self.account(account_id)?;
        let _job = self.begin_job(&acc.id)?;
        let now = self.now();
        let outer = acc
            .store
            .lock()
            .unwrap()
            .undo_entry(entry_id, now)?
            .filter(|e| e.kind == KIND)
            .ok_or_else(|| not_found("undo entry"))?;
        let action: Entry =
            serde_json::from_slice(&outer.payload).map_err(|e| CoreError::Storage {
                detail: e.to_string(),
            })?;
        let inner = UndoEntry {
            id: outer.id,
            kind: action.kind.clone(),
            payload: serde_json::to_vec(&action.payload).expect("plain data serializes"),
            created: outer.created,
            expires: outer.expires,
        };
        let done = match acc.mode() {
            MailAccess::None if inner.kind == UNDO_GRAPH_MOVE => {
                local_revert(&acc.store, &inner, &action.more, now)
            }
            #[cfg(feature = "dev-fixture")]
            MailAccess::None => {
                let mut ops = crate::fixture::LocalOps { store: &acc.store };
                revert_action(&acc.store, &mut ops, &inner, &action, now).await
            }
            _ => {
                on_server!(self, acc, ImapOps, GraphOps, |ops| revert_action(
                    &acc.store, &mut ops, &inner, &action, now
                )
                .await)
            }
        };
        Ok(match done.map_err(|e| self.rules_error(e))? {
            Reverted::Restored => UndoResult::Restored,
            Reverted::Skipped(reason) => UndoResult::Skipped {
                reason: reason.to_string(),
            },
            Reverted::NotMine => return Err(invalid("not an undo entry of an action")),
        })
    }
}

/// Puts the change back, and then the labels that Trash took off. When a label cannot be put
/// back the message is already home, so what is left is kept as an entry with the old expiry
/// to try again.
async fn revert_action<O: MailOps>(
    store: &Mutex<Store>,
    ops: &mut O,
    entry: &UndoEntry,
    action: &Entry,
    now: i64,
) -> lazymail_rules::Result<Reverted> {
    let labels_only = entry.kind == UNDO_LABELS;
    if labels_only && store.lock().unwrap().message(action.message_id)?.is_none() {
        store.lock().unwrap().take_undo(entry.id, now)?;
        return Ok(Reverted::Skipped("the message is gone"));
    }
    let mut done = Reverted::Restored;
    if !labels_only {
        // Every part is tried whatever happened to the ones before it. A part that fails
        // outright leaves the parts from there on as an entry with the old expiry.
        let parts = std::iter::once((entry.kind.clone(), entry.payload.clone())).chain(
            action.more.iter().map(|p| {
                (
                    p.kind.clone(),
                    serde_json::to_vec(&p.payload).expect("plain data serializes"),
                )
            }),
        );
        let mut first_restored = false;
        for (n, (kind, payload)) in parts.enumerate() {
            // Only the first part takes the entry off the list. The id may be reused by a newer
            // entry by then, which later parts must not delete; 0 is never a row.
            let inner = UndoEntry {
                id: if n == 0 { entry.id } else { 0 },
                kind,
                payload,
                created: entry.created,
                expires: entry.expires,
            };
            match revert(store, ops, &inner, now).await {
                Ok(Reverted::Restored) => {}
                Ok(Reverted::Skipped(reason)) => {
                    done = Reverted::Skipped(if action.more.is_empty() {
                        reason
                    } else {
                        "some of the messages were moved since"
                    });
                }
                Ok(Reverted::NotMine) => {
                    if n > 0 {
                        keep_rest(store, entry, action, n)?;
                    }
                    return Ok(Reverted::NotMine);
                }
                Err(e) => {
                    // The first part failing keeps the entry on the list as it is.
                    if n > 0 {
                        keep_rest(store, entry, action, n)?;
                    }
                    return Err(e);
                }
            }
            if n == 0 {
                first_restored = done == Reverted::Restored;
            }
        }
        if !first_restored {
            return Ok(done);
        }
    }
    for label in &action.labels {
        let put = if label == INBOX_LABEL {
            ops.return_to_inbox(action.message_id, None).await
        } else {
            ops.set_label(action.message_id, label, true).await
        };
        if let Err(e) = put {
            if !labels_only {
                let again = Entry {
                    what: action.what,
                    message_id: action.message_id,
                    kind: UNDO_LABELS.to_string(),
                    payload: serde_json::Value::Null,
                    labels: action.labels.clone(),
                    more: Vec::new(),
                };
                let bytes = serde_json::to_vec(&again).expect("plain data serializes");
                store
                    .lock()
                    .unwrap()
                    .push_undo_at(KIND, &bytes, entry.created, entry.expires)?;
            }
            return Err(e);
        }
    }
    if labels_only {
        store.lock().unwrap().take_undo(entry.id, now)?;
    }
    Ok(done)
}

/// Puts the parts of a sender archive from `from` on, which were not tried or failed, back on
/// the list as an entry of their own, with the old expiry.
fn keep_rest(
    store: &Mutex<Store>,
    entry: &UndoEntry,
    action: &Entry,
    from: usize,
) -> lazymail_rules::Result<()> {
    let mut rest = action.more[from - 1..].iter();
    let Some(head) = rest.next() else {
        return Ok(());
    };
    let again = Entry {
        what: action.what,
        message_id: action.message_id,
        kind: head.kind.clone(),
        payload: head.payload.clone(),
        labels: Vec::new(),
        more: rest
            .map(|p| Part {
                kind: p.kind.clone(),
                payload: p.payload.clone(),
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&again).expect("plain data serializes");
    store
        .lock()
        .unwrap()
        .push_undo_at(KIND, &bytes, entry.created, entry.expires)?;
    Ok(())
}

/// Undo for an account that has no mail server: the store is all there is to put back.
fn local_revert(
    store: &Mutex<Store>,
    entry: &UndoEntry,
    more: &[Part],
    now: i64,
) -> lazymail_rules::Result<Reverted> {
    let s = store.lock().unwrap();
    let mut outcome = Reverted::Restored;
    let payloads = std::iter::once(entry.payload.clone()).chain(
        more.iter()
            .map(|p| serde_json::to_vec(&p.payload).expect("plain data serializes")),
    );
    for payload in payloads {
        let e: GraphMoveUndo = serde_json::from_slice(&payload)?;
        match s.message(e.message_id)? {
            None => outcome = Reverted::Skipped("the message is gone"),
            Some(m) if m.folder_id != e.to_folder => {
                outcome = Reverted::Skipped("the message was moved since")
            }
            Some(_) => s.move_message(e.message_id, e.from_folder, None)?,
        }
    }
    s.take_undo(entry.id, now)?;
    Ok(outcome)
}

#[cfg(test)]
mod tests;
