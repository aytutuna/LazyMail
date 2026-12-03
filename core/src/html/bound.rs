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
use unicode_script::{Script, UnicodeScript};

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
/// Nonspacing marks one base letter keeps in a fragment, and the parts of them that the generic
/// and the other-script classes may take (see `Class`). Spacing marks have their own count.
/// A shin keeps its dot besides, and Arabic and Syriac letters a fifth mark (`MAX_LONG_MARKS`).
const MAX_MARKS: u32 = 4;
/// A fifth mark: on an Arabic letter that has a harakah or shadda (the Quran editions), on a
/// Syriac letter that has a Latin dot or line below (two vowels and dots in the Peshitta).
const MAX_LONG_MARKS: u32 = 5;
/// Generic marks keep two above the letter and two below or attached to it.
const MAX_GENERIC_MARKS: u32 = 2;
const MAX_OTHER_MARKS: u32 = 2;
/// East Syriac puts a vowel, a zqapha or rwaha and a dot on one letter.
const MAX_SYRIAC_MARKS: u32 = 3;
/// The Peshitta has no more than two Syriac marks below one letter.
const MAX_SYRIAC_BELOW: u32 = 2;
/// The IndoPak Quran puts up to four waqf signs on one letter (a fatha and ۚۛۖۙ), or a few signs
/// and annotation marks together. The tall marks (waqf, annotation, maddah, hamza above and the
/// superscript alef) are four at most, three once an annotation mark is among them, and never
/// more than two of them annotation marks.
const MAX_WAQF: u32 = 4;
const MAX_ANNOTATION: u32 = 2;
const MAX_TALL: u32 = 4;
const MAX_TALL_WITH_ANNOTATION: u32 = 3;
/// How far the tall marks reach together, in tenths of a px at 32 px, each by the height it
/// rises when drawn (see `tall_height`): the Arabic letter with the most real ink above it, a
/// fatha and four waqf signs (نَۚۛۖۙ), sums to 400 here. A second mark above the letter (a shadda
/// beside a harakah) adds its own rise.
const MAX_TALL_HEIGHT: u32 = 400;
/// How far the marks under an Arabic or Latin letter reach together, by `low_weight`: a kasratan
/// and U+06ED (حٍۭ) and a kasra, a hamza below and U+06ED (ي ِ ٕ ۭ) are the deepest real stacks
/// on a letter with a descender. An alef has none, so its hamza below weighs nothing.
const MAX_LOW_WEIGHT: u32 = 210;
/// How far the marks below a Syriac letter reach together, by `syriac_low` (fitted to rendered
/// stacks on dalath): the Peshitta's dalath with a vowel, a line and a dot below, 18 px.
const MAX_SYRIAC_LOW: u32 = 137;
/// Subjoined letters one letter keeps: Marchen three, Tibetan seven (the Kalachakra monogram).
/// A Tibetan letter with more than `MAX_STACK_FREE` of them keeps at most one a-chung or u below
/// besides, as that monogram does; with fewer, two marks below at most, which reach about 40 px at
/// 32 px against the monogram's 45.
const MAX_SUBJOINED: u32 = 3;
const MAX_SUBJOINED_TIBETAN: u32 = 7;
const MAX_STACK_FREE: u32 = 4;
const MAX_TIBETAN_LOW: u32 = 2;
/// A bare Tibetan letter reaches 19 px below with four marks there, at 32 px.
const MAX_TIBETAN_LOW_BARE: u32 = 4;
/// Below vowel signs (the Indic scripts) one letter keeps.
const MAX_BELOW_VOWELS: u32 = 1;
/// Letters stacked under a base by a virama or a subjoiner: two in real Southeast Asian text
/// (Khmer ស្ត្រី), four in the Telugu and Kannada spelling of Sanskrit (కార్త్స్న్య).
const MAX_STACKED: u32 = 2;
const MAX_STACKED_DRAVIDIAN: u32 = 4;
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

fn is_mark(c: char) -> bool {
    matches!(
        get_general_category(c),
        GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark
    )
}

/// Spacing marks mostly draw beside the letter, but a few (Batak U+1BEE) stack, so they are counted
/// on their own and neither count with the other marks nor end a run.
fn spacing_mark(c: char) -> bool {
    get_general_category(c) == GeneralCategory::SpacingMark
}

