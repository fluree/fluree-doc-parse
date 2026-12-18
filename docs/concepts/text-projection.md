# The text projection and char offsets

A contract between two outputs: `-f text` produces a string, and `-f doco`
produces a graph whose elements carry character intervals into **exactly that
string**.

```bash
fdoc convert report.pdf -f text > report.txt
fdoc convert report.pdf -f doco > report.jsonld
```

```jsonc
{ "@id": "urn:fluree-doc-parse:report-661511bb2b30-element-2",
  "@type": "doco:Paragraph",
  "nif:beginIndex": 0,
  "nif:endIndex": 5,
  "nif:isString": "小田切 亘" }
```

`report.txt[0..5]` is that paragraph. Offsets are in **characters**, not
bytes — which matters the moment a document is not ASCII.

## Why this exists

Named-entity recognition runs over text. Highlighting a mention runs over
pixels. The offset contract is the bridge: find a mention at `[start, end)` in
the text, look up the element whose interval contains it, and you have its
page and bounding box.

```
NER finds "Fluree PBC" at chars 4210..4220
  → element whose [beginIndex, endIndex) contains 4210
  → that element's doc:pageIndex and doc:bbox
  → a rectangle to draw
```

Because the text and the coordinates come from the same parse, they agree by
construction. That is the decisive advantage over pairing an extractor with a
separate PDF viewer, which requires reconciling two coordinate systems.

## The projection

`to_text` emits each text-bearing element's trimmed text in reading order,
separated by blank lines. A deck's speaker notes come after its last slide,
in slide order, so adding them moves no other text. In
[DoCO](../formats/doco.md#a-slides-speaker-notes-are-in-the-slide) the slide
contains its notes, so a walk of the graph meets the notes' offsets out of
text order. That is the one exception. Nothing else — no headers, no page markers, no
decoration. It is a projection *of the elements*, so anything the layout pass
dropped (page [furniture](../design/furniture.md) on the pages it repeats on,
watermarks) is absent from both outputs consistently.

A [description](../formats/doco.md#a-models-description-is-told-apart-not-hidden)
a model wrote, where a caller asked for one, is text-bearing like any element:
its own block at its place, with no marker before it, told apart by its
`doc:Description` node's offsets rather than by anything in the string.

In Rust, `fluree_doc_model::doco::projection(&elements)` is the walk itself:
each element that contributes text, with that text and its `begin..end` in
the projection. `to_text`, the graph's offsets and the PDF span resolver all
take it, so code mapping an offset back to its element should too, rather
than re-counting separators.

## Normalization

Element text keeps the characters the document prints, the same in every
input format: `µm`, `½`, `™`, `（２）`, `m³/h` and `H₂O` stay as they are. A
PDF's text is put in NFC, so an accent drawn after its letter composes with
it. Folding them further (NFKC) would change the text printed: `2½` would
read `21⁄2`, a different number, and `Example™` would read `ExampleTM`.

A PDF draws some characters as glyph forms that no other format carries, and
those are read as the letters they stand for. This is not cosmetic: PDFs emit
ligatures as single codepoints, and searching unread output for `profile`
finds one occurrence in six:

```
raw  : reﬂect ﬁnd reﬁne proﬁle ofﬁcer signiﬁcant
text : reflect find refine profile officer significant
```

The same holds for the other presentation forms (Hebrew ligatures, Arabic
contextual forms, vertical CJK punctuation) and for a Kangxi radical a font
names for the ideograph it looks like.

Degree signs set with a look-alike are read as degrees. A PDF may set `25 ºC`
with the masculine ordinal, or `25˚C` with the spacing ring. A look-alike
before a temperature's unit, or a ring after a number, reads as `°`, one
character for one, so offsets are unaffected.

Reading a ligature changes string length, so raw glyph offsets and text
offsets are not the same coordinate. The engine keeps a bijective map between
them; the offsets in `doco` are in **normalized** space, matching the text
`-f text` gives you.

## The one seam

`fdoc dev find` reports offsets in **raw glyph space** — no synthetic spaces,
because glyphs are what carry bounding boxes. Element text has spaces inserted
where the layout pass measured word gaps. A consumer mapping *element-text*
offsets down to glyphs must account for that insertion.

This matters only if you are resolving offsets to rectangles yourself. If you
consume `overlay::rects_for_glyph_range` or the
[entity-overlay](../integration/entity-overlay.md) path, it is handled.

## Stability

Offsets are stable for a given input and engine version. They are **not**
stable across versions: a layout improvement that merges two paragraphs
differently shifts every offset after it. Store the text alongside the
offsets, or re-derive both together.
