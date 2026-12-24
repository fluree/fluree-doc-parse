//! Which reader a file goes to: by its content first, by its name or its
//! declared media type only where the content cannot tell.

use std::borrow::Cow;
use std::path::Path;

/// Which reader a file goes to.
///
/// `#[non_exhaustive]`: a format gains a variant when its reader lands, so a
/// caller's `match` keeps an arm for what it does not name, and a caller
/// that hands everything it does not read itself to [`crate::read`] reads
/// a new format without a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Kind {
    Pdf,
    Markdown,
    Text,
    Html,
    Docx,
    Pptx,
    Xlsx,
    /// A delimited file: CSV, or TSV by its extension.
    Csv,
    /// An Excel 97-2003 workbook (BIFF8).
    Xls,
    /// An XPS or OpenXPS document.
    Xps,
    /// A Word 97-2003 document.
    Doc,
    /// An OpenDocument text, spreadsheet or presentation.
    Odf,
    /// An Excel binary workbook.
    Xlsb,
    /// A PowerPoint 97-2003 presentation.
    Ppt,
    /// A Rich Text Format document.
    Rtf,
    /// An EPUB book.
    Epub,
    /// An MHTML web archive: a saved web page.
    Mhtml,
    /// A WebVTT or SubRip transcript.
    Transcript,
    /// An `.eml` or `.msg` message, or the `winmail.dat` of one.
    Email,
    /// A PNG, JPEG, TIFF, GIF, BMP or WebP image.
    Image,
    /// An audio or video recording (`fluree-doc-media`): read by a
    /// multimodal model the caller calls, with the request that crate makes
    /// for it.
    Media,
    /// A format recognised, by its extension or its content, that no reader
    /// reads yet ([`refusal`]): refused by name rather than handed to the
    /// PDF reader, whose `parse: Invalid` would read as a corrupt PDF.
    Unsupported,
}

impl Kind {
    /// The reader a file's extension names, if it names one;
    /// [`Kind::Unsupported`] for a format no reader reads yet.
    pub fn by_name(name: &Path) -> Option<Kind> {
        let ext = name.extension()?.to_str()?;
        if UNSUPPORTED.iter().any(|(e, _)| ext.eq_ignore_ascii_case(e)) {
            return Some(Kind::Unsupported);
        }
        EXTENSIONS
            .iter()
            .find(|(_, exts)| exts.iter().any(|e| ext.eq_ignore_ascii_case(e)))
            .map(|(kind, _)| *kind)
    }

    /// The reader a declared media type names (`text/csv`,
    /// `application/msword`, …), its parameters (`; charset=…`) and case
    /// ignored; `None` for a type that names no format, as
    /// `application/octet-stream` does not.
    pub fn by_media_type(mime: &str) -> Option<Kind> {
        let essence = mime.split(';').next()?.trim();
        MEDIA_TYPES
            .iter()
            .find(|(_, types)| types.iter().any(|t| essence.eq_ignore_ascii_case(t)))
            .map(|(kind, _)| *kind)
    }

    /// Whether [`crate::read`] reads it. A PDF, an XPS document and an image
    /// are laid out as pages by `fluree-doc-pdf` (`fluree-doc-xps`,
    /// `fluree-doc-image`), with their geometry, OCR and model escalation;
    /// an e-mail carries attachments, each a document of its own
    /// (`fluree-doc-email`); a recording is heard by a model
    /// (`fluree-doc-media`); a format no reader reads is refused.
    pub fn is_read_here(self) -> bool {
        !matches!(
            self,
            Kind::Pdf | Kind::Xps | Kind::Image | Kind::Email | Kind::Media | Kind::Unsupported
        )
    }
}

/// What a caller knows of a file besides its bytes: its name, and the media
/// type it was declared with (an upload's `Content-Type`, an attachment's).
/// Either may be missing, or wrong: the content wins where it tells.
///
/// `#[non_exhaustive]`, so that what a caller may know gains a field
/// without a break: built by [`Hint::named`], [`Hint::with_media_type`]
/// and `Hint::default()` (nothing known), its fields read and set as they
/// are.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct Hint<'a> {
    pub name: Option<&'a Path>,
    pub media_type: Option<&'a str>,
}

impl<'a> Hint<'a> {
    /// A file known by its name only.
    pub fn named<P: AsRef<Path> + ?Sized>(name: &'a P) -> Self {
        Hint {
            name: Some(name.as_ref()),
            media_type: None,
        }
    }

    /// The same, declared with `media_type` too (an upload's
    /// `Content-Type`): `Hint::default().with_media_type(…)` for a file
    /// known by its type only.
    pub fn with_media_type(self, media_type: &'a str) -> Self {
        Hint {
            media_type: Some(media_type),
            ..self
        }
    }

    /// The reader the name names, else the one the media type does: what
    /// the caller says the file is.
    fn declared(&self) -> Option<Kind> {
        self.name
            .and_then(Kind::by_name)
            .or_else(|| self.media_type.and_then(Kind::by_media_type))
    }

    /// Whether the file is declared XML: named `.xml`, or typed so where its
    /// name names no reader.
    fn is_xml(&self) -> bool {
        self.declares("xml", &["application/xml", "text/xml"])
    }

    /// Whether the file is declared XHTML: named `.xhtml`, or typed so where
    /// its name names no reader. A browser reads such a page as XML, and one
    /// named `.html` as HTML, whatever it opens with.
    pub(crate) fn is_xhtml(&self) -> bool {
        self.declares("xhtml", &["application/xhtml+xml"])
    }

    /// Whether the file is named `.ext`, or typed as one of `types` where its
    /// name names no reader.
    fn declares(&self, ext: &str, types: &[&str]) -> bool {
        let named = self
            .name
            .and_then(Path::extension)
            .is_some_and(|e| e.eq_ignore_ascii_case(ext));
        named || self.typed_as(types)
    }

    /// Whether the file is typed as one of `types`, its parameters and case
    /// ignored, where its name names no reader: what it is declared by its
    /// type alone.
    fn typed_as(&self, types: &[&str]) -> bool {
        self.name.and_then(Kind::by_name).is_none()
            && self.media_type.is_some_and(|m| {
                let essence = m.split(';').next().unwrap_or("").trim();
                types.iter().any(|t| essence.eq_ignore_ascii_case(t))
            })
    }

    /// Whether the file is declared tab-separated: named `.tsv`, or typed
    /// `text/tab-separated-values`. A `.csv`'s delimiter is sniffed.
    pub fn tab_separated(&self) -> bool {
        let named = self
            .name
            .and_then(Path::extension)
            .is_some_and(|e| e.eq_ignore_ascii_case("tsv"));
        let typed = self.media_type.is_some_and(|m| {
            m.split(';')
                .next()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("text/tab-separated-values"))
        });
        named || typed
    }
}

/// Every extension a reader reads, by the reader it goes to. Word,
/// PowerPoint and Excel's macro-enabled, template and show variants are the
/// same package under another name.
pub const EXTENSIONS: &[(Kind, &[&str])] = &[
    (Kind::Pdf, &["pdf"]),
    (Kind::Markdown, &["md", "markdown"]),
    (Kind::Text, &["txt", "text"]),
    (Kind::Html, &["html", "htm", "xhtml"]),
    (Kind::Docx, &["docx", "docm", "dotx", "dotm"]),
    (
        Kind::Pptx,
        &["pptx", "pptm", "potx", "potm", "ppsx", "ppsm"],
    ),
    (Kind::Xlsx, &["xlsx", "xlsm", "xltx", "xltm"]),
    (Kind::Csv, &["csv", "tsv"]),
    (Kind::Xls, &["xls", "xlt"]),
    (Kind::Xps, &["xps", "oxps"]),
    (Kind::Doc, &["doc", "dot"]),
    (Kind::Odf, &["odt", "ott", "ods", "ots", "odp", "otp"]),
    (Kind::Xlsb, &["xlsb"]),
    (Kind::Ppt, &["ppt", "pps", "pot"]),
    (Kind::Rtf, &["rtf"]),
    (Kind::Epub, &["epub"]),
    (Kind::Mhtml, &["mht", "mhtml"]),
    (Kind::Transcript, &["vtt", "srt"]),
    (Kind::Email, &["eml", "msg"]),
    (Kind::Image, fluree_doc_pdf::image::EXTENSIONS),
    (Kind::Media, fluree_doc_media::EXTENSIONS),
];

/// The media types each reader's formats are registered or commonly sent
/// under, as [`EXTENSIONS`] lists their names.
///
/// Not XML's (`application/xml`, `text/xml`): like an `.xml` name, they say
/// what a file is written in, not which reader takes it, so a record, a
/// media asset, an Office document saved as XML and an XHTML page sent with
/// one are told as they are without it ([`Hint::is_xml`], [`detect`]).
const MEDIA_TYPES: &[(Kind, &[&str])] = &[
    (Kind::Pdf, &["application/pdf"]),
    (Kind::Markdown, &["text/markdown", "text/x-markdown"]),
    (Kind::Text, &["text/plain"]),
    (Kind::Html, &["text/html", "application/xhtml+xml"]),
    (
        Kind::Docx,
        &[
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
            "application/vnd.ms-word.document.macroenabled.12",
            "application/vnd.ms-word.template.macroenabled.12",
        ],
    ),
    (
        Kind::Pptx,
        &[
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "application/vnd.openxmlformats-officedocument.presentationml.template",
            "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
            "application/vnd.ms-powerpoint.presentation.macroenabled.12",
            "application/vnd.ms-powerpoint.slideshow.macroenabled.12",
        ],
    ),
    (
        Kind::Xlsx,
        &[
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
            "application/vnd.ms-excel.sheet.macroenabled.12",
            "application/vnd.ms-excel.template.macroenabled.12",
        ],
    ),
    (Kind::Csv, &["text/csv", "text/tab-separated-values"]),
    (Kind::Xls, &["application/vnd.ms-excel"]),
    (
        Kind::Xps,
        &["application/vnd.ms-xpsdocument", "application/oxps"],
    ),
    (Kind::Doc, &["application/msword"]),
    (
        Kind::Odf,
        &[
            "application/vnd.oasis.opendocument.text",
            "application/vnd.oasis.opendocument.text-template",
            "application/vnd.oasis.opendocument.spreadsheet",
            "application/vnd.oasis.opendocument.spreadsheet-template",
            "application/vnd.oasis.opendocument.presentation",
            "application/vnd.oasis.opendocument.presentation-template",
        ],
    ),
    (
        Kind::Xlsb,
        &["application/vnd.ms-excel.sheet.binary.macroenabled.12"],
    ),
    (Kind::Ppt, &["application/vnd.ms-powerpoint"]),
    (Kind::Rtf, &["application/rtf", "text/rtf"]),
    (Kind::Epub, &["application/epub+zip"]),
    (
        Kind::Mhtml,
        &["multipart/related", "application/x-mimearchive"],
    ),
    (
        Kind::Transcript,
        &["text/vtt", "application/x-subrip", "text/srt"],
    ),
    (
        Kind::Email,
        &[
            "message/rfc822",
            "application/vnd.ms-outlook",
            "application/ms-tnef",
            "application/vnd.ms-tnef",
        ],
    ),
    (
        Kind::Image,
        &[
            "image/png",
            "image/jpeg",
            "image/tiff",
            "image/gif",
            "image/bmp",
            "image/webp",
        ],
    ),
    (Kind::Media, fluree_doc_media::MEDIA_TYPES),
];

