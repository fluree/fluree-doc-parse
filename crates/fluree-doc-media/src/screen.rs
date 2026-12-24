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
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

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
/// beside it are near enough to have shown it too ([`MISSED_MS`]): a film's
/// texture reads as less, and so does what is printed on a thing it shows. A
/// value is taken whatever its size ([`Key::value`]): `19:45` is no texture.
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

/// What comparing two texts takes beside their characters.
const COMPARED: u64 = 64;

/// The pairs of words two texts are compared over, at most.
const MAX_PAIRS: usize = 4_000_000;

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

/// Whether `c` is of a script written without spaces between its words
/// (Chinese, Japanese, Thai, Lao, Burmese, Khmer): each of its characters is
/// compared as a word is.
fn unspaced(c: char) -> bool {
    matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}'
        | '\u{3005}'..='\u{3007}' | '\u{3040}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}'
        | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF66}'..='\u{FF9F}'
        | '\u{20000}'..='\u{3FFFF}')
}

/// `c` as a figure: a digit, or a letter one is misread as.
fn figure(c: char) -> Option<char> {
    match c {
        'o' => Some('0'),
        'i' | 'l' => Some('1'),
        c if c.is_numeric() => Some(c),
        _ => None,
    }
}

/// What a number counts, where a sign of a character says it: a currency, or
/// a share. The wide form of one is the same.
fn unit(c: char) -> Option<char> {
    match c {
        '％' => Some('%'),
        '＄' => Some('$'),
        '￡' => Some('£'),
        '￥' => Some('¥'),
        '%' | '‰' | '$' | '¢' | '£' | '¤' | '¥' | '\u{20A0}'..='\u{20CF}' => Some(c),
        _ => None,
    }
}

/// A word of a text: its letters and figures, and what tells a number from
/// another that has the same.
#[derive(Clone, Copy, Default)]
struct Word {
    /// Where it begins in [`Key::chars`], and ends.
    from: usize,
    to: usize,
    /// No space before it: `5` in `1.5`, a Chinese character in its sentence.
    touches: bool,
    /// A decimal mark is before it ([`decimals`]).
    decimal: bool,
    /// What the dash before the number is ([`dash`]).
    dash: Option<bool>,
    /// What the number counts ([`unit`]).
    unit: Option<char>,
}

/// A text as it is compared: the list of its words, in lower case.
struct Key {
    chars: Vec<char>,
    words: Vec<Word>,
}

/// Where a decimal mark stands in `text`, by how many letters and figures
/// are before it: a point or a comma, an engine writing one for the other,
/// right between two figures. Not where it groups thousands (three figures
/// after it), nor where its number holds it twice, as a date does, or a list.
fn decimals(text: &[char]) -> Vec<usize> {
    let mark = |c: char| match c {
        '.' | '．' | '。' => Some('.'),
        ',' | '，' | '٫' => Some(','),
        _ => None,
    };
    // Of the number gone through, its marks; and what was read since the last.
    let (mut out, mut marks) = (Vec::new(), Vec::new());
    let (mut before, mut figures) = (0, 0);
    for (i, &c) in text.iter().enumerate() {
        if c.is_numeric() {
            figures += 1;
        } else {
            if let Some((_, _, after)) = marks.last_mut() {
                *after = figures;
            }
            let inside = figures > 0 && text.get(i + 1).is_some_and(|c| c.is_numeric());
            match mark(c).filter(|_| inside) {
                Some(m) => marks.push((m, before, 0)),
                None => out.append(&mut single(&mut marks)),
            }
            figures = 0;
        }
        before += usize::from(c.is_alphanumeric());
    }
    if let Some((_, _, after)) = marks.last_mut() {
        *after = figures;
    }
    out.append(&mut single(&mut marks));
    out
}

/// Of one number's `marks`, each with its place and the figures after it,
/// which are emptied: the places of the decimal ones.
fn single(marks: &mut Vec<(char, usize, usize)>) -> Vec<usize> {
    let once = |m: char| marks.iter().filter(|(n, ..)| *n == m).count() == 1;
    let at = (marks.iter())
        .filter(|(m, _, after)| *after != 3 && once(*m))
        .map(|(_, at, _)| *at)
        .collect();
    marks.clear();
    at
}

fn is_minus(c: char) -> bool {
    matches!(c, '-' | '－' | '\u{2212}' | '–')
}

fn is_dash(c: char) -> bool {
    is_minus(c) || matches!(c, '\u{2010}'..='\u{2015}' | '﹣')
}

/// What the dash before the number at `at` of `text` is: `None` where there
/// is none, and whether it can only be a minus. It is one right before the
/// number, and not right after a letter (`A-5`), nor after a figure, spaces or
/// not (`1 -5`), nor what opens a line of several words, as a bullet does.
fn dash(text: &[char], at: usize) -> Option<bool> {
    let between = text[..at].iter().rev().take_while(|c| !c.is_alphanumeric());
    let between: Vec<char> = between.copied().collect();
    if !between.iter().any(|c| is_dash(*c)) {
        return None;
    }
    let word = (text[..at - between.len()].last()).filter(|_| !between.contains(&'\n'));
    let joined = between.len() == 1;
    let alone = !text.iter().any(|c| c.is_whitespace());
    Some(is_minus(between[0]) && word.map_or(alone, |c| !c.is_numeric() && !joined))
}

/// Whether the unit at `at` of `text` is of the number before it or of the
/// one after: the one it touches, else the one before. `None` beside none.
fn unit_is_before(text: &[char], at: usize) -> Option<bool> {
    let number = |c: Option<&char>| c.is_some_and(|c| c.is_numeric());
    let (left, right) = (&text[..at], &text[at + 1..]);
    let before = number(left.iter().rev().find(|c| !c.is_whitespace()));
    let after = number((right.iter()).find(|c| !c.is_whitespace() && !is_dash(**c)));
    match (before, after) {
        (true, true) => Some(number(left.last()) || !number(right.first())),
        (false, false) => None,
        (before, _) => Some(before),
    }
}

impl Key {
    fn of(text: &str) -> Key {
        let lower = text.to_lowercase();
        let text: Vec<char> = lower.trim().chars().collect();
        let decimals = decimals(&text);
        let mut key = Key {
            chars: Vec::new(),
            words: Vec::new(),
        };
        // The unit met before its number, and whether a space was met.
        let (mut counts, mut spaced) = (None, true);
        let mut i = 0;
        while i < text.len() {
            let c = text[i];
            if !c.is_alphanumeric() {
                spaced |= c.is_whitespace();
                if let Some(u) = unit(c) {
                    match (unit_is_before(&text, i), key.words.last_mut()) {
                        (Some(true), Some(w)) => w.unit = w.unit.or(Some(u)),
                        (Some(false), _) => counts = Some(u),
                        _ => {}
                    }
                }
                i += 1;
                continue;
            }
            let more = |c: &&char| c.is_alphanumeric() && !unspaced(**c);
            let len = match unspaced(c) {
                true => 1,
                false => text[i..].iter().take_while(more).count(),
            };
            let from = key.chars.len();
            key.chars.extend(text[i..i + len].iter().map(|&c| match c {
                '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
                c => c,
            }));
            let number = key.chars[from..].iter().any(|c| c.is_numeric());
            key.words.push(Word {
                from,
                to: from + len,
                touches: !spaced,
                decimal: decimals.binary_search(&from).is_ok(),
                dash: dash(&text, i).filter(|_| number && figure(c).is_some()),
                unit: counts.take().filter(|_| number),
            });
            spaced = false;
            i += len;
        }
        key
    }

