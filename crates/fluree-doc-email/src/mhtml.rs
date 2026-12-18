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
//!   frame. Some savers set it in a multipart of its own, beside its text
//!   (`multipart/alternative`), and it is looked for there too.
//! * **A frameset** (Excel saves a workbook so, a sheet a frame) is read as
//!   the pages its frames show, in the order it sets them. A frame whose
//!   links open pages the archive holds in another frame (Excel's sheet
//!   tabs, a site's menu) is navigation: the pages it opens are read in its
//!   place, each as in the frame its link targets. A page so opened is read
//!   whatever it links to, never taken for navigation in turn; what a page
//!   read opens, in its own frame (a table of contents' chapters) or in
//!   another (a sub-menu, and the articles that opens), is read after all
//!   else. Frames set in a page (`<iframe>`), for the most part a site's
//!   advertising and widgets, are left out, and [`Archive::left_out`] says
//!   so. An HTML part no frame names (Word's `header.htm`) is not read.
//! * **Images** are not read, nor listed: an `<img>` leaves nothing in the
//!   elements, as on a web page.
//! * **Metadata** is the page's `<title>` and author, else the archive's
//!   `Subject`, where a browser repeats the title. Its `Date` is when the
//!   page was saved, not a date of the page's, and is left out.
//!
//! **Bounds.** The pages are read within one budget, the archive's. A part
//! is decoded one at a time, into at most about its size in the file, which
//! MIME does not compress. Parts nested in a part are followed
//! [`MAX_NESTED`] deep, each level looking at the bytes of the one above once
//! more.

use crate::eml;
use crate::mime::{self, Headers, Params};
use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_model::{DocumentInfo, Element};