/// Document formats with no reader yet, by extension, with what each is.
///
/// Listed so that a file of one is refused by name, and counted as such in
/// a batch, rather than read as a PDF and failing as a corrupt one. A format
/// leaves this list when its reader lands.
const UNSUPPORTED: &[(&str, &str)] = &[
    ("wpd", "WordPerfect document"),
    ("pages", "Apple Pages document"),
    ("numbers", "Apple Numbers spreadsheet"),
    ("key", "Apple Keynote presentation"),
    ("fodt", "OpenDocument text saved as flat XML"),
    ("fods", "OpenDocument spreadsheet saved as flat XML"),
    ("fodp", "OpenDocument presentation saved as flat XML"),
];

/// An OLE compound file's signature: Word, Excel and PowerPoint 97-2003
/// files, and Outlook's `.msg`, all start with it.
const COMPOUND_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Why a file no reader reads is refused, naming the format: by its
/// extension where that names one, else by its content. `None` for a file
/// some reader takes.
///
/// Meant for an input [`detect`] found [`Kind::Unsupported`], or one read
/// as a PDF: a compound file that is not an Outlook message (the e-mail
/// reader takes those first) is an Office 97-2003 file, never a PDF.
pub fn refusal(data: &[u8], hint: &Hint) -> Option<String> {
    let ext = hint
        .name
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .and_then(|ext| {
            UNSUPPORTED
                .iter()
                .find(|(e, _)| ext.eq_ignore_ascii_case(e))
        });
    match ext {
        Some((e, what)) => Some(format!(
            "unsupported format (.{e}, {what}): no reader for it yet"
        )),
        None if data.starts_with(&COMPOUND_MAGIC) => Some(
            "unsupported format (an OLE compound file that is no Word, Excel or PowerPoint 97-2003 \
             document nor Outlook message): no reader for it yet"
                .into(),
        ),
        None => office_xml(data).map(|(what, save)| {
            format!("unsupported format ({what}): no reader for it yet; save it as {save}")
        }),
    }
}

/// Whether `data` is a PDF whose header may come after a prefix: the header
/// within the first kilobyte, where a reader finds it, and what a PDF holds
/// that text quoting a header does not, either the comment line of binary
/// bytes a writer puts after the header (`%âãÏÓ`) or the end-of-file marker
/// within the last kilobyte. A header alone is no PDF: a list of file
/// signatures, one a line, holds one.
///
/// Where the file is named as a table (`table`), a list of signatures may
/// hold the marker too, so the marker counts only beside a NUL, which a
/// PDF's compressed streams hold and text does not: the CSV reader refuses
/// it.
fn is_pdf(data: &[u8], table: bool) -> bool {
    let Some(at) = data[..data.len().min(1024)]
        .windows(5)
        .position(|w| w == b"%PDF-")
    else {
        return false;
    };
    let binary_line = data[at..]
        .split(|&b| b == b'\n' || b == b'\r')
        .filter(|l| !l.is_empty())
        .nth(1)
        .is_some_and(|l| {
            let l = &l[..l.len().min(64)];
            l.starts_with(b"%") && l.iter().filter(|&&b| b >= 0x80).count() >= 4
        });
    let tail = &data[data.len().saturating_sub(1024)..];
    binary_line || (tail.windows(5).any(|w| w == b"%%EOF") && (!table || data.contains(&0)))
}

/// The reader a file's signature names: the bytes it opens with, which no
/// file of another format shares, so they win over any name. A PDF; an
/// image; an audio or video recording; an OLE compound file by the stream that makes it an Outlook
/// message, an Excel, Word or PowerPoint 97-2003 file; a zip by the part
/// that makes it an XPS document, an OpenDocument file, an Excel binary
/// workbook, an EPUB book or an Office package; RTF by `{\rtf`. `None` for
/// anything else, a compound file or a zip none of them included.
pub(crate) fn by_signature(data: &[u8]) -> Option<Kind> {
    if data.starts_with(b"%PDF-") {
        return Some(Kind::Pdf);
    }
    if fluree_doc_pdf::image::Format::sniff(data).is_some() {
        return Some(Kind::Image);
    }
    // Audio and video by their container, which only they share: RIFF of
    // a WAVE or an AVI form, not a WebP image's; an ISO base media file of
    // an audio or video brand, not a HEIF, AVIF or camera raw image's.
    if fluree_doc_media::sniff(data).is_some() {
        return Some(Kind::Media);
    }
    if data.starts_with(&COMPOUND_MAGIC) {
        return if fluree_doc_email::Format::sniff(data).is_some() {
            Some(Kind::Email)
        } else if fluree_doc_xls::is_xls(data) {
            Some(Kind::Xls)
        } else if fluree_doc_doc::is_doc(data) {
            Some(Kind::Doc)
        } else if fluree_doc_ppt::is_ppt(data) {
            Some(Kind::Ppt)
        } else {
            None
        };
    }
    if data.starts_with(b"PK") {
        if fluree_doc_odf::Format::sniff(data).is_some() {
            return Some(Kind::Odf);
        }
        if fluree_doc_xls::is_xlsb(data) {
            return Some(Kind::Xlsb);
        }
        if fluree_doc_epub::is_epub(data) {
            return Some(Kind::Epub);
        }
        return by_content(data, false);
    }
    fluree_doc_rtf::is_rtf(data).then_some(Kind::Rtf)
}

/// The reader a file's content names, where its name does not: an XPS
/// document, or an Office package by the part its root relationship names
/// as the document (`word/`, `ppt/`, `xl/`); a web page; and, where
/// `delimited` (a file named as an Office 97-2003 one, which spreadsheet
/// exports are, or named as nothing), comma-, semicolon- or tab-separated
/// text.
fn by_content(data: &[u8], delimited: bool) -> Option<Kind> {
    // Excel 2003's XML workbook holds `<Table>`, which is no web page.
    if office_xml(data).is_some() {
        return Some(Kind::Unsupported);
    }
    if data.starts_with(b"PK") {
        if fluree_doc_xps::is_xps(data) {
            return Some(Kind::Xps);
        }
        let main = fluree_doc_ooxml::Package::open(data)
            .ok()?
            .root("officeDocument")?;
        return match main.split('/').next()? {
            "word" => Some(Kind::Docx),
            "ppt" => Some(Kind::Pptx),
            "xl" => Some(Kind::Xlsx),
            _ => None,
        };
    }
    if is_html(data) {
        return Some(Kind::Html);
    }
    (delimited && is_delimited(data)).then_some(Kind::Csv)
}

/// What `data` is, and what to save it as to have it read, where it is an
/// Office document saved as one XML file: Excel's and Word's of 2003, an
/// Office package written out flat, or an OpenDocument file's flat form. By
/// the instruction Office opens one with, in its prolog, else by the name of
/// its root in the namespace the root declares for it, whatever its prefix:
/// Excel's `Workbook`, Word's `wordDocument`, a flat package's `package`
/// and a flat OpenDocument file's `document`, each in its own namespace.
/// Both are read in its prolog and its root's start tag, as far as the
/// tag's `>`, within [`ROOT_TAG_BOUND`]: Word declares many namespaces on
/// its root, and may push its own past the first kilobyte.
/// `None` for any other XML, and for a web page. What a document holds below
/// its root, or in a comment, says nothing: Word's saved page holds a
/// `<w:WordDocument>` of settings, a page may name `progid="Excel.Sheet"` in
/// an `<object>`, a configuration may cite Office's instruction in a
/// comment, and a stylesheet that writes WordML holds a `<w:wordDocument>`
/// in a template.
fn office_xml(data: &[u8]) -> Option<(&'static str, &'static str)> {
    let head = text_head(data, ROOT_TAG_BOUND);
    let head = &head[..root_tag_end(&head).unwrap_or(head.len())];
    if is_page(head) {
        return None;
    }
    let lower = head.to_ascii_lowercase();
    let opens = fluree_doc_text::prolog_instructions(&lower).find_map(mso_application);
    let root = root(head)?;
    let local = root.rsplit(|&b| b == b':').next().unwrap_or(root);
    let namespace = namespace(head, root);
    let is = |name: &[u8], ns: &[u8]| local == name && namespace == Some(ns);
    const SPREADSHEET: &[u8] = b"urn:schemas-microsoft-com:office:spreadsheet";
    const WORDML: &[u8] = b"http://schemas.microsoft.com/office/word/2003/wordml";
    const FLAT_OPC: &[u8] = b"http://schemas.microsoft.com/office/2006/xmlPackage";
    const ODF_OFFICE: &[u8] = b"urn:oasis:names:tc:opendocument:xmlns:office:1.0";
    if opens == Some(b"excel.sheet") || is(b"Workbook", SPREADSHEET) {
        return Some(("an Excel 2003 XML spreadsheet", ".xlsx"));
    }
    if opens == Some(b"word.document") || is(b"wordDocument", WORDML) {
        return Some(("a Word document saved as XML", ".docx"));
    }
    if opens == Some(b"powerpoint.show") {
        return Some(("a PowerPoint presentation saved as XML", ".pptx"));
    }
    if is(b"package", FLAT_OPC) {
        return Some(("an Office document saved as XML", ".docx, .xlsx or .pptx"));
    }
    // Its root's local name whole: `document-content` is a part of one.
    is(b"document", ODF_OFFICE).then_some((
        "an OpenDocument file saved as flat XML",
        ".odt, .ods or .odp",
    ))
}

/// How far into a file its prolog and its root's start tag are looked for,
/// in characters: far past the namespaces Word declares on its root, and
/// short of a whole document scanned for a tag never closed.
const ROOT_TAG_BOUND: usize = 64 * 1024;

/// Where the start tag of the root element of `head` ends, past its `>`:
/// the first `>` past the prolog outside a quoted value, which may hold
/// one. `None` where `head` opens with no element past its prolog, or ends
/// first.
fn root_tag_end(head: &[u8]) -> Option<usize> {
    let start = fluree_doc_text::prolog_end(head)?;
    if head.get(start) != Some(&b'<') {
        return None;
    }
    let mut quote = None;
    for (at, &b) in head.iter().enumerate().skip(start) {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            None if b == b'>' => return Some(at + 1),
            None => {}
        }
    }
    None
}