/// Characters that draw nothing of their own, so they neither end a run of marks nor count in it.
fn invisible(c: char) -> bool {
    matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
        || get_general_category(c) == GeneralCategory::Format
}

/// Viramas and subjoiners that put the next letter under the one before it, with how many letters
/// one base keeps stacked this way. Devanagari-style viramas join letters sideways and are not here.
fn stacker(c: char) -> Option<u32> {
    match c {
        '\u{c4d}' | '\u{ccd}' => Some(MAX_STACKED_DRAVIDIAN),
        '\u{1039}' | '\u{17d2}' | '\u{1a60}' | '\u{1b44}' | '\u{1bab}' | '\u{a9c0}'
        | '\u{11046}' | '\u{11133}' | '\u{11a47}' | '\u{11a99}' | '\u{11f42}' => Some(MAX_STACKED),
        _ => None,
    }
}

/// Marks whose combining class says above although they draw below the letter.
fn draws_below(c: char) -> bool {
    matches!(c, '\u{656}' | '\u{8d9}')
}

/// What a mark rises to above an Arabic letter, in tenths of a px at 32 px (see
/// `MAX_TALL_HEIGHT`), measured on a rendered ط; marks not measured take the common 125.
fn tall_height(c: char) -> u32 {
    match c {
        '\u{8d4}' | '\u{8d8}' => 133,
        '\u{6d9}' => 115,
        '\u{6da}' => 105,
        '\u{670}' => 98,
        '\u{6db}' => 55,
        '\u{654}' => 54,
        '\u{653}' => 33,
        _ => 125,
    }
}

/// What a second mark above an Arabic letter adds: a harakah or shadda about 6 px, the enclosing
/// marks (U+20D0 and on) a full 13, any other combining mark 10.
fn second_above(c: char) -> u32 {
    match c {
        '\u{64b}'..='\u{652}' | '\u{657}'..='\u{65f}' => 60,
        '\u{20d0}'..='\u{20ff}' => 130,
        _ => 100,
    }
}

/// How far a mark below a letter reaches, in tenths of a px at 32 px, each fitted to rendered
/// stacks on ح and ي in Arial and in system-ui (Segoe UI), whichever is deeper (the marks
/// overlap, so the sums run a little above the drawn depth). Marks
/// not listed take the common 80.
fn low_weight(c: char) -> u32 {
    match c {
        '\u{8cf}'..='\u{8d3}' => 30,
        '\u{650}' => 35,
        '\u{61a}' | '\u{8ed}'..='\u{8ef}' => 50,
        '\u{655}' => 55,
        '\u{8e6}' => 60,
        '\u{8f2}' => 65,
        '\u{8f6}' => 85,
        '\u{65c}' => 90,
        '\u{65f}' => 95,
        '\u{6ea}' | '\u{8e9}' | '\u{8fa}' => 110,
        '\u{8f9}' => 105,
        '\u{656}' | '\u{6e3}' | '\u{6ed}' | '\u{8e3}' => 120,
        '\u{8d9}' => 165,
        _ => 80,
    }
}

/// How far a mark below a Syriac letter reaches, in tenths of a px at 32 px; none for a mark a
/// Syriac letter does not carry below. The Latin dots and lines are the only ones from outside
/// the script.
fn syriac_low(c: char) -> Option<u32> {
    match c {
        '\u{742}' => Some(25),
        '\u{331}' | '\u{325}' => Some(30),
        '\u{323}' => Some(33),
        '\u{330}' => Some(43),
        '\u{73c}' => Some(36),
        '\u{324}' | '\u{650}' | '\u{738}' | '\u{73b}' | '\u{1dfa}' => Some(45),
        '\u{739}' => Some(48),
        '\u{32d}' | '\u{32e}' | '\u{64d}' | '\u{731}' | '\u{746}' => Some(60),
        '\u{655}' => Some(61),
        '\u{734}' => Some(64),
        '\u{737}' | '\u{744}' => Some(68),
        '\u{748}' => Some(69),
        '\u{73e}' => Some(76),
        _ if c.script() == Script::Syriac => Some(70),
        _ => None,
    }
}

/// The combining Latin letters: small letters of their own above the base.
fn combining_letter(c: char) -> bool {
    matches!(c, '\u{363}'..='\u{36f}' | '\u{1dd3}'..='\u{1df4}')
}

