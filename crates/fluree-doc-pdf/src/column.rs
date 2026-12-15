//! Column segmentation by vertical whitespace projection.
//!
//! Must run **before** line assembly. The line pass groups glyphs sharing a
//! baseline, and in a two-column layout the left and right columns share
//! baselines — so it concatenates them:
//!
//! ```text
//! "that integrates a low-resistance, high-side N-channel – TPS5430: 5.5V to 36V"
//!  └───────────── left column ─────────────┘ └──── right column ────┘
//! ```
//!
//! Raising the line-level block-gap threshold cannot fix this: that constant
//! was set from the corpus gap distribution and sits in an empty band, so
//! lowering it to catch a narrow gutter would split ordinary wide word spacing
//! everywhere. A gutter is not distinguished by being *wide* but by being
//! **empty down the page** — that is what this module measures.

#![allow(clippy::needless_range_loop)] // 2-D grid walks read clearer indexed

use crate::glyph::Glyph;

/// Width of one x-bin, in PDF units. Fine enough to locate a gutter edge
/// precisely, coarse enough to keep the projection cheap.
const BIN: f64 = 2.0;

/// A gutter must be empty across at least this fraction of the text rows it
/// spans. Not 100%: a heading or figure legitimately straddles the gutter, and
/// one such row must not veto an otherwise clean column break.
const MIN_EMPTY_ROW_FRACTION: f64 = 0.90;

/// A gutter may instead qualify by running *unbroken* across this fraction of
/// the page's text rows.
///
/// The plain emptiness test above cannot see a two-column paper with a large
/// full-width header: a title, five author lines and an affiliation set
/// across the full width leave the gutter blank in only ~85% of rows, so the
/// page reads as single-column — concatenating the two columns line by line
/// ("retaining the simplic-natural language processing (NLP)").
/// Lowering the fraction to 0.80 does find it, but also invents gutters in
/// single-column text and costs more elsewhere than it gains.
///
/// Contiguity is the property that actually distinguishes them. A real gutter
/// runs from where the columns begin to the foot of the page without a break;
/// a chance alignment of word spacing in single-column prose does not survive
/// many consecutive rows. So a run is measured, not a total.
const MIN_GUTTER_RUN_FRACTION: f64 = 0.75;

/// Minimum gutter width as a fraction of the page's text width. Below this it
/// is word spacing or a table cell boundary, not a column break.
const MIN_GUTTER_FRACTION: f64 = 0.012;

/// A page must have at least this many text rows before column detection is
/// attempted; on a sparse page any vertical band looks empty.
const MIN_ROWS: usize = 8;

/// Minimum width of a resulting column, as a fraction of the page's text width.
///
/// Without this, the whitespace between a bullet strip and its text reads as a
/// gutter down the whole page and every bullet becomes its own "column" — the
/// first thing that happened on a bulleted datasheet page. A column narrow
/// enough to hold only list markers is not a column; it is an indent.
const MIN_COLUMN_FRACTION: f64 = 0.15;

/// Row height for the occupancy grid, as a multiple of median font size.
const ROW_FACTOR: f64 = 1.0;

/// The most cells the occupancy grid may have. A page is a few hundred
/// bins by a few hundred rows; glyphs boxed across millions of units (a
/// font size or a transform no page has) would otherwise ask for a grid no
/// memory holds, and such a page is not a page of columns.
const MAX_GRID_CELLS: f64 = 16_777_216.0;

/// Most rows of the occupancy grid one glyph of a page read whole by OCR
/// fills: the height of type twice the body's size. A glyph taller than
/// that fills this much about its middle, so a display line across a
/// gutter counts as the heading [`MIN_EMPTY_ROW_FRACTION`] lets straddle
/// it, not as ten of them. The body, and headings up to twice its size,
/// fill the rows they always did.
///
/// Only OCR's glyphs: sized by their letters, an engine's boxes lay a word
/// set huge as tall as its box, where a file's glyphs report their font's
/// line. On drawn text, the rows a tall glyph fills keep a display line
/// set across a page (a catalogue's slogan, a report's large figure) from
/// being split at a gutter the page does not have.
const MAX_GLYPH_ROWS: f64 = 2.0;

/// The vertical extent `y0..y1` a glyph fills in the occupancy grid of rows
/// `row_h` tall: its own, or [`MAX_GLYPH_ROWS`] of them about its middle.
fn tall_held(y0: f64, y1: f64, row_h: f64) -> (f64, f64) {
    let most = MAX_GLYPH_ROWS * row_h;
    if y1 - y0 <= most {
        return (y0, y1);
    }
    let mid = (y0 + y1) * 0.5;
    (mid - most * 0.5, mid + most * 0.5)
}

/// An x-range holding one column's content.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    pub x0: f64,
    pub x1: f64,
}

impl Column {
    fn contains(&self, x: f64) -> bool {
        x >= self.x0 && x < self.x1
    }
}

/// The page's ink, projected onto x-bins and y-rows.
///
/// Built once and read by both the segmentation and the doubt signal, so the
/// two can never disagree about what the page looks like.
struct Projection {
    /// `occupied[bin][row]`.
    occupied: Vec<Vec<bool>>,
    /// Indices of rows holding any ink, in order.
    live: Vec<usize>,
    n_bins: usize,
    min_x: f64,
    max_x: f64,
    width: f64,
}

