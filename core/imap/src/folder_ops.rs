use std::sync::Mutex;

use lazymail_store::{Folder, Store};
use mail_parser::MessageParser;

use crate::blobs::is_settings_id;
use crate::conn::{quote, Connection, RemoteFolder};
use crate::error::{Error, Result};
use crate::folders::role_of;
use crate::utf7;

impl Connection {
    /// Makes the folder on the server and a row for it in the store. On Gmail the folder is a
    /// label, which the store keeps only on messages, so no row is made there.
    pub async fn make_folder(
        &mut self,
        store: &Mutex<Store>,
        name: &str,
    ) -> Result<Option<Folder>> {
        self.create_folder(name).await?;
        if self.is_gmail() {
            return Ok(None);
        }
        let role = role_of(&RemoteFolder {
            name: name.to_string(),
            delimiter: None,
            attributes: Vec::new(),
        });
        Ok(Some(store.lock().unwrap().upsert_folder(name, role)?))
    }

    /// Renames a folder on the server and in the store, or a Gmail label when `folder_id` is
    /// none. Folders and labels inside it follow on the server and in the store.
    pub async fn rename_folder(
        &mut self,
        store: &Mutex<Store>,
        folder_id: Option<i64>,
        old: &str,
        new: &str,
    ) -> Result<()> {
        // The server's delimiter is only known from the listing, and only a folder needs it.
        let sep = match folder_id {
            Some(_) => self
                .list_folders()
                .await?
                .into_iter()
                .find(|f| f.name == old)
                .and_then(|f| f.delimiter),
            None => None,
        };
        self.rename_on_server(old, new).await?;
        let s = store.lock().unwrap();
        match folder_id {
            Some(id) => s.rename_folder(id, new, sep.as_deref())?,
            None => s.rename_label(old, new)?,
        }
        Ok(())
    }

    /// How many messages the server holds in the folder or under the Gmail label. A folder that
    /// does not exist or cannot be selected, such as one that only holds other folders, holds
    /// none; any other refusal (in use, unavailable, over a limit) says nothing about the count.
    pub async fn message_count(&mut self, name: &str) -> Result<u32> {
        match self.select(name).await {
            Ok(s) => Ok(s.exists),
            Err(Error::Refused(text)) => {
                if text.to_ascii_uppercase().contains("[NONEXISTENT]") {
                    return Ok(0);
                }
                let noselect = self
                    .list_folders()
                    .await?
                    .iter()
                    .any(|f| f.name == name && f.has("\\noselect"));
                if noselect {
                    Ok(0)
                } else {
                    Err(Error::Refused(text))
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Deletes a folder, or a Gmail label when `folder_id` is none, with its mail on the
    /// server; the store forgets it too.
    pub async fn delete_folder(
        &mut self,
        store: &Mutex<Store>,
        folder_id: Option<i64>,
        name: &str,
    ) -> Result<()> {
        if self.current.as_deref() == Some(name) {
            self.current = None;
        }
        self.exec(&format!("DELETE {}", quote(&utf7::encode(name))?))
            .await?;
        let s = store.lock().unwrap();
        match folder_id {
            Some(id) => s.remove_folder(id)?,
            None => s.drop_label(name)?,
        }
        Ok(())
    }

    /// Deletes every message in the folder for good and drops them from the store. Returns how
    /// many the server held. On Gmail the settings messages are left, since a filter can put
    /// them in Spam.
    pub async fn empty_folder(&mut self, store: &Mutex<Store>, folder_id: i64) -> Result<usize> {
        let (name, ids) = {
            let s = store.lock().unwrap();
            let f = s
                .folder(folder_id)?
                .ok_or(lazymail_store::Error::NotFound)?;
            let mut ids = s.folder_message_ids(folder_id)?;
            if self.is_gmail() {
                ids.retain(|id| {
                    let own = s.message(*id).ok().flatten().and_then(|m| m.message_id);
                    !own.is_some_and(|m| is_settings_id(&m))
                });
            }
            (f.name, ids)
        };
        let selected = self.select(&name).await?;
        let gone = if self.is_gmail() {
            let uids = self.uids_but_settings().await?;
            if !uids.is_empty() {
                if !self.caps.uidplus {
                    return Err(Error::Refused("the server cannot expunge only some".into()));
                }
                let set = uids
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                self.exec(&format!(r"UID STORE {set} +FLAGS.SILENT (\Deleted)"))
                    .await?;
                self.exec(&format!("UID EXPUNGE {set}")).await?;
            }
            uids.len()
        } else {
            if selected.exists > 0 {
                self.exec(r"STORE 1:* +FLAGS.SILENT (\Deleted)").await?;
                self.exec("EXPUNGE").await?;
            }
            selected.exists as usize
        };
        let s = store.lock().unwrap();
        for id in &ids {
            s.delete_message(*id)?;
        }
        Ok(gone)
    }

    /// UIDs of the selected folder that are not settings messages. The ids are read, not
    /// searched for, since Gmail matches header searches on whole words only. A message whose
    /// header could not be read is left alone.
    async fn uids_but_settings(&mut self) -> Result<Vec<u32>> {
        let all = self.uid_search("ALL").await?;
        if all.is_empty() {
            return Ok(all);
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
                            .map(|m| !m.message_id().is_some_and(is_settings_id))
                    })
                    .unwrap_or(false)
            })
            .collect())
    }

    /// Deletes a message for good. An expunge from Gmail's All Mail does not end a message, one
    /// from its Trash does, so there the message goes to `trash` first when it is not in it.
    pub async fn delete_forever(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        trash: Option<i64>,
    ) -> Result<()> {
        if self.is_gmail() {
            let at = store
                .lock()
                .unwrap()
                .message(message_id)?
                .ok_or(lazymail_store::Error::NotFound)?
                .folder_id;
            let trash =
                trash.ok_or_else(|| Error::Refused("the account has no Trash folder".into()))?;
            if at != trash {
                self.move_unrecorded(store, message_id, trash).await?;
            }
        }
        self.delete_message(store, message_id).await
    }

    async fn rename_on_server(&mut self, old: &str, new: &str) -> Result<()> {
        if self.current.as_deref() == Some(old) {
            self.current = None;
        }
        self.exec(&format!(
            "RENAME {} {}",
            quote(&utf7::encode(old))?,
            quote(&utf7::encode(new))?
        ))
        .await
        .map(drop)
    }
}
