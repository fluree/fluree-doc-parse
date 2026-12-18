# Changelog

## Unreleased

- Whether `--describe-images` describes a picture or leaves it to OCR as
  text is a decision of its own, `fluree_doc_image::describe::DescribeVerdict`
  (`Describe`, `TextForOcr`), apart from OCR's: `texty::lines_of_text`
  keeps its rule and its meaning, and without the flag no output changes.
  Where OCR reads the picture it is decided after OCR, by the reading
  (`ocr_verdict` on `OcrEvidence`: at least 10 words, a mean confidence of
  0.95 or more, a quarter of the picture covered), then by the lines probe
  (`probe_verdict`); with no OCR, by the probe alone. A page laid out in
  coloured panels and a letter photographed askew, which the probe finds
  no lines in, are no longer described; a manuscript OCR reads unsurely
  still is. `describe::sendable` prepares a picture before the decision
  (`Prepared::decide`); `picture_requests`, `image_request` and
  `crop_request` take what OCR read; `Declined::Text` is
  `Declined::TextForOcr`, which says what showed it to be text. Measured
  in `docs/design/image-description.md`.
- A PDF's picture that has no figure of its own, and whose description is
  dropped, is named by its image in the summary and its reading
  (`image p0_d0`, no `figure`), not by a figure that was never put in
  the output (`fluree_doc_pdf::describe::forget_unplaced_figures`).
- `fdoc convert --describe-images` asks Gemini 3 Flash to think at its
  lowest level (`thinkingConfig.thinkingLevel` `MINIMAL`), as do the
  other models the provider lists as taking it (3.1 and 3.5 Flash-Lite,
  3.6 Flash); any other Gemini 3 model, a Pro or 3.8 Flash, which do not
  take it, is sent `LOW`, as is Gemini 4. At `LOW` a description thought
  400 to 1,150 tokens for an answer of 60 to 90, 80 to 90 % of its cost;
  at `MINIMAL` it thinks none, and eight pictures measured were described
  as well for about a fifth of the cost. A transcription keeps `LOW`.
- A Gemini 4 model (`gemini-4-carbon`, `-neon`, `-hydrogen`) is asked to
  think by `thinkingConfig.thinkingLevel`, as Gemini 3 is, in an
  escalation as in a description. It was sent `thinkingBudget: 0`, which
  the provider calls deprecated on Gemini 4 and maps to a level with a
  warning: Gemini 4's thinking cannot be turned off.
- `fdoc convert --describe-images` asks Gemini 3 and later for a
  description at the lowest media resolution
  (`generationConfig.mediaResolution` `MEDIA_RESOLUTION_LOW`): at most 280 tokens an image, where the default
  bills 1,120 whatever the image's size. A transcription keeps the
  default, and Gemini 2.x, which bills the 768-pixel image as one tile, is
  sent no resolution.
- A picture whose short side would be under 48 pixels once shrunk to be
  described (a 3,000 × 150 ribbon, sent 768 × 38) is not sent
  (`Declined::Thin`), judged from its header; a 48 × 100,000 strip was sent
  as a line of pixels. `describe::settle` drops a request left without an
  answer as `failed`, where a caller's short list of answers left it out
  without a reading.
- A picture is taken for text, and left to OCR rather than described, only
  when it *is* text: its lines of text hold half its ink or more, or cover
  0.15 of it with a quarter of its ink (a page, a letter, a screen, a form).
  A chart, a diagram or a photograph whose title, labels or legend stay
  legible lines at the size sent is described now, where the lines alone
  turned it away (nine of sixteen charts and diagrams measured), and OCR
  still reads its text. A PDF's image the router's probe takes for text is
  cut from its page and judged by the same rule, at most 64 beyond the 64
  sent. `fluree_doc_vision::texty::measure_lines` says how many lines an
  image holds and the share of its area and of its ink inside them;
  `fluree_doc_image::describe::probe_verdict` is the rule, measured with
  `examples/describe_probe.rs` on public and generated images in
  `docs/design/image-description.md`.
