# fdoc convert

Convert documents to Markdown, XHTML, JSON, DoCO JSON-LD or plain text.

```bash
fdoc convert <FILE|DIR|->... [options]
```

Reads PDF, Markdown, plain text, HTML, DOCX, PPTX, XLSX, EPUB, MHTML web archives (`.mht`), WebVTT and SubRip transcripts,
email (`.eml`, `.msg`, `winmail.dat`), media assets (AXF), XML and JSON records with a reading plan, and
other XML as text. PDF structure is inferred from layout; the others declare theirs and carry no geometry.
See [Input formats](../inputs/README.md).

```bash
fdoc convert report.pdf                       # Markdown to stdout
fdoc convert report.pdf -f doco -o out.jsonld
fdoc convert ./corpus/ --out-dir ./out -j 8
cat report.pdf | fdoc convert -
fdoc convert call.vtt -f doco                 # a transcript: one paragraph per turn
fdoc convert reply.eml --attachments ./att    # an email, its attachments saved
fdoc convert episode.axf -f doco              # a media asset: title, dates, captions
fdoc convert article.xml --reading-plan plan.json  # a record, its text fields in order
```

## Options

| Option | Description |
|--------|-------------|
| `-f`, `--format <FMT>` | `md` (default), `xhtml`, `json`, `doco`, `text`. See [Output formats](../formats/README.md) |
| `--md-links <MODE>` | how `-f md` writes links: `inline` (default) as `[words](address)`, `text` as the words alone. See [Links](../formats/markdown.md#links) |
| `-o`, `--output <FILE>` | write to a file; single input only. Conflicts with `--out-dir` |
| `--out-dir <DIR>` | write one output file per input into this directory |
| `--pages <RANGES>` | restrict to 1-based pages: `3`, `1-5`, `1,4,9-12` |
| `-j`, `--jobs <N>` | parallel workers for batch (`0` = one per core), lowered, with a note on stderr, to as many documents as the memory free (on Linux available, left by the process's cgroup, or its address space, whichever is least; on macOS, what applications, the system and the compressor do not hold, and no more than the kernel counts free) holds, at least one. Each document waits for room for what it is counted to take from its file: 128 MiB and 128 bytes a byte of it, more for a zip container's inflated parts or an image's pixels, at most 3.75 GiB (a document's 2.5 GiB budget, its input, and 1.25 GiB that does not shrink with `--max-memory`). Where the memory free is not known (outside Linux and macOS), `-j N` runs N; see [Limits](../reference/limits.md#batches) |
| `--mode <MODE>` | `deterministic` (the default), `ocr` or `vlm`: what the run may use beyond the document. See [Modes](../getting-started/modes.md). Env: `FDOC_MODE`; config: `mode` |
| `--base-iri <IRI>` | what every node IRI minted by `-f doco` starts with (`<IRI>-element-3`). Default: `--doc-iri`, else `urn:fluree-doc-parse:<stem>-<first 12 hex digits of the SHA-256>`. One input only |
| `--doc-iri <IRI>` | stamp `-f doco` nodes with `doc:sourceDocument`, the tag a re-extraction retracts by. One input only |
| `--source-name <NAME>` | what `-f doco` records as the input's name, `doc:sourceName`. Default: the input's file name; none from stdin. One input only |
| `--comments` | also read the notes reviewers left: a PDF's annotations, and the comments of a Word, OpenDocument or RTF document. Off by default. See [PDF](../inputs/pdf.md#annotations-and-embedded-files) |
| `--describe-images` | describe the pictures that are not text with the configured model reader: a photograph, a chart, a diagram gains a short paragraph after its figure (`doc:Description`). Off by default; an error without a reader configured. Contradicts `--no-escalate`. See [Describing pictures](#describing-pictures) |
| `--describe-language <LANGUAGE>` | with `--describe-images`, the language descriptions are written in (`French`, `de`); without it, English. A caller that knows the document's language passes it |
| `--attachments <DIR>` | save each email's attachments, and each PDF's embedded files, under `DIR/<input name>/`, to convert on their own. See [Email](../inputs/email.md#attachments) and [PDF](../inputs/pdf.md#annotations-and-embedded-files) |
| `--describe-shots` | also ask the model for a description of each shot of a video, placed at its time as a `doc:Description`. Off by default: speech and the text on the screen are always asked for. See [Audio and video](../inputs/audio-video.md) |
| `--transcribe <ENGINE>` | what hears a recording's speech: `model` (the configured model) or `whisper` (Whisper, on this machine, in a build with the `whisper` feature: no speaker, nothing sent; the text a video shows read by OCR beside it with `--on-screen`). Unset: the model in mode `vlm` where one is configured, else Whisper where its model is set. Env: `FDOC_TRANSCRIBE`; config: `transcribe`. See [Audio and video](../inputs/audio-video.md#whisper-on-this-machine) |
| `--whisper-model <FILE>` | the Whisper ggml model, checked against the hash this build pins. Env: `FDOC_WHISPER_MODEL`; config: `whisper.model` |
| `--whisper-language <CODE>` | the language Whisper hears, an ISO 639-1 code, or `auto` (the default). Env: `FDOC_WHISPER_LANGUAGE`; config: `whisper.language` |
| `--transcript FROM` | where a recording's speech is taken from: `auto` (default: its subtitles where they say what is spoken, else the model), `subtitles` (any subtitle track or file; an error with none), `model`. See [Subtitles](../inputs/audio-video.md#subtitles) |
| `--subtitles FILE` | the WebVTT or SubRip file a recording's speech is read from, with no model call (single input) |
| `--on-screen` | with a video's speech read from its subtitles or heard by Whisper, read the text on its screen too: beside subtitles by the model (and its shots with `--describe-shots`), else by OCR on this machine. Without it (or `--split=frames`) that text is not read. An error where nothing can read it. See [What reads what](../inputs/audio-video.md#what-reads-what) |
| `--audio-track <N>` | the sound track read of a recording that holds several, counted from 1 as `-v` lists them; the others are sent to no model. Without it, the one its container marks as the default, else the first. See [Several sound tracks](../inputs/audio-video.md#several-sound-tracks) |
| `--audio-language <LANG>` | read the sound track declared in this language (`fr`, `fra`, `en-GB`), and subtitles in the same one. Of a recording with one sound track, or with `--audio-track`, it says what language the speech is in |
| `--split[=HOW]` | read a recording in parts even when one request would take it. `segments`, the default (`--split` alone): a video cut at its keyframes into videos of its own, picture and sound, each read whole by one call, nothing decoded. `frames`: its sound separated and cut into parts each read by one call, its frames kept where the picture changes and read as pictures at their times, decoded by an [ffmpeg you install](../inputs/audio-video.md#ffmpeg). A recording past one request is read without it: uploaded through the Gemini API's Files API where it can be, else in segments, else its sound in parts. See [Audio and video](../inputs/audio-video.md#past-one-request) |
| `--max-part-seconds <N>` | the longest part or segment, in seconds, below what one request takes (1 to 86,400). Without it, a video's sound read beside its frames is cut into parts of a minute |
| `--no-upload` | never upload a recording through the Files API: read it in segments or parts instead |
| `--no-split` | refuse a recording too large for one request rather than upload it or read it in parts |
| `--parse-attachments` | with `--attachments`, also convert each email's attachments, and those of attached messages, into `DIR/<email name>/<sha256>.<format>`; an attached `.xml` or `.json` record is read by `--reading-plan`. See [Email](../inputs/email.md#reading-the-attachments-too) |
| `--reading-plan <FILE>` | read XML and JSON records, and media assets, by this [reading plan](../inputs/records.md#the-reading-plan): which fields are text, in which order, and what the tracks are. An `.xml` or `.json` input is read only with one. See [Records](../inputs/records.md) |
| `--tier-results <DIR>` | model readings to splice, in place of calling a model; asks for `vlm`. Env: `FDOC_TIER_RESULTS` |
| `--structure-results <DIR>` | table-structure readings, for the [three-way veto](../concepts/escalation.md#the-three-way-veto) on a table reading from `--tier-results` or from a model called in the run; no table crop it vetoes is sent to the model. Env: `FDOC_STRUCTURE_RESULTS` |
| `--ocr-words <DIR>` | OCR word readings, read as text on the pages and regions the router sends a reader, in place of the engine; asks for `ocr`. See [OCR words](../integration/sidecar-formats.md#3-ocr-words----ocr-words). Env: `FDOC_OCR_WORDS`, which an explicit `--ocr` overrides |
| `--ocr <ENGINE>` | superseded by `--mode ocr`. Names the engine (`oar-ocr`) and asks for `ocr`. Conflicts with `--ocr-words`. Env: `FDOC_OCR` |
| `--models <DIR>` | the OCR assets directory: the models and ONNX Runtime. Env: `FDOC_OCR_MODELS` |
| `--ocr-max-megapixels <MPX>` | most megapixels the OCR engine reads in one pass (default 12.5); a larger image is read in overlapping strips ([how an image is sized](ocr.md#how-an-image-is-sized)). Env: `FDOC_OCR_MAX_MEGAPIXELS`; config: `ocr.max_megapixels` |
| `--emit-anchors` | emit `[[VLM:…]]` tokens where escalated crops belong; asks for `vlm`. With a reader (`--tier-results`, or a model called in the run), keep the ones it did not answer (a crop with no sidecar file, one `--pages` or `escalation.max_crops` left out), in every format, Markdown and text included; without it they are dropped. See [Anchors](../integration/anchors.md#interaction-with---tier-results). Env: `FDOC_VLM_ANCHORS` |
| `--probe-images` | decode the images to tell those holding text from pictures, without reading them: a region is then `Region`, `Small` or `NotTexty` where a plain run counts it `Unprobed`. Escalation, OCR and the anchors probe already |
| `--unread-regions` | write the raster regions no reader transcribed into the output: [`doc:unreadRegions`](../formats/doco.md#regions-nothing-read) in DoCO, every region with its reason, and a comment in Markdown and XHTML for the `Region` ones. Without it, a `Region` is said on stderr only: it may hold content or be a photograph the probe took for text |
| `--escalate` | superseded by `--mode vlm`, which it asks for |
| `--no-escalate` | never call a model, whatever `FDOC_MODE` or the config says: `vlm` reads as `ocr`, and a recording is heard by Whisper where its model is set, else refused. Contradicts `--mode vlm` |
| `--strict` | fail a PDF that yields nothing: no text, and no page or region reported unread. A document read short of a limit is not one: its pages read are output. See [Exit codes](#exit-codes) |
| `--max-memory <MIB>` | the memory one document may take, in MiB (default 2560); a document past it is refused, the error naming this flag, except a PDF past it on a page after the first, read to the page before, the rest listed unread, `PastMemoryLimit`; a PDF's notes (`--comments`) past what its pages left are left out with a warning, and a picture a document places whose reading is past what the document left is listed unread, `PastMemoryLimit`. Also sizes `-j`. Env: `FDOC_MAX_MEMORY` |
| `--max-work <STEPS>` | the steps of layout and parsing one document may take (default 2^28); past it, as `--max-memory`, `PastWorkLimit`. Env: `FDOC_MAX_WORK` |
| `--max-pages <N>` | the pages a PDF or XPS document is read to (default 10,000); those past it are listed unread, `PastPageLimit`, and warned about, under `-q` too where the output carries no notes (`-f json`, `-f text`). Past 250,000, it also raises the pages a document may list before it is refused. Env: `FDOC_MAX_PAGES` |
| `--max-render-pixels <N>` | the pixels a page is rendered with for a crop (default 64 million); a larger page is drawn at the scale that fits, and a larger GIF or BMP sent to a model as a PNG is reduced to fit ([Images](../inputs/images.md#read-by-a-model)). Env: `FDOC_MAX_RENDER_PIXELS` |

The `--max-*` flags are taken by every command, over the `FDOC_MAX_*`
variables, over the config's [`[limits]`](config.md#limits); see
[Limits](../reference/limits.md#setting-the-limits).

Readings from files (`--tier-results`, `--structure-results`, `--ocr-words`)
stand in for the readers that produce them; see [Model
readings](../integration/escalation-tiers.md).

## Modes

`--mode` says what the run may use beyond the document; see
[Modes](../getting-started/modes.md). In `vlm`, with a provider configured,
`convert` sends the pages and regions OCR cannot read well and splices the
readings back: the whole loop, in this command. See [`fdoc config`](config.md)
for the setup.

```bash
fdoc convert report.pdf -f doco                        # deterministic
fdoc convert scan.pdf --mode ocr --models ~/assets/ocr
fdoc convert scan.pdf --mode vlm                       # with the config set up
fdoc convert scan.pdf --no-escalate                    # never a model call
```

A recording (audio or video) has no reading but a model's: it is read with
`--mode vlm`, and refused in the other modes, which send nothing; see [Audio and video](../inputs/audio-video.md#without-a-model).

A mode whose needs are not met stops the run and says what to set; `-v`
prints the mode and where it came from. `--tier-results` takes precedence over
calling a model: it supplies readings you already have, so producing them
again would be surprising.

`--pages` narrows what is *read*, not only what is printed, so inspecting one
page of a long document costs one crop rather than all of them.

## Describing pictures

`--describe-images` sends each picture that is not text to the model
reader configured for `vlm` ([`fdoc config gemini`](config.md)), whatever
`--mode` is, and places its answer, a short paragraph, after the picture's
figure. A bare image, the pictures a DOCX, an XLSX, a PowerPoint deck
(`.pptx` or `.ppt`), an OpenDocument file, an EPUB, a web archive or an e-mail places, the
pictures an XPS page draws as figures, and the figures and images of a PDF
page are described, and with `--parse-attachments` the pictures attached to
an e-mail as on their own; a scanned page, a picture under 48 × 400 pixels or one
that is text (a page, a screen, a form) is not (OCR reads those), and a
picture drawn several times is sent once. Where OCR reads a picture
(`--mode ocr`, `--ocr-words`), whether it is text is decided after OCR, by
its reading: at least 10 words, read at a mean confidence of 0.95 or more,
over a quarter of the picture or more; else, or with no OCR, by the lines
of text the pixel probe measures in it. `-v` says why each picture was not
sent. The decision is the description's: what OCR reads is the same with
or without `--describe-images`. A chart or a photograph with some
text in it is described, and OCR, where it is asked for, reads its text as
before. One document sends at most 64 pictures, each shrunk to 768 pixels on
its long side, sent as a JPEG or a PNG, whichever is smaller, at the lowest media
resolution of Gemini 3 and later (at most 280 tokens an image) and, on the
Gemini 3 models that take it (3 Flash, 3.1 and 3.5 Flash-Lite, 3.6 Flash),
the lowest thinking level (`MINIMAL`); every other Gemini 3 or 4 model is
sent `LOW`. The descriptions are
written in English unless `--describe-language` names another language:
nothing guesses a document's language, so a caller that knows it (a
pipeline that keeps it with the document) passes it.

```bash
fdoc convert report.docx -f doco --describe-images
fdoc convert brochure.pdf --describe-images --describe-language French
```

stderr says how many pictures are sent; the summary of what the output is
missing counts the answers dropped (empty, a refusal, too long, a failed
call) and names their figures (a PDF's picture that has no figure of its
own, by its image: `image p0_d0`), and a warning gives why a call failed, each
reason once. `-v` names every picture sent, with its type and size, every
answer dropped, and every picture left out and why. Each reading whose
description was written is in
[`doc:descriptionReadings`](../formats/doco.md#description-readings). See
[Describing pictures](../design/image-description.md) for the rules and
their measurements.

## OCR

The pixels of a scanned page, or of a capture pasted into a text page, are
read by an OCR engine before analysis, and their words go through the same
layout pass as the text layer: paragraphs, tables and headings, each word with
its box. There are two ways to give `convert` those words.

**The built-in engine**, in mode `ocr` (or `vlm`):

```bash
fdoc convert scan.pdf --mode ocr --models ~/assets/ocr
```

The engine is PP-OCRv6 small through oar-ocr. Its models and ONNX Runtime are
not compiled into `fdoc`: they are read from the assets directory, each checked
against the hash `fdoc` was built with before it is loaded. Build that directory
with `tools/ocr-assets/build.py`. The engine is loaded once per run and shared by
every input and worker, when the first page or region is sent to it: a run
whose documents carry their own text never checks or loads it, and costs what
it costs in `deterministic`. An assets directory missing a file is refused at the
start. One whose files are not the ones this build loads is refused at the
first reading: the error is said once, a PDF's or DOCX's pages and pictures
are converted without OCR, an image file is not converted, and the run ends
with status 2. Set `mode = "ocr"` and `ocr.models` in the
[config](config.md#ocr) and the flags are no longer needed.

PP-OCRv6 small has no page orientation model, and the pipeline turns every
line at least 1.5 times as tall as wide a quarter counter-clockwise before
reading it. A sheet scanned upside down, or turned so its text runs up the
page, with no `/Rotate` to say so, reads as noise its recognizer is not
confident of. When the median confidence of a reading's level lines, or of
its tall ones, is under 0.8 (three lines at least, and only the lines
holding a letter when three of them do), the engine reads the image again
turned a half, where both read right. The reading more
confident by over 0.15 on average is kept. A line of words (three letters
or more, one of them a capital, one of `b d f h k l t` or a letter of
another script), read as one in both readings, is taken from the other
reading when that one reads it more confidently by that much, over the
same place; a tall one, read turned a quarter in both, when it reads it
more confidently at all. Numbers and shorter words read as something else
turned a half, often confidently (`1068` as `8901` at 0.99, `1717` as
`LILI`): they follow the lines of words running their way, taken from the
other reading only where three of those or more were read and most of
them were taken. One unclear word says nothing of a page's numbers, and a
page kept upright keeps its level numbers as read upright; a tall one
with fewer lines of words running its way (a table of numbers alone, set
sideways) is taken as a tall line of words is. A line only the other
reading has, or reads whole where the kept one reads it in pieces, is
added in place of the lines it covers when it would have been taken over
each of them, they all run its way, and it reads over 0.8: a tall stamp
read across a page's level text replaces none of it. An upright page
holding a table whose text runs up keeps its text and takes the table's.
When two thirds of the
text, counted in characters, runs one way sideways and less than a quarter
of it is level, or two thirds of it runs upside down, or more of it upside
down than level with the two together a quarter of it and 20 characters or
more upside down (a sheet fed upside down under the upright header a fax
machine stamps, or carrying a table set sideways, not a stamp or a word
read the wrong way up), the page is read in
the frame where it runs upright, and every box is still placed on the page
as displayed. Words of one or two characters do not count: a digit is boxed
about as tall as wide and read at any angle. A page read upright, or with its text running down,
pays nothing; one read again costs a second reading (on synthetic letters,
forms and tables, 0.6 to 0.8 s more per page).

Limits: a page with upright text of its own, a quarter of its text or more,
keeps its frame, and the lines set sideways on it are laid along their
angle where they are, after the text above them, a table's cells not set
as a table. Their order is the order they lie in across the page, not the
order they read in: the lines of a block running down come out last first,
those of a block running up may come out shuffled, and a sideways table's
cells mixed with its header. A sheet fed sideways under an upright fax
header is such a page when the header is a quarter of its text (a sheet of
three lines or so): its lines come out last first, or shuffled. A page
whose text runs up and down in about equal parts, with no two thirds of it
either way, is not turned.
A page upside down with fewer than three level lines of two characters or
more is not read again. A number read the wrong way up reads as another
number, often confidently (`2024` at 0.92 where the words around it read
under 0.7), which is why only the lines holding a letter decide when there
are three of them: a page that is mostly a table of numbers is read again
on its text. With fewer, the numbers decide: a table of numbers with less
text than that, upside down or running up, is read again only if its
numbers read poorly, and otherwise comes out as wrong numbers with no
warning. Numbers written with the digits 0, 1, 6, 8 and 9 alone read as
other numbers turned a half with a confidence of about 1 (806 as 908): a
table of such numbers alone set sideways, with no line of words running its
way, may come out as other numbers. A page is read again turned on the median
confidence of its tall lines: text running up next to more tall lines of
words read well (a block running down beside it) is not read again and
comes out as noise, and neither is a single line running up (a label set
up a form's margin). A word of a character or two set sideways may be
misread. A page turned a quarter reads fewer of its headings: the detector
boxes a long line of sideways text a few pixels thicker than the same
line upright, and a short heading's box no thicker, so a heading comes out
nearer the size of its text and is read as text, and a line of text can
come out larger than it and read as a heading.
Only the built-in engine reads a page again turned: [`fdoc dev render-routed`](dev.md) writes the
crops as the page shows them, an outside engine or a model (mode `vlm`)
reads them unturned, and the manifest says nothing of the page's
orientation. Words an outside engine wrote with their `angle` are laid as
[sidecar formats](../integration/sidecar-formats.md) describes.

**Any other engine**, through files: render the crops, read them with your
engine (or with [`fdoc ocr`](ocr.md)), then convert with the words:

```bash
fdoc dev render-routed scan.pdf crops/ --ocr-regions --stored-resolution
your-ocr crops/ --out words/          # or: fdoc ocr crops/ --models ~/assets/ocr --out words/
fdoc convert scan.pdf --ocr-words words/
```

Each crop is read at the resolution of the image under it, between 2× and
300 dpi (`--stored-resolution` on `render-routed`; see [producing the
crops](../integration/escalation-tiers.md#producing-the-crops)), where a model
gets 2×.

A bare image (PNG, JPEG, TIFF, GIF, BMP or WebP) is read the same way, as one
page decoded upright; see [Images](../inputs/images.md). So are the pictures in a DOCX, whose text
follows their figure (see [Office files](../inputs/office-and-web.md)), the
pictures anchored to an XLSX sheet's cells, placed by their anchor, and
the images an e-mail shows in its body, whose text is placed where they are
shown (see [E-mail](../inputs/email.md#images-in-the-body)). A
picture nothing read is counted on stderr and listed in the graph's
[`doc:unreadImages`](../formats/doco.md#images-nothing-read).

What either reads is the same: the pages whose text is pixels (scanned,
near-blank, broken text), whole, and on other pages the raster regions the
text layer does not cover. A model is only asked for regions over a tenth of
the page whose pixels the probe takes for text; an OCR engine reads the
small ones too, and nothing reads one the probe does not take for text (a
photograph, a chart). Born-digital text is never
replaced. In mode `vlm`, a model reads what OCR does not:
pages in doubt about their structure, and tables. It also reads what OCR read
but cannot give whole, in place of OCR's reading:
- a page whose text is all pixels;
- a reading the engine is unsure of (under 0.90 confidence, averaged over 20
  characters or more);
- pictures that hold as much text as the page's own layer;
- a table in a picture (three rows or more of three boxes or more).

The small regions only an engine reads stay its own. `-v` names each crop left
to the model and why.

A picture's reading that the engine is unsure of (under 0.90), on a page with
text of its own, is set aside, model or no model. It is lettering drawn into
artwork, a logo's or a seal's texture, a photo's grain read as words, and laid
on the page it would be text the page never printed. A whole page's reading,
or the regions of a page with no text layer, are kept however unsure: they are
all the text there is.

On a page with text of its own, each picture's reading is read apart from the
page's text. Images that touch or overlap make one picture, and a word whose
last letters run past a picture's edge stays with that picture.
- **Lettering** (a chart's labels, a diagram's names) is the figure's text. It
  no longer breaks the page's columns, and is no longer gridded into a table
  with the prose beside it.
- **Text set as an image** reads as paragraphs where the picture stands. Such
  a picture has most of its lines running across it, or text covering a fifth
  of it or more. Its paragraphs follow the text over the picture in its lane,
  and any table over it there. A picture at the top of a page, over all its
  text, comes first, as a page's logo does.
- **The page's own text, set as an image**, stays the page's text. That is a
  letter drawn as an image of its own, or a word set as an image in a line of
  the page's text, such as a wordmark among a chart's labels.

The text read in a picture does not count toward a page's doubt about its
figures, which can send the page to a model: it lies inside its picture
whatever the page's layout.

`fdoc` built without the `ocr` feature has no engine and still reads
`--ocr-words`.

## Inputs

Files, directories, or `-` for stdin. **Stdin is read as a PDF, an email, a web
archive, a transcript, an image** (PNG, JPEG, TIFF, GIF, BMP, WebP), **a Word, Excel or PowerPoint
97-2003 file, an Excel binary workbook, an OpenDocument file, an EPUB book, RTF, a DOCX,
PPTX or XLSX package, an XPS document, a web page, delimited text (CSV,
TSV), an audio or video recording or a media asset**, which are told apart by their content. A file
whose signature names its format (a PDF, a DOCX, …) is read as that
format whatever its name, with a plan or not. An XML file whose name says
nothing of it (none, or an extension no reader takes: `.svg`, `.rss`) is
read as text, its tags with it; an `.xml` file and XML on stdin go where
records do, below.

**Without `--reading-plan`, every input `convert` read before it read
records is read as it was, with the same output and exit code** (a web
page named `.xml`, a record holding an `<htmlBody>` field or a `<table>`,
which reads as a page). Only what it refused, or never looked at, may now
be read. A file sent to the PDF reader (named `.pdf`, or named as no
format a reader takes) is given to that reader first, which salvages more
than a header tells (a header after a prefix, a truncated file). A PDF
it refuses past one of its limits is refused as before, with the flag
that raises it (`--max-pages`, `--max-memory`); only what it refuses as
no PDF is looked at as a record. A media asset is then read by
its default plan; an XML or JSON record is refused with a word on how to
give a plan. The differences from before are on inputs of that kind:

- a directory scan lists `.axf` files (below), so a directory holding a
  PDF and an `.axf` file is two inputs and needs `--out-dir`, and an
  `.axf` file that is no media asset counts among the batch's failures,
  refused as one (`named as a media asset (.axf) but not one`; with a
  plan, an XML or JSON record named `.axf` is read by it);
- `--parse-attachments` reads a media asset an e-mail carries, which it
  refused before, and writes its conversion beside the others;
- a directory's `.xml` and `.json` files, left out, are counted in a note
  on stderr (quiet under `-q`);
- a run left with nothing to convert says `no input to convert` (it said
  `no PDF inputs found`); the exit code is still 2.

**With a plan**,
stdin is an XML or JSON record when it opens like one (`<`, or `{` and a
key) and does not read as a web page. An HTML fragment (a `<table>`, or a
`<body>` or a `<div>` holding one) is read as HTML; tag names count whole
and markup in CDATA and comments does not, so a record with an
`<htmlBody>` field or HTML in CDATA is a record, and so is one whose root
is no HTML element holding a `<table>`. A JSON array
(`[` and an object, or a whole input that is a JSON array of numbers or
literals, `[1, 2]`) is refused as one, a record being one object. XML in a
document vocabulary is never a record, on stdin or named `.xml`: an XHTML
page is read as HTML, and another vocabulary (SVG, DocBook, …) that no
reader takes is refused as a failed input. See [Records](../inputs/records.md#detection). The
other readers (Markdown, plain text) identify the format by extension, so
they are read from a file.

Directories are scanned for every extension `convert` reads, including
Word, PowerPoint and Excel's macro-enabled, template and show variants
(`.docm`, `.dotx`, `.potx`, `.ppsx`, `.xltx`, …), and media assets (`.axf`,
plan or not: a directory holding a PDF and an `.axf` file is two inputs);
for `.xml` and `.json` too when `--reading-plan` is given, the plan's own
file aside when it sits in the directory; without a plan, a directory's
`.xml` and `.json` files are left out, and stderr says how many. Multiple inputs are
allowed; with more than one you need `--out-dir` rather than `--output`.

A format no reader reads yet (`.wpd`, Apple's `.pages`, a compound file no
reader here reads, …) fails with `unsupported format (…)`, naming it, rather than
as a corrupt PDF; directory scans list such files, so a batch counts them
among its failures. See [Detection](../inputs/README.md#detection).

## Output naming

With `--out-dir`, each output is the input stem plus the format's extension
(`.md`, `.xhtml`, `.json`, `.jsonld`, `.txt`). No two inputs write one file:
where inputs share a stem, the source extension joins it (`report.pdf.md`,
`report.docx.md`), and where that still repeats — `a/report.md` and
`b/report.md` — later ones are numbered (`report.md (2).md`). Names are
compared without case, as a case-insensitive file system would.
`--attachments` names each input's directory the same way.

An output file (`-o` or `--out-dir`) is written whole or not at all where
it is a regular file or nothing is there yet: it is written beside and
renamed over the path, so a conversion or a write that fails leaves the
previous output. Any other path is written into, as by a shell's `>`: a
symbolic link (it stays a link, and the file it names gets the output), a
file with other hard links, a device or a FIFO. There, a write that fails
partway can leave part of an output, and the exit code says it failed.
`-o /dev/stdout` writes to standard output, so `>` and `>>` redirect it as
they would `fdoc convert` without `-o`.

## Batch and parallelism

```bash
fdoc convert ./corpus/ --out-dir ./out -j 8
fdoc convert ./corpus/ --out-dir ./out -j 0    # one worker per core
```

A document that fails does not stop the batch: the rest are written and the
exit code is non-zero (`1`; `3` where none failed and one was read short,
see [Exit codes](#exit-codes)). Use `-v` to see which failed and how long each took.

## Page ranges

```bash
fdoc convert report.pdf --pages 1-5
fdoc convert report.pdf --pages 1,4,9-12
```

Ranges are **1-based** — matching what a PDF viewer shows — while the `page`
field in the output is **0-based**. The whole document is still parsed and
analyzed; the filter applies to the emitted elements, so cross-page structure
(sections spanning a boundary) is resolved before the cut.

## Exit codes

| code | meaning |
|---|---|
| 0 | every input converted whole |
| 1 | at least one input failed (each is named on stderr); the others are written. A failed input could not be read or parsed, or was refused for what it is: an XML or JSON record with no `--reading-plan`, XML in a document vocabulary `convert` has no reader for, a record past its memory limit (`--max-memory`) |
| 2 | bad arguments (an unreadable `--reading-plan`, a directory of `.xml` and `.json` files with no plan, which says to give one), or an OCR engine that could not open; nothing is converted |
| 3 | every input converted, at least one read short: pages past a limit not read (`read to page N (raise it with …)`), or the notes asked for (`--comments`) left out past its budget (`notes left out`). What was read is written |

A failed input (`1`) is said before one read short (`3`), and a run
refused (`2`) before either. A batch ends with `converted N/M files (K
read short)`. A page left out by `--pages` was not asked for and does not
make a document read short.

**Changed:** a document read short exited `0` before `3` was added. A
script or a CI step that fails on any non-zero status now fails on a
short read too: where what was read is enough, accept `3` as success, as
the repository's own checks do (`eval/tough/check.py`,
`eval/tables/check.py`, `eval/scanned/check.py`).

A PDF can open without error and still give nothing: a page tree that
loops, one nested deeper than the parser follows, a page reference broken
by one flipped bit. Each reads as a valid document with no pages, exactly
like a blank one. Every page or region the router can tell carries content
is [reported unread](../formats/doco.md#pages-nothing-read) when nothing
reads it, so an output that holds no element *and* reports nothing unread
is warned about:

```
warning: report: nothing was read: no page was found (the file may be damaged)
```

With `--strict` that input fails instead: `error:` on stderr, no output
written, and a non-zero exit (in a batch, it counts among the failed
inputs). A page left out by `--pages` was not asked for and does not count,
but a `--pages` that keeps none of the document's pages reads nothing, and
is warned about (or fails) the same way.
A page with no text layer and no image warns too, whatever it is: blank,
its text drawn as vector outlines (the router does not count drawing
operations, so such a page is never reported unread), or damaged; nothing
in the output tells them apart. Only PDFs are checked this way.

## Compatibility forms

`fdoc md`, `fdoc json` and `fdoc xhtml` are hidden single-file equivalents of
`convert <file> --format <fmt> --no-escalate`, kept for scripts that shell
them. Prefer `convert`.
