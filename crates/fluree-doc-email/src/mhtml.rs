//! MHTML web archives (`.mht`, `.mhtml`): a web page and what it draws in
//! one file, as browsers and Word save one (RFC 2557).
//!
//! An archive is written as a message is: header fields, then a
//! `multipart/related` body whose root part is the page, its HTML, and
//! whose other parts are the images, style sheets and frames it names by
//! `Content-Location` or `cid:`. It is a file format that borrows mail's, so
//! it is read here, with mail's MIME parser, and its page by the HTML reader
//! ([`fluree_doc_html`]) as any saved page is, with no message in it.
//!
//! * **The page** is the part the body's `start` names, where that part is
//!   HTML or holds a page, else the first HTML part no other sets in a
//!   frame (but for one it shows itself). Some savers set it in a multipart
//!   of its own, beside its text (`multipart/alternative`), and it is looked
//!   for there too.
//! * **A frameset** (Excel saves a workbook so, a sheet a frame) is read as
//!   the pages its frames show, in the order it sets them. A frame that
//!   shows links alone, to pages the archive holds in another frame (Excel's
//!   sheet tabs, a site's menu), is navigation: the pages it opens are read
//!   in its place. A part of it that nothing read shows or links to is named
//!   in [`Archive::left_out`], as are those of a page that shows no text.
//! * **The pages held that a page read links to** are read once each, after
//!   it, and after a frameset's frames.
//! * **Frames set in a page** (`<iframe>`), for the most part a site's
//!   advertising and widgets, are left out, and [`Archive::left_out`] says
//!   so. An HTML part no frame or link names (Word's `header.htm`) is not
//!   read.
//! * **Pictures**: an image a page read draws (`<img src>`, an SVG
//!   `<image>`) is a `doco:Figure` where the HTML reader draws it, its
//!   alternative text its text, numbered through the archive
//!   (`figure-0-<n>`, past any id a page names itself), and listed as
//!   [`Media`] by the part it is, for a caller to read
//!   ([`Archive::media_bytes`]) as a book's pictures are. Its source names
//!   a part as a frame's does: by `Content-Location`, from the page's
//!   `<base>` where it has one, else from its own `Content-Location`, or by
//!   `cid:` and `Content-ID`. One naming no part of the archive is a figure
//!   whose image is not in the file, and nothing outside it is fetched or
//!   opened. One whose source holds its bytes (`data:`), or the page hides,
//!   is no figure.
//! * **Metadata** is the page's `<title>` and author, else the archive's
//!   `Subject`, where a browser repeats the title. Its `Date` is when the
//!   page was saved, not a date of the page's, and is left out.
//!
//! **Bounds.** The pages are read within one budget, the archive's, each
//! image drawn at its name. A part is decoded one at a time, into at most about
//! its size in the file, which MIME does not compress, and an image only
//! when a caller reads it. Parts nested in a part are followed
//! [`MAX_NESTED`] deep, each level looking at the bytes of the one above once
//! more.

use crate::eml;
use crate::mapi::{noted, LeftOut};
use crate::mime::{self, Headers, Params};
use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_model::{DocumentInfo, Element, Media, MediaSource};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

/// A web archive, read.
#[derive(Debug)]
pub struct Archive<'a> {
    pub elements: Vec<Element>,
    /// What the page declares about itself.
    pub info: DocumentInfo,
    /// What the archive holds and this reader leaves out, named: the pages
    /// in a page's frames; or, of a frameset or a page with no text, each
    /// page that none of those read shows or opens, and each other part that
    /// a frame shows, the first 20 and how many more, as of a message
    /// ([`crate::Email::left_out`]).
    pub left_out: Vec<String>,
    /// The images its pages draw, each a figure among `elements`, with
    /// where its image is.
    pub media: Vec<Media>,
    /// The parts drawn, by the name `media` gives each.
    drawn: HashMap<String, Part<'a>>,
}

impl Archive<'_> {
    /// The bytes of an image of [`Archive::media`], decoded, by the part it
    /// is held under, at most [`MAX_MEDIA_BYTES`].
    pub fn media_bytes(&self, part: &str) -> Result<Vec<u8>, String> {
        let p = self.part(part)?;
        let cap = usize::try_from(MAX_MEDIA_BYTES).unwrap_or(usize::MAX - 1);
        let bytes = mime::transfer_decode_head(p.body, p.encoding.as_deref(), cap + 1);
        if bytes.len() > cap {
            return Err(format!("a picture of more than {MAX_MEDIA_BYTES} bytes"));
        }
        Ok(bytes)
    }

    /// Its first `n` bytes, no more decoded: enough to tell its format.
    pub fn media_head(&self, part: &str, n: usize) -> Result<Vec<u8>, String> {
        let p = self.part(part)?;
        Ok(mime::transfer_decode_head(p.body, p.encoding.as_deref(), n))
    }

    fn part(&self, name: &str) -> Result<&Part<'_>, String> {
        (self.drawn.get(name)).ok_or_else(|| format!("{name}: not in the archive"))
    }
}

/// Why a web archive was not read.
#[derive(Debug)]
pub enum MhtmlError {
    /// No HTML part: not a web archive, or one cut short of its page.
    NoPage,
    /// Past the document's budget.
    TooLarge(TooLarge),
}

impl std::fmt::Display for MhtmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPage => write!(f, "not a web archive: no HTML part"),
            Self::TooLarge(e) => write!(f, "web archive too large: {e}"),
        }
    }
}

/// A bound passed is the error's source: [`TooLarge::limit`] says which.
impl std::error::Error for MhtmlError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TooLarge(e) => Some(e),
            Self::NoPage => None,
        }
    }
}

impl From<TooLarge> for MhtmlError {
    fn from(e: TooLarge) -> Self {
        Self::TooLarge(e)
    }
}

/// How deep a multipart in a multipart is looked into for the archive's
/// pages. Savers nest one.
const MAX_NESTED: usize = 8;

/// The fields that say a message was sent, received, or written to be: what
/// saves a page writes none of them.
const MAILED: [&str; 13] = [
    "to",
    "cc",
    "bcc",
    "newsgroups",
    "sender",
    "reply-to",
    "in-reply-to",
    "message-id",
    "received",
    "return-path",
    "delivered-to",
    "resent-to",
    // A draft, as a mail program saves one to be opened and sent.
    "x-unsent",
];

/// Whether `bytes` are a web archive rather than a message: both open with
/// the same header fields, and a message with an HTML body and its images is
/// a `multipart/related` too. An archive was sent to no one. Then either what
/// saved it signs it ([`signed`]), or no one sent it and its page says where
/// it was saved from (`Content-Location`), with no file attached to it: what
/// a mail program writes of a draft may say that of its body too.
pub fn is_mhtml(bytes: &[u8]) -> bool {
    let bytes = past_lead(bytes);
    if !eml::looks_like(bytes) {
        return false;
    }
    let (headers, body) = opened(bytes);
    if MAILED.iter().any(|n| headers.get(n).is_some()) {
        return false;
    }
    let held = Held::of(&headers, body);
    let Some(page) = held.pages.first() else {
        return false;
    };
    let sent = headers.get("from").is_some_and(|f| f.contains('@'));
    let located = page.part.location.is_some() || page.part.within.is_some();
    signed(&headers) || (!sent && located && !held.attached)
}

/// Whether what saves pages wrote these header fields: a browser's `From:
/// <Saved by Blink>` or `"Saved by Windows Internet Explorer 8"`, the address
/// a page was saved from, or the name of WizMime, which signs with its
/// author's e-mail address.
fn signed(headers: &Headers) -> bool {
    headers.get("snapshot-content-location").is_some()
        || headers.get("from").is_some_and(|from| {
            let from = from.to_ascii_lowercase();
            (from.contains("saved by") && !from.contains('@')) || from.contains("wizmime")
        })
}

/// Read a web archive: its page's elements and what it declares.
pub fn parse(bytes: &[u8]) -> Result<Archive<'_>, MhtmlError> {
    parse_within(bytes, &mut Budget::default())
}

/// [`parse`], spending from `budget`, the archive's.
pub fn parse_within<'a>(bytes: &'a [u8], budget: &mut Budget) -> Result<Archive<'a>, MhtmlError> {
    let (headers, body) = opened(past_lead(bytes));
    let mut held = Held::of(&headers, body);
    budget.spend_blocks(held.parts.len().saturating_mul(HELD_BYTES))?;
    let pages = held.pages.iter_mut().map(|p| &mut p.part);
    for part in pages.chain(&mut held.parts) {
        part.place(budget)?;
    }
    let pages = held.pages;
    let mut parsed: Vec<Option<fluree_doc_html::Page>> = pages.iter().map(|_| None).collect();
    // Where `start` names no page, the first that no other frames: a saver
    // may list a frame before the page that sets it.
    let root = match held.named_root {
        true => 0,
        false => root_of(&pages, &mut parsed, budget)?,
    };
    let first = pages.get(root).ok_or(MhtmlError::NoPage)?;
    let first = match parsed[root].take() {
        Some(read) => read,
        None => first.parse(&first.html(), budget)?,
    };
    let mut info = first.info().clone();
    parsed[root] = Some(first);
    if info.title.is_none() {
        info.title = eml::subject(&headers);
    }
    let mut elements = Vec::new();
    let mut images = Images::of(&held.parts);
    let left_out = show(&pages, parsed, root, &mut elements, &mut images, budget)?;
    let Images {
        pictures, drawn, ..
    } = images;
    let media = pictures.name(&mut elements);
    for e in &mut elements {
        e.provenance = "mhtml";
    }
    Ok(Archive {
        elements,
        info,
        left_out,
        media,
        drawn,
    })
}

/// The most bytes of one picture that are decoded, as of one in a package.
pub const MAX_MEDIA_BYTES: u64 = fluree_doc_model::budget::scaled(64 << 20);

/// What a part and its place in the lookups take, in bytes: an archive of
/// nothing but tiny parts is counted at what it holds, not at its pages.
const HELD_BYTES: usize = 512;

/// The images the pages read draw, found among the archive's parts.
struct Images<'p, 'a> {
    parts: &'p [Part<'a>],
    index: Index<'p>,
    pictures: fluree_doc_html::Pictures,
    /// [`Archive::drawn`].
    drawn: HashMap<String, Part<'a>>,
}

impl<'p, 'a> Images<'p, 'a> {
    fn of(parts: &'p [Part<'a>]) -> Self {
        Images {
            parts,
            index: Index::of(parts),
            pictures: Default::default(),
            drawn: HashMap::new(),
        }
    }

    /// Set `page`, read from `place`, after `elements`, its images found.
    /// What each is named by is spent from `budget`, for each figure drawing
    /// it. Its bytes are not: they are decoded where a caller reads them,
    /// within what it allows a document's pictures, and a picture nobody
    /// reads costs the page nothing.
    fn append(
        &mut self,
        elements: &mut Vec<Element>,
        page: fluree_doc_html::Page,
        place: &Place,
        budget: &mut Budget,
    ) -> Result<(), TooLarge> {
        let Images {
            parts,
            index,
            pictures,
            drawn,
        } = self;
        page.append_to(elements, pictures, |src| {
            let source = match index.find(place, src) {
                Some(i) => {
                    let (part, name) = (&parts[i], index.name(i, &parts[i]));
                    if !drawn.contains_key(&name) {
                        drawn.insert(name.clone(), part.clone());
                    }
                    MediaSource::Part(name)
                }
                None => MediaSource::External(src.to_string()),
            };
            budget.spend_media(source.name())?;
            Ok(source)
        })
    }
}

/// Read into `elements` what the archive shows, from its root: the page it
/// is, or where it is a frameset, the pages its frames show, in the order it
/// sets them, a frame that is a frameset in turn read as its own. The name
/// of what it holds and does not read is given back.
///
/// Each page a page read links to is read too, where the archive holds it:
/// once, as a page, after the root and all the frames show. So a sheet's
/// link to another leaves the sheets in the tabs' order. But a frame that
/// shows its links alone, one of them opening another frame (Excel's sheet
/// tabs, a site's menu), is the frameset's navigation: what it opens in other
/// frames is read in its place, and its links are not. A page that navigation
/// opens is read whatever it shows.
///
/// A frameset none of whose frames the archive holds is read as the page it
/// is, for the text it holds for a browser that shows no frames.
fn show(
    pages: &[Page],
    mut parsed: Vec<Option<fluree_doc_html::Page>>,
    root: usize,
    elements: &mut Vec<Element>,
    images: &mut Images,
    budget: &mut Budget,
) -> Result<Vec<String>, MhtmlError> {
    let index = Index::of(pages.iter().map(|p| &p.part));
    let mut seen = vec![false; pages.len()];
    // Whether each page left unread is named: where the root is a frameset,
    // or shows no text.
    let mut each = false;
    // The name of the frame a frameset sets each page in, empty where it
    // gives none.
    let mut set: Vec<Option<String>> = vec![None; pages.len()];
    // Whether navigation opens each page.
    let mut opened = vec![false; pages.len()];
    // The pages set in a page's frames (`<iframe>`).
    let mut framed = Vec::new();
    // The parts frames show that are no HTML.
    let mut others = Vec::new();
    let mut next = vec![root];
    // What is read once all in `next` is.
    let mut later: Vec<usize> = Vec::new();
    loop {
        let Some(i) = next.pop() else {
            if later.is_empty() {
                break;
            }
            next.extend(later.drain(..).rev());
            continue;
        };
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        let page = &pages[i];
        // Parsed once, whether it is read or, a frameset or navigation, its
        // memory given back.
        let read = match parsed[i].take() {
            Some(read) => read,
            None => page.parse(&page.html(), budget)?,
        };
        let place = Place::of(&page.part, read.base());
        let frames = index.pages(&place, read.frames(), i, budget)?;
        // Each looked for once more, at what finding it was just spent at.
        for frame in read.frames() {
            if index.find(&place, &frame.address).is_none() {
                others.extend(images.index.find(&place, &frame.address));
            }
        }
        if read.is_frameset() {
            each |= i == root;
            if !frames.is_empty() {
                for (at, name) in frames.into_iter().rev() {
                    set[at].get_or_insert_with(|| name.unwrap_or_default().to_string());
                    next.push(at);
                }
                read.discard(budget);
                continue;
            }
        }
        let links = index.pages(&place, read.links(), i, budget)?;
        let own = set[i].as_deref();
        // In another frame: one that starts with `_` is a window, or the
        // page's own frame.
        let other = |target: Option<&str>| {
            let target = target.or(read.target()).unwrap_or_default();
            !target.is_empty() && !target.starts_with('_') && own != Some(target)
        };
        let navigation = own.is_some()
            && !opened[i]
            && !read.has_text_outside_links()
            && links.iter().any(|&(_, target)| other(target));
        let (here, after): (Vec<_>, Vec<_>) =
            (links.into_iter()).partition(|&(_, target)| navigation && other(target));
        later.extend(after.into_iter().map(|(at, _)| at));
        if navigation {
            for (at, _) in here.into_iter().rev() {
                opened[at] = true;
                next.push(at);
            }
            read.discard(budget);
            continue;
        }
        framed.extend(frames.into_iter().map(|(at, _)| at));
        images.append(elements, read, &place.for_images(), budget)?;
        each |= i == root && elements.iter().all(|e| e.kind == "doco:Figure");
    }
    if each {
        others.sort_unstable();
        others.dedup();
        let unread = pages.iter().zip(seen).filter(|(_, seen)| !seen);
        let unread = unread.map(|(page, _)| &page.part);
        let others = others.into_iter().map(|at| &images.parts[at]);
        let mut left_out = LeftOut::default();
        (unread.chain(others)).for_each(|part| left_out.push_with(|| part.named()));
        return Ok(left_out.into_vec());
    }
    if others.is_empty() && framed.into_iter().all(|i| seen[i]) {
        return Ok(Vec::new());
    }
    Ok(vec!["the pages in its frames".to_string()])
}

/// The HTML of each page in the archive, the root first, decoded one at a
/// time: for a caller that sizes what reading the archive takes before
/// reading it.
pub fn for_each_page(bytes: &[u8], each: &mut dyn FnMut(&str)) {
    let (headers, body) = opened(past_lead(bytes));
    for page in Held::of(&headers, body).pages {
        each(&page.html());
    }
}

/// The file from its first header field: past the byte-order mark or the
/// blank lines an editor or a gateway may leave before it.
fn past_lead(bytes: &[u8]) -> &[u8] {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let lead = bytes.iter().take_while(|b| matches!(b, b'\r' | b'\n'));
    &bytes[lead.count()..]
}

/// The header fields of the file or of a part, and the body under them.
fn opened(bytes: &[u8]) -> (Headers, &[u8]) {
    let (head, body) = mime::split(bytes);
    (Headers::parse(&mime::header_text(head)), body)
}

/// A part, as the archive holds it.
#[derive(Debug, Clone)]
struct Part<'a> {
    body: &'a [u8],
    encoding: Option<String>,
    /// Where it says it was saved from.
    location: Option<String>,
    /// What else that may mean: the same without what a fold put in it
    /// ([`Headers::joined_location`]), and, where it is relative, from
    /// [`Self::within`].
    also: Vec<String>,
    /// Where what holds it says they were saved from ([`within`]).
    within: Option<Arc<str>>,
    /// Its `Content-ID`, by which a `cid:` address names it.
    id: Option<String>,
}

impl<'a> Part<'a> {
    fn of(headers: &Headers, body: &'a [u8], holder: Option<&Arc<str>>) -> Self {
        let location = headers.get("content-location").map(address);
        let joined = headers.joined_location().map(address);
        Part {
            body,
            encoding: headers.get("content-transfer-encoding").map(str::to_string),
            also: (joined.into_iter())
                .filter(|l| Some(l) != location.as_ref())
                .collect(),
            location,
            within: within(headers, &["content-base"], holder),
            id: headers.get("content-id").map(|i| content_id(i).to_string()),
        }
    }

