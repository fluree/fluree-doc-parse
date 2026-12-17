//! Records decoded into fields and tables, and read into DoCO-typed
//! document elements.
//!
//! An export from a content system is a record: a news article as the ten
//! fields its publisher stores it under, a media asset as its metadata and
//! its caption track. Read as a file it is markup with some prose in it: an
//! extractor finds the markup as readily as the prose, the offsets count
//! escaped characters nobody sees, and the publication date is one more
//! string.
//!
//! This crate does two things, and knows nothing of data models,
//! properties or controlled lists:
//!
//! - **Decoding.** [`read`] turns XML, JSON or an Avid AXF asset into a
//!   [`Record`]: every field holding a value, where the source keeps it, as
//!   a person reads it, and the asset's timed tracks. [`tables`](fn@tables) shows the
//!   record as a small workbook: one table for the record, one for each
//!   repeating group in it, one for each track. That is the view a mapping
//!   is written against and applied to, by the consumer.
//! - **Content assembly.** [`read_document`] reads the fields a
//!   [`ReadingPlan`] names as text, in the plan's order, and the tracks it
//!   names as speech or sections, into elements: titles, paragraphs,
//!   speaker turns with their times. Every element carries the path of the
//!   field it was read from ([`Element::source_path`]).
//!
//! What a field means (a fact under some property, a code in some list) is
//! the consumer's business, applied to the tables.
//!
//! [`Element::source_path`]: fluree_doc_model::Element::source_path

pub mod axf;
#[cfg(test)]
mod counting;
mod document;
mod head;
pub mod json;
mod plan;
mod record;
mod tables;
pub mod values;
mod vocabulary;
pub mod xml;

#[cfg(test)]
#[global_allocator]
static ALLOCATOR: counting::Counting = counting::Counting;

pub use document::{read_document, read_document_within, Converted};
use fluree_doc_model::budget::{Budget, TooLarge};
pub use plan::{is_null, Content, ContentKind, Match, ReadingPlan, TrackRole, TrackRule};
use record::Blocks;
pub use record::{decode, decode_strict, record_footprint, Field, Record, Segment, Syntax, Track};
pub use tables::{
    groups, groups_footprint, groups_within, root_table, tables, tables_within, RecordRow,
    RecordTable, TableKind,
};
pub use vocabulary::{document_vocabulary, Vocabulary};

/// What the head of a file says it is ([`sniff`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniffed {
    /// A record, in this notation.
    Record(Syntax),
    /// A document in XML, written in a document vocabulary: never a
    /// record, whatever its fields (see [`Vocabulary`]).
    Document(Vocabulary),
}

/// Why a file could not be read as a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordError {
    /// The file is not well-formed in its notation, or not text in its
    /// encoding. The message says where or what: it quotes at most 80
    /// characters of a name, a token or the label of an encoding of the
    /// file, its controls escaped, so it is a kilobyte at most whatever
    /// the file, and an end tag of megabytes is not copied into it.
    Malformed(String),
    /// The file is well-formed and is not a record.
    NotARecord(&'static str),
    /// The file nests deeper than a record does: XML elements past
    /// [`xml::MAX_DEPTH`], JSON arrays and objects past [`json::MAX_DEPTH`].
    /// Refused at the first level too deep.
    TooDeep { limit: usize },
    /// Reading the file, or what a step builds of it, would pass the
    /// document's budget: the memory of the [`Budget`] it spends, which
    /// [`TooLarge::limit`] names (a caller's `--max-memory`, a share
    /// [`within`](fluree_doc_model::budget::within) an outer document's).
    /// Refused as soon as the reader passes it.
    TooLarge(TooLarge),
}

impl std::fmt::Display for RecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(e) => write!(f, "not well-formed: {e}"),
            Self::NotARecord(why) => write!(f, "not a record: {why}"),
            Self::TooDeep { limit } => {
                write!(f, "not a record: it nests deeper than {limit} levels")
            }
            Self::TooLarge(e) => write!(f, "record too large: {e}"),
        }
    }
}

impl From<TooLarge> for RecordError {
    fn from(e: TooLarge) -> Self {
        Self::TooLarge(e)
    }
}

/// A bound passed is the error's source: [`TooLarge::limit`] says which.
impl std::error::Error for RecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TooLarge(e) => Some(e),
            _ => None,
        }
    }
}

