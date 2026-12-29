//! Pictures described by a model, on request: which are sent, how small,
//! with what prompt, and what of the answer is kept.
//!
//! The engine makes no call. It decides what a model is sent ([`prepare`],
//! [`picture_requests`], [`image_request`]), supplies the prompt
//! ([`prompt`]), and settles what comes back ([`settle`]): an answer kept
//! becomes a [`DESCRIPTION`] element of the figure it describes, placed
//! after it ([`place`]), and every answer, kept or dropped, a
//! [`DescriptionReading`] for `Notes::descriptions`. A caller sends the
//! requests however it reaches its model, through a [`Describer`] or on its
//! own.
//!
//! Three rules choose what is sent, all of which must hold:
//!
//! - **Not too small**: under the floor a model is sent a document's
//!   picture ([`fluree_doc_model::under_model_floor`]: 48 pixels on the
//!   short side, 400 on the long one), it is an icon, a rule or a
//!   signature's logo, and a sentence about it says nothing the document
//!   needs.
//! - **Not text** ([`DescribeVerdict`]): a picture that *is* text (a page,
//!   a letter, a screenshot of a page, a form) is left to OCR, or the
//!   escalation, and is not described. Where OCR read the picture, that is
//!   decided after it, by its reading ([`ocr_verdict`]: enough words, sure
//!   enough, over enough of it); where none did, by the lines the probe
//!   measures at the size it would be sent at ([`probe_verdict`]), which
//!   is still heard where the reading does not show the picture to be text
//!   ([`Prepared::verdict`]). A chart, a diagram or a photograph with some
//!   text in it is described, and its text read by OCR as before where an
//!   engine is configured. A PDF page that is a scan is not described
//!   either (`fluree_doc_pdf::describe`). The decision is the
//!   description's alone. It reclassifies nothing: what OCR reads, and
//!   whether its probe takes a picture for text, are as they are without
//!   `--describe-images`, and without it no output changes.
//! - **Each image once, within an allowance** ([`Allowance`]): a logo drawn
//!   on every page is sent once, and placed after each figure that draws it;
//!   past the images or the bytes one document sends, the rest are not sent,
//!   and counted.
//!
//! And three make it cheap: the image is shrunk to [`MAX_SENT_SIDE`] on its
//! long side, never enlarged, and sent as a JPEG or a PNG, whichever is
//! smaller ([`encode`]); only the longest side is bounded, so the aspect
//! ratio is kept.

use crate::{decode, header, Decoded};
use fluree_doc_model::{
    DescriptionReading, Element, Media, Picture, PictureReader, Sent, Unread, DESCRIPTION,
};
use fluree_doc_vision::texty::LineMeasure;
use fluree_doc_vision::{Layout, Pixels};
use image::{DynamicImage, ImageBuffer};

/// The name and version of [`prompt`]'s words, recorded in each reading
/// (`DescriptionReading::prompt`). A change to the words is a new version.
pub const PROMPT_NAME: &str = "describe-image-v1";

/// The longest side, in pixels, of an image sent to be described. 768: one
/// tile of the provider's image tiling (Gemini 2.x bills an image whose
/// sides both fit in 384 pixels as 258 tokens, and a larger one as 258 per
/// 768 × 768 tile), so a picture of any shape up to 768 on its long side is
/// one tile, where 1024 is two to four and 1536 four or more. Gemini 3
/// bills an image at most 1,120 tokens at its default resolution whatever
/// its size, so the cap does not raise its cost either way; it bounds the
/// bytes sent and the time the model takes to receive them. A short
/// paragraph of what a picture shows needs no more pixels: the labels a
/// larger image would make legible are what the description is told not to
/// transcribe. Measured in `docs/design/image-description.md`.
pub const MAX_SENT_SIDE: u32 = 768;

/// The JPEG quality an image is encoded at to be sent: where a photograph
/// loses nothing a description needs, at about a tenth of its PNG's size.
pub const JPEG_QUALITY: u8 = 85;

/// The longest description kept, in characters. The prompt asks for three
/// sentences at most, under 400 characters in English; an answer past this
/// is a transcription or a ramble, and dropped (`invalid`) rather than cut.
pub const MAX_DESCRIPTION_CHARS: usize = 1500;

/// What the prompt asks a model to answer, alone, for an image with nothing
/// to describe: the answer is dropped (`empty`), whatever the language.
pub const NOTHING: &str = "NONE";

/// How much one document sends to be described.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowance {
    /// Images sent.
    pub images: usize,
    /// Bytes of the images sent, as encoded ([`Image::bytes`]).
    pub bytes: u64,
}

impl Allowance {
    /// A document's: 64 images, and 32 MiB of them as sent. At the cap of
    /// [`MAX_SENT_SIDE`] a JPEG photograph runs to 100 to 200 KiB, so the
    /// bytes bound only a document of large PNG drawings. 64 images is a
    /// long report's figures, or a deck's; at Gemini 3's 1,120 input tokens
    /// an image, about 72,000 input tokens, and some 10,000 written.
    pub const DOCUMENT: Allowance = Allowance {
        images: 64,
        bytes: 32 << 20,
    };
}

impl Allowance {
    /// `image`, charged to what is left: one image and its bytes. Past
    /// either, declined, and nothing is charged; past the bytes, nothing
    /// more is taken, since what is left could only be taken by smaller
    /// images, each decoded and shrunk to find its size.
    pub fn take(&mut self, image: Image) -> Result<Image, Declined> {
        let size = image.bytes.len() as u64;
        if self.images == 0 || self.bytes == 0 {
            return Err(Declined::PastAllowance);
        }
        if size > self.bytes {
            self.bytes = 0;
            return Err(Declined::PastAllowance);
        }
        self.images -= 1;
        self.bytes -= size;
        Ok(image)
    }

