//! MPEG transport streams (`.ts`, `.m2ts`) and program streams (`.mpg`,
//! `.vob`).
//!
//! A transport stream is packets of 188 bytes (192 in a Blu-ray `.m2ts`,
//! each after a four-byte timestamp), each opening with the sync byte 0x47.
//! Its program table names the program map, which lists each stream's type;
//! its clock references (PCR) time it, from the first to the last.
//!
//! A program stream is packs, each opening `00 00 01 BA` with a system clock
//! reference (SCR), and packets of each stream by its ID: 0xE0 to 0xEF
//! video, 0xC0 to 0xDF MPEG audio, 0xBD a DVD's private audio.
//!
//! Both are read at their head and their tail only, [`WINDOW`] bytes each:
//! the tables and the first clock are at the head, the last clock at the
//! tail, and a stream of hours is not walked whole.

use super::{Container, Probe, Track, TrackKind, Unreadable};

/// How much of a stream's head, and of its tail, is read.
const WINDOW: usize = 4 << 20;

/// Packets in a row that must open with the sync byte for a file to be
/// taken for a transport stream: a text that happens to start with `G`
/// does not carry on at every 188th byte. A file shorter than that many
/// packets is not taken at all: two `G`s 188 bytes apart are one text in
/// a few thousand, and five packets are a fraction of a second of a
/// recording.
const SYNCED: usize = 5;

/// The packet size and the offset of the first sync byte.
pub(crate) fn layout(data: &[u8]) -> Option<(usize, usize)> {
    [(188, 0), (192, 4)]
        .into_iter()
        .find(|&(size, off)| (0..SYNCED).all(|i| data.get(off + i * size) == Some(&0x47)))
}

pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    if layout(data).is_some() {
        return Some(Container::MpegTs);
    }
    pack(data, 0).map(|_| Container::MpegPs)
}

/// A transport packet's PID, whether it opens a payload unit, and its
/// payload; its clock reference if it carries one.
pub(crate) fn packet(p: &[u8]) -> Option<(u16, bool, &[u8], Option<u64>)> {
    if p.len() < 188 || p[0] != 0x47 {
        return None;
    }
    let pid = (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2]);
    let start = p[1] & 0x40 != 0;
    let control = (p[3] >> 4) & 3;
    let mut at = 4;
    let mut pcr = None;
    if control & 2 != 0 {
        let len = usize::from(p[4]);
        if len > 0 && p[5] & 0x10 != 0 && len >= 7 {
            let b = &p[6..12];
            let base = (u64::from(b[0]) << 25)
                | (u64::from(b[1]) << 17)
                | (u64::from(b[2]) << 9)
                | (u64::from(b[3]) << 1)
                | u64::from(b[4] >> 7);
            let ext = (u64::from(b[4] & 1) << 8) | u64::from(b[5]);
            // It counts to 299 between two ticks of the base: past that
            // the bytes are no clock, and would read past where it wraps.
            pcr = (ext < 300).then_some(base * 300 + ext);
        }
        at = 5 + len;
    }
    let payload = if control & 1 != 0 && at < 188 {
        &p[at..188]
    } else {
        &[][..]
    };
    Some((pid, start, payload, pcr))
}

/// A PSI section opening a payload: its table ID and its body (after the
/// five bytes that follow the length), within the packet.
pub(crate) fn section(payload: &[u8]) -> Option<(u8, &[u8])> {
    let pointer = usize::from(*payload.first()?);
    let s = payload.get(1 + pointer..)?;
    let table = *s.first()?;
    let len = (usize::from(*s.get(1)? & 0x0F) << 8) | usize::from(*s.get(2)?);
    // Past the 5 bytes after the length, less the 4 of the CRC.
    let body = s.get(8..(3 + len).saturating_sub(4).min(s.len()))?;
    Some((table, body))
}

/// What the stream a program map's entry `e` names holds, by its type and
/// the `descriptors` after it: DVB sends AC-3, E-AC-3 and DTS as private
/// data (type 0x06) that only a descriptor tells.
pub(crate) fn stream(e: &[u8], descriptors: &[u8]) -> Option<(TrackKind, &'static str)> {
    let is = |tag: u8| descriptor(descriptors, tag).is_some();
    match e[0] {
        0x06 if is(0x6A) => Some((TrackKind::Audio, "AC-3")),
        0x06 if is(0x7A) => Some((TrackKind::Audio, "E-AC-3")),
        0x06 if is(0x7B) => Some((TrackKind::Audio, "DTS")),
        t => stream_type(t),
    }
}

