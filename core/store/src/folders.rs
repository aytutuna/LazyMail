use rusqlite::{params, OptionalExtension, Row};

use crate::{Result, Store};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncState {
    pub uidvalidity: Option<u32>,
    pub uidnext: Option<u32>,
    pub highestmodseq: Option<i64>,
    pub delta_link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: i64,
    pub name: String,
    /// The provider's folder id (Graph), when folders are keyed by it instead of by name.
    pub remote_id: Option<String>,
    /// Special-use role such as "inbox", "sent" or "trash".
    pub role: Option<String>,
    pub sync: SyncState,
}

/// How many levels down a folder sits, counted by the server's delimiter. A folder the listing
/// gave no delimiter for is read with '/', which Gmail and Graph use.
pub fn folder_depth(name: &str, delimiter: Option<&str>) -> usize {
    match delimiter {
        Some(d) if !d.is_empty() => name.matches(d).count(),
        _ => name.matches('/').count(),
    }
}

fn folder(r: &Row) -> rusqlite::Result<Folder> {
    Ok(Folder {
        id: r.get(0)?,
        name: r.get(1)?,
        remote_id: r.get(2)?,
        role: r.get(3)?,
        sync: SyncState {
            uidvalidity: r.get(4)?,
            uidnext: r.get(5)?,
            highestmodseq: r.get(6)?,
            delta_link: r.get(7)?,
        },
    })
}

const COLS: &str = "id, name, remote_id, role, uidvalidity, uidnext, highestmodseq, delta_link";

impl Store {
    /// Returns the folder called `name`, creating it if needed. The role is updated when given.
    /// For IMAP, where `name` is the full path and identifies the folder.
    pub fn upsert_folder(&self, name: &str, role: Option<&str>) -> Result<Folder> {
        self.conn.execute(
            "INSERT INTO folders(name, role) VALUES (?1, ?2)
             ON CONFLICT(name) WHERE remote_id IS NULL DO UPDATE SET role = coalesce(?2, role)",
            params![name, role],
        )?;
        self.conn
            .query_row(
                &format!("SELECT {COLS} FROM folders WHERE name = ?1 AND remote_id IS NULL"),
                [name],
                folder,
            )
            .map_err(Into::into)
    }

    /// Like `upsert_folder`, keyed on the provider's folder id, so a rename keeps the row and
    /// its sync state and equal names under different parents stay apart.
    pub fn upsert_remote_folder(
        &self,
        remote_id: &str,
        name: &str,
        role: Option<&str>,
    ) -> Result<Folder> {
        self.conn.execute(
            "INSERT INTO folders(remote_id, name, role) VALUES (?1, ?2, ?3)
             ON CONFLICT(remote_id) WHERE remote_id IS NOT NULL
             DO UPDATE SET name = ?2, role = coalesce(?3, role)",
            params![remote_id, name, role],
        )?;
        self.conn
            .query_row(
                &format!("SELECT {COLS} FROM folders WHERE remote_id = ?1"),
                [remote_id],
                folder,
            )
            .map_err(Into::into)
    }

