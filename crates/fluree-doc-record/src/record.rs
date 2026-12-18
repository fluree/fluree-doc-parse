//! A record as its source holds it: named fields, and tracks of timed ones.

use encoding_rs::{Encoding, REPLACEMENT, UTF_16BE, UTF_16LE, UTF_8, X_USER_DEFINED};

/// The notation a record is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Syntax {
    Xml,
    Json,
    /// Avid's Asset eXchange Format: XML by notation, read by its own reader
    /// because what it holds is an asset and its tracks, not a tree.
    Axf,
}

impl Syntax {
    /// The `provenance` every element read from this notation carries.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Xml => "xml",
            Self::Json => "json",
            Self::Axf => "axf",
        }
    }
}

/// One value of the record and where the record keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// The value's address in the source: `/record/tags/tag[2]` in XML, the
    /// JSON Pointer `/tags/1` in JSON. One value, one path.
    pub path: String,
    /// What the source calls the field, the same for every value of it:
    /// `tags/tag`, `tags`, `AUTHORS/NAME`. This is the name a reading
    /// plan and a table column use.
    pub name: String,
    /// The value as a person reads it: character references decoded, the
    /// notation's escapes undone.
    pub value: String,
    /// Which steps of `path` are JSON array indices, by their place among
    /// the path's steps (0 for the step after the leading `/`). A JSON
    /// Pointer writes an index and a key that is a number alike (`/a/0`),
    /// and only the reader knows which it read. Empty for XML and AXF,
    /// whose paths write an index in brackets.
    pub(crate) indices: Vec<u16>,
}

impl Field {
    /// A field at `path`, called `name`, holding `value`.
    pub fn new(path: impl Into<String>, name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            name: name.into(),
            value: value.into(),
            indices: Vec::new(),
        }
    }

    /// The capacities of the heap blocks the field owns: its strings and
    /// its indices, in bytes.
    pub(crate) fn owned(&self) -> [usize; 4] {
        [
            self.path.capacity(),
            self.name.capacity(),
            self.value.capacity(),
            self.indices.capacity() * std::mem::size_of::<u16>(),
        ]
    }
}

/// A stretch of a recording and what the source says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Milliseconds from the start of the recording.
    pub start_ms: u64,
    pub end_ms: u64,
    pub fields: Vec<Field>,
}

/// One timeline of the recording: its captions, its stories, its shots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub name: String,
    /// The track's address in the source, the form [`Field::path`] takes.
    pub path: String,
    pub segments: Vec<Segment>,
}

/// A record read out of its notation and nothing more: no field has been
/// given a meaning. What a field is (text to read, a fact, nothing) is the
/// consumer's to say; a [`ReadingPlan`](crate::ReadingPlan) says which are
/// text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub syntax: Syntax,
    /// What the record says it is: the root element of an XML record, the
    /// class of an asset (`mdclass`). Empty for JSON, which names no root.
    pub root: String,
    /// Every field holding a value, in the source's order.
    pub fields: Vec<Field>,
    pub tracks: Vec<Track>,
    /// What the reader left out or read otherwise than the file says, and
    /// why: a segment whose time is not a number of milliseconds, a file
    /// declaring `windows-1252` that is UTF-8, two values of an attribute
    /// the file numbers alike. The record is read all the same;
    /// [`read_document`](crate::read_document) passes these on.
    pub warnings: Vec<String>,
}

impl Record {
    /// Whether the record holds a field called `name`.
    pub fn has(&self, name: &str) -> bool {
        self.fields.iter().any(|f| f.name == name)
    }

    /// The first value of the field called `name`.
    pub fn first(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.value.as_str())
    }
}

/// What `record` holds in memory, at the estimate a record's reader spends
/// for it ([`fluree_doc_model::budget::block_footprint`]): its lists at the
/// blocks their capacities take, its strings at theirs (`Record` itself,
/// the caller's, aside).
///
/// What a record read with a budget leaves spent in it, and what a caller
/// spends for a record it holds when a step is to be counted with it but
/// the record was read with another budget (a record kept from an earlier
/// read, the other records of a kind): `budget.spend_blocks(record_footprint(&record))`.
/// What a caller frees, it gives back the same way
/// ([`Budget::free_blocks`]).
pub fn record_footprint(record: &Record) -> usize {
    let mut budget = Budget::unbounded();
    budget
        .record(record)
        .expect("no budget is spent past usize::MAX");
    budget.spent()
}

pub(crate) use fluree_doc_model::budget::Budget;

/// What a record's reader and the steps after it spend from the document's
/// [`Budget`], block by block: each structure it keeps (an element, a run
/// of text, a JSON value, a field) at its size, each string and list at
/// its heap block ([`heap`]), each hash table at the block its buckets
/// take ([`hash_table`]), each before it is allocated
/// ([`Budget::spend_blocks`]). A refusal is [`RecordError::TooLarge`]
/// carrying the budget's [`TooLarge`](fluree_doc_model::budget::TooLarge).
/// What is kept is mostly not given back, so the estimate errs high; the
/// blocks freed while the work goes on are given back
/// ([`Blocks::release`]) as they are freed: the block a list or a table
/// leaves when it grows, the lookups an AXF asset is chosen and numbered
/// by, those grouping captions into turns frees, and those telling a
/// field's steps for its groups and tables.
///
/// [`RecordError::TooLarge`]: crate::RecordError::TooLarge
pub(crate) trait Blocks {
    /// A budget of `limit` bytes of memory: a test's, or `usize::MAX` for
    /// a step that bounds nothing ([`Blocks::unbounded`]).
    fn of_bytes(limit: usize) -> Self;

    /// A budget that refuses nothing: for the steps whose caller set no
    /// bound ([`crate::tables`](fn@crate::tables), [`crate::read_document`]).
    fn unbounded() -> Self
    where
        Self: Sized,
    {
        Self::of_bytes(usize::MAX)
    }

    /// Spend `bytes` of blocks, or refuse the record when that is more than
    /// is left.
    fn charge(&mut self, bytes: usize) -> Result<(), crate::RecordError>;

    /// Give back `bytes` charged for a block that has since been freed: a
    /// block grouping captions into turns frees while it works, a field's
    /// steps once it is placed.
    fn release(&mut self, bytes: usize);

    /// What has been spent, less what was given back.
    fn spent(&self) -> usize;

