//! A recording's subtitles, read in place of a transcription: its text
//! tracks, read from its container without decoding anything, or a
//! subtitle file delivered with it; one of them chosen when it says what
//! the recording's speech says; its cues grouped into turns as a caption
//! file's are.
//!
//! A text track gives the words and their times exactly, and costs no
//! model call. What it does not always give is the speech: a track may be
//! a translation, may be *forced* (only the signs and the lines in another
//! language, shown whatever the viewer chose), or may stop half-way. So a
//! track replaces the transcription only when [`select`] finds it
//! **in the speech's language, not forced, and not partial**:
//!
//! - **The language.** The track's language and the speech's, which is the
//!   sound track's read ([`Subtitles::audio_language`]), as the container
//!   declares them, compared by the language they name
//!   ([`same_language`]: `eng`, `en` and `en-GB` are one). Where either is
//!   not declared (`und`, or nothing), a track is taken only if its
//!   container flags it as the default one.
//! - **Forced**: its container's forced flag, or a name saying so
//!   (`Forced`, `English (forced)`), as players read it.
//! - **Partial**: its cues cover, together, less than
//!   [`PARTIAL_FLOOR_PERMILLE`] thousandths of the recording's duration,
//!   or less than a [`PARTIAL_SHARE`]th of what the most covering other
//!   track (not forced) covers. The speech itself is not measured (that
//!   would mean decoding the sound); the other tracks stand for it, as a
//!   translation is timed to the same speech, and the floor stands for it
//!   where there is no other. Measured on real files: full tracks cover
//!   8.6 % of a dialogue-light short film (its ten languages within
//!   7.5 to 7.8 s of each other, so a third of the best is far below any of
//!   them), 18 to 37 % of a talkative one, 69 % of a narrated
//!   documentary; a forced track covers a few cues in a film, under 1 %.
//!
//! Among tracks that pass, one declared in the speech's language comes
//! first, then one not for the hard of hearing (its text is the speech
//! alone), then the default, then the most covering. Bitmap subtitles (PGS, VobSub, DVB) and closed captions in
//! the video stream (CEA-608/708) are not read; [`Subtitles::unread`]
//! lists such tracks.

mod bmff;
pub(crate) mod lang;
mod mkv;
mod text;

pub use lang::same_language;
pub use mkv::OPEN_CUE_MS;

use crate::answer::{Reading, CLAMPED_TO_DURATION, END_TOLERANCE_MS, PAST_DURATION};
use crate::probe::{sniff, Container};
use crate::MediaError;
use fluree_doc_model::{Element, Notes, ParseWarning, SubtitleReading, TimeSpan, Turn};
use fluree_doc_transcript::{caption_turns_within, Caption, Meter, Refused};
use std::collections::BTreeMap;

/// The most cues read of one file, its tracks together: some forty
/// tracks of a four-hour film. Past it, the rest is not read, and each
/// track cut short says so ([`TextTrack::truncated`]).
pub const MAX_CUES: usize = 200_000;

/// The longest cue read, in bytes of text: some ten minutes of speech. A
/// longer one is dropped and counted ([`CUE_TOO_LONG`]).
pub const MAX_CUE_BYTES: usize = 16 << 10;

/// The most text read of one file, its tracks together: 16 MiB.
pub const MAX_TEXT_BYTES: usize = 16 << 20;

/// The largest sample or block read for its cues: a WebVTT sample holds
/// each cue showing at once, so a few cues' worth.
const MAX_SAMPLE_BYTES: usize = 4 * MAX_CUE_BYTES;

/// The most memory grouping one track's cues into turns may take.
const MAX_GROUPING_BYTES: usize = 256 << 20;

/// A track covering less than this many thousandths of the recording's
/// duration is partial: 2 %.
pub const PARTIAL_FLOOR_PERMILLE: u64 = 20;

/// A track covering less than this fraction (one in so many) of what the
/// most covering other track covers is partial: a third.
pub const PARTIAL_SHARE: u64 = 3;

