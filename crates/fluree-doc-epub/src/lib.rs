//! EPUB to DoCO-typed document elements.
//!
//! An EPUB is a zip whose first entry, `mimetype`, says
//! `application/epub+zip`. `META-INF/container.xml` names its package
//! document (the OPF), and the package lists what the book holds (its
//! manifest), what it declares about itself (its metadata) and the order it
//! is read in (its spine). Each item of the spine is an XHTML document, so
//! the book is read as its spine's pages are, one after another, by the HTML
//! reader ([`fluree_doc_html`]): headings, lists, tables and links come out
//! as they do from a web page, and a heading shown by keyword and number
//! (`CHAPTER IV`) is read as one there too.
//!
//! * **Reading order** is the spine's. An item marked `linear="no"` (a
//!   footnote page, a pop-up a book links to) is auxiliary content the
//!   reading order skips, as reading systems skip it, and is left out. A
//!   spine item that is not (X)HTML (an SVG page, an image) has no text to
//!   read, and is left out too; so is one the manifest does not hold or the
//!   archive does not.
//! * **Ids** are renumbered across the book (`elem-00001`, …), and an
//!   element's reference to another (`continues`) follows its element.
//! * **Metadata**: the first `dc:title` is the title, each `dc:creator` a
//!   creator, `dc:date` the creation date and `dcterms:modified` the
//!   modification date, each date left out where it is not a real one.
//! * **Provenance** is `epub`; the evidence is the HTML reader's.
//!
//! No geometry and no pages: `bbox` is `None` and `page` is 0, as for HTML.
//! A book's text projection is its pages' projections, in spine order.
//!
//! **Bounds.** Every page is read within one budget, the book's
//! ([`Budget`]): each part's bytes are spent before they are inflated whole,
//! and each page's elements as the HTML reader makes them. The container and
//! package documents are read at most [`MAX_XML_BYTES`] each, and at most
//! [`MAX_SPINE_ITEMS`] pages are read.

use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_model::{DocumentInfo, Element};
use fluree_doc_ooxml::{attr, local, resolve_part, Package, MAX_XML_BYTES};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;

/// The most spine items a book is read from. A novel has a few dozen; the
/// bound stops a package that lists millions of entries costing a part's
/// lookup each before its budget is spent.
pub const MAX_SPINE_ITEMS: usize = fluree_doc_model::budget::scaled(100_000) as usize;

/// Why an EPUB was not read.
#[derive(Debug)]
pub enum EpubError {
    /// Not a readable zip, as the archive says.
    Zip(String),
    /// No `META-INF/container.xml`, or one that names no package document.
    NoContainer,
    /// The package document is missing or does not parse.
    Package(String),
    /// Past the document's budget.
    TooLarge(TooLarge),
}

impl std::fmt::Display for EpubError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EpubError::Zip(e) => write!(f, "not a readable EPUB archive: {e}"),
            EpubError::NoContainer => {
                f.write_str("not an EPUB: META-INF/container.xml names no package document")
            }
            EpubError::Package(e) => write!(f, "EPUB package document: {e}"),
            EpubError::TooLarge(e) => write!(f, "EPUB too large: {e}"),
        }
    }
}

impl std::error::Error for EpubError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            EpubError::TooLarge(e) => Some(e),
            _ => None,
        }
    }
}

impl From<TooLarge> for EpubError {
    fn from(e: TooLarge) -> Self {
        EpubError::TooLarge(e)
    }
}

/// Whether `bytes` are an EPUB: a zip whose `mimetype` entry says
/// `application/epub+zip`.
pub fn is_epub(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"PK") {
        return false;
    }
    let Ok(mut pkg) = Package::open(bytes) else {
        return false;
    };
    pkg.read_bytes("mimetype", 256)
        .is_ok_and(|m| String::from_utf8_lossy(&m).trim() == "application/epub+zip")
}

/// The book's pages as elements, in reading order.
pub fn parse(bytes: &[u8]) -> Result<Vec<Element>, EpubError> {
    parse_with_info(bytes).map(|(elements, _)| elements)
}

/// [`parse`], and what the package declares about the book.
pub fn parse_with_info(bytes: &[u8]) -> Result<(Vec<Element>, DocumentInfo), EpubError> {
    parse_within(bytes, &mut Budget::default())
}

/// [`parse_with_info`], spending from `budget`, the book's.
pub fn parse_within(
    bytes: &[u8],
    budget: &mut Budget,
) -> Result<(Vec<Element>, DocumentInfo), EpubError> {
    let mut pkg = Package::open(bytes).map_err(EpubError::Zip)?;
    let container = pkg
        .read_capped("META-INF/container.xml", MAX_XML_BYTES)
        .map_err(EpubError::Package)?
        .ok_or(EpubError::NoContainer)?;
    let opf_path = rootfile(&container).ok_or(EpubError::NoContainer)?;
    let opf = pkg
        .read_capped(&opf_path, MAX_XML_BYTES)
        .map_err(EpubError::Package)?
        .ok_or_else(|| EpubError::Package(format!("{opf_path}: not in the archive")))?;
    let book = package(&opf);
    let dir = opf_path.rsplit_once('/').map_or("", |(d, _)| d);
    let mut elements: Vec<Element> = Vec::new();
    for idref in book.spine.iter().take(MAX_SPINE_ITEMS) {
        let Some(item) = book.manifest.get(idref) else {
            continue;
        };
        if !is_html(&item.media_type) {
            continue;
        }
        let part = resolve_part(dir, &percent_decoded(&item.href));
        let Some(page) = pkg.read_bytes_within(&part, budget)? else {
            continue;
        };
        let src = fluree_doc_html::decode(&page);
        drop(page);
        // XML, whatever its media type says: EPUB has no other HTML.
        let src = fluree_doc_html::xhtml(&src, budget)?;
        let mut read = fluree_doc_html::parse_within(&src, budget)?;
        append(&mut elements, &mut read);
    }
    for e in &mut elements {
        e.provenance = "epub";
    }
    Ok((elements, book.info))
}

