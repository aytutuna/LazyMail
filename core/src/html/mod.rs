//! Email HTML made safe to show or to edit: scripts, forms, embedded objects and every other tag
//! outside the allowlist go, links keep only web, mail and phone addresses, and nothing that
//! would load from the network is left in the markup. Images that would have loaded are counted.

mod bound;
mod css;
mod mismatch;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use ammonia::{Builder, Url};

use crate::types::LinkInfo;

/// Most distinct `scheme://host[:port]` sources one email may list; the allowed sources end up in
/// a content-policy header.
const MAX_SOURCES: usize = 256;

/// The image addresses of one email, from at most `MAX_SOURCES` distinct sources.
#[derive(Default)]
pub(super) struct Found {
    list: Vec<String>,
    sources: HashSet<String>,
}

impl Found {
    /// Lists the addresses together, or none of them when they would pass the limit.
    pub(super) fn admit(&mut self, urls: &[String]) -> bool {
        let new: HashSet<String> = urls
            .iter()
            .filter_map(|u| Url::parse(u).ok())
            .map(|u| u.origin().ascii_serialization())
            .filter(|s| !self.sources.contains(s))
            .collect();
        if self.sources.len() + new.len() > MAX_SOURCES {
            return false;
        }
        self.sources.extend(new);
        self.list.extend_from_slice(urls);
        true
    }
}

/// Images that arrive with the email, by content id in lower case, as data: URLs.
pub(crate) type Cids = HashMap<String, String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A whole email: its style blocks, classes and ids stay.
    Email,
    /// Something pasted into an editor, or quoted in a reply: the part may only style itself.
    Fragment,
}

/// Where a rewritten link points: the host that serves the email, then the link's number.
const LINK_HOST: &str = "https://mail.alazy.invalid/l/";

pub(crate) struct Cleaned {
    /// With the links' real addresses.
    pub html: String,
    pub remote_images: u32,
    /// Tracking pixels, which are never kept or listed.
    pub trackers: u32,
    /// Where the images that were counted would load from, as the browser writes them: img src and
    /// srcset, the background attribute and CSS url() in image properties, http and https only.
    /// Listed whether or not they were let through, from at most 256 distinct sources; images
    /// from further sources are counted but neither listed nor kept.
    pub image_addresses: Vec<String>,
    pub links: Vec<LinkInfo>,
    /// The email sets text or background colours of its own, in markup or in CSS.
    pub own_colours: bool,
    /// The document was cut where it passed the limits on nesting and tags.
    pub shortened: bool,
    /// The content ids, as `cid_key` writes them, whose pictures ended up in `html`.
    pub cids_used: HashSet<String>,
    /// The value of each anchor's href in `html` and the index of its link in `links`.
    anchors: Vec<(Range<usize>, usize)>,
}

impl Cleaned {
    /// The HTML with every href rewritten to `LINK_HOST` and the number of its entry in `links`,
    /// so the real addresses leave the document.
    pub fn with_link_slots(&self) -> String {
        let mut out = String::with_capacity(self.html.len());
        let mut at = 0;
        for (span, n) in &self.anchors {
            out.push_str(&self.html[at..span.start]);
            out.push_str(LINK_HOST);
            out.push_str(&n.to_string());
            at = span.end;
        }
        out.push_str(&self.html[at..]);
        out
    }
}

/// Bidi embeddings, overrides and isolates go, since an unterminated one would reorder the text
/// that follows the quote on the same line.
fn strip_bidi(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

/// A font size above 5 (32px in the browsers' table) is read as 5, in the plain and the relative
/// form, so quoted text stays within what the style rules allow.
fn font_size(value: &str) -> Option<Cow<'_, str>> {
    let v = value.trim();
    let (sign, digits) = match v.as_bytes().first()? {
        b'+' => (1, &v[1..]),
        b'-' => (-1, &v[1..]),
        _ => (0, v),
    };
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    let n: i64 = digits[..end].parse().ok().or((end > 0).then_some(1000))?;
    let size = if sign == 0 { n } else { 3 + sign * n };
    Some(if size > 5 {
        Cow::Borrowed("5")
    } else {
        Cow::Borrowed(value)
    })
}

pub(crate) fn clean(html: &str, mode: Mode, cids: Arc<Cids>) -> Cleaned {
    run(html, mode, cids, false, false, bound::Budget::new())
}

