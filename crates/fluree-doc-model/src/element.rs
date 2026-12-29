//! The document element model, shared by every source format.

use crate::geom::BBox;

/// Where a link points.
///
/// The two kinds are kept apart rather than collapsed into one string, because
/// they are different facts: one addresses the world and one addresses this
/// document. A consumer loading a graph wants to follow the first and resolve
/// the second, and a `#page=4` standing in for both would make the internal
/// jump look like an address it is not.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(untagged)]
pub enum Target {
    /// An address outside the document, as the source states it. Not resolved
    /// and not validated: a relative target stays relative and a broken one
    /// stays broken, because the document said it.
    Uri { uri: String },
    /// A place inside the document — the 0-based index of the page the jump
    /// lands on, the same space as [`Element::page`].
    Page { page: usize },
}

/// A hyperlink covering some of an element's text.
///
/// A link is not drawn. In a PDF it is a rectangle and a target sitting beside
/// the content stream; in HTML and Markdown it is markup around the words. The
/// glyphs — or the text — are all that survives a reader that ignores it, so
/// the anchor reads as ordinary prose and the target is gone. Both are content:
/// a citation that points somewhere is a different fact from one that does not.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Link {
    #[serde(flatten)]
    pub target: Target,
    /// Char offset into the element's `text` where the anchor begins.
    ///
    /// Absent together with `end` where the link covers something with no text
    /// of its own — an image, a whole table cell — or where the anchor could
    /// not be located in the text. The link still belongs to the element; only
    /// its extent within it is unknown, and an emitter that needs a range to
    /// mark up leaves it alone rather than guessing one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub begin: Option<usize>,
    /// Char offset one past the anchor's last character.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
}

impl Link {
    /// A link to an address outside the document.
    pub fn uri(uri: impl Into<String>) -> Self {
        Link {
            target: Target::Uri { uri: uri.into() },
            begin: None,
            end: None,
        }
    }

    /// A link to a place inside the document, by 0-based page index.
    pub fn page(page: usize) -> Self {
        Link {
            target: Target::Page { page },
            begin: None,
            end: None,
        }
    }

    /// The same link with its anchor located: `text[begin..end]` in chars.
    pub fn spanning(mut self, begin: usize, end: usize) -> Self {
        self.begin = Some(begin);
        self.end = Some(end);
        self
    }

    /// The anchor's char range, when it is known.
    pub fn span(&self) -> Option<(usize, usize)> {
        match (self.begin, self.end) {
            (Some(b), Some(e)) if e > b => Some((b, e)),
            _ => None,
        }
    }

    /// The target written as a URL an emitter can put in an `href`.
    ///
    /// An internal jump becomes `#page=N`, 1-based, the fragment convention
    /// PDF viewers already use — the only form Markdown and HTML have for
    /// "elsewhere in this document".
    pub fn href(&self) -> String {
        match &self.target {
            Target::Uri { uri } => uri.clone(),
            Target::Page { page } => format!("#page={}", page + 1),
        }
    }
}

/// Where an element sits in a recording: from `start_ms` to `end_ms`,
/// milliseconds from its start.
///
/// The one notion of time the model has. Speech carries it in its
/// [`Turn`]; anything else a recording shows, text on the screen, a
/// description of a shot, a still of the video, carries it as
/// [`Element::time`]. DoCO writes either, read through
/// [`Element::time_span`], as the same `doc:startMs` and `doc:endMs`, so a
/// query for what happened between minute 4 and 5 finds them all by the
/// same two numbers.
///
/// `start_ms == end_ms` is an instant: a frame, a caption flashed for less
/// than the source can time. `start_ms > end_ms` is no span: a reader
/// orders or drops what it was given before it makes one, and the writers
/// write what they are given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct TimeSpan {
    /// Milliseconds from the start of the recording to where it begins.
    pub start_ms: u64,
    /// Milliseconds from the start of the recording to where it ends.
    pub end_ms: u64,
}

impl TimeSpan {
    pub fn new(start_ms: u64, end_ms: u64) -> Self {
        TimeSpan { start_ms, end_ms }
    }
}

/// A stretch of speech: who said it, and where it sits in the recording.
///
/// The speaker is also written into the element's text, as `"<speaker>: "`
/// before the words. The text projection is what an extractor reads and what
/// every character offset counts against, and a claim with its author
/// attached is a different fact from the bare words. So the label always
/// occupies the first `speaker.chars().count()` characters of `text`, and a
/// consumer linking it to a person record needs no other offsets.
///
/// Times are kept here and nowhere in the text: a timestamp in the prose is
/// read as a time the speaker mentioned. The span is flattened into the
/// turn, `{speaker, start_ms, end_ms}`, as it was before [`TimeSpan`]
/// existed: a turn's JSON is what it always was.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Turn {
    /// The speaker as the source names them (`"Ada Park"`, `"Speaker 2"`),
    /// unresolved. Absent for captions that name no one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    /// From the start of the first word to the end of the last.
    #[serde(flatten)]
    pub span: TimeSpan,
}

impl Turn {
    /// The turn of `speaker` from `start_ms` to `end_ms`.
    pub fn new(speaker: Option<String>, start_ms: u64, end_ms: u64) -> Self {
        Turn {
            speaker,
            span: TimeSpan::new(start_ms, end_ms),
        }
    }
}

/// The class of an element whose text a model wrote about a picture or a
/// stretch of a recording ([`Element::description`]): not text the document
/// holds.
///
/// Its text is in the text projection, as its own block at the place of what
/// it describes (after the figure, or at its time on a timeline), with real
/// offsets: chunks for search, a chat's context and entity occurrences are all
/// cut from the projection, and a description outside it would reach none of
/// them. It stays told apart from the document's own words by three things,
/// none of them in the text: this kind, its provenance (`"vlm"`, and the
/// reading recorded in [`Notes::descriptions`]), and what it describes
/// ([`Element::describes`], or its [`Element::time`]). A consumer that does
/// not want a model's sentence (NER, say) skips what falls inside its
/// offsets.
///
/// No marker such as `[Description]` opens its text in the projection. The
/// kind already marks it, for every consumer that has the offsets; a marker
/// would be a word neither the document nor the model wrote, read into every
/// embedding of the chunk it falls in, and in one language whatever the
/// document's. Descriptions exist only where a caller asked for them, so a
/// document read without asking keeps exactly its text and offsets.
pub const DESCRIPTION: &str = "doc:Description";

/// The occurrence of a repeating group an element was read from, for
/// elements read from a record: the group's name and the occurrence's
/// place in it.
///
/// A record's structure is its fields and its groups, and a path writes
/// it differently in each notation: `/record/authors/author[2]/name` in
/// XML, counted from 1 and numbered only where the element repeats;
/// `/authors/1/name` in JSON, counted from 0 and always numbered. A
/// consumer telling one author's fields from another's reads this instead,
/// the same for every notation.
///
/// Only the innermost group is stated. Its place carries the places of
/// the occurrences it is inside, so that two occurrences of a nested
/// group are told apart across their parents: `2.1` is the first
/// occurrence of the inner group inside the second of the outer one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GroupOccurrence {
    /// The group, as the record's tables name it: the part of the field's
    /// name down to it (`authors/author`, `authors`, `AUTHORS`).
    pub name: String,
    /// The occurrence's place, counted from 1 within the occurrence of the
    /// group enclosing it (or the record), each enclosing occurrence's
    /// place before it and a `.` between them: `2`, `2.1`. A level is a
    /// group, and the occurrences of one are counted as its table's rows:
    /// a JSON array of arrays of objects is one group, counted through
    /// both arrays. An occurrence holding no value is not counted, so a
    /// position can be less than the index the element's path writes.
    pub position: String,
}

/// Which segments of a recording's track an element was assembled from,
/// and its place among the elements read from that track: for a turn or
/// a section read from a media asset's tracks.
///
/// Every turn read from a track carries the track's path, and its times
/// are not its identity: two voices in one caption (a dash change of
/// voice) are two turns under one timing. The segments and the ordinal
/// are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct TrackSpan {
    /// The segment the element's first words were read from: its place
    /// in the track, counted from 1, as the track's table numbers its rows
    /// (the table's `position` plus one). Not its place among the segments
    /// that held text, nor among the segments sorted by time.
    pub first_segment: usize,
    /// The segment the element's last words were read from, counted
    /// alike. In the order the words were said, which is not always the
    /// order a track logs its segments in: it can come before the first.
    pub last_segment: usize,
    /// The element's place among the elements read from the track,
    /// counted from 1: turns across the whole speech track, the sections
    /// that cut it into parts notwithstanding, and sections across the
    /// sections track.
    pub ordinal: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A DoCO-typed document element — the model every source format produces