    /// Add what its relative address means from [`Self::within`], the copy
    /// spent from `budget`: the parts of one archive may share a long one.
    fn place(&mut self, budget: &mut Budget) -> Result<(), TooLarge> {
        let Some(within) = self.within.as_deref() else {
            return Ok(());
        };
        let relative = |l: &&String| !l.is_empty() && !absolute(l);
        let written = self.location.iter().chain(&self.also).filter(relative);
        let mut placed = Vec::new();
        for l in written {
            budget.spend_blocks(within.len())?;
            placed.push(resolve(directory(within).as_deref(), &slashes(l)));
        }
        self.also.extend(placed);
        Ok(())
    }

    /// What a page left out is said to be.
    fn named(&self) -> String {
        match (&self.location, &self.id) {
            (Some(address), _) => format!("page {}", noted(address)),
            (None, Some(id)) => format!("page cid:{}", noted(id)),
            (None, None) => "page with no address".to_string(),
        }
    }

    fn decoded(&self) -> Vec<u8> {
        mime::transfer_decode(self.body, self.encoding.as_deref())
    }
}

/// The address the parts under `headers` are in, the first of these `fields`
/// that gives one, else `outer`, that of what holds them (RFC 2557, 5). One
/// that states no scheme says nowhere, nor one longer than any saver
/// writes: each part copies it.
fn within(headers: &Headers, fields: &[&str], outer: Option<&Arc<str>>) -> Option<Arc<str>> {
    let given = fields.iter().filter_map(|f| headers.get(f)).map(address);
    let own = given.filter(|a| absolute(a) && a.len() <= MAX_DIRECTORY_BYTES);
    let own = own.map(Arc::from).next();
    own.or_else(|| outer.cloned())
}

/// An address as a header field gives it: between quotes or angle brackets,
/// or in encoded words (RFC 2047), as some savers write one.
fn address(field: &str) -> String {
    let field = field.trim();
    let bare = [('"', '"'), ('<', '>')]
        .iter()
        .find_map(|&(open, close)| field.strip_prefix(open)?.strip_suffix(close));
    let bare = bare.unwrap_or(field).trim();
    mime::decode_words(bare).trim().to_string()
}

/// An HTML part.
struct Page<'a> {
    part: Part<'a>,
    charset: Option<String>,
    /// Whether it is XHTML (`application/xhtml+xml`), which is XML.
    xhtml: bool,
}

impl<'a> Page<'a> {
    /// The part under `headers`, where it is HTML, in what `holder` says.
    fn of(headers: &Headers, body: &'a [u8], holder: Option<&Arc<str>>) -> Option<Self> {
        let kind = Params::parse(headers.get("content-type")?);
        let xhtml = kind.value == "application/xhtml+xml";
        (xhtml || kind.value == "text/html").then(|| Page {
            part: Part::of(headers, body, holder),
            charset: kind.get("charset").map(str::to_string),
            xhtml,
        })
    }

    /// The part under `headers`, the root, where what it is, is not said (no
    /// `Content-Type`, or `application/octet-stream`) and it opens as a web
    /// page does.
    fn untyped(headers: &Headers, body: &'a [u8], holder: Option<&Arc<str>>) -> Option<Self> {
        let kind = Params::parse(headers.get("content-type").unwrap_or_default());
        if !matches!(kind.value.as_str(), "" | "application/octet-stream") {
            return None;
        }
        let part = Part::of(headers, body, holder);
        let head = mime::transfer_decode_head(body, part.encoding.as_deref(), 1 << 10);
        let head = fluree_doc_html::decode(&head).to_ascii_lowercase();
        let head = head.trim_start();
        let opens = ["<!doctype html", "<html", "<head", "<body"];
        (opens.iter().any(|tag| head.starts_with(tag))).then_some(Page {
            part,
            charset: None,
            xhtml: false,
        })
    }

    /// Its tree read, from its text `html` ([`Page::html`]), rewritten as
    /// XML means it where it is XHTML (`fluree_doc_html::xhtml`), what that
    /// adds spent from `budget`.
    fn parse(&self, html: &str, budget: &mut Budget) -> Result<fluree_doc_html::Page, TooLarge> {
        if !self.xhtml {
            return fluree_doc_html::Page::parse(html, budget);
        }
        let html = fluree_doc_html::xhtml(html, budget)?;
        fluree_doc_html::Page::parse(&html, budget)
    }

    /// Its text: in the charset its part declares, else decoded as a saved
    /// page is, by what the page itself says.
    fn html(&self) -> String {
        let bytes = self.part.decoded();
        match &self.charset {
            Some(c) if mime::names_charset(c) => mime::decode_charset(&bytes, Some(c)),
            _ => fluree_doc_html::decode(&bytes),
        }
    }
}

/// What an archive holds that is read, or that tells it from a message.
#[derive(Default)]
struct Held<'a> {
    /// Its HTML parts, the root first, then the others in the archive's
    /// order.
    pages: Vec<Page<'a>>,
    /// Every part an address may name, pages or not, in the archive's order.
    parts: Vec<Part<'a>>,
    /// Whether a part is a file attached to a message.
    attached: bool,
    /// Whether the root is the page `start` names.
    named_root: bool,
}

impl<'a> Held<'a> {
    /// What the `body` under the file's own `headers` holds. An archive of a
    /// page that draws nothing may be that page there, with no parts.
    fn of(headers: &Headers, body: &'a [u8]) -> Self {
        let mut held = Held::default();
        let kind = Params::parse(headers.get("content-type").unwrap_or_default());
        if kind.value != "multipart/related" {
            held.pages.extend(Page::of(headers, body, None));
            return held;
        }
        let start = kind.get("start").map(content_id);
        let holder = within(headers, &HOLDER, None);
        let root = held.look_into(&kind, body, holder.as_ref(), start, MAX_NESTED);
        if let Some(root) = root.filter(|&r| r < held.pages.len()) {
            held.pages[..=root].rotate_right(1);
            held.named_root = true;
        }
        held
    }

    /// Add what the parts of `body`, a multipart of this `kind` saved from
    /// where `holder` says, hold, down through `depth` more multiparts. Where
    /// the page `start` names is among the pages, or the first page of the
    /// multipart it names, the first of two of that id; nowhere where it
    /// names a part that holds no page.
    fn look_into(
        &mut self,
        kind: &Params,
        body: &'a [u8],
        holder: Option<&Arc<str>>,
        start: Option<&str>,
        depth: usize,
    ) -> Option<usize> {
        let mut root = None;
        for part in mime::multipart(body, kind.get("boundary")?) {
            let (headers, body) = opened(part);
            let before = self.pages.len();
            self.attached |= headers
                .get("content-disposition")
                .is_some_and(|d| Params::parse(d).value == "attachment");
            let named = start.is_some() && headers.get("content-id").map(content_id) == start;
            let kind = Params::parse(headers.get("content-type").unwrap_or_default());
            if !kind.value.starts_with("multipart/") {
                // The root is the part `start` names, else the first.
                let first = self.pages.is_empty() && self.parts.is_empty();
                let mut page = Page::of(&headers, body, holder);
                if page.is_none() && (named || first) {
                    page = Page::untyped(&headers, body, holder);
                }
                self.pages.extend(page);
                let part = Part::of(&headers, body, holder);
                if part.location.is_some() || part.id.is_some() {
                    self.parts.push(part);
                }
            } else if depth > 0 {
                let holder = within(&headers, &HOLDER, holder);
                let inner = self.look_into(&kind, body, holder.as_ref(), start, depth - 1);
                root = root.or(inner);
            }
            // The part named, where it is a page or holds one: a part that
            // is not names none, and the root is found as without `start`.
            if named && self.pages.len() > before {
                root.get_or_insert(before);
            }
        }
        root
    }
}

/// The fields of a multipart's header that say where its parts were saved
/// from.
const HOLDER: [&str; 2] = ["content-base", "content-location"];

/// A `Content-ID` as `start` names it, with its angle brackets or without
/// (`<root>`, `root`).
fn content_id(id: &str) -> &str {
    let id = id.trim();
    id.strip_prefix('<')
        .and_then(|i| i.strip_suffix('>'))
        .unwrap_or(id)
        .trim()
}

/// The first of `pages` that no other sets in a frame (`<frame src>`,
/// `<iframe src>`), but for a page it shows itself, in one frame or through
/// several: a page that frames its site again does not hide the site. A page
/// that writes no frame is decoded for that alone; one that does is parsed,
/// and kept in `parsed` for [`show`].
fn root_of(
    pages: &[Page],
    parsed: &mut [Option<fluree_doc_html::Page>],
    budget: &mut Budget,
) -> Result<usize, TooLarge> {
    if pages.len() < 2 {
        return Ok(0);
    }
    let index = Index::of(pages.iter().map(|p| &p.part));
    let mut shows: Vec<Vec<usize>> = vec![Vec::new(); pages.len()];
    for (i, page) in pages.iter().enumerate() {
        let html = page.html();
        let word = b"frame";
        if !(html.as_bytes().windows(word.len())).any(|w| w.eq_ignore_ascii_case(word)) {
            continue;
        }
        let read = page.parse(&html, budget)?;
        let place = Place::of(&page.part, read.base());
        let frames = index.pages(&place, read.frames(), i, budget)?;
        shows[i].extend(frames.into_iter().map(|(at, _)| at));
        parsed[i] = Some(read);
    }
    // Each page is gone through once, from the first that none before it
    // leads to; one of those that a later one leads to is in its frames.
    let mut met = vec![false; pages.len()];
    let mut framed = vec![false; pages.len()];
    for i in 0..pages.len() {
        let mut next = match met[i] {
            true => continue,
            false => vec![i],
        };
        while let Some(at) = next.pop() {
            framed[at] = at != i;
            if !std::mem::replace(&mut met[at], true) {
                next.append(&mut shows[at]);
            }
        }
    }
    Ok(framed.iter().position(|framed| !framed).unwrap_or(0))
}

/// Where a page's relative addresses are taken from.
struct Place {
    /// The directory its `<base>` gives, else that of where it says it was
    /// saved from, through its last `/`; then the same from what else that
    /// may mean.
    dirs: Vec<String>,
    /// Whether a relative address may also name a part that writes its own
    /// so: not where a `<base>` leads elsewhere than the page's own
    /// directory, unless the page does not say where that is.
    as_written: bool,
    /// The longest of [`Self::dirs`] that a path relative to it is taken
    /// from, as [`copied`] counts it.
    longest: usize,
}

impl Place {
    /// Of the page saved from where `page` says, whose `<base>` gives
    /// `base`, which alone counts where it gives an address, as in a
    /// browser.
    fn of(page: &Part, base: Option<&str>) -> Self {
        let mut place = Place {
            dirs: Vec::new(),
            as_written: true,
            longest: usize::MAX,
        };
        // One that does not say where it is, is where what holds it was.
        let location = page.location.as_deref().or(page.within.as_deref());
        let also = page.also.iter().map(|l| Some(l.as_str()));
        for location in std::iter::once(location).chain(also) {
            let (dir, as_written) = Self::at(location, base);
            place.dirs.extend(dir);
            place.as_written &= as_written;
        }
        place
    }

    /// The directory of a page saved from `location`, and
    /// [`Self::as_written`].
    fn at(location: Option<&str>, base: Option<&str>) -> (Option<String>, bool) {
        let located = location.and_then(directory);
        // A browser takes no base that holds its own data or a script.
        let opaque = |b: &&str| ["data:", "javascript:"].iter().any(|s| has_scheme(b, s));
        let Some(base) = base.map(str::trim).filter(|b| !opaque(b)) else {
            return (located, true);
        };
        let base = resolve(located.as_deref(), &slashes(base));
        // Nothing tells a part's relative address from what the base gives
        // where the page does not say where it is.
        let placed = location.is_some_and(absolute);
        match directory(&base) {
            Some(dir) => {
                let own = located.is_some_and(|l| normalized(&l) == normalized(&dir));
                (Some(dir), !placed || own)
            }
            // One that names no directory leaves the page's, none; from one
            // of no path (`cid:`), a relative address leads nowhere.
            None if absolute(&base) => (None, !placed),
            None => (located, true),
        }
    }

    /// For the images of a page: from a directory longer than
    /// [`MAX_DIRECTORY_BYTES`], one its source names by a path relative to
    /// it is none of the archive's. Each such source makes a copy of it, and
    /// a page may write them by the hundred thousand; its frames are pages,
    /// of which none is to be lost.
    fn for_images(self) -> Self {
        Place {
            longest: MAX_DIRECTORY_BYTES,
            ..self
        }
    }

    /// The directories `src`, relative, is taken from.
    fn dirs_of<'s>(&'s self, src: &'s str) -> impl Iterator<Item = &'s str> {
        let dirs = self.dirs.iter().map(String::as_str);
        dirs.filter(move |dir| copied(dir, src) <= self.longest)
    }

    /// Spend from `budget` the copies of its directories that finding `src`
    /// makes, where they are longer than [`MAX_DIRECTORY_BYTES`]: a page of
    /// a few thousand frames is read, whatever its address.
    fn spend(&self, src: &str, budget: &mut Budget) -> Result<(), TooLarge> {
        let copies = self.dirs.iter().map(|dir| copied(dir, src.trim()));
        for copied in copies.filter(|&copied| copied > MAX_DIRECTORY_BYTES) {
            budget.spend_blocks(copied)?;
        }
        Ok(())
    }
}

/// The longest directory the relative source of an image is taken from, and
/// the longest address its parts share that they are placed by:
/// longer than any saver writes.
const MAX_DIRECTORY_BYTES: usize = 1 << 10;

/// How much of `dir` the address of `src` taken from it holds, in bytes:
/// all of it, its scheme and host where `src` is from the root, and none
/// where it states its own scheme.
fn copied(dir: &str, src: &str) -> usize {
    if absolute(src) {
        return 0;
    }
    if !src.starts_with(['/', '\\']) {
        return dir.len();
    }
    let host = dir.find("://").map_or(0, |s| s + 3);
    dir[host..].find('/').map_or(dir.len(), |end| host + end)
}

/// The directory of `url`, through its last `/`; a host alone is one.
fn directory(url: &str) -> Option<String> {
    let url = slashes(url.split(['#', '?']).next().unwrap_or(url));
    let path = url.find("://").map_or(0, |s| s + 3);
    match url[path..].rfind('/') {
        Some(at) => Some(url[..=path + at].to_string()),
        None if path > 0 => Some(format!("{url}/")),
        None => None,
    }
}

/// Whether `url` is of `scheme`, its `:` included.
fn has_scheme(url: &str, scheme: &str) -> bool {
    (url.get(..scheme.len())).is_some_and(|s| s.eq_ignore_ascii_case(scheme))
}

/// Whether `url` states its scheme.
fn absolute(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    })
}

/// `url` with the `\` of its path a `/`, as browsers read it, and the path of
/// a Windows file after `file:///`: Word and Internet Explorer also write
/// `file://C:\Docs\page.htm`. As it is where it is neither.
fn slashes(url: &str) -> Cow<'_, str> {
    let (path, query) = url.split_at(url.find('?').unwrap_or(url.len()));
    let file = has_scheme(path, "file:").then(|| path[5..].trim_start_matches(['/', '\\']));
    let drive = file.filter(|p| {
        let b = p.as_bytes();
        b.len() > 1 && b[0].is_ascii_alphabetic() && (b[1] == b':' || b[1] == b'|')
    });
    match drive {
        Some(p) if !path.starts_with("file:///") || path.len() != p.len() + 8 => {
            Cow::Owned(format!("file:///{}{query}", p.replace('\\', "/")))
        }
        _ if path.contains('\\') => Cow::Owned(path.replace('\\', "/") + query),
        _ => Cow::Borrowed(url),
    }
}

/// `address` as every way of writing it writes it: its fragment dropped, the
/// scheme, the host and a Windows drive in one case, `\` a `/`, `.` and `..`
/// taken, and each character `%XX` writes as itself, but for those that mean
/// something else so (`%2F`). The case of its path is kept.
fn normalized(address: &str) -> Vec<u8> {
    let address = address.split('#').next().unwrap_or(address);
    let address = slashes(address);
    let (path, query) = address.split_at(address.find('?').unwrap_or(address.len()));
    // Its scheme and host, then its path.
    let (origin, path) = match path.find("://") {
        Some(s) if absolute(path) => {
            let host = s + 3;
            path.split_at(path[host..].find('/').map_or(path.len(), |e| host + e))
        }
        _ => ("", path),
    };
    let mut out = origin.to_ascii_lowercase().into_bytes();
    let rooted = !origin.is_empty() || path.starts_with('/');
    let mut segments: Vec<&str> = Vec::new();
    let mut listed = path.strip_prefix('/').unwrap_or(path).split('/').peekable();
    while let Some(segment) = listed.next() {
        // One at the end leaves a directory.
        let last = listed.peek().is_none();
        match segment {
            "." => {}
            ".." if segments.last().is_some_and(|&s| s != "..") => {
                segments.pop();
            }
            // Above the root is the root; above no known directory is not.
            ".." if rooted => {}
            _ => {
                segments.push(segment);
                continue;
            }
        }
        if last && !segments.is_empty() {
            segments.push("");
        }
    }
    if rooted {
        out.push(b'/');
    }
    for (i, segment) in segments.iter().enumerate() {
        if i > 0 {
            out.push(b'/');
        }
        match segment.as_bytes() {
            // A drive's letter.
            [d, b':' | b'|'] if i == 0 && origin.eq_ignore_ascii_case("file://") => {
                out.extend([d.to_ascii_uppercase(), b':']);
            }
            s => unescape(s, &mut out),
        }
    }
    unescape(query.as_bytes(), &mut out);
    out
}

