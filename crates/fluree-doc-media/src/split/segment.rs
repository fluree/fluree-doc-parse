//! A video cut at its keyframes into segments, each a video of its own
//! that a model is sent whole, picture and sound: no frame is decoded, the
//! packets copied as they are into a container the provider takes.
//!
//! A segment starts at a keyframe, where a decoder can start, and holds
//! every packet of the picture up to the next segment's keyframe, and of
//! the sound from its keyframe's time to the next's: both cut at the same
//! instants. It is as long as fits one request ([`Options::max_request_bytes`],
//! its base64 counted) and lasts no longer than a video sent whole
//! ([`Options::max_video_duration_ms`]) or [`SplitOptions::max_part_ms`].
//! Its offset is its keyframe's time, and the model's answer for it is put
//! back there ([`Split::place`]).
//!
//! | from | codecs | written as |
//! | --- | --- | --- |
//! | MP4, MOV, 3GP | any its sample entries describe (H.264, H.265, AV1…; AAC, AMR…) | the same, sample entries copied, tables rebuilt |
//! | Matroska, WebM | VP8, VP9, AV1; Opus, Vorbis | WebM, track entries copied |
//! | Matroska, WebM | H.264, H.265, AV1; AAC, MP3, Opus | MP4 |
//! | AVI | H.264; AAC, MP3 | MP4, its pictures rewritten from start codes to lengths |
//! | AVI | any other | AVI, stream headers copied |
//! | FLV | H.264; AAC, MP3 | MP4 |
//! | MPEG transport stream | any | transport packets, the program tables first |
//!
//! Program streams and ASF are not cut so, nor encrypted tracks, nor a
//! pairing of codecs none of these containers holds: the reason is said
//! ([`MediaError::NotSegmented`]), and the caller reads the sound in parts
//! instead ([`super::split`]). So is a video whose keyframes are further
//! apart than one segment may be.
//!
//! Every count comes from the packets listed, which are within the file
//! and at most [`super::MAX_PACKETS`] a track; a segment's tables are
//! counted in its size before it is written, and the file written is
//! checked against the bound again.

use super::demux::{Codec, Packet, Stream};
use super::{avi_write, mp4_write as mp4, ts, webm, Cut, FrameReport, Part, Split, SplitOptions};
use super::{MAX_PACKETS, MAX_PARTS};
use crate::probe::{probe_as, Container, Probe, TrackKind};
use crate::{probe, MediaError};
use std::borrow::Cow;

/// What a packet costs in a segment besides its bytes: its entries in the
/// sample tables (size, time, offset, sync, chunk), or its block or chunk
/// header and index entry. A bound: an MP4 sample costs at most 44 (4 in
/// `stsz`, 8 in `stts`, 8 in `ctts`, 4 in `stss`, 12 in `stsc`, 8 in
/// `co64`), a WebM block 15, an AVI chunk 9 and its index entry 16.
const PER_PACKET: u64 = 48;

/// What a segment costs besides its packets and its track descriptions:
/// the boxes or elements around them.
const FIXED: u64 = 4096;

/// The video timescale written where the source states none.
const VIDEO_SCALE: u32 = 90_000;

/// How a video is cut, and written again.
enum Target {
    /// The ISO base media file it came from: its file-type box, its tracks'
    /// sample entries copied.
    Bmff(Vec<u8>),
    /// An MP4 of sample entries made from the tracks' configurations.
    Mp4,
    /// A WebM file, its tracks' entries copied from a Matroska file.
    WebM,
    /// An AVI file, its streams' headers copied.
    Avi,
}

fn refused(container: Container, why: impl Into<String>) -> MediaError {
    MediaError::NotSegmented {
        container,
        why: why.into(),
    }
}

/// A Matroska track entry's codec private data.
fn mkv_private(entry: &[u8]) -> Option<&[u8]> {
    // As `webm::element` writes it: one byte of ID, eight of size.
    let mut steps = 0;
    crate::probe::ebml::children(entry, 9.min(entry.len()), entry.len(), &mut steps)
        .into_iter()
        .find(|e| e.id == 0x63A2)
        .map(|e| &entry[e.start..e.end])
}

/// A Matroska track entry's number.
fn mkv_number(entry: &[u8]) -> Option<u64> {
    let mut steps = 0;
    crate::probe::ebml::children(entry, 9.min(entry.len()), entry.len(), &mut steps)
        .into_iter()
        .find(|e| e.id == 0xD7)
        .and_then(|e| crate::probe::ebml::uint(&entry[e.start..e.end]))
}

/// Whether MP4 holds audio of `s`'s codec, its sample entry made here.
fn mp4_audio(s: &Stream) -> bool {
    match s.codec {
        Codec::Aac => !s.config.is_empty() && !s.framed,
        Codec::MpegAudio => true,
        Codec::Opus => s.config.starts_with(b"OpusHead"),
        _ => false,
    }
}