    /// Whether anything more may be taken.
    pub fn is_spent(&self) -> bool {
        self.images == 0 || self.bytes == 0
    }
}

impl Default for Allowance {
    fn default() -> Self {
        Allowance::DOCUMENT
    }
}

/// How pictures are described.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// The language the descriptions are written in, as a caller names it
    /// (`fr`, `German`): the document's, where the caller knows it. `None`
    /// (or a blank name) asks for English. Nothing here guesses a
    /// document's language: a caller that knows it passes it.
    pub language: Option<String>,
    pub allowance: Allowance,
}

/// An image as it is sent to be described.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    /// `image/jpeg` or `image/png`.
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    /// Its size as sent, after any shrinking.
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Image({} {}×{}, {} bytes)",
            self.mime,
            self.width,
            self.height,
            self.bytes.len()
        )
    }
}

impl Image {
    /// What was sent, for the reading.
    pub fn sent(&self) -> Sent {
        Sent {
            mime: self.mime.to_string(),
            bytes: self.bytes.len() as u64,
            width: Some(self.width),
            height: Some(self.height),
            duration_ms: None,
        }
    }
}

/// Whether a picture is described: the decision `--describe-images` makes
/// of a picture big enough to send, apart from anything OCR decides.
///
/// It reclassifies nothing. Whether OCR reads a picture, what it reads and
/// where its words go are OCR's, and its pixel probe
/// ([`fluree_doc_vision::texty::lines_of_text`]) keeps its own rule and its
/// meaning; this only says whether a model is also asked to describe the
/// picture. Without `--describe-images` it is never made, and nothing in any
/// output depends on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DescribeVerdict {
    /// Described: a photograph, a chart, a diagram, a map, a page OCR found
    /// no reliable text in.
    Describe,
    /// Not described, left to OCR: the picture is text (a page, a letter, a
    /// form, a screen), which a description would only transcribe worse.
    TextForOcr(TextEvidence),
}

/// What showed a picture to be text, for [`DescribeVerdict::TextForOcr`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextEvidence {
    /// OCR read it, and its reading holds enough reliable text
    /// ([`ocr_verdict`]): so many words, so sure, over so much of it.
    OcrReading { words: usize, cover: f64 },
    /// No OCR read it, and the lines the probe measures at the size it is
    /// sent hold its ink ([`probe_verdict`]).
    LineProbe { ink_share: f64, cover: f64 },
}

pub use fluree_doc_pdf::describe::OcrEvidence;

/// Why a picture is not sent to be described.
#[derive(Debug, Clone, PartialEq)]
pub enum Declined {
    /// Under the floor a model is sent ([`fluree_doc_model::under_model_floor`]).
    Small { width: u32, height: u32 },
    /// So long for its width that, shrunk to [`MAX_SENT_SIDE`], its short
    /// side would be under the floor's ([`fluree_doc_model::MIN_SHORT_SIDE_PX`]):
    /// a rule, a strip or a ribbon, which a model would be sent a line of.
    Thin { width: u32, height: u32 },
    /// The description decision leaves it to OCR ([`DescribeVerdict`]).
    TextForOcr(TextEvidence),
    /// A PDF page that is a scan, or an image the size of its page: OCR's
    /// or the escalation's.
    Scan,
    /// Past the document's [`Allowance`].
    PastAllowance,
    /// Not an image this crate decodes (a drawing kept as EMF or WMF):
    /// nothing could send it.
    Unsupported(String),
    /// It does not decode, or decodes cut short.
    Unreadable(String),
}

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Declined::Small { width, height } => write!(
                f,
                "{width} × {height} pixels, under the {} × {} a model is sent",
                fluree_doc_model::MIN_SHORT_SIDE_PX,
                fluree_doc_model::MIN_LONG_SIDE_PX
            ),
            Declined::Thin { width, height } => {
                let (w, h) = sent_size(*width, *height);
                write!(
                    f,
                    "{width} × {height} pixels, {w} × {h} once shrunk to be sent, under the {} \
                     pixels a short side needs",
                    fluree_doc_model::MIN_SHORT_SIDE_PX
                )
            }
            Declined::TextForOcr(TextEvidence::OcrReading { words, cover }) => write!(
                f,
                "its OCR reading holds {words} words over {cover:.2} of it: text, left to OCR"
            ),
            Declined::TextForOcr(TextEvidence::LineProbe { ink_share, cover }) => write!(
                f,
                "its lines of text hold {ink_share:.2} of its ink and cover {cover:.2} of it: \
                 text, left to OCR"
            ),
            Declined::Scan => f.write_str("a scanned page, which OCR reads"),
            Declined::PastAllowance => {
                f.write_str("past the images or the bytes one document sends to be described")
            }
            Declined::Unsupported(e) | Declined::Unreadable(e) => f.write_str(e),
        }
    }
}