/// A cue past [`MAX_CUE_BYTES`], or a sample past four of it: dropped.
pub const CUE_TOO_LONG: &str = "CueTooLong";
/// A cue whose bytes are no cue of its format (an ASS block with no
/// event, a block that does not inflate): dropped.
pub const CUE_UNREADABLE: &str = "CueUnreadable";
/// Cues past [`MAX_CUES`] or [`MAX_TEXT_BYTES`]: not read.
pub const PAST_CUE_LIMIT: &str = "PastCueLimit";
/// The subtitles read were taken with the speech's language not known:
/// the default track's, which may be a translation.
pub const SPEECH_LANGUAGE_UNKNOWN: &str = "SpeechLanguageUnknown";
/// The subtitles read cover less of the recording than
/// [`PARTIAL_FLOOR_PERMILLE`]: a file beside it, or a track asked for
/// whatever the rule says. They may hold a part of the speech alone.
pub const PARTIAL_SUBTITLES: &str = "PartialSubtitles";

/// The code a speech engine knows the language `declared` by: its ISO 639-1
/// code (`fr` for `fra`, `fre` and `fr-CA`), else the three letters it has;
/// `None` where it names none.
pub fn engine_code(declared: &str) -> Option<String> {
    lang::short(declared)
}

/// Whether `declared` names a language: an ISO 639 code (`en`, `eng`) or a
/// BCP 47 tag (`en-GB`), not `und`.
pub fn names_a_language(declared: &str) -> bool {
    lang::key(declared).is_some()
}

/// The text subtitle formats read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// SubRip cue text (Matroska `S_TEXT/UTF8`).
    SubRip,
    /// Advanced SubStation Alpha (`S_TEXT/ASS`).
    Ass,
    /// SubStation Alpha (`S_TEXT/SSA`).
    Ssa,
    /// WebVTT: Matroska `S_TEXT/WEBVTT`, WebM `D_WEBVTT/*`, ISO `wvtt`.
    WebVtt,
    /// 3GPP timed text (ISO `tx3g`, FFmpeg's `mov_text`).
    TimedText,
}

impl Format {
    /// Its name, as the reading records it.
    pub fn name(self) -> &'static str {
        match self {
            Format::SubRip => "SubRip",
            Format::Ass => "ASS",
            Format::Ssa => "SSA",
            Format::WebVtt => "WebVTT",
            Format::TimedText => "3GPP timed text",
        }
    }
}

/// One cue: its span, and its text with what markup its format keeps for
/// the transcript reader (a voice tag names the speaker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// A text track of the recording's container, its cues read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextTrack {
    /// Its number in the container: an ISO base media file's track ID, a
    /// Matroska `TrackNumber`.
    pub id: u64,
    pub format: Format,
    /// As declared; `None` where none is, or it names no language (`und`).
    pub language: Option<String>,
    pub name: Option<String>,
    /// Flagged the track a player shows unasked.
    pub default: bool,
    /// Flagged forced, or named so.
    pub forced: bool,
    /// Flagged for the hard of hearing, or named so (`SDH`, `CC`).
    pub hearing_impaired: bool,
    /// In time order.
    pub cues: Vec<Cue>,
    /// Cues dropped, by why ([`CUE_TOO_LONG`], [`CUE_UNREADABLE`],
    /// [`PAST_CUE_LIMIT`], [`PAST_DURATION`]), and cut at the recording's
    /// end ([`CLAMPED_TO_DURATION`]).
    pub dropped: BTreeMap<&'static str, usize>,
    /// Its cues were not all read: past [`MAX_CUES`] or
    /// [`MAX_TEXT_BYTES`], or its index ran past the file.
    pub truncated: bool,
    /// Why none of its cues can be read (encrypted, compressed in a way
    /// not read).
    pub unreadable: Option<String>,
}

