//! What a recording is, read from its container without decoding a sample:
//! the container, its tracks and their codecs, its duration.
//!
//! Each container is read by hand, from the bytes already in memory. What
//! is read is small (a format chunk, a movie header, a track list, a clock
//! at each end), and a parser of a few hundred lines over a checked cursor
//! ([`crate::bytes::Cursor`]) bounds every read and allocates nothing a
//! file's own sizes ask for: a size past the end is read as what the file
//! holds, and every walk is bounded by the bytes there and by
//! [`MAX_STEPS`]. The crates that read these containers are either under
//! the MPL (`symphonia`, `mp4parse`), read one format each, or decode.

use std::fmt;

pub(crate) mod aiff;
mod asf;
pub(crate) mod bmff;
pub(crate) mod ebml;
pub(crate) mod flac;
mod flv;
pub(crate) mod mpeg_audio;
pub(crate) mod mpeg_ts;
pub(crate) mod ogg;
pub(crate) mod riff;

/// The most elements (boxes, chunks, pages, tags, packets) a reading walks
/// in one file: a bound on its time whatever the file's structure, far
/// past what a recording holds (a box per sample is not how files are
/// written).
pub const MAX_STEPS: usize = 4_000_000;

/// The most tracks kept of one file: more are not listed.
pub const MAX_TRACKS: usize = 64;

/// A container this crate reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum Container {
    /// RIFF WAVE, and its 64-bit forms RF64 and BW64.
    Wav,
    /// AIFF and AIFF-C.
    Aiff,
    /// MPEG audio frames: MP3, MP2, MP1.
    MpegAudio,
    /// AAC in ADTS frames (`.aac`).
    Adts,
    Flac,
    /// Ogg: Opus, Vorbis, FLAC, Speex; Theora video.
    Ogg,
    /// ISO base media: MP4, M4A, M4V.
    Mp4,
    /// QuickTime: `.mov`, with or without a file-type box.
    QuickTime,
    /// 3GPP and 3GPP2.
    ThreeGpp,
    /// Matroska (`.mkv`, `.mka`).
    Matroska,
    WebM,
    Avi,
    /// MPEG transport stream (`.ts`, `.m2ts`).
    MpegTs,
    /// MPEG program stream (`.mpg`, `.vob`).
    MpegPs,
    Flv,
    /// ASF: `.wmv`, `.wma`, `.asf`.
    Asf,
}

impl Container {
    /// Its name, as a person knows it.
    pub fn name(self) -> &'static str {
        match self {
            Container::Wav => "WAV",
            Container::Aiff => "AIFF",
            Container::MpegAudio => "MPEG audio",
            Container::Adts => "AAC (ADTS)",
            Container::Flac => "FLAC",
            Container::Ogg => "Ogg",
            Container::Mp4 => "MP4",
            Container::QuickTime => "QuickTime",
            Container::ThreeGpp => "3GP",
            Container::Matroska => "Matroska",
            Container::WebM => "WebM",
            Container::Avi => "AVI",
            Container::MpegTs => "MPEG transport stream",
            Container::MpegPs => "MPEG program stream",
            Container::Flv => "Flash Video",
            Container::Asf => "ASF (Windows Media)",
        }
    }
}

impl fmt::Display for Container {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Audio,
    Video,
}

/// One track of sound or pictures. Subtitle, data and timecode tracks are
/// not listed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Track {
    pub kind: TrackKind,
    /// The codec by its common name (`H.264`, `AAC`, `Opus`) where the
    /// container's identifier is one this crate knows; else that
    /// identifier as the file writes it (a four-character code, a
    /// Matroska codec ID).
    pub codec: String,
    /// What the container tells it by: an ISO base media file's track ID,
    /// a Matroska track number, a transport stream's PID, an AVI stream's
    /// index. `None` where it tells none, or this crate does not read it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    /// Its language as declared (`eng`, `en-GB`), by a container that
    /// states languages (MP4, QuickTime, Matroska, WebM, transport stream);
    /// `None` where none is, or it names no language (`und`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Its name, as its container gives it: `Director's commentary`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its container flags it as the one a player takes unasked.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

impl Track {
    /// A track of which its container tells nothing but its codec.
    pub fn new(kind: TrackKind, codec: String) -> Self {
        Track {
            kind,
            codec,
            id: None,
            language: None,
            name: None,
            default: false,
        }
    }

    /// The same, told by `id`.
    pub(crate) fn with_id(self, id: u64) -> Self {
        Track {
            id: Some(id),
            ..self
        }
    }

    /// The same, in the language declared as `language`, where it names one.
    pub(crate) fn with_language(self, language: Option<String>) -> Self {
        Track {
            language: language.filter(|l| crate::subtitles::lang::key(l).is_some()),
            ..self
        }
    }