/// and every emitter consumes.
///
/// This is the seam that makes the emitters source-agnostic: a PDF's
/// geometric inference, a Markdown parse and a DOCX's declared structure all
/// converge here, so Markdown/XHTML/DoCO/text output comes free for each.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Element {
    pub id: String,
    /// DoCO class, e.g. `doco:Paragraph`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Page index, 0-based. Formats without pagination report 0.
    pub page: usize,
    /// Where the element sits on the page, when the source has geometry.
    /// `None` for formats that carry structure but no layout (Markdown,
    /// DOCX): a zeroed box would read as a real position to every consumer
    /// that trusts coordinates, and entity overlay is one of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    pub text: String,
    /// Heading depth, 1-6. Only present on `doco:SectionTitle`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<usize>,
    /// How deep a list item is nested: 0 for an item of a top-level list, 1
    /// for an item of a list set inside one of those items, and so on. An
    /// item one deeper than the item before it opens a list inside that
    /// item; a shallower one closes the lists deeper than it.
    ///
    /// Only on `doc:ListItem`, and left out of the JSON at 0. A reader that
    /// cannot tell an item's depth leaves it at 0, a flat list.
    #[serde(skip_serializing_if = "is_zero")]
    pub depth: usize,
    /// Cells in row-major order. Only present on `doco:Table`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cells: Option<Vec<Vec<String>>>,
    /// Measured count of leading header rows for `doco:Table` with `cells`
    /// (see `Grid::header_rows`). `None` where undetected (model-provided
    /// tables); consumers should treat that as 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header_rows: Option<usize>,
    /// Row indices, below the header block, that are one full-width cell
    /// labelling the rows beneath them — the banner bands that split a
    /// matrix into sections. Empty where there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_headers: Option<Vec<usize>>,
    /// Row indices where a section the sub-headers open ends: the table set
    /// a blank row there between its groups, and the rows from it on are no
    /// part of the section over them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section_breaks: Option<Vec<usize>>,
    /// Row indices, below the header block, set like a header row: they
    /// name the columns afresh for the rows beneath them, until the next
    /// such row (`By wt | By vol` under a `LB/Gal | g/L` header). They are
    /// not data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restated_headers: Option<Vec<usize>>,
    /// Row-major, same shape as `cells`: this cell continues the one above
    /// it (a vertical merge). `cells` follows the rowspan convention — the
    /// value sits where the text was laid out and the other spanned rows
    /// are blank — so a consumer needing self-contained rows denormalises
    /// through these flags (`table::denormalize`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_down: Option<Vec<bool>>,
    /// Row-major, same shape as `cells`: this cell continues the one to its
    /// left — the column boundary is not drawn across this row, as where a
    /// nested table rules columns the outer rows do not have.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_left: Option<Vec<bool>>,
    /// Row-major, same shape as `cells`: this cell's value is set across the
    /// cells to its right that continue it (`merged_left`), centred on them,
    /// and is each of those columns' value as much as its own: a spec
    /// table's `2 years` set across two models' columns. A run the ruling
    /// merely leaves open holds its value in its first column alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spread_left: Option<Vec<bool>>,
    /// The id of the table this one carries on, on a table continued from
    /// the page before.
    ///
    /// A table that runs off the foot of one page and on at the head of the
    /// next is read as one element per page, since an element and its box
    /// sit on one page. This links each part to the one before it, and its
    /// rows are that table's rows. It has no header of its own unless it
    /// repeats the earlier part's (`header_rows` is then `0`), and its
    /// columns are the ones the earlier part's header names. An empty cell
    /// in its first row that spans down (`merged_down` on the row below it),
    /// or an empty first cell beside values, is the rest of a cell the page
    /// break cut, and holds the value of the earlier part's last cell in
    /// that column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continues: Option<String>,
    /// The part [`Element::continues`] names is read apart from this one,
    /// not just before it: a foot note going on at the next page's foot,
    /// that page's text between them. The writers link the two
    /// (`doc:continues`) without joining their text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub continues_apart: bool,
    /// What each cell holds, typed, where the source declares it: same
    /// shape as `cells`, and `None` for a cell the source holds as text.
    ///
    /// A workbook stores a number and shows it through a format: `0.12345`
    /// shows as `12%`, a serial day count as a date. `cells` keeps what is
    /// shown, because that is what the author saw and what the text
    /// projection reads; this keeps what is stored, at full precision. Only
    /// a source that declares types fills it. A guessed type from text
    /// (`45584888` a quantity rather than an order number, `03/04/2026` in
    /// one country's order) would be a reading of the page, not a fact
    /// about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub datums: Option<Vec<Vec<Option<Datum>>>>,
    /// Identifier of the figure this element belongs to, shared by every
    /// fragment of one chart.
    ///
    /// A donut prints `20.0% 34.5% Latin America North America`; read in
    /// sequence that attaches the first percentage to the first label and
    /// gets half the chart wrong. The fragments are marked rather than
    /// merged: the page's own order is real information and is left alone,
    /// while the shared id says these belong to one drawing and their
    /// sequence is not a reading of it. A consumer that needs the pairing
    /// has the figure's box and can look at the drawing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub figure: Option<String>,
    /// Hyperlinks over this element's text, in the order their anchors appear.
    ///
    /// Sorted by `begin`, non-overlapping, so an emitter can splice them into
    /// the text in one pass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<Link>>,
    /// The figure a [`DESCRIPTION`] element describes: the
    /// [`Element::figure`] of the `doco:Figure` element (or elements, a
    /// figure of several fragments) it is about, read before it. Absent on a
    /// description of a stretch of a recording alone (its
    /// [`Element::time`]), and of whatever its place holds where it has
    /// neither (an image read on its own, whole). Only on a description.
    ///
    /// Boxed, as [`Element::group`] is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub describes: Option<Box<String>>,
    /// Who said this and when, for elements read from a recording's
    /// transcript. Absent everywhere else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<Turn>,
    /// Where in a recording an element that is not speech sits: text shown
    /// on the screen ([`Element::on_screen`]), a description of a shot, a
    /// still of the video. Speech carries its span in its [`Turn`] and
    /// leaves this absent; [`Element::time_span`] reads either, the turn's
    /// where a reader set both.
    ///
    /// Boxed, as [`Element::group`] is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<Box<TimeSpan>>,
    /// Text shown on the screen during [`Element::time`] (a title card, a
    /// slide filmed, a caption burnt into the picture), read from the
    /// picture rather than heard. It is the recording's content, in the text
    /// projection like speech; the flag tells a consumer it was seen, not
    /// said, so it has no speaker.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub on_screen: bool,
    /// The header of the message this element opens, on the first element of
    /// each message in an email. The elements after it, up to the next that
    /// opens or resumes one, are that message's body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<Box<crate::message::Message>>,
    /// The id of the element that opened an earlier message, on the first
    /// element where that message goes on after a quote nested in it.
    ///
    /// A reply can quote inside a quote, and the outer message does not end
    /// where the inner one starts: a sender's signature, or a footer their
    /// server added, comes after everything they quoted. Read as the body of
    /// whichever message came last, a signature with an address in it
    /// belongs to someone else. The elements from here, up to the next that
    /// opens or resumes a message, are that earlier message's body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resumes: Option<String>,
    /// Part of a message's signature: the sign-off and the block under it
    /// (name, title, company, phone, address, legal footer), in an email.
    /// It is the sender's, so whatever it states, an address above all, is
    /// about the sender and their organisation rather than about the
    /// people the message discusses.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub signature: bool,
    /// Part of a slide's speaker notes, on an element read from them: the
    /// slide's index, its `page`. A deck's notes are what the presenter
    /// says over a slide, not what the slide shows. A reader puts them after
    /// the deck's last slide, in slide order, so the body reads as the
    /// slides do and every body element keeps its place in the text; the
    /// writers set them apart from the body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes_for: Option<usize>,
    /// Where in the source this element was read from, for sources that
    /// name their parts: the field of a record (`/record/body`,
    /// `/items/0/text`) or the track of a media asset
    /// (`Stratum:SUBTITLES`). Absent for every other reader, where the
    /// position on the page or in the recording is the address.
    ///
    /// A path and not an offset into the file: the file's own characters
    /// are escaped and encoded, so a count against them is a count against
    /// something nobody reads. The element's text is the field's value as a
    /// person reads it, or one paragraph of it, with its whitespace
    /// normalized: a mention found in the text is found in the field with
    /// the same words, not always the same spaces.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    /// The name of the field the element's text was read from, for the
    /// readers that set [`Self::source_path`]: the name the record gives
    /// every value of the field (`body`, `authors/author/name`, `SUBTITLES`),
    /// where the path names one value (`/record/body`). What a reading plan
    /// and a mapping call the field, so a consumer showing the element
    /// beside the field need not derive it from the path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_field: Option<String>,
    /// A heading that names its own value and governs nothing after it: a
    /// record field read as a title or a heading. A record's structure is
    /// its fields and groups, not the order its plan reads them in, so the
    /// fields read after such a heading are not its section's. DoCO writes
    /// it as a `doco:SectionTitle` where it stands, in the section open
    /// there, and opens no section of its own. Every other output reads it
    /// as the heading it is.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub in_place: bool,
    /// The occurrence of the repeating group the element's field was read
    /// from, for elements read from a record's field inside one ([`GroupOccurrence`]).
    /// Every element read from the field carries it, each paragraph of a
    /// long value among them. Absent for a field outside any group, for
    /// what a track holds, and for every other reader.
    ///
    /// Boxed, as [`Element::track_span`] is: every element of every
    /// document holds the field, and almost none fills it, so it takes a
    /// pointer's room rather than the occurrence's (8 bytes, not 48).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<Box<GroupOccurrence>>,
    /// The segments of a track a turn or a section was assembled from, and
    /// its place among the track's elements ([`TrackSpan`]), for elements
    /// read from a media asset's tracks. Absent everywhere else. Boxed,
    /// for the room it would otherwise take in every element (8 bytes, not
    /// 32).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_span: Option<Box<TrackSpan>>,
    /// Which engine produced this element. Always `"rust"` here; the VLM tier
    /// emits the same shape with `"vlm"`.
    pub provenance: &'static str,
    /// Which signal produced the classification — the basis of the confidence
    /// the router consumes.
    pub evidence: &'static str,
}

