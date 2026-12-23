//! An ISO base media file (MP4, MOV, 3GP) written from samples already
//! encoded: a movie box first (`moov`, so a reader needs no seek), its
//! sample tables rebuilt from the samples' times and sizes, then the
//! samples in one `mdat`, interleaved by the second.
//!
//! Each track is described by its sample entry (`avc1`, `mp4a`…), copied
//! from the file it came from or made from its codec's configuration
//! ([`video_entry`], [`audio_entry`]). Composition offsets (B-frames) are
//! written in `ctts`, signed (version 1) where one is negative, and an edit
//! list starts the presentation at the first sample's composition time, so
//! the picture and the sound start together.

use crate::probe::TrackKind;

/// One sample: its bytes, its decoding time and composition offset in its
/// track's timescale, and whether it is a sync sample.
pub(crate) struct Sample<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) dts: u64,
    pub(crate) cts: i64,
    pub(crate) key: bool,
}

/// One track to write.
pub(crate) struct Track<'a> {
    pub(crate) kind: TrackKind,
    /// The sample entry box, whole (its size and type first).
    pub(crate) entry: &'a [u8],
    pub(crate) timescale: u32,
    pub(crate) samples: Vec<Sample<'a>>,
    /// When the track ends, in its timescale: past its last sample's start.
    pub(crate) end: u64,
    /// The composition time its presentation starts at (an edit list's
    /// media time): 0 for none.
    pub(crate) start: i64,
    /// How long into the file its first sample plays (an empty edit), in
    /// its timescale: sample tables say how long samples last, not when the
    /// first one starts.
    pub(crate) delay: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// How its picture is turned to be shown ([`super::demux::Stream::matrix`]);
    /// as it is stored where `None`.
    pub(crate) matrix: Option<[u8; 36]>,
}

/// The most bytes one chunk of samples holds, and the longest it lasts: a
/// reader holds a chunk of one track while it reads the other's.
const CHUNK_BYTES: usize = 1 << 20;
const CHUNK_US: u64 = 1_000_000;

/// The timescale of the movie header: milliseconds.
const MOVIE_SCALE: u64 = 1000;

pub(crate) fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 8);
    b.extend(((body.len() + 8) as u32).to_be_bytes());
    b.extend(kind);
    b.extend(body);
    b
}

/// A full box: its version and flags before its body.
fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![version];
    b.extend(&flags.to_be_bytes()[1..]);
    b.extend(body);
    bx(kind, &b)
}

fn in_movie(ticks: u64, scale: u32) -> u64 {
    (u128::from(ticks) * u128::from(MOVIE_SCALE) / u128::from(scale.max(1))) as u64
}

const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

/// The matrix that shows a picture rolled `degrees` counter-clockwise, as
/// FFmpeg writes it: turned, not moved.
pub(crate) fn rolled(degrees: f64) -> [u8; 36] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let fixed = |v: f64| (v * 65_536.0).round() as i32 as u32;
    let m = [
        fixed(cos),
        fixed(-sin),
        0,
        fixed(sin),
        fixed(cos),
        0,
        0,
        0,
        MATRIX[8],
    ];
    let mut out = [0; 36];
    for (to, v) in out.chunks_mut(4).zip(m) {
        to.copy_from_slice(&v.to_be_bytes());
    }
    out
}

fn mvhd(duration: u64, next_id: u32) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend([0u8; 16]); // creation, modification (64-bit)
    b.extend((MOVIE_SCALE as u32).to_be_bytes());
    b.extend(duration.to_be_bytes());
    b.extend(0x0001_0000u32.to_be_bytes()); // rate 1.0
    b.extend(0x0100u16.to_be_bytes()); // volume 1.0
    b.extend([0u8; 10]);
    MATRIX.iter().for_each(|m| b.extend(m.to_be_bytes()));
    b.extend([0u8; 24]);
    b.extend(next_id.to_be_bytes());
    full(b"mvhd", 1, 0, &b)
}