/// A web archive, read.
#[derive(Debug)]
pub struct Archive {
    pub elements: Vec<Element>,
    /// What the page declares about itself.
    pub info: DocumentInfo,
    /// What the archive holds and this reader leaves out, named.
    pub left_out: Vec<&'static str>,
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

/// Whether `bytes` are a web archive rather than a message: both open with
/// the same header fields, and a message with an HTML body and its images is
/// a `multipart/related` too. An archive was sent to no one. Then either what
/// saved it signs it ([`signed`]), or no one sent it and its page says where
/// it was saved from (`Content-Location`), with no file attached to it: what
/// a mail program writes of a draft may say that of its body too.
pub fn is_mhtml(bytes: &[u8]) -> bool {
    if !eml::looks_like(bytes) {
        return false;
    }
    let (headers, body) = opened(bytes);
    let mailed = [
        "to",
        "cc",
        "bcc",
        "received",
        "return-path",
        "message-id",
        "in-reply-to",
    ]
    .iter()
    .any(|n| headers.get(n).is_some());
    if mailed {
        return false;
    }
    let held = Held::of(&headers, body);
    let Some(page) = held.pages.first() else {
        return false;
    };
    let sent = headers.get("from").is_some_and(|f| f.contains('@'));
    signed(&headers) || (!sent && page.location.is_some() && !held.attached)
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
pub fn parse(bytes: &[u8]) -> Result<Archive, MhtmlError> {
    parse_within(bytes, &mut Budget::default())
}

/// [`parse`], spending from `budget`, the archive's.
pub fn parse_within(bytes: &[u8], budget: &mut Budget) -> Result<Archive, MhtmlError> {
    let (headers, body) = opened(bytes);
    let held = Held::of(&headers, body);
    let mut pages = held.pages;
    // Where `start` names no page, the first that no other frames: a saver
    // may list a frame before the page that sets it.
    if !held.named_root && pages.len() > 1 {
        let framed = framed(&pages);
        if let Some(root) = (0..pages.len()).find(|&i| !framed[i]) {
            pages[..=root].rotate_right(1);
        }
    }
    let root = pages.first().ok_or(MhtmlError::NoPage)?;
    let html = root.read(budget)?;
    let mut info = fluree_doc_html::info(&html);
    if info.title.is_none() {
        info.title = eml::subject(&headers);
    }
    let mut elements = Vec::new();
    let mut left_out = Vec::new();
    if show(&pages, html, &mut elements, budget)? {
        left_out.push("the pages in its frames");
    }
    for e in &mut elements {
        e.provenance = "mhtml";
    }
    Ok(Archive {
        elements,
        info,
        left_out,
    })
}

/// Read into `elements` what the archive shows, from its root, `html`:
/// the root, or where it is a frameset, the pages its frames show, in the
/// order it sets them, a frame that is a frameset in turn read as its own.
/// A frame whose links open pages the archive holds in another frame
/// (Excel's sheet tabs, a site's menu) is the frameset's navigation: what
/// it opens is read in its place, as in the frame its link targets (a link
/// of its own to that frame, Excel's from sheet to sheet, does not make it
/// navigation too), and its links are not. A page so opened is read as a
/// page whatever it links to, as is one whose links open no page held.
/// What a page read opens, in its own frame (a table of contents' chapters)
/// or in another (a sub-menu, and the articles that opens), is read once the
/// rest is, as pages too, where no frameset sets them and they are not read
/// already. A frameset none of whose frames the archive holds is read as
/// the page it is, for the text it holds for a browser that shows no
/// frames. A part no frame names (Word's `header.htm`, whose header and
/// footer a page draws through its style sheet) is not read. Whether a
/// page read sets in a frame a page the archive holds that is not read.
fn show(
    pages: &[Page],
    html: String,
    elements: &mut Vec<Element>,
    budget: &mut Budget,
) -> Result<bool, MhtmlError> {
    let index = Index::of(pages);
    let mut seen = vec![false; pages.len()];
    // The name of the frame each page is set in, and every frame's.
    let mut frame_of: Vec<Option<String>> = vec![None; pages.len()];
    let mut names = std::collections::HashSet::new();
    let mut framed = Vec::new();
    let mut root = Some(html);
    let mut next = vec![0];
    // The pages read pages open, read once all else is.
    let mut later: Vec<usize> = Vec::new();
    // Whether a page is opened by a link, of navigation or of a page read
    // that is the first to reach it: content, never navigation itself.
    let mut opened = vec![false; pages.len()];
    // Whether a frameset sets a page in a frame: read as its frame is,
    // whatever page links to it.
    let mut set = vec![false; pages.len()];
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
        let html = match root.take() {
            Some(html) => html,
            None => page.read(budget)?,
        };
        let base = page.location.as_deref();
        // Parsed once, whether it is read or, a frameset or navigation, its
        // memory given back.
        let parsed = fluree_doc_html::Page::parse(&html, budget)?;
        if parsed.is_frameset() {
            let frames: Vec<(usize, Option<String>)> = tags(&html, &["frame"], &["src", "name"])
                .into_iter()
                .filter_map(|mut a| {
                    let at = index.find(base, a[0].as_deref()?).filter(|&f| f != i)?;
                    Some((at, a[1].take()))
                })
                .collect();
            if !frames.is_empty() {
                parsed.discard(budget);
                for (at, name) in frames.into_iter().rev() {
                    names.extend(name.clone());
                    frame_of[at] = frame_of[at].take().or(name);
                    set[at] = true;
                    next.push(at);
                }
                continue;
            }
        }
        // The held pages, other than itself, its links open, in document
        // order, each with the frame it opens in where that is not its own:
        // where there is one, it is navigation.
        let own = frame_of[i].clone();
        let mut links = Vec::new();
        for mut a in tags(&html, &["a"], &["href", "target"]) {
            let Some(target) = a[1].take().filter(|t| names.contains(t)) else {
                continue;
            };
            let Some(at) = a[0].as_deref().and_then(|h| index.find(base, h)) else {
                continue;
            };
            if at != i {
                links.push((at, (own.as_ref() != Some(&target)).then_some(target)));
            }
        }
        // A page opened is read whatever it links to: a news page that
        // links to a sub-menu would lose its text, taken for navigation.
        let navigation = !opened[i] && links.iter().any(|(_, target)| target.is_some());
        // A page opened is set in the frame its link targets, where no
        // frame sets it already: a link it holds to that frame is then its
        // own, and does not make it navigation in turn.
        let mut open = |at: usize, target: Option<String>| {
            if frame_of[at].is_none() {
                frame_of[at] = target;
            }
            opened[at] = true;
            at
        };
        if navigation {
            parsed.discard(budget);
            next.extend(
                links
                    .into_iter()
                    .rev()
                    .filter(|(_, target)| target.is_some())
                    .map(|(at, target)| open(at, target)),
            );
            continue;
        }
        // What a page read opens, in another frame (a sub-menu and the
        // articles it opens in turn) or in its own (a table of contents'
        // chapters), is read once all the frames show and their navigation
        // opens is, where none of them is it: a sheet's link to another
        // sheet leaves the sheets in the tabs' order. A page read already,
        // or one a frameset sets, is not opened by it: an article's link
        // back to its section's menu leaves the menu navigation.
        later.extend(links.into_iter().map(|(at, target)| {
            if !seen[at] && !set[at] {
                open(at, target)
            } else {
                at
            }
        }));
        framed.extend(
            tags(&html, &["frame", "iframe"], &["src"])
                .iter()
                .filter_map(|a| index.find(base, a[0].as_deref()?)),
        );
        parsed.append_to(elements);
    }
    Ok(framed.into_iter().any(|i| !seen[i]))
}

/// The HTML of each page in the archive, the root first, decoded one at a
/// time: for a caller that sizes what reading the archive takes before
/// reading it.
pub fn for_each_page(bytes: &[u8], each: &mut dyn FnMut(&str)) {
    let (headers, body) = opened(bytes);
    for page in Held::of(&headers, body).pages {
        each(&page.html());
    }
}

/// The file's header fields and the body under them.
fn opened(bytes: &[u8]) -> (Headers, &[u8]) {
    let (head, body) = mime::split(bytes);
    (Headers::parse(&mime::header_text(head)), body)
}

/// An HTML part, as the archive holds it.
struct Page<'a> {
    body: &'a [u8],
    encoding: Option<String>,
    charset: Option<String>,
    /// Where it says it was saved from.
    location: Option<String>,
    /// Its `Content-ID`, by which a `cid:` address names it.
    id: Option<String>,
    /// Whether it is XHTML (`application/xhtml+xml`), which is XML.
    xhtml: bool,
}

