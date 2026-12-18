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
//!   reading order skips, as reading systems skip it, and is left out. So is
//!   a spine item that is not (X)HTML (an SVG page, an image, a DTBook), one the
//!   manifest does not hold or the archive does not, and what is past
//!   [`MAX_SPINE_ITEMS`]. [`Epub::left_out`] says which of these there were.
//! * **Encryption**: a book whose pages `META-INF/encryption.xml` says are
//!   encrypted, as DRM leaves one, is refused ([`EpubError::Encrypted`]); one
//!   whose fonts alone are is read.
//! * **Ids** are renumbered across the book (`elem-00001`, …), and an
//!   element's reference to another (`continues`) follows its element.
//! * **Metadata**: the first `dc:title` is the title, each `dc:creator` a
//!   creator (the first [`MAX_CREATORS`]), the first real `dc:date` of
//!   event `creation` the creation date, else the first real one of event
//!   `publication` or of none, and `dcterms:modified` the modification
//!   date, or else the first real `dc:date` of event `modification`.
//!   OEB 1's form (`dc-metadata`, `dc:Title`) is read as well.
//! * **Pictures**: an image a page draws (`<img src>`, an SVG `<image>`) is a
//!   `doco:Figure` where the HTML reader draws it, its alternative text its
//!   text, numbered through the book (`figure-0-<n>`, past any id a page
//!   names itself), and listed as
//!   [`Media`] by the part its source names from the page's own directory
//!   ([`fluree_doc_ooxml::href_part`]), for a caller to read as a DOCX's
//!   pictures are read. A source naming anything outside the package (a
//!   URL, a path climbing above its root) is listed as such, and never
//!   read; one whose bytes it holds itself (`data:`) is no figure.
//! * **Provenance** is `epub`; the evidence is the HTML reader's.
//!
//! No geometry and no pages: `bbox` is `None` and `page` is 0, as for HTML.
//! A book's text projection is its pages' projections, in spine order.
//!
//! **Bounds.** Every page is read within one budget, the book's
//! ([`Budget`]): each part's bytes are spent before they are inflated whole,
//! and each page's elements as the HTML reader makes them, as is a metadata
//! field's text where it is read as HTML. The container and
//! package documents are read at most [`MAX_XML_BYTES`] each, and at most
//! [`MAX_SPINE_ITEMS`] pages are read.

use fluree_doc_model::budget::{Budget, Limit, TooLarge};
use fluree_doc_model::{DocumentInfo, Element, Media};
use fluree_doc_ooxml::{attr, local, resolve_part, MAX_XML_BYTES};
/// The opened package [`parse_package_within`] reads, and the bytes of an
/// image part it lists, whole or only its first, as the DOCX reader gives
/// them.
pub use fluree_doc_ooxml::{read_media, read_media_head, Package};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::{HashMap, HashSet};

/// The most spine items a book is read from. A novel has a few dozen; the
/// bound stops a package that lists millions of entries costing a part's
/// lookup each before its budget is spent.
pub const MAX_SPINE_ITEMS: usize = fluree_doc_model::budget::scaled(100_000) as usize;

/// The most `dc:creator`s a book's metadata is read for; those past it are
/// neither decoded nor kept. A book has a handful, an anthology a few
/// dozen: a package of millions of tiny creators would otherwise make a
/// list as long, which no budget counts.
pub const MAX_CREATORS: usize = 256;

