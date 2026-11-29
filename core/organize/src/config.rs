use std::collections::BTreeMap;

use lazymail_store::Folder;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Where mail the model cannot place goes. It is always part of the set.
pub const UNSURE: &str = "Unsure";

/// The folders of section 0, with what each holds as the model is told it.
pub const DEFAULT_FOLDERS: &[(&str, &str)] = &[
    (
        "Receipts",
        "order confirmations, receipts and invoices for things the person bought",
    ),
    (
        "Bills",
        "bills and statements to pay: utilities, phone, rent, insurance, subscriptions renewing",
    ),
    (
        "Banking",
        "bank and card statements, transfers, deposits and balance alerts",
    ),
    (
        "Newsletters",
        "newsletters, digests and blogs the person reads",
    ),
    (
        "Promotions",
        "sales, offers, coupons and marketing from shops and brands",
    ),
    (
        "Accounts and security",
        "sign-in codes, password resets, security alerts, account notices and terms updates",
    ),
    (
        "Travel",
        "flights, hotels, bookings, tickets and trip plans",
    ),
    (
        "School",
        "teachers, classes, courses, assignments and school or university administration",
    ),
    (
        "Work",
        "colleagues, clients, projects, meetings and other work mail",
    ),
    ("Personal", "friends and family writing to the person"),
    (
        UNSURE,
        "mail that fits none of the others or cannot be told from its sender",
    ),
];

/// The person's organizer settings: the set of folders and edits to the protected list. They
/// belong to the account and travel with it in the synced settings, so every computer keeps the
/// same mail protected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub folders: Vec<String>,
    /// Addresses (`ann@example.com`) and domains (`example.com`, which covers its subdomains)
    /// the person added to the protected list.
    pub protected_add: Vec<String>,
    /// The same, for entries the person removed from the default list.
    pub protected_remove: Vec<String>,
    /// Domains of the person's own school or university, protected like any school.
    pub school_domains: Vec<String>,
    /// When the person last decided about each entry of the two lists above, in Unix seconds.
    #[serde(default)]
    pub protected_at: BTreeMap<String, i64>,
    /// When the person last changed these, in Unix seconds, 0 for the defaults. Of two copies
    /// the newer one gives the folders and the school domains.
    #[serde(default)]
    pub changed: i64,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            folders: DEFAULT_FOLDERS.iter().map(|(n, _)| n.to_string()).collect(),
            protected_add: Vec::new(),
            protected_remove: Vec::new(),
            school_domains: Vec::new(),
            protected_at: BTreeMap::new(),
            changed: 0,
        }
    }
}

impl Config {
    /// The default folders plus the person's own: folders without a special role and without a
    /// path are offered as folders of the plan under their own names.
    // TODO: plan section 36: whether existing folders join the set on their own or the person
    // picks them; for now every plain top-level folder joins.
    pub fn merged_with(existing: &[Folder]) -> Config {
        let mut config = Config::default();
        let unsure = config.folders.pop().expect("the default set is not empty");
        for f in existing {
            let plain = f.role.is_none() && !f.name.contains(['/', '.', '\\']);
            if plain
                && !config.has(&f.name)
                && !f.name.eq_ignore_ascii_case(lazymail_imap::SETTINGS_FOLDER)
            {
                config.folders.push(f.name.clone());
            }
        }
        config.folders.push(unsure);
        config
    }

    pub fn has(&self, name: &str) -> bool {
        self.folders.iter().any(|f| f.eq_ignore_ascii_case(name))
    }

    /// The set's spelling of a name, whatever case it came in.
    pub fn canonical(&self, name: &str) -> Option<&str> {
        self.folders
            .iter()
            .find(|f| f.eq_ignore_ascii_case(name.trim()))
            .map(String::as_str)
    }

