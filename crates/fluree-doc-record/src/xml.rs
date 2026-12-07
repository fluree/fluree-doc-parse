//! An XML record read into fields.
//!
//! A record is a tree used as a form: elements that name a field and hold
//! its value. Every element holding text is a field and so is every
//! attribute, in document order. The structure above them is where they
//! are, and is kept in their path.

use crate::record::{
    heap, malformed, malformed_most, trim_in_place, Blocks, Budget, Field, Quoted, Record, Syntax,
};
use crate::RecordError;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::collections::HashMap;
use std::fmt::Write as _;

struct Node {
    /// The element's name: an index into [`Parsed::names`].
    name: u32,
    parent: Option<usize>,
    /// 1-based position among the siblings of the same name, as XPath
    /// counts them.
    nth: usize,
    /// How many siblings have its name, itself included.
    alike: usize,
    /// Each attribute's name (an index into [`Parsed::names`]) and value.
    attributes: Vec<(u32, String)>,
    /// Whether it holds text of its own, outside any child element, that
    /// is not only whitespace.
    text: bool,
    /// Whether an element is written inside it.
    children: bool,
    /// What is read inside it, its descendants' included: a range of
    /// [`Parsed::runs`].
    span: (usize, usize),
}

impl Node {
    /// Whether the element holds text of its own and elements too: a
    /// paragraph with a link in it.
    fn mixed(&self) -> bool {
        self.children && self.text
    }
}

/// What is read inside the root, in document order: a run of text, or a
/// break between two runs that markup makes.
enum Run {
    /// A run of text, as written but for its references.
    Text(String),
    /// Where an element breaks the text: a line or a paragraph.
    Break(Gap),
}

/// What separates two words of a mixed value, from nothing to a paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    /// Nothing: an inline element's tag inside a word (`twice<i>.</i>`).
    None,
    /// Whitespace, a single line break of the source's among it.
    Space,
    /// An empty element (`<br/>`): a line break.
    Line,
    /// A block element's boundary (`<p>`), or a blank line in the text.
    Paragraph,
}

/// A document's elements in document order, the names they use, and what
/// is read inside them.
struct Parsed {
    nodes: Vec<Node>,
    /// Every element and attribute name, once.
    names: Vec<String>,
    runs: Vec<Run>,
}

/// The elements a mixed value reads as part of a line: HTML's inline
/// elements, by their local name in any case. Any other element is a
/// block, and its boundaries break the text into paragraphs.
///
/// A record's prose is HTML-ish when it has markup at all: a link in a
/// paragraph, a word in italics. A schema of the archive's own
/// (`<person>` in a sentence) reads as a block and costs a paragraph
/// break, which splits a sentence; reading a block as inline would fuse
/// two paragraphs' words, which loses one.
pub const INLINE: [&str; 18] = [
    "a", "abbr", "b", "cite", "code", "em", "font", "i", "mark", "q", "s", "small", "span",
    "strong", "sub", "sup", "time", "u",
];

/// Whether an element named `name` is inline ([`INLINE`]).
fn is_inline(name: &[u8]) -> bool {
    let local = name.rsplit(|&b| b == b':').next().unwrap_or(name);
    INLINE
        .iter()
        .any(|i| i.as_bytes().eq_ignore_ascii_case(local))
}

/// How deep elements may nest in a record: [`RecordError::TooDeep`] past it.
///
/// A record is a form, a few levels deep: an asset export nests about six,
/// a news article about ten. Every field carries the path of the elements
/// above it, so a file nested thousands deep is megabytes of paths for a few
/// kilobytes of text, and nothing a person maps. 256 is libxml2's default
/// limit (`xmlParserMaxDepth`), what most XML tooling already refuses past,
/// and leaves real records two orders of magnitude of room.
pub const MAX_DEPTH: usize = 256;

/// Read XML text into a record, within the document's budget
/// ([`Budget::default`]: the limits in effect, `limited_to` and `within`
/// included).
pub fn read(text: &str) -> Result<Record, RecordError> {
    read_within(text, &mut Budget::default())
}

/// Read XML text into a record, spending `budget` on what it takes besides
/// the text ([`crate::read_within`]).
///
/// A value is the element's text as written, its references resolved and
/// its ends trimmed: runs of text a comment, a processing instruction or a
/// CDATA section splits are one value (`AT<![CDATA[&]]>T` is `AT&T`).
///
/// Mixed content, an element holding text of its own and elements too
/// (`<p>The mayor <a>Ada Lind</a> said yes.</p>`), is a field whose value is
/// all the text inside it in document order, its children's included, as a
/// person reads it: an inline element ([`INLINE`]) is part of the line, an
/// empty element (`<br/>`) a line break, any other element's start and end
/// a paragraph break, and so is a blank line in the text. Within a line,
/// runs of whitespace, a single line break among them, are single spaces;
/// paragraphs are separated by one blank line, lines by one line break.
/// Its children are fields too, for their attributes and for a mapping that
/// wants one of them; a reading plan that reads the element does not read
/// them again ([`crate::read_document`]).
///
/// Elements nested deeper than [`MAX_DEPTH`] are refused with
/// [`RecordError::TooDeep`], as soon as the reader reaches them, and a
/// record passing the budget with
/// [`RecordError::TooLarge`], as soon as the reader passes it.
pub fn read_within(text: &str, budget: &mut Budget) -> Result<Record, RecordError> {
    read_into(text, budget)
}

