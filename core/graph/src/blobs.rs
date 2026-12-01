use base64::{engine::general_purpose::STANDARD, Engine};
use lazymail_accounts::TokenSource;
use mail_parser::MessageParser;
use serde::Deserialize;
use serde_json::json;

use crate::client::{Error, Graph, Result};

#[derive(Deserialize)]
pub(crate) struct Page {
    pub value: Vec<Item>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Item {
    id: String,
    #[serde(rename = "internetMessageId", default)]
    internet_message_id: Option<String>,
}

/// Only a message whose Message-ID ends like this is a settings message; nothing else in the
/// folder is listed, read as one or deleted.
const SETTINGS_ID_SUFFIX: &str = "@alazy.invalid>";

pub(crate) fn is_settings_id(id: &Option<String>) -> bool {
    id.as_deref()
        .is_some_and(|i| i.trim().ends_with(SETTINGS_ID_SUFFIX))
}

/// A top-level folder of messages whose text body is a base64 file, like the settings folder.
/// Ids are the messages' immutable Graph ids.
impl<T: TokenSource> Graph<T> {
    /// The id of the folder, made when it does not exist yet.
    pub async fn blob_folder(&self, name: &str) -> Result<String> {
        let filter = format!("displayName eq '{}'", name.replace('\'', "''"));
        let url = self.url(
            &["me", "mailFolders"],
            &[("$filter", &filter), ("$select", "id")],
        );
        let page: Page = self.get_json(url).await?;
        if let Some(f) = page.value.into_iter().next() {
            return Ok(f.id);
        }
        let url = self.url(&["me", "mailFolders"], &[]);
        let body = json!({ "displayName": name });
        let made: Item = self
            .send(|c| c.post(url.clone()).json(&body))
            .await?
            .json()
            .await
            .map_err(|e| Error::BadResponse(e.to_string()))?;
        Ok(made.id)
    }

    /// Every settings message of the folder, oldest first. Anything else the person put there is
    /// not listed.
    pub async fn list_blobs(&self, folder: &str) -> Result<Vec<String>> {
        let mut url = self.url(
            &["me", "mailFolders", folder, "messages"],
            &[
                ("$select", "id,internetMessageId"),
                ("$orderby", "createdDateTime"),
            ],
        );
        let mut ids = Vec::new();
        loop {
            let page: Page = self.get_json(url).await?;
            ids.extend(
                page.value
                    .into_iter()
                    .filter(|i| is_settings_id(&i.internet_message_id))
                    .map(|i| i.id),
            );
            match page.next {
                Some(next) => url = self.link(&next)?,
                None => return Ok(ids),
            }
        }
    }

    /// `None` when another device removed the message.
    pub async fn fetch_blob(&self, id: &str) -> Result<Option<Vec<u8>>> {
        let url = self.url(&["me", "messages", id, "$value"], &[]);
        let resp = match self.send(|c| c.get(url.clone())).await {
            Ok(r) => r,
            Err(Error::NotFound) => return Ok(None),
            Err(e) => return Err(e),
        };
        let raw = resp.bytes().await?;
        let text = MessageParser::default()
            .parse(raw.as_ref())
            .and_then(|m| m.body_text(0).map(|t| t.into_owned()))
            .ok_or_else(|| Error::BadResponse("the message has no text".into()))?;
        let packed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        STANDARD
            .decode(packed)
            .map(Some)
            .map_err(|_| Error::BadResponse("the text is not base64".into()))
    }

    /// `message_id` is the Message-ID the message is made with, ending in `@alazy.invalid>`; it is
    /// how a settings message is told from the person's own mail.
    pub async fn append_blob(
        &self,
        folder: &str,
        message_id: &str,
        subject: &str,
        data: &[u8],
    ) -> Result<String> {
        if !message_id.ends_with(SETTINGS_ID_SUFFIX) {
            return Err(Error::BadResponse("not a settings Message-ID".into()));
        }
        let url = self.url(&["me", "mailFolders", folder, "messages"], &[]);
        let body = json!({
            "subject": subject,
            "internetMessageId": message_id,
            "body": { "contentType": "text", "content": STANDARD.encode(data) },
            "isRead": true,
        });
        let made: Item = self
            .send(|c| c.post(url.clone()).json(&body))
            .await?
            .json()
            .await
            .map_err(|e| Error::BadResponse(e.to_string()))?;
        // Without the Message-ID the message could never be listed again; take it back out.
        if made.internet_message_id.as_deref() != Some(message_id) {
            self.permanent_delete(&made.id).await?;
            return Err(Error::BadResponse("Exchange ignored the Message-ID".into()));
        }
        Ok(made.id)
    }

    /// Removing a message that is already gone is not an error. A plain DELETE would only move
    /// it to Deleted Items, which is synced like any folder.
    pub async fn delete_blob(&self, id: &str) -> Result<()> {
        // One that is not a settings message is left alone, whatever id it is asked by.
        let url = self.url(
            &["me", "messages", id],
            &[("$select", "id,internetMessageId")],
        );
        match self.get_json::<Item>(url).await {
            Ok(m) if is_settings_id(&m.internet_message_id) => {}
            Ok(_) | Err(Error::NotFound) => return Ok(()),
            Err(e) => return Err(e),
        }
        self.permanent_delete(id).await
    }

    pub(crate) async fn permanent_delete(&self, id: &str) -> Result<()> {
        let url = self.url(&["me", "messages", id, "permanentDelete"], &[]);
        match self.send(|c| c.post(url.clone())).await {
            Ok(_) | Err(Error::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }
}
