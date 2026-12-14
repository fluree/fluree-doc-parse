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
//! * **The page** is the part the body's `start` names, else the first that
//!   is HTML. Where it is a frameset (Excel saves a workbook so, a sheet a
//!   frame), the archive's other HTML parts are read in its place, in the
//!   archive's order. Otherwise those are the frames set in the page, for
//!   the most part a site's advertising and widgets: they are left out, and
//!   [`Archive::left_out`] says so.
//! * **Images** are not read: an `<img>` is a figure, as on a web page.
//! * **Metadata** is the page's `<title>` and author, else the archive's
//!   `Subject`, where a browser repeats the title. Its `Date` is when the
//!   page was saved, not a date of the page's, and is left out.
//!
//! **Bounds.** The pages are read within one budget, the archive's. A part
//! is decoded one at a time, into at most about its size in the file, which
//! MIME does not compress. Parts nested in a part are not followed.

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

/// Whether `bytes` are a web archive rather than a message: both open with
/// the same header fields, and a message with an HTML body and its images is
/// a `multipart/related` too. An archive was sent by no one to no one (`From:
/// <Saved by Blink>`, or no sender), and its page says where it was saved
/// from (`Content-Location`).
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
    .any(|n| headers.get(n).is_some())
        || headers.get("from").is_some_and(|f| f.contains('@'));
    !mailed
        && pages(&headers, body)
            .first()
            .is_some_and(|page| page.located)
}

/// Read a web archive: its page's elements and what it declares.
pub fn parse(bytes: &[u8]) -> Result<Archive, MhtmlError> {
    parse_within(bytes, &mut Budget::default())
}

/// [`parse`], spending from `budget`, the archive's.
pub fn parse_within(bytes: &[u8], budget: &mut Budget) -> Result<Archive, MhtmlError> {
    let (headers, body) = opened(bytes);
    let pages = pages(&headers, body);
    let (root, frames) = pages.split_first().ok_or(MhtmlError::NoPage)?;
    let html = root.html();
    let mut info = fluree_doc_html::info(&html);
    if info.title.is_none() {
        info.title = eml::subject(&headers);
    }
    let mut elements = Vec::new();
    let mut left_out = Vec::new();
    if !frames.is_empty() && fluree_doc_html::is_frameset(&html) {
        drop(html);
        for frame in frames {
            fluree_doc_html::parse_after(&mut elements, &frame.html(), budget)?;
        }
    } else {
        fluree_doc_html::parse_after(&mut elements, &html, budget)?;
        if !frames.is_empty() {
            left_out.push("the pages in its frames");
        }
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

/// The HTML of each page in the archive, the root first, decoded one at a
/// time: for a caller that sizes what reading the archive takes before
/// reading it.
pub fn for_each_page(bytes: &[u8], each: &mut dyn FnMut(&str)) {
    let (headers, body) = opened(bytes);
    for page in pages(&headers, body) {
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
    /// Whether it says where it was saved from.
    located: bool,
}

impl<'a> Page<'a> {
    /// The part under `headers`, where it is HTML.
    fn of(headers: &Headers, body: &'a [u8]) -> Option<Self> {
        let kind = Params::parse(headers.get("content-type")?);
        matches!(&kind.value[..], "text/html" | "application/xhtml+xml").then(|| Page {
            body,
            encoding: headers.get("content-transfer-encoding").map(str::to_string),
            charset: kind.get("charset").map(str::to_string),
            located: headers.get("content-location").is_some(),
        })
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

/// The archive's HTML parts, its root first, then the others in the
/// archive's order. An archive of a page that draws nothing may be that page
/// under the file's own header, with no parts.
fn pages<'a>(headers: &Headers, body: &'a [u8]) -> Vec<Page<'a>> {
    let kind = Params::parse(headers.get("content-type").unwrap_or_default());
    let boundary = match kind.get("boundary") {
        Some(b) if kind.value == "multipart/related" => b,
        _ => return Page::of(headers, body).into_iter().collect(),
    };
    let start = kind.get("start").map(str::trim);
    let mut pages = Vec::new();
    let mut root = 0;
    for part in mime::multipart(body, boundary) {
        let (headers, body) = opened(part);
        let Some(page) = Page::of(&headers, body) else {
            continue;
        };
        if start.is_some() && headers.get("content-id") == start {
            root = pages.len();
        }
        pages.push(page);
    }
    if root > 0 {
        pages[..=root].rotate_right(1);
    }
    pages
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
    fn the_root_is_the_part_start_names_and_its_frames_are_said_left_out() {
        let frame = (
            "Content-Type: text/html\r\nContent-Location: https://example.com/ad",
            "<p>An advertisement</p>",
        );
        // Named as the root, though it is the second.
        let bytes = archive(
            BLINK,
            ";\r\n\tstart=\"<frame-A@mhtml.blink>\"",
            &[frame, PAGE],
        );
        let read = parse(&bytes).unwrap();
        assert_eq!(read.elements[0].text, "Café rates");
        assert!(!texts(&read).contains(&"An advertisement"));
        assert_eq!(read.left_out, ["the pages in its frames"]);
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
    fn a_page_saved_with_no_parts_is_an_archive() {
        let bytes = b"From: <Saved by Microsoft Internet Explorer 5>\r\nSubject: Notice\r\n\
            MIME-Version: 1.0\r\nContent-Type: text/html; charset=\"utf-8\"\r\n\
            Content-Location: http://example.com/\r\n\r\n<p>Closed on Monday.</p>";
        assert!(is_mhtml(bytes));
        assert_eq!(texts(&parse(bytes).unwrap()), ["Closed on Monday."]);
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
        let root = (PAGE.0, "<frameset><frame src=\"a\"></frameset>");
        let frame = ("Content-Type: text/html", sheet.as_str());
        let bytes = |n: usize| {
            let mut parts = vec![root];
            parts.extend(std::iter::repeat_n(frame, n));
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
