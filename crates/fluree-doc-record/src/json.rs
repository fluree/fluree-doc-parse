//! A JSON record read into fields.
//!
//! An object used as a form: every string, number and boolean in it is a
//! field, addressed by its JSON Pointer and named by the keys that lead to
//! it. `null` is the notation's own way of saying there is no value, so it
//! is no field.

use crate::record::{
    heap, malformed, malformed_most, trim_in_place, Blocks, Budget, Field, Quoted, Record, Syntax,
};
use crate::RecordError;
use fluree_doc_model::budget::TooLarge;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::mem::size_of;

/// A JSON value with its members in the order the source wrote them.
///
/// `serde_json::Value` sorts an object's keys unless the whole build turns
/// a feature on, and a record shown to a person is shown in its own order.
enum Node {
    Null,
    Leaf(String),
    /// A number, as the source writes it: serde_json hands a number over as
    /// an `f64` or an integer, and `1.10`, `1e5`, an identifier past 2^64
    /// or `1e400` (no `f64` at all) would not read as written.
    Number(String),
    Object(Vec<(String, Node)>),
    Array(Vec<Node>),
}

/// What a value is read with: the number literals of the text, handed out
/// in document order, the order serde_json reads the numbers in, and the
/// budget every value read is charged to.
struct Literals<'t, 'b> {
    all: Vec<&'t str>,
    next: Cell<usize>,
    budget: RefCell<&'b mut Budget>,
    /// The budget's refusal of a value, when it refused one: the error
    /// serde_json hands back is then [`RecordError::TooLarge`].
    over: Cell<Option<TooLarge>>,
    /// How many arrays and objects the value being read is inside.
    depth: Cell<usize>,
    /// Whether a value nested past [`MAX_DEPTH`]: the error serde_json
    /// hands back is then [`RecordError::TooDeep`].
    deep: Cell<bool>,
}

/// How deep arrays and objects may nest in a record: [`RecordError::TooDeep`]
/// past it, as XML past [`crate::xml::MAX_DEPTH`].
///
/// serde_json refuses the 128th level on its own, with an error that says
/// so in words only, and only after the 127th has been read. The reader
/// refuses the 127th itself, so that a file too deep is told as such and is
/// never called malformed for it.
pub const MAX_DEPTH: usize = 126;

impl Literals<'_, '_> {
    /// Enter an array or an object, or an error that stops serde_json when
    /// that nests it past [`MAX_DEPTH`].
    fn enter<E: serde::de::Error>(&self) -> Result<(), E> {
        let depth = self.depth.get() + 1;
        if depth > MAX_DEPTH {
            self.deep.set(true);
            return Err(E::custom("nested too deep"));
        }
        self.depth.set(depth);
        Ok(())
    }

    /// Leave the array or object last entered.
    fn leave(&self) {
        self.depth.set(self.depth.get() - 1);
    }

    /// Charge `bytes`, or an error that stops serde_json.
    fn charge<E: serde::de::Error>(&self, bytes: usize) -> Result<(), E> {
        self.budget
            .borrow_mut()
            .charge(bytes)
            .map_err(|e| self.refused(e))
    }

    /// Charge a value's string, at its heap block, before it is made. The
    /// value itself is charged as the list holding it grows ([`Self::push`]).
    fn node<E: serde::de::Error>(&self, string: usize) -> Result<(), E> {
        self.charge(heap(string))
    }

    /// A copy of `s`, charged before it is made.
    fn copy<E: serde::de::Error>(&self, s: &str) -> Result<String, E> {
        self.node(s.len())?;
        Ok(s.to_owned())
    }

    /// Push `item` onto `list`, charging the block it grows into before it
    /// is allocated ([`Budget::push`]).
    fn push<T, E: serde::de::Error>(&self, list: &mut Vec<T>, item: T) -> Result<(), E> {
        self.budget
            .borrow_mut()
            .push(list, item, &[])
            .map_err(|e| self.refused(e))
    }

