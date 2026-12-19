//! A record as a small workbook: the view a mapping is written against.
//!
//! A record has the parts a workbook has. Its single-valued fields are one
//! row of one table. A repeating group (an asset's contributors, each with
//! a name, a function and an identifier) is a table of its own, one row per
//! occurrence, each row joined to the row it occurs in. A track is a table
//! of segments, each row with its timing. A mapping written for tables then
//! applies to records with no notion of XML, JSON or AXF.
//!
//! Which fields form a group is read off the paths:
//!
//! - AXF: every multi-valued attribute (`MVAttribute`) is a group, named by
//!   its type (`AUTHORS`), even when the asset holds one value of it.
//! - JSON: an array of objects is a group, named by its key (`authors`). An
//!   array of plain values is one field holding several values.
//! - XML: an element that repeats under its parent and holds fields of its
//!   own (child elements or attributes) is a group, named by its path below
//!   the root (`authors/author`). An element repeating with text alone is
//!   one field holding several values.
//!
//! In XML a group is only seen where it repeats, and an asset may hold one
//! contributor or none. One record does not show every group of its kind:
//! [`groups`] says what this record shows, and [`tables`] takes the union a
//! consumer gathered over several records of the kind, so every record of
//! a kind yields the same tables.

use crate::axf;
use crate::record::{hash_table, heap, Blocks, Budget, Field, Record, Syntax};
use crate::RecordError;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::mem::size_of;

/// What a table of a record is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableKind {
    /// The record's single-valued fields: one row.
    Root,
    /// A repeating group: one row per occurrence, inside a row of `parent`,
    /// the name of the enclosing group's table or of the root table.
    Group { parent: String },
    /// A track of a recording: one row per segment, with its timing.
    Track,
}

/// One row of a record table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordRow {
    /// The row's 0-based place among the rows of its table inside the same
    /// parent row: the occurrence's place in its record or its enclosing
    /// group, the segment's place in its track. The root row is 0.
    pub position: usize,
    /// The index of the parent row in the parent table's `rows`: the root
    /// row (0) for a top-level group or a track, the enclosing occurrence
    /// for a nested group. `None` for the root row.
    pub parent: Option<usize>,
    /// Column name to values, in the source's order. A field that repeats
    /// inside the row (an XML element repeated with text alone, a JSON
    /// array of plain values) has several.
    pub cells: BTreeMap<String, Vec<String>>,
    /// For a track's rows: the segment's start, in milliseconds.
    pub start_ms: Option<u64>,
    /// For a track's rows: the segment's end, in milliseconds.
    pub end_ms: Option<u64>,
}

/// A table of a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordTable {
    /// The record's root (`"record"` for JSON, which names none), the
    /// group's name, or `Stratum:` and the track's name.
    pub name: String,
    pub kind: TableKind,
    /// The columns this record fills, in the order they first appear. A
    /// column is named by the full field name ([`Field::name`]), the group
    /// included: `AUTHORS/NAME`, `authors/author/name`.
    pub columns: Vec<String>,
    pub rows: Vec<RecordRow>,
}

/// The repeating groups this record shows, by the names their tables take.
///
/// With no memory limit: [`groups_within`] past any limit. A group's name
/// is the part of a field's name down to it, so a field under many nested
/// groups yields as many names, each holding the one before it: a record
/// of long keys nested deep has groups that take far more memory than it
/// does. For a record from outside, [`groups_within`].
pub fn groups(record: &Record) -> BTreeSet<String> {
    groups_within(record, &mut Budget::unbounded()).expect("no budget is spent past usize::MAX")
}

/// The repeating groups this record shows ([`groups`]), spending `budget`
/// on them: the document's budget the record was read with
/// ([`crate::read_within`]), which holds it already.
///
/// What is spent is the set of groups as [`groups_footprint`] estimates it,
/// a name at a time, and the steps a field's path is told in while it is
/// read, given back as each field is done. The record is not spent again:
/// it is the budget's already when read with it, and a caller holding one
/// read with another budget spends it first
/// (`budget.spend_blocks(record_footprint(&record))`). Groups that would
/// pass the budget are refused with [`RecordError::TooLarge`] as soon as
/// they do, the budget left as it was. Made, the set stays spent, at
/// [`groups_footprint`]; the tables made after it ([`tables_within`]) are
/// spent on top of it. The estimate is the allocator's blocks (glibc's or
/// musl's, the larger), not a measure.
pub fn groups_within(
    record: &Record,
    budget: &mut Budget,
) -> Result<BTreeSet<String>, RecordError> {
    crate::record::attempt_kept(
        budget,
        |budget| groups_into(record, budget),
        |g| groups_footprint(g),
    )
}

fn groups_into(record: &Record, budget: &mut Budget) -> Result<BTreeSet<String>, RecordError> {
    let mut out = BTreeSet::new();
    for f in &record.fields {
        let steps = steps_within(record.syntax, f, budget)?;
        // A group holds fields: an indexed step with nothing under it is a
        // value repeated, not a group.
        for step in steps.iter().take(steps.len().saturating_sub(1)) {
            let group = &f.name[..step.name_end];
            if step.index.is_some() && !out.contains(group) {
                // What `groups_footprint` charges the set: its first node,
                // then each name.
                if out.is_empty() {
                    budget.charge(heap(SET_NODE))?;
                }
                budget.charge(group_footprint(group))?;
                out.insert(group.to_string());
            }
        }
        budget.release(steps_block(&steps));
    }
    Ok(out)
}

/// The groups of `record`'s kind: those this record shows
/// ([`groups_within`]) and `known`, those a consumer gathered over the
/// kind's records, as [`tables`] takes their union. Spent on `budget` as
/// [`groups_within`] spends, each name of `known` the record does not show
/// at what [`groups_footprint`] counts for it, before it is copied in: what
/// stays spent is the set's footprint.
pub(crate) fn groups_known_within(
    record: &Record,
    known: &[String],
    budget: &mut Budget,
) -> Result<BTreeSet<String>, RecordError> {
    crate::record::attempt(budget, |budget| {
        let mut out = groups_within(record, budget)?;
        for g in known {
            if !out.contains(g) {
                if out.is_empty() {
                    budget.charge(heap(SET_NODE))?;
                }
                budget.charge(group_footprint(g))?;
                out.insert(g.clone());
            }
        }
        Ok(out)
    })
}

/// What a set of groups holds in memory, by the estimate [`groups_within`]
/// spends while it fills one: the set's first node, then each name and its
/// slot, at three times its size for the nodes' free slots and the inner
/// nodes above them. Each name is counted as given: give each once.
///
/// For a caller that holds sets of groups beside the budget the steps
/// spend (the groups of several records, before their union is taken), or
/// that adds names to a set before its tables are made: what it spends for
/// them ([`Budget::spend_blocks`]), and gives back once they are dropped.
pub fn groups_footprint<'a>(groups: impl IntoIterator<Item = &'a String>) -> usize {
    let names: usize = groups.into_iter().map(|g| group_footprint(g)).sum();
    if names == 0 {
        0
    } else {
        heap(SET_NODE) + names
    }
}

/// What a `BTreeSet<String>` allocates for its first entry: a leaf node,
/// its header and room for eleven names.
const SET_NODE: usize = 16 + 11 * size_of::<String>();

/// What one name holds in a set of groups ([`groups_footprint`]).
fn group_footprint(name: &str) -> usize {
    heap(name.len()) + 3 * size_of::<String>()
}

/// The record as tables: the root table, a table for each of `groups` (the
/// union of the groups known for the record's kind; empty when this record
/// holds no occurrence), and a table for each track.
///
/// Every field of the record is in exactly one cell: in the row of the
/// innermost group it is inside, or in the root row.
///
/// Every table has its own name. A group is named by its field name, which
/// is what `groups` holds, and the root and the tracks yield to it: see
/// [`root_table`]. A track named like another table takes `~2`, `~3`.
///
/// The work is linear in the size of the record: its fields' paths, names
/// and values, and its segments.
///
/// With no memory limit: [`tables_within`] past any limit.
pub fn tables(record: &Record, groups: &BTreeSet<String>) -> Vec<RecordTable> {
    build(record, groups, &mut Budget::unbounded()).expect("no budget is spent past usize::MAX")
}

