//! A first parse of email HTML into a tree that has a size. The browser-style parser does work no
//! scan of the text can predict (it rebuilds formatting elements in every later block, closes
//! elements that were left open, searches its stack at every stray end tag), so the limits are
//! counted where that work shows: in the tree sink, as the parser builds. The tree is written back
//! out and the sanitizer reads that, so its own parse is linear in a bounded input.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use html5ever::driver::{parse_fragment, ParseOpts};
use html5ever::interface::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tokenizer::TokenizerOpts;
use html5ever::{local_name, ns, Attribute, LocalName, QualName};
use icu_normalizer::properties::CanonicalCombiningClassMapBorrowed;
use icu_normalizer::DecomposingNormalizer;
use unicode_general_category::{get_general_category, GeneralCategory};

/// Nesting in the tree that is written out; deeper elements lose their tags and keep their content.
pub(super) const MAX_DEPTH: usize = 256;
/// Nesting at which the parse stops: the parser searches its stack of open elements again and
/// again, so a stack of thousands makes the work grow with its square.
const MAX_OPEN: usize = 1_024;
const MAX_ELEMENTS: usize = 250_000;
/// Every new formatting element is compared with the open ones, their attributes cloned and
/// sorted each time. What those comparisons cost together, in attributes handled, over the whole
/// document.
const MAX_FORMATTING_WORK: usize = 2_000_000;
/// Attributes one element keeps when the tree is written out.
const MAX_ATTRS: usize = 256;
/// Parsing stops after this long, whatever it was busy with: the tokenizer slows down on some
/// input (many attributes in one tag) before the sink sees anything. Debug builds run about ten
/// times slower.
const MAX_TIME: Duration = Duration::from_millis(if cfg!(debug_assertions) { 5_000 } else { 500 });
/// What is written out, escapes and rebuilt formatting elements included.
const MAX_OUT: usize = 2 * MAX_BYTES;
/// The output may be this much longer than four times the input.
const OUT_SLACK: usize = 1 << 20;
/// Attribute and text bytes together.
const MAX_BYTES: usize = 8 << 20;
/// Each stray end tag costs a walk over the open elements.
const MAX_ERRORS: usize = 20_000;
/// The input goes to the parser in pieces this long, and stops after the piece in which a limit
/// was passed, which keeps what a single piece can still build small.
const CHUNK: usize = 64;
/// Unicode's stream-safe limit (UAX #15): non-starters kept in a row after one base. Real text in
/// any script stays far below it; the limit is only there to stop a runaway stack.
const MAX_NON_STARTERS: u32 = 30;
/// An attribute value that holds `&`, a quote, `<`, `>` or a character from U+0080 to U+00BF
/// costs the sanitizer's writer time with the square of its length, and a rebuilt formatting
/// element repeats it, so such a value is cut here: links and srcset by dropping them, since a cut
/// address is another address, the rest by shortening.
const MAX_VALUE: usize = 2_048;
const MAX_LINK: usize = 8_192;

const FORMATTING: [&str; 14] = [
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

enum Kind {
    Document,
    Element {
        name: QualName,
        attrs: Vec<Attribute>,
        template: Option<usize>,
        annotation: bool,
    },
    Text(String),
    /// Comments, processing instructions and doctypes, which nothing keeps.
    Other,
}

struct Node {
    kind: Kind,
    parent: Option<usize>,
    children: Vec<usize>,
    open: usize,
    /// Attributes plus one of the formatting elements from the root down to this node.
    work: usize,
}

struct Dom {
    nodes: Vec<Node>,
    elements: usize,
    work: usize,
    bytes: usize,
    errors: usize,
    over: bool,
}

pub(super) struct Handle {
    id: usize,
    name: QualName,
}

type Ref = Rc<Handle>;

struct Sink {
    dom: Rc<RefCell<Dom>>,
    document: Ref,
}

fn node(kind: Kind) -> Node {
    Node {
        kind,
        parent: None,
        children: Vec::new(),
        open: 0,
        work: 0,
    }
}

fn nameless() -> QualName {
    QualName::new(None, ns!(), local_name!(""))
}

/// Spacing marks have a combining class of 0 and mostly draw beside the letter, so they neither
/// count nor end a run.
fn spacing_mark(c: char) -> bool {
    get_general_category(c) == GeneralCategory::SpacingMark
}

/// Characters that draw nothing of their own, so they neither end a run of marks nor count in it.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{34f}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{ffa0}'
            | '\u{e0100}'..='\u{e01ef}'
    ) || get_general_category(c) == GeneralCategory::Format
}

