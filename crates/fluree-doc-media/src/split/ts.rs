//! The sound of an MPEG transport stream or program stream: the payloads
//! of its first audio stream's PES packets, gathered from the transport
//! packets (or program stream packets) that carry them, each timed by its
//! presentation time stamp. AAC there is in ADTS frames and MPEG audio in
//! its own frames already, so the payloads joined are the elementary
//! stream. Pictures are not read from these containers: their packets are
//! scattered as the sound's are, and the video they carry (MPEG-2, H.264
//! in broadcast) is decoded by no decoder this crate builds by default.

use super::demux::{codec_of, Demuxed, NotDemuxed, Stream};
use crate::probe::mpeg_ts::{layout, pack, packet, section, stream_type};
use crate::probe::{TrackKind, MAX_STEPS};

/// A PES packet's header: its stream ID, where its payload starts, and its
/// presentation time stamp (90 kHz) if it has one.
fn pes(b: &[u8]) -> Option<(u8, usize, Option<u64>)> {
    if b.len() < 9 || b[0..3] != [0, 0, 1] {
        return None;
    }
    let id = b[3];
    // MPEG-2 PES header: flags, then its length.
    if b[6] & 0xC0 == 0x80 {
        let header = 9 + usize::from(b[8]);
        let pts = (b[7] & 0x80 != 0).then(|| b.get(9..14)).flatten().map(|t| {
            (u64::from(t[0] & 0x0E) << 29)
                | (u64::from(t[1]) << 22)
                | (u64::from(t[2] & 0xFE) << 14)
                | (u64::from(t[3]) << 7)
                | (u64::from(t[4]) >> 1)
        });
        return Some((id, header, pts));
    }
    // MPEG-1: stuffing, an optional buffer size, then the stamps.
    let mut at = 6;
    while b.get(at) == Some(&0xFF) && at < 6 + 16 {
        at += 1;
    }
    if b.get(at)? & 0xC0 == 0x40 {
        at += 2;
    }
    let f = *b.get(at)?;
    let (skip, pts) = match f >> 4 {
        2 => (5, true),
        3 => (10, true),
        _ => (1, false),
    };
    let pts = pts.then(|| b.get(at..at + 5)).flatten().map(|t| {
        (u64::from(t[0] & 0x0E) << 29)
            | (u64::from(t[1]) << 22)
            | (u64::from(t[2] & 0xFE) << 14)
            | (u64::from(t[3]) << 7)
            | (u64::from(t[4]) >> 1)
    });
    Some((id, at + skip, pts))
}

/// The time of a 90 kHz stamp from the first one, in microseconds, the
/// 33-bit clock's wrap taken into account.
fn since(first: u64, pts: u64) -> u64 {
    let ticks = if pts >= first {
        pts - first
    } else {
        pts + (1 << 33) - first
    };
    ticks * 100 / 9
}

pub(crate) fn demux_ts(data: &[u8]) -> Result<Demuxed, NotDemuxed> {
    let (size, off) =
        layout(data).ok_or_else(|| NotDemuxed("its packets are not in sync".into()))?;
    let mut pmt: Option<u16> = None;
    let mut audio: Option<(u16, Stream)> = None;
    let mut video_named = false;
    let mut out = Demuxed::default();
    let mut pending: Vec<u8> = Vec::new();
    let mut first_pts: Option<u64> = None;
    let mut pending_pts: Option<u64> = None;
    let flush = |s: &mut Stream,
                 pending: &mut Vec<u8>,
                 pts: Option<u64>,
                 first: &mut Option<u64>|
     -> bool {
        let ok = match pes(pending) {
            Some((_, at, p)) if at < pending.len() => {
                let p = p.or(pts);
                let t = match (p, *first) {
                    (Some(p), None) => {
                        *first = Some(p);
                        0
                    }
                    (Some(p), Some(f)) => since(f, p),
                    (None, _) => s.packets.last().map_or(0, |l| l.time_us),
                };
                s.push_owned(&pending[at..], t, true)
            }
            _ => true,
        };
        pending.clear();
        ok
    };
    let mut steps = 0usize;
    for at in (off..data.len()).step_by(size) {
        steps += 1;
        if steps > MAX_STEPS {
            break;
        }
        let Some((pid, start, payload, _)) = data.get(at..at + 188).and_then(packet) else {
            continue;
        };
        if pid == 0 && start && pmt.is_none() {
            if let Some((0x00, body)) = section(payload) {
                pmt = body.chunks_exact(4).find_map(|e| {
                    let program = u16::from_be_bytes([e[0], e[1]]);
                    (program != 0).then(|| (u16::from(e[2] & 0x1F) << 8) | u16::from(e[3]))
                });
            }
            continue;
        }
        if Some(pid) == pmt && start && audio.is_none() {
            if let Some((0x02, body)) = section(payload) {
                let info = (usize::from(*body.get(2).unwrap_or(&0) & 0x0F) << 8)
                    | usize::from(*body.get(3).unwrap_or(&0));
                let mut at = 4 + info;
                while let Some(e) = body.get(at..at + 5) {
                    let es_pid = (u16::from(e[1] & 0x1F) << 8) | u16::from(e[2]);
                    match stream_type(e[0]) {
                        Some((TrackKind::Audio, name)) if audio.is_none() => {
                            audio = Some((
                                es_pid,
                                Stream::new(TrackKind::Audio, codec_of(name), name.into()),
                            ));
                        }
                        Some((TrackKind::Video, _)) => video_named = true,
                        _ => {}
                    }
                    let es = (usize::from(e[3] & 0x0F) << 8) | usize::from(e[4]);
                    at += 5 + es;
                }
            }
            continue;
        }
        if let Some((apid, s)) = audio.as_mut() {
            if pid == *apid {
                if start {
                    if !flush(s, &mut pending, pending_pts, &mut first_pts) {
                        break;
                    }
                    pending_pts = None;
                }
                if pending.len() + payload.len() <= 1 << 20 {
                    pending.extend_from_slice(payload);
                }
            }
        }
    }
    if let Some((_, mut s)) = audio {
        s.framed = true;
        flush(&mut s, &mut pending, pending_pts, &mut first_pts);
        out.audio = Some(s);
    }
    if out.audio.is_none() {
        return Err(NotDemuxed(if video_named {
            "its program names no audio stream".into()
        } else {
            "its program tables are missing".into()
        }));
    }
    Ok(out)
}