/// The body of the first descriptor of `tag` among `descriptors`.
fn descriptor(mut descriptors: &[u8], tag: u8) -> Option<&[u8]> {
    while let [t, len, rest @ ..] = descriptors {
        let body = rest.get(..usize::from(*len))?;
        if *t == tag {
            return Some(body);
        }
        descriptors = &rest[body.len()..];
    }
    None
}

fn stream_type(t: u8) -> Option<(TrackKind, &'static str)> {
    use TrackKind::{Audio, Video};
    Some(match t {
        0x01 => (Video, "MPEG-1 video"),
        0x02 => (Video, "MPEG-2 video"),
        0x10 => (Video, "MPEG-4 Part 2"),
        0x1B => (Video, "H.264"),
        0x24 => (Video, "H.265"),
        0xEA => (Video, "VC-1"),
        0x03 => (Audio, "MP2"),
        0x04 => (Audio, "MP2"),
        0x0F => (Audio, "AAC"),
        0x11 => (Audio, "AAC (LATM)"),
        0x80 => (Audio, "PCM"),
        0x81 => (Audio, "AC-3"),
        0x82 | 0x85 | 0x86 => (Audio, "DTS"),
        0x87 => (Audio, "E-AC-3"),
        _ => return None,
    })
}

/// The language a stream's descriptors declare: the first code of an ISO
/// 639 language descriptor (tag 0x0A).
fn language(descriptors: &[u8]) -> Option<String> {
    let code = descriptor(descriptors, 0x0A)?.get(..3)?;
    Some(String::from_utf8_lossy(code).into_owned())
}

pub(super) fn ts(data: &[u8]) -> Result<Probe, Unreadable> {
    let (size, off) = layout(data).ok_or_else(|| Unreadable::new("its packets are not in sync"))?;
    let packets = |from: usize, to: usize| {
        let first = if from <= off {
            off
        } else {
            off + (from - off).div_ceil(size) * size
        };
        (first..to.min(data.len()))
            .step_by(size)
            .filter_map(move |at| data.get(at..at + 188))
    };
    let head_end = data.len().min(WINDOW);
    let mut pmt_pid: Option<u16> = None;
    let mut pcr_pid: Option<u16> = None;
    let mut tracks: Vec<Track> = Vec::new();
    let mut first_pcr: Option<u64> = None;
    for p in packets(0, head_end) {
        let Some((pid, start, payload, pcr)) = packet(p) else {
            continue;
        };
        if pid == 0 && start && pmt_pid.is_none() {
            if let Some((0x00, body)) = section(payload) {
                // The first program that is not the network table.
                pmt_pid = body.as_chunks::<4>().0.iter().find_map(|e| {
                    let program = u16::from_be_bytes([e[0], e[1]]);
                    (program != 0).then(|| (u16::from(e[2] & 0x1F) << 8) | u16::from(e[3]))
                });
            }
        } else if Some(pid) == pmt_pid && start && pcr_pid.is_none() {
            if let Some((0x02, body)) = section(payload) {
                pcr_pid = Some(
                    (u16::from(*body.first().unwrap_or(&0) & 0x1F) << 8)
                        | u16::from(*body.get(1).unwrap_or(&0)),
                );
                let info = (usize::from(*body.get(2).unwrap_or(&0) & 0x0F) << 8)
                    | usize::from(*body.get(3).unwrap_or(&0));
                let mut at = 4 + info;
                while let Some(e) = body.get(at..at + 5) {
                    let es = (usize::from(e[3] & 0x0F) << 8) | usize::from(e[4]);
                    let end = (at + 5 + es).min(body.len());
                    if let Some((kind, codec)) = stream(e, &body[at + 5..end]) {
                        if tracks.len() < super::MAX_TRACKS {
                            let pid = (u64::from(e[1] & 0x1F) << 8) | u64::from(e[2]);
                            tracks.push(
                                Track::new(kind, codec.into())
                                    .with_id(pid)
                                    .with_language(language(&body[at + 5..end])),
                            );
                        }
                    }
                    at += 5 + es;
                }
            }
        }
        if first_pcr.is_none() && pcr.is_some() && pcr_pid.is_none_or(|c| c == pid) {
            first_pcr = pcr;
        }
        if first_pcr.is_some() && pcr_pid.is_some() {
            break;
        }
    }
    if pmt_pid.is_none() || pcr_pid.is_none() {
        return Err(Unreadable::new(
            "its program tables are missing from its first megabytes",
        ));
    }
    let tail = data.len().saturating_sub(WINDOW);
    let last_pcr = packets(tail, data.len())
        .filter_map(packet)
        .filter(|(pid, ..)| Some(*pid) == pcr_pid)
        .filter_map(|(.., pcr)| pcr)
        .next_back();
    // The clock is 33 bits of 90 kHz, times 300: it wraps at 2^33 * 300.
    let duration_ms = match (first_pcr, last_pcr) {
        (Some(a), Some(b)) => {
            let span = if b >= a {
                b - a
            } else {
                b + (1u64 << 33) * 300 - a
            };
            Some(span / 27_000)
        }
        _ => None,
    };
    Ok(Probe {
        container: Container::MpegTs,
        tracks,
        duration_ms,
        bytes: data.len() as u64,
    })
}

