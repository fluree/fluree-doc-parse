//! Which frames of a video are kept: at its changes of picture, at least
//! one a minute, at most one every five seconds.
//!
//! ffmpeg decodes the video and chooses them as it goes
//! ([`fluree_doc_ffmpeg::Ffmpeg::frames`]), so that only those come out of
//! it, one at a time, shrunk; each is encoded as a JPEG here and its pixels
//! dropped.

use crate::probe::Container;
use fluree_doc_ffmpeg as ffmpeg;
use fluree_doc_ffmpeg::{Demuxer, Ffmpeg, Input};
use std::path::Path;

/// The scene score a change of picture is told by: 0.02, as ffmpeg's
/// `scene` gives it, from 0 to 1.
///
/// Set low, for the change that matters most and shows least: a slide
/// whose words are replaced on the same ground. `tests/fixtures/slides.mp4`
/// holds four such, which score 0.037 to 0.069, and nothing else of it
/// scores past 0.003. One line added to a slide scores 0.012, under it: it
/// is seen in the next frame kept, within the minute.
///
/// In a film a score this low is also reached by what moves, and the five
/// seconds between two frames are then what bounds them. Over a 12-minute
/// documentary (84 cuts): 0.01 keeps 137 frames, 0.02 116, 0.05 77, 0.1 68
/// and 0.3 35; every cut is shown by a frame within five seconds down from
/// 0.1, and 54 of the 84 at 0.3.
pub const THRESHOLD: f64 = 0.02;

/// The most frames of one video looked at for their text
/// ([`FrameOptions::for_text`]): twenty minutes at one a second. Past it
/// they are further apart.
pub const TEXT_FRAMES: usize = 1_200;

/// The most bytes the frames kept of one video take together, as they are
/// held: 512 MiB. A square frame of noise at 1280 pixels, as a hostile video
/// is made of, takes 1.2 MB.
const MAX_FRAMES_BYTES: usize = 512 << 20;

/// The pictures before the last of a file cut short among which an error may
/// be of its end: ffmpeg reads ahead of the frame it gives, and says at once
/// what it meets there. Up to 23 pictures ahead, over six codecs at 1 and 25
/// a second.
pub(crate) const AHEAD: usize = 50;

/// What frames are kept of a video, and the bounds on them.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FrameOptions {
    /// The least time between two frames kept: 5 s. A change sooner is kept
    /// when they have passed.
    pub min_gap_ms: u64,
    /// The most time between two frames kept: 60 s.
    pub max_gap_ms: u64,
    /// The most frames kept of one video: 120, two hours at one a minute,
    /// ten minutes at one every five seconds.
    pub max_frames: usize,
    /// The scene score a change is told by ([`THRESHOLD`]).
    pub threshold: f64,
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

    /// The same, a frame's longest side `pixels` at most.
    pub fn with_max_side(self, pixels: u32) -> Self {
        FrameOptions {
            max_side: pixels,
            ..self
        }
    }

    /// The frames of a video of `duration_ms` looked at for the text they
    /// show, rather than for what the picture is: one at least every two
    /// seconds and at most every second, so that a caption of two seconds
    /// is in one, and its end is told; at most [`TEXT_FRAMES`], spread over
    /// the whole of a longer video; and larger, as small print is read in
    /// them.
    pub fn for_text(duration_ms: Option<u64>) -> Self {
        let spread = duration_ms.unwrap_or(0).div_ceil(TEXT_FRAMES as u64 - 1);
        let gap = spread.max(1_000);
        FrameOptions::default()
            .with_gaps(gap, gap * 2)
            .with_max_frames(TEXT_FRAMES)
            .with_max_side(1280)
    }

    /// The same, a change told by a score of `threshold` or more.
    pub fn with_threshold(self, threshold: f64) -> Self {
        FrameOptions { threshold, ..self }
    }
}

