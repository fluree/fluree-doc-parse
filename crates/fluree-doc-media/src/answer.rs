//! A model's answer to a [`Request`], read, checked and placed: speech as
//! turns, text on the screen and shot descriptions as timed elements, all
//! on one timeline in time order.
//!
//! The answer is a model's, so nothing in it is taken on trust. A list
//! entry with a time that does not parse, an end before its start, a start
//! past the recording's end, no text, or text past [`MAX_ENTRY_CHARS`] is
//! dropped whole, never mended into a half-right element, and counted by
//! why in the reading's notes (`doc:parseWarnings`, one kind each). An end
//! past the recording's end is set to it. Speech that overlaps is kept, as
//! people do talk over each other, and counted. An answer that is no JSON
//! object holding a list of turns is no reading at all: refused whole, as
//! is one that states a list twice, since which of the two the model meant
//! cannot be told. An entry stating one of its fields twice is dropped.

use crate::request::Request;
use crate::split::Holes;
use crate::{probe::Probe, MediaError};
use fluree_doc_model::{Element, Notes, ParseWarning, Sent, TimeSpan, TranscriptionReading, Turn};
use fluree_doc_transcript::{utterance_turns, Utterance};
use serde::de::{DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// The largest answer read: 8 MiB, far past the [`MAX_OUTPUT_TOKENS`]
/// (some four bytes each) a model is asked to write at most.
///
/// [`MAX_OUTPUT_TOKENS`]: crate::request::MAX_OUTPUT_TOKENS
pub const MAX_ANSWER_BYTES: usize = 8 << 20;

/// The most entries read of an answer, its lists together: one every
/// quarter second of an hour. Past it, the rest is dropped and counted.
pub const MAX_ENTRIES: usize = 15_000;

/// The longest text one entry may hold: some ten minutes of speech. A
/// longer one is a model run away, not a turn.
pub const MAX_ENTRY_CHARS: usize = 10_000;

/// The longest speaker label kept: a name, a role, never a sentence.
pub const MAX_SPEAKER_CHARS: usize = 80;

/// How far past the recording's end an entry may start and still be kept,
/// at its end, and end without being counted as cut: a model rounds, and a
/// last word said as it ends is timed after it.
pub const END_TOLERANCE_MS: u64 = 2_000;

/// What a recording read: its elements on one timeline, and what the
/// reading came to (the reading itself, in `notes.transcriptions`; what was
/// dropped or noted, in `notes.warnings`).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Reading {
    pub elements: Vec<Element>,
    pub notes: Notes,
}

/// Why entries were dropped, or what was noted, by the kind
/// `doc:parseWarnings` lists.
#[derive(Default)]
struct Tally(BTreeMap<&'static str, usize>);

impl Tally {
    fn add(&mut self, kind: &'static str) {
        *self.0.entry(kind).or_default() += 1;
    }
}

/// An entry not parsable as one, or a list entry of the wrong shape.
pub const INVALID_ENTRY: &str = "InvalidEntry";
/// A start or an end that is no time.
pub const INVALID_TIME: &str = "InvalidTime";
pub const END_BEFORE_START: &str = "EndBeforeStart";
/// A start past the recording's end, [`END_TOLERANCE_MS`] past it.
pub const PAST_DURATION: &str = "PastDuration";
/// An end more than [`END_TOLERANCE_MS`] past the recording's end, set to
/// it: kept.
pub const CLAMPED_TO_DURATION: &str = "ClampedToDuration";
/// An entry stating one of its fields twice: dropped, as which of the two
/// the model meant cannot be told.
pub const REPEATED_KEY: &str = "RepeatedKey";
pub const EMPTY_TEXT: &str = "EmptyText";
pub const ENTRY_TOO_LONG: &str = "EntryTooLong";
pub const PAST_ENTRY_LIMIT: &str = "PastEntryLimit";
/// Entries of a list the request did not ask for (shots not asked, text on
/// the screen of a recording with no picture): dropped.
pub const NOT_ASKED: &str = "NotAsked";
/// A turn starting before another speaker's ends: kept.
pub const OVERLAPPING_SPEECH: &str = "OverlappingSpeech";

/// One entry as read: its span, its text, its speaker for a turn.
struct Entry {
    start: u64,
    end: u64,
    text: String,
    speaker: Option<String>,
}

/// A time as the prompt asks for it (`MM:SS.mmm`), or as a model may write
/// it anyway: `HH:MM:SS.mmm`, `SS.mmm`, `12.5s`, a comma for the decimal
/// point, a JSON number of seconds; in milliseconds. A minute or a second
/// after the first field must be under 60; digits past the thousandth are
/// dropped.
pub fn parse_time(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_f64() {
        return (n.is_finite() && (0.0..1e12).contains(&n)).then(|| (n * 1000.0).round() as u64);
    }
    let s = v.as_str()?.trim();
    let s = s
        .strip_suffix('s')
        .filter(|r| !r.contains(':'))
        .unwrap_or(s);
    let parts: Vec<&str> = s.split(':').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let (fields, last) = parts.split_at(parts.len() - 1);
    let (whole, frac) = match last[0].split_once(['.', ',']) {
        Some((w, f)) => (w, Some(f)),
        None => (last[0], None),
    };
    let digits = |t: &str| {
        (!t.is_empty() && t.len() <= 9 && t.bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.parse::<u64>().ok())
            .flatten()
    };
    let mut ms = 0u64;
    for (i, f) in fields.iter().enumerate() {
        let n = digits(f)?;
        if i > 0 && n >= 60 {
            return None;
        }
        ms = ms.checked_mul(60)?.checked_add(n)?;
    }
    let secs = digits(whole)?;
    if !fields.is_empty() && secs >= 60 {
        return None;
    }
    let millis = match frac {
        None => 0,
        Some(f) if !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()) => {
            let three: String = f.chars().chain("00".chars()).take(3).collect();
            three.parse::<u64>().ok()?
        }
        Some(_) => return None,
    };
    ms.checked_mul(60)?
        .checked_add(secs)?
        .checked_mul(1000)?
        .checked_add(millis)
}

