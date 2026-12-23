//! A recording cut by the engine rather than sent whole: its sound
//! separated and cut into parts each a model takes inline, and, for a
//! video, its frames at its shot changes, each a picture placed at its time.
//!
//! [`split`] does the cutting without a network call and without decoding
//! anything; [`split_with`] is given an ffmpeg to decode with, which the
//! frames need, and the sound only where no model takes its codec:
//!
//! - **The sound** of a video is copied out of its container into a file
//!   of its own codec ([`audio`]): AAC as ADTS, Opus and Vorbis as Ogg, MP3
//!   as its frames, FLAC as FLAC, PCM as WAV. A codec no provider takes
//!   (AC-3, DTS, WMA…) is decoded by ffmpeg into FLAC, 16 kHz and mono,
//!   what a model hears; without one, [`Split::audio_left_out`] says why it
//!   is missing. The sound, or a recording that is sound alone, is then cut into
//!   [`Part`]s at its frames' boundaries, each under the inline request limit
//!   ([`Options::max_request_bytes`]) and [`Options::max_duration_ms`], each
//!   with its offset: what the model times in a part is put back on the
//!   whole's timeline ([`Split::place`]), and a turn a part's end cut goes
//!   on in the next part's first turn when the same speaker goes on.
//! - **The frames** of a video are chosen as ffmpeg decodes it
//!   ([`frames`](self::frames)): one at each change of picture, at least one
//!   a minute, at most one every five seconds, each kept frame a JPEG at
//!   most 768 pixels on its long side. Each is placed as a
//!   `doco:Figure` at its time; the text it shows and its description are
//!   read as any document's placed pictures are ([`Split::media`],
//!   [`Split::frame_bytes`]), and [`time_frame_readings`] puts what was read
//!   at the frame's time.
//!
//! Speaker labels are each part's: a model hears one part at a time, so an
//! unnamed "Speaker 2" of one part need not be the "Speaker 2" of the next.
//! A name the recording says is the same in every part.

mod audio;
mod avi;
mod avi_write;
pub(crate) mod bmff;
mod chunk;
pub(crate) mod demux;
mod flv;
mod frames;
pub(crate) use frames::input;
pub(crate) mod mkv;
mod mp4_write;
mod ogg;
mod segment;
mod ts;
mod webm;

pub use demux::MAX_PACKETS;
pub use frames::{Frame, FrameOptions, FrameReport, Kept, TEXT_FRAMES, THRESHOLD};
pub use segment::{one_sound_track, segment};

use crate::answer::{place_parts, PartAnswer, Reading};
use crate::probe::{probe_as, Container, Probe};
use crate::request::{request, Options, Request};
use crate::{probe, MediaError, Model};
pub(crate) use chunk::Holes;
use fluree_doc_ffmpeg::{Ffmpeg, Track as FfmpegTrack};
use fluree_doc_model::{Element, FrameReading, Media, MediaSource, TimeSpan, DESCRIPTION};
use std::path::Path;

/// The longest recording split by default: four hours, sixteen parts of
/// fifteen minutes or more. A part's answer is bounded as one call's is;
/// this bounds how many calls one recording makes.
pub const DEFAULT_MAX_SPLIT_DURATION_MS: u64 = 4 * 60 * 60 * 1000;

/// The most parts one recording is cut into: past it, the recording is
/// refused, as one too costly to read.
pub const MAX_PARTS: usize = 64;

/// How long a part of a video's sound lasts, in milliseconds, unless
/// [`SplitOptions::max_part_ms`] says: a minute.
///
/// A model's times drift over a long sound: over twelve minutes sent at
/// once, its turns came out up to two minutes early, whatever the file they
/// were sent in, where the same sound as a video was timed within a second.
/// They are then put beside the wrong frames. Cut into parts, each part's
/// times start again at its offset: the error stayed within 1 s in parts of
/// a minute, 4 s in parts of two, 13 s in parts of four
/// (`docs/design/ffmpeg.md`).
pub const VIDEO_SOUND_PART_MS: u64 = 60_000;

/// What [`split`] cuts, and the bounds on it.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SplitOptions {
    /// What each part's request may be: [`Options::max_request_bytes`] and
    /// [`Options::max_duration_ms`] bound each part.
    pub request: Options,
    /// Which frames are kept.
    pub frames: FrameOptions,
    /// The longest recording split ([`DEFAULT_MAX_SPLIT_DURATION_MS`]).
    pub max_duration_ms: u64,
    /// The sound track read, by its place among the recording's
    /// ([`Probe::audio_tracks`], from 0). `None`, the one its container
    /// flags as the default, else the first ([`Probe::audio_track`]). The
    /// others are in no part and no segment.
    pub audio_track: Option<usize>,
    /// Look for frames in a video. On by default.
    pub pictures: bool,
    /// The longest a part lasts, in milliseconds, under what one request
    /// may hold. `None`, the request's bound alone, but for a video's sound:
    /// parts of [`VIDEO_SOUND_PART_MS`], longer where they would be too many.
    pub max_part_ms: Option<u64>,
}