    /// The track as a person would tell it from another: `AAC, eng,
    /// "Commentary", default`.
    pub fn describe(&self) -> String {
        let mut said = vec![self.codec.clone()];
        said.push(
            self.language
                .clone()
                .unwrap_or_else(|| "no language".into()),
        );
        said.extend(self.name.as_ref().map(|n| format!("{n:?}")));
        said.extend(self.default.then(|| "default".to_string()));
        said.join(", ")
    }
}

/// What a recording's container says of it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Probe {
    pub container: Container,
    pub tracks: Vec<Track>,
    /// As the container states it, or as its frames, pages or clocks time
    /// it where it states none; `None` where neither tells, and where what
    /// it states is zero. A file cut short may state more than it holds.
    pub duration_ms: Option<u64>,
    /// The file's size.
    pub bytes: u64,
}

impl Probe {
    pub fn has_video(&self) -> bool {
        self.tracks.iter().any(|t| t.kind == TrackKind::Video)
    }

    pub fn has_audio(&self) -> bool {
        self.tracks.iter().any(|t| t.kind == TrackKind::Audio)
    }

    /// Its sound tracks, in the container's order.
    pub fn audio_tracks(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(|t| t.kind == TrackKind::Audio)
    }

    /// The sound track read, and its place among [`Probe::audio_tracks`],
    /// from 0: the `nth`, else the first its container flags as the
    /// default, else the first.
    pub fn audio_track(&self, nth: Option<usize>) -> Option<(usize, &Track)> {
        let mut all = self.audio_tracks().enumerate();
        match nth {
            Some(n) => all.nth(n),
            None => all
                .find(|(_, t)| t.default)
                .or_else(|| self.audio_tracks().next().map(|t| (0, t))),
        }
    }

    /// The place among [`Probe::audio_tracks`] of the track in `language`
    /// (compared as [`crate::subtitles::same_language`] does): the first
    /// flagged as the default, else the first.
    pub fn audio_in(&self, language: &str) -> Option<usize> {
        let spoken = |t: &Track| {
            t.language
                .as_deref()
                .is_some_and(|l| crate::subtitles::same_language(l, language))
        };
        let all = || self.audio_tracks().enumerate().filter(|(_, t)| spoken(t));
        all()
            .find(|(_, t)| t.default)
            .or_else(|| all().next())
            .map(|(n, _)| n)
    }
}

/// A file taken for a container that its reading cannot make sense of:
/// why, in words for the person who sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreadable(String);

impl Unreadable {
    pub(crate) fn new(why: impl Into<String>) -> Self {
        Unreadable(why.into())
    }

    pub fn why(&self) -> &str {
        &self.0
    }
}

/// The container `data` is, by its content alone, if it is audio or video
/// this crate reads.
///
/// Signatures only other formats do not share: a WebP image is RIFF and a
/// HEIF or AVIF image, or a camera raw file, is an ISO base media file, and
/// none of them is taken; MPEG audio and ADTS, which have no signature but
/// a sync word, are taken when one frame is followed by another, or an ID3
/// tag opens the file; a transport stream when five packets in a row are in
/// sync.
pub fn sniff(data: &[u8]) -> Option<Container> {
    riff::sniff(data)
        .or_else(|| aiff::sniff(data))
        .or_else(|| flac::sniff(data))
        .or_else(|| ogg::sniff(data))
        .or_else(|| ebml::sniff(data))
        .or_else(|| asf::sniff(data))
        .or_else(|| flv::sniff(data))
        .or_else(|| bmff::sniff(data))
        .or_else(|| mpeg_ts::sniff(data))
        .or_else(|| mpeg_audio::sniff(data))
}

/// What a file of `container` (as [`sniff`] found it) holds.
pub fn probe_as(data: &[u8], container: Container) -> Result<Probe, Unreadable> {
    let p = match container {
        Container::Wav => riff::wav(data),
        Container::Avi => riff::avi(data),
        Container::Aiff => aiff::probe(data),
        Container::Flac => flac::probe(
            data,
            if data.starts_with(b"fLaC") {
                0
            } else {
                mpeg_audio::start(data)
            },
        ),
        Container::MpegAudio => mpeg_audio::mpeg(data),
        Container::Adts => mpeg_audio::adts(data),
        Container::Ogg => ogg::probe(data),
        Container::Mp4 | Container::QuickTime | Container::ThreeGpp => bmff::probe(data, container),
        Container::Matroska | Container::WebM => ebml::probe(data, container),
        Container::MpegTs => mpeg_ts::ts(data),
        Container::MpegPs => mpeg_ts::ps(data),
        Container::Flv => flv::probe(data),
        Container::Asf => asf::probe(data),
    }?;
    if p.tracks.is_empty() {
        return Err(Unreadable::new("it names no audio or video track"));
    }
    // A duration of zero is none stated: an ASF broadcast, a Matroska file
    // written before its end, an AIFF header with no frames counted. Taken
    // as a length, it would have every time the model gives dropped as past
    // the end.
    Ok(Probe {
        duration_ms: p.duration_ms.filter(|&d| d > 0),
        ..p
    })
}