impl TextTrack {
    fn new(id: u64, format: Format, language: Option<String>, name: Option<String>) -> Self {
        let named = |words: &[&str]| {
            name.as_deref().is_some_and(|n| {
                n.split(|c: char| !c.is_alphanumeric())
                    .any(|w| words.iter().any(|x| w.eq_ignore_ascii_case(x)))
            })
        };
        TextTrack {
            id,
            format,
            forced: named(&["forced"]),
            hearing_impaired: named(&["sdh", "cc"]),
            language: language.filter(|l| lang::key(l).is_some()),
            name,
            default: false,
            cues: Vec::new(),
            dropped: BTreeMap::new(),
            truncated: false,
            unreadable: None,
        }
    }

    fn drop(&mut self, why: &'static str) {
        *self.dropped.entry(why).or_default() += 1;
    }

    /// How long its cues show, together: overlapping cues counted once.
    pub fn covered_ms(&self) -> u64 {
        covered_ms(self.cues.iter().map(|c| (c.start_ms, c.end_ms)))
    }

    /// The track as a person would name it: `track 3 (SubRip, eng,
    /// "English", default)`.
    pub fn describe(&self) -> String {
        let mut said = vec![self.format.name().to_string()];
        said.push(
            self.language
                .clone()
                .unwrap_or_else(|| "no language".into()),
        );
        if let Some(n) = &self.name {
            said.push(format!("{n:?}"));
        }
        for (flag, word) in [
            (self.default, "default"),
            (self.forced, "forced"),
            (self.hearing_impaired, "for the hard of hearing"),
        ] {
            if flag {
                said.push(word.into());
            }
        }
        format!("track {} ({})", self.id, said.join(", "))
    }
}

/// How long `spans` last, together: what overlaps counted once.
fn covered_ms(spans: impl Iterator<Item = (u64, u64)>) -> u64 {
    let mut spans: Vec<(u64, u64)> = spans.collect();
    spans.sort_unstable();
    let (mut covered, mut until) = (0u64, 0u64);
    for (start, end) in spans {
        if end > until {
            covered += end - start.max(until);
            until = end;
        }
    }
    covered
}

/// The least a recording's subtitles cover to be taken for its speech.
fn floor_ms(duration_ms: Option<u64>) -> u64 {
    duration_ms.map_or(0, |d| {
        d.saturating_mul(PARTIAL_FLOOR_PERMILLE).div_ceil(1000)
    })
}

/// A cue from `start_ms` to `end_ms` held to a recording of `duration_ms`:
/// its span, cut at the recording's end, and whether it was; `None` where it
/// starts past it.
fn held_to(start_ms: u64, end_ms: u64, duration_ms: Option<u64>) -> Option<(u64, u64, bool)> {
    let end_ms = end_ms.max(start_ms);
    let Some(d) = duration_ms else {
        return Some((start_ms, end_ms, false));
    };
    let last = d.saturating_add(END_TOLERANCE_MS);
    if start_ms > last {
        return None;
    }
    let end = end_ms.min(d);
    Some((start_ms.min(end), end, end_ms > last))
}

/// What is noted of the subtitles read, a track's or a file's: the cues
/// `dropped`, by why; the speech's language not known; and how little of
/// the recording they cover.
fn noted(
    s: &Subtitles,
    dropped: &BTreeMap<&'static str, usize>,
    covered: u64,
) -> Vec<ParseWarning> {
    let mut dropped = dropped.clone();
    if s.has_audio && s.audio_language.is_none() {
        dropped.insert(SPEECH_LANGUAGE_UNKNOWN, 1);
    }
    if covered < floor_ms(s.duration_ms) {
        dropped.insert(PARTIAL_SUBTITLES, 1);
    }
    dropped
        .into_iter()
        .map(|(kind, count)| ParseWarning::new(0, kind, count))
        .collect()
}

/// A subtitle track of a kind not read: bitmap subtitles (PGS, VobSub,
/// DVB), closed captions (CEA-608/708), TTML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    pub id: u64,
    /// Its codec, as the container names it.
    pub codec: String,
    pub language: Option<String>,
}