impl<'a> Page<'a> {
    /// The part under `headers`, where it is HTML.
    fn of(headers: &Headers, body: &'a [u8]) -> Option<Self> {
        let kind = Params::parse(headers.get("content-type")?);
        let xhtml = kind.value == "application/xhtml+xml";
        (xhtml || kind.value == "text/html").then(|| Page {
            body,
            encoding: headers.get("content-transfer-encoding").map(str::to_string),
            charset: kind.get("charset").map(str::to_string),
            location: headers
                .get("content-location")
                .map(|l| l.trim().to_string()),
            id: headers.get("content-id").map(|i| content_id(i).to_string()),
            xhtml,
        })
    }

    /// Its text, for the HTML reader: [`Page::html`], rewritten as XML
    /// means it where it is XHTML (`fluree_doc_html::xhtml`), what that adds
    /// spent from `budget`.
    fn read(&self, budget: &mut Budget) -> Result<String, TooLarge> {
        let html = self.html();
        if !self.xhtml {
            return Ok(html);
        }
        Ok(fluree_doc_html::xhtml(&html, budget)?.into_owned())
    }

    /// Its text: in the charset its part declares, else decoded as a saved
    /// page is, by what the page itself says.
    fn html(&self) -> String {
        let bytes = mime::transfer_decode(self.body, self.encoding.as_deref());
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
            held.pages.extend(Page::of(headers, body));
            return held;
        }
        let start = kind.get("start").map(content_id);
        let root = held.look_into(&kind, body, start, MAX_NESTED);
        if let Some(root) = root.filter(|&r| r < held.pages.len()) {
            held.pages[..=root].rotate_right(1);
            held.named_root = true;
        }
        held
    }

    /// Add what the parts of `body`, a multipart of this `kind`, hold, down
    /// through `depth` more multiparts. Where the page `start` names is among
    /// the pages, or the first page of the multipart it names; nowhere where
    /// it names a part that holds no page.
    fn look_into(
        &mut self,
        kind: &Params,
        body: &'a [u8],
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
            let kind = Params::parse(headers.get("content-type").unwrap_or_default());
            if !kind.value.starts_with("multipart/") {
                self.pages.extend(Page::of(&headers, body));
            } else if depth > 0 {
                root = self.look_into(&kind, body, start, depth - 1).or(root);
            }
            // The part named, where it is a page or holds one: a part that
            // is not names none, and the root is found as without `start`.
            let named = start.is_some() && headers.get("content-id").map(content_id) == start;
            if named && self.pages.len() > before {
                root = Some(before);
            }
        }
        root
    }
}

/// A `Content-ID` as `start` names it, with its angle brackets or without
/// (`<root>`, `root`).
fn content_id(id: &str) -> &str {
    let id = id.trim();
    id.strip_prefix('<')
        .and_then(|i| i.strip_suffix('>'))
        .unwrap_or(id)
        .trim()
}