/// Write `from` to `out`, each `%XX` as the byte it stands for, but for one
/// that written as itself would separate the parts of an address.
fn unescape(from: &[u8], out: &mut Vec<u8>) {
    let hex = |at: usize| (*from.get(at)? as char).to_digit(16).map(|d| d as u8);
    let mut i = 0;
    while i < from.len() {
        match (from[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                let byte = h << 4 | l;
                if b"/\\?#%&=+;".contains(&byte) {
                    out.extend(from[i..i + 3].to_ascii_uppercase());
                } else {
                    out.push(byte);
                }
                i += 3;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
}

/// The parts of an archive by what names them: where each says it was
/// saved from, and its `Content-ID`. The first of two that say the same.
struct Index<'p> {
    located: HashMap<&'p str, usize>,
    /// By [`normalized`] address, made once one is not found as written.
    normalized: std::cell::OnceCell<HashMap<Vec<u8>, usize>>,
    identified: HashMap<&'p str, usize>,
}

impl<'p> Index<'p> {
    fn of<'a: 'p>(parts: impl IntoIterator<Item = &'p Part<'a>>) -> Self {
        let mut index = Index {
            located: Default::default(),
            normalized: Default::default(),
            identified: Default::default(),
        };
        let mut also = Vec::new();
        for (i, p) in parts.into_iter().enumerate() {
            also.extend(p.also.iter().map(|l| (l.as_str(), i)));
            if let Some(l) = p.location.as_deref() {
                index.located.entry(l).or_insert(i);
            }
            // One still in brackets is no id a `cid:` address gives.
            if let Some(id) = p.id.as_deref().filter(|id| content_id(id) == *id) {
                index.identified.entry(id).or_insert(i);
            }
        }
        // After every address as it is written.
        for (l, i) in also {
            index.located.entry(l).or_insert(i);
        }
        index
    }

    /// The pages `named` are, from a page at `place` ([`Self::find`]), each
    /// with its frame's name, but for those not held and for `own`, the page
    /// itself. The copies that finding them makes are spent from `budget`
    /// before one is made.
    fn pages<'n>(
        &self,
        place: &Place,
        named: &'n [fluree_doc_html::Named],
        own: usize,
        budget: &mut Budget,
    ) -> Result<Vec<(usize, Option<&'n str>)>, TooLarge> {
        for n in named {
            place.spend(&n.address, budget)?;
        }
        let found = named.iter().filter_map(|n| {
            let at = self.find(place, &n.address).filter(|&at| at != own)?;
            Some((at, n.frame.as_deref()))
        });
        Ok(found.collect())
    }

    /// The part `src` names from a page at `place`: by its address from each
    /// of the page's directories ([`resolve`]), else as it is written; or,
    /// as `cid:`, by its `Content-ID`.
    fn find(&self, place: &Place, src: &str) -> Option<usize> {
        let src = src.trim();
        let whole = src.split('#').next().filter(|s| !s.is_empty())?;
        let fragment = &src[whole.len()..];
        if absolute(whole) {
            return self.named(whole, fragment);
        }
        let path = slashes(whole);
        place
            .dirs_of(whole)
            .find_map(|dir| self.named(&resolve(Some(dir), &path), fragment))
            .or_else(|| place.as_written.then(|| self.named(whole, fragment))?)
    }

    /// The part of this `address`: one whose own is written so, its
    /// `fragment` (its `#` included) too, then one written so less the
    /// fragment, then one whose address means the same ([`normalized`]).
    fn named(&self, address: &str, fragment: &str) -> Option<usize> {
        self.at(&format!("{address}{fragment}"))
            .or_else(|| self.at(address))
            .or_else(|| self.near(address, fragment))
    }

    /// The first part whose address means what this one does: one of the
    /// same `fragment` (its `#` included), else of any.
    fn near(&self, address: &str, fragment: &str) -> Option<usize> {
        if has_scheme(address, "cid:") {
            return None;
        }
        let index = self.normalized.get_or_init(|| {
            let mut index = HashMap::new();
            let mut first = |address, i: usize| {
                let first = index.entry(address).or_insert(i);
                *first = i.min(*first);
            };
            for (l, &i) in &self.located {
                let address = normalized(l);
                if let Some(at) = l.find('#') {
                    first([&address, &l.as_bytes()[at..]].concat(), i);
                }
                first(address, i);
            }
            index
        });
        let mut address = normalized(address);
        let len = address.len();
        address.extend(fragment.as_bytes());
        (index.get(&address).or_else(|| index.get(&address[..len]))).copied()
    }

    /// The part of this whole address.
    fn at(&self, address: &str) -> Option<usize> {
        let cid = has_scheme(address, "cid:").then(|| content_id(&address[4..]));
        cid.and_then(|id| {
            (self.identified.get(id)).or_else(|| {
                // A URL writes the characters it cannot hold as `%XX`
                // (RFC 2392), and a saver may write the id as it is.
                let id = fluree_doc_model::percent_decode(id.as_bytes());
                self.identified.get(std::str::from_utf8(&id).ok()?)
            })
        })
        .or_else(|| self.located.get(address))
        .copied()
    }

    /// The name `part`, the `i`-th, goes by, the same whichever way a page
    /// names it, and no other part's: its address, where that finds it, else
    /// its `cid:` URL.
    fn name(&self, i: usize, part: &Part) -> String {
        match (&part.location, &part.id) {
            (Some(l), _) if self.at(l) == Some(i) => l.clone(),
            (_, id) => format!("cid:{}", id.as_deref().unwrap_or_default()),
        }
    }
}

/// The address `src` names from the directory or the page `base`: as it is
/// where it is absolute, else from `base`'s directory (`./` and `../` taken),
/// less any fragment.
fn resolve(base: Option<&str>, src: &str) -> String {
    let src = src.trim();
    let src = src.split('#').next().unwrap_or(src);
    let Some(base) = base.filter(|_| !absolute(src)) else {
        return src.to_string();
    };
    // `//host/a` takes the base's scheme, `/a` its scheme and host.
    if src.starts_with("//") {
        let scheme = base.split_once(':').map_or("", |(s, _)| s);
        return format!("{scheme}:{src}");
    }
    if let Some(path) = src.strip_prefix('/') {
        let host = base.find("://").map_or(0, |s| s + 3);
        let root = base[host..].find('/').map_or(base.len(), |e| host + e);
        return format!("{}/{path}", &base[..root]);
    }
    let dir = base.rsplit_once('/').map_or("", |(d, _)| d);
    let mut parts: Vec<&str> = dir.split('/').collect();
    let floor = base
        .find("://")
        .map_or(0, |s| base[..s + 3].matches('/').count() + 1);
    // A `..` in its query is the query's.
    let (path, query) = src.split_at(src.find('?').unwrap_or(src.len()));
    for seg in path.split('/') {
        match seg {
            "." => {}
            ".." if parts.len() > floor => {
                parts.pop();
            }
            ".." => {}
            _ => parts.push(seg),
        }
    }
    parts.join("/") + query
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Format;
    use fluree_doc_model::scaling::assert_linear;

    /// [`parse`], of an archive the test keeps no other use for.
    fn opened_from(archive: Vec<u8>) -> Result<Archive<'static>, MhtmlError> {
        parse(archive.leak())
    }

    /// An archive as Chrome saves one: `parts` are (header lines, body).
    fn archive(head: &str, related: &str, parts: &[(&str, &str)]) -> Vec<u8> {
        let mut out = format!(
            "{head}MIME-Version: 1.0\r\nContent-Type: multipart/related;\r\n\ttype=\"text/html\";\
             \r\n\tboundary=\"----B\"{related}\r\n\r\n\r\n"
        );
        for (header, body) in parts {
            out.push_str(&format!("------B\r\n{header}\r\n\r\n{body}\r\n"));
        }
        out.push_str("------B--\r\n");
        out.into_bytes()
    }

    const BLINK: &str = "From: <Saved by Blink>\r\n\
        Snapshot-Content-Location: https://example.com/rates\r\n\
        Subject: =?utf-8?Q?Rates=20for=20caf=C3=A9s?=\r\n\
        Date: Fri, 17 Jul 2026 18:48:00 -0000\r\n";

    const PAGE: (&str, &str) = (
        "Content-Type: text/html\r\nContent-ID: <frame-A@mhtml.blink>\r\n\
         Content-Transfer-Encoding: quoted-printable\r\n\
         Content-Location: https://example.com/rates",
        "<!DOCTYPE html><html><head><title>Rates</title><meta name=3D\"author\" content=3D\"Ada Sam=\r\n\
         ple\"></head><body><h1>Caf=C3=A9 rates</h1><p>Opens <a href=3D\"https://example.com/m=\r\n\
         ay\">in May</a>.</p><img src=3D\"https://example.com/x.png\"></body></html>",
    );

    const IMAGE: (&str, &str) = (
        "Content-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\
         Content-Location: https://example.com/x.png",
        "iVBORw0KGgo=",
    );

    fn texts<'a>(a: &'a Archive) -> Vec<&'a str> {
        a.elements.iter().map(|e| e.text.as_str()).collect()
    }

    #[test]
    fn a_saved_page_is_read_as_the_page_not_as_a_message() {
        let bytes = archive(BLINK, "", &[PAGE, IMAGE]);
        assert!(is_mhtml(&bytes));
        assert_eq!(Format::sniff(&bytes), None);
        let read = parse(&bytes).unwrap();
        assert_eq!(read.elements[0].text, "Café rates");
        assert_eq!(read.elements[1].text, "Opens in May.");
        assert_eq!(
            read.elements[1].links.as_ref().unwrap()[0].target,
            fluree_doc_model::Target::Uri {
                uri: "https://example.com/may".into()
            }
        );
        assert!(read
            .elements
            .iter()
            .all(|e| e.provenance == "mhtml" && e.message.is_none()));
        assert_eq!(read.info.title.as_deref(), Some("Rates"));
        assert_eq!(read.info.creators, ["Ada Sample"]);
        assert_eq!(read.info.created, None);
        assert!(read.left_out.is_empty());
    }

    #[test]
    fn a_page_without_a_title_takes_the_archives_subject() {
        let page = (PAGE.0, "<p>Text</p>");
        let read = opened_from(archive(BLINK, "", &[page])).unwrap();
        assert_eq!(read.info.title.as_deref(), Some("Rates for cafés"));
    }

    #[test]
    fn the_root_is_the_part_start_names() {
        let other = (
            "Content-Type: text/html\r\nContent-Location: https://example.com/ad",
            "<p>An advertisement</p>",
        );
        // Named as the root, though it is the second. The other page it
        // sets in no frame: it is not read, and no frame is said left out.
        let bytes = archive(
            BLINK,
            ";\r\n\tstart=\"<frame-A@mhtml.blink>\"",
            &[other, PAGE],
        );
        let read = parse(&bytes).unwrap();
        assert_eq!(read.elements[0].text, "Café rates");
        assert!(!texts(&read).contains(&"An advertisement"));
        assert!(read.left_out.is_empty());
    }

    #[test]
    fn a_page_with_a_part_no_frame_names_reads_the_page_alone() {
        // As Word saves a document with a header: `header.htm`, which the
        // page's style sheet draws in, is no frame of it.
        let page = (
            "Content-Location: file:///C:/D/Report.htm\r\nContent-Type: text/html",
            "<html><head><style>@page S1 {mso-header: url(\"Report_files/header.htm\") h1;}</style>\
             </head><body><p>The report</p></body></html>",
        );
        let header = (
            "Content-Location: file:///C:/D/Report_files/header.htm\r\nContent-Type: text/html",
            "<html><body><div style='mso-element:header' id=h1><p>Page header</p></div></body></html>",
        );
        let read = opened_from(archive("", "", &[page, header])).unwrap();
        assert_eq!(texts(&read), ["The report"]);
        assert!(read.left_out.is_empty());
    }

    #[test]
    fn a_workbook_is_read_as_its_sheets_and_not_its_sheet_tabs() {
        // As Excel saves a workbook of three sheets: the frameset sets the
        // first sheet and the tab bar, whose links open each sheet in the
        // sheet's frame. The tab bar is navigation: the sheets it opens are
        // read, its tabs are not.
        let located = |path: &str| {
            format!("Content-Location: file:///C:/A1/{path}\r\nContent-Type: text/html")
        };
        let book = located("Book1.htm");
        let tabs = located("Book1_files/tabstrip.htm");
        let sheets: Vec<String> = (1..=3)
            .map(|n| located(&format!("Book1_files/sheet00{n}.htm")))
            .collect();
        let parts = [
            (
                book.as_str(),
                "<html><head><title>Plan</title></head><frameset rows=\"*,39\">\
                 <frame src=\"Book1_files/sheet001.htm\" name=\"frSheet\">\
                 <frame src=\"Book1_files/tabstrip.htm\" name=\"frTabs\">\
                 <noframes><body><p>This page uses frames</p></body></noframes></frameset></html>",
            ),
            (sheets[0].as_str(), "<p>Sheet one</p>"),
            (sheets[1].as_str(), "<p>Sheet two</p>"),
            (sheets[2].as_str(), "<p>Sheet three</p>"),
            (
                tabs.as_str(),
                "<table><tr><td><a href=\"sheet001.htm\" target=\"frSheet\">Sheet1</a></td>\
                 <td><a href=\"sheet002.htm\" target=\"frSheet\">Sheet2</a></td>\
                 <td><a href=sheet003.htm target=frSheet>Sheet3</a></td></tr></table>",
            ),
        ];
        let read = opened_from(archive("", "", &parts)).unwrap();
        assert_eq!(texts(&read), ["Sheet one", "Sheet two", "Sheet three"]);
        assert_eq!(read.info.title.as_deref(), Some("Plan"));
        assert!(read.left_out.is_empty());
        // A sheet the tab bar opens that links to another sheet, in the
        // sheet's frame, is still a sheet, not navigation.
        let mut linked = parts;
        linked[2].1 = "<table><tr><td>Sheet two</td>\
             <td><a href=\"sheet003.htm#RANGE!A1\" target=\"frSheet\">go</a></td></tr></table>";
        let read = opened_from(archive("", "", &linked)).unwrap();
        assert_eq!(
            texts(&read),
            ["Sheet one", "Sheet two", "go", "Sheet three"],
            "{:?}",
            texts(&read)
        );
        // Nor does a link from the first sheet to the third take the
        // third out of the tabs' order.
        let mut linked = parts;
        linked[1].1 = "<p>Sheet one</p><p><a href=sheet003.htm target=frSheet>go</a></p>";
        let read = opened_from(archive("", "", &linked)).unwrap();
        assert_eq!(
            texts(&read),
            ["Sheet one", "go", "Sheet two", "Sheet three"]
        );
    }

    #[test]
    fn a_page_a_menu_opens_is_read_whatever_it_links_to() {
        // A site's menu opens its pages in the frame `main`; the page it
        // opens links back to another in that frame, its own.
        let part = |path: &str, text: &'static str| {
            (
                format!("Content-Type: text/html\r\nContent-Location: http://x/{path}"),
                text,
            )
        };
        let parts = [
            part(
                "",
                "<frameset cols=\"20%,*\"><frame src=menu name=menu><frame src=home name=main></frameset>",
            ),
            part(
                "menu",
                "<a href=home target=main>Home</a> <a href=news target=main>News</a>",
            ),
            part("home", "<p>Home text</p>"),
            part(
                "news",
                "<p>News text</p><p><a href=home target=main>Back</a></p>",
            ),
        ];
        let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (h.as_str(), *b)).collect();
        let read = opened_from(archive("", "", &parts)).unwrap();
        assert_eq!(texts(&read), ["Home text", "News text", "Back"]);
        assert!(read.left_out.is_empty());
    }

    /// A site saved as a frameset of `menu` and `main` (`home`), with the
    /// other pages in `rest`, (path, HTML).
    fn site(rest: &[(&str, &str)]) -> Archive<'static> {
        site_of(
            "<frameset cols=\"20%,*\"><frame src=menu name=menu>\
             <frame src=home name=main></frameset>",
            rest,
        )
    }

    /// The archive of a site whose root, `http://x/`, is `frameset`, and
    /// whose other pages are `rest`, each at `http://x/` and its path.
    fn site_of(frameset: &str, rest: &[(&str, &str)]) -> Archive<'static> {
        let parts: Vec<(String, &str)> = [("", frameset)]
            .iter()
            .chain(rest)
            .map(|(path, body)| {
                (
                    format!("Content-Type: text/html\r\nContent-Location: http://x/{path}"),
                    *body,
                )
            })
            .collect();
        let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (h.as_str(), *b)).collect();
        opened_from(archive("", "", &parts)).unwrap()
    }

    #[test]
    fn a_page_whose_links_open_no_page_held_is_read() {
        // Saved as a browser saves a framed site, the pages shown alone:
        // the article links to a page the archive does not hold.
        let read = site(&[
            ("menu", "<a href=home target=main>Home</a>"),
            (
                "home",
                "<p>Home text</p><p><a href=submenu target=menu>More</a></p>",
            ),
        ]);
        assert_eq!(texts(&read), ["Home text", "More"]);
        // A menu none of whose pages is held is read as the page it is.
        let read = site(&[
            (
                "menu",
                "<p>Menu</p><a href=a target=main>A</a> <a href=b target=main>B</a>",
            ),
            ("home", "<p>Home text</p>"),
        ]);
        assert_eq!(texts(&read), ["Menu", "A B", "Home text"]);
        // Nor is one that opens itself alone in another frame navigation.
        let read = site(&[
            ("menu", "<a href=menu target=main>Enlarge</a>"),
            ("home", "<p>Home text</p>"),
        ]);
        assert_eq!(texts(&read), ["Enlarge", "Home text"]);
    }

    #[test]
    fn the_pages_a_read_page_opens_in_its_own_frame_are_read_after_it() {
        // The menu opens a table of contents in `main`, whose links open
        // the chapters there in turn.
        let read = site(&[
            (
                "menu",
                "<a href=home target=main>Home</a> <a href=toc target=main>Contents</a>",
            ),
            ("home", "<p>Home text</p>"),
            (
                "toc",
                "<p><a href=ch1 target=main>Chapter 1</a> <a href=ch2 target=main>Chapter 2</a></p>",
            ),
            // A chapter is a page, whatever it opens in the menu.
            (
                "ch1",
                "<p>Chapter one</p><p><a href=menu target=menu>Menu</a></p>",
            ),
            ("ch2", "<p>Chapter two</p>"),
        ]);
        assert_eq!(
            texts(&read),
            [
                "Home text",
                "Chapter 1 Chapter 2",
                "Chapter one Menu",
                "Chapter two"
            ]
        );
    }

    #[test]
    fn a_page_a_menu_opens_is_read_though_it_opens_a_page_in_the_menu() {
        // The news page the menu opens in `main` links to a sub-menu, held,
        // in `menu`: it is a page, not navigation. The sub-menu it opens is
        // read after, as a page too, for what it opens.
        let read = site(&[
            (
                "menu",
                "<a href=home target=main>Home</a> <a href=news target=main>News</a>",
            ),
            ("home", "<p>Home text</p>"),
            (
                "news",
                "<p>News text</p><a href=menu2 target=menu>More menus</a>",
            ),
            ("menu2", "<a href=home target=main>Home</a>"),
        ]);
        assert_eq!(
            texts(&read),
            ["Home text", "News text", "More menus", "Home"]
        );
    }

    #[test]
    fn what_a_menu_a_menu_opens_opens_is_read() {
        // Two levels of navigation: the top bar opens a section's menu in
        // `side`, and that menu its articles in `main`. A menu so opened is
        // read as a page, and the articles it opens are read too.
        let read = site_of(
            "<frameset rows=\"10%,*\"><frame src=top name=top>\
             <frameset cols=\"20%,*\"><frame src=side1 name=side>\
             <frame src=home name=main></frameset></frameset>",
            &[
                (
                    "top",
                    "<a href=side1 target=side>Section 1</a> <a href=side2 target=side>Section 2</a>",
                ),
                (
                    "side1",
                    "<a href=a1 target=main>Article 1</a> <a href=a2 target=main>Article 2</a>",
                ),
                ("side2", "<a href=b1 target=main>Article B1</a>"),
                ("home", "<p>Home text</p>"),
                ("a1", "<p>Article one text</p>"),
                ("a2", "<p>Article two text</p>"),
                ("b1", "<p>Article B one text</p>"),
            ],
        );
        assert_eq!(
            texts(&read),
            [
                "Article 1 Article 2",
                "Article B1",
                "Home text",
                "Article one text",
                "Article two text",
                "Article B one text"
            ]
        );
        assert!(read.left_out.is_empty());
    }

    #[test]
    fn a_link_back_to_a_frame_the_frameset_sets_leaves_it_navigation() {
        // The top bar opens an article in `main` that links back to its
        // section's menu, which the frameset sets in `side`: the menu is
        // still navigation, its links read in its place, not a page.
        let read = |article: &str| {
            let a1 = format!("<p>Article one text</p>{article}");
            let read = site_of(
                "<frameset rows=\"10%,*\"><frame src=top name=top>\
                 <frameset cols=\"20%,*\"><frame src=home name=main>\
                 <frame src=side name=side></frameset></frameset>",
                &[
                    ("top", "<a href=a1 target=main>Article 1</a>"),
                    ("a1", &a1),
                    (
                        "side",
                        "<a href=s1 target=main>S1</a> <a href=s2 target=main>S2</a>",
                    ),
                    ("home", "<p>Home text</p>"),
                    ("s1", "<p>S one text</p>"),
                    ("s2", "<p>S two text</p>"),
                ],
            );
            assert!(read.left_out.is_empty());
            texts(&read)
                .iter()
                .map(|t| t.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            read(""),
            ["Article one text", "Home text", "S one text", "S two text"]
        );
        assert_eq!(
            read("<p><a href=side target=side>Back to section</a></p>"),
            [
                "Article one text",
                "Back to section",
                "Home text",
                "S one text",
                "S two text"
            ]
        );
    }

    #[test]
    fn a_page_that_shows_text_beside_its_links_is_never_navigation() {
        let two = |first: &'static str, second: &'static str, pages: [(&str, &str); 2]| {
            let frameset =
                format!("<frameset><frame src={first} name={first}><frame src={second} name={second}></frameset>");
            let read = site_of(&frameset, &pages);
            assert!(read.left_out.is_empty());
            texts(&read).join("/")
        };
        // An essay and its notes, each linking to the other.
        let essay = "<p>The essay<a href=notes#1 target=notes>1</a> goes on.</p>";
        let notes = "<p><a name=1></a>The note. <a href=essay target=essay>Back</a></p>";
        assert_eq!(
            two("essay", "notes", [("essay", essay), ("notes", notes)]),
            "The essay1 goes on./The note. Back"
        );
        // A home page that links back to the menu, which comes first, last.
        let home = "<p>Welcome.</p><p><a href=menu target=menu>Menu</a></p>";
        let menu = "<a href=home target=home>Home</a>";
        let pages = [("home", home), ("menu", menu)];
        assert_eq!(two("menu", "home", pages), "Welcome./Menu");
        assert_eq!(two("home", "menu", pages), "Welcome./Menu");
        // A document and its contents, which says so in a heading.
        let toc = "<h2>Contents</h2><a href=body#2 target=body>Section 2</a>";
        let body = "<p>Section 2 text</p><a href=toc target=toc>Contents</a>";
        assert_eq!(
            two("toc", "body", [("toc", toc), ("body", body)]),
            "Contents/Section 2/Section 2 text/Contents"
        );
        // A menu that holds an address and opening hours: what it opens
        // comes after it.
        let menu = "<p>12 Mill Lane, open nine to five</p>\
                    <a href=home target=main>Home</a> | <a href=news target=main>News</a>";
        let read = site(&[
            ("menu", menu),
            ("home", "<p>Home text</p>"),
            ("news", "<p>News text</p>"),
        ]);
        assert_eq!(
            texts(&read),
            [
                "12 Mill Lane, open nine to five",
                "Home | News",
                "Home text",
                "News text"
            ]
        );
        // One that shows its links alone, set apart, is a menu.
        let read = site(&[
            (
                "menu",
                "<img src=logo.png><a href=news target=main>News</a> | ",
            ),
            ("home", "<p>Home text</p>"),
            ("news", "<p>News text</p>"),
        ]);
        assert_eq!(texts(&read), ["News text", "Home text"]);
    }

    #[test]
    fn every_page_a_frameset_s_pages_link_to_is_read_once() {
        let pages = |menu: &str| {
            let read = site(&[
                ("menu", menu),
                ("home", "<p>Home text</p>"),
                ("news", "<p>News text</p>"),
            ]);
            assert!(read.left_out.is_empty(), "{menu}: {:?}", read.left_out);
            texts(&read).join("/")
        };
        let (menu_s_place, after) = ("News text/Home text", "News/Home text/News text");
        for (menu, read) in [
            // Navigation, by the frame its `<base>` gives its links, or by
            // the areas of an image.
            ("<base target=main><a href=news>News</a>", menu_s_place),
            (
                "<img src=m.png usemap=#m><map><area href=news target=main></map>",
                menu_s_place,
            ),
            (
                "<base target=_self><a href=news target=main>News</a>",
                menu_s_place,
            ),
            // In a window, or in the menu's own frame: read as a page, and
            // what it opens after all the frames.
            ("<a href=news target=_blank>News</a>", after),
            ("<a href=news target=menu>News</a>", after),
            ("<a href=news target=''>News</a>", after),
            ("<a href=news>News</a>", after),
            (
                "<base target=main><a href=news target=_self>News</a>",
                after,
            ),
            // A link of navigation's in its own frame.
            (
                "<a href=news>News</a> <a href=home target=main>Home</a>",
                "Home text/News text",
            ),
        ] {
            assert_eq!(pages(menu), read, "{menu}");
        }
        // A table of contents that the menu opens, its chapters linked with
        // no target, each to the next and back.
        let read = site(&[
            ("menu", "<a href=toc target=main>Contents</a>"),
            ("home", "<p>Home text</p>"),
            ("ch2", "<p>Two</p><a href=ch1>Back</a> <a href=ch3>On</a>"),
            ("ch1", "<p>One</p><a href=toc>Up</a> <a href=ch2>On</a>"),
            ("ch3", "<p>Three</p><a href=ch2>Back</a>"),
            ("toc", "<p>Chapters</p><a href=ch1>1</a> <a href=ch2>2</a>"),
        ]);
        assert_eq!(
            texts(&read),
            [
                "Chapters",
                "1 2",
                "Home text",
                "One",
                "Up On",
                "Two",
                "Back On",
                "Three",
                "Back"
            ]
        );
        assert!(read.left_out.is_empty());
    }

    #[test]
    fn a_menu_is_navigation_though_the_frame_it_opens_is_set_after_it() {
        // `main` is set by a frameset of its own, read after the menu.
        let read = site_of(
            "<frameset><frame src=menu name=menu><frame src=right></frameset>",
            &[
                ("menu", "<a href=news target=main>News</a>"),
                (
                    "right",
                    "<frameset><frame src=top><frame src=home name=main></frameset>",
                ),
                ("top", "<p>Banner</p>"),
                ("home", "<p>Home text</p>"),
                ("news", "<p>News text</p>"),
            ],
        );
        assert_eq!(texts(&read), ["News text", "Banner", "Home text"]);
    }

    #[test]
    fn a_frameset_s_page_that_nothing_read_opens_is_said() {
        // A workbook's hidden sheet, which no tab opens; a slide a script
        // does; a part that says neither where it is from nor its id.
        let at = |path: &str| format!("Content-Location: file:///C:/B/{path}");
        let frames = "<frameset><frame src=s1.htm name=s><frame src=tabs.htm></frameset>";
        let tabs = "<a href=s1.htm target=s>1</a> <a href='javascript:go(2)'>2</a>";
        let bytes = archive_of(&[
            page(&at("b.htm"), frames),
            page(&at("s1.htm"), "<p>One</p><iframe src=ad.htm></iframe>"),
            page(&at("tabs.htm"), tabs),
            page(&at("s2.htm"), "<p>Hidden</p>"),
            page("Content-ID: <slide2>", "<p>Two</p>"),
            page("X-None: 1", "<p>Three</p>"),
            page(&at("ad.htm"), "<p>An advertisement</p>"),
            image(&at("i.png")),
        ]);
        let read = parse(&bytes).unwrap();
        assert_eq!(texts(&read), ["One"]);
        assert_eq!(
            read.left_out,
            [
                "page file:///C:/B/s2.htm",
                "page cid:slide2",
                "page with no address",
                "page file:///C:/B/ad.htm"
            ]
        );
    }

    #[test]
    fn the_pages_held_that_a_page_links_to_are_read_after_it() {
        // A contents page and its chapters, each read once, the one a
        // chapter alone links to too; a page header and an advertisement,
        // which no link opens, are not.
        let read = site_of(
            "<p>Contents</p><a href=ch2 target=main>Two</a> <a href=ch1#s>One</a> \
             <a href=ch2>Two</a> <a href=gone>Gone</a><iframe src=ad></iframe>",
            &[
                ("ch1", "<p>First</p><a href=notes>Notes</a>"),
                ("ch2", "<p>Second</p><a href=''>Contents</a>"),
                ("header.htm", "<p>Page header</p>"),
                ("ad", "<p>An advertisement</p>"),
                ("notes", "<p>Noted</p>"),
            ],
        );
        let contents = ["Contents", "Two One Two Gone"];
        let chapters = ["Second", "Contents", "First", "Notes", "Noted"];
        assert_eq!(texts(&read), [&contents[..], &chapters[..]].concat());
        assert_eq!(read.left_out, ["the pages in its frames"]);
        // A frame the page links to as well is read, and nothing is left.
        let read = site_of(
            "<p>News</p><iframe src=more></iframe><a href=more>More</a>",
            &[("more", "<p>The rest</p>")],
        );
        assert_eq!(texts(&read), ["News", "More", "The rest"]);
        assert!(read.left_out.is_empty());
        // A frameset it links to is read as its frames, and what else the
        // archive holds is still a page's, not a frameset's.
        let read = site_of(
            "<p>News</p><a href=site>Site</a>",
            &[
                ("site", "<frameset><frame src=home></frameset>"),
                ("home", "<p>Home text</p>"),
                ("header.htm", "<p>Page header</p>"),
            ],
        );
        assert_eq!(texts(&read), ["News", "Site", "Home text"]);
        assert!(read.left_out.is_empty());
    }

    #[test]
    fn a_page_that_shows_no_text_says_each_page_it_leaves_unread() {
        // A frameset where a browser takes none: in the page's body, or
        // after something it draws.
        let frames = "<frameset><frame src=a><frame src=b></frameset>";
        let parts = [("a", "<p>A</p>"), ("b", "<p>B</p>")];
        let both = ["page http://x/a", "page http://x/b"];
        for before in [
            "<body>",
            "<img src=logo.png>",
            "<img src=logo.png alt=Logo>",
        ] {
            let read = site_of(&format!("{before}{frames}"), &parts);
            assert!(read.elements.iter().all(|e| e.kind == "doco:Figure"));
            assert_eq!(read.left_out, both, "{before}");
        }
        // One that shows text is no such page.
        let read = site_of(&format!("<p>Text</p>{frames}"), &parts);
        assert_eq!(texts(&read), ["Text"]);
        assert!(read.left_out.is_empty());
        // What a page with no text links to is read, and not said.
        let read = site_of("<map><area href=a></map>", &parts);
        assert_eq!(texts(&read), ["A"]);
        assert_eq!(read.left_out, both[1..]);
    }

    #[test]
    fn a_frame_that_shows_no_html_is_said() {
        let at = |path: &str| format!("Content-Location: http://x/{path}");
        let text = |path| {
            let (head, body) = page(&at(path), "Plain text");
            (head.replace("text/html", "text/plain"), body)
        };
        let rest = [
            page(&at("home"), "<p>Home text</p>"),
            text("notes.txt"),
            image(&at("i.png")),
            image(&at("drawn.png")),
        ];
        let read = |html: &str| {
            let bytes = archive_of(&[&[page(&at(""), html)], &rest[..]].concat());
            let read = parse(&bytes).unwrap();
            (texts(&read).join("/"), read.left_out)
        };
        let frames = "<frameset><frame src=i.png><frame src=home><frame src=notes.txt>\
                      <frame src=notes.txt><frame src=gone.txt></frameset>";
        let said = ["page http://x/notes.txt", "page http://x/i.png"].map(String::from);
        assert_eq!(read(frames), ("Home text".into(), said.to_vec()));
        // None of them a page: the frameset is read as the one it is.
        let (text, left_out) = read("<frameset><frame src=notes.txt></frameset>");
        assert_eq!((text.as_str(), left_out.len()), ("", 2));
        assert!(left_out.contains(&said[0]));
        // In a page's own frame, as any page there.
        let (text, left_out) = read("<p>News</p><iframe src=notes.txt></iframe>");
        assert_eq!(text, "News");
        assert_eq!(left_out, ["the pages in its frames"]);
        // A text and a page of one address: the page is read.
        let both = [
            page(&at(""), "<frameset><frame src=a></frameset>"),
            (page(&at("a"), "").0.replace("html", "plain"), "A".into()),
            page(&at("a"), "<p>A</p>"),
        ];
        let bytes = archive_of(&both);
        let read = parse(&bytes).unwrap();
        assert_eq!(texts(&read), ["A"]);
        assert!(read.left_out.is_empty());
    }

    #[test]
    fn a_page_that_frames_its_site_again_is_not_the_root() {
        // The frameset's own page sets the frameset in a frame, itself or
        // through another, and a page nothing frames comes after.
        let frameset = "<frameset><frame src=home></frameset>";
        let z = ("z", "<p>Z</p>");
        let again = "<p>Home text</p><iframe src='/'></iframe>";
        let read = site_of(frameset, &[("home", again), z]);
        assert_eq!(texts(&read), ["Home text"]);
        assert_eq!(read.left_out, ["page http://x/z"]);
        let through = "<p>Home text</p><iframe src=ring></iframe>";
        let ring = ("ring", "<p>Ring</p><iframe src='/'></iframe>");
        let read = site_of(frameset, &[("home", through), ring, z]);
        assert_eq!(texts(&read), ["Home text"]);
        assert_eq!(read.left_out, ["page http://x/ring", "page http://x/z"]);
        // One that a page it does not show frames is not the root.
        let outer = ("outer", "<p>Outer</p><iframe src='/'></iframe>");
        let read = site_of(frameset, &[("home", "<p>Home text</p>"), outer]);
        assert_eq!(texts(&read), ["Outer"]);
    }

    #[test]
    fn the_pages_left_unread_are_named_to_a_bound_and_counted() {
        use crate::mapi::MAX_NOTES;
        let long = "é".repeat(200);
        let names: Vec<String> = (0..MAX_NOTES + 5).map(|i| format!("{i}{long}")).collect();
        let hidden = names.iter().map(|n| (n.as_str(), "<p>Hidden</p>"));
        let read = |n: usize| {
            let home = [("home", "<p>Home</p>")].into_iter();
            let pages: Vec<(&str, &str)> = home.chain(hidden.clone()).take(n + 1).collect();
            site_of("<frameset><frame src=home></frameset>", &pages).left_out
        };
        assert_eq!(read(MAX_NOTES).len(), MAX_NOTES);
        let said = read(names.len());
        assert_eq!(said.len(), MAX_NOTES + 1);
        assert_eq!(said[MAX_NOTES], "and 5 more");
        assert!(said[0].starts_with("page http://x/0é") && said[0].ends_with("é…"));
        assert_eq!(said[0].chars().count(), "page ".len() + 101);
    }

    #[test]
    fn links_by_the_thousand_take_time_by_their_number() {
        let run = |bytes: &Vec<u8>| drop(parse(bytes).unwrap());
        let at = "Content-Location: https://example.com/";
        // Each page links to every other, as a site's do: each is read once.
        assert_linear(
            "pages that link to the next and the first",
            1_000,
            |n| {
                let mut parts = vec![page(at, "<frameset><frame src=p0 name=f></frameset>")];
                parts.extend((0..n).map(|i| {
                    let html = format!("<p>T</p><a href=p{}>On</a><a href=p0>Top</a>", i + 1);
                    page(&format!("{at}p{i}"), &html)
                }));
                archive_of(&parts)
            },
            run,
        );
        assert_linear(
            "links of a page to one other",
            4_000,
            |n| {
                archive_of(&[
                    page(at, "<frameset><frame src=p0 name=f></frameset>"),
                    page(&format!("{at}p0"), &"<a href=p1 target=g>On</a>".repeat(n)),
                    page(&format!("{at}p1"), "<p>T</p>"),
                ])
            },
            run,
        );
    }

    #[test]
    fn a_frameset_reads_the_frames_it_names_wherever_they_are_set() {
        // A frameset in a frame of a frameset, a frame named by its
        // `Content-ID`, and a page none of them names.
        let part = |head: &str, text: &str| (head.to_string(), text.to_string());
        let parts = [
            part(
                "Content-Type: text/html\r\nContent-Location: http://x/",
                "<frameset><frame src=\"left\"><frame src=\"cid:main@x\"></frameset>",
            ),
            part(
                "Content-Type: text/html\r\nContent-Location: http://x/other",
                "<p>Other</p>",
            ),
            part(
                "Content-Type: text/html\r\nContent-Location: http://x/left",
                "<frameset><frame src=\"top\"><frame src=\"bottom\"></frameset>",
            ),
            part(
                "Content-Type: text/html\r\nContent-ID: <main@x>",
                "<p>Main</p>",
            ),
            part(
                "Content-Type: text/html\r\nContent-Location: http://x/bottom",
                "<p>Bottom</p>",
            ),
            part(
                "Content-Type: text/html\r\nContent-Location: http://x/top",
                "<p>Top</p>",
            ),
        ];
        let parts: Vec<(&str, &str)> = parts
            .iter()
            .map(|(h, b)| (h.as_str(), b.as_str()))
            .collect();
        let read = opened_from(archive("", "", &parts)).unwrap();
        assert_eq!(texts(&read), ["Top", "Bottom", "Main"]);
        assert_eq!(read.left_out, ["page http://x/other"]);
        // A frameset the archive holds none of the frames of is read as the
        // page it is.
        let alone = (
            "Content-Type: text/html\r\nContent-Location: http://x/",
            "<frameset><frame src=\"gone\"><noframes><body><p>No frames</p></body></noframes></frameset>",
        );
        let read = opened_from(archive(BLINK, "", &[alone, parts[1]])).unwrap();
        assert!(
            texts(&read).concat().contains("No frames"),
            "{:?}",
            texts(&read)
        );
        assert!(!texts(&read).contains(&"Other"));
    }

    #[test]
    fn a_frameset_is_read_as_its_frames() {
        // As Excel saves a workbook: no header but MIME's, the sheets frames.
        let sheets = [
            (
                "Content-Location: file:///C:/A1/Book1.htm\r\nContent-Type: text/html; charset=\"us-ascii\"",
                "<html><head><title>Plan</title></head><frameset rows=\"*,39\"><frame src=\"Book1_files/sheet001.htm\">\
                 <frame src=\"Book1_files/sheet002.htm\"><noframes><body><p>This page uses frames</p></body></noframes></frameset></html>",
            ),
            (
                "Content-Location: file:///C:/A1/Book1_files/sheet001.htm\r\nContent-Type: text/html; charset=\"windows-1251\"\
                 \r\nContent-Transfer-Encoding: base64",
                // `<p>Привет</p>` in Windows-1251.
                "PHA+z/Do4uXyPC9wPg==",
            ),
            (
                "Content-Location: file:///C:/A1/Book1_files/sheet002.htm\r\nContent-Type: text/html",
                "<table><tr><th>Site</th><th>Cost</th></tr><tr><td>Leeds</td><td>12</td></tr></table>",
            ),
        ];
        let bytes = archive("", "", &sheets);
        assert!(is_mhtml(&bytes));
        let read = parse(&bytes).unwrap();
        assert_eq!(read.elements[0].text, "Привет");
        assert_eq!(read.elements[1].kind, "doco:Table");
        assert_eq!(read.elements[1].id, "elem-00002");
        assert_eq!(read.info.title.as_deref(), Some("Plan"));
        assert!(read.left_out.is_empty());
    }

    #[test]
    fn a_page_labelled_x_user_defined_is_read_as_one_that_declares_no_charset() {
        // As Internet Explorer 8 saves a page in Windows-1252 whose charset
        // it did not know: `<p>Café crème brûlée</p>`.
        let page = (
            "Content-Type: text/html;\r\n\tcharset=\"x-user-defined\"\r\n\
             Content-Transfer-Encoding: quoted-printable\r\n\
             Content-Location: http://example.com/menu",
            "<p>Caf=E9 cr=E8me br=FBl=E9e</p>",
        );
        let ie8 = "From: \"Saved by Windows Internet Explorer 8\"\r\nSubject: Menu\r\n";
        let read = opened_from(archive(ie8, "", &[page])).unwrap();
        assert_eq!(texts(&read), ["Café crème brûlée"]);
        // Labelled so by the page's own `<meta>`, its part naming none.
        let page = (
            "Content-Type: text/html\r\n\
             Content-Transfer-Encoding: quoted-printable\r\n\
             Content-Location: http://example.com/menu",
            "<html><head><meta http-equiv=3DContent-Type content=3D\"text/html; =\r\n\
             charset=3Dx-user-defined\"></head><body><p>Caf=E9 cr=E8me br=FBl=E9e</p></body></html>",
        );
        let read = opened_from(archive(ie8, "", &[page])).unwrap();
        assert_eq!(texts(&read), ["Café crème brûlée"]);
    }

    #[test]
    fn an_xhtml_page_is_read_as_the_xml_it_is() {
        // Its `<title/>`, read as HTML, would take in the whole page.
        let page = (
            "Content-Type: application/xhtml+xml\r\nContent-Location: https://example.com/",
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title/></head>\
             <body><h1>Head</h1><p>Body <![CDATA[x<y]]></p></body></html>",
        );
        let read = opened_from(archive(BLINK, "", &[page])).unwrap();
        assert_eq!(texts(&read), ["Head", "Body x<y"]);
    }

    #[test]
    fn the_root_is_found_whatever_start_writes_and_without_it_is_no_frame() {
        let frame = (
            "Content-Type: text/html\r\nContent-Location: https://example.com/ad\r\n\
             Content-ID: <ad>",
            "<p>An advertisement</p>",
        );
        let page = (
            "Content-Type: text/html\r\nContent-Location: https://example.com/news/today\r\n\
             Content-ID: <root>",
            "<h1>News</h1><IFRAME width=1 src='../ad#top'></IFRAME>",
        );
        for start in [";\r\n\tstart=\"root\"", "; start=\" <root> \"", ""] {
            let read = opened_from(archive(BLINK, start, &[frame, page])).unwrap();
            assert_eq!(texts(&read), ["News"], "{start}");
            assert_eq!(read.left_out, ["the pages in its frames"]);
        }
        // A frameset listed after its frames, as its frames name it.
        let sheet = (
            "Content-Type: text/html\r\nContent-Location: file:///C:/A1/Book1_files/sheet001.htm",
            "<p>Sheet one</p>",
        );
        let frameset = (
            "Content-Type: text/html\r\nContent-Location: file:///C:/A1/Book1.htm",
            "<html><frameset><frame src=\"Book1_files/sheet001.htm\"></frameset></html>",
        );
        let read = opened_from(archive("", "", &[sheet, frameset])).unwrap();
        assert_eq!(texts(&read), ["Sheet one"]);
        assert!(read.left_out.is_empty());
        // Where every page is someone's frame, the first.
        let a = (
            "Content-Location: http://x/a\r\nContent-Type: text/html",
            "<p>A</p><frame src=b>",
        );
        let b = (
            "Content-Location: http://x/b\r\nContent-Type: text/html",
            "<p>B</p><frame src=a>",
        );
        assert_eq!(
            texts(&opened_from(archive(BLINK, "", &[a, b])).unwrap()),
            ["A"]
        );
        // Two pages, neither the other's frame: `start` names the second,
        // with its angle brackets or without them, spaces around it or
        // inside them.
        let first = ("Content-Type: text/html\r\nContent-ID: <a>", "<p>First</p>");
        let second = (
            "Content-Type: text/html\r\nContent-ID: <b>",
            "<p>Second</p>",
        );
        for start in [
            "; start=\"<b>\"",
            "; start=\" <b> \"",
            "; start=\" b \"",
            "; start=\"< b >\"",
            "; start=b",
        ] {
            let read = opened_from(archive(BLINK, start, &[first, second])).unwrap();
            assert_eq!(texts(&read), ["Second"], "{start}");
        }
    }

    #[test]
    fn a_start_that_names_no_page_finds_the_root_as_none_would() {
        // `start` names the image, listed before a frame and the page that
        // sets it: the root is the page no other frames, not the next one.
        let image = (
            "Content-Type: image/png\r\nContent-ID: <img>\r\n\
             Content-Location: https://example.com/x.png",
            "iVBORw0KGgo=",
        );
        let frame = (
            "Content-Type: text/html\r\nContent-Location: https://example.com/ad",
            "<p>An advertisement</p>",
        );
        let page = (
            "Content-Type: text/html\r\nContent-Location: https://example.com/news",
            "<h1>News</h1><iframe src=ad></iframe>",
        );
        let read = opened_from(archive(BLINK, "; start=\"<img>\"", &[image, frame, page])).unwrap();
        assert_eq!(texts(&read), ["News"]);
    }

    #[test]
    fn the_page_start_names_is_the_root_though_another_frames_it() {
        let at = "Content-Location: https://example.com/";
        let news = page(
            &format!("{at}news"),
            "<h1>News</h1><iframe src=ad></iframe>",
        );
        let named = |text: &str, path: &str| {
            let head = format!("{at}{path}\r\nContent-ID: <root>");
            page(&head, &format!("<p>{text}</p>"))
        };
        let read = |parts: &[(String, String)]| {
            let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (&**h, &**b)).collect();
            let read = opened_from(archive(BLINK, "; start=root", &parts)).unwrap();
            texts(&read).join("/")
        };
        assert_eq!(read(&[news.clone(), named("Ad", "ad")]), "Ad");
        // Of two of one id, the first, as of two of one address; and the
        // first that holds a page.
        let two = [news, named("Ad", "ad"), named("Other", "other")];
        assert_eq!(read(&two), "Ad");
        let picture = image(&format!("{at}x.png\r\nContent-ID: <root>"));
        assert_eq!(read(&[&[picture], &two[1..]].concat()), "Ad");
        let within = |p: &(String, String)| nested(&[(&p.0, &p.1)]);
        assert_eq!(read(&[within(&two[1]), within(&two[2])]), "Ad");
    }

    #[test]
    fn a_frame_is_found_where_its_page_says() {
        let base = Some("https://example.com/news/today?x=1");
        for (src, to) in [
            ("ad", "https://example.com/news/ad"),
            ("./ad#top", "https://example.com/news/ad"),
            ("../ad", "https://example.com/ad"),
            ("../../../ad", "https://example.com/ad"),
            ("/ad", "https://example.com/ad"),
            ("../ad?of=a/../b", "https://example.com/ad?of=a/../b"),
            ("//cdn.example.com/ad", "https://cdn.example.com/ad"),
            ("http://other.example/ad", "http://other.example/ad"),
        ] {
            assert_eq!(resolve(base, src), to, "{src}");
        }
        assert_eq!(resolve(None, "ad"), "ad");
    }

    #[test]
    fn a_page_saved_with_no_parts_is_an_archive() {
        let bytes = b"From: <Saved by Microsoft Internet Explorer 5>\r\nSubject: Notice\r\n\
            MIME-Version: 1.0\r\nContent-Type: text/html; charset=\"utf-8\"\r\n\
            Content-Location: http://example.com/\r\n\r\n<p>Closed on Monday.</p>";
        assert!(is_mhtml(bytes));
        assert_eq!(texts(&parse(bytes).unwrap()), ["Closed on Monday."]);
    }

    /// A multipart/alternative of `parts`, as a part of an archive.
    fn nested(parts: &[(&str, &str)]) -> (String, String) {
        let header = "Content-Type: multipart/alternative;\r\n\tboundary=\"----N\"";
        let mut body = String::new();
        for (header, text) in parts {
            body.push_str(&format!("------N\r\n{header}\r\n\r\n{text}\r\n"));
        }
        body.push_str("------N--\r\n");
        (header.into(), body)
    }

    #[test]
    fn a_page_in_a_multipart_of_its_own_is_the_archives() {
        // As WizMime saves one, beside the page's text, located nowhere; its
        // sender is the program, with its author's address.
        let html = ("Content-Type: text/html", "<p>The problem</p>");
        let (header, body) = nested(&[("Content-Type: text/plain", "The problem, as text"), html]);
        let bytes = archive(
            "From: Maker WizMime<maker@example.com>\r\nSubject: Problem\r\n",
            "",
            &[(&header, &body), IMAGE],
        );
        assert!(is_mhtml(&bytes));
        let read = parse(&bytes).unwrap();
        assert_eq!(texts(&read), ["The problem"]);
        assert_eq!(read.info.title.as_deref(), Some("Problem"));

        // As Internet Explorer 8 saves a frameset: it and its frame.
        let frameset = (
            "Content-Type: text/html\r\nContent-Location: http://example.com/",
            "<html><head><title>Music</title></head><frameset><frame src=\"a\"></frameset></html>",
        );
        let frame = (
            "Content-Type: text/html\r\nContent-Location: http://example.com/a",
            "<h1>Carols</h1><p>In four parts.</p>",
        );
        let (header, body) = nested(&[frameset, frame]);
        let bytes = archive(
            "From: \"Saved by Windows Internet Explorer 8\"\r\nSubject: Music\r\n",
            "",
            &[(&header, &body), IMAGE],
        );
        assert!(is_mhtml(&bytes));
        let read = parse(&bytes).unwrap();
        assert_eq!(texts(&read), ["Carols", "In four parts."]);
        assert!(read.left_out.is_empty());
        // `start` may name the multipart: its first page is the root.
        let header = format!("{header}\r\nContent-ID: <root>");
        let other = ("Content-Type: text/html", "<p>A widget</p>");
        let start = "; start=\"<root>\"";
        let read = opened_from(archive(BLINK, start, &[other, (&header, &body)])).unwrap();
        assert_eq!(read.info.title.as_deref(), Some("Music"));
    }

    #[test]
    fn the_root_is_found_more_than_one_multipart_down() {
        // `start` names a page three multiparts down, after another page at
        // each level, and before one.
        let named = (
            "Content-Type: text/html\r\nContent-ID: <root>",
            "<p>Root</p>",
        );
        let other = ("Content-Type: text/html", "<p>Other</p>");
        let mut inner = nested(&[other, named, other]);
        for i in 0..2 {
            // Each with a boundary of its own.
            let (head, body) = inner;
            let deeper = (
                head.replace("--N", &format!("--N{i}")),
                body.replace("--N", &format!("--N{i}")),
            );
            inner = nested(&[other, (&deeper.0, &deeper.1), other]);
        }
        let bytes = archive(BLINK, "; start=root", &[other, (&inner.0, &inner.1), other]);
        assert_eq!(texts(&opened_from(bytes).unwrap()), ["Root"]);
    }

    #[test]
    fn framesets_in_framesets_are_read_to_the_last() {
        let depth = 40;
        let pages: Vec<(String, String)> = (0..depth)
            .map(|i| {
                let html = format!(
                    "<frameset><frame src=p{i}><frame src=f{}></frameset>",
                    i + 1
                );
                (format!("f{i}"), html)
            })
            .chain((0..depth).map(|i| (format!("p{i}"), format!("<p>{i}</p>"))))
            .chain([(format!("f{depth}"), "<p>Last</p>".to_string())])
            .collect();
        let pages: Vec<(&str, &str)> = pages.iter().map(|(p, h)| (&**p, &**h)).collect();
        let read = site_of("<frameset><frame src=f0></frameset>", &pages);
        let expected: Vec<String> = (0..depth)
            .map(|i| i.to_string())
            .chain(["Last".into()])
            .collect();
        assert_eq!(texts(&read), expected);
    }

    #[test]
    fn navigation_gives_back_the_memory_it_took() {
        // Each menu within the budget, all of them past it, kept.
        let menu = "<a href=home target=main>Home</a> ".repeat(200);
        let bytes = |n: usize| {
            let frames: String = (0..n).map(|i| format!("<frame src=m{i}>")).collect();
            let at = "Content-Location: http://x/";
            let mut parts = vec![page(
                at,
                &format!("<frameset>{frames}<frame src=home name=main></frameset>"),
            )];
            parts.extend((0..n).map(|i| page(&format!("{at}m{i}"), &menu)));
            parts.push(page(&format!("{at}home"), "<p>Home text</p>"));
            archive_of(&parts)
        };
        let budget = || Budget::new(2 << 20, 1 << 28);
        for n in [1, 40] {
            let bytes = bytes(n);
            let read = parse_within(&bytes, &mut budget()).unwrap();
            assert_eq!(texts(&read), ["Home text"], "{n}");
        }
        // So with framesets, one in the other; `start` names the first, so
        // that none is parsed before its turn.
        let page_of =
            |at: &str, html: &str| page(&format!("Content-Location: http://x/{at}"), html);
        for n in [1, 40] {
            let noframes = format!("<noframes>{}</noframes>", "<p>No frames</p>".repeat(400));
            let mut parts: Vec<_> = (0..n)
                .map(|i| {
                    let frames = format!("<frameset><frame src=f{}>{noframes}</frameset>", i + 1);
                    page_of(&format!("f{i}\r\nContent-ID: <f{i}>"), &frames)
                })
                .collect();
            parts.push(page_of(&format!("f{n}"), "<p>Home text</p>"));
            let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (&**h, &**b)).collect();
            let bytes = archive(BLINK, "; start=f0", &parts);
            let read = parse_within(&bytes, &mut budget()).unwrap();
            assert_eq!(texts(&read), ["Home text"], "{n}");
        }
    }

    #[test]
    fn multiparts_are_followed_only_so_deep() {
        let deep = |depth: usize| {
            let mut part = "Content-Type: text/html\r\n\r\n<p>Deep</p>".to_string();
            for i in 0..depth {
                part = format!(
                    "Content-Type: multipart/mixed; boundary=\"b{i}\"\r\n\r\n\
                     --b{i}\r\n{part}\r\n--b{i}--\r\n"
                );
            }
            let (header, body) = part.split_once("\r\n\r\n").unwrap();
            archive(BLINK, "", &[(header, body)])
        };
        assert_eq!(texts(&opened_from(deep(MAX_NESTED)).unwrap()), ["Deep"]);
        assert!(matches!(
            opened_from(deep(MAX_NESTED + 1)),
            Err(MhtmlError::NoPage)
        ));
        assert!(opened_from(deep(5_000)).is_err());
    }

    #[test]
    fn an_archive_signed_by_what_saved_it_need_not_say_where_from() {
        let page = ("Content-Type: text/html", "<p>Text</p>");
        for from in [
            "From: <Saved by Blink>\r\n",
            "From: \"Saved by Windows Internet Explorer 8\"\r\n",
            "Subject: x\r\nSnapshot-Content-Location: https://example.com/\r\n",
        ] {
            assert!(is_mhtml(&archive(from, "", &[page])), "{from}");
        }
        // Someone's words are not a signature.
        let from = "From: Saved by Grace <grace@example.com>\r\n";
        assert!(!is_mhtml(&archive(from, "", &[PAGE])));
    }

    #[test]
    fn a_message_is_not_an_archive() {
        // An HTML message with its image, its page located or not.
        let mail = "From: Kai Moreno <kai@example.com>\r\nTo: lena@example.com\r\nSubject: Hi\r\n";
        assert!(!is_mhtml(&archive(mail, "", &[PAGE, IMAGE])));
        // Addressed, though its sender is no address.
        assert!(!is_mhtml(&archive(
            "From: Kai\r\nTo: Lena\r\nSubject: Hi\r\n",
            "",
            &[PAGE]
        )));
        // Sent by someone, and its recipients left out (a blind copy), its
        // page located or not.
        let from = "From: Kai Moreno <kai@example.com>\r\nSubject: Hi\r\n";
        assert!(!is_mhtml(&archive(from, "", &[PAGE, IMAGE])));
        // A draft from no one to no one yet, its body located, with a file
        // attached.
        let pdf = (
            "Content-Type: application/pdf; name=\"plan.pdf\"\r\n\
             Content-Disposition: attachment; filename=\"plan.pdf\"",
            "JVBERi0=",
        );
        let draft = archive("Subject: Hi\r\n", "", &[PAGE, pdf]);
        assert!(!is_mhtml(&draft));
        assert_eq!(Format::sniff(&draft), Some(Format::Eml));
        // A draft, addressed to no one yet: its body says no location.
        let body = ("Content-Type: text/html", "<p>Draft</p>");
        let draft = archive("Subject: Hi\r\n", "", &[body, IMAGE]);
        assert!(!is_mhtml(&draft));
        assert_eq!(Format::sniff(&draft), Some(Format::Eml));
    }

    #[test]
    fn any_one_field_of_the_mail_s_tells_a_message_from_an_archive() {
        // All else says an archive: its sender no address, its page located,
        // no file attached.
        let with =
            |field: &str| archive(&format!("From: Kai\r\n{field}Subject: Hi\r\n"), "", &[PAGE]);
        assert!(is_mhtml(&with("")));
        for field in [
            "To: ",
            "Cc: lena@example.com",
            "Bcc: lena@example.com",
            "Newsgroups: example.test",
            "Sender: kai@example.com",
            "Reply-To: kai@example.com",
            "In-Reply-To: <1@example.com>",
            "Message-ID: <2@example.com>",
            "Received: from a by b",
            "Return-Path: <kai@example.com>",
            "Delivered-To: lena@example.com",
            "Resent-To: lena@example.com",
            "X-Unsent: 1",
        ] {
            let message = with(&format!("{field}\r\n"));
            assert!(!is_mhtml(&message), "{field}");
            assert_eq!(Format::sniff(&message), Some(Format::Eml), "{field}");
        }
    }

    #[test]
    fn what_stands_before_the_first_header_field_is_passed_over() {
        let whole = archive(BLINK, "", &[PAGE, IMAGE]);
        for lead in ["\u{feff}", "\r\n", "\n\n", "\u{feff}\r\n"] {
            let bytes = [lead.as_bytes(), &whole].concat();
            assert!(is_mhtml(&bytes), "{lead:?}");
            assert_eq!(Format::sniff(&bytes), None);
            assert_eq!(parse(&bytes).unwrap().elements[0].text, "Café rates");
            let mut pages = 0;
            for_each_page(&bytes, &mut |_| pages += 1);
            assert_eq!(pages, 1);
        }
    }

    #[test]
    fn a_root_whose_type_is_not_said_is_told_by_how_it_opens() {
        let at = "Content-Location: https://example.com/";
        let ad = page(&format!("{at}ad"), "<p>An advertisement</p>");
        let image = image(&format!("{at}x.png"));
        let html = "\r\n<HTML><body><p>News</p></body></html>";
        let read = |start: &str, parts: &[(String, String)]| {
            let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (&**h, &**b)).collect();
            let read = opened_from(archive(BLINK, start, &parts)).unwrap();
            texts(&read).join("/")
        };
        for kind in ["", "\r\nContent-Type: application/octet-stream"] {
            let root = (format!("{at}{kind}"), html.to_string());
            assert_eq!(read("", &[root.clone(), image.clone(), ad.clone()]), "News");
            let named = (format!("{}\r\nContent-ID: <r>", root.0), root.1.clone());
            assert_eq!(read("; start=\"<r>\"", &[ad.clone(), named]), "News");
            // Only the root, and only a page: no other part, nor a file
            // whose first bytes are no page's.
            assert_eq!(read("", &[ad.clone(), root.clone()]), "An advertisement");
            let text = page(at, html);
            let text = (text.0.replace("text/html", "text/plain"), text.1);
            assert_eq!(read("", &[text, ad.clone()]), "An advertisement");
            let parts = [image.clone(), root.clone(), ad.clone()];
            assert_eq!(read("", &parts), "An advertisement");
            let css = (root.0, "p { color: red }".to_string());
            assert_eq!(read("", &[css, ad.clone()]), "An advertisement");
        }
        // In the transfer encoding it declares.
        let b64 = format!("{at}\r\nContent-Transfer-Encoding: base64");
        let root = (b64, "PGh0bWw+PHA+TmV3czwvcD4=".to_string());
        assert_eq!(read("", &[root, ad]), "News");
    }

    #[test]
    fn an_archive_with_no_page_is_refused_and_one_cut_short_is_read() {
        let e = opened_from(archive(BLINK, "", &[IMAGE])).unwrap_err();
        assert_eq!(e.to_string(), "not a web archive: no HTML part");
        assert!(matches!(parse(b""), Err(MhtmlError::NoPage)));
        assert!(matches!(parse(b"plain text"), Err(MhtmlError::NoPage)));
        // Cut anywhere, it is read or refused, never a panic; past its
        // heading, the heading is read.
        let whole = archive(BLINK, "", &[PAGE, IMAGE]);
        let heading = whole.windows(5).position(|w| w == b"</h1>").unwrap();
        for at in 0..whole.len() {
            let _ = is_mhtml(&whole[..at]);
            let read = parse(&whole[..at]);
            if at >= heading {
                let text = &read.unwrap().elements[0].text;
                assert!(text.starts_with("Café rates"), "{text}");
            }
        }
    }

    const PNG: &str = "iVBORw0KGgo=";

    /// A part of `head`, an image in base64.
    fn image(head: &str) -> (String, String) {
        (
            format!("{head}\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64"),
            PNG.to_string(),
        )
    }

    /// An archive of the pages and images `parts`, (header lines, body).
    fn archive_of(parts: &[(String, String)]) -> Vec<u8> {
        let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (&**h, &**b)).collect();
        archive(BLINK, "", &parts)
    }

    fn page(head: &str, html: &str) -> (String, String) {
        (
            format!("Content-Type: text/html\r\n{head}"),
            html.to_string(),
        )
    }

    fn held(name: &str) -> MediaSource {
        MediaSource::Part(name.into())
    }

    fn outside(name: &str) -> MediaSource {
        MediaSource::External(name.into())
    }

    #[test]
    fn an_image_is_the_part_its_page_names() {
        // Where the page was saved, its head, the image's source, and where
        // the image is found.
        let at = "https://example.com/news/today?x=1";
        for (location, head, src, found) in [
            (
                at,
                "",
                "https://example.com/x.png",
                held("https://example.com/x.png"),
            ),
            (at, "", "../x.png#top", held("https://example.com/x.png")),
            (at, "", "/x.png", held("https://example.com/x.png")),
            (
                at,
                "",
                "//example.com/x.png",
                held("https://example.com/x.png"),
            ),
            (at, "", "x.png", outside("x.png")),
            // From its `<base>`, absolute or relative itself.
            (
                at,
                "<base href='https://example.com/'>",
                "x.png",
                held("https://example.com/x.png"),
            ),
            (
                at,
                "<base href='https://example.com'>",
                "x.png",
                held("https://example.com/x.png"),
            ),
            (
                at,
                "<base href='../'>",
                "x.png",
                held("https://example.com/x.png"),
            ),
            // A page its `<base>` says elsewhere names nothing beside itself.
            (
                at,
                "<base href='https://cdn.example/'>",
                "../x.png",
                outside("../x.png"),
            ),
            (
                "https://example.com/a",
                "<base href='https://cdn.example/b/'>",
                "x.png",
                outside("x.png"),
            ),
            (at, "<base href='cid:'>", "../x.png", outside("../x.png")),
            // One that names no address is none.
            (
                at,
                "<base target=_top><base href='data:,x'>",
                "../x.png",
                held("https://example.com/x.png"),
            ),
            // The first counts, in the body as in the head.
            (
                at,
                "</head><body><p></p><base href='https://example.com/'><base href='/n/'>",
                "x.png",
                held("https://example.com/x.png"),
            ),
            // Not one in a comment, as Internet Explorer leaves.
            (
                at,
                "<!--<base href='https://example.com/'>-->",
                "x.png",
                outside("x.png"),
            ),
            // By its id, written as it is or as a URL writes it.
            (at, "", "cid:a+b@x", held("cid:a+b@x")),
            (at, "", "CID:a%2Bb%40x", held("cid:a+b@x")),
            (at, "", "cid:c@x", outside("cid:c@x")),
            // A part's own relative address.
            (at, "", "files/y.png", held("files/y.png")),
            ("index.htm", "", "files/y.png", held("files/y.png")),
            // An id in two pairs of brackets is none that a URL gives.
            (at, "", "cid:%3Cd@x%3E", outside("cid:%3Cd@x%3E")),
            // Nothing outside the archive.
            (
                at,
                "",
                "https://example.com/gone.png",
                outside("https://example.com/gone.png"),
            ),
            (at, "", "file:///etc/passwd", outside("file:///etc/passwd")),
            (
                at,
                "",
                "../../../etc/passwd",
                outside("../../../etc/passwd"),
            ),
            (at, "", "#x", outside("#x")),
        ] {
            let html =
                format!("<html><head>{head}</head><body><p>One</p><img alt='A  plan' src='{src}'>");
            let bytes = archive_of(&[
                page(&format!("Content-Location: {location}"), &html),
                image("Content-Location: https://example.com/x.png"),
                image("Content-ID: <a+b@x>"),
                image("Content-ID: <<d@x>>"),
                image("Content-Location: files/y.png"),
            ]);
            let read = parse(&bytes).unwrap();
            assert_eq!(texts(&read), ["One", "A plan"], "{src}");
            assert_eq!(read.elements[1].kind, "doco:Figure");
            assert_eq!(read.elements[1].figure.as_deref(), Some("figure-0-1"));
            let sources: Vec<&MediaSource> = read.media.iter().map(|m| &m.source).collect();
            assert_eq!(sources, [&found], "{head} {src}");
            if let Some(part) = found.part() {
                assert_eq!(read.media_bytes(part).unwrap(), b"\x89PNG\r\n\x1a\n");
                assert_eq!(read.media_head(part, 4).unwrap(), b"\x89PNG");
            }
        }
    }

    #[test]
    fn an_image_not_drawn_or_in_its_own_source_is_no_figure() {
        let html = "<p>One</p><img src=''><img src='data:image/png;base64,iVBORw0KGgo='>\
                    <div hidden><img src='https://example.com/x.png'></div>";
        let read = archive_of(&[
            page("Content-Location: https://example.com/", html),
            image("Content-Location: https://example.com/x.png"),
        ]);
        let read = parse(&read).unwrap();
        assert_eq!(texts(&read), ["One"]);
        assert!(read.media.is_empty());
    }

    #[test]
    fn a_part_drawn_many_times_is_one_image_whatever_names_it() {
        let bytes = |n: usize| {
            let html = "<img src='/x.png'><img src='cid:x@y'><img src='x.png'>".repeat(n);
            let mut x = image("Content-Location: https://example.com/x.png\r\nContent-ID: <x@y>");
            // 60,000 bytes to decode.
            x.1 = "AAAA".repeat(20_000);
            archive_of(&[page("Content-Location: https://example.com/", &html), x])
        };
        let one = bytes(1);
        let read = parse(&one).unwrap();
        assert_eq!(read.media.len(), 3);
        assert_eq!(fluree_doc_model::pictures(read.media.clone()).len(), 1);
        assert_eq!(
            read.media_bytes("https://example.com/x.png").unwrap().len(),
            60_000
        );
        // Its bytes are spent nowhere: nothing asked for them.
        let spent = |bytes: &[u8]| {
            let mut b = Budget::default();
            parse_within(bytes, &mut b).unwrap();
            b.memory_spent()
        };
        let (three, sixty) = (spent(&one), spent(&bytes(20)));
        assert!(three < 80_000, "{three}");
        // Fifty-seven more figures, none of them its bytes.
        assert!(sixty - three < 57 * 10_000, "{three} {sixty}");
    }

    #[test]
    fn pictures_nobody_reads_never_cost_a_page_its_text() {
        // Two pictures past what the archive may take, within a budget that
        // reads its page.
        let mut parts = vec![page(
            "Content-Location: https://example.com/",
            "<p>One</p><img src=0.png><img src=1.png>",
        )];
        for i in 0..2 {
            let mut x = image(&format!("Content-Location: https://example.com/{i}.png"));
            x.1 = "AAAA".repeat(1 << 20);
            parts.push(x);
        }
        let bytes = archive_of(&parts);
        let read = parse_within(&bytes, &mut Budget::new(2 << 20, 1 << 28)).unwrap();
        assert_eq!(read.elements[0].text, "One");
        assert_eq!(read.media.len(), 2);
    }

    #[test]
    fn a_picture_is_decoded_to_no_more_than_one_of_a_package_is() {
        let long = "a".repeat(MAX_MEDIA_BYTES as usize + 1);
        let of = |len: usize| {
            let head = "Content-Type: image/png\r\nContent-Location: https://example.com/x.png";
            let bytes = archive_of(&[
                page("Content-Location: https://example.com/", "<img src=x.png>"),
                (head.to_string(), long[..len].to_string()),
            ]);
            let read = parse(&bytes).unwrap();
            read.media_bytes("https://example.com/x.png")
                .map(|b| b.len())
        };
        assert_eq!(of(long.len() - 1), Ok(long.len() - 1));
        assert!(of(long.len()).unwrap_err().contains("more than"));
    }

    #[test]
    fn the_name_of_a_part_is_spent_at_each_figure_drawing_it() {
        // 400 MB of them, from a file of half a megabyte.
        let bytes = |n: usize| {
            let long = format!("https://example.com/{}", "a".repeat(20_000));
            let at = format!("Content-ID: <x>\r\nContent-Location: {long}");
            let html = "<img src='cid:x'>".repeat(n);
            archive_of(&[
                page("Content-Location: https://example.com/", &html),
                image(&at),
            ])
        };
        assert_eq!(parse(&bytes(20)).unwrap().media.len(), 20);
        assert!(matches!(
            parse(&bytes(20_000)),
            Err(MhtmlError::TooLarge(_))
        ));
    }

    #[test]
    fn an_address_is_found_however_it_is_written() {
        let at = "https://example.com/news/today";
        let file = "file:///C:/Docs/p.htm";
        for (page_at, src, part) in [
            // Percent-encoded on either side.
            (at, "/a b.png", "https://example.com/a%20b.png"),
            (at, "/a%20b.png", "https://example.com/a b.png"),
            (at, "/caf\u{e9}.png", "https://example.com/caf%C3%A9.png"),
            (at, "/caf%c3%a9.png", "https://example.com/caf%C3%A9.png"),
            (at, "/i?a=%7E1", "https://example.com/i?a=~1"),
            // The case of a scheme, a host and a drive.
            (at, "HTTPS://Example.com/x.png", "https://example.com/x.png"),
            (at, "/x.png", "https://EXAMPLE.com/x.png"),
            (file, "file:///c:/Docs/x.png", "file:///C:/Docs/x.png"),
            (at, "https://example.com?x", "https://example.com/?x"),
            // Steps, where a directory is known and where none is.
            ("", "./files/x.png", "files/x.png"),
            ("index.htm", "./files/x.png", "files/x.png"),
            ("index.htm", "files/x.png", "./files/x.png"),
            ("index.htm", "files/../x.png", "x.png"),
            ("index.htm", "../x.png", "../x.png"),
            (
                at,
                "https://example.com/a/../x.png",
                "https://example.com/x.png",
            ),
            // A Windows path, as Word and Internet Explorer write it.
            (
                r"file://C:\Docs\p.htm",
                "p_files/x.png",
                r"file://C:\Docs\p_files\x.png",
            ),
            (
                r"file://C:\Docs\p.htm",
                "p_files/x.png",
                "file:///C:/Docs/p_files/x.png",
            ),
            (file, r"p_files\x.png", "file:///C:/Docs/p_files/x.png"),
            (file, r"..\x.png", "file:///C:/x.png"),
            (file, r"file://C:\Docs\x.png", "file:///C:/Docs/x.png"),
            // Folded over two lines of its header.
            (
                at,
                "/aaaa/bbbb.png",
                "https://example.com/aaaa/\r\n bbbb.png",
            ),
            // With a space before its end of line too.
            (
                at,
                "/aaaa/cccc.png",
                "https://example.com/aaaa/ \r\n cccc.png",
            ),
            // A fragment on either side, whatever the page says of itself.
            (at, "/s.svg#icon", "https://example.com/s.svg#icon"),
            (at, "/s.svg#icon", "https://example.com/s.svg"),
            (at, "files/y.png#top", "files/y.png"),
            ("", "files/y.png#top", "files/y.png"),
            (
                "",
                "https://example.com/x.png#top",
                "https://example.com/x.png",
            ),
            ("", "y.png#top", "y.png#top"),
        ] {
            let mut head = "Content-Type: text/html; charset=utf-8".to_string();
            if !page_at.is_empty() {
                head += &format!("\r\nContent-Location: {page_at}");
            }
            // As an image, and as a frame.
            let html = format!("<p>One</p><img src='{src}'>");
            let bytes = archive_of(&[
                (head.clone(), html),
                image(&format!("Content-Location: {part}")),
            ]);
            let read = parse(&bytes).unwrap();
            let source = &read.media[0].source;
            assert_eq!(
                source.part(),
                Some(part.replace("\r\n", "").as_str()),
                "{page_at} {src}"
            );
            let frames = format!("<frameset><frame src='{src}'></frameset>");
            let bytes = archive_of(&[
                (head, frames),
                page(&format!("Content-Location: {part}"), "<p>Framed</p>"),
            ]);
            assert_eq!(
                texts(&parse(&bytes).unwrap()),
                ["Framed"],
                "{page_at} {src}"
            );
        }
        // What means another thing written otherwise, and a path's case.
        for (src, part) in [
            ("/a%2Fb.png", "https://example.com/a/b.png"),
            ("/a%3Fb", "https://example.com/a?b"),
            ("/X.png", "https://example.com/x.png"),
            ("/ab.png", "https://example.com/a%20b.png"),
        ] {
            let bytes = archive_of(&[
                page(
                    &format!("Content-Location: {at}"),
                    &format!("<img src='{src}'>"),
                ),
                image(&format!("Content-Location: {part}")),
            ]);
            assert_eq!(parse(&bytes).unwrap().media[0].source, outside(src));
        }
    }

    #[test]
    fn a_page_with_a_base_names_nothing_but_from_it() {
        let parts = |html: &str| {
            let bytes = archive_of(&[
                page("Content-Location: https://example.com/a/", html),
                image("Content-Location: x.png"),
                page("Content-Location: s.htm", "<p>Two</p>"),
            ]);
            let read = parse(&bytes).unwrap();
            let sources: Vec<MediaSource> = read.media.iter().map(|m| m.source.clone()).collect();
            (sources, read.left_out.len())
        };
        let html = "<p>One</p><img src=x.png><iframe src=s.htm></iframe>";
        assert_eq!(parts(html), (vec![held("x.png")], 1));
        let based = format!("<base href=/b/>{html}");
        assert_eq!(parts(&based), (vec![outside("x.png")], 0));
    }

    #[test]
    fn an_address_written_so_comes_before_one_that_means_the_same() {
        let parts = [
            "https://example.com/a%20b.png",
            "https://example.com/a b.png",
            "https://EXAMPLE.com/a b.png",
        ];
        let mut all = vec![page(
            "Content-Location: https://example.com/",
            "<img src='a b.png'><img src='a%20b.png'><img src='https://Example.com/a b.png'>",
        )];
        all.extend(parts.map(|p| image(&format!("Content-Location: {p}"))));
        let bytes = archive_of(&all);
        for _ in 0..8 {
            let read = parse(&bytes).unwrap();
            let names: Vec<&str> = read.media.iter().map(|m| m.source.name()).collect();
            // The last is written as none: the first of them in the archive.
            assert_eq!(names, [parts[1], parts[0], parts[0]]);
        }
    }

    #[test]
    fn a_frame_is_never_lost_to_its_address() {
        let sheets = |dir: &str, head: &str, frames: [&str; 2], root_last: bool| {
            let root = page(
                &format!("Content-Location: {dir}b.htm"),
                &format!(
                    "<html><head>{head}</head><frameset><frame src='{}'><frame src='{}'>\
                     </frameset></html>",
                    frames[0], frames[1]
                ),
            );
            let mut parts = vec![
                page(&format!("Content-Location: {dir}files/1.htm"), "<p>One</p>"),
                page(&format!("Content-Location: {dir}files/2.htm"), "<p>Two</p>"),
            ];
            parts.insert(if root_last { 2 } else { 0 }, root);
            let bytes = archive_of(&parts);
            texts(&parse(&bytes).unwrap()).join(" ")
        };
        let base = "<!--<base href='/no/'>--><base href='files/'>";
        let long = format!("https://example.com/{}", "d/".repeat(2_000));
        for dir in ["file:///C:/B/", "", &long] {
            for root_last in [false, true] {
                let near = ["files/1.htm#a", "./files/2.htm"];
                assert_eq!(sheets(dir, "", near, root_last), "One Two", "{dir}");
                let based = ["1.htm", "2.htm#b"];
                assert_eq!(sheets(dir, base, based, root_last), "One Two", "{dir}");
            }
        }
    }

    /// The texts of a frameset at `location` whose head is `head` and whose
    /// frames are `frames`, with `parts` beside it, the frameset first and
    /// last; and the parts that its frames' addresses find as images.
    fn framed_and_drawn(
        location: &str,
        head: &str,
        frames: &[&str],
        parts: &[&str],
    ) -> [Vec<String>; 3] {
        let at = |l: &str| match l {
            "" => "X-None: 1".to_string(),
            l => format!("Content-Location: {l}"),
        };
        let each = |tag: &str| -> String {
            let tags = frames.iter().map(|f| format!("<{tag} src='{f}'>"));
            tags.collect()
        };
        let root = page(
            &at(location),
            &format!("<head>{head}</head><frameset>{}</frameset>", each("frame")),
        );
        let sheets = (parts.iter().enumerate()).map(|(i, l)| page(&at(l), &format!("<p>{i}</p>")));
        let sheets: Vec<_> = sheets.collect();
        let first = [std::slice::from_ref(&root), &sheets[..]].concat();
        let last = [&sheets[..], &[root]].concat();
        let read = |parts: &[(String, String)]| {
            let bytes = archive_of(parts);
            let read = parse(&bytes).unwrap();
            texts(&read).iter().map(|t| t.to_string()).collect()
        };
        let mut drawing = vec![page(
            &at(location),
            &format!("<head>{head}</head><p>One</p>{}", each("img")),
        )];
        drawing.extend(parts.iter().map(|l| image(&at(l))));
        let bytes = archive_of(&drawing);
        let drawn = parse(&bytes).unwrap().media;
        let place = |m: &Media| {
            let written = |l: &&str| m.source == held(&l.replace("\r\n", ""));
            let at = parts.iter().position(written);
            at.map_or("none".to_string(), |i| i.to_string())
        };
        [read(&first), read(&last), drawn.iter().map(place).collect()]
    }

    #[test]
    fn an_address_is_read_however_its_field_writes_it() {
        let at = "https://e.com/b.htm";
        for part in [
            "\"https://e.com/caf\u{e9}.htm\"",
            "<https://e.com/caf\u{e9}.htm>",
            "=?utf-8?Q?https://e.com/caf=C3=A9.htm?=",
            "=?utf-8?Q?https://e.com/?=\r\n =?utf-8?B?Y2Fmw6kuaHRt?=",
        ] {
            let root =
                "<meta charset=utf-8><frameset><frame src='caf\u{e9}.htm'></frameset>".to_string();
            let read = opened_from(archive_of(&[
                page(&format!("Content-Location: {at}"), &root),
                page(&format!("Content-Location: {part}"), "<p>Framed</p>"),
            ]));
            assert_eq!(texts(&read.unwrap()), ["Framed"], "{part}");
        }
        // The page's own too.
        let read = framed_and_drawn(
            "\"https://e.com/a/b.htm\"",
            "",
            &["1.htm"],
            &["https://e.com/a/1.htm"],
        );
        assert_eq!(read, [["0"]; 3]);
    }

    #[test]
    fn what_states_no_address_is_where_what_holds_it_is() {
        let sheet = |l: &str| page(&format!("Content-Location: {l}"), "<p>Sheet</p>");
        let frames = |src: &str| format!("<frameset><frame src='{src}'></frameset>");
        let nowhere = |src: &str| page("X-None: 1", &frames(src));
        let read = |outer: &str, parts: &[(String, String)]| {
            let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (&**h, &**b)).collect();
            let bytes = archive(outer, "", &parts);
            assert!(is_mhtml(&bytes), "{outer}");
            let read = opened_from(bytes).unwrap();
            texts(&read).join("/")
        };
        let absolute = "https://e.com/a/s.htm";
        for outer in [
            "Content-Location: https://e.com/a/b.htm\r\n",
            "Content-Base: https://e.com/a/\r\n",
            "Content-Base: \"https://e.com/a/\"\r\nContent-Location: https://no.com/\r\n",
        ] {
            // The page, its frame, and both.
            assert_eq!(read(outer, &[nowhere("s.htm"), sheet(absolute)]), "Sheet");
            assert_eq!(read(outer, &[nowhere(absolute), sheet("s.htm")]), "Sheet");
            let root = page("Content-Location: b.htm", &frames("../a/s.htm"));
            assert_eq!(read(outer, &[root, sheet("s.htm")]), "Sheet");
            // What states its own is there.
            let root = page("Content-Location: https://e.com/c/b.htm", &frames("s.htm"));
            let parts = [root, sheet(absolute), sheet("https://e.com/c/s.htm")];
            assert_eq!(read(outer, &parts), "Sheet");
        }
        // On the page itself, and on the multipart a part is in.
        let root = page("Content-Base: https://e.com/a/", &frames("s.htm"));
        assert_eq!(read(BLINK, &[root.clone(), sheet(absolute)]), "Sheet");
        let (header, body) = nested(&[("Content-Type: text/html", &frames("s.htm"))]);
        for field in [
            "Content-Location: https://e.com/a/b.htm",
            "Content-Base: https://e.com/a/",
        ] {
            let inner = (format!("{header}\r\n{field}"), body.clone());
            assert_eq!(read(BLINK, &[inner, sheet(absolute)]), "Sheet", "{field}");
        }
        // One that is relative says nothing: what holds it does.
        let inner = (format!("{header}\r\nContent-Location: x/"), body);
        let outer = "Content-Location: https://e.com/a/\r\n";
        assert_eq!(read(outer, &[inner, sheet(absolute)]), "Sheet");
        // Its pictures too, and one that is no address is none.
        let drawing = page("X-None: 1", "<p>One</p><img src='s/1.png'>");
        let bytes = |outer: &str| {
            let parts = [
                drawing.clone(),
                image("Content-Location: https://e.com/a/s/1.png"),
            ];
            let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (&**h, &**b)).collect();
            let read = opened_from(archive(outer, "", &parts)).unwrap();
            read.media[0].source.clone()
        };
        let found = held("https://e.com/a/s/1.png");
        assert_eq!(bytes("Content-Location: https://e.com/a/\r\n"), found);
        assert_eq!(bytes("Content-Location: a/\r\n"), outside("s/1.png"));
    }

    #[test]
    fn the_copies_of_the_address_its_parts_share_are_counted() {
        let read = |len: usize, n: usize, memory: u64| {
            let outer = format!(
                "{BLINK}Content-Location: https://e.com/{}/\r\n",
                "d".repeat(len)
            );
            let mut parts = vec![("Content-Type: text/html", "<p>One</p>")];
            parts.extend(vec![("Content-Location: x.png", ""); n]);
            let bytes = archive(&outer, "", &parts);
            let read = parse_within(&bytes, &mut Budget::new(memory, 1 << 28));
            read.is_ok()
        };
        // 2,000 parts: their place in the lookups, then a copy each.
        assert!(read(10, 2_000, 2 << 20));
        assert!(!read(1_000, 2_000, 2 << 20));
        assert!(read(1_000, 2_000, 4 << 20));
        // One longer than any saver writes is copied by none.
        assert!(read(1 << 20, 2_000, 2 << 20));
    }

    #[test]
    fn an_address_folded_at_a_space_of_its_own_keeps_it() {
        for (location, frames, parts) in [
            // At its own space, beside one not folded.
            (
                "file:///C:/My Docs/b.htm",
                ["b_files/1.htm", "b_files/2.htm"],
                [
                    "file:///C:/My\r\n Docs/b_files/1.htm",
                    "file:///C:/My Docs/b_files/2.htm",
                ],
            ),
            // The page's own, at its space and where it has none.
            (
                "file:///C:/My\r\n Docs/b.htm",
                ["b_files/1.htm", "b_files/2.htm"],
                [
                    "file:///C:/My Docs/b_files/1.htm",
                    "file:///C:/My%20Docs/b_files/2.htm",
                ],
            ),
            (
                "https://example.com/aaaa/\r\n bbbb/b.htm",
                ["1.htm", "2.htm"],
                [
                    "https://example.com/aaaa/bbbb/1.htm",
                    "https://example.com/aaaa/\r\n\tbbbb/\r\n 2.htm",
                ],
            ),
        ] {
            let read = framed_and_drawn(location, "", &frames, &parts);
            assert_eq!(read, [["0", "1"]; 3], "{location}");
        }
        // Written so comes before folded so, wherever it stands.
        let parts = ["https://e.com/a/\r\n 1.htm", "https://e.com/a/1.htm"];
        let read = framed_and_drawn("https://e.com/a/b.htm", "", &["1.htm"], &parts);
        // The page comes first: last, the part no frame names would.
        assert_eq!([&read[0], &read[2]], [&["1"]; 2]);
    }

    #[test]
    fn a_base_that_leads_to_the_page_s_own_directory_changes_nothing() {
        let page_at = "https://e.com/a/b.htm";
        let frames = ["files/1.htm", "2.htm#x"];
        let written = ["files/1.htm", "2.htm"];
        let absolute = ["https://e.com/a/files/1.htm", "https://e.com/a/2.htm"];
        for base in [
            page_at,
            "https://e.com/a/",
            "https://E.com/a/./",
            "./",
            "",
            "b.htm",
            "../a/",
            "/a/",
            "//e.com/a/",
        ] {
            let head = format!("<base href='{base}'>");
            for parts in [written, absolute] {
                let read = framed_and_drawn(page_at, &head, &frames, &parts);
                assert_eq!(read, [["0", "1"]; 3], "{base} {parts:?}");
            }
            // Nothing says that a relative address is not the base's.
            for location in ["", "b.htm"] {
                let read = framed_and_drawn(location, &head, &frames, &written);
                assert_eq!(read, [["0", "1"]; 3], "{location} {base}");
            }
        }
        // One that leads elsewhere, or nowhere, names no part beside the
        // page; what it gives comes first where the page is nowhere.
        for base in ["/b/", "files/", "https://cdn.example/", "cid:", "cid:x"] {
            let head = format!("<base href='{base}'>");
            let read = framed_and_drawn(page_at, &head, &["2.htm"], &written);
            assert_eq!(read[2], ["none"], "{base}");
            let read = framed_and_drawn("", &head, &["2.htm"], &written);
            assert_eq!([&read[0], &read[2]], [&["1"]; 2], "{base}");
        }
        let parts = ["1.htm", "files/1.htm"];
        let read = framed_and_drawn("", "<base href='files/'>", &["1.htm"], &parts);
        // The page comes first: last, the part no frame names would.
        assert_eq!([&read[0], &read[2]], [&["1"]; 2]);
    }

    #[test]
    fn two_parts_of_one_address_are_told_apart_by_their_fragments() {
        let at = "https://e.com/a/b.htm";
        let of = |dir: &str| [1, 2].map(|i| format!("{dir}s.htm#{i}"));
        for (location, frames, parts) in [
            (at, "", "https://e.com/a/"),
            (at, "https://e.com/a/", "https://e.com/a/"),
            (at, "https://E.com/a/", "https://e.com/a/"),
            (at, "./", "https://E.com/a/"),
            (at, "", ""),
            ("", "", ""),
            ("", "./", ""),
        ] {
            let (frames, parts) = (of(frames), of(parts));
            let read = framed_and_drawn(
                location,
                "",
                &[&*frames[0], &*frames[1]],
                &[&*parts[0], &*parts[1]],
            );
            assert_eq!(read, [["0", "1"]; 3], "{location} {frames:?} {parts:?}");
        }
        // The one of its fragment, then the one of none, then any.
        let parts = ["https://e.com/a/s.htm", "https://e.com/a/s.htm#1"];
        let read = framed_and_drawn(at, "", &["s.htm#2", "s.htm#1"], &parts);
        assert_eq!(read, [["0", "1"]; 3]);
        let parts = ["s.htm#1", "s.htm"];
        let read = framed_and_drawn("", "", &["s.htm#1", "s.htm#2"], &parts);
        assert_eq!(read, [["0", "1"]; 3]);
    }

    #[test]
    fn the_base_that_tells_the_first_page_is_a_tag_of_its_own() {
        for head in [
            "<script>document.write(\"<base href='/no/'>\")</script>",
            "<SCRIPT type=a>if (a > b) s = '<base href=/no/>'</SCRIPT>",
            "<!-- a > b <base href='/no/'> -->",
            "<!--><base href='files/'><!-- -->",
            "<style>/* <base href='/no/'> */</style>",
            "<title><base href='/no/'></title>",
            "<template><base href='/no/'></template>",
            "<base target=_top>",
        ] {
            let head = format!("{head}<base href='files/'>");
            let parts = ["https://e.com/files/1.htm", "https://e.com/files/2.htm"];
            let read = framed_and_drawn("https://e.com/b.htm", &head, &["1.htm", "2.htm"], &parts);
            assert_eq!(read, [["0", "1"]; 3], "{head}");
        }
        for left_open in [
            "<script>'<base href=a/>'",
            "<!-- <base href=a/>",
            "<base href=a/",
        ] {
            let read = opened_from(archive_of(&[
                page(
                    "Content-Location: https://e.com/b.htm",
                    &format!("<p>One</p><img src=1.png>{left_open}"),
                ),
                image("Content-Location: https://e.com/1.png"),
            ]));
            assert_eq!(
                read.unwrap().media[0].source,
                held("https://e.com/1.png"),
                "{left_open}"
            );
        }
    }

    #[test]
    fn a_frame_is_the_tag_its_parser_finds() {
        let at = "https://e.com/b.htm";
        let parts = ["https://e.com/s?a=1&b=2", "https://e.com/a.htm"];
        for reference in ["&amp;", "&#38;", "&#x26;", "&AMP;"] {
            let address = format!("s?a=1{reference}b=2");
            let read = framed_and_drawn(at, "", &[&address], &parts[..1]);
            assert_eq!(read, [["0"]; 3], "{address}");
        }
        let script = "<script>document.write(\"<frame src='a.htm'>\")</script>";
        let read = framed_and_drawn(at, script, &["s?a=1&amp;b=2"], &parts);
        assert_eq!(read[0], ["0"]);
        for frame in [
            "<frame title=\"a > b\" src=a.htm>",
            "<frame/src=a.htm>",
            "<frame src = 'a.htm'>",
            "<FRAME\r\nsrc=\"a&#46;htm\">",
        ] {
            let root = page(
                &format!("Content-Location: {at}"),
                &format!("<frameset>{frame}</frameset>"),
            );
            let sheet = page("Content-Location: https://e.com/a.htm", "<p>One</p>");
            for parts in [[root.clone(), sheet.clone()], [sheet.clone(), root.clone()]] {
                let read = opened_from(archive_of(&parts)).unwrap();
                assert_eq!(texts(&read), ["One"], "{frame}");
            }
        }
    }

    #[test]
    fn a_page_is_parsed_once_to_tell_the_root_and_to_be_read() {
        // Each tag's attributes most of the work: the budget of one parse.
        let attrs: String = (0..2_000).map(|n| format!(" a{n}=1")).collect();
        let site = [
            page(
                "Content-Location: https://e.com/a",
                "<p>An advertisement</p>",
            ),
            page(
                "Content-Location: https://e.com/",
                &format!("<p{attrs}>News</p><iframe src=a></iframe>"),
            ),
        ];
        let work = |parts: &[(String, String)]| {
            let bytes = archive_of(parts);
            (1..)
                .map(|n| n * 100_000)
                .find(|&work| parse_within(&bytes, &mut Budget::new(1 << 30, work)).is_ok())
        };
        assert_eq!(work(&site), work(&site[1..]));
    }

    #[test]
    fn the_copies_of_a_long_directory_are_counted_wherever_one_is_made() {
        let long = format!("https://example.com/{}/", "d".repeat(1 << 20));
        let at = |id: &str, l: &str| format!("Content-ID: <{id}>\r\nContent-Location: {l}");
        let read = |start: &str, parts: &[(String, String)]| {
            let parts: Vec<(&str, &str)> = parts.iter().map(|(h, b)| (&**h, &**b)).collect();
            parse(&archive(BLINK, start, &parts)).map(|read| read.elements.len())
        };
        let start = "; start=\"<root>\"";
        for (n, refused) in [(50, false), (5_000, true)] {
            let check = |read: Result<usize, MhtmlError>| match read {
                Ok(n) => assert!(!refused && n > 0),
                Err(e) => assert!(refused && matches!(e, MhtmlError::TooLarge(_))),
            };
            // A frameset's frames, each found.
            let frames = format!("<frameset>{}</frameset>", "<frame src=1.htm>".repeat(n));
            check(read(
                start,
                &[
                    page(&at("root", &format!("{long}b.htm")), &frames),
                    page(&at("1", &format!("{long}1.htm")), "<p>One</p>"),
                ],
            ));
            // The links of its navigation.
            let links = "<a href=1.htm target=main>1</a>".repeat(n);
            check(read(
                start,
                &[
                    page(
                        &at("root", "https://example.com/b.htm"),
                        "<frameset><frame src='cid:nav' name=nav><frame src='cid:1' name=main></frameset>",
                    ),
                    page(&at("nav", &format!("{long}nav.htm")), &links),
                    page(&at("1", &format!("{long}1.htm")), "<p>One</p>"),
                ],
            ));
            // The frames of a page that no other reads, looked at to tell
            // which page is first.
            check(read(
                "",
                &[
                    page(&at("root", "https://example.com/b.htm"), "<p>One</p>"),
                    page(
                        &at("other", &format!("{long}o.htm")),
                        &"<iframe src=1.htm></iframe>".repeat(n),
                    ),
                ],
            ));
        }
    }

    #[test]
    fn frames_by_the_thousand_under_a_long_directory_are_held_to_the_budget() {
        let archive = |at: &str, frame: &str, n: usize| {
            let html = format!("<p>One</p>{}", format!("<{frame}></iframe>").repeat(n));
            archive_of(&[page(&format!("Content-Location: {at}"), &html)])
        };
        let long = format!("https://example.com/{}/p", "d".repeat(1 << 20));
        let host = format!("https://{}/p", "d".repeat(1 << 20));
        let frame = "iframe src=s.htm";
        assert_eq!(texts(&parse(&archive(&long, frame, 50)).unwrap()), ["One"]);
        assert!(matches!(
            parse(&archive(&long, frame, 5_000)),
            Err(MhtmlError::TooLarge(_))
        ));
        // From the root, the host alone is copied, however long the rest is.
        let rooted = "iframe src=/s.htm";
        assert!(parse(&archive(&long, rooted, 5_000)).is_ok());
        assert!(matches!(
            parse(&archive(&host, rooted, 5_000)),
            Err(MhtmlError::TooLarge(_))
        ));
        // An image from a host as long is none of the archive's.
        let bytes = archive_of(&[
            page(&format!("Content-Location: {host}"), "<img src=/x.png>"),
            image(&format!(
                "Content-Location: {}/x.png",
                &host[..host.len() - 2]
            )),
        ]);
        assert_eq!(parse(&bytes).unwrap().media[0].source, outside("/x.png"));
    }

    #[test]
    fn an_image_is_found_from_the_root_of_a_long_directory_alone() {
        let dir = format!("https://example.com/{}", "d/".repeat(600));
        let bytes = archive_of(&[
            page(
                &format!("Content-Location: {dir}p"),
                "<img src=/x.png><img src=x.png>",
            ),
            image("Content-Location: https://example.com/x.png"),
            image(&format!("Content-Location: {dir}x.png")),
        ]);
        let read = parse(&bytes).unwrap();
        let sources: Vec<&MediaSource> = read.media.iter().map(|m| &m.source).collect();
        assert_eq!(
            sources,
            [&held("https://example.com/x.png"), &outside("x.png")]
        );
    }

    #[test]
    fn two_parts_of_one_address_are_told_apart_by_their_ids() {
        // The first has the address, so the second is drawn by its id
        // alone, and is not taken for it.
        let mut second = image("Content-Location: https://example.com/x.png\r\nContent-ID: <2@y>");
        second.1 = "R0lGODlh".into();
        let bytes = archive_of(&[
            page(
                "Content-Location: https://example.com/",
                "<img src=x.png><img src='cid:2@y'>",
            ),
            image("Content-Location: https://example.com/x.png"),
            second,
        ]);
        let read = parse(&bytes).unwrap();
        let sources: Vec<&str> = read.media.iter().map(|m| m.source.name()).collect();
        assert_eq!(sources, ["https://example.com/x.png", "cid:2@y"]);
        assert_eq!(read.media_bytes("cid:2@y").unwrap(), b"GIF89a");
    }

    #[test]
    fn each_frames_images_are_its_own_and_numbered_through_the_archive() {
        // Two sheets that each draw `a.png`, beside themselves; the first
        // names a figure of its own by the id the first image would take.
        // The tabs, navigation, draw one that is not read.
        let at = |p: &str| format!("Content-Location: file:///C:/B/{p}");
        let bytes = archive_of(&[
            page(
                &at("book.htm"),
                "<frameset><frame src=tabs.htm><frame src=1/s.htm name=main></frameset>",
            ),
            page(
                &at("tabs.htm"),
                "<img src=1/a.png><a href=1/s.htm target=main>1</a>\
                 <a href=2/s.htm target=main>2</a>",
            ),
            page(
                &at("1/s.htm"),
                "<figure data-figure=figure-0-1><div class=doco-figure-text>Own</div></figure>\
                 <p>One</p><img src=a.png alt=A1>",
            ),
            page(&at("2/s.htm"), "<p>Two</p><img src=a.png alt=A2>"),
            image(&at("1/a.png")),
            image(&at("2/a.png")),
        ]);
        let read = parse(&bytes).unwrap();
        let figures: Vec<(&str, &str)> = (read.elements.iter())
            .filter_map(|e| Some((e.text.as_str(), e.figure.as_deref()?)))
            .collect();
        assert_eq!(
            figures,
            [
                ("Own", "figure-0-1"),
                ("A1", "figure-0-2"),
                ("A2", "figure-0-3")
            ]
        );
        let media: Vec<(&str, &str)> = (read.media.iter())
            .map(|m| (m.figure.as_str(), m.source.name()))
            .collect();
        assert_eq!(
            media,
            [
                ("figure-0-2", "file:///C:/B/1/a.png"),
                ("figure-0-3", "file:///C:/B/2/a.png")
            ]
        );
    }

    #[test]
    fn images_and_parts_by_the_thousand_take_time_by_their_number() {
        let run = |bytes: &Vec<u8>| {
            let _ = is_mhtml(bytes);
            let read = parse(bytes).unwrap();
            for p in fluree_doc_model::pictures(read.media.clone()) {
                if let Some(part) = p.source.part() {
                    read.media_head(part, 32).unwrap();
                }
            }
        };
        let at = "Content-Location: https://example.com/";
        assert_linear(
            "images, a part each",
            2_000,
            |n| {
                let html: String = (0..n).map(|i| format!("<img src={i}.png>")).collect();
                let mut parts = vec![page(at, &html)];
                parts.extend((0..n).map(|i| image(&format!("{at}{i}.png"))));
                archive_of(&parts)
            },
            run,
        );
        assert_linear(
            "images of a part the archive does not hold",
            2_000,
            |n| archive_of(&[page(at, &"<img src=gone.png>".repeat(n))]),
            run,
        );
        assert_linear(
            "images whose parts are written another way",
            2_000,
            |n| {
                let html: String = (0..n).map(|i| format!("<img src=%61{i}.png>")).collect();
                let mut parts = vec![page(at, &html)];
                parts.extend((0..n).map(|i| image(&format!("{at}a{i}.png"))));
                archive_of(&parts)
            },
            run,
        );
        assert_linear(
            "images of one part",
            2_000,
            |n| {
                let mut x = image(&format!("{at}x.png"));
                x.1 = "AAAA".repeat(n);
                archive_of(&[page(at, &"<img src=x.png>".repeat(n)), x])
            },
            run,
        );
        // Each image's address is made from the page's, as long as the page
        // has images.
        assert_linear(
            "a long address, many images",
            2_000,
            |n| {
                let at = format!("{at}{}", "d/".repeat(n));
                archive_of(&[page(&at, &"<img src=gone.png>".repeat(n))])
            },
            run,
        );
    }

    #[test]
    fn tens_of_thousands_of_parts_and_images_are_held_to_the_budget() {
        let at = "Content-Location: https://example.com/";
        let html: String = (0..40_000).map(|i| format!("<img src={i}.png>")).collect();
        let mut parts = vec![page(at, &html)];
        parts.extend((0..40_000).map(|i| image(&format!("{at}{i}.png"))));
        let bytes = archive_of(&parts);
        assert_eq!(parse(&bytes).unwrap().media.len(), 40_000);
        let refused = |bytes: &[u8], memory| {
            let read = parse_within(bytes, &mut Budget::new(memory, 1 << 28));
            matches!(read, Err(MhtmlError::TooLarge(_)))
        };
        assert!(refused(&bytes, 64 << 20));
        // The parts count where no page draws them.
        parts[0] = page(at, "<p>One</p>");
        assert!(refused(&archive_of(&parts), 16 << 20));
        parts.truncate(2);
        assert!(!refused(&archive_of(&parts), 16 << 20));
    }

    #[test]
    fn the_pages_share_one_budget() {
        // Each frame within the budget, all of them past it.
        let sheet = format!("<p>{}</p>", "word ".repeat(400));
        let bytes = |n: usize| {
            let frames: String = (0..n).map(|i| format!("<frame src=\"f{i}\">")).collect();
            let root = format!("<frameset>{frames}</frameset>");
            let heads: Vec<String> = (0..n)
                .map(|i| {
                    format!("Content-Type: text/html\r\nContent-Location: https://example.com/f{i}")
                })
                .collect();
            let mut parts = vec![(PAGE.0, root.as_str())];
            parts.extend(heads.iter().map(|h| (h.as_str(), sheet.as_str())));
            archive(BLINK, "", &parts)
        };
        let budget = || Budget::new(64 << 10, 1 << 20);
        assert!(parse_within(&bytes(1), &mut budget()).is_ok());
        assert!(matches!(
            parse_within(&bytes(100), &mut budget()),
            Err(MhtmlError::TooLarge(_))
        ));
    }

    #[test]
    fn a_page_takes_the_work_in_an_archive_it_takes_alone() {
        // Its tags' attributes most of its work: counted twice (once to
        // tell whether it is a frameset), it was refused in an archive and
        // read as a saved page.
        let attrs: String = (0..300).map(|n| format!(" a{n}=1")).collect();
        let page = format!("<html><head><title>T</title></head><body><p>A</p><div{attrs}>B</div>");
        let least = |read: &dyn Fn(&mut Budget) -> bool| {
            let (mut lo, mut hi) = (0u64, 1 << 28);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if read(&mut Budget::new(1 << 30, mid)) {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            lo
        };
        let alone = least(&|b| fluree_doc_html::parse_within(&page, b).is_ok());
        let bytes = archive(BLINK, "", &[(PAGE.0, page.as_str())]);
        let archived = least(&|b| parse_within(&bytes, b).is_ok());
        assert_eq!(archived, alone);
    }

    #[test]
    fn locations_by_the_thousand_in_one_header_take_time_by_their_number() {
        assert_linear(
            "fields, then locations",
            10_000,
            |n| {
                format!(
                    "{}{}",
                    "a: b\r\n".repeat(n),
                    "Content-Location: x\r\n".repeat(n)
                )
            },
            |text| drop(Headers::parse(text)),
        );
        // The first is the one that counts, folded or not.
        let of = |text: &str| {
            let headers = Headers::parse(text);
            let joined = headers.joined_location().map(str::to_string);
            (headers.get("content-location").map(str::to_string), joined)
        };
        let some = |s: &str| Some(s.to_string());
        let folded = "Content-Location: b/ \r\n  c\r\n";
        assert_eq!(of(folded), (some("b/   c"), some("b/c")));
        let after = format!("Content-Location: a\r\n{folded}");
        assert_eq!(of(&after), (some("a"), None));
    }

    #[test]
    fn parts_and_parameters_by_the_thousand_take_time_by_their_number() {
        let frame = ("Content-Type: text/html", "");
        assert_linear(
            "empty frames",
            2_000,
            |n| archive(BLINK, "", &vec![frame; n]),
            |b| {
                let _ = is_mhtml(b);
                let _ = parse(b);
            },
        );
        assert_linear(
            "parameters",
            2_000,
            |n| {
                let params: String = (0..n).map(|i| format!("; p{i}=x")).collect();
                archive(BLINK, &params, &[PAGE])
            },
            |b| {
                let _ = parse(b);
            },
        );
    }
}