/// The program a processing instruction names if it is
/// `<?mso-application progid="…"?>` (lowercased), which Office opens the
/// file with, in either quotes.
fn mso_application(instruction: &[u8]) -> Option<&[u8]> {
    let rest = instruction.strip_prefix(b"<?mso-application")?;
    let rest = rest.strip_suffix(b"?>")?;
    if !rest.first().is_some_and(u8::is_ascii_whitespace) {
        return None;
    }
    let id = rest.windows(7).position(|w| w == b"progid=")? + 7;
    let (quote, value) = rest[id..].split_first()?;
    let len = value.iter().position(|b| b == quote)?;
    matches!(quote, b'"' | b'\'').then(|| &value[..len])
}

/// The first `n` characters or so of `data` as the bytes of its text, for
/// its markup to be looked at: past a UTF-8 byte-order mark, and decoded
/// where it is UTF-16, by its mark or by a first tag written in it (which is
/// otherwise half NUL bytes, and no tag).
fn text_head(data: &[u8], n: usize) -> Cow<'_, [u8]> {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let Some((little, mark)) = utf16(data) else {
        return Cow::Borrowed(&data[..data.len().min(n)]);
    };
    let units = &data[mark..];
    Cow::Owned(utf16_text(&units[..units.len().min(2 * n)], little).into_bytes())
}

/// Whether `data`, past a UTF-8 byte-order mark, is UTF-16, by its mark or
/// by a first tag written in it: little-endian or not, and the length of
/// its mark.
fn utf16(data: &[u8]) -> Option<(bool, usize)> {
    match data {
        [0xFF, 0xFE, ..] => Some((true, 2)),
        [0xFE, 0xFF, ..] => Some((false, 2)),
        _ => fluree_doc_model::charset::markup_utf16(data).map(|enc| (enc.name() == "UTF-16LE", 0)),
    }
}

/// UTF-16 `bytes` as text, an odd last byte left out and a unit a pair
/// lacks its other half of replaced, as a window cut through one leaves it.
fn utf16_text(bytes: &[u8], little: bool) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|u| {
        let u = [u[0], u[1]];
        if little {
            u16::from_le_bytes(u)
        } else {
            u16::from_be_bytes(u)
        }
    });
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// How much of a file, in bytes, [`opens_as_xml`] looks at at each end of
/// it, past which it does not decode it whole: far past the namespaces and
/// the prolog a document opens with, and short of a multi-gigabyte log
/// copied whole to be told.
const XML_WINDOW: usize = 64 * 1024;

/// The text of the first and the last [`XML_WINDOW`] bytes of `data`, in
/// the encoding its start says (UTF-16 by its mark or its first tag, the
/// tail's units counted from the head's), else as UTF-8 with what is not
/// replaced, since only the markup is looked at; `None` where `data` is no
/// longer than both, and is looked at whole.
fn xml_windows(data: &[u8]) -> Option<(String, String)> {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    if data.len() <= 2 * XML_WINDOW {
        return None;
    }
    let tail = data.len() - XML_WINDOW;
    Some(match utf16(data) {
        Some((little, mark)) => {
            // The tail from a unit's first byte, as the head's are counted.
            let tail = tail + (tail - mark) % 2;
            (
                utf16_text(&data[mark..XML_WINDOW], little),
                utf16_text(&data[tail..], little),
            )
        }
        None => (
            String::from_utf8_lossy(&data[..XML_WINDOW]).into_owned(),
            String::from_utf8_lossy(&data[tail..]).into_owned(),
        ),
    })
}

/// The name of the first element of `head`, past whitespace, processing
/// instructions, comments and a document type; `None` where `head` opens
/// with anything else, or ends first.
fn root(head: &[u8]) -> Option<&[u8]> {
    let name = head[fluree_doc_text::prolog_end(head)?..].strip_prefix(b"<")?;
    let len = name
        .iter()
        .take_while(|&&b| !b.is_ascii_whitespace() && !matches!(b, b'>' | b'/'))
        .count();
    (len > 0 && len < name.len()).then(|| &name[..len])
}

/// The namespace the root element `name` of `head` is in, where the root
/// declares it itself: `xmlns:p="…"` for a name `p:…`, `xmlns="…"` for one
/// with no prefix. `None` where it declares none, or its start tag is not
/// closed within `head`.
fn namespace<'a>(head: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let prefix = name.iter().position(|&b| b == b':').map(|at| &name[..at]);
    let start = fluree_doc_text::prolog_end(head)? + 1 + name.len();
    let mut rest = &head[start..];
    loop {
        rest = rest.trim_ascii_start();
        let len = rest
            .iter()
            .take_while(|&&b| !b.is_ascii_whitespace() && !matches!(b, b'=' | b'>' | b'/'))
            .count();
        if len == 0 {
            return None;
        }
        let (attribute, after) = rest.split_at(len);
        let after = after
            .trim_ascii_start()
            .strip_prefix(b"=")?
            .trim_ascii_start();
        let (&quote, value) = after.split_first()?;
        if !matches!(quote, b'"' | b'\'') {
            return None;
        }
        let end = value.iter().position(|&b| b == quote)?;
        let declares = match (attribute.strip_prefix(b"xmlns"), prefix) {
            (Some(p), None) => p.is_empty(),
            (Some(p), Some(prefix)) => p.strip_prefix(b":") == Some(prefix),
            (None, _) => false,
        };
        if declares {
            return Some(&value[..end]);
        }
        rest = &value[end + 1..];
    }
}

/// Whether `head` is a web page's: a document type of HTML, or a root
/// element named `html`, a prefix aside (`<xhtml:html>`).
fn is_page(head: &[u8]) -> bool {
    let lower = head.to_ascii_lowercase();
    let doctype = lower.windows(14).any(|w| w == b"<!doctype html");
    let html = root(&lower).is_some_and(|name| {
        let local = name.rsplit(|&b| b == b':').next().unwrap_or(name);
        local == b"html"
    });
    doctype || html
}

/// Whether `data` is an XML document, where nothing names it so: it opens
/// with an XML declaration, past a byte-order mark and whitespace, or it is
/// one by what [`fluree_doc_text::is_xml`] says of its text (a first element
/// of XML's, closed at its end), as an SVG drawing or an RSS feed may be.
/// A file longer than twice [`XML_WINDOW`] is told by its two ends
/// ([`xml_windows`], [`fluree_doc_text::is_xml_at_ends`]), not decoded
/// whole, as no other detector reads a file whole.
fn opens_as_xml(data: &[u8]) -> bool {
    let head = text_head(data, 1024);
    let head = head.trim_ascii_start();
    if head.starts_with(b"<?xml") {
        return true;
    }
    if !head.starts_with(b"<") {
        return false;
    }
    match xml_windows(data) {
        Some((head, tail)) => fluree_doc_text::is_xml_at_ends(&head, &tail),
        None => {
            // Past a UTF-8 byte-order mark, as the windows look past it: a
            // UTF-16 text written after one is told by its first tag.
            let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
            // UTF-16 of an odd length ends on half a unit: left out, as the
            // windows leave it out, rather than decoded to a replacement
            // character. Any other one, a lone surrogate's, is kept, as the
            // windows keep it.
            let whole = match utf16(data) {
                Some((_, mark)) if (data.len() - mark) % 2 == 1 => &data[..data.len() - 1],
                _ => data,
            };
            fluree_doc_text::is_xml(&fluree_doc_text::decode(whole))
        }
    }
}

/// The reader an XML file goes to: an Office document saved as XML is
/// refused, as its tags around every run of text are no reading of it; a
/// document whose root is `html`, or whose document type is HTML's, is a
/// web page; and any other is text, its tags kept (an SVG drawing, a feed,
/// a stylesheet that writes a page among them). A `table` alone makes no
/// web page here: a database's export and an article hold one too.
fn by_xml(data: &[u8]) -> Kind {
    if office_xml(data).is_some() {
        Kind::Unsupported
    } else if is_page(&text_head(data, 1024)) {
        Kind::Html
    } else {
        Kind::Text
    }
}

/// Whether `data` opens as a web page: past a byte-order mark and
/// whitespace, a doctype or an `html` element, or markup holding one, or a
/// table, within its first kilobyte.
fn is_html(data: &[u8]) -> bool {
    let data = text_head(data, 4096);
    let data = &data[..];
    let start = data
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(data.len());
    let head = data[start..data.len().min(start + 1024)].to_ascii_lowercase();
    let has = |s: &[u8]| head.windows(s.len()).any(|w| w == s);
    head.starts_with(b"<!doctype html")
        || head.starts_with(b"<html")
        || (head.starts_with(b"<") && (has(b"<html") || has(b"<table")))
}

/// Whether `data` reads as delimited text: no NUL in the text of its first
/// 64 KiB, decoded as the CSV reader decodes it (UTF-16 is half zero bytes,
/// and no NUL), and its first lines (two at least, twenty at most) each
/// separated into the same number of fields, more than one, by the
/// delimiter the CSV reader finds.
fn is_delimited(data: &[u8]) -> bool {
    let (text, cut) = head_text(data);
    if text.contains('\0') {
        return false;
    }
    let mut lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    // The last line of a file cut at 64 KiB may be cut too.
    if cut {
        lines.pop();
    }
    lines.truncate(20);
    if lines.len() < 2 {
        return false;
    }
    let d = fluree_doc_csv::sniff(&lines.join("\n"));
    let fields = |l: &str| l.matches(d).count();
    let first = fields(lines[0]);
    first > 0 && lines.iter().all(|l| fields(l) == first)
}

/// The text of the first 64 KiB of `data`, decoded as the CSV reader
/// decodes the whole, and whether that is short of all of it. A UTF-8
/// character the cut splits is left out, so that the head of a UTF-8 file
/// is read as UTF-8, as the file is.
fn head_text(data: &[u8]) -> (String, bool) {
    let head = fluree_doc_model::charset::head(data, 64 << 10);
    (fluree_doc_csv::decode(head), head.len() < data.len())
}

