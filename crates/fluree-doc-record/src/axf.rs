//! Avid media assets read into records.
//!
//! AXF, the Asset eXchange Format, is what Avid's asset management exports
//! an asset as: a programme, an episode, a news story, with everything the
//! archive knows about it. It is XML by notation and a small database by
//! content:
//!
//! - an `AXFRoot` holding `MAObject`s, each with a `GUID` and a class
//!   (`mdclass`);
//! - on each object, flat `Meta` fields, a name and a value, all strings;
//! - on the asset, `StratumEx` tracks: timelines cut into `Segment`s, each
//!   with a `begin` and an `end` in milliseconds and, by `contentid`, the
//!   object that holds what the segment says;
//! - beside the objects, `MVAttribute`s: the values of an object's
//!   multi-valued attributes, one element a value, each a group of `Meta`
//!   fields naming its object by `objectid`.
//!
//! So a caption is three things in three places: a segment on the caption
//! track, the object it points at, and that object's one field. This reader
//! puts them back together and hands over a [`Record`]: the asset's fields,
//! its attributes' among them, and its tracks with each segment's fields
//! beside its timing. An attribute's values are the record's repeating
//! groups ([`crate::tables`](fn@crate::tables)).
//!
//! The container is Avid's and is the same everywhere. What is in it is the
//! archive's: the classes, the field names and the tracks are the data
//! model each site configures, and a track named `EDIT_LOG` means
//! something to one archive only. Which field is text and which track is
//! speech is therefore a [`ReadingPlan`]'s to say. With none,
//! [`default_plan`] reads what every asset has: its title, its dates, and
//! the track that is plainly captions.

use crate::plan::{Content, ContentKind, ReadingPlan, TrackRole, TrackRule};
use crate::record::{
    hash_table, heap, malformed, malformed_most, trim_in_place, Blocks, Budget, Field, Quoted,
    Record, Segment, Syntax, Track,
};
use crate::{xml, RecordError};
use quick_xml::events::{BytesStart, Event};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::mem::size_of;

/// The root element every AXF file has.
pub const ROOT: &str = "AXFRoot";

/// What the path of an object's own field starts with: `Meta:MAINTITLE`.
pub(crate) const META: &str = "Meta:";
/// What the path of an attribute's field starts with:
/// `Attribute:AUTHORS[0]/Meta:NAME`.
pub(crate) const ATTRIBUTE: &str = "Attribute:";
/// What the path of a track starts with: `Stratum:SUBTITLES`.
pub(crate) const STRATUM: &str = "Stratum:";

/// Whether XML text is an AXF export: its root element is `AXFRoot`, read
/// past a prolog of any length as [`crate::sniff`] reads it.
pub fn is_axf(text: &str) -> bool {
    crate::head::root(text.chars()).is_some_and(|root| root.name == ROOT)
}

/// An object as the file holds it.
#[derive(Default)]
struct Object {
    class: String,
    guid: String,
    fields: Vec<(String, String)>,
    strata: Vec<Stratum>,
}

struct Stratum {
    name: String,
    segments: Vec<Cut>,
    /// How many of its segments have no time the reader can read: a
    /// `begin` or an `end` that is not a whole number of milliseconds.
    untimed: usize,
}

/// One value of a multi-valued attribute as the file holds it: a group of
/// fields, written beside the object it is about.
struct Attribute {
    /// The attribute's name: `type` in the file.
    name: String,
    /// Which value of the attribute this is, as the file numbers them.
    index: Option<String>,
    /// The `GUID` of the object the value is about. Empty when the file
    /// names none.
    object: String,
    fields: Vec<(String, String)>,
}

/// A segment as the file holds it: its timing and the object it points at.
struct Cut {
    begin: u64,
    end: u64,
    content: Option<String>,
}

/// Read an AXF export's text into a record, within the document's budget
/// ([`Budget::default`]: the limits in effect, `limited_to` and `within`
/// included).
pub fn read(text: &str) -> Result<Record, RecordError> {
    read_within(text, &mut Budget::default())
}

/// Read an AXF export's text into a record, spending `budget` on what it
/// takes besides the text ([`crate::read_within`]).
///
/// What reading takes is charged as it is read (every object, field,
/// segment and attribute value as the file holds it, then every field of
/// the record), and a record passing the budget is refused with
/// [`RecordError::TooLarge`] at once: a thousand segments pointing at one
/// large object multiply it a thousand times. A segment whose time is not
/// a whole number of milliseconds is left out, and the record's
/// [`warnings`](Record::warnings) say so, as they say of two values of an
/// attribute the file numbers alike.
pub fn read_within(text: &str, budget: &mut Budget) -> Result<Record, RecordError> {
    read_into(text, budget)
}

/// Read an AXF export's text into a record, charging what it takes to
/// `budget`.
pub(crate) fn read_into(text: &str, budget: &mut Budget) -> Result<Record, RecordError> {
    if !is_axf(text) {
        return Err(RecordError::NotARecord(
            "an AXF export's root element is <AXFRoot>",
        ));
    }
    let (objects, attributes) = parse(text, budget)?;

    let asset = asset(&objects, &attributes, budget)?
        .ok_or(RecordError::NotARecord("the AXF export holds no asset"))?;
    // The two lookups, each charged as it is built.
    let by_guid = by_guid(&objects, budget)?;
    let about = About::new(&attributes, budget)?;
    let mut warnings = Vec::new();
    let mut read = Assembly {
        about: &about,
        budget,
        warnings: &mut warnings,
        said: HashMap::new(),
    };

    let fields = read.fields_of(asset, "", true)?;

    let mut tracks = Vec::new();
    for s in asset.strata.iter().filter(|s| !s.segments.is_empty()) {
        let path = read.budget.concat(&[STRATUM, &s.name])?;
        let under = read.budget.concat(&[STRATUM, &s.name, "/"])?;
        let name = read.budget.copy(&s.name)?;
        // The list of its segments at its length, charged before it is
        // made.
        read.budget
            .charge(heap(s.segments.len() * size_of::<Segment>()))?;
        let segments = Vec::with_capacity(s.segments.len());
        read.budget.push(
            &mut tracks,
            Track {
                name,
                path,
                segments,
            },
            &[],
        )?;
        let track = tracks.last_mut().expect("the track just pushed");
        for c in &s.segments {
            // A segment pointing at an object the export left out keeps
            // its place in time and says nothing.
            let fields = match c.content.as_deref().and_then(|guid| by_guid.get(guid)) {
                Some(o) => read.fields_of(o, &under, false)?,
                None => Vec::new(),
            };
            track.segments.push(Segment {
                start_ms: c.begin,
                end_ms: c.end.max(c.begin),
                fields,
            });
        }
    }

    // Built where it is kept, charged as it grows: a stratum is named for
    // each, quoted ([`Quoted`]).
    let mut untimed = String::new();
    for s in asset.strata.iter().filter(|s| s.untimed > 0) {
        let separator = if untimed.is_empty() {
            "segments whose `begin` or `end` is not a whole number of milliseconds are left out: "
        } else {
            ", "
        };
        budget.append_written(
            &mut untimed,
            &[
                &separator,
                &s.untimed,
                &" in `",
                &STRATUM,
                &Quoted(&s.name),
                &"`",
            ],
        )?;
    }
    if !untimed.is_empty() {
        budget.push(&mut warnings, untimed, &[])?;
    }

    Ok(Record {
        syntax: Syntax::Axf,
        root: budget.copy(&asset.class)?,
        fields,
        tracks,
        warnings,
    })
}

/// The multi-valued attributes by the object each names, `""` for those
/// naming none, each list in the file's order. Built once for the record:
/// an object's attributes are looked up, not searched for among all.
struct About<'a> {
    attributes: &'a [Attribute],
    by_object: HashMap<&'a str, Vec<usize>>,
}

impl<'a> About<'a> {
    /// The attributes by the object they are about, charged to `budget`
    /// as the lookup grows.
    fn new(attributes: &'a [Attribute], budget: &mut Budget) -> Result<Self, RecordError> {
        let mut by_object: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, a) in attributes.iter().enumerate() {
            let list = entry_in(budget, &mut by_object, a.object.as_str())?;
            budget.push(list, i, &[])?;
        }
        Ok(Self {
            attributes,
            by_object,
        })
    }

    /// Where the attributes about `object` are, in no order: those naming
    /// it, and for the asset those naming none.
    fn indices(&self, object: &Object, asset: bool) -> impl Iterator<Item = usize> + '_ {
        let list = |key: &str| self.by_object.get(key).map_or(&[][..], Vec::as_slice);
        let named = if object.guid.is_empty() {
            &[][..]
        } else {
            list(&object.guid)
        };
        let unnamed = if asset { list("") } else { &[][..] };
        named.iter().chain(unnamed).copied()
    }

    /// The attributes about `object`, in the file's order: those naming
    /// it, and for the asset those naming none.
    fn of(&self, object: &Object, asset: bool) -> Vec<&'a Attribute> {
        let list = |key: &str| self.by_object.get(key).map_or(&[][..], Vec::as_slice);
        let named = if object.guid.is_empty() {
            &[][..]
        } else {
            list(&object.guid)
        };
        let unnamed = if asset { list("") } else { &[][..] };
        // Two lists in the file's order, merged into one.
        let mut out = Vec::with_capacity(named.len() + unnamed.len());
        let (mut i, mut j) = (0, 0);
        while i < named.len() || j < unnamed.len() {
            let take_named = j >= unnamed.len() || (i < named.len() && named[i] < unnamed[j]);
            if take_named {
                out.push(&self.attributes[named[i]]);
                i += 1;
            } else {
                out.push(&self.attributes[unnamed[j]]);
                j += 1;
            }
        }
        out
    }
}

