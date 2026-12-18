//! The text tracks of a Matroska or WebM file: each track entry of type 17
//! (subtitle) whose codec is text, `S_TEXT/UTF8` (SubRip's cue text),
//! `S_TEXT/ASS` and `S_TEXT/SSA` (an event line each block), `S_TEXT/WEBVTT`
//! (WebVTT cue text) or WebM's `D_WEBVTT/SUBTITLES` and `D_WEBVTT/CAPTIONS`
//! (the cue's identifier and settings lines, then its text); its blocks walked in the clusters, each a cue from its time for
//! its `BlockDuration` (or, where a block states none, the track's
//! `DefaultDuration`, else until the track's next cue, at most
//! [`OPEN_CUE_MS`]).
//!
//! What the file says of each track: its `TrackNumber`; its language, the
//! `LanguageBCP47` where there is one, else `Language`, which is `eng`
//! where the element is absent (the Matroska default); its `Name`; and its
//! `FlagDefault` (set where absent), `FlagForced` and
//! `FlagHearingImpaired`.
//!
//! A track's blocks may be compressed: header stripping and zlib are
//! undone (zlib to [`super::MAX_CUE_BYTES`] at most a block); a track
//! compressed otherwise, or encrypted, is listed with why it is not read.

use super::text;
use super::{Format, Found, Gather, Sample, TextTrack, Unread};
use crate::probe::ebml::{
    children, doc_type, element, uint, El, BLOCK, BLOCK_DURATION, BLOCK_GROUP, CLUSTER, CODEC_ID,
    INFO, SEGMENT, SIMPLE_BLOCK, TIMESTAMP, TIMESTAMP_SCALE, TOP_LEVEL, TRACKS, TRACK_ENTRY,
    TRACK_TYPE,
};
use crate::probe::MAX_STEPS;
use std::io::Read;

const TRACK_NUMBER: u32 = 0xD7;
const NAME: u32 = 0x536E;
const LANGUAGE: u32 = 0x22_B59C;
const LANGUAGE_BCP47: u32 = 0x22_B59D;
const FLAG_DEFAULT: u32 = 0x88;
const FLAG_FORCED: u32 = 0x55AA;
const FLAG_HEARING_IMPAIRED: u32 = 0x55AB;
const DEFAULT_DURATION: u32 = 0x23_E383;
const CONTENT_ENCODINGS: u32 = 0x6D80;
const CONTENT_ENCODING: u32 = 0x6240;
const CONTENT_ENCODING_SCOPE: u32 = 0x5032;
const CONTENT_COMPRESSION: u32 = 0x5034;
const CONTENT_COMP_ALGO: u32 = 0x4254;
const CONTENT_COMP_SETTINGS: u32 = 0x4255;
const CONTENT_ENCRYPTION: u32 = 0x5035;

/// Matroska's track type for subtitles, and for audio.
const SUBTITLE: u64 = 17;
const AUDIO: u64 = 2;

/// How long a cue whose block states no duration, in a track with no
/// default duration, lasts at most: until the track's next cue, or this.
pub const OPEN_CUE_MS: u64 = 10_000;

/// How a track's blocks are stored.
#[derive(Clone)]
enum Stored {
    Plain,
    /// Each block lost these bytes from its start (header stripping).
    Stripped(Vec<u8>),
    /// Each block is zlib-compressed.
    Zlib,
}

/// A text track being read: what it is, where its cues go.
struct Open {
    number: u64,
    format: Format,
    stored: Stored,
    default_ms: Option<u64>,
    /// Each block opens with its cue's identifier and settings, a line
    /// each, before its text (WebM's `D_WEBVTT/*`; Matroska's
    /// `S_TEXT/WEBVTT` puts them in the block's additions instead).
    headed: bool,
    track: TextTrack,
    /// The cue whose end waits for the next start, its block stating no
    /// duration.
    waiting: Option<usize>,
}