impl Default for SplitOptions {
    fn default() -> Self {
        SplitOptions {
            request: Options::default(),
            frames: FrameOptions::default(),
            audio_track: None,
            max_duration_ms: DEFAULT_MAX_SPLIT_DURATION_MS,
            pictures: true,
            max_part_ms: None,
        }
    }
}

impl SplitOptions {
    /// The same, each part's request bounded by `request`.
    pub fn with_request(self, request: Options) -> Self {
        SplitOptions { request, ..self }
    }

    /// The same, frames kept by `frames`.
    pub fn with_frames(self, frames: FrameOptions) -> Self {
        SplitOptions { frames, ..self }
    }

    /// The same, the sound track `nth` read ([`SplitOptions::audio_track`]).
    pub fn with_audio_track(self, nth: Option<usize>) -> Self {
        SplitOptions {
            audio_track: nth,
            ..self
        }
    }

    /// The same, frames looked for or not.
    pub fn with_pictures(self, pictures: bool) -> Self {
        SplitOptions { pictures, ..self }
    }

    /// The same, each part lasting `max_part_ms` at most
    /// ([`SplitOptions::max_part_ms`]).
    pub fn with_max_part_ms(self, max_part_ms: Option<u64>) -> Self {
        SplitOptions {
            max_part_ms,
            ..self
        }
    }

    /// The same, recordings up to `max_duration_ms` split.
    pub fn with_max_duration_ms(self, max_duration_ms: u64) -> Self {
        SplitOptions {
            max_duration_ms,
            ..self
        }
    }
}

/// One part of a recording's sound: a file of its own, and where it sits.
#[derive(Clone, PartialEq, Eq)]
pub struct Part {
    pub bytes: Vec<u8>,
    /// Where it starts in the recording, in milliseconds.
    pub offset_ms: u64,
    /// How long it plays, as its frames count it.
    pub duration_ms: u64,
    /// What the part is, read with [`probe()`](crate::probe()) as any recording is, its
    /// duration the one its frames count.
    pub probe: Probe,
    /// Where its sound was joined over a hole in the recording's.
    pub(crate) holes: Holes,
}

impl std::fmt::Debug for Part {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Part({} at {} ms for {} ms, {} bytes)",
            self.probe.container,
            self.offset_ms,
            self.duration_ms,
            self.bytes.len()
        )
    }
}

impl Part {
    /// The request for this part, as [`request()`] makes one for a recording.
    pub fn request(&self, options: &Options) -> Result<Request, MediaError> {
        request(&self.probe, options)
    }
}

/// How a recording was cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// Its sound separated and cut into parts ([`split()`]), a video's
    /// frames chosen apart.
    Sound,
    /// A video cut at its keyframes into segments, each a video of its own,
    /// picture and sound ([`segment()`]).
    Segments,
}

/// A recording cut: the parts of its sound (or its segments, picture and
/// sound), the frames of its pictures, and why either is missing.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Split {
    /// The recording, as its container says.
    pub probe: Probe,
    /// Its sound, cut. Empty when it has none, or it was not separated.
    pub parts: Vec<Part>,
    /// Why its sound was not separated, when it has sound.
    pub audio_left_out: Option<String>,
    /// What decoded its sound, with its version, where it is not cut as the
    /// recording holds it.
    pub sound_decoder: Option<String>,
    /// Its frames kept, in time order. Each is figure `figure-0-<n>`, `n`
    /// from 1 ([`Split::media`]).
    pub frames: Vec<Frame>,
    /// Why no frame was looked for, when it has pictures.
    pub frames_left_out: Option<String>,
    /// How its frames were chosen, as a reading records it; `None` where
    /// none were looked for.
    pub frame_reading: Option<FrameReading>,
    /// What looking for frames came to.
    pub frame_report: FrameReport,
    /// How it was cut: what its parts are.
    pub cut: Cut,
}

/// The id of the `n`-th frame's figure, from 1, in the form
/// `fluree_doc_model::Media::tag` names `m<n>`.
pub fn frame_figure(n: usize) -> String {
    format!("figure-0-{n}")
}

/// The part name the `n`-th frame goes by ([`Split::frame_bytes`]).
pub fn frame_part(n: usize) -> String {
    format!("frame-{n}.jpg")
}