/// The words a model is asked to describe an image with, in `language`
/// where one is given ([`Options::language`]), else in English. Named
/// [`PROMPT_NAME`].
///
/// What it asks, and why: a paragraph a reader of the document's text
/// would want in the image's place, so plain text and short; what kind of
/// image it is first, as that is what a search for "the chart of …" finds;
/// nothing the image does not show, since a guessed name becomes an entity
/// a graph believes; for a chart, its type, what it compares and its trend,
/// but not its labels and numbers, which OCR or the escalation transcribe
/// and which, retyped by a model, would be a second, unchecked copy of the
/// document's figures; and [`NOTHING`] where there is nothing to say, so an
/// empty answer is told from a refusal in any language.
pub fn prompt(language: Option<&str>) -> String {
    let language = match language.map(str::trim).filter(|l| !l.is_empty()) {
        Some(l) => format!("Write in this language: {l}."),
        None => "Write in English.".to_string(),
    };
    format!(
        "Describe this image, taken from a document, for a reader who cannot see it.\n\
         \n\
         Answer with one short paragraph of plain text, three sentences at most: no \
         Markdown, no heading, no list.\n\
         Start with what kind of image it is (a photograph, a chart, a diagram, a map, a \
         logo, an illustration, a screenshot) and say what it shows.\n\
         Be factual: describe only what can be seen. Do not guess at names, places, dates \
         or purposes the image does not make plain.\n\
         For a chart or a graph, say what type it is, what it compares and its overall \
         trend or most notable difference. Do not list its labels, its values or its \
         legend.\n\
         Do not transcribe the text the image shows; name a title or a brand only where it \
         says what the image is.\n\
         {language}\n\
         If the image shows nothing to describe (it is blank, or nothing but text), answer \
         exactly {NOTHING}."
    )
}

/// The size an image of `width` × `height` is sent at: shrunk to
/// [`MAX_SENT_SIDE`] on its long side, its aspect ratio kept, no side under
/// one pixel; as it is when it already fits. Never enlarged.
pub fn sent_size(width: u32, height: u32) -> (u32, u32) {
    within(width, height, MAX_SENT_SIDE)
}

/// `width` × `height` shrunk to `cap` on its long side, as [`sent_size`].
fn within(width: u32, height: u32, cap: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= cap {
        return (width, height);
    }
    let scale = f64::from(cap) / f64::from(long);
    let side = |s: u32| ((f64::from(s) * scale).round() as u32).clamp(1, cap);
    (side(width), side(height))
}

/// A picture shrunk and encoded to be sent, with what the lines probe
/// measured in it at that size, before the description decision
/// ([`Prepared::verdict`], [`Prepared::decide`]): the decision may wait for
/// OCR, which reads the picture after it is prepared, and the pixels need
/// not be held until then.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub image: Image,
    /// The lines of text the probe measures in the picture as sent, `None`
    /// where none can be (no ground of one colour, too small to hold a
    /// line), or where nothing is to be probed ([`prepare_drawing`]).
    pub lines: Option<LineMeasure>,
}

impl Prepared {
    /// Whether this picture is described. Where OCR read it (`ocr`), its
    /// reading is weighed first ([`ocr_verdict`]), then the lines the probe
    /// measures in it ([`probe_verdict`]); where none did, the lines alone.
    /// A drawing whose text the document's own text layer holds, which is
    /// not probed and which OCR does not read, is described.
    ///
    /// The probe is still heard after OCR because three of the eight
    /// pictures of text measured are text to it and not to their reading:
    /// a memo of six lines (7 words over 0.027 of it, as a line chart's 21
    /// words over 0.023), a form and a mail client's screen (0.082 and
    /// 0.162, as a diagram's 0.175), where the probe sees the share of
    /// their ink in lines (0.89, 0.31, 0.41) that no chart measured has.
    /// The reading adds what the probe misses: a page laid out in coloured
    /// panels, a letter photographed askew. See
    /// `docs/design/image-description.md`.
    pub fn verdict(&self, ocr: Option<&OcrEvidence>) -> DescribeVerdict {
        let read = ocr.map_or(DescribeVerdict::Describe, ocr_verdict);
        match (read, &self.lines) {
            (DescribeVerdict::Describe, Some(lines)) => probe_verdict(lines),
            (verdict, _) => verdict,
        }
    }

    /// What is sent, if this picture is described ([`Prepared::verdict`]).
    pub fn decide(self, ocr: Option<&OcrEvidence>) -> Result<Image, Declined> {
        match self.verdict(ocr) {
            DescribeVerdict::Describe => Ok(self.image),
            DescribeVerdict::TextForOcr(why) => Err(Declined::TextForOcr(why)),
        }
    }
}

/// What a picture is sent as, if it is sent, where no OCR read it: under
/// the floor it is not ([`Declined`]), nor where the lines probe shows it to
/// be text ([`probe_verdict`]); else shrunk and encoded ([`encode`]).
pub fn prepare(pixels: Pixels) -> Result<Image, Declined> {
    sendable(pixels)?.decide(None)
}

/// A picture shrunk and encoded to be sent, and measured by the lines probe
/// at that size ([`Prepared`]): under the floor, not ([`Declined::Small`],
/// [`Declined::Thin`]). Whether it is described is decided apart.
pub fn sendable(pixels: Pixels) -> Result<Prepared, Declined> {
    floor(pixels.width, pixels.height)?;
    let img = shrunk(pixels, MAX_SENT_SIDE).map_err(Declined::Unreadable)?;
    let lines = lines_in(&img);
    let image = encoded_image(img).map_err(Declined::Unreadable)?;
    Ok(Prepared { image, lines })
}

/// Whether an image of `width` × `height` is above the floor a model is
/// sent ([`Declined::Small`]), and stays above its short side once shrunk
/// to be sent ([`Declined::Thin`]): a 3,000 × 150 ribbon would be sent
/// 768 × 38, a 48 × 100,000 strip 1 × 768.
fn floor(width: u32, height: u32) -> Result<(), Declined> {
    if fluree_doc_model::under_model_floor(width, height) {
        return Err(Declined::Small { width, height });
    }
    let (w, h) = sent_size(width, height);
    if w.min(h) < fluree_doc_model::MIN_SHORT_SIDE_PX {
        return Err(Declined::Thin { width, height });
    }
    Ok(())
}