/// A C0 control character other than a tab, a line feed or a carriage
/// return. A font that maps a symbol glyph to nothing readable can map it
/// to one (a list's `▶` set as 0x17); it is no character a reader can show,
/// and XML 1.0 has no place for it.
pub fn is_stray_control(c: char) -> bool {
    (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r')
}

/// `s` without its stray control characters ([`is_stray_control`]), and
/// for each of its chars whether it was kept; `None` where it holds none.
/// A control set as a word of its own takes the space after it along: `a
/// \x17 b` reads `a b`.
fn scrub_controls(s: &str) -> Option<(String, Vec<bool>)> {
    if !s.chars().any(is_stray_control) {
        return None;
    }
    let chars: Vec<char> = s.chars().collect();
    let mut kept = vec![true; chars.len()];
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if is_stray_control(c) {
            kept[i] = false;
            let alone = out.is_empty() || out.ends_with(' ');
            if alone && chars.get(i + 1) == Some(&' ') {
                kept[i + 1] = false;
                i += 1;
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    Some((out, kept))
}

impl Element {
    /// Take every stray control character ([`is_stray_control`]) out of
    /// the text and the cells, and move the links' offsets with the text.
    pub fn scrub_controls(&mut self) {
        if let Some((text, kept)) = scrub_controls(&self.text) {
            let before = |i: usize| kept[..i.min(kept.len())].iter().filter(|&&k| k).count();
            for link in self.links.iter_mut().flatten() {
                link.begin = link.begin.map(before);
                link.end = link.end.map(before);
            }
            self.text = text;
        }
        for cell in self.cells.iter_mut().flatten().flatten() {
            if let Some((text, _)) = scrub_controls(cell) {
                *cell = text;
            }
        }
    }

    /// An element of `kind` holding `text`, from the reader `provenance`
    /// names, classified by the signal `evidence` names — and nothing else:
    /// the first page, no box, no table, no links.
    ///
    /// A reader writes what it knows over this
    /// (`Element { page, level, ..Element::new(kind, text, "pptx", "pptx") }`),
    /// so a field the model gains is absent from every reader until one
    /// fills it, rather than a change to each.
    pub fn new(
        kind: impl Into<String>,
        text: impl Into<String>,
        provenance: &'static str,
        evidence: &'static str,
    ) -> Self {
        Element {
            id: String::new(),
            kind: kind.into(),
            page: 0,
            bbox: None,
            text: text.into(),
            level: None,
            depth: 0,
            cells: None,
            header_rows: None,
            sub_headers: None,
            section_breaks: None,
            restated_headers: None,
            merged_down: None,
            merged_left: None,
            spread_left: None,
            continues: None,
            continues_apart: false,
            datums: None,
            figure: None,
            links: None,
            describes: None,
            turn: None,
            time: None,
            on_screen: false,
            message: None,
            resumes: None,
            signature: false,
            notes_for: None,
            source_path: None,
            source_field: None,
            in_place: false,
            group: None,
            track_span: None,
            provenance,
            evidence,
        }
    }

    /// A [`DESCRIPTION`] element: what a model wrote, `text`, about the
    /// figure `describes` names, if any, from the reader `provenance` names
    /// (`"vlm"` for a vision-language model), its evidence `"model"`. A
    /// caller places it after what it describes, in time with
    /// [`Element::time`], on a page with [`Element::page`]. Its lines end in
    /// `\n`, whichever line ends the model wrote (`\r\n`, `\r`): a writer
    /// that sets each line apart looks for that one.
    pub fn description(
        text: impl Into<String>,
        describes: Option<String>,
        provenance: &'static str,
    ) -> Self {
        let mut text: String = text.into();
        if text.contains('\r') {
            text = text.replace("\r\n", "\n").replace('\r', "\n");
        }
        Element {
            describes: describes.map(Box::new),
            ..Element::new(DESCRIPTION, text, provenance, "model")
        }
    }

    /// Where in a recording the element sits: its turn's span for speech,
    /// else its [`Element::time`]. `None` for an element of no recording.
    pub fn time_span(&self) -> Option<TimeSpan> {
        self.turn
            .as_ref()
            .map(|t| t.span)
            .or(self.time.as_deref().copied())
    }

    /// A table that is nothing but its header: no letter or digit in any row
    /// below it. A page break can fall inside a table's header, leaving the
    /// first part its top rows and, at most, a sliver of the row it cut (a
    /// superscript's top, a rule's mark); the part on the next page then
    /// finishes the header rather than repeating it.
    pub fn header_only(&self) -> bool {
        let (Some(rows), Some(n)) = (&self.cells, self.header_rows) else {
            return false;
        };
        n > 0
            && n <= rows.len()
            && rows[n..]
                .iter()
                .flatten()
                .all(|c| !c.chars().any(char::is_alphanumeric))
    }

    /// Whether each of a table's first `n` rows is a sub-header band
    /// ([`Element::sub_headers`]), a band past `n` left out: one pass, so a
    /// writer asks of a row in constant time rather than searching the list.
    pub(crate) fn sub_header_rows(&self, n: usize) -> Vec<bool> {
        let mut bands = vec![false; n];
        for &r in self.sub_headers.iter().flatten().filter(|&&r| r < n) {
            bands[r] = true;
        }
        bands
    }

    /// The element's box, or an empty one for sources without geometry.
    ///
    /// Convenience for geometric pipelines (PDF), where every element has a
    /// box by construction. Consumers deciding *whether* there is geometry
    /// must read [`Element::bbox`] directly — this collapses that distinction
    /// on purpose so layout code stays readable.
    pub fn rect(&self) -> BBox {
        self.bbox.unwrap_or_default()
    }
}

/// A value as its source stores it, typed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Datum {
    /// The XSD datatype, as a compact IRI: `xsd:decimal`, `xsd:boolean`,
    /// `xsd:date`, `xsd:time` or `xsd:dateTime`.
    #[serde(rename = "type")]
    pub datatype: &'static str,
    /// The value's lexical form in that datatype: `0.12345`, `true`,
    /// `2023-07-16T18:00:00`.
    pub value: String,
}

impl Datum {
    pub fn new(datatype: &'static str, value: impl Into<String>) -> Self {
        Datum {
            datatype,
            value: value.into(),
        }
    }
}

/// A page whose content nothing read.
///
/// The router can tell that a page carries content the text layer does not
/// hold — a scan, a vector drawing, glyphs whose Unicode cannot be trusted.
/// When no reader then supplies it, the honest output is *empty for that
/// page*, and a consumer cannot tell that apart from a page that was blank.
/// One report produced 126 bytes of XHTML for a whole document of drawings
/// with nothing in it saying so.
///
/// Carried beside the elements rather than as one of them. A marker element
/// would have to hold text to be visible, and inventing text puts characters
/// into the projection that every `nif:beginIndex` in the graph is counted
/// against.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UnreadPage {
    /// 0-based physical page, the same space as [`Element::page`].
    #[serde(rename = "pageIndex")]
    pub index: usize,
    /// What the router saw: `Scanned`, `NearBlank` or `BrokenText`; or
    /// `OcrSparse`, a page an OCR reading read whole that still holds next
    /// to no text; or `LaterPage`, a page after the first of a multi-page
    /// image file, which is not read; or `PastPageLimit`, a page past the
    /// most a document is read to (`budget::Limits::pages`): of a multi-page
    /// image file, the first page past it, after which its pages are not
    /// counted; or `PastMemoryLimit` or `PastWorkLimit`, a page of a PDF on
    /// or after the one its budget ran out on (`budget::Limits::memory`,
    /// `work`), before the page limit (see [`past_limit_reason`]).
    pub reason: String,
}

/// The reason a page past the page limit is listed unread
/// ([`UnreadPage::reason`]).
pub const PAST_PAGE_LIMIT: &str = "PastPageLimit";

/// The reason a page is listed unread where the memory a document may take
/// ran out before it ([`UnreadPage::reason`]).
pub const PAST_MEMORY_LIMIT: &str = "PastMemoryLimit";

/// The reason a page is listed unread where the work a document may take
/// ran out before it ([`UnreadPage::reason`]).
pub const PAST_WORK_LIMIT: &str = "PastWorkLimit";

/// The reason a page left unread by `limit` is listed by: a document read
/// short, to the page before the one the limit was passed on (a PDF whose
/// budget runs out), or to the page limit. A page past both is past the
/// page limit: raising the budget alone leaves it unread.
pub fn past_limit_reason(limit: crate::budget::Limit) -> &'static str {
    use crate::budget::Limit;
    match limit {
        Limit::Memory => PAST_MEMORY_LIMIT,
        Limit::Work => PAST_WORK_LIMIT,
        _ => PAST_PAGE_LIMIT,
    }
}