/// Read XML text into a record, charging what it takes to `budget`.
pub(crate) fn read_into(text: &str, budget: &mut Budget) -> Result<Record, RecordError> {
    let Parsed {
        mut nodes,
        names,
        runs,
    } = nodes(text, budget)?;
    if nodes.is_empty() {
        return Err(RecordError::NotARecord("the document has no element"));
    }
    // A node's path and name are its parent's and one step more. Nodes come
    // in document order, so the path and the name of the elements open
    // above a node are one string each, cut back as the walk leaves them:
    // the work and the memory are those of the fields, not of every
    // element's copy of its ancestors' path.
    let mut path = String::new();
    let mut name = String::new();
    // The open elements: each with the lengths `path` and `name` had before
    // it.
    let mut open: Vec<(usize, usize, usize)> = Vec::new();
    let mut fields = Vec::new();
    // The root's name, charged before it is copied.
    let root = budget.copy(&names[nodes[0].name as usize])?;
    for (at, n) in nodes.iter_mut().enumerate() {
        while let Some(&(top, path_len, name_len)) = open.last() {
            if Some(top) == n.parent {
                break;
            }
            open.pop();
            path.truncate(path_len);
            name.truncate(name_len);
        }
        budget.push(&mut open, (at, path.len(), name.len()), &[])?;
        let own = &names[n.name as usize];
        budget.append(&mut path, "/")?;
        budget.append(&mut path, own)?;
        // An index is written only where the source has more than one: a
        // reader addresses `/record/title`, and `/record/title[1]` would
        // make every path in every record carry a number that says nothing.
        if n.alike > 1 {
            // `[`, the digits of a `usize` at most, `]`.
            budget.reserve(&mut path, 22)?;
            let _ = write!(path, "[{}]", n.nth);
        }
        // The name leaves the root out: every field of a record is under
        // it, and a plan that names `title` means the record's.
        if n.parent.is_some() {
            if !name.is_empty() {
                budget.append(&mut name, "/")?;
            }
            budget.append(&mut name, own)?;
        }
        for (attribute, value) in &mut n.attributes {
            // Moved, not copied: its block was charged when it was read.
            let mut value = std::mem::take(value);
            trim_in_place(&mut value);
            if value.is_empty() {
                continue;
            }
            let attribute = &names[*attribute as usize];
            let field_path = budget.concat(&[path.as_str(), "/@", attribute])?;
            let field_name = if name.is_empty() {
                budget.concat(&["@", attribute])?
            } else {
                budget.concat(&[name.as_str(), "/@", attribute])?
            };
            let field = Field::new(field_path, field_name, value);
            budget.push(&mut fields, field, &[])?;
        }
        let inside = &runs[n.span.0..n.span.1];
        // The value is built once, at its longest, and charged before it
        // is: a value is as long as the text it is read from, and a copy of
        // a long one must not pass the limit before it is counted.
        let value = if !n.text {
            String::new()
        } else if n.mixed() {
            let most = collapsed_most(inside);
            budget.charge(heap(most))?;
            let collapsed = collapse(inside);
            // Kept at its length: a copy, charged before it is made, and
            // the block it was built in given back. Shrunk where it is, the
            // block could take two at once (musl moves a block it shrinks
            // past a size class) or stay as large as it was.
            if heap(collapsed.len()) < heap(most) {
                let kept = budget.copy(&collapsed)?;
                drop(collapsed);
                budget.release(heap(most));
                kept
            } else {
                collapsed
            }
        } else {
            // No child: the runs are text, and one value.
            let texts = || {
                inside.iter().filter_map(|r| match r {
                    Run::Text(t) => Some(t.as_str()),
                    Run::Break(_) => None,
                })
            };
            let most = texts().map(str::len).sum();
            budget.charge(heap(most))?;
            let mut whole = String::with_capacity(most);
            texts().for_each(|t| whole.push_str(t));
            // Trimmed where it is, not copied.
            trim_in_place(&mut whole);
            whole
        };
        if !value.is_empty() {
            // The root's own text has no name under the root but its own.
            let field_path = budget.copy(&path)?;
            let field_name = budget.copy(if name.is_empty() { own } else { &name })?;
            // Its value was charged as it was built.
            let field = Field::new(field_path, field_name, value);
            budget.push(&mut fields, field, &[])?;
        }
    }
    Ok(Record {
        syntax: Syntax::Xml,
        root,
        fields,
        tracks: Vec::new(),
        warnings: Vec::new(),
    })
}

/// What is read inside a mixed element, as a person reads it: its words,
/// each separated from the next by the widest gap between them (see
/// [`read`]), and nothing before the first or after the last.
fn collapse(runs: &[Run]) -> String {
    let mut out = String::with_capacity(collapsed_most(runs));
    let mut gap = Gap::None;
    // Line breaks in the current stretch of whitespace: two make a blank
    // line. A stretch may run across runs, `\n` closing one and `\n`
    // opening the next.
    let mut breaks = 0;
    for run in runs {
        let text = match run {
            Run::Break(b) => {
                gap = gap.max(*b);
                continue;
            }
            Run::Text(t) => t,
        };
        for c in text.chars() {
            if c == '\n' {
                breaks += 1;
                gap = gap.max(if breaks >= 2 {
                    Gap::Paragraph
                } else {
                    Gap::Space
                });
            } else if c.is_whitespace() {
                gap = gap.max(Gap::Space);
            } else {
                if !out.is_empty() {
                    out.push_str(match gap {
                        Gap::None => "",
                        Gap::Space => " ",
                        Gap::Line => "\n",
                        Gap::Paragraph => "\n\n",
                    });
                }
                gap = Gap::None;
                breaks = 0;
                out.push(c);
            }
        }
    }
    out
}

/// The most bytes [`collapse`] writes for `runs`: every run, and two bytes
/// a break. It allocates that once; the caller keeps a copy at its length.
fn collapsed_most(runs: &[Run]) -> usize {
    runs.iter()
        .map(|r| match r {
            Run::Text(t) => t.len(),
            Run::Break(_) => 2,
        })
        .sum()
}

/// The root element's name, read up to the root and no further, past a
/// prolog of any length (as [`crate::sniff`] reads it).
///
/// What a reader needs to decide whether a file is a record at all, before
/// reading megabytes of it.
pub fn root_name(text: &str) -> Option<String> {
    crate::head::root(text.chars()).map(|root| root.name)
}