/// Why a frame was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kept {
    /// The video's first frame.
    First,
    /// The picture changed since the frame kept before it.
    Cut,
    /// A minute went by with no change.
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
    /// What decoded them, with its version; `None` where nothing did.
    pub decoder: Option<String>,
    /// The errors it reported, damage it read past.
    pub decode_errors: u64,
    /// Those reported too long before the last picture there to be of where
    /// its file ends: damage inside the video. 0 where its pictures are not
    /// listed.
    pub errors_inside: u64,
    /// The last of them, or what ended it before the video's end.
    pub error: Option<String>,
    /// It ended before the video did: the frames kept are the ones before.
    pub cut_short: bool,
    /// It did for another reason than damage where its file ends: it was
    /// stopped, it failed with no error told of what it decoded, or pictures
    /// there are, further than two frames kept may be apart, were not looked at.
    /// As [`FrameReport::cut_short`] where its pictures are not listed.
    pub cut_inside: bool,
    /// Where the video stopped being looked at, past
    /// [`FrameOptions::max_frames`], or the memory its frames may take, in
    /// milliseconds.
    pub stopped_at_ms: Option<u64>,
}

/// What ffmpeg calls `container`.
pub(crate) fn demuxer(container: Container) -> Demuxer {
    match container {
        Container::Wav => Demuxer::Wav,
        Container::Aiff => Demuxer::Aiff,
        Container::MpegAudio => Demuxer::Mp3,
        Container::Adts => Demuxer::Adts,
        Container::Flac => Demuxer::Flac,
        Container::Ogg => Demuxer::Ogg,
        Container::Mp4 | Container::QuickTime | Container::ThreeGpp => Demuxer::Mov,
        Container::Matroska | Container::WebM => Demuxer::Matroska,
        Container::Avi => Demuxer::Avi,
        Container::MpegTs => Demuxer::MpegTs,
        Container::MpegPs => Demuxer::MpegPs,
        Container::Flv => Demuxer::Flv,
        Container::Asf => Demuxer::Asf,
    }
}

/// The recording `data` as ffmpeg is given it: the file at `path` where it
/// is one, else a private copy.
pub(crate) fn input<'a>(
    data: &[u8],
    path: Option<&'a Path>,
    container: Container,
) -> Result<Input<'a>, ffmpeg::Error> {
    match path {
        Some(p) => Ok(Input::file(p, demuxer(container))),
        None => Input::bytes(data, demuxer(container)),
    }
}

/// The frames to keep of `input`'s video, which ends at `end_ms`; an error
/// met by `inside_ms` is not of where its file ends.
pub(crate) fn select(
    ffmpeg: &Ffmpeg,
    input: &Input<'_>,
    o: &FrameOptions,
    end_ms: u64,
    inside_ms: Option<u64>,
) -> (Vec<Frame>, FrameReport) {
    select_within(ffmpeg, input, o, end_ms, inside_ms, MAX_FRAMES_BYTES)
}

