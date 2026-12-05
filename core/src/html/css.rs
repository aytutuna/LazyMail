//! Style sheets and style attributes from email, read with a CSS tokenizer and written back from
//! its tokens, so the browser parses exactly what was checked. Nothing here slices or searches the
//! input text. In an email nothing that loads from the network is kept; a quoted part also keeps
//! only the few properties that cannot change the size or position of a box.

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, ToCss, Token,
    TokenSerializationType,
};

use std::sync::{Arc, Mutex};

use super::{is_remote, web_url, Found, Mode};

pub(super) struct Css {
    pub text: String,
    /// Remote images named by the declarations that were dropped or let through.
    pub remote: u32,
    /// A kept declaration sets a text or background colour.
    pub colour: bool,
}

struct Cx {
    mode: Mode,
    /// Declarations that load web images in image properties stay.
    images: bool,
    /// Drop the images of rules that load only on hover, click or print.
    strict: bool,
    /// The rules being read load only on hover, click or print.
    lazy_rule: bool,
    /// The rules being read apply on screen only, never on paper.
    screen_rule: bool,
    remote: u32,
    found: Arc<Mutex<Found>>,
    colour: bool,
}

enum Node<'i> {
    Tok(Token<'i>),
    /// A function or a bracket block, with the token that opened it.
    Block(Token<'i>, Vec<Node<'i>>),
}

use Node::{Block, Tok};

/// CSS reads CR LF, CR and FF as one line feed.
fn newlines(css: &str) -> String {
    css.replace("\r\n", "\n").replace(['\r', '\x0c'], "\n")
}

fn collect<'i>(input: &mut Parser<'i>, bad: &mut bool) -> Vec<Node<'i>> {
    let mut out = Vec::new();
    while let Ok(t) = input.next_including_whitespace() {
        let t = t.clone();
        match t {
            Token::Function(_)
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock
            | Token::CurlyBracketBlock => {
                let mut inner_bad = false;
                let inner = input
                    .parse_nested_block(|i| Ok::<_, ParseError<()>>(collect(i, &mut inner_bad)));
                *bad |= inner_bad || inner.is_err() || matches!(t, Token::CurlyBracketBlock);
                out.push(Block(t, inner.unwrap_or_default()));
            }
            Token::BadUrl(_)
            | Token::BadString(_)
            | Token::CloseParenthesis
            | Token::CloseSquareBracket
            | Token::CloseCurlyBracket
            | Token::Delim('\\') => *bad = true,
            _ => out.push(Tok(t)),
        }
    }
    out
}

struct Writer {
    out: String,
    last: TokenSerializationType,
    space: bool,
}

impl Writer {
    fn new() -> Self {
        Writer {
            out: String::new(),
            last: TokenSerializationType::Nothing,
            space: false,
        }
    }

    fn token(&mut self, t: &Token) {
        let ty = t.serialization_type();
        if self.space {
            self.out.push(' ');
            self.last = TokenSerializationType::WhiteSpace;
            self.space = false;
        }
        if self.last.needs_separator_when_before(ty) {
            self.out.push_str("/**/");
        }
        let _ = t.to_css(&mut self.out);
        self.last = ty;
    }

    fn nodes(&mut self, nodes: &[Node]) {
        for n in nodes {
            match n {
                Tok(Token::WhiteSpace(_)) => {
                    self.space = self.last != TokenSerializationType::Nothing;
                }
                Tok(t) => self.token(t),
                Block(open, inner) => {
                    self.token(open);
                    self.last = TokenSerializationType::Nothing;
                    self.space = false;
                    self.nodes(inner);
                    self.space = false;
                    self.out.push(match open {
                        Token::SquareBracketBlock => ']',
                        Token::CurlyBracketBlock => '}',
                        _ => ')',
                    });
                    self.last = TokenSerializationType::Other;
                }
            }
        }
    }
}

fn render(nodes: &[Node]) -> String {
    let mut w = Writer::new();
    w.nodes(nodes);
    w.out
}

fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

/// `-webkit-image-set` is the function `image-set`.
fn unprefixed(name: &str) -> &str {
    match name.strip_prefix('-').and_then(|n| n.split_once('-')) {
        Some((_, rest)) => rest,
        None => name,
    }
}

/// Functions that take an address, or the name of something to draw.
const IMAGE_FUNCTIONS: [&str; 9] = [
    "image",
    "image-set",
    "cross-fade",
    "src",
    "element",
    "paint",
    "canvas",
    "image-rect",
    "attr",
];

