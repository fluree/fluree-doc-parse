//! The text tracks of an ISO base media file (MP4, MOV, 3GP): each track
//! whose first sample entry is `tx3g` (3GPP timed text, which FFmpeg writes
//! as `mov_text`) or `wvtt` (WebVTT, ISO/IEC 14496-30), its samples listed
//! from its sample tables as any track's are (`split::bmff::samples`), or
//! from its movie fragments, each sample a cue lasting until the next.
//!
//! What the file says of each:
//!
//! - its number, the `tkhd` track ID;
//! - its language, the `elng` box (BCP 47) where there is one, else
//!   `mdhd`'s packed ISO 639-2/T code;
//! - its name, the `udta` `name` box (where FFmpeg writes a track's title);
//! - default: `tkhd`'s *track enabled* flag, which FFmpeg and Apple set on
//!   the track a player shows unasked;
//! - forced: a `kind` box of `urn:mpeg:dash:role:2011` `forced-subtitle`;
//!   the 3GPP sample entry's *all samples forced* display flag; a `forc`
//!   track reference naming it, by which Apple's QuickTime File Format
//!   pairs a regular track with the one of its forced subtitles alone; or
//!   every cue of it carrying a `frcd` (forced) sample extension;
//! - for the hard of hearing: a `kind` box of role `caption`, or Apple's
//!   `tagc` `public.accessibility.describes-music-and-sound`.

use super::text;
use super::{Format, Found, Gather, TextTrack};
use crate::bytes::Cursor;
use crate::probe::bmff::{boxes, child, Bx};
use crate::probe::{TrackKind, MAX_STEPS};
use crate::split::bmff::{fragments, media_time, samples, tables, timed};
use crate::split::demux::{us, Codec, Stream};

/// 3GPP's *all samples are forced* display flag (`tx3g` displayFlags).
const ALL_FORCED: u32 = 0x8000_0000;

