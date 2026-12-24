//! Where a file goes once its kind is told ([`detect`](fn@crate::detect)): a record or a
//! media asset to the record reader (`fluree-doc-record`), an XML file in a
//! document vocabulary to the reader of that vocabulary, or the reader of
//! its kind.
//!
//! Records are not a [`Kind`]: whether an `.xml` or `.json` file is one
//! depends on the caller holding a reading plan, which says which of its
//! fields are text, and without one on the PDF reader refusing it first
//! (what `fdoc convert` read before it read records is read as before).
//! Their reading is the caller's, with `fluree_doc_record` and its plan, as
//! a PDF's, an image's or an e-mail's is with their own crates.

use std::path::Path;

use fluree_doc_record::{Sniffed, Syntax, Vocabulary};

use crate::detect::{by_signature, Hint, Kind};

/// Where a file of a [`Kind`] goes, among the kinds a record may be told
/// from ([`route`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The record reader (`fluree_doc_record`): a media asset, or an XML or
    /// JSON record.
    Record,
    /// The reader of the XML document vocabulary it is written in, or a
    /// refusal saying what it is.
    XmlDocument(Vocabulary),
    /// The reader of its kind.
    Kind,
}

/// Where the file `hint` names, holding `data`, of `kind` ([`detect`](fn@crate::detect)),
/// goes, with a reading plan given or not (`planned`): [`Route`].
///
/// A transcript, a message, a web archive (which was read as a message
/// before it had a reader of its own), an image, an XPS document and a
/// format no reader reads go to their readers (or their refusal) first,
/// plan or not.
/// A file whose signature names its format (a PDF, a DOCX, ...) goes to the
/// reader of its kind, whatever its name and plan.
///
/// With no reading plan (`planned` false), a file goes where `fdoc convert`
/// sent it before it read records: to the reader of its kind. Only a file
/// sent to the PDF reader, by its name or by default, may be named a record
/// here, and a caller that reads PDFs gives it to the PDF reader first, as
/// `fdoc convert` does: what that reader takes is read as before, and only
/// what it refuses is read as a record. A media asset is read by its
/// default plan, an XML or JSON record is refused with a word on how to
/// give a plan, and an XML document is said to be what it is.
///
/// With a plan, the caller said it reads records. A media asset by its
/// content: exports are named `.axf`, which no system has a type for. A
/// record by its name: `.xml` and `.json` hold documents only when a plan
/// says which of their fields are text. An `.xml` file in a document
/// vocabulary (an XHTML page) is a document, whatever a plan says.
/// Standard input (no name, or `-`) has no name to say what it is: it is a
/// record when it opens like one and does not read as a web page, told by
/// whole tag names outside CDATA sections and comments ([`web_page`]): a
/// record with an `<htmlBody>` field, or carrying HTML in CDATA, is a
/// record, and so is an XML record whose root is no HTML element
/// (`<story>`) even when it holds a `<table>`; a fragment opening on an
/// HTML element and holding one is read as HTML, as a page that declares
/// itself one (`<!DOCTYPE html>`) is.
pub fn route(data: &[u8], hint: &Hint, kind: Kind, planned: bool) -> Route {
    let read_first = matches!(
        kind,
        Kind::Transcript
            | Kind::Email
            | Kind::Mhtml
            | Kind::Image
            | Kind::Media
            | Kind::Xps
            | Kind::Unsupported
    );
    if read_first || (!planned && kind != Kind::Pdf) || by_signature(data).is_some() {
        return Route::Kind;
    }
    let sniffed = fluree_doc_record::sniff(data);
    let unnamed = hint.is_unnamed();
    if sniffed == Some(Sniffed::Record(Syntax::Axf)) || hint.names_an_asset() {
        return Route::Record;
    }
    let page = || web_page(data);
    let record_root =
        || !fluree_doc_record::root_name(data).is_some_and(|name| is_html_element(&name));
    match sniffed {
        Some(Sniffed::Document(vocabulary))
            if hint.names_a_record() || (unnamed && page().is_none()) =>
        {
            Route::XmlDocument(vocabulary)
        }
        Some(Sniffed::Record(syntax))
            if unnamed
                && match page() {
                    None => true,
                    Some(WebPage::Holds) => syntax == Syntax::Xml && record_root(),
                    Some(WebPage::Declared) => false,
                } =>
        {
            Route::Record
        }
        _ if hint.names_a_record() => Route::Record,
        _ => Route::Kind,
    }
}