/// Text as a person reads it: the five predefined entities (`&amp;`,
/// `&lt;`...) and character references (`&#233;`, `&#xE9;`) resolved.
///
/// Any other reference, an entity the document declares in its own type
/// (`&co;`), or an `&` that opens no reference, is kept as written rather
/// than failing the value or leaving its other references unresolved.
/// Declared entities are not expanded: that is how a few bytes of markup
/// become gigabytes of text.
pub(crate) fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    unescape_into(raw, &mut out);
    out
}

/// [`unescape`], onto the end of `out`: at most `raw.len()` bytes more,
/// since a reference is never shorter than the character it stands for.
pub(crate) fn unescape_into(raw: &str, out: &mut String) {
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // A reference is short: no name a document uses runs past 32
        // bytes, and a stray `&` is not a reason to read the whole text.
        let window = &rest.as_bytes()[1..rest.len().min(34)];
        let resolved = window
            .iter()
            .position(|&b| b == b';')
            .and_then(|end| Some((reference(&rest[1..1 + end])?, end + 2)));
        match resolved {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
}

/// The character a reference's name (between `&` and `;`) stands for.
fn reference(name: &str) -> Option<char> {
    match name {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "apos" => Some('\''),
        "quot" => Some('"'),
        _ => {
            let n = name.strip_prefix('#')?;
            let (digits, radix) = match n.strip_prefix('x') {
                Some(hex) => (hex, 16),
                None => (n, 10),
            };
            if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                return None;
            }
            // No NUL: XML has no character zero.
            u32::from_str_radix(digits, radix)
                .ok()
                .and_then(char::from_u32)
                .filter(|&c| c != '\0')
        }
    }
}

/// The names a document uses, each kept once: a record of a million `<a/>`
/// holds the name `a` once, not a million times.
#[derive(Default)]
struct Names {
    all: Vec<String>,
    ids: HashMap<String, u32>,
    /// By name, the last element it named an attribute of, counted from 1:
    /// an attribute named twice in one element is told in one step.
    marks: Vec<usize>,
}

impl Names {
    /// The index of `name`, kept and charged to `budget` the first time.
    fn id(&mut self, name: &[u8], budget: &mut Budget) -> Result<u32, RecordError> {
        let name = String::from_utf8_lossy(name);
        if let Some(&id) = self.ids.get(name.as_ref()) {
            return Ok(id);
        }
        let id = u32::try_from(self.all.len())
            .map_err(|_| RecordError::NotARecord("the document uses too many names"))?;
        // The name and its copy in the map, each charged before it is made,
        // and the table the map grows into when it is full, the one it
        // leaves given back once the name is in.
        let left = budget.insert::<(String, u32)>(self.ids.len(), self.ids.capacity(), &[])?;
        let key = budget.copy(&name)?;
        self.ids.insert(key, id);
        budget.release(left);
        let name = budget.copy(&name)?;
        budget.push(&mut self.all, name, &[])?;
        budget.push(&mut self.marks, 0, &[])?;
        Ok(id)
    }
}