pub(super) fn read(data: &[u8], gather: &mut Gather) -> Found {
    let mut found = Found::default();
    let Some((_, after)) = doc_type(data) else {
        return found;
    };
    let mut steps = 0usize;
    let mut at = after;
    let segment = loop {
        let Some(e) = element(data, at, data.len()) else {
            return found;
        };
        if e.id == SEGMENT {
            break e;
        }
        steps += 1;
        if steps > 64 {
            return found;
        }
        at = e.end;
    };
    let mut scale: u64 = 1_000_000;
    let mut open: Vec<Open> = Vec::new();
    let mut tracks_read = false;
    let mut at = segment.start;
    while at < segment.end && steps < MAX_STEPS {
        let Some(e) = element(data, at, segment.end) else {
            break;
        };
        steps += 1;
        match e.id {
            INFO => {
                for c in children(data, e.start, e.end, &mut steps) {
                    if c.id == TIMESTAMP_SCALE {
                        scale = uint(bytes(data, &c))
                            .filter(|&s| s > 0 && s < 1 << 40)
                            .unwrap_or(scale);
                    }
                }
            }
            // The first tracks element names the tracks; a second (a file
            // joined to another) is not read again.
            TRACKS if !tracks_read => {
                tracks_read = true;
                for t in children(data, e.start, e.end, &mut steps)
                    .into_iter()
                    .filter(|c| c.id == TRACK_ENTRY)
                {
                    entry(data, &t, &mut steps, &mut open, &mut found);
                }
            }
            CLUSTER => {
                at = cluster(data, &e, scale, &mut open, gather, &mut steps);
                continue;
            }
            _ => {}
        }
        at = e.end;
    }
    let truncated = steps >= MAX_STEPS;
    for mut o in open {
        o.track.truncated |= truncated;
        found.tracks.push(o.track);
    }
    found
}

fn bytes<'a>(data: &'a [u8], e: &El) -> &'a [u8] {
    &data[e.start..e.end]
}

fn string(data: &[u8], e: &El) -> String {
    String::from_utf8_lossy(bytes(data, e))
        .trim_end_matches('\0')
        .trim()
        .to_string()
}

/// One track entry: a text track to read, an audio track's language, or a
/// subtitle track of a kind not read.
fn entry(data: &[u8], t: &El, steps: &mut usize, open: &mut Vec<Open>, found: &mut Found) {
    let fields = children(data, t.start, t.end, steps);
    let find = |id: u32| fields.iter().find(|f| f.id == id);
    let flag = |id: u32, absent: bool| {
        find(id)
            .and_then(|f| uint(bytes(data, f)))
            .map_or(absent, |v| v != 0)
    };
    let kind = find(TRACK_TYPE).and_then(|f| uint(bytes(data, f)));
    // `LanguageBCP47` wins over `Language` where both are there; `Language`
    // absent is English, Matroska's default.
    let language = find(LANGUAGE_BCP47)
        .map(|f| string(data, f))
        .filter(|l| !l.is_empty())
        .or_else(|| Some(find(LANGUAGE).map_or_else(|| "eng".to_string(), |f| string(data, f))))
        .filter(|l| super::lang::key(l).is_some());
    if kind == Some(AUDIO) {
        if found.audio.is_none() {
            found.audio = Some(language);
        }
        return;
    }
    if kind != Some(SUBTITLE) {
        return;
    }
    let Some(number) = find(TRACK_NUMBER).and_then(|f| uint(bytes(data, f))) else {
        return;
    };
    let codec = find(CODEC_ID).map(|f| string(data, f)).unwrap_or_default();
    let format = match codec.as_str() {
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => Format::SubRip,
        "S_TEXT/ASS" | "S_ASS" => Format::Ass,
        "S_TEXT/SSA" | "S_SSA" => Format::Ssa,
        "S_TEXT/WEBVTT" | "D_WEBVTT/SUBTITLES" | "D_WEBVTT/CAPTIONS" => Format::WebVtt,
        _ => {
            found.unread.push(Unread {
                id: number,
                codec,
                language,
            });
            return;
        }
    };
    let name = find(NAME)
        .map(|f| string(data, f))
        .filter(|n| !n.is_empty());
    let mut track = TextTrack::new(number, format, language, name);
    track.default = flag(FLAG_DEFAULT, true);
    track.forced = flag(FLAG_FORCED, false);
    track.hearing_impaired = flag(FLAG_HEARING_IMPAIRED, false) || codec == "D_WEBVTT/CAPTIONS";
    let default_ms = find(DEFAULT_DURATION)
        .and_then(|f| uint(bytes(data, f)))
        .map(|ns| ns / 1_000_000)
        .filter(|&ms| ms > 0);
    let stored = match find(CONTENT_ENCODINGS).map(|e| encoding(data, e, steps)) {
        None => Stored::Plain,
        Some(Ok(s)) => s,
        Some(Err(why)) => {
            track.unreadable = Some(why);
            Stored::Plain
        }
    };
    open.push(Open {
        number,
        format,
        stored,
        default_ms,
        headed: codec.starts_with("D_WEBVTT/"),
        track,
        waiting: None,
    });
}