/// The most raw bytes a part may hold for its request to fit `options`:
/// its base64 (four bytes for three), the prompt and schema of an audio
/// request (of a video's, for a `video` segment), and
/// [`crate::ENVELOPE_BYTES`].
fn part_budget(options: &Options, container: Container, video: bool) -> Result<usize, MediaError> {
    let mut tracks = vec![crate::probe::Track::new(
        crate::probe::TrackKind::Audio,
        "AAC".into(),
    )];
    if video {
        tracks.push(crate::probe::Track::new(
            crate::probe::TrackKind::Video,
            "H.264".into(),
        ));
    }
    let probe = Probe {
        container,
        tracks,
        // The longest clock the prompt writes.
        duration_ms: Some(
            if video {
                options.max_video_duration_ms.min(options.max_duration_ms)
            } else {
                options.max_duration_ms
            }
            .min(99 * 3_600_000),
        ),
        bytes: 0,
    };
    let unbounded = options.with_max_request_bytes(u64::MAX);
    let r = request(&probe, &unbounded)?;
    // The overhead, and a margin for the prompt's clock and the codec's name.
    let overhead = r.request_bytes + 256;
    let room = options.max_request_bytes.saturating_sub(overhead) / 4 * 3;
    let room = usize::try_from(room).unwrap_or(usize::MAX);
    if room < 4096 {
        return Err(MediaError::TooLarge {
            request_bytes: overhead,
            limit: options.max_request_bytes,
        });
    }
    Ok(room)
}

/// The most bytes of FLAC taken of a sound ffmpeg decodes: 512 MiB, past
/// four hours of it.
const MAX_DECODED: u64 = 512 << 20;

/// What decodes for [`split_with`].
#[derive(Debug, Clone, Copy)]
pub struct Decoder<'a> {
    /// The ffmpeg that decodes, or why there is none, which is said of
    /// whatever is then left out.
    pub ffmpeg: Result<&'a Ffmpeg, &'a fluree_doc_ffmpeg::Error>,
    /// The file the recording is, which ffmpeg then reads itself; `None`
    /// for one in memory alone, of which it is given a private copy.
    pub path: Option<&'a Path>,
}

fn no_track(nth: Option<usize>) -> String {
    format!("it holds no sound track {}", nth.map_or(0, |n| n + 1))
}

/// What the container of `probe` tells the sound track read by, for the
/// readers of its packets ([`demux::demux`], [`ts::index`]); refused where
/// it tells it by nothing and it is not the first, the one they read then.
fn told_by(probe: &Probe, nth: Option<usize>) -> Result<Option<u64>, String> {
    match probe.audio_track(nth) {
        Some((n, t)) if n > 0 && t.id.is_none() => Err(format!(
            "its sound track {} is not told from the first, in {}",
            n + 1,
            probe.container
        )),
        None if nth.is_some() => Err(no_track(nth)),
        t => Ok(t.and_then(|(_, t)| t.id)),
    }
}

/// The sound track `t`, the `n`-th of `probe`, as ffmpeg is told it: by its
/// number where ffmpeg keeps the container's (an ISO base media file's
/// track ID, a transport stream's PID), as one that this crate does not
/// list does not then shift it; else by its place.
pub(crate) fn ffmpeg_track(probe: &Probe, n: usize, t: &crate::Track) -> FfmpegTrack {
    let kept = matches!(
        probe.container,
        Container::Mp4 | Container::QuickTime | Container::ThreeGpp | Container::MpegTs
    );
    match t.id.and_then(|id| u32::try_from(id).ok()) {
        Some(id) if kept => FfmpegTrack::Id(id),
        _ => FfmpegTrack::Nth(n),
    }
}

/// The longest a part of a recording's sound lasts, under what one request
/// may hold. A video's is cut into even parts, so that the last is no stub,
/// and into few enough of them for [`MAX_PARTS`], with room for the parts
/// its size makes shorter.
fn part_ms(options: &SplitOptions, probe: &Probe, duration_ms: u64) -> u64 {
    match options.max_part_ms {
        Some(ms) => ms,
        None if probe.has_video() => {
            let parts = duration_ms
                .div_ceil(VIDEO_SOUND_PART_MS)
                .clamp(1, MAX_PARTS as u64 - 4);
            // A second more: a page of Ogg, the longest unit a part ends at.
            duration_ms / parts + 1000
        }
        None => u64::MAX,
    }
}

/// Cut the recording `data`, decoding nothing: its sound into parts. A
/// video's frames are left out ([`Split::frames_left_out`]): they are read
/// by [`split_with`].
pub fn split(data: &[u8], options: &SplitOptions) -> Result<Split, MediaError> {
    cut(data, options, None)
}