/// An email's HTML, with its remote images kept in the markup when `images` is set. Only the image
/// positions change: no script, frame, link target, form, import or font comes back. `strict`
/// also drops the images of style rules that load only on hover, click or print, uncounted.
pub(crate) fn clean_email(html: &str, cids: Arc<Cids>, images: bool, strict: bool) -> Cleaned {
    run(
        html,
        Mode::Email,
        cids,
        images,
        strict,
        bound::Budget::new(),
    )
}

fn run(
    html: &str,
    mode: Mode,
    cids: Arc<Cids>,
    images: bool,
    strict: bool,
    budget: bound::Budget,
) -> Cleaned {
    let images = images && mode == Mode::Email;
    let found = Arc::new(Mutex::new(Found::default()));
    let (html, mut shortened) = bound::bound(html, &budget, mode == Mode::Fragment);
    let html = html.as_str();
    let remote = Arc::new(AtomicU32::new(0));
    let trackers = Arc::new(AtomicU32::new(0));
    let used = Arc::new(Mutex::new(HashSet::new()));
    let colours = Arc::new(AtomicBool::new(false));
    let mut body = Builder::default();
    body.url_schemes(["http", "https", "mailto", "tel", "cid", "data"].into())
        .add_tags(["font", "tfoot"])
        .add_clean_content_tags(["title"])
        .add_generic_attributes(["style", "dir"])
        .add_tag_attributes("img", ["border", "srcset", "data-tracker"])
        .add_tag_attributes("font", ["color", "face", "size"])
        .add_tag_attributes(
            "table",
            [
                "background",
                "bgcolor",
                "border",
                "cellpadding",
                "cellspacing",
                "width",
                "height",
            ],
        )
        .add_tag_attributes("tr", ["background", "bgcolor", "valign"])
        .add_tag_attributes(
            "td",
            [
                "background",
                "bgcolor",
                "valign",
                "width",
                "height",
                "nowrap",
            ],
        )
        .add_tag_attributes(
            "th",
            [
                "background",
                "bgcolor",
                "valign",
                "width",
                "height",
                "nowrap",
            ],
        );
    match mode {
        Mode::Email => {
            body.add_tags(["big"])
                .add_generic_attributes(["class", "id"]);
            // A closed details keeps its content unrendered until a click, so its images would load then.
            if strict {
                body.rm_tags(["details", "summary"]);
            }
        }
        // Their text stays; nested, they would grow it without limit.
        Mode::Fragment => {
            body.rm_tags(["small", "h1", "h2", "h3", "h4", "h5", "h6"]);
            // Their align attribute floats the box beside the person's own lines.
            for tag in ["img", "table", "td", "th", "hr"] {
                body.rm_tag_attributes(tag, ["align"]);
            }
        }
    }
    let counter = remote.clone();
    let pixels = trackers.clone();
    let own = colours.clone();
    let seen = found.clone();
    let cid_used = used.clone();
    let src_remote = AtomicBool::new(false);
    let has_srcset = AtomicBool::new(false);
    body.set_tag_attribute_value("img", "data-end", "");
    body.attribute_filter(move |tag, attr, value| match (tag, attr) {
        ("img", "src") => {
            // Counted once per element, at its end marker below.
            let counted = AtomicU32::new(0);
            let kept = image(value, &cids, &counted, &seen, &cid_used, images);
            src_remote.store(counted.load(Ordering::Relaxed) > 0, Ordering::Relaxed);
            kept
        }
        ("img", "srcset") => {
            let (kept, addresses) =
                srcset_images(value, |u| seen.lock().unwrap().admit(&[u.to_string()]));
            has_srcset.store(!addresses.is_empty(), Ordering::Relaxed);
            kept.filter(|_| images).map(Cow::Owned)
        }
        // Set on every img, so the filter sees it after the element's own attributes.
        ("img", "data-tracker") => {
            pixels.fetch_add(1, Ordering::Relaxed);
            None
        }
        ("img", "data-end") => {
            let remote = src_remote.swap(false, Ordering::Relaxed);
            let srcset = has_srcset.swap(false, Ordering::Relaxed);
            if remote || srcset {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            None
        }
        (_, "background") => {
            let url = web_url(value)?;
            counter.fetch_add(1, Ordering::Relaxed);
            let listed = seen.lock().unwrap().admit(&[url.to_string()]);
            let kept = images && listed;
            if kept {
                // A picture behind the text can be any shade, so the page stops forcing dark.
                own.store(true, Ordering::Relaxed);
            }
            kept.then(|| Cow::Owned(url.into()))
        }
        ("a", "href") => link(value),
        ("font", "size") if mode == Mode::Fragment => font_size(value),
        (_, "bgcolor") | ("font", "color") => {
            if !value.trim().is_empty() {
                own.store(true, Ordering::Relaxed);
            }
            Some(Cow::Borrowed(value))
        }
        (_, "style") => {
            let style = css::declarations(value, mode, images, &seen);
            counter.fetch_add(style.remote, Ordering::Relaxed);
            if style.colour {
                own.store(true, Ordering::Relaxed);
            }
            (!style.text.is_empty()).then_some(Cow::Owned(style.text))
        }
        _ => Some(Cow::Borrowed(value)),
    });
    let mut html_out = String::new();
    if mode == Mode::Email && html.to_ascii_lowercase().contains("<style") {
        for sheet in style_blocks(html) {
            let sheet = css::sheet(&sheet, images, strict, &found);
            remote.fetch_add(sheet.remote, Ordering::Relaxed);
            if sheet.colour {
                colours.store(true, Ordering::Relaxed);
            }
            html_out.push_str("<style>");
            html_out.push_str(&sheet.text);
            html_out.push_str("</style>");
        }
    }
    let body_html = body.clean(html).to_string();
    html_out.push_str(&if mode == Mode::Fragment {
        let (done, cut) = bound::finish(&body_html);
        shortened |= cut;
        strip_bidi(&done)
    } else {
        body_html
    });
    let (links, anchors) = links(&html_out);
    let mut image_addresses = std::mem::take(&mut found.lock().unwrap().list);
    let mut once = HashSet::new();
    image_addresses.retain(|a| once.insert(a.clone()));
    let cids_used = std::mem::take(&mut *used.lock().unwrap());
    Cleaned {
        image_addresses,
        links,
        anchors,
        html: html_out,
        remote_images: remote.load(Ordering::Relaxed),
        trackers: trackers.load(Ordering::Relaxed),
        own_colours: colours.load(Ordering::Relaxed),
        shortened,
        cids_used,
    }
}

/// The most addresses made into links; the rest of a text stays as it is.
const MAX_TEXT_LINKS: usize = 2000;

/// An email that came as text only, as HTML for the same cleaning: lines kept, web addresses made
/// into links.
pub(crate) fn text_to_html(text: &str) -> String {
    let mut out =
        String::from("<div style=\"white-space:pre-wrap;font-family:system-ui,sans-serif\">");
    let mut rest = text;
    let mut made = 0;
    // One pass: each step moves past the "http" it found, so no stretch of text is searched twice.
    while made < MAX_TEXT_LINKS {
        let Some(at) = rest.find("http") else { break };
        let tail = &rest[at..];
        let scheme = if tail.starts_with("https://") {
            8
        } else if tail.starts_with("http://") {
            7
        } else {
            push_escaped(&mut out, &rest[..at + 4]);
            rest = &tail[4..];
            continue;
        };
        push_escaped(&mut out, &rest[..at]);
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"'))
            .unwrap_or(tail.len());
        let url = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '\'']);
        if url.len() <= scheme {
            push_escaped(&mut out, &tail[..scheme]);
            rest = &tail[scheme..];
            continue;
        }
        out.push_str("<a href=\"");
        push_escaped(&mut out, url);
        out.push_str("\">");
        push_escaped(&mut out, url);
        out.push_str("</a>");
        made += 1;
        rest = &tail[url.len()..];
    }
    push_escaped(&mut out, rest);
    out.push_str("</div>");
    out
}