    /// Push `item` onto `list`, spending the heap blocks of the strings it
    /// owns (`strings`, their capacities) and, when the list must grow, the
    /// block it grows into, before it is allocated. A list grows to twice
    /// its capacity, four items at least; the block it leaves is given back
    /// once the items are across, the allocator holding both until then.
    /// For a list whose length is not known before it is filled: one that
    /// is, is allocated at that length and charged an item at a time.
    fn push<T>(
        &mut self,
        list: &mut Vec<T>,
        item: T,
        strings: &[usize],
    ) -> Result<(), crate::RecordError> {
        let owned: usize = strings.iter().map(|&c| heap(c)).sum();
        if list.len() < list.capacity() {
            self.charge(owned)?;
        } else {
            let left = heap(list.capacity() * std::mem::size_of::<T>());
            let grown = (2 * list.capacity()).max(4);
            self.charge(
                owned.saturating_add(heap(grown.saturating_mul(std::mem::size_of::<T>()))),
            )?;
            list.reserve_exact(grown - list.len());
            self.release(left);
        }
        list.push(item);
        Ok(())
    }

    /// Spend an entry about to be inserted in a hash table of entries `T`
    /// that holds `len` of them and has room for `capacity`
    /// (`HashMap::capacity`), and the heap blocks of the strings it owns
    /// (`strings`, their capacities): when the table is full, the block it
    /// grows into ([`hash_table`]), before it is allocated. Both are held
    /// while the entries move across: what is returned is the block the
    /// table leaves, for the caller to give back ([`Blocks::release`]) once
    /// the entry is in.
    fn insert<T>(
        &mut self,
        len: usize,
        capacity: usize,
        strings: &[usize],
    ) -> Result<usize, crate::RecordError> {
        let owned: usize = strings.iter().map(|&c| heap(c)).sum();
        if len < capacity {
            self.charge(owned)?;
            return Ok(0);
        }
        self.charge(owned.saturating_add(hash_table::<T>(len + 1)))?;
        Ok(hash_table::<T>(capacity))
    }

    /// A string of `parts` one after the other, its block charged before it
    /// is allocated, at its length.
    fn concat(&mut self, parts: &[&str]) -> Result<String, crate::RecordError> {
        let len = parts.iter().map(|p| p.len()).fold(0, usize::saturating_add);
        self.charge(heap(len))?;
        let mut out = String::with_capacity(len);
        for p in parts {
            out.push_str(p);
        }
        Ok(out)
    }

    /// A copy of `s`, its block charged before it is allocated.
    fn copy(&mut self, s: &str) -> Result<String, crate::RecordError> {
        self.concat(&[s])
    }

    /// Make room in `s` for `additional` bytes more, charging the block it
    /// grows into, when it must, before it is allocated: to twice its
    /// capacity, or to what it must hold when that is more. The block it
    /// leaves stays charged, as [`Blocks::push`]'s does.
    fn reserve(&mut self, s: &mut String, additional: usize) -> Result<(), crate::RecordError> {
        let needed = s.len().saturating_add(additional);
        if needed > s.capacity() {
            let grown = needed.max(2 * s.capacity());
            self.charge(heap(grown))?;
            s.reserve_exact(grown - s.len());
        }
        Ok(())
    }

    /// Append `add` to `s`, charging the block it grows into first
    /// ([`Blocks::reserve`]).
    fn append(&mut self, s: &mut String, add: &str) -> Result<(), crate::RecordError> {
        self.reserve(s, add.len())?;
        s.push_str(add);
        Ok(())
    }

    /// Append `parts`, written one after the other, to `s`, charging the
    /// block it grows into first ([`Blocks::reserve`]): what a message
    /// that quotes the text writes, its quotes as [`Quoted`] writes them.
    /// The parts are written twice, once to count the bytes, once into
    /// the block: a quote is short, and nothing is allocated to count it.
    fn append_written(
        &mut self,
        s: &mut String,
        parts: &[&dyn std::fmt::Display],
    ) -> Result<(), crate::RecordError> {
        /// Counts the bytes written to it, keeping none.
        struct Count(usize);
        impl std::fmt::Write for Count {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                self.0 = self.0.saturating_add(s.len());
                Ok(())
            }
        }
        let mut count = Count(0);
        for part in parts {
            let _ = std::fmt::Write::write_fmt(&mut count, format_args!("{part}"));
        }
        self.reserve(s, count.0)?;
        for part in parts {
            let _ = std::fmt::Write::write_fmt(s, format_args!("{part}"));
        }
        Ok(())
    }

    /// A string of `parts` written one after the other
    /// ([`Blocks::append_written`]), its block charged before it is
    /// allocated, at its length.
    fn written(&mut self, parts: &[&dyn std::fmt::Display]) -> Result<String, crate::RecordError> {
        let mut out = String::new();
        self.append_written(&mut out, parts)?;
        Ok(out)
    }

    /// Spend what `record` holds, as [`crate::read_within`] leaves it: its
    /// fields, its tracks with their segments and fields, its warnings,
    /// each list at the block its capacity takes, free slots included.
    fn record(&mut self, record: &Record) -> Result<(), crate::RecordError> {
        self.charge(heap(record.root.capacity()))?;
        self.fields(&record.fields)?;
        self.list(&record.tracks)?;
        for track in &record.tracks {
            self.charge(heap(track.name.capacity()) + heap(track.path.capacity()))?;
            self.list(&track.segments)?;
            for segment in &track.segments {
                self.fields(&segment.fields)?;
            }
        }
        self.list(&record.warnings)?;
        for warning in &record.warnings {
            self.charge(heap(warning.capacity()))?;
        }
        Ok(())
    }

    /// Spend the block `list` holds at its capacity, not its items' own.
    fn list<T>(&mut self, list: &Vec<T>) -> Result<(), crate::RecordError> {
        self.charge(heap(
            list.capacity().saturating_mul(std::mem::size_of::<T>()),
        ))
    }

    /// Spend a list of fields at its capacity, and what each field owns.
    fn fields(&mut self, fields: &Vec<Field>) -> Result<(), crate::RecordError> {
        self.list(fields)?;
        for field in fields {
            let owned: usize = field.owned().iter().map(|&c| heap(c)).sum();
            self.charge(owned)?;
        }
        Ok(())
    }
}

impl Blocks for Budget {
    fn of_bytes(limit: usize) -> Self {
        Budget::new(
            u64::try_from(limit).unwrap_or(u64::MAX),
            fluree_doc_model::budget::MAX_WORK,
        )
    }

    fn charge(&mut self, bytes: usize) -> Result<(), crate::RecordError> {
        Ok(self.spend_blocks(bytes)?)
    }

    fn release(&mut self, bytes: usize) {
        self.free_blocks(bytes);
    }

    fn spent(&self) -> usize {
        usize::try_from(self.memory_spent()).unwrap_or(usize::MAX)
    }
}

