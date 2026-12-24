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
| A picture a DOCX, an XLSX, a PowerPoint deck (PPTX or 97-2003), an OpenDocument file, an EPUB or an e-mail places, or an XPS page draws as a figure | each distinct part, decoded and shrunk | `m<n>`, as its OCR crop |
| A figure, or an image with no figure, on a PDF page | cut from the page's render at the crop scale a model reads, then shrunk | `p<page>_d<n>` |

An image of a PDF that a figure mostly holds (half its area or more) is
described as that figure; one no figure holds gains a figure of its own,
inserted in reading order on its page, if its description is kept. A
reading dropped for such an image names the image (`image p0_d0`) and its
page, not the figure it would have had.

The pictures of every format in the second row go through one path, the
loop that reads them by OCR or a model: each is listed with its figure by
the format's reader, sent once however many figures draw it, decided the
same way, and described after each of its figures, after any text read in
it. A picture outside the package (a linked file, a URL) is never read, so
it is not described.

An XPS page is laid out by the PDF pipeline, and only the pictures no crop
of the page is cut from are figures. The others are not described: a page
that is a picture, and a raster region of a page of text. The reader does
not decode a page's pictures, so the router takes each for one that may
hold text, and a large photograph on a page of text can be such a region:
it is left to OCR or the escalation.

## What is sent

All three must hold:

- **Not too small.** Under the floor a model is sent a document's picture,
  48 pixels on the short side or 400 on the long one
  (`fluree_doc_model::under_model_floor`, as for OCR by a model), a picture is
  an icon, a rule, a bullet or a signature's logo. Nor is a picture whose
  short side would be under 48 pixels once shrunk to be sent (a 3,000 × 150
  ribbon, sent 768 × 38). For an encoded picture both are read from its
  header, before anything is decoded, so a 1 × 10,000 strip costs no decode.