    /// What the model is told a folder holds; the person's own folders have only their name.
    pub fn hint(&self, name: &str) -> &str {
        DEFAULT_FOLDERS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, h)| *h)
            .unwrap_or("mail the person keeps there")
    }

    /// Adds a folder before Unsure.
    pub fn add_folder(&mut self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty()
            || name
                .chars()
                .any(|c| c.is_control() || c == '/' || c == '\\')
        {
            return Err(Error::BadFolder(format!(
                "{name:?} is not a usable folder name"
            )));
        }
        if self.has(name) {
            return Err(Error::BadFolder(format!("{name} is already in the plan")));
        }
        let at = self.folders.len().saturating_sub(1);
        self.folders.insert(at, name.to_string());
        Ok(())
    }

    /// Takes a folder out of the set. Its senders have to be handed to another folder by the
    /// caller (`Organizer::remove_folder` does it).
    pub fn remove_folder(&mut self, name: &str) -> Result<()> {
        if name.eq_ignore_ascii_case(UNSURE) {
            return Err(Error::BadFolder(format!("{UNSURE} cannot be removed")));
        }
        let at = self
            .folders
            .iter()
            .position(|f| f.eq_ignore_ascii_case(name))
            .ok_or_else(|| Error::UnknownFolder(name.to_string()))?;
        self.folders.remove(at);
        Ok(())
    }

    pub fn rename_folder(&mut self, old: &str, new: &str) -> Result<()> {
        if old.eq_ignore_ascii_case(UNSURE) {
            return Err(Error::BadFolder(format!("{UNSURE} cannot be renamed")));
        }
        let at = self
            .folders
            .iter()
            .position(|f| f.eq_ignore_ascii_case(old))
            .ok_or_else(|| Error::UnknownFolder(old.to_string()))?;
        let old_name = self.folders.remove(at);
        if let Err(e) = self.add_folder(new) {
            self.folders.insert(at, old_name);
            return Err(e);
        }
        // add_folder put it before Unsure; the renamed folder keeps its place.
        let name = self.folders.remove(self.folders.len() - 2);
        self.folders.insert(at, name);
        Ok(())
    }

    /// Protects an address or a domain, decided at `at` (Unix seconds).
    pub fn protect(&mut self, entry: &str, at: i64) {
        let entry = normal(entry);
        self.protected_remove.retain(|e| *e != entry);
        if !self.protected_add.contains(&entry) {
            self.protected_add.push(entry.clone());
        }
        self.protected_at.insert(entry, at);
    }

    /// Stops protecting an address or a domain, whether the default list or the person's own
    /// addition covered it.
    pub fn unprotect(&mut self, entry: &str, at: i64) {
        let entry = normal(entry);
        self.protected_add.retain(|e| *e != entry);
        if !self.protected_remove.contains(&entry) {
            self.protected_remove.push(entry.clone());
        }
        self.protected_at.insert(entry, at);
    }

    /// Joins this copy of the settings with another one of the same account. The folders and
    /// school domains come from the newer copy; of two copies changed in the same second, the
    /// one whose folders and domains sort higher. The protected list is joined entry by entry: of
    /// two decisions about one entry the later wins, and a tie protects. An edit made on a
    /// device that had not seen the other's changes is not lost, which would let mail the
    /// person protected be moved.
    pub fn merge(&self, other: &Config) -> Config {
        // On a tie both devices take the same copy, whichever of them runs the merge.
        let newer = (other.changed, &other.folders, &other.school_domains)
            > (self.changed, &self.folders, &self.school_domains);
        let mut merged = if newer { other.clone() } else { self.clone() };
        merged.changed = self.changed.max(other.changed);
        let mut entries: Vec<&String> = Vec::new();
        for list in [
            &self.protected_add,
            &self.protected_remove,
            &other.protected_add,
            &other.protected_remove,
        ] {
            for e in list {
                if !entries.contains(&e) {
                    entries.push(e);
                }
            }
        }
        merged.protected_add.clear();
        merged.protected_remove.clear();
        for e in entries {
            let decision = |c: &Config| {
                let at = c.protected_at.get(e).copied().unwrap_or(0);
                if c.protected_add.contains(e) {
                    Some((at, true))
                } else if c.protected_remove.contains(e) {
                    Some((at, false))
                } else {
                    None
                }
            };
            let (at, protected) = decision(self)
                .max(decision(other))
                .expect("listed somewhere");
            if protected {
                merged.protected_add.push(e.clone());
            } else {
                merged.protected_remove.push(e.clone());
            }
            merged.protected_at.insert(e.clone(), at);
        }
        // Devices that hold the same entries in another order must reach the same bytes, or
        // each keeps writing the settings back.
        merged.protected_add.sort();
        merged.protected_remove.sort();
        merged
    }
}

pub(crate) fn normal(entry: &str) -> String {
    entry.trim().trim_start_matches('@').to_lowercase()
}