fn push_escaped(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// The text of an email's HTML: tags gone, blocks and line breaks kept as lines.
pub(crate) fn to_text(html: &str) -> String {
    let (html, _) = bound::bound(html, &bound::Budget::new(), false);
    let mut b = Builder::empty();
    b.generic_attributes(HashSet::new())
        .add_clean_content_tags(["title"])
        .add_tags([
            "br", "p", "div", "li", "tr", "td", "th", "h1", "h2", "h3", "h4", "h5", "h6",
        ]);
    let mut s = b.clean(&html).to_string();
    for t in [
        "<br>", "</p>", "</div>", "</li>", "</tr>", "</h1>", "</h2>", "</h3>", "</h4>", "</h5>",
        "</h6>",
    ] {
        s = s.replace(t, "\n");
    }
    s = s.replace("</td>", " ").replace("</th>", " ");
    let mut stripped = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => stripped.push(c),
            _ => {}
        }
    }
    let mut text = String::new();
    let mut blank = 0;
    for line in unescape(&stripped).lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        blank = if line.is_empty() { blank + 1 } else { 0 };
        if blank <= 1 {
            text.push_str(&line);
            text.push('\n');
        }
    }
    text.trim().to_string()
}

/// The text of every style element, found by a pass that keeps nothing else, with its media
/// condition wrapped around it when it is a plain one. The sanitizer itself, not a scan of the
/// input, decides what is a style element and what is only text that looks like one.
fn style_blocks(html: &str) -> Vec<String> {
    let mut only_styles = Builder::empty();
    only_styles
        .rm_clean_content_tags(["style"])
        .add_tags(["style"])
        .generic_attributes(HashSet::new())
        .add_tag_attributes("style", ["media"]);
    let kept = only_styles.clean(html).to_string();
    let mut out = Vec::new();
    let mut rest = kept.as_str();
    while let Some(i) = rest.find("<style") {
        rest = &rest[i + "<style".len()..];
        let Some(open) = rest.find('>') else { break };
        let attrs = &rest[..open];
        rest = &rest[open + 1..];
        let end = rest.find("</style>").unwrap_or(rest.len());
        let sheet = &rest[..end];
        rest = &rest[(end + "</style>".len()).min(rest.len())..];
        let media = attrs
            .trim()
            .strip_prefix("media=\"")
            .and_then(|m| m.strip_suffix('"'))
            .map(str::trim);
        match media {
            None if attrs.trim().is_empty() => out.push(sheet.to_string()),
            Some(m) if plain_media(m) => out.push(format!("@media {m} {{ {sheet} }}")),
            Some("") => out.push(sheet.to_string()),
            _ => {}
        }
    }
    out
}