/// `s` with its whitespace collapsed and its control characters gone.
fn clean(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The answer's JSON: its text, past a code fence a model may wrap it in;
/// and the keys it states twice ([`Repeats`]), which a JSON value keeps
/// only the last of.
fn json_of(answer: &str) -> Result<(Value, Repeats), MediaError> {
    let t = answer.trim();
    let t = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .and_then(|r| r.trim_end().strip_suffix("```"))
        .unwrap_or(t);
    let v = serde_json::from_str(t).map_err(|e| MediaError::Answer(format!("not JSON: {e}")))?;
    let mut repeats = Repeats::default();
    // The text parsed as a value just now: walked again, it parses again.
    let mut de = serde_json::Deserializer::from_str(t);
    Seek {
        at: At::Top,
        found: &mut repeats,
    }
    .deserialize(&mut de)
    .map_err(|e| MediaError::Answer(format!("not JSON: {e}")))?;
    Ok((v, repeats))
}

/// The keys an answer states twice where it matters: in the answer itself
/// (a list stated twice), and in an entry of one of its lists, by the
/// list's key and the entry's index.
#[derive(Default)]
struct Repeats {
    top: Option<String>,
    entries: HashSet<(String, usize)>,
}

/// Where a value is in the answer.
enum At {
    Top,
    List(String),
    Entry(String, usize),
    Deeper,
}

/// A walk of the answer's JSON that keeps nothing but [`Repeats`].
struct Seek<'r> {
    at: At,
    found: &'r mut Repeats,
}

impl<'de> DeserializeSeed<'de> for Seek<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Seek<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("JSON")
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let found = self.found;
        let mut i = 0;
        loop {
            let at = match &self.at {
                At::List(key) => At::Entry(key.clone(), i),
                _ => At::Deeper,
            };
            if seq
                .next_element_seed(Seek {
                    at,
                    found: &mut *found,
                })?
                .is_none()
            {
                return Ok(());
            }
            i += 1;
        }
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let found = self.found;
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if seen.contains(&key) {
                match &self.at {
                    At::Top if found.top.is_none() => found.top = Some(key.clone()),
                    At::Entry(list, i) => {
                        found.entries.insert((list.clone(), *i));
                    }
                    _ => {}
                }
            }
            let at = match self.at {
                At::Top => At::List(key.clone()),
                _ => At::Deeper,
            };
            seen.insert(key);
            map.next_value_seed(Seek {
                at,
                found: &mut *found,
            })?;
        }
        Ok(())
    }
}

/// The entries of `list` that are valid, the others counted in `tally`.
/// `text` names the field holding the text; `speaker`, whether a speaker
/// is read too.
fn entries(
    list: &[Value],
    text: &str,
    speaker: bool,
    duration: u64,
    repeated: impl Fn(usize) -> bool,
    budget: &mut usize,
    tally: &mut Tally,
) -> Vec<Entry> {
    let mut out = Vec::new();
    for (i, v) in list.iter().enumerate() {
        if *budget == 0 {
            tally.add(PAST_ENTRY_LIMIT);
            continue;
        }
        *budget -= 1;
        let Some(o) = v.as_object() else {
            tally.add(INVALID_ENTRY);
            continue;
        };
        if repeated(i) {
            tally.add(REPEATED_KEY);
            continue;
        }
        let (Some(start), Some(end)) = (o.get("start"), o.get("end")) else {
            tally.add(INVALID_ENTRY);
            continue;
        };
        let Some(words) = o.get(text).and_then(Value::as_str) else {
            tally.add(INVALID_ENTRY);
            continue;
        };
        let who = match o.get("speaker") {
            _ if !speaker => None,
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                let s = clean(s);
                let s = s.trim_end_matches([':', '：']).trim_end().to_string();
                if s.chars().count() > MAX_SPEAKER_CHARS {
                    tally.add(INVALID_ENTRY);
                    continue;
                }
                (!s.is_empty()).then_some(s)
            }
            Some(_) => {
                tally.add(INVALID_ENTRY);
                continue;
            }
        };
        let (Some(start), Some(end)) = (parse_time(start), parse_time(end)) else {
            tally.add(INVALID_TIME);
            continue;
        };
        if end < start {
            tally.add(END_BEFORE_START);
            continue;
        }
        if start > duration.saturating_add(END_TOLERANCE_MS) {
            tally.add(PAST_DURATION);
            continue;
        }
        let mut words = clean(words);
        // A label the model repeated in the words is said once.
        if let Some(rest) = who
            .as_deref()
            .and_then(|w| words.strip_prefix(w))
            .and_then(|r| r.strip_prefix([':', '：']))
        {
            words = rest.trim_start().to_string();
        }
        if words.is_empty() {
            tally.add(EMPTY_TEXT);
            continue;
        }
        if words.chars().count() > MAX_ENTRY_CHARS {
            tally.add(ENTRY_TOO_LONG);
            continue;
        }
        if end > duration.saturating_add(END_TOLERANCE_MS) {
            tally.add(CLAMPED_TO_DURATION);
        }
        out.push(Entry {
            start: start.min(duration),
            end: end.min(duration),
            text: words,
            speaker: who,
        });
    }
    out.sort_by_key(|e| (e.start, e.end));
    out
}

