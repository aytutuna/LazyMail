use std::collections::HashSet;

use lazymail_store::Store;

use crate::config::{normal, Config};
use crate::error::Result;

/// Why a sender is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Bank,
    Payments,
    Government,
    School,
    /// The person has written to this address.
    WrittenTo,
    /// The person put it on the list.
    Added,
}

const BANKS: &[&str] = &[
    "chase.com",
    "bankofamerica.com",
    "wellsfargo.com",
    "citi.com",
    "citibank.com",
    "capitalone.com",
    "usbank.com",
    "pnc.com",
    "tdbank.com",
    "td.com",
    "rbc.com",
    "rbcroyalbank.com",
    "bmo.com",
    "scotiabank.com",
    "cibc.com",
    "desjardins.com",
    "hsbc.com",
    "barclays.com",
    "barclays.co.uk",
    "lloydsbank.com",
    "natwest.com",
    "santander.com",
    "ing.com",
    "bnpparibas.com",
    "ubs.com",
    "commerzbank.de",
    "revolut.com",
    "monzo.com",
    "tangerine.ca",
];

const PAYMENTS: &[&str] = &[
    "paypal.com",
    "stripe.com",
    "venmo.com",
    "wise.com",
    "squareup.com",
    "cash.app",
    "interac.ca",
    "visa.com",
    "mastercard.com",
    "americanexpress.com",
    "amex.com",
    "klarna.com",
    "adyen.com",
    "payoneer.com",
];

/// Whole labels of a domain that mark a government site (irs.gov, service.gov.uk, impots.gouv.fr).
const GOVERNMENT_LABELS: &[&str] = &["gov", "govt", "gouv", "gob", "mil"];

const GOVERNMENT: &[&str] = &[
    "canada.ca",
    "gc.ca",
    "bund.de",
    "europa.eu",
    "cra-arc.gc.ca",
];

/// Whole labels that mark a school (mit.edu, ox.ac.uk, nsw.edu.au, district.k12.ca.us).
const SCHOOL_LABELS: &[&str] = &["edu", "k12"];

/// Words that mark a bank in a domain's name (mybank.com, banque-exemple.fr).
const BANK_WORDS: &[&str] = &["bank", "banque", "banco", "creditunion"];

/// Words that mark a school in the first label of a domain (university-of-x.org).
const SCHOOL_WORDS: &[&str] = &["university", "universite", "college", "school", "academy"];

fn on_domain(domain: &str, listed: &str) -> bool {
    domain == listed
        || domain
            .strip_suffix(listed)
            .is_some_and(|rest| rest.ends_with('.'))
}

fn domain_of(addr: &str) -> &str {
    addr.rsplit_once('@').map_or(addr, |(_, d)| d)
}

/// The protected list as it stands: the default groups, the people written to, and the
/// person's own edits.
#[derive(Debug, Clone, Default)]
pub struct Protected {
    added: Vec<String>,
    removed: Vec<String>,
    school_domains: Vec<String>,
    written_to: HashSet<String>,
    off: bool,
}

impl Protected {
    /// Reads who the person has written to from the Sent mail in the store.
    pub fn load(config: &Config, store: &Store) -> Result<Protected> {
        let mut written_to = HashSet::new();
        for text in store.sent_recipients()? {
            written_to.extend(addresses(&text));
        }
        Ok(Protected::with(config, written_to))
    }

    pub fn with(config: &Config, written_to: HashSet<String>) -> Protected {
        Protected {
            added: config.protected_add.iter().map(|e| normal(e)).collect(),
            removed: config.protected_remove.iter().map(|e| normal(e)).collect(),
            school_domains: config.school_domains.iter().map(|e| normal(e)).collect(),
            written_to,
            off: false,
        }
    }

    /// Nobody is protected, not even a bank. For measuring how well an engine sorts.
    pub fn nobody() -> Protected {
        Protected {
            off: true,
            ..Protected::default()
        }
    }

    fn listed(list: &[String], addr: &str) -> bool {
        let domain = domain_of(addr);
        list.iter().any(|e| {
            if e.contains('@') {
                e == addr
            } else {
                on_domain(domain, e)
            }
        })
    }

    /// Whether the sender's mail must never be moved, and why.
    pub fn covers(&self, addr: &str) -> Option<Why> {
        if self.off {
            return None;
        }
        let addr = addr.trim().to_lowercase();
        if Self::listed(&self.added, &addr) {
            return Some(Why::Added);
        }
        if Self::listed(&self.removed, &addr) {
            return None;
        }
        if self.written_to.contains(&addr) {
            return Some(Why::WrittenTo);
        }
        let domain = domain_of(&addr);
        let labels: Vec<&str> = domain.split('.').collect();
        if BANKS.iter().any(|d| on_domain(domain, d))
            || labels
                .iter()
                .any(|l| BANK_WORDS.iter().any(|w| l.contains(w)))
        {
            return Some(Why::Bank);
        }
        if PAYMENTS.iter().any(|d| on_domain(domain, d)) {
            return Some(Why::Payments);
        }
        if GOVERNMENT.iter().any(|d| on_domain(domain, d))
            || labels.iter().any(|l| GOVERNMENT_LABELS.contains(l))
        {
            return Some(Why::Government);
        }
        let academic = labels.len() >= 3
            && labels[labels.len() - 2] == "ac"
            && labels[labels.len() - 1].len() == 2;
        let named = labels
            .first()
            .is_some_and(|l| SCHOOL_WORDS.iter().any(|w| l.contains(w)));
        if labels.iter().any(|l| SCHOOL_LABELS.contains(l))
            || academic
            || named
            || self.school_domains.iter().any(|d| on_domain(domain, d))
        {
            return Some(Why::School);
        }
        None
    }
}