pub(super) fn read(data: &[u8], gather: &mut Gather) -> Found {
    let mut found = Found::default();
    let mut steps = 0usize;
    let top = boxes(data, &mut steps);
    let Some(moov) = child(&top, b"moov") else {
        return found;
    };
    let movie = boxes(moov.body, &mut steps);
    let mvex = child(&movie, b"mvex").map(|b| boxes(b.body, &mut steps));
    let fragmented = top.iter().any(|b| &b.kind == b"moof");
    let traks: Vec<Vec<Bx>> = movie
        .iter()
        .filter(|b| &b.kind == b"trak")
        .map(|t| boxes(t.body, &mut steps))
        .collect();
    let chapters = referenced(&traks, b"chap", &mut steps);
    let forced_only = referenced(&traks, b"forc", &mut steps);
    for parts in &traks {
        if steps >= MAX_STEPS {
            break;
        }
        let Some((id, flags)) = child(parts, b"tkhd").and_then(|b| tkhd(b.body)) else {
            continue;
        };
        // A chapter track's samples are the chapters' titles, each lasting
        // its chapter: no subtitles, though often `tx3g` or `text`.
        if chapters.contains(&id) {
            continue;
        }
        let Some(mdia) = child(parts, b"mdia").map(|m| boxes(m.body, &mut steps)) else {
            continue;
        };
        let language = child(&mdia, b"elng")
            .and_then(|b| elng(b.body))
            .or_else(|| child(&mdia, b"mdhd").and_then(|b| mdhd_language(b.body)));
        let handler = child(&mdia, b"hdlr").and_then(|h| Cursor::at(h.body, 8).fourcc());
        if handler == Some(*b"soun") {
            // The first sound track's language is the speech's.
            if found.audio.is_none() {
                found.audio = Some(language);
            }
            continue;
        }
        let Some(stbl) = child(&mdia, b"minf")
            .map(|m| boxes(m.body, &mut steps))
            .and_then(|minf| child(&minf, b"stbl").map(|s| boxes(s.body, &mut steps)))
        else {
            continue;
        };
        let Some(entry) = child(&stbl, b"stsd").and_then(|s| {
            let entries = boxes(s.body.get(8..)?, &mut steps);
            entries.into_iter().next()
        }) else {
            continue;
        };
        let format = match &entry.kind {
            b"tx3g" => Format::TimedText,
            b"wvtt" => Format::WebVtt,
            // Bitmap and broadcast captions, and QuickTime's own text: not
            // read, and listed as such.
            code @ (b"c608" | b"c708" | b"stpp" | b"text" | b"mp4s" | b"subp" | b"dvbs") => {
                found.unread.push(super::Unread {
                    id: u64::from(id),
                    codec: crate::bytes::fourcc_name(code),
                    language,
                });
                continue;
            }
            _ => continue,
        };
        let udta = child(parts, b"udta").map(|u| boxes(u.body, &mut steps));
        let udta = udta.as_deref().unwrap_or_default();
        let name = child(udta, b"name")
            .map(|b| {
                String::from_utf8_lossy(b.body)
                    .trim_end_matches('\0')
                    .trim()
                    .to_string()
            })
            .filter(|n| !n.is_empty());
        let kinds = roles(udta);
        let forced = kinds.iter().any(|k| k == "forced-subtitle")
            || forced_only.contains(&id)
            || (format == Format::TimedText
                && Cursor::at(entry.body, 8).u32_be().unwrap_or(0) & ALL_FORCED != 0);
        let hearing_impaired = kinds.iter().any(|k| k == "caption")
            || tagged(udta, "public.accessibility.describes-music-and-sound");
        let (scale, duration) = child(&mdia, b"mdhd")
            .and_then(|b| timed(b.body))
            .unwrap_or((0, 0));
        if scale == 0 {
            continue;
        }
        // The cues: its samples, each lasting until the next starts.
        let mut stream = Stream::new(TrackKind::Video, Codec::Other, String::new());
        stream.max_packets = gather.cues_left().saturating_add(1);
        stream.duration_us = (duration > 0 && duration != u64::MAX).then(|| us(duration, scale));
        stream.shift_us = child(parts, b"edts")
            .map(|e| boxes(e.body, &mut steps))
            .and_then(|e| child(&e, b"elst").and_then(|l| media_time(l.body)))
            .map_or(0, |t| us(t, scale));
        samples(data, &tables(&stbl), scale, &mut stream);
        if fragmented {
            let mut list = [(id, scale, &mut stream)];
            fragments(data, &top, &mut list, mvex.as_deref(), &mut steps);
        }
        let mut track = TextTrack::new(u64::from(id), format, language, name);
        track.default = flags & 1 != 0;
        track.forced = forced;
        track.hearing_impaired = hearing_impaired;
        track.truncated = stream.truncated;
        // The last sample lasts as its time-to-sample table says, where
        // that is less than the track's stated duration.
        let end_us = child(&stbl, b"stts")
            .and_then(|b| decoded_until(b.body))
            .map(|t| us(t, scale).saturating_sub(stream.shift_us))
            .filter(|&t| t > 0)
            .unwrap_or_else(|| stream.end_us());
        let packets = &stream.packets;
        // Whether every cue read is marked forced (`frcd`), and one was.
        let mut every_cue_forced = None;
        for (k, p) in packets.iter().enumerate() {
            let start = stream.shown_us(p);
            let next = packets.get(k + 1).map_or(end_us, |n| stream.shown_us(n));
            let body = &data[p.at..p.at + p.len as usize];
            let (start_ms, end_ms) = (start / 1000, next.max(start) / 1000);
            match gather.sample(&mut track, body.len()) {
                super::Sample::Read => {}
                super::Sample::Skip => continue,
                super::Sample::Stop => break,
            }
            match format {
                Format::TimedText => {
                    let before = track.cues.len();
                    gather.cue(&mut track, start_ms, end_ms, text::tx3g(body));
                    if track.cues.len() > before {
                        let marked = text::tx3g_forced(body, &mut steps);
                        every_cue_forced = Some(every_cue_forced.unwrap_or(true) && marked);
                    }
                }
                _ => {
                    for cue in text::wvtt(body, &mut steps) {
                        gather.cue(&mut track, start_ms, end_ms, cue);
                    }
                }
            }
        }
        track.forced |= every_cue_forced == Some(true);
        found.tracks.push(track);
    }
    found
}

