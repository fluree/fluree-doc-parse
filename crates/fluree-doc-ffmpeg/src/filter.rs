//! The frames worth keeping of a video, chosen and scaled by ffmpeg's own
//! filters, so that only those come out of it.

use crate::run::{self, Running};
use crate::{Error, Ffmpeg, Input};
use std::ffi::OsString;

/// Which frames of a video are kept.
///
/// The first is. After it, a frame is kept when the picture has changed
/// since the last one kept (some frame between scored `threshold` or more
/// against the one before it) and `min_gap_ms` have passed: a change that
/// comes sooner is kept when they have, not lost. A picture that does not
/// change is kept again every `max_gap_ms`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameOptions {
    /// The score of ffmpeg's `scene` a change is told by, from 0 to 1: the
    /// mean difference of two frames' luma, less what the frames before
    /// differed by.
    pub threshold: f64,
    /// The least time between two frames kept, in milliseconds.
    pub min_gap_ms: u64,
    /// The most time between two frames kept, in milliseconds.
    pub max_gap_ms: u64,
    /// The most frames kept.
    pub max_frames: usize,
    /// The longest side of a frame given, in pixels; a smaller one keeps
    /// its size.
    pub max_side: u32,
}

/// A frame kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// When it is shown, in milliseconds from the recording's start.
    pub time_ms: u64,
    /// Its score against the frame before it.
    pub score: f64,
    /// Its width, its pixels made square.
    pub width: u32,
    /// Its height.
    pub height: u32,
    /// Its pixels: red, green and blue, eight bits each.
    pub rgb: Vec<u8>,
    /// The errors ffmpeg reported before it gave this frame.
    pub errors: u64,
}

/// How a run over a video's frames ended. The frames given before an error
/// are good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameRun {
    /// More were to keep than [`FrameOptions::max_frames`]: when the first
    /// left out is shown, in milliseconds.
    pub stopped_ms: Option<u64>,
    /// What ended it early.
    pub error: Option<Error>,
    /// The errors ffmpeg reported (damage it read past), and the last.
    pub damage: (u64, Option<String>),
}

/// The most pixels a frame may have, checked by the decoder before it makes
/// room for one: 8K and a margin.
const MAX_PIXELS: &str = "36000000";

pub(crate) fn frames(
    ffmpeg: &Ffmpeg,
    input: &Input<'_>,
    options: &FrameOptions,
    each: &mut dyn FnMut(Picture),
) -> FrameRun {
    let mut out = FrameRun {
        stopped_ms: None,
        error: None,
        damage: (0, None),
    };
    if options.max_frames == 0 {
        return out;
    }
    let mut run = match args(ffmpeg, input, options)
        .and_then(|args| Running::start(&ffmpeg.path, &args, ffmpeg.limits))
    {
        Ok(run) => run,
        Err(e) => {
            out.error = Some(e);
            return out;
        }
    };
    out.error = read(&mut run, options, each, &mut out.stopped_ms).err();
    out.damage = run.errors();
    out
}

fn args(ffmpeg: &Ffmpeg, input: &Input<'_>, o: &FrameOptions) -> Result<Vec<OsString>, Error> {
    let mut args = run::options(ffmpeg);
    args.extend(["-max_pixels", MAX_PIXELS].map(OsString::from));
    args.extend(input.args()?);
    let most = (o.max_frames + 1).to_string();
    args.extend(
        [
            // `V`: a video track, not a cover picture.
            "-map",
            "0:V:0",
            "-an",
            "-sn",
            "-dn",
            "-filter_threads",
            "1",
            "-vf",
            &filter(o),
            "-fps_mode",
            "passthrough",
            // One more than is kept: whether there was one.
            "-frames:v",
            &most,
            "-c:v",
            "ppm",
            "-f",
            "image2pipe",
            "pipe:1",
        ]
        .map(OsString::from),
    );
    args.extend(crate::run::clock(ffmpeg, input)?);
    Ok(args)
}

/// Scaled first, its pixels made square, so that the score is the same
/// whatever the size; then chosen. `ld(0)` is 1 from a change to the next
/// frame kept.
fn filter(o: &FrameOptions) -> String {
    let side = o.max_side.max(2);
    let fit = format!("min(1,{side}/max(iw*sar,ih))");
    let (t, min, max) = (o.threshold, seconds(o.min_gap_ms), seconds(o.max_gap_ms));
    format!(
        "scale=w='max(2,trunc({fit}*iw*sar/2)*2)':h='max(2,trunc({fit}*ih/2)*2)',\
         format=yuv420p,\
         select='if(isnan(prev_selected_t),1,\
         st(0,gt(ld(0)+gte(scene,{t}),0));\
         if(gte(t-prev_selected_t,{max})+ld(0)*gte(t-prev_selected_t,{min}),st(0,0)+1,0))',\
         metadata=print:key=lavfi.scene_score:file='pipe\\:2':direct=1"
    )
}

/// A gap, a half millisecond under: a time is a fraction, and a frame at
/// the gap itself is past it.
fn seconds(ms: u64) -> f64 {
    ms as f64 / 1000.0 - 0.0005
}

fn read(
    run: &mut Running,
    o: &FrameOptions,
    each: &mut dyn FnMut(Picture),
    stopped_ms: &mut Option<u64>,
) -> Result<(), Error> {
    let mut kept = 0;
    let mut last: Option<u64> = None;
    while let Some((width, height)) = header(run, o.max_side)? {
        let mut rgb = vec![0; width as usize * height as usize * 3];
        if !run.fill(&mut rgb)? {
            break;
        }
        let Some((time, score, errors)) = run.frame_time() else {
            return Err(Error::Failed("a frame came without its time".into()));
        };
        let time_ms = (time.max(0.0) * 1000.0).round() as u64;
        // A video whose frames change size starts its filters again, and
        // the first frame after is kept: not if it comes too soon.
        if last.is_some_and(|l| time_ms < l.saturating_add(o.min_gap_ms.max(1))) {
            continue;
        }
        if kept == o.max_frames {
            *stopped_ms = Some(time_ms);
            return Ok(());
        }
        last = Some(time_ms);
        kept += 1;
        each(Picture {
            time_ms,
            score,
            width,
            height,
            rgb,
            errors,
        });
    }
    run.finish()
}

/// The size a PPM picture states: `P6`, width, height, 255, each ended by
/// one blank; `None` at the end of them.
fn header(run: &mut Running, max_side: u32) -> Result<Option<(u32, u32)>, Error> {
    let unread = || Error::Failed("what it gave is not a picture".into());
    let mut words = [0u32; 4];
    for (i, word) in words.iter_mut().enumerate() {
        let mut text = String::new();
        loop {
            let mut byte = [0];
            if !run.fill(&mut byte)? {
                return if i == 0 && text.is_empty() {
                    Ok(None)
                } else {
                    Err(unread())
                };
            }
            if byte[0].is_ascii_whitespace() {
                break;
            }
            text.push(byte[0] as char);
            if text.len() > 10 {
                return Err(unread());
            }
        }
        *word = match i {
            0 if text == "P6" => 6,
            0 => return Err(unread()),
            _ => text.parse().map_err(|_| unread())?,
        };
    }
    let [_, width, height, depth] = words;
    let sides = 1..=max_side.max(2);
    if depth != 255 || !sides.contains(&width) || !sides.contains(&height) {
        return Err(unread());
    }
    Ok(Some((width, height)))
}
