//! Audio and video to DoCO-typed document elements, through one call to a
//! multimodal model.
//!
//! A recording has no text to read; a model listens to it and watches it.
//! The library makes no network call: it reads the recording's container,
//! without decoding a sample ([`probe()`]), decides what to send and asks
//! for it ([`request()`]: the media type to declare, the prompt, the schema
//! of the answer, and whether it all fits one inline request), and reads
//! the answer a caller brings back ([`place`]): speech as turns, one
//! `doco:Paragraph` each with its speaker and span as a caption file's are
//! (`fluree-doc-transcript`); for a video, the text shown on the screen as
//! timed paragraphs marked `on_screen`, and, asked for
//! ([`Options::describe_shots`]), each shot's description as a timed
//! `doc:Description`; all on one timeline in time order. [`read`] does the
//! three with a caller's [`Model`].
//!
//! A recording can also be heard on this machine, by a local speech
//! engine such as Whisper, with no model called ([`hear`]): its speech
//! only, as turns that name no speaker.
//!
//! ```no_run
//! use fluree_doc_media::{read, Model, Options, Request};
//! struct Provider;
//! impl Model for Provider {
//!     fn name(&self) -> Option<&str> { Some("gemini-2.5-flash") }
//!     fn answer(&self, media: &[u8], request: &Request) -> Result<String, String> {
//!         // Send `media` inline as `request.mime`, then `request.prompt`,
//!         // asking for JSON that follows `request.schema`.
//!         # let _ = (media, request);
//!         unimplemented!()
//!     }
//! }
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let bytes = std::fs::read("talk.mp3")?;
//! let reading = read(&bytes, &Options::default(), &Provider)?;
//! println!("{} elements", reading.elements.len());
//! # Ok(())
//! # }
//! ```

mod answer;
mod bytes;
pub mod hear;
mod probe;
mod request;
mod screen;
mod split;
pub mod subtitles;

pub use answer::{
    parse_time, place, Reading, CLAMPED_TO_DURATION, EMPTY_TEXT, END_BEFORE_START,
    END_TOLERANCE_MS, ENTRY_TOO_LONG, INVALID_ENTRY, INVALID_TIME, MAX_ANSWER_BYTES, MAX_ENTRIES,
    MAX_ENTRY_CHARS, MAX_SPEAKER_CHARS, NOT_ASKED, OVERLAPPING_SPEECH, PART_NOT_READ,
    PAST_DURATION, PAST_ENTRY_LIMIT, REPEATED_KEY,
};
pub use probe::{
    probe_as, sniff, Container, Probe, Track, TrackKind, Unreadable, MAX_STEPS, MAX_TRACKS,
};
pub use request::{
    mime, request, Options, Request, AUDIO_TOKENS_PER_SECOND, DEFAULT_MAX_DURATION_MS,
    DEFAULT_MAX_VIDEO_DURATION_MS, ENVELOPE_BYTES, MAX_OUTPUT_TOKENS, MAX_REQUEST_BYTES,
    VIDEO_TOKENS_PER_SECOND,
};
pub use screen::{legible, merge_screen_text, MIN_CONFIDENCE};
pub use split::{
    frame_figure, frame_part, held_ms, one_sound_track, read_split, segment, sendable, split,
    split_with, time_frame_readings, Cut, Decoder, Frame, FrameOptions, FrameReport, Kept, Part,
    Split, SplitOptions, DEFAULT_MAX_SPLIT_DURATION_MS, MAX_PACKETS, MAX_PARTS, TEXT_FRAMES,
    THRESHOLD, VIDEO_SOUND_PART_MS,
};

use std::fmt;

/// The extensions audio and video files go by. `.ts` is not one: it names
/// TypeScript source more often than a transport stream, which is told by
/// its content.
pub const EXTENSIONS: &[&str] = &[
    "wav", "wave", "aif", "aiff", "aifc", "mp3", "mp2", "aac", "m4a", "m4b", "flac", "ogg", "oga",
    "opus", "mka", "weba", "wma", "mp4", "m4v", "mov", "qt", "3gp", "3g2", "mkv", "webm", "avi",
    "m2ts", "mts", "mpg", "mpeg", "vob", "flv", "wmv", "asf", "ogv",
];

/// The media types audio and video files are registered or commonly sent
/// under.
pub const MEDIA_TYPES: &[&str] = &[
    "audio/wav",
    "audio/x-wav",
    "audio/wave",
    "audio/vnd.wave",
    "audio/aiff",
    "audio/x-aiff",
    "audio/mpeg",
    "audio/mp3",
    "audio/aac",
    "audio/x-aac",
    "audio/mp4",
    "audio/m4a",
    "audio/x-m4a",
    "audio/flac",
    "audio/x-flac",
    "audio/ogg",
    "audio/opus",
    "audio/webm",
    "audio/x-matroska",
    "audio/x-ms-wma",
    "video/mp4",
    "video/quicktime",
    "video/mov",
    "video/3gpp",
    "video/3gpp2",
    "video/webm",
    "video/x-matroska",
    "video/x-msvideo",
    "video/avi",
    "video/mp2t",
    "video/mpeg",
    "video/mpg",
    "video/x-flv",
    "video/x-ms-wmv",
    "video/wmv",
    "video/x-ms-asf",
    "video/ogg",
];