    /// The letters of the words `at`, joined.
    fn read(&self, at: Range<usize>) -> &[char] {
        match at.is_empty() {
            true => &[],
            false => &self.chars[self.words[at.start].from..self.words[at.end - 1].to],
        }
    }

    /// Whether the two say the same, whatever their spaces, their case and
    /// the marks between their words: the same letters, and where their words
    /// end at the same place, the same values ([`agree`]).
    fn same(&self, other: &Key) -> bool {
        if self.chars != other.chars {
            return false;
        }
        let (a, b) = (&self.words, &other.words);
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            let (first, second) = (i, j);
            while a[i].to != b[j].to {
                if a[i].to < b[j].to {
                    i += 1;
                } else {
                    j += 1;
                }
            }
            (i, j) = (i + 1, j + 1);
            if !agree(&a[first..i], &b[second..j]) {
                return false;
            }
        }
        true
    }

    fn letters(&self) -> usize {
        let letters = self.chars.iter().filter(|c| c.is_alphabetic());
        letters.copied().map(weight).sum()
    }

    /// Whether it is written as a value is: a number with its unit, or of
    /// several parts that touch (`19:45`, `€1,250,000`, `5 %`).
    fn value(&self) -> bool {
        let numeric = |w: &Word| (self.chars[w.from..w.to].iter()).all(|c| c.is_numeric());
        let part = |w: &Word| numeric(w) && (w.touches || w.unit.is_some());
        self.words.iter().all(numeric) && self.words.iter().any(part)
    }
}

/// Whether the numbers of the words `a` and `b`, read with the same letters,
/// are clearly the same value. Not with a decimal mark in one where the
/// other's figures touch (`1.5`, `15`), nor a minus where the other has no
/// dash (`by -5 %`, `by 5 %`), nor another unit (`$500`, `€500`, `500`). What
/// else an engine may read otherwise from one frame to the next (a comma for
/// a point, a space, a grouping, a colon) does not tell them apart.
fn agree(a: &[Word], b: &[Word]) -> bool {
    let unit = |w: &[Word]| w.iter().find_map(|w| w.unit);
    let minus = |v: &Word, w: &Word| v.dash == Some(true) && w.dash.is_none();
    let joined = a.len().max(b.len()) > 1;
    let inside = |w: &[Word]| joined && w[1..].iter().any(|w| w.decimal);
    let (v, w) = (&a[0], &b[0]);
    unit(a) == unit(b) && !minus(v, w) && !minus(w, v) && !inside(a) && !inside(b)
}

/// Whether the words `a` and `b` are one, as an engine may read it: the same,
/// or, of five letters or more, with one letter otherwise. A shorter word is
/// another with a letter changed (`John`, `Joan`); so is one with a letter
/// more at its start (`typical`, `atypical`), a numeral, a word in Korean,
/// where a character is a syllable, and a number, but for a letter in it
/// read for a figure (`I998`).
///
/// Two long words a letter apart are so one: `Martina`, then `Martino`.
/// Nothing here tells them from a letter misread, which is far more often
/// what a video shows.
///
/// Where it was `fading`, one letter in five may be otherwise.
fn one_word(a: &[char], b: &[char], fading: bool) -> bool {
    if a == b {
        return true;
    }
    let number = |w: &[char]| w.iter().any(|c| c.is_numeric());
    if number(a) && number(b) || a.len() == 1 && b.len() == 1 {
        let figures = |w: &[char]| -> Vec<char> {
            let read = |&c: &char| figure(c).unwrap_or(c);
            w.iter().map(read).collect()
        };
        return figures(a) == figures(b);
    }
    let numeral = |w: &[char]| w.iter().all(|c| "ivxlcdm".contains(*c));
    let syllable = |c: &char| weight(*c) > 1 || unspaced(*c);
    let whole = |w: &[char]| number(w) || numeral(w) || w.iter().any(syllable);
    let most = match fading {
        true => a.len().min(b.len()) / 5,
        false => usize::from(a.len().min(b.len()) >= 5),
    };
    if most == 0 || a.len().abs_diff(b.len()) > most || whole(a) || whole(b) {
        return false;
    }
    if a.len() != b.len() && a[0] != b[0] {
        return false;
    }
    if most > 1 {
        return edits(a, b) <= most;
    }
    let alike = |(x, y): &(&char, &char)| x == y;
    let start = a.iter().zip(b).take_while(alike).count();
    let (a, b) = (&a[start..], &b[start..]);
    let end = (a.iter().rev().zip(b.iter().rev()))
        .take_while(alike)
        .count();
    (a.len() - end).max(b.len() - end) <= 1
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

/// How the words of one text are to be found in another.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Find {
    /// One after the other.
    Running,
    /// In order, others between them, but for those that touch.
    Scattered,
    /// So too, as a text that fades is read: with more letters otherwise, and
    /// its last word cut, where it has five letters or more.
    Fading,
}

/// Whether the words `i` of `a`, joined, are those `j` of `b`: of words
/// joined, none is short where a letter is read otherwise, but `fading`.
fn same_words(a: &Key, i: Range<usize>, b: &Key, j: Range<usize>, fading: bool) -> bool {
    let (v, w) = (a.read(i.clone()), b.read(j.clone()));
    let long =
        |words: &[Word]| fading || words.len() == 1 || words.iter().all(|w| w.to - w.from >= 5);
    let (i, j) = (&a.words[i], &b.words[j]);
    (v == w || long(i) && long(j) && one_word(v, w, fading)) && agree(i, j)
}

/// Where the words of `a` end in `b`, found from its word `from`: the
/// furthest. A word of one may be several of the other joined, an engine
/// missing a space or seeing one.
fn find(a: &Key, b: &Key, from: usize, how: Find, work: &mut Work) -> Option<usize> {
    let (n, m) = (a.words.len(), b.words.len());
    let pairs = (n + 1) * (m + 1);
    let letters = match how {
        Find::Fading => a.chars.len() * b.chars.len(),
        _ => a.chars.len() * m,
    };
    if n == 0 || pairs > MAX_PAIRS || !work.take(pairs + letters) {
        return None;
    }
    let fading = how == Find::Fading;
    let cut = fading && a.letters() >= 5;
    let one = |i: Range<usize>, j: Range<usize>| same_words(a, i, b, j, fading);
    let mut found = vec![false; pairs];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    found[at(0, from)] = true;
    for i in 0..n {
        let apart = how != Find::Running && !(i > 0 && a.words[i].touches);
        for j in from..m {
            if !found[at(i, j)] {
                continue;
            }
            if apart {
                found[at(i, j + 1)] = true;
            }
            let word = a.read(i..i + 1);
            for k in j + 1..=m {
                let other = b.read(j..k);
                if one(i..i + 1, j..k) {
                    found[at(i + 1, k)] = true;
                }
                let begins = other.starts_with(word) && word.iter().all(|c| c.is_alphabetic());
                found[at(n, k)] |= cut && i + 1 == n && begins;
                if other.len() > word.len() {
                    break;
                }
            }
            let word = b.read(j..j + 1);
            for k in i + 2..=n {
                let other = a.read(i..k);
                if one(i..k, j..j + 1) {
                    found[at(k, j + 1)] = true;
                }
                if other.len() > word.len() {
                    break;
                }
            }
        }
    }
    (from..=m).rev().find(|&j| found[at(n, j)])
}