/// What a file is, by its content: a record and its notation, a document
/// in an XML document vocabulary, or (`None`) neither.
///
/// An AXF export is XML whose root is `AXFRoot`. A file in XML whose root
/// or document type declares a document vocabulary (an XHTML page, an SVG
/// drawing, a DocBook book: [`document_vocabulary`]) is a document. Any
/// other file opening with `<` is an XML record, and one opening with `{`
/// and a key (or `{}`) is JSON, whatever its name or its declared type
/// says. A JSON array (`[` and then `{`, `"` or `]`, or a whole file that
/// is a JSON array of numbers or literals, `[1, 2]`) is sniffed as JSON
/// too, and [`read`] refuses it: a record is one object. Anything else is
/// no record.
///
/// The file is read in its encoding up to its root and no further, past a
/// declaration, comments or a document type of any length, without a copy
/// of it: the cost is its prolog's (a file opening with `[` and a number or
/// a literal is read to its end, or to its first character that is no
/// JSON, and nothing of it is kept), and for a file whose XML declaration
/// names an 8-bit encoding, one pass over its bytes besides (whether they
/// are ASCII, or UTF-8 despite the declaration). [`read`] takes the same decision on the
/// same bytes, so a file sniffed as a record is read as one (or refused for
/// what it holds), and one sniffed as a document or as nothing is refused
/// as [`RecordError::NotARecord`].
pub fn sniff(bytes: &[u8]) -> Option<Sniffed> {
    head::classify(record::chars(bytes))
}

/// The name of an XML file's root element as written, its prefix included
/// (`dc:record`), read as [`sniff`] reads the file: in its encoding, up to
/// the root and no further, past a prolog of any length. `None` for a file
/// that does not open with `<` (whitespace and a byte order mark aside), or
/// that ends before its root. For a consumer that tells a record from a web
/// page by what its root is called.
pub fn root_name(bytes: &[u8]) -> Option<String> {
    head::root_name(record::chars(bytes))
}

/// Read a file's bytes into a record, by the notation its content shows,
/// within the document's budget: [`read_within`] with [`Budget::default`],
/// the memory of the limits in effect
/// ([`limited_to`](fluree_doc_model::budget::limited_to), `--max-memory`),
/// no more than a share [`within`](fluree_doc_model::budget::within) gives.
pub fn read(bytes: &[u8]) -> Result<Record, RecordError> {
    read_within(bytes, &mut Budget::default())
}

/// Read a file's bytes into a record, by the notation its content shows,
/// spending `budget` on it: the document's budget, from which the steps
/// after it spend too ([`groups_within`], [`tables_within`],
/// [`read_document_within`]).
///
/// The bytes are read in their encoding ([`decode_strict`]): a byte order
/// mark, else UTF-16 by its shape, else the encoding an XML declaration
/// names, else UTF-8. Bytes that are not text in it are
/// [`RecordError::Malformed`]; a declaration the reader set aside is said in
/// the record's [`warnings`](Record::warnings).
///
/// What reading allocates is spent from the budget's memory, block by block
/// ([`Budget::spend_blocks`]), from the text decoded out of a file that is
/// not UTF-8 to the record's last field: the parsed tree, its runs of text,
/// the fields with their paths and names, and what telling it takes: the
/// label of its encoding, the words of its head, quick-xml's list of the
/// names of the elements open, serde_json's error. Each block is spent
/// before it is allocated, at what the allocator takes for it
/// ([`block_footprint`](fluree_doc_model::budget::block_footprint): the
/// larger of glibc's block and musl's), and each block freed while reading
/// is given back ([`Budget::free_blocks`]), so the budget follows what is
/// held, its peak included. A refusal is held to the budget too: the
/// message of a [`RecordError::Malformed`], bounded whatever the file, is
/// spent before it is made. The caller's `bytes` are not in it.
///
/// Past the budget, the file is refused with [`RecordError::TooLarge`] at
/// once, having taken about what was left. Read, the record stays spent in
/// the budget, at [`record_footprint`]: a step given the same budget
/// spends what it builds on top of it, and a caller that drops the record
/// gives it back ([`Budget::free_blocks`]). Refused, the budget is left
/// with what it had before: what reading made is dropped. A record takes a
/// few times its bytes.
pub fn read_within(bytes: &[u8], budget: &mut Budget) -> Result<Record, RecordError> {
    record::attempt_kept(budget, |budget| read_into(bytes, budget), record_footprint)
}