/// Why an EPUB was not read.
#[derive(Debug)]
pub enum EpubError {
    /// Not a readable zip, as the archive says.
    Zip(String),
    /// No `META-INF/container.xml`, or one that names no package document.
    NoContainer,
    /// The package document is missing, does not read or names no page.
    Package(String),
    /// Its pages are encrypted, as a book under DRM is.
    Encrypted,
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
            EpubError::Encrypted => f.write_str(
                "encrypted EPUB: META-INF/encryption.xml says its pages are, as a book under DRM is",
            ),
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

/// A book, read.
#[derive(Debug)]
pub struct Epub {
    /// Its pages' elements, in reading order.
    pub elements: Vec<Element>,
    /// What the package declares about the book.
    pub info: DocumentInfo,
    /// What its spine and its metadata name and this reader leaves out, in
    /// words.
    pub left_out: Vec<&'static str>,
    /// The images its pages draw, each a figure among `elements`, with
    /// where its image is.
    pub media: Vec<Media>,
}

/// Read a book: its pages' elements and what it declares.
pub fn parse(bytes: &[u8]) -> Result<Epub, EpubError> {
    parse_within(bytes, &mut Budget::default())
}

/// [`parse`], spending from `budget`, the book's.
pub fn parse_within(bytes: &[u8], budget: &mut Budget) -> Result<Epub, EpubError> {
    let mut pkg = Package::open(bytes).map_err(EpubError::Zip)?;
    parse_package_within(&mut pkg, budget)
}

/// [`parse_within`] of an opened package, whose image parts a caller
/// reads from it ([`read_media`]).
pub fn parse_package_within(pkg: &mut Package<'_>, budget: &mut Budget) -> Result<Epub, EpubError> {
    // Both decoded as a page is: they are XML, which may declare another
    // encoding than UTF-8.
    let container = pkg
        .read_bytes("META-INF/container.xml", MAX_XML_BYTES)
        .map_err(|_| EpubError::NoContainer)?;
    let opf_path = rootfile(&fluree_doc_html::decode(&container)).ok_or(EpubError::NoContainer)?;
    let opf = pkg
        .read_bytes(&opf_path, MAX_XML_BYTES)
        .map_err(EpubError::Package)?;
    let mut book = package(&fluree_doc_html::decode(&opf), budget)?;
    if book.spine.is_empty() {
        return Err(EpubError::Package(format!(
            "{opf_path}: its spine names no page"
        )));
    }
    let encrypted = encrypted_parts(pkg);
    let names = fluree_doc_ooxml::PartNames::new(pkg);
    // The images the pages draw, by where each is among the book's
    // elements and where its image is.
    let mut drawn = Vec::new();
    let dir = opf_path.rsplit_once('/').map_or("", |(d, _)| d);
    let mut elements: Vec<Element> = Vec::new();
    let mut left = LeftOut::default();
    for itemref in book.spine.iter().take(MAX_SPINE_ITEMS) {
        if !itemref.linear {
            left.auxiliary = true;
            continue;
        }
        let Some(item) = book.manifest.get_mut(&itemref.idref) else {
            left.missing = true;
            continue;
        };
        if !is_html(&item.media_type) {
            if is_image(&item.media_type) {
                left.images = true;
            } else {
                left.other_format = true;
            }
            continue;
        }
        // Resolved once, however many times the spine names it.
        let part = item.part.get_or_insert_with(|| part_named(dir, &item.href));
        if encrypted.contains(part) {
            return Err(EpubError::Encrypted);
        }
        let Some(page) = pkg.read_bytes_within(part, budget)? else {
            left.missing = true;
            continue;
        };
        let src = fluree_doc_html::decode(&page);
        drop(page);
        // XML, whatever its media type says: EPUB has no other HTML.
        let src = fluree_doc_html::xhtml(&src, budget)?;
        let mut read = fluree_doc_html::parse_with_images_within(&src, budget)?;
        // Each image it draws, by the part its source names from the
        // page's directory, numbered once the book is read (below).
        let page_dir = part.rsplit_once('/').map_or("", |(d, _)| d);
        for (i, e) in read.iter_mut().enumerate() {
            let Some(src) =
                (e.figure.as_deref()).and_then(|f| f.strip_prefix(fluree_doc_html::IMAGE_SOURCE))
            else {
                continue;
            };
            let source = names.href(page_dir, src, true, budget)?;
            e.figure = None;
            drawn.push((elements.len() + i, source));
        }
        append(&mut elements, &mut read);
    }
    // Each image drawn, a figure numbered through the book, past the ids
    // its pages name themselves (`<figure data-figure>`, as the XHTML
    // writer sets them): the text read in an image is placed after the
    // figure of its id, and listed under it when nothing read it, so an id
    // the book uses twice would put one image's text after another figure.
    let named: HashSet<String> = (elements.iter()).filter_map(|e| e.figure.clone()).collect();
    let mut n = 0usize;
    let mut media = Vec::with_capacity(drawn.len());
    for (at, source) in drawn {
        let figure = loop {
            n += 1;
            let figure = format!("figure-0-{n}");
            if !named.contains(&figure) {
                break figure;
            }
        };
        elements[at].figure = Some(figure.clone());
        media.push(Media {
            figure,
            source,
            index: 0,
        });
    }
    left.past_the_cap = book.spine.len() > MAX_SPINE_ITEMS;
    left.creators_past_the_cap = book.creators_past_the_cap;
    for e in &mut elements {
        e.provenance = "epub";
    }
    Ok(Epub {
        elements,
        info: book.info,
        left_out: left.named(),
        media,
    })
}

/// Why pages of the spine were not read.
#[derive(Default)]
struct LeftOut {
    auxiliary: bool,
    images: bool,
    /// Neither (X)HTML nor an image: a DTBook, plain text, or no media type.
    other_format: bool,
    missing: bool,
    past_the_cap: bool,
    /// Not a page: `dc:creator`s past [`MAX_CREATORS`].
    creators_past_the_cap: bool,
}

impl LeftOut {
    fn named(&self) -> Vec<&'static str> {
        [
            (self.auxiliary, "pages set apart from the reading order"),
            (self.images, "pages that are images or SVG"),
            (self.other_format, "pages in a format not read"),
            (
                self.missing,
                "pages the archive does not hold, or that do not inflate",
            ),
            (self.past_the_cap, "pages past the most a book is read for"),
            (
                self.creators_past_the_cap,
                "creators past the first 256 its metadata names",
            ),
        ]
        .into_iter()
        .filter_map(|(left, what)| left.then_some(what))
        .collect()
    }
}

