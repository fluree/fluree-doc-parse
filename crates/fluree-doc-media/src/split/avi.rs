//! The packets of an AVI file: each stream's header (`strh`) sets its clock
//! and its format (`strf`) its codec; the `movi` list holds its chunks,
//! `NNdc` or `NNdb` for the pictures of stream `NN`, `NNwb` for its sound,
//! in the order they are played; the `idx1` index flags the keyframes.
//! OpenDML files (past 1 GB) go on in `AVIX` lists, whose chunks are read
//! too; their keyframes are told by the codec where no index flags them.

use super::demux::{codec_of, Codec, Demuxed, NotDemuxed, Pcm, Stream, MAX_CONFIG};
use crate::bytes::Cursor;
use crate::probe::riff::{chunks, video_fourcc, wave_codec, MAX_CHUNKS};
use crate::probe::{TrackKind, MAX_STEPS};

/// A stream as its header list sets it.
struct Head {
    kind: TrackKind,
    scale: u64,
    rate: u64,
    /// Bytes a sample for audio of constant size (PCM); 0 where each chunk
    /// is one unit of `scale / rate` seconds.
    sample_size: u64,
    /// When it starts, in units of `scale / rate` seconds.
    start: u64,
    stream: Stream,
}

pub(crate) fn demux(data: &[u8], audio: Option<u64>) -> Result<Demuxed, NotDemuxed> {
    let body = &data[12.min(data.len())..];
    let top = chunks(body, MAX_CHUNKS);
    let hdrl = top
        .iter()
        .find(|c| &c.id == b"LIST" && c.data.starts_with(b"hdrl"))
        .ok_or_else(|| NotDemuxed("its header list (hdrl) is missing".into()))?;
    let mut heads: Vec<Option<Head>> = Vec::new();
    for c in chunks(&hdrl.data[4..], MAX_CHUNKS) {
        if !(&c.id == b"LIST" && c.data.starts_with(b"strl")) {
            continue;
        }
        heads.push(head(&chunks(&c.data[4..], MAX_CHUNKS)));
    }
    // One audio and the first video stream are kept, by index.
    let audio = heads.iter().enumerate().position(|(i, h)| {
        h.as_ref().is_some_and(|h| h.kind == TrackKind::Audio)
            && audio.is_none_or(|a| a == i as u64)
    });
    let video = heads
        .iter()
        .position(|h| h.as_ref().is_some_and(|h| h.kind == TrackKind::Video));
    if audio.is_none() && video.is_none() {
        return Err(NotDemuxed(
            "its header names no audio or video stream".into(),
        ));
    }
    // The keyframe flags of the index, by stream, in order.
    let mut keys: Vec<Vec<bool>> = vec![Vec::new(); heads.len()];
    let idx1 = top.iter().find(|c| &c.id == b"idx1");
    if let Some(idx) = idx1 {
        let mut c = Cursor::new(idx.data);
        let mut n = 0usize;
        while n < MAX_STEPS {
            let (Some(id), Some(flags)) = (c.fourcc(), c.u32_le()) else {
                break;
            };
            if c.skip(8).is_none() {
                break;
            }
            n += 1;
            if let Some(s) = stream_number(&id).filter(|&s| s < keys.len()) {
                if Some(s) == video {
                    keys[s].push(flags & 0x10 != 0);
                }
            }
        }
    }
    // The movie lists: the first RIFF's, then each `AVIX` RIFF's.
    let mut movies: Vec<&[u8]> = top
        .iter()
        .filter(|c| &c.id == b"LIST" && c.data.starts_with(b"movi"))
        .map(|c| &c.data[4..])
        .collect();
    // Past the first RIFF, as its header sizes it: `RIFF....AVIX` lists.
    let first = Cursor::at(data, 4)
        .u32_le()
        .map_or(data.len(), |n| (n as usize).saturating_add(8));
    let mut at = first.saturating_add(first & 1);
    let mut steps = 0usize;
    while at.saturating_add(12) <= data.len() && steps < 4096 {
        steps += 1;
        if &data[at..at + 4] != b"RIFF" || &data[at + 8..at + 12] != b"AVIX" {
            break;
        }
        let len = Cursor::at(data, at + 4).u32_le().unwrap_or(0) as usize;
        let end = (at + 8).saturating_add(len).min(data.len());
        // A length too short for the type itself holds no list.
        for c in chunks(data.get(at + 12..end).unwrap_or_default(), MAX_CHUNKS) {
            if &c.id == b"LIST" && c.data.starts_with(b"movi") {
                movies.push(&c.data[4..]);
            }
        }
        at = end.saturating_add(len & 1);
    }
    // Chunks read of each stream kept, and bytes, to time the next.
    let mut counts = vec![(0u64, 0u64); heads.len()];
    let mut steps = 0usize;
    for movi in movies {
        walk(
            data,
            movi,
            &mut heads,
            &keys,
            (audio, video),
            &mut counts,
            &mut steps,
            0,
        );
    }
    let mut out = Demuxed::default();
    let mut take = |i: Option<usize>| {
        i.and_then(|i| heads[i].take()).map(|h| {
            let mut s = h.stream;
            if steps >= MAX_STEPS {
                s.truncated = true;
            }
            s
        })
    };
    out.audio = take(audio);
    out.video = take(video);
    Ok(out)
}