pub(crate) fn demux_ps(data: &[u8]) -> Result<Demuxed, NotDemuxed> {
    pack(data, 0).ok_or_else(|| NotDemuxed("its first pack header is cut short".into()))?;
    let mut s = Stream::new(TrackKind::Audio, codec_of("MP2"), "MPEG audio".into());
    let mut id: Option<u8> = None;
    let mut first: Option<u64> = None;
    let (mut at, mut steps) = (0usize, 0usize);
    while at + 6 <= data.len() && steps < MAX_STEPS {
        steps += 1;
        if let Some((_, len)) = pack(data, at) {
            at += len;
            continue;
        }
        let b = &data[at..at + 6];
        if b[0..3] != [0, 0, 1] || b[3] < 0xB9 {
            match data[at + 1..].windows(3).position(|w| w == [0, 0, 1]) {
                Some(n) => at += 1 + n,
                None => break,
            }
            continue;
        }
        if b[3] == 0xB9 {
            break;
        }
        let len = usize::from(u16::from_be_bytes([b[4], b[5]]));
        let end = (at + 6 + len).min(data.len());
        if (0xC0..=0xDF).contains(&b[3]) && id.is_none_or(|i| i == b[3]) {
            id = Some(b[3]);
            if let Some((_, header, pts)) = pes(&data[at..end]) {
                let t = match (pts, first) {
                    (Some(p), None) => {
                        first = Some(p);
                        0
                    }
                    (Some(p), Some(f)) => since(f, p),
                    (None, _) => s.packets.last().map_or(0, |l| l.time_us),
                };
                if at + header < end
                    && !s.push(data.len(), at + header, (end - at - header) as u64, t, true)
                {
                    break;
                }
            }
        }
        at = end;
    }
    s.framed = true;
    if id.is_none() {
        return Err(NotDemuxed(
            "it holds no MPEG audio stream (a DVD's AC-3 or PCM is not read)".into(),
        ));
    }
    Ok(Demuxed {
        audio: Some(s),
        video: None,
    })
}

/// A PES packet opening in a transport stream, as [`index`] lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Opening {
    /// Where the transport packet holding its start begins in the file
    /// (its four-byte timestamp first, in a 192-byte stream).
    pub(crate) at: usize,
    /// Its presentation time, in microseconds from the stream's first.
    pub(crate) time_us: u64,
    /// A picture of the video stream, not a frame of its sound.
    pub(crate) video: bool,
    /// A picture a decoder can start from.
    pub(crate) key: bool,
}

/// A transport stream as [`index`] reads it to be cut at its keyframes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Index {
    /// Bytes a packet: 188, or 192 with its timestamp.
    pub(crate) size: usize,
    /// The program association and program map packets, whole, the first of
    /// each: put at the head of every segment, so each names its streams.
    pub(crate) tables: Vec<u8>,
    /// The video stream's codec, as the program map names it.
    pub(crate) video: &'static str,
    /// The PES packets of the video and of the first audio stream opening,
    /// in the order they are in the file.
    pub(crate) openings: Vec<Opening>,
    /// Where the last whole packet ends.
    pub(crate) end: usize,
}

