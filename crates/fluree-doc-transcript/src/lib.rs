//! Meeting transcripts and captions to DoCO-typed document elements.
//!
//! WebVTT is what Zoom and Teams export a meeting's transcript as, and what
//! most notetakers export too; SubRip (`.srt`) is the same idea from video
//! subtitling, without the header or the voice tags. Both cut speech into cues
//! of a few seconds, each under a timing line, and both are read here into
//! what was said: one `doco:Paragraph` per speaker turn, its text
//! `"<speaker>: <words>"`, with who spoke and when carried as a [`Turn`].
//!
//! The file declares the timing exactly and usually the speaker. It declares
//! nothing about turns: a caption tool cuts every few seconds, so a sentence
//! runs across cues and a turn across many. Turns are the one thing this
//! reader decides. A turn is a run of cues from one speaker with no pause
//! longer than [`PAUSE_MS`] in it, and a long one ends at a sentence once it
//! has run [`LONG_TURN_MS`].
//!
//! Like DOCX there is no geometry and nothing to escalate: `bbox` is `None`
//! and `page` is 0 throughout.

use fluree_doc_model::{Element, Turn};
use std::borrow::Cow;
use std::mem::size_of;
use std::ops::Range;

/// A silence longer than this ends a turn, even when the same speaker goes
/// on. Captions that name no speaker, as lecture and video subtitles do not,
/// would otherwise be one paragraph for the whole recording.
pub const PAUSE_MS: u64 = 2_000;

/// A turn that has run this long ends at the next cue that closes a
/// sentence. A monologue as one element gives every claim in it the same
/// start time, which locates none of them.
pub const LONG_TURN_MS: u64 = 60_000;

/// A turn that has run this long ends at the next cue, sentence or not:
/// machine captions often carry no punctuation to end one at.
pub const MAX_TURN_MS: u64 = 120_000;

/// The two caption formats this crate reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    WebVtt,
    Srt,
}

impl Format {
    /// The format of a file by its content.
    ///
    /// No file type names a transcript reliably: `.vtt` has no registered
    /// type on most systems and arrives as `application/octet-stream`. The
    /// content does. WebVTT opens with `WEBVTT` and then a space, a tab, a
    /// line break or nothing. SubRip has no header, so it is recognised by
    /// its first cue: a number alone on a line, then a timing line.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        let head = sniffed_text(bytes);
        if is_vtt(&head) {
            return Some(Self::WebVtt);
        }
        let mut lines = head.lines().map(str::trim).skip_while(|l| l.is_empty());
        let index = lines.next()?;
        let timing = lines.next()?;
        (is_digits(index) && index.len() <= 9 && parse_timing(timing).is_some())
            .then_some(Self::Srt)
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::WebVtt => "text/vtt",
            Self::Srt => "application/x-subrip",
        }
    }

    /// The `provenance` and `evidence` every element from this format carries.
    pub fn tag(self) -> &'static str {
        match self {
            Self::WebVtt => "vtt",
            Self::Srt => "srt",
        }
    }
}

#[derive(Debug)]
pub enum TranscriptError {
    /// `parse_vtt` was given text that does not open with `WEBVTT`.
    NoHeader,
    /// Nothing in the file is a caption cue.
    NoCues,
}

impl std::fmt::Display for TranscriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoHeader => write!(f, "not a WebVTT file: it does not open with WEBVTT"),
            Self::NoCues => write!(f, "no caption cues: not a WebVTT or SubRip file"),
        }
    }
}

impl std::error::Error for TranscriptError {}

/// Parse a transcript file's bytes, WebVTT or SubRip, into document elements
/// in the order they were spoken.
///
/// A WebVTT file with no cues is not an error: it yields no elements, which
/// is what it holds. SubRip has no header to tell an empty file from some
/// other text, so a file with no cues at all is [`TranscriptError::NoCues`].
pub fn parse(bytes: &[u8]) -> Result<Vec<Element>, TranscriptError> {
    let text = decode(bytes);
    if is_vtt(&text) {
        parse_vtt(&text)
    } else {
        parse_srt(&text)
    }
}

/// Parse WebVTT text.
pub fn parse_vtt(text: &str) -> Result<Vec<Element>, TranscriptError> {
    let (notes, cues) = vtt_cues(text)?;
    Ok(assemble(notes, cues, Format::WebVtt))
}

/// WebVTT text's notes before its first cue, and its cues.
fn vtt_cues(text: &str) -> Result<(Vec<String>, Vec<Cue>), TranscriptError> {
    let text = normalise(text);
    if !is_vtt(&text) {
        return Err(TranscriptError::NoHeader);
    }
    let blocks = blocks(&text);
    let mut notes: Vec<String> = Vec::new();
    let mut cues: Vec<Cue> = Vec::new();
    // The first block is the header, `WEBVTT` and any header lines under it.
    // A cue written straight under it, with no blank line, is still a cue.
    if let Some(at) = blocks[0].iter().position(|l| parse_timing(l).is_some()) {
        read_block(&blocks[0][at..], &mut cues);
    }
    for block in &blocks[1..] {
        let first = block[0];
        if keyword(first, "NOTE") {
            // Before the first cue a note describes the recording, and it is
            // where notetakers put the meeting's title and date: the only
            // place the date appears. Among the cues a note is about a cue
            // (a confidence score, an editor's remark) and is not speech.
            if cues.is_empty() {
                let note = note_text(block);
                if !note.is_empty() {
                    notes.push(note);
                }
            }
            continue;
        }
        if keyword(first, "STYLE") || keyword(first, "REGION") {
            continue;
        }
        read_block(block, &mut cues);
    }
    Ok((notes, cues))
}

/// Parse SubRip text.
pub fn parse_srt(text: &str) -> Result<Vec<Element>, TranscriptError> {
    Ok(assemble(Vec::new(), srt_cues(text)?, Format::Srt))
}

/// SubRip text's cues: [`TranscriptError::NoCues`] where there is none.
fn srt_cues(text: &str) -> Result<Vec<Cue>, TranscriptError> {
    let text = normalise(text);
    let mut cues: Vec<Cue> = Vec::new();
    for block in blocks(&text) {
        read_block(&block, &mut cues);
    }
    if cues.is_empty() {
        return Err(TranscriptError::NoCues);
    }
    Ok(cues)
}

/// A WebVTT or SubRip file's cues as captions, in the file's order, each
/// with its text as the file has it, markup and all: what a caller reads
/// as a recording's subtitles and groups as a container's text track is
/// grouped ([`caption_turns_within`]), so that a subtitle file and a track
/// holding the same cues give the same turns. The file's own reading
/// ([`parse`]) differs in two ways: a dash opening a line marks another
/// voice here, and the notes before the first cue, which describe a
/// meeting's transcript, are not read, as a track has none.
pub fn captions(bytes: &[u8]) -> Result<(Format, Vec<Caption>), TranscriptError> {
    let text = decode(bytes);
    let (format, cues) = if is_vtt(&text) {
        (Format::WebVtt, vtt_cues(&text)?.1)
    } else {
        (Format::Srt, srt_cues(&text)?)
    };
    let captions = cues
        .into_iter()
        .map(|c| Caption {
            start_ms: c.start,
            end_ms: c.end,
            text: c.payload,
        })
        .collect();
    Ok((format, captions))
}

/// A cue as the file states it: its timing and its payload, markup and all.
struct Cue {
    start: u64,
    end: u64,
    payload: String,
    /// The source marks this cue as another voice taking over.
    opens: bool,
    /// The place of what the cue was read from among what was given: the
    /// caption, for [`caption_turns_within`], whose cues a change of voice
    /// can cut one caption into; the cue itself, for a file.
    source: usize,
}

/// A caption read out of something that is not a caption file: a media
/// asset's caption track, a player's export. The same thing a cue is, a few
/// seconds of speech under a timing, arriving without the file around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caption {
    /// Milliseconds from the start of the recording.
    pub start_ms: u64,
    pub end_ms: u64,
    /// The words, with whatever markup the source left in them.
    pub text: String,
}

/// Group captions into speaker turns, the way a caption file's cues are:
/// `(turn, text)` in the order spoken.
///
/// Broadcast captions name no speaker. What they mark is the change of one:
/// a line opening with a dash is another voice, the convention of subtitling
/// since before there were files to put it in. The dash is that mark and not
/// a word, so it opens a turn and is left out of the text. The mark may open
/// any line of a caption: `Are you coming?` over `- Yes.` is two voices in
/// one caption, and the second opens its turn there, under the caption's
/// timing.
///
/// Captions are taken in the order given. A caller that holds them by track
/// position sorts them by start first.
pub fn caption_turns(captions: &[Caption]) -> Vec<(Turn, String)> {
    unbounded(|meter| caption_turns_within(captions, meter))
}

/// Group captions into speaker turns ([`caption_turns`]), asking `meter`
/// before every block of memory the grouping allocates and telling it of
/// every block it frees: for a caller that bounds what it holds, so that a
/// caption shaped to cost far more than its length (a voice tag every few
/// bytes, a word of one letter) is refused as it grows, not after.
///
/// When the grouping returns, what the meter was told is still held is the
/// turns returned, at their capacities. When the meter refuses a block, the
/// grouping stops there and returns [`Refused`], having freed what it held
/// and told the meter of each block: what the meter was told is still held
/// is then nothing, and a meter shared with other work goes on counting
/// that work alone.
pub fn caption_turns_within(
    captions: &[Caption],
    meter: &mut dyn Meter,
) -> Result<Vec<(Turn, String)>, Refused> {
    grouped(captions, meter, |turn, text, _| (turn, text))
}

