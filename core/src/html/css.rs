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
    /// A string in it ran into a line break, which CSS reads as a broken declaration.
    bad: bool,
}

/// Splits at `;`, `{` and `}` that are outside strings and parentheses. A string ends at the first
/// unescaped line break, as in CSS, so what follows it is read as new declarations here too.
fn pieces(css: &str) -> Vec<Piece<'_>> {
    let mut out = Vec::new();
    let (mut start, mut depth, mut quote, mut bad) = (0, 0usize, None, false);
    let mut chars = css.char_indices();
    while let Some((i, c)) = chars.next() {
        let end = match c {
            '\\' => {
                if let Some((j, '\r')) = chars.next() {
                    if css[j + 1..].starts_with('\n') {
                        chars.next();
                    }
                }
                continue;
            }
            '\n' | '\r' | '\x0c' if quote.is_some() => {
                quote = None;
                bad = true;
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
            bad,
        });
        bad = false;
        start = i + 1;
    }
    if !css[start..].trim().is_empty() {
        out.push(Piece {
            text: &css[start..],
            end: End::Eof,
            bad,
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
        if in_image_set(norm, i) {
            continue;
        }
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

/// Whether the `url(` at `at` sits inside an `image-set(` that is counted on its own.
fn in_image_set(norm: &str, at: usize) -> bool {
    let Some(start) = norm[..at].rfind("image-set(") else {
        return false;
    };
    let mut depth = 0i32;
    for c in norm[start..at].chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
    }
    depth > 0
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
            None => !(p.bad && p.end != End::Open),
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
            None if p.bad => {}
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
/// rest (offsets, inset, outline, shadows, text-indent, border-image, negative spacing,
/// offset-path, transforms, z-index, custom properties) can move or paint over the page the
/// quote sits in.
const FRAGMENT_NAMES: &[&str] = &[
    "color",
    "background",
    "background-color",
    "background-image",
    "background-repeat",
    "background-position",
    "background-size",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "font-variant",
    "line-height",
    "text-align",
    "text-decoration",
    "text-decoration-line",
    "text-decoration-color",
    "text-decoration-style",
    "text-transform",
    "white-space",
    "word-break",
    "overflow-wrap",
    "direction",
    "unicode-bidi",
    "vertical-align",
    "list-style",
    "list-style-type",
    "list-style-position",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-width",
    "border-style",
    "border-color",
    "border-top-width",
    "border-right-width",
    "border-bottom-width",
    "border-left-width",
    "border-top-style",
    "border-right-style",
    "border-bottom-style",
    "border-left-style",
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
    "border-collapse",
    "border-spacing",
    "border-radius",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "width",
    "min-width",
    "max-width",
    "min-height",
];
const FRAGMENT_DISPLAY: [&str; 12] = [
    "block",
    "inline",
    "inline-block",
    "table",
    "table-row",
    "table-cell",
    "table-row-group",
    "table-header-group",
    "table-footer-group",
    "table-column",
    "list-item",
    "none",
];

/// A declaration a quoted part must lose. Margins stay when they are plain non-negative lengths:
/// a minus sign anywhere (`0-900px` is 0 and -900px), a function or a variable can pull the part
/// over its neighbours.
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
        return value.contains(['(', '-']);
    }
    let value = value.trim_end_matches("!important").trim();
    match name {
        "display" => return !FRAGMENT_DISPLAY.contains(&value),
        // Glyphs of a line shorter than its text are drawn above the box.
        "line-height" => return !line_height_ok(value),
        "font" => return value.contains('/'),
        "text-decoration" => return !value_tokens(value).iter().all(|t| keyword_or_colour(t)),
        "list-style" | "list-style-type" => return value.contains(['"', '\'', '(']),
        _ => {}
    }
    !FRAGMENT_NAMES.contains(&name)
}

fn line_height_ok(value: &str) -> bool {
    match value.strip_suffix('%') {
        Some(n) => n.trim().parse::<f64>().is_ok_and(|n| n >= 100.0),
        None => value == "normal" || value.parse::<f64>().is_ok_and(|n| n >= 1.0),
    }
}

/// The value split at spaces outside parentheses.
fn value_tokens(value: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, None);
    for (i, c) in value.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        match (c.is_whitespace() && depth == 0, start) {
            (true, Some(s)) => {
                out.push(&value[s..i]);
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    out.extend(start.map(|s| &value[s..]));
    out
}

/// A keyword, a hex colour or a plain colour function, which cannot hold a length.
fn keyword_or_colour(token: &str) -> bool {
    if let Some(hex) = token.strip_prefix('#') {
        return hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    if let Some((name, rest)) = token.split_once('(') {
        return matches!(name, "rgb" | "rgba" | "hsl" | "hsla")
            && rest.ends_with(')')
            && !rest[..rest.len() - 1].contains(['(', ')']);
    }
    token.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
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