fn target(
    container: Container,
    data: &[u8],
    v: &Stream,
    a: Option<&Stream>,
) -> Result<Target, String> {
    let encrypted = |s: &Stream| s.name == "encrypted";
    if encrypted(v) || a.is_some_and(encrypted) {
        return Err("a track is encrypted".into());
    }
    if v.mixed || a.is_some_and(|a| a.mixed) {
        return Err("a track changes its format on the way".into());
    }
    if v.rearranged || a.is_some_and(|a| a.rearranged) {
        return Err("its edit list cuts a track in several pieces".into());
    }
    let audio_named = a.map_or("no sound".to_string(), |a| a.name.clone());
    match container {
        Container::Mp4 | Container::QuickTime | Container::ThreeGpp => {
            if v.entry.is_empty() || a.is_some_and(|a| a.entry.is_empty()) {
                return Err("a track's sample description could not be kept".into());
            }
            let mut steps = 0;
            let top = crate::probe::bmff::boxes(data, &mut steps);
            let ftyp = crate::probe::bmff::child(&top, b"ftyp")
                .filter(|b| b.body.len() <= 1024)
                .map(|b| mp4::bx(b"ftyp", b.body))
                .unwrap_or_else(|| match container {
                    Container::QuickTime => mp4::ftyp(b"qt  ", &[b"qt  "]),
                    Container::ThreeGpp => mp4::ftyp(b"3gp4", &[b"3gp4", b"isom"]),
                    _ => mp4::ftyp(b"isom", &[b"isom", b"iso2", b"mp41"]),
                });
            Ok(Target::Bmff(ftyp))
        }
        Container::Matroska | Container::WebM => {
            let webm_video = matches!(v.name.as_str(), "VP8" | "VP9" | "AV1");
            let webm_audio = a.is_none_or(|a| matches!(a.codec, Codec::Opus | Codec::Vorbis));
            if webm_video && webm_audio {
                if v.entry.is_empty() || a.is_some_and(|a| a.entry.is_empty()) {
                    return Err("a track's entry could not be kept".into());
                }
                return Ok(Target::WebM);
            }
            if matches!(v.name.as_str(), "H.264" | "H.265" | "AV1")
                && a.is_none_or(mp4_audio)
                && mkv_private(&v.entry).is_some()
            {
                return Ok(Target::Mp4);
            }
            Err(format!(
                "{} with {audio_named} goes in no container the provider takes without \
                 converting a track (WebM holds VP8, VP9, AV1 with Opus or Vorbis; MP4 holds \
                 H.264, H.265, AV1 with AAC, MP3 or Opus)",
                v.name
            ))
        }
        Container::Avi => {
            if v.codec == Codec::H264 && a.is_none_or(mp4_audio) {
                return Ok(Target::Mp4);
            }
            if v.entry.is_empty() || a.is_some_and(|a| a.entry.is_empty()) {
                return Err("a stream's header could not be kept".into());
            }
            Ok(Target::Avi)
        }
        Container::Flv => {
            if v.codec == Codec::H264 && !v.config.is_empty() && a.is_none_or(mp4_audio) {
                return Ok(Target::Mp4);
            }
            Err(format!(
                "{} with {audio_named} in FLV is not rewritten (H.264 with AAC or MP3 is, as MP4)",
                v.name
            ))
        }
        _ => Err("its packets are not cut here".into()),
    }
}

/// A place a segment may start, and what the recording costs up to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Point {
    time_us: u64,
    cost: u64,
}

/// Why the points cannot be grouped: the stretch from `at_us` on, of
/// `gap_us` and `bytes`, is more than one segment holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Gap {
    at_us: u64,
    gap_us: u64,
    bytes: u64,
}

/// Group `points` (in time and cost order, the first at the start, the
/// last at the end) into segments as long as `budget` and `max_us` allow:
/// each segment the indexes of the points it runs between.
fn plan(points: &[Point], budget: u64, max_us: u64) -> Result<Vec<(usize, usize)>, Gap> {
    let mut out = Vec::new();
    let mut a = 0;
    while a + 1 < points.len() {
        let fits = |b: usize| {
            points[b].cost - points[a].cost <= budget
                && points[b].time_us - points[a].time_us <= max_us
        };
        // The furthest point that fits: both bounds only grow with it.
        let (mut lo, mut hi) = (a, points.len() - 1);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if fits(mid) {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo == a {
            return Err(Gap {
                at_us: points[a].time_us,
                gap_us: points[a + 1].time_us - points[a].time_us,
                bytes: points[a + 1].cost - points[a].cost,
            });
        }
        out.push((a, lo));
        a = lo;
    }
    Ok(out)
}

/// [`plan`], the segments made as even as the keyframes allow: as many as
/// the bounds need, each as near the whole's share as fits, so that the
/// last is not a stub of a few seconds that costs a call of its own.
fn plan_even(points: &[Point], budget: u64, max_us: u64) -> Result<Vec<(usize, usize)>, Gap> {
    let greedy = plan(points, budget, max_us)?;
    let n = greedy.len() as u64;
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Ok(greedy);
    };
    if n < 2 {
        return Ok(greedy);
    }
    let (time, cost) = (last.time_us - first.time_us, last.cost - first.cost);
    // From the even share up to the bounds, a tenth more each time.
    for step in 0..=20u64 {
        let grow = |even: u64, bound: u64| (even + even * step / 10).min(bound);
        let tried = plan(
            points,
            grow(cost.div_ceil(n), budget),
            grow(time.div_ceil(n), max_us),
        );
        if let Ok(p) = tried {
            if p.len() as u64 == n {
                return Ok(p);
            }
        }
    }
    Ok(greedy)
}

/// `us` microseconds in units of `scale` a second, rounded up: the
/// inverse of [`super::demux::us`], which rounds down.
fn ticks(us: u64, scale: u32) -> u64 {
    u64::try_from((u128::from(us) * u128::from(scale)).div_ceil(1_000_000)).unwrap_or(u64::MAX)
}

/// [`ticks`] of a time that may be below 0.
fn signed_ticks(us: i64, scale: u32) -> i64 {
    let n = ticks(us.unsigned_abs(), scale) as i64;
    if us < 0 {
        -n
    } else {
        n
    }
}

/// When each video packet of `packets` is decoded and shown, in
/// microseconds on the recording's clock. A Matroska track states only
/// when each is shown: its decoding times are those times in order, moved
/// back as far as the deepest reordering, so that none is decoded after
/// it is shown. One shown below 0 is before its edit list's start.
fn decode_and_show(s: &Stream, packets: &[Packet]) -> Vec<(u64, i64)> {
    if !s.presented {
        return packets
            .iter()
            .map(|p| (p.time_us, s.placed_us(p)))
            .collect();
    }
    let mut sorted: Vec<u64> = packets.iter().map(|p| p.time_us).collect();
    sorted.sort_unstable();
    let delay = sorted
        .iter()
        .zip(packets)
        .map(|(d, p)| d.saturating_sub(p.time_us))
        .max()
        .unwrap_or(0);
    sorted
        .iter()
        .zip(packets)
        .map(|(d, p)| (d.saturating_sub(delay), s.placed_us(p)))
        .collect()
}

/// H.264 pictures as MP4 holds them: their bytes, one after the other, where
/// each lies in them, and their configuration record.
type AvccPictures = (Vec<u8>, Vec<std::ops::Range<usize>>, Vec<u8>);

