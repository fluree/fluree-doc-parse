//! Direct DoCO JSON-LD emission — no XHTML round-trip.
//!
//! The downstream document workflow historically consumed XHTML and walked
//! its tags back into a DoCO (Document Components Ontology) JSON-LD graph:
//! headings were serialized to `<h2>` only so a walker could re-derive the
//! section tree from tag names, and everything the tags could not carry —
//! page, bounding box, classification evidence — was destroyed in transit.
//! This emitter produces that graph directly from the element stream, same
//! shape the XHTML walker builds, with the spatial provenance kept:
//!
//! - `@graph` of elements in reading order; hierarchy lives only in
//!   `po:contains` (coerced to `@id` in the context so ingestion links
//!   rather than storing dead strings).
//! - A `foaf:Document` root containing `doco:BodyMatter`; headings open a
//!   `doco:Section` (with `doc:sectionLevel`) holding a `doco:SectionTitle`
//!   as its header, and content attaches to the innermost open section —
//!   the same stack walk the XHTML consumer performs on `h1`-`h6`. A title
//!   the file declares for itself is a `doco:Title`, the document's header.
//!   Headers are held by `po:containsAsHeader`, as DoCO specifies, and by
//!   `po:contains` too, so everything a section holds is one hop.
//! - Consecutive list items group under a `doco:List`, each a
//!   `doco:Paragraph` it contains: DoCO has no item class, and containment
//!   is what makes a block a list's member. Tables carry
//!   `doc:TableCell` children with row/column indices, header labels,
//!   and cell values. Cells whose text appears verbatim in the projection
//!   also carry `nif:beginIndex`/`nif:endIndex`, slicing it to their
//!   `doc:cellValue`, so a
//!   consumer can scope work to a table *row* instead of the whole table;
//!   a value synthesised by merge denormalisation has no place in the
//!   projection and carries no offsets rather than wrong ones.
//! - Text rides on `nif:isString`, with a display `rdfs:label` truncated to
//!   [`LABEL_MAX_CHARS`]; `nif:beginIndex`/`nif:endIndex` are character
//!   offsets into the plain-text projection ([`to_text`]) so entity mentions
//!   located in that projection join to their element by interval lookup.
//! - Every element additionally carries `doc:pageIndex` and `doc:bbox`
//!   (`"x0,y0,x1,y1"`, PDF units, top-left origin) — the fields the XHTML
//!   round-trip could not represent. `doc:pageIndex` is the 0-based physical
//!   position in the page sequence, deliberately not the printed page number:
//!   front matter, unnumbered inserts, and roman-numeral folios make the
//!   printed label a document-authored string that may be absent or repeat,
//!   while the physical index is always defined and always unique. For
//!   paginationless sources it is the slide or sheet index.

use crate::element::{Attachment, DocumentInfo, Element, Link, Target};
use crate::message::{Mailbox, Message};
use serde::ser::{Serialize, SerializeMap, SerializeSeq};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;

/// Display-label budget: full text lives in `nif:isString`, the label is a
/// preview for graph canvases.
const LABEL_MAX_CHARS: usize = 100;

#[derive(Default)]
pub struct DocoOptions {
    /// What every minted IRI starts with: `{base_iri}-section-{n}`,
    /// `{base_iri}-element-{n}`, one shared counter in emission order.
    ///
    /// Nothing minted adds a `/`, `#` or `:`, so every node of a document
    /// falls in the namespace its base IRI does. A store that keys
    /// namespaces on the part before the last of those — Fluree does —
    /// then keeps one namespace for a whole corpus, not one per document
    /// and kind. A base that ends in one of them is the caller choosing a
    /// namespace per document, and the `-` is left off.
    pub base_iri: String,
    /// When present, every node except a table cell is stamped
    /// `doc:sourceDocument → {iri}`, the tag a re-extraction retracts by. A
    /// cell is always one `po:contains` below its stamped table, and cells
    /// are most of a table-heavy graph.
    pub doc_iri: Option<String>,
    /// The document's running header and footer text, emitted once on the
    /// document node.
    ///
    /// Furniture is removed from the body because a line repeating on every
    /// page is noise *there*. It is not noise about the document: a
    /// controlled procedure puts its owner, title and number in exactly that
    /// block, and a three-page one repeats them on all three, so stripping
    /// the repetition strips the identity. Declared here rather than kept in
    /// the text, which would put it back into the body it was removed from
    /// and shift every character offset in the graph.
    pub running_text: Vec<String>,
    /// Pages carrying content nothing transcribed. Emitted on the document
    /// node as `doc:unreadPages`, so a consumer can tell an empty page from a
    /// page that was not read.
    pub unread: Vec<crate::element::UnreadPage>,
    /// Raster regions of otherwise read pages that nothing transcribed.
    /// Emitted on the document node as `doc:unreadRegions`, beside
    /// `doc:unreadPages` and for the same reason: a page of prose whose
    /// pasted screenshot nobody read looks read.
    pub unread_regions: Vec<crate::element::UnreadRegion>,
    /// What the parser reported while reading the pages. Emitted on the
    /// document node as `doc:parseWarnings`: an image that failed to decode
    /// is otherwise indistinguishable from one that held nothing.
    pub warnings: Vec<crate::element::ParseWarning>,
    /// Images placed in the flow whose text nothing read. Emitted on the
    /// document node as `doc:unreadImages`, so a pasted screenshot nothing
    /// read is not mistaken for a picture with no text in it.
    pub unread_images: Vec<crate::element::UnreadImage>,
    /// The OCR readings taken into the output, with the engine's own
    /// confidence. Emitted on the document node as `doc:ocrReadings`, so a
    /// caller can spot a reading that failed as a whole.
    pub ocr_readings: Vec<crate::element::OcrReading>,
    /// The model readings asked for a description, taken or dropped
    /// ([`crate::Notes::descriptions`]). Emitted on the document node as
    /// `doc:descriptionReadings`: which model wrote each description, with
    /// which prompt, from what it was sent.
    pub description_readings: Vec<crate::element::DescriptionReading>,
    /// The model readings of a recording ([`crate::Notes::transcriptions`]).
    /// Emitted on the document node as `doc:transcriptionReadings`: which
    /// model heard it, with which prompt, from what it was sent and how long
    /// it lasts.
    pub transcription_readings: Vec<crate::element::TranscriptionReading>,
    /// A recording's speech read from its subtitles
    /// ([`crate::Notes::subtitles`]). Emitted on the document node as
    /// `doc:subtitleReadings`: which track or file the turns came from, its
    /// language and how its container flags it; no model, no prompt.
    pub subtitle_readings: Vec<crate::element::SubtitleReading>,
    /// How a video's frames were chosen ([`crate::Notes::frames`]). Emitted
    /// on the document node as `doc:frameReadings`: what decoded them, the
    /// rule, and how many were kept.
    pub frame_readings: Vec<crate::element::FrameReading>,
    /// Page sizes, in PDF user units, for sources that have pages.
    ///
    /// Emitted on the document node as `doc:pages`. A `doc:bbox` cannot be
    /// placed on a rendered page without them: the consumer needs the ratio
    /// between the page's own units and the pixels it rendered to, and this
    /// is the only place the denominator appears. Empty for sources with no
    /// geometry.
    pub pages: Vec<crate::geom::PageSize>,
    /// What the document says about itself, emitted on the document node in
    /// Dublin Core terms.
    pub info: DocumentInfo,
    /// Files the document carries. Described on the document node as
    /// `doc:attachments`; their content is theirs to convert.
    pub attachments: Vec<Attachment>,
    /// The input's bytes as lowercase hex SHA-256, emitted on the document
    /// node as `doc:sha256`: the same file found twice, under any names, is
    /// one value.
    pub sha256: Option<String>,
    /// What the caller calls the input, usually its file name, emitted on
    /// the document node as `doc:sourceName`. Only the caller knows it: a
    /// parser is handed bytes.
    pub source_name: Option<String>,
}

/// The base IRI for a document whose caller named none:
/// `urn:fluree-doc-parse:` then the file's stem as a [`slug`] and the first
/// twelve hex digits of the file's SHA-256 (`report-661511bb2b30`), or the
/// digits alone where there is no name.
///
/// The stem alone is not enough: `report.pdf` and `report.docx` share one,
/// and so does every `report.docx` on a drive, and documents minted under
/// one base merge into one set of nodes in a store. The hash keeps them
/// apart; the stem keeps the IRI readable.
pub fn default_base_iri(stem: Option<&str>, sha256: &str) -> String {
    let digest = &sha256[..sha256.len().min(12)];
    match stem.map(slug).filter(|s| !s.is_empty()) {
        Some(s) => format!("urn:fluree-doc-parse:{s}-{digest}"),
        None => format!("urn:fluree-doc-parse:{digest}"),
    }
}

/// A name as it can sit inside an IRI: letters, digits, `.`, `_` and `~`
/// kept, any run of anything else one `-`, none at either end.
///
/// A file name's space is not allowed in an IRI at all, and its `#`, `/`,
/// `:` or `?` would move where a store splits the IRI into namespace and
/// name.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in name.chars() {
        if c.is_alphanumeric() || matches!(c, '.' | '_' | '~') {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.push(c);
        } else {
            gap = true;
        }
    }
    out
}

/// The plain-text projection: each text-bearing element's trimmed text in
/// reading order, separated by blank lines. `nif:beginIndex`/`nif:endIndex`
/// in [`to_doco`] index into exactly this string (in characters), so the two
/// outputs form a contract: locate a mention in the text, look up its
/// element by interval.
pub fn to_text(elements: &[Element]) -> String {
    let mut out = String::new();
    to_text_into(elements, &mut out);
    out
}

/// [`to_text`], written at the end of `out`: into a string made with the
/// capacity [`text_len`] gives, it is made in the one block spent for it,
/// where growing a string as it is written holds up to twice its length
/// while the last block is copied.
pub fn to_text_into(elements: &[Element], out: &mut String) {
    let start = out.len();
    for p in projection(elements) {
        out.push_str(p.sep);
        out.push_str(&p.text);
    }
    if out.len() > start {
        out.push('\n');
    }
}

/// The length in bytes of what [`to_text`] makes of `elements`, by the same
/// walk, without making it: for a reader that spends the text's memory
/// before it is made. A table's text, a value merged down copied on every
/// row it covers, can be many times what the file holds.
pub fn text_len(elements: &[Element]) -> usize {
    let n = projection(elements).fold(0usize, |n, p| {
        n.saturating_add(p.sep.len()).saturating_add(p.text.len())
    });
    if n == 0 {
        0
    } else {
        n.saturating_add(1)
    }
}

/// What the projection puts between one element's text and the next's.
///
/// But a paragraph a page break cut reads whole: its later part follows the
/// earlier with a space, or with nothing where the break fell inside a word
/// ([`crate::join::part_separator`]), so each part's offsets cut its own
/// text out of the one paragraph.
const SEPARATOR: &str = "\n\n";

/// One element's place in the text projection.
#[derive(Debug, Clone)]
pub struct Projected<'a> {
    /// The element's position in the slice walked.
    pub index: usize,
    pub element: &'a Element,
    /// What the projection puts before it: nothing for the first,
    /// [`SEPARATOR`] or a paragraph's part separator after that.
    pub sep: &'static str,
    /// Its text as the projection holds it: [`projection_text`].
    pub text: String,
    /// Where that text begins and ends in the projection, in characters.
    pub begin: usize,
    pub end: usize,
}

/// The walk the text projection is built by: each element that puts text
/// into it, in order, with where that text sits.
///
/// Elements with no text are skipped and take no separator; every other is
/// separated from the one before by [`SEPARATOR`]. [`to_text`] builds the
/// string by it, [`to_doco`] takes every `nif:beginIndex` from it, and a
/// reader mapping an offset back to its element walks it too — one walk, so
/// none of them can count a separator the others do not.
pub fn projection(elements: &[Element]) -> Projection<'_> {
    Projection {
        elements: elements.iter().enumerate(),
        cursor: 0,
        prev: None,
    }
}

/// The iterator [`projection`] returns.
#[derive(Debug, Clone)]
pub struct Projection<'a> {
    elements: std::iter::Enumerate<std::slice::Iter<'a, Element>>,
    cursor: usize,
    /// The last element that put text into the projection.
    prev: Option<&'a Element>,
}

impl<'a> Iterator for Projection<'a> {
    type Item = Projected<'a>;

    fn next(&mut self) -> Option<Projected<'a>> {
        for (index, element) in self.elements.by_ref() {
            let text = projection_text(element);
            if text.is_empty() {
                continue;
            }
            let sep = match self.prev {
                None => "",
                Some(prev) if crate::join::continues_paragraph(prev, element) => {
                    crate::join::part_separator(&prev.text, &element.text)
                }
                Some(_) => SEPARATOR,
            };
            self.cursor += sep.chars().count();
            self.prev = Some(element);
            let begin = self.cursor;
            self.cursor += text.chars().count();
            return Some(Projected {
                index,
                element,
                sep,
                text,
                begin,
                end: self.cursor,
            });
        }
        None
    }
}

/// An element's contribution to the text projection.
///
/// Re-deriving it from `Element::text` gets tables wrong — their
/// contribution is the cells joined with tabs — and offsets drift by exactly
/// the difference, silently. Anything mapping a projection offset back to an
/// element walks [`projection`], which yields this text with where it sits.
pub fn projection_text(e: &Element) -> String {
    match (projected_cells(e), e.kind.as_str()) {
        (Some(rows), "doco:Table") => table_projection(&rows).0,
        (None, "doco:Table") => strip_tags(&e.text).trim().to_string(),
        _ => crate::join::part_text(e.text.trim()).to_string(),
    }
}

/// A table's cells as the text projection shows them: a value merged down
/// over the rows beneath it is shown on each of them.
///
/// The projection is what a model reads, a line per row, and a row whose
/// merged cell is blank has lost what it is about: `\tG-2` under
/// `Grain\tG-1`, with nothing to say whose code it is. The cell entities already carry the value on every row it spans;
/// the projection now says the same. Merges across columns are not
/// repeated: a label over two columns names them both once.
pub fn projected_cells(e: &Element) -> Option<Vec<Vec<String>>> {
    let mut rows = e.cells.clone()?;
    let ncols = rows.first().map_or(0, Vec::len);
    let Some(down) = e
        .merged_down
        .as_ref()
        .filter(|m| ncols > 0 && m.len() == rows.len() * ncols)
    else {
        return Some(rows);
    };
    for r in 1..rows.len() {
        for c in 0..ncols {
            if down[r * ncols + c] && rows[r][c].trim().is_empty() && c < rows[r - 1].len() {
                rows[r][c] = rows[r - 1][c].clone();
            }
        }
    }
    Some(rows)
}

/// Each non-empty cell's `(start, end)` char span in a table projection,
/// keyed `(row, column)` in the raw grid.
pub type CellSpans = BTreeMap<(usize, usize), (usize, usize)>;

/// A table's projection text together with each non-empty cell's char span
/// within it.
///
/// One function builds both because they must agree exactly: the projection
/// is rows of trimmed cells tab-joined (row trailing whitespace dropped,
/// rows newline-joined, leading empty rows and trailing whitespace
/// dropped), and a span computed by any second walk drifts from it
/// silently. Spans are keyed `(row, column)` in
/// the RAW grid — the same indices the cell-emission loop iterates — and
/// exist only for cells whose trimmed text is non-empty, i.e. the cells
/// that actually appear in the projection.
pub fn table_projection(rows: &[Vec<String>]) -> (String, CellSpans) {
    let mut out = String::new();
    let mut cursor = 0usize; // chars, not bytes
    let mut spans: CellSpans = BTreeMap::new();
    for (r, row) in rows.iter().enumerate() {
        if r > 0 {
            out.push('\n');
            cursor += 1;
        }
        let mut row_str = String::new();
        let mut row_cursor = 0usize;
        for (c, cell) in row.iter().enumerate() {
            if c > 0 {
                row_str.push('\t');
                row_cursor += 1;
            }
            let t = cell.trim();
            if !t.is_empty() {
                let len = t.chars().count();
                spans.insert((r, c), (cursor + row_cursor, cursor + row_cursor + len));
                row_cursor += len;
            }
            row_str.push_str(t);
        }
        // Trailing empty cells left only tabs; drop them. Spans are
        // unaffected — a non-empty cell's text is never trailing
        // whitespace.
        let trimmed_row = row_str.trim_end();
        out.push_str(trimmed_row);
        cursor += trimmed_row.chars().count();
    }
    // The final trim drops leading rows that were entirely empty, and
    // nothing else at the start: a first row whose first cell is empty
    // (the corner over a column of row labels) keeps its tab, so every
    // line of the table puts its fields at the same positions. Surviving
    // spans shift left by the trimmed char count.
    let start = out.trim_start_matches('\n');
    let start = if start.trim().is_empty() { "" } else { start };
    let lead = out.chars().count() - start.chars().count();
    let text = start.trim_end().to_string();
    if lead > 0 {
        let shifted = spans
            .into_iter()
            .map(|(k, (b, e))| (k, (b - lead, e - lead)))
            .collect();
        return (text, shifted);
    }
    (text, spans)
}

/// Each column's header path, as `doc:columnHeader` carries it.
///
/// One header row names the columns by itself, and its label is the
/// header, verbatim, and under each column it spans that has no label of
/// its own: a filer sets a period over two columns, its currency sign's and
/// its value's. A stacked header
/// says more: a banner spanning several
/// columns (`Price` over `Unit` and `Line`) is part of the name of every
/// column under it, and dropping it leaves two columns that differ from
/// the neighbouring ones only by a word. So under a stacked header each
/// column's name is its labels from the top down, joined with `" / "`
/// (`Price / Unit`). A label that reaches a column by a span is read from
/// the cell that holds it — `rows` is the denormalised grid, where a
/// horizontal span's text sits at its first column and a vertical span is
/// repeated into each row — and appears once however many rows or columns
/// it covers (`Item`, not `Item / Item`).
/// The width of one record in a table wrapped into side-by-side copies of
/// its columns, or `None` for a table whose rows are records.
///
/// A cross-reference list fills the page by wrapping: `F.P. DIESEL | MAHLE
/// CLEVITE` four times across, each pair a record of its own, so a value in
/// the fourth pair belongs to the key beside it, not to the row's first
/// cell. The header says so: the copies' value columns are named alike, and
/// each copy opens with a key column named apart from them. The key's name
/// may change from copy to copy as the list moves from one competitor's
/// numbers to the next, so only the value columns are matched.
///
/// Every label of a copy names a column: letters, and no figures. A table
/// with grouped columns repeats its names too, under a banner each: `2025 |
/// 2026` under `Median` and again under `Range`. Its column names are the
/// paths through the banners and differ, and where the banners were not
/// read its labels are years. A spec table whose first row of values was
/// taken for its header (`267MB/s | 275MB/s` across models) repeats values,
/// not names, and one value repeated across models names no key at all.
fn record_width(header: &[String]) -> Option<usize> {
    let n = header.len();
    let label = |c: usize| header[c].trim();
    let name =
        |t: &str| t.chars().any(char::is_alphabetic) && !t.chars().any(|c| c.is_ascii_digit());
    (2..=n / 2).filter(|&k| n.is_multiple_of(k)).find(|&k| {
        (0..n / k).all(|j| {
            let key = label(j * k);
            name(key)
                && (1..k).all(|i| {
                    let value = label(j * k + i);
                    name(value) && value == label(i) && value != key
                })
        })
    })
}

/// A value set once across several data columns, each with a header of its
/// own, written to each of them.
///
/// [`crate::merges::denormalize`] joins a run of columns the ruling leaves
/// open into its first cell: a prose row a nested table's ruling slices
/// reads whole. But a value centred across two models' columns, `M17
/// Series` and `M21 Series`, is each model's: written once, under the first,
/// the second model had no warranty, and the first one claimed a value that
/// is not its alone. So, as a value spanning rows is copied onto each row,
/// a value spanning columns is copied into each column, where:
///
/// - the reader set it across the run (`spread_left`), centred on it, not
///   in its first column with the rest merely left unruled;
/// - the run starts past the row's label, in the data columns, in a row
///   of data (not a band, nor a row naming the columns afresh);
/// - the value is the run's only text, the source's other cells in it
///   empty (a sliced prose row holds text in several);
/// - each column of the run has its own header, all of them different;
/// - the columns have no stacked header's parent in common: a value across
///   `Description`'s columns describes the group, and is written once,
///   named by it.
fn spread_across_columns(
    rows: &[Vec<String>],
    raw: &[Vec<String>],
    header: &[String],
    n_header: usize,
    merged_left: Option<&[bool]>,
    spread_left: Option<&[bool]>,
    subs: &[usize],
) -> Spread {
    let mut found = Spread::default();
    let (Some(left), Some(spread), Some(ncols)) =
        (merged_left, spread_left, rows.first().map(Vec::len))
    else {
        return found;
    };
    if left.len() != rows.len() * ncols || spread.len() != left.len() || raw.len() != rows.len() {
        return found;
    }
    // A stacked header's parent: `Description` of `Description / Screen
    // size`.
    let parent = |k: usize| {
        header
            .get(k)
            .and_then(|h| h.rsplit_once(" / "))
            .map(|(p, _)| p.trim())
            .filter(|p| !p.is_empty())
    };
    let mut out = rows.to_vec();
    let mut changed = false;
    for r in n_header..rows.len() {
        if subs.contains(&r) {
            continue;
        }
        let mut c = 1;
        while c < ncols {
            let mut end = c + 1;
            while end < ncols && left[r * ncols + end] {
                end += 1;
            }
            if end > c + 1 && spread[r * ncols + c] && !rows[r][c].trim().is_empty() {
                let mut named: Vec<&str> = (c..end)
                    .map(|k| header.get(k).map_or("", |h| h.trim()))
                    .collect();
                let all_named = named.iter().all(|h| !h.is_empty());
                named.sort_unstable();
                named.dedup();
                let alone = (c + 1..end).all(|k| raw[r].get(k).is_none_or(|t| t.trim().is_empty()));
                // A run over one parent's columns describes the parent, its
                // columns being the parent's attributes: a software
                // product's `Terminal GTWIN CD-ROM` set across the
                // `Description` group's `Screen size` to `SD memory card
                // slot` is none of them. It is written once, under the
                // parent's name. Columns with no parent in common are
                // things of their own, each a model's, and take a copy.
                let group = parent(c).filter(|p| (c..end).all(|k| parent(k) == Some(p)));
                if let Some(p) = group {
                    found.heads.insert((r, c), p.to_string());
                } else if all_named && named.len() == end - c && alone {
                    for cell in &mut out[r][c + 1..end] {
                        *cell = rows[r][c].clone();
                    }
                    changed = true;
                }
            }
            c = end;
        }
    }
    found.rows = changed.then_some(out);
    found
}

/// What [`spread_across_columns`] makes of a table's spread values: the
/// rows with values copied into each column they are set across, where any
/// were, and the header a value written once is named by instead of its
/// column's, by row and column.
#[derive(Default)]
struct Spread {
    rows: Option<Vec<Vec<String>>>,
    heads: std::collections::HashMap<(usize, usize), String>,
}

fn column_headers(
    rows: &[Vec<String>],
    n_header: usize,
    merged_left: Option<&[bool]>,
) -> Vec<String> {
    let ncols = rows.first().map(Vec::len).unwrap_or(0);
    if n_header == 0 {
        return Vec::new();
    }
    let continues_left = |r: usize, c: usize| {
        merged_left
            .filter(|m| m.len() == rows.len() * ncols)
            .is_some_and(|m| m[r * ncols + c])
    };
    // One header row: a column the row leaves empty, inside a label's span,
    // is under that label. A column with text of its own keeps it, since a
    // PDF's merged run can set its words across the columns it spans. The
    // owner is carried along the row, as below.
    if n_header == 1 {
        let mut owner = 0;
        let mut names = Vec::with_capacity(ncols);
        for c in 0..ncols {
            if c == 0
                || !continues_left(0, c)
                || !rows[0].get(c).is_some_and(|t| t.trim().is_empty())
            {
                owner = c;
            }
            names.push(
                rows[0]
                    .get(owner)
                    .map(|t| t.trim())
                    .unwrap_or("")
                    .to_string(),
            );
        }
        return names;
    }
    let mut paths: Vec<Vec<&str>> = vec![Vec::new(); ncols];
    // The labels on each column's path, looked up rather than searched for
    // along it: a header of thousands of rows made that the square of
    // their number in each column.
    let mut on_path: Vec<std::collections::HashSet<&str>> =
        vec![std::collections::HashSet::new(); ncols];
    for (r, row) in rows.iter().enumerate().take(n_header) {
        // The cell holding the label over column `c`, carried along the
        // row rather than walked back to from each column.
        let mut owner = 0;
        for (c, (path, seen)) in paths.iter_mut().zip(&mut on_path).enumerate() {
            if c == 0 || !continues_left(r, c) {
                owner = c;
            }
            let label = row.get(owner).map(|t| t.trim()).unwrap_or("");
            if !label.is_empty() && seen.insert(label) {
                path.push(label);
            }
        }
    }
    paths.into_iter().map(|path| path.join(" / ")).collect()
}

/// What the DoCO output copies of a table's cells, beyond the cells a
/// reader made: see [`table_copies`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Copies {
    /// Cells with no text of their own, each a `doc:TableCell` node all the
    /// same (a merge's copy fills it, or its value is empty): the nodes the
    /// output makes past the cells that hold text of their own.
    pub cells: u64,
    /// Text copied, at [`text_cost`](crate::budget::text_cost): a merged
    /// value repeated into each cell it covers, and the labels each cell
    /// node carries (`doc:columnHeader`, `doc:rowHeader`,
    /// `doc:sectionLabel`).
    pub text: u64,
    /// The part of `text` the merges copy, the labels left out: what the
    /// text projection copies too, a value merged down shown on each row
    /// ([`projected_cells`]), where DoCO copies the labels as well.
    pub merged: u64,
}

/// What [`to_doco`] copies of `e`'s cells, sized without making a copy.
///
/// A cell DoCO writes must describe itself, so a value merged down is
/// repeated into each row of its span (the fragments of a merged cell joined
/// first, `merges::denormalize`), the projection shows it on each row too
/// ([`projected_cells`]), and every cell node carries its column's header,
/// its row's first cell and its section's band. A file states none of these
/// copies: a few kilobytes of merges, or one long label over many rows, make
/// gigabytes of output. A reader spends them from the document's budget
/// ([`Budget::spend_copies`](crate::budget::Budget::spend_copies)) before
/// the table is kept.
///
/// This walks the table as the writer does, with each cell's text replaced
/// by its cost: the vertical runs, the horizontal runs and the full-width
/// bands of `denormalize`, then the labels of each cell that becomes a node.
/// A stacked header's path is counted at every label on it, the repeats
/// the writer drops included, so it is never under the writer's.
///
/// This counts a table standing alone. A part that carries on another
/// (`continues`, a PDF's page break) takes that one's header, the band open
/// at its end and the value its last row holds in a cell the break cut:
/// [`TableCopies`] counts those, given the parts in the order they are
/// written.
pub fn table_copies(e: &Element) -> Copies {
    part_copies(e, None, u64::MAX).0
}

/// What [`to_doco`] copies of a document's tables, counted table by table
/// in the order they are written, each part a page break carried on with
/// what it takes from the part before ([`table_copies`] counts a table
/// alone).
///
/// The writer copies onto a part's rows the column names in force at the
/// end of the part it carries on (`doc:columnHeader`), the band open there
/// (`doc:sectionLabel`, on each row until the part's own first band or
/// break), and, at the top of a part with no header, the value the part
/// before ends on in a cell the break cut. None is in the part's own cells:
/// a band of a few kilobytes at the foot of one page, over ten thousand
/// rows on the next, is tens of megabytes written. So each is counted on
/// every cell node it lands on, at its text's cost, as the part's own
/// labels are: each part keeps what the next would take from it, the names
/// and header rows shared with the part before where it has none of its
/// own, so the count stays linear in the parts' cells.
#[derive(Debug, Clone, Default)]
pub struct TableCopies {
    parts: HashMap<String, PartEnd>,
}

impl TableCopies {
    /// The copies the table `e` makes, with what it takes from the part it
    /// carries on, where that one was counted before it. `room` is the
    /// text, at [`text_cost`](crate::budget::text_cost), the budget has
    /// left: a header block past it is not copied to be counted, and is
    /// given as its cost alone, which the budget refuses.
    pub fn count(&mut self, e: &Element, room: u64) -> Copies {
        let before = e.continues.as_ref().and_then(|id| self.parts.get(id));
        let (copies, end) = part_copies(e, before, room);
        // The writer keeps only tables for a later part to carry on.
        if let Some(end) = end.filter(|_| e.kind == "doco:Table") {
            self.parts.insert(e.id.clone(), end);
        }
        copies
    }
}

/// What a part of a table hands the part a page break carries on from it,
/// as the writer's [`TablePart`] does: its header rows (with which of their
/// cells continue the one to the left), whether it is all header, the
/// column names in force at its last row, that row read whole, and the cost
/// of the band open over it (at most: the band the writer carries is this
/// one or none).
#[derive(Debug, Clone)]
struct PartEnd {
    head: std::sync::Arc<Vec<Vec<String>>>,
    head_left: std::sync::Arc<Vec<bool>>,
    header_only: bool,
    names: std::sync::Arc<Vec<String>>,
    last: Vec<String>,
    band: u64,
}

/// Row `s` of `raw` as the writer reads it once the merges are applied
/// (`merges::denormalize`, the values merged down joined from their
/// fragments, then across, then a band's whole row), without reading the
/// other rows: `top`, where given, is the first row as the writer fills it
/// from the part before. The runs through the row are walked once each, so
/// this is linear in the table's cells.
fn read_row(e: &Element, raw: &[Vec<String>], top: Option<&[String]>, s: usize) -> Vec<String> {
    let at = |r: usize| -> &[String] {
        match top {
            Some(t) if r == 0 => t,
            _ => &raw[r],
        }
    };
    let mut row = at(s).to_vec();
    if e.merged_down.is_none() && e.merged_left.is_none() && e.sub_headers.is_none() {
        return row;
    }
    let (n, cols) = (raw.len(), raw[0].len());
    let flag = |m: &Option<Vec<bool>>, i: usize| m.as_ref().and_then(|m| m.get(i)) == Some(&true);
    for c in 0..cols.min(row.len()) {
        let (mut a, mut b) = (s, s);
        while a > 0 && flag(&e.merged_down, a * cols + c) {
            a -= 1;
        }
        while b + 1 < n && flag(&e.merged_down, (b + 1) * cols + c) {
            b += 1;
        }
        if b > a {
            row[c] = (a..=b)
                .map(|i| at(i).get(c).map_or("", |t| t.trim()))
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
        }
    }
    let m = crate::merges::Merges {
        continues_above: vec![false; row.len()],
        continues_left: (0..cols)
            .map(|c| flag(&e.merged_left, s * cols + c))
            .collect(),
        full_width_row: vec![e.sub_headers.iter().flatten().any(|&b| b == s)],
    };
    crate::merges::denormalize(std::slice::from_mut(&mut row), &m);
    row
}

