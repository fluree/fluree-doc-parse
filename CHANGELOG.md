# Changelog

## Unreleased

### Fixed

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
