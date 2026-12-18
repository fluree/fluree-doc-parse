//! The text a video shows, read in its frames: what an OCR engine reads in
//! one frame after another made into texts each shown once, over the time
//! it was seen.
//!
//! A frame is read as any picture is, by a reader that knows nothing of the
//! frames around it. Three things follow, and are put right here:
//!
//! - a film's texture reads as words. [`legible`] tells which words of a
//!   frame are text, by the engine's confidence and their length, and a short
//!   text read in one frame alone and not in those beside it is dropped;
//! - a caption shown for five seconds is read five times, not twice alike
//!   (`Sky NEWS`, `SkyNEWS`), in pieces while it fades. [`merge`] makes it
//!   one element, its text the reading seen most, from the first frame that
//!   shows it to the last;
//! - a channel's logo is missed here and there, and would come back each
//!   time it is read again. It is one element too.
//!
//! The thresholds were measured on two films (`docs/design/ffmpeg.md`).

use crate::split::{frame_figure, Frame, FrameOptions, Kept};
use crate::subtitles::with_turns;
use fluree_doc_model::{Element, TimeSpan};
use std::collections::HashMap;

/// The least confidence of a word (or a line) taken in a video's frame: 0.9.
///
/// Read a frame a second, 744 of the 768 lines at 0.9 or more in a 12-minute
/// documentary and a minute of news were read again within three seconds, as
/// text is and texture is not; of the 132 under 0.8, 40 were.
pub const MIN_CONFIDENCE: f64 = 0.9;

/// The longest a text may go unread between two frames that show it and
/// still be one showing, in milliseconds: an engine misses a frame now and
/// then, as the picture behind the text moves. Four seconds are one frame of
/// those a still picture has ([`FrameOptions::for_text`]), three of one that
/// changes, and none of the frames kept for what they picture, five seconds
/// apart or more: there, one without the text shows it gone.
const MISSED_MS: u64 = 4_000;

/// The least letters of a text read in a single frame, where the frames
/// beside it are near enough to have shown it too ([`MISSED_MS`]).
const ALONE_LETTERS: usize = 6;

/// A text that comes back this many times, and is in this share of the
/// frames, is a mark laid over the video: one element.
const MARK_SHOWINGS: usize = 3;
const MARK_SHARE: f64 = 0.25;

/// The readings of one text kept to choose among.
const MAX_VARIANTS: usize = 16;

/// The character comparisons one video's texts may take, some seconds of
/// them: past it, only a text read the same again is taken for the same.
const MAX_WORK: u64 = 4_000_000_000;

/// What `e` says, to be compared: its text, or its table's cells.
fn said(e: &Element) -> String {
    match &e.cells {
        Some(rows) => rows.concat().join(" "),
        None => e.text.clone(),
    }
}

/// How much of a word `c` is: a Chinese, Japanese or Korean character says
/// about what two letters do.
fn weight(c: char) -> usize {
    let wide = matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}'
        | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}');
    1 + usize::from(wide)
}

/// Which of the words (or lines) read in one frame, each with the engine's
/// confidence, are taken for text shown: those read at [`MIN_CONFIDENCE`] or
/// more (or with no confidence given) and of more than two letters or
/// figures. Shorter ones, which a film's texture reads as, are taken only
/// where as many longer ones are: a table's figures, not a lone `X`.
pub fn legible(words: &[(&str, Option<f64>)]) -> Vec<bool> {
    let sure = |c: Option<f64>| c.is_none_or(|c| c >= MIN_CONFIDENCE);
    let size = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).map(weight).sum();
    let sizes: Vec<usize> = words.iter().map(|(t, _)| size(t)).collect();
    let count = |short: bool| {
        (words.iter().zip(&sizes))
            .filter(|((_, c), &n)| sure(*c) && n > 0 && (n <= 2) == short)
            .count()
    };
    let shorts = count(true) <= count(false);
    (words.iter().zip(&sizes))
        .map(|((_, c), &n)| sure(*c) && (n > 2 || (shorts && n > 0)))
        .collect()
}

/// A text as it is compared: its letters and figures in lower case, its
/// words, and its numbers.
struct Key {
    chars: Vec<char>,
    words: Vec<String>,
    numbers: Vec<String>,
}

