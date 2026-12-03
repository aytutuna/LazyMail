use std::sync::Mutex;

use lazymail_store::{Flags, Store};
use serde::{Deserialize, Serialize};

use crate::conn::{quote, Connection};
use crate::error::{Error, Result};
use crate::sync::fetch_part;
use crate::utf7;

/// Where a moved or appended message landed, when the server said (COPYUID or APPENDUID).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub uidvalidity: u32,
    pub uid: u32,
}

/// What Undo needs to put a moved message back: kept in the store's undo log as JSON under
/// the kind "imap-move" (moves made before the app kept its own entries).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveUndo {
    pub message_id: i64,
    /// The Message-ID header, to find the message again when the row or its UID is gone.
    pub rfc_message_id: Option<String>,
    pub from_folder: i64,
    pub from_uidvalidity: Option<u32>,
    pub from_uid: u32,
    pub to_folder: i64,
    /// Both None when the server gave no COPYUID.
    pub to_uidvalidity: Option<u32>,
    pub to_uid: Option<u32>,
}

/// What became of a draft Alazy saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftFate {
    /// Moved to the Trash.
    Trashed,
    Gone,
    /// Edited, sent or filed since: left alone.
    Changed,
}

struct Located {
    folder_id: i64,
    uidvalidity: Option<u32>,
    rfc_message_id: Option<String>,
    folder: String,
    uid: u32,
    flags: Flags,
}

fn locate(store: &Mutex<Store>, message_id: i64) -> Result<Located> {
    let s = store.lock().unwrap();
    let m = s
        .message(message_id)?
        .ok_or(lazymail_store::Error::NotFound)?;
    let uid = m
        .uid
        .ok_or_else(|| Error::Protocol("the message has no UID yet".into()))?;
    let folder = s
        .folder(m.folder_id)?
        .ok_or(lazymail_store::Error::NotFound)?;
    Ok(Located {
        folder_id: m.folder_id,
        uidvalidity: folder.sync.uidvalidity,
        rfc_message_id: m.message_id,
        folder: folder.name,
        uid,
        flags: m.flags,
    })
}

fn names(f: Flags) -> Vec<&'static str> {
    let mut v = Vec::new();
    if f.seen {
        v.push("\\Seen");
    }
    if f.flagged {
        v.push("\\Flagged");
    }
    if f.answered {
        v.push("\\Answered");
    }
    if f.draft {
        v.push("\\Draft");
    }
    if f.deleted {
        v.push("\\Deleted");
    }
    v
}

impl Connection {
    /// Sets the standard flags of a stored message, touching only the flags that differ so
    /// keywords the app does not know about stay.
    pub async fn set_flags(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        flags: Flags,
    ) -> Result<()> {
        let at = locate(store, message_id)?;
        let add: Vec<&str> = names(flags)
            .into_iter()
            .filter(|n| !names(at.flags).contains(n))
            .collect();
        let remove: Vec<&str> = names(at.flags)
            .into_iter()
            .filter(|n| !names(flags).contains(n))
            .collect();
        if !add.is_empty() || !remove.is_empty() {
            self.ensure(&at.folder).await?;
            if !add.is_empty() {
                self.exec(&format!(
                    "UID STORE {} +FLAGS.SILENT ({})",
                    at.uid,
                    add.join(" ")
                ))
                .await?;
            }
            if !remove.is_empty() {
                self.exec(&format!(
                    "UID STORE {} -FLAGS.SILENT ({})",
                    at.uid,
                    remove.join(" ")
                ))
                .await?;
            }
        }
        store.lock().unwrap().set_flags(message_id, flags)?;
        Ok(())
    }

    /// Adds a label to a stored message: a Gmail label on Gmail, an IMAP keyword elsewhere
    /// (spaces and other characters a keyword cannot hold become underscores).
    pub async fn add_label(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        label: &str,
    ) -> Result<()> {
        self.change_label(store, message_id, label, true).await
    }

    pub async fn remove_label(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        label: &str,
    ) -> Result<()> {
        self.change_label(store, message_id, label, false).await
    }

