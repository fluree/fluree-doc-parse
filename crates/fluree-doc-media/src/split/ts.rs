//! The sound of an MPEG transport stream or program stream: the payloads
//! of one audio stream's PES packets, gathered from the transport
//! packets (or program stream packets) that carry them, each timed by its
//! presentation time stamp. AAC there is in ADTS frames and MPEG audio in
//! its own frames already, so the payloads joined are the elementary
//! stream.

use super::demux::{codec_of, Demuxed, NotDemuxed, Stream};
use crate::probe::mpeg_ts::{layout, pack, packet, section, stream};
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

/// The furthest two stamps that follow each other in a stream are taken to
/// be apart, in 90 kHz ticks: ten seconds. Past it, the clock was set anew
/// (a broadcast's splice), and goes on from where it was; ffmpeg does so.
const LEAP: i64 = 10 * 90_000;

/// The 33-bit clock of a transport or program stream, its wrap and its
/// leaps taken out.
#[derive(Default)]
struct Clock {
    last: Option<u64>,
    /// Ticks from the first stamp read to the last.
    now: i64,
    /// The least of them: a stamp of the sound can be a little before the
    /// first picture's, though read after it.
    least: i64,
}

impl Clock {
    /// The ticks from the first stamp read to `pts`, the next one read.
    fn read(&mut self, pts: u64) -> i64 {
        let d = pts.wrapping_sub(self.last.unwrap_or(pts)) & ((1 << 33) - 1);
        let d = if d >= 1 << 32 {
            d as i64 - (1 << 33)
        } else {
            d as i64
        };
        if d.abs() <= LEAP {
            self.now += d;
        }
        self.last = Some(pts);
        self.least = self.least.min(self.now);
        self.now
    }

    /// `ticks` in microseconds from the least of those read.
    fn us(&self, ticks: i64) -> u64 {
        ((ticks - self.least).max(0) as u64).saturating_mul(100) / 9
    }
}

/// Time the packets of `s`, each by its `ticks`, now that the recording's
/// start is known.
fn time(s: &mut Stream, clock: &Clock, ticks: &[i64]) {
    for (p, &t) in s.packets.iter_mut().zip(ticks) {
        p.time_us = clock.us(t);
    }
}

/// Why a stream whose packets are scrambled is not read.
const SCRAMBLED: &str = "it is encrypted: its packets are scrambled";