/// Nonspacing and enclosing marks, which count whatever their combining class is.
fn mark(c: char) -> bool {
    matches!(
        get_general_category(c),
        GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark
    )
}

/// The marks (non-starters, and nonspacing marks of class 0) a base letter has so far.
#[derive(Clone, Copy, Default)]
struct Run {
    non_starters: u32,
}

/// The text without the non-starters past `MAX_NON_STARTERS` after a base, counted on the
/// decomposition and carried on in `run` into the next text. `cut` is set when one was dropped.
fn cap_marks(run: &mut Run, text: &str, cut: &mut bool) -> String {
    let nfd = DecomposingNormalizer::new_nfd();
    let classes = CanonicalCombiningClassMapBorrowed::new();
    let mut out = String::with_capacity(text.len());
    let mut buf = [0; 4];
    for c in text.chars() {
        if c.is_ascii() {
            *run = Run::default();
            out.push(c);
        } else if invisible(c) {
            out.push(c);
        } else if c < '\u{c0}' {
            *run = Run::default();
            out.push(c);
        } else {
            let (mut base, mut marks, mut fits) = (false, *run, true);
            for d in nfd.normalize(c.encode_utf8(&mut buf)).chars() {
                if invisible(d) {
                    continue;
                }
                if classes.get_u8(d) != 0 || mark(d) {
                    marks.non_starters += 1;
                    fits &= marks.non_starters <= MAX_NON_STARTERS;
                } else if !spacing_mark(d) {
                    (base, marks, fits) = (true, Run::default(), true);
                }
            }
            if base || fits {
                *run = marks;
                out.push(c);
            } else {
                *cut = true;
            }
        }
    }
    out
}

impl Dom {
    fn add(&mut self, kind: Kind) -> usize {
        self.nodes.push(node(kind));
        self.nodes.len() - 1
    }

    fn detach(&mut self, id: usize) {
        if let Some(p) = self.nodes[id].parent.take() {
            let kids = &mut self.nodes[p].children;
            if let Some(at) = kids.iter().rposition(|&k| k == id) {
                kids.remove(at);
            }
        }
    }

    fn position(&self, parent: usize, before: Option<usize>) -> usize {
        let kids = &self.nodes[parent].children;
        before
            .and_then(|s| kids.iter().rposition(|&k| k == s))
            .unwrap_or(kids.len())
    }

    /// `child` goes under `parent`, before `before` when there is one. Past a limit no element is
    /// attached any more.
    fn attach(&mut self, parent: usize, child: usize, before: Option<usize>) {
        if matches!(self.nodes[child].kind, Kind::Other) {
            return;
        }
        self.detach(child);
        let open = self.nodes[parent].open + 1;
        if open > MAX_OPEN {
            self.over = true;
        }
        if self.over && matches!(self.nodes[child].kind, Kind::Element { .. }) {
            return;
        }
        let mut work = self.nodes[parent].work;
        if let Kind::Element { name, attrs, .. } = &self.nodes[child].kind {
            if FORMATTING.contains(&&*name.local) {
                let own = attrs.len() + 1;
                self.work += work + own;
                work += own;
                if self.work > MAX_FORMATTING_WORK {
                    self.over = true;
                    return;
                }
            }
        }
        let at = self.position(parent, before);
        self.nodes[child].open = open;
        self.nodes[child].work = work;
        self.nodes[child].parent = Some(parent);
        self.nodes[parent].children.insert(at, child);
    }