    async fn change_label(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        label: &str,
        on: bool,
    ) -> Result<()> {
        let at = locate(store, message_id)?;
        let sign = if on { '+' } else { '-' };
        let command = if self.is_gmail() && self.caps.gmail {
            let name = quote(&utf7::encode(label))?;
            format!("UID STORE {} {sign}X-GM-LABELS ({name})", at.uid)
        } else {
            let keyword: String = label
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || "-_.$".contains(c) {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            if keyword.is_empty() {
                return Err(Error::Protocol("a label cannot be empty".into()));
            }
            format!("UID STORE {} {sign}FLAGS.SILENT ({keyword})", at.uid)
        };
        self.ensure(&at.folder).await?;
        self.exec(&command).await?;
        let s = store.lock().unwrap();
        let mut labels = s.labels(message_id)?;
        labels.retain(|l| l != label);
        if on {
            labels.push(label.to_string());
        }
        s.set_labels(message_id, &labels)?;
        Ok(())
    }

    /// Moves a message to another stored folder, with MOVE when the server has it and COPY,
    /// \Deleted and EXPUNGE otherwise. The row keeps its id, thread and attachments, and the
    /// move goes to the undo log, with the new UID when the server reports it. The app records
    /// its moves itself, so only the tests use this.
    #[cfg(test)]
    pub(crate) async fn move_message(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        to_folder: i64,
        now: i64,
    ) -> Result<Option<Placed>> {
        let (moved, undo) = self.move_unrecorded(store, message_id, to_folder).await?;
        let payload = serde_json::to_vec(&undo).expect("plain data serializes");
        store
            .lock()
            .unwrap()
            .push_undo("imap-move", &payload, now)?;
        Ok(moved)
    }

    /// The move of `move_message` without the undo entry, for callers that keep their own.
    pub async fn move_unrecorded(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        to_folder: i64,
    ) -> Result<(Option<Placed>, MoveUndo)> {
        let at = locate(store, message_id)?;
        let to = store
            .lock()
            .unwrap()
            .folder(to_folder)?
            .ok_or(lazymail_store::Error::NotFound)?;
        self.ensure(&at.folder).await?;
        let dest = quote(&utf7::encode(&to.name))?;
        let reply = if self.caps.move_ {
            self.exec(&format!("UID MOVE {} {dest}", at.uid)).await?
        } else {
            self.check_expungeable(at.uid).await?;
            let reply = self.exec(&format!("UID COPY {} {dest}", at.uid)).await?;
            self.expunge(at.uid).await?;
            reply
        };
        let moved = reply.copy_uid.and_then(|m| {
            m.first.map(|uid| Placed {
                uidvalidity: m.validity,
                uid,
            })
        });
        // Without a UID the row waits in the new folder and takes the UID the next sync of that
        // folder finds under the same Message-ID.
        store
            .lock()
            .unwrap()
            .move_message(message_id, to_folder, moved.map(|m| m.uid))?;
        let undo = MoveUndo {
            message_id,
            rfc_message_id: at.rfc_message_id,
            from_folder: at.folder_id,
            from_uidvalidity: at.uidvalidity,
            from_uid: at.uid,
            to_folder,
            to_uidvalidity: moved.map(|m| m.uidvalidity),
            to_uid: moved.map(|m| m.uid),
        };
        Ok((moved, undo))
    }

    /// Sets or clears a keyword (a custom IMAP flag) on a stored message.
    pub async fn set_keyword(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        keyword: &str,
        on: bool,
    ) -> Result<()> {
        if keyword.is_empty()
            || !keyword
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_$.".contains(c))
        {
            return Err(Error::Protocol(format!("{keyword:?} is not a keyword")));
        }
        let at = locate(store, message_id)?;
        self.ensure(&at.folder).await?;
        let sign = if on { '+' } else { '-' };
        self.exec(&format!(
            "UID STORE {} {sign}FLAGS.SILENT ({keyword})",
            at.uid
        ))
        .await?;
        Ok(())
    }

    /// Adds and removes Gmail labels of a message with X-GM-LABELS, then in the store. System
    /// labels such as \Inbox are sent as they are.
    pub async fn set_gmail_labels(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        add: &[String],
        remove: &[String],
    ) -> Result<()> {
        let at = locate(store, message_id)?;
        self.ensure(&at.folder).await?;
        for (sign, labels) in [('+', add), ('-', remove)] {
            if labels.is_empty() {
                continue;
            }
            let list = labels
                .iter()
                .map(|l| gmail_label(l))
                .collect::<Result<Vec<_>>>()?
                .join(" ");
            self.exec(&format!(
                "UID STORE {} {sign}X-GM-LABELS.SILENT ({list})",
                at.uid
            ))
            .await?;
        }
        let s = store.lock().unwrap();
        s.atomic(|s| {
            for l in remove {
                s.remove_label(message_id, l)?;
            }
            for l in add {
                s.add_label(message_id, l)?;
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Deletes a message for good, on the server and in the store.
    pub async fn delete_message(&mut self, store: &Mutex<Store>, message_id: i64) -> Result<()> {
        let at = locate(store, message_id)?;
        self.ensure(&at.folder).await?;
        self.check_expungeable(at.uid).await?;
        self.expunge(at.uid).await?;
        store.lock().unwrap().delete_message(message_id)?;
        Ok(())
    }

    /// Moves a draft Alazy saved to `trash`, if it is still there as it was saved: a draft, not
    /// deleted, `size` bytes. A message with that Message-ID that was edited or filed since
    /// is left alone.
    pub async fn trash_draft(
        &mut self,
        folder: &str,
        message_id: &str,
        size: usize,
        trash: &str,
    ) -> Result<DraftFate> {
        if self
            .find_by_message_id(folder, message_id)
            .await?
            .is_empty()
        {
            return Ok(DraftFate::Gone);
        }
        let id = message_id.trim().trim_matches(['<', '>']);
        let same = self
            .uid_search(&format!(
                "DRAFT UNDELETED LARGER {} SMALLER {} HEADER Message-ID {}",
                size.saturating_sub(1),
                size + 1,
                quote(id)?
            ))
            .await?;
        if same.is_empty() {
            return Ok(DraftFate::Changed);
        }
        let dest = quote(&utf7::encode(trash))?;
        for uid in &same {
            if self.caps.move_ {
                self.exec(&format!("UID MOVE {uid} {dest}")).await?;
            } else {
                self.check_expungeable(*uid).await?;
                self.exec(&format!("UID COPY {uid} {dest}")).await?;
                self.expunge(*uid).await?;
            }
        }
        Ok(DraftFate::Trashed)
    }

    // Plain EXPUNGE takes every message that carries \Deleted, so without UIDPLUS it can run
    // only when this is the only one. Asked before a COPY, so a refusal leaves nothing behind.
    pub(crate) async fn check_expungeable(&mut self, uid: u32) -> Result<()> {
        if !self.caps.uidplus {
            let marked = self.uid_search("DELETED").await?;
            if marked.iter().any(|u| *u != uid) {
                return Err(Error::Refused(
                    "other messages in the folder are marked deleted".into(),
                ));
            }
        }
        Ok(())
    }

    // Marks one message \Deleted and removes it.
    pub(crate) async fn expunge(&mut self, uid: u32) -> Result<()> {
        self.exec(&format!("UID STORE {uid} +FLAGS.SILENT (\\Deleted)"))
            .await?;
        if self.caps.uidplus {
            self.exec(&format!("UID EXPUNGE {uid}")).await?;
        } else {
            self.exec("EXPUNGE").await?;
        }
        Ok(())
    }

    pub async fn create_folder(&mut self, name: &str) -> Result<()> {
        self.exec(&format!("CREATE {}", quote(&utf7::encode(name))?))
            .await
            .map(drop)
    }

    /// Adds a message to a folder. The new UID is returned when the server reports it.
    pub async fn append_message(
        &mut self,
        folder: &str,
        message: &[u8],
        flags: Flags,
    ) -> Result<Option<Placed>> {
        let reply = self
            .append(folder, &names(flags).join(" "), message)
            .await?;
        Ok(reply
            .append_uid
            .map(|(uidvalidity, uid)| Placed { uidvalidity, uid }))
    }

    /// Adds a message unless the folder already holds one with this Message-ID, so a step that
    /// is run again after a crash does not leave two. Returns whether it was added.
    pub async fn append_once(
        &mut self,
        folder: &str,
        message_id: &str,
        message: &[u8],
        flags: Flags,
    ) -> Result<bool> {
        if !self
            .find_by_message_id(folder, message_id)
            .await?
            .is_empty()
        {
            return Ok(false);
        }
        self.append_message(folder, message, flags).await?;
        Ok(true)
    }

    /// UIDs in a folder whose Message-ID header holds `message_id`; the SMTP step uses this
    /// to see whether a sent message has already been filed.
    pub async fn find_by_message_id(&mut self, folder: &str, message_id: &str) -> Result<Vec<u32>> {
        self.select(folder).await?;
        let id = message_id.trim().trim_matches(['<', '>']);
        self.uid_search(&format!("HEADER Message-ID {}", quote(id)?))
            .await
    }

    /// Downloads one attachment of a stored message, keeps it in the file store and returns it.
    pub async fn download_attachment(
        &mut self,
        store: &Mutex<Store>,
        message_id: i64,
        attachment_id: i64,
    ) -> Result<Vec<u8>> {
        if let Some(data) = store.lock().unwrap().attachment_data(attachment_id)? {
            return Ok(data);
        }
        let part = {
            let s = store.lock().unwrap();
            let m = s
                .message(message_id)?
                .ok_or(lazymail_store::Error::NotFound)?;
            m.attachments
                .into_iter()
                .find(|a| a.id == attachment_id)
                .ok_or(lazymail_store::Error::NotFound)?
                .part
        };
        let at = locate(store, message_id)?;
        let data = fetch_part(self, &at.folder, at.uid, &part).await?;
        store
            .lock()
            .unwrap()
            .put_attachment_data(attachment_id, &data)?;
        Ok(data)
    }
}

fn gmail_label(label: &str) -> Result<String> {
    let system = label
        .strip_prefix('\\')
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric()));
    if system {
        Ok(label.to_string())
    } else {
        quote(&utf7::encode(label))
    }
}