/// The longest path of a part looked for: a longer one names nothing. The
/// spine may name one item 100,000 times, and it is looked for each time.
const MAX_PATH_BYTES: usize = 4 << 10;

/// The part `href` names from the directory `dir` of the package document.
fn part_named(dir: &str, href: &str) -> String {
    let part = resolve_part(dir, &percent_decoded(href));
    if part.len() > MAX_PATH_BYTES {
        return String::new();
    }
    part
}

/// The parts `META-INF/encryption.xml` says are encrypted, whatever the
/// method. Only a page among them refuses the book: a font's obfuscation,
/// which is listed there too, hides nothing to read, and a font is no page.
fn encrypted_parts(pkg: &mut Package<'_>) -> HashSet<String> {
    let mut parts = HashSet::new();
    let Ok(xml) = pkg.read_bytes("META-INF/encryption.xml", MAX_XML_BYTES) else {
        return parts;
    };
    let xml = fluree_doc_html::decode(&xml);
    let mut r = Reader::from_str(&xml);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e))
                if local(e.name().as_ref()) == "CipherReference" =>
            {
                if let Some(uri) = attr(&e, "URI") {
                    // From the archive's root, whatever the package's.
                    parts.insert(part_named("", &uri));
                }
            }
            Ok(Event::Eof) | Err(_) => return parts,
            _ => {}
        }
    }
}

/// Whether a manifest item's media type is a page the HTML reader reads:
/// XHTML, HTML, or the HTML of an OEB 1 book, which EPUB 2 still allows.
fn is_html(media_type: &str) -> bool {
    matches!(
        media_type.trim().to_ascii_lowercase().as_str(),
        "application/xhtml+xml" | "text/html" | "text/x-oeb1-document"
    )
}

/// Whether a manifest item's media type is an image's, SVG's among them.
fn is_image(media_type: &str) -> bool {
    media_type.trim().to_ascii_lowercase().starts_with("image/")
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
    /// The part `href` names, once it was asked for.
    part: Option<String>,
}

