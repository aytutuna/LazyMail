//! A first parse of email HTML into a tree that has a size. The browser-style parser does work no
//! scan of the text can predict (it rebuilds formatting elements in every later block, closes
//! elements that were left open, searches its stack at every stray end tag), so the limits are
//! counted where that work shows: in the tree sink, as the parser builds. The tree is written back
//! out and the sanitizer reads that, so its own parse is linear in a bounded input.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::io;
use std::rc::Rc;
use std::time::{Duration, Instant};

use html5ever::driver::{parse_fragment, ParseOpts};
use html5ever::interface::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::serialize::{serialize, Serialize, SerializeOpts, Serializer, TraversalScope};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{local_name, ns, Attribute, QualName};
use icu_normalizer::DecomposingNormalizer;
use unicode_general_category::{get_general_category, GeneralCategory};

/// Nesting in the tree that is written out; deeper elements lose their tags and keep their content.
pub(super) const MAX_DEPTH: usize = 256;
/// Nesting at which the parse stops: the parser searches its stack of open elements again and
/// again, so a stack of thousands makes the work grow with its square.
const MAX_OPEN: usize = 1_024;
const MAX_ELEMENTS: usize = 100_000;
/// Every new formatting element is compared with the open ones, their attributes cloned and
/// sorted each time, so open formatting elements nest only this far.
const MAX_FORMATTING_OPEN: usize = 128;
/// What those comparisons cost together, in attributes handled, over the whole document.
const MAX_FORMATTING_WORK: usize = 2_000_000;
/// Attributes one element keeps when the tree is written out.
const MAX_ATTRS: usize = 256;
/// Parsing stops after this long, whatever it was busy with: the tokenizer slows down on some
/// input (many attributes in one tag, long runs of references) before the sink sees anything.
const MAX_TIME: Duration = Duration::from_secs(2);
/// Attribute and text bytes together.
const MAX_BYTES: usize = 8 << 20;
/// Each stray end tag costs a walk over the open elements.
const MAX_ERRORS: usize = 20_000;
/// The input goes to the parser in pieces this long, and stops after the piece in which a limit
/// was passed, which keeps what a single piece can still build small.
const CHUNK: usize = 64;
/// Combining marks one base letter keeps in a fragment.
const MAX_MARKS: u32 = 2;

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
    /// Formatting elements from the root down to this node, and their attributes plus one each.
    formatting: usize,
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
        formatting: 0,
        work: 0,
    }
}

fn nameless() -> QualName {
    QualName::new(None, ns!(), local_name!(""))
}

fn is_mark(c: char) -> bool {
    matches!(
        get_general_category(c),
        GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark
    )
}

/// Characters that draw nothing of their own, so they neither end a run of marks nor count in it.
fn invisible(c: char) -> bool {
    matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
        || get_general_category(c) == GeneralCategory::Format
}