impl Projection {
    fn build(boxed: &[&Glyph]) -> Option<Projection> {
        if boxed.len() < 20 {
            return None;
        }
        let (min_x, max_x, min_y, max_y) = extent(boxed);
        let width = max_x - min_x;
        if width <= 0.0 {
            return None;
        }

        let mut sizes: Vec<f64> = boxed.iter().map(|g| g.font_size as f64).collect();
        sizes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let row_h = (sizes[sizes.len() / 2] * ROW_FACTOR).max(1.0);
        // Sized as floats and checked before any is allocated: a cast of a
        // size past `usize` saturates, and a grid of it cannot be made.
        let (rows_f, bins_f) = (((max_y - min_y) / row_h).ceil(), (width / BIN).ceil());
        let cells = rows_f.max(1.0) * bins_f.max(1.0);
        if cells.is_nan() || cells > MAX_GRID_CELLS {
            return None;
        }
        let n_rows = (rows_f as usize).max(1);
        if n_rows < MIN_ROWS {
            return None;
        }

        let n_bins = (bins_f as usize).max(1);
        let mut occupied = vec![vec![false; n_rows]; n_bins];
        for g in boxed {
            let b = g.bbox.unwrap();
            // A line set large is one line of the page, however many of the
            // body's rows its height would fill. Counted by its height, a
            // poster's title and the word set huge under it, both across
            // the gutter, filled 21 of the page's 78 rows there: the gutter
            // was clear down neither nine tenths of the rows nor an unbroken
            // three quarters of them, and the two columns of panels below
            // read as one, line across line.
            let (y0, y1) = if g.ocr == Some(crate::glyph::OcrSource::Page) {
                tall_held(b.y0, b.y1, row_h)
            } else {
                (b.y0, b.y1)
            };
            let r0 = (((y0 - min_y) / row_h).floor().max(0.0)) as usize;
            let r1 = (((y1 - min_y) / row_h).floor().max(0.0) as usize).min(n_rows - 1);
            let c0 = (((b.x0 - min_x) / BIN).floor().max(0.0)) as usize;
            let c1 = (((b.x1 - min_x) / BIN).ceil().max(0.0) as usize).min(n_bins);
            for c in c0..c1.max(c0 + 1) {
                if c >= n_bins {
                    break;
                }
                for r in r0..=r1 {
                    occupied[c][r] = true;
                }
            }
        }

        // Rows that hold any ink at all: blank rows must not count toward a
        // gutter's emptiness, or a page with wide vertical spacing looks
        // gutter-rich.
        let live: Vec<usize> = (0..n_rows)
            .filter(|&r| (0..n_bins).any(|c| occupied[c][r]))
            .collect();
        if live.len() < MIN_ROWS {
            return None;
        }
        Some(Projection {
            occupied,
            live,
            n_bins,
            min_x,
            max_x,
            width,
        })
    }

    /// A bin is "clear" when it is empty across nearly all live rows, or when
    /// it is empty across a long unbroken run of them.
    fn clear_bins(&self) -> Vec<bool> {
        let total = self.live.len();
        (0..self.n_bins)
            .map(|c| {
                let filled = self.live.iter().filter(|&&r| self.occupied[c][r]).count();
                if (total - filled) as f64 / total as f64 >= MIN_EMPTY_ROW_FRACTION {
                    return true;
                }
                let (mut run, mut best) = (0usize, 0usize);
                for &r in &self.live {
                    run = if self.occupied[c][r] { 0 } else { run + 1 };
                    best = best.max(run);
                }
                best as f64 / total as f64 >= MIN_GUTTER_RUN_FRACTION
            })
            .collect()
    }

    fn min_gutter_bins(&self) -> usize {
        ((self.width * MIN_GUTTER_FRACTION) / BIN).ceil().max(1.0) as usize
    }

    /// Interior runs of clear bins are gutters. Runs touching either edge are
    /// margins, not gutters.
    fn gutters(&self, clear: &[bool]) -> Vec<Gutter> {
        let min_bins = self.min_gutter_bins();
        let mut out = Vec::new();
        let mut run_start: Option<usize> = None;
        for c in 0..=self.n_bins {
            let is_clear = c < self.n_bins && clear[c];
            match (is_clear, run_start) {
                (true, None) => run_start = Some(c),
                (false, Some(s)) => {
                    let len = c - s;
                    if s > 0 && c < self.n_bins && len >= min_bins {
                        out.push(Gutter {
                            // Cut at the gutter's midpoint.
                            cut: self.min_x + (s + len / 2) as f64 * BIN,
                            bins: (s, c - 1),
                        });
                    }
                    run_start = None;
                }
                _ => {}
            }
        }
        out
    }
}

/// One gutter: where to cut, and which bins it spans.
struct Gutter {
    cut: f64,
    bins: (usize, usize),
}

impl Gutter {
    /// The longest unbroken run of live rows this gutter is clear through.
    ///
    /// This is the band over which the page is genuinely in columns. A gutter
    /// that runs the page's whole height returns every row, which is what
    /// makes the margins beside the text harmless to the caller below.
    fn band(&self, p: &Projection) -> Vec<usize> {
        let (s, e) = self.bins;
        let (mut start, mut run) = (0usize, 0usize);
        let mut best: Option<(usize, usize)> = None;
        for (i, &r) in p.live.iter().enumerate() {
            if (s..=e).any(|c| p.occupied[c][r]) {
                run = 0;
                start = i + 1;
            } else {
                run += 1;
                if best.is_none_or(|(b0, b1)| run > b1 - b0 + 1) {
                    best = Some((start, i));
                }
            }
        }
        best.map_or_else(Vec::new, |(b0, b1)| p.live[b0..=b1].to_vec())
    }
}

/// A page whose columns this segmentation cannot represent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Doubt {
    /// Columns the page-global pass found.
    pub found: usize,
    /// Further gutters visible only within an accepted gutter's own band.
    pub missed: usize,
    /// Share of the page's live rows the largest such band covers.
    pub band: f64,
}

