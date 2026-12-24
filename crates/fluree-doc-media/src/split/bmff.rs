//! The packets of an ISO base media file (MP4, MOV, 3GP), from its sample
//! tables: `stts` times them, `stsz` sizes them, `stsc` groups them in
//! chunks that `stco`/`co64` place in the file, and `stss` names the
//! keyframes (every sample is one where it is absent). A fragmented file
//! lists its samples in each movie fragment's track runs (`trun`) instead.

use super::demux::{
    codec_of, offset_in, us, us_signed, Codec, Demuxed, Edit, NotDemuxed, Packet, Pcm, Stream,
    MAX_CONFIG,
};
use crate::bytes::Cursor;
use crate::probe::bmff::{boxes, child, object_name, sample_name, Bx};
use crate::probe::{TrackKind, MAX_STEPS};

/// A track's sample tables, as found in its `stbl`.
pub(crate) struct Tables<'a> {
    pub(crate) stts: Option<&'a [u8]>,
    pub(crate) ctts: Option<&'a [u8]>,
    pub(crate) stss: Option<&'a [u8]>,
    pub(crate) stsz: Option<&'a [u8]>,
    pub(crate) stsc: Option<&'a [u8]>,
    pub(crate) stco: Option<(&'a [u8], bool)>,
}

pub(crate) fn demux(data: &[u8], audio: Option<u64>) -> Result<Demuxed, NotDemuxed> {
    let mut steps = 0;
    let top = boxes(data, &mut steps);
    let moov =
        child(&top, b"moov").ok_or_else(|| NotDemuxed("it holds no movie box (moov)".into()))?;
    let movie = boxes(moov.body, &mut steps);
    let movie_scale = movie_scale(&movie);
    let mut out = Demuxed::default();
    // Track id → (kind, scale), for the fragments.
    let mut ids: Vec<(u32, TrackKind, u64)> = Vec::new();
    for trak in movie.iter().filter(|b| &b.kind == b"trak") {
        let parts = boxes(trak.body, &mut steps);
        let id = child(&parts, b"tkhd").and_then(|b| {
            let mut c = Cursor::new(b.body);
            let version = c.u8()?;
            c.skip(3 + if version == 1 { 16 } else { 8 })?;
            c.u32_be()
        });
        let Some(mdia) = child(&parts, b"mdia").map(|m| boxes(m.body, &mut steps)) else {
            continue;
        };
        let kind = match child(&mdia, b"hdlr").and_then(|h| Cursor::at(h.body, 8).fourcc()) {
            Some(h) if &h == b"soun" => TrackKind::Audio,
            Some(h) if &h == b"vide" => TrackKind::Video,
            _ => continue,
        };
        let slot = match kind {
            TrackKind::Audio => &mut out.audio,
            TrackKind::Video => &mut out.video,
        };
        let other = kind == TrackKind::Audio && audio.is_some() && audio != id.map(u64::from);
        if slot.is_some() || other {
            continue;
        }
        let (scale, duration) = child(&mdia, b"mdhd")
            .and_then(|b| timed(b.body))
            .unwrap_or((0, 0));
        let Some(stbl) = child(&mdia, b"minf")
            .map(|m| boxes(m.body, &mut steps))
            .and_then(|minf| child(&minf, b"stbl").map(|s| boxes(s.body, &mut steps)))
        else {
            continue;
        };
        let Some(mut stream) = child(&stbl, b"stsd").and_then(|s| entry(s.body, kind, &mut steps))
        else {
            continue;
        };
        stream.duration_us =
            (duration > 0 && duration != u64::MAX && scale > 0).then(|| us(duration, scale));
        stream.timescale = u32::try_from(scale).unwrap_or(0);
        stream.matrix = child(&parts, b"tkhd").and_then(|b| matrix(b.body));
        edit(&parts, movie_scale, scale, &mut stream, &mut steps);
        samples(data, &tables(&stbl), scale, &mut stream);
        if let Some(id) = id {
            ids.push((id, kind, scale));
        }
        *slot = Some(stream);
    }
    if out.audio.is_none() && out.video.is_none() {
        return Err(NotDemuxed(
            "it holds no audio or video track whose samples are described".into(),
        ));
    }
    // A fragmented file: its samples are in the movie fragments.
    let fragmented = top.iter().any(|b| &b.kind == b"moof");
    if fragmented {
        let mvex = child(&movie, b"mvex").map(|b| boxes(b.body, &mut steps));
        let Demuxed { audio, video } = &mut out;
        let mut tracks: Vec<(u32, u64, &mut Stream)> = Vec::new();
        for (slot, kind) in [(audio, TrackKind::Audio), (video, TrackKind::Video)] {
            let id = ids.iter().find(|t| t.1 == kind);
            if let (Some(s), Some(&(id, _, scale))) = (slot.as_mut(), id) {
                tracks.push((id, scale, s));
            }
        }
        fragments(data, &top, &mut tracks, mvex.as_deref(), &mut steps);
    }
    for s in [&mut out.audio, &mut out.video].into_iter().flatten() {
        if fragmented {
            // Written before its samples were known: where it starts is all
            // its edit list says.
            s.edits.truncate(1);
            s.edits.iter_mut().for_each(|e| e.to_us = u64::MAX);
        }
        match s.kind {
            TrackKind::Audio => play_sound(s),
            TrackKind::Video => play_pictures(s),
        }
    }
    Ok(out)
}

