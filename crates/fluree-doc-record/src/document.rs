//! A record read as a document, by a reading plan.

use crate::plan::{is_field, reads, ContentKind, ReadingPlan, TrackRole};
use crate::record::{
    hash_table, heap, Blocks, Budget, Field, Metered, Quoted, Record, Segment, Track,
};
use crate::tables::{groups_footprint, groups_known_within, occurrences_within, Occurrences};
use crate::values::moment;
use crate::RecordError;
use fluree_doc_model::{DocumentInfo, Element, GroupOccurrence, TimeSpan, TrackSpan, Turn};
use fluree_doc_transcript::{caption_turn_spans_within, Caption};
use std::collections::{BTreeSet, HashSet};
use std::mem::size_of;
use std::ops::Range;

/// The classes of what a record reads as.
const TITLE: &str = "doco:SectionTitle";
const PARAGRAPH: &str = "doco:Paragraph";

/// A record read as a document.
#[derive(Debug, Clone)]
pub struct Converted {
    /// The content, in the plan's order, then the tracks in the recording's.
    pub elements: Vec<Element>,
    /// The document's title and dates, from the fields the plan names.
    pub info: DocumentInfo,
    /// What in the record did not fit the plan, a date field that holds no
    /// date, and what its reader left out ([`Record::warnings`]). The
    /// record is read all the same, and this is where it says so.
    pub warnings: Vec<String>,
}

/// Read `record` as `plan` says, with no memory limit: what
/// [`read_document_within`] does, past any limit.
///
/// Every element carries the path of the field it was read from, or of the
/// track for what was said, and the field's name ([`Element::source_path`],
/// [`Element::source_field`]), and is classified as `declared`: its class
/// is what the plan says its field is, and nothing about it was inferred.
///
/// An element read from a field inside a repeating group carries the
/// occurrence it was read from ([`Element::group`]): the innermost group,
/// as [`tables`](fn@crate::tables) names it, and the occurrence's place
/// through the occurrences enclosing it (`2.1`), as the tables number
/// their rows. The groups are those the record shows ([`groups`](crate::groups))
/// and those the plan declares for its kind ([`ReadingPlan::groups`]), so
/// that a group the kind repeats is stated where this record holds it once.
/// A turn or a section read from a track carries the segments it was
/// assembled from and its place among the track's elements
/// ([`Element::track_span`]). The document states the record's notation
/// and its root ([`DocumentInfo::record_syntax`], [`DocumentInfo::record_root`]).
///
/// A field inside one the same content entry reads (an XML link inside a
/// paragraph, whose text the paragraph's value holds: see [`crate::xml::read`])
/// is not read again on its own.
pub fn read_document(record: &Record, plan: &ReadingPlan) -> Converted {
    read_into(record, plan, &mut Budget::unbounded()).expect("no budget is spent past usize::MAX")
}

/// Read `record` as `plan` says ([`read_document`]), spending `budget` on
/// what is read of it: the document's budget the record was read with
/// ([`crate::read_within`]), which holds the record already.
///
/// The elements made are spent as every reader spends its elements, at the
/// budget's unit costs, which cover what any output makes of them
/// ([`Budget::spend_elements`], [`Budget::spend_text`]): each element, its
/// text, and the path, the field name and the group occurrence it carries,
/// which DoCO writes beside it. What reading builds besides is spent block
/// by block, each before it is allocated ([`Budget::spend_blocks`]): the
/// list of elements as it grows, the fields each content entry reads, the
/// groups and where each field sits among their occurrences (given back
/// once the content is read, the lookups placing the fields once all are
/// placed), the document's title, the captions and sections of the
/// tracks, and every block grouping the captions into turns allocates
/// (each given back as it is freed, so what stays spent is the turns). A
/// field is read a paragraph at a time, never copied whole. The record is
/// not spent again: a caller holding one read with another budget spends
/// it first (`budget.spend_blocks(record_footprint(&record))`). A record
/// whose document would pass the budget is refused with
/// [`RecordError::TooLarge`] as soon as it does, the budget left as it was.
pub fn read_document_within(
    record: &Record,
    plan: &ReadingPlan,
    budget: &mut Budget,
) -> Result<Converted, RecordError> {
    crate::record::attempt(budget, |budget| read_into(record, plan, budget))
}

fn read_into(
    record: &Record,
    plan: &ReadingPlan,
    budget: &mut Budget,
) -> Result<Converted, RecordError> {
    let tag = record.syntax.tag();
    let live = || record.fields.iter().filter(|f| !plan.is_null(&f.value));
    // Made at its length: collected from a filter, a list starts at four.
    let count = live().count();
    budget.charge(heap(size_of::<&Field>() * count))?;
    let mut all = Vec::with_capacity(count);
    all.extend(live());
    let live = all;
    budget.charge(
        heap(record.warnings.len() * size_of::<String>())
            + record.warnings.iter().map(|w| heap(w.len())).sum::<usize>(),
    )?;
    let mut warnings = record.warnings.clone();
    let mut elements = Vec::new();

    // The groups, and the occurrence each field is in: only for a plan
    // that reads fields, and only when a field it reads can be in a group
    // (a field inside one, or a container holding one). A plan reading a
    // media asset's title alone does not place its every attribute.
    let mut groups = if plan.content.is_empty() {
        BTreeSet::new()
    } else {
        groups_known_within(record, &plan.groups, budget)?
    };
    let placed = groups.iter().any(|g| {
        plan.content
            .iter()
            .any(|c| is_field(&c.field, g) || is_field(g, &c.field))
    });
    let occurrences = if placed {
        Some(occurrences_within(record, &groups, budget)?)
    } else {
        // Given back now rather than held while the content is read.
        budget.release(groups_footprint(&groups));
        groups.clear();
        None
    };

    // Content, in the plan's order.
    for content in &plan.content {
        let read = || {
            live.iter()
                .filter(|f| reads(record.syntax, f, &content.field))
                .copied()
        };
        // The list and the set of its paths, made at their size.
        let n = read().count();
        budget.charge(heap(n * size_of::<&Field>()) + hash_table::<&str>(n))?;
        let mut all = Vec::with_capacity(n);
        all.extend(read());
        let read: Vec<&Field> = all;
        let paths: HashSet<&str> = read.iter().map(|f| f.path.as_str()).collect();
        for f in read.iter().filter(|f| !inside_one_of(&f.path, &paths)) {
            budget.charge(heap(f.path.len()) + heap(f.name.len()))?;
            let group = match &occurrences {
                Some(o) => occurrence_of(record, o, f, budget)?,
                None => None,
            };
            let at = Source::of(f, group);
            let level = match content.kind {
                ContentKind::Title => 1,
                ContentKind::Heading => 2,
                ContentKind::Text => {
                    for p in paragraphs(&f.value) {
                        spend(budget, p, &at)?;
                        let e = paragraph(lines_joined(p), None, &at, tag);
                        budget.push(&mut elements, e, &[])?;
                    }
                    continue;
                }
            };
            spend(budget, &f.value, &at)?;
            // A field's title or heading names its own value: the fields
            // read after it are the record's, not its section's
            // ([`Element::in_place`]). A sections track's headings do
            // govern what was said under them.
            let e = Element {
                in_place: true,
                ..heading(collapse(&f.value), level, &at, tag)
            };
            budget.push(&mut elements, e, &[])?;
        }
    }

    // Tracks, in the recording's order. A section is a heading under the
    // title when the document has one.
    // Done with: the occurrences, then the groups they name.
    if let Some(o) = occurrences {
        budget.release(o.footprint());
    }
    budget.release(groups_footprint(&groups));
    drop(groups);

    let titled = elements
        .iter()
        .any(|e| e.kind == TITLE && e.level == Some(1));
    let section_level = if titled { 2 } else { 1 };
    let read = read_tracks(record, plan, budget)?;
    // Each element's place among those read from its track.
    let (mut turns_read, mut sections_read) = (0, 0);
    // One track is read for a role, the first given that holds text: a
    // track given after it that holds text too is said to be left, so that
    // captions in a second language are not lost unseen.
    for (role, what) in [
        (TrackRole::Speech, "speech"),
        (TrackRole::Sections, "sections"),
    ] {
        let mut holding = tracks_holding(record, plan, role);
        let Some((chosen, _)) = holding.next() else {
            continue;
        };
        for (left, _) in holding.filter(|(t, _)| t.name != chosen.name) {
            let warning = budget.written(&[
                &"track `",
                &Quoted(&left.name),
                &"` holds ",
                &what,
                &" too and is not read: the ",
                &what,
                &" read is track `",
                &Quoted(&chosen.name),
                &"`'s",
            ])?;
            budget.push(&mut warnings, warning, &[])?;
        }
    }
    for part in read.parts {
        if let Some(s) = part.section {
            // Its title was spent at its block with the section, and is
            // spent again as the element's text. Its span is the section's
            // `time`, not a turn: a turn is speech, and nobody says a
            // chapter's title.
            spend(budget, &s.title, &s.at)?;
            sections_read += 1;
            let span = boxed_span(budget, s.segment, s.segment, sections_read)?;
            let section = Element {
                time: Some(Box::new(TimeSpan::new(s.start_ms, s.end_ms))),
                track_span: Some(span),
                ..heading(s.title, section_level, &s.at, tag)
            };
            budget.push(&mut elements, section, &[])?;
        }
        // Grouping the captions into turns, charged as it allocates and
        // given back what it frees: what stays charged is the turns it
        // returns, which become elements.
        let said = &read.captions[part.said.clone()];
        let mut meter = Metered {
            budget: &mut *budget,
            refused: None,
        };
        let turns = caption_turn_spans_within(said, &mut meter).map_err(|_| {
            RecordError::TooLarge(meter.refused.take().expect("refused by the budget"))
        })?;
        for (turn, text, from) in turns {
            // Its words and speaker were spent at their blocks with the
            // turns, and its text is spent again as the element's.
            spend(budget, &text, &read.speech)?;
            turns_read += 1;
            // The captions it was read from, by the segments they are.
            let segment = |caption: usize| read.segments[part.said.start + caption];
            let span = boxed_span(
                budget,
                segment(from.start),
                segment(from.end - 1),
                turns_read,
            )?;
            let e = Element {
                track_span: Some(span),
                ..paragraph(text, Some(turn), &read.speech, tag)
            };
            budget.push(&mut elements, e, &[])?;
        }
    }
    for (i, e) in elements.iter_mut().enumerate() {
        e.id = format!("elem-{:05}", i + 1);
    }

    // The record's notation and root, the document's title and dates.
    let mut info = DocumentInfo::default();
    budget.charge(heap(tag.len()))?;
    info.record_syntax = Some(tag.to_string());
    if !record.root.is_empty() {
        info.record_root = Some(budget.copy(&record.root)?);
    }
    let first = |field: &Option<String>| -> Option<&Field> {
        let field = field.as_deref()?;
        live.iter()
            .find(|f| reads(record.syntax, f, field))
            .copied()
    };
    if let Some(f) = first(&plan.title) {
        budget.charge(heap(f.value.len()))?;
        info.title = Some(collapse(&f.value));
    }
    for (named, slot, what) in [
        (&plan.created, &mut info.created, "created"),
        (&plan.modified, &mut info.modified, "modified"),
    ] {
        let Some(f) = first(named) else { continue };
        // A moment is the value trimmed, and five bytes more at most
        // (`20230101` is `2023-01-01`), charged before it is made.
        let most = heap(f.value.trim().len() + 5);
        budget.charge(most)?;
        match moment(&f.value) {
            Some(v) => *slot = Some(v),
            None => {
                budget.release(most);
                // A warning names the field and the value, it need not
                // hold them: each is quoted as an error quotes the text
                // ([`Quoted`]), cut when long, its controls escaped.
                let warning = budget.written(&[
                    &"`",
                    &Quoted(&f.path),
                    &"` holds `",
                    &Quoted(&f.value),
                    &"`, which is not a date: the document's `",
                    &what,
                    &"` is left unstated",
                ])?;
                budget.push(&mut warnings, warning, &[])?;
            }
        }
    }

    Ok(Converted {
        elements,
        info,
        warnings,
    })
}