fn function_name(t: &Token) -> Option<String> {
    match t {
        Token::Function(n) => Some(lower(n)),
        _ => None,
    }
}

fn is_data_image(s: &str) -> bool {
    lower(s.trim_start_matches(|c| c <= ' ')).starts_with("data:image/")
}

/// Whether anything in the nodes, at any depth, is `f`.
fn any(nodes: &[Node], f: &dyn Fn(&Node) -> bool) -> bool {
    nodes.iter().any(|n| {
        f(n) || match n {
            Block(_, inner) => any(inner, f),
            Tok(_) => false,
        }
    })
}

fn only_string<'a>(inner: &'a [Node]) -> Option<&'a str> {
    let mut it = inner
        .iter()
        .filter(|n| !matches!(n, Tok(Token::WhiteSpace(_))));
    match (it.next(), it.next()) {
        (Some(Tok(Token::QuotedString(s))), None) => Some(s),
        _ => None,
    }
}

/// Properties whose `url()` is a picture to draw, which an email may be allowed to load.
fn image_property(name: &str) -> bool {
    matches!(
        name,
        "background"
            | "background-image"
            | "list-style"
            | "list-style-image"
            | "border-image"
            | "border-image-source"
    )
}

/// What an email may not keep: anything that names an address other than a picture inside the
/// markup, and the old scripting hooks. With `web` set, a web address is a picture too.
fn email_bad(name: &str, nodes: &[Node], web: bool) -> bool {
    let picture = |u: &str| is_data_image(u) || web && web_url(u).is_some();
    matches!(unprefixed(name), "behavior" | "binding")
        || any(nodes, &|n| match n {
            Tok(Token::UnquotedUrl(u)) => !picture(u),
            Block(open, inner) => {
                let Some(f) = function_name(open) else {
                    return matches!(open, Token::CurlyBracketBlock);
                };
                if f == "url" {
                    !only_string(inner).is_some_and(picture)
                } else {
                    f == "expression" || IMAGE_FUNCTIONS.contains(&unprefixed(&f))
                }
            }
            _ => false,
        })
}

/// Whether anything inside names a remote address, as a url token or as a string.
fn names_remote(nodes: &[Node]) -> bool {
    any(nodes, &|n| match n {
        Tok(Token::UnquotedUrl(u) | Token::QuotedString(u)) => web_url(u).is_some(),
        _ => false,
    })
}

/// Whether a declaration names a remote address that is not on the web, such as `https:page` or a
/// host on the reader's own network.
fn names_refused(nodes: &[Node], inside: bool) -> bool {
    nodes.iter().any(|n| match n {
        Tok(Token::UnquotedUrl(u)) => is_remote(u) && web_url(u).is_none(),
        Tok(Token::QuotedString(u)) => inside && is_remote(u) && web_url(u).is_none(),
        Tok(_) => false,
        Block(open, inner) => {
            let image = function_name(open)
                .is_some_and(|f| f == "url" || IMAGE_FUNCTIONS.contains(&unprefixed(&f)));
            names_refused(inner, inside || image)
        }
    })
}

/// The remote images a declaration would have loaded: each `url`, and each image function once.
/// A declaration that also names an address that can never load is dropped and counts nothing, as
/// it would if it held that address alone.
fn count_remote(nodes: &[Node]) -> u32 {
    if names_refused(nodes, false) {
        return 0;
    }
    count_web(nodes)
}

fn count_web(nodes: &[Node]) -> u32 {
    nodes
        .iter()
        .map(|n| match n {
            Tok(Token::UnquotedUrl(u)) => web_url(u).is_some() as u32,
            Tok(_) => 0,
            Block(open, inner) => match function_name(open) {
                Some(f) if f == "url" || IMAGE_FUNCTIONS.contains(&unprefixed(&f)) => {
                    names_remote(inner) as u32
                }
                _ => count_web(inner),
            },
        })
        .sum()
}

/// Whether a style attribute hides the element or makes it a pixel: display none, visibility
/// hidden or collapse, opacity 0, or a width or height of 1 pixel or less. Read from the tokens,
/// so escapes and comments in names and values count as the browser reads them.
pub(super) fn hides(style: &str) -> bool {
    let css = newlines(style);
    let mut parser = Parser::new(&css);
    RuleBodyParser::new(&mut parser, &mut Hidden).any(|d| d == Ok(true))
}

struct Hidden;