/// Does this page hold columns the segmentation cannot see?
///
/// A page's columns need not run its whole height. A slide sets three panels
/// under a full-width title and paragraph: the gutter between panels two and
/// three clears the emptiness test because a single line overhangs it, and
/// the gutter between one and two does not, because three lines do. One
/// gutter found, one missed, and the two panels it should have separated read
/// across each other — costing both the reading order and, because the panel
/// headings fuse into one full-width line, the heading hierarchy with it.
///
/// Acting on the missed gutter does not work. Splitting there is measurably
/// worse: over the evaluation corpus it changes ten documents, six for the
/// worse and none for the better, because a band short enough to hide a
/// gutter is also short enough for a chart's axis labels to look like one — a
/// page of bar charts gains four "columns" from the spacing between its tick
/// labels. And on the very page that motivates the change, splitting alters
/// nothing: the three panels then read as a table, which is still row-major,
/// so the reading order is identical.
///
/// Reporting it works very well. These are pages whose layout this model
/// cannot represent, whichever way the guess falls, and a reader that sees
/// the whole page has no such trouble: escalating all ten lifts nine of them
/// and lowers none, two by more than 0.33. So the doubt is a routing signal,
/// not a segmentation decision.
pub fn doubt(glyphs: &[Glyph]) -> Option<Doubt> {
    let boxed: Vec<&Glyph> = glyphs
        .iter()
        .filter(|g| g.bbox.is_some() && g.is_horizontal() && !g.text.trim().is_empty())
        .collect();
    let p = Projection::build(&boxed)?;
    let clear = p.clear_bins();
    let found = p.gutters(&clear);
    if found.is_empty() {
        return None;
    }

    let (mut missed, mut band) = (0usize, 0.0f64);
    for g in &found {
        let rows = g.band(&p);
        // A band covering every live row is the whole page, and searching it
        // can find nothing the page-global pass did not.
        if rows.len() < MIN_ROWS || rows.len() == p.live.len() {
            continue;
        }
        let in_band: Vec<bool> = (0..p.n_bins)
            .map(|c| {
                let filled = rows.iter().filter(|&&r| p.occupied[c][r]).count();
                (rows.len() - filled) as f64 / rows.len() as f64 >= MIN_EMPTY_ROW_FRACTION
            })
            .collect();
        for sibling in p.gutters(&in_band) {
            if found
                .iter()
                .all(|f| (f.cut - sibling.cut).abs() > p.width * MIN_GUTTER_FRACTION)
            {
                missed += 1;
                band = band.max(rows.len() as f64 / p.live.len() as f64);
            }
        }
    }
    (missed > 0).then_some(Doubt {
        found: found.len() + 1,
        missed,
        band,
    })
}

/// Fewest segments a rank of rules must carry to be read as a column ruler.
const MIN_RULER_SEGMENTS: usize = 3;

/// Shortest segment, in PDF units. Tick marks, bullet underlines and legend
/// swatches run 8-25pt; a rule under a column heading is much longer.
const MIN_RULER_SEGMENT: f64 = 40.0;

/// Gap between segments, below which they are one rule drawn in pieces
/// rather than a rank with gutters between them.
const MIN_RULER_GAP: f64 = 4.0;

/// Share of a ruler's own span that must be rule rather than gap.
const MIN_RULER_COVERAGE: f64 = 0.70;

/// Share of the page's text width the ruler must span.
///
/// This is the condition that separates a column ruler from an equation. A
/// row of fraction bars is co-linear, evenly spaced and of similar length —
/// every other test passes — but it sits in the middle of the measure, where
/// a heading rule runs the width of the content.
const MIN_RULER_WIDTH: f64 = 0.70;

/// Widest a segment may be relative to its neighbours, and vice versa.
const RULER_LENGTH_RATIO: f64 = 0.5;

/// Most uneven the gaps may be before the rank is decoration, not a grid.
const RULER_GAP_RATIO: f64 = 3.0;

/// How far under a line's baseline, in ems of its type, a rule is that
/// line's underline: within its descenders.
pub(crate) const UNDERLINE_DEPTH: f64 = 0.5;

/// A rank of rules drawn under column headings, and the columns it states.
#[derive(Debug, Clone, PartialEq)]
pub struct Ruler {
    /// The rank's own y. The band is the run of rows around it, not
    /// everything below it — a footer crossing a gutter at the page foot
    /// must close the band, not empty it.
    pub axis: f64,
    /// Where to cut, at each gutter's midpoint.
    pub cuts: Vec<f64>,
    /// The gutters themselves, so a caller can find the rows they run clear
    /// through — the band over which these columns actually govern.
    pub gutters: Vec<(f64, f64)>,
}

/// Columns stated by a rank of rules drawn under their headings.
///
/// Decks, brochures and datasheets set panels under a rule per column. The
/// whitespace projection cannot see those panels when they occupy only part
/// of the page — a full-width title above them fills the gutters for enough
/// rows to hide them — but the geometry says exactly where they are, and it
/// is drawn rather than inferred.
///
/// Deliberately unwilling, because the same shape is drawn by things that are
/// not columns. Each test rejects a real page seen in evaluation: short
/// segments are tick marks and legend swatches, uneven gaps are decoration,
/// a rank that does not span the measure is an equation's fraction bars, and
/// a rank under one line of text that runs on through its gaps is that
/// line's links, underlined (see [`underlines_a_line`]). `glyphs` are the
/// page's inked glyphs.
pub fn ruler(
    rules: &[crate::rule::Rule],
    page: usize,
    text: (f64, f64),
    glyphs: &[&Glyph],
) -> Option<Ruler> {
    let text_width = text.1 - text.0;
    if text_width <= 0.0 {
        return None;
    }
    // Top to bottom, so of two ranks that state as many columns the higher
    // one is the ruler, on every run.
    let mut ranks: std::collections::BTreeMap<i64, (f64, Vec<(f64, f64)>)> = Default::default();
    for r in rules
        .iter()
        .filter(|r| r.page == page && r.orientation == crate::rule::Orientation::Horizontal)
    {
        let e = ranks
            .entry((r.axis_pos() / 2.0).round() as i64)
            .or_insert_with(|| (r.axis_pos(), Vec::new()));
        e.1.push((r.bbox.x0, r.bbox.x1));
    }

    let mut best: Option<Ruler> = None;
    for (_, (axis, mut segs)) in ranks {
        if segs.len() < MIN_RULER_SEGMENTS {
            continue;
        }
        segs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let lens: Vec<f64> = segs.iter().map(|(a, b)| b - a).collect();
        let gaps: Vec<f64> = segs.windows(2).map(|w| w[1].0 - w[0].1).collect();
        let (min_len, max_len) = (
            lens.iter().copied().fold(f64::MAX, f64::min),
            lens.iter().copied().fold(f64::MIN, f64::max),
        );
        let (min_gap, max_gap) = (
            gaps.iter().copied().fold(f64::MAX, f64::min),
            gaps.iter().copied().fold(f64::MIN, f64::max),
        );
        let span = segs[segs.len() - 1].1 - segs[0].0;
        if min_gap <= MIN_RULER_GAP
            || min_len < MIN_RULER_SEGMENT
            || min_len < max_len * RULER_LENGTH_RATIO
            || max_gap > min_gap * RULER_GAP_RATIO
            || lens.iter().sum::<f64>() < span * MIN_RULER_COVERAGE
            || span < text_width * MIN_RULER_WIDTH
        {
            continue;
        }
        if underlines_a_line(&segs, axis, glyphs) {
            continue;
        }
        // Cut at each gutter's midpoint, as the projection does.
        let found = Ruler {
            axis,
            cuts: segs.windows(2).map(|w| (w[0].1 + w[1].0) * 0.5).collect(),
            gutters: segs.windows(2).map(|w| (w[0].1, w[1].0)).collect(),
        };
        if best
            .as_ref()
            .is_none_or(|b| found.cuts.len() > b.cuts.len())
        {
            best = Some(found);
        }
    }
    best
}