- Pictures are described on request: `fdoc convert --describe-images`
  (`--describe-language`) sends each picture that is not text to the
  configured model reader and places its answer, a short paragraph, after
  its figure as a `doc:Description`, with a `doc:descriptionReadings` entry
  for each answer taken or dropped. A bare image, the pictures a DOCX, an
  XLSX, a PowerPoint deck (PPTX or 97-2003), an OpenDocument file, an EPUB
  or an e-mail places, those an XPS page draws as figures, and a PDF's
  figures and images, cut from the page's render, are described; a scanned page, a picture under
  the floor a model is sent (48 × 400 pixels) or one that is text is
  not, and a picture drawn several times is sent once. One document sends at
  most 64 pictures and 32 MiB, each shrunk to 768 pixels on its long side and
  sent as a JPEG or a PNG, whichever is smaller; the prompt is
  `describe-image-v1`. Descriptions are written in English unless
  `--describe-language` (`describe::Options::language`) names a language:
  a caller that knows the document's language passes it. Without a reader configured the flag is an error that
  says so. The library makes no call: `fluree_doc_image::describe` plans the
  requests (`picture_requests`, `image_request`, `crop_request`), supplies
  the prompt and settles the answers (`settle`, `place`), through a
  `Describer` a caller implements; `fluree_doc_pdf::describe::plan` picks a
  PDF's figures, and `Analysis::figures` lists them. `ImagesRead` carries the
  readings (`descriptions`). A description does not make its page read: a
  page nothing read stays listed in `doc:unreadPages`. See
  `docs/design/image-description.md`.