/// [`table_copies`] for a part carrying on `before` (the part it continues,
/// counted before it), and what this part hands the next one. The header
/// block is copied to name the columns: where its text alone is past
/// `room`, it is not, and its cost is the answer, past what is left.
fn part_copies(e: &Element, before: Option<&PartEnd>, room: u64) -> (Copies, Option<PartEnd>) {
    use crate::budget::text_cost;
    use std::sync::Arc;
    let Some(raw) = &e.cells else {
        return (Copies::default(), None);
    };
    let n = raw.len();
    let cols = raw.first().map_or(0, Vec::len);
    // A table whose first row has no cell names no column, and its cells
    // are not counted: nor is what a part carrying it on takes from it.
    if n == 0 || cols == 0 {
        return (Copies::default(), None);
    }
    // The writer carries a part on only where its columns line up.
    let before = before.filter(|p| p.last.len() == cols);
    // A cell the page break cut, empty at the top of a part with no header
    // of its own and spanning down or labelling the row: the writer fills
    // it with the value the part before ends on.
    let top: Option<Vec<String>> = match before {
        Some(p) if e.header_rows == Some(0) => {
            let spans =
                |c: usize| e.merged_down.as_ref().and_then(|m| m.get(cols + c)) == Some(&true);
            let labels = raw[0].iter().skip(1).any(|t| !t.trim().is_empty());
            let mut row = raw[0].clone();
            for (c, value) in p.last.iter().enumerate() {
                if row[c].trim().is_empty() && (spans(c) || (c == 0 && labels)) {
                    row[c].clone_from(value);
                }
            }
            Some(row)
        }
        _ => None,
    };
    // Each cell's trimmed text by its cost; 0 is an empty cell. A value
    // filled from the part before is read as the cell's, and counted as a
    // copy below.
    let own: Vec<u64> = raw
        .iter()
        .enumerate()
        .flat_map(|(r, row)| {
            let row = match &top {
                Some(t) if r == 0 => t,
                _ => row,
            };
            (0..cols).map(move |c| row.get(c).map_or(0, |t| text_cost(t.trim())))
        })
        .collect();
    let filled_in = own[..cols]
        .iter()
        .zip(&raw[0])
        .map(|(&o, t)| o - text_cost(t.trim()))
        .sum::<u64>();
    // Texts joined by one space, as `denormalize` joins them.
    let joined = |parts: &mut dyn Iterator<Item = u64>| {
        let (sum, k) = parts
            .filter(|&p| p > 0)
            .fold((0u64, 0u64), |(s, k), p| (s.saturating_add(p), k + 1));
        sum.saturating_add(k.saturating_sub(1))
    };
    let mut text = 0u64;
    let mut d = own.clone();
    let subs = e.sub_header_rows(n);
    let n_header = e.header_rows.unwrap_or(1).min(n);
    if e.merged_down.is_some() || e.merged_left.is_some() || e.sub_headers.is_some() {
        let flag = |m: &Option<Vec<bool>>, i: usize| {
            m.as_ref().and_then(|m| m.get(i)).copied().unwrap_or(false)
        };
        for c in 0..cols {
            let mut r = 0;
            while r < n {
                let mut end = r + 1;
                while end < n && flag(&e.merged_down, end * cols + c) {
                    end += 1;
                }
                if end > r + 1 {
                    let v = joined(&mut (r..end).map(|i| d[i * cols + c]));
                    for i in r..end {
                        text = text.saturating_add(v.saturating_sub(own[i * cols + c]));
                        d[i * cols + c] = v;
                    }
                }
                r = end;
            }
        }
        for r in 0..n {
            let row = r * cols;
            let mut c = 0;
            while c < cols {
                let mut end = c + 1;
                while end < cols && flag(&e.merged_left, row + end) {
                    end += 1;
                }
                if end > c + 1 {
                    // The text moves to the first cell; the spaces it is
                    // joined by are new.
                    let v = joined(&mut (c..end).map(|k| d[row + k]));
                    let parts = d[row + c..row + end].iter().sum::<u64>();
                    // A value set across data columns may be copied into
                    // each of them ([`spread_across_columns`]): count a copy
                    // in every column of the run.
                    let spread =
                        c > 0 && r >= n_header && !subs[r] && flag(&e.spread_left, row + c);
                    let copies = if spread { (end - c) as u64 } else { 1 };
                    text = text.saturating_add(v.saturating_mul(copies).saturating_sub(parts));
                    d[row + c] = v;
                    if spread {
                        d[row + c + 1..row + end].fill(v);
                    } else {
                        d[row + c + 1..row + end].fill(0);
                    }
                }
                c = end;
            }
            if subs[r] {
                // The band is the whole row, cells past the first row's
                // width included.
                let past = raw[r].iter().skip(cols).map(|t| text_cost(t.trim()));
                let past = past.collect::<Vec<_>>();
                let v = joined(&mut d[row..row + cols].iter().chain(&past).copied());
                let parts = d[row..row + cols].iter().chain(&past).sum::<u64>();
                text = text.saturating_add(v.saturating_sub(parts));
                d[row] = v;
                d[row + 1..row + cols].fill(0);
            }
        }
    }
    // The text projection shows no value filled from the part before.
    let merged = text;
    text = text.saturating_add(filled_in);
    // The header block, as the writer takes it: this part's own, the part
    // before's where this one has none, or both where the break fell inside
    // it (the part before is nothing but header).
    // What copying the header block costs, from the cells' costs once
    // merged: a label spanning a thousand header rows is copied into each.
    // Past what is left, it is not copied at all.
    // A cell no merge joins is copied as the file has it, spaces and all.
    let own_head = (0..n_header)
        .flat_map(|r| {
            let d = &d;
            (0..raw[r].len().max(cols)).map(move |c| {
                let merged = if c < cols { d[r * cols + c] } else { 0 };
                merged.max(raw[r].get(c).map_or(0, |t| text_cost(t)))
            })
        })
        .fold(0u64, |s, c| s.saturating_add(c));
    let head_cost = match before {
        Some(p) if p.header_only && n_header > 0 => own_head.saturating_add(
            p.head
                .iter()
                .flatten()
                .fold(0u64, |s, t| s.saturating_add(text_cost(t))),
        ),
        Some(_) if n_header == 0 => 0,
        _ => own_head,
    };
    // The header cells' own text is the table's, counted with it: only the
    // copies past it (a label set down many header rows, written in each)
    // must fit in what is left.
    let own_text = (0..n_header)
        .flat_map(|r| raw[r].iter().map(|t| text_cost(t.trim())))
        .fold(0u64, |s, c| s.saturating_add(c));
    if head_cost.saturating_sub(own_text) > room {
        let copies = Copies {
            text: head_cost,
            merged: head_cost,
            ..Copies::default()
        };
        return (copies, None);
    }
    let left = e.merged_left.as_deref().filter(|m| m.len() == n * cols);
    let own_left = left.map_or_else(
        || vec![false; n_header * cols],
        |m| m[..n_header * cols].to_vec(),
    );
    let (head, head_left, column_names) = match before {
        Some(p) if p.header_only && n_header > 0 => {
            let mut h = (*p.head).clone();
            h.extend(header_block(e, raw, n_header, &subs));
            let mut l = (*p.head_left).clone();
            l.extend(own_left);
            let names = column_headers(&h, h.len(), Some(&l));
            (Arc::new(h), Arc::new(l), Arc::new(names))
        }
        Some(p) if n_header == 0 => (p.head.clone(), p.head_left.clone(), p.names.clone()),
        _ => {
            let h = header_block(e, raw, n_header, &subs);
            let names = column_headers(&h, n_header, left.map(|m| &m[..n_header * cols]));
            (Arc::new(h), Arc::new(own_left), Arc::new(names))
        }
    };
    // Each column's name as the writer gives it ([`column_headers`]), and
    // the record a wrapped table's cell belongs to ([`record_width`]): its
    // row label is the record's first cell, not the row's.
    let header: Vec<u64> = column_names.iter().map(|h| text_cost(h)).collect();
    let width = record_width(&column_names).unwrap_or(cols).max(1);
    // A row restated partway down names the columns beneath it, each label
    // under the header's upper rows' (`K25W951 / By wt`): at most that
    // much, or the header's own name where the row leaves it empty.
    let slash = text_cost(" / ");
    let upper_names = if head.len() > 1 {
        let k = head.len() - 1;
        let l = head_left.get(..k * cols).unwrap_or(&[]);
        column_headers(&head[..k], k, Some(l))
    } else {
        Vec::new()
    };
    let upper: Vec<u64> = upper_names.iter().map(|h| text_cost(h)).collect();
    let mut restated_rows = vec![false; n];
    for &s in e
        .restated_headers
        .iter()
        .flatten()
        .filter(|&&s| s >= n_header && s < n)
    {
        restated_rows[s] = true;
    }
    let mut restated: Option<usize> = None;
    let column_label = |c: usize, restated: Option<usize>| {
        let own = header.get(c).copied().unwrap_or(0);
        match restated.map(|s| d.get(s * cols + c).copied().unwrap_or(0)) {
            Some(label) if label > 0 => own.max(
                upper
                    .get(c)
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(slash)
                    .saturating_add(label),
            ),
            _ => own,
        }
    };
    let flag = |m: &Option<Vec<bool>>, i: usize| {
        m.as_ref().and_then(|m| m.get(i)).copied().unwrap_or(false)
    };
    // A band no data row follows is a row of its own, written as one.
    let last_data = (0..n).rposition(|r| !subs[r]);
    // The band open at the foot of the part before lands on each row of
    // this one, until a band or a break of this part's own: at most, as
    // the writer may find a row there that names something else.
    let band_before = before.map_or(0, |p| p.band);
    let first_band = (n_header..n).find(|&s| subs[s]).unwrap_or(n);
    let first_break = (e.section_breaks.iter().flatten().copied().min()).unwrap_or(usize::MAX);
    // A header restated beside a label set down its rows names those rows
    // alone (the label's last row kept with it); any other, every row
    // after it. Which one is in force at the last row names the rows the
    // next part carries on.
    let stub_span_end = |s: usize| -> Option<usize> {
        let at = |r: usize| flag(&e.merged_down, r * cols);
        at(s + 1).then(|| (s + 1..n).take_while(|&r| at(r)).last().unwrap_or(s + 1))
    };
    let mut restated_now: Option<usize> = None;
    let mut nested_now: Vec<(usize, usize)> = Vec::new();
    // The nodes: each cell below the header, outside a band, empty or
    // not; each with its labels. The bands over a
    // row are joined from the top down, a group's over its sub-group's.
    let mut nodes = 0u64;
    // The cells among those nodes that hold text of their own, which the
    // reader spent as such: the header's, and the rows not written as
    // cells (a band, a header restated), are not among them.
    let mut filled = 0u64;
    let mut section = 0u64;
    for r in 0..n {
        if r < n_header {
            continue;
        }
        if subs[r] {
            let above = if r > n_header && subs[r - 1] {
                section
            } else {
                0
            };
            let own = d[r * cols];
            section = match (above, own) {
                (0, x) | (x, 0) => x,
                (a, x) => a.saturating_add(slash).saturating_add(x),
            };
            if last_data.is_some_and(|l| l > r) {
                continue;
            }
        }
        if restated_rows[r] {
            restated = Some(r);
            match stub_span_end(r) {
                Some(end) => nested_now.push((end, r)),
                None => {
                    restated_now = Some(r);
                    nested_now.clear();
                }
            }
            continue;
        }
        let section_here = if subs[r] {
            0
        } else if r < first_band && r < first_break {
            band_before
        } else {
            section
        };
        let cost = |c: usize| {
            if c < cols {
                d[r * cols + c]
            } else {
                raw[r].get(c).map_or(0, |t| text_cost(t.trim()))
            }
        };
        // A row longer than the first keeps its cells past it as they are.
        // A cell's row is named by the groups set down the columns before
        // it in its record and by the row's own label beside them: at most
        // every column from the record's first to the last one spanning
        // down, and the one after it, joined by ` / `.
        let spans_down = |k: usize| {
            (r > n_header && flag(&e.merged_down, r * cols + k))
                || (r + 1 < n && flag(&e.merged_down, (r + 1) * cols + k))
        };
        let mut record = usize::MAX;
        let mut last_group = 0;
        let (mut names, mut joins) = (0u64, 0u64);
        for c in 0..raw[r].len() {
            let first = c - c % width;
            if first != record {
                record = first;
                (names, joins) = (0, 0);
                last_group = first;
                while last_group + 1 < first + width && spans_down(last_group) {
                    last_group += 1;
                }
            }
            if c > first && c - 1 <= last_group {
                if c - 1 > first {
                    joins += 1;
                }
                names = names.saturating_add(cost(c - 1));
            }
            // An empty cell is a node too, named by its labels as any
            // other: a form's blank rows, a row with a value missing.
            nodes += 1;
            filled += u64::from(raw[r].get(c).is_some_and(|t| !t.trim().is_empty()));
            let row_header = if c > first {
                names.saturating_add(slash.saturating_mul(joins))
            } else {
                0
            };
            let labels = column_label(c, restated)
                .saturating_add(row_header)
                .saturating_add(section_here);
            text = text.saturating_add(labels);
        }
    }
    let copies = Copies {
        cells: nodes.saturating_sub(filled),
        text,
        merged,
    };
    // What names the rows the next part carries on: the header restated
    // in force at the last row, read as the writer reads it, else the
    // part's own names.
    while nested_now.last().is_some_and(|&(end, _)| end < n - 1) {
        nested_now.pop();
    }
    let names_at_end = match nested_now.pop().map(|(_, s)| s).or(restated_now) {
        Some(s) => {
            let row = read_row(e, raw, top.as_deref(), s);
            let nested = stub_span_end(s).is_some();
            let names = (0..cols).map(|c| {
                let label = row.get(c).map_or("", |t| t.trim());
                if label.is_empty() || (nested && c == 0) {
                    return column_names.get(c).cloned().unwrap_or_default();
                }
                match (upper_names.get(c).map(|u| u.trim())).filter(|u| !u.is_empty()) {
                    Some(u) if u != label => format!("{u} / {label}"),
                    _ => label.to_string(),
                }
            });
            Arc::new(names.collect())
        }
        None => column_names.clone(),
    };
    // The last row, as the writer keeps it: its merges read, and a value
    // set across data columns copied into each ([`spread_across_columns`]).
    let s = n - 1;
    let mut last = read_row(e, raw, top.as_deref(), s);
    let set_apart = (e.sub_headers.iter().flatten())
        .chain(e.restated_headers.iter().flatten())
        .any(|&b| b == s);
    if let (Some(ml), Some(sl), false, true) = (
        left,
        e.spread_left.as_deref().filter(|m| m.len() == n * cols),
        set_apart || s < n_header,
        last.len() >= cols,
    ) {
        let row = vec![last[..cols].to_vec()];
        let spread = spread_across_columns(
            &row,
            &raw[s..],
            &column_names,
            0,
            Some(&ml[s * cols..]),
            Some(&sl[s * cols..]),
            &[],
        );
        if let Some(rows) = spread.rows {
            last[..cols].clone_from_slice(&rows[0]);
        }
    }
    // The band over a row past the last: this part's last, where it has
    // one, else the one carried in, unless a break of its own ends it.
    let band = if first_band < n {
        section
    } else if first_break <= n {
        0
    } else {
        band_before
    };
    let end = PartEnd {
        head,
        head_left,
        header_only: e.header_only(),
        names: names_at_end,
        last,
        band,
    };
    (copies, Some(end))
}

/// The header rows [`to_doco`] names a table's columns by
/// ([`column_headers`]): its first `n_header` rows, their merges read as
/// the writer reads them (`subs`, each row's band). Only the header rows
/// are copied.
///
/// A value merged down from the header into the rows below it is joined
/// from all its fragments, those below the header too. They are gathered
/// once per column into one row set under the header, which the value
/// runs into, rather than the rows below copied and the value repeated
/// into each: a `<th rowspan=20000>` of 300 KB made 6 GB of copies here,
/// before the budget, which counts them by cost alone, refused the table.
fn header_block(
    e: &Element,
    raw: &[Vec<String>],
    n_header: usize,
    subs: &[bool],
) -> Vec<Vec<String>> {
    let Some(cols) = raw.first().map(Vec::len).filter(|_| n_header > 0) else {
        return Vec::new();
    };
    let flag = |m: &Option<Vec<bool>>, i: usize| m.as_ref().and_then(|m| m.get(i)) == Some(&true);
    let k = n_header * cols;
    let mut head = raw[..n_header].to_vec();
    if e.merged_down.is_some() || e.merged_left.is_some() || e.sub_headers.is_some() {
        let mut continues_above: Vec<bool> = (0..k).map(|i| flag(&e.merged_down, i)).collect();
        let mut continues_left: Vec<bool> = (0..k).map(|i| flag(&e.merged_left, i)).collect();
        let mut full_width_row = subs[..n_header].to_vec();
        // Below the header, each column's run on from it, its fragments
        // joined as `denormalize` joins them: in one row, they join the
        // header's fragments into the same value.
        let mut below = vec![String::new(); cols];
        let mut runs_on = vec![false; cols];
        for (c, (tail, on)) in below.iter_mut().zip(&mut runs_on).enumerate() {
            let mut r = n_header;
            while r < raw.len() && flag(&e.merged_down, r * cols + c) {
                let t = raw[r].get(c).map_or("", |t| t.trim());
                if !t.is_empty() {
                    if !tail.is_empty() {
                        tail.push(' ');
                    }
                    tail.push_str(t);
                }
                *on = true;
                r += 1;
            }
        }
        if runs_on.iter().any(|&on| on) {
            head.push(below);
            continues_above.extend(runs_on);
            continues_left.extend(std::iter::repeat_n(false, cols));
            full_width_row.push(false);
        }
        let m = crate::merges::Merges {
            continues_above,
            continues_left,
            full_width_row,
        };
        crate::merges::denormalize(&mut head, &m);
        head.truncate(n_header);
    }
    head
}

/// Minimal tag stripper for model-arbitrated tables whose text is HTML.
fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                in_tag = true;
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
            }
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a node's IRI says it is: `{base_iri}-{kind}-{n}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Element,
    Section,
    Table,
    Cell,
    Link,
    Mailbox,
    Message,
    Signature,
    Notes,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Element => "element",
            Kind::Section => "section",
            Kind::Table => "table",
            Kind::Cell => "cell",
            Kind::Link => "link",
            Kind::Mailbox => "mailbox",
            Kind::Message => "message",
            Kind::Signature => "signature",
            Kind::Notes => "notes",
        }
    }
}

/// What the first walk of [`write_doco`] finds that a node cannot know when
/// it is made: what it contains, its header, and a signature's text, which
/// its elements give it after it. Nodes are numbered as they are made, the
/// number their IRI ends in.
///
/// A node is written before the nodes it contains (the body first, then
/// everything in it), so its `po:contains` must be known before they are
/// made. The first walk makes every node and keeps only this; the second
/// makes them again and writes each as soon as it is whole. A table's
/// cells are numbered one after the other, so its half million cells are
/// one run here, not half a million IRIs.
#[derive(Debug, Default)]
struct Plan {
    /// Each node's kind, by number: a child's IRI is written from it.
    kinds: Vec<Kind>,
    /// What each node contains, in order, as runs of consecutive numbers.
    children: HashMap<usize, Vec<std::ops::Range<usize>>>,
    /// The node each node holds as its header.
    headers: HashMap<usize, usize>,
    /// Each signature's text and the span it covers, set when it closes.
    signatures: HashMap<usize, (String, usize, usize)>,
}

impl Plan {
    /// How many nodes `parent` contains so far.
    fn child_count(&self, parent: usize) -> usize {
        self.children
            .get(&parent)
            .map_or(0, |runs| runs.iter().map(|r| r.len()).sum())
    }

    /// Put `child` among what `parent` contains at place `place` (its
    /// `place`th child, the rest after it), splitting the run it falls in:
    /// a slide's speaker notes go after its content, which other slides'
    /// content may already follow.
    fn insert_child(&mut self, parent: usize, place: usize, child: usize) {
        let runs = self.children.entry(parent).or_default();
        let mut seen = 0;
        for i in 0..runs.len() {
            let run = runs[i].clone();
            if place <= seen + run.len() {
                let cut = run.start + (place - seen);
                let mut parts = Vec::new();
                if cut > run.start {
                    parts.push(run.start..cut);
                }
                parts.push(child..child + 1);
                if cut < run.end {
                    parts.push(cut..run.end);
                }
                runs.splice(i..=i, parts);
                return;
            }
            seen += run.len();
        }
        runs.push(child..child + 1);
    }
}

/// `{base}{sep}{kind}-{n}`, as [`Emitter::mint`] makes it: see
/// [`DocoOptions::base_iri`].
fn iri(base: &str, kind: Kind, n: usize) -> String {
    let sep = if base.is_empty() || base.ends_with(['/', '#', ':']) {
        ""
    } else {
        "-"
    };
    format!("{base}{sep}{}-{n}", kind.name())
}

/// The DoCO document written as `serde_json::to_string_pretty` writes it,
/// a node at a time: `@context`, then each node of `@graph` as it comes.
struct GraphWriter<W: Write> {
    out: std::io::BufWriter<W>,
    nodes: usize,
}

/// `out` with `indent` written after each line break: a value pretty
/// printed on its own, set where the whole document would nest it. JSON
/// escapes a line break inside a string, so every one written is the
/// printer's own.
struct Indented<'a, W: Write> {
    out: &'a mut W,
    indent: &'static [u8],
}

impl<W: Write> Write for Indented<'_, W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut rest = buf;
        while let Some(i) = rest.iter().position(|&b| b == b'\n') {
            self.out.write_all(&rest[..=i])?;
            self.out.write_all(self.indent)?;
            rest = &rest[i + 1..];
        }
        self.out.write_all(rest)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

impl<W: Write> GraphWriter<W> {
    fn begin(out: W, context: &Value) -> std::io::Result<Self> {
        let mut out = std::io::BufWriter::with_capacity(1 << 16, out);
        out.write_all(b"{\n  \"@context\": ")?;
        let mut indented = Indented {
            out: &mut out,
            indent: b"  ",
        };
        serde_json::to_writer_pretty(&mut indented, context)?;
        out.write_all(b",\n  \"@graph\": [")?;
        Ok(Self { out, nodes: 0 })
    }

    fn node(&mut self, node: &impl Serialize) -> std::io::Result<()> {
        let sep: &[u8] = if self.nodes == 0 {
            b"\n    "
        } else {
            b",\n    "
        };
        self.out.write_all(sep)?;
        let mut indented = Indented {
            out: &mut self.out,
            indent: b"    ",
        };
        serde_json::to_writer_pretty(&mut indented, node)?;
        self.nodes += 1;
        Ok(())
    }

    fn end(mut self) -> std::io::Result<()> {
        let close: &[u8] = if self.nodes == 0 {
            b"]\n}"
        } else {
            b"\n  ]\n}"
        };
        self.out.write_all(close)?;
        self.out.flush()
    }
}

/// A node as it is written: its properties, with `po:contains` and
/// `doc:link` (held as placeholders, so they sort where the map puts them)
/// written from runs of numbers rather than built as arrays first: a
/// table's cells run to half a million, a line's links to 600,000.
struct NodeOut<'a> {
    props: &'a Map<String, Value>,
    contains: Contains<'a>,
    /// Its `doc:link`, held as a placeholder too: the link nodes after it.
    links: Contains<'a>,
}

impl Serialize for NodeOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.props.len()))?;
        for (k, v) in self.props {
            if k == "po:contains" {
                map.serialize_entry(k, &self.contains)?;
            } else if k == "doc:link" {
                map.serialize_entry(k, &self.links)?;
            } else {
                map.serialize_entry(k, v)?;
            }
        }
        map.end()
    }
}

/// The IRIs of a node's children, from their runs of numbers.
struct Contains<'a> {
    base: &'a str,
    kinds: &'a [Kind],
    runs: &'a [std::ops::Range<usize>],
}

impl Serialize for Contains<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let n = self.runs.iter().map(ExactSizeIterator::len).sum();
        let mut seq = s.serialize_seq(Some(n))?;
        for i in self.runs.iter().cloned().flatten() {
            seq.serialize_element(&iri(self.base, self.kinds[i], i))?;
        }
        seq.end()
    }
}

/// Builds the graph's nodes in the order they are written, on either walk
/// of [`write_doco`]: the first records the [`Plan`] and writes nothing,
/// the second writes each node once it is whole, with what the plan says it
/// contains.
struct Emitter<'a, W: Write> {
    opts: &'a DocoOptions,
    /// The nodes made and not yet written, from node `written` on. A node
    /// is whole once the element that made it is emitted (a cell, once it
    /// is made): nothing set later is set on the node itself.
    pending: Vec<Map<String, Value>>,
    written: usize,
    /// Where the second walk writes; `None` on the first.
    out: Option<GraphWriter<W>>,
    /// On the first walk, what the second needs; on the second, read.
    plan: Plan,
    /// The first walk keeping every node rather than dropping it once
    /// whole, for the tests' reference: the graph built whole.
    keep: bool,
    /// The `doc:Link` nodes each element not yet written names, by
    /// number: its `doc:link`.
    link_runs: HashMap<usize, std::ops::Range<usize>>,
    /// The element whose links [`Emitter::emit_links`] makes next, and
    /// where its text starts in the projection.
    links_due: Option<(usize, Option<usize>)>,
    /// The first node the second walk made otherwise than the first did
    /// ([`Emitter::mint`]).
    parted: Option<usize>,
    /// The most nodes held at once, for the tests.
    #[cfg(test)]
    most_held: usize,
    counter: usize,
    /// (id-index of open section, its level)
    open_sections: Vec<(usize, usize)>,
    /// The `doc:Message` node the current email message's elements go into.
    open_message: Option<usize>,
    /// The slide whose speaker notes are open, and their
    /// `doc:SpeakerNotes` node.
    open_notes: Option<(usize, usize)>,
    /// Each slide's own section, by its index: the one its first heading
    /// opens.
    slide_sections: HashMap<usize, usize>,
    /// Where each slide's content ends, by its index: the node holding it,
    /// its own section where it has one, and how many children that node
    /// had then. A slide's notes go there.
    slide_ends: HashMap<usize, (usize, usize)>,
    /// Notes put into each node so far, which move the places after them.
    notes_in: HashMap<usize, usize>,
    /// Each slide's node, by its index: its first section, or on the title
    /// slide the deck's title. A slide's notes point at it.
    slide_nodes: HashMap<usize, String>,
    /// `doc:Message` nodes by the id of the element that opened them, for
    /// an element that goes back to one.
    messages: HashMap<String, usize>,
    /// Each `doc:Message` node's `doc:from`, for the signatures in it: the
    /// message itself may be written by then.
    senders: HashMap<usize, Value>,
    /// The mailboxes minted with an address, in order, with their name and
    /// IRI, for a mailbox written with a name alone.
    addressed: Vec<(Option<String>, String)>,
    /// The `doc:Signature` the current elements go into, with its text so
    /// far and where that starts and ends in the projection.
    open_signature: Option<OpenSignature>,
    /// Mailbox IRIs by address (lower-cased), or by name for a mailbox
    /// written without one.
    mailboxes: HashMap<String, String>,
    /// Each table emitted so far, by element id, for a part that carries it
    /// on across a page break.
    tables: HashMap<String, TablePart>,
    /// Each paragraph's node, by element id, for a part that carries it on
    /// across a page break.
    paragraphs: HashMap<String, String>,
    /// The `doco:Figure` nodes made so far, by figure id, for a
    /// description of the figure read after them.
    figures: HashMap<String, Vec<String>>,
    body_idx: usize,
}

/// What a table's continuation takes from it: the node it links to, the
/// names of its columns, its header rows with which of their cells continue
/// the one to the left, its last row read whole, and how many data rows it
/// and the parts before it hold. And what names its last rows, for the rows
/// the page break carried on: the columns' names in force there (a header
/// restated partway down, where one is), and the band open over them, with
/// the label its last row holds alone where it does; and
/// the table's opening rows (its header and the rows over its first band,
/// as its first part sets them), which a later page may set again: shared
/// by every part of the table, not copied into each.
struct TablePart {
    iri: String,
    head: Vec<Vec<String>>,
    head_left: Vec<bool>,
    header_only: bool,
    last: Vec<String>,
    rows: usize,
    names_at_end: Vec<String>,
    band_at_end: Option<String>,
    lone_end: Option<String>,
    opening: std::rc::Rc<Vec<Vec<String>>>,
    page: usize,
    placed: bool,
}

impl<'a, W: Write> Emitter<'a, W> {
    fn new(opts: &'a DocoOptions, out: Option<GraphWriter<W>>, plan: Plan) -> Self {
        Emitter {
            opts,
            pending: Vec::new(),
            written: 0,
            out,
            plan,
            keep: false,
            link_runs: HashMap::new(),
            links_due: None,
            parted: None,
            #[cfg(test)]
            most_held: 0,
            counter: 0,
            open_sections: Vec::new(),
            open_message: None,
            messages: HashMap::new(),
            senders: HashMap::new(),
            addressed: Vec::new(),
            open_signature: None,
            mailboxes: HashMap::new(),
            tables: HashMap::new(),
            paragraphs: HashMap::new(),
            figures: HashMap::new(),
            open_notes: None,
            slide_sections: HashMap::new(),
            slide_ends: HashMap::new(),
            notes_in: HashMap::new(),
            slide_nodes: HashMap::new(),
            body_idx: 0,
        }
    }

    /// Whether this is the first walk, which plans and writes nothing.
    fn planning(&self) -> bool {
        self.out.is_none()
    }

    /// Whether this is the first walk, and it keeps no node: a node's
    /// properties are not needed, only that it is there.
    fn only_planning(&self) -> bool {
        self.planning() && !self.keep
    }

    /// Number the next node, of `kind`, returning its number and IRI. On
    /// the second walk, a node the first did not make, or made of another
    /// kind, is noted: the walks parted, and the next [`flush`](Self::flush)
    /// fails before a node is written with IRIs the plan does not hold.
    fn mint(&mut self, kind: Kind) -> (usize, String) {
        let n = self.counter;
        self.counter += 1;
        if self.planning() {
            self.plan.kinds.push(kind);
        } else if self.plan.kinds.get(n) != Some(&kind) {
            self.parted.get_or_insert(n);
        }
        (n, iri(&self.opts.base_iri, kind, n))
    }

    /// The error the walks parting is: a fault of the writer's, never of
    /// the document's.
    fn parted_error(n: usize) -> std::io::Error {
        std::io::Error::other(format!(
            "the DoCO writer's two walks parted at node {n}: the graph is not written"
        ))
    }

    /// The IRI node `idx`, of `kind`, was minted with.
    fn iri_of(&self, kind: Kind, idx: usize) -> String {
        iri(&self.opts.base_iri, kind, idx)
    }

    /// The properties of node `idx`, not written yet.
    fn at(&mut self, idx: usize) -> &mut Map<String, Value> {
        let i = idx
            .checked_sub(self.written)
            .expect("a DoCO node is set before it is written");
        &mut self.pending[i]
    }

    /// Create a node stamped with its source document, returning its index.
    fn node(&mut self, kind: Kind, doco_type: &str, tag: Option<&str>) -> usize {
        let idx = self.unstamped(kind, doco_type, tag);
        if let Some(doc_iri) = &self.opts.doc_iri {
            let stamp = json!({ "@id": doc_iri });
            self.at(idx).insert("doc:sourceDocument".into(), stamp);
        }
        idx
    }

    /// Create a node without the `doc:sourceDocument` stamp, for a node
    /// always reached through a stamped parent.
    fn unstamped(&mut self, kind: Kind, doco_type: &str, tag: Option<&str>) -> usize {
        let (idx, iri) = self.mint(kind);
        let mut m = Map::new();
        m.insert("@id".into(), Value::String(iri));
        m.insert("@type".into(), Value::String(doco_type.into()));
        if let Some(tag) = tag {
            m.insert("doc:xhtmlTag".into(), Value::String(tag.into()));
        }
        self.pending.push(m);
        #[cfg(test)]
        {
            self.most_held = self.most_held.max(self.pending.len());
        }
        idx
    }

    /// Attach `child` as `parent`'s header: DoCO's `po:containsAsHeader`,
    /// and `po:contains` too, so a query for everything a section holds
    /// needs no second property.
    fn attach_header(&mut self, parent: usize, child: usize) {
        if self.planning() {
            self.plan.headers.insert(parent, child);
        }
        self.attach(parent, child);
    }

    /// Record `child` as the next node `parent` contains: on the first
    /// walk, which the second writes it from.
    fn attach(&mut self, parent: usize, child: usize) {
        if !self.planning() {
            return;
        }
        let runs = self.plan.children.entry(parent).or_default();
        match runs.last_mut() {
            Some(run) if run.end == child => run.end += 1,
            _ => runs.push(child..child + 1),
        }
    }