fn plain_media(m: &str) -> bool {
    !m.is_empty()
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || " ():,-.".contains(c))
}

fn image<'a>(
    src: &'a str,
    cids: &Cids,
    remote: &AtomicU32,
    found: &Mutex<Found>,
    used: &Mutex<HashSet<String>>,
    keep: bool,
) -> Option<Cow<'a, str>> {
    let src = src.trim();
    let lower = src.to_ascii_lowercase();
    if let Some(id) = lower.strip_prefix("cid:") {
        let key = cid_key(id);
        let data = cids.get(&key)?;
        used.lock().unwrap().insert(key);
        return Some(Cow::Owned(data.clone()));
    }
    if lower.starts_with("data:image/") {
        return Some(Cow::Owned(src.to_string()));
    }
    let url = web_url(src)?;
    remote.fetch_add(1, Ordering::Relaxed);
    let listed = found.lock().unwrap().admit(&[url.to_string()]);
    (keep && listed).then(|| Cow::Owned(url.into()))
}

/// The candidates of a srcset as a browser reads them: an address runs to the next space, and one
/// that ends in a comma has no descriptors, so the commas inside a data: address do not split it.
fn srcset_candidates(srcset: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = srcset;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            return out;
        }
        let end = rest
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let (url, after) = rest.split_at(end);
        rest = after;
        let address = url.trim_end_matches(',');
        let mut descriptor = "";
        if address.len() == url.len() {
            let stop = rest.find(',').unwrap_or(rest.len());
            descriptor = rest[..stop].trim();
            rest = &rest[(stop + 1).min(rest.len())..];
        }
        out.push((address, descriptor));
    }
}

/// A srcset cut down to its web candidates, each written as the browser will request it, and
/// their addresses. A candidate the browser would drop, or whose descriptor is not a plain width
/// or density, is dropped.
fn srcset_images(
    srcset: &str,
    mut admit: impl FnMut(&str) -> bool,
) -> (Option<String>, Vec<String>) {
    let mut kept = Vec::new();
    let mut addresses = Vec::new();
    for (address, descriptor) in srcset_candidates(srcset) {
        let number = descriptor.strip_suffix(['x', 'w']).unwrap_or(descriptor);
        let plain = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        if !descriptor.is_empty() && !plain {
            continue;
        }
        let Some(url) = web_url(address) else {
            continue;
        };
        let url = String::from(url);
        // A trailing comma would end the candidate early.
        if url.ends_with(',') {
            continue;
        }
        addresses.push(url.clone());
        if admit(&url) {
            kept.push(format!("{url} {descriptor}").trim_end().to_string());
        }
    }
    ((!kept.is_empty()).then(|| kept.join(", ")), addresses)
}