/// Where in its track an element was read, in the box the element holds,
/// the box charged to `budget` before it is made: the one way the reader
/// makes a [`TrackSpan`].
fn boxed_span(
    budget: &mut Budget,
    first_segment: usize,
    last_segment: usize,
    ordinal: usize,
) -> Result<Box<TrackSpan>, RecordError> {
    budget.charge(heap(size_of::<TrackSpan>()))?;
    Ok(Box::new(TrackSpan {
        first_segment,
        last_segment,
        ordinal,
    }))
}

/// Spend an element read from `at` whose text is `text`, or no longer than
/// it, before it is built: as every reader spends an element, at the
/// budget's unit costs, which cover what any output makes of it. The
/// element ([`Budget::spend_elements`]: its strings, its class and its id
/// among them), its text, and the path and the field's name it carries,
/// which DoCO writes as text beside it ([`Budget::spend_text`]). Its slot
/// in the list keeping it is spent as the list grows ([`Blocks::push`]).
fn spend(budget: &mut Budget, text: &str, at: &Source) -> Result<(), RecordError> {
    budget.spend_elements(1)?;
    budget.spend_text(text)?;
    budget.spend_text(&at.path)?;
    budget.spend_text(&at.field)?;
    if let Some(g) = &at.group {
        // The element's box holding it, and its strings.
        budget.charge(heap(size_of::<GroupOccurrence>()))?;
        budget.spend_text(&g.name)?;
        budget.spend_text(&g.position)?;
    }
    Ok(())
}

/// The occurrence of a group field `f` of `record` was read from, when it
/// is inside one ([`Occurrences`]): its name and its place, each charged
/// at its block before it is made.
fn occurrence_of(
    record: &Record,
    occurrences: &Occurrences<'_>,
    f: &Field,
    budget: &mut Budget,
) -> Result<Option<GroupOccurrence>, RecordError> {
    // `f` is borrowed from the record's fields: its place among them.
    let index = record
        .fields
        .element_offset(f)
        .expect("a field read is one of the record's");
    let Some((name, len)) = occurrences.of(index) else {
        return Ok(None);
    };
    budget.charge(heap(name.len()) + heap(len))?;
    Ok(Some(GroupOccurrence {
        name: name.to_string(),
        position: occurrences.position(index, len),
    }))
}

/// A part of the recording: the section that opens it, when one does, and
/// what was said until the next, as a range of the captions read.
struct Part {
    section: Option<Section>,
    said: Range<usize>,
}

struct Section {
    start_ms: u64,
    end_ms: u64,
    title: String,
    at: Source,
    /// The segment it was read from: its place in its track, from 1.
    segment: usize,
}

struct ReadTracks {
    parts: Vec<Part>,
    /// What was said, in the order it was said.
    captions: Vec<Caption>,
    /// The segment each caption was read from, beside it: its place in
    /// its track, from 1, as the track's table numbers its rows.
    segments: Vec<usize>,
    /// The speech track that was read, and its words' field.
    speech: Source,
}

/// Where an element was read from: a field's path or a track's, the name
/// of the field holding its text, and the occurrence of the group the
/// field is in, when it is in one.
#[derive(Clone, Default)]
struct Source {
    path: String,
    field: String,
    group: Option<GroupOccurrence>,
}

impl Source {
    fn of(f: &Field, group: Option<GroupOccurrence>) -> Self {
        Self {
            path: f.path.clone(),
            field: f.name.clone(),
            group,
        }
    }
}

/// Whether `path` is under one of `paths`: a step below it, or more.
fn inside_one_of(path: &str, paths: &HashSet<&str>) -> bool {
    path.match_indices('/')
        .skip(1)
        .any(|(at, _)| paths.contains(&path[..at]))
}

/// The value of `field` in a segment, when it holds one.
fn value_of<'a>(segment: &'a Segment, field: &str, plan: &ReadingPlan) -> Option<&'a str> {
    segment
        .fields
        .iter()
        .find(|f| f.name == field && !plan.is_null(&f.value))
        .map(|f| f.value.as_str())
}

/// The first track given for `role` that the record holds text in.
fn track_for<'a>(
    record: &'a Record,
    plan: &'a ReadingPlan,
    role: TrackRole,
) -> Option<(&'a Track, &'a str)> {
    tracks_holding(record, plan, role).next()
}

/// The tracks given for `role` that the record holds text in, with the
/// field each is read by, in the plan's order.
fn tracks_holding<'a>(
    record: &'a Record,
    plan: &'a ReadingPlan,
    role: TrackRole,
) -> impl Iterator<Item = (&'a Track, &'a str)> + 'a {
    plan.tracks
        .iter()
        .filter(move |rule| rule.role == role)
        .filter_map(move |rule| {
            let track = record.tracks.iter().find(|t| t.name == rule.track)?;
            track
                .segments
                .iter()
                .any(|s| value_of(s, &rule.field, plan).is_some())
                .then_some((track, rule.field.as_str()))
        })
}

