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
    words: Vec<Vec<char>>,
    /// Its numbers ([`numbers`]), a letter read for a figure among them.
    numbers: Vec<String>,
    /// The same, of its figures alone: what tells two texts of the same
    /// [`Key::chars`] apart, `1.5%` and `15%`, `-5` and `5`.
    values: Vec<String>,
}

/// `c` as a figure: a digit of any script, a Chinese numeral (`第一章` is
/// not `第二章`), and the letters a figure is misread as.
fn figure(c: char) -> Option<char> {
    match c {
        '０'..='９' => char::from_digit(c as u32 - '０' as u32, 10),
        'o' => Some('0'),
        'i' | 'l' => Some('1'),
        '一' | '二' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' => Some(c),
        c if c.is_numeric() => Some(c),
        _ => None,
    }
}

/// The numbers of `text`, whose figures `of` gives: each with the marks
/// between its figures (`12.50`, `1,250`, `12:30`, and `5, 2020` as
/// `5,2020`: an engine drops a space there as often as not), the point it
/// begins with, and its minus.
fn numbers(text: &[char], of: impl Fn(usize) -> Option<char>) -> Vec<String> {
    let inner = |c: char| matches!(c, '.' | ',' | ':' | '/' | '\'' | '’' | '٫' | '٬');
    let minus = |c: char| matches!(c, '-' | '\u{2212}' | '–');
    let money = |c: char| matches!(c, '$' | '€' | '£' | '¥');
    let opens = |i: usize| i == 0 || text[i - 1].is_whitespace() || text[i - 1] == '(';
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if of(i).is_none() {
            i += 1;
            continue;
        }
        let mut number = String::new();
        // What it begins with: a minus, a currency's sign, a point.
        let mut at = i;
        let point = at > 0 && matches!(text[at - 1], '.' | ',' | '٫');
        let before = at - usize::from(point);
        let signed = before - usize::from(before > 0 && money(text[before - 1]));
        if signed > 0 && minus(text[signed - 1]) && opens(signed - 1) {
            number.push('-');
        }
        if point && (opens(before) || number == "-") {
            number.push(text[at - 1]);
        }
        loop {
            while let Some(c) = (at < text.len()).then(|| of(at)).flatten() {
                number.push(c);
                at += 1;
            }
            let Some(&mark) = text.get(at).filter(|c| inner(**c)) else {
                break;
            };
            let spaced = matches!(mark, ',' | ':') && text.get(at + 1) == Some(&' ');
            let next = at + 1 + usize::from(spaced);
            if next >= text.len() || of(next).is_none() {
                break;
            }
            number.push(mark);
            at = next;
        }
        out.push(number);
        i = at;
    }
    out
}

impl Key {
    fn of(text: &str) -> Key {
        let lower = text.to_lowercase();
        let words: Vec<Vec<char>> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(|w| w.chars().collect())
            .collect();
        // An engine writes a mark as wide as a Chinese character, or not, of
        // the same text from one frame to the next.
        let text: Vec<char> = (lower.chars())
            .map(|c| match c {
                '，' => ',',
                '．' => '.',
                '：' => ':',
                '／' => '/',
                '－' => '-',
                c => c,
            })
            .collect();
        let counts = |c: char| c.is_numeric() || figure(c).is_some_and(|f| f == c);
        // `I998` and `2O00` are 1998 and 2000 misread: a letter is a figure
        // in a word that holds one.
        let mut figures = vec![None; text.len()];
        let mut i = 0;
        while i < text.len() {
            let word = text[i..].iter().take_while(|c| c.is_alphanumeric()).count();
            if text[i..i + word].iter().any(|&c| counts(c)) {
                (i..i + word).for_each(|j| figures[j] = figure(text[j]));
            }
            i += word.max(1);
        }
        let values = |i: usize| figure(text[i]).filter(|_| counts(text[i]));
        let (numbers, values) = (numbers(&text, |i| figures[i]), numbers(&text, values));
        Key {
            chars: words.concat(),
            words,
            numbers,
            values,
        }
    }

    /// Whether the two say the same, whatever their spaces, their case and
    /// the marks between their words; not whatever those in their numbers.
    fn same(&self, other: &Key) -> bool {
        self.chars == other.chars && self.values == other.values
    }