fn subjoined(c: char) -> bool {
    matches!(c, '\u{f90}'..='\u{fbc}' | '\u{11c92}'..='\u{11ca7}' | '\u{11caa}'..='\u{11cb0}')
}

/// Tibetan vowel signs above the letter: i, e, ai, o, au and reversed i. Real text has one.
fn tibetan_vowel_above(c: char) -> bool {
    matches!(c, '\u{f72}' | '\u{f7a}'..='\u{f7d}' | '\u{f80}')
}

/// Tibetan anusvara-type signs, one beside the vowel above.
fn tibetan_sign_above(c: char) -> bool {
    matches!(c, '\u{f7e}' | '\u{f82}' | '\u{f83}')
}

/// Tibetan marks that draw below the letter, the subjoined letters apart.
fn tibetan_low(c: char) -> bool {
    matches!(
        c,
        '\u{f18}'
            | '\u{f19}'
            | '\u{f35}'
            | '\u{f37}'
            | '\u{f71}'
            | '\u{f74}'
            | '\u{f77}'
            | '\u{f79}'
            | '\u{f84}'
            | '\u{fc6}'
    )
}

/// Vowel signs that hang under the letter in the Indic scripts (u, uu, vocalic r, rr, l, ll).
fn below_vowel(c: char) -> bool {
    matches!(
        c,
        '\u{941}'..='\u{944}'
            | '\u{956}'
            | '\u{957}'
            | '\u{962}'
            | '\u{963}'
            | '\u{9c1}'..='\u{9c4}'
            | '\u{9e2}'
            | '\u{9e3}'
            | '\u{a41}'
            | '\u{a42}'
            | '\u{ac1}'..='\u{ac4}'
            | '\u{ae2}'
            | '\u{ae3}'
            | '\u{b41}'..='\u{b44}'
            | '\u{b62}'
            | '\u{b63}'
    )
}

/// Where a nonspacing mark counts. Generic marks stack on any letter or reach far into the next
/// line; deep marks belong to scripts whose real text puts up to four on a letter; the Arabic
/// waqf and annotation marks reach far above the line, four of them per letter at most together
/// with the other tall marks (as in the IndoPak Quran), three if one is an annotation mark, and
/// two annotation marks; the marks of every other script are limited to two, Syriac's to three.
enum Class {
    Generic,
    Deep,
    Waqf,
    Annotation,
    Other,
}

fn class(c: char) -> Class {
    match c {
        '\u{300}'..='\u{36f}'
        | '\u{483}'..='\u{489}'
        | '\u{64b}'..='\u{652}'
        | '\u{656}'..='\u{65f}'
        | '\u{6e1}'
        | '\u{e31}'
        | '\u{e34}'..='\u{e37}'
        | '\u{e47}'..='\u{e4e}'
        | '\u{eb1}'
        | '\u{eb4}'..='\u{eb7}'
        | '\u{ebb}'
        | '\u{ec8}'..='\u{ece}'
        | '\u{1ab0}'..='\u{1aff}'
        | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20ff}'
        | '\u{fe20}'..='\u{fe2f}' => Class::Generic,
        '\u{6d6}'..='\u{6dc}' => Class::Waqf,
        '\u{610}'..='\u{61a}'
        | '\u{6df}'..='\u{6e0}'
        | '\u{6e2}'..='\u{6ed}'
        | '\u{897}'..='\u{89f}'
        | '\u{8ca}'..='\u{8ff}' => Class::Annotation,
        '\u{653}'..='\u{655}' | '\u{670}' | '\u{951}'..='\u{954}' | '\u{1cd0}'..='\u{1cff}' => {
            Class::Deep
        }
        _ => match c.script() {
            Script::Tibetan
            | Script::Hebrew
            | Script::Devanagari
            | Script::Bengali
            | Script::Gurmukhi
            | Script::Gujarati
            | Script::Oriya
            | Script::Tamil
            | Script::Telugu
            | Script::Kannada
            | Script::Malayalam
            | Script::Sinhala
            | Script::Grantha
            | Script::Tirhuta
            | Script::Chakma
            | Script::Sharada
            | Script::Brahmi
            | Script::Kaithi
            | Script::Khojki
            | Script::Khudawadi
            | Script::Modi
            | Script::Newa
            | Script::Siddham
            | Script::Takri
            | Script::Dogra
            | Script::Nandinagari
            | Script::Soyombo
            | Script::Zanabazar_Square
            | Script::Bhaiksuki
            | Script::Masaram_Gondi
            | Script::Gunjala_Gondi
            | Script::Dives_Akuru
            | Script::Saurashtra
            | Script::Syloti_Nagri
            | Script::Meetei_Mayek
            | Script::Limbu
            | Script::Lepcha
            | Script::Myanmar
            | Script::Khmer
            | Script::Tai_Tham
            | Script::Lao
            | Script::Thai
            | Script::Javanese
            | Script::Balinese
            | Script::Sundanese
            | Script::Batak
            | Script::Cham
            | Script::Buginese
            | Script::Tai_Viet
            | Script::Rejang
            | Script::Gurung_Khema
            | Script::Marchen
            | Script::Kharoshthi => Class::Deep,
            _ => Class::Other,
        },
    }
}