/// Run `step` against `budget`, which is left with what `step` leaves; or,
/// where it fails, with the memory it had before: what a refused or failed
/// step made is dropped, and a caller that goes on (the next record of a
/// kind) spends from what it had. What
/// [`Budget::attempt`](fluree_doc_model::budget::Budget::attempt) does for
/// a reader refused with [`TooLarge`](fluree_doc_model::budget::TooLarge),
/// for a step that may fail with any [`RecordError`](crate::RecordError).
pub(crate) fn attempt<T>(
    budget: &mut Budget,
    step: impl FnOnce(&mut Budget) -> Result<T, crate::RecordError>,
) -> Result<T, crate::RecordError> {
    let before = budget.spent();
    let r = step(budget);
    if r.is_err() {
        budget.release(budget.spent().saturating_sub(before));
    }
    r
}

/// [`attempt`] for a step whose result is held at a known footprint
/// (`kept`): done, the budget is left spent at what it had before and that
/// footprint, what the step held and freed on the way given back. The
/// step spent every block of the result before making it, so the
/// footprint is within what it spent, and settling it refuses nothing a
/// step did not.
pub(crate) fn attempt_kept<T>(
    budget: &mut Budget,
    step: impl FnOnce(&mut Budget) -> Result<T, crate::RecordError>,
    kept: impl FnOnce(&T) -> usize,
) -> Result<T, crate::RecordError> {
    let before = budget.spent();
    attempt(budget, |budget| {
        let out = step(budget)?;
        budget.release(budget.spent().saturating_sub(before));
        budget.charge(kept(&out))?;
        Ok(out)
    })
}

/// Grouping captions into turns ([`fluree_doc_transcript::caption_turn_spans_within`])
/// with the budget as its meter: each block it allocates spent at what the
/// allocator takes for it, each it frees given back, so what it holds
/// while it works is counted with the rest, and what stays spent is what
/// it returns. The meter keeps the budget's refusal, for the error it
/// becomes.
pub(crate) struct Metered<'b> {
    pub(crate) budget: &'b mut Budget,
    pub(crate) refused: Option<fluree_doc_model::budget::TooLarge>,
}

impl fluree_doc_transcript::Meter for Metered<'_> {
    fn allocate(&mut self, bytes: usize) -> Result<(), fluree_doc_transcript::Refused> {
        self.budget.spend_block(bytes).map_err(|e| {
            self.refused = Some(e);
            fluree_doc_transcript::Refused
        })
    }

    fn free(&mut self, bytes: usize) {
        self.budget.free_block(bytes);
    }
}

/// `s` with its ends trimmed where it is: nothing is allocated.
pub(crate) fn trim_in_place(s: &mut String) {
    s.truncate(s.trim_end().len());
    s.drain(..s.len() - s.trim_start().len());
}

/// The most characters of a value or a name a warning or an error quotes.
pub(crate) const QUOTED: usize = 80;

/// The first `chars` characters of `value`, and whether that leaves any out.
pub(crate) fn prefix(value: &str, chars: usize) -> (&str, bool) {
    match value.char_indices().nth(chars) {
        Some((at, _)) => (&value[..at], true),
        None => (value, false),
    }
}

/// A name or a value of the text as an error quotes it: its first
/// [`QUOTED`] characters, and `…` when that leaves any out. Written, not
/// copied: a name of megabytes costs the error what its first characters
/// do.
///
/// A character that would change how the message reads rather than be
/// read in it is escaped as [`char::escape_debug`] writes it: the controls
/// (NUL, ESC, a newline, a tab, …) and the bidirectional controls (U+061C,
/// U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069), which would
/// otherwise reorder the text after them, the rest of the message
/// included. An escaped character counts as one of the [`QUOTED`], and
/// no bidirectional control is written as itself, so a cut never leaves
/// one open.
pub(crate) struct Quoted<'a>(pub(crate) &'a str);

impl Quoted<'_> {
    /// `bytes` of the text quoted, up to the first that is not UTF-8 (the
    /// text is, and a name or a token is cut where a character starts, so
    /// none is).
    pub(crate) fn bytes(bytes: &[u8]) -> Quoted<'_> {
        Quoted(match std::str::from_utf8(bytes) {
            Ok(s) => s,
            Err(e) => std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or_default(),
        })
    }
}

/// Whether a quoted character is written escaped: a control, or a
/// bidirectional control.
fn escaped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

impl std::fmt::Display for Quoted<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (quoted, cut) = prefix(self.0, QUOTED);
        let mut plain = 0;
        for (at, c) in quoted.char_indices() {
            if escaped(c) {
                f.write_str(&quoted[plain..at])?;
                write!(f, "{}", c.escape_debug())?;
                plain = at + c.len_utf8();
            }
        }
        f.write_str(&quoted[plain..])?;
        if cut {
            f.write_str("…")?;
        }
        Ok(())
    }
}

/// The most bytes the message of a [`RecordError::Malformed`] a reader
/// makes holds: what it quotes of the text is [`Quoted`], so a message is
/// a few hundred bytes, and [`malformed`] cuts one longer at this.
///
/// [`RecordError::Malformed`]: crate::RecordError::Malformed
pub(crate) const MALFORMED: usize = 1024;

/// The error a reader refuses malformed text with, its message written
/// into one block of [`MALFORMED`] bytes and cut there: it never grows
/// with the text. The block is set aside in the budget while the text is
/// read ([`malformed_most`]), so a refusal holds no more than the limit
/// either.
pub(crate) fn malformed(message: std::fmt::Arguments<'_>) -> crate::RecordError {
    /// Writes into the block as much as it holds, up to a character's
    /// start, and stops there.
    struct Bounded<'s>(&'s mut String);
    impl std::fmt::Write for Bounded<'_> {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            let room = MALFORMED - self.0.len();
            if s.len() <= room {
                self.0.push_str(s);
                return Ok(());
            }
            let mut end = room;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            self.0.push_str(&s[..end]);
            Err(std::fmt::Error)
        }
    }
    let mut out = String::with_capacity(MALFORMED);
    let _ = std::fmt::Write::write_fmt(&mut Bounded(&mut out), message);
    crate::RecordError::Malformed(out)
}

/// What the message of a refusal for malformed text takes, in the
/// allocator's blocks: set aside before a reader reads, given back once
/// it has read the text.
pub(crate) fn malformed_most() -> usize {
    heap(MALFORMED)
}

/// The bytes the allocator takes for a block of `capacity` bytes, at most,
/// under glibc or musl ([`fluree_doc_model::budget::block_footprint`]):
/// what every block a record's reader spends is counted at.
pub(crate) fn heap(capacity: usize) -> usize {
    fluree_doc_model::budget::block_footprint(capacity)
}