fn read_tracks(
    record: &Record,
    plan: &ReadingPlan,
    budget: &mut Budget,
) -> Result<ReadTracks, RecordError> {
    let mut sections: Vec<Section> = Vec::new();
    if let Some((track, field)) = track_for(record, plan, TrackRole::Sections) {
        for (at, s) in track.segments.iter().enumerate() {
            let Some(value) = value_of(s, field, plan) else {
                continue;
            };
            let strings = [value.len(), track.path.len(), field.len()];
            budget.charge(strings.into_iter().map(heap).sum())?;
            let section = Section {
                start_ms: s.start_ms,
                end_ms: s.end_ms,
                title: collapse(value),
                at: Source {
                    path: track.path.clone(),
                    field: field.to_string(),
                    group: None,
                },
                segment: at + 1,
            };
            budget.push(&mut sections, section, &[])?;
        }
        // A track is kept in the order its segments were logged, which is
        // not always the order they play in.
        sections.sort_by_key(|s| s.start_ms);
    }

    let mut captions: Vec<Caption> = Vec::new();
    let mut segments: Vec<usize> = Vec::new();
    let mut speech = Source::default();
    if let Some((track, field)) = track_for(record, plan, TrackRole::Speech) {
        speech = Source {
            path: budget.copy(&track.path)?,
            field: budget.copy(field)?,
            group: None,
        };
        for (at, s) in track.segments.iter().enumerate() {
            let Some(text) = value_of(s, field, plan) else {
                continue;
            };
            budget.charge(heap(text.len()))?;
            let caption = Caption {
                start_ms: s.start_ms,
                end_ms: s.end_ms,
                text: text.to_string(),
            };
            budget.push(&mut captions, caption, &[])?;
            budget.push(&mut segments, at + 1, &[])?;
        }
        // Both sorts are stable and sort the same keys from the same
        // order, each segment's start, so each segment stays beside its
        // caption.
        captions.sort_by_key(|c| c.start_ms);
        segments.sort_by_key(|&n| track.segments[n - 1].start_ms);
    }

    // What is said belongs to the section that was open when it began. A
    // turn never runs across the start of one: the first words of a story
    // are not the last of the one before.
    if sections.is_empty() && captions.is_empty() {
        return Ok(ReadTracks {
            parts: Vec::new(),
            captions,
            segments,
            speech,
        });
    }
    budget.charge(heap((sections.len() + 1) * size_of::<Part>()))?;
    let mut parts: Vec<Part> = Vec::with_capacity(sections.len() + 1);
    // The captions said before `start`, from `from` on.
    let until =
        |from: usize, start: u64| from + captions[from..].partition_point(|c| c.start_ms < start);
    let first_start = sections.first().map_or(u64::MAX, |s| s.start_ms);
    let mut from = until(0, first_start);
    if from > 0 {
        parts.push(Part {
            section: None,
            said: 0..from,
        });
    }
    budget.charge(heap(sections.len() * size_of::<u64>()))?;
    let starts: Vec<u64> = sections.iter().map(|s| s.start_ms).collect();
    for (i, section) in sections.into_iter().enumerate() {
        let next_start = starts.get(i + 1).copied().unwrap_or(u64::MAX);
        let to = until(from, next_start);
        parts.push(Part {
            section: Some(section),
            said: from..to,
        });
        from = to;
    }

    Ok(ReadTracks {
        parts,
        captions,
        segments,
        speech,
    })
}

fn element(kind: &str, text: String, at: &Source, tag: &'static str) -> Element {
    Element {
        source_path: Some(at.path.clone()),
        source_field: Some(at.field.clone()),
        group: at.group.clone().map(Box::new),
        // The class of every element is what the plan says its field is.
        // Nothing about it was inferred.
        ..Element::new(kind, text, tag, "declared")
    }
}

fn heading(text: String, level: usize, at: &Source, tag: &'static str) -> Element {
    Element {
        level: Some(level),
        ..element(TITLE, text, at, tag)
    }
}

fn paragraph(text: String, turn: Option<Turn>, at: &Source, tag: &'static str) -> Element {
    Element {
        turn,
        ..element(PARAGRAPH, text, at, tag)
    }
}

/// Text on one line, its runs of whitespace single spaces: a string as
/// long as `text`, at most, allocated once at that length.
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// The lines of `text`, broken at `\n`, `\r\n` or `\r`: what
/// `str::split('\n')` gives once every break is a `\n`, the empty line
/// after a final break included.
fn lines(text: &str) -> impl Iterator<Item = &str> + '_ {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        match text.find(['\r', '\n']) {
            Some(at) => {
                let after = if text[at..].starts_with("\r\n") { 2 } else { 1 };
                rest = Some(&text[at + after..]);
                Some(&text[..at])
            }
            None => {
                rest = None;
                Some(text)
            }
        }
    })
}

/// The paragraphs of a value, each the stretch of it that holds its lines,
/// one at a time: nothing is copied, and [`lines_joined`] makes one the
/// text it reads as.
///
/// Where the value separates them with blank lines, a line break inside
/// one is a wrap and the lines are one paragraph. Where it has none, every
/// line is a paragraph: that is how an export writes prose it holds in one
/// field.
fn paragraphs(value: &str) -> impl Iterator<Item = &str> + '_ {
    let blank = |l: &str| l.trim().is_empty();
    let separated = lines(value)
        .zip(lines(value).skip(1))
        .any(|(a, b)| blank(a) && !blank(b));
    let mut all = lines(value).peekable();
    std::iter::from_fn(move || {
        let first = all.find(|l| !blank(l))?;
        let mut last = first;
        if separated {
            while let Some(l) = all.next_if(|l| !blank(l)) {
                last = l;
            }
        }
        // Both are slices of `value`: the stretch from the first to the
        // end of the last.
        let start = first.as_ptr() as usize - value.as_ptr() as usize;
        let end = last.as_ptr() as usize - value.as_ptr() as usize + last.len();
        Some(value[start..end].trim())
    })
}