/// An address on the web: http or https, written out in full with a host, in the form the browser
/// will request it, with http upgraded to https. `//host/page` and its backslash forms are read
/// from the app's https page as `https://host/page`; `https:page` is not an address.
pub(super) fn web_url(src: &str) -> Option<Url> {
    let url = parse_web(src)?;
    (url.username().is_empty() && url.password().is_none() && public_host(&url)).then_some(url)
}

fn parse_web(src: &str) -> Option<Url> {
    let s: String = src
        .trim_matches(|c| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let lower = s.to_ascii_lowercase();
    let slashes = |t: &str| t.starts_with(['/', '\\']) && t[1..].starts_with(['/', '\\']);
    // The URL parser of a page served over https reads a backslash as a slash.
    let after_scheme = lower
        .strip_prefix("https:")
        .or_else(|| lower.strip_prefix("http:"));
    let s = if slashes(&s) {
        format!("https:{s}")
    } else if after_scheme.is_some_and(slashes) {
        s
    } else {
        return None;
    };
    let mut url = Url::parse(&s).ok()?;
    // As Chrome does for an image on a page served over https; nothing goes out over plain http.
    if url.scheme() == "http" {
        url.set_scheme("https").ok()?;
    }
    Some(url)
}

/// A host the open internet can name. Addresses on the reader's own machine or network are not
/// images, they are requests to a router or a local service, so they are never listed or kept.
fn public_host(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.');
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => public_v4(a),
        Ok(IpAddr::V6(a)) => match embedded_v4(a) {
            Some(v4) => public_v4(v4),
            None => {
                let [first, second, third, ..] = a.segments();
                !(a.is_loopback()
                    || (first, second, third) == (0x64, 0xff9b, 1)
                    || a.is_unspecified()
                    || a.is_multicast()
                    || first & 0xfe00 == 0xfc00
                    || first & 0xffc0 == 0xfe80
                    || first & 0xffc0 == 0xfec0)
            }
        },
        Err(_) => {
            // A name without a dot, or ending in one networks use for themselves, is not on the
            // open internet.
            const LOCAL: [&str; 8] = [
                ".localhost",
                ".local",
                ".lan",
                ".internal",
                ".intranet",
                ".home.arpa",
                ".home",
                ".localdomain",
            ];
            host.contains('.') && !LOCAL.iter().any(|s| host.ends_with(s))
        }
    }
}

/// The IPv4 address an IPv6 one carries: mapped, compatible, NAT64 or 6to4.
fn embedded_v4(a: Ipv6Addr) -> Option<Ipv4Addr> {
    let s = a.segments();
    let [hi, lo] = [s[6], s[7]].map(u16::to_be_bytes);
    let low = Ipv4Addr::new(hi[0], hi[1], lo[0], lo[1]);
    match s {
        [0, 0, 0, 0, 0, 0xffff | 0, ..] | [0x64, 0xff9b, 0, 0, 0, 0, ..] => Some(low),
        [0x2002, a, b, ..] => {
            let [a, b] = [a, b].map(u16::to_be_bytes);
            Some(Ipv4Addr::new(a[0], a[1], b[0], b[1]))
        }
        _ => None,
    }
}

fn public_v4(a: Ipv4Addr) -> bool {
    let [x, y, z, _] = a.octets();
    !(a.is_loopback()
        || a.is_private()
        || a.is_link_local()
        || a.is_unspecified()
        || a.is_multicast()
        || x == 0
        || x >= 240
        || (x == 100 && (64..128).contains(&y))
        || (x == 198 && (18..20).contains(&y))
        || [x, y, z] == [192, 0, 0])
}