/// Why standard input reads as a web page, for [`route`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WebPage {
    /// It opens with an HTML doctype.
    Declared,
    /// It is markup holding an `html` or a `table` element.
    Holds,
}

/// Whether standard input holding `data` reads as a web page, and why, for
/// [`route`]: as [`detect`](fn@crate::detect) tells one, a doctype, an `html` element, or
/// markup holding one or a table within its first kilobyte, but by whole
/// tag names (`<table>`, not `<tableOfContents>`), and not counting the
/// markup of a CDATA section or a comment, where a record carries a page
/// as a field's text.
fn web_page(data: &[u8]) -> Option<WebPage> {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let start = data
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(data.len());
    let head = data[start..data.len().min(start + 1024)].to_ascii_lowercase();
    // A tag `name` at `at`, ended by whitespace, `>` or `/`.
    let tag = |at: usize, name: &[u8]| {
        head[at..].starts_with(name)
            && head
                .get(at + name.len())
                .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
    };
    if tag(0, b"<!doctype html") {
        return Some(WebPage::Declared);
    }
    if !head.starts_with(b"<") {
        return None;
    }
    let past = |from: usize, end: &[u8]| {
        head[from..]
            .windows(end.len())
            .position(|w| w == end)
            .map_or(head.len(), |at| from + at + end.len())
    };
    let mut at = 0;
    while at < head.len() {
        at = if head[at..].starts_with(b"<![cdata[") {
            past(at + 9, b"]]>")
        } else if head[at..].starts_with(b"<!--") {
            past(at + 4, b"-->")
        } else if tag(at, b"<html") || tag(at, b"<table") {
            return Some(WebPage::Holds);
        } else {
            at + 1
        };
    }
    None
}

/// Whether an element named `name` (its prefix aside, any case) is one of
/// HTML's, as a fragment of a web page opens with one.
pub fn is_html_element(name: &str) -> bool {
    // The WHATWG index of elements, and the obsolete ones a page may still
    // hold (its "Non-conforming features").
    const ELEMENTS: &str = "a abbr address area article aside audio b base bdi bdo \
        blockquote body br button canvas caption cite code col colgroup data datalist dd del \
        details dfn dialog div dl dt em embed fieldset figcaption figure footer form h1 h2 \
        h3 h4 h5 h6 head header hgroup hr html i iframe img input ins kbd label legend li \
        link main map mark math menu meta meter nav noscript object ol optgroup option \
        output p picture pre progress q rp rt ruby s samp script search section select \
        selectedcontent slot small source span strong style sub summary sup svg table tbody \
        td template textarea tfoot th thead time title tr track u ul var video wbr \
        acronym applet basefont bgsound big blink center dir font frame frameset isindex \
        keygen listing marquee menuitem multicol nextid nobr noembed noframes param \
        plaintext rb rtc spacer strike tt xmp";
    let local = name.rsplit(':').next().unwrap_or(name);
    ELEMENTS
        .split_ascii_whitespace()
        .any(|e| e.eq_ignore_ascii_case(local))
}

/// Whether `data` is a media asset export, by its root element
/// (`AXFRoot`), whatever its name.
pub fn holds_an_asset(data: &[u8]) -> bool {
    fluree_doc_record::sniff(data) == Some(Sniffed::Record(Syntax::Axf))
}

