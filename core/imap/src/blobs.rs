use crate::conn::{quote, Connection};
use crate::error::{Error, Result};
use crate::folders::role_of;
use crate::sync::fetch_part;
use crate::utf7;
use lazymail_store::Flags;
use mail_parser::MessageParser;

/// Only a message whose Message-ID ends like this is a settings message; nothing else in the
/// folder or under its label is listed, read as one or deleted.
const SETTINGS_ID_SUFFIX: &str = "@alazy.invalid";

pub(crate) fn is_settings_id(message_id: &str) -> bool {
    message_id.trim().ends_with(SETTINGS_ID_SUFFIX)
}

/// A message in a private folder, named by the folder's UIDVALIDITY and its UID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobRef {
    pub validity: u32,
    pub uid: u32,
}

/// A folder of one-part messages whose body is a binary file, like the settings folder. The
/// folder is made when it is first asked for.
impl Connection {
    async fn open_blobs(&mut self, folder: &str) -> Result<u32> {
        match self.select(folder).await {
            Ok(s) => Ok(s.validity),
            Err(Error::Refused(_)) => {
                self.exec(&format!("CREATE {}", quote(&utf7::encode(folder))?))
                    .await?;
                Ok(self.select(folder).await?.validity)
            }
            Err(e) => Err(e),
        }
    }

    /// Every settings message of the folder, oldest first. Anything else the person put there is
    /// not listed. The ids are read here rather than searched for, since Gmail and Exchange
    /// match header searches on whole words only.
    pub async fn list_blobs(&mut self, folder: &str) -> Result<Vec<BlobRef>> {
        let validity = self.open_blobs(folder).await?;
        let all = self.uid_search("ALL").await?;
        if all.is_empty() {
            return Ok(Vec::new());
        }
        let reply = self
            .exec("UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])")
            .await?;
        let mut got = reply.fetched_for(&all);
        Ok(all
            .into_iter()
            .filter(|uid| {
                got.remove(uid)
                    .and_then(|f| f.header)
                    .and_then(|h| {
                        MessageParser::default()
                            .parse(&h)
                            .map(|m| m.message_id().is_some_and(is_settings_id))
                    })
                    .unwrap_or(false)
            })
            .map(|uid| BlobRef { validity, uid })
            .collect())
    }

    /// `None` when the message is gone or the folder was made again since the reference was taken.
    pub async fn fetch_blob(&mut self, folder: &str, at: BlobRef) -> Result<Option<Vec<u8>>> {
        let validity = self.open_blobs(folder).await?;
        if validity != at.validity
            || self
                .uid_search(&format!("UID {}", at.uid))
                .await?
                .is_empty()
        {
            return Ok(None);
        }
        Ok(Some(fetch_part(self, folder, at.uid, "1").await?))
    }

    /// Adds a finished message and returns where it landed. `message_id` is the message's own
    /// Message-ID, used to find it when the server does not report the new UID.
    pub async fn append_blob(
        &mut self,
        folder: &str,
        raw: &[u8],
        message_id: &str,
    ) -> Result<BlobRef> {
        let validity = self.open_blobs(folder).await?;
        let flags = Flags {
            seen: true,
            ..Flags::default()
        };
        if let Some(p) = self.append_message(folder, raw, flags).await? {
            return Ok(BlobRef {
                validity: p.uidvalidity,
                uid: p.uid,
            });
        }
        let found = self.find_by_message_id(folder, message_id).await?;
        match found.last() {
            Some(&uid) => Ok(BlobRef { validity, uid }),
            None => Err(Error::Protocol("the appended message is not there".into())),
        }
    }

    /// Removing a message that is already gone is not an error.
    pub async fn delete_blob(&mut self, folder: &str, at: BlobRef) -> Result<()> {
        let validity = self.open_blobs(folder).await?;
        if validity != at.validity
            || self
                .uid_search(&format!("UID {}", at.uid))
                .await?
                .is_empty()
        {
            return Ok(());
        }
        if !self.is_settings_message(at.uid).await? {
            return Ok(());
        }
        if self.is_gmail() {
            return self.trash_blob(at.uid).await;
        }
        self.check_expungeable(at.uid).await?;
        self.expunge(at.uid).await
    }

    /// Whether the selected folder's message is one of ours. On Gmail it must carry no label but Alazy
    /// (the selected folder's own label may be left out of the list, and Gmail adds Important
    /// itself), since moving to Trash takes every label off.
    async fn is_settings_message(&mut self, uid: u32) -> Result<bool> {
        let labels = if self.is_gmail() { " X-GM-LABELS" } else { "" };
        let reply = self
            .exec(&format!("UID FETCH {uid} (BODY.PEEK[HEADER]{labels})"))
            .await?;
        let got = reply.fetched_for(&[uid]);
        let Some(f) = got.get(&uid) else {
            return Ok(false);
        };
        let ours = f
            .header
            .as_deref()
            .and_then(|h| MessageParser::default().parse(h))
            .and_then(|m| m.message_id().map(is_settings_id))
            .unwrap_or(false);
        let only_here = !self.is_gmail()
            || f.labels.as_ref().is_some_and(|l| {
                l.iter()
                    .all(|l| l == crate::SETTINGS_FOLDER || l.eq_ignore_ascii_case(r"\Important"))
            });
        Ok(ours && only_here)
    }

    /// On Gmail the folder is a label, and expunging from a label only takes the label off, so
    /// the message would stay in All Mail for good. Deleting from Trash is permanent.
    pub(crate) async fn trash_blob(&mut self, uid: u32) -> Result<()> {
        let trash = self
            .list_folders()
            .await?
            .into_iter()
            .find(|f| role_of(f) == Some("trash"))
            .ok_or_else(|| Error::Protocol("the account has no Trash folder".into()))?;
        let dest = quote(&utf7::encode(&trash.name))?;
        let reply = self.exec(&format!("UID MOVE {uid} {dest}")).await?;
        let Some(placed) = reply.copy_uid else {
            return Ok(());
        };
        let Some(uid) = placed.first else {
            return Ok(());
        };
        // If Trash was made again meanwhile, the UID names some other message.
        if self.select(&trash.name).await?.validity != placed.validity {
            return Ok(());
        }
        self.expunge(uid).await
    }
}