/// The marks a base letter has so far.
#[derive(Clone, Copy, Default)]
struct Run {
    /// The nonspacing marks kept, to drop a repeat.
    seen: [Option<char>; 6],
    total: u32,
    /// The dot of a shin or sin is part of the letter, so one of them stays out of the total.
    dot: bool,
    shin: bool,
    above: u32,
    below: u32,
    other: u32,
    waqf: u32,
    annotation: u32,
    spacing: u32,
    subjoined: u32,
    below_vowels: u32,
    tibetan_above: u32,
    tibetan_sign: u32,
    tibetan_low: u32,
    /// A mark below other than an a-chung or u, which a tall Tibetan stack does not take.
    tibetan_odd: bool,
    /// The maddah, hamza above and superscript alef, which are as tall as the waqf signs.
    tall: u32,
    /// What the tall marks and a second mark above reach together, see `MAX_TALL_HEIGHT`.
    height: u32,
    /// What the marks below reach together, see `MAX_LOW_WEIGHT`.
    low_weight: u32,
    /// Marks of a Syriac letter other than the Latin dot and lines, which are the only ones a
    /// fifth mark may be.
    syriac_plain: u32,
    syriac_below: u32,
    /// What the marks below a Syriac letter reach together, see `MAX_SYRIAC_LOW`.
    syriac_depth: u32,
    harakah: bool,
    latin_dot: bool,
    syriac: bool,
    stacked: u32,
    /// A stacker came last, so a letter that follows is stacked under the base.
    pending: bool,
    /// The base is alpha, iota or upsilon, the vowels that take length marks: a length mark, a
    /// breathing and an accent may all sit above it.
    greek: bool,
    /// The base is Arabic: a shadda, a vowel and an overline (U+0305) may all sit above it, as in
    /// some Quran editions.
    arabic: bool,
    /// The base is an alef, which has no descender: a hamza below it (U+0625) weighs nothing.
    alef: bool,
    /// Which of the three kinds a Greek or Arabic base takes above are there so far (1, 2 and 4),
    /// 8 for anything else.
    above_kinds: u8,
}