/// The record as tables ([`tables`]), spending `budget` on them: the
/// document's budget the record was read with and its groups made with
/// ([`crate::read_within`], [`groups_within`]), which holds both already.
///
/// What is spent is what the tables keep: every row, every cell with its
/// column's name and its value, every column, and the lookups that place a
/// field in its row, each block as the allocator takes it, before it is
/// allocated, and each list or hash table grown into while the one it
/// leaves is still held. The record and `groups` are not spent again: a
/// caller holding either beside another budget, or names it added to the
/// set, spends them first ([`record_footprint`](crate::record_footprint),
/// [`groups_footprint`]). Like the reader's, the estimate is not a measure,
/// and tables that would pass the budget are refused with
/// [`RecordError::TooLarge`] as soon as they do, the budget left as it was.
/// `read_within`, `groups_within` then `tables_within` on one budget is the
/// whole of what the caller has to spend.
pub fn tables_within(
    record: &Record,
    groups: &BTreeSet<String>,
    budget: &mut Budget,
) -> Result<Vec<RecordTable>, RecordError> {
    crate::record::attempt(budget, |budget| build(record, groups, budget))
}

/// The tables of `record` ([`tables_within`]), charging `budget` for what
/// they take, the record and the set of groups aside.
fn build(
    record: &Record,
    groups: &BTreeSet<String>,
    budget: &mut Budget,
) -> Result<Vec<RecordTable>, RecordError> {
    // The names taken: the root's (three times, itself, in `taken` and in
    // its table), each group's (in `taken`, its table and its parent's
    // name), and `taken` itself, made at once for the root, the groups and
    // the tracks.
    let root = root_table(record, groups);
    budget.charge(3 * heap(root.len()))?;
    for g in groups {
        budget.charge(3 * heap(g.len()))?;
    }
    let names = groups.len() + 1 + record.tracks.len();
    budget.charge(hash_table::<String>(names))?;
    let mut taken: HashSet<String> = HashSet::with_capacity(names);
    taken.extend(groups.iter().cloned());
    taken.insert(root.clone());
    // A group's parent is the longest other group its name is under: one
    // lookup for each `/` in its name.
    let parent_of = |g: &str| -> String {
        g.rmatch_indices('/')
            .map(|(at, _)| &g[..at])
            .find(|h| groups.contains(*h))
            .map_or_else(|| root.clone(), str::to_string)
    };

    // The root's table and each group's, in a list made at once for them
    // (a track grows it); each table's set of columns, empty until its
    // first column; `table_of`, made at once for the groups.
    let n = groups.len() + 1;
    budget.charge(
        heap(n * size_of::<RecordTable>())
            + heap(n * size_of::<HashSet<String>>())
            + hash_table::<(&str, usize)>(groups.len()),
    )?;
    let mut out = Vec::with_capacity(n);
    out.push(table(root.clone(), TableKind::Root));
    budget.push(&mut out[0].rows, row(0, None), &[])?;
    let mut table_of: HashMap<&str, usize> = HashMap::with_capacity(groups.len());
    // Lexical order puts a group before the groups inside it.
    for g in groups {
        table_of.insert(g.as_str(), out.len());
        out.push(table(
            g.clone(),
            TableKind::Group {
                parent: parent_of(g),
            },
        ));
    }
    let mut columns: Vec<HashSet<String>> = vec![HashSet::new(); out.len()];

    let mut placing = Placing::default();
    for f in &record.fields {
        // The field's steps, given back once the field is put.
        let steps = steps_within(record.syntax, f, budget)?;
        let (table, row_at) =
            placing.place(f, &steps, &table_of, budget, |budget, group, at| {
                let rows = &mut out[group].rows;
                budget.push(rows, row(at.position, Some(at.parent)), &[])?;
                Ok(rows.len() - 1)
            })?;
        put(&mut out[table], &mut columns[table], row_at, f, budget)?;
        budget.release(steps_block(&steps));
    }

    // The last `~N` given to a track's path: the next of that path starts
    // past it, so a thousand tracks of one name are a thousand lookups,
    // not half a million.
    budget.charge(hash_table::<(&str, usize)>(record.tracks.len()))?;
    let mut suffix: HashMap<&str, usize> = HashMap::with_capacity(record.tracks.len());
    for track in &record.tracks {
        // Its name in `taken` and in its table, `~` and a number at most
        // more than its path; `taken` and `suffix` were made with room
        // for it.
        let most = heap(track.path.len() + 21);
        budget.charge(2 * most)?;
        let mut name = track.path.clone();
        let n = suffix.entry(track.path.as_str()).or_insert(1);
        if *n > 1 || taken.contains(&name) {
            loop {
                *n += 1;
                name = format!("{}~{n}", track.path);
                if !taken.contains(&name) {
                    break;
                }
            }
        }
        taken.insert(name.clone());
        let mut t = table(name, TableKind::Track);
        let mut columns = HashSet::new();
        for (position, s) in track.segments.iter().enumerate() {
            let segment = RecordRow {
                start_ms: Some(s.start_ms),
                end_ms: Some(s.end_ms),
                ..row(position, Some(0))
            };
            budget.push(&mut t.rows, segment, &[])?;
            for f in &s.fields {
                put(&mut t, &mut columns, position, f, budget)?;
            }
        }
        // Its name was charged with it.
        budget.push(&mut out, t, &[])?;
    }
    Ok(out)
}

/// A row of a group's table about to be made: its place among the rows of
/// its table inside its parent row ([`RecordRow::position`]), and that
/// parent row's index in its own table ([`RecordRow::parent`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowAt {
    pub(crate) position: usize,
    pub(crate) parent: usize,
}

/// The occurrences of a record's groups met so far, as its fields are
/// placed one after another, in the record's order: what [`build`] puts
/// every field in its row by, and what the document reader states a
/// field's occurrence by ([`occurrences_within`]), so that the two number
/// every occurrence alike.
#[derive(Default)]
struct Placing {
    /// An occurrence to its row: by its table, the row it occurs in, and
    /// the indices of the steps from that row's group to it. The steps'
    /// names are the group's name, so the indices are all that tell two
    /// occurrences in one row apart: a key the size of a few numbers, not
    /// of the path.
    occurrences: HashMap<(usize, usize, String), usize>,
    /// How many rows a table holds inside a parent row: the next position.
    held: HashMap<(usize, usize), usize>,
}