/// What a recording's container holds of subtitles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Subtitles {
    /// Its text tracks, in the container's order.
    pub tracks: Vec<TextTrack>,
    /// It holds a sound track.
    pub has_audio: bool,
    /// The speech's language: the one declared of the sound track read
    /// unasked ([`crate::Probe::audio_track`]), `None` where none is, or
    /// there is no sound. A caller who reads another track, or knows the
    /// language otherwise, sets it before [`select`].
    pub audio_language: Option<String>,
    /// Its subtitle tracks of kinds not read.
    pub unread: Vec<Unread>,
    /// The recording's duration, as its container states it.
    pub duration_ms: Option<u64>,
}

/// What a container reader found.
#[derive(Default)]
struct Found {
    tracks: Vec<TextTrack>,
    unread: Vec<Unread>,
}

/// What reading one sample or block comes to.
enum Sample {
    Read,
    /// Too long to be a cue: dropped, counted.
    Skip,
    /// The file's budget is spent: the track's walk stops.
    Stop,
}

/// The budget the cues of one file are read within, and each cue's checks.
struct Gather {
    cues: usize,
    bytes: usize,
    duration_ms: Option<u64>,
}

impl Gather {
    fn cues_left(&self) -> usize {
        MAX_CUES.saturating_sub(self.cues)
    }

    /// Whether a sample of `len` bytes is read.
    fn sample(&mut self, track: &mut TextTrack, len: usize) -> Sample {
        if self.cues >= MAX_CUES || self.bytes >= MAX_TEXT_BYTES {
            track.truncated = true;
            track.drop(PAST_CUE_LIMIT);
            return Sample::Stop;
        }
        if len > MAX_SAMPLE_BYTES {
            track.drop(CUE_TOO_LONG);
            return Sample::Skip;
        }
        Sample::Read
    }

    /// A cue from `start_ms` to `end_ms`, kept unless it holds no words (a
    /// gap between cues), is too long, or starts past the recording's end.
    fn cue(&mut self, track: &mut TextTrack, start_ms: u64, end_ms: u64, text: String) {
        if text.trim().is_empty() {
            return;
        }
        // mkvmerge stores a SubRip cue's lines as the file had them, CRLF
        // on most: one line break, as a caption file's reader reads it.
        let text = if text.contains('\r') {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text
        };
        if text.len() > MAX_CUE_BYTES {
            track.drop(CUE_TOO_LONG);
            return;
        }
        if self.cues >= MAX_CUES || self.bytes.saturating_add(text.len()) > MAX_TEXT_BYTES {
            track.truncated = true;
            track.drop(PAST_CUE_LIMIT);
            return;
        }
        let Some((start_ms, end_ms, cut)) = held_to(start_ms, end_ms, self.duration_ms) else {
            track.drop(PAST_DURATION);
            return;
        };
        if cut {
            track.drop(CLAMPED_TO_DURATION);
        }
        self.cues += 1;
        self.bytes += text.len();
        track.cues.push(Cue {
            start_ms,
            end_ms,
            text,
        });
    }
}

/// The subtitles of the recording `data`: its text tracks, their cues
/// read, from an ISO base media file (MP4, MOV, 3GP) or a Matroska or
/// WebM file; none from any other container. Nothing is decoded and
/// nothing fails: a track whose cues cannot be read says why
/// ([`TextTrack::unreadable`]), and a cue that is no cue is dropped and
/// counted.
pub fn subtitles(data: &[u8]) -> Subtitles {
    let Some(container) = sniff(data) else {
        return Subtitles::default();
    };
    let probe = crate::probe_as(data, container).ok();
    let duration_ms = probe.as_ref().and_then(|p| p.duration_ms);
    let audio = probe.as_ref().and_then(|p| p.audio_track(None));
    let mut gather = Gather {
        cues: 0,
        bytes: 0,
        duration_ms,
    };
    let found = match container {
        Container::Mp4 | Container::QuickTime | Container::ThreeGpp => {
            bmff::read(data, &mut gather)
        }
        Container::Matroska | Container::WebM => mkv::read(data, &mut gather),
        _ => Found::default(),
    };
    let mut tracks = found.tracks;
    for t in &mut tracks {
        t.cues.sort_by_key(|c| (c.start_ms, c.end_ms));
        if let Some(d) = duration_ms {
            for c in &mut t.cues {
                c.end_ms = c.end_ms.min(d).max(c.start_ms);
            }
        }
    }
    Subtitles {
        tracks,
        has_audio: audio.is_some(),
        audio_language: audio.and_then(|(_, t)| t.language.clone()),
        unread: found.unread,
        duration_ms,
    }
}