/// Whether `reason` lists a page a limit left unread ([`past_limit_reason`]): the
/// document was read short of it, and the page never looked at.
pub fn is_past_limit(reason: &str) -> bool {
    [PAST_MEMORY_LIMIT, PAST_WORK_LIMIT, PAST_PAGE_LIMIT].contains(&reason)
}

/// A raster region of a page whose content nothing read.
///
/// The page-level [`UnreadPage`] cannot say this: a page of prose with a
/// screenshot or a scanned table pasted into it has plenty of text, so it is
/// never an unread page, and the region's content is simply absent. The
/// router lists such a region for a reader; when none reads it (no OCR, no
/// model reading of the region or of its whole page), it is reported here,
/// with its box, so a consumer can crop it, read it, or at least know the
/// output may be missing what it holds. A probe that takes a photograph for
/// text routes it too, so a region is a place to look, not a loss: `fdoc
/// convert` warns about it on stderr and writes it into its output only with
/// `--unread-regions`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UnreadRegion {
    /// 0-based physical page, the same space as [`Element::page`].
    #[serde(rename = "pageIndex")]
    pub page: usize,
    /// Where on the page, in the same frame and the same `"x0,y0,x1,y1"`
    /// form as an element's `doc:bbox`: PDF units, top-left origin, the
    /// page as displayed.
    #[serde(serialize_with = "bbox_string")]
    pub bbox: crate::geom::BBox,
    /// `Region`: a raster region the text layer does not cover, large
    /// enough for the router to send a model. Or one the router declined,
    /// listed so a caller can decide: `Small`, whose pixels look like text
    /// but which covers under a tenth of the page, half an inch or more on
    /// its longer side; `NotTexty`, a tenth of the page or more whose
    /// pixels the probe did not take for text (a photograph, a chart). An
    /// OCR engine reads the first, nothing reads the second. Or
    /// `Unprobed`, an image nothing examined, half an inch or more on its
    /// longer side: the parse decoded no image (a plain run), or none under
    /// a tenth of the page (a run without OCR), so nothing tells a capture
    /// of text from a photograph. Only `Region` is warned about.
    pub reason: String,
}

/// Something the source's parser reported while reading a page.
///
/// A PDF interpreter that cannot decode an image still places it, so the
/// page looks exactly like one whose image decoded and held nothing to
/// read; only the parser knows the difference. Listed once per page and
/// kind, with how many times it was reported there.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ParseWarning {
    /// 0-based physical page, the same space as [`Element::page`].
    #[serde(rename = "pageIndex")]
    pub page: usize,
    /// As the parser names it: `ImageDecodeFailure`, an image it could not
    /// decode. Any other kind is passed on as named; the PDF interpreter
    /// also declares `UnsupportedFont`, but the version used never reports
    /// it.
    pub kind: String,
    pub count: usize,
    /// The stretch of a recording it is about, where it is about one: a part
    /// no reading came of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeSpan>,
}

impl ParseWarning {
    /// `kind`, `count` times, on `page` (0 for what has no pages).
    pub fn new(page: usize, kind: impl Into<String>, count: usize) -> Self {
        ParseWarning {
            page,
            kind: kind.into(),
            count,
            time: None,
        }
    }
}

/// A box as `doc:bbox` writes it, so one parser reads both.
fn bbox_string<S: serde::Serializer>(b: &crate::geom::BBox, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&format!("{:.2},{:.2},{:.2},{:.2}", b.x0, b.y0, b.x1, b.y1))
}

/// An image placed in a document's flow whose text nothing read.
///
/// The image's counterpart of [`UnreadPage`]: a pasted screenshot nothing
/// read leaves its figure and the text around it, and the output would
/// otherwise not say that its content is missing. Like it, carried beside
/// the elements rather than as one of them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct UnreadImage {
    /// The figure it is drawn as (`doc:figure`). An image several figures
    /// draw is read once, and listed once for each of them.
    pub figure: String,
    /// The name its crop and its words go by ([`crate::Picture::tag`], the
    /// first figure drawing it): a reading of it is `<stem>_<image>.json`.
    pub image: String,
    /// Where the file keeps it, as the file names it
    /// ([`crate::MediaSource::name`]).
    pub part: String,
    /// Why it was not read, one of eight:
    ///
    /// - `NotRead`: nothing was asked to read it, no reading of it was
    ///   supplied, or the configured model was not sent it, past the images
    ///   one document may send it (`escalation.max_crops`);
    /// - `Missing`: the file does not hold it (a link to an outside file, a
    ///   relationship it does not define);
    /// - `UnsupportedFormat`: a format no engine decodes (a vector drawing
    ///   kept as EMF or WMF);
    /// - `PastAllowance`: past the pictures, bytes or pixels one document may have
    ///   read ([`crate::Allowance::DOCUMENT`]);
    /// - `PastMemoryLimit` ([`PAST_MEMORY_LIMIT`]): read, but what its
    ///   reading makes is past what the document, and the pictures read
    ///   before it, left of its budget (`budget::Limits::memory`);
    /// - `Small`: nothing else read it, and it is under the pixels the
    ///   configured model is sent;
    /// - `NotTexty`: nothing else read it, and the pixel probe does not take
    ///   it for text, so the configured model was not sent it, or OCR read
    ///   it and what it read was noise;
    /// - `Failed`: its reading failed, the part it names is not there or
    ///   cannot be read, its part ends before its format can be told, or
    ///   its header does not parse, so the configured model was not sent it.
    pub reason: String,
}

