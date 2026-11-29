use std::sync::Mutex;

use lazymail_accounts::TokenSource;
use lazymail_graph::Graph;
use lazymail_imap::Connection;
use lazymail_store::{Flags, Store};
use lazymail_sync::{DeviceId, Folder, Replica, MAIN_DEVICE};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// A draft that Alazy saved, as far as it takes to delete it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftRef {
    Imap { folder: String, message_id: String },
    Graph { id: String },
}

/// What rules, archiving and Undo do to an account's mail. A method that moves a message
/// leaves its own entry in the Undo list: the IMAP connection does, and so does `GraphOps`.
// Only used through generics, and the futures never leave the thread that runs them.
#[allow(async_fn_in_trait)]
pub trait MailOps {
    async fn set_flags(&mut self, message_id: i64, flags: Flags) -> Result<()>;
    async fn move_to(&mut self, message_id: i64, folder_id: i64, now: i64) -> Result<()>;
    /// A label is a Gmail label, an IMAP keyword or an Outlook category, as the account has them.
    async fn set_label(&mut self, message_id: i64, label: &str, on: bool) -> Result<()>;
    /// Saves the finished message in the account's Drafts without sending it.
    async fn save_draft(&mut self, raw: &[u8], message_id: &str) -> Result<DraftRef>;
    async fn delete_draft(&mut self, draft: &DraftRef) -> Result<()>;
}

/// Whether this device may do scheduled work now.
#[allow(async_fn_in_trait)]
pub trait Lease {
    async fn held(&mut self) -> Result<bool>;
}

/// The lease from the settings folder, for the main computer only: when a main computer is
/// set and this is another device, nothing runs, even if that device has taken the lease
/// over while the main computer was away.
impl<F: Folder> Lease for Replica<F> {
    async fn held(&mut self) -> Result<bool> {
        if !self.hold_lease().await? {
            return Ok(false);
        }
        let main = self.get(MAIN_DEVICE).and_then(DeviceId::parse);
        Ok(main.is_none_or(|m| m == self.id()))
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
        self.conn
            .move_message(self.store, message_id, folder_id, now)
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
        self.conn.append_message(&folder, raw, flags).await?;
        Ok(DraftRef::Imap {
            folder,
            message_id: message_id.to_string(),
        })
    }

    async fn delete_draft(&mut self, draft: &DraftRef) -> Result<()> {
        match draft {
            DraftRef::Imap { folder, message_id } => {
                self.conn.delete_by_message_id(folder, message_id).await?;
                Ok(())
            }
            DraftRef::Graph { .. } => Err(Error::Invalid("not a draft of this account".into())),
        }
    }
}

fn drafts_folder(store: &Store) -> Result<String> {
    store
        .folders()?
        .into_iter()
        .find(|f| f.role.as_deref() == Some("drafts"))
        .map(|f| f.name)
        .ok_or_else(|| Error::NoFolder("Drafts".into()))
}

/// A Microsoft 365 account read through Graph. The store is the account's own handle, not the
/// one an IMAP connection shares.
pub struct GraphOps<'a, T> {
    pub graph: &'a Graph<T>,
    pub store: &'a Store,
}

pub const UNDO_GRAPH_MOVE: &str = "graph-move";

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

    async fn set_label(&mut self, message_id: i64, label: &str, on: bool) -> Result<()> {
        Ok(self
            .graph
            .set_category(self.store, message_id, label, on)
            .await?)
    }

    async fn save_draft(&mut self, raw: &[u8], _message_id: &str) -> Result<DraftRef> {
        let id = self.graph.create_draft(raw).await?;
        Ok(DraftRef::Graph { id })
    }

    async fn delete_draft(&mut self, draft: &DraftRef) -> Result<()> {
        match draft {
            DraftRef::Graph { id } => Ok(self.graph.delete_draft(id).await?),
            DraftRef::Imap { .. } => Err(Error::Invalid("not a draft of this account".into())),
        }
    }
}