/// Leave of the sound `s` what its edit list plays, timed as it does: the
/// packets it cuts out are dropped, those after a cut moved to where they
/// are heard. The last that starts before the first is kept, which the
/// decoder starts from.
fn play_sound(s: &mut Stream) {
    let before = s.packets.partition_point(|p| p.time_us < s.shift_us);
    s.packets.drain(..before.saturating_sub(1));
    let Some(&last) = s.edits.last() else { return };
    if s.edits.windows(2).any(|w| w[1].from_us < w[0].to_us) {
        s.rearranged = true;
        return;
    }
    // Where what is at `t` on the track's clock is, on the one its first
    // edit sets ([`Stream::placed_us`]).
    let (shift, delay) = (s.shift_us, s.delay_us);
    let moved = |e: &Edit, t: u64| {
        let at = e.at_us.saturating_add(t.saturating_sub(e.from_us));
        at.saturating_sub(delay).saturating_add(shift)
    };
    let packets = std::mem::take(&mut s.packets);
    for (i, p) in packets.iter().enumerate() {
        let k = s.edits.partition_point(|e| e.from_us <= p.time_us);
        let Some(e) = k.checked_sub(1).map(|k| s.edits[k]) else {
            s.packets.push(*p);
            continue;
        };
        // One that goes on past a cut is kept where most of it is heard.
        let half = packets
            .get(i + 1)
            .map_or(0, |next| next.time_us.saturating_sub(p.time_us) / 2);
        let heard = if k < s.edits.len() {
            p.time_us.saturating_add(half) < e.to_us
        } else {
            p.time_us < e.to_us.saturating_add(TICKS_US)
        };
        if heard {
            s.packets.push(Packet {
                time_us: moved(&e, p.time_us),
                ..*p
            });
        }
    }
    let end = s.duration_us.unwrap_or(u64::MAX).min(last.to_us);
    s.duration_us = (end < u64::MAX).then(|| moved(&last, end));
}

/// Leave of the pictures of `s` those up to the end of what its edit list
/// plays. A cut in the middle of them is not followed here: what comes after
/// it is seldom a picture a decoder can start from.
fn play_pictures(s: &mut Stream) {
    s.rearranged = s.edits.len() > 1;
    let Some(&Edit { to_us, .. }) = s.edits.first().filter(|_| !s.rearranged) else {
        return;
    };
    let ends = to_us.saturating_add(TICKS_US);
    while s.packets.len() > 1 && s.packets.last().is_some_and(|p| p.pts_us() >= ends) {
        s.packets.pop();
    }
    s.duration_us = s.duration_us.map(|d| d.min(to_us));
}

