//! A recording cut by the engine rather than sent whole: its sound
//! separated and cut into parts each a model takes inline, and, for a
//! video, its frames at its shot changes, each a picture placed at its time.
//!
//! [`split`] does the cutting, without a network call and without decoding
//! the sound:
//!
//! - **The sound** of a video is copied out of its container into a file
//!   of its own codec ([`audio`]): AAC as ADTS, Opus and Vorbis as Ogg, MP3
//!   as its frames, FLAC as FLAC, PCM as WAV. A codec no provider takes
//!   (AC-3, DTS, WMA…) is not separated, and [`Split::audio_left_out`] says
//!   why. The sound, or a recording that is sound alone, is then cut into
//!   [`Part`]s at its frames' boundaries, each under the inline request limit
//!   ([`Options::max_request_bytes`]) and [`Options::max_duration_ms`], each
//!   with its offset: what the model times in a part is put back on the
//!   whole's timeline ([`Split::place`]), and a turn a part's end cut goes
//!   on in the next part's first turn when the same speaker goes on.
//! - **The frames** of a video are chosen among its keyframes
//!   ([`frames`](self::frames)): one at each shot change, at least one a
//!   minute, at most one every five seconds, decoded one at a time with
//!   the decoder its codec has in this build ([`decode`]), each kept frame
//!   a JPEG at most 768 pixels on its long side. Each is placed as a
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
pub(crate) mod decode;
pub(crate) mod demux;
mod flv;
mod frames;
pub(crate) mod mkv;
mod mp4_write;
mod ogg;
mod picture;
mod segment;
mod ts;
mod webm;

pub use demux::MAX_PACKETS;
pub use frames::{Frame, FrameOptions, FrameReport, Kept, THRESHOLD};
pub use segment::segment;

use crate::answer::{place_parts, PartAnswer, Reading};
use crate::probe::{probe_as, Container, Probe};
use crate::request::{request, Options, Request};
use crate::{probe, MediaError, Model};
use fluree_doc_model::{Element, Media, MediaSource, TimeSpan, DESCRIPTION};

/// The longest recording split by default: four hours, sixteen parts of
/// fifteen minutes or more. A part's answer is bounded as one call's is;
/// this bounds how many calls one recording makes.
pub const DEFAULT_MAX_SPLIT_DURATION_MS: u64 = 4 * 60 * 60 * 1000;

/// The most parts one recording is cut into: past it, the recording is
/// refused, as one too costly to read.
pub const MAX_PARTS: usize = 64;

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
    /// Look for frames in a video. On by default.
    pub pictures: bool,
    /// The longest a part lasts, in milliseconds, under what one request
    /// may hold: `None` for no bound but the request's.
    pub max_part_ms: Option<u64>,
}