- **Not text.** A picture that *is* text (a page, a letter, a screenshot of
  a page, a form) is OCR's, or the escalation's, and a description of it
  would be a worse transcription. A chart, a diagram, a map or a photograph
  with some text in it (a title, axis labels, a legend, a sign) is
  described, and where OCR is asked for it reads that text as before: the
  OCR reading and the description stand side by side, the description after
  it. Where OCR reads the picture this is decided after OCR, by its reading;
  where none does, by the lines the pixel probe measures
  ([The description decision](#the-description-decision)). A PDF page the
  router takes for a scan is not described at all, nor a page-sized image.
- **Each image once, within an allowance.** A picture drawn several times
  (a logo on every page, the same part placed twice) is sent once, and its
  description placed after each figure that draws it. One document sends at
  most **64 images** and **32 MiB** of them; past either, the rest are not
  sent, and counted in one note.

### The description decision

Whether a picture is described is a decision of its own,
`fluree_doc_image::describe::DescribeVerdict`: `Describe`, or `TextForOcr`
with what showed it to be text (`TextEvidence::OcrReading`, the words OCR
read and the share of the picture they cover; `TextEvidence::LineProbe`,
the shares the probe measured). It is made only under `--describe-images`
and it reclassifies nothing: whether OCR reads a picture, what it reads,
where its words go, and the pixel probe's own rule
(`fluree_doc_vision::texty::lines_of_text`) are as they are without it. A
picture is prepared to be sent first (`describe::sendable`, the floor, the
shrinking, the lines probe at the size sent, the encoding), and decided
once what OCR read is known (`Prepared::decide`):

- **Where OCR read it** (`--mode ocr`, `--ocr-words`), its reading is
  weighed first (`describe::ocr_verdict`, on `describe::OcrEvidence`: the
  words taken, their mean and lowest confidence, and the share of the
  picture under the boxes of the characters taken). It is text when the
  reading holds at least **10 words** at a mean confidence of at least
  **0.95** over at least **0.25** of the picture. If not, the lines probe
  is heard (below): three of the eight pictures of text measured are text
  to it and not to their reading.
- **Where no OCR read it** (no engine, a mode without OCR, a PDF picture
  the router sends no reader), the lines probe alone decides
  (`describe::probe_verdict`).
- A PDF drawing whose text the layer holds is neither probed nor weighed,
  and is described.

For a PDF's picture, the reading weighed is that of the routed regions
lying mostly in the crop, or holding it (`OcrEvidence::of_region`), each
region's words found by its index among the page's routed regions and
counted in the share of its characters that lie in the crop: a figure cut
from part of a larger picture is not given the words of the rest. The
confidence is the reading's, which a page read whole gives for all its
regions. For a bare image or a placed picture, the reading of the whole
picture (`OcrEvidence::of_picture`).

### The lines probe, measured

The pixel probe OCR uses takes a picture for text by either of two rules,
*ink on paper* (two tones, many transitions along the rows) and *lines of
text* (framed lines of narrow runs). Neither tells a picture of text from a
picture with text in it: ink on paper is true of anything on a flat ground,
a planet on black or a chart on white, and a chart's title and axis labels
are lines of text. So a description asks what share of the picture its
lines of text make (`fluree_doc_vision::texty::measure_lines`), measured on the
picture as it is sent, shrunk to 768 pixels (at full size, the texture of
fur or ironwork reads as lines):

- **ink in lines**: the share of the picture's ink (its pixels off the
  ground) that lies inside a line. A page is nearly all lines; a chart's
  bars, curves and slices, a diagram's shapes, a photograph's subject are
  ink outside any line.
- **cover**: the share of the picture's area inside a line.

To the probe, a picture is text (`fluree_doc_image::describe::probe_verdict`) when it holds
lines of text and they hold at least **half its ink**, or cover at least
**0.15** of it with at least **a quarter** of its ink (a screen or a form,
whose rules, boxes and bars hold the rest). Measured with
`cargo run -p fluree-doc-image --example describe_probe` on 21 public images
(Wikimedia Commons: photographs, charts, diagrams, a map, scanned historical
documents, a typed letter, a page laid out in columns) and 14 generated ones
(charts with labels of 14 to 24 pixels, slanted or not, a pie with a legend,
a line chart, a flowchart, pages of text at 150 and 300 dpi, a sparse memo,
a form, a mail client's screen, a letter and a slide photographed on a
desk). *OCR's probe* is the probe OCR uses, at full size; *before* is the
rule this replaced, lines of text alone at 768 pixels:

| Image | Lines | Cover | Ink in lines | OCR's probe | Before | Described |
|-------|------:|------:|-------------:|:-----------:|:------:|:---------:|
| Photograph: a cat, 1920 × 1918 | 0 | 0 | 0 | text | yes | yes |
| Photograph: the Earth, 3000 × 3002 | 0 | 0 | 0 | text | yes | yes |
| Photograph: the Eiffel tower, 2900 × 5367 | 0 | 0 | 0 | text | yes | yes |
| Photograph: a street of shop signs | 0 | 0 | 0 | text | yes | yes |
| Photograph: an open printed book | 0 | 0 | 0 | – | yes | yes |
| Pie chart, labels around it | 0 | 0 | 0 | – | yes | yes |
| Pie chart, title and legend | 2 | 0.077 | 0.07 | text | **no** | yes |
| Line chart, title, legend, grid | 3 | 0.106 | 0.18 | text | **no** | yes |
| Bar chart, 1851–2020 on black | 1 | 0.019 | 0.03 | text | yes | yes |
| Bar chart, axis titles, slanted year labels | 3 | 0.100 | 0.08 | text | **no** | yes |
| Flowchart, labels in its boxes | 1 | 0.021 | 0.00 | text | yes | yes |
| Layer diagram, labels in its boxes | 0 | 0 | 0 | text | yes | yes |
| Map, blank | 0 | 0 | 0 | text | yes | yes |
| Generated bar charts, labels 14 to 24 px, 4 of them | 2–4 | 0.031–0.107 | 0.02–0.05 | text | **no** | yes |
| Generated line chart, 4 series | 2 | 0.027 | 0.13 | text | **no** | yes |
| Generated pie, legend | 1 | 0.030 | 0.01 | text | yes | yes |
| Generated flowchart | 5 | 0.050 | 0.24 | text | **no** | yes |
| Generated slide, photographed | 0 | 0 | 0 | text | yes | yes |
| Typed letter, two pages, 1500 × 881 | 29 | 0.405 | 0.96 | text | no | **no** |
| Generated page, 11 pt at 150 dpi | 38 | 0.430 | 0.99 | text | no | **no** |
| Generated page, two columns at 300 dpi | 39 | 0.566 | 0.91 | text | no | **no** |
| Generated memo, six lines | 6 | 0.070 | 0.89 | text | no | **no** |
| Generated form | 15 | 0.168 | 0.31 | text | no | **no** |
| Generated mail client's screen | 20 | 0.289 | 0.41 | text | no | **no** |
| Scans of four handwritten or engraved historical documents | 0 | 0 | 0 | text | yes | yes |
| A page laid out in columns, small text on colour | 0 | 0 | 0 | text | yes | yes |
| Generated letter, photographed askew | 0 | 0 | 0 | text | yes | yes |

Two more were not sent by their size: a 320 × 320 column chart, under the
floor, and a 1920 × 110 strip of bars, 768 × 44 once shrunk.

Every chart, diagram and photograph is described (the rule before turned
away nine of the sixteen charts and diagrams in the table); every page, letter, memo,
form and screen whose lines the probe finds is not. The charts and diagrams
have at most 0.24 of their ink in lines (a flowchart's labels in its boxes)
and cover at most 0.107 (slanted year labels); the pages, at least 0.89,
the screen and the form 0.41 and 0.31 over 0.289 and 0.168. The rule leans
to describing: a picture of text the probe finds no lines in (handwriting,
engraving on parchment, small text shrunk to 768 pixels, a page
photographed askew) is described, at the cost of a call, as what it is, and
OCR reads it all the same where asked for; a chart taken for text would
lose its only reading. Where OCR runs, its reading catches two of these
(below). A PDF's image the router's probe took for text is no
longer left out on that probe: it is cut from the render and judged by
this rule, so a raster chart in a PDF is described too. At most 64 such
images are cut beyond the 64 sent, as many of them are text.

### After OCR, measured

The same 35 images, read by the built-in engine (`fdoc ocr`, PP-OCRv6
small, which boxes lines: its *words* are lines), the reading laid on each
as `fdoc convert` lays it and weighed as above
(`cargo run -p fluree-doc-image --example describe_probe -- --words=DIR`).
*Cover* is the share of the picture under the boxes of the characters OCR
took; *without OCR* is the probe's decision, the only one before;
*after OCR* is the decision where OCR runs:

| Image | Words | Mean conf. | Lowest | Cover | Without OCR | After OCR |
|-------|------:|-----------:|-------:|------:|:-----------:|:---------:|
| Photograph: a cat | 0 | – | – | 0 | described | described |
| Photograph: the Earth | 0 | – | – | 0 | described | described |
| Photograph: the Eiffel tower | 22 | 0.520 | 0.199 | 0.003 | described | described |
| Photograph: a street of shop signs | 36 | 0.746 | 0.122 | 0.031 | described | described |
| Photograph: an open printed book | 56 | 0.630 | 0.261 | 0.071 | described | described |
| Pie chart, labels around it | 4 | 1.000 | 0.999 | 0.019 | described | described |
| Pie chart, title and legend | 3 | 0.998 | 0.994 | 0.058 | described | described |
| Line chart, title, legend, grid | 17 | 0.950 | 0.702 | 0.134 | described | described |
| Bar chart, 1851–2020 on black | 3 | 0.998 | 0.994 | 0.027 | described | described |
| Bar chart, axis titles, slanted year labels | 36 | 0.991 | 0.668 | 0.068 | described | described |
| Flowchart, labels in its boxes | 12 | 0.998 | 0.984 | 0.088 | described | described |
| Layer diagram, labels in its boxes | 30 | 0.983 | 0.737 | 0.175 | described | described |
| Map, blank | 3 | 0.566 | 0.292 | 0.001 | described | described |
| Generated bar charts, 4 of them | 12–31 | 0.994–0.998 | 0.948–0.987 | 0.015–0.047 | described | described |
| Generated line chart, 4 series | 21 | 1.000 | 0.999 | 0.023 | described | described |
| Generated pie, legend | 11 | 0.670 | 0.144 | 0.474 | described | described |
| Generated flowchart | 6 | 1.000 | 1.000 | 0.014 | described | described |
| Generated slide, photographed | 19 | 0.994 | 0.966 | 0.036 | described | described |
| Manuscript: a bill of rights | 30 | 0.560 | 0.127 | 0.325 | described | described |
| Manuscript: a constitution | 60 | 0.828 | 0.336 | 0.647 | described | described |
| Engraving: a declaration, signed | 230 | 0.907 | 0.404 | 0.465 | described | described |
| Manuscript: a charter, faded | 0 | – | – | 0 | described | described |
| Typed letter, two pages | 59 | 0.985 | 0.838 | 0.321 | text | text |
| Generated page, 11 pt at 150 dpi | 38 | 0.993 | 0.985 | 0.327 | text | text |
| Generated page, two columns at 300 dpi | 82 | 0.994 | 0.978 | 0.344 | text | text |
| Generated memo, six lines | 7 | 0.995 | 0.987 | 0.027 | text | text, by the probe |
| Generated form | 45 | 0.998 | 0.978 | 0.082 | text | text, by the probe |
| Generated mail client's screen | 65 | 0.994 | 0.946 | 0.162 | text | text, by the probe |
| **A page laid out in coloured panels** | 78 | 0.997 | 0.979 | 0.363 | described | **text** |
| **Generated letter, photographed askew** | 38 | 0.992 | 0.979 | 0.294 | described | **text** |

Two pictures change, both pictures of text the probe finds no lines in: a
web page of text in coloured panels and a letter photographed askew on a
desk. Each was sent to
be described and described as a page of text; OCR reads them at 0.99 or
more over about a third of the picture, and they are now left to it.
Nothing else changes; the two pictures under the floor are not sent either
way.

What sets the thresholds:

- **Cover, 0.25.** The pages and letters OCR reads well cover 0.29 to 0.36
  of their picture; the charts and diagrams it reads well cover 0.175 at
  most (a layer diagram labelled in every box), 0.134 for a line chart
  labelled on every side. 0.25 lies between, nearer the pages, as a chart
  taken for text loses its only reading.
- **Mean confidence, 0.95.** Pages, letters, forms and screens are read at
  0.985 or more. A manuscript or an engraving is read at 0.56 to 0.91, half
  its words misread (`We lhe Jeople of Hhe United lates`), and the probe's
  rule on it stands: it is described as what it is, and OCR's reading,
  such as it is, stays in the output beside it. A photograph's grain, a
  map's names, a pie's legend are read at 0.52 to 0.75; the pie's covers
  0.474 of it.
- **Words, 10.** A floor for a sign or a logo's one word set large; every
  picture of text above has 38 or more.
- **The lowest confidence** is not weighed: it does not part pages from
  charts. One line of the typed letter is read at 0.838, where the worst
  words of the generated bar and line charts and of the flowchart are
  read at 0.948 to 1.000, so a floor on it would turn the letter away
  before those charts.
- **The probe is still heard.** A memo of six lines is 7 words over 0.027
  of its page to OCR, as a line chart is 21 words over 0.023; a form and a
  mail client's screen cover 0.082 and 0.162, as the layer diagram covers
  0.175. No rule on the reading's words, confidence and cover tells them
  apart, and the probe does: their lines hold 0.89, 0.31 and 0.41 of their
  ink, where no chart's hold more than 0.24. So where the reading does not
  show a picture to be text, the probe's rule is applied as without OCR,
  and the decision after OCR leaves to OCR everything the probe did. It
  leaves the probe's misses too: a chart whose legend is most of it (a
  generated bar chart of three bars beside a legend of sixteen entries
  set at 36 pixels) has 0.35 of its ink in lines over 0.257 of it, a
  screen to the probe, and is not described, though its reading (17
  words over 0.148 of it) is a chart's.

## How it is sent

The image is shrunk so its longer side is at most **768 pixels** (the
aspect ratio kept, never enlarged) and encoded as a JPEG at quality 85 or a
PNG, whichever is smaller; an image with transparency is sent as a PNG.

### The cap, measured

The token counts below are the providers' documented rule, not
`usageMetadata`: no model was called to choose the cap. Descriptions have
been run since, at the cap chosen ([The thinking level,
measured](#the-thinking-level-measured)). Gemini 2.x bills an image whose
sides both fit in 384 pixels as 258 tokens, and a larger one as 258 per
768 × 768 tile. Gemini 3
(the CLI's default model) bills an image by the media resolution asked for,
whatever its size: at most 280 tokens at `low`, 560 at `medium`, 1,120 at
`high` and by default, 2,240 at `ultra_high` (Google's Gemini 3 and media
resolution documentation, Dec 2026). Bytes are measured with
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
upload them.

### The media resolution

So the CLI sets the cost of Gemini 3 and later itself (Gemini 4 takes a
media resolution as Gemini 3 does, the provider's media resolution page,
Dec 2026): a description request asks for
`generationConfig.mediaResolution` `MEDIA_RESOLUTION_LOW`, **280 tokens an
image** where the default is 1,120 (one image a request, so the request's
setting is the image's). The provider calls `low` "sufficient for most
tasks" and keeps `high` for "image analysis tasks to ensure maximum quality"
and `ultra_high` for fine detail. A description says what kind of picture it
is, what it shows and a chart's trend, and is told not to transcribe its
labels: what a higher resolution adds is the small text it must not read.
At 64 pictures a document, that is about 18,000 input tokens for the
images, against 72,000 at the default. A transcription (escalation) keeps
the default. Gemini 2.x is sent no resolution: it bills the 768-pixel image
as one tile, 258 tokens, and reads `LOW` as 64 tokens, too few to tell a
chart's trend.

**`low` has not been compared with the default resolution.** Descriptions
have been run with Gemini 3 Flash on eight images, all of them at `low`
([The thinking level, measured](#the-thinking-level-measured)), so what it
loses, if anything, is not known. The check is to describe the same images
at both and compare. The reason to expect little is the one above: what a
higher resolution makes legible is the labels the description is told not
to transcribe.

A photograph's PNG is ten times its JPEG; a chart's or a diagram's flat
colours make the PNG half the JPEG, and sharper, which is why the smaller
of the two is sent.

### The thinking level, measured

Gemini 3 thinks before it answers, and bills its thinking as output. At
`thinkingLevel` `LOW`, a transcription's, a description thought several
times what it wrote; so a description asks for `MINIMAL`, which the
provider calls near-off, where the model takes it: the models its
thinking page lists with `minimal` (Dec 2026), Gemini 3 Flash, 3.1 and 3.5
Flash-Lite and 3.6 Flash, matched by the start of their id. Any other
Gemini 3 model is sent `LOW`, which each that reads text takes: a Pro
(3 Pro takes `LOW` and `HIGH`, 3.1 Pro `LOW` to `HIGH`), a Flash that
does not take `minimal` (3.8 Flash), a model released since. Gemini 4
(Carbon, Neon, Hydrogen) takes a level too, `LOW` and up, and is sent
`LOW`: the page calls `thinkingBudget` deprecated on it, mapped to the
nearest level with a warning, and its thinking cannot be turned off.
Matching on "flash" in the id would send `MINIMAL` to 3.8 Flash. Gemini
2.x is sent a thinking budget of none, as before, as is an id that names
no generation (`gemini-flash-latest`). Measured on Gemini 3 Flash
(`gemini-3-flash-preview`, the Gemini API, `--verbose`'s
`usageMetadata`, Dec 2026) on ten images, `fdoc convert --mode ocr
--describe-images`: two (a page of text, a page in coloured panels) were
left to OCR, eight sent at `MEDIA_RESOLUTION_LOW`. Cost at the list price
of $0.50 a million input tokens and $3.00 a million output tokens,
thinking included:

| Image | Prompt | `LOW`: answer + thinking | `MINIMAL`: answer + thinking |
|-------|-------:|-------------------------:|-----------------------------:|
| Pie chart, labels around it | 470 | 64 + 559 | 58 + 0 |
| Line chart, title, legend, grid | 458 | 63 + 1,155 | 92 + 0 |
| Layer diagram | 468 | 89 + 660 | 61 + 0 |
| Generated flowchart | 453 | 57 + 427 | 66 + 0 |
| Generated line chart, 4 series | 471 | 81 + 469 | 87 + 0 |
| Map, blank | 470 | 69 + 407 | 60 + 0 |
| Photograph: an open printed book | 471 | 67 + 497 | 62 + 0 |
| Photograph: a street of shop signs | 458 | 71 + 777 | 86 + 0 |
| **All eight** | 3,719 | 561 + 4,951: **$0.0184** | 572 + 0: **$0.0036** |

Compared by reading them, not by a score, the descriptions are as good at
`MINIMAL`, and often more exact: the layer
diagram is named as the OSI model's seven layers where `LOW` said
"network communication layers"; the line chart's rise is placed in time
("from the late 1970s onward") where `LOW` said "the latter half"; the
pie's four slices are ranked by colour where `LOW` said "one dominant
portion". `MINIMAL` keeps less of the prompt's "do not list its values":
it gave the line chart's axis range (0 to 3,500) and the temperature
chart's years, which `LOW` did not. No answer was dropped at either level.
A description costs about a fifth at `MINIMAL`, the image's 280 tokens
now most of its input and the answer all of its output.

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

The language is the one the caller gives (`--describe-language`,
`describe::Options::language`); without one, the sentence is *Write in
English.* Nothing here guesses a document's language: a guess from its
function words is wrong on a short or mixed text, and a description in the
wrong language is worse than one in English. A caller that knows the
language (a pipeline that records it with the document) passes it.

## What of the answer is kept

Whitespace is collapsed to single spaces and control characters removed.
An answer is dropped, with a warning and a reading that says why, when it
is:

- `empty`: nothing, or `NONE`;
- `refused`: it opens as a refusal does (`I can't`, `I'm sorry`, …);
- `invalid`: longer than 1,500 characters, a transcription or a ramble,
  dropped rather than cut;
- `failed`: the call failed, the reader could not be opened, or no answer
  came back for the request (a caller that settles fewer answers than it
  was given requests).

A dropped answer makes no element: a figure nobody described and one whose
description failed are told apart by the reading alone.

## Hostile pictures

| Picture | What happens |
|---------|--------------|
| A header declaring 60,000 × 60,000 | refused before decoding, by the image decoder's bounds |
| A 1 × 10,000 strip | under the floor, from its header; not decoded |
| A JPEG cut short | refused: the image ends before its pixels do |
| An EMF or a WMF placed in a document | not decoded; left out quietly, as a format a model is not sent |
| A GIF, a BMP, a WebP | decoded and sent as any picture, an animated GIF by its first frame |
| A CMYK JPEG | decoded to RGB and sent as any other |
| A 20,000 × 2,000 panorama | shrunk to 768 × 77 and sent |
| A 3,000 × 150 ribbon | would be sent 768 × 38: not sent, from its header |
| A PDF of 50 pages of 10 photographs | 64 sent, the 436 others counted in one note, none of them cut from a render |
| A PDF of 500 screenshots of pages and 10 photographs | the photographs sent; at most 64 screenshots cut and judged, the rest counted |