    /// Write every node made so far, each whole by now; on the first walk,
    /// drop them (or, for the tests' reference, keep them).
    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(n) = self.parted {
            return Err(Self::parted_error(n));
        }
        let Some(out) = &mut self.out else {
            if !self.keep {
                self.written += self.pending.len();
                self.pending.clear();
                self.link_runs.clear();
            }
            return Ok(());
        };
        let base = &self.opts.base_iri;
        for (i, mut props) in self.pending.drain(..).enumerate() {
            let idx = self.written + i;
            if let Some(&h) = self.plan.headers.get(&idx) {
                let header = iri(base, self.plan.kinds[h], h);
                props.insert("po:containsAsHeader".into(), Value::String(header));
            }
            let runs = self.plan.children.get(&idx).map_or(&[][..], Vec::as_slice);
            if !runs.is_empty() {
                props.insert("po:contains".into(), Value::Null);
            }
            let links = self.link_runs.remove(&idx);
            let kinds = &self.plan.kinds;
            out.node(&NodeOut {
                props: &props,
                contains: Contains { base, kinds, runs },
                links: Contains {
                    base,
                    kinds,
                    runs: links.as_slice(),
                },
            })?;
        }
        self.written = self.counter;
        Ok(())
    }

    /// The open signature, else the innermost open section, else the open
    /// message, else the body.
    fn current_parent(&self) -> usize {
        if let Some((_, notes)) = self.open_notes {
            return notes;
        }
        self.open_signature
            .as_ref()
            .map(|s| s.node)
            .or(self.open_sections.last().map(|(i, _)| *i))
            .or(self.open_message)
            .unwrap_or(self.body_idx)
    }

    /// Open a `doc:Signature` in the current message, signed by its sender.
    ///
    /// A node of its own, holding the signature's elements, so a consumer
    /// can tell a place named in a signature from a place the message talks
    /// about, and keep it on `doc:signer`: the address under a name is that
    /// sender's office, not the office of the company the thread discusses.
    /// Note where slide `slide`'s content ends, once: in its own section
    /// where it opened one, else in the node its last element went into
    /// (the body, on a title slide), after what that node holds so far.
    /// Placed on the first walk, which plans what each node contains: the
    /// second has no use for it.
    fn end_slide(&mut self, slide: usize) {
        if !self.planning() || self.slide_ends.contains_key(&slide) {
            return;
        }
        let at = self
            .slide_sections
            .get(&slide)
            .copied()
            .unwrap_or_else(|| self.current_parent());
        let count = self.plan.child_count(at);
        self.slide_ends.insert(slide, (at, count));
    }

    /// Open the `doc:SpeakerNotes` of a deck's slide: what the presenter
    /// says over the slide. The slide holds them, after its own content:
    /// its section, or on a title slide the body, right after the slide's
    /// last element. Their text comes after every slide's in the text
    /// projection, so the body's offsets stay as they are without them;
    /// here alone the graph's order and the text's differ. They point at
    /// the slide's node too (`doc:notesFor`).
    fn open_notes(&mut self, slide: usize) {
        let idx = self.node(Kind::Notes, "doc:SpeakerNotes", Some("section"));
        self.at(idx).insert("doc:pageIndex".into(), json!(slide));
        if let Some(iri) = self.slide_nodes.get(&slide).cloned() {
            // A node reference written out, so the context every document
            // carries stays as it was.
            self.at(idx)
                .insert("doc:notesFor".into(), json!({ "@id": iri }));
        }
        // Placed among what the slide's node contains on the first walk,
        // whose plan the second writes.
        if self.planning() {
            let body = self.body_idx;
            let (at, end) = self
                .slide_ends
                .get(&slide)
                .copied()
                .unwrap_or_else(|| (body, self.plan.child_count(body)));
            let before = self.notes_in.entry(at).or_default();
            let place = (end + *before).min(self.plan.child_count(at));
            *before += 1;
            self.plan.insert_child(at, place, idx);
        }
        self.open_notes = Some((slide, idx));
    }

    fn open_signature(&mut self) {
        let parent = self.open_message.unwrap_or_else(|| self.current_parent());
        let idx = self.node(Kind::Signature, "doc:Signature", None);
        if let Some(from) = self
            .open_message
            .and_then(|m| self.senders.get(&m).cloned())
        {
            self.at(idx).insert("doc:signer".into(), from);
        }
        // Its text is its elements', which come after it: the first walk
        // found it.
        if let Some((text, start, end)) = self.plan.signatures.get(&idx).cloned() {
            self.set_text(idx, &text);
            self.set_offsets(idx, start, end);
        }
        self.attach(parent, idx);
        self.open_signature = Some(OpenSignature {
            node: idx,
            text: String::new(),
            span: None,
        });
    }

    /// Close the open signature, giving it the span its elements cover: on
    /// the first walk, recorded for the second, which writes the signature
    /// before its elements.
    fn close_signature(&mut self) {
        let Some(sig) = self.open_signature.take() else {
            return;
        };
        let (Some((start, end)), true) = (sig.span, self.planning()) else {
            return;
        };
        if self.keep {
            self.set_text(sig.node, &sig.text);
            self.set_offsets(sig.node, start, end);
        }
        self.plan
            .signatures
            .insert(sig.node, (sig.text, start, end));
    }

    /// Go on with the `doc:Message` the element `opener` opened.
    fn resume_message(&mut self, opener: &str) {
        if let Some(&idx) = self.messages.get(opener) {
            self.open_sections.clear();
            self.open_message = Some(idx);
        }
    }

    /// Mint a `doc:Mailbox` node for every sender and recipient in the
    /// document, one per address.
    ///
    /// A node rather than a string on the message, so that a person can be
    /// found by address: every message they sent or received in this
    /// document points at the same node, and `doc:address` is the value a
    /// contact record joins on. Minted per document, like every other node
    /// here, so re-extracting one document never touches another's. A
    /// mailbox written with a name alone, as a quoted Outlook header often
    /// is, joins the addressed mailbox of the same name when there is one.
    fn register_mailboxes(&mut self, elements: &[Element]) {
        let all: Vec<Mailbox> = elements
            .iter()
            .filter_map(|e| e.message.as_deref())
            .flat_map(|m| m.from.iter().chain(&m.to).chain(&m.cc).chain(&m.bcc))
            .cloned()
            .collect();
        let (addressed, named): (Vec<&Mailbox>, Vec<&Mailbox>) =
            all.iter().partition(|m| m.address.is_some());
        for m in addressed.into_iter().chain(named) {
            let key = mailbox_key(m);
            if key.is_empty() || self.mailboxes.contains_key(&key) {
                continue;
            }
            if m.address.is_none() {
                if let Some(iri) = m.name.as_deref().and_then(|n| self.mailbox_by_name(n)) {
                    self.mailboxes.insert(key, iri);
                    continue;
                }
            }
            let idx = self.node(Kind::Mailbox, "doc:Mailbox", None);
            if let Some(a) = &m.address {
                self.at(idx)
                    .insert("doc:address".into(), Value::String(a.clone()));
            }
            if let Some(n) = &m.name {
                self.at(idx)
                    .insert("doc:name".into(), Value::String(n.clone()));
            }
            let iri = self.iri_of(Kind::Mailbox, idx);
            if m.address.is_some() {
                self.addressed.push((m.name.clone(), iri.clone()));
            }
            self.mailboxes.insert(key, iri);
        }
    }

    /// The first mailbox minted with an address under `name`, any case.
    fn mailbox_by_name(&self, name: &str) -> Option<String> {
        self.addressed
            .iter()
            .find(|(n, _)| n.as_deref().is_some_and(|v| v.eq_ignore_ascii_case(name)))
            .map(|(_, iri)| iri.clone())
    }

    /// Open a `doc:Message` for an element that starts one, and describe it.
    ///
    /// Messages sit side by side under the body, in reading order, rather
    /// than nested the way the quoting nests them: a thread is a sequence
    /// of messages, each by its own sender, and "everything Ada wrote" is
    /// then one step from each of them. Sections a message's own headings
    /// open stay inside it.
    fn open_message(&mut self, m: &Message, opener: &str) {
        self.open_sections.clear();
        let idx = self.node(Kind::Message, "doc:Message", None);
        self.messages.insert(opener.to_string(), idx);
        for (key, boxes) in [
            ("doc:from", &m.from),
            ("doc:to", &m.to),
            ("doc:cc", &m.cc),
            ("doc:bcc", &m.bcc),
        ] {
            let iris: Vec<Value> = boxes
                .iter()
                .filter_map(|b| self.mailboxes.get(&mailbox_key(b)).cloned())
                .map(Value::String)
                .collect();
            if !iris.is_empty() {
                if key == "doc:from" {
                    self.senders.insert(idx, Value::Array(iris.clone()));
                }
                self.at(idx).insert(key.into(), Value::Array(iris));
            }
        }
        if let Some(d) = &m.date {
            if let Some(d) = date_time(d) {
                self.at(idx).insert("doc:sentAt".into(), d);
            }
        }
        if let Some(s) = &m.subject {
            self.at(idx)
                .insert("doc:subject".into(), Value::String(s.clone()));
        }
        if let Some(id) = &m.message_id {
            self.at(idx)
                .insert("doc:messageId".into(), Value::String(id.clone()));
        }
        for (key, ids) in [
            ("doc:inReplyTo", &m.in_reply_to),
            ("doc:references", &m.references),
        ] {
            if !ids.is_empty() {
                self.at(idx).insert(key.into(), json!(ids));
            }
        }
        if m.quoted {
            self.at(idx).insert("doc:quoted".into(), Value::Bool(true));
        }
        let body = self.body_idx;
        self.attach(body, idx);
        self.open_message = Some(idx);
    }

    /// Give a node its text: `text` is its slice of the projection, and
    /// `nif:isString` carries it verbatim, so it equals what the node's
    /// offsets cut from [`to_text`]. A table whose first cell is empty
    /// starts with a tab there, and trimming it would put the string one
    /// character off its own offsets. Only the display label is trimmed.
    fn set_text(&mut self, idx: usize, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        self.at(idx)
            .insert("nif:isString".into(), Value::String(text.into()));
        let label: String = if trimmed.chars().count() > LABEL_MAX_CHARS {
            let mut l: String = trimmed.chars().take(LABEL_MAX_CHARS).collect();
            l.push('\u{2026}');
            l
        } else {
            trimmed.into()
        };
        self.at(idx)
            .insert("rdfs:label".into(), Value::String(label));
    }

    fn set_provenance(&mut self, idx: usize, e: &Element) {
        self.at(idx).insert("doc:pageIndex".into(), json!(e.page));
        // Only sources with layout carry a box. Emitting zeros for the rest
        // would hand every consumer a real-looking position.
        if let Some(b) = e.bbox {
            self.at(idx).insert(
                "doc:bbox".into(),
                Value::String(format!("{:.2},{:.2},{:.2},{:.2}", b.x0, b.y0, b.x1, b.y1)),
            );
        }
        self.at(idx)
            .insert("doc:evidence".into(), Value::String(e.evidence.into()));
        // A recording places an element in time rather than on a page.
        // Plain integers, so "what was said between minute 4 and 5" is a
        // numeric comparison in any query language. Speech, text on the
        // screen and a description of a shot carry the same two; speech is
        // told by its speaker where it has one, text on the screen by
        // `doc:onScreen`, a description by its class.
        if let Some(s) = e.turn.as_ref().and_then(|t| t.speaker.as_ref()) {
            self.at(idx)
                .insert("doc:speaker".into(), Value::String(s.clone()));
        }
        if let Some(t) = e.time_span() {
            self.at(idx).insert("doc:startMs".into(), json!(t.start_ms));
            self.at(idx).insert("doc:endMs".into(), json!(t.end_ms));
        }
        if e.on_screen {
            self.at(idx)
                .insert("doc:onScreen".into(), Value::Bool(true));
        }
        // A record places an element in one of its fields.
        if let Some(path) = &e.source_path {
            self.at(idx)
                .insert("doc:sourcePath".into(), Value::String(path.clone()));
        }
        if let Some(field) = &e.source_field {
            self.at(idx)
                .insert("doc:sourceField".into(), Value::String(field.clone()));
        }
        // And in the occurrence of the group the field is in: the same
        // for every notation, where the path is not.
        if let Some(g) = &e.group {
            self.at(idx)
                .insert("doc:groupName".into(), Value::String(g.name.clone()));
            self.at(idx)
                .insert("doc:position".into(), Value::String(g.position.clone()));
        }
        // A track's turn or section, by the segments it was read from and
        // its place in the track. Two properties and not one list: a JSON-LD
        // array is a set, and would not say which segment is the first.
        if let Some(t) = &e.track_span {
            self.at(idx)
                .insert("doc:firstSegment".into(), json!(t.first_segment));
            self.at(idx)
                .insert("doc:lastSegment".into(), json!(t.last_segment));
            self.at(idx)
                .insert("doc:trackOrdinal".into(), json!(t.ordinal));
        }
    }

    fn set_offsets(&mut self, idx: usize, start: usize, end: usize) {
        self.at(idx).insert("nif:beginIndex".into(), json!(start));
        self.at(idx).insert("nif:endIndex".into(), json!(end));
    }

    /// Reference from element `idx` a `doc:Link` node per link on it,
    /// made by [`Emitter::emit_links`] once the element is whole.
    ///
    /// A node rather than a property on the element, because an element can
    /// carry several links and each one has its own anchor: flattening them
    /// onto the element would leave a consumer with a set of targets and no
    /// way to tell which words point where.
    ///
    /// The link nodes are numbered right after the element's own, so the
    /// element names them before they are made: `doc:link` is held as a
    /// placeholder and written from their run of numbers, as `po:contains`
    /// is. An element of 600,000 links holds none of their nodes.
    fn set_links(&mut self, idx: usize, e: &Element, text_start: Option<usize>) {
        let n = e.links.as_ref().map_or(0, Vec::len);
        if n == 0 {
            return;
        }
        self.at(idx).insert("doc:link".into(), Value::Null);
        let first = self.counter;
        self.link_runs.insert(idx, first..first + n);
        self.links_due = Some((idx, text_start));
    }

    /// Make the `doc:Link` nodes [`Emitter::set_links`] named for `e`, once
    /// the element is written, each written once made.
    ///
    /// Anchor offsets land in the same space as every other offset in the
    /// graph — characters into the text projection — so the interval lookup
    /// that finds an entity mention finds a link anchor too. `text_start` is
    /// where this element's text begins in that projection; where the
    /// projection is not the element's own text (a table, whose cells are
    /// joined with tabs) it is `None`, and the link is emitted without
    /// offsets rather than with wrong ones.
    fn emit_links(&mut self, e: &Element) -> std::io::Result<()> {
        let Some((idx, text_start)) = self.links_due.take() else {
            return Ok(());
        };
        let links = e.links.as_deref().unwrap_or_default();
        debug_assert_eq!(
            self.link_runs.get(&idx).map(|r| r.start),
            Some(self.counter)
        );
        self.flush()?;
        // The projection trims the element's text, so offsets into it have
        // to trim with it.
        let lead = e.text.chars().take_while(|c| c.is_whitespace()).count();
        // Where each anchor's first and last characters start, found in one
        // walk of the text: skipping to each anchor is quadratic in an
        // element of many links (600,000 on one line), and where every
        // character starts is eight bytes a character.
        let mut wanted: Vec<usize> = (links.iter().filter_map(Link::span))
            .flat_map(|(b, end)| [b, end.max(b)])
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        let mut bytes = Vec::with_capacity(wanted.len());
        let mut chars = e.text.char_indices().map(|(i, _)| i).enumerate();
        for &c in &wanted {
            let byte = chars.by_ref().find(|&(k, _)| k == c).map(|(_, i)| i);
            // Past the text, its end.
            bytes.push(byte.unwrap_or(e.text.len()));
            if byte.is_none() {
                break;
            }
        }
        bytes.resize(wanted.len(), e.text.len());
        let at = |c: usize| bytes[wanted.binary_search(&c).unwrap_or_default()];
        for l in links {
            let node = self.node(Kind::Link, "doc:Link", None);
            match &l.target {
                // A literal, not a node: every directory of every address
                // a corpus links to would otherwise become a namespace in
                // the store, and which ones is up to the documents.
                Target::Uri { uri } => {
                    self.at(node).insert(
                        "doc:linkTarget".into(),
                        json!({ "@value": uri, "@type": "xsd:anyURI" }),
                    );
                }
                Target::Page { page } => {
                    self.at(node).insert("doc:linkPage".into(), json!(page));
                }
            }
            if let (Some(start), Some((b, end))) = (text_start, l.span()) {
                if b >= lead {
                    self.set_offsets(node, start + b - lead, start + end - lead);
                    let anchor = e.text[at(b)..at(end.max(b))].to_string();
                    self.at(node)
                        .insert("nif:isString".into(), Value::String(anchor));
                }
            }
            self.flush()?;
        }
        Ok(())
    }
}

/// A signature being emitted: its node, the projection text of its elements
/// so far, and the span that text covers.
struct OpenSignature {
    node: usize,
    text: String,
    span: Option<(usize, usize)>,
}

/// The key a mailbox is minted under: its address, case folded, or its name
/// where it has no address.
fn mailbox_key(m: &Mailbox) -> String {
    match (&m.address, &m.name) {
        (Some(a), _) => a.to_lowercase(),
        (None, Some(n)) => format!("name:{}", n.to_lowercase()),
        (None, None) => String::new(),
    }
}

/// An ISO 8601 timestamp as a typed literal, so a store compares it as a
/// time rather than a string. A bare date is an `xsd:date`. `None` for one
/// that is not a real date: typed, it would fail the whole insert.
fn date_time(v: &str) -> Option<Value> {
    let (ty, v) = crate::xsd_temporal(v).filter(|(ty, _)| *ty != "xsd:time")?;
    Some(json!({ "@value": v, "@type": ty }))
}

/// The DoCO JSON-LD graph of `elements`, as one string: what
/// [`write_doco`] writes, made in memory. A document of many table cells
/// is written rather than held: see [`write_doco`].
pub fn to_doco(elements: &[Element], opts: &DocoOptions) -> String {
    let mut out = Vec::new();
    write_doco(elements, opts, &mut out).expect("writing into memory does not fail");
    String::from_utf8(out).expect("JSON is written as UTF-8")
}

/// Write the DoCO JSON-LD graph of `elements` to `out`, a node at a time,
/// byte for byte what [`to_doco`] returns. `out` is buffered here.
///
/// The graph is never held whole: a table's cells are most of a large
/// document's graph, half a million nodes for a table of half a million
/// cells, each with its labels, and held they took 3 KB a cell. Each node
/// is written once it is whole, so what is held is the elements, the state
/// the walk carries (the sections open, a table's column names, the IRIs of
/// the mailboxes) and, for each node, its kind and what it contains.
///
/// The elements are walked twice. A node is written before the nodes it
/// contains, the body first, a table before its cells, so what it contains
/// must be known before they are made: the first walk finds it and writes
/// nothing, the second writes.
pub fn write_doco<W: Write>(
    elements: &[Element],
    opts: &DocoOptions,
    out: W,
) -> std::io::Result<()> {
    let mut first = Emitter::<std::io::Sink>::new(opts, None, Plan::default());
    walk(&mut first, elements)?;
    let out = GraphWriter::begin(out, &context())?;
    let mut second = Emitter::new(opts, Some(out), first.plan);
    walk(&mut second, elements)?;
    second.flush()?;
    // Every node the first walk planned made again, and no other.
    if second.counter != second.plan.kinds.len() {
        return Err(Emitter::<W>::parted_error(
            second.counter.min(second.plan.kinds.len()),
        ));
    }
    match second.out.take() {
        Some(out) => out.end(),
        None => unreachable!("the second walk writes"),
    }
}

/// The graph's `@context`.
fn context() -> Value {
    json!({
        "doco": "http://purl.org/spar/doco/",
        "po": "http://www.essepuntato.it/2008/12/pattern#",
        "rdfs": "http://www.w3.org/2000/01/rdf-schema#",
        "nif": "http://persistence.uni-leipzig.org/nlp2rdf/ontologies/nif-core#",
        "doc": "https://ns.flur.ee/doc#",
        "dcterms": "http://purl.org/dc/terms/",
        "foaf": "http://xmlns.com/foaf/0.1/",
        "xsd": "http://www.w3.org/2001/XMLSchema#",
        // Containment edges must ingest as IRI references, not literals.
        "po:contains": { "@type": "@id" },
        "po:containsAsHeader": { "@type": "@id" },
        // A link's anchor is a node of the graph. Its target is an
        // `xsd:anyURI` literal on that node.
        "doc:link": { "@type": "@id" },
        // A message's sender and recipients, and a signature's signer,
        // are the graph's mailbox nodes.
        "doc:from": { "@type": "@id" },
        "doc:to": { "@type": "@id" },
        "doc:cc": { "@type": "@id" },
        "doc:bcc": { "@type": "@id" },
        "doc:signer": { "@type": "@id" },
        // A table carried on from the page before names the part it
        // carries on.
        "doc:continues": { "@type": "@id" },
    })
}