/// The block of a hash table of entries `T` made to hold `items`
/// ([`fluree_doc_model::budget::hash_table_footprint`]).
pub(crate) fn hash_table<T>(items: usize) -> usize {
    fluree_doc_model::budget::hash_table_footprint::<T>(items)
}

/// Where the encoding a file is read in comes from, for what an error
/// says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Told {
    /// A byte order mark.
    Mark,
    /// UTF-16 by the shape of its first bytes.
    Shape,
    /// The XML declaration.
    Declaration,
    /// The XML declaration named this encoding, set aside: its bytes are
    /// not the declaration's.
    SetAside(String),
    /// Nothing: UTF-8.
    Default,
}

/// How a file's bytes are to be read as text.
struct Reading<'a> {
    encoding: &'static Encoding,
    /// The bytes after any byte order mark.
    bytes: &'a [u8],
    told: Told,
    /// What the reader did against what the file says, for the record's
    /// warnings.
    warning: Option<String>,
}

/// The labels the WHATWG maps to `windows-1252` that name ASCII: a file
/// declaring one of them holds no byte above 0x7F, and one that does is
/// not what it says.
const ASCII_LABELS: [&str; 11] = [
    "ansi_x3.4-1968",
    "ascii",
    "cp367",
    "csascii",
    "ibm367",
    "iso-ir-6",
    "iso646-us",
    "iso_646.irv:1991",
    "us",
    "us-ascii",
    "iso_646.irv",
];

/// The encoding a file is written in, and its bytes after any mark.
///
/// A byte order mark says it first; with none, a file whose first or second
/// byte is zero is UTF-16, since no record opens with a NUL character. UTF-32,
/// by its mark or by three zero bytes in its first four, is refused: no
/// export writes it. An 8-bit file is read in the encoding its XML
/// declaration names (`ISO-8859-1`, `windows-1252`), and is UTF-8 when it
/// names none, as XML and JSON both say.
///
/// Two declarations are set aside, because the bytes plainly are not what
/// they say, as when an export is re-saved as UTF-8 and keeps its
/// declaration: UTF-16 in a file of 8-bit bytes (its `<?xml` was read one
/// byte a character), and a single-byte encoding (`windows-1252`,
/// `ISO-8859-1`) over bytes that are valid UTF-8 and not all ASCII, which
/// in a single-byte encoding would be read as two letters for each
/// accented one (`Ã©` for `é`). The second is said in the record's
/// warnings. A declaration of ASCII over a byte above 0x7F, of an encoding
/// [`encoding_rs`] does not decode (`ISO-2022-KR`) and of `x-user-defined`
/// (bytes, not characters) are errors.
fn reading(bytes: &[u8], whole: bool) -> Result<Reading<'_>, String> {
    let plain = |encoding, bytes, told| Reading {
        encoding,
        bytes,
        told,
        warning: None,
    };
    // UTF-32 first: its marks open as UTF-16's do.
    if bytes.starts_with(b"\xFF\xFE\0\0")
        || bytes.starts_with(b"\0\0\xFE\xFF")
        || matches!(bytes, [a, 0, 0, 0, ..] if *a != 0)
        || matches!(bytes, [0, 0, 0, b, ..] if *b != 0)
    {
        return Err("UTF-32 is not read".to_string());
    }
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return Ok(plain(UTF_8, rest, Told::Mark));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return Ok(plain(UTF_16LE, rest, Told::Mark));
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return Ok(plain(UTF_16BE, rest, Told::Mark));
    }
    match bytes {
        [a, 0, ..] if *a != 0 => return Ok(plain(UTF_16LE, bytes, Told::Shape)),
        [0, b, ..] if *b != 0 => return Ok(plain(UTF_16BE, bytes, Told::Shape)),
        _ => {}
    }
    let Some(label) = declared_encoding(bytes) else {
        return Ok(plain(UTF_8, bytes, Told::Default));
    };
    let encoding = match Encoding::for_label(label.as_bytes()) {
        None => {
            return Err(format!(
                "the XML declaration names `{}`, an encoding this reader does not know",
                Quoted(&label)
            ))
        }
        // The WHATWG maps some labels to `replacement`, an encoding that
        // decodes to nothing: ISO-2022-KR, HZ-GB-2312 and the like.
        Some(e) if e == REPLACEMENT => {
            return Err(format!(
                "the XML declaration names `{}`, an encoding this reader cannot decode",
                Quoted(&label)
            ))
        }
        Some(e) if e == X_USER_DEFINED => {
            return Err(format!(
                "the XML declaration names `{}`, which maps bytes, not characters",
                Quoted(&label)
            ))
        }
        Some(e) => e,
    };
    if encoding == UTF_16LE || encoding == UTF_16BE {
        return Ok(plain(UTF_8, bytes, Told::SetAside(label)));
    }
    let ascii = bytes.is_ascii();
    if ASCII_LABELS.contains(&label.to_ascii_lowercase().as_str()) && !ascii {
        return Err(format!(
            "the file is not ASCII, the encoding its XML declaration names (`{}`)",
            Quoted(&label)
        ));
    }
    if encoding.is_single_byte() && !ascii && is_utf8(bytes, whole) {
        return Ok(Reading {
            warning: Some(format!(
                "the XML declaration names `{}`, and the file is UTF-8: read as UTF-8",
                Quoted(&label)
            )),
            ..plain(UTF_8, bytes, Told::SetAside(label))
        });
    }
    Ok(plain(encoding, bytes, Told::Declaration))
}

/// Whether `bytes` are UTF-8: the `whole` file, or its head, which may end
/// inside a character, a character cut at its end then aside.
///
/// A whole file whose only byte above 0x7F opens a character at its end (a
/// Latin-1 `é` last) is not UTF-8: it is read in the encoding it declares.
/// One holding UTF-8 characters before such a cut is UTF-8, and cut: it is
/// refused, as the same bytes are without a declaration, rather than read
/// as two letters for each of its accented ones (`Ã©` for `é`).
fn is_utf8(bytes: &[u8], whole: bool) -> bool {
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && (!whole || !bytes[..e.valid_up_to()].is_ascii()),
    }
}

/// How much of a file's head is read for its XML declaration.
const DECLARATION: usize = 1024;

/// The most telling a file's encoding holds at once, in the allocator's
/// blocks ([`heap`]): the label its declaration names and a lowercase copy
/// of it, each [`DECLARATION`] bytes at most, and a warning or an error
/// quoting it (under 100 bytes besides), the block it is written in grown
/// to twice its length at most, with the one it grew from.
fn declaration_most() -> usize {
    let quoted = DECLARATION + 100;
    2 * heap(DECLARATION) + heap(2 * quoted) + heap(quoted)
}