    /// The error that stops serde_json when the budget refused a value,
    /// the refusal kept for the reader to return.
    fn refused<E: serde::de::Error>(&self, e: RecordError) -> E {
        if let RecordError::TooLarge(e) = e {
            self.over.set(Some(e));
        }
        E::custom("over the memory budget")
    }
}

/// A member's key, read through [`Literals`] so that it is charged before
/// it is copied.
struct Key<'l, 't, 'b>(&'l Literals<'t, 'b>);

impl<'de> DeserializeSeed<'de> for Key<'_, '_, '_> {
    type Value = String;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<String, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for Key<'_, '_, '_> {
    type Value = String;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<String, E> {
        self.0.copy(v)
    }
}

impl<'de> DeserializeSeed<'de> for &Literals<'_, '_> {
    type Value = Node;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Node, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for &Literals<'_, '_> {
    type Value = Node;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Node, E> {
        self.node(0)?;
        Ok(Node::Null)
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Node, E> {
        let v = v.to_string();
        self.node(v.capacity())?;
        Ok(Node::Leaf(v))
    }
    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Node, E> {
        let at = self.next.get();
        self.next.set(at + 1);
        let literal = self
            .all
            .get(at)
            .ok_or_else(|| E::custom("a number the text does not hold"))?;
        Ok(Node::Number(self.copy(literal)?))
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Node, E> {
        self.visit_u64(v.unsigned_abs())
    }
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Node, E> {
        self.visit_u64(0)
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Node, E> {
        Ok(Node::Leaf(self.copy(v)?))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        self.enter()?;
        let mut out = Vec::new();
        // Each item's string is charged by its visit, the list as it grows.
        while let Some(n) = seq.next_element_seed(self)? {
            self.push(&mut out, n)?;
        }
        self.leave();
        Ok(Node::Array(out))
    }
    /// A key written twice holds what it is given last, in the place it
    /// was first written: what most readers do, serde_json's own `Value`
    /// and JavaScript's `JSON.parse` among them. One key, one field.
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        self.enter()?;
        let mut out: Vec<(String, Node)> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        // The key is charged by its read, the value by its visit.
        while let Some(key) = map.next_key_seed(Key(self))? {
            let value = map.next_value_seed(self)?;
            match at.get(&key) {
                Some(&i) => out[i].1 = value,
                None => {
                    // The key's copy in `at`, and the table `at` grows
                    // into when it is full, the one it leaves given back
                    // once the key is in.
                    let left = self
                        .budget
                        .borrow_mut()
                        .insert::<(String, usize)>(at.len(), at.capacity(), &[key.len()])
                        .map_err(|e| self.refused::<A::Error>(e))?;
                    let copy = key.clone();
                    at.insert(copy, out.len());
                    self.budget.borrow_mut().release(left);
                    self.push(&mut out, (key, value))?;
                }
            }
        }
        self.leave();
        Ok(Node::Object(out))
    }
}

/// What the error serde_json stops with takes, in the allocator's blocks,
/// with room to spare: its box, made twice as serde_json tells where it
/// stopped, and its message (128 bytes in all).
const STOP: usize = 256;

/// Read JSON text into a record, within the document's budget
/// ([`Budget::default`]: the limits in effect, `limited_to` and `within`
/// included).
pub fn read(text: &str) -> Result<Record, RecordError> {
    read_within(text, &mut Budget::default())
}

/// Read JSON text into a record, spending `budget` on what it takes besides
/// the text ([`crate::read_within`]).
///
/// One record is one object. A file that is a list of them is a batch, and
/// which of its records a document is about is not something a reader can
/// decide.
///
/// What reading takes is charged as it is read (the text's copy the
/// numbers are set aside from, every value, every field), and a record
/// passing the budget is refused with [`RecordError::TooLarge`]
/// at once: a list of a million numbers, long keys over a long array of
/// short values.
pub fn read_within(text: &str, budget: &mut Budget) -> Result<Record, RecordError> {
    read_into(text, budget)
}

/// Read JSON text into a record, charging what it takes to `budget`.
pub(crate) fn read_into(text: &str, budget: &mut Budget) -> Result<Record, RecordError> {
    let (plain, all) = numbers_aside(text, budget)?;
    // The error serde_json stops with when the budget refuses a value or a
    // value nests too deep, made once the limit is reached: set aside
    // before reading, given back once the value is read.
    budget.charge(STOP)?;
    let literals = Literals {
        all,
        next: Cell::new(0),
        budget: RefCell::new(budget),
        over: Cell::new(None),
        depth: Cell::new(0),
        deep: Cell::new(false),
    };
    let mut de = serde_json::Deserializer::from_str(&plain);
    let node = (&literals)
        .deserialize(&mut de)
        .and_then(|node| de.end().map(|()| node));
    let budget = literals.budget.into_inner();
    let over = literals.over.take();
    let node = match node {
        Ok(node) => {
            budget.release(STOP);
            node
        }
        Err(_) if over.is_some() => return Err(RecordError::TooLarge(over.expect("refused"))),
        Err(_) if literals.deep.get() => return Err(RecordError::TooDeep { limit: MAX_DEPTH }),
        Err(e) => return Err(RecordError::Malformed(e.to_string())),
    };
    let members = match node {
        Node::Object(members) => members,
        Node::Array(_) => {
            return Err(RecordError::NotARecord(
                "the document is a JSON array, and a record is one JSON object",
            ))
        }
        _ => return Err(RecordError::NotARecord("the document is not a JSON object")),
    };
    let mut walk = Walk {
        path: String::new(),
        name: String::new(),
        indices: Vec::new(),
        budget,
        fields: Vec::new(),
    };
    walk.node(Node::Object(members), 0)?;
    Ok(Record {
        syntax: Syntax::Json,
        root: String::new(),
        fields: walk.fields,
        tracks: Vec::new(),
        warnings: Vec::new(),
    })
}

/// The text with every number literal written `0`, padded with spaces to
/// its length, and the literals in the order written; both charged to
/// `budget`, with the buffer serde_json reads escaped strings into.
///
/// serde_json reads a number into an `f64` or an integer and refuses one
/// out of their range: `1e400` is valid JSON all the same, and a record's
/// number is read as written. Every place stays where it was, so an error
/// serde_json reports points where it is in the text. Outside its strings,
/// a number is the only token of JSON opening with `-` or a digit, and it
/// runs to the next delimiter; one that is not a JSON number (`01`, `1.`)
/// is malformed, and said where, as serde_json says it.
///
/// serde_json's `arbitrary_precision` feature, which a build may turn on
/// for every crate, hands a number past `u64` and `i64` to the visitor as
/// a map holding its text. Every number serde_json sees here is `0`, which
/// it hands over as an integer either way: the reading is the same with
/// the feature on or off (`numbers_reach_the_visitor_as_numbers`, run with
/// `--features serde_json/arbitrary_precision`).
fn numbers_aside<'t>(
    text: &'t str,
    budget: &mut Budget,
) -> Result<(String, Vec<&'t str>), RecordError> {
    // The message of a refusal for a token that is no number, made while
    // the copy is held: set aside until every token is told.
    budget.charge(heap(text.len()) + malformed_most())?;
    let b = text.as_bytes();
    let mut plain = String::with_capacity(text.len());
    let mut literals = Vec::new();
    // The longest string holding an escape, as written.
    let mut longest_escaped = 0;
    let mut copied = 0;
    let mut at = 0;
    while at < b.len() {
        match b[at] {
            b'"' => {
                at += 1;
                let start = at;
                let mut escaped = false;
                while at < b.len() && b[at] != b'"' {
                    // An escape is two bytes, the second maybe a quote.
                    escaped |= b[at] == b'\\';
                    at += if b[at] == b'\\' { 2 } else { 1 };
                }
                if escaped {
                    longest_escaped = longest_escaped.max(at.min(b.len()) - start);
                }
                at += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = at;
                while at < b.len()
                    && matches!(b[at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    at += 1;
                }
                let literal = &text[start..at];
                if !is_number(literal) {
                    let (line, column) = line_and_column(text, start);
                    return Err(malformed(format_args!(
                        "`{}` is not a JSON number at line {line} column {column}",
                        Quoted(literal)
                    )));
                }
                plain.push_str(&text[copied..start]);
                plain.push('0');
                plain.extend(std::iter::repeat_n(' ', literal.len() - 1));
                copied = at;
                budget.push(&mut literals, literal, &[])?;
            }
            _ => at += 1,
        }
    }
    plain.push_str(&text[copied.min(text.len())..]);
    budget.release(malformed_most());
    // serde_json reads a string with an escape in it into a buffer of its
    // own, which it keeps for the next one and grows as a list grows: to
    // twice the longest such string at most, the block it leaves held
    // while the bytes move. A string is never longer unescaped.
    budget.charge(heap(2 * longest_escaped) + heap(longest_escaped))?;
    Ok((plain, literals))
}

/// The line and the column of the byte at `at`, from 1, as serde_json
/// counts them: lines by `\n`, columns by bytes.
fn line_and_column(text: &str, at: usize) -> (usize, usize) {
    let before = &text.as_bytes()[..at];
    let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
    let column = at
        - before
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |n| n + 1)
        + 1;
    (line, column)
}

/// Whether `s` is a number as JSON writes one (RFC 8259):
/// `-?(0|[1-9][0-9]*)(.[0-9]+)?([eE][+-]?[0-9]+)?`.
fn is_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut at = usize::from(b.first() == Some(&b'-'));
    let digits = |at: &mut usize| {
        let start = *at;
        while *at < b.len() && b[*at].is_ascii_digit() {
            *at += 1;
        }
        *at - start
    };
    let start = at;
    match digits(&mut at) {
        0 => return false,
        n if n > 1 && b[start] == b'0' => return false,
        _ => {}
    }
    if b.get(at) == Some(&b'.') {
        at += 1;
        if digits(&mut at) == 0 {
            return false;
        }
    }
    if matches!(b.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(b.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        if digits(&mut at) == 0 {
            return false;
        }
    }
    at == b.len()
}

/// A walk through a record's value to its fields: the path and the name
/// of where it is, one string each, cut back as it leaves a step, so the
/// memory is that of the fields and not of every step's copy of the path.
struct Walk<'b> {
    path: String,
    name: String,
    /// Which steps of `path` are array indices.
    indices: Vec<u16>,
    budget: &'b mut Budget,
    fields: Vec<Field>,
}

impl Walk<'_> {
    /// The fields of `node`, `steps` steps down. Its values are moved into
    /// the fields: each was charged when it was read.
    fn node(&mut self, node: Node, steps: u16) -> Result<(), RecordError> {
        match node {
            Node::Null => {}
            Node::Leaf(mut value) | Node::Number(mut value) => {
                trim_in_place(&mut value);
                if !value.is_empty() {
                    let path = self.budget.copy(&self.path)?;
                    let name = self.budget.copy(&self.name)?;
                    self.budget
                        .charge(heap(self.indices.len() * size_of::<u16>()))?;
                    let mut field = Field::new(path, name, value);
                    field.indices = self.indices.clone();
                    self.budget.push(&mut self.fields, field, &[])?;
                }
            }
            Node::Object(members) => {
                for (key, value) in members {
                    let (path, name) = (self.path.len(), self.name.len());
                    self.step(&key, steps > 0)?;
                    self.node(value, steps + 1)?;
                    self.path.truncate(path);
                    self.name.truncate(name);
                }
            }
            // An index is a position, not a name: every item of `tags` is a
            // value of the field `tags`.
            Node::Array(items) => {
                self.budget.push(&mut self.indices, steps, &[])?;
                for (i, value) in items.into_iter().enumerate() {
                    let path = self.path.len();
                    // `/`, the digits of a `usize` at most.
                    self.budget.reserve(&mut self.path, 21)?;
                    let _ = write!(self.path, "/{i}");
                    self.node(value, steps + 1)?;
                    self.path.truncate(path);
                }
                self.indices.pop();
            }
        }
        Ok(())
    }

