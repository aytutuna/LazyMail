//! Style sheets and style attributes from email, cut down so that nothing in them loads from the
//! network. The host blocks requests as well; this keeps the count of blocked images right and
//! the markup free of references.

/// Where a piece of CSS ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Semi,
    Open,
    Close,
    Eof,
}

struct Piece<'a> {
    text: &'a str,
    end: End,
}

/// Splits at `;`, `{` and `}` that are outside strings and parentheses.
fn pieces(css: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0usize, None);
    let mut chars = css.char_indices();
    while let Some((i, c)) = chars.next() {
        let end = match c {
            '\\' => {
                chars.next();
                continue;
            }
            _ if quote == Some(c) => {
                quote = None;
                continue;
            }
            _ if quote.is_some() => continue,
            '"' | '\'' => {
                quote = Some(c);
                continue;
            }
            '(' => {
                depth += 1;
                continue;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                continue;
            }
            ';' if depth == 0 => End::Semi,
            '{' if depth == 0 => End::Open,
            '}' if depth == 0 => End::Close,
            _ => continue,
        };
        out.push(Piece {
            text: &css[start..i],
            end,
        });
        start = i + 1;
    }
    if !css[start..].trim().is_empty() {
        out.push(Piece {
            text: &css[start..],
            end: End::Eof,
        });
    }
    out
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The text as a browser reads it for names and functions: escapes decoded, ASCII lower case.
fn normalise(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c.to_ascii_lowercase());
            continue;
        }
        let mut hex = String::new();
        while hex.len() < 6 && chars.peek().is_some_and(char::is_ascii_hexdigit) {
            hex.push(chars.next().unwrap());
        }
        if hex.is_empty() {
            if let Some(next) = chars.next() {
                out.push(next.to_ascii_lowercase());
            }
            continue;
        }
        if chars.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            chars.next();
        }
        let c = u32::from_str_radix(&hex, 16)
            .ok()
            .and_then(char::from_u32)
            .filter(|&c| c != '\0')
            .unwrap_or('\u{fffd}');
        out.push(c.to_ascii_lowercase());
    }
    out
}

const FUNCTIONS: [&str; 4] = ["image(", "image-set(", "cross-fade(", "src("];
const BANNED: [&str; 7] = [
    "expression(",
    "javascript:",
    "vbscript:",
    "behavior",
    "binding",
    "@import",
    "@namespace",
];

/// What the text would load: every `url(` that is not a data image, and the other functions that
/// take an address, as (references dropped, of them those that point at the network). An
/// address inside the email (`cid:`) or inside the document (`#mask`) is dropped without
/// being counted.
fn images(norm: &str) -> (u32, u32) {
    let (mut all, mut remote) = (0, 0);
    for (i, _) in norm.match_indices("url(") {
        let target = norm[i + 4..].trim_start().trim_start_matches(['"', '\'']);
        if target.starts_with("data:image/") {
            continue;
        }
        all += 1;
        remote += ["http:", "https:", "//"]
            .iter()
            .any(|p| target.starts_with(p)) as u32;
    }
    let functions: usize = FUNCTIONS.iter().map(|f| norm.matches(f).count()).sum();
    (all + functions as u32, remote + functions as u32)
}

/// Some(images dropped) when a declaration or statement must go.
fn dropped(norm: &str) -> Option<u32> {
    // A statement such as @import is no image, whatever it names.
    if norm.trim_start().starts_with('@') {
        return Some(0);
    }
    let (all, remote) = images(norm);
    (all > 0 || banned(norm)).then_some(remote)
}

fn banned(norm: &str) -> bool {
    BANNED.iter().any(|b| norm.contains(b))
}

/// A rule that is dropped with everything in it.
fn bad_rule(norm: &str) -> bool {
    let head = norm.trim_start();
    ["@font-face", "@document", "@-moz-document"]
        .iter()
        .any(|r| head.starts_with(r))
        || images(norm).0 > 0
        || banned(norm)
}

fn finish(css: String) -> String {
    // No `</style` can be written, whatever the escapes above left behind.
    css.replace('<', "\\3c ")
}

/// A style sheet from a `style` element: returns it with no external reference, and the number
/// of images that were dropped. Fonts, imports and the like go entirely.
pub(super) fn sheet(css: &str) -> (String, u32) {
    let css = strip_comments(css);
    let (mut out, mut count, mut skipping) = (String::new(), 0, 0usize);
    for p in pieces(&css) {
        if skipping > 0 {
            match p.end {
                End::Open => skipping += 1,
                End::Close => skipping -= 1,
                _ => {}
            }
            continue;
        }
        let norm = normalise(p.text);
        if p.end == End::Open {
            if bad_rule(&norm) {
                skipping = 1;
            } else {
                out.push_str(p.text);
                out.push('{');
            }
            continue;
        }
        let keep = match dropped(&norm) {
            Some(n) => {
                count += n;
                false
            }
            None => true,
        };
        if keep {
            out.push_str(p.text);
        }
        match p.end {
            End::Semi if keep => out.push(';'),
            End::Close => out.push('}'),
            _ => {}
        }
    }
    (finish(out), count)
}

/// The value of a `style` attribute, with the same rules. A `contained` part also loses what lets
/// it leave its box: positions other than static and relative, and z-index.
pub(super) fn declarations(css: &str, contained: bool) -> (String, u32) {
    let css = strip_comments(css);
    let (mut out, mut count) = (String::new(), 0);
    for p in pieces(&css) {
        if p.end == End::Open || p.end == End::Close {
            continue;
        }
        let norm = normalise(p.text);
        if contained && escapes_box(&norm) {
            continue;
        }
        match dropped(&norm) {
            Some(n) => count += n,
            None => {
                out.push_str(p.text);
                if p.end == End::Semi {
                    out.push(';');
                }
            }
        }
    }
    (finish(out), count)
}