/// Least share of an image's ink inside lines of text for the image to be
/// text: a page, a letter, a memo. Measured at the size sent, a page of
/// text has 0.89 to 0.99 of its ink in lines, where the charts, diagrams
/// and photographs measured have 0.24 at most (a flowchart's labels in its
/// boxes): their bars, curves, slices and shapes are ink outside any line.
pub const MIN_TEXT_INK_SHARE: f64 = 0.5;

/// Least share of an image's area inside lines of text, with
/// [`MIN_SCREEN_INK_SHARE`] of its ink in them, for an image that is a
/// screen or a form: lines over much of it, among rules, boxes and bars
/// that hold the rest of the ink. Measured at the size sent, a screen of
/// mail and a form cover 0.29 and 0.17; a chart's title, axis labels and
/// legend cover 0.11 at most (a bar chart's labels set at a slant).
pub const MIN_SCREEN_COVER: f64 = 0.15;

/// The share of its ink in lines a screen or a form must also have
/// ([`MIN_SCREEN_COVER`]): 0.41 and 0.31 measured, where a chart dense
/// with labels has under 0.2.
pub const MIN_SCREEN_INK_SHARE: f64 = 0.25;

/// Whether a picture no OCR read is described, by the lines of text the
/// probe measures in it at the size it is sent (`lines`): left to OCR where
/// it *is* text (a page, a letter, a screenshot of a page, a form), which a
/// description would only transcribe worse; described where it is a chart,
/// a diagram or a photograph, even with some text in it.
///
/// Holding lines of text is not enough: a chart's title, its axis labels
/// and its legend are lines, and a description is for the chart. So the
/// lines must also hold most of the image's ink ([`MIN_TEXT_INK_SHARE`]),
/// or cover much of it with a good part of its ink ([`MIN_SCREEN_COVER`],
/// [`MIN_SCREEN_INK_SHARE`]). The rule leans to describing: a picture of
/// text it misses (a scan of handwriting, whose lines the probe does not
/// find, or a page photographed askew) costs a call and is described as
/// what it is; a chart it took for text would lose its only reading.
/// Measured in `docs/design/image-description.md`
/// (`examples/describe_probe.rs`).
///
/// This is the description's own use of the measure, and changes nothing
/// of OCR's: whether the probe takes a picture for text to be read
/// ([`fluree_doc_vision::texty::lines_of_text`]) is ruled by
/// [`LineMeasure::hold_text`] alone.
pub fn probe_verdict(lines: &LineMeasure) -> DescribeVerdict {
    let text = lines.hold_text()
        && (lines.ink_share >= MIN_TEXT_INK_SHARE
            || (lines.cover >= MIN_SCREEN_COVER && lines.ink_share >= MIN_SCREEN_INK_SHARE));
    if text {
        DescribeVerdict::TextForOcr(TextEvidence::LineProbe {
            ink_share: lines.ink_share,
            cover: lines.cover,
        })
    } else {
        DescribeVerdict::Describe
    }
}

/// Least words (lines, for the built-in engine, which boxes lines) an OCR
/// reading must take for its picture to be text ([`ocr_verdict`]): a sign
/// or a logo's one word set large covers much of a photograph. The pages,
/// letters and screens measured have 38 lines or more.
pub const MIN_OCR_TEXT_WORDS: usize = 10;

/// Least share of the picture its OCR reading's characters must cover for
/// it to be text ([`ocr_verdict`]). Measured with the built-in engine, the
/// pages and letters OCR reads well cover 0.29 to 0.36 of their picture;
/// the charts and diagrams it reads well, 0.175 at most (a layer diagram
/// whose every box is labelled), 0.134 for a line chart with a title, a
/// legend and both axes labelled.
pub const MIN_OCR_TEXT_COVER: f64 = 0.25;

/// Least mean confidence of an OCR reading's words for its picture to be
/// text, where the engine gives one ([`ocr_verdict`]): words read surely.
/// Measured with the built-in engine, a page, a letter, a screen or a form
/// is read at 0.985 or more; a manuscript or an engraving at 0.56 to 0.91,
/// half its words misread, and a photograph's grain or a pie's legend
/// read for text at 0.52 to 0.75.
pub const MIN_OCR_TEXT_CONFIDENCE: f64 = 0.95;

/// Whether a picture OCR read is described, by what its reading holds
/// (`read`): left to OCR where the reading holds enough reliable text, at
/// least [`MIN_OCR_TEXT_WORDS`] words over at least [`MIN_OCR_TEXT_COVER`]
/// of the picture, at a mean confidence of at least
/// [`MIN_OCR_TEXT_CONFIDENCE`] where the engine gives one; described
/// otherwise, unless the lines probe shows it to be text
/// ([`Prepared::verdict`]).
///
/// Decided after OCR, where OCR runs, because the reading sees what the
/// probe cannot: a page laid out in coloured panels, or a letter
/// photographed askew, in which the probe finds no lines, is read by OCR
/// as the page of text it is. A chart's labels give OCR a few short words over a small
/// part of it; a manuscript's lines are read, but not surely, and it is
/// described as what it is. A reading set aside as noise took no word.
/// The lowest confidence is not weighed: one line of a typed letter is
/// read at 0.84, where the worst words of the generated bar and line
/// charts and of the flowchart are read at 0.948 or more, so a floor on it
/// would turn the letter away before those charts. Measured in
/// `docs/design/image-description.md` (`examples/describe_probe.rs`).
pub fn ocr_verdict(read: &OcrEvidence) -> DescribeVerdict {
    let sure = read
        .mean_confidence
        .is_none_or(|c| c >= MIN_OCR_TEXT_CONFIDENCE);
    if read.words >= MIN_OCR_TEXT_WORDS && read.cover >= MIN_OCR_TEXT_COVER && sure {
        DescribeVerdict::TextForOcr(TextEvidence::OcrReading {
            words: read.words,
            cover: read.cover,
        })
    } else {
        DescribeVerdict::Describe
    }
}