/// The asset: the object the others are about.
///
/// An export lists it first, and that is not relied on. The others are
/// what its segments point at, so the asset is an object no segment points
/// at; an export can also hold such an object that is not the asset, a
/// caption whose segment was cut, a related clip. Of the objects no segment
/// points at, the asset is, in this order:
///
/// 1. one holding a track: what the other objects hang from;
/// 2. one the multi-valued attributes are about, the most of them;
/// 3. the first listed.
///
/// Ties go to the first listed, and with every object pointed at (a cycle,
/// which no export writes) the first listed is the asset. The choice is a
/// function of the file alone.
///
/// The two lookups it builds, the objects pointed at and the attributes
/// each object has, are charged to `budget` before they are made or grow,
/// and given back once the asset is chosen.
fn asset<'a>(
    objects: &'a [Object],
    attributes: &[Attribute],
    budget: &mut Budget,
) -> Result<Option<&'a Object>, RecordError> {
    let cuts = || {
        objects
            .iter()
            .flat_map(|o| &o.strata)
            .flat_map(|s| &s.segments)
            .filter_map(|c| c.content.as_deref())
    };
    let count = cuts().count();
    budget.charge(hash_table::<&str>(count))?;
    let mut pointed: HashSet<&str> = HashSet::with_capacity(count);
    pointed.extend(cuts());
    let mut about: HashMap<&str, usize> = HashMap::new();
    for a in attributes {
        *entry_in(budget, &mut about, a.object.as_str())? += 1;
    }
    let tracked = |o: &Object| o.strata.iter().any(|s| !s.segments.is_empty());
    let described = |o: &Object| match o.guid.as_str() {
        "" => 0,
        guid => about.get(guid).copied().unwrap_or(0),
    };
    let asset = objects
        .iter()
        .enumerate()
        .filter(|(_, o)| !pointed.contains(o.guid.as_str()))
        // The highest rank, and of equals the first listed.
        .max_by_key(|&(i, o)| (tracked(o), described(o), std::cmp::Reverse(i)))
        .map(|(_, o)| o)
        .or(objects.first());
    budget.release(
        hash_table::<&str>(pointed.capacity()) + hash_table::<(&str, usize)>(about.capacity()),
    );
    Ok(asset)
}

/// What reading an asset's fields needs besides the object: the
/// attributes, the budget they are charged to, and the warnings.
struct Assembly<'r, 'a> {
    about: &'r About<'a>,
    budget: &'r mut Budget,
    warnings: &'r mut Vec<String>,
    /// The warnings said, by the hash of their text: where each is in
    /// `warnings`, so that one is said once without searching them all.
    said: HashMap<u64, Vec<usize>>,
}

impl Assembly<'_, '_> {
    /// The fields of an object, each path starting with `under`: its own,
    /// then those of its multi-valued attributes in the file's order, each
    /// charged to the budget.
    ///
    /// A field of an attribute is named by the attribute and the field,
    /// `AUTHORS/NAME`: an attribute's field is often called what a
    /// field of the object is, a title among them, and is not a value of
    /// that one. An attribute naming no object is the asset's. The asset's
    /// fields open with its `GUID`, when it has one.
    ///
    /// The list is allocated at its length, and what numbering the
    /// attributes holds meanwhile is charged with it.
    fn fields_of(
        &mut self,
        object: &Object,
        under: &str,
        asset: bool,
    ) -> Result<Vec<Field>, RecordError> {
        // Numbering them: the list of the attributes held and the list of
        // each with its number, and each number twice at its heap block (the
        // tables of numbers are charged as they grow, in `numbered`).
        let (count, numbers) =
            self.about
                .indices(object, asset)
                .fold((0, 0), |(count, numbers), i| {
                    let a = &self.about.attributes[i];
                    let number = a.index.as_ref().map_or(0, String::len).max(20);
                    (count + 1, numbers + 2 * heap(number))
                });
        self.budget.charge(
            heap(count * size_of::<&Attribute>())
                + heap(count * size_of::<(&Attribute, String)>())
                + numbers,
        )?;
        let held = self.about.of(object, asset);
        let numbered = self.numbered(object, &held)?;
        let guid = asset && !object.guid.is_empty();
        let count = usize::from(guid)
            + object.fields.len()
            + numbered.iter().map(|(a, _)| a.fields.len()).sum::<usize>();
        // The list at its length, then each field's strings as they are
        // copied: an object a thousand segments point at is copied a
        // thousand times.
        self.budget.charge(heap(count * size_of::<Field>()))?;
        let mut out = Vec::with_capacity(count);
        if guid {
            let field = Field::new(
                self.budget.copy("GUID")?,
                self.budget.copy("GUID")?,
                self.budget.copy(&object.guid)?,
            );
            out.push(field);
        }
        for (name, value) in &object.fields {
            let field = Field::new(
                self.budget.concat(&[under, META, name])?,
                self.budget.copy(name)?,
                self.budget.copy(value)?,
            );
            out.push(field);
        }
        for (a, index) in numbered {
            for (name, value) in &a.fields {
                let field = Field::new(
                    self.budget
                        .concat(&[under, ATTRIBUTE, &a.name, "[", &index, "]/", META, name])?,
                    self.budget.concat(&[&a.name, "/", name])?,
                    self.budget.copy(value)?,
                );
                out.push(field);
            }
        }
        Ok(out)
    }

    /// Each value of an object's attributes with the number of its row.
    ///
    /// The file numbers the values. One it does not is numbered by its
    /// place among the values of the same attribute, skipping the numbers
    /// the file gives the others; so is one the file numbers as it numbers
    /// another before it, and that is said in the warnings: two values are
    /// never one row.
    fn numbered<'h>(
        &mut self,
        object: &Object,
        held: &[&'h Attribute],
    ) -> Result<Vec<(&'h Attribute, String)>, RecordError> {
        // Each table charged as it grows, and given back once numbering is
        // done.
        let mut given: HashMap<&str, HashSet<&str>> = HashMap::new();
        for a in held {
            if let Some(index) = &a.index {
                let set = entry_in(self.budget, &mut given, a.name.as_str())?;
                put_in(self.budget, set, index.as_str())?;
            }
        }
        let mut used: HashMap<&str, HashSet<String>> = HashMap::new();
        let mut next: HashMap<&str, usize> = HashMap::new();
        let mut out = Vec::with_capacity(held.len());
        for &a in held {
            entry_in(self.budget, &mut next, a.name.as_str())?;
            let used = entry_in(self.budget, &mut used, a.name.as_str())?;
            let mut free = || {
                let taken = given.get(a.name.as_str());
                let nth = next.entry(a.name.as_str()).or_default();
                loop {
                    let index = nth.to_string();
                    *nth += 1;
                    if !used.contains(&index) && !taken.is_some_and(|t| t.contains(index.as_str()))
                    {
                        return index;
                    }
                }
            };
            let index = match &a.index {
                Some(index) if !used.contains(index) => index.clone(),
                Some(index) => {
                    let other = free();
                    let who = if object.guid.is_empty() {
                        &object.class
                    } else {
                        &object.guid
                    };
                    let warning = self.budget.written(&[
                        &"`",
                        &ATTRIBUTE,
                        &Quoted(&a.name),
                        &"` of `",
                        &Quoted(who),
                        &"` numbers two values `",
                        &Quoted(index),
                        &"`: the second is numbered `",
                        &other,
                        &"`",
                    ])?;
                    self.warn(warning)?;
                    other
                }
                None => free(),
            };
            put_in(self.budget, used, index.clone())?;
            out.push((a, index));
        }
        self.budget.release(
            tables_of(&given) + tables_of(&used) + hash_table::<(&str, usize)>(next.capacity()),
        );
        Ok(out)
    }

    /// Say `warning`, charged already, unless it has been said: an object
    /// a thousand segments point at is read a thousand times, and says
    /// what it says once.
    fn warn(&mut self, warning: String) -> Result<(), RecordError> {
        let key = said_key(&warning);
        let at = self.said.get(&key);
        if at.is_some_and(|at| at.iter().any(|&i| self.warnings[i] == warning)) {
            self.budget.release(heap(warning.capacity()));
            return Ok(());
        }
        let mut left = 0;
        if at.is_none() {
            // The entry, the table it grows into when it is full (the one
            // it leaves given back once the entry is in), and its list of
            // four.
            left = self.budget.insert::<(u64, Vec<usize>)>(
                self.said.len(),
                self.said.capacity(),
                &[],
            )?;
            self.budget.charge(heap(4 * size_of::<usize>()))?;
        }
        let i = self.warnings.len();
        self.budget.push(self.warnings, warning, &[])?;
        self.said.entry(key).or_default().push(i);
        self.budget.release(left);
        Ok(())
    }
}