/// Cut the recording `data`: its sound into parts, its frames chosen. See
/// the module's documentation.
pub fn split_with(
    data: &[u8],
    options: &SplitOptions,
    decoder: &Decoder<'_>,
) -> Result<Split, MediaError> {
    cut(data, options, Some(decoder))
}

fn cut(
    data: &[u8],
    options: &SplitOptions,
    decoder: Option<&Decoder<'_>>,
) -> Result<Split, MediaError> {
    let probe = probe(data)?;
    let duration = probe.duration_ms.ok_or(MediaError::NoDuration {
        container: probe.container,
    })?;
    if duration > options.max_duration_ms {
        return Err(MediaError::TooLongToSplit {
            duration_ms: duration,
            limit_ms: options.max_duration_ms,
        });
    }
    let mut out = Split {
        probe: probe.clone(),
        parts: Vec::new(),
        audio_left_out: None,
        sound_decoder: None,
        frames: Vec::new(),
        frames_left_out: None,
        frame_reading: None,
        frame_report: FrameReport::default(),
        cut: Cut::Sound,
    };
    let alone = matches!(
        probe.container,
        Container::Wav | Container::MpegAudio | Container::Adts | Container::Flac | Container::Ogg
    );
    let track = probe.audio_track(options.audio_track);
    if options.audio_track.is_some() && track.is_none() {
        return Err(MediaError::NotSendable {
            container: probe.container,
            why: no_track(options.audio_track),
        });
    }
    // Which it is to ffmpeg: by what the container tells it by, where that
    // is what ffmpeg knows it by; else by its place.
    let decoded = track.map_or(FfmpegTrack::Nth(0), |(n, t)| ffmpeg_track(&probe, n, t));
    // What ffmpeg is given, made once, and only where it is needed: a copy
    // of a recording in memory is a file written.
    let held = std::cell::OnceCell::new();
    let decode = |what: &str| -> Result<(&Ffmpeg, &fluree_doc_ffmpeg::Input<'_>), String> {
        let d = decoder.ok_or_else(|| format!("{what} is decoded by ffmpeg, and none is given"))?;
        let ffmpeg = d
            .ffmpeg
            .map_err(|e| format!("{what} is decoded by ffmpeg: {e}"))?;
        held.get_or_init(|| {
            frames::input(data, d.path, probe.container).map(|i| i.with_sound(decoded))
        })
        .as_ref()
        .map(|input| (ffmpeg, input))
        .map_err(|e| e.to_string())
    };
    let told = told_by(&probe, options.audio_track);
    let demuxed = (!alone)
        .then(|| demux::demux(data, probe.container, told.as_ref().ok().copied().flatten()));
    let start_us = match &demuxed {
        Some(Ok(d)) => decoded_from_us(d, probe.container),
        _ => 0,
    };
    let sound = if alone && probe.has_video() {
        Some(Err(format!(
            "its sound is not separated from its pictures, in {}",
            probe.container
        )))
    } else if let Err(why) = &told {
        Some(Err(why.clone()))
    } else if alone {
        Some(Ok(audio::Extracted {
            container: probe.container,
            bytes: Vec::new(),
            decoded: false,
            heard: audio::Heard::default(),
        }))
    } else {
        match &demuxed {
            Some(Ok(d)) => match &d.audio {
                Some(s) => Some(audio::extract(data, s)),
                None => track.map(|_| Err("its sound's packets are not listed".into())),
            },
            Some(Err(e)) => probe
                .has_audio()
                .then(|| Err(format!("its packets could not be read: {}", e.0))),
            None => None,
        }
    };
    let flac = || -> Result<audio::Extracted, String> {
        let (ffmpeg, input) = decode("it")?;
        let bytes = ffmpeg
            .flac(input, decoded, MAX_DECODED)
            .map_err(|e| e.to_string())?;
        Ok(audio::Extracted {
            container: Container::Flac,
            bytes,
            decoded: true,
            heard: audio::Heard(vec![(0, start_us as i64)]),
        })
    };
    // Its speech not asked for (read from its subtitles), its sound holds
    // nothing to ask a model: its frames are what is read.
    let sound = match sound {
        Some(_) if !options.request.speech => {
            out.audio_left_out = Some("its speech is not asked for".into());
            None
        }
        // Not a sound a model takes as it is: decoded, as one it does.
        Some(Err(why)) if decoder.is_some() => Some(flac().map_err(|e| format!("{why}; {e}"))),
        s => s,
    };
    match sound {
        Some(Ok(e)) => {
            let max_us = options
                .request
                .max_duration_ms
                .min(part_ms(options, &probe, duration))
                .saturating_mul(1000);
            let pieces = |e: &audio::Extracted, bytes: &[u8]| -> Result<_, MediaError> {
                let max = part_budget(&options.request, e.container, false)?;
                Ok(chunk::cut(
                    bytes,
                    e.container,
                    max,
                    max_us,
                    MAX_PARTS,
                    &e.heard,
                ))
            };
            let mut e = e;
            let whole = alone && !e.decoded;
            let mut cut = pieces(&e, if whole { data } else { &e.bytes })?;
            // A sound a model takes, in a file that is not cut as it is:
            // decoded too.
            if let (Err(chunk::NotCut::Why(why)), Some(_), false) = (&cut, decoder, e.decoded) {
                match flac() {
                    Ok(d) => {
                        cut = pieces(&d, &d.bytes)?;
                        e = d;
                    }
                    Err(e) => cut = Err(chunk::NotCut::Why(format!("{why}; {e}"))),
                }
            }
            if e.decoded {
                out.sound_decoder = decoder.and_then(|d| d.ffmpeg.ok()).map(Ffmpeg::label);
            }
            let container = e.container;
            match cut {
                Err(chunk::NotCut::TooMany(n)) => {
                    return Err(MediaError::NotSendable {
                        container: probe.container,
                        why: format!(
                            "its sound would be cut into {n} parts, past the {MAX_PARTS} one \
                             recording is read in (each part is one model call)"
                        ),
                    });
                }
                Ok(pieces) => {
                    // A part that lasts no time (pages whose positions do
                    // not move on) holds nothing a model would time: not
                    // sent.
                    for piece in pieces.into_iter().filter(|p| p.duration_us >= 1000) {
                        let mut p = probe_as(&piece.bytes, container).map_err(|u| {
                            MediaError::Unreadable {
                                container,
                                why: format!(
                                    "a part of its sound reads back as no recording: {}",
                                    u.why()
                                ),
                            }
                        })?;
                        let duration_ms = piece.duration_us.div_ceil(1000);
                        p.duration_ms = Some(duration_ms);
                        out.parts.push(Part {
                            offset_ms: piece.offset_us / 1000,
                            duration_ms,
                            probe: p,
                            bytes: piece.bytes,
                            holes: piece.holes,
                        });
                    }
                }
                Err(chunk::NotCut::Why(why)) => {
                    out.audio_left_out =
                        Some(format!("its sound could not be cut into parts: {why}"))
                }
            }
            if out.parts.is_empty() && out.audio_left_out.is_none() {
                out.audio_left_out = Some("its sound lasts no time".into());
            }
        }
        Some(Err(why)) => out.audio_left_out = Some(why),
        None => {}
    }
    if probe.has_video() {
        if !options.pictures {
            out.frames_left_out = Some("frames were not asked for".into());
        } else {
            match decode("its picture") {
                Ok((ffmpeg, input)) => {
                    let start_ms = start_us / 1000;
                    // Where its file ends before it does, its last frame
                    // lasts to there.
                    let video = match &demuxed {
                        Some(Ok(d)) => d.video.as_ref(),
                        _ => None,
                    };
                    let ends = video.and_then(|v| picture_held_ms(data, probe.container, v));
                    let inside = video.and_then(|v| {
                        let before = v.packets.len().checked_sub(frames::AHEAD)?;
                        (v.shown_us(v.packets.get(before)?) / 1000).checked_sub(start_ms)
                    });
                    let duration = ends.unwrap_or(duration).min(duration);
                    let lasts = duration.saturating_sub(start_ms);
                    let (mut frames, mut report) =
                        frames::select(ffmpeg, input, &options.frames, lasts, inside);
                    for f in &mut frames {
                        f.time_ms += start_ms;
                        f.end_ms += start_ms;
                    }
                    report.stopped_at_ms = report.stopped_at_ms.map(|t| t + start_ms);
                    if frames.is_empty() {
                        out.frames_left_out = Some(match &report.error {
                            Some(e) => format!("no frame could be decoded: {e}"),
                            None => "it shows no frame".into(),
                        });
                    }
                    let end = if report.cut_short {
                        frames.last().map_or(0, |f| f.time_ms)
                    } else {
                        report.stopped_at_ms.unwrap_or(duration)
                    };
                    out.frame_reading = Some(FrameReading {
                        time: TimeSpan::new(0, end),
                        decoder: ffmpeg.label(),
                        threshold: options.frames.threshold,
                        min_gap_ms: options.frames.min_gap_ms,
                        max_gap_ms: options.frames.max_gap_ms,
                        frames: frames.len(),
                    });
                    out.frames = frames;
                    out.frame_report = report;
                }
                Err(why) => out.frames_left_out = Some(why),
            }
        }
    }
    if out.parts.is_empty() && out.frames.is_empty() {
        // A sound not asked for is no reason for anything.
        let sound = out.audio_left_out.as_deref();
        let mut whys: Vec<&str> = [
            sound.filter(|_| options.request.speech || out.frames_left_out.is_none()),
            out.frames_left_out.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect();
        whys.dedup();
        let why = whys.join("; ");
        return Err(MediaError::NotSendable {
            container: probe.container,
            why: if why.is_empty() {
                "it holds nothing that could be cut".into()
            } else {
                why
            },
        });
    }
    Ok(out)
}

impl Split {
    /// The frames as pictures placed in the flow, each drawn by its figure.
    pub fn media(&self) -> Vec<Media> {
        (1..=self.frames.len())
            .map(|n| Media {
                figure: frame_figure(n),
                source: MediaSource::Part(frame_part(n)),
                index: 0,
            })
            .collect()
    }

    /// The JPEG of the frame named `part` ([`frame_part`]).
    pub fn frame_bytes(&self, part: &str) -> Option<&[u8]> {
        let n: usize = part
            .strip_prefix("frame-")?
            .strip_suffix(".jpg")?
            .parse()
            .ok()?;
        self.frames
            .get(n.checked_sub(1)?)
            .map(|f| f.jpeg.as_slice())
    }

    /// The requests for the parts, in order.
    pub fn requests(&self, options: &Options) -> Result<Vec<Request>, MediaError> {
        self.parts.iter().map(|p| p.request(options)).collect()
    }

    /// The answers to the parts' `requests` placed on one timeline, with
    /// the frames as figures at their times: each answer's times put back
    /// at its part's offset, a part answered with an error or with no
    /// reading left out and counted ([`crate::PART_NOT_READ`]). With no part
    /// read and no frame, the error the last part gave.
    pub fn place(
        &self,
        requests: &[Request],
        answers: &[Result<String, String>],
        model: Option<&str>,
    ) -> Result<Reading, MediaError> {
        let parts: Vec<PartAnswer<'_>> = self
            .parts
            .iter()
            .zip(requests)
            .zip(answers)
            .map(|((p, r), a)| PartAnswer {
                offset_ms: p.offset_ms,
                holes: &p.holes,
                request: r,
                bytes: p.bytes.len() as u64,
                decoder: self.sound_decoder.as_deref(),
                answer: a.as_deref().map_err(String::clone),
            })
            .collect();
        let figures = self
            .frames
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let figure = Element {
                    figure: Some(frame_figure(i + 1)),
                    time: Some(Box::new(TimeSpan::new(f.time_ms, f.end_ms))),
                    ..Element::new("doco:Figure", "", "rust", "frame")
                };
                (f.time_ms, 1, f.end_ms, figure)
            })
            .collect();
        let mut reading = place_parts(&parts, figures, model)?;
        reading.notes.frames.extend(self.frame_reading.clone());
        Ok(reading)
    }
}