- `fdoc` reaches Gemini on the Gemini API (Google AI Studio) with an API key
  as well as on Vertex AI with a service account's key: `fdoc config gemini
  --api-key-file <file>` names a file holding the key
  (`escalation.gemini.api_key_file`; the config never holds the key
  itself), or, with no
  credential file in the config, `GEMINI_API_KEY` gives it. A file the
  config names always wins over the variable, so a key set in a shell for
  other tools never moves a Vertex AI deployment onto a service with other
  terms; a config naming both files is refused, and `fdoc config gemini`
  removes the other when it sets one. The key is sent in the
  `x-goog-api-key` header, never in the URL, and replaced by `[redacted]` in
  any message that quotes it. Both services are sent the same
  `generateContent` body, which the Gemini API's pages document field for
  field (checked 2026-12-18), and a recording is held to the same 20 MB
  request. A request the service refuses now says what it said
  (`INVALID_ARGUMENT: …`), not only its status, and `--verbose` prints the
  tokens each document's requests were billed (`usageMetadata`: prompt,
  response, thinking).

- Audio and video are read (`fluree-doc-media`, `fdoc convert talk.mp3`) by
  one call to a multimodal model, the library making none: WAV, AIFF, MP3,
  AAC, FLAC, Ogg, MP4/M4A/MOV/3GP, Matroska/WebM, AVI, MPEG transport and
  program streams, FLV and ASF are recognised by their content
  (`fluree_doc_read::Kind::Media`; not a HEIF, AVIF or WebP image, a short
  text that happens to open with sync bytes, or a UTF-16 text) and their
  containers read, without decoding and against hostile lengths, for their
  duration (none where it is stated as zero; a chained Ogg file's links
  added up), tracks and codecs. `request` gives the media type Vertex AI
  lists for it (AIFF, which it lists none for, is refused), a named prompt
  and a JSON schema within Vertex's structured-output subset, and refuses a
  recording past one inline request (20 MB, base64 included), an hour of
  audio or 45 minutes of video; `place` reads the answer, dropping and
  counting in `doc:parseWarnings` each entry that does not hold (one stating
  a field twice included; an answer stating a list twice is refused), and
  puts speech (turns, by the transcript reader's `utterance_turns`), the
  text on the screen (`doc:onScreen`) and, with `--describe-shots`, each
  shot (a timed `doc:Description`) on one timeline, the reading recorded as
  a `TranscriptionReading` in `Notes::transcriptions`
  (`doc:transcriptionReadings`): a record of its own beside
  `DescriptionReading`, as one call makes a whole recording's elements and
  names no figure. `Sent` gains `duration_ms`, written `duration_ms` as
  `start_ms` and `end_ms` are, what audio and video are billed by. `fdoc`
  sends a recording to the configured Gemini model in any mode, as it has no
  other reading, or reads the answer from `--tier-results`
  (`<stem>_media.json`), which for a run of recordings alone needs no OCR
  assets; without either, or with `--no-escalate`, a recording is refused
  saying what to set, and an e-mail's recording attachment is listed as not
  converted, with why. A `media` fuzz target reads both halves.

- The element model can say what a model wrote about a picture or a stretch
  of a recording, and place more than speech in time, for the readers that
  will describe images and read audio and video. A `doc:Description`
  element (`Element::description`, `Element::describes`) holds a model's
  description of a figure or a shot: in the text projection as its own block
  at its place, with no marker, told apart by its kind, its provenance and a
  `DescriptionReading` in `Notes::descriptions` (model, prompt, what was
  sent, why an answer was dropped; a dropped one is said by
  `Notes::summary`, on stderr and in the Markdown and XHTML comment, as an
  unread page is). DoCO writes it as a `doc:Description`
  node with `doc:describes` to the figure's nodes and `doc:provenance`, and
  the readings as `doc:descriptionReadings`; Markdown as a quote labelled
  `*Description:*`; XHTML as `<p class="doc-description">`. Time is one
  `TimeSpan`, which a `Turn` holds and `Element::time` holds for what is not
  speech, with `Element::on_screen` for text shown on the screen
  (`doc:onScreen`). A turn's fields are now `turn.span.start_ms` and
  `turn.span.end_ms` (`Turn::new`); its JSON is unchanged, and so is every
  output of a document without these elements, but a media asset's JSON
  (below).
- A media asset's section titles carry their span as `time`, not as a
  `turn` with no speaker: a turn is speech. In `--format json` a section
  title's `"turn": {"start_ms": …, "end_ms": …}` is now
  `"time": {"start_ms": …, "end_ms": …}`; a consumer that took every
  element with a `turn` for speech no longer counts the titles. DoCO,
  Markdown, XHTML and the text are unchanged.
- **Output changes (XPS):** a picture on an XPS page that no crop of the
  page is cut from (one beside a page's own picture, one a page of text
  holds outside its routed regions, any on a page read as text) is a
  `doco:Figure` where it is drawn, its text its path's
  `AutomationProperties.Name` (else `HelpText`), its id
  `figure-<page>-<n>`; its image part is read whole as a DOCX picture's is
  (OCR, `--ocr-words`, `--tier-results`, a model), the text read after the
  figure, or listed in `doc:unreadImages`. Such pictures were left out
  without a word before. A page that is a picture, and a raster region of a
  page of text, are read as they were. `fdoc dev render-routed` writes
  their crops as `<stem>_m<n>.png`. `fluree_doc_xps::PageImage` gains
  `alt`; `fluree_doc_xps::place_figures` places pictures as figures with
  their `Media`.
- **Output changes (EPUB):** an image a book's page draws (`<img src>`, an
  SVG `<image>`) is a `doco:Figure` after the paragraph, list item or table
  holding it, its text its `alt`, its id `figure-0-<n>`, `n` counted through
  the book past any id a page names itself (`<figure data-figure>`); its
  image is listed as media, by the part its source names
  relative to the page, and read as a DOCX picture's is (OCR,
  `--ocr-words`, `--tier-results`, a model), the text read after the figure,
  or listed in `doc:unreadImages`. A book's images were left out before. A
  source naming anything outside the package (a URL, `file:`, a path
  climbing above its root) is a figure whose image is not in the file, never
  read; a `data:` image, or one the page hides, is no figure.
  `fluree_doc_epub::Epub` gains `media`, and `parse_package_within` reads an
  opened package; `fluree_doc_html::parse_with_images_within` reads a page
  with the images it draws.
- **Output changes (OpenDocument):** a picture in an `.odt`, `.ods` or
  `.odp` is a `doco:Figure` where it is read (after the paragraph it is
  anchored to, after the table whose cell holds it, in a slide's order, on a
  sheet by its cell), its text its description (`svg:desc`) else its title
  (`svg:title`), its id `figure-<page>-<n>`; its image is listed as media and
  read as a DOCX picture's is (OCR, `--ocr-words`, `--tier-results`, a
  model), the text read after the figure, or listed in `doc:unreadImages`.
  Pictures were left out before. A chart's or an embedded object's
  replacement image is one, and so is a picture in a text box whose text
  is not read (in a table's or a sheet's cell, among a sheet's shapes or
  in a group of them); a table's or a text box's preview image, a header's
  or footer's logo, a comment's or a slide's notes' picture is not; a
  footnote's picture is a figure with its note; a linked image is a figure
  whose image is not in the file.
  `fluree_doc_odf::parse_package_within` reads an opened package within a
  budget with its pictures (`Odf`); `fluree_doc_xlsx::GridSheet` gains
  `figures` (`GridFigure`), placed by `grid_elements`;
  `fluree_doc_ooxml::href_part` and `PartNames::href` resolve a relative
  URI reference to a part, never to anything outside the package.
- **Output changes (PPTX):** a picture on a slide (`p:pic`) is a
  `doco:Figure` where the slide places it, its text the picture's
  alternative text (`descr`, else its `title`, as a DOCX picture's) and its
  id `figure-<slide>-<n>`, `n` counted through the deck; its image is listed
  as media, as a DOCX's is: with `fdoc convert --mode ocr` (or `--ocr-words`,
  `--tier-results`, a model in `vlm` mode) the text read in it follows the
  figure, and with nothing to read it, it is listed in `doc:unreadImages`
  (`NotRead`) and in the summary of what the output is missing. A deck's
  pictures were left out before. A picture an `mc:Fallback` repeats for the
  choice it stands in for is listed once; one linked to a file outside the
  package (`r:link`) is a figure listed as not in the file; a picture filling
  a shape or a background is decoration, and not listed.
  `fluree_doc_pptx::parse_package_within` gives a deck's elements,
  information and pictures from an opened package, `read_media` and
  `read_media_head` their bytes.
- EPUB is read (`fluree-doc-epub`, `fdoc convert book.epub`): the spine's
  XHTML pages in reading order, each by the HTML reader, within the book's one
  budget; title, creators (at most 256) and dates from the package document.
  Pages of the spine that are not read (an SVG page, one the archive does not
  hold) are said in a warning, and a book whose pages are encrypted is refused
  as such. It is recognised by its `mimetype` whatever its name
  (`fluree_doc_read::Kind::Epub`), so a caller of `fluree_doc_read::read`
  reads it without a change. `fluree_doc_ooxml::Package::read_bytes_within`
  reads a part's bytes within the document's budget, as `read_within` reads
  its text.
- An `.xhtml` page is read as XML means it (`fluree_doc_html::xhtml`), and so
  are an EPUB's: `<title/>` or `<script src="…"/>` no longer takes in the rest
  of the page, a CDATA section is text, and an entity the document type
  declares is its value. A page in UTF-16 without a byte-order mark is decoded
  by its XML declaration, and one in another encoding by the one that names,
  where it has no `<meta>` charset.
- New crate `fluree-doc-read`: a file's format told from its bytes, and
  from its name or declared media type where they cannot tell (`detect`,
  `Hint`, `Kind`, `refusal`), and every format not laid out as pages read
  by its reader (`read`, `read_with`, `read_any`). It is the routing
  `fdoc convert` reads its inputs by, moved out of the CLI, so a library
  caller sends a file to the reader `fdoc` does. Records are told there
  too (`route`, `Route`): where a file goes once records are looked for,
  to the record reader, to an XML document vocabulary's, or to its kind's,
  with a reading plan given or not; the reading plan and the reading of a
  record stay the caller's. `fdoc`'s behaviour is unchanged. `Kind`,
  `Hint`, `Options`, `Reading`, `ImagesRead` and `ReadError` are
  `#[non_exhaustive]`: a hint is built by `Hint::named` and
  `with_media_type`, options by `Options::default().with_comments(…)`.
  A `ReadError` has no source (its message says its cause);
  `ReadError::limit_passed` gives the bound a document passed.