/// What [`select`] made of a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The one chosen.
    Chosen,
    /// Usable, and ranked after the one chosen.
    Passed,
    /// Its cues cannot be read: why.
    Unreadable(String),
    /// It holds no cue.
    NoCues,
    /// Flagged or named forced.
    Forced,
    /// Its cues cover `covered_ms`, under the `needed_ms` it is held to.
    Partial { covered_ms: u64, needed_ms: u64 },
    /// Its language is declared, and is not the speech's.
    OtherLanguage,
    /// Its language or the speech's is not declared, and it is not the
    /// default track.
    NotDefault,
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Verdict::Chosen => f.write_str("chosen"),
            Verdict::Passed => f.write_str("usable, ranked after the one chosen"),
            Verdict::Unreadable(why) => write!(f, "not read: {why}"),
            Verdict::NoCues => f.write_str("it holds no cue"),
            Verdict::Forced => f.write_str("forced: it says only part of what is spoken"),
            Verdict::Partial {
                covered_ms,
                needed_ms,
            } => write!(
                f,
                "partial: its cues cover {:.1} s, under the {:.1} s it is held to",
                *covered_ms as f64 / 1000.0,
                *needed_ms as f64 / 1000.0
            ),
            Verdict::OtherLanguage => f.write_str("not in the language of the speech"),
            Verdict::NotDefault => f.write_str(
                "its language or the speech's is not declared, and it is not the default track",
            ),
        }
    }
}

/// The track [`select`] chose, if any, and what it made of each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// The index in [`Subtitles::tracks`] of the track chosen.
    pub chosen: Option<usize>,
    /// One per track, in order.
    pub verdicts: Vec<Verdict>,
}

/// The track whose cues replace a transcription, by the rule this
/// module's documentation sets out, and why each other track does not.
pub fn select(s: &Subtitles) -> Selection {
    let covered: Vec<u64> = s.tracks.iter().map(TextTrack::covered_ms).collect();
    let best = s
        .tracks
        .iter()
        .zip(&covered)
        .filter(|(t, _)| !t.forced && t.unreadable.is_none())
        .map(|(_, c)| *c)
        .max()
        .unwrap_or(0);
    let floor = floor_ms(s.duration_ms);
    let share = best.div_ceil(PARTIAL_SHARE);
    let mut verdicts = Vec::with_capacity(s.tracks.len());
    let mut usable = Vec::new();
    for (i, t) in s.tracks.iter().enumerate() {
        let v = if let Some(why) = &t.unreadable {
            Verdict::Unreadable(why.clone())
        } else if t.cues.is_empty() {
            Verdict::NoCues
        } else if t.forced {
            Verdict::Forced
        } else if covered[i] < floor.max(share) {
            Verdict::Partial {
                covered_ms: covered[i],
                needed_ms: floor.max(share),
            }
        } else {
            match (&s.audio_language, &t.language) {
                (Some(a), Some(l)) if same_language(a, l) => Verdict::Passed,
                (Some(_), Some(_)) => Verdict::OtherLanguage,
                _ if t.default => Verdict::Passed,
                _ => Verdict::NotDefault,
            }
        };
        if v == Verdict::Passed {
            usable.push(i);
        }
        verdicts.push(v);
    }
    let chosen = usable.into_iter().min_by_key(|&i| {
        let t = &s.tracks[i];
        (
            !speaks(s, t),
            t.hearing_impaired,
            !t.default,
            std::cmp::Reverse(covered[i]),
            i,
        )
    });
    if let Some(i) = chosen {
        verdicts[i] = Verdict::Chosen;
    }
    Selection { chosen, verdicts }
}