/// Whether a rank's rules are the underlines of one line of text.
///
/// A report underlines its links, and a line citing three sources in a row,
/// `(Ma and Pender 2022b; Baum, Payea, and Steele 2009; Protopsaltis and`,
/// draws three rules under it, as long and as evenly spaced as a rank under
/// three column headings, across the measure. Read as columns, they cut the
/// page in three, and the paragraph in two at that line. What tells them
/// apart is the line itself: it runs on through every gap, which holds the
/// `; ` between two citations, where a column's gutter is clear. So a rank
/// is a line's underlines when, in each gap, a mark stands on the line the
/// rules run under (within its descenders), and that line's text goes on
/// through the gap with no space wider than an em, from before it to after
/// it. A chart's panels can set a tick label in the gap between their rules,
/// on the same baseline as the labels of the panels beside it, but those
/// are a panel apart, not a space; and a speck of another size is no
/// mark of the line.
fn underlines_a_line(segs: &[(f64, f64)], axis: f64, glyphs: &[&Glyph]) -> bool {
    // The glyphs whose descenders the rank runs through.
    let over: Vec<&Glyph> = glyphs
        .iter()
        .copied()
        .filter(|g| {
            let below = axis - g.origin.1;
            g.bbox.is_some() && below >= 0.0 && below <= UNDERLINE_DEPTH * g.font_size as f64
        })
        .collect();
    segs.windows(2).all(|w| {
        let (g0, g1) = (w[0].1, w[1].0);
        over.iter().any(|m| {
            let b = m.bbox.unwrap();
            b.x1 > g0 + 0.5 && b.x0 < g1 - 0.5 && runs_through(m, g0, g1, &over)
        })
    })
}

/// Whether the line `m` is set on runs on through the gap from `g0` to
/// `g1`: from a glyph ending within an em before the gap to one starting at
/// its far side, with no space between them wider than an em.
fn runs_through(m: &Glyph, g0: f64, g1: f64, over: &[&Glyph]) -> bool {
    let em = m.font_size as f64;
    let same_line = |g: &Glyph| {
        let size = g.font_size.max(m.font_size) as f64;
        (g.origin.1 - m.origin.1).abs() < 0.2 * size
            && g.font_size.min(m.font_size) as f64 > 0.8 * size
    };
    let mut line: Vec<(f64, f64)> = over
        .iter()
        .filter(|g| same_line(g))
        .filter_map(|g| g.bbox.map(|b| (b.x0, b.x1)))
        .collect();
    line.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some(mut reach) = line
        .iter()
        .filter(|(_, x1)| *x1 <= g0 + 0.5 && *x1 >= g0 - em)
        .map(|(_, x1)| *x1)
        .reduce(f64::max)
    else {
        return false;
    };
    for &(x0, x1) in line.iter().filter(|(_, x1)| *x1 > g0 + 0.5) {
        if x0 > reach + em {
            return false;
        }
        if x0 >= g1 - 0.5 {
            return true;
        }
        reach = reach.max(x1);
    }
    false
}

/// Detect column regions on a page. Returns a single full-width column when the
/// page is single-column, which is the common case and costs one projection.
pub fn detect(glyphs: &[Glyph]) -> Vec<Column> {
    detect_with_rules(glyphs, &[], 0)
}

/// As [`detect`], also given the page's drawn rules so a rank of heading
/// rules can state columns the whitespace projection cannot see.
pub fn detect_with_rules(
    glyphs: &[Glyph],
    rules: &[crate::rule::Rule],
    page: usize,
) -> Vec<Column> {
    let boxed: Vec<&Glyph> = glyphs
        .iter()
        .filter(|g| g.bbox.is_some() && g.is_horizontal() && !g.text.trim().is_empty())
        .collect();
    if !boxed.is_empty() {
        let (min_x, max_x, _, _) = extent(&boxed);
        if let Some(r) = ruler(rules, page, (min_x, max_x), &boxed) {
            let mut cols = Vec::with_capacity(r.cuts.len() + 1);
            let mut left = min_x;
            for c in r.cuts {
                cols.push(Column { x0: left, x1: c });
                left = c;
            }
            cols.push(Column {
                x0: left,
                x1: max_x + BIN,
            });
            return cols;
        }
    }
    let Some(p) = Projection::build(&boxed) else {
        return full_width(&boxed);
    };
    let (min_x, max_x, width) = (p.min_x, p.max_x, p.width);

    let cuts: Vec<f64> = p
        .gutters(&p.clear_bins())
        .iter()
        .filter(|g| {
            let x0 = p.min_x + g.bins.0 as f64 * BIN;
            let x1 = p.min_x + (g.bins.1 + 1) as f64 * BIN;
            !bridged(glyphs, x0, x1)
        })
        .map(|g| g.cut)
        .collect();
    if cuts.is_empty() {
        return full_width(&boxed);
    }

    let mut cols = Vec::with_capacity(cuts.len() + 1);
    let mut left = min_x;
    for c in cuts {
        cols.push(Column { x0: left, x1: c });
        left = c;
    }
    cols.push(Column {
        x0: left,
        x1: max_x + BIN,
    });

    // Fold away columns too narrow to be columns. Merging into the *following*
    // region keeps a bullet strip attached to the text it introduces.
    let min_w = width * MIN_COLUMN_FRACTION;
    let mut merged: Vec<Column> = Vec::with_capacity(cols.len());
    for c in cols {
        match merged.last_mut() {
            Some(prev) if prev.x1 - prev.x0 < min_w => prev.x1 = c.x1,
            _ => merged.push(c),
        }
    }
    // A trailing narrow column folds back into its predecessor.
    while merged.len() > 1 {
        let last = *merged.last().unwrap();
        if last.x1 - last.x0 < min_w {
            merged.pop();
            merged.last_mut().unwrap().x1 = last.x1;
        } else {
            break;
        }
    }
    if merged.len() <= 1 {
        return full_width(&boxed);
    }
    merged
}

