# Fuzzing the readers

Every reader that takes a file's bytes has a [cargo-fuzz] target here, fed
arbitrary bytes, so a file nobody thought of is tried before a user sends
it: all but the transcript reader's. A reader may refuse any input with an error; a target fails when one
panics, aborts, hangs, runs out of memory, or returns more than one
document's budget allows (`docs/reference/limits.md`).

This directory is a workspace of its own: the main build never compiles it,
and it needs libFuzzer, which the main build does not. It builds with the
stable toolchain; only AddressSanitizer (`-s address`, below) needs a
nightly.

## Targets

| Target | Reads | Through |
| --- | --- | --- |
| `csv` | CSV, or TSV (the first byte picks) | `fluree_doc_csv::parse_with` |
| `xls` | Excel 97-2003 | `fluree_doc_xls::parse_with_info` |
| `xlsb` | Excel binary workbook | `fluree_doc_xls::parse_xlsb` |
| `doc` | Word 97-2003 | `fluree_doc_doc::parse` |
| `ppt` | PowerPoint 97-2003, and its pictures | `fluree_doc_ppt::parse_with_media`, `read_media` |
| `odf` | `.odt`, `.ods`, `.odp`, and their pictures | `fluree_doc_odf::parse_package_within`, `read_media` |
| `rtf` | RTF | `fluree_doc_rtf::parse_with_info` |
| `epub` | EPUB, and the pictures its pages draw | `fluree_doc_epub::parse`, `read_media` |
| `mhtml` | MHTML web archive, and the pictures its pages draw | `fluree_doc_email::mhtml::parse`, `media_bytes` |
| `xps` | XPS and OpenXPS, their pictures, the page analysis, the pictures as figures | `fluree_doc_xps::parse`, `read_image`, `fluree_doc_pdf::document::analyze`, `place_figures` |
| `docx` | Word, with notes and comments, and its pictures | `fluree_doc_docx::parse_with_media`, `read_media` |
| `xlsx` | Excel, and its pictures | `fluree_doc_xlsx::parse_with_media`, `read_media` |
| `pptx` | PowerPoint, and its pictures | `fluree_doc_pptx::parse_package_within`, `read_media` |
| `pdf` | PDF: outline, metadata, notes, embedded files, links; the extraction and analysis of a document of at most four pages | `convert`'s pipeline without OCR or a model |
| `html` | a web page, and an e-mail's HTML body | `fluree_doc_html::decode`, `parse`, `info`, `parse_with_quote_depth` |
| `markdown` | Markdown, as UTF-8 | `fluree_doc_markdown::parse` |
| `text` | plain text, decoded as `convert` decodes it, and read as Markdown when its markup says so | `fluree_doc_text::decode`, `is_markdown`, `parse`; `fluree_doc_markdown::parse` |
| `image` | PNG, JPEG, TIFF, GIF, BMP, WebP: the header, and the image decoded and read by a stand-in OCR engine (no models) | `fluree_doc_image::header`, `elements` |
| `media` | audio and video: the container sniffed and read (tracks, codecs, duration, which must not count more bytes than given), and the request made for it; or, after an odd first byte, a model's answer to a minute of video placed, each element timed within it and in time order, and rendered | `fluree_doc_media::sniff`, `probe_as`, `request`, `place` |
| `media_split` | a recording cut into parts and frames: its packets listed from a container that may lie about them, its sound copied out and cut into parts of two seconds at most, each of which must read back as a recording and follow the one before, and up to eight frames kept from sixteen decoded (VP8, the default decoder), in time order and a second apart at least; an AIFF rewrapped as WAV must read back as WAV; a video cut at its keyframes into segments of two seconds and 64 KB at most, each of which must read back as a recording, within its bounds, in order; its text tracks read without decoding (MP4 `tx3g` and `wvtt`, Matroska and WebM SubRip, ASS, SSA and WebVTT, zlib-compressed or header-stripped), each cue in time order, within the recording and its limits (cue count, cue size, text in all), the track chosen by the rule or any track read as turns within the recording | `fluree_doc_media::split`, `segment`, `sendable`, `subtitles` |
| `email` | `.eml`, `.msg` and `winmail.dat`, the files they carry, down through attached messages, each converted by the reader `convert` hands it to, within what the message leaves of the budget (no OCR, no model, four pages at most) | `fluree_doc_email::parse`, `fluree_doc_cli::convert_attachments` |
| `record` | an XML or JSON record or a media asset (AXF), its groups and tables, and its document by the asset's default plan or a plan reading its first fields, all on one budget of 2 to 30 times the input's size and a kilobyte (the last byte picks; the targets' default for one input in sixteen), about what a record takes to read, then the steps after reading again on a budget holding the record and up to 1.75 times the input's size and a kilobyte more (the first byte picks), so most inputs meet the limit at one step or another; a step refused must leave the budget as it found it, and a record or a set of groups kept must stay spent at its footprint | `fluree_doc_record::sniff`, `read_within`, `groups_within`, `tables_within`, `read_document_within` |
| `detect` | which reader `convert` sends a file to, by content and name (the first byte picks the name, standard input `-` among them, and whether a reading plan is given), and where it goes from there: the record reader, an XML document's, or its kind's; with no plan, a file of any name that a reader takes (a web page, delimited text, …) must go to that reader, never to the record reader, and one sent to the record reader must be one the PDF reader, given it first, refuses (asked of the PDF reader itself, opened and extracted); on standard input, what opens on an `html` or a `table` element must not go to the record reader, plan or not, and what opens like a record and holds no `<html`, `<table`, doctype or `%PDF-` must go to it, with a plan or where the PDF reader refuses it | `fluree_doc_read::detect`, `refusal`, `route`; `fluree_doc_cli::dispatch` |

Each target reads its input for one output, as `fdoc convert -f` does,
picked by the XOR of the input's bytes (`src/lib.rs`, `output_of`): DoCO
JSON-LD, the text, or Markdown, XHTML and JSON, which admit the most
table cells. A seed is read as written, and a mutation of any byte picks
another output about two times in three, so over a campaign each input is tried
at each output's costs. The reader's budget counts at that output's costs
(`fluree_doc_model::budget::converting_to`), and the target renders what it
made through that output (through every output for DoCO, whose costs are
the largest, and DoCO itself as `fdoc` writes it, a node at a time) and asserts that it stands for no more memory than one
document may take, at the same costs, the copies the output writes of a
table's cells included (for DoCO, a merged value in each cell it covers,
each cell's labels), so a reader that makes a table without spending them
fails. `cargo fuzz` builds with `--cfg fuzzing`, under which that budget is
a sixteenth of the shipped one, so an input that fills it stays quick to
run, and so are a reader's own bounds on the memory the budget does not
count (`fluree_doc_model::budget::scaled`; `docs/reference/limits.md`
lists them), so an input within them stays within the memory limit
below.

## Running

```sh
cargo install cargo-fuzz   # a prebuilt one (cargo binstall) is a musl build:
                           # add --target x86_64-unknown-linux-gnu, as CI does
cd fuzz
cargo fuzz build -O -a -s none
cargo fuzz run xls corpus/xls seeds/xls -O -a -s none -- \
    -rss_limit_mb=320 -timeout=10 -max_len=262144 -max_total_time=600
```

* `-s none` builds without AddressSanitizer: the readers are safe Rust, a
  run is several times faster without it, and it can then run under
  `ulimit -v`. To look into a crash in a dependency's `unsafe` code, run
  with the default (`-s address`), which needs a nightly:
  `rustup toolchain install nightly --profile minimal`, then
  `cargo +nightly fuzz run <target> <file> -O -a`.
* `-a` keeps debug assertions, so an arithmetic overflow panics rather than
  wrapping silently.
* `-rss_limit_mb=320`: built for fuzzing (`--cfg fuzzing`), the budget
  is a sixteenth of the shipped one (`docs/reference/limits.md`), 160 MiB.
  A target's process takes 30 to 90 MB before its input, so 320 MB leaves
  the input about 1.6 times its budget, the margin the shipped budget has
  in a 4 GB address space (2.5 GiB): a reader whose memory runs past its
  estimate by enough to abort there fails here too. A larger limit hides
  it: at 2048 MB, a reader could take twelve times what it accounts for.
* `corpus/<target>` is where libFuzzer keeps the inputs it finds (not
  committed); `seeds/<target>` is read only.
* Add `-fork=N -ignore_crashes=1 -ignore_ooms=1 -ignore_timeouts=1` to run
  N processes and carry on past a failure; `-artifact_prefix=DIR/` says
  where each failing input is written (`cargo fuzz run` uses
  `artifacts/<target>/`).

## In CI

The `fuzz` job of `.github/workflows/ci.yml` builds every target once, as
above, and runs each for 15 seconds over its seeds, one after the other,
with the same limits: about five minutes of fuzzing after the build, on
the pinned stable toolchain the other jobs use. Every target runs whatever an
earlier one found, and the job fails at the end, naming the targets that
failed, if any did: stopped at the first, a failure would hide whether the
targets after it still hold. A target list that fails, or names none, fails
the job: the loop would run nothing and pass. It
is a smoke test, not a campaign: it catches a target that no longer
builds, or a reader that fails on an input a few mutations from a seed.
What it finds is kept as the job's `fuzz-artifacts`. The same, locally:

```sh
cd fuzz
cargo fuzz build -O -a -s none
targets=$(cargo fuzz list) && [ -n "$targets" ] || { echo "no target"; false; }
failed=""
for t in $targets; do
  mkdir -p corpus/$t
  cargo fuzz run $t corpus/$t seeds/$t -O -a -s none -- \
    -rss_limit_mb=320 -timeout=10 -max_len=262144 -max_total_time=15 \
    || failed="$failed $t"
done
[ -z "$failed" ] || { echo "failed:$failed"; false; }
```

## What the fuzzer hardly reaches

libFuzzer mutates bytes, and almost never writes a valid deflate stream:
the zipped formats (`.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp`,
`.xps`, `.xlsb`) are fuzzed through what their seeds' deflated parts hold
and through parts stored uncompressed, which `-max_len` bounds. An input of
256 KiB stored holds about 15,000 paragraphs, under the fuzzing budget, so
the amplification a few kilobytes of deflate carry (a part that inflates a
thousandfold) is out of its reach. That is for the unit tests of each
reader, which build such parts in code, and for seeds that amplify within
the bound (a long label over many cells, wide spans, deep nesting), as
`seeds/html` and `seeds/markdown` hold.

## Seeds

`seeds/<target>/` holds small valid files of each format, written by
`make_seeds.py` (LibreOffice converts flat OpenDocument sources to the
office formats, Pillow writes the images; the rest it writes itself), and small hostile files from
earlier reviews. To write them again, from the repository root:

```sh
SOFFICE=/path/to/soffice uv run fuzz/make_seeds.py --extra DIR --local fuzz/corpus
```

Generated files over 64 KiB, and hostile files over 8 KiB (`--extra`), go to
the local corpus (`--local`), not to the repository.

## A crash becomes a regression test

1. Minimise it: `cargo fuzz tmin <target> artifacts/<target>/crash-… -O -a -s none`.
2. Reproduce it: `cargo fuzz run <target> <minimised file> -O -a -s none`.
3. Find the cause, and fix it in the reader.
4. Add a unit test to the reader's crate that builds the smallest input
   showing the defect in code (a few lines of XML zipped, a record
   assembled byte by byte, as the crate's tests already do), rather than
   committing the fuzzer's file: the test then says what the file is,
   and survives a change of format details the bytes would not.
5. Run the target again over its corpus to see it pass.

## Known upstream

Failures in a dependency, not fixed here, that a run may meet again:

* `image`: `attempt to multiply with overflow` in zune-jpeg 0.5.15
  (`src/bitstream.rs:400`, a block's DC prediction times its quantization
  table entry, in `i32`), on a JPEG whose DC differences add up past it.
  Only under debug assertions (`-a`): a release build wraps, as the fix
  does, and decodes a wrong pixel at worst. Two inputs of the fuzzer's,
  `crash-5ec121a7…` and `crash-d79b431c…` (768 and 765 bytes), each panic
  in 0.04 s at 35-40 MB. Upstream writes it `wrapping_mul` from
  0.5.16-rc3; the last release, 0.5.15, has it, and a pre-release is not
  one `cargo update` takes, so it waits for 0.5.16. Then: `cargo update -p
  zune-jpeg` here and at the root, run the two inputs again, and drop this
  entry.