/// Group captions into speaker turns ([`caption_turns`]), each with the
/// captions it was assembled from: `(turn, text, captions)`, `captions` the
/// range of `captions` given that its words were read from, the ones a
/// rolling caption repeated among them.
///
/// For a caller that places a turn in its source by what it was read from,
/// not by its times: a turn's times are not its identity, since a change
/// of voice inside one caption makes two turns under one timing, each with
/// the same range. Turns are in the order spoken, and their ranges in the
/// order of `captions`, never overlapping but at such a caption.
///
/// With no bound: [`caption_turn_spans_within`] past any.
pub fn caption_turn_spans(captions: &[Caption]) -> Vec<(Turn, String, Range<usize>)> {
    unbounded(|meter| caption_turn_spans_within(captions, meter))
}

/// [`caption_turn_spans`], asking `meter` before every block the grouping
/// allocates and telling it of every block it frees, as
/// [`caption_turns_within`] does: what the meter was told is still held
/// when it returns is the turns returned, ranges and all, at their
/// capacities.
pub fn caption_turn_spans_within(
    captions: &[Caption],
    meter: &mut dyn Meter,
) -> Result<Vec<(Turn, String, Range<usize>)>, Refused> {
    grouped(captions, meter, |turn, text, from| (turn, text, from))
}

/// Captions grouped into turns, each made by `made` from the turn, its
/// text and the range of the captions it was read from: what
/// [`caption_turns_within`] and [`caption_turn_spans_within`] share, each
/// keeping what it returns, so that neither holds a list it does not.
fn grouped<T: Hold>(
    captions: &[Caption],
    meter: &mut dyn Meter,
    made: impl Fn(Turn, String, Range<usize>) -> T,
) -> Result<Vec<T>, Refused> {
    let mut cues: Vec<Cue> = Vec::new();
    for (source, c) in captions.iter().enumerate() {
        // The caption's lines, cut where a line opens with the mark.
        let mut open: Option<Cue> = None;
        for line in c.text.lines() {
            let (opens, line) = match change_of_voice(line) {
                Some(rest) => (true, rest),
                None => (false, line),
            };
            match open.as_mut() {
                Some(cue) if !opens => {
                    let appended = append(meter, &mut cue.payload, "\n")
                        .and_then(|()| append(meter, &mut cue.payload, line));
                    or_give_back!(meter, appended, open, cues);
                }
                _ => {
                    if let Some(cue) = open.take() {
                        or_give_back!(meter, push(meter, &mut cues, cue), cues);
                    }
                    let payload = or_give_back!(meter, copy(meter, line), cues);
                    open = Some(Cue {
                        start: c.start_ms,
                        end: c.end_ms,
                        payload,
                        opens,
                        source,
                    });
                }
            }
        }
        if let Some(cue) = open {
            or_give_back!(meter, push(meter, &mut cues, cue), cues);
        }
    }
    let pieces = or_give_back!(meter, pieces(&cues, meter), cues);
    cues.give_back(meter);
    turns(pieces, meter, made)
}

/// A stretch of speech whose speaker is already known, or known to be
/// unknown: a model's transcription of a recording, which names a voice
/// per stretch rather than marking where one changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utterance {
    /// As the source names them; `None` where it names no one.
    pub speaker: Option<String>,
    /// Milliseconds from the start of the recording.
    pub start_ms: u64,
    pub end_ms: u64,
    /// The words, plain text: no markup is read in them, and no label or
    /// dash in them is taken for a speaker.
    pub text: String,
}

/// Group utterances into speaker turns as a caption file's cues are
/// ([`caption_turns`]): `(turn, text)` in the order given, text
/// `"<speaker>: <words>"`, an utterance continuing the turn before it when
/// the same speaker goes on within [`PAUSE_MS`], a turn ending at a
/// sentence past [`LONG_TURN_MS`] and at any utterance past
/// [`MAX_TURN_MS`]. The speaker is the utterance's, never read from its
/// words, and an utterance without one is nobody's, not whoever spoke
/// before. Utterances are taken in the order given: a caller sorts them by
/// start first.
pub fn utterance_turns(utterances: &[Utterance]) -> Vec<(Turn, String)> {
    unbounded(|meter| {
        let mut pieces = Vec::with_capacity(utterances.len());
        for (source, u) in utterances.iter().enumerate() {
            let words = collapse(&u.text, meter)?;
            meter.allocate(size_of::<String>())?;
            pieces.push(Piece {
                start: u.start_ms,
                end: u.end_ms.max(u.start_ms),
                speaker: u.speaker.clone(),
                // Named or not, the speaker is stated: no label in the
                // words stands for it, and nobody's speech is not the last
                // speaker's.
                voiced: true,
                opens: false,
                lines: vec![words],
                source,
            });
        }
        turns(pieces, meter, |turn, text, _| (turn, text))
    })
}

/// What a caller lets [`caption_turns_within`] hold: asked before each block
/// of memory it allocates, and told of each it frees.
///
/// A block is given as the bytes asked of the allocator (a string's
/// capacity, a list's capacity times the size of its items); what the
/// allocator adds to a block is the meter's to count. A block is freed at
/// the size it was allocated at, so a meter that adds what it is asked for
/// and takes away what it is told of holds, at every moment, what the
/// grouping holds.
pub trait Meter {
    /// A block of `bytes` is about to be allocated. Refusing it stops the
    /// grouping: the block is not allocated, and is never freed.
    fn allocate(&mut self, bytes: usize) -> Result<(), Refused>;
    /// A block of `bytes`, allocated after [`Meter::allocate`] allowed it,
    /// has been freed.
    fn free(&mut self, bytes: usize);
}

/// A [`Meter`] refused a block: grouping the captions would hold more than
/// it allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("grouping the captions into turns takes more memory than allowed")
    }
}

impl std::error::Error for Refused {}

/// The meter of a caller that bounds nothing: a caption file, read whole.
struct Unbounded;

impl Meter for Unbounded {
    fn allocate(&mut self, _: usize) -> Result<(), Refused> {
        Ok(())
    }

    fn free(&mut self, _: usize) {}
}

/// What `f` returns with nothing bounding it.
fn unbounded<T>(f: impl FnOnce(&mut dyn Meter) -> Result<T, Refused>) -> T {
    f(&mut Unbounded).unwrap_or_else(|Refused| unreachable!("an unbounded meter refuses nothing"))
}

/// What the grouping holds, given back on the way out of a refusal: freed,
/// each of its blocks told to the meter at the size it was allocated at.
trait Hold {
    fn give_back(self, meter: &mut dyn Meter);
}

impl Hold for String {
    fn give_back(self, meter: &mut dyn Meter) {
        release(meter, self);
    }
}

impl Hold for Cow<'_, str> {
    fn give_back(self, meter: &mut dyn Meter) {
        release_cow(meter, self);
    }
}

impl<T: Hold> Hold for Option<T> {
    fn give_back(self, meter: &mut dyn Meter) {
        if let Some(held) = self {
            held.give_back(meter);
        }
    }
}

/// A list: its block, then what each item holds.
impl<T: Hold> Hold for Vec<T> {
    fn give_back(self, meter: &mut dyn Meter) {
        meter.free(self.capacity() * size_of::<T>());
        for item in self {
            item.give_back(meter);
        }
    }
}

/// What is left of a list being taken apart: what each item left holds.
/// Its block is the caller's to give back ([`Block`]), at the capacity
/// the list had.
impl<T: Hold> Hold for std::vec::IntoIter<T> {
    fn give_back(self, meter: &mut dyn Meter) {
        for item in self {
            item.give_back(meter);
        }
    }
}

/// A block whose owner is gone or going: its size, as it was allocated.
struct Block(usize);

impl Hold for Block {
    fn give_back(self, meter: &mut dyn Meter) {
        meter.free(self.0);
    }
}

impl Hold for Cue {
    fn give_back(self, meter: &mut dyn Meter) {
        self.payload.give_back(meter);
    }
}

impl Hold for Piece {
    fn give_back(self, meter: &mut dyn Meter) {
        self.speaker.give_back(meter);
        self.lines.give_back(meter);
    }
}

impl Hold for Said {
    fn give_back(self, meter: &mut dyn Meter) {
        self.voice.give_back(meter);
        self.lines.give_back(meter);
    }
}

impl Hold for Open {
    fn give_back(self, meter: &mut dyn Meter) {
        self.speaker.give_back(meter);
        self.words.give_back(meter);
    }
}

impl Hold for (Turn, String) {
    fn give_back(self, meter: &mut dyn Meter) {
        self.0.speaker.give_back(meter);
        self.1.give_back(meter);
    }
}

impl Hold for (Turn, String, Range<usize>) {
    fn give_back(self, meter: &mut dyn Meter) {
        self.0.speaker.give_back(meter);
        self.1.give_back(meter);
    }
}

/// What `$result` holds when it is `Ok`; when the meter refused, the
/// grouping's way out: each of `$held` given back, in order, and
/// [`Refused`] returned. `$held` names what the grouping holds at that
/// point and the call did not take; a call that takes something gives it
/// back itself.
macro_rules! or_give_back {
    ($meter:expr, $result:expr $(, $held:expr)* $(,)?) => {
        match $result {
            Ok(value) => value,
            Err(Refused) => {
                $(Hold::give_back($held, $meter);)*
                return Err(Refused);
            }
        }
    };
}
use or_give_back;