impl<'i> DeclarationParser<'i> for Hidden {
    type Declaration = bool;
    type Error = ();

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        _start: &ParserState,
    ) -> Result<bool, ParseError<()>> {
        let mut bad = false;
        let (nodes, _) = split_important(collect(input, &mut bad));
        let v: Vec<&Node> = nodes
            .iter()
            .filter(|n| !matches!(n, Tok(Token::WhiteSpace(_))))
            .collect();
        let [value] = v[..] else {
            return Ok(false);
        };
        Ok(match lower(&name).as_str() {
            "display" => word(value, &["none"]),
            "visibility" => word(value, &["hidden", "collapse"]),
            "opacity" => matches!(
                value,
                Tok(Token::Number { value: 0.0, .. }
                    | Token::Percentage {
                        unit_value: 0.0,
                        ..
                    })
            ),
            "width" | "height" => match value {
                Tok(Token::Number { value, .. }) => *value == 0.0,
                Tok(Token::Dimension { value, unit, .. }) => {
                    *value == 0.0 || unit.eq_ignore_ascii_case("px") && (0.0..=1.0).contains(value)
                }
                Tok(Token::Percentage { unit_value, .. }) => *unit_value == 0.0,
                _ => false,
            },
            _ => false,
        })
    }
}

impl AtRuleParser<'_> for Hidden {
    type Prelude = ();
    type AtRule = bool;
    type Error = ();
}

impl QualifiedRuleParser<'_> for Hidden {
    type Prelude = ();
    type QualifiedRule = bool;
    type Error = ();
}

impl RuleBodyItemParser<'_, bool, ()> for Hidden {
    fn parse_declarations(&self) -> bool {
        true
    }

    fn parse_qualified(&self) -> bool {
        false
    }
}

/// The web addresses that the urls in the nodes name.
fn web_images(nodes: &[Node]) -> Vec<String> {
    let mut out = Vec::new();
    for n in nodes {
        match n {
            Tok(Token::UnquotedUrl(u)) => out.extend(web_url(u).map(String::from)),
            Tok(_) => {}
            Block(open, inner) if function_name(open).as_deref() == Some("url") => {
                out.extend(only_string(inner).and_then(web_url).map(String::from));
            }
            Block(_, inner) => out.extend(web_images(inner)),
        }
    }
    out
}

/// The web addresses written as the browser will request them, http upgraded to https.
fn upgrade_urls(nodes: &mut [Node]) {
    for n in nodes {
        match n {
            Tok(t) => {
                if let Token::UnquotedUrl(u) = t {
                    if let Some(url) = web_url(u) {
                        *t = Token::UnquotedUrl(String::from(url).into());
                    }
                }
            }
            Block(open, inner) if function_name(open).as_deref() == Some("url") => {
                for n in inner.iter_mut() {
                    if let Tok(t) = n {
                        if let Token::QuotedString(s) = t {
                            if let Some(url) = web_url(s) {
                                *t = Token::QuotedString(String::from(url).into());
                            }
                        }
                    }
                }
            }
            Block(_, inner) => upgrade_urls(inner),
        }
    }
}

/// The value without a trailing `!important`, and whether it had one.
fn split_important(mut nodes: Vec<Node>) -> (Vec<Node>, bool) {
    let blank = |n: &Node| matches!(n, Tok(Token::WhiteSpace(_)));
    let mut end = nodes.len();
    while end > 0 && blank(&nodes[end - 1]) {
        end -= 1;
    }
    if end == 0
        || !matches!(&nodes[end - 1], Tok(Token::Ident(i)) if i.eq_ignore_ascii_case("important"))
    {
        return (nodes, false);
    }
    let mut bang = end - 1;
    while bang > 0 && blank(&nodes[bang - 1]) {
        bang -= 1;
    }
    if bang == 0 || !matches!(&nodes[bang - 1], Tok(Token::Delim('!'))) {
        return (nodes, false);
    }
    nodes.truncate(bang - 1);
    (nodes, true)
}

fn ident(n: &Node) -> Option<String> {
    match n {
        Tok(Token::Ident(i)) => Some(lower(i)),
        _ => None,
    }
}

fn word(n: &Node, list: &[&str]) -> bool {
    ident(n).is_some_and(|i| list.contains(&i.as_str()))
}