/// The recording `data` as it is sent, and what it is: itself, or, for an
/// AIFF or AIFF-C file of uncompressed PCM, the same samples rewrapped as
/// WAV, without decoding (big-endian samples byte-swapped, a RIFF header
/// written). Vertex AI lists no media type for AIFF and does for WAV. An
/// AIFF-C file of a real codec (µ-law, IMA ADPCM…) would need decoding, and
/// is refused, with why.
pub fn sendable(data: &[u8]) -> Result<(std::borrow::Cow<'_, [u8]>, Probe), MediaError> {
    let p = probe(data)?;
    if p.container != Container::Aiff {
        return Ok((std::borrow::Cow::Borrowed(data), p));
    }
    let refused = |why: String| MediaError::NotSendable {
        container: Container::Aiff,
        why,
    };
    let d = demux::demux(data, Container::Aiff, None).map_err(|e| refused(e.0))?;
    let s = d.audio.ok_or_else(|| refused("it holds no sound".into()))?;
    if matches!(s.codec, demux::Codec::Other) {
        return Err(refused(format!(
            "{}; Vertex AI lists no media type for AIFF, and an AIFF-C file of {} is not \
             rewrapped as WAV without decoding it",
            audio::not_separated(&s.name),
            s.name
        )));
    }
    let wav = audio::extract(data, &s).map_err(refused)?.bytes;
    let p = probe_as(&wav, Container::Wav).map_err(|u| MediaError::Unreadable {
        container: Container::Wav,
        why: format!(
            "its sound rewrapped as WAV reads back as no recording: {}",
            u.why()
        ),
    })?;
    Ok((std::borrow::Cow::Owned(wav), p))
}