/// The reader a file goes to, by its content first, by what the caller
/// declares of it ([`Hint`]: its extension, else its media type) only
/// where the content cannot tell.
///
/// A file's signature first ([`by_signature`]): a PDF named `.doc`, a
/// screenshot named `.csv` or a workbook named `.csv` is what it holds, and
/// its name is a mistake. Then text formats by their content: a transcript,
/// a web archive and an email, since `.vtt` has no registered type on most
/// systems, a saved page is an `.mht` that opens as a message does, and a
/// saved message is `.eml`, `.mht`, `.txt` or nothing at all, so each
/// arrives renamed as often as not; a PDF by a header further in, within
/// the first kilobyte, with a line of binary bytes after it or an
/// end-of-file marker (beside a NUL, for a file named as a table), unless
/// the file is named as text or reads as a web page or a table; and, for a
/// file named as an Office 97-2003 one, as a web archive or as nothing, a
/// web page (what some tools save as `.mht`) or delimited text (what
/// spreadsheet exports named `.xls` are), an Office document saved as XML
/// being neither. An XML file whose name says nothing of it (none, or an
/// extension no reader takes, `.svg`, `.rss`), with an XML declaration or XML
/// by its content ([`opens_as_xml`]), or typed as XML under such a name, is
/// text unless it is a web page or such a document; an `.xml` file, XML with
/// no name and a media asset are left to records ([`crate::route`]). Then the
/// formats a name names, each to its own reader, which says what is wrong
/// with a file that is not what its name says: never to the PDF reader,
/// whose `parse: Invalid` would read as a corrupt PDF. A format no reader
/// reads yet, by its extension or as a compound file that is not a message,
/// is [`Kind::Unsupported`] ([`refusal`] says why); anything else is read
/// as a PDF, whose header may come anywhere in its first kilobyte.
pub fn detect(data: &[u8], hint: &Hint) -> Kind {
    if let Some(k) = by_signature(data) {
        return k;
    }
    let mut kind = hint.declared();
    // An XHTML media type says a page is written in XML, as XML's own types
    // say a file is: it makes no page of a media asset, a record or an
    // Office document saved as XML, which the name or the content says the
    // file is. Those are told as they are with no type.
    if kind == Some(Kind::Html)
        && hint.typed_as(&["application/xhtml+xml"])
        && (hint.names_a_record()
            || hint.names_an_asset()
            || crate::holds_an_asset(data)
            || office_xml(data).is_some())
    {
        kind = None;
    }
    if fluree_doc_transcript::Format::sniff(data).is_some() || kind == Some(Kind::Transcript) {
        return Kind::Transcript;
    }
    if fluree_doc_email::mhtml::is_mhtml(data) {
        return Kind::Mhtml;
    }
    if fluree_doc_email::Format::sniff(data).is_some() || kind == Some(Kind::Email) {
        return Kind::Email;
    }
    // A PDF whose header comes a few bytes in (a mail gateway's or a
    // download's prefix) has no signature, but the PDF reader finds the
    // header within the first kilobyte, so it is one whatever its name, when
    // it holds what a PDF does past its header ([`is_pdf`]): except a text
    // format's, and text that reads as a table or a page, which may well
    // quote `%PDF-`; a file named as a table needs more than the end-of-file
    // marker, since a one-column list of signatures is not delimited.
    if is_pdf(data, kind == Some(Kind::Csv))
        && !matches!(kind, Some(Kind::Markdown | Kind::Html))
        && !is_html(data)
        && !is_delimited(data)
    {
        return Kind::Pdf;
    }
    // Before a table is looked for: an XML file's lines may well hold the
    // same number of commas. Not an `.xml` file, nor XML with no name to
    // say what it is (standard input), nor a media asset: those are
    // records' ([`crate::route`]), which a reading plan reads, and which
    // `fdoc convert` gives the PDF reader first, as it did before it read
    // records, where no plan is given.
    let records = hint.names_a_record()
        || hint.names_an_asset()
        || (hint.is_unnamed() && hint.media_type.is_none())
        || crate::holds_an_asset(data);
    if !records && (hint.is_xml() || (kind.is_none() && opens_as_xml(data))) {
        return by_xml(data);
    }
    // A web page and delimited text are told by their content where the name
    // is one such files are given (an Office 97-2003 one, as spreadsheet
    // exports are, or a web archive's), or says nothing (stdin, a file with
    // no extension): read as what it is named, or as a PDF, either would
    // fail as a corrupt one.
    let misnamed = matches!(
        kind,
        None | Some(Kind::Xls | Kind::Doc | Kind::Ppt | Kind::Mhtml)
    );
    if misnamed && !data.starts_with(&COMPOUND_MAGIC) {
        if let Some(k) = by_content(data, true) {
            return k;
        }
    }
    match kind {
        Some(Kind::Pdf | Kind::Unsupported) | None => {}
        Some(k) => return k,
    }
    match kind {
        _ if is_pdf(data, false) => Kind::Pdf,
        Some(Kind::Unsupported) => Kind::Unsupported,
        _ if data.starts_with(&COMPOUND_MAGIC) => Kind::Unsupported,
        _ => Kind::Pdf,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input_kind(path: &Path, data: &[u8]) -> Kind {
        detect(data, &Hint::named(path))
    }

    fn unsupported(path: Option<&Path>, data: &[u8]) -> Option<String> {
        refusal(
            data,
            &Hint {
                name: path,
                media_type: None,
            },
        )
    }

    #[test]
    fn a_format_with_no_reader_is_refused_by_name_not_read_as_a_pdf() {
        let compound = [&COMPOUND_MAGIC[..], &[0u8; 504]].concat();
        let zip = b"PK\x03\x04 an Apple package".to_vec();
        for (name, data) in [
            ("letter.wpd", &compound),
            ("Letter.PAGES", &compound),
            ("slides.key", &zip),
            ("notes.numbers", &zip),
        ] {
            let path = Path::new(name);
            assert_eq!(input_kind(path, data), Kind::Unsupported, "{name}");
            let why = unsupported(Some(path), data).unwrap();
            let ext = path.extension().unwrap().to_str().unwrap().to_lowercase();
            assert!(
                why.starts_with(&format!("unsupported format (.{ext}, ")),
                "{why}"
            );
        }
        // Discovery lists them, so a batch counts them.
        assert_eq!(Kind::by_name(Path::new("a.wpd")), Some(Kind::Unsupported));
        // A compound file by its content alone, renamed or from stdin.
        assert_eq!(input_kind(Path::new("scan"), &compound), Kind::Unsupported);
        assert!(unsupported(None, &compound)
            .unwrap()
            .contains("compound file"));
        // Content that is a PDF or an image is read as one, whatever its name.
        let pdf = b"%PDF-1.4\n%junk".to_vec();
        assert_eq!(input_kind(Path::new("x.pages"), &pdf), Kind::Pdf);
        assert_eq!(input_kind(Path::new("x.dat"), &pdf), Kind::Pdf);
        assert_eq!(unsupported(None, &pdf), None);
        let png = b"\x89PNG\r\n\x1a\n....".to_vec();
        assert_eq!(input_kind(Path::new("x.wpd"), &png), Kind::Image);
        // Anything else still goes to the PDF reader, as before.
        assert_eq!(input_kind(Path::new("x.bin"), b"junk"), Kind::Pdf);
    }

    #[test]
    fn content_with_a_signature_is_read_as_what_it_is_whatever_its_name() {
        use std::io::Write;
        let pdf = b"%PDF-1.7\n1 0 obj\n<< >>\nendobj\n".to_vec();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        z.start_file("_rels/.rels", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(
            b"<Relationships><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/\
              officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
              </Relationships>",
        )
        .unwrap();
        z.finish().unwrap();
        let xlsx = buf.into_inner();
        for (name, data, kind) in [
            ("scan.doc", &pdf, Kind::Pdf),
            ("report.xls", &pdf, Kind::Pdf),
            ("report.ppt", &pdf, Kind::Pdf),
            ("report.rtf", &pdf, Kind::Pdf),
            ("report.csv", &pdf, Kind::Pdf),
            ("report.docx", &pdf, Kind::Pdf),
            ("report.odt", &pdf, Kind::Pdf),
            ("report.xps", &pdf, Kind::Pdf),
            ("report.md", &pdf, Kind::Pdf),
            ("shot.doc", &png, Kind::Image),
            (
                "shot.png",
                &b"GIF89a\x01\0\x01\0\0\0\0;".to_vec(),
                Kind::Image,
            ),
            (
                "shot.doc",
                &b"RIFF\x1a\0\0\0WEBPVP8L\x0d\0\0\0".to_vec(),
                Kind::Image,
            ),
            ("shot.csv", &png, Kind::Image),
            ("shot.key", &png, Kind::Image),
            ("book.csv", &xlsx, Kind::Xlsx),
            ("book.doc", &xlsx, Kind::Xlsx),
            ("-", &pdf, Kind::Pdf),
            ("-", &png, Kind::Image),
        ] {
            assert_eq!(input_kind(Path::new(name), data), kind, "{name}");
        }
        // A PDF a few bytes in, as a gateway's prefix leaves it, is one
        // whatever its name, by the binary line after its header or by its
        // end-of-file marker, but for text that may quote a header.
        let prefix = &b"\r\n\r\n\0\x01junk"[..];
        let binary = [
            prefix,
            b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n1 0 obj\n<< >>\nendobj\n",
        ]
        .concat();
        let ended = [prefix, &pdf, b"trailer\n<< >>\n%%EOF\n"].concat();
        for late in [&binary, &ended] {
            for name in ["scan.doc", "report.csv", "report.xls", "report.docx", "-"] {
                assert_eq!(input_kind(Path::new(name), late), Kind::Pdf, "{name}");
            }
        }
        // Delimited text from stdin, or a file named as nothing, is a table.
        for name in ["-", "export"] {
            assert_eq!(
                input_kind(Path::new(name), b"Customer;Amount\nAlex;12,50\nSam;7\n"),
                Kind::Csv,
                "{name}"
            );
        }
        let quoting = b"Header,Note\nfile 1,starts with %PDF-1.7\nfile 2,ok\n";
        assert_eq!(input_kind(Path::new("list.csv"), quoting), Kind::Csv);
        // A header alone is no PDF: a list of signatures, one column, one
        // a line, is the table it is named as.
        // Nor is a list whose first cell opens as a bitmap does.
        let makes = b"BMW,Audi,Citroen\n1,2,3\n4,5,6\n";
        assert_eq!(input_kind(Path::new("export"), makes), Kind::Csv);
        let signatures = b"Signature\n%PDF-1.7\n%PNG\nGIF89a\n";
        assert_eq!(input_kind(Path::new("magic.csv"), signatures), Kind::Csv);
        // Nor with the end-of-file marker listed too, in one column, or in
        // two whose quoted commas hide the delimiter: named as a table, the
        // marker counts only beside a byte no text holds.
        for (name, list) in [
            ("one.csv", &b"marker\n%PDF-1.7\n%%EOF\nstartxref\n"[..]),
            ("magic.tsv", b"Signature\n%PDF-\nPK\nGIF89a\n%%EOF\n"),
            (
                "two.csv",
                b"Signature,Note\n%PDF-,\"opens, a PDF\"\n%%EOF,\"ends, it\"\n",
            ),
        ] {
            assert_eq!(input_kind(Path::new(name), list), Kind::Csv, "{name}");
        }
        // The same list named as nothing in particular is still taken for
        // the PDF its marker says.
        assert_eq!(
            input_kind(Path::new("-"), b"marker\n%PDF-1.7\n%%EOF\n"),
            Kind::Pdf
        );
        let late = ended;
        let page = b"<html><body><p>A PDF opens with %PDF-1.7.</p></body></html>";
        assert_eq!(input_kind(Path::new("page.doc"), page), Kind::Html);
        assert_eq!(input_kind(Path::new("notes.md"), &late), Kind::Markdown);
        // RTF by its opening, whatever its name.
        assert_eq!(
            input_kind(Path::new("memo.csv"), b"{\\rtf1\\ansi Hello}"),
            Kind::Rtf
        );
    }

    #[test]
    fn a_file_named_as_an_office_97_one_is_read_as_what_it_holds() {
        use std::io::Write;
        let package = |main: &str| {
            let mut buf = std::io::Cursor::new(Vec::new());
            let mut z = zip::ZipWriter::new(&mut buf);
            z.start_file("_rels/.rels", zip::write::SimpleFileOptions::default())
                .unwrap();
            write!(
                z,
                "<Relationships><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/\
                 officeDocument/2006/relationships/officeDocument\" Target=\"{main}\"/></Relationships>"
            )
            .unwrap();
            z.finish().unwrap();
            buf.into_inner()
        };
        let html = b"\xEF\xBB\xBF\n<html><body><table><tr><td>a</td></tr></table></body></html>";
        for (name, data, kind) in [
            ("export.xls", &html[..], Kind::Html),
            (
                "webpage.doc",
                b"<!DOCTYPE html><p>Saved as doc</p>",
                Kind::Html,
            ),
            ("tab.xls", b"col1\tcol2\n1\t2\n", Kind::Csv),
            ("semi.xls", b"a;b;c\r\n1;2;3\r\n", Kind::Csv),
            ("renamed.doc", &package("word/document.xml")[..], Kind::Docx),
            (
                "renamed.ppt",
                &package("ppt/presentation.xml")[..],
                Kind::Pptx,
            ),
            ("renamed.xls", &package("xl/workbook.xml")[..], Kind::Xlsx),
            // Named as nothing, as stdin is: a package and a web page by
            // their content, but plain text is no table for it.
            ("stdin", &package("word/document.xml")[..], Kind::Docx),
            ("stdin", b"<html><p>Hi</p></html>", Kind::Html),
        ] {
            assert_eq!(input_kind(Path::new(name), data), kind, "{name}");
        }
        // What none of them is still goes to the reader its name says,
        // which says what it is not, never to the PDF reader.
        for (name, kind) in [
            ("notes.xls", Kind::Xls),
            ("notes.doc", Kind::Doc),
            ("notes.ppt", Kind::Ppt),
            ("notes.docx", Kind::Docx),
            ("notes.xps", Kind::Xps),
            ("photo.png", Kind::Image),
        ] {
            assert_eq!(
                input_kind(Path::new(name), b"just some words"),
                kind,
                "{name}"
            );
        }
        assert_eq!(input_kind(Path::new("one.xls"), b"a\tb\n"), Kind::Xls);
        assert_eq!(
            input_kind(Path::new("ragged.xls"), b"a\tb\nc d e\n"),
            Kind::Xls
        );
        // Named as nothing, delimited text is a table too: read as a PDF,
        // it failed as a corrupt one.
        assert_eq!(input_kind(Path::new("stdin"), b"a\tb\n1\t2\n"), Kind::Csv);
    }

    #[test]
    fn an_excel_2003_xml_workbook_is_refused_by_name_not_read_as_a_page() {
        // Its `<Table>` read as a web page's table ran its cells together.
        let xml = b"<?xml version=\"1.0\"?>\n<?mso-application progid=\"Excel.Sheet\"?>\n\
            <Workbook xmlns=\"urn:schemas-microsoft-com:office:spreadsheet\" \
            xmlns:ss=\"urn:schemas-microsoft-com:office:spreadsheet\">\
            <Worksheet ss:Name=\"S\"><Table><Row><Cell><Data ss:Type=\"String\">Name</Data></Cell>\
            </Row></Table></Worksheet></Workbook>";
        for name in ["export.xls", "export.xml", "-"] {
            let path = Path::new(name);
            assert_eq!(input_kind(path, xml), Kind::Unsupported, "{name}");
            let why = unsupported(Some(path), xml).unwrap();
            assert!(why.contains("Excel 2003 XML"), "{why}");
        }
        // Without the instruction, by its root's namespace.
        let bare =
            b"<Workbook xmlns=\"urn:schemas-microsoft-com:office:spreadsheet\"><Table/></Workbook>";
        assert_eq!(input_kind(Path::new("a.xls"), bare), Kind::Unsupported);
        // Under a prefix, as another writer has it.
        let prefixed = b"<?xml version=\"1.0\" encoding=\"iso-8859-1\"?>\n\
            <ss:Workbook xmlns:ss=\"urn:schemas-microsoft-com:office:spreadsheet\"\n\
            xmlns:o=\"urn:schemas-microsoft-com:office:office\">\n\
            <ss:Worksheet ss:Name=\"Id\"><ss:Table><ss:Row><ss:Cell>\
            <ss:Data ss:Type=\"String\">Id</ss:Data></ss:Cell></ss:Row></ss:Table>\
            </ss:Worksheet></ss:Workbook>";
        for name in ["a.xls", "a.xml", "-"] {
            assert_eq!(
                input_kind(Path::new(name), prefixed),
                Kind::Unsupported,
                "{name}"
            );
        }
        // Not a root of that name in another namespace, in another case, or
        // beside Excel's namespace declared for another prefix, nor one
        // whose comments name it.
        for xml in [
            "<Workbook xmlns=\"urn:example:books\">\
             <!-- urn:schemas-microsoft-com:office:spreadsheet --><Book/></Workbook>",
            "<workbook xmlns=\"urn:schemas-microsoft-com:office:spreadsheet\"><Book/></workbook>",
            "<Workbook xmlns:ss=\"urn:schemas-microsoft-com:office:spreadsheet\"><Book/></Workbook>",
        ] {
            assert_eq!(input_kind(Path::new("a.cfg"), xml.as_bytes()), Kind::Text, "{xml}");
        }
        // Excel's HTML export, which names Excel's namespaces too, is a page.
        let html = b"<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><body>\
            <table><tr><td>1</td></tr></table></body></html>";
        assert_eq!(input_kind(Path::new("a.xls"), html), Kind::Html);
    }

    #[test]
    fn an_office_document_saved_as_xml_is_refused_by_name_not_read_as_its_markup() {
        let opened = |rest: &str| format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{rest}");
        for (xml, what) in [
            (
                "<?mso-application progid=\"Word.Document\"?><w:wordDocument xmlns:w=\"x\">",
                "a Word document saved as XML): no reader for it yet; save it as .docx",
            ),
            (
                "<w:wordDocument xmlns:w=\"http://schemas.microsoft.com/office/word/2003/wordml\">",
                "a Word document",
            ),
            (
                "<?mso-application progid=\"PowerPoint.Show\"?><pkg:package xmlns:pkg=\"x\">",
                "a PowerPoint presentation",
            ),
            (
                "<pkg:package xmlns:pkg=\"http://schemas.microsoft.com/office/2006/xmlPackage\">",
                "an Office document",
            ),
            (
                "<office:document xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" \
                 office:version=\"1.2\">",
                "an OpenDocument file",
            ),
            (
                "<office:document\n  xmlns:office='urn:oasis:names:tc:opendocument:xmlns:office:1.0'>",
                "an OpenDocument file",
            ),
        ] {
            let xml = opened(xml);
            for name in ["a.xml", "a.doc", "-"] {
                let path = Path::new(name);
                assert_eq!(input_kind(path, xml.as_bytes()), Kind::Unsupported, "{xml}");
                let why = unsupported(Some(path), xml.as_bytes()).unwrap();
                assert!(why.contains(what), "{why}");
            }
        }
        // Without the instruction, Word's root by its name and the namespace
        // it declares for it, whatever the prefix, with no declaration
        // before it; not a root of that name in another namespace, or in
        // another case, nor one beside a declaration of the namespace that
        // is not its own.
        const WORDML: &str = "http://schemas.microsoft.com/office/word/2003/wordml";
        for root in [
            format!("<ns0:wordDocument xmlns:ns0=\"{WORDML}\"><ns0:body/></ns0:wordDocument>"),
            format!("<wordDocument\n  xmlns='{WORDML}'><body/></wordDocument>"),
            format!("<w:wordDocument xmlns:o=\"o\" xmlns:w = \"{WORDML}\"/>"),
        ] {
            for name in ["a.xml", "a.doc", "-"] {
                let kind = input_kind(Path::new(name), root.as_bytes());
                assert_eq!(kind, Kind::Unsupported, "{name}: {root}");
            }
        }
        for root in [
            "<w:wordDocument xmlns:w=\"x\"><w:body/></w:wordDocument>".to_string(),
            format!("<w:worddocument xmlns:w=\"{WORDML}\"><w:body/></w:worddocument>"),
            format!(
                "<w:wordDocument xmlns:x=\"{WORDML}\" xmlns:w=\"y\"><w:body/></w:wordDocument>"
            ),
            format!("<wordDocument xmlns:w=\"{WORDML}\"><body/></wordDocument>"),
        ] {
            assert_eq!(
                input_kind(Path::new("a.cfg"), root.as_bytes()),
                Kind::Text,
                "{root}"
            );
        }
        // A flat package's and a flat OpenDocument file's root likewise, by
        // its local name in its namespace: under any prefix, or none, but
        // not in a namespace of another's, which is a record's or text.
        const FLAT_OPC: &str = "http://schemas.microsoft.com/office/2006/xmlPackage";
        const ODF: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
        for (root, what) in [
            (
                format!("<p0:package xmlns:p0=\"{FLAT_OPC}\"><p0:part/></p0:package>"),
                "an Office document",
            ),
            (
                format!("<package xmlns=\"{FLAT_OPC}\"><part/></package>"),
                "an Office document",
            ),
            (
                format!("<o:document xmlns:o=\"{ODF}\"><o:body/></o:document>"),
                "an OpenDocument file",
            ),
            (
                format!("<document xmlns='{ODF}'><body/></document>"),
                "an OpenDocument file",
            ),
        ] {
            for name in ["a.xml", "a.cfg", "-"] {
                let path = Path::new(name);
                assert_eq!(
                    input_kind(path, root.as_bytes()),
                    Kind::Unsupported,
                    "{name}: {root}"
                );
                let why = unsupported(Some(path), root.as_bytes()).unwrap();
                assert!(why.contains(what), "{why}");
            }
        }
        for root in [
            "<pkg:package xmlns:pkg=\"urn:acme\"><pkg:item/></pkg:package>".to_string(),
            "<office:document xmlns:office=\"urn:acme\"><office:body/></office:document>".into(),
            format!("<pkg:package xmlns:p=\"{FLAT_OPC}\"><pkg:item/></pkg:package>"),
            format!("<o:document-content xmlns:o=\"{ODF}\"><o:body/></o:document-content>"),
        ] {
            let data = opened(&root);
            assert_eq!(
                input_kind(Path::new("a.cfg"), data.as_bytes()),
                Kind::Text,
                "{root}"
            );
            assert_eq!(unsupported(None, data.as_bytes()), None, "{root}");
            // Named `.xml`, a record's, which a reading plan reads.
            let hint = Hint::named("a.xml");
            let kind = detect(data.as_bytes(), &hint);
            assert_eq!(kind, Kind::Pdf, "{root}");
            if root.contains("urn:acme") {
                let routed = crate::route(data.as_bytes(), &hint, kind, true);
                assert_eq!(routed, crate::Route::Record, "{root}");
            }
        }
        // Word's namespace among many on its root, past the first kilobyte
        // or the eighth, past a value that holds a `>`; not past the bound,
        // where the tag is not read to its end.
        let declared_after = |len: usize| {
            let filler: String = (0..)
                .map(|i| format!(" xmlns:n{i}=\"urn:n{i}\""))
                .scan(0, |total, ns| {
                    *total += ns.len();
                    (*total - ns.len() < len).then_some(ns)
                })
                .collect();
            format!(
                "<w:wordDocument a=\"x>y\"{filler} xmlns:w=\"{WORDML}\">\
                 <w:body/></w:wordDocument>"
            )
        };
        for (len, kind) in [
            (1024, Kind::Unsupported),
            (8 * 1024, Kind::Unsupported),
            (64 * 1024, Kind::Text),
        ] {
            let root = declared_after(len);
            let at = root.find("xmlns:w=").unwrap();
            assert!(at > len, "{at}");
            // Typed as XML: past the bound, its first element is not read
            // to its end, so nothing else says it is XML.
            let typed = Hint {
                name: Some(Path::new("a.cfg")),
                media_type: Some("application/xml"),
            };
            assert_eq!(detect(root.as_bytes(), &typed), kind, "{len}");
        }
        // Read to the tag's end and no further: a page's document type its
        // body cites makes no page of it.
        let in_body = format!(
            "<w:wordDocument a=\"x>y\" xmlns:w=\"{WORDML}\">\
             <!-- <!DOCTYPE html> --></w:wordDocument>"
        );
        assert_eq!(
            input_kind(Path::new("a.xml"), in_body.as_bytes()),
            Kind::Unsupported
        );
        // Nor one its prolog cites in a comment, in UTF-8 or UTF-16.
        let cited = "<?xml version=\"1.0\"?>\n\
            <!-- Excel opens <?mso-application progid=\"Excel.Sheet\"?> files -->\n\
            <config><opt>A</opt></config>\n";
        let own = cited
            .replace("<!-- Excel opens ", "")
            .replace(" files -->", "");
        let utf16 = |s: &str| -> Vec<u8> {
            let units = s.encode_utf16().flat_map(u16::to_le_bytes);
            [0xFF, 0xFE].into_iter().chain(units).collect()
        };
        // Nor an instruction of another name that opens with its own.
        let other = own.replace("mso-application", "mso-applications");
        for (xml, kind) in [
            (other.as_bytes().to_vec(), Kind::Text),
            (cited.as_bytes().to_vec(), Kind::Text),
            (utf16(cited), Kind::Text),
            (own.as_bytes().to_vec(), Kind::Unsupported),
            (utf16(&own), Kind::Unsupported),
        ] {
            assert_eq!(input_kind(Path::new("a.cfg"), &xml), kind, "{xml:?}");
        }

        // By its name too, whatever it opens with.
        for name in ["a.fodt", "a.fods", "a.FODP"] {
            let why = unsupported(Some(Path::new(name)), b"<a/>").unwrap();
            assert!(why.contains("flat XML"), "{why}");
            assert_eq!(input_kind(Path::new(name), b"<a/>"), Kind::Unsupported);
        }
        // Its instruction in either quotes.
        let quoted = opened("<?mso-application progid='Word.Document'?><w:document/>");
        assert_eq!(
            input_kind(Path::new("a.xml"), quoted.as_bytes()),
            Kind::Unsupported
        );
        // A page Word saved holds its settings in a `<w:WordDocument>`, and a
        // page may name Word's program: each is the page it is, whatever
        // its name, and none is refused.
        let word_page = "<html xmlns:w='urn:schemas-microsoft-com:office:word'><head><title>Report\
            </title><!--[if gte mso 9]><xml><w:WordDocument><w:View>Print</w:View>\
            </w:WordDocument></xml><![endif]--></head><body><h1>Sales</h1></body></html>";
        let object = "<!DOCTYPE html><p>A sheet:</p>\
            <object classid='clsid:x' progid=\"Word.Document\"></object>";
        let sheet = object.replace("Word.Document", "Excel.Sheet");
        for page in [word_page, object, &sheet] {
            for name in ["export.doc", "export.xml", "export", "-"] {
                let path = Path::new(name);
                assert_eq!(
                    input_kind(path, page.as_bytes()),
                    Kind::Html,
                    "{name}: {page}"
                );
                assert_eq!(unsupported(Some(path), page.as_bytes()), None, "{name}");
            }
        }
        // Nor is the settings block taken out of such a page: Word's root
        // is `w:wordDocument`, in that case.
        let settings = opened("<xml><w:WordDocument><w:View>Print</w:View></w:WordDocument></xml>");
        assert_eq!(
            input_kind(Path::new("a.cfg"), settings.as_bytes()),
            Kind::Text
        );
        // A part of an OpenDocument file taken out of it is XML.
        let part = opened("<office:document-content xmlns:office=\"x\">");
        assert_eq!(input_kind(Path::new("a.cfg"), part.as_bytes()), Kind::Text);
        // What a document holds below its root, or in a comment, is no root:
        // a fragment of a page naming Excel's program, a configuration that
        // cites it, a stylesheet that writes WordML or SpreadsheetML.
        let fragment = "<p>A sheet:</p>\n<object classid=\"clsid:x\" progid=\"Excel.Sheet\">\
            </object>\n<p>More text here.</p>\n";
        let cited = opened(
            "<config>\n<opt>A</opt>\n<!-- progid=\"Excel.Sheet\", as \
             <?mso-application progid=\"Word.Document\"?> opens Word -->\n</config>\n",
        );
        let stylesheet = |output: &str| {
            opened(&format!(
                "<xsl:stylesheet version=\"1.0\" \
                 xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\">\n\
                 <xsl:template match=\"/\">{output}</xsl:template>\n</xsl:stylesheet>\n"
            ))
        };
        let word = stylesheet("<w:wordDocument xmlns:w=\"x\"><w:body/></w:wordDocument>");
        let sheet = stylesheet(
            "<Workbook xmlns=\"urn:schemas-microsoft-com:office:spreadsheet\"><Table/></Workbook>",
        );
        let package = stylesheet("<pkg:package xmlns:pkg=\"x\"/>");
        let flat = stylesheet("<office:document xmlns:office=\"x\"/>");
        // Each is read as its name says, as it was before: XML as text, a
        // name of Office's by its reader, which says what it is not, the
        // fragment, no XML document, by the PDF reader where no name claims
        // it (named as nothing, or `.xsl`), as any text is, and XML named
        // `.xml` or given on stdin where records go ([`crate::route`]).
        use Kind::{Doc, Html, Pdf, Text, Xls};
        let names = ["a.xml", "a.xsl", "a.doc", "a.xls", "a", "-"];
        for (xml, kinds) in [
            (fragment.to_string(), [Pdf, Pdf, Doc, Xls, Pdf, Pdf]),
            (cited, [Pdf, Text, Doc, Xls, Text, Pdf]),
            (word, [Pdf, Text, Doc, Xls, Text, Pdf]),
            // Its `<Table>` makes a page of a file named as Office's, and of
            // one a record's name or none leaves to its content.
            (sheet, [Html, Text, Html, Html, Text, Html]),
            (package, [Pdf, Text, Doc, Xls, Text, Pdf]),
            (flat, [Pdf, Text, Doc, Xls, Text, Pdf]),
        ] {
            for (name, kind) in names.into_iter().zip(kinds) {
                let path = Path::new(name);
                assert_eq!(input_kind(path, xml.as_bytes()), kind, "{name}: {xml}");
                assert_eq!(
                    unsupported(Some(path), xml.as_bytes()),
                    None,
                    "{name}: {xml}"
                );
            }
        }
    }

    #[test]
    fn an_xml_file_is_text_not_a_corrupt_pdf() {
        let xml = b"<?xml version=\"1.0\"?>\n<table><row>a,b</row>\n<row>c,d</row></table>";
        let bare = b"<note><to>Ann</to></note>";
        let typed = |data, name, media_type| {
            detect(
                data,
                &Hint {
                    name: Some(Path::new(name)),
                    media_type: Some(media_type),
                },
            )
        };
        for name in ["a", "a.cfg", "A.XSD"] {
            assert_eq!(input_kind(Path::new(name), xml), Kind::Text, "{name}");
        }
        assert_eq!(input_kind(Path::new("a"), bare), Kind::Text);
        // Named `.xml`, `.json` or `.axf`, with no name (standard input), or
        // a media asset by its root whatever its name: a record's, sent
        // where `convert` sends records ([`crate::route`]).
        let record = b"<?xml version=\"1.0\"?>\n<note><to>Ann</to></note>";
        let asset = b"<?xml version=\"1.0\"?><AXFRoot><MAObject/></AXFRoot>";
        for (name, data) in [
            ("a.xml", &record[..]),
            ("A.XML", record),
            ("a.json", record),
            ("a.axf", record),
            ("-", record),
            ("a.xml", bare),
            ("asset", asset),
            ("asset.cfg", asset),
        ] {
            assert_eq!(input_kind(Path::new(name), data), Kind::Pdf, "{name}");
        }
        assert_eq!(detect(record, &Hint::default()), Kind::Pdf);
        assert_eq!(typed(bare, "upload", "text/xml; charset=utf-8"), Kind::Text);
        // A name that names a reader wins over the type.
        assert_eq!(typed(xml, "a.csv", "application/xml"), Kind::Csv);
        let page = b"<?xml version=\"1.0\"?><!DOCTYPE html><html><body>x</body></html>";
        for name in ["a", "a.xml", "-"] {
            assert_eq!(input_kind(Path::new(name), page), Kind::Html, "{name}");
        }
        assert_eq!(input_kind(Path::new("a.xml"), b"%PDF-1.4\n"), Kind::Pdf);
        // A page by its root, not by a name that starts as `html` does, nor
        // by one set in a feed's entry.
        for (xml, kind) in [
            (
                "<config><htmlOptions a='1'/><html5>yes</html5></config>",
                Kind::Text,
            ),
            (
                "<feed><entry><content type='xhtml'><html><body><p>In feed</p></body></html>\
                 </content></entry></feed>",
                Kind::Text,
            ),
            (
                "<xhtml:html xmlns:xhtml='x'><p>a</p></xhtml:html>",
                Kind::Html,
            ),
            (
                "<!-- saved --><!DOCTYPE r [<!ENTITY a 'b'>]><html><p>a</p></html>",
                Kind::Html,
            ),
        ] {
            let declared = format!("<?xml version='1.0'?>{xml}");
            for name in ["a", "a.cfg"] {
                assert_eq!(
                    input_kind(Path::new(name), declared.as_bytes()),
                    kind,
                    "{xml}"
                );
            }
        }
        // An SVG drawing and a feed are XML, with their declaration or
        // without, by their first element.
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><text>Hi</text></svg>";
        let rss = "<rss version=\"2.0\">\n<channel>\n<title>News</title>\n</channel>\n</rss>\n";
        for xml in [svg, rss] {
            for name in ["a.svg", "a.rss", "a"] {
                let declared = format!("<?xml version=\"1.0\"?>{xml}");
                for data in [xml, &declared] {
                    assert_eq!(input_kind(Path::new(name), data.as_bytes()), Kind::Text);
                }
            }
        }
        // Markup that is no XML document is not taken for one.
        assert_eq!(input_kind(Path::new("-"), b"<p>Hi</p>"), Kind::Pdf);
    }

    #[test]
    fn an_xml_media_type_does_not_make_text_of_a_record_an_asset_or_a_page() {
        // An XML type says the file is XML, not that it is text: what a
        // name or the content says of XML still holds with it.
        let typed = |name: Option<&'static str>, media_type, data: &[u8]| {
            let hint = Hint {
                name: name.map(Path::new),
                media_type: Some(media_type),
            };
            detect(data, &hint)
        };
        let asset = b"<?xml version=\"1.0\"?><AXFRoot><MAObject/></AXFRoot>";
        let record = b"<?xml version=\"1.0\"?>\n<note><to>Ann</to></note>";
        let word = b"<?xml version=\"1.0\"?>\n<?mso-application progid=\"Word.Document\"?>\n\
            <w:wordDocument xmlns:w=\"http://schemas.microsoft.com/office/word/2003/wordml\">\
            <w:body/></w:wordDocument>";
        let xhtml = b"<?xml version=\"1.0\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\">\
            <body><p>Text</p></body></html>";
        for media_type in ["application/xml", "text/xml; charset=utf-8"] {
            // A media asset, by its name or its root: records'.
            assert_eq!(typed(Some("clip.axf"), media_type, asset), Kind::Pdf);
            assert_eq!(typed(Some("clip.axf"), media_type, record), Kind::Pdf);
            assert_eq!(typed(None, media_type, asset), Kind::Pdf);
            // An `.xml` file: records'.
            assert_eq!(typed(Some("data.xml"), media_type, record), Kind::Pdf);
            // Word 2003's XML, named `.xml` or as nothing: refused.
            for name in [Some("report.xml"), None] {
                assert_eq!(typed(name, media_type, word), Kind::Unsupported, "{name:?}");
            }
            // XHTML: a page.
            for name in [Some("page.xml"), None] {
                assert_eq!(typed(name, media_type, xhtml), Kind::Html, "{name:?}");
            }
            // XML a name says nothing of is still text.
            assert_eq!(typed(Some("upload"), media_type, record), Kind::Text);
            assert_eq!(typed(None, media_type, record), Kind::Text);
        }
    }

    #[test]
    fn an_xhtml_media_type_does_not_make_a_page_of_a_record_an_asset_or_office_xml() {
        // Like XML's types, XHTML's says what the file is written in: what
        // a name or the content says of it still holds.
        let typed = |name: Option<&'static str>, data: &[u8]| {
            let hint = Hint {
                name: name.map(Path::new),
                media_type: Some("application/xhtml+xml; charset=utf-8"),
            };
            detect(data, &hint)
        };
        let asset = b"<?xml version=\"1.0\"?><AXFRoot><MAObject/></AXFRoot>";
        let record = b"<?xml version=\"1.0\"?>\n<note><to>Ann</to></note>";
        let word = b"<?xml version=\"1.0\"?>\n<?mso-application progid=\"Word.Document\"?>\n\
            <w:wordDocument xmlns:w=\"http://schemas.microsoft.com/office/word/2003/wordml\">\
            <w:body/></w:wordDocument>";
        let xhtml = b"<?xml version=\"1.0\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\">\
            <body><p>Text</p></body></html>";
        // A media asset, by its name or its root: records'.
        assert_eq!(typed(Some("clip.axf"), asset), Kind::Pdf);
        assert_eq!(typed(Some("clip.axf"), record), Kind::Pdf);
        assert_eq!(typed(None, asset), Kind::Pdf);
        // An `.xml` file: records'.
        assert_eq!(typed(Some("data.xml"), record), Kind::Pdf);
        // Word 2003's XML, named `.xml` or as nothing: refused.
        for name in [Some("report.xml"), None] {
            assert_eq!(typed(name, word), Kind::Unsupported, "{name:?}");
        }
        // Otherwise, a page: XHTML, or what a name says nothing of.
        for name in [Some("page.xml"), Some("upload"), None] {
            assert_eq!(typed(name, xhtml), Kind::Html, "{name:?}");
        }
        assert_eq!(typed(Some("upload"), record), Kind::Html);
        assert_eq!(typed(None, b"<p>Text</p>"), Kind::Html);
    }

    #[test]
    fn a_long_xml_file_is_told_by_its_ends_not_decoded_whole() {
        let utf16 = |text: &str, little: bool, mark: bool| -> Vec<u8> {
            let units = mark
                .then_some(0xFEFF)
                .into_iter()
                .chain(text.encode_utf16());
            units
                .flat_map(|u| {
                    if little {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    }
                })
                .collect()
        };
        // Some 4 MiB of a log, its lines tags.
        let lines = |n: usize, line: &str| line.repeat(n);
        let log = |middle: &str| {
            let tags = lines(20_000, "<e><t>12:00</t><m>started</m></e>\n");
            format!("<log>\n{tags}{middle}{tags}</log>\n")
        };
        let xml = log(&lines(60_000, "<e><t>12:01</t><m>running</m></e>\n"));
        let bom = [&b"\xEF\xBB\xBF"[..], xml.as_bytes()].concat();
        let encodings = [
            xml.as_bytes().to_vec(),
            bom,
            utf16(&xml, true, true),
            utf16(&xml, false, true),
            utf16(&xml, true, false),
            utf16(&xml, false, false),
        ];
        for data in &encodings {
            assert!(data.len() > 4 * XML_WINDOW);
            // Only the two ends are decoded, each a window long at most.
            let (head, tail) = xml_windows(data).unwrap();
            assert!(head.chars().count() <= XML_WINDOW, "{}", head.len());
            assert!(tail.chars().count() <= XML_WINDOW, "{}", tail.len());
            assert!(head.starts_with("<log>"), "{head:.20}");
            assert!(
                tail.ends_with("</log>\n"),
                "{:?}",
                tail.chars().rev().take(20).collect::<String>()
            );
            assert!(opens_as_xml(data));
            assert_eq!(input_kind(Path::new("app"), data), Kind::Text);
        }
        // A tail window cut through a UTF-16 unit starts at the next one.
        let odd = [&utf16(&xml, true, true)[..], b"\0"].concat();
        let (_, tail) = xml_windows(&odd).unwrap();
        assert!(
            tail.ends_with("</log>\n"),
            "{:?}",
            tail.chars().rev().take(20).collect::<String>()
        );
        // What lies between the ends is not looked at: lines of words, or
        // the root closed there, which the whole file would show.
        for middle in [
            lines(60_000, "Some words a line holds, and no tag.\n"),
            format!("</log>\n<log>\n{}", lines(10, "<e/>\n")),
        ] {
            let data = log(&middle);
            assert!(!fluree_doc_text::is_xml(&data));
            assert!(opens_as_xml(data.as_bytes()));
        }
        // Each end still says what it says: a log cut short, or one whose
        // first line holds its root whole, is no document.
        let cut = &xml[..xml.len() - 10];
        assert!(!opens_as_xml(cut.as_bytes()));
        let lines_of_roots = lines(100_000, "<log><e>1</e></log>\n");
        assert!(!opens_as_xml(lines_of_roots.as_bytes()));
        let words = format!("<p>{}</p>\n", lines(100_000, "Some words.\n"));
        assert!(!opens_as_xml(words.as_bytes()));
        // A file no longer than both windows is looked at whole.
        let short = log("");
        assert!(short.len() > XML_WINDOW);
        let short = &short[..2 * XML_WINDOW - 7];
        assert_eq!(xml_windows(short.as_bytes()), None);
    }

    #[test]
    fn utf_16_xml_of_an_odd_length_is_xml_however_long() {
        // A last byte that is half a unit: left out of a short file decoded
        // whole as of the tail window of a long one, and XML both ways.
        let utf16 = |text: &str, little: bool, mark: bool| -> Vec<u8> {
            mark.then_some(0xFEFF)
                .into_iter()
                .chain(text.encode_utf16())
                .flat_map(|u| {
                    if little {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    }
                })
                .collect()
        };
        let short = "<r>\n<v>a</v>\n</r>\n".to_string();
        let long = format!("<r>\n{}</r>\n", "<v>a</v>\n".repeat(20_000));
        for (little, mark) in [(true, true), (false, true), (true, false), (false, false)] {
            for xml in [&short, &long] {
                let mut data = utf16(xml, little, mark);
                data.push(0);
                assert_eq!(data.len() % 2, 1);
                let at = format!("little {little}, mark {mark}, {} bytes", data.len());
                assert!(opens_as_xml(&data), "{at}");
                assert_eq!(input_kind(Path::new("app"), &data), Kind::Text, "{at}");
            }
            // A last unit that is a lone high surrogate is no half unit: it
            // is not left out, in a short file as in a long one.
            let lone = |xml: &str| {
                let mut data = utf16(xml, little, mark);
                let unit = 0xD800u16;
                data.extend(if little {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
                assert_eq!(data.len() % 2, 0);
                data
            };
            let (short, long) = (lone(&short), lone(&long));
            let at = format!("little {little}, mark {mark}, lone surrogate");
            assert!(!opens_as_xml(&short), "{at}, short");
            assert!(!opens_as_xml(&long), "{at}, long");
            assert_eq!(
                input_kind(Path::new("app"), &short),
                input_kind(Path::new("app"), &long),
                "{at}"
            );
        }
    }

    #[test]
    fn utf_16_xml_after_a_utf8_mark_is_xml_however_long() {
        // A UTF-8 byte-order mark ahead of UTF-16 with no mark of its own,
        // told by its first tag: looked past in a short file decoded whole
        // as in a long one told by its ends.
        let short = "<r>\n<v>a</v>\n</r>\n".to_string();
        let long = format!("<r>\n{}</r>\n", "<v>a</v>\n".repeat(20_000));
        for little in [true, false] {
            for xml in [&short, &long] {
                let data: Vec<u8> = b"\xEF\xBB\xBF"
                    .iter()
                    .copied()
                    .chain(xml.encode_utf16().flat_map(|u| {
                        if little {
                            u.to_le_bytes()
                        } else {
                            u.to_be_bytes()
                        }
                    }))
                    .collect();
                let at = format!("little {little}, {} bytes", data.len());
                assert_eq!(xml_windows(&data).is_none(), xml == &short, "{at}");
                assert!(opens_as_xml(&data), "{at}");
                assert_eq!(input_kind(Path::new("app"), &data), Kind::Text, "{at}");
            }
        }
    }

    #[test]
    fn a_utf8_character_a_window_cuts_does_not_change_what_is_xml() {
        // The head window ends within `数`, the tail window starts within
        // one: the head's last line and the tail's first are cut, and are
        // the lines each end leaves out.
        let body = "<e>数据</e>\n".repeat(20_000);
        let data = (0..14)
            .flat_map(|p| (0..14).map(move |q| (p, q)))
            .map(|(p, q)| format!("<log{}>\n{body}</log>{}\n", " ".repeat(p), " ".repeat(q)))
            .find(|d| !d.is_char_boundary(XML_WINDOW) && !d.is_char_boundary(d.len() - XML_WINDOW))
            .unwrap();
        let (head, tail) = xml_windows(data.as_bytes()).unwrap();
        assert!(head.ends_with(char::REPLACEMENT_CHARACTER));
        assert!(tail.starts_with(char::REPLACEMENT_CHARACTER));
        assert!(opens_as_xml(data.as_bytes()));
        // Its words, cut as well, are as many lines of words.
        let words = format!("<notes>\n{}</notes>\n", "数据和文字。\n".repeat(20_000));
        assert!(!opens_as_xml(words.as_bytes()));
    }

    #[test]
    fn an_xml_file_in_utf_16_is_told_by_its_text() {
        let utf16 = |text: &str, little: bool, mark: bool| -> Vec<u8> {
            let mut bytes = Vec::new();
            for u in mark
                .then_some(0xFEFF)
                .into_iter()
                .chain(text.encode_utf16())
            {
                bytes.extend(if little {
                    u.to_le_bytes()
                } else {
                    u.to_be_bytes()
                });
            }
            bytes
        };
        let opened = |root: &str| format!("<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n{root}");
        let sheet = opened(
            "<?mso-application progid=\"Excel.Sheet\"?><Workbook \
             xmlns=\"urn:schemas-microsoft-com:office:spreadsheet\"><Table/></Workbook>",
        );
        let page =
            opened("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>é</p></body></html>");
        let data = opened("<r><v>Hello</v></r>");
        for (little, mark) in [(true, true), (false, true), (true, false), (false, false)] {
            let at = format!("little {little}, mark {mark}");
            for (name, xml) in [
                ("a.cfg", Kind::Text),
                ("a.xml", Kind::Pdf),
                ("-", Kind::Pdf),
            ] {
                let kind = |text: &str| input_kind(Path::new(name), &utf16(text, little, mark));
                assert_eq!(kind(&sheet), Kind::Unsupported, "{at}");
                assert_eq!(kind(&page), Kind::Html, "{at}");
                // XML named `.xml` or given on stdin goes where records do.
                assert_eq!(kind(&data), xml, "{at}");
            }
            let why = unsupported(None, &utf16(&sheet, little, mark)).unwrap();
            assert!(why.contains("Excel 2003 XML"), "{why}");
        }
    }

    #[test]
    fn the_head_of_a_utf8_table_cut_within_a_character_is_utf8() {
        // `数` is three bytes: two, then one, of them before the cut.
        for pad in [0, 1] {
            let mut data = "x".repeat(pad);
            while data.len() <= 64 << 10 {
                data.push_str("中文|测试|数据\n");
            }
            assert!(!data.is_char_boundary(64 << 10), "{pad}");
            let (text, cut) = head_text(data.as_bytes());
            assert!(cut);
            assert!(data.starts_with(&text), "{pad}");
            assert!(64 << 10 > text.len() && text.len() > (64 << 10) - 3);
            assert!(is_delimited(data.as_bytes()));
        }
    }

    #[test]
    fn unicode_text_named_xls_is_delimited_text() {
        // Excel's "Unicode Text" export: UTF-16 with no byte-order mark,
        // tab-separated, which it names `.txt` and users rename `.xls`.
        let tsv: Vec<u8> = "Name\tAmount\nAlex\t12\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(input_kind(Path::new("export.xls"), &tsv), Kind::Csv);
        assert_eq!(
            input_kind(Path::new("export.xls"), b"a\tb\0\n1\t2\n"),
            Kind::Xls
        );
    }

    #[test]
    fn a_media_type_stands_for_a_name_the_caller_does_not_have() {
        let typed = |mime: &'static str| Hint {
            name: None,
            media_type: Some(mime),
        };
        // What the content cannot tell, the type does, its parameters and
        // case ignored.
        assert_eq!(
            detect(b"just some words", &typed("text/plain; charset=utf-8")),
            Kind::Text
        );
        assert_eq!(
            detect(b"# Title\n\nSome words.", &typed("text/markdown")),
            Kind::Markdown
        );
        assert_eq!(
            detect(b"just some words", &typed("Application/MSWord")),
            Kind::Doc
        );
        // The content still wins: a PDF typed as text is a PDF, and a page
        // typed as a Word 97-2003 document is the page it holds.
        assert_eq!(detect(b"%PDF-1.7\n", &typed("text/plain")), Kind::Pdf);
        assert_eq!(
            detect(b"<html><p>Hi</p></html>", &typed("application/msword")),
            Kind::Html
        );
        // A name wins over a type, and a type that names no format is as
        // good as none.
        let both = Hint {
            name: Some(Path::new("notes.md")),
            media_type: Some("text/plain"),
        };
        assert_eq!(detect(b"words", &both), Kind::Markdown);
        assert_eq!(
            detect(b"a;b\n1;2\n", &typed("application/octet-stream")),
            Kind::Csv
        );
        assert!(typed("text/tab-separated-values").tab_separated());
        assert!(Hint::named("export.TSV").tab_separated());
        assert!(!Hint::named("export.csv").tab_separated());
    }

    #[test]
    fn a_recording_is_told_by_its_container_and_takes_no_image() {
        let riff = |form: &[u8]| [&b"RIFF\x24\0\0\0"[..], form, b"fmt \x10\0\0\0"].concat();
        let ftyp = |major: &[u8], compat: &[u8]| {
            let body = [major, b"\0\0\0\0", compat].concat();
            [&((body.len() + 8) as u32).to_be_bytes()[..], b"ftyp", &body].concat()
        };
        for (name, data, kind) in [
            ("talk.bin", riff(b"WAVE"), Kind::Media),
            ("clip.doc", riff(b"AVI "), Kind::Media),
            ("demo.csv", ftyp(b"isom", b"isomavc1"), Kind::Media),
            ("-", ftyp(b"M4A ", b"M4A isom"), Kind::Media),
            ("note.txt", b"OggS\0\x02".to_vec(), Kind::Media),
            ("x", b"fLaC\0\0\0\x22".to_vec(), Kind::Media),
        ] {
            assert_eq!(input_kind(Path::new(name), &data), kind, "{name}");
        }
        // A WebP image is RIFF and a HEIF or AVIF image an ISO base media
        // file: neither is a recording, whatever its name.
        for (name, data) in [
            ("photo.webp", riff(b"WEBP")),
            ("photo.mp4", riff(b"WEBP")),
            ("photo.heic", ftyp(b"heic", b"mif1heic")),
            ("photo.avif", ftyp(b"avif", b"avifmif1miafiso8")),
        ] {
            assert_ne!(by_signature(&data), Some(Kind::Media), "{name}");
        }
        // Named as a recording and holding none: the media reader says so.
        assert_eq!(
            input_kind(Path::new("talk.mp3"), b"just words"),
            Kind::Media
        );
        // A `.ts` file is TypeScript as often as a transport stream: told
        // by its content only.
        assert_eq!(Kind::by_name(Path::new("app.ts")), None);
        // Text that opens as frames or packets would: a UTF-16 text one
        // MPEG frame long, a TypeScript file of a few hundred bytes with a
        // `G` where a second packet would open.
        let mut utf16 = vec![0xFF, 0xFE];
        for c in "To whom it may concern, ".encode_utf16().cycle().take(79) {
            utf16.extend(c.to_le_bytes());
        }
        let mut ts = b"Grid = 4;\n".to_vec();
        ts.resize(188, b' ');
        ts.extend(b"Gap = 2;\n");
        for (name, data) in [("notes.txt", utf16), ("app.ts", ts)] {
            assert_ne!(input_kind(Path::new(name), &data), Kind::Media, "{name}");
        }
        assert_eq!(Kind::by_media_type("video/mp4"), Some(Kind::Media));
    }

    #[test]
    fn every_kind_but_the_unsupported_has_an_extension_and_a_media_type() {
        for &(kind, exts) in EXTENSIONS {
            assert!(!exts.is_empty(), "{kind:?}");
            for ext in exts {
                let name = format!("f.{ext}");
                assert_eq!(Kind::by_name(Path::new(&name)), Some(kind), "{name}");
            }
            assert!(
                MEDIA_TYPES.iter().any(|(k, _)| *k == kind),
                "{kind:?} has no media type"
            );
        }
        assert_eq!(MEDIA_TYPES.len(), EXTENSIONS.len());
        for (kind, types) in MEDIA_TYPES {
            for t in *types {
                assert_eq!(Kind::by_media_type(t), Some(*kind), "{t}");
            }
        }
    }

    #[test]
    fn a_web_archive_and_a_message_are_told_apart_whatever_their_names() {
        let body = "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"b\"\r\n\r\n\
                    --b\r\nContent-Type: text/html\r\n\
                    Content-Location: https://example.com/\r\n\r\n<p>Text</p>\r\n--b--\r\n";
        let page = format!("From: <Saved by Blink>\r\nSubject: Text\r\n{body}");
        let mail = format!(
            "From: Ada <ada@example.com>\r\nTo: sam@example.com\r\nSubject: Text\r\n{body}"
        );
        for name in ["f.mht", "f.mhtml", "f.eml", "f.txt", "f"] {
            assert_eq!(input_kind(Path::new(name), page.as_bytes()), Kind::Mhtml);
            assert_eq!(input_kind(Path::new(name), mail.as_bytes()), Kind::Email);
        }
        // What else such a name may hold is read as what it is.
        let webvtt = "WEBVTT\n\n00:01.000 --> 00:02.000\nHello\n";
        let others = [
            ("<!DOCTYPE html><html><body><p>One</p>", Kind::Html),
            ("\u{feff}\n<html><body><p>One</p>", Kind::Html),
            ("<?xml version=\"1.0\"?><html xmlns=\"x\"/>", Kind::Html),
            ("site,cost\nLeeds,12\nYork,7\n", Kind::Csv),
            (webvtt, Kind::Transcript),
            ("%PDF-1.4\n", Kind::Pdf),
            ("{\\rtf1 One}", Kind::Rtf),
            (
                "<?mso-application progid=\"Excel.Sheet\"?><Workbook><Table/></Workbook>",
                Kind::Unsupported,
            ),
            // Refused as no web archive, rather than as a corrupt PDF.
            ("Plain notes.\nMore.\n", Kind::Mhtml),
        ];
        for (data, kind) in others {
            for name in ["f.mht", "f.mhtml"] {
                assert_eq!(input_kind(Path::new(name), data.as_bytes()), kind, "{data}");
            }
            let typed = Hint::default().with_media_type("multipart/related");
            assert_eq!(detect(data.as_bytes(), &typed), kind, "{data}");
        }
        // Word's has MIME's fields and no other.
        assert_eq!(detect(body.as_bytes(), &Hint::default()), Kind::Mhtml);
    }
}
