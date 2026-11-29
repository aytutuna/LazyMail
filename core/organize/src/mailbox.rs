use std::sync::Mutex;

use async_trait::async_trait;
use lazymail_accounts::TokenSource;
use lazymail_graph::Graph;
use lazymail_imap::Connection;
use lazymail_store::{Folder, Store};

/// How a server keeps the labels the organizer puts on mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelKind {
    /// Gmail: labels are the folders, and a move is a label change.
    Gmail,
    /// IMAP keywords.
    Keyword,
    /// Outlook categories.
    Category,
}

#[derive(Debug, thiserror::Error)]
pub enum MailboxError {
    /// This one message cannot be changed (it is gone, or the server refused); the rest go on.
    #[error("{0}")]
    Item(String),
    /// The server keeps no labels of this kind; the organizer keeps them itself.
    #[error("the server cannot keep these labels")]
    Unsupported,
    /// The connection, the sign-in or the store failed; nothing more can be done now.
    #[error("{0}")]
    Fatal(String),
}

/// What the organizer asks of a mail server. The futures are not `Send`: Graph calls keep the
/// store across awaits, as the core runs them.
/// Every call changes the store's row as well, as the
/// calls it wraps do.
#[async_trait(?Send)]
pub trait Mailbox {
    fn kind(&self) -> LabelKind;

    /// The row of the folder with this name, made on the server when there is none.
    async fn ensure_folder(&mut self, name: &str) -> Result<i64, MailboxError>;

    /// Moves a message without recording an undo entry; returns the new UID when the server
    /// says one.
    async fn move_to_folder(
        &mut self,
        message_id: i64,
        folder_id: i64,
    ) -> Result<Option<u32>, MailboxError>;

    async fn relabel(
        &mut self,
        message_id: i64,
        add: &[String],
        remove: &[String],
    ) -> Result<(), MailboxError>;
}

/// The folder a plan name stands for: an exact name, or the same name directly under INBOX on
/// servers that keep every folder there.
pub fn find_folder<'a>(folders: &'a [Folder], name: &str) -> Option<&'a Folder> {
    let wanted = name.to_lowercase();
    folders.iter().find(|f| {
        let have = f.name.to_lowercase();
        have == wanted
            || have
                .strip_prefix("inbox")
                .and_then(|r| r.strip_prefix(['.', '/']))
                .is_some_and(|r| r == wanted)
    })
}

/// The keyword that stands for a label: IMAP atoms are plain ASCII.
pub fn keyword_of(label: &str) -> String {
    let body: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("Alazy-{body}")
}

fn imap_error(e: lazymail_imap::Error) -> MailboxError {
    use lazymail_imap::Error as E;
    match e {
        E::Refused(t) | E::Protocol(t) => MailboxError::Item(t),
        E::Store(lazymail_store::Error::NotFound) => MailboxError::Item("no such message".into()),
        other => MailboxError::Fatal(other.to_string()),
    }
}

fn graph_error(e: lazymail_graph::Error) -> MailboxError {
    use lazymail_graph::Error as E;
    match e {
        E::NotFound => MailboxError::Item("no such message".into()),
        E::Api { status, code } if status != 401 && status != 429 && status < 500 => {
            MailboxError::Item(format!("{status} {code}"))
        }
        E::BadResponse(t) => MailboxError::Item(t),
        other => MailboxError::Fatal(other.to_string()),
    }
}

fn store_error(e: lazymail_store::Error) -> MailboxError {
    MailboxError::Fatal(e.to_string())
}

/// An IMAP account, Gmail included.
pub struct ImapMailbox<'a> {
    pub conn: &'a mut Connection,
    pub store: &'a Mutex<Store>,
}

#[async_trait(?Send)]
impl Mailbox for ImapMailbox<'_> {
    fn kind(&self) -> LabelKind {
        if self.conn.is_gmail() {
            LabelKind::Gmail
        } else {
            LabelKind::Keyword
        }
    }

    async fn ensure_folder(&mut self, name: &str) -> Result<i64, MailboxError> {
        let known = {
            let s = self.store.lock().unwrap();
            find_folder(&s.folders().map_err(store_error)?, name).map(|f| f.id)
        };
        if let Some(id) = known {
            return Ok(id);
        }
        match self.conn.create_folder(name).await {
            Ok(()) => {}
            // Made on another device since the last sync.
            Err(lazymail_imap::Error::Refused(t)) if t.to_lowercase().contains("exist") => {}
            Err(e) => return Err(imap_error(e)),
        }
        let s = self.store.lock().unwrap();
        Ok(s.upsert_folder(name, None).map_err(store_error)?.id)
    }

    async fn move_to_folder(
        &mut self,
        message_id: i64,
        folder_id: i64,
    ) -> Result<Option<u32>, MailboxError> {
        let (placed, _) = self
            .conn
            .move_unrecorded(self.store, message_id, folder_id)
            .await
            .map_err(imap_error)?;
        Ok(placed.map(|p| p.uid))
    }

    async fn relabel(
        &mut self,
        message_id: i64,
        add: &[String],
        remove: &[String],
    ) -> Result<(), MailboxError> {
        if self.kind() == LabelKind::Gmail {
            return self
                .conn
                .set_gmail_labels(self.store, message_id, add, remove)
                .await
                .map_err(imap_error);
        }
        for (labels, on) in [(add, true), (remove, false)] {
            for label in labels {
                match self
                    .conn
                    .set_keyword(self.store, message_id, &keyword_of(label), on)
                    .await
                {
                    Ok(()) => {}
                    // A server that does not take new keywords refuses them.
                    Err(lazymail_imap::Error::Refused(_)) if on => {
                        return Err(MailboxError::Unsupported)
                    }
                    Err(e) => return Err(imap_error(e)),
                }
            }
        }
        Ok(())
    }
}

/// A Microsoft 365 account read through Graph. `store` is the handle the account's Graph calls
/// keep across awaits.
pub struct GraphMailbox<'a, T> {
    pub graph: &'a Graph<T>,
    pub store: &'a Store,
}

#[async_trait(?Send)]
impl<T: TokenSource + Sync> Mailbox for GraphMailbox<'_, T> {
    fn kind(&self) -> LabelKind {
        LabelKind::Category
    }

    async fn ensure_folder(&mut self, name: &str) -> Result<i64, MailboxError> {
        let known = find_folder(&self.store.folders().map_err(store_error)?, name).map(|f| f.id);
        match known {
            Some(id) => Ok(id),
            None => self
                .graph
                .create_folder(self.store, name)
                .await
                .map_err(graph_error),
        }
    }

    async fn move_to_folder(
        &mut self,
        message_id: i64,
        folder_id: i64,
    ) -> Result<Option<u32>, MailboxError> {
        self.graph
            .move_message(self.store, message_id, folder_id)
            .await
            .map_err(graph_error)?;
        Ok(None)
    }

    async fn relabel(
        &mut self,
        message_id: i64,
        add: &[String],
        remove: &[String],
    ) -> Result<(), MailboxError> {
        for (labels, on) in [(remove, false), (add, true)] {
            for label in labels {
                self.graph
                    .set_category(self.store, message_id, label, on)
                    .await
                    .map_err(graph_error)?;
            }
        }
        Ok(())
    }
}