/// The `encoding` an XML declaration at the start of `bytes`, whitespace
/// aside, names.
///
/// XML puts the declaration first, and a file opening with a line break
/// before it is one a tool wrote carelessly, not one in another encoding.
fn declared_encoding(bytes: &[u8]) -> Option<String> {
    let start = bytes.iter().position(|b| !b" \t\r\n".contains(b))?;
    let rest = bytes[start..].strip_prefix(b"<?xml")?;
    // A declaration is a line long; a file that does not close one in a
    // kilobyte has none worth reading.
    let rest = &rest[..rest.len().min(DECLARATION)];
    let end = rest.windows(2).position(|w| w == b"?>")?;
    let declaration = std::str::from_utf8(&rest[..end]).ok()?;
    let after = &declaration[declaration.find("encoding")? + "encoding".len()..];
    let after = after.trim_start().strip_prefix('=')?.trim_start();
    let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let value = &after[1..];
    Some(value[..value.find(quote)?].trim().to_string())
}

/// The text of a file, in the encoding its bytes are written in, with
/// what cannot be read replaced by U+FFFD.
///
/// For a look at the head of a file (where its root is, whether it opens
/// like a record), which may end inside a character. A record is read with
/// [`decode_strict`], which refuses what it cannot read.
pub fn decode(bytes: &[u8]) -> String {
    let r = reading(bytes, false).unwrap_or(Reading {
        encoding: UTF_8,
        bytes,
        told: Told::Default,
        warning: None,
    });
    r.encoding
        .decode_without_bom_handling(r.bytes)
        .0
        .into_owned()
}

/// The characters of a file, in the encoding its bytes are written in
/// ([`reading`]; UTF-8 when it names one this reader refuses), decoded as
/// they are asked for: what cannot be read is U+FFFD.
///
/// For telling what a file is ([`crate::sniff`]) without a copy of it: the
/// decoder works through a few kilobytes at a time, and stops where the
/// caller stops asking. Telling the encoding comes first, and for a file
/// whose XML declaration names an 8-bit encoding it reads every byte once
/// (whether they are ASCII, whether they are UTF-8), copying none.
pub(crate) fn chars(bytes: &[u8]) -> impl Iterator<Item = char> + '_ {
    let (encoding, bytes) = match reading(bytes, false) {
        Ok(r) => (r.encoding, r.bytes),
        Err(_) => (UTF_8, bytes),
    };
    Chars {
        decoder: encoding.new_decoder_without_bom_handling(),
        rest: bytes,
        chunk: String::new(),
        at: 0,
        done: false,
    }
}

/// See [`chars`].
struct Chars<'a> {
    decoder: encoding_rs::Decoder,
    rest: &'a [u8],
    /// The characters decoded and not yet handed out, from `at`.
    chunk: String,
    at: usize,
    done: bool,
}

impl Iterator for Chars<'_> {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        // How many bytes are decoded at a time.
        const STEP: usize = 4 << 10;
        loop {
            if let Some(c) = self.chunk[self.at..].chars().next() {
                self.at += c.len_utf8();
                return Some(c);
            }
            if self.done {
                return None;
            }
            self.chunk.clear();
            self.at = 0;
            let take = self.rest.len().min(STEP);
            let last = take == self.rest.len();
            let room = self
                .decoder
                .max_utf8_buffer_length(take)
                .unwrap_or(4 * STEP + 16);
            self.chunk.reserve(room);
            let (result, read, _) =
                self.decoder
                    .decode_to_string(&self.rest[..take], &mut self.chunk, last);
            self.rest = &self.rest[read..];
            self.done = last && read == take && result == encoding_rs::CoderResult::InputEmpty;
        }
    }
}

/// The text of a file, in the encoding its bytes are written in, or
/// [`RecordError::Malformed`](crate::RecordError::Malformed) when they are
/// not text in it.
///
/// The encoding is told as a record's reader tells it: a byte order mark,
/// else UTF-16 by its shape, else the encoding an XML declaration names,
/// else UTF-8. A byte the encoding does not have is an error, not a U+FFFD: a
/// Latin-1 export read as UTF-8 would otherwise lose every accented letter
/// without a word, and a value that is not what the file says is worse than
/// no value.
pub fn decode_strict(bytes: &[u8]) -> Result<String, crate::RecordError> {
    decoded(bytes, &mut Budget::unbounded()).map(|d| d.text.into_owned())
}

/// A file's text, borrowed when the file is UTF-8, and what the reader did
/// against what the file says.
pub(crate) struct Decoded<'a> {
    pub(crate) text: std::borrow::Cow<'a, str>,
    pub(crate) warning: Option<String>,
}