fn plain_word(n: &Node) -> bool {
    ident(n).is_some_and(|i| i.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
}

/// A colour that cannot hold a length: a keyword, a hex value or a plain colour function.
fn colour(n: &Node) -> bool {
    match n {
        Tok(Token::Hash(h) | Token::IDHash(h)) => {
            matches!(h.len(), 3 | 4 | 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit())
        }
        Tok(Token::Ident(_)) => plain_word(n),
        Block(open, inner) => {
            matches!(
                function_name(open).as_deref(),
                Some("rgb" | "rgba" | "hsl" | "hsla")
            ) && inner.iter().all(|n| match n {
                Tok(
                    Token::WhiteSpace(_)
                    | Token::Comma
                    | Token::Number { .. }
                    | Token::Percentage { .. }
                    | Token::Delim('/'),
                ) => true,
                Tok(Token::Dimension { unit, .. }) => {
                    matches!(lower(unit).as_str(), "deg" | "rad" | "grad" | "turn")
                }
                n => word(n, &["none"]),
            })
        }
        _ => false,
    }
}

/// A font size in pixels or points, between 8 and 32 px.
fn font_size(n: &Node) -> bool {
    let Tok(Token::Dimension { value, unit, .. }) = n else {
        return false;
    };
    let per = match lower(unit).as_str() {
        "px" => 1.0,
        "pt" => 4.0 / 3.0,
        _ => return false,
    };
    (8.0..=32.0).contains(&(value * per))
}

/// Words that belong to a decoration's line or style, not to its colour.
const DECORATION_WORDS: [&str; 13] = [
    "underline",
    "line-through",
    "none",
    "overline",
    "blink",
    "solid",
    "double",
    "dotted",
    "dashed",
    "wavy",
    "from-font",
    "auto",
    "spelling-error",
];

fn decoration_line(n: &Node) -> bool {
    word(n, &["underline", "line-through", "none"])
}

fn decoration_colour(n: &Node) -> bool {
    colour(n) && !word(n, &DECORATION_WORDS) && !word(n, &["grammar-error"])
}

/// Whether a quoted part may keep the declaration. Only properties that cannot change the size or
/// position of a box are listed, and each token is checked by its kind, so a function, a variable
/// or an address never gets through.
fn fragment_ok(name: &str, nodes: &[Node]) -> bool {
    let v: Vec<&Node> = nodes
        .iter()
        .filter(|n| !matches!(n, Tok(Token::WhiteSpace(_))))
        .collect();
    let one = v.len() == 1;
    match name {
        "color" | "background-color" => one && colour(v[0]),
        "font-family" => {
            !v.is_empty()
                && v.iter().all(|n| {
                    matches!(n, Tok(Token::QuotedString(_) | Token::Comma)) || plain_word(n)
                })
        }
        "font-style" => one && word(v[0], &["normal", "italic", "oblique"]),
        "font-weight" => {
            one && (word(v[0], &["normal", "bold", "bolder", "lighter"])
                || matches!(v[0], Tok(Token::Number { value, .. }) if (1.0..=1000.0).contains(value)))
        }
        "font-size" => one && font_size(v[0]),
        "text-align" => {
            one && word(
                v[0],
                &["left", "right", "center", "justify", "start", "end"],
            )
        }
        "text-decoration" => {
            !v.is_empty() && v.iter().all(|n| decoration_line(n) || decoration_colour(n))
        }
        "text-decoration-line" => !v.is_empty() && v.iter().all(|n| decoration_line(n)),
        "text-transform" => one && word(v[0], &["none", "capitalize", "uppercase", "lowercase"]),
        "white-space" => {
            one && word(
                v[0],
                &[
                    "normal",
                    "nowrap",
                    "pre",
                    "pre-wrap",
                    "pre-line",
                    "break-spaces",
                ],
            )
        }
        "word-break" => one && word(v[0], &["normal", "break-all", "keep-all", "break-word"]),
        "overflow-wrap" => one && word(v[0], &["normal", "break-word", "anywhere"]),
        "direction" => one && word(v[0], &["ltr", "rtl"]),
        "unicode-bidi" => {
            one && word(
                v[0],
                &[
                    "normal",
                    "embed",
                    "isolate",
                    "bidi-override",
                    "isolate-override",
                    "plaintext",
                ],
            )
        }
        "list-style-type" => one && plain_word(v[0]),
        "display" => one && word(v[0], &["block", "inline", "list-item"]),
        _ => false,
    }
}

fn invalid<T>() -> ParseError<T> {
    ParseError::unexpected_token()
}

/// A declaration list: Some(text) for each declaration that stays.
struct Declarations<'c> {
    cx: &'c mut Cx,
}