/// The lines of text the probe finds in `img` ([`LineMeasure`]), its grey
/// taken as the probe takes it: the mean of the channels, transparency laid
/// over white, as a page draws it.
fn lines_in(img: &DynamicImage) -> Option<LineMeasure> {
    let (w, h) = (img.width(), img.height());
    if w.min(h) < fluree_doc_pdf::route::MIN_TEXT_LINE_PX {
        return None;
    }
    let luma: Vec<u8> = match img {
        DynamicImage::ImageLuma8(b) => b.to_vec(),
        DynamicImage::ImageRgb8(b) => b
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| ((u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2])) / 3) as u8)
            .collect(),
        other => other
            .to_rgba8()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                let a = u32::from(c[3]);
                let m = (u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2])) / 3;
                ((m * a + 255 * (255 - a)) / 255) as u8
            })
            .collect(),
    };
    fluree_doc_vision::texty::measure_lines(w as usize, h as usize, &luma)
}

/// The lines of text in `pixels` as they would be sent, shrunk to
/// [`MAX_SENT_SIDE`]: what [`probe_verdict`] judges, for a caller that
/// measures the rule (`examples/describe_probe.rs`).
pub fn lines_as_sent(pixels: Pixels) -> Result<Option<LineMeasure>, String> {
    lines_within(pixels, MAX_SENT_SIDE)
}

/// As [`lines_as_sent`], shrunk to `cap` on the long side.
pub fn lines_within(pixels: Pixels, cap: u32) -> Result<Option<LineMeasure>, String> {
    Ok(lines_in(&shrunk(pixels, cap)?))
}

/// As [`prepare`], for a drawing whose text the document's own text layer
/// already holds (a chart a PDF draws in vectors): the pixel probe would
/// take its labels for text, and there is nothing OCR would read in it that
/// the layer does not, so only the floor applies, and it is described.
pub fn prepare_drawing(pixels: Pixels) -> Result<Image, Declined> {
    sendable_drawing(pixels).map(|p| p.image)
}

/// As [`sendable`], for a drawing ([`prepare_drawing`]): not probed.
pub fn sendable_drawing(pixels: Pixels) -> Result<Prepared, Declined> {
    floor(pixels.width, pixels.height)?;
    let image = encode(pixels).map_err(Declined::Unreadable)?;
    Ok(Prepared { image, lines: None })
}

/// As [`prepare`], of an image's encoded bytes (a PNG, a JPEG, a TIFF): its
/// header measured against the floor before anything is decoded, then
/// decoded within [`crate::MAX_PIXELS`]. An image cut short is not sent:
/// part of it would be blank, and a description of a blank would be the
/// decoder's, not the image's.
pub fn prepare_encoded(bytes: &[u8]) -> Result<Image, Declined> {
    sendable_encoded(bytes)?.decide(None)
}

/// As [`sendable`], of an image's encoded bytes ([`prepare_encoded`]).
pub fn sendable_encoded(bytes: &[u8]) -> Result<Prepared, Declined> {
    let h = header(bytes).map_err(Declined::Unreadable)?;
    floor(h.width, h.height)?;
    sendable_decoded(decode(bytes).map_err(Declined::Unreadable)?)
}

/// As [`prepare`], of an image decoded ([`decode`]): refused cut short.
pub fn prepare_decoded(image: Decoded) -> Result<Image, Declined> {
    sendable_decoded(image)?.decide(None)
}

/// As [`sendable`], of an image decoded ([`prepare_decoded`]).
pub fn sendable_decoded(image: Decoded) -> Result<Prepared, Declined> {
    if image.truncated {
        return Err(Declined::Unreadable(
            "the image ends before its pixels do".into(),
        ));
    }
    sendable(image.pixels)
}

/// Shrink `pixels` to [`sent_size`] and encode them as what is smaller of a
/// JPEG at [`JPEG_QUALITY`] and a PNG: a photograph comes out a JPEG, a
/// flat drawing or a logo of few colours often a PNG. An image with
/// transparency is a PNG: a JPEG would lay it over a colour of its own
/// choosing. One fully opaque is taken as colour or grey alone.
///
/// Shrunk by averaging the pixels each output pixel covers
/// ([`image::imageops::thumbnail`]): one pass over the source whatever the
/// ratio, as fast as a nearest pick and without its aliasing.
pub fn encode(pixels: Pixels) -> Result<Image, String> {
    encode_within(pixels, MAX_SENT_SIDE)
}

/// As [`encode`], shrunk to `cap` on the long side rather than
/// [`MAX_SENT_SIDE`]: what the cap was measured with
/// (`examples/describe_cost.rs`).
pub fn encode_within(pixels: Pixels, cap: u32) -> Result<Image, String> {
    encoded_image(shrunk(pixels, cap)?)
}

