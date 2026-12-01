use lazymail_accounts::TokenSource;
use lazymail_store::Store;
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
        store.rename_folder(folder_id, name)?;
        Ok(())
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

    /// Deletes every stored message of the folder for good, one by one; returns how many went.
    pub async fn empty_folder(&self, store: &Store, folder_id: i64) -> Result<usize> {
        let mut gone = 0;
        for (id, _) in store.folder_graph_ids(folder_id)? {
            self.delete_forever(store, id).await?;
            gone += 1;
        }
        Ok(gone)
    }
}

fn remote_id(store: &Store, folder_id: i64) -> Result<String> {
    store
        .folder(folder_id)?
        .and_then(|f| f.remote_id)
        .ok_or(Error::NotFound)
}
