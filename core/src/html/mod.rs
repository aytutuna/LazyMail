//! Email HTML made safe to show or to edit: scripts, forms, embedded objects and every other tag
//! outside the allowlist go, links keep only web, mail and phone addresses, and nothing that
//! would load from the network is left in the markup. Images that would have loaded are counted.

mod css;
mod mismatch;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use ammonia::{Builder, Url};
use unicode_general_category::{get_general_category, GeneralCategory};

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

/// The sanitizer's time grows with the square of the nesting depth, and a hostile email can nest
/// every tag it has. A pre-scan cuts the document where tags are nested deeper than this, or where
/// it has more start tags than the second limit, which holds even when closing tags are used to
/// hide the depth from the scan.
const MAX_DEPTH: usize = 512;
const MAX_TAGS: usize = 10_000;
/// Closing tags that match nothing open: each one costs a walk over the whole stack.
const MAX_STRAY_ENDS: usize = 2_000;
/// The parser rebuilds every formatting element still open inside each later block, and merges
/// only copies with identical attributes. Open ones with attributes are limited, and so are all of
/// them, for closing tags the scan reads differently from the parser.
const MAX_OPEN_FORMATTING: usize = 128;
const MAX_FORMATTING: usize = 1_024;

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

const FORMATTING: [&str; 14] = [
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

/// The document up to the tag that goes past the limits, and whether it was cut.
fn limit(html: &str) -> (&str, bool) {
    let b = html.as_bytes();
    let mut open: Vec<(&str, bool)> = Vec::new();
    let (mut tags, mut stray, mut formatting, mut open_formatting) = (0, 0, 0, 0);
    for (i, _) in b.iter().enumerate().filter(|(_, c)| **c == b'<') {
        let closing = b.get(i + 1) == Some(&b'/');
        let start = i + 1 + closing as usize;
        let len = b[start..]
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric())
            .count();
        if len == 0 || !b[start].is_ascii_alphabetic() {
            continue;
        }
        let name = &html[start..start + len];
        if closing {
            if let Some(at) = open.iter().rposition(|o| o.0.eq_ignore_ascii_case(name)) {
                open_formatting -= open[at..].iter().filter(|o| o.1).count();
                open.truncate(at);
            } else {
                stray += 1;
                if stray > MAX_STRAY_ENDS {
                    return (&html[..i], true);
                }
            }
            continue;
        }
        tags += 1;
        let attributed = FORMATTING.iter().any(|f| f.eq_ignore_ascii_case(name))
            && b.get(start + len).is_some_and(u8::is_ascii_whitespace);
        if attributed {
            formatting += 1;
            open_formatting += 1;
        }
        if !VOID.iter().any(|v| v.eq_ignore_ascii_case(name)) {
            open.push((name, attributed));
        }
        if tags > MAX_TAGS
            || open.len() > MAX_DEPTH
            || open_formatting > MAX_OPEN_FORMATTING
            || formatting > MAX_FORMATTING
        {
            return (&html[..i], true);
        }
    }
    (html, false)
}

/// Characters that draw nothing of their own, so they neither end a run of marks nor count in it.
fn invisible(c: char) -> bool {
    matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
        || get_general_category(c) == GeneralCategory::Format
}

/// Bidi embeddings, overrides and isolates go, since an unterminated one would reorder the text
/// that follows the quote on the same line.
fn strip_bidi(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

/// At most two combining marks in a row (precomposed Vietnamese needs no more when written in
/// parts), so one letter cannot grow into a tower of marks.
fn cap_marks(text: &str) -> String {
    let mut run = 0;
    text.chars()
        .filter(|&c| {
            if invisible(c) {
                true
            } else if matches!(
                get_general_category(c),
                GeneralCategory::NonspacingMark
                    | GeneralCategory::SpacingMark
                    | GeneralCategory::EnclosingMark
            ) {
                run += 1;
                run <= 2
            } else {
                run = 0;
                true
            }
        })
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
    let (html, shortened) = limit(html);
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
            let kept = image(value, &cids, &found);
            src_remote.store(found.load(Ordering::Relaxed) > 0, Ordering::Relaxed);
            kept
        }
        ("img", "srcset") => {
            has_srcset.store(srcset_remote(value), Ordering::Relaxed);
            None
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
            let style = css::declarations(value, mode);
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
            let sheet = css::sheet(&sheet);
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
        cap_marks(&strip_bidi(&body_html))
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

/// The text of an email's HTML: tags gone, blocks and line breaks kept as lines.
pub(crate) fn to_text(html: &str) -> String {
    let (html, _) = limit(html);
    let mut b = Builder::empty();
    b.generic_attributes(HashSet::new())
        .add_clean_content_tags(["title"])
        .add_tags([
            "br", "p", "div", "li", "tr", "td", "th", "h1", "h2", "h3", "h4", "h5", "h6",
        ]);
    let mut s = b.clean(html).to_string();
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

fn image<'a>(src: &'a str, cids: &Cids, remote: &AtomicU32) -> Option<Cow<'a, str>> {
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
    }
    None
}

/// Whether a srcset names an image that is not inside the email. Candidates are read as a browser
/// does: an address runs to the next space, and one that ends in a comma has no descriptors, so
/// the commas inside a data: address do not split it.
fn srcset_remote(srcset: &str) -> bool {
    let mut rest = srcset;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            return false;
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
        let lower = address.to_ascii_lowercase();
        if !(lower.starts_with("data:") || lower.starts_with("cid:")) {
            return true;
        }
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
