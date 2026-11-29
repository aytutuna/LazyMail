use std::sync::Mutex;

use lazymail_accounts::TokenSource;
use lazymail_graph::Graph;
use lazymail_imap::Connection;
use lazymail_store::{Flags, Store};
use lazymail_sync::{Folder, Replica};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// A draft that Alazy saved, with what it takes to tell later whether it is still the draft that
/// was saved. The fields added after the first version are empty in older entries, which then
/// never match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftRef {
    Imap {
        folder: String,
        message_id: String,
        /// The saved message's size in bytes.
        #[serde(default)]
        size: usize,
    },
    Graph {
        id: String,
        #[serde(default)]
        modified: String,
        #[serde(default)]
        parent: String,
    },
}

/// What became of a draft when its Undo came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftFate {
    /// Moved to the Trash.
    Trashed,
    Gone,
    /// Edited, sent or filed since: left alone.
    Changed,
}

/// What rules, archiving and Undo do to an account's mail. A method that moves a message
/// leaves its own entry in the Undo list, under a kind of this crate.
// Only used through generics, and the futures never leave the thread that runs them.
#[allow(async_fn_in_trait)]
pub trait MailOps {
    async fn set_flags(&mut self, message_id: i64, flags: Flags) -> Result<()>;
    async fn move_to(&mut self, message_id: i64, folder_id: i64, now: i64) -> Result<()>;
    /// A move that undoes one, leaving no entry: Undo does not make Undo entries.
    async fn move_back(&mut self, message_id: i64, folder_id: i64) -> Result<()>;
    /// A label is a Gmail label, an IMAP keyword or an Outlook category, as the account has them.
    async fn set_label(&mut self, message_id: i64, label: &str, on: bool) -> Result<()>;
    /// Saves the finished message in the account's Drafts without sending it. A message with
    /// this Message-ID that is there already counts as saved.
    async fn save_draft(&mut self, raw: &[u8], message_id: &str) -> Result<DraftRef>;
    /// Moves the draft to the Trash when it is still as it was saved; otherwise leaves it.
    async fn trash_draft(&mut self, draft: &DraftRef) -> Result<DraftFate>;
    /// Gmail files mail by label: takes the message out of the Inbox and puts `to` on it, and
    /// leaves an Undo entry. Other accounts refuse.
    async fn leave_inbox(&mut self, message_id: i64, to: Option<&str>, now: i64) -> Result<()>;
    /// What `leave_inbox` did, the other way, without an entry of its own.
    async fn return_to_inbox(&mut self, message_id: i64, from: Option<&str>) -> Result<()>;
}

/// Whether this device may do scheduled work now.
#[allow(async_fn_in_trait)]
pub trait Lease {
    async fn held(&mut self) -> Result<bool>;
}

/// A synced setting, for what has to be known to every device.
#[allow(async_fn_in_trait)]
pub trait Journal {
    async fn read(&mut self, key: &str) -> Result<Option<String>>;
    async fn write(&mut self, key: &str, value: &str) -> Result<()>;
}

/// The lease from the settings folder. A main computer keeps it while it is awake; another
/// device gets it only after the main one has been silent for ten minutes, and gives it back
/// when the main computer writes its own.
impl<F: Folder> Lease for Replica<F> {
    async fn held(&mut self) -> Result<bool> {
        Ok(self.hold_lease().await?)
    }
}

impl<F: Folder> Journal for Replica<F> {
    async fn read(&mut self, key: &str) -> Result<Option<String>> {
        self.pull().await?;
        Ok(self.get(key).map(str::to_string))
    }

    async fn write(&mut self, key: &str, value: &str) -> Result<()> {
        Ok(self.set(key, value).await?)
    }
}

/// An IMAP account, over a connection the caller opened.
pub struct ImapOps<'a> {
    pub conn: &'a mut Connection,
    pub store: &'a Mutex<Store>,
}

impl MailOps for ImapOps<'_> {
    async fn set_flags(&mut self, message_id: i64, flags: Flags) -> Result<()> {
        Ok(self.conn.set_flags(self.store, message_id, flags).await?)
    }

    async fn move_to(&mut self, message_id: i64, folder_id: i64, now: i64) -> Result<()> {
        let (_, undo) = self
            .conn
            .move_unrecorded(self.store, message_id, folder_id)
            .await?;
        let payload = serde_json::to_vec(&undo)?;
        self.store
            .lock()
            .unwrap()
            .push_undo(UNDO_IMAP_MOVE, &payload, now)?;
        Ok(())
    }

    async fn move_back(&mut self, message_id: i64, folder_id: i64) -> Result<()> {
        self.conn
            .move_unrecorded(self.store, message_id, folder_id)
            .await?;
        Ok(())
    }

    async fn set_label(&mut self, message_id: i64, label: &str, on: bool) -> Result<()> {
        if on {
            self.conn.add_label(self.store, message_id, label).await?;
        } else {
            self.conn
                .remove_label(self.store, message_id, label)
                .await?;
        }
        Ok(())
    }

    async fn save_draft(&mut self, raw: &[u8], message_id: &str) -> Result<DraftRef> {
        let folder = drafts_folder(&self.store.lock().unwrap())?;
        let flags = Flags {
            draft: true,
            ..Flags::default()
        };
        self.conn
            .append_once(&folder, message_id, raw, flags)
            .await?;
        Ok(DraftRef::Imap {
            folder,
            message_id: message_id.to_string(),
            size: raw.len(),
        })
    }

    async fn leave_inbox(&mut self, message_id: i64, to: Option<&str>, now: i64) -> Result<()> {
        if !self.conn.is_gmail() {
            return Err(Error::Invalid("only Gmail files mail by label".into()));
        }
        let add: Vec<String> = to.map(str::to_string).into_iter().collect();
        self.conn
            .set_gmail_labels(self.store, message_id, &add, &[INBOX_LABEL.to_string()])
            .await?;
        let undo = GmailMoveUndo {
            message_id,
            label: to.map(str::to_string),
        };
        let payload = serde_json::to_vec(&undo)?;
        self.store
            .lock()
            .unwrap()
            .push_undo(UNDO_GMAIL_MOVE, &payload, now)?;
        Ok(())
    }

    async fn return_to_inbox(&mut self, message_id: i64, from: Option<&str>) -> Result<()> {
        let remove: Vec<String> = from.map(str::to_string).into_iter().collect();
        self.conn
            .set_gmail_labels(self.store, message_id, &[INBOX_LABEL.to_string()], &remove)
            .await?;
        Ok(())
    }

    async fn trash_draft(&mut self, draft: &DraftRef) -> Result<DraftFate> {
        match draft {
            DraftRef::Imap {
                folder,
                message_id,
                size,
            } => {
                let trash = role_folder(&self.store.lock().unwrap(), "trash", "Trash")?;
                let fate = self
                    .conn
                    .trash_draft(folder, message_id, *size, &trash)
                    .await?;
                Ok(match fate {
                    lazymail_imap::DraftFate::Trashed => DraftFate::Trashed,
                    lazymail_imap::DraftFate::Gone => DraftFate::Gone,
                    lazymail_imap::DraftFate::Changed => DraftFate::Changed,
                })
            }
            DraftRef::Graph { .. } => Err(Error::Invalid("not a draft of this account".into())),
        }
    }
}

