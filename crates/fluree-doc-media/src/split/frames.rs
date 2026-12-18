//! Which frames of a video are kept: at its shot changes, at least one a
//! minute, at most one every five seconds.
//!
//! The candidates are the keyframes the container indexes, found without
//! decoding anything. A keyframe decodes on its own, and encoders place one
//! at each cut they detect (x264 and libvpx do by default) as well as at a
//! fixed interval, so the keyframes are where the shots change, and a few
//! more. A candidate is decoded, shrunk at once, and kept when it differs
//! from the last frame kept by [`THRESHOLD`] or more ([`Signature::distance`]).
//! Then the bounds hold, whatever the video:
//!
//! - **At most one every [`FrameOptions::min_gap_ms`]**: a candidate sooner
//!   than that after the last kept is not even decoded.
//! - **At least one every [`FrameOptions::max_gap_ms`]**: where nothing
//!   changes for a minute, the last candidate before the minute is up is
//!   kept all the same (it was decoded, and is held, one frame, until
//!   then). Where the keyframes themselves are further apart than that, the
//!   frame at the minute is decoded from the keyframe before it, frame by
//!   frame, at most [`FrameOptions::max_fill_packets`] of them, with a
//!   decoder that reads frames between keyframes; with one that reads
//!   keyframes alone (VP8 here), the gap stays, and is reported.
//! - **At most [`FrameOptions::max_frames`]** in all, and at most
//!   [`FrameOptions::max_decoded`] frames and
//!   [`FrameOptions::max_decoded_pixels`] pixels decoded: past any, the rest
//!   of the video is not looked at, and the reading says from when.
//!
//! One decoded frame is held at a time, and the one candidate waiting for
//! the minute to be up, both shrunk to [`FrameOptions::max_side`]; each kept
//! frame is encoded as a JPEG as it is kept, and its pixels dropped.

use super::decode::Decoder;
use super::demux::Stream;
use super::picture::{jpeg, Picture, Signature};

/// How different a candidate must be from the last frame kept to be kept
/// as a new shot: 0.20 of [`Signature::distance`], the mean difference of
/// two frames' colours over a 32 × 18 grid.
///
/// Measured on `tests/fixtures/cuts*.{webm,mp4}`: four of ffmpeg's
/// synthetic patterns (a moving test card, colour bars, a fractal zoom, a
/// colour test card) of ten seconds each, a keyframe every four seconds and
/// at each cut, encoded as VP8, AV1 and H.264. The three cuts measure 0.38
/// to 0.53 in every codec; keyframes within one shot 0.00 to 0.08 (VP8,
/// H.264) and 0.00 to 0.15 (AV1, whose low-rate keyframes blur the moving
/// card more). 0.20 sits between the two, nearer the shots, so that a cut
/// between two scenes less unlike than test patterns is still seen.
///
/// What the measure does not see is a still picture changing in part: a
/// slide whose title and line of text are replaced on the same white
/// ground measures 0.01, as much as a lossy encoder's noise. Such a change
/// is not a cut here; the minute's floor still keeps a frame of the new
/// slide within a minute of it.
pub const THRESHOLD: f32 = 0.20;

/// What frames are kept of a video, and the bounds on what keeping them
/// costs.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FrameOptions {
    /// The least time between two frames kept: 5 s.
    pub min_gap_ms: u64,
    /// The most time between two frames kept, where the video lets it be
    /// held: 60 s.
    pub max_gap_ms: u64,
    /// The most frames kept of one video: 120, two hours at one a minute.
    pub max_frames: usize,
    /// The most frames decoded in all, keyframes and the frames decoded
    /// between keyframes to reach a minute: 20,000.
    pub max_decoded: usize,
    /// The most pixels decoded in all, before shrinking: 40 billion, 20,000
    /// frames of 1080p. A frame of a video that states 8K pixels costs
    /// sixteen times one of 1080p to decode, and the count of frames alone
    /// would let a file of a few such keyframes listed many times take
    /// hours.
    pub max_decoded_pixels: u64,
    /// The most frames decoded from one keyframe to reach the minute where
    /// keyframes are sparser than that: 3,600, a minute at 60 frames a second.
    pub max_fill_packets: usize,
    /// How different a candidate must be from the last kept ([`THRESHOLD`]).
    pub threshold: f32,
    /// The longest side of a frame kept, in pixels: 768, one tile of the
    /// provider's image tiling, as a described picture is sent at.
    pub max_side: u32,
    /// The JPEG quality a frame kept is encoded at: 85.
    pub quality: u8,
}