impl Key {
    fn of(text: &str) -> Key {
        let lower = text.to_lowercase();
        let words: Vec<String> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect();
        // `I998` and `2O00` are 1998 and 2000 misread.
        let numbers = (words.iter())
            .filter(|w| w.chars().any(|c| c.is_ascii_digit()))
            .flat_map(|w| {
                let w: String = w
                    .chars()
                    .map(|c| match c {
                        'o' => '0',
                        'i' | 'l' => '1',
                        c => c,
                    })
                    .collect();
                w.split(|c: char| !c.is_ascii_digit())
                    .filter(|n| !n.is_empty())
                    .map(String::from)
                    .collect::<Vec<_>>()
            })
            .collect();
        Key {
            chars: words.iter().flat_map(|w| w.chars()).collect(),
            words,
            numbers,
        }
    }

    fn size(&self) -> usize {
        self.chars.iter().copied().map(weight).sum()
    }

    fn letters(&self) -> usize {
        let letters = self.chars.iter().filter(|c| c.is_alphabetic());
        letters.copied().map(weight).sum()
    }
}

/// Whether one of `a` and `b` is the other, or a piece of it, as an engine
/// may read it: a character in five changed at most, its numbers the same
/// (`Step 1` is not `Step 2`). A text of under five letters is to be a word
/// of the other, as it is. `work` is what comparing may still take.
fn alike(a: &Key, b: &Key, work: &mut u64) -> bool {
    if a.chars == b.chars {
        return true;
    }
    let (short, long) = if a.chars.len() <= b.chars.len() {
        (a, b)
    } else {
        (b, a)
    };
    let mut numbers = long.numbers.clone();
    let same_numbers = short.numbers.iter().all(|n| {
        let at = numbers.iter().position(|m| m == n);
        at.map(|i| numbers.swap_remove(i)).is_some()
    });
    if short.chars.is_empty() || !same_numbers {
        return false;
    }
    if short.size() < 5 {
        let n = short.words.len();
        return long.words.windows(n).any(|w| w == short.words);
    }
    let cost = short.chars.len() as u64 * long.chars.len() as u64;
    if cost > *work {
        return false;
    }
    *work -= cost;
    within(&short.chars, &long.chars) * 5 <= short.chars.len()
}

/// The least edits that make `short` a stretch of `long`.
fn within(short: &[char], long: &[char]) -> usize {
    let mut above = vec![0; long.len() + 1];
    let mut row = above.clone();
    for (i, s) in short.iter().enumerate() {
        row[0] = i + 1;
        for (j, l) in long.iter().enumerate() {
            let changed = above[j] + usize::from(s != l);
            row[j + 1] = changed.min(above[j + 1] + 1).min(row[j] + 1);
        }
        std::mem::swap(&mut above, &mut row);
    }
    above.into_iter().min().unwrap_or(0)
}

/// One way a text was read, and in how many frames.
struct Variant {
    key: Key,
    element: Element,
    seen: usize,
}

/// A text shown, as it is followed from frame to frame.
struct Showing {
    variants: Vec<Variant>,
    /// The frames it was first and last read in, and how many it was.
    first: usize,
    last: usize,
    frames: usize,
}

impl Showing {
    fn new(key: Key, element: Element, frame: usize) -> Showing {
        Showing {
            variants: vec![Variant {
                key,
                element,
                seen: 1,
            }],
            first: frame,
            last: frame,
            frames: 1,
        }
    }

    /// The reading taken: the one seen in the most frames, a longer one
    /// counting for more, as a text fading in is read in pieces.
    fn best(&self) -> &Variant {
        let score = |v: &&Variant| v.seen * v.key.chars.len();
        self.variants
            .iter()
            .max_by_key(score)
            .expect("read at least once")
    }

    fn add(&mut self, v: Variant) {
        let same = |w: &Variant| w.key.chars == v.key.chars;
        match self.variants.iter().position(same) {
            Some(i) => {
                let w = &mut self.variants[i];
                w.seen += v.seen;
                // The same letters, a space dropped in one: `SkyNEWS`.
                if v.key.words.len() > w.key.words.len() {
                    (w.key, w.element) = (v.key, v.element);
                }
            }
            None if self.variants.len() < MAX_VARIANTS => self.variants.push(v),
            None => {}
        }
    }