- `fluree_doc_cli::detect`, hidden and kept for the fuzz targets, is gone:
  the `detect` target calls `fluree_doc_read::detect` and `refusal`, and
  `fluree_doc_cli::dispatch` for where a file goes, the PDF reader given
  it first where no plan is given.
- Text with no byte-order mark that is not UTF-8 and declares no charset
  (plain text, CSV and TSV, SubRip, a web page without a charset) is
  decoded in the legacy encoding its text shows it is in, guessed by
  chardetng (`fluree_doc_model::charset::decode_undeclared`), rather than
  always as Windows-1252: Cyrillic, Greek, Arabic and CJK text no longer
  comes out garbled, nor Polish or Czech text of a few paragraphs. Western
  European text, Icelandic and Dutch among it, and text that shows too
  little, reads as before: another Latin alphabet is taken only where more
  of the text's words read as one of its languages' than as one Western
  language's, and Vietnamese only where three of the four letters
  Windows-1252 lacks (`ă`, `đ`, `ơ`, `ư`) show.
- Small hostile `.docx`, `.pptx`, `.xlsx`, `.xls`, `.rtf`, `.xps` and
  `.msg` files that made their reader abort or run for seconds are read, or
  refused as too large ([Limits](docs/reference/limits.md)).
- What an Outlook message holds that does not read is left out and said in
  a warning, the rest of the message read.