/// How much of the recording `data`, read as `probe`, is there, in
/// milliseconds, where its file was cut short, as a download that stopped is:
/// less by a second or more than the duration it states. `None` where it is
/// whole, and where it states no more than it holds, as a transport stream,
/// an Ogg file or a fragmented MP4 does not. Where one track stops before
/// another, as in an MP4 whose pictures are all before its sound, it is to
/// where the first does.
pub fn held_ms(data: &[u8], probe: &Probe) -> Option<u64> {
    let stated = probe.duration_ms?;
    let held = match probe.container {
        Container::MpegAudio | Container::Flac => chunk::held_us(data, probe.container)?,
        c @ (Container::Mp4
        | Container::QuickTime
        | Container::ThreeGpp
        | Container::Matroska
        | Container::WebM
        | Container::Avi) => {
            let d = demux::demux(data, c, None).ok()?;
            let tracks = || [&d.audio, &d.video].into_iter().flatten();
            let ends = |s: &demux::Stream| s.packets.iter().map(|p| s.shown_us(p)).max();
            // Not one whose packets are more than are listed.
            let cut = |s: &&demux::Stream| s.truncated && s.packets.len() < MAX_PACKETS;
            match c {
                Container::Avi if riff_cut(data) => tracks().filter_map(ends).max().unwrap_or(0),
                Container::Avi => return None,
                Container::Matroska | Container::WebM => {
                    tracks().find(cut)?;
                    tracks().filter_map(ends).max().unwrap_or(0)
                }
                // Its index tells which of its tracks is cut, and one that
                // ends before the others from one that is.
                _ => tracks()
                    .filter(cut)
                    .map(|s| (ends(s).unwrap_or(0), s))
                    .filter(|&(held, s)| {
                        let lasts = s.duration_us.unwrap_or(u64::MAX);
                        let whole = lasts.saturating_add(s.delay_us).saturating_sub(s.shift_us);
                        whole >= held.saturating_add(1_000_000)
                    })
                    .map(|(held, _)| held)
                    .min()?,
            }
        }
        _ => return None,
    } / 1000;
    (stated >= held.saturating_add(1000)).then_some(held)
}

