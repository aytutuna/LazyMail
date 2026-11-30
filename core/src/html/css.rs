//! Style sheets and style attributes from email, read with a CSS tokenizer and written back from
//! its tokens, so the browser parses exactly what was checked. Nothing here slices or searches the
//! input text. In an email nothing that loads from the network is kept; a quoted part also keeps
//! only a short list of properties with limits on their values, so it cannot paint outside its
//! own box.

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, ToCss, Token,
    TokenSerializationType,
};

use super::{is_remote, Mode};

pub(super) struct Css {
    pub text: String,
    /// Remote images named by the declarations that were dropped.
    pub remote: u32,
    /// A kept declaration sets a text or background colour.
    pub colour: bool,
}

struct Cx {
    mode: Mode,
    remote: u32,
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
            | Token::CloseCurlyBracket => *bad = true,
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
    lower(s.trim_start()).starts_with("data:image/")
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

/// What an email may not keep: anything that names an address other than a picture inside the
/// markup, and the old scripting hooks.
fn email_bad(name: &str, nodes: &[Node]) -> bool {
    matches!(unprefixed(name), "behavior" | "binding")
        || any(nodes, &|n| match n {
            Tok(Token::UnquotedUrl(u)) => !is_data_image(u),
            Block(open, inner) => {
                let Some(f) = function_name(open) else {
                    return matches!(open, Token::CurlyBracketBlock);
                };
                if f == "url" {
                    !only_string(inner).is_some_and(is_data_image)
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
        Tok(Token::UnquotedUrl(u) | Token::QuotedString(u)) => is_remote(u),
        _ => false,
    })
}

/// The remote images a declaration would have loaded: each `url`, and each image function once.
fn count_remote(nodes: &[Node]) -> u32 {
    nodes
        .iter()
        .map(|n| match n {
            Tok(Token::UnquotedUrl(u)) => is_remote(u) as u32,
            Tok(_) => 0,
            Block(open, inner) => match function_name(open) {
                Some(f) if f == "url" || IMAGE_FUNCTIONS.contains(&unprefixed(&f)) => {
                    names_remote(inner) as u32
                }
                _ => count_remote(inner),
            },
        })
        .sum()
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

/// A length in pixels: a number with a unit that does not depend on the screen, or zero. An em is
/// counted as 16 px.
fn px(n: &Node) -> Option<f32> {
    match n {
        Tok(Token::Number { value, .. }) if *value == 0.0 => Some(0.0),
        Tok(Token::Dimension { value, unit, .. }) => {
            let per = match lower(unit).as_str() {
                "px" => 1.0,
                "pt" => 4.0 / 3.0,
                "em" | "rem" | "pc" => 16.0,
                "ex" | "ch" => 8.0,
                "cm" => 37.8,
                "mm" => 3.78,
                "in" => 96.0,
                _ => return None,
            };
            Some(value * per)
        }
        _ => None,
    }
}

fn within(n: &Node, max: f32) -> bool {
    px(n).is_some_and(|v| (0.0..=max).contains(&v))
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

fn size(n: &Node) -> bool {
    match n {
        Tok(Token::Percentage { unit_value, .. }) => *unit_value >= 0.0,
        Tok(Token::Ident(_)) => word(
            n,
            &["auto", "none", "fit-content", "max-content", "min-content"],
        ),
        _ => px(n).is_some_and(|v| v >= 0.0),
    }
}

fn font_size(n: &Node) -> bool {
    match n {
        Tok(Token::Dimension { value, unit, .. }) => {
            let per = match lower(unit).as_str() {
                "px" => 1.0,
                "pt" => 4.0 / 3.0,
                _ => return false,
            };
            (8.0..=48.0).contains(&(value * per))
        }
        Tok(Token::Percentage { unit_value, .. }) => (0.5..=2.0).contains(unit_value),
        _ => word(
            n,
            &[
                "xx-small", "x-small", "small", "medium", "large", "x-large", "xx-large",
            ],
        ),
    }
}

/// Whether value `i` of a one to four value shorthand sits on the vertical axis.
fn vertical(count: usize, i: usize) -> bool {
    match count {
        1 => true,
        2 => i == 0,
        _ => i.is_multiple_of(2),
    }
}

/// The part of a border property after the side, if it is one a quote may keep.
fn border_kind(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("border")?;
    let rest = ["-top", "-right", "-bottom", "-left"]
        .iter()
        .find_map(|s| rest.strip_prefix(s))
        .unwrap_or(rest);
    matches!(rest, "" | "-width" | "-style" | "-color").then_some(rest)
}

/// The most vertical padding a quoted part may have: an inline element paints that far over the
/// lines around it, and a line is at least 8 px.
const VERTICAL_MAX: f32 = 4.0;
const SPACE_MAX: f32 = 16.0;
const BORDER_MAX: f32 = 4.0;

/// Whether a quoted part may keep the declaration. Each token is checked by its kind, so a
/// function, a variable or an address never gets through.
fn fragment_ok(name: &str, nodes: &[Node]) -> bool {
    let v: Vec<&Node> = nodes
        .iter()
        .filter(|n| !matches!(n, Tok(Token::WhiteSpace(_))))
        .collect();
    let one = v.len() == 1;
    let up_to = |n: usize| (1..=n).contains(&v.len());
    match name {
        "color" | "background-color" | "background" => one && colour(v[0]),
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
        "line-height" => {
            one && (word(v[0], &["normal"])
                || matches!(v[0], Tok(Token::Number { value, .. }) if *value >= 1.0))
        }
        "text-align" => {
            one && word(
                v[0],
                &["left", "right", "center", "justify", "start", "end"],
            )
        }
        "text-decoration" => !v.is_empty() && v.iter().all(|n| colour(n)),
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
        "list-style-type" => one && plain_word(v[0]),
        "border-collapse" => one && word(v[0], &["collapse", "separate"]),
        "width" | "min-width" | "max-width" => one && size(v[0]),
        "display" => {
            one && word(
                v[0],
                &[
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
                    "table-column-group",
                    "table-caption",
                    "list-item",
                ],
            )
        }
        "position" => one && word(v[0], &["static", "relative"]),
        "border-radius" => up_to(4) && v.iter().all(|n| within(n, SPACE_MAX)),
        "padding" => {
            up_to(4)
                && v.iter().enumerate().all(|(i, n)| {
                    let max = if vertical(v.len(), i) {
                        VERTICAL_MAX
                    } else {
                        SPACE_MAX
                    };
                    within(n, max)
                })
        }
        "padding-top" | "padding-bottom" => one && within(v[0], VERTICAL_MAX),
        "padding-left" | "padding-right" => one && within(v[0], SPACE_MAX),
        "margin" => up_to(4) && v.iter().all(|n| within(n, SPACE_MAX) || word(n, &["auto"])),
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            one && (within(v[0], SPACE_MAX) || word(v[0], &["auto"]))
        }
        _ => match border_kind(name) {
            Some("") => {
                up_to(3)
                    && v.iter()
                        .all(|n| !word(n, &["thick"]) && (colour(n) || within(n, BORDER_MAX)))
            }
            Some("-width") => {
                up_to(4)
                    && v.iter()
                        .all(|n| within(n, BORDER_MAX) || word(n, &["thin", "medium"]))
            }
            Some("-style") => up_to(4) && v.iter().all(|n| plain_word(n)),
            Some(_) => up_to(4) && v.iter().all(|n| colour(n)),
            None => false,
        },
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
        let (nodes, important) = split_important(collect(input, &mut bad));
        let name = lower(&name);
        let fragment = self.cx.mode == Mode::Fragment;
        let ok = !bad
            && nodes
                .iter()
                .any(|n| !matches!(n, Tok(Token::WhiteSpace(_))))
            && if fragment {
                fragment_ok(&name, &nodes)
            } else {
                !email_bad(&name, &nodes)
            };
        if !ok {
            self.cx.remote += count_remote(&nodes);
            return Ok(None);
        }
        if matches!(
            name.as_str(),
            "color" | "background" | "background-color" | "-webkit-text-fill-color"
        ) {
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
    if bad || email_bad("", &nodes) {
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
        let mut decls = Declarations { cx: &mut *self.cx };
        let body: Vec<String> = RuleBodyParser::new(input, &mut decls)
            .filter_map(|d| d.ok().flatten())
            .collect();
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
        let mut inner = Rules {
            cx: &mut *self.cx,
            depth: self.depth + 1,
        };
        let body: String = StyleSheetParser::new(input, &mut inner)
            .filter_map(Result::ok)
            .collect();
        if body.is_empty() {
            return Err(invalid());
        }
        Ok(format!("@media {prelude}{{{body}}}"))
    }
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
pub(super) fn sheet(css: &str) -> Css {
    let css = newlines(css);
    let mut cx = Cx {
        mode: Mode::Email,
        remote: 0,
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
pub(super) fn declarations(css: &str, mode: Mode) -> Css {
    let css = newlines(css);
    let mut cx = Cx {
        mode,
        remote: 0,
        colour: false,
    };
    let mut parser = Parser::new(&css);
    let mut decls = Declarations { cx: &mut cx };
    let body: Vec<String> = RuleBodyParser::new(&mut parser, &mut decls)
        .filter_map(|d| d.ok().flatten())
        .collect();
    finish(cx, body.join(";"))
}
