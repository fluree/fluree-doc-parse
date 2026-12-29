//! The packets of a Matroska or WebM file: its tracks element names each
//! track's codec and private data; its clusters hold blocks, each a frame
//! of one track (or several, laced), timed from its cluster's timestamp,
//! a `SimpleBlock` flagged a keyframe or a `BlockGroup` that references no
//! other block. Cues are not needed: the keyframes are flagged in place.

use super::demux::{codec_of, Codec, Demuxed, NotDemuxed, Pcm, Stream, MAX_CONFIG};
use crate::probe::ebml::codec_name;
use crate::probe::ebml::{
    children, doc_type, element, float, signed_float, uint, El, BLOCK, BLOCK_GROUP, CLUSTER,
    CODEC_ID, INFO, SEGMENT, SIMPLE_BLOCK, TIMESTAMP, TIMESTAMP_SCALE, TOP_LEVEL, TRACKS,
    TRACK_ENTRY, TRACK_TYPE,
};
use crate::probe::{TrackKind, MAX_STEPS};

const TRACK_NUMBER: u32 = 0xD7;
const CODEC_PRIVATE: u32 = 0x63A2;
const VIDEO: u32 = 0xE0;
const PIXEL_WIDTH: u32 = 0xB0;
const PIXEL_HEIGHT: u32 = 0xBA;
/// How the picture is projected, its roll in degrees counter-clockwise: what
/// a video rotated without being encoded again says.
const PROJECTION: u32 = 0x7670;
const PROJECTION_POSE_ROLL: u32 = 0x7675;
const AUDIO: u32 = 0xE1;
const SAMPLING_FREQUENCY: u32 = 0xB5;
const CHANNELS: u32 = 0x9F;
const BIT_DEPTH: u32 = 0x6264;
const CONTENT_ENCODINGS: u32 = 0x6D80;
const CONTENT_ENCODING: u32 = 0x6240;
const CONTENT_COMPRESSION: u32 = 0x5034;
const CONTENT_COMP_ALGO: u32 = 0x4254;
const CONTENT_COMP_SETTINGS: u32 = 0x4255;
const CONTENT_ENCRYPTION: u32 = 0x5035;
/// Nanoseconds of sound an encoder primes its decoder with: the blocks'
/// times are that much after what they hold is heard.
const CODEC_DELAY: u32 = 0x56AA;
/// Nanoseconds a frame lasts, where the track states it.
const DEFAULT_DURATION: u32 = 0x23_E383;
const REFERENCE_BLOCK: u32 = 0xFB;

/// The most frames one laced block is read as: Matroska's lacing counts
/// them in a byte.
const MAX_LACED: usize = 256;

pub(crate) fn demux(data: &[u8], audio: Option<u64>) -> Result<Demuxed, NotDemuxed> {
    let (_, after) =
        doc_type(data).ok_or_else(|| NotDemuxed("its EBML header is cut short".into()))?;
    let mut steps = 0usize;
    let mut at = after;
    let segment = loop {
        let e = element(data, at, data.len())
            .ok_or_else(|| NotDemuxed("it holds no segment".into()))?;
        if e.id == SEGMENT {
            break e;
        }
        steps += 1;
        if steps > 64 {
            return Err(NotDemuxed("it holds no segment".into()));
        }
        at = e.end;
    };
    let mut scale: u64 = 1_000_000;
    let mut out = Demuxed::default();
    let (mut audio_n, mut video_n) = (None, None);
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
                        scale = uint(&data[c.start..c.end])
                            .filter(|&s| s > 0 && s < 1 << 40)
                            .unwrap_or(scale);
                    }
                }
            }
            TRACKS => {
                for t in children(data, e.start, e.end, &mut steps)
                    .into_iter()
                    .filter(|c| c.id == TRACK_ENTRY)
                {
                    let Some((n, mut s)) = track(data, &t, &mut steps) else {
                        continue;
                    };
                    s.presented = true;
                    if t.end - t.start <= MAX_CONFIG {
                        s.entry = super::webm::element(TRACK_ENTRY, &data[t.start..t.end]);
                    }
                    match s.kind {
                        TrackKind::Audio if out.audio.is_none() && audio.is_none_or(|a| a == n) => {
                            audio_n = Some(n);
                            out.audio = Some(s);
                        }
                        TrackKind::Video if out.video.is_none() => {
                            video_n = Some(n);
                            out.video = Some(s);
                        }
                        _ => {}
                    }
                }
            }
            CLUSTER => {
                at = cluster(data, &e, scale, (audio_n, video_n), &mut out, &mut steps);
                continue;
            }
            _ => {}
        }
        at = e.end;
    }
    if out.audio.is_none() && out.video.is_none() {
        return Err(NotDemuxed(
            "its tracks element names no audio or video track".into(),
        ));
    }
    // Cut short: its segment, or its last cluster, goes on past the file.
    if steps >= MAX_STEPS || segment.cut {
        for s in [&mut out.audio, &mut out.video].into_iter().flatten() {
            s.truncated = true;
        }
    }
    Ok(out)
}