/// Is this gutter crossed by the lines it would split, not set between two
/// columns?
///
/// A line set in a monospace face with padded spaces puts a space in the
/// same character cell on every line, and a space glyph has no ink: down
/// the page that cell is an empty stripe as wide as a gutter, and cutting
/// there slices the lines, and any heading across them, mid-word
/// (`Wrenmoor Ba` / `kehouse`). Emptiness cannot tell the stripe from a
/// gutter; the rows with ink on both sides of it can. A column's line ends
/// and the next column's starts with a jump of the pen; a padded line walks
/// across the stripe by the advances of its own space glyphs. So the
/// gutter is crossed when every row with ink on both sides of it is one
/// line (bridged by its spaces, or with ink inside the stripe), or when
/// most are and at least one is bridged.
///
/// And a gutter that would cut a word, a letter running on into the next
/// with no space or jump of the pen across it, is crossed, whatever the
/// other rows say.
///
/// Both sides are judged by vertical overlap with a row's ink, not by a
/// shared baseline: a sidebar's baselines sit a few points off the body's,
/// and by baseline alone each side of it looked one-sided.
fn bridged(glyphs: &[Glyph], x0: f64, x1: f64) -> bool {
    let mut order: Vec<&Glyph> = glyphs.iter().filter(|g| g.is_horizontal()).collect();
    order.sort_by_key(|g| g.draw_index);
    let inked = |g: &&&Glyph| g.bbox.is_some() && !g.text.trim().is_empty();

    // Rows by baseline: (baseline, ink left, ink right, font size, ink inside).
    let mut rows: Vec<(f64, bool, bool, f64, bool)> = Vec::new();
    // Each baseline's vertical extent of ink: (baseline, y0, y1).
    let mut extent: Vec<(f64, f64, f64)> = Vec::new();
    for g in order.iter().filter(inked) {
        let b = g.bbox.unwrap();
        let fs = (g.font_size as f64).max(1.0);
        let y = g.origin.1;
        let left = b.x1 <= x0 + 0.5;
        let right = b.x0 >= x1 - 0.5;
        match rows
            .iter_mut()
            .find(|r| (r.0 - y).abs() < r.3.max(fs) * 0.3)
        {
            Some(r) => {
                r.1 |= left;
                r.2 |= right;
                r.4 |= !left && !right;
            }
            None => rows.push((y, left, right, fs, !left && !right)),
        }
        match extent.iter_mut().find(|e| (e.0 - y).abs() < fs * 0.3) {
            Some(e) => {
                e.1 = e.1.min(b.y0);
                e.2 = e.2.max(b.y1);
            }
            None => extent.push((y, b.y0, b.y1)),
        }
    }
    for r in rows.iter_mut() {
        let Some(e) = extent.iter().find(|e| (e.0 - r.0).abs() < 0.01) else {
            continue;
        };
        for g in order.iter().filter(inked) {
            let b = g.bbox.unwrap();
            let overlap = b.y1.min(e.2) - b.y0.max(e.1);
            if overlap <= 0.3 * (b.y1 - b.y0).min(e.2 - e.1).max(0.1) {
                continue;
            }
            if b.x1 <= x0 + 0.5 {
                r.1 = true;
            } else if b.x0 >= x1 - 0.5 {
                r.2 = true;
            }
        }
    }
    let two_sided: Vec<f64> = rows.iter().filter(|r| r.1 && r.2).map(|r| r.0).collect();
    let occupied: Vec<f64> = rows
        .iter()
        .filter(|r| r.1 && r.2 && r.4)
        .map(|r| r.0)
        .collect();
    if two_sided.is_empty() {
        return false;
    }

    // Rows whose pen walks across the stripe through space glyphs alone.
    let mut walked: Vec<f64> = Vec::new();
    for (i, a) in order.iter().enumerate() {
        let Some(ab) = a.bbox else { continue };
        if a.text.trim().is_empty() || ab.x1 > x0 + 0.5 {
            continue;
        }
        let fs = (a.font_size as f64).max(1.0);
        let mut pen = a.origin.0 + a.advance.unwrap_or(ab.x1 - a.origin.0);
        let mut j = i + 1;
        let mut spaces = 0usize;
        while j < order.len() && order[j].text.trim().is_empty() {
            pen = order[j].origin.0 + order[j].advance.unwrap_or(0.0);
            spaces += 1;
            j += 1;
        }
        let Some(b) = order.get(j) else { continue };
        let Some(bb) = b.bbox else { continue };
        if spaces == 0 || bb.x0 < x1 - 0.5 || (b.origin.1 - a.origin.1).abs() > fs * 0.3 {
            continue;
        }
        if (b.origin.0 - pen).abs() <= fs * 0.25
            && !walked.iter().any(|y| (y - a.origin.1).abs() < fs * 0.3)
        {
            walked.push(a.origin.1);
        }
    }
    // A word the stripe would cut: a letter or figure before it, the next
    // glyph drawn a letter or figure past it, on its baseline, the pen
    // running on into it with no space between (`R-WBT FOR CONCRET` |
    // `E (cont.)`). A column's line ends and the next column's starts with
    // a jump of the pen; a word does not. Cut there, the text is garbled,
    // so one such row is enough.
    let word_cut = order.windows(2).any(|w| {
        let (a, b) = (w[0], w[1]);
        let (Some(ab), Some(bb)) = (a.bbox, b.bbox) else {
            return false;
        };
        let alnum = |g: &Glyph| g.text.chars().all(char::is_alphanumeric) && !g.text.is_empty();
        let fs = (a.font_size.max(b.font_size) as f64).max(1.0);
        let pen = a.origin.0 + a.advance.unwrap_or(ab.x1 - a.origin.0);
        alnum(a)
            && alnum(b)
            && ab.x1 <= x0 + 0.5
            && bb.x0 >= x1 - 0.5
            && (b.origin.1 - a.origin.1).abs() < fs * 0.3
            && (b.origin.0 - pen).abs() <= fs * 0.15
    });
    if word_cut {
        return true;
    }
    let crossing = two_sided
        .iter()
        .filter(|y| {
            occupied.iter().any(|o| (*o - **y).abs() < 0.01)
                || walked.iter().any(|w| (w - **y).abs() < 3.0)
        })
        .count();
    crossing == two_sided.len() || (!walked.is_empty() && crossing * 2 > two_sided.len())
}