/// Where a time-to-sample table's samples end, in its track's units: the
/// sum of its runs, read to [`MAX_STEPS`] runs.
fn decoded_until(stts: &[u8]) -> Option<u64> {
    let mut c = Cursor::at(stts, 4);
    let n = c.u32_be()?;
    let mut total = 0u64;
    for _ in 0..(n as usize).min(MAX_STEPS) {
        let (Some(count), Some(delta)) = (c.u32_be(), c.u32_be()) else {
            break;
        };
        total = total.saturating_add(u64::from(count) * u64::from(delta));
    }
    Some(total)
}

/// The IDs of the tracks another track names by a `tref` reference of
/// `kind`: `chap`, its chapters (as QuickTime and FFmpeg write them);
/// `forc`, its forced subtitles alone (Apple's pairing).
fn referenced(traks: &[Vec<Bx>], kind: &[u8; 4], steps: &mut usize) -> Vec<u32> {
    let mut ids = Vec::new();
    for parts in traks {
        let Some(tref) = child(parts, b"tref") else {
            continue;
        };
        for r in boxes(tref.body, steps).iter().filter(|b| &b.kind == kind) {
            let mut c = Cursor::at(r.body, 0);
            while let Some(id) = c.u32_be() {
                if ids.len() >= MAX_STEPS {
                    return ids;
                }
                ids.push(id);
            }
        }
    }
    ids
}

/// A `tkhd`'s track ID and flags.
fn tkhd(body: &[u8]) -> Option<(u32, u32)> {
    let mut c = Cursor::new(body);
    let version = c.u8()?;
    let flags = u32::from_be_bytes([0, c.u8()?, c.u8()?, c.u8()?]);
    c.skip(if version == 1 { 16 } else { 8 })?;
    Some((c.u32_be()?, flags))
}

/// An `mdhd`'s language, past its version, flags and times.
fn mdhd_language(body: &[u8]) -> Option<String> {
    let version = *body.first()?;
    let at = if version == 1 { 4 + 28 } else { 4 + 16 };
    super::lang::mdhd(Cursor::at(body, at).u16_be()?)
}

/// An `elng` box's BCP 47 tag, past its version and flags.
fn elng(body: &[u8]) -> Option<String> {
    let tag = String::from_utf8_lossy(body.get(4..)?)
        .trim_end_matches('\0')
        .trim()
        .to_string();
    (!tag.is_empty() && tag.len() <= 64).then_some(tag)
}

/// The DASH roles a track's `kind` boxes give it: each a full box holding
/// a scheme URI and a value, both null-terminated.
fn roles(udta: &[Bx<'_>]) -> Vec<String> {
    udta.iter()
        .filter(|b| &b.kind == b"kind")
        .filter_map(|b| {
            let body = b.body.get(4..)?;
            let mut it = body.split(|&x| x == 0);
            let scheme = it.next()?;
            let value = it.next()?;
            (scheme == b"urn:mpeg:dash:role:2011")
                .then(|| String::from_utf8_lossy(value).into_owned())
        })
        .collect()
}

/// Apple's media characteristic tags (`tagc`) name `tag`.
fn tagged(udta: &[Bx<'_>], tag: &str) -> bool {
    udta.iter()
        .filter(|b| &b.kind == b"tagc")
        .any(|b| String::from_utf8_lossy(b.body).trim_end_matches('\0') == tag)
}