/// A movie's timescale, which its tracks' edits last in.
pub(crate) fn movie_scale(movie: &[Bx<'_>]) -> u64 {
    child(movie, b"mvhd")
        .and_then(|b| timed(b.body))
        .map_or(0, |t| t.0)
}

/// Set when the track of `parts`, a `trak`'s boxes, starts ([`Stream::shift_us`],
/// [`Stream::delay_us`]), as the first edit of its list that is not empty
/// says, and what the list plays ([`Stream::edits`]).
pub(crate) fn edit(
    parts: &[Bx<'_>],
    movie_scale: u64,
    scale: u64,
    s: &mut Stream,
    steps: &mut usize,
) {
    s.edits = child(parts, b"edts")
        .map(|e| boxes(e.body, steps))
        .and_then(|e| child(&e, b"elst").map(|l| edits(l.body, movie_scale, scale)))
        .unwrap_or_default();
    if let Some(first) = s.edits.first() {
        s.delay_us = first.at_us;
        s.shift_us = first.from_us;
    }
}

/// The sample tables of a track's `stbl`, its children as listed.
pub(crate) fn tables<'a>(stbl: &[Bx<'a>]) -> Tables<'a> {
    Tables {
        stts: child(stbl, b"stts").map(|b| b.body),
        ctts: child(stbl, b"ctts").map(|b| b.body),
        stss: child(stbl, b"stss").map(|b| b.body),
        stsz: child(stbl, b"stsz").map(|b| b.body),
        stsc: child(stbl, b"stsc").map(|b| b.body),
        stco: child(stbl, b"stco")
            .map(|b| (b.body, false))
            .or_else(|| child(stbl, b"co64").map(|b| (b.body, true))),
    }
}

/// A box of `kind` holding `body`, as written in a file.
pub(crate) fn sample_entry(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 8);
    b.extend(((body.len() + 8) as u32).to_be_bytes());
    b.extend(kind);
    b.extend(body);
    b
}

/// What an edit list plays, its empty edits (media time -1) only moving
/// what follows later. How long an edit lasts is in the movie's timescale,
/// where it starts in the track's; one that lasts 0 goes to the track's end,
/// and plays nothing where another follows it.
fn edits(elst: &[u8], movie_scale: u64, scale: u64) -> Vec<Edit> {
    let mut c = Cursor::new(elst);
    let mut listed: Vec<(u64, i64)> = Vec::new();
    let version = c.u8();
    let n = c.skip(3).and_then(|_| c.u32_be()).unwrap_or(0);
    for _ in 0..n.min(MAX_EDITS) {
        let edit = if version == Some(1) {
            c.u64_be().zip(c.u64_be().map(|t| t as i64))
        } else {
            let lasts = c.u32_be().map(u64::from);
            lasts.zip(c.u32_be().map(|t| i64::from(t as i32)))
        };
        let (Some(edit), Some(_)) = (edit, c.skip(4)) else {
            break;
        };
        listed.push(edit);
    }
    let last = listed.iter().rposition(|&(_, from)| from >= 0);
    let mut out: Vec<Edit> = Vec::new();
    let mut at = 0u64;
    for (i, (lasts, from)) in listed.into_iter().enumerate() {
        if lasts == 0 && Some(i) != last {
            continue;
        }
        if let Ok(from) = u64::try_from(from) {
            let from_us = us(from, scale);
            let edit = Edit {
                at_us: us(at, movie_scale),
                from_us,
                to_us: match lasts {
                    0 => u64::MAX,
                    _ if movie_scale == 0 => u64::MAX,
                    n => from_us.saturating_add(us(n, movie_scale)),
                },
            };
            match out.last_mut() {
                // One that goes on from the one before is no cut.
                Some(e)
                    if from_us.abs_diff(e.to_us) <= TICKS_US
                        && edit
                            .at_us
                            .abs_diff(e.at_us.saturating_add(e.to_us - e.from_us))
                            <= TICKS_US =>
                {
                    e.to_us = edit.to_us
                }
                _ => out.push(edit),
            }
        }
        at = at.saturating_add(lasts);
    }
    out
}

/// The most edits read of a list.
const MAX_EDITS: u32 = 1 << 16;

/// How far apart two times may be and be the same, one of them cut to the
/// movie's clock: two ticks of one of 600 a second, the coarsest usual.
const TICKS_US: u64 = 3_400;