/// Whether the two are one text, its words read as an engine may.
fn one_text(a: &Key, b: &Key, work: &mut Work) -> bool {
    let words = a.words.len().min(b.words.len());
    a.chars.len().abs_diff(b.chars.len()) <= words
        && find(a, b, 0, Find::Running, work) == Some(b.words.len())
}

/// The least letters changed that make the words of `a` some of `b`'s, in
/// order: none where they are more than one in five. Its numbers are to be
/// the other's (`Step 1` is not `Step 2`).
fn misreads(a: &Key, b: &Key, work: &mut Work) -> bool {
    let (n, m) = (a.words.len(), b.words.len());
    let most = a.chars.len() / 5;
    if n == 0 || (n + 1) * (m + 1) > MAX_PAIRS || !work.take(a.chars.len() * b.chars.len()) {
        return false;
    }
    let number = |w: &[char]| w.iter().any(|c| c.is_numeric());
    let changed = |i: Range<usize>, j: Range<usize>| {
        let (v, w) = (a.read(i.clone()), b.read(j.clone()));
        if same_words(a, i, b, j, false) {
            return usize::from(v != w);
        }
        let other = number(v) || number(w) || v.len().abs_diff(w.len()) > most;
        if other {
            most + 1
        } else {
            edits(v, w)
        }
    };
    let mut least = vec![most + 1; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    least[0] = 0;
    for i in 0..=n {
        for j in 0..=m {
            let so_far = least[at(i, j)];
            if so_far > most {
                continue;
            }
            let mut reach = |i: usize, j: usize, more: usize| {
                let l = &mut least[at(i, j)];
                *l = (*l).min(so_far + more);
            };
            if j < m {
                reach(i, j + 1, 0);
            }
            if i == n {
                continue;
            }
            let word = a.read(i..i + 1);
            if !number(word) {
                reach(i + 1, j, word.len());
            }
            for k in j + 1..=m {
                reach(i + 1, k, changed(i..i + 1, j..k));
                if b.read(j..k).len() > word.len() + most {
                    break;
                }
            }
            for k in i + 2..=n {
                if j == m || a.read(i..k).len() > b.read(j..j + 1).len() + most {
                    break;
                }
                reach(k, j + 1, changed(i..k, j..j + 1));
            }
        }
    }
    least[at(n, m)] <= most
}

/// The letters to change, add or drop to make `a` of `b`.
fn edits(a: &[char], b: &[char]) -> usize {
    let mut above: Vec<usize> = (0..=b.len()).collect();
    let mut row = above.clone();
    for (i, x) in a.iter().enumerate() {
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let changed = above[j] + usize::from(x != y);
            row[j + 1] = changed.min(above[j + 1] + 1).min(row[j] + 1);
        }
        std::mem::swap(&mut above, &mut row);
    }
    above[b.len()]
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
    /// Which of them is taken: the one seen most, the longest of those, then
    /// the first.
    best: usize,
    /// The frames it was read in, in order.
    frames: Vec<usize>,
    /// The first and the last it was shown in, those that read a piece of it
    /// among them ([`pieces`]).
    from: usize,
    to: usize,
    /// Its place among the texts of the first.
    place: usize,
}

impl Showing {
    fn new(key: Key, element: Element, frame: usize, place: usize) -> Showing {
        Showing {
            variants: vec![Variant {
                key,
                element,
                seen: 1,
            }],
            best: 0,
            frames: vec![frame],
            from: frame,
            to: frame,
            place,
        }
    }

    fn best(&self) -> &Variant {
        &self.variants[self.best]
    }

    fn key(&self) -> &Key {
        &self.best().key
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
        let score = |&i: &usize| {
            let v = &self.variants[i];
            (v.seen, v.key.chars.len(), Reverse(i))
        };
        self.best = (0..self.variants.len()).max_by_key(score).unwrap_or(0);
    }

    /// Read as `key` in `frame`: twice there, it is shown twice, and said once.
    fn see(&mut self, key: Key, element: Element, frame: usize) {
        if self.to != frame {
            self.frames.push(frame);
            self.to = frame;
        }
        self.add(Variant {
            key,
            element,
            seen: 1,
        });
    }

    /// Shown in the frames of `other` too, or as it was.
    fn cover(&mut self, from: usize, to: usize, place: usize) {
        self.place = (self.from, self.place).min((from, place)).1;
        (self.from, self.to) = (self.from.min(from), self.to.max(to));
    }

    fn join(&mut self, other: Showing) {
        self.cover(other.from, other.to, other.place);
        self.frames.extend(other.frames);
        self.frames.sort_unstable();
        self.frames.dedup();
        other.variants.into_iter().for_each(|v| self.add(v));
    }

    /// Whether the two were read in one frame: two texts, whatever they say.
    fn beside(&self, other: &Showing) -> bool {
        let in_other = |k: &usize| other.frames.binary_search(k).is_ok();
        self.from <= other.to && other.from <= self.to && self.frames.iter().any(in_other)
    }
}

/// The times of the frames, and what follows from how near they are.
struct Times<'a>(&'a [Frame]);

impl Times<'_> {
    fn near(&self, a: usize, b: usize) -> bool {
        let (a, b) = (self.0.get(a), self.0.get(b));
        a.zip(b)
            .is_some_and(|(a, b)| a.time_ms.abs_diff(b.time_ms) <= MISSED_MS)
    }

    /// Whether a text shown in frame `a` and again in `b` may have been shown
    /// between: no frame is there, or only as many as a reading missed.
    fn joined(&self, a: usize, b: usize) -> bool {
        a.abs_diff(b) <= 1 || self.near(a, b)
    }

    /// Whether what was read in `frames` stayed on the screen so: in two
    /// running, or in one that stands for longer than a fade.
    fn stays(&self, frames: &[usize]) -> bool {
        let alone =
            |&k: &usize| !self.near(k, k + 1) && !k.checked_sub(1).is_some_and(|j| self.near(j, k));
        frames.windows(2).any(|w| w[1] - w[0] == 1) || self.0.len() > 1 && frames.iter().any(alone)
    }
}

/// The texts read in `frames`, each with its elements, as they were shown:
/// each once, in the order they appeared.
///
/// Each reading is followed on its own from frame to frame ([`follow`]), then
/// what was a slip of the engine or a piece of a longer text goes into that
/// text ([`misread`], [`whole`], [`pieces`]). A text that stayed on the
/// screen is never lost there: it is kept, or a longer one that holds its
/// words is said to be shown over its frames. Losing a text that was shown
/// is worse than writing one twice.
fn showings(read: Vec<(usize, Vec<Element>)>, frames: &[Frame], work: &mut Work) -> Vec<Showing> {
    let times = Times(frames);
    let shown = misread(follow(read, &times, work), &times, work);
    let shown = pieces(whole(shown, &times, work), &times, work);
    let mut runs = running(&shown, &times).into_iter();
    // Read once, where a frame beside it would have shown it too.
    let kept = shown.into_iter().filter(|s| {
        let runs = runs.next() == Some(true);
        let (key, k) = (s.key(), s.from);
        s.from != s.to
            || key.letters() >= ALONE_LETTERS
            || key.value() && !runs
            || !(times.near(k, k + 1) || k.checked_sub(1).is_some_and(|j| times.near(j, k)))
    });
    marks(kept.collect(), frames.len(), work)
}