/// The key a warning is found again by: the hash of its text. Two texts may
/// share one; the texts are compared.
fn said_key(warning: &str) -> u64 {
    #[cfg(test)]
    if tests::COLLIDE.with(std::cell::Cell::get) {
        return 0;
    }
    let mut h = std::hash::DefaultHasher::new();
    warning.hash(&mut h);
    h.finish()
}

/// An attribute's value, its references resolved ([`xml::unescape`]),
/// charged to `budget` before it is built: at the length it is read from,
/// which it never passes. The text is UTF-8, so `from_utf8_lossy` borrows
/// it and copies nothing.
fn attribute(
    e: &BytesStart<'_>,
    want: &str,
    budget: &mut Budget,
) -> Result<Option<String>, RecordError> {
    // The first attribute of the name. quick-xml's check for a name written
    // twice compares each with every one before it, a time in the square
    // of their number: the first is the one taken all the same.
    let mut all = e.attributes();
    all.with_checks(false);
    let Some(a) = all.flatten().find(|a| a.key.as_ref() == want.as_bytes()) else {
        return Ok(None);
    };
    budget.charge(heap(a.value.len()))?;
    Ok(Some(xml::unescape(&String::from_utf8_lossy(&a.value))))
}

/// An attribute's value read as a number of milliseconds, its copy given
/// back once it is read.
fn time(e: &BytesStart<'_>, want: &str, budget: &mut Budget) -> Result<Option<u64>, RecordError> {
    let Some(v) = attribute(e, want, budget)? else {
        return Ok(None);
    };
    let time = v.trim().parse().ok();
    budget.release(heap(v.capacity()));
    Ok(time)
}

fn parse(text: &str, budget: &mut Budget) -> Result<(Vec<Object>, Vec<Attribute>), RecordError> {
    /// The element whose text is being read.
    enum Reading {
        Nothing,
        Guid,
        Meta(String),
    }

    // The message of a refusal for malformed text, made while all that was
    // read is held: set aside until the text is read.
    budget.charge(malformed_most())?;
    let mut reader = xml::reader(text);
    // Every object in the order its start tag is written, filled in while
    // it is open: an object written inside another is its own object, and
    // the outer one goes on after it.
    let mut out: Vec<Object> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut attributes: Vec<Attribute> = Vec::new();
    // The attributes open, the innermost last: one written inside another
    // is its own, and the outer one goes on after it.
    let mut held: Vec<Attribute> = Vec::new();
    let mut reading = Reading::Nothing;
    let mut value = String::new();
    // What quick-xml keeps of the elements open, and how many are.
    let mut opened = xml::Opened::new(text);
    let mut depth = 0;
    loop {
        opened.ahead(reader.buffer_position() as usize, depth, budget)?;
        let event = reader
            .read_event()
            .map_err(|e| malformed(format_args!("{e}")))?;
        let (e, empty) = match event {
            // Nested as deep as an XML record may be ([`xml::MAX_DEPTH`]),
            // an asset being one.
            Event::Start(_) | Event::Empty(_) if depth >= xml::MAX_DEPTH => {
                return Err(RecordError::TooDeep {
                    limit: xml::MAX_DEPTH,
                });
            }
            Event::Start(e) => {
                opened.open(e.name().as_ref(), depth, budget)?;
                depth += 1;
                (e, false)
            }
            Event::Empty(e) => (e, true),
            // The value grows by what it is read from at most, charged
            // before it does. The text is UTF-8: `from_utf8_lossy` borrows.
            Event::Text(t) => {
                if !matches!(reading, Reading::Nothing) {
                    budget.reserve(&mut value, t.len())?;
                    xml::unescape_into(&String::from_utf8_lossy(&t), &mut value);
                }
                continue;
            }
            Event::CData(t) => {
                if !matches!(reading, Reading::Nothing) {
                    budget.append(&mut value, &String::from_utf8_lossy(&t))?;
                }
                continue;
            }
            Event::End(e) => {
                // An end tag closing no element, or another than the last
                // opened, is refused here.
                opened.close(e.name().as_ref())?;
                depth -= 1;
                let current = open.last().copied();
                match e.name().as_ref() {
                    b"MAObject" => {
                        open.pop();
                    }
                    b"MVAttribute" => {
                        if let Some(mut a) = held.pop().filter(|a| !a.fields.is_empty()) {
                            // Written inside an object and naming none, it
                            // is about that object.
                            if let (true, Some(o)) = (a.object.is_empty(), current) {
                                a.object = budget.copy(&out[o].guid)?;
                            }
                            budget.push(&mut attributes, a, &[])?;
                        }
                    }
                    b"GUID" | b"Meta" => {
                        let read = std::mem::replace(&mut reading, Reading::Nothing);
                        // Moved, not copied: its block was charged as it
                        // grew, and its name when it was read.
                        let mut v = std::mem::take(&mut value);
                        trim_in_place(&mut v);
                        if v.is_empty() {
                            continue;
                        }
                        match read {
                            Reading::Guid => {
                                if let Some(o) = current {
                                    out[o].guid = v;
                                }
                            }
                            // A field inside an attribute is the
                            // attribute's, wherever the attribute is written.
                            Reading::Meta(name) => {
                                let fields = match (held.last_mut(), current) {
                                    (Some(a), _) => Some(&mut a.fields),
                                    (None, Some(o)) => Some(&mut out[o].fields),
                                    (None, None) => None,
                                };
                                if let Some(fields) = fields {
                                    budget.push(fields, (name, v), &[])?;
                                }
                            }
                            Reading::Nothing => {}
                        }
                    }
                    _ => {}
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let current = open.last().copied();
        match e.name().as_ref() {
            b"MAObject" => {
                let class = attribute(&e, "mdclass", budget)?.unwrap_or_default();
                let object = Object {
                    class,
                    ..Default::default()
                };
                budget.push(&mut out, object, &[])?;
                if !empty {
                    budget.push(&mut open, out.len() - 1, &[])?;
                }
            }
            b"MVAttribute" if !empty => {
                // Its strings are charged as they are read; the attribute
                // itself in the list it is moved to when it closes.
                let name = match attribute(&e, "type", budget)? {
                    Some(name) => name,
                    None => attribute(&e, "attribute", budget)?.unwrap_or_default(),
                };
                // ` 1 ` is the value numbered 1.
                let index = attribute(&e, "index", budget)?
                    .map(|mut i| {
                        trim_in_place(&mut i);
                        i
                    })
                    .filter(|i| !i.is_empty());
                let a = Attribute {
                    name,
                    index,
                    object: attribute(&e, "objectid", budget)?.unwrap_or_default(),
                    fields: Vec::new(),
                };
                budget.push(&mut held, a, &[])?;
            }
            b"GUID" if !empty => {
                reading = Reading::Guid;
                value.clear();
            }
            b"Meta" if !empty => {
                if let Some(name) = attribute(&e, "name", budget)? {
                    reading = Reading::Meta(name);
                    value.clear();
                }
            }
            b"StratumEx" => {
                if let Some(o) = current {
                    if let Some(name) = attribute(&e, "name", budget)? {
                        let stratum = Stratum {
                            name,
                            segments: Vec::new(),
                            untimed: 0,
                        };
                        budget.push(&mut out[o].strata, stratum, &[])?;
                    }
                }
            }
            b"Segment" => {
                let Some(stratum) = current.and_then(|o| out[o].strata.last_mut()) else {
                    continue;
                };
                match (time(&e, "begin", budget)?, time(&e, "end", budget)?) {
                    (Some(begin), Some(end)) => {
                        let content =
                            attribute(&e, "contentid", budget)?.filter(|c| !c.trim().is_empty());
                        let cut = Cut {
                            begin,
                            end,
                            content,
                        };
                        budget.push(&mut stratum.segments, cut, &[])?;
                    }
                    _ => stratum.untimed += 1,
                }
            }
            _ => {}
        }
    }
    budget.release(malformed_most());
    Ok((out, attributes))
}

/// The fields every asset has, whatever the archive's data model: Avid's
/// own, which a site does not rename.
const TITLE: &str = "MAINTITLE";
const REGISTERED: &str = "REGISTRATION_DATETIME";
const MODIFIED: &str = "MODIFICATION_DATETIME";

/// The plan an asset is read by when the consumer has none for it.
///
/// Its title, when it was registered and last changed, and what was said:
/// a track whose segments each hold one field and nothing else, which is
/// what a caption or a transcript line is, and which mostly last some time.
/// A locator marks a point (its segment ends where it begins), so a track
/// of locators is not taken for speech even when each holds a single note;
/// a track of stories with a number and a title is not either. A track of
/// stories holding its titles alone, each story lasting, is
/// indistinguishable from captions by its shape and would be: an archive
/// that has one names its speech in a plan of its own. The longest such
/// track comes first, so it is the one read. What an attribute says of a
/// segment is beside the point: a caption with a note on it is a caption.
pub fn default_plan(record: &Record) -> ReadingPlan {
    let held = |name: &str| record.has(name).then(|| name.to_string());
    fn own(s: &Segment) -> Vec<&str> {
        s.fields
            .iter()
            .filter(|f| !f.path.contains(ATTRIBUTE))
            .map(|f| f.name.as_str())
            .collect()
    }
    let mut speech: Vec<(usize, TrackRule)> = record
        .tracks
        .iter()
        .filter_map(|t| {
            let saying: Vec<(&Segment, Vec<&str>)> = t
                .segments
                .iter()
                .map(|s| (s, own(s)))
                .filter(|(_, fields)| !fields.is_empty())
                .collect();
            let field = *saying.first()?.1.first()?;
            let one_field = saying.iter().all(|(_, fields)| fields[..] == [field]);
            // Words are said over some time: more than half the segments
            // last, where locators all mark points.
            let lasting = saying.iter().filter(|(s, _)| s.end_ms > s.start_ms).count();
            (one_field && 2 * lasting > saying.len()).then(|| {
                (
                    saying.len(),
                    TrackRule {
                        track: t.name.clone(),
                        field: field.to_string(),
                        role: TrackRole::Speech,
                    },
                )
            })
        })
        .collect();
    // Stable: of two tracks as long, the one the asset lists first.
    speech.sort_by_key(|(said, _)| std::cmp::Reverse(*said));

    ReadingPlan {
        null_values: Vec::new(),
        title: held(TITLE),
        created: held(REGISTERED),
        modified: held(MODIFIED),
        content: held(TITLE)
            .into_iter()
            .map(|field| Content {
                field,
                kind: ContentKind::Title,
            })
            .collect(),
        tracks: speech.into_iter().map(|(_, rule)| rule).collect(),
        // An asset shows each of its groups, held once or more.
        groups: Vec::new(),
    }
}

/// The objects by their GUID, in a table made at its size and charged to
/// `budget` before it is.
fn by_guid<'o>(
    objects: &'o [Object],
    budget: &mut Budget,
) -> Result<HashMap<&'o str, &'o Object>, RecordError> {
    let named = || objects.iter().filter(|o| !o.guid.is_empty());
    let count = named().count();
    budget.charge(hash_table::<(&str, &Object)>(count))?;
    let mut by_guid = HashMap::with_capacity(count);
    by_guid.extend(named().map(|o| (o.guid.as_str(), o)));
    Ok(by_guid)
}

/// The value `key` holds in `map`, a new one put there if it has none: the
/// entry charged to `budget`, with the table the map grows into when it is
/// full (the one it leaves given back once the entry is in).
fn entry_in<'m, K: Eq + Hash, V: Default>(
    budget: &mut Budget,
    map: &'m mut HashMap<K, V>,
    key: K,
) -> Result<&'m mut V, RecordError> {
    let left = if map.contains_key(&key) {
        0
    } else {
        budget.insert::<(K, V)>(map.len(), map.capacity(), &[])?
    };
    let value = map.entry(key).or_default();
    budget.release(left);
    Ok(value)
}