/// A full box's (timescale, duration), as `mdhd` lays them out.
pub(crate) fn timed(body: &[u8]) -> Option<(u64, u64)> {
    let mut c = Cursor::new(body);
    let version = c.u8()?;
    c.skip(3)?;
    if version == 1 {
        c.skip(16)?;
        Some((u64::from(c.u32_be()?), c.u64_be()?))
    } else {
        c.skip(8)?;
        let scale = c.u32_be()?;
        let d = c.u32_be()?;
        Some((
            u64::from(scale),
            if d == u32::MAX {
                u64::MAX
            } else {
                u64::from(d)
            },
        ))
    }
}

/// The matrix of a track header (`tkhd`) that turns its picture to be shown,
/// past its times, ID, duration, layer and volume.
fn matrix(tkhd: &[u8]) -> Option<[u8; 36]> {
    let at = if *tkhd.first()? == 1 { 52 } else { 40 };
    tkhd.get(at..at + 36)?.try_into().ok()
}

/// The first sample entry of a track's `stsd`: its codec and configuration.
fn entry(stsd: &[u8], kind: TrackKind, steps: &mut usize) -> Option<Stream> {
    let entries = boxes(stsd.get(8..)?, steps);
    let e = entries.first()?;
    let code = e.kind;
    let mut s = Stream::new(kind, Codec::Other, String::new());
    if e.body.len() + 8 <= MAX_CONFIG {
        s.entry = sample_entry(&code, e.body);
    }
    let fixed = match kind {
        TrackKind::Video => {
            s.width = u32::from(Cursor::at(e.body, 24).u16_be().unwrap_or(0));
            s.height = u32::from(Cursor::at(e.body, 26).u16_be().unwrap_or(0));
            78
        }
        TrackKind::Audio => {
            let version = Cursor::at(e.body, 8).u16_be().unwrap_or(0);
            s.channels = Cursor::at(e.body, 16).u16_be().unwrap_or(0);
            let bits = Cursor::at(e.body, 18).u16_be().unwrap_or(0);
            s.rate = Cursor::at(e.body, 24).u32_be().unwrap_or(0) >> 16;
            let mut flags = 0u32;
            let mut bits = bits;
            if version == 2 {
                // QuickTime's sound description v2: the rate a double, the
                // channels, the bits and the PCM flags set out after it.
                let rate = Cursor::at(e.body, 32)
                    .u64_be()
                    .map(f64::from_bits)
                    .unwrap_or(0.0);
                s.rate = if rate.is_finite() && rate > 0.0 && rate < 1e7 {
                    rate as u32
                } else {
                    0
                };
                s.channels = Cursor::at(e.body, 40)
                    .u32_be()
                    .and_then(|c| u16::try_from(c).ok())
                    .unwrap_or(0);
                bits = Cursor::at(e.body, 48)
                    .u32_be()
                    .and_then(|b| u16::try_from(b).ok())
                    .unwrap_or(0);
                flags = Cursor::at(e.body, 52).u32_be().unwrap_or(0);
            }
            s.codec = pcm(&code, bits, flags).map_or(Codec::Other, Codec::Pcm);
            match version {
                1 => 44,
                2 => 64,
                _ => 28,
            }
        }
    };
    let children = boxes(e.body.get(fixed..).unwrap_or_default(), steps);
    if &code == b"encv" || &code == b"enca" {
        // Encrypted: its samples cannot be read whatever the codec.
        s.name = "encrypted".into();
        return Some(s);
    }
    let config = |kind: &[u8; 4], skip: usize| -> Vec<u8> {
        child(&children, kind)
            .and_then(|b| b.body.get(skip..))
            .map(|b| b[..b.len().min(MAX_CONFIG)].to_vec())
            .unwrap_or_default()
    };
    let name = if &code == b"mp4a" || &code == b"mp4v" {
        // QuickTime puts it in a `wave` box of its own.
        let wave;
        let esds = match child(&children, b"esds") {
            Some(b) => Some(b.body),
            None => {
                wave = child(&children, b"wave")
                    .map(|w| boxes(w.body, steps))
                    .unwrap_or_default();
                child(&wave, b"esds").map(|b| b.body)
            }
        };
        let (oti, asc) = esds.and_then(es_descriptor).unwrap_or((0, &[]));
        s.config = asc.to_vec();
        object_name(oti)
            .map(String::from)
            .unwrap_or_else(|| sample_name(&code))
    } else {
        sample_name(&code)
    };
    if !matches!(s.codec, Codec::Pcm(_)) {
        s.codec = codec_of(&name);
    }
    match s.codec {
        Codec::Opus => {
            s.config = child(&children, b"dOps")
                .and_then(|b| opus_head(b.body))
                .unwrap_or_default()
        }
        Codec::Flac => s.config = config(b"dfLa", 4),
        Codec::H264 => s.config = config(b"avcC", 0),
        _ => {}
    }
    s.name = name;
    Some(s)
}

