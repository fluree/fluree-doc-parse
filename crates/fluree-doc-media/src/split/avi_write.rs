//! An AVI file written from chunks already encoded: its main header
//! (`avih`), each stream's header and format (`strh`, `strf`) copied from
//! the file it came from with its start and length set again, the chunks
//! in one `movi` list in the order they are played, and an index (`idx1`)
//! flagging the keyframes. An AVI stream is timed by its chunks' order
//! alone, so a run of chunks copied from a keyframe on plays from it.

use crate::bytes::Cursor;

/// A chunk of `id` holding `data`, padded to an even length.
pub(crate) fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut c = id.to_vec();
    c.extend((data.len() as u32).to_le_bytes());
    c.extend(data);
    if data.len() % 2 == 1 {
        c.push(0);
    }
    c
}

fn list(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = kind.to_vec();
    b.extend(body);
    chunk(b"LIST", &b)
}

/// One stream to write: its `strh` and `strf` chunks (as the demuxer
/// keeps them, [`super::demux::Stream::entry`]), and its chunks, each its
/// bytes, whether it is a keyframe, and the frame it is from the
/// stream's first, for a video: a frame the encoder dropped is an empty
/// chunk (the demuxer lists none), written again so that each frame after
/// it keeps its time.
pub(crate) struct Stream<'a> {
    pub(crate) entry: &'a [u8],
    pub(crate) chunks: Vec<(&'a [u8], bool, u64)>,
    pub(crate) video: bool,
    /// When its first chunk plays, in units of its clock ([`clock`]).
    pub(crate) start: u32,
}

/// The most empty chunks written to keep a video's frames at their times,
/// for one segment: past it, the stream's clock is not one a segment of
/// real frames has.
const MAX_FILL: u64 = 1 << 20;

/// A stream header's clock, `(scale, rate)`: `rate / scale` units a second.
pub(crate) fn clock(entry: &[u8]) -> Option<(u32, u32)> {
    let (strh, _) = parts(entry)?;
    Some((
        Cursor::at(strh, 20).u32_le()?,
        Cursor::at(strh, 24).u32_le()?,
    ))
}

/// The `strh` and `strf` bodies of an entry.
fn parts(entry: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut at = 0;
    let (mut strh, mut strf) = (None, None);
    while at + 8 <= entry.len() {
        let id = &entry[at..at + 4];
        let n = Cursor::at(entry, at + 4).u32_le()? as usize;
        let body = entry.get(at + 8..at + 8 + n)?;
        match id {
            b"strh" => strh = Some(body),
            b"strf" => strf = Some(body),
            _ => {}
        }
        at += 8 + n + n % 2;
    }
    Some((strh?, strf?))
}

/// An AVI file of `streams` (video first, if any), its chunks interleaved
/// in the order `order` gives: `(stream, chunk)` pairs. `None` where a
/// stream's header is not one this can rewrite.
pub(crate) fn write(streams: &[Stream<'_>], order: &[(usize, usize)]) -> Option<Vec<u8>> {
    let mut hdrl = Vec::new();
    let video = streams.iter().find(|s| s.video);
    let (mut us_per_frame, mut width, mut height) = (0u32, 0u32, 0u32);
    let mut strls = Vec::new();
    for s in streams {
        let (strh, strf) = parts(s.entry)?;
        if strh.len() < 48 {
            return None;
        }
        let mut h = strh.to_vec();
        let scale = Cursor::at(&h, 20).u32_le()?;
        let rate = Cursor::at(&h, 24).u32_le()?;
        let sample_size = Cursor::at(&h, 44).u32_le()?;
        let bytes: u64 = s.chunks.iter().map(|c| c.0.len() as u64).sum();
        let length = if sample_size > 0 && !s.video {
            bytes / u64::from(sample_size)
        } else if s.video {
            s.chunks.last().map_or(0, |c| c.2 + 1)
        } else {
            s.chunks.len() as u64
        };
        h[28..32].copy_from_slice(&s.start.to_le_bytes()); // dwStart
        h[32..36].copy_from_slice(&(length.min(u64::from(u32::MAX)) as u32).to_le_bytes());
        if s.video {
            if rate > 0 {
                us_per_frame = (u64::from(scale) * 1_000_000 / u64::from(rate)) as u32;
            }
            width = Cursor::at(strf, 4).u32_le().unwrap_or(0);
            height = Cursor::at(strf, 8)
                .u32_le()
                .map_or(0, |h| (h as i32).unsigned_abs());
        }
        let mut strl = chunk(b"strh", &h);
        strl.extend(chunk(b"strf", strf));
        strls.push(list(b"strl", &strl));
    }
    let frames = video.map_or(0, |v| v.chunks.last().map_or(0, |c| c.2 + 1) as u32);
    let mut avih = Vec::new();
    avih.extend(us_per_frame.to_le_bytes());
    avih.extend([0u8; 8]); // max bytes a second, padding
    avih.extend(0x10u32.to_le_bytes()); // AVIF_HASINDEX
    avih.extend(frames.to_le_bytes());
    avih.extend(0u32.to_le_bytes()); // initial frames
    avih.extend((streams.len() as u32).to_le_bytes());
    avih.extend(0u32.to_le_bytes()); // suggested buffer size
    avih.extend(width.to_le_bytes());
    avih.extend(height.to_le_bytes());
    avih.extend([0u8; 16]);
    hdrl.extend(chunk(b"avih", &avih));
    strls.iter().for_each(|s| hdrl.extend(s));

    let mut movi = b"movi".to_vec();
    let mut idx1 = Vec::new();
    let mut written = vec![0u64; streams.len()];
    let mut filled = 0u64;
    for &(k, i) in order {
        let s = streams.get(k)?;
        let (bytes, key, unit) = *s.chunks.get(i)?;
        let id: [u8; 4] = {
            let tag: &[u8; 2] = if s.video { b"dc" } else { b"wb" };
            [b'0' + (k / 10) as u8, b'0' + (k % 10) as u8, tag[0], tag[1]]
        };
        let mut put = |bytes: &[u8], key: bool| {
            // An index entry's offset is from the `movi` type, its size the
            // chunk's data.
            idx1.extend(id);
            idx1.extend((if key || !s.video { 0x10u32 } else { 0 }).to_le_bytes());
            idx1.extend((movi.len() as u32).to_le_bytes());
            idx1.extend((bytes.len() as u32).to_le_bytes());
            movi.extend(chunk(&id, bytes));
        };
        if s.video {
            let gap = unit.saturating_sub(written[k]);
            filled += gap;
            if filled > MAX_FILL {
                return None;
            }
            for _ in 0..gap {
                put(&[], false);
            }
            written[k] = written[k].max(unit) + 1;
        }
        put(bytes, key);
    }
    let mut body = b"AVI ".to_vec();
    body.extend(list(b"hdrl", &hdrl));
    body.extend(chunk(b"LIST", &movi));
    body.extend(chunk(b"idx1", &idx1));
    Some(chunk(b"RIFF", &body))
}
