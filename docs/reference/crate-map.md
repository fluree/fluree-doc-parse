# Crate map

```
fluree-doc-cli          the fdoc binary
      │
      ├── fluree-doc-read     a file's format told, and the reader for it (the readers below)
      ├── fluree-doc-pdf      PDF: extraction, layout, routing, arbitration
      │      └── fluree-doc-vision  reading pixels: the OCR word format
      ├── fluree-doc-xps      XPS and OpenXPS: pages as glyphs for the PDF layout
      ├── fluree-doc-image    bare images: decoded upright, read by OCR (uses the PDF layout)
      ├── fluree-doc-markdown  Markdown reader
      ├── fluree-doc-text      plain-text reader
      ├── fluree-doc-html      HTML reader
      ├── fluree-doc-epub      EPUB reader (uses the HTML reader)
      ├── fluree-doc-docx      DOCX reader ─┐
      ├── fluree-doc-pptx      PPTX reader ─┼── fluree-doc-ooxml  the package layer they share
      ├── fluree-doc-xlsx      XLSX reader ─┘
      ├── fluree-doc-ppt       PowerPoint 97-2003 slide text
      ├── fluree-doc-doc       Word 97-2003 text, through the piece table
      ├── fluree-doc-xls       Excel 97-2003 reader (lays out with the XLSX reader)
      ├── fluree-doc-odf       OpenDocument text, sheets (with the XLSX layout), slides
      ├── fluree-doc-rtf       RTF reader
      ├── fluree-doc-csv       CSV and TSV reader
      ├── fluree-doc-transcript  WebVTT and SubRip reader
      ├── fluree-doc-email     .eml, .msg, winmail.dat and web archive reader (uses the HTML and RTF readers)
      └── fluree-doc-record    XML, JSON and AXF records (uses the transcript reader)
                │
                └── fluree-doc-model   element model + emitters (source-agnostic)
```

`fluree-doc-read` depends on every reader, and on `fluree-doc-pdf` for the
image signatures only: a PDF, an XPS document and an image are told there,
and read through the page layout by their own crates. A record is told
there too (`fluree_doc_read::route`), and read by `fluree-doc-record` with
the caller's reading plan.

Every reader depends on `fluree-doc-model`, and some on another reader for
what they hold:

- the HTML reader reads the email reader's HTML bodies and web archives,
  the EPUB reader's pages and the HTML inside Markdown;
- the RTF reader reads an Outlook message's RTF body;
- the transcript reader groups a media asset's captions into turns for
  the record reader, so that a turn is the same thing from a caption file
  and from a media asset;
- the XLSX reader lays out the sheets of the `.xls` and OpenDocument
  readers, and formats a PowerPoint chart's numbers;
- the PDF engine lays out an XPS document's pages and an image's, and the
  Markdown reader reads a model's reading of a PDF page, which is Markdown.

The three Office readers share `fluree-doc-ooxml`, the package layer under
all three formats, and so do the XPS, EPUB, `.xls` and OpenDocument readers
for their ZIP or XML.
That is the point of the split: **a Markdown or DOCX consumer never compiles
a PDF engine.** Only the DOCX and XLSX readers' `ocr` feature, which reads
their pictures with an engine, brings in `fluree-doc-image`, and with it the
PDF layout.

## The crates

