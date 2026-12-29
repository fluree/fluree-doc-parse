//! Reading a file of a [`Kind`] [`crate::read`] reads, with its reader.

use crate::detect::{detect, refusal, Hint, Kind};
use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_model::{DescriptionReading, Element, Media, Notes, OcrReading, UnreadImage};

/// How a file is read.
///
/// `#[non_exhaustive]`, so that an option is added without a break: built
/// from `Options::default()` and its `with_*` methods.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct Options {
    /// Keep the comments reviewers left in a DOCX, OpenDocument, RTF or
    /// Word 97-2003 document (`evidence` `comment`). Off by default, as
    /// `fdoc convert` without `--comments`: the formats do not print them,
    /// and they are not the document's text. The ids around them are kept
    /// either way, so an element is named alike with and without them.
    pub comments: bool,
}

impl Options {
    /// The same, the comments kept or not ([`Options::comments`]).
    pub fn with_comments(self, comments: bool) -> Self {
        Options { comments, ..self }
    }
}

/// What reading a file made: its elements, and what it declares and left
/// unread beside them.
///
/// `#[non_exhaustive]`, so that what a reading says gains a field without
/// a break: [`read`] makes it, a caller reads its fields.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Reading {
    pub elements: Vec<Element>,
    /// The file's title, author and dates as it declares them
    /// (`Notes::info`); a DOCX's header and footer lines (`running_text`);
    /// the images it places that nothing read (`unread_images`), the OCR
    /// readings taken into the elements (`ocr`) and the descriptions asked
    /// of a model (`descriptions`).
    pub notes: Notes,
    /// What the file holds and its reader leaves out, named (a Word
    /// 97-2003 document's headers and footers or text boxes, where their
    /// list of stories does not read; the pages of a web archive none it
    /// shows opens, each by its address), rather than lost without a word.
    pub left_out: Vec<String>,
}

/// What came of the images a document places in its flow.
///
/// `#[non_exhaustive]`, so that it gains a field without a break: an
/// [`ImagesReader`] starts from `ImagesRead::default()` and fills its
/// fields.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct ImagesRead {
    /// The text read in each image, once after each figure drawing it, as
    /// `fluree_doc_image::place_after_figures` takes it.
    pub read: Vec<(String, Vec<Element>)>,
    /// The images nothing read, and why, once for each figure drawing them.
    pub unread: Vec<UnreadImage>,
    /// The OCR readings whose words are in the output, by image.
    pub ocr: Vec<OcrReading>,
    /// The model readings asked for a description of an image, taken or
    /// dropped (`Notes::descriptions`): a description taken is in `read`,
    /// after the image's text, as a `doc:Description` element
    /// (`fluree_doc_image::describe`).
    pub descriptions: Vec<DescriptionReading>,
}

/// What reads the images a DOCX, an XLSX, a PowerPoint deck (PPTX or
/// 97-2003), an OpenDocument file, an EPUB or a web archive places in its flow (a
/// pasted
/// screenshot, a scanned page in a workbook): OCR, a model, readings
/// someone already has. The reader of the document opens it once, and
/// hands this its pictures with two ways to get at their bytes, and what
/// the document left of its budget, so that a document and its pictures'
/// readings are bounded together.
///
/// `fluree_doc_model::read_pictures` is the loop to read them through, each
/// once within what one document may have read.
pub trait ImagesReader {
    /// Read `media`, an image's first bytes by its part from `head` (enough
    /// to tell its format), all of them from `bytes`, spending what each
    /// reading makes from `budget`.
    fn read(
        &mut self,
        media: Vec<Media>,
        head: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        budget: &mut Budget,
    ) -> ImagesRead;
}

/// The [`ImagesReader`] [`read`] reads with: none. Each image is listed
/// unread, `NotRead`, once for each figure drawing it, so the output says
/// that its content is missing.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoImages;

impl ImagesReader for NoImages {
    fn read(
        &mut self,
        media: Vec<Media>,
        _: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        _: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        _: &mut Budget,
    ) -> ImagesRead {
        let mut out = ImagesRead::default();
        for picture in fluree_doc_model::pictures(media) {
            for figure in picture.figures() {
                out.unread.push(UnreadImage {
                    figure: figure.to_string(),
                    image: picture.tag(),
                    part: picture.source.name().to_string(),
                    reason: "NotRead".into(),
                });
            }
        }
        out
    }
}