fn bytes<'a>(data: &'a [u8], e: &El) -> &'a [u8] {
    &data[e.start..e.end]
}

/// A track entry: its number and what it holds.
fn track(data: &[u8], t: &El, steps: &mut usize) -> Option<(u64, Stream)> {
    let fields = children(data, t.start, t.end, steps);
    let find = |id: u32| fields.iter().find(|f| f.id == id);
    let kind = match find(TRACK_TYPE).and_then(|f| uint(bytes(data, f))) {
        Some(1) => TrackKind::Video,
        Some(2) => TrackKind::Audio,
        _ => return None,
    };
    let n = find(TRACK_NUMBER).and_then(|f| uint(bytes(data, f)))?;
    let id = find(CODEC_ID)
        .map(|f| {
            String::from_utf8_lossy(bytes(data, f))
                .trim_end_matches('\0')
                .to_string()
        })
        .unwrap_or_default();
    let name = codec_name(&id);
    let mut s = Stream::new(kind, codec_of(&name), name);
    s.frame_us = find(DEFAULT_DURATION)
        .and_then(|f| uint(bytes(data, f)))
        .map_or(0, |ns| ns / 1000);
    s.shift_us = find(CODEC_DELAY)
        .filter(|_| kind == TrackKind::Audio)
        .and_then(|f| uint(bytes(data, f)))
        .map_or(0, |ns| ns / 1000);
    let private = find(CODEC_PRIVATE)
        .map(|f| bytes(data, f))
        .unwrap_or_default();
    let private = &private[..private.len().min(MAX_CONFIG)];
    if let Some(v) = find(VIDEO) {
        let mut roll = None;
        for f in children(data, v.start, v.end, steps) {
            match f.id {
                PIXEL_WIDTH => {
                    s.width = uint(bytes(data, &f))
                        .and_then(|w| u32::try_from(w).ok())
                        .unwrap_or(0)
                }
                PIXEL_HEIGHT => {
                    s.height = uint(bytes(data, &f))
                        .and_then(|h| u32::try_from(h).ok())
                        .unwrap_or(0)
                }
                PROJECTION => {
                    roll = children(data, f.start, f.end, steps)
                        .iter()
                        .find(|p| p.id == PROJECTION_POSE_ROLL)
                        .and_then(|p| signed_float(bytes(data, p)))
                        .filter(|r| *r != 0.0)
                }
                _ => {}
            }
        }
        s.matrix = roll.map(super::mp4_write::rolled);
    }
    let mut bits = 0u16;
    if let Some(a) = find(AUDIO) {
        for f in children(data, a.start, a.end, steps) {
            match f.id {
                SAMPLING_FREQUENCY => {
                    s.rate = float(bytes(data, &f))
                        .filter(|r| *r < 1e7)
                        .map_or(0, |r| r as u32)
                }
                CHANNELS => {
                    s.channels = uint(bytes(data, &f))
                        .and_then(|c| u16::try_from(c).ok())
                        .unwrap_or(0)
                }
                BIT_DEPTH => {
                    bits = uint(bytes(data, &f))
                        .and_then(|b| u16::try_from(b).ok())
                        .unwrap_or(0)
                }
                _ => {}
            }
        }
    }
    match id.as_str() {
        "A_PCM/INT/LIT" => {
            s.codec = Codec::Pcm(Pcm {
                bits,
                big_endian: false,
                float: false,
                signed_8: false,
            })
        }
        "A_PCM/INT/BIG" => {
            s.codec = Codec::Pcm(Pcm {
                bits,
                big_endian: true,
                float: false,
                signed_8: true,
            })
        }
        "A_PCM/FLOAT/IEEE" => {
            s.codec = Codec::Pcm(Pcm {
                bits,
                big_endian: false,
                float: true,
                signed_8: false,
            })
        }
        _ => {}
    }
    match s.codec {
        Codec::Vorbis => s.headers = xiph_headers(private).unwrap_or_default(),
        // FLAC's private data is the file's opening: `fLaC`, its blocks.
        Codec::Flac => s.config = private.strip_prefix(b"fLaC").unwrap_or(private).to_vec(),
        _ => s.config = private.to_vec(),
    }
    // A track whose frames are compressed or encrypted: header stripping
    // (algorithm 3) is put back; anything else is not read.
    if let Some(enc) = find(CONTENT_ENCODINGS) {
        for e in children(data, enc.start, enc.end, steps)
            .into_iter()
            .filter(|e| e.id == CONTENT_ENCODING)
        {
            let parts = children(data, e.start, e.end, steps);
            if parts.iter().any(|p| p.id == CONTENT_ENCRYPTION) {
                s.name = "encrypted".into();
                s.codec = Codec::Other;
            }
            if let Some(c) = parts.iter().find(|p| p.id == CONTENT_COMPRESSION) {
                let comp = children(data, c.start, c.end, steps);
                let algo = comp
                    .iter()
                    .find(|f| f.id == CONTENT_COMP_ALGO)
                    .and_then(|f| uint(bytes(data, f)))
                    .unwrap_or(0);
                match algo {
                    3 => {
                        s.strip = comp
                            .iter()
                            .find(|f| f.id == CONTENT_COMP_SETTINGS)
                            .map(|f| bytes(data, f)[..(f.end - f.start).min(256)].to_vec())
                            .unwrap_or_default()
                    }
                    _ => {
                        s.name = format!("{} (compressed frames)", s.name);
                        s.codec = Codec::Other;
                    }
                }
            }
        }
    }
    Some((n, s))
}