    fn join(&mut self, other: Showing) {
        self.first = self.first.min(other.first);
        self.frames = if other.first > self.last || self.first > other.last {
            self.frames + other.frames
        } else {
            self.frames.max(other.frames)
        };
        self.last = self.last.max(other.last);
        other.variants.into_iter().for_each(|v| self.add(v));
    }
}

/// The texts read in `frames`, each with its elements, as they were shown:
/// each once, in the order they appeared.
fn showings(read: Vec<(usize, Vec<Element>)>, frames: &[Frame]) -> Vec<Showing> {
    let mut work = MAX_WORK;
    let time = |i: usize| frames[i].time_ms;
    let mut open: Vec<Showing> = Vec::new();
    let mut done: Vec<Showing> = Vec::new();
    for (k, elements) in read {
        // Not in the frame before, and for longer than a reading missed.
        let gone = |s: &Showing| k - s.last > 1 && time(k) - time(s.last) > MISSED_MS;
        let (closed, still): (Vec<_>, Vec<_>) = open.into_iter().partition(gone);
        done.extend(closed);
        open = still;
        for element in elements {
            let key = Key::of(&said(&element));
            if key.chars.is_empty() {
                continue;
            }
            let exact = open.iter().position(|s| s.best().key.chars == key.chars);
            let at = exact.or_else(|| {
                (open.iter()).position(|s| {
                    alike(&s.best().key, &key, &mut work)
                        || (s.variants.last()).is_some_and(|v| alike(&v.key, &key, &mut work))
                })
            });
            let Some(at) = at else {
                open.push(Showing::new(key, element, k));
                continue;
            };
            // The whole of what was read in pieces takes them all in.
            let mut i = at + 1;
            while i < open.len() {
                let piece = &open[i].best().key;
                if piece.chars.len() < key.chars.len() && alike(piece, &key, &mut work) {
                    let piece = open.remove(i);
                    open[at].join(piece);
                } else {
                    i += 1;
                }
            }
            let s = &mut open[at];
            s.frames += usize::from(s.last != k);
            s.last = k;
            s.add(Variant {
                key,
                element,
                seen: 1,
            });
        }
    }
    done.extend(open);
    // Read once, where a frame beside it would have shown it too.
    done.retain(|s| {
        let near = |i: usize| {
            frames
                .get(i)
                .is_some_and(|f| f.time_ms.abs_diff(time(s.first)) <= MISSED_MS)
        };
        s.frames > 1
            || s.best().key.letters() >= ALONE_LETTERS
            || !(near(s.first + 1) || s.first.checked_sub(1).is_some_and(near))
    });
    done.sort_by_key(|s| s.first);
    marks(done, frames.len(), &mut work)
}

/// `shown`, a mark laid over the video one showing of it.
fn marks(shown: Vec<Showing>, frames: usize, work: &mut u64) -> Vec<Showing> {
    // The texts told apart, each with its showings.
    let mut texts: Vec<Vec<usize>> = Vec::new();
    let mut by_chars: HashMap<&[char], usize> = HashMap::new();
    for (i, s) in shown.iter().enumerate() {
        let key = &s.best().key;
        let at = by_chars
            .get(key.chars.as_slice())
            .copied()
            .or_else(|| (texts.iter()).position(|t| alike(&shown[t[0]].best().key, key, work)));
        match at {
            Some(t) => texts[t].push(i),
            None => {
                by_chars.insert(&key.chars, texts.len());
                texts.push(vec![i]);
            }
        }
    }
    let mut into: Vec<usize> = (0..shown.len()).collect();
    for t in texts {
        let seen: usize = t.iter().map(|&i| shown[i].frames).sum();
        if t.len() >= MARK_SHOWINGS && seen as f64 >= MARK_SHARE * frames as f64 {
            t.iter().for_each(|&i| into[i] = t[0]);
        }
    }
    let mut out: Vec<Option<Showing>> = Vec::with_capacity(shown.len());
    for (s, into) in shown.into_iter().zip(into) {
        if into == out.len() {
            out.push(Some(s));
        } else {
            if let Some(first) = &mut out[into] {
                first.join(s);
            }
            out.push(None);
        }
    }
    out.into_iter().flatten().collect()
}