/// One OCR reading whose words were laid into the output, with the engine's
/// own confidence in the words it took.
///
/// Information, not a verdict. The built-in engine's confidence is packed
/// near 1 and drops on a reading that failed as a whole, not on one misread
/// digit; no threshold is applied to any engine's here, and nothing is
/// routed on it. Only a reading of pixels that need not hold any text (a
/// PDF region the pixel probe does not take for text, a picture a document
/// places) is set aside as noise under a mean of 0.5, before it is taken:
/// it is then listed with [`set_aside`](OcrReading::set_aside), its words
/// and their confidence those it held, none of them in the output.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OcrReading {
    /// 0-based physical page read, the space of [`Element::page`]; absent
    /// for a picture inside a document without pages.
    #[serde(rename = "pageIndex", skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    /// The picture read, by the name its words go by (`m0`, `m3_1`), for a
    /// picture placed in a document's flow (a DOCX's, an XLSX's, an e-mail's).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Which crop of the page or picture was read: `full`, or `r{i}` for the
    /// page's region *i* as an OCR engine numbers them: the routed regions,
    /// numbered as a model's crops are, then those no model is sent.
    pub crop: String,
    /// The engine that read it, when the reading names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Words taken into the output, or lines for an engine that boxes lines
    /// rather than words (the built-in one does). For a reading set aside
    /// ([`set_aside`](OcrReading::set_aside)), the words it held, none of
    /// which is in the output.
    pub words: usize,
    /// Mean and lowest confidence (0-1) of the words (or lines) counted in
    /// `words`, to four decimals; absent when the engine gave none.
    #[serde(rename = "meanConfidence", skip_serializing_if = "Option::is_none")]
    pub mean_confidence: Option<f64>,
    #[serde(rename = "minConfidence", skip_serializing_if = "Option::is_none")]
    pub min_confidence: Option<f64>,
    /// Why the reading's words were set aside, none of them taken: `noise`,
    /// a photograph's grain or a gradient read for text. Absent for a
    /// reading taken, even one that took no word.
    #[serde(rename = "setAside", skip_serializing_if = "Option::is_none")]
    pub set_aside: Option<String>,
}

/// What a model was sent to read, as the engine prepared it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    /// The media type declared for it: `image/jpeg`, `video/mp4`.
    pub mime: String,
    /// Its size in bytes, as sent.
    pub bytes: u64,
    /// Its width and height in pixels, as sent (after any downscaling), for
    /// a picture. Absent for audio and video.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Its duration in milliseconds, for audio and video: what a provider
    /// counts the input by (so many tokens a second). Absent for a picture.
    /// Written `duration_ms`, as every count of milliseconds in the output
    /// is (`start_ms` and `end_ms` of a turn or a time span), not in the
    /// camel case of the other fields.
    #[serde(rename = "duration_ms", skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// One model reading asked for a description, taken or dropped: the
/// counterpart of [`OcrReading`] for a [`DESCRIPTION`] element.
///
/// The description element says what was written about what; this says how
/// it came to be written, which is the reading's and not the document's: a
/// figure described twice by two models has two of these. A reading whose
/// answer was dropped (empty, a refusal, malformed) made no element and is
/// listed here with [`dropped`](DescriptionReading::dropped), so a caller
/// can tell a figure nobody described from one whose description failed.
/// That is about the run, not the document: [`Notes::summary`] says it, and
/// the graph lists only the readings taken.
/// A recording's transcription is not one: it is a [`TranscriptionReading`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DescriptionReading {
    /// The figure described, as [`Element::describes`] names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub figure: Option<String>,
    /// The picture read, by the name its crop goes by (`m0`, `m3_1`), as
    /// [`OcrReading::image`] names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// 0-based physical page, the space of [`Element::page`], for a
    /// document with pages.
    #[serde(rename = "pageIndex", skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    /// The stretch of the recording sent, for a reading of one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeSpan>,
    /// The model as the caller that sent the request reports it
    /// (`gemini-2.5-flash`): the engine sends nothing itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The name and version of the prompt the engine supplied
    /// (`describe-image-v1`), so a description can be traced to the words
    /// it was asked with.
    pub prompt: String,
    /// What was sent.
    pub sent: Sent,
    /// Why the answer made no element: `empty`, `refused`, `invalid`, said
    /// by the reader that dropped it. Absent for a reading taken.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropped: Option<String>,
}

/// One model reading of a recording: the call that heard its speech, and
/// for a video saw the text on its screen and, where asked, described its
/// shots. The counterpart of [`DescriptionReading`] for a transcription.
///
/// A record of its own, not a kind of description reading: one call makes
/// every turn, every text on the screen and every shot of the recording, so
/// it names no figure, image or page, and it is never dropped whole into a
/// missing element (an answer that is no reading fails the conversion; the
/// entries it drops are counted in [`Notes::warnings`]). The shots it
/// describes are [`DESCRIPTION`] elements placed in time, written by this
/// reading, which `prompt` names.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionReading {
    /// The stretch of the recording sent: the whole of it, for one call.
    pub time: TimeSpan,
    /// The local engine that heard it (`whisper`); absent for a caller's
    /// model, which the request was sent to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// The model as the caller that sent the request reports it; for a
    /// local engine, its model's file name (`ggml-base.bin`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The name and version of the prompt the engine supplied
    /// (`transcribe-video-v1`), which says what was asked for. Empty, and
    /// not written, for a local engine, which is asked nothing.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// The language the speech was heard in, as the engine names it
    /// (`en`): the one asked for, or the one it detected. Absent where the
    /// reading does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// What was sent, with its duration: for a local engine, the sound it
    /// was given, decoded (`audio/pcm`, 16 kHz mono 32-bit float).
    pub sent: Sent,
    /// What decoded the sound first, with its version (`ffmpeg 8.0.1`),
    /// where it was not sent as the recording holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decoder: Option<String>,
}

/// A video's pictures looked through for the frames worth reading: what
/// decoded them, by which rule frames were kept, and how many were. The
/// frames themselves are `doco:Figure` elements placed in time.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameReading {
    /// The stretch of the recording looked through: all of it, unless the
    /// most frames were kept, or the decoder failed, before its end.
    pub time: TimeSpan,
    /// What decoded them, with its version: `ffmpeg 8.0.1`.
    pub decoder: String,
    /// The scene score a change of picture is told by, from 0 to 1.
    pub threshold: f64,
    /// The least time between two frames kept, in milliseconds.
    pub min_gap_ms: u64,
    /// The most time between two frames kept, in milliseconds.
    pub max_gap_ms: u64,
    /// How many were kept.
    pub frames: usize,
}

/// A recording's speech read from its subtitles rather than heard by a
/// model: the counterpart of [`TranscriptionReading`] for turns that a text
/// track of the recording's container, or a subtitle file delivered with
/// it, already held. No model and no prompt: nothing was sent anywhere.
///
/// It names where the words came from, a track of the container
/// ([`track`](SubtitleReading::track), with its language and name) or a
/// file ([`file`](SubtitleReading::file)), and how that source declared
/// itself, so a caller can tell a transcript the recording's maker wrote
/// from one a model heard, and a subtitle for the hard of hearing (which
/// writes sounds as well as words) from one that is not.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleReading {
    /// The stretch of the recording the subtitles stand for: the whole of
    /// it.
    pub time: TimeSpan,
    /// The subtitle format, by name: `SubRip`, `WebVTT`, `ASS`, `SSA`,
    /// `3GPP timed text`.
    pub format: String,
    /// The track's number in its container (an ISO base media file's track
    /// ID, a Matroska track number), for a track.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<u64>,
    /// The file's name, without its directory, for a subtitle file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The track's language as its container declares it (`eng`, `en-GB`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// The track's name as its container declares it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The cues read, for a track.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cues: Option<usize>,
    /// The container flags the track as its default.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    /// The container flags the track as forced (shown whatever the viewer
    /// chose: signs and foreign speech only). Read only when asked for.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub forced: bool,
    /// The track is for the deaf and hard of hearing: its text holds
    /// sounds (`[music]`, `(door slams)`) as well as speech, kept as
    /// written.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hearing_impaired: bool,
}

/// What a document says about itself: its title, who made it, and when.
///
/// Declared, never inferred: a PDF's Info dictionary, an Office file's core
/// properties, an HTML page's `<title>`, an email's headers. A guess at a
/// PDF's title from its largest line would be a reading of the page, and
/// that belongs in the elements. What a file declares can still be stale —
/// a title of `Microsoft Word - draft3.doc` is what that file says.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct DocumentInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// As the document names them: a display name, or `Name <address>`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub creators: Vec<String>,
    /// ISO 8601. An email's is when it was sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// For a document read from a record: the notation the record is
    /// written in (`xml`, `json`, `axf`). Absent for every other reader.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_syntax: Option<String>,
    /// For a document read from a record: what the record says it is, the
    /// name of an XML record's root element or the class of a media asset
    /// (its `mdclass`). Absent for a JSON record, which names none, and
    /// for every other reader.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_root: Option<String>,
}