impl Run {
    /// Counts a nonspacing mark and says whether the letter is still within every cap. `earlier`
    /// holds the marks that came before the character `d` is a part of: a repeat of one of those
    /// is crafted, while two equal marks in one character's decomposition are real text.
    fn add(&mut self, d: char, earlier: &[Option<char>; 6]) -> bool {
        // Tibetan subjoined letters are letters, not diacritics: Sanskrit written in Tibetan
        // script doubles them (རྨྨ). They have a count of their own.
        let letter = subjoined(d) && d.script() == Script::Tibetan;
        if !letter {
            if earlier.contains(&Some(d)) {
                return false;
            }
            if let Some(slot) = self.seen.iter_mut().find(|s| s.is_none()) {
                *slot = Some(d);
            }
        }
        if matches!(d, '\u{64b}'..='\u{652}') {
            self.harakah = true;
        }
        if matches!(d, '\u{323}' | '\u{330}' | '\u{331}') {
            self.latin_dot = true;
        } else if self.syriac {
            self.syriac_plain += 1;
        }
        if self.shin && matches!(d, '\u{5c1}' | '\u{5c2}') && !self.dot {
            self.dot = true;
        } else if !letter {
            self.total += 1;
        }
        let ccc = CanonicalCombiningClassMapBorrowed::new().get_u8(d);
        // By canonical combining class: 200 to 213, 218 to 226, 233 (double below) and 240 draw
        // below, as do 29 and 32 (Arabic kasratan and kasra, which sit among the above classes);
        // 214 and 216 are attached above, 228 above left, the rest above.
        let low = matches!(ccc, 29 | 32 | 200..=213 | 218..=226 | 233 | 240) || draws_below(d);
        let mut syriac_fits = true;
        if self.syriac && low {
            self.syriac_depth += syriac_low(d).unwrap_or(MAX_SYRIAC_LOW + 1);
            syriac_fits = self.syriac_depth <= MAX_SYRIAC_LOW;
        }
        let within = match class(d) {
            Class::Generic => {
                if low {
                    self.below += 1;
                    self.low_weight += low_weight(d);
                    self.below <= MAX_GENERIC_MARKS && self.low_weight <= MAX_LOW_WEIGHT
                } else {
                    if self.arabic && self.above > 0 {
                        self.height += second_above(d);
                    }
                    // a small letter above takes the room of two marks
                    self.above += if combining_letter(d) {
                        MAX_GENERIC_MARKS
                    } else {
                        1
                    };
                    self.above <= self.above_cap(d) && self.height <= MAX_TALL_HEIGHT
                }
            }
            Class::Other => {
                self.other += 1;
                if d.script() == Script::Syriac && low {
                    self.syriac_below += 1;
                }
                self.syriac_below <= MAX_SYRIAC_BELOW
                    && self.other
                        <= if d.script() == Script::Syriac {
                            MAX_SYRIAC_MARKS
                        } else {
                            MAX_OTHER_MARKS
                        }
            }
            Class::Waqf => {
                self.waqf += 1;
                self.height += tall_height(d);
                self.waqf <= MAX_WAQF && self.tall_fits()
            }
            Class::Annotation => {
                self.annotation += 1;
                self.height += tall_height(d);
                let mut within = self.annotation <= MAX_ANNOTATION && self.tall_fits();
                if low {
                    self.below += 1;
                    self.low_weight += low_weight(d);
                    within &= self.below <= MAX_GENERIC_MARKS && self.low_weight <= MAX_LOW_WEIGHT;
                }
                within
            }
            Class::Deep => {
                if subjoined(d) {
                    self.subjoined += 1;
                    if d.script() == Script::Tibetan {
                        self.subjoined <= MAX_SUBJOINED_TIBETAN && self.tibetan_fits()
                    } else {
                        self.subjoined <= MAX_SUBJOINED
                    }
                } else if tibetan_low(d) {
                    self.tibetan_low += 1;
                    self.tibetan_odd |= !matches!(d, '\u{f71}' | '\u{f74}');
                    self.tibetan_fits()
                } else if matches!(d, '\u{653}' | '\u{654}' | '\u{670}') {
                    self.tall += 1;
                    self.height += tall_height(d);
                    self.tall_fits()
                } else if d == '\u{655}' {
                    if !self.alef {
                        self.low_weight += low_weight(d);
                    }
                    self.low_weight <= MAX_LOW_WEIGHT
                } else if tibetan_vowel_above(d) {
                    self.tibetan_above += 1;
                    self.tibetan_above <= 1
                } else if tibetan_sign_above(d) {
                    self.tibetan_sign += 1;
                    self.tibetan_sign <= 1
                } else if below_vowel(d) {
                    self.below_vowels += 1;
                    self.below_vowels <= MAX_BELOW_VOWELS
                } else {
                    true
                }
            }
        };
        let long = (self.arabic && self.harakah) || (self.syriac && self.latin_dot);
        within
            && syriac_fits
            && self.total <= if long { MAX_LONG_MARKS } else { MAX_MARKS }
            && (!self.syriac
                || self.syriac_plain
                    <= if self.total > MAX_MARKS {
                        MAX_SYRIAC_MARKS
                    } else {
                        MAX_MARKS
                    })
    }

    fn tall_fits(&self) -> bool {
        let tall = self.waqf + self.annotation + self.tall;
        tall <= MAX_TALL
            && (self.annotation == 0 || tall <= MAX_TALL_WITH_ANNOTATION)
            && self.height <= MAX_TALL_HEIGHT
    }

    fn tibetan_fits(&self) -> bool {
        self.tibetan_low
            <= if self.subjoined == 0 {
                MAX_TIBETAN_LOW_BARE
            } else {
                MAX_TIBETAN_LOW
            }
            && (self.subjoined <= MAX_STACK_FREE || (self.tibetan_low <= 1 && !self.tibetan_odd))
    }
}

