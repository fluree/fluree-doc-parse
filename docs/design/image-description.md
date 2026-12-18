# Describing pictures

A picture that holds no text gives a reader of the output nothing: a
photograph, a chart, a diagram reads as an empty figure. On request (`fdoc
convert --describe-images`, or `fluree_doc_image::describe` in a library),
such a picture is sent to a model, which answers with a short paragraph of
what it shows; the paragraph becomes a `doc:Description` element placed
right after its figure, in the text and in every format. See
[The element model](../concepts/element-model.md) for the element and
[DoCO](../formats/doco.md#description-readings) for the readings that say
what was sent.

The library makes no call. It decides what is sent and how, supplies the
prompt, and settles the answers; the caller sends the requests however it
reaches its model (the CLI with its configured Gemini reader, through the
same `Describer` trait a library caller can implement).

## Where pictures come from

| Source | Request | Named |
|--------|---------|-------|
| A bare image (`fdoc convert photo.jpg`) | the file, decoded and shrunk | `p0_full` |
| A picture a DOCX, an XLSX, a PowerPoint 97-2003 deck or an e-mail places | each distinct part, decoded and shrunk | `m<n>`, as its OCR crop |
| A figure, or an image with no figure, on a PDF page | cut from the page's render at the crop scale a model reads, then shrunk | `p<page>_d<n>` |

An image of a PDF that a figure mostly holds (half its area or more) is
described as that figure; one no figure holds gains a figure of its own,
inserted in reading order on its page, if its description is kept. PPTX,
OpenDocument, EPUB and XPS documents do not list their pictures as media,
so none of theirs is described.

## What is sent

All three must hold:

- **Not too small.** Under the floor a model is sent a document's picture,
  48 pixels on the short side or 400 on the long one
  (`fluree_doc_model::under_model_floor`, as for OCR by a model), a picture is
  an icon, a rule, a bullet or a signature's logo. For an encoded picture
  the floor is read from its header, before anything is decoded, so a
  1 × 10,000 strip costs no decode.
- **Not text.** A picture holding lines of text (a scan, a screenshot of
  text, a photographed form) is OCR's, or the escalation's, and a
  description of it would be a worse transcription. A PDF page the router
  takes for a scan is not described at all, nor a page-sized image, nor an
  image the probe already took for text.
- **Each image once, within an allowance.** A picture drawn several times
  (a logo on every page, the same part placed twice) is sent once, and its
  description placed after each figure that draws it. One document sends at
  most **64 images** and **32 MiB** of them; past either, the rest are not
  sent, and counted in one note.

### The text rule, measured

The pixel probe has two rules for text: *ink on paper* (two tones, many
transitions along the rows) and *lines of text* (framed lines of narrow
runs). Run on public photographs at full size, it took all three for text:

| Image | ink on paper | lines of text, full size | lines of text, ≤ 1536 px |
|-------|:---:|:---:|:---:|
| A cat, 1920 × 1918 | no | yes | no |
| The Eiffel tower, 2900 × 5367 | no | yes | no |
| The Earth from Apollo 17, 3000 × 3002 | yes | no | no |
| A generated bar chart | yes | no | no |
| A generated page of text | yes | yes | yes |

Ink on paper is true of anything on a flat background, a planet on black
or a chart on white, and the texture of fur or ironwork reads as lines of
narrow runs at full resolution. So for a description, text is *lines of
text* alone, judged on the image as it would be sent, shrunk to 768
pixels. A raster chart whose labels are legible lines at that size is taken
for text and not described; a chart drawn as vectors in a PDF is cut from
the render and sent whatever its labels (a drawing is not probed).

## How it is sent

The image is shrunk so its longer side is at most **768 pixels** (the
aspect ratio kept, never enlarged) and encoded as a JPEG at quality 85 or a
PNG, whichever is smaller; an image with transparency is sent as a PNG.

### The cap, measured

No model call could be made where this was measured (no credentials), so
the token counts below are the providers' documented rule, not
`usageMetadata`. Gemini 2.x bills an image whose sides both fit in 384
pixels as 258 tokens, and a larger one as 258 per 768 × 768 tile. Gemini 3
(the CLI's default model) bills an image at most 1,120 tokens at its default
media resolution, whatever its size. Bytes are measured with
`cargo run -p fluree-doc-image --example describe_cost`:

| Image | Cap | Sent | JPEG bytes | PNG bytes | Gemini 2.x tokens |
|-------|----:|------|-----------:|----------:|------------------:|
| Photograph (generated), 2400 × 1600 | 768 | 768 × 512 | 56,288 | 763,007 | 258 |
| | 1024 | 1024 × 683 | 137,948 | 1,516,289 | 516 |
| | 1536 | 1536 × 1024 | 598,152 | 4,021,969 | 1,032 |
| Bar chart (generated) | 768 | | 16,608 | **7,163** | 258 |
| | 1024 | | 39,780 | **12,088** | 516 |
| | 1536 | | 55,278 | **25,416** | 1,032 |
| Earth, 3000 × 3002 | 768 | 767 × 768 | 147,816 | 1,136,385 | 258 |
| | 1024 | | 246,158 | 1,960,270 | 1,032 |
| | 1536 | | 513,787 | 4,121,256 | 1,032 |
| Eiffel tower, 2900 × 5367 | 768 | 415 × 768 | 59,078 | 463,029 | 258 |
| | 1024 | 553 × 1024 | 103,132 | | 516 |
| | 1536 | 830 × 1536 | 228,564 | | 1,032 |
| Cat, 1920 × 1918 | 768 | | 97,926 | 780,469 | 258 |
| | 1024 | | 159,545 | | 1,032 |
| | 1536 | | 304,020 | | 1,032 |

At 768 every shape is one tile; 1024 is two to four, 1536 four. Under
Gemini 3 the cap does not change the token cost; it bounds the bytes sent
(a JPEG photograph at 768 is a quarter of one at 1536) and the time to
upload them. A short paragraph needs no more pixels: what a larger image
would make legible is the labels the description is told not to
transcribe. A photograph's PNG is ten times its JPEG; a chart's or a
diagram's flat colours make the PNG half the JPEG, and sharper, which is
why the smaller of the two is sent.

## The prompt

`describe-image-v1` (`fluree_doc_image::describe::prompt`), recorded in each
reading; a change to its words is a new version:

> Describe this image, taken from a document, for a reader who cannot see
> it. Answer with one short paragraph of plain text, three sentences at
> most: no Markdown, no heading, no list. Start with what kind of image it
> is (a photograph, a chart, a diagram, a map, a logo, an illustration, a
> screenshot) and say what it shows. Be factual: describe only what can be
> seen. Do not guess at names, places, dates or purposes the image does not
> make plain. For a chart or a graph, say what type it is, what it compares
> and its overall trend or most notable difference. Do not list its labels,
> its values or its legend. Do not transcribe the text the image shows;
> name a title or a brand only where it says what the image is. Write in
> this language: *L*. If the image shows nothing to describe (it is blank,
> or nothing but text), answer exactly NONE.

The language is the one the caller gives (`--describe-language`); without
one, the model is asked for the language of the text the image shows, or
English. The document's own language is not detected.

## What of the answer is kept

Whitespace is collapsed to single spaces and control characters removed.
An answer is dropped, with a warning and a reading that says why, when it
is:

- `empty`: nothing, or `NONE`;
- `refused`: it opens as a refusal does (`I can't`, `I'm sorry`, …);
- `invalid`: longer than 1,500 characters, a transcription or a ramble,
  dropped rather than cut;
- `failed`: the call failed, or the reader could not be opened.

A dropped answer makes no element: a figure nobody described and one whose
description failed are told apart by the reading alone.

## Hostile pictures

| Picture | What happens |
|---------|--------------|
| A header declaring 60,000 × 60,000 | refused before decoding, by the image decoder's bounds |
| A 1 × 10,000 strip | under the floor, from its header; not decoded |
| A JPEG cut short | refused: the image ends before its pixels do |
| An animated GIF, an EMF, a WebP placed in a document | not decoded; left out quietly, as a format a model is not sent |
| A CMYK JPEG | decoded to RGB and sent as any other |
| A 20,000 × 2,000 panorama | shrunk to 768 × 77 and sent |
| A PDF of 50 pages of 10 photographs | 64 sent, the 436 others counted in one note, none of them cut from a render |