    fn text(&mut self, parent: usize, text: &str, before: Option<usize>) {
        if self.over {
            return;
        }
        self.bytes += text.len();
        if self.bytes > MAX_BYTES {
            self.over = true;
            return;
        }
        let at = self.position(parent, before);
        if let Some(&prev) = at.checked_sub(1).map(|i| &self.nodes[parent].children[i]) {
            if let Kind::Text(t) = &mut self.nodes[prev].kind {
                t.push_str(text);
                return;
            }
        }
        let id = self.add(Kind::Text(text.to_string()));
        self.nodes[id].parent = Some(parent);
        self.nodes[parent].children.insert(at, id);
    }
}

impl Sink {
    fn other(&self) -> Ref {
        let id = self.dom.borrow_mut().add(Kind::Other);
        Rc::new(Handle {
            id,
            name: nameless(),
        })
    }
}

impl TreeSink for Sink {
    type Handle = Ref;
    type Output = ();
    type ElemName<'a> = &'a QualName;

    fn finish(self) {}

    fn parse_error(&self, _msg: Cow<'static, str>) {
        let mut d = self.dom.borrow_mut();
        d.errors += 1;
        if d.errors > MAX_ERRORS {
            d.over = true;
        }
    }

    fn get_document(&self) -> Ref {
        self.document.clone()
    }