/// Why a file was not read.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReadError {
    /// No reader reads its format, named ([`refusal`]).
    Unsupported(String),
    /// A format [`read`] does not read: a PDF, an XPS document or an image,
    /// laid out as pages by its own crate; an e-mail, which carries
    /// documents of its own ([`Kind::is_read_here`]).
    OwnReader(Kind),
    /// A Markdown file that is not UTF-8. Its message says where; it is no
    /// source, as no reader's malformed input is.
    NotUtf8(std::string::FromUtf8Error),
    /// A Markdown, text or HTML document past its budget (`what` names it:
    /// `"Markdown"`, `"text"`, `"HTML"`). Its message says the bound passed;
    /// [`ReadError::limit_passed`] gives it.
    TooLarge {
        what: &'static str,
        source: TooLarge,
    },
    /// What the format's reader says: a file that is not what it was taken
    /// for, or one past its budget. Its message is the reader's error's,
    /// which says the bound passed where there is one;
    /// [`ReadError::limit_passed`] finds it among that error's sources.
    Reader(Box<dyn std::error::Error + Send + Sync>),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Unsupported(why) => f.write_str(why),
            ReadError::OwnReader(kind) => write!(
                f,
                "{kind:?} is read by its own reader, not by fluree_doc_read::read"
            ),
            ReadError::NotUtf8(e) => write!(f, "not UTF-8: {e}"),
            ReadError::TooLarge { what, source } => {
                write!(f, "{what} document too large: {source}")
            }
            ReadError::Reader(e) => e.fmt(f),
        }
    }
}

/// No variant has a source: each message already says all its cause says
/// (a reader's error, the bound passed, where the text is not UTF-8), so a
/// chain of sources (`{:#}`, an error report) says each once.
impl std::error::Error for ReadError {}

impl ReadError {
    /// The bound a document passed, where that is why it was not read: the
    /// [`TooLarge`] of a Markdown, text or HTML document, or the one a
    /// reader's error holds as itself or among its sources. None where the
    /// file was refused for another reason.
    pub fn limit_passed(&self) -> Option<&TooLarge> {
        match self {
            ReadError::TooLarge { source, .. } => Some(source),
            ReadError::Reader(e) => {
                let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(e.as_ref());
                while let Some(c) = cause {
                    if let Some(t) = c.downcast_ref::<TooLarge>() {
                        return Some(t);
                    }
                    cause = c.source();
                }
                None
            }
            ReadError::NotUtf8(_) | ReadError::Unsupported(_) | ReadError::OwnReader(_) => None,
        }
    }
}

fn reader(e: impl std::error::Error + Send + Sync + 'static) -> ReadError {
    ReadError::Reader(Box::new(e))
}

fn too_large(what: &'static str) -> impl FnOnce(TooLarge) -> ReadError {
    move |source| ReadError::TooLarge { what, source }
}

/// Read `data` where it is of a format [`read`] reads, told by [`detect`]
/// from the bytes and `hint`; a PDF, an XPS document, an image, an e-mail
/// or a recording is handed back as [`ReadError::OwnReader`], not read.
///
/// `data` goes with it: a caller that expects one of those keeps the bytes,
/// or calls [`detect`] itself. A format no reader reads is
/// [`ReadError::Unsupported`], with [`refusal`]'s reason.
pub fn read_any(data: Vec<u8>, hint: &Hint, options: &Options) -> Result<Reading, ReadError> {
    let kind = detect(&data, hint);
    read(data, kind, hint, options)
}

/// Read `data` as `kind` ([`detect`]'s), with [`NoImages`]: what the
/// pictures a document places hold is listed unread.
///
/// Reads every format [`Kind::is_read_here`] holds: Markdown, plain text
/// (as Markdown where it reads as Markdown), HTML, DOCX, PPTX, XLSX, CSV
/// and TSV, the 97-2003 Office formats, `.xlsb`, OpenDocument, RTF, EPUB,
/// web archives and transcripts. Their elements carry no geometry. A PDF,
/// an XPS document, an image, an e-mail and a recording (`fluree-doc-media`,
/// read with a model) are [`ReadError::OwnReader`]; a format no reader reads
/// is [`ReadError::Unsupported`], with [`refusal`]'s reason.
///
/// Read within the thread's budget, as every reader is: a caller converting
/// to an output lighter than DoCO says so around the call
/// (`fluree_doc_model::budget::converting_to`).
pub fn read(
    data: Vec<u8>,
    kind: Kind,
    hint: &Hint,
    options: &Options,
) -> Result<Reading, ReadError> {
    read_with(data, kind, hint, options, &mut NoImages)
}