/// The text with each base letter's marks cut to `MAX_MARKS` in all, counted as the letter is
/// written out in parts, so a precomposed letter counts its own diacritics. `run` carries on into
/// the next text.
fn cap_marks(run: &mut u32, text: &str) -> String {
    let nfd = DecomposingNormalizer::new_nfd();
    let mut out = String::with_capacity(text.len());
    let mut buf = [0; 4];
    for c in text.chars() {
        if c.is_ascii() {
            *run = 0;
            out.push(c);
        } else if invisible(c) {
            out.push(c);
        } else {
            let (mut base, mut marks) = (false, 0);
            for d in nfd.normalize(c.encode_utf8(&mut buf)).chars() {
                if is_mark(d) {
                    marks += 1;
                } else {
                    base = true;
                    marks = 0;
                }
            }
            if base {
                *run = marks;
                out.push(c);
            } else if *run + marks <= MAX_MARKS {
                *run += marks;
                out.push(c);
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
        let (mut formatting, mut work) = (self.nodes[parent].formatting, self.nodes[parent].work);
        if let Kind::Element { name, attrs, .. } = &self.nodes[child].kind {
            if FORMATTING.contains(&&*name.local) {
                let own = attrs.len() + 1;
                self.work += work + own;
                formatting += 1;
                work += own;
                if formatting > MAX_FORMATTING_OPEN || self.work > MAX_FORMATTING_WORK {
                    self.over = true;
                    return;
                }
            }
        }
        let at = self.position(parent, before);
        self.nodes[child].open = open;
        self.nodes[child].formatting = formatting;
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

/// The serializer looks for the next `<` or `>` through all the rest of a text each time it meets
/// an `&` or a no-break space, so a long text without them takes time with the square of its
/// length, both here and in the sanitizer's parse of what is written. Text goes out in pieces of
/// this many bytes, with an empty comment (which the sanitizer drops) between them.
const PIECE: usize = 512;

/// Elements whose text is not markup: a comment inside would show.
const LITERAL: [&str; 9] = [
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "script",
    "style",
    "textarea",
    "title",
];

fn write_pieces<S: Serializer>(out: &mut S, text: &str, literal: bool) -> io::Result<()> {
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = PIECE.min(rest.len());
        while !rest.is_char_boundary(end) {
            end += 1;
        }
        out.write_text(&rest[..end])?;
        rest = &rest[end..];
        if !rest.is_empty() && !literal {
            out.write_comment("")?;
        }
    }
    Ok(())
}

/// The tree as markup, its elements deeper than `MAX_DEPTH` without their own tags.
struct Written<'a> {
    dom: &'a Dom,
    marks: bool,
    flattened: Cell<bool>,
}

enum Op {
    Open(usize, usize),
    Close(QualName),
}

impl Serialize for Written<'_> {
    fn serialize<S: Serializer>(&self, out: &mut S, _scope: TraversalScope) -> io::Result<()> {
        let nodes = &self.dom.nodes;
        // The fragment's content sits under the root element the fragment parser makes.
        let Some(&root) = nodes[0].children.first() else {
            return Ok(());
        };
        // Counted here, in document order and only for what is written: the parser's own order
        // differs (foster parenting, template content) and the sanitizer drops these elements
        // with their text, which would join the marks around them.
        let mut run = 0;
        let mut ops: Vec<Op> = nodes[root]
            .children
            .iter()
            .rev()
            .map(|&c| Op::Open(c, 0))
            .collect();
        while let Some(op) = ops.pop() {
            match op {
                Op::Close(name) => out.end_elem(name)?,
                Op::Open(id, depth) => match &nodes[id].kind {
                    Kind::Text(t) => {
                        let literal = nodes[id].parent.is_some_and(|p| match &nodes[p].kind {
                            Kind::Element { name, .. } => LITERAL.contains(&&*name.local),
                            _ => false,
                        });
                        if self.marks {
                            write_pieces(out, &cap_marks(&mut run, t), literal)?;
                        } else {
                            write_pieces(out, t, literal)?;
                        }
                    }
                    Kind::Element { name, attrs, .. } => {
                        let kept = depth < MAX_DEPTH;
                        if kept {
                            if attrs.len() > MAX_ATTRS {
                                self.flattened.set(true);
                            }
                            let values: Vec<Cow<str>> = attrs
                                .iter()
                                .take(MAX_ATTRS)
                                .map(|a| {
                                    if self.marks {
                                        Cow::Owned(cap_marks(&mut 0, &a.value))
                                    } else {
                                        Cow::Borrowed(&a.value[..])
                                    }
                                })
                                .collect();
                            out.start_elem(
                                name.clone(),
                                attrs.iter().zip(&values).map(|(a, v)| (&a.name, &v[..])),
                            )?;
                            ops.push(Op::Close(name.clone()));
                        } else {
                            self.flattened.set(true);
                        }
                        if self.marks && matches!(&*name.local, "script" | "style" | "title") {
                            continue;
                        }
                        let below = depth + usize::from(kept);
                        ops.extend(nodes[id].children.iter().rev().map(|&c| Op::Open(c, below)));
                    }
                    _ => {}
                },
            }
        }
        Ok(())
    }
}

/// `html` parsed once within the limits and written back out, and whether something was cut or
/// flattened. With `marks` set, text keeps at most two combining marks per base letter.
pub(super) fn bound(html: &str, marks: bool) -> (String, bool) {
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
        ParseOpts::default(),
        QualName::new(None, ns!(html), local_name!("div")),
        vec![],
        false,
    );
    let (mut rest, start) = (html, Instant::now());
    while !rest.is_empty() && !dom.borrow().over && start.elapsed() < MAX_TIME {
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
    let written = Written {
        dom: &d,
        marks,
        flattened: Cell::new(false),
    };
    let mut out = Vec::new();
    serialize(&mut out, &written, SerializeOpts::default()).expect("writing to memory");
    let shortened = cut || d.over || written.flattened.get();
    (
        String::from_utf8(out).expect("the serializer writes UTF-8"),
        shortened,
    )
}