/// A string of `capacity` bytes, allowed by `meter` first.
fn new_string(meter: &mut dyn Meter, capacity: usize) -> Result<String, Refused> {
    meter.allocate(capacity)?;
    Ok(String::with_capacity(capacity))
}

/// `s` copied into a string of its length.
fn copy(meter: &mut dyn Meter, s: &str) -> Result<String, Refused> {
    let mut out = new_string(meter, s.len())?;
    out.push_str(s);
    Ok(out)
}

/// Free `s`, telling `meter`.
fn release(meter: &mut dyn Meter, s: String) {
    meter.free(s.capacity());
}

/// Free what a [`Cow`] owns, telling `meter`.
fn release_cow(meter: &mut dyn Meter, s: Cow<'_, str>) {
    if let Cow::Owned(s) = s {
        release(meter, s);
    }
}

/// Free `lines`, its strings and its block, telling `meter`.
fn release_lines(meter: &mut dyn Meter, lines: Vec<String>) {
    meter.free(lines.capacity() * size_of::<String>());
    for l in lines {
        release(meter, l);
    }
}

/// Append `add` to `s`, growing it as a string grows (to twice its
/// capacity, or to what it must hold when that is more), the new block
/// allowed by `meter` first. Both blocks are held while the bytes move.
fn append(meter: &mut dyn Meter, s: &mut String, add: &str) -> Result<(), Refused> {
    let needed = s.len() + add.len();
    if needed > s.capacity() {
        let old = s.capacity();
        let grown = needed.max(2 * old);
        meter.allocate(grown)?;
        s.reserve_exact(grown - s.len());
        meter.free(old);
    }
    s.push_str(add);
    Ok(())
}

/// Push `item` onto `list`, growing it as a list grows (to twice its
/// capacity, four items at least), the new block allowed by `meter` first.
/// Refused, `item` is given back.
fn push<T: Hold>(meter: &mut dyn Meter, list: &mut Vec<T>, item: T) -> Result<(), Refused> {
    if list.len() == list.capacity() {
        let old = list.capacity();
        let grown = (2 * old).max(4);
        or_give_back!(meter, meter.allocate(grown * size_of::<T>()), item);
        list.reserve_exact(grown - list.len());
        meter.free(old * size_of::<T>());
    }
    list.push(item);
    Ok(())
}

/// The words after a leading dash that marks a change of voice, if `text`
/// opens with one.
///
/// A dash followed by a digit is a negative number and one followed by
/// another dash is a rule, so neither is a mark.
fn change_of_voice(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let rest = text.strip_prefix(['-', '\u{2013}', '\u{2014}'])?;
    let next = rest.trim_start().chars().next()?;
    (!next.is_ascii_digit() && !matches!(next, '-' | '\u{2013}' | '\u{2014}'))
        .then(|| rest.trim_start())
}

/// What one voice said within a cue. A cue is usually one piece; a cue that
/// tags two voices is two, sharing its timing.
struct Piece {
    start: u64,
    end: u64,
    speaker: Option<String>,
    /// The speaker came from a voice tag rather than a label in the text.
    voiced: bool,
    /// Another voice takes over here, whoever it is.
    opens: bool,
    lines: Vec<String>,
    /// What its cue was read from ([`Cue::source`]).
    source: usize,
}

/// Read the cues in one blank-line-separated block into `cues`.
fn read_block(block: &[&str], cues: &mut Vec<Cue>) {
    let timings: Vec<(usize, (u64, u64))> = block
        .iter()
        .enumerate()
        .filter_map(|(i, l)| parse_timing(l).map(|t| (i, t)))
        .collect();
    if timings.is_empty() {
        // Text with no timing line, following a cue, is the rest of that
        // cue split off by a stray blank line. Dropping it would drop speech.
        if let Some(prev) = cues.last_mut() {
            for l in block {
                prev.payload.push('\n');
                prev.payload.push_str(l);
            }
        }
        return;
    }
    // Whatever precedes the first timing line is the cue's identifier.
    for (k, &(at, (start, end))) in timings.iter().enumerate() {
        let mut stop = timings.get(k + 1).map_or(block.len(), |&(next, _)| next);
        // Two cues run together without a blank line: the line above the
        // second timing is its identifier when it looks like one.
        if stop < block.len() && stop > at + 1 && is_identifier(block[stop - 1]) {
            stop -= 1;
        }
        cues.push(Cue {
            start,
            end,
            payload: block[at + 1..stop].join("\n"),
            opens: false,
            source: cues.len(),
        });
    }
}

/// Turn the file's cues into elements: preamble notes first, then one
/// paragraph per speaker turn.
fn assemble(notes: Vec<String>, cues: Vec<Cue>, format: Format) -> Vec<Element> {
    let turns = unbounded(|meter| turns(pieces(&cues, meter)?, meter, |t, s, _| (t, s)));
    let mut out: Vec<Element> = notes
        .into_iter()
        .map(|n| element(n, None, format))
        .collect();
    for (turn, text) in turns {
        out.push(element(text, Some(turn), format));
    }
    for (i, e) in out.iter_mut().enumerate() {
        e.id = format!("elem-{:05}", i + 1);
    }
    out
}

/// Each cue's speech as pieces, with speakers resolved and rolling-caption
/// repeats removed.
fn pieces(cues: &[Cue], meter: &mut dyn Meter) -> Result<Vec<Piece>, Refused> {
    let mut out: Vec<Piece> = Vec::new();
    // The last line of the previous piece as the file has it, for the
    // repeat check below.
    let mut previous: Option<String> = None;
    for cue in cues {
        let said = or_give_back!(meter, voices(&cue.payload, meter), previous, out);
        let block = said.capacity() * size_of::<Said>();
        let mut said = said.into_iter();
        let mut nth = 0;
        while let Some(this) = said.next() {
            let mut lines = this.lines;
            let last = match lines.last() {
                Some(l) => Some(or_give_back!(
                    meter,
                    copy(meter, l),
                    lines,
                    this.voice,
                    said,
                    Block(block),
                    previous,
                    out
                )),
                None => None,
            };
            // Rolling captions (auto-generated video subtitles) scroll: each
            // cue repeats the line before it above the new one, and a cue a
            // few milliseconds long holds the repeated line alone. Read as
            // is, every line of speech appears two or three times. Only the
            // scrolling shape qualifies, so a speaker who says "Yes." twice
            // in two ordinary cues is heard twice.
            let scrolls = lines.len() > 1 || cue.end.saturating_sub(cue.start) < 100;
            if scrolls && previous.is_some() && lines.first() == previous.as_ref() {
                release(meter, lines.remove(0));
            }
            if let Some(gone) = std::mem::replace(&mut previous, last) {
                release(meter, gone);
            }
            let piece = Piece {
                start: cue.start,
                end: cue.end,
                voiced: this.voice.is_some(),
                speaker: this.voice,
                opens: cue.opens && nth == 0,
                lines,
                source: cue.source,
            };
            or_give_back!(
                meter,
                push(meter, &mut out, piece),
                said,
                Block(block),
                previous,
                out
            );
            nth += 1;
        }
        meter.free(block);
    }
    if let Some(gone) = previous {
        release(meter, gone);
    }
    or_give_back!(meter, resolve_labels(&mut out, meter), out);
    Ok(out)
}

/// Take `Name: ` prefixes that label a speaker out of the text and into
/// `speaker`, for pieces no voice tag named.
///
/// Zoom and most notetakers write the speaker into the cue text. What looks
/// like a label is accepted when the same label starts at least two cues
/// (people speak more than once, and an interjection with a colon in it
/// rarely recurs word for word), when it is a numbered label like
/// `Speaker 2`, or when it is two to four capitalised words, which is the
/// shape of a name heard once.
fn resolve_labels(pieces: &mut [Piece], meter: &mut dyn Meter) -> Result<(), Refused> {
    // The label opening a piece no voice tag named.
    fn label(p: &Piece) -> Option<&str> {
        let line = p.lines.first().filter(|_| p.speaker.is_none())?;
        split_label(line).map(|(name, _)| name)
    }
    let n = pieces.iter().filter(|p| label(p).is_some()).count();
    // The labels, sorted, to count how many pieces each opens: borrowed
    // from the pieces, so the count copies no name.
    meter.allocate(n * size_of::<&str>())?;
    let mut names: Vec<&str> = Vec::with_capacity(n);
    names.extend(pieces.iter().filter_map(label));
    names.sort_unstable();
    let seen =
        |name: &str| names.partition_point(|n| *n <= name) - names.partition_point(|n| *n < name);
    // The pieces whose label is taken for their speaker.
    or_give_back!(
        meter,
        meter.allocate(n * size_of::<usize>()),
        Block(names.capacity() * size_of::<&str>())
    );
    let mut taken: Vec<usize> = Vec::with_capacity(n);
    for (at, p) in pieces.iter().enumerate() {
        if label(p).is_some_and(|name| accepted(name, seen(name))) {
            taken.push(at);
        }
    }
    meter.free(names.capacity() * size_of::<&str>());
    drop(names);
    for &at in &taken {
        let p = &mut pieces[at];
        let Some((name, rest)) = p.lines.first().and_then(|l| split_label(l)) else {
            continue;
        };
        let block = Block(taken.capacity() * size_of::<usize>());
        let name = or_give_back!(meter, copy(meter, name), block);
        let rest = or_give_back!(meter, copy(meter, rest), name, block);
        p.speaker = Some(name);
        if rest.is_empty() {
            release(meter, rest);
            release(meter, p.lines.remove(0));
        } else {
            release(meter, std::mem::replace(&mut p.lines[0], rest));
        }
    }
    meter.free(taken.capacity() * size_of::<usize>());
    Ok(())
}