impl Default for FrameOptions {
    fn default() -> Self {
        FrameOptions {
            min_gap_ms: 5_000,
            max_gap_ms: 60_000,
            max_frames: 120,
            max_decoded: 20_000,
            max_decoded_pixels: 40_000_000_000,
            max_fill_packets: 3_600,
            threshold: THRESHOLD,
            max_side: 768,
            quality: 85,
        }
    }
}

impl FrameOptions {
    /// The same, with gaps between kept frames of `min_ms` to `max_ms`.
    pub fn with_gaps(self, min_ms: u64, max_ms: u64) -> Self {
        FrameOptions {
            min_gap_ms: min_ms,
            max_gap_ms: max_ms.max(min_ms),
            ..self
        }
    }

    /// The same, at most `n` frames kept.
    pub fn with_max_frames(self, n: usize) -> Self {
        FrameOptions {
            max_frames: n,
            ..self
        }
    }

    /// The same, at most `decoded` frames decoded in all and `fill` from
    /// one keyframe to reach a minute.
    pub fn with_decode_limits(self, decoded: usize, fill: usize) -> Self {
        FrameOptions {
            max_decoded: decoded,
            max_fill_packets: fill,
            ..self
        }
    }

    /// The same, at most `pixels` decoded in all, before shrinking.
    pub fn with_max_decoded_pixels(self, pixels: u64) -> Self {
        FrameOptions {
            max_decoded_pixels: pixels,
            ..self
        }
    }

    /// The same, a candidate kept at a distance of `threshold` or more.
    pub fn with_threshold(self, threshold: f32) -> Self {
        FrameOptions { threshold, ..self }
    }
}

/// Why a frame was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kept {
    /// The video's first frame decoded.
    First,
    /// It differs from the frame kept before it: a new shot.
    Cut,
    /// A minute went by with no new shot.
    Floor,
}

/// A frame kept, as it is handed on: a JPEG, shrunk, at its time.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    /// Milliseconds from the start of the video.
    pub time_ms: u64,
    /// Where the next frame kept is, or the video's end: the span this
    /// frame stands for.
    pub end_ms: u64,
    pub width: u32,
    pub height: u32,
    /// The frame encoded as a JPEG.
    pub jpeg: Vec<u8>,
    pub kept: Kept,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Frame({} ms, {:?}, {}×{}, {} bytes)",
            self.time_ms,
            self.kept,
            self.width,
            self.height,
            self.jpeg.len()
        )
    }
}

/// What looking for frames came to.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameReport {
    /// Keyframes the container indexes.
    pub candidates: usize,
    /// Frames decoded, keyframes and frames between them.
    pub decoded: usize,
    /// The pixels of the frames decoded, before shrinking.
    pub decoded_pixels: u64,
    /// Frames the decoder could not decode, skipped.
    pub decode_errors: usize,
    /// The first error the decoder gave, if it gave any.
    pub first_error: Option<String>,
    /// Gaps of more than [`FrameOptions::max_gap_ms`] left, where keyframes
    /// are sparser than that and the decoder reads keyframes alone.
    pub gaps_left: usize,
    /// Where the video stopped being looked at, past [`FrameOptions::max_frames`]
    /// or [`FrameOptions::max_decoded`], in milliseconds.
    pub stopped_at_ms: Option<u64>,
}

