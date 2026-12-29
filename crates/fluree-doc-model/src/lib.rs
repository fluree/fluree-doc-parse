//! Source-agnostic document model and emitters.
//!
//! A parser's only job is to produce [`Element`]s; Markdown, XHTML, DoCO
//! JSON-LD and the plain-text projection all follow from them. Keeping this
//! crate free of any source-format dependency is what lets a Markdown or
//! DOCX consumer avoid compiling a PDF engine.

pub mod budget;
pub mod charset;
pub mod doco;
pub mod element;
pub mod emit;
pub mod geom;
pub mod join;
pub mod marks;
pub mod media;
pub mod merges;
pub mod message;
pub mod outline;
#[cfg(any(test, feature = "test-util"))]
pub mod scaling;
pub mod symbols;

pub use doco::{to_doco, to_text, to_text_into, write_doco, DocoOptions};
pub use element::{
    is_past_limit, is_stray_control, past_limit_reason, xsd_date_time, xsd_temporal, Attachment,
    Datum, DescriptionReading, DocumentInfo, Element, FrameReading, GroupOccurrence, Link, Notes,
    OcrReading, ParseWarning, Sent, SubtitleReading, Target, TimeSpan, TrackSpan,
    TranscriptionReading, Turn, UnreadImage, UnreadPage, UnreadRegion, DESCRIPTION,
    PAST_MEMORY_LIMIT, PAST_PAGE_LIMIT, PAST_WORK_LIMIT,
};
pub use emit::{
    to_markdown, to_markdown_with, to_markdown_with_options, to_xhtml, to_xhtml_with,
    MarkdownOptions, MdLinks,
};
pub use geom::{BBox, PageSize};
pub use media::{
    pictures, read_pictures, stored_size, under_model_floor, Allowance, Media, MediaSource,
    Picture, PictureReader, PictureReads, Unread, MIN_LONG_SIDE_PX, MIN_SHORT_SIDE_PX,
};
pub use merges::{denormalize, Merges};
pub use message::{Mailbox, Message};

/// `bytes` with their `%XX` escapes decoded, as a URL or a mail header writes
/// the bytes it cannot hold; a `%` that escapes nothing is kept.
pub fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let hex = |at: usize| (*bytes.get(at)? as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if let (b'%', Some(h), Some(l)) = (bytes[i], hex(i + 1), hex(i + 2)) {
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// The SHA-256 of some bytes, as lowercase hex: how a document and each file
/// it carries are identified, whatever they are named.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