impl Placing {
    /// The table and the row `field` sits in: the root's (0, 0), or the
    /// row of the innermost group of `table_of` it is inside, made by
    /// `new_row` the first time a field of the occurrence is placed.
    /// `steps` are the field's ([`steps_within`]), and `table_of` gives
    /// each group its table, the root's being 0. `new_row` adds a row to a
    /// table and returns its index there, charging `budget` for it; what
    /// the lookups keep is charged here, before it is allocated, a key
    /// found again given back.
    fn place(
        &mut self,
        field: &Field,
        steps: &[Step<'_>],
        table_of: &HashMap<&str, usize>,
        budget: &mut Budget,
        mut new_row: impl FnMut(&mut Budget, usize, RowAt) -> Result<usize, RecordError>,
    ) -> Result<(usize, usize), RecordError> {
        // Where the field sits: the root row, then each group it is inside.
        let (mut table, mut row_at) = (0, 0);
        // The first step since the last group reached.
        let mut since = 0;
        for (at, step) in steps.iter().enumerate() {
            let Some(&group) = table_of.get(&field.name[..step.name_end]) else {
                continue;
            };
            let key = (group, row_at, occurrence(&steps[since..=at], budget)?);
            since = at + 1;
            row_at = match self.occurrences.get(&key) {
                Some(&at) => {
                    budget.release(heap(key.2.capacity()));
                    at
                }
                None => {
                    // The row, as its table's list grows, and the entries
                    // that find it again, their key's indices charged as
                    // they were told. A table grown leaves its old block,
                    // given back once the entry is in.
                    let mut left = budget.insert::<((usize, usize, String), usize)>(
                        self.occurrences.len(),
                        self.occurrences.capacity(),
                        &[],
                    )?;
                    if !self.held.contains_key(&(group, row_at)) {
                        left += budget.insert::<((usize, usize), usize)>(
                            self.held.len(),
                            self.held.capacity(),
                            &[],
                        )?;
                    }
                    let next = self.held.entry((group, row_at)).or_default();
                    let made = new_row(
                        budget,
                        group,
                        RowAt {
                            position: *next,
                            parent: row_at,
                        },
                    )?;
                    *next += 1;
                    self.occurrences.insert(key, made);
                    budget.release(left);
                    made
                }
            };
            table = group;
        }
        Ok((table, row_at))
    }
}

/// Where each field of a record sits among the occurrences of its groups,
/// as [`tables`] places it, without the tables: for the document reader,
/// which states the occurrence of each element's field and copies no
/// value. Made by [`occurrences_within`].
pub(crate) struct Occurrences<'g> {
    /// Each table's group, by its index: the root's (0) is empty.
    names: Vec<&'g str>,
    /// Each table's parent table: the root's for a top-level group.
    parents: Vec<usize>,
    /// Each table's rows, as [`tables`] makes them: the root's is none.
    rows: Vec<Vec<RowAt>>,
    /// Each field's table and row, in the record's order.
    fields: Vec<(usize, usize)>,
}

impl<'g> Occurrences<'g> {
    /// The group field `index` of the record is in, the innermost, and the
    /// length of its occurrence's place ([`Occurrences::position`]), or
    /// nothing for a field outside every group.
    pub(crate) fn of(&self, index: usize) -> Option<(&'g str, usize)> {
        let (table, row) = *self.fields.get(index)?;
        if table == 0 {
            return None;
        }
        let (mut len, mut at) = (0, Some((table, row)));
        while let Some((table, row)) = at {
            len += usize::from(len > 0) + digits(self.rows[table][row].position + 1);
            at = self.up(table, row);
        }
        Some((self.names[table], len))
    }

    /// The place of field `index`'s occurrence ([`Occurrences::of`]): each
    /// occurrence's place among the rows of its table inside its parent
    /// row, counted from 1, outermost first, joined by `.`. `len` is its
    /// length, as `of` gives it: the string is that long, allocated once.
    pub(crate) fn position(&self, index: usize, len: usize) -> String {
        let (table, row) = self.fields[index];
        // Written from its end: the innermost place is known first.
        let mut out = vec![b'.'; len];
        let (mut end, mut at) = (len, Some((table, row)));
        while let Some((table, row)) = at {
            let mut n = self.rows[table][row].position + 1;
            loop {
                end -= 1;
                out[end] = b'0' + (n % 10) as u8;
                n /= 10;
                if n == 0 {
                    break;
                }
            }
            // The `.` before it, when there is one, is in place.
            end = end.saturating_sub(1);
            at = self.up(table, row);
        }
        String::from_utf8(out).expect("digits and dots")
    }

    /// The row a group's row is inside, when it is a group's and not the
    /// root's.
    fn up(&self, table: usize, row: usize) -> Option<(usize, usize)> {
        let parent = self.parents[table];
        (parent != 0).then(|| (parent, self.rows[table][row].parent))
    }

    /// What it holds: its lists at their capacities, what
    /// [`occurrences_within`] leaves spent for it.
    pub(crate) fn footprint(&self) -> usize {
        heap(self.names.capacity() * size_of::<&str>())
            + heap(self.parents.capacity() * size_of::<usize>())
            + heap(self.rows.capacity() * size_of::<Vec<RowAt>>())
            + self
                .rows
                .iter()
                .map(|r| heap(r.capacity() * size_of::<RowAt>()))
                .sum::<usize>()
            + heap(self.fields.capacity() * size_of::<(usize, usize)>())
    }
}

/// How many decimal digits `n` is written in.
fn digits(mut n: usize) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

/// Where each field of `record` sits among the occurrences of `groups`
/// ([`Occurrences`]), placed as [`tables`] places it, so a field's
/// occurrence is the row the tables put it in. Spent on `budget`, which
/// holds the record and `groups`, as [`tables_within`] spends: each list
/// before it is allocated, each field's steps given back once it is
/// placed, and the lookups that place a field given back once every field
/// is: what stays spent is what the result holds. The work is linear in
/// the record's fields' paths and names.
pub(crate) fn occurrences_within<'g>(
    record: &Record,
    groups: &'g BTreeSet<String>,
    budget: &mut Budget,
) -> Result<Occurrences<'g>, RecordError> {
    crate::record::attempt_kept(
        budget,
        |budget| {
            // The tables: the root's, then each group's, in lexical order,
            // which puts a group before the groups inside it, as `build`
            // numbers them.
            let n = groups.len() + 1;
            budget.charge(
                hash_table::<(&str, usize)>(groups.len())
                    + heap(n * size_of::<&str>())
                    + heap(n * size_of::<usize>())
                    + heap(n * size_of::<Vec<RowAt>>())
                    + heap(record.fields.len() * size_of::<(usize, usize)>()),
            )?;
            let mut table_of: HashMap<&str, usize> = HashMap::with_capacity(groups.len());
            let mut names: Vec<&str> = Vec::with_capacity(n);
            names.push("");
            for g in groups {
                table_of.insert(g.as_str(), names.len());
                names.push(g.as_str());
            }
            // A group's parent is the longest other group its name is
            // under, as [`build`] finds it: one lookup for each `/`.
            let mut parents: Vec<usize> = Vec::with_capacity(n);
            parents.push(0);
            parents.extend(groups.iter().map(|g| {
                g.rmatch_indices('/')
                    .find_map(|(at, _)| table_of.get(&g[..at]).copied())
                    .unwrap_or(0)
            }));
            let mut rows: Vec<Vec<RowAt>> = Vec::with_capacity(n);
            rows.resize_with(n, Vec::new);
            let mut fields = Vec::with_capacity(record.fields.len());
            let mut placing = Placing::default();
            for f in &record.fields {
                let steps = steps_within(record.syntax, f, budget)?;
                let placed = placing.place(f, &steps, &table_of, budget, |budget, group, at| {
                    budget.push(&mut rows[group], at, &[])?;
                    Ok(rows[group].len() - 1)
                })?;
                fields.push(placed);
                budget.release(steps_block(&steps));
            }
            Ok(Occurrences {
                names,
                parents,
                rows,
                fields,
            })
        },
        Occurrences::footprint,
    )
}

/// The name of a record's root table, read with `groups` (see [`tables`]).
///
/// The record's root, or `record` for JSON, which names none. A group can
/// be called that too, a JSON key `record` or an XML `<item>` repeating
/// inside an `<item>`, and a group's name is its field name, which a
/// mapping looks its cells up by: the root yields and takes `~2` (or `~3`,
/// and so on, the first that no group holds). The same `groups`, the union
/// over a kind, give every record of the kind the same root table.
pub fn root_table(record: &Record, groups: &BTreeSet<String>) -> String {
    let root = if record.root.is_empty() {
        "record"
    } else {
        record.root.as_str()
    };
    let mut name = root.to_string();
    let mut n = 1;
    while groups.contains(&name) {
        n += 1;
        name = format!("{root}~{n}");
    }
    name
}

fn table(name: String, kind: TableKind) -> RecordTable {
    RecordTable {
        name,
        kind,
        columns: Vec::new(),
        rows: Vec::new(),
    }
}