/// A caller's multimodal model: given the recording's bytes and the
/// [`Request`] the engine made for them, the model's answer, its text as
/// the model wrote it. The library sends nothing itself.
pub trait Model {
    /// The model as the caller names it (`gemini-2.5-flash`), recorded
    /// with the reading.
    fn name(&self) -> Option<&str>;
    /// Send `media` inline, declared as [`Request::mime`], then
    /// [`Request::prompt`], asking for JSON that follows
    /// [`Request::schema`], and return the text answered; or why no answer
    /// came (an answer cut short is no answer).
    fn answer(&self, media: &[u8], request: &Request) -> Result<String, String>;
}

/// Why a recording was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    /// Not audio or video this crate reads.
    NotMedia,
    /// Taken for `container`, and not readable as one.
    Unreadable { container: Container, why: String },
    /// Read, and of no type the provider takes.
    NotSendable { container: Container, why: String },
    /// Its container states no duration, and nothing in it times it: what
    /// a request costs is bounded by its duration, so it is not sent.
    NoDuration { container: Container },
    /// Longer than [`Options::max_duration_ms`].
    TooLong { duration_ms: u64, limit_ms: u64 },
    /// Longer than [`SplitOptions::max_duration_ms`]: too long to be read
    /// in parts.
    TooLongToSplit { duration_ms: u64, limit_ms: u64 },
    /// Its request would be past [`Options::max_request_bytes`].
    TooLarge { request_bytes: u64, limit: u64 },
    /// A video not cut into segments at its keyframes ([`segment`]): its
    /// container or codecs are not rewritten here, or its keyframes are
    /// further apart than one segment may be. Its sound can still be read
    /// in parts ([`split()`]).
    NotSegmented { container: Container, why: String },
    /// The model gave no answer.
    Model(String),
    /// The model's answer is no reading: not JSON, or no list of turns.
    Answer(String),
    /// Not heard by a local speech engine ([`hear`]): no sound, a container
    /// or codec not decoded here, too long, or the engine failed.
    NotHeard { container: Container, why: String },
    /// The recording's subtitles, or a subtitle file, could not be read
    /// into turns: why.
    Subtitles(String),
}

fn megabytes(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1e6)
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MediaError::NotMedia => f.write_str("not an audio or video file this reader reads"),
            MediaError::Unreadable { container, why } => write!(f, "an unreadable {container} file: {why}"),
            MediaError::NotSendable { container, why } => write!(f, "{container}: {why}"),
            MediaError::NoDuration { container } => write!(
                f,
                "{container}: its duration cannot be read from its container, and a recording is only \
                 sent to a model with its cost bounded by its length; remux it (to MP4 or WebM, say)"
            ),
            MediaError::TooLong { duration_ms, limit_ms } => write!(
                f,
                "the recording lasts {}, past the {} one model call is given (a transcript longer than \
                 that risks being cut short); read it in parts (`fdoc convert` does on its own past the \
                 limit, through `fluree_doc_media::split`), or raise the limit",
                request::clock(*duration_ms),
                request::clock(*limit_ms)
            ),
            MediaError::TooLongToSplit { duration_ms, limit_ms } => write!(
                f,
                "the recording lasts {}, past the {} a recording is read in parts up to (each part \
                 is one model call); cut it shorter, or raise the limit",
                request::clock(*duration_ms),
                request::clock(*limit_ms)
            ),
            MediaError::TooLarge { request_bytes, limit } => write!(
                f,
                "its request would be {}, past the {} a model takes inline (the file is sent \
                 base64-encoded, four bytes for three); read it in parts under the limit (`fdoc convert` \
                 does on its own past the limit, through `fluree_doc_media::split`), or send it \
                 through the provider's file API: this library uploads nothing",
                megabytes(*request_bytes),
                megabytes(*limit)
            ),
            MediaError::NotSegmented { container, why } => write!(
                f,
                "{container}: not cut into segments at its keyframes: {why}"
            ),
            MediaError::Model(why) => write!(f, "the model gave no reading: {why}"),
            MediaError::Answer(why) => write!(f, "the model's answer is no reading of the recording: {why}"),
            MediaError::NotHeard { container, why } => write!(f, "{container}: not heard: {why}"),
            MediaError::Subtitles(why) => write!(f, "the subtitles are not read: {why}"),
        }
    }
}

impl std::error::Error for MediaError {}

/// What the recording `data` holds, read from its container: refused as
/// [`MediaError::NotMedia`] where [`sniff`] does not take it, as
/// [`MediaError::Unreadable`] where its container cannot be read.
pub fn probe(data: &[u8]) -> Result<Probe, MediaError> {
    let container = sniff(data).ok_or(MediaError::NotMedia)?;
    probe_as(data, container).map_err(|u| MediaError::Unreadable {
        container,
        why: u.why().to_string(),
    })
}

/// Read the recording `data` with `model`: [`sendable`] (an AIFF rewrapped
/// as WAV), [`request()`], one call to `model`, [`place`].
pub fn read(data: &[u8], options: &Options, model: &dyn Model) -> Result<Reading, MediaError> {
    let (data, probe) = sendable(data)?;
    let request = request(&probe, options)?;
    let answer = model.answer(&data, &request).map_err(MediaError::Model)?;
    place(&probe, &request, &answer, model.name())
}
