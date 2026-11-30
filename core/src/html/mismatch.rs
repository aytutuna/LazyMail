//! Whether the text of a link names another site than the link goes to.

use ammonia::Url;

/// Endings a bare word needs before it counts as a site name. File names such as invoice.pdf,
/// Q3-report.xlsx and node.js end in letters that are not on it.
const TLDS: &[&str] = &[
    "com", "net", "org", "edu", "gov", "mil", "int", "info", "biz", "io", "co", "ai", "app", "dev",
    "me", "us", "ca", "uk", "de", "fr", "es", "it", "nl", "se", "no", "fi", "dk", "ch", "at", "be",
    "pl", "ru", "jp", "cn", "kr", "in", "au", "nz", "br", "mx", "tr", "eu", "tv", "xyz", "online",
    "site", "store", "tech", "shop", "cloud", "email", "link", "live", "news",
];

/// True when `text` names a site and none of the sites it names is the one `url` goes to or one
/// of that site's subdomains. Only web links are compared.
pub(super) fn mismatch(url: &str, text: &str) -> bool {
    let Some(target) = web_host(url) else {
        return false;
    };
    let shown: Vec<String> = text.split_whitespace().filter_map(site).collect();
    !shown.is_empty()
        && !shown
            .iter()
            .any(|s| target == *s || target.ends_with(&format!(".{s}")))
}

fn web_host(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| host_of(&url))?
}

fn host_of(url: &Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.');
    Some(host.strip_prefix("www.").unwrap_or(host).to_string())
}

/// The host a word names, when it reads as a site: it has a web scheme or starts with www., or
/// its last label is a known top-level domain.
fn site(word: &str) -> Option<String> {
    let word = word
        .trim_matches(|c: char| "()[]<>\"',;:!?".contains(c))
        .trim_end_matches('.');
    let lower = word.to_ascii_lowercase();
    let scheme = lower.starts_with("http://") || lower.starts_with("https://");
    let bare = if scheme {
        word.to_string()
    } else {
        format!("https://{word}")
    };
    let url = Url::parse(&bare).ok()?;
    let host = host_of(&url)?;
    if !host.contains('.') {
        return scheme.then_some(host);
    }
    let named = scheme
        || lower.starts_with("www.")
        || (!word.contains('@')
            && host
                .rsplit('.')
                .next()
                .is_some_and(|tld| TLDS.contains(&tld)));
    named.then_some(host)
}
