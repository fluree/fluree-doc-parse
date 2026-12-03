# Scoreboard, and where the next points are

Start here if you are picking up accuracy work. It says where the engine
stands, how to reproduce that in about ten minutes, and which documents carry
the deficit. [`eval/TEST_PLAN.md`](https://github.com/fluree/fluree-doc-parse/blob/main/eval/TEST_PLAN.md)
remains the full record; this is the working face of it.

Measured 2026-11-23 on opendataloader-bench, 200 documents, with
`--md-links text` (links written as their words, as the reference writes
them).

## Where we stand

| # | engine | overall | NID | TEDS | MHS | s/doc |
|---|---|---|---|---|---|---|
| 1 | **fluree-doc-parse-cascade** | **0.940703** | 0.9512 | 0.9420 | 0.9012 | ~1.5¹ |
| 2 | opendataloader-hybrid | 0.906572 | 0.9337 | 0.9276 | 0.8208 | 0.463 |
| 3 | **fluree-doc-parse** (deterministic) | **0.901319** | 0.9264 | 0.8616 | 0.8402 | **~0.011**² |
| 4 | nutrient | 0.885067 | 0.9250 | 0.7081 | 0.8190 | 0.008 |
| 5 | docling | 0.881679 | 0.8984 | 0.8871 | 0.8240 | 0.762 |
| 6 | opendataloader-hybrid-hydrogen | 0.876816 | 0.9260 | 0.7958 | 0.7685 | 5.068 |
| 7 | pdf-inspector | 0.875348 | 0.9147 | 0.8141 | 0.7879 | 0.006 |
| 8 | marker | 0.860836 | 0.8897 | 0.8076 | 0.7956 | 53.932 |
| 9 | opendataloader-hybrid-helium | 0.845058 | 0.8789 | 0.8068 | 0.7549 | 8.620 |
| 10 | unstructured-hires | 0.841377 | 0.9038 | 0.5883 | 0.7486 | 3.008 |
| 11 | edgeparse | 0.836959 | 0.8938 | 0.7174 | 0.7061 | 0.036 |
| 12 | opendataloader | 0.831209 | 0.9023 | 0.4887 | 0.7395 | 0.015 |
| 13 | mineru | 0.831135 | 0.8574 | 0.8730 | 0.7430 | 5.962 |
| 14 | pymupdf4llm | 0.731621 | 0.8851 | 0.4010 | 0.4122 | 0.091 |
| 15 | unstructured | 0.685777 | 0.8818 | 0.0000 | 0.3877 | 0.077 |
| 16 | markitdown | 0.588504 | 0.8437 | 0.2729 | 0.0000 | 0.114 |
| 17 | liteparse | 0.575604 | 0.8660 | 0.0000 | 0.0000 | 1.061 |

² Warm, median of five. **The harness spawns 200 separate `fdoc` processes**,
so this number is substantially process startup and page cache, not parsing —
treat it as an upper bound on the engine and never as a profile of it. Five
warm runs measured 11.2–11.8 ms; in one process (`fdoc convert <dir> -j 1`)
the same 200 documents take 7.7 ms each. A single timing is not a
measurement: warm up, then take the median of five. This directory's own
history contains a latency "regression" that was only ever a first run, and
a real one that doubled the time: a per-letter scan over the whole page,
found by timing each build against the one before it, interleaved per
document so that the machine's load falls on both alike.

¹ The benchmark reports 0.012 s/doc for the cascade, which is only the Rust
pass reading cached model output. Honestly: 87 of 200 documents escalate,
113 never leave the Rust pass at 8 ms, the median escalated document costs
1.7 s and the worst 18.9 s. Quote ~1.5 s/document, or 51 s for the corpus at
the 6-way concurrency the runner uses.

**The deterministic engine is 0.0163 ahead of nutrient**, after weak
typography inside deterministic figure regions was demoted, split heading
fragments were coalesced, and false numbered sentences, page labels, formulas,
and chart metrics were rejected. Display labels governing lettered content
sequences are also recovered without relying on font metadata. It remains
roughly 65× faster than docling by the harness's timing.

**The scores are taken with `--md-links text`.** PDF link annotations are
read and emitted, and the ground truth — transcribed from the visible page —
carries no link markup anywhere in the corpus, so in the default Markdown
every address recovered scores as an insertion error: 21 documents, all
downward, summing to 0.40, or 0.0020 of the overall (tier 1 0.899297 against
0.901319). The adapter asks for the reference's form, so the standings
compare words with words. The full accounting, with the readings side by
side, is in [Where our output differs from the
reference](../benchmarks/where-we-differ.md). Do not drop links from the
default; they are the engine being right.

The aggregate gain still has four score-noise regressions against the preceding
commit: deterministic 015 (−0.0002) and 183 (−0.0009), and cascade 015
(−0.0002) and 183 (−0.0005). The former material inversion on 199 is resolved:
deterministic improves +0.0266 and cascade MHS now rises from 0.322 to 0.499.
Layout arbitration distinguishes explicit `Figure`/`Table`/`Chart` captions
from descriptive float titles instead of demoting both.

Survey-chart readings retain every percentage, category and legend item, but
promote an opening label followed by `N responses` into the chart's heading.
This changes only 148: cascade overall rises from 0.606 to 0.886 and MHS from
0.252 to 0.810.

## Reproduce it in ten minutes

```bash
git clone https://github.com/opendataloader-project/opendataloader-bench
cd opendataloader-bench && uv sync
cp <repo>/bench-adapter/pdf_parser_fluree.py src/
```

The adapter runs `fdoc convert <pdf> --format md --md-links text
--no-escalate`. An adapter copied before 2026-11-23 ran `fdoc md`, which
writes links inline and scores 0.0020 lower; copy it again.
`FLUREE_DOC_MD_LINKS=inline` scores the default Markdown on purpose.

Add to `src/engine_registry.py`, in both `ENGINES` and `_ENGINE_MODULES`:

```python
ENGINES          = { ..., "fluree-doc-parse": "0.1.0", "fluree-doc-parse-cascade": "0.1.0" }
_ENGINE_MODULES  = { ..., "fluree-doc-parse": "pdf_parser_fluree",
                          "fluree-doc-parse-cascade": "pdf_parser_fluree" }
```

Then, from the bench directory:

```bash
cargo build --release --manifest-path <repo>/Cargo.toml

# deterministic — this is the one to work on
FLUREE_DOC_BINARY=<repo>/target/release/fdoc \
  uv run python src/run.py --engine fluree-doc-parse --force

# the full cascade, from committed caches, no GPU and no API key; mode vlm
# builds on ocr, so it needs the OCR assets
FLUREE_DOC_BINARY=<repo>/target/release/fdoc \
FDOC_TIER_RESULTS=<repo>/eval/cascade-cache \
FDOC_OCR_MODELS=<assets>/ocr \
  uv run python src/run.py --engine fluree-doc-parse-cascade --force
```

**Run one at a time.** `run.py` writes each engine's Markdown to
`prediction/<engine>/markdown` whatever `--prediction-root` says, so two runs
at once overwrite each other, and tiers 2 and 3 share an engine name. Copy
`evaluation.json` out after each run.

**`--force` is not optional.** Without it `run.py` re-scores the markdown
already on disk instead of re-parsing, so a code change appears to do
nothing. A whole session's worth of numbers was once wrong this way.

Per-document scores land in
`prediction/<engine>/evaluation.json` under `documents[]`; the headline is
`metrics.score.overall_mean`.

## The next points are in headings

This section is the 2026-10-07 analysis, at 0.894673 and MHS 0.8172. MHS has
since risen to 0.8402, past nutrient's 0.8190, and the list below has not been
re-derived.

The deterministic engine beats nutrient on tables by a distance (TEDS 0.8616
vs 0.7081) and narrowly loses on headings (MHS 0.8172 vs 0.8190). Summed per
document against nutrient: TEDS **+6.45**, NID −0.25, MHS **−0.20**. Heading
work remains the largest quality opportunity, but no longer blocks the
deterministic lead.

Twenty documents carry it. If their MHS matched the better of nutrient and
docling on each:

| | overall | places |
|---|---|---|
| today | 0.894673 | 3rd |
| top-20 closed **halfway** | ~0.900 | 3rd, clear of nutrient |
| top-20 closed fully | ~0.907 | 2nd, just above hybrid |
| every document's MHS at best-of-three | ~0.912 | 2nd |

Closing the list would now edge hybrid. The list, worst first:

```
163  058  185  032  199  019  086  184  188  079
035  190  178  146  187  036  037  147  103  153
```

**Eleven of those twenty still over-promote.** We emit headings that are not
headings:

| doc | ours | gold | matched |
|---|---|---|---|
| 199 | 9 | 3 | 3 |
| 185 | 5 | 3 | 2 |

069's two display-word headings are now both recovered through their relation
to the lettered content below them. 032 still emits one of two. 163 and 058
emit the right number of the wrong things; 188 gets two of three right.

`heading::doubt` already measures exactly this — headings as a fraction of
elements — and fires on six documents at a 0.4 threshold. It is a good enough
signal to *route* on (see below), but blanket weak-heading demotion on those
six documents was not safe: it improved 103 and 150 while regressing 163, 180,
181, and 184. Deterministic figure containment supplied the missing
corroboration. Weak `font-size`/`bold` candidates now yield inside a figure;
outline, title, and numbering evidence survive.

Three documents (019, 062, 199) split one gold heading across two of ours —
a two-line heading emitted as two headings. A guarded same-style, aligned,
lowercase-continuation merge fixed 199 without changing any other document;
019 and 062 need different evidence.

## Dead ends — please don't re-run these

Each was implemented, measured, and reverted. Numbers are on the record so
nobody pays for them twice.

- **Column-boundary word truncation.** Real defect: `column::partition`
  assigns per glyph by centre x, so a word straddling a boundary tears in
  half. Three fixes (word-atomic, touching-only, alphanumeric-runs-only) all
  net-negative: −0.0017, −0.0017, −0.0013. The last fixed both target
  documents and still lost 18 documents to 3. `partition` sits upstream of
  lines, blocks and headings, so its blast radius exceeds the defect. A safe
  fix belongs in column *detection*, not in splitting.
- **Acting on `column::doubt`.** Detecting columns a page-global projection
  cannot see is easy and splitting there is wrong: ten documents change, six
  worse, none better, −0.0040. A band short enough to hide a gutter is short
  enough for a chart's axis tick labels to look like one. See the function's
  doc comment.
- **The heading "inversion" signal.** A label-above-statement pattern that
  reasoning said should predict bad hierarchies. Measured 0.022 against 0.028
  — no separation at all.
- **Escalating on column doubt rather than heading doubt.** Flags 22
  documents instead of 6, gains less in total, and makes five worse. Band
  coverage, missed-gutter count and line-fusion counts were all tested as
  discriminators between the documents escalation helps and hurts; all three
  overlap completely.
- **Splicing only the structure of a whole-page reading on a doubt page.**
  The page has all its text, so the idea was to keep the PDF's characters and
  take only the hierarchy from the model's reading, aligned word by word.
  Two versions: a tolerant alignment lost text on the hard pages, where the
  two readings disagree most; a strict one (same words, same counts, else
  refuse) refused most of the pages and gave back the gains the whole-page
  reading earns (1.459 over the six heading-doubt documents, five of six
  better). The model's reading replaces the doubt page whole.
- **The layout detector** (PP-DocLayoutV3 boxes, read from files). It earned
  0.908607 against a deterministic 0.901319 when it promoted missed titles,
  demoted captions and inferred grids, and added tables the grid missed.
  Measured again on main 3aacd7d, it is worth nothing: −0.00026 under the
  model readings and −0.00019 under OCR. Its last wins were two documents
  (162, 080), its losses two where it promoted a running header (199, 200).
  Its flag, its variable and its code are gone; `eval/layout-cache` keeps
  the boxes.
- **A separate table-structure model, in either role.** As the reading source
  it scores 0.892130, below the layout boxes alone did. As a corroboration veto
  over the deep reader it scores 0.927005, below not having it. It earned its
  keep against a coarser table detector; agreeing with a grid stopped being
  evidence once the grid got better. The arbiter's second-opinion slot is
  still generic, and an alignment-derived shape is the obvious thing to try in
  it — but as a new question, not as a restoration.
- **Per-face ink-weight inference in mixed-metadata documents.** Letting an
  undeclared face infer weight even when another face declares it gained
  +0.001069 deterministically, almost entirely on 069. It failed the dual
  gate: cached-cascade MHS fell from 0.8614 to 0.8582 because the new base
  heading changed arbitration. The experiment was reverted.
- **Two-dimensional heading-fragment joining.** Joining compatible uppercase
  blocks by baseline and spatial adjacency repaired 163 but no other document:
  +0.000096 deterministically, no cascade movement. The geometric decision
  surface was too large for one document's gain, so it was reverted.
- **Letting numbering evidence yield inside figures.** Numbering often labels
  chart fragments, but figure containment also covers genuine numbered
  headings in 037 and 039. Treating it like weak typography dropped
  deterministic MHS from 0.8055 to 0.7915 and was reverted.
- **Splitting every multi-line block after a numbered first line.** This
  recovered 4.3.1 in 188, but damaged 039, 058, 156, and 169; deterministic
  overall fell from 0.889103 to 0.887786. The independently measurable
  display-before-lettered-item half of the experiment was retained.
- **Treating every float-title box as neutral.** This repaired 199 but exposed
  explicit captions as headings, dropping cascade overall to 0.928974 and MHS
  to 0.8641; 058 (−0.2495) and 178 (−0.1258) carried the loss. The semantic
  split was retained with explicit `Figure`/`Table`/`Chart` captions demoted.
- **Treating every layout furniture box as a heading veto.** This improved 148
  again, but `footer`/`header` labels also overlap genuine headings. Cascade
  overall fell from 0.932297 to 0.928067 and MHS from 0.8775 to 0.8636, with
  major regressions on 107 and 156, so the veto was reverted.
- **A heading may not share its row with a block to its left.** Meant for a
  form's coded answers (`03 — Partial/Moderate assistance` beside its item),
  it also vetoed a numbered heading in a two-column paper whose left column
  had a line on the same baseline: 189 lost its only heading (MHS 0.78 → 0),
  183 and 184 fell too, −0.0013 overall. Replaced by the rule that a
  numbered title set twice in one document is a code, which is benchmark-
  neutral and reads the form.
- **Stripping a full-page background fill as page decoration.** Header and
  footer *bands* are safely stripped (nothing inside the margins is as wide
  as the page), but a slide deck's page-sized background fill is what
  corroborates its aligned tables: 183 lost three headings and its list, MHS
  0.41 → 0.26. The strip is confined to fills no taller than a fifth of the
  page.
- **Calling any cluster of page-spanning fills a text panel.** Header panels
  are strips as wide as their cluster; so is a plot's background rectangle,
  and without an aspect condition (a strip is at least four times wider than
  tall) one deck's chart (075) lost its figure and its labels read as a list,
  NID −0.0004. With the condition the change is benchmark-neutral.
- **Splitting a ruled grid at every change in vertical-rule coverage.** The
  defect was a horizontals-only key/value list borrowing the columns of the
  ruled table beneath it. Splitting at every crossed/uncrossed transition
  also cut a ruled table of contents into a table per pair of entries (044,
  NID 1.0 → 0.87). Requiring both sides to be at least two rows and the
  uncrossed run to have no columns of its own keeps the fix and loses the
  regression.

## Rules

**Pass `--force`, and re-measure *both* engines on every change.** A change to
the deterministic pass can move the cascade in the other direction: improving
the table detector's row banding gained 0.00124 deterministically and cost
0.00061 on the cascade, because the arbiter's shape rule was tuned against a
coarser grid and began keeping our table over a better reading. Neither
number alone would have shown that.

**The aggregate dual gate is necessary but not sufficient.** Compare
per-document deltas across both engines: a large deterministic gain can hide
an equal cascade loss when the improved base changes the arbiter's comparison.

**A change that moves a number updates it in the same commit, with a reason.**

**Check the cache still matches the crop set.** The splice reads a page-tier
entry unconditionally, so a cache entry the pipeline no longer generates is
still used — silently, and it inflates the score. That has now happened twice.
The check is two commands and a diff:

```bash
FDOC_ESCALATE_COLUMNS=0 fdoc dev render-routed <bench>/pdfs /tmp/crops
diff <(ls /tmp/crops/*.png | xargs -n1 basename | sed 's/\.png$//' | sort) \
     <(ls eval/cascade-cache/*.json | xargs -n1 basename | sed 's/\.json$//' \
       | grep -v '^_' | sort)
```

`FDOC_ESCALATE_COLUMNS=0` keeps a `.fdoc/config.toml` with
`escalation.on_column_doubt` on, in the working directory or above it, from
writing pages in column doubt whole in place of the crops the scored run
reads.

Empty output means every reading in the cache is one the binary asks for, and
every crop it asks for has a reading. A trigger change is what breaks this:
when a document stops escalating, its old reading stays behind and keeps
scoring.

**A cache re-read is worth ±0.13 per document.** Re-running the deep reader
over an unchanged crop set with an unchanged prompt moved 45 documents and
left the aggregate within 0.0003 — but individual documents swung by up to
0.13 in both directions. Never attribute a single document's movement to a
code change without holding the cache fixed, and never read a per-document
delta across a cache refresh as a regression.

**Negative results stay on the record**, with their numbers, here or in
TEST_PLAN. The list above is worth more than most of the code.

**Read the caveats** in [evaluation.md](evaluation.md) before quoting any of
this: TEDS covers only 42 of 200 documents and MHS 107, the corpus is 199/200
Latin script, and there is no scanned PDF in it at all (those have [a set of
their own](../benchmarks/scanned.md)).