/// The frame of `candidate`, decoded as a keyframe, if it decodes.
fn decode_key(
    data: &[u8],
    s: &Stream,
    i: usize,
    dec: &mut dyn Decoder,
    report: &mut FrameReport,
) -> Option<Picture> {
    report.decoded += 1;
    let packet = &s.packets[i];
    let got = dec.reset().and_then(|_| {
        let first = dec.decode(&s.payload(data, packet), true)?;
        match first {
            Some(p) => Ok(Some(p)),
            None => dec.flush(),
        }
    });
    match got {
        Ok(Some(p)) => {
            report.decoded_pixels = report.decoded_pixels.saturating_add(p.source_pixels);
            Some(p)
        }
        Ok(None) => {
            report.decode_errors += 1;
            report
                .first_error
                .get_or_insert_with(|| "a keyframe gave no picture".into());
            None
        }
        Err(e) => {
            report.decode_errors += 1;
            report.first_error.get_or_insert(e);
            None
        }
    }
}

/// The frame at `target_us`, decoded from the keyframe at or before it,
/// frame after frame: its picture and its time, the last frame reached
/// before the target or the fill bound.
fn decode_at(
    data: &[u8],
    s: &Stream,
    keys: &[usize],
    target_us: u64,
    dec: &mut dyn Decoder,
    o: &FrameOptions,
    report: &mut FrameReport,
) -> Option<(u64, Picture)> {
    let k = keys
        .partition_point(|&i| s.packets[i].time_us <= target_us)
        .checked_sub(1)?;
    let start = keys[k];
    dec.reset().ok()?;
    let mut last: Option<(u64, Picture)> = None;
    let mut reached = s.packets[start].time_us;
    for (n, p) in s.packets[start..].iter().enumerate() {
        if n >= o.max_fill_packets
            || report.decoded >= o.max_decoded
            || report.decoded_pixels >= o.max_decoded_pixels
            || (n > 0 && p.time_us > target_us)
        {
            break;
        }
        report.decoded += 1;
        reached = p.time_us;
        match dec.decode(&s.payload(data, p), n == 0) {
            Ok(Some(pic)) => {
                report.decoded_pixels = report.decoded_pixels.saturating_add(pic.source_pixels);
                last = Some((p.time_us, pic));
            }
            Ok(None) => {}
            Err(e) => {
                report.decode_errors += 1;
                report.first_error.get_or_insert(e);
                break;
            }
        }
    }
    if let Ok(Some(pic)) = dec.flush() {
        report.decoded_pixels = report.decoded_pixels.saturating_add(pic.source_pixels);
        last = Some((reached, pic));
    }
    last
}

/// What selecting has kept so far: the frames, and the last one's time and
/// signature.
struct Selection {
    out: Vec<Frame>,
    last: Option<(u64, Signature)>,
}

impl Selection {
    fn keep(
        &mut self,
        t: u64,
        pic: Picture,
        why: Kept,
        o: &FrameOptions,
        report: &mut FrameReport,
    ) {
        let sig = Signature::of(&pic);
        self.last = Some((t, sig));
        match jpeg(&pic, o.quality) {
            Ok(bytes) => self.out.push(Frame {
                time_ms: t / 1000,
                end_ms: 0,
                width: pic.width,
                height: pic.height,
                jpeg: bytes,
                kept: why,
            }),
            Err(e) => {
                report.decode_errors += 1;
                report.first_error.get_or_insert(e);
            }
        }
    }

    fn last_us(&self) -> Option<u64> {
        self.last.as_ref().map(|(t, _)| *t)
    }
}