/// Vorbis' three headers, laced as Xiph laces them in Matroska's private
/// data: a count less one, then the first two sizes, the third what is left.
fn xiph_headers(p: &[u8]) -> Option<Vec<Vec<u8>>> {
    if *p.first()? != 2 {
        return None;
    }
    let mut at = 1;
    let mut sizes = Vec::new();
    for _ in 0..2 {
        let mut n = 0usize;
        loop {
            let b = *p.get(at)?;
            at += 1;
            n += usize::from(b);
            if b != 255 {
                break;
            }
        }
        sizes.push(n);
    }
    let first = p.get(at..at.checked_add(sizes[0])?)?;
    let second = p.get(at + sizes[0]..at + sizes[0] + sizes[1])?;
    let third = p.get(at + sizes[0] + sizes[1]..)?;
    Some(vec![first.to_vec(), second.to_vec(), third.to_vec()])
}

/// Walk one cluster, listing the blocks of the tracks kept; returns where
/// the cluster ends.
fn cluster(
    data: &[u8],
    e: &El,
    scale: u64,
    tracks: (Option<u64>, Option<u64>),
    out: &mut Demuxed,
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
            SIMPLE_BLOCK => block(data, c.start, c.end, base, scale, None, tracks, out),
            BLOCK_GROUP => {
                let parts = children(data, c.start, c.end, steps);
                let referenced = parts.iter().any(|p| p.id == REFERENCE_BLOCK);
                if let Some(b) = parts.iter().find(|p| p.id == BLOCK) {
                    block(
                        data,
                        b.start,
                        b.end,
                        base,
                        scale,
                        Some(!referenced),
                        tracks,
                        out,
                    );
                }
            }
            _ => {}
        }
        at = c.end;
    }
    e.end
}