/// An item of the spine: the manifest's it names, and whether it is in the
/// reading order.
struct ItemRef {
    idref: String,
    linear: bool,
}

/// What a package document lists: its items by id, its spine in reading
/// order, and what it declares about the book.
#[derive(Default)]
struct Book {
    manifest: HashMap<String, Item>,
    spine: Vec<ItemRef>,
    info: DocumentInfo,
    /// The first real `dc:date` of event `publication` or of none: the
    /// creation date where no `creation` one gives it.
    published: Option<String>,
    /// Whether `dc:creator`s past [`MAX_CREATORS`] were left out.
    creators_past_the_cap: bool,
}

/// Read a package document, its metadata's text decoded within `budget`, the
/// book's. A document that stops parsing keeps what was read before it.
fn package(opf: &str, budget: &mut Budget) -> Result<Book, TooLarge> {
    let mut book = Book::default();
    let mut r = Reader::from_str(opf);
    // The metadata element being read, and how many elements are open in
    // it, whose text is its own (`<dc:title>Tom <i>and</i> Jerry`).
    let mut field: Option<Field> = None;
    let mut nested = 0usize;
    let mut in_metadata = false;
    loop {
        match r.read_event() {
            Ok(Event::Start(_)) if field.is_some() => nested += 1,
            Ok(Event::End(_)) if nested > 0 => nested -= 1,
            Ok(Event::Start(e)) => {
                let name = local(e.name().as_ref()).to_string();
                if name == "metadata" {
                    in_metadata = true;
                } else if in_metadata && is_metadata_group(&name) {
                    // Its fields are the metadata's own.
                } else if in_metadata {
                    let slot = slot(&mut book, &name, &e);
                    field = Some(Field {
                        slot,
                        raw: String::new(),
                    });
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
                if let Some(Field { slot: Some(_), raw }) = field.as_mut() {
                    raw.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Ok(Event::CData(c)) => {
                if let Some(Field { slot: Some(_), raw }) = field.as_mut() {
                    raw.push_str(&quick_xml::escape::escape(&String::from_utf8_lossy(&c)));
                }
            }
            Ok(Event::End(e)) => {
                if local(e.name().as_ref()) == "metadata" {
                    in_metadata = false;
                }
                if let Some(Field {
                    slot: Some(slot),
                    raw,
                }) = field.take()
                {
                    declare(&mut book, slot, &field_text(&raw, budget)?);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    if book.info.created.is_none() {
        book.info.created = book.published.take();
    }
    Ok(book)
}

/// A metadata element being read: where its text goes, if it is a field
/// this reader keeps, and that text so far, as written, escapes and all.
struct Field {
    slot: Option<Slot>,
    raw: String,
}

/// A field of [`DocumentInfo`] a metadata element is read into.
#[derive(Clone, Copy)]
enum Slot {
    Title,
    Creator,
    Created,
    Published,
    Modified,
}

/// Where the metadata element `e`, of local name `name`, is read into,
/// given what `book` already holds; `None` for one this reader does not
/// keep, whose text is not even decoded. A creator past [`MAX_CREATORS`] is
/// one, and `book` notes it was left out.
///
/// A `dc:date` is read by the `opf:event` it names: a `creation` one is the
/// creation date, and a `publication` one, or one of no event, is where no
/// `creation` one gives it, whatever their order; a `modification` one is
/// the modification date, where EPUB 3's `dcterms:modified` does not give
/// one, and any other event is not kept.
fn slot(book: &mut Book, name: &str, e: &quick_xml::events::BytesStart<'_>) -> Option<Slot> {
    let info = &book.info;
    // OEB 1 capitalises its Dublin Core names (`dc:Title`).
    match name.to_ascii_lowercase().as_str() {
        "title" if info.title.is_none() => Some(Slot::Title),
        "creator" if info.creators.len() < MAX_CREATORS => Some(Slot::Creator),
        "creator" => {
            book.creators_past_the_cap = true;
            None
        }
        "date" => match attr(e, "event")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("creation") if info.created.is_none() => Some(Slot::Created),
            None | Some("" | "publication")
                if info.created.is_none() && book.published.is_none() =>
            {
                Some(Slot::Published)
            }
            Some("modification") if info.modified.is_none() => Some(Slot::Modified),
            _ => None,
        },
        "meta" if attr(e, "property").as_deref() == Some("dcterms:modified") => {
            Some(Slot::Modified)
        }
        _ => None,
    }
}

/// The text of a field written `raw`: unescaped as XML, or where XML does
/// not unescape it, as HTML does, once for the whole field.
fn field_text(raw: &str, budget: &mut Budget) -> Result<String, TooLarge> {
    match quick_xml::escape::unescape(raw) {
        Ok(text) => Ok(text.into_owned()),
        Err(_) => html_text(raw, budget),
    }
}

/// Whether an element of the metadata only groups its fields: an OPF 2.0
/// package written in OEB 1's form holds its Dublin Core fields in a
/// `dc-metadata` element and its others in an `x-metadata` one.
fn is_metadata_group(name: &str) -> bool {
    matches!(name, "dc-metadata" | "x-metadata")
}

/// The text of `raw`, which XML does not unescape, as HTML does: with
/// HTML's named entities (`&eacute;`, which a package written by hand may
/// use), and an `&` that starts none kept as written (`T & C`). The parse is
/// spent from `budget`, as a page's is: a package may hold millions of
/// fields. Past it, the error names the metadata, not what the HTML reader
/// counts (its cells).
fn html_text(raw: &str, budget: &mut Budget) -> Result<String, TooLarge> {
    let page = format!("<p>{}</p>", raw.replace('<', "&lt;"));
    let elements = fluree_doc_html::parse_within(&page, budget).map_err(|e| match e.limit() {
        Limit::Memory => TooLarge::new(Limit::Memory, e.max(), "its package's metadata text"),
        _ => e.within("its package's metadata text:"),
    })?;
    Ok(fluree_doc_model::to_text(&elements))
}

/// A manifest `item` or a spine `itemref`, taken into `book`.
fn item(book: &mut Book, name: &str, e: &quick_xml::events::BytesStart<'_>) {
    match name {
        "item" => {
            if let (Some(id), Some(href)) = (attr(e, "id"), attr(e, "href")) {
                let media_type = attr(e, "media-type").unwrap_or_default();
                let part = None;
                book.manifest.insert(
                    id,
                    Item {
                        href,
                        media_type,
                        part,
                    },
                );
            }
        }
        "itemref" => {
            let linear = attr(e, "linear").is_none_or(|l| l.trim() != "no");
            if let Some(idref) = attr(e, "idref") {
                book.spine.push(ItemRef { idref, linear });
            }
        }
        _ => {}
    }
}

/// One metadata element's text, taken into `book`'s `slot`.
fn declare(book: &mut Book, slot: Slot, text: &str) {
    let info = &mut book.info;
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return;
    }
    match slot {
        Slot::Title => info.title = Some(text),
        Slot::Creator => info.creators.push(text),
        // A date that is not a real one leaves the one read before it.
        Slot::Created => {
            if let Some(date) = fluree_doc_model::xsd_date_time(&text) {
                info.created = Some(date);
            }
        }
        Slot::Published => {
            if let Some(date) = fluree_doc_model::xsd_date_time(&text) {
                book.published = Some(date);
            }
        }
        Slot::Modified => {
            if let Some(date) = fluree_doc_model::xsd_date_time(&text) {
                info.modified = Some(date);
            }
        }
    }
}

/// A URL path with its `%XX` escapes decoded, as a manifest writes a file
/// name with a space in it (`chapter%201.xhtml`); a fragment or a query is
/// dropped. An escape that is not one, or bytes that are not UTF-8, are
/// kept as written.
fn percent_decoded(href: &str) -> String {
    let path = href.split(['#', '?']).next().unwrap_or("");
    let bytes = fluree_doc_model::percent_decode(path.as_bytes());
    String::from_utf8(bytes).unwrap_or_else(|_| path.to_string())
}

#[cfg(test)]
mod tests;