impl Run {
    /// A virama or subjoiner stacks the next letter under the base. It has a count of its own and
    /// stays out of the total, so the marks of the last stacked letter still fit; one that comes
    /// straight after another, with no letter between, is a repeated mark.
    fn stack(&mut self, limit: u32) -> bool {
        let repeated = self.pending;
        self.pending = true;
        self.stacked += 1;
        !repeated && self.stacked <= limit
    }

    /// Marks above that a letter keeps. Greek bases take a third when it completes a length mark,
    /// a breathing and an accent, as in Ancient Greek grammar books; Arabic bases when it
    /// completes a shadda, a vowel and an overline.
    fn above_cap(&mut self, d: char) -> u32 {
        let kind = if self.greek {
            match d {
                '\u{304}' | '\u{306}' => 1,
                '\u{308}' | '\u{313}' | '\u{314}' => 2,
                '\u{300}' | '\u{301}' | '\u{342}' => 4,
                _ => 8,
            }
        } else if self.arabic {
            match d {
                '\u{651}' => 1,
                '\u{64b}'..='\u{650}' | '\u{652}' => 2,
                '\u{305}' => 4,
                _ => 8,
            }
        } else {
            return MAX_GENERIC_MARKS;
        };
        self.above_kinds |= if self.above_kinds & kind != 0 {
            8
        } else {
            kind
        };
        if self.above_kinds & 8 == 0 {
            MAX_GENERIC_MARKS + 1
        } else {
            MAX_GENERIC_MARKS
        }
    }
}

/// The text without the marks a base letter has too many of (a repeated nonspacing mark, one past
/// its class's cap or the total, a spacing mark past four), counting a letter written out in
/// parts by its decomposition and carrying `run` on into the next text. `cut` is set when a mark
/// was dropped.
fn cap_marks(run: &mut Run, text: &str, cut: &mut bool) -> String {
    let nfd = DecomposingNormalizer::new_nfd();
    let mut out = String::with_capacity(text.len());
    let mut buf = [0; 4];
    for c in text.chars() {
        if c.is_ascii() {
            *run = Run::default();
            out.push(c);
        } else if invisible(c) {
            // an explicit virama (a joiner or non-joiner after it) stacks nothing
            if matches!(c, '\u{200c}' | '\u{200d}') {
                run.pending = false;
            }
            out.push(c);
        } else if c < '\u{c0}' {
            *run = Run::default();
            out.push(c);
        } else {
            let (mut base, mut marks, mut fits) = (false, *run, true);
            let mut earlier = run.seen;
            for d in nfd.normalize(c.encode_utf8(&mut buf)).chars() {
                if let Some(limit) = stacker(d) {
                    fits &= marks.stack(limit);
                } else if marks.pending && get_general_category(d) == GeneralCategory::OtherLetter {
                    marks.pending = false;
                } else if is_mark(d) {
                    fits &= marks.add(d, &earlier);
                } else if spacing_mark(d) {
                    marks.spacing += 1;
                    fits &= marks.spacing <= MAX_MARKS;
                } else {
                    (base, marks, fits) = (true, Run::default(), true);
                    marks.greek = matches!(
                        d,
                        '\u{391}' | '\u{399}' | '\u{3a5}' | '\u{3b1}' | '\u{3b9}' | '\u{3c5}'
                    );
                    marks.arabic = d.script() == Script::Arabic;
                    marks.alef = d == '\u{627}';
                    marks.syriac = d.script() == Script::Syriac;
                    marks.shin = d == '\u{5e9}';
                    earlier = [None; 6];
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
            if link {
                // A dropped remote image address is left as a stand-in, so it is still counted.
                let remote = tag == "img"
                    && match &*name.local {
                        "srcset" => super::srcset_remote(&value),
                        "src" => super::is_remote(&value),
                        _ => false,
                    };
                return remote.then_some(Cow::Borrowed("http://dropped.invalid/"));
            }
            let mut end = cap;
            while !value.is_char_boundary(end) {
                end -= 1;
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
        for a in attrs.iter().take(MAX_ATTRS) {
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
pub(super) struct Budget(Instant);

impl Budget {
    pub(super) fn new() -> Budget {
        Budget(Instant::now())
    }

    fn spent(&self) -> bool {
        self.0.elapsed() >= MAX_TIME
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