/// Which of `pages` another of them sets in a frame (`<frame src>`,
/// `<iframe src>`): each page decoded once, one at a time, and each frame
/// looked up once.
fn framed(pages: &[Page]) -> Vec<bool> {
    let index = Index::of(pages);
    let mut framed = vec![false; pages.len()];
    for (j, page) in pages.iter().enumerate() {
        for a in tags(&page.html(), &["frame", "iframe"], &["src"]) {
            let at = a[0]
                .as_deref()
                .and_then(|src| index.find(page.location.as_deref(), src));
            if let Some(i) = at.filter(|&i| i != j) {
                framed[i] = true;
            }
        }
    }
    framed
}

/// The pages of an archive by what names them: where each says it was
/// saved from, and its `Content-ID`. The first of two that say the same.
struct Index<'p> {
    located: std::collections::HashMap<&'p str, usize>,
    identified: std::collections::HashMap<&'p str, usize>,
}

impl<'p> Index<'p> {
    fn of(pages: &'p [Page]) -> Self {
        let mut index = Index {
            located: Default::default(),
            identified: Default::default(),
        };
        for (i, p) in pages.iter().enumerate() {
            if let Some(l) = p.location.as_deref() {
                index.located.entry(l).or_insert(i);
            }
            if let Some(id) = p.id.as_deref() {
                index.identified.entry(id).or_insert(i);
            }
        }
        index
    }

    /// The page `src` names from a page saved from `base`, by its address
    /// ([`resolve`]) or, as `cid:`, its `Content-ID`.
    fn find(&self, base: Option<&str>, src: &str) -> Option<usize> {
        let src = src.trim();
        match src.get(..4) {
            Some(scheme) if scheme.eq_ignore_ascii_case("cid:") => {
                self.identified.get(content_id(&src[4..])).copied()
            }
            _ => self.located.get(resolve(base, src).as_str()).copied(),
        }
    }
}

/// The start tags of `html` named one of `names` (lowercase), each as the
/// value, as written, of each of `attrs` (lowercase) it sets.
fn tags(html: &str, names: &[&str], attrs: &[&str]) -> Vec<Vec<Option<String>>> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(lt) = lower[at..].find('<') {
        let open = at + lt + 1;
        let tag = &lower[open..];
        let end = tag.find('>').unwrap_or(tag.len());
        let named = names.iter().any(|n| {
            tag.strip_prefix(n)
                .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_whitespace()))
        });
        if named {
            let value = |a: &&str| {
                let r = attribute(&tag[..end], a)?;
                Some(html[open + r.start..open + r.end].to_string())
            };
            out.push(attrs.iter().map(value).collect());
        }
        at = open + end;
    }
    out
}