/// [`read`], the pictures a document places read by `images`.
pub fn read_with(
    data: Vec<u8>,
    kind: Kind,
    hint: &Hint,
    options: &Options,
    images: &mut dyn ImagesReader,
) -> Result<Reading, ReadError> {
    // What a file declares about itself: its title, author and dates.
    let declared = |info| Notes {
        info,
        ..Default::default()
    };
    let reading = |elements, notes| Reading {
        elements,
        notes,
        left_out: Vec::new(),
    };
    let mut read = match kind {
        Kind::Unsupported => {
            return Err(ReadError::Unsupported(
                refusal(&data, hint).unwrap_or_else(|| "unsupported format".into()),
            ))
        }
        // A transcript's cues carry no comments to leave out.
        Kind::Transcript => {
            let elements = fluree_doc_transcript::parse(&data).map_err(reader)?;
            return Ok(reading(elements, Notes::default()));
        }
        Kind::Markdown => {
            let text = String::from_utf8(data).map_err(ReadError::NotUtf8)?;
            let elements = fluree_doc_markdown::parse(&text).map_err(too_large("Markdown"))?;
            reading(elements, Notes::default())
        }
        // Plain text is read as lines, not as Markdown: an indented line
        // is not code and a row of `=` makes no heading. Markdown saved
        // under a text file's name is told by its markup and read as such.
        Kind::Text => {
            let text = fluree_doc_text::decode(data);
            let elements = if fluree_doc_text::is_markdown(&text) {
                fluree_doc_markdown::parse(&text).map_err(too_large("Markdown"))?
            } else {
                fluree_doc_text::parse(&text).map_err(too_large("text"))?
            };
            reading(elements, Notes::default())
        }
        Kind::Html => {
            let mut text = fluree_doc_html::decode(&data);
            let mut budget = Budget::default();
            if hint.is_xhtml() {
                let html = fluree_doc_html::xhtml(&text, &mut budget);
                text = html.map_err(too_large("HTML"))?.into_owned();
            }
            let elements =
                fluree_doc_html::parse_within(&text, &mut budget).map_err(too_large("HTML"))?;
            reading(elements, declared(fluree_doc_html::info(&text)))
        }
        Kind::Docx => read_docx(&data, options, images)?,
        Kind::Pptx => read_pptx(&data, images)?,
        Kind::Xlsx => read_xlsx(&data, images)?,
        // A delimited file: one table under its header row. A `.tsv` is
        // tab-separated; a `.csv`'s delimiter is sniffed.
        Kind::Csv => {
            let tab = hint.tab_separated().then_some('\t');
            let elements = fluree_doc_csv::parse_with(&data, tab).map_err(reader)?;
            reading(elements, Notes::default())
        }
        // An OpenDocument text, spreadsheet or presentation, by its
        // `mimetype`.
        Kind::Odf => read_odf(&data, images)?,
        // An Excel binary workbook, laid out as an XLSX one is.
        Kind::Xlsb => {
            let (elements, info) = fluree_doc_xls::parse_xlsb(&data).map_err(reader)?;
            reading(elements, declared(info))
        }
        // A Rich Text Format document, mapped as a Word file is.
        Kind::Rtf => {
            let (elements, info) = fluree_doc_rtf::parse_with_info(&data).map_err(reader)?;
            reading(elements, declared(info))
        }
        Kind::Ppt => read_ppt(&data, images)?,
        // A book: its spine's pages in reading order, each read as a web
        // page is.
        Kind::Epub => read_epub(&data, images)?,
        // A web page saved with what it draws, in one file.
        Kind::Mhtml => read_mhtml(&data, images)?,
        // A Word 97-2003 document's text, through its piece table, and
        // what its summary information declares.
        Kind::Doc => {
            let read = fluree_doc_doc::parse_with_info(&data).map_err(reader)?;
            Reading {
                elements: read.elements,
                notes: declared(read.info),
                left_out: read.left_out.into_iter().map(String::from).collect(),
            }
        }
        // An Excel 97-2003 workbook, laid out as an XLSX one is.
        Kind::Xls => {
            let (elements, info) = fluree_doc_xls::parse_with_info(&data).map_err(reader)?;
            reading(elements, declared(info))
        }
        Kind::Pdf | Kind::Xps | Kind::Image | Kind::Email | Kind::Media => {
            return Err(ReadError::OwnReader(kind))
        }
    };
    // The comments a document carries, read with it, are left out unless
    // asked for. The ids around them are kept, so an element is named alike
    // with and without them.
    if !options.comments {
        read.elements.retain(|e| e.evidence != "comment");
    }
    Ok(read)
}