/// What [`decode_strict`] reads, without copying a UTF-8 file, the text
/// charged to `budget` when it is a copy.
pub(crate) fn decoded<'a>(
    bytes: &'a [u8],
    budget: &mut Budget,
) -> Result<Decoded<'a>, crate::RecordError> {
    // Telling the encoding allocates the label a declaration names, a
    // lowercase copy of it and a warning or an error quoting it: charged
    // before it is told, and settled to the warning kept once the text is
    // decoded.
    budget.charge(declaration_most())?;
    let r = reading(bytes, true).map_err(crate::RecordError::Malformed)?;
    // UTF-8 is borrowed. Any other encoding is decoded into one block,
    // made at the most the decoder may write for the bytes (three bytes for
    // one of an 8-bit encoding, past its ASCII start): charged before it is
    // allocated, so a file far past the budget is refused before it is
    // copied, and settled to the block made once it is.
    let most = if r.encoding == UTF_8 {
        0
    } else {
        heap(
            r.encoding
                .new_decoder_without_bom_handling()
                .max_utf8_buffer_length_without_replacement(r.bytes.len())
                .unwrap_or(usize::MAX),
        )
    };
    budget.charge(most)?;
    let Some(text) = r
        .encoding
        .decode_without_bom_handling_and_without_replacement(r.bytes)
    else {
        let name = r.encoding.name();
        return Err(crate::RecordError::Malformed(match r.told {
            Told::Mark => format!("the file is not valid {name}, the encoding its byte order mark says"),
            Told::Shape => format!("the file is not valid {name}"),
            Told::Declaration => {
                format!("the file is not valid {name}, the encoding its XML declaration names")
            }
            Told::SetAside(label) => format!(
                "the file is not valid UTF-8, and its XML declaration names `{}`, which its bytes are not",
                Quoted(&label)
            ),
            Told::Default => "the file is not valid UTF-8, and no XML declaration at its start names another encoding".to_string(),
        }));
    };
    let made = match &text {
        std::borrow::Cow::Owned(copy) => heap(copy.capacity()),
        std::borrow::Cow::Borrowed(_) => 0,
    };
    if made > most {
        budget.charge(made - most)?;
    } else {
        budget.release(most - made);
    }
    budget.release(declaration_most());
    budget.charge(r.warning.as_ref().map_or(0, |w| heap(w.capacity())))?;
    Ok(Decoded {
        text,
        warning: r.warning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `hash_table` is the block std's table takes for as many entries,
    /// counted in the estimate's blocks, for entries of several sizes.
    /// A quoted name or value escapes what would change how the message
    /// reads: controls, and bidirectional controls, which would reorder
    /// what follows them. An escape counts as one character of the quote,
    /// and a cut never leaves a bidirectional control open.
    #[test]
    fn a_quote_escapes_what_would_change_how_it_reads() {
        let quoted = |s: &str| Quoted(s).to_string();
        assert_eq!(quoted("a\nb\0c\u{1b}[31m"), "a\\nb\\0c\\u{1b}[31m");
        assert_eq!(quoted("tab\there"), "tab\\there");
        for c in [
            '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}',
            '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
        ] {
            let q = quoted(&format!("x{c}y"));
            assert!(!q.contains(c), "{c:?}: {q}");
            assert_eq!(q, format!("x{}y", c.escape_debug()));
        }
        // Accented letters and other scripts are quoted as they are.
        assert_eq!(quoted("été שלום"), "été שלום");
        // Eighty characters, escaped ones counted once each.
        let q = quoted(&"\u{202E}".repeat(100));
        assert_eq!(q, format!("{}…", "\\u{202e}".repeat(QUOTED)));
        let q = quoted(&format!("{}\u{202E}", "a".repeat(QUOTED - 1)));
        assert_eq!(q, format!("{}\\u{{202e}}", "a".repeat(QUOTED - 1)));
        let q = quoted(&format!("{}\u{202E}z", "a".repeat(QUOTED)));
        assert_eq!(q, format!("{}…", "a".repeat(QUOTED)));
    }

    // The label an XML declaration names is quoted as the text is: its
    // controls and bidirectional controls escaped. (A label an encoding is
    // found for, the one a warning quotes, holds none: the WHATWG labels
    // are ASCII letters, digits and punctuation.)
    #[test]
    fn an_encoding_label_is_quoted_escaped() {
        let e = reading(
            b"<?xml version='1.0' encoding='x\x1b[31m\xE2\x80\xAE'?><r/>",
            true,
        )
        .err()
        .unwrap();
        assert!(e.contains("`x\\u{1b}[31m\\u{202e}`"), "{e}");
        assert!(!e.chars().any(char::is_control), "{e:?}");
    }

    #[test]
    fn a_hash_table_is_charged_the_block_it_takes() {
        fn check<T: Default + Eq + std::hash::Hash>() {
            for n in [1, 3, 4, 7, 8, 14, 15, 100, 1_000, 10_000] {
                let (_, held) = crate::counting::peak_of(|| {
                    std::collections::HashSet::<(T, usize)>::with_capacity(n)
                });
                assert_eq!(
                    hash_table::<(T, usize)>(n),
                    held,
                    "{n} of {}",
                    size_of::<T>()
                );
            }
        }
        check::<u8>();
        check::<String>();
        check::<(String, usize, usize)>();
    }

    /// Filling a hash table an entry at a time, `Budget::insert` charges
    /// each table it grows into before it is made: what the tables hold
    /// at their peak, the old and the new one while the entries move
    /// across, is never more than was charged.
    #[test]
    fn a_hash_table_growing_is_charged_before_it_grows() {
        let mut budget = Budget::unbounded();
        let base = crate::counting::held();
        let mut set = std::collections::HashSet::new();
        for i in 0..20_000usize {
            let left = budget
                .insert::<usize>(set.len(), set.capacity(), &[])
                .unwrap();
            let charged = budget.spent();
            let held = crate::counting::held() - base;
            let (_, peak) = crate::counting::peak_of(|| set.insert(i));
            assert!(
                held + peak <= charged,
                "at {i}: {held} + {peak} > {charged}"
            );
            budget.release(left);
            // Once the entry is in, what is charged is what the set holds.
            assert_eq!(budget.spent(), crate::counting::held() - base, "at {i}");
        }
    }

    fn utf16le(s: &str, mark: bool) -> Vec<u8> {
        let mut out: Vec<u8> = if mark { vec![0xFF, 0xFE] } else { Vec::new() };
        out.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
        out
    }

    #[test]
    fn a_file_decodes_by_its_mark_or_by_its_shape() {
        let text = "<record><title>Éclair</title></record>";
        assert_eq!(decode(text.as_bytes()), text);
        assert_eq!(decode(&[b"\xEF\xBB\xBF", text.as_bytes()].concat()), text);
        assert_eq!(decode(&utf16le(text, true)), text);
        assert_eq!(decode(&utf16le(text, false)), text);
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        assert_eq!(decode(&be), text);
        for bytes in [
            text.as_bytes().to_vec(),
            utf16le(text, true),
            utf16le(text, false),
            be,
        ] {
            assert_eq!(decode_strict(&bytes).unwrap(), text);
        }
    }

    /// `text` in Latin-1: every character below U+0100 is one byte.
    fn latin1(text: &str) -> Vec<u8> {
        text.chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap())
            .collect()
    }

    #[test]
    fn an_8_bit_file_is_read_in_the_encoding_it_declares() {
        let latin = latin1(
            "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\n<r><t>Éclair à la carte</t></r>",
        );
        assert_eq!(
            decode_strict(&latin).unwrap(),
            "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\n<r><t>Éclair à la carte</t></r>"
        );
        // Single quotes, spaces around `=`, another case.
        let mut windows = b"<?xml version='1.0' encoding = 'Windows-1252' ?><r>".to_vec();
        windows.extend([0x80, b' ', 0x93, b'q', 0x94]);
        windows.extend(b"</r>");
        assert_eq!(
            decode_strict(&windows).unwrap(),
            "<?xml version='1.0' encoding = 'Windows-1252' ?><r>\u{20AC} \u{201C}q\u{201D}</r>"
        );
        // The head of the file reads the same way.
        assert!(decode(&latin).contains("Éclair à la carte"));
    }

    #[test]
    fn bytes_that_are_not_text_in_their_encoding_are_an_error_not_a_replacement() {
        // Latin-1 bytes, nothing declared: not UTF-8, and said.
        let undeclared = latin1("<r><t>Éclair</t></r>");
        let err = decode_strict(&undeclared).unwrap_err();
        assert!(
            matches!(&err, crate::RecordError::Malformed(m) if m.contains("UTF-8")),
            "{err:?}"
        );
        // Declared UTF-8 and written in Latin-1: the declaration is wrong.
        let mut wrong = b"<?xml version='1.0' encoding='UTF-8'?>".to_vec();
        wrong.extend(latin1("<r>Éclair</r>"));
        assert!(matches!(
            decode_strict(&wrong),
            Err(crate::RecordError::Malformed(_))
        ));
        // An encoding nobody knows.
        let unknown = b"<?xml version='1.0' encoding='klingon-8'?><r/>";
        let err = decode_strict(unknown).unwrap_err();
        assert!(
            matches!(&err, crate::RecordError::Malformed(m) if m.contains("klingon-8")),
            "{err:?}"
        );
        // A lone surrogate in UTF-16.
        let mut lone = vec![0xFF, 0xFE];
        lone.extend("<r>".encode_utf16().flat_map(u16::to_le_bytes));
        lone.extend(0xD800u16.to_le_bytes());
        lone.extend("</r>".encode_utf16().flat_map(u16::to_le_bytes));
        assert!(matches!(
            decode_strict(&lone),
            Err(crate::RecordError::Malformed(_))
        ));
    }

    #[test]
    fn the_mark_says_more_than_the_declaration() {
        // UTF-16 by its mark, declaring Latin-1: the mark is what the
        // bytes are.
        let text = "<?xml version='1.0' encoding='ISO-8859-1'?><r>Éclair</r>";
        assert_eq!(decode_strict(&utf16le(text, true)).unwrap(), text);
        // UTF-8 by its mark, the same.
        let marked = [b"\xEF\xBB\xBF", text.as_bytes()].concat();
        assert_eq!(decode_strict(&marked).unwrap(), text);
        // A declaration of UTF-16 in a file of 8-bit bytes: re-saved as
        // UTF-8 and the declaration kept, as exports are.
        let resaved = "<?xml version='1.0' encoding='utf-16'?><r>Éclair</r>";
        assert_eq!(decode_strict(resaved.as_bytes()).unwrap(), resaved);
    }

    fn malformed(bytes: &[u8]) -> String {
        match decode_strict(bytes) {
            Err(crate::RecordError::Malformed(m)) => m,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn utf_32_is_refused_by_its_mark_or_its_shape() {
        let utf32 = |mark: bool| -> Vec<u8> {
            let mut out: Vec<u8> = if mark {
                vec![0xFF, 0xFE, 0, 0]
            } else {
                Vec::new()
            };
            out.extend("<r>x</r>".chars().flat_map(|c| u32::from(c).to_le_bytes()));
            out
        };
        assert_eq!(malformed(&utf32(true)), "UTF-32 is not read");
        assert_eq!(malformed(&utf32(false)), "UTF-32 is not read");
        let be: Vec<u8> = "<r>x</r>"
            .chars()
            .flat_map(|c| u32::from(c).to_be_bytes())
            .collect();
        assert_eq!(malformed(&be), "UTF-32 is not read");
        assert_eq!(
            malformed(&[b"\0\0\xFE\xFF", &be[..]].concat()),
            "UTF-32 is not read"
        );
    }

    #[test]
    fn a_declaration_is_read_past_whitespace_and_an_error_says_what_told_the_encoding() {
        // A line break before the declaration: still the file's.
        let mut spaced = b"\n <?xml version='1.0' encoding='ISO-8859-1'?>".to_vec();
        spaced.extend(latin1("<r>Éclair</r>"));
        assert!(decode_strict(&spaced).unwrap().ends_with("<r>Éclair</r>"));
        // A UTF-8 mark over Latin-1 bytes: the mark is wrong, and said.
        let mut marked = b"\xEF\xBB\xBF<?xml version='1.0' encoding='ISO-8859-1'?>".to_vec();
        marked.extend(latin1("<r>Éclair</r>"));
        let m = malformed(&marked);
        assert!(m.contains("UTF-8") && m.contains("byte order mark"), "{m}");
        // A declaration after a comment is none.
        let mut late = b"<!-- c --><?xml version='1.0' encoding='ISO-8859-1'?>".to_vec();
        late.extend(latin1("<r>Éclair</r>"));
        let m = malformed(&late);
        assert!(m.contains("no XML declaration at its start"), "{m}");
        // UTF-16 declared over 8-bit bytes that are not UTF-8.
        let mut set_aside = b"<?xml version='1.0' encoding='utf-16'?>".to_vec();
        set_aside.extend(latin1("<r>Éclair</r>"));
        let m = malformed(&set_aside);
        assert!(m.contains("`utf-16`, which its bytes are not"), "{m}");
    }

    #[test]
    fn an_encoding_the_reader_cannot_decode_is_named_as_such() {
        let declared = |label: &str, body: &[u8]| -> Vec<u8> {
            let mut out = format!("<?xml version='1.0' encoding='{label}'?>").into_bytes();
            out.extend(body);
            out
        };
        let m = malformed(&declared("iso-2022-kr", b"<r>x</r>"));
        assert!(
            m.contains("`iso-2022-kr`, an encoding this reader cannot decode"),
            "{m}"
        );
        let m = malformed(&declared("x-user-defined", b"<r>\xE9</r>"));
        assert!(m.contains("`x-user-defined`"), "{m}");
        let m = malformed(&declared("IBM037", b"<r>x</r>"));
        assert!(
            m.contains("`IBM037`, an encoding this reader does not know"),
            "{m}"
        );
        // ASCII is ASCII: a byte above 0x7F is not read as windows-1252,
        // which the WHATWG maps the label to.
        let m = malformed(&declared("US-ASCII", b"<r>\xE9t\xE9</r>"));
        assert!(m.contains("not ASCII"), "{m}");
        assert!(decode_strict(&declared("us-ascii", b"<r>ete</r>")).is_ok());
    }

    #[test]
    fn a_single_byte_declaration_over_utf_8_is_set_aside_and_said() {
        let file = "<?xml version='1.0' encoding='windows-1252'?><r>Éclair</r>";
        let d = decoded(file.as_bytes(), &mut Budget::unbounded()).unwrap();
        assert_eq!(d.text, file);
        let warning = d.warning.unwrap();
        assert!(
            warning.contains("`windows-1252`") && warning.contains("read as UTF-8"),
            "{warning}"
        );
        // All ASCII, or not UTF-8: the declaration is the file's.
        let ascii = "<?xml version='1.0' encoding='windows-1252'?><r>Ete</r>";
        let d = decoded(ascii.as_bytes(), &mut Budget::unbounded()).unwrap();
        assert!(d.warning.is_none());
        let mut latin = b"<?xml version='1.0' encoding='ISO-8859-1'?>".to_vec();
        latin.extend(latin1("<r>Éclair</r>"));
        let d = decoded(&latin, &mut Budget::unbounded()).unwrap();
        assert!(d.text.ends_with("<r>Éclair</r>") && d.warning.is_none());
    }

    #[test]
    fn a_decoded_copy_is_charged_and_utf_8_is_not_copied() {
        let body = "é".repeat(1 << 19);
        let mut latin = b"<?xml version='1.0' encoding='ISO-8859-1'?>".to_vec();
        latin.extend(latin1(&body));
        let mut budget = Budget::unbounded();
        decoded(&latin, &mut budget).unwrap();
        // Half a million bytes decode to a megabyte of UTF-8.
        assert!(budget.spent() >= 1 << 20, "{}", budget.spent());
        // Refused before the decoder copies it: a file that is not even
        // UTF-16 to its end is refused for its size, before it is read.
        assert_eq!(
            crate::tests::limit_of(decoded(&latin, &mut Budget::of_bytes(1 << 10)).map(|_| ())),
            Some(1024)
        );
        let mut broken = utf16le(&body, true);
        broken.extend(0xD800u16.to_le_bytes());
        assert_eq!(
            crate::tests::limit_of(decoded(&broken, &mut Budget::of_bytes(1 << 10)).map(|_| ())),
            Some(1024)
        );
        let mut budget = Budget::unbounded();
        let d = decoded(body.as_bytes(), &mut budget).unwrap();
        assert!(matches!(d.text, std::borrow::Cow::Borrowed(_)));
        assert_eq!(budget.spent(), 0);
    }

    // The copy is charged before the decoder makes it, at the most it may
    // write for the bytes, and settled to the block it made: at whatever
    // limit, what decoding holds never passes it, and once decoded, what is
    // charged is the copy's block.
    #[test]
    fn a_decoded_copy_is_charged_before_it_is_made() {
        let body = "é".repeat(5_000);
        let mut latin = b"<?xml version='1.0' encoding='ISO-8859-1'?>".to_vec();
        latin.extend(latin1(&body));
        let mut ascii = b"<?xml version='1.0' encoding='ISO-8859-1'?>".to_vec();
        ascii.extend(b"<r>".repeat(2_000));
        ascii.extend(latin1("é</r>"));
        for bytes in [latin, ascii, utf16le(&body, true)] {
            let mut budget = Budget::unbounded();
            let d = decoded(&bytes, &mut budget).unwrap();
            let std::borrow::Cow::Owned(copy) = d.text else {
                panic!("a copy")
            };
            assert_eq!(budget.spent(), heap(copy.capacity()));
            for limit in (0..4 * bytes.len()).step_by(64) {
                let (_, held) = crate::counting::peak_of(|| {
                    decoded(&bytes, &mut Budget::of_bytes(limit)).is_ok()
                });
                assert!(held <= limit, "{held} past {limit}");
            }
        }
    }

    // `chars` decodes a few kilobytes at a time. A character the end of a
    // block cuts (two to four bytes of UTF-8, a UTF-16 surrogate pair) is
    // carried into the next block and read whole, in every encoding, at
    // every place the cut can fall.
    #[test]
    fn a_character_cut_by_the_end_of_a_block_is_read_whole() {
        let utf16be = |text: &str| -> Vec<u8> {
            [0xFE, 0xFF]
                .into_iter()
                .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
                .collect()
        };
        for c in ['é', '€', '😀'] {
            // Around the first block's end in UTF-8 (4096 bytes) and in
            // UTF-16 (2048 units).
            for pad in (2030..2060).chain(4080..4110) {
                let text = format!("<r>{}{}</r>", "a".repeat(pad), c.to_string().repeat(8));
                let files = [
                    text.as_bytes().to_vec(),
                    [b"\xEF\xBB\xBF", text.as_bytes()].concat(),
                    utf16le(&text, true),
                    utf16le(&text, false),
                    utf16be(&text),
                ];
                for bytes in &files {
                    let read: String = chars(bytes).collect();
                    assert_eq!(read, text, "{c} after {pad}");
                    assert_eq!(read, decode(bytes));
                }
                // Cut inside its last character, a file reads as `decode`
                // reads it: what cannot be read is one U+FFFD.
                let open = utf16le(&text[..text.len() - "</r>".len()], true);
                let cut = &open[..open.len() - 1];
                let read: String = chars(cut).collect();
                assert!(read.ends_with('\u{FFFD}'), "{c} after {pad}");
                assert_eq!(read, decode(cut), "{c} after {pad}");
            }
        }
        // A single-byte encoding has nothing to carry, and is read alike.
        for pad in 4080..4110 {
            let mut latin = b"<?xml version='1.0' encoding='windows-1252'?><r>".to_vec();
            latin.extend(std::iter::repeat_n(b'a', pad));
            latin.extend([0x80, 0xE9].repeat(8));
            latin.extend(b"</r>");
            let read: String = chars(&latin).collect();
            assert!(read.ends_with(&format!("{}</r>", "\u{20AC}é".repeat(8))));
            assert_eq!(read, decode(&latin));
        }
    }

    // A list filled an item at a time is charged the blocks it grows
    // into, as it grows: four items, then twice as many each time, every
    // block kept (the allocator holds the old one while it copies).
    #[test]
    fn a_list_is_charged_the_blocks_it_grows_into() {
        let mut budget = Budget::unbounded();
        let mut list: Vec<u64> = Vec::new();
        budget.push(&mut list, 1, &[5]).unwrap();
        assert_eq!((list.capacity(), budget.spent()), (4, heap(32) + heap(5)));
        for i in 2..=5 {
            budget.push(&mut list, i, &[]).unwrap();
        }
        assert_eq!(list.capacity(), 8);
        // The block it left is given back.
        assert_eq!(budget.spent(), heap(5) + heap(64));
        // Refused before it grows past the limit.
        let mut budget = Budget::of_bytes(heap(32) + heap(64) - 1);
        let mut list: Vec<u64> = Vec::new();
        for i in 0..4 {
            budget.push(&mut list, i, &[]).unwrap();
        }
        assert!(budget.push(&mut list, 4, &[]).is_err());
        assert_eq!(list.capacity(), 4);
        // Given back, what a step held is no longer charged.
        budget.release(heap(32));
        assert_eq!(budget.spent(), heap(64));
    }
}