impl DocumentInfo {
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.creators.is_empty()
            && self.created.is_none()
            && self.modified.is_none()
            && self.record_syntax.is_none()
            && self.record_root.is_none()
    }
}

/// A W3C date, time or date-time as XML Schema writes it, with the XSD
/// datatype it is — `2026-07-17` an `xsd:date`, `13:48:05Z` an `xsd:time`,
/// `2026-07-17T13:48Z` the `xsd:dateTime` `2026-07-17T13:48:00Z` — or `None`
/// when it is not a real one.
///
/// A value typed as one of these that is not one fails a validating store's
/// whole insert, and a file's dates are whatever its writer put there. So
/// they are checked rather than passed on: no day that does not exist, no
/// zone beyond ±14:00, and the seconds XML Schema requires and a W3C
/// date-time may leave out. Nothing but ASCII is a date.
pub fn xsd_temporal(s: &str) -> Option<(&'static str, String)> {
    let s = s.trim();
    if !s.is_ascii() {
        return None;
    }
    if let Some(date) = s.get(..10).filter(|d| is_date(d)) {
        let rest = &s[10..];
        return match rest.strip_prefix('T') {
            Some(time) => Some(("xsd:dateTime", format!("{date}T{}", clock(time)?))),
            None => Some(("xsd:date", format!("{date}{}", zone(rest)?))),
        };
    }
    Some(("xsd:time", clock(s)?))
}

/// [`xsd_temporal`] for a date or a date-time, as a document dates itself.
pub fn xsd_date_time(s: &str) -> Option<String> {
    xsd_temporal(s)
        .filter(|(ty, _)| *ty != "xsd:time")
        .map(|(_, v)| v)
}

/// Exactly `n` ASCII digits, as a number.
fn digits(t: &str, n: usize) -> Option<u32> {
    (t.len() == n && t.bytes().all(|b| b.is_ascii_digit()))
        .then(|| t.parse().ok())
        .flatten()
}

/// `YYYY-MM-DD`, ten ASCII bytes, naming a day that exists.
fn is_date(d: &str) -> bool {
    let (Some(y), Some(m), Some(day)) = (
        digits(&d[0..4], 4),
        digits(&d[5..7], 2),
        digits(&d[8..10], 2),
    ) else {
        return false;
    };
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    &d[4..5] == "-" && &d[7..8] == "-" && (1..=days).contains(&day)
}

/// `hh:mm`, `hh:mm:ss` or `hh:mm:ss.f…`, then a [`zone`], as XML Schema
/// writes it: with its seconds.
fn clock(t: &str) -> Option<String> {
    let (time, tz) = t.split_at(t.find(['Z', '+', '-']).unwrap_or(t.len()));
    let tz = zone(tz)?;
    let mut parts = time.splitn(3, ':');
    let (hh, mm) = (parts.next()?, parts.next()?);
    let sec = parts.next().unwrap_or("00");
    let (whole, frac) = match sec.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (sec, None),
    };
    let ok = digits(hh, 2).is_some_and(|h| h <= 23)
        && digits(mm, 2).is_some_and(|m| m <= 59)
        && digits(whole, 2).is_some_and(|s| s <= 59)
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| format!("{hh}:{mm}:{sec}{tz}"))
}

/// Nothing, `Z`, or `±hh:mm` no further than 14 hours from UTC.
fn zone(z: &str) -> Option<&str> {
    match z.as_bytes() {
        [] | [b'Z'] => Some(z),
        [b'+' | b'-', _, _, b':', _, _] => {
            let (h, m) = (digits(&z[1..3], 2)?, digits(&z[4..6], 2)?);
            (h < 14 && m < 60 || h == 14 && m == 0).then_some(z)
        }
        _ => None,
    }
}

/// A file carried inside a document, described.
///
/// Only described: an attachment is a document of its own, which its own
/// reader reads, and its bytes are the parsing reader's to hand back beside
/// the elements. What the element model keeps is that it is there.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    /// The MIME type the document declares for it.
    pub content_type: String,
    /// In bytes, decoded.
    pub size: usize,
    /// Its decoded bytes as lowercase hex SHA-256: the same file sent in
    /// fifty messages, under any name, is one file.
    pub sha256: String,
    /// Shown in the body, as an image pasted into a message is, rather than
    /// attached to it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inline: bool,
}

/// Facts about a document that are not elements of it.
///
/// Additive: the emitters take this where they can carry it, and their
/// existing signatures stay valid with an empty one. Not `Eq`: a region's
/// box and a reading's confidence are floating-point.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Notes {
    pub unread: Vec<UnreadPage>,
    /// Raster regions of pages otherwise read, which nothing read.
    pub unread_regions: Vec<UnreadRegion>,
    /// What the parser reported while reading the pages.
    pub warnings: Vec<ParseWarning>,
    /// Images placed in the flow whose text nothing read.
    pub unread_images: Vec<UnreadImage>,
    /// The OCR readings taken into the output, with their confidence.
    pub ocr: Vec<OcrReading>,
    /// The model readings asked for a description, taken or dropped.
    pub descriptions: Vec<DescriptionReading>,
    /// The model readings of a recording, its transcription.
    pub transcriptions: Vec<TranscriptionReading>,
    /// A recording's speech read from its subtitles, in place of a
    /// transcription.
    pub subtitles: Vec<SubtitleReading>,
    /// The readings of a video's frames: how they were chosen.
    pub frames: Vec<FrameReading>,
    /// Running header and footer text, kept once because it identifies the
    /// document even though it is noise inside the body.
    pub running_text: Vec<String>,
    pub info: DocumentInfo,
    pub attachments: Vec<Attachment>,
}

impl Notes {
    pub fn is_empty(&self) -> bool {
        self.unread.is_empty()
            && self.unread_regions.is_empty()
            && self.warnings.is_empty()
            && self.unread_images.is_empty()
            && self.ocr.is_empty()
            && self.descriptions.is_empty()
            && self.transcriptions.is_empty()
            && self.subtitles.is_empty()
            && self.frames.is_empty()
            && self.running_text.is_empty()
            && self.info.is_empty()
            && self.attachments.is_empty()
    }