- An RTF comment that names no author no longer takes the author of the
  comment before it.
- An `.xls` workbook's sheets of one name are each read for itself, where
  the last was read for all.
- An `.eml` header of many parameters is read in one pass, where 80,000 of
  them, in a 949 KB file, took 13 s.
- For library callers: `fluree_doc_ooxml::relationships` and
  `Package::relationships` return a `Result`, and `PartNames::resolve`
  takes the document's `&mut Budget` and returns
  `Result<MediaSource, TooLarge>`; `fluree_doc_email::Email` has a new
  public field, `left_out`, and `parse_attachments_of` returns it beside the
  files, as a pair; `fluree_doc_ooxml::short_name` is new.
- XLSX: a number format that asks for more decimals than the 30 Excel's
  Format Cells dialog offers no longer panics the reader, or spells its
  zeros into every cell it styles. Such a format is read at 30 decimals, and
  one that pads with more than 255 integer zeros, or quotes more than 255
  characters of text on either side of its digits, at 255, the length of
  Excel's longest format code. A PPTX chart's cached values, shown through
  the same number formats, are fixed with it.
- XLSX: a percentage is rounded as the other number formats are, from the
  fifteen significant digits Excel keeps and half away from zero: `0.00%`
  shows 0.02675 as 2.68%, not the binary double's 2.67%, thirty decimals
  show no binary noise, and a negative that rounds to zero shows 0%, not
  -0%. A percent format with optional decimals (`0.##%`) or more than one
  `%` is read placeholder by placeholder where the number format reads it;
  one it does not, with a condition such as `[>0]`, shows the decimals it
  always shows. Many `%` or scaling commas no longer overflow on their
  multiplier alone, and a value a format scales past the largest double
  shows as General rather than as a wrong number.
- XLSX: a percent format keeps its literals, sections and grouping, as any
  other number format: `#,##0.00%` shows 12.345 as 1,234.50%, not
  1234.50%, `0.00%;(0.00%)` a negative in parentheses, `0.00 %` its space,
  and an accounting format's zero section its dash rather than 0%. One
  whose first section has a `%` but which the number format does not read,
  with a condition, an exponent or a fraction, is still shown as a bare
  percentage at the decimals it always shows; one whose `%` is only in a
  later section, as `[=0]?;0%`, shows as General, as before.

## 1.0.0 - 2026-12-04

The first tagged release of `fdoc` and the `fluree-doc-*` crates.

**Inputs:** PDF and XPS; DOCX, PPTX and XLSX; DOC, PPT and XLS (97–2003);
ODT, ODP and ODS; RTF; HTML; Markdown and plain text; CSV and TSV; WebVTT
and SubRip transcripts; e-mail (`.eml`, `.msg`); and images (PNG, JPEG,
TIFF).

**Outputs:** Markdown, XHTML, JSON, plain text, and a DoCO JSON-LD graph that
carries sections, table cells, character offsets, and each element's page
and bounding box.

**Three modes**, each building on the one before
([modes](https://github.com/fluree/fluree-doc-parse/blob/main/docs/getting-started/modes.md)):

- `deterministic`, the default, reads only the document itself. Nothing
  leaves the machine.
- `ocr` adds the built-in OCR engine for text set as pixels. It runs on the
  machine and needs the OCR assets
  ([the assets directory](https://github.com/fluree/fluree-doc-parse/blob/main/docs/cli/ocr.md#the-assets-directory)).
- `vlm` adds a model reader (Gemini on Vertex AI) for the pages and regions
  OCR cannot settle.

**Prebuilt binaries** for macOS on Apple silicon, Linux on x86-64 and ARM64
(glibc), and Windows on x86-64 are attached to the release, each with a
SHA-256 checksum. The OCR assets are not included in them.

The library crates are versioned 1.0.0 and are used as git dependencies.
They are not published to crates.io.