/// H.264 pictures with start codes (Annex B, as AVI and transport streams
/// hold them) rewritten with four-byte lengths, as MP4 holds them, and the
/// configuration record (`avcC`) of the first sequence and picture
/// parameter sets among them. `None` where they name none.
fn avcc(pictures: &[&[u8]]) -> Option<AvccPictures> {
    let (mut sps, mut pps): (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
    let mut out = Vec::new();
    let mut ranges = Vec::with_capacity(pictures.len());
    for p in pictures {
        let from = out.len();
        for nal in super::demux::annexb_nals(p) {
            let Some(&head) = nal.first() else { continue };
            match head & 0x1F {
                7 if sps.is_none() && nal.len() >= 4 && nal.len() < 0x10000 => {
                    sps = Some(nal.to_vec())
                }
                8 if pps.is_none() && nal.len() < 0x10000 => pps = Some(nal.to_vec()),
                _ => {}
            }
            out.extend((nal.len() as u32).to_be_bytes());
            out.extend(nal);
        }
        ranges.push(from..out.len());
    }
    let (sps, pps) = (sps?, pps?);
    let mut record = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
    record.extend((sps.len() as u16).to_be_bytes());
    record.extend(&sps);
    record.push(1);
    record.extend((pps.len() as u16).to_be_bytes());
    record.extend(&pps);
    Some((out, ranges, record))
}

/// The sample entry of video `v` made for MP4, from its configuration
/// (`record`, where the pictures gave it).
fn video_entry(v: &Stream, record: Option<&[u8]>) -> Option<Vec<u8>> {
    let (kind, config, rec): (&[u8; 4], &[u8; 4], Cow<'_, [u8]>) = match v.name.as_str() {
        "H.264" => (
            b"avc1",
            b"avcC",
            match record {
                Some(r) => Cow::Borrowed(r),
                None if !v.config.is_empty() => Cow::Borrowed(&v.config),
                None => return None,
            },
        ),
        "H.265" => (b"hvc1", b"hvcC", Cow::Borrowed(mkv_private(&v.entry)?)),
        "AV1" => (b"av01", b"av1C", Cow::Borrowed(mkv_private(&v.entry)?)),
        _ => return None,
    };
    if rec.is_empty() {
        return None;
    }
    Some(mp4::video_entry(kind, v.width, v.height, config, &rec))
}

fn audio_entry(a: &Stream) -> Option<Vec<u8>> {
    match a.codec {
        Codec::Aac if !a.config.is_empty() => {
            Some(mp4::mp4a_entry(0x40, a.rate, a.channels, &a.config))
        }
        Codec::MpegAudio => Some(mp4::mp4a_entry(0x6B, a.rate, a.channels, &[])),
        Codec::Opus => mp4::opus_entry(&a.config, a.rate),
        _ => None,
    }
}

/// One segment's packets: the video's, in decoding order, and the
/// sound's, in time order; where it starts and ends.
struct Span<'p> {
    video: &'p [Packet],
    audio: &'p [Packet],
    /// How long before the segment's start its first sound packet is heard,
    /// by the decoder alone: an encoder's priming, in the first segment.
    lead_us: u64,
    start_us: u64,
    end_us: u64,
}