/// Where the value of the attribute `name` stands in `tag` (lowercased, the
/// text of a start tag after its `<`), quoted or not.
fn attribute(tag: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let bytes = tag.as_bytes();
    let mut from = 0;
    while let Some(at) = tag[from..].find(name) {
        let at = from + at;
        from = at + name.len();
        let before = at.checked_sub(1).map(|b| bytes[b]);
        if !before.is_some_and(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let start = tag.len() - value.len();
        return Some(match value.chars().next() {
            Some(q @ ('"' | '\'')) => {
                let len = value[1..].find(q).unwrap_or(value.len() - 1);
                start + 1..start + 1 + len
            }
            _ => {
                let len = value
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(value.len());
                start..start + len
            }
        });
    }
    None
}

/// The address `src` names from a page saved from `base`: as it is where it
/// is absolute, else from `base`'s directory (`./` and `../` taken), less
/// any fragment.
fn resolve(base: Option<&str>, src: &str) -> String {
    let src = src.trim();
    let src = src.split('#').next().unwrap_or(src);
    let absolute = src.split_once(':').is_some_and(|(scheme, _)| {
        !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    let Some(base) = base.filter(|_| !absolute) else {
        return src.to_string();
    };
    let base = base.split(['#', '?']).next().unwrap_or(base);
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
    for seg in src.split('/') {
        match seg {
            "." => {}
            ".." if parts.len() > floor => {
                parts.pop();
            }
            ".." => {}
            _ => parts.push(seg),
        }
    }
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Format;
    use fluree_doc_model::scaling::assert_linear;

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

    fn texts(a: &Archive) -> Vec<&str> {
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
        let read = parse(&archive(BLINK, "", &[page])).unwrap();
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
        let read = parse(&archive("", "", &[page, header])).unwrap();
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
        let read = parse(&archive("", "", &parts)).unwrap();
        assert_eq!(texts(&read), ["Sheet one", "Sheet two", "Sheet three"]);
        assert_eq!(read.info.title.as_deref(), Some("Plan"));
        assert!(read.left_out.is_empty());
        // A sheet the tab bar opens that links to another sheet, in the
        // sheet's frame, is still a sheet, not navigation.
        let mut linked = parts;
        linked[2].1 = "<table><tr><td>Sheet two</td>\
             <td><a href=\"sheet003.htm#RANGE!A1\" target=\"frSheet\">go</a></td></tr></table>";
        let read = parse(&archive("", "", &linked)).unwrap();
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
        let read = parse(&archive("", "", &linked)).unwrap();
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
        let read = parse(&archive("", "", &parts)).unwrap();
        assert_eq!(texts(&read), ["Home text", "News text", "Back"]);
        assert!(read.left_out.is_empty());
    }

    /// A site saved as a frameset of `menu` and `main` (`home`), with the
    /// other pages in `rest`, (path, HTML).
    fn site(rest: &[(&str, &'static str)]) -> Archive {
        site_of(
            "<frameset cols=\"20%,*\"><frame src=menu name=menu>\
             <frame src=home name=main></frameset>",
            rest,
        )
    }

    /// The archive of a site whose root, `http://x/`, is `frameset`, and
    /// whose other pages are `rest`, each at `http://x/` and its path.
    fn site_of(frameset: &str, rest: &[(&str, &str)]) -> Archive {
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
        parse(&archive("", "", &parts)).unwrap()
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
        let read = parse(&archive("", "", &parts)).unwrap();
        assert_eq!(texts(&read), ["Top", "Bottom", "Main"]);
        assert!(read.left_out.is_empty());
        // A frameset the archive holds none of the frames of is read as the
        // page it is.
        let alone = (
            "Content-Type: text/html\r\nContent-Location: http://x/",
            "<frameset><frame src=\"gone\"><noframes><body><p>No frames</p></body></noframes></frameset>",
        );
        let read = parse(&archive(BLINK, "", &[alone, parts[1]])).unwrap();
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
        let read = parse(&archive(ie8, "", &[page])).unwrap();
        assert_eq!(texts(&read), ["Café crème brûlée"]);
        // Labelled so by the page's own `<meta>`, its part naming none.
        let page = (
            "Content-Type: text/html\r\n\
             Content-Transfer-Encoding: quoted-printable\r\n\
             Content-Location: http://example.com/menu",
            "<html><head><meta http-equiv=3DContent-Type content=3D\"text/html; =\r\n\
             charset=3Dx-user-defined\"></head><body><p>Caf=E9 cr=E8me br=FBl=E9e</p></body></html>",
        );
        let read = parse(&archive(ie8, "", &[page])).unwrap();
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
        let read = parse(&archive(BLINK, "", &[page])).unwrap();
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
            "<h1>News</h1><iframe width=1 src='../ad#top'></iframe>",
        );
        for start in [";\r\n\tstart=\"root\"", "; start=\" <root> \"", ""] {
            let read = parse(&archive(BLINK, start, &[frame, page])).unwrap();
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
        let read = parse(&archive("", "", &[sheet, frameset])).unwrap();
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
        assert_eq!(texts(&parse(&archive(BLINK, "", &[a, b])).unwrap()), ["A"]);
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
            let read = parse(&archive(BLINK, start, &[first, second])).unwrap();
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
        let read = parse(&archive(BLINK, "; start=\"<img>\"", &[image, frame, page])).unwrap();
        assert_eq!(texts(&read), ["News"]);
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
            ("//cdn.example.com/ad", "https://cdn.example.com/ad"),
            ("http://other.example/ad", "http://other.example/ad"),
        ] {
            assert_eq!(resolve(base, src), to, "{src}");
        }
        assert_eq!(resolve(None, "ad"), "ad");
        let html =
            "<FRAME SRC=\"A.htm\" Name=Main><iframe data-src=x src=b><frameset src=c><frame>";
        assert_eq!(
            tags(html, &["frame", "iframe"], &["src", "name"]),
            [
                vec![Some("A.htm".to_string()), Some("Main".to_string())],
                vec![Some("b".to_string()), None]
            ]
        );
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
        let read = parse(&archive(BLINK, start, &[other, (&header, &body)])).unwrap();
        assert_eq!(read.info.title.as_deref(), Some("Music"));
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
        assert_eq!(texts(&parse(&deep(MAX_NESTED)).unwrap()), ["Deep"]);
        assert!(matches!(
            parse(&deep(MAX_NESTED + 1)),
            Err(MhtmlError::NoPage)
        ));
        assert!(parse(&deep(5_000)).is_err());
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
    fn an_archive_with_no_page_is_refused_and_one_cut_short_is_read() {
        let e = parse(&archive(BLINK, "", &[IMAGE])).unwrap_err();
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