/// The PCM layout a QuickTime or ISO sample entry names, if it is PCM.
fn pcm(code: &[u8; 4], bits: u16, flags: u32) -> Option<Pcm> {
    let p = |bits, big_endian, float| Pcm {
        bits,
        big_endian,
        float,
        signed_8: false,
    };
    Some(match code {
        b"sowt" => p(bits, false, false),
        b"twos" => Pcm {
            signed_8: true,
            ..p(bits, true, false)
        },
        b"raw " => p(8, false, false),
        b"in24" => p(24, true, false),
        b"in32" => p(32, true, false),
        b"fl32" => p(32, true, true),
        b"fl64" => p(64, true, true),
        // kAudioFormatFlagIsFloat (1), kAudioFormatFlagIsBigEndian (2).
        b"lpcm" => Pcm {
            signed_8: true,
            ..p(bits, flags & 2 != 0, flags & 1 != 0)
        },
        _ => return None,
    })
}

/// An `esds`'s object type indication and decoder specific information
/// (for AAC, its AudioSpecificConfig).
fn es_descriptor(esds: &[u8]) -> Option<(u8, &[u8])> {
    let mut c = Cursor::at(esds, 4);
    fn descriptor<'a>(c: &mut Cursor<'a>, tag: u8) -> Option<usize> {
        (c.u8()? == tag).then_some(())?;
        let mut len = 0usize;
        for _ in 0..4 {
            let b = c.u8()?;
            len = (len << 7) | usize::from(b & 0x7F);
            if b & 0x80 == 0 {
                break;
            }
        }
        Some(len)
    }
    descriptor(&mut c, 0x03)?;
    c.skip(2)?;
    let flags = c.u8()?;
    if flags & 0x80 != 0 {
        c.skip(2)?;
    }
    if flags & 0x40 != 0 {
        let n = c.u8()?;
        c.skip(usize::from(n))?;
    }
    if flags & 0x20 != 0 {
        c.skip(2)?;
    }
    descriptor(&mut c, 0x04)?;
    let oti = c.u8()?;
    c.skip(12)?;
    let info = match descriptor(&mut c, 0x05) {
        Some(len) => c.take(len.min(MAX_CONFIG)).unwrap_or_default(),
        None => &[],
    };
    Some((oti, info))
}

/// An Opus identification header (`OpusHead`, RFC 7845) from an ISO Opus
/// specific box (`dOps`): the same fields, big-endian there and
/// little-endian here.
pub(crate) fn opus_head(dops: &[u8]) -> Option<Vec<u8>> {
    let mut c = Cursor::new(dops);
    let _version = c.u8()?;
    let channels = c.u8()?;
    let pre_skip = c.u16_be()?;
    let rate = c.u32_be()?;
    let gain = c.u16_be()?;
    let family = c.u8()?;
    let mut h = b"OpusHead".to_vec();
    h.push(1);
    h.push(channels);
    h.extend(pre_skip.to_le_bytes());
    h.extend(rate.to_le_bytes());
    h.extend(gain.to_le_bytes());
    h.push(family);
    if family != 0 {
        // Stream count, coupled count, and the channel mapping.
        h.extend(c.take(2 + usize::from(channels))?);
    }
    Some(h)
}