/// The segment `span` of `data` written as `target`, and its container.
fn write(
    target: &Target,
    container: Container,
    data: &[u8],
    v: &Stream,
    a: Option<&Stream>,
    span: &Span<'_>,
) -> Result<(Vec<u8>, Container), String> {
    let raw = |p: &Packet| &data[p.at..p.at + p.len as usize];
    let duration_us = span.end_us - span.start_us;
    match target {
        Target::Bmff(_) | Target::Mp4 => {
            // Picture bytes as MP4 holds them: copied, or made whole again
            // (Matroska's header stripping), or rewritten with lengths.
            let mut owned: Vec<u8> = Vec::new();
            let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
            let mut record = None;
            let picture_bytes: Vec<&[u8]> =
                if matches!(target, Target::Mp4) && container == Container::Avi {
                    let pictures: Vec<&[u8]> = span.video.iter().map(raw).collect();
                    let (o, r, rec) = avcc(&pictures)
                        .ok_or("its H.264 pictures name no sequence and picture parameter sets")?;
                    owned = o;
                    ranges = r;
                    record = Some(rec);
                    ranges.iter().map(|r| &owned[r.clone()]).collect()
                } else if !v.strip.is_empty() {
                    for p in span.video {
                        let from = owned.len();
                        owned.extend(v.payload(data, p).iter());
                        ranges.push(from..owned.len());
                    }
                    ranges.iter().map(|r| &owned[r.clone()]).collect()
                } else {
                    span.video.iter().map(raw).collect()
                };
            let mut audio_owned: Vec<u8> = Vec::new();
            let mut audio_ranges = Vec::new();
            let audio_bytes: Vec<&[u8]> = match a {
                Some(a) if !a.strip.is_empty() => {
                    for p in span.audio {
                        let from = audio_owned.len();
                        audio_owned.extend(a.payload(data, p).iter());
                        audio_ranges.push(from..audio_owned.len());
                    }
                    audio_ranges
                        .iter()
                        .map(|r| &audio_owned[r.clone()])
                        .collect()
                }
                _ => span.audio.iter().map(raw).collect(),
            };
            let (ventry, aentry, ftyp) = match target {
                Target::Bmff(ftyp) => (
                    Cow::Borrowed(v.entry.as_slice()),
                    a.map(|a| Cow::Borrowed(a.entry.as_slice())),
                    Cow::Borrowed(ftyp.as_slice()),
                ),
                _ => (
                    Cow::Owned(
                        video_entry(v, record.as_deref())
                            .ok_or_else(|| format!("its {} configuration is missing", v.name))?,
                    ),
                    match a {
                        Some(a) => {
                            Some(Cow::Owned(audio_entry(a).ok_or_else(|| {
                                format!("its {} configuration is missing", a.name)
                            })?))
                        }
                        None => None,
                    },
                    Cow::Owned(mp4::ftyp(b"isom", &[b"isom", b"iso2", b"avc1", b"mp41"])),
                ),
            };
            let vscale = if (1..=10_000_000).contains(&v.timescale) {
                v.timescale
            } else {
                VIDEO_SCALE
            };
            let times = decode_and_show(v, span.video);
            let first_dts = times.first().map_or(0, |t| t.0);
            let start = ticks(span.start_us, vscale) as i64;
            let base = ticks(first_dts, vscale) as i64;
            let mut samples: Vec<(i64, i64)> = times
                .iter()
                .map(|&(d, p)| {
                    (
                        ticks(d, vscale) as i64 - base,
                        signed_ticks(p, vscale) - start,
                    )
                })
                .collect();
            // Decoding times from the segment's first; each shown at its
            // presentation time from the segment's start, through an edit
            // that skips what is decoded before it is shown.
            let edit = samples
                .iter()
                .map(|&(d, p)| d - p)
                .max()
                .unwrap_or(0)
                .max(0);
            for s in &mut samples {
                s.1 = s.1 - s.0 + edit;
            }
            let video = mp4::Track {
                kind: TrackKind::Video,
                entry: &ventry,
                timescale: vscale,
                samples: samples
                    .iter()
                    .zip(&picture_bytes)
                    .zip(span.video)
                    .map(|((&(d, c), b), p)| mp4::Sample {
                        bytes: b,
                        dts: d.max(0) as u64,
                        cts: c,
                        key: p.key,
                    })
                    .collect(),
                end: ticks(duration_us, vscale).saturating_add(edit as u64),
                start: edit,
                delay: 0,
                width: v.width,
                height: v.height,
                matrix: v.matrix,
            };
            let mut tracks = vec![video];
            if let (Some(a), Some(aentry)) = (a, aentry.as_deref()) {
                let ascale = if (1..=10_000_000).contains(&a.timescale) {
                    a.timescale
                } else if a.rate > 0 {
                    a.rate
                } else {
                    VIDEO_SCALE
                };
                // From its first packet on: the segment starts `lead` into
                // it, or it starts `late` into the segment.
                let first = span.audio.first().map_or(0, |p| p.time_us);
                let lead = ticks(span.lead_us, ascale);
                let late = ticks(first.saturating_sub(span.start_us), ascale);
                tracks.push(mp4::Track {
                    kind: TrackKind::Audio,
                    entry: aentry,
                    timescale: ascale,
                    samples: span
                        .audio
                        .iter()
                        .zip(&audio_bytes)
                        .enumerate()
                        .map(|(i, (p, b))| mp4::Sample {
                            bytes: b,
                            dts: match i {
                                0 => 0,
                                _ => (ticks(p.time_us.saturating_sub(span.start_us), ascale)
                                    + lead)
                                    .saturating_sub(late),
                            },
                            cts: 0,
                            key: true,
                        })
                        .collect(),
                    end: (ticks(duration_us, ascale) + lead).saturating_sub(late),
                    start: lead as i64,
                    delay: late,
                    width: 0,
                    height: 0,
                    matrix: None,
                });
            }
            let out = match target {
                Target::Bmff(_) => container,
                _ => Container::Mp4,
            };
            mp4::write(&ftyp, &tracks)
                .map(|b| (b, out))
                .ok_or_else(|| "its tables could not be written".into())
        }
        Target::WebM => {
            let vn = mkv_number(&v.entry).ok_or("its video track names no number")?;
            let an = match a {
                Some(a) => Some(mkv_number(&a.entry).ok_or("its sound track names no number")?),
                None => None,
            };
            let ms = |t: u64| (t as i64 - span.start_us as i64).div_euclid(1000);
            let mut blocks = Vec::with_capacity(span.video.len() + span.audio.len());
            let (mut i, mut j) = (0, 0);
            while i < span.video.len() || j < span.audio.len() {
                let take_video = j >= span.audio.len()
                    || (i < span.video.len() && span.video[i].time_us <= span.audio[j].time_us);
                if take_video {
                    let p = &span.video[i];
                    blocks.push(webm::Block {
                        track: vn,
                        time_ms: ms(p.time_us),
                        key: p.key,
                        bytes: raw(p),
                        opens: p.key,
                    });
                    i += 1;
                } else {
                    let p = &span.audio[j];
                    blocks.push(webm::Block {
                        track: an.unwrap_or(0),
                        // The track's entry, copied, states its codec's
                        // delay, which a reader takes off.
                        time_ms: ms(p.time_us + a.map_or(0, |a| a.shift_us))
                            - if j == 0 {
                                (span.lead_us / 1000) as i64
                            } else {
                                0
                            },
                        key: true,
                        bytes: raw(p),
                        opens: false,
                    });
                    j += 1;
                }
            }
            let mut entries: Vec<&[u8]> = vec![&v.entry];
            if let Some(a) = a {
                entries.push(&a.entry);
            }
            Ok((
                webm::write(&entries, &blocks, duration_us.div_ceil(1000)),
                Container::WebM,
            ))
        }
        Target::Avi => {
            // Each picture at the frame its time is from the segment's
            // first: the frames dropped between are empty chunks again.
            let (scale, rate) =
                avi_write::clock(&v.entry).ok_or("its stream header is cut short")?;
            let first = span.video.first().map_or(0, |p| p.time_us);
            let units = |us: u64, (scale, rate): (u32, u32)| {
                let n = u128::from(us) * u128::from(rate);
                let d = u128::from(scale.max(1)) * 1_000_000;
                u64::try_from((n + d / 2) / d).unwrap_or(u64::MAX)
            };
            let frame = |t: u64| units(t - first, (scale, rate));
            // A stream whose first packet is later than the segment's start
            // starts there.
            let late = |first: Option<&Packet>, clock: (u32, u32)| {
                let us = first.map_or(0, |p| p.time_us.saturating_sub(span.start_us));
                u32::try_from(units(us, clock)).unwrap_or(0)
            };
            let mut streams = vec![avi_write::Stream {
                entry: &v.entry,
                chunks: span
                    .video
                    .iter()
                    .map(|p| (raw(p), p.key, frame(p.time_us.max(first))))
                    .collect(),
                video: true,
                start: late(span.video.first(), (scale, rate)),
            }];
            if let Some(a) = a {
                streams.push(avi_write::Stream {
                    entry: &a.entry,
                    chunks: span.audio.iter().map(|p| (raw(p), true, 0)).collect(),
                    video: false,
                    start: late(
                        span.audio.first(),
                        avi_write::clock(&a.entry).ok_or("its stream header is cut short")?,
                    ),
                });
            }
            let mut order = Vec::with_capacity(span.video.len() + span.audio.len());
            let (mut i, mut j) = (0, 0);
            while i < span.video.len() || j < span.audio.len() {
                if j >= span.audio.len()
                    || (i < span.video.len() && span.video[i].time_us <= span.audio[j].time_us)
                {
                    order.push((0, i));
                    i += 1;
                } else {
                    order.push((1, j));
                    j += 1;
                }
            }
            avi_write::write(&streams, &order)
                .map(|b| (b, Container::Avi))
                .ok_or_else(|| {
                    "its stream headers could not be written again, or its frames' times \
                     are not those of a video"
                        .into()
                })
        }
    }
}

