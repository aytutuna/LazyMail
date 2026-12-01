use base64::{engine::general_purpose::STANDARD, Engine};
use lazymail_accounts::TokenSource;
use reqwest::header::CONTENT_TYPE;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// A draft made by `create_draft`, with what is needed to tell later whether it is still the
/// message that was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedDraft {
    pub id: String,
    pub last_modified_date_time: String,
    pub parent_folder_id: String,
}

/// What became of a draft Alazy saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftFate {
    /// Moved to Deleted Items.
    Trashed,
    Gone,
    /// Edited, sent or filed since: left alone.
    Changed,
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

    /// Saves a finished MIME message in Drafts without sending it.
    pub async fn create_draft(&self, raw: &[u8]) -> Result<SavedDraft> {
        let url = self.url(&["me", "messages"], &[]);
        let body = STANDARD.encode(raw);
        let created: SavedDraft = self
            .send(|c| {
                c.post(url.clone())
                    .header(CONTENT_TYPE, "text/plain")
                    .body(body.clone())
            })
            .await?
            .json()
            .await
            .map_err(|e| Error::BadResponse(e.to_string()))?;
        Ok(created)
    }

    /// The draft in Drafts with this Message-ID, if there is one: a draft saved by a step that
    /// is run again after a crash is found again and not made twice.
    pub async fn find_draft(&self, message_id: &str) -> Result<Option<SavedDraft>> {
        Ok(self
            .drafts_with_id(message_id)
            .await?
            .into_iter()
            .next()
            .map(|d| d.0))
    }

    /// The drafts folder's messages with this id, each with whether it is still a draft.
    async fn drafts_with_id(&self, message_id: &str) -> Result<Vec<(SavedDraft, bool)>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Item {
            id: String,
            last_modified_date_time: String,
            parent_folder_id: String,
            is_draft: bool,
        }
        #[derive(Deserialize)]
        struct Found {
            value: Vec<Item>,
        }
        let id = format!("<{}>", message_id.trim_matches(|c| c == '<' || c == '>'));
        let filter = format!("internetMessageId eq '{}'", id.replace('\'', "''"));
        let url = self.url(
            &["me", "mailFolders", "drafts", "messages"],
            &[
                ("$filter", &filter),
                ("$select", "id,lastModifiedDateTime,parentFolderId,isDraft"),
                ("$top", "1"),
            ],
        );
        let found: Found = self.get_json(url).await?;
        Ok(found
            .value
            .into_iter()
            .map(|i| {
                let d = SavedDraft {
                    id: i.id,
                    last_modified_date_time: i.last_modified_date_time,
                    parent_folder_id: i.parent_folder_id,
                };
                (d, i.is_draft)
            })
            .collect())
    }

    /// Deletes the draft in Drafts with this Message-ID for good. One that is not there is
    /// already gone. A message that is no longer a draft is the person's and stays, and the
    /// answer is false then.
    pub async fn delete_draft(&self, message_id: &str) -> Result<bool> {
        match self.drafts_with_id(message_id).await?.into_iter().next() {
            Some((d, true)) => self.permanent_delete(&d.id).await.map(|()| true),
            Some((_, false)) => Ok(false),
            None => Ok(true),
        }
    }

    /// Moves a draft made by `create_draft` to Deleted Items, if it is still that draft: in the
    /// folder it was made in, not sent, not changed since. Otherwise it is left as it is.
    pub async fn trash_draft(&self, draft: &SavedDraft) -> Result<DraftFate> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Now {
            is_draft: bool,
            last_modified_date_time: String,
            parent_folder_id: String,
        }
        let url = self.url(
            &["me", "messages", &draft.id],
            &[("$select", "isDraft,lastModifiedDateTime,parentFolderId")],
        );
        let now: Now = match self.get_json(url).await {
            Ok(now) => now,
            Err(Error::NotFound) => return Ok(DraftFate::Gone),
            Err(e) => return Err(e),
        };
        if !now.is_draft
            || now.last_modified_date_time != draft.last_modified_date_time
            || now.parent_folder_id != draft.parent_folder_id
        {
            return Ok(DraftFate::Changed);
        }
        let url = self.url(&["me", "messages", &draft.id, "move"], &[]);
        let body = serde_json::json!({ "destinationId": "deleteditems" });
        match self.send(|c| c.post(url.clone()).json(&body)).await {
            Ok(_) => Ok(DraftFate::Trashed),
            Err(Error::NotFound) => Ok(DraftFate::Gone),
            Err(e) => Err(e),
        }
    }
}
