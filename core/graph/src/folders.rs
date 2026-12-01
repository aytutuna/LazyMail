use lazymail_accounts::TokenSource;
use lazymail_store::Store;
use serde::Deserialize;
use serde_json::json;

use crate::client::{Error, Graph, Result};

impl<T: TokenSource> Graph<T> {
    /// Deletes a message without going through Deleted Items.
    pub async fn delete_forever(&self, store: &Store, message_id: i64) -> Result<()> {
        let graph_id = store
            .message(message_id)?
            .and_then(|m| m.graph_id)
            .ok_or(Error::NotFound)?;
        let url = self.url(&["me", "messages", &graph_id, "permanentDelete"], &[]);
        self.send(|c| c.post(url.clone())).await?;
        store.delete_message(message_id)?;
        Ok(())
    }

    pub async fn rename_folder(&self, store: &Store, folder_id: i64, name: &str) -> Result<()> {
        let remote = remote_id(store, folder_id)?;
        let url = self.url(&["me", "mailFolders", &remote], &[]);
        let body = json!({ "displayName": name });
        self.send(|c| c.patch(url.clone()).json(&body)).await?;
        // Stored names carry the path under a parent, as folder sync writes them.
        let old = store
            .folder(folder_id)?
            .ok_or(Error::NotFound)?
            .name;
        let stored = match old.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{name}"),
            None => name.to_string(),
        };
        store.rename_folder(folder_id, &stored, Some("/"))?;
        Ok(())
    }

    /// How many messages the server holds in the folder.
    pub async fn folder_total(&self, store: &Store, folder_id: i64) -> Result<u32> {
        #[derive(Deserialize)]
        struct Total {
            #[serde(rename = "totalItemCount")]
            total: u32,
        }
        let remote = remote_id(store, folder_id)?;
        let url = self.url(
            &["me", "mailFolders", &remote],
            &[("$select", "totalItemCount")],
        );
        Ok(self.get_json::<Total>(url).await?.total)
    }

    /// Deletes the folder with what is in it, in the server's own way: Outlook keeps it in
    /// Deleted Items.
    pub async fn delete_folder(&self, store: &Store, folder_id: i64) -> Result<()> {
        let remote = remote_id(store, folder_id)?;
        let url = self.url(&["me", "mailFolders", &remote], &[]);
        self.send(|c| c.delete(url.clone())).await?;
        store.remove_folder(folder_id)?;
        Ok(())
    }

    /// Deletes every message the server holds in the folder for good, one by one, and forgets
    /// the folder's stored rows; returns how many the server had.
    pub async fn empty_folder(&self, store: &Store, folder_id: i64) -> Result<usize> {
        #[derive(Deserialize)]
        struct Page {
            value: Vec<Id>,
            #[serde(rename = "@odata.nextLink")]
            next: Option<String>,
        }
        #[derive(Deserialize)]
        struct Id {
            id: String,
        }
        let remote = remote_id(store, folder_id)?;
        let mut url = self.url(
            &["me", "mailFolders", &remote, "messages"],
            &[("$select", "id")],
        );
        // Listed first: deleting under a paging link would skip messages.
        let mut ids = Vec::new();
        loop {
            let page: Page = self.get_json(url).await?;
            ids.extend(page.value.into_iter().map(|i| i.id));
            match page.next {
                Some(next) => url = self.link(&next)?,
                None => break,
            }
        }
        for id in &ids {
            let url = self.url(&["me", "messages", id, "permanentDelete"], &[]);
            match self.send(|c| c.post(url.clone())).await {
                Ok(_) | Err(Error::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        for (id, _) in store.folder_graph_ids(folder_id)? {
            store.delete_message(id)?;
        }
        Ok(ids.len())
    }
}

fn remote_id(store: &Store, folder_id: i64) -> Result<String> {
    store
        .folder(folder_id)?
        .and_then(|f| f.remote_id)
        .ok_or(Error::NotFound)
}