    fn elem_name<'a>(&'a self, target: &'a Ref) -> &'a QualName {
        &target.name
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Ref {
        let mut d = self.dom.borrow_mut();
        d.elements += 1;
        d.bytes += attrs
            .iter()
            .map(|a| a.name.local.len() + a.value.len())
            .sum::<usize>();
        if d.elements > MAX_ELEMENTS || d.bytes > MAX_BYTES {
            d.over = true;
        }
        let template = flags.template.then(|| d.add(Kind::Document));
        let id = d.add(Kind::Element {
            name: name.clone(),
            attrs,
            template,
            annotation: flags.mathml_annotation_xml_integration_point,
        });
        Rc::new(Handle { id, name })
    }

    fn create_comment(&self, _text: StrTendril) -> Ref {
        self.other()
    }

    fn create_pi(&self, _target: StrTendril, _data: StrTendril) -> Ref {
        self.other()
    }

    fn append(&self, parent: &Ref, child: NodeOrText<Ref>) {
        let mut d = self.dom.borrow_mut();
        match child {
            NodeOrText::AppendText(t) => d.text(parent.id, &t, None),
            NodeOrText::AppendNode(n) => d.attach(parent.id, n.id, None),
        }
    }

    fn append_based_on_parent_node(&self, element: &Ref, prev: &Ref, child: NodeOrText<Ref>) {
        let attached = self.dom.borrow().nodes[element.id].parent.is_some();
        if attached {
            self.append_before_sibling(element, child);
        } else {
            self.append(prev, child);
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn get_template_contents(&self, target: &Ref) -> Ref {
        let template = match self.dom.borrow().nodes[target.id].kind {
            Kind::Element { template, .. } => template,
            _ => None,
        };
        Rc::new(Handle {
            id: template.expect("not a template element"),
            name: nameless(),
        })
    }

    fn same_node(&self, x: &Ref, y: &Ref) -> bool {
        x.id == y.id
    }

    fn set_quirks_mode(&self, _mode: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &Ref, child: NodeOrText<Ref>) {
        let mut d = self.dom.borrow_mut();
        let Some(parent) = d.nodes[sibling.id].parent else {
            return;
        };
        match child {
            NodeOrText::AppendText(t) => d.text(parent, &t, Some(sibling.id)),
            NodeOrText::AppendNode(n) => d.attach(parent, n.id, Some(sibling.id)),
        }
    }

    fn add_attrs_if_missing(&self, target: &Ref, extra: Vec<Attribute>) {
        let mut d = self.dom.borrow_mut();
        d.bytes += extra
            .iter()
            .map(|a| a.name.local.len() + a.value.len())
            .sum::<usize>();
        if d.bytes > MAX_BYTES {
            d.over = true;
        }
        if let Kind::Element { attrs, .. } = &mut d.nodes[target.id].kind {
            for a in extra {
                if !attrs.iter().any(|e| e.name == a.name) {
                    attrs.push(a);
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &Ref) {
        self.dom.borrow_mut().detach(target.id);
    }

    fn reparent_children(&self, node: &Ref, new_parent: &Ref) {
        let mut d = self.dom.borrow_mut();
        let kids = std::mem::take(&mut d.nodes[node.id].children);
        for &k in &kids {
            d.nodes[k].parent = Some(new_parent.id);
        }
        d.nodes[new_parent.id].children.extend(kids);
    }

    fn is_mathml_annotation_xml_integration_point(&self, target: &Ref) -> bool {
        matches!(
            self.dom.borrow().nodes[target.id].kind,
            Kind::Element {
                annotation: true,
                ..
            }
        )
    }
}

/// The sanitizer's writer looks for the next `"`, `<` or `>` through all the rest of a text each
/// time it meets an `&` or a no-break space, so a long text without them takes time with the
/// square of its length. Text goes out in pieces of this many bytes, with an empty comment (which
/// the sanitizer drops) between them.
const PIECE: usize = 512;

/// Elements the sanitizer drops with all they hold.
fn dropped(local: &str, fragment: bool) -> bool {
    matches!(local, "script" | "title") || (fragment && local == "style")
}

/// Elements whose tags the sanitizer drops and whose text it keeps. The text goes out as ordinary
/// text, in pieces, instead of as the raw text the parser read.
fn unwrapped(local: &str) -> bool {
    matches!(
        local,
        "iframe" | "noembed" | "noframes" | "noscript" | "plaintext" | "textarea" | "xmp"
    )
}

fn void(local: &str) -> bool {
    matches!(
        local,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Elements that take no text of their own: the parser moves text found in them out in front of
/// the table, where it would join the text that stands there.
fn table_part(local: &str) -> bool {
    matches!(
        local,
        "table" | "tbody" | "thead" | "tfoot" | "tr" | "colgroup"
    )
}

/// The same escapes as the browser-style serializer, written in one pass.
fn escape(out: &mut String, s: &str, attr: bool) {
    let mut from = 0;
    for (i, c) in s.char_indices() {
        let replacement = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '\u{a0}' => "&nbsp;",
            '"' if attr => "&quot;",
            _ => continue,
        };
        out.push_str(&s[from..i]);
        out.push_str(replacement);
        from = i + c.len_utf8();
    }
    out.push_str(&s[from..]);
}

fn costly(c: char) -> bool {
    matches!(c, '&' | '"' | '<' | '>') || ('\u{80}'..='\u{bf}').contains(&c)
}

#[derive(Clone, Copy)]
struct Place {
    depth: usize,
    /// The nearest tag written above is a table, a section of one or a row.
    table: bool,
}

enum Op {
    Open(usize, Place),
    Close(LocalName),
}

#[derive(Clone, Copy)]
struct Opts {
    /// Text in pieces with comments between, for the sanitizer to read.
    pieces: bool,
    /// What the sanitizer drops with its content in a fragment is not written.
    fragment: bool,
    /// Text and the alt and title values keep few combining marks.
    marks: bool,
}

struct Writer {
    opts: Opts,
    out: String,
    limit: usize,
    /// Text written since the last tag or comment.
    run_len: usize,
    cut: bool,
}

impl Writer {
    fn text(&mut self, text: &str) {
        let mut rest = text;
        while !rest.is_empty() && self.out.len() <= self.limit {
            let room = if self.opts.pieces {
                if self.run_len >= PIECE {
                    self.out.push_str("<!---->");
                    self.run_len = 0;
                }
                PIECE - self.run_len
            } else {
                rest.len()
            };
            let mut end = room.min(rest.len());
            while !rest.is_char_boundary(end) {
                end += 1;
            }
            escape(&mut self.out, &rest[..end], false);
            self.run_len += end;
            rest = &rest[end..];
        }
        if !rest.is_empty() {
            self.cut = true;
        }
    }

    /// The value as it is written, or nothing when the attribute goes.
    fn value<'a>(&mut self, tag: &str, name: &QualName, value: &'a str) -> Option<Cow<'a, str>> {
        let link = matches!(&*name.local, "href" | "src" | "srcset");
        let cap = if link { MAX_LINK } else { MAX_VALUE };
        let mut value = Cow::Borrowed(value);
        // The final pass writes style values that css.rs already bounded.
        // Escapes in a style value decode into costly characters later, so a backslash counts too.
        let style = &*name.local == "style";
        let bounded = self.opts.marks && style;
        if value.len() > cap && !bounded && value.chars().any(|c| costly(c) || (style && c == '\\'))
        {
            self.cut = true;
            // A dropped remote image address is left as a stand-in, so it is still counted.
            let remote = match (tag, &*name.local) {
                ("img", "srcset") => !super::srcset_images(&value).1.is_empty(),
                ("img", "src") | (_, "background") => super::web_url(&value).is_some(),
                _ => false,
            };
            if link || &*name.local == "background" {
                return remote.then_some(Cow::Borrowed(super::DROPPED));
            }
            let mut end = cap;
            while !value.is_char_boundary(end) {
                end -= 1;
            }
            if style {
                // A declaration cut in the middle could name an address the sender never wrote.
                end = whole_declarations(&value[..end]);
            }
            value = Cow::Owned(value[..end].to_string());
        }
        if self.opts.marks && name.ns == ns!() && matches!(&*name.local, "alt" | "title") {
            value = Cow::Owned(cap_marks(&mut Run::default(), &value, &mut self.cut));
        }
        Some(value)
    }

    fn start(&mut self, name: &QualName, attrs: &[Attribute]) {
        self.out.push('<');
        self.out.push_str(&name.local);
        if attrs.len() > MAX_ATTRS {
            self.cut = true;
        }
        let tracker = &*name.local == "img" && is_tracker(attrs);
        for a in attrs.iter().take(MAX_ATTRS) {
            // Only this pass writes the marker.
            if a.name.ns == ns!() && &*a.name.local == "data-tracker" {
                continue;
            }
            if tracker && a.name.ns == ns!() && matches!(&*a.name.local, "src" | "srcset" | "style")
            {
                continue;
            }
            if self.out.len() > self.limit {
                self.cut = true;
                break;
            }
            let Some(value) = self.value(&name.local, &a.name, &a.value) else {
                continue;
            };
            self.out.push(' ');
            match a.name.ns {
                ns!() => {}
                ns!(xml) => self.out.push_str("xml:"),
                ns!(xmlns) => {
                    if a.name.local != local_name!("xmlns") {
                        self.out.push_str("xmlns:");
                    }
                }
                ns!(xlink) => self.out.push_str("xlink:"),
                _ => self.out.push_str("unknown_namespace:"),
            }
            self.out.push_str(&a.name.local);
            self.out.push_str("=\"");
            escape(&mut self.out, &value, true);
            self.out.push('"');
        }
        if tracker {
            self.out.push_str(" data-tracker=\"\"");
        }
        self.out.push('>');
        self.run_len = 0;
    }
}

/// The tree as markup, its elements deeper than `MAX_DEPTH` without their own tags, and whether
/// something was left out.
fn write(dom: &Dom, opts: Opts, input: usize) -> (String, bool) {
    let nodes = &dom.nodes;
    // The fragment's content sits under the root element the fragment parser makes.
    let Some(&root) = nodes[0].children.first() else {
        return (String::new(), false);
    };
    let mut w = Writer {
        opts,
        out: String::new(),
        limit: input
            .saturating_mul(4)
            .saturating_add(OUT_SLACK)
            .min(MAX_OUT),
        run_len: 0,
        cut: false,
    };
    // Counted here, in document order and only for what is written.
    let mut run = Run::default();
    let top = Place {
        depth: 0,
        table: false,
    };
    let mut ops: Vec<Op> = nodes[root]
        .children
        .iter()
        .rev()
        .map(|&c| Op::Open(c, top))
        .collect();
    let mut full = false;
    while let Some(op) = ops.pop() {
        let (id, at) = match op {
            Op::Close(name) => {
                w.out.push_str("</");
                w.out.push_str(&name);
                w.out.push('>');
                w.run_len = 0;
                continue;
            }
            Op::Open(id, at) => (id, at),
        };
        if full || w.out.len() > w.limit {
            full = true;
            w.cut = true;
            continue;
        }
        match &nodes[id].kind {
            Kind::Text(t) => {
                if at.table && !t.bytes().all(|b| b.is_ascii_whitespace()) {
                    w.cut = true;
                    continue;
                }
                let raw = !opts.fragment
                    && nodes[id].parent.is_some_and(|p| match &nodes[p].kind {
                        Kind::Element { name, .. } => {
                            name.ns == ns!(html) && name.local == local_name!("style")
                        }
                        _ => false,
                    });
                if raw {
                    w.out.push_str(t);
                    w.run_len = 0;
                } else if opts.marks {
                    let capped = cap_marks(&mut run, t, &mut w.cut);
                    w.text(&capped);
                } else {
                    w.text(t);
                }
            }
            Kind::Element { name, attrs, .. } => {
                let local = &*name.local;
                if dropped(local, opts.fragment) {
                    continue;
                }
                let html = name.ns == ns!(html);
                if html && local == "style" && at.depth >= MAX_DEPTH {
                    // Its text is written raw, which is only safe where its tag is written too.
                    w.cut = true;
                    continue;
                }
                let mut below = at;
                if html && unwrapped(local) {
                    // No tag of its own; its text stands where the element did.
                } else if at.depth < MAX_DEPTH {
                    w.start(name, attrs);
                    if html && void(local) {
                        continue;
                    }
                    ops.push(Op::Close(name.local.clone()));
                    below = Place {
                        depth: at.depth + 1,
                        table: html && table_part(local),
                    };
                } else {
                    w.cut = true;
                }
                ops.extend(nodes[id].children.iter().rev().map(|&c| Op::Open(c, below)));
            }
            _ => {}
        }
    }
    (w.out, w.cut)
}

/// The time one call may spend, shared by everything it does.
pub(super) struct Budget(Option<Instant>);

impl Budget {
    pub(super) fn new() -> Budget {
        Budget(Some(Instant::now()))
    }

    /// For tests of the other limits, which a loaded machine would otherwise cut short.
    #[cfg(test)]
    pub(super) fn unlimited() -> Budget {
        Budget(None)
    }

    fn spent(&self) -> bool {
        self.0.is_some_and(|start| start.elapsed() >= MAX_TIME)
    }
}

/// `html` parsed once, within the limits (and the time, when there is a budget), and written
/// back out; and whether something was cut or flattened.
fn run(html: &str, budget: Option<&Budget>, opts: Opts) -> (String, bool) {
    let dom = Rc::new(RefCell::new(Dom {
        nodes: vec![node(Kind::Document)],
        elements: 0,
        work: 0,
        bytes: 0,
        errors: 0,
        over: false,
    }));
    let sink = Sink {
        dom: dom.clone(),
        document: Rc::new(Handle {
            id: 0,
            name: nameless(),
        }),
    };
    let mut parser = parse_fragment(
        sink,
        // Every piece would otherwise lose a U+FEFF it starts with.
        ParseOpts {
            tokenizer: TokenizerOpts {
                discard_bom: false,
                ..Default::default()
            },
            ..Default::default()
        },
        QualName::new(None, ns!(html), local_name!("div")),
        vec![],
        false,
    );
    let mut rest = html;
    while !rest.is_empty() && !dom.borrow().over && !budget.is_some_and(Budget::spent) {
        let mut end = CHUNK.min(rest.len());
        while !rest.is_char_boundary(end) {
            end += 1;
        }
        parser.process(StrTendril::from_slice(&rest[..end]));
        rest = &rest[end..];
    }
    let cut = !rest.is_empty();
    parser.finish();
    let d = dom.borrow();
    let (out, written_cut) = write(&d, opts, html.len());
    (out, cut || d.over || written_cut)
}

/// The first parse, for the sanitizer to read: text in pieces, and no tag the sanitizer would
/// move text around.
pub(super) fn bound(html: &str, budget: &Budget, fragment: bool) -> (String, bool) {
    let opts = Opts {
        pieces: true,
        fragment,
        marks: false,
    };
    run(html, Some(budget), opts)
}

/// What the sanitizer wrote for a fragment, parsed once more and written out as the tree the
/// editor will show: combining marks are counted on this tree, so nothing moves them afterwards.
/// The input is already bounded and sanitized, so only the parser's own limits apply.
pub(super) fn finish(html: &str) -> (String, bool) {
    let opts = Opts {
        pieces: false,
        fragment: true,
        marks: true,
    };
    run(html, None, opts)
}

/// A remote image that is a tracking pixel: 1 pixel or less across, or hidden by its own style.
/// The writer leaves its address out and marks it, so it is counted and never kept or listed.
fn is_tracker(attrs: &[Attribute]) -> bool {
    let get = |name: &str| {
        attrs
            .iter()
            .find(|a| a.name.ns == ns!() && &*a.name.local == name)
            .map(|a| &*a.value)
    };
    let remote = get("src").is_some_and(|s| super::web_url(s).is_some())
        || get("srcset").is_some_and(|s| !super::srcset_images(s).1.is_empty());
    remote
        && (get("width").is_some_and(tiny)
            || get("height").is_some_and(tiny)
            || get("style").is_some_and(super::css::hides))
}

/// How much of the style is whole declarations: up to its last semicolon outside strings, comments
/// and brackets.
fn whole_declarations(style: &str) -> usize {
    let (mut quote, mut depth, mut end) = (None, 0u32, 0);
    let mut chars = style.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                chars.next();
            }
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '/') if chars.next_if(|&(_, n)| n == '*').is_some() => {
                match style[i + 2..].find("*/") {
                    Some(n) => {
                        let stop = i + 2 + n + 2;
                        while chars.next_if(|&(j, _)| j < stop).is_some() {}
                    }
                    None => break,
                }
            }
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth = depth.saturating_sub(1),
            (None, ';') if depth == 0 => end = i + 1,
            _ => {}
        }
    }
    end
}

/// A width or height of 1 pixel or less, read as HTML reads a dimension: the leading number
/// counts and whatever follows it is ignored, except that a percentage is not a pixel size.
fn tiny(size: &str) -> bool {
    let size = size.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let digits = size.bytes().take_while(u8::is_ascii_digit).count();
    let mut end = digits;
    if size[end..].starts_with('.') {
        end += 1 + size[end + 1..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
    }
    if (digits == 0 && end <= 1) || size[end..].starts_with('%') {
        return false;
    }
    size[..end].parse::<f32>().is_ok_and(|n| n <= 1.0)
}
