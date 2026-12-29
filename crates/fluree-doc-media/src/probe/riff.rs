//! RIFF: a WAV file (`WAVE`, and its 64-bit forms RF64 and BW64) and an AVI
//! file (`AVI `). A WebP image is RIFF too (`WEBP`) and is not media: only
//! the two form types are taken.

use super::{Container, Probe, Track, TrackKind, Unreadable};
use crate::bytes::{fourcc_name, ms, Cursor};

/// The container a RIFF file's header names, if it is media.
pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    let magic = data.get(0..4)?;
    let form = data.get(8..12)?;
    match (magic, form) {
        (b"RIFF" | b"RF64" | b"BW64", b"WAVE") => Some(Container::Wav),
        (b"RIFF", b"AVI ") => Some(Container::Avi),
        _ => None,
    }
}

/// A chunk: its id, and its data as the file holds it, cut at the end of
/// the data it sits in when its declared size runs past it (a file cut
/// short, a size a streaming writer left at its maximum).
pub(crate) struct Chunk<'a> {
    pub(crate) id: [u8; 4],
    pub(crate) data: &'a [u8],
    /// Its declared size, which may be more than `data` holds.
    pub(crate) declared: u64,
}

/// The chunks of `data`, in order, each padded to an even size as RIFF
/// pads them, at most `limit` of them.
pub(crate) fn chunks(data: &[u8], limit: usize) -> Vec<Chunk<'_>> {
    let mut out = Vec::new();
    let mut c = Cursor::new(data);
    while out.len() < limit {
        let (Some(id), Some(size)) = (c.fourcc(), c.u32_le()) else {
            break;
        };
        let start = c.pos();
        let end = start.saturating_add(size as usize).min(data.len());
        out.push(Chunk {
            id,
            data: &data[start..end],
            declared: u64::from(size),
        });
        let next = start
            .saturating_add(size as usize)
            .saturating_add(size as usize & 1);
        if next >= data.len() {
            break;
        }
        c = Cursor::at(data, next);
    }
    out
}

/// The most chunks read at one level: a WAV file holds a handful, an AVI
/// header a few per stream.
pub(crate) const MAX_CHUNKS: usize = 4096;

/// The name of a codec a `WAVEFORMATEX` tag names.
pub(crate) fn wave_codec(tag: u16) -> String {
    match tag {
        0x0001 => "PCM".into(),
        0x0002 => "MS ADPCM".into(),
        0x0003 => "PCM (float)".into(),
        0x0006 => "A-law".into(),
        0x0007 => "µ-law".into(),
        0x0011 => "IMA ADPCM".into(),
        0x0031 => "GSM 6.10".into(),
        0x0050 => "MPEG audio".into(),
        0x0055 => "MP3".into(),
        0x00FF | 0x1610 => "AAC".into(),
        0x0160 => "WMA 1".into(),
        0x0161 => "WMA 2".into(),
        0x0162 => "WMA Pro".into(),
        0x0163 => "WMA Lossless".into(),
        0x000A => "WMA Voice".into(),
        0x2000 => "AC-3".into(),
        0xF1AC => "FLAC".into(),
        other => format!("audio format 0x{other:04X}"),
    }
}