/// `pixels` as an image shrunk to `cap` on its long side ([`within`]): grey
/// stays grey, and RGBA all opaque becomes RGB, so it may be a JPEG.
fn shrunk(pixels: Pixels, cap: u32) -> Result<DynamicImage, String> {
    let (w, h) = (pixels.width, pixels.height);
    let (sw, sh) = within(w, h, cap.max(1));
    let bad = || "the pixels do not fill the image".to_string();
    let img = match pixels.layout {
        Layout::Luma8 => {
            DynamicImage::ImageLuma8(ImageBuffer::from_raw(w, h, pixels.data).ok_or_else(bad)?)
        }
        Layout::Rgb8 => {
            DynamicImage::ImageRgb8(ImageBuffer::from_raw(w, h, pixels.data).ok_or_else(bad)?)
        }
        Layout::Rgba8 => {
            let opaque = pixels
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[3] == u8::MAX);
            let rgba = ImageBuffer::from_raw(w, h, pixels.data).ok_or_else(bad)?;
            let img = DynamicImage::ImageRgba8(rgba);
            if opaque {
                DynamicImage::ImageRgb8(img.into_rgb8())
            } else {
                img
            }
        }
    };
    if (sw, sh) == (w, h) {
        return Ok(img);
    }
    Ok(match img {
        DynamicImage::ImageLuma8(b) => {
            DynamicImage::ImageLuma8(image::imageops::thumbnail(&b, sw, sh))
        }
        DynamicImage::ImageRgb8(b) => {
            DynamicImage::ImageRgb8(image::imageops::thumbnail(&b, sw, sh))
        }
        other => DynamicImage::ImageRgba8(image::imageops::thumbnail(&other.into_rgba8(), sw, sh)),
    })
}

/// `img` as what is smaller of a JPEG at [`JPEG_QUALITY`] and a PNG, a PNG
/// where it has transparency.
fn encoded_image(img: DynamicImage) -> Result<Image, String> {
    let png = encoded(&img, image::ImageFormat::Png)?;
    let jpeg = if img.color().has_alpha() {
        None
    } else {
        Some(encoded(&img, image::ImageFormat::Jpeg)?)
    };
    let (mime, bytes) = match jpeg {
        Some(j) if j.len() < png.len() => ("image/jpeg", j),
        _ => ("image/png", png),
    };
    Ok(Image {
        mime,
        bytes,
        width: img.width(),
        height: img.height(),
    })
}

/// `img` encoded as `format`: a JPEG at [`JPEG_QUALITY`].
fn encoded(img: &DynamicImage, format: image::ImageFormat) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    match format {
        image::ImageFormat::Jpeg => {
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
            img.write_with_encoder(enc).map_err(|e| e.to_string())?;
        }
        // Named, not chosen by `format` at run time: that links every
        // encoder the `image` crate is built with, AVIF's among them.
        _ => img
            .write_with_encoder(image::codecs::png::PngEncoder::new(&mut out))
            .map_err(|e| e.to_string())?,
    }
    Ok(out)
}

/// One image to be described, and where its description goes.
#[derive(Debug, Clone)]
pub struct Request {
    /// The figures that draw it, in reading order (`Element::figure`): its
    /// description is placed after each. Empty for an image read on its
    /// own, whose description is the whole document's.
    pub figures: Vec<String>,
    /// The name the image goes by: a placed picture's tag (`m1`), a PDF
    /// crop's name (`p3_d0`), `p0_full` for an image read on its own.
    pub image: String,
    /// Its page, for a document with pages.
    pub page: Option<usize>,
    /// What is sent.
    pub sent: Image,
    /// What it is sent with ([`prompt`]).
    pub prompt: String,
}

/// What a model answered for one [`Request`]: its text, `None` for no
/// text, or why the request failed.
pub type Answer = Result<Option<String>, String>;

/// What sends an image to a model and gives back what it wrote: a caller's,
/// since the engine makes no call. `fdoc convert --describe-images` sends
/// through its configured provider.
pub trait Describer: Sync {
    /// The model, as the caller names it, for the reading
    /// (`DescriptionReading::model`).
    fn model(&self) -> Option<String>;
    /// Describe `image` as `prompt` asks.
    fn describe(&self, image: &Image, prompt: &str) -> Answer;
}

/// What came of the requests sent.
#[derive(Debug, Clone, Default)]
pub struct Described {
    /// The descriptions kept, one after each figure drawing the image, in
    /// the order of the requests: [`DESCRIPTION`] elements, `provenance`
    /// `vlm`, each naming its figure (`Element::describes`), on its page.
    pub elements: Vec<Element>,
    /// A reading for each request, kept or dropped, for `Notes::descriptions`.
    pub readings: Vec<DescriptionReading>,
    /// Each answer dropped, by the image's name, with why: to be said on
    /// stderr, as the output says it only in its readings.
    pub dropped: Vec<(String, String)>,
}

/// Why an answer is not kept as a description, if it is not: `empty` for
/// no text or [`NOTHING`], `refused` for a model declining, `invalid` for an
/// answer longer than [`MAX_DESCRIPTION_CHARS`]. Kept, its text is one
/// paragraph: its lines and runs of spaces as single spaces, and any
/// character no format writes taken out.
pub fn kept(answer: Option<&str>) -> Result<String, &'static str> {
    let text: String = answer
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|&c| !fluree_doc_model::is_stray_control(c))
        .collect();
    let bare = text.trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace());
    if bare.is_empty() || bare.eq_ignore_ascii_case(NOTHING) {
        return Err("empty");
    }
    if refuses(&text) {
        return Err("refused");
    }
    if text.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err("invalid");
    }
    Ok(text)
}