/// The document's elements, names and runs, every one charged to `budget`
/// as it is read.
fn nodes(text: &str, budget: &mut Budget) -> Result<Parsed, RecordError> {
    // The message of a refusal for malformed text, made while all that was
    // read is held: set aside until the text is read.
    budget.charge(malformed_most())?;
    let mut reader = reader(text);
    let mut nodes: Vec<Node> = Vec::new();
    let mut names = Names::default();
    let mut runs: Vec<Run> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut opened = Opened::new(text);
    // How many children of each element have each name.
    let mut counts: HashMap<(Option<usize>, u32), usize> = HashMap::new();
    let mut closed_root = false;
    loop {
        opened.ahead(reader.buffer_position() as usize, open.len(), budget)?;
        let event = reader
            .read_event()
            .map_err(|e| malformed(format_args!("{e}")))?;
        let run = match event {
            Event::Start(_) | Event::Empty(_) if closed_root => {
                return Err(malformed(format_args!("more than one root element")));
            }
            Event::Start(e) => {
                if open.len() >= MAX_DEPTH {
                    return Err(RecordError::TooDeep { limit: MAX_DEPTH });
                }
                opened.open(e.name().as_ref(), open.len(), budget)?;
                if !open.is_empty() && !is_inline(e.name().as_ref()) {
                    gap(&mut runs, Gap::Paragraph, budget)?;
                }
                let element = Element {
                    parent: open.last().copied(),
                    tag: &e,
                    at: runs.len(),
                };
                let at = push(&mut nodes, &mut names, &mut counts, element, budget)?;
                budget.push(&mut open, at, &[])?;
                continue;
            }
            Event::Empty(e) => {
                if open.len() >= MAX_DEPTH {
                    return Err(RecordError::TooDeep { limit: MAX_DEPTH });
                }
                if !open.is_empty() {
                    gap(&mut runs, Gap::Line, budget)?;
                }
                let element = Element {
                    parent: open.last().copied(),
                    tag: &e,
                    at: runs.len(),
                };
                push(&mut nodes, &mut names, &mut counts, element, budget)?;
                closed_root = open.is_empty();
                continue;
            }
            // Text outside the root is no value, and is not copied. Inside,
            // a run is never longer than what it is read from, and is
            // charged at that before it is built. The text is UTF-8, so
            // `from_utf8_lossy` borrows it and copies nothing.
            Event::Text(_) | Event::CData(_) if open.is_empty() => continue,
            Event::Text(t) => {
                budget.charge(heap(t.len()))?;
                unescape(&String::from_utf8_lossy(&t))
            }
            Event::CData(t) => {
                budget.charge(heap(t.len()))?;
                String::from_utf8_lossy(&t).into_owned()
            }
            Event::End(e) => {
                // An end tag closing no element, or another than the last
                // opened, is refused here.
                opened.close(e.name().as_ref())?;
                if let Some(at) = open.pop() {
                    nodes[at].span.1 = runs.len();
                    let block = !is_inline(names.all[nodes[at].name as usize].as_bytes());
                    if !open.is_empty() && block {
                        gap(&mut runs, Gap::Paragraph, budget)?;
                    }
                }
                closed_root = open.is_empty();
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        if let Some(&at) = open.last() {
            if !run.trim().is_empty() {
                nodes[at].text = true;
            }
            // Its block was charged before it was built.
            budget.push(&mut runs, Run::Text(run), &[])?;
        }
    }
    if let Some(&at) = open.last() {
        return Err(malformed(format_args!(
            "`<{}>` is never closed",
            Quoted(&names.all[nodes[at].name as usize])
        )));
    }
    budget.release(malformed_most());
    for n in &mut nodes {
        n.alike = counts[&(n.parent, n.name)];
    }
    Ok(Parsed {
        nodes,
        names: names.all,
        runs,
    })
}

/// A reader of `text` that leaves telling whether an end tag closes the
/// element last opened to [`Opened::close`]: quick-xml's own check copies
/// the names it compares into its error, a name of megabytes held twice
/// more, uncharged, and quoted whole.
pub(crate) fn reader(text: &str) -> Reader<&[u8]> {
    let mut reader = Reader::from_str(text);
    let config = reader.config_mut();
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    reader
}

/// The elements open, as quick-xml keeps them and as the reader checks
/// them.
///
/// quick-xml keeps the names of the elements open (their names end to end
/// and where each starts, two lists it grows as a `Vec` grows) whether it
/// checks end tags or not. They grow inside the parser, before the element
/// is handed over, so the growth is charged ahead: before each event is
/// read, [`Opened::ahead`] looks at what opens the text left and, for a
/// start tag, charges the blocks its name makes the lists grow into.
///
/// The reader checks each end tag itself ([`reader`]), against where the
/// name of the element it closes is in the text: a list of its own, of
/// two numbers an element, charged as it grows.
pub(crate) struct Opened<'t> {
    /// The text, past a byte order mark, as quick-xml counts it.
    text: &'t str,
    /// The bytes of the names held.
    names: usize,
    /// The room in the list of names.
    names_capacity: usize,
    /// The room in the list of where each starts.
    starts_capacity: usize,
    /// What [`Opened::ahead`] charged for the event about to be read.
    ahead: usize,
    /// Where the name of the start tag about to be read starts in `text`.
    next: usize,
    /// Where the name of each element open starts in `text`, and its
    /// length.
    open: Vec<(usize, usize)>,
}

impl<'t> Opened<'t> {
    /// No element open yet in `text`.
    pub(crate) fn new(text: &'t str) -> Self {
        Self {
            // quick-xml passes over a byte order mark opening the text,
            // and counts its positions from after it.
            text: text.strip_prefix('\u{feff}').unwrap_or(text),
            names: 0,
            names_capacity: 0,
            starts_capacity: 0,
            ahead: 0,
            next: 0,
            open: Vec::new(),
        }
    }

    /// Before quick-xml reads its next event, at byte `at` of the text,
    /// with `depth` elements open: when the event is a start tag, charge
    /// the blocks quick-xml's lists grow into to keep its name, before it
    /// grows them. What was charged for the event before is given back,
    /// unless [`Opened::open`] took it as the element's own.
    pub(crate) fn ahead(
        &mut self,
        at: usize,
        depth: usize,
        budget: &mut Budget,
    ) -> Result<(), RecordError> {
        budget.release(std::mem::take(&mut self.ahead));
        if let Some(name) = self.text.as_bytes().get(at..).and_then(start_name) {
            let (starts, names) = self.growth(name, depth);
            let ahead = heap(starts * size_of::<usize>()) + heap(names);
            budget.charge(ahead)?;
            self.ahead = ahead;
            // Past the tag's `<`.
            self.next = at + 1;
        }
        Ok(())
    }

    /// The room each list grows to when an element of a name of `name`
    /// bytes opens under `depth` others: 0 for a list that does not grow.
    fn growth(&self, name: usize, depth: usize) -> (usize, usize) {
        let starts = if depth == self.starts_capacity {
            (2 * self.starts_capacity).max(4)
        } else {
            0
        };
        let need = self.names + name;
        let names = if need > self.names_capacity {
            need.max(2 * self.names_capacity).max(8)
        } else {
            0
        };
        (starts, names)
    }

    /// An element named `name` opened under `depth` others: the lists'
    /// growth, charged ahead, is the element's own; the block each list
    /// leaves is given back. Where its name is goes on the reader's list.
    pub(crate) fn open(
        &mut self,
        name: &[u8],
        depth: usize,
        budget: &mut Budget,
    ) -> Result<(), RecordError> {
        budget.release(std::mem::take(&mut self.ahead));
        let (starts, names) = self.growth(name.len(), depth);
        if starts > 0 {
            budget.charge(heap(starts * size_of::<usize>()))?;
            budget.release(heap(self.starts_capacity * size_of::<usize>()));
            self.starts_capacity = starts;
        }
        if names > 0 {
            budget.charge(heap(names))?;
            budget.release(heap(self.names_capacity));
            self.names_capacity = names;
        }
        self.names += name.len();
        debug_assert_eq!(
            self.text.as_bytes().get(self.next..self.next + name.len()),
            Some(name),
            "the start tag read is the one looked at ahead"
        );
        budget.push(&mut self.open, (self.next, name.len()), &[])
    }

    /// An end tag naming `name` read: it closes the element last opened, or
    /// the text is malformed.
    pub(crate) fn close(&mut self, name: &[u8]) -> Result<(), RecordError> {
        let Some((start, len)) = self.open.pop() else {
            return Err(malformed(format_args!(
                "`</{}>` closes no element",
                Quoted::bytes(name)
            )));
        };
        self.names -= len;
        let expected = &self.text.as_bytes()[start..start + len];
        if name != expected {
            return Err(malformed(format_args!(
                "`</{}>` closes `<{}>`",
                Quoted::bytes(name),
                Quoted::bytes(expected)
            )));
        }
        Ok(())
    }
}

/// The length of the name of the start tag `rest` opens with, as quick-xml
/// reads it: up to the first whitespace in the tag, which ends at its first
/// `>` outside quotes. `None` when `rest` opens with no start tag (text, an
/// end tag, a comment, a declaration, an instruction, a tag left open) or
/// with an empty-element tag (`<a/>`), whose name quick-xml does not keep.
fn start_name(rest: &[u8]) -> Option<usize> {
    let tag = rest.strip_prefix(b"<")?;
    if matches!(tag.first(), None | Some(b'/' | b'!' | b'?')) {
        return None;
    }
    let mut quote = None;
    let mut name = None;
    for (i, &b) in tag.iter().enumerate() {
        if name.is_none() && matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            name = Some(i);
        }
        match (quote, b) {
            (Some(q), _) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'\'' | b'"') => quote = Some(b),
            (None, b'>') => return (tag[..i].last() != Some(&b'/')).then(|| name.unwrap_or(i)),
            (None, _) => {}
        }
    }
    None
}

