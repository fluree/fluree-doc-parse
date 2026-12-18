# OpenDocument: .odt, .ods, .odp

```bash
fdoc convert memo.odt -f doco
fdoc convert book.ods
fdoc convert deck.odp
```

LibreOffice's formats, and the ISO standard's: a zip whose `mimetype` entry
says which kind it is (text, spreadsheet, presentation, or their templates
`.ott`, `.ots`, `.otp`), whose `content.xml` holds the body, `styles.xml` the
page header and footer and `meta.xml` the title, author and dates
(`dcterms:*` on the document node). The kind is read from the `mimetype`,
whatever the file's name, on stdin too. Like the Office formats, these
declare their structure: no geometry, nothing to escalate. Provenance and
evidence are `odt`, `ods` or `odp`.

## Text (`.odt`)

Read as a [Word file](office-and-web.md#docx) is:

- a heading's outline level is its level (`text:h`), and so is a paragraph's
  whose style, or a style it is based on, states an outline level or is a
  built-in heading (`Heading 2`): a heading LibreOffice imported from HTML is
  often such a paragraph. The built-in `Title` style is the `doco:Title`;
- list items are list items, a list in an item's a level deeper (`depth`);
  their numbers, which a
  list style computes, are not written;
- tables are tables, their declared header rows (`table-header-rows`) their
  `header_rows`, a cell spanning columns or rows making the cells it covers
  continuations (`merged_left`, `merged_down`). What DoCO copies of a merge
  (its value in each row it covers, the texts of the cells it covers joined
  first) and the labels each cell carries count against the tables' bounds
  as cells holding that text, so a span over many rows of text fails as too
  large rather than being written once a row;
- footnotes and endnotes are read after the body, each opening with its
  citation (`1`, `i`), marked `evidence` `footnote` or `endnote`; comments
  last, each opening with its author, `evidence` `comment` (`fdoc convert`
  keeps them only with `--comments`, as a DOCX's); the page header
  and footer of the master pages once each, before and after, as `header`
  and `footer`;
- a text box is read where it is anchored: one anchored to a paragraph or
  to a character in it right after that paragraph, one anchored to the
  page where it stands in the body;
- `text:s` is a space, a line break a line, a tab a space; the paragraphs
  and list items of a table cell are its text, one after the other.

Not read: drawings (shapes), a text box inside a table cell (its pictures
are figures all the same), tracked changes as such (the text as it stands
is read), indexes' own generated entries beyond their text. Pictures are
figures ([below](#pictures)).

## Spreadsheets (`.ods`)

Read as a [workbook](office-and-web.md#xlsx) is, by the same layout: each
sheet a page opened by its name, its blocks of cells tables, a bold first
row or the sheet's header rows a header, spans as merges. A cell's text is
what it shows (its `text:p`, `12.5%`), and what it stores rides beside it
typed (`xsd:decimal` 0.125, `xsd:date`, `xsd:time`, `xsd:boolean`).

A sheet writes its trailing empty rows and columns as one row repeated to
the end of the grid (`number-rows-repeated="1048573"`). Repeats are
counted, not copied, while they hold nothing; a repeated cell that holds
something is a cell each time it repeats, its text copied each time, and a
workbook of more than about four million such cells, or whose cells and
copies of text pass the document's budget
([limits on what one document may make](../reference/limits.md)), fails as
too large. A cell spanning rows and columns is
a merge, laid out as far as the sheet's cells reach. So a few hundred bytes
cannot ask for the sixteen billion cells a repeated row of repeated cells
describes, nor for the copies of one long cell repeated across them. Rows
past 1,048,576 and columns past 16,384 are not read.
Frozen panes (in `settings.xml`) are not read. A picture is a figure
([below](#pictures)) placed by the cell it is anchored to, as an XLSX
sheet's is: after what starts above it or on its row to its left; one
anchored to the sheet rather than a cell (`table:shapes`, grouped or not)
comes last on it.

## Presentations (`.odp`)

Read as a [deck](office-and-web.md#pptx) is: each slide a page, its title
frame (`presentation:class="title"`) a level-1 heading, an outline frame's
paragraphs list items, other frames' and shapes' text paragraphs, tables
tables, in the slide's order, and its pictures figures ([below](#pictures))
where the slide places them. Speaker notes, and a chart's data, are not
read.

## Pictures

**Output change:** a picture is a `doco:Figure`, in all three kinds, where
it is read: after the paragraph it is anchored to (as a text box is), after
the table whose cell holds it, where the body or the slide places a frame
anchored to the page, or on a sheet by its cell. Before, pictures were left
out. Its text is its description (`svg:desc`), else its title
(`svg:title`), on one line, as a [DOCX picture](office-and-web.md#docx)'s
alternative text is; its id is `figure-<page>-<n>`, `n` counted through the
document from 1. Its image is read by the rules a DOCX picture's is: OCR
(mode `ocr`, `--ocr-words` `<stem>_m<n>.json`), a reading supplied
(`--tier-results`), or the configured model, the text placed after the
figure; `fdoc dev render-routed` writes `<stem>_m<n>.png`; one nothing read
is listed in [`doc:unreadImages`](../formats/doco.md#images-nothing-read),
and counted in the note on stderr. A document with pictures does not
convert as it did, in mode `deterministic` either: each is a figure in
every format, the elements after it numbered one further.

- A picture is a frame (`draw:frame`) holding an image (`draw:image`), or an
  object's replacement image (a chart's or an embedded document's, under
  `ObjectReplacements/`, often a StarView metafile no reader decodes: listed
  as `UnsupportedFormat`). A frame giving the image in several formats is
  one figure, its first image that is not SVG listed; a frame holding a
  table or a text box is read as that, and the image after it, a preview,
  is no figure.
- An image linked rather than held (`xlink:href` naming a file outside the
  package, `../photo.jpg`, a URL) is a figure whose image is not in the file
  (`Missing`): nothing outside the package is read. A part name is matched
  ignoring case where it does not match exactly.
- A picture in a text box whose text is not read (in a table's cell, in a
  sheet's cell or among its shapes, in a group of a sheet's shapes) is a
  figure where the frame holding the text box is placed. A picture in a
  footnote or an endnote is a figure with its note.
- An image several frames show is read once, by the first figure's name,
  its text after each of them.
- Not figures: a picture in the page header or footer (a logo), in a
  comment, on a master page or in a slide's notes, a shape's or a page's
  fill, and an image the frame holds as `office:binary-data` (a flat
  `.fodt`'s).

## Bounds

Each part is read within what is left of the document's budget
([limits on what one document may make](../reference/limits.md)), checked
as it inflates, at two bytes a byte, with no smaller bound of its own: a
LibreOffice spreadsheet of 50,000 rows by 12 columns holds 77 MB of
content. Its XML is at most four million nodes nested 256 deep, and its
tree is spent from the budget as it is built, each node before it is
copied out of the part: two cell slots a node, two an attribute, one for
each 128 bytes of its XML, since four bytes of XML (`<a/>`) make a node of
about 140 bytes and 9 MB of `<a b=""/>` a tree of 376 MB. What a document
makes of it is spent from the document's budget too before it is made,
and a paragraph or a cell whose text the budget has no room left for is
refused before its text is copied out of the tree: each paragraph and its
text; each table cell, a repeated cell each time it is copied, once, its
text too, a cell that holds text at what the output makes of it (a node of
its own in DoCO, a cell of its row in the others), and a short row's
padding to the table's width; a table's text; and the copies DoCO writes of
a table's cells (a merged value in each cell it covers, each cell's labels):
a cell of a few kilobytes repeated a thousand times asks for gigabytes. A
document past it fails as too large. Each figure,
and the name of its image, is spent as a paragraph and an image a figure
names are. In a library, `fluree_doc_odf::parse_with_info` returns the
elements, the declared info and the kind; `Format::sniff` tells the kind
from the bytes; `parse_package_within` reads an opened package within a
budget, with the pictures its frames place (`Odf::media`), and `read_media`
reads one's bytes.