/// A pack header at `at`: its system clock reference (90 kHz) and its length.
pub(crate) fn pack(data: &[u8], at: usize) -> Option<(u64, usize)> {
    let b = data.get(at..at + 14)?;
    if b[0..4] != [0, 0, 1, 0xBA] {
        return None;
    }
    if b[4] & 0xC4 == 0x44 {
        // MPEG-2: marker bits 01, then the SCR in 33 bits around markers.
        let scr = (u64::from(b[4] & 0x38) << 27)
            | (u64::from(b[4] & 0x03) << 28)
            | (u64::from(b[5]) << 20)
            | (u64::from(b[6] & 0xF8) << 12)
            | (u64::from(b[6] & 0x03) << 13)
            | (u64::from(b[7]) << 5)
            | (u64::from(b[8]) >> 3);
        Some((scr, 14 + usize::from(b[13] & 7)))
    } else if b[4] & 0xF1 == 0x21 {
        // MPEG-1.
        let scr = (u64::from(b[4] & 0x0E) << 29)
            | (u64::from(b[5]) << 22)
            | (u64::from(b[6] & 0xFE) << 14)
            | (u64::from(b[7]) << 7)
            | (u64::from(b[8]) >> 1);
        Some((scr, 12))
    } else {
        None
    }
}