fn tkhd(id: u32, duration: u64, t: &Track<'_>) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend([0u8; 16]);
    b.extend(id.to_be_bytes());
    b.extend([0u8; 4]);
    b.extend(duration.to_be_bytes());
    b.extend([0u8; 8]);
    b.extend([0u8; 4]); // layer, alternate group
    let volume: u16 = if t.kind == TrackKind::Audio {
        0x0100
    } else {
        0
    };
    b.extend(volume.to_be_bytes());
    b.extend([0u8; 2]);
    match &t.matrix {
        Some(m) => b.extend(m),
        None => MATRIX.iter().for_each(|m| b.extend(m.to_be_bytes())),
    }
    b.extend((t.width.min(0xFFFF) << 16).to_be_bytes());
    b.extend((t.height.min(0xFFFF) << 16).to_be_bytes());
    // Enabled, in the movie, in the preview.
    full(b"tkhd", 1, 7, &b)
}

/// Equal values in a row, counted: `stts`, `ctts`, `stsc` are coded so.
fn runs<T: PartialEq + Copy>(values: impl Iterator<Item = T>) -> Vec<(u32, T)> {
    let mut out: Vec<(u32, T)> = Vec::new();
    for v in values {
        match out.last_mut() {
            Some((n, last)) if *last == v && *n < u32::MAX => *n += 1,
            _ => out.push((1, v)),
        }
    }
    out
}

/// Each sample's duration: to the next one's decoding time, the last to
/// the track's end (or the one before's duration, where the end is not
/// past it). A decoding time that goes back is a duration of 0.
fn durations(t: &Track<'_>) -> Vec<u32> {
    let n = t.samples.len();
    let mut out = Vec::with_capacity(n);
    for w in t.samples.windows(2) {
        out.push(u32::try_from(w[1].dts.saturating_sub(w[0].dts)).unwrap_or(u32::MAX));
    }
    if let Some(last) = t.samples.last() {
        let tail = t.end.saturating_sub(last.dts);
        let tail = if tail > 0 {
            tail
        } else {
            out.last().map_or(1, |&d| u64::from(d))
        };
        out.push(u32::try_from(tail).unwrap_or(u32::MAX));
    }
    out
}

/// The sample tables of `t`, its chunks at `offsets` holding `per_chunk`
/// samples each.
fn stbl(t: &Track<'_>, offsets: &[u64], per_chunk: &[u32], wide: bool) -> Vec<u8> {
    let mut stbl = Vec::new();
    let mut stsd = 1u32.to_be_bytes().to_vec();
    stsd.extend(t.entry);
    stbl.extend(full(b"stsd", 0, 0, &stsd));

    let mut b = Vec::new();
    let r = runs(durations(t).into_iter());
    b.extend((r.len() as u32).to_be_bytes());
    for (n, d) in r {
        b.extend(n.to_be_bytes());
        b.extend(d.to_be_bytes());
    }
    stbl.extend(full(b"stts", 0, 0, &b));

    if t.samples.iter().any(|s| s.cts != 0) {
        let clamp = |c: i64| c.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let negative = t.samples.iter().any(|s| s.cts < 0);
        let r = runs(t.samples.iter().map(|s| clamp(s.cts)));
        let mut b = (r.len() as u32).to_be_bytes().to_vec();
        for (n, c) in r {
            b.extend(n.to_be_bytes());
            b.extend(c.to_be_bytes());
        }
        stbl.extend(full(b"ctts", u8::from(negative), 0, &b));
    }

    if t.kind == TrackKind::Video && !t.samples.iter().all(|s| s.key) {
        let keys: Vec<u32> = (1u32..)
            .zip(&t.samples)
            .filter(|(_, s)| s.key)
            .map(|(i, _)| i)
            .collect();
        let mut b = (keys.len() as u32).to_be_bytes().to_vec();
        keys.iter().for_each(|k| b.extend(k.to_be_bytes()));
        stbl.extend(full(b"stss", 0, 0, &b));
    }

    // Chunks: runs of the same count, each from its first chunk (from 1).
    let mut b = Vec::new();
    let mut entries = 0u32;
    let mut last = None;
    for (i, &n) in per_chunk.iter().enumerate() {
        if last != Some(n) {
            b.extend((i as u32 + 1).to_be_bytes());
            b.extend(n.to_be_bytes());
            b.extend(1u32.to_be_bytes());
            entries += 1;
            last = Some(n);
        }
    }
    let mut stsc = entries.to_be_bytes().to_vec();
    stsc.extend(b);
    stbl.extend(full(b"stsc", 0, 0, &stsc));

    let mut b = Vec::new();
    let first = t.samples.first().map_or(0, |s| s.bytes.len());
    if t.samples.iter().all(|s| s.bytes.len() == first) && first > 0 {
        b.extend((first as u32).to_be_bytes());
        b.extend((t.samples.len() as u32).to_be_bytes());
    } else {
        b.extend(0u32.to_be_bytes());
        b.extend((t.samples.len() as u32).to_be_bytes());
        t.samples
            .iter()
            .for_each(|s| b.extend((s.bytes.len() as u32).to_be_bytes()));
    }
    stbl.extend(full(b"stsz", 0, 0, &b));

    let mut b = (offsets.len() as u32).to_be_bytes().to_vec();
    for &o in offsets {
        if wide {
            b.extend(o.to_be_bytes());
        } else {
            b.extend((o as u32).to_be_bytes());
        }
    }
    stbl.extend(full(if wide { b"co64" } else { b"stco" }, 0, 0, &b));
    bx(b"stbl", &stbl)
}