/// [`read_within`], charging what reading takes to `budget`.
fn read_into(bytes: &[u8], budget: &mut Budget) -> Result<Record, RecordError> {
    let decoded = record::decoded(bytes, budget)?;
    let text = decoded.text.as_ref();
    // The words the head is told by, charged before and given back after:
    // they are freed before reading starts.
    budget.charge(head::most_held())?;
    let sniffed = head::classify(text.chars());
    budget.release(head::most_held());
    let mut record = match sniffed {
        Some(Sniffed::Record(Syntax::Axf)) => axf::read_into(text, budget),
        Some(Sniffed::Record(Syntax::Xml)) => xml::read_into(text, budget),
        Some(Sniffed::Record(Syntax::Json)) => json::read_into(text, budget),
        Some(Sniffed::Document(vocabulary)) => Err(RecordError::NotARecord(vocabulary.why())),
        None => Err(RecordError::NotARecord(
            "the document opens neither with `<` nor with `{` and a key",
        )),
    }?;
    // The warning was charged as the text was decoded; the list it heads,
    // as it grows.
    if let Some(warning) = decoded.warning {
        budget.push(&mut record.warnings, warning, &[])?;
        record.warnings.rotate_right(1);
    }
    Ok(record)
}

/// The reading plan a record is read by when the consumer has none for it.
///
/// An AXF asset is read as what every asset has: its title, its dates and
/// its caption track (see [`axf::default_plan`]). An XML or JSON record has
/// nothing every record shares, so there is no default: which of its fields
/// are text is for someone to say.
pub fn default_plan(record: &Record) -> Option<ReadingPlan> {
    match record.syntax {
        Syntax::Axf => Some(axf::default_plan(record)),
        Syntax::Xml | Syntax::Json => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fluree_doc_model::budget::Limit;

    /// What `f` returns with the readers on this thread held to `memory`
    /// bytes, as `--max-memory` holds them.
    pub(crate) fn limited<R>(memory: u64, f: impl FnOnce() -> R) -> R {
        let mut limits = fluree_doc_model::budget::limits();
        limits.memory = memory;
        fluree_doc_model::budget::limited_to(limits, f)
    }

    /// A budget of `limit` bytes holding `record`, as [`read_within`]
    /// leaves the budget it read the record with.
    pub(crate) fn holding(record: &Record, limit: usize) -> Budget {
        let mut budget = Budget::of_bytes(limit);
        let _ = budget.record(record);
        budget
    }

    /// The limit a refusal names, when `r` is one.
    pub(crate) fn limit_of<T>(r: Result<T, RecordError>) -> Option<u64> {
        match r {
            Err(RecordError::TooLarge(e)) => Some(e.max()),
            _ => None,
        }
    }

    /// The refusal of a budget of `limit` bytes that blocks passed.
    pub(crate) fn too_large(limit: usize) -> RecordError {
        RecordError::TooLarge(TooLarge::new(
            Limit::Memory,
            limit as u64,
            "blocks of memory",
        ))
    }

    /// What [`read`] returns for `text`, or a failure when it takes more
    /// than `seconds`: on its own thread, so that a reading gone quadratic
    /// fails a test at the deadline rather than holding it for minutes.
    pub(crate) fn read_in(text: String, seconds: u64) -> Result<Record, RecordError> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(read(text.as_bytes())));
        rx.recv_timeout(std::time::Duration::from_secs(seconds))
            .unwrap_or_else(|_| panic!("not read in {seconds} s"))
    }

    fn utf16(text: &str) -> Vec<u8> {
        [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect()
    }

    #[test]
    fn a_file_is_read_by_what_it_holds() {
        let xml = utf16("\n<record><title>Éclair</title></record>");
        assert_eq!(sniff(&xml), Some(Sniffed::Record(Syntax::Xml)));
        assert_eq!(read(&xml).unwrap().first("title"), Some("Éclair"));
        assert_eq!(sniff(b"  {\"a\": 1}"), Some(Sniffed::Record(Syntax::Json)));
        assert_eq!(read(b"  {\"a\": 1}").unwrap().first("a"), Some("1"));
        assert_eq!(sniff(b"Plain text."), None);
        assert_eq!(sniff(b""), None);
        assert!(matches!(
            read(b"Plain text."),
            Err(RecordError::NotARecord(_))
        ));
    }

    // A page or a drawing is well-formed XML and no record: sniffed as the
    // document it is, and refused by the reader, in any encoding and past
    // a byte order mark.
    #[test]
    fn a_document_vocabulary_is_never_a_record() {
        let page = "<?xml version='1.0'?><html xmlns='http://www.w3.org/1999/xhtml'><body><p>Hi</p></body></html>";
        assert_eq!(
            sniff(&utf16(page)),
            Some(Sniffed::Document(Vocabulary::Xhtml))
        );
        let bom = [b"\xEF\xBB\xBF".as_slice(), page.as_bytes()].concat();
        assert_eq!(sniff(&bom), Some(Sniffed::Document(Vocabulary::Xhtml)));
        assert!(matches!(read(&bom), Err(RecordError::NotARecord(why)) if why.contains("XHTML")));
        let drawing = "<svg xmlns='http://www.w3.org/2000/svg'><title>A</title></svg>";
        assert_eq!(
            sniff(drawing.as_bytes()),
            Some(Sniffed::Document(Vocabulary::Svg))
        );
        assert!(matches!(
            read(drawing.as_bytes()),
            Err(RecordError::NotARecord(_))
        ));
        // A record whose root is named as a document's is still one.
        let article = b"<article><title>Floods</title></article>";
        assert_eq!(sniff(article), Some(Sniffed::Record(Syntax::Xml)));
        assert_eq!(read(article).unwrap().first("title"), Some("Floods"));
        let feed = b"<feed xmlns='http://www.w3.org/2005/Atom'><title>News</title></feed>";
        assert_eq!(sniff(feed), Some(Sniffed::Record(Syntax::Xml)));
    }

    #[test]
    fn an_asset_export_is_known_by_its_root_in_either_encoding() {
        let asset = "<?xml version='1.0' encoding='utf-16'?>\n<!-- export -->\n<AXFRoot>\
                     <MAObject mdclass=\"FEATURE\"><GUID>b-1</GUID></MAObject></AXFRoot>";
        assert_eq!(sniff(&utf16(asset)), Some(Sniffed::Record(Syntax::Axf)));
        assert_eq!(sniff(asset.as_bytes()), Some(Sniffed::Record(Syntax::Axf)));
        let r = read(&utf16(asset)).unwrap();
        assert_eq!((r.syntax, r.root.as_str()), (Syntax::Axf, "FEATURE"));
        assert_eq!(sniff(b"AXFRoot in plain text"), None);
    }

    #[test]
    fn an_asset_s_root_is_found_past_a_long_head() {
        // A comment of 200 KB before the root, as an export with a long
        // licence notice writes: past any head a reader might cut.
        let notice = "x".repeat(200_000);
        let asset = format!(
            "<?xml version='1.0'?>\n<!-- {notice} -->\n<AXFRoot>\
             <MAObject mdclass=\"FEATURE\"><GUID>b-1</GUID></MAObject></AXFRoot>"
        );
        assert_eq!(sniff(asset.as_bytes()), Some(Sniffed::Record(Syntax::Axf)));
        assert_eq!(sniff(&utf16(&asset)), Some(Sniffed::Record(Syntax::Axf)));
        assert_eq!(read(&utf16(&asset)).unwrap().syntax, Syntax::Axf);
    }

    // However long the prolog, a page is a document to `sniff` and to
    // `read` alike, never a record its paragraphs are fields of.
    #[test]
    fn a_document_past_a_long_prolog_is_still_a_document() {
        let notice = "x".repeat(200_000);
        let subset = format!("<!ENTITY notice \"{notice}\">");
        for prolog in [
            format!("<?xml version='1.0'?>\n<!-- {notice} -->\n"),
            format!("<!DOCTYPE html [ {subset} ]>\n"),
        ] {
            let page = format!(
                "{prolog}<html xmlns='http://www.w3.org/1999/xhtml'><body><p>Secret para</p></body></html>"
            );
            for bytes in [page.as_bytes().to_vec(), utf16(&page)] {
                assert_eq!(sniff(&bytes), Some(Sniffed::Document(Vocabulary::Xhtml)));
                assert!(
                    matches!(read(&bytes), Err(RecordError::NotARecord(why)) if why.contains("XHTML")),
                    "{:?}",
                    read(&bytes).map(|r| r.fields)
                );
            }
        }
    }

    // An RTF file opens with `{` and is no JSON: neither sniffed nor read
    // as a record, and refused as no record rather than malformed JSON.
    #[test]
    fn a_brace_alone_is_no_json() {
        let rtf = b"{\\rtf1\\ansi\\deff0 {\\fonttbl {\\f0 Times;}} Hello.}";
        assert_eq!(sniff(rtf), None);
        assert!(matches!(read(rtf), Err(RecordError::NotARecord(_))));
        assert_eq!(sniff(b"{}"), Some(Sniffed::Record(Syntax::Json)));
        assert_eq!(
            sniff(b"{ \r\n \"a\": 1}"),
            Some(Sniffed::Record(Syntax::Json))
        );
    }

    #[test]
    fn a_record_is_read_in_its_declared_encoding_or_refused() {
        let mut latin =
            b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><r><t>caf\xE9</t></r>".to_vec();
        assert_eq!(read(&latin).unwrap().first("t"), Some("café"));
        // Its one accented letter its last byte: still Latin-1, read whole,
        // not UTF-8 cut short as the head of a file may be.
        let last = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><r><t>caf</t></r>\xE9";
        assert_eq!(read(last).unwrap().first("t"), Some("caf"));
        assert!(decode_strict(last).unwrap().ends_with("</r>é"));
        // A UTF-8 file declaring Latin-1, cut inside its last character:
        // UTF-8 by its accents, and refused as cut, as it is without the
        // declaration, rather than read as `cafÃ©`.
        let cut = [
            "<?xml version='1.0' encoding='ISO-8859-1'?><r><t>café</t></r>".as_bytes(),
            b"\xC3",
        ]
        .concat();
        assert!(
            matches!(read(&cut), Err(RecordError::Malformed(m)) if m.contains("`ISO-8859-1`")),
            "{:?}",
            read(&cut)
        );
        assert!(matches!(
            read(&cut[cut.iter().position(|&b| b == b'>').unwrap() + 1..]),
            Err(RecordError::Malformed(_))
        ));

        // The declaration taken away: not UTF-8, and refused, not read
        // with its accents replaced.
        latin.drain(..latin.iter().position(|&b| b == b'>').unwrap() + 1);
        assert!(matches!(read(&latin), Err(RecordError::Malformed(_))));
        assert!(matches!(
            read(b"{\"t\": \"\xE9t\xE9\"}"),
            Err(RecordError::Malformed(_))
        ));
    }

    #[test]
    fn only_an_asset_has_a_default_reading() {
        let asset =
            read(b"<AXFRoot><MAObject mdclass=\"FEATURE\"><GUID>b</GUID></MAObject></AXFRoot>")
                .unwrap();
        assert!(default_plan(&asset).is_some());
        assert!(default_plan(&read(b"<r><a>1</a></r>").unwrap()).is_none());
        assert!(default_plan(&read(b"{\"a\": 1}").unwrap()).is_none());
    }

    #[test]
    fn what_the_reader_set_aside_of_the_file_is_said() {
        let r = read("<?xml version='1.0' encoding='ISO-8859-1'?><r><t>Éclair</t></r>".as_bytes())
            .unwrap();
        assert_eq!(r.first("t"), Some("Éclair"));
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        assert!(r.warnings[0].contains("`ISO-8859-1`"), "{:?}", r.warnings);
    }

    #[test]
    fn the_memory_limit_is_the_caller_s() {
        let xml = format!("<r><t>{}</t></r>", "x".repeat(1 << 20));
        assert!(read(xml.as_bytes()).is_ok());
        assert_eq!(
            read_within(xml.as_bytes(), &mut Budget::of_bytes(1 << 20)),
            Err(crate::tests::too_large(1 << 20))
        );
        assert!(read_within(xml.as_bytes(), &mut Budget::of_bytes(4 << 20)).is_ok());
        assert_eq!(
            read_within(b"{\"a\": [1, 2, 3]}", &mut Budget::of_bytes(64)),
            Err(crate::tests::too_large(64))
        );
        // Telling the head is charged too, before the record is read: a
        // record of a few hundred bytes is refused below it.
        let tiny = b"<r><a>1</a></r>";
        let head = head::most_held();
        assert_eq!(
            read_within(tiny, &mut Budget::of_bytes(head - 1)),
            Err(crate::tests::too_large(head - 1))
        );
        assert!(read_within(tiny, &mut Budget::of_bytes(2 * head)).is_ok());
    }

    /// One budget for the document, as every reader has: [`read`] reads
    /// within the limits in effect (`--max-memory`), no more than a share
    /// an outer document gives, and a refusal names the limit passed.
    #[test]
    fn a_record_is_read_within_the_documents_budget() {
        let xml = format!("<r><t>{}</t></r>", "x".repeat(1 << 20));
        let refused = limited(1 << 20, || read(xml.as_bytes()));
        assert_eq!(refused, Err(too_large(1 << 20)));
        let Err(RecordError::TooLarge(e)) = refused else {
            unreachable!()
        };
        assert_eq!((e.limit(), e.max()), (Limit::Memory, 1 << 20));
        assert_eq!(
            fluree_doc_model::budget::within(1 << 20, || read(xml.as_bytes())),
            Err(too_large(1 << 20))
        );
        assert!(limited(4 << 20, || read(xml.as_bytes())).is_ok());
        // The bound passed is the error's source, for a caller that says
        // which flag raises it.
        let e = read(b"<r><a>1</a></r>")
            .and_then(|_| read_within(xml.as_bytes(), &mut Budget::of_bytes(1 << 20)))
            .unwrap_err();
        let source = std::error::Error::source(&e).expect("a source");
        assert_eq!(
            source.downcast_ref::<TooLarge>().map(TooLarge::limit),
            Some(Limit::Memory)
        );
        assert!(e.to_string().starts_with("record too large: "), "{e}");
    }

    /// Read with a budget, a record stays spent in it at its footprint:
    /// what reading freed is given back, and a step after it spends on top
    /// of it. Refused, a step leaves the budget as it found it.
    #[test]
    fn a_record_read_stays_spent_at_its_footprint() {
        let files = [
            "<r><t a='1'>x</t><t>y</t><u><v>long value</v></u></r>".to_string(),
            r#"{"a": [1, 2, {"b": "c"}], "d": "e", "f": null}"#.to_string(),
            "<?xml version='1.0' encoding='windows-1252'?><r><t>caf</t></r>".to_string(),
            format!("<r>{}</r>", "<a><b>1</b></a>".repeat(1_000)),
        ];
        for file in &files {
            let mut budget = Budget::of_bytes(64 << 20);
            let record = read_within(file.as_bytes(), &mut budget).unwrap();
            assert_eq!(budget.spent(), record_footprint(&record), "{file}");
            // Its groups and tables, on the same budget, on top of it.
            let before = budget.spent();
            let groups = groups_within(&record, &mut budget).unwrap();
            assert_eq!(budget.spent(), before + groups_footprint(&groups), "{file}");
            let read = budget.spent();
            tables_within(&record, &groups, &mut budget).unwrap();
            assert!(budget.spent() > read, "{file}");
            // Refused part way, each step leaves the budget as it was.
            for left in [0, 64, 1 << 10] {
                let mut short = Budget::of_bytes(read + left);
                short.charge(read).unwrap();
                if tables_within(&record, &groups, &mut short).is_err() {
                    assert_eq!(short.spent(), read, "{file} at {left}");
                }
                let mut short = Budget::of_bytes(left);
                if read_within(file.as_bytes(), &mut short).is_err() {
                    assert_eq!(short.spent(), 0, "{file} at {left}");
                }
            }
        }
    }

    /// Every block reading a file takes, from telling its encoding and its
    /// head to the warning heading the record, is charged before it is
    /// made: at whatever limit, refused or not, the blocks counted never
    /// pass it.
    #[test]
    fn reading_a_file_never_holds_past_its_limit() {
        let mut latin = b"<?xml version='1.0' encoding='ISO-8859-1'?><r><t>caf".to_vec();
        latin.extend(b"\xE9</t></r>");
        let files = [
            "<?xml version='1.0' encoding='windows-1252'?><r><t>Éclair</t></r>"
                .as_bytes()
                .to_vec(),
            latin,
            utf16("<r a='1'><t>Éclair</t></r>"),
            b"{\"a\": {\"b\": [1, 2]}}".to_vec(),
        ]
        .into_iter()
        // A label of a kilobyte, as long as a declaration read holds: the
        // error quoting it is written into a block grown twice, both held
        // while it grows.
        .chain(
            (990..=1_010)
                .step_by(4)
                .map(|n| format!("<?xml encoding='{}'?><r/>", "x".repeat(n)).into_bytes()),
        );
        for file in files {
            // Whether the file was read or refused for what it holds, not
            // for the limit; and the most held reading it.
            let peak = |limit: usize| {
                crate::counting::peak_of(|| {
                    !matches!(
                        read_within(&file, &mut Budget::of_bytes(limit)),
                        Err(RecordError::TooLarge(_))
                    )
                })
            };
            let least = (0..1 << 16).step_by(8).find(|&l| peak(l).0).unwrap();
            for limit in (0..least + 256).step_by(8) {
                let (_, held) = peak(limit);
                assert!(held <= limit, "{held} past {limit}");
            }
        }
    }

    /// Text that is malformed, its error quoting a name or a token of 20
    /// kB: the message holds the first characters of it, and making it
    /// holds no more than the limit, at whatever limit.
    #[test]
    fn a_refusal_quotes_little_and_holds_no_more_than_the_limit() {
        let long = |c: &str| c.repeat(20_000);
        let (a, b, x) = (long("a"), long("b"), long("x"));
        let files = [
            // An end tag closing nothing, past the root and with no root.
            format!("<r/></{x}>"),
            format!("</{x}>"),
            // An end tag closing another element than the one open.
            format!("<r><{a}></{b}></r>"),
            format!("<r><{a}><c></c></{b}></r>"),
            // One closing another, named in characters of two bytes: the
            // quote is cut by characters, not bytes.
            format!("<r><x{}></b></r>", long("é")),
            // An element never closed.
            format!("<r><{a}>"),
            // In an asset export, by the same check.
            format!("<AXFRoot><MAObject mdclass=\"P\"></{x}></AXFRoot>"),
            format!("<AXFRoot></AXFRoot></{x}>"),
            // A token that opens like a number and is not one.
            format!("{{\"a\": 0{}}}", long("-")),
        ];
        for file in &files {
            let message = match read(file.as_bytes()) {
                Err(RecordError::Malformed(m)) => m,
                other => panic!("{other:?} for {}", &file[..30]),
            };
            assert!(message.len() <= 300, "{message}");
            assert!(message.contains("…"), "{message}");
            let peak = |limit: usize| {
                crate::counting::peak_of(|| {
                    !matches!(
                        read_within(file.as_bytes(), &mut Budget::of_bytes(limit)),
                        Err(RecordError::TooLarge(_))
                    )
                })
            };
            let least = (0..1 << 24).step_by(4_096).find(|&l| peak(l).0).unwrap();
            for limit in (0..least + 8_192).step_by(64) {
                let (_, held) = peak(limit);
                assert!(held <= limit, "{held} past {limit} for {}", &file[..30]);
            }
        }
        // A message is cut at its bound, at a character's start, however
        // long what it is given.
        let cut = record::malformed(format_args!("{}", "é".repeat(record::MALFORMED)));
        let RecordError::Malformed(m) = cut else {
            unreachable!()
        };
        assert!(m.len() <= record::MALFORMED && m.len() > record::MALFORMED - 2);
        assert_eq!(m.capacity(), record::MALFORMED);
        // Its bound inside a character: the cut is at the character's start.
        let cut = record::malformed(format_args!("x{}", "é".repeat(record::MALFORMED)));
        let RecordError::Malformed(m) = cut else {
            unreachable!()
        };
        assert_eq!(m.len(), record::MALFORMED - 1);
    }

    /// The warning a declaration set aside makes is charged with the
    /// record, and so is the list of warnings it heads: what reading a
    /// file costs is what the same file without the declaration does, and
    /// those two blocks.
    #[test]
    fn the_warning_heading_a_record_is_charged() {
        let spent = |file: &str| {
            let mut budget = Budget::unbounded();
            let r = read_into(file.as_bytes(), &mut budget).unwrap();
            (budget.spent(), r)
        };
        let (plain, r) = spent("<?xml version='1.0'?><r><t>Éclair</t></r>");
        assert!(r.warnings.is_empty());
        let (warned, r) =
            spent("<?xml version='1.0' encoding='windows-1252'?><r><t>Éclair</t></r>");
        assert_eq!(r.warnings.len(), 1);
        let blocks = record::heap(r.warnings[0].capacity())
            + record::heap(r.warnings.capacity() * std::mem::size_of::<String>());
        assert_eq!(warned, plain + blocks);
    }
}