pub(super) fn ps(data: &[u8]) -> Result<Probe, Unreadable> {
    let (first, _) =
        pack(data, 0).ok_or_else(|| Unreadable::new("its first pack header is cut short"))?;
    let head_end = data.len().min(WINDOW);
    let (mut video, mut audio) = (Vec::new(), Vec::new());
    let mut at = 0;
    let mut steps = 0;
    while at + 6 <= head_end && steps < super::MAX_STEPS {
        steps += 1;
        if let Some((_, len)) = pack(data, at) {
            at += len;
            continue;
        }
        let b = &data[at..at + 6];
        if b[0..3] != [0, 0, 1] || b[3] < 0xB9 {
            // Out of step: on to the next start code.
            match data[at + 1..head_end]
                .windows(3)
                .position(|w| w == [0, 0, 1])
            {
                Some(n) => at += 1 + n,
                None => break,
            }
            continue;
        }
        let id = b[3];
        if id == 0xB9 {
            break;
        }
        match id {
            0xE0..=0xEF if !video.contains(&id) => video.push(id),
            0xC0..=0xDF if !audio.contains(&id) => audio.push(id),
            0xBD if !audio.contains(&id) => audio.push(id),
            _ => {}
        }
        at += 6 + usize::from(u16::from_be_bytes([b[4], b[5]]));
    }
    let mut tracks: Vec<Track> = video
        .iter()
        .map(|_| Track::new(TrackKind::Video, "MPEG-1/2 video".into()))
        .collect();
    // In the order they are met, as ffmpeg numbers them.
    tracks.extend(audio.iter().map(|id| {
        let codec = match id {
            0xBD => "AC-3, DTS or PCM",
            _ => "MPEG audio",
        };
        Track::new(TrackKind::Audio, codec.into())
    }));
    tracks.truncate(super::MAX_TRACKS);
    // The last pack in the tail.
    let tail = data.len().saturating_sub(WINDOW);
    let last = data[tail..]
        .windows(4)
        .rposition(|w| w == [0, 0, 1, 0xBA])
        .and_then(|n| pack(data, tail + n))
        .map(|(scr, _)| scr);
    let duration_ms = last.map(|l| if l >= first { l - first } else { l + (1 << 33) - first } / 90);
    Ok(Probe {
        container: Container::MpegPs,
        tracks,
        duration_ms,
        bytes: data.len() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts_packet(pid: u16, start: bool, pcr: Option<u64>, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![
            0x47,
            ((pid >> 8) as u8 & 0x1F) | if start { 0x40 } else { 0 },
            pid as u8,
        ];
        match pcr {
            Some(clock) => {
                p.push(0x30);
                p.push(7);
                p.push(0x10);
                let base = clock / 300;
                p.extend([
                    (base >> 25) as u8,
                    (base >> 17) as u8,
                    (base >> 9) as u8,
                    (base >> 1) as u8,
                    ((base & 1) << 7) as u8 | 0x7E,
                    0,
                ]);
            }
            None => p.push(0x10),
        }
        p.extend(payload);
        p.resize(188, 0xFF);
        p
    }

    fn psi(table: u8, body: &[u8]) -> Vec<u8> {
        let len = body.len() + 5 + 4;
        let mut s = vec![
            0,
            table,
            0xB0 | (len >> 8) as u8,
            len as u8,
            0,
            1,
            0xC1,
            0,
            0,
        ];
        s.extend(body);
        s.extend([0; 4]);
        s
    }

    #[test]
    fn a_clock_past_what_it_counts_to_is_none() {
        // The first clock at the very top of its base with an extension of
        // 511, the last at zero: read as clocks, their difference is less
        // than nothing.
        let pat = psi(0, &[0, 1, 0xE1, 0x00]);
        let pmt = psi(2, &[0xE1, 0x01, 0xF0, 0x00, 0x1B, 0xE1, 0x01, 0xF0, 0x00]);
        let mut top = ts_packet(0x101, false, Some(((1 << 33) - 1) * 300), &[]);
        top[10] |= 1;
        top[11] = 0xFF;
        let f = [
            ts_packet(0, true, None, &pat),
            ts_packet(0x100, true, None, &pmt),
            top,
            ts_packet(0x101, false, None, &[]),
            ts_packet(0x101, false, None, &[]),
            ts_packet(0x101, false, None, &[]),
            ts_packet(0x101, false, Some(0), &[]),
        ]
        .concat();
        // One clock left: no span but none.
        assert_eq!(ts(&f).unwrap().duration_ms.filter(|&d| d > 0), None);
    }

    #[test]
    fn a_transport_stream_names_its_streams_and_is_timed_by_its_clock() {
        let pat = psi(0, &[0, 1, 0xE1, 0x00]);
        let pmt = psi(
            2,
            &[
                0xE1, 0x01, 0xF0, 0x00, 0x1B, 0xE1, 0x01, 0xF0, 0x00, 0x0F, 0xE1, 0x02, 0xF0, 0x00,
            ],
        );
        let f = [
            ts_packet(0, true, None, &pat),
            ts_packet(0x100, true, None, &pmt),
            ts_packet(0x101, false, Some(27_000_000), &[]),
            ts_packet(0x101, false, None, &[]),
            ts_packet(0x101, false, Some(27_000_000 * 4), &[]),
        ]
        .concat();
        assert_eq!(sniff(&f), Some(Container::MpegTs));
        let p = ts(&f).unwrap();
        assert_eq!(p.duration_ms, Some(3000));
        assert_eq!(
            p.tracks
                .iter()
                .map(|t| t.codec.as_str())
                .collect::<Vec<_>>(),
            ["H.264", "AAC"]
        );
    }

    #[test]
    fn text_opening_with_g_is_no_transport_stream() {
        let mut text = "G".to_string();
        text.push_str(&"lorem ipsum ".repeat(100));
        assert_eq!(sniff(text.as_bytes()), None);
        // A short text with a `G` where a second packet would open, as one
        // in a few thousand has: four packets' worth is not enough.
        let mut short = vec![b'x'; 4 * 188];
        for i in 0..4 {
            short[i * 188] = b'G';
        }
        assert_eq!(sniff(&short), None);
        short.extend(std::iter::repeat_n(b'x', 188));
        short[4 * 188] = b'G';
        assert_eq!(sniff(&short), Some(Container::MpegTs));
    }
}