/// When what ffmpeg gives of the recording `d` starts, in microseconds: it
/// times it from the first thing the recording holds, which its container may
/// time later than 0.
fn decoded_from_us(d: &demux::Demuxed, container: Container) -> u64 {
    match container {
        // Timed from it already.
        Container::MpegTs | Container::MpegPs => 0,
        _ => d.start_us(),
    }
}

/// [`decoded_from_us`] of `data`, read as `probe`, in milliseconds, where it
/// is asked for its sound track `audio_track`.
pub(crate) fn decoded_from_ms(data: &[u8], probe: &Probe, audio_track: Option<usize>) -> u64 {
    if probe.container == Container::Ogg {
        return ogg::opus_starts_ms(data).unwrap_or(0);
    }
    let told = told_by(probe, audio_track).ok().flatten();
    demux::demux(data, probe.container, told)
        .map_or(0, |d| decoded_from_us(&d, probe.container) / 1000)
}

/// Whether `data` is a RIFF file (WAV, AVI) that states it is longer than it
/// is. A writer that never came back to state its size leaves it at nought or
/// near its maximum, which says nothing.
pub(crate) fn riff_cut(data: &[u8]) -> bool {
    const UNFINISHED: u64 = 0x7FFF_0000;
    /// Writers are off by a header or a pad byte.
    const SLACK: u64 = 4096;
    let Some((b"RIFF", rest)) = data.split_first_chunk::<4>() else {
        return false;
    };
    let size = rest.first_chunk().map_or(0, |s| u32::from_le_bytes(*s));
    let size = u64::from(size);
    size < UNFINISHED && size > data.len() as u64 + SLACK
}

/// To where the pictures of `video` are there, in milliseconds, where its
/// file, `data`, ends before they do.
fn picture_held_ms(data: &[u8], container: Container, video: &demux::Stream) -> Option<u64> {
    // Not one whose packets are more than are listed.
    let cut = match container {
        Container::Avi => riff_cut(data),
        _ => video.truncated && video.packets.len() < MAX_PACKETS,
    };
    let shown = video.packets.iter().map(|p| video.shown_us(p)).max()?;
    cut.then_some(shown / 1000)
}

/// Put what was read in each frame at the frame's time: the elements placed
/// right after a frame's figure that have no time of their own (the text a
/// frame shows, read by OCR or a model, and its description) take the
/// frame's span, and its text is marked shown on the screen.
pub fn time_frame_readings(elements: &mut [Element]) {
    let mut current: Option<TimeSpan> = None;
    for e in elements.iter_mut() {
        if e.kind == "doco:Figure" && e.time.is_some() {
            current = e.time.as_deref().copied();
            continue;
        }
        if e.time_span().is_some() {
            current = None;
            continue;
        }
        if let Some(span) = current {
            e.time = Some(Box::new(span));
            if e.kind != DESCRIPTION {
                e.on_screen = true;
            }
        }
    }
}

