# The element model

Every reader — PDF, Markdown, plain text, HTML, DOCX, PPTX, XLSX, transcripts, email — produces a flat
`Vec<Element>` in reading order. Every output format is a projection of that
list. Nothing else is shared between a reader and an emitter, which is what
lets a Markdown consumer avoid compiling a PDF engine.

## The element

```rust
pub struct Element {
    pub id: String,             // "elem-00001"
    pub kind: String,           // DoCO class, e.g. "doco:Paragraph"
    pub page: usize,            // 0-based; 0 for formats without pages
    pub bbox: Option<BBox>,     // absent when the source has no geometry
    pub text: String,
    pub level: Option<usize>,      // 1-6, only on doco:SectionTitle
    pub depth: usize,              // list nesting, only on doc:ListItem; 0 at the top
    pub cells: Option<Vec<Vec<String>>>,  // row-major, only on doco:Table
    pub header_rows: Option<usize>,
    pub sub_headers: Option<Vec<usize>>,
    pub restated_headers: Option<Vec<usize>>,
    pub merged_down: Option<Vec<bool>>,   // cell continues the one above
    pub merged_left: Option<Vec<bool>>,   // cell continues the one to its left
    pub datums: Option<Vec<Vec<Option<Datum>>>>, // each cell's stored value, typed, where declared
    pub figure: Option<String>,           // shared id for fragments of one drawing
    pub links: Option<Vec<Link>>,         // hyperlinks over this element's text
    pub describes: Option<String>,        // doc:Description: the figure id it describes
    pub turn: Option<Turn>,               // speech: speaker, and its TimeSpan
    pub time: Option<TimeSpan>,           // a recording's time for what is not speech
    pub on_screen: bool,                  // text shown on a recording's screen
    pub message: Option<Box<Message>>,    // email: the header of the message this opens
    pub resumes: Option<String>,          // email: id of the element opening the message this goes back to
    pub signature: bool,                  // email: part of a message's signature
    pub provenance: &'static str,         // "rust" | "vlm" | "ocr"
    pub evidence: &'static str,           // which signal classified it
}
```

A reader builds one from `Element::new(kind, text, provenance, evidence)`,
which leaves everything else absent, and writes what it knows over that:
`Element { page, level, ..Element::new("doco:SectionTitle", text, "pptx", "pptx") }`.

## The DoCO classes