/// A paragraph's text: its lines trimmed and joined by a space, in a
/// string as long as the stretch holding them, at most.
fn lines_joined(paragraph: &str) -> String {
    let mut out = String::with_capacity(paragraph.len());
    for line in lines(paragraph).map(str::trim).filter(|l| !l.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Content, TrackRule};
    use crate::record::Syntax;
    use crate::{json, xml};

    fn web() -> ReadingPlan {
        serde_json::from_str(
            r#"{
            "nullValues": ["null"],
            "title": "title",
            "created": "published",
            "content": [
                { "field": "title", "kind": "title" },
                { "field": "lead" },
                { "field": "body" }
            ]
        }"#,
        )
        .unwrap()
    }

    const ARTICLE: &str = "<record>\
        <id>50417</id>\
        <body>The council explains its decision.\nTaxes stay flat.</body>\
        <title>The city council\n  passes its budget</title>\
        <lead>The café session ran three hours.</lead>\
        <published>2024-11-03T14:05:09.317Z</published>\
        <subject>null</subject>\
        </record>";

    #[test]
    fn content_reads_in_the_plan_s_order_and_says_where_it_was() {
        let c = read_document(&xml::read(ARTICLE).unwrap(), &web());
        let read: Vec<(&str, Option<usize>, &str, Option<&str>)> = c
            .elements
            .iter()
            .map(|e| {
                (
                    e.kind.as_str(),
                    e.level,
                    e.text.as_str(),
                    e.source_path.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                (
                    "doco:SectionTitle",
                    Some(1),
                    "The city council passes its budget",
                    Some("/record/title")
                ),
                (
                    "doco:Paragraph",
                    None,
                    "The café session ran three hours.",
                    Some("/record/lead")
                ),
                (
                    "doco:Paragraph",
                    None,
                    "The council explains its decision.",
                    Some("/record/body")
                ),
                (
                    "doco:Paragraph",
                    None,
                    "Taxes stay flat.",
                    Some("/record/body")
                ),
            ]
        );
        assert_eq!(c.elements[0].id, "elem-00001");
        assert_eq!(c.elements[3].id, "elem-00004");
        assert!(c
            .elements
            .iter()
            .all(|e| e.provenance == "xml" && e.evidence == "declared" && e.bbox.is_none()));
    }

    #[test]
    fn the_title_and_dates_come_from_the_fields_the_plan_names() {
        let c = read_document(&xml::read(ARTICLE).unwrap(), &web());
        assert_eq!(
            c.info.title.as_deref(),
            Some("The city council passes its budget")
        );
        assert_eq!(c.info.created.as_deref(), Some("2024-11-03T14:05:09.317Z"));
        assert_eq!(c.info.modified, None);
        assert!(c.info.creators.is_empty());
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);

        let plan = ReadingPlan {
            title: Some("name".into()),
            created: Some("made".into()),
            modified: Some("changed".into()),
            ..Default::default()
        };
        let c = read_document(
            &xml::read(
                "<r><name>A  title\n on two lines</name><made>20260914063000</made>\
                 <changed>soonish</changed></r>",
            )
            .unwrap(),
            &plan,
        );
        assert_eq!(c.info.title.as_deref(), Some("A title on two lines"));
        assert_eq!(c.info.created.as_deref(), Some("2026-09-14T06:30:00"));
        // Not a date: left unstated, and said.
        assert_eq!(c.info.modified, None);
        assert_eq!(c.warnings.len(), 1);
        assert!(c.warnings[0].contains("/r/changed") && c.warnings[0].contains("not a date"));
        assert!(c.warnings[0].contains("`soonish`"), "{}", c.warnings[0]);
        // Only content is read: the title field is not an element unless
        // the plan reads it.
        assert!(c.elements.is_empty());
    }

    // A warning names a value that is not a date, and need not hold it:
    // a long one is cut, at a character.
    #[test]
    fn a_long_value_that_is_no_date_is_quoted_cut() {
        let plan = ReadingPlan {
            created: Some("made".into()),
            ..Default::default()
        };
        let long = "é".repeat(100_000);
        let c = read_document(
            &xml::read(&format!("<r><made>{long}</made></r>")).unwrap(),
            &plan,
        );
        assert_eq!(c.warnings.len(), 1);
        let quoted = format!("`{}…`", "é".repeat(crate::record::QUOTED));
        assert!(c.warnings[0].contains(&quoted), "{}", c.warnings[0]);
        assert!(c.warnings[0].len() < 300, "{}", c.warnings[0].len());
        // One of the length kept is quoted whole.
        let whole = "é".repeat(crate::record::QUOTED);
        let c = read_document(
            &xml::read(&format!("<r><made>{whole}</made></r>")).unwrap(),
            &plan,
        );
        assert!(
            c.warnings[0].contains(&format!("`{whole}`")),
            "{}",
            c.warnings[0]
        );
    }

    // A warning quotes the field and the value as an error quotes the
    // text: a control or a bidirectional control in either is escaped, so
    // it cannot end the line or reorder the message after it, and each is
    // cut at the same length.
    #[test]
    fn a_value_that_is_no_date_is_quoted_escaped() {
        let plan = ReadingPlan {
            created: Some("made\u{202E}".into()),
            ..Default::default()
        };
        let record = crate::json::read(r#"{"made\u202E": "\u001b[31mnot\nyet\u2066"}"#).unwrap();
        let c = read_document(&record, &plan);
        assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);
        let w = &c.warnings[0];
        assert!(
            w.starts_with(
                "`/made\\u{202e}` holds `\\u{1b}[31mnot\\nyet\\u{2066}`, which is not a date"
            ),
            "{w}"
        );
        assert!(
            !w.chars()
                .any(|c| c.is_control() || c == '\u{202E}' || c == '\u{2066}'),
            "{w:?}"
        );
        // Escapes count as one character each: a value of controls is cut
        // where a value of letters is.
        let long = "\u{202E}".repeat(1_000);
        let record = crate::json::read(&format!(r#"{{"made\u202E": "{long}"}}"#)).unwrap();
        let c = read_document(&record, &plan);
        let quoted = format!("`{}…`", "\\u{202e}".repeat(crate::record::QUOTED));
        assert!(c.warnings[0].contains(&quoted), "{}", c.warnings[0]);
    }

    #[test]
    fn an_attribute_qualifies_its_element_and_is_not_its_text() {
        let record = xml::read(
            "<record><title lang=\"fr\">Résumé approved</title>\
             <body class=\"lead\"><p n=\"1\">One.</p></body>\
             <published tz=\"UTC\">2024-11-03</published></record>",
        )
        .unwrap();
        let c = read_document(&record, &web());
        let read: Vec<&str> = c.elements.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(read, ["Résumé approved", "One."]);
        assert_eq!(c.info.title.as_deref(), Some("Résumé approved"));
        assert_eq!(c.info.created.as_deref(), Some("2024-11-03"));
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        // Named, an attribute is read like any field.
        let plan = ReadingPlan {
            content: vec![Content {
                field: "title/@lang".into(),
                kind: ContentKind::Text,
            }],
            ..Default::default()
        };
        let c = read_document(&record, &plan);
        let read: Vec<&str> = c.elements.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(read, ["fr"]);
        // A JSON key that opens with `@` is a key, not an attribute.
        let json = json::read(r#"{"body": {"@value": "Two."}}"#).unwrap();
        let plan = ReadingPlan {
            content: vec![Content {
                field: "body".into(),
                kind: ContentKind::Text,
            }],
            ..Default::default()
        };
        assert_eq!(read_document(&json, &plan).elements[0].text, "Two.");
    }

    #[test]
    fn a_null_value_is_no_value() {
        let plan = ReadingPlan {
            content: vec![Content {
                field: "subject".into(),
                kind: ContentKind::Text,
            }],
            ..web()
        };
        let c = read_document(&xml::read(ARTICLE).unwrap(), &plan);
        assert!(c.elements.is_empty());
    }

    #[test]
    fn a_json_record_reads_the_same_way() {
        let plan = ReadingPlan {
            content: vec![
                Content {
                    field: "headline".into(),
                    kind: ContentKind::Title,
                },
                Content {
                    field: "text".into(),
                    kind: ContentKind::Text,
                },
            ],
            ..Default::default()
        };
        let record =
            json::read(r#"{"text": ["One.\n\nTwo,\nmore."], "headline": "Heading"}"#).unwrap();
        let c = read_document(&record, &plan);
        let read: Vec<(&str, &str)> = c
            .elements
            .iter()
            .map(|e| (e.text.as_str(), e.source_path.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(
            read,
            [
                ("Heading", "/headline"),
                ("One.", "/text/0"),
                ("Two, more.", "/text/0")
            ]
        );
        assert!(c.elements.iter().all(|e| e.provenance == "json"));
    }

    #[test]
    fn a_field_s_heading_governs_no_field_read_after_it() {
        // The plan reads every episode's title, then every guest: read as
        // sections, episode 1's guest would sit under episode 2's title.
        let plan: ReadingPlan = serde_json::from_str(
            r#"{"content": [
                { "field": "title", "kind": "title" },
                { "field": "episodes/title", "kind": "heading" },
                { "field": "episodes/guests/name" }
            ]}"#,
        )
        .unwrap();
        let record = json::read(
            r#"{"title": "Harbour season",
                "episodes": [{"title": "Docking", "guests": [{"name": "Lena Holt"}]},
                             {"title": "Storms", "guests": [{"name": "Omar Diaz"}]}]}"#,
        )
        .unwrap();
        let c = read_document(&record, &plan);
        assert!(c
            .elements
            .iter()
            .filter(|e| e.kind == TITLE)
            .all(|e| e.in_place));
        let doco = fluree_doc_model::to_doco(&c.elements, &Default::default());
        let v: serde_json::Value = serde_json::from_str(&doco).unwrap();
        let graph = v["@graph"].as_array().unwrap();
        assert!(
            !graph.iter().any(|n| n["@type"] == "doco:Section"),
            "a record field opened a section: {doco}"
        );
        // Each name is still the field it was read from.
        let guest = graph
            .iter()
            .find(|n| n["nif:isString"] == "Lena Holt")
            .unwrap();
        assert_eq!(guest["doc:sourcePath"], "/episodes/0/guests/0/name");
    }

    /// Each element's text and the occurrence it states, as `(name,
    /// position)`.
    fn occurrences(c: &Converted) -> Vec<(&str, Option<(&str, &str)>)> {
        c.elements
            .iter()
            .map(|e| {
                let g = e.group.as_ref();
                (
                    e.text.as_str(),
                    g.map(|g| (g.name.as_str(), g.position.as_str())),
                )
            })
            .collect()
    }

    fn reading(fields: &[&str]) -> ReadingPlan {
        ReadingPlan {
            content: fields
                .iter()
                .map(|f| Content {
                    field: f.to_string(),
                    kind: ContentKind::Text,
                })
                .collect(),
            ..Default::default()
        }
    }

    const SEASON: &str = "<season><title>Harbour season</title>\
        <episode><title>Docking</title>\
          <guest><name>Lena Holt</name></guest><guest><name>Omar Diaz</name></guest></episode>\
        <episode><title>Storms</title><guest><name>Omar Diaz</name></guest></episode>\
        </season>";

    #[test]
    fn a_field_in_a_nested_group_states_its_occurrence_through_its_parents() {
        let record = xml::read(SEASON).unwrap();
        let c = read_document(
            &record,
            &reading(&["title", "episode/title", "episode/guest/name"]),
        );
        assert_eq!(
            occurrences(&c),
            [
                // Outside every group: none stated.
                ("Harbour season", None),
                ("Docking", Some(("episode", "1"))),
                ("Storms", Some(("episode", "2"))),
                ("Lena Holt", Some(("episode/guest", "1.1"))),
                ("Omar Diaz", Some(("episode/guest", "1.2"))),
                // The second episode's only guest: the first inside it,
                // though XML numbers no step of its path.
                ("Omar Diaz", Some(("episode/guest", "2.1"))),
            ]
        );
        assert_eq!(
            c.elements[5].source_path.as_deref(),
            Some("/season/episode[2]/guest/name")
        );
        // The places are the tables' rows, counted from 1 through their
        // parents.
        let tables = crate::tables(&record, &crate::groups(&record));
        let guests = tables.iter().find(|t| t.name == "episode/guest").unwrap();
        let rows: Vec<(usize, Option<usize>)> =
            guests.rows.iter().map(|r| (r.position, r.parent)).collect();
        assert_eq!(rows, [(0, Some(0)), (1, Some(0)), (0, Some(1))]);
    }

    #[test]
    fn a_json_array_of_one_object_is_a_group_of_one() {
        let record = json::read(
            r#"{"title": "Harbour season", "episodes": [{"title": "Docking"}],
                "tags": ["sea", "boats"]}"#,
        )
        .unwrap();
        let c = read_document(&record, &reading(&["title", "episodes/title", "tags"]));
        assert_eq!(
            occurrences(&c),
            [
                ("Harbour season", None),
                ("Docking", Some(("episodes", "1"))),
                // An array of plain values is one field of several values,
                // and no group.
                ("sea", None),
                ("boats", None),
            ]
        );
    }

    #[test]
    fn a_group_held_once_in_xml_is_stated_where_the_plan_names_it() {
        let record =
            xml::read("<article><authors><author><name>Ada</name></author></authors></article>")
                .unwrap();
        let plan = reading(&["authors/author/name"]);
        // Held once, the element repeats nowhere: XML shows no group.
        assert!(crate::groups(&record).is_empty());
        assert_eq!(occurrences(&read_document(&record, &plan)), [("Ada", None)]);
        // The kind's groups, as a consumer gathered them over its records.
        let plan = ReadingPlan {
            groups: vec!["authors/author".into()],
            ..plan
        };
        assert_eq!(
            occurrences(&read_document(&record, &plan)),
            [("Ada", Some(("authors/author", "1")))]
        );
        // A group of the plan's the record holds nothing of states nothing.
        let plan = ReadingPlan {
            groups: vec!["editors/editor".into()],
            ..plan
        };
        assert_eq!(occurrences(&read_document(&record, &plan)), [("Ada", None)]);
    }

    #[test]
    fn the_paragraphs_of_a_grouped_field_share_its_occurrence() {
        let record = json::read(
            r#"{"episodes": [{"notes": "Ropes ready.\n\nTide at six."},
                             {"notes": "Wind rising."}]}"#,
        )
        .unwrap();
        let c = read_document(&record, &reading(&["episodes/notes"]));
        assert_eq!(
            occurrences(&c),
            [
                ("Ropes ready.", Some(("episodes", "1"))),
                ("Tide at six.", Some(("episodes", "1"))),
                ("Wind rising.", Some(("episodes", "2"))),
            ]
        );
    }

    #[test]
    fn the_occurrences_are_written_in_doco() {
        let record = xml::read(SEASON).unwrap();
        let c = read_document(&record, &reading(&["episode/guest/name"]));
        let opts = fluree_doc_model::DocoOptions {
            info: c.info.clone(),
            ..Default::default()
        };
        let doco = fluree_doc_model::to_doco(&c.elements, &opts);
        let v: serde_json::Value = serde_json::from_str(&doco).unwrap();
        let graph = v["@graph"].as_array().unwrap();
        let said: Vec<(&str, &str, &str)> = graph
            .iter()
            .filter(|n| n["@type"] == "doco:Paragraph")
            .map(|n| {
                (
                    n["nif:isString"].as_str().unwrap(),
                    n["doc:groupName"].as_str().unwrap(),
                    n["doc:position"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                ("Lena Holt", "episode/guest", "1.1"),
                ("Omar Diaz", "episode/guest", "1.2"),
                ("Omar Diaz", "episode/guest", "2.1"),
            ]
        );
        let doc = graph
            .iter()
            .find(|n| n["@type"] == "foaf:Document")
            .unwrap();
        assert_eq!(doc["doc:recordSyntax"], "xml");
        assert_eq!(doc["doc:recordRoot"], "season");
    }

    #[test]
    fn the_document_states_the_record_s_notation_and_root() {
        let stated = |c: Converted| (c.info.record_syntax, c.info.record_root);
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            stated(read_document(&xml::read(ARTICLE).unwrap(), &web())),
            (some("xml"), some("record"))
        );
        // JSON names no root.
        assert_eq!(
            stated(read_document(
                &json::read(r#"{"title": "T"}"#).unwrap(),
                &web()
            )),
            (some("json"), None)
        );
        // An asset's root is its class.
        assert_eq!(
            stated(read_document(&asset(), &asset_plan())),
            (some("axf"), some("PROGRAM"))
        );
        // Stated whatever the plan reads.
        let c = read_document(&xml::read(ARTICLE).unwrap(), &ReadingPlan::default());
        assert!(c.elements.is_empty());
        assert!(!c.info.is_empty());
        // In DoCO, on the document node; a JSON record's names no root.
        let c = read_document(&json::read(r#"{"title": "T"}"#).unwrap(), &web());
        let opts = fluree_doc_model::DocoOptions {
            info: c.info.clone(),
            ..Default::default()
        };
        let v: serde_json::Value =
            serde_json::from_str(&fluree_doc_model::to_doco(&c.elements, &opts)).unwrap();
        let doc = v["@graph"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["@type"] == "foaf:Document")
            .unwrap()
            .clone();
        assert_eq!(doc["doc:recordSyntax"], "json");
        assert!(doc.get("doc:recordRoot").is_none());
    }

    // Each element is spent with the group occurrence it carries: the box
    // holding it, and its strings at the budget's text cost, as its path
    // and its field name are, since DoCO writes them beside it. A field of
    // many paragraphs inside a group is spent the occurrence once for
    // each, past what stating it costs once.
    #[test]
    fn an_element_is_spent_with_its_group_occurrence() {
        let lines: String = (0..1_000).map(|i| format!("Line {i}.\n")).collect();
        let record = xml::read(&format!("<r><g><t>{lines}</t></g></r>")).unwrap();
        let plain = reading(&["g/t"]);
        let grouped = ReadingPlan {
            groups: vec!["g".into()],
            ..plain.clone()
        };
        let spent = |plan: &ReadingPlan| {
            let mut budget = Budget::unbounded();
            let read = read_document_within(&record, plan, &mut budget).unwrap();
            (read, budget.spent())
        };
        let (without, alone) = spent(&plain);
        let (with, stated) = spent(&grouped);
        assert!(without.elements.iter().all(|e| e.group.is_none()));
        assert_eq!(with.elements.len(), 1_000);
        // Each occurrence's box, and what DoCO writes of it at the text
        // cost.
        let mut occurrences = Budget::unbounded();
        for e in &with.elements {
            let g = e.group.as_ref().unwrap();
            assert_eq!((g.name.as_str(), g.position.as_str()), ("g", "1"));
            occurrences
                .charge(heap(size_of::<GroupOccurrence>()))
                .unwrap();
            occurrences.spend_text(&g.name).unwrap();
            occurrences.spend_text(&g.position).unwrap();
        }
        assert!(
            stated - alone >= occurrences.spent(),
            "{stated} - {alone} < {}",
            occurrences.spent()
        );
    }

    #[test]
    fn a_named_container_is_the_fields_inside_it() {
        let plan = ReadingPlan {
            content: vec![Content {
                field: "body".into(),
                kind: ContentKind::Text,
            }],
            ..Default::default()
        };
        let c = read_document(
            &xml::read("<doc><body><p>One.</p><p>Two.</p></body><bodyguard>x</bodyguard></doc>")
                .unwrap(),
            &plan,
        );
        let read: Vec<(&str, &str)> = c
            .elements
            .iter()
            .map(|e| (e.text.as_str(), e.source_path.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(
            read,
            [("One.", "/doc/body/p[1]"), ("Two.", "/doc/body/p[2]")]
        );
    }

    // A JSON key holding a `/` is one key: its field is named as its path
    // writes it (`a~1b`), and a plan naming `a` does not read it as a
    // field inside `a`.
    #[test]
    fn a_key_holding_a_slash_is_no_field_inside_another() {
        let record =
            json::read(r#"{"a": "Body text.", "a/b": "internal-code-42", "c": {"d": "Inner."}}"#)
                .unwrap();
        let text = |field: &str| -> Vec<String> {
            let plan = ReadingPlan {
                content: vec![Content {
                    field: field.into(),
                    kind: ContentKind::Text,
                }],
                ..Default::default()
            };
            read_document(&record, &plan)
                .elements
                .into_iter()
                .map(|e| e.text)
                .collect()
        };
        assert_eq!(text("a"), ["Body text."]);
        assert_eq!(text("a~1b"), ["internal-code-42"]);
        assert!(text("a/b").is_empty());
        assert_eq!(text("c"), ["Inner."]);
        // Its table column is named alike.
        let tables = crate::tables(&record, &crate::groups(&record));
        assert_eq!(tables[0].columns, ["a", "a~1b", "c/d"]);
    }

    // The document read from a record is charged with the record: given
    // the limit the record was read in, a document that would pass it is
    // refused, and one within it is the document `read_document` reads.
    #[test]
    fn a_plan_reading_no_grouped_field_places_no_field() {
        // Ten thousand occurrences of a group, and a plan reading the title
        // alone: where each author sits is not worked out.
        let authors: String = (0..10_000)
            .map(|i| format!("<author><name>A{i}</name></author>"))
            .collect();
        let record = xml::read(&format!("<r><title>T</title>{authors}</r>")).unwrap();
        let plan = ReadingPlan {
            groups: vec!["author".into()],
            ..reading(&["title"])
        };
        // The record's list of fields read is most of it (80 kB); placing
        // every field among the occurrences would take 1.8 MB more.
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        let c = read_document_within(
            &record,
            &plan,
            &mut crate::tests::holding(&record, held.spent() + (256 << 10)),
        )
        .unwrap();
        assert_eq!(occurrences(&c), [("T", None)]);
    }

    #[test]
    fn a_group_the_plan_names_is_given_back_when_no_field_read_is_in_it() {
        // Declaring the kind's groups costs a plan reading no grouped field
        // nothing once the document is read: the set is given back whole.
        // A record showing no group of its own, so that what is spent for
        // the groups is the plan's alone.
        let record =
            xml::read("<r><title>T</title><episode><guest>G</guest></episode></r>").unwrap();
        assert!(crate::groups(&record).is_empty());
        let left = |groups: Vec<String>| {
            let mut budget = crate::tests::holding(&record, 64 << 20);
            let before = budget.spent();
            let plan = ReadingPlan {
                groups,
                ..reading(&["title"])
            };
            let c = read_document_within(&record, &plan, &mut budget).unwrap();
            (budget.spent() - before, c.elements.len())
        };
        assert_eq!(
            left(vec!["episode".into(), "episode/guest".into()]),
            left(vec![])
        );
    }

    #[test]
    fn a_document_is_read_within_a_memory_limit() {
        let body: String = (0..2_000)
            .map(|i| format!("<p>Paragraph {i}.</p>"))
            .collect();
        let record = xml::read(&format!("<r><body>{body}</body></r>")).unwrap();
        let plan = ReadingPlan {
            content: vec![Content {
                field: "body".into(),
                kind: ContentKind::Text,
            }],
            ..Default::default()
        };
        let whole = read_document(&record, &plan);
        assert_eq!(whole.elements.len(), 2_000);
        let within =
            read_document_within(&record, &plan, &mut crate::tests::holding(&record, 8 << 20))
                .unwrap();
        let texts = |c: &Converted| {
            c.elements
                .iter()
                .map(|e| e.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&within), texts(&whole));
        // The record alone fits in 1 MiB, its document does not: one
        // element is a few hundred bytes.
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        assert!(held.spent() < 1 << 20, "{}", held.spent());
        assert_eq!(
            crate::tests::limit_of(read_document_within(
                &record,
                &plan,
                &mut crate::tests::holding(&record, 1 << 20)
            )),
            Some(1 << 20)
        );
        // And the record is in the budget it was read with: a limit it
        // passes refuses even a plan that reads nothing.
        assert_eq!(
            crate::tests::limit_of(read_document_within(
                &record,
                &ReadingPlan::default(),
                &mut crate::tests::holding(&record, held.spent() - 1)
            )),
            Some(held.spent() as u64 - 1)
        );
        // The record, the list of its fields holding a value, and the
        // notation and the root the document states.
        let list = heap(record.fields.len() * size_of::<&Field>())
            + heap("xml".len())
            + heap(record.root.len());
        assert!(read_document_within(
            &record,
            &ReadingPlan::default(),
            &mut crate::tests::holding(&record, held.spent() + list)
        )
        .is_ok());
    }

    // Each element is spent with the path and the field name it carries,
    // at the budget's text cost: DoCO writes both beside it. With names of
    // thousands of characters, they are most of what the document costs.
    #[test]
    fn an_element_is_spent_with_its_path_and_its_field_name() {
        let long = "n".repeat(4_000);
        let fields: String = (0..5)
            .map(|i| format!("<{long}{i}>Paragraph {i}.</{long}{i}>"))
            .collect();
        let record = xml::read(&format!("<r>{fields}</r>")).unwrap();
        let plan = ReadingPlan {
            content: (0..5)
                .map(|i| Content {
                    field: format!("{long}{i}"),
                    kind: ContentKind::Text,
                })
                .collect(),
            ..Default::default()
        };
        let mut budget = Budget::unbounded();
        let read = read_document_within(&record, &plan, &mut budget).unwrap();
        assert_eq!(read.elements.len(), 5);
        // What the elements cost at the unit costs, and the part of it
        // their paths and field names are.
        let (mut units, mut names) = (Budget::unbounded(), Budget::unbounded());
        for e in &read.elements {
            let path = e.source_path.as_deref().unwrap();
            let field = e.source_field.as_deref().unwrap();
            assert!(path.len() > 4_000 && field.len() > 4_000, "{path}");
            units.spend_elements(1).unwrap();
            units.spend_text(&e.text).unwrap();
            for name in [path, field] {
                units.spend_text(name).unwrap();
                names.spend_text(name).unwrap();
            }
        }
        // Spent: the units, and blocks that are far less than the names.
        assert!(
            budget.spent() >= units.spent(),
            "{} < {}",
            budget.spent(),
            units.spent()
        );
        assert!(
            budget.spent() - units.spent() < names.spent(),
            "{} - {} >= {}",
            budget.spent(),
            units.spent(),
            names.spent()
        );
    }

    #[test]
    fn a_paragraph_with_a_link_in_it_reads_once_and_whole() {
        let record = xml::read(
            "<record><body><p>The mayor <a href=\"u\">Ada Lind</a> said\n yes.</p>\
             <p>Plain.</p></body></record>",
        )
        .unwrap();
        let body = |field: &str| ReadingPlan {
            content: vec![Content {
                field: field.into(),
                kind: ContentKind::Text,
            }],
            ..Default::default()
        };
        let read = |plan: &ReadingPlan| -> Vec<(String, String)> {
            read_document(&record, plan)
                .elements
                .into_iter()
                .map(|e| (e.text, e.source_path.unwrap_or_default()))
                .collect()
        };
        let p = |text: &str, path: &str| (text.to_string(), path.to_string());
        assert_eq!(
            read(&body("body")),
            [
                p("The mayor Ada Lind said yes.", "/record/body/p[1]"),
                p("Plain.", "/record/body/p[2]"),
            ]
        );
        // Named on its own, the link is read: its paragraph is not.
        assert_eq!(
            read(&body("body/p/a")),
            [p("Ada Lind", "/record/body/p[1]/a")]
        );
        // The text found in an element is found in its field.
        let c = read_document(&record, &body("body"));
        let field = record
            .fields
            .iter()
            .find(|f| Some(&f.path) == c.elements[0].source_path.as_ref())
            .unwrap();
        assert!(field.value.contains(&c.elements[0].text));
    }

    #[test]
    fn an_element_says_which_field_it_was_read_from() {
        let c = read_document(&xml::read(ARTICLE).unwrap(), &web());
        let fields: Vec<(&str, &str)> = c
            .elements
            .iter()
            .map(|e| {
                (
                    e.source_path.as_deref().unwrap_or(""),
                    e.source_field.as_deref().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            fields,
            [
                ("/record/title", "title"),
                ("/record/lead", "lead"),
                ("/record/body", "body"),
                ("/record/body", "body"),
            ]
        );
        // A track's elements name the field their text is in.
        let c = read_document(&asset(), &asset_plan());
        let named: Vec<(&str, &str)> = c
            .elements
            .iter()
            .map(|e| {
                (
                    e.source_path.as_deref().unwrap_or(""),
                    e.source_field.as_deref().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(named[0], ("Meta:MAINTITLE", "MAINTITLE"));
        assert_eq!(named[1], ("Stratum:SUBTITLES", "TEXT"));
        assert_eq!(named[2], ("Stratum:CHAPTERS", "CHAPTER_NAME"));
    }

    fn segment(start_ms: u64, end_ms: u64, field: &str, value: &str) -> Segment {
        Segment {
            start_ms,
            end_ms,
            fields: vec![Field::new(field, field, value)],
        }
    }

    fn asset() -> Record {
        Record {
            syntax: Syntax::Axf,
            root: "PROGRAM".into(),
            fields: vec![Field::new(
                "Meta:MAINTITLE",
                "MAINTITLE",
                "The evening bulletin",
            )],
            tracks: vec![
                Track {
                    name: "SUBTITLES".into(),
                    path: "Stratum:SUBTITLES".into(),
                    segments: vec![
                        segment(1_000, 2_000, "TEXT", "Good evening."),
                        segment(10_000, 11_000, "TEXT", "The budget"),
                        segment(11_000, 12_000, "TEXT", "passes."),
                        // Logged late, said early.
                        segment(20_500, 21_500, "TEXT", "- Sunny skies."),
                        segment(20_000, 20_500, "TEXT", "Another item:"),
                    ],
                },
                Track {
                    name: "CHAPTERS".into(),
                    path: "Stratum:CHAPTERS".into(),
                    segments: vec![
                        segment(20_000, 30_000, "CHAPTER_NAME", "Tomorrow's weather"),
                        segment(10_000, 20_000, "CHAPTER_NAME", "The budget passes"),
                    ],
                },
                Track {
                    name: "SPOKEN_WORD".into(),
                    path: "Stratum:SPOKEN_WORD".into(),
                    segments: vec![segment(1_000, 2_000, "TEXT", "Good evening (transcribed).")],
                },
            ],
            warnings: Vec::new(),
        }
    }

    fn asset_plan() -> ReadingPlan {
        let rule = |track: &str, field: &str, role| TrackRule {
            track: track.into(),
            field: field.into(),
            role,
        };
        ReadingPlan {
            title: Some("MAINTITLE".into()),
            content: vec![Content {
                field: "MAINTITLE".into(),
                kind: ContentKind::Title,
            }],
            tracks: vec![
                rule("MISSING", "TEXT", TrackRole::Speech),
                rule("SUBTITLES", "TEXT", TrackRole::Speech),
                rule("SPOKEN_WORD", "TEXT", TrackRole::Speech),
                rule("CHAPTERS", "CHAPTER_NAME", TrackRole::Sections),
            ],
            ..Default::default()
        }
    }

    // One track is read for speech, the first given that holds any: a
    // second that holds speech too (captions in another language) is said
    // to be left, and a track given that holds none is not mentioned.
    #[test]
    fn a_speech_track_left_for_another_is_said_to_be() {
        let c = read_document(&asset(), &asset_plan());
        assert_eq!(
            c.warnings,
            ["track `SPOKEN_WORD` holds speech too and is not read: \
              the speech read is track `SUBTITLES`'s"]
        );
        // Given alone, no other is left.
        let mut plan = asset_plan();
        plan.tracks.retain(|r| r.track != "SPOKEN_WORD");
        assert!(read_document(&asset(), &plan).warnings.is_empty());
    }

    #[test]
    fn a_recording_reads_as_its_sections_and_what_was_said_in_each() {
        let c = read_document(&asset(), &asset_plan());
        /// Kind, level, text, and its start and end.
        type Read<'a> = (&'a str, Option<usize>, &'a str, Option<(u64, u64)>);
        let read: Vec<Read> = c
            .elements
            .iter()
            .map(|e| {
                (
                    e.kind.as_str(),
                    e.level,
                    e.text.as_str(),
                    e.time_span().map(|t| (t.start_ms, t.end_ms)),
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                ("doco:SectionTitle", Some(1), "The evening bulletin", None),
                // Said before the first section began.
                (
                    "doco:Paragraph",
                    None,
                    "Good evening.",
                    Some((1_000, 2_000))
                ),
                (
                    "doco:SectionTitle",
                    Some(2),
                    "The budget passes",
                    Some((10_000, 20_000))
                ),
                (
                    "doco:Paragraph",
                    None,
                    "The budget passes.",
                    Some((10_000, 12_000))
                ),
                (
                    "doco:SectionTitle",
                    Some(2),
                    "Tomorrow's weather",
                    Some((20_000, 30_000))
                ),
                (
                    "doco:Paragraph",
                    None,
                    "Another item:",
                    Some((20_000, 20_500))
                ),
                (
                    "doco:Paragraph",
                    None,
                    "Sunny skies.",
                    Some((20_500, 21_500))
                ),
            ]
        );
        let paths: Vec<&str> = c
            .elements
            .iter()
            .map(|e| e.source_path.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(paths[0], "Meta:MAINTITLE");
        assert_eq!(paths[1], "Stratum:SUBTITLES");
        assert_eq!(paths[2], "Stratum:CHAPTERS");
        // A section is placed in time, and is no speech: only what was
        // said is a turn.
        for e in &c.elements {
            assert_eq!(
                e.turn.is_some(),
                e.kind == "doco:Paragraph",
                "{}: {:?}",
                e.text,
                e.turn
            );
        }
        assert_eq!(
            c.elements[2].time,
            Some(Box::new(TimeSpan::new(10_000, 20_000)))
        );
    }

    /// An element's text and the segments and place it states, as
    /// `(first, last, ordinal)`.
    type Spanned<'a> = (&'a str, Option<(usize, usize, usize)>);

    /// Each element's text and the segments and place it states.
    fn spans(c: &Converted) -> Vec<Spanned<'_>> {
        c.elements
            .iter()
            .map(|e| {
                let t = e.track_span.as_ref();
                (
                    e.text.as_str(),
                    t.map(|t| (t.first_segment, t.last_segment, t.ordinal)),
                )
            })
            .collect()
    }

    #[test]
    fn where_an_element_was_read_in_its_track_is_charged_with_its_box() {
        let mut budget = Budget::unbounded();
        let span = boxed_span(&mut budget, 2, 3, 1).unwrap();
        assert_eq!(
            (span.first_segment, span.last_segment, span.ordinal),
            (2, 3, 1)
        );
        let mut expected = Budget::unbounded();
        expected.charge(heap(size_of::<TrackSpan>())).unwrap();
        assert_eq!(budget.spent(), expected.spent());
        assert!(budget.spent() > 0);
    }

    #[test]
    fn a_turn_and_a_section_state_their_segments_and_their_place_in_the_track() {
        let c = read_document(&asset(), &asset_plan());
        assert_eq!(
            spans(&c),
            [
                // A field: no track.
                ("The evening bulletin", None),
                ("Good evening.", Some((1, 1, 1))),
                // The chapters track logs this section second.
                ("The budget passes", Some((2, 2, 1))),
                // Two captions, one turn.
                ("The budget passes.", Some((2, 3, 2))),
                ("Tomorrow's weather", Some((1, 1, 2))),
                // Said in the order of their starts, numbered in the order
                // the track logs them; turns counted across the sections.
                ("Another item:", Some((5, 5, 3))),
                ("Sunny skies.", Some((4, 4, 4))),
            ]
        );
    }

    // Two voices in one caption are two turns under one timing: the same
    // segment, and each its own place. A segment holding no words is no
    // turn, and keeps its number.
    #[test]
    fn a_change_of_voice_inside_a_caption_is_two_turns_of_one_segment() {
        let mut record = asset();
        record.tracks[0].segments = vec![
            segment(0, 1_000, "TEXT", ""),
            segment(1_000, 3_000, "TEXT", "Are you coming?\n- Yes, right away."),
            segment(3_000, 4_000, "TEXT", "Good."),
        ];
        let mut plan = asset_plan();
        plan.tracks.retain(|r| r.role == TrackRole::Speech);
        let c = read_document(&record, &plan);
        assert_eq!(
            spans(&c)[1..],
            [
                ("Are you coming?", Some((2, 2, 1))),
                ("Yes, right away. Good.", Some((2, 3, 2))),
            ]
        );
        let (a, b) = (&c.elements[1], &c.elements[2]);
        assert_eq!(
            a.turn.as_ref().map(|t| t.span.start_ms),
            b.turn.as_ref().map(|t| t.span.start_ms)
        );
        // In DoCO, as integers on each turn's node.
        let v: serde_json::Value =
            serde_json::from_str(&fluree_doc_model::to_doco(&c.elements, &Default::default()))
                .unwrap();
        let turns: Vec<(i64, i64, i64)> = v["@graph"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|n| n["@type"] == "doco:Paragraph")
            .map(|n| {
                (
                    n["doc:firstSegment"].as_i64().unwrap(),
                    n["doc:lastSegment"].as_i64().unwrap(),
                    n["doc:trackOrdinal"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(turns, [(2, 2, 1), (2, 3, 2)]);
    }

    // Grouping captions into turns holds them over again while it works,
    // many captions to few turns: that is charged as it allocates, so the
    // least limit the document reads in holds the most it held.
    #[test]
    fn grouping_captions_into_turns_is_charged_while_it_works() {
        let mut record = asset();
        record.tracks[0].segments = (0..200)
            .map(|i| segment(i * 1_000, i * 1_000 + 1_000, "TEXT", "and"))
            .collect();
        let plan = ReadingPlan {
            tracks: vec![TrackRule {
                track: "SUBTITLES".into(),
                field: "TEXT".into(),
                role: TrackRole::Speech,
            }],
            ..Default::default()
        };
        let said: Vec<Caption> = record.tracks[0]
            .segments
            .iter()
            .map(|s| Caption {
                start_ms: s.start_ms,
                end_ms: s.end_ms,
                text: s.fields[0].value.clone(),
            })
            .collect();
        // Few turns for many captions: what is kept is small beside what
        // grouping holds.
        assert!(read_document(&record, &plan).elements.len() <= 5);
        let (mut low, mut high) = (0, 1 << 24);
        while low < high {
            let mid = (low + high) / 2;
            if read_document_within(&record, &plan, &mut crate::tests::holding(&record, mid))
                .is_ok()
            {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        // Grouping alone, each block at its heap block: what it holds now,
        // the most it held, and all it ever allocated.
        #[derive(Default)]
        struct Most {
            now: usize,
            most: usize,
            all: usize,
        }
        impl fluree_doc_transcript::Meter for Most {
            fn allocate(&mut self, bytes: usize) -> Result<(), fluree_doc_transcript::Refused> {
                self.now += heap(bytes);
                self.all += heap(bytes);
                self.most = self.most.max(self.now);
                Ok(())
            }
            fn free(&mut self, bytes: usize) {
                self.now -= heap(bytes);
            }
        }
        let mut grouping = Most::default();
        fluree_doc_transcript::caption_turn_spans_within(&said, &mut grouping).unwrap();
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        // The most it held is charged, and what it freed is given back: the
        // least limit is far below what it allocated in all.
        assert!(
            low > held.spent() + grouping.most,
            "{low} {} {}",
            held.spent(),
            grouping.most
        );
        assert!(
            grouping.all > 2 * grouping.most,
            "{} {}",
            grouping.all,
            grouping.most
        );
        assert!(
            low < held.spent() + grouping.all,
            "{low} {} {}",
            held.spent(),
            grouping.all
        );
    }

    #[test]
    fn of_two_speech_tracks_the_first_held_is_the_one_read() {
        let c = read_document(&asset(), &asset_plan());
        assert!(!c.elements.iter().any(|e| e.text.contains("transcribed")));
        assert!(c
            .elements
            .iter()
            .filter(|e| e.kind == "doco:Paragraph")
            .all(|e| e.source_path.as_deref() == Some("Stratum:SUBTITLES")));
    }

    #[test]
    fn a_turn_does_not_run_across_the_start_of_a_section() {
        let mut record = asset();
        // No pause between the last words of one story and the first of the
        // next: only the section's start separates them.
        record.tracks[0].segments = vec![
            segment(18_000, 19_900, "TEXT", "End of the first item."),
            segment(20_000, 21_000, "TEXT", "Start of the second."),
        ];
        let c = read_document(&record, &asset_plan());
        let said: Vec<&str> = c
            .elements
            .iter()
            .filter(|e| e.kind == "doco:Paragraph")
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(said, ["End of the first item.", "Start of the second."]);
    }

    fn read_paragraphs(value: &str) -> Vec<String> {
        paragraphs(value).map(lines_joined).collect()
    }

    #[test]
    fn paragraphs_follow_blank_lines_where_there_are_any() {
        assert_eq!(
            read_paragraphs("One.\nTwo.\r\nThree."),
            ["One.", "Two.", "Three."]
        );
        assert_eq!(
            read_paragraphs("One,\nmore.\n\n\nTwo.\n"),
            ["One, more.", "Two."]
        );
        assert!(read_paragraphs(" \n ").is_empty());
        // A line break of any kind is one: `\r\n` is no blank line.
        assert_eq!(
            read_paragraphs("One,\r\nmore.\r\n\r\nTwo,\rstill.\r\rThree.  \n"),
            ["One, more.", "Two, still.", "Three."]
        );
        assert_eq!(read_paragraphs("A\r\nB\rC\nD"), ["A", "B", "C", "D"]);
        // Inside a line, spacing is the value's.
        assert_eq!(
            read_paragraphs("\n  One  two \n\n Three\n four "),
            ["One  two", "Three four"]
        );
    }

    #[test]
    fn a_title_collapses_its_whitespace() {
        assert_eq!(
            collapse("  A\t title\r\n on  two lines "),
            "A title on two lines"
        );
        assert_eq!(collapse(" \n "), "");
    }

    /// What reading a document allocates is charged before it is made: at
    /// whatever limit, refused or not, the blocks it takes and the record's
    /// own never pass it.
    #[test]
    fn a_document_s_blocks_are_charged_before_they_are_made() {
        let plan = |field: &str, kind| ReadingPlan {
            content: vec![Content {
                field: field.into(),
                kind,
            }],
            ..Default::default()
        };
        let xml = |text: &str| xml::read(text).unwrap();
        let cases = [
            (xml("<r><t>One</t></r>"), plan("t", ContentKind::Title)),
            (
                xml("<r><p>One.</p><p>Two.</p><p>Three.</p></r>"),
                plan("p", ContentKind::Text),
            ),
            (
                xml("<r><b><i>x</i> y</b></r>"),
                plan("b", ContentKind::Text),
            ),
            (xml(ARTICLE), web()),
            (asset(), asset_plan()),
            // Nested groups, one the plan declares, and their occurrences.
            (
                xml(SEASON),
                ReadingPlan {
                    groups: vec!["episode/note".into()],
                    ..reading(&["episode/title", "episode/guest/name"])
                },
            ),
            (
                json::read(r#"{"a": [{"b": [{"c": "x\n\ny"}, {"c": "z"}]}, {"b": [{"c": "w"}]}]}"#)
                    .unwrap(),
                reading(&["a/b/c"]),
            ),
        ];
        for (record, plan) in &cases {
            let own = crate::record_footprint(record);
            let read = |limit: usize| {
                crate::counting::peak_of(|| {
                    read_document_within(record, plan, &mut crate::tests::holding(record, limit))
                        .is_ok()
                })
            };
            let least = (own..own + (1 << 16)).find(|&l| read(l).0).unwrap();
            for limit in own..least + 64 {
                let (_, blocks) = read(limit);
                assert!(
                    own + blocks <= limit,
                    "{} past {limit} for {}",
                    own + blocks,
                    record.root
                );
            }
        }
    }
}