    fn size(&self) -> usize {
        self.chars.iter().copied().map(weight).sum()
    }

    fn letters(&self) -> usize {
        let letters = self.chars.iter().filter(|c| c.is_alphabetic());
        letters.copied().map(weight).sum()
    }
}

/// What comparing one video's texts may still take.
struct Work(u64);

impl Work {
    /// Whether `steps` more may be taken, and takes them. Asking takes some
    /// too: the comparisons that are too long are bounded as well.
    fn take(&mut self, steps: usize) -> bool {
        self.0 = self.0.saturating_sub(COMPARED);
        let left = self.0.checked_sub(steps as u64);
        self.0 = left.unwrap_or(self.0);
        left.is_some() && self.0 > 0
    }
}

/// What comparing two texts takes beside their characters.
const COMPARED: u64 = 64;

/// Whether one of `a` and `b` is the other, or a piece of it, as an engine
/// may read it: a character in five changed at most, its numbers the same
/// (`Step 1` is not `Step 2`, nor `1.5 %` `15 %`). A text of under five
/// letters is to be a word of the other, as it is.
///
/// What is told by a word more or a letter in a long word is so one text:
/// `Allowed` then `Not allowed`, `Martina Keller` then `Martino Keller`.
/// Nothing here tells them from a title that fills in and from a letter
/// misread, which are far more often what a video shows.
fn alike(a: &Key, b: &Key, work: &mut Work) -> bool {
    if a.chars == b.chars {
        return a.values == b.values;
    }
    let (short, long) = if a.chars.len() <= b.chars.len() {
        (a, b)
    } else {
        (b, a)
    };
    let chars = short.chars.len() * long.chars.len();
    if short.chars.is_empty() || !work.take(chars + short.numbers.len() * long.numbers.len()) {
        return false;
    }
    let mut numbers: Vec<&String> = long.numbers.iter().collect();
    let same_numbers = short.numbers.iter().all(|n| {
        let at = numbers.iter().position(|m| *m == n);
        at.map(|i| numbers.swap_remove(i)).is_some()
    });
    if !same_numbers {
        return false;
    }
    if short.size() < 5 {
        let n = short.words.len();
        return long.words.windows(n).any(|w| w == short.words);
    }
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

/// A word that numbers what it follows: a letter alone, or a Roman numeral.
fn label(word: &[char]) -> bool {
    word.len() == 1 || word.iter().all(|c| matches!(c, 'i' | 'v' | 'x'))
}

/// Whether every word of `a` is in `b`, as it is or, of five letters or
/// more, one in five misread. A word of under five is another with a letter
/// changed: `John` is not `Joan`. Its labels and its figures are compared
/// apart.
fn held(a: &Key, b: &Key) -> bool {
    let word = |w: &&Vec<char>| !label(w) && !w.iter().any(|c| c.is_numeric());
    a.words.iter().filter(word).all(|w| {
        let changed = w.len() / 5;
        match changed {
            0 => b.chars.windows(w.len()).any(|x| x == w.as_slice()),
            _ => within(w, &b.chars) <= changed,
        }
    })
}

/// How one text stands to another it is [`alike`].
#[derive(PartialEq, Eq, Clone, Copy)]
enum Stands {
    /// The same, or a piece of it.
    In,
    /// It and more.
    Over,
    /// Each holds what the other does not: what replaced it (`Option A`,
    /// then `Option B`), or the same lines moved on, some gone and some come.
    Apart,
}

/// How `a` stands to `b`, where they are [`alike`].
fn stands(a: &Key, b: &Key, work: &mut Work) -> Option<Stands> {
    if a.same(b) {
        return Some(Stands::In);
    }
    if !alike(a, b, work) || !work.take(2 * a.chars.len() * b.chars.len()) {
        return None;
    }
    // `Step I` read `Step l` is the same.
    let read = |w: &[char]| -> Vec<char> { w.iter().map(|&c| figure(c).unwrap_or(c)).collect() };
    let relabelled = a.words.len() == b.words.len()
        && (a.words.iter().zip(&b.words)).any(|(v, w)| label(v) && label(w) && read(v) != read(w));
    Some(match (relabelled, held(a, b), held(b, a)) {
        (true, ..) | (_, false, false) => Stands::Apart,
        (_, true, false) => Stands::In,
        (_, false, true) => Stands::Over,
        _ if a.chars.len() <= b.chars.len() => Stands::In,
        _ => Stands::Over,
    })
}

/// One way a text was read, and in how many frames.
struct Variant {
    key: Key,
    element: Element,
    seen: usize,
    /// In how many frames the text was read before it was read so.
    before: usize,
}

/// A text shown, as it is followed from frame to frame.
struct Showing {
    variants: Vec<Variant>,
    /// Which of them is taken ([`Showing::choose`]).
    best: usize,
    /// The frames it was read in, in order.
    frames: Vec<usize>,
    /// Its place among the texts of the first.
    place: usize,
    /// How many characters of it were read in the last.
    read: usize,
}

impl Showing {
    fn new(key: Key, element: Element, frame: usize, place: usize) -> Showing {
        Showing {
            read: key.chars.len(),
            variants: vec![Variant {
                key,
                element,
                seen: 1,
                before: 0,
            }],
            best: 0,
            frames: vec![frame],
            place,
        }
    }

    fn first(&self) -> usize {
        self.frames[0]
    }

    fn last(&self) -> usize {
        self.frames[self.frames.len() - 1]
    }

    fn best(&self) -> &Variant {
        &self.variants[self.best]
    }

    /// The reading taken. A text comes in pieces while it fades in, and
    /// line by line on a slide: the whole is the longest reading that half
    /// the frames from its first on give, or else the one seen most, a
    /// longer one counting for more. Of readings about as long, it is the
    /// one seen most.
    fn choose(&mut self) {
        let len = |v: &Variant| v.key.chars.len();
        let stays = |v: &&Variant| 2 * v.seen >= self.frames.len().saturating_sub(v.before);
        let longest = self.variants.iter().filter(stays).map(len).max();
        let whole = |v: &Variant| longest.is_some_and(|l| len(v) * 10 >= l * 9);
        let score = |v: &Variant| (whole(v), v.seen * len(v));
        self.best = (0..self.variants.len())
            .max_by_key(|&i| (score(&self.variants[i]), std::cmp::Reverse(i)))
            .unwrap_or(0);
    }

    fn add(&mut self, v: Variant) {
        let same = |w: &Variant| w.key.same(&v.key);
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

    /// Read as `key` in `frame`.
    fn see(&mut self, key: Key, element: Element, frame: usize) {
        let before = self.frames.len();
        if self.last() != frame {
            self.frames.push(frame);
            self.read = 0;
        }
        self.read += key.chars.len();
        self.add(Variant {
            key,
            element,
            seen: 1,
            before,
        });
        self.choose();
    }

    /// Whether `size` more characters read in `frame` can be of this text:
    /// beside all of it, they are another's that says the same words.
    fn lacks(&self, size: usize, frame: usize) -> bool {
        let whole = self.best().key.chars.len();
        self.last() != frame || self.read + size <= whole + whole / 10
    }

    fn join(&mut self, other: Showing) {
        self.place = (self.first(), self.place)
            .min((other.first(), other.place))
            .1;
        self.frames.extend(other.frames);
        self.frames.sort_unstable();
        self.frames.dedup();
        other.variants.into_iter().for_each(|v| self.add(v));
        self.choose();
    }
}

/// The texts read in `frames`, each with its elements, as they were shown:
/// each once, in the order they appeared.
fn showings(read: Vec<(usize, Vec<Element>)>, frames: &[Frame], work: &mut Work) -> Vec<Showing> {
    let time = |i: usize| frames[i].time_ms;
    let mut open: Vec<Showing> = Vec::new();
    let mut done: Vec<Showing> = Vec::new();
    for (k, elements) in read {
        // Not in the frame before, and for longer than a reading missed.
        let gone = |s: &Showing| k - s.last() > 1 && time(k) - time(s.last()) > MISSED_MS;
        let (closed, still): (Vec<_>, Vec<_>) = open.into_iter().partition(gone);
        done.extend(closed);
        open = still;
        // First the texts read again as they were, so that another that
        // holds one's words, a title with the channel's name in it, is not
        // taken for it.
        let mut others = Vec::new();
        for (place, element) in elements.into_iter().enumerate() {
            let key = Key::of(&said(&element));
            match open.iter().position(|s| s.best().key.same(&key)) {
                _ if key.chars.is_empty() => {}
                Some(at) => open[at].see(key, element, k),
                None => others.push((place, key, element)),
            }
        }
        for (place, key, element) in others {
            let size = key.chars.len();
            let mut over = false;
            let at = open.iter().position(|s| {
                let how = (s.lacks(size, k)).then(|| stands(&key, &s.best().key, work));
                over = how == Some(Some(Stands::Over));
                over || how == Some(Some(Stands::In))
            });
            let Some(at) = at else {
                open.push(Showing::new(key, element, k, place));
                continue;
            };
            // The whole of what was read in pieces takes them all in.
            let mut i = at + 1;
            while over && i < open.len() {
                let piece = &open[i];
                if piece.last() < k && stands(&piece.best().key, &key, work) == Some(Stands::In) {
                    let piece = open.remove(i);
                    open[at].join(piece);
                } else {
                    i += 1;
                }
            }
            open[at].see(key, element, k);
        }
    }
    done.extend(open);
    done.sort_by_key(|s| (s.first(), s.place));
    let mut done = misread(done, work);
    // Read once, where a frame beside it would have shown it too.
    done.retain(|s| {
        let near = |i: usize| {
            frames
                .get(i)
                .is_some_and(|f| f.time_ms.abs_diff(time(s.first())) <= MISSED_MS)
        };
        s.frames.len() > 1
            || s.best().key.letters() >= ALONE_LETTERS
            || !(near(s.first() + 1) || s.first().checked_sub(1).is_some_and(near))
    });
    marks(done, frames.len(), work)
}

/// `shown`, in order, less what was read once in the place of a text that
/// the frames before and after show: `Jahn Smith` between two `John Smith`.
fn misread(shown: Vec<Showing>, work: &mut Work) -> Vec<Showing> {
    let mut out: Vec<Showing> = Vec::with_capacity(shown.len());
    // Those a later one may be inside of.
    let mut around: Vec<usize> = Vec::new();
    for s in shown {
        let k = s.first();
        around.retain(|&i: &usize| out[i].last() > k);
        let inside = s.frames.len() == 1
            && around.iter().any(|&i| {
                let o = &out[i];
                o.first() < k
                    && o.frames.binary_search(&k).is_err()
                    && alike(&o.best().key, &s.best().key, work)
            });
        if !inside {
            around.push(out.len());
            out.push(s);
        }
    }
    out
}

/// `shown`, a mark laid over the video one showing of it.
fn marks(shown: Vec<Showing>, frames: usize, work: &mut Work) -> Vec<Showing> {
    // The texts told apart, each with its showings.
    let mut texts: Vec<Vec<usize>> = Vec::new();
    let mut by_key: HashMap<(&[char], &[String]), usize> = HashMap::new();
    for (i, s) in shown.iter().enumerate() {
        let key = &s.best().key;
        let mut at = by_key.get(&(&key.chars[..], &key.values[..])).copied();
        for (t, first) in texts.iter().enumerate() {
            if at.is_some() || work.0 == 0 {
                break;
            }
            let first = &shown[first[0]].best().key;
            at = (stands(key, first, work) == Some(Stands::In)).then_some(t);
        }
        match at {
            Some(t) => texts[t].push(i),
            None => {
                by_key.insert((&key.chars, &key.values), texts.len());
                texts.push(vec![i]);
            }
        }
    }
    let mut into: Vec<usize> = (0..shown.len()).collect();
    for t in texts {
        let seen: usize = t.iter().map(|&i| shown[i].frames.len()).sum();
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
    for s in showings(read, frames, &mut Work(MAX_WORK)) {
        let start = frames[s.first()].time_ms;
        let end = if s.last() + 1 == frames.len() {
            frames[s.last()].end_ms
        } else {
            frames[s.last()].time_ms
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
    fn a_number_s_point_comma_and_minus_tell_it_from_another() {
        for (a, b) in [
            ("Growth 1.5%", "Growth 15%"),
            ("-5%", "5%"),
            ("Change \u{2212}5%", "Change 5%"),
            ("-$5 million", "$5 million"),
            (".5 mg", "5 mg"),
            ("Total 12.50", "Total 1,250"),
            ("Total 1.250", "Total 1,250"),
            ("1.5 25", "15.2 5"),
            ("Scores 1 250", "Scores 12 50"),
            ("Net loss -5% this year", "Net loss 5% this yaar"),
        ] {
            let got = texts(&[&[a], &[a], &[a], &[b], &[b], &[b], &[]]);
            assert_eq!(got, [one(a, 0, 2000), one(b, 3000, 5000)], "{a} {b}");
            // Nor is one a misreading of the other, nor one logo with it.
            let got = texts(&[&[a], &[b], &[a]]);
            let kept = Key::of(b).letters() >= ALONE_LETTERS;
            assert_eq!(got.len(), 1 + usize::from(kept), "{got:?}");
            let mut shown: Vec<&[&str]> = vec![&[]; 30];
            for (i, t) in [(0, &a), (10, &b), (20, &a)] {
                shown[i..i + 4].fill(std::slice::from_ref(t));
            }
            assert_eq!(texts(&shown).len(), 3, "{a} {b}");
        }
        // Read with a space more or less, or a full stop, it is the same.
        for (a, b) in [
            ("May 5, 2020", "May 5,2020"),
            ("APRIL 12, 1981", "APRIL 12，1981"),
            ("iPhone 15", "iPhone15"),
            ("Hotel 10", "Hotel10"),
            ("Founded in 1998.", "Founded in 1998"),
            ("2019 - 2020", "2019-2020"),
            ("Page 12 \u{2013} Costs", "Page 12\u{2013}Costs"),
        ] {
            let got = texts(&[&[a], &[a], &[b], &[a], &[b], &[]]);
            assert_eq!(got.len(), 1, "{got:?}");
        }
    }

    #[test]
    fn a_word_more_or_a_letter_in_a_long_word_is_the_same_text() {
        // Documented: told from no title that fills in, nor a misreading.
        let got = texts(&[
            &["Allowed"],
            &["Allowed"],
            &["Not allowed"],
            &["Not allowed"],
        ]);
        assert_eq!(got, [one("Not allowed", 0, 4000)]);
        let got = texts(&[
            &["Martina Keller"],
            &["Martina Keller"],
            &["Martino Keller"],
        ]);
        assert_eq!(got, [one("Martina Keller", 0, 3000)]);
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
    fn a_title_that_holds_the_logo_s_words_is_a_text_of_its_own() {
        let mut shown: Vec<&[&str]> = vec![&["HARBOUR"]; 30];
        shown[10..16].fill(&["HARBOUR", "HARBOUR REPORT WITH ADA PARK"]);
        // The title first, and the logo missed once.
        shown[20..26].fill(&["HARBOUR SPORT", "HARBOUR"]);
        shown[22] = &["HARBOUR SPORT"];
        let want = [
            one("HARBOUR", 0, 30_000),
            one("HARBOUR REPORT WITH ADA PARK", 10_000, 15_000),
            one("HARBOUR SPORT", 20_000, 25_000),
        ];
        assert_eq!(texts(&shown), want);
        // A logo that comes and goes is one, and the titles are not it.
        shown[2..8].fill(&[]);
        shown[26..].fill(&[]);
        shown.extend([&[][..], &[], &["HARBOUR"], &["HARBOUR"], &[]]);
        let want = [one("HARBOUR", 0, 33_000), want[1].clone(), want[2].clone()];
        assert_eq!(texts(&shown), want);
    }

    #[test]
    fn texts_alike_shown_together_are_each_kept() {
        let both: &[&str] = &[
            "Martina Keller",
            "Martino Keller",
            "Sales",
            "Sales by region",
        ];
        let got = texts(&[&[], both, both, both, &[]]);
        let want: Vec<_> = both.iter().map(|t| one(t, 1000, 3000)).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn a_text_replaced_by_one_like_it_is_kept() {
        for (a, b) in [
            ("Option A", "Option B"),
            ("Chapter I", "Chapter II"),
            ("Part II", "Part III"),
            ("John Smith", "Joan Smith"),
            ("第一章 はじめに", "第二章 はじめに"),
            ("ステップ１を開く", "ステップ２を開く"),
            ("الخطوة ١", "الخطوة ٢"),
            ("الصفحة ١٢", "الصفحة ١٣"),
        ] {
            let got = texts(&[&[a], &[a], &[a], &[b], &[b], &[b], &[]]);
            assert_eq!(got, [one(a, 0, 2000), one(b, 3000, 5000)]);
        }
        // Read so once, between two frames that read it otherwise, it is
        // the same misread.
        let got = texts(&[&["John Smith"], &["Jahn Smith"], &["John Smith"], &[]]);
        assert_eq!(got, [one("John Smith", 0, 2000)]);
        let got = texts(&[&["Step I"], &["Step l"], &["Step I"], &[]]);
        assert_eq!(got, [one("Step I", 0, 2000)]);
        // Accents, and letters read without theirs.
        let got = texts(&[
            &["Les élèves à Noël"],
            &["Les éleves à Noel"],
            &["Les élèves à Noël"],
        ]);
        assert_eq!(got, [one("Les élèves à Noël", 0, 3000)]);
    }

    #[test]
    fn a_slide_that_fills_line_by_line_is_read_whole() {
        let line = "Opening the valve";
        let two = "Opening the valve Checking the pressure twice";
        let three = "Opening the valve Checking the pressure twice Closing it for good";
        let mut shown: Vec<&[&str]> = vec![&[]; 20];
        shown[..10].fill(std::slice::from_ref(&line));
        shown[10..17].fill(std::slice::from_ref(&two));
        shown[17..19].fill(std::slice::from_ref(&three));
        assert_eq!(texts(&shown), [one(three, 0, 18_000)]);
        // Two texts read as one in a frame do not change the one that stays.
        let mut shown: Vec<&[&str]> = vec![&["Harbour TV"]; 20];
        shown[9] = &["Harbour TV Agenda"];
        assert_eq!(texts(&shown), [one("Harbour TV", 0, 20_000)]);
    }

    #[test]
    fn lines_that_scroll_are_all_kept() {
        let names: Vec<String> = (0..26u8)
            .map(|i| format!("{0}{0}ara {0}{0}olt", char::from(b'a' + i)))
            .collect();
        let windows: Vec<String> = names.windows(10).map(|w| w.join(" ")).collect();
        let shown: Vec<[&str; 1]> = windows.iter().map(|w| [w.as_str()]).collect();
        let shown: Vec<&[&str]> = shown.iter().map(|w| w.as_slice()).collect();
        let got = texts(&shown);
        for n in &names {
            assert!(got.iter().any(|(t, ..)| t.contains(n)), "{n}: {got:?}");
        }
    }

    #[test]
    fn texts_that_appear_together_stay_in_the_order_they_are_read() {
        // The name stays longer than what is under it.
        let mut shown: Vec<&[&str]> = vec![&["Ada Park"]; 12];
        shown[..3].fill(&["Ada Park", "Director of the harbour"]);
        let want = [
            one("Ada Park", 0, 12_000),
            one("Director of the harbour", 0, 2000),
        ];
        assert_eq!(texts(&shown), want);
    }

    #[test]
    fn many_texts_that_never_come_back_take_bounded_time() {
        // Each unlike the others, 250 a frame: what noise reads as.
        let word = |n: usize| -> String {
            let mut x = (n as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            (0..12)
                .map(|_| {
                    x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    char::from(b'a' + (x >> 40) as u8 % 26)
                })
                .collect()
        };
        let f = frames(300, 1000);
        let read = (0..300)
            .map(|f| {
                let of = |i| Element::new("doco:Paragraph", word(f * 100 + i), "ocr", "ocr");
                (f, (0..100).map(of).collect())
            })
            .collect();
        let mut work = Work(10_000_000);
        assert_eq!(showings(read, &f, &mut work).len(), 30_000);
        assert_eq!(work.0, 0);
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
        let mut work = Work(1000);
        assert!(!alike(&long('a'), &long('b'), &mut work));
        assert_eq!(work.0, 1000 - COMPARED, "not begun");
        assert!(alike(&long('a'), &long('a'), &mut work));
    }
}