/// A stream's header list: its kind, clock and codec.
fn head(parts: &[crate::probe::riff::Chunk<'_>]) -> Option<Head> {
    let strh = parts.iter().find(|p| &p.id == b"strh")?;
    let strf = parts
        .iter()
        .find(|p| &p.id == b"strf")
        .map(|p| p.data)
        .unwrap_or_default();
    let mut h = Cursor::new(strh.data);
    let (kind, handler) = (h.fourcc()?, h.fourcc()?);
    let scale = u64::from(Cursor::at(strh.data, 20).u32_le().unwrap_or(0));
    let rate = u64::from(Cursor::at(strh.data, 24).u32_le().unwrap_or(0));
    let sample_size = u64::from(Cursor::at(strh.data, 44).u32_le().unwrap_or(0));
    // A start past an hour is no real one: ffmpeg takes it for none too.
    let start = Cursor::at(strh.data, 28)
        .u32_le()
        .map(u64::from)
        .filter(|s| s.saturating_mul(scale) <= rate.saturating_mul(3600))
        .unwrap_or(0);
    let (kind, stream) = match &kind {
        b"vids" => {
            let code = Cursor::at(strf, 16).fourcc().unwrap_or(handler);
            let name = video_fourcc(&code);
            let mut s = Stream::new(TrackKind::Video, codec_of(&name), name);
            s.width = Cursor::at(strf, 4).u32_le().unwrap_or(0);
            s.height = Cursor::at(strf, 8)
                .u32_le()
                .map_or(0, |h| (h as i32).unsigned_abs());
            (TrackKind::Video, s)
        }
        b"auds" => {
            let mut f = Cursor::new(strf);
            let mut tag = f.u16_le().unwrap_or(0);
            let channels = f.u16_le().unwrap_or(0);
            let srate = f.u32_le().unwrap_or(0);
            let bits = Cursor::at(strf, 14).u16_le().unwrap_or(0);
            if tag == 0xFFFE {
                tag = Cursor::at(strf, 24).u16_le().unwrap_or(tag);
            }
            let name = wave_codec(tag);
            let mut s = Stream::new(TrackKind::Audio, codec_of(&name), name);
            s.channels = channels;
            s.rate = srate;
            if tag == 0x0050 {
                s.codec = Codec::MpegAudio;
            }
            match tag {
                1 => {
                    s.codec = Codec::Pcm(Pcm {
                        bits,
                        big_endian: false,
                        float: false,
                        signed_8: false,
                    })
                }
                3 => {
                    s.codec = Codec::Pcm(Pcm {
                        bits,
                        big_endian: false,
                        float: true,
                        signed_8: false,
                    })
                }
                // AAC's AudioSpecificConfig is the format's extra bytes.
                0x00FF => {
                    let extra = usize::from(Cursor::at(strf, 16).u16_le().unwrap_or(0));
                    s.config = strf
                        .get(18..18 + extra.min(MAX_CONFIG))
                        .unwrap_or_default()
                        .to_vec();
                }
                _ => {}
            }
            (TrackKind::Audio, s)
        }
        _ => return None,
    };
    let mut stream = stream;
    if strh.data.len() + strf.len() + 16 <= MAX_CONFIG {
        stream.entry = super::avi_write::chunk(b"strh", strh.data);
        stream.entry.extend(super::avi_write::chunk(b"strf", strf));
    }
    Some(Head {
        kind,
        scale,
        rate,
        sample_size,
        start,
        stream,
    })
}

/// The stream a chunk id (`01wb`) names.
fn stream_number(id: &[u8; 4]) -> Option<usize> {
    let d = |b: u8| (b as char).to_digit(10).map(|d| d as usize);
    Some(d(id[0])? * 10 + d(id[1])?)
}

/// Walk a movie list (and the `rec ` lists inside it), adding each chunk
/// of the streams kept as a packet.
#[allow(clippy::too_many_arguments)]
fn walk(
    data: &[u8],
    movi: &[u8],
    heads: &mut [Option<Head>],
    keys: &[Vec<bool>],
    kept: (Option<usize>, Option<usize>),
    counts: &mut [(u64, u64)],
    steps: &mut usize,
    depth: u8,
) {
    for c in chunks(movi, MAX_STEPS) {
        *steps += 1;
        if *steps >= MAX_STEPS {
            return;
        }
        if &c.id == b"LIST" {
            if depth < 2 && c.data.len() >= 4 {
                walk(
                    data,
                    &c.data[4..],
                    heads,
                    keys,
                    kept,
                    counts,
                    steps,
                    depth + 1,
                );
            }
            continue;
        }
        let Some(n) = stream_number(&c.id) else {
            continue;
        };
        if Some(n) != kept.0 && Some(n) != kept.1 {
            continue;
        }
        let Some(Some(h)) = heads.get_mut(n) else {
            continue;
        };
        let (count, bytes) = counts[n];
        let units = bytes.checked_div(h.sample_size).unwrap_or(count);
        let time_us = super::demux::us(
            h.start.saturating_add(units).saturating_mul(h.scale),
            h.rate,
        );
        let key = match h.kind {
            TrackKind::Audio => true,
            TrackKind::Video => keys[n]
                .get(count as usize)
                .copied()
                .unwrap_or_else(|| sniff_key(h.stream.codec, c.data)),
        };
        counts[n] = (count + 1, bytes + c.data.len() as u64);
        let at = super::demux::offset_in(data, c.data);
        if !h
            .stream
            .push(data.len(), at, c.data.len() as u64, time_us, key)
        {
            return;
        }
    }
}

/// Whether a frame no index flags is a keyframe, by its codec: a VP8 frame
/// tag's low bit clear; an H.264 access unit holding an IDR slice.
pub(crate) fn sniff_key(codec: Codec, frame: &[u8]) -> bool {
    match codec {
        Codec::Vp8 => frame.first().is_some_and(|b| b & 1 == 0),
        Codec::H264 => {
            super::demux::annexb_nals(frame).any(|n| n.first().is_some_and(|b| b & 0x1F == 5))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_part_past_the_first_too_short_for_its_type_holds_nothing() {
        let mut data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/seg.avi"
        ))
        .unwrap();
        let packets = |d: &[u8]| super::demux(d, None).unwrap().video.unwrap().packets.len();
        let whole = packets(&data);
        for len in 0..5u8 {
            data.extend([b'R', b'I', b'F', b'F', len, 0, 0, 0]);
            data.extend(b"AVIX");
            assert_eq!(packets(&data), whole);
            data.truncate(data.len() - 12);
        }
    }
}