/// Whether a manifest item's media type is a page the HTML reader reads.
fn is_html(media_type: &str) -> bool {
    matches!(
        media_type.trim().to_ascii_lowercase().as_str(),
        "application/xhtml+xml" | "text/html"
    )
}

/// `read`'s elements after `elements`, their ids renumbered after the
/// book's and each reference to one of them (`continues`) following it.
fn append(elements: &mut Vec<Element>, read: &mut Vec<Element>) {
    let base = elements.len();
    let renamed: HashMap<String, String> = read
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), id(base + i)))
        .collect();
    for (i, e) in read.iter_mut().enumerate() {
        e.id = id(base + i);
        e.continues = e.continues.take().and_then(|c| renamed.get(&c).cloned());
    }
    elements.append(read);
}

fn id(i: usize) -> String {
    format!("elem-{:05}", i + 1)
}

/// The package document's path, from the first `rootfile` of
/// `container.xml` whose media type is a package's (or that names none).
fn rootfile(container: &str) -> Option<String> {
    let mut r = Reader::from_str(container);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if local(e.name().as_ref()) == "rootfile" => {
                let typed = attr(&e, "media-type")
                    .is_none_or(|t| t.trim() == "application/oebps-package+xml");
                if let (Some(path), true) = (attr(&e, "full-path"), typed) {
                    let path = percent_decoded(path.trim());
                    if !path.is_empty() {
                        return Some(path.trim_start_matches('/').to_string());
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

/// A manifest item: where it is, relative to the package document, and what
/// it is.
struct Item {
    href: String,
    media_type: String,
}

/// What a package document lists: its items by id, its spine's linear items
/// by id in reading order, and what it declares about the book.
#[derive(Default)]
struct Book {
    manifest: HashMap<String, Item>,
    spine: Vec<String>,
    info: DocumentInfo,
}

/// Read a package document. A document that stops parsing keeps what was
/// read before it.
fn package(opf: &str) -> Book {
    let mut book = Book::default();
    let mut r = Reader::from_str(opf);
    // The metadata element being read, by local name, and its text so far,
    // with the `property` a `meta` names.
    let mut field: Option<(String, Option<String>, String)> = None;
    let mut in_metadata = false;
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => {
                let name = local(e.name().as_ref()).to_string();
                if name == "metadata" {
                    in_metadata = true;
                } else if in_metadata {
                    field = Some((name, attr(&e, "property"), String::new()));
                } else {
                    item(&mut book, &name, &e);
                }
            }
            Ok(Event::Empty(e)) => {
                let name = local(e.name().as_ref()).to_string();
                if !in_metadata {
                    item(&mut book, &name, &e);
                }
            }
            Ok(Event::Text(t)) => {
                if let Some((_, _, text)) = field.as_mut() {
                    text.push_str(&t.unescape().unwrap_or_default());
                }
            }
            Ok(Event::CData(c)) => {
                if let Some((_, _, text)) = field.as_mut() {
                    text.push_str(&String::from_utf8_lossy(&c));
                }
            }
            Ok(Event::End(e)) => {
                if local(e.name().as_ref()) == "metadata" {
                    in_metadata = false;
                }
                if let Some((name, property, text)) = field.take() {
                    declare(&mut book.info, &name, property.as_deref(), &text);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    book
}

/// A manifest `item` or a spine `itemref`, taken into `book`.
fn item(book: &mut Book, name: &str, e: &quick_xml::events::BytesStart<'_>) {
    match name {
        "item" => {
            if let (Some(id), Some(href)) = (attr(e, "id"), attr(e, "href")) {
                let media_type = attr(e, "media-type").unwrap_or_default();
                book.manifest.insert(id, Item { href, media_type });
            }
        }
        "itemref" => {
            let linear = attr(e, "linear").is_none_or(|l| l.trim() != "no");
            if let (Some(idref), true) = (attr(e, "idref"), linear) {
                book.spine.push(idref);
            }
        }
        _ => {}
    }
}

/// One metadata element's text, taken into `info`.
fn declare(info: &mut DocumentInfo, name: &str, property: Option<&str>, text: &str) {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return;
    }
    match (name, property) {
        ("title", _) if info.title.is_none() => info.title = Some(text),
        ("creator", _) => info.creators.push(text),
        ("date", _) if info.created.is_none() => {
            info.created = fluree_doc_model::xsd_date_time(&text)
        }
        ("meta", Some("dcterms:modified")) => {
            info.modified = fluree_doc_model::xsd_date_time(&text)
        }
        _ => {}
    }
}

/// A URL path with its `%XX` escapes decoded, as a manifest writes a file
/// name with a space in it (`chapter%201.xhtml`); a fragment or a query is
/// dropped. An escape that is not one, or bytes that are not UTF-8, are
/// kept as written.
fn percent_decoded(href: &str) -> String {
    let path = href.split(['#', '?']).next().unwrap_or("");
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1), bytes.get(i + 2)) {
            (b'%', Some(&h), Some(&l)) if hex(h).is_some() && hex(l).is_some() => {
                out.push((hex(h).unwrap() * 16 + hex(l).unwrap()) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| path.to_string())
}

#[cfg(test)]
mod tests;