/// Which of `shown` are a value that runs, a clock, a timecode or a counter:
/// another frame near its first shows another value written the same, but for
/// its figures.
fn running(shown: &[Showing], times: &Times) -> Vec<bool> {
    let written = |s: &Showing| -> Option<String> {
        let mut out = String::new();
        for c in said(&s.best().element)
            .chars()
            .filter(|c| !c.is_whitespace())
        {
            match c.is_numeric() {
                true if out.ends_with('0') => {}
                true => out.push('0'),
                false => out.push(c),
            }
        }
        s.key().value().then_some(out)
    };
    let written: Vec<Option<String>> = shown.iter().map(written).collect();
    let mut at: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for (s, w) in shown.iter().zip(&written) {
        if let Some(w) = w {
            at.entry(w).or_default().extend(&s.frames);
        }
    }
    let runs = |(s, w): (&Showing, &Option<String>)| {
        let (k, read) = (s.from, w.as_deref().and_then(|w| at.get(w)));
        let near = |f: Option<&usize>| f.is_some_and(|&f| times.near(f, k));
        s.from == s.to
            && read.is_some_and(|r| near(r.range(..k).next_back()) || near(r.range(k + 1..).next()))
    };
    shown.iter().zip(&written).map(runs).collect()
}

/// `shown` in the order they appeared.
fn in_order(mut shown: Vec<Showing>) -> Vec<Showing> {
    shown.sort_by_key(|s| (s.from, s.place));
    shown
}

/// Each text read, over the frames that read it so or with a slip
/// ([`one_text`]), in the order they appeared.
fn follow(read: Vec<(usize, Vec<Element>)>, times: &Times, work: &mut Work) -> Vec<Showing> {
    let (mut open, mut done): (Vec<Showing>, Vec<Showing>) = (Vec::new(), Vec::new());
    for (k, elements) in read {
        let (still, closed): (Vec<_>, Vec<_>) =
            open.into_iter().partition(|s| times.joined(s.to, k));
        (open, _) = (still, done.extend(closed));
        // First the texts read again as they were, so that one a letter from
        // another shown beside it is not taken for it.
        let mut others = Vec::new();
        for (place, element) in elements.into_iter().enumerate() {
            let key = Key::of(&said(&element));
            match open.iter().position(|s| s.key().same(&key)) {
                _ if key.chars.is_empty() => {}
                Some(at) => open[at].see(key, element, k),
                None => others.push((place, key, element)),
            }
        }
        for (place, key, element) in others {
            let at = (open.iter())
                .position(|s| s.key().same(&key) || s.to < k && one_text(&key, s.key(), work));
            match at {
                Some(at) => open[at].see(key, element, k),
                None => open.push(Showing::new(key, element, k, place)),
            }
        }
    }
    done.extend(open);
    in_order(done)
}

/// `shown`, in order, less what was read once in the place of a text that
/// the frames before and after show: `Jahn Smith` between two `John Smith`,
/// or `15 %` where `1.5 %` is read again. In a script whose characters are
/// words, so too what is read once right after a text that stays, with one
/// character otherwise: its last frame, misread.
fn misread(shown: Vec<Showing>, times: &Times, work: &mut Work) -> Vec<Showing> {
    let mut out: Vec<Showing> = Vec::with_capacity(shown.len());
    // Those a later one may be inside of.
    let mut around: Vec<usize> = Vec::new();
    for s in shown {
        around.retain(|&i: &usize| times.joined(out[i].to, s.from));
        let inside = !times.stays(&s.frames)
            && around.iter().any(|&i| {
                let o = &out[i];
                let (a, b) = (o.key(), s.key());
                o.from < s.from
                    && o.to > s.to
                    && !o.beside(&s)
                    && (a.chars == b.chars || s.frames.len() == 1 && misreads(b, a, work))
            });
        let last = |o: &Showing| {
            let (a, b) = (o.key(), s.key());
            o.to < s.from
                && s.frames.len() == 1
                && times.stays(&o.frames)
                && b.chars.iter().any(|c| unspaced(*c))
                && a.chars.len() == b.chars.len()
                && a.chars.iter().zip(&b.chars).filter(|(x, y)| x != y).count() == 1
        };
        let after = (around.iter().copied())
            .find(|&i| last(&out[i]) && misreads(s.key(), out[i].key(), work));
        if let Some(i) = after.filter(|_| !inside) {
            out[i].cover(s.from, s.to, s.place);
        } else if !inside {
            around.push(out.len());
            out.push(s);
        }
    }
    out
}

/// `shown`, with each text that the texts of a frame near it make up together
/// one with them: a paragraph read as one in some frames, and line by line in
/// others. Where it was read whole once, and in pieces more often, it is the
/// pieces that are kept.
fn whole(mut shown: Vec<Showing>, times: &Times, work: &mut Work) -> Vec<Showing> {
    let mut by_frame: Vec<Vec<usize>> = vec![Vec::new(); times.0.len()];
    for (i, s) in shown.iter().enumerate() {
        s.frames.iter().for_each(|&k| by_frame[k].push(i));
    }
    for i in 0..shown.len() {
        let own = shown[i].frames.clone();
        let (Some(&first), Some(&last)) = (own.first(), own.last()) else {
            continue;
        };
        // The frames that read it in pieces, with the pieces.
        let mut parts: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut walk = |frames: &mut dyn Iterator<Item = usize>| {
            let mut near = first;
            for k in frames {
                let read = own.binary_search(&k).is_ok();
                if !read && !times.joined(near, k) {
                    break;
                }
                let of = match read {
                    true => None,
                    false => made_of(i, &by_frame[k], &shown, work),
                };
                if read || of.is_some() {
                    near = k;
                }
                parts.extend(of.map(|of| (k, of)));
            }
        };
        walk(&mut (0..first).rev());
        walk(&mut (first + 1..times.0.len()));
        if times.stays(&own) || own.len() >= parts.len() {
            for (k, of) in parts {
                shown[i].cover(k, k, usize::MAX);
                for p in of {
                    let frames = &mut shown[p].frames;
                    frames.retain(|&f| f != k);
                    if let (Some(&a), Some(&b)) = (frames.first(), frames.last()) {
                        (shown[p].from, shown[p].to) = (a, b);
                    }
                }
            }
        } else {
            for p in parts.into_iter().flat_map(|(_, of)| of) {
                shown[p].cover(first, last, usize::MAX);
            }
            shown[i].frames.clear();
        }
    }
    shown.retain(|s| !s.frames.is_empty());
    in_order(shown)
}

/// The texts of `read`, what one frame shows, that are the words of the text
/// `i` one after the other, if they are all of them.
fn made_of(i: usize, read: &[usize], shown: &[Showing], work: &mut Work) -> Option<Vec<usize>> {
    let (key, mut of, mut at) = (shown[i].key(), Vec::new(), 0);
    if key.words.len() < 2 {
        return None;
    }
    while at < key.words.len() {
        let next = (read.iter())
            .filter(|p| !of.contains(*p))
            .filter_map(|&p| Some((find(shown[p].key(), key, at, Find::Running, work)?, p)))
            .max_by_key(|&(end, p)| (end, Reverse(p)))?;
        at = next.0;
        of.push(next.1);
    }
    (of.len() > 1).then_some(of)
}