/// The track's language is declared, and is the speech's.
fn speaks(s: &Subtitles, t: &TextTrack) -> bool {
    matches!((&s.audio_language, &t.language), (Some(a), Some(l)) if same_language(a, l))
}

/// The track read when subtitles are asked for whatever [`select`] makes
/// of them: its choice, else the best track with cues, one not forced
/// first, then one in the speech's language, then as [`select`] ranks.
pub fn select_any(s: &Subtitles) -> Option<usize> {
    select(s).chosen.or_else(|| {
        s.tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.unreadable.is_none() && !t.cues.is_empty())
            .min_by_key(|(i, t)| {
                (
                    t.forced,
                    !speaks(s, t),
                    t.hearing_impaired,
                    !t.default,
                    std::cmp::Reverse(t.covered_ms()),
                    *i,
                )
            })
            .map(|(i, _)| i)
    })
}

/// What grouping cues into turns may hold ([`MAX_GROUPING_BYTES`]).
struct Bounded(usize);

impl Meter for Bounded {
    fn allocate(&mut self, bytes: usize) -> Result<(), Refused> {
        let held = self.0.checked_add(bytes).ok_or(Refused)?;
        if held > MAX_GROUPING_BYTES {
            return Err(Refused);
        }
        self.0 = held;
        Ok(())
    }

    fn free(&mut self, bytes: usize) {
        self.0 = self.0.saturating_sub(bytes);
    }
}

/// The provenance and evidence of an element read from a recording's text
/// track.
pub const PROVENANCE: &str = "subtitles";

/// The track `index` of `s` read: its cues grouped into turns as a caption
/// file's are (`fluree_doc_transcript::caption_turns_within`), one
/// `doco:Paragraph` each with its speaker and span, and the reading's
/// record ([`SubtitleReading`]) in `notes.subtitles`, its dropped cues in
/// `notes.warnings`.
pub fn read_track(s: &Subtitles, index: usize) -> Result<Reading, MediaError> {
    let t = s
        .tracks
        .get(index)
        .ok_or_else(|| MediaError::Subtitles(format!("no text track {index}")))?;
    let captions: Vec<Caption> = t
        .cues
        .iter()
        .map(|c| Caption {
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            text: c.text.clone(),
        })
        .collect();
    let turns = caption_turns_within(&captions, &mut Bounded(0)).map_err(|_| {
        MediaError::Subtitles(format!(
            "grouping the cues of {} into turns takes more than {} MiB",
            t.describe(),
            MAX_GROUPING_BYTES >> 20
        ))
    })?;
    let elements = turn_elements(turns, PROVENANCE);
    let end = t.cues.iter().map(|c| c.end_ms).max().unwrap_or(0);
    let notes = Notes {
        warnings: noted(s, &t.dropped, t.covered_ms()),
        subtitles: vec![SubtitleReading {
            time: TimeSpan::new(0, s.duration_ms.unwrap_or(end)),
            format: t.format.name().into(),
            track: Some(t.id),
            file: None,
            language: t.language.clone(),
            name: t.name.clone(),
            cues: Some(t.cues.len()),
            default: t.default,
            forced: t.forced,
            hearing_impaired: t.hearing_impaired,
        }],
        ..Notes::default()
    };
    Ok(Reading { elements, notes })
}

/// Turns as `doco:Paragraph`s of provenance and evidence `provenance`.
fn turn_elements(turns: Vec<(Turn, String)>, provenance: &'static str) -> Vec<Element> {
    turns
        .into_iter()
        .enumerate()
        .map(|(i, (turn, text))| Element {
            id: format!("elem-{:05}", i + 1),
            turn: Some(turn),
            ..Element::new("doco:Paragraph", text, provenance, provenance)
        })
        .collect()
}

/// What a subtitle file's name says of it, beside the recording it is
/// named for: `talk.vtt`, `talk.en.srt`, `talk.en.sdh.srt`,
/// `talk.forced.srt`. The parts between the recording's stem and the
/// extension are each a language, `forced`, or `sdh`, `cc` or `hi` (for
/// the hard of hearing); a file with any other part is not named for it.
/// `hi` is Hindi where no other part is a language: `talk.hi.srt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarName {
    pub language: Option<String>,
    pub forced: bool,
    pub hearing_impaired: bool,
}