/// Read the pictures `media` names with `images`, within what the document
/// left of `budget`, and place the text read after the figures drawing them
/// in `elements`. `head` gives the first bytes of one by its part, `bytes`
/// all of them.
fn read_placed(
    media: Vec<Media>,
    elements: &mut Vec<Element>,
    images: &mut dyn ImagesReader,
    head: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    budget: &mut Budget,
) -> ImagesRead {
    let mut read = images.read(media, head, bytes, budget);
    fluree_doc_image::place_after_figures(elements, std::mem::take(&mut read.read));
    read
}

/// [`read_placed`] of the pictures the opened package `pkg` holds.
fn read_packaged(
    pkg: fluree_doc_ooxml::Package<'_>,
    media: Vec<Media>,
    elements: &mut Vec<Element>,
    images: &mut dyn ImagesReader,
    budget: &mut Budget,
) -> ImagesRead {
    let pkg = std::cell::RefCell::new(pkg);
    read_placed(
        media,
        elements,
        images,
        &mut |part| fluree_doc_ooxml::read_media_head(&mut pkg.borrow_mut(), part),
        &mut |part| fluree_doc_ooxml::read_media(&mut pkg.borrow_mut(), part),
        budget,
    )
}

/// The notes of a document whose pictures `media` came of: those nothing
/// read, the OCR readings taken and the descriptions asked for. Every
/// reader with pictures makes its notes of this, so none leaves out a part
/// of what its images reader handed back.
fn noted(media: ImagesRead) -> Notes {
    Notes {
        unread_images: media.unread,
        ocr: media.ocr,
        descriptions: media.descriptions,
        ..Default::default()
    }
}