/// Put `value` in `set`, charged to `budget` as [`entry_in`] charges.
fn put_in<T: Eq + Hash>(
    budget: &mut Budget,
    set: &mut HashSet<T>,
    value: T,
) -> Result<(), RecordError> {
    if !set.contains(&value) {
        let left = budget.insert::<T>(set.len(), set.capacity(), &[])?;
        set.insert(value);
        budget.release(left);
    }
    Ok(())
}

/// What a map of sets holds in tables: its own and each set's.
fn tables_of<K, T>(map: &HashMap<K, HashSet<T>>) -> usize {
    hash_table::<(K, HashSet<T>)>(map.capacity())
        + map
            .values()
            .map(|set| hash_table::<T>(set.capacity()))
            .sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read_document;

    /// The file's bytes, read as the crate reads any record.
    fn read(bytes: &[u8]) -> Result<Record, RecordError> {
        crate::read(bytes)
    }

    // A list is charged at the block it grows into, not item by item: an
    // object with one field holds a list of four, as the allocator gives
    // it.
    #[test]
    fn a_list_is_charged_at_its_capacity() {
        let text = "<AXFRoot><MAObject mdclass='CUE'><GUID>c</GUID>\
                    <Meta name='TEXT'>Hi</Meta></MAObject></AXFRoot>";
        let mut budget = Budget::unbounded();
        let (objects, _) = parse(text, &mut budget).unwrap();
        assert_eq!(objects[0].fields.capacity(), 4);
        let strings = ["CUE", "c", "TEXT", "Hi"].map(|s| heap(s.len()));
        // With the list of the objects open, and what quick-xml keeps of
        // the three elements open at most: where each starts, in a list of
        // four, and their names (`AXFRoot`, `MAObject`, `GUID`), in a list
        // grown from 8 bytes to 16 and 32; and the reader's own list of
        // where those names are, of four.
        assert_eq!(
            budget.spent(),
            heap(4 * size_of::<Object>())
                + heap(4 * size_of::<(String, String)>())
                + strings.iter().sum::<usize>()
                + heap(4 * size_of::<usize>())
                + heap(4 * size_of::<usize>())
                + heap(32)
                + heap(4 * size_of::<(usize, usize)>())
        );
        // An attribute's value alike, in the list of them.
        let text = "<AXFRoot><MVAttribute type='T' objectid='o'>\
                    <Meta name='N'>v</Meta></MVAttribute></AXFRoot>";
        let mut budget = Budget::unbounded();
        let (_, attributes) = parse(text, &mut budget).unwrap();
        assert_eq!(attributes.capacity(), 4);
        // The list of them, the list of those open while it is read, and
        // what quick-xml keeps of the elements open (`AXFRoot`,
        // `MVAttribute`, `Meta`: their names grown from 8 bytes to 18 and
        // 36), and where the reader finds those names.
        assert_eq!(
            budget.spent(),
            2 * heap(4 * size_of::<Attribute>())
                + heap(4 * size_of::<(String, String)>())
                + 4 * heap(1)
                + heap(4 * size_of::<usize>())
                + heap(36)
                + heap(4 * size_of::<(usize, usize)>())
        );
        // A record's lists of fields, whose lengths are known before they
        // are filled, are allocated at them: charged an item at a time,
        // they hold no free slot the charge would miss.
        let r = read(&utf16(&with_attributes())).unwrap();
        let lists = std::iter::once(&r.fields)
            .chain(r.tracks.iter().flat_map(|t| &t.segments).map(|s| &s.fields));
        for fields in lists {
            assert_eq!(fields.capacity(), fields.len());
        }
    }

    // Telling the asset builds two lookups, charged before they are made
    // or grow and given back once it is told: the objects the segments
    // point at, and how many attributes each has. The least limit it is
    // told within is the most it holds.
    #[test]
    fn telling_the_asset_is_charged() {
        let text = with_attributes();
        let mut budget = Budget::unbounded();
        let (objects, attributes) = parse(&text, &mut budget).unwrap();
        let cuts = objects
            .iter()
            .flat_map(|o| &o.strata)
            .flat_map(|s| &s.segments)
            .filter(|c| c.content.is_some())
            .count();
        assert!(cuts > 0 && !attributes.is_empty());
        let tell = |limit: usize| {
            let mut budget = Budget::of_bytes(limit);
            let (found, blocks) =
                crate::counting::peak_of(|| asset(&objects, &attributes, &mut budget).is_ok());
            (found, blocks, budget.spent())
        };
        let (found, blocks, spent) = tell(usize::MAX);
        assert!(found);
        assert_eq!(spent, 0);
        let least = (0..=blocks).find(|&l| tell(l).0).unwrap();
        assert_eq!(least, blocks);
        let mut budget = Budget::unbounded();
        let found = asset(&objects, &attributes, &mut budget).unwrap();
        assert_eq!(found.map(|o| o.class.as_str()), Some("PROGRAM"));
    }

    fn utf16(text: &str) -> Vec<u8> {
        [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect()
    }

    const PROGRAM: &str = r#"<?xml version='1.0' encoding='utf-16'?>
<AXFRoot>
  <MAObject type="default" mdclass="PROGRAM">
    <GUID dmname="">a-0001</GUID>
    <Meta name="MAINTITLE" format="string">The late edition &amp; more</Meta>
    <Meta name="REMARK" format="string" />
    <Meta name="ABSTRACT" format="string">  </Meta>
    <Meta name="REGISTRATION_DATETIME" format="string">20230917082215</Meta>
    <Meta name="MODIFICATION_DATETIME" format="string">20231002194507</Meta>
    <StratumEx name="CHAPTERS">
      <Group orderidx="0" id="0">
        <Segment id="0" contentid="s-1" begin="0" end="540000" />
      </Group>
    </StratumEx>
    <StratumEx name="SUBTITLES">
      <Group orderidx="0" id="0">
        <Segment id="0" contentid="c-1" begin="3120" end="7450" />
        <Segment id="1" contentid="c-2" begin="8010" end="9630" />
      </Group>
    </StratumEx>
    <StratumEx name="EDIT_LOG">
      <Group orderidx="0" id="0">
        <Segment id="4" contentid="not-in-the-file" begin="0" end="5000" />
      </Group>
    </StratumEx>
    <StratumEx name="ACCESS" />
    <StratumEx name="BASE">
      <Group orderidx="0" id="0">
        <Segment id="0" begin="0" end="1500" />
      </Group>
    </StratumEx>
  </MAObject>
  <MAObject type="default" mdclass="SUBTITLE_CUE">
    <GUID dmname="">c-1</GUID>
    <Meta name="SUBTITLES" format="string">Good evening, here is</Meta>
  </MAObject>
  <MAObject type="default" mdclass="SUBTITLE_CUE">
    <GUID dmname="">c-2</GUID>
    <Meta name="SUBTITLES" format="string">the late news in brief:</Meta>
  </MAObject>
  <MAObject type="default" mdclass="CHAPTER">
    <GUID dmname="">s-1</GUID>
    <Meta name="NUMBER" format="string">1</Meta>
    <Meta name="CHAPTER_NAME" format="string">City budget</Meta>
  </MAObject>
</AXFRoot>"#;

    /// [`PROGRAM`] with `levels` elements nested in its root after its
    /// objects: `levels + 1` deep, its root counted.
    fn nested_in_program(levels: usize, inner: &str) -> Vec<u8> {
        let nest = format!(
            "{}{inner}{}</AXFRoot>",
            "<x>".repeat(levels),
            "</x>".repeat(levels)
        );
        utf16(&PROGRAM.replacen("</AXFRoot>", &nest, 1))
    }

    // An asset nests as deep as an XML record may, as `limits.md` says:
    // refused at the element past it, an empty one counted alike.
    #[test]
    fn an_asset_nested_past_the_xml_limit_is_refused() {
        let limit = xml::MAX_DEPTH;
        assert!(read(&nested_in_program(limit - 1, "")).is_ok());
        assert_eq!(
            read(&nested_in_program(limit, "")),
            Err(RecordError::TooDeep { limit })
        );
        assert_eq!(
            read(&nested_in_program(limit - 1, "<y/>")),
            Err(RecordError::TooDeep { limit })
        );
        // 100,000 levels are refused at the 257th, not walked.
        assert_eq!(
            read(&nested_in_program(100_000, "")),
            Err(RecordError::TooDeep { limit })
        );
    }

    #[test]
    fn an_export_is_known_by_its_root() {
        assert!(is_axf(PROGRAM));
        assert!(!is_axf("<record><title>T</title></record>"));
        assert!(matches!(
            super::read("<record/>"),
            Err(RecordError::NotARecord(_))
        ));
    }

    #[test]
    fn an_asset_is_its_fields_and_its_tracks_put_back_together() {
        let r = read(&utf16(PROGRAM)).unwrap();
        assert_eq!((r.syntax, r.root.as_str()), (Syntax::Axf, "PROGRAM"));
        let fields: Vec<(&str, &str, &str)> = r
            .fields
            .iter()
            .map(|f| (f.path.as_str(), f.name.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(
            fields,
            [
                ("GUID", "GUID", "a-0001"),
                ("Meta:MAINTITLE", "MAINTITLE", "The late edition & more"),
                (
                    "Meta:REGISTRATION_DATETIME",
                    "REGISTRATION_DATETIME",
                    "20230917082215"
                ),
                (
                    "Meta:MODIFICATION_DATETIME",
                    "MODIFICATION_DATETIME",
                    "20231002194507"
                ),
            ]
        );
        let tracks: Vec<(&str, usize)> = r
            .tracks
            .iter()
            .map(|t| (t.name.as_str(), t.segments.len()))
            .collect();
        // A track with no segment is not one the asset has.
        assert_eq!(
            tracks,
            [
                ("CHAPTERS", 1),
                ("SUBTITLES", 2),
                ("EDIT_LOG", 1),
                ("BASE", 1),
            ]
        );
        let captions = &r.tracks[1];
        assert_eq!(captions.path, "Stratum:SUBTITLES");
        assert_eq!(
            (captions.segments[0].start_ms, captions.segments[0].end_ms),
            (3120, 7450)
        );
        assert_eq!(
            captions.segments[1].fields,
            [Field::new(
                "Stratum:SUBTITLES/Meta:SUBTITLES",
                "SUBTITLES",
                "the late news in brief:"
            )]
        );
        assert_eq!(r.tracks[0].segments[0].fields.len(), 2);
        // Pointing at nothing, or at no object: a place in time, no words.
        assert_eq!(
            (
                r.tracks[2].segments[0].start_ms,
                r.tracks[2].segments[0].end_ms
            ),
            (0, 5000)
        );
        assert!(r.tracks[2].segments[0].fields.is_empty());
        assert!(r.tracks[3].segments[0].fields.is_empty());
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    }

    /// Multi-valued attributes, written after the objects as an export
    /// writes them.
    const ATTRIBUTES: &str = r#"  <MVAttribute type="AUTHORS" index="0" attribute="AUTHORS" mdclass="PROGRAM" objectid="a-0001">
    <Meta name="FUNCTION" format="string">7</Meta>
    <Meta name="NAME" format="string">Ada Lindqvist</Meta>
    <Meta name="REMARKS" format="string" />
  </MVAttribute>
  <MVAttribute type="AUTHORS" index="1" attribute="AUTHORS" mdclass="PROGRAM" objectid="a-0001">
    <Meta name="NAME" format="string">Noor Haddad</Meta>
  </MVAttribute>
  <MVAttribute type="RENDITIONS" attribute="RENDITIONS" mdclass="PROGRAM" objectid="a-0001">
    <Meta name="MAINTITLE" format="string">Proxy file</Meta>
  </MVAttribute>
  <MVAttribute type="HISTORY" index="0" attribute="HISTORY" mdclass="PROGRAM" objectid="a-0001">
    <Meta name="SYSTEM" format="string" />
  </MVAttribute>
  <MVAttribute type="NOTES" index="0" attribute="NOTES" mdclass="SUBTITLE_CUE" objectid="c-1">
    <Meta name="NOTE" format="string">Inaudible</Meta>
  </MVAttribute>
</AXFRoot>"#;

    fn with_attributes() -> String {
        PROGRAM.replace("</AXFRoot>", ATTRIBUTES)
    }

    #[test]
    fn a_multi_valued_attribute_is_fields_of_the_object_it_names() {
        let r = read(&utf16(&with_attributes())).unwrap();
        let held: Vec<(&str, &str, &str)> = r
            .fields
            .iter()
            .filter(|f| f.path.starts_with(ATTRIBUTE))
            .map(|f| (f.path.as_str(), f.name.as_str(), f.value.as_str()))
            .collect();
        // One path a value, one name an attribute's field. A field holding
        // nothing is not one, and neither is an attribute of such fields.
        assert_eq!(
            held,
            [
                (
                    "Attribute:AUTHORS[0]/Meta:FUNCTION",
                    "AUTHORS/FUNCTION",
                    "7"
                ),
                (
                    "Attribute:AUTHORS[0]/Meta:NAME",
                    "AUTHORS/NAME",
                    "Ada Lindqvist"
                ),
                (
                    "Attribute:AUTHORS[1]/Meta:NAME",
                    "AUTHORS/NAME",
                    "Noor Haddad"
                ),
                (
                    "Attribute:RENDITIONS[0]/Meta:MAINTITLE",
                    "RENDITIONS/MAINTITLE",
                    "Proxy file"
                ),
            ]
        );
        // The asset's own fields come first and are what they were.
        let own = read(&utf16(PROGRAM)).unwrap();
        assert_eq!(r.fields[..own.fields.len()], own.fields[..]);
        // The title of a rendition is not a title of the asset.
        let titles = r.fields.iter().filter(|f| f.name == "MAINTITLE");
        assert_eq!(titles.count(), 1);

        assert_eq!(
            r.tracks[1].segments[0].fields[1],
            Field::new(
                "Stratum:SUBTITLES/Attribute:NOTES[0]/Meta:NOTE",
                "NOTES/NOTE",
                "Inaudible"
            )
        );
        assert_eq!(r.tracks[1].segments[1].fields.len(), 1);
    }

    #[test]
    fn an_attribute_is_read_wherever_it_is_written() {
        // Inside the object and naming none: about that object.
        let inside = r#"<AXFRoot><MAObject mdclass="FEATURE">
            <GUID>b-0002</GUID>
            <Meta name="MAINTITLE">The budget passes</Meta>
            <MVAttribute type="TOPICS" index="0"><Meta name="TOPIC">4</Meta></MVAttribute>
            <Meta name="SYNOPSIS">The vote is done.</Meta>
        </MAObject></AXFRoot>"#;
        let names = |text: &str| -> Vec<String> {
            let r = read(text.as_bytes()).unwrap();
            r.fields.into_iter().map(|f| f.name).collect()
        };
        assert_eq!(
            names(inside),
            ["GUID", "MAINTITLE", "SYNOPSIS", "TOPICS/TOPIC"]
        );
        // Beside the objects and naming none: the asset's.
        let beside = r#"<AXFRoot><MAObject mdclass="FEATURE"><GUID>b-0002</GUID></MAObject>
            <MVAttribute type="TOPICS"><Meta name="TOPIC">4</Meta></MVAttribute></AXFRoot>"#;
        assert_eq!(names(beside), ["GUID", "TOPICS/TOPIC"]);
        // Naming an object the export left out: nobody's.
        let orphan = beside.replace("<MVAttribute ", "<MVAttribute objectid=\"z-9\" ");
        assert_eq!(names(&orphan), ["GUID"]);
    }

    #[test]
    fn a_caption_with_a_note_on_it_is_still_a_caption() {
        let r = read(&utf16(&with_attributes())).unwrap();
        let plan = default_plan(&r);
        assert_eq!(plan, default_plan(&read(&utf16(PROGRAM)).unwrap()));
        let c = read_document(&r, &plan);
        assert_eq!(
            c.elements[1].text,
            "Good evening, here is the late news in brief:"
        );
        // With no plan of the consumer's, what the attributes hold is not
        // read.
        assert_eq!(c.elements.len(), 2);
    }

    #[test]
    fn the_asset_is_the_object_nothing_points_at_wherever_it_is_listed() {
        let (head, rest) = PROGRAM.split_once("  <MAObject").unwrap();
        let (asset, linked) = rest.split_once("  <MAObject").unwrap();
        let (linked, tail) = linked.rsplit_once("</AXFRoot>").unwrap();
        let reordered = format!("{head}  <MAObject{linked}  <MAObject{asset}</AXFRoot>{tail}");
        assert_eq!(read(reordered.as_bytes()).unwrap().root, "PROGRAM");
    }

    #[test]
    fn the_asset_is_not_an_object_left_unpointed_before_it() {
        // A caption whose segment the export cut, listed first: nothing
        // points at it either, and it holds no track.
        let orphan = r#"<MAObject mdclass="SUBTITLE_CUE"><GUID>c-9</GUID>
            <Meta name="SUBTITLES">Cut.</Meta></MAObject>"#;
        let text = PROGRAM.replacen("<AXFRoot>", &format!("<AXFRoot>{orphan}"), 1);
        let r = read(text.as_bytes()).unwrap();
        assert_eq!(r.root, "PROGRAM");
        assert_eq!(r.first("GUID"), Some("a-0001"));

        // No track anywhere: the object the attributes are about.
        let stories = r#"<AXFRoot>
            <MAObject mdclass="CLIP"><GUID>k-1</GUID></MAObject>
            <MAObject mdclass="FEATURE"><GUID>b-2</GUID></MAObject>
            <MVAttribute type="TOPICS" objectid="b-2"><Meta name="TOPIC">4</Meta></MVAttribute>
            </AXFRoot>"#;
        assert_eq!(read(stories.as_bytes()).unwrap().root, "FEATURE");
        // Nothing to tell them apart: the first listed.
        let plain = r#"<AXFRoot><MAObject mdclass="CLIP"><GUID>k-1</GUID></MAObject>
            <MAObject mdclass="FEATURE"><GUID>b-2</GUID></MAObject></AXFRoot>"#;
        assert_eq!(read(plain.as_bytes()).unwrap().root, "CLIP");
    }

    #[test]
    fn undeclared_an_asset_reads_as_its_title_and_what_was_said() {
        let r = read(&utf16(PROGRAM)).unwrap();
        let plan = default_plan(&r);
        assert_eq!(plan.title.as_deref(), Some("MAINTITLE"));
        // Captions hold one field a segment. A story holds a number and a
        // title, and is not speech.
        assert_eq!(
            plan.tracks,
            [TrackRule {
                track: "SUBTITLES".into(),
                field: "SUBTITLES".into(),
                role: TrackRole::Speech,
            }]
        );

        let c = read_document(&r, &plan);
        /// Kind, text, and the turn's start and end.
        type Read<'a> = (&'a str, &'a str, Option<(u64, u64)>);
        let read: Vec<Read> = c
            .elements
            .iter()
            .map(|e| {
                (
                    e.kind.as_str(),
                    e.text.as_str(),
                    e.turn.as_ref().map(|t| (t.span.start_ms, t.span.end_ms)),
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                ("doco:SectionTitle", "The late edition & more", None),
                (
                    "doco:Paragraph",
                    "Good evening, here is the late news in brief:",
                    Some((3120, 9630))
                ),
            ]
        );
        assert!(c.elements.iter().all(|e| e.provenance == "axf"));
        assert_eq!(c.info.title.as_deref(), Some("The late edition & more"));
        assert_eq!(c.info.created.as_deref(), Some("2023-09-17T08:22:15"));
        assert_eq!(c.info.modified.as_deref(), Some("2023-10-02T19:45:07"));
    }

    // A locator holding a single note has the shape of a caption, and
    // marks a point: its notes are not read as what was said.
    #[test]
    fn a_track_of_locators_is_not_speech() {
        let text = PROGRAM
            .replace(
                r#"<StratumEx name="SUBTITLES">"#,
                r#"<StratumEx name="MARKERS">
      <Group orderidx="0" id="0">
        <Segment id="0" contentid="l-1" begin="1000" end="1000" />
        <Segment id="1" contentid="l-2" begin="2000" end="2000" />
        <Segment id="2" contentid="l-3" begin="2500" end="2500" />
      </Group>
    </StratumEx>
    <StratumEx name="SUBTITLES">"#,
            )
            .replace(
                "</AXFRoot>",
                r#"<MAObject mdclass="MARKER"><GUID>l-1</GUID><Meta name="REMARK">audio drop, check</Meta></MAObject>
  <MAObject mdclass="MARKER"><GUID>l-2</GUID><Meta name="REMARK">wrong lower third</Meta></MAObject>
  <MAObject mdclass="MARKER"><GUID>l-3</GUID><Meta name="REMARK">fix the cut</Meta></MAObject>
</AXFRoot>"#,
            );
        let r = read(text.as_bytes()).unwrap();
        assert_eq!(r.tracks.len(), 5, "{:?}", r.tracks);
        // Longer than the captions, and still not speech.
        let plan = default_plan(&r);
        let tracks: Vec<&str> = plan.tracks.iter().map(|t| t.track.as_str()).collect();
        assert_eq!(tracks, ["SUBTITLES"]);
        // With no captions, nothing is read as speech.
        let alone = text
            .replace(
                r#"<StratumEx name="SUBTITLES">"#,
                r#"<StratumEx name="SUBTITLES_OFF">"#,
            )
            .replace(r#"contentid="c-1""#, r#"contentid="none""#)
            .replace(r#"contentid="c-2""#, r#"contentid="none""#);
        let r = read(alone.as_bytes()).unwrap();
        assert!(default_plan(&r).tracks.is_empty());
        let c = read_document(&r, &default_plan(&r));
        assert!(
            c.elements.iter().all(|e| e.turn.is_none()),
            "{:?}",
            c.elements
        );
    }

    #[test]
    fn a_story_with_no_track_is_its_fields() {
        let story = r#"<AXFRoot><MAObject type="default" mdclass="FEATURE">
            <GUID>b-0002</GUID>
            <Meta name="MAINTITLE" format="string">The budget passes</Meta>
            <Meta name="SYNOPSIS" format="string">The vote is done.</Meta>
        </MAObject></AXFRoot>"#;
        let r = read(story.as_bytes()).unwrap();
        assert_eq!(r.root, "FEATURE");
        assert!(r.tracks.is_empty());
        let c = read_document(&r, &default_plan(&r));
        // The synopsis is the archive's field: with no plan of the
        // consumer's, it is not read.
        assert_eq!(c.elements.len(), 1);
        assert_eq!(c.elements[0].source_path.as_deref(), Some("Meta:MAINTITLE"));
    }

    #[test]
    fn an_object_written_inside_another_leaves_the_outer_one_whole() {
        let nested = r#"<AXFRoot><MAObject mdclass="FEATURE">
            <GUID>b-7</GUID>
            <Meta name="MAINTITLE">Ferry service resumes</Meta>
            <MAObject mdclass="CLIP"><GUID>k-7</GUID><Meta name="MAINTITLE">Clip</Meta></MAObject>
            <Meta name="SYNOPSIS">After the storm.</Meta>
            <MVAttribute type="TOPICS"><Meta name="TOPIC">4</Meta></MVAttribute>
        </MAObject></AXFRoot>"#;
        let r = read(nested.as_bytes()).unwrap();
        assert_eq!(r.root, "FEATURE");
        let fields: Vec<(&str, &str)> = r
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(
            fields,
            [
                ("GUID", "b-7"),
                ("MAINTITLE", "Ferry service resumes"),
                ("SYNOPSIS", "After the storm."),
                ("TOPICS/TOPIC", "4"),
            ]
        );
    }

    #[test]
    fn a_segment_with_no_time_is_left_out_and_said() {
        let text = PROGRAM.replace(
            r#"<Segment id="1" contentid="c-2" begin="8010" end="9630" />"#,
            r#"<Segment id="1" contentid="c-2" begin="8010.5" end="9630" />
               <Segment id="2" contentid="c-2" end="9900" />"#,
        );
        let r = read(text.as_bytes()).unwrap();
        assert_eq!(r.tracks[1].segments.len(), 1);
        assert_eq!(r.warnings.len(), 1);
        assert!(
            r.warnings[0].contains("2 in `Stratum:SUBTITLES`"),
            "{:?}",
            r.warnings
        );
        // The document read from it says so too.
        let c = read_document(&r, &default_plan(&r));
        assert_eq!(c.warnings, r.warnings);
    }

    #[test]
    fn a_value_the_file_does_not_number_takes_a_number_no_other_has() {
        let text = r#"<AXFRoot><MAObject mdclass="FEATURE"><GUID>b-1</GUID></MAObject>
            <MVAttribute type="ROLES" index="1"><Meta name="NAME">Ada</Meta></MVAttribute>
            <MVAttribute type="ROLES"><Meta name="NAME">Bo</Meta></MVAttribute>
            <MVAttribute type="ROLES"><Meta name="NAME">Cy</Meta></MVAttribute>
            <MVAttribute type="ROLES" index="0"><Meta name="NAME">Di</Meta></MVAttribute>
            </AXFRoot>"#;
        let r = read(text.as_bytes()).unwrap();
        let paths: Vec<(&str, &str)> = r
            .fields
            .iter()
            .skip(1)
            .map(|f| (f.path.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(
            paths,
            [
                ("Attribute:ROLES[1]/Meta:NAME", "Ada"),
                ("Attribute:ROLES[2]/Meta:NAME", "Bo"),
                ("Attribute:ROLES[3]/Meta:NAME", "Cy"),
                ("Attribute:ROLES[0]/Meta:NAME", "Di"),
            ]
        );
        // Four values, four rows.
        let t = crate::tables(&r, &crate::groups(&r));
        assert_eq!(t[1].rows.len(), 4);
    }

    thread_local! {
        /// Every warning's key the same, on this test's thread: two
        /// warnings sharing a hash are told apart by their texts.
        pub(super) static COLLIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    // Warnings are found again by the hash of their text: two that share
    // it are both said, a warning said again is still said once.
    #[test]
    fn warnings_sharing_a_hash_are_told_apart_by_their_text() {
        COLLIDE.with(|c| c.set(true));
        values_the_file_numbers_alike_are_two_rows_and_said();
    }

    // What an AXF warning quotes of the file (an attribute's type, the
    // object, the index it numbers twice, a stratum's name) is escaped and
    // cut as an error quotes it ([`Quoted`]).
    #[test]
    fn what_a_warning_quotes_of_the_file_is_escaped() {
        let text = "<AXFRoot><MAObject mdclass=\"FEATURE\"><GUID>b&#x202E;1</GUID>\
            <StratumEx name=\"S&#x2067;&#10;\"><Group>\
            <Segment begin=\"1.5\" end=\"9\"/></Group></StratumEx></MAObject>\
            <MVAttribute type=\"R&#x200F;\" index=\"1&#x202D;\"><Meta name=\"N\">a</Meta></MVAttribute>\
            <MVAttribute type=\"R&#x200F;\" index=\"1&#x202D;\"><Meta name=\"N\">b</Meta></MVAttribute>\
            </AXFRoot>";
        let r = read(text.as_bytes()).unwrap();
        assert_eq!(r.warnings.len(), 2, "{:?}", r.warnings);
        let all = r.warnings.concat();
        assert!(
            all.contains("`Attribute:R\\u{200f}` of `b\\u{202e}1` numbers two values `1\\u{202d}`"),
            "{all}"
        );
        assert!(all.contains("in `Stratum:S\\u{2067}\\n`"), "{all}");
        assert!(
            !all.chars()
                .any(|c| c.is_control() || ('\u{200E}'..='\u{2069}').contains(&c)),
            "{all:?}"
        );
    }

    #[test]
    fn values_the_file_numbers_alike_are_two_rows_and_said() {
        let text = r#"<AXFRoot><MAObject mdclass="FEATURE"><GUID>b-1</GUID></MAObject>
            <MVAttribute type="ROLES" index=" 1 "><Meta name="NAME">Ada</Meta></MVAttribute>
            <MVAttribute type="ROLES" index="1"><Meta name="NAME">Bo</Meta></MVAttribute>
            <MVAttribute type="ROLES" index="0"><Meta name="NAME">Cy</Meta></MVAttribute>
            <MVAttribute type="ROLES" index="1"><Meta name="NAME">Di</Meta></MVAttribute>
            </AXFRoot>"#;
        let r = read(text.as_bytes()).unwrap();
        let paths: Vec<(&str, &str)> = r
            .fields
            .iter()
            .skip(1)
            .map(|f| (f.path.as_str(), f.value.as_str()))
            .collect();
        // ` 1 ` is 1; the second and third 1 take the numbers no other has.
        assert_eq!(
            paths,
            [
                ("Attribute:ROLES[1]/Meta:NAME", "Ada"),
                ("Attribute:ROLES[2]/Meta:NAME", "Bo"),
                ("Attribute:ROLES[0]/Meta:NAME", "Cy"),
                ("Attribute:ROLES[3]/Meta:NAME", "Di"),
            ]
        );
        let t = crate::tables(&r, &crate::groups(&r));
        assert_eq!(t[1].rows.len(), 4);
        assert_eq!(r.warnings.len(), 2, "{:?}", r.warnings);
        assert!(
            r.warnings[0].contains("`Attribute:ROLES` of `b-1` numbers two values `1`")
                && r.warnings[0].ends_with("numbered `2`"),
            "{:?}",
            r.warnings
        );
        // An object two segments point at is read twice, and says what it
        // says once.
        let twice = r#"<AXFRoot><MAObject mdclass="PROGRAM"><GUID>a</GUID>
            <StratumEx name="S"><Group><Segment contentid="c" begin="0" end="9"/>
            <Segment contentid="c" begin="10" end="19"/></Group></StratumEx></MAObject>
            <MAObject mdclass="CUE"><GUID>c</GUID></MAObject>
            <MVAttribute type="ROLES" index="1" objectid="c"><Meta name="N">x</Meta></MVAttribute>
            <MVAttribute type="ROLES" index="1" objectid="c"><Meta name="N">y</Meta></MVAttribute>
            </AXFRoot>"#;
        let r = read(twice.as_bytes()).unwrap();
        assert_eq!(r.tracks[0].segments.len(), 2);
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
    }

    #[test]
    fn an_attribute_written_inside_another_is_its_own() {
        let text = r#"<AXFRoot><MAObject mdclass="FEATURE"><GUID>b-1</GUID></MAObject>
            <MVAttribute type="OUTER" index="0">
              <Meta name="A">before</Meta>
              <MVAttribute type="INNER" index="0"><Meta name="B">inner</Meta></MVAttribute>
              <Meta name="C">after</Meta>
            </MVAttribute></AXFRoot>"#;
        let r = read(text.as_bytes()).unwrap();
        let fields: Vec<(&str, &str)> = r
            .fields
            .iter()
            .skip(1)
            .map(|f| (f.path.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(
            fields,
            [
                ("Attribute:INNER[0]/Meta:B", "inner"),
                ("Attribute:OUTER[0]/Meta:A", "before"),
                ("Attribute:OUTER[0]/Meta:C", "after"),
            ]
        );
    }

    #[test]
    fn an_attribute_inside_an_object_naming_none_is_that_object_s() {
        // Inside the caption, not the asset: the caption's, read with it
        // on its segment, and not the asset's.
        let text = PROGRAM.replace(
            r#"<GUID dmname="">c-1</GUID>"#,
            r#"<GUID dmname="">c-1</GUID>
               <MVAttribute type="NOTES" index="0"><Meta name="NOTE">Inaudible</Meta></MVAttribute>"#,
        );
        let r = read(text.as_bytes()).unwrap();
        assert!(!r.fields.iter().any(|f| f.path.starts_with(ATTRIBUTE)));
        assert_eq!(
            r.tracks[1].segments[0].fields[1],
            Field::new(
                "Stratum:SUBTITLES/Attribute:NOTES[0]/Meta:NOTE",
                "NOTES/NOTE",
                "Inaudible"
            )
        );
    }

    /// An asset whose caption of `size` bytes `segments` segments point at.
    fn repeated(size: usize, segments: usize) -> String {
        let mut text = String::from(
            r#"<AXFRoot><MAObject mdclass="PROGRAM"><GUID>e-1</GUID><StratumEx name="SUBTITLES"><Group>"#,
        );
        for i in 0..segments {
            text.push_str(&format!(
                r#"<Segment contentid="c-1" begin="{i}" end="{}" />"#,
                i + 1
            ));
        }
        text.push_str(&format!(
            r#"</Group></StratumEx></MAObject><MAObject mdclass="SUBTITLE_CUE"><GUID>c-1</GUID><Meta name="T">{}</Meta></MAObject></AXFRoot>"#,
            "w".repeat(size)
        ));
        text
    }

    #[test]
    fn segments_pointing_at_one_large_object_are_refused_at_the_budget() {
        const MB: usize = 1 << 20;
        // A caption of a megabyte, held once as parsed and once a segment.
        let text = repeated(MB, 3);
        let mut budget = Budget::unbounded();
        read_into(&text, &mut budget).unwrap();
        assert!(budget.spent() > 4 * MB, "{}", budget.spent());
        assert!(budget.spent() < 5 * MB, "{}", budget.spent());
        // A thousand segments: a gigabyte, refused at the limit.
        let started = std::time::Instant::now();
        assert_eq!(
            read_within(&repeated(MB, 1_000), &mut Budget::of_bytes(64 * MB)),
            Err(crate::tests::too_large(64 * MB))
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(
            crate::tests::limited(256 << 20, || crate::read(repeated(MB, 1_000).as_bytes())),
            Err(crate::tests::too_large(256 << 20))
        );
    }

    #[test]
    fn a_tracked_object_is_the_asset_over_one_more_described() {
        // The clip is about three attributes, the episode about one: the
        // episode holds the track, and is the asset all the same.
        let text = r#"<AXFRoot>
            <MAObject mdclass="CLIP"><GUID>k-1</GUID></MAObject>
            <MAObject mdclass="PROGRAM"><GUID>e-1</GUID>
              <StratumEx name="SUBTITLES"><Group>
                <Segment contentid="c-1" begin="0" end="10" />
              </Group></StratumEx></MAObject>
            <MAObject mdclass="SUBTITLE_CUE"><GUID>c-1</GUID><Meta name="T">x</Meta></MAObject>
            <MVAttribute type="A" objectid="k-1"><Meta name="N">1</Meta></MVAttribute>
            <MVAttribute type="A" objectid="k-1"><Meta name="N">2</Meta></MVAttribute>
            <MVAttribute type="A" objectid="k-1"><Meta name="N">3</Meta></MVAttribute>
            <MVAttribute type="A" objectid="e-1"><Meta name="N">4</Meta></MVAttribute>
            </AXFRoot>"#;
        assert_eq!(read(text.as_bytes()).unwrap().root, "PROGRAM");
    }

    /// An asset with `n` multi-valued attributes about it and `n` caption
    /// objects, each with one attribute of its own.
    fn described(n: usize) -> String {
        let mut text = String::from(
            r#"<AXFRoot><MAObject mdclass="PROGRAM"><GUID>e-1</GUID><StratumEx name="SUBTITLES"><Group>"#,
        );
        for i in 0..n {
            text.push_str(&format!(
                r#"<Segment contentid="c-{i}" begin="{i}" end="{}" />"#,
                i + 1
            ));
        }
        text.push_str("</Group></StratumEx></MAObject>");
        for i in 0..n {
            text.push_str(&format!(
                r#"<MAObject mdclass="SUBTITLE_CUE"><GUID>c-{i}</GUID><Meta name="T">w{i}</Meta></MAObject>"#
            ));
        }
        for i in 0..n {
            text.push_str(&format!(
                r#"<MVAttribute type="ROLES" index="{i}" objectid="e-1"><Meta name="N">{i}</Meta></MVAttribute>
                   <MVAttribute type="NOTES" index="0" objectid="c-{i}"><Meta name="N">{i}</Meta></MVAttribute>"#
            ));
        }
        text.push_str("</AXFRoot>");
        text
    }

    #[test]
    fn an_asset_reads_in_time_in_proportion_to_its_attributes() {
        let timed = |text: &str| {
            (0..3)
                .map(|_| {
                    let started = std::time::Instant::now();
                    std::hint::black_box(read(text.as_bytes()).unwrap());
                    started.elapsed()
                })
                .min()
                .unwrap()
                .as_secs_f64()
        };
        let (small, large) = (described(5_000), described(20_000));
        let r = read(large.as_bytes()).unwrap();
        assert_eq!(r.fields.len(), 1 + 20_000);
        assert_eq!(r.tracks[0].segments[19_999].fields.len(), 2);
        // Four times the attributes: about four times the time when each
        // object's are looked up, sixteen when they are searched for.
        let ratio = timed(&large) / timed(&small).max(1e-6);
        assert!(ratio < 10.0, "x4 attributes took x{ratio:.1}");
    }

    // An object's attributes are looked through once for the one wanted:
    // 300,000 of them before its class (3.3 MB) read in seconds, and not
    // in the minutes it takes comparing each name with every one before
    // it.
    #[test]
    fn an_object_of_many_attributes_is_read_in_time() {
        let attributes: Vec<String> = (0..300_000).map(|i| format!("a{i}=\"1\"")).collect();
        let text = format!(
            "<AXFRoot><MAObject {} mdclass=\"PROGRAM\"><GUID>a</GUID>\
             <Meta name=\"MAINTITLE\">T</Meta></MAObject></AXFRoot>",
            attributes.join(" ")
        );
        assert!(text.len() > 3_000_000);
        let r = crate::tests::read_in(text, 30).unwrap();
        assert_eq!(r.first("MAINTITLE"), Some("T"));
    }

    #[test]
    fn a_file_with_no_object_or_not_well_formed_is_an_error() {
        assert!(matches!(
            read(b"<AXFRoot></AXFRoot>"),
            Err(RecordError::NotARecord(_))
        ));
        assert!(matches!(
            read(b"<AXFRoot><MAObject mdclass=\"X\"><GUID>1</Meta></MAObject></AXFRoot>"),
            Err(RecordError::Malformed(_))
        ));
    }

    /// Every block reading takes, quick-xml's own and the tables numbering
    /// takes among them, is charged before it is made: at whatever limit,
    /// refused or not, the blocks counted never pass it.
    #[test]
    fn the_reader_s_blocks_are_charged_before_they_are_made() {
        let peak = |text: &str, limit: usize| {
            let mut budget = Budget::of_bytes(limit);
            crate::counting::peak_of(|| read_into(text, &mut budget).is_ok())
        };
        let export = |attributes: String| {
            format!(
                r#"<AXFRoot><MAObject mdclass="PROGRAM"><GUID>a</GUID><Meta name="MAINTITLE">T</Meta></MAObject>{attributes}</AXFRoot>"#
            )
        };
        let names: String = (0..300)
            .map(|i| {
                format!(
                    r#"<MVAttribute type="T{i}" objectid="a"><Meta name="N">v</Meta></MVAttribute>"#
                )
            })
            .collect();
        let numbered: String = (0..300)
            .map(|i| format!(r#"<MVAttribute type="T" index="{}" objectid="a"><Meta name="N">v{i}</Meta></MVAttribute>"#, i % 7))
            .collect();
        // Numbers long enough that their strings are charged what they
        // take, and the tables of them nothing besides.
        let long: String = (0..300)
            .map(|i| {
                format!(
                    r#"<MVAttribute type="T" index="{i:030}" objectid="a"><Meta name="N">v</Meta></MVAttribute>"#
                )
            })
            .collect();
        // An element of a name of 5 kB, which quick-xml keeps while it is
        // open: its list of names grows that much before it hands it over.
        let name = "n".repeat(5_000);
        let shapes = [
            PROGRAM.replace("utf-16", "utf-8"),
            format!(
                r#"<AXFRoot><MAObject mdclass="PROGRAM"><GUID>a</GUID><{name}>t</{name}></MAObject></AXFRoot>"#
            ),
            export(names),
            export(numbered),
            export(long),
        ];
        for text in &shapes {
            // The least limit it is read within.
            let (mut low, mut least) = (0, 1 << 24);
            while least - low > 8 {
                let mid = low + (least - low) / 2;
                if peak(text, mid).0 {
                    least = mid;
                } else {
                    low = mid;
                }
            }
            for limit in (least / 4..least + 512).step_by((least / 1024).max(8)) {
                let (_, held) = peak(text, limit);
                assert!(held <= limit, "{held} past {limit} for {}", &text[..60]);
            }
        }
    }

    /// Numbering charges its tables as they grow and gives them back once
    /// it is done: what is left charged is the warnings it says, its
    /// numbers having been charged before it by `fields_of`.
    #[test]
    fn numbering_gives_back_the_tables_it_was_charged() {
        let attributes: String = (0..300)
            .map(|i| {
                format!(
                    r#"<MVAttribute type="T{}" index="{}" objectid="a"><Meta name="N">v</Meta></MVAttribute>"#,
                    i % 3,
                    i % 7
                )
            })
            .collect();
        let text = format!(
            r#"<AXFRoot><MAObject mdclass="PROGRAM"><GUID>a</GUID></MAObject>{attributes}</AXFRoot>"#
        );
        let mut budget = Budget::unbounded();
        let (objects, attributes) = parse(&text, &mut budget).unwrap();
        let about = About::new(&attributes, &mut budget).unwrap();
        let held = about.of(&objects[0], true);
        let mut warnings = Vec::new();
        let mut read = Assembly {
            about: &about,
            budget: &mut budget,
            warnings: &mut warnings,
            said: HashMap::new(),
        };
        let before = read.budget.spent();
        let numbered = read.numbered(&objects[0], &held).unwrap();
        assert_eq!(numbered.len(), 300);
        // The warnings said, and the table they are said by, are kept.
        let said = crate::record::hash_table::<(u64, Vec<usize>)>(read.said.capacity())
            + read.said.len() * heap(4 * size_of::<usize>())
            + heap(read.warnings.capacity() * size_of::<String>())
            + read
                .warnings
                .iter()
                .map(|w| heap(w.capacity()))
                .sum::<usize>();
        assert!(!read.warnings.is_empty());
        assert_eq!(read.budget.spent(), before + said);
    }

    /// The two lookups are charged the blocks they hold.
    #[test]
    fn the_lookups_are_charged_the_blocks_they_hold() {
        let objects: String = (0..50)
            .map(|i| format!(r#"<MAObject mdclass="CUE"><GUID>c{i}</GUID></MAObject>"#))
            .collect();
        let attributes: String = (0..300)
            .map(|i| {
                format!(
                    r#"<MVAttribute type="T" objectid="c{}"><Meta name="N">v</Meta></MVAttribute>"#,
                    i % 70
                )
            })
            .collect();
        let text = format!("<AXFRoot>{objects}{attributes}</AXFRoot>");
        let mut budget = Budget::unbounded();
        let (objects, attributes) = parse(&text, &mut budget).unwrap();
        let (spent, held) = (budget.spent(), crate::counting::held());
        let guids = by_guid(&objects, &mut budget).unwrap();
        assert_eq!(budget.spent() - spent, crate::counting::held() - held);
        let (spent, held) = (budget.spent(), crate::counting::held());
        let about = About::new(&attributes, &mut budget).unwrap();
        assert_eq!(budget.spent() - spent, crate::counting::held() - held);
        assert_eq!((guids.len(), about.by_object.len()), (50, 70));
    }
}