fn trak(id: u32, t: &Track<'_>, offsets: &[u64], per_chunk: &[u32], wide: bool) -> Vec<u8> {
    let duration = t.end.saturating_sub(t.start.max(0) as u64);
    let movie = in_movie(duration, t.timescale);
    let delay = in_movie(t.delay, t.timescale);
    let mut trak = tkhd(id, delay + movie, t);
    if t.start > 0 || delay > 0 {
        let mut e = (1 + u32::from(delay > 0)).to_be_bytes().to_vec();
        if delay > 0 {
            e.extend(delay.to_be_bytes());
            e.extend((-1i64).to_be_bytes());
            e.extend(0x0001_0000u32.to_be_bytes());
        }
        e.extend(movie.to_be_bytes());
        e.extend(t.start.to_be_bytes());
        e.extend(0x0001_0000u32.to_be_bytes());
        trak.extend(bx(b"edts", &full(b"elst", 1, 0, &e)));
    }
    let mut mdhd = vec![0u8; 16];
    mdhd.extend(t.timescale.to_be_bytes());
    mdhd.extend(t.end.to_be_bytes());
    mdhd.extend(0x55C4u16.to_be_bytes()); // "und"
    mdhd.extend([0u8; 2]);
    let (handler, name, header): (&[u8; 4], &[u8], Vec<u8>) = match t.kind {
        TrackKind::Video => (b"vide", b"Video\0", full(b"vmhd", 0, 1, &[0; 8])),
        TrackKind::Audio => (b"soun", b"Sound\0", full(b"smhd", 0, 0, &[0; 4])),
    };
    let mut hdlr = vec![0u8; 4];
    hdlr.extend(handler);
    hdlr.extend([0u8; 12]);
    hdlr.extend(name);
    let mut dref = 1u32.to_be_bytes().to_vec();
    dref.extend(full(b"url ", 0, 1, &[]));
    let mut minf = header;
    minf.extend(bx(b"dinf", &full(b"dref", 0, 0, &dref)));
    minf.extend(stbl(t, offsets, per_chunk, wide));
    let mut mdia = full(b"mdhd", 1, 0, &mdhd);
    mdia.extend(full(b"hdlr", 0, 0, &hdlr));
    mdia.extend(bx(b"minf", &minf));
    trak.extend(bx(b"mdia", &mdia));
    bx(b"trak", &trak)
}

/// One chunk to lay out: a track's samples `from..to`, starting at `time`
/// microseconds.
struct Chunk {
    track: usize,
    from: usize,
    to: usize,
    time: u64,
}