/// The most raw bytes a segment may hold: a part's budget as a video's
/// request counts it.
fn budget(options: &SplitOptions, container: Container) -> Result<u64, MediaError> {
    super::part_budget(&options.request, container, true).map(|b| b as u64)
}

/// The longest a segment lasts, in microseconds. Its duration, the
/// difference of its ends' whole milliseconds, is never past the bound
/// its span keeps: `⌊e⌋ − ⌊s⌋ ≤ ⌈e − s⌉`.
fn longest_us(options: &SplitOptions) -> u64 {
    let r = &options.request;
    let ms = r
        .max_video_duration_ms
        .min(r.max_duration_ms)
        .min(options.max_part_ms.unwrap_or(u64::MAX));
    ms.saturating_mul(1000)
}

fn gap_error(container: Container, g: Gap, budget: u64, longest_us: u64) -> MediaError {
    let clock = |us: u64| crate::request::clock(us / 1000);
    refused(
        container,
        format!(
            "from {} its next keyframe is {} later, {:.1} MB on, past what one segment holds \
             ({:.1} MB, {})",
            clock(g.at_us),
            clock(g.gap_us),
            g.bytes as f64 / 1e6,
            budget as f64 / 1e6,
            clock(longest_us)
        ),
    )
}

/// The recording `data` with one sound track, [`SplitOptions::audio_track`],
/// and its first video track: a file of its own to send whole, its packets
/// copied, where the recording holds several sound tracks and a model given
/// them all would hear any. A recording of sound alone is that track's sound
/// as [`super::split`] separates it. What cannot be written again so is
/// refused, with why.
pub fn one_sound_track(
    data: &[u8],
    options: &SplitOptions,
) -> Result<(Vec<u8>, Probe), MediaError> {
    // Whole: bounded by nothing but what it is.
    let unbounded = SplitOptions {
        request: options
            .request
            .with_max_request_bytes(u64::MAX / 8)
            .with_max_duration_ms(u64::MAX / 8000)
            .with_max_video_duration_ms(u64::MAX / 8000)
            .with_speech(true),
        max_duration_ms: u64::MAX,
        max_part_ms: None,
        ..*options
    };
    let p = probe(data)?;
    let cut = if p.has_video() {
        segments(data, &unbounded, true)?
    } else {
        super::split(data, &unbounded)?
    };
    let mut parts = cut.parts;
    match (parts.pop(), parts.is_empty()) {
        // Sound that starts well after the recording does would be heard,
        // and timed, from 0.
        (Some(whole), true) if whole.offset_ms >= 100 || !whole.holes.0.is_empty() => Err(refused(
            p.container,
            "its sound starts late, or stops for a while, which a file of it alone would not say",
        )),
        (Some(whole), true) => Ok((whole.bytes, whole.probe)),
        _ => Err(refused(
            p.container,
            cut.audio_left_out
                .unwrap_or_else(|| "it could not be written again as one file".into()),
        )),
    }
}

/// Cut the video `data` at its keyframes into segments, each sent whole.
/// See the module's documentation. The parts of the [`Split`] returned are
/// the segments, its frames none; [`Split::cut`] says so.
pub fn segment(data: &[u8], options: &SplitOptions) -> Result<Split, MediaError> {
    segments(data, options, false)
}

/// [`segment`], the first segment `from_zero` on its container's clock, or
/// from the first thing the recording shows.
fn segments(data: &[u8], options: &SplitOptions, from_zero: bool) -> Result<Split, MediaError> {
    let probe = probe(data)?;
    let duration = probe.duration_ms.ok_or(MediaError::NoDuration {
        container: probe.container,
    })?;
    if duration > options.max_duration_ms {
        return Err(MediaError::TooLongToSplit {
            duration_ms: duration,
            limit_ms: options.max_duration_ms,
        });
    }
    let c = probe.container;
    if !probe.has_video() {
        return Err(refused(c, "it holds no picture"));
    }
    let longest = longest_us(options);
    let pieces = match c {
        Container::MpegTs => ts_segments(data, &probe, options, longest)?,
        Container::Mp4
        | Container::QuickTime
        | Container::ThreeGpp
        | Container::Matroska
        | Container::WebM
        | Container::Avi
        | Container::Flv => packet_segments(data, &probe, options, longest, from_zero)?,
        Container::MpegPs => {
            return Err(refused(
                c,
                "a program stream is not cut at its keyframes here (its pictures are not \
                 indexed); remux it as a transport stream or MP4",
            ))
        }
        Container::Asf => {
            return Err(refused(
                c,
                "ASF is not cut at its keyframes here (its packets are not read)",
            ))
        }
        _ => return Err(refused(c, "its pictures are not cut here")),
    };
    let mut parts = Vec::with_capacity(pieces.len());
    for (bytes, out, start_us, end_us) in pieces {
        let mut p = probe_as(&bytes, out).map_err(|u| MediaError::Unreadable {
            container: out,
            why: format!("a segment reads back as no recording: {}", u.why()),
        })?;
        // In whole milliseconds, each segment ending where the next starts.
        let duration_ms = (end_us / 1000).saturating_sub(start_us / 1000).max(1);
        p.duration_ms = Some(duration_ms);
        parts.push(Part {
            offset_ms: start_us / 1000,
            duration_ms,
            probe: p,
            bytes,
            holes: super::Holes::default(),
        });
    }
    Ok(Split {
        probe,
        parts,
        audio_left_out: None,
        sound_decoder: None,
        frames: Vec::new(),
        frames_left_out: None,
        frame_reading: None,
        frame_report: FrameReport::default(),
        cut: Cut::Segments,
    })
}

type Piece = (Vec<u8>, Container, u64, u64);

/// `n` segments, refused where they are too many, before one is written.
fn few_enough(c: Container, n: usize) -> Result<(), MediaError> {
    if n <= MAX_PARTS {
        return Ok(());
    }
    Err(refused(
        c,
        format!(
            "it would be cut into {n} segments, past the {MAX_PARTS} one recording is read in \
             (each is one model call)"
        ),
    ))
}

