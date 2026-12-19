//! A video's picture read on this machine: its frames decoded by ffmpeg,
//! read by the run's OCR reader as a document's pictures are, and the texts
//! they show made elements of the timeline
//! (`fluree_doc_media::merge_screen_text`). No frame is sent to a model.
//!
//! Read only where it is asked for (`--on-screen`, `--split=frames`), beside
//! Whisper as beside subtitles: it takes about as long as the hearing, and
//! subtitles are read in milliseconds.

use crate::cli::{ConvertArgs, SplitHow};
use crate::commands::common::TierConfig;
use crate::commands::convert::{heard, read_media, split_options, Recording, Rendered, Source};
use fluree_doc_media::hear::PICTURE_NOT_READ;
use fluree_doc_media::{
    legible, merge_screen_text, time_frame_readings, FrameOptions, Split, MIN_CONFIDENCE,
};
use fluree_doc_model::{budget, Element, Notes, OcrReading, ParseWarning, UnreadImage};
use fluree_doc_read::ImagesRead;
use fluree_doc_vision::{OcrEngine, OcrWord, Pixels, WordReading};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// What reads the text a video shows, where nothing in the run does.
pub(super) const NO_READER: &str =
    "the text a video shows is read by OCR (--mode ocr, its assets named by --models DIR, \
     FDOC_OCR_MODELS or ocr.models in the config) or by a model";

/// Frames one worker reads before it takes more.
const BATCH: usize = 32;

/// Whether this run reads pictures with OCR.
fn with_ocr(cfg: &TierConfig) -> bool {
    cfg.ocr.is_some() || cfg.ocr_words.is_some()
}

/// Whether this run has the text of a video's frames: read with OCR, or given
/// frame by frame with the frames asked for (`--split=frames --tier-results`).
pub(super) fn readable(cfg: &TierConfig, args: &ConvertArgs) -> bool {
    with_ocr(cfg) || args.split == Some(SplitHow::Frames) && cfg.tier_results.is_some()
}

/// `reading`, of a video's frame, with the words that are text shown
/// ([`legible`]).
pub(super) fn legible_words(mut reading: WordReading) -> WordReading {
    // Scores on another scale say nothing here.
    let scored = reading.scores_out_of_range() == 0;
    let sure = |w: &OcrWord| !scored || w.conf.is_none_or(|c| c >= MIN_CONFIDENCE);
    // Told by its line: `at` is a word of `at noon`, alone it is texture.
    let lines = lines(&reading.words);
    let said: Vec<String> = (lines.iter())
        .map(|l| {
            let words = reading.words[l.clone()].iter().filter(|w| sure(w));
            words.map(|w| w.text.as_str()).collect()
        })
        .collect();
    let said: Vec<_> = said.iter().map(|t| (t.as_str(), None)).collect();
    let mut keep =
        (lines.iter().zip(legible(&said))).flat_map(|(l, keep)| l.clone().map(move |_| keep));
    (reading.words).retain(|w| keep.next().unwrap_or(false) && sure(w));
    reading
}

