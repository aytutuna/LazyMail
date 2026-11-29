use base64::{engine::general_purpose::STANDARD, Engine};
use lazymail_accounts::TokenSource;
use lazymail_store::Store;
use reqwest::header::CONTENT_TYPE;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::client::{Error, Graph, Result};

/// An Inbox message rule as Graph lists and takes it. Conditions and actions stay JSON, since
/// the caller decides which of Graph's many fields it uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageRule {
    #[serde(default, skip_serializing)]
    pub id: String,
    pub display_name: String,
    pub sequence: u32,
    pub is_enabled: bool,
    #[serde(default, skip_serializing)]
    pub is_read_only: bool,
    #[serde(default)]
    pub conditions: Value,
    #[serde(default)]
    pub actions: Value,
}

#[derive(Deserialize)]
struct Rules {
    value: Vec<MessageRule>,
}

#[derive(Deserialize)]
struct Created {
    id: String,
}

#[derive(Deserialize)]
struct Categories {
    #[serde(default)]
    categories: Vec<String>,
}

impl<T: TokenSource> Graph<T> {
    /// The Inbox rules, which are the ones Outlook shows.
    pub async fn message_rules(&self) -> Result<Vec<MessageRule>> {
        let url = self.url(&["me", "mailFolders", "inbox", "messageRules"], &[]);
        let rules: Rules = self.get_json(url).await?;
        Ok(rules.value)
    }

    pub async fn create_message_rule(&self, rule: &MessageRule) -> Result<String> {
        let url = self.url(&["me", "mailFolders", "inbox", "messageRules"], &[]);
        let created: Created = self
            .send(|c| c.post(url.clone()).json(rule))
            .await?
            .json()
            .await
            .map_err(|e| Error::BadResponse(e.to_string()))?;
        Ok(created.id)
    }

    pub async fn delete_message_rule(&self, id: &str) -> Result<()> {
        let url = self.url(&["me", "mailFolders", "inbox", "messageRules", id], &[]);
        self.send(|c| c.delete(url.clone())).await?;
        Ok(())
    }

    /// Saves a finished MIME message in Drafts without sending it; returns the draft's id.
    pub async fn create_draft(&self, raw: &[u8]) -> Result<String> {
        let url = self.url(&["me", "messages"], &[]);
        let body = STANDARD.encode(raw);
        let created: Created = self
            .send(|c| {
                c.post(url.clone())
                    .header(CONTENT_TYPE, "text/plain")
                    .body(body.clone())
            })
            .await?
            .json()
            .await
            .map_err(|e| Error::BadResponse(e.to_string()))?;
        Ok(created.id)
    }

    /// Deletes a draft made by `create_draft`; one that is already gone is not an error.
    pub async fn delete_draft(&self, id: &str) -> Result<()> {
        let url = self.url(&["me", "messages", id], &[]);
        match self.send(|c| c.delete(url.clone())).await {
            Ok(_) | Err(Error::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Adds or removes an Outlook category on a stored message, on the server and in the store.
    pub async fn set_category(
        &self,
        store: &Store,
        message_id: i64,
        category: &str,
        on: bool,
    ) -> Result<()> {
        let m = store.message(message_id)?.ok_or(Error::NotFound)?;
        let graph_id = m.graph_id.ok_or(Error::NotFound)?;
        let url = self.url(&["me", "messages", &graph_id], &[("$select", "categories")]);
        let mut now: Categories = self.get_json(url).await?;
        now.categories.retain(|c| c != category);
        if on {
            now.categories.push(category.to_string());
        }
        let url = self.url(&["me", "messages", &graph_id], &[]);
        let body = json!({ "categories": now.categories });
        self.send(|c| c.patch(url.clone()).json(&body)).await?;
        store.set_labels(message_id, &now.categories)?;
        Ok(())
    }
}