/// Whether `text` opens as a model declining to describe: the forms the
/// models measured decline in, in English (asked to write in another
/// language, a model declines in it as often as not, and the prompt's
/// [`NOTHING`] is what catches that). A description opens with what the
/// image is, never with "I".
fn refuses(text: &str) -> bool {
    const OPENINGS: [&str; 12] = [
        "i'm sorry",
        "i am sorry",
        "sorry",
        "i can't",
        "i cannot",
        "i can not",
        "i'm unable",
        "i am unable",
        "i'm not able",
        "i am not able",
        "unable to",
        "as an ai",
    ];
    let lower = text.trim_start().to_lowercase().replace('\u{2019}', "'");
    OPENINGS.iter().any(|o| lower.starts_with(o))
}

/// Settle the `answers` to the `requests` sent, one for one, written by
/// `model`: each kept becomes a description after each figure drawing its
/// image ([`Described::elements`]), each, kept or not, a reading. A request
/// answered with an error is a reading dropped as `failed`, as an empty or
/// a refused one is: a description is added to a document, never in place
/// of its own text, so a document whose descriptions failed is still the
/// document, and says why its readings did.
///
/// A request with no answer (`answers` shorter than `requests`) is dropped
/// as `failed`, not passed over: its reading says it was sent and nothing
/// came back. Answers past the requests are ignored.
pub fn settle(requests: Vec<Request>, answers: Vec<Answer>, model: Option<String>) -> Described {
    let mut out = Described::default();
    let mut answers = answers.into_iter();
    for r in requests {
        let answer = answers
            .next()
            .unwrap_or_else(|| Err("no answer came back for it".to_string()));
        let got = match answer {
            Ok(text) => kept(text.as_deref()).map_err(str::to_string),
            Err(e) => Err(format!("failed: {e}")),
        };
        let dropped = got.as_ref().err().map(|why| {
            // The reading names why in a word; stderr says it whole.
            why.split(':').next().unwrap_or(why).to_string()
        });
        if let Err(why) = &got {
            out.dropped.push((r.image.clone(), why.clone()));
        }
        out.readings.push(DescriptionReading {
            figure: r.figures.first().cloned(),
            image: Some(r.image.clone()),
            page: r.page,
            time: None,
            model: model.clone(),
            prompt: PROMPT_NAME.to_string(),
            sent: r.sent.sent(),
            dropped,
        });
        let Ok(text) = got else { continue };
        let described = |figure: Option<String>| Element {
            page: r.page.unwrap_or(0),
            ..Element::description(text.clone(), figure, "vlm")
        };
        if r.figures.is_empty() {
            out.elements.push(described(None));
        } else {
            out.elements
                .extend(r.figures.iter().map(|f| described(Some(f.clone()))));
        }
    }
    out
}

/// Send each of `requests` through `describer`, one after the other, and
/// settle the answers ([`settle`]). A caller that sends several at once
/// sends them its own way and calls [`settle`].
pub fn describe_with(requests: Vec<Request>, describer: &dyn Describer) -> Described {
    let answers = requests
        .iter()
        .map(|r| describer.describe(&r.sent, &r.prompt))
        .collect();
    settle(requests, answers, describer.model())
}

/// Place `descriptions` in `elements`: each right after the last element of
/// the figure it describes (`Element::describes`), or, where no element
/// draws it, or it describes no figure (an image read on its own), after
/// the last element of its page or of any page before it. Several after one
/// figure keep their order. Each is named `desc-<n>`, in order, so the
/// elements around them keep their ids.
///
/// A placed picture's description is not placed here but with the text
/// read in it (`ImagesRead::read`, [`crate::place_after_figures`]), after
/// that text.
pub fn place(elements: &mut Vec<Element>, descriptions: Vec<Element>) {
    if descriptions.is_empty() {
        return;
    }
    let mut last_of: std::collections::HashMap<&str, usize> = Default::default();
    let mut last_on: std::collections::BTreeMap<usize, usize> = Default::default();
    for (i, e) in elements.iter().enumerate() {
        if let Some(f) = &e.figure {
            last_of.insert(f.as_str(), i + 1);
        }
        last_on.insert(e.page, i + 1);
    }
    // Before the first element of a later page, never inside an earlier one.
    let mut upto = 0usize;
    for at in last_on.values_mut() {
        upto = upto.max(*at);
        *at = upto;
    }
    let mut placed: Vec<(usize, usize, Element)> = descriptions
        .into_iter()
        .enumerate()
        .map(|(i, mut d)| {
            d.id = format!("desc-{:05}", i + 1);
            let at = d
                .describes
                .as_deref()
                .and_then(|f| last_of.get(f.as_str()).copied())
                .unwrap_or_else(|| {
                    last_on
                        .range(..=d.page)
                        .next_back()
                        .map_or(0, |(_, at)| *at)
                });
            (at, i, d)
        })
        .collect();
    placed.sort_by_key(|(at, i, _)| (*at, *i));
    let mut out = Vec::with_capacity(elements.len() + placed.len());
    let mut placed = placed.into_iter().peekable();
    for (i, e) in std::mem::take(elements).into_iter().enumerate() {
        while let Some((_, _, d)) = placed.next_if(|(at, ..)| *at == i) {
            out.push(d);
        }
        out.push(e);
    }
    out.extend(placed.map(|(_, _, d)| d));
    *elements = out;
}

/// What [`picture_requests`] gives.
#[derive(Debug, Default)]
pub struct PictureRequests {
    /// The pictures to describe, in the order they are first drawn.
    pub requests: Vec<Request>,
    /// The pictures not sent, each by its name, with why.
    pub declined: Vec<(String, Declined)>,
}