/// Group pieces into turns, in order: each made by `made` from the turn,
/// its text and the range of the sources its pieces were read from.
fn turns<T: Hold>(
    pieces: Vec<Piece>,
    meter: &mut dyn Meter,
    made: impl Fn(Turn, String, Range<usize>) -> T,
) -> Result<Vec<T>, Refused> {
    // A file that tags voices tags every cue whose speaker it knows, so an
    // untagged cue there has no known speaker. A file that labels speakers
    // in the text may label only where the speaker changes, so there an
    // unlabelled cue continues whoever was speaking.
    let inherit = !pieces.iter().any(|p| p.voiced);

    let block = pieces.capacity() * size_of::<Piece>();
    let mut out = Vec::new();
    let mut cur: Option<Open> = None;
    let mut pieces = pieces.into_iter();
    while let Some(p) = pieces.next() {
        let words = or_give_back!(
            meter,
            joined(&p.lines, meter),
            p,
            pieces,
            Block(block),
            cur,
            out
        );
        release_lines(meter, p.lines);
        let Some(c) = cur.as_mut() else {
            cur = Some(Open::new(p.speaker, p.start, p.end, words, p.source));
            continue;
        };
        let gap = p.start.saturating_sub(c.end);
        let speaker = match p.speaker {
            Some(s) => Some(s),
            // Another voice is not whoever was speaking, whoever it is.
            None if inherit && gap <= PAUSE_MS && !p.opens => match &c.speaker {
                Some(s) => Some(or_give_back!(
                    meter,
                    copy(meter, s),
                    words,
                    pieces,
                    Block(block),
                    cur,
                    out
                )),
                None => None,
            },
            None => None,
        };
        let ran = c.end.saturating_sub(c.start);
        let continues = !p.opens
            && speaker == c.speaker
            && gap <= PAUSE_MS
            && ran < MAX_TURN_MS
            && !(ran >= LONG_TURN_MS && ends_sentence(&c.words));
        // A piece with nothing new in it, a rolling caption's repeat, belongs
        // to the turn it repeats and never opens one.
        if continues || (words.is_empty() && speaker.is_none()) {
            or_give_back!(
                meter,
                c.push(&words, p.end, p.source, meter),
                words,
                speaker,
                pieces,
                Block(block),
                cur,
                out
            );
            release(meter, words);
            if let Some(s) = speaker {
                release(meter, s);
            }
            continue;
        }
        if let Some(c) = cur.take() {
            let finished = c.finish(meter);
            if let Some((turn, text, from)) =
                or_give_back!(meter, finished, words, speaker, pieces, Block(block), out)
            {
                or_give_back!(
                    meter,
                    push(meter, &mut out, made(turn, text, from)),
                    words,
                    speaker,
                    pieces,
                    Block(block),
                    out
                );
            }
        }
        cur = Some(Open::new(speaker, p.start, p.end, words, p.source));
    }
    if let Some(c) = cur {
        let finished = c.finish(meter);
        if let Some((turn, text, from)) = or_give_back!(meter, finished, Block(block), out) {
            let turn = made(turn, text, from);
            or_give_back!(meter, push(meter, &mut out, turn), Block(block), out);
        }
    }
    meter.free(block);
    Ok(out)
}

/// `lines` joined by a space, in a string of that length.
fn joined(lines: &[String], meter: &mut dyn Meter) -> Result<String, Refused> {
    let len = lines
        .iter()
        .map(|l| l.len() + 1)
        .sum::<usize>()
        .saturating_sub(1);
    let mut out = new_string(meter, len)?;
    for l in lines {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(l);
    }
    Ok(out)
}

/// A turn being built.
struct Open {
    speaker: Option<String>,
    start: u64,
    end: u64,
    words: String,
    /// The sources its pieces were read from ([`Cue::source`]).
    sources: Range<usize>,
}

impl Open {
    fn new(speaker: Option<String>, start: u64, end: u64, words: String, source: usize) -> Self {
        Open {
            speaker,
            start,
            end,
            words,
            sources: source..source + 1,
        }
    }

    fn push(
        &mut self,
        words: &str,
        end: u64,
        source: usize,
        meter: &mut dyn Meter,
    ) -> Result<(), Refused> {
        self.sources.end = self.sources.end.max(source + 1);
        if !words.is_empty() {
            if !self.words.is_empty() {
                append(meter, &mut self.words, " ")?;
            }
            append(meter, &mut self.words, words)?;
        }
        self.end = self.end.max(end);
        Ok(())
    }

    /// The finished turn, its text and its sources, or nothing when no
    /// words were said in it: a cue holding only a speaker label opens a
    /// turn and fills none. Refused, the turn is given back.
    fn finish(
        self,
        meter: &mut dyn Meter,
    ) -> Result<Option<(Turn, String, Range<usize>)>, Refused> {
        if self.words.is_empty() {
            release(meter, self.words);
            if let Some(s) = self.speaker {
                release(meter, s);
            }
            return Ok(None);
        }
        let text = match &self.speaker {
            Some(s) => {
                let len = s.len() + 2 + self.words.len();
                let mut text = or_give_back!(meter, new_string(meter, len), self);
                text.push_str(s);
                text.push_str(": ");
                text.push_str(&self.words);
                release(meter, self.words);
                text
            }
            None => self.words,
        };
        Ok(Some((
            Turn::new(self.speaker, self.start, self.end),
            text,
            self.sources,
        )))
    }
}

fn element(text: String, turn: Option<Turn>, format: Format) -> Element {
    Element {
        turn,
        ..Element::new("doco:Paragraph", text, format.tag(), format.tag())
    }
}

/// What each voice in a cue said, as cleaned lines.
struct Said {
    voice: Option<String>,
    lines: Vec<String>,
}

/// Split a cue payload by voice and strip its markup.
///
/// `<v Ada Park>` opens a voice and `</v>` closes it; every other tag (class,
/// italic, bold, underline, ruby, language, an inline timestamp, SubRip's
/// `<font>`) styles the words and is not one of them.
fn voices(payload: &str, meter: &mut dyn Meter) -> Result<Vec<Said>, Refused> {
    let mut out: Vec<Said> = Vec::new();
    let mut voice: Option<String> = None;
    let mut text = String::new();
    let mut rest = payload;
    while let Some(lt) = rest.find('<') {
        or_give_back!(
            meter,
            append(meter, &mut text, &rest[..lt]),
            text,
            voice,
            out
        );
        let after = &rest[lt + 1..];
        // A `<` that opens no tag is a stray character, kept as text.
        let opens = after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '/');
        let Some(gt) = after.find('>').filter(|_| opens) else {
            or_give_back!(meter, append(meter, &mut text, "<"), text, voice, out);
            rest = after;
            continue;
        };
        let tag = &after[..gt];
        rest = &after[gt + 1..];
        let next = if let Some(name) = voice_open(tag) {
            match name {
                Some(name) => or_give_back!(meter, voice_name(name, meter), text, voice, out),
                None => None,
            }
        } else if tag.trim() == "/v" {
            None
        } else {
            continue;
        };
        or_give_back!(
            meter,
            flush(&mut out, &voice, &mut text, meter),
            next,
            text,
            voice,
            out
        );
        if let Some(gone) = std::mem::replace(&mut voice, next) {
            release(meter, gone);
        }
    }
    or_give_back!(meter, append(meter, &mut text, rest), text, voice, out);
    or_give_back!(
        meter,
        flush(&mut out, &voice, &mut text, meter),
        text,
        voice,
        out
    );
    if let Some(gone) = voice {
        release(meter, gone);
    }
    Ok(out)
}

/// What `voice` said in `text`, as a [`Said`] onto `out` when it holds any
/// words; `text` is emptied and its block freed, refused or not.
fn flush(
    out: &mut Vec<Said>,
    voice: &Option<String>,
    text: &mut String,
    meter: &mut dyn Meter,
) -> Result<(), Refused> {
    let text = std::mem::take(text);
    let lines = or_give_back!(meter, clean_lines(&text, meter), text);
    release(meter, text);
    if lines.is_empty() {
        release_lines(meter, lines);
        return Ok(());
    }
    let voice = match voice {
        Some(v) => Some(or_give_back!(meter, copy(meter, v), lines)),
        None => None,
    };
    push(meter, out, Said { voice, lines })
}

/// The name a voice tag opens, as written, if `tag` is one: `v Ada Park` or
/// `v.loud Ada Park`, where the classes come before the name. `Some(None)`
/// for a tag that names no one.
fn voice_open(tag: &str) -> Option<Option<&str>> {
    let rest = tag.strip_prefix('v')?;
    if !(rest.is_empty() || rest.starts_with(['.', ' ', '\t'])) {
        return None;
    }
    Some(rest.split_once([' ', '\t']).map(|(_, name)| name))
}

/// A voice's name as written in its tag, read: references decoded and
/// whitespace collapsed. None when that leaves nothing.
fn voice_name(name: &str, meter: &mut dyn Meter) -> Result<Option<String>, Refused> {
    let decoded = decode_entities(name, meter)?;
    let name = or_give_back!(meter, collapse(&decoded, meter), decoded);
    release_cow(meter, decoded);
    if name.is_empty() {
        release(meter, name);
        return Ok(None);
    }
    Ok(Some(name))
}