/// Whether the start of a picture's PES payload, `es`, opens a picture a
/// decoder can start from, by its codec's own headers: an H.264 IDR slice
/// or sequence parameter set, an H.265 random-access picture or video
/// parameter set, an MPEG-1 or MPEG-2 sequence or group-of-pictures header.
/// Read from the first transport packet's payload alone: where the header
/// is further on, the random access indicator is what tells.
fn opens_a_key(codec: &str, es: &[u8]) -> bool {
    let mut i = 0;
    while i + 4 <= es.len() {
        if es[i] == 0 && es[i + 1] == 0 && es[i + 2] == 1 {
            let b = es[i + 3];
            let key = match codec {
                "H.264" => matches!(b & 0x1F, 5 | 7),
                "H.265" => matches!((b >> 1) & 0x3F, 16..=21 | 32),
                "MPEG-1 video" | "MPEG-2 video" => matches!(b, 0xB3 | 0xB8),
                _ => false,
            };
            if key {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

/// The keyframes of a transport stream and the openings of its sound's
/// packets, found without decoding: a picture is a keyframe where its
/// first transport packet sets the random access indicator, or where its
/// codec's headers open it ([`opens_a_key`]). At most [`MAX_STEPS`]
/// packets are read; the openings are bounded by the packets.
pub(crate) fn index(data: &[u8]) -> Result<Index, String> {
    let (size, off) = layout(data).ok_or("its packets are not in sync")?;
    let mut pmt: Option<u16> = None;
    let (mut pat_packet, mut pmt_packet): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    let mut video: Option<(u16, &'static str)> = None;
    let mut audio: Option<u16> = None;
    let mut openings = Vec::new();
    let mut ticks: Vec<i64> = Vec::new();
    let mut first: Option<u64> = None;
    let mut end = 0;
    for (steps, at) in (off..data.len()).step_by(size).enumerate() {
        if steps >= MAX_STEPS {
            break;
        }
        let unit = at - off;
        let Some(p) = data.get(at..at + 188) else {
            break;
        };
        if data.len() < unit + size {
            break;
        }
        end = unit + size;
        let Some((pid, start, payload, _)) = packet(p) else {
            continue;
        };
        if pid == 0 && start && pat_packet.is_none() {
            if let Some((0x00, body)) = section(payload) {
                pmt = body.chunks_exact(4).find_map(|e| {
                    let program = u16::from_be_bytes([e[0], e[1]]);
                    (program != 0).then(|| (u16::from(e[2] & 0x1F) << 8) | u16::from(e[3]))
                });
                pat_packet = Some(&data[unit..unit + size]);
            }
            continue;
        }
        if Some(pid) == pmt && start && pmt_packet.is_none() {
            if let Some((0x02, body)) = section(payload) {
                let info = (usize::from(*body.get(2).unwrap_or(&0) & 0x0F) << 8)
                    | usize::from(*body.get(3).unwrap_or(&0));
                let mut e_at = 4 + info;
                while let Some(e) = body.get(e_at..e_at + 5) {
                    let es_pid = (u16::from(e[1] & 0x1F) << 8) | u16::from(e[2]);
                    match stream_type(e[0]) {
                        Some((TrackKind::Video, name)) if video.is_none() => {
                            video = Some((es_pid, name))
                        }
                        Some((TrackKind::Audio, _)) if audio.is_none() => audio = Some(es_pid),
                        _ => {}
                    }
                    let es = (usize::from(e[3] & 0x0F) << 8) | usize::from(e[4]);
                    e_at += 5 + es;
                }
                pmt_packet = Some(&data[unit..unit + size]);
            }
            continue;
        }
        if !start {
            continue;
        }
        let is_video = video.is_some_and(|v| v.0 == pid);
        if !is_video && audio != Some(pid) {
            continue;
        }
        let Some((_, header, Some(pts))) = pes(payload) else {
            continue;
        };
        // Ticks from the first stamp, signed: a stamp of the sound can be
        // a little before the first picture's, and the clock wraps.
        let f = *first.get_or_insert(pts);
        let d = (pts.wrapping_sub(f)) & ((1 << 33) - 1);
        let t = if d >= 1 << 32 {
            d as i64 - (1 << 33)
        } else {
            d as i64
        };
        // The random access indicator: an adaptation field (control bit
        // 2) of some length whose flags set 0x40.
        let rai = p[3] & 0x20 != 0 && p[4] > 0 && p[5] & 0x40 != 0;
        let key = is_video
            && (rai
                || opens_a_key(
                    video.map_or("", |v| v.1),
                    payload.get(header..).unwrap_or(&[]),
                ));
        ticks.push(t);
        openings.push(Opening {
            at: unit,
            time_us: 0,
            video: is_video,
            key,
        });
    }
    let base = ticks.iter().copied().min().unwrap_or(0);
    for (o, t) in openings.iter_mut().zip(&ticks) {
        o.time_us = ((t - base) as u64).saturating_mul(100) / 9;
    }
    let (Some(pat), Some(pmt_p), Some((_, codec))) = (pat_packet, pmt_packet, video) else {
        return Err(if video.is_none() && pmt_packet.is_some() {
            "its program names no video stream".into()
        } else {
            "its program tables are missing".into()
        });
    };
    let mut tables = pat.to_vec();
    tables.extend(pmt_p);
    Ok(Index {
        size,
        tables,
        video: codec,
        openings,
        end,
    })
}