/// Split `data` ([`split_with`]) and read its parts with `model`, one call
/// each: the reading, its frames placed as figures, and the split, whose
/// frames the caller reads as pictures ([`Split::media`]).
pub fn read_split(
    data: &[u8],
    options: &SplitOptions,
    decoder: &Decoder<'_>,
    model: &dyn Model,
) -> Result<(Reading, Split), MediaError> {
    let s = split_with(data, options, decoder)?;
    let requests = s.requests(&options.request)?;
    let answers: Vec<Result<String, String>> = s
        .parts
        .iter()
        .zip(&requests)
        .map(|(p, r)| model.answer(&p.bytes, r))
        .collect();
    let reading = s.place(&requests, &answers, model.name())?;
    Ok((reading, s))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An AIFF-C file of `code` holding `samples` of 16 bits, mono, 8 kHz.
    fn aifc(code: &[u8; 4], samples: &[u8]) -> Vec<u8> {
        let mut comm = Vec::new();
        comm.extend(1u16.to_be_bytes());
        comm.extend(((samples.len() / 2) as u32).to_be_bytes());
        comm.extend(16u16.to_be_bytes());
        // 8000 as an 80-bit extended float.
        comm.extend([0x40, 0x0B, 0xFA, 0, 0, 0, 0, 0, 0, 0]);
        comm.extend(code);
        comm.extend([0, 0]);
        let mut ssnd = vec![0u8; 8];
        ssnd.extend(samples);
        let mut body = b"AIFC".to_vec();
        for (id, c) in [(b"COMM", &comm), (b"SSND", &ssnd)] {
            body.extend(id);
            body.extend((c.len() as u32).to_be_bytes());
            body.extend(c.iter());
        }
        let mut out = b"FORM".to_vec();
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
        out
    }

    #[test]
    fn a_video_s_sound_is_cut_into_even_parts_of_a_minute_or_so() {
        let probe = |kind| Probe {
            container: Container::Mp4,
            tracks: vec![crate::probe::Track::new(kind, "any".into())],
            duration_ms: None,
            bytes: 0,
        };
        let video = probe(crate::probe::TrackKind::Video);
        let o = SplitOptions::default();
        assert_eq!(part_ms(&o, &video, 726_000), 726_000 / 13 + 1000);
        assert_eq!(part_ms(&o, &video, 2_000), 3_000);
        // Four hours: no more than the most parts.
        let four_hours = 4 * 3_600_000;
        assert_eq!(part_ms(&o, &video, four_hours), four_hours / 60 + 1000);
        assert_eq!(part_ms(&o.with_max_part_ms(Some(9)), &video, 726_000), 9);
        // Sound alone is not cut but by what a request holds.
        let sound = probe(crate::probe::TrackKind::Audio);
        assert_eq!(part_ms(&o, &sound, 726_000), u64::MAX);
    }

    #[test]
    fn an_aiff_of_pcm_is_sent_as_wav_its_samples_byte_swapped() {
        let aiff = aifc(b"NONE", &[0x12, 0x34, 0xAB, 0xCD]);
        let (sent, p) = sendable(&aiff).unwrap();
        assert_eq!(p.container, Container::Wav);
        assert_eq!(crate::request::mime(&p), Ok("audio/wav"));
        assert_eq!(&sent[..4], b"RIFF");
        assert_eq!(&sent[sent.len() - 4..], &[0x34, 0x12, 0xCD, 0xAB]);
        // Little-endian already: copied as it is.
        let aiff = aifc(b"sowt", &[0x12, 0x34]);
        let (sent, _) = sendable(&aiff).unwrap();
        assert_eq!(&sent[sent.len() - 2..], &[0x12, 0x34]);
    }

    #[test]
    fn an_aiff_c_of_a_real_codec_is_refused_with_why() {
        let e = sendable(&aifc(b"ima4", &[0; 34])).unwrap_err();
        let MediaError::NotSendable { why, .. } = e else {
            panic!("{e:?}")
        };
        assert!(why.contains("IMA ADPCM"), "{why}");
    }

    #[test]
    fn a_recording_that_is_no_aiff_is_sent_as_it_is() {
        let wav = sendable(&aifc(b"NONE", &[0, 1])).unwrap().0.into_owned();
        let (again, _) = sendable(&wav).unwrap();
        assert!(matches!(again, std::borrow::Cow::Borrowed(_)));
    }
}