pub(crate) fn demux_ts(data: &[u8], track: Option<u64>) -> Result<Demuxed, NotDemuxed> {
    let (size, off) =
        layout(data).ok_or_else(|| NotDemuxed("its packets are not in sync".into()))?;
    let mut pmt: Option<u16> = None;
    let mut audio: Option<(u16, Stream)> = None;
    let mut video: Option<u16> = None;
    let mut out = Demuxed::default();
    let mut pending: Vec<u8> = Vec::new();
    // The recording starts with the first thing it shows or plays: the
    // pictures' stamps are read too.
    let mut clock = Clock::default();
    let mut ticks: Vec<i64> = Vec::new();
    // The ticks of the packet being gathered.
    let mut at_ticks = 0i64;
    let flush = |s: &mut Stream, pending: &mut Vec<u8>, t: i64, ticks: &mut Vec<i64>| -> bool {
        let ok = match pes(pending) {
            Some((_, at, _)) if at < pending.len() => {
                let ok = s.push_owned(&pending[at..], 0, true);
                if ok {
                    ticks.push(t);
                }
                ok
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
                pmt = body.as_chunks::<4>().0.iter().find_map(|e| {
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
                    let es = (usize::from(e[3] & 0x0F) << 8) | usize::from(e[4]);
                    let end = (at + 5 + es).min(body.len());
                    match stream(e, &body[at + 5..end]) {
                        Some((TrackKind::Audio, name))
                            if audio.is_none() && track.is_none_or(|t| t == u64::from(es_pid)) =>
                        {
                            audio = Some((
                                es_pid,
                                Stream::new(TrackKind::Audio, codec_of(name), name.into()),
                            ));
                        }
                        Some((TrackKind::Video, _)) => video = video.or(Some(es_pid)),
                        _ => {}
                    }
                    at += 5 + es;
                }
            }
            continue;
        }
        if start && Some(pid) == video {
            if let Some((_, _, Some(pts))) = pes(payload) {
                clock.read(pts);
            }
        }
        if let Some((apid, s)) = audio.as_mut() {
            if pid == *apid {
                if data[at + 3] & 0xC0 != 0 {
                    return Err(NotDemuxed(SCRAMBLED.into()));
                }
                if start {
                    if !flush(s, &mut pending, at_ticks, &mut ticks) {
                        break;
                    }
                    // One without a stamp goes on from the one before.
                    if let Some((_, _, Some(pts))) = pes(payload) {
                        at_ticks = clock.read(pts);
                    }
                }
                if pending.len() + payload.len() <= 1 << 20 {
                    pending.extend_from_slice(payload);
                }
            }
        }
    }
    if let Some((_, mut s)) = audio {
        s.framed = true;
        flush(&mut s, &mut pending, at_ticks, &mut ticks);
        time(&mut s, &clock, &ticks);
        out.audio = Some(s);
    }
    if out.audio.is_none() {
        return Err(NotDemuxed(if video.is_some() {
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
    let mut clock = Clock::default();
    let (mut ticks, mut last) = (Vec::new(), 0i64);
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
        if (0xE0..=0xEF).contains(&b[3]) {
            if let Some((_, _, Some(pts))) = pes(&data[at..end]) {
                clock.read(pts);
            }
        }
        if (0xC0..=0xDF).contains(&b[3]) && id.is_none_or(|i| i == b[3]) {
            id = Some(b[3]);
            if let Some((_, header, pts)) = pes(&data[at..end]) {
                if let Some(pts) = pts {
                    last = clock.read(pts);
                }
                if at + header < end {
                    if !s.push(data.len(), at + header, (end - at - header) as u64, 0, true) {
                        break;
                    }
                    ticks.push(last);
                }
            }
        }
        at = end;
    }
    time(&mut s, &clock, &ticks);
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
    /// The PES packets of the video and of the audio stream read opening,
    /// in the order they are in the file.
    pub(crate) openings: Vec<Opening>,
    /// Where the last whole packet ends.
    pub(crate) end: usize,
    /// The packets left out of every segment, by PID: the audio streams not
    /// read, and then the program maps after the first, which name them.
    left_out: Vec<u16>,
}

impl Index {
    /// The packets of `data` from `from` to `to`, each where one begins,
    /// without those left out.
    pub(crate) fn copy(&self, data: &[u8], from: usize, to: usize, out: &mut Vec<u8>) {
        let span = &data[from..to];
        if self.left_out.is_empty() {
            return out.extend_from_slice(span);
        }
        for unit in span.chunks(self.size) {
            let pid = packet(&unit[unit.len().saturating_sub(188)..]).map(|p| p.0);
            if pid.is_none_or(|pid| !self.left_out.contains(&pid)) {
                out.extend_from_slice(unit);
            }
        }
    }
}

/// The checksum a program table ends with: CRC-32 as MPEG-2 writes it,
/// most significant bit first.
fn crc(bytes: &[u8]) -> u32 {
    bytes.iter().fold(u32::MAX, |crc, b| {
        (0..8).fold(crc ^ (u32::from(*b) << 24), |crc, _| {
            (crc << 1) ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
        })
    })
}

/// The program map packet `p` written again without the streams of
/// `left_out`; `None` where its table goes on in another packet.
fn map_without(p: &[u8], left_out: &[u16]) -> Option<Vec<u8>> {
    let (.., payload, _) = packet(p)?;
    let table = payload.get(1 + usize::from(*payload.first()?)..)?;
    let len = (usize::from(*table.get(1)? & 0x0F) << 8) | usize::from(*table.get(2)?);
    let table = table.get(..(3 + len).checked_sub(4)?)?;
    let info = (usize::from(*table.get(10)? & 0x0F) << 8) | usize::from(*table.get(11)?);
    let mut at = 12 + info;
    let mut kept = table.get(..at)?.to_vec();
    while at < table.len() {
        let e = table.get(at..at + 5)?;
        let end = at + 5 + ((usize::from(e[3] & 0x0F) << 8) | usize::from(e[4]));
        if !left_out.contains(&((u16::from(e[1] & 0x1F) << 8) | u16::from(e[2]))) {
            kept.extend_from_slice(table.get(at..end)?);
        }
        at = end;
    }
    let len = kept.len() + 4 - 3;
    kept[1] = (kept[1] & 0xF0) | (len >> 8) as u8;
    kept[2] = len as u8;
    kept.extend(crc(&kept).to_be_bytes());
    // A payload alone, opening a table at once; the rest is stuffing.
    let mut out = vec![p[0], p[1], p[2], 0x10 | (p[3] & 0x0F), 0];
    out.extend(kept);
    out.resize(188, 0xFF);
    Some(out)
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
/// packets are read; the openings are bounded by the packets. Its sound is
/// the stream of PID `track`, the first where none is told; the others are
/// left out of what is cut.
pub(crate) fn index(data: &[u8], track: Option<u64>) -> Result<Index, String> {
    let (size, off) = layout(data).ok_or("its packets are not in sync")?;
    let mut pmt: Option<u16> = None;
    let (mut pat_packet, mut pmt_packet): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    let mut video: Option<(u16, &'static str)> = None;
    let mut audio: Option<u16> = None;
    let mut left_out: Vec<u16> = Vec::new();
    let mut clock: Option<u16> = None;
    let mut openings = Vec::new();
    let mut ticks: Vec<i64> = Vec::new();
    let mut stamps = Clock::default();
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
                pmt = body.as_chunks::<4>().0.iter().find_map(|e| {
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
                    let es = (usize::from(e[3] & 0x0F) << 8) | usize::from(e[4]);
                    let end = (e_at + 5 + es).min(body.len());
                    match stream(e, &body[e_at + 5..end]) {
                        Some((TrackKind::Video, name)) if video.is_none() => {
                            video = Some((es_pid, name))
                        }
                        Some((TrackKind::Audio, _))
                            if audio.is_none() && track.is_none_or(|t| t == u64::from(es_pid)) =>
                        {
                            audio = Some(es_pid)
                        }
                        Some((TrackKind::Audio, _)) => left_out.push(es_pid),
                        _ => {}
                    }
                    e_at += 5 + es;
                }
                clock = body
                    .get(..2)
                    .map(|b| (u16::from(b[0] & 0x1F) << 8) | u16::from(b[1]));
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
        if p[3] & 0xC0 != 0 {
            return Err(SCRAMBLED.into());
        }
        let Some((_, header, Some(pts))) = pes(payload) else {
            continue;
        };
        let t = stamps.read(pts);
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
    for (o, &t) in openings.iter_mut().zip(&ticks) {
        o.time_us = stamps.us(t);
    }
    let (Some(pat), Some(pmt_p), Some((_, codec))) = (pat_packet, pmt_packet, video) else {
        return Err(if video.is_none() && pmt_packet.is_some() {
            "its program names no video stream".into()
        } else {
            "its program tables are missing".into()
        });
    };
    let mut tables = pat.to_vec();
    if left_out.is_empty() {
        tables.extend(pmt_p);
    } else {
        if clock.is_some_and(|c| left_out.contains(&c)) {
            return Err("its clock is in a sound track that is not read".into());
        }
        let (stamp, p) = pmt_p.split_at(size - 188);
        tables.extend(stamp);
        tables
            .extend(map_without(p, &left_out).ok_or("its program map is longer than one packet")?);
        left_out.extend(pmt);
    }
    Ok(Index {
        size,
        tables,
        video: codec,
        openings,
        end,
        left_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_s_wrap_and_leaps_are_taken_out() {
        let mut c = Clock::default();
        let top = (1u64 << 33) - 90_000;
        let ticks: Vec<i64> = [
            top,
            // The sound, half a second before the picture read first.
            top - 45_000,
            // Past the wrap, two seconds after the first.
            90_000,
            // The clock set anew, hours on, then a second more.
            3_000_000_000,
            3_000_090_000,
        ]
        .map(|p| c.read(p))
        .to_vec();
        assert_eq!(
            ticks.iter().map(|&t| c.us(t)).collect::<Vec<_>>(),
            [500_000, 0, 2_500_000, 2_500_000, 3_500_000]
        );
    }

    fn fixture(name: &str) -> Vec<u8> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/");
        std::fs::read(format!("{dir}{name}")).unwrap()
    }

    #[test]
    fn a_scrambled_stream_is_refused_with_why() {
        let mut data = fixture("seg.ts");
        data.chunks_mut(188).for_each(|p| {
            if u16::from(p[1] & 0x1F) << 8 | u16::from(p[2]) >= 0x100 {
                p[3] |= 0x80;
            }
        });
        // The program map, sent in the clear, is past the streams' numbers.
        let pmt = fixture("seg.ts");
        for (p, clear) in data.chunks_mut(188).zip(pmt.chunks(188)) {
            if packet(clear).is_some_and(|(pid, ..)| pid == 0x1000) {
                p.copy_from_slice(clear);
            }
        }
        assert_eq!(index(&data, None).unwrap_err(), SCRAMBLED);
        assert_eq!(demux_ts(&data, None).unwrap_err().0, SCRAMBLED);
    }
}
