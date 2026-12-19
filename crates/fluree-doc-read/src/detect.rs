//! Which reader a file goes to: by its content first, by its name or its
//! declared media type only where the content cannot tell.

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
    /// (`fluree-doc-email`); a format no reader reads is refused.
    pub fn is_read_here(self) -> bool {
        !matches!(
            self,
            Kind::Pdf | Kind::Xps | Kind::Image | Kind::Email | Kind::Unsupported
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
        let typed = self.name.and_then(Kind::by_name).is_none()
            && self.media_type.is_some_and(|m| {
                let essence = m.split(';').next().unwrap_or("").trim();
                types.iter().any(|t| essence.eq_ignore_ascii_case(t))
            });
        named || typed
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
];

/// The media types each reader's formats are registered or commonly sent
/// under, as [`EXTENSIONS`] lists their names.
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
        None if is_spreadsheet_xml(data) => Some(
            "unsupported format (an Excel 2003 XML spreadsheet): no reader for it yet; save it \
             as .xlsx"
                .into(),
        ),
        None if data.starts_with(&COMPOUND_MAGIC) => Some(
            "unsupported format (an OLE compound file that is no Word, Excel or PowerPoint 97-2003 \
             document nor Outlook message): no reader for it yet"
                .into(),
        ),
        None => None,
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
/// image; an OLE compound file by the stream that makes it an Outlook
/// message, an Excel, Word or PowerPoint 97-2003 file; a zip by the part
/// that makes it an XPS document, an OpenDocument file, an Excel binary
/// workbook, an EPUB book or an Office package; RTF by `{\rtf`. `None` for anything
/// else, a compound file or a zip none of them included.
pub(crate) fn by_signature(data: &[u8]) -> Option<Kind> {
    if data.starts_with(b"%PDF-") {
        return Some(Kind::Pdf);
    }
    if fluree_doc_pdf::image::Format::sniff(data).is_some() {
        return Some(Kind::Image);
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
    if is_spreadsheet_xml(data) {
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

/// Whether `data` is an Excel 2003 XML workbook (SpreadsheetML), by the
/// processing instruction Excel writes or the namespace of its root, within
/// its first kilobyte. No reader reads one yet.
fn is_spreadsheet_xml(data: &[u8]) -> bool {
    let head = data[..data.len().min(1024)].to_ascii_lowercase();
    let has = |s: &[u8]| head.windows(s.len()).any(|w| w == s);
    has(b"progid=\"excel.sheet\"")
        || (has(b"<workbook") && has(b"urn:schemas-microsoft-com:office:spreadsheet"))
}

/// Whether `data` opens as a web page: past a byte-order mark and
/// whitespace, a doctype or an `html` element, or markup holding one, or a
/// table, within its first kilobyte.
fn is_html(data: &[u8]) -> bool {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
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
/// spreadsheet exports named `.xls` are), an Excel 2003 XML workbook being
/// neither. Then the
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
    let kind = hint.declared();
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
        // Excel's HTML export, which names Excel's namespaces too, is a page.
        let html = b"<html xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><body>\
            <table><tr><td>1</td></tr></table></body></html>";
        assert_eq!(input_kind(Path::new("a.xls"), html), Kind::Html);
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
                "<?mso-application progid=\"Excel.Sheet\"?>",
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