fn row(position: usize, parent: Option<usize>) -> RecordRow {
    RecordRow {
        position,
        parent,
        cells: BTreeMap::new(),
        start_ms: None,
        end_ms: None,
    }
}

/// What a `BTreeMap<String, Vec<String>>` allocates for its first entry:
/// a leaf node, its header and room for eleven keys and values.
const BTREE_NODE: usize = 16 + 11 * (size_of::<String>() + size_of::<Vec<String>>());

/// An inner node of the same map: a leaf and its twelve edges.
const BTREE_INNER: usize = BTREE_NODE + 12 * size_of::<usize>();

/// What a row's map takes for its `n`th cell (from 1), at most: its first
/// node for the first; for the twelfth, the first split's second leaf and
/// the inner node above both; past it, a leaf every five cells (a node
/// other than the root holds five at least) and an inner node every
/// fifteen.
fn cell_entry(n: usize) -> usize {
    match n {
        1 => heap(BTREE_NODE),
        2..=11 => 0,
        12 => heap(BTREE_NODE) + heap(BTREE_INNER),
        _ => heap(BTREE_NODE) / 5 + heap(BTREE_INNER) / 15,
    }
}

/// Put `field`'s value in its column of row `at`; `columns` is the set of
/// the table's columns. What it keeps is charged to `budget`: a new
/// column's two names, as the set and the list grow; a new cell's entry
/// in its row's map, its name and its list of values; the value, as the
/// cell's list grows.
fn put(
    table: &mut RecordTable,
    columns: &mut HashSet<String>,
    at: usize,
    field: &Field,
    budget: &mut Budget,
) -> Result<(), RecordError> {
    let name = field.name.capacity();
    if !columns.contains(&field.name) {
        let left = budget.insert::<String>(columns.len(), columns.capacity(), &[name])?;
        columns.insert(field.name.clone());
        budget.release(left);
        budget.push(&mut table.columns, field.name.clone(), &[name])?;
    }
    let cells = &mut table.rows[at].cells;
    match cells.get_mut(&field.name) {
        Some(values) => {
            let value = budget.copy(&field.value)?;
            budget.push(values, value, &[])?;
        }
        None => {
            // Its list of values, of four at first.
            budget
                .charge(cell_entry(cells.len() + 1) + heap(name) + heap(4 * size_of::<String>()))?;
            let mut values = Vec::with_capacity(4);
            values.push(budget.copy(&field.value)?);
            cells.insert(field.name.clone(), values);
        }
    }
    Ok(())
}

/// One step of a field's address: a part of its name, and which occurrence
/// of it the field is in when the source numbers it.
struct Step<'f> {
    /// Where this step's part of the name ends in `Field::name`: the name
    /// up to it is what a group at this step is called.
    name_end: usize,
    /// The step's index, as the path writes it: `3` of XML's `name[3]`;
    /// for JSON, the indices following the key, `0` or, for arrays in
    /// arrays, `0/1`.
    index: Option<&'f str>,
}

/// The steps of `field`'s path, each matched with the part of its name it
/// stands for, borrowed from the field: the list is the one block, charged
/// to `budget` before it is allocated and given back by the caller
/// ([`steps_block`]).
///
/// The path is what numbers occurrences, the name what a group is called;
/// the two are read side by side. A path that does not line up with its
/// name yields the steps that do, and the field lands in the last group
/// they reach.
fn steps_within<'f>(
    syntax: Syntax,
    field: &'f Field,
    budget: &mut Budget,
) -> Result<Vec<Step<'f>>, RecordError> {
    // A step a piece of the path at most.
    let pieces = field.path.bytes().filter(|&b| b == b'/').count() + 1;
    budget.charge(heap(pieces * size_of::<Step>()))?;
    let mut out = Steps {
        name: field.name.as_str(),
        at: 0,
        steps: Vec::with_capacity(pieces),
    };
    match syntax {
        // The leading empty piece and the root, which no name carries.
        Syntax::Xml => {
            for t in field.path.split('/').skip(2) {
                let (token, index) = indexed(t);
                if !out.place(token, index) {
                    break;
                }
            }
        }
        Syntax::Axf => {
            for t in field.path.split('/') {
                let t = t
                    .strip_prefix(axf::META)
                    .or_else(|| t.strip_prefix(axf::ATTRIBUTE))
                    .unwrap_or(t);
                let (token, index) = indexed(t);
                if !out.place(token, index) {
                    break;
                }
            }
        }
        // An array index is a step of the path and no part of the name:
        // the occurrence of the step before it. The reader says which steps
        // are indices; a key that is a number is a key. Arrays in arrays
        // number the occurrence with every index, `0/1`, the run of the
        // path that holds them.
        Syntax::Json => {
            let path = field.path.as_str();
            // The key read last, and where the run of its indices starts
            // and ends in the path.
            let mut key: Option<(&str, Option<(usize, usize)>)> = None;
            // Where the piece starts: past the leading `/`.
            let mut start = 1;
            for (at, t) in path.split('/').skip(1).enumerate() {
                let end = start + t.len();
                let is_index = u16::try_from(at).is_ok_and(|at| field.indices.contains(&at));
                match key.as_mut() {
                    Some((_, run)) if is_index => {
                        *run = Some(run.map_or((start, end), |(from, _)| (from, end)));
                    }
                    // A name writes a key as its path does (`a~1b`).
                    _ => {
                        if let Some((token, run)) = key.take() {
                            if !out.place(token, run.map(|(from, to)| &path[from..to])) {
                                break;
                            }
                        }
                        key = Some((t, None));
                    }
                }
                start = end + 1;
            }
            if let Some((token, run)) = key {
                out.place(token, run.map(|(from, to)| &path[from..to]));
            }
        }
    }
    Ok(out.steps)
}

/// The steps found so far, and where the name they match ends.
struct Steps<'f> {
    name: &'f str,
    at: usize,
    steps: Vec<Step<'f>>,
}

impl<'f> Steps<'f> {
    /// The next step, `token` of the path, when the name goes on with it:
    /// false, and nothing added, when it does not.
    fn place(&mut self, token: &str, index: Option<&'f str>) -> bool {
        let (name, at) = (self.name, self.at);
        let start = if at == 0 { 0 } else { at + 1 };
        let lines_up = name.get(start..).is_some_and(|rest| {
            rest.strip_prefix(token)
                .is_some_and(|after| after.is_empty() || after.starts_with('/'))
        }) && (at == 0 || name.as_bytes().get(at) == Some(&b'/'));
        if lines_up {
            self.at = start + token.len();
            self.steps.push(Step {
                name_end: self.at,
                index,
            });
        }
        lines_up
    }
}

/// What [`steps_within`] charged for `steps`, to give back once they are
/// done with.
fn steps_block(steps: &Vec<Step<'_>>) -> usize {
    heap(steps.capacity() * size_of::<Step>())
}