/// The extensions a subtitle file is taken by beside a recording.
pub const SIDECAR_EXTENSIONS: &[&str] = &["vtt", "srt"];

/// What `file` (a name, no directory) says of itself as a subtitle file
/// of the recording whose name without its extension is `stem`; `None`
/// where it is not one.
pub fn sidecar_name(stem: &str, file: &str) -> Option<SidecarName> {
    let (base, ext) = file.rsplit_once('.')?;
    if !SIDECAR_EXTENSIONS
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return None;
    }
    let rest = if base == stem {
        ""
    } else {
        base.strip_prefix(stem)?.strip_prefix('.')?
    };
    let mut name = SidecarName {
        language: None,
        forced: false,
        hearing_impaired: false,
    };
    let mut hi = None;
    for part in rest.split('.').filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "forced" => name.forced = true,
            // Hindi, for the hard of hearing (`talk.hi.hi.srt`).
            "hi" if hi.is_some() => name.hearing_impaired = true,
            "hi" => hi = Some(part),
            "sdh" | "cc" => name.hearing_impaired = true,
            p if name.language.is_none() && lang::key(p).is_some() => {
                name.language = Some(part.to_string())
            }
            _ => return None,
        }
    }
    match hi {
        Some(hi) if name.language.is_none() => name.language = Some(hi.to_string()),
        Some(_) => name.hearing_impaired = true,
        None => {}
    }
    Some(name)
}

/// Which of `files` (names, no directory) beside a recording whose name
/// without its extension is `stem`, its speech in `audio_language`, holds
/// its speech, and what its name says ([`sidecar_name`]):
///
/// 1. one named for it alone (`talk.vtt`, else `talk.srt`);
/// 2. else one whose name gives the speech's language (`talk.en.srt`),
///    one not for the hard of hearing first;
/// 3. else, the speech's language not declared, the one file named with a
///    language, if there is one only.
///
/// A file named forced is never one: it says only part of the speech.
pub fn sidecar<'a>(
    stem: &str,
    files: &'a [String],
    audio_language: Option<&str>,
) -> Option<(&'a str, SidecarName)> {
    let mut named: Vec<(&str, SidecarName)> = files
        .iter()
        .filter_map(|f| Some((f.as_str(), sidecar_name(stem, f)?)))
        .filter(|(_, n)| !n.forced)
        .collect();
    // vtt before srt, then by name: the order the rule reads them in.
    named.sort_by_key(|(f, n)| {
        (
            n.hearing_impaired,
            f.to_ascii_lowercase().ends_with(".srt"),
            *f,
        )
    });
    if let Some(i) = named.iter().position(|(_, n)| n.language.is_none()) {
        return Some(named.swap_remove(i));
    }
    match audio_language {
        Some(a) => named
            .into_iter()
            .find(|(_, n)| n.language.as_deref().is_some_and(|l| same_language(a, l))),
        None if named.len() == 1 => named.pop(),
        None => None,
    }
}