    /// One step down, to the member `key`: the key written as a JSON
    /// Pointer writes it ([`escape`]) at the end of the path and of the
    /// name, after a `/` (the name's first step has none).
    fn step(&mut self, key: &str, under: bool) -> Result<(), RecordError> {
        let escaped = escape(key);
        let len = escaped.clone().map(str::len).sum::<usize>();
        self.budget.reserve(&mut self.path, 1 + len)?;
        self.path.push('/');
        self.path.extend(escaped.clone());
        self.budget
            .reserve(&mut self.name, usize::from(under) + len)?;
        if under {
            self.name.push('/');
        }
        self.name.extend(escaped);
        Ok(())
    }
}

/// A key as a JSON Pointer reference token (RFC 6901): `~` written `~0`
/// and `/` written `~1`, a piece at a time, nothing copied.
///
/// A field's name is made of these too, so a `/` in a name always separates
/// two keys: `{"a/b": 1}` is the field `a~1b`, and `a/b` is only ever the
/// key `b` inside the key `a`. Unescaped, a plan naming `a` would read
/// `a/b` as a field inside `a`.
fn escape(key: &str) -> impl Iterator<Item = &str> + Clone + '_ {
    key.split_inclusive(['~', '/']).flat_map(|piece| {
        let (plain, mark) = match piece.strip_suffix('~') {
            Some(plain) => (plain, "~0"),
            None => match piece.strip_suffix('/') {
                Some(plain) => (plain, "~1"),
                None => (piece, ""),
            },
        };
        [plain, mark]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    fn fields(json: &str) -> Vec<(String, String, String)> {
        read(json)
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
    fn a_record_is_its_fields_in_the_order_written() {
        let json = r#"{"title": "Résumé approved", "id": 50417, "live": false,
                       "summary": null, "blank": " ", "score": 0.5}"#;
        let r = read(json).unwrap();
        assert_eq!((r.syntax, r.root.as_str()), (Syntax::Json, ""));
        assert_eq!(
            fields(json),
            [
                f("/title", "title", "Résumé approved"),
                f("/id", "id", "50417"),
                f("/live", "live", "false"),
                f("/score", "score", "0.5"),
            ]
        );
    }

    #[test]
    fn nested_and_listed_values_keep_one_name_and_their_own_paths() {
        assert_eq!(
            fields(
                r#"{"meta": {"author": "Ada"}, "tags": ["a", "b"],
                    "parts": [{"text": "un"}, {"text": "deux"}], "a/b": {"c~d": "x"}}"#
            ),
            [
                f("/meta/author", "meta/author", "Ada"),
                f("/tags/0", "tags", "a"),
                f("/tags/1", "tags", "b"),
                f("/parts/0/text", "parts/text", "un"),
                f("/parts/1/text", "parts/text", "deux"),
                f("/a~1b/c~0d", "a~1b/c~0d", "x"),
            ]
        );
    }

    #[test]
    fn a_value_reads_as_written_not_as_escaped() {
        assert_eq!(
            fields(r#"{"a": "Q&A \"live\" café\nline"}"#),
            [f("/a", "a", "Q&A \"live\" café\nline")]
        );
    }

    #[test]
    fn a_number_reads_as_written() {
        assert_eq!(
            fields(
                r#"{"id": 9007199254740993, "big": 123456789012345678901234567890,
                    "price": 1.10, "e": 1e5, "neg": -0.0, "s": "-1 and \"2\"",
                    "list": [1.50, {"n": -7E-2}], "k\"3": 4}"#
            ),
            [
                f("/id", "id", "9007199254740993"),
                f("/big", "big", "123456789012345678901234567890"),
                f("/price", "price", "1.10"),
                f("/e", "e", "1e5"),
                f("/neg", "neg", "-0.0"),
                f("/s", "s", "-1 and \"2\""),
                f("/list/0", "list", "1.50"),
                f("/list/1/n", "list/n", "-7E-2"),
                f("/k\"3", "k\"3", "4"),
            ]
        );
    }

    #[test]
    fn a_number_past_any_float_reads_as_written() {
        assert_eq!(
            fields(r#"{"big": 1e400, "small": -1E-400, "after": [2.50]}"#),
            [
                f("/big", "big", "1e400"),
                f("/small", "small", "-1E-400"),
                f("/after/0", "after", "2.50"),
            ]
        );
        // What is not a JSON number is malformed, as serde_json says.
        for not in [
            r#"{"a": 01}"#,
            r#"{"a": 1.}"#,
            r#"{"a": -}"#,
            r#"{"a": 1e}"#,
            r#"{"a": 1-2}"#,
            r#"{"a": +1}"#,
        ] {
            assert!(matches!(read(not), Err(RecordError::Malformed(_))), "{not}");
        }
        // An error points where it is in the text, a number's as
        // serde_json's.
        let err = read("{\"a\": 1e400,\n \"b\" 2}").unwrap_err();
        assert!(err.to_string().contains("line 2 column 6"), "{err}");
        let err = read("{\"a\": 1,\n \"b\": 01}").unwrap_err();
        assert!(err.to_string().contains("line 2 column 7"), "{err}");
    }

    /// With serde_json's `arbitrary_precision` on, a number past `u64`
    /// would reach the visitor as a map: the literals are set aside first,
    /// so none does. Passes with `--features serde_json/arbitrary_precision`
    /// too; a change to the setting aside that lets a literal through to
    /// serde_json fails here in such a build, not in a record.
    #[test]
    fn numbers_reach_the_visitor_as_numbers() {
        assert_eq!(
            fields(r#"{"a": 1, "b": [2.5, 1e400, -0.0, 18446744073709551616]}"#),
            [
                f("/a", "a", "1"),
                f("/b/0", "b", "2.5"),
                f("/b/1", "b", "1e400"),
                f("/b/2", "b", "-0.0"),
                f("/b/3", "b", "18446744073709551616"),
            ]
        );
    }

    #[test]
    fn a_key_written_twice_holds_its_last_value_in_its_first_place() {
        assert_eq!(
            fields(r#"{"a": "one", "b": 1, "a": {"x": 2, "x": 3}, "a": "two", "c": 4}"#),
            [f("/a", "a", "two"), f("/b", "b", "1"), f("/c", "c", "4")]
        );
        // The numbers of a value written over are not read into another.
        assert_eq!(
            fields(r#"{"n": 1, "m": 2, "n": [3, 4]}"#),
            [f("/n/0", "n", "3"), f("/n/1", "n", "4"), f("/m", "m", "2")]
        );
    }

    #[test]
    fn a_record_whose_paths_outweigh_its_text_is_refused_at_its_budget() {
        // A 4 KiB key over 120 levels: every value's path and name are a
        // megabyte, and 100,000 values a hundred gigabytes.
        let key = "k".repeat(4096);
        let mut json = String::new();
        for _ in 0..120 {
            json.push_str(&format!("{{\"{key}\": "));
        }
        json.push('[');
        json.push_str(&vec!["1"; 100_000].join(","));
        json.push(']');
        json.push_str(&"}".repeat(120));
        let started = std::time::Instant::now();
        assert_eq!(
            crate::tests::limited(256 << 20, || read(&json)),
            Err(crate::tests::too_large(256 << 20))
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// What reading `json` charges.
    fn spent(json: &str) -> usize {
        let mut budget = Budget::unbounded();
        read_into(json, &mut budget).unwrap();
        budget.spent()
    }

    const MB: usize = 1 << 20;

    #[test]
    fn every_value_parsed_is_charged_not_only_the_fields() {
        // A list of nulls is no field, and a list of a million of them
        // tens of megabytes: each value is charged as it is parsed.
        let nulls = format!("{{\"a\": [{}null]}}", "null,".repeat(100_000));
        assert!(
            spent(&nulls) > 100_000 * size_of::<Node>(),
            "{}",
            spent(&nulls)
        );
        assert_eq!(
            read_within(&nulls, &mut Budget::of_bytes(MB)),
            Err(crate::tests::too_large(MB))
        );
        // A number of a megabyte: the text with it set aside and the
        // literal read, which the field holds, moved.
        let number = format!("{{\"n\": {}}}", "1".repeat(MB));
        assert!(spent(&number) > 2 * MB, "{}", spent(&number));
        // A string of a megabyte: the text and the value parsed, which the
        // field holds, moved. An escape in it adds serde_json's buffer.
        let string = format!("{{\"s\": \"{}\"}}", "x".repeat(MB));
        assert!(spent(&string) > 2 * MB, "{}", spent(&string));
        assert!(spent(&string) < 3 * MB, "{}", spent(&string));
        let escaped = format!("{{\"s\": \"\\n{}\"}}", "x".repeat(MB));
        assert!(spent(&escaped) > 5 * MB, "{}", spent(&escaped));
        // A key of a megabyte: the member's and its copy, the field's name
        // and path.
        let key = format!("{{\"{}\": 1}}", "k".repeat(MB));
        assert!(spent(&key) > 5 * MB, "{}", spent(&key));
        assert!(read_within(&key, &mut Budget::of_bytes(16 * MB)).is_ok());
    }

    #[test]
    fn what_is_not_one_object_is_not_a_record() {
        assert!(matches!(
            read("[{\"a\": 1}]"),
            Err(RecordError::NotARecord(_))
        ));
        assert!(matches!(read("\"text\""), Err(RecordError::NotARecord(_))));
        assert!(matches!(read("{\"a\": "), Err(RecordError::Malformed(_))));
    }

    // A file nested too deep is told as such, as XML is, at the limit and
    // not before; serde_json's own limit is never what refuses it.
    #[test]
    fn a_record_nested_too_deep_is_too_deep_and_not_malformed() {
        let nested = |depth: usize| {
            format!(
                "{{\"a\": {}1{}}}",
                "[".repeat(depth - 1),
                "]".repeat(depth - 1)
            )
        };
        let r = read(&nested(MAX_DEPTH)).unwrap();
        assert_eq!(r.fields.len(), 1);
        assert_eq!(
            read(&nested(MAX_DEPTH + 1)),
            Err(RecordError::TooDeep { limit: MAX_DEPTH })
        );
        let objects = format!("{}{}", "{\"a\": ".repeat(200), "}".repeat(200));
        assert_eq!(
            read(&objects),
            Err(RecordError::TooDeep { limit: MAX_DEPTH })
        );
    }

    /// Every block reading takes is charged before it is made, the tables
    /// of keys among them and the error serde_json stops with when it is
    /// refused: at whatever limit, refused or not, the blocks counted never
    /// pass it.
    #[test]
    fn the_reader_s_blocks_are_charged_before_they_are_made() {
        let peak = |text: &str, limit: usize| {
            let mut budget = Budget::of_bytes(limit);
            crate::counting::peak_of(|| read_into(text, &mut budget).is_ok())
        };
        let keys = |n: usize| {
            let keys: Vec<String> = (0..n).map(|i| format!("\"k{i}\":\"v\"")).collect();
            format!("{{{}}}", keys.join(","))
        };
        let objects: Vec<String> = (0..20)
            .map(|i| format!("{{\"a{i}\":[1,2,{{\"b\":\"x\"}}]}}"))
            .collect();
        let shapes = [
            keys(5),
            keys(500),
            format!("{{\"l\":[{}]}}", objects.join(",")),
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
            for limit in (least / 4..least + 512).step_by((least / 1024).max(8)) {
                let (_, held) = peak(text, limit);
                assert!(held <= limit, "{held} past {limit} for {}", &text[..20]);
            }
        }
        // Refused for its depth at every limit, the error made then too.
        let deep = format!("{{\"a\": {}1{}}}", "[".repeat(200), "]".repeat(200));
        for limit in (0..8_192).step_by(8) {
            let (read, held) = peak(&deep, limit);
            assert!(!read && held <= limit, "{held} past {limit}");
        }
    }
}