impl<'i> DeclarationParser<'i> for Declarations<'_> {
    type Declaration = Option<String>;
    type Error = ();

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        _start: &ParserState,
    ) -> Result<Option<String>, ParseError<()>> {
        let mut bad = false;
        let (mut nodes, important) = split_important(collect(input, &mut bad));
        let name = lower(&name);
        let fragment = self.cx.mode == Mode::Fragment;
        let picture = image_property(&name);
        let ok = !bad
            && nodes
                .iter()
                .any(|n| !matches!(n, Tok(Token::WhiteSpace(_))))
            && if fragment {
                fragment_ok(&name, &nodes)
            } else {
                !email_bad(&name, &nodes, picture)
            };
        // A fragment drops every picture declaration but still counts the web images it names.
        let counted = !ok && fragment && picture && !bad && !email_bad(&name, &nodes, true);
        let web = if (ok && picture) || counted {
            web_images(&nodes)
        } else {
            Vec::new()
        };
        // What a late rule may change is only how already shown things look, never whether
        // anything renders or loads, whatever an earlier rule hid.
        if self.cx.strict && self.cx.lazy_rule && !paints_only(&name) {
            return Ok(None);
        }
        // What a screen rule hides or takes away on screen shows again on paper, where it would
        // load. A screen rule that names its own picture stays; that picture loads with the page.
        if self.cx.strict
            && self.cx.screen_rule
            && (stops_rendering(&name) || image_property(&name) && web.is_empty())
        {
            return Ok(None);
        }
        if !web.is_empty() {
            self.cx.remote += count_remote(&nodes);
        }
        upgrade_urls(&mut nodes);
        let listed = web.is_empty() || self.cx.found.lock().unwrap().admit(&web);
        let keep = ok && (web.is_empty() || self.cx.images && listed);
        if !keep {
            return Ok(None);
        }
        if matches!(
            name.as_str(),
            "color" | "background" | "background-color" | "-webkit-text-fill-color"
        ) || name == "background-image" && !web.is_empty()
        {
            self.cx.colour = true;
        }
        let mut w = Writer::new();
        w.token(&Token::Ident(name.into()));
        w.out.push(':');
        w.last = TokenSerializationType::Nothing;
        w.nodes(&nodes);
        if important && !fragment {
            w.out.push_str(" !important");
        }
        Ok(Some(w.out))
    }
}

impl AtRuleParser<'_> for Declarations<'_> {
    type Prelude = ();
    type AtRule = Option<String>;
    type Error = ();
}

impl QualifiedRuleParser<'_> for Declarations<'_> {
    type Prelude = ();
    type QualifiedRule = Option<String>;
    type Error = ();
}

impl RuleBodyItemParser<'_, Option<String>, ()> for Declarations<'_> {
    fn parse_declarations(&self) -> bool {
        true
    }

    fn parse_qualified(&self) -> bool {
        false
    }
}

/// The rules of an email's style sheet: style rules and `@media` blocks.
struct Rules<'c> {
    cx: &'c mut Cx,
    depth: u8,
}

fn prelude(input: &mut Parser) -> Result<String, ParseError<()>> {
    let mut bad = false;
    let nodes = collect(input, &mut bad);
    if bad || email_bad("", &nodes, false) {
        return Err(invalid());
    }
    Ok(render(&nodes))
}

impl<'i> QualifiedRuleParser<'i> for Rules<'_> {
    type Prelude = String;
    type QualifiedRule = String;
    type Error = ();

    fn parse_prelude(&mut self, input: &mut Parser<'i>) -> Result<String, ParseError<()>> {
        prelude(input)
    }

    fn parse_block(
        &mut self,
        prelude: String,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<String, ParseError<()>> {
        let outer = self.cx.lazy_rule;
        self.cx.lazy_rule |= loads_late(&prelude);
        let mut decls = Declarations { cx: &mut *self.cx };
        let body: Vec<String> = RuleBodyParser::new(input, &mut decls)
            .filter_map(|d| d.ok().flatten())
            .collect();
        self.cx.lazy_rule = outer;
        if prelude.is_empty() || body.is_empty() {
            return Err(invalid());
        }
        Ok(format!("{prelude}{{{}}}", body.join(";")))
    }
}