impl Hint<'_> {
    /// Whether the file is named as a media asset export: `.axf`.
    pub fn names_an_asset(&self) -> bool {
        self.has_extension(&["axf"])
    }

    /// Whether the file is named as a record: `.xml` or `.json`. These name
    /// every kind of data, and only a reading plan says that they hold
    /// documents.
    pub fn names_a_record(&self) -> bool {
        self.has_extension(&["xml", "json"])
    }

    /// Whether the file has no name to say what it is: none, or `-`, the
    /// name standard input goes by.
    pub(crate) fn is_unnamed(&self) -> bool {
        self.name.is_none_or(|n| n == Path::new("-"))
    }

    fn has_extension(&self, extensions: &[&str]) -> bool {
        self.name
            .and_then(Path::extension)
            .and_then(|x| x.to_str())
            .is_some_and(|x| extensions.iter().any(|e| x.eq_ignore_ascii_case(e)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect;

    /// The kind [`detect`] tells for a file named `path` holding `data`.
    fn input_kind(path: &Path, data: &[u8]) -> Kind {
        detect(data, &Hint::named(path))
    }

    /// [`route`] for a file of the kind [`detect`] tells, as `fdoc convert`
    /// calls it.
    fn routed(path: &Path, data: &[u8], planned: bool) -> Route {
        let hint = Hint::named(path);
        route(data, &hint, detect(data, &hint), planned)
    }

    /// Standard input that reads as a web page goes to the HTML reader,
    /// whatever root it opens on; a record on it, to the record reader.
    #[test]
    fn a_web_page_on_standard_input_is_routed_as_one() {
        let stdin = Path::new("-");
        for page in [
            &b"<table><tr><td>a</td></tr></table>"[..],
            b"<body><p>x</p><table></table></body>",
            b"<!-- export --><div><table><tr><td>Q3</td></tr></table></div>",
            b"<html><body><p>x</p></body></html>",
            b"<article><p>x</p><table class=\"t\"></table></article>",
        ] {
            assert_eq!(input_kind(stdin, page), Kind::Html);
            // A fragment opens on an HTML element: a plan does not make it
            // a record.
            for planned in [false, true] {
                assert_eq!(
                    routed(stdin, page, planned),
                    Route::Kind,
                    "{}",
                    String::from_utf8_lossy(page)
                );
            }
        }
        for planned in [false, true] {
            assert_eq!(
                routed(stdin, b"<record><id>7</id></record>", planned),
                Route::Record
            );
            assert_eq!(routed(stdin, br#"{"id": 7}"#, planned), Route::Record);
        }
        // Named, a record is one by its name, with a plan.
        let named = Path::new("page.xml");
        let page = b"<table><tr><td>a</td></tr></table>";
        assert_eq!(routed(named, page, true), Route::Record);
    }

    /// With no plan, a file goes to the reader `convert` gave it before it
    /// read records, whatever it holds: a page that is a record's shape
    /// (`<record>` holding `<htmlBody>`, `<story>` holding a `<table>`),
    /// a fragment whose `<table` is in a comment, CDATA or a longer name,
    /// an HTML page named `.xml`, JSON that reads as delimited text. Only
    /// what was read as a PDF by default is looked at as a record.
    #[test]
    fn without_a_plan_a_file_goes_where_it_went_before_records() {
        let stdin = Path::new("-");
        let edge = format!(
            "<div><p>{}</p><table><tr><td>Edge cell.</td></tr></table></div>",
            "x".repeat(1006)
        );
        assert_eq!(edge.find("<table").unwrap() + "<table".len(), 1024);
        // What a plan reads as a record, and what it reads as a page.
        for (data, planned) in [
            (
                "<div><!--[if mso]><table><tr><td><![endif]--><p>Hello from Outlook.</p>\
                 <!--[if mso]></td></tr></table><![endif]--></div>",
                Route::Record,
            ),
            (
                "<!--[if mso]><html><![endif]--><div><p>Hello.</p></div>",
                Route::Record,
            ),
            (
                "<div><!-- <table> old layout --><p>Hello world.</p></div>",
                Route::Record,
            ),
            (
                "<div><table-wrapper><p>Hello world.</p></table-wrapper></div>",
                Route::Record,
            ),
            (
                "<div><![CDATA[ <table> ]]><p>Hello world.</p></div>",
                Route::Record,
            ),
            (edge.as_str(), Route::Record),
            (
                "<html-include src=x></html-include><p>Hello world.</p>",
                Route::Record,
            ),
            (
                "<record><title>T</title><htmlBody>x</htmlBody><body>B</body></record>",
                Route::Record,
            ),
            (
                "<story><title>T</title><content><table><tr><td>9</td></tr></table>\
                 </content></story>",
                Route::Record,
            ),
            (
                "<ns:story xmlns:ns=\"urn:x\"><ns:t><html>x</html></ns:t></ns:story>",
                Route::Record,
            ),
            (
                "<article><p>x</p><table><tr><td>9</td></tr></table></article>",
                Route::Kind,
            ),
        ] {
            assert_eq!(input_kind(stdin, data.as_bytes()), Kind::Html, "{data}");
            assert_eq!(routed(stdin, data.as_bytes(), false), Route::Kind, "{data}");
            assert_eq!(routed(stdin, data.as_bytes(), true), planned, "{data}");
        }
        // Named `.xml` or `.json`: by its name with a plan, by its content
        // without one.
        let xhtml = "<html xmlns='http://www.w3.org/1999/xhtml'><body><p>x</p></body></html>";
        let json = "{\"a\": 1, \"b\": 2}\n{\"c\": 3, \"d\": 4}\n";
        for (name, data, kind, planned) in [
            (
                "f.xml",
                "<font><table><tr><td>a</td></tr></table></font>",
                Kind::Html,
                Route::Record,
            ),
            (
                "f.xml",
                xhtml,
                Kind::Html,
                Route::XmlDocument(fluree_doc_record::Vocabulary::Xhtml),
            ),
            ("f.json", json, Kind::Csv, Route::Record),
        ] {
            let path = Path::new(name);
            assert_eq!(input_kind(path, data.as_bytes()), kind, "{data}");
            assert_eq!(routed(path, data.as_bytes(), false), Route::Kind, "{data}");
            assert_eq!(routed(path, data.as_bytes(), true), planned, "{data}");
        }
    }

    /// A file whose signature names its format is read by its kind's
    /// reader, whatever its name, plan or not: a PDF, a Word file, a
    /// workbook, an RTF document named `.xml`, `.json` or `.axf`.
    #[test]
    fn a_signature_wins_over_a_record_name_with_a_plan_too() {
        let docx = {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            z.start_file("_rels/.rels", zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(
                &mut z,
                b"<Relationships><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/\
                  officeDocument/2006/relationships/officeDocument\" \
                  Target=\"word/document.xml\"/></Relationships>",
            )
            .unwrap();
            z.finish().unwrap().into_inner()
        };
        for (data, kind) in [
            (&b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n"[..], Kind::Pdf),
            (&docx[..], Kind::Docx),
            (b"{\\rtf1\\ansi x}", Kind::Rtf),
        ] {
            for name in ["f.xml", "f.json", "f.axf", "-"] {
                let path = Path::new(name);
                assert_eq!(input_kind(path, data), kind, "{name}");
                for planned in [false, true] {
                    assert_eq!(routed(path, data, planned), Route::Kind, "{name} {kind:?}");
                }
            }
        }
    }

    /// With no plan, only a file sent to the PDF reader (by its name or by
    /// default) is named a record: a record, a document saying what it is,
    /// an asset. `convert` gives it to the PDF reader first, which may
    /// salvage it: a header after a prefix with no binary line, objects
    /// with no header.
    #[test]
    fn without_a_plan_only_what_no_reader_took_is_looked_at_as_a_record() {
        let stdin = Path::new("-");
        for (name, data, route) in [
            (
                "-",
                &b"<record><title>T</title><body>B</body></record>"[..],
                Route::Record,
            ),
            (
                "-",
                b"<article><title>T</title><body>B</body></article>",
                Route::Record,
            ),
            ("-", br#"{"title": "T"}"#, Route::Record),
            (
                "-",
                b"<svg xmlns='http://www.w3.org/2000/svg'><title>A</title></svg>",
                Route::XmlDocument(fluree_doc_record::Vocabulary::Svg),
            ),
            ("f.xml", b"<record><id>7</id></record>", Route::Record),
            ("f.axf", b"<x/>", Route::Record),
            ("-", b"plain words", Route::Kind),
            // Sent to the PDF reader all the same: it is given them first.
            (
                "f.xml",
                b"junk\n%PDF-1.4\n%\xE2\xE3\xCF\xD3\n",
                Route::Record,
            ),
            (
                "f.json",
                b"1 0 obj << /Type /Catalog >> endobj",
                Route::Record,
            ),
        ] {
            let path = Path::new(name);
            assert_eq!(input_kind(path, data), Kind::Pdf, "{name}");
            assert_eq!(
                routed(path, data, false),
                route,
                "{}",
                String::from_utf8_lossy(data)
            );
        }
        assert_eq!(input_kind(stdin, b"<x/>"), Kind::Pdf);
    }

    /// With a plan, a record on standard input is told from a web page by
    /// whole tag names outside CDATA and comments, and by a root that is no
    /// HTML element: it is read by the plan, not fused as a page.
    #[test]
    fn a_record_on_standard_input_is_not_taken_for_a_web_page() {
        let stdin = Path::new("-");
        for body in [
            // Field names that open like HTML's.
            "<title>Budget vote</title><htmlBody>x</htmlBody><body>The council voted.</body>",
            "<title>Budget vote</title><tableOfContents>1</tableOfContents>\
             <body>The council voted.</body>",
            // HTML in CDATA or in a comment is a field's text, not markup.
            "<title>Budget vote</title><body><![CDATA[<p>The council voted.</p>\
             <table><tr><td>9</td></tr></table>]]></body>",
            "<!-- <html> --><body>The council voted.</body>",
        ] {
            for root in ["record", "article"] {
                let record = format!("<{root}>{body}</{root}>");
                assert_eq!(
                    routed(stdin, record.as_bytes(), true),
                    Route::Record,
                    "{record}"
                );
            }
        }
        // A table as markup in a record whose root is no HTML element.
        for record in [
            &b"<story><title>Budget vote</title><content><table><tr><td>9</td></tr>\
               </table></content></story>"[..],
            b"<ns:story xmlns:ns=\"urn:x\"><ns:t><html>x</html></ns:t></ns:story>",
        ] {
            let text = String::from_utf8_lossy(record);
            assert_eq!(routed(stdin, record, true), Route::Record, "{text}");
        }
        // A page that declares itself one is one.
        let declared = b"<!DOCTYPE html>\n<story><table></table></story>";
        assert_eq!(routed(stdin, declared, true), Route::Kind);
        // A tag name is whole when whitespace, `>` or `/` ends it.
        for page in [
            &b"<table/>"[..],
            b"<div><table\n>x</table></div>",
            b"<html lang=\"en\">",
        ] {
            assert_eq!(
                web_page(page),
                Some(WebPage::Holds),
                "{}",
                String::from_utf8_lossy(page)
            );
        }
        for record in [&b"<tables>x</tables>"[..], b"<a><htmlx/></a>", b"<a><table"] {
            assert_eq!(
                web_page(record),
                None,
                "{}",
                String::from_utf8_lossy(record)
            );
        }
        assert!(is_html_element("H1") && is_html_element("x:div"));
        assert!(!is_html_element("story") && !is_html_element("htmlBody"));
    }

    /// HTML's elements are those of the WHATWG index and its obsolete
    /// ones: a fragment opening on `<svg>`, `<math>` or `<nobr>` is HTML.
    #[test]
    fn html_s_elements_include_the_embedded_and_the_obsolete() {
        for name in [
            "svg",
            "math",
            "nobr",
            "marquee",
            "acronym",
            "noframes",
            "xmp",
            "search",
            "selectedcontent",
            "blink",
            "plaintext",
        ] {
            assert!(is_html_element(name), "{name}");
        }
        for name in ["record", "story", "image", "html-include"] {
            assert!(!is_html_element(name), "{name}");
        }
        let stdin = Path::new("-");
        for fragment in [
            &b"<svg><title>Logo</title></svg><table><tr><td>Svg cell.</td></tr></table>"[..],
            b"<math><mi>x</mi></math><table><tr><td>Math cell.</td></tr></table>",
            b"<nobr><table><tr><td>Nobr cell.</td></tr></table></nobr>",
        ] {
            assert_eq!(
                routed(stdin, fragment, true),
                Route::Kind,
                "{}",
                String::from_utf8_lossy(fragment)
            );
        }
    }
}