/// Markup-free text as non-empty lines, whitespace collapsed.
fn clean_lines(text: &str, meter: &mut dyn Meter) -> Result<Vec<String>, Refused> {
    let mut out = Vec::new();
    for l in text.split('\n') {
        let stripped = or_give_back!(meter, strip_overrides(l, meter), out);
        let decoded = or_give_back!(meter, decode_entities(&stripped, meter), stripped, out);
        let line = or_give_back!(meter, collapse(&decoded, meter), decoded, stripped, out);
        release_cow(meter, decoded);
        release_cow(meter, stripped);
        if line.is_empty() {
            release(meter, line);
        } else {
            or_give_back!(meter, push(meter, &mut out, line), out);
        }
    }
    Ok(out)
}

/// Remove `{\an8}`-style overrides, which SubRip files converted from ASS
/// subtitles carry to position a line. A line with none is borrowed.
fn strip_overrides<'a>(line: &'a str, meter: &mut dyn Meter) -> Result<Cow<'a, str>, Refused> {
    if !line.contains("{\\") {
        return Ok(Cow::Borrowed(line));
    }
    let mut out = new_string(meter, line.len())?;
    let mut rest = line;
    while let Some(i) = rest.find("{\\") {
        out.push_str(&rest[..i]);
        match rest[i..].find('}') {
            Some(j) => rest = &rest[i + j + 1..],
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    Ok(Cow::Owned(out))
}

/// Decode character references in one pass, so `&amp;lt;` stays `&lt;`. A
/// text with no `&` is borrowed.
fn decode_entities<'a>(s: &'a str, meter: &mut dyn Meter) -> Result<Cow<'a, str>, Refused> {
    if !s.contains('&') {
        return Ok(Cow::Borrowed(s));
    }
    // A reference decodes to a character no longer than itself.
    let mut out = new_string(meter, s.len())?;
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let decoded = after
            .find(';')
            .filter(|&i| i <= 10)
            .and_then(|i| entity(&after[..i]).map(|c| (c, i)));
        match decoded {
            Some((c, i)) => {
                out.extend(c);
                rest = &after[i + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Ok(Cow::Owned(out))
}

/// A character reference's replacement: `Some(None)` for one that decodes
/// to nothing, `None` for a name this is not.
fn entity(name: &str) -> Option<Option<char>> {
    Some(match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        // Direction marks steer rendering and carry no words.
        "lrm" | "rlm" => None,
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => n.parse().ok()?,
            };
            Some(char::from_u32(code)?)
        }
    })
}

/// A leading `Name: ` label, split from the words after it.
fn split_label(line: &str) -> Option<(&str, &str)> {
    let (at, colon) = line.char_indices().find(|(_, c)| matches!(c, ':' | '：'))?;
    let name = line[..at].trim_end();
    let rest = &line[at + colon.len_utf8()..];
    // `10:30`, `https://`: a colon inside a word labels nothing. The
    // full-width colon is followed by no space in the scripts that use it.
    if colon == ':' && !(rest.is_empty() || rest.starts_with(char::is_whitespace)) {
        return None;
    }
    name_shaped(name).then(|| (name, rest.trim()))
}

/// Could this be a name? One to five words, starting with a letter that is
/// not lower case, and nothing a sentence has that a name does not. Meeting
/// display names carry more than a name, as in `Ada Park (she/her)` or
/// `Ada Park | Northwind`, so those marks are allowed.
fn name_shaped(name: &str) -> bool {
    let words = name.split_whitespace().count();
    (1..=5).contains(&words)
        && name.chars().count() <= 40
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() && !c.is_lowercase())
        && name.chars().all(|c| {
            c.is_alphanumeric()
                || c.is_whitespace()
                || matches!(
                    c,
                    '.' | '-' | '_' | '\'' | '’' | '(' | ')' | '/' | '|' | '&' | ',' | '@'
                )
        })
}

fn accepted(name: &str, seen: usize) -> bool {
    seen >= 2 || numbered(name) || full_name(name)
}

/// Two to four capitalised words of letters: a name, even when it is heard
/// only once. Stricter than [`name_shaped`], because a label seen once has
/// nothing else vouching for it, and `Well, Tom` is two capitalised words.
fn full_name(name: &str) -> bool {
    let words: Vec<&str> = name.split_whitespace().collect();
    (2..=4).contains(&words.len())
        && words.iter().all(|w| {
            w.chars().next().is_some_and(char::is_uppercase)
                && w.chars()
                    .all(|c| c.is_alphabetic() || matches!(c, '-' | '\'' | '’'))
        })
}

/// `Speaker 2`, `SPEAKER_01`, `Speaker B`: the label a transcriber gives a
/// voice it could not name.
fn numbered(name: &str) -> bool {
    let lower = name.to_lowercase();
    let Some(rest) = lower.strip_prefix("speaker") else {
        return false;
    };
    let id = rest.trim_start_matches([' ', '_']);
    id.len() < rest.len()
        && !id.is_empty()
        && (is_digits(id) || (id.len() == 1 && id.chars().all(|c| c.is_ascii_alphabetic())))
}

fn ends_sentence(words: &str) -> bool {
    words
        .trim_end()
        .trim_end_matches(['"', '\'', '”', '’', ')', ']'])
        .ends_with(['.', '?', '!', '…', '。', '？', '！'])
}

/// `start --> end`, with anything after the end time (WebVTT cue settings,
/// SubRip coordinates) ignored.
fn parse_timing(line: &str) -> Option<(u64, u64)> {
    let (a, b) = line.split_once("-->")?;
    let start = timestamp(a.trim())?;
    let end = timestamp(b.split_whitespace().next()?)?;
    Some((start, end.max(start)))
}

/// `hh:mm:ss.ttt` or `mm:ss.ttt` in milliseconds. SubRip's comma is accepted
/// in WebVTT and the fraction may be short or missing, because files written
/// by hand and by lesser tools are.
fn timestamp(s: &str) -> Option<u64> {
    let (clock, frac) = s.rsplit_once(['.', ',']).unwrap_or((s, ""));
    let parts: Vec<&str> = clock.split(':').collect();
    if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| !is_digits(p) || p.len() > 6) {
        return None;
    }
    let n: Vec<u64> = parts
        .iter()
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let (h, m, sec) = match n[..] {
        [m, sec] => (0, m, sec),
        [h, m, sec] => {
            if m >= 60 {
                return None;
            }
            (h, m, sec)
        }
        _ => return None,
    };
    if sec >= 60 {
        return None;
    }
    let ms = if frac.is_empty() {
        0
    } else {
        if !is_digits(frac) || frac.len() > 9 {
            return None;
        }
        let padded: String = frac.chars().chain(std::iter::repeat('0')).take(3).collect();
        padded.parse().ok()?
    };
    Some(((h * 60 + m) * 60 + sec) * 1000 + ms)
}