/// The requests to describe the pictures a document places in its flow
/// (`media`): each image once, however many figures draw it, read one at a
/// time by `bytes` from the part the file holds it under
/// ([`fluree_doc_model::read_pictures`], within
/// [`fluree_doc_model::Allowance::DOCUMENT`] of decoding), prepared
/// ([`sendable_encoded`]), decided by its OCR reading where `ocr` holds
/// one under the picture's name (`m1`), else by the lines probe
/// ([`Prepared::decide`]), and charged to `options.allowance`. An image the
/// file does not hold is not sent and not listed: the reading of the
/// pictures lists it already.
pub fn picture_requests(
    media: Vec<Media>,
    bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    ocr: &std::collections::HashMap<String, OcrEvidence>,
    options: &Options,
) -> PictureRequests {
    struct Preparer<'a> {
        left: Allowance,
        /// The picture being read, by tag.
        current: String,
        /// The pictures whose bytes are no image this crate decodes.
        unsupported: std::collections::HashSet<String>,
        /// What OCR read in each picture, by its name.
        ocr: &'a std::collections::HashMap<String, OcrEvidence>,
    }
    impl PictureReader for Preparer<'_> {
        type Reading = Result<Image, Declined>;
        fn ready(&mut self, picture: &Picture) -> bool {
            self.current = picture.tag();
            !self.left.is_spent()
        }
        fn pixels(&mut self, image: &[u8]) -> Result<u64, String> {
            header(image)
                .map(|h| u64::from(h.width) * u64::from(h.height))
                .inspect_err(|_| {
                    if image.len() >= fluree_doc_pdf::image::Format::SNIFFED
                        && fluree_doc_pdf::image::Format::sniff(image).is_none()
                    {
                        self.unsupported.insert(self.current.clone());
                    }
                })
        }
        fn read(&mut self, _: &Picture, image: &[u8]) -> Result<Self::Reading, String> {
            let read = self.ocr.get(&self.current);
            Ok(sendable_encoded(image)
                .and_then(|p| p.decide(read))
                .and_then(|img| self.left.take(img)))
        }
    }
    let mut preparer = Preparer {
        left: options.allowance,
        current: String::new(),
        unsupported: Default::default(),
        ocr,
    };
    let reads = fluree_doc_model::read_pictures(
        media,
        bytes,
        &mut preparer,
        fluree_doc_model::Allowance::DOCUMENT,
    );
    let prompt = prompt(options.language.as_deref());
    let mut out = PictureRequests::default();
    for (picture, r) in reads.read {
        let figures = picture.figures().into_iter().map(str::to_string).collect();
        match r {
            Ok(sent) => out.requests.push(Request {
                figures,
                image: picture.tag(),
                page: None,
                sent,
                prompt: prompt.clone(),
            }),
            Err(why) => out.declined.push((picture.tag(), why)),
        }
    }
    for (picture, why) in reads.unread {
        let why = match why {
            Unread::NotInPackage => continue,
            Unread::NotAsked | Unread::PastAllowance => Declined::PastAllowance,
            Unread::Failed(e) if preparer.unsupported.contains(&picture.tag()) => {
                Declined::Unsupported(e)
            }
            Unread::Failed(e) => Declined::Unreadable(e),
        };
        out.declined.push((picture.tag(), why));
    }
    out
}

/// The request to describe an image read on its own (a PNG, a JPEG, a
/// TIFF given as the document), named `p0_full` as its page is, from the
/// image as prepared before it was read ([`sendable_encoded`]): decided by
/// its OCR reading where OCR read it (`ocr`), else by the lines probe
/// ([`Prepared::decide`]).
pub fn image_request(
    prepared: Prepared,
    ocr: Option<&OcrEvidence>,
    options: &Options,
) -> Result<Request, Declined> {
    let mut left = options.allowance;
    let sent = left.take(prepared.decide(ocr)?)?;
    Ok(Request {
        figures: Vec::new(),
        image: "p0_full".into(),
        page: Some(0),
        sent,
        prompt: prompt(options.language.as_deref()),
    })
}

/// The request to describe a crop of a page (a PDF's figure, cut from its
/// render), named `name`, its description placed after each of `figures`:
/// prepared as a drawing where the page's text layer holds its text
/// (`drawing`, [`prepare_drawing`]), else as any picture, decided by OCR's
/// reading of it where OCR read it (`ocr`,
/// [`OcrEvidence::of_region`]), else by the lines probe
/// ([`Prepared::decide`]); and charged to `left`, what the document has
/// left to send.
#[allow(clippy::too_many_arguments)]
pub fn crop_request(
    name: &str,
    page: usize,
    figures: Vec<String>,
    pixels: Pixels,
    drawing: bool,
    ocr: Option<&OcrEvidence>,
    options: &Options,
    left: &mut Allowance,
) -> Result<Request, Declined> {
    let sent = if drawing {
        prepare_drawing(pixels)
    } else {
        sendable(pixels)?.decide(ocr)
    }?;
    Ok(Request {
        figures,
        image: name.to_string(),
        page: Some(page),
        sent: left.take(sent)?,
        prompt: prompt(options.language.as_deref()),
    })
}

/// Whether `e` is a description: kept by [`crate::place_after_figures`] as
/// what it is, where a reading's other elements are read as paragraphs.
pub(crate) fn is_description(e: &Element) -> bool {
    e.kind == DESCRIPTION
}

#[cfg(test)]
mod tests;