/// A subtitle file's cues as the recording's turns, read as a text
/// track's are: the file's cues taken as captions
/// (`fluree_doc_transcript::captions`) and grouped by the same
/// `caption_turns_within`, so that a dash opening a line is another voice
/// in a file as in a track; the reading's record naming the file `name`
/// (without its directory) and what its name says of it (`said`,
/// [`sidecar_name`]), for the recording `of` describes (its duration, and
/// its speech's language). The turns' provenance is the file's format
/// (`vtt`, `srt`).
///
/// The file is taken as its owner put it there, and what tells it may be
/// the wrong one is noted as a track's is: its cues past the recording's end
/// dropped or cut at it ([`PAST_DURATION`], [`CLAMPED_TO_DURATION`]), the
/// speech's language not known ([`SPEECH_LANGUAGE_UNKNOWN`]), and cues that
/// cover too little of it ([`PARTIAL_SUBTITLES`]). One with no cue within
/// the recording is refused: it says nothing of it.
pub fn read_subtitle_file(
    bytes: &[u8],
    name: &str,
    said: Option<&SidecarName>,
    of: &Subtitles,
) -> Result<Reading, MediaError> {
    if fluree_doc_transcript::Format::sniff(bytes).is_none() {
        return Err(MediaError::Subtitles(format!(
            "{name}: not a WebVTT or SubRip file"
        )));
    }
    let (format, mut captions) = fluree_doc_transcript::captions(bytes)
        .map_err(|e| MediaError::Subtitles(format!("{name}: {e}")))?;
    let mut dropped = BTreeMap::new();
    captions.retain_mut(|c| {
        let held = held_to(c.start_ms, c.end_ms, of.duration_ms);
        let why = match held {
            None => PAST_DURATION,
            Some((start, end, cut)) => {
                (c.start_ms, c.end_ms) = (start, end);
                if !cut {
                    return true;
                }
                CLAMPED_TO_DURATION
            }
        };
        *dropped.entry(why).or_default() += 1;
        held.is_some()
    });
    if captions.is_empty() {
        return Err(MediaError::Subtitles(format!(
            "{name}: it holds no cue within the recording"
        )));
    }
    let covered = covered_ms(captions.iter().map(|c| (c.start_ms, c.end_ms)));
    let turns = caption_turns_within(&captions, &mut Bounded(0)).map_err(|_| {
        MediaError::Subtitles(format!(
            "{name}: grouping its cues into turns takes more than {} MiB",
            MAX_GROUPING_BYTES >> 20
        ))
    })?;
    let elements = turn_elements(turns, format.tag());
    let end = captions.iter().map(|c| c.end_ms).max().unwrap_or(0);
    let notes = Notes {
        warnings: noted(of, &dropped, covered),
        subtitles: vec![SubtitleReading {
            time: TimeSpan::new(0, of.duration_ms.unwrap_or(end)),
            format: match format {
                fluree_doc_transcript::Format::WebVtt => "WebVTT",
                fluree_doc_transcript::Format::Srt => "SubRip",
            }
            .into(),
            track: None,
            file: Some(name.to_string()),
            language: said.and_then(|f| f.language.clone()),
            name: None,
            cues: Some(captions.len()),
            default: false,
            forced: said.is_some_and(|f| f.forced),
            hearing_impaired: said.is_some_and(|f| f.hearing_impaired),
        }],
        ..Notes::default()
    };
    Ok(Reading { elements, notes })
}

/// `turns` placed among `elements` (a model's reading of the picture: the
/// text on the screen, the shots, the frames and what they show) by their
/// start, after anything starting at the same instant, as speech comes
/// after what is shown in a model's reading; an element with no time
/// stays after the one before it. The elements are named `elem-<n>` again
/// in their new order, and the references between them follow.
pub fn with_turns(elements: Vec<Element>, mut turns: Vec<Element>) -> Vec<Element> {
    // A turn's own `elem-<n>` names an element of the other list: it is
    // named anew, and nothing refers to it.
    turns.iter_mut().for_each(|t| t.id.clear());
    let mut out = Vec::with_capacity(elements.len() + turns.len());
    let mut turns = turns.into_iter().peekable();
    for e in elements {
        if let Some(start) = e.time_span().map(|s| s.start_ms) {
            while let Some(t) = turns.next_if(|t| t.time_span().is_some_and(|s| s.start_ms < start))
            {
                out.push(t);
            }
        }
        out.push(e);
    }
    out.extend(turns);
    let mut renamed = std::collections::HashMap::new();
    for (i, e) in out.iter_mut().enumerate() {
        let id = format!("elem-{:05}", i + 1);
        let old = std::mem::replace(&mut e.id, id.clone());
        if !old.is_empty() {
            renamed.insert(old, id);
        }
    }
    for e in &mut out {
        for r in [&mut e.resumes, &mut e.continues].into_iter().flatten() {
            if let Some(id) = renamed.get(r.as_str()) {
                r.clone_from(id);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
