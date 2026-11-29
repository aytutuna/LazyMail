use std::collections::HashSet;

use lazymail_store::Message;
use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Messages kept in the record; older ones fall into the floor.
const KEEP: usize = 2000;

/// The mail the rules have been through, kept in the synced settings so another computer that
/// takes over does not run them again. A device's own marker counts rows of its own store; this
/// one names the messages themselves.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Done {
    /// Mail dated this or earlier has been through the rules, or was there before they ran.
    floor: i64,
    /// Message-IDs and dates of what was run since, oldest first.
    ids: Vec<(String, i64)>,
    #[serde(skip)]
    seen: HashSet<String>,
    #[serde(skip)]
    pub(crate) dirty: bool,
}

pub(crate) fn setting_key(address: &str) -> String {
    format!("rules.done.{address}")
}

/// What names a message across devices.
pub(crate) fn key(m: &Message) -> String {
    m.message_id
        .clone()
        .unwrap_or_else(|| format!("{}|{}|{}", m.from_addr, m.date, m.subject))
}

impl Done {
    /// A record for mail that is there now, which the rules leave alone.
    pub(crate) fn starting_at(floor: i64) -> Done {
        Done {
            floor,
            dirty: true,
            ..Done::default()
        }
    }

    pub(crate) fn parse(json: &str) -> Result<Done> {
        let mut d: Done = serde_json::from_str(json)?;
        d.seen = d.ids.iter().map(|(k, _)| k.clone()).collect();
        Ok(d)
    }

    pub(crate) fn to_json(&self) -> String {
        serde_json::to_string(self).expect("plain data")
    }

    pub(crate) fn floor(&self) -> i64 {
        self.floor
    }

    pub(crate) fn has(&self, m: &Message) -> bool {
        m.date <= self.floor || self.seen.contains(&key(m))
    }

    pub(crate) fn add(&mut self, m: &Message) {
        if self.seen.insert(key(m)) {
            self.ids.push((key(m), m.date));
        }
        if self.ids.len() > KEEP {
            let drop = self.ids.len() - KEEP;
            for (k, date) in self.ids.drain(..drop) {
                self.seen.remove(&k);
                self.floor = self.floor.max(date);
            }
        }
        self.dirty = true;
    }
}