/// How a track's `ContentEncodings` store its blocks, or why they cannot
/// be read.
fn encoding(data: &[u8], enc: &El, steps: &mut usize) -> Result<Stored, String> {
    let mut stored = Stored::Plain;
    for e in children(data, enc.start, enc.end, steps)
        .into_iter()
        .filter(|e| e.id == CONTENT_ENCODING)
    {
        let parts = children(data, e.start, e.end, steps);
        // Scope 1: the blocks' frames (the default); 2, the codec's
        // private data, which is not read here.
        let scope = parts
            .iter()
            .find(|p| p.id == CONTENT_ENCODING_SCOPE)
            .and_then(|p| uint(bytes(data, p)))
            .unwrap_or(1);
        if scope & 1 == 0 {
            continue;
        }
        if parts.iter().any(|p| p.id == CONTENT_ENCRYPTION) {
            return Err("its blocks are encrypted".into());
        }
        if let Some(c) = parts.iter().find(|p| p.id == CONTENT_COMPRESSION) {
            let comp = children(data, c.start, c.end, steps);
            // Absent, the algorithm is zlib (0).
            let algo = comp
                .iter()
                .find(|f| f.id == CONTENT_COMP_ALGO)
                .and_then(|f| uint(bytes(data, f)))
                .unwrap_or(0);
            if !matches!(stored, Stored::Plain) {
                return Err("its blocks are encoded twice".into());
            }
            stored = match algo {
                0 => Stored::Zlib,
                3 => Stored::Stripped(
                    comp.iter()
                        .find(|f| f.id == CONTENT_COMP_SETTINGS)
                        .map(|f| bytes(data, f)[..(f.end - f.start).min(256)].to_vec())
                        .unwrap_or_default(),
                ),
                1 => return Err("its blocks are compressed with bzip2, which is not read".into()),
                2 => return Err("its blocks are compressed with LZO, which is not read".into()),
                n => {
                    return Err(format!(
                        "its blocks are compressed by an unknown algorithm ({n})"
                    ))
                }
            };
        }
    }
    Ok(stored)
}

/// Walk one cluster, reading the blocks of the text tracks; returns where
/// the cluster ends.
fn cluster(
    data: &[u8],
    e: &El,
    scale: u64,
    open: &mut [Open],
    gather: &mut Gather,
    steps: &mut usize,
) -> usize {
    let mut base: u64 = 0;
    let mut at = e.start;
    while at < e.end && *steps < MAX_STEPS {
        let Some(c) = element(data, at, e.end) else {
            return e.end;
        };
        if !e.sized && TOP_LEVEL.contains(&c.id) {
            return at;
        }
        *steps += 1;
        match c.id {
            TIMESTAMP => base = uint(bytes(data, &c)).unwrap_or(base),
            SIMPLE_BLOCK if !open.is_empty() => {
                block(data, c.start, c.end, base, scale, None, open, gather)
            }
            BLOCK_GROUP if !open.is_empty() => {
                let parts = children(data, c.start, c.end, steps);
                let duration = parts
                    .iter()
                    .find(|p| p.id == BLOCK_DURATION)
                    .and_then(|p| uint(bytes(data, p)));
                if let Some(b) = parts.iter().find(|p| p.id == BLOCK) {
                    block(data, b.start, b.end, base, scale, duration, open, gather);
                }
            }
            _ => {}
        }
        at = c.end;
    }
    e.end
}

