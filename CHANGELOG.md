# Changelog

## Unreleased

- Small hostile `.docx`, `.pptx`, `.xlsx`, `.xls`, `.rtf`, `.xps` and
  `.msg` files that made their reader abort or run for seconds are read, or
  refused as too large ([Limits](docs/reference/limits.md)).
- What an Outlook message holds that does not read is left out and said in
  a warning, the rest of the message read. Its 8-bit text is read in the
  language it states where its declared code page does not read it.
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
