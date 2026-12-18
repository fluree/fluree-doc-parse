# Markdown

```bash
fdoc convert report.pdf              # -f md is the default
fdoc convert report.pdf -f md -o report.md
```

GitHub-flavored Markdown. The default because it is the projection you can
read without tooling, and the one an LLM consumes best.

## What it emits

| element | Markdown |
|---|---|
| `doco:Title` | `#` |
| `doco:Subtitle` | a plain line under the title |
| `doco:SectionTitle` | `#` … `######`, from `level` |
| `doco:Paragraph` | a paragraph, blank-line separated |
| a [transcript](../inputs/transcripts.md) turn | `**Ada Park** (04:32): words`, the speaker in bold and the turn's start time |
| an [email](../inputs/email.md) message's header | one header line to a line, with `---` above each quoted message |
| `doco:List` / `ListItem` | `- ` items; a nested list is indented to where its parent item's text starts |
| `doco:Table` | a pipe table with a header separator row |
| `doco:Figure` | a paragraph (an [anchor](../integration/anchors.md) token, where enabled) |
| `doc:Description` | a quote under a label: `> *Description:* words`, or `> *Description (01:05–01:12):* words` for a stretch of a recording; nothing for one with no words |
| text a recording shows on the screen | `(01:05, on screen) words`, its start time |
| a paragraph or a figure's text a recording places in time, but a turn | `(01:05) words` |
| a deck's `doc:SpeakerNotes` | after the slides under `# Speaker notes`, each slide's under `## Slide 4: <its title>` |

```markdown
# 1 Features

• Wide supply range of 3V to 36V (B, BA versions) • Quiescent current: 300μA/ch

|PART NUMBER (1)|PACKAGE|PACKAGE SIZE (2)|
|---|---|---|
|LM358B, LM358BA, LM2904B|D (SOIC,8)|4.9mm × 6mm|
```

## Descriptions are labelled