/// `shown`, in order, with the pieces of a longer text that were read of it
/// while it came, went, or was read badly made one with it.
///
/// - What did not stay on the screen so ([`Times::stays`]) is such a piece:
///   a fade, a line missed.
/// - What stayed, and then became the longer text that begins with it, is
///   that text filling in: a slide, line by line. Not where it stays again
///   after it: the longer one came and went over it.
/// - What stayed otherwise is a text of its own: a title after the slide that
///   held its words, a name shown alone.
fn pieces(mut shown: Vec<Showing>, times: &Times, work: &mut Work) -> Vec<Showing> {
    let firsts: Vec<usize> = shown.iter().map(|s| s.from).collect();
    // Those before the one looked at that may still be near it.
    let mut around: Vec<usize> = Vec::new();
    for p in 0..shown.len() {
        let (from, to) = (firsts[p], shown[p].to);
        around.retain(|&w| shown[w].to >= from || times.joined(shown[w].to, from));
        let later =
            (p + 1..shown.len()).take_while(|&w| firsts[w] <= to || times.joined(to, firsts[w]));
        let mut near: Vec<(usize, usize)> = (around.iter().copied().chain(later))
            .filter(|_| work.0 > 0)
            .map(|w| {
                let s = &shown[w];
                let apart = s.from.saturating_sub(to).max(from.saturating_sub(s.to));
                (apart, w)
            })
            .collect();
        near.sort_unstable();
        for &(_, w) in &near {
            let (piece, long) = (&shown[p], &shown[w]);
            if piece.frames.is_empty() {
                break;
            }
            let fades = !times.stays(&piece.frames);
            let (n, m) = (piece.key().chars.len(), long.key().chars.len());
            // As long or longer, it is a slip of one that stays.
            let held = n < m || fades && n <= m + m / 5 && times.stays(&long.frames);
            let how = match fades {
                true => Find::Fading,
                false => Find::Scattered,
            };
            if long.frames.is_empty()
                || !held
                || piece.beside(long)
                || find(piece.key(), long.key(), 0, how, work).is_none()
            {
                continue;
            }
            // The same text, shown again once the longer one is gone.
            let again = (p + 1..shown.len())
                .take_while(|&q| firsts[q] <= long.to || times.joined(long.to, firsts[q]))
                .map(|q| &shown[q])
                .any(|s| s.from > long.to && times.stays(&s.frames) && s.key().same(piece.key()));
            if let Ok([piece, long]) = shown.get_disjoint_mut([p, w]) {
                fold(piece, long, again, times, work);
            }
        }
        around.push(p);
    }
    shown.retain(|s| !s.frames.is_empty());
    in_order(shown)
}

/// Takes the frames of `piece` that show `long`, whose words it has some of,
/// into it ([`pieces`]).
fn fold(piece: &mut Showing, long: &mut Showing, again: bool, times: &Times, work: &mut Work) {
    let stays = |frames: &[usize]| times.stays(frames);
    let before = piece.frames.partition_point(|&k| k < long.from);
    let after = piece.frames.partition_point(|&k| k <= long.to);
    let (before, within, after) = (
        piece.frames[..before].to_vec(),
        piece.frames[before..after].to_vec(),
        piece.frames[after..].to_vec(),
    );
    let comes = match (before.last(), stays(&before)) {
        (None, _) => true,
        (Some(&k), false) => times.near(k, long.from),
        (Some(&k), true) => {
            let goes_on = again || stays(&within) || stays(&after);
            let begins = |w: &mut Work| find(piece.key(), long.key(), 0, Find::Running, w);
            !goes_on && times.joined(k, long.from) && begins(work).is_some()
        }
    };
    let goes = match after.first() {
        Some(&k) => !stays(&after) && times.near(long.to, k),
        None => true,
    };
    if !comes && !goes {
        // It was there all along, and the longer one came and went. Read in
        // one frame, with less than as much again, that is no text: the
        // piece, read with what was beside it.
        let (more, n) = (long.key().chars.len(), piece.key().chars.len());
        let once = long.from == long.to && !stays(&long.frames);
        if once && more < 2 * n {
            long.frames.clear();
        }
        return;
    }
    // What it was itself shown over goes with its first and last frames.
    let mut left = Vec::new();
    if comes && !before.is_empty() {
        long.cover(piece.from, piece.from, piece.place);
    } else {
        left.extend(before);
    }
    if stays(&within) {
        left.extend(within);
    }
    if goes && !after.is_empty() {
        long.cover(piece.to, piece.to, usize::MAX);
    } else {
        left.extend(after);
    }
    if let (Some(&a), Some(&b)) = (left.first(), left.last()) {
        piece.from = if piece.frames[0] == a { piece.from } else { a };
        let last = piece.frames[piece.frames.len() - 1];
        piece.to = if last == b { piece.to } else { b };
    }
    piece.frames = left;
}