/// The frames to keep of the video track `s` of `data`, decoded with `dec`;
/// the video ends at `end_us`.
pub(crate) fn select(
    data: &[u8],
    s: &Stream,
    dec: &mut dyn Decoder,
    o: &FrameOptions,
    end_us: u64,
) -> (Vec<Frame>, FrameReport) {
    let mut report = FrameReport::default();
    let mut keys: Vec<usize> = (0..s.packets.len()).filter(|&i| s.packets[i].key).collect();
    keys.sort_by_key(|&i| (s.packets[i].time_us, i));
    keys.dedup_by_key(|i| s.packets[*i].time_us);
    report.candidates = keys.len();
    let (min_gap, max_gap) = (
        o.min_gap_ms.saturating_mul(1000),
        o.max_gap_ms.saturating_mul(1000).max(1),
    );
    let end = end_us.max(s.end_us());
    let mut k = Selection {
        out: Vec::new(),
        last: None,
    };
    // The candidate last decoded and not kept, held for the minute.
    let mut pending: Option<(u64, Picture)> = None;
    let spent = |k: &Selection, r: &FrameReport| {
        k.out.len() >= o.max_frames
            || r.decoded >= o.max_decoded
            || r.decoded_pixels >= o.max_decoded_pixels
    };
    // Hold the minute up to `until`: keep what waits, or decode the frame
    // at the minute, while `until` is more than a minute past the last kept.
    let floor = |until: u64,
                 k: &mut Selection,
                 pending: &mut Option<(u64, Picture)>,
                 dec: &mut dyn Decoder,
                 report: &mut FrameReport| {
        while let Some(lt) = k.last_us() {
            if until <= lt.saturating_add(max_gap) || spent(k, report) {
                return;
            }
            if let Some((t, pic)) = pending.take() {
                k.keep(t, pic, Kept::Floor, o, report);
                continue;
            }
            if !dec.inter() {
                report.gaps_left += 1;
                return;
            }
            match decode_at(data, s, &keys, lt.saturating_add(max_gap), dec, o, report) {
                Some((t, pic)) if t > lt => k.keep(t, pic, Kept::Floor, o, report),
                _ => {
                    report.gaps_left += 1;
                    return;
                }
            }
        }
    };
    for &i in &keys {
        let t = s.packets[i].time_us;
        floor(t, &mut k, &mut pending, dec, &mut report);
        if spent(&k, &report) {
            report.stopped_at_ms = Some(t / 1000);
            break;
        }
        if k.last_us().is_some_and(|lt| t < lt.saturating_add(min_gap)) {
            continue;
        }
        let Some(pic) = decode_key(data, s, i, dec, &mut report) else {
            continue;
        };
        match &k.last {
            None => k.keep(t, pic, Kept::First, o, &mut report),
            Some((_, ls)) if Signature::of(&pic).distance(ls) >= o.threshold => {
                pending = None;
                k.keep(t, pic, Kept::Cut, o, &mut report);
            }
            Some((lt, _)) if t >= lt.saturating_add(max_gap) => {
                k.keep(t, pic, Kept::Floor, o, &mut report)
            }
            Some(_) => pending = Some((t, pic)),
        }
    }
    if report.stopped_at_ms.is_none() {
        floor(end, &mut k, &mut pending, dec, &mut report);
        if spent(&k, &report)
            && k.last_us()
                .is_some_and(|lt| end > lt.saturating_add(max_gap))
        {
            report.stopped_at_ms = k.last_us().map(|lt| lt / 1000);
        }
    }
    let mut out = k.out;
    let end_ms = end / 1000;
    let times: Vec<u64> = out.iter().map(|f| f.time_ms).collect();
    for (n, f) in out.iter_mut().enumerate() {
        f.end_ms = times.get(n + 1).copied().unwrap_or(end_ms).max(f.time_ms);
    }
    (out, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::TrackKind;
    use crate::split::demux::{Codec, Stream};

    /// A decoder of make-believe frames: a packet's first byte is its
    /// scene, drawn as a solid colour; a packet of 0xFF is broken.
    struct Fake {
        inter: bool,
        decoded: usize,
    }

    impl Decoder for Fake {
        fn decode(&mut self, packet: &[u8], _key: bool) -> Result<Option<Picture>, String> {
            self.decoded += 1;
            match packet[0] {
                0xFF => Err("broken".into()),
                scene => {
                    let (y, u, v) = [
                        (41, 240, 110),
                        (145, 54, 34),
                        (210, 16, 146),
                        (81, 90, 240),
                        (128, 128, 128),
                    ][usize::from(scene) % 5];
                    Ok(Some(super::super::picture::shrink(64, 36, 64, |_, _| {
                        (y, u, v)
                    })))
                }
            }
        }
        fn reset(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn inter(&self) -> bool {
            self.inter
        }
    }

    /// A stream of one packet a second for `secs`, keyframes every
    /// `key_every` seconds, the scene changing at each of `cuts`.
    fn video(secs: u64, key_every: u64, cuts: &[u64]) -> (Vec<u8>, Stream) {
        let mut s = Stream::new(TrackKind::Video, Codec::Vp8, "VP8".into());
        let mut data = Vec::new();
        for t in 0..secs {
            let scene = cuts.iter().filter(|&&c| c <= t).count() as u8;
            let key = t % key_every == 0 || cuts.contains(&t);
            s.packets.push(crate::split::demux::Packet {
                at: data.len(),
                len: 1,
                time_us: t * 1_000_000,
                cts_us: 0,
                key,
            });
            data.push(scene);
        }
        s.duration_us = Some(secs * 1_000_000);
        (data, s)
    }

    fn times(f: &[Frame]) -> Vec<u64> {
        f.iter().map(|f| f.time_ms / 1000).collect()
    }

    #[test]
    fn a_frame_is_kept_at_each_cut() {
        let (data, s) = video(40, 2, &[10, 23, 31]);
        let (f, r) = select(
            &data,
            &s,
            &mut Fake {
                inter: false,
                decoded: 0,
            },
            &FrameOptions::default(),
            0,
        );
        assert_eq!(times(&f), vec![0, 10, 23, 31]);
        assert_eq!(f[1].kept, Kept::Cut);
        assert_eq!(f[3].end_ms, 40_000);
        // Candidates within five seconds of the last kept are not decoded.
        assert!(r.decoded < r.candidates, "{r:?}");
    }

    #[test]
    fn a_shot_that_does_not_change_is_still_seen_every_minute() {
        let (data, s) = video(200, 4, &[]);
        let (f, _) = select(
            &data,
            &s,
            &mut Fake {
                inter: false,
                decoded: 0,
            },
            &FrameOptions::default(),
            0,
        );
        // The last keyframe before each minute is up.
        assert_eq!(times(&f), vec![0, 60, 120, 180]);
        assert!(f[1..].iter().all(|f| f.kept == Kept::Floor));
        for w in f.windows(2) {
            assert!(w[1].time_ms - w[0].time_ms <= 60_000);
        }
    }

    #[test]
    fn cuts_closer_than_five_seconds_are_one_frame() {
        let (data, s) = video(30, 10, &[10, 12, 14, 20]);
        let (f, _) = select(
            &data,
            &s,
            &mut Fake {
                inter: false,
                decoded: 0,
            },
            &FrameOptions::default(),
            0,
        );
        assert_eq!(times(&f), vec![0, 10, 20]);
    }

    #[test]
    fn sparse_keyframes_are_filled_at_the_minute_by_a_decoder_that_reads_between_them() {
        let (data, s) = video(300, 150, &[]);
        let mut dec = Fake {
            inter: true,
            decoded: 0,
        };
        let (f, r) = select(&data, &s, &mut dec, &FrameOptions::default(), 0);
        assert_eq!(times(&f), vec![0, 60, 120, 150, 210, 270]);
        assert_eq!(r.gaps_left, 0);
        // Without one, the gaps stay and are counted.
        let (f, r) = select(
            &data,
            &s,
            &mut Fake {
                inter: false,
                decoded: 0,
            },
            &FrameOptions::default(),
            0,
        );
        assert_eq!(times(&f), vec![0, 150]);
        assert_eq!(r.gaps_left, 2);
    }

    #[test]
    fn past_the_cap_the_rest_is_not_looked_at_and_said() {
        let cuts: Vec<u64> = (1..100).map(|c| c * 6).collect();
        let (data, s) = video(600, 6, &cuts);
        let o = FrameOptions::default().with_max_frames(10);
        let (f, r) = select(
            &data,
            &s,
            &mut Fake {
                inter: false,
                decoded: 0,
            },
            &o,
            0,
        );
        assert_eq!(f.len(), 10);
        assert_eq!(r.stopped_at_ms, Some(60_000));
    }

    #[test]
    fn past_the_pixels_decoded_the_rest_is_not_looked_at() {
        let cuts: Vec<u64> = (1..100).map(|c| c * 6).collect();
        let (data, s) = video(600, 6, &cuts);
        // Each fake frame is 64 × 36: three of them.
        let o = FrameOptions::default().with_max_decoded_pixels(3 * 64 * 36);
        let (f, r) = select(
            &data,
            &s,
            &mut Fake {
                inter: false,
                decoded: 0,
            },
            &o,
            0,
        );
        assert_eq!(f.len(), 3);
        assert_eq!(r.decoded_pixels, 3 * 64 * 36);
        assert_eq!(r.stopped_at_ms, Some(18_000));
    }

    #[test]
    fn a_keyframe_that_does_not_decode_is_skipped_and_counted() {
        let (mut data, s) = video(20, 5, &[]);
        data[5] = 0xFF;
        let (f, r) = select(
            &data,
            &s,
            &mut Fake {
                inter: false,
                decoded: 0,
            },
            &FrameOptions::default(),
            0,
        );
        assert_eq!(times(&f), vec![0]);
        assert_eq!(r.decode_errors, 1);
        assert_eq!(r.first_error.as_deref(), Some("broken"));
    }
}

#[cfg(all(test, any(feature = "vp8", feature = "av1", feature = "h264")))]
mod measured {
    use super::super::{decode, demux};
    use super::*;

    /// The distance from each keyframe of a fixture to the one before it,
    /// as `(time in s, distance)`.
    pub(crate) fn distances(name: &str) -> Vec<(f64, f32)> {
        let data = std::fs::read(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let container = crate::probe::sniff(&data).unwrap();
        let v = demux::demux(&data, container).unwrap().video.unwrap();
        let mut dec = decode::for_stream(&v, 768).unwrap();
        let mut last: Option<Signature> = None;
        let mut out = Vec::new();
        for p in v.packets.iter().filter(|p| p.key) {
            dec.reset().unwrap();
            let pic = dec.decode(&v.payload(&data, p), true).unwrap().unwrap();
            let sig = Signature::of(&pic);
            if let Some(l) = &last {
                out.push((p.time_us as f64 / 1e6, sig.distance(l)));
            }
            last = Some(sig);
        }
        out
    }

    /// Every keyframe at a cut is at [`THRESHOLD`] or more from the one
    /// before, every other one under it.
    fn cuts_are_told_from_shots(name: &str) {
        let d = distances(name);
        assert!(d.len() >= 9, "{d:?}");
        for (t, dist) in d {
            let cut = [10.0, 20.0, 30.0].contains(&t);
            assert_eq!(dist >= THRESHOLD, cut, "{name} at {t} s: {dist}");
        }
    }

    #[cfg(feature = "vp8")]
    #[test]
    fn vp8_keyframes_of_one_shot_are_near_and_across_a_cut_far() {
        cuts_are_told_from_shots("cuts.webm");
    }

    #[cfg(feature = "av1")]
    #[test]
    fn av1_keyframes_of_one_shot_are_near_and_across_a_cut_far() {
        cuts_are_told_from_shots("cuts-av1.mp4");
    }

    #[cfg(feature = "h264")]
    #[test]
    fn h264_keyframes_of_one_shot_are_near_and_across_a_cut_far() {
        cuts_are_told_from_shots("cuts-h264.mp4");
    }
}