/// One answer's entries, valid, in its own times.
pub(crate) struct Parsed {
    said: Vec<Entry>,
    shown: Vec<Entry>,
    shots: Vec<Entry>,
}

/// Read `answer`, the model's reply to `request`, into its valid entries;
/// what is dropped is counted in `tally`, and each entry read spends one of
/// `budget`. An answer that is no JSON object holding a list of turns is
/// no reading at all.
fn parse(
    request: &Request,
    answer: &str,
    tally: &mut Tally,
    budget: &mut usize,
) -> Result<Parsed, MediaError> {
    if answer.len() > MAX_ANSWER_BYTES {
        return Err(MediaError::Answer(format!(
            "{} bytes, past the {MAX_ANSWER_BYTES} read",
            answer.len()
        )));
    }
    let (v, repeats) = json_of(answer)?;
    let o = v
        .as_object()
        .ok_or_else(|| MediaError::Answer("not a JSON object".into()))?;
    if let Some(key) = &repeats.top {
        return Err(MediaError::Answer(format!(
            "it states `{key}` twice, and which the model meant cannot be told"
        )));
    }
    let repeated = |list: &'static str| {
        let r = &repeats;
        move |i: usize| r.entries.contains(&(list.to_string(), i))
    };
    let duration = request.duration_ms;
    let said = if request.speech {
        let turns = o
            .get("turns")
            .and_then(Value::as_array)
            .ok_or_else(|| MediaError::Answer("it holds no list of turns".into()))?;
        entries(
            turns,
            "text",
            true,
            duration,
            repeated("turns"),
            budget,
            tally,
        )
    } else {
        // The speech not asked for (read from subtitles): turns given all
        // the same are not taken.
        if let Some(Value::Array(a)) = o.get("turns") {
            a.iter().for_each(|_| tally.add(NOT_ASKED));
        }
        Vec::new()
    };
    let mut list = |key: &'static str, text: &str, asked: bool, tally: &mut Tally| -> Vec<Entry> {
        match o.get(key) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) if asked => {
                entries(a, text, false, duration, repeated(key), budget, tally)
            }
            Some(Value::Array(a)) => {
                a.iter().for_each(|_| tally.add(NOT_ASKED));
                Vec::new()
            }
            Some(_) => {
                tally.add(INVALID_ENTRY);
                Vec::new()
            }
        }
    };
    let shown = list("on_screen", "text", request.on_screen, tally);
    let shots = list("shots", "description", request.shots, tally);
    Ok(Parsed { said, shown, shots })
}

/// The answers of a recording's parts, each read from `offset_ms` into the
/// whole, and the `extra` elements placed at their times (a still of the
/// video: `(start, rank, end, element)`, rank 1 as text on the screen is),
/// as elements on one timeline in time order, named `elem-<n>` in order.
///
/// Speech is grouped into turns once, over all the parts: a turn a part's
/// end cut goes on in the next part's first turn when the same speaker
/// goes on, as an utterance does within a part. Never across one of
/// `breaks`, where a part that was not read starts: what was said in it is
/// missing, and the speech either side of it is not one turn. Nor where the
/// speaker is one the model could only number ([`numbered`]) and did not
/// speak through the cut: each part's model numbers those it hears from 1,
/// so that the `Speaker 1` of two parts is as often two people.
fn assemble(
    parts: Vec<(u64, Parsed)>,
    breaks: &[u64],
    extra: Vec<(u64, u8, u64, Element)>,
    tally: &mut Tally,
) -> Vec<Element> {
    let shift = |e: &mut Entry, by: u64| {
        e.start = e.start.saturating_add(by);
        e.end = e.end.saturating_add(by);
    };
    let (mut said, mut shown, mut shots) = (Vec::new(), Vec::new(), Vec::new());
    let mut parts = parts;
    let mut breaks = breaks.to_vec();
    breaks.extend(trim_repeats_at_cuts(&mut parts, &breaks));
    breaks.sort_unstable();
    for (offset, mut p) in parts {
        for list in [&mut p.said, &mut p.shown, &mut p.shots] {
            list.iter_mut().for_each(|e| shift(e, offset));
        }
        said.append(&mut p.said);
        shown.append(&mut p.shown);
        shots.append(&mut p.shots);
    }
    said.sort_by_key(|e| (e.start, e.end));
    shown.sort_by_key(|e| (e.start, e.end));
    let shown = merge_repeats(shown);

    // Speech over another speaker's, counted before turns are joined.
    let mut until: Option<(u64, Option<&str>)> = None;
    for e in &said {
        if let Some((end, who)) = until {
            if e.start < end && who != e.speaker.as_deref() {
                tally.add(OVERLAPPING_SPEECH);
            }
        }
        if until.is_none_or(|(end, _)| e.end >= end) {
            until = Some((e.end, e.speaker.as_deref()));
        }
    }
    let utterances: Vec<Utterance> = said
        .into_iter()
        .map(|e| Utterance {
            speaker: e.speaker,
            start_ms: e.start,
            end_ms: e.end,
            text: e.text,
        })
        .collect();

    // One timeline: a shot sets the scene, then what it shows, then what
    // is said, at the same instant.
    let mut timeline: Vec<(u64, u8, u64, Element)> = Vec::new();
    let mut runs: Vec<&[Utterance]> = Vec::new();
    let mut rest = utterances.as_slice();
    for b in breaks {
        let k = rest.partition_point(|u| u.start_ms < b);
        runs.push(&rest[..k]);
        rest = &rest[k..];
    }
    runs.push(rest);
    for (turn, text) in runs.into_iter().flat_map(utterance_turns) {
        let Turn { span, .. } = turn;
        timeline.push((
            span.start_ms,
            2,
            span.end_ms,
            Element {
                turn: Some(turn),
                ..Element::new("doco:Paragraph", text, "vlm", "model")
            },
        ));
    }
    for e in shown {
        timeline.push((
            e.start,
            1,
            e.end,
            Element {
                time: Some(Box::new(TimeSpan::new(e.start, e.end))),
                on_screen: true,
                ..Element::new("doco:Paragraph", e.text, "vlm", "model")
            },
        ));
    }
    for e in shots {
        timeline.push((
            e.start,
            0,
            e.end,
            Element {
                time: Some(Box::new(TimeSpan::new(e.start, e.end))),
                ..Element::description(e.text, None, "vlm")
            },
        ));
    }
    timeline.extend(extra);
    timeline.sort_by_key(|(start, rank, end, _)| (*start, *rank, *end));
    timeline
        .into_iter()
        .enumerate()
        .map(|(i, (.., mut e))| {
            e.id = format!("elem-{:05}", i + 1);
            e
        })
        .collect()
}