/// One block: its track, its time, its frames. `key` is a block group's
/// (no reference to another block); a simple block flags it.
#[allow(clippy::too_many_arguments)]
fn block(
    data: &[u8],
    start: usize,
    end: usize,
    base: u64,
    scale: u64,
    key: Option<bool>,
    tracks: (Option<u64>, Option<u64>),
    out: &mut Demuxed,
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
    let stream = if Some(n) == tracks.0 {
        out.audio.as_mut()
    } else if Some(n) == tracks.1 {
        out.video.as_mut()
    } else {
        None
    };
    let Some(stream) = stream else { return };
    let rel = i16::from_be_bytes([b[len], b[len + 1]]);
    let flags = b[len + 2];
    let key = key.unwrap_or(flags & 0x80 != 0);
    let ticks = (i128::from(base) + i128::from(rel)).max(0) as u128;
    let time_us = u64::try_from(ticks * u128::from(scale) / 1000).unwrap_or(u64::MAX);
    let body = start + len + 3;
    match (flags >> 1) & 3 {
        0 => {
            stream.push(data.len(), body, (end - body) as u64, time_us, key);
        }
        lacing => {
            // The block's time is its first frame's: each other starts
            // where the one before ends.
            let mut time_us = time_us;
            for (at, size) in laced(data, body, end, lacing) {
                if !stream.push(data.len(), at, size as u64, time_us, key) {
                    break;
                }
                let frame = &data[at..at + size];
                time_us = time_us.saturating_add(match stream.frame_us {
                    0 => lasts_us(stream, frame),
                    us => us,
                });
            }
        }
    }
}

/// How long `frame` of `s` lasts, as its codec says; 0 where it does not.
fn lasts_us(s: &Stream, frame: &[u8]) -> u64 {
    let (samples, rate) = match s.codec {
        Codec::Aac => (1024, s.rate),
        Codec::Opus => {
            // Its first byte says how long it lasts: one stripped is put back.
            let head = [s.strip.as_slice(), &frame[..frame.len().min(2)]].concat();
            (super::ogg::opus_samples(&head).unwrap_or(0), 48_000)
        }
        Codec::MpegAudio => {
            let head = [s.strip.as_slice(), &frame[..frame.len().min(4)]].concat();
            crate::probe::mpeg_audio::Mpeg::parse(&head).map_or((0, 0), |f| (f.samples(), f.rate))
        }
        _ => (0, 0),
    };
    super::demux::us(samples, u64::from(rate))
}

