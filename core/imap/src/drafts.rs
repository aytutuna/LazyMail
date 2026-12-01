use crate::conn::{quote, Connection};
use crate::error::Result;
use crate::folders::role_of;
use lazymail_store::Flags;

/// Drafts are ordinary messages in the account's Drafts folder, which on Gmail is the folder that
/// carries the \Draft label.
impl Connection {
    async fn find_drafts_folder(&mut self) -> Result<Option<String>> {
        Ok(self
            .list_folders()
            .await?
            .into_iter()
            .find(|f| role_of(f) == Some("drafts"))
            .map(|f| f.name))
    }

    /// Adds a draft to the Drafts folder, made when the account has none, and then removes the
    /// draft with the Message-ID `replaces`, so a crash between the two leaves both and never
    /// neither.
    pub async fn save_draft(&mut self, raw: &[u8], replaces: Option<&str>) -> Result<()> {
        let folder = match self.find_drafts_folder().await? {
            Some(f) => f,
            None => {
                self.create_folder("Drafts").await?;
                "Drafts".to_string()
            }
        };
        let flags = Flags {
            seen: true,
            draft: true,
            ..Flags::default()
        };
        self.append_message(&folder, raw, flags).await?;
        if let Some(id) = replaces {
            self.remove_drafts(&folder, id).await?;
        }
        Ok(())
    }

    /// Removes the draft with this Message-ID. A message that is no longer marked as a draft is
    /// the person's now and stays.
    pub async fn remove_draft(&mut self, message_id: &str) -> Result<()> {
        match self.find_drafts_folder().await? {
            Some(folder) => self.remove_drafts(&folder, message_id).await,
            None => Ok(()),
        }
    }

    async fn remove_drafts(&mut self, folder: &str, message_id: &str) -> Result<()> {
        let id = message_id.trim().trim_matches(['<', '>']);
        self.select(folder).await?;
        let found = self
            .uid_search(&format!("DRAFT HEADER Message-ID {}", quote(id)?))
            .await?;
        for uid in found {
            if self.is_gmail() {
                // Expunging from a label only takes the label off.
                self.trash_blob(uid).await?;
                self.select(folder).await?;
            } else {
                self.check_expungeable(uid).await?;
                self.expunge(uid).await?;
            }
        }
        Ok(())
    }
}