/// A break of `kind` after the last run: the wider of it and the break
/// already there, if the last run is one.
fn gap(runs: &mut Vec<Run>, kind: Gap, budget: &mut Budget) -> Result<(), RecordError> {
    if let Some(Run::Break(last)) = runs.last_mut() {
        *last = (*last).max(kind);
        return Ok(());
    }
    budget.push(runs, Run::Break(kind), &[])?;
    Ok(())
}

/// An element as its start tag is read: under which, and where its runs
/// start.
struct Element<'e, 'x> {
    parent: Option<usize>,
    tag: &'e BytesStart<'x>,
    at: usize,
}

fn push(
    nodes: &mut Vec<Node>,
    names: &mut Names,
    counts: &mut HashMap<(Option<usize>, u32), usize>,
    element: Element<'_, '_>,
    budget: &mut Budget,
) -> Result<usize, RecordError> {
    let Element { parent, tag, at } = element;
    let name = names.id(tag.name().as_ref(), budget)?;
    // A new entry, and the table it grows into when it is full, the one it
    // leaves given back once the entry is in.
    if !counts.contains_key(&(parent, name)) {
        let left =
            budget.insert::<((Option<usize>, u32), usize)>(counts.len(), counts.capacity(), &[])?;
        counts.insert((parent, name), 0);
        budget.release(left);
    }
    let nth = counts.get_mut(&(parent, name)).expect("just made");
    *nth += 1;
    let nth = *nth;
    let mut attributes = Vec::new();
    // An attribute named twice is read once, at its first: its name marked
    // with this element when it is read, the mark looked at in one step.
    // quick-xml's own check compares each name with every one before it, a
    // time in the square of their number.
    let this = nodes.len() + 1;
    let mut all = tag.attributes();
    all.with_checks(false);
    for a in all.flatten() {
        // A namespace declaration says how to read names, and is no field.
        let k = a.key.as_ref();
        if k == b"xmlns" || k.starts_with(b"xmlns:") {
            continue;
        }
        let id = names.id(k, budget)?;
        let mark = &mut names.marks[id as usize];
        if *mark == this {
            continue;
        }
        *mark = this;
        // The value is never longer than what it is read from, and is
        // charged at that before it is built ([`unescape`] allocates that
        // length once). The text is UTF-8: `from_utf8_lossy` borrows it.
        budget.charge(heap(a.value.len()))?;
        let value = unescape(&String::from_utf8_lossy(&a.value));
        budget.push(&mut attributes, (id, value), &[])?;
    }
    if let Some(p) = parent {
        nodes[p].children = true;
    }
    let node = Node {
        name,
        parent,
        nth,
        alike: 0,
        attributes,
        text: false,
        children: false,
        span: (at, at),
    };
    budget.push(nodes, node, &[])?;
    Ok(nodes.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    fn fields(xml: &str) -> Vec<(String, String, String)> {
        read(xml)
            .unwrap()
            .fields
            .into_iter()
            .map(|f| (f.path, f.name, f.value))
            .collect()
    }

    fn f(path: &str, name: &str, value: &str) -> (String, String, String) {
        (path.into(), name.into(), value.into())
    }

    #[test]
    fn a_flat_record_is_its_fields_in_order() {
        let xml = "<?xml version='1.0' encoding='utf-16'?>\n<record>\n  <id>50417</id>\n  \
                   <title>Résumé approved</title>\n  <summary>null</summary>\n  \
                   <empty/>\n  <blank>  </blank>\n</record>";
        let r = read(xml).unwrap();
        assert_eq!(r.root, "record");
        assert_eq!(r.syntax, Syntax::Xml);
        assert_eq!(
            fields(xml),
            [
                f("/record/id", "id", "50417"),
                f("/record/title", "title", "Résumé approved"),
                // `null` is a value until a reading plan says it is none.
                f("/record/summary", "summary", "null"),
            ]
        );
        assert!(r.has("title") && !r.has("empty"));
        assert_eq!(r.first("id"), Some("50417"));
    }

    #[test]
    fn a_value_reads_as_written_not_as_escaped() {
        assert_eq!(
            fields("<r><a>Q&amp;A &lt;live&gt; caf&#233; caf&#xE9;</a><b><![CDATA[1 < 2 & 3]]></b></r>"),
            [
                f("/r/a", "a", "Q&A <live> café café"),
                f("/r/b", "b", "1 < 2 & 3"),
            ]
        );
    }

    #[test]
    fn nested_and_repeated_fields_keep_one_name_and_their_own_paths() {
        assert_eq!(
            fields(
                "<r><meta><author>Ada</author></meta>\
                 <tags><tag>a</tag><tag>b</tag></tags><tags><tag>c</tag></tags></r>"
            ),
            [
                f("/r/meta/author", "meta/author", "Ada"),
                f("/r/tags[1]/tag[1]", "tags/tag", "a"),
                f("/r/tags[1]/tag[2]", "tags/tag", "b"),
                f("/r/tags[2]/tag", "tags/tag", "c"),
            ]
        );
    }

    #[test]
    fn attributes_are_fields_and_namespace_declarations_are_not() {
        assert_eq!(
            fields(
                "<r xmlns=\"urn:x\" xmlns:d=\"urn:d\" version=\"2\">\
                 <item id=\"7\" d:lang=\"fr\">Texte</item></r>"
            ),
            [
                f("/r/@version", "@version", "2"),
                f("/r/item/@id", "item/@id", "7"),
                f("/r/item/@d:lang", "item/@d:lang", "fr"),
                f("/r/item", "item", "Texte"),
            ]
        );
    }

    #[test]
    fn mixed_content_is_all_the_text_inside_in_document_order() {
        assert_eq!(
            fields(
                "<r><p>The mayor <a href=\"u\">Ada  Lind</a> said\n  <![CDATA[<yes>]]> \
                 <i>twice</i>.</p></r>"
            ),
            [
                f("/r/p", "p", "The mayor Ada Lind said <yes> twice."),
                // The children are fields too, for what they say of
                // themselves.
                f("/r/p/a/@href", "p/a/@href", "u"),
                f("/r/p/a", "p/a", "Ada  Lind"),
                f("/r/p/i", "p/i", "twice"),
            ]
        );
        // Mixed at two levels: each reads all the text inside it.
        assert_eq!(
            fields("<r><p>One <b>two <i>three</i></b> four</p></r>"),
            [
                f("/r/p", "p", "One two three four"),
                f("/r/p/b", "p/b", "two three"),
                f("/r/p/b/i", "p/b/i", "three"),
            ]
        );
        // Text with no element in it, or elements with only whitespace
        // between them, is no mixed content.
        assert_eq!(
            fields("<r><p>a<!-- note -->b</p><q> <x>1</x> <y>2</y> </q></r>"),
            [
                f("/r/p", "p", "ab"),
                f("/r/q/x", "q/x", "1"),
                f("/r/q/y", "q/y", "2"),
            ]
        );
    }

    #[test]
    fn a_value_split_by_a_comment_or_a_cdata_section_is_one_value() {
        // The runs are joined as written, and the whole trimmed: no line
        // break where the markup was, and none taken out of the text.
        assert_eq!(
            fields(
                "<r><t>AT<![CDATA[&]]>T and Hel<!-- c -->lo</t>\
                 <u> One.\n\n<?pi x?>Two. </u></r>"
            ),
            [
                f("/r/t", "t", "AT&T and Hello"),
                f("/r/u", "u", "One.\n\nTwo."),
            ]
        );
    }

    #[test]
    fn markup_that_breaks_a_line_breaks_the_value() {
        // An empty element is a line break.
        assert_eq!(
            fields("<r><body>Line one<br/>Line two</body></r>"),
            [f("/r/body", "body", "Line one\nLine two")]
        );
        // A block element starts and ends a paragraph.
        assert_eq!(
            fields("<r><body>Intro<p>Para A</p><p>Para B</p>Outro</body></r>")[0],
            f("/r/body", "body", "Intro\n\nPara A\n\nPara B\n\nOutro")
        );
        // An inline one is part of the line, inside a word too.
        assert_eq!(
            fields("<r><p>Say <h:em>it</h:em> twice<I>.</I></p></r>")[0],
            f("/r/p", "p", "Say it twice.")
        );
        // A blank line is a paragraph break, a single line break a space,
        // and the widest break of a run of them is the one kept.
        assert_eq!(
            fields(
                "<r><body>First\n  para.\n \n\n Second with <a>link</a>.<br/>\n\n\
                 <br/><div><p>Third.</p></div></body></r>"
            )[0],
            f(
                "/r/body",
                "body",
                "First para.\n\nSecond with link.\n\nThird."
            )
        );
    }

    #[test]
    fn a_reference_the_reader_cannot_resolve_is_kept_as_written() {
        // `&co;` is the document's own entity, which is not expanded: the
        // references beside it are resolved all the same.
        assert_eq!(
            fields(
                "<!DOCTYPE r [<!ENTITY co \"Acme\">]><r><a>&co; Inc &amp; sons &#233;</a>\
                 <b k=\"&co; &lt;1&gt;\">x</b><c>AT&amp;T &amp T &#0; &#xZZ; &#1114112;</c></r>"
            ),
            [
                f("/r/a", "a", "&co; Inc & sons é"),
                f("/r/b/@k", "b/@k", "&co; <1>"),
                f("/r/b", "b", "x"),
                f("/r/c", "c", "AT&T &amp T &#0; &#xZZ; &#1114112;"),
            ]
        );
        assert_eq!(unescape(&"&".repeat(5)), "&&&&&");
    }

    #[test]
    fn what_is_not_well_formed_is_not_read() {
        assert!(matches!(
            read("<r><a>1</b></r>"),
            Err(RecordError::Malformed(_))
        ));
        assert!(matches!(
            read("<r><a>1</a>"),
            Err(RecordError::Malformed(_))
        ));
        assert!(matches!(read("<r/><s/>"), Err(RecordError::Malformed(_))));
        // An end tag naming a prefix of the element open, or no name, does
        // not close it.
        for text in ["<r><ab></a></r>", "<r><a></></r>"] {
            assert!(
                matches!(read(text), Err(RecordError::Malformed(_))),
                "{text}"
            );
        }
        assert!(matches!(read("  "), Err(RecordError::NotARecord(_))));
    }

    fn nested(depth: usize) -> String {
        let mut xml = String::new();
        for _ in 0..depth {
            xml.push_str("<a>");
        }
        xml.push('x');
        for _ in 0..depth {
            xml.push_str("</a>");
        }
        xml
    }

    #[test]
    fn a_document_nested_past_the_limit_is_refused_at_once() {
        // 32,000 levels, about 220 KB: quadratic, this took seconds.
        let deep = nested(32_000);
        let started = std::time::Instant::now();
        assert_eq!(read(&deep), Err(RecordError::TooDeep { limit: MAX_DEPTH }));
        // The bound is generous: the refusal is at the 257th tag.
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(
            read(&nested(MAX_DEPTH + 1)),
            Err(RecordError::TooDeep { limit: MAX_DEPTH })
        );
        // An empty element counts as a level too.
        let empty = nested(MAX_DEPTH).replacen('x', "<b/>", 1);
        assert!(matches!(read(&empty), Err(RecordError::TooDeep { .. })));
    }

    #[test]
    fn a_document_nested_to_the_limit_reads() {
        let r = read(&nested(MAX_DEPTH)).unwrap();
        assert_eq!(r.fields.len(), 1);
        let f = &r.fields[0];
        assert_eq!(f.path, "/a".repeat(MAX_DEPTH));
        assert_eq!(f.name, vec!["a"; MAX_DEPTH - 1].join("/"));
        assert_eq!(f.value, "x");
    }

    /// A record whose fields' paths and names are long: `leaves` elements
    /// named `"n" × width` at the bottom of `depth` such elements.
    fn wide_and_deep(depth: usize, width: usize, leaves: usize) -> String {
        let name = "n".repeat(width);
        let mut xml = String::new();
        for _ in 0..depth {
            xml.push_str(&format!("<{name}>"));
        }
        for i in 0..leaves {
            xml.push_str(&format!("<{name}>{i}</{name}>"));
        }
        for _ in 0..depth {
            xml.push_str(&format!("</{name}>"));
        }
        xml
    }

    #[test]
    fn a_record_whose_paths_outweigh_its_text_is_refused_at_its_budget() {
        // 1 KiB names 250 deep: each leaf's path and name are half a
        // megabyte, and 2,000 leaves a gigabyte, from 4.5 MB of markup.
        let xml = wide_and_deep(250, 1024, 2_000);
        let started = std::time::Instant::now();
        assert_eq!(
            crate::tests::limited(256 << 20, || read(&xml)),
            Err(crate::tests::too_large(256 << 20))
        );
        // Refused once it passes the limit, not after making every field:
        // a gigabyte would take seconds.
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        // The same shape, a few leaves: read.
        let few = wide_and_deep(250, 1024, 3);
        let r = read(&few).unwrap();
        assert_eq!(r.fields.len(), 3);
        assert_eq!(r.fields[2].value, "2");
        // The limit is the caller's.
        assert_eq!(
            read_within(&few, &mut Budget::of_bytes(1 << 20)),
            Err(crate::tests::too_large(1 << 20))
        );
    }

    /// What reading `xml` charges.
    fn spent(xml: &str) -> usize {
        let mut budget = Budget::unbounded();
        read_into(xml, &mut budget).unwrap();
        budget.spent()
    }

    const MB: usize = 1 << 20;

    #[test]
    fn what_the_parse_holds_is_charged_not_only_the_fields() {
        // A million empty elements are no field, and take tens of
        // megabytes all the same: each element is charged.
        let empty = format!("<r>{}</r>", "<a/>".repeat(100_000));
        assert!(
            spent(&empty) > 100_000 * size_of::<Node>(),
            "{}",
            spent(&empty)
        );
        assert_eq!(
            read_within(&empty, &mut Budget::of_bytes(4 * MB)),
            Err(crate::tests::too_large(4 * MB))
        );
        assert!(read_within(&empty, &mut Budget::of_bytes(32 * MB)).is_ok());

        // An attribute of a megabyte: held as parsed, and moved into its
        // field.
        let attribute = format!("<r a=\"{}\"/>", "x".repeat(MB));
        assert!(spent(&attribute) > MB, "{}", spent(&attribute));
        assert!(spent(&attribute) < 2 * MB, "{}", spent(&attribute));
        // A text of a megabyte: its run, and its field.
        let text = format!("<r><t>{}</t></r>", "x".repeat(MB));
        assert!(spent(&text) > 2 * MB, "{}", spent(&text));
    }

    #[test]
    fn mixed_content_is_charged_once() {
        // A paragraph of a megabyte with a link in it: its runs and its
        // value, a megabyte each, and the link's few bytes.
        let words = "word ".repeat(MB / 5);
        let xml = format!("<r><p>{words}<a>link</a>{words}</p></r>");
        let spent = spent(&xml);
        assert!((4 * MB..5 * MB).contains(&spent), "{spent}");
    }

    #[test]
    fn paths_number_repeats_at_every_level() {
        assert_eq!(
            fields("<r><s><t>1</t><t>2</t></s><s><t k=\"v\">3</t></s></r>"),
            [
                f("/r/s[1]/t[1]", "s/t", "1"),
                f("/r/s[1]/t[2]", "s/t", "2"),
                f("/r/s[2]/t/@k", "s/t/@k", "v"),
                f("/r/s[2]/t", "s/t", "3"),
            ]
        );
    }

    #[test]
    fn the_root_is_read_without_reading_the_record() {
        assert_eq!(
            root_name("<?xml version='1.0'?><!-- c --><AXFRoot><MAObject>").as_deref(),
            Some("AXFRoot")
        );
        assert_eq!(root_name("no markup"), None);
    }

    // A name is kept once, charged as it is: the table its entry is first
    // put in and its key, its copy in the list of names, and its mark, each
    // list at the four items it first grows to.
    #[test]
    fn a_name_is_charged_what_it_keeps() {
        let mut names = Names::default();
        let mut budget = Budget::unbounded();
        assert_eq!(names.id(b"name", &mut budget), Ok(0));
        assert_eq!(
            budget.spent(),
            crate::record::hash_table::<(String, u32)>(1)
                + 2 * heap(4)
                + heap(4 * size_of::<String>())
                + heap(4 * size_of::<usize>())
        );
        let spent = budget.spent();
        assert_eq!(names.id(b"name", &mut budget), Ok(0));
        assert_eq!(budget.spent(), spent);
    }

    // An attribute named twice is read at its first, as quick-xml's check
    // left it.
    #[test]
    fn an_attribute_named_twice_is_read_at_its_first() {
        assert_eq!(
            fields(r#"<r a="1" b="2" a="3"><c d="4" d="5" a="6"/></r>"#),
            [
                f("/r/@a", "@a", "1"),
                f("/r/@b", "@b", "2"),
                f("/r/c/@d", "c/@d", "4"),
                f("/r/c/@a", "c/@a", "6"),
            ]
        );
    }

    // Attributes are told apart in one step each: an element of 600,000
    // of them (6.6 MB) is read, or refused for its memory, in seconds, and
    // not in the minutes it takes comparing each name with every one
    // before it.
    #[test]
    fn an_element_of_many_attributes_is_read_in_time() {
        let n = 600_000;
        let attributes: Vec<String> = (0..n).map(|i| format!("a{i}=\"1\"")).collect();
        let text = format!("<r {}/>", attributes.join(" "));
        assert!(text.len() > 6_000_000);
        match crate::tests::read_in(text, 30) {
            Ok(r) => assert_eq!(r.fields.len(), n),
            Err(e) => assert!(matches!(e, RecordError::TooLarge(_)), "{e}"),
        }
    }

    /// Every block reading takes, quick-xml's own among them, is charged
    /// before it is made: at whatever limit, refused or not, the blocks
    /// counted never pass it.
    #[test]
    fn the_reader_s_blocks_are_charged_before_they_are_made() {
        let peak = |text: &str, limit: usize| {
            let mut budget = Budget::of_bytes(limit);
            crate::counting::peak_of(|| read_into(text, &mut budget).is_ok())
        };
        let nested: String = (1..30).map(|i| format!("<n{i:0>i$}>")).collect::<String>()
            + "x"
            + &(1..30)
                .rev()
                .map(|i| format!("</n{i:0>i$}>"))
                .collect::<String>();
        // A name quick-xml keeps while its element is open, of 5 kB: the
        // list it keeps names in grows that much before the element is
        // handed over.
        let long = "n".repeat(5_000);
        let shapes = [
            format!("<r>{}</r>", r#"<e a="1" b="2" c="3"/>"#.repeat(5)),
            format!("<r>{}</r>", "<e/>".repeat(100)),
            format!("<r>{}</r>", "<e>x</e>".repeat(10)),
            format!("<r>{nested}{nested}</r>"),
            format!("\u{feff}<{long} a='1'><e>x</e></{long}>"),
            format!("<r><{long}>x</{long}><{long}/></r>"),
            // A mixed value far shorter than the runs it is read from.
            format!("<r>{}{}<b/></r>", "x".repeat(2_000), " \n".repeat(3_000)),
        ];
        for text in &shapes {
            // The least limit it is read within.
            let (mut low, mut least) = (0, 1 << 24);
            while least - low > 8 {
                let mid = low + (least - low) / 2;
                if peak(text, mid).0 {
                    least = mid;
                } else {
                    low = mid;
                }
            }
            for limit in (least / 2..least + 512).step_by(8) {
                let (_, held) = peak(text, limit);
                assert!(
                    held <= limit,
                    "{held} past {limit} for {}",
                    &text[..40.min(text.len())]
                );
            }
        }
    }

    /// A mixed value longer than its text: [`collapse`] writes a break of
    /// two bytes at most where an element breaks the text, and the block it
    /// writes into is charged for them, so that it never grows. A long run
    /// and one break, the run what the record holds most of: had the break
    /// not been charged, the block would grow to twice the run while held
    /// with it, at limits the record is read within.
    #[test]
    fn a_mixed_value_s_breaks_are_charged() {
        let text = format!("<r><p>{}<b/>x</p></r>", "x".repeat(10_000));
        let peak = |limit: usize| {
            let mut budget = Budget::of_bytes(limit);
            crate::counting::peak_of(|| read_into(&text, &mut budget).is_ok())
        };
        let least = (0..1 << 20).step_by(8).find(|&l| peak(l).0).unwrap();
        for limit in (0..least + 512).step_by(8) {
            let (_, held) = peak(limit);
            assert!(held <= limit, "{held} past {limit}");
        }
    }

    // What `Opened::ahead` charges for the next start tag is for the name
    // quick-xml keeps: up to whitespace, past a `>` in quotes, and nothing
    // for an empty-element tag or for anything but a start tag.
    #[test]
    fn the_name_charged_ahead_is_the_name_quick_xml_keeps() {
        for tag in [
            "<a>",
            "<abc\n>",
            "<a/>",
            "<a x='1'>",
            "<a x='1'/>",
            "<a\tx=\"/>\">",
            "<a x='>'/>",
            "<a\"b>c\">",
            "<a\"b c\">",
            "<a'/>'>",
            "</a>",
            "<!-- c -->",
            "<?pi x?>",
            "<a",
            "<a x='>",
            "text<a>",
        ] {
            let kept = match Reader::from_str(tag).read_event() {
                Ok(Event::Start(e)) => Some(e.name().as_ref().len()),
                _ => None,
            };
            assert_eq!(start_name(tag.as_bytes()), kept, "{tag}");
        }
    }
}