/// The place of `words` in lines, as an engine that reads word by word lists
/// them: a word goes on the line of the one before it where it stands beside
/// it, a space away, on its right or, in Arabic or Hebrew, on its left; or
/// above or below it, of text set sideways. One that reads whole lines gives
/// each a line of its own.
fn lines(words: &[OcrWord]) -> Vec<std::ops::Range<usize>> {
    // The line's own direction first, then across it.
    let next = |a: [f64; 4], b: [f64; 4]| {
        let ([a0, a1, a2, a3], [b0, b1, b2, b3]) = (a, b);
        let height = (a3 - a1).min(b3 - b1);
        // Boxes drawn wide touch or overlap a little.
        let gap = (b0 - a2).max(a0 - b2);
        a3.min(b3) - a1.max(b1) > height / 2.0 && gap > -height / 2.0 && gap < 1.5 * height
    };
    let turned = |[x0, y0, x1, y1]: [f64; 4]| [y0, x0, y1, x1];
    // Set sideways, as the engine says.
    let across = |w: &OcrWord| {
        w.angle
            .is_some_and(|d| (d.rem_euclid(180.0) - 90.0).abs() < 45.0)
    };
    // Or as it looks, where the engine says nothing: a box taller than any
    // word's, the one beside it being no wider than a letter or two.
    let upright = |a: &OcrWord, b: &OcrWord| {
        let tall = |w: &OcrWord, times: f64| {
            let [x0, y0, x1, y1] = w.bbox;
            w.angle.is_none() && y1 - y0 > times * (x1 - x0)
        };
        let several = |w: &OcrWord| w.text.chars().count() > 1;
        tall(a, 0.8) && tall(b, 0.8) && (tall(a, 1.5) && several(a) || tall(b, 1.5) && several(b))
    };
    // `it is` is taller than wide too: side by side is tried first.
    let beside = |a: &OcrWord, b: &OcrWord| {
        let down = || next(turned(a.bbox), turned(b.bbox));
        match across(a) && across(b) {
            true => down(),
            false => next(a.bbox, b.bbox) || upright(a, b) && down(),
        }
    };
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for i in 0..words.len() {
        match out.last_mut() {
            Some(l) if beside(&words[i - 1], &words[i]) => l.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// An OCR engine as it reads a video's frame ([`legible_words`]).
pub(super) struct Legible<'a> {
    engine: &'a dyn OcrEngine,
    blank: AtomicBool,
}

impl<'a> Legible<'a> {
    pub fn new(engine: &'a dyn OcrEngine) -> Self {
        Legible {
            engine,
            blank: AtomicBool::new(false),
        }
    }

    /// Whether the engine read the frame and found no word in it, sure or
    /// not.
    pub fn blank(&self) -> bool {
        self.blank.load(Ordering::Relaxed)
    }
}

impl OcrEngine for Legible<'_> {
    fn name(&self) -> &str {
        self.engine.name()
    }

    fn read(&self, image: &Pixels) -> Result<WordReading, String> {
        let reading = self.engine.read(image)?;
        let blank = reading.words_with_text() == 0;
        self.blank.store(blank, Ordering::Relaxed);
        Ok(legible_words(reading))
    }

    fn most_memory(&self) -> u64 {
        self.engine.most_memory()
    }
}

/// The picture of the video `r` read on this machine, beside `said`, its
/// speech as subtitles or Whisper gave it. A picture that cannot be decoded
/// leaves the speech, and says so; with no speech, it is the error.
pub(super) fn read(
    r: &Recording<'_>,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    said: Option<&fluree_doc_media::Reading>,
    quiet: bool,
) -> Result<Rendered, String> {
    let stem = src.stem;
    let frames = match with_ocr(cfg) {
        true => FrameOptions::for_text(r.probe.duration_ms),
        false => FrameOptions::default(),
    };
    let request = fluree_doc_media::Options::default().with_speech(false);
    let options = split_options(r, args, request).with_frames(frames);
    let ffmpeg = cfg.config.media.ffmpeg();
    let decoder = fluree_doc_media::Decoder {
        ffmpeg: ffmpeg.as_ref(),
        path: r.file,
    };
    let split = fluree_doc_media::split_with(r.data, &options, &decoder)
        .map_err(|e| e.to_string())
        .and_then(|s| match &s.frames_left_out {
            Some(why) => Err(why.clone()),
            None => Ok(s),
        });
    let mut said = said.cloned();
    let split = match (split, &mut said) {
        (Ok(s), _) => s,
        (Err(e), None) => return Err(format!("its picture is not read: {e}")),
        (Err(e), Some(said)) => {
            if !quiet {
                eprintln!("warning: {stem}: its picture is not read ({e}); its speech is kept");
            }
            said.notes.warnings.retain(|w| w.kind != PICTURE_NOT_READ);
            said.notes.warnings.push(not_read());
            return Ok(heard(
                Vec::new(),
                Notes::default(),
                Some(said),
                src,
                args,
                quiet,
            ));
        }
    };
    let shown = split.place(&[], &[], None).map_err(|e| e.to_string())?;
    let (mut elements, mut notes) = (shown.elements, shown.notes);
    let figures = args.split == Some(SplitHow::Frames);
    let Unread { unread, unsure } =
        read_frames(stem, &split, &mut elements, &mut notes, cfg, figures);
    if !quiet {
        if unread < split.frames.len() {
            eprintln!(
                "note: {stem}: {} frame(s) of its picture looked at ({}), and read on this machine",
                split.frames.len() - unread,
                split.frame_report.decoder.as_deref().unwrap_or("ffmpeg"),
            );
        }
        super::convert::frame_notes(stem, &split, r.cut_short);
        if unread > 0 {
            let hint = match readable(cfg, args) {
                true => String::new(),
                false => format!(": {NO_READER}"),
            };
            eprintln!("note: {stem}: {unread} frame(s) were not read{hint}");
        }
        if unsure > 0 {
            eprintln!("note: {stem}: {unsure} frame(s) hold text read too unsurely to keep");
        }
    }
    if unread + unsure < split.frames.len() {
        if let Some(said) = &mut said {
            said.notes.warnings.retain(|w| w.kind != PICTURE_NOT_READ);
        }
    } else if !said.iter().any(|s| s.notes.warnings.contains(&not_read())) {
        notes.warnings.push(not_read());
    }
    Ok(heard(elements, notes, said.as_ref(), src, args, quiet))
}

/// The note that the text a video's picture shows is not read.
pub(super) fn not_read() -> ParseWarning {
    ParseWarning {
        page: 0,
        kind: PICTURE_NOT_READ.into(),
        count: 1,
    }
}

/// How many frames nothing read, and how many OCR saw text in and read too
/// unsurely to keep any.
struct Unread {
    unread: usize,
    unsure: usize,
}

/// The frames of `split`, whose figures `elements` are, read by OCR, as many
/// at once as the engine reads, and what they show placed in `elements`;
/// with the frames' figures where asked.
fn read_frames(
    stem: &str,
    split: &Split,
    elements: &mut Vec<Element>,
    notes: &mut Notes,
    cfg: &TierConfig,
    figures: bool,
) -> Unread {
    let cfg = TierConfig {
        frames: true,
        escalate: false,
        ..cfg.clone()
    };
    let media = split.media();
    let batches: Vec<_> = media.chunks(BATCH).enumerate().collect();
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let workers = match cfg.ocr {
        Some(_) => cores.min(4).min(batches.len()).max(1),
        None => 1,
    };
    // What one document may take, shared between them.
    let memory = budget::limits().memory / workers as u64;
    let done: Mutex<Vec<(usize, ImagesRead)>> = Mutex::default();
    super::ocr::in_workers(workers, &batches, |(n, batch)| {
        let read = budget::within(memory, || {
            read_media(
                stem,
                batch.to_vec(),
                &|part| {
                    split
                        .frame_bytes(part)
                        .ok_or_else(|| format!("{part}: no such frame"))
                },
                &mut budget::Budget::default(),
                &cfg,
                true,
            )
        });
        done.lock().expect("no reader panicked").push((*n, read));
    });
    let mut done = done.into_inner().expect("no reader panicked");
    done.sort_by_key(|(n, _)| *n);
    let mut all = ImagesRead::default();
    for (_, mut batch) in done {
        all.read.append(&mut batch.read);
        all.unread.append(&mut batch.unread);
        all.ocr.append(&mut batch.ocr);
    }
    fluree_doc_image::place_after_figures(elements, all.read);
    time_frame_readings(elements);
    *elements = merge_screen_text(std::mem::take(elements), &split.frames, figures);
    notes.ocr.extend(one_reading(&all.ocr));
    // A frame whose reading is noise was read, and holds no text.
    all.unread.retain(|u| u.reason != "NotTexty");
    let seen: std::collections::HashSet<&str> = (all.ocr.iter())
        .filter(|r| r.set_aside.is_none())
        .filter_map(|r| r.image.as_deref())
        .collect();
    let of = |u: &&UnreadImage| seen.contains(u.image.as_str());
    let unsure = all.unread.iter().filter(of).count();
    let unread = all.unread.len() - unsure;
    let kept: std::collections::HashSet<&str> = elements
        .iter()
        .filter_map(|e| e.figure.as_deref())
        .collect();
    all.unread.retain(|u| kept.contains(u.figure.as_str()));
    notes.unread_images = all.unread;
    Unread { unread, unsure }
}

/// The readings of a video's frames as one, under the name `frames`: there
/// may be a thousand.
fn one_reading(frames: &[OcrReading]) -> Option<OcrReading> {
    let taken: Vec<&OcrReading> = frames.iter().filter(|r| r.set_aside.is_none()).collect();
    let first = taken.first()?;
    let words: usize = taken.iter().map(|r| r.words).sum();
    let scored = |r: &&&OcrReading| r.mean_confidence.is_some();
    let of: usize = taken.iter().filter(scored).map(|r| r.words).sum();
    let sum: f64 = (taken.iter())
        .filter_map(|r| Some(r.mean_confidence? * r.words as f64))
        .sum();
    Some(OcrReading {
        page: None,
        image: Some("frames".into()),
        words,
        mean_confidence: (of > 0).then(|| (sum / of as f64 * 1e4).round() / 1e4),
        min_confidence: taken
            .iter()
            .filter_map(|r| r.min_confidence)
            .reduce(f64::min),
        ..(*first).clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[(&str, f64)]) -> WordReading {
        let words: Vec<_> = (words.iter())
            .map(|(t, c)| serde_json::json!({"text": t, "box": [0, 0, 10, 10], "conf": c}))
            .collect();
        let json = serde_json::json!({"coords": "px", "width": 100, "height": 100, "words": words});
        WordReading::from_json(&json.to_string()).unwrap()
    }

    #[test]
    fn a_frame_s_words_are_the_ones_read_surely() {
        let texts = |r: WordReading| -> Vec<String> {
            let kept = legible_words(r).words;
            kept.into_iter().map(|w| w.text).collect()
        };
        assert_eq!(
            texts(words(&[("Agenda", 0.97), ("Cxadg", 0.4)])),
            ["Agenda"]
        );
        // Scored out of a hundred: no word is judged by its score.
        assert_eq!(texts(words(&[("Agenda", 97.0), ("Cxadg", 0.4)])).len(), 2);
    }

    #[test]
    fn a_short_word_of_a_line_read_word_by_word_is_kept() {
        let at = |t: &str, x: u32, y: u32, conf: f64| serde_json::json!({"text": t, "box": [x, y, x + 10 * t.len() as u32, y + 16], "conf": conf});
        let read = |words: &[serde_json::Value]| -> Vec<String> {
            let json = serde_json::json!({"width": 640, "height": 360, "words": words});
            let read = WordReading::from_json(&json.to_string()).unwrap();
            let kept = legible_words(read).words;
            kept.into_iter().map(|w| w.text).collect()
        };
        let line = [
            at("He", 20, 40, 0.97),
            at("is", 46, 40, 0.96),
            at("at", 72, 40, 0.95),
            at("my", 98, 40, 0.96),
            at("house", 124, 40, 0.98),
        ];
        assert_eq!(read(&line), ["He", "is", "at", "my", "house"]);
        // Not one across the picture, nor one above.
        let far = [
            &line[..],
            &[at("xj", 400, 40, 0.95), at("vv", 420, 90, 0.95)],
        ]
        .concat();
        assert_eq!(read(&far).len(), 5);
        // A word read unsurely is dropped from its line.
        let unsure = [&line[..4], &[at("hovse", 124, 40, 0.5)]].concat();
        assert_eq!(read(&unsure), ["He", "is", "at", "my"]);
    }

    #[test]
    fn a_line_is_one_whatever_its_direction_and_its_boxes_margins() {
        let kept = |words: &[(&str, [u32; 4])], angle: Option<f64>| -> Vec<String> {
            let words: Vec<_> = (words.iter())
                .map(
                    |(t, b)| serde_json::json!({"text": t, "box": b, "conf": 0.97, "angle": angle}),
                )
                .collect();
            let json = serde_json::json!({"width": 640, "height": 360, "words": words});
            let read = WordReading::from_json(&json.to_string()).unwrap();
            let kept = legible_words(read).words;
            kept.into_iter().map(|w| w.text).collect()
        };
        // Right to left, listed as it is read.
        let hebrew = [
            ("זה", [200, 40, 220, 56]),
            ("לא", [174, 40, 194, 56]),
            ("כל", [148, 40, 168, 56]),
        ];
        assert_eq!(kept(&hebrew, None).len(), 3);
        // Boxes a pixel over each other, and a space wider than the line is high.
        let touching = [
            ("He", [20, 40, 41, 56]),
            ("is", [40, 40, 60, 56]),
            ("in", [59, 40, 80, 56]),
        ];
        assert_eq!(kept(&touching, None).len(), 3);
        let wide = [("He", [20, 40, 40, 56]), ("is", [58, 40, 78, 56])];
        assert_eq!(kept(&wide, None).len(), 2);
        // Set sideways, read upward, as told and as its boxes show.
        let up = [
            ("Go", [20, 200, 36, 220]),
            ("up", [20, 176, 36, 196]),
            ("now", [20, 142, 36, 172]),
        ];
        assert_eq!(kept(&up[..2], Some(90.0)).len(), 2);
        assert_eq!(kept(&up, None).len(), 3);
        // Narrow letters side by side are not.
        let narrow = [("it", [20, 40, 29, 56]), ("is", [34, 40, 44, 56])];
        assert_eq!(kept(&narrow, None).len(), 2);
        // Nor are two columns a line, three heights apart.
        let columns = [("xj", [20, 40, 40, 56]), ("vv", [88, 40, 108, 56])];
        assert!(kept(&columns, None).is_empty());
        // Two short words one above the other are two lines.
        let above = [("xj", [20, 40, 40, 56]), ("vv", [20, 60, 40, 76])];
        assert!(kept(&above, None).is_empty());
        // Nor is one box read twice a line.
        let twice = [("xj", [20, 40, 40, 56]), ("vv", [20, 40, 40, 56])];
        assert!(kept(&twice, None).is_empty());
    }

    #[test]
    fn the_readings_of_frames_are_counted_as_one() {
        let of = |words, mean: Option<f64>, set_aside: Option<&str>| OcrReading {
            page: None,
            image: Some("m1".into()),
            crop: "full".into(),
            engine: Some("e".into()),
            words,
            mean_confidence: mean,
            min_confidence: mean.map(|m| m - 0.1),
            set_aside: set_aside.map(Into::into),
        };
        let got = one_reading(&[
            of(1, Some(0.9), None),
            of(3, Some(1.0), None),
            of(0, None, None),
            of(9, Some(0.2), Some("noise")),
        ])
        .unwrap();
        assert_eq!((got.words, got.mean_confidence), (4, Some(0.975)));
        assert_eq!(got.min_confidence, Some(0.8));
        assert_eq!(got.image.as_deref(), Some("frames"));
        assert_eq!(one_reading(&[]), None);
    }
}