/// The full box body of `b`, past its version and flags, with the count of
/// entries it opens with.
fn table(b: &[u8], skip: usize) -> Option<(Cursor<'_>, u32)> {
    let mut c = Cursor::at(b, 4 + skip);
    let n = c.u32_be()?;
    Some((c, n))
}

/// One `stsc` entry: (first chunk, samples per chunk, sample entry), read from `c`
/// while `left` entries remain.
fn run(c: &mut Cursor<'_>, left: &mut u32) -> Option<(u32, u32, u32)> {
    if *left == 0 {
        return None;
    }
    *left -= 1;
    let first = c.u32_be()?;
    let per = c.u32_be()?;
    Some((first, per, c.u32_be()?))
}

/// List the samples the tables describe into `s`.
pub(crate) fn samples(data: &[u8], t: &Tables<'_>, scale: u64, s: &mut Stream) {
    let (Some(stsz), Some(stsc), Some((stco, wide))) = (t.stsz, t.stsc, t.stco) else {
        return;
    };
    let fixed = Cursor::at(stsz, 4).u32_be().unwrap_or(0);
    let Some((mut sizes, count)) = table(stsz, 4) else {
        return;
    };
    let Some((mut runs, mut runs_left)) = table(stsc, 0) else {
        return;
    };
    let Some((mut offsets, nchunks)) = table(stco, 0) else {
        return;
    };
    let mut deltas = t.stts.and_then(|b| table(b, 0));
    // Composition offsets, run-length coded as the deltas are; signed in
    // version 1, and read so in version 0 too, where a value past what a
    // signed one holds is no real offset.
    let mut offsets_c = t.ctts.and_then(|b| table(b, 0));
    let (mut cts_left, mut cts) = (0u32, 0i64);
    // The keyframes, by sample number from 1, in order; all of them where
    // there is no `stss`.
    let mut sync = t.stss.and_then(|b| table(b, 0));
    let mut next_sync = || -> Option<u32> {
        let (c, left) = sync.as_mut()?;
        if *left == 0 {
            return None;
        }
        *left -= 1;
        c.u32_be()
    };
    let all_sync = t.stss.is_none();
    let mut sync_at = next_sync();
    let (mut delta_left, mut delta) = (0u32, 0u32);
    let mut current = run(&mut runs, &mut runs_left);
    let mut upcoming = run(&mut runs, &mut runs_left);
    let (mut time, mut n, mut steps) = (0u64, 0u32, 0usize);
    'chunks: for chunk in 1..=nchunks {
        let at = if wide {
            offsets.u64_be()
        } else {
            offsets.u32_be().map(u64::from)
        };
        let Some(at) = at else {
            break;
        };
        while upcoming.is_some_and(|(first, ..)| first <= chunk) {
            current = upcoming;
            upcoming = run(&mut runs, &mut runs_left);
        }
        let Some((_, per, entry)) = current else {
            break;
        };
        s.mixed |= entry > 1;
        let Ok(mut at) = usize::try_from(at) else {
            s.truncated = true;
            break;
        };
        for _ in 0..per {
            steps += 1;
            if n >= count || steps > MAX_STEPS {
                break 'chunks;
            }
            n += 1;
            let size = if fixed != 0 {
                fixed
            } else {
                match sizes.u32_be() {
                    Some(z) => z,
                    None => break 'chunks,
                }
            };
            // Sync sample numbers are in order: one past `n` is not yet.
            while sync_at.is_some_and(|k| k < n) {
                sync_at = next_sync();
            }
            let key = all_sync || sync_at == Some(n);
            if cts_left == 0 {
                if let Some((c, left)) = offsets_c.as_mut().filter(|d| d.1 > 0) {
                    *left -= 1;
                    cts_left = c.u32_be().unwrap_or(0);
                    cts = i64::from(c.u32_be().unwrap_or(0) as i32);
                } else {
                    cts = 0;
                }
            }
            cts_left = cts_left.saturating_sub(1);
            let shown = us_signed(cts, scale);
            if !s.push_shown(data.len(), at, u64::from(size), us(time, scale), shown, key) {
                break 'chunks;
            }
            at = at.saturating_add(size as usize);
            if delta_left == 0 {
                if let Some((c, left)) = deltas.as_mut().filter(|d| d.1 > 0) {
                    *left -= 1;
                    delta_left = c.u32_be().unwrap_or(0);
                    delta = c.u32_be().unwrap_or(0);
                }
            }
            delta_left = delta_left.saturating_sub(1);
            time = time.saturating_add(u64::from(delta));
        }
    }
}