    /// One line a human or a model can act on, or `None` when nothing is
    /// wrong. Deliberately prose: it ends up in a comment, and a comment
    /// nobody understands is not a warning.
    ///
    /// An unread page is said to be missing from the output: the router
    /// found its text is pixels, and nothing read them. A raster region
    /// only may hold content: a pixel probe that takes a photograph for text
    /// routes it like a capture, and nothing tells the two apart until a
    /// reader has read it. So a writer is given the regions only when its
    /// caller asks for them (`fdoc convert --unread-regions`); otherwise
    /// they are said on stderr alone, beside the output, not in it. A
    /// description a caller asked for and a model's answer could not give
    /// ([`DescriptionReading::dropped`]) is said too: the output is without
    /// it.
    pub fn summary(&self) -> Option<String> {
        let mut said: Vec<String> = Vec::new();
        // What the output is missing: the pages nothing read, then those a
        // limit left unread, said in one sentence each, and that they are
        // missing said once after them.
        let mut missing: Vec<String> = Vec::new();
        // The pages a limit left unread were never looked at: said apart,
        // as one run for each limit, however many there are; the budget's
        // first, as its pages come first.
        let (past, unread): (Vec<&UnreadPage>, Vec<&UnreadPage>) =
            self.unread.iter().partition(|u| is_past_limit(&u.reason));
        if !unread.is_empty() {
            let mut pages: Vec<usize> = unread.iter().map(|u| u.index + 1).collect();
            pages.sort_unstable();
            pages.dedup();
            let mut reasons: Vec<&str> = unread.iter().map(|u| u.reason.as_str()).collect();
            reasons.sort_unstable();
            reasons.dedup();
            missing.push(format!(
                "page{} {} carr{} content no reader transcribed ({})",
                if pages.len() == 1 { "" } else { "s" },
                page_runs(&pages),
                if pages.len() == 1 { "ies" } else { "y" },
                reasons.join(", ")
            ));
        }
        for (reason, limit) in [
            (PAST_MEMORY_LIMIT, "memory limit"),
            (PAST_WORK_LIMIT, "work limit"),
            (PAST_PAGE_LIMIT, "page limit"),
        ] {
            let pages = past.iter().filter(|u| u.reason == reason);
            let (first, last, n) = pages.fold((usize::MAX, 0, 0), |(f, l, n), u| {
                (f.min(u.index + 1), l.max(u.index + 1), n + 1)
            });
            match n {
                0 => {}
                1 => missing.push(format!("page {first} is past the {limit}, not read")),
                _ => missing.push(format!(
                    "pages {first}-{last} are past the {limit}, not read ({n} pages)"
                )),
            }
        }
        if !missing.is_empty() {
            said.push(format!(
                "{}. This output is missing it.",
                missing.join(". ")
            ));
        }
        // Only the regions the router sent a reader to: one it declined is a
        // logo or a photograph as often as content, listed in
        // `doc:unreadRegions` for a caller to judge, not warned about. So is
        // an image no pixel of which was looked at (`Unprobed`): a plain run
        // examines none, and saying so in every document with a logo would
        // warn about most of them for what a parse that reads nothing never
        // meant to read.
        let mut regions: Vec<&UnreadRegion> = self
            .unread_regions
            .iter()
            .filter(|r| r.reason == "Region")
            .collect();
        if !regions.is_empty() {
            // Each with its page (1-based, as above) and its box, to the
            // unit: enough to find it on the page, and the exact box is in
            // `doc:unreadRegions`.
            regions.sort_by(|a, b| {
                (a.page, a.bbox.y0, a.bbox.x0)
                    .partial_cmp(&(b.page, b.bbox.y0, b.bbox.x0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let at: Vec<String> = regions
                .iter()
                .map(|r| {
                    let b = r.bbox;
                    format!(
                        "page {} at {:.0},{:.0},{:.0},{:.0}",
                        r.page + 1,
                        b.x0,
                        b.y0,
                        b.x1,
                        b.y1
                    )
                })
                .collect();
            let one = at.len() == 1;
            said.push(format!(
                "{} raster region{} may hold content no reader transcribed: {}.",
                at.len(),
                if one { "" } else { "s" },
                at.join("; ")
            ));
        }
        // A description a caller asked for that a model's answer could not
        // give: the output is without it, as it is without an unread
        // page's text, and a figure nobody described must not pass for one
        // whose description failed. Each is named by what it was to
        // describe, the first few, and the rest counted; every reading is in
        // `doc:descriptionReadings`.
        let dropped: Vec<&DescriptionReading> = self
            .descriptions
            .iter()
            .filter(|r| r.dropped.is_some())
            .collect();
        if !dropped.is_empty() {
            let mut why: Vec<&str> = dropped
                .iter()
                .filter_map(|r| r.dropped.as_deref())
                .collect();
            why.sort_unstable();
            why.dedup();
            let mut named: Vec<String> = dropped
                .iter()
                .take(DROPPED_NAMED)
                .map(|r| r.subject())
                .collect();
            if dropped.len() > DROPPED_NAMED {
                named.push(format!("{} more", dropped.len() - DROPPED_NAMED));
            }
            let one = dropped.len() == 1;
            said.push(format!(
                "{} description{} asked of a model {} dropped ({}), not written: {}.",
                dropped.len(),
                if one { "" } else { "s" },
                if one { "was" } else { "were" },
                why.join(", "),
                named.join("; ")
            ));
        }
        (!said.is_empty()).then(|| format!("fluree-doc-parse: {}", said.join(" ")))
    }
}

/// How many dropped descriptions [`Notes::summary`] names before it counts
/// the rest: a line for a person, where a document of a thousand pictures
/// whose every answer failed would otherwise make a line of a thousand.
const DROPPED_NAMED: usize = 5;

impl DescriptionReading {
    /// What the reading was to describe, for a person: the figure, else
    /// the picture, else the stretch of the recording, else the page.
    fn subject(&self) -> String {
        if let Some(f) = &self.figure {
            return f.clone();
        }
        if let Some(i) = &self.image {
            return format!("image {i}");
        }
        if let Some(t) = self.time {
            return crate::emit::clock_span(t);
        }
        match self.page {
            Some(p) => format!("page {}", p + 1),
            None => "the document".to_string(),
        }
    }
}

/// Sorted, distinct page numbers as a list a reader can take in: a run of
/// consecutive pages as its first and last, `1, 4–9, 12`, so the 10,000
/// unread pages after the first of a TIFF read as one range, not a line of
/// 60 kB.
fn page_runs(pages: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < pages.len() {
        let mut j = i;
        while j + 1 < pages.len() && pages[j + 1] == pages[j] + 1 {
            j += 1;
        }
        out.push(if j == i {
            pages[i].to_string()
        } else {
            format!("{}–{}", pages[i], pages[j])
        });
        i = j + 1;
    }
    out.join(", ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_pages_a_limit_left_unread_are_said_as_a_run_for_each_limit() {
        use super::*;
        use crate::budget::Limit;
        let page = |index: usize, reason: &str| UnreadPage {
            index,
            reason: reason.into(),
        };
        // Read to page 3, the memory out on page 4; the page limit 6.
        let mut unread = vec![page(1, "Scanned")];
        unread.extend((3..6).map(|i| page(i, past_limit_reason(Limit::Memory))));
        unread.extend((6..9).map(|i| page(i, PAST_PAGE_LIMIT)));
        let notes = Notes {
            unread,
            ..Default::default()
        };
        assert_eq!(
            notes.summary().unwrap(),
            "fluree-doc-parse: page 2 carries content no reader transcribed (Scanned). \
             pages 4-6 are past the memory limit, not read (3 pages). \
             pages 7-9 are past the page limit, not read (3 pages). This output is missing it."
        );
        let notes = Notes {
            unread: vec![page(9, PAST_WORK_LIMIT)],
            ..Default::default()
        };
        assert_eq!(
            notes.summary().unwrap(),
            "fluree-doc-parse: page 10 is past the work limit, not read. \
             This output is missing it."
        );
        assert!(is_past_limit(PAST_WORK_LIMIT) && !is_past_limit("LaterPage"));
    }

    #[test]
    fn a_description_a_model_could_not_give_is_said_and_one_taken_is_not() {
        use super::*;
        let reading = |figure: Option<&str>, dropped: Option<&str>| DescriptionReading {
            figure: figure.map(Into::into),
            image: None,
            page: Some(2),
            time: None,
            model: Some("a-model".into()),
            prompt: "describe-image-v1".into(),
            sent: Sent {
                mime: "image/png".into(),
                bytes: 1,
                width: Some(1),
                height: Some(1),
                duration_ms: None,
            },
            dropped: dropped.map(Into::into),
        };
        let taken = Notes {
            descriptions: vec![reading(Some("figure-0-1"), None)],
            ..Default::default()
        };
        assert_eq!(taken.summary(), None);
        let shot = DescriptionReading {
            time: Some(TimeSpan::new(65_000, 72_250)),
            page: None,
            ..reading(None, Some("invalid"))
        };
        let notes = Notes {
            descriptions: vec![
                reading(Some("figure-0-1"), None),
                reading(Some("figure-2-4"), Some("empty")),
                reading(None, Some("refused")),
                shot,
            ],
            ..Default::default()
        };
        assert_eq!(
            notes.summary().unwrap(),
            "fluree-doc-parse: 3 descriptions asked of a model were dropped \
             (empty, invalid, refused), not written: figure-2-4; page 3; 01:05–01:12."
        );
        // A thousand failed, five named: a line, not a page.
        let many = Notes {
            descriptions: (0..1000)
                .map(|i| reading(Some(&format!("figure-{i}")), Some("empty")))
                .collect(),
            ..Default::default()
        };
        let s = many.summary().unwrap();
        assert!(s.ends_with("figure-3; figure-4; 995 more."), "{s}");
        assert!(s.starts_with("fluree-doc-parse: 1000 descriptions"), "{s}");
    }

    #[test]
    fn an_element_s_rarely_filled_fields_take_a_pointer_s_room() {
        // Every element of every document holds these, and only a record's
        // fill them: held inline they made each element 80 bytes larger.
        // The types are pinned: this does not build if one is held inline
        // again. An optional box takes a pointer's room.
        type Boxed<'e> = (
            &'e Option<Box<GroupOccurrence>>,
            &'e Option<Box<TrackSpan>>,
            &'e Option<Box<String>>,
            &'e Option<Box<TimeSpan>>,
        );
        fn fields(e: &Element) -> Boxed<'_> {
            (&e.group, &e.track_span, &e.describes, &e.time)
        }
        let e = Element::new("Paragraph", "a", "rust", "declared");
        let (group, span, describes, time) = fields(&e);
        assert!(group.is_none() && span.is_none() && describes.is_none() && time.is_none());
    }

    /// The whole element's size, so that a new field held inline is seen
    /// too. A document has an element a paragraph: a field most of them
    /// leave empty is boxed, and only one nearly all fill raises this.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn an_element_takes_no_more_room_than_it_did() {
        assert!(
            std::mem::size_of::<Element>() <= 632,
            "an element takes {} bytes: box the field that was added",
            std::mem::size_of::<Element>()
        );
    }

    #[test]
    fn a_description_s_lines_end_in_a_line_feed_however_the_model_wrote_them() {
        let d = Element::description("A chart.\r\nIt rises.\rThen falls.\n", None, "vlm");
        assert_eq!(d.text, "A chart.\nIt rises.\nThen falls.\n");
    }

    #[test]
    fn a_stray_control_goes_and_the_links_move_with_the_text() {
        let mut e = Element {
            cells: Some(vec![vec!["\u{17} a".into(), "b\u{7}c".into()]]),
            links: Some(vec![Link {
                target: Target::Uri {
                    uri: "https://example.com".into(),
                },
                // `unit`, after the control and the space set with it.
                begin: Some(11),
                end: Some(15),
            }]),
            ..Element::new(
                "doc:ListItem",
                "\u{17} Keep the unit dry.",
                "rust",
                "marker",
            )
        };
        e.scrub_controls();
        assert_eq!(e.text, "Keep the unit dry.");
        let link = &e.links.as_ref().unwrap()[0];
        assert_eq!(
            &e.text.chars().collect::<Vec<_>>()[link.begin.unwrap()..link.end.unwrap()],
            "unit".chars().collect::<Vec<_>>()
        );
        assert_eq!(e.cells.unwrap()[0], ["a", "bc"]);
        assert!("tab\tand\nline".chars().all(|c| !is_stray_control(c)));
    }

    use super::*;

    #[test]
    fn a_turn_is_written_as_it_was_before_its_span_had_a_type() {
        let t = Turn::new(Some("Ada Park".into()), 1_000, 4_500);
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            r#"{"speaker":"Ada Park","start_ms":1000,"end_ms":4500}"#
        );
        let t = Turn::new(None, 0, 0);
        assert_eq!(
            serde_json::to_string(&t).unwrap(),
            r#"{"start_ms":0,"end_ms":0}"#
        );
    }