| crate | contains |
|---|---|
| `fluree-doc-model` | `Element`, `Link`, `Target`, `Turn`, `Message`, `Mailbox`, `DocumentInfo`, `Attachment`, `Media` (an image placed in the flow) and `read_pictures`, the loop every container's pictures are read through, each once within a document's `Allowance`, `UnreadPage` and `UnreadImage` (what nothing read), `BBox`, `PageSize`, the Markdown/XHTML/DoCO/text emitters, merge denormalization, `outline::infer_headings` (headings shown by keyword and number); `charset::decode_undeclared`, text whose encoding nothing declares decoded in the one it most likely is in, `charset::markup_utf16`, the UTF-16 a document of markup opens in with no byte-order mark, and `charset::xml_encoding`, the encoding an XML declaration names; `budget`, what one document may make ([Limits](limits.md)), with `block_footprint` and `Budget::spend_block`, for a reader that spends what the allocator takes for each block it makes |
| `fluree-doc-markdown` | `parse(&str) -> Result<Vec<Element>, TooLarge>` |
| `fluree-doc-text` | `parse(&str) -> Result<Vec<Element>, TooLarge>`; `decode(impl Into<Vec<u8>>)`, owned UTF-8 kept without a copy; `is_markdown`; `is_xml`, an XML document told by its declaration or its first element, and `prolog_end`, where a document of markup's prolog ends |
| `fluree-doc-html` | `parse(&str) -> Result<Vec<Element>, TooLarge>`, via html5ever; `parse_with_quote_depth`, a message's body, its own images (`cid:`) as figures; `parse_with_images_within`, a book's page, each image it draws a figure by its source (`IMAGE_SOURCE`); `cid_ids`, the content ids its HTML shows; `parse_message`, both from one parse; `xhtml`, an XHTML page rewritten for it to be read as the XML it is; `Pictures`, the images the pages of a document of several draw, each page set after the others and its sources resolved, then numbered through it; `Page`, such a page parsed once, with what its tree says of the pages around it (`is_frameset`, `frames`, `links`, `base`, `target`, `has_text_outside_links`) and of itself (`info`), before it is set after the others or let go |
| `fluree-doc-ooxml` | `Package`: a `.docx`, `.pptx` or `.xlsx` opened as parts, its relationships with targets resolved to part names, its main part and core properties as the package declares them, a part read whole within the document's budget (`read_within`) or a bound (`read_capped`); `Relations` (a part's relationships by id, each found in one lookup), `PartNames` (a relationship's image, found as the format finds it), `read_media` (an image part of an opened `Package`, capped), `read_pictures` (each image once within a per-document `Allowance`), `alt_text`; `PartNames::href` and `href_part`, the part a relative URI reference names, never one outside the package |
| `fluree-doc-docx` | `parse(&[u8]) -> Result<Vec<Element>, DocxError>`; `parse_with_info` adds the core properties from the same opening, `parse_with_media` where each figure's images are, `read_pictures` each image once within a per-document `Allowance`, `read_media` one image's bytes from an opened `Package`; feature `ocr`: `parse_with_ocr`, the pictures' text read and placed after their figures |
| `fluree-doc-pptx` | `parse(&[u8]) -> Result<Vec<Element>, PptxError>`, incl. charts; `parse_with_info`; `parse_package_within` the same of an opened package with the pictures its slides place (`Media`), `read_media`/`read_media_head` their bytes |
| `fluree-doc-xlsx` | `parse(&[u8]) -> Result<Vec<Element>, XlsxError>`; `parse_with_info`; `grid_elements`, sheets another workbook format's reader read (`GridSheet`, its pictures `GridFigure`), laid out as an XLSX sheet; `parse_with_media` the pictures anchored to its cells, `read_media` one image's bytes; feature `ocr`: `parse_with_ocr`, the pictures' text read and placed after their figures |
| `fluree-doc-ppt` | `parse(&[u8]) -> Result<Vec<Element>, PptError>`: a `.ppt`'s slides through its last edit's persist directory (text, bullets as list items, tables, notes); `parse_with_media` the pictures each slide shows, `MediaReader` their bytes (`read_media` one's); `is_ppt` |
| `fluree-doc-doc` | `parse(&[u8]) -> Result<Vec<Element>, DocError>`: a `.doc`'s text, tables and notes through its piece table; `is_doc` |
| `fluree-doc-xls` | `parse(&[u8]) -> Result<Vec<Element>, XlsError>`, BIFF8 through calamine, given a workbook rewritten from the records a walk of its own checked; `parse_with_info`; `is_xls`; `parse_xlsb` and `is_xlsb`, the binary workbook, its package inflated against bounds first and its records read here |
| `fluree-doc-odf` | `parse_with_info(&[u8]) -> Result<(Vec<Element>, DocumentInfo, Format), OdfError>`: `.odt`, `.ods`, `.odp`; `Format::sniff` by the `mimetype`; `parse_package_within` the same of an opened package with the pictures its frames place (`Odf::media`), `read_media`/`read_media_head` their bytes |
| `fluree-doc-epub` | `parse(&[u8]) -> Result<Epub, EpubError>` (`elements`, `info`, and `left_out`, the pages not read, in words): the spine's (X)HTML pages in reading order, read by the HTML reader within one budget, ids run across the book; `media`, the images its pages draw, each a figure, by the part its source names; `parse_within`, and `parse_package_within` of an opened package, `read_media`/`read_media_head` their bytes; `is_epub`, by the `mimetype` |
| `fluree-doc-rtf` | `parse_with_info(&[u8]) -> Result<(Vec<Element>, DocumentInfo), RtfError>`: paragraphs, headings by outline level or style, lists, tables, notes, comments, header and footer; `is_rtf` |
| `fluree-doc-csv` | `parse(&[u8]) -> Result<Vec<Element>, CsvError>`: one table under its header row, the delimiter sniffed; `parse_with` names it; `decode`, `sniff` |
| `fluree-doc-transcript` | `parse(&[u8]) -> Result<Vec<Element>, TranscriptError>`, WebVTT or SubRip; `Format::sniff`; `caption_turns(&[Caption]) -> Vec<(Turn, String)>`, for captions handed over by a container, and `caption_turns_within(&[Caption], &mut dyn Meter) -> Result<_, Refused>`, the same asking a caller's `Meter` before every block it allocates; `utterance_turns(&[Utterance])`, turns from speech already split and timed (a model's transcript), each speaker taken as stated |
| `fluree-doc-media` | audio and video: `sniff` and `probe` (container, tracks, codecs, duration, read without decoding, every length checked), `request` (the media type, prompt and JSON schema for a multimodal model, and whether it fits one inline request), `place` (the model's answer checked and placed on one timeline: turns, text on the screen, shots as descriptions), `read`, both through a caller's `Model`; `sendable` (an AIFF of PCM rewrapped as WAV); `split` (the sound separated from a video and cut into parts without decoding, one sound track of several chosen; with a `Decoder`, a video's frames kept where its picture changes and a sound no model takes as FLAC, through `fluree-doc-ffmpeg`); `one_sound_track` (a recording written again with one sound track), `Split::place` and `read_split` (the parts' answers on one timeline); `hear`, a recording's sound decoded a window at a time (`fluree-doc-ffmpeg`), heard by a local speech engine and placed as turns that name nobody; `subtitles` (a recording's text tracks read without decoding, the one that says its speech chosen and read as turns, and a subtitle file beside it); `legible` and `merge_screen_text`, what an OCR engine read in a video's frames made texts each shown once, over the time it was seen; it makes no network call |
| `fluree-doc-ffmpeg` | an ffmpeg the user installed, never shipped, run as a bounded subprocess: `Ffmpeg::find` (a path, else `PATH`; version checked), `pcm` (a sound track as 16 kHz mono samples, streamed), `flac`, `frames` (the pictures a video changes to); `Limits`. See [Decoding recordings](../design/ffmpeg.md) |
| `fluree-doc-speech` | hearing speech on the machine: `SpeechEngine` (one stretch of 16 kHz mono samples heard into timed segments), `transcribe` (a recording of any length fed to an engine in windows, within a duration limit), `detect_language` (from its first thirty seconds of speech), `Options`; it decodes nothing: the samples come from `fluree-doc-media`; feature `whisper`: `whisper::WhisperEngine`, whisper.cpp through whisper-rs, its pinned ggml model loaded at run time. Off by default |
| `fluree-doc-email` | `parse(&[u8]) -> Result<Email, EmailError>`, `.eml`, `.msg` or `winmail.dat`: elements, document info, attachments, `media` (the images its body shows, drawn as figures), `media_bytes` and `media_attachment`, `left_out` (what an Outlook message holds that does not read); `Format::sniff`; `parse_attachments`, the attachments down through attached messages, within `AttachmentLimits`, read by a reader the caller supplies; `parse_attachments_of`, the same from a message's bytes, its body not made into elements, with what it left out; `mhtml::parse`, a web archive (`.mht`), the page a browser saved as a message, read as a page, `Archive::media` the images its pages draw, each a figure, by the part of the archive its source names, `media_bytes`/`media_head` their bytes; `mhtml::is_mhtml` |
| `fluree-doc-xps` | `parse(&[u8]) -> Result<Xps, XpsError>`: the pages as the PDF engine's `Document` (glyphs, image placements), the pictures each places (`page_image`, `read_image`, each with its alternative text), core properties; `place_figures`, pictures as figures among a page's elements with their `Media`; `reading_on_page`, an engine's words on the page; `is_xps` |
| `fluree-doc-record` | `sniff(&[u8]) -> Option<Sniffed>` (a record's `Syntax`, or a document `Vocabulary`), read up to the root; `root_name(&[u8]) -> Option<String>`, an XML file's root as written, read alike; `read_within(&[u8], &mut Budget) -> Result<Record, RecordError>`, spending the document's budget block by block, and `read(&[u8])` (within `Budget::default()`), XML, JSON or AXF (`xml`, `json`, `axf` modules); `groups`, `tables` and `root_table`: the record as a root table, a table per repeating group, a table per track, each uniquely named; `read_document(&Record, &ReadingPlan) -> Converted`: elements, title and dates, warnings; `read_document_within`, `groups_within` and `tables_within`, the same on the budget the record was read with; `record_footprint` and `groups_footprint`, what a record and a set of groups stay spent at; `default_plan` (AXF); `Match`, a kind of record; `is_null`, what a plan reads as absent; `decode_strict`, a file's text in its encoding; `values::{moment, typed}`, export dates and XSD literals |
| `fluree-doc-pdf` | extraction, the layout pipeline, the router, the arbiter |
| `fluree-doc-image` | `decode` (PNG, JPEG, TIFF, GIF, BMP, WebP, upright by EXIF, at most 128 million pixels), `header` and `upright_size` (size upright, one-bit, page count: header only), `document`, `read` and `elements`: a bare image read by an `OcrEngine` and laid out as a scanned page; `elements_from_words` the same from words already read; `read_placed` the images a document places in its flow, read one at a time, what each reading makes spent from the document's budget (`spend_reading`); `place_after_figures` puts a document's image text after its figures; `describe`, pictures described by a model on request (what is sent, the prompt, the answers settled; `DescribeVerdict`, whether a picture is described or left to OCR as text, by its OCR reading where OCR read it (`ocr_verdict`, `OcrEvidence`) else by the lines probe (`probe_verdict`), a decision apart from OCR's own) |
| `fluree-doc-vision` | `WordReading`, `OcrWord`, `Coords`: the words an OCR engine read in one image, and the `--ocr-words` sidecar format (`from_json`, `to_json`); `OcrEngine` and `Pixels`, the engine interface; `texty`, whether pixels look like text, and `texty::measure_lines`, the lines of text found and the share of the image and of its ink they hold (a measure; `lines_of_text` rules on it as before). Feature `oar`: `oar::OarEngine` (PP-OCRv6 through oar-ocr, ONNX Runtime loaded at run time) and `assets`, the checked assets directory |
| `fluree-doc-read` | `detect(&[u8], &Hint) -> Kind`, the reader a file goes to by its bytes, then its name or declared media type (`Hint`), what `fdoc convert` reads its inputs by; `refusal`, why a format no reader reads is refused; `Kind::by_name`, `Kind::by_media_type`, `EXTENSIONS`; `read`, `read_with` and `read_any`: every format not laid out as pages read into a `Reading` (elements, `Notes`, what its reader left out), the pictures placed in its flow read by an `ImagesReader` |
| `fluree-doc-cli` | argument parsing and the commands |

## Changes for library callers

The per-document budget ([Limits](limits.md), issue #6) changed these
public items before 1.0.0. Changes since are in the
[changelog](https://github.com/fluree/fluree-doc-parse/blob/main/CHANGELOG.md).

- `fluree_doc_markdown::parse` and `fluree_doc_text::parse` return
  `Result<Vec<Element>, TooLarge>`: a document past its budget is refused
  rather than made.
- `fluree_doc_html::parse`, `parse_with_quote_depth` and `parse_message`
  return a `Result` whose error is `TooLarge` (`parse_message`'s value is
  `MessageBody`); `fluree_doc_email::EmailError` has a new variant,
  `TooLarge`, for an HTML body past its budget.
- `fluree_doc_pptx::parse_chart_xml` returns
  `Result<Option<ChartData>, PptxError>`: a chart is read within a
  budget of its own, and one past it is an error, not a chart.
- `fluree_doc_ooxml::Package::read` is gone: a part read whole goes
  through `Package::read_within(part, &mut Budget)`, spent from the
  document's budget, or `Package::read_capped(part, max)`.
- `fluree_doc_ooxml::PartNames::resolve` takes the part's relationships
  as a `Relations` (new: `Relations::new(&rels)`), which finds an id in
  one lookup; it replaces `fluree_doc_ooxml::by_id`, which is gone.
- `fluree_doc_xls::XlsError` has a new variant, `Package`, for an `.xlsb`
  that is no readable zip; the enum is not `#[non_exhaustive]`, so an
  exhaustive `match` on it needs the arm.
- `fluree_doc_xlsx::CellStyle::format` is an `Arc<NumFmt>`: the cell
  styles that name a number format share it. `parse_styles` and
  `parse_shared_strings` read within a default budget, and return
  `XlsxError::TooLarge` past it.
- `fluree_doc_odf::MAX_PART_BYTES`, `MAX_TEXT_CELLS` and
  `MAX_TEXT_CELL_BYTES` are gone: an OpenDocument part and its tables are
  spent from the budget instead.
- `fluree_doc_html::MAX_DEPTH` (`usize`, 512) is new: what nests deeper is
  set beside its ancestor at that depth.
- `fluree_doc_model::budget` gains `Output` (with `element_bytes`,
  `text_cell_bytes` and `csv_cell_bytes`), `converting_to` and `output` (the output a document
  is converted to, whose costs it is counted at), `within` (a share of the
  budget, for a file read beside another), `filled_cell_bytes`,
  `filled_csv_cell_bytes`, `scaled`
  (a `const fn`), `char_cost`, `FLAT_CELL_BYTES`,
  `CSV_CELL_BYTES`, `PART_BYTES`, and `Budget::for_output`, `spend_text_cells`,
  `spend_cell_texts`, `spend_csv_cell_texts`, `spend_text_cost`, `spend_links`, `memory_left` and
  `spend_bytes`.
- `Budget::default()` is no longer always `MAX_MEMORY` at DoCO's costs:
  it reads what the thread was given, the output inside `converting_to`
  and at most the share inside `within`. A budget made outside either is
  as before.
- `fluree_doc_model::doco::Copies` has a new public field, `merged`; the
  struct is not `#[non_exhaustive]`, so a struct literal of it needs the
  field.
- Built with `cfg(fuzzing)`, as `MAX_MEMORY` and `MAX_WORK` already
  were, the public bounds that scale with the budget are a sixteenth of
  what ships (`budget::scaled`): the `MAX_*` byte, cell, glyph and pixel
  bounds of `fluree-doc-xls`, `-doc`, `-ppt`,
  `-ooxml`, `-xps`, `-image` and `-pdf`'s annotations. A shipped build is
  unchanged.
- `fluree_doc_cli::convert_attachments(email, each)` is new, for the fuzz
  targets and hidden from the docs: it hands each file an e-mail carries,
  converted, to `each` as it is made.

## Inside fluree-doc-pdf

Supported API and internals are marked; see [Using fluree-doc-parse as a Rust
library](../getting-started/rust-library.md#what-is-a-compatibility-surface).

| module | role | |
|---|---|---|
| `extract` | PDF → glyphs (private; types re-exported) | ✅ via `extract_file` |
| `document` | the layout pipeline, producing elements | ✅ |
| `doco` | graph and text projection | ✅ |
| `route` | escalation verdicts | ✅ |
| `arbiter` | model-tier contract and splicing | ✅ |
| `forms` | AcroForm fields | ✅ |
| `outline` | PDF bookmark tree | ✅ |
| `link` | link annotations and their anchors | ✅ |
| `annot` | notes left on the pages, embedded files | ✅ |
| `image` | a raster image as a one-page document | ✅ |
| `overlay` | a text-projection span → page and rectangles | ✅ |
| `render` | rasterising a page (feature `render`) | ✅ |
| `glyph` | the glyph type (private; re-exported) | internal |
| `dedup` | faux-bold removal | internal |
| `line`, `block`, `column` | lines, paragraphs, columns | internal |
| `heading`, `table`, `rule` | structure detection | internal |
| `furniture` | headers/footers/watermarks | internal |
| `text`, `geom` | text projection helpers, geometry | internal |

## Third-party

| dependency | role | licence |
|---|---|---|
| hayro | PDF parsing, interpretation, rendering | Apache-2.0 OR MIT |
| ureq, rustls | HTTPS for a configured reader | MIT OR Apache-2.0 |
| webpki-roots | the Mozilla CA set | CDLA-Permissive-2.0 |
| rsa, sha2, base64 | signing a service-account assertion | MIT OR Apache-2.0 |
| toml, toml_edit | reading and editing the config | MIT OR Apache-2.0 |
| png | encoding rendered pages | MIT OR Apache-2.0 |
| image, with gif and image-webp | decoding a bare image or a document's picture (PNG, JPEG, TIFF, GIF, BMP, WebP) | MIT OR Apache-2.0 |
| flate2 | inflating a PDF's embedded files against a bound | MIT OR Apache-2.0 |
| html5ever | spec-compliant HTML parsing | MIT OR Apache-2.0 |
| pulldown-cmark | Markdown parsing | MIT |
| quick-xml, zip | OOXML containers; quick-xml also reads XML records and AXF | MIT |
| cfb | Outlook `.msg`, Word, Excel and PowerPoint 97-2003 containers | MIT |
| calamine | Excel 97-2003 (BIFF8) cells, pinned | MIT |
| encoding_rs | email, CSV and RTF charsets; records in their declared encoding | (MIT OR Apache-2.0) AND BSD-3-Clause |
| chardetng | the encoding of text, CSV, subtitles and pages that declare none | Apache-2.0 OR MIT |
| clap | CLI | MIT OR Apache-2.0 |
| serde, serde_json | serialization; reading JSON records and reading plans | MIT OR Apache-2.0 |
| unicode-normalization | NFC, reading PDF presentation forms | MIT OR Apache-2.0 |
| memmap2 | a large recording read where it lies, not held (the CLI) | MIT OR Apache-2.0 |
| whisper-rs, whisper-rs-sys (`whisper`) | whisper.cpp 1.8.3, vendored and built from source (cmake, a C++ compiler) | Unlicense; whisper.cpp and ggml MIT |

No copyleft anywhere in the tree, every feature on — run `cargo tree
--all-features` to verify. This is a release constraint rather than a
preference: the engine is meant to be embedded in customer environments. It is
one of the reasons a recording is decoded by an [ffmpeg the user
installs](../design/ffmpeg.md), which no crate here links to and no release
holds. The per-user config directory is resolved directly rather than through
the usual crate, whose transitive `option-ext` is MPL-2.0 and would otherwise
be the only exception.

The HTTPS stack is only built into the binary; `fluree-doc-pdf` itself reaches
no network, and its `render` feature is off by default so a consumer that only
parses does not build a rasteriser.

## Not in the workspace

`spike/hayro-spike` is a standalone exploration probe with its own
dependencies, deliberately excluded from the workspace.