/// [`select`], the frames kept taking `most_bytes` at most.
fn select_within(
    ffmpeg: &Ffmpeg,
    input: &Input<'_>,
    o: &FrameOptions,
    end_ms: u64,
    inside_ms: Option<u64>,
    most_bytes: usize,
) -> (Vec<Frame>, FrameReport) {
    let mut out: Vec<Frame> = Vec::new();
    let mut unwritten = None;
    let (mut held, mut full_ms) = (0, None);
    let mut errors_inside = 0;
    let options = ffmpeg::FrameOptions {
        threshold: o.threshold,
        min_gap_ms: o.min_gap_ms,
        max_gap_ms: o.max_gap_ms,
        max_frames: o.max_frames,
        max_side: o.max_side,
    };
    let run = ffmpeg.frames(input, &options, &mut |p| {
        if full_ms.is_some() {
            return;
        }
        let kept = match out.last() {
            None => Kept::First,
            Some(_) if p.score >= o.threshold => Kept::Cut,
            Some(last) if p.time_ms - last.time_ms >= o.max_gap_ms => Kept::Floor,
            Some(_) => Kept::Cut,
        };
        let mut jpeg = Vec::new();
        let written = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, o.quality)
            .encode(&p.rgb, p.width, p.height, image::ExtendedColorType::Rgb8);
        match written {
            Ok(()) if held + jpeg.len() > most_bytes => full_ms = Some(p.time_ms),
            Ok(()) => {
                held += jpeg.len();
                if inside_ms.is_some_and(|t| p.time_ms <= t) {
                    errors_inside = p.errors;
                }
                jpeg.shrink_to_fit();
                out.push(Frame {
                    time_ms: p.time_ms,
                    end_ms: 0,
                    width: p.width,
                    height: p.height,
                    jpeg,
                    kept,
                })
            }
            Err(e) => unwritten = Some(e.to_string()),
        }
    });
    let stopped_ms = full_ms.or(run.stopped_ms);
    // The damage where a file ends is told, and the pictures before it given.
    let at_end = matches!(run.error, Some(ffmpeg::Error::Failed(_)))
        && run.damage.0 > 0
        && inside_ms.is_some()
        && out
            .last()
            .is_some_and(|f| f.time_ms + o.max_gap_ms >= end_ms);
    // What comes after a failure is not seen: the last is an instant.
    let end_ms = match run.error {
        Some(_) => 0,
        None => stopped_ms.unwrap_or(end_ms),
    };
    let ends: Vec<u64> = out.iter().skip(1).map(|f| f.time_ms).collect();
    for (i, f) in out.iter_mut().enumerate() {
        f.end_ms = ends.get(i).copied().unwrap_or(end_ms).max(f.time_ms);
    }
    let (decode_errors, last) = run.damage;
    let report = FrameReport {
        decoder: Some(ffmpeg.label()),
        decode_errors,
        errors_inside,
        cut_short: run.error.is_some(),
        cut_inside: run.error.is_some() && !at_end,
        error: run.error.map(|e| e.to_string()).or(unwritten).or(last),
        stopped_at_ms: stopped_ms,
    };
    (out, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frames_held_take_bounded_memory() {
        let ffmpeg = match Ffmpeg::find(None, Default::default()) {
            Ok(f) => f,
            Err(e) if std::env::var_os("FDOC_TEST_FFMPEG").is_some() => panic!("{e}"),
            Err(e) => return eprintln!("SKIPPED, nothing is tested: {e}"),
        };
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/slides.mp4");
        let input = Input::file(&file, Demuxer::Mov);
        let o = FrameOptions::for_text(Some(100_000));
        let (all, report) = select(&ffmpeg, &input, &o, 100_000, None);
        assert_eq!((all.len(), report.stopped_at_ms), (51, None));
        let room = all[..10].iter().map(|f| f.jpeg.len()).sum();
        let (some, report) = select_within(&ffmpeg, &input, &o, 100_000, None, room);
        assert_eq!(some.len(), 10);
        // Said as any frame left out is.
        assert_eq!(report.stopped_at_ms, Some(all[10].time_ms));
        // And the last one kept does not last past it.
        assert_eq!(some[9].end_ms, all[10].time_ms);
    }

    /// What ffmpeg did not come to is not seen: the last frame it gave is
    /// not said to last to the end.
    #[cfg(unix)]
    #[test]
    fn the_last_frame_before_a_failure_is_an_instant() {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = Ffmpeg::find(None, Default::default()) {
            assert!(std::env::var_os("FDOC_TEST_FFMPEG").is_none(), "{e}");
            return eprintln!("SKIPPED, nothing is tested: {e}");
        }
        let dir = std::env::temp_dir().join(format!("fdoc-fails-midway-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fails = dir.join("ffmpeg");
        std::fs::write(&fails, "#!/bin/sh\nffmpeg \"$@\" && [ $# -lt 9 ]\n").unwrap();
        std::fs::set_permissions(&fails, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ffmpeg = Ffmpeg::find(Some(&fails), Default::default()).unwrap();
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/slides.mp4");
        let input = Input::file(&file, Demuxer::Mov);
        let o = FrameOptions::for_text(Some(100_000));
        let (frames, report) = select(&ffmpeg, &input, &o, 100_000, None);
        std::fs::remove_dir_all(&dir).ok();
        assert!(report.cut_short && report.error.is_some());
        let last = frames.last().unwrap();
        assert_eq!(last.end_ms, last.time_ms);
        assert!(last.time_ms > 90_000);
    }
}