fn packet_segments(
    data: &[u8],
    probe: &Probe,
    options: &SplitOptions,
    longest: u64,
    from_zero: bool,
) -> Result<Vec<Piece>, MediaError> {
    let c = probe.container;
    let track = super::told_by(probe, options.audio_track).map_err(|w| refused(c, w))?;
    let d = super::demux::demux(data, c, track).map_err(|e| refused(c, e.0))?;
    // Timed well past 0 from its start on, a recording cut out of a longer
    // one: its first segment starts where it does, not at a 0 it has not.
    let start_us = match d.start_us() {
        us if from_zero || us < 1_000_000 => 0,
        us => us,
    };
    let v = d
        .video
        .ok_or_else(|| refused(c, "its video track's packets are not listed"))?;
    let a = d.audio;
    let tgt = target(c, data, &v, a.as_ref()).map_err(|w| refused(c, w))?;
    if v.packets.is_empty() {
        return Err(refused(c, "its video track lists no packet"));
    }
    if v.truncated && v.packets.len() >= MAX_PACKETS {
        return Err(refused(
            c,
            format!("its video track lists more than {MAX_PACKETS} packets"),
        ));
    }
    // The sound as it is heard, its times on the recording's clock, in
    // order: a table that lists it out of order is read in order, not
    // trusted.
    let mut audio: Vec<Packet> = Vec::new();
    let mut lead_us = 0;
    if let Some(a) = &a {
        lead_us = a
            .packets
            .first()
            .map_or(0, |p| a.placed_us(p).min(0).unsigned_abs());
        audio.extend(a.packets.iter().map(|p| Packet {
            time_us: a.shown_us(p),
            cts_us: 0,
            ..*p
        }));
        audio.sort_by_key(|p| p.time_us);
    }
    let shown = |p: &Packet| v.shown_us(p);
    let held_us = v
        .packets
        .iter()
        .map(shown)
        .chain(audio.last().map(|p| p.time_us))
        .max()
        .unwrap_or(0);
    // A file cut short states the length it had: its last segment lasts as
    // long as what is there of it.
    let cut_short = v.truncated && a.as_ref().is_none_or(|a| a.truncated);
    let end_us = if cut_short {
        held_us + 1
    } else {
        let stated = probe.duration_ms.unwrap_or(0).saturating_mul(1000);
        let ends = v.end_us().saturating_add(v.delay_us);
        stated.max(ends.saturating_sub(v.shift_us)).max(held_us)
    };
    // Prefix sums of the bytes, and the cut candidates: keyframes shown
    // after the one before, so that segments follow one another.
    let mut vsum = Vec::with_capacity(v.packets.len() + 1);
    vsum.push(0u64);
    for p in &v.packets {
        vsum.push(vsum.last().unwrap_or(&0) + u64::from(p.len) + PER_PACKET);
    }
    let mut asum = Vec::with_capacity(audio.len() + 1);
    asum.push(0u64);
    for p in audio.iter() {
        asum.push(asum.last().unwrap_or(&0) + u64::from(p.len) + PER_PACKET);
    }
    let cost = |k: usize, t: u64| vsum[k] + asum[audio.partition_point(|p| p.time_us < t)];
    let mut cuts = vec![0usize];
    let mut points = vec![Point {
        time_us: start_us,
        cost: 0,
    }];
    let mut last = start_us;
    for (k, p) in v.packets.iter().enumerate().skip(1) {
        let t = shown(p);
        if p.key && t > last && t < end_us {
            cuts.push(k);
            points.push(Point {
                time_us: t,
                cost: cost(k, t),
            });
            last = t;
        }
    }
    cuts.push(v.packets.len());
    points.push(Point {
        time_us: end_us,
        cost: vsum[v.packets.len()] + asum[audio.len()],
    });
    let entries = (v.entry.len()
        + v.config.len()
        + a.as_ref().map_or(0, |a| a.entry.len() + a.config.len())) as u64;
    let room = budget(options, c)?.saturating_sub(FIXED + entries);
    let groups = plan_even(&points, room, longest).map_err(|g| gap_error(c, g, room, longest))?;
    few_enough(c, groups.len())?;
    let mut out = Vec::with_capacity(groups.len());
    for (x, y) in groups {
        let (start, end) = (points[x].time_us, points[y].time_us);
        let from = if x == 0 {
            0
        } else {
            audio.partition_point(|p| p.time_us < start)
        };
        let to = if y + 1 == points.len() {
            audio.len()
        } else {
            audio.partition_point(|p| p.time_us < end)
        };
        let span = Span {
            video: &v.packets[cuts[x]..cuts[y]],
            audio: &audio[from..to],
            lead_us: if x == 0 { lead_us } else { 0 },
            start_us: start,
            end_us: end,
        };
        let (bytes, container) =
            write(&tgt, c, data, &v, a.as_ref(), &span).map_err(|w| refused(c, w))?;
        if bytes.len() as u64 > room + FIXED + entries {
            return Err(refused(
                c,
                format!(
                    "a segment written is {} bytes, past the {} it was cut to",
                    bytes.len(),
                    room + FIXED + entries
                ),
            ));
        }
        out.push((bytes, container, start, end));
    }
    Ok(out)
}