/// Which of `frames` stand for the video's pictures: those
/// [`FrameOptions::default`] would have kept, of the more that are looked at
/// for their text. All of them, where they were kept so.
fn stills(frames: &[Frame]) -> Vec<bool> {
    let o = FrameOptions::default();
    let mut last: Option<u64> = None;
    let mut changed = false;
    (frames.iter())
        .map(|f| {
            changed |= f.kept != Kept::Floor;
            // A millisecond for the rounding of both times.
            let since = last.map_or(u64::MAX, |l| f.time_ms - l + 1);
            let still = (changed && since >= o.min_gap_ms) || since >= o.max_gap_ms;
            if still {
                (last, changed) = (Some(f.time_ms), false);
            }
            still
        })
        .collect()
}

/// `elements`, a recording read by its `frames`, what each shows after its
/// figure and at its time ([`crate::time_frame_readings`]), with each text
/// shown made one element.
///
/// A text runs from the first frame that shows it to the last: a later frame
/// shows it gone, so it is not said to last until then. One the last frame
/// shows runs to that frame's end. `figures`: the frames' own figures are
/// kept, at the changes of picture ([`stills`]), each before the texts that
/// appear in it; else only what they show is, as a model's reading of a
/// video has it.
pub fn merge_screen_text(elements: Vec<Element>, frames: &[Frame], figures: bool) -> Vec<Element> {
    let nth: HashMap<String, usize> = (0..frames.len())
        .map(|i| (frame_figure(i + 1), i))
        .collect();
    let stills = stills(frames);
    let mut read: Vec<(usize, Vec<Element>)> = Vec::new();
    let mut placed: Vec<(u64, u8, Element)> = Vec::new();
    let mut turns = Vec::new();
    let mut frame = None;
    for e in elements {
        let start = e.time_span().map_or(0, |t| t.start_ms);
        if let Some(&i) = e.figure.as_ref().and_then(|f| nth.get(f)) {
            frame = Some(i);
            read.push((i, Vec::new()));
            if figures && stills[i] {
                placed.push((start, 0, e));
            }
        } else if e.turn.is_some() {
            frame = None;
            turns.push(e);
        } else if let (true, Some(_), Some((_, texts))) = (e.on_screen, frame, read.last_mut()) {
            texts.push(e);
        } else {
            placed.push((start, 1, e));
        }
    }
    for s in showings(read, frames) {
        let start = frames[s.first].time_ms;
        let end = if s.last + 1 == frames.len() {
            frames[s.last].end_ms
        } else {
            frames[s.last].time_ms
        };
        let e = Element {
            time: Some(TimeSpan::new(start, end)),
            // Of the elements of its own frame, not all of which are kept.
            continues: None,
            resumes: None,
            ..s.best().element.clone()
        };
        placed.push((start, 2, e));
    }
    placed.sort_by_key(|(start, rank, _)| (*start, *rank));
    with_turns(placed.into_iter().map(|(.., e)| e).collect(), turns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluree_doc_model::Turn;

    /// Frames a second apart, the last standing for a second.
    fn frames(n: usize, gap_ms: u64) -> Vec<Frame> {
        (0..n as u64)
            .map(|i| Frame {
                time_ms: i * gap_ms,
                end_ms: (i + 1) * gap_ms,
                width: 1,
                height: 1,
                jpeg: Vec::new(),
                kept: Kept::Cut,
            })
            .collect()
    }

    /// What each frame shows, as the picture loop places it.
    fn placed(shown: &[&[&str]], frames: &[Frame]) -> Vec<Element> {
        let mut out = Vec::new();
        for (i, texts) in shown.iter().enumerate() {
            let time = Some(TimeSpan::new(frames[i].time_ms, frames[i].end_ms));
            out.push(Element {
                figure: Some(frame_figure(i + 1)),
                time,
                ..Element::new("doco:Figure", "", "rust", "frame")
            });
            out.extend(texts.iter().map(|t| Element {
                time,
                on_screen: true,
                ..Element::new("doco:Paragraph", *t, "ocr", "ocr")
            }));
        }
        out
    }

    fn texts_every(gap_ms: u64, shown: &[&[&str]]) -> Vec<(String, u64, u64)> {
        let f = frames(shown.len(), gap_ms);
        merge_screen_text(placed(shown, &f), &f, false)
            .into_iter()
            .map(|e| {
                assert!(e.on_screen && e.figure.is_none());
                let t = e.time.unwrap();
                (e.text, t.start_ms, t.end_ms)
            })
            .collect()
    }

    fn texts(shown: &[&[&str]]) -> Vec<(String, u64, u64)> {
        texts_every(1000, shown)
    }

    fn one(text: &str, start: u64, end: u64) -> (String, u64, u64) {
        (text.into(), start, end)
    }

    #[test]
    fn words_read_unsurely_or_of_a_stroke_or_two_are_no_text() {
        let keep = |w: &[(&str, f64)]| {
            let w: Vec<_> = w.iter().map(|&(t, c)| (t, Some(c))).collect();
            legible(&w)
        };
        assert_eq!(keep(&[("Agenda", 0.97), ("Caaadg", 0.8)]), [true, false]);
        assert_eq!(keep(&[("X", 1.0)]), [false]);
        assert_eq!(keep(&[("中", 0.95), ("日本", 0.95)]), [true, true]);
        assert_eq!(keep(&[("中", 0.95)]), [false]);
        // Figures beside as many words are a table's.
        assert_eq!(keep(&[("North", 0.98), ("12", 0.99)]), [true, true]);
        assert_eq!(
            keep(&[("USA", 1.0), ("30", 1.0), ("3", 1.0)]),
            [true, false, false]
        );
        assert_eq!(keep(&[("--", 1.0), ("Agenda", 1.0)]), [false, true]);
        // An engine that gives no confidence is taken at its word.
        assert_eq!(legible(&[("Agenda", None)]), [true]);
    }

    #[test]
    fn a_text_is_one_element_from_the_first_frame_that_shows_it_to_the_last() {
        let got = texts(&[
            &[],
            &["Vanishing ice"],
            &["Vanishing ice"],
            &["Vanishing ice"],
            &[],
            &[],
        ]);
        // Not until 4 s, where a frame shows it gone.
        assert_eq!(got, [one("Vanishing ice", 1000, 3000)]);
        // Shown to the end, it ends with the video.
        let got = texts(&[&[], &["The end"], &["The end"]]);
        assert_eq!(got, [one("The end", 1000, 3000)]);
    }

    #[test]
    fn a_text_misread_missed_or_fading_is_still_one() {
        let got = texts(&[
            &["Globa"],
            &["Global Warning: 1 to 2 degrees"],
            &["Global Warning: 1 to 2 degrees"],
            &[],
            &["Globa' Warning:", "1 to 2 degrees"],
            &["2 degrees"],
            &[],
        ]);
        assert_eq!(got, [one("Global Warning: 1 to 2 degrees", 0, 5000)]);
        // A space an engine drops is kept where one reading has it.
        let got = texts(&[&["SANDYMAGNUS"], &["SANDY MAGNUS"], &["SANDYMAGNUS"], &[]]);
        assert_eq!(got, [one("SANDY MAGNUS", 0, 2000)]);
        // In pieces first, then whole.
        let got = texts(&[
            &["Kennedy Space", "Launch Complex"],
            &["Kennedy Space Center Launch Complex 39A"],
            &["Kennedy Space Center Launch Complex 39A"],
            &[],
        ]);
        assert_eq!(
            got,
            [one("Kennedy Space Center Launch Complex 39A", 0, 2000)]
        );
    }

    #[test]
    fn a_text_gone_from_one_of_two_frames_far_apart_is_shown_twice() {
        let shown: &[&[&str]] = &[&["Harbour news"], &[], &["Harbour news"]];
        assert_eq!(texts_every(2_000, shown).len(), 1);
        assert_eq!(
            texts_every(5_000, shown),
            [
                one("Harbour news", 0, 0),
                one("Harbour news", 10_000, 15_000)
            ]
        );
        // Shown by both, it was shown between.
        let shown: &[&[&str]] = &[&["Harbour news"], &["Harbour news"], &[]];
        assert_eq!(texts_every(60_000, shown), [one("Harbour news", 0, 60_000)]);
    }

    #[test]
    fn texts_told_apart_by_a_number_are_two() {
        let got = texts(&[
            &["Step 1 of 12"],
            &["Step 1 of 12"],
            &["Step 2 of 12"],
            &["Step 2 of 12"],
        ]);
        assert_eq!(
            got,
            [
                one("Step 1 of 12", 0, 1000),
                one("Step 2 of 12", 2000, 4000)
            ]
        );
        // A letter misread for a figure is not another number.
        let got = texts(&[
            &["Selected in I998"],
            &["Selected in 1998"],
            &["Selected in 1998"],
        ]);
        assert_eq!(got, [one("Selected in 1998", 0, 3000)]);
        // Nor is a short word one that holds its letters.
        let got = texts(&[&["USA"], &["USA"], &["Usage"], &["Usage"]]);
        assert_eq!(got.len(), 2, "{got:?}");
    }

    #[test]
    fn a_short_text_one_frame_shows_and_its_neighbours_do_not_is_dropped() {
        let shown: &[&[&str]] = &[&[], &["NACA"], &[], &["47158"], &[], &["Chapter one"], &[]];
        assert_eq!(texts(shown), [one("Chapter one", 5000, 5000)]);
        // Its neighbours too far to have shown it, it is kept.
        assert_eq!(texts_every(10_000, shown).len(), 3);
    }

    #[test]
    fn a_text_that_comes_back_is_shown_twice_and_a_logo_once() {
        let mut shown: Vec<&[&str]> = vec![&[]; 40];
        for i in [2, 3, 30, 31] {
            shown[i] = &["Ada Park"];
        }
        assert_eq!(
            texts(&shown),
            [one("Ada Park", 2000, 3000), one("Ada Park", 30_000, 31_000)]
        );
        // Over the whole video but where the engine misses it.
        let mut shown: Vec<&[&str]> = vec![&["Sky NEWS"]; 40];
        for i in [8, 9, 10, 11, 12, 20, 21, 22, 23, 24, 25] {
            shown[i] = &[];
        }
        shown[15] = &["SkyNEWS", "Agenda for today"];
        shown[16] = &["SYNEWS", "Agenda for today"];
        assert_eq!(
            texts(&shown),
            [
                one("Sky NEWS", 0, 40_000),
                one("Agenda for today", 15_000, 16_000)
            ]
        );
    }

    #[test]
    fn figures_are_kept_where_asked_and_turns_stay_on_the_timeline() {
        let mut f = frames(8, 1000);
        // The picture changes at 0 and 2 s, and no more.
        for f in &mut f {
            let cut = matches!(f.time_ms, 0 | 2000);
            f.kept = if cut { Kept::Cut } else { Kept::Floor };
        }
        let shown: [&[&str]; 8] = [
            &["Agenda"],
            &["Agenda"],
            &["Closing"],
            &["Closing"],
            &["Closing"],
            &["Closing"],
            &[],
            &["Thank you"],
        ];
        let mut elements = placed(&shown, &f);
        let said = Element {
            turn: Some(Turn::new(None, 500, 900)),
            ..Element::new("doco:Paragraph", "Hello.", "asr", "speech")
        };
        elements.insert(2, said);
        let order = |figures| {
            merge_screen_text(elements.clone(), &f, figures)
                .into_iter()
                .map(|e| e.figure.unwrap_or(e.text))
                .collect::<Vec<_>>()
        };
        assert_eq!(order(false), ["Agenda", "Hello.", "Closing", "Thank you"]);
        // The second picture is kept five seconds after the first.
        assert_eq!(
            order(true),
            [
                "figure-0-1",
                "Agenda",
                "Hello.",
                "Closing",
                "figure-0-6",
                "Thank you"
            ]
        );
    }

    #[test]
    fn a_table_shown_is_one_by_its_cells() {
        let f = frames(3, 1000);
        let mut elements = placed(&[&["a"], &["b"], &["c"]], &f);
        for e in elements.iter_mut().filter(|e| e.on_screen) {
            let rows = [["Region", "Sales"], ["North", "12"]];
            e.cells = Some(rows.map(|r| r.map(String::from).to_vec()).to_vec());
            (e.kind, e.text) = ("doco:Table".into(), String::new());
        }
        let got = merge_screen_text(elements, &f, false);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].time, Some(TimeSpan::new(0, 3000)));
    }

    #[test]
    fn comparing_texts_is_bounded() {
        let long = |c: char| Key::of(&c.to_string().repeat(50_000));
        let mut work = 1000;
        assert!(!alike(&long('a'), &long('b'), &mut work));
        assert_eq!(work, 1000, "not begun");
        assert!(alike(&long('a'), &long('a'), &mut work));
    }
}
