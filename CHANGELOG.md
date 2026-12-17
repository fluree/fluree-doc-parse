# Changelog

## Unreleased

- An XML file whose name says nothing of it (none, or an extension no reader
  takes: `.svg`, `.rss`, `.xsd`) that opens with an XML declaration or a
  first element of XML's (closed at its end: told, in a file past 128 KiB,
  by its first and last 64 KiB, which are all that is decoded,
  `fluree_doc_text::is_xml_at_ends`, so that one with no declaration whose
  prolog or first start tag runs past 64 KiB is not taken for XML), or one
  typed `application/xml` under such a name, is read as text with its tags
  (`fluree_doc_read::detect`), in the encoding its declaration names
  (`fluree_doc_text::decode`, `fluree_doc_model::charset::xml_encoding`) and
  in UTF-16 by its mark or its first tag; it went to the PDF reader, which
  refused it as a corrupt PDF. One whose root is `html` is read as a web
  page, as before. An `.xml` file, XML on standard input and a media asset
  are records', read as before (`--reading-plan`, `fluree_doc_read::route`),
  an `.xml` file and a media asset typed `application/xml` or `text/xml`
  too: an XML media type names no reader
  (`fluree_doc_read::Kind::by_media_type`), as `.xml` names none, and
  `application/xhtml+xml` makes a web page of neither, nor of an Office
  document saved as XML. An Office document saved as XML (Word 2003's, a
  flat Office package, a flat OpenDocument file) is refused by name, as
  Excel 2003's is, wherever it is named or given, `.xml`, standard input and
  an XML or XHTML type among them, each by the instruction in its prolog
  (not one a comment cites) or the name of its root in the namespace the
  root declares, whatever its prefix (a `package` or a `document` of another
  namespace is a record's or text), its start tag read to its end, within
  64 KiB; a web page Word saved, whose head holds a `<w:WordDocument>` of
  settings, is read as a page, as before, and neither a stylesheet that
  writes WordML nor a page that names `progid="Excel.Sheet"` is refused.
- An XML file read as text keeps its tags throughout
  (`fluree_doc_text::is_markdown`). Two lines of path patterns
  (`**/target/**`), taken for bold, or a link in a comment had it read as
  Markdown, which dropped the tags of some of its blocks and ran their lines
  together. A path's pattern or a power (`2**3**2`) is no longer taken for
  bold in any text.
- Text marked as UTF-8 and then marked as UTF-16 (`EF BB BF FF FE`), or
  whose first tag past the UTF-8 mark is in UTF-16, is decoded in UTF-16
  (`fluree_doc_text::decode`), as detection already read it. It was decoded
  as UTF-8: the UTF-16 mark came out as two replacement characters and every
  character past ASCII was lost. A second UTF-8 mark is still a character.
- `winmail.dat` (TNEF, `application/ms-tnef`), what Outlook sends a message
  in rich text as, is read as a `.msg` is: its header where it has one, its
  body and its attachments (`fluree_doc_email::Format::Tnef`). In an e-mail,
  `--parse-attachments` follows it for the files it holds.
- A `.msg` whose body is in compressed RTF alone is read from it
  (`fluree_doc_email::Body::Rtf`, `fluree_doc_rtf::parse_within`); it was
  read as having no body.
- An Outlook message's attachment it names and does not hold, and a body whose
  RTF does not read, are said in a warning (`Email::left_out`). A
  `winmail.dat` cut short or damaged is read as far as it goes and says what
  it does not hold, of a message attached whole in it too. A property of a
  type whose length the format does not say ends what is read of its list,
  and the rest of the list is said, not the message refused; in a recipient,
  every recipient after it is said lost with it. Of a message, with what the
  messages attached whole in it leave out, the first 20 things are said and
  the rest counted (`and 980 more`), each message attached whole named by the
  first 100 characters of its subject.
- A message attached whole in a `.msg` or a `winmail.dat` is spent from the
  message's budget as it is read, at what it comes to in the `.eml`s it is
  written into: its body, a file, or the message itself, that does not fit is
  left out, said in `Email::left_out`, before more of it is read. A message's
  own body is read before the files it carries, so what it forwards takes what
  the body leaves. An RTF body read for its text gives back what its elements
  spent once the text is made (`fluree_doc_model::budget::Budget::released`),
  and the text is spent before it is made (`fluree_doc_model::doco::text_len`,
  the length of `to_text`'s string without making it), then made in a string
  of that length (`fluree_doc_model::to_text_into`).
- GIF, BMP and WebP images are read, on their own or placed in a document,
  as PNG, JPEG and TIFF are and under the same limits (`fluree_doc_image`,
  `fluree_doc_pdf::image::Format`). Of an animated GIF the first frame is
  read, with a warning on stderr; an animated WebP is refused. The configured
  model is sent a GIF or a BMP as a PNG, of no more pixels than a page is
  rendered with (`--max-render-pixels`). What making that PNG holds, up to
  24 bytes a pixel, is charged to the document's memory (`--max-memory`)
  while it is made, and the PNG's size to the 512 MiB of images one document
  sends. A GIF or BMP logo, listed `UnsupportedFormat` until now, is listed,
  and counted on stderr, as a PNG one is. `fluree_doc_image::is_big_tiff` is
  gone: `Format::sniff` tells a BigTIFF.
- MHTML web archives are read (`fluree_doc_email::mhtml`, `fdoc convert
  page.mht`): the page a browser, Word or Excel saved in one file, by the
  HTML reader, as its `.html` would be, and a frameset's frames in its
  place. An archive used to be read as a message; it is told from one by its
  content, whatever its name (`fluree_doc_read::Kind::Mhtml`), and
  `fluree_doc_email::Format::sniff` no longer takes one for an `.eml`. Its
  page is the part `start` names, else the first HTML part no other sets in a
  frame; one in XHTML is read as XML means it, and one that holds no text is
  said to on stderr. A page, in an archive or not, whose `<meta>` declares
  `x-user-defined` is read as Windows-1252, as a browser reads it, not as
  private-use characters.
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