/// `ticks` of the segment's timestamp scale, in milliseconds.
fn ticks_ms(ticks: u128, scale: u64) -> u64 {
    u64::try_from(ticks * u128::from(scale) / 1_000_000).unwrap_or(u64::MAX)
}

/// One block: if it is a text track's, its cue.
#[allow(clippy::too_many_arguments)]
fn block(
    data: &[u8],
    start: usize,
    end: usize,
    base: u64,
    scale: u64,
    duration: Option<u64>,
    open: &mut [Open],
    gather: &mut Gather,
) {
    let b = &data[start..end];
    let Some(&lead) = b.first() else { return };
    let len = lead.leading_zeros() as usize + 1;
    if len > 8 || b.len() < len + 3 {
        return;
    }
    let mut n = u64::from(lead & (0xFFu16 >> len) as u8);
    for &x in &b[1..len] {
        n = (n << 8) | u64::from(x);
    }
    let Some(o) = open.iter_mut().find(|o| o.number == n) else {
        return;
    };
    if o.track.unreadable.is_some() {
        return;
    }
    let rel = i16::from_be_bytes([b[len], b[len + 1]]);
    let flags = b[len + 2];
    // A text block is never laced; one that is is not a cue.
    if (flags >> 1) & 3 != 0 {
        return;
    }
    // A time before the segment's start is its start.
    let ticks = (i128::from(base) + i128::from(rel)).max(0) as u128;
    let start_ms = ticks_ms(ticks, scale);
    let payload = &b[len + 3..];
    // The cue before, waiting for an end, ends here.
    if let Some(k) = o.waiting.take() {
        if let Some(cue) = o.track.cues.get_mut(k) {
            cue.end_ms = start_ms.clamp(cue.start_ms, cue.start_ms.saturating_add(OPEN_CUE_MS));
        }
    }
    match gather.sample(&mut o.track, payload.len()) {
        Sample::Read => {}
        Sample::Skip | Sample::Stop => return,
    }
    let body = match &o.stored {
        Stored::Plain => payload.to_vec(),
        Stored::Stripped(head) => [head.as_slice(), payload].concat(),
        Stored::Zlib => {
            let mut out = Vec::new();
            let limit = super::MAX_CUE_BYTES as u64 + 1;
            match flate2::read::ZlibDecoder::new(payload)
                .take(limit)
                .read_to_end(&mut out)
            {
                Ok(_) => out,
                Err(_) => {
                    o.track.drop(super::CUE_UNREADABLE);
                    return;
                }
            }
        }
    };
    let text = String::from_utf8_lossy(&body);
    let text = match o.format {
        Format::Ass | Format::Ssa => match text::ass(&text) {
            Some(t) => t,
            None => {
                o.track.drop(super::CUE_UNREADABLE);
                return;
            }
        },
        _ if o.headed => {
            // Past the identifier's line and the settings' line.
            let mut lines = text.splitn(3, '\n');
            let (_, _, words) = (lines.next(), lines.next(), lines.next());
            words.unwrap_or("").to_string()
        }
        _ => text.into_owned(),
    };
    let (end_ms, waits) = match (duration, o.default_ms) {
        (Some(d), _) => (
            start_ms.saturating_add(ticks_ms(u128::from(d), scale)),
            false,
        ),
        (None, Some(d)) => (start_ms.saturating_add(d), false),
        (None, None) => (start_ms.saturating_add(OPEN_CUE_MS), true),
    };
    let before = o.track.cues.len();
    gather.cue(&mut o.track, start_ms, end_ms, text);
    if waits && o.track.cues.len() > before {
        o.waiting = Some(before);
    }
}