/// One walk of `elements`, making the graph's nodes in order: the document,
/// its body, the mailboxes, then each element's.
fn walk<W: Write>(em: &mut Emitter<'_, W>, elements: &[Element]) -> std::io::Result<()> {
    let opts = em.opts;
    // FOAF's document class: DoCO roots its own examples in a FaBiO
    // bibliographic class, which a spreadsheet or an email is not.
    let doc_idx = em.node(Kind::Element, "foaf:Document", Some("html"));
    if let Some(h) = &opts.sha256 {
        em.at(doc_idx)
            .insert("doc:sha256".into(), Value::String(h.clone()));
    }
    if let Some(n) = &opts.source_name {
        em.at(doc_idx)
            .insert("doc:sourceName".into(), Value::String(n.clone()));
    }
    if !opts.running_text.is_empty() {
        em.at(doc_idx).insert(
            "doc:runningText".into(),
            json!({ "@type": "@json", "@value": opts.running_text }),
        );
    }
    if !opts.unread.is_empty() {
        em.at(doc_idx).insert(
            "doc:unreadPages".into(),
            json!({ "@type": "@json", "@value": opts.unread }),
        );
    }
    if !opts.warnings.is_empty() {
        em.at(doc_idx).insert(
            "doc:parseWarnings".into(),
            json!({ "@type": "@json", "@value": opts.warnings }),
        );
    }
    if !opts.unread_regions.is_empty() {
        em.at(doc_idx).insert(
            "doc:unreadRegions".into(),
            json!({ "@type": "@json", "@value": opts.unread_regions }),
        );
    }
    if !opts.unread_images.is_empty() {
        em.at(doc_idx).insert(
            "doc:unreadImages".into(),
            json!({ "@type": "@json", "@value": opts.unread_images }),
        );
    }
    if !opts.ocr_readings.is_empty() {
        // A JSON literal, as the unread pages are: facts about how the
        // document was read, not things a graph should grow edges to.
        em.at(doc_idx).insert(
            "doc:ocrReadings".into(),
            json!({ "@type": "@json", "@value": opts.ocr_readings }),
        );
    }
    // As the OCR readings are: how the descriptions came to be written,
    // beside the description nodes that hold them. A reading dropped made
    // none: that is about the run, which `Notes::summary` says, and would
    // stay in a graph as if it were about the document.
    let taken: Vec<_> = (opts.description_readings.iter())
        .filter(|r| r.dropped.is_none())
        .collect();
    if !taken.is_empty() {
        em.at(doc_idx).insert(
            "doc:descriptionReadings".into(),
            json!({ "@type": "@json", "@value": taken }),
        );
    }
    if !opts.transcription_readings.is_empty() {
        // As the description readings are: how the recording's turns, its
        // text on the screen and its shots came to be written.
        em.at(doc_idx).insert(
            "doc:transcriptionReadings".into(),
            json!({ "@type": "@json", "@value": opts.transcription_readings }),
        );
    }
    if !opts.subtitle_readings.is_empty() {
        // As the transcription readings are: where the recording's turns
        // came from, when no model heard them.
        em.at(doc_idx).insert(
            "doc:subtitleReadings".into(),
            json!({ "@type": "@json", "@value": opts.subtitle_readings }),
        );
    }
    if !opts.frame_readings.is_empty() {
        // As the transcription readings are: where the frames, figures of
        // the recording, came from.
        em.at(doc_idx).insert(
            "doc:frameReadings".into(),
            json!({ "@type": "@json", "@value": opts.frame_readings }),
        );
    }
    if !opts.pages.is_empty() {
        // A JSON literal rather than a node per page: these are the page's
        // measurements, not things a graph should grow edges to.
        em.at(doc_idx).insert(
            "doc:pages".into(),
            json!({ "@type": "@json", "@value": opts.pages }),
        );
    }
    let info = &opts.info;
    if let Some(t) = &info.title {
        em.at(doc_idx)
            .insert("dcterms:title".into(), Value::String(t.clone()));
    }
    if !info.creators.is_empty() {
        em.at(doc_idx)
            .insert("dcterms:creator".into(), json!(info.creators));
    }
    for (key, value) in [
        ("dcterms:created", &info.created),
        ("dcterms:modified", &info.modified),
    ] {
        if let Some(v) = value {
            if let Some(v) = date_time(v) {
                em.at(doc_idx).insert(key.into(), v);
            }
        }
    }
    // A record's notation and what it says it is: evidence of the kind of
    // record the document was read from, for a consumer choosing a mapping.
    for (key, value) in [
        ("doc:recordSyntax", &info.record_syntax),
        ("doc:recordRoot", &info.record_root),
    ] {
        if let Some(v) = value {
            em.at(doc_idx).insert(key.into(), Value::String(v.clone()));
        }
    }
    if !opts.attachments.is_empty() {
        em.at(doc_idx).insert(
            "doc:attachments".into(),
            json!({ "@type": "@json", "@value": opts.attachments }),
        );
    }
    let body_idx = em.node(Kind::Element, "doco:BodyMatter", Some("body"));
    em.body_idx = body_idx;
    em.attach(doc_idx, body_idx);
    em.register_mailboxes(elements);

    // Where each element's text sits in the `to_text` projection.
    let mut spans: Vec<Option<(usize, usize)>> = vec![None; elements.len()];
    // Whether each element carries on the paragraph the projection read just
    // before it, as one paragraph a page break cut.
    let mut carried = vec![false; elements.len()];
    let mut prev: Option<&Element> = None;
    for p in projection(elements) {
        spans[p.index] = Some((p.begin, p.end));
        carried[p.index] = prev.is_some_and(|q| crate::join::continues_paragraph(q, p.element));
        prev = Some(p.element);
    }

    // The lists open here, outermost first: each list's node, its items'
    // depth, and its last item, which holds a list one deeper.
    let mut open_lists: Vec<(usize, usize, Option<usize>)> = Vec::new();
    let mut titled = false;
    // The slide the elements so far belong to: a deck's notes go where its
    // content ends.
    let notes = elements.iter().any(|e| e.notes_for.is_some());
    let mut slide: Option<usize> = None;
    for (i, (e, &span)) in elements.iter().zip(&spans).enumerate() {
        if !open_lists.is_empty() && e.kind != "doc:ListItem" && !counted_across(elements, i) {
            open_lists.clear();
        }
        if notes && e.notes_for.is_none() && slide != Some(e.page) {
            if let Some(s) = slide {
                em.end_slide(s);
            }
            slide = Some(e.page);
        }
        if let Some(of) = e.notes_for {
            if let Some(s) = slide.take() {
                em.end_slide(s);
            }
            if em.open_notes.map(|(s, _)| s) != Some(of) {
                open_lists.clear();
                em.close_signature();
                em.open_sections.clear();
                em.open_notes(of);
            }
        }
        if let Some(m) = &e.message {
            open_lists.clear();
            em.close_signature();
            em.open_message(m, &e.id);
        } else if let Some(opener) = &e.resumes {
            open_lists.clear();
            em.close_signature();
            em.resume_message(opener);
        }
        if e.signature != em.open_signature.is_some() {
            open_lists.clear();
            if e.signature {
                em.open_signature();
            } else {
                em.close_signature();
            }
        }
        match e.kind.as_str() {
            // The title the file declares for itself is the document's
            // header. A document has one; a second reads as a top-level
            // heading.
            "doco:Title" if !titled => {
                titled = true;
                let title = em.node(Kind::Element, "doco:Title", Some("h1"));
                let text = projection_text(e);
                em.set_text(title, &text);
                em.set_provenance(title, e);
                if let Some((s, t)) = span {
                    em.set_offsets(title, s, t);
                }
                let start = span.map(|(s, _)| s);
                em.set_links(title, e, start);
                em.attach_header(doc_idx, title);
                let iri = em.iri_of(Kind::Element, title);
                em.slide_nodes.entry(e.page).or_insert(iri);
            }
            // A heading that governs nothing (a record field's) stands
            // where it is read, in the section open there.
            "doco:SectionTitle" | "doco:Title" if e.in_place => {
                let level = match e.kind.as_str() {
                    "doco:Title" => 1,
                    _ => e.level.unwrap_or(1).clamp(1, 6),
                };
                let parent = em.current_parent();
                let title = em.node(
                    Kind::Element,
                    "doco:SectionTitle",
                    Some(&format!("h{level}")),
                );
                let text = projection_text(e);
                em.set_text(title, &text);
                em.set_provenance(title, e);
                if let Some((s, t)) = span {
                    em.set_offsets(title, s, t);
                }
                let start = span.map(|(s, _)| s);
                em.set_links(title, e, start);
                em.attach(parent, title);
                let iri = em.iri_of(Kind::Element, title);
                em.slide_nodes.entry(e.page).or_insert(iri);
            }
            "doco:SectionTitle" | "doco:Title" => {
                let level = match e.kind.as_str() {
                    "doco:Title" => 1,
                    _ => e.level.unwrap_or(1).clamp(1, 6),
                };
                while em.open_sections.last().is_some_and(|(_, l)| *l >= level) {
                    em.open_sections.pop();
                }
                let parent = em.current_parent();
                let section = em.node(Kind::Section, "doco:Section", None);
                em.at(section)
                    .insert("doc:sectionLevel".into(), json!(level));
                em.attach(parent, section);

                let title = em.node(
                    Kind::Element,
                    "doco:SectionTitle",
                    Some(&format!("h{level}")),
                );
                let text = projection_text(e);
                em.set_text(title, &text);
                em.set_provenance(title, e);
                if let Some((s, t)) = span {
                    em.set_offsets(title, s, t);
                }
                let start = span.map(|(s, _)| s);
                em.set_links(title, e, start);
                em.attach_header(section, title);
                em.open_sections.push((section, level));
                let iri = em.iri_of(Kind::Section, section);
                em.slide_nodes.entry(e.page).or_insert(iri);
                if notes && e.notes_for.is_none() {
                    em.slide_sections.entry(e.page).or_insert(section);
                }
            }
            "doc:ListItem" => {
                // Close the lists deeper than the item. The outermost takes
                // the shallowest depth it holds, so a run that opens deep
                // and comes back out stays one list.
                let d = e.depth;
                while open_lists.len() > 1 && open_lists.last().is_some_and(|l| l.1 > d) {
                    open_lists.pop();
                }
                if let [outer] = open_lists.as_mut_slice() {
                    outer.1 = outer.1.min(d);
                }
                let list = match open_lists.last() {
                    Some(&(l, depth, last)) if depth == d || last.is_none() => l,
                    // One deeper: a list inside the item before.
                    Some(&(_, _, Some(parent))) => {
                        let l = em.node(Kind::Element, "doco:List", Some("ul"));
                        em.attach(parent, l);
                        open_lists.push((l, d, None));
                        l
                    }
                    _ => {
                        let parent = em.current_parent();
                        let l = em.node(Kind::Element, "doco:List", Some("ul"));
                        em.attach(parent, l);
                        open_lists.push((l, d, None));
                        l
                    }
                };
                // A list item is the block it holds, a paragraph; being
                // contained by the list is what makes it a member.
                let item = em.node(Kind::Element, "doco:Paragraph", Some("li"));
                let text = projection_text(e);
                em.set_text(item, &text);
                em.set_provenance(item, e);
                if let Some((s, t)) = span {
                    em.set_offsets(item, s, t);
                }
                let start = span.map(|(s, _)| s);
                em.set_links(item, e, start);
                em.attach(list, item);
                if let Some(open) = open_lists.last_mut() {
                    open.2 = Some(item);
                }
            }
            "doco:Table" => {
                let parent = em.current_parent();
                let table = em.node(Kind::Table, "doco:Table", Some("table"));
                let text = projection_text(e);
                em.set_text(table, &text);
                em.set_provenance(table, e);
                if let Some((s, t)) = span {
                    em.set_offsets(table, s, t);
                }
                let table_start = span.map(|(s, _)| s);
                // A table's projection joins cells with tabs, so an anchor
                // offset into the element's own text indexes nothing here.
                em.set_links(table, e, None);
                em.attach(parent, table);
                // A part carried on from the page before is that table's
                // rows: it links to the part it carries on, its columns are
                // the ones that part's header names, and its rows number on
                // from that part's. Only where the columns line up.
                let ncols = e.cells.as_ref().and_then(|r| r.first()).map(Vec::len);
                let earlier = e
                    .continues
                    .as_ref()
                    .and_then(|id| em.tables.get(id))
                    .filter(|p| Some(p.last.len()) == ncols);
                let (
                    continues,
                    header_before,
                    last_before,
                    rows_before,
                    head_before,
                    band_before,
                    opening_before,
                    lone_before,
                ) = match earlier {
                    Some(p) => (
                        Some(p.iri.clone()),
                        Some(p.names_at_end.clone()),
                        Some(p.last.clone()),
                        p.rows,
                        Some((p.head.clone(), p.head_left.clone(), p.header_only)),
                        // A part split from the one before on the same page
                        // was parted at the table's own rule or gap, which
                        // closes the band over it as a blank row does: the
                        // band carries over a page break only. Parts the
                        // page does not place (HTML's, all page 0) are linked
                        // by their reader at a page break only.
                        p.band_at_end
                            .clone()
                            .filter(|_| p.page < e.page || !(p.placed && e.bbox.is_some())),
                        Some(p.opening.clone()),
                        p.lone_end.clone(),
                    ),
                    None => (None, None, None, 0, None, None, None, None),
                };
                if let Some(iri) = continues {
                    em.at(table)
                        .insert("doc:continues".into(), Value::String(iri));
                }
                // The table is whole: its links come next, then its cells.
                em.emit_links(e)?;

                // Cell entities: data rows index from 0 below the measured
                // header (`header_rows` — absent means undetected, treated
                // as the presumed single header row). A column's name is its
                // header path (`column_headers`): the one header row's label,
                // or, under a stacked header, the banner over it and the
                // label under that. Empty cells are not materialised.
                if let Some(raw_rows) = &e.cells {
                    // Where each raw cell's text sits inside the table's
                    // projection block — the anchor for per-cell offsets.
                    let projected = projected_cells(e).unwrap_or_else(|| raw_rows.clone());
                    let cell_spans = table_projection(&projected).1;
                    // Each cell becomes an entity that must describe itself,
                    // so merged values are filled down here — a cell blanked
                    // by the rowspan convention would otherwise lose its row
                    // context entirely.
                    let mut rows = raw_rows.clone();
                    // A cell the page break cut: empty at the top of a part
                    // with no header of its own, and spanning down or
                    // labelling the row (its first cell, beside values),
                    // its value is above the break.
                    if let (Some(last), Some(0)) = (&last_before, e.header_rows) {
                        let n = last.len();
                        let spans = |c: usize| {
                            e.merged_down.as_ref().and_then(|m| m.get(n + c)) == Some(&true)
                        };
                        let labels = rows[0].iter().skip(1).any(|t| !t.trim().is_empty());
                        for (c, value) in last.iter().enumerate() {
                            if rows[0][c].trim().is_empty() && (spans(c) || (c == 0 && labels)) {
                                rows[0][c] = value.clone();
                            }
                        }
                    }
                    if e.merged_down.is_some() || e.merged_left.is_some() || e.sub_headers.is_some()
                    {
                        let ncols = rows.first().map(Vec::len).unwrap_or(0);
                        let m = crate::merges::Merges {
                            continues_above: e
                                .merged_down
                                .clone()
                                .unwrap_or_else(|| vec![false; rows.len() * ncols]),
                            continues_left: e
                                .merged_left
                                .clone()
                                .unwrap_or_else(|| vec![false; rows.len() * ncols]),
                            full_width_row: e.sub_header_rows(rows.len()),
                        };
                        crate::merges::denormalize(&mut rows, &m);
                    }
                    let rows = &rows;
                    let n_header = e.header_rows.unwrap_or(1).min(rows.len());
                    let ncols = rows.first().map(Vec::len).unwrap_or(0);
                    let own_left = e
                        .merged_left
                        .clone()
                        .filter(|m| m.len() == rows.len() * ncols)
                        .unwrap_or_else(|| vec![false; rows.len() * ncols]);
                    let own_head = (
                        rows[..n_header].to_vec(),
                        own_left[..n_header * ncols].to_vec(),
                    );
                    // The header block: this part's own, the earlier part's
                    // where this one has none, or both where the break fell
                    // inside it (the earlier part is nothing but header).
                    let (head, head_left, header) = match head_before {
                        Some((mut h, mut l, true)) if n_header > 0 => {
                            h.extend(own_head.0);
                            l.extend(own_head.1);
                            let header = column_headers(&h, h.len(), Some(&l));
                            (h, l, header)
                        }
                        Some((h, l, _)) if n_header == 0 => {
                            (h, l, header_before.unwrap_or_default())
                        }
                        _ => (
                            own_head.0,
                            own_head.1,
                            column_headers(rows, n_header, e.merged_left.as_deref()),
                        ),
                    };
                    let sub_rows = e.sub_headers.clone().unwrap_or_default();
                    // A value set once across data columns that each have a
                    // header of their own is each column's value.
                    let spread = spread_across_columns(
                        rows,
                        raw_rows,
                        &header,
                        n_header,
                        e.merged_left.as_deref(),
                        e.spread_left.as_deref(),
                        &[
                            sub_rows.as_slice(),
                            e.restated_headers.as_deref().unwrap_or(&[]),
                        ]
                        .concat(),
                    );
                    let rows = spread.rows.as_ref().unwrap_or(rows);
                    let subs = e.sub_header_rows(rows.len());
                    // A row set like the header, partway down, names the
                    // columns of the rows beneath it in the header's place:
                    // its labels stand for the header's lowest row, under
                    // any rows above that one (`K25W951 / By wt`).
                    let restated = e.restated_headers.clone().unwrap_or_default();
                    let upper = if head.len() > 1 {
                        let n = head.len() - 1;
                        let left = head_left.get(..n * ncols).unwrap_or(&[]);
                        column_headers(&head[..n], n, Some(left))
                    } else {
                        Vec::new()
                    };
                    // A header restated in a row whose first cell spans down
                    // the rows under it names those rows alone: a table
                    // nested in a list of fields, its label set down its rows
                    // (`Gradient` beside `Time (min) | A% | B%`). The fields
                    // after the span go back to the table's own names, and
                    // the label is the rows' own, no column's name.
                    let stub_span_end = |s: usize| -> Option<usize> {
                        let m = e.merged_down.as_deref()?;
                        let at = |r: usize| m.get(r * ncols).copied().unwrap_or(false);
                        if !at(s + 1) {
                            return None;
                        }
                        let mut end = s + 1;
                        while end + 1 < rows.len() && at(end + 1) {
                            end += 1;
                        }
                        Some(end)
                    };
                    let restated_header = |s: usize| -> Vec<String> {
                        let nested = stub_span_end(s).is_some();
                        (0..ncols)
                            .map(|c| {
                                let label = rows[s].get(c).map_or("", |t| t.trim());
                                if label.is_empty() || (nested && c == 0) {
                                    return header.get(c).cloned().unwrap_or_default();
                                }
                                match upper.get(c).map(|u| u.trim()).filter(|u| !u.is_empty()) {
                                    Some(u) if u != label => format!("{u} / {label}"),
                                    _ => label.to_string(),
                                }
                            })
                            .collect()
                    };
                    let mut is_restated = vec![false; rows.len()];
                    for &s in restated
                        .iter()
                        .filter(|&&s| s >= n_header && s < rows.len())
                    {
                        is_restated[s] = true;
                    }
                    // A table wrapped into side-by-side copies of its columns
                    // holds one record per copy on each row.
                    let width = record_width(&header).unwrap_or(ncols).max(1);
                    // A band labels the rows beneath it: no data row follows
                    // the last band, or the band is a row of its own.
                    let last_data = (0..rows.len()).rposition(|r| !subs[r]);
                    let data_after = |s: usize| last_data.is_some_and(|d| d > s);
                    // Carried down the table rather than searched for at each
                    // row: the header restated last, and the bands over the
                    // rows below the last band, joined once per band.
                    let mut restated_now: Option<Vec<String>> = None;
                    // The headers restated beside a label set down their
                    // rows, each with the last row it names, the latest on
                    // top: one that ends is never read again.
                    let mut nested_now: Vec<(usize, Vec<String>)> = Vec::new();
                    let mut section_now: Option<String> = None;
                    let mut is_break = vec![false; rows.len()];
                    for &b in e.section_breaks.as_deref().unwrap_or(&[]) {
                        if let Some(x) = is_break.get_mut(b) {
                            *x = true;
                        }
                    }
                    // The part before ending on a label alone, no band: part
                    // of this part's first label, cut by the break, and the
                    // band before it goes on. That label holds it
                    // (`Musculoskeletal` of `Musculoskeletal pain`, a mark
                    // `†` of `Fatigue †`) or runs on from it in lower case
                    // (`Median in` over `months (95% CI)`). Otherwise it is a
                    // band the reading left as a row, set at the page's foot
                    // (`Infections` over `Upper respiratory tract
                    // infection`), and the band before it ends there.
                    let band_before = match (band_before, lone_before.as_deref()) {
                        (Some(b), Some(lone)) => rows
                            .get(n_header)
                            .and_then(|row| row.first())
                            .filter(|t| {
                                t.contains(lone) || t.trim_start().starts_with(char::is_lowercase)
                            })
                            .map(|_| b),
                        (b, _) => b,
                    };
                    // Rows a page break carried on from the part before are
                    // under the band open at its end, until a band or a break
                    // of this part's own.
                    // Rows at the part's top setting the table's opening
                    // rows again (a page repeating its header, the date and
                    // unit lines under the column names) are the head's,
                    // under no band. Only at the top: further down, a row
                    // like one of the opening ones (`Frequency | Annual`) is
                    // data. The opening rows are looked up by their trimmed
                    // text, not compared one by one with each row: a part
                    // repeating thousands of them was their product.
                    let trimmed = |row: &[String]| -> Option<Vec<String>> {
                        row.iter()
                            .any(|t| !t.trim().is_empty())
                            .then(|| row.iter().map(|t| t.trim().to_string()).collect())
                    };
                    let opening: std::collections::HashSet<Vec<String>> = opening_before
                        .as_deref()
                        .map_or(&[][..], Vec::as_slice)
                        .iter()
                        .filter_map(|o| trimmed(o))
                        .collect();
                    let repeated_to = if opening.is_empty() {
                        n_header
                    } else {
                        (n_header..rows.len())
                            .find(|&r| !trimmed(&rows[r]).is_some_and(|t| opening.contains(&t)))
                            .unwrap_or(rows.len())
                    };
                    let opening_again = |r: usize| r >= n_header && r < repeated_to;
                    // And only while they name themselves in their first
                    // cell, as the band's rows on the page before do: a row
                    // with none opens something else, the table's title or
                    // header set again (`Table 15-1.` over its years).
                    // A row with no text at all parts nothing (an HTML
                    // table's sizing row): the carry goes on past it.
                    let named_to = (repeated_to.max(n_header)..rows.len())
                        .find(|&r| {
                            rows[r].first().is_none_or(|t| t.trim().is_empty())
                                && rows[r].iter().any(|t| !t.trim().is_empty())
                        })
                        .unwrap_or(rows.len());
                    // The part's first band and first break, for the rows
                    // a band of its own comes over.
                    let first_band = (n_header..rows.len()).find(|&s| subs[s]);
                    let first_break = e.section_breaks.as_deref().and_then(|b| b.iter().min());
                    let carried_band = |r: usize| -> Option<String> {
                        let own = first_band.is_some_and(|s| s < r)
                            || subs.get(r).copied().unwrap_or(false)
                            || first_break.is_some_and(|&b| b <= r)
                            || opening_again(r)
                            || (named_to < rows.len() && r >= named_to);
                        if own {
                            return None;
                        }
                        band_before.clone()
                    };
                    // The run a value merged down makes in each column: for
                    // each cell, the first and last rows of the run it is
                    // in, below the header. Found once for the table, not
                    // walked again for each cell beside a group.
                    let merged_at = |r: usize, c: usize| {
                        e.merged_down
                            .as_ref()
                            .and_then(|m| m.get(r * ncols + c))
                            .copied()
                            .unwrap_or(false)
                    };
                    let mut run_top = vec![0usize; rows.len() * ncols];
                    let mut run_end = vec![0usize; rows.len() * ncols];
                    for c in 0..ncols {
                        for r in 0..rows.len() {
                            run_top[r * ncols + c] = if r > n_header && merged_at(r, c) {
                                run_top[(r - 1) * ncols + c]
                            } else {
                                r
                            };
                        }
                        for r in (0..rows.len()).rev() {
                            run_end[r * ncols + c] = if r + 1 < rows.len() && merged_at(r + 1, c) {
                                run_end[(r + 1) * ncols + c]
                            } else {
                                r
                            };
                        }
                    }
                    for (r, row) in rows.iter().enumerate().skip(n_header) {
                        // A sub-header band labels the rows beneath it; it is
                        // not itself data. Its text rides on those rows as
                        // `doc:sectionLabel` so every cell entity carries
                        // the section it belongs to. A band no data row
                        // follows labels nothing, and is a cell of its own:
                        // a table's closing notes.
                        // A section runs on to the next band, or to a break the
                        // table set between its groups (a blank row), where
                        // the rows go on with no section over them.
                        if is_break[r] && !subs[r] {
                            section_now = None;
                        }
                        if subs[r] {
                            // The bands over a row: the nearest above it,
                            // and each band set directly over that one, a
                            // group over its sub-group (`Power Management`
                            // over `Average power requirements (W)`), joined
                            // from the top down as a stacked header's labels
                            // are.
                            let mut joined = if r > n_header && subs[r - 1] {
                                section_now.take().unwrap_or_default()
                            } else {
                                String::new()
                            };
                            if let Some(label) =
                                rows[r].first().map(|t| t.trim()).filter(|t| !t.is_empty())
                            {
                                if !joined.is_empty() {
                                    joined.push_str(" / ");
                                }
                                joined.push_str(label);
                            }
                            section_now = Some(joined);
                            if data_after(r) {
                                continue;
                            }
                        }
                        if is_restated[r] {
                            // A header restated beside a label set down its
                            // rows names those rows alone; any other names
                            // every row after it, until the next.
                            match stub_span_end(r) {
                                Some(end) => nested_now.push((end, restated_header(r))),
                                None => {
                                    restated_now = Some(restated_header(r));
                                    nested_now.clear();
                                }
                            }
                            continue;
                        }
                        while nested_now.last().is_some_and(|(end, _)| *end < r) {
                            nested_now.pop();
                        }
                        let header = (nested_now.last().map(|(_, h)| h))
                            .or(restated_now.as_ref())
                            .unwrap_or(&header);
                        let own_section = (!subs[r])
                            .then_some(section_now.as_deref())
                            .flatten()
                            .filter(|t| !t.is_empty());
                        let carried = own_section.is_none().then(|| carried_band(r)).flatten();
                        let section = own_section.or(carried.as_deref());
                        // A group label set down the first column, a span
                        // over the rows it groups, beside each row's own
                        // label: the row is named by both, group first
                        // (`Vertical Angle / 55°`).
                        // The span lies in the body: a first cell carrying
                        // on the header's is no group.
                        let spans_down = |r: usize, c: usize| {
                            let at = |r: usize| {
                                e.merged_down
                                    .as_ref()
                                    .and_then(|m| m.get(r * ncols + c))
                                    .copied()
                                    .unwrap_or(false)
                            };
                            (r > n_header && at(r)) || (r + 1 < rows.len() && at(r + 1))
                        };
                        // The rows the cell at `r`, `c` spans: its first and
                        // last, as found for the whole table above.
                        let span = |r: usize, c: usize| {
                            if c < ncols {
                                return (run_top[r * ncols + c], run_end[r * ncols + c]);
                            }
                            let at = |r: usize| {
                                e.merged_down
                                    .as_ref()
                                    .and_then(|m| m.get(r * ncols + c))
                                    .copied()
                                    .unwrap_or(false)
                            };
                            let mut a = r;
                            while a > n_header && at(a) {
                                a -= 1;
                            }
                            let mut b = r;
                            while b + 1 < rows.len() && at(b + 1) {
                                b += 1;
                            }
                            (a, b)
                        };
                        // A row's own label, not a figure (`55°` is one,
                        // `158,571` is not, nor are two figures a slash
                        // parts, `0 / 0`, or a bound, `<5%`).
                        let figure = |t: &str| {
                            t.chars().any(|c| c.is_ascii_digit())
                                && t.chars().all(|c| {
                                    c.is_ascii_digit() || ",.$€£¥%()-+\u{2212}/<>≤≥± ".contains(c)
                                })
                        };
                        // The groups of the record a cell is in, found once
                        // for the record.
                        let mut record = usize::MAX;
                        let mut groups: Vec<(usize, &str)> = Vec::new();
                        let mut k = 0;
                        for (c, cell) in row.iter().enumerate() {
                            let first = c - c % width;
                            let group = row.get(first).map(|t| t.trim()).unwrap_or("");
                            // Groups over sub-groups, each set down a column
                            // of its own (`FP2 Backplane` over `Conventional
                            // type`): a leading column spanning down is a
                            // group, and so is each after it spanning fewer
                            // rows than the one before, a part of its group.
                            // A column spanning the group's rows exactly says
                            // more of the group (its colour, its volumes
                            // carried down), and is read as the row's own, as
                            // is the first column spanning nothing.
                            if first != record {
                                record = first;
                                groups.clear();
                                k = first;
                                let mut outer: Option<(usize, usize)> = None;
                                while k + 1 < first + width && spans_down(r, k) {
                                    let t = row.get(k).map(|t| t.trim()).unwrap_or("");
                                    let rows_spanned = span(r, k);
                                    if t.is_empty()
                                        || outer.is_some_and(|o| {
                                            rows_spanned.1 - rows_spanned.0 >= o.1 - o.0
                                        })
                                    {
                                        break;
                                    }
                                    if groups.last().map(|g| g.1) != Some(t) {
                                        groups.push((k, t));
                                    }
                                    outer = Some(rows_spanned);
                                    k += 1;
                                }
                            }
                            // The groups set left of column `c`.
                            let left_of = |c: usize| {
                                groups
                                    .iter()
                                    .filter(|(at, _)| *at < c)
                                    .map(|(_, t)| *t)
                                    .collect::<Vec<_>>()
                                    .join(" / ")
                            };
                            let own = row.get(k).map(|t| t.trim()).unwrap_or("");
                            // Nor a value set as the next column's are, its
                            // words and figures in the same places (`Run 1:
                            // 74.8` beside `Run 1: 89.0`, a sample's run
                            // under `Shrimp` beside `Tilapia`'s): that column
                            // is the first of the values, not the rows' names.
                            let shape = |t: &str| -> String {
                                t.split_whitespace()
                                    .map(|w| {
                                        w.chars()
                                            .map(|ch| if ch.is_ascii_digit() { '0' } else { ch })
                                            .collect::<String>()
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            };
                            let next = row.get(k + 1).map(|t| t.trim()).unwrap_or("");
                            let valued = own.chars().any(|ch| ch.is_ascii_digit())
                                && !next.is_empty()
                                && shape(own) == shape(next);
                            let stacked = (c > k
                                && !groups.is_empty()
                                && !own.is_empty()
                                && !figure(own)
                                && !valued
                                && groups.last().map(|g| g.1) != Some(own))
                            .then(|| format!("{} / {own}", left_of(k)));
                            // A cell among the groups is named by those left
                            // of it.
                            let row_header = stacked.unwrap_or_else(|| {
                                if groups.is_empty() {
                                    group.to_string()
                                } else {
                                    left_of(c)
                                }
                            });
                            // An empty cell is a cell too, its value
                            // empty: a form's blank rows, a row with a
                            // value missing. Its row and column still name
                            // it, and it cuts nothing from the text, so it
                            // carries no offsets.
                            let value = cell.trim();
                            let cell_idx = em.unstamped(Kind::Cell, "doc:TableCell", None);
                            em.attach(table, cell_idx);
                            // The first walk needs of a cell only that it
                            // is there.
                            if em.only_planning() {
                                em.flush()?;
                                continue;
                            }
                            em.at(cell_idx)
                                .insert("doc:rowIndex".into(), json!(rows_before + r - n_header));
                            em.at(cell_idx).insert("doc:columnIndex".into(), json!(c));
                            // A cell set across every column of its row, a
                            // band or a note closing the table, is no one
                            // column's value: the first column's header
                            // does not name it.
                            let whole_row = c == 0
                                && ncols > 1
                                && (subs[r] || (1..ncols).all(|k| own_left[r * ncols + k]));
                            if let Some(h) = spread
                                .heads
                                .get(&(r, c))
                                .or(header.get(c))
                                .filter(|h| !h.is_empty() && !whole_row)
                            {
                                em.at(cell_idx)
                                    .insert("doc:columnHeader".into(), Value::String(h.clone()));
                            }
                            if let Some(s) = section {
                                em.at(cell_idx)
                                    .insert("doc:sectionLabel".into(), Value::String(s.into()));
                            }
                            if c > first && !row_header.is_empty() {
                                em.at(cell_idx)
                                    .insert("doc:rowHeader".into(), Value::String(row_header));
                            }
                            em.at(cell_idx)
                                .insert("doc:cellValue".into(), Value::String(value.into()));
                            // Whether the value is this cell's own: merge
                            // denormalisation can synthesise or rejoin
                            // values (fill-down copies, fragment joins).
                            let own = raw_rows.get(r).and_then(|row| row.get(c)).map(|c| c.trim())
                                == Some(value);
                            // Offsets only when the projection really shows
                            // this value at (r, c): the cell's own, or one
                            // merged down from above, which the projection
                            // repeats. A value copied otherwise has no span
                            // to point at. A cell's span slices the
                            // projection to its `doc:cellValue`, which is
                            // its text, so it carries no `nif:isString`
                            // repeating it.
                            let shown = projected
                                .get(r)
                                .and_then(|row| row.get(c))
                                .map(|c| c.trim())
                                == Some(value);
                            if let (true, Some(s), Some(&(b, t))) =
                                (shown, table_start, cell_spans.get(&(r, c)))
                            {
                                em.set_offsets(cell_idx, s + b, s + t);
                            }
                            // What the source stores under the text it
                            // shows, typed, where it declares a type.
                            if let Some(d) = own
                                .then(|| e.datums.as_ref()?.get(r)?.get(c)?.as_ref())
                                .flatten()
                            {
                                em.at(cell_idx).insert(
                                    "doc:cellDatum".into(),
                                    json!({ "@value": d.value, "@type": d.datatype }),
                                );
                            }
                            // Written now: a table of half a million cells
                            // is not held.
                            em.flush()?;
                        }
                    }
                    if let Some(last) = rows.last() {
                        let iri = em.iri_of(Kind::Table, table);
                        // What names the rows the break carries on: a header
                        // restated down to the last row (or on it), else the
                        // part's own; the band open over them. The loop above
                        // left both as they stand at the last row.
                        let end = rows.len() - 1;
                        while nested_now.last().is_some_and(|(last, _)| *last < end) {
                            nested_now.pop();
                        }
                        let names_at_end = (nested_now.pop().map(|(_, h)| h))
                            .or(restated_now)
                            .unwrap_or_else(|| header.clone());
                        // A band whose rows under it are all unlabelled
                        // figures is a label set on a line of its own over
                        // them (`Total, General science` over `17,114 …`), no
                        // band:
                        // it names nothing the next page carries on. A band
                        // at the very foot, with no rows under it, does.
                        let open = (n_header..rows.len()).rev().find(|&s| subs[s]);
                        let over_figures = open.is_some_and(|s| {
                            let figure = |t: &str| {
                                let t = t.trim();
                                t.is_empty()
                                    || (t.chars().any(|c| c.is_ascii_digit() || c == '-')
                                        && t.chars().all(|c| {
                                            c.is_ascii_digit() || ",.()-–—%$ ".contains(c)
                                        }))
                            };
                            let mut under = (s + 1..rows.len()).filter(|&r| !subs[r]).peekable();
                            under.peek().is_some()
                                && under.all(|r| {
                                    rows[r].first().is_none_or(|t| t.trim().is_empty())
                                        && rows[r].iter().all(|t| figure(t))
                                })
                        });
                        // The band over a row past the last: the one the
                        // loop left open, else the one carried in.
                        let band_at_end = if over_figures {
                            None
                        } else {
                            // A break set after the last row ends it too.
                            let broken = e
                                .section_breaks
                                .as_deref()
                                .is_some_and(|b| b.contains(&rows.len()));
                            (section_now.filter(|t| !t.is_empty() && !broken))
                                .or_else(|| carried_band(rows.len()))
                        };
                        // A last row holding its first cell alone, no band,
                        // in a table whose rows hold values beside their
                        // labels. A list of names, one to a row, ends on one
                        // like any other: no label cut by the break.
                        let valued = (n_header..rows.len()).any(|r| {
                            !subs[r] && rows[r].iter().skip(1).any(|t| !t.trim().is_empty())
                        });
                        let lone_end = (valued
                            && !subs[end]
                            && rows[end].iter().skip(1).all(|t| t.trim().is_empty()))
                        .then(|| rows[end].first().map(|t| t.trim().to_string()))
                        .flatten()
                        .filter(|t| !t.is_empty());
                        // The table's opening rows, as its first part set them.
                        let opening = opening_before.clone().unwrap_or_else(|| {
                            let first_band = first_band.unwrap_or(n_header).min(rows.len());
                            std::rc::Rc::new(rows[..first_band].to_vec())
                        });
                        em.tables.insert(
                            e.id.clone(),
                            TablePart {
                                iri,
                                head,
                                head_left,
                                header_only: e.header_only(),
                                last: last.clone(),
                                rows: rows_before + rows.len() - n_header,
                                names_at_end,
                                band_at_end,
                                lone_end,
                                opening,
                                page: e.page,
                                placed: e.bbox.is_some(),
                            },
                        );
                    }
                }
            }
            // A figure carries its fragments as an unordered set. The
            // sequence they were drawn in is not a reading of the chart --
            // pairing J&J's donut by that order attaches two of four regions
            // to the wrong percentage -- so `doc:figureContent` states what
            // is inside the region without asserting how the parts relate.
            // A consumer wanting the pairing needs the drawing, which is why
            // the bbox travels with it.
            "doco:Figure" => {
                let parent = em.current_parent();
                let f = em.node(Kind::Element, "doco:Figure", Some("figure"));
                let text = projection_text(e);
                em.set_text(f, &text);
                em.set_provenance(f, e);
                if let Some((s, t)) = span {
                    em.set_offsets(f, s, t);
                }
                let start = span.map(|(s, _)| s);
                em.set_links(f, e, start);
                if let Some(id) = &e.figure {
                    em.at(f)
                        .insert("doc:figure".into(), Value::String(id.clone()));
                    let iri = em.iri_of(Kind::Element, f);
                    em.figures.entry(id.clone()).or_default().push(iri);
                }
                em.attach(parent, f);
            }
            // What a model wrote about a figure or a stretch of a
            // recording: a node of its own class, in the section open where
            // it is read, its text and offsets as any element's, so its
            // offsets cut its text out of the projection. It points at every
            // node of the figure it describes (`doc:describes`), each read
            // before it; a stretch of a recording it describes is its
            // `doc:startMs`/`doc:endMs`. `doc:provenance` names the reader:
            // the reading itself is on the document node,
            // `doc:descriptionReadings`, or for a shot of a recording
            // `doc:transcriptionReadings`.
            crate::element::DESCRIPTION => {
                let parent = em.current_parent();
                let d = em.node(Kind::Element, crate::element::DESCRIPTION, Some("p"));
                let text = projection_text(e);
                em.set_text(d, &text);
                em.set_provenance(d, e);
                em.at(d)
                    .insert("doc:provenance".into(), Value::String(e.provenance.into()));
                if let Some((s, t)) = span {
                    em.set_offsets(d, s, t);
                }
                // Node references written out, as `doc:notesFor` is, so the
                // context every document carries stays as it was.
                let described = e.describes.as_deref().and_then(|id| em.figures.get(id));
                if let Some(nodes) = described {
                    let refs: Vec<Value> = nodes.iter().map(|n| json!({ "@id": n })).collect();
                    em.at(d).insert("doc:describes".into(), Value::Array(refs));
                }
                let start = span.map(|(s, _)| s);
                em.set_links(d, e, start);
                em.attach(parent, d);
            }
            // doco:Paragraph and anything else text-bearing.
            _ => {
                let parent = em.current_parent();
                let p = em.node(Kind::Element, &e.kind, Some("p"));
                // The later part of a paragraph a page break cut links to
                // the part it carries on, as a continued table's part does:
                // read next to it, or a page's foot away, a note going on
                // under the next page's text. Set before the node is
                // written.
                let goes_on = carried[i] || (e.continues_apart && e.kind == "doco:Paragraph");
                if goes_on {
                    if let Some(earlier) = e.continues.as_ref().and_then(|c| em.paragraphs.get(c)) {
                        let earlier = earlier.clone();
                        em.at(p)
                            .insert("doc:continues".into(), Value::String(earlier));
                    }
                }
                if e.kind == "doco:Paragraph" {
                    let iri = em.iri_of(Kind::Element, p);
                    em.paragraphs.insert(e.id.clone(), iri);
                }
                let text = projection_text(e);
                em.set_text(p, &text);
                em.set_provenance(p, e);
                if let Some((s, t)) = span {
                    em.set_offsets(p, s, t);
                }
                let start = span.map(|(s, _)| s);
                em.set_links(p, e, start);
                em.attach(parent, p);
            }
        }
        // The element is whole: the links it names are made after it.
        em.emit_links(e)?;
        // A signature's text is gathered on the first walk, which records it
        // for the second.
        let planning = em.planning();
        if let (Some(sig), Some((start, end)), true) = (em.open_signature.as_mut(), span, planning)
        {
            if !sig.text.is_empty() {
                sig.text.push_str("\n\n");
            }
            sig.text.push_str(&projection_text(e));
            sig.span = Some((sig.span.map_or(start, |s| s.0), end));
        }
        em.flush()?;
    }
    em.close_signature();
    em.flush()
}

/// The number an ordered list's item opens with, `3.` or `3)`.
fn item_number(text: &str) -> Option<u32> {
    let t = text.trim_start();
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let rest = t[digits..].strip_prefix(['.', ')'])?;
    rest.starts_with(' ').then(|| t[..digits].parse().ok())?
}

/// Does a list's count carry on across the drawing's text at `i`: the item
/// before it numbered `n`, the next item after the drawing's text `n + 1`?
/// A product sheet's numbered features run on into the next column, with
/// the photo's callouts read between the columns; they are one list.
///
/// A description of the drawing read after it is the drawing's as its text
/// is: the count carries on across it too.
fn counted_across(elements: &[Element], i: usize) -> bool {
    let drawing =
        |e: &Element| matches!(e.kind.as_str(), "doco:Figure" | crate::element::DESCRIPTION);
    if !drawing(&elements[i]) {
        return false;
    }
    let before = elements[..i]
        .iter()
        .rev()
        .find(|e| !drawing(e))
        .filter(|e| e.kind == "doc:ListItem")
        .and_then(|e| item_number(&e.text));
    let after = elements[i..]
        .iter()
        .find(|e| !drawing(e))
        .filter(|e| e.kind == "doc:ListItem")
        .and_then(|e| item_number(&e.text));
    matches!((before, after), (Some(n), Some(m)) if m == n + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::element::Link;
    use crate::geom::BBox;

    fn el(kind: &str, text: &str, level: Option<usize>) -> Element {
        Element {
            bbox: Some(BBox {
                x0: 10.0,
                y0: 20.0,
                x1: 110.0,
                y1: 40.0,
            }),
            level,
            ..Element::new(kind, text, "rust", "layout")
        }
    }

    fn opts() -> DocoOptions {
        DocoOptions {
            base_iri: "urn:test".into(),
            doc_iri: Some("urn:test:doc".into()),
            pages: Vec::new(),
            unread: Vec::new(),
            running_text: Vec::new(),
            ..Default::default()
        }
    }

    /// `to_doco`, held to the graph built whole: every test of the graph
    /// is a test that writing it a node at a time changes no byte.
    fn doco(elements: &[Element], opts: &DocoOptions) -> String {
        let written = to_doco(elements, opts);
        assert_eq!(written, whole(elements, opts), "written apart from whole");
        written
    }

    /// The graph built whole, every node held, then printed at once: what
    /// `to_doco` returned before the graph was written a node at a time,
    /// and the reference the written one is held to, byte for byte.
    fn whole(elements: &[Element], opts: &DocoOptions) -> String {
        let mut em = Emitter::<std::io::Sink>::new(opts, None, Plan::default());
        em.keep = true;
        walk(&mut em, elements).unwrap();
        let (base, plan) = (&opts.base_iri, &em.plan);
        let node = |i: usize| Value::String(iri(base, plan.kinds[i], i));
        let graph: Vec<Value> = (em.pending.iter().cloned().enumerate())
            .map(|(i, mut n)| {
                if let Some(&h) = plan.headers.get(&i) {
                    n.insert("po:containsAsHeader".into(), node(h));
                }
                if let Some(runs) = plan.children.get(&i) {
                    let kids = runs.iter().cloned().flatten().map(node).collect();
                    n.insert("po:contains".into(), Value::Array(kids));
                }
                if let Some(links) = em.link_runs.get(&i) {
                    let links = links.clone().map(node).collect();
                    n.insert("doc:link".into(), Value::Array(links));
                }
                Value::Object(n)
            })
            .collect();
        let doc = json!({ "@context": context(), "@graph": graph });
        serde_json::to_string_pretty(&doc).unwrap()
    }

    fn graph(elements: &[Element]) -> Vec<Value> {
        let v: Value = serde_json::from_str(&doco(elements, &opts())).unwrap();
        v["@graph"].as_array().unwrap().clone()
    }

    /// The parts of a paragraph a page break cut, each on its page, and a
    /// paragraph after them.
    fn cut(before: &str, after: &str) -> Vec<Element> {
        let mut a = el("doco:Paragraph", before, None);
        a.id = "p1".into();
        let mut b = el("doco:Paragraph", after, None);
        b.id = "p2".into();
        b.page = 1;
        b.continues = Some("p1".into());
        let mut c = el("doco:Paragraph", "Next paragraph.", None);
        c.id = "p3".into();
        c.page = 1;
        vec![a, b, c]
    }

    /// Each paragraph node's text, the text its offsets cut from the
    /// projection, and what it continues.
    fn parts(els: &[Element]) -> Vec<(String, String, Option<String>)> {
        let text: Vec<char> = to_text(els).chars().collect();
        let g = graph(els);
        let iri = |v: &Value| v["@id"].as_str().unwrap().to_string();
        let paras: Vec<&Value> = g
            .iter()
            .filter(|n| n["@type"] == "doco:Paragraph")
            .collect();
        paras
            .iter()
            .map(|n| {
                let (b, e) = (
                    n["nif:beginIndex"].as_u64().unwrap() as usize,
                    n["nif:endIndex"].as_u64().unwrap() as usize,
                );
                let continues = n.get("doc:continues").and_then(Value::as_str).map(|c| {
                    let k = paras.iter().position(|p| iri(p) == c).unwrap();
                    format!("part {k}")
                });
                (
                    n["nif:isString"].as_str().unwrap().to_string(),
                    text[b..e].iter().collect(),
                    continues,
                )
            })
            .collect()
    }

    #[test]
    fn a_paragraph_cut_at_a_word_end_reads_whole_in_the_projection() {
        let els = cut("decisions and", "can affect inflation.");
        assert_eq!(
            to_text(&els),
            "decisions and can affect inflation.\n\nNext paragraph.\n"
        );
        let p = parts(&els);
        // Each part's offsets cut its own text, a space apart, and the later
        // part links to the earlier.
        assert_eq!(p[0], ("decisions and".into(), "decisions and".into(), None));
        assert_eq!(
            p[1],
            (
                "can affect inflation.".into(),
                "can affect inflation.".into(),
                Some("part 0".into())
            )
        );
        assert_eq!(p[2].2, None);
    }

    #[test]
    fn a_word_the_page_break_cut_reads_whole_in_the_projection() {
        let els = cut(
            &format!("a re{}", crate::join::PART_BREAK),
            "strictive level.",
        );
        assert_eq!(to_text(&els), "a restrictive level.\n\nNext paragraph.\n");
        let p = parts(&els);
        assert_eq!(p[0].0, "a re");
        assert_eq!(p[0].1, "a re");
        assert_eq!(p[1].1, "strictive level.");
        assert_eq!(p[1].2.as_deref(), Some("part 0"));
    }

    #[test]
    fn a_compound_the_page_break_cut_keeps_its_hyphen_in_the_projection() {
        let els = cut("a long-", "term view.");
        assert_eq!(to_text(&els), "a long-term view.\n\nNext paragraph.\n");
        assert_eq!(parts(&els)[0].1, "a long-");
    }

    #[test]
    fn a_paragraph_not_linked_stays_apart() {
        let mut els = cut("decisions and", "can affect inflation.");
        els[1].continues = None;
        assert_eq!(
            to_text(&els),
            "decisions and\n\ncan affect inflation.\n\nNext paragraph.\n"
        );
        assert_eq!(text_len(&els), to_text(&els).len());
        assert_eq!(text_len(&[]), 0);
        assert!(parts(&els).iter().all(|p| p.2.is_none()));
    }

    fn find<'a>(g: &'a [Value], ty: &str) -> Vec<&'a Value> {
        g.iter().filter(|n| n["@type"] == ty).collect()
    }

    #[test]
    fn a_slides_speaker_notes_are_held_by_the_slide_after_its_content() {
        let at = |kind: &str, text: &str, page: usize, level: Option<usize>| Element {
            page,
            level,
            ..Element::new(kind, text, "pptx", "pptx")
        };
        // A title slide, then two slides with titles of their own.
        let slides = vec![
            at("doco:Title", "Deck", 0, None),
            at("doco:Paragraph", "By the team", 0, None),
            at("doco:SectionTitle", "One", 1, Some(1)),
            at("doco:Paragraph", "Body one", 1, None),
            at("doco:SectionTitle", "Two", 2, Some(1)),
            at("doco:Paragraph", "Body two", 2, None),
        ];
        let mut deck = slides.clone();
        for (slide, said) in [(0, "Welcome"), (2, "Said over two")] {
            deck.push(Element {
                notes_for: Some(slide),
                ..at("doco:Paragraph", said, slide, None)
            });
        }
        let g = graph(&deck);
        let id = |n: &Value| n["@id"].as_str().unwrap().to_string();
        let by_text = |t: &str| {
            g.iter()
                .find(|n| n["nif:isString"] == t)
                .unwrap_or_else(|| panic!("{t}"))
        };
        let contains = |n: &Value| -> Vec<String> {
            n["po:contains"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
                .unwrap_or_default()
        };
        let notes = find(&g, "doc:SpeakerNotes");
        assert_eq!(notes.len(), 2);
        assert!(find(&g, "doco:BackMatter").is_empty());
        // The second slide's notes: last in its section, after its body.
        let sections = find(&g, "doco:Section");
        let two = contains(sections[1]);
        assert_eq!(two.last(), Some(&id(notes[1])), "{two:?}");
        assert!(two.contains(&id(by_text("Body two"))));
        assert_eq!(notes[1]["doc:notesFor"]["@id"], sections[1]["@id"]);
        assert_eq!(contains(notes[1]), [id(by_text("Said over two"))]);
        // The title slide's notes: in the body, right after the slide's last
        // element and before the next slide's section.
        let body = contains(find(&g, "doco:BodyMatter")[0]);
        let place = |x: &str| body.iter().position(|b| b == x).unwrap();
        assert_eq!(place(&id(notes[0])), place(&id(by_text("By the team"))) + 1);
        assert!(place(&id(notes[0])) < place(&id(sections[0])));
        // The body's offsets are what they were without the notes, and the
        // notes' text comes after the body's.
        let offsets = |g: &[Value]| -> Vec<(Value, Value)> {
            g.iter()
                .filter(|n| {
                    n["nif:beginIndex"].is_u64()
                        && !["Welcome", "Said over two"]
                            .contains(&n["nif:isString"].as_str().unwrap_or(""))
                })
                .map(|n| (n["nif:beginIndex"].clone(), n["nif:endIndex"].clone()))
                .collect()
        };
        assert_eq!(offsets(&g), offsets(&graph(&slides)));
        let body_end = offsets(&g)
            .iter()
            .map(|(_, e)| e.as_u64().unwrap())
            .max()
            .unwrap();
        assert!(by_text("Welcome")["nif:beginIndex"].as_u64().unwrap() > body_end);
    }

    #[test]
    fn a_heading_in_place_opens_no_section_and_stands_where_it_is_read() {
        let in_place = |text: &str, level: usize| Element {
            in_place: true,
            ..el("doco:SectionTitle", text, Some(level))
        };
        let els = vec![
            el("doco:SectionTitle", "Chapter", Some(1)),
            in_place("Docking", 2),
            in_place("Storms", 2),
            el("doco:Paragraph", "Lena Holt", None),
        ];
        let g = graph(&els);
        // Only the heading that governs opens a section, and it holds the
        // headings in place and the paragraph after them, in their order.
        let sections = find(&g, "doco:Section");
        assert_eq!(sections.len(), 1);
        let text_of = |iri: &Value| {
            g.iter()
                .find(|n| n["@id"] == *iri)
                .and_then(|n| n["nif:isString"].as_str())
                .unwrap_or("")
                .to_string()
        };
        let held: Vec<String> = sections[0]["po:contains"]
            .as_array()
            .unwrap()
            .iter()
            .map(text_of)
            .collect();
        assert_eq!(held, ["Chapter", "Docking", "Storms", "Lena Holt"]);
        let titles = find(&g, "doco:SectionTitle");
        assert_eq!(titles.len(), 3);
    }

    #[test]
    fn sections_nest_by_level_and_content_attaches_to_innermost() {
        let els = vec![
            el("doco:SectionTitle", "Chapter", Some(1)),
            el("doco:Paragraph", "In chapter.", None),
            el("doco:SectionTitle", "Part", Some(2)),
            el("doco:Paragraph", "In part.", None),
            el("doco:SectionTitle", "Next chapter", Some(1)),
            el("doco:Paragraph", "After.", None),
        ];
        let g = graph(&els);
        let sections = find(&g, "doco:Section");
        assert_eq!(sections.len(), 3);
        // Chapter contains its title, its paragraph, and the nested Part.
        let chapter = &sections[0];
        let kids = chapter["po:contains"].as_array().unwrap();
        assert_eq!(kids.len(), 3);
        // The level-2 section is inside the level-1, not the body.
        let part_id = sections[1]["@id"].as_str().unwrap();
        assert!(kids.iter().any(|k| k == part_id));
        // "Next chapter" closed both and attached to the body.
        let body = &find(&g, "doco:BodyMatter")[0];
        let body_kids = body["po:contains"].as_array().unwrap();
        let next_id = sections[2]["@id"].as_str().unwrap();
        assert!(body_kids.iter().any(|k| k == next_id));
        assert_eq!(body_kids.len(), 2, "chapter + next chapter");
    }

    #[test]
    fn a_section_holds_its_title_as_its_header() {
        let g = graph(&[
            el("doco:SectionTitle", "Revenue", Some(1)),
            el("doco:Paragraph", "Up.", None),
        ]);
        let section = &find(&g, "doco:Section")[0];
        let title = &find(&g, "doco:SectionTitle")[0];
        assert_eq!(section["po:containsAsHeader"], title["@id"]);
        // Still contained, so everything a section holds is one hop.
        assert!(section["po:contains"]
            .as_array()
            .unwrap()
            .contains(&title["@id"]));
    }

    #[test]
    fn the_documents_own_title_is_the_documents_header() {
        let g = graph(&[
            el("doco:Title", "Annual Report", None),
            el("doco:Paragraph", "Prepared for the board.", None),
            el("doco:SectionTitle", "Overview", Some(1)),
            el("doco:Title", "Appendix", None),
        ]);
        let doc = &find(&g, "foaf:Document")[0];
        let titles = find(&g, "doco:Title");
        assert_eq!(titles.len(), 1, "a document has one title");
        assert_eq!(titles[0]["nif:isString"], "Annual Report");
        assert_eq!(doc["po:containsAsHeader"], titles[0]["@id"]);
        // It opens no section: the paragraph under it is the body's.
        let body = &find(&g, "doco:BodyMatter")[0];
        let para = &find(&g, "doco:Paragraph")[0];
        assert!(body["po:contains"]
            .as_array()
            .unwrap()
            .contains(&para["@id"]));
        // A second title reads as a top-level heading.
        let sections = find(&g, "doco:Section");
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[1]["doc:sectionLevel"], json!(1));
    }

    #[test]
    fn offsets_index_into_the_text_projection() {
        let els = vec![
            el("doco:SectionTitle", "Title", Some(1)),
            el("doco:Paragraph", "Body text here.", None),
        ];
        let projection = to_text(&els);
        let g = graph(&els);
        for n in g.iter().filter(|n| n.get("nif:beginIndex").is_some()) {
            let s = n["nif:beginIndex"].as_u64().unwrap() as usize;
            let e = n["nif:endIndex"].as_u64().unwrap() as usize;
            let slice: String = projection.chars().skip(s).take(e - s).collect();
            assert_eq!(&slice, n["nif:isString"].as_str().unwrap());
        }
    }

    #[test]
    fn consecutive_list_items_group_under_one_list() {
        let els = vec![
            el("doc:ListItem", "one", None),
            el("doc:ListItem", "two", None),
            el("doco:Paragraph", "break", None),
            el("doc:ListItem", "three", None),
        ];
        let g = graph(&els);
        let lists = find(&g, "doco:List");
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0]["po:contains"].as_array().unwrap().len(), 2);
        assert_eq!(lists[1]["po:contains"].as_array().unwrap().len(), 1);
        // Each item is the paragraph it holds, a member by containment.
        let item = |id: &Value| g.iter().find(|n| &n["@id"] == id).unwrap();
        for id in lists[0]["po:contains"].as_array().unwrap() {
            assert_eq!(item(id)["@type"], "doco:Paragraph");
            assert_eq!(item(id)["doc:xhtmlTag"], "li");
        }
        assert!(g.iter().all(|n| n["@type"] != "doc:ListItem"));
    }

    #[test]
    fn a_deeper_item_opens_a_list_inside_the_item_before() {
        let item = |text: &str, depth: usize| Element {
            depth,
            ..el("doc:ListItem", text, None)
        };
        let els = vec![
            item("Fruit", 0),
            item("Apples", 1),
            item("Pears", 1),
            item("Seedless", 2),
            item("Vegetables", 0),
            item("Leeks", 1),
        ];
        let g = graph(&els);
        let node = |id: &Value| g.iter().find(|n| &n["@id"] == id).unwrap();
        let kids =
            |n: &Value| -> Vec<Value> { n["po:contains"].as_array().cloned().unwrap_or_default() };
        let text = |n: &Value| n["nif:isString"].as_str().unwrap().to_string();
        // One list at the top, holding the two top-level items.
        let lists = find(&g, "doco:List");
        assert_eq!(lists.len(), 4);
        let top = lists
            .iter()
            .find(|l| kids(l).iter().any(|k| text(node(k)) == "Fruit"))
            .unwrap();
        let tops: Vec<String> = kids(top).iter().map(|k| text(node(k))).collect();
        assert_eq!(tops, ["Fruit", "Vegetables"]);
        // `Fruit` holds a list of its two items, and `Pears` one of its one.
        let fruit = node(&kids(top)[0]);
        let sub = node(&kids(fruit)[0]);
        assert_eq!(sub["@type"], "doco:List");
        let subs: Vec<String> = kids(sub).iter().map(|k| text(node(k))).collect();
        assert_eq!(subs, ["Apples", "Pears"]);
        let pears = node(&kids(sub)[1]);
        let deeper = node(&kids(pears)[0]);
        assert_eq!(text(node(&kids(deeper)[0])), "Seedless");
        let veg = node(&kids(top)[1]);
        assert_eq!(text(node(&kids(node(&kids(veg)[0]))[0])), "Leeks");
        // A run opening deeper than it goes on stays one list.
        let g = graph(&[item("Leeks", 1), item("Vegetables", 0)]);
        assert_eq!(find(&g, "doco:List").len(), 1);
    }

    #[test]
    fn a_counted_list_carries_on_past_a_drawings_text() {
        // Steps 1 and 2 in one column and 3 in the next, a drawing's
        // labels read between them: one list. A list starting again at 1
        // after more of the drawing's text is another.
        let els = vec![
            el("doc:ListItem", "1. Open the valve", None),
            el("doc:ListItem", "2. Drain the tank", None),
            el("doco:Figure", "A", None),
            el("doco:Figure", "B", None),
            el("doc:ListItem", "3. Close the valve", None),
            el("doco:Figure", "C", None),
            el("doc:ListItem", "1. Fill the tank", None),
        ];
        let g = graph(&els);
        let lists = find(&g, "doco:List");
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0]["po:contains"].as_array().unwrap().len(), 3);
        // The drawing's text is kept, every fragment of it.
        assert_eq!(find(&g, "doco:Figure").len(), 3);
    }

    #[test]
    fn table_cells_carry_headers_indices_and_values() {
        let mut t = el("doco:Table", String::new().as_str(), None);
        t.cells = Some(vec![
            vec!["".into(), "2023".into(), "2024".into()],
            vec!["Revenue".into(), "10".into(), "".into()],
        ]);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        // "Revenue" (no column header), "10" (both headers), and the empty
        // cell under 2024, a cell with no value, named all the same.
        assert_eq!(cells.len(), 3);
        let empty = cells.iter().find(|c| c["doc:cellValue"] == "").unwrap();
        assert_eq!(empty["doc:columnIndex"], json!(2));
        assert_eq!(empty["doc:columnHeader"], "2024");
        assert_eq!(empty["doc:rowHeader"], "Revenue");
        assert!(empty.get("nif:beginIndex").is_none(), "it cuts nothing");
        let ten = cells.iter().find(|c| c["doc:cellValue"] == "10").unwrap();
        assert_eq!(ten["doc:rowIndex"], json!(0));
        assert_eq!(ten["doc:columnIndex"], json!(1));
        assert_eq!(ten["doc:columnHeader"], "2023");
        assert_eq!(ten["doc:rowHeader"], "Revenue");
        // The table's projection text is row-major.
        let table = &find(&g, "doco:Table")[0];
        assert!(table["nif:isString"]
            .as_str()
            .unwrap()
            .contains("Revenue\t10"));
    }

    /// Cells of a one-header-row table, keyed by value.
    fn cells_of(rows: &[&[&str]]) -> Vec<Value> {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(
            rows.iter()
                .map(|r| r.iter().map(|c| c.to_string()).collect())
                .collect(),
        );
        t.header_rows = Some(1);
        find(&graph(&[t]), "doc:TableCell")
            .into_iter()
            .cloned()
            .collect()
    }

    #[test]
    fn a_band_over_a_band_or_closing_the_table_reaches_a_cell() {
        // A group band over its sub-band over the rows they label, and a
        // notes band no data row follows.
        let mut t = el("doco:Table", "", None);
        t.cells = Some(
            [
                ["Model", "26TB", "24TB"],
                ["Power Management", "", ""],
                ["Average power requirements (W)", "", ""],
                ["Read/Write", "8.4", "8.0"],
                ["Idle", "5.8", "5.6"],
                ["Notes: helium drive.", "", ""],
            ]
            .iter()
            .map(|r| r.iter().map(|c| c.to_string()).collect())
            .collect(),
        );
        t.header_rows = Some(1);
        t.sub_headers = Some(vec![1, 2, 5]);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let idle = cells.iter().find(|c| c["doc:cellValue"] == "5.8").unwrap();
        assert_eq!(
            idle["doc:sectionLabel"],
            "Power Management / Average power requirements (W)"
        );
        let notes = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "Notes: helium drive.")
            .expect("the closing band is a cell");
        assert_eq!(notes["doc:columnIndex"], json!(0));
        assert!(notes.get("doc:sectionLabel").is_none());
        // Across every column, it is no one column's value.
        assert!(notes.get("doc:columnHeader").is_none());
        // A band with data under it is no cell of its own.
        assert!(!cells
            .iter()
            .any(|c| c["doc:cellValue"] == "Power Management"));
    }

    #[test]
    fn a_note_merged_across_every_column_has_no_column_header() {
        // A settings table closed by a note in one cell across the table,
        // its columns' rules not drawn through it.
        let mut t = el("doco:Table", "", None);
        t.cells = Some(
            [
                ["Time (min)", "Ions", "Gain"],
                ["0 - 2.6", "29 - 45", "5"],
                ["2.6 - 4", "29 - 65", "1"],
                ["Ions 78 and 51 are read in SIM mode.", "", ""],
            ]
            .iter()
            .map(|r| r.iter().map(|c| c.to_string()).collect())
            .collect(),
        );
        t.header_rows = Some(1);
        let mut left = vec![false; 12];
        left[10] = true;
        left[11] = true;
        t.merged_left = Some(left);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let note = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "Ions 78 and 51 are read in SIM mode.")
            .expect("the note is a cell");
        assert!(note.get("doc:columnHeader").is_none());
        let time = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "2.6 - 4")
            .unwrap();
        assert_eq!(time["doc:columnHeader"], "Time (min)");

        // Merged across two of three columns, a value stays the first's.
        let mut t = el("doco:Table", "", None);
        t.cells = Some(
            [
                ["Time (min)", "Ions", "Gain"],
                ["0 - 2.6", "29 - 45", "5"],
                ["Not read", "", "1"],
            ]
            .iter()
            .map(|r| r.iter().map(|c| c.to_string()).collect())
            .collect(),
        );
        t.header_rows = Some(1);
        let mut left = vec![false; 9];
        left[7] = true;
        t.merged_left = Some(left);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let part = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "Not read")
            .unwrap();
        assert_eq!(part["doc:columnHeader"], "Time (min)");
    }

    fn row_header_of<'a>(cells: &'a [Value], value: &str) -> &'a Value {
        &cells.iter().find(|c| c["doc:cellValue"] == value).unwrap()["doc:rowHeader"]
    }

    #[test]
    fn a_table_wrapped_into_copies_of_its_columns_holds_a_record_per_copy() {
        // An interchange list wrapped four times across the page.
        let cells = cells_of(&[
            &[
                "F.P. DIESEL",
                "MAHLE CLEVITE",
                "F.P. DIESEL",
                "MAHLE CLEVITE",
                "FEL-PRO INC.",
                "MAHLE CLEVITE",
                "FEL-PRO INC.",
                "MAHLE CLEVITE",
            ],
            &[
                "FP-1804353",
                "213-1725",
                "FP3802711",
                "225-3523",
                "11853",
                "P18562",
                "55350",
                "J17829",
            ],
        ]);
        assert_eq!(row_header_of(&cells, "J17829"), "55350");
        assert_eq!(row_header_of(&cells, "225-3523"), "FP3802711");
        assert_eq!(row_header_of(&cells, "213-1725"), "FP-1804353");
        // A key opens its own record and has no row header.
        assert_eq!(row_header_of(&cells, "55350"), &Value::Null);
        // Three columns to a record.
        let cells = cells_of(&[
            &[
                "COMP NO.",
                "COMPETITOR",
                "MAHLE CLEVITE",
                "COMP NO.",
                "COMPETITOR",
                "MAHLE CLEVITE",
            ],
            &[
                "14079426",
                "GMC",
                "601-8027",
                "1811191-C3",
                "IHC",
                "211-2562",
            ],
        ]);
        assert_eq!(row_header_of(&cells, "IHC"), "1811191-C3");
        assert_eq!(row_header_of(&cells, "211-2562"), "1811191-C3");
    }

    #[test]
    fn columns_named_again_are_not_always_copies_of_a_record() {
        // Years repeated under banners that were not read: the row is one
        // record, labelled by its first cell.
        let cells = cells_of(&[
            &["2025", "2026", "Longer run", "2025", "2026", "Longer run"],
            &["1.6", "1.8", "1.8", "1.4–1.7", "1.7–2.1", "1.7–2.0"],
        ]);
        assert_eq!(row_header_of(&cells, "1.7–2.1"), "1.6");
        // One value repeated across models names no key.
        let cells = cells_of(&[
            &[
                "Non-operating temperature",
                "-40 to 70",
                "-40 to 70",
                "-40 to 70",
            ],
            &["Shock", "300G", "300G", "300G"],
        ]);
        assert_eq!(row_header_of(&cells, "300G"), "Shock");
        // A first row of values taken for a header, repeating across models.
        let cells = cells_of(&[
            &[
                "Data transfer rate",
                "267MB/s",
                "275MB/s",
                "267MB/s",
                "275MB/s",
                "267MB/s",
            ],
            &["Cache", "256MB", "512MB", "256MB", "512MB", "256MB"],
        ]);
        assert_eq!(row_header_of(&cells, "512MB"), "Cache");
    }

    #[test]
    fn table_cells_carry_offsets_into_the_projection() {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["".into(), "2023".into(), "2024".into()],
            vec!["Revenue".into(), "10".into(), "".into()],
            vec!["Cost".into(), "7".into(), "8".into()],
        ]);
        // A paragraph before the table so cell offsets must include the
        // table's own start in the document projection, not just the
        // in-table position.
        let els = vec![el("doco:Paragraph", "Intro paragraph.", None), t];
        let projection = to_text(&els);
        let g = graph(&els);
        let cells = find(&g, "doc:TableCell");
        assert_eq!(cells.len(), 6, "five data cells and an empty one");
        for cell in cells.iter().filter(|c| c["doc:cellValue"] != "") {
            let s = cell["nif:beginIndex"].as_u64().unwrap() as usize;
            let e = cell["nif:endIndex"].as_u64().unwrap() as usize;
            let slice: String = projection.chars().skip(s).take(e - s).collect();
            assert_eq!(&slice, cell["doc:cellValue"].as_str().unwrap());
            assert!(cell.get("nif:isString").is_none(), "the value is the text");
        }
        // Same-row cells sit on one projection line: no newline between
        // the row header's end and its neighbour's start.
        let rev = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "Revenue")
            .unwrap();
        let ten = cells.iter().find(|c| c["doc:cellValue"] == "10").unwrap();
        let between: String = {
            let from = rev["nif:endIndex"].as_u64().unwrap() as usize;
            let to = ten["nif:beginIndex"].as_u64().unwrap() as usize;
            projection.chars().skip(from).take(to - from).collect()
        };
        assert_eq!(between, "\t");
    }

    #[test]
    fn an_empty_corner_keeps_its_field_in_the_projection() {
        // A transposed table: the header row's first cell is empty, the
        // rows below are labelled in it.
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["".into(), "Paracetamol".into(), "Ibuprofen".into()],
            vec!["Code".into(), "MD-0152".into(), "MD-0140".into()],
        ]);
        t.header_rows = Some(1);
        let els = vec![el("doco:Paragraph", "Intro.", None), t];
        let projection = to_text(&els);
        assert_eq!(
            projection,
            "Intro.\n\n\tParacetamol\tIbuprofen\nCode\tMD-0152\tMD-0140\n"
        );
        let g = graph(&els);
        let table = &find(&g, "doco:Table")[0];
        assert_eq!(
            table["nif:beginIndex"],
            json!(8),
            "the table starts at its line"
        );
        // Its string is what its offsets cut, corner tab included.
        let (s, e) = (
            table["nif:beginIndex"].as_u64().unwrap() as usize,
            table["nif:endIndex"].as_u64().unwrap() as usize,
        );
        let slice: String = projection.chars().skip(s).take(e - s).collect();
        assert_eq!(table["nif:isString"].as_str().unwrap(), slice);
        assert_eq!(
            table["rdfs:label"],
            "Paracetamol\tIbuprofen\nCode\tMD-0152\tMD-0140"
        );
        for cell in find(&g, "doc:TableCell") {
            let s = cell["nif:beginIndex"].as_u64().unwrap() as usize;
            let e = cell["nif:endIndex"].as_u64().unwrap() as usize;
            let slice: String = projection.chars().skip(s).take(e - s).collect();
            assert_eq!(&slice, cell["doc:cellValue"].as_str().unwrap());
        }
        // Leading rows with nothing in them are still dropped.
        let (text, _) =
            table_projection(&[vec!["".into(), "".into()], vec!["".into(), "x".into()]]);
        assert_eq!(text, "\tx");
    }

    /// A table split by a page break: its first part with a header, the
    /// second carrying it on with a cell the break cut at its top.
    fn split_table() -> Vec<Element> {
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            vec!["Problem".into(), "Cause".into(), "Resolution".into()],
            vec![
                "Baseline noise".into(),
                "Dirty cell".into(),
                "Clean the cell".into(),
            ],
        ]);
        a.header_rows = Some(1);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![
            vec!["".into(), "Dirty system".into(), "Clean the system".into()],
            vec![
                "".into(),
                "Detector needs purging".into(),
                "Purge it".into(),
            ],
            vec![
                "Broadening".into(),
                "Old column".into(),
                "Replace it".into(),
            ],
        ]);
        b.header_rows = Some(0);
        b.continues = Some("elem-00001".into());
        let mut md = vec![false; 9];
        md[3] = true; // the cut cell spans down into the second row
        b.merged_down = Some(md);
        vec![a, b]
    }

    #[test]
    fn a_continued_table_names_its_columns_and_rows_as_one_table() {
        let els = split_table();
        let projection = to_text(&els);
        let g = graph(&els);
        let tables = find(&g, "doco:Table");
        assert_eq!(tables[1]["doc:continues"], tables[0]["@id"]);
        let row_of = |table: &Value, value: &str| -> Value {
            let ids = table["po:contains"].as_array().unwrap();
            g.iter()
                .find(|n| ids.contains(&n["@id"]) && n["doc:cellValue"] == value)
                .cloned()
                .unwrap()
        };
        let system = row_of(tables[1], "Dirty system");
        assert_eq!(system["doc:columnHeader"], "Cause");
        assert_eq!(
            system["doc:rowIndex"],
            json!(1),
            "rows number on from the first part"
        );
        assert_eq!(
            system["doc:rowHeader"], "Baseline noise",
            "the cut cell is above the break"
        );
        // A value beyond the cause is named by the problem spanning its
        // rows and its own cause, group first.
        assert_eq!(
            row_of(tables[1], "Purge it")["doc:rowHeader"],
            "Baseline noise / Detector needs purging"
        );
        assert_eq!(
            row_of(tables[1], "Clean the system")["doc:rowHeader"],
            "Baseline noise / Dirty system"
        );
        assert_eq!(
            row_of(tables[1], "Replace it")["doc:rowHeader"],
            "Broadening"
        );
        // The carried value is a copy: no offsets, and every offset the
        // parts do carry still cuts its own text.
        let carried = row_of(tables[1], "Baseline noise");
        assert!(carried.get("nif:beginIndex").is_none());
        for n in g.iter().filter(|n| n.get("nif:beginIndex").is_some()) {
            let s = n["nif:beginIndex"].as_u64().unwrap() as usize;
            let e = n["nif:endIndex"].as_u64().unwrap() as usize;
            let slice: String = projection.chars().skip(s).take(e - s).collect();
            let want = n.get("nif:isString").or(n.get("doc:cellValue")).unwrap();
            assert_eq!(&slice, want.as_str().unwrap());
        }
    }

    #[test]
    fn a_column_of_values_beside_a_group_is_no_rows_own_label() {
        // A recovery table: a spiking level set down the first column over
        // its runs, each sample's run in its own column, `Run 1: 74.8`
        // under `Shrimp` set as `Run 1: 89.0` under `Tilapia` is.
        let mut t = el("doco:Table", "", None);
        t.id = "elem-00001".into();
        let row = |a: &str, b: &str, c: &str| vec![a.into(), b.into(), c.into()];
        t.cells = Some(vec![
            row("Sample", "Shrimp", "Tilapia"),
            row("100 ppb", "Run 1: 74.8", "Run 1: 89.0"),
            row("", "Run 2: 74.9", "Run 2: 84.5"),
            row("Average", "75.5", "85.0"),
        ]);
        t.header_rows = Some(1);
        let mut md = vec![false; 12];
        md[2 * 3] = true; // `100 ppb` spans its runs
        t.merged_down = Some(md);
        let g = graph(&[t.clone()]);
        let cell = |g: &[Value], value: &str| -> Value {
            g.iter()
                .find(|n| n["doc:cellValue"] == value)
                .cloned()
                .unwrap()
        };
        assert_eq!(cell(&g, "Run 1: 89.0")["doc:rowHeader"], "100 ppb");
        assert_eq!(cell(&g, "Run 2: 84.5")["doc:rowHeader"], "100 ppb");
        // A row's own label beside the values is still its own.
        let mut own = t;
        own.cells = Some(vec![
            row("Class", "Reaction", "Arm A"),
            row("Gastrointestinal", "Nausea", "12 (3%)"),
            row("", "Diarrhoea", "9 (2%)"),
            row("Average", "", "10"),
        ]);
        let g = graph(&[own]);
        assert_eq!(
            cell(&g, "9 (2%)")["doc:rowHeader"],
            "Gastrointestinal / Diarrhoea"
        );
    }

    #[test]
    fn a_row_restating_the_header_names_the_rows_under_it() {
        let mut t = el("doco:Table", "", None);
        t.id = "elem-00001".into();
        t.cells = Some(vec![
            vec!["".into(), "K25W951".into(), "".into()],
            vec!["".into(), "LB/Gal".into(), "g/L".into()],
            vec!["Coating Density".into(), "11.95".into(), "1432".into()],
            vec!["".into(), "By wt".into(), "By vol".into()],
            vec!["Total Volatiles".into(), "39.0%".into(), "55.7%".into()],
            vec!["Water".into(), "39.0%".into(), "55.6%".into()],
        ]);
        t.header_rows = Some(2);
        let mut ml = vec![false; 18];
        ml[2] = true; // `K25W951` spans both columns
        t.merged_left = Some(ml);
        t.restated_headers = Some(vec![3]);
        let g = graph(&[t]);
        let cell = |value: &str| -> Vec<Value> {
            g.iter()
                .filter(|n| n["doc:cellValue"] == value)
                .cloned()
                .collect()
        };
        assert_eq!(cell("11.95")[0]["doc:columnHeader"], "K25W951 / LB/Gal");
        assert_eq!(cell("55.7%")[0]["doc:columnHeader"], "K25W951 / By vol");
        assert!(
            cell("39.0%")
                .iter()
                .all(|c| c["doc:columnHeader"] == "K25W951 / By wt"),
            "every row under it until the next"
        );
        assert!(cell("By wt").is_empty(), "the row itself is not data");
    }

    #[test]
    fn a_section_ends_where_the_table_set_a_break_between_its_groups() {
        let mut t = el("doco:Table", "", None);
        t.id = "elem-00001".into();
        let row = |a: &str, b: &str| vec![a.into(), b.into()];
        t.cells = Some(vec![
            row("Instrument", "GC 2010 Plus"),
            row("Conditions", ""),
            row("Carrier Gas", "Helium"),
            row("Sampler", "AOC-5000"),
            row("Injection Volume", "1000 µL"),
        ]);
        t.header_rows = Some(0);
        t.sub_headers = Some(vec![1]);
        t.section_breaks = Some(vec![3]);
        let g = graph(&[t]);
        let cell = |value: &str| -> Value {
            g.iter()
                .find(|n| n["doc:cellValue"] == value)
                .cloned()
                .unwrap()
        };
        assert_eq!(cell("Helium")["doc:sectionLabel"], "Conditions");
        assert!(cell("AOC-5000").get("doc:sectionLabel").is_none());
        assert!(cell("1000 µL").get("doc:sectionLabel").is_none());
        assert!(cell("GC 2010 Plus").get("doc:sectionLabel").is_none());
    }

    #[test]
    fn a_header_restated_beside_a_label_set_down_its_rows_names_those_rows_alone() {
        // A list of conditions, no header row; `Gradient` set down the rows
        // of a table nested in its value column, that table's header beside
        // it; a field after it.
        let mut t = el("doco:Table", "", None);
        t.id = "elem-00001".into();
        let row = |a: &str, b: &str, c: &str, d: &str| vec![a.into(), b.into(), c.into(), d.into()];
        t.cells = Some(vec![
            row("Flow Rate", "0.5 mL/min", "", ""),
            row("Gradient", "Time (min)", "A%", "B%"),
            row("", "0", "95", "5"),
            row("", "8.0", "10", "90"),
            row("Injection Volume", "5 µL", "", ""),
        ]);
        t.header_rows = Some(0);
        let mut down = vec![false; 20];
        down[2 * 4] = true;
        down[3 * 4] = true;
        t.merged_down = Some(down);
        t.restated_headers = Some(vec![1]);
        let g = graph(&[t]);
        let cell = |value: &str| -> Value {
            g.iter()
                .find(|n| n["doc:cellValue"] == value)
                .cloned()
                .unwrap()
        };
        assert_eq!(cell("8.0")["doc:columnHeader"], "Time (min)");
        assert_eq!(cell("90")["doc:columnHeader"], "B%");
        assert_eq!(cell("8.0")["doc:rowHeader"], "Gradient");
        // The field after the span is no time, and the label names no
        // column.
        assert!(cell("5 µL").get("doc:columnHeader").is_none());
        assert!(g
            .iter()
            .all(|n| n.get("doc:columnHeader").and_then(Value::as_str) != Some("Gradient")));
    }

    #[test]
    fn a_label_cut_by_the_break_is_carried_beside_its_values() {
        // The break cuts a row: its label stays above, the rest of its
        // values open the next page beside an empty first cell that spans
        // nothing.
        let mut els = split_table();
        els[1].merged_down = None;
        els[1].cells = Some(vec![
            vec!["".into(), "Dirty system".into(), "Clean the system".into()],
            vec![
                "Broadening".into(),
                "Old column".into(),
                "Replace it".into(),
            ],
        ]);
        let g = graph(&els);
        let system = g
            .iter()
            .find(|n| n["doc:cellValue"] == "Dirty system")
            .unwrap();
        assert_eq!(system["doc:rowHeader"], "Baseline noise");
        let old = g
            .iter()
            .find(|n| n["doc:cellValue"] == "Old column")
            .unwrap();
        assert_eq!(old["doc:rowHeader"], "Broadening");
    }

    #[test]
    fn rows_the_break_carries_on_keep_their_columns_and_band() {
        // A price table whose head part opens on a band over its header,
        // the header set as a restated row (no header rows of its own),
        // and a second band over its first rows. The next page carries the
        // rows on with no header and no band of its own until its second.
        let r = |a: &str, b: &str, c: &str| vec![a.to_string(), b.into(), c.into()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            r("Base Period", "", ""),
            r("Labor Category", "Hours", "Rate"),
            r("Year 4", "", ""),
            r("Expert 8", "0", "$407.51"),
        ]);
        a.header_rows = Some(0);
        a.restated_headers = Some(vec![1]);
        a.sub_headers = Some(vec![0, 2]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![
            r("Expert 7", "14", "$378.34"),
            r("Year 5", "", ""),
            r("Expert 6", "3", "$297.83"),
        ]);
        b.header_rows = Some(0);
        b.sub_headers = Some(vec![1]);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let cell = |value: &str| g.iter().find(|n| n["doc:cellValue"] == value).unwrap();
        assert_eq!(cell("14")["doc:columnHeader"], "Hours");
        assert_eq!(cell("$378.34")["doc:columnHeader"], "Rate");
        assert_eq!(cell("14")["doc:sectionLabel"], "Year 4");
        // The part's own band takes over from the one carried.
        assert_eq!(cell("3")["doc:sectionLabel"], "Year 5");
        assert_eq!(cell("3")["doc:columnHeader"], "Hours");
        // No text is added: the carried names are labels on the cells, and
        // the cells are the data rows' alone (3 on the first page, 6 on the
        // second).
        let cells = g.iter().filter(|n| n["@type"] == "doc:TableCell").count();
        assert_eq!(cells, 9);
    }

    #[test]
    fn a_page_repeating_the_head_sets_it_under_no_band() {
        // A balance sheet's page repeats its column names, dates and units
        // at its top, then opens a band of its own: those rows are the
        // head's, not the band's open at the page before's end. Further
        // down, a row like one of the opening ones is data, and keeps the
        // band carried over it.
        let r = |a: &str, b: &str| vec![a.to_string(), b.into()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            r("", "2024"),
            r("", "JPY m"),
            r("Non-current assets", ""),
            r("Goodwill", "10"),
        ]);
        a.header_rows = Some(1);
        a.sub_headers = Some(vec![2]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![r("", "2024"), r("", "JPY m"), r("Patents", "4")]);
        b.header_rows = Some(1);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let units: Vec<&Value> = g.iter().filter(|n| n["doc:cellValue"] == "JPY m").collect();
        assert_eq!(units.len(), 2);
        assert!(units.iter().all(|n| n.get("doc:sectionLabel").is_none()));
        let patents = g.iter().find(|n| n["doc:cellValue"] == "4").unwrap();
        assert_eq!(patents["doc:sectionLabel"], "Non-current assets");
    }

    #[test]
    fn a_label_alone_at_the_foot_carries_no_band_before_it() {
        // The page ends on a band the reading left as a row (`Infections`,
        // no values beside it): the next page's rows are under it, not
        // under the band before it.
        let r = |a: &str, b: &str| vec![a.to_string(), b.into()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            r("Adverse Reaction", "%"),
            r("Endocrine", ""),
            r("Hypothyroidism", "14"),
            r("Infections", ""),
        ]);
        a.header_rows = Some(1);
        a.sub_headers = Some(vec![1]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![r("Upper respiratory tract infection", "13")]);
        b.header_rows = Some(0);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let urti = g.iter().find(|n| n["doc:cellValue"] == "13").unwrap();
        assert!(urti.get("doc:sectionLabel").is_none());
        assert_eq!(urti["doc:columnHeader"], "%");
    }

    #[test]
    fn a_list_of_names_carries_its_band_over_the_break() {
        // A list of subsidiaries, a name to a row under each country's band:
        // a page ending on a name ends on a row like any other, and the next
        // page's names are still that country's.
        let r = |a: &str| vec![a.to_string(), String::new()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            r("United States of America"),
            r("Bunge North America LLC"),
            r("Viterra USA Investment LLC"),
        ]);
        a.header_rows = Some(0);
        a.sub_headers = Some(vec![0]);
        a.merged_left = Some(vec![false, true, false, true, false, true]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![r(""), r("Bunge USA LLC")]);
        b.header_rows = Some(0);
        b.merged_left = Some(vec![false, true, false, true]);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let usa = g
            .iter()
            .find(|n| n["doc:cellValue"] == "Bunge USA LLC")
            .unwrap();
        assert_eq!(usa["doc:sectionLabel"], "United States of America");
    }

    #[test]
    fn a_label_the_break_cut_keeps_the_band_over_it() {
        // The page ends on the first words of a row's label (`Median in`);
        // the next page runs on with the rest, in lower case, beside the
        // row's values: still under the band before.
        let r = |a: &str, b: &str| vec![a.to_string(), b.into()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            r("Endpoint", "Arm A"),
            r("PFS", ""),
            r("Number of events (%)", "507 (80%)"),
            r("Median in", ""),
        ]);
        a.header_rows = Some(1);
        a.sub_headers = Some(vec![1]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![r("months (95% CI)", "5.4 (4.3, 6.2)")]);
        b.header_rows = Some(0);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let median = g
            .iter()
            .find(|n| n["doc:cellValue"] == "5.4 (4.3, 6.2)")
            .unwrap();
        assert_eq!(median["doc:sectionLabel"], "PFS");
    }

    #[test]
    fn a_band_runs_on_through_a_page_of_its_rows_alone() {
        // Three pages: the band opens on the first, the second holds one of
        // its rows and nothing else, the third carries on.
        let r = |a: &str, b: &str| vec![a.to_string(), b.into()];
        let part = |id: &str, page: usize, rows: Vec<Vec<String>>| {
            let mut t = el("doco:Table", "", None);
            t.id = id.into();
            t.page = page;
            t.cells = Some(rows);
            t.header_rows = Some(1);
            t
        };
        let mut a = part(
            "elem-00001",
            0,
            vec![
                r("Contaminant", "MCL"),
                r("A. Microbiological", ""),
                r("1f. E. coli", "TT"),
            ],
        );
        a.sub_headers = Some(vec![1]);
        let mut b = part(
            "elem-00002",
            1,
            vec![r("Contaminant", "MCL"), r("1g. E. coli", "Zero")],
        );
        b.continues = Some("elem-00001".into());
        let mut c = part(
            "elem-00003",
            2,
            vec![r("Contaminant", "MCL"), r("2a. Turbidity", "1 NTU")],
        );
        c.continues = Some("elem-00002".into());
        let g = graph(&[a, b, c]);
        let cell = |value: &str| g.iter().find(|n| n["doc:cellValue"] == value).unwrap();
        assert_eq!(cell("Zero")["doc:sectionLabel"], "A. Microbiological");
        assert_eq!(cell("1 NTU")["doc:sectionLabel"], "A. Microbiological");
    }

    #[test]
    fn a_page_restating_its_title_carries_no_band() {
        // A budget table's page sets its title and years again in rows with
        // no label of their own: the band open at the page before's end
        // (a total read as a band) names none of them.
        let r = |a: &str, b: &str| vec![a.to_string(), b.into()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            r("Science programs", "8,717"),
            r("Total, General science", ""),
            r("", "17,114"),
        ]);
        a.header_rows = Some(0);
        a.sub_headers = Some(vec![1]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![
            r("", "Table 15-1."),
            r("250 General Science:", "2025"),
        ]);
        b.header_rows = Some(0);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a.clone(), b.clone()]);
        let year = g.iter().find(|n| n["doc:cellValue"] == "2025").unwrap();
        assert!(year.get("doc:sectionLabel").is_none());
        // Nor where the page restates its years beside a label of its own.
        let mut b2 = b;
        b2.cells = Some(vec![r("250 General Science:", "2025"), r("Programs", "9")]);
        let g2 = graph(&[a, b2]);
        let year = g2.iter().find(|n| n["doc:cellValue"] == "2025").unwrap();
        assert!(year.get("doc:sectionLabel").is_none());
        let title = g
            .iter()
            .find(|n| n["doc:cellValue"] == "Table 15-1.")
            .unwrap();
        assert!(title.get("doc:sectionLabel").is_none());
    }

    #[test]
    fn a_part_split_on_the_same_page_carries_no_band() {
        // A schedule parted by a rule under its last group's closing row:
        // the carrying amounts under the rule are no part of that group.
        let r = |a: &str, b: &str| vec![a.to_string(), b.into()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            r("", "Patents"),
            r("Depreciation", ""),
            r("Closing balance", "421"),
        ]);
        a.header_rows = Some(1);
        a.sub_headers = Some(vec![1]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.cells = Some(vec![r("Carrying amount", "50")]);
        b.header_rows = Some(0);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let fifty = g.iter().find(|n| n["doc:cellValue"] == "50").unwrap();
        assert!(fifty.get("doc:sectionLabel").is_none());
        assert_eq!(fifty["doc:columnHeader"], "Patents");
    }

    #[test]
    fn parts_the_page_does_not_place_carry_their_band() {
        // An HTML list cut into tables at its page breaks: every element is
        // page 0 and has no box, and the later table opens on an empty
        // sizing row before the rows still under the earlier one's band.
        let r = |a: &str, b: &str| vec![a.to_string(), b.into()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.bbox = None;
        a.cells = Some(vec![
            r("Name", "Jurisdiction"),
            r("United States of America", ""),
            r("Example Holdings LLC", "Delaware"),
        ]);
        a.header_rows = Some(1);
        a.sub_headers = Some(vec![1]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.bbox = None;
        b.cells = Some(vec![r("", ""), r("Example USA LLC", "Delaware")]);
        b.header_rows = Some(0);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let usa = g
            .iter()
            .find(|n| n["doc:cellValue"] == "Example USA LLC")
            .unwrap();
        assert_eq!(usa["doc:sectionLabel"], "United States of America");
        assert_eq!(usa["doc:columnHeader"], "Name");
    }

    #[test]
    fn a_break_in_the_carried_rows_ends_their_band() {
        // Rows carried on under a band until a blank row the table set
        // between its groups: the rows after it have no band over them.
        let r = |a: &str, b: &str| vec![a.to_string(), b.into()];
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            r("Name", "Value"),
            r("Mass Spectrometer Conditions", ""),
            r("Gas", "Nitrogen"),
        ]);
        a.header_rows = Some(1);
        a.sub_headers = Some(vec![1]);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![r("MRM 1", "74 amu"), r("Note", "See text")]);
        b.header_rows = Some(0);
        b.section_breaks = Some(vec![1]);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let cell = |value: &str| g.iter().find(|n| n["doc:cellValue"] == value).unwrap();
        assert_eq!(
            cell("74 amu")["doc:sectionLabel"],
            "Mass Spectrometer Conditions"
        );
        assert_eq!(cell("74 amu")["doc:columnHeader"], "Value");
        assert!(cell("See text").get("doc:sectionLabel").is_none());
    }

    #[test]
    fn a_header_split_by_the_break_names_columns_by_both_parts() {
        let mut a = el("doco:Table", "", None);
        a.id = "elem-00001".into();
        a.cells = Some(vec![
            vec!["Reaction".into(), "Drug".into(), "".into()],
            vec!["".into(), "*".into(), "".into()],
        ]);
        a.header_rows = Some(1);
        let mut left = vec![false; 6];
        left[2] = true; // `Drug` spans both of its grade columns
        a.merged_left = Some(left);
        let mut b = el("doco:Table", "", None);
        b.id = "elem-00002".into();
        b.page = 1;
        b.cells = Some(vec![
            vec!["".into(), "All grades".into(), "Grades 3-4".into()],
            vec!["Diarrhea".into(), "56".into(), "11".into()],
        ]);
        b.header_rows = Some(1);
        b.continues = Some("elem-00001".into());
        let g = graph(&[a, b]);
        let eleven = g.iter().find(|n| n["doc:cellValue"] == "11").unwrap();
        assert_eq!(eleven["doc:columnHeader"], "Drug / Grades 3-4");
        assert_eq!(eleven["doc:rowHeader"], "Diarrhea");
    }

    #[test]
    fn a_value_beside_a_group_label_is_no_part_of_the_rows_name() {
        // A property wrapped down the rows of its two test methods, each row
        // with its value: `0 / 0` and `<5%` are figures, not labels that
        // tell the rows apart. A label beside it still does (`Field`).
        let mut t = el("doco:Table", "", None);
        t.cells = Some(
            [
                ["Property", "Value", "Test"],
                ["Surface burning", "0 / 0", "Method A"],
                ["", "<5%", "Method B"],
                ["Hardness", "Field", "Method C"],
                ["", "Edge", "Method D"],
            ]
            .iter()
            .map(|r| r.iter().map(|c| c.to_string()).collect())
            .collect(),
        );
        t.header_rows = Some(1);
        let mut down = vec![false; 15];
        down[6] = true;
        down[12] = true;
        t.merged_down = Some(down);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let header = |v: &str| {
            cells.iter().find(|c| c["doc:cellValue"] == v).unwrap()["doc:rowHeader"].clone()
        };
        assert_eq!(header("Method A"), "Surface burning");
        assert_eq!(header("Method B"), "Surface burning");
        assert_eq!(header("Method D"), "Hardness / Edge");
    }

    #[test]
    fn a_value_set_across_headed_columns_is_each_columns() {
        // Two models' columns, the warranty centred across both; a merely
        // unruled run holds its value in its first column; a run under one
        // header stays one cell.
        let table = |spread: bool, head: [&str; 3]| {
            let mut t = el("doco:Table", "", None);
            t.cells = Some(
                [
                    head,
                    ["Warranty", "2 years", ""],
                    ["Weight", "11 kg", "12 kg"],
                ]
                .iter()
                .map(|r| r.iter().map(|c| c.to_string()).collect())
                .collect(),
            );
            t.header_rows = Some(1);
            let mut left = vec![false; 9];
            left[5] = true;
            t.merged_left = Some(left);
            let mut sp = vec![false; 9];
            sp[4] = spread;
            t.spread_left = Some(sp);
            find(&graph(&[t]), "doc:TableCell")
                .into_iter()
                .filter(|c| c["doc:cellValue"] == "2 years")
                .map(|c| c["doc:columnHeader"].as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        let models = ["Specifications", "M17 Series", "M21 Series"];
        assert_eq!(table(true, models), ["M17 Series", "M21 Series"]);
        assert_eq!(table(false, models), ["M17 Series"]);
        assert_eq!(table(true, ["Specifications", "Value", ""]), ["Value"]);
        // Across one stacked header's columns, its attributes, a value
        // describes the group: written once, named by it.
        let grouped = [
            "Product",
            "Description / Screen size",
            "Description / Power supply",
        ];
        assert_eq!(table(true, grouped), ["Description"]);
    }

    #[test]
    fn a_value_merged_down_is_on_every_row_of_the_text() {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["H1".into(), "H2".into()],
            vec!["Alpha".into(), "1".into()],
            vec!["".into(), "2".into()],
        ]);
        // Row 2's first cell continues Alpha from the row above.
        t.merged_down = Some(vec![false, false, false, false, true, false]);
        let text = to_text(std::slice::from_ref(&t));
        assert_eq!(text.trim(), "H1\tH2\nAlpha\t1\nAlpha\t2");
        assert_eq!(text_len(std::slice::from_ref(&t)), text.len());
        // Made into a string of the length it is given, the text takes
        // the one block that string was made with.
        let mut into = String::with_capacity(text.len());
        let block = into.as_ptr();
        to_text_into(std::slice::from_ref(&t), &mut into);
        assert_eq!(into, text);
        assert_eq!((into.as_ptr(), into.capacity()), (block, text.len()));
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let filled = cells
            .iter()
            .find(|c| c["doc:rowIndex"] == json!(1) && c["doc:columnIndex"] == json!(0))
            .expect("filled-down cell");
        assert_eq!(filled["doc:cellValue"], "Alpha");
        // Its offsets cut its own copy out of the projection, on its row.
        let chars: Vec<char> = text.chars().collect();
        let (b, e) = (
            filled["nif:beginIndex"].as_u64().unwrap() as usize,
            filled["nif:endIndex"].as_u64().unwrap() as usize,
        );
        assert_eq!(chars[b..e].iter().collect::<String>(), "Alpha");
        assert!(chars[..b].iter().filter(|c| **c == '\n').count() == 2);
    }

    #[test]
    fn a_row_under_a_group_and_its_sub_group_is_named_by_all_three() {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec![
                "Product".into(),
                "Type".into(),
                "Specifications".into(),
                "Part No.".into(),
            ],
            vec![
                "Backplane".into(),
                "Conventional".into(),
                "5-module".into(),
                "BP05".into(),
            ],
            vec!["".into(), "".into(), "7-module".into(), "BP07".into()],
            vec!["".into(), "H type".into(), "8 slots".into(), "BP11".into()],
            vec![
                "".into(),
                "".into(),
                "8 slots, expansion".into(),
                "BP10".into(),
            ],
        ]);
        // The product spans its four rows, each type its two.
        let mut md = vec![false; 20];
        md[8] = true;
        md[9] = true;
        md[12] = true;
        md[16] = true;
        md[17] = true;
        t.merged_down = Some(md);
        t.header_rows = Some(1);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let row_of = |value: &str| {
            cells.iter().find(|c| c["doc:cellValue"] == value).unwrap()["doc:rowHeader"].clone()
        };
        assert_eq!(row_of("BP07"), "Backplane / Conventional / 7-module");
        assert_eq!(row_of("BP11"), "Backplane / H type / 8 slots");
        assert_eq!(row_of("BP10"), "Backplane / H type / 8 slots, expansion");
        // A cell among the groups is named by those left of it.
        assert_eq!(row_of("7-module"), "Backplane / Conventional");
        assert_eq!(row_of("H type"), "Backplane");
    }

    #[test]
    fn a_column_spanning_the_groups_rows_says_more_of_the_group() {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec![
                "Tip".into(),
                "Colour".into(),
                "Max. volume".into(),
                "Volume".into(),
                "Error".into(),
            ],
            vec![
                "0.1 mL".into(),
                "white".into(),
                "100 µL".into(),
                "10 µL".into(),
                "±1.6 %".into(),
            ],
            vec![
                "".into(),
                "".into(),
                "".into(),
                "50 µL".into(),
                "±0.8 %".into(),
            ],
        ]);
        // The tip, its colour and its volume all span the group's two rows.
        let mut md = vec![false; 15];
        md[10] = true;
        md[11] = true;
        md[12] = true;
        t.merged_down = Some(md);
        t.header_rows = Some(1);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let error = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "±0.8 %")
            .unwrap();
        assert_eq!(error["doc:rowHeader"], "0.1 mL / white");
    }

    #[test]
    fn a_cell_carries_its_stored_value_typed_beside_its_text() {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["Region".into(), "Share".into()],
            vec!["North".into(), "12%".into()],
            vec!["".into(), "7%".into()],
        ]);
        let dec = |v: &str| Some(crate::Datum::new("xsd:decimal", v));
        t.datums = Some(vec![
            vec![None, None],
            vec![None, dec("0.12345")],
            vec![None, dec("0.0701")],
        ]);
        // Row 2's region continues North from the row above.
        t.merged_down = Some(vec![false, false, false, false, true, false]);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let cell = |row: u64, col: u64| {
            cells
                .iter()
                .find(|c| c["doc:rowIndex"] == json!(row) && c["doc:columnIndex"] == json!(col))
                .unwrap()
        };
        assert_eq!(cell(0, 1)["doc:cellValue"], "12%");
        assert_eq!(
            cell(0, 1)["doc:cellDatum"],
            json!({ "@value": "0.12345", "@type": "xsd:decimal" })
        );
        assert_eq!(cell(1, 1)["doc:cellDatum"]["@value"], "0.0701");
        assert!(cell(0, 0).get("doc:cellDatum").is_none(), "text is text");
        assert_eq!(cell(1, 0)["doc:cellValue"], "North");
        assert!(cell(1, 0).get("doc:cellDatum").is_none());
    }

    #[test]
    fn a_stacked_header_names_each_column_by_its_path() {
        // Item and Qty span both header rows; Price spans Unit and Line.
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["Item".into(), "Qty".into(), "Price".into(), "".into()],
            vec!["".into(), "".into(), "Unit".into(), "Line".into()],
            vec![
                "Fish pie".into(),
                "2".into(),
                "14.50".into(),
                "29.00".into(),
            ],
        ]);
        t.header_rows = Some(2);
        let mut ml = vec![false; 12];
        ml[3] = true;
        let mut md = vec![false; 12];
        md[4] = true;
        md[5] = true;
        t.merged_left = Some(ml);
        t.merged_down = Some(md);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let header = |v: &str| {
            cells.iter().find(|c| c["doc:cellValue"] == v).unwrap()["doc:columnHeader"].clone()
        };
        assert_eq!(header("Fish pie"), "Item", "a rowspan label appears once");
        assert_eq!(header("2"), "Qty");
        assert_eq!(header("14.50"), "Price / Unit");
        assert_eq!(
            header("29.00"),
            "Price / Line",
            "the banner reaches every column it spans"
        );
        assert!(cells.iter().all(|c| c["doc:rowIndex"] == json!(0)));
    }

    #[test]
    fn a_single_header_row_names_every_column_it_spans() {
        // One header row: its label, verbatim, under each column it spans,
        // as a filer sets a period over its currency sign and its value.
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["Item".into(), "Price".into(), "".into()],
            vec!["Fish pie".into(), "14.50".into(), "29.00".into()],
        ]);
        t.header_rows = Some(1);
        t.merged_left = Some(vec![false, false, true, false, false, false]);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        let line = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "29.00")
            .unwrap();
        assert_eq!(line["doc:columnHeader"], "Price");
        let unit = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "14.50")
            .unwrap();
        assert_eq!(unit["doc:columnHeader"], "Price");
    }

    #[test]
    fn headerless_table_emits_all_rows_as_data_without_column_headers() {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["".into(), "6,785".into()],
            vec!["Gold".into(), "11,037".into()],
        ]);
        t.header_rows = Some(0);
        let g = graph(&[t]);
        let cells = find(&g, "doc:TableCell");
        // Every cell of row 0 and row 1 materialises as data, the empty one
        // too.
        assert_eq!(cells.len(), 4);
        let first = cells
            .iter()
            .find(|c| c["doc:cellValue"] == "6,785")
            .unwrap();
        assert_eq!(first["doc:rowIndex"], json!(0));
        assert!(first.get("doc:columnHeader").is_none());
    }

    #[test]
    fn every_element_is_stamped_with_source_doc_page_and_bbox() {
        let g = graph(&[el("doco:Paragraph", "x", None)]);
        let p = &find(&g, "doco:Paragraph")[0];
        assert_eq!(p["doc:sourceDocument"]["@id"], "urn:test:doc");
        assert_eq!(p["doc:pageIndex"], json!(0));
        assert_eq!(p["doc:bbox"], "10.00,20.00,110.00,40.00");
        // Structural wrappers are stamped too (retract-on-rerun must catch them).
        let doc = &find(&g, "foaf:Document")[0];
        assert_eq!(doc["doc:sourceDocument"]["@id"], "urn:test:doc");
    }

    #[test]
    fn parse_warnings_are_declared_on_the_document_node() {
        use crate::element::ParseWarning;
        let els = vec![el("doco:Paragraph", "Review memo", None)];
        let o = DocoOptions {
            warnings: vec![ParseWarning {
                page: 2,
                kind: "ImageDecodeFailure".into(),
                count: 3,
            }],
            ..opts()
        };
        let v: Value = serde_json::from_str(&doco(&els, &o)).unwrap();
        let g = v["@graph"].as_array().unwrap();
        assert_eq!(
            find(g, "foaf:Document")[0]["doc:parseWarnings"],
            json!({ "@type": "@json", "@value": [
                { "pageIndex": 2, "kind": "ImageDecodeFailure", "count": 3 }
            ] })
        );
        assert!(find(&graph(&els), "foaf:Document")[0]
            .get("doc:parseWarnings")
            .is_none());
    }

    #[test]
    fn unread_regions_are_declared_on_the_document_node() {
        use crate::element::UnreadRegion;
        let els = vec![el("doco:Paragraph", "Review memo", None)];
        let o = DocoOptions {
            unread_regions: vec![UnreadRegion {
                page: 0,
                bbox: BBox {
                    x0: 56.0,
                    y0: 582.0,
                    x1: 556.0,
                    y1: 732.0,
                },
                reason: "Region".into(),
            }],
            ..opts()
        };
        let v: Value = serde_json::from_str(&doco(&els, &o)).unwrap();
        let g = v["@graph"].as_array().unwrap();
        let doc = find(g, "foaf:Document")[0];
        // A JSON literal, the box written as `doc:bbox` writes one.
        assert_eq!(
            doc["doc:unreadRegions"],
            json!({ "@type": "@json", "@value": [
                { "pageIndex": 0, "bbox": "56.00,582.00,556.00,732.00", "reason": "Region" }
            ] })
        );
        // None, no key: a document read whole says nothing.
        let quiet = &graph(&els);
        assert!(find(quiet, "foaf:Document")[0]
            .get("doc:unreadRegions")
            .is_none());
    }

    #[test]
    fn an_unread_image_is_listed_on_the_document_by_its_figure() {
        let o = DocoOptions {
            base_iri: "urn:test".into(),
            unread_images: vec![crate::element::UnreadImage {
                figure: "figure-0-1".into(),
                image: "m1".into(),
                part: "word/media/image1.png".into(),
                reason: "NotRead".into(),
            }],
            ..Default::default()
        };
        let v: Value = serde_json::from_str(&doco(&[], &o)).unwrap();
        let doc = &v["@graph"][0];
        assert_eq!(doc["doc:unreadImages"]["@type"], "@json");
        assert_eq!(
            doc["doc:unreadImages"]["@value"],
            serde_json::json!([{
                "figure": "figure-0-1", "image": "m1",
                "part": "word/media/image1.png", "reason": "NotRead"
            }])
        );
        // Nothing unread, nothing said.
        let v: Value = serde_json::from_str(&doco(&[], &opts())).unwrap();
        assert!(v["@graph"][0].get("doc:unreadImages").is_none());
    }

    #[test]
    fn the_document_node_says_which_bytes_it_was_read_from() {
        let sha = "661511bb2b30c4e8a9f2d71b05e3c6a48f90d2b17e5a3c8f4b6d1e09a7c25f3e";
        let o = DocoOptions {
            base_iri: "urn:test".into(),
            sha256: Some(sha.into()),
            source_name: Some("Q3 report.pdf".into()),
            attachments: vec![Attachment {
                filename: Some("quote.pdf".into()),
                content_type: "application/pdf".into(),
                size: 3,
                sha256: crate::sha256_hex(b"pdf"),
                inline: false,
            }],
            ..Default::default()
        };
        let v: Value = serde_json::from_str(&doco(&[], &o)).unwrap();
        let doc = &v["@graph"][0];
        assert_eq!(doc["@type"], "foaf:Document");
        assert_eq!(doc["doc:sha256"], sha);
        assert_eq!(doc["doc:sourceName"], "Q3 report.pdf");
        assert_eq!(
            doc["doc:attachments"]["@value"][0]["sha256"],
            "c35b21d6ca39aa7cc3b79a705d989f1a6e88b99ab43988d74048799e3db926a3"
        );
    }

    #[test]
    fn the_document_node_lists_its_ocr_readings_with_their_confidence() {
        use crate::element::OcrReading;
        // None read: nothing is said.
        let v: Value = serde_json::from_str(&doco(&[], &opts())).unwrap();
        assert!(v["@graph"][0].get("doc:ocrReadings").is_none());
        let o = DocoOptions {
            ocr_readings: vec![
                OcrReading {
                    page: Some(0),
                    image: None,
                    crop: "r1".into(),
                    engine: Some("oar-ocr".into()),
                    words: 12,
                    mean_confidence: Some(0.9812),
                    min_confidence: Some(0.4),
                    set_aside: None,
                },
                OcrReading {
                    page: None,
                    image: Some("m2".into()),
                    crop: "full".into(),
                    engine: None,
                    words: 3,
                    mean_confidence: None,
                    min_confidence: None,
                    set_aside: Some("noise".into()),
                },
            ],
            ..opts()
        };
        let v: Value = serde_json::from_str(&doco(&[], &o)).unwrap();
        let r = &v["@graph"][0]["doc:ocrReadings"];
        assert_eq!(r["@type"], "@json");
        assert_eq!(
            r["@value"],
            json!([
                {"pageIndex": 0, "crop": "r1", "engine": "oar-ocr", "words": 12,
                 "meanConfidence": 0.9812, "minConfidence": 0.4},
                {"image": "m2", "crop": "full", "words": 3, "setAside": "noise"}
            ])
        );
    }

    #[test]
    fn a_table_is_stamped_and_its_cells_are_reached_through_it() {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["Item".into(), "Price".into()],
            vec!["Fish pie".into(), "14.50".into()],
        ]);
        let g = graph(&[t]);
        let table = &find(&g, "doco:Table")[0];
        assert_eq!(table["doc:sourceDocument"]["@id"], "urn:test:doc");
        let cells = find(&g, "doc:TableCell");
        assert_eq!(cells.len(), 2);
        for cell in cells {
            assert!(cell.get("doc:sourceDocument").is_none());
            assert!(table["po:contains"]
                .as_array()
                .unwrap()
                .contains(&cell["@id"]));
        }
    }

    #[test]
    fn minted_iris_stay_in_the_base_iris_namespace() {
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["A".into(), "B".into()],
            vec!["1".into(), "2".into()],
        ]);
        let els = vec![el("doco:SectionTitle", "Prices", Some(1)), t];
        let g = graph(&els);
        let ids: Vec<&str> = g.iter().map(|n| n["@id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            [
                "urn:test-element-0",
                "urn:test-element-1",
                "urn:test-section-2",
                "urn:test-element-3",
                "urn:test-table-4",
                "urn:test-cell-5",
                "urn:test-cell-6",
            ]
        );
        // A base ending in a delimiter is a namespace of its own, and the
        // caller's choice.
        let o = DocoOptions {
            base_iri: "https://example.org/doc/7f3a/".into(),
            ..Default::default()
        };
        let v: Value = serde_json::from_str(&doco(&els, &o)).unwrap();
        assert_eq!(
            v["@graph"][0]["@id"],
            "https://example.org/doc/7f3a/element-0"
        );
    }

    #[test]
    fn a_default_base_is_the_stem_as_a_slug_and_the_hash() {
        let sha = "661511bb2b30c4e8a9f2d71b05e3c6a48f90d2b17e5a3c8f4b6d1e09a7c25f3e";
        assert_eq!(
            default_base_iri(Some("report"), sha),
            "urn:fluree-doc-parse:report-661511bb2b30"
        );
        // Nothing that is not allowed in an IRI, and nothing that moves
        // where a store splits one.
        assert_eq!(
            default_base_iri(Some("Invoice #12 final"), sha),
            "urn:fluree-doc-parse:Invoice-12-final-661511bb2b30"
        );
        assert_eq!(slug("Résumé 2024"), "Résumé-2024");
        assert_eq!(slug("a/b:c?d"), "a-b-c-d");
        assert_eq!(slug("  --report.v2--  "), "report.v2");
        // Standard input has no name, only bytes.
        assert_eq!(
            default_base_iri(None, sha),
            "urn:fluree-doc-parse:661511bb2b30"
        );
        assert_eq!(
            default_base_iri(Some("###"), sha),
            "urn:fluree-doc-parse:661511bb2b30"
        );
    }

    #[test]
    fn label_truncates_but_is_string_survives() {
        let long = "x".repeat(150);
        let g = graph(&[el("doco:Paragraph", &long, None)]);
        let p = &find(&g, "doco:Paragraph")[0];
        assert_eq!(p["nif:isString"].as_str().unwrap().chars().count(), 150);
        assert_eq!(p["rdfs:label"].as_str().unwrap().chars().count(), 101);
    }

    #[test]
    fn a_link_becomes_a_node_the_element_references() {
        let mut e = el("doco:Paragraph", "see the filing now", None);
        e.links = Some(vec![
            crate::element::Link::uri("https://sec.example/x").spanning(4, 14)
        ]);
        let g = graph(&[e]);
        let link = find(&g, "doc:Link");
        assert_eq!(link.len(), 1);
        assert_eq!(
            link[0]["doc:linkTarget"],
            json!({ "@value": "https://sec.example/x", "@type": "xsd:anyURI" })
        );
        assert_eq!(link[0]["nif:isString"], "the filing");

        // The anchor's offsets index the text projection, exactly as an
        // element's do.
        let para = find(&g, "doco:Paragraph");
        let s = link[0]["nif:beginIndex"].as_u64().unwrap() as usize;
        let t = link[0]["nif:endIndex"].as_u64().unwrap() as usize;
        assert_eq!(s, para[0]["nif:beginIndex"].as_u64().unwrap() as usize + 4);
        assert_eq!(t - s, 10);

        let id = link[0]["@id"].as_str().unwrap();
        assert_eq!(para[0]["doc:link"][0], id);
    }

    #[test]
    fn a_turn_carries_its_speaker_and_times_and_its_text_carries_no_time() {
        let mut e = el("doco:Paragraph", "Ada Park: Renewal is at risk.", None);
        e.bbox = None;
        e.turn = Some(crate::element::Turn::new(
            Some("Ada Park".into()),
            272_404,
            279_000,
        ));
        let g = graph(std::slice::from_ref(&e));
        let p = &find(&g, "doco:Paragraph")[0];
        assert_eq!(p["doc:speaker"], "Ada Park");
        assert_eq!(p["doc:startMs"], json!(272_404));
        assert_eq!(p["doc:endMs"], json!(279_000));
        assert!(p.get("doc:bbox").is_none());
        assert_eq!(to_text(&[e]), "Ada Park: Renewal is at risk.\n");
    }

    /// A figure of two fragments, described, between two paragraphs.
    fn described_figure() -> Vec<Element> {
        let mut a = el("doco:Figure", "Sales", None);
        a.figure = Some("figure-0-1".into());
        let mut b = el("doco:Figure", "40%", None);
        b.figure = Some("figure-0-1".into());
        vec![
            el("doco:Paragraph", "Before the chart.", None),
            a,
            b,
            Element::description(
                "A bar chart of sales by region, rising.",
                Some("figure-0-1".into()),
                "vlm",
            ),
            el("doco:Paragraph", "After the chart.", None),
        ]
    }

    /// What the offsets of `node` cut out of `text`, in characters.
    fn cut_out(text: &str, node: &Value) -> String {
        let b = node["nif:beginIndex"].as_u64().unwrap() as usize;
        let e = node["nif:endIndex"].as_u64().unwrap() as usize;
        text.chars().skip(b).take(e - b).collect()
    }

    #[test]
    fn a_description_is_in_the_text_after_its_figure_and_its_node_says_what_it_describes() {
        let els = described_figure();
        let text = to_text(&els);
        assert_eq!(
            text,
            "Before the chart.\n\nSales\n\n40%\n\n\
             A bar chart of sales by region, rising.\n\nAfter the chart.\n"
        );
        let g = graph(&els);
        let d = &find(&g, "doc:Description")[0];
        assert_eq!(cut_out(&text, d), "A bar chart of sales by region, rising.");
        assert_eq!(d["nif:isString"], "A bar chart of sales by region, rising.");
        assert_eq!(d["doc:provenance"], "vlm");
        assert_eq!(d["doc:evidence"], "model");
        // Every node of the figure it describes, and no fragment's id.
        let figures: Vec<Value> = find(&g, "doco:Figure")
            .iter()
            .map(|f| json!({ "@id": f["@id"] }))
            .collect();
        assert_eq!(figures.len(), 2);
        assert_eq!(d["doc:describes"], Value::Array(figures));
        assert!(d.get("doc:figure").is_none());
        // Every other element keeps its offsets: cutting its text out.
        for p in find(&g, "doco:Paragraph") {
            assert_eq!(cut_out(&text, p), p["nif:isString"].as_str().unwrap());
        }
    }

    #[test]
    fn a_description_shifts_the_offsets_after_it_by_its_own_block_alone() {
        let with = described_figure();
        let without: Vec<Element> = with
            .iter()
            .filter(|e| e.kind != crate::element::DESCRIPTION)
            .cloned()
            .collect();
        let after = |els: &[Element]| {
            let g = graph(els);
            let p = find(&g, "doco:Paragraph")[1].clone();
            p["nif:beginIndex"].as_u64().unwrap()
        };
        let added = "A bar chart of sales by region, rising.\n\n"
            .chars()
            .count() as u64;
        assert_eq!(after(&with), after(&without) + added);
        // And before it, nothing moves.
        let g = (graph(&with), graph(&without));
        for (a, b) in find(&g.0, "doco:Figure")
            .iter()
            .zip(find(&g.1, "doco:Figure"))
        {
            assert_eq!(a["nif:beginIndex"], b["nif:beginIndex"]);
        }
    }

    #[test]
    fn a_description_read_before_any_figure_it_names_points_at_none() {
        let mut fig = el("doco:Figure", "Sales", None);
        fig.figure = Some("figure-0-1".into());
        let d = Element::description("A chart.", Some("figure-0-1".into()), "vlm");
        let lone = Element::description("A photograph of a harbour.", None, "vlm");
        let g = graph(&[d, fig, lone]);
        for d in find(&g, "doc:Description") {
            assert!(d.get("doc:describes").is_none(), "{d}");
            assert!(d.get("nif:beginIndex").is_some());
        }
    }

    #[test]
    fn a_figure_described_twice_has_two_descriptions_pointing_at_it() {
        let mut fig = el("doco:Figure", "", None);
        fig.figure = Some("figure-0-2".into());
        let one = Element::description("A logo.", Some("figure-0-2".into()), "vlm");
        let two = Element::description("A red logo.", Some("figure-0-2".into()), "vlm");
        let els = [fig, one, two];
        let text = to_text(&els);
        assert_eq!(text, "A logo.\n\nA red logo.\n");
        let g = graph(&els);
        let fig_id = find(&g, "doco:Figure")[0]["@id"].clone();
        let ds = find(&g, "doc:Description");
        assert_eq!(ds.len(), 2);
        for d in ds {
            assert_eq!(d["doc:describes"], json!([{ "@id": fig_id }]));
            assert_eq!(cut_out(&text, d), d["nif:isString"].as_str().unwrap());
        }
    }

    #[test]
    fn speech_text_on_the_screen_and_a_shot_share_one_timeline() {
        use crate::element::{TimeSpan, Turn};
        let mut said = el("doco:Paragraph", "Ada Park: Sales rose.", None);
        said.turn = Some(Turn::new(Some("Ada Park".into()), 1_000, 4_000));
        let shown = Element {
            time: Some(Box::new(TimeSpan::new(2_000, 6_500))),
            on_screen: true,
            ..el("doco:Paragraph", "Q3 RESULTS", None)
        };
        let shot = Element {
            time: Some(Box::new(TimeSpan::new(0, 7_000))),
            ..Element::description("A woman at a lectern before a screen.", None, "vlm")
        };
        let flash = Element {
            time: Some(Box::new(TimeSpan::new(7_000, 7_000))),
            on_screen: true,
            ..el("doco:Paragraph", "www.example.com", None)
        };
        let els = [shot, said, shown, flash];
        let text = to_text(&els);
        let g = graph(&els);
        let ps = find(&g, "doco:Paragraph");
        let d = &find(&g, "doc:Description")[0];
        assert_eq!(ps[0]["doc:speaker"], "Ada Park");
        assert!(ps[0].get("doc:onScreen").is_none());
        assert_eq!(
            (ps[0]["doc:startMs"].clone(), ps[0]["doc:endMs"].clone()),
            (json!(1_000), json!(4_000))
        );
        assert_eq!(ps[1]["doc:onScreen"], true);
        assert!(ps[1].get("doc:speaker").is_none());
        assert_eq!(
            (ps[1]["doc:startMs"].clone(), ps[1]["doc:endMs"].clone()),
            (json!(2_000), json!(6_500))
        );
        // An instant is a span from one time to the same.
        assert_eq!(
            (ps[2]["doc:startMs"].clone(), ps[2]["doc:endMs"].clone()),
            (json!(7_000), json!(7_000))
        );
        assert_eq!(
            (d["doc:startMs"].clone(), d["doc:endMs"].clone()),
            (json!(0), json!(7_000))
        );
        assert!(d.get("doc:speaker").is_none() && d.get("doc:onScreen").is_none());
        assert!(d.get("doc:describes").is_none());
        for n in ps.iter().chain([d]) {
            assert_eq!(cut_out(&text, n), n["nif:isString"].as_str().unwrap());
        }
        // No time in the text.
        assert!(!text.contains("00:0"));
    }

    #[test]
    fn the_document_node_lists_the_description_readings_taken() {
        let reading = crate::element::DescriptionReading {
            figure: Some("figure-0-1".into()),
            image: None,
            page: Some(0),
            time: None,
            model: Some("a-model".into()),
            prompt: "describe-image-v1".into(),
            sent: crate::element::Sent {
                mime: "image/png".into(),
                bytes: 1_204,
                width: Some(640),
                height: Some(480),
                duration_ms: None,
            },
            dropped: None,
        };
        let dropped = crate::element::DescriptionReading {
            figure: Some("figure-0-2".into()),
            dropped: Some("empty".into()),
            ..reading.clone()
        };
        let o = DocoOptions {
            description_readings: vec![dropped.clone(), reading],
            ..opts()
        };
        let v: Value = serde_json::from_str(&doco(&described_figure(), &o)).unwrap();
        let doc = &find(v["@graph"].as_array().unwrap(), "foaf:Document")[0];
        assert_eq!(doc["doc:descriptionReadings"]["@type"], "@json");
        let listed = doc["doc:descriptionReadings"]["@value"].as_array().unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        let r = &listed[0];
        assert_eq!(r["figure"], "figure-0-1");
        assert_eq!(r["prompt"], "describe-image-v1");
        assert_eq!(r["pageIndex"], 0);
        assert_eq!(r["sent"]["bytes"], 1_204);
        // None taken, none listed.
        let o = DocoOptions {
            description_readings: vec![dropped],
            ..opts()
        };
        let v: Value = serde_json::from_str(&doco(&described_figure(), &o)).unwrap();
        assert!(find(v["@graph"].as_array().unwrap(), "foaf:Document")[0]
            .get("doc:descriptionReadings")
            .is_none());
        // None asked, none listed.
        let g = graph(&described_figure());
        assert!(find(&g, "foaf:Document")[0]
            .get("doc:descriptionReadings")
            .is_none());
    }

    #[test]
    fn the_document_node_lists_its_transcription_readings_with_their_duration() {
        let reading = crate::element::TranscriptionReading {
            time: crate::element::TimeSpan::new(0, 90_000),
            model: Some("a-model".into()),
            prompt: "transcribe-audio-v1".into(),
            sent: crate::element::Sent {
                mime: "audio/mp3".into(),
                bytes: 360_000,
                width: None,
                height: None,
                duration_ms: Some(90_000),
            },
            decoder: None,
        };
        let o = DocoOptions {
            transcription_readings: vec![reading],
            ..opts()
        };
        let v: Value = serde_json::from_str(&doco(&described_figure(), &o)).unwrap();
        let doc = &find(v["@graph"].as_array().unwrap(), "foaf:Document")[0];
        assert_eq!(doc["doc:transcriptionReadings"]["@type"], "@json");
        let r = &doc["doc:transcriptionReadings"]["@value"][0];
        assert_eq!(r["prompt"], "transcribe-audio-v1");
        assert_eq!(
            (r["time"]["start_ms"].clone(), r["time"]["end_ms"].clone()),
            (json!(0), json!(90_000))
        );
        assert_eq!(r["sent"]["duration_ms"], 90_000);
        assert!(r["sent"].get("width").is_none());
        assert!(r.get("decoder").is_none());
        for absent in ["description", "subtitle", "frame"] {
            assert!(doc.get(format!("doc:{absent}Readings")).is_none());
        }
    }

    #[test]
    fn the_document_node_says_how_its_frames_were_chosen() {
        let reading = crate::element::FrameReading {
            time: crate::element::TimeSpan::new(0, 90_000),
            decoder: "ffmpeg 8.0.1".into(),
            threshold: 0.02,
            min_gap_ms: 5_000,
            max_gap_ms: 60_000,
            frames: 7,
        };
        let o = DocoOptions {
            frame_readings: vec![reading],
            ..opts()
        };
        let v: Value = serde_json::from_str(&doco(&described_figure(), &o)).unwrap();
        let doc = &find(v["@graph"].as_array().unwrap(), "foaf:Document")[0];
        assert_eq!(
            doc["doc:frameReadings"],
            json!({"@type": "@json", "@value": [{
                "time": {"start_ms": 0, "end_ms": 90_000}, "decoder": "ffmpeg 8.0.1",
                "threshold": 0.02, "minGapMs": 5_000, "maxGapMs": 60_000, "frames": 7,
            }]})
        );
    }

    #[test]
    fn the_document_node_lists_its_subtitle_readings_with_no_model() {
        let reading = crate::element::SubtitleReading {
            time: crate::element::TimeSpan::new(0, 90_000),
            format: "SubRip".into(),
            track: Some(3),
            file: None,
            language: Some("eng".into()),
            name: Some("English".into()),
            cues: Some(26),
            default: false,
            forced: false,
            hearing_impaired: true,
        };
        let o = DocoOptions {
            subtitle_readings: vec![reading],
            ..opts()
        };
        let v: Value = serde_json::from_str(&doco(&described_figure(), &o)).unwrap();
        let doc = &find(v["@graph"].as_array().unwrap(), "foaf:Document")[0];
        assert_eq!(doc["doc:subtitleReadings"]["@type"], "@json");
        let r = &doc["doc:subtitleReadings"]["@value"][0];
        assert_eq!(
            (&r["format"], &r["track"], &r["language"], &r["cues"]),
            (&json!("SubRip"), &json!(3), &json!("eng"), &json!(26))
        );
        assert_eq!(r["hearingImpaired"], true);
        // No model, no prompt; flags not set are not written.
        for absent in ["model", "prompt", "file", "default", "forced"] {
            assert!(r.get(absent).is_none(), "{absent}");
        }
        assert!(doc.get("doc:transcriptionReadings").is_none());
    }

    #[test]
    fn a_numbered_list_counts_on_across_a_described_drawing() {
        let mut fig = el("doco:Figure", "1", None);
        fig.figure = Some("figure-0-1".into());
        let els = [
            el("doc:ListItem", "1. Lift the lid.", None),
            fig,
            Element::description(
                "A photograph of a kettle.",
                Some("figure-0-1".into()),
                "vlm",
            ),
            el("doc:ListItem", "2. Fill it.", None),
        ];
        let g = graph(&els);
        assert_eq!(find(&g, "doco:List").len(), 1);
    }

    #[test]
    fn anchors_are_cut_by_characters_past_multi_byte_ones() {
        let mut e = el("doco:Paragraph", "é ç ü €", None);
        let uri = crate::element::Link::uri;
        // The last one runs past the text, and is cut at its end.
        e.links = Some(vec![uri("a").spanning(2, 3), uri("b").spanning(6, 9)]);
        let g = graph(&[e]);
        let link = find(&g, "doc:Link");
        assert_eq!(link[0]["nif:isString"], "ç");
        assert_eq!(link[1]["nif:isString"], "€");
    }

    #[test]
    fn an_element_read_from_a_field_says_which() {
        let mut e = el("doco:Paragraph", "Eight programs end.", None);
        e.source_path = Some("/record/lead".into());
        e.source_field = Some("lead".into());
        let g = graph(&[e, el("doco:Paragraph", "No field.", None)]);
        let ps = find(&g, "doco:Paragraph");
        assert_eq!(ps[0]["doc:sourcePath"], "/record/lead");
        assert_eq!(ps[0]["doc:sourceField"], "lead");
        assert!(ps[1].get("doc:sourcePath").is_none());
        assert!(ps[1].get("doc:sourceField").is_none());
    }

    #[test]
    fn an_element_read_from_a_group_says_which_occurrence() {
        let mut e = el("doco:Paragraph", "Lena Holt", None);
        e.group = Some(Box::new(crate::element::GroupOccurrence {
            name: "episodes/guests".into(),
            position: "2.1".into(),
        }));
        let g = graph(&[e, el("doco:Paragraph", "No group.", None)]);
        let ps = find(&g, "doco:Paragraph");
        // Plain strings: a position is a place, `2.1`, and no number.
        assert_eq!(ps[0]["doc:groupName"], "episodes/guests");
        assert_eq!(ps[0]["doc:position"], "2.1");
        assert!(ps[1].get("doc:groupName").is_none());
        assert!(ps[1].get("doc:position").is_none());
    }

    #[test]
    fn a_turn_read_from_a_track_says_its_segments_and_its_place() {
        let mut e = el("doco:Paragraph", "Sunny skies.", None);
        e.track_span = Some(Box::new(crate::element::TrackSpan {
            first_segment: 4,
            last_segment: 6,
            ordinal: 3,
        }));
        let g = graph(&[e, el("doco:Paragraph", "No track.", None)]);
        let ps = find(&g, "doco:Paragraph");
        // Plain integers, as a turn's times are: an `xsd:integer` each.
        assert_eq!(ps[0]["doc:firstSegment"], json!(4));
        assert_eq!(ps[0]["doc:lastSegment"], json!(6));
        assert_eq!(ps[0]["doc:trackOrdinal"], json!(3));
        for key in ["doc:firstSegment", "doc:lastSegment", "doc:trackOrdinal"] {
            assert!(ps[1].get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn a_document_read_from_a_record_says_its_syntax_and_root() {
        let doc = |syntax: &str, root: Option<&str>| {
            let opts = DocoOptions {
                info: DocumentInfo {
                    record_syntax: Some(syntax.into()),
                    record_root: root.map(Into::into),
                    ..Default::default()
                },
                ..opts()
            };
            let v: Value = serde_json::from_str(&doco(&[], &opts)).unwrap();
            find(v["@graph"].as_array().unwrap(), "foaf:Document")[0].clone()
        };
        let xml = doc("xml", Some("article"));
        assert_eq!(xml["doc:recordSyntax"], "xml");
        assert_eq!(xml["doc:recordRoot"], "article");
        // JSON names no root.
        let json = doc("json", None);
        assert_eq!(json["doc:recordSyntax"], "json");
        assert!(json.get("doc:recordRoot").is_none());
        // Any other reader's document names neither.
        let v: Value = serde_json::from_str(&doco(&[], &opts())).unwrap();
        let other = &find(v["@graph"].as_array().unwrap(), "foaf:Document")[0];
        assert!(other.get("doc:recordSyntax").is_none());
        assert!(other.get("doc:recordRoot").is_none());
    }

    #[test]
    fn an_internal_jump_carries_a_page_rather_than_an_address() {
        let mut e = el("doco:Paragraph", "see Chapter 4", None);
        e.links = Some(vec![crate::element::Link::page(11).spanning(4, 13)]);
        let g = graph(&[e]);
        let link = find(&g, "doc:Link");
        assert_eq!(link[0]["doc:linkPage"], 11);
        assert!(link[0].get("doc:linkTarget").is_none());
    }

    #[test]
    fn a_graph_written_a_node_at_a_time_is_the_graph_built_whole() {
        // One document of everything a node is made for, its notes on the
        // document node: each written as the graph built whole prints it.
        let mut title = el("doco:Title", "Annual Report", None);
        title.links = Some(vec![Link::uri("https://example.com").spanning(0, 6)]);
        let mut item = el("doc:ListItem", "First, see page 2", None);
        item.links = Some(vec![Link::page(1).spanning(11, 17)]);
        let mut deeper = el("doc:ListItem", "A point under it", None);
        deeper.depth = 1;
        let mut figure = el("doco:Figure", "Sales 40%", None);
        figure.figure = Some("fig-1".into());
        let mut stacked = el("doco:Table", "", None);
        stacked.cells = Some(vec![
            vec!["Item".into(), "Price".into(), "".into()],
            vec!["".into(), "Unit".into(), "Line".into()],
            vec!["Pie".into(), "14.50".into(), "29.00".into()],
            vec!["".into(), "3.00".into(), "6.00".into()],
        ]);
        stacked.header_rows = Some(2);
        let mut ml = vec![false; 12];
        ml[2] = true;
        let mut md = vec![false; 12];
        md[3] = true;
        md[9] = true;
        stacked.merged_left = Some(ml);
        stacked.merged_down = Some(md);
        let mailbox = |name: &str, address: Option<&str>| Mailbox {
            name: Some(name.into()),
            address: address.map(Into::into),
        };
        let mut opener = el("doco:Paragraph", "From: Kai Moreno", None);
        opener.id = "m1".into();
        opener.message = Some(Box::new(Message {
            from: vec![mailbox("Kai Moreno", Some("kai@example.net"))],
            subject: Some("Report".into()),
            date: Some("2026-07-17T13:48:00Z".into()),
            ..Default::default()
        }));
        // A quoted header names the sender alone: the same mailbox.
        let mut quoted = el("doco:Paragraph", "Kai Moreno wrote:", None);
        quoted.id = "m2".into();
        quoted.message = Some(Box::new(Message {
            from: vec![mailbox("kai moreno", None)],
            quoted: true,
            ..Default::default()
        }));
        let mut sign_off = el("doco:Paragraph", "--", None);
        sign_off.resumes = Some("m1".into());
        sign_off.signature = true;
        let mut block = el("doco:Paragraph", "Kai Moreno\nSpringfield", None);
        block.signature = true;
        let mut els = vec![
            title,
            el("doco:SectionTitle", "Overview", Some(1)),
            el("doco:Paragraph", "Up on last year.", None),
            item,
            deeper,
            el("doc:ListItem", "Second", None),
            figure,
            el("doco:SectionTitle", "Detail", Some(2)),
            stacked,
        ];
        els.extend(split_table());
        els.extend([opener, el("doco:Paragraph", "Done.", None), quoted]);
        els.extend([sign_off, block]);
        let full = DocoOptions {
            running_text: vec!["ACME".into()],
            pages: vec![crate::geom::PageSize {
                index: 0,
                width: 612.0,
                height: 792.0,
                folio: Some("iv".into()),
            }],
            info: DocumentInfo {
                title: Some("Report".into()),
                creators: vec!["Ada".into()],
                created: Some("2026-07-17".into()),
                modified: None,
                record_syntax: Some("xml".into()),
                record_root: Some("article".into()),
            },
            sha256: Some("ab".repeat(32)),
            source_name: Some("report.pdf".into()),
            ..opts()
        };
        let written = doco(&els, &full);
        let g: Value = serde_json::from_str(&written).unwrap();
        for ty in ["doco:Title", "doco:List", "doco:Figure", "doc:Link"] {
            assert!(
                !find(g["@graph"].as_array().unwrap(), ty).is_empty(),
                "{ty}"
            );
        }
        for ty in [
            "doc:TableCell",
            "doc:Mailbox",
            "doc:Message",
            "doc:Signature",
        ] {
            assert!(
                !find(g["@graph"].as_array().unwrap(), ty).is_empty(),
                "{ty}"
            );
        }
        // Through `write_doco` too, and minted under any base.
        let mut out = Vec::new();
        write_doco(&els, &full, &mut out).unwrap();
        assert_eq!(out, written.as_bytes());
        for base in ["", "urn:x:", "https://example.com/doc/"] {
            let o = DocoOptions {
                base_iri: base.into(),
                doc_iri: None,
                ..opts()
            };
            doco(&els, &o);
        }
    }

    #[test]
    fn a_large_table_is_written_without_holding_its_cells() {
        // 20,000 cells: each written once made, never more than the
        // document, its body, the table and one cell held at once.
        let mut t = el("doco:Table", "", None);
        t.cells = Some(
            (0..2_001)
                .map(|r| (0..10).map(|c| format!("r{r}c{c}")).collect())
                .collect(),
        );
        let o = opts();
        let mut first = Emitter::<std::io::Sink>::new(&o, None, Plan::default());
        walk(&mut first, std::slice::from_ref(&t)).unwrap();
        // What the table contains is planned as one run of numbers.
        let table = first.plan.kinds.iter().position(|&k| k == Kind::Table);
        let runs = &first.plan.children[&table.unwrap()];
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].len(), 20_000);
        assert!(first.most_held <= 4, "{}", first.most_held);
        let out = GraphWriter::begin(std::io::sink(), &context()).unwrap();
        let mut second = Emitter::new(&o, Some(out), first.plan);
        walk(&mut second, std::slice::from_ref(&t)).unwrap();
        assert_eq!(second.counter, 20_003);
        assert!(second.most_held <= 4, "{}", second.most_held);
    }

    #[test]
    fn an_element_of_many_links_is_written_a_link_at_a_time() {
        let words: Vec<String> = (0..10_000).map(|i| format!("w{i}")).collect();
        let mut p = el("doco:Paragraph", &words.join(" "), None);
        let mut at = 0;
        let links = words.iter().map(|w| {
            let l = Link::uri(format!("https://example.com/{w}")).spanning(at, at + w.len());
            at += w.len() + 1;
            l
        });
        p.links = Some(links.collect());
        let o = opts();
        let mut first = Emitter::<std::io::Sink>::new(&o, None, Plan::default());
        walk(&mut first, std::slice::from_ref(&p)).unwrap();
        let out = GraphWriter::begin(Vec::new(), &context()).unwrap();
        let mut second = Emitter::new(&o, Some(out), first.plan);
        walk(&mut second, std::slice::from_ref(&p)).unwrap();
        assert!(second.most_held <= 3, "{}", second.most_held);
        assert!(second.link_runs.is_empty());
        // Each anchor is its word, and the paragraph names every link.
        let g = graph(std::slice::from_ref(&p));
        let links = find(&g, "doc:Link");
        assert_eq!(links.len(), 10_000);
        assert_eq!(links[9_999]["nif:isString"], "w9999");
        let para = &find(&g, "doco:Paragraph")[0];
        assert_eq!(para["doc:link"][9_999], links[9_999]["@id"]);
    }

    #[test]
    fn walks_that_part_fail_the_write_before_a_wrong_node_is_written() {
        // The second walk making a node the plan holds as another kind.
        let o = opts();
        let plan = Plan {
            kinds: vec![Kind::Section],
            ..Plan::default()
        };
        let out = GraphWriter::begin(Vec::new(), &context()).unwrap();
        let mut em = Emitter::new(&o, Some(out), plan);
        em.node(Kind::Element, "doco:Paragraph", Some("p"));
        let e = em.flush().unwrap_err();
        assert!(e.to_string().contains("parted at node 0"), "{e}");
        assert_eq!(em.out.as_ref().unwrap().nodes, 0, "nothing written");
        // Or a node past the plan.
        let out = GraphWriter::begin(Vec::new(), &context()).unwrap();
        let mut em = Emitter::new(&o, Some(out), Plan::default());
        em.node(Kind::Element, "doco:Paragraph", Some("p"));
        assert!(em.flush().is_err());
    }

    #[test]
    fn a_write_that_fails_stops_the_graph_with_its_error() {
        struct Full(usize);
        impl Write for Full {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.0 < buf.len() {
                    return Err(std::io::Error::other("disk full"));
                }
                self.0 -= buf.len();
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let els: Vec<Element> = (0..5_000)
            .map(|i| el("doco:Paragraph", &format!("Paragraph {i}."), None))
            .collect();
        let e = write_doco(&els, &opts(), Full(100_000)).unwrap_err();
        assert_eq!(e.to_string(), "disk full");
        assert!(write_doco(&els, &opts(), Full(usize::MAX)).is_ok());
    }

    #[test]
    fn a_signature_is_its_senders_and_a_message_goes_on_after_its_quote() {
        let mailbox = |name: &str, address: &str| Mailbox {
            name: Some(name.into()),
            address: Some(address.into()),
        };
        let para = |id: &str, text: &str| {
            let mut e = el("doco:Paragraph", text, None);
            e.id = id.into();
            e
        };
        let opener = |id: &str, text: &str, from: Mailbox, quoted: bool| {
            let mut e = para(id, text);
            e.message = Some(Box::new(Message {
                from: vec![from],
                quoted,
                ..Default::default()
            }));
            e
        };
        let mut sign_off = para("e5", "--");
        sign_off.resumes = Some("e1".into());
        sign_off.signature = true;
        let mut block = para("e6", "Kai Moreno\n1 Main Street, Springfield");
        block.signature = true;
        let els = vec![
            opener(
                "e1",
                "From: Kai Moreno <kai@example.net>",
                mailbox("Kai Moreno", "kai@example.net"),
                false,
            ),
            para("e2", "Done."),
            opener(
                "e3",
                "On Fri, Jul 17, 2026 at 10:05 AM Lena Holt <lena@example.com> wrote:",
                mailbox("Lena Holt", "lena@example.com"),
                true,
            ),
            para("e4", "Ready?"),
            sign_off,
            block,
        ];
        let g = graph(&els);
        let messages = find(&g, "doc:Message");
        let signatures = find(&g, "doc:Signature");
        assert_eq!((messages.len(), signatures.len()), (2, 1));
        let sig = signatures[0];
        // Signed by the sender's mailbox, inside the message it went back
        // to, not the quoted one before it.
        let kai = find(&g, "doc:Mailbox")
            .into_iter()
            .find(|m| m["doc:address"] == "kai@example.net")
            .unwrap();
        assert_eq!(sig["doc:signer"], json!([kai["@id"]]));
        let holds = |n: &Value, id: &Value| {
            n["po:contains"]
                .as_array()
                .is_some_and(|kids| kids.contains(id))
        };
        assert!(holds(messages[0], &sig["@id"]));
        assert!(!holds(messages[1], &sig["@id"]));
        assert_eq!(sig["po:contains"].as_array().unwrap().len(), 2);
        // Its span is the text of its elements in the projection.
        let projection = to_text(&els);
        let (b, e) = (
            sig["nif:beginIndex"].as_u64().unwrap() as usize,
            sig["nif:endIndex"].as_u64().unwrap() as usize,
        );
        let slice: String = projection.chars().skip(b).take(e - b).collect();
        assert_eq!(slice, "--\n\nKai Moreno\n1 Main Street, Springfield");
        assert_eq!(sig["nif:isString"], slice.as_str());
    }

    /// A one-column table of `rows`, no header, each row continuing the
    /// one above but the first.
    fn merged_column(rows: Vec<String>) -> Element {
        let n = rows.len();
        let mut t = el("doco:Table", "", None);
        t.cells = Some(rows.into_iter().map(|r| vec![r]).collect());
        t.header_rows = Some(0);
        t.merged_down = Some((0..n).map(|r| r > 0).collect());
        t
    }

    #[test]
    fn a_long_value_merged_down_is_counted_once_a_row() {
        let n = 50;
        let long = "v".repeat(1000);
        let mut rows = vec![long.clone()];
        rows.resize(n, String::new());
        let t = merged_column(rows);
        let copies = table_copies(&t);
        // Each covered row is a node of its own, holding the whole value.
        assert_eq!(
            copies,
            Copies {
                cells: (n - 1) as u64,
                text: (n as u64 - 1) * 1000,
                merged: (n as u64 - 1) * 1000
            }
        );
        let g = graph(std::slice::from_ref(&t));
        let cells = find(&g, "doc:TableCell");
        assert_eq!(cells.len(), n);
        assert!(cells.iter().all(|c| c["doc:cellValue"] == long.as_str()));
    }

    #[test]
    fn fragments_merged_down_are_joined_then_counted_on_each_row() {
        // A run of n fragments is one value of 2n - 1 characters, on each
        // of its n rows: the square of the run, not the run.
        let n = 1000u64;
        let t = merged_column(vec!["x".into(); n as usize]);
        let copies = table_copies(&t);
        assert_eq!(
            copies,
            Copies {
                cells: 0,
                text: n * (2 * n - 1) - n,
                merged: n * (2 * n - 1) - n
            }
        );
        let small = merged_column(vec!["x".into(); 4]);
        let g = graph(&[small]);
        assert!(find(&g, "doc:TableCell")
            .iter()
            .all(|c| c["doc:cellValue"] == "x x x x"));
    }

    #[test]
    fn each_cell_counts_the_labels_it_carries() {
        let long = "w".repeat(100);
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["Name".into(), "Code".into()],
            vec![long.clone(), "".into()],
            vec![long.clone(), "".into()],
            vec!["Alpha".into(), "1".into()],
            vec!["Beta".into(), "2".into()],
        ]);
        t.header_rows = Some(1);
        // Row 1 is a band; rows 3 and 4 fall under it.
        t.sub_headers = Some(vec![1]);
        t.merged_left = Some(vec![
            false, false, false, true, false, false, false, false, false, false,
        ]);
        let copies = table_copies(&t);
        // Each cell under the band carries its column's header and the
        // band's text, and each but the first its row's first cell: the
        // empty cell beside row 2's label too, a node all the same.
        let row2 = (4 + 100) + (4 + 100 + 100);
        let row3 = (4 + 100) + (4 + 5 + 100);
        let row4 = (4 + 100) + (4 + 4 + 100);
        assert_eq!(
            copies,
            Copies {
                // That empty cell: the header's cells and the band's are
                // no nodes, so their text does not stand for it.
                cells: 1,
                text: row2 + row3 + row4,
                // The band is one cell's text already: nothing is joined.
                merged: 0
            }
        );
        assert_eq!(written(&t).0, 6, "rows 2 to 4 are written as cells");
    }

    #[test]
    fn a_table_of_many_bands_is_written_in_linear_time() {
        // Each row searched the list of bands, twice, for whether it is one
        // and for the last above it: 170,000 bands took 28 s.
        let table = |n: usize| {
            let mut t = el("doco:Table", "", None);
            let mut rows = vec![vec!["Name".to_string(), "Code".to_string()]];
            for i in 0..n {
                rows.push(vec![format!("Band {i}"), String::new()]);
                rows.push(vec![format!("Item {i}"), i.to_string()]);
            }
            t.cells = Some(rows);
            t.header_rows = Some(1);
            t.sub_headers = Some((0..n).map(|i| 1 + 2 * i).collect());
            t
        };
        crate::scaling::assert_linear("a table of many bands", 2_000, table, |t| {
            graph(std::slice::from_ref(t));
            crate::emit::to_xhtml(std::slice::from_ref(t));
        });
        let n = 2_000;
        let t = table(n);
        let g = graph(std::slice::from_ref(&t));
        let xhtml = crate::emit::to_xhtml(std::slice::from_ref(&t));
        let cells = find(&g, "doc:TableCell");
        assert_eq!(cells.len(), 2 * n);
        let last = cells.last().unwrap();
        assert_eq!(last["doc:sectionLabel"], format!("Band {}", n - 1));
        assert_eq!(last["doc:cellValue"], (n - 1).to_string());
        assert_eq!(xhtml.matches("<th colspan=\"2\">Band").count(), n);
    }

    #[test]
    fn a_group_merged_down_many_rows_is_named_in_linear_time() {
        // Each cell beside a group walked the group's run up and down to
        // find the rows it spans: a group over 100,000 rows walked them
        // for each of them, for 84 s.
        let table = |n: usize| {
            let mut t = el("doco:Table", "", None);
            let mut rows = vec![vec![
                "Group".to_string(),
                "Item".to_string(),
                "Code".to_string(),
            ]];
            for i in 0..n {
                let group = if i == 0 { "All" } else { "" };
                rows.push(vec![group.to_string(), format!("Item {i}"), i.to_string()]);
            }
            t.cells = Some(rows);
            t.header_rows = Some(1);
            let mut down = vec![false; (n + 1) * 3];
            for r in 2..=n {
                down[r * 3] = true;
            }
            t.merged_down = Some(down);
            t
        };
        crate::scaling::assert_linear("a group merged down many rows", 2_000, table, |t| {
            graph(std::slice::from_ref(t));
        });
        let n = 2_000;
        let g = graph(std::slice::from_ref(&table(n)));
        let cells = find(&g, "doc:TableCell");
        let last = cells.last().unwrap();
        assert_eq!(last["doc:cellValue"], (n - 1).to_string());
        assert_eq!(last["doc:rowHeader"], format!("All / Item {}", n - 1));
    }

    #[test]
    fn a_tall_stacked_header_is_named_in_time_linear_in_its_cells() {
        // Each column walked back along its row to the cell holding its
        // label: 128 rows merged across 16,384 columns took 4 s.
        let h = 16;
        let table = |cols: usize| {
            let mut t = el("doco:Table", "", None);
            let mut rows: Vec<Vec<String>> = (0..h)
                .map(|r| {
                    let mut row = vec![String::new(); cols];
                    row[0] = format!("Level {r}");
                    row
                })
                .collect();
            rows.push((0..cols).map(|c| c.to_string()).collect());
            t.cells = Some(rows);
            t.header_rows = Some(h);
            let mut left = vec![true; (h + 1) * cols];
            for r in 0..=h {
                left[r * cols] = false;
            }
            left[h * cols..].fill(false);
            t.merged_left = Some(left);
            t
        };
        crate::scaling::assert_linear("a tall header over many columns", 1_000, table, |t| {
            graph(std::slice::from_ref(t));
        });
        let cols = 1_000;
        let g = graph(std::slice::from_ref(&table(cols)));
        let cells = find(&g, "doc:TableCell");
        assert_eq!(cells.len(), cols);
        let path = (0..h).map(|r| format!("Level {r}")).collect::<Vec<_>>();
        assert_eq!(cells[cols - 1]["doc:columnHeader"], path.join(" / "));
    }

    /// What the DoCO output writes for a table's cells, at the budget's
    /// costs: the nodes, and the text of their values and labels.
    fn written(t: &Element) -> (u64, u64) {
        written_all(std::slice::from_ref(t))
    }

    /// [`written`], for the cells of every table of `ts`.
    fn written_all(ts: &[Element]) -> (u64, u64) {
        let g = graph(ts);
        let cells = find(&g, "doc:TableCell");
        let text = cells
            .iter()
            .flat_map(|c| {
                [
                    "doc:cellValue",
                    "doc:columnHeader",
                    "doc:rowHeader",
                    "doc:sectionLabel",
                ]
                .map(|k| c[k].as_str().map_or(0, crate::budget::text_cost))
            })
            .sum();
        (cells.len() as u64, text)
    }

    #[test]
    fn a_value_spread_across_columns_is_counted_in_each() {
        // A long value set across four models' columns is written in each
        // of them: the estimate must not be under the output.
        let long = "w".repeat(1000);
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            ["Spec", "A", "B", "C", "D"].map(String::from).to_vec(),
            vec![
                "Warranty".into(),
                long.clone(),
                "".into(),
                "".into(),
                "".into(),
            ],
        ]);
        t.header_rows = Some(1);
        let mut left = vec![false; 10];
        left[7..10].fill(true);
        t.merged_left = Some(left);
        let mut spread = vec![false; 10];
        spread[6] = true;
        t.spread_left = Some(spread);
        let (nodes, text) = written(&t);
        assert_eq!(nodes, 5, "the label and four copies");
        let copies = table_copies(&t);
        let raw = ["Spec", "A", "B", "C", "D", "Warranty", long.as_str()]
            .map(crate::budget::text_cost)
            .iter()
            .sum::<u64>();
        assert!(nodes <= 7 + copies.cells, "{nodes} nodes, {copies:?}");
        assert!(text <= raw + copies.text, "{text} written, {copies:?}");
    }

    #[test]
    fn a_wrapped_table_is_counted_by_its_records_and_its_spanned_header() {
        // Two records a row: each cell after a record's first is labelled
        // by that first cell, which the row's own first does not bound.
        let long = "a label far longer than the row's own first cell";
        let mut t = el("doco:Table", "", None);
        t.cells = Some(vec![
            vec!["Name".into(), "Value".into(), "Name".into(), "Value".into()],
            vec!["".into(), "1".into(), long.into(), "2".into()],
        ]);
        t.header_rows = Some(1);
        let raw = 4 + 5 + 4 + 5 + 1 + long.len() as u64 + 1;
        let (_, text) = written(&t);
        assert!(text <= raw + table_copies(&t).text, "{text} written");
        // One header row: an empty cell a label spans is named by it.
        let mut s = el("doco:Table", "", None);
        s.cells = Some(vec![
            vec!["Quarterly revenue by region".into(), "".into(), "".into()],
            vec!["x".into(), "y".into(), "z".into()],
        ]);
        s.header_rows = Some(1);
        s.merged_left = Some(vec![false, true, true, false, false, false]);
        let (_, text) = written(&s);
        assert!(text <= 27 + 3 + table_copies(&s).text, "{text} written");
    }

    /// A small xorshift generator, seeded alike on every run: `next(m)` is
    /// below `m`.
    fn rng() -> impl FnMut(u64) -> u64 {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        move |m: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % m
        }
    }

    /// A table of every shape a small grid takes: merges each way, bands
    /// and stacks of them, headers stacked or restated partway down, texts
    /// with spaces and escapes; `cols` columns where given.
    fn random_table(next: &mut dyn FnMut(u64) -> u64, cols: Option<usize>) -> Element {
        let texts = ["", "", "a", "bb", " c d ", "\"&<", "é"];
        let n = 1 + next(6) as usize;
        let cols = cols.unwrap_or_else(|| 1 + next(4) as usize);
        let mut t = el("doco:Table", "", None);
        t.cells = Some(
            (0..n)
                .map(|_| {
                    (0..cols)
                        .map(|_| texts[next(7) as usize].to_string())
                        .collect()
                })
                .collect(),
        );
        let flags = |p: u64, next: &mut dyn FnMut(u64) -> u64| {
            (next(2) == 0).then(|| (0..n * cols).map(|_| next(100) < p).collect())
        };
        t.merged_down = flags(40, next);
        t.merged_left = flags(30, next);
        t.sub_headers = (next(3) == 0).then(|| (0..n).filter(|_| next(3) == 0).collect());
        t.restated_headers = (next(4) == 0).then(|| (0..n).filter(|_| next(4) == 0).collect());
        t.header_rows = [None, Some(0), Some(1), Some(2), Some(3)][next(5) as usize];
        t
    }

    #[test]
    fn labels_over_empty_cells_are_counted_in_a_part_and_the_one_after() {
        // A header of two labels of 10,000 characters over 1,000 rows of
        // empty cells: DoCO writes each empty cell as a node, its column's
        // label on it. Counted, every one: the header's own text is spent
        // with the table, and none of its cells is a node.
        let label = "L".repeat(10_000);
        let rows = 1_000;
        let mut cells = vec![vec![label.clone(), label.clone()]];
        cells.extend((0..rows).map(|_| vec![String::new(), String::new()]));
        let mut first = el("doco:Table", "", None);
        first.id = "t1".into();
        first.cells = Some(cells);
        first.header_rows = Some(1);
        let copies = table_copies(&first);
        let (nodes, text) = written(&first);
        assert_eq!(nodes, 2 * rows as u64);
        assert!(nodes <= copies.cells, "{nodes} nodes, {copies:?}");
        assert!(text >= 2 * rows as u64 * 10_000, "{text} written");
        assert!(copies.text >= text, "{text} written, {copies:?}");
        // A part carrying it on past a page break, its own rows empty too
        // and no header of its own: the labels it takes from the part
        // before land on each of its cells, and are counted with it.
        let mut next = el("doco:Table", "", None);
        next.id = "t2".into();
        next.cells = Some(vec![vec![String::new(), String::new()]; rows]);
        next.header_rows = Some(0);
        next.continues = Some("t1".into());
        let mut tables = TableCopies::default();
        tables.count(&first, u64::MAX);
        let carried = tables.count(&next, u64::MAX);
        assert!(carried.cells >= 2 * rows as u64, "{carried:?}");
        assert!(carried.text >= 2 * rows as u64 * 10_000, "{carried:?}");
        // A small file of them is refused as DoCO, before it is written.
        let mut budget = crate::budget::Budget::new(64 << 20, 0);
        assert!(budget.spend_copies(&first).is_err());
    }

    #[test]
    fn the_copies_counted_are_never_fewer_than_those_written() {
        // Tables of every shape a small grid takes: merges each way, bands
        // and stacks of them, headers stacked or restated partway down,
        // texts with spaces and escapes.
        let mut next = rng();
        for _ in 0..3000 {
            let t = random_table(&mut next, None);
            let (n, cols) = (
                t.cells.as_ref().unwrap().len(),
                t.cells.as_ref().unwrap()[0].len(),
            );
            let raw: u64 = t
                .cells
                .iter()
                .flatten()
                .flatten()
                .map(|c| crate::budget::text_cost(c.trim()))
                .sum();
            let filled = t
                .cells
                .iter()
                .flatten()
                .flatten()
                .filter(|c| !c.trim().is_empty())
                .count();
            let copies = table_copies(&t);
            let (nodes, text) = written(&t);
            assert!(
                nodes <= filled as u64 + copies.cells,
                "{t:?}: {nodes} nodes, {copies:?}"
            );
            assert!(
                text <= raw + copies.text,
                "{t:?}: {text} written, {raw} + {copies:?}"
            );
            // The text projection copies the merges' text, not the labels.
            let shown: u64 = projected_cells(&t)
                .unwrap()
                .iter()
                .flatten()
                .map(|c| crate::budget::text_cost(c.trim()))
                .sum();
            assert!(
                shown <= raw + copies.merged,
                "{t:?}: {shown} shown, {raw} + {copies:?}"
            );
            assert!(copies.merged <= copies.text, "{copies:?}");
            // The header is named as the whole table, denormalized, names it.
            let subs = t.sub_header_rows(n);
            for n_header in 1..=t.header_rows.unwrap_or(1).min(n) {
                let mut whole = t.cells.clone().unwrap();
                let flag = |m: &Option<Vec<bool>>| {
                    (0..n * cols)
                        .map(|i| m.as_ref().is_some_and(|m| m[i]))
                        .collect()
                };
                let m = crate::merges::Merges {
                    continues_above: flag(&t.merged_down),
                    continues_left: flag(&t.merged_left),
                    full_width_row: subs.clone(),
                };
                crate::merges::denormalize(&mut whole, &m);
                assert_eq!(
                    column_headers(
                        &header_block(&t, t.cells.as_ref().unwrap(), n_header, &subs),
                        n_header,
                        t.merged_left.as_deref().map(|m| &m[..n_header * cols])
                    ),
                    column_headers(&whole, n_header, t.merged_left.as_deref()),
                    "{t:?}: {n_header} header rows"
                );
            }
        }
    }

    #[test]
    fn a_header_past_what_is_left_is_refused_before_it_is_copied() {
        // The header block's cost, read from the cells' costs, is never under
        // the block copied: with one unit less left than the copy, the count
        // stops before copying it.
        let mut next = rng();
        for _ in 0..3000 {
            let mut t = random_table(&mut next, None);
            t.kind = "doco:Table".into();
            let raw = t.cells.clone().unwrap();
            let n = raw.len();
            let n_header = t.header_rows.unwrap_or(1).min(n);
            let subs = t.sub_header_rows(n);
            let copied: u64 = header_block(&t, &raw, n_header, &subs)
                .iter()
                .flatten()
                .map(|c| crate::budget::text_cost(c))
                .sum();
            if copied == 0 {
                continue;
            }
            // Past the header cells' own text, counted with the table.
            let own: u64 = raw[..n_header]
                .iter()
                .flatten()
                .map(|c| crate::budget::text_cost(c.trim()))
                .sum();
            assert!(part_copies(&t, None, u64::MAX).1.is_some());
            let Some(room) = copied.saturating_sub(own).checked_sub(1) else {
                continue;
            };
            let (copies, end) = part_copies(&t, None, room);
            assert!(end.is_none(), "{t:?}: header copied past what is left");
            assert!(copies.text >= copied, "{t:?}: {copies:?} < {copied}");
        }
        // A label 300 characters long down a thousand header rows: three
        // hundred thousand to copy, refused with a few left.
        let n = 1000;
        let mut cells = vec![vec![String::new(), "Value".to_string()]; n + 1];
        cells[0][0] = "x".repeat(300);
        let mut down = vec![false; (n + 1) * 2];
        for r in 1..n {
            down[r * 2] = true;
        }
        let t = Element {
            cells: Some(cells),
            header_rows: Some(n),
            merged_down: Some(down),
            ..Element::new("doco:Table", "", "html", "html")
        };
        let mut tables = TableCopies::default();
        assert!(tables.count(&t, 1000).text >= 300 * n as u64);
    }

    #[test]
    fn the_copies_counted_of_parts_carried_on_are_never_fewer_than_those_written() {
        // Tables split over two or three pages: each part carrying on the
        // one before takes its header (the part before all header, or this
        // one with none), the band open at its foot, the value it ends on
        // in a cell the break cut, and the names a header restated there
        // left in force.
        let mut next = rng();
        let mut carried = 0;
        for _ in 0..3000 {
            let mut parts = vec![random_table(&mut next, None)];
            let cols = parts[0].cells.as_ref().unwrap()[0].len();
            for i in 1..2 + next(2) as usize {
                parts.push(random_table(&mut next, Some(cols)));
                if next(2) == 0 {
                    parts[i].header_rows = Some(0);
                }
            }
            for (i, t) in parts.iter_mut().enumerate() {
                let n = t.cells.as_ref().unwrap().len();
                t.id = format!("t{i}");
                t.page = i + 1;
                if i > 0 {
                    t.continues = Some(format!("t{}", i - 1));
                }
                // A band at or near the foot, open over the next page.
                if next(2) == 0 {
                    let at = n - 1 - next(2.min(n as u64)) as usize;
                    t.sub_headers.get_or_insert_with(Vec::new).push(at);
                }
                // A part that is all header, its columns named on the next.
                if next(6) == 0 {
                    t.header_rows = Some(n);
                }
                if next(4) == 0 {
                    t.section_breaks = Some(vec![next(n as u64 + 1) as usize]);
                }
                if next(4) == 0 {
                    t.spread_left = Some((0..n * cols).map(|_| next(2) == 0).collect());
                }
            }
            let cells = || {
                parts
                    .iter()
                    .flat_map(|t| t.cells.iter().flatten().flatten())
            };
            let raw: u64 = cells().map(|c| crate::budget::text_cost(c.trim())).sum();
            let filled = cells().filter(|c| !c.trim().is_empty()).count() as u64;
            let mut counter = TableCopies::default();
            let (mut nodes_counted, mut text_counted) = (filled, raw);
            for t in &parts {
                let copies = counter.count(t, u64::MAX);
                nodes_counted += copies.cells;
                text_counted += copies.text;
            }
            let alone: u64 = parts.iter().map(|t| table_copies(t).text).sum();
            if text_counted > raw + alone {
                carried += 1;
            }
            let (nodes, text) = written_all(&parts);
            assert!(
                nodes <= nodes_counted,
                "{parts:?}: {nodes} nodes, {nodes_counted}"
            );
            assert!(
                text <= text_counted,
                "{parts:?}: {text} written, {text_counted}"
            );
        }
        // The cases carry something on, as the parts counted alone do not.
        assert!(carried > 500, "{carried} cases carry copies on");
    }

    #[test]
    fn a_value_the_break_cuts_is_counted_as_the_part_before_ends_on_it() {
        // The part before ends on a value set across two models' columns,
        // copied into each ([`spread_across_columns`]); the break cut it,
        // and the next part's first rows, empty and spanning down, take it
        // in both columns, on each of their rows.
        let long = "w".repeat(1000);
        let mut first = el("doco:Table", "", None);
        first.id = "t0".into();
        first.page = 1;
        first.cells = Some(vec![
            ["Spec", "A", "B"].map(String::from).to_vec(),
            vec!["Warranty".into(), long.clone(), String::new()],
        ]);
        first.header_rows = Some(1);
        first.merged_left = Some(vec![false, false, false, false, false, true]);
        first.spread_left = Some(vec![false, false, false, false, true, false]);
        let mut second = el("doco:Table", "", None);
        second.id = "t1".into();
        second.page = 2;
        second.continues = Some("t0".into());
        second.cells = Some(vec![vec![String::new(); 3]; 2]);
        second.header_rows = Some(0);
        second.merged_down = Some(vec![false, false, false, true, true, true]);
        let parts = [first, second];
        let g = graph(&parts);
        let cells = find(&g, "doc:TableCell");
        let b: Vec<_> = (cells.iter())
            .filter(|c| c["doc:columnHeader"] == "B" && c["doc:cellValue"] == long.as_str())
            .collect();
        assert_eq!(b.len(), 3, "the copy, and the two rows it is carried onto");
        let mut counter = TableCopies::default();
        let counted: u64 = parts.iter().map(|t| counter.count(t, u64::MAX).text).sum();
        let raw = 4 + 1 + 1 + 8 + 1000;
        let (_, text) = written_all(&parts);
        assert!(text <= raw + counted, "{text} written, {raw} + {counted}");
    }

    #[test]
    fn a_band_or_header_carried_onto_many_rows_spends_the_budget() {
        // A band of a few kilobytes at the foot of one page lands on every
        // row of the next as its `doc:sectionLabel`; so does a long column
        // name, as the `doc:columnHeader` of a part with no header of its
        // own. Counted with the part alone, neither was spent: 12 KB of
        // cells wrote hundreds of megabytes.
        let parts = |rows: usize, len: usize| {
            let mut first = el("doco:Table", "", None);
            first.id = "t0".into();
            first.page = 1;
            first.cells = Some(vec![
                vec!["h".repeat(len), "Value".into()],
                vec!["Item".into(), "1".into()],
                vec!["b".repeat(len), String::new()],
            ]);
            first.header_rows = Some(1);
            first.sub_headers = Some(vec![2]);
            let mut second = el("doco:Table", "", None);
            second.id = "t1".into();
            second.page = 2;
            second.continues = Some("t0".into());
            second.cells = Some(
                (0..rows)
                    .map(|i| vec![format!("I{i}"), "1".into()])
                    .collect(),
            );
            second.header_rows = Some(0);
            vec![first, second]
        };
        // As written: each cell of the next page carries both.
        let small = parts(20, 100);
        let g = graph(&small);
        let cells = find(&g, "doc:TableCell");
        let last = cells.last().unwrap();
        assert_eq!(last["doc:sectionLabel"], "b".repeat(100));
        assert_eq!(cells[cells.len() - 2]["doc:columnHeader"], "h".repeat(100));
        let mut counter = TableCopies::default();
        let counted: u64 = small.iter().map(|t| counter.count(t, u64::MAX).text).sum();
        let raw: u64 = small
            .iter()
            .flat_map(|t| t.cells.iter().flatten().flatten())
            .map(|c| crate::budget::text_cost(c.trim()))
            .sum();
        assert!(written_all(&small).1 <= raw + counted);
        // Counted on each of the next part's 40 cells: 100 B of band and,
        // on the first column's 20, 100 B of name.
        let alone = table_copies(&small[1]).text;
        assert!(counted >= alone + 40 * 100 + 20 * 100, "{counted}, {alone}");

        // 10,000 rows under a band and a name of 6,000 characters: 12 KB
        // of text in the file, 180 MB of labels written. Alone, the part
        // fits in a budget of two megabytes; carried on, it is refused there.
        let big = parts(10_000, 6_000);
        let budget = || crate::budget::Budget::new(2 << 20, 0);
        let mut b = budget();
        assert!(b.spend_copies(&big[1]).is_ok(), "the part alone");
        let mut b = budget();
        assert!(b.spend_copies(&big[0]).is_ok(), "the part before");
        let refused = b.spend_copies(&big[1]).unwrap_err();
        assert!(
            refused.to_string().contains("copies of table cells"),
            "{refused}"
        );
        // And counted in time linear in the rows.
        crate::scaling::assert_linear(
            "a band carried onto many rows",
            2_000,
            |rows| parts(rows, 1_000),
            |ts| {
                let mut counter = TableCopies::default();
                for t in ts {
                    std::hint::black_box(counter.count(t, u64::MAX));
                }
            },
        );
    }

    #[test]
    fn a_header_of_many_rows_is_named_in_linear_time() {
        // Each row's label was looked for along the column's path so far.
        let rows =
            |n: usize| -> Vec<Vec<String>> { (0..n).map(|i| vec![format!("L{i}")]).collect() };
        assert_eq!(column_headers(&rows(3), 3, None), ["L0 / L1 / L2"]);
        let mut repeated = rows(2);
        repeated.push(vec!["L0".into()]);
        assert_eq!(column_headers(&repeated, 3, None), ["L0 / L1"]);
        crate::scaling::assert_linear("a header's rows", 4_000, rows, |rows| {
            std::hint::black_box(column_headers(rows, rows.len(), None));
        });
    }

    #[test]
    fn a_header_merged_down_a_long_table_is_not_copied_into_its_rows() {
        // A label of `n` characters over `n` rows: copied into each, as the
        // header was once named, it was `n²` of text before the budget,
        // which counts the copies by their cost, could refuse them.
        let table = |n: usize| {
            let mut t = el("doco:Table", "", None);
            let mut cells = vec![vec!["h".repeat(n), "Value".into()]];
            cells.extend((1..n).map(|_| vec![String::new(), "1".into()]));
            t.cells = Some(cells);
            t.header_rows = Some(1);
            t.merged_down = Some((0..2 * n).map(|i| i >= 2 && i % 2 == 0).collect());
            t
        };
        let small = table(4);
        let copies = table_copies(&small);
        assert!(copies.text >= 3 * 4, "{copies:?}");
        crate::scaling::assert_linear("a header merged down", 4_000, table, |t| {
            std::hint::black_box(table_copies(t));
        });
    }
}