/// The most words a part's first turn is looked at for repeating the end
/// of the part before.
const MAX_REPEATED_WORDS: usize = 6;

/// How near a part's start a turn must start, and the part before's last
/// turn end, for the two to be one turn cut by the part's start.
const CUT_SLACK_MS: u64 = 1_500;

/// A word as compared at a cut: its letters and digits, in lower case.
fn word_key(w: &str) -> String {
    w.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Where a part was cut through speech, the words both sides heard said
/// once: a cut between two keyframes or two frames of sound falls where it
/// falls, often in a word, and each part's model hears that word, so the
/// same speaker's last words before the cut and first words after it are
/// the same ("in the last 30 years. | years. While…"). The longest run of
/// up to [`MAX_REPEATED_WORDS`] that ends the one turn and opens the other
/// is dropped from the second, when the second starts within
/// [`CUT_SLACK_MS`] of its part's start, the first ends as near the cut,
/// and both are the same speaker's. Not across a part that was not read
/// (`breaks`).
///
/// Returns the parts' starts no turn goes on across, the speakers either
/// side sharing no more than a number.
fn trim_repeats_at_cuts(parts: &mut [(u64, Parsed)], breaks: &[u64]) -> Vec<u64> {
    let mut apart = Vec::new();
    for k in 1..parts.len() {
        let (before, after) = parts.split_at_mut(k);
        let (_, prev) = &before[k - 1];
        let (offset, next) = &mut after[0];
        let offset = *offset;
        if breaks.iter().any(|&b| b <= offset && b > before[k - 1].0) {
            continue;
        }
        let Some(last) = prev.said.iter().max_by_key(|e| e.end) else {
            continue;
        };
        let Some(first) = next.said.iter_mut().min_by_key(|e| e.start) else {
            continue;
        };
        let cut_end = before[k - 1].0.saturating_add(last.end);
        let through = first.start <= THROUGH_MS && offset.saturating_sub(cut_end) <= THROUGH_MS;
        if !through && first.speaker.as_deref().is_some_and(numbered) {
            apart.push(offset);
        }
        if first.start > CUT_SLACK_MS
            || offset.saturating_sub(cut_end) > CUT_SLACK_MS
            || last.speaker != first.speaker
        {
            continue;
        }
        let tail: Vec<String> = last.text.split_whitespace().map(word_key).collect();
        let words: Vec<&str> = first.text.split_whitespace().collect();
        let head: Vec<String> = words.iter().map(|w| word_key(w)).collect();
        let n = (1..=MAX_REPEATED_WORDS.min(tail.len()).min(head.len()))
            .rev()
            .find(|&n| {
                head[..n] == tail[tail.len() - n..] && head[..n].iter().all(|w| !w.is_empty())
            });
        if let Some(n) = n {
            first.text = words[n..].join(" ");
            // The same words heard on both sides: one voice.
            apart.retain(|&b| b != offset);
        }
    }
    for (_, p) in parts.iter_mut() {
        p.said.retain(|e| !e.text.is_empty());
    }
    apart
}

/// How near a cut speech must end and start again to run through it.
const THROUGH_MS: u64 = 300;

/// A speaker's label that is a number the model gave, not a name or a role:
/// `Speaker 2`, as it is asked for.
fn numbered(label: &str) -> bool {
    let (word, n) = label.split_once(' ').unwrap_or((label, ""));
    word.eq_ignore_ascii_case("speaker") && n.bytes().all(|b| b.is_ascii_digit())
}

/// What `tally` counted, as `doc:parseWarnings` lists it.
fn warnings(tally: Tally) -> Vec<ParseWarning> {
    tally
        .0
        .into_iter()
        .map(|(kind, count)| ParseWarning::new(0, kind, count))
        .collect()
}

/// Read `answer`, the model's reply to `request` for the recording `probe`
/// describes, into elements on one timeline. `model` is the model as the
/// caller names it, recorded with the reading.
pub fn place(
    probe: &Probe,
    request: &Request,
    answer: &str,
    model: Option<&str>,
) -> Result<Reading, MediaError> {
    let mut tally = Tally::default();
    let mut budget = MAX_ENTRIES;
    let parsed = parse(request, answer, &mut tally, &mut budget)?;
    let elements = assemble(vec![(0, parsed)], &[], Vec::new(), &mut tally);
    let duration = request.duration_ms;
    let notes = Notes {
        warnings: warnings(tally),
        transcriptions: vec![TranscriptionReading {
            time: TimeSpan::new(0, duration),
            engine: None,
            model: model.map(String::from),
            prompt: request.prompt_name.into(),
            language: None,
            sent: Sent {
                mime: request.mime.into(),
                bytes: probe.bytes,
                width: None,
                height: None,
                duration_ms: Some(duration),
            },
            decoder: None,
        }],
        ..Notes::default()
    };
    Ok(Reading { elements, notes })
}

/// A part's answer that is no reading at all (not JSON, no list of turns):
/// that part is left out, and the parts read are kept. Noted once for each,
/// with the stretch of the recording it held ([`ParseWarning::time`]).
pub const PART_NOT_READ: &str = "PartNotRead";

/// One part of a recording as it was read: where it starts in the whole,
/// the request it was sent with, its size as sent, and the model's answer
/// (or why none came).
pub(crate) struct PartAnswer<'a> {
    pub(crate) offset_ms: u64,
    /// The holes of the recording its sound was joined over.
    pub(crate) holes: &'a Holes,
    pub(crate) request: &'a Request,
    pub(crate) bytes: u64,
    /// What decoded the sound it was sent as, where it was decoded.
    pub(crate) decoder: Option<&'a str>,
    pub(crate) answer: Result<&'a str, String>,
}