impl<'i> AtRuleParser<'i> for Rules<'_> {
    type Prelude = String;
    type AtRule = String;
    type Error = ();

    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
    ) -> Result<String, ParseError<()>> {
        if !name.eq_ignore_ascii_case("media") || self.depth >= 3 {
            return Err(invalid());
        }
        prelude(input)
    }

    fn parse_block(
        &mut self,
        prelude: String,
        _start: &ParserState,
        input: &mut Parser<'i>,
    ) -> Result<String, ParseError<()>> {
        let outer = (self.cx.lazy_rule, self.cx.screen_rule);
        let print = matches_print(&prelude);
        self.cx.lazy_rule |= print;
        self.cx.screen_rule |= !print;
        let mut inner = Rules {
            cx: &mut *self.cx,
            depth: self.depth + 1,
        };
        let body: String = StyleSheetParser::new(input, &mut inner)
            .filter_map(Result::ok)
            .collect();
        (self.cx.lazy_rule, self.cx.screen_rule) = outer;
        if body.is_empty() {
            return Err(invalid());
        }
        Ok(format!("@media {prelude}{{{body}}}"))
    }
}

/// Whether an `@media` prelude can match on paper: a query names print, uses not, or has no
/// media type of its own. A screen or all query, with any features, is not one.
fn matches_print(prelude: &str) -> bool {
    let lower = prelude.to_ascii_lowercase();
    lower.split(',').any(|q| {
        let words: Vec<&str> = q
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .filter(|w| !w.is_empty())
            .collect();
        let kind = words.iter().find(|w| **w != "only");
        !matches!(kind, Some(&"screen" | &"all"))
            || words.iter().any(|w| matches!(*w, "print" | "not"))
    })
}

/// Properties that can stop an element from rendering, or set one that can, through a variable.
fn stops_rendering(name: &str) -> bool {
    matches!(name, "display" | "content-visibility" | "all") || name.starts_with("--")
}

/// Properties a late rule may set under the strict option: they change colours, weight and
/// shadows of what is already drawn, and nothing that starts or stops a box or a fetch.
fn paints_only(name: &str) -> bool {
    matches!(
        name,
        "color"
            | "background-color"
            | "border-color"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "outline-color"
            | "text-decoration"
            | "text-decoration-line"
            | "text-decoration-color"
            | "text-decoration-style"
            | "text-decoration-thickness"
            | "font-weight"
            | "font-style"
            | "text-shadow"
            | "box-shadow"
            | "opacity"
    )
}

/// Whether a rule's selector holds a state that only comes about when the person points at,
/// clicks or targets something, so an image in it loads only then. Escapes are already gone from
/// the rendered prelude. `[open` is a clicked `details`.
fn loads_late(selector: &str) -> bool {
    let lower = selector.to_ascii_lowercase();
    [
        ":hover",
        ":focus",
        ":active",
        ":target",
        ":checked",
        ":open",
        ":popover-open",
        ":modal",
        "[open",
    ]
    .iter()
    .any(|state| lower.contains(state))
}

/// No `</style` can be written, whatever the tokens held.
fn finish(cx: Cx, css: String) -> Css {
    Css {
        text: css.replace("\\<", "\\3c ").replace('<', "\\3c "),
        remote: cx.remote,
        colour: cx.colour,
    }
}

/// A style sheet from a `style` element of an email: the rules that stay, with no external
/// reference, and the number of images that were dropped. Fonts, imports and every at-rule other
/// than `@media` go entirely.
pub(super) fn sheet(css: &str, images: bool, strict: bool, found: &Arc<Mutex<Found>>) -> Css {
    let css = newlines(css);
    let mut cx = Cx {
        mode: Mode::Email,
        images,
        strict,
        lazy_rule: false,
        screen_rule: false,
        remote: 0,
        found: found.clone(),
        colour: false,
    };
    let mut parser = Parser::new(&css);
    let mut rules = Rules {
        cx: &mut cx,
        depth: 0,
    };
    let text: String = StyleSheetParser::new(&mut parser, &mut rules)
        .filter_map(Result::ok)
        .collect();
    finish(cx, text)
}

/// The value of a `style` attribute. In `Mode::Fragment` only the allowed properties stay.
pub(super) fn declarations(css: &str, mode: Mode, images: bool, found: &Arc<Mutex<Found>>) -> Css {
    let css = newlines(css);
    let mut cx = Cx {
        mode,
        images,
        strict: false,
        lazy_rule: false,
        screen_rule: false,
        remote: 0,
        found: found.clone(),
        colour: false,
    };
    let mut parser = Parser::new(&css);
    let mut decls = Declarations { cx: &mut cx };
    let body: Vec<String> = RuleBodyParser::new(&mut parser, &mut decls)
        .filter_map(|d| d.ok().flatten())
        .collect();
    finish(cx, body.join(";"))
}