fn chunks(tracks: &[Track<'_>]) -> Vec<Chunk> {
    let mut out = Vec::new();
    for (k, t) in tracks.iter().enumerate() {
        let scale = u128::from(t.timescale.max(1));
        let us = |ticks: u64| (u128::from(ticks + t.delay) * 1_000_000 / scale) as u64;
        let mut from = 0;
        while from < t.samples.len() {
            let start = us(t.samples[from].dts);
            let mut to = from;
            let mut bytes = 0usize;
            while to < t.samples.len()
                && (to == from
                    || (bytes + t.samples[to].bytes.len() <= CHUNK_BYTES
                        && us(t.samples[to].dts) < start.saturating_add(CHUNK_US)))
            {
                bytes += t.samples[to].bytes.len();
                to += 1;
            }
            out.push(Chunk {
                track: k,
                from,
                to,
                time: start,
            });
            from = to;
        }
    }
    out.sort_by_key(|c| (c.time, c.track));
    out
}

/// A whole file: `ftyp` (as given), `moov`, `mdat`. `None` where a track
/// holds more samples than its tables can count.
pub(crate) fn write(ftyp: &[u8], tracks: &[Track<'_>]) -> Option<Vec<u8>> {
    if tracks
        .iter()
        .any(|t| u32::try_from(t.samples.len()).is_err() || t.timescale == 0)
    {
        return None;
    }
    let layout = chunks(tracks);
    let per_chunk: Vec<Vec<u32>> = (0..tracks.len())
        .map(|k| {
            layout
                .iter()
                .filter(|c| c.track == k)
                .map(|c| (c.to - c.from) as u32)
                .collect()
        })
        .collect();
    let movie_duration = tracks
        .iter()
        .map(|t| {
            let lasts = t.end.saturating_sub(t.start.max(0) as u64);
            in_movie(t.delay, t.timescale) + in_movie(lasts, t.timescale)
        })
        .max()
        .unwrap_or(0);
    let moov = |offsets: &[Vec<u64>], wide: bool| -> Vec<u8> {
        let mut m = mvhd(movie_duration, tracks.len() as u32 + 1);
        for (k, t) in tracks.iter().enumerate() {
            m.extend(trak(k as u32 + 1, t, &offsets[k], &per_chunk[k], wide));
        }
        bx(b"moov", &m)
    };
    let payload: u64 = tracks
        .iter()
        .flat_map(|t| &t.samples)
        .map(|s| s.bytes.len() as u64)
        .sum();
    let offsets_at = |base: u64| -> Vec<Vec<u64>> {
        let mut at = base;
        let mut out = vec![Vec::new(); tracks.len()];
        for c in &layout {
            out[c.track].push(at);
            at += tracks[c.track].samples[c.from..c.to]
                .iter()
                .map(|s| s.bytes.len() as u64)
                .sum::<u64>();
        }
        out
    };
    // The movie box's size depends on its offsets' width alone: measured,
    // then written with the offsets where the samples land.
    let narrow = moov(&offsets_at(0), false).len() as u64;
    let large = ftyp.len() as u64 + narrow + 16 + payload > u64::from(u32::MAX);
    let head = if large { 16 } else { 8 };
    let size = moov(&offsets_at(0), large).len() as u64;
    let moov_bytes = moov(&offsets_at(ftyp.len() as u64 + size + head), large);
    let mut out = Vec::with_capacity(ftyp.len() + moov_bytes.len() + payload as usize + 16);
    out.extend(ftyp);
    out.extend(&moov_bytes);
    if large {
        out.extend(1u32.to_be_bytes());
        out.extend(b"mdat");
        out.extend((payload + 16).to_be_bytes());
    } else {
        out.extend(((payload + 8) as u32).to_be_bytes());
        out.extend(b"mdat");
    }
    for c in &layout {
        for s in &tracks[c.track].samples[c.from..c.to] {
            out.extend(s.bytes);
        }
    }
    Some(out)
}

/// A file-type box for a file of `major`.
pub(crate) fn ftyp(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
    let mut b = major.to_vec();
    b.extend(0x200u32.to_be_bytes());
    compatible.iter().for_each(|c| b.extend(*c));
    bx(b"ftyp", &b)
}

/// A visual sample entry of `kind` (`avc1`, `hvc1`, `av01`), its
/// configuration box `config` (`avcC`…) holding `record`.
pub(crate) fn video_entry(
    kind: &[u8; 4],
    width: u32,
    height: u32,
    config: &[u8; 4],
    record: &[u8],
) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    b.extend(1u16.to_be_bytes()); // data reference index
    b.extend([0u8; 16]);
    b.extend((width.min(0xFFFF) as u16).to_be_bytes());
    b.extend((height.min(0xFFFF) as u16).to_be_bytes());
    b.extend(0x0048_0000u32.to_be_bytes()); // 72 dpi
    b.extend(0x0048_0000u32.to_be_bytes());
    b.extend([0u8; 4]);
    b.extend(1u16.to_be_bytes()); // one frame a sample
    b.extend([0u8; 32]); // compressor name
    b.extend(0x0018u16.to_be_bytes()); // depth
    b.extend((-1i16).to_be_bytes());
    b.extend(bx(config, record));
    bx(kind, &b)
}

/// An MPEG-4 audio sample entry (`mp4a`) for object type `oti` (0x40 AAC,
/// 0x6B MPEG-1 audio), its decoder configuration `dsi` (AAC's
/// AudioSpecificConfig; none for MP3).
pub(crate) fn mp4a_entry(oti: u8, rate: u32, channels: u16, dsi: &[u8]) -> Vec<u8> {
    let descriptor = |tag: u8, body: &[u8]| -> Vec<u8> {
        let mut d = vec![tag];
        let n = body.len();
        // Four bytes of length, seven bits each.
        d.extend([
            0x80 | ((n >> 21) & 0x7F) as u8,
            0x80 | ((n >> 14) & 0x7F) as u8,
            0x80 | ((n >> 7) & 0x7F) as u8,
            (n & 0x7F) as u8,
        ]);
        d.extend(body);
        d
    };
    let mut config = vec![oti, 0x15]; // audio stream
    config.extend([0u8; 3]); // buffer size
    config.extend([0u8; 8]); // max and average bit rate
    if !dsi.is_empty() {
        config.extend(descriptor(0x05, dsi));
    }
    let mut es = vec![0u8, 1, 0]; // ES id 1, no flags
    es.extend(descriptor(0x04, &config));
    es.extend(descriptor(0x06, &[0x02]));
    let esds = full(b"esds", 0, 0, &descriptor(0x03, &es));
    audio_entry(b"mp4a", rate, channels, &esds)
}

/// An audio sample entry of `kind`, its children `boxes` after its fields.
pub(crate) fn audio_entry(kind: &[u8; 4], rate: u32, channels: u16, boxes: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    b.extend(1u16.to_be_bytes());
    b.extend([0u8; 8]);
    b.extend(channels.max(1).to_be_bytes());
    b.extend(16u16.to_be_bytes());
    b.extend([0u8; 4]);
    b.extend(((rate.min(0xFFFF)) << 16).to_be_bytes());
    b.extend(boxes);
    bx(kind, &b)
}

/// An Opus sample entry, its `dOps` made from an identification header
/// (`OpusHead`): the same fields, big-endian there.
pub(crate) fn opus_entry(head: &[u8], rate: u32) -> Option<Vec<u8>> {
    let h = head.strip_prefix(b"OpusHead")?;
    let (&channels, rest) = h.get(1..)?.split_first()?;
    let pre_skip = u16::from_le_bytes(rest.get(0..2)?.try_into().ok()?);
    let input_rate = u32::from_le_bytes(rest.get(2..6)?.try_into().ok()?);
    let gain = i16::from_le_bytes(rest.get(6..8)?.try_into().ok()?);
    let family = *rest.get(8)?;
    let mut d = vec![0u8, channels];
    d.extend(pre_skip.to_be_bytes());
    d.extend(input_rate.to_be_bytes());
    d.extend(gain.to_be_bytes());
    d.push(family);
    if family != 0 {
        d.extend(rest.get(9..11 + usize::from(channels))?);
    }
    Some(audio_entry(
        b"Opus",
        rate.max(48_000),
        u16::from(channels),
        &bx(b"dOps", &d),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_values_are_counted_in_runs() {
        assert_eq!(
            runs([1, 1, 2, 2, 2, 1].into_iter()),
            vec![(2, 1), (3, 2), (1, 1)]
        );
    }

    #[test]
    fn a_time_that_goes_back_lasts_nothing_and_the_last_runs_to_the_end() {
        let s = |dts| Sample {
            bytes: &[1],
            dts,
            cts: 0,
            key: true,
        };
        let t = Track {
            kind: TrackKind::Audio,
            entry: &[],
            timescale: 10,
            samples: vec![s(0), s(10), s(5), s(20)],
            end: 30,
            start: 0,
            delay: 0,
            width: 0,
            height: 0,
            matrix: None,
        };
        assert_eq!(durations(&t), vec![10, 0, 15, 10]);
    }
}