/// The key telling an occurrence of a group from the others in its parent
/// row: `/` and the index of each of `steps`, a JSON run's indices joined
/// by `,`, charged to `budget` at its length before it is allocated.
fn occurrence(steps: &[Step<'_>], budget: &mut Budget) -> Result<String, RecordError> {
    let len = steps.iter().map(|s| 1 + s.index.map_or(0, str::len)).sum();
    budget.charge(heap(len))?;
    let mut key = String::with_capacity(len);
    for s in steps {
        key.push('/');
        if let Some(index) = s.index {
            key.extend(index.chars().map(|c| if c == '/' { ',' } else { c }));
        }
    }
    Ok(key)
}

/// `name[3]` as `("name", Some("3"))`, anything else as itself.
fn indexed(token: &str) -> (&str, Option<&str>) {
    match token.strip_suffix(']').and_then(|t| t.rsplit_once('[')) {
        Some((name, index)) => (name, Some(index)),
        None => (token, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{Segment, Track};
    use crate::tests::holding;
    use crate::{counting, json, xml};

    fn cells(row: &RecordRow) -> Vec<(&str, Vec<&str>)> {
        row.cells
            .iter()
            .map(|(k, v)| (k.as_str(), v.iter().map(String::as_str).collect()))
            .collect()
    }

    fn table<'a>(tables: &'a [RecordTable], name: &str) -> &'a RecordTable {
        tables
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no table {name}"))
    }

    #[test]
    fn a_flat_record_is_one_table_of_one_row() {
        let r = xml::read("<record><id>7</id><title>T</title><tag>a</tag><tag>b</tag></record>")
            .unwrap();
        assert!(groups(&r).is_empty());
        let t = tables(&r, &groups(&r));
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "record");
        assert_eq!(t[0].kind, TableKind::Root);
        assert_eq!(t[0].columns, ["id", "title", "tag"]);
        assert_eq!(t[0].rows.len(), 1);
        assert_eq!((t[0].rows[0].position, t[0].rows[0].parent), (0, None));
        // A repeated value is one cell holding several.
        assert_eq!(
            cells(&t[0].rows[0]),
            [
                ("id", vec!["7"]),
                ("tag", vec!["a", "b"]),
                ("title", vec!["T"])
            ]
        );
    }

    const AUTHORS: &str = "<article><title>T</title><authors>\
        <author role=\"lead\"><name>Ada</name><mail>a@x</mail><mail>ada@y</mail></author>\
        <author><name>Bo</name></author></authors></article>";

    #[test]
    fn a_repeating_xml_element_with_fields_of_its_own_is_a_group() {
        let r = xml::read(AUTHORS).unwrap();
        assert_eq!(groups(&r), BTreeSet::from(["authors/author".to_string()]));
        let t = tables(&r, &groups(&r));
        assert_eq!(t[0].columns, ["title"]);
        let authors = table(&t, "authors/author");
        assert_eq!(
            authors.kind,
            TableKind::Group {
                parent: "article".into()
            }
        );
        assert_eq!(
            authors.columns,
            [
                "authors/author/@role",
                "authors/author/name",
                "authors/author/mail"
            ]
        );
        let rows: Vec<(usize, Option<usize>)> = authors
            .rows
            .iter()
            .map(|r| (r.position, r.parent))
            .collect();
        assert_eq!(rows, [(0, Some(0)), (1, Some(0))]);
        assert_eq!(
            cells(&authors.rows[0]),
            [
                ("authors/author/@role", vec!["lead"]),
                ("authors/author/mail", vec!["a@x", "ada@y"]),
                ("authors/author/name", vec!["Ada"]),
            ]
        );
        assert_eq!(
            cells(&authors.rows[1]),
            [("authors/author/name", vec!["Bo"])]
        );
    }

    #[test]
    fn a_group_known_for_the_kind_is_a_table_of_every_record() {
        let known = BTreeSet::from(["authors/author".to_string()]);
        // One author: not seen as a group here, read as one all the same.
        let one =
            xml::read("<article><authors><author><name>Ada</name></author></authors></article>")
                .unwrap();
        assert!(groups(&one).is_empty());
        let t = tables(&one, &known);
        assert!(t[0].columns.is_empty());
        let authors = table(&t, "authors/author");
        assert_eq!(authors.rows.len(), 1);
        assert_eq!(
            cells(&authors.rows[0]),
            [("authors/author/name", vec!["Ada"])]
        );
        // None: an empty table, so every record of the kind has the same
        // tables.
        let none = xml::read("<article><title>T</title></article>").unwrap();
        let t = tables(&none, &known);
        assert_eq!(t.len(), 2);
        assert!(table(&t, "authors/author").rows.is_empty());
    }

    #[test]
    fn a_json_array_of_objects_is_a_group_and_one_of_values_a_cell() {
        let r = json::read(
            r#"{"title": "T", "tags": ["a", "b"],
                "authors": [{"name": "Ada", "links": [{"url": "u1"}, {"url": "u2"}]},
                            {"name": "Bo"}]}"#,
        )
        .unwrap();
        assert_eq!(
            groups(&r),
            BTreeSet::from(["authors".to_string(), "authors/links".to_string()])
        );
        let t = tables(&r, &groups(&r));
        // JSON names no root.
        assert_eq!(t[0].name, "record");
        assert_eq!(
            cells(&t[0].rows[0]),
            [("tags", vec!["a", "b"]), ("title", vec!["T"])]
        );
        let authors = table(&t, "authors");
        assert_eq!(authors.rows.len(), 2);
        let links = table(&t, "authors/links");
        assert_eq!(
            links.kind,
            TableKind::Group {
                parent: "authors".into()
            }
        );
        // Both links are in the first author's row, numbered within it.
        let rows: Vec<(usize, Option<usize>)> =
            links.rows.iter().map(|r| (r.position, r.parent)).collect();
        assert_eq!(rows, [(0, Some(0)), (1, Some(0))]);
        assert_eq!(cells(&links.rows[1]), [("authors/links/url", vec!["u2"])]);
    }

    #[test]
    fn a_json_key_that_is_a_number_is_a_key() {
        let r = json::read(r#"{"years": {"2020": "a", "2021": "b"}}"#).unwrap();
        assert!(groups(&r).is_empty());
        let t = tables(&r, &groups(&r));
        assert_eq!(t[0].columns, ["years/2020", "years/2021"]);
    }

    #[test]
    fn an_asset_s_attributes_are_groups_and_its_tracks_tables_of_segments() {
        let asset = r#"<AXFRoot><MAObject mdclass="PROGRAM">
            <GUID>a-1</GUID>
            <Meta name="MAINTITLE">The bulletin</Meta>
            <StratumEx name="SUBTITLES"><Group>
              <Segment contentid="c-1" begin="0" end="1000" />
              <Segment contentid="c-2" begin="1000" end="2500" />
            </Group></StratumEx>
          </MAObject>
          <MAObject mdclass="SUBTITLE_CUE"><GUID>c-1</GUID><Meta name="TEXT">Good evening.</Meta></MAObject>
          <MAObject mdclass="SUBTITLE_CUE"><GUID>c-2</GUID><Meta name="TEXT">Here it is.</Meta></MAObject>
          <MVAttribute type="AUTHORS" index="0" objectid="a-1">
            <Meta name="NAME">Ada</Meta><Meta name="FUNCTION">7</Meta><Meta name="NOTE" />
          </MVAttribute>
          <MVAttribute type="AUTHORS" index="1" objectid="a-1">
            <Meta name="NAME">Bo</Meta>
          </MVAttribute>
          <MVAttribute type="TOPICS" index="0" objectid="a-1"><Meta name="TOPIC">4</Meta></MVAttribute>
          </AXFRoot>"#;
        let r = crate::read(asset.as_bytes()).unwrap();
        assert_eq!(
            groups(&r),
            BTreeSet::from(["AUTHORS".to_string(), "TOPICS".to_string()])
        );
        let t = tables(&r, &groups(&r));
        let names: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["PROGRAM", "AUTHORS", "TOPICS", "Stratum:SUBTITLES"]);
        assert_eq!(t[0].columns, ["GUID", "MAINTITLE"]);
        let contributors = table(&t, "AUTHORS");
        // An empty field is no value, and no column.
        assert_eq!(contributors.columns, ["AUTHORS/NAME", "AUTHORS/FUNCTION"]);
        assert_eq!(contributors.rows.len(), 2);
        assert_eq!(contributors.rows[1].position, 1);
        assert_eq!(cells(&contributors.rows[1]), [("AUTHORS/NAME", vec!["Bo"])]);
        let captions = table(&t, "Stratum:SUBTITLES");
        assert_eq!(captions.kind, TableKind::Track);
        assert_eq!(captions.columns, ["TEXT"]);
        let segments: Vec<(usize, Option<u64>, Option<u64>)> = captions
            .rows
            .iter()
            .map(|r| (r.position, r.start_ms, r.end_ms))
            .collect();
        assert_eq!(
            segments,
            [(0, Some(0), Some(1000)), (1, Some(1000), Some(2500))]
        );
        assert_eq!(cells(&captions.rows[1]), [("TEXT", vec!["Here it is."])]);
    }

    #[test]
    fn a_group_named_like_the_root_keeps_its_name_and_the_root_yields() {
        let r = json::read(r#"{"title": "T", "record": [{"a": 1}, {"a": 2}]}"#).unwrap();
        let g = groups(&r);
        assert_eq!(g, BTreeSet::from(["record".to_string()]));
        assert_eq!(root_table(&r, &g), "record~2");
        let t = tables(&r, &g);
        let names: Vec<(&str, &TableKind)> = t.iter().map(|t| (t.name.as_str(), &t.kind)).collect();
        assert_eq!(
            names,
            [
                ("record~2", &TableKind::Root),
                (
                    "record",
                    &TableKind::Group {
                        parent: "record~2".into()
                    }
                ),
            ]
        );
        assert_eq!(t[0].columns, ["title"]);
        assert_eq!(t[1].rows.len(), 2);
        // The first free name, whatever keys the record holds.
        let g = BTreeSet::from(["record".to_string(), "record~2".to_string()]);
        assert_eq!(root_table(&r, &g), "record~3");

        // XML: an element repeating inside an element of the same name.
        let r = xml::read("<item><item><a>1</a></item><item><a>2</a></item></item>").unwrap();
        let t = tables(&r, &groups(&r));
        let names: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["item~2", "item"]);
        // With no collision, the root is the record's.
        let r = xml::read(AUTHORS).unwrap();
        assert_eq!(root_table(&r, &groups(&r)), "article");
    }

    #[test]
    fn two_tracks_of_one_name_are_two_tables() {
        let segment = |start_ms| Segment {
            start_ms,
            end_ms: start_ms + 1,
            fields: Vec::new(),
        };
        let track = |start_ms| Track {
            name: "SUBTITLES".into(),
            path: "Stratum:SUBTITLES".into(),
            segments: vec![segment(start_ms)],
        };
        let r = Record {
            syntax: Syntax::Axf,
            root: "PROGRAM".into(),
            fields: Vec::new(),
            tracks: vec![track(0), track(5)],
            warnings: Vec::new(),
        };
        let names: Vec<String> = tables(&r, &BTreeSet::new())
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(
            names,
            ["PROGRAM", "Stratum:SUBTITLES", "Stratum:SUBTITLES~2"]
        );
    }

    /// The shortest time of three runs of `tables` on `record`.
    fn timed(record: &Record) -> std::time::Duration {
        let g = groups(record);
        (0..3)
            .map(|_| {
                let started = std::time::Instant::now();
                std::hint::black_box(tables(record, &g));
                started.elapsed()
            })
            .min()
            .unwrap()
    }

    #[test]
    fn tables_take_time_in_proportion_to_the_record() {
        // Many occurrences of one group, and many columns in one row: each
        // was quadratic.
        let items = |n: usize| {
            let mut xml = String::from("<r><list>");
            for i in 0..n {
                xml.push_str(&format!("<item><a>{i}</a><b>x</b></item>"));
            }
            xml.push_str("</list></r>");
            xml::read(&xml).unwrap()
        };
        let keys = |n: usize| {
            let members: Vec<String> = (0..n).map(|i| format!("\"k{i}\": {i}")).collect();
            json::read(&format!("{{{}}}", members.join(", "))).unwrap()
        };
        let (small, large) = (items(10_000), items(40_000));
        assert_eq!(tables(&large, &groups(&large))[1].rows.len(), 40_000);
        assert_eq!(
            tables(&large, &groups(&large))[1].rows[39_999].position,
            39_999
        );
        // Four times the record: about four times the time when linear,
        // sixteen when quadratic. Ten leaves room for a noisy machine.
        let ratio = |small: &Record, large: &Record| {
            timed(large).as_secs_f64() / timed(small).as_secs_f64().max(1e-6)
        };
        let r = ratio(&small, &large);
        assert!(r < 10.0, "occurrences: x4 records took x{r:.1}");
        let r = ratio(&keys(10_000), &keys(40_000));
        assert!(r < 10.0, "columns: x4 records took x{r:.1}");
        // Many tracks of one name: each took a search from `~2` up.
        let tracks = |n: usize| Record {
            syntax: Syntax::Axf,
            root: "PROGRAM".into(),
            fields: Vec::new(),
            tracks: (0..n)
                .map(|_| Track {
                    name: "SUBTITLES".into(),
                    path: "Stratum:SUBTITLES".into(),
                    segments: Vec::new(),
                })
                .collect(),
            warnings: Vec::new(),
        };
        let large = tracks(20_000);
        let t = tables(&large, &BTreeSet::new());
        assert_eq!(t[20_000].name, "Stratum:SUBTITLES~20000");
        let r = ratio(&tracks(5_000), &large);
        assert!(r < 10.0, "tracks: x4 records took x{r:.1}");
    }

    #[test]
    fn a_nested_group_numbers_its_rows_within_each_parent_row() {
        let r = json::read(
            r#"{"authors": [{"name": "Ada", "links": [{"url": "u1"}, {"url": "u2"}]},
                            {"name": "Bo", "links": [{"url": "u3"}]}]}"#,
        )
        .unwrap();
        let t = tables(&r, &groups(&r));
        let links = table(&t, "authors/links");
        let rows: Vec<(usize, Option<usize>, Vec<&str>)> = links
            .rows
            .iter()
            .map(|r| (r.position, r.parent, cells(r)[0].1.clone()))
            .collect();
        assert_eq!(
            rows,
            [
                (0, Some(0), vec!["u1"]),
                (1, Some(0), vec!["u2"]),
                // The first link of the second author.
                (0, Some(1), vec!["u3"]),
            ]
        );
    }

    #[test]
    fn arrays_in_arrays_keep_every_occurrence() {
        let r =
            json::read(r#"{"a": [[{"x": 1}, {"x": 2}], [{"x": 3}]], "m": [[1, 2], [3]]}"#).unwrap();
        assert_eq!(groups(&r), BTreeSet::from(["a".to_string()]));
        let t = tables(&r, &groups(&r));
        let a = table(&t, "a");
        let rows: Vec<(usize, Vec<&str>)> = a
            .rows
            .iter()
            .map(|r| (r.position, cells(r)[0].1.clone()))
            .collect();
        assert_eq!(rows, [(0, vec!["1"]), (1, vec!["2"]), (2, vec!["3"])]);
        // Plain values in arrays in arrays: one cell, every value.
        assert_eq!(cells(&t[0].rows[0]), [("m", vec!["1", "2", "3"])]);
    }

    #[test]
    fn a_key_that_is_a_number_in_an_array_item_is_a_key() {
        // `/items/0/0` is the key `0` of the first item here...
        let r = json::read(r#"{"items": [{"0": "a", "k": "b"}, {"0": "c"}]}"#).unwrap();
        assert_eq!(groups(&r), BTreeSet::from(["items".to_string()]));
        let t = tables(&r, &groups(&r));
        let items = table(&t, "items");
        assert_eq!(items.rows.len(), 2);
        assert_eq!(
            cells(&items.rows[0]),
            [("items/0", vec!["a"]), ("items/k", vec!["b"])]
        );
        assert_eq!(cells(&items.rows[1]), [("items/0", vec!["c"])]);
        // ...and the first value of the key `0` here: no group.
        let r = json::read(r#"{"items": {"0": ["a", "c"]}}"#).unwrap();
        assert!(groups(&r).is_empty());
        let t = tables(&r, &groups(&r));
        assert_eq!(cells(&t[0].rows[0]), [("items/0", vec!["a", "c"])]);
    }

    #[test]
    fn every_field_is_in_exactly_one_cell() {
        let r = xml::read(AUTHORS).unwrap();
        let t = tables(&r, &groups(&r));
        let held: usize = t
            .iter()
            .flat_map(|t| &t.rows)
            .flat_map(|r| r.cells.values())
            .map(Vec::len)
            .sum();
        assert_eq!(held, r.fields.len());
    }

    // The tables built from a record are spent on top of the record, on
    // the budget it was read with: a limit the record and its tables pass
    // is refused, and the tables within it are those `tables` builds.
    #[test]
    fn tables_are_built_within_a_memory_limit() {
        let items: String = (0..2_000)
            .map(|i| format!("<item><n>{i}</n><t>Item {i}</t></item>"))
            .collect();
        let record = crate::xml::read(&format!("<r>{items}</r>")).unwrap();
        let groups = groups(&record);
        let whole = tables(&record, &groups);
        assert_eq!(whole[1].rows.len(), 2_000);
        assert_eq!(
            tables_within(&record, &groups, &mut holding(&record, 16 << 20)).unwrap(),
            whole
        );
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        let limit = held.spent() + held.spent() / 4;
        assert_eq!(
            tables_within(&record, &groups, &mut holding(&record, limit)),
            Err(crate::tests::too_large(limit))
        );
    }

    /// A JSON record of `levels` keys of `len` bytes, each under an array:
    /// a group at each level but the last, each named by the ones above it.
    fn deep_keys(levels: usize, len: usize) -> Record {
        let mut text = String::new();
        for i in 0..levels {
            let key = char::from(b'A' + (i % 26) as u8).to_string().repeat(len);
            text.push_str(&format!("{{\"{key}\":["));
        }
        text.push('1');
        text.push_str(&"]}".repeat(levels));
        json::read(&text).unwrap()
    }

    // Groups nested deep take memory in the square of their depth: each
    // name holds the one above it. They are spent on top of the record,
    // and a limit they pass is refused.
    #[test]
    fn groups_are_found_within_a_memory_limit() {
        let record = deep_keys(30, 1_000);
        let all = groups(&record);
        assert_eq!(all.len(), 29);
        let names: usize = all.iter().map(|g| heap(g.len())).sum();
        // 1 + 2 + ... + 29 keys of 1000 bytes, and the `/` between them.
        assert!(names > 29 * 30 / 2 * 1_000, "{names}");
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        let limit = held.spent() + names;
        assert_eq!(
            groups_within(&record, &mut holding(&record, limit)),
            Err(crate::tests::too_large(limit))
        );
        assert_eq!(
            groups_within(&record, &mut holding(&record, limit + (16 << 10))).unwrap(),
            all
        );
    }

    /// The least limit `fits` holds at, searched up to 256 MiB.
    fn least(fits: impl Fn(usize) -> bool) -> usize {
        let (mut refused, mut built) = (0, 256 << 20);
        assert!(fits(built));
        while refused + 1 < built {
            let mid = refused + (built - refused) / 2;
            if fits(mid) {
                built = mid;
            } else {
                refused = mid;
            }
        }
        built
    }

    // The caller holds its set of groups while the tables are made: found
    // on the budget the record was read with, it stays spent there, and
    // the tables spend the three copies of its names they make on top of
    // it, so that `groups_within` then `tables_within` on one budget spend
    // all that is held.
    #[test]
    fn the_tables_charge_the_set_of_groups_they_are_given() {
        let record = deep_keys(30, 1_000);
        let groups = groups(&record);
        let names: usize = groups.iter().map(|g| heap(g.len())).sum();
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        let least = least(|max| {
            let mut budget = holding(&record, max);
            groups_within(&record, &mut budget)
                .and_then(|groups| tables_within(&record, &groups, &mut budget))
                .is_ok()
        });
        // The set, and the three copies: four times the names at least.
        assert!(least > held.spent() + 4 * names, "{least}");
        assert!(groups_footprint(&groups) > names);
        assert_eq!(groups_footprint(&BTreeSet::new()), 0);
    }

    // What `groups_within` spends for the set it finds is what
    // `groups_footprint` says of it, and stays spent while the tables are
    // made on top of it: the record, the set and the tables, exactly.
    #[test]
    fn the_tables_charge_the_set_of_groups_at_its_footprint() {
        // Thousands of short groups, where what the set holds besides the
        // names (each name's slot, the first node) counts most.
        let keys: Vec<String> = (0..3_000)
            .map(|i| format!("\"k{i}\":[{{\"a\":1}}]"))
            .collect();
        let record = json::read(&format!("{{{}}}", keys.join(","))).unwrap();
        let groups = groups(&record);
        assert_eq!(groups.len(), 3_000);
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        let built = least(|max| build(&record, &groups, &mut Budget::of_bytes(max)).is_ok());
        let least = least(|max| {
            let mut budget = holding(&record, max);
            groups_within(&record, &mut budget)
                .and_then(|groups| tables_within(&record, &groups, &mut budget))
                .is_ok()
        });
        assert_eq!(least, held.spent() + groups_footprint(&groups) + built);
    }

    /// What making tables allocates, counted in the estimate's blocks, against
    /// the least limit they are made in, the record and the set of groups
    /// aside: shapes where a table's first blocks (its list of rows, its
    /// list and set of columns) or a list or a set grown far are most of
    /// what the tables take.
    #[test]
    fn the_tables_blocks_are_charged_before_they_are_made() {
        let keys = |n: usize, value: &str| -> String {
            let keys: Vec<String> = (0..n).map(|i| format!("\"k{i}\":{value}")).collect();
            keys.join(",")
        };
        let own_keys = |n: usize| -> String {
            let keys: Vec<String> = (0..n).map(|i| format!("\"r7k{i}\":1")).collect();
            keys.join(",")
        };
        let mut asset = String::from(
            "<AXFRoot><MAObject mdclass=\"PROGRAM\"><GUID>a</GUID><Meta name=\"MAINTITLE\">T</Meta>",
        );
        for i in 0..2_000 {
            asset.push_str(&format!(
                "<StratumEx name=\"S{i}\"><Group><Segment contentid=\"c\" begin=\"{i}\" end=\"{}\"/></Group></StratumEx>",
                i + 1
            ));
        }
        asset.push_str(
            "</MAObject><MAObject mdclass=\"CUE\"><GUID>c</GUID><Meta name=\"TEXT\">x</Meta></MAObject></AXFRoot>",
        );
        for (shape, record) in [
            (
                "3000 groups of one row and one column",
                json::read(&format!("{{{}}}", keys(3_000, r#"[{"a":1}]"#))).unwrap(),
            ),
            (
                "a group of 3000 columns",
                json::read(&format!("{{\"a\":[{{{}}}]}}", keys(3_000, "1"))).unwrap(),
            ),
            (
                "a cell of 20000 values",
                json::read(&format!(
                    "{{\"a\":[{}]}}",
                    (0..20_000)
                        .map(|i| i.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                ))
                .unwrap(),
            ),
            (
                "a root of 3000 columns",
                json::read(&format!("{{{}}}", keys(3_000, "1"))).unwrap(),
            ),
            // A kind whose records each name keys of their own: the tables
            // of one are made while the others' are held. What they hold
            // at their peak is within the least limit; it passes what stays
            // spent once they are made, the blocks the column set and list
            // left as they grew being given back by then, which is no
            // measure of the budget.
            (
                "a root of 8000 columns of its own",
                json::read(&format!("{{{}}}", own_keys(8_000))).unwrap(),
            ),
            (
                "a group of 4000 columns of its own",
                json::read(&format!("{{\"g\":[{{{}}}]}}", own_keys(4_000))).unwrap(),
            ),
            (
                "2000 tracks of one segment",
                crate::read(asset.as_bytes()).unwrap(),
            ),
            (
                "a track of 20000 segments",
                Record {
                    syntax: Syntax::Axf,
                    root: "PROGRAM".into(),
                    fields: Vec::new(),
                    tracks: vec![Track {
                        name: "SHOTS".into(),
                        path: "Stratum:SHOTS".into(),
                        segments: (0..20_000)
                            .map(|i| Segment {
                                start_ms: i,
                                end_ms: i + 1,
                                fields: Vec::new(),
                            })
                            .collect(),
                    }],
                    warnings: Vec::new(),
                },
            ),
        ] {
            let groups = groups(&record);
            let built = least(|max| build(&record, &groups, &mut Budget::of_bytes(max)).is_ok());
            let (_, peak) = counting::peak_of(|| build(&record, &groups, &mut Budget::unbounded()));
            println!("{shape}: {peak} at their peak, the least limit {built}");
            assert!(peak <= built, "{shape}: {peak} > {built}");
        }
    }

    /// A row's map of cells holds no more than [`cell_entry`] charges for
    /// its cells, whatever the order their names come in.
    #[test]
    fn a_row_s_cells_are_charged_the_nodes_they_fill() {
        let mut x = 88_172_645_463_325_252u64;
        let mut shuffled: Vec<usize> = (0..5_000).collect();
        for i in (1..shuffled.len()).rev() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            shuffled.swap(i, (x % (i as u64 + 1)) as usize);
        }
        for (order, keys) in [
            ("ascending", (0..5_000).collect::<Vec<usize>>()),
            ("descending", (0..5_000).rev().collect()),
            ("shuffled", shuffled),
        ] {
            let names: Vec<String> = keys.iter().map(|k| format!("{k:05}")).collect();
            let base = counting::held();
            let mut cells: BTreeMap<String, Vec<String>> = BTreeMap::new();
            let (mut charged, mut named) = (0, 0);
            for name in &names {
                charged += cell_entry(cells.len() + 1);
                // The names are charged apart.
                named += heap(name.len());
                let held = counting::held() - base;
                let (_, peak) = counting::peak_of(|| cells.insert(name.clone(), Vec::new()));
                let nodes = held + peak - named;
                assert!(
                    nodes <= charged,
                    "{order}, {}: {nodes} > {charged}",
                    cells.len()
                );
            }
            let nodes = counting::held() - base - named;
            println!("{order}: the nodes hold {nodes}, charged {charged}");
        }
    }

    #[test]
    fn groups_within_charges_what_groups_footprint_says() {
        let record = deep_keys(30, 1_000);
        assert_eq!(record.fields.len(), 1);
        let all = groups(&record);
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        let pieces = record.fields[0].path.split('/').count();
        let steps = heap(pieces * size_of::<Step>());
        let least = least(|max| groups_within(&record, &mut holding(&record, max)).is_ok());
        assert_eq!(least, held.spent() + steps + groups_footprint(&all));
    }

    // A field's steps are given back once its groups are found: a record of
    // many deep fields, each told in many steps, finds its groups within
    // the record and one field's steps, not every field's.
    #[test]
    fn groups_are_not_charged_every_field_s_steps() {
        let fields: String = (0..2_000)
            .map(|i| format!("<f{i}>{}x{}</f{i}>", "<a>".repeat(48), "</a>".repeat(48)))
            .collect();
        let record = xml::read(&format!("<r>{fields}</r>")).unwrap();
        let mut held = Budget::unbounded();
        held.record(&record).unwrap();
        let one = heap(record.fields[0].path.split('/').count() * size_of::<Step>());
        assert!(2_000 * one > held.spent(), "the steps outweigh the record");
        let limit = held.spent() + one;
        assert!(groups_within(&record, &mut holding(&record, limit))
            .unwrap()
            .is_empty());
    }

    // An occurrence's key is given back when the occurrence has its row
    // already: a group of arrays nested deep, whose keys are long, is not
    // charged a key for every field of an occurrence.
    #[test]
    fn an_occurrence_s_key_is_charged_once() {
        let fields: Vec<String> = (0..2_000).map(|i| format!("\"k{i}\": 1")).collect();
        let object = format!("{{{}}}", fields.join(", "));
        let nested = |depth: usize| {
            json::read(&format!(
                "{{\"a\": {}{object}{}}}",
                "[".repeat(depth),
                "]".repeat(depth)
            ))
            .unwrap()
        };
        // What the tables take beside the record, the steps and the one key
        // aside: the same at any depth.
        let beside = |record: &Record| {
            let groups = groups(record);
            let mut held = Budget::unbounded();
            held.record(record).unwrap();
            least(|max| tables_within(record, &groups, &mut holding(record, max)).is_ok())
                - held.spent()
        };
        let (shallow, deep) = (beside(&nested(1)), beside(&nested(60)));
        // Each field's 60 indices are 120 bytes of key: 2,000 of them would
        // be 300 kB.
        assert!(deep < shallow + (16 << 10), "{shallow} then {deep}");
    }

    // A field's steps borrow its path and name: the list of them is the
    // one block telling them allocates, charged at what it takes before it
    // is, and refused when that is more than is left.
    #[test]
    fn a_field_s_steps_are_charged_their_one_block() {
        let depth = 200;
        let xml = format!("<r>{}x{}</r>", "<a>".repeat(depth), "</a>".repeat(depth));
        let record = xml::read(&xml).unwrap();
        let field = &record.fields[0];
        let mut budget = Budget::unbounded();
        let steps = steps_within(record.syntax, field, &mut budget).unwrap();
        assert_eq!(steps.len(), depth);
        assert!(steps_block(&steps) >= depth * size_of::<Step>());
        assert_eq!(budget.spent(), steps_block(&steps));
        let mut short = Budget::of_bytes(steps_block(&steps) - 1);
        assert!(steps_within(record.syntax, field, &mut short).is_err());
    }

    // An occurrence's key is its steps' indices, the indices of arrays in
    // arrays joined by `,`, charged at its block before it is made.
    #[test]
    fn an_occurrence_is_told_by_its_indices_charged() {
        let record = json::read(r#"{"a": [[{"x": 1}], [{"x": 2}, {"x": 3}]]}"#).unwrap();
        let field = &record.fields[2];
        let mut budget = Budget::unbounded();
        let steps = steps_within(record.syntax, field, &mut budget).unwrap();
        let mut keys = Budget::unbounded();
        let key = occurrence(&steps[..1], &mut keys).unwrap();
        assert_eq!(key, "/1,1");
        assert_eq!(keys.spent(), heap(key.capacity()));
        assert!(occurrence(&steps[..1], &mut Budget::of_bytes(heap(4) - 1)).is_err());
    }

    // What telling a field's steps holds is charged at what it is, and not
    // at several copies of its path: a record whose tables fit the limit
    // is not refused for a long name.
    #[test]
    fn a_long_name_is_not_charged_past_what_its_tables_take() {
        let key = "k".repeat(1 << 20);
        let record = json::read(&format!("{{\"{key}\": 1}}")).unwrap();
        let groups = groups(&record);
        let mut budget = holding(&record, usize::MAX);
        let whole = tables_within(&record, &groups, &mut budget).unwrap();
        // A few kilobytes over what the tables keep beside the record.
        let limit = budget.spent() + (16 << 10);
        assert_eq!(
            tables_within(&record, &groups, &mut holding(&record, limit)).unwrap(),
            whole
        );
    }

    // The record is spent beside its tables, on the budget it was read
    // with: with long values, which the record holds and the tables copy,
    // the tables take twice the values' memory, and not once.
    #[test]
    fn tables_are_charged_with_the_record_they_copy() {
        let long = "x".repeat(10_000);
        let items: String = (0..100)
            .map(|i| format!("<item><n>{i}</n><t>{long}</t></item>"))
            .collect();
        let record = crate::xml::read(&format!("<r>{items}</r>")).unwrap();
        let groups = groups(&record);
        let values: usize = record.fields.iter().map(|f| heap(f.value.len())).sum();
        assert!(tables_within(&record, &groups, &mut holding(&record, 2 * values)).is_err());
        assert!(tables_within(&record, &groups, &mut holding(&record, 3 * values)).is_ok());
    }
}