    /// Records whether the folder's role came from the server's SPECIAL-USE flag.
    pub fn set_special_use(&self, id: i64, special_use: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET special_use = ?2 WHERE id = ?1",
            params![id, special_use],
        )?;
        Ok(())
    }

    /// The ids of the folders whose role came from the SPECIAL-USE flag.
    pub fn special_use_folders(&self) -> Result<Vec<i64>> {
        let mut st = self
            .conn
            .prepare("SELECT id FROM folders WHERE special_use = 1")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records the delimiter the server's listing gave for the folder.
    pub fn set_delimiter(&self, id: i64, delimiter: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET delimiter = ?2 WHERE id = ?1",
            params![id, delimiter],
        )?;
        Ok(())
    }

    /// The folder to use for a role: one the server flagged before one only named like it, then
    /// the least nested, then the first by lowercase name. A person's own "Clients/Trash" never
    /// stands in for the real one.
    pub fn role_folder(&self, role: &str) -> Result<Option<Folder>> {
        let flagged = self.special_use_folders()?;
        let delimiters = self.delimiters()?;
        let mut folders: Vec<_> = self
            .folders()?
            .into_iter()
            .filter(|f| f.role.as_deref() == Some(role))
            .collect();
        folders.sort_by_cached_key(|f| {
            let depth = folder_depth(&f.name, delimiters.get(&f.id).map(String::as_str));
            (!flagged.contains(&f.id), depth, f.name.to_lowercase())
        });
        Ok(folders.into_iter().next())
    }

    /// The delimiter the server's listing gave for the folder, if it has been listed.
    pub fn folder_delimiter(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT delimiter FROM folders WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .flatten())
    }

    /// The delimiter of every folder whose listing gave one.
    pub fn delimiters(&self) -> Result<std::collections::HashMap<i64, String>> {
        let mut st = self
            .conn
            .prepare("SELECT id, delimiter FROM folders WHERE delimiter IS NOT NULL")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn folders(&self) -> Result<Vec<Folder>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {COLS} FROM folders ORDER BY name"))?;
        let rows = st.query_map([], folder)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn folder(&self, id: i64) -> Result<Option<Folder>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM folders WHERE id = ?1"),
                [id],
                folder,
            )
            .optional()?)
    }

    /// Takes the special-use role off a folder that lost it to a better match.
    pub fn clear_role(&self, id: i64) -> Result<()> {
        self.conn
            .execute("UPDATE folders SET role = NULL WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn set_sync_state(&self, id: i64, s: &SyncState) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET uidvalidity = ?2, uidnext = ?3, highestmodseq = ?4, delta_link = ?5
             WHERE id = ?1",
            params![id, s.uidvalidity, s.uidnext, s.highestmodseq, s.delta_link],
        )?;
        Ok(())
    }

    /// Drops every message of the folder and its sync state, for a changed UIDVALIDITY or an
    /// expired delta link.
    pub fn reset_folder(&self, id: i64) -> Result<()> {
        let counts = self
            .folder(id)?
            .is_some_and(|f| matches!(f.role.as_deref(), Some("inbox" | "all")));
        self.atomic(|s| {
            let ids: Vec<i64> = s
                .conn
                .prepare("SELECT id FROM messages WHERE folder_id = ?1")?
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for m in ids {
                s.delete_message(m)?;
            }
            s.set_sync_state(id, &SyncState::default())
        })?;
        if counts {
            self.resets.set(self.resets.get() + 1);
        }
        Ok(())
    }

    /// Counts the resets of Inbox and All Mail folders, the ones announce_inbox reads, so a reader can tell that one happened since it last looked, even when
    /// the folder has been refilled and looks settled again.
    pub fn resets(&self) -> u64 {
        self.resets.get()
    }

    /// Gives the folder a new name and keeps its row, mail and sync state. Folders inside it
    /// (named `old` + `sep` + rest) follow.
    pub fn rename_folder(&self, id: i64, name: &str, sep: Option<&str>) -> Result<()> {
        self.atomic(|s| {
            let old = s.folder(id)?.ok_or(crate::Error::NotFound)?.name;
            if let Some(sep) = sep {
                s.conn.execute(
                    "UPDATE folders SET name = ?2 || substr(name, length(?1) + 1)
                     WHERE substr(name, 1, length(?1) + length(?3)) = ?1 || ?3",
                    params![old, name, sep],
                )?;
            }
            s.conn.execute(
                "UPDATE folders SET name = ?2 WHERE id = ?1",
                params![id, name],
            )?;
            Ok(())
        })
    }

    /// The messages in the folder, oldest row first.
    pub fn folder_message_ids(&self, id: i64) -> Result<Vec<i64>> {
        let mut st = self
            .conn
            .prepare("SELECT id FROM messages WHERE folder_id = ?1 ORDER BY id")?;
        let rows = st.query_map([id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Remembers a label made on the server, so it is listed before any message carries it.
    pub fn add_label_name(&self, label: &str) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO label_names (label) VALUES (?1)",
            [label],
        )?;
        Ok(())
    }

    /// The labels remembered with `add_label_name` that are still there.
    pub fn label_names(&self) -> Result<Vec<String>> {
        let mut st = self.conn.prepare("SELECT label FROM label_names")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forgets the remembered label names that the server no longer lists.
    pub fn keep_label_names(&self, listed: &[&str]) -> Result<()> {
        for label in self.label_names()? {
            if !listed.contains(&label.as_str()) {
                self.conn
                    .execute("DELETE FROM label_names WHERE label = ?1", [label])?;
            }
        }
        Ok(())
    }

    /// Changes a label on every message that has it, and the labels inside it (`old/rest`).
    pub fn rename_label(&self, old: &str, new: &str) -> Result<()> {
        self.atomic(|s| {
            let inside = "label = ?1 OR substr(label, 1, length(?1) + 1) = ?1 || '/'";
            s.conn.execute(
                &format!(
                    "UPDATE OR IGNORE label_names SET label = ?2 || substr(label, length(?1) + 1)
                     WHERE {inside}"
                ),
                params![old, new],
            )?;
            s.conn
                .execute(&format!("DELETE FROM label_names WHERE {inside}"), [old])?;
            s.conn.execute(
                &format!(
                    "UPDATE OR IGNORE labels SET label = ?2 || substr(label, length(?1) + 1)
                     WHERE {inside}"
                ),
                params![old, new],
            )?;
            s.conn
                .execute(&format!("DELETE FROM labels WHERE {inside}"), [old])?;
            Ok(())
        })
    }

    /// Takes a label off every message that has it.
    pub fn drop_label(&self, label: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM labels WHERE label = ?1", [label])?;
        self.conn
            .execute("DELETE FROM label_names WHERE label = ?1", [label])?;
        Ok(())
    }

    pub fn remove_folder(&self, id: i64) -> Result<()> {
        self.atomic(|s| {
            s.reset_folder(id)?;
            s.conn.execute("DELETE FROM folders WHERE id = ?1", [id])?;
            Ok(())
        })
    }
}