    #[test]
    fn speech_and_what_is_not_speech_are_timed_by_one_span() {
        let mut said = Element::new("doco:Paragraph", "Ada: Hi.", "vtt", "vtt");
        said.turn = Some(Turn::new(Some("Ada".into()), 10, 20));
        assert_eq!(said.time_span(), Some(TimeSpan::new(10, 20)));
        let shown = Element {
            time: Some(Box::new(TimeSpan::new(30, 30))),
            on_screen: true,
            ..Element::new("doco:Paragraph", "Q3 RESULTS", "vlm", "model")
        };
        assert_eq!(shown.time_span(), Some(TimeSpan::new(30, 30)));
        let json = serde_json::to_value(&shown).unwrap();
        assert_eq!(
            json["time"],
            serde_json::json!({"start_ms": 30, "end_ms": 30})
        );
        assert_eq!(json["on_screen"], true);
        // Neither, nothing: a page's paragraph is in no recording.
        let page = Element::new("doco:Paragraph", "Text.", "rust", "layout");
        assert_eq!(page.time_span(), None);
        let json = serde_json::to_value(&page).unwrap();
        assert!(json.get("time").is_none() && json.get("on_screen").is_none());
    }

    #[test]
    fn a_description_is_told_apart_by_its_kind_its_provenance_and_what_it_describes() {
        let d = Element::description("A bar chart of sales.", Some("figure-0-1".into()), "vlm");
        assert_eq!(d.kind, DESCRIPTION);
        assert_eq!(d.text, "A bar chart of sales.");
        assert_eq!((d.provenance, d.evidence), ("vlm", "model"));
        let json = serde_json::to_value(&d).unwrap();
        assert_eq!(json["type"], "doc:Description");
        assert_eq!(json["describes"], "figure-0-1");
        let reading = DescriptionReading {
            figure: Some("figure-0-1".into()),
            image: Some("m1".into()),
            page: None,
            time: None,
            model: Some("a-model".into()),
            prompt: "describe-image-v1".into(),
            sent: Sent {
                mime: "image/jpeg".into(),
                bytes: 48_213,
                width: Some(1024),
                height: Some(683),
                duration_ms: None,
            },
            dropped: None,
        };
        assert_eq!(
            serde_json::to_value(&reading).unwrap(),
            serde_json::json!({
                "figure": "figure-0-1",
                "image": "m1",
                "model": "a-model",
                "prompt": "describe-image-v1",
                "sent": {"mime": "image/jpeg", "bytes": 48213, "width": 1024, "height": 683}
            })
        );
        let notes = Notes {
            descriptions: vec![reading],
            ..Default::default()
        };
        assert!(!notes.is_empty());
    }

    #[test]
    fn unread_pages_in_a_run_are_summarised_as_a_range() {
        assert_eq!(page_runs(&[1, 4, 5, 6, 9, 10, 12]), "1, 4–6, 9–10, 12");
        assert_eq!(page_runs(&[3]), "3");
        // A TIFF of 10,050 pages, the first read: one range.
        let n = Notes {
            unread: (1..10_050)
                .map(|index| UnreadPage {
                    index,
                    reason: "LaterPage".into(),
                })
                .collect(),
            ..Default::default()
        };
        let s = n.summary().unwrap();
        assert!(s.contains("pages 2–10050 carry content"), "{s}");
        assert!(s.len() < 200, "{s}");
    }

    #[test]
    fn a_date_is_passed_on_only_as_a_real_one() {
        let ok = |s: &str| xsd_date_time(s);
        assert_eq!(ok("2026-07-17").as_deref(), Some("2026-07-17"));
        assert_eq!(
            ok("2026-07-17T13:48Z").as_deref(),
            Some("2026-07-17T13:48:00Z")
        );
        assert_eq!(
            ok("2026-07-17T13:48:05.25+02:00").as_deref(),
            Some("2026-07-17T13:48:05.25+02:00")
        );
        assert_eq!(
            ok("2024-02-29T00:00:00").as_deref(),
            Some("2024-02-29T00:00:00")
        );
        for bad in [
            "2023-02-29",
            "2026-13-01",
            "2026-04-31T10:00:00",
            "2026-07-17T25:00:00",
            "2026-07-17Tnoon",
            "2026-07-17T10:00:00+5",
            "2026-07-17T1:00:00",
            "2026-07-17T10:5",
            "2026-07-17T10:00:00.",
            "2026-7-17",
            "sometime",
            // Beyond ±14:00, and not ASCII where a zone's digits go.
            "2026-07-17T10:00:00+14:59",
            "2026-07-17T10:00:00+15:00",
            "2026-07-17T10:00:00+0\u{e9}00",
            "2026-07-17T10:00:00+\u{e9}:00",
            "\u{e9}026-07-17",
        ] {
            assert_eq!(ok(bad), None, "{bad}");
        }
        assert_eq!(
            ok("2026-07-17T10:00:00-14:00").as_deref(),
            Some("2026-07-17T10:00:00-14:00")
        );
    }

    #[test]
    fn a_temporal_value_is_typed_by_what_it_is() {
        let t = |s: &str| xsd_temporal(s);
        let is = |ty: &'static str, v: &str| Some((ty, v.to_string()));
        assert_eq!(t("2026-07-17"), is("xsd:date", "2026-07-17"));
        // A date with a zone is a date, colon or not.
        assert_eq!(t("2026-07-17+02:00"), is("xsd:date", "2026-07-17+02:00"));
        assert_eq!(
            t("2026-07-17T10:00"),
            is("xsd:dateTime", "2026-07-17T10:00:00")
        );
        assert_eq!(t("13:48:05Z"), is("xsd:time", "13:48:05Z"));
        assert_eq!(t("2026-02-30"), None);
        assert_eq!(t("2026-07-17+2"), None);
        // A time is not a date a document can be dated by.
        assert_eq!(xsd_date_time("13:48:05"), None);
    }
}