/// Properties a quoted part may keep: how its text and boxes look, nothing that places it. The
/// rest (offsets, inset, outline, shadows, offset-path, transforms, z-index, custom properties)
/// can move or paint over the page the quote sits in.
const FRAGMENT_PREFIXES: [&str; 12] = [
    "font",
    "text-",
    "background",
    "border",
    "padding",
    "list-style",
    "min-",
    "max-",
    "word-",
    "line-",
    "letter-",
    "white-",
];
const FRAGMENT_NAMES: [&str; 15] = [
    "color",
    "width",
    "height",
    "display",
    "direction",
    "unicode-bidi",
    "vertical-align",
    "table-layout",
    "empty-cells",
    "caption-side",
    "box-sizing",
    "visibility",
    "quotes",
    "-webkit-text-fill-color",
    "-webkit-text-size-adjust",
];

/// A declaration a quoted part must lose. Margins stay when they are plain lengths, since a
/// negative one, or one worked out by a function or a variable, pulls the part over its
/// neighbours.
fn escapes_box(norm: &str) -> bool {
    let Some((name, value)) = norm.split_once(':') else {
        return true;
    };
    let (name, value) = (name.trim(), value.trim());
    if value.contains("var(") {
        return true;
    }
    if name == "position" {
        return !matches!(
            value.trim_end_matches("!important").trim(),
            "static" | "relative"
        );
    }
    if name.starts_with("margin") {
        return value.contains('(') || negative(value);
    }
    !(FRAGMENT_NAMES.contains(&name) || FRAGMENT_PREFIXES.iter().any(|p| name.starts_with(p)))
}

/// Whether a value has a number below zero in it.
fn negative(value: &str) -> bool {
    let b = value.as_bytes();
    (0..b.len()).any(|i| {
        b[i] == b'-'
            && (i == 0 || matches!(b[i - 1], b' ' | b'(' | b','))
            && b.get(i + 1)
                .is_some_and(|c| c.is_ascii_digit() || *c == b'.')
    })
}

/// Whether a style sheet or attribute sets a text or background colour. Other colours, such as
/// border-color and outline-color, say nothing about the page the email is read on.
pub(super) fn sets_colour(css: &str) -> bool {
    pieces(&strip_comments(css)).iter().any(|p| {
        if p.end == End::Open {
            return false;
        }
        let norm = normalise(p.text);
        norm.split_once(':').is_some_and(|(name, value)| {
            matches!(
                name.trim(),
                "color" | "background" | "background-color" | "-webkit-text-fill-color"
            ) && !value.trim().is_empty()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_sheet_is_kept() {
        let css = "p { color: red; margin: 0 } @media (max-width: 600px) { .a { width: 100% } }";
        assert_eq!(sheet(css), (css.to_string(), 0));
    }

    #[test]
    fn urls_are_dropped_and_counted() {
        let (out, n) = sheet("a { color: red; background: url(http://x/a.png); margin: 0 }");
        assert_eq!(out, "a { color: red; margin: 0 }");
        assert_eq!(n, 1);
        let (out, n) = sheet("a { background: URL( 'https://x/a.png' ) , url(//x/b.png) }");
        assert_eq!(out, "a {}");
        assert_eq!(n, 2);
    }

    #[test]
    fn escaped_and_commented_names_do_not_hide_a_url() {
        for css in [
            "a { background: u\\72l(http://x/a.png) }",
            "a { background: \\75 rl(http://x/a.png) }",
            "a { background: \\55RL(http://x/a.png) }",
            "a { background: url(http://x/a.png)/* x */ }",
            "a { background: image-set(\"http://x/a.png\" 1x) }",
            "a { background: -webkit-image-set(url(http://x/a.png) 1x) }",
        ] {
            let (out, n) = sheet(css);
            assert!(n > 0, "{css}");
            assert!(!out.contains("http"), "{css} -> {out}");
        }
    }

    #[test]
    fn data_images_stay() {
        let css = "a { background: url(data:image/png;base64,AAAA) }";
        assert_eq!(sheet(css), (css.to_string(), 0));
    }

    #[test]
    fn imports_fonts_and_scripting_hooks_go() {
        let css = "@import url(http://x/a.css); @import 'b.css'; \
                   @font-face { font-family: f; src: url(http://x/f.woff) } \
                   a { width: expression(alert(1)); behavior: url(x.htc); -moz-binding: url(x); color: red }";
        let (out, _) = sheet(css);
        assert_eq!(out.trim(), "a { color: red }");
    }

    #[test]
    fn a_rule_that_asks_for_a_document_goes_with_its_block() {
        let (out, _) = sheet("@-moz-document url-prefix() { a { color: red } } b { color: blue }");
        assert_eq!(out.trim(), "b { color: blue }");
    }

    #[test]
    fn semicolons_in_strings_and_parentheses_do_not_split() {
        let css = "a { content: \"x;background:url(http://x/a.png)\"; color: red }";
        let (out, n) = sheet(css);
        // The string is one declaration and it names a url, which is dropped with it.
        assert_eq!(out, "a { color: red }");
        assert_eq!(n, 1);
    }

    #[test]
    fn nothing_can_end_the_style_element() {
        let (out, _) = sheet("a { content: \"</style><img src=x onerror=1>\" }");
        assert!(!out.contains('<'));
    }

    #[test]
    fn a_style_attribute_is_cleaned_the_same_way() {
        let (out, n) = declarations(
            "color: red; background-image: url(http://x/a.png); width: 10px",
            false,
        );
        assert_eq!(out, "color: red; width: 10px");
        assert_eq!(n, 1);
    }
}