/// `shown`, a mark laid over the video one showing of it.
fn marks(shown: Vec<Showing>, frames: usize, work: &mut Work) -> Vec<Showing> {
    // The texts told apart, each with its showings.
    let mut texts: Vec<Vec<usize>> = Vec::new();
    let mut by_chars: HashMap<&[char], usize> = HashMap::new();
    for (i, s) in shown.iter().enumerate() {
        let key = s.key();
        let mut at =
            (by_chars.get(&key.chars[..]).copied()).filter(|&t| key.same(shown[texts[t][0]].key()));
        for (t, first) in texts.iter().enumerate() {
            if at.is_some() || work.0 == 0 {
                break;
            }
            at = one_text(key, shown[first[0]].key(), work).then_some(t);
        }
        match at {
            Some(t) => texts[t].push(i),
            None => {
                by_chars.entry(&key.chars).or_insert(texts.len());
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
/// kept, at the changes of picture, each before the texts that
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
        let start = frames[s.from].time_ms;
        let end = if s.to + 1 == frames.len() {
            frames[s.to].end_ms
        } else {
            frames[s.to].time_ms
        };
        let e = Element {
            time: Some(Box::new(TimeSpan::new(start, end))),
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
                time: time.map(Box::new),
                ..Element::new("doco:Figure", "", "rust", "frame")
            });
            out.extend(texts.iter().map(|t| Element {
                time: time.map(Box::new),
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
    fn one_frame_among_those_of_a_text_is_that_text_misread_to_a_fifth_of_it() {
        let among = |once: &str, text: &str| {
            let (once, text) = ([once], [text]);
            texts(&[&text, &text, &once, &text, &text, &[]])
        };
        // Four letters otherwise, of twenty, then of seventeen.
        let long = "The harbour opens today";
        assert_eq!(among("The harbour shuts today", long), [one(long, 0, 4000)]);
        let short = "The port opens today";
        let shuts = "The port shuts today";
        let got = among(shuts, short);
        assert!(got.contains(&one(shuts, 2000, 2000)), "{got:?}");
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
    fn a_decimal_mark_or_a_minus_tells_a_value_from_another() {
        for (a, b) in [
            ("Growth 1.5%", "Growth 15%"),
            ("Growth 1,5%", "Growth 15%"),
            ("Growth 1．5%", "Growth 15%"),
            ("Growth 1。5%", "Growth 15%"),
            ("Total 12.50", "Total 1,250"),
            ("Price $1,250.50", "Price $125,050"),
            ("1.5 25", "15.2 5"),
            ("-5%", "5%"),
            ("Change -5%", "Change 5%"),
            ("Change \u{2212}5%", "Change 5%"),
            ("Change －5%", "Change 5%"),
            ("Net (-5%) this year", "Net (5%) this year"),
            ("Net revenue -5%", "Net revenua 5%"),
        ] {
            for (a, b) in [(a, b), (b, a)] {
                let got = texts(&[&[a], &[a], &[a], &[b], &[b], &[b], &[]]);
                assert_eq!(got, [one(a, 0, 2000), one(b, 3000, 5000)]);
                // Nor are they one logo.
                let mut shown: Vec<&[&str]> = vec![&[]; 30];
                for (i, t) in [(0, &a), (10, &b), (20, &a)] {
                    shown[i..i + 4].fill(std::slice::from_ref(t));
                }
                assert_eq!(texts(&shown).len(), 3, "{a} {b}");
            }
        }
        // Never in two frames running, it is the other misread.
        let (a, b) = ("Growth 1.5%", "Growth 15%");
        let got = texts(&[&[a], &[b], &[a], &[b], &[a], &[]]);
        assert_eq!(got, [one(a, 0, 4000)]);
        let got = texts(&[&[a], &[b], &[b], &[a], &[]]);
        assert_eq!(got.len(), 2, "{got:?}");
    }

    #[test]
    fn a_number_read_otherwise_is_the_same_text() {
        for (a, b) in [
            ("Total 12,50", "Total 12.50"),
            ("Total 12。50", "Total 12.50"),
            ("Total 1.250", "Total 1,250"),
            ("Total 1.250", "Total 1250"),
            ("Version 1. 5", "Version 1.5"),
            ("Open at 10:30", "Open at 10.30"),
            ("Open at 10:30", "Open at 10 : 30"),
            ("Open at 10\u{2236}30", "Open at 10:30"),
            ("Open at 10:30", "Open at 1030"),
            ("April 12, 1981", "April 12 1981"),
            ("April 12, 1981", "April 12. 1981"),
            ("April 12, 1981", "April 12，1981"),
            ("April 12, 1981", "April 12,1981"),
            ("On 12.05.2020", "On 12. 05. 2020"),
            ("On 12.05.2020", "On 12052020"),
            ("Since 1998", "Since .1998"),
            ("Founded in 1998.", "Founded in 1998"),
            ("1 250 000 people", "1250000 people"),
            ("1,250,000 people", "1250000 people"),
            ("Call 06 12 34 56 78", "Call 0612345678"),
            ("Scores 1-5", "Scores 1 -5"),
            ("Scores 1 -5", "Scores 1 5"),
            ("2019 - 2020", "2019-2020"),
            ("- 5 apples", "-5 apples"),
            ("-5 apples", "5 apples"),
            ("Buy:\n-5 apples", "Buy:\n5 apples"),
            ("Gate A-5", "Gate A -5"),
            ("Gate A-5", "Gate A5"),
            ("Change [-5%]", "Change [ -5%]"),
            ("Change -5", "Change \u{2014}5"),
            ("Change -5", "Change \u{2010}5"),
            ("-5", "\u{2014}5"),
            ("Costs -$ 5", "Costs -$5"),
            ("Height 5'10", "Height 5’10"),
            ("Page 12 \u{2013} Costs", "Page 12\u{2013}Costs"),
            ("iPhone 15", "iPhone15"),
        ] {
            for (a, b) in [(a, b), (b, a)] {
                let got = texts(&[&[a], &[a], &[b], &[a], &[b], &[a], &[]]);
                let times: Vec<_> = got.iter().map(|(_, s, e)| (*s, *e)).collect();
                assert_eq!(times, [(0, 5000)], "{got:?}");
                // To the last frame that reads it, either way.
                let got = texts(&[&[a], &[a], &[b], &[]]);
                let times: Vec<_> = got.iter().map(|(_, s, e)| (*s, *e)).collect();
                assert_eq!(times, [(0, 2000)], "{got:?}");
            }
        }
        // A logo, missed now and then.
        let mut shown: Vec<&[&str]> = vec![&[]; 60];
        for i in 0..6 {
            let t: &[&str] = if i % 2 == 0 { &["4.5"] } else { &["4,5"] };
            shown[i * 10..i * 10 + 4].fill(t);
        }
        assert_eq!(texts(&shown), [one("4.5", 0, 53_000)]);
    }

    #[test]
    fn a_number_that_fills_in_or_fades_is_the_same_text() {
        for (parts, whole) in [
            (&["April 12"][..], "April 12, 1981"),
            (&["Monday at 10"], "Monday at 10:30"),
            (&["Rooms 1", "Rooms 1, 2"], "Rooms 1, 2, 3"),
            (&["Growth"], "Growth -1.5%"),
        ] {
            let mut shown: Vec<&[&str]> = parts.iter().map(std::slice::from_ref).collect();
            shown.extend([std::slice::from_ref(&whole); 3]);
            shown.extend(parts.iter().rev().map(std::slice::from_ref));
            shown.push(&[]);
            let end = 1000 * (shown.len() as u64 - 2);
            assert_eq!(texts(&shown), [one(whole, 0, end)]);
        }
    }

    #[test]
    fn two_values_read_of_one_text_are_not_counted_together() {
        // A minus read once, in a text first read without its number.
        let (short, minus) = ("Net loss this year", "Net loss this year -5%");
        let plus = "Net loss this year 5%";
        let mut shown: Vec<&[&str]> = vec![&[]; 14];
        shown[..6].fill(std::slice::from_ref(&short));
        shown[2] = std::slice::from_ref(&minus);
        shown[6..13].fill(std::slice::from_ref(&plus));
        assert_eq!(texts(&shown), [one(plus, 0, 12_000)]);
    }

    /// What is read in frames a second apart, twice three times.
    const ONE: &[(&str, &str)] = &[
        // A letter otherwise in a long word. Documented: told from no
        // misreading, so two names a letter apart are one.
        ("Martina Keller", "Martino Keller"),
        ("Global Warning", "Globa' Warning"),
        ("Les élèves français", "Les éleves francais"),
        // Spaces missed, seen or moved.
        ("SANDY MAGNUS", "SANDYMAGNUS"),
        ("SANDY MAGNUS, PILOT", "SANDYMAGNUS PILOT"),
        ("Kennedy Space Center", "KennedySpace Center"),
        ("今天北京天气非常好", "今天 北京天气非常好"),
        ("Scores 1 250", "Scores 12 50"),
        ("Open at 10:30", "Open at 1030"),
        ("Half: 1/2", "Half: 12"),
        ("Since .5", "Since 5"),
        ("Price $1,250", "Price $1250"),
        ("Price $ 5", "Price $5"),
        ("Price 5 €", "Price 5€"),
        ("Up 5 %", "Up 5%"),
        ("Up ５％", "Up 5%"),
        ("From 5 € to 10 €", "From 5€ to 10€"),
        ("-$5 off", "$5 off"),
        ("-5 apples", "5 apples"),
    ];

    /// Two texts, whichever comes first, neither the other filling in.
    const TWO: &[(&str, &str)] = &[
        // A word more, or the words of another.
        ("Allowed", "Not allowed"),
        ("Springfield", "John Smith, Mayor of Springfield"),
        (
            "Main risks",
            "Our plan covers costs, hiring, main risks and next steps",
        ),
        (
            "Next steps for spring",
            "Main risks and the next steps for spring",
        ),
        ("Harbour at Ten", "Harbour News at Ten"),
        // A short word, or the start of a long one.
        ("Male patients over 60", "Female patients over 60"),
        ("Legal in France", "Illegal in France"),
        ("Typical results", "Atypical results"),
        ("John Smith", "Joan Smith"),
        ("Iran talks", "Iraq talks"),
        ("JohnSmith", "Joan Smith"),
        ("Krankenversicherung", "Rentenversicherung"),
        ("Importbeschränkung", "Exportbeschränkung"),
        // A label.
        ("Option A", "Option B"),
        ("OptionA", "Option B"),
        ("Step 1a", "Step 1b"),
        ("Chapter XVII", "Chapter XVIII"),
        // A character that is a word, or most of one.
        ("今天北京天气非常好", "今天南京天气非常好"),
        ("今日は東京で雨が降ります", "今日は京都で雨が降ります"),
        ("カタカナのテスト", "カタカタのテスト"),
        ("第一章 はじめに", "第二章 はじめに"),
        ("서울특별시장 선거", "서울특별시민 선거"),
        ("วันนี้ฝนตกในกรุงเทพ", "วันนี้แดดออกในกรุงเทพ"),
        // A value.
        ("$500", "€500"),
        ("Price $500", "Price €500"),
        ("Price 500 $", "Price 500 €"),
        ("Price $500", "Price 500"),
        ("5%", "5"),
        ("Growth 5%", "Growth 5"),
        ("5‰", "5%"),
        ("Growth 1.5%", "Growth 15%"),
        ("Total 12.50", "Total 1,250"),
        ("Change -5%", "Change 5%"),
        ("-5%", "5%"),
        ("Step 1 of 12", "Step 2 of 12"),
    ];

    /// What begins another: filling in before it, another text after.
    const GROWS: &[(&str, &str)] = &[
        ("Harbour News", "Harbour News at Ten"),
        (
            "Our plan",
            "Our plan covers costs, hiring and the main risks",
        ),
        ("April 12", "April 12, 1981"),
        ("今天北京", "今天北京天气非常好"),
        ("第一章", "第一章 はじめに"),
    ];

    /// `(a, b)` and `(b, a)`, of each pair.
    fn both<'a>(pairs: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let swap = |&(a, b): &(&'a str, &'a str)| [(a, b), (b, a)];
        pairs.iter().flat_map(swap).collect()
    }

    #[test]
    fn the_pairs_that_stay_one_and_the_pairs_that_stay_two() {
        for (a, b) in both(ONE) {
            let got = texts(&[&[a], &[a], &[a], &[b], &[b], &[b], &[]]);
            let times: Vec<_> = got.iter().map(|(_, s, e)| (*s, *e)).collect();
            assert_eq!(times, [(0, 5000)], "{a} / {b}: {got:?}");
        }
        for (a, b) in both(TWO) {
            let got = texts(&[&[a], &[a], &[a], &[b], &[b], &[b], &[]]);
            assert_eq!(got, [one(a, 0, 2000), one(b, 3000, 5000)]);
            // Nor are they one for coming back, nor one logo.
            let got = texts(&[&[a], &[a], &[b], &[b], &[a], &[a], &[]]);
            assert!(got.contains(&one(b, 2000, 3000)), "{a} / {b}: {got:?}");
            let mut shown: Vec<&[&str]> = vec![&[]; 30];
            for (i, t) in [(0, &a), (10, &b), (20, &a)] {
                shown[i..i + 4].fill(std::slice::from_ref(t));
            }
            assert_eq!(texts(&shown).len(), 3, "{a} / {b}");
        }
        for &(a, b) in GROWS {
            let got = texts(&[&[a], &[a], &[a], &[b], &[b], &[b], &[]]);
            assert_eq!(got, [one(b, 0, 5000)]);
            let got = texts(&[&[b], &[b], &[b], &[a], &[a], &[a], &[]]);
            assert_eq!(got, [one(b, 0, 2000), one(a, 3000, 5000)]);
            // Shown again after it, it was no text filling in, however long
            // the other one was there.
            for n in [1, 2, 4, 9] {
                let mut shown: Vec<&[&str]> = vec![std::slice::from_ref(&a); 3];
                shown.resize(3 + n, std::slice::from_ref(&b));
                shown.resize(6 + n, std::slice::from_ref(&a));
                let got = texts(&shown);
                let end = 1000 * (2 + n as u64);
                let has = |t: &str, s, e| got.iter().any(|g| g.0 == t && g.1 <= s && g.2 >= e);
                assert!(has(a, 0, 2000) && has(a, end + 1000, end + 3000), "{got:?}");
                let more = b.chars().count() < 2 * a.chars().count();
                assert!(
                    got.contains(&one(b, 3000, end)) || n == 1 && more,
                    "{got:?}"
                );
            }
        }
    }

    #[test]
    fn a_piece_that_fades_is_the_text_and_one_that_stays_is_another() {
        let slide = "Our plan covers costs and revenue, hiring two engineers, main risks \
                     and the next steps for spring";
        let (risks, steps) = ("Main risks", "Next steps for spring");
        let shown: &[&[&str]] = &[
            &[slide],
            &[slide],
            &[slide],
            &[risks],
            &[risks],
            &[steps],
            &[steps],
            &[],
        ];
        let want = [
            one(slide, 0, 2000),
            one(risks, 3000, 4000),
            one(steps, 5000, 6000),
        ];
        assert_eq!(texts(shown), want);
        // Shrinking, then gone.
        let (two, last) = ("main risks and the next", "main risks");
        let got = texts(&[&[slide], &[slide], &[two], &[last], &[]]);
        assert_eq!(got, [one(slide, 0, 3000)]);
        // Cut in a word while it is written on.
        let got = texts(&[
            &["Kennedy Sp"],
            &["Kennedy Space Cen"],
            &["Kennedy Space Center"],
            &[],
        ]);
        assert_eq!(got, [one("Kennedy Space Center", 0, 2000)]);
        // Read worse as it goes; but a short word changed is another's.
        let (name, fading) = ("CHRIS FERGUSON", "CHRISLFERGCSON");
        let got = texts(&[&[name], &[name], &[fading], &[]]);
        assert_eq!(got, [one(name, 0, 2000)]);
        let got = texts(&[&[fading], &[name], &[name], &[]]);
        assert_eq!(got, [one(name, 0, 2000)]);
        let got = texts(&[&["John Smith"], &["John Smith"], &["Joan Smith"], &[]]);
        assert_eq!(
            got,
            [one("John Smith", 0, 1000), one("Joan Smith", 2000, 2000)]
        );
        // Frames far apart: each was shown for longer than a fade.
        let got = texts_every(6_000, &[&[slide], &[risks], &[]]);
        assert_eq!(got, [one(slide, 0, 0), one(risks, 6000, 6000)]);
    }

    #[test]
    fn a_text_read_whole_or_in_pieces_together_is_one() {
        let (a, b) = ("Kennedy Space Center", "Launch Complex 39A");
        let ab = "Kennedy Space Center Launch Complex 39A";
        let (whole, parts): (&[&str], &[&str]) = (&[ab], &[a, b]);
        let got = texts(&[whole, whole, whole, parts, parts, parts, &[]]);
        assert_eq!(got, [one(ab, 0, 5000)]);
        let got = texts(&[parts, parts, parts, whole, whole, whole, &[]]);
        assert_eq!(got, [one(ab, 0, 5000)]);
        // Read as one but once, they are two.
        let got = texts(&[parts, parts, parts, whole, parts, parts, &[]]);
        assert_eq!(got, [one(a, 0, 5000), one(b, 0, 5000)]);
    }

    #[test]
    fn a_text_twice_in_one_frame_is_said_once() {
        let twice: &[&str] = &["Harbour news", "Harbour news"];
        assert_eq!(texts(&[twice, twice, &[]]), [one("Harbour news", 0, 1000)]);
        assert_eq!(texts(&[twice, &[], &[]]), [one("Harbour news", 0, 0)]);
    }

    #[test]
    fn what_stays_on_the_screen_is_never_lost() {
        // Texts of few words, that hold one another and differ by little,
        // each shown for a few frames, one or two at a time.
        let words = [
            "male",
            "female",
            "legal",
            "illegal",
            "risks",
            "main",
            "5",
            "5%",
            "$5",
            "1.5",
            "15",
            "東京",
            "京都",
            "x",
            "ii",
            "Springfield",
        ];
        let mut x: u64 = 7;
        let mut next = |n: usize| {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (x >> 33) as usize % n
        };
        for _ in 0..4000 {
            let some: Vec<String> = (0..4)
                .map(|_| {
                    let n = 1 + next(4);
                    let text: Vec<&str> = (0..n).map(|_| words[next(words.len())]).collect();
                    text.join(" ")
                })
                .collect();
            let mut shown: Vec<Vec<&str>> = Vec::new();
            while shown.len() < 14 {
                let frame: Vec<&str> = (0..next(3)).map(|_| some[next(4)].as_str()).collect();
                (0..1 + next(3)).for_each(|_| shown.push(frame.clone()));
            }
            let read: Vec<&[&str]> = shown.iter().map(Vec::as_slice).collect();
            let got = texts(&read);
            for k in 1..read.len() {
                for t in read[k].iter().filter(|t| read[k - 1].contains(t)) {
                    let key = Key::of(t);
                    let (a, b) = ((k - 1) as u64 * 1000, k as u64 * 1000);
                    let holds = |g: &&(String, u64, u64)| {
                        let (said, t) = (format!(" {} ", g.0), format!(" {t} "));
                        key.same(&Key::of(&g.0)) || said.contains(&t)
                    };
                    let kept = got.iter().filter(holds).any(|g| g.1 <= a && b <= g.2);
                    assert!(kept, "{t:?} of {read:?} is not in {got:?}");
                }
            }
        }
    }

    #[test]
    fn a_short_text_one_frame_shows_and_its_neighbours_do_not_is_dropped() {
        let shown: &[&[&str]] = &[&[], &["NACA"], &[], &["47158"], &[], &["Chapter one"], &[]];
        assert_eq!(texts(shown), [one("Chapter one", 5000, 5000)]);
        // A value is no texture, however short.
        for value in ["19:45", "€1,250,000", "5 %", "$500", "1.5"] {
            assert_eq!(texts(&[&[], &[value], &[]]), [one(value, 1000, 1000)]);
        }
        // Nor is one that another frame shows too, or beside another.
        let got = texts(&[&[], &["$500", "$650"], &[]]);
        assert_eq!(got, [one("$500", 1000, 1000), one("$650", 1000, 1000)]);
        // Of two readings seen as often, the longer.
        let got = texts(&[&["Unted States"], &["United States"], &[]]);
        assert_eq!(got, [one("United States", 0, 1000)]);
        // Its neighbours too far to have shown it, it is kept.
        assert_eq!(texts_every(10_000, shown).len(), 3);
    }

    #[test]
    fn a_value_that_runs_is_no_text_and_one_that_stops_is() {
        let shown = |read: &[String]| {
            let read: Vec<[&str; 1]> = read.iter().map(|t| [&t[..]]).collect();
            let read: Vec<&[&str]> = read.iter().map(|t| &t[..]).collect();
            texts(&read)
        };
        let timer: Vec<String> = (0..60).map(|s| format!("00:{s:02}")).collect();
        assert_eq!(shown(&timer), []);
        // Its figures one more: 9:59, then 10:00.
        let clock: Vec<String> = (570..630)
            .map(|s| format!("{}:{:02}", s / 60, s % 60))
            .collect();
        assert_eq!(shown(&clock), []);
        let gains = ["9:59", "10:00", ""].map(String::from);
        assert_eq!(shown(&gains), []);
        let stamp: Vec<String> = (0..60)
            .map(|s| format!("2026-12-19 09:17:{s:02}"))
            .collect();
        assert_eq!(shown(&stamp), []);
        let price: Vec<String> = (0..20).map(|i| format!("$1{i:02}.50")).collect();
        assert_eq!(shown(&price), []);
        // Where it stops, it is read: in two frames running.
        let mut stops = timer.clone();
        stops.extend(["00:59".into(), "00:59".into(), String::new()]);
        assert_eq!(shown(&stops), [one("00:59", 59_000, 61_000)]);
        // Another kind of value beside it is its own.
        let mut read = timer;
        read[30] = "$500".into();
        assert_eq!(shown(&read), [one("$500", 30_000, 30_000)]);
    }

    #[test]
    fn the_last_frame_of_a_chinese_caption_misread_is_the_caption() {
        let (text, slip) = ("今天北京天气非常好", "今天南京天气非常好");
        assert_eq!(
            texts(&[&[text], &[text], &[slip], &[]]),
            [one(text, 0, 2000)]
        );
        // Read in two, it is another caption.
        assert_eq!(
            texts(&[&[text], &[text], &[slip], &[slip], &[]]),
            [one(text, 0, 1000), one(slip, 2000, 3000)]
        );
        // After a single frame, nothing tells which is right.
        assert_eq!(texts(&[&[text], &[slip], &[]]).len(), 2);
        let (first, second) = ("第1章 はじめに", "第2章 はじめに");
        assert_eq!(texts(&[&[first], &[first], &[second], &[]]).len(), 2);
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
        assert_eq!(got[0].time_span(), Some(TimeSpan::new(0, 3000)));
    }

    #[test]
    fn comparing_texts_is_bounded() {
        let long = |c: char| Key::of(&c.to_string().repeat(50_000));
        let mut work = Work(1000);
        assert!(!one_text(&long('a'), &long('b'), &mut work));
        assert!(!misreads(&long('a'), &long('b'), &mut work));
        assert_eq!(work.0, 1000 - 2 * COMPARED, "not begun");
        assert!(long('a').same(&long('a')));
        // Two values of the same figures are charged as any two texts are.
        let mut work = Work(1000);
        assert!(!one_text(&Key::of("by 1.5"), &Key::of("by 15"), &mut work));
        assert!(work.0 < 1000);
    }
}
