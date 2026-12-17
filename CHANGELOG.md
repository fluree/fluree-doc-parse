# Changelog

## Unreleased

- Small hostile `.docx`, `.pptx`, `.xlsx`, `.xls`, `.rtf`, `.xps` and
  `.msg` files that made their reader abort or run for seconds are read, or
  refused as too large ([Limits](docs/reference/limits.md)).
- What an Outlook message holds that does not read is left out and said in
  a warning, the rest of the message read. Its 8-bit text is read in the
  page of the language it states where its declared code page does not
  read it, the message's strings deciding together, and where it declares
  none. Its HTML body, where the message names no code page for it, or one
  unknown, is read in the charset its `<meta>` declares, else in the page
  its 8-bit strings are found in; where no string past ASCII tells (a
  message of Unicode strings), in the page it declares for them, or in its
  language's where that is Windows-1252; it was read as Windows-1252,
  unless valid UTF-8. Under UTF-16 the same, unless its bytes show UTF-16
  from their first character, and under US-ASCII, Latin-1 or Windows-1252
  valid UTF-8 and its `<meta>` come first. Code pages 51949 (EUC-KR) and
  38598 (Hebrew) are read.
- An HTML file, and an Outlook message's HTML body, that declares UTF-8 in
  its `<meta>` and of which UTF-8 reads next to nothing (a page in
  Windows-1252 saved under a template's `<meta charset="utf-8">`) is read as
  declaring nothing: an HTML file in Windows-1252, a message's body in the
  page its strings are found in, where most of its accented letters were
  U+FFFD; so is one of Windows-1250 whose capitals read as letters of
  another script (`ÓŁ` as `ӣ`). Only a `<meta>` tag declares a charset, the
  first that declares one known and fitting: `charset=` in a page's text, or
  in a description, declares nothing. `iso-2022-kr` and the other labels of
  the `replacement` encoding declare nothing, where they made the page one
  U+FFFD, and `x-user-defined` is read as Windows-1252.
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
  files, as a pair; `fluree_doc_ooxml::short_name` and
  `fluree_doc_html::decode_or` are new.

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