pub(super) fn wav(data: &[u8]) -> Result<Probe, Unreadable> {
    let body = &data[12.min(data.len())..];
    let list = chunks(body, MAX_CHUNKS);
    // RF64 and BW64 keep the sizes past 4 GiB in a `ds64` chunk: the RIFF
    // and data sizes, 64 bits each, in that order.
    let ds64_data = list
        .iter()
        .find(|c| &c.id == b"ds64")
        .and_then(|c| Cursor::at(c.data, 8).u64_le());
    let fmt = list
        .iter()
        .find(|c| &c.id == b"fmt ")
        .ok_or_else(|| Unreadable::new("its format chunk (fmt) is missing"))?;
    let mut f = Cursor::new(fmt.data);
    let mut tag = f
        .u16_le()
        .ok_or_else(|| Unreadable::new("its format chunk is cut short"))?;
    let _channels = f.u16_le();
    let _rate = f.u32_le();
    let byte_rate = f.u32_le().unwrap_or(0);
    // WAVE_FORMAT_EXTENSIBLE: the real tag opens the sub-format GUID.
    if tag == 0xFFFE {
        if let Some(sub) = Cursor::at(fmt.data, 24).u16_le() {
            tag = sub;
        }
    }
    let duration_ms = list.iter().find(|c| &c.id == b"data").and_then(|d| {
        // The size the file declares, or the 64-bit one; never more than
        // the bytes it holds, so a size left at its maximum by a writer
        // that never finished is read as what there is.
        // A size of zero is a streaming writer's too.
        let held = d.data.len() as u64;
        let declared = match (d.declared, ds64_data) {
            (0xFFFF_FFFF, Some(big)) => big,
            (0, _) => held,
            (n, _) => n,
        };
        let bytes = declared.min(held);
        ms(bytes, u64::from(byte_rate))
    });
    Ok(Probe {
        container: Container::Wav,
        tracks: vec![Track::new(TrackKind::Audio, wave_codec(tag))],
        duration_ms,
        bytes: data.len() as u64,
    })
}