/// An address on the network, as opposed to one inside the email or the document. Browsers read
/// a leading pair of slashes or backslashes, mixed or not, alike.
fn is_remote(src: &str) -> bool {
    let s = src.trim_matches(|c| c <= ' ').to_ascii_lowercase();
    // The URL parser keeps other whitespace, so the address is relative to the page.
    s.starts_with(char::is_whitespace)
        || s.starts_with("http:")
        || s.starts_with("https:")
        || s.starts_with(['/', '\\']) && s[1..].starts_with(['/', '\\'])
}

/// Only web, mail and phone links stay; `data:`, `cid:`, `file:`, `javascript:` and relative
/// addresses have no place in a link. The address is written as the browser will read it: tabs
/// and line breaks gone, backslashes as slashes, the host in punycode.
fn link(href: &str) -> Option<Cow<'_, str>> {
    let url = Url::parse(href).ok()?;
    matches!(url.scheme(), "http" | "https" | "mailto" | "tel").then(|| Cow::Owned(url.into()))
}

/// The content ids the HTML points at with `cid:` addresses, as `cid_key` writes them.
pub(crate) fn cid_references(html: &str) -> HashSet<String> {
    let lower = html.to_ascii_lowercase();
    let mut out = HashSet::new();
    let mut rest = lower.as_str();
    while let Some(i) = rest.find("cid:") {
        rest = &rest[i + 4..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | '<' | ','))
            .unwrap_or(rest.len());
        out.insert(cid_key(&rest[..end]));
    }
    out
}

/// The key of a content id: percent escapes undone, lower case.
pub(crate) fn cid_key(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (
            b[i],
            b.get(i + 1).and_then(|c| hex(*c)),
            b.get(i + 2).and_then(|c| hex(*c)),
        ) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_lowercase()
}

/// The links of cleaned markup, and where each anchor's href sits in it. The sanitizer writes
/// every attribute value in double quotes, so reading it back needs no more than quotes and tags.
fn links(html: &str) -> (Vec<LinkInfo>, Vec<(Range<usize>, usize)>) {
    let mut out: Vec<LinkInfo> = Vec::new();
    let mut anchors = Vec::new();
    let mut open: Option<(String, String, Range<usize>)> = None;
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        if let Some((_, text, _)) = &mut open {
            text.push_str(&unescape(&rest[..i]));
        }
        rest = &rest[i + 1..];
        let at = html.len() - rest.len();
        let (closing, tag_end) = (rest.starts_with('/'), tag_end(rest));
        let tag = rest[..tag_end].trim_start_matches('/');
        let name_end = tag
            .find(|c: char| c.is_whitespace() || c == '/')
            .unwrap_or(tag.len());
        let name = &tag[..name_end];
        if closing {
            if name == "a" {
                if let Some((url, text, span)) = open.take() {
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    let n = match out.iter().position(|l| l.url == url && l.text == text) {
                        Some(n) => n,
                        None => {
                            let mismatch = mismatch::mismatch(&url, &text);
                            out.push(LinkInfo {
                                url,
                                text,
                                mismatch,
                            });
                            out.len() - 1
                        }
                    };
                    anchors.push((span, n));
                }
            }
        } else if name == "a" {
            let attrs = at + name_end;
            open = attribute(&tag[name_end..], "href")
                .map(|(h, r)| (h, String::new(), attrs + r.start..attrs + r.end));
        }
        rest = &rest[(tag_end + 1).min(rest.len())..];
        if !closing && name == "style" {
            rest = &rest[rest.find("</style>").unwrap_or(rest.len())..];
        }
    }
    (out, anchors)
}

/// Where the tag at the start of `s` ends: its `>` outside quoted values.
fn tag_end(s: &str) -> usize {
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '>' if !quoted => return i,
            _ => {}
        }
    }
    s.len()
}

/// The value of an attribute and where it sits in `attrs`, between its quotes.
fn attribute(attrs: &str, name: &str) -> Option<(String, Range<usize>)> {
    let mut rest = attrs;
    while let Some(eq) = rest.find("=\"") {
        let key = rest[..eq].rsplit(char::is_whitespace).next().unwrap_or("");
        let value_end = rest[eq + 2..].find('"')? + eq + 2;
        if key == name {
            let at = attrs.len() - rest.len();
            return Some((
                unescape(&rest[eq + 2..value_end]),
                at + eq + 2..at + value_end,
            ));
        }
        rest = &rest[value_end + 1..];
    }
    None
}

fn unescape(s: &str) -> String {
    s.replace("&nbsp;", "\u{a0}")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests;