fn drafts_folder(store: &Store) -> Result<String> {
    role_folder(store, "drafts", "Drafts")
}

fn role_folder(store: &Store, role: &str, shown: &str) -> Result<String> {
    store
        .folders()?
        .into_iter()
        .find(|f| f.role.as_deref() == Some(role))
        .map(|f| f.name)
        .ok_or_else(|| Error::NoFolder(shown.into()))
}

/// A Microsoft 365 account read through Graph. The store is the account's own handle, not the
/// one an IMAP connection shares.
pub struct GraphOps<'a, T> {
    pub graph: &'a Graph<T>,
    pub store: &'a Store,
}

pub const UNDO_GRAPH_MOVE: &str = "graph-move";
/// An IMAP move made by a rule or by bulk archive, kept apart from the moves the person makes
/// elsewhere in the app ("imap-move") so that Undo here and in the organizer only touch their
/// own work.
pub const UNDO_IMAP_MOVE: &str = "rule-move";
pub const UNDO_GMAIL_MOVE: &str = "rule-gmail-move";

/// Gmail's label for mail in the Inbox.
pub const INBOX_LABEL: &str = "\\Inbox";

/// A Gmail message that left the Inbox, and the label it got instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GmailMoveUndo {
    pub message_id: i64,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphMoveUndo {
    pub message_id: i64,
    pub from_folder: i64,
    pub to_folder: i64,
}

impl<T: TokenSource> MailOps for GraphOps<'_, T> {
    async fn set_flags(&mut self, message_id: i64, flags: Flags) -> Result<()> {
        Ok(self.graph.set_flags(self.store, message_id, flags).await?)
    }

    async fn move_to(&mut self, message_id: i64, folder_id: i64, now: i64) -> Result<()> {
        let from = self
            .store
            .message(message_id)?
            .ok_or(lazymail_store::Error::NotFound)?
            .folder_id;
        self.graph
            .move_message(self.store, message_id, folder_id)
            .await?;
        let undo = GraphMoveUndo {
            message_id,
            from_folder: from,
            to_folder: folder_id,
        };
        let payload = serde_json::to_vec(&undo)?;
        self.store.push_undo(UNDO_GRAPH_MOVE, &payload, now)?;
        Ok(())
    }

    async fn move_back(&mut self, message_id: i64, folder_id: i64) -> Result<()> {
        Ok(self
            .graph
            .move_message(self.store, message_id, folder_id)
            .await?)
    }

    async fn set_label(&mut self, message_id: i64, label: &str, on: bool) -> Result<()> {
        Ok(self
            .graph
            .set_category(self.store, message_id, label, on)
            .await?)
    }

    async fn save_draft(&mut self, raw: &[u8], message_id: &str) -> Result<DraftRef> {
        let saved = match self.graph.find_draft(message_id).await? {
            Some(saved) => saved,
            None => self.graph.create_draft(raw).await?,
        };
        Ok(DraftRef::Graph {
            id: saved.id,
            modified: saved.last_modified_date_time,
            parent: saved.parent_folder_id,
        })
    }

    async fn leave_inbox(&mut self, _: i64, _: Option<&str>, _: i64) -> Result<()> {
        Err(Error::Invalid("only Gmail files mail by label".into()))
    }

    async fn return_to_inbox(&mut self, _: i64, _: Option<&str>) -> Result<()> {
        Err(Error::Invalid("only Gmail files mail by label".into()))
    }

    async fn trash_draft(&mut self, draft: &DraftRef) -> Result<DraftFate> {
        match draft {
            DraftRef::Graph {
                id,
                modified,
                parent,
            } => {
                let saved = lazymail_graph::SavedDraft {
                    id: id.clone(),
                    last_modified_date_time: modified.clone(),
                    parent_folder_id: parent.clone(),
                };
                Ok(match self.graph.trash_draft(&saved).await? {
                    lazymail_graph::DraftFate::Trashed => DraftFate::Trashed,
                    lazymail_graph::DraftFate::Gone => DraftFate::Gone,
                    lazymail_graph::DraftFate::Changed => DraftFate::Changed,
                })
            }
            DraftRef::Imap { .. } => Err(Error::Invalid("not a draft of this account".into())),
        }
    }
}