/// Blank-line-separated blocks of lines. A line of only whitespace counts
/// as blank.
fn blocks(text: &str) -> Vec<Vec<&str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(line.trim_end());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn note_text(block: &[&str]) -> String {
    std::iter::once(block[0]["NOTE".len()..].trim())
        .chain(block[1..].iter().map(|l| l.trim()))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Does `line` open with `word` as a whole word?
fn keyword(line: &str, word: &str) -> bool {
    line.strip_prefix(word)
        .is_some_and(|r| r.is_empty() || r.starts_with([' ', '\t']))
}

/// A cue identifier: one token, no spaces (`12`, `0f9a…/12-0`).
fn is_identifier(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && !t.contains(char::is_whitespace) && parse_timing(t).is_none()
}

fn is_vtt(text: &str) -> bool {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .strip_prefix("WEBVTT")
        .is_some_and(|r| r.is_empty() || r.starts_with([' ', '\t', '\n', '\r']))
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `s` with its whitespace collapsed: its words joined by a space, in a
/// string of that length.
fn collapse(s: &str, meter: &mut dyn Meter) -> Result<String, Refused> {
    let len = s
        .split_whitespace()
        .map(|w| w.len() + 1)
        .sum::<usize>()
        .saturating_sub(1);
    let mut out = new_string(meter, len)?;
    for w in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    Ok(out)
}

/// Line endings made `\n` and a byte-order mark removed.
fn normalise(text: &str) -> String {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

/// Bytes to text. WebVTT is UTF-8 by definition; SubRip is whatever the
/// subtitler's machine used, so a byte-order mark is honoured and bytes that
/// are not UTF-8 are read in the legacy encoding they most likely are in
/// (`fluree_doc_model::charset`), Windows-1252 where nothing is likelier.
fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        return utf16(rest, u16::from_be_bytes);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => fluree_doc_model::charset::decode_undeclared(bytes),
    }
}

/// The text [`Format::sniff`] reads: the file's first kilobyte, less a UTF-8
/// character the cut splits, so that a UTF-8 head is read as UTF-8 and not
/// taken for a legacy encoding for its last byte or two.
fn sniffed_text(bytes: &[u8]) -> String {
    decode(fluree_doc_model::charset::head(bytes, 1024))
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| unit([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(speaker, words, start_ms, end_ms)` for each turn, the speaker label
    /// checked against the text and taken off it.
    fn turns_of(els: &[Element]) -> Vec<(Option<String>, String, u64, u64)> {
        els.iter()
            .filter_map(|e| {
                let t = e.turn.as_ref()?;
                let words = match &t.speaker {
                    Some(s) => e
                        .text
                        .strip_prefix(&format!("{s}: "))
                        .expect("the label opens the text")
                        .to_string(),
                    None => e.text.clone(),
                };
                Some((t.speaker.clone(), words, t.span.start_ms, t.span.end_ms))
            })
            .collect()
    }

    fn said(els: &[Element]) -> Vec<(Option<&str>, &str)> {
        els.iter()
            .map(|e| {
                let speaker = e.turn.as_ref().and_then(|t| t.speaker.as_deref());
                let words = speaker.map_or(e.text.as_str(), |s| &e.text[s.len() + 2..]);
                (speaker, words)
            })
            .collect()
    }

    #[test]
    fn a_teams_transcript_reads_as_voice_tagged_turns() {
        let src = "\u{feff}WEBVTT\r\n\r\n\
            7c1e/12-0\r\n00:00:03.120 --> 00:00:09.480\r\n<v Ada Park>Thanks, <i>all</i> &amp; welcome. Before we start, I want</v>\r\n\r\n\
            7c1e/13-0\r\n00:00:09.600 --> 00:00:12.000\r\n<v Ada Park>to say this is my last review.</v>\r\n\r\n\
            7c1e/14-0\r\n00:00:12.900 --> 00:00:14.000\r\n<v.loud Ben Ortiz>Morning.</v>\r\n";
        let els = parse(src.as_bytes()).unwrap();
        assert_eq!(
            turns_of(&els),
            vec![
                (
                    Some("Ada Park".into()),
                    "Thanks, all & welcome. Before we start, I want to say this is my last review."
                        .into(),
                    3120,
                    12000
                ),
                (Some("Ben Ortiz".into()), "Morning.".into(), 12900, 14000),
            ]
        );
        let e = &els[0];
        assert_eq!(e.kind, "doco:Paragraph");
        assert_eq!((e.page, e.bbox, e.evidence), (0, None, "vtt"));
        assert_eq!(e.id, "elem-00001");
    }

    #[test]
    fn a_zoom_transcript_labels_speakers_in_the_text() {
        let src = "WEBVTT\n\n\
            1\n00:02.400 --> 00:04.708 line:90% align:start\nKai Moreno: Hi, hi. Can you hear\n\n\
            2\n00:04.858 --> 00:05.100\nKai Moreno: me?\n\n\
            3\n00:05.458 --> 00:10.842\nLena Holt: We can hear you, Kai.\n";
        assert_eq!(
            said(&parse_vtt(src).unwrap()),
            vec![
                (Some("Kai Moreno"), "Hi, hi. Can you hear me?"),
                (Some("Lena Holt"), "We can hear you, Kai."),
            ]
        );
    }

    #[test]
    fn a_notetakers_preamble_note_is_kept_and_an_interjection_is_not_a_speaker() {
        let src = "WEBVTT\n\n\
            NOTE\nQuarterly review\nRecorded 3 March 2026.\n\n\
            1\n00:00:02.400 --> 00:00:04.708\nKai Moreno: Hi. Can you hear me?\n\n\
            2\n00:00:05.458 --> 00:00:10.842\nSpeaker 2: We can hear you.\n\n\
            3\n00:00:11.000 --> 00:00:12.000\nKai Moreno: Great.\n\n\
            4\n00:01:02.000 --> 00:01:04.000\nOkay: so, where were we\n";
        let els = parse_vtt(src).unwrap();
        // The note is where the title and date live, so it stays, lines
        // intact, and is not speech.
        assert_eq!(els[0].text, "Quarterly review\nRecorded 3 March 2026.");
        assert!(els[0].turn.is_none());
        assert_eq!(
            said(&els[1..]),
            vec![
                (Some("Kai Moreno"), "Hi. Can you hear me?"),
                // Heard once, but a numbered label is a speaker by its shape.
                (Some("Speaker 2"), "We can hear you."),
                (Some("Kai Moreno"), "Great."),
                // Once, one word, and after a pause: words, not a label.
                (None, "Okay: so, where were we"),
            ]
        );
    }

    #[test]
    fn a_label_is_a_speaker_when_it_recurs_or_is_shaped_like_a_full_name() {
        let src = "WEBVTT\n\n\
            00:01.000 --> 00:02.000\nKim: First.\n\n\
            00:05.000 --> 00:06.000\nJo Tanaka: Once only.\n\n\
            00:09.000 --> 00:10.000\nKim: Second.\n\n\
            00:13.000 --> 00:14.000\nNote: one word, once.\n";
        assert_eq!(
            said(&parse_vtt(src).unwrap()),
            vec![
                (Some("Kim"), "First."),
                (Some("Jo Tanaka"), "Once only."),
                (Some("Kim"), "Second."),
                (None, "Note: one word, once."),
            ]
        );
    }

    #[test]
    fn a_display_name_with_pronouns_or_a_company_is_a_speaker() {
        let src = "WEBVTT\n\n\
            00:01.000 --> 00:02.000\nAda Park (she/her): Morning.\n\n\
            00:02.100 --> 00:03.000\nBen Ortiz | Northwind: Hi Ada.\n\n\
            00:03.100 --> 00:04.000\nAda Park (she/her): Shall we start?\n\n\
            00:04.100 --> 00:05.000\nBen Ortiz | Northwind: Yes.\n\n\
            00:09.000 --> 00:10.000\nWell, Tom: that is once and not a name.\n";
        assert_eq!(
            said(&parse_vtt(src).unwrap()),
            vec![
                (Some("Ada Park (she/her)"), "Morning."),
                (Some("Ben Ortiz | Northwind"), "Hi Ada."),
                (Some("Ada Park (she/her)"), "Shall we start?"),
                (Some("Ben Ortiz | Northwind"), "Yes."),
                (None, "Well, Tom: that is once and not a name."),
            ]
        );
    }

    #[test]
    fn a_label_on_the_first_cue_carries_through_the_turn_until_a_pause() {
        let src = "WEBVTT\n\n\
            00:01.000 --> 00:03.000\nKai Moreno: The pilot starts in May,\n\n\
            00:03.100 --> 00:05.000\nand the budget is approved.\n\n\
            00:05.100 --> 00:06.000\nLena Holt: Good.\n\n\
            00:06.100 --> 00:07.000\nKai Moreno: One more thing.\n\n\
            00:12.000 --> 00:13.000\nApplause.\n";
        assert_eq!(
            said(&parse_vtt(src).unwrap()),
            vec![
                (
                    Some("Kai Moreno"),
                    "The pilot starts in May, and the budget is approved."
                ),
                (Some("Lena Holt"), "Good."),
                (Some("Kai Moreno"), "One more thing."),
                (None, "Applause."),
            ]
        );
    }

    #[test]
    fn in_a_voice_tagged_file_an_untagged_cue_has_no_speaker() {
        let src = "WEBVTT\n\n\
            00:01.000 --> 00:02.000\n<v Ada Park>Hello.</v>\n\n\
            00:02.100 --> 00:03.000\nHello from the room.\n";
        assert_eq!(
            said(&parse_vtt(src).unwrap()),
            vec![(Some("Ada Park"), "Hello."), (None, "Hello from the room.")]
        );
    }

    #[test]
    fn two_voices_in_one_cue_are_two_turns() {
        let src =
            "WEBVTT\n\n00:01.000 --> 00:03.000\n<v Ada Park>Ready?</v> <v Ben Ortiz>Ready.</v>\n";
        let els = parse_vtt(src).unwrap();
        assert_eq!(
            said(&els),
            vec![(Some("Ada Park"), "Ready?"), (Some("Ben Ortiz"), "Ready.")]
        );
        assert_eq!(els[1].turn.as_ref().unwrap().span.start_ms, 1000);
    }

    #[test]
    fn captions_with_no_speakers_break_at_pauses() {
        let src = "WEBVTT\n\n\
            00:00.000 --> 00:02.000\nToday we look at\n\n\
            00:02.000 --> 00:04.000\nthree kinds of rock.\n\n\
            00:07.000 --> 00:09.000\nThe first is igneous.\n";
        let els = parse_vtt(src).unwrap();
        assert_eq!(
            turns_of(&els),
            vec![
                (
                    None,
                    "Today we look at three kinds of rock.".into(),
                    0,
                    4000
                ),
                (None, "The first is igneous.".into(), 7000, 9000),
            ]
        );
    }

    #[test]
    fn a_long_turn_ends_at_a_sentence_and_a_longer_one_ends_regardless() {
        // Contiguous cues from one speaker, ten seconds each.
        let mut src = String::from("WEBVTT\n\n");
        for i in 0..8u64 {
            src.push_str(&format!(
                "00:{:02}:{:02}.000 --> 00:{:02}:{:02}.000\nAda Park: Point {i}.\n\n",
                i * 10 / 60,
                i * 10 % 60,
                (i + 1) * 10 / 60,
                (i + 1) * 10 % 60
            ));
        }
        let t = turns_of(&parse_vtt(&src).unwrap());
        // At 60 s the turn has closed a sentence, so the next cue starts a
        // new one: the same speaker, twice.
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].2, t[0].3, t[1].2), (0, 60_000, 60_000));

        // Unpunctuated machine captions have no sentence to end at.
        let mut src = String::from("WEBVTT\n\n");
        for i in 0..15u64 {
            src.push_str(&format!(
                "00:{:02}:{:02}.000 --> 00:{:02}:{:02}.000\nand so on\n\n",
                i * 10 / 60,
                i * 10 % 60,
                (i + 1) * 10 / 60,
                (i + 1) * 10 % 60
            ));
        }
        let t = turns_of(&parse_vtt(&src).unwrap());
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].3, MAX_TURN_MS);
    }

    #[test]
    fn rolling_captions_are_read_once() {
        // The scrolling shape of auto-generated video subtitles: each cue
        // repeats the line above the new one, and a flash cue holds the
        // repeat alone.
        let src = "WEBVTT\nKind: captions\nLanguage: en\n\n\
            00:00:00.000 --> 00:00:02.000 align:start position:0%\n \nwelcome<00:00:00.500><c> back</c><00:00:01.000><c> everyone</c>\n\n\
            00:00:02.000 --> 00:00:02.010 align:start position:0%\nwelcome back everyone\n \n\n\
            00:00:02.010 --> 00:00:04.000 align:start position:0%\nwelcome back everyone\ntoday<00:00:02.500><c> is</c><00:00:03.000><c> about</c><00:00:03.500><c> soil</c>\n\n\
            00:00:04.000 --> 00:00:04.010 align:start position:0%\ntoday is about soil\n \n";
        assert_eq!(
            turns_of(&parse_vtt(src).unwrap()),
            vec![(
                None,
                "welcome back everyone today is about soil".into(),
                0,
                4010
            )]
        );
    }

    #[test]
    fn a_word_said_twice_in_ordinary_cues_is_heard_twice() {
        let src = "WEBVTT\n\n\
            00:01.000 --> 00:02.000\n<v Ada Park>Yes.</v>\n\n\
            00:02.100 --> 00:03.000\n<v Ada Park>Yes.</v>\n";
        assert_eq!(
            said(&parse_vtt(src).unwrap()),
            vec![(Some("Ada Park"), "Yes. Yes.")]
        );
    }

    #[test]
    fn notes_among_cues_styles_and_regions_are_not_speech() {
        let src = "WEBVTT\n\n\
            STYLE\n::cue { color: yellow }\n\n\
            REGION\nid:fred width:40%\n\n\
            00:01.000 --> 00:02.000\n<v Ada Park>The contract</v>\n\n\
            NOTE Confidence: 0.91\n\n\
            00:02.100 --> 00:03.000\n<v Ada Park>renews in June.</v>\n";
        let els = parse_vtt(src).unwrap();
        assert_eq!(
            said(&els),
            vec![(Some("Ada Park"), "The contract renews in June.")]
        );
    }

    #[test]
    fn an_empty_transcript_is_empty_and_other_text_is_not_a_transcript() {
        assert!(parse(b"WEBVTT\n\n").unwrap().is_empty());
        assert!(parse(b"WEBVTT - nothing yet").unwrap().is_empty());
        assert!(matches!(
            parse_vtt("Hello there"),
            Err(TranscriptError::NoHeader)
        ));
        assert!(matches!(
            parse(b"Just some notes: nothing timed."),
            Err(TranscriptError::NoCues)
        ));
    }

    #[test]
    fn a_subrip_file_reads_like_a_transcript() {
        let src = "1\r\n00:00:01,000 --> 00:00:03,500\r\n{\\an8}<i>Kai Moreno: Where does</i>\r\nthe line go?\r\n\r\n\
            2\r\n00:00:03,600 --> 00:00:05,000\r\n<font color=\"#ffff00\">Lena Holt:</font> Down the hill.\r\n\r\n\
            3\r\n00:00:05,100 --> 00:00:06,000\r\nKai Moreno: Thanks.\r\n\r\n\
            4\r\n00:00:06,100 --> 00:00:07,000\r\nLena Holt: Any time.\r\n";
        let els = parse(src.as_bytes()).unwrap();
        assert_eq!(
            said(&els),
            vec![
                (Some("Kai Moreno"), "Where does the line go?"),
                (Some("Lena Holt"), "Down the hill."),
                (Some("Kai Moreno"), "Thanks."),
                (Some("Lena Holt"), "Any time."),
            ]
        );
        assert_eq!((els[0].provenance, els[0].evidence), ("srt", "srt"));
        assert_eq!(els[0].turn.as_ref().unwrap().span.start_ms, 1000);
    }

    #[test]
    fn subrip_cues_run_together_or_split_by_a_blank_line_still_read() {
        // No blank line between cues 1 and 2; a stray one inside cue 3.
        let src =
            "1\n00:00:01,000 --> 00:00:02,000\nOne.\n2\n00:00:02,100 --> 00:00:03,000\nTwo.\n\n\
            3\n00:00:03,100 --> 00:00:04,000\nThree,\n\nand four.\n";
        assert_eq!(
            said(&parse_srt(src).unwrap()),
            vec![(None, "One. Two. Three, and four.")]
        );
    }

    #[test]
    fn subrip_in_a_legacy_encoding_decodes() {
        let mut cp1252 = b"1\n00:00:01,000 --> 00:00:02,000\nCaf".to_vec();
        cp1252.extend([0xE9, b' ', 0x93, b'o', b'k', 0x94]);
        assert_eq!(said(&parse(&cp1252).unwrap()), vec![(None, "Café “ok”")]);

        // Subtitles saved on a Russian system: Windows-1251.
        let ru = "1\n00:00:01,000 --> 00:00:03,000\nДобрый вечер, уважаемые зрители.\n\n\
                  2\n00:00:03,500 --> 00:00:05,000\nНачинаем нашу передачу.\n";
        let cp1251 = encoding_rs::WINDOWS_1251.encode(ru).0.into_owned();
        assert_eq!(
            said(&parse(&cp1251).unwrap()),
            vec![(
                None,
                "Добрый вечер, уважаемые зрители. Начинаем нашу передачу."
            )]
        );

        let text = "1\n00:00:01,000 --> 00:00:02,000\nÜber alles\n";
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(said(&parse(&utf16).unwrap()), vec![(None, "Über alles")]);
    }

    #[test]
    fn formats_are_told_apart_by_content() {
        assert_eq!(Format::sniff(b"WEBVTT\n\n"), Some(Format::WebVtt));
        assert_eq!(Format::sniff(b"\xEF\xBB\xBFWEBVTT"), Some(Format::WebVtt));
        assert_eq!(Format::sniff(b"WEBVTT\tcaptions"), Some(Format::WebVtt));
        assert_eq!(Format::sniff(b"WEBVTTX not a transcript"), None);
        assert_eq!(
            Format::sniff(b"\n1\n00:00:01,000 --> 00:00:02,000\nHi\n"),
            Some(Format::Srt)
        );
        assert_eq!(Format::sniff(b"%PDF-1.7"), None);
        assert_eq!(Format::sniff(b"Meeting notes\n12:00 lunch"), None);
    }

    #[test]
    fn a_utf8_head_cut_within_a_character_is_read_as_utf8() {
        // Chinese captions whose first kilobyte ends inside a character: on
        // its own that head is not UTF-8, and the legacy-encoding guess
        // would read it as GBK or Shift_JIS mojibake.
        let mut text = String::from("1\n00:00:01,000 --> 00:00:02,000\n");
        while text.len() <= 1024 {
            text.push_str("今天的会议讨论预算。");
        }
        assert!(!text.is_char_boundary(1024));
        let head = sniffed_text(text.as_bytes());
        assert!(text.starts_with(&head), "{head:?}");
        assert!(head.len() > 1020);
        assert_eq!(Format::sniff(text.as_bytes()), Some(Format::Srt));
    }

    #[test]
    fn timestamps_read_in_every_form_the_formats_allow() {
        assert_eq!(timestamp("04:32.404"), Some(272_404));
        assert_eq!(timestamp("01:02:03.500"), Some(3_723_500));
        assert_eq!(timestamp("00:00:01,5"), Some(1_500));
        assert_eq!(timestamp("00:00:07"), Some(7_000));
        assert_eq!(timestamp("100:00:00.000"), Some(360_000_000));
        assert_eq!(timestamp("00:61.000"), None);
        assert_eq!(timestamp("12.5"), None);
        assert_eq!(timestamp("aa:bb.ccc"), None);
        assert_eq!(
            parse_timing("00:01.000 --> 00:02.000 line:90% align:start"),
            Some((1_000, 2_000))
        );
        assert_eq!(parse_timing("see --> there"), None);
    }

    #[test]
    fn references_decode_once_and_direction_marks_vanish() {
        assert_eq!(
            decode_entities("a &amp;lt; b", &mut Unbounded).unwrap(),
            "a &lt; b"
        );
        assert_eq!(
            decode_entities("&lrm;left&rlm;", &mut Unbounded).unwrap(),
            "left"
        );
        assert_eq!(
            decode_entities("&#233;t&#xE9;", &mut Unbounded).unwrap(),
            "été"
        );
        assert_eq!(
            decode_entities("R&D; fish & chips", &mut Unbounded).unwrap(),
            "R&D; fish & chips"
        );
    }

    #[test]
    fn a_stray_angle_bracket_is_text() {
        // Neither opens a tag: one is followed by a space, the other never
        // closes.
        let src = "WEBVTT\n\n00:01.000 --> 00:02.000\nx < y and 3 <4\n";
        assert_eq!(
            said(&parse_vtt(src).unwrap()),
            vec![(None, "x < y and 3 <4")]
        );
    }

    fn cap(start_ms: u64, end_ms: u64, text: &str) -> Caption {
        Caption {
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    #[test]
    fn captions_from_a_container_join_into_turns() {
        let turns = caption_turns(&[
            cap(3_120, 7_450, "Good evening, here is"),
            cap(8_010, 9_630, "the late news in brief:"),
            // More than the pause later: another turn.
            cap(20_000, 21_000, "Here are the headlines."),
        ]);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].1, "Good evening, here is the late news in brief:");
        assert_eq!(
            (turns[0].0.span.start_ms, turns[0].0.span.end_ms),
            (3_120, 9_630)
        );
        assert_eq!(turns[0].0.speaker, None);
        assert_eq!(
            (turns[1].0.span.start_ms, turns[1].0.span.end_ms),
            (20_000, 21_000)
        );
    }

    #[test]
    fn a_leading_dash_is_another_voice_and_not_a_word() {
        let turns = caption_turns(&[
            cap(0, 1_000, "Do you confirm?"),
            cap(1_000, 2_000, "- Yes, I confirm."),
            cap(2_000, 3_000, "Caf\u{e9} is open."),
            cap(3_000, 4_000, "\u{2013}Thanks."),
        ]);
        let texts: Vec<&str> = turns.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Do you confirm?",
                "Yes, I confirm. Caf\u{e9} is open.",
                "Thanks."
            ]
        );
        assert_eq!(turns[1].0.span.start_ms, 1_000);
    }

    #[test]
    fn another_voice_is_not_the_speaker_it_follows() {
        let turns = caption_turns(&[
            cap(0, 1_000, "Ada Park: We take the detour."),
            cap(1_000, 2_000, "Ada Park: It is shorter."),
            cap(2_000, 3_000, "- How long is it?"),
        ]);
        let said: Vec<(Option<&str>, &str)> = turns
            .iter()
            .map(|(t, text)| (t.speaker.as_deref(), text.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                (
                    Some("Ada Park"),
                    "Ada Park: We take the detour. It is shorter."
                ),
                (None, "How long is it?"),
            ]
        );
    }

    #[test]
    fn a_dash_opening_any_line_of_a_caption_is_another_voice() {
        let turns = caption_turns(&[
            cap(0, 2_000, "Are you coming?\n- Yes, right away."),
            cap(2_000, 3_000, "Good."),
            cap(3_000, 5_000, "- Is it far?\n- Ten minutes.\nNo more."),
        ]);
        let said: Vec<(&str, u64, u64)> = turns
            .iter()
            .map(|(t, text)| (text.as_str(), t.span.start_ms, t.span.end_ms))
            .collect();
        assert_eq!(
            said,
            [
                ("Are you coming?", 0, 2_000),
                ("Yes, right away. Good.", 0, 3_000),
                ("Is it far?", 3_000, 5_000),
                ("Ten minutes. No more.", 3_000, 5_000),
            ]
        );
    }

    #[test]
    fn a_turn_says_which_captions_it_was_read_from() {
        let captions = [
            cap(0, 2_000, "Are you coming?\n- Yes, right away."),
            cap(2_000, 3_000, "Good."),
            cap(3_000, 5_000, "- Is it far?\n- Ten minutes.\nNo more."),
            // Nothing said: no turn, and no caption of any turn's.
            cap(5_000, 6_000, ""),
            cap(20_000, 21_000, "Later."),
        ];
        let spanned = caption_turn_spans(&captions);
        let read: Vec<(&str, Range<usize>)> = spanned
            .iter()
            .map(|(_, text, from)| (text.as_str(), from.clone()))
            .collect();
        assert_eq!(
            read,
            [
                ("Are you coming?", 0..1),
                // Opened in the first caption, and carried on in the next.
                ("Yes, right away. Good.", 0..2),
                // Two voices in one caption: one caption, two turns.
                ("Is it far?", 2..3),
                ("Ten minutes. No more.", 2..3),
                ("Later.", 4..5),
            ]
        );
        // The turns are those `caption_turns` groups.
        let turns = caption_turns(&captions);
        assert_eq!(turns.len(), spanned.len());
        for ((turn, text), (t, s, _)) in turns.iter().zip(&spanned) {
            assert_eq!((turn, text), (t, s));
        }
    }

    /// A meter holding what it was told is allocated and not freed, that
    /// refuses past `limit`.
    struct Holding {
        now: usize,
        limit: usize,
    }

    impl Meter for Holding {
        fn allocate(&mut self, bytes: usize) -> Result<(), Refused> {
            if self.now + bytes > self.limit {
                return Err(Refused);
            }
            self.now += bytes;
            Ok(())
        }

        fn free(&mut self, bytes: usize) {
            self.now -= bytes;
        }
    }

    // Each grouping holds, once it returns, the turns it returns at their
    // capacities, and nothing once refused: the spans are counted with the
    // list that keeps them, and the turns alone hold no list of spans.
    #[test]
    fn a_grouping_holds_what_it_returns_and_nothing_refused() {
        let captions: Vec<Caption> = (0..50)
            .map(|i| cap(i * 3_000, i * 3_000 + 1_000, "Ada Park: and so on\n- Yes."))
            .collect();
        let strings = |turn: &Turn, text: &String| {
            text.capacity() + turn.speaker.as_ref().map_or(0, String::capacity)
        };
        let mut meter = Holding {
            now: 0,
            limit: usize::MAX,
        };
        let turns = caption_turns_within(&captions, &mut meter).unwrap();
        let kept = turns.capacity() * size_of::<(Turn, String)>()
            + turns.iter().map(|(t, s)| strings(t, s)).sum::<usize>();
        assert_eq!(meter.now, kept);
        let mut meter = Holding {
            now: 0,
            limit: usize::MAX,
        };
        let spans = caption_turn_spans_within(&captions, &mut meter).unwrap();
        let kept = spans.capacity() * size_of::<(Turn, String, Range<usize>)>()
            + spans.iter().map(|(t, s, _)| strings(t, s)).sum::<usize>();
        assert_eq!(meter.now, kept);
        assert!(size_of::<(Turn, String, Range<usize>)>() > size_of::<(Turn, String)>());
        for limit in (0..kept).step_by(97) {
            let mut meter = Holding { now: 0, limit };
            assert_eq!(
                caption_turn_spans_within(&captions, &mut meter),
                Err(Refused)
            );
            assert_eq!(meter.now, 0, "{limit}");
        }
    }

    #[test]
    fn a_dash_before_a_number_or_a_rule_marks_nothing() {
        assert_eq!(change_of_voice("-5 degrees this morning"), None);
        assert_eq!(change_of_voice("--- pause ---"), None);
        assert_eq!(change_of_voice("-"), None);
        assert_eq!(change_of_voice("  - Yes."), Some("Yes."));
    }

    #[test]
    fn a_caption_file_s_own_dashes_are_left_as_written() {
        // The mark is read for captions handed over by a container. A file's
        // cues keep their text: what a dash means there is the file's.
        let out = parse_srt("1\n00:00:01,000 --> 00:00:02,000\n- Yes.\n").unwrap();
        assert_eq!(out[0].text, "- Yes.");
    }

    #[test]
    fn a_subtitle_file_s_cues_are_captions_grouped_as_a_track_s() {
        let srt = b"1\r\n00:00:00,200 --> 00:00:01,000\r\nGood morning.\r\n\r\n\
2\r\n00:00:01,100 --> 00:00:01,900\r\n- Morning.\r\n- Ready?\r\n";
        let (format, caps) = captions(srt).unwrap();
        assert_eq!(format, Format::Srt);
        assert_eq!(caps[1], cap(1_100, 1_900, "- Morning.\n- Ready?"));
        let texts: Vec<String> = caption_turns(&caps).into_iter().map(|(_, t)| t).collect();
        assert_eq!(texts, ["Good morning.", "Morning.", "Ready?"]);
        // WebVTT: its voices kept, its notes before the cues not read.
        let vtt = b"WEBVTT\n\nNOTE Weekly sync\n\n00:00:01.000 --> 00:00:02.000\n<v Ada>Hi.\n";
        let (format, caps) = captions(vtt).unwrap();
        assert_eq!((format, caps.len()), (Format::WebVtt, 1));
        assert_eq!(caption_turns(&caps)[0].1, "Ada: Hi.");
        assert!(matches!(captions(b"no cues"), Err(TranscriptError::NoCues)));
    }

    #[test]
    fn utterances_become_turns_their_speaker_taken_as_stated() {
        let u = |speaker: Option<&str>, start_ms, end_ms, text: &str| Utterance {
            speaker: speaker.map(String::from),
            start_ms,
            end_ms,
            text: text.into(),
        };
        let turns = utterance_turns(&[
            u(Some("Speaker 1"), 0, 1_000, "Hello  there."),
            // The same voice within the pause: the same turn.
            u(Some("Speaker 1"), 1_500, 2_000, "How are you?"),
            // Words that look like a label are words.
            u(Some("Speaker 2"), 2_000, 3_000, "Note: fine."),
            // Nobody's, not Speaker 2's.
            u(None, 3_100, 4_000, "- applause"),
        ]);
        let texts: Vec<&str> = turns.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Speaker 1: Hello there. How are you?",
                "Speaker 2: Note: fine.",
                "- applause"
            ]
        );
        assert_eq!(turns[0].0, Turn::new(Some("Speaker 1".into()), 0, 2_000));
        assert_eq!(turns[2].0.speaker, None);
    }
}
