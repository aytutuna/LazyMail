use base64::{engine::general_purpose::STANDARD, Engine};
use lazymail_accounts::TokenSource;
use lazymail_store::{Flags, Message, Store};
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use serde_json::json;

use crate::client::{Error, Graph, Result};

/// Graph refuses request bodies over about 4 MB; this is the base64 text's share of it.
const MAX_SEND: usize = 4_000_000;

fn message(store: &Store, id: i64) -> Result<(Message, String)> {
    let m = store.message(id)?.ok_or(Error::NotFound)?;
    let graph_id = m.graph_id.clone().ok_or(Error::NotFound)?;
    Ok((m, graph_id))
}

impl<T: TokenSource> Graph<T> {
    /// Sets read and flagged on the server, then in the store.
    pub async fn set_flags(&self, store: &Store, message_id: i64, flags: Flags) -> Result<()> {
        let (_, graph_id) = message(store, message_id)?;
        let url = self.url(&["me", "messages", &graph_id], &[]);
        let body = json!({
            "isRead": flags.seen,
            "flag": { "flagStatus": if flags.flagged { "flagged" } else { "notFlagged" } },
        });
        self.send(|c| c.patch(url.clone()).json(&body)).await?;
        store.set_flags(message_id, flags)?;
        Ok(())
    }

    pub async fn move_message(&self, store: &Store, message_id: i64, folder_id: i64) -> Result<()> {
        #[derive(Deserialize)]
        struct Moved {
            id: String,
        }
        let (_, graph_id) = message(store, message_id)?;
        let dest = store
            .folder(folder_id)?
            .and_then(|f| f.remote_id)
            .ok_or(Error::NotFound)?;
        let url = self.url(&["me", "messages", &graph_id, "move"], &[]);
        let body = json!({ "destinationId": dest });
        let moved: Moved = self
            .send(|c| c.post(url.clone()).json(&body))
            .await?
            .json()
            .await
            .map_err(|e| Error::BadResponse(e.to_string()))?;
        store.atomic(|s| {
            if moved.id != graph_id {
                s.set_ids(message_id, None, Some(&moved.id))?;
            }
            s.move_message(message_id, folder_id, None)
        })?;
        Ok(())
    }

    /// Makes a mail folder and returns its row. `name` is the full path as stored: with a
    /// `/` the folder is made inside the folder named before it, which must exist.
    pub async fn create_folder(&self, store: &Store, name: &str) -> Result<i64> {
        #[derive(Deserialize)]
        struct Made {
            id: String,
        }
        let (url, leaf) = match name.rsplit_once('/') {
            None => (self.url(&["me", "mailFolders"], &[]), name),
            Some((parent, leaf)) => {
                let parent = store
                    .folders()?
                    .into_iter()
                    .find(|f| f.name == parent)
                    .and_then(|f| f.remote_id)
                    .ok_or(Error::NotFound)?;
                let url = self.url(&["me", "mailFolders", &parent, "childFolders"], &[]);
                (url, leaf)
            }
        };
        let body = json!({ "displayName": leaf });
        let made: Made = self
            .send(|c| c.post(url.clone()).json(&body))
            .await?
            .json()
            .await
            .map_err(|e| Error::BadResponse(e.to_string()))?;
        Ok(store.upsert_remote_folder(&made.id, name, None)?.id)
    }

    /// Adds or removes one Outlook category, keeping the others the message has.
    pub async fn set_category(
        &self,
        store: &Store,
        message_id: i64,
        category: &str,
        on: bool,
    ) -> Result<()> {
        #[derive(Deserialize)]
        struct Current {
            #[serde(default)]
            categories: Vec<String>,
        }
        let (_, graph_id) = message(store, message_id)?;
        let url = self.url(&["me", "messages", &graph_id], &[("$select", "categories")]);
        let current: Current = self.get_json(url).await?;
        let mut categories = current.categories;
        categories.retain(|c| c != category);
        if on {
            categories.push(category.to_string());
        }
        let url = self.url(&["me", "messages", &graph_id], &[]);
        let body = json!({ "categories": categories });
        self.send(|c| c.patch(url.clone()).json(&body)).await?;
        if on {
            store.add_label(message_id, category)?;
        } else {
            store.remove_label(message_id, category)?;
        }
        Ok(())
    }

    /// Moves the message to Deleted Items; one already there is deleted for good.
    pub async fn trash(&self, store: &Store, message_id: i64) -> Result<()> {
        let (m, graph_id) = message(store, message_id)?;
        let in_trash = store
            .folder(m.folder_id)?
            .is_some_and(|f| f.role.as_deref() == Some("trash"));
        if !in_trash {
            let trash = store
                .folders()?
                .into_iter()
                .find(|f| f.role.as_deref() == Some("trash"))
                .ok_or(Error::NotFound)?;
            return self.move_message(store, message_id, trash.id).await;
        }
        let url = self.url(&["me", "messages", &graph_id], &[]);
        self.send(|c| c.delete(url.clone())).await?;
        store.delete_message(message_id)?;
        Ok(())
    }

    /// Sends a finished MIME message; Exchange keeps a copy in Sent Items. A message over
    /// about 3 MB fails with `TooLarge`, since there is no upload session path yet.
    pub async fn send_mail(&self, raw: &[u8]) -> Result<()> {
        let url = self.url(&["me", "sendMail"], &[]);
        let body = STANDARD.encode(raw);
        if body.len() > MAX_SEND {
            return Err(Error::TooLarge);
        }
        self.send(|c| {
            c.post(url.clone())
                .header(CONTENT_TYPE, "text/plain")
                .body(body.clone())
        })
        .await?;
        Ok(())
    }

    /// Whether Sent Items holds a message with this Message-ID, for a send whose reply was lost.
    pub async fn sent_has(&self, message_id: &str) -> Result<bool> {
        let filter = format!("internetMessageId eq '{}'", message_id.replace('\'', "''"));
        let url = self.url(
            &["me", "mailFolders", "sentitems", "messages"],
            &[("$filter", &filter), ("$select", "id"), ("$top", "1")],
        );
        let page: crate::blobs::Page = self.get_json(url).await?;
        Ok(!page.value.is_empty())
    }
}