fn extent(g: &[&Glyph]) -> (f64, f64, f64, f64) {
    let mut r = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for x in g {
        let b = x.bbox.unwrap();
        r.0 = r.0.min(b.x0);
        r.1 = r.1.max(b.x1);
        r.2 = r.2.min(b.y0);
        r.3 = r.3.max(b.y1);
    }
    r
}

fn full_width(g: &[&Glyph]) -> Vec<Column> {
    if g.is_empty() {
        return vec![Column {
            x0: 0.0,
            x1: f64::MAX,
        }];
    }
    let (x0, x1, _, _) = extent(g);
    vec![Column { x0, x1: x1 + BIN }]
}

/// Partition glyphs into columns by the centre of each glyph's box.
///
/// Rotated glyphs and outline-less spaces go to the column their position falls
/// in, so a column's glyph sequence stays complete for line assembly.
pub fn partition(glyphs: &[Glyph], cols: &[Column]) -> Vec<Vec<Glyph>> {
    partition_indices(glyphs, cols)
        .into_iter()
        .map(|part| part.into_iter().map(|i| glyphs[i].clone()).collect())
        .collect()
}

/// As [`partition`], the glyphs of each column as indices into `glyphs`.
pub fn partition_indices(glyphs: &[Glyph], cols: &[Column]) -> Vec<Vec<usize>> {
    if cols.len() <= 1 {
        return vec![(0..glyphs.len()).collect()];
    }
    let mut out = vec![Vec::new(); cols.len()];
    for (i, g) in glyphs.iter().enumerate() {
        let x = match g.bbox {
            Some(b) => (b.x0 + b.x1) * 0.5,
            None => g.origin.0,
        };
        let idx = cols
            .iter()
            .position(|c| c.contains(x))
            .unwrap_or(cols.len() - 1);
        out[idx].push(i);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::BBox;

    fn g(x: f64, y: f64, w: f64) -> Glyph {
        Glyph {
            text: "x".into(),
            bbox: Some(BBox {
                x0: x,
                y0: y,
                x1: x + w,
                y1: y + 10.0,
            }),
            page: 0,
            origin: (x, y + 10.0),
            rotation_deg: 0.0,
            font_size: 10.0,
            weight: None,
            italic: false,
            advance: None,
            draw_index: 0,
            ocr: None,
        }
    }

    /// Two columns, 40 rows, a 30pt gutter at x=250.
    fn two_column_page() -> Vec<Glyph> {
        let mut v = Vec::new();
        for row in 0..40 {
            let y = row as f64 * 12.0;
            for i in 0..20 {
                v.push(g(50.0 + i as f64 * 10.0, y, 9.0));
            }
            for i in 0..20 {
                v.push(g(280.0 + i as f64 * 10.0, y, 9.0));
            }
        }
        v
    }

    #[test]
    fn finds_a_two_column_gutter() {
        let cols = detect(&two_column_page());
        assert_eq!(cols.len(), 2, "expected two columns, got {cols:?}");
        assert!(
            cols[0].x1 > 250.0 && cols[0].x1 < 285.0,
            "cut in the gutter: {cols:?}"
        );
    }

    #[test]
    fn a_glyph_boxed_past_any_page_asks_for_no_grid() {
        // A page of text and one glyph a million million units across, as a
        // giant font size or transform draws it: no grid that wide is made,
        // and the page reads as one column.
        let mut page = two_column_page();
        let mut huge = g(50.0, 0.0, 9.0);
        huge.bbox = Some(BBox {
            x0: 50.0,
            y0: -1e12,
            x1: 1e12,
            y1: 500.0,
        });
        page.push(huge);
        assert_eq!(detect(&page).len(), 1);
        let mut nan = g(50.0, 0.0, 9.0);
        nan.bbox = Some(BBox {
            x0: f64::NAN,
            y0: 0.0,
            x1: f64::NAN,
            y1: 10.0,
        });
        page.push(nan);
        assert_eq!(detect(&page).len(), 1);
    }

    #[test]
    fn a_stripe_that_cuts_a_word_is_no_gutter() {
        // A stripe between x=200 and x=201 with ink both sides on every row,
        // the rows' lines jumping across it (each glyph drawn on its own,
        // no pen run between the two sides): a gutter.
        let mut page: Vec<Glyph> = Vec::new();
        for row in 0..10 {
            let y = row as f64 * 12.0;
            let mut a = g(190.0, y, 9.0);
            a.draw_index = row * 10;
            let mut b = g(230.0, y, 9.0);
            b.draw_index = row * 10 + 5;
            page.push(a);
            page.push(b);
        }
        assert!(!bridged(&page, 200.0, 201.0));
        // A title's word across it, the pen running from a letter on one
        // side into a letter on the other: no gutter.
        let mut t = g(191.0, 200.0, 9.0);
        t.advance = Some(10.0);
        t.draw_index = 1000;
        let mut e = g(201.0, 200.0, 9.0);
        e.draw_index = 1001;
        page.push(t);
        page.push(e);
        assert!(bridged(&page, 200.0, 201.0));
    }

    #[test]
    fn partitions_glyphs_into_the_right_columns() {
        let page = two_column_page();
        let cols = detect(&page);
        let parts = partition(&page, &cols);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].iter().all(|g| g.bbox.unwrap().x0 < 250.0));
        assert!(parts[1].iter().all(|g| g.bbox.unwrap().x0 >= 250.0));
    }

    #[test]
    fn a_bullet_strip_is_not_a_column() {
        // Markers in a narrow band at the left margin, with clear whitespace
        // between them and the text they introduce, down the whole page.
        let mut v = Vec::new();
        for row in 0..40 {
            let y = row as f64 * 12.0;
            v.push(g(50.0, y, 5.0));
            for i in 0..40 {
                v.push(g(90.0 + i as f64 * 10.0, y, 9.0));
            }
        }
        assert_eq!(detect(&v).len(), 1, "an indent is not a column break");
    }

    #[test]
    fn single_column_page_is_left_whole() {
        let mut v = Vec::new();
        for row in 0..40 {
            for i in 0..45 {
                v.push(g(50.0 + i as f64 * 10.0, row as f64 * 12.0, 9.0));
            }
        }
        assert_eq!(detect(&v).len(), 1, "must not invent a gutter");
    }

    #[test]
    fn a_heading_spanning_the_gutter_does_not_veto_it() {
        // Real pages put a full-width title above two columns; one straddling
        // row must not suppress the break.
        let mut v = two_column_page();
        for i in 0..40 {
            v.push(g(50.0 + i as f64 * 10.0, -20.0, 9.0));
        }
        assert_eq!(detect(&v).len(), 2);
    }

    #[test]
    fn a_full_width_header_does_not_hide_the_gutter() {
        // An academic paper: title, authors and affiliation set across the full
        // width, then two columns. The gutter is blank in only ~85% of rows, so
        // the plain emptiness test misses it; the run test sees it because the
        // blank rows are consecutive.
        let mut v = two_column_page();
        for row in 0..8 {
            let y = -20.0 - row as f64 * 12.0;
            for i in 0..40 {
                v.push(g(50.0 + i as f64 * 10.0, y, 9.0));
            }
        }
        let cols = detect(&v);
        assert_eq!(cols.len(), 2, "a header must not mask the gutter: {cols:?}");
    }

    #[test]
    fn a_word_set_huge_across_the_columns_is_one_row() {
        // A poster's word set twenty times the body's size across the top:
        // one line of the page, not the twenty rows its height would fill.
        let mut v = two_column_page();
        for i in 0..8 {
            let x = 50.0 + i as f64 * 50.0;
            v.push(Glyph {
                bbox: Some(BBox {
                    x0: x,
                    y0: -230.0,
                    x1: x + 50.0,
                    y1: -30.0,
                }),
                origin: (x, -70.0),
                font_size: 190.0,
                ocr: Some(crate::glyph::OcrSource::Page),
                ..g(x, 0.0, 50.0)
            });
        }
        let cols = detect(&v);
        assert_eq!(
            cols.len(),
            2,
            "a huge word must not mask the gutter: {cols:?}"
        );
        // Drawn by the file, its glyphs report their line: it fills the
        // rows its height does, as before.
        for g in v.iter_mut().filter(|g| g.font_size > 100.0) {
            g.ocr = None;
        }
        assert_eq!(detect(&v).len(), 1, "drawn display type keeps its rows");
    }

    #[test]
    fn sparse_pages_are_left_whole() {
        // Too little text to trust a projection.
        let v: Vec<Glyph> = (0..10).map(|i| g(50.0, i as f64 * 12.0, 9.0)).collect();
        assert_eq!(detect(&v).len(), 1);
    }

    /// The shape this signal exists for: a full-width header, then three
    /// panels occupying only the lower half of the page.
    ///
    /// Most header lines reach over the first gutter but stop short of the
    /// second, and the last one — the longest — crosses both. So the second
    /// gutter is blocked in a single row and clears the emptiness test, while
    /// the first is blocked in eight and clears neither test.
    fn three_panels_under_a_header() -> Vec<Glyph> {
        let mut v = Vec::new();
        for row in 0..7 {
            for i in 0..30 {
                v.push(g(50.0 + i as f64 * 10.0, 100.0 + row as f64 * 12.0, 9.0));
            }
        }
        for i in 0..45 {
            v.push(g(50.0 + i as f64 * 10.0, 184.0, 9.0));
        }
        for row in 0..14 {
            let y = 220.0 + row as f64 * 12.0;
            for x0 in [50.0, 250.0, 460.0] {
                for i in 0..12 {
                    v.push(g(x0 + i as f64 * 10.0, y, 9.0));
                }
            }
        }
        v
    }

    #[test]
    fn a_gutter_the_page_wide_test_cannot_see_is_reported() {
        let v = three_panels_under_a_header();
        // The segmentation misses it...
        assert_eq!(detect(&v).len(), 2, "the page-global pass finds one gutter");
        // ...and the doubt says so.
        let d = doubt(&v).expect("a missed gutter");
        assert_eq!(d.found, 2);
        assert!(d.missed >= 1, "{d:?}");
        assert!(d.band < 1.0, "a band, not the whole page: {d:?}");
    }

    #[test]
    fn a_clean_two_column_page_is_not_doubted() {
        // The gutter runs the full height, so its band is every row and the
        // in-band search can find nothing new.
        assert_eq!(doubt(&two_column_page()), None);
    }

    #[test]
    fn a_single_column_page_is_not_doubted() {
        let mut v = Vec::new();
        for row in 0..40 {
            for i in 0..45 {
                v.push(g(50.0 + i as f64 * 10.0, row as f64 * 12.0, 9.0));
            }
        }
        assert_eq!(doubt(&v), None, "no gutter, nothing to doubt");
    }

    fn hrule(x0: f64, x1: f64, y: f64) -> crate::rule::Rule {
        crate::rule::Rule {
            bbox: BBox {
                x0,
                y0: y,
                x1,
                y1: y + 1.0,
            },
            orientation: crate::rule::Orientation::Horizontal,
            page: 0,
        }
    }

    #[test]
    fn a_rank_of_heading_rules_states_its_columns() {
        // Five rules under five panel headings, spanning the measure.
        let rules: Vec<_> = [
            (48.0, 131.0),
            (145.0, 227.0),
            (241.0, 324.0),
            (338.0, 438.0),
            (452.0, 534.0),
        ]
        .iter()
        .map(|(a, b)| hrule(*a, *b, 309.0))
        .collect();
        let r = ruler(&rules, 0, (48.0, 566.0), &[]).expect("a column ruler");
        assert_eq!(r.cuts.len(), 4, "four gutters between five columns");
        assert_eq!(r.gutters.len(), 4);
        assert!((r.axis - 309.0).abs() < 1.0);
    }

    #[test]
    fn of_two_ranks_stating_as_many_columns_the_higher_is_the_ruler() {
        let spans = [(48.0, 131.0), (145.0, 227.0), (241.0, 324.0)];
        let rules: Vec<_> = [600.0, 309.0]
            .iter()
            .flat_map(|y| spans.iter().map(move |(a, b)| hrule(*a, *b, *y)))
            .collect();
        for _ in 0..8 {
            let r = ruler(&rules, 0, (48.0, 340.0), &[]).expect("a column ruler");
            assert!((r.axis - 309.0).abs() < 1.0);
        }
    }

    /// A glyph of `size` on the baseline `y`, from `x0` to `x1`.
    fn mark(text: &str, x0: f64, x1: f64, y: f64, size: f32) -> Glyph {
        Glyph {
            text: text.into(),
            bbox: Some(BBox {
                x0,
                y0: y - 0.7 * size as f64,
                x1,
                y1: y + 0.2 * size as f64,
            }),
            origin: (x0, y),
            font_size: size,
            ..g(x0, y, x1 - x0)
        }
    }

    /// A line's words between `from` and `to` on the baseline `y`, a glyph
    /// a word, with `; ` standing in the given gaps.
    fn citing(from: f64, to: f64, y: f64, gaps: &[(f64, f64)]) -> Vec<Glyph> {
        let mut out = Vec::new();
        let mut x = from;
        for &(g0, g1) in gaps.iter().chain([(to, to)].iter()) {
            out.push(mark("word", x, g0 - 0.2, y, 10.75));
            if g1 > g0 {
                out.push(mark(";", g0 + 0.3, g0 + 1.8, y, 10.75));
            }
            x = g1 + 0.2;
        }
        out
    }

    #[test]
    fn links_underlined_on_one_line_are_not_a_ruler() {
        // Three citations in a row, each a link underlined just under the
        // baseline, `; ` between them: the rank of a page in three columns.
        let rules: Vec<_> = [(58.0, 158.0), (165.0, 303.0), (310.0, 381.0)]
            .iter()
            .map(|(a, b)| hrule(*a, *b, 234.4))
            .collect();
        let line = citing(54.0, 381.0, 231.4, &[(158.0, 165.0), (303.0, 310.0)]);
        let glyphs: Vec<&Glyph> = line.iter().collect();
        assert_eq!(ruler(&rules, 0, (54.0, 384.0), &glyphs), None);
        // Under three headings, each over its own column, the same rank is a
        // ruler: nothing of the headings' line stands in the gaps.
        let heads = [
            mark("Approach", 60.0, 110.0, 231.4, 10.75),
            mark("Results", 170.0, 215.0, 231.4, 10.75),
            mark("Notes", 315.0, 345.0, 231.4, 10.75),
        ];
        let glyphs: Vec<&Glyph> = heads.iter().collect();
        assert!(ruler(&rules, 0, (54.0, 384.0), &glyphs).is_some());
    }

    #[test]
    fn a_charts_tick_labels_in_its_gutters_do_not_unmake_a_ruler() {
        // Three chart panels, each under its own rule, their top tick labels
        // on the rule: the middle and right panels' labels stand in the
        // gaps, on one baseline with the left panel's, a panel apart. And a
        // speck of a glyph set at a point's size in the first gap.
        let rules: Vec<_> = [(53.0, 163.0), (182.0, 271.0), (288.0, 383.0)]
            .iter()
            .map(|(a, b)| hrule(*a, *b, 410.8))
            .collect();
        let marks = [
            mark("124.5", 54.7, 72.0, 410.0, 7.1),
            mark("1", 163.6, 164.1, 410.6, 0.8),
            mark("14", 169.5, 177.0, 410.0, 7.1),
            mark("1 6", 272.0, 284.0, 410.0, 7.1),
            mark("5", 300.0, 304.0, 410.0, 7.1),
        ];
        let glyphs: Vec<&Glyph> = marks.iter().collect();
        assert!(ruler(&rules, 0, (53.0, 383.0), &glyphs).is_some());
    }

    #[test]
    fn an_equations_fraction_bars_are_not_columns() {
        // Co-linear, evenly spaced, similar length -- and mid-measure, which
        // is the only thing that separates them from a rank of heading rules.
        let rules: Vec<_> = [(270.0, 324.0), (344.0, 408.0), (430.0, 488.0)]
            .iter()
            .map(|(a, b)| hrule(*a, *b, 603.0))
            .collect();
        assert_eq!(ruler(&rules, 0, (57.0, 558.0), &[]), None);
    }

    #[test]
    fn short_marks_are_not_a_ruler() {
        // Legend swatches and bullet underlines run 8-25pt.
        let rules: Vec<_> = [
            (97.0, 105.0),
            (142.0, 150.0),
            (212.0, 220.0),
            (400.0, 408.0),
        ]
        .iter()
        .map(|(a, b)| hrule(*a, *b, 457.0))
        .collect();
        assert_eq!(ruler(&rules, 0, (43.0, 558.0), &[]), None);
    }

    #[test]
    fn one_rule_drawn_in_touching_pieces_is_not_a_ruler() {
        let rules: Vec<_> = [(48.0, 200.0), (200.0, 350.0), (350.0, 534.0)]
            .iter()
            .map(|(a, b)| hrule(*a, *b, 309.0))
            .collect();
        assert_eq!(ruler(&rules, 0, (48.0, 566.0), &[]), None);
    }
}