/// Read the answers to a recording's parts into one reading: each part's
/// entries put back at its offset, speech grouped into turns over all of
/// them, and `extra` elements placed at their times among them. A part
/// whose answer is no reading, or which got none, is left out and noted with
/// the time it held ([`PART_NOT_READ`]); when no part was read, that is the error.
pub(crate) fn place_parts(
    parts: &[PartAnswer<'_>],
    extra: Vec<(u64, u8, u64, Element)>,
    model: Option<&str>,
) -> Result<Reading, MediaError> {
    let mut tally = Tally::default();
    let mut budget = MAX_ENTRIES;
    let mut read = Vec::new();
    let mut transcriptions = Vec::new();
    let mut last_error = None;
    let mut breaks = Vec::new();
    let mut unread = Vec::new();
    for p in parts {
        let (_, lasts) = p.holes.span(0, p.request.duration_ms);
        let time = TimeSpan::new(p.offset_ms, p.offset_ms.saturating_add(lasts));
        let parsed = match &p.answer {
            Ok(a) => parse(p.request, a, &mut tally, &mut budget),
            Err(e) => Err(MediaError::Model(e.clone())),
        };
        match parsed {
            Ok(mut parsed) => {
                for list in [&mut parsed.said, &mut parsed.shown, &mut parsed.shots] {
                    for e in list {
                        (e.start, e.end) = p.holes.span(e.start, e.end);
                    }
                }
                read.push((p.offset_ms, parsed));
                transcriptions.push(TranscriptionReading {
                    engine: None,
                    language: None,
                    time,
                    model: model.map(String::from),
                    prompt: p.request.prompt_name.into(),
                    sent: Sent {
                        mime: p.request.mime.into(),
                        bytes: p.bytes,
                        width: None,
                        height: None,
                        duration_ms: Some(p.request.duration_ms),
                    },
                    decoder: p.decoder.map(String::from),
                });
            }
            Err(e) => {
                unread.push(ParseWarning {
                    time: Some(time),
                    ..ParseWarning::new(0, PART_NOT_READ, 1)
                });
                breaks.push(p.offset_ms);
                last_error = Some(e);
            }
        }
    }
    if read.is_empty() {
        if let Some(e) = last_error {
            return Err(e);
        }
    }
    breaks.sort_unstable();
    let elements = assemble(read, &breaks, extra, &mut tally);
    unread.extend(warnings(tally));
    let notes = Notes {
        warnings: unread,
        transcriptions,
        ..Notes::default()
    };
    Ok(Reading { elements, notes })
}

/// The same text shown again as it goes on (a model listing a slide once a
/// second) is one appearance: an entry whose text is the one before's and
/// which starts within a second of its end joins it.
///
/// The last appearance of each text is found by its text, not by a walk
/// back through those before: an answer of thousands of entries costs one
/// lookup each.
fn merge_repeats(entries: Vec<Entry>) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::with_capacity(entries.len());
    let mut last: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for e in entries {
        match last.get(&e.text).map(|&i| &mut out[i]) {
            Some(p) if e.start <= p.end.saturating_add(1000) => p.end = p.end.max(e.end),
            _ => {
                last.insert(e.text.clone(), out.len());
                out.push(e);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{Container, Track, TrackKind};
    use crate::request::{request, Options};
    use serde_json::json;

    fn video(secs: u64) -> Probe {
        Probe {
            container: Container::Mp4,
            tracks: vec![
                Track::new(TrackKind::Video, "H.264".into()),
                Track::new(TrackKind::Audio, "AAC".into()),
            ],
            duration_ms: Some(secs * 1000),
            bytes: 1234,
        }
    }

    fn read(answer: &Value, shots: bool) -> Reading {
        let p = video(60);
        let r = request(&p, &Options::default().with_describe_shots(shots)).unwrap();
        place(&p, &r, &answer.to_string(), Some("gemini-test")).unwrap()
    }

    fn warned(r: &Reading, kind: &str) -> usize {
        r.notes
            .warnings
            .iter()
            .find(|w| w.kind == kind)
            .map_or(0, |w| w.count)
    }

    #[test]
    fn times_are_read_in_every_form_a_model_writes_them() {
        for (s, ms) in [
            ("01:15.250", 75_250),
            ("1:15", 75_000),
            ("00:01:15.25", 75_250),
            ("75,5", 75_500),
            ("12.5s", 12_500),
            ("0:00.0001", 0),
            ("90:00", 5_400_000),
        ] {
            assert_eq!(parse_time(&json!(s)), Some(ms), "{s}");
        }
        assert_eq!(parse_time(&json!(2.5)), Some(2_500));
        for bad in [
            "",
            "1:60",
            "1:2:3:4",
            "-1",
            "1:xx",
            "1.",
            "aa",
            "1:30:61",
            "99999999999:00",
        ] {
            assert_eq!(parse_time(&json!(bad)), None, "{bad}");
        }
        assert_eq!(parse_time(&json!(-1)), None);
        assert_eq!(parse_time(&json!(null)), None);
    }

    /// Two parts of 15 s, read as `answers`, joined.
    fn joined(answers: [Value; 2]) -> Vec<String> {
        let r = request(&video(15), &Options::default()).unwrap();
        let texts: Vec<String> = answers.iter().map(Value::to_string).collect();
        let holes = Holes::default();
        let parts: Vec<PartAnswer<'_>> = texts
            .iter()
            .enumerate()
            .map(|(k, a)| PartAnswer {
                offset_ms: k as u64 * 15_000,
                holes: &holes,
                request: &r,
                bytes: 1,
                decoder: None,
                answer: Ok(a.as_str()),
            })
            .collect();
        place_parts(&parts, Vec::new(), None)
            .unwrap()
            .elements
            .into_iter()
            .map(|e| e.text)
            .collect()
    }

    fn turn(speaker: &str, start: &str, end: &str, text: &str) -> Value {
        json!({"speaker": speaker, "start": start, "end": end, "text": text})
    }

    #[test]
    fn a_word_both_parts_heard_at_their_cut_is_said_once() {
        let got = joined([
            json!({"turns": [turn("A", "00:10.000", "00:15.000", "in the last 30 years.")]}),
            json!({"turns": [turn("A", "00:00.000", "00:03.000", "years. While ice reflects heat")]}),
        ]);
        assert_eq!(
            got,
            vec!["A: in the last 30 years. While ice reflects heat"]
        );
        // Another speaker's, or words that only look alike, are kept.
        let got = joined([
            json!({"turns": [turn("A", "00:10.000", "00:15.000", "thirty years")]}),
            json!({"turns": [turn("B", "00:00.000", "00:03.000", "years ago")]}),
        ]);
        assert_eq!(got, vec!["A: thirty years", "B: years ago"]);
        // A turn starting well after the cut repeats nothing cut.
        let got = joined([
            json!({"turns": [turn("A", "00:10.000", "00:15.000", "Yes.")]}),
            json!({"turns": [turn("A", "00:05.000", "00:06.000", "Yes.")]}),
        ]);
        assert_eq!(got, vec!["A: Yes.", "A: Yes."]);
    }

    #[test]
    fn speakers_two_parts_number_alike_are_joined_only_through_the_cut() {
        let said = |who: &str, end: &str, start: &str, then: &str| {
            joined([
                json!({"turns": [turn(who, "00:10.000", end, "One of them.")]}),
                json!({"turns": [turn(who, start, "00:03.000", then)]}),
            ])
        };
        // Speech up to the cut and from it on.
        assert_eq!(
            said("Speaker 1", "00:15.000", "00:00.100", "And on.").len(),
            1
        );
        // A second's silence at it: another may speak, under the same number.
        assert_eq!(
            said("Speaker 1", "00:14.500", "00:00.500", "Another."),
            ["Speaker 1: One of them.", "Speaker 1: Another."]
        );
        // The same word heard on both sides.
        assert_eq!(
            said("Speaker 1", "00:14.500", "00:00.500", "them. And on."),
            ["Speaker 1: One of them. And on."]
        );
        // A name is the same person's in any part.
        assert_eq!(said("Ada", "00:14.500", "00:00.500", "And on.").len(), 1);
    }

    #[test]
    fn speech_text_shown_and_shots_are_placed_on_one_timeline() {
        let r = read(
            &json!({
                "turns": [
                    {"speaker": "Ada Park", "start": "00:05.000", "end": "00:09.000", "text": "Welcome to the demo."},
                    {"speaker": "Speaker 2", "start": "00:00.500", "end": "00:04.000", "text": "Is it on?"},
                ],
                "on_screen": [{"start": "00:05.000", "end": "00:20.000", "text": "Quarterly  review"}],
                "shots": [{"start": "00:00.000", "end": "00:30.000", "description": "A meeting room."}],
            }),
            true,
        );
        let kinds: Vec<(&str, &str)> = r
            .elements
            .iter()
            .map(|e| (e.kind.as_str(), e.text.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("doc:Description", "A meeting room."),
                ("doco:Paragraph", "Speaker 2: Is it on?"),
                ("doco:Paragraph", "Quarterly review"),
                ("doco:Paragraph", "Ada Park: Welcome to the demo."),
            ]
        );
        assert_eq!(r.elements[0].time, Some(Box::new(TimeSpan::new(0, 30_000))));
        assert!(r.elements[0].describes.is_none());
        assert!(r.elements[2].on_screen);
        assert_eq!(
            r.elements[3].turn.as_ref().unwrap().span,
            TimeSpan::new(5_000, 9_000)
        );
        assert_eq!(r.elements[3].id, "elem-00004");
        let reading = &r.notes.transcriptions[0];
        assert_eq!(
            (reading.prompt.as_str(), reading.model.as_deref()),
            ("transcribe-video-shots-v1", Some("gemini-test"))
        );
        assert_eq!(
            (
                reading.sent.mime.as_str(),
                reading.sent.bytes,
                reading.sent.duration_ms
            ),
            ("video/mp4", 1234, Some(60_000))
        );
        assert_eq!(reading.time, TimeSpan::new(0, 60_000));
        // A transcription is not a description reading: none is listed.
        assert!(r.notes.descriptions.is_empty());
        assert!(r.notes.warnings.is_empty());
    }

    #[test]
    fn an_invalid_entry_is_dropped_whole_and_counted_by_why() {
        let r = read(
            &json!({
                "turns": [
                    {"speaker": "A", "start": "00:01.000", "end": "00:02.000", "text": "kept"},
                    {"speaker": "A", "start": "soon", "end": "00:02.000", "text": "bad time"},
                    {"speaker": "A", "start": "00:05.000", "end": "00:04.000", "text": "backwards"},
                    {"speaker": "A", "start": "05:00.000", "end": "05:01.000", "text": "after the end"},
                    {"speaker": "A", "start": "00:50.000", "end": "01:10.000", "text": "runs past the end"},
                    {"speaker": "A", "start": "00:03.000", "end": "00:04.000", "text": "   "},
                    {"speaker": 7, "start": "00:03.000", "end": "00:04.000", "text": "speaker a number"},
                    {"start": "00:03.000", "text": "no end"},
                    "a string",
                ],
                "on_screen": [],
            }),
            false,
        );
        let texts: Vec<&str> = r.elements.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["A: kept", "A: runs past the end"]);
        assert_eq!(
            r.elements[1].turn.as_ref().unwrap().span,
            TimeSpan::new(50_000, 60_000)
        );
        for (kind, n) in [
            (INVALID_TIME, 1),
            (END_BEFORE_START, 1),
            (PAST_DURATION, 1),
            (CLAMPED_TO_DURATION, 1),
            (EMPTY_TEXT, 1),
            (INVALID_ENTRY, 3),
        ] {
            assert_eq!(warned(&r, kind), n, "{kind}");
        }
    }

    #[test]
    fn overlapping_speech_is_kept_and_noted() {
        let r = read(
            &json!({"turns": [
                {"speaker": "A", "start": "00:00.000", "end": "00:10.000", "text": "I was saying"},
                {"speaker": "B", "start": "00:04.000", "end": "00:05.000", "text": "Sorry"},
                {"speaker": "A", "start": "00:06.000", "end": "00:07.000", "text": "own words"},
            ], "on_screen": []}),
            false,
        );
        assert_eq!(r.elements.len(), 3);
        assert_eq!(warned(&r, OVERLAPPING_SPEECH), 1);
    }

    #[test]
    fn shots_not_asked_for_are_not_placed() {
        let r = read(
            &json!({"turns": [], "on_screen": [], "shots": [{"start": "0:00", "end": "0:05", "description": "x"}]}),
            false,
        );
        assert!(r.elements.is_empty());
        assert_eq!(warned(&r, NOT_ASKED), 1);
    }

    #[test]
    fn with_the_speech_not_asked_a_reading_of_the_picture_needs_no_turns() {
        let p = video(60);
        let r = request(&p, &Options::default().with_speech(false)).unwrap();
        let shown = json!({"on_screen": [{"start": "0:01", "end": "0:04", "text": "Agenda"}]});
        let read = place(&p, &r, &shown.to_string(), None).unwrap();
        assert_eq!(read.elements.len(), 1);
        assert!(read.elements[0].on_screen);
        assert_eq!(read.notes.transcriptions[0].prompt, "screen-video-v1");
        // Turns given all the same are not taken.
        let both = json!({"turns": [{"speaker": "A", "start": "0:01", "end": "0:02", "text": "hi"}],
            "on_screen": []});
        let read = place(&p, &r, &both.to_string(), None).unwrap();
        assert!(read.elements.is_empty());
        assert_eq!(warned(&read, NOT_ASKED), 1);
    }

    #[test]
    fn a_repeated_label_and_a_repeated_caption_are_said_once() {
        let r = read(
            &json!({"turns": [{"speaker": "Speaker 1:", "start": "0:01", "end": "0:02", "text": "Speaker 1: hi"}],
            "on_screen": [
                {"start": "0:01", "end": "0:02", "text": "Agenda"},
                {"start": "0:02.5", "end": "0:03", "text": "Agenda"},
                {"start": "0:30", "end": "0:31", "text": "Agenda"},
            ]}),
            false,
        );
        let texts: Vec<&str> = r.elements.iter().map(|e| e.text.as_str()).collect();
        // At the same instant, what is shown before what is said.
        assert_eq!(texts, ["Agenda", "Speaker 1: hi", "Agenda"]);
        assert_eq!(
            r.elements[0].time,
            Some(Box::new(TimeSpan::new(1_000, 3_000)))
        );
    }

    #[test]
    fn an_answer_that_is_no_reading_is_refused_whole() {
        let p = video(10);
        let r = request(&p, &Options::default()).unwrap();
        for bad in [
            "",
            "Sorry, I can't help with that.",
            "[]",
            "{\"on_screen\": []}",
            "{\"turns\": 3}",
        ] {
            assert!(
                matches!(place(&p, &r, bad, None), Err(MediaError::Answer(_))),
                "{bad:?}"
            );
        }
        // A fenced answer is read.
        assert!(place(&p, &r, "```json\n{\"turns\": []}\n```", None).is_ok());
        let huge = format!(
            "{{\"turns\": [], \"x\": \"{}\"}}",
            "a".repeat(MAX_ANSWER_BYTES)
        );
        assert!(place(&p, &r, &huge, None).is_err());
    }

    #[test]
    fn an_end_a_rounding_past_the_recording_is_cut_and_not_counted() {
        let r = read(
            &json!({"turns": [
                {"speaker": "A", "start": "00:58.000", "end": "01:01.500", "text": "rounded"},
                {"speaker": "A", "start": "00:59.000", "end": "01:05.000", "text": "past"},
            ], "on_screen": []}),
            false,
        );
        assert_eq!(r.elements.len(), 1, "joined into one turn");
        assert_eq!(
            r.elements[0].turn.as_ref().unwrap().span,
            TimeSpan::new(58_000, 60_000)
        );
        assert_eq!(warned(&r, CLAMPED_TO_DURATION), 1);
    }

    #[test]
    fn a_key_stated_twice_drops_its_entry_or_refuses_the_answer() {
        let p = video(60);
        let r = request(&p, &Options::default()).unwrap();
        // In an entry: which text was meant cannot be told.
        let answer = r#"{"turns": [
            {"speaker": "A", "start": "0:01", "end": "0:02", "text": "kept"},
            {"speaker": "A", "start": "0:03", "end": "0:04", "text": "one", "text": "two"}
        ], "on_screen": [{"start": "0:01", "start": "0:09", "end": "0:10", "text": "x"}]}"#;
        let got = place(&p, &r, answer, None).unwrap();
        let texts: Vec<&str> = got.elements.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["A: kept"]);
        assert_eq!(warned(&got, REPEATED_KEY), 2);
        // In the answer itself: a list stated twice, the first one lost.
        let twice = r#"{"turns": [{"speaker": "A", "start": "0:01", "end": "0:02", "text": "hi"}], "turns": []}"#;
        let e = place(&p, &r, twice, None).unwrap_err();
        assert!(e.to_string().contains("`turns` twice"), "{e}");
        // A repeat deeper down, where nothing is read, is no matter.
        let deep = r#"{"turns": [], "on_screen": [], "extra": {"a": 1, "a": 2}}"#;
        assert!(place(&p, &r, deep, None).is_ok());
    }

    #[test]
    fn huge_negative_and_odd_numbers_are_no_times() {
        let r = read(
            &json!({"turns": [
                {"speaker": "A", "start": 1e20, "end": 1e21, "text": "huge"},
                {"speaker": "A", "start": -5, "end": 3, "text": "negative"},
                {"speaker": "A", "start": "1e3", "end": "2e3", "text": "exponent"},
                {"speaker": "A", "start": "٠١:٠٢", "end": "٠١:٠٣", "text": "other digits"},
                {"speaker": "A", "start": u64::MAX, "end": u64::MAX, "text": "max"},
                {"speaker": "A", "start": 1e9, "end": 1e9, "text": "a time, far past the end"},
                {"speaker": "A", "start": 1.5, "end": 2.25, "text": "seconds"},
            ], "on_screen": []}),
            false,
        );
        let texts: Vec<&str> = r.elements.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["A: seconds"]);
        assert_eq!(warned(&r, INVALID_TIME), 5);
        assert_eq!(warned(&r, PAST_DURATION), 1);
        // A number past what a float holds is no JSON at all: refused
        // whole, loudly, never a panic.
        let p = video(60);
        let req = request(&p, &Options::default()).unwrap();
        for bad in [
            r#"{"turns": [{"start": 1e400, "end": 2, "text": "x"}]}"#,
            r#"{"turns": [{"start": NaN, "end": 2, "text": "x"}]}"#,
        ] {
            assert!(matches!(
                place(&p, &req, bad, None),
                Err(MediaError::Answer(_))
            ));
        }
    }

    #[test]
    fn unicode_is_counted_by_character_and_a_wide_colon_is_a_label_s() {
        let long = "語".repeat(MAX_ENTRY_CHARS);
        let r = read(
            &json!({"turns": [
                {"speaker": "話者1：", "start": "0:01", "end": "0:02", "text": "話者1： こんにちは"},
                {"speaker": "B", "start": "0:10", "end": "0:20", "text": long},
                {"speaker": "C", "start": "0:30", "end": "0:31", "text": format!("{long}語")},
                {"speaker": "D", "start": "0:40", "end": "0:41", "text": "\u{0}\u{7}\n\t"},
            ], "on_screen": []}),
            false,
        );
        assert_eq!(r.elements[0].text, "話者1: こんにちは");
        assert_eq!(r.elements.len(), 2);
        assert_eq!(warned(&r, ENTRY_TOO_LONG), 1);
        assert_eq!(warned(&r, EMPTY_TEXT), 1);
    }

    #[test]
    fn entries_past_the_limit_are_dropped_and_counted() {
        let many: Vec<Value> = (0..MAX_ENTRIES + 5)
            .map(|i| json!({"speaker": "A", "start": "0:01", "end": "0:02", "text": format!("w{i}")}))
            .collect();
        let r = read(&json!({"turns": many, "on_screen": []}), false);
        assert_eq!(warned(&r, PAST_ENTRY_LIMIT), 5);
    }
}
