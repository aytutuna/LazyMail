use crate::conn::{quote, uid_set, Connection};
use crate::error::{Error, Result};
use crate::folders::{flagged_role, role_of};
use lazymail_store::Flags;
use mail_parser::MessageParser;

fn bare_id(message_id: &str) -> Result<&str> {
    // A zero-length HEADER search matches every message, so an empty id must never reach one.
    match message_id.trim().trim_matches(['<', '>']).trim() {
        "" => Err(Error::Protocol("not a Message-ID".into())),
        id => Ok(id),
    }
}

/// What removing a draft by Message-ID did: a copy was deleted, and a copy stayed because it is no
/// longer marked as a draft.
#[derive(Debug, Default, Clone, Copy)]
pub struct Removal {
    pub removed: bool,
    pub kept: bool,
}

/// Drafts are ordinary messages in the account's Drafts folder, which on Gmail is the folder that
/// carries the \Draft label.
impl Connection {
    async fn find_drafts_folder(&mut self) -> Result<Option<String>> {
        // The same pick as the core's list of drafts: a folder the server flagged \Drafts before
        // one only named like it, then the first by lower-cased name.
        Ok(self
            .list_folders()
            .await?
            .into_iter()
            .filter(|f| !f.has("\\noselect") && !f.has("\\nonexistent"))
            .filter(|f| role_of(f) == Some("drafts"))
            .min_by_key(|f| (flagged_role(f).is_none(), f.name.to_lowercase()))
            .map(|f| f.name))
    }

    /// Adds a draft to the Drafts folder, made when the account has none, and then removes the
    /// draft with the Message-ID `replaces`, so a crash between the two leaves both and never
    /// neither. The answer says whether the earlier copy is gone: when removing it fails the new
    /// draft is saved all the same and the old one shows up as an older version.
    pub async fn save_draft(&mut self, raw: &[u8], replaces: Option<&str>) -> Result<bool> {
        if let Some(id) = replaces {
            bare_id(id)?;
        }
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
        Ok(match replaces {
            Some(id) => matches!(
                self.remove_drafts(&folder, id).await,
                Ok(r) if r.removed || !r.kept
            ),
            None => true,
        })
    }

    /// Removes the draft with this Message-ID. A message that is no longer marked as a draft is
    /// the person's now and stays; the answer says whether one was removed and whether one stayed.
    pub async fn remove_draft(&mut self, message_id: &str) -> Result<Removal> {
        bare_id(message_id)?;
        match self.find_drafts_folder().await? {
            Some(folder) => self.remove_drafts(&folder, message_id).await,
            None => Ok(Removal::default()),
        }
    }

    /// The search matches parts of a Message-ID, so each hit is checked against the whole id
    /// before anything is removed.
    async fn remove_drafts(&mut self, folder: &str, message_id: &str) -> Result<Removal> {
        let id = bare_id(message_id)?;
        self.select(folder).await?;
        let found = self
            .uid_search(&format!("HEADER Message-ID {}", quote(id)?))
            .await?;
        if found.is_empty() {
            return Ok(Removal::default());
        }
        let mut got = self
            .exec(&format!(
                "UID FETCH {} (UID FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])",
                uid_set(&found)
            ))
            .await?
            .fetched_for(&found);
        let mut out = Removal::default();
        for uid in found {
            let Some(f) = got.remove(&uid) else { continue };
            let exact = f
                .header
                .and_then(|h| {
                    MessageParser::default()
                        .parse(&h)
                        .map(|m| m.message_id() == Some(id))
                })
                .unwrap_or(false);
            if !exact {
                continue;
            }
            if !f.flags.is_some_and(|fl| fl.draft) {
                out.kept = true;
                continue;
            }
            if self.is_gmail() {
                // Expunging from a label only takes the label off.
                self.trash_blob(uid).await?;
                self.select(folder).await?;
            } else {
                self.check_expungeable(uid).await?;
                self.expunge(uid).await?;
            }
            out.removed = true;
        }
        Ok(out)
    }
}