A [description](doco.md#a-models-description-is-told-apart-not-hidden) is a
model's words about a figure or a shot, not the document's. Markdown is read
by people, so it is set apart as a quote, under a label saying what it is:

```markdown
Sales

40%

> *Description:* A bar chart of sales by region, rising.
```

The label is Markdown's alone: the [text projection](text.md) and the graph
carry the description's words without it. Its text is escaped as a block's
is, so a description that opens `#` or `- ` stays a sentence, and each of its
lines stays inside the quote.

## Links

A link is content, and a PDF keeps it where no glyph pass will find it: a
rectangle beside the content stream with an address behind it. Those
annotations are read, matched to the words they cover, and emitted inline.

```markdown
See [the filing](https://www.sec.gov/…) for detail.
```

Three forms come out of it:

| the page | the Markdown |
|---|---|
| linked text | `[the filing](https://…)` |
| text that *is* its own address | `<https://example.org/a>` |
| a jump to elsewhere in the document | `[Chapter 4](#page=12)` |

An address is written as an autolink, `<…>`, only when it has a scheme
(`https:`, `mailto:` and so on), because that is all Markdown will link. An
address printed as `www.example.org` and linked to the same text stays
`[www.example.org](www.example.org)`. Punctuation the link took in after
the address, usually the sentence's full stop, is written after the autolink:
`<https://example.org/a>.`

`#page=N` is 1-based, the fragment convention PDF viewers already use, and it
is the only form Markdown has for "elsewhere in this document". A jump that
lands on the page it starts from is not emitted: it takes a reader nowhere.

### Links as plain text

```bash
fdoc convert report.pdf --md-links text
```

`--md-links text` writes each anchor's words and leaves the address out:
`See the filing for detail.` Use it where the reader wants the prose and not
the addresses, such as an embedding model or a diff against a transcription.
The links are still in [`json`](json.md), [`doco`](doco.md) and
[`xhtml`](xhtml.md); only the Markdown changes. The default, `inline`, is the
markup above.

A link whose anchor sits on a picture rather than on text has no words to mark
up, so it appears in [`json`](json.md) and [`doco`](doco.md) and not here.
Anchors inside table cells are the same — a pipe table has no room for one.

Markdown and HTML sources carry their own links through unchanged, so
`fdoc convert notes.md` round-trips them. DOCX, PPTX and XLSX do not yet.

**Benchmarks are scored with `--md-links text`.** Ground truth transcribed
from a visible page has no link markup, so under the default every address we
recover would count as an insertion error. `--md-links text` writes what such
a reference holds. The default keeps the links anyway, because a link is
content. See [where our output differs from the
reference](../benchmarks/where-we-differ.md).

## Text that looks like a link

Some text a document prints is Markdown link syntax by accident.
Mathematics such as `Γ[w](t)` reads as a link to `t` whose text is `w`, and a
renderer shows only the `w`. A paragraph that opens `[1]: Smith, 2019` reads
as a link definition, and a renderer shows nothing at all. Both are escaped
with one backslash, `Γ[w\](t)` and `\[1]: Smith, 2019`, and render as the
page printed them. No other bracket is escaped, since no other pairing makes
a link without a definition, and this output contains none.

## Pages nothing read

A page carrying content the output does not hold gets a comment:

```html
<!-- fluree-doc-parse: page 1 carries content no reader transcribed
     (Scanned). This output is missing it. -->
```

A raster region of a page otherwise read — a screenshot pasted into prose —
that nothing read is said on stderr, with its page and its box, in PDF
units, top-left origin. It may hold content or not: a pixel probe can take a
photograph for text, and nothing tells the two apart until a reader has read
it. So it is said beside the output, not in it. `--unread-regions` writes it
into the comment as well:

```html
<!-- fluree-doc-parse: 1 raster region may hold content no reader
     transcribed: page 3 at 56,582,556,732. -->
```

A plain run decodes no image, so it cannot tell a screenshot from a
photograph: the images it did not examine are listed in
[`doc:unreadRegions`](doco.md#regions-nothing-read) as `Unprobed` under
`--unread-regions`, and get no comment here nor a warning.

One comment says both when there are both. A comment rather than text, so
extracting text from this file does not read a sentence this library wrote
as though the document had said it. The machine-readable forms are
[`doc:unreadPages`](doco.md#pages-nothing-read) and
[`doc:unreadRegions`](doco.md#regions-nothing-read) (with
`--unread-regions`). Escalating the page or the region, or reading it by
OCR, clears it.

## What it loses

Everything geometric. No pages, no bounding boxes, no
[evidence](../concepts/provenance.md), no char offsets. Markdown has nowhere
to put them, and encoding them in comments would produce a file that is
neither good Markdown nor a good data format.

If you need any of that, use [`json`](json.md) or [`doco`](doco.md) — and note
that [`text`](text.md), not this, is the string
[`doco` offsets](../concepts/text-projection.md) index into. Markdown's
`#` markers and pipe characters shift every offset.

## Tables carry the grid as detected

A Markdown pipe table cannot express a rowspan, and rather than fake one by
repeating a spanned value into every row it covers, the rows are exactly what
[`json`](json.md) reports in `cells`: the value sits where the text was laid
out, and the positions it spans are empty. A reference encodes a rowspan as
one cell, not N copies.

If you want rows that stand on their own, use [`doco`](doco.md), whose
`doc:TableCell` nodes carry the merged value resolved together with their row
and column headers. If you want the spans themselves, use
[`xhtml`](xhtml.md), which emits real `rowspan` and `colspan`.

A table with no header has an empty header row. A pipe table must open with a
header row, so a table measured to have none is written under an empty one,
and every row of it is a body row:

```markdown
| | |
|---|---|
|Speed|60|
|Load|40|
```

Read back, a header row with nothing in it means the table has no header. A
table whose header is unknown (`header_rows` absent in [`json`](json.md)) is
written with its first row as the header, as before.

A table that runs onto the next page is printed as one table: the rows of
each part after the first follow on with no blank line and no second
separator, and a header the document repeats on the new page is left out.

A `|` inside a cell is escaped as `\|`, a `\` as `\\`, and a newline becomes a
space, so a row always has the column count its header promises. The backslash
has to be escaped as well as the pipe: without it a cell whose text *ends* in
one turns the following delimiter into `\|` and swallows it.

That means a lookbehind is not enough to parse this — `(?<!\\)\|` refuses to
split after a cell ending in an escaped backslash, because the character before
the delimiter really is a `\`. Scan instead, treating `\` as consuming the
character after it:

```python
def cells(row):                       # row includes its leading and trailing |
    out, cur, esc = [], [], False
    for ch in row.strip()[1:-1]:
        if esc:   cur.append(ch); esc = False
        elif ch == "\\": esc = True
        elif ch == "|": out.append("".join(cur)); cur = []
        else: cur.append(ch)
    out.append("".join(cur))
    return out
```

Page
[furniture](../design/furniture.md) is stripped **before** table assembly
rather than after, which keeps headers and footers out of the grid entirely.

## Known roughness

A bullet run together with its first word — no space after the glyph — stays
inline. So does a line opening with a dash: an en dash is as likely to be a
range, a dialogue dash or a torn compound as a list marker, and stripping it
would delete a character that belonged to the text.

A bullet the producer set *inside* the text run, which the marker pass cannot
pull out because it was never separate, is now recognised: the item becomes a
list item and the glyph is dropped.