Structure is typed with [DoCO](http://purl.org/spar/doco), the Document
Components Ontology, with FOAF's `foaf:Document` for the root, and with
Fluree's `doc:` namespace where no standard ontology has a class:

| class | what it is |
|---|---|
| `foaf:Document` | the root |
| `doco:Title` | the title the document declares for itself |
| `doco:Subtitle` | the title's subtitle, directly after it |
| `doco:BodyMatter` | the body partition |
| `doco:Section` | a heading and everything under it |
| `doco:SectionTitle` | the heading itself, with `level` |
| `doco:Paragraph` | a block of prose |
| `doco:List` / `doc:ListItem` | a list, and the mark on each of its items |
| `doco:Table` | a table, with `cells` |
| `doco:Figure` | text inside a drawing, or an [anchor](../integration/anchors.md) for an escalated region |
| `doc:Description` | what a model wrote about a figure or a stretch of a recording, where a caller asked for one |

Readers emit seven of these — `Title`, `Subtitle`, `SectionTitle`,
`Paragraph`, `ListItem`, `Table` and `Figure` — and a caller that asks a
model to describe a picture or a shot places a `doc:Description`. `Document`, `BodyMatter`, `Section`, `List` and
`doc:TableCell` are minted by the [DoCO emitter](../formats/doco.md) when the
flat list becomes a graph.

`doc:ListItem` is the element model's own mark, not a class in the graph: a
flat list of elements needs it to say which belong to a list. In the DoCO
graph an item is the `doco:Paragraph` it holds, and the `doco:List`
containing it is what makes it a member, as DoCO models lists.

An item's `depth` says how deeply its list is nested: 0 for a top-level
list's item, 1 for an item of a list set inside one of those, and so on. An
item one deeper than the item before it opens a list inside that item. Word's
list level (`w:ilvl`), a slide paragraph's outline level, HTML lists nested in
items and Markdown lists nested by indent all set it. A reader that can't
tell leaves it at 0, a flat list.

A `doco:Title` is the document's own title: Word's Title style, the title
on a deck's title slide, and a PDF's title read off its first page where it
is sure (its evidence says how: `metadata`, `outline` or `type`). It heads
the document, apart from its sections, which start
at level 1. The first is the document's; the emitter reads any later one as a
top-level heading. A document with no `doco:Title` is untitled.

A `doco:Subtitle` is the title's subtitle, the element directly after the
title: Word's Subtitle style, a title slide's subtitle, and a PDF's line set
as one under a sure title (evidence `subtitle`). It opens no section. A PDF's
kicker, a line set over its title, is a `doco:Paragraph` before it with
evidence `kicker`. The [DoCO format](../formats/doco.md#the-title-its-subtitle-and-its-kickers)
gives the whole contract.

`doco:Caption` and `doco:FrontMatter` are **not** emitted — see the
[vocabulary](../reference/vocabulary.md#types) for why.

The flat list carries containment implicitly through order, heading level
and list depth.
The [DoCO JSON-LD output](../formats/doco.md) makes it explicit as `po:contains`
edges, deriving `doco:Section` nesting from heading levels.

## Why flat

Reading order *is* the document. A tree would force the reader to commit to a
containment decision at parse time, before headings are known — and heading
detection is the least certain part of the pipeline, the one most likely to be
revised by a [later tier](escalation.md). Keeping the list flat means an
arbitration pass can promote a paragraph to a heading without restructuring
anything; the tree is derived once, at emission.

## Figures

A `doco:Figure` is text found inside a drawing — a chart's labels, gathered
so a reader does not pair them by position. The drawing is recognised from
its fills: several touching shapes that are not row banding and not a
table's shading. A stack of strips is not a drawing either. A section's
header panel, its accent bar and the identification box beneath it are three
touching shapes, and the text inside them is headings and fields; when half
of a cluster's shapes are strips spanning it, the cluster is boxes around
text and the text stays prose. A plot's background rectangle spans its
cluster too, but is as tall as it is wide, and the plot stays a figure.

A drawing sits inside the page's margins. Shapes that run from the page's
edge along nine-tenths of it are a band of the page's design: a sidebar
down one side, a banner across the top, a footer strip. The side-heads and
product names set on them are headings and text, not labels.

A drawing's labels are the short blocks around it. Text set smaller than
the page's prose (tick labels, a legend, a source note) is gathered from
one label to the next, as a chart's labels chain out from its axis. Text at
the size of the prose is gathered only when it is near the drawing itself:
a logo beside a column of headings and bullets does not take the column.

Numbered callouts on a photograph gather nothing around them. A product
sheet numbers the parts of its photo with circles drawn over the picture,
and the numbers in them are the figure's only labels: the heading set over
the photo and the key set under it are the page's text. A drawing is a
photo's callouts when photographs lie under most of it and everything it
holds is a callout's mark, a number of one or two figures or a single
letter. A chart drawn over a picture sets values and years on it, and
gathers its legend and axis labels as any chart does.

## Time

A recording places its elements in time rather than on a page. `TimeSpan
{start_ms, end_ms}` is the one notion of time: speech carries it in its
`Turn` (`{speaker?, start_ms, end_ms}` in the JSON, as it always was), and
everything else a recording places carries it as `time` — a media asset's
section title, text on the screen (`on_screen: true`), a description of a
shot, a still of the video.
`Element::time_span()` reads either, and DoCO writes either as
`doc:startMs`/`doc:endMs`. A reader sets one or the other; where both are
set, the turn's is read.
`start_ms == end_ms` is an instant.

One field per notion, and not a `time` on every timed element with the
speaker left in `turn`: that would have changed every transcript's JSON for
no gain. Nor a second pair of fields on `Turn` for what is not speech: a
title card has no speaker.

## Descriptions

A `doc:Description` holds what a model wrote about a figure or a stretch of
a recording: not the document's text, but in the text projection, as its own
block at the place of what it describes, because every consumer downstream
(search chunks, chat, entity occurrences) works from the projection and its
offsets. It is told apart by its kind, its provenance (`vlm`, and a
`DescriptionReading` in `Notes::descriptions`: the model as the caller
reports it, the prompt's name and version, what was sent), and what it
describes: `describes`, the `figure` id of a `doco:Figure`, or its `time`, or
both for a still of a video. `Element::description(text, describes,
provenance)` makes one. A reader places it right after the figure it
describes, or at its time on a timeline. How each format writes it is on the
format's page; [DoCO](../formats/doco.md#a-models-description-is-told-apart-not-hidden)
gives the contract.

## Tables

`cells` is row-major `Vec<Vec<String>>`. Two extra fields carry what the
geometry measured and a consumer cannot re-derive:

- **`header_rows`** — how many leading rows are header. `None` means
  undetected (model-provided tables); treat that as 1.
- **`sub_headers`** — row indices below the header block that label the rows
  beneath them: a single full-width cell (the banner bands that split a matrix
  into sections), or a label set alone in the first column over full rows
  (`Focus-Inject` over the parameters it groups).
- **`restated_headers`** — row indices below the header block that name the
  columns afresh for the rows beneath them, until the next such row
  (`By wt | By vol` under a `LB/Gal | g/L` header). They are not data.

- **`datums`** — the same shape as `cells`: what each cell stores beneath
  the text it shows, as an XSD datatype and a lexical form
  (`{type: "xsd:decimal", value: "0.12345"}` under `12%`), or `None` where
  the source stores text. Only a source that declares types fills it, and
  of the readers only the [workbook](../inputs/office-and-web.md#xlsx) does.

Spanning cells follow the **rowspan convention**: the value sits where the
text was laid out and the other spanned positions are blank, with
`merged_down` / `merged_left` flagging the continuations. `cells` is left that
way on purpose: repeating a spanned value across the positions it covers
contradicts how a rowspan is normally encoded, and it cannot be undone by a
consumer that wanted the real structure.

A consumer that needs self-contained rows builds a `Merges` from those flags
and denormalises:

```rust
use fluree_doc_model::{denormalize, Merges};

let mut rows = element.cells.clone().unwrap_or_default();
let ncols = rows.first().map(Vec::len).unwrap_or(0);
let m = Merges {
    continues_above: element.merged_down.clone()
        .unwrap_or_else(|| vec![false; rows.len() * ncols]),
    continues_left: element.merged_left.clone()
        .unwrap_or_else(|| vec![false; rows.len() * ncols]),
    full_width_row: (0..rows.len())
        .map(|r| element.sub_headers.as_ref().is_some_and(|s| s.contains(&r)))
        .collect(),
};
denormalize(&mut rows, &m);
```

The [Markdown](../formats/markdown.md) and [DoCO](../formats/doco.md) emitters
already do this; the flags are there for consumers of
[`-f json`](../formats/json.md), which reports the grid as detected.

## What is absent

There is no `confidence` scalar and no `reading_order` index. Reading order is
the order of the list. The classification's basis is reported as
[`evidence`](provenance.md) — a name for the signal that fired — which is what
a consumer deciding whether to trust an element actually needs.