impl Default for SplitOptions {
    fn default() -> Self {
        SplitOptions {
            request: Options::default(),
            frames: FrameOptions::default(),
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
    /// frames chosen among its keyframes.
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
    /// Its frames kept, in time order. Each is figure `figure-0-<n>`, `n`
    /// from 1 ([`Split::media`]).
    pub frames: Vec<Frame>,
    /// Why no frame was looked for, when it has pictures.
    pub frames_left_out: Option<String>,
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

/// Cut the recording `data`: its sound into parts, its frames chosen. See
/// the module's documentation.
pub fn split(data: &[u8], options: &SplitOptions) -> Result<Split, MediaError> {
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
        frames: Vec::new(),
        frames_left_out: None,
        frame_report: FrameReport::default(),
        cut: Cut::Sound,
    };
    let alone = matches!(
        probe.container,
        Container::Wav | Container::MpegAudio | Container::Adts | Container::Flac | Container::Ogg
    );
    let (sound, video) = if alone {
        if probe.has_video() {
            out.frames_left_out = Some(format!("pictures in {} are not read", probe.container));
        }
        (
            Some(Ok(audio::Extracted {
                container: probe.container,
                bytes: Vec::new(),
            })),
            None,
        )
    } else {
        match demux::demux(data, probe.container) {
            Ok(d) => {
                let sound = d.audio.map(|s| audio::extract(data, &s));
                (sound, d.video)
            }
            Err(e) => {
                let why = format!("its packets could not be read: {}", e.0);
                out.frames_left_out = probe.has_video().then(|| why.clone());
                (probe.has_audio().then_some(Err(why)), None)
            }
        }
    };
    // Its speech not asked for (read from its subtitles), its sound holds
    // nothing to ask a model: its frames are what is read.
    let sound = match sound {
        Some(_) if !options.request.speech => {
            out.audio_left_out = Some("its speech is not asked for".into());
            None
        }
        s => s,
    };
    match sound {
        Some(Ok(e)) => {
            let bytes: &[u8] = if alone { data } else { &e.bytes };
            let max = part_budget(&options.request, e.container, false)?;
            let max_us = options
                .request
                .max_duration_ms
                .min(options.max_part_ms.unwrap_or(u64::MAX))
                .saturating_mul(1000);
            match chunk::cut(bytes, e.container, max, max_us) {
                Ok(pieces) if pieces.len() > MAX_PARTS => {
                    return Err(MediaError::NotSendable {
                        container: probe.container,
                        why: format!(
                            "its sound would be cut into {} parts, past the {MAX_PARTS} one \
                             recording is read in (each part is one model call)",
                            pieces.len()
                        ),
                    });
                }
                Ok(pieces) => {
                    // A part that lasts no time (pages whose positions do
                    // not move on) holds nothing a model would time: not
                    // sent.
                    for piece in pieces.into_iter().filter(|p| p.duration_us >= 1000) {
                        let mut p = probe_as(&piece.bytes, e.container).map_err(|u| {
                            MediaError::Unreadable {
                                container: e.container,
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
                        });
                    }
                }
                Err(why) => {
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
    if let Some(v) = video {
        if !options.pictures {
            out.frames_left_out = Some("frames were not asked for".into());
        } else {
            match decode::for_stream(&v, options.frames.max_side) {
                Ok(mut dec) => {
                    let end_us = v.end_us().max(duration.saturating_mul(1000));
                    let (frames, report) =
                        frames::select(data, &v, dec.as_mut(), &options.frames, end_us);
                    if frames.is_empty() {
                        out.frames_left_out = Some(match &report.first_error {
                            Some(e) => format!("no frame could be decoded: {e}"),
                            None => "no keyframe could be found".into(),
                        });
                    }
                    out.frames = frames;
                    out.frame_report = report;
                }
                Err(why) => out.frames_left_out = Some(why),
            }
        }
    } else if probe.has_video() && out.frames_left_out.is_none() {
        out.frames_left_out = Some(format!("pictures in {} are not read", probe.container));
    }
    if out.parts.is_empty() && out.frames.is_empty() {
        let mut whys: Vec<&str> = [
            out.audio_left_out.as_deref(),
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
                request: r,
                bytes: p.bytes.len() as u64,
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
                    time: Some(TimeSpan::new(f.time_ms, f.end_ms)),
                    ..Element::new("doco:Figure", "", "rust", "keyframe")
                };
                (f.time_ms, 1, f.end_ms, figure)
            })
            .collect();
        if parts.is_empty() {
            return place_parts(&[], figures, model);
        }
        place_parts(&parts, figures, model)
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
    let d = demux::demux(data, Container::Aiff).map_err(|e| refused(e.0))?;
    let s = d.audio.ok_or_else(|| refused("it holds no sound".into()))?;
    if matches!(s.codec, demux::Codec::Other) {
        return Err(refused(format!(
            "{}; Vertex AI lists no media type for AIFF, and an AIFF-C file of {} is not rewrapped              as WAV without decoding it",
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

/// Put what was read in each frame at the frame's time: the elements placed
/// right after a frame's figure that have no time of their own (the text a
/// frame shows, read by OCR or a model, and its description) take the
/// frame's span, and its text is marked shown on the screen.
pub fn time_frame_readings(elements: &mut [Element]) {
    let mut current: Option<TimeSpan> = None;
    for e in elements.iter_mut() {
        if e.kind == "doco:Figure" && e.time.is_some() {
            current = e.time;
            continue;
        }
        if e.time_span().is_some() {
            current = None;
            continue;
        }
        if let Some(span) = current {
            e.time = Some(span);
            if e.kind != DESCRIPTION {
                e.on_screen = true;
            }
        }
    }
}

/// Split `data` ([`split`]) and read its parts with `model`, one call
/// each: the reading, its frames placed as figures, and the split, whose
/// frames the caller reads as pictures ([`Split::media`]).
pub fn read_split(
    data: &[u8],
    options: &SplitOptions,
    model: &dyn Model,
) -> Result<(Reading, Split), MediaError> {
    let s = split(data, options)?;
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