pub(super) fn avi(data: &[u8]) -> Result<Probe, Unreadable> {
    let body = &data[12.min(data.len())..];
    let top = chunks(body, MAX_CHUNKS);
    let hdrl = top
        .iter()
        .find(|c| &c.id == b"LIST" && c.data.starts_with(b"hdrl"))
        .ok_or_else(|| Unreadable::new("its header list (hdrl) is missing"))?;
    let mut tracks = Vec::new();
    let mut duration_ms: Option<u64> = None;
    let mut frames_us: Option<(u64, u64)> = None;
    let mut total_frames: Option<u64> = None;
    // The streams before: the number its chunks go by, every kind counted.
    let mut streams = 0u64;
    for c in chunks(&hdrl.data[4..], MAX_CHUNKS) {
        match &c.id {
            b"avih" => {
                let mut a = Cursor::new(c.data);
                let us = a.u32_le().unwrap_or(0);
                let frames = Cursor::at(c.data, 16).u32_le().unwrap_or(0);
                frames_us = Some((u64::from(frames), u64::from(us)));
            }
            b"LIST" if c.data.starts_with(b"strl") => {
                let index = streams;
                streams += 1;
                let parts = chunks(&c.data[4..], MAX_CHUNKS);
                let Some(strh) = parts.iter().find(|p| &p.id == b"strh") else {
                    continue;
                };
                let mut h = Cursor::new(strh.data);
                let (Some(kind), Some(handler)) = (h.fourcc(), h.fourcc()) else {
                    continue;
                };
                let scale = Cursor::at(strh.data, 20).u32_le().unwrap_or(0);
                let rate = Cursor::at(strh.data, 24).u32_le().unwrap_or(0);
                let length = Cursor::at(strh.data, 32).u32_le().unwrap_or(0);
                let strf = parts.iter().find(|p| &p.id == b"strf").map(|p| p.data);
                let track = match &kind {
                    b"vids" => {
                        // BITMAPINFOHEADER's compression, else the handler.
                        let code = strf
                            .and_then(|s| Cursor::at(s, 16).fourcc())
                            .unwrap_or(handler);
                        Track::new(TrackKind::Video, video_fourcc(&code))
                    }
                    b"auds" => {
                        let tag = strf.and_then(|s| Cursor::new(s).u16_le()).unwrap_or(0);
                        Track::new(TrackKind::Audio, wave_codec(tag))
                    }
                    _ => continue,
                };
                if tracks.len() < super::MAX_TRACKS {
                    tracks.push(track.with_id(index));
                }
                // dwLength units of dwScale / dwRate seconds.
                let t = (rate > 0)
                    .then(|| ms(u64::from(length) * u64::from(scale), u64::from(rate)))
                    .flatten();
                duration_ms = duration_ms.max(t);
            }
            // OpenDML's total frames, past the first RIFF's.
            b"LIST" if c.data.starts_with(b"odml") => {
                for p in chunks(&c.data[4..], MAX_CHUNKS) {
                    if &p.id == b"dmlh" {
                        total_frames = Cursor::new(p.data).u32_le().map(u64::from);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some((frames, us)) = frames_us {
        let frames = total_frames.unwrap_or(frames);
        let t = frames.checked_mul(us).map(|t| t / 1000);
        duration_ms = duration_ms.max(t.filter(|&t| t > 0));
    }
    Ok(Probe {
        container: Container::Avi,
        tracks,
        duration_ms,
        bytes: data.len() as u64,
    })
}

/// The name of a video codec a four-character code names.
pub(crate) fn video_fourcc(code: &[u8; 4]) -> String {
    let upper: Vec<u8> = code.iter().map(u8::to_ascii_uppercase).collect();
    match &upper[..] {
        b"H264" | b"X264" | b"AVC1" => "H.264".into(),
        b"HEVC" | b"H265" | b"HVC1" => "H.265".into(),
        b"XVID" | b"DIVX" | b"DX50" | b"FMP4" | b"MP4V" => "MPEG-4 Part 2".into(),
        b"MJPG" => "Motion JPEG".into(),
        b"WMV1" => "WMV 7".into(),
        b"WMV2" => "WMV 8".into(),
        b"WMV3" => "WMV 9".into(),
        b"WVC1" | b"WMVA" => "VC-1".into(),
        b"MP42" | b"MP43" => "MS MPEG-4".into(),
        b"VP80" => "VP8".into(),
        b"VP90" => "VP9".into(),
        b"AV01" => "AV1".into(),
        _ => fourcc_name(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend((body.len() as u32).to_le_bytes());
        v.extend(body);
        if body.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    fn riff(form: &[u8; 4], chunks: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = chunks.concat();
        let mut v = b"RIFF".to_vec();
        v.extend(((body.len() + 4) as u32).to_le_bytes());
        v.extend(form);
        v.extend(body);
        v
    }

    fn fmt(tag: u16, byte_rate: u32) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend(tag.to_le_bytes());
        f.extend(1u16.to_le_bytes());
        f.extend(8000u32.to_le_bytes());
        f.extend(byte_rate.to_le_bytes());
        f.extend(2u16.to_le_bytes());
        f.extend(16u16.to_le_bytes());
        f
    }

    #[test]
    fn a_wav_file_is_timed_by_its_data_and_byte_rate() {
        let wav = riff(
            b"WAVE",
            &[chunk(b"fmt ", &fmt(1, 16_000)), chunk(b"data", &[0; 8000])],
        );
        let p = wav_probe(&wav);
        assert_eq!(p.duration_ms, Some(500));
        assert_eq!(p.tracks[0].codec, "PCM");
    }

    fn wav_probe(data: &[u8]) -> Probe {
        assert_eq!(sniff(data), Some(Container::Wav));
        wav(data).unwrap()
    }

    #[test]
    fn a_data_size_past_the_file_is_read_as_what_the_file_holds() {
        // A writer that never finished leaves the size at its maximum: the
        // duration is that of the bytes there, not of four gigabytes.
        let mut wav = riff(
            b"WAVE",
            &[chunk(b"fmt ", &fmt(1, 16_000)), chunk(b"data", &[0; 1600])],
        );
        let at = wav.len() - 1600 - 4;
        wav[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(wav_probe(&wav).duration_ms, Some(100));
    }

    #[test]
    fn webp_and_other_riff_forms_are_not_media() {
        assert_eq!(sniff(b"RIFF\x10\0\0\0WEBPVP8 "), None);
        assert_eq!(sniff(b"RIFF\x10\0\0\0RMIDdata"), None);
        assert_eq!(sniff(b"RIFF\x10\0\0\0AVI LIST"), Some(Container::Avi));
    }

    #[test]
    fn a_wav_file_without_a_format_chunk_is_unreadable() {
        let file = riff(b"WAVE", &[chunk(b"data", &[0; 4])]);
        assert!(wav(&file).is_err());
    }
}
