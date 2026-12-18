//! ASF: Windows Media files (`.wmv`, `.wma`, `.asf`). A header object holds
//! objects, each a GUID and a 64-bit size: the file properties (the play
//! duration, in 100-nanosecond units, less the preroll), and a stream
//! properties object per stream (audio or video, its codec).

use super::{Container, Probe, Track, TrackKind, Unreadable};
use crate::bytes::Cursor;

/// The GUIDs as ASF stores them: the first three fields little-endian.
const HEADER: [u8; 16] = [
    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const FILE_PROPERTIES: [u8; 16] = [
    0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const STREAM_PROPERTIES: [u8; 16] = [
    0x91, 0x07, 0xDC, 0xB7, 0xB7, 0xA9, 0xCF, 0x11, 0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const AUDIO: [u8; 16] = [
    0x40, 0x9E, 0x69, 0xF8, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
];
const VIDEO: [u8; 16] = [
    0xC0, 0xEF, 0x19, 0xBC, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
];

pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    data.starts_with(&HEADER).then_some(Container::Asf)
}

pub(super) fn probe(data: &[u8]) -> Result<Probe, Unreadable> {
    let mut c = Cursor::at(data, 16);
    let size = c
        .u64_le()
        .ok_or_else(|| Unreadable::new("its header is cut short"))?;
    let end = usize::try_from(size).unwrap_or(usize::MAX).min(data.len());
    let mut at = 30;
    let mut tracks = Vec::new();
    let mut duration_ms = None;
    let mut steps = 0;
    while at + 24 <= end && steps < 4096 {
        steps += 1;
        let mut o = Cursor::at(data, at);
        let (Some(guid), Some(len)) = (o.take(16), o.u64_le()) else {
            break;
        };
        if len < 24 {
            break;
        }
        let body_end = at
            .saturating_add(usize::try_from(len).unwrap_or(usize::MAX))
            .min(end);
        let body = &data[at + 24..body_end];
        if guid == FILE_PROPERTIES {
            let mut f = Cursor::at(body, 16 + 8 + 8 + 8);
            let play = f.u64_le();
            let _send = f.u64_le();
            let preroll = f.u64_le().unwrap_or(0);
            duration_ms = play.map(|p| (p / 10_000).saturating_sub(preroll));
        } else if guid == STREAM_PROPERTIES && tracks.len() < super::MAX_TRACKS {
            let kind = body.get(0..16);
            // Past the two GUIDs, the time offset, two lengths, flags and a
            // reserved field: the type-specific data.
            let specific = body.get(54..).unwrap_or_default();
            if kind == Some(&AUDIO[..]) {
                let tag = Cursor::new(specific).u16_le().unwrap_or(0);
                tracks.push(Track::new(TrackKind::Audio, super::riff::wave_codec(tag)));
            } else if kind == Some(&VIDEO[..]) {
                // Width, height, a flag, a size: then BITMAPINFOHEADER.
                let code = Cursor::at(specific, 11 + 16).fourcc().unwrap_or(*b"????");
                tracks.push(Track::new(
                    TrackKind::Video,
                    super::riff::video_fourcc(&code),
                ));
            }
        }
        at = body_end;
    }
    if tracks.is_empty() {
        return Err(Unreadable::new("its header names no audio or video stream"));
    }
    Ok(Probe {
        container: Container::Asf,
        tracks,
        duration_ms,
        bytes: data.len() as u64,
    })
}