/// A DOCX: its body, header, footer and notes, the images placed in its
/// flow read by `images` from the package opened once, each image's first
/// bytes alone telling its format without decompressing the rest.
fn read_docx(
    data: &[u8],
    options: &Options,
    images: &mut dyn ImagesReader,
) -> Result<Reading, ReadError> {
    let docx = fluree_doc_docx::Options {
        comments: options.comments,
    };
    let mut pkg = fluree_doc_docx::Package::open(data)
        .map_err(|e| reader(fluree_doc_docx::DocxError::Zip(e)))?;
    // The document's budget: what its pictures' readings make is spent
    // from what the document left of it.
    let mut budget = Budget::default();
    let (mut elements, info, media) =
        fluree_doc_docx::parse_package_within(&mut pkg, &docx, &mut budget).map_err(reader)?;
    let media = read_packaged(pkg, media, &mut elements, images, &mut budget);
    // The page header and footer are read into the text, marked as what
    // they are; their lines are also the running text a PDF's identity
    // block is kept in, so a graph finds a document's identity in one place
    // whatever it was read from.
    let running_text = elements
        .iter()
        .filter(|e| matches!(e.evidence, "header" | "footer"))
        .flat_map(|e| {
            fluree_doc_model::doco::projection_text(e)
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|l| !l.trim().is_empty())
        .collect();
    Ok(Reading {
        elements,
        notes: Notes {
            running_text,
            info,
            ..noted(media)
        },
        left_out: Vec::new(),
    })
}

/// A workbook: each sheet is a page, its islands of cells are tables. A
/// picture anchored to its cells is read as a DOCX's is, its text placed
/// after its figure, from the package opened once.
fn read_xlsx(data: &[u8], images: &mut dyn ImagesReader) -> Result<Reading, ReadError> {
    let mut pkg = fluree_doc_xlsx::Package::open(data)
        .map_err(|e| reader(fluree_doc_xlsx::XlsxError::Zip(e)))?;
    let mut budget = Budget::default();
    let (mut elements, info, media) =
        fluree_doc_xlsx::parse_package_within(&mut pkg, &mut budget).map_err(reader)?;
    let media = read_packaged(pkg, media, &mut elements, images, &mut budget);
    Ok(Reading {
        elements,
        notes: Notes {
            info,
            ..noted(media)
        },
        left_out: Vec::new(),
    })
}

/// A PowerPoint deck, a slide a page. A picture on a slide is read as a
/// DOCX's is, its text placed after its figure, from the package opened
/// once.
fn read_pptx(data: &[u8], images: &mut dyn ImagesReader) -> Result<Reading, ReadError> {
    let mut pkg = fluree_doc_pptx::Package::open(data)
        .map_err(|e| reader(fluree_doc_pptx::PptxError::Zip(e)))?;
    let mut budget = Budget::default();
    let (mut elements, info, media) =
        fluree_doc_pptx::parse_package_within(&mut pkg, &mut budget).map_err(reader)?;
    let media = read_packaged(pkg, media, &mut elements, images, &mut budget);
    Ok(Reading {
        elements,
        notes: Notes {
            info,
            ..noted(media)
        },
        left_out: Vec::new(),
    })
}

/// An OpenDocument text, spreadsheet or presentation, by its `mimetype`.
/// A picture its frames place is read as a DOCX's is, its text placed
/// after its figure, from the package opened once.
fn read_odf(data: &[u8], images: &mut dyn ImagesReader) -> Result<Reading, ReadError> {
    let format =
        fluree_doc_odf::Format::sniff(data).ok_or(reader(fluree_doc_odf::OdfError::NotOdf))?;
    let mut pkg = fluree_doc_odf::Package::open(data)
        .map_err(|e| reader(fluree_doc_odf::OdfError::Zip(e)))?;
    let mut budget = Budget::default();
    let odf =
        fluree_doc_odf::parse_package_within(&mut pkg, format, &mut budget).map_err(reader)?;
    let mut elements = odf.elements;
    let media = read_packaged(pkg, odf.media, &mut elements, images, &mut budget);
    Ok(Reading {
        elements,
        notes: Notes {
            info: odf.info,
            ..noted(media)
        },
        left_out: Vec::new(),
    })
}

/// A book: its spine's pages in reading order, each read as a web page is.
/// An image a page draws is read as a DOCX's picture is, its text placed
/// after its figure, from the package opened once.
fn read_epub(data: &[u8], images: &mut dyn ImagesReader) -> Result<Reading, ReadError> {
    let mut pkg = fluree_doc_epub::Package::open(data)
        .map_err(|e| reader(fluree_doc_epub::EpubError::Zip(e)))?;
    let mut budget = Budget::default();
    let book = fluree_doc_epub::parse_package_within(&mut pkg, &mut budget).map_err(reader)?;
    let mut elements = book.elements;
    let media = read_packaged(pkg, book.media, &mut elements, images, &mut budget);
    Ok(Reading {
        elements,
        notes: Notes {
            info: book.info,
            ..noted(media)
        },
        left_out: book.left_out.into_iter().map(String::from).collect(),
    })
}

/// A web archive: its page, or the pages its frames show, each read as a
/// web page is. An image a page draws that the archive holds is read as a
/// DOCX's picture is, its text placed after its figure.
fn read_mhtml(data: &[u8], images: &mut dyn ImagesReader) -> Result<Reading, ReadError> {
    let mut budget = Budget::default();
    let mut read = fluree_doc_email::mhtml::parse_within(data, &mut budget).map_err(reader)?;
    let mut elements = std::mem::take(&mut read.elements);
    let media = read_placed(
        std::mem::take(&mut read.media),
        &mut elements,
        images,
        &mut |part| read.media_head(part, fluree_doc_pdf::image::Format::SNIFFED),
        &mut |part| read.media_bytes(part),
        &mut budget,
    );
    Ok(Reading {
        elements,
        notes: Notes {
            info: read.info,
            ..noted(media)
        },
        left_out: read.left_out,
    })
}

/// A PowerPoint 97-2003 deck, a slide a page. A picture on a slide is read
/// as a DOCX's is, its text placed after its figure.
fn read_ppt(data: &[u8], images: &mut dyn ImagesReader) -> Result<Reading, ReadError> {
    let mut budget = Budget::default();
    let (mut elements, media) =
        fluree_doc_ppt::parse_with_media_within(data, &mut budget).map_err(reader)?;
    // The deck opened once, when the first picture is read. Each picture's
    // first bytes are copied alone to tell its format: the entries of a
    // deck's store may all point at one large picture, and each is looked
    // at.
    let deck = std::cell::OnceCell::new();
    let opened = || {
        deck.get_or_init(|| fluree_doc_ppt::MediaReader::open(data).map_err(|e| e.to_string()))
            .as_ref()
            .map_err(Clone::clone)
    };
    let media = read_placed(
        media,
        &mut elements,
        images,
        &mut |part| opened()?.head(part, fluree_doc_pdf::image::Format::SNIFFED),
        &mut |part| opened()?.read(part),
        &mut budget,
    );
    Ok(Reading {
        elements,
        notes: noted(media),
        left_out: Vec::new(),
    })
}