/// The frames of a laced block whose frames start at `at` (the lacing
/// header first): `(at, len)` each, none past `end`. 1: Xiph, 2: fixed,
/// 3: EBML lacing.
fn laced(data: &[u8], at: usize, end: usize, lacing: u8) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let Some(&count) = data.get(at) else {
        return out;
    };
    let frames = usize::from(count) + 1;
    let mut p = at + 1;
    let mut sizes: Vec<usize> = Vec::with_capacity(frames.min(MAX_LACED));
    match lacing {
        1 => {
            for _ in 0..frames - 1 {
                let mut n = 0usize;
                loop {
                    let Some(&b) = data.get(p).filter(|_| p < end) else {
                        return out;
                    };
                    p += 1;
                    n += usize::from(b);
                    if b != 255 {
                        break;
                    }
                }
                sizes.push(n);
            }
        }
        3 => {
            let Some((first, used)) = vint(data, p, end) else {
                return out;
            };
            p += used;
            sizes.push(first as usize);
            let mut last = first as i64;
            for _ in 1..frames - 1 {
                let Some((raw, used)) = vint(data, p, end) else {
                    return out;
                };
                p += used;
                // A signed difference: the raw value less half its range.
                let bias = (1i64 << (7 * used - 1)) - 1;
                last += raw as i64 - bias;
                if last < 0 {
                    return out;
                }
                sizes.push(last as usize);
            }
        }
        _ => {
            let each = (end.saturating_sub(p)) / frames;
            sizes = vec![each; frames - 1];
        }
    }
    let used: usize = sizes.iter().sum();
    let Some(rest) = end.checked_sub(p).and_then(|r| r.checked_sub(used)) else {
        return out;
    };
    sizes.push(rest);
    for s in sizes {
        out.push((p, s));
        p += s;
    }
    out
}

/// An EBML variable-length integer at `at`: its value and its length.
fn vint(data: &[u8], at: usize, end: usize) -> Option<(u64, usize)> {
    let lead = *data.get(at).filter(|_| at < end)?;
    let len = lead.leading_zeros() as usize + 1;
    if len > 8 || at + len > end {
        return None;
    }
    let mut v = u64::from(lead & (0xFFu16 >> len) as u8);
    for &b in data.get(at + 1..at + len)? {
        v = (v << 8) | u64::from(b);
    }
    Some((v, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xiph_lacing_reads_each_frame_and_the_last_takes_what_is_left() {
        // Three frames: 300, 2, and the rest (3 bytes).
        let mut b = vec![2u8, 255, 45, 2];
        b.extend(vec![7u8; 305]);
        let f = laced(&b, 0, b.len(), 1);
        assert_eq!(f.iter().map(|x| x.1).collect::<Vec<_>>(), vec![300, 2, 3]);
    }

    #[test]
    fn the_frames_of_a_lace_follow_one_another_in_time() {
        // Track 1, 500 ms into its cluster, three frames of a fixed size.
        let mut b = vec![0x81u8, 0x01, 0xF4, 0x04, 2];
        b.extend([7; 30]);
        let times = |codec, frame_us| {
            let mut s = Stream::new(TrackKind::Audio, codec, String::new());
            (s.rate, s.frame_us) = (32_000, frame_us);
            let mut out = Demuxed {
                audio: Some(s),
                ..Demuxed::default()
            };
            block(
                &b,
                0,
                b.len(),
                1_000,
                1_000_000,
                None,
                (Some(1), None),
                &mut out,
            );
            let s = out.audio.unwrap();
            s.packets.iter().map(|p| p.time_us).collect::<Vec<_>>()
        };
        let each = |us: u64| vec![1_500_000, 1_500_000 + us, 1_500_000 + 2 * us];
        // As the track says they last, else as their codec does.
        assert_eq!(times(Codec::Other, 24_000), each(24_000));
        assert_eq!(times(Codec::Aac, 0), each(32_000));
    }

    #[test]
    fn a_lace_larger_than_its_block_reads_nothing() {
        let b = vec![1u8, 200, 1, 2, 3];
        assert!(laced(&b, 0, b.len(), 1).is_empty());
        // EBML lacing whose difference runs negative.
        let b = vec![2u8, 0x81, 0x80, 0, 0];
        assert!(laced(&b, 0, b.len(), 3).is_empty());
    }

    #[test]
    fn vorbis_headers_are_unlaced_from_the_private_data() {
        let p = [2u8, 3, 1, b'a', b'b', b'c', b'd', b'e', b'f'];
        let h = xiph_headers(&p).unwrap();
        assert_eq!(h, vec![b"abc".to_vec(), b"d".to_vec(), b"ef".to_vec()]);
        assert!(xiph_headers(&[2, 255]).is_none());
    }
}
