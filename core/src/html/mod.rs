//! Email HTML made safe to show or to edit: scripts, forms, embedded objects and every other tag
//! outside the allowlist go, links keep only web, mail and phone addresses, and nothing that
//! would load from the network is left in the markup, unless the person has allowed the email's
//! images: then the web addresses of images stay, in image positions only. Images that would have
//! loaded are counted.

mod bound;
mod css;
mod mismatch;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use ammonia::{Builder, Url};

use crate::types::LinkInfo;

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
    pub links: Vec<LinkInfo>,
    /// The email sets text or background colours of its own, in markup or in CSS.
    pub own_colours: bool,
    /// The document was cut where it passed the limits on nesting and tags.
    pub shortened: bool,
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
    clean_with(html, mode, cids, false)
}

/// `images` keeps the web addresses of an email's images (img src and srcset, the background
/// attribute, CSS backgrounds and list images); an email in `Mode::Fragment` never gets them.
pub(crate) fn clean_with(html: &str, mode: Mode, cids: Arc<Cids>, images: bool) -> Cleaned {
    let images = images && mode == Mode::Email;
    let budget = bound::Budget::new();
    let (html, mut shortened) = bound::bound(html, &budget, mode == Mode::Fragment);
    let html = html.as_str();
    let remote = Arc::new(AtomicU32::new(0));
    let colours = Arc::new(AtomicBool::new(false));
    let mut body = Builder::default();
    body.url_schemes(["http", "https", "mailto", "tel", "cid", "data"].into())
        .add_tags(["font", "tfoot"])
        .add_clean_content_tags(["title"])
        .add_generic_attributes(["style", "dir"])
        .add_tag_attributes("img", ["border", "srcset"])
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
    let own = colours.clone();
    let src_remote = AtomicBool::new(false);
    let has_srcset = AtomicBool::new(false);
    body.set_tag_attribute_value("img", "data-end", "");
    body.attribute_filter(move |tag, attr, value| match (tag, attr) {
        ("img", "src") => {
            // Counted once per element, at its end marker below.
            let found = AtomicU32::new(0);
            let kept = image(value, &cids, &found, images);
            src_remote.store(found.load(Ordering::Relaxed) > 0, Ordering::Relaxed);
            kept
        }
        ("img", "srcset") => {
            has_srcset.store(srcset_remote(value), Ordering::Relaxed);
            (images && srcset_kept(value)).then_some(Cow::Borrowed(value))
        }
        // Set on every img, so the filter sees it after the element's own attributes.
        ("img", "data-end") => {
            let remote = src_remote.swap(false, Ordering::Relaxed);
            let srcset = has_srcset.swap(false, Ordering::Relaxed);
            if remote || srcset {
                counter.fetch_add(1, Ordering::Relaxed);
            }
            None
        }
        (_, "background") => {
            if is_remote(value) {
                counter.fetch_add(1, Ordering::Relaxed);
                return (images && is_web(value)).then_some(Cow::Borrowed(value));
            }
            None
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
            let style = css::declarations(value, mode, images);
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
            let sheet = css::sheet(&sheet, images);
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
    Cleaned {
        links,
        anchors,
        html: html_out,
        remote_images: remote.load(Ordering::Relaxed),
        own_colours: colours.load(Ordering::Relaxed),
        shortened,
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

fn image<'a>(src: &'a str, cids: &Cids, remote: &AtomicU32, images: bool) -> Option<Cow<'a, str>> {
    let src = src.trim();
    let lower = src.to_ascii_lowercase();
    if let Some(id) = lower.strip_prefix("cid:") {
        return cids.get(&cid_key(id)).map(|d| Cow::Owned(d.clone()));
    }
    if lower.starts_with("data:image/") {
        return Some(Cow::Owned(src.to_string()));
    }
    if is_remote(&lower) {
        remote.fetch_add(1, Ordering::Relaxed);
        if images && is_web(&lower) {
            return Some(Cow::Borrowed(src));
        }
    }
    None
}

/// A plain http, https or protocol-relative address, the spellings the host reads back as an
/// image source; backslashes and padding are not among them.
fn is_web(src: &str) -> bool {
    let s = src.to_ascii_lowercase();
    s.starts_with("https://") || s.starts_with("http://") || s.starts_with("//")
}

/// Whether a srcset names an image that is not inside the email.
fn srcset_remote(srcset: &str) -> bool {
    srcset_addresses(srcset)
        .iter()
        .any(|a| !(a.starts_with("data:") || a.starts_with("cid:")))
}

/// Whether every address of a srcset is a plain web address or a data: image.
fn srcset_kept(srcset: &str) -> bool {
    srcset_addresses(srcset)
        .iter()
        .all(|a| is_web(a) || a.starts_with("data:image/"))
}

/// The addresses of a srcset in lower case. Candidates are read as a browser does: an address runs
/// to the next space, and one that ends in a comma has no descriptors, so the commas inside a data:
/// address do not split it.
fn srcset_addresses(srcset: &str) -> Vec<String> {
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
        if address.len() == url.len() {
            rest = rest.find(',').map_or("", |i| &rest[i + 1..]);
        }
        out.push(address.to_ascii_lowercase());
    }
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