/// Domains of the person's own accounts that are schools by the same rules, to hand to
/// `Config::school_domains` the first time.
pub fn school_domains_of(own_addresses: &[String]) -> Vec<String> {
    let defaults = Protected::with(&Config::default(), HashSet::new());
    own_addresses
        .iter()
        .map(|a| a.trim().to_lowercase())
        .filter(|a| defaults.covers(a) == Some(Why::School))
        .map(|a| domain_of(&a).to_string())
        .collect()
}

/// The addresses in a To or Cc text such as `Ann <ann@example.com>, bob@example.org`.
pub fn addresses(text: &str) -> Vec<String> {
    text.split([',', ';'])
        .filter_map(|part| {
            let part = part.trim();
            let addr = match (part.rfind('<'), part.rfind('>')) {
                (Some(a), Some(b)) if a < b => &part[a + 1..b],
                _ => part,
            };
            let addr = addr.trim().trim_matches('"').to_lowercase();
            let ok = addr.matches('@').count() == 1
                && !addr.starts_with('@')
                && !addr.ends_with('@')
                && !addr.contains(char::is_whitespace);
            ok.then_some(addr)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Protected {
        Protected::with(&Config::default(), HashSet::new())
    }

    #[test]
    fn the_default_groups_are_covered() {
        let p = defaults();
        assert_eq!(p.covers("alerts@chase.com"), Some(Why::Bank));
        assert_eq!(p.covers("Info@Email.RBC.com"), Some(Why::Bank));
        assert_eq!(p.covers("noreply@mybank.example"), Some(Why::Bank));
        assert_eq!(p.covers("service@paypal.com"), Some(Why::Payments));
        assert_eq!(p.covers("noreply@irs.gov"), Some(Why::Government));
        assert_eq!(p.covers("x@service.gov.uk"), Some(Why::Government));
        assert_eq!(p.covers("x@servicecanada.gc.ca"), Some(Why::Government));
        assert_eq!(p.covers("registrar@mit.edu"), Some(Why::School));
        assert_eq!(p.covers("a@cs.ox.ac.uk"), Some(Why::School));
        assert_eq!(p.covers("office@university-of-x.org"), Some(Why::School));
        assert_eq!(p.covers("deals@shopmart.example"), None);
        // A look-alike is not the bank.
        assert_eq!(p.covers("x@notchase.com"), None);
        assert_eq!(p.covers("x@ac.uk"), None);
    }

    #[test]
    fn people_written_to_are_protected_by_exact_address() {
        let p = Protected::with(
            &Config::default(),
            addresses("Ann <Ann@Example.com>, \"Lee, Bo\" <bo@example.net>")
                .into_iter()
                .collect(),
        );
        assert_eq!(p.covers("ann@example.com"), Some(Why::WrittenTo));
        assert_eq!(p.covers("bo@example.net"), Some(Why::WrittenTo));
        assert_eq!(p.covers("other@example.com"), None);
    }

    #[test]
    fn the_person_can_add_and_remove() {
        let mut config = Config::default();
        config.protect("@Clinic.example", 1);
        config.unprotect("paypal.com", 1);
        config.unprotect("alerts@chase.com", 1);
        config.school_domains.push("queensu.ca".into());
        let p = Protected::with(&config, HashSet::new());
        assert_eq!(p.covers("nurse@mail.clinic.example"), Some(Why::Added));
        assert_eq!(p.covers("service@paypal.com"), None);
        assert_eq!(p.covers("alerts@chase.com"), None);
        assert_eq!(p.covers("statements@chase.com"), Some(Why::Bank));
        assert_eq!(p.covers("prof@cs.queensu.ca"), Some(Why::School));
        config.protect("paypal.com", 2);
        let p = Protected::with(&config, HashSet::new());
        assert_eq!(p.covers("service@paypal.com"), Some(Why::Added));
    }

    #[test]
    fn address_lists_are_read_loosely() {
        assert_eq!(
            addresses("a@b.c; Name <D@E.F>, junk, @x, y@, two words@x.y"),
            vec!["a@b.c".to_string(), "d@e.f".to_string()]
        );
    }

    #[test]
    fn a_school_account_is_found_among_the_persons_own() {
        let own = vec!["me@gmail.com".to_string(), "me@student.uni.edu".to_string()];
        assert_eq!(school_domains_of(&own), vec!["student.uni.edu".to_string()]);
    }
}