/// List the samples of the movie fragments: each track fragment's runs, at
/// the data offset they state from the fragment's start (or from where
/// the run before ended), timed from its base decode time.
pub(crate) fn fragments(
    data: &[u8],
    top: &[Bx<'_>],
    tracks: &mut [(u32, u64, &mut Stream)],
    mvex: Option<&[Bx<'_>]>,
    steps: &mut usize,
) {
    // A track's defaults (duration, size, flags) from its `trex`.
    let trex = |id: u32| -> (u32, u32, u32) {
        mvex.into_iter()
            .flatten()
            .filter(|b| &b.kind == b"trex")
            .find_map(|b| {
                let mut c = Cursor::at(b.body, 4);
                (c.u32_be()? == id).then(|| {
                    c.skip(4);
                    (
                        c.u32_be().unwrap_or(0),
                        c.u32_be().unwrap_or(0),
                        c.u32_be().unwrap_or(0),
                    )
                })
            })
            .unwrap_or((0, 0, 0))
    };
    let mut ends: Vec<(u32, u64)> = Vec::new();
    for moof in top.iter().filter(|b| &b.kind == b"moof") {
        // The fragment's first byte: its box header, eight bytes before its
        // body (sixteen for a 64-bit size, which a fragment never needs).
        let moof_at = offset_in(data, moof.body).saturating_sub(8);
        for traf in boxes(moof.body, steps)
            .iter()
            .filter(|b| &b.kind == b"traf")
        {
            let parts = boxes(traf.body, steps);
            let Some(tfhd) = child(&parts, b"tfhd") else {
                continue;
            };
            let mut c = Cursor::new(tfhd.body);
            let flags = c.u32_be().unwrap_or(0) & 0x00FF_FFFF;
            let id = c.u32_be().unwrap_or(0);
            let Some((_, scale, stream)) = tracks.iter_mut().find(|t| t.0 == id) else {
                continue;
            };
            let scale = *scale;
            let (mut dur, mut size, mut sflags) = trex(id);
            let mut base = moof_at as u64;
            if flags & 0x01 != 0 {
                base = c.u64_be().unwrap_or(base);
            }
            if flags & 0x02 != 0 {
                stream.mixed |= c.u32_be().is_some_and(|entry| entry > 1);
            }
            if flags & 0x08 != 0 {
                dur = c.u32_be().unwrap_or(dur);
            }
            if flags & 0x10 != 0 {
                size = c.u32_be().unwrap_or(size);
            }
            if flags & 0x20 != 0 {
                sflags = c.u32_be().unwrap_or(sflags);
            }
            let tfdt = child(&parts, b"tfdt").and_then(|b| {
                let mut c = Cursor::new(b.body);
                let v = c.u8()?;
                c.skip(3)?;
                if v == 1 {
                    c.u64_be()
                } else {
                    c.u32_be().map(u64::from)
                }
            });
            let mut time =
                tfdt.unwrap_or_else(|| ends.iter().find(|e| e.0 == id).map_or(0, |e| e.1));
            let mut at = base;
            for trun in parts.iter().filter(|b| &b.kind == b"trun") {
                let mut r = Cursor::new(trun.body);
                let tf = r.u32_be().unwrap_or(0) & 0x00FF_FFFF;
                let count = r.u32_be().unwrap_or(0);
                if tf & 0x01 != 0 {
                    let off = r.u32_be().unwrap_or(0) as i32;
                    at = base.saturating_add_signed(i64::from(off));
                }
                let first = if tf & 0x04 != 0 { r.u32_be() } else { None };
                for i in 0..count {
                    *steps += 1;
                    if *steps > MAX_STEPS {
                        stream.truncated = true;
                        return;
                    }
                    let d = if tf & 0x100 != 0 {
                        r.u32_be()
                    } else {
                        Some(dur)
                    };
                    let z = if tf & 0x200 != 0 {
                        r.u32_be()
                    } else {
                        Some(size)
                    };
                    let f = if tf & 0x400 != 0 {
                        r.u32_be()
                    } else {
                        Some(sflags)
                    };
                    let cts = if tf & 0x800 != 0 {
                        r.u32_be().map_or(0, |v| i64::from(v as i32))
                    } else {
                        0
                    };
                    let (Some(d), Some(z), Some(f)) = (d, z, f) else {
                        break;
                    };
                    let f = if i == 0 { first.unwrap_or(f) } else { f };
                    // sample_is_non_sync_sample.
                    let key = f & 0x0001_0000 == 0;
                    let Ok(pos) = usize::try_from(at) else { break };
                    let shown = us_signed(cts, scale);
                    if !stream.push_shown(
                        data.len(),
                        pos,
                        u64::from(z),
                        us(time, scale),
                        shown,
                        key,
                    ) {
                        return;
                    }
                    at = at.saturating_add(u64::from(z));
                    time = time.saturating_add(u64::from(d));
                }
            }
            match ends.iter_mut().find(|e| e.0 == id) {
                Some(e) => e.1 = time,
                None => ends.push((id, time)),
            }
        }
    }
    for (id, end) in ends {
        if let Some((_, scale, s)) = tracks.iter_mut().find(|t| t.0 == id) {
            s.duration_us = Some(s.duration_us.unwrap_or(0).max(us(end, *scale)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The body of a version 0 edit list: how long each edit lasts, and
    /// from where, in thousandths of a second.
    fn elst(edits: &[(u32, i32)]) -> Vec<u8> {
        let mut b = vec![0; 4];
        b.extend((edits.len() as u32).to_be_bytes());
        for (lasts, from) in edits {
            b.extend(lasts.to_be_bytes());
            b.extend(from.to_be_bytes());
            b.extend([0, 1, 0, 0]);
        }
        b
    }

    /// When each packet of 100 ms of a four-second sound is heard, in
    /// tenths of a second, what `list` plays of it.
    fn heard(list: &[(u32, i32)]) -> Option<Vec<i64>> {
        let mut s = Stream::new(TrackKind::Audio, Codec::Aac, "AAC".into());
        s.edits = edits(&elst(list), 1000, 1000);
        (s.delay_us, s.shift_us) = s.edits.first().map_or((0, 0), |e| (e.at_us, e.from_us));
        (0..40).for_each(|k| assert!(s.push(40, k, 1, k as u64 * 100_000, true)));
        play_sound(&mut s);
        let at = s.packets.iter().map(|p| s.placed_us(p) / 100_000);
        (!s.rearranged).then(|| at.collect())
    }

    #[test]
    fn sound_is_heard_where_its_edit_list_plays_it() {
        // The packet before the first is the decoder's alone.
        assert_eq!(heard(&[(250, 1000)]).unwrap(), [-1, 0, 1, 2]);
        // Late, then two stretches, a second cut out between them.
        let got = heard(&[(500, -1), (200, 0), (250, 1200)]).unwrap();
        assert_eq!(got, [5, 6, 7, 8, 9]);
        // Silence between two stretches that follow each other.
        let got = heard(&[(200, 0), (1000, -1), (150, 200)]).unwrap();
        assert_eq!(got, [0, 1, 12, 13]);
        // One list in pieces that cut nothing out, and one to the end.
        assert_eq!(heard(&[(200, 0), (50, 200)]).unwrap().len(), 3);
        assert_eq!(heard(&[(0, 0)]).unwrap().len(), 40);
        // One of no length before another plays nothing.
        let got = heard(&[(0, 0), (150, 200), (0, 2000), (150, 1000)]).unwrap();
        assert_eq!(got, [-1, 0, 1, 2]);
        // Played twice, or the end first.
        assert_eq!(heard(&[(200, 0), (200, 0)]), None);
        assert_eq!(heard(&[(200, 2000), (200, 0)]), None);
    }
}
