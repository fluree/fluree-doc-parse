//! Flash Video: a nine-byte header (`FLV`, version 1, which of audio and
//! video it holds), then tags, each its type, size and timestamp in
//! milliseconds. Timed by its last tag, the tags walked by their headers.

use super::{Container, Probe, Track, TrackKind, Unreadable};
use crate::bytes::fourcc_name;

pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    let h = data.get(0..9)?;
    (&h[0..3] == b"FLV" && h[3] == 1 && h[4] & !0x05 == 0 && h[5..9] == [0, 0, 0, 9])
        .then_some(Container::Flv)
}

pub(super) fn probe(data: &[u8]) -> Result<Probe, Unreadable> {
    let mut audio: Option<String> = None;
    let mut video: Option<String> = None;
    let mut last: Option<u64> = None;
    // Past the header and the first previous-tag size.
    let mut at = 13;
    let mut steps = 0;
    while steps < super::MAX_STEPS {
        let Some(t) = data.get(at..at + 11) else {
            break;
        };
        steps += 1;
        let kind = t[0] & 0x1F;
        let size = (usize::from(t[1]) << 16) | (usize::from(t[2]) << 8) | usize::from(t[3]);
        let ts = (u64::from(t[7]) << 24)
            | (u64::from(t[4]) << 16)
            | (u64::from(t[5]) << 8)
            | u64::from(t[6]);
        let body = data
            .get(at + 11..(at + 11 + size).min(data.len()))
            .unwrap_or_default();
        match kind {
            8 if audio.is_none() => audio = body.first().map(|&b| audio_codec(b >> 4).into()),
            9 if video.is_none() => video = body.first().map(|&b| video_codec(b, body)),
            8 | 9 | 18 => {}
            // Not a tag: the walk is out of step, or past the end.
            _ => break,
        }
        if kind != 18 {
            last = last.max(Some(ts));
        }
        at += 11 + size + 4;
    }
    let mut tracks = Vec::new();
    if let Some(c) = video {
        tracks.push(Track::new(TrackKind::Video, c));
    }
    if let Some(c) = audio {
        tracks.push(Track::new(TrackKind::Audio, c));
    }
    if tracks.is_empty() {
        return Err(Unreadable::new("it holds no audio or video tag"));
    }
    Ok(Probe {
        container: Container::Flv,
        tracks,
        duration_ms: last,
        bytes: data.len() as u64,
    })
}

fn audio_codec(id: u8) -> &'static str {
    match id {
        0 | 3 => "PCM",
        1 => "ADPCM",
        2 | 14 => "MP3",
        4..=6 => "Nellymoser",
        7 => "A-law",
        8 => "µ-law",
        10 => "AAC",
        11 => "Speex",
        _ => "unknown",
    }
}

fn video_codec(first: u8, body: &[u8]) -> String {
    // Enhanced RTMP: the high bit set, a FourCC after the first byte.
    if first & 0x80 != 0 {
        if let Some(code) = body.get(1..5) {
            return match code {
                b"hvc1" => "H.265".into(),
                b"av01" => "AV1".into(),
                b"vp09" => "VP9".into(),
                b"avc1" => "H.264".into(),
                _ => fourcc_name(code),
            };
        }
    }
    match first & 0x0F {
        2 => "Sorenson H.263",
        3 | 6 => "Screen video",
        4 | 5 => "VP6",
        7 => "H.264",
        12 => "H.265",
        _ => "unknown",
    }
    .into()
}