fn ts_segments(
    data: &[u8],
    probe: &Probe,
    options: &SplitOptions,
    longest: u64,
) -> Result<Vec<Piece>, MediaError> {
    let c = probe.container;
    let track = super::told_by(probe, options.audio_track).map_err(|w| refused(c, w))?;
    let ix = ts::index(data, track).map_err(|w| refused(c, w))?;
    let end_us = probe
        .duration_ms
        .unwrap_or(0)
        .saturating_mul(1000)
        .max(ix.openings.iter().map(|o| o.time_us).max().unwrap_or(0));
    let first = ix.openings.first().map_or(0, |o| o.at);
    // A segment is timed from the first thing it shows: its keyframe, or a
    // frame of sound before it that the stream holds after it. What a cut
    // at an opening shows first is at least the least time from there on,
    // which never falls from one opening to the next: cuts are planned,
    // and segments timed, by it, so that no segment lasts longer than
    // planned whatever order the stream's times come in.
    let mut from_here = vec![end_us; ix.openings.len() + 1];
    for (k, o) in ix.openings.iter().enumerate().rev() {
        from_here[k] = from_here[k + 1].min(o.time_us);
    }
    let mut points = vec![Point {
        time_us: from_here[0],
        cost: 0,
    }];
    let mut at = vec![first];
    for (k, o) in ix.openings.iter().enumerate().skip(1) {
        let time_us = from_here[k];
        if o.video
            && o.key
            && time_us > points.last().map_or(0, |p| p.time_us)
            && time_us < end_us
            && o.at > *at.last().unwrap_or(&0)
        {
            points.push(Point {
                time_us,
                cost: (o.at - first) as u64,
            });
            at.push(o.at);
        }
    }
    points.push(Point {
        time_us: end_us,
        cost: (ix.end.max(first) - first) as u64,
    });
    at.push(ix.end.max(first));
    let room = budget(options, c)?.saturating_sub(ix.tables.len() as u64 + FIXED);
    let groups = plan_even(&points, room, longest).map_err(|g| gap_error(c, g, room, longest))?;
    few_enough(c, groups.len())?;
    let mut out = Vec::with_capacity(groups.len());
    for (x, y) in groups {
        let mut bytes = ix.tables.clone();
        ix.copy(data, at[x], at[y], &mut bytes);
        // Each segment ends where the next starts.
        out.push((
            bytes,
            Container::MpegTs,
            points[x].time_us,
            points[y].time_us,
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(v: &[(u64, u64)]) -> Vec<Point> {
        v.iter()
            .map(|&(t, c)| Point {
                time_us: t,
                cost: c,
            })
            .collect()
    }

    #[test]
    fn keyframes_are_grouped_as_far_as_the_bounds_allow() {
        let p = pts(&[(0, 0), (10, 40), (20, 80), (30, 120), (40, 160)]);
        assert_eq!(plan(&p, 100, 1000), Ok(vec![(0, 2), (2, 4)]));
        // Greedy, the last a stub; even, two of two.
        let q = pts(&[(0, 0), (10, 10), (20, 20), (30, 30), (40, 40), (50, 50)]);
        assert_eq!(plan(&q, 1000, 40), Ok(vec![(0, 4), (4, 5)]));
        assert_eq!(plan_even(&q, 1000, 40), Ok(vec![(0, 3), (3, 5)]));
        assert_eq!(plan(&p, 1000, 15), Ok(vec![(0, 1), (1, 2), (2, 3), (3, 4)]));
        let g = plan(&p, 30, 1000).unwrap_err();
        assert_eq!((g.at_us, g.gap_us, g.bytes), (0, 10, 40));
    }

    #[test]
    fn ticks_undo_the_microseconds_a_timescale_was_read_as() {
        for scale in [600u32, 1000, 12_800, 44_100, 90_000, 1_000_000] {
            for n in [0u64, 1, 7, 1001, 123_456_789] {
                assert_eq!(
                    ticks(super::super::demux::us(n, u64::from(scale)), scale),
                    n
                );
            }
        }
    }

    #[test]
    fn matroska_decoding_times_are_its_presentation_times_in_order_moved_back() {
        let mut s = Stream::new(TrackKind::Video, Codec::H264, "H.264".into());
        s.presented = true;
        let p = |t| Packet {
            at: 0,
            len: 1,
            time_us: t,
            cts_us: 0,
            key: false,
        };
        // I P B B as stored, shown I B B P.
        let packets = [p(0), p(120), p(40), p(80)];
        let t = decode_and_show(&s, &packets);
        assert!(t.iter().all(|&(d, p)| d as i64 <= p), "{t:?}");
        assert_eq!(
            t.iter().map(|x| x.1).collect::<Vec<_>>(),
            vec![0, 120, 40, 80]
        );
    }

    #[test]
    fn h264_with_start_codes_is_rewritten_with_lengths_and_configured() {
        let sps = [0x67, 0x42, 0xC0, 0x1E, 0xAA];
        let pps = [0x68, 0xCE];
        let mut pic = vec![0, 0, 0, 1];
        pic.extend(sps);
        pic.extend([0, 0, 1]);
        pic.extend(pps);
        pic.extend([0, 0, 1, 0x65, 9, 9]);
        let (bytes, ranges, record) = avcc(&[&pic]).unwrap();
        assert_eq!(&bytes[..4], &[0, 0, 0, 5]);
        assert_eq!(ranges, vec![0..bytes.len()]);
        assert_eq!(&record[..6], &[1, 0x42, 0xC0, 0x1E, 0xFF, 0xE1]);
        assert!(avcc(&[&[0, 0, 1, 0x65, 1][..]]).is_none());
    }

    /// When the first packet of each track of `bytes` is shown, the picture's
    /// then the sound's, in milliseconds.
    fn starts(bytes: &[u8]) -> (i64, i64) {
        let c = probe(bytes).unwrap().container;
        let d = super::super::demux::demux(bytes, c, None).unwrap();
        let at = |s: &Stream| s.packets.iter().map(|p| s.placed_us(p)).min().unwrap() / 1000;
        (at(d.video.as_ref().unwrap()), at(d.audio.as_ref().unwrap()))
    }

    #[test]
    fn sound_that_starts_late_or_is_trimmed_keeps_its_place_by_the_picture() {
        let options = SplitOptions::default().with_max_part_ms(Some(2_500));
        for (name, sound) in [("late.mp4", 872), ("late.mkv", 872), ("late.flv", 907)] {
            let s = segment(&fixture(name), &options).unwrap();
            assert_eq!(s.parts[0].offset_ms, 0, "{name}");
            let (v, a) = starts(&s.parts[0].bytes);
            assert!((0..=200).contains(&v), "{name}: {v}");
            assert!((a - sound).abs() <= 2, "{name}: {a}");
            let (_, a) = starts(&s.parts[1].bytes);
            assert!((0..=130).contains(&a), "{name}: {a}");
        }
        // Cut 1.4 s in, between two keyframes: the second is shown 0.6 s in.
        let options = options.with_max_part_ms(Some(4_000));
        let s = segment(&fixture("trimmed.mp4"), &options).unwrap();
        assert_eq!(s.parts[1].offset_ms, 2_600);
        for p in &s.parts[1..] {
            let (v, a) = starts(&p.bytes);
            assert!(v == 0 && (0..=130).contains(&a), "{p:?}: {v} {a}");
        }
        let (v, a) = starts(&s.parts[0].bytes);
        // The pictures before the cut are decoded and not shown; of the
        // sound before it, only the packet heard across it is kept.
        assert!((v + 1_400).abs() <= 2 && (-128..=0).contains(&a), "{v} {a}");
    }

    #[test]
    fn a_recording_timed_from_later_than_0_is_cut_from_its_start() {
        let data = fixture("from-ten.mkv");
        let options = SplitOptions::default().with_max_part_ms(Some(3_000));
        let s = segment(&data, &options).unwrap();
        assert_eq!(s.parts[0].offset_ms, 9_872);
        assert_eq!(s.parts[1].offset_ms, 12_000);
        assert!(starts(&s.parts[1].bytes).0 == 0);
    }

    #[test]
    fn an_avi_stream_s_start_is_read_and_written() {
        let data = fixture("seg.avi");
        let at = data.windows(4).position(|w| w == b"auds").unwrap() - 8 + 8 + 28;
        let clock = |k: usize| u32::from_le_bytes(data[at - k..at - k + 4].try_into().unwrap());
        let (scale, rate) = (clock(8), clock(4));
        let mut late = data.clone();
        // A second and a half.
        late[at..at + 4].copy_from_slice(&(rate * 3 / 2 / scale).to_le_bytes());
        assert!((starts(&late).1 - 1_500).abs() <= 100);
        let options = SplitOptions::default().with_max_part_ms(Some(2_500));
        let s = segment(&late, &options).unwrap();
        assert!((starts(&s.parts[0].bytes).1 - 1_500).abs() <= 100);
        // A start past an hour is none.
        late[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(starts(&late).1, 0);
    }

    #[test]
    fn a_file_cut_short_claims_no_more_than_what_is_there() {
        // Its index first, half of its samples gone.
        let one = one_sound_track(&fixture("seg.mp4"), &SplitOptions::default()).unwrap();
        let half = &one.0[..one.0.len() * 6 / 10];
        for data in [half, &fixture("seg-h264.mkv")[..6_000]] {
            let s = segment(data, &SplitOptions::default()).unwrap();
            let lasts: u64 = s.parts.iter().map(|p| p.duration_ms).sum();
            assert!((500..3_500).contains(&lasts), "{lasts}");
        }
    }

    #[test]
    fn a_table_listing_the_same_bytes_again_and_again_is_cut_short() {
        let mut data = fixture("seg.mp4");
        // Every picture the size of most of the file, each chunk at its start.
        let n = data.len() as u32;
        let boxes = |data: &[u8], kind: &[u8]| -> Vec<usize> {
            (0..data.len() - 4)
                .filter(|&i| &data[i..i + 4] == kind)
                .collect()
        };
        for at in boxes(&data, b"stsz") {
            data[at + 8..at + 12].copy_from_slice(&(n - 100).to_be_bytes());
        }
        for at in boxes(&data, b"stco") {
            let chunks = u32::from_be_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize;
            for k in 0..chunks {
                data[at + 12 + 4 * k..at + 16 + 4 * k].copy_from_slice(&50u32.to_be_bytes());
            }
        }
        let d = super::super::demux::demux(&data, Container::Mp4, None).unwrap();
        for s in [d.audio.unwrap(), d.video.unwrap()] {
            assert!(s.packets.len() <= 3 && s.truncated, "{}", s.packets.len());
        }
    }

    #[test]
    fn a_track_described_by_several_sample_entries_is_not_cut() {
        let mut data = fixture("seg.mp4");
        let at = data.windows(4).position(|w| w == b"stsc").unwrap();
        // Its first run of chunks is of the second entry.
        data[at + 20..at + 24].copy_from_slice(&2u32.to_be_bytes());
        let e = segment(&data, &SplitOptions::default()).unwrap_err();
        assert!(e.to_string().contains("changes its format"), "{e}");
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    /// Every packet of the source is in exactly one segment, each segment
    /// opens on a keyframe, and each packet is shown at its time in the
    /// whole once its segment's offset is added back.
    #[test]
    fn every_packet_is_copied_once_and_shown_at_its_time() {
        let options = SplitOptions::default().with_max_part_ms(Some(1_500));
        for name in [
            "seg.mp4",
            "seg-h264.mkv",
            "seg-vp9.webm",
            "seg.avi",
            "seg-h264.avi",
            "seg.flv",
        ] {
            let data = fixture(name);
            let c = probe(&data).unwrap().container;
            let d = super::super::demux::demux(&data, c, None).unwrap();
            let (v, a) = (d.video.unwrap(), d.audio.unwrap());
            let s = segment(&data, &options).unwrap();
            let (mut nv, mut na) = (0, 0);
            let mut shown: Vec<u64> = Vec::new();
            for p in &s.parts {
                let e = super::super::demux::demux(&p.bytes, p.probe.container, None).unwrap();
                let (sv, sa) = (e.video.unwrap(), e.audio.unwrap());
                assert!(sv.packets[0].key, "{name}: a segment opens on a keyframe");
                nv += sv.packets.len();
                na += sa.packets.len();
                shown.extend(sv.packets.iter().map(|q| {
                    let t = if sv.presented {
                        q.time_us
                    } else {
                        sv.shown_us(q)
                    };
                    t + p.offset_ms * 1000
                }));
            }
            assert_eq!(nv, v.packets.len(), "{name}: video packets");
            assert_eq!(na, a.packets.len(), "{name}: audio packets");
            let want: Vec<u64> = v
                .packets
                .iter()
                .map(|q| {
                    if v.presented {
                        q.time_us
                    } else {
                        v.shown_us(q)
                    }
                })
                .collect();
            for (k, (got, want)) in shown.iter().zip(&want).enumerate() {
                assert!(
                    got.abs_diff(*want) <= 1_000,
                    "{name} packet {k}: {got} for {want}"
                );
            }
        }
    }

    /// A file whose bytes are corrupted here and there is cut or refused,
    /// never more: each segment still reads back, within its bounds.
    #[test]
    fn a_corrupted_file_is_cut_or_refused_and_each_segment_stays_bounded() {
        let options = SplitOptions::default()
            .with_max_part_ms(Some(1_500))
            .with_request(crate::Options::default().with_max_request_bytes(40_000));
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for name in [
            "seg.mp4",
            "seg-h264.mkv",
            "seg-vp9.webm",
            "seg.avi",
            "seg.flv",
            "seg.ts",
        ] {
            let clean = fixture(name);
            for _ in 0..200 {
                let mut data = clean.clone();
                for _ in 0..4 {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let at = (seed as usize) % data.len();
                    data[at] = (seed >> 32) as u8;
                }
                if let Ok(s) = segment(&data, &options) {
                    for p in &s.parts {
                        assert!(p.duration_ms <= 1_500 && p.duration_ms > 0, "{name}: {p:?}");
                        assert!(p.bytes.len() <= 40_000, "{name}: {p:?}");
                    }
                }
            }
        }
    }
}
