use std::sync::Mutex;

use lazymail_store::{Folder, Store};
use mail_parser::MessageParser;

use crate::blobs::is_settings_id;
use crate::conn::{quote, uid_set, Connection, RemoteFolder};
use crate::error::{Error, Result};
use crate::folders::{role_of, SETTINGS_FOLDER};
use crate::utf7;

impl Connection {
    /// Makes the folder on the server and a row for it in the store. On Gmail the folder is a
    /// label, which the store keeps on messages and, until one carries it, by name.
    pub async fn make_folder(
        &mut self,
        store: &Mutex<Store>,
        name: &str,
    ) -> Result<Option<Folder>> {
        self.create_folder(name).await?;
        if self.is_gmail() {
            store.lock().unwrap().add_label_name(name)?;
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
            Err(Error::Refused(text)) => self.none_if_unselectable(name, text).await,
            Err(e) => Err(e),
        }
    }

    /// Like `message_count`, but leaves the open folder alone.
    async fn status_count(&mut self, name: &str) -> Result<u32> {
        match self
            .exec(&format!(
                "STATUS {} (MESSAGES)",
                quote(&utf7::encode(name))?
            ))
            .await
        {
            Ok(r) => Ok(r.status_messages.unwrap_or(0)),
            Err(Error::Refused(text)) => self.none_if_unselectable(name, text).await,
            Err(e) => Err(e),
        }
    }

    async fn none_if_unselectable(&mut self, name: &str, text: String) -> Result<u32> {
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

    /// The folders the server lists inside the folder, deepest first.
    async fn folders_under(&mut self, name: &str) -> Result<Vec<String>> {
        let all = self.list_folders().await?;
        let Some(sep) = all
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| f.delimiter.clone())
        else {
            return Ok(Vec::new());
        };
        let prefix = format!("{name}{sep}");
        let mut inner: Vec<String> = all
            .into_iter()
            .map(|f| f.name)
            .filter(|n| n.starts_with(&prefix))
            .collect();
        inner.sort_by_key(|n| std::cmp::Reverse(n.len()));
        Ok(inner)
    }

    /// How many messages the server holds in the folder and the folders inside it, and how many
    /// folders are inside it. Servers differ on whether a delete takes them along, so the caller
    /// asks about them as it does about mail.
    pub async fn holds_inside(&mut self, name: &str) -> Result<(u32, u32)> {
        let inner = self.folders_under(name).await?;
        let mut messages = 0u32;
        for n in &inner {
            messages = messages.saturating_add(self.status_count(n).await?);
        }
        // The folder itself is counted last, so it is the one left selected.
        messages = messages.saturating_add(self.message_count(name).await?);
        Ok((messages, inner.len() as u32))
    }

    /// Deletes a folder, or a Gmail label when `folder_id` is none, with its mail on the
    /// server; the store forgets it too. The folders inside go first, deepest first, since
    /// servers refuse a folder that has children or keep it as a shell.
    pub async fn delete_folder(
        &mut self,
        store: &Mutex<Store>,
        folder_id: Option<i64>,
        name: &str,
    ) -> Result<()> {
        let mut doomed = match folder_id {
            Some(_) => self.folders_under(name).await?,
            None => Vec::new(),
        };
        doomed.push(name.to_string());
        for n in doomed {
            if self.current.as_deref() == Some(n.as_str()) {
                self.current = None;
            }
            self.exec(&format!("DELETE {}", quote(&utf7::encode(&n))?))
                .await?;
            let s = store.lock().unwrap();
            match folder_id {
                Some(id) if n == name => s.remove_folder(id)?,
                Some(_) => {
                    if let Some(f) = s.folders()?.into_iter().find(|f| f.name == n) {
                        s.remove_folder(f.id)?;
                    }
                }
                None => s.drop_label(&n)?,
            }
        }
        Ok(())
    }

    /// Deletes every message in the folder for good and drops them from the store. Without
    /// `confirm` nothing is deleted when the folder holds mail, and the count is returned as
    /// the error side; otherwise the number the server held. On Gmail the settings messages are
    /// neither counted nor deleted, since a filter can put them in Spam.
    pub async fn empty_folder(
        &mut self,
        store: &Mutex<Store>,
        folder_id: i64,
        confirm: bool,
    ) -> Result<std::result::Result<usize, u32>> {
        let (name, ids) = {
            let s = store.lock().unwrap();
            let f = s
                .folder(folder_id)?
                .ok_or(lazymail_store::Error::NotFound)?;
            let mut ids = s.folder_message_ids(folder_id)?;
            if self.is_gmail() {
                ids.retain(|id| {
                    let Some(m) = s.message(*id).ok().flatten() else {
                        return true;
                    };
                    let ours = m.message_id.as_deref().is_some_and(is_settings_id);
                    !(ours && m.labels.iter().any(|l| l == SETTINGS_FOLDER))
                });
            }
            (f.name, ids)
        };
        let gone = if self.is_gmail() {
            self.select(&name).await?;
            let uids = self.uids_but_settings().await?;
            if !uids.is_empty() && !confirm {
                return Ok(Err(uids.len() as u32));
            }
            if !uids.is_empty() {
                if !self.caps.uidplus {
                    return Err(Error::Refused("the server cannot expunge only some".into()));
                }
                // Sparse UIDs make a long set, and servers refuse lines past a few KB.
                for chunk in uids.chunks(200) {
                    let set = uid_set(chunk);
                    self.exec(&format!(r"UID STORE {set} +FLAGS.SILENT (\Deleted)"))
                        .await?;
                    self.exec(&format!("UID EXPUNGE {set}")).await?;
                }
            }
            uids.len()
        } else {
            if !confirm {
                let held = self.message_count(&name).await?;
                if held > 0 {
                    return Ok(Err(held));
                }
            }
            let selected = self.select(&name).await?;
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
        Ok(Ok(gone))
    }

    /// UIDs of the selected folder that are not settings messages. One is a settings message
    /// only with the @alazy.invalid id and the Alazy label together, as `refuse_settings` has
    /// it, so a forged id cannot keep mail out of Spam's emptying. The ids are read, not
    /// searched for, since Gmail matches header searches on whole words only. A message whose
    /// header was not returned is left alone; an empty one has no Message-ID and is not settings.
    async fn uids_but_settings(&mut self) -> Result<Vec<u32>> {
        let all = self.uid_search("ALL").await?;
        if all.is_empty() {
            return Ok(all);
        }
        let reply = self
            .exec("UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)] X-GM-LABELS)")
            .await?;
        let mut got = reply.fetched_for(&all);
        Ok(all
            .into_iter()
            .filter(|uid| {
                let Some(f) = got.remove(uid) else {
                    return false;
                };
                let Some(h) = f.header else { return false };
                let ours = MessageParser::default()
                    .parse(&h)
                    .is_some_and(|m| m.message_id().is_some_and(is_settings_id));
                let labelled = f
                    .labels
                    .is_none_or(|l| l.iter().any(|l| l == SETTINGS_FOLDER));
                !(ours && labelled)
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
