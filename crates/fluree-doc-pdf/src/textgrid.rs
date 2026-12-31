//! Tables without vertical rules, read from their text.
//!
//! Most tables in annual reports and journals draw no column rule at all.
//! A financial statement underlines its figures — a short rule under each
//! column of a sum, a double rule under each total — and a journal table is
//! set between three full-width rules. Read as ruling, both mislead: the
//! underlines' endpoints become column boundaries that leave out the label
//! column, and the bands between rules become rows holding a dozen lines
//! each (`426 4 | milli 438 5`). Measured on a sample of FinTabNet pages,
//! seven tables in ten were not found as tables at all; on PubTables-1M, a
//! third.
//!
//! Such a table states its structure in its text instead. Its rows are its
//! baselines, a label wrapped onto a second line excepted. Its columns are
//! the stripes of the page that its rows leave empty: figures set right and
//! labels set left start nowhere in common, but they share their gutters.
//! A label with no figures beside it names the rows under it. The header is
//! what sits above the first row of figures, and a header label that runs
//! across a gutter, or has a rule beneath it reaching across one, names
//! every column it covers.
//!
//! [`read`] reads one table from a region of the page that something else
//! has found: a grid ruled with horizontals only ([`unruled_grids`]), or a
//! run of figures nothing has claimed ([`figure_runs`]).

use crate::geom::BBox;
use crate::glyph::Glyph;
use crate::rule::{Orientation, Rule};
use crate::table::{Grid, TableLayout};

/// Gap, in font sizes, that parts two cells of a row (as in
/// `table::TABLE_CELL_GAP`); a word space is a third of this.
const CELL_GAP: f64 = 0.9;

/// Gap, in font sizes, above which two glyphs are separate words.
const WORD_GAP: f64 = 0.2;

/// Widest gap, in font sizes, between a figure and a currency sign set
/// after it as its own: a word space, breaking or not.
const SIGN_SPACE: f64 = 0.6;

/// Baseline agreement, in font sizes, for two glyphs to be on one line.
const BASELINE_TOLERANCE: f64 = 0.5;

/// Baseline agreement, in font sizes, for two glyphs to sit on the same
/// baseline: set by one line of type, or by a scan's text layer, whose word
/// boxes stand a few hundredths of the size apart.
const SAME_BASELINE: f64 = 0.05;

/// Most glyphs in a mark raised over a line: a note's number or letter, run
/// into the figure it marks where a scan's text layer reads it so (`'100`).
const MARK_GLYPHS: usize = 4;

/// Least rise, in font sizes, of a mark raised over its line: a
/// superscript's, set three tenths of the size up or more.
const MARK_RISE: f64 = 0.3;

/// Widest space, in font sizes, between two groups of one number's digits:
/// a word space is a quarter to a third of the size, a thin space a sixth.
/// Two figures set further apart than half the size are two values.
const GROUP_SPACE: f64 = 0.5;

/// Baseline distance, in font sizes, up to which a line continues the one
/// above it: a wrapped label, set at its paragraph's leading. A table's own
/// rows are set further apart, or the row beside it carries values.
const WRAP_LEADING: f64 = 1.35;

/// Baseline distance, in font sizes, up to which a line is the next one
/// under another: set at a body's leading, 1.2 to 1.5 of its size. A line
/// with a blank line between stands twice that below.
const NEXT_LINE: f64 = 1.6;

/// Vertical gap between consecutive lines, in font sizes, that ends a table.
const MAX_ROW_GAP: f64 = 2.6;

/// Widest space, in font sizes, between two words of one heading, where the
/// line was cut between them for the columns under it: a word space and the
/// letters' own side bearings.
const LABEL_SPACE: f64 = 0.7;

/// Share of the table's width a rule must run across to set off a band of
/// its rows: a section's rule, not a column group's.
const BAND_RULE_SPAN: f64 = 0.6;

/// Most words in a section's label: a band's name (`Adverse events`), not a
/// title or a note.
const SECTION_WORDS: usize = 6;

/// A section's label, by its text: a few words, no caption (`Table 5.` over
/// the next table sets off no band of this one).
fn section_label(text: &str) -> bool {
    text.split_whitespace().count() <= SECTION_WORDS && !is_caption(text)
}

/// Is the gap between two lines, `above` ending at `y0` and the next
/// starting at `y1`, one a table's rows run on across? A row gap; or, where
/// the next line is a section's label (`band` true), twice one with a rule
/// across the table, `x0..x1`, standing in it: a section band is set off by
/// a rule with a row's space on each side of it (`Withdrawal` over its rows,
/// under the rows before). Past a rule with no such label under it, the
/// table has ended: a page's foot under its last row.
fn row_gap(rules: &[Rule], x0: f64, x1: f64, y0: f64, y1: f64, fs: f64, band: bool) -> bool {
    let gap = y1 - y0;
    if gap <= fs * MAX_ROW_GAP {
        return true;
    }
    band && gap <= fs * MAX_ROW_GAP * 2.0
        && rules.iter().any(|r| {
            r.orientation == Orientation::Horizontal
                && r.axis_pos() > y0
                && r.axis_pos() < y1
                && r.bbox.x1.min(x1) - r.bbox.x0.max(x0) >= BAND_RULE_SPAN * (x1 - x0)
        })
}

/// Deepest header read.
const MAX_HEADER_LINES: usize = 5;

/// How far a stub's head set down the header may stand from the header's
/// size, as a share of it: the header's lines are set alike, a point or so
/// apart at most; a caption over a photograph beside the table is set at
/// twice their size.
const HEAD_SIZE: f64 = 0.15;

/// Text that ends a sentence, or opens what follows as prose does: a colon
/// at its end, or a full stop after a word in lower case (`and disposal.`).
/// A label's abbreviation (`No.`, `Vol.`) is no sentence's end.
fn ends_a_sentence(text: &str) -> bool {
    let t = text.trim_end();
    if t.ends_with(':') {
        return true;
    }
    t.strip_suffix('.')
        .and_then(|w| w.split_whitespace().last())
        .is_some_and(|w| w.chars().count() >= 3 && w.chars().all(|c| c.is_lowercase()))
}

/// A run of glyphs on one line, parted from its neighbours by a cell gap.
#[derive(Debug, Clone)]
struct Chunk {
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
    text: String,
    bold: bool,
    /// Indices into the page's glyphs.
    glyphs: Vec<usize>,
    /// The page's space glyphs between this chunk and the next on its line.
    trailing: Vec<usize>,
    /// Where its dot leaders, dropped from its text, ran to: the next
    /// column's edge. Its ink's end where it has none.
    reach: f64,
    /// The chunk's words, each a chunk of its own with no words, so a chunk
    /// read across a gutter can be cut where its words part.
    words: Vec<Chunk>,
}

impl Chunk {
    fn width(&self) -> f64 {
        self.x1 - self.x0
    }
}

/// One baseline's worth of chunks, left to right.
#[derive(Debug, Clone)]
pub struct Line {
    base: f64,
    fs: f64,
    y0: f64,
    y1: f64,
    chunks: Vec<Chunk>,
}

/// The space between two glyphs set one after the other: from where the
/// pen left the first to where it set the second, or between their ink,
/// whichever is less. A narrow digit's ink starts well inside its advance,
/// and a gap read from ink alone parts `0.` from `17`.
fn gap(prev: &Glyph, next: &Glyph) -> f64 {
    let (p, n) = (prev.bbox.unwrap(), next.bbox.unwrap());
    let ink = n.x0 - p.x1;
    match prev.advance {
        Some(a) if a > 0.0 => ink.min(next.origin.0 - (prev.origin.0 + a)),
        _ => ink,
    }
}

/// A figure as tables print one: digits dressed in currency, grouping,
/// signs, parentheses and percent; a dash or `n/a` standing for none.
fn is_figure(text: &str) -> bool {
    // An amount with its ISO currency code: `GBP 3.29`, `3.29 EUR`.
    let t = text.trim();
    let code = |w: &str| w.len() == 3 && w.chars().all(|c| c.is_ascii_uppercase());
    // A percent sign alone is no amount: `% RSD` names a column.
    if let Some((a, b)) = t.split_once(' ').filter(|(a, _)| *a != "%") {
        if (code(a) && !b.contains(' ') && is_figure(b))
            || (code(b) && !a.contains(' ') && is_figure(a))
        {
            return true;
        }
    }
    let s: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() {
        return false;
    }
    if s.chars()
        .all(|c| matches!(c, '—' | '–' | '-' | '‒' | '―' | '−' | '%' | '$'))
    {
        return true;
    }
    let lower = s.to_lowercase();
    if matches!(
        lower.as_str(),
        "n/a" | "na" | "nm" | "n.m." | "nd" | "nr" | "ns" | "nil" | "*" | "**" | "***" | "-/-"
    ) {
        return true;
    }
    if !s.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    // Mostly digits and the signs that dress them; no word longer than a
    // unit's two letters (`5.3 mm`, `rs8008858`, `1.2e-5`).
    let numeric = |c: char| {
        c.is_ascii_digit()
            || matches!(
                c,
                '$' | '€'
                    | '£'
                    | '¥'
                    | '%'
                    | ','
                    | '.'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '-'
                    | '+'
                    | '−'
                    | '–'
                    | '—'
                    | '/'
                    | ':'
                    | '±'
                    | '<'
                    | '>'
                    | '≤'
                    | '≥'
                    | '~'
                    | '='
                    | '×'
                    | '*'
                    | '·'
                    | '\''
                    | '’'
            )
    };
    let mut run = 0usize;
    for c in s.chars() {
        if c.is_alphabetic() {
            run += 1;
            if run > 2 {
                return false;
            }
        } else {
            run = 0;
        }
    }
    let n = s.chars().count();
    s.chars().filter(|c| numeric(*c)).count() * 10 >= n * 6
}

fn is_currency(text: &str) -> bool {
    matches!(
        text.trim(),
        "$" | "€" | "£" | "¥" | "US$" | "C$" | "A$" | "Ps." | "R$"
    )
}

pub(crate) fn is_leader(text: &str) -> bool {
    matches!(text, "." | "·" | "…" | "․" | "‥")
}

/// Fewest dots in a run read as leaders inside a line: more than an
/// ellipsis's three.
pub(crate) const LEADER_DOTS: usize = 4;

/// The dots a glyph adds to a run of leaders: none where it is no leader,
/// and the run ends.
pub(crate) fn leader_dots(text: &str) -> usize {
    match text {
        "…" => 3,
        t if is_leader(t) => 1,
        _ => 0,
    }
}

/// A run of dot leaders read along a row, glyph by glyph. Leaders are set
/// close: a dot more than a size past the run's last starts a run of its
/// own, and two columns' `..` (a table's empty values) a gutter apart are
/// no leader.
#[derive(Default)]
pub(crate) struct LeaderRun {
    dots: usize,
    end: f64,
}

impl LeaderRun {
    /// Count `g` into the run, and say how many dots ran up to it.
    pub(crate) fn step(&mut self, g: &Glyph) -> usize {
        let before = self.dots;
        match leader_dots(g.text.trim()) {
            0 => self.dots = 0,
            n => {
                let fs = g.font_size.max(1.0) as f64;
                let (x0, x1) = g.bbox.map_or((g.origin.0, g.origin.0), |b| (b.x0, b.x1));
                self.dots = if self.dots > 0 && x0 - self.end > fs {
                    n
                } else {
                    self.dots + n
                };
                self.end = x1;
            }
        }
        before
    }

    /// Whether the run holds leaders now.
    pub(crate) fn leads(&self) -> bool {
        self.dots >= LEADER_DOTS
    }
}

/// A row, left to right, that is a contents entry: its last run of dot
/// leaders runs to a page number alone (`Scientific Method Lab ....... 6`).
/// A contents list is no table, and its leaders part nothing.
pub(crate) fn contents_entry(row: &[&Glyph]) -> bool {
    let mut run = LeaderRun::default();
    let mut after: Option<usize> = None;
    for (i, g) in row.iter().enumerate() {
        if run.step(g) >= LEADER_DOTS && leader_dots(g.text.trim()) == 0 {
            after = Some(i);
        }
    }
    let Some(start) = after else {
        return false;
    };
    let page: String = row[start..]
        .iter()
        .map(|g| g.text.trim())
        .collect::<String>();
    let n = page.chars().count();
    (1..=4).contains(&n) && page.chars().all(|c| c.is_ascii_digit())
        || (1..=6).contains(&n) && page.chars().all(|c| "ivxlc".contains(c))
}

/// The runs of text `lines` set, each as its box, its words and its line's
/// size: what is set together on a line, apart from what stands a gap away
/// (the gutter between a page's columns among them).
pub(crate) fn runs(lines: &[Line]) -> Vec<crate::table::TextRun> {
    lines
        .iter()
        .flat_map(|l| {
            l.chunks.iter().map(move |c| crate::table::TextRun {
                bbox: BBox {
                    x0: c.x0,
                    y0: c.y0,
                    x1: c.x1,
                    y1: c.y1,
                },
                text: c.text.clone(),
                size: l.fs,
            })
        })
        .collect()
}

/// The page's lines, each cut into chunks, with dot leaders dropped and a
/// currency sign set apart from its figure taken back in to it.
pub fn lines(glyphs: &[Glyph]) -> Vec<Line> {
    lines_where(glyphs, |_| true)
}

/// The most lines a row ruled off on its own sets a cell on.
const MAX_CELL_LINES: usize = 8;

/// A page's `lines` ([`lines`]) with each row a table rules off read as one
/// line, where its cells are centred between the rules: a journal's table
/// ruled under every row, `285.04 –` over `529.36` in one column and the
/// row's label and other values level with the gap between the two. Read a
/// line at a time, each such row was three.
///
/// The rules are a stack: four or more of one extent, one under the next,
/// no vertical among them. A band between two of them is one row where:
///
/// - it holds three cells or more, runs of text parted by columns no line
///   of the band inks;
/// - each cell's lines are a paragraph's leading apart, and centred on one
///   height, the band's cells all on the same;
/// - a cell takes two lines or more, and those that take the most are half
///   of the cells at most. Rows grouped between rules, a label
///   centred beside them, set most of their columns a line to a row;
/// - no cell sets a whole figure over another, or a citation over another:
///   those are two rows' values;
/// - no rule runs part of the way across it: that parts rows beside a cell
///   that spans them.
///
/// And two bands of the stack or more are so set.
pub fn rows_between_rules(glyphs: &[Glyph], lines: Vec<Line>, rules: &[Rule]) -> Vec<Line> {
    let mut out = lines;
    for (lo, hi, ys) in rule_stacks(rules) {
        let within = BBox {
            x0: lo,
            y0: ys[0],
            x1: hi,
            y1: ys[ys.len() - 1],
        };
        if has_vertical(rules, &within) {
            continue;
        }
        let rows: Vec<(Vec<usize>, Line)> = ys
            .windows(2)
            .filter_map(|w| {
                let parted = rules.iter().any(|r| {
                    r.orientation == Orientation::Horizontal
                        && r.axis_pos() > w[0] + 1.5
                        && r.axis_pos() < w[1] - 1.5
                        && r.bbox.x1.min(hi) - r.bbox.x0.max(lo) > (hi - lo) * 0.2
                });
                if parted {
                    return None;
                }
                let held: Vec<usize> = (0..out.len())
                    .filter(|&i| out[i].base > w[0] && out[i].base < w[1])
                    .filter(|&i| out[i].chunks.iter().any(|c| c.x1 > lo && c.x0 < hi))
                    .collect();
                let ls: Vec<&Line> = held.iter().map(|&i| &out[i]).collect();
                centred_row(glyphs, &ls, lo, hi).map(|l| (held, l))
            })
            .collect();
        if rows.len() < 2 {
            continue;
        }
        let gone: Vec<usize> = rows
            .iter()
            .flat_map(|(held, _)| held.iter().copied())
            .collect();
        let mut at = 0;
        out.retain(|_| {
            at += 1;
            !gone.contains(&(at - 1))
        });
        out.extend(rows.into_iter().map(|(_, l)| l));
        out.sort_by(|a, b| a.base.total_cmp(&b.base));
    }
    out
}

/// The stacks of a page's horizontal rules: four or more of one extent, each
/// with that extent and the rules' heights, top down. A rule drawn a cell
/// at a time is one where its pieces touch.
fn rule_stacks(rules: &[Rule]) -> Vec<(f64, f64, Vec<f64>)> {
    let mut hs: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.orientation == Orientation::Horizontal)
        .collect();
    hs.sort_by(|a, b| {
        a.axis_pos()
            .total_cmp(&b.axis_pos())
            .then(a.bbox.x0.total_cmp(&b.bbox.x0))
    });
    let mut levels: Vec<(f64, Vec<(f64, f64)>)> = Vec::new();
    for r in hs {
        match levels.last_mut() {
            Some((axis, pieces)) if r.axis_pos() - *axis <= 1.0 => {
                pieces.push((r.bbox.x0, r.bbox.x1))
            }
            _ => levels.push((r.axis_pos(), vec![(r.bbox.x0, r.bbox.x1)])),
        }
    }
    let mut stacks: Vec<(f64, f64, Vec<f64>)> = Vec::new();
    for (axis, mut pieces) in levels {
        pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut whole: Vec<(f64, f64)> = Vec::new();
        for (a, b) in pieces {
            match whole.last_mut() {
                Some((_, hi)) if a <= *hi + 1.0 => *hi = hi.max(b),
                _ => whole.push((a, b)),
            }
        }
        for (a, b) in whole {
            let same =
                |s: &&mut (f64, f64, Vec<f64>)| (s.0 - a).abs() <= 1.0 && (s.1 - b).abs() <= 1.0;
            match stacks.iter_mut().find(same) {
                Some(s) => s.2.push(axis),
                None => stacks.push((a, b, vec![axis])),
            }
        }
    }
    stacks.retain(|s| s.2.len() >= 4);
    stacks
}

/// A number that is whole as it stands: `285.04`, `-1.2`, `<0.1`. Not one a
/// line ends or starts in the middle of (`285.04 –`, `– 0.4547`), one in
/// brackets (its spread), or a formula.
fn is_whole_figure(t: &str) -> bool {
    let t = t.trim();
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    is_figure(t)
        && digit(
            t.trim_start_matches(['-', '−', '–', '+', '<', '>', '≤', '≥'])
                .chars()
                .next(),
        )
        && digit(t.trim_end_matches(['*', '%']).chars().last())
        && !t.chars().any(char::is_alphabetic)
}

/// A citation whole on its line: `[57]`, `[62–66]`.
fn is_citation(t: &str) -> bool {
    let t = t.trim();
    t.strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .is_some_and(|t| {
            t.contains(|c: char| c.is_ascii_digit())
                && !t.contains(|c: char| c.is_alphabetic() || matches!(c, '[' | ']'))
        })
}

/// The lines `ls` of one ruled band, `lo` to `hi` across, as the one line
/// their cells make ([`rows_between_rules`]), or `None` where they are not
/// one row. A piece's own baseline is its height: two cells' lines less
/// than a line apart can stand in one of the page's.
fn centred_row(glyphs: &[Glyph], ls: &[&Line], lo: f64, hi: f64) -> Option<Line> {
    let mut pieces: Vec<(f64, &Chunk)> = Vec::new();
    for c in ls.iter().flat_map(|l| l.chunks.iter()) {
        if c.x0 < lo - 2.0 || c.x1 > hi + 2.0 {
            return None;
        }
        pieces.push((glyphs.get(*c.glyphs.first()?)?.origin.1, c));
    }
    let fs = ls.iter().map(|l| l.fs).fold(0.0, f64::max).max(1.0);
    // The cells: the band's text over one stretch, a line to each height.
    pieces.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
    type Cell<'a> = Vec<(f64, Vec<&'a Chunk>)>;
    let mut cells: Vec<(f64, Cell)> = Vec::new();
    for (base, c) in pieces {
        // A sign drawn apart from the number before it on its line (`61.20 –`)
        // is of that number's cell.
        let sign = || {
            c.text
                .trim()
                .chars()
                .all(|ch| matches!(ch, '-' | '–' | '−' | '±' | '=' | '+'))
        };
        let carries_on = cells.last().is_some_and(|(x1, held)| {
            c.x0 < *x1
                || (sign()
                    && c.x0 - *x1 < fs
                    && held.iter().any(|(b, line)| {
                        (b - base).abs() <= fs * 0.3
                            && line.iter().any(|p| p.x1 < c.x0 && is_figure(&p.text))
                    }))
        });
        if !carries_on {
            cells.push((c.x1, Vec::new()));
        }
        let (x1, held) = cells.last_mut()?;
        *x1 = x1.max(c.x1);
        match held.iter_mut().find(|(b, _)| (b - base).abs() <= fs * 0.3) {
            Some((_, line)) => line.push(c),
            None => held.push((base, vec![c])),
        }
    }
    if cells.len() < 3 {
        return None;
    }
    let mut heights: Vec<f64> = Vec::new();
    for (_, held) in cells.iter_mut() {
        held.sort_by(|a, b| a.0.total_cmp(&b.0));
        let whole =
            |l: &[&Chunk]| matches!(l, [c] if is_whole_figure(&c.text) || is_citation(&c.text));
        if held.len() > MAX_CELL_LINES
            || held
                .windows(2)
                .any(|w| w[1].0 - w[0].0 > fs * WRAP_LEADING || (whole(&w[0].1) && whole(&w[1].1)))
        {
            return None;
        }
        heights.push((held[0].0 + held[held.len() - 1].0) / 2.0);
    }
    let mut sorted = heights.clone();
    sorted.sort_by(f64::total_cmp);
    let base = sorted[sorted.len() / 2];
    let most = cells.iter().map(|(_, held)| held.len()).max()?;
    let tallest = cells.iter().filter(|(_, held)| held.len() == most).count();
    if most < 2 || tallest * 2 > cells.len() || heights.iter().any(|h| (h - base).abs() > fs * 0.35)
    {
        return None;
    }
    let mut chunks: Vec<Chunk> = Vec::new();
    for (_, held) in &cells {
        let mut parts = held.iter().flat_map(|(_, line)| line.iter());
        if held.len() == 1 {
            chunks.extend(parts.map(|c| (*c).clone()));
            continue;
        }
        let mut whole = (*parts.next()?).clone();
        for c in parts {
            whole.text = format!("{} {}", whole.text.trim_end(), c.text.trim_start());
            whole.glyphs.extend(&c.glyphs);
            whole.words.extend(c.words.iter().cloned());
            whole.trailing.extend(&c.trailing);
            whole.x0 = whole.x0.min(c.x0);
            whole.x1 = whole.x1.max(c.x1);
            whole.y0 = whole.y0.min(c.y0);
            whole.y1 = whole.y1.max(c.y1);
            whole.reach = whole.reach.max(c.reach);
            whole.bold &= c.bold;
        }
        chunks.push(whole);
    }
    chunks.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    Some(Line {
        base,
        fs,
        y0: ls.iter().map(|l| l.y0).fold(f64::MAX, f64::min),
        y1: ls.iter().map(|l| l.y1).fold(f64::MIN, f64::max),
        chunks,
    })
}

/// [`lines`] of the text set between `x0` and `x1` alone: one of the page's
/// columns, read as if the next column's text beside it were not there.
/// Chunks still name glyphs by their index in the page's glyphs.
pub fn lines_within(glyphs: &[Glyph], x0: f64, x1: f64) -> Vec<Line> {
    lines_where(glyphs, |g| {
        g.bbox
            .is_some_and(|b| (b.x0 + b.x1) / 2.0 >= x0 && (b.x0 + b.x1) / 2.0 < x1)
    })
}

fn lines_where(glyphs: &[Glyph], keep: impl Fn(&Glyph) -> bool) -> Vec<Line> {
    let index = |g: &Glyph| {
        (g as *const Glyph as usize - glyphs.as_ptr() as usize) / std::mem::size_of::<Glyph>()
    };
    let mut gs: Vec<&Glyph> = glyphs
        .iter()
        .filter(|g| g.bbox.is_some() && g.is_horizontal() && !g.text.trim().is_empty())
        .filter(|g| keep(g))
        .collect();
    gs.sort_by(|a, b| {
        a.origin
            .1
            .total_cmp(&b.origin.1)
            .then(a.origin.0.total_cmp(&b.origin.0))
    });
    let mut rows: Vec<Vec<&Glyph>> = Vec::new();
    for g in gs {
        let fs = g.font_size.max(1.0) as f64;
        match rows.last_mut() {
            Some(r) if (r[0].origin.1 - g.origin.1).abs() < fs * BASELINE_TOLERANCE => r.push(g),
            _ => rows.push(vec![g]),
        }
    }
    // A line the sort parted from a mark raised over it is that mark's
    // line. Each glyph is judged against the first of its line, by its own
    // size, and the first is the highest: where that is a mark raised over
    // the line (`¹10` set a few points above `200` in a scan's text layer,
    // each word at a size of its own), glyphs on the baseline the line's
    // other glyphs share can fall outside the mark's reach, and start a line
    // of their own. Such a line joins the one before it where:
    // - all its glyphs sit on one baseline ([`SAME_BASELINE`]), one a glyph
    //   of the line before sits on;
    // - the line before is the mark and glyphs on that baseline alone, the
    //   mark [`MARK_GLYPHS`] glyphs at most, raised [`MARK_RISE`] over the
    //   baseline or more, outnumbered by the glyphs on it, and set among
    //   them, glyphs of the two lines on either side of it: a mark is raised
    //   over a line of its own words or figures, against the one it marks
    //   (a chart's label raised beside a table's row is no mark of it);
    // - no glyph of the one stands over or under a glyph of the other;
    // - it holds two runs a cell gap apart or more: a table's row, whose
    //   cells the parting set on a line of their own, out of their row. A
    //   lone run (a word, a chart's tick label beside a misread mark) reads
    //   the same on a line of its own.
    let rows: Vec<Vec<&Glyph>> = {
        let mut out: Vec<Vec<&Glyph>> = Vec::new();
        for row in rows {
            if let Some(prev) = out.last_mut() {
                let (mark, first) = (prev[0], row[0]);
                let on = |g: &Glyph, base: &Glyph| {
                    (g.origin.1 - base.origin.1).abs()
                        <= base.font_size.max(1.0) as f64 * SAME_BASELINE
                };
                // The mark's glyphs, and whether they are few and
                // outnumbered by the line's.
                let marked = || {
                    let raised = prev.iter().filter(|g| on(g, mark)).count();
                    raised <= MARK_GLYPHS && prev.len() - raised > raised
                };
                // Whether the two lines' other glyphs stand on both sides of
                // the mark.
                let among = || {
                    let (m0, m1) = prev
                        .iter()
                        .filter(|g| on(g, mark))
                        .map(|g| g.bbox.unwrap())
                        .fold((f64::MAX, f64::MIN), |(a, b), r| (a.min(r.x0), b.max(r.x1)));
                    let others = || {
                        prev.iter()
                            .filter(|g| !on(g, mark))
                            .chain(row.iter())
                            .map(|g| g.bbox.unwrap())
                    };
                    others().any(|r| r.x1 <= m0) && others().any(|r| r.x0 >= m1)
                };
                let apart = || {
                    row.iter().all(|g| {
                        let a = g.bbox.unwrap();
                        prev.iter().all(|p| {
                            let b = p.bbox.unwrap();
                            a.x1 <= b.x0 || a.x0 >= b.x1
                        })
                    })
                };
                let cells = || {
                    let mut xs: Vec<&Glyph> = row.clone();
                    xs.sort_by(|a, b| a.bbox.unwrap().x0.total_cmp(&b.bbox.unwrap().x0));
                    let fs = first.font_size.max(1.0) as f64;
                    1 + xs
                        .windows(2)
                        .filter(|w| gap(w[0], w[1]) > fs * CELL_GAP)
                        .count()
                };
                if first.origin.1 - mark.origin.1 >= first.font_size.max(1.0) as f64 * MARK_RISE
                    && prev[1..].iter().any(|g| on(g, first))
                    && row.iter().all(|g| on(g, first))
                    && prev.iter().all(|g| on(g, mark) || on(g, first))
                    && marked()
                    && among()
                    && apart()
                    && cells() >= 2
                {
                    prev.extend(row);
                    continue;
                }
            }
            out.push(row);
        }
        out
    };
    let spaces: Vec<usize> = (0..glyphs.len())
        .filter(|&i| {
            let g = &glyphs[i];
            !g.text.is_empty() && g.text.trim().is_empty() && g.is_horizontal()
        })
        .collect();
    // Whether the page draws a space glyph between two glyphs, on their line.
    let spaced = |a: &Glyph, b: &Glyph| {
        let fs = b.font_size.max(1.0) as f64;
        spaces.iter().any(|&i| {
            let s = &glyphs[i];
            s.origin.0 > a.origin.0
                && s.origin.0 < b.origin.0
                && (s.origin.1 - b.origin.1).abs() < fs * 0.3
        })
    };
    let mut out = Vec::new();
    for mut row in rows {
        row.sort_by(|a, b| a.bbox.unwrap().x0.total_cmp(&b.bbox.unwrap().x0));
        let mut sizes: Vec<f64> = row.iter().map(|g| g.font_size as f64).collect();
        sizes.sort_by(f64::total_cmp);
        let fs = sizes[sizes.len() / 2].max(1.0);
        let mut groups: Vec<Vec<&Glyph>> = Vec::new();
        for g in row {
            match groups.last_mut() {
                Some(cur) if gap(cur.last().unwrap(), g) <= fs * CELL_GAP => cur.push(g),
                _ => groups.push(vec![g]),
            }
        }
        // Two figures a word space apart are two values: no figure holds a
        // space, save a currency sign's, or one between groups of its digits.
        let groups: Vec<Vec<&Glyph>> = groups
            .into_iter()
            .flat_map(|g| split_figures(g, fs, &spaced))
            .collect();
        let mut chunks: Vec<Chunk> = Vec::new();
        for mut group in groups {
            // Dot leaders, trailing or alone: a run of three dots or more.
            let mut dots = 0usize;
            let mut cut = group.len();
            let reach = group.last().map_or(f64::MIN, |g| g.bbox.unwrap().x1);
            for (i, g) in group.iter().enumerate().rev() {
                if is_leader(g.text.trim()) {
                    dots += if g.text.trim() == "…" { 3 } else { 1 };
                    cut = i;
                } else {
                    break;
                }
            }
            if dots >= 3 {
                group.truncate(cut);
            }
            if group.is_empty() {
                continue;
            }
            let heavy = group
                .iter()
                .filter(|g| g.weight.unwrap_or(400) >= 600)
                .count();
            let bold = heavy * 2 > group.len();
            let mut text = String::new();
            let mut prev: Option<&Glyph> = None;
            let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
            let mut words: Vec<Chunk> = Vec::new();
            for g in &group {
                let b = g.bbox.unwrap();
                let parted = prev.is_some_and(|p| gap(p, g) > fs * WORD_GAP);
                if parted {
                    text.push(' ');
                }
                text.push_str(g.text.trim());
                prev = Some(g);
                x0 = x0.min(b.x0);
                x1 = x1.max(b.x1);
                y0 = y0.min(b.y0);
                y1 = y1.max(b.y1);
                match words.last_mut() {
                    Some(w) if !parted => {
                        w.text.push_str(g.text.trim());
                        w.glyphs.push(index(g));
                        w.x1 = w.x1.max(b.x1);
                        w.y0 = w.y0.min(b.y0);
                        w.y1 = w.y1.max(b.y1);
                    }
                    _ => words.push(Chunk {
                        x0: b.x0,
                        x1: b.x1,
                        y0: b.y0,
                        y1: b.y1,
                        text: g.text.trim().to_string(),
                        bold,
                        glyphs: vec![index(g)],
                        trailing: Vec::new(),
                        reach: b.x1,
                        words: Vec::new(),
                    }),
                }
            }
            chunks.push(Chunk {
                x0,
                x1,
                y0,
                y1,
                text,
                bold,
                glyphs: group.iter().map(|g| index(g)).collect(),
                trailing: Vec::new(),
                reach: reach.max(x1),
                words,
            });
        }
        // A sign a word space after a figure is that figure's where the row
        // sets its signs after its figures (`4,85 €`), as a sign that
        // prices no figure after it says. Elsewhere it is the next figure's.
        let after_figure = |i: usize| {
            i > 0
                && is_currency(&chunks[i].text)
                && is_figure(&chunks[i - 1].text)
                && chunks[i].x0 - chunks[i - 1].x1 <= fs * SIGN_SPACE
        };
        let prices_next = |i: usize| {
            chunks
                .get(i + 1)
                .is_some_and(|n| is_figure(&n.text) && n.x0 - chunks[i].x1 <= fs * 6.0)
        };
        let suffixed = (0..chunks.len()).any(|i| after_figure(i) && !prices_next(i));
        let suffix: Vec<bool> = (0..chunks.len())
            .map(|i| suffixed && after_figure(i))
            .collect();
        // `$` set apart from its figure is the figure's: `$ 10,441`.
        let mut merged: Vec<Chunk> = Vec::new();
        for (i, c) in chunks.into_iter().enumerate() {
            if let Some(prev) = merged.last_mut() {
                let joins = suffix[i]
                    || (is_currency(&prev.text)
                        && is_figure(&c.text)
                        && c.x0 - prev.x1 <= fs * 6.0)
                    || (c.text.trim() == "%"
                        && is_figure(&prev.text)
                        && c.x0 - prev.x1 <= fs * 2.0);
                if joins {
                    prev.text = format!("{} {}", prev.text, c.text);
                    prev.glyphs.extend(c.glyphs);
                    prev.words.extend(c.words);
                    prev.x1 = c.x1;
                    prev.reach = c.reach;
                    prev.y0 = prev.y0.min(c.y0);
                    prev.y1 = prev.y1.max(c.y1);
                    continue;
                }
            }
            merged.push(c);
        }
        if merged.is_empty() {
            continue;
        }
        // The page's own space glyphs between a chunk's ink are its words'
        // spaces: `SPF50 200ml`, not `SPF50200ml`.
        for c in merged.iter_mut() {
            let base = c.y1;
            for &i in &spaces {
                let g = &glyphs[i];
                let x = g.origin.0;
                if x > c.x0
                    && x < c.x1
                    && (g.origin.1 - base).abs() < fs * 0.6
                    && !c.glyphs.contains(&i)
                {
                    c.glyphs.push(i);
                    // A space inside a word's ink is that word's; one between
                    // words belongs to the word before it.
                    if let Some(w) = c.words.iter_mut().rev().find(|w| w.x0 <= x) {
                        w.glyphs.push(i);
                    }
                }
            }
        }
        for i in 1..merged.len() {
            let (a, b) = (merged[i - 1].x1, merged[i].x0);
            let base = merged[i].y1;
            let between: Vec<usize> = spaces
                .iter()
                .copied()
                .filter(|&k| {
                    let g = &glyphs[k];
                    g.origin.0 >= a - 0.5
                        && g.origin.0 <= b + 0.5
                        && (g.origin.1 - base).abs() < fs * 0.6
                })
                .collect();
            merged[i - 1].trailing = between;
        }
        let base = row_base(&merged);
        out.push(Line {
            base,
            fs,
            y0: merged.iter().map(|c| c.y0).fold(f64::MAX, f64::min),
            y1: merged.iter().map(|c| c.y1).fold(f64::MIN, f64::max),
            chunks: merged,
        });
    }
    out
}

/// A run of glyphs cut at each word gap that parts two figures, or a figure
/// from the currency sign of the next.
///
/// A number set in groups of three digits parted by spaces (`29 140`,
/// `1 913.3`), as the SI Brochure (§5.4.4), ISO 80000-1 (§7.3.1) and NIST
/// SP 811 (§10.5.3) set one, stays one figure where all of these hold:
/// - the run holds the number alone: a code read in groups among words
///   (`AMY 100 LED DL 800 830`, its lumens and its colour) is no number;
/// - the page draws a space glyph in each gap: values in two columns stand
///   apart by where they are set, with no space between;
/// - each gap is no wider than [`GROUP_SPACE`].
fn split_figures<'a>(
    group: Vec<&'a Glyph>,
    fs: f64,
    spaced: &dyn Fn(&Glyph, &Glyph) -> bool,
) -> Vec<Vec<&'a Glyph>> {
    let mut words: Vec<Vec<&Glyph>> = Vec::new();
    for g in group {
        match words.last_mut() {
            Some(w) if gap(w.last().unwrap(), g) <= fs * WORD_GAP => w.push(g),
            _ => words.push(vec![g]),
        }
    }
    let text = |w: &Vec<&Glyph>| w.iter().map(|g| g.text.trim()).collect::<String>();
    let texts: Vec<String> = words.iter().map(text).collect();
    let grouped = space_grouped(&texts)
        && words.windows(2).all(|w| {
            let (a, b) = (w[0][w[0].len() - 1], w[1][0]);
            gap(a, b) <= fs * GROUP_SPACE && spaced(a, b)
        });
    if grouped {
        return vec![words.concat()];
    }
    let mut out: Vec<Vec<&Glyph>> = Vec::new();
    let mut prev: Option<String> = None;
    for (w, t) in words.into_iter().zip(texts) {
        let cut = prev.as_deref().is_some_and(|p| {
            is_figure(p)
                && !is_currency(p)
                && !p.chars().any(char::is_alphabetic)
                && p.chars()
                    .any(|c| c.is_ascii_digit() || c == '—' || c == '–')
                && (is_currency(&t) || (is_figure(&t) && t != "%" && !t.starts_with(['.', ','])))
                // A day and its year: `Oct 1 2026`, `1, 2026`.
                && !(is_year(&t)
                    && p.trim_end_matches(',').parse::<u32>().is_ok_and(|d| (1..=31).contains(&d)))
        });
        match out.last_mut() {
            Some(cur) if !cut => cur.extend(w),
            _ => out.push(w),
        }
        prev = Some(t);
    }
    out
}

/// Whether `words` read as one number set in groups of three digits parted
/// by spaces: a first group of one to three digits, signed or not and not
/// opening on a zero, then groups of three exactly, the last of which may
/// carry a decimal part (`29 140`, `1 913.3`, `−12 500`).
fn space_grouped(words: &[String]) -> bool {
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    let [first, rest @ ..] = words else {
        return false;
    };
    let Some((last, mid)) = rest.split_last() else {
        return false;
    };
    let first = first
        .strip_prefix(['-', '−', '+'])
        .unwrap_or(first.as_str());
    let (int, frac) = last.split_once('.').unwrap_or((last.as_str(), "0"));
    digits(first)
        && first.len() <= 3
        && !first.starts_with('0')
        && mid.iter().all(|w| w.len() == 3 && digits(w))
        && int.len() == 3
        && digits(int)
        && digits(frac)
}

fn row_base(chunks: &[Chunk]) -> f64 {
    chunks.iter().map(|c| c.y1).fold(f64::MIN, f64::max)
}

/// How far `b` stands under `a`, its leading: the lesser of the steps
/// between their feet and between their tops. A line's foot is its ink's
/// ([`row_base`]), and a comma or a `g` drops it by a fifth of the type's
/// size; a line in lower case alone sets its top as far lower. One of the
/// two steps is the line's own.
fn leading(a: &Line, b: &Line) -> f64 {
    (b.base - a.base).min(b.y0 - a.y0)
}

/// The part of a line inside `[x0, x1]`, by chunk centre.
fn clip(line: &Line, x0: f64, x1: f64) -> Option<Line> {
    let chunks: Vec<Chunk> = line
        .chunks
        .iter()
        .filter(|c| {
            let m = (c.x0 + c.x1) / 2.0;
            m >= x0 && m <= x1
        })
        .cloned()
        .collect();
    if chunks.is_empty() {
        return None;
    }
    Some(Line {
        base: line.base,
        fs: line.fs,
        y0: chunks.iter().map(|c| c.y0).fold(f64::MAX, f64::min),
        y1: chunks.iter().map(|c| c.y1).fold(f64::MIN, f64::max),
        chunks,
    })
}

/// Whether a vertical rule stands inside the box: then the table is ruled,
/// and its columns are the ruling's.
pub fn has_vertical(rules: &[Rule], b: &BBox) -> bool {
    rules.iter().any(|r| {
        r.orientation == Orientation::Vertical
            && r.bbox.x0 > b.x0 + 2.0
            && r.bbox.x1 < b.x1 - 2.0
            && r.bbox.y1 > b.y0 + 2.0
            && r.bbox.y0 < b.y1 - 2.0
            && r.length() > 6.0
    })
}

/// Columns as the stripes the rows leave empty: each column's ink extent,
/// left to right. A stripe a few rows cross (a spanning label) is still a
/// gutter; a column of currency signs belongs to the figures beside it.
fn columns(lines: &[&Line], x0: f64, x1: f64) -> Vec<(f64, f64)> {
    stripes(lines, x0, x1, false)
}

/// As [`columns`], or with `every`, every stripe any row inks, however few
/// rows cross it: the ink [`columns`] leaves to the gutters, read where a
/// header names it ([`with_named_stripes`]).
fn stripes(lines: &[&Line], x0: f64, x1: f64, every: bool) -> Vec<(f64, f64)> {
    let used: Vec<&&Line> = lines.iter().filter(|l| l.chunks.len() >= 2).collect();
    let used: Vec<&&Line> = if used.is_empty() {
        lines.iter().collect()
    } else {
        used
    };
    if used.is_empty() || x1 <= x0 {
        return Vec::new();
    }
    let step = 0.5;
    let n = ((x1 - x0) / step).ceil() as usize + 1;
    let mut count = vec![0usize; n];
    for l in &used {
        let mut mark = vec![false; n];
        for c in &l.chunks {
            let a = (((c.x0 - x0) / step).floor().max(0.0) as usize).min(n - 1);
            let b = (((c.x1 - x0) / step).ceil().max(0.0) as usize).min(n - 1);
            for m in mark.iter_mut().take(b + 1).skip(a) {
                *m = true;
            }
        }
        for (k, m) in mark.iter().enumerate() {
            count[k] += usize::from(*m);
        }
    }
    let threshold = if every { 0 } else { used.len() / 8 };
    let fs = used.iter().map(|l| l.fs).fold(0.0, f64::max).max(1.0);
    let min_gutter = ((fs * 0.3) / step).ceil() as usize;
    let mut cols: Vec<(f64, f64, usize)> = Vec::new();
    let mut k = 0;
    while k < n {
        if count[k] <= threshold {
            k += 1;
            continue;
        }
        let start = k;
        let mut peak = 0;
        let mut end = k;
        // Walk to the next gutter at least `min_gutter` wide.
        while k < n {
            if count[k] > threshold {
                peak = peak.max(count[k]);
                end = k;
                k += 1;
                continue;
            }
            let mut g = k;
            while g < n && count[g] <= threshold {
                g += 1;
            }
            if g - k >= min_gutter || g >= n {
                break;
            }
            k = g;
        }
        cols.push((x0 + start as f64 * step, x0 + end as f64 * step, peak));
        k = end + 1;
    }
    // A stripe only one row inks is no column.
    cols.retain(|c| every || c.2 >= 2 || used.len() < 3);
    // Currency signs set at the column's left edge, apart from figures of
    // every width, are the next column's.
    let only_currency = |a: f64, b: f64| {
        let inside: Vec<&Chunk> = used
            .iter()
            .flat_map(|l| l.chunks.iter())
            .filter(|c| c.x0 >= a - 0.5 && c.x1 <= b + 0.5)
            .collect();
        !inside.is_empty() && inside.iter().all(|c| is_currency(&c.text))
    };
    let mut out: Vec<(f64, f64)> = Vec::new();
    let mut pending: Option<f64> = None;
    for (a, b, _) in cols {
        if only_currency(a, b) {
            pending = Some(pending.unwrap_or(a));
            continue;
        }
        out.push((pending.take().unwrap_or(a), b));
    }
    out
}

fn column_of(cols: &[(f64, f64)], c: &Chunk) -> Option<usize> {
    let m = (c.x0 + c.x1) / 2.0;
    // The column whose extent holds the centre, else the nearest.
    if let Some(k) = cols.iter().position(|&(a, b)| m >= a && m <= b) {
        return Some(k);
    }
    cols.iter()
        .enumerate()
        .min_by(|x, y| {
            let d = |&(a, b): &(f64, f64)| if m < a { a - m } else { m - b };
            d(x.1).total_cmp(&d(y.1))
        })
        .map(|(k, _)| k)
}

/// Columns a chunk covers: those whose extent it overlaps by a third of the
/// narrower of the two.
fn covered(cols: &[(f64, f64)], c: &Chunk) -> Vec<usize> {
    cols.iter()
        .enumerate()
        .filter(|(_, &(a, b))| {
            let o = c.x1.min(b) - c.x0.max(a);
            o > 0.0 && o >= ((b - a).min(c.width())) / 3.0
        })
        .map(|(k, _)| k)
        .collect()
}

/// A line of two cells or more with a figure past its first: a row of
/// values, not a label's or a title's words.
fn values_past_stub(l: &Line) -> bool {
    l.chunks.len() >= 2
        && l.chunks[1..]
            .iter()
            .any(|c| is_figure(&c.text) && !is_year(&c.text))
}

/// The item rows over a block of totals, where the region's figure rows
/// end in one: lines under the fullest rows (with `past_stub`, or under a
/// row of their sums that sets most of their cells), each setting at most
/// half their cells, labels of a few words and an amount under one of the
/// items' columns, one of its labels running across a gutter of the
/// fullest rows (`Totaal
/// exclusief BTW` across `Aantal | Prijs/st`). Such labels close the items'
/// gutters, and outnumber them where an invoice lists one item over six
/// totals. A statement's total sets as many cells as its rows and keeps its
/// label in the stub: no block. `None` where the lines end in no block;
/// else the lines that vote, and the block's lines by their baselines.
fn items_over_totals<'a>(
    lines: &[&'a Line],
    x0: f64,
    x1: f64,
    past_stub: bool,
) -> Option<(Vec<&'a Line>, Vec<f64>)> {
    let most = lines.iter().map(|l| l.chunks.len()).max()?;
    let last = lines.iter().rposition(|l| l.chunks.len() == most)?;
    // With `past_stub`, a row of the items' sums under them, setting most
    // of their cells (`Total | 1 | 278.61 | 40.39 | 319.00`), votes with
    // the items, and the block of totals may start under it (`Grand Total |
    // 319.00`).
    let sums = if past_stub {
        lines[last + 1..]
            .iter()
            .take_while(|l| l.chunks.len() * 2 > most)
            .count()
    } else {
        0
    };
    let start = last + 1 + sums;
    let block: Vec<&&Line> = lines[start..]
        .iter()
        .take_while(|l| {
            l.chunks.len() * 2 <= most
                && l.chunks
                    .last()
                    .is_some_and(|c| is_figure(&c.text) && !is_year(&c.text))
        })
        .collect();
    if block.is_empty() || most < 4 {
        return None;
    }
    let full: Vec<&Line> = lines[..=last]
        .iter()
        .copied()
        .filter(|l| l.chunks.len() == most)
        .collect();
    let item_cols = columns(&full, x0, x1);
    // Each a label or two of a few words and its amount, under an amount
    // of the items: lines of prose ending in a year or a page (a list of
    // references, a crystal's data) are no totals.
    // With `past_stub`, set over the items' figures too, past the items'
    // own labels: a row labelled in the stub (`Elliott Strunk | $5,000`
    // under a name spread across the line over it) is one of the items.
    let stub_end = item_cols.first().map_or(x0, |c| c.1);
    let totals = block.iter().all(|l| {
        let (amount, labels) = l.chunks.split_last().expect("a chunk at least");
        covered(&item_cols, amount).len() == 1
            && (!past_stub || labels.first().is_none_or(|c| c.x0 > stub_end))
            && labels
                .iter()
                .all(|c| c.text.split_whitespace().count() <= SECTION_WORDS)
    });
    let across = block
        .iter()
        .any(|l| l.chunks.iter().any(|c| covered(&item_cols, c).len() >= 2));
    if !totals || !across {
        return None;
    }
    // The items and their sums, and whatever follows the block (another
    // table's rows).
    let after = start + block.len();
    Some((
        lines[..start]
            .iter()
            .chain(&lines[after..])
            .copied()
            .collect(),
        block.iter().map(|l| l.base).collect(),
    ))
}

/// Where a block of totals starts among a band's lines, `band.len()` where
/// none ends them: the lines under the last line with the most cells, to
/// the band's end, each with half as many cells or fewer, ending in an
/// amount, its labels set over the items' figures (`Total HT :` under the
/// unit prices), and nothing to the band's left (`left_of`). Not a second
/// table's rows running on beside the first's, whose labels stand over the
/// first's labels, nor rows labelled at the margin.
fn totals_block(band: &[&Line], left_of: impl Fn(&Line) -> bool) -> usize {
    let most = band.iter().map(|l| l.chunks.len()).max().unwrap_or(0);
    let Some(last) = band.iter().rposition(|l| l.chunks.len() == most) else {
        return band.len();
    };
    let figures: Vec<&Chunk> = band[..=last]
        .iter()
        .filter(|l| l.chunks.len() == most)
        .flat_map(|l| l.chunks.iter())
        .filter(|c| is_figure(&c.text) && !is_year(&c.text))
        .collect();
    let among_figures = |c: &Chunk| figures.iter().any(|f| c.x0 < f.x1 && f.x0 < c.x1);
    let block = band[last + 1..]
        .iter()
        .take_while(|l| {
            l.chunks.len() * 2 <= most
                && !left_of(l)
                && l.chunks.split_last().is_some_and(|(amount, labels)| {
                    is_figure(&amount.text)
                        && !is_year(&amount.text)
                        && labels.iter().all(among_figures)
                })
        })
        .count();
    if block > 0 && last + 1 + block == band.len() {
        last + 1
    } else {
        band.len()
    }
}

/// A line that sits in the table's columns: each chunk within one column.
fn fits(cols: &[(f64, f64)], l: &Line) -> bool {
    !cols.is_empty() && l.chunks.iter().all(|c| covered(cols, c).len() <= 1)
}

/// A line with each chunk that runs across a gutter cut where a figure
/// starts inside it. A label long enough to bring its figure within a cell
/// gap reads as one chunk with it (`montmorillonite/smectite 100`), which no
/// column holds, and the table's rows broke at it. Only a figure ending the
/// line is cut off, or one filling a column its line leaves empty: a
/// banner's words across the gutters it spans stay one label. A cut is kept
/// only where every piece then sits in one column. `held` counts the
/// region's lines with a chunk in each column.
fn split_at_gutters(cols: &[(f64, f64)], held: &[usize], l: &Line) -> Line {
    let mut chunks: Vec<Chunk> = Vec::new();
    for (i, c) in l.chunks.iter().enumerate() {
        // The line's last chunk: its figure is then the row's value. A run of
        // prose ending in a figure (a footnote under the table) is no label
        // and its value; cut, it would fit the columns as a row.
        // Or a chunk further in whose cut piece would fill a column the rest
        // of its line leaves empty: a label set close to its first figure
        // (`LOC440055 0.721`), the row's other values in the columns after.
        // A label with its row's value set after it keeps a figure of its own
        // (`Antihistamine tablets (30) | 30.80`): the value fills the column.
        // Only a column the table's rows fill, three lines at least and half
        // as many as its fullest column (wrapped lines in other columns
        // aside): a receipt's amounts, set where each line's text ends, make
        // columns of a line or two, and a label's own figure (`Antihistamine
        // tablets (30)`) falls in one of them.
        let fullest = held.iter().copied().max().unwrap_or(0);
        let fills_empty = |piece: &Chunk| {
            column_of(cols, piece).is_some_and(|k| {
                let filled = held.get(k).copied().unwrap_or(0);
                filled >= 3
                    && filled * 2 >= fullest
                    && !l
                        .chunks
                        .iter()
                        .enumerate()
                        .any(|(j, d)| j != i && covered(cols, d).contains(&k))
            })
        };
        let last = i + 1 == l.chunks.len();
        if covered(cols, c).len() <= 1 || c.words.len() < 2 || c.words.len() > MAX_CUT_WORDS {
            chunks.push(c.clone());
            continue;
        }
        let mut pieces: Vec<Vec<&Chunk>> = vec![vec![&c.words[0]]];
        for w in &c.words[1..] {
            let before = *pieces.last().unwrap().last().unwrap();
            let cut = cols.windows(2).any(|p| {
                let (gutter_x0, gutter_x1) = (p[0].1, p[1].0);
                before.x1 <= gutter_x1 + 0.5
                    && w.x0 >= gutter_x0 - 0.5
                    && column_of(cols, before) != column_of(cols, w)
                    && (is_figure(&w.text) || is_currency(&w.text))
                    && !date_part(before, w)
            });
            if cut {
                pieces.push(vec![w]);
            } else {
                pieces.last_mut().unwrap().push(w);
            }
        }
        let n = pieces.len();
        let cut: Vec<Chunk> = pieces
            .into_iter()
            .enumerate()
            .map(|(i, ws)| piece_of(c, &ws, i + 1 == n))
            .collect();
        if cut.len() > 1
            && cut.iter().all(|p| covered(cols, p).len() <= 1)
            && (last || cut[1..].iter().all(&fills_empty))
        {
            chunks.extend(cut);
        } else {
            chunks.push(c.clone());
        }
    }
    Line {
        chunks,
        ..l.clone()
    }
}

/// The piece of chunk `c` its words `ws` make, `last` where it ends `c`.
fn piece_of(c: &Chunk, ws: &[&Chunk], last: bool) -> Chunk {
    Chunk {
        x0: ws.iter().map(|w| w.x0).fold(f64::MAX, f64::min),
        x1: ws.iter().map(|w| w.x1).fold(f64::MIN, f64::max),
        y0: ws.iter().map(|w| w.y0).fold(f64::MAX, f64::min),
        y1: ws.iter().map(|w| w.y1).fold(f64::MIN, f64::max),
        text: ws
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        bold: c.bold,
        glyphs: ws.iter().flat_map(|w| w.glyphs.iter().copied()).collect(),
        trailing: if last { c.trailing.clone() } else { Vec::new() },
        reach: if last {
            c.reach
        } else {
            ws.iter().map(|w| w.x1).fold(f64::MIN, f64::max)
        },
        words: ws.iter().map(|w| (*w).clone()).collect(),
    }
}

/// A line of labels of a few words each, as a header's are: a line of
/// prose beside a chart's ticks is none. Nor is a run of three words or
/// more ending as a sentence or a clause does (`confidence of households
/// and businesses.`; an abbreviation's stop, `No.`, ends one word), or
/// going on in lower case from the line before (`the influence of
/// idiosyncratic or temporary`): a label starts its own words.
fn labels_only(l: &Line) -> bool {
    l.chunks.iter().all(|c| {
        let words = c.text.split_whitespace().count();
        let text = c.text.trim();
        words <= SECTION_WORDS
            && !(words >= 3
                && (text.ends_with(['.', ',', ';']) || text.starts_with(char::is_lowercase)))
    })
}

/// The columns with those only the header names: on a line of column
/// labels, two others or more each over one column, a label over none of
/// the rows' columns, standing clear between two that other labels name,
/// heads a column no row fills (`Korting` between `Prijs/st` and `Bedrag`,
/// over no discount on any item).
fn with_empty_columns(mut cols: Vec<(f64, f64)>, head: &[&Line]) -> Vec<(f64, f64)> {
    let mut extra: Vec<(f64, f64)> = Vec::new();
    for l in head {
        let singles = l
            .chunks
            .iter()
            .filter(|c| covered(&cols, c).len() == 1)
            .count();
        if singles < 2 || !labels_only(l) {
            continue;
        }
        // An em clear of the columns each side: a label in a gutter close
        // to a column (one centred over values set wider) is that column's.
        let clear = l.fs;
        // And each neighbour named by a label of its own on the line: a
        // label beside a column no other label names is that column's, set
        // off to one side (`Service Areas` beside the areas).
        let named = |k: usize| l.chunks.iter().any(|d| covered(&cols, d) == [k]);
        for c in &l.chunks {
            let between = cols.windows(2).enumerate().any(|(k, p)| {
                c.x0 >= p[0].1 + clear && c.x1 <= p[1].0 - clear && named(k) && named(k + 1)
            });
            if between
                && c.text.chars().any(char::is_alphabetic)
                && !extra.iter().any(|&(a, b)| c.x1 > a && c.x0 < b)
            {
                extra.push((c.x0, c.x1));
            }
        }
    }
    cols.extend(extra);
    cols.sort_by(|a, b| a.0.total_cmp(&b.0));
    cols
}

/// The columns a row or two fill under a label of their own. Ink so few
/// rows set is left to the gutters ([`columns`]): a word set apart, a mark.
/// But on a line of column labels, two others or more each over one
/// column, a label clear of the rows' columns and over that ink alone
/// heads it: a value the table gives one of its rows (`250` under `Mass of
/// Sample (mg)`, the other samples' cells blank), or a verdict given once
/// (`Criteria | Result` over `≥ 0.995 | Pass` on the last row).
fn with_named_stripes(
    mut cols: Vec<(f64, f64)>,
    head: &[&Line],
    body: &[&Line],
    x0: f64,
    x1: f64,
) -> Vec<(f64, f64)> {
    let lone: Vec<(f64, f64)> = stripes(body, x0, x1, true)
        .into_iter()
        .filter(|&(a, b)| !cols.iter().any(|&(p, q)| a < q && b > p))
        .collect();
    if lone.is_empty() {
        return cols;
    }
    let mut extra: Vec<(f64, f64)> = Vec::new();
    for l in head {
        let singles = l
            .chunks
            .iter()
            .filter(|c| covered(&cols, c).len() == 1)
            .count();
        if singles < 2 || !labels_only(l) {
            continue;
        }
        for c in &l.chunks {
            // Clear of the rows' columns: a label run on into one is that
            // column's, or a label's wrapped line read as a row stands under
            // it (`Timber edging 150x25` over `(4.8m)` and its column's
            // figures).
            let clear = cols.iter().all(|&(a, b)| c.x1 <= a || c.x0 >= b);
            if !clear || !c.text.chars().any(char::is_alphabetic) {
                continue;
            }
            if let [k] = covered(&lone, c)[..] {
                // Not a phrase wrapped onto the line under it, a line's
                // leading down (`Beauty store/` over `Fashion, Home &` in a
                // column of text beside the table): the label of nothing.
                let (a, b) = lone[k];
                let top = body
                    .iter()
                    .filter_map(|n| {
                        n.chunks
                            .iter()
                            .find(|d| d.x0 < b && d.x1 > a)
                            .map(|d| (*n, d))
                    })
                    .min_by(|x, y| x.0.base.total_cmp(&y.0.base));
                let wrapped = top.is_some_and(|(n, d)| {
                    n.base - l.base <= n.fs.max(l.fs) * WRAP_LEADING && runs_on(c, d)
                });
                if !wrapped && !extra.contains(&lone[k]) {
                    extra.push(lone[k]);
                }
            }
        }
    }
    cols.extend(extra);
    cols.sort_by(|a, b| a.0.total_cmp(&b.0));
    cols
}

/// Two column labels set a word space apart read as one label over both
/// columns (`BTW Hoeveelheid` over `21 % | 1 PCS`). On a line of column
/// labels, two others or more each over one column, a label over two
/// neighbouring columns is cut where its words part over the gutter
/// between them, each piece then over one column. A banner on a line of its
/// own stays whole, as does a label whose words run on across the gutter,
/// and a group's label over the columns' own labels `below` it
/// (`Preparation (h)` over `Pathology | Radiology`). The second piece's
/// column then starts where its label does, in the gutter, so that the
/// label is read in it.
fn part_labels(cols: &mut [(f64, f64)], l: &Line, below: &[&Line]) -> Line {
    let singles = l
        .chunks
        .iter()
        .filter(|c| covered(cols, c).len() <= 1)
        .count();
    if singles < 2 || !labels_only(l) {
        return l.clone();
    }
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut widen: Vec<(usize, f64)> = Vec::new();
    for c in &l.chunks {
        let cov = covered(cols, c);
        let named_below = below.iter().any(|n| {
            n.chunks
                .iter()
                .any(|d| covered(cols, d).iter().any(|k| cov.contains(k)))
        });
        if cov.len() != 2 || cov[1] != cov[0] + 1 || c.words.len() < 2 || named_below {
            chunks.push(c.clone());
            continue;
        }
        let (k, gx0, gx1) = (cov[0], cols[cov[0]].1, cols[cov[0] + 1].0);
        let cut = (1..c.words.len())
            .find(|&i| c.words[i - 1].x1 <= gx1 + 0.5 && c.words[i].x0 >= gx0 - 0.5);
        let pieces = cut.map(|i| {
            let left: Vec<&Chunk> = c.words[..i].iter().collect();
            let right: Vec<&Chunk> = c.words[i..].iter().collect();
            [piece_of(c, &left, false), piece_of(c, &right, true)]
        });
        // Each piece set on its column's axis, as a column's label is:
        // starting where the column starts, ending where it ends, or
        // centred over it. A phrase centred over both (`Lower lip`, `An.
        // gambiae`) parts nowhere a column does.
        let tol = l.fs * 0.5;
        let on_axis = |p: &Chunk, (x0, x1): (f64, f64)| {
            (p.x0 - x0).abs() <= tol
                || (p.x1 - x1).abs() <= tol
                || ((p.x0 + p.x1) / 2.0 - (x0 + x1) / 2.0).abs() <= tol
        };
        // The second piece starts a label of its own: a phrase goes on in
        // lower case (`Lower lip`, `An. gambiae`). And the first closes
        // its brackets (`OR (95% CI)` is one label).
        let starts = |p: &Chunk| !p.text.trim_start().starts_with(char::is_lowercase);
        let closed = |p: &Chunk| {
            p.text.matches('(').count() == p.text.matches(')').count()
                && p.text.matches('[').count() == p.text.matches(']').count()
        };
        match pieces {
            Some([a, b])
                if covered(cols, &a) == [k]
                    && covered(cols, &b) == [k + 1]
                    && on_axis(&a, cols[k])
                    && on_axis(&b, cols[k + 1])
                    && starts(&b)
                    && closed(&a) =>
            {
                widen.push((k + 1, b.x0));
                chunks.push(a);
                chunks.push(b);
            }
            _ => chunks.push(c.clone()),
        }
    }
    // Parted, the line names the columns one label each, every column but
    // the stub's perhaps: a line of column labels, not a phrase over two
    // columns among others (`Don't Know`).
    let mut named: Vec<usize> = Vec::new();
    for c in &chunks {
        match covered(cols, c).as_slice() {
            [k] if !named.contains(k) => named.push(*k),
            _ => return l.clone(),
        }
    }
    if widen.is_empty() || named.len() + 1 < cols.len() {
        return l.clone();
    }
    for (k, x) in widen {
        cols[k].0 = cols[k].0.min(x);
    }
    Line {
        chunks,
        ..l.clone()
    }
}

/// A line of column labels that names the columns one label each, in
/// order, each label clear of every column but its own: each column takes
/// its label in. An invoice sets its labels where their cells start and its
/// amounts where they end (`Unit price | Amount` over `2.50 | 10.00`), so a
/// label stands in the gap after the last column's figures as near to them
/// as to its own, and two labels read as one column's (`Unit price
/// Amount`). Where the labels are as many as the columns and fall in their
/// order, the order says which is whose. A line that names fewer, or one
/// whose labels already fall one to a column, is left as it is.
fn fit_labels_in_order(cols: &mut [(f64, f64)], l: &Line) {
    let n = cols.len();
    if n < 3 || l.chunks.len() != n || !labels_only(l) {
        return;
    }
    let mut seen: Vec<usize> = Vec::new();
    let mut distinct = true;
    for c in &l.chunks {
        match column_of(cols, c) {
            Some(k) if !seen.contains(&k) => seen.push(k),
            _ => distinct = false,
        }
    }
    if distinct {
        return;
    }
    let fits = l.chunks.iter().enumerate().all(|(k, c)| {
        c.text.chars().any(char::is_alphabetic)
            && covered(cols, c).iter().all(|&j| j == k)
            && (k == 0 || c.x0 >= cols[k - 1].1)
            && (k + 1 == n || c.x1 <= cols[k + 1].0)
    });
    if !fits {
        return;
    }
    for (k, c) in l.chunks.iter().enumerate() {
        cols[k].0 = cols[k].0.min(c.x0);
        cols[k].1 = cols[k].1.max(c.x1);
    }
}

/// Most words in a chunk cut at a gutter: a label and its figure, not a
/// sentence (`montmorillonite/smectite 100`, not a footnote's line).
const MAX_CUT_WORDS: usize = 8;

/// Most words a stub's head may hold over a table read from its text: it
/// names what the rows are, and runs to a title's length at most.
const MAX_STUB_HEAD_WORDS: usize = 12;

/// Whether text is set as a title: two in three of its words of four
/// letters or more capitalised, and no stop, semicolon, colon or bracketed
/// citation in it. Sentence case and a sentence's stops are prose's.
fn set_as_title(text: &str) -> bool {
    let long: Vec<&str> = text
        .split_whitespace()
        .filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 4)
        .collect();
    let capitalised = long
        .iter()
        .filter(|w| {
            w.chars()
                .find(|c| c.is_alphabetic())
                .is_some_and(char::is_uppercase)
        })
        .count();
    !long.is_empty() && capitalised * 3 >= long.len() * 2 && !text.contains(['.', ';', ':', '['])
}

/// A word that is part of a date with the word before it: a year, or a day
/// after a month's name (`December 31, 2016`), which a banner ends on.
fn date_part(before: &Chunk, w: &Chunk) -> bool {
    let t = w.text.trim();
    if is_year(t) {
        return true;
    }
    // The word before ends on a month's name, full or short, a space lost
    // before it or not (`As ofDecember 31, 2015`).
    let month = before.text.trim().trim_end_matches('.').to_lowercase();
    let months = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
        "jan",
        "feb",
        "mar",
        "apr",
        "jun",
        "jul",
        "aug",
        "sep",
        "sept",
        "oct",
        "nov",
        "dec",
    ];
    t.trim_end_matches(',')
        .parse::<u32>()
        .is_ok_and(|d| (1..=31).contains(&d))
        && months.iter().any(|m| month.ends_with(m))
}

fn has_figures(cols: &[(f64, f64)], l: &Line) -> bool {
    l.chunks.iter().any(|c| {
        is_figure(&c.text) && !is_year(&c.text) && column_of(cols, c).is_some_and(|k| k > 0)
    })
}

/// The tables in the lines of `region`: each run of rows carrying values
/// in the region's columns, with the header over it.
pub fn read(all: &[Line], rules: &[Rule], region: BBox, page: usize) -> Vec<Grid> {
    read_beside(all, rules, region, page, false)
}

/// Whether the bands between a stack's row lines (at `ys`, down the page)
/// hold text, three in four of them or more: a table ruled under its rows
/// sets a row in every band, a blank row or two aside, where a chart's
/// gridlines stand over its bars and a drawing's lines over nothing.
pub fn bands_hold_text(all: &[Line], region: BBox, ys: &[f64]) -> bool {
    let bands = ys.len().saturating_sub(1);
    let held = ys
        .windows(2)
        .filter(|w| {
            all.iter().any(|l| {
                l.base > w[0]
                    && l.base < w[1]
                    && l.chunks
                        .iter()
                        .any(|c| c.x0 >= region.x0 - 1.0 && c.x1 <= region.x1 + 1.0)
            })
        })
        .count();
    bands > 0 && held * 4 >= bands * 3
}

/// [`read`], for a region a stack of unbroken row lines rules: its labels
/// are never text that stands under another table's rules, rules that cover
/// it and stop short of the region. A table set beside this one in the
/// page's next column draws its row lines across its own width, and its last
/// column is no label column of this one.
pub fn read_ruled_stack(all: &[Line], rules: &[Rule], region: BBox, page: usize) -> Vec<Grid> {
    read_beside(all, rules, region, page, true)
}

/// Whether a chunk is a value cut at its `±`, its deviation on a line of its
/// own: `99.7 ±`.
fn wants_deviation(c: &Chunk) -> bool {
    c.text
        .trim_end()
        .strip_suffix('±')
        .is_some_and(|v| v.trim_end().ends_with(|ch: char| ch.is_ascii_digit()))
}

/// Whether a chunk is a deviation alone, a number with no sign before it
/// and a unit's `%` or a note's stars after it at most: `1.3`, `0.08**`.
fn is_deviation(c: &Chunk) -> bool {
    let n = c.text.trim().trim_end_matches(['*', '%']).trim_end();
    n.starts_with(|ch: char| ch.is_ascii_digit())
        && n.ends_with(|ch: char| ch.is_ascii_digit())
        && n.chars()
            .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == ',')
}

/// Whether `d` is a deviation centred under the value `c` is cut after: under
/// its figure and `±`, not under a label read into one chunk with them.
fn deviation_of(c: &Chunk, d: &Chunk) -> bool {
    let figure = c
        .words
        .iter()
        .rfind(|w| w.text.contains(|ch: char| ch.is_ascii_digit()))
        .map_or(c.x0, |w| w.x0);
    let centre = (d.x0 + d.x1) / 2.0;
    wants_deviation(c) && is_deviation(d) && (figure..=c.x1).contains(&centre)
}

/// A table's `lines` with each value cut at its `±` read whole: a column too
/// narrow for `99.7 ± 1.3` sets the deviation under its value, and each of
/// the two lines read as a row of its own. `None` where no value is cut so.
///
/// The deviations are on the next line down that has anything under the
/// value, on the cell's next line ([`NEXT_LINE`]), and that line holds nothing
/// else. One with a label, or a number under a column that is not cut, is the
/// next row, and its numbers are values: `Lead | 0.21 ± | 0.04` over `Zinc |
/// 1.35 | 0.12`, the deviations in a column of their own. It is the same row
/// where figures are set on a line between the two: the row's other values,
/// centred beside a label that wraps as well.
///
/// The value goes on the row's own line: the one it starts on, or a line
/// between the two where the row is centred on that, as it is where the first
/// line starts with a cut value (`99.7 ±` over `1 | 100.7 ± 1.3` over `1.3`)
/// or the label wraps.
fn join_deviations(lines: &[Line], in_band: impl Fn(&Line) -> bool) -> Option<Vec<Line>> {
    let over = |a: &Chunk, b: &Chunk| a.x0 < b.x1 && b.x0 < a.x1;
    let mut joined: Option<Vec<Line>> = None;
    for (i, line) in lines.iter().enumerate().filter(|(_, l)| in_band(l)) {
        for c in line.chunks.iter().filter(|c| wants_deviation(c)) {
            let Some(j) = (i + 1..lines.len())
                .take_while(|&j| lines[j].base - line.base <= line.fs * NEXT_LINE)
                .find(|&j| lines[j].chunks.iter().any(|d| over(c, d)))
            else {
                continue;
            };
            let under = &lines[j].chunks;
            let alone = under
                .iter()
                .all(|d| line.chunks.iter().any(|c| deviation_of(c, d)));
            // A raised mark's line is no line of the row.
            let between = (i + 1..j).find(|&m| lines[m].fs >= line.fs * 0.9);
            let figures = |m: usize| lines[m].chunks.iter().any(|c| is_figure(&c.text));
            if !alone && !between.is_some_and(figures) {
                continue;
            }
            let Some(d) = under.iter().find(|d| deviation_of(c, d)) else {
                continue;
            };
            let mut whole = c.clone();
            whole.text = format!("{} {}", c.text.trim_end(), d.text.trim());
            whole.glyphs.extend(&d.glyphs);
            whole.words.extend(d.words.iter().cloned());
            whole.trailing.extend(&d.trailing);
            whole.x0 = c.x0.min(d.x0);
            whole.x1 = c.x1.max(d.x1);
            whole.y0 = c.y0.min(d.y0);
            whole.y1 = c.y1.max(d.y1);
            whole.reach = whole.reach.max(whole.x1);
            let row = between
                .filter(|_| !alone || wants_deviation(&line.chunks[0]))
                .unwrap_or(i);
            let joined = joined.get_or_insert_with(|| lines.to_vec());
            joined[i].chunks.retain(|k| k.glyphs != c.glyphs);
            joined[j].chunks.retain(|k| k.glyphs != d.glyphs);
            let l = &mut joined[row];
            l.y0 = l.y0.min(whole.y0);
            l.y1 = l.y1.max(whole.y1);
            let at = l.chunks.partition_point(|k| k.x0 < whole.x0);
            l.chunks.insert(at, whole);
        }
    }
    if let Some(joined) = joined.as_mut() {
        joined.retain(|l| !l.chunks.is_empty());
    }
    joined
}

/// [`read`] or [`read_ruled_stack`], the values cut at their `±` read whole
/// ([`join_deviations`]) in a region that reads as a table as it stands. One
/// that does not is left for the page's other readers.
fn read_beside(
    all: &[Line],
    rules: &[Rule],
    region: BBox,
    page: usize,
    own_rules: bool,
) -> Vec<Grid> {
    let grids = read_lines(all, rules, region, page, own_rules, false);
    if grids.is_empty() || !all.iter().any(|l| l.chunks.iter().any(wants_deviation)) {
        return grids;
    }
    let whole = read_lines(all, rules, region, page, own_rules, true);
    if whole.is_empty() {
        grids
    } else {
        whole
    }
}

/// The tables of a region. With `whole`, only where a value in them is cut at
/// its `±`, and then with those values read whole.
fn read_lines(
    all: &[Line],
    rules: &[Rule],
    region: BBox,
    page: usize,
    own_rules: bool,
    whole: bool,
) -> Vec<Grid> {
    let fs = all
        .iter()
        .filter(|l| l.base >= region.y0 && l.y0 <= region.y1)
        .map(|l| l.fs)
        .fold(0.0, f64::max);
    if fs <= 0.0 {
        return Vec::new();
    }
    // The region's lines, the label column taken in on the left: the chunk
    // nearest the region on each of its lines, where those agree.
    let in_band = |l: &Line| l.base >= region.y0 - fs * 0.3 && l.y0 <= region.y1 + fs * 0.3;
    // A rule standing between a chunk and the figures, running far past
    // them both ways, divides them: the page's column divider. What lies
    // across it is the next column's text, not these figures' labels. A
    // table's own column rules stand between its labels and its figures
    // too, but run no further than the table.
    let divided = |l: &Line, c: &Chunk, right: f64| {
        rules.iter().any(|r| {
            r.orientation == crate::rule::Orientation::Vertical
                && r.axis_pos() > c.x1
                && r.axis_pos() < right
                && r.bbox.y0 <= l.y0
                && r.bbox.y1 >= l.base
                && r.bbox.y1 - r.bbox.y0 >= 2.0 * (region.y1 - region.y0)
        })
    };
    // In a stack's region, text under another table's rules is that
    // table's ([`read_ruled_stack`]).
    let ruled_elsewhere = |c: &Chunk| {
        own_rules
            && rules.iter().any(|r| {
                r.orientation == crate::rule::Orientation::Horizontal
                    && r.bbox.x0 <= c.x0
                    && r.bbox.x1 >= c.x1
                    && r.bbox.x1 < region.x0 - fs * 0.5
                    && r.bbox.y0 >= region.y0 - fs
                    && r.bbox.y0 <= region.y1 + fs
            })
    };
    let mut lefts: Vec<f64> = all
        .iter()
        .filter(|l| in_band(l))
        .filter_map(|l| {
            l.chunks
                .iter()
                .filter(|c| c.x1 <= region.x0 + fs && c.x0 < region.x0 - fs)
                .filter(|c| !divided(l, c, region.x0))
                .filter(|c| !ruled_elsewhere(c))
                .max_by(|a, b| a.x1.total_cmp(&b.x1))
                // A statement sets its labels at the margin and its figures
                // at the far side of the page, with or without leaders.
                .filter(|c| region.x0 - c.x1 < (region.x1 - region.x0).max(fs * 40.0))
                .map(|c| c.x0)
        })
        .collect();
    lefts.sort_by(f64::total_cmp);
    // Only a region of figures alone lacks its labels: where the region's
    // rows start with a label, its rules already cover the label column.
    // A block of totals under the items casts no vote, as it casts none on
    // the columns (`items_over_totals`): an invoice labels its items at the
    // margin and its totals within the figures' columns (`Total HT : |
    // 46,68 €` under `P.U. HT`), and three totals outvoted three items. See
    // [`totals_block`].
    let band: Vec<&Line> = all.iter().filter(|l| in_band(l)).collect();
    let left_of = |l: &Line| {
        l.chunks
            .iter()
            .any(|c| c.x1 <= region.x0 + fs && c.x0 < region.x0 - fs)
    };
    let totals_from = totals_block(&band, left_of);
    let starts_with_figures = {
        let firsts: Vec<bool> = band[..totals_from]
            .iter()
            .filter_map(|l| {
                l.chunks
                    .iter()
                    .find(|c| (c.x0 + c.x1) / 2.0 >= region.x0 && (c.x0 + c.x1) / 2.0 <= region.x1)
                    .map(|c| is_figure(&c.text) || is_currency(&c.text))
            })
            .collect();
        firsts.iter().filter(|f| **f).count() * 2 > firsts.len()
    };
    let mut x0 = region.x0;
    if starts_with_figures && lefts.len() >= 2 {
        let median = lefts[lefts.len() / 2];
        if let Some(&l) = lefts.iter().find(|&&l| l >= median - fs * 6.0) {
            x0 = x0.min(l - 0.5);
        }
        // Further columns of labels set close to the left (a code beside a
        // description), where half the region's lines have one.
        let lines_in: Vec<&Line> = all.iter().filter(|l| in_band(l)).collect();
        for _ in 0..4 {
            let picked: Vec<(&Line, &Chunk)> = lines_in
                .iter()
                .filter_map(|l| {
                    // A label's leaders run up to the column beside it, and
                    // it reaches as far as they do.
                    l.chunks
                        .iter()
                        .filter(|c| c.x1 <= x0 + 0.5 && x0 - c.reach.min(x0) < fs * 8.0)
                        .filter(|c| !divided(l, c, region.x0))
                        .filter(|c| !ruled_elsewhere(c))
                        .max_by(|a, b| a.x1.total_cmp(&b.x1))
                        .map(|c| (*l, c))
                })
                .collect();
            if picked.len() * 2 < lines_in.len() || picked.len() < 2 {
                break;
            }
            // Prose set in the page's next column over runs on from line to
            // line, across a gutter narrower than the reach here; a column of
            // codes beside descriptions starts each line afresh.
            let ran = picked
                .windows(2)
                .filter(|w| {
                    let ((a, ca), (b, cb)) = (w[0], w[1]);
                    b.base - a.base <= a.fs.max(b.fs) * NEXT_LINE && runs_on(ca, cb)
                })
                .count();
            if ran >= 2 && ran * 2 >= picked.len() - 1 {
                break;
            }
            let mut more: Vec<f64> = picked.iter().map(|(_, c)| c.x0).collect();
            more.sort_by(f64::total_cmp);
            let median = more[more.len() / 2];
            match more.iter().find(|&&l| l >= median - fs * 6.0) {
                Some(&l) if l < x0 - 1.0 => x0 = l - 0.5,
                _ => break,
            }
        }
    }
    let mut x1 = region.x1;
    // A header label wider than its figures hangs past the last column.
    {
        for l in all
            .iter()
            .filter(|l| l.base < region.y0 && l.base >= region.y0 - fs * 4.0)
        {
            for c in &l.chunks {
                if c.x0 < x1 && c.x1 > x1 && (x1 - c.x0) >= 0.3 * c.width() && c.x1 - x1 < fs * 2.5
                {
                    x1 = c.x1 + 0.5;
                }
            }
        }
    }
    // A frame of full-width rules over and under the region is the table's
    // width: a journal table's top and bottom rules.
    let frame: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.orientation == Orientation::Horizontal)
        .filter(|r| r.bbox.x0 <= region.x0 + fs && r.bbox.x1 >= region.x1 - fs)
        .filter(|r| r.bbox.y0 >= region.y0 - fs * 6.0 && r.bbox.y0 <= region.y1 + fs * 3.0)
        .collect();
    if frame.iter().any(|r| r.bbox.y0 <= region.y0 + fs)
        && frame.iter().any(|r| r.bbox.y0 >= region.y1 - fs)
    {
        x0 = x0.min(frame.iter().map(|r| r.bbox.x0).fold(f64::MAX, f64::min) - 0.5);
        x1 = x1.max(frame.iter().map(|r| r.bbox.x1).fold(f64::MIN, f64::max) + 0.5);
    }
    let mut clipped: Vec<Line> = all.iter().filter_map(|l| clip(l, x0, x1)).collect();
    if whole {
        match join_deviations(&clipped, in_band) {
            Some(joined) => clipped = joined,
            None => return Vec::new(),
        }
    }
    let band: Vec<usize> = (0..clipped.len())
        .filter(|&i| in_band(&clipped[i]))
        .collect();
    if band.len() < 2 {
        return Vec::new();
    }
    // Columns from the rows that end in figures, else from every row of two
    // cells or more.
    let valued: Vec<&Line> = band
        .iter()
        .map(|&i| &clipped[i])
        .filter(|l| values_past_stub(l))
        .collect();
    // A block of totals under the items casts no vote on the columns; its
    // lines are still the table's rows.
    // Where none ends the lines so, a block under a row of the items' sums,
    // its labels set past the items' own.
    let items = items_over_totals(&valued, x0, x1, false)
        .or_else(|| items_over_totals(&valued, x0, x1, true));
    let totals: Vec<f64> = items.as_ref().map_or(Vec::new(), |(_, t)| t.clone());
    let cols0 = if let Some((items, _)) = items {
        columns(&items, x0, x1)
    } else if valued.len() >= 2 {
        columns(&valued, x0, x1)
    } else {
        let ls: Vec<&Line> = band.iter().map(|&i| &clipped[i]).collect();
        columns(&ls, x0, x1)
    };
    if cols0.len() < 2 {
        return Vec::new();
    }
    // How many of the region's lines set a chunk in each column: a column
    // the table's rows fill, or one a line or two happen to.
    let held: Vec<usize> = (0..cols0.len())
        .map(|k| {
            band.iter()
                .filter(|&&i| clipped[i].chunks.iter().any(|c| covered(&cols0, c) == [k]))
                .count()
        })
        .collect();
    let clipped: Vec<Line> = clipped
        .iter()
        .map(|l| split_at_gutters(&cols0, &held, l))
        .collect();
    let value_row = |l: &Line| {
        (fits(&cols0, l) && l.chunks.len() >= 2 && has_figures(&cols0, l))
            || totals.iter().any(|&b| (b - l.base).abs() < 0.01)
    };
    // A line ruled off above and below, as the rows around it are, holding
    // its label and a value in the columns: a row whatever its value says
    // (`Packaging (W x H x D) | 31.4 cm x 10.9 cm x 15.7 cm` among lengths
    // and weights). Rules across most of the region, a line's height or so
    // from it each side.
    let row_rules: Vec<f64> = rules
        .iter()
        .filter(|r| {
            r.orientation == Orientation::Horizontal
                && r.bbox.x1.min(x1) - r.bbox.x0.max(x0) >= 0.3 * (x1 - x0)
        })
        .map(|r| r.axis_pos())
        .collect();
    let boxed = |l: &Line| {
        row_rules
            .iter()
            .any(|&y| y <= l.y0 + 1.0 && l.y0 - y <= fs * 1.5)
            && row_rules
                .iter()
                .any(|&y| y >= l.y1 - 1.0 && y - l.y1 <= fs * 1.5)
    };
    // Only after a row ruled off in the same way: a table ruled row by row.
    // A header ruled above and below, under a table ruled only round its
    // header, is another table's. Its values carry a measure, not only names
    // or years: a header ruled off as its rows are (`(millions) | 2017 |
    // 2016`) starts the next table.
    let ruled_row = |l: &Line, prev: &Line| {
        let values: Vec<&Chunk> = l
            .chunks
            .iter()
            .filter(|c| column_of(&cols0, c).is_some_and(|k| k > 0))
            .collect();
        boxed(prev)
            && boxed(l)
            && fits(&cols0, l)
            && l.chunks.len() >= 2
            && l.chunks.iter().any(|c| column_of(&cols0, c) == Some(0))
            && values
                .iter()
                .any(|c| c.text.chars().any(|ch| ch.is_ascii_digit()))
            && !values.iter().all(|c| is_year(&c.text))
    };
    let label_row = |l: &Line| {
        l.chunks.len() == 1
            && column_of(&cols0, &l.chunks[0]) == Some(0)
            && covered(&cols0, &l.chunks[0]).len() <= 1
    };
    // A section's label in the label column, as [`section_label`] reads one.
    let section = |l: &Line| label_row(l) && section_label(&l.chunks[0].text);
    let running = {
        let ls: Vec<&Line> = band.iter().map(|&i| &clipped[i]).collect();
        running_columns(&cols0, &ls)
    };
    // Each line that carries on a row ruled off on its own.
    let ruled_on = {
        let ls: Vec<&Line> = band.iter().map(|&i| &clipped[i]).collect();
        let on = ruled_rows(&cols0, &band_edges(rules, x0, x1), &ls);
        let mut all = vec![false; clipped.len()];
        for (k, &i) in band.iter().enumerate() {
            all[i] = on[k];
        }
        all
    };
    // A line of figures that are labels over groups of the columns the next
    // line names ([`figures_over_groups`]) is the header's and no row.
    let heads_groups = |i: usize| {
        clipped
            .get(i + 1)
            .is_some_and(|n| figures_over_groups(&cols0, &clipped[i], n))
    };
    // Runs of value rows, up to three label lines between them.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut k = 0;
    while k < band.len() {
        let i = band[k];
        if !value_row(&clipped[i]) || heads_groups(i) {
            k += 1;
            continue;
        }
        let (start, mut end) = (i, i);
        let mut j = k + 1;
        let mut labels = 0;
        while j < band.len() {
            let l = &clipped[band[j]];
            if !row_gap(
                rules,
                x0,
                x1,
                clipped[band[j - 1]].y1,
                l.y0,
                fs,
                label_row(l),
            ) {
                break;
            }
            if value_row(l)
                || ruled_on[band[j]]
                || ruled_row(l, &clipped[band[j - 1]])
                || carries_on(
                    &cols0,
                    &running,
                    j.checked_sub(2).map(|k| &clipped[band[k]]),
                    &clipped[band[j - 1]],
                    l,
                    band.get(j + 1).map(|&n| &clipped[n]),
                )
            {
                end = band[j];
                labels = 0;
            } else if label_row(l)
                && (labels < 3 || {
                    let chain: Vec<&Line> =
                        band[j - labels..=j].iter().map(|&b| &clipped[b]).collect();
                    wraps_by(&clipped[end], &chain)
                })
            {
                labels += 1;
            } else {
                break;
            }
            j += 1;
        }
        runs.push((start, end));
        k = band.iter().position(|&b| b == end).unwrap() + 1;
    }
    // A table set in blocks, each under its own title and opening on the
    // first block's line of column names again (`<16 | 16/17 | 18/19 | <20`
    // under `Bolivia 1994 | Bolivia 2008`, and again under `Colombia 1990 |
    // Colombia 2010`): one run, its blocks read in [`build`]. The title is a
    // header's depth of lines at most, none of them a row
    // ([`titles_a_block`]), set apart as rows are.
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for (start, end) in runs {
        if let Some(prev) = blocks.last_mut() {
            let titles = prev.1 + 1..start;
            if (1..=MAX_HEADER_LINES).contains(&titles.len())
                && titles.clone().all(|i| {
                    titles_a_block(
                        &cols0,
                        &clipped[i],
                        clipped[prev.0].fs.max(clipped[start].fs),
                    ) && clipped[i]
                        .chunks
                        .iter()
                        .any(|c| c.text.chars().filter(|ch| ch.is_alphabetic()).count() >= 2)
                })
                && (prev.1 + 1..=start)
                    .all(|i| row_gap(rules, x0, x1, clipped[i - 1].y1, clipped[i].y0, fs, false))
                && same_cells(&cols0, &clipped[prev.0], &clipped[start])
            {
                prev.1 = end;
                continue;
            }
        }
        blocks.push((start, end));
    }
    let runs = blocks;
    let mut out = Vec::new();
    let mut floor = 0usize;
    if std::env::var_os("FDOC_TEXTGRID_DEBUG").is_some() {
        eprintln!(
            "TEXTGRID read x {x0:.0}..{x1:.0} cols0 {cols0:?} runs {runs:?} band {}",
            band.len()
        );
    }
    for (start, end) in runs {
        // Down past the region: rows that keep to the columns.
        let mut last = end;
        while last + 1 < clipped.len() {
            let next = &clipped[last + 1];
            if !row_gap(
                rules,
                x0,
                x1,
                clipped[last].y1,
                next.y0,
                fs,
                label_row(next),
            ) {
                break;
            }
            if value_row(next)
                || ruled_on[last + 1]
                || ruled_row(next, &clipped[last])
                || carries_on(
                    &cols0,
                    &running,
                    last.checked_sub(1).map(|k| &clipped[k]),
                    &clipped[last],
                    next,
                    clipped.get(last + 2),
                )
                || (value_row(&clipped[last])
                    && wraps_stub(&cols0, &clipped[last], next, clipped.get(last + 2)))
            {
                last += 1;
                continue;
            }
            // Up to three label lines, then a row of values.
            let mut j = last + 1;
            while j < clipped.len()
                && label_row(&clipped[j])
                && (j <= last + 3 || {
                    let chain: Vec<&Line> = clipped[last + 1..=j].iter().collect();
                    wraps_by(&clipped[last], &chain)
                })
            {
                j += 1;
            }
            let resumes = j > last + 1
                && clipped.get(j).is_some_and(|n| {
                    row_gap(rules, x0, x1, clipped[j - 1].y1, n.y0, fs, false) && value_row(n)
                })
                && (last + 1..j).all(|i| {
                    let l = &clipped[i];
                    row_gap(rules, x0, x1, clipped[i - 1].y1, l.y0, fs, section(l))
                });
            if !resumes {
                break;
            }
            last = j;
        }
        // Up: label lines and header lines over the columns, as far as the
        // second rule across the table (the first is the header's own), a
        // caption, or prose.
        let width = x1 - x0;
        let across: Vec<f64> = {
            let mut ys: Vec<f64> = rules
                .iter()
                .filter(|r| r.orientation == Orientation::Horizontal && r.length() >= 0.6 * width)
                .filter(|r| r.bbox.x0 <= x0 + width * 0.4 && r.bbox.x1 >= x1 - width * 0.4)
                // A rule under a header's groups, over the columns past the
                // stub and short of it, is the groups' underline, not one of
                // the table's own rules, which run across its stub too.
                .filter(|r| cols0.first().is_none_or(|c| r.bbox.x0 < c.1))
                .map(|r| r.axis_pos())
                .collect();
            ys.sort_by(f64::total_cmp);
            ys.dedup_by(|a, b| (*a - *b).abs() <= 3.0);
            ys
        };
        // A header framed by rules across the table: one over its first row
        // (label lines aside), one over the header, and between them only
        // header lines, no row of figures and no caption. Inside the frame
        // the walk goes on across a rule (`Pathology | Radiology` ruled off
        // under `Preparation (h)`), across a wide gap (a drug's name and
        // `Number of` set well above `Trials | Patients`), and past its depth;
        // what it takes and where else it stops is the walk's, as before.
        let framed: Option<usize> = {
            let headerish = |l: &Line| {
                let text: String = l
                    .chunks
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                // Labels are a few words, as a section's are; a line ending
                // on a colon introduces what follows, as prose does.
                !is_caption(&text)
                    && l.chunks.iter().all(|c| {
                        c.text.split_whitespace().count() <= SECTION_WORDS
                            && !c.text.trim_end().ends_with(':')
                    })
                    && (!value_row(l)
                        || l.chunks.iter().all(|c| {
                            !is_figure(&c.text)
                                || is_year(&c.text)
                                || is_unit_head(&c.text)
                                || is_sample_size(&c.text)
                        }))
            };
            let ruled =
                |y0: f64, y1: f64| across.iter().copied().filter(move |&r| r > y0 && r < y1);
            // Under the last header line's baseline: brackets descend past a
            // rule drawn close under them (`(95% CI)`).
            let under = |k: usize| ruled(clipped[k - 1].base, clipped[k].y0 + 1.0).next_back();
            // The rule over the first row, label lines between them: the
            // titles of the body's first sections (`Operating activities`), as
            // short as a header's lines. A longer title there (`Selected
            // information for plans with liability for service`) is a
            // block's own, and the walk reads it and what is over it.
            let mut lo = start;
            while lo > floor && label_row(&clipped[lo - 1]) {
                lo -= 1;
            }
            let h = (lo > floor && (lo..start).all(|k| headerish(&clipped[k])))
                .then(|| under(lo))
                .flatten();
            h.and_then(|h| {
                // Up from rule to rule while each band between holds header
                // lines only. The stub holds the header's own head once: a
                // second band with words in the stub is a row ruled off as
                // the rows below it are (`Gender | Male | Female` over `Age
                // at diagnosis | 22 months | 4 years`). A head wrapped across
                // a rule goes on in lower case (`Registration` over `period`)
                // and is still the one head.
                let mut top = None;
                let mut bottom = h;
                let mut i = lo;
                let mut stubbed = 0usize;
                while let Some(r) = across.iter().copied().rfind(|&r| r < bottom - 1.0) {
                    let mut j = i;
                    while j > floor && clipped[j - 1].y0 > r - 1.0 {
                        j -= 1;
                    }
                    if j == i || !(j..i).all(|k| headerish(&clipped[k]) || heads_groups(k)) {
                        break;
                    }
                    if (j..i).any(|k| {
                        clipped[k].chunks.iter().any(|c| {
                            column_of(&cols0, c) == Some(0)
                                && !c.text.trim_start().starts_with(char::is_lowercase)
                        })
                    }) {
                        stubbed += 1;
                        if stubbed > 1 {
                            break;
                        }
                    }
                    top = Some(j);
                    bottom = r;
                    i = j;
                }
                // With no rule over it, a line of figures over groups of the
                // columns is the header's top.
                top.or_else(|| {
                    (floor..lo)
                        .rev()
                        .take(MAX_HEADER_LINES)
                        .take_while(|&k| headerish(&clipped[k]) || heads_groups(k))
                        .find(|&k| heads_groups(k))
                })
            })
        };
        let mut crossed = 0usize;
        // Inside the frame, the line `k` is the header's whatever the
        // walk's limits say: no rule across, gap or depth ends it there.
        let framed_at = |k: usize| framed.is_some_and(|t| k >= t);
        let mut first = start;
        let mut header_seen = 0usize;
        let mut header_named = false;
        // Inside the frame the header's depth counts its levels, a label
        // wrapped over several lines one level (`NNT/` over `NNTp/`, `NNH`
        // and `(95% CI)`): rows of words with no figures stop it as before.
        let mut levels = 0usize;
        let wraps_onto = |above: &Line, cur: &Line| {
            cur.base - above.base <= cur.fs.max(above.fs) * WRAP_LEADING * 1.2
                && cur.chunks.iter().all(|c| {
                    above
                        .chunks
                        .iter()
                        .any(|a| column_of(&cols0, a) == column_of(&cols0, c))
                })
        };
        // A line of the columns' heads set within a line over `l`: words,
        // or years and units, in the columns past the stub and none in it (a
        // title across the table starts in the stub).
        let heads_over = |l: &Line| {
            clipped[floor..]
                .iter()
                .rev()
                .find(|o| o.base < l.base - 1.0)
                .is_some_and(|o| {
                    l.base - o.base <= l.fs.max(o.fs) * WRAP_LEADING
                        && !o.chunks.is_empty()
                        && o.chunks
                            .iter()
                            .all(|c| column_of(&cols0, c).is_some_and(|k| k > 0))
                        && o.chunks.iter().all(|c| {
                            !is_figure(&c.text) || is_year(&c.text) || is_unit_head(&c.text)
                        })
                })
        };
        while first > floor
            && if framed_at(first - 1) {
                levels < MAX_HEADER_LINES
            } else {
                header_seen < MAX_HEADER_LINES
            }
        {
            let above = &clipped[first - 1];
            let cur = &clipped[first];
            if !row_gap(rules, x0, x1, above.y1, cur.y0, fs, section(cur)) && !framed_at(first - 1)
            {
                break;
            }
            if std::env::var_os("FDOC_TEXTGRID_DEBUG").is_some() {
                eprintln!(
                    "  walk above {:?}",
                    above
                        .chunks
                        .iter()
                        .map(|c| (c.text.as_str(), c.x0 as i32, c.x1 as i32))
                        .collect::<Vec<_>>()
                );
            }
            // Labels over groups of the columns the line under them names.
            let groups = groups_named(&cols0, above, cur).is_some() || heads_groups(first - 1);
            let between = across
                .iter()
                .filter(|&&y| y > above.base && y < cur.y0 + 1.0)
                .count();
            // A table ruled round each cell has a rule under the columns'
            // names and one under their groups.
            if crossed + between >= 2 && !framed_at(first - 1) && !groups {
                break;
            }
            // A stub's head beside the columns' own heads may run to a
            // title's length (`Sales Volumes per Day by Products from Ongoing
            // Operations | 2017 | 2016`): set as a title, its longer words
            // capitalised and no sentence's stop in it, beside two heads or
            // more. A line of prose beside a table runs in sentence case.
            let heads_beside = above
                .chunks
                .iter()
                .filter(|d| column_of(&cols0, d).is_some_and(|k| k > 0))
                .count();
            let prose = above.chunks.iter().any(|c| {
                let words = c.text.split_whitespace().count();
                words >= 9
                    && !(heads_beside >= 2
                        && words <= MAX_STUB_HEAD_WORDS
                        && column_of(&cols0, c) == Some(0)
                        && set_as_title(&c.text))
            }) || above.chunks.first().is_some_and(|c| is_caption(&c.text));
            // A caption wrapped over the table: its lines after the first,
            // each the next line under the one before and running on from
            // it, are the caption's.
            let caption_tail = {
                let mut k = first - 1;
                let mut tail = false;
                while k > 0 && first - 1 - k < 3 {
                    let (up, l) = (&clipped[k - 1], &clipped[k]);
                    let runs = l.chunks.len() == 1
                        && l.base - up.base <= l.fs.max(up.fs) * NEXT_LINE
                        && up.chunks.last().is_some_and(|a| runs_on(a, &l.chunks[0]));
                    if !runs {
                        break;
                    }
                    if up.chunks.first().is_some_and(|c| is_caption(&c.text)) {
                        tail = true;
                        break;
                    }
                    k -= 1;
                }
                tail
            };
            if prose || caption_tail {
                break;
            }
            crossed += between;
            let header = above
                .chunks
                .iter()
                .all(|c| !is_figure(&c.text) || is_year(&c.text))
                && above
                    .chunks
                    .iter()
                    .any(|c| column_of(&cols0, c).is_some_and(|k| k > 0))
                && above
                    .chunks
                    .iter()
                    .all(|c| c.x0 >= x0 - fs && c.x1 <= x1 + fs);
            // A label line under the header, or a stub wrapped above it.
            let stub = label_row(above)
                && (header_seen == 0
                    || (cur.base - above.base <= cur.fs * WRAP_LEADING
                        && cur.chunks.iter().any(|c| column_of(&cols0, c) == Some(0))));
            // Over a header that names the columns, only a banner (a label
            // across some of them, or with its own rule beneath, however
            // near the header under it the rule is drawn) or a label wrapped
            // tight above one of them belongs to it; a title across the
            // table, or a line of text across its gutters, does not.
            let ncols0 = cols0.len();
            let names_columns =
                |l: &Line| fits(&cols0, l) && l.chunks.len() * 2 >= ncols0 && l.chunks.len() >= 2;
            let banner_chunk = |c: &Chunk| {
                let ks = covered(&cols0, c);
                ((2..ncols0).contains(&ks.len()) && ks[0] > 0)
                    || rules.iter().any(|r| {
                        r.orientation == Orientation::Horizontal
                            && r.bbox.y0 >= above.base - fs * 0.2
                            && r.bbox.y0 < cur.y0
                            && r.bbox.x0 <= (c.x0 + c.x1) / 2.0
                            && r.bbox.x1 >= (c.x0 + c.x1) / 2.0
                            && r.length() >= c.width() * 1.5
                            && covered(
                                &cols0,
                                &Chunk {
                                    x0: r.bbox.x0,
                                    x1: r.bbox.x1,
                                    ..c.clone()
                                },
                            )
                            .len()
                                >= 2
                    })
            };
            let wrapped = fits(&cols0, above) && cur.base - above.base <= cur.fs * WRAP_LEADING;
            // Labels in the columns the header below leaves empty (a stub
            // centred across its lines), or wrapped onto a label below them.
            let taken_cols: Vec<usize> = (first..start)
                .flat_map(|i| {
                    clipped[i]
                        .chunks
                        .iter()
                        .filter_map(|c| column_of(&cols0, c))
                })
                .collect();
            let fills_gap = |c: &Chunk| {
                covered(&cols0, c).len() <= 1 && {
                    let k = column_of(&cols0, c);
                    k.is_some_and(|k| !taken_cols.contains(&k))
                        || (first..start).any(|i| {
                            clipped[i].base - above.base <= clipped[i].fs * WRAP_LEADING * 1.2
                                && clipped[i].chunks.iter().any(|d| column_of(&cols0, d) == k)
                        })
                }
            };
            let banner = above.chunks.iter().all(&banner_chunk);
            let fills_gaps = above.chunks.iter().all(|c| banner_chunk(c) || fills_gap(c));
            // A stub's head set down the header's lines beside the columns'
            // heads, centred on them or wrapped over two (`Solution Name`
            // beside `Mass of` over `Sample (mg)`, `Time` over `(min)`):
            // a label's few words in the stub the lines under it leave
            // empty, or hold the rest of, within a line of the line under it.
            // A line ending a sentence (`… were:`, `… and disposal.`) is the
            // prose over the table. Down the header means between its lines,
            // over the stub's own labels: the columns' heads go on over it
            // too, as a chart's labels, a caption beside the table or a title
            // beside a one-line header do not. Or across the header's one
            // line: a stub's head of two lines centred on it, the first over
            // it and the second under it, each within a line of it
            // (`Sequence` over `Oxy. | Octo. | …` over `Date`). That line
            // names the columns in words: beside a line of units (`(%)`)
            // or of periods (`FY25 | FY24`) under the names, a label is the
            // first section's, or prose run beside a chart's labels.
            let straddles = |l: &Line| {
                !cur.chunks.is_empty()
                    && cur.chunks.iter().all(in_words)
                    && !cur.chunks.iter().any(|c| column_of(&cols0, c) == Some(0))
                    && (first + 1..start).any(|i| {
                        let n = &clipped[i];
                        n.base > cur.base
                            && n.base - cur.base <= n.fs * WRAP_LEADING
                            && n.base - l.base <= n.fs * WRAP_LEADING * 1.2
                            && n.chunks.iter().any(|c| column_of(&cols0, c) == Some(0))
                    })
            };
            let stub = stub
                || label_row(above)
                    && header_seen > 0
                    && cur.base - above.base <= cur.fs * WRAP_LEADING
                    && above.chunks[0].text.split_whitespace().count() <= SECTION_WORDS
                    && !ends_a_sentence(&above.chunks[0].text)
                    && (above.fs - cur.fs).abs() <= cur.fs * HEAD_SIZE
                    && cols0
                        .first()
                        .is_some_and(|s| above.chunks[0].x1 > s.0 && above.chunks[0].x0 < s.1)
                    && fills_gap(&above.chunks[0])
                    && (heads_over(above) || straddles(above));
            if header_named && !(banner || wrapped || fills_gaps || groups) {
                break;
            }
            if value_row(above) && !groups {
                header_seen = 0;
                header_named = false;
            } else if header || groups {
                header_seen += 1;
                if !wraps_onto(above, cur) {
                    levels += 1;
                }
                header_named |= names_columns(above);
            } else if stub {
                if header_seen > 0 {
                    header_seen += 1;
                }
            } else {
                break;
            }
            first -= 1;
        }
        // Label lines above with no header over them are not the table's.
        while first < start
            && label_row(&clipped[first])
            && !(first..start).any(|i| {
                clipped[i]
                    .chunks
                    .iter()
                    .any(|c| column_of(&cols0, c).is_some_and(|k| k > 0))
            })
        {
            first += 1;
        }
        floor = last + 1;
        let lines: Vec<&Line> = (first..=last).map(|i| &clipped[i]).collect();
        if let Some(g) = build(lines, rules, x0, x1, page) {
            out.push(g);
        }
    }
    out
}

/// Regions of horizontal rules inside `within`, joined where they sit side
/// by side or one over another: one table's underlines, apart from the
/// next table's across a page column's gutter.
pub fn rule_regions(rules: &[Rule], within: &BBox) -> Vec<BBox> {
    let hs: Vec<BBox> = rules
        .iter()
        .filter(|r| r.orientation == Orientation::Horizontal)
        .map(|r| r.bbox)
        .filter(|b| {
            b.x1 >= within.x0 - 1.0
                && b.x0 <= within.x1 + 1.0
                && b.y1 >= within.y0 - 1.0
                && b.y0 <= within.y1 + 1.0
        })
        .collect();
    let mut groups: Vec<BBox> = Vec::new();
    for b in hs {
        groups.push(b);
        // Merge to a fixed point.
        loop {
            let mut merged = false;
            'outer: for i in 0..groups.len() {
                for j in (i + 1)..groups.len() {
                    let (a, c) = (groups[i], groups[j]);
                    let xgap = (a.x0.max(c.x0) - a.x1.min(c.x1)).max(0.0);
                    if xgap <= RULE_JOIN {
                        groups[i] = BBox {
                            x0: a.x0.min(c.x0),
                            y0: a.y0.min(c.y0),
                            x1: a.x1.max(c.x1),
                            y1: a.y1.max(c.y1),
                        };
                        groups.remove(j);
                        merged = true;
                        break 'outer;
                    }
                }
            }
            if !merged {
                break;
            }
        }
    }
    groups
}

/// Widest gap between two rules of one table, in points: the space between
/// a statement's figure columns, short of a page column's gutter.
const RULE_JOIN: f64 = 24.0;

/// How much further the next row stands under a wrapped cell's line than
/// that line under its cell: a row pitch with space between rows, a quarter
/// more than the leading at least, beyond the point or so that the tops of
/// words move with their letters.
const TIGHT_WRAP: f64 = 1.25;

/// Whether a label line runs on into the next line, rather than naming the
/// rows under it: the next line starts mid-phrase, or this one ends on a
/// word that wants one; and a bold line over a plain one is a heading.
fn continues(l: &Line, n: &Line) -> bool {
    let (Some(a), Some(b)) = (l.chunks.first(), n.chunks.first()) else {
        return false;
    };
    runs_on(a, b)
}

/// Rules across most of a table's width, `x0..x1` ([`BAND_RULE_SPAN`]): the
/// edges of its ruled bands, down the page. A rule drawn a cell at a time is
/// one rule where its pieces touch; the underlines of a statement's figures,
/// a gutter between each, are not.
fn band_edges(rules: &[Rule], x0: f64, x1: f64) -> Vec<f64> {
    let mut hs: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.orientation == Orientation::Horizontal)
        .collect();
    hs.sort_by(|a, b| a.axis_pos().total_cmp(&b.axis_pos()));
    let mut levels: Vec<(f64, Vec<(f64, f64)>)> = Vec::new();
    for r in hs {
        match levels.last_mut() {
            Some((axis, pieces)) if r.axis_pos() - *axis <= 1.0 => {
                pieces.push((r.bbox.x0, r.bbox.x1))
            }
            _ => levels.push((r.axis_pos(), vec![(r.bbox.x0, r.bbox.x1)])),
        }
    }
    let mut ys = Vec::new();
    for (axis, mut pieces) in levels {
        pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut stretches: Vec<(f64, f64)> = Vec::new();
        for (a, b) in pieces {
            match stretches.last_mut() {
                Some((_, hi)) if a <= *hi + 1.0 => *hi = hi.max(b),
                _ => stretches.push((a, b)),
            }
        }
        if stretches
            .iter()
            .any(|&(a, b)| b.min(x1) - a.max(x0) >= BAND_RULE_SPAN * (x1 - x0))
        {
            ys.push(axis);
        }
    }
    ys
}

/// Each chunk of `l` set under one of `row`'s cells: starting where the
/// cell starts and ending short of the next, or within the cell's extent, to
/// half the type's size (`FSN:` under an item's name, `CST` under `14.50%`).
fn under_cells(row: &Line, l: &Line) -> bool {
    let slack = row.fs * 0.5;
    l.chunks.iter().all(|c| {
        row.chunks.iter().enumerate().any(|(t, a)| {
            let next = row.chunks.get(t + 1).map_or(f64::MAX, |n| n.x0);
            ((c.x0 - a.x0).abs() <= slack && c.x1 < next)
                || (c.x0 >= a.x0 - slack && c.x1 <= a.x1 + slack)
        })
    })
}

/// Rows ruled off on their own, several lines tall: for each of `lines`,
/// whether it carries on the row above it inside one band between two rules
/// across the table (`edges`, [`band_edges`]). The band opens on the row's
/// first line, a line of figures past the stub, and a rule closes it; none of
/// its further lines sets a figure under one of those. An item's codes and
/// notes under its name, the kind of a tax under its rate (`CST` under
/// `14.50%`), all drawn between the rules round the item's row.
///
/// Only where the rules part every row: where any band holds two lines with
/// a figure in one column, the rules part groups of rows, or a journal
/// table's header from its body, and a line under a row in its band may name
/// the rows after it (`Financed by` under `Employed capital`). Then every
/// line stays as it reads.
fn ruled_rows(cols: &[(f64, f64)], edges: &[f64], lines: &[&Line]) -> Vec<bool> {
    let mut out = vec![false; lines.len()];
    // A figure, or a dash for none, bracketed or not (`(—)` under `91`).
    let figure = |c: &Chunk| {
        let t = c.text.trim();
        let bare = t
            .strip_prefix('(')
            .and_then(|t| t.strip_suffix(')'))
            .unwrap_or(t);
        (is_figure(t) || is_figure(bare)) && !is_year(t)
    };
    let figures_in = |l: &Line| -> Vec<usize> {
        l.chunks
            .iter()
            .filter(|c| figure(c))
            .filter_map(|c| column_of(cols, c))
            .filter(|&k| k > 0)
            .collect()
    };
    let mut held: Vec<(usize, usize)> = Vec::new(); // (band, column)
    for l in lines {
        let band = edges.iter().filter(|&&y| y <= l.y0 + 1.0).count();
        let figs = figures_in(l);
        if figs.iter().any(|&k| held.contains(&(band, k))) {
            return out;
        }
        held.extend(figs.into_iter().map(|k| (band, k)));
    }
    for (i, first) in lines.iter().enumerate() {
        let figured: Vec<usize> = first
            .chunks
            .iter()
            .filter(|c| figure(c))
            .filter_map(|c| column_of(cols, c))
            .filter(|&k| k > 0)
            .collect();
        if figured.len() < 2 {
            continue;
        }
        let Some(top) = edges
            .iter()
            .copied()
            .filter(|&y| y <= first.y0 + 1.0)
            .reduce(f64::max)
        else {
            continue;
        };
        if i > 0 && lines[i - 1].y1 > top + 1.0 {
            continue;
        }
        let Some(bottom) = edges.iter().copied().find(|&y| y >= first.y1 - 1.0) else {
            continue;
        };
        // A band beside it, the next one down or up, opens on a line of
        // figures as well: the table is ruled row by row, not only round its
        // header and its foot.
        let opens_on_figures = |lo: f64, hi: f64| {
            lines
                .iter()
                .find(|l| l.y0 >= lo - 1.0 && l.y1 <= hi + 1.0)
                .is_some_and(|l| has_figures(cols, l))
        };
        let below = edges
            .iter()
            .copied()
            .find(|&y| y > bottom + 1.0)
            .is_some_and(|next| opens_on_figures(bottom, next));
        let above = edges
            .iter()
            .copied()
            .filter(|&y| y < top - 1.0)
            .reduce(f64::max)
            .is_some_and(|prev| opens_on_figures(prev, top));
        if !below && !above {
            continue;
        }
        let inside: Vec<usize> = (i + 1..lines.len())
            .take_while(|&k| lines[k].y1 <= bottom + 1.0)
            .collect();
        let under = |l: &Line| {
            l.chunks
                .iter()
                .any(|c| figure(c) && column_of(cols, c).is_some_and(|k| figured.contains(&k)))
        };
        // The row's lines, one under the next a line's gap apart, the rule
        // just under the last, each set under the row's cells: a band left
        // open under a total, over the page's paragraphs down to the next
        // table's rule, is no row.
        let gap = first.fs;
        let close = inside.iter().all(|&k| lines[k].y0 - lines[k - 1].y1 <= gap)
            && inside
                .last()
                .is_some_and(|&k| bottom - lines[k].y1 <= 2.0 * gap)
            && inside.iter().all(|&k| under_cells(first, lines[k]));
        if close && inside.iter().all(|&k| !under(lines[k])) {
            for k in inside {
                out[k] = true;
            }
        }
    }
    out
}

/// A line that carries on the cells of the line above it, in columns that
/// are cells and not prose ([`running_columns`]): the next line under it
/// ([`NEXT_LINE`]), nothing in the stub column and no figure,
/// each of its words in a column the line above fills, running on from what
/// stands there ([`runs_on`]), or qualifying a cell of words
/// ([`qualifies`]; a number's line under it, `3` over `(mg/m )`, is a unit's
/// broken superscript, not a wrapped name). A name or a description wrapped
/// onto a second line, its row's other cells done on the first.
///
/// Or, under a cell of words, alone on its line between two rows of figures
/// and within the extent of the cell's first line (the line a wrap fills, to
/// half the type's size),
/// set tighter under that cell than the next row's cell in its column is
/// under it ([`TIGHT_WRAP`]): a cell's own leading, inside its row, where the
/// row pitch parts rows. So a wrapped cell's second line that starts afresh
/// carries on its cell (`Gallinarum Pullorum` over `CDC1983 67`), where a
/// label naming the rows under it sits as near to them.
///
/// Or a row's cells, two or more, wrapped together, the stub's among them: under a row of
/// amounts and set as tight under it, no amount on the line, each chunk
/// within its column's cell above (`Fund Act` beside `F.Y. 2017-18`).
fn carries_on(
    cols: &[(f64, f64)],
    running: &[bool],
    before: Option<&Line>,
    above: &Line,
    l: &Line,
    below: Option<&Line>,
) -> bool {
    let fs = l.fs.max(above.fs);
    let d = l.base - above.base;
    // One cell's line between two rows of figures: the table's own rows on
    // both sides, not labels about a drawing.
    let figured = |ln: &Line| ln.chunks.iter().any(|c| is_figure(&c.text));
    let between_rows = l.chunks.len() == 1 && figured(above) && below.is_some_and(figured);
    // Or a row's cells, two or more, wrapped together onto the next line,
    // the stub's label among them (`Fund Act` under `Employee Provident`,
    // beside `F.Y. 2017-18` under `F.Y. 2006-07 to F.Y. 2007-08,`). One
    // label alone on a line (a total's, a band's title) is its own row.
    // Under a row of
    // amounts, no amount on it, each of its chunks within the line of the
    // row's cell in its column, and set tighter under the row than the
    // lines around them are set apart ([`TIGHT_WRAP`]): the next under it,
    // the row under the line before it (`before`). A group's label under a
    // row stands a row's pitch below it (`Investments` under `Tangible
    // assets`).
    // An amount: a figure with no letters, or with its currency's code
    // (`CHF 382.00`); a period's `F.Y. 2017-18` is a cell's words.
    let amount = |c: &Chunk| {
        let t = c.text.trim();
        let code = |w: &str| w.len() == 3 && w.chars().all(|ch| ch.is_ascii_uppercase());
        is_figure(t)
            && (!t.chars().any(char::is_alphabetic)
                || t.split_once(' ').is_some_and(|(a, b)| code(a) || code(b)))
    };
    let wrapped_row = l.chunks.len() >= 2
        && above.chunks.iter().any(amount)
        && below.is_some_and(|n| d * TIGHT_WRAP < n.base - l.base)
        && before.is_none_or(|p| d * TIGHT_WRAP < above.base - p.base)
        && l.chunks.iter().all(|c| {
            !amount(c)
                && column_of(cols, c).is_some_and(|k| {
                    !running.get(k).copied().unwrap_or(false)
                        && cell_in(cols, above, k)
                            .is_some_and(|a| c.x0 >= a.x0 - fs * 0.5 && c.x1 <= a.x1 + fs * 0.5)
                })
        });
    d > 0.0
        && d <= fs * NEXT_LINE
        && !l.chunks.is_empty()
        && fits(cols, l)
        && (wrapped_row
            || l.chunks.iter().all(|c| {
                let Some(k) = column_of(cols, c).filter(|&k| k > 0) else {
                    return false;
                };
                !running.get(k).copied().unwrap_or(false)
                    && !is_figure(&c.text)
                    && cell_in(cols, above, k).is_some_and(|a| {
                        // Within the cell's first line, which the wrap filled.
                        let under = c.x0 >= a.x0 - fs * 0.5 && c.x1 <= a.x1 + fs * 0.5;
                        let tight = between_rows
                            && under
                            && below.and_then(|n| cell_in(cols, n, k)).is_some_and(|n| {
                                let up = c.y0 - a.y0;
                                up > 0.0 && up * TIGHT_WRAP < n.y0 - c.y0
                            });
                        // A wrapped name: the cell above holds words.
                        let named = !is_figure(&a.text) && a.text.chars().any(char::is_alphabetic);
                        runs_on(a, c) || (named && (tight || qualifies(a, c)))
                    })
            }))
}

/// Whether `l`, a line of one chunk in the stub column, carries on the
/// label of the row above it, `above`: an item's name and the line under it
/// that describes it (`Widget, small` over `steel, boxed in tens`, `Setup
/// service` over `on site, half day`) in a smaller type, set looser than a
/// cell's own leading, so [`carries_on`] and a wrap's leading miss it.
///
/// It is set smaller than the row, as an item's details are, and its words
/// run on from the label's ([`runs_on`]: in lower case, or after a word that
/// wants more) or give a field of the item, a label and its coded value
/// (`Serial no: KX-2240`). A paragraph's next line, running on beside a
/// column of figures, is set in the paragraph's own size; a label naming
/// the rows under it, set small as some tables set them, opens on a capital
/// and holds no value of its own (`The LC network`, `No of visits:`). It stands within the label's extent, not hung
/// out to the left as a group's label is, within the next line
/// ([`NEXT_LINE`]), and nearer the row above than the line below it: a label
/// over the next row stands nearer that row.
fn wraps_stub(cols: &[(f64, f64)], above: &Line, l: &Line, below: Option<&Line>) -> bool {
    let [c] = &l.chunks[..] else {
        return false;
    };
    if column_of(cols, c) != Some(0) || covered(cols, c).len() > 1 || is_figure(&c.text) {
        return false;
    }
    let Some(a) = cell_in(cols, above, 0) else {
        return false;
    };
    if is_figure(&a.text) || !a.text.chars().any(char::is_alphabetic) || (c.bold && !a.bold) {
        return false;
    }
    let fs = l.fs.max(above.fs);
    let d = l.base - above.base;
    let smaller = l.fs < above.fs * (1.0 - HEAD_SIZE * 0.5);
    d > 0.0
        && d <= fs * NEXT_LINE
        && c.x0 >= a.x0 - l.fs * 0.5
        && cols.get(1).is_none_or(|next| c.x1 < next.0)
        && smaller
        && (runs_on(a, c) || crate::heading::field_on_its_line(&c.text))
        && below.is_none_or(|n| d < n.base - l.base)
}

/// Whether a cell's line `b` is a qualifier of the cell above, `a`: a
/// bracket opening on a lowercase word (`Uracil` over `(extracellular)`), as
/// a line opening mid-phrase runs on ([`runs_on`]). A list's enumerator in
/// brackets (`(a)`, `(iv)`) starts an item; a bold line over a plain one is a
/// heading.
fn qualifies(a: &Chunk, b: &Chunk) -> bool {
    (!a.bold || b.bold)
        && b.text
            .strip_prefix('(')
            .is_some_and(|r| r.starts_with(|c: char| c.is_lowercase()))
        && !crate::table::enumerator(b.text.split_whitespace().next().unwrap_or(""))
}

/// A line's last chunk in column `k`.
fn cell_in<'a>(cols: &[(f64, f64)], l: &'a Line, k: usize) -> Option<&'a Chunk> {
    l.chunks.iter().rfind(|a| column_of(cols, a) == Some(k))
}

/// Whether a line is a block's title, not a row: figures (years aside) in
/// fewer than half the columns (`Kenya | 1993 | 2008/9 | Average annual %
/// rate of change` over thirteen columns). And set in the table's type,
/// `fs`: a line set larger, as a heading is, opens the document's next
/// section and a table of its own (`23 DESPESAS OPERACIONAIS` between two
/// notes' tables, each opening on `31/12/24 | 31/12/23`).
fn titles_a_block(cols: &[(f64, f64)], l: &Line, fs: f64) -> bool {
    let figures = l
        .chunks
        .iter()
        .filter(|c| is_figure(&c.text) && !is_year(&c.text))
        .count();
    figures * 2 < cols.len() && l.fs <= fs * (1.0 + crate::heading::HEADING_SIZE_MARGIN)
}

/// Whether a line can name a table's columns: nothing in the stub (a row of
/// data names itself there), names over half the columns or more, and no
/// plain number among them. Bounds and ranges name columns (`<16 | 16/17 |
/// <20`); a chart's ticks (`3 | 3`) and a formula's subscripts (`0 | 0 | 0`)
/// do not.
fn names_columns(cols: &[(f64, f64)], l: &Line) -> bool {
    let plain = |t: &str| t.replace([',', ' '], "").parse::<f64>().is_ok();
    !l.chunks.iter().any(|c| column_of(cols, c) == Some(0))
        && l.chunks.len() * 2 >= cols.len()
        && !l.chunks.iter().any(|c| plain(&c.text))
}

/// Whether two lines set the same words in the same columns, nothing in the
/// stub: a line of column names restated (`< 20` and `<20` alike). A row of
/// data names itself in the stub, however often it recurs (`Number of
/// patients | 909 | 462` under each characteristic).
fn same_cells(cols: &[(f64, f64)], a: &Line, b: &Line) -> bool {
    let words = |c: &Chunk| c.text.split_whitespace().collect::<String>();
    names_columns(cols, a)
        && a.chunks.len() >= 2
        && a.chunks.len() == b.chunks.len()
        && a.chunks.iter().zip(&b.chunks).all(|(x, y)| {
            column_of(cols, x).is_some()
                && column_of(cols, x) == column_of(cols, y)
                && words(x) == words(y)
        })
}

/// The columns whose text runs on across the table's rows: on the lines
/// that open a row, a label in the stub column, the column's text runs on
/// from the line above in half of them, two at least. That is a page's prose
/// read in beside the table, its sentences carried down through the rows; a
/// table's cells start afresh on each row.
fn running_columns(cols: &[(f64, f64)], lines: &[&Line]) -> Vec<bool> {
    let mut opened = vec![0usize; cols.len()];
    let mut ran = vec![0usize; cols.len()];
    for w in lines.windows(2) {
        let (up, l) = (w[0], w[1]);
        if !l.chunks.iter().any(|c| column_of(cols, c) == Some(0)) {
            continue;
        }
        let near = l.base - up.base <= l.fs.max(up.fs) * NEXT_LINE;
        for c in &l.chunks {
            let Some(k) = column_of(cols, c).filter(|&k| k > 0) else {
                continue;
            };
            opened[k] += 1;
            if near
                && up
                    .chunks
                    .iter()
                    .rfind(|a| column_of(cols, a) == Some(k))
                    .is_some_and(|a| runs_on(a, c))
            {
                ran[k] += 1;
            }
        }
    }
    (0..cols.len())
        .map(|k| ran[k] >= 2 && ran[k] * 2 >= opened[k])
        .collect()
}

/// Whether text `b`, on the next line, runs on from `a`: it starts
/// mid-phrase, or `a` ends on a word or mark that wants more; not after a
/// colon, and not from a bold line into a plain one (a heading).
fn runs_on(a: &Chunk, b: &Chunk) -> bool {
    let t = a.text.trim_end();
    if t.ends_with(':') || (a.bold && !b.bold) {
        return false;
    }
    let last = t.rsplit(' ').next().unwrap_or("").to_lowercase();
    b.text.starts_with(|c: char| c.is_lowercase())
        || t.ends_with([',', '-', '–', '(', '&', '/'])
        || matches!(
            last.as_str(),
            "and"
                | "or"
                | "of"
                | "from"
                | "for"
                | "to"
                | "in"
                | "on"
                | "by"
                | "with"
                | "per"
                | "the"
                | "a"
                | "an"
                | "at"
                | "before"
                | "after"
                | "less"
                | "net"
                | "into"
                | "under"
                | "over"
                | "than"
                | "through"
                | "between"
                | "within"
                | "without"
                | "during"
                | "across"
                | "via"
        )
}

/// `Table 2: …`, `TABLE 4.` — a caption, set over the table, not in it.
fn is_caption(t: &str) -> bool {
    let mut w = t.split_whitespace();
    let first = w.next().unwrap_or("").to_lowercase();
    matches!(
        first.as_str(),
        "table" | "tab." | "exhibit" | "schedule" | "figure" | "fig." | "chart" | "graph"
    ) && w.next().is_some_and(|n| {
        n.chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit() || c.is_uppercase())
    })
}

/// A year, or a span of years (`2019-2020`, `2014–19`): a header's label,
/// not a figure.
fn is_year(t: &str) -> bool {
    let t = t.trim();
    // A year with its note's mark (`2007(1)`, `2004(b)`, `2008*`) is a year.
    let t = strip_note_mark(t);
    let year = |s: &str| s.len() == 4 && s.parse::<u32>().is_ok_and(|y| (1900..2100).contains(&y));
    if year(t) {
        return true;
    }
    match t.split_once(['-', '–', '/']) {
        Some((a, b)) => {
            year(a) && (year(b) || (b.len() == 2 && b.chars().all(|c| c.is_ascii_digit())))
        }
        None => false,
    }
}

/// `t` without a note's mark after it: a letter or one or two digits in
/// brackets (`(1)`, `(b)`), or a run of `*`, `†`, `‡`, `§`.
fn strip_note_mark(t: &str) -> &str {
    let t = t.trim_end_matches(['*', '†', '‡', '§']).trim_end();
    if let Some(open) = t.rfind('(') {
        let inner = &t[open + 1..];
        if let Some(mark) = inner.strip_suffix(')') {
            if !mark.is_empty()
                && mark.chars().count() <= 2
                && mark.chars().all(|c| c.is_alphanumeric())
            {
                return t[..open].trim_end();
            }
        }
    }
    t
}

/// A sample's size set over its column (`n = 59`, `(n=735)`, `N=104`):
/// the column's population, a header's line, not a value.
fn is_sample_size(t: &str) -> bool {
    let t = t
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();
    let Some(rest) = t.strip_prefix(['n', 'N']) else {
        return false;
    };
    let Some(count) = rest.trim_start().strip_prefix('=') else {
        return false;
    };
    let count = count.trim();
    !count.is_empty()
        && count
            .chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == ' ')
}

/// Whether a column's head is a unit of what its cells count: a percentage,
/// a count (`n`, `N`, `No.`), both (`n (%)`), or a confidence interval
/// (`95% CI`).
fn is_unit_head(t: &str) -> bool {
    let t: String = t.split_whitespace().collect();
    let t = t.trim_start_matches('(').trim_end_matches(')');
    matches!(
        t,
        "%" | "n" | "N" | "No." | "no." | "n(%)" | "N(%)" | "No.(%)" | "CI"
    ) || t
        .strip_suffix("%CI")
        .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Whether text names a share by its symbol: `% RSD`, `% GDP`.
fn names_a_share(t: &str) -> bool {
    t.trim()
        .strip_prefix("% ")
        .is_some_and(|w| w.trim().len() == 3 && w.trim().chars().all(|c| c.is_ascii_uppercase()))
}

/// Whether text names a column rather than giving a value in it: it opens on
/// a letter (`Day 0`, `U11`, `T1 (*)`), or is a unit or a count of what the
/// column gives (`% RSD`, `(%)`, `95% CI`, `n = 59`), or a year. A value opens
/// on its figure, whatever unit follows it; a code for no value (`ND`), a
/// currency's before its amount (`GBP 3.29`) and an equation (`y = 5.2x`)
/// are values too.
fn names_a_column(t: &str) -> bool {
    let t = t.trim();
    if is_year(t) || is_sample_size(t) || is_unit_head(t) || is_unit_in_parens(t) {
        return true;
    }
    let opens = t.trim_start_matches(['(', '%', ' ']);
    let bare = !t.chars().any(|c| c.is_ascii_digit());
    let amount = t.split_once(' ').is_some_and(|(code, rest)| {
        code.len() == 3 && code.chars().all(|c| c.is_ascii_uppercase()) && is_figure(rest)
    });
    opens.starts_with(char::is_alphabetic) && !t.contains('=') && !amount && !(bare && is_figure(t))
}

/// A unit set in parentheses (`(µg/L)`, `(m s−1)`): no figure's value but
/// the symbol of what a column's figures count. In its parentheses alone,
/// two letters or more (a value's letter or a note's, `(F1)`, `(2b)`, is no
/// unit's symbol), no more digits than letters (an exponent's, or a letter
/// a scan's text layer misread), no decimal number (`(3.2 m)` is a value)
/// and no `%` (`(95% CI)` states a figure): letters, digits and the signs
/// units are written with.
fn is_unit_in_parens(t: &str) -> bool {
    let Some(inner) = t.trim().strip_prefix('(').and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    let letters = inner.chars().filter(|c| c.is_alphabetic()).count();
    let digits = inner.chars().filter(|c| c.is_ascii_digit()).count();
    let cs: Vec<char> = inner.chars().collect();
    let decimal = cs
        .windows(3)
        .any(|w| w[0].is_ascii_digit() && matches!(w[1], '.' | ',') && w[2].is_ascii_digit());
    letters >= 2
        && digits <= letters
        && !decimal
        && inner.chars().all(|c| {
            c.is_alphanumeric() || matches!(c, '/' | '·' | '-' | '−' | '^' | '°' | ' ' | '²' | '³')
        })
}

/// Whether a column's head is set in words: a word of three letters or
/// more in it (`Oxy.`, `Criteria`), not a unit (`(%)`), a period (`FY25`)
/// or a figure alone.
fn in_words(c: &Chunk) -> bool {
    c.text
        .split(|ch: char| !ch.is_alphabetic())
        .any(|w| w.chars().count() >= 3)
}

/// Whether the figures of the line `l` are labels over groups of the columns
/// that the next line, `names`, names: a dose, a date or a share for each
/// (`50% | 71% | 100%` over `A | B | A | B | A | B`, `30.06.2023 |
/// 30.06.2024` over `Courant | Non courant` twice). Two or more past the
/// stub, all of them figures, each centred on its own run of the names, and
/// the names, none a figure, the same from run to run. The labels differ, or
/// are sizes (`(n = 85)` twice): one that repeats as the names do is the
/// first line of a name (`11–20` over `days` in each). What stands in the
/// stub beside them is a head, not the end of the text over the table. Read
/// from the two lines alone: where the rows under them give one value for a
/// group, the columns are not yet parted.
fn figures_over_groups(cols: &[(f64, f64)], l: &Line, names: &Line) -> bool {
    let past = |l: &Line| -> Vec<Chunk> {
        l.chunks
            .iter()
            .filter(|c| column_of(cols, c) != Some(0))
            .cloned()
            .collect()
    };
    let (labels, names) = (past(l), past(names));
    let n = labels.len();
    if n < 2 || names.len() < 2 * n || names.len() % n != 0 {
        return false;
    }
    let run = names.len() / n;
    let differ = |k: usize| {
        is_sample_size(&labels[k].text)
            || labels[..k]
                .iter()
                .all(|c| c.text.trim() != labels[k].text.trim())
    };
    let runs_on =
        |c: &Chunk| c.text.trim_start().starts_with(char::is_lowercase) || ends_a_sentence(&c.text);
    (0..n).all(differ)
        && !l
            .chunks
            .iter()
            .any(|c| column_of(cols, c) == Some(0) && runs_on(c))
        && labels.iter().all(|c| is_figure(&c.text))
        && names.iter().all(|c| !is_figure(&c.text))
        && (run..names.len()).all(|k| names[k].text.trim() == names[k - run].text.trim())
        && labels.iter().zip(names.chunks(run)).all(|(c, g)| {
            let (x0, x1) = (g[0].x0, g[run - 1].x1);
            ((c.x0 + c.x1) - (x0 + x1)).abs() / 2.0 <= (x1 - x0) * GROUP_OFF_CENTRE
        })
}

/// How far a group's label of figures stands off the middle of its columns'
/// names, of their width. Names set flush right in their columns put their
/// middle to the right of the columns' own. Short of a quarter: a label over
/// one of two names stands that far off at least.
const GROUP_OFF_CENTRE: f64 = 0.2;

/// The columns each label of the line `l` names, where they are groups of the
/// columns `names` names: two labels or more, words less than a space apart
/// read as one, over as many runs of the columns past the stub, each centred
/// on its run, where the columns' names repeat from run to run (`Microwave |
/// Soxhlet` over `µg/kg | % RSD | µg/kg | % RSD`), a size after them aside
/// (`All (N = 1229)` and `All (N = 344)`).
fn groups_named(cols: &[(f64, f64)], l: &Line, names: &Line) -> Option<Vec<(Chunk, f64, f64)>> {
    let mut labels: Vec<Chunk> = Vec::new();
    for c in &l.chunks {
        match labels.last_mut() {
            Some(p) if c.x0 - p.x1 <= l.fs * LABEL_SPACE => join_label(p, c),
            _ => labels.push(c.clone()),
        }
    }
    let (n, past) = (labels.len(), cols.len().saturating_sub(1));
    if n < 2 || past < 2 * n || past % n != 0 {
        return None;
    }
    let run = past / n;
    let name = |k: usize| {
        names
            .chunks
            .iter()
            .find(|c| column_of(cols, c) == Some(k))
            .map(|c| match c.text.split_once('(') {
                Some((t, _)) if !t.trim().is_empty() => t.trim(),
                _ => c.text.trim(),
            })
    };
    let words = l
        .chunks
        .iter()
        .all(|c| !is_figure(&c.text) || is_sample_size(&c.text));
    let repeat = (1..=past)
        .all(|k| name(k).is_some_and(|t| !is_figure(t)) && (k <= run || name(k) == name(k - run)));
    if !words || !repeat {
        return None;
    }
    labels
        .into_iter()
        .enumerate()
        .map(|(g, c)| {
            let (x0, x1) = (cols[1 + g * run].0, cols[(g + 1) * run].1);
            let off = ((c.x0 + c.x1) - (x0 + x1)).abs() / 2.0;
            (off <= (x1 - x0) * 0.15).then_some((c, x0, x1))
        })
        .collect()
}

/// A label with the next piece of it read on: `c`, after or under `p`.
fn join_label(p: &mut Chunk, c: &Chunk) {
    p.text = format!("{} {}", p.text.trim_end(), c.text.trim_start());
    p.glyphs.extend(&c.glyphs);
    p.words.extend(c.words.iter().cloned());
    p.trailing.clone_from(&c.trailing);
    p.x0 = p.x0.min(c.x0);
    p.x1 = p.x1.max(c.x1);
    p.y0 = p.y0.min(c.y0);
    p.y1 = p.y1.max(c.y1);
    p.reach = p.reach.max(c.reach);
}

/// The header's lines with each group's label over the groups' own rule read
/// as one: a rule under every column but the stub, two lines or more over it
/// and the columns' names under it (`Actual Concentration | Mean ± SD%` over
/// `(100 mg/10 mL) | Remaining`, over the rule, over `Day 0 | Day 5`). The
/// labels go on the last of their lines. Where a label stands over two of the
/// next line's, the lines are levels of their own and stay.
fn groups_over_rule(cols: &[(f64, f64)], head: Vec<Line>, rules: &[Rule]) -> Vec<Line> {
    let (Some(last), true) = (head.last(), cols.len() > 2) else {
        return head;
    };
    let rule = rules
        .iter()
        .filter(|r| {
            r.orientation == Orientation::Horizontal
                && r.bbox.x0 > cols[0].0 + last.fs
                && r.bbox.x0 <= cols[1].0 + last.fs
                && r.bbox.x1 >= cols[cols.len() - 1].1 - last.fs
                && r.axis_pos() < last.y0 + 1.0
        })
        .map(|r| r.axis_pos())
        .reduce(f64::max);
    let Some(rule) = rule else {
        return head;
    };
    let n = head.iter().take_while(|l| l.base < rule).count();
    let past = |c: &Chunk| column_of(cols, c) != Some(0);
    let over: Vec<usize> = (0..n)
        .filter(|&i| head[i].chunks.iter().any(past))
        .collect();
    if over.len() < 2 || n + 1 != head.len() {
        return head;
    }
    let mut labels: Vec<(usize, Chunk)> = Vec::new();
    for &i in &over {
        let mut line: Vec<Chunk> = Vec::new();
        for c in head[i].chunks.iter().filter(|c| past(c)) {
            match line.last_mut() {
                Some(p) if c.x0 - p.x1 <= head[i].fs * LABEL_SPACE => join_label(p, c),
                _ => line.push(c.clone()),
            }
        }
        for c in line {
            let mut met = labels
                .iter_mut()
                .filter(|(_, p)| p.x0 < c.x1 && c.x0 < p.x1);
            match (met.next(), met.next()) {
                (None, _) => labels.push((i, c)),
                (Some((at, p)), None) if *at < i => {
                    join_label(p, &c);
                    *at = i;
                }
                _ => return head,
            }
        }
    }
    let mut out = head.clone();
    for &i in &over {
        out[i].chunks.retain(|c| !past(c));
    }
    let row = over[over.len() - 1];
    out[row].chunks.extend(labels.into_iter().map(|(_, c)| c));
    out[row].chunks.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let l = &mut out[row];
    l.y0 = l.chunks.iter().map(|c| c.y0).fold(l.y0, f64::min);
    out.retain(|l| !l.chunks.is_empty());
    out
}

/// A header's line with the pieces of each group's label read as one: words
/// a space apart over one rule of the group's own, which runs under two
/// columns or more and not the whole table (`Continence at` and `3 months
/// (n=204)`, cut where the columns under them part).
fn joined_over_rules(cols: &[(f64, f64)], l: &Line, rules: &[Rule]) -> Line {
    let over = |c: &Chunk| {
        let mid = (c.x0 + c.x1) / 2.0;
        rules
            .iter()
            .filter(|r| r.orientation == Orientation::Horizontal)
            .filter(|r| r.bbox.y0 >= l.base - l.fs * 0.2 && r.bbox.y0 <= l.base + l.fs * 0.8)
            .find(|r| {
                let under = cols
                    .iter()
                    .filter(|k| (k.0 + k.1) / 2.0 > r.bbox.x0 && (k.0 + k.1) / 2.0 < r.bbox.x1)
                    .count();
                r.bbox.x0 <= mid && r.bbox.x1 >= mid && (2..cols.len() - 1).contains(&under)
            })
            .map(|r| (r.bbox.x0, r.bbox.x1))
    };
    let mut out: Line = l.clone();
    out.chunks.clear();
    for c in &l.chunks {
        match out.chunks.last_mut() {
            Some(p)
                if c.x0 - p.x1 <= l.fs * LABEL_SPACE && over(c).is_some() && over(p) == over(c) =>
            {
                join_label(p, c);
            }
            _ => out.chunks.push(c.clone()),
        }
    }
    out
}

/// Rows, header and bands from the table's lines.
/// How many of a line's chunks are figures, years aside.
fn figures_in(l: &Line) -> usize {
    l.chunks
        .iter()
        .filter(|c| is_figure(&c.text) && !is_year(&c.text))
        .count()
}

/// Most lines an item's name and description wrapped down its row run to,
/// between two rows of figures.
const MAX_WRAPPED_LINES: usize = 8;

/// Whether `ls`, lines between two rows of figures, are one cell's text
/// wrapped down its row: each one chunk of words, no figure, each set where
/// the first starts and a line's leading under the one before. An invoice
/// describes an item over as many lines as it takes (`Setup service` over
/// `on site, half day` over `two technicians` …). Labels naming rows below
/// them stand a row apart and are few.
fn wrapped_chain(ls: &[&Line]) -> bool {
    let Some(first) = ls.first().and_then(|l| l.chunks.first()) else {
        return false;
    };
    ls.len() > 1
        && ls.len() <= MAX_WRAPPED_LINES
        && ls.iter().all(|l| {
            matches!(&l.chunks[..], [c] if !is_figure(&c.text)
                && c.text.chars().any(char::is_alphabetic)
                && (c.x0 - first.x0).abs() <= l.fs * 0.5)
        })
        && ls.windows(2).all(|w| {
            let d = leading(w[0], w[1]);
            d > 0.0 && d <= w[0].fs.max(w[1].fs) * WRAP_LEADING
        })
}

/// Whether `l` is one chunk centred on the table's columns `cols`, within
/// its size of their middle, standing more than its size in from the first
/// column's left edge, and lined up with nothing on the line above it, `up`:
/// a title set over the rows of a band, as a catalogue centres `FILTERS`
/// over the parts under it. A cell's next line starts or ends where one of
/// its chunks does (a second batch number under the first).
fn centred_band(cols: &[(f64, f64)], up: &Line, l: &Line) -> bool {
    let ([c], Some(first), Some(last)) = (&l.chunks[..], cols.first(), cols.last()) else {
        return false;
    };
    let mid = (first.0 + last.1) / 2.0;
    ((c.x0 + c.x1) / 2.0 - mid).abs() <= l.fs
        && c.x0 > first.0 + l.fs
        && !up
            .chunks
            .iter()
            .any(|a| (a.x0 - c.x0).abs() <= l.fs || (a.x1 - c.x1).abs() <= l.fs)
}

/// Whether the lines `ls` after the row `row` are an item's name wrapped
/// down its row ([`wrapped_chain`]) in a table of amounts: the row carries
/// two figures or more, as an item's quantity, price and amount do (a
/// list's number, `38.`, over its entry's lines is one), and the lines end
/// short of its first figure, as a name in its own column does. Prose runs
/// on across the figures' columns.
fn wraps_by(row: &Line, ls: &[&Line]) -> bool {
    let Some(first) = row
        .chunks
        .iter()
        .find(|c| is_figure(&c.text) && !is_year(&c.text))
    else {
        return false;
    };
    figures_in(row) >= 2
        && wrapped_chain(ls)
        && ls.iter().all(|l| l.chunks.iter().all(|c| c.x1 < first.x0))
}

/// A line holding one label in the stub column, and nothing else: words,
/// not a figure.
fn label_in_stub(cols: &[(f64, f64)], l: &Line) -> bool {
    let [c] = &l.chunks[..] else {
        return false;
    };
    column_of(cols, c) == Some(0)
        && covered(cols, c).len() <= 1
        && !is_figure(&c.text)
        && c.text.chars().any(char::is_alphabetic)
}

/// Whether the label `l` names the row of figures `f` under it: `f` holds
/// nothing in the stub and no words anywhere, a row of bare figures, and
/// `l` stands within `reach` sizes over it. A row naming itself in a later
/// column (`1-ring` over `| Furans | 3 | 4`) sits under a group's label. A
/// table that sets its figures at the foot of their rows, as a spreadsheet
/// does, sets a label of two lines or more over its row's figures, the
/// last line on their baseline or just above it (`with mounting kit` over
/// `2 | 30.00 | 60.00`): a line's leading ([`WRAP_LEADING`]). Where the
/// table's first row is set so, its label's lines over its figures and the
/// figures at the row's foot, every row is, and the figures stand as far
/// under the label's last line as a row's gap ([`MAX_ROW_GAP`]).
fn labels_row_below(cols: &[(f64, f64)], l: &Line, f: &Line, fs: f64, reach: f64) -> bool {
    let d = f.base - l.base;
    label_in_stub(cols, l)
        && !f.chunks.iter().any(|c| column_of(cols, c) == Some(0))
        && f.chunks.iter().any(|c| is_figure(&c.text))
        && f.chunks
            .iter()
            .all(|c| is_figure(&c.text) || !c.text.chars().any(char::is_alphabetic))
        && d > 0.0
        && d <= l.fs.max(f.fs).max(fs * 0.5) * reach
}

/// The columns, with a stub column put first where the rows set their
/// labels on lines of their own: no row of figures holds a label, so the
/// columns, found from the rows of figures, start at the first figures,
/// and every label falls in that column, read as a section over the
/// figures. Labels on two lines or more of the body, each one chunk set
/// clear to the left of every figure column, are the stub's.
fn with_stub_of_own_lines(cols: Vec<(f64, f64)>, body: &[&Line]) -> Vec<(f64, f64)> {
    let Some(&(first, _)) = cols.first() else {
        return cols;
    };
    let fs = body.iter().map(|l| l.fs).fold(0.0, f64::max).max(1.0);
    // The first column is figures: most of its chunks are.
    let in_first: Vec<&Chunk> = body
        .iter()
        .flat_map(|l| l.chunks.iter())
        .filter(|c| covered(&cols, c) == [0])
        .collect();
    let figures = in_first.iter().filter(|c| is_figure(&c.text)).count();
    if in_first.is_empty() || figures * 2 <= in_first.len() {
        return cols;
    }
    let labels: Vec<&Chunk> = body
        .iter()
        .filter_map(|l| match &l.chunks[..] {
            [c] if c.x1 < first - fs * 0.5
                && !is_figure(&c.text)
                && c.text.chars().any(char::is_alphabetic) =>
            {
                Some(c)
            }
            _ => None,
        })
        .collect();
    if labels.len() < 2 {
        return cols;
    }
    let a = labels.iter().map(|c| c.x0).fold(f64::MAX, f64::min);
    let b = labels.iter().map(|c| c.x1).fold(f64::MIN, f64::max);
    std::iter::once((a, b)).chain(cols).collect()
}

/// Whether `b` ends the interval `a` opens, its two ends drawn apart on one
/// line: `(0.681,` and `0.741)`.
fn closes(a: &Chunk, b: &Chunk) -> bool {
    let (a, b) = (a.text.trim(), b.text.trim());
    a.starts_with(['(', '['])
        && a.ends_with([',', ';', '–', '-', '−'])
        && b.ends_with([')', ']'])
        && !b.contains(['(', '['])
}

/// The columns, with those two columns share parted: columns set in pairs
/// under a group's name (`A | B` under each dose), over rows that give one
/// value for the pair, centred on it (a mean, its interval). Where such
/// rows are many, their values ink the gutter inside every pair, and the
/// rows' stripes ([`columns`]) take the two columns for one.
///
/// A column is two where the header's last line sets two labels over it,
/// two rows or more set two figures in it, all of them clear of one gutter,
/// two or more set one figure across that gutter, centred on the pair, and
/// no row sets anything else there but a figure on one side of it. A figure
/// and another in brackets are one value, and its uncertainty or spread
/// (`1.76 (1)`, under a label drawn in two parts, `H···A`). Returns the
/// columns and the first of each pair parted.
fn part_pairs(
    cols: Vec<(f64, f64)>,
    head: &[&Line],
    body: &[&Line],
) -> (Vec<(f64, f64)>, Vec<usize>) {
    let Some(names) = head.last() else {
        return (cols, Vec::new());
    };
    let mut out: Vec<(f64, f64)> = Vec::new();
    let mut pairs = Vec::new();
    for (k, &(a, b)) in cols.iter().enumerate() {
        // The values a line sets in the column, an interval's two ends one.
        let inside = |l: &&Line| -> Vec<Chunk> {
            let mut held: Vec<Chunk> = Vec::new();
            for c in l.chunks.iter().filter(|c| column_of(&cols, c) == Some(k)) {
                match held.last_mut() {
                    Some(p) if closes(p, c) => {
                        p.text = format!("{} {}", p.text, c.text);
                        p.x1 = c.x1;
                    }
                    _ => held.push(c.clone()),
                }
            }
            held
        };
        let parted = || -> Option<[(f64, f64); 2]> {
            if k == 0 {
                return None;
            }
            let labels = inside(names);
            let [la, lb] = &labels[..] else {
                return None;
            };
            let rows: Vec<Vec<Chunk>> = body.iter().map(inside).collect();
            let two: Vec<&Vec<Chunk>> = rows.iter().filter(|r| r.len() == 2).collect();
            if two.len() < 2
                || rows.iter().any(|r| r.len() > 2)
                || two.iter().any(|r| r.iter().any(|c| !is_figure(&c.text)))
                || two.iter().any(|r| r[1].text.trim().starts_with(['(', '[']))
            {
                return None;
            }
            let side = |i: usize| {
                two.iter()
                    .map(|r| &r[i])
                    .fold((f64::MAX, f64::MIN), |s, c| (s.0.min(c.x0), s.1.max(c.x1)))
            };
            let (left, right) = (side(0), side(1));
            let fs = names.fs.max(1.0);
            let mid = |c: &Chunk| (c.x0 + c.x1) / 2.0;
            let over = |c: &Chunk, s: (f64, f64)| mid(c) >= s.0 && mid(c) <= s.1;
            // One figure for the pair, or an interval's two.
            let centred = |c: &Chunk| {
                c.x0 < right.0
                    && c.x1 > left.1
                    && (mid(c) - (left.0 + right.1) / 2.0).abs() <= (right.1 - left.0) / 10.0
                    && !c.text.chars().any(char::is_alphabetic)
            };
            let lone = || rows.iter().filter(|r| r.len() == 1).map(|r| &r[0]);
            (right.0 - left.1 >= fs * 0.3
                && over(la, left)
                && over(lb, right)
                && lone().filter(|c| centred(c)).count() >= 2
                && lone().all(|c| c.x1 <= right.0 || c.x0 >= left.1 || centred(c)))
            .then_some([(a.min(left.0), left.1), (right.0, b.max(right.1))])
        };
        match parted() {
            Some(two) => {
                pairs.push(out.len());
                out.extend(two);
            }
            None => out.push((a, b)),
        }
    }
    (out, pairs)
}

fn build(lines: Vec<&Line>, rules: &[Rule], x0: f64, x1: f64, page: usize) -> Option<Grid> {
    let fs = lines.iter().map(|l| l.fs).fold(0.0, f64::max).max(1.0);
    // The header ends above the first line of figures past the label column.
    // `named`: the lines from there on that name the columns all the same.
    // `voters`: those with the lines of units among them.
    let (first_body, named, voters) = {
        let cols = columns(&lines, x0, x1);
        // Figures that are labels over groups of the columns the next line
        // names are the header's ([`figures_over_groups`]).
        let first = (0..lines.len()).find(|&i| {
            has_figures(&cols, lines[i])
                && !lines
                    .get(i + 1)
                    .is_some_and(|n| figures_over_groups(&cols, lines[i], n))
        })?;
        // Lines of the columns' sample sizes (`(n=735) | (n=640)`) under
        // their heads, nothing in the stub, are the header's: a row of data
        // names itself in the stub, and a group's own size sits beside its
        // label (`Skin/Soft Tissue | n= 175`).
        // So are lines of the columns' units (`% | N | % | N`, `No. | %`,
        // `n | % | 95% CI`) under their groups: a row of data gives values,
        // not what they count. The stub may hold its own head there (`BMI
        // Class`), a label with no figure in it.
        let units = |l: &Line| {
            let past: Vec<&Chunk> = l
                .chunks
                .iter()
                .filter(|c| column_of(&cols, c) != Some(0))
                .collect();
            past.len() >= 2
                && past.iter().all(|c| is_unit_head(&c.text))
                && l.chunks
                    .iter()
                    .filter(|c| column_of(&cols, c) == Some(0))
                    .all(|c| !c.text.chars().any(|ch| ch.is_ascii_digit()))
        };
        let sizes = |l: &Line| {
            units(l)
                || !l.chunks.iter().any(|c| column_of(&cols, c) == Some(0))
                    && l.chunks.iter().any(|c| is_sample_size(&c.text))
                    && l.chunks
                        .iter()
                        .all(|c| is_sample_size(&c.text) || !is_figure(&c.text) || is_year(&c.text))
        };
        // So is a line of the columns' labels and their units in
        // parentheses, set under the header's lines: the header's last line
        // (`wavelength¹ | (µg/L) | (µg/L)`). It holds no figure but such
        // units ([`is_unit_in_parens`]), one of them at least read as a
        // figure for its signs alone (`(m s−1)` with its exponent, `(µg/L)`
        // read `(M9/L)` by a scan's text layer), and nothing in the stub
        // that reads as one. As the table's first line, under no line of
        // the header, nothing marks it as the header's, and it stays a row.
        let labelled_units = |l: &Line| {
            l.chunks
                .iter()
                .filter(|c| column_of(&cols, c) == Some(0))
                .all(|c| !is_figure(&c.text))
                && l.chunks
                    .iter()
                    .all(|c| !is_figure(&c.text) || is_unit_in_parens(&c.text))
                && l.chunks
                    .iter()
                    .any(|c| is_figure(&c.text) && is_unit_in_parens(&c.text))
        };
        // So is a line of the columns' names that hold a digit or a sign and
        // read as figures for it (`Day 0 | Day 5`, `U11 | U22`, `Mw (kDa) |
        // % RSD`), nothing in the stub: a row of data names itself there.
        let coded_names = |l: &Line| {
            l.chunks.len() >= 2
                && !l.chunks.iter().any(|c| column_of(&cols, c) == Some(0))
                && l.chunks.iter().all(|c| names_a_column(&c.text))
        };
        let mut k = first;
        while k < lines.len()
            && (sizes(lines[k])
                || (first > 0 && (labelled_units(lines[k]) || coded_names(lines[k]))))
        {
            k += 1;
        }
        // Or the header's levels down to the table's first rule across it,
        // the stub's column too, where the last of them names the columns: a
        // unit of an upper level (`(100 mg/10 mL)`) reads as a figure. A
        // plain number over that line is a row's.
        let plain = |c: &Chunk| c.text.replace([',', ' '], "").parse::<f64>().is_ok();
        let ruled = band_edges(rules, x0, x1)
            .into_iter()
            .filter(|&y| {
                y > lines[0].base
                    && rules.iter().any(|r| {
                        r.orientation == Orientation::Horizontal
                            && (r.axis_pos() - y).abs() <= 1.0
                            && r.bbox.x0 <= cols[0].0 + fs * 0.5
                    })
            })
            .reduce(f64::min)
            .map(|y| lines.iter().take_while(|l| l.base < y).count());
        if let Some(n) = ruled.filter(|&n| n > k && n > 1 && n <= MAX_HEADER_LINES) {
            if coded_names(lines[n - 1]) && !lines[..n].iter().any(|l| l.chunks.iter().any(plain)) {
                k = n;
            }
        }
        if !lines[k..].iter().any(|l| has_figures(&cols, l)) {
            k = first;
        }
        // The stub's head wrapped round the columns' names: its second line,
        // under them, is the header's (`Item` over `A4-80 | A3-80` over
        // `code`).
        let in_stub = |l: &Line| {
            l.chunks.len() == 1
                && column_of(&cols, &l.chunks[0]) == Some(0)
                && !is_figure(&l.chunks[0].text)
        };
        if k > first
            && lines[k..].iter().skip(1).any(|l| has_figures(&cols, l))
            && in_stub(lines[k])
            && lines[..k - 1]
                .iter()
                .any(|l| in_stub(l) && lines[k].base - l.base <= l.fs * WRAP_LEADING * 1.2)
        {
            k += 1;
        }
        let body = lines[k..]
            .iter()
            .position(|l| has_figures(&cols, l))
            .map(|p| k + p)?;
        // A line of one label under the columns' names, over the first row:
        // the first section's title, as `Perfluorocarboxylates (PFCAs)`
        // centred over its rows. It names those rows, not the columns.
        let titled = k > first
            && body == k + 1
            && lines[k].chunks.len() == 1
            && !lines[k].chunks[0].text.starts_with(char::is_lowercase)
            && !sizes(lines[k - 1])
            && !labelled_units(lines[k - 1]);
        // And a line with a share among its names (`% RSD`, `% GDP`), which
        // is one of them whatever its letters are a currency's code for.
        let share = |l: &&Line| l.chunks.iter().any(|c| names_a_share(&c.text));
        let from = lines.iter().position(share).map_or(first, |p| p.min(first));
        // Lines of units and sizes keep the rules of their own.
        let named: Vec<&Line> = lines[from..k.max(from)]
            .iter()
            .filter(|l| !sizes(l))
            .copied()
            .collect();
        let voters: Vec<&Line> = if named.is_empty() {
            Vec::new()
        } else {
            lines[from..k].to_vec()
        };
        (if titled { k } else { body }, named, voters)
    };
    let (head, body) = lines.split_at(first_body);
    // Body section labels set above the first figures belong to the body:
    // a label-only line in the label column, the header above it naming
    // columns past the first.
    let mut head: Vec<&Line> = head.to_vec();
    let mut body: Vec<&Line> = body.to_vec();
    // A table set in blocks ([`read_beside`]): its first line of figures
    // opens each block again, under the block's title. That line names the
    // columns of its block's rows, each time it stands (a header restated);
    // each block's title is a section over its rows, the first block's too
    // (the header's lines set close over the first column line). The first
    // title stands over the first column line, so neither is the table's
    // header: no block is named by another's title.
    let mut titles: Vec<&Line> = Vec::new();
    let mut restated: Vec<&Line> = Vec::new();
    if let Some(&names) = body.first() {
        let all = columns(&lines, x0, x1);
        let again: Vec<usize> = (1..body.len())
            .filter(|&i| {
                same_cells(&all, names, body[i]) && titles_a_block(&all, body[i - 1], names.fs)
            })
            .collect();
        if !again.is_empty() {
            let mut t = head.len();
            while t > 0
                && (t == head.len()
                    || head[t].base - head[t - 1].base
                        <= head[t].fs.max(head[t - 1].fs) * WRAP_LEADING)
            {
                t -= 1;
            }
            titles = head.split_off(t);
            restated.push(names);
            restated.extend(again.iter().map(|&r| body[r]));
            for &r in &again {
                let mut j = r;
                while j > 1
                    && r - j < MAX_HEADER_LINES
                    && titles_a_block(&all, body[j - 1], names.fs)
                    && body[j - 1]
                        .chunks
                        .iter()
                        .any(|c| column_of(&all, c).is_some_and(|k| k > 0))
                {
                    j -= 1;
                    titles.push(body[j]);
                }
            }
            let first: Vec<&Line> = titles
                .iter()
                .take_while(|l| l.base <= names.base)
                .copied()
                .collect();
            body = first.into_iter().chain(body.iter().copied()).collect();
        }
    }
    let is_title = |l: &Line| titles.iter().any(|t| std::ptr::eq(*t, l));
    let is_restated = |l: &Line| restated.iter().any(|t| std::ptr::eq(*t, l));
    // The baselines of a block of totals under the items.
    let mut totals_bases: Vec<f64> = Vec::new();
    let cols = {
        // The line of the columns' names votes too, set over each of them.
        let rows: Vec<&Line> = voters
            .iter()
            .chain(body.iter().filter(|l| !is_title(l)))
            .copied()
            .collect();
        // A block of totals under the items casts no vote here either. An
        // item's lines of words alone (its title wrapped) part its figures
        // from the totals: the block is found among the lines with figures,
        // as the read found it, its labels set past the items' own.
        match items_over_totals(&rows, x0, x1, false) {
            Some((items, block)) => {
                totals_bases = block;
                columns(&items, x0, x1)
            }
            None => {
                let valued: Vec<&Line> = rows
                    .iter()
                    .copied()
                    .filter(|l| values_past_stub(l))
                    .collect();
                match items_over_totals(&valued, x0, x1, true) {
                    Some((_, block)) => {
                        let voters: Vec<&Line> = rows
                            .iter()
                            .copied()
                            .filter(|l| !block.contains(&l.base))
                            .collect();
                        totals_bases = block;
                        columns(&voters, x0, x1)
                    }
                    None => columns(&rows, x0, x1),
                }
            }
        }
    };
    if cols.len() < 2 {
        return None;
    }
    let (cols, pairs) = part_pairs(cols, &head, &body);
    let stubbed = with_stub_of_own_lines(cols.clone(), &body);
    let added = stubbed.len() - cols.len();
    let pairs: Vec<(f64, f64)> = pairs
        .iter()
        .map(|&k| (stubbed[k + added].1, stubbed[k + 1 + added].0))
        .collect();
    let cols = stubbed;
    // The first row of figures labelled by the lines over it: nothing of
    // its own in the stub, and the label's lines set close over it
    // ([`labels_row_below`]). Those lines are the row's, not the header's,
    // however they wrap onto each other.
    let unlabelled_first = body.first().is_some_and(|f| {
        !f.chunks.iter().any(|c| column_of(&cols, c) == Some(0))
            && head
                .last()
                .is_some_and(|l| labels_row_below(&cols, l, f, fs, MAX_ROW_GAP))
    });
    if unlabelled_first && head.last().is_some_and(|l| label_in_stub(&cols, l)) {
        let mut k = head.len() - 1;
        while k > 0 && label_in_stub(&cols, head[k - 1]) && {
            let (p, l) = (head[k - 1], head[k]);
            leading(p, l) <= l.fs.max(p.fs) * WRAP_LEADING
        } {
            k -= 1;
        }
        // Under a line of the header that names the columns past the stub.
        let named = k >= 1
            && head[k - 1]
                .chunks
                .iter()
                .any(|c| column_of(&cols, c).is_some_and(|j| j > 0));
        if named && k < head.len() {
            let moved = head.split_off(k);
            body = moved.into_iter().chain(body).collect();
        }
    }
    while let Some(l) = head.last() {
        // The header's own rule, drawn under the line above (an underline
        // under each column's head), parts this line from it: the header
        // ends there, and what is under it is the body's.
        let ruled_apart = head.len() > 1 && {
            let p = head[head.len() - 2];
            rules.iter().any(|r| {
                r.orientation == Orientation::Horizontal
                    && r.axis_pos() > p.base
                    && r.axis_pos() < l.base - l.fs * 0.5
                    && r.bbox.x0 < cols[0].1
                    && r.bbox.x1 > cols[0].0
            })
        };
        // In the label column; or, under the header's rule, hung out to
        // the left of it as a group's label often is (`United States` over
        // its indented rows), reaching into it and short of the second
        // column. A speck with no letter or figure in it says nothing.
        let said: Vec<&Chunk> = l
            .chunks
            .iter()
            .filter(|c| c.text.chars().any(char::is_alphanumeric))
            .collect();
        let hung = |c: &Chunk| ruled_apart && c.x1 > cols[0].0 && c.x1 < cols[1].0;
        let label_only = !said.is_empty()
            && said
                .iter()
                .all(|c| column_of(&cols, c) == Some(0) || hung(c))
            && said.iter().all(|c| covered(&cols, c).len() <= 1);
        // Wrapped from the line above, unless that rule parts them
        // (`United States` under `Sales Volumes per Day by Products | 2017
        // | 2016`).
        let in_stub = |q: &Line| q.chunks.iter().any(|c| column_of(&cols, c) == Some(0));
        let wrapped = head.len() > 1 && {
            let p = head[head.len() - 2];
            l.base - p.base <= l.fs * WRAP_LEADING && in_stub(p) && !ruled_apart
        };
        // Or a stub's head wrapped across the header's one line, its first
        // line over the columns' heads and this one within a line under
        // them (`Sequence` over `Oxy. | Octo. | …` over `Date`).
        let straddled = head.len() > 2 && !ruled_apart && {
            let p = head[head.len() - 2];
            l.base - p.base <= l.fs * WRAP_LEADING
                && !p.chunks.is_empty()
                && p.chunks
                    .iter()
                    .all(|c| in_words(c) || names_a_column(&c.text))
                && !in_stub(p)
                && head[..head.len() - 2]
                    .iter()
                    .rev()
                    .find(|q| in_stub(q))
                    .is_some_and(|q| l.base - q.base <= l.fs * WRAP_LEADING * 1.2)
        };
        let wrapped = wrapped || straddled;
        if label_only && head.len() > 1 && !wrapped {
            body.insert(0, head.pop().unwrap());
        } else {
            break;
        }
    }
    let cols = {
        let rows: Vec<&Line> = body.iter().filter(|l| !is_title(l)).copied().collect();
        with_named_stripes(cols, &head, &rows, x0, x1)
    };
    let mut cols = with_empty_columns(cols, &head);
    let parted: Vec<Line> = head
        .iter()
        .enumerate()
        .map(|(i, l)| part_labels(&mut cols, l, &head[i + 1..]))
        .collect();
    let parted: Vec<Line> = parted
        .iter()
        .map(|l| joined_over_rules(&cols, l, rules))
        .collect();
    let mut parted = if named.is_empty() {
        parted
    } else {
        groups_over_rule(&cols, parted, rules)
    };
    // A group's label reaches as far as the columns it names. Over a middle
    // column it may be that column's own first line (`Accumulated` over
    // `Cost | amortization | Net`), and is read as one unless the names under
    // it are a line read into the header.
    for i in 1..parted.len() {
        // Figures over groups are no column's first line, whichever column
        // they stand over; the line's head in the stub stays its own.
        if figures_over_groups(&cols, &parted[i - 1], &parted[i]) {
            let run = |c: &Chunk| column_of(&cols, c).filter(|&k| k > 0);
            let names: Vec<usize> = parted[i].chunks.iter().filter_map(run).collect();
            let labels = parted[i - 1].chunks.iter().filter(|c| run(c).is_some());
            let n = labels.count().max(1);
            let mut groups = names.chunks(names.len() / n);
            for c in &mut parted[i - 1].chunks {
                if column_of(&cols, c) == Some(0) {
                    continue;
                }
                if let Some([a, .., b]) = groups.next() {
                    c.x0 = c.x0.min(cols[*a].0);
                    c.x1 = c.x1.max(cols[*b].1);
                }
            }
            continue;
        }
        let promoted = named.iter().any(|n| (n.base - parted[i].base).abs() < 0.01);
        let groups = groups_named(&cols, &parted[i - 1], &parted[i])
            .filter(|g| promoted || ((cols.len() - 1) / g.len()).is_multiple_of(2));
        if let Some(groups) = groups {
            parted[i - 1].chunks = groups
                .into_iter()
                .map(|(c, x0, x1)| Chunk {
                    x0: c.x0.min(x0),
                    x1: c.x1.max(x1),
                    ..c
                })
                .collect();
        }
    }
    for l in &parted {
        fit_labels_in_order(&mut cols, l);
    }
    let cols = cols;
    let head: Vec<&Line> = parted.iter().collect();
    // A header line that is a column's label wrapped onto a second line joins
    // it; a banner, or a line with a rule under it, stays a row of its own.
    // The rule under a label: the pieces under its middle, or with `joined`
    // the run of pieces that meet end to end through it. A group's
    // underline drawn a column at a time, its joins bridged, is one rule
    // under the group's label, however few columns the label's own words
    // cover (`Net sales (a)` over three years); it says which columns the
    // label spans, not where the header's rows part.
    let rule_at = |l: &Line, c: &Chunk, joined: bool| -> Option<(f64, f64)> {
        let mid = (c.x0 + c.x1) / 2.0;
        let mut pieces: Vec<(f64, f64)> = rules
            .iter()
            .filter(|r| r.orientation == Orientation::Horizontal)
            .filter(|r| r.bbox.y0 >= l.base - fs * 0.2 && r.bbox.y0 <= l.base + fs * 0.8)
            .map(|r| (r.bbox.x0, r.bbox.x1))
            .collect();
        let piece = pieces
            .iter()
            .copied()
            .filter(|&(a, b)| a <= mid && b >= mid)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        let found = if joined {
            pieces.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut runs: Vec<(f64, f64)> = Vec::new();
            for &(a, b) in &pieces {
                match runs.last_mut() {
                    Some(r) if a <= r.1 + 0.5 => r.1 = r.1.max(b),
                    _ => runs.push((a, b)),
                }
            }
            // Group underlines, one under each group and parted between
            // them; a rule otherwise is read by the piece under the label.
            if runs.len() >= 2 {
                runs.into_iter().find(|&(a, b)| a <= mid && b >= mid)
            } else {
                None
            }
        } else {
            piece
        };
        // A banner's rule is under it alone; one under several labels is
        // the rule between the header and the body.
        found.filter(|&(a, b)| {
            l.chunks
                .iter()
                .filter(|d| (d.x0 + d.x1) / 2.0 >= a && (d.x0 + d.x1) / 2.0 <= b)
                .count()
                == 1
        })
    };
    let rule_under = |l: &Line, c: &Chunk| rule_at(l, c, false);
    // The header is banner rows and one row of column labels. A banner
    // label runs across columns, has its own rule beneath it, or stands
    // over another column's label without running on into it; it keeps a
    // row of its own, above or below the column labels as it is set. Every
    // other label is its column's, however many lines it takes: `December
    // 28,` over `2014`, `Remittance` over `inflows in 2020`, and a stub
    // centred across the header's lines (`AMS`).
    let synth = |chunks: Vec<Chunk>, base: f64| -> Line {
        Line {
            base,
            fs,
            y0: chunks.iter().map(|c| c.y0).fold(f64::MAX, f64::min),
            y1: chunks.iter().map(|c| c.y1).fold(f64::MIN, f64::max),
            chunks,
        }
    };
    // A label alone on its header line, centred over the columns of
    // figures, names them all: `(in millions)` under the years.
    // Whether the line `l` stands further over `n`, in column `k`, than the
    // label there stands over its own next line: a title over the table.
    let apart = |l: &Line, n: &Line, k: Option<usize>| {
        head.iter()
            .find(|m| m.base > n.base && m.chunks.iter().any(|d| column_of(&cols, d) == k))
            .is_some_and(|m| n.base - l.base > (m.base - n.base) * TIGHT_WRAP)
    };
    // Not a column's own label wrapped onto the next line, `True` over
    // `Conc.`: no wider than that line's label, and set on its axis.
    let wraps_down = |l: &Line, c: &Chunk| {
        head.iter()
            .find(|n| n.base > l.base)
            .filter(|n| named.iter().any(|m| (m.base - n.base).abs() < 0.01))
            .is_some_and(|n| {
                n.base - l.base <= n.fs * WRAP_LEADING * 1.2
                    && n.chunks.len() >= 2
                    && n.chunks.iter().any(|d| {
                        ((c.x0 + c.x1) - (d.x0 + d.x1)).abs() <= n.fs
                            && c.width() <= d.width() + n.fs
                            && column_of(&cols, d) == column_of(&cols, c)
                            && !apart(l, n, column_of(&cols, c))
                    })
            })
    };
    let lone_centred = |l: &Line, c: &Chunk| {
        let n = cols.len();
        l.chunks.len() == 1
            && !wraps_down(l, c)
            && n >= 3
            && column_of(&cols, c).is_some_and(|k| k > 0)
            && {
                let (a, b) = (cols[1].0, cols[n - 1].1);
                let mid = (c.x0 + c.x1) / 2.0;
                (mid - (a + b) / 2.0).abs() <= (b - a) * 0.15 && c.width() > cols[1].1 - cols[1].0
            }
    };
    let mut leaf: Vec<Chunk> = Vec::new();
    // (base, chunks, above the column labels, columns named)
    let mut banners: Vec<(f64, Vec<Chunk>, bool, Vec<usize>)> = Vec::new();
    let mut leaf_bases: Vec<(usize, f64)> = Vec::new();
    let mut kinds: Vec<Vec<bool>> = Vec::new();
    for (i, l) in head.iter().enumerate() {
        let over_names = named.iter().any(|n| n.base > l.base);
        let mut ks = Vec::new();
        for c in &l.chunks {
            let k = column_of(&cols, c).unwrap_or(0);
            // The label under this one in its column: a column's label, not
            // a banner alone on its line.
            let below = head[i + 1..].iter().find_map(|n| {
                n.chunks
                    .iter()
                    .find(|d| {
                        column_of(&cols, d) == Some(k)
                            && !lone_centred(n, d)
                            && covered(&cols, d).len() <= 1
                    })
                    .map(|d| (n, d))
            });
            let runs_on = below.is_some_and(|(n, _)| n.base - l.base <= n.fs * WRAP_LEADING * 1.2);
            // A column label's own second line, set close under its first
            // on its axis (`Age` over `(Years)`), goes on naming the label's
            // column. Under a banner's first line it is judged as any line.
            let wraps_from_above = head[..i]
                .iter()
                .enumerate()
                .rev()
                .find_map(|(pi, p)| {
                    p.chunks
                        .iter()
                        .enumerate()
                        .find(|(_, d)| column_of(&cols, d) == Some(k))
                        .map(|(di, d)| (pi, di, p, d))
                })
                .is_some_and(|(pi, di, p, d)| {
                    let tol = l.fs * 0.5;
                    !kinds[pi][di]
                        && l.base - p.base <= l.fs * WRAP_LEADING * 1.2
                        && ((d.x0 - c.x0).abs() <= tol
                            || ((d.x0 + d.x1) / 2.0 - (c.x0 + c.x1) / 2.0).abs() <= tol)
                });
            // A rule under a column's own label, as wide as its column,
            // underlines it; one reaching across columns makes a banner.
            // Under a label's second line, one across the stub and every
            // column is the table's own, ruling the header's levels apart
            // (`Age` over `(Years)` over the rule, `n | Mean | SD` under).
            let ruled_across = rule_under(l, c).is_some_and(|(a, b)| {
                !(wraps_from_above && a <= cols[0].1 && b >= cols[cols.len() - 1].0)
                    && covered(
                        &cols,
                        &Chunk {
                            x0: a,
                            x1: b,
                            ..c.clone()
                        },
                    )
                    .len()
                        >= 2
            });
            // A label over the column beside it too: that column is named
            // below this line and nowhere level with it or above (`EUR`
            // over `Unit` and `Total`). A label's second line names its own.
            let tight_below = below.is_some_and(|(n, _)| n.base - l.base <= n.fs * WRAP_LEADING);
            let label_of = |n: &Line, k: usize| {
                n.chunks.len() >= 2
                    && n.chunks
                        .iter()
                        .any(|d| column_of(&cols, d) == Some(k) && covered(&cols, d).len() <= 1)
            };
            // Over a line of names read into the header ([`names_a_column`]),
            // it is none where it names no column under it, or is no wider
            // than the label under it and set on its axis: that label's own
            // first line (`True` over `Conc.`), on a line of such labels
            // alone. A label centred over all the columns is level with none
            // of them.
            let own = over_names
                && below.is_none_or(|(n, d)| {
                    runs_on
                        && !l.chunks.iter().any(|d| covered(&cols, d).len() >= 2)
                        && ((c.x0 + c.x1) - (d.x0 + d.x1)).abs() <= n.fs
                        && c.width() <= d.width() + n.fs * 0.5
                        && !apart(l, n, Some(k))
                });
            let level = |n: &Line, d: &Chunk| {
                if over_names {
                    !lone_centred(n, d)
                        && (column_of(&cols, d) == Some(k + 1)
                            || covered(&cols, d).contains(&(k + 1)))
                } else {
                    column_of(&cols, d) == Some(k + 1)
                }
            };
            let over_next = k > 0
                && !tight_below
                && !own
                && !wraps_from_above
                && k + 1 < cols.len()
                && head[i + 1..].iter().any(|n| label_of(n, k + 1))
                && !head[..=i]
                    .iter()
                    .any(|n| n.chunks.iter().any(|d| level(n, d)));
            let banner = covered(&cols, c).len() >= 2
                || ruled_across
                || over_next
                || lone_centred(l, c)
                || (k > 0 && below.is_some() && !runs_on);
            ks.push(banner);
            if !banner {
                leaf_bases.push((k, l.base));
            }
        }
        kinds.push(ks);
    }
    // A label wrapped onto the next line is of a kind with that line: a
    // banner's first line is the banner's (`Proportion of Hospital` over
    // `Discharges with SDV`, over the column's unit `%`).
    for i in (0..head.len()).rev() {
        for (ci, c) in head[i].chunks.iter().enumerate() {
            if kinds[i][ci] {
                continue;
            }
            let k = column_of(&cols, c).unwrap_or(0);
            let Some(j) = head
                .iter()
                .enumerate()
                .skip(i + 1)
                .find(|(_, n)| n.chunks.iter().any(|d| column_of(&cols, d) == Some(k)))
                .map(|(j, _)| j)
            else {
                continue;
            };
            let n = head[j];
            let wraps = n.base - head[i].base <= n.fs * WRAP_LEADING * 1.2;
            // Set on the label's own axis, as a label's lines are: starting
            // where it starts, or centred where it is (a unit centred
            // between two years is no year's second line).
            let aligned = |d: &Chunk| {
                let tol = n.fs * 0.5;
                (c.x0 - d.x0).abs() <= tol
                    || ((c.x0 + c.x1) / 2.0 - (d.x0 + d.x1) / 2.0).abs() <= tol
            };
            // And the column's unit under that line, its own label: the
            // label wraps over a group level (`%` under `Discharges with
            // SDV`), as a line of units read into the header makes one. A
            // label wrapped over its column's own words stays one label.
            let labelled_below = head.iter().enumerate().skip(j + 1).any(|(m, l2)| {
                l2.chunks.iter().zip(&kinds[m]).any(|(e, &banner)| {
                    !banner && column_of(&cols, e) == Some(k) && is_unit_head(&e.text)
                })
            });
            if k > 0
                && wraps
                && labelled_below
                && n.chunks.iter().zip(&kinds[j]).any(|(d, &banner)| {
                    banner
                        && column_of(&cols, d) == Some(k)
                        && covered(&cols, d).len() <= 1
                        && aligned(d)
                })
            {
                kinds[i][ci] = true;
                leaf_bases.retain(|&(kk, b)| !(kk == k && b == head[i].base));
            }
        }
    }
    // A header ending on a line of the columns' units ([`is_unit_head`]).
    let over_units = head.iter().any(|l| {
        let past: Vec<&Chunk> = l
            .chunks
            .iter()
            .filter(|c| column_of(&cols, c) != Some(0))
            .collect();
        past.len() >= 2 && past.iter().all(|c| is_unit_head(&c.text))
    });
    for (i, l) in head.iter().enumerate() {
        let mut row: Vec<Chunk> = Vec::new();
        for (c, &banner) in l.chunks.iter().zip(&kinds[i]) {
            if banner {
                row.push(c.clone());
            } else {
                leaf.push(c.clone());
            }
        }
        if !row.is_empty() {
            // Above the labels of the columns it names, or below them.
            let names: Vec<usize> = row
                .iter()
                .flat_map(|c| {
                    if lone_centred(l, c) {
                        (1..cols.len()).collect()
                    } else {
                        covered(&cols, c)
                    }
                })
                .collect();
            // Naming no column outright (a label set in the gap over its
            // pair, `Poor (1)` over `n | %`), over a line of units, it is
            // measured against the columns' last line of labels: a label
            // level with it (the stub's head, a wider group's own) is no
            // measure.
            let under = if names.is_empty() && over_units {
                let last = leaf_bases
                    .iter()
                    .filter(|(k, _)| *k > 0)
                    .map(|(_, b)| *b)
                    .fold(f64::MIN, f64::max);
                if last == f64::MIN {
                    f64::MAX
                } else {
                    last
                }
            } else {
                leaf_bases
                    .iter()
                    .filter(|(k, _)| names.contains(k) || names.is_empty())
                    .map(|(_, b)| *b)
                    .fold(f64::MAX, f64::min)
            };
            let mut named = names.clone();
            for c in &row {
                if let Some((a, b)) = rule_under(l, c) {
                    named.extend(covered(
                        &cols,
                        &Chunk {
                            x0: a,
                            x1: b,
                            ..c.clone()
                        },
                    ));
                }
            }
            banners.push((l.base, row, l.base < under || under == f64::MAX, named));
        }
    }
    // A column label with no banner over it, set higher than the header's
    // last line, spans the header's rows and is read into the top one: a
    // stub centred across them (`AMS`), a label wrapped down beside a
    // banner and the labels under it (`Remittance` over `inflows in 2020`),
    // a label level with the banner over the next column (`Mineral or
    // colloid type` beside `CEC of pure colloid` over `cmolc/kg`). Left in
    // the last line, the banner beside it took its column too.
    let above_names: Vec<usize> = banners
        .iter()
        .filter(|b| b.2)
        .flat_map(|b| b.3.iter().copied())
        .collect();
    let mut lifted: Vec<Chunk> = Vec::new();
    let mut lifted_cols: Vec<usize> = Vec::new();
    if banners.iter().any(|b| b.2) && !leaf.is_empty() {
        // The line most columns' labels end on: a label wrapped further
        // down is no measure of it.
        let mut ends: Vec<f64> = (0..cols.len())
            .filter_map(|k| {
                leaf.iter()
                    .filter(|c| column_of(&cols, c) == Some(k))
                    .map(|c| c.y1)
                    .reduce(f64::max)
            })
            .collect();
        ends.sort_by(f64::total_cmp);
        let bottom = ends[ends.len() / 2];
        for k in 0..cols.len() {
            let in_k: Vec<&Chunk> = leaf
                .iter()
                .filter(|c| column_of(&cols, c) == Some(k) && covered(&cols, c).len() <= 1)
                .collect();
            let top = in_k.iter().map(|c| c.y1).fold(f64::MAX, f64::min);
            if !above_names.contains(&k) && !in_k.is_empty() && top < bottom - fs * 0.5 {
                lifted_cols.push(k);
            }
        }
        let (up, stay): (Vec<Chunk>, Vec<Chunk>) = leaf.into_iter().partition(|c| {
            covered(&cols, c).len() <= 1
                && column_of(&cols, c).is_some_and(|k| lifted_cols.contains(&k))
        });
        if stay.is_empty() {
            leaf = up;
            lifted_cols.clear();
        } else {
            leaf = stay;
            lifted = up;
        }
    }
    let mut head_lines: Vec<Line> = Vec::new();
    for (base, row, above, _) in &banners {
        if *above {
            let mut row = row.clone();
            if head_lines.is_empty() {
                row.append(&mut lifted);
                row.sort_by(|a, b| a.x0.total_cmp(&b.x0));
            }
            head_lines.push(synth(row, *base));
        }
    }
    let leaf_row = head_lines.len();
    if !leaf.is_empty() {
        let base = leaf.iter().map(|c| c.y1).fold(f64::MIN, f64::max);
        head_lines.push(synth(leaf, base));
    }
    for (base, row, above, _) in &banners {
        if !*above {
            head_lines.push(synth(row.clone(), *base));
        }
    }
    let downs: Vec<(usize, usize, usize)> =
        lifted_cols.iter().map(|&k| (0, k, leaf_row + 1)).collect();
    let head_rows: Vec<Vec<&Line>> = head_lines.iter().map(|l| vec![l]).collect();
    // Body rows: one per line, a wrapped label joined to its row and a
    // label alone over rows read as their section.
    let full = |l: &Line| {
        l.chunks.len() >= 2
            || l.chunks
                .iter()
                .any(|c| column_of(&cols, c).is_some_and(|k| k > 0))
    };
    let label_only = |l: &Line| !full(l);
    let mut pitches: Vec<f64> = body
        .windows(2)
        .filter(|w| full(w[0]) && full(w[1]))
        .map(|w| w[1].base - w[0].base)
        .collect();
    pitches.sort_by(f64::total_cmp);
    let pitch = pitches.get(pitches.len() / 2).copied().unwrap_or(fs * 2.0);
    let tight = |a: &Line, b: &Line| {
        let d = b.base - a.base;
        d <= b.fs * WRAP_LEADING && d < pitch * 0.85
    };
    let running = running_columns(&cols, &body);
    let ruled_on = ruled_rows(&cols, &band_edges(rules, x0, x1), &body);
    // A table whose first row sets its label's lines over its figures, and
    // its figures with no label beside them: its rows' figures stand at the
    // foot of each row, under the label ([`labels_row_below`]).
    let foot_set = body.first().is_some_and(|l| label_only(l))
        && body
            .iter()
            .find(|l| full(l))
            .is_some_and(|f| !f.chunks.iter().any(|c| column_of(&cols, c) == Some(0)))
        // Not a label wrapped round its figures, set level between its lines.
        && !matches!(&body[..], [l, n, m, ..] if full(n) && label_only(m) && {
            let d = leading(l, m);
            d > 0.0 && d <= l.fs.max(m.fs) * WRAP_LEADING
        });
    let reach = if foot_set { MAX_ROW_GAP } else { WRAP_LEADING };
    // A label's next line in such a table: set tight under it, or a line's
    // leading under it as [`leading`] measures, a descender aside. Its
    // lines run on to the figures at the row's foot.
    let wraps = |a: &Line, b: &Line| {
        tight(a, b)
            || (foot_set && {
                let d = leading(a, b);
                d > 0.0 && d <= a.fs.max(b.fs) * WRAP_LEADING
            })
    };
    let mut body_rows: Vec<(Vec<&Line>, bool)> = Vec::new(); // (lines, section)
    let mut restated_rows: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < body.len() {
        let l = body[i];
        // A block's line of column names: a row of its own, naming the
        // columns of the rows under it.
        if is_restated(l) {
            restated_rows.push(body_rows.len());
            body_rows.push((vec![l], false));
            i += 1;
            continue;
        }
        // A block's title, its lines together: a section.
        if is_title(l) {
            let mut ls = vec![l];
            i += 1;
            while i < body.len() && is_title(body[i]) {
                ls.push(body[i]);
                i += 1;
            }
            body_rows.push((ls, true));
            continue;
        }
        // A further line of a row ruled off on its own.
        if ruled_on[i] && body_rows.last().is_some_and(|(_, section)| !section) {
            body_rows.last_mut().unwrap().0.push(l);
            i += 1;
            continue;
        }
        if label_only(l) {
            // A row's label wrapped round its values, the values set level
            // between its two lines: `Eq. Conc. Range` over `in Sample (%)`,
            // the range's figures between them. Two lines of the label
            // column a line's leading apart, and between them a line of
            // values with no label of its own.
            if let (Some(&n), Some(&m)) = (body.get(i + 1), body.get(i + 2)) {
                let in_labels = |x: &Line| x.chunks.iter().all(|c| column_of(&cols, c) == Some(0));
                // A label's two lines, not two of a paragraph's: no line of
                // the label column runs on into them from above, a line's
                // leading up, nor on from them below (prose set beside a
                // chart's figures).
                let leading = |a: &Line, b: &Line| b.base - a.base <= a.fs.max(b.fs) * WRAP_LEADING;
                let above = i
                    .checked_sub(1)
                    .and_then(|j| body.get(j))
                    .is_some_and(|p| label_only(p) && leading(p, l));
                let below = body
                    .get(i + 3)
                    .is_some_and(|q| label_only(q) && leading(m, q));
                let values = n
                    .chunks
                    .iter()
                    .all(|c| column_of(&cols, c).is_some_and(|k| k > 0));
                if !above
                    && !below
                    && in_labels(l)
                    && in_labels(m)
                    && label_only(m)
                    && values
                    && !n.chunks.is_empty()
                    && l.base < n.base
                    && n.base < m.base
                    && m.base - l.base <= l.fs.max(m.fs) * WRAP_LEADING
                {
                    body_rows.push((vec![l, n, m], false));
                    i += 3;
                    continue;
                }
            }
            // Wrapped onto the next line, which carries the row's values.
            let next = body.get(i + 1).copied();
            // Or the label of the row of figures under it, which holds no
            // label of its own ([`labels_row_below`]). Not where the label
            // column's next line stands a line's leading under it, the
            // figures level between them: a paragraph's lines, or a label
            // wrapped round its values, which the case above reads.
            let round = body.get(i + 2).is_some_and(|m| {
                label_only(m) && {
                    let d = leading(l, m);
                    d > 0.0 && d <= l.fs.max(m.fs) * WRAP_LEADING
                }
            });
            if let Some(n) = next.filter(|n| !round && labels_row_below(&cols, l, n, fs, reach)) {
                body_rows.push((vec![l, n], false));
                i += 2;
                continue;
            }
            // In a table that sets its figures at the foot of its rows, a
            // label's lines running down onto a row of figures with no label
            // of its own are that row's label, whatever their next line
            // opens on (`Lamp, desk` over `LED, warm white`). A bold line
            // over plain ones is a group's label.
            if foot_set {
                let bold = |x: &Line| x.chunks.iter().all(|c| c.bold);
                let mut k = i;
                while k + 1 < body.len()
                    && k + 1 - i < MAX_WRAPPED_LINES
                    && label_only(body[k + 1])
                    && bold(body[k]) == bold(body[k + 1])
                    && wraps(body[k], body[k + 1])
                {
                    k += 1;
                }
                if let Some(&n) = body
                    .get(k + 1)
                    .filter(|n| k > i && labels_row_below(&cols, body[k], n, fs, reach))
                {
                    let mut ls: Vec<&Line> = body[i..=k].to_vec();
                    ls.push(n);
                    body_rows.push((ls, false));
                    i = k + 2;
                    continue;
                }
            }
            let forward = next.is_some_and(|n| tight(l, n) && continues(l, n));
            // Or the tail of the row above: set tight under it, or carrying
            // its label on ([`wraps_stub`]).
            // Not a line centred on the table, standing off its first
            // column's left edge: a band's title over the rows after it
            // (`TURBOCHARGERS` under a part's row), not a cell's next line.
            let back = body_rows.last().is_some_and(|(prev, section)| {
                let up = prev.last().unwrap();
                !section
                    && !forward
                    && !centred_band(&cols, up, l)
                    && (tight(up, l) || wraps_stub(&cols, up, l, next))
            });
            if back {
                body_rows.last_mut().unwrap().0.push(l);
                i += 1;
                continue;
            }
            if forward {
                let n = next.unwrap();
                if label_only(n) {
                    // A section label on two lines.
                    let mut ls = vec![l, n];
                    i += 2;
                    while i < body.len() && label_only(body[i]) && wraps(ls[ls.len() - 1], body[i])
                    {
                        ls.push(body[i]);
                        i += 1;
                    }
                    // Its lines over a row of figures that holds no label of
                    // its own: that row's label.
                    // Or its last line carried on by the row's own label,
                    // on the line with its figures.
                    let last = ls[ls.len() - 1];
                    if let Some(&n) = body.get(i).filter(|n| {
                        labels_row_below(&cols, last, n, fs, reach)
                            || (foot_set && full(n) && tight(last, n) && continues(last, n))
                    }) {
                        ls.push(n);
                        body_rows.push((ls, false));
                        i += 1;
                        continue;
                    }
                    let section = i < body.len();
                    body_rows.push((ls, section));
                } else {
                    body_rows.push((vec![l, n], false));
                    i += 2;
                }
                continue;
            }
            body_rows.push((vec![l], i + 1 < body.len()));
            i += 1;
            continue;
        }
        // A cell wrapped onto this line: the row above's.
        if body_rows.last().is_some_and(|(prev, section)| {
            !section
                && carries_on(
                    &cols,
                    &running,
                    i.checked_sub(2).and_then(|k| body.get(k)).copied(),
                    prev.last().unwrap(),
                    l,
                    body.get(i + 1).copied(),
                )
        }) {
            body_rows.last_mut().unwrap().0.push(l);
            i += 1;
            continue;
        }
        body_rows.push((vec![l], false));
        i += 1;
    }
    if std::env::var_os("FDOC_TEXTGRID_DEBUG").is_some() {
        eprintln!("TEXTGRID build pitch {pitch:.1} fs {fs:.1} cols {cols:?}");
        for ls in &head_rows {
            eprintln!(
                "  head {:?}",
                ls.iter()
                    .map(|l| (
                        l.base,
                        l.chunks
                            .iter()
                            .map(|c| (c.text.as_str(), c.x0 as i32, c.x1 as i32))
                            .collect::<Vec<_>>()
                    ))
                    .collect::<Vec<_>>()
            );
        }
        for (ls, sec) in &body_rows {
            eprintln!(
                "  row sec={sec} {:?}",
                ls.iter()
                    .map(|l| (
                        l.base,
                        l.chunks.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
                    ))
                    .collect::<Vec<_>>()
            );
        }
    }
    // A label alone at the foot is not the table's.
    while body_rows
        .last()
        .is_some_and(|(ls, _)| ls.iter().all(|l| label_only(l)))
    {
        body_rows.pop();
    }
    let figure_rows = body_rows
        .iter()
        .filter(|(ls, s)| !s && ls.iter().any(|l| full(l)))
        .count();
    if figure_rows < 2 {
        return None;
    }
    // Most rows put a value past the label column.
    let valued = body_rows
        .iter()
        .filter(|(ls, s)| {
            !s && ls.iter().any(|l| {
                l.chunks
                    .iter()
                    .any(|c| column_of(&cols, c).is_some_and(|k| k > 0))
            })
        })
        .count();
    if valued * 2 < figure_rows {
        return None;
    }

    // A table labels its rows, or names its columns: the tick labels of a
    // chart's axes do neither, and line up as well as any figures.
    let value_rows: Vec<&Vec<&Line>> = body_rows
        .iter()
        .filter(|(_, s)| !s)
        .map(|(ls, _)| ls)
        .collect();
    let labelled = value_rows
        .iter()
        .filter(|ls| {
            ls.iter().any(|l| {
                l.chunks.iter().any(|c| {
                    column_of(&cols, c) == Some(0)
                        && !is_figure(&c.text)
                        && c.text.chars().any(char::is_alphabetic)
                })
            })
        })
        .count();
    let named = head_rows.iter().any(|ls| {
        ls.iter()
            .flat_map(|l| l.chunks.iter())
            .filter(|c| !is_figure(&c.text) && c.text.chars().any(char::is_alphabetic))
            .count()
            >= 2
    });
    if labelled * 2 < value_rows.len() && !named {
        return None;
    }
    // An axis: a short table with a row of three figures or more in even
    // steps (`65 70 75 80`, `0.03 0.06 0.09`) is a chart's scale.
    let axis = value_rows.len() <= 3
        && value_rows.iter().any(|ls| {
            let xs: Vec<f64> = ls
                .iter()
                .flat_map(|l| l.chunks.iter())
                // A figure's grouping, by commas or by spaces, read away.
                .filter_map(|c| c.text.trim().replace([',', ' '], "").parse::<f64>().ok())
                .collect();
            xs.len() >= 3
                && !xs
                    .iter()
                    .all(|x| x.fract() == 0.0 && (1900.0..2100.0).contains(x))
                && {
                    let d = xs[1] - xs[0];
                    d != 0.0
                        && xs
                            .windows(2)
                            .all(|w| ((w[1] - w[0]) - d).abs() <= d.abs() * 0.01)
                }
        });
    if axis {
        return None;
    }
    // Display equations and their numbers: `(3.15a)` beside each.
    if cols.len() == 2 {
        let numbers: Vec<&str> = value_rows
            .iter()
            .flat_map(|ls| ls.iter().flat_map(|l| l.chunks.iter()))
            .filter(|c| column_of(&cols, c) == Some(1))
            .map(|c| c.text.trim())
            .collect();
        let numbered = |t: &str| {
            t.len() >= 3
                && t.starts_with('(')
                && t.ends_with(')')
                && t[1..t.len() - 1]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
                && t[1..t.len() - 1]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c.is_ascii_lowercase())
        };
        if !numbers.is_empty() && numbers.iter().all(|t| numbered(t)) {
            return None;
        }
    }
    // A contents page: entries over a rising column of page numbers, under
    // no header or one that says so. A header naming both columns makes it
    // a table of rising values (`Mineral or colloid type` and `CEC of pure
    // colloid`: 10, 30, 100, 150, 200); a label over one is a chart's.
    let head_label = |k: usize| {
        head_rows
            .iter()
            .flat_map(|ls| ls.iter().flat_map(|l| l.chunks.iter()))
            .filter(|c| column_of(&cols, c) == Some(k) && c.text.chars().any(char::is_alphabetic))
            .any(|c| !c.text.trim().to_lowercase().starts_with("page"))
    };
    let figures_named = head_label(0) && head_label(1);
    if cols.len() == 2 && !figures_named {
        let pages: Vec<u32> = value_rows
            .iter()
            .flat_map(|ls| ls.iter().flat_map(|l| l.chunks.iter()))
            .filter(|c| column_of(&cols, c) == Some(1))
            .filter_map(|c| c.text.trim().parse::<u32>().ok())
            .collect();
        if pages.len() >= 3
            && pages.len() * 10 >= value_rows.len() * 8
            && pages.windows(2).all(|w| w[0] <= w[1])
        {
            return None;
        }
    }
    // Cells set across rows, centred on them: a line of its own, no label
    // in it, between two rows a pitch apart, its cells in columns those
    // rows leave empty (`≥ 10 | Pass` between `Inj. #2` and `Inj. #3`, the
    // criterion and verdict of every injection). It is no row. Its cells
    // span the rows it stands centred on, as far up and down alike as its
    // columns stay empty, and are read into the first of them.
    let carried = carry_centred_lines(&mut body_rows, &mut restated_rows, &cols, pitch);
    // Boundaries.
    let all_rows: Vec<Vec<&Line>> = head_rows
        .iter()
        .cloned()
        .chain(body_rows.iter().map(|(ls, _)| ls.clone()))
        .collect();
    let top = |ls: &Vec<&Line>| ls.iter().map(|l| l.y0).fold(f64::MAX, f64::min);
    let bottom = |ls: &Vec<&Line>| ls.iter().map(|l| l.y1).fold(f64::MIN, f64::max);
    let mut ys = vec![top(&all_rows[0]) - 0.5];
    for w in all_rows.windows(2) {
        let (a, b) = (bottom(&w[0]), top(&w[1]));
        let y = if b > a {
            (a + b) / 2.0
        } else {
            let (pa, pb) = (w[0].last().unwrap().base, w[1][0].base);
            (pa + pb) / 2.0 - fs * 0.3
        };
        ys.push(y.max(*ys.last().unwrap() + 0.1));
    }
    ys.push(bottom(all_rows.last().unwrap()).max(*ys.last().unwrap()) + 0.5);
    let left = all_rows
        .iter()
        .flatten()
        .flat_map(|l| l.chunks.iter().map(|c| c.x0))
        .fold(f64::MAX, f64::min)
        .min(cols[0].0);
    let right = all_rows
        .iter()
        .flatten()
        .flat_map(|l| l.chunks.iter().map(|c| c.x1))
        .fold(f64::MIN, f64::max)
        .max(cols[cols.len() - 1].1);
    let mut xs = vec![left - 0.5];
    for w in cols.windows(2) {
        // Just left of the next column's ink: a label's leaders run up to it.
        xs.push(((w[0].1 + w[1].0) / 2.0).max(w[1].0 - fs * 0.5));
    }
    xs.push(right + 0.5);

    // Header spans: a label across a gutter, or a rule under it that reaches
    // across one, names every column it covers.
    let ncols = cols.len();
    // A label over the figures reads its rule's whole run of group
    // underlines where it is set as a group's label is: centred over the
    // run, as the banner passes below take a centred label, and the only
    // label of its header row over it. A column's label set to one side of
    // the cells' borders run on under its neighbour (`OP` over `OP | LOS`)
    // is not. The labels' own head reads the piece under it, not a rule
    // across the header.
    let group_run = |row: &[&Line], l: &Line, c: &Chunk| -> Option<(f64, f64)> {
        if column_of(&cols, c).is_none_or(|k| k == 0) {
            return None;
        }
        rule_at(l, c, true).filter(|&(a, b)| {
            let centred = ((c.x0 + c.x1) / 2.0 - (a + b) / 2.0).abs() <= (b - a) * 0.15;
            centred
                && !row.iter().flat_map(|o| o.chunks.iter()).any(|d| {
                    let m = (d.x0 + d.x1) / 2.0;
                    !std::ptr::eq(d, c) && m >= a && m <= b
                })
        })
    };
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    // The header rows with a label underlined by a rule or run of its own.
    let mut underlined: Vec<usize> = Vec::new();
    for (r, ls) in head_rows.iter().enumerate() {
        for l in ls {
            for c in &l.chunks {
                let mut ks = covered(&cols, c);
                let run = group_run(ls, l, c);
                // A rule under several labels of the row is none of theirs
                // alone: the groups it underlines are cut between them below.
                let shared = |&(a, b): &(f64, f64)| {
                    ls.iter().flat_map(|o| o.chunks.iter()).any(|d| {
                        let m = (d.x0 + d.x1) / 2.0;
                        !std::ptr::eq(d, c) && m >= a && m <= b
                    })
                };
                if let Some((a, b)) = run.or_else(|| rule_under(l, c).filter(|r| !shared(r))) {
                    let wide = Chunk {
                        x0: a,
                        x1: b,
                        ..c.clone()
                    };
                    let under = covered(&cols, &wide);
                    if under.len() >= 2 {
                        underlined.push(r);
                    }
                    if under.len() > ks.len() {
                        ks = under;
                    }
                }
                // A label alone on its header line, centred over the
                // columns of figures, names them all: `(in millions)`.
                let lone =
                    l.chunks.len() == 1 && ncols >= 3 && column_of(&cols, c).is_some_and(|k| k > 0);
                if lone && ks.len() < ncols - 1 {
                    let (a, b) = (cols[1].0, cols[ncols - 1].1);
                    let mid = (c.x0 + c.x1) / 2.0;
                    if (mid - (a + b) / 2.0).abs() <= (b - a) * 0.15
                        && c.width() > cols[1].1 - cols[1].0
                    {
                        ks = (1..ncols).collect();
                    }
                }
                if ks.len() >= 2 {
                    spans.push((r, ks[0], ks[ks.len() - 1] + 1));
                }
            }
        }
    }
    // Labels each set over the middle of a group of columns, two columns'
    // width or less: groups' names centred over the runs they head (`Sex` over
    // `Markers | Position(cM) | P-value`, `Sex + Smoking` over the next
    // three). The groups tile the columns a rule under them all runs across,
    // or else every column past the stub; each label is centred over its own
    // run, within 15% of its width, as the banner passes above take a centred
    // label. Of the cuts that centre them all, the one centring them best
    // stands.
    for r in 0..head_rows.len().saturating_sub(1) {
        let mut labels: Vec<(usize, f64)> = Vec::new();
        // The spans the labels' own words make: no more than where they
        // stand, and given up for the groups found here.
        let mut own: Vec<(usize, usize, usize)> = Vec::new();
        let mut wide = false;
        for c in head_rows[r].iter().flat_map(|l| l.chunks.iter()) {
            let ks = covered(&cols, c);
            if ks.len() > 2 {
                wide = true;
            }
            if ks.len() == 2 {
                own.push((r, ks[0], ks[1] + 1));
            }
            if let Some(k) = column_of(&cols, c) {
                labels.push((k, (c.x0 + c.x1) / 2.0));
            }
        }
        labels.sort_by(|a, b| a.1.total_cmp(&b.1));
        let n = labels.len();
        // A label with an underline of its own has said what it spans, even
        // where that is just the two columns its words reach: `September 30,
        // 2016` underlined across `Carrying Amount | Fair Value`, with a
        // `Level` column before it that is neither group's.
        if wide
            || underlined.contains(&r)
            || n < 2
            || n * 2 > ncols
            || labels.iter().any(|&(k, ..)| k == 0)
            || labels.windows(2).any(|w| w[0].0 == w[1].0)
            || labels.iter().any(|&(k, ..)| {
                spans
                    .iter()
                    .any(|sp| sp.0 == r && sp.1 <= k && k < sp.2 && !own.contains(sp))
            })
        {
            continue;
        }
        let named_below: Vec<usize> = head_rows[r + 1]
            .iter()
            .flat_map(|l| l.chunks.iter())
            .filter_map(|c| column_of(&cols, c))
            .collect();
        // The stretch the groups tile: under a rule drawn below every label,
        // its columns; else every column past the stub.
        // Below the labels' middle: an underline can sit on their baseline.
        let base = head_rows[r]
            .iter()
            .map(|l| (l.y0 + l.base) / 2.0)
            .fold(f64::MIN, f64::max);
        let next_top = head_rows[r + 1]
            .iter()
            .map(|l| l.y0)
            .fold(f64::MAX, f64::min);
        let ruled = rules
            .iter()
            .filter(|ru| {
                ru.orientation == Orientation::Horizontal
                    && ru.axis_pos() > base
                    && ru.axis_pos() < next_top
                    && labels
                        .iter()
                        .all(|&(_, m)| ru.bbox.x0 <= m && ru.bbox.x1 >= m)
            })
            .map(|ru| {
                let ks: Vec<usize> = (0..ncols)
                    .filter(|&j| {
                        let (a, b) = cols[j];
                        ru.bbox.x1.min(b) - ru.bbox.x0.max(a) > (b - a) * 0.5
                    })
                    .collect();
                ks
            })
            .find(|ks| !ks.is_empty());
        let (lo, hi) = match ruled {
            Some(ks) => (ks[0], ks[ks.len() - 1] + 1),
            None => (1, ncols),
        };
        if labels.iter().any(|&(k, ..)| k < lo || k >= hi) {
            continue;
        }
        // Each cut: the first column of every group after the first.
        let mut best: Option<(f64, Vec<usize>)> = None;
        let mut cut: Vec<usize> = labels[1..].iter().map(|_| 0).collect();
        fn search(
            i: usize,
            labels: &[(usize, f64)],
            cut: &mut Vec<usize>,
            (lo, hi): (usize, usize),
            cols: &[(f64, f64)],
            named_below: &[usize],
            best: &mut Option<(f64, Vec<usize>)>,
        ) {
            if i == cut.len() {
                let mut bounds = vec![lo];
                bounds.extend(cut.iter().copied());
                bounds.push(hi);
                let mut err = 0.0;
                for (g, w) in bounds.windows(2).enumerate() {
                    let (a, b) = (cols[w[0]].0, cols[w[1] - 1].1);
                    let off = ((a + b) / 2.0 - labels[g].1).abs();
                    if off > (b - a) * 0.15 || !(w[0]..w[1]).all(|j| named_below.contains(&j)) {
                        return;
                    }
                    err += off;
                }
                if best.as_ref().is_none_or(|(e, _)| err < *e) {
                    *best = Some((err, cut.clone()));
                }
                return;
            }
            let from = if i == 0 { lo } else { cut[i - 1] } + 1;
            let from = from.max(labels[i].0 + 1);
            for b in from..=labels[i + 1].0 {
                cut[i] = b;
                search(i + 1, labels, cut, (lo, hi), cols, named_below, best);
            }
        }
        search(
            0,
            &labels,
            &mut cut,
            (lo, hi),
            &cols,
            &named_below,
            &mut best,
        );
        if let Some((_, cut)) = best {
            spans.retain(|sp| !own.contains(sp));
            let mut bounds = vec![lo];
            bounds.extend(cut);
            bounds.push(hi);
            for w in bounds.windows(2) {
                spans.push((r, w[0], w[1]));
            }
        }
    }
    // A banner centred over the columns between its neighbours that the row
    // under it names is theirs, however few of them its words cover:
    // `Average Annual Growth` over five year ranges between `AMS` and
    // `Remittance`. A rule under it as wide as its columns says what it
    // spans, and stands.
    for r in 0..head_rows.len().saturating_sub(1) {
        let labels: Vec<(usize, &Line, &Chunk)> = head_rows[r]
            .iter()
            .flat_map(|l| l.chunks.iter().map(move |c| (*l, c)))
            .filter_map(|(l, c)| column_of(&cols, c).map(|k| (k, l, c)))
            .collect();
        let named_below: Vec<usize> = head_rows[r + 1]
            .iter()
            .flat_map(|l| l.chunks.iter())
            .filter_map(|c| column_of(&cols, c))
            .collect();
        for &(k, l, c) in &labels {
            let ks = covered(&cols, c);
            // A rule narrower than the label's own columns says nothing of
            // what it spans.
            let ruled = group_run(&head_rows[r], l, c)
                .or_else(|| rule_under(l, c))
                .is_some_and(|(a, b)| {
                    covered(
                        &cols,
                        &Chunk {
                            x0: a,
                            x1: b,
                            ..c.clone()
                        },
                    )
                    .len()
                        >= ks.len()
                });
            if ks.len() < 2 || ruled {
                continue;
            }
            // Its neighbours by the columns they cover, not their centres:
            // a banner over two columns holds both.
            let spread = |d: &Chunk, j: usize| {
                let ds = covered(&cols, d);
                if ds.is_empty() {
                    (j, j)
                } else {
                    (ds[0], ds[ds.len() - 1])
                }
            };
            // Nor into a span a banner to its left was just given.
            let lo = labels
                .iter()
                .filter(|(j, _, d)| !std::ptr::eq(*d, c) && spread(d, *j).1 < ks[0])
                .map(|(j, _, d)| spread(d, *j).1 + 1)
                .chain(
                    spans
                        .iter()
                        .filter(|&&(sr, _, c1)| sr == r && c1 <= ks[ks.len() - 1])
                        .map(|&(_, _, c1)| c1),
                )
                .max()
                .unwrap_or(1);
            let hi = labels
                .iter()
                .filter(|(j, _, d)| !std::ptr::eq(*d, c) && spread(d, *j).0 > ks[ks.len() - 1])
                .map(|(j, _, d)| spread(d, *j).0)
                .min()
                .unwrap_or(ncols);
            if lo >= ks[0] && hi <= ks[ks.len() - 1] + 1 {
                continue;
            }
            let (a, b) = (cols[lo].0, cols[hi - 1].1);
            let centred = ((c.x0 + c.x1) / 2.0 - (a + b) / 2.0).abs() <= (b - a) * 0.15;
            if centred && lo <= k && (lo..hi).all(|j| named_below.contains(&j)) {
                spans.retain(|&(sr, c0, c1)| !(sr == r && c0 <= k && k < c1));
                spans.push((r, lo, hi));
            }
        }
    }
    // A banner row's label names the columns to its right as far as the
    // next label, where the row under it names them: `EUR` over `Unit` and
    // `Total`.
    for r in 0..head_rows.len().saturating_sub(1) {
        let mut at: Vec<(usize, usize)> = head_rows[r]
            .iter()
            .flat_map(|l| l.chunks.iter())
            .filter_map(|c| column_of(&cols, c).map(|k| (k, covered(&cols, c).len())))
            .collect();
        at.sort();
        let named_below: Vec<usize> = head_rows[r + 1]
            .iter()
            .flat_map(|l| l.chunks.iter())
            .filter_map(|c| column_of(&cols, c))
            .collect();
        // Labels read up from the rows below span down, not across.
        at.retain(|&(k, _)| !(r == 0 && lifted_cols.contains(&k)));
        if at.is_empty() || at.len() * 2 > ncols || at.iter().any(|&(k, _)| k == 0) {
            continue;
        }
        for (i, &(k, n)) in at.iter().enumerate() {
            if n >= 2
                || spans
                    .iter()
                    .any(|&(sr, c0, c1)| sr == r && c0 <= k && k < c1)
            {
                continue;
            }
            // As far as the next label, or a span given to one already.
            let next = at.get(i + 1).map_or(ncols, |&(k2, _)| k2).min(
                spans
                    .iter()
                    .filter(|&&(sr, c0, _)| sr == r && c0 > k)
                    .map(|&(_, c0, _)| c0)
                    .min()
                    .unwrap_or(ncols),
            );
            let end = (k + 1..next).take_while(|c| named_below.contains(c)).last();
            if let Some(e) = end {
                spans.push((r, k, e + 1));
            }
        }
    }
    let header_rows = head_rows.len();
    let sub_headers: Vec<usize> = body_rows
        .iter()
        .enumerate()
        .filter(|(_, (_, s))| *s)
        .map(|(i, _)| header_rows + i)
        .collect();
    for &r in &sub_headers {
        spans.push((r, 0, ncols));
    }
    let restated_headers: Vec<usize> = restated_rows.iter().map(|&i| header_rows + i).collect();
    // Each chunk's glyphs into its cell: a header label across columns into
    // the first it names, a section label into the first column.
    let mut cells: Vec<Vec<usize>> = vec![Vec::new(); all_rows.len() * ncols];
    // One value for a pair of columns ([`part_pairs`]), set across the
    // gutter between them, is a cell of both.
    let over_pair = |l: &Line, i: usize| {
        let c = &l.chunks[i];
        let (mut x0, mut x1) = (c.x0, c.x1);
        if let Some(n) = l.chunks.get(i + 1).filter(|n| closes(c, n)) {
            x1 = n.x1;
        }
        if let Some(p) = i.checked_sub(1).map(|j| &l.chunks[j]) {
            if closes(p, c) {
                x0 = p.x0;
            }
        }
        pairs
            .iter()
            .find(|&&(a, b)| x0 < b && x1 > a && (x0 + x1) / 2.0 > a && (x0 + x1) / 2.0 < b)
            .and_then(|&(a, _)| cols.iter().rposition(|col| col.0 < a))
    };
    for (r, ls) in all_rows.iter().enumerate() {
        let section = sub_headers.contains(&r);
        for l in ls {
            let mut prev: Option<(usize, &Chunk)> = None;
            for (i, c) in l.chunks.iter().enumerate() {
                let k = if section {
                    0
                } else if r < header_rows {
                    let ks = covered(&cols, c);
                    if ks.len() >= 2 {
                        ks[0]
                    } else {
                        column_of(&cols, c).unwrap_or(0)
                    }
                } else if let Some(k) = over_pair(l, i) {
                    if !spans.contains(&(r, k, k + 2)) {
                        spans.push((r, k, k + 2));
                    }
                    k
                } else {
                    column_of(&cols, c).unwrap_or(0)
                };
                if let Some((pk, p)) = prev {
                    if pk == k {
                        cells[r * ncols + k].extend(&p.trailing);
                    }
                }
                cells[r * ncols + k].extend(&c.glyphs);
                prev = Some((k, c));
            }
        }
    }
    // A total's label set over the items' figures, its amount further on
    // (`Totaal exclusief BTW | € 156,20` under `Prijs/st`): it names the
    // row's amount, as a statement's total names its line from the stub.
    // Read into the first column and spanning the columns to its own, it is
    // the row's label, not a value of the column it stands over.
    for (r, ls) in all_rows.iter().enumerate().skip(header_rows) {
        let in_block = |l: &&Line| totals_bases.iter().any(|&b| (b - l.base).abs() < 0.01);
        if sub_headers.contains(&r) || ls.is_empty() || !ls.iter().all(in_block) {
            continue;
        }
        let chunks: Vec<&Chunk> = ls.iter().flat_map(|l| l.chunks.iter()).collect();
        let [label, amount] = chunks[..] else {
            continue;
        };
        let k = column_of(&cols, label).unwrap_or(0);
        let after = column_of(&cols, amount).is_some_and(|a| a > k);
        if k == 0
            || !after
            || (0..k).any(|c| !cells[r * ncols + c].is_empty())
            || spans
                .iter()
                .any(|&(sr, c0, c1)| sr == r && c0 <= k && k < c1)
        {
            continue;
        }
        let moved = std::mem::take(&mut cells[r * ncols + k]);
        cells[r * ncols].extend(moved);
        spans.push((r, 0, k + 1));
    }
    // The lines carried into the first row of the rows they span.
    let mut carried_downs: Vec<(usize, usize, usize)> = Vec::new();
    for &(a, l, b) in &carried {
        let (r, end) = (header_rows + a, header_rows + b);
        let mut prev: Option<(usize, &Chunk)> = None;
        for c in &l.chunks {
            let k = column_of(&cols, c).unwrap_or(0);
            if let Some((pk, p)) = prev {
                if pk == k {
                    cells[r * ncols + k].extend(&p.trailing);
                }
            }
            cells[r * ncols + k].extend(&c.glyphs);
            prev = Some((k, c));
            if !carried_downs.contains(&(r, k, end)) {
                carried_downs.push((r, k, end));
            }
        }
    }
    let downs = [
        downs,
        body_downs(
            &all_rows,
            &mut cells,
            &carried_downs,
            rules,
            &xs,
            header_rows,
            &sub_headers,
        ),
        carried_downs,
    ]
    .concat();
    let spread = spread_in_gutters(&all_rows, &mut cells, &cols, header_rows, &sub_headers);
    spans.extend(spread.iter().copied());
    let spread: Vec<(usize, usize)> = spread.iter().map(|&(r, c, _)| (r, c)).collect();
    Some(Grid {
        page,
        bbox: BBox {
            x0: xs[0],
            y0: ys[0],
            x1: xs[xs.len() - 1],
            y1: ys[ys.len() - 1],
        },
        xs,
        ys,
        layout: Some(std::sync::Arc::new(TableLayout {
            header_rows,
            spans,
            spread,
            downs,
            sub_headers,
            restated_headers,
            cells,
            claimed: Vec::new(),
        })),
    })
}

/// Body cells set across two columns: `(row, first column, end column)`.
///
/// A value standing in the gutter between two columns, clear of both
/// columns' ink and centred on the two (within a tenth of their width),
/// past the row's label, where its row has nothing else in either but
/// fills two of its other columns or more and half of them, and the other
/// rows fill both, is set across both: a limit of quantitation `1.5` given once for a
/// compound's two isomers, under `Homo.A | Homo.B`. It is read into the
/// first of the two.
fn spread_in_gutters(
    rows: &[Vec<&Line>],
    cells: &mut [Vec<usize>],
    cols: &[(f64, f64)],
    header_rows: usize,
    sections: &[usize],
) -> Vec<(usize, usize, usize)> {
    let ncols = cols.len();
    let mut out = Vec::new();
    for (r, ls) in rows.iter().enumerate().skip(header_rows) {
        if sections.contains(&r) {
            continue;
        }
        let chunks: Vec<&Chunk> = ls.iter().flat_map(|l| l.chunks.iter()).collect();
        for c in &chunks {
            let Some(k) =
                (0..ncols.saturating_sub(1)).find(|&k| c.x0 >= cols[k].1 && c.x1 <= cols[k + 1].0)
            else {
                continue;
            };
            let (a, b) = (cols[k].0, cols[k + 1].1);
            let centred = ((c.x0 + c.x1) / 2.0 - (a + b) / 2.0).abs() <= (b - a) / 10.0;
            // Nothing else of the row in either column.
            let alone = chunks.iter().all(|d| {
                std::ptr::eq(*d, *c) || !column_of(cols, d).is_some_and(|j| j == k || j == k + 1)
            });
            // Two columns of values, both filled on two thirds of the other
            // rows or more: a note's mark or a stray figure in the gutter of
            // columns that hold little is no value of theirs.
            let others: Vec<usize> = (header_rows..rows.len())
                .filter(|&o| o != r && !sections.contains(&o))
                .collect();
            let both = others
                .iter()
                .filter(|&&o| {
                    !cells[o * ncols + k].is_empty() && !cells[o * ncols + k + 1].is_empty()
                })
                .count();
            // In a row of values: past its label, two of its other columns
            // or more filled, and half of them (a label's row carrying its
            // notes' marks out among the figures is none).
            let rest: Vec<usize> = (1..ncols).filter(|&j| j != k && j != k + 1).collect();
            let filled = rest
                .iter()
                .filter(|&&j| !cells[r * ncols + j].is_empty())
                .count();
            let valued = k >= 1 && filled >= 2 && filled * 2 >= rest.len();
            if !centred || !alone || !valued || both < 2 || both * 3 < others.len() * 2 {
                continue;
            }
            let held = std::mem::take(&mut cells[r * ncols + k + 1]);
            cells[r * ncols + k].extend(held);
            out.push((r, k, k + 2));
        }
    }
    out
}

/// The lines set across rows, centred on them, taken out of the body's
/// rows ([`build`]): `(first row, line, end row)` for each, in the rows as
/// they stand once those lines are out, `restated` renumbered alike.
///
/// Such a line was read as a row of its own:
/// - no label in it, nothing in the label column, and no section;
/// - between two rows at most a pitch and a half apart, where a row
///   between them would need two pitches;
/// - its cells in columns both of those rows leave empty.
///
/// Its cells span the rows it stands centred on (within half a pitch), as
/// far up and down alike as their columns stay empty, two rows each side
/// or more: `95 – 105% | Pass`
/// between `Prep 2` and `Prep 3` holds for `Prep 1` to `Average`, the
/// group's `%RSD` row giving a criterion of its own. Lines whose spans
/// meet are left as rows: two tables side by side, read as one, their
/// lines staggered.
fn carry_centred_lines<'a>(
    body_rows: &mut Vec<(Vec<&'a Line>, bool)>,
    restated: &mut [usize],
    cols: &[(f64, f64)],
    pitch: f64,
) -> Vec<(usize, &'a Line, usize)> {
    let n = body_rows.len();
    let ks_of = |ls: &[&Line]| -> Vec<usize> {
        ls.iter()
            .flat_map(|l| l.chunks.iter())
            .filter_map(|c| column_of(cols, c))
            .collect()
    };
    let mid = |ls: &[&Line]| {
        let lo = ls.iter().map(|l| l.base).fold(f64::MAX, f64::min);
        let hi = ls.iter().map(|l| l.base).fold(f64::MIN, f64::max);
        (lo + hi) / 2.0
    };
    // (row, reach): the line's row, and how many rows up and down it spans.
    let mut found: Vec<(usize, usize)> = Vec::new();
    for r in 1..n.saturating_sub(1) {
        let (ls, section) = &body_rows[r];
        if *section || ls.len() != 1 || restated.contains(&r) {
            continue;
        }
        let l = ls[0];
        let ks = ks_of(ls);
        if ks.is_empty() || ks.contains(&0) {
            continue;
        }
        let clear = |i: usize| {
            let (rls, sec) = &body_rows[i];
            !sec && !restated.contains(&i) && ks_of(rls).iter().all(|k| !ks.contains(k))
        };
        let (above, below) = (mid(&body_rows[r - 1].0), mid(&body_rows[r + 1].0));
        if !(l.base > above && l.base < below && below - above <= pitch * 1.5) {
            continue;
        }
        let mut reach = 0;
        let mut e = 1;
        while e <= r && r + e < n && clear(r - e) && clear(r + e) {
            let centre = (mid(&body_rows[r - e].0) + mid(&body_rows[r + e].0)) / 2.0;
            if (l.base - centre).abs() <= pitch * 0.5 {
                reach = e;
            }
            e += 1;
        }
        // Two rows or more each side: a line between two rows only is as
        // much a staggered line of a table beside this one, or a chart's
        // label among its ticks, as a cell set across the two.
        if reach >= 2 {
            found.push((r, reach));
        }
    }
    // Spans that meet or overlap are no cells across rows but rows of two
    // tables set side by side, their lines staggered: each line of one
    // falls between two of the other's.
    let reach_of = |&(r, reach): &(usize, usize)| (r - reach, r + reach);
    let found: Vec<(usize, usize)> = found
        .iter()
        .filter(|f| {
            let (a, b) = reach_of(f);
            !found.iter().any(|o| {
                let (c, d) = reach_of(o);
                o.0 != f.0 && c <= b && a <= d
            })
        })
        .copied()
        .collect();
    if found.is_empty() {
        return Vec::new();
    }
    let gone: Vec<usize> = found.iter().map(|&(r, _)| r).collect();
    let renumber = |i: usize| i - gone.iter().filter(|&&g| g < i).count();
    let carried: Vec<(usize, &'a Line, usize)> = found
        .iter()
        .map(|&(r, reach)| {
            (
                renumber(r - reach),
                body_rows[r].0[0],
                renumber(r + reach) + 1,
            )
        })
        .collect();
    for i in restated.iter_mut() {
        *i = renumber(*i);
    }
    let mut i = 0;
    body_rows.retain(|_| {
        i += 1;
        !gone.contains(&(i - 1))
    });
    carried
}

/// Body cells that span rows, read from the groups the ruling draws:
/// `(first row, column, end row)`.
///
/// A table read here takes each line as a row. One that rules its rows off
/// in groups, a rule across the whole table under each, sets some columns
/// once per group, on its first line, and others line by line: a tip size
/// and its colour over the four volumes tested with it, each volume with
/// its own errors. A column with a value on a group's first line and none
/// on its others, where another column fills every line, is one cell over
/// the group, as [`Grid::text_merges`] reads it in a ruled grid.
///
/// Claimed only for groups closed by rules across the table above and
/// below, and only where two groups or more show it. A table ruled under
/// its header and at its foot is one group, and a sparse column in it is
/// values missing from some rows, not a span.
fn body_downs(
    rows: &[Vec<&Line>],
    cells: &mut [Vec<usize>],
    carried: &[(usize, usize, usize)],
    rules: &[Rule],
    xs: &[f64],
    header_rows: usize,
    sections: &[usize],
) -> Vec<(usize, usize, usize)> {
    let ncols = xs.len().saturating_sub(1);
    let n = rows.len();
    if ncols < 2 || n < header_rows + 4 {
        return Vec::new();
    }
    let (left, right) = (xs[0], xs[ncols]);
    let flat: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.orientation == Orientation::Horizontal)
        .collect();
    // A rule across the whole table between row `r - 1` and row `r`, or
    // under the last row where `r` is `n`.
    let across = |r: usize| -> bool {
        let Some(upper) = rows.get(r.wrapping_sub(1)) else {
            return false;
        };
        let base = upper.iter().map(|l| l.base).fold(f64::MIN, f64::max);
        let fs = upper.iter().map(|l| l.fs).fold(1.0, f64::max);
        let hi = match rows
            .get(r)
            .and_then(|ls| ls.iter().min_by(|a, b| a.base.total_cmp(&b.base)))
        {
            Some(lower) => lower.base - lower.fs * 0.5,
            None => base + fs * 1.5,
        };
        let cover: f64 = flat
            .iter()
            .filter(|h| h.bbox.y0 >= base - fs * 0.2 && h.bbox.y0 <= hi)
            .map(|h| (h.bbox.x1.min(right) - h.bbox.x0.max(left)).max(0.0))
            .sum();
        cover >= 0.9 * (right - left)
    };
    let cuts: Vec<usize> = (header_rows..=n)
        .filter(|&r| sections.contains(&r) || across(r))
        .collect();
    let empty = |r: usize, k: usize| cells[r * ncols + k].is_empty();
    // Filled, or under a cell carried across rows ([`carry_centred_lines`]).
    let filled = |r: usize, k: usize| {
        !empty(r, k)
            || carried
                .iter()
                .any(|&(r0, c, r1)| c == k && r > r0 && r < r1)
    };
    // The group's middle row, or either of its two middle rows: a value set
    // centred down a group of three rows or more stands on it.
    let centred = |a: usize, b: usize, m: usize| {
        let len = b - a;
        len >= 3 && (m == a + len / 2 || (len.is_multiple_of(2) && m + 1 == a + len / 2))
    };
    let mut downs = Vec::new();
    // Values set centred, (row, first row, column): read into the group's
    // first row, as a value spanning rows is.
    let mut moves: Vec<(usize, usize, usize)> = Vec::new();
    let mut groups = 0;
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if b - a < 2 || (a..b).any(|r| sections.contains(&r)) || !across(a) || !across(b) {
            continue;
        }
        let full = (0..ncols).any(|k| (a..b).all(|r| !empty(r, k)));
        // A label set centred names the group (a person over their
        // grants). A figure set centred speaks for it only where each other
        // column of the group is full or holds one value: a table of
        // figures that leaves cells empty sets a row's figure on its row,
        // middle or not.
        let dense = (0..ncols).all(|k| {
            let n = (a..b).filter(|&r| filled(r, k)).count();
            n <= 1 || n == b - a
        });
        let text_at = |r: usize, k: usize| {
            rows[r]
                .iter()
                .flat_map(|l| l.chunks.iter())
                .filter(|c| {
                    let m = (c.x0 + c.x1) / 2.0;
                    m >= xs[k] && m < xs[k + 1]
                })
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let once: Vec<(usize, usize)> = (0..ncols)
            .filter_map(|k| {
                let held: Vec<usize> = (a..b).filter(|&r| !empty(r, k)).collect();
                match held[..] {
                    [m] if m == a
                        || (centred(a, b, m) && (dense || !is_figure(&text_at(m, k)))) =>
                    {
                        Some((k, m))
                    }
                    _ => None,
                }
            })
            .collect();
        if full && !once.is_empty() {
            groups += 1;
            for (k, m) in once {
                downs.push((a, k, b));
                if m != a {
                    moves.push((m, a, k));
                }
            }
        }
    }
    if groups < 2 {
        return Vec::new();
    }
    for (m, a, k) in moves {
        let held = std::mem::take(&mut cells[m * ncols + k]);
        cells[a * ncols + k] = held;
    }
    downs
}

/// Record on a table read here the glyphs its cells take from the page.
pub fn claim(g: &mut Grid, glyphs: &[Glyph]) {
    if let Some(lay) = g.layout.as_mut() {
        let lay = std::sync::Arc::make_mut(lay);
        let mut ids: Vec<usize> = lay
            .cells
            .iter()
            .flatten()
            .map(|&i| glyphs[i].draw_index)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        lay.claimed = ids;
    }
}

/// Cut each band of a grid ruled by its figures' underlines
/// ([`crate::table::ruled_by_underlines`]) that holds two lines of figures
/// or more into a row per line. Such rules close a group of rows, a rule
/// under the figures a subtotal sums and a double rule under a total, and
/// the rows between them are ruled by nothing: each line of figures is a
/// row, and so is each line between them (a section's label over its
/// rows). A band with fewer lines of figures is left whole: a header's
/// labels wrapped over its lines, or a figure with a note under it.
pub fn split_underlined_bands(g: &mut Grid, lines: &[Line]) {
    let cols = g.cols();
    if cols < 3 || g.layout.is_some() {
        return;
    }
    // A line's chunks inside the grid, each with the column its middle is in.
    let xs = g.xs.clone();
    fn inside<'a>(l: &'a Line, xs: &[f64]) -> Vec<(usize, &'a Chunk)> {
        let (x0, x1) = (xs[0], xs[xs.len() - 1]);
        l.chunks
            .iter()
            .filter_map(|c| {
                let m = (c.x0 + c.x1) / 2.0;
                (m > x0 && m < x1).then(|| {
                    (
                        xs.windows(2)
                            .position(|w| m >= w[0] && m < w[1])
                            .unwrap_or(0),
                        c,
                    )
                })
            })
            .collect()
    }
    // Figures in two of the columns after the first, the labels' column.
    let figured = |l: &Line| {
        let mut with: Vec<usize> = inside(l, &xs)
            .into_iter()
            .filter(|(k, c)| *k > 0 && is_figure(&c.text) && !is_year(&c.text))
            .map(|(k, _)| k)
            .collect();
        with.dedup();
        with.len() >= 2
    };
    let mut cuts = Vec::new();
    for w in g.ys.windows(2) {
        let band: Vec<(f64, f64)> = lines
            .iter()
            .filter(|l| l.base > w[0] && l.base <= w[1])
            .filter_map(|l| {
                let held = inside(l, &xs);
                let top = held.iter().map(|(_, c)| c.y0).fold(f64::MAX, f64::min);
                let bottom = held.iter().map(|(_, c)| c.y1).fold(f64::MIN, f64::max);
                (!held.is_empty()).then_some((top, bottom))
            })
            .collect();
        let rows_of_figures = lines
            .iter()
            .filter(|l| l.base > w[0] && l.base <= w[1] && figured(l))
            .count();
        if rows_of_figures < 2 {
            continue;
        }
        for p in band.windows(2) {
            // Midway between one line's ink and the next one's; lines whose
            // ink overlaps are not cut.
            if p[1].0 > p[0].1 {
                cuts.push((p[0].1 + p[1].0) / 2.0);
            }
        }
    }
    if cuts.is_empty() {
        return;
    }
    g.ys.extend(cuts);
    g.ys.sort_by(f64::total_cmp);
}

/// The regions of grids ruled with horizontals only: their bands are not
/// rows and their segments' ends are not columns.
pub fn unruled_grids(
    grids: &[Grid],
    rules: &[Rule],
    fills: &[crate::rule::Fill],
    lines: &[Line],
) -> Vec<usize> {
    (0..grids.len())
        .filter(|&i| {
            let g = &grids[i];
            // Its horizontals do rule its rows, one by one.
            let rows_ruled = || {
                ruled_row_by_row(g, rules, fills, lines)
                    && !lumped(g, lines, fills)
                    && !labels_outside(g, lines)
            };
            !has_vertical(rules, &g.bbox) && !rows_ruled()
        })
        .collect()
}

/// A reading that puts in one cell figures the seed's ruling sets in
/// different columns: figures on both sides of one of the ruled grid's
/// column edges, no glyph across it (`$ 4,137 $ 3,610 $ 3,547` under one
/// year, where the rules are drawn a column at a time). Its text read so is
/// no table; left as text, it says nothing wrong. A figure's glyphs set
/// across an edge say the edge is no column's.
pub fn merges_drawn_columns(g: &Grid, edges: &[f64], within: &BBox, glyphs: &[Glyph]) -> bool {
    let Some(lay) = g.layout.as_deref() else {
        return false;
    };
    lay.cells.iter().any(|cell| {
        // The cell's glyphs among the stack's rows: its edges say nothing of
        // a table above or below it read with it.
        let inked: Vec<(&Glyph, BBox)> = cell
            .iter()
            .filter_map(|&i| glyphs.get(i))
            .filter_map(|gl| gl.bbox.map(|b| (gl, b)))
            .filter(|(_, b)| {
                let y = (b.y0 + b.y1) / 2.0;
                y > within.y0 && y < within.y1
            })
            .collect();
        edges.iter().any(|&e| {
            let figure = |gl: &Glyph| gl.text.chars().any(|c| c.is_ascii_digit());
            let fs = inked
                .iter()
                .map(|(gl, _)| gl.font_size as f64)
                .fold(0.0, f64::max)
                .max(1.0);
            // A quarter of the type's size clear of the edge, each side;
            // a closing bracket hung past a column's edge, as statements set
            // them, is the column's own and crosses nothing.
            let clear = fs * 0.25;
            let hung = |gl: &Glyph| matches!(gl.text.as_str(), ")" | "]");
            !inked
                .iter()
                .any(|(gl, b)| b.x0 < e && b.x1 > e && !hung(gl))
                && inked
                    .iter()
                    .any(|(gl, b)| figure(gl) && (b.x0 + b.x1) / 2.0 < e - clear)
                && inked
                    .iter()
                    .any(|(gl, b)| figure(gl) && (b.x0 + b.x1) / 2.0 > e + clear)
        })
    })
}

/// A grid with no vertical, ruled under its rows as a table is and not
/// lumped, with lines of the page's text standing to its left on half its
/// rows: a table set beside a column of the page's prose, in a column of its
/// own. All of it is the grid's geometry and the lines around it.
pub fn ruled_beside_prose(
    g: &Grid,
    rules: &[Rule],
    fills: &[crate::rule::Fill],
    lines: &[Line],
) -> bool {
    !has_vertical(rules, &g.bbox)
        && ruled_row_by_row(g, rules, fills, lines)
        && !lumped(g, lines, fills)
        && labels_outside(g, lines)
}

/// Its rows' labels stand outside it, to its left: the grid is a
/// statement's columns of figures, ruled by their underlines alone.
fn labels_outside(g: &Grid, lines: &[Line]) -> bool {
    let rows: Vec<&Line> = lines
        .iter()
        .filter(|l| l.base > g.bbox.y0 && l.base <= g.bbox.y1)
        .collect();
    let labelled = rows
        .iter()
        .filter(|l| {
            l.chunks
                .iter()
                .any(|c| c.x1 <= g.bbox.x0 + 1.0 && c.text.chars().any(char::is_alphabetic))
        })
        .count();
    labelled * 2 >= rows.len().max(1)
}

/// Some band of the grid holds two lines or more that each spread across
/// it: rows its ruling lumped together. A tall row's further lines (dates
/// under a description, tax lines indented under an item) sit in one place,
/// and values wrapped in every column under a labelled line (`1.47 lb (.67
/// kg)` over `±10%`), the first column left empty, carry that row on. So
/// does a line of the words its cells wrapped ([`wraps_under`]), label and
/// all (`Appearance of` over `solution`, beside `Ph. Eur.` over `curr. ed.`).
/// In a grid drawn in two columns, a line spreads across it with a run in
/// each: names stacked in a box, each with its date beside it, are rows.
///
/// Nor is a header shaded apart lumped ([`shaded_head`]) where its lines
/// hold words alone and the ruling gives each name a column: its columns'
/// names, wrapped over two lines or three (`CLIN/` over `SubCLIN`,
/// `Estimated` over `Cost`). Where the rules draw fewer columns than a line
/// of the header sets names side by side, the text reads the table better.
fn lumped(g: &Grid, lines: &[Line], fills: &[crate::rule::Fill]) -> bool {
    let first = (g.xs[0], g.xs.get(1).copied().unwrap_or(g.bbox.x1));
    let mid = |c: &Chunk| (c.x0 + c.x1) / 2.0;
    let head_lines: Vec<Vec<&Chunk>> = lines
        .iter()
        .filter(|l| g.ys.len() >= 3 && l.base > g.ys[0] && l.base <= g.ys[1])
        .map(|l| {
            l.chunks
                .iter()
                .filter(|c| mid(c) >= g.bbox.x0 && mid(c) <= g.bbox.x1)
                .collect()
        })
        .collect();
    let named = || {
        head_lines
            .iter()
            .flatten()
            .all(|c| !is_figure(&c.text) && c.text.chars().any(char::is_alphabetic))
    };
    // A column of the ruling for each name a line of the header sets.
    let columned = || {
        let column = |c: &Chunk| {
            g.xs.windows(2)
                .position(|w| mid(c) >= w[0] && mid(c) < w[1])
        };
        let mut held: Vec<usize> = head_lines
            .iter()
            .flatten()
            .filter_map(|c| column(c))
            .collect();
        held.sort_unstable();
        held.dedup();
        let most = head_lines.iter().map(|l| l.len()).max().unwrap_or(0);
        held.len() >= 2 && held.len() >= most
    };
    let head = g.ys.len() >= 3 && named() && columned() && shaded_head(g, fills);
    g.ys.windows(2).enumerate().any(|(k, w)| {
        if k == 0 && head {
            return false;
        }
        let mut labelled_above = false;
        let mut count = 0;
        let mut up: Option<&Line> = None;
        for l in lines.iter().filter(|l| l.base > w[0] && l.base <= w[1]) {
            if up.is_some_and(|u| wraps_under(u, l, &g.xs, g.bbox.x0, g.bbox.x1)) {
                up = Some(l);
                continue;
            }
            up = Some(l);
            let inside: Vec<f64> = l
                .chunks
                .iter()
                .map(|c| (c.x0 + c.x1) / 2.0)
                .filter(|&m| m >= g.bbox.x0 && m <= g.bbox.x1)
                .collect();
            let labelled = inside.iter().any(|&m| m >= first.0 && m < first.1);
            // A line of values carrying on under a labelled line: each value
            // wrapped under itself. Lines with no label under none (a
            // statement's header, years over units) are lines of their own.
            // A line spreads across the band with three runs, or with one in
            // each column of a grid drawn in two: a box of names, each with
            // its date beside it. Its ink inside the band: a field list ruled
            // a point over its rows' baselines sets each row's line just past
            // the rule above it.
            let spread = if g.xs.len() == 3 {
                let col = |m: f64| usize::from(m >= g.xs[1]);
                let middle = (l.y0 + l.y1) / 2.0;
                middle > w[0]
                    && middle < w[1]
                    && inside.len() >= 2
                    && inside.iter().any(|&m| col(m) == 0)
                    && inside.iter().any(|&m| col(m) == 1)
            } else {
                inside.len() >= 3
            };
            if spread && (labelled || !labelled_above) {
                count += 1;
            }
            labelled_above = labelled;
        }
        count >= 2
    })
}

/// Line `l` holds the words its row's cells wrapped off line `up`, over it:
/// each of its runs of text inside the table, `x0..x1`, starts where a run
/// of `up` starts, in the same one of the columns `xs` draws, and its first
/// word would not have fit after that run before the column's edge (the
/// cell's padding off it, as far as the run stands in from its left edge).
/// Rows set one a line, however they line up, leave room at their lines'
/// ends: `Item A` over `Item B`. Read only with two columns drawn or more.
fn wraps_under(up: &Line, l: &Line, xs: &[f64], x0: f64, x1: f64) -> bool {
    if xs.len() < 3 {
        return false;
    }
    let column = |c: &Chunk| {
        let m = (c.x0 + c.x1) / 2.0;
        xs.windows(2).position(|w| m >= w[0] && m < w[1])
    };
    let space = 0.25 * l.fs;
    let mut inside = l.chunks.iter().filter(|c| {
        let m = (c.x0 + c.x1) / 2.0;
        m >= x0 && m <= x1
    });
    let mut any = false;
    let all = inside.all(|c| {
        any = true;
        let Some(k) = column(c) else {
            return false;
        };
        let Some(a) = up
            .chunks
            .iter()
            .find(|a| column(a) == Some(k) && (a.x0 - c.x0).abs() <= 0.5 * l.fs)
        else {
            return false;
        };
        let pad = (a.x0 - xs[k]).max(0.0);
        let first = c.words.first().map_or(c.width(), Chunk::width);
        a.x1 + space + first > xs[k + 1] - pad
    });
    any && all
}

/// The grid's first band is its header, shaded apart: shading inside it
/// covers its width in a paint that shades none of the bands under it
/// across theirs. A table striped row by row, or a section's band, shades
/// its body as well.
fn shaded_head(g: &Grid, fills: &[crate::rule::Fill]) -> bool {
    const T: f64 = 2.0;
    let (x0, x1) = (g.bbox.x0, g.bbox.x1);
    // The paints shading a band across its width, each on its own.
    let across = |y0: f64, y1: f64| -> Vec<crate::rule::Paint> {
        let inside: Vec<&crate::rule::Fill> = fills
            .iter()
            .filter(|f| {
                !f.stroked
                    && f.bbox.y0 >= y0 - T
                    && f.bbox.y1 <= y1 + T
                    && f.bbox.x1 > x0
                    && f.bbox.x0 < x1
            })
            .collect();
        let mut paints: Vec<crate::rule::Paint> = Vec::new();
        for p in inside.iter().filter_map(|f| f.paint) {
            if !paints.contains(&p) {
                paints.push(p);
            }
        }
        paints.retain(|p| {
            let mut spans: Vec<(f64, f64)> = inside
                .iter()
                .filter(|f| f.paint == Some(*p))
                .map(|f| (f.bbox.x0.max(x0), f.bbox.x1.min(x1)))
                .collect();
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut covered, mut reach) = (0.0, x0);
            for (a, b) in spans {
                if b > reach {
                    covered += b - a.max(reach);
                    reach = b;
                }
            }
            covered >= 0.9 * (x1 - x0)
        });
        paints
    };
    let head = across(g.ys[0], g.ys[1]);
    !head.is_empty()
        && g.ys[1..]
            .windows(2)
            .all(|w| !across(w[0], w[1]).iter().any(|p| head.contains(p)))
}

/// A grid with a rule across it at every boundary between its bands: each
/// band is one row, however many lines it holds (a description, its service
/// dates, the tax lines indented under it). Three rules around a journal
/// table's header and body, or the short rules under a statement's figures,
/// are not that. The edge of a band shaded across the table is a line as
/// plain as a rule: a section's band drawn with no rule over or under it.
/// Not a table striped row by row: its stripes shade the rows its rules make.
///
/// Nor is a rule needed where the table's sides break ([`sides_break`]): a
/// word processor strokes a cell's borders with the cell, so a table boxed
/// round its outside alone, no rule between its rows, still breaks its
/// sides where each row ends (a specification's tests, each wrapped over
/// two lines or four, a rule only around each group of them).
fn ruled_row_by_row(g: &Grid, rules: &[Rule], fills: &[crate::rule::Fill], lines: &[Line]) -> bool {
    let width = g.bbox.x1 - g.bbox.x0;
    // Bands across the table, edge to edge: a section's band drawn a cell
    // at a time. Not stripes, which shade the rows the rules make, nor a
    // row of cells a group's cell beside it leaves short.
    let bands = crate::table::section_bands(fills, &g.xs, &g.ys);
    g.rows() >= 4
        && g.ys[1..g.ys.len() - 1].iter().all(|&y| {
            let spans: Vec<(f64, f64)> = rules
                .iter()
                .filter(|r| {
                    r.orientation == Orientation::Horizontal && (r.axis_pos() - y).abs() <= 3.0
                })
                .map(|r| (r.bbox.x0, r.bbox.x1))
                .chain(
                    bands
                        .iter()
                        .filter(|f| (f.bbox.y0 - y).abs() <= 3.0 || (f.bbox.y1 - y).abs() <= 3.0)
                        .map(|f| (f.bbox.x0, f.bbox.x1)),
                )
                .map(|(a, b)| (a.max(g.bbox.x0), b.min(g.bbox.x1)))
                .filter(|(a, b)| b > a)
                .collect();
            spans.iter().map(|(a, b)| b - a).sum::<f64>() >= 0.9 * width
                || sides_break(g, rules, lines, y)
        })
}

/// Shortest piece of a table's side, in points, read as a row's border: a
/// line of type's height or so. A dashed side's dashes are shorter.
const SIDE_PIECE: f64 = 6.0;

/// The grid's left or right side breaks at `y`: a piece of it, stroked
/// with its row, ends there and the next row's piece starts there, and
/// none runs on across. One side is enough: a cell spanning two rows (a
/// header's stub over its group's second line, a test's name beside each
/// of its limits) is stroked whole down its side of the table. The side
/// runs the table's height, its pieces end to end: a box drawn round the
/// header alone, or round its first rows, is no table's outline; nor is
/// one round its caption ([`outlines_a_table`]).
fn sides_break(g: &Grid, rules: &[Rule], lines: &[Line], y: f64) -> bool {
    const T: f64 = 3.0;
    outlines_a_table(g, lines)
        && [g.bbox.x0, g.bbox.x1].into_iter().any(|x| {
            let side: Vec<&Rule> = rules
                .iter()
                .filter(|r| {
                    r.orientation == Orientation::Vertical
                        && (r.axis_pos() - x).abs() <= T
                        && r.length() >= SIDE_PIECE
                })
                .collect();
            let height = g.bbox.y1 - g.bbox.y0;
            let drawn = crate::table::span_coverage(
                side.iter().map(|r| (r.bbox.y0, r.bbox.y1)),
                g.bbox.y0,
                g.bbox.y1,
            );
            drawn >= 0.9 * height
                && side.iter().any(|r| (r.bbox.y1 - y).abs() <= T)
                && side.iter().any(|r| (r.bbox.y0 - y).abs() <= T)
                && !side.iter().any(|r| r.bbox.y0 < y - T && r.bbox.y1 > y + T)
        })
}

/// The box the sides draw holds no caption of its own (`Table 2. …`): a
/// table's outline leaves its caption out, and a box drawn round the
/// caption, the table and its notes, a line at a time, frames the whole
/// display, its breaks the lines' and not the table's rows.
fn outlines_a_table(g: &Grid, lines: &[Line]) -> bool {
    !lines.iter().any(|l| {
        l.base > g.bbox.y0
            && l.base <= g.bbox.y1
            && l.chunks.first().is_some_and(|c| {
                let m = (c.x0 + c.x1) / 2.0;
                m > g.bbox.x0 && m < g.bbox.x1
            })
            && is_caption(
                &l.chunks
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            )
    })
}

/// What none of the boxes `taken` holds of each line: its chunks centred
/// outside them all, the lines left with none dropped.
pub fn without_chunks_in(lines: &[Line], taken: &[BBox]) -> Vec<Line> {
    lines
        .iter()
        .map(|l| Line {
            chunks: l
                .chunks
                .iter()
                .filter(|c| {
                    let (x, y) = ((c.x0 + c.x1) / 2.0, (c.y0 + c.y1) / 2.0);
                    !taken
                        .iter()
                        .any(|b| x >= b.x0 && x <= b.x1 && y >= b.y0 && y <= b.y1)
                })
                .cloned()
                .collect(),
            ..l.clone()
        })
        .filter(|l| !l.chunks.is_empty())
        .collect()
}

/// Runs of lines carrying figures in two places or more that no grid holds:
/// a statement's rows, ruled by nothing but underlines.
pub fn figure_runs(lines: &[Line], rules: &[Rule], taken: &[BBox]) -> Vec<BBox> {
    // What no grid holds of each line.
    let lines = without_chunks_in(lines, taken);
    let lines = &lines[..];
    let free = |_: &Line| true;
    let figured = |l: &Line| {
        let figs = l
            .chunks
            .iter()
            .filter(|c| is_figure(&c.text) && !is_year(&c.text))
            .count();
        figs >= 2
            || (figs == 1 && l.chunks.len() >= 2 && is_figure(&l.chunks[l.chunks.len() - 1].text))
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !(figured(&lines[i]) && free(&lines[i])) {
            i += 1;
            continue;
        }
        let mut j = i;
        let mut k = i + 1;
        // Up to two lines of labels between rows of figures, or more where
        // they are the row's own, ruled off with it (an item's codes and
        // notes under its name): a rule across the row's reach over it, one
        // under its last line and none between, and each chunk on those
        // lines under one of the row's cells ([`under_cells`]). Labels under
        // a statement's row name the rows after it, and no rule parts them
        // from those.
        let ruled_off = |j: usize, k: usize| {
            let row = &lines[j];
            let figs = row
                .chunks
                .iter()
                .filter(|c| is_figure(&c.text) && !is_year(&c.text))
                .count();
            let (r0, r1) = row
                .chunks
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), c| (a.min(c.x0), b.max(c.x1)));
            let edges = band_edges(rules, r0, r1);
            let between = |hi: f64, lo: f64| edges.iter().any(|&y| y >= hi - 1.0 && y <= lo + 1.0);
            let over = j == 0 || between(lines[j - 1].y1, row.y0);
            figs >= 2
                && over
                && !between(row.y1, lines[k - 1].y0)
                && between(lines[k - 1].y1, lines[k].y0)
                && lines[j + 1..k].iter().all(|l| under_cells(row, l))
        };
        // Or an item's name wrapped over more lines than that, a line's
        // leading apart ([`wrapped_chain`]), and the next row of figures.
        // Between rows of amounts ([`wraps_by`]).
        let chained = |j: usize, k: usize| {
            let held = |to: usize| -> Vec<&Line> { lines[j + 1..to].iter().collect() };
            wraps_by(&lines[j], &held(k + 1))
                || (wraps_by(&lines[j], &held(k)) && figures_in(&lines[k]) >= 2)
        };
        while k < lines.len() && (k <= j + 3 || ruled_off(j, k) || chained(j, k)) {
            let (above, next) = (&lines[k - 1], &lines[k]);
            let reach = |l: &Line| {
                l.chunks
                    .iter()
                    .fold((f64::MAX, f64::MIN), |(a, b), c| (a.min(c.x0), b.max(c.x1)))
            };
            let (a0, a1) = reach(above);
            let (n0, n1) = reach(next);
            // A section's label: one short chunk, no figures in it, set at the
            // label column of the row above.
            let label = next.chunks.len() == 1
                && !figured(next)
                && section_label(&next.chunks[0].text)
                && above
                    .chunks
                    .first()
                    .is_some_and(|c| (next.chunks[0].x0 - c.x0).abs() <= next.fs);
            if !row_gap(
                rules,
                a0.min(n0),
                a1.max(n1),
                above.y1,
                next.y0,
                next.fs,
                label,
            ) || !free(next)
            {
                break;
            }
            if figured(&lines[k]) {
                j = k;
            }
            k += 1;
        }
        if j > i {
            let figs: Vec<&Chunk> = lines[i..=j]
                .iter()
                .filter(|l| figured(l))
                .flat_map(|l| l.chunks.iter().filter(|c| is_figure(&c.text)))
                .collect();
            // A word for none (`na`, `n/a`, `nd`) in a column of labels
            // sets no edge of the run: `na` for a method not used, among the
            // methods' names, is the column's label, and an edge set there
            // leaves out the labels left of that column, which [`read`]
            // takes in for a run of figures alone. The column is the
            // labels' where the run's lines set more labels in it than such
            // words. In a column of its own kind (`N/A` down a column of
            // retention times), the word still sets the edge, as a dash or
            // a sign alone does: as often as it stands for none, that is an
            // equation's operator (`−`) or part of a figure's column.
            let word = |c: &Chunk| {
                !c.text.chars().any(|ch| ch.is_ascii_digit())
                    && c.text.chars().any(char::is_alphabetic)
            };
            let all = figs.iter().map(|c| c.x0).fold(f64::MAX, f64::min);
            let edge = figs
                .iter()
                .filter(|c| !word(c))
                .map(|c| c.x0)
                .fold(f64::MAX, f64::min);
            let words: Vec<&&Chunk> = figs.iter().filter(|c| word(c) && c.x0 < edge).collect();
            let (s0, s1) = words
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), c| (a.min(c.x0), b.max(c.x1)));
            let labels = lines[i..=j]
                .iter()
                .flat_map(|l| l.chunks.iter())
                .filter(|c| c.x0 < s1 && c.x1 > s0)
                .filter(|c| !is_figure(&c.text) && c.text.chars().any(char::is_alphabetic))
                .count();
            let x0 = if edge < f64::MAX && !words.is_empty() && labels > words.len() {
                edge
            } else {
                all
            };
            let x1 = figs.iter().map(|c| c.x1).fold(f64::MIN, f64::max);
            out.push(BBox {
                x0,
                y0: lines[i].y0,
                x1,
                y1: lines[j].y1,
            });
            i = j + 1;
        } else {
            i += 1;
        }
    }
    out
}

/// A cell's dot leaders, dropped: `Basic . . . . .` is `Basic`.
pub fn strip_leaders(s: &str) -> String {
    strip_leaders_of(s, 3)
}

/// [`strip_leaders`], where a run of `min` dots or more is a leader: a
/// table read by other means than its text's columns holds sentences too,
/// and an ellipsis closing one (`If you pay...`) is no leader.
pub fn strip_leaders_of(s: &str, min: usize) -> String {
    let t = s.trim_end();
    let mut end = t.len();
    let mut dots = 0;
    for (i, ch) in t.char_indices().rev() {
        match ch {
            '.' | '·' | '․' => dots += 1,
            '…' => dots += 3,
            ' ' => {}
            _ => break,
        }
        end = i;
    }
    if dots >= min && end > 0 {
        t[..end].trim_end().to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_band_runs_on_across_its_rule() {
        // Rows at 9 pt, a section's rule across the table at 340 with a
        // row's space each side: the band runs on under its label.
        let rule = |x0: f64, x1: f64, y: f64| Rule {
            bbox: BBox {
                x0,
                y0: y - 0.25,
                x1,
                y1: y + 0.25,
            },
            orientation: Orientation::Horizontal,
            page: 0,
        };
        let across = [rule(60.0, 540.0, 340.0)];
        // A row's gap runs on, ruled or not.
        assert!(row_gap(&[], 60.0, 540.0, 300.0, 318.0, 9.0, false));
        // Twice a row's gap with a rule across it, over a section's label.
        assert!(row_gap(&across, 60.0, 540.0, 328.0, 356.0, 9.0, true));
        // Not over a line that is no label: the table has ended.
        assert!(!row_gap(&across, 60.0, 540.0, 328.0, 356.0, 9.0, false));
        // Nor where the rule under it groups a few columns only.
        let group = [rule(300.0, 420.0, 340.0)];
        assert!(!row_gap(&group, 60.0, 540.0, 328.0, 356.0, 9.0, true));
        // Nor past twice a row's gap.
        assert!(!row_gap(&across, 60.0, 540.0, 300.0, 356.0, 9.0, true));
    }

    #[test]
    fn a_section_label_is_a_few_words_and_no_caption() {
        assert!(section_label("Adverse events"));
        assert!(section_label("Secondary outcomes"));
        assert!(!section_label("Table 5. Ratings by observer group"));
        assert!(!section_label(
            "Values are means and standard deviations of the ratings"
        ));
    }

    #[test]
    fn a_stub_head_is_set_as_a_title_and_prose_is_not() {
        assert!(set_as_title(
            "Sales Volumes per Day by Products from Ongoing Operations"
        ));
        assert!(set_as_title(
            "(Amounts in Millions Except Treasury Stock Shares in Thousands)"
        ));
        // Sentence case, a sentence's stops, a citation: prose.
        assert!(!set_as_title(
            "Then a novel feature selection technique is introduced and performed"
        ));
        assert!(!set_as_title(
            "LVEF measurement; as the predictive ability of LVEF was"
        ));
        assert!(!set_as_title(
            "health care expenditures [20]. In addition, we searched"
        ));
    }
    use crate::rule::Rule;

    #[test]
    fn a_heading_between_two_tables_joins_no_blocks() {
        // Two tables opening on the same line of column names, a heading set
        // larger between them: the document's next section, not a block's
        // title.
        let xs = [20.0, 180.0, 240.0];
        let mut gl = Vec::new();
        let mut y = 40.0;
        for (heading, rows) in [
            (
                None,
                [
                    ("Revenue recognised", "5,593", "4,682"),
                    ("Costs incurred", "(4,412)", "(3,724)"),
                ],
            ),
            (
                Some("23 OPERATING EXPENSES"),
                [
                    ("Depreciation", "(812)", "(628)"),
                    ("Staff costs", "(6,469)", "(5,258)"),
                ],
            ),
        ] {
            if let Some(h) = heading {
                // A heading's type, a third larger than the table's.
                gl.extend(set(h, xs[0], y).into_iter().map(|mut g| {
                    g.font_size = 13.5;
                    g.bbox = g.bbox.map(|b| BBox {
                        y0: b.y1 - 13.5,
                        ..b
                    });
                    g
                }));
                y += 18.0;
            }
            gl.extend(set("31/12/24", xs[1], y));
            gl.extend(set("31/12/23", xs[2], y));
            y += 18.0;
            for (label, a, b) in rows {
                gl.extend(set(label, xs[0], y));
                gl.extend(set(a, xs[1], y));
                gl.extend(set(b, xs[2], y));
                y += 18.0;
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 47.0,
            x1: 300.0,
            y1: y,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        // The heading titles no block: the second table's line of column
        // names restates none of the first's.
        for g in &grids {
            let lay = g.layout.as_deref().expect("read from its text");
            assert!(lay.restated_headers.is_empty(), "{lay:?}");
        }
    }

    /// An invoice's item over its column totals: the item's figures on its
    /// first line, then its `further` lines (stub, title, tax columns) a
    /// line's pitch apart, then the totals set a little further down.
    fn item_over_totals(further: &[[&str; 3]]) -> Vec<Glyph> {
        let xs = [20.0, 110.0, 300.0, 340.0, 400.0, 450.0, 500.0];
        let mut gl = Vec::new();
        for (k, t) in ["Product", "Title", "Qty", "Price", "Tax(%)", "Tax", "Total"]
            .iter()
            .enumerate()
        {
            gl.extend(set(t, xs[k], 40.0));
        }
        for (k, t) in [
            "Widget",
            "Steel bracket",
            "1",
            "278.61",
            "14.50%",
            "40.39",
            "319.00",
        ]
        .iter()
        .enumerate()
        {
            gl.extend(set(t, xs[k], 60.0));
        }
        let mut y = 72.0;
        for [stub, title, tax] in further {
            for (t, x) in [(stub, xs[0]), (title, xs[1]), (tax, xs[4])] {
                if !t.is_empty() {
                    gl.extend(set(t, x, y));
                }
            }
            y += 12.0;
        }
        for (t, x) in [
            ("Total", 250.0),
            ("1", xs[2]),
            ("278.61", xs[3]),
            ("40.39", xs[5]),
            ("319.00", xs[6]),
        ] {
            gl.extend(set(t, x, y + 14.0));
        }
        gl
    }

    const ITEM_LINES: [[&str; 3]; 3] = [
        ["SKU:", "zinc plated", "CST"],
        ["AB12CD34", "Price includes a discount", ""],
        ["ID: 7741", "", ""],
    ];

    fn across(x0: f64, x1: f64, y: f64) -> Rule {
        Rule {
            bbox: BBox {
                x0,
                y0: y - 0.25,
                x1,
                y1: y + 0.25,
            },
            orientation: Orientation::Horizontal,
            page: 0,
        }
    }

    /// Two groups of a recovery table, each ruled off: the level set down
    /// the group's middle row, the criterion and verdict for the first four
    /// rows set centred on them, between `Prep 2` and `Prep 3`, and the
    /// `%RSD` row's own. `floating` sets those a row's place apart instead.
    fn recovery(floating: bool) -> (Vec<Glyph>, Vec<Rule>, BBox) {
        let xs = [20.0, 70.0, 140.0, 200.0, 260.0, 330.0];
        let mut gl = Vec::new();
        for (t, x) in [("Oxy.", 2), ("Octo.", 3), ("Criteria", 4), ("Result", 5)] {
            gl.extend(set(t, xs[x], 40.0));
        }
        let mut rules = vec![across(10.0, 400.0, 48.0)];
        let mut y = 60.0;
        for level in ["80%", "100%"] {
            let top = y;
            for (i, (label, a, b)) in [
                ("Prep 1", "100.4", "100.8"),
                ("Prep 2", "99.7", "99.2"),
                ("Prep 3", "100.1", "100.1"),
                ("Average", "100.1", "100.1"),
            ]
            .iter()
            .enumerate()
            {
                if i == 2 {
                    gl.extend(set(level, xs[0], y));
                }
                gl.extend(set(label, xs[1], y));
                gl.extend(set(a, xs[2], y));
                gl.extend(set(b, xs[3], y));
                y += 14.0;
                if i == 1 && !floating {
                    gl.extend(set("95 - 105%", xs[4], y));
                    gl.extend(set("Pass", xs[5], y));
                    y += 14.0;
                }
            }
            if floating {
                gl.extend(set("95 - 105%", xs[4], top + 21.0));
                gl.extend(set("Pass", xs[5], top + 21.0));
            }
            for (t, x) in [
                ("%RSD", 1),
                ("0.33", 2),
                ("0.78", 3),
                ("<= 3.0%", 4),
                ("Pass", 5),
            ] {
                gl.extend(set(t, xs[x], y));
            }
            rules.push(across(10.0, 400.0, y + 5.0));
            y += 14.0;
        }
        let region = BBox {
            x0: 10.0,
            y0: 30.0,
            x1: 400.0,
            y1: y,
        };
        (gl, rules, region)
    }

    #[test]
    fn cells_centred_across_rows_span_them() {
        let (gl, rules, region) = recovery(true);
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let g = &grids[0];
        let lay = g.layout.as_deref().expect("read from its text");
        let cols = g.cols();
        let texts = lay.texts(&gl, cols);
        assert_eq!(cols, 6, "{texts:?}");
        let rows: Vec<&[String]> = texts.chunks(cols).collect();
        // Five rows a group, the criterion's line no row of its own.
        assert_eq!(rows.len(), lay.header_rows + 10, "{rows:?}");
        let prep1 = rows.iter().position(|r| r[1] == "Prep 1").expect("Prep 1");
        // Each read into the first row of the rows it spans.
        assert_eq!(rows[prep1][0], "80%", "{rows:?}");
        assert_eq!(rows[prep1][4], "95 - 105%", "{rows:?}");
        assert_eq!(rows[prep1][5], "Pass", "{rows:?}");
        assert!(rows[prep1 + 2][0].is_empty(), "{rows:?}");
        // The level spans its group, the criterion `Prep 1` to `Average`.
        assert!(
            lay.downs.contains(&(prep1, 0, prep1 + 5)),
            "{:?}",
            lay.downs
        );
        assert!(
            lay.downs.contains(&(prep1, 4, prep1 + 4)),
            "{:?}",
            lay.downs
        );
        assert!(
            lay.downs.contains(&(prep1, 5, prep1 + 4)),
            "{:?}",
            lay.downs
        );
        // The %RSD row keeps its own.
        assert_eq!(rows[prep1 + 4][4], "<= 3.0%", "{rows:?}");
    }

    #[test]
    fn a_row_a_pitch_apart_spans_nothing() {
        // The same values set on a row's place of their own: a row.
        let (gl, rules, region) = recovery(false);
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let g = &grids[0];
        let lay = g.layout.as_deref().expect("read from its text");
        let texts = lay.texts(&gl, g.cols());
        let rows: Vec<&[String]> = texts.chunks(g.cols()).collect();
        let own = rows
            .iter()
            .position(|r| r[4] == "95 - 105%")
            .expect("its row");
        assert!(rows[own][1].is_empty(), "{rows:?}");
        assert!(
            !lay.downs.iter().any(|&(_, k, _)| k == 4),
            "{:?}",
            lay.downs
        );
    }

    /// Three rows ruled off, 30 points each from 100, their cells centred: a
    /// label and a value on a line, and in the last two columns the lines
    /// `wrapped`, half a line above and below. The rules, and the lines read
    /// with them.
    fn ruled_rows_of(wrapped: [[&str; 2]; 2], rules: &[Rule]) -> Vec<Vec<String>> {
        let mut gl = Vec::new();
        for r in 0..3 {
            let mid = 118.0 + 30.0 * r as f64;
            gl.extend(set(["K1", "K2", "K3"][r], 20.0, mid));
            gl.extend(set("7.31", 80.0, mid));
            gl.extend(set("0.99", 130.0, mid));
            for (c, [up, down]) in wrapped.iter().enumerate() {
                let x = 180.0 + 80.0 * c as f64;
                gl.extend(set(up, x, mid - 5.0));
                gl.extend(set(down, x, mid + 5.0));
            }
        }
        rows_between_rules(&gl, lines(&gl), rules)
            .iter()
            .map(|l| l.chunks.iter().map(|c| c.text.clone()).collect())
            .collect()
    }

    fn rules_under_rows() -> Vec<Rule> {
        (0..4)
            .map(|k| across(10.0, 340.0, 100.0 + 30.0 * k as f64))
            .collect()
    }

    #[test]
    fn a_row_ruled_off_is_one_line_where_its_cells_are_centred() {
        let rows = ruled_rows_of(
            [["61.20 -", "88.45"], ["wrapped", "words"]],
            &rules_under_rows(),
        );
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(
            rows[1],
            ["K2", "7.31", "0.99", "61.20 - 88.45", "wrapped words"]
        );
    }

    #[test]
    fn values_one_over_another_between_rules_stay_apart() {
        // Two rows' values beside a label for both, figures or citations.
        for stacked in [["61.20", "88.45"], ["[12]", "[14,15]"]] {
            let rows = ruled_rows_of([stacked, ["wrapped", "words"]], &rules_under_rows());
            assert_eq!(rows.len(), 9, "{rows:?}");
        }
    }

    #[test]
    fn only_a_stack_of_whole_rules_makes_rows() {
        let wrapped = [["61.20 -", "88.45"], ["wrapped", "words"]];
        // Too few rules; a vertical among them; each band crossed by a rule
        // part of the way.
        assert_eq!(ruled_rows_of(wrapped, &rules_under_rows()[..3]).len(), 9);
        let mut upright = rules_under_rows();
        upright.push(Rule {
            bbox: BBox {
                x0: 160.0,
                y0: 100.0,
                x1: 160.6,
                y1: 190.0,
            },
            orientation: Orientation::Vertical,
            page: 0,
        });
        assert_eq!(ruled_rows_of(wrapped, &upright).len(), 9);
        let mut crossed = rules_under_rows();
        crossed.extend((0..3).map(|k| across(170.0, 340.0, 113.0 + 30.0 * k as f64)));
        assert_eq!(ruled_rows_of(wrapped, &crossed).len(), 9);
    }

    /// Two doses, two runs each (`A | B`), and under the rounds four rows
    /// that give one value for a dose, centred on its pair.
    fn paired_runs(labels: [&str; 4]) -> Vec<Grid> {
        let mut gl = Vec::new();
        let mut row = |y: f64, cells: &[(&str, f64)]| {
            for (t, x) in cells {
                gl.extend(set(t, *x, y));
            }
        };
        let [a, b, c, d] = labels;
        row(
            40.0,
            &[
                ("Round", 20.0),
                (a, 130.0),
                (b, 180.0),
                (c, 260.0),
                (d, 310.0),
            ],
        );
        for (i, r) in ["1", "2", "3"].iter().enumerate() {
            let y = 56.0 + 16.0 * i as f64;
            row(
                y,
                &[
                    (r, 20.0),
                    ("0.61", 124.0),
                    ("0.58", 174.0),
                    ("1.13", 254.0),
                    ("1.09", 304.0),
                ],
            );
        }
        for (i, l) in ["Mean", "Median", "Slope", "Bias"].iter().enumerate() {
            let y = 104.0 + 16.0 * i as f64;
            row(y, &[(l, 20.0), ("0.595", 146.0), ("1.110", 276.0)]);
        }
        row(
            168.0,
            &[
                ("Range", 20.0),
                ("(0.57,", 126.0),
                ("0.62)", 164.0),
                ("(1.08,", 256.0),
                ("1.14)", 294.0),
            ],
        );
        let region = BBox {
            x0: 10.0,
            y0: 30.0,
            x1: 340.0,
            y1: 175.0,
        };
        read(&lines(&gl), &[], region, 0)
    }

    #[test]
    fn columns_in_pairs_stay_apart_over_values_centred_on_each_pair() {
        let grids = paired_runs(["A", "B", "A", "B"]);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let g = &grids[0];
        assert_eq!(g.cols(), 5, "{:?}", g.xs);
        let lay = g.layout.as_deref().expect("read from its text");
        // Each round's figures, a cell of its own each; a summary row's two
        // values over a pair each, the interval's two ends one value.
        for r in 1..4 {
            assert!(lay.spans.iter().all(|s| s.0 != r), "{:?}", lay.spans);
            assert!((0..5).all(|c| !lay.cells[r * 5 + c].is_empty()));
        }
        for r in 4..g.rows() {
            assert!(lay.spans.contains(&(r, 1, 3)), "{r} {:?}", lay.spans);
            assert!(lay.spans.contains(&(r, 3, 5)), "{r} {:?}", lay.spans);
            assert!(lay.cells[r * 5 + 2].is_empty() && lay.cells[r * 5 + 4].is_empty());
        }
    }

    #[test]
    fn a_column_the_header_names_once_is_not_parted() {
        // The same rows under one label a dose: a value and its error.
        let grids = paired_runs(["A", "", "B", ""]);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].cols(), 3, "{:?}", grids[0].xs);
    }

    #[test]
    fn a_value_and_its_uncertainty_are_one_column() {
        // Under a label drawn in two parts (`H···A`), a second figure in
        // brackets is the first one's; without brackets, it is a column's.
        let cols = vec![(20.0, 30.0), (110.0, 130.0), (180.0, 228.0)];
        let parted = |second: &str| {
            let mut gl = Vec::new();
            for (t, x) in [("Bond", 20.0), ("D-H", 110.0), ("H", 188.0), ("A", 216.0)] {
                gl.extend(set(t, x, 40.0));
            }
            for (i, l) in ["C1", "C2", "N1", "N2", "O1"].iter().enumerate() {
                let y = 56.0 + 16.0 * i as f64;
                gl.extend(set(l, 20.0, y));
                gl.extend(set("0.93", 110.0, y));
                // Two rows of one figure, centred on the two.
                if i < 3 {
                    gl.extend(set("2.37", 180.0, y));
                    gl.extend(set(second, 211.0, y));
                } else {
                    gl.extend(set("2.37", 194.0, y));
                }
            }
            let ls = lines(&gl);
            let ls: Vec<&Line> = ls.iter().collect();
            part_pairs(cols.clone(), &ls[..1], &ls[1..])
        };
        assert_eq!(parted("(3)"), (cols.clone(), Vec::new()));
        assert_eq!(parted("1.4").1, [2]);
    }

    #[test]
    fn a_value_centred_across_a_gutter_spans_both_columns() {
        // A limit given once for two isomers' columns, set in the gutter
        // between them and centred on the two; off centre, it is no span.
        let table = |x: f64| {
            let mut gl = Vec::new();
            for (t, x) in [
                ("Oxy.", 90.0),
                ("Octo.", 140.0),
                ("Homo.A", 200.0),
                ("Homo.B", 280.0),
            ] {
                gl.extend(set(t, x, 40.0));
            }
            for (t, x) in [("LOQ (%)", 20.0), ("0.3", 95.0), ("0.8", 145.0), ("1.5", x)] {
                gl.extend(set(t, x, 58.0));
            }
            for (i, (label, a, o, b, c)) in [
                ("Inj. #1", "192.6", "1637.5", "304.3", "2035.4"),
                ("Inj. #2", "186.6", "1430.2", "291.8", "1951.4"),
                ("Inj. #3", "188.3", "1517.3", "238.0", "1594.9"),
            ]
            .iter()
            .enumerate()
            {
                let y = 74.0 + 16.0 * i as f64;
                for (t, x) in [
                    (*label, 20.0),
                    (*a, 90.0),
                    (*o, 140.0),
                    (*b, 200.0),
                    (*c, 280.0),
                ] {
                    gl.extend(set(t, x, y));
                }
            }
            let region = BBox {
                x0: 10.0,
                y0: 30.0,
                x1: 340.0,
                y1: 120.0,
            };
            let grids = read(&lines(&gl), &[], region, 0);
            assert_eq!(grids.len(), 1, "{grids:?}");
            let g = &grids[0];
            let lay = g.layout.as_deref().expect("read from its text").clone();
            let texts = lay.texts(&gl, g.cols());
            (lay, texts, g.cols())
        };
        // Homo.A's figures run 200-227, Homo.B's 280-313: the gutter's
        // middle, and the pair's, near 256.
        let (lay, texts, cols) = table(248.0);
        let row = texts.iter().position(|t| t == "LOQ (%)").expect("its row") / cols;
        assert!(
            lay.spans.contains(&(row, 3, 5)),
            "{:?} {texts:?}",
            lay.spans
        );
        assert!(lay.spread.contains(&(row, 3)), "{:?}", lay.spread);
        assert_eq!(texts[row * cols + 3], "1.5", "{texts:?}");
        // Set beside Homo.A's figures, it is Homo.A's.
        let (lay, _, _) = table(232.0);
        assert!(lay.spread.is_empty(), "{:?}", lay.spread);
    }

    #[test]
    fn a_label_wrapped_round_its_values_is_one_row() {
        // The first row's label on two lines, its figures set level between
        // them: one row, not a section over a row.
        let mut gl = Vec::new();
        for (t, x) in [("Oxy.", 160.0), ("Octo.", 220.0), ("Avo.", 280.0)] {
            gl.extend(set(t, x, 40.0));
        }
        gl.extend(set("Conc. Range", 20.0, 56.0));
        for (t, x) in [
            ("0.3 - 7.5", 160.0),
            ("0.8 - 20", 220.0),
            ("0.3 - 7.5", 280.0),
        ] {
            gl.extend(set(t, x, 61.0));
        }
        gl.extend(set("in Sample (%)", 20.0, 67.0));
        for (i, (label, a, b, c)) in [
            ("Slope", "55.4", "45.6", "31.0"),
            ("y-intercept", "33.8", "36.8", "-15.1"),
            ("R2", "0.999", "0.999", "0.999"),
        ]
        .iter()
        .enumerate()
        {
            let y = 84.0 + 18.0 * i as f64;
            for (t, x) in [(*label, 20.0), (*a, 160.0), (*b, 220.0), (*c, 280.0)] {
                gl.extend(set(t, x, y));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 30.0,
            x1: 340.0,
            y1: 130.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let g = &grids[0];
        let lay = g.layout.as_deref().expect("read from its text");
        let texts = lay.texts(&gl, g.cols());
        let rows: Vec<&[String]> = texts.chunks(g.cols()).collect();
        assert!(lay.sub_headers.is_empty(), "{rows:?}");
        let first = rows
            .iter()
            .find(|r| r[1] == "0.3 - 7.5")
            .expect("the range's row");
        assert_eq!(first[0], "Conc. Range in Sample (%)", "{rows:?}");
    }

    #[test]
    fn a_paragraph_beside_figures_is_no_label_wrapped_round_them() {
        // Prose set beside a chart's figures, its lines a leading apart, a
        // line of figures level between two of them: no row's label.
        let mut gl = Vec::new();
        for (t, x) in [("Rate", 200.0), ("Share", 260.0)] {
            gl.extend(set(t, x, 40.0));
        }
        for (t, x) in [("2019", 20.0), ("0.9", 200.0), ("92.0", 260.0)] {
            gl.extend(set(t, x, 52.0));
        }
        let prose = [
            "The largest fall was in the",
            "adjusted rate of attendance",
            "of children aged six to ten",
            "years, which went down from",
            "95.6 percent to 90.8 percent",
        ];
        for (i, t) in prose.iter().enumerate() {
            gl.extend(set(t, 20.0, 66.0 + 12.0 * i as f64));
        }
        // Level between the second and third lines.
        for (t, x) in [("0.7", 200.0), ("91.9", 260.0)] {
            gl.extend(set(t, x, 84.0));
        }
        for (i, (a, b)) in [("0.5", "90.8"), ("1.0", "87.4"), ("0.6", "89.5")]
            .iter()
            .enumerate()
        {
            let y = 132.0 + 14.0 * i as f64;
            gl.extend(set("2023", 20.0, y));
            gl.extend(set(a, 200.0, y));
            gl.extend(set(b, 260.0, y));
        }
        let region = BBox {
            x0: 10.0,
            y0: 30.0,
            x1: 320.0,
            y1: 180.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty());
        for g in grids {
            let lay = g.layout.as_deref().expect("read from its text");
            let texts = lay.texts(&gl, g.cols());
            assert!(
                !texts
                    .iter()
                    .any(|t| t.contains("attendance") && t.contains("aged")),
                "{texts:?}"
            );
        }
    }

    #[test]
    fn a_block_of_totals_is_labelled_over_the_items_figures() {
        let at = |rows: &[&[(&str, f64)]]| -> Vec<Line> {
            let mut gl = Vec::new();
            for (k, row) in rows.iter().enumerate() {
                for (t, x) in row.iter() {
                    gl.extend(set(t, *x, 60.0 + 20.0 * k as f64));
                }
            }
            lines(&gl)
        };
        let none_left = |_: &Line| false;
        // Items labelled at the margin with a quantity, a price and an
        // amount, then two totals labelled under the price.
        let invoice = at(&[
            &[
                ("Proof", 20.0),
                ("1", 300.0),
                ("0.75", 380.0),
                ("0.75", 470.0),
            ],
            &[
                ("Paper", 20.0),
                ("0", 300.0),
                ("3.50", 380.0),
                ("0.00", 470.0),
            ],
            &[("Net :", 380.0), ("46.68", 470.0)],
            &[("VAT :", 380.0), ("9.34", 470.0)],
        ]);
        let band: Vec<&Line> = invoice.iter().collect();
        assert_eq!(totals_block(&band, none_left), 2);
        // A second table's rows running on beside the first's end, their
        // labels over its labels: no totals.
        let beside = at(&[
            &[("12", 200.0), ("Trucks", 317.0), ("45.8", 474.0)],
            &[("16", 200.0), ("Buses", 317.0), ("22.3", 474.0)],
            &[("Penta", 317.0), ("3.42", 474.0)],
            &[("Group", 317.0), ("65.7", 474.0)],
        ]);
        let band: Vec<&Line> = beside.iter().collect();
        assert_eq!(totals_block(&band, none_left), band.len());
        // Lines labelled at the band's left are rows, not its totals.
        let band: Vec<&Line> = invoice.iter().collect();
        assert_eq!(totals_block(&band, |_: &Line| true), band.len());
    }

    #[test]
    fn totals_labelled_among_the_figures_leave_the_items_their_labels() {
        // Items labelled at the margin, their figures far right, then as
        // many totals labelled within the figures' columns.
        let mut gl = Vec::new();
        for (t, x) in [
            ("Item", 20.0),
            ("Qty", 300.0),
            ("Price", 380.0),
            ("Amount", 470.0),
        ] {
            gl.extend(set(t, x, 40.0));
        }
        let items = [
            ("Listing for the week", "1", "45.93", "45.93"),
            ("Proof copy by mail", "1", "0.75", "0.75"),
            ("Paper proof by mail", "0", "3.50", "0.00"),
        ];
        let mut y = 60.0;
        for (label, qty, price, amount) in items {
            gl.extend(set(label, 20.0, y));
            gl.extend(set(qty, 300.0, y));
            gl.extend(set(price, 380.0, y));
            gl.extend(set(amount, 470.0, y));
            y += 20.0;
        }
        for (label, amount) in [
            ("Net :", "46.68"),
            ("VAT 20% :", "9.34"),
            ("Total :", "56.02"),
        ] {
            gl.extend(set(label, 380.0, y));
            gl.extend(set(amount, 470.0, y));
            y += 20.0;
        }
        let region = BBox {
            x0: 300.0,
            y0: 52.0,
            x1: 500.0,
            y1: y,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        let g = grids.first().expect("a table");
        assert!(
            g.bbox.x0 <= 20.0,
            "the labels are its first column: {:?}",
            g.bbox
        );
        let texts = g.layout.as_deref().unwrap().texts(&gl, g.cols());
        assert!(texts.iter().any(|t| t == "Proof copy by mail"), "{texts:?}");
        // The totals keep their labels where they are set, under the price.
        assert!(texts.iter().any(|t| t == "VAT 20% :"), "{texts:?}");
    }

    #[test]
    fn an_items_further_lines_keep_its_figures_run() {
        // Three lines under the item, more than a run's label lines, each
        // starting where one of the item's cells does or within one, ruled
        // off with the item: a rule over it and one under its last line.
        let gl = item_over_totals(&ITEM_LINES);
        let ruled = [across(15.0, 560.0, 46.0), across(15.0, 560.0, 104.0)];
        let runs = figure_runs(&lines(&gl), &ruled, &[]);
        assert!(
            runs.iter().any(|r| r.y0 <= 52.0 && r.y1 >= 110.0),
            "{runs:?}"
        );
        // With no rule under them they are labels, as a statement sets them
        // over the rows they name, and three are more than a run takes.
        let runs = figure_runs(&lines(&gl), &ruled[..1], &[]);
        assert!(
            !runs.iter().any(|r| r.y0 <= 52.0 && r.y1 >= 110.0),
            "{runs:?}"
        );
        // Lines of prose across the figures' columns end the run.
        let prose = "The goods are delivered free to the address given above";
        let gl = item_over_totals(&[[prose, "", ""]; 3]);
        let runs = figure_runs(&lines(&gl), &ruled, &[]);
        assert!(
            !runs.iter().any(|r| r.y0 <= 52.0 && r.y1 >= 110.0),
            "{runs:?}"
        );
    }

    #[test]
    fn a_row_ruled_off_on_its_own_keeps_its_further_lines() {
        let gl = item_over_totals(&ITEM_LINES);
        // Rules over and under the header, the item's rule drawn a cell at a
        // time past the stub, and the totals' rule.
        let mut rules = vec![across(15.0, 560.0, 28.0), across(15.0, 560.0, 46.0)];
        for w in [105.0, 295.0, 335.0, 395.0, 445.0, 495.0, 560.0].windows(2) {
            rules.push(across(w[0], w[1], 104.0));
        }
        rules.push(across(15.0, 560.0, 126.0));
        let region = BBox {
            x0: 10.0,
            y0: 52.0,
            x1: 570.0,
            y1: 122.0,
        };
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let texts = grids[0].cell_texts(&gl);
        assert!(
            texts.iter().any(|t| t == "Widget SKU: AB12CD34 ID: 7741"),
            "{texts:?}"
        );
        assert!(texts.iter().any(|t| t == "14.50% CST"), "{texts:?}");
        // The header, the item and its totals.
        assert_eq!(grids[0].rows(), 3, "{texts:?}");
    }

    #[test]
    fn a_band_holding_two_rows_of_figures_keeps_them_apart() {
        // A journal table's body between its header rule and its foot: the
        // label between two rows is not the first row's.
        let xs = [20.0, 180.0, 240.0];
        let mut gl = Vec::new();
        for (y, row) in [
            (60.0, ["Alpha", "1.2", "3.4"]),
            (72.0, ["Treated", "", ""]),
            (84.0, ["Beta", "5.6", "7.8"]),
            (96.0, ["Gamma", "2.1", "0.9"]),
        ] {
            for (k, t) in row.iter().enumerate() {
                if !t.is_empty() {
                    gl.extend(set(t, xs[k], y));
                }
            }
        }
        let rules = [
            across(15.0, 290.0, 28.0),
            across(15.0, 290.0, 46.0),
            across(15.0, 290.0, 102.0),
        ];
        let ls = lines(&gl);
        let body: Vec<&Line> = ls.iter().collect();
        let cols = columns(&body, 10.0, 300.0);
        let on = ruled_rows(&cols, &band_edges(&rules, 10.0, 300.0), &body);
        assert!(on.iter().all(|&b| !b), "{on:?}");
        // Ruled in groups, the label under a row in its band names the rows
        // after it: a rule under `Alpha` and its label, none between `Beta`
        // and `Gamma`.
        let rules = [
            across(15.0, 290.0, 28.0),
            across(15.0, 290.0, 46.0),
            across(15.0, 290.0, 75.0),
            across(15.0, 290.0, 102.0),
        ];
        let on = ruled_rows(&cols, &band_edges(&rules, 10.0, 300.0), &body);
        assert!(on.iter().all(|&b| !b), "{on:?}");
        // Ruled under every row, the line under `Alpha` in its band is its
        // own.
        let rules = [
            across(15.0, 290.0, 28.0),
            across(15.0, 290.0, 46.0),
            across(15.0, 290.0, 75.0),
            across(15.0, 290.0, 87.0),
            across(15.0, 290.0, 102.0),
        ];
        let on = ruled_rows(&cols, &band_edges(&rules, 10.0, 300.0), &body);
        assert_eq!(on, vec![false, true, false, false]);
    }

    #[test]
    fn a_rows_cells_wrapped_together_onto_a_tight_line_stay_its_own() {
        // A row's stub and period each wrapped onto a second line, set
        // tighter under the row than the next row is under it: the row's
        // own cells, not a row.
        let xs = [20.0, 150.0, 260.0, 400.0, 460.0];
        let mut gl = Vec::new();
        let mut row = |cells: [&str; 5], y: f64| {
            for (k, t) in cells.iter().enumerate() {
                if !t.is_empty() {
                    gl.extend(set(t, xs[k], y));
                }
            }
        };
        row(
            ["Wages Act", "High Court", "F.Y. 2002-03", "2.73", "2.59"],
            40.0,
        );
        row(
            [
                "Employee Fund",
                "High Court",
                "F.Y. 2006-07 to",
                "0.46",
                "0.46",
            ],
            60.0,
        );
        row(["Act", "", "F.Y. 2017-18", "", ""], 71.0);
        row(["", "Commission", "F.Y. 2017-18", "1.18", "0.47"], 91.0);
        row(
            ["Cess Act", "Tribunal", "F.Y. 2012-13", "0.68", "0.12"],
            111.0,
        );
        let region = BBox {
            x0: 10.0,
            y0: 30.0,
            x1: 520.0,
            y1: 115.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty(), "{grids:?}");
        let texts = grids[0].cell_texts(&gl);
        assert!(texts.iter().any(|t| t == "Employee Fund Act"), "{texts:?}");
        assert!(
            texts.iter().any(|t| t == "F.Y. 2006-07 to F.Y. 2017-18"),
            "{texts:?}"
        );
    }

    #[test]
    fn blocks_restating_their_column_names_read_as_one_table() {
        // Three blocks, each under its own title and opening on the same line
        // of column names, then three rows, set as far apart as rows are.
        let xs = [20.0, 120.0, 180.0, 240.0];
        let mut gl = Vec::new();
        let mut y = 40.0;
        for (title, rows) in [
            (
                "Bolivia 1994",
                [
                    ("Urban", "4.3", "10.7", "1.2"),
                    ("Rural", "7.1", "18.5", "-0.9"),
                    ("Ratio", "1.7", "1.7", ""),
                ],
            ),
            (
                "Colombia 1990",
                [
                    ("Urban", "3.0", "8.5", "1.0"),
                    ("Rural", "5.8", "14.3", "1.3"),
                    ("Ratio", "1.9", "1.7", ""),
                ],
            ),
            (
                "Haiti 1994",
                [
                    ("Urban", "4.9", "10.2", "-1.0"),
                    ("Rural", "4.4", "10.6", "-0.5"),
                    ("Ratio", "0.9", "1.0", ""),
                ],
            ),
        ] {
            gl.extend(set(title, xs[1], y));
            gl.extend(set("Change", xs[3], y));
            y += 18.0;
            for (k, name) in ["<16", "16/17", "<20"].iter().enumerate() {
                gl.extend(set(name, xs[k + 1], y));
            }
            y += 18.0;
            for row in rows {
                for (k, t) in [row.0, row.1, row.2, row.3].iter().enumerate() {
                    gl.extend(set(t, xs[k], y));
                }
                y += 18.0;
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 47.0,
            x1: 300.0,
            y1: y,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        // No header: each block's title is a section and each block's line of
        // column names restates the columns for its own rows.
        let lay = grids[0].layout.as_deref().expect("read from its text");
        assert_eq!(lay.header_rows, 0, "{lay:?}");
        assert_eq!(lay.sub_headers, [0, 5, 10], "{lay:?}");
        assert_eq!(lay.restated_headers, [1, 6, 11], "{lay:?}");
        let texts = grids[0].cell_texts(&gl);
        assert_eq!(
            texts.iter().filter(|t| *t == "16/17").count(),
            3,
            "{texts:?}"
        );
        // The second block's title, in its section's row.
        let title: String = texts[5 * 4..6 * 4].join(" ");
        assert!(
            title.contains("Colombia") && title.contains("Change"),
            "{texts:?}"
        );
        assert_eq!(
            texts.iter().filter(|t| *t == "Urban").count(),
            3,
            "{texts:?}"
        );
    }

    #[test]
    fn a_data_row_repeated_under_each_section_restates_nothing() {
        // `Number of patients` with its counts opens each section again: a
        // row of data, named in the stub, not a line of column names.
        let xs = [20.0, 160.0, 240.0];
        let mut gl = Vec::new();
        gl.extend(set("Characteristics", xs[0], 40.0));
        gl.extend(set("Dose 23", xs[1], 40.0));
        gl.extend(set("Dose 10", xs[2], 40.0));
        let mut y = 58.0;
        for (section, label, a, b) in [
            ("Age", "Mean", "73.8", "73.9"),
            ("Gender", "Males", "335", "175"),
            ("Score", "Mean", "13.1", "13.2"),
        ] {
            gl.extend(set(section, xs[0], y));
            y += 18.0;
            for (t, u, v) in [("Number of patients", "909", "462"), (label, a, b)] {
                gl.extend(set(t, xs[0], y));
                gl.extend(set(u, xs[1], y));
                gl.extend(set(v, xs[2], y));
                y += 18.0;
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 47.0,
            x1: 300.0,
            y1: y,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty(), "{grids:?}");
        for g in &grids {
            let lay = g.layout.as_deref().expect("read from its text");
            assert!(lay.restated_headers.is_empty(), "{lay:?}");
        }
    }

    #[test]
    fn group_labels_centred_over_their_columns_span_them() {
        // Two groups of three columns past the stub, each named by a label
        // centred over the middle of its three, with no rule under it.
        let mut gl = Vec::new();
        let xs = [20.0, 120.0, 170.0, 220.0, 290.0, 340.0, 390.0];
        gl.extend(set("Sex", 170.0, 40.0));
        gl.extend(set("Sex + Smoking", 340.0 - 5.5 * 4.5, 40.0));
        for (k, t) in ["Chr", "Marker", "Pos", "P", "Marker", "Pos", "P"]
            .iter()
            .enumerate()
        {
            gl.extend(set(t, xs[k], 54.0));
        }
        for i in 0..4 {
            let y = 68.0 + 12.0 * i as f64;
            gl.extend(set(&format!("{}", 2 + i), xs[0], y));
            for (k, &x) in xs.iter().enumerate().skip(1) {
                let v = if k % 3 == 1 {
                    format!("D{}S{}", i, k)
                } else {
                    format!("{}.{}", k, i)
                };
                gl.extend(set(&v, x, y));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 60.0,
            x1: 430.0,
            y1: 110.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let spans = &grids[0].layout.as_ref().unwrap().spans;
        assert!(spans.contains(&(0, 1, 4)), "{spans:?}");
        assert!(spans.contains(&(0, 4, 7)), "{spans:?}");
    }

    #[test]
    fn underlined_group_labels_leave_a_shared_column_out() {
        // A narrow `Level` column past the stub, then two groups of two
        // columns, each named by a label whose words reach across both,
        // centred over them and underlined across them. Tiling every column
        // past the stub would hand `Level` to the first group.
        let under = |x0: f64, x1: f64| Rule {
            bbox: BBox {
                x0,
                y0: 43.0,
                x1,
                y1: 43.5,
            },
            orientation: crate::rule::Orientation::Horizontal,
            page: 0,
        };
        let rules = vec![under(210.0, 334.5), under(350.0, 474.5)];
        let mut gl = Vec::new();
        let xs = [20.0, 170.0, 210.0, 280.0, 350.0, 420.0];
        gl.extend(set("September 30, 2016", 223.0, 40.0));
        gl.extend(set("September 30, 2015", 363.0, 40.0));
        for (k, t) in ["Level", "Carrying", "Fair", "Carrying", "Fair"]
            .iter()
            .enumerate()
        {
            gl.extend(set(t, xs[k + 1], 54.0));
        }
        for (i, stub) in ["Cash", "Swaps", "Notes", "Loans"].iter().enumerate() {
            let y = 68.0 + 12.0 * i as f64;
            gl.extend(set(stub, xs[0], y));
            gl.extend(set(&format!("{}", 1 + i % 2), xs[1], y));
            for (k, &x) in xs.iter().enumerate().skip(2) {
                gl.extend(set(&format!("${},{}86,99{}", k, i, k), x, y));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 60.0,
            x1: 490.0,
            y1: 110.0,
        };
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let spans = &grids[0].layout.as_ref().unwrap().spans;
        assert!(spans.contains(&(0, 2, 4)), "{spans:?}");
        assert!(spans.contains(&(0, 4, 6)), "{spans:?}");
    }

    #[test]
    fn a_header_framed_by_rules_is_read_across_a_rule_and_a_gap_inside_it() {
        // Rules across the table over its header, inside it and under it.
        // Over the inner rule: the columns' names, and a gap above them a
        // group's name across two of them; under it, a group's two columns.
        let across = |y: f64| Rule {
            bbox: BBox {
                x0: 10.0,
                y0: y,
                x1: 330.0,
                y1: y + 0.5,
            },
            orientation: crate::rule::Orientation::Horizontal,
            page: 0,
        };
        let rules = vec![across(20.0), across(66.0), across(90.0)];
        let xs = [20.0, 120.0, 190.0, 260.0];
        let mut gl = Vec::new();
        gl.extend(set("Survey of all patients", 182.0, 32.0));
        for (k, t) in ["Day", "Hours", "Cases", "Total"].iter().enumerate() {
            gl.extend(set(t, xs[k], 58.0));
        }
        gl.extend(set("Mean", 190.0, 82.0));
        gl.extend(set("Max", 260.0, 82.0));
        for (i, row) in [
            ["Mon", "800", "6", "22"],
            ["Tues", "830", "3", "14"],
            ["Wed", "900", "2", "15"],
        ]
        .iter()
        .enumerate()
        {
            let y = 104.0 + 14.0 * i as f64;
            for (k, t) in row.iter().enumerate() {
                gl.extend(set(t, xs[k], y));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 92.0,
            x1: 330.0,
            y1: 140.0,
        };
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let lay = grids[0].layout.as_deref().expect("read from its text");
        assert!(lay.header_rows >= 3, "{lay:?}");
        let texts = grids[0].cell_texts(&gl);
        assert!(texts.iter().any(|t| t == "Day"), "{texts:?}");
        // The group's words, over the inner rule and a gap, in the header.
        let head = texts[..lay.header_rows * grids[0].cols()].join(" ");
        assert!(head.contains("Survey of all"), "{texts:?}");
    }

    /// A table ruled over and under its header, the header's `lines` set
    /// at their baselines (`(text, x, y)`), three rows of figures under it:
    /// the header row's text, read.
    fn header_read(lines_at: &[(&str, f64, f64)]) -> String {
        let rules = vec![
            rule_across(10.0, 330.0, 24.0),
            rule_across(10.0, 330.0, 62.0),
        ];
        let xs = [20.0, 120.0, 220.0];
        let mut gl = Vec::new();
        for &(t, x, y) in lines_at {
            gl.extend(set(t, x, y));
        }
        for (i, row) in [
            ["Spike 1", "2", "25"],
            ["Spike 2", "1", "10"],
            ["Spike 3", "3", "25"],
        ]
        .iter()
        .enumerate()
        {
            for (k, t) in row.iter().enumerate() {
                gl.extend(set(t, xs[k], 76.0 + 14.0 * i as f64));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 64.0,
            x1: 330.0,
            y1: 110.0,
        };
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let lay = grids[0].layout.as_deref().expect("read from its text");
        grids[0].cell_texts(&gl)[..lay.header_rows * grids[0].cols()].join(" | ")
    }

    #[test]
    fn a_sentence_s_end_is_no_label() {
        assert!(ends_a_sentence("the Executive Committee) were:"));
        assert!(ends_a_sentence("goodwill impairment and disposal."));
        assert!(!ends_a_sentence("Solution Name"));
        assert!(!ends_a_sentence("Sample No."));
        assert!(!ends_a_sentence("(min)"));
    }

    #[test]
    fn a_stub_head_centred_down_the_header_is_the_header_s() {
        // `Name` centred down a header of two lines, the columns' heads on
        // both: the walk up from the rows takes the header whole.
        let head = header_read(&[
            ("Mass of", 120.0, 34.0),
            ("Final", 220.0, 34.0),
            ("Name", 20.0, 41.0),
            ("Sample (mg)", 120.0, 48.0),
            ("Vol. (mL)", 220.0, 48.0),
        ]);
        assert!(head.contains("Name"), "{head}");
        assert!(head.contains("Mass of"), "{head}");
        assert!(head.contains("Final"), "{head}");
    }

    #[test]
    fn a_stub_head_wrapped_beside_deeper_heads_is_the_header_s() {
        // `Time` over `(min)`, centred down column heads of three lines.
        let head = header_read(&[
            ("Mobile", 120.0, 30.0),
            ("Mobile", 220.0, 30.0),
            ("Time", 20.0, 37.0),
            ("Phase", 120.0, 43.0),
            ("Phase B", 220.0, 43.0),
            ("(min)", 20.0, 50.0),
            ("A(%)", 120.0, 56.0),
            ("(%)", 220.0, 56.0),
        ]);
        assert!(head.contains("Time"), "{head}");
        assert!(head.contains("(min)"), "{head}");
        assert!(head.contains("Mobile"), "{head}");
    }

    #[test]
    fn a_stub_head_wrapped_across_a_one_line_header_is_the_header_s() {
        // `Sequence` over the columns' heads, `Date` under them, each
        // within a line of them: the stub's head of two lines, centred on
        // the header's one.
        let head = header_read(&[
            ("Sequence", 20.0, 38.0),
            ("Mass", 120.0, 43.0),
            ("Vol.", 220.0, 43.0),
            ("Date", 20.0, 48.0),
        ]);
        assert_eq!(head, "Sequence Date | Mass | Vol.");
        // A label set a line and more under the header, the stub's head a
        // line over it, is the body's first section, not the head's tail.
        let head = header_read(&[
            ("Sample", 20.0, 30.0),
            ("Mass", 120.0, 42.0),
            ("Vol.", 220.0, 42.0),
            ("Group", 20.0, 56.0),
        ]);
        assert!(!head.contains("Group"), "{head}");
    }

    /// A rule across the table at `y`, from `x0` to `x1`.
    fn rule_across(x0: f64, x1: f64, y: f64) -> Rule {
        Rule {
            bbox: BBox {
                x0,
                y0: y,
                x1,
                y1: y + 0.5,
            },
            orientation: crate::rule::Orientation::Horizontal,
            page: 0,
        }
    }

    #[test]
    fn rows_of_words_ruled_off_as_the_rows_below_are_no_framed_header() {
        // Cases as columns, a rule under every row: the first rows hold
        // words (`Gender | Male | Female`), each labelled in the stub, the
        // later ones figures. The rules part rows; they frame no header.
        let xs = [20.0, 170.0, 240.0, 310.0];
        let mut gl = Vec::new();
        let mut rules = vec![rule_across(10.0, 350.0, 20.0)];
        for (k, t) in ["Case 1", "Case 2", "Case 3"].iter().enumerate() {
            gl.extend(set(t, xs[k + 1], 32.0));
        }
        let rows: [[&str; 4]; 6] = [
            ["Gender", "Male", "Female", "Male"],
            ["Age at onset", "22 months", "4 years", "16 years"],
            ["Blood group", "A pos", "B pos", "O neg"],
            ["Criteria met", "4", "5", "4"],
            ["Hemoglobin", "94", "117", "114"],
            ["Platelets", "310", "254", "402"],
        ];
        for (i, row) in rows.iter().enumerate() {
            let y = 50.0 + 16.0 * i as f64;
            rules.push(rule_across(10.0, 350.0, y - 11.0));
            for (k, t) in row.iter().enumerate() {
                gl.extend(set(t, xs[k], y));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 96.0,
            x1: 350.0,
            y1: 140.0,
        };
        let grids = read(&lines(&gl), &rules, region, 0);
        assert!(!grids.is_empty(), "{grids:?}");
        let g = &grids[0];
        let lay = g.layout.as_deref().expect("read from its text");
        let texts = g.cell_texts(&gl);
        let head = texts[..lay.header_rows * g.cols()].join(" ");
        assert!(!head.contains("Gender"), "{texts:?}");
        assert!(!head.contains("Age at onset"), "{texts:?}");
    }

    /// An invoice's items under their header, then `rows` of totals, each a
    /// label at `x` and an amount under the last column.
    fn invoice(header: &[&str], totals: &[(&str, f64, &str)]) -> (Vec<Glyph>, BBox) {
        let xs = [20.0, 90.0, 300.0, 360.0, 420.0, 480.0];
        let mut gl = Vec::new();
        for (k, t) in header.iter().enumerate() {
            if !t.is_empty() {
                gl.extend(set(t, xs[k], 40.0));
            }
        }
        for (i, row) in [
            ["A1031", "Service kit", "2", "49.99", "", "99.98"],
            ["A2210", "Filter set", "1", "12.50", "", "12.50"],
            ["B0417", "Cleaning tabs", "3", "4.99", "", "14.97"],
        ]
        .iter()
        .enumerate()
        {
            let y = 56.0 + 12.0 * i as f64;
            for (k, t) in row.iter().enumerate() {
                if !t.is_empty() {
                    gl.extend(set(t, xs[k], y));
                }
            }
        }
        for (i, (label, x, amount)) in totals.iter().enumerate() {
            let y = 100.0 + 12.0 * i as f64;
            gl.extend(set(label, *x, y));
            gl.extend(set(amount, xs[5], y));
        }
        let region = BBox {
            x0: 10.0,
            y0: 48.0,
            x1: 540.0,
            y1: 100.0 + 12.0 * totals.len() as f64,
        };
        (gl, region)
    }

    #[test]
    fn a_block_of_totals_under_the_items_merges_no_columns() {
        // Three items in five filled columns, then totals whose labels run
        // across the items' gutters: the totals cast no vote on the columns,
        // and stay the table's rows.
        let (gl, region) = invoice(
            &["Code", "Item", "Qty", "Price", "", "Amount"],
            &[
                ("Total amount excluding VAT", 250.0, "127.45"),
                ("VAT 21%", 250.0, "26.76"),
                ("Amount due", 250.0, "154.21"),
            ],
        );
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty(), "{grids:?}");
        let g = &grids[0];
        let texts = g.cell_texts(&gl);
        assert_eq!(g.cols(), 5, "{texts:?}");
        // The totals are rows of the table still.
        let rows: Vec<String> = texts
            .chunks(g.cols())
            .map(|r| {
                r.iter()
                    .filter(|t| !t.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        assert!(
            rows.iter()
                .any(|r| r == "Total amount excluding VAT 127.45"),
            "{rows:?}"
        );
    }

    #[test]
    fn a_total_s_label_is_its_row_s_label() {
        // Totals labelled over the items' figures: each label is read into
        // the first column, spanning the columns to its own, and names the
        // row's amount; it is no value of the column it stands over.
        let (gl, region) = invoice(
            &["Code", "Item", "Qty", "Price", "", "Amount"],
            &[
                ("Total amount excluding VAT", 250.0, "127.45"),
                ("Amount due", 300.0, "154.21"),
            ],
        );
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty(), "{grids:?}");
        let g = &grids[0];
        let lay = g.layout.as_deref().expect("read from its text");
        let cols = g.cols();
        let texts = lay.texts(&gl, cols);
        let row = |label: &str| {
            (0..g.rows())
                .find(|&r| texts[r * cols..(r + 1) * cols].iter().any(|t| t == label))
                .unwrap_or_else(|| panic!("no row of {label}: {texts:?}"))
        };
        for label in ["Total amount excluding VAT", "Amount due"] {
            let r = row(label);
            assert_eq!(texts[r * cols], label, "{texts:?}");
            assert!(
                lay.spans
                    .iter()
                    .any(|&(sr, c0, c1)| sr == r && c0 == 0 && c1 >= 2),
                "{:?}",
                lay.spans
            );
        }
    }

    #[test]
    fn totals_under_a_row_of_the_items_sums_merge_no_columns() {
        // Three items, the last one's title wrapped onto a line of words
        // alone; a row of their sums setting most of their cells; then a
        // grand total whose label runs across the `Qty | Price` gutter. The
        // grand total casts no vote: `Qty` and `Price` stay two columns.
        let xs = [20.0, 90.0, 300.0, 360.0, 480.0];
        let mut gl = Vec::new();
        for (k, t) in ["Code", "Item", "Qty", "Price", "Amount"]
            .iter()
            .enumerate()
        {
            gl.extend(set(t, xs[k], 40.0));
        }
        for (i, row) in [
            ["A1031", "Service kit", "2", "49.99", "99.98"],
            ["A2210", "Filter set", "1", "12.50", "12.50"],
            ["B0417", "Cleaning", "3", "4.99", "14.97"],
        ]
        .iter()
        .enumerate()
        {
            for (k, t) in row.iter().enumerate() {
                gl.extend(set(t, xs[k], 56.0 + 14.0 * i as f64));
            }
        }
        gl.extend(set("tabs, 50 pack", xs[1], 96.0));
        for (t, x) in [
            ("Total", 240.0),
            ("6", xs[2]),
            ("67.48", xs[3]),
            ("127.45", xs[4]),
        ] {
            gl.extend(set(t, x, 112.0));
        }
        gl.extend(set("Grand Total incl. VAT", 280.0, 128.0));
        gl.extend(set("154.21", xs[4], 128.0));
        let region = BBox {
            x0: 10.0,
            y0: 48.0,
            x1: 540.0,
            y1: 132.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty(), "{grids:?}");
        let g = &grids[0];
        let texts = g.cell_texts(&gl);
        assert_eq!(g.cols(), 5, "{texts:?}");
        assert!(texts.iter().any(|t| t == "Qty"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Price"), "{texts:?}");
    }

    #[test]
    fn a_header_label_over_no_rows_column_heads_an_empty_column() {
        // `Discount` over a column no item fills: its own column, not a
        // second name for the next one.
        let (gl, region) = invoice(&["Code", "Item", "Qty", "Price", "Discount", "Amount"], &[]);
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty(), "{grids:?}");
        let g = &grids[0];
        let lay = g.layout.as_deref().expect("read from its text");
        let texts = g.cell_texts(&gl);
        assert_eq!(g.cols(), 6, "{texts:?}");
        let head = &texts[..lay.header_rows.max(1) * g.cols()];
        assert!(head.iter().any(|t| t == "Discount"), "{texts:?}");
    }

    #[test]
    fn a_label_over_one_rows_value_heads_its_column() {
        // The sample's mass, given on its row alone, the spiked samples'
        // cells blank, and a verdict given once, on the last row: each under
        // its own label, its own column, not run into the next. The stub's
        // head is set on a line of its own (none here), so the mass's label
        // stands beside no label of the stub's, and the verdict's at the
        // table's edge.
        let table = |labels: [&str; 4]| {
            let mut gl = Vec::new();
            for (t, x) in labels.iter().zip([130.0, 220.0, 310.0, 400.0]) {
                gl.extend(set(t, x, 40.0));
            }
            for (i, row) in [
                ["Sample", "250", "0", "100", ""],
                ["80% Spike", "", "2", "50", ""],
                ["100% Spike", "", "1", "20", ""],
                ["120% Spike", "", "3", "50", "Pass"],
            ]
            .iter()
            .enumerate()
            {
                let y = 56.0 + 14.0 * i as f64;
                for (t, x) in row.iter().zip([20.0, 145.0, 240.0, 325.0, 405.0]) {
                    gl.extend(set(t, x, y));
                }
            }
            let region = BBox {
                x0: 10.0,
                y0: 30.0,
                x1: 460.0,
                y1: 110.0,
            };
            let grids = read(&lines(&gl), &[], region, 0);
            assert_eq!(grids.len(), 1, "{grids:?}");
            let g = &grids[0];
            (g.cols(), g.cell_texts(&gl))
        };
        let (cols, texts) = table(["Mass (mg)", "Stock (mL)", "Volume (mL)", "Result"]);
        assert_eq!(cols, 5, "{texts:?}");
        let sample = texts
            .iter()
            .position(|t| t == "Sample")
            .expect("its own cell");
        assert_eq!(texts[sample + 1], "250", "{texts:?}");
        assert_eq!(texts.last().map(String::as_str), Some("Pass"), "{texts:?}");
        // Under no label, ink one row sets is no column.
        let (cols, texts) = table(["", "Stock (mL)", "Volume (mL)", ""]);
        assert_eq!(cols, 3, "{texts:?}");
    }

    #[test]
    fn a_phrase_wrapped_over_one_rows_ink_heads_no_column() {
        // A column of text beside the table, its phrase wrapped a line's
        // leading down from the header's line onto the first row's:
        // `Beauty store/` over `Fashion, Home &` labels nothing.
        let mut gl = Vec::new();
        for (t, x) in [("Beauty store/", 20.0), ("2025", 300.0), ("2024", 360.0)] {
            gl.extend(set(t, x, 40.0));
        }
        for (t, x) in [
            ("Fashion, Home &", 20.0),
            ("Store sales", 160.0),
            ("2,806.1", 300.0),
            ("2,777.3", 360.0),
        ] {
            gl.extend(set(t, x, 51.0));
        }
        for (i, (label, a, b)) in [
            ("Consignment", "(16.9)", "(18.6)"),
            ("Store revenue", "2,789.2", "2,758.7"),
            ("Online sales", "1,429.2", "1,314.1"),
        ]
        .iter()
        .enumerate()
        {
            let y = 65.0 + 14.0 * i as f64;
            gl.extend(set(label, 160.0, y));
            gl.extend(set(a, 300.0, y));
            gl.extend(set(b, 360.0, y));
        }
        let region = BBox {
            x0: 10.0,
            y0: 30.0,
            x1: 420.0,
            y1: 110.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let texts = grids[0].cell_texts(&gl);
        assert_eq!(grids[0].cols(), 3, "{texts:?}");
    }

    #[test]
    fn two_column_labels_a_word_space_apart_head_their_own_columns() {
        // `VAT Quantity` set as one run over the VAT and quantity columns,
        // on the line of column labels, `Quantity` ending where its
        // column's values end: two labels.
        let xs = [20.0, 120.0, 340.0, 378.5, 480.0];
        let mut gl = Vec::new();
        gl.extend(set("Code", xs[0], 40.0));
        gl.extend(set("Item", xs[1], 40.0));
        gl.extend(set("VAT Quantity", xs[2], 40.0));
        gl.extend(set("Amount", xs[4], 40.0));
        for (i, row) in [
            ["A1031", "Service kit", "21 %", "1 PCS", "49.99"],
            ["A2210", "Filter set", "21 %", "2 PCS", "25.00"],
            ["B0417", "Cleaning tabs", "9 %", "3 PCS", "14.97"],
        ]
        .iter()
        .enumerate()
        {
            let y = 56.0 + 12.0 * i as f64;
            for (k, t) in row.iter().enumerate() {
                gl.extend(set(t, xs[k], y));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 48.0,
            x1: 540.0,
            y1: 90.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty(), "{grids:?}");
        let g = &grids[0];
        let lay = g.layout.as_deref().expect("read from its text");
        let texts = g.cell_texts(&gl);
        // One line of column labels: no banner row over two columns.
        assert_eq!(lay.header_rows, 1, "{texts:?} {lay:?}");
        assert!(texts.iter().any(|t| t == "VAT"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Quantity"), "{texts:?}");
    }

    #[test]
    fn a_labels_second_line_over_the_tables_rule_names_its_own_column() {
        // A label wrapped in the first column past the stub (`Age` over
        // `(Years)`) beside two groups, a rule across the whole table under
        // its second line, and the groups' columns under that. The rule is
        // the header's own: `(Years)` goes on naming `Age`'s column, not
        // every column, nor the column beside it.
        let xs = [20.0, 130.0, 180.0, 220.0, 260.0, 300.0];
        let mut gl = Vec::new();
        let rules = vec![
            rule_across(10.0, 330.0, 20.0),
            rule_across(10.0, 330.0, 50.0),
            rule_across(10.0, 330.0, 66.0),
        ];
        gl.extend(set("Age", 130.0, 34.0));
        gl.extend(set("Boys", 190.0, 34.0));
        gl.extend(set("Girls", 270.0, 34.0));
        gl.extend(set("(Years)", 124.0, 44.0));
        for (k, t) in ["n", "SD", "n", "SD"].iter().enumerate() {
            gl.extend(set(t, xs[k + 2], 60.0));
        }
        for (i, (label, age, vals)) in [
            ("Height", "< 5", ["33", "5.02", "28", "5.11"]),
            ("", "5 to 6", ["214", "4.70", "235", "4.80"]),
            ("Weight", "< 5", ["33", "2.79", "28", "3.31"]),
            ("", "5 to 6", ["214", "2.84", "235", "3.03"]),
        ]
        .iter()
        .enumerate()
        {
            let y = 80.0 + 12.0 * i as f64;
            if !label.is_empty() {
                gl.extend(set(label, xs[0], y));
            }
            gl.extend(set(age, xs[1], y));
            for (k, v) in vals.iter().enumerate() {
                gl.extend(set(v, xs[k + 2], y));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 72.0,
            x1: 330.0,
            y1: 120.0,
        };
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let g = &grids[0];
        let lay = g.layout.as_deref().expect("read from its text");
        let texts = g.cell_texts(&gl);
        // `(Years)` is `Age`'s second line, its column's; no header row
        // of its own runs across every column.
        assert!(texts.iter().any(|t| t == "Age (Years)"), "{texts:?}");
        assert_eq!(lay.header_rows, 2, "{texts:?} {lay:?}");
        assert!(
            !lay.spans.iter().any(|&(_, c0, c1)| c1 - c0 >= g.cols()),
            "{lay:?}"
        );
    }

    #[test]
    fn a_line_of_units_under_the_groups_is_the_headers() {
        // Two groups, each over a count and a percentage: the line of units
        // under them, nothing in the stub, names the columns; the rows give
        // their values under it.
        let xs = [20.0, 140.0, 190.0, 250.0, 300.0];
        let mut gl = Vec::new();
        gl.extend(set("Overall", 150.0, 40.0));
        gl.extend(set("Clinic", 262.0, 40.0));
        for (k, u) in ["n", "%", "n", "%"].iter().enumerate() {
            gl.extend(set(u, xs[k + 1], 56.0));
        }
        for (i, (label, vals)) in [
            ("Urinary", ["128", "17.4", "6", "9.8"]),
            ("Respiratory", ["195", "26.5", "7", "11.5"]),
            ("Skin", ["98", "13.3", "4", "6.6"]),
        ]
        .iter()
        .enumerate()
        {
            let y = 74.0 + 16.0 * i as f64;
            gl.extend(set(label, xs[0], y));
            for (k, v) in vals.iter().enumerate() {
                gl.extend(set(v, xs[k + 1], y));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 64.0,
            x1: 340.0,
            y1: 120.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let lay = grids[0].layout.as_deref().expect("read from its text");
        assert_eq!(lay.header_rows, 2, "{lay:?}");
        let texts = grids[0].cell_texts(&gl);
        let cols = grids[0].cols();
        assert_eq!(texts[2 * cols], "Urinary", "{texts:?}");
        assert!(is_unit_head("95% CI") && is_unit_head("(%)") && is_unit_head("No."));
        assert!(!is_unit_head("95") && !is_unit_head("Total") && !is_unit_head("n=12"));
    }

    #[test]
    fn a_years_note_mark_and_a_samples_size() {
        for (t, bare) in [
            ("2007(1)", "2007"),
            ("2004(b)", "2004"),
            ("2008*", "2008"),
            ("2010 †", "2010"),
            ("2009", "2009"),
            // A count in brackets is no note's mark.
            ("2009(123)", "2009(123)"),
        ] {
            assert_eq!(strip_note_mark(t), bare, "{t}");
        }
        assert!(is_year("2007(1)") && is_year("2004(b)") && is_year("2008*"));
        assert!(!is_year("2009(123)"));
        for t in ["n = 59", "(n=735)", "N=104", "(n= 61)", "n = 1,204"] {
            assert!(is_sample_size(t), "{t}");
        }
        for t in ["59", "n", "n/a", "N (%)", "n = ", "Mean (n)"] {
            assert!(!is_sample_size(t), "{t}");
        }
    }

    #[test]
    fn figures_are_dressed_digits_or_a_dash() {
        for f in [
            "$ 10,441", "(1,552)", "12.5%", "—", "-", "n/a", "1.5x", "(0.75)",
        ] {
            assert!(is_figure(f), "{f}");
        }
        for t in ["Domestic", "Note 13", "2018 Total", ""] {
            assert!(!is_figure(t), "{t}");
        }
    }

    #[test]
    fn a_label_reaches_as_far_as_its_leaders() {
        // A label's leaders run up to the next column, and are dropped from
        // its text; the label reaches as far as they do.
        let glyphs = set("Kolkata, India ........      Office", 40.0, 100.0);
        let l = &lines(&glyphs)[0];
        let texts: Vec<&str> = l.chunks.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["Kolkata, India", "Office"]);
        assert!(l.chunks[0].reach > l.chunks[0].x1 + 30.0);
        assert_eq!(l.chunks[1].reach, l.chunks[1].x1);
        // Two columns' empty values (`..`) a gutter apart are no leaders.
        let empties = set("0·99    ..    ..", 40.0, 100.0);
        let mut run = LeaderRun::default();
        for g in empties.iter().filter(|g| g.bbox.is_some()) {
            run.step(g);
            assert!(!run.leads());
        }
        // A contents entry's leaders run to its page alone.
        let entry = set("Scientific Method Lab ........ 6", 40.0, 100.0);
        let inked: Vec<&Glyph> = entry.iter().filter(|g| g.bbox.is_some()).collect();
        assert!(contents_entry(&inked));
        let preface = set("Foreword ........ xii", 40.0, 100.0);
        let inked: Vec<&Glyph> = preface.iter().filter(|g| g.bbox.is_some()).collect();
        assert!(contents_entry(&inked));
        // A figure after the leaders is a value, and a row of them a table's.
        for row in [
            "Net sales ........ 1,234",
            "Kolkata ........ Office  Lease  800",
        ] {
            let g = set(row, 40.0, 100.0);
            let inked: Vec<&Glyph> = g.iter().filter(|g| g.bbox.is_some()).collect();
            assert!(!contents_entry(&inked), "{row}");
        }
    }

    #[test]
    fn leaders_are_dropped_from_a_label() {
        assert_eq!(strip_leaders("Basic . . . . . . . ."), "Basic");
        assert_eq!(strip_leaders("Diluted ........"), "Diluted");
        assert_eq!(strip_leaders("U.S."), "U.S.");
        assert_eq!(strip_leaders("..."), "...");
        assert_eq!(
            strip_leaders_of("If you pay...", LEADER_DOTS),
            "If you pay..."
        );
        assert_eq!(
            strip_leaders_of("Revenues ........", LEADER_DOTS),
            "Revenues"
        );
    }

    /// `text` set from `x` on baseline `y` at 10pt, 5.5pt a character,
    /// spaces as outline-less glyphs.
    fn set(text: &str, x: f64, y: f64) -> Vec<Glyph> {
        text.chars()
            .enumerate()
            .map(|(i, ch)| {
                let cx = x + 5.5 * i as f64;
                Glyph {
                    text: ch.to_string(),
                    bbox: (ch != ' ').then_some(BBox {
                        x0: cx,
                        y0: y - 8.0,
                        x1: cx + 5.0,
                        y1: y + 2.0,
                    }),
                    page: 0,
                    origin: (cx, y),
                    rotation_deg: 0.0,
                    font_size: 10.0,
                    weight: None,
                    italic: false,
                    advance: Some(5.5),
                    draw_index: 0,
                    ocr: None,
                }
            })
            .collect()
    }

    fn chunks(glyphs: &[Glyph]) -> Vec<String> {
        lines(glyphs)[0]
            .chunks
            .iter()
            .map(|c| c.text.clone())
            .collect()
    }

    #[test]
    fn a_band_under_figures_underlines_holds_a_row_per_line() {
        // A statement's grid as its underlines rule it: a header band, a
        // band of three lines of figures over a subtotal's underlines, a
        // total's band and a band holding one figure with a note under it.
        let mut g = crate::table::Grid {
            layout: None,
            page: 0,
            xs: vec![50.0, 150.0, 208.0, 270.0, 332.0, 386.0],
            ys: vec![30.0, 60.0, 103.0, 123.0, 150.0],
            bbox: BBox {
                x0: 50.0,
                y0: 30.0,
                x1: 386.0,
                y1: 150.0,
            },
        };
        let mut glyphs = Vec::new();
        // The header's labels wrapped over two lines.
        for (x, top, under) in [
            (160.0, "Total", "cost"),
            (222.0, "Par", "value"),
            (284.0, "Fair", "value"),
            (344.0, "Net", "gain"),
        ] {
            glyphs.extend(set(top, x, 44.0));
            glyphs.extend(set(under, x, 55.0));
        }
        for (base, label) in [
            (75.0, "Cash"),
            (87.0, "Receivables"),
            (99.0, "Inventory"),
            (119.0, "Total"),
        ] {
            glyphs.extend(set(label, 55.0, base));
            for x in [175.0, 237.0, 299.0, 357.0] {
                glyphs.extend(set("1,234", x, base));
            }
        }
        glyphs.extend(set("Other", 55.0, 135.0));
        glyphs.extend(set("1,234", 175.0, 135.0));
        glyphs.extend(set("see note", 160.0, 146.0));
        split_underlined_bands(&mut g, &lines(&glyphs));
        assert_eq!(g.ys.len(), 7, "{:?}", g.ys);
        // The cuts fall between one line's ink and the next one's.
        for (cut, (above, below)) in [g.ys[2], g.ys[3]].iter().zip([(75.0, 87.0), (87.0, 99.0)]) {
            assert!(*cut > above + 2.0 && *cut < below - 8.0, "{:?}", g.ys);
        }
        assert_eq!(&g.ys[4..], &[103.0, 123.0, 150.0]);
    }

    #[test]
    fn a_table_ruled_row_by_row_and_by_its_bands_is_read_from_its_rules() {
        // Four columns, five rows: rules under three rows, a band's edge
        // under the fourth, and a first row whose values each wrap under
        // themselves, the first column left empty.
        let g = crate::table::Grid {
            layout: None,
            page: 0,
            xs: vec![0.0, 100.0, 200.0, 300.0, 400.0],
            ys: vec![0.0, 30.0, 50.0, 70.0, 90.0, 110.0],
            bbox: BBox {
                x0: 0.0,
                y0: 0.0,
                x1: 400.0,
                y1: 110.0,
            },
        };
        let rule = |y: f64| crate::rule::Rule {
            bbox: BBox {
                x0: 0.0,
                y0: y,
                x1: 400.0,
                y1: y + 0.5,
            },
            orientation: Orientation::Horizontal,
            page: 0,
        };
        let rules = vec![rule(30.0), rule(50.0), rule(90.0)];
        let band = crate::rule::Fill {
            bbox: BBox {
                x0: 0.0,
                y0: 70.0,
                x1: 400.0,
                y1: 82.0,
            },
            page: 0,
            paint: None,
            stroked: false,
        };
        let mut glyphs = Vec::new();
        for (x, t) in [
            (5.0, "Weight"),
            (105.0, "1.47 lb"),
            (205.0, "1.47 lb"),
            (305.0, "1.52 lb"),
        ] {
            glyphs.extend(set(t, x, 12.0));
        }
        for x in [105.0, 205.0, 305.0] {
            glyphs.extend(set("10%", x, 24.0));
        }
        for (r, y) in [(1, 44.0), (2, 64.0), (3, 84.0), (4, 104.0)] {
            glyphs.extend(set(&format!("Row {r}"), 5.0, y));
            for x in [105.0, 205.0, 305.0] {
                glyphs.extend(set("5 W", x, y));
            }
        }
        let lines = lines(&glyphs);
        let grids = vec![g.clone()];
        assert!(
            unruled_grids(&grids, &rules, std::slice::from_ref(&band), &lines).is_empty(),
            "its rules and band read its rows"
        );
        // Without the band its fourth line is ruled by nothing.
        assert_eq!(unruled_grids(&grids, &rules, &[], &lines), vec![0]);
        // Two rows of their own, each labelled, under one rule: lumped.
        let mut lumped = glyphs.clone();
        lumped.extend(set("Other", 5.0, 24.0));
        let lines = super::lines(&lumped);
        assert_eq!(
            unruled_grids(&grids, &rules, std::slice::from_ref(&band), &lines),
            vec![0]
        );
    }

    /// A table boxed round its outside, a rule under its header and none
    /// between its rows, its sides stroked in pieces that break at `breaks`
    /// (a row at a time, or whole). Each body row's second line is `under`,
    /// set beneath `over`.
    fn boxed(
        over: [&str; 4],
        under: [&str; 4],
        breaks: &[f64],
    ) -> (Vec<crate::table::Grid>, Vec<Rule>, Vec<Line>) {
        let ys = [0.0, 30.0, 60.0, 90.0, 120.0, 150.0];
        let g = crate::table::Grid {
            layout: None,
            page: 0,
            xs: vec![0.0, 100.0, 200.0, 300.0, 400.0],
            ys: ys.to_vec(),
            bbox: BBox {
                x0: 0.0,
                y0: 0.0,
                x1: 400.0,
                y1: 150.0,
            },
        };
        let rule = |x0: f64, y0: f64, x1: f64, y1: f64, orientation| crate::rule::Rule {
            bbox: BBox { x0, y0, x1, y1 },
            orientation,
            page: 0,
        };
        let mut rules: Vec<Rule> = [0.0, 30.0, 150.0]
            .iter()
            .map(|&y| rule(0.0, y, 400.0, y + 0.5, Orientation::Horizontal))
            .collect();
        for x in [0.0, 399.5] {
            for w in breaks.windows(2) {
                rules.push(rule(x, w[0], x + 0.5, w[1], Orientation::Vertical));
            }
        }
        let mut glyphs = Vec::new();
        for (x, t) in
            [5.0, 105.0, 205.0, 305.0]
                .into_iter()
                .zip(["Test", "Method", "Release", "Shelf life"])
        {
            glyphs.extend(set(t, x, 16.0));
        }
        for y in [30.0, 60.0, 90.0, 120.0] {
            for (k, x) in [5.0, 105.0, 205.0, 305.0].into_iter().enumerate() {
                glyphs.extend(set(over[k], x, y + 12.0));
                glyphs.extend(set(under[k], x, y + 24.0));
            }
        }
        (vec![g], rules, lines(&glyphs))
    }

    #[test]
    fn sides_stroked_row_by_row_rule_its_wrapped_rows() {
        // Each row's cells wrap their words onto a second line.
        let over = [
            "Appearance of",
            "Ph.Eur./USP/JP",
            "Free from any",
            "Free from any",
        ];
        let under = ["solution", "curr.ed.", "deposits", "deposits"];
        let per_row = [0.0, 30.0, 60.0, 90.0, 120.0, 150.0];
        let (grids, rules, lines) = boxed(over, under, &per_row);
        assert!(
            unruled_grids(&grids, &rules, &[], &lines).is_empty(),
            "its sides' breaks and its rules read its rows"
        );
        // Sides drawn whole: nothing rules its body's rows.
        let (grids, rules, lines) = boxed(over, under, &[0.0, 150.0]);
        assert_eq!(unruled_grids(&grids, &rules, &[], &lines), vec![0]);
        // A box round its header and first rows alone, a rule under each
        // row further down: the box's breaks rule nothing.
        let (grids, mut rules, lines) = boxed(over, under, &[0.0, 30.0, 60.0, 90.0]);
        for y in [90.0, 120.0] {
            rules.push(crate::rule::Rule {
                bbox: BBox {
                    x0: 0.0,
                    y0: y,
                    x1: 400.0,
                    y1: y + 0.5,
                },
                orientation: Orientation::Horizontal,
                page: 0,
            });
        }
        assert_eq!(unruled_grids(&grids, &rules, &[], &lines), vec![0]);
        // Two short lines that each would have fit after the other: rows of
        // their own, which the sides' breaks lumped together.
        let (grids, rules, lines) = boxed(
            ["pH", "Ph.Eur.", "5.8", "6.9"],
            ["Odour", "Ph.Eur.", "None", "None"],
            &per_row,
        );
        assert_eq!(unruled_grids(&grids, &rules, &[], &lines), vec![0]);
        // The box holds the table's caption over its header: it frames the
        // display, not the table's rows.
        let (grids, rules, _) = boxed(over, under, &per_row);
        let mut glyphs = set("Table 2. Release limits", 5.0, 7.0);
        for (x, t) in
            [5.0, 105.0, 205.0, 305.0]
                .into_iter()
                .zip(["Test", "Method", "Release", "Shelf life"])
        {
            glyphs.extend(set(t, x, 22.0));
        }
        for y in [30.0, 60.0, 90.0, 120.0] {
            for (k, x) in [5.0, 105.0, 205.0, 305.0].into_iter().enumerate() {
                glyphs.extend(set(over[k], x, y + 12.0));
                glyphs.extend(set(under[k], x, y + 24.0));
            }
        }
        let captioned = super::lines(&glyphs);
        assert_eq!(unruled_grids(&grids, &rules, &[], &captioned), vec![0]);
    }

    #[test]
    fn names_stacked_in_a_two_column_box_are_lumped_rows() {
        // A form's two columns ruled row by row, and under them a box of
        // reviewers ruled round the box alone, each with the date beside
        // the name.
        let g = crate::table::Grid {
            layout: None,
            page: 0,
            xs: vec![0.0, 200.0, 400.0],
            ys: vec![0.0, 30.0, 50.0, 70.0, 130.0],
            bbox: BBox {
                x0: 0.0,
                y0: 0.0,
                x1: 400.0,
                y1: 130.0,
            },
        };
        let rule = |y: f64| crate::rule::Rule {
            bbox: BBox {
                x0: 0.0,
                y0: y,
                x1: 400.0,
                y1: y + 0.5,
            },
            orientation: Orientation::Horizontal,
            page: 0,
        };
        let rules: Vec<Rule> = g.ys.iter().map(|&y| rule(y)).collect();
        let mut glyphs = set("Reviewer", 5.0, 16.0);
        glyphs.extend(set("Date", 205.0, 16.0));
        for (k, y) in [44.0, 64.0, 82.0, 94.0, 106.0, 118.0]
            .into_iter()
            .enumerate()
        {
            glyphs.extend(set(&format!("Reviewer-{k}"), 5.0, y));
            glyphs.extend(set("2020-01-01", 205.0, y));
        }
        let lines = lines(&glyphs);
        let grids = vec![g];
        assert_eq!(unruled_grids(&grids, &rules, &[], &lines), vec![0]);
        // One name to a row: read from the rules.
        let one: Vec<Line> = lines.into_iter().filter(|l| l.base < 70.0).collect();
        assert!(unruled_grids(&grids, &rules, &[], &one).is_empty());
        // A field list ruled a point over its rows' baselines: one row's
        // line sits just past the rule over the next row, whose own line
        // sits on the rule under it. Each is its row's.
        let g = crate::table::Grid {
            ys: vec![0.0, 30.0, 50.0, 70.0, 90.0],
            bbox: BBox {
                y1: 90.0,
                ..grids[0].bbox
            },
            ..grids[0].clone()
        };
        let rules: Vec<Rule> = g.ys.iter().map(|&y| rule(y)).collect();
        let mut glyphs = set("Item", 5.0, 16.0);
        glyphs.extend(set("Value", 205.0, 16.0));
        for (y, name, value) in [
            (29.3, "Length", "221-mm"),
            (48.0, "Weight", "190-g"),
            (68.0, "Depth", "88-mm"),
            (88.0, "Height", "75-mm"),
        ] {
            glyphs.extend(set(name, 5.0, y));
            glyphs.extend(set(value, 205.0, y));
        }
        let lines = super::lines(&glyphs);
        assert!(unruled_grids(&[g], &rules, &[], &lines).is_empty());
    }

    #[test]
    fn a_shaded_header_of_wrapped_names_is_no_lumped_rows() {
        // Four columns, five rows ruled one by one; the header's names wrap
        // over two lines, the first column's too.
        let g = crate::table::Grid {
            layout: None,
            page: 0,
            xs: vec![0.0, 100.0, 200.0, 300.0, 400.0],
            ys: vec![0.0, 30.0, 50.0, 70.0, 90.0, 110.0],
            bbox: BBox {
                x0: 0.0,
                y0: 0.0,
                x1: 400.0,
                y1: 110.0,
            },
        };
        let rule = |y: f64| crate::rule::Rule {
            bbox: BBox {
                x0: 0.0,
                y0: y,
                x1: 400.0,
                y1: y + 0.5,
            },
            orientation: Orientation::Horizontal,
            page: 0,
        };
        let rules = vec![rule(30.0), rule(50.0), rule(70.0), rule(90.0)];
        let shade = |y0: f64, y1: f64, rgb: [u8; 3]| crate::rule::Fill {
            bbox: BBox {
                x0: 0.0,
                y0,
                x1: 400.0,
                y1,
            },
            page: 0,
            paint: Some(crate::rule::Paint::Solid([rgb[0], rgb[1], rgb[2], 255])),
            stroked: false,
        };
        let dark = [20, 96, 130];
        let pale = [193, 228, 245];
        let mut glyphs = Vec::new();
        for (x, top, under) in [
            (5.0, "Item/", "Sub"),
            (105.0, "Estimated", "Cost"),
            (205.0, "Target", "Cost"),
            (305.0, "Fixed", "Fee"),
        ] {
            glyphs.extend(set(top, x, 12.0));
            glyphs.extend(set(under, x, 24.0));
        }
        for (r, y) in [(1, 44.0), (2, 64.0), (3, 84.0), (4, 104.0)] {
            glyphs.extend(set(&format!("Row {r}"), 5.0, y));
            for x in [105.0, 205.0, 305.0] {
                glyphs.extend(set("$0", x, y));
            }
        }
        let lines = lines(&glyphs);
        let grids = vec![g.clone()];
        // Dark over a body striped pale: a header, read from the rules.
        let fills = [
            shade(0.0, 30.0, dark),
            shade(30.0, 50.0, pale),
            shade(70.0, 90.0, pale),
        ];
        assert!(unruled_grids(&grids, &rules, &fills, &lines).is_empty());
        // Unshaded, its two lines of names are two rows lumped in one band.
        assert_eq!(unruled_grids(&grids, &rules, &[], &lines), vec![0]);
        // Shaded as the body is: no header set apart.
        let fills = [shade(0.0, 30.0, pale), shade(50.0, 70.0, pale)];
        assert_eq!(unruled_grids(&grids, &rules, &fills, &lines), vec![0]);
        // Ruled as one column, the rules draw none of the names' columns:
        // the text reads them.
        let one = crate::table::Grid {
            xs: vec![0.0, 400.0],
            ..g.clone()
        };
        let fills = [
            shade(0.0, 30.0, dark),
            shade(30.0, 50.0, pale),
            shade(70.0, 90.0, pale),
        ];
        assert_eq!(unruled_grids(&[one], &rules, &fills, &lines), vec![0]);
        // A row's values under the names in the band: a row lumped in with
        // the header, however it is shaded.
        let mut lumped: Vec<Glyph> = glyphs
            .iter()
            .filter(|g| g.origin.1 > 30.0)
            .cloned()
            .collect();
        for (x, top, under) in [
            (5.0, "Item", "Row 0"),
            (105.0, "Estimated", "$612"),
            (205.0, "Target", "$0"),
            (305.0, "Fixed", "$0"),
        ] {
            lumped.extend(set(top, x, 12.0));
            lumped.extend(set(under, x, 24.0));
        }
        let lines = super::lines(&lumped);
        let fills = [shade(0.0, 30.0, dark)];
        assert_eq!(unruled_grids(&grids, &rules, &fills, &lines), vec![0]);
    }

    #[test]
    fn labels_across_a_divider_are_not_the_figures_labels() {
        // A run of figures right of a page's column divider, and the left
        // column's prose on the same lines.
        let mut gl = Vec::new();
        for (i, y) in [50.0, 64.0, 78.0, 92.0, 106.0].into_iter().enumerate() {
            gl.extend(set(&format!("prose line {i}"), 20.0, y));
            gl.extend(set(&format!("{}", 10 + i), 200.0, y));
            gl.extend(set(&format!("{}", 50 + i), 250.0, y));
        }
        let ls = lines(&gl);
        let region = BBox {
            x0: 195.0,
            y0: 40.0,
            x1: 265.0,
            y1: 110.0,
        };
        let divider = Rule {
            bbox: BBox {
                x0: 150.0,
                y0: 0.0,
                x1: 150.6,
                y1: 200.0,
            },
            orientation: crate::rule::Orientation::Vertical,
            page: 0,
        };
        let open = read(&ls, &[], region, 0);
        let parted = read(&ls, &[divider], region, 0);
        assert!(
            open.iter().any(|g| g.bbox.x0 < 100.0),
            "without the rule the labels are taken in: {open:?}"
        );
        assert!(parted.iter().all(|g| g.bbox.x0 > 150.0), "got {parted:?}");
    }

    #[test]
    fn prose_beside_a_table_is_not_carried_into_its_cells() {
        // Labels and counts, and beside them a column of prose whose
        // sentences run on down the lines, through the rows as well.
        let prose = [
            "the survey asked each respondent",
            "whether they knew the causative agent",
            "of malaria and most of them named",
            "mosquitoes as the cause while a third",
            "did not know its brand or how it",
            "spreads between people in the villages",
            "and towns where they live today",
        ];
        let mut gl = Vec::new();
        for (i, line) in prose.iter().enumerate() {
            let y = 50.0 + 12.0 * i as f64;
            if i % 2 == 0 {
                let (label, n) = [
                    ("Alpha", "12"),
                    ("Beta", "14"),
                    ("Gamma", "9"),
                    ("Delta", "11"),
                ][i / 2];
                gl.extend(set(label, 20.0, y));
                gl.extend(set(n, 100.0, y));
            }
            gl.extend(set(line, 160.0, y));
        }
        let region = BBox {
            x0: 10.0,
            y0: 36.0,
            x1: 400.0,
            y1: 130.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        for g in &grids {
            let texts = g.cell_texts(&gl);
            assert!(
                !texts.iter().any(|t| t.contains("respondent whether")),
                "{texts:?}"
            );
        }
    }

    #[test]
    fn a_captions_second_line_is_no_header() {
        // A caption set in from the table and wrapped onto a second line,
        // 15pt apart, its second line reaching over two columns; then the
        // header 20pt under it, its heads coded with digits as enzymes are,
        // and three rows of figures 15pt apart.
        let mut gl = set(
            "Table 3. Potency of the compound on the enzymes in rat and",
            30.0,
            40.0,
        );
        gl.extend(set("human liver samples.", 30.0, 55.0));
        for (k, t) in ["IC50", "1A2", "2C9", "3A4"].iter().enumerate() {
            gl.extend(set(t, 20.0 + 70.0 * k as f64, 75.0));
        }
        for (i, row) in [
            ["Rat", "12.5", "3.1", "40.2"],
            ["Human", "11.0", "2.9", "38.7"],
            ["Mouse", "13.4", "3.6", "41.9"],
        ]
        .iter()
        .enumerate()
        {
            for (k, t) in row.iter().enumerate() {
                gl.extend(set(t, 20.0 + 70.0 * k as f64, 95.0 + 15.0 * i as f64));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 68.0,
            x1: 320.0,
            y1: 130.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let texts = grids[0].cell_texts(&gl);
        assert!(texts.iter().any(|t| t == "IC50"), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("liver")), "{texts:?}");
    }

    #[test]
    fn a_cell_wrapped_onto_the_next_line_stays_in_its_row() {
        // Four rows, a symbol, a figure and a name; one name runs onto a
        // second line. Rows and the wrapped line are set 12pt apart alike.
        let mut gl = Vec::new();
        let rows = [
            ("ALPHA", "0.65", "Coronin, actin binding"),
            ("BETA", "0.61", "Splicing factor, small nuclear"),
            ("", "", "ribonucleoprotein associated"),
            ("GAMMA", "0.67", "Lyn substrate 1"),
            ("DELTA", "-0.60", "Plastin 3"),
        ];
        for (i, (sym, fig, name)) in rows.iter().enumerate() {
            let y = 50.0 + 12.0 * i as f64;
            gl.extend(set(sym, 20.0, y));
            gl.extend(set(fig, 100.0, y));
            gl.extend(set(name, 160.0, y));
        }
        let region = BBox {
            x0: 10.0,
            y0: 36.0,
            x1: 350.0,
            y1: 115.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].rows(), 4, "{grids:?}");
        let texts = grids[0].cell_texts(&gl);
        assert!(
            texts
                .iter()
                .any(|t| t == "Splicing factor, small nuclear ribonucleoprotein associated"),
            "{texts:?}"
        );
        // A row with nothing in its first column, its name a new one: a row
        // of its own, not the tail of the one above.
        let mut list = Vec::new();
        for (i, (kind, n, name)) in [
            ("Fruit", "12", "Apple"),
            ("", "14", "Banana"),
            ("Root", "9", "Carrot"),
            ("", "11", "Turnip"),
        ]
        .iter()
        .enumerate()
        {
            let y = 50.0 + 12.0 * i as f64;
            list.extend(set(kind, 20.0, y));
            list.extend(set(n, 100.0, y));
            list.extend(set(name, 160.0, y));
        }
        let grids = read(&lines(&list), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].rows(), 4, "{grids:?}");
    }

    #[test]
    fn a_name_wrapped_past_the_stub_stays_in_its_row() {
        // A code, a name and two figures a row. A name wrapped onto a line
        // that starts afresh, a strain's code, set closer under it than the rows are
        // apart; then a name with a bracketed qualifier on its next line,
        // every line as far apart as the rows.
        let table = |rows: &[(&str, &str, &str, &str)], wrap: (usize, &str, f64), pitch: f64| {
            let mut gl = Vec::new();
            let mut y = 50.0;
            for (i, (n, name, a, b)) in rows.iter().enumerate() {
                gl.extend(set(n, 20.0, y));
                gl.extend(set(name, 60.0, y));
                gl.extend(set(a, 200.0, y));
                gl.extend(set(b, 260.0, y));
                if i == wrap.0 {
                    gl.extend(set(wrap.1, 60.0, y + wrap.2));
                    y += wrap.2;
                }
                y += pitch;
            }
            gl
        };
        let region = BBox {
            x0: 10.0,
            y0: 36.0,
            x1: 300.0,
            y1: 160.0,
        };
        let coded = table(
            &[
                ("sea", "Agona", "118", "32"),
                ("seg", "Gallinarum Pullorum", "117", "32"),
                ("seh", "Heidelberg", "116", "31"),
                ("see", "Newport", "118", "32"),
            ],
            (1, "RKS5078", 8.0),
            12.0,
        );
        let grids = read(&lines(&coded), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].rows(), 4, "{grids:?}");
        let texts = grids[0].cell_texts(&coded);
        assert!(
            texts.iter().any(|t| t == "Gallinarum Pullorum RKS5078"),
            "{texts:?}"
        );
        let qualified = table(
            &[
                ("A", "Carbamate", "2", "2.772"),
                ("Co", "Uracil", "1", "2.210"),
                ("N", "Orotate", "2", "2.182"),
                ("C", "Melibiose", "1", "2.092"),
            ],
            (1, "(extracellular)", 12.0),
            12.0,
        );
        let grids = read(&lines(&qualified), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].rows(), 4, "{grids:?}");
        let texts = grids[0].cell_texts(&qualified);
        assert!(
            texts.iter().any(|t| t == "Uracil (extracellular)"),
            "{texts:?}"
        );
        // A list's enumerator in brackets starts an item of its own.
        let chunk = |t: &str| lines(&set(t, 60.0, 50.0))[0].chunks[0].clone();
        assert!(qualifies(&chunk("Uracil"), &chunk("(extracellular)")));
        for item in ["(a) Glycerol", "(iv) Glycerol", "(S)-Dihydroorotate"] {
            assert!(!qualifies(&chunk("Uracil"), &chunk(item)), "{item}");
        }
    }

    #[test]
    fn a_tables_row_lines_hold_its_rows_and_gridlines_do_not() {
        // Five lines 15pt apart: a row of text between each pair.
        let ys = [40.0, 55.0, 70.0, 85.0, 100.0];
        let region = BBox {
            x0: 15.0,
            y0: 40.0,
            x1: 260.0,
            y1: 100.0,
        };
        let mut gl = Vec::new();
        for (i, w) in ys.windows(2).enumerate() {
            gl.extend(set(&format!("Row {i}"), 20.0, w[1] - 4.0));
            gl.extend(set(&format!("{}.5", 10 + i), 200.0, w[1] - 4.0));
        }
        assert!(bands_hold_text(&lines(&gl), region, &ys));
        // One blank band in four still holds the table's rows.
        let three: Vec<Glyph> = gl.iter().filter(|g| g.origin.1 < 90.0).cloned().collect();
        assert!(bands_hold_text(&lines(&three), region, &ys));
        // A chart's gridlines with a legend set in one band, and its axis
        // labels at the lines' left, outside them.
        let mut chart = set("Projections 18", 120.0, 51.0);
        for &y in &ys {
            chart.extend(set(&format!("{}", y as i32), 0.0, y + 3.0));
        }
        assert!(!bands_hold_text(&lines(&chart), region, &ys));
    }

    #[test]
    fn a_stacks_labels_are_not_under_the_next_tables_rules() {
        // Two tables side by side, each ruled under its rows across its own
        // width: codes and their names on the left, figures on the right.
        let rule = |x0: f64, x1: f64, y: f64| Rule {
            bbox: BBox {
                x0,
                y0: y,
                x1,
                y1: y + 0.5,
            },
            orientation: crate::rule::Orientation::Horizontal,
            page: 0,
        };
        let mut gl = Vec::new();
        let mut left_rules = Vec::new();
        let mut right_rules = Vec::new();
        for (i, y) in [50.0, 64.0, 78.0, 92.0, 106.0].into_iter().enumerate() {
            gl.extend(set(&format!("{}", 10 + i), 20.0, y));
            gl.extend(set(&format!("Item {i}"), 190.0, y));
            gl.extend(set(&format!("{}.5", 30 + i), 310.0, y));
            gl.extend(set(&format!("{}.0", 60 + i), 380.0, y));
            left_rules.push(rule(15.0, 250.0, y + 3.0));
            right_rules.push(rule(295.0, 455.0, y + 3.0));
        }
        let ls = lines(&gl);
        let region = BBox {
            x0: 295.0,
            y0: 40.0,
            x1: 455.0,
            y1: 110.0,
        };
        let both: Vec<Rule> = left_rules.iter().chain(&right_rules).copied().collect();
        // Read as any region is, the left table's names are taken in as
        // the labels of the right one's figures.
        let any = read(&ls, &both, region, 0);
        assert!(any.iter().any(|g| g.bbox.x0 < 250.0), "got {any:?}");
        // Read as a stack, they stand under the left table's own rules.
        let stack = read_ruled_stack(&ls, &both, region, 0);
        assert!(stack.iter().all(|g| g.bbox.x0 > 290.0), "got {stack:?}");
        // Labels under no other table's rules are still taken in.
        let open = read_ruled_stack(&ls, &right_rules, region, 0);
        assert!(open.iter().any(|g| g.bbox.x0 < 250.0), "got {open:?}");
    }

    #[test]
    fn prose_across_the_gutter_is_no_label_column() {
        // Figures with their labels in the page's right column, the left
        // column's prose running on beside them a gutter away (40pt, inside
        // the reach for a further column of labels), no rule between.
        let prose = [
            "credit risk is the risk that a party",
            "would incur a loss as a result of",
            "nonperformance by counterparties of",
            "their contractual obligations and the",
            "continued volatility in the markets",
        ];
        let labels = [
            "Revenues",
            "Operations",
            "Depreciation",
            "Income taxes",
            "Other",
        ];
        let row = |gl: &mut Vec<Glyph>, i: usize, l: &str| {
            let y = 50.0 + 12.0 * i as f64;
            gl.extend(set(l, 250.0, y));
            gl.extend(set(&format!("{}", 30 + i), 340.0, y));
            gl.extend(set(&format!("({})", 5 + i), 380.0, y));
        };
        let mut gl = Vec::new();
        for (i, (p, l)) in prose.iter().zip(labels).enumerate() {
            gl.extend(set(p, 20.0, 50.0 + 12.0 * i as f64));
            row(&mut gl, i, l);
        }
        let region = BBox {
            x0: 335.0,
            y0: 40.0,
            x1: 410.0,
            y1: 110.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert!(!grids.is_empty());
        assert!(grids.iter().all(|g| g.bbox.x0 > 200.0), "{grids:?}");
        // A column of codes beside their descriptions, each line its own,
        // is still taken in.
        let mut coded = Vec::new();
        for (i, (code, l)) in ["REV", "OPS", "DEP", "TAX", "OTH"]
            .iter()
            .zip(labels)
            .enumerate()
        {
            coded.extend(set(code, 200.0, 50.0 + 12.0 * i as f64));
            row(&mut coded, i, l);
        }
        let grids = read(&lines(&coded), &[], region, 0);
        assert!(grids.iter().any(|g| g.bbox.x0 < 210.0), "{grids:?}");
    }

    #[test]
    fn a_label_set_close_to_its_first_figure_keeps_its_row() {
        // Labels at the margin, three columns of figures. One label, a long
        // code, runs to a word space from its first figure, and the two read
        // as one chunk across the gutter; its other figures stand in the
        // columns after.
        let mut gl = Vec::new();
        let rows = [
            "Alpha", "Beta", "Delta", "Epsilon", "Zeta", "", "Eta", "Theta", "Iota", "Kappa",
            "Lambda",
        ];
        for (i, label) in rows.iter().enumerate() {
            let y = 50.0 + 12.0 * i as f64;
            if label.is_empty() {
                // `15` starts at 100, the first figure column's edge.
                gl.extend(set("GAMMA4400551 15", 100.0 - 5.5 * 13.0, y));
            } else {
                gl.extend(set(label, 12.0, y));
                gl.extend(set(&format!("{}", 10 + i), 100.0, y));
            }
            gl.extend(set(&format!("{}", 30 + i), 140.0, y));
            gl.extend(set(&format!("{}", 50 + i), 180.0, y));
        }
        let region = BBox {
            x0: 95.0,
            y0: 40.0,
            x1: 200.0,
            y1: 185.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].rows(), 11, "{grids:?}");
        let texts = grids[0].cell_texts(&gl);
        assert!(texts.iter().any(|t| t == "GAMMA4400551"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "15"), "{texts:?}");
    }

    /// A table of three groups, a size and its colour set once over three
    /// volumes, each with its error; `ruled` rules each group off, and
    /// otherwise only the header and the foot are ruled.
    fn grouped(ruled: bool) -> Vec<Grid> {
        let mut gl = Vec::new();
        for (t, x) in [
            ("Size", 20.0),
            ("Colour", 80.0),
            ("Volume", 160.0),
            ("Error", 220.0),
        ] {
            gl.extend(set(t, x, 50.0));
        }
        let rule = |y: f64| Rule {
            bbox: BBox {
                x0: 15.0,
                y0: y,
                x1: 260.0,
                y1: y + 0.5,
            },
            orientation: crate::rule::Orientation::Horizontal,
            page: 0,
        };
        let mut rules = vec![rule(55.0)];
        for (g, (size, colour)) in [("Small", "white"), ("Medium", "blue"), ("Large", "red")]
            .into_iter()
            .enumerate()
        {
            let top = 66.0 + 40.0 * g as f64;
            gl.extend(set(size, 20.0, top));
            gl.extend(set(colour, 80.0, top));
            for (i, y) in [top, top + 12.0, top + 24.0].into_iter().enumerate() {
                gl.extend(set(&format!("{}", (g + 1) * 10 + i), 160.0, y));
                gl.extend(set(&format!("{}.5", 9 - i), 220.0, y));
            }
            if ruled || g == 2 {
                rules.push(rule(top + 27.0));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 30.0,
            x1: 270.0,
            y1: 190.0,
        };
        read(&lines(&gl), &rules, region, 0)
    }

    #[test]
    fn group_labels_span_the_columns_their_underlines_run_under() {
        // Two groups of three years, each label narrower than one column
        // and set over its group's middle, each underlined a column at a
        // time, the pieces meeting end to end and the groups' runs parted.
        let piece = |x0: f64, x1: f64| Rule {
            bbox: BBox {
                x0,
                y0: 53.0,
                x1,
                y1: 53.5,
            },
            orientation: crate::rule::Orientation::Horizontal,
            page: 0,
        };
        let rules = vec![
            piece(115.0, 147.0),
            piece(147.0, 197.0),
            piece(197.0, 247.0),
            piece(275.0, 307.0),
            piece(307.0, 357.0),
            piece(357.0, 407.0),
        ];
        let years = [120.0, 170.0, 220.0, 280.0, 330.0, 380.0];
        let mut gl = set("Sales", 168.0, 50.0);
        gl.extend(set("Assets", 326.0, 50.0));
        for (x, y) in years
            .iter()
            .zip(["2016", "2015", "2014", "2016", "2015", "2014"])
        {
            gl.extend(set(y, *x, 64.0));
        }
        for (i, label) in ["North", "South", "Total"].into_iter().enumerate() {
            let base = 80.0 + 12.0 * i as f64;
            gl.extend(set(label, 20.0, base));
            for x in years {
                gl.extend(set("1,234", x - 3.0, base));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 38.0,
            x1: 420.0,
            y1: 110.0,
        };
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let lay = grids[0].layout.as_deref().expect("read from its text");
        assert!(lay.spans.contains(&(0, 1, 4)), "{:?}", lay.spans);
        assert!(lay.spans.contains(&(0, 4, 7)), "{:?}", lay.spans);
    }

    #[test]
    fn a_row_ruled_off_as_its_neighbours_are_stays_whatever_its_value_says() {
        // Dimensions ruled under every row: lengths and weights, and a
        // package size that is no figure.
        let rule = |y: f64| Rule {
            bbox: BBox {
                x0: 15.0,
                y0: y,
                x1: 260.0,
                y1: y + 0.5,
            },
            orientation: crate::rule::Orientation::Horizontal,
            page: 0,
        };
        let mut gl = Vec::new();
        let mut rules = vec![rule(38.0)];
        for (i, (label, value)) in [
            ("Length", "221 mm"),
            ("Weight", "190 g"),
            ("Packaging", "31 cm x 10 cm x 15 cm"),
            ("Shipping", "388 g"),
        ]
        .into_iter()
        .enumerate()
        {
            let base = 50.0 + 13.0 * i as f64;
            gl.extend(set(label, 20.0, base));
            gl.extend(set(value, 120.0, base));
            rules.push(rule(base + 3.0));
        }
        let region = BBox {
            x0: 10.0,
            y0: 36.0,
            x1: 270.0,
            y1: 95.0,
        };
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].rows(), 4, "{grids:?}");
    }

    #[test]
    fn a_reading_that_merges_drawn_columns_is_told() {
        // Three years' figures a word space apart: read from the text alone,
        // one column.
        let rows = [
            ("Reported", ["4,137", "3,610", "3,547"]),
            ("Related", ["(951)", "(281)", "(751)"]),
            ("Charges", ["(110)", "(125)", "(116)"]),
            ("Adjusted", ["3,944", "3,510", "3,356"]),
        ];
        let mut gl = Vec::new();
        for (i, (label, values)) in rows.iter().enumerate() {
            let base = 50.0 + 13.0 * i as f64;
            gl.extend(set(label, 20.0, base));
            for (k, v) in values.iter().enumerate() {
                gl.extend(set(v, 120.0 + 30.0 * k as f64, base));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 36.0,
            x1: 230.0,
            y1: 95.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let everywhere = BBox {
            x0: 0.0,
            y0: 0.0,
            x1: 300.0,
            y1: 200.0,
        };
        // Edges drawn between the years: the reading merges them.
        assert!(merges_drawn_columns(
            &grids[0],
            &[148.5, 178.5],
            &everywhere,
            &gl
        ));
        // An edge between the labels and the figures parts no cell.
        assert!(!merges_drawn_columns(&grids[0], &[100.0], &everywhere, &gl));
        // An edge through the figures' glyphs is no column's.
        assert!(!merges_drawn_columns(&grids[0], &[132.0], &everywhere, &gl));
        // A stack's edges say nothing of rows outside it.
        let elsewhere = BBox {
            x0: 0.0,
            y0: 100.0,
            x1: 300.0,
            y1: 200.0,
        };
        assert!(!merges_drawn_columns(
            &grids[0],
            &[148.5, 178.5],
            &elsewhere,
            &gl
        ));
    }

    #[test]
    fn a_value_set_once_over_a_ruled_group_spans_it() {
        let grids = grouped(true);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let lay = grids[0].layout.as_deref().unwrap();
        let mut downs = lay.downs.clone();
        downs.sort();
        assert_eq!(
            downs,
            [
                (1, 0, 4),
                (1, 1, 4),
                (4, 0, 7),
                (4, 1, 7),
                (7, 0, 10),
                (7, 1, 10)
            ]
        );
        // Ruled only under the header and at the foot, it is one group, and
        // its empty cells are values missing, not spans.
        let grids = grouped(false);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert!(grids[0].layout.as_deref().unwrap().downs.is_empty());
    }

    #[test]
    fn a_sign_set_after_its_figure_stays_with_it() {
        // `4,85 €` then `19,40 €`: the last sign prices nothing after it,
        // so the line sets its signs after its figures.
        let mut gl = set("4", 100.0, 50.0);
        gl.extend(set("4,85", 160.0, 50.0));
        gl.extend(set("€", 185.0, 50.0));
        gl.extend(set("19,40", 240.0, 50.0));
        gl.extend(set("€", 270.5, 50.0));
        assert_eq!(chunks(&gl), ["4", "4,85 €", "19,40 €"]);
        // Before a bare quantity as well.
        let mut gl = set("4,85", 100.0, 50.0);
        gl.extend(set("€", 125.0, 50.0));
        gl.extend(set("4", 180.0, 50.0));
        gl.extend(set("19,40", 240.0, 50.0));
        gl.extend(set("€", 270.5, 50.0));
        assert_eq!(chunks(&gl), ["4,85 €", "4", "19,40 €"]);
    }

    /// `text` from `x` on baseline `y` at 10pt: figures 5pt a character, a
    /// word space a quarter of the size, spaces drawn as outline-less glyphs.
    fn set_figures(text: &str, x: f64, y: f64) -> Vec<Glyph> {
        let mut cx = x;
        text.chars()
            .map(|ch| {
                let w = if ch == ' ' { 2.5 } else { 5.0 };
                let g = Glyph {
                    text: ch.to_string(),
                    bbox: (ch != ' ').then_some(BBox {
                        x0: cx + 0.3,
                        y0: y - 7.0,
                        x1: cx + 4.7,
                        y1: y,
                    }),
                    page: 0,
                    origin: (cx, y),
                    rotation_deg: 0.0,
                    font_size: 10.0,
                    weight: None,
                    italic: false,
                    advance: Some(w),
                    draw_index: 0,
                    ocr: None,
                };
                cx += w;
                g
            })
            .collect()
    }

    #[test]
    fn a_number_grouped_in_threes_by_spaces_is_one_figure() {
        // Digits in groups of three parted by a space (SI Brochure §5.4.4,
        // ISO 80000-1 §7.3.1), beside a figure set a column apart.
        let mut gl = set_figures("29 140", 100.0, 50.0);
        gl.extend(set_figures("320", 160.0, 50.0));
        assert_eq!(chunks(&gl), ["29 140", "320"]);
        let mut gl = set_figures("1 913.3", 100.0, 50.0);
        gl.extend(set_figures("9.0", 160.0, 50.0));
        assert_eq!(chunks(&gl), ["1 913.3", "9.0"]);
        assert_eq!(
            chunks(&set_figures("−12 500 000", 100.0, 50.0)),
            ["−12 500 000"]
        );
    }

    #[test]
    fn figures_a_space_apart_stay_apart_unless_grouped() {
        // Set apart by position alone, no space drawn between: two values.
        let mut gl = set_figures("29", 100.0, 50.0);
        gl.extend(set_figures("140", 112.5, 50.0));
        assert_eq!(chunks(&gl), ["29", "140"]);
        // Groups read among words: a code, no number.
        assert_eq!(
            chunks(&set_figures("DL 800 830", 100.0, 50.0)),
            ["DL 800", "830"]
        );
        // Groups not of three, a first group with a decimal part or opening
        // on a zero: no grouping.
        assert_eq!(chunks(&set_figures("29 1400", 100.0, 50.0)), ["29", "1400"]);
        assert_eq!(
            chunks(&set_figures("12.5 345", 100.0, 50.0)),
            ["12.5", "345"]
        );
        assert_eq!(chunks(&set_figures("0 345", 100.0, 50.0)), ["0", "345"]);
        // A space wider than half the size: two values.
        let mut gl = set_figures("29 ", 100.0, 50.0);
        gl.extend(set_figures("140", 118.0, 50.0));
        assert_eq!(chunks(&gl), ["29", "140"]);
    }

    #[test]
    fn a_grouped_number_keeps_its_row_from_reading_as_an_axis() {
        // `5 647` is one figure: the row's other figures, in even steps
        // (`-7 27 61`), make no chart's scale.
        let mut gl = Vec::new();
        for (i, (label, values)) in [
            ("Exports", ["43", "-6", "34", "-24"]),
            ("Imports", ["5 647", "-7", "27", "61"]),
        ]
        .iter()
        .enumerate()
        {
            let base = 50.0 + 13.0 * i as f64;
            gl.extend(set(label, 20.0, base));
            for (k, v) in values.iter().enumerate() {
                let w: f64 = v.chars().map(|c| if c == ' ' { 2.5 } else { 5.0 }).sum();
                gl.extend(set_figures(v, 150.0 + 50.0 * k as f64 - w, base));
            }
        }
        let region = BBox {
            x0: 10.0,
            y0: 36.0,
            x1: 320.0,
            y1: 70.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].cols(), 5, "{grids:?}");
    }

    /// `text` from `x` on baseline `y` at `size`, each character 0.55 of the
    /// size, as a scan's text layer sets each word at a size of its own.
    fn set_sized(text: &str, x: f64, y: f64, size: f64) -> Vec<Glyph> {
        text.chars()
            .enumerate()
            .map(|(i, ch)| {
                let cx = x + 0.55 * size * i as f64;
                Glyph {
                    text: ch.to_string(),
                    bbox: (ch != ' ').then_some(BBox {
                        x0: cx,
                        y0: y - 0.7 * size,
                        x1: cx + 0.5 * size,
                        y1: y,
                    }),
                    page: 0,
                    origin: (cx, y),
                    rotation_deg: 0.0,
                    font_size: size as f32,
                    weight: None,
                    italic: false,
                    advance: Some(0.55 * size),
                    draw_index: 0,
                    ocr: None,
                }
            })
            .collect()
    }

    /// A row of a scan's text layer: a note's mark run into its figure
    /// (`'10`), raised 4.6pt and set at 12pt, then the row's words on one
    /// baseline at sizes of their own; `mark` and `last` replace the mark
    /// and the row's last two figures.
    fn marked_row(mark: &str, last: (&str, f64, f64)) -> Vec<Glyph> {
        let mut gl = set_sized("Beryllium", 20.0, 50.5, 10.0);
        gl.extend(set_sized(mark, 100.0, 46.0, 12.0));
        gl.extend(set_sized("200", 150.0, 50.6, 10.0));
        gl.extend(set_sized("2", last.1, last.2, 8.6));
        gl.extend(set_sized(last.0, last.1 + 40.0, last.2, 9.7));
        gl
    }

    #[test]
    fn a_line_parted_from_a_raised_mark_rejoins_it() {
        // `2` at 8.6pt falls outside the mark's reach by its own size (4.6pt
        // under it, past 4.3) and opened a line of its own, `10,000` with it.
        let gl = marked_row("'10", ("10,000", 200.0, 50.6));
        let ls = lines(&gl);
        assert_eq!(ls.len(), 1, "{ls:?}");
        let texts: Vec<&str> = ls[0].chunks.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["Beryllium", "'10", "200", "2", "10,000"]);
    }

    #[test]
    fn a_value_cut_at_its_plus_minus_is_read_whole() {
        let read = |parts: &[(&str, f64, f64)]| -> Vec<Vec<String>> {
            let mut gl = Vec::new();
            for &(text, x, y) in parts {
                gl.extend(set_sized(text, x, y, 10.0));
            }
            let ls = lines(&gl);
            join_deviations(&ls, |_| true)
                .unwrap_or(ls)
                .iter()
                .map(|l| l.chunks.iter().map(|c| c.text.clone()).collect())
                .collect()
        };
        // The row's label centred between the value's two lines.
        assert_eq!(
            read(&[
                ("99.7 ±", 100.0, 50.0),
                ("98.2 ±", 200.0, 50.0),
                ("1", 20.0, 56.0),
                ("1.3", 107.0, 62.0),
                ("1.2", 207.0, 62.0),
            ]),
            [["1", "99.7 ± 1.3", "98.2 ± 1.2"]]
        );
        // The label on the value's first line; with a line between the two
        // as well, the row is still the label's.
        assert_eq!(
            read(&[
                ("Surface", 20.0, 50.0),
                ("0.1 ±", 100.0, 50.0),
                ("0.3", 100.0, 62.0),
            ]),
            [["Surface", "0.1 ± 0.3"]]
        );
        assert_eq!(
            read(&[
                ("Surface", 20.0, 50.0),
                ("0.1 ±", 100.0, 50.0),
                ("ND", 200.0, 56.0),
                ("0.3", 100.0, 62.0),
            ])[0],
            ["Surface", "0.1 ± 0.3"]
        );
        // Plain numbers in the columns beside it, on the value's line.
        assert_eq!(
            read(&[
                ("Row 1", 20.0, 50.0),
                ("99.7 ±", 100.0, 50.0),
                ("12", 200.0, 50.0),
                ("0.05", 260.0, 50.0),
                ("1.3", 107.0, 62.0),
            ]),
            [["Row 1", "99.7 ± 1.3", "12", "0.05"]]
        );
        // The next row's value under it, whole or cut as it is, is no
        // deviation; nor is a number past the cell's own leading, one in
        // the column beside it, or a note's `1.`.
        for (text, x, y) in [
            ("98.2 ± 1.2", 100.0, 62.0),
            ("98.2 ±", 100.0, 62.0),
            ("1.3", 100.0, 80.0),
            ("1.3", 180.0, 62.0),
            ("1.", 107.0, 62.0),
        ] {
            assert_eq!(read(&[("99.7 ±", 100.0, 50.0), (text, x, y)]).len(), 2);
        }
        // Values, signs and deviations in columns of their own: the number
        // under a value is the next row's.
        for beside in ["0.04", "0.04 mg/kg", "0.04 (a)"] {
            assert_eq!(
                read(&[
                    ("Lead", 20.0, 50.0),
                    ("0.21 ±", 100.0, 50.0),
                    (beside, 160.0, 50.0),
                    ("Zinc", 20.0, 62.0),
                    ("1.35", 100.0, 62.0),
                    ("0.12", 160.0, 62.0),
                ]),
                [["Lead", "0.21 ±", beside], ["Zinc", "1.35", "0.12"]]
            );
        }
        assert_eq!(
            read(&[
                ("5.12 ±", 100.0, 50.0),
                ("14.7", 100.0, 62.0),
                ("±", 140.0, 62.0),
                ("0.6", 160.0, 62.0),
            ]),
            [vec!["5.12 ±"], vec!["14.7", "±", "0.6"]]
        );
        // A row with a label of its own, and no deviation beside its value.
        assert_eq!(
            read(&[
                ("Lead", 20.0, 50.0),
                ("0.21 ±", 100.0, 50.0),
                ("Zinc", 20.0, 62.0),
                ("1.35", 100.0, 62.0),
            ])
            .len(),
            2
        );
        // A label that wraps too, the row's other values centred beside it.
        assert_eq!(
            read(&[
                ("Vitamin", 20.0, 50.0),
                ("5200 ±", 200.0, 50.0),
                ("5080", 120.0, 56.0),
                ("tablets", 20.0, 62.0),
                ("310", 205.0, 62.0),
            ]),
            [vec!["Vitamin"], vec!["5080", "5200 ± 310"], vec!["tablets"]]
        );
        // A label and its value in one chunk: a number under the label is
        // not under the value.
        assert_eq!(
            read(&[("Row1 99.7 ±", 20.0, 50.0), ("2", 24.0, 62.0)]).len(),
            2
        );
        assert_eq!(
            read(&[("Row1 99.7 ±", 20.0, 50.0), ("1.3", 57.0, 62.0)]),
            [["Row1 99.7 ± 1.3"]]
        );
    }

    #[test]
    fn a_cut_value_is_joined_in_its_own_table_only() {
        // A table in the page's left column, prose in the right one, its
        // lines between the table's and level with them.
        let mut gl = Vec::new();
        for (i, label) in ["Surface", "Core", "Edge"].into_iter().enumerate() {
            let y = 50.0 + 30.0 * i as f64;
            gl.extend(set_sized(label, 20.0, y, 10.0));
            gl.extend(set_sized("12.5", 80.0, y, 10.0));
            for x in [130.0, 190.0] {
                gl.extend(set_sized(&format!("{i}.5 ±"), x, y, 10.0));
                gl.extend(set_sized("0.3", x, y + 12.0, 10.0));
            }
            gl.extend(set_sized("the samples were", 320.0, y + 6.0, 10.0));
            gl.extend(set_sized("kept 12 days", 320.0, y + 12.0, 10.0));
        }
        let region = BBox {
            x0: 15.0,
            y0: 40.0,
            x1: 240.0,
            y1: 125.0,
        };
        let grids = read(&lines(&gl), &[], region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].rows(), 3, "{grids:?}");
        assert_eq!(
            grids[0].cell_texts(&gl),
            [
                "Surface",
                "12.5",
                "0.5 ± 0.3",
                "0.5 ± 0.3",
                "Core",
                "12.5",
                "1.5 ± 0.3",
                "1.5 ± 0.3",
                "Edge",
                "12.5",
                "2.5 ± 0.3",
                "2.5 ± 0.3"
            ]
        );
    }

    #[test]
    fn text_that_names_a_column_is_no_value() {
        for t in [
            "Day 0",
            "U11",
            "T1 (*)",
            "Mw (kDa *)",
            "% RSD",
            "% GDP",
            "95% CI",
            "(%)",
            "n",
            "2024",
            "n = 59",
            "L2 (10.3)",
        ] {
            assert!(names_a_column(t), "{t}");
        }
        for t in [
            "6962", "12 mg", "ND", "n/a", "GBP 3.29", "y = 5.2x", "+0.4", "(3.2 m)", "—",
        ] {
            assert!(!names_a_column(t), "{t}");
        }
        // A share is no amount in the currency its letters are a code for.
        assert!(!is_figure("% RSD"));
        assert!(is_figure("RSD 120") && is_figure("120 RSD"));
    }

    /// The header's rows of the one table read from `parts`, each cell's text
    /// with the columns it spans, and the first body row's cells.
    fn head_and_first(
        parts: &[(&str, f64, f64)],
        rules: &[(f64, f64, f64)],
        region: BBox,
    ) -> (usize, Vec<String>, Vec<(usize, usize, usize)>) {
        let mut gl = Vec::new();
        for &(text, x, y) in parts {
            gl.extend(set_sized(text, x, y, 10.0));
        }
        let rules: Vec<Rule> = rules
            .iter()
            .map(|&(x0, x1, y)| Rule {
                bbox: BBox {
                    x0,
                    y0: y,
                    x1,
                    y1: y + 0.5,
                },
                orientation: Orientation::Horizontal,
                page: 0,
            })
            .collect();
        let grids = read(&lines(&gl), &rules, region, 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let layout = grids[0].layout.as_deref().unwrap();
        (
            layout.header_rows,
            grids[0].cell_texts(&gl),
            layout.spans.clone(),
        )
    }

    #[test]
    fn a_line_of_coded_names_is_the_headers() {
        // Two groups over names that hold digits or a share's sign, the
        // stub's head centred beside the two lines.
        let region = BBox {
            x0: 15.0,
            y0: 30.0,
            x1: 420.0,
            y1: 110.0,
        };
        let mut parts = vec![
            ("First fit method", 100.0, 40.0),
            ("Second fit method", 260.0, 40.0),
            ("Strain", 20.0, 47.0),
            ("Mw 1", 100.0, 54.0),
            ("% RSD", 170.0, 54.0),
            ("Mw 2", 260.0, 54.0),
            ("% RSD", 330.0, 54.0),
        ];
        for (i, y) in [70.0, 84.0, 98.0].into_iter().enumerate() {
            for (t, x) in [
                (["A", "B", "C"][i], 20.0),
                ("6120", 100.0),
                ("1.25", 170.0),
                ("6340", 260.0),
                ("1.75", 330.0),
            ] {
                parts.push((t, x, y));
            }
        }
        let (rows, texts, spans) = head_and_first(&parts, &[], region);
        assert_eq!(rows, 2, "{texts:?}");
        let joined = texts.join("|");
        assert!(
            joined.contains("Mw 1|% RSD|Mw 2|% RSD|A|6120|1.25"),
            "{joined}"
        );
        assert!(
            spans.contains(&(0, 1, 3)) && spans.contains(&(0, 3, 5)),
            "{spans:?}"
        );
    }

    #[test]
    fn a_header_ends_at_the_first_rule_across_the_table() {
        // A group's unit reads as a figure (`(100 mg/10 mL)`), over the
        // groups' own rule, the names under it and the rule across the table.
        // The region is the rows of figures.
        let region = BBox {
            x0: 167.0,
            y0: 109.0,
            x1: 559.0,
            y1: 140.0,
        };
        let mut parts = vec![
            ("Actual amount", 270.0, 75.0),
            ("Share of the first amount", 393.0, 75.0),
            ("Bottle", 192.0, 88.0),
            ("(100 mg/10 mL)", 268.0, 88.0),
            ("left", 454.0, 88.0),
            ("Day 0", 293.0, 104.0),
            ("Day 7", 399.0, 104.0),
            ("Day 21", 494.0, 104.0),
        ];
        for (i, y) in [117.5, 128.5, 139.5].into_iter().enumerate() {
            for (t, x) in [
                (["A", "B", "C"][i], 205.0),
                ("100.1 ± 1.5", 280.0),
                ("97.5 ± 1.5", 388.0),
                ("85.5 ± 1.5", 486.0),
            ] {
                parts.push((t, x, y));
            }
        }
        let rules = [
            (167.0, 559.0, 63.9),
            (251.0, 559.0, 90.8),
            (167.0, 559.0, 106.6),
            (167.0, 559.0, 144.5),
        ];
        let (rows, texts, spans) = head_and_first(&parts, &rules, region);
        let joined = texts.join("|");
        assert_eq!(rows, 2, "{joined}");
        assert!(
            joined.starts_with("Bottle|Actual amount (100 mg/10 mL)|Share of"),
            "{joined}"
        );
        assert!(spans.contains(&(0, 2, 4)), "{spans:?}");
        assert!(
            joined.contains("Day 0|Day 7|Day 21|A|100.1 ± 1.5"),
            "{joined}"
        );
    }

    #[test]
    fn groups_are_named_over_names_that_repeat() {
        let cols = [
            (20.0, 90.0),
            (120.0, 150.0),
            (180.0, 210.0),
            (260.0, 290.0),
            (320.0, 350.0),
        ];
        let line = |parts: &[(&str, f64)]| {
            let mut gl = Vec::new();
            for &(t, x) in parts {
                gl.extend(set_sized(t, x, 50.0, 10.0));
            }
            lines(&gl).remove(0)
        };
        let names = line(&[
            ("Analyte", 20.0),
            ("ng/kg", 120.0),
            ("% RSD", 180.0),
            ("ng/kg", 260.0),
            ("% RSD", 320.0),
        ]);
        let groups = line(&[("Method A", 143.0), ("Method B", 283.0)]);
        let named = groups_named(&cols, &groups, &names).unwrap();
        assert_eq!((named[0].1, named[0].2), (120.0, 210.0));
        assert_eq!((named[1].1, named[1].2), (260.0, 350.0));
        // Off its columns, or over names that do not repeat, a label says
        // nothing of which it names.
        let off = line(&[("Method A", 105.0), ("Method B", 283.0)]);
        assert!(groups_named(&cols, &off, &names).is_none());
        let other = line(&[
            ("Analyte", 20.0),
            ("ng/kg", 120.0),
            ("% RSD", 180.0),
            ("Range", 260.0),
            ("Bias", 320.0),
        ]);
        assert!(groups_named(&cols, &groups, &other).is_none());
    }

    /// The line of `labels` over two groups of two names, 60 points a column
    /// from 120, and the names' line. `stub`: what the labels' line holds in
    /// the stub.
    fn over_two_groups(stub: &str, labels: [(&str, f64); 2], names: [&str; 4]) -> bool {
        let cols = [
            (20.0, 90.0),
            (120.0, 150.0),
            (180.0, 210.0),
            (260.0, 290.0),
            (320.0, 350.0),
        ];
        let line = |parts: Vec<(&str, f64)>| {
            let mut gl = Vec::new();
            for (t, x) in parts.into_iter().filter(|p| !p.0.is_empty()) {
                gl.extend(set_sized(t, x, 50.0, 10.0));
            }
            lines(&gl).remove(0)
        };
        let [a, b, c, d] = names;
        figures_over_groups(
            &cols,
            &line(vec![(stub, 20.0), labels[0], labels[1]]),
            &line(vec![
                ("Run", 20.0),
                (a, 120.0),
                (b, 180.0),
                (c, 260.0),
                (d, 320.0),
            ]),
        )
    }

    #[test]
    fn figures_centred_over_names_that_repeat_are_labels() {
        let names = ["Low", "High", "Low", "High"];
        for labels in [
            [("40%", 150.0), ("65%", 290.0)],
            [("31.03.2031", 136.0), ("31.03.2032", 276.0)],
            [("10–20 ms", 142.0), ("20–30 ms", 282.0)],
            [("(n = 85)", 142.0), ("(n = 85)", 282.0)],
        ] {
            assert!(over_two_groups("", labels, names), "{labels:?}");
            assert!(over_two_groups("Dose", labels, names), "{labels:?}");
        }
    }

    #[test]
    fn other_figures_over_names_are_no_groups_labels() {
        let shares = [("40%", 150.0), ("65%", 290.0)];
        let names = ["Low", "High", "Low", "High"];
        // Each over one name of its pair.
        let off = [("40%", 122.0), ("65%", 262.0)];
        assert!(!over_two_groups("", off, names));
        // Names that do not repeat, or are figures themselves.
        assert!(!over_two_groups(
            "",
            shares,
            ["Low", "High", "Mean", "Bias"]
        ));
        assert!(!over_two_groups("", shares, ["1.2", "3.4", "1.2", "3.4"]));
        // The first line of a name, repeated as the names are.
        let wrapped = [("11–20", 146.0), ("11–20", 286.0)];
        assert!(!over_two_groups("", wrapped, names));
        // Beside the end of the text over the table.
        assert!(!over_two_groups("as before", shares, names));
    }

    /// A block of three rounds under pairs of names and a line of figures;
    /// with `means`, two such blocks without that line, the first ending in a
    /// row of one mean a pair. `ruled`: a rule under each line, and a
    /// section's title over the rounds.
    fn under_shares(means: bool, ruled: bool) -> Vec<Vec<String>> {
        let mut gl = Vec::new();
        let mut row = |y: f64, cells: &[(&str, f64)]| {
            for (t, x) in cells {
                gl.extend(set(t, *x, y));
            }
        };
        let names = [
            ("Round", 20.0),
            ("A", 130.0),
            ("B", 180.0),
            ("A", 260.0),
            ("B", 310.0),
        ];
        let rounds = [
            ("0.61", 124.0),
            ("0.58", 174.0),
            ("1.13", 254.0),
            ("1.09", 304.0),
        ];
        let mut y = 40.0;
        let top = y;
        if !means {
            row(y, &[("Share", 20.0), ("40%", 149.0), ("65%", 279.0)]);
            y += 16.0;
        }
        for block in 0..=usize::from(means) {
            row(y, &names);
            if ruled {
                y += 16.0;
                row(y, &[("Observed", 20.0)]);
            }
            for r in ["1", "2", "3"] {
                y += 16.0;
                row(y, &[(r, 20.0)]);
                row(y, &rounds);
            }
            y += 16.0;
            if means && block == 0 {
                row(y, &[("Mean", 20.0), ("0.595", 146.0), ("1.110", 276.0)]);
                y += 16.0;
            }
        }
        // Under every line but the first, as a statement is ruled, the title
        // of its first section too.
        let rules: Vec<Rule> = (1..4)
            .filter(|_| ruled)
            .map(|k| across(10.0, 340.0, top + 4.0 + 16.0 * k as f64))
            .collect();
        let region = BBox {
            x0: 10.0,
            y0: 30.0,
            x1: 340.0,
            y1: y - 8.0,
        };
        read(&lines(&gl), &rules, region, 0)
            .iter()
            .map(|g| rows_of(g, &gl))
            .collect()
    }

    #[test]
    fn a_line_of_shares_over_the_names_is_the_tables_heading() {
        for ruled in [false, true] {
            let grids = under_shares(false, ruled);
            assert_eq!(grids.len(), 1, "{grids:?}");
            assert!(grids[0][0].contains("40%"), "{grids:?}");
            assert!(grids[0][0].contains("65%"), "{grids:?}");
        }
    }

    #[test]
    fn a_blocks_means_over_the_next_blocks_names_stay_a_row() {
        let grids = under_shares(true, false);
        let row = grids.iter().flatten().find(|r| r.contains("Mean"));
        let row = row.expect("the first block's last row");
        assert!(row.contains("0.595") && !row.contains("Round"), "{grids:?}");
    }

    #[test]
    fn a_line_beside_a_raised_line_stays_apart() {
        // Raised words, not a mark: five glyphs and more.
        assert_eq!(
            lines(&marked_row("'1000", ("10,000", 200.0, 50.6))).len(),
            2
        );
        // The next line on a baseline of its own, a point under the row's.
        assert_eq!(lines(&marked_row("'10", ("10,000", 200.0, 51.6))).len(), 2);
        // Set over the row's own glyphs, under them or above.
        assert_eq!(lines(&marked_row("'10", ("10,000", 152.0, 50.6))).len(), 2);
        // Raised beside the row, not among its glyphs: a chart's label at
        // the row's left, no mark of it.
        let mut gl = set_sized("Beryllium", 20.0, 50.5, 10.0);
        gl.extend(set_sized("'10", 0.0, 46.0, 12.0));
        gl.extend(set_sized("200", 150.0, 50.6, 10.0));
        gl.extend(set_sized("2", 200.0, 50.6, 8.6));
        gl.extend(set_sized("10,000", 240.0, 50.6, 9.7));
        assert_eq!(lines(&gl).len(), 2);
        // A lone run parted off: no row's cells to rejoin.
        let mut gl = set_sized("Beryllium", 20.0, 50.5, 10.0);
        gl.extend(set_sized("'10", 100.0, 46.0, 12.0));
        gl.extend(set_sized("200", 150.0, 50.6, 10.0));
        gl.extend(set_sized("2", 200.0, 50.6, 8.6));
        assert_eq!(lines(&gl).len(), 2);
    }

    #[test]
    fn a_stand_in_among_labels_sets_no_edge_of_a_run() {
        // `na` for a method not used, among the methods' names: the run of
        // figures starts at its first figure with a digit, and the labels
        // left of the methods are read in.
        let rows = [
            ("Aluminum", "DCP-AES", "10", "1,000"),
            ("Antimony", "GF-AAS", "0.8", "25"),
            ("Barium", "F-AAS", "100", "5,000"),
            ("Silicon", "na", "na", "na"),
            ("Silver", "GF-AAS", "0.1", "10"),
        ];
        let mut gl = Vec::new();
        for (i, (element, method, mdl, limit)) in rows.iter().enumerate() {
            let base = 50.0 + 13.0 * i as f64;
            gl.extend(set(element, 20.0, base));
            gl.extend(set(method, 80.0, base));
            gl.extend(set(mdl, 150.0, base));
            gl.extend(set(limit, 200.0, base));
        }
        let ls = lines(&gl);
        let runs = figure_runs(&ls, &[], &[]);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(runs[0].x0 >= 149.0, "{runs:?}");
        let grids = read(&ls, &[], runs[0], 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        assert_eq!(grids[0].cols(), 4, "{grids:?}");
        let texts = grids[0].cell_texts(&gl);
        assert!(
            texts.chunks(4).any(|r| r == ["Silicon", "na", "na", "na"]),
            "{texts:?}"
        );
        assert!(
            texts
                .chunks(4)
                .any(|r| r == ["Aluminum", "DCP-AES", "10", "1,000"]),
            "{texts:?}"
        );
    }

    #[test]
    fn a_column_of_stand_ins_still_sets_the_run_edge() {
        // `N/A` down a column of its own, labels left of it: the run starts
        // at the stand-ins, as before, and the labels are read in.
        let rows = [
            ("Peak one", "N/A", "5.48", "0.4%"),
            ("Peak two", "N/A", "5.47", "0.0%"),
            ("Peak three", "N/A", "5.47", "1.2%"),
        ];
        let mut gl = Vec::new();
        for (i, (name, rt, expected, ratio)) in rows.iter().enumerate() {
            let base = 50.0 + 13.0 * i as f64;
            gl.extend(set(name, 20.0, base));
            gl.extend(set(rt, 100.0, base));
            gl.extend(set(expected, 150.0, base));
            gl.extend(set(ratio, 200.0, base));
        }
        let ls = lines(&gl);
        let runs = figure_runs(&ls, &[], &[]);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(runs[0].x0 <= 100.5, "{runs:?}");
        let grids = read(&ls, &[], runs[0], 0);
        assert_eq!(grids.len(), 1, "{grids:?}");
        let texts = grids[0].cell_texts(&gl);
        assert!(
            texts
                .chunks(4)
                .any(|r| r == ["Peak two", "N/A", "5.47", "0.0%"]),
            "{texts:?}"
        );
    }

    /// A table of river stations: a header line of names (left out where
    /// `names` is false), a line of units under it, three rows.
    fn stations(names: bool, units: [&str; 2]) -> (Vec<Glyph>, Vec<Grid>) {
        let mut gl = Vec::new();
        if names {
            gl.extend(set("Station", 20.0, 40.0));
            gl.extend(set("Discharge", 120.0, 40.0));
            gl.extend(set("Stage", 200.0, 40.0));
        }
        gl.extend(set(units[0], 120.0, 52.0));
        gl.extend(set(units[1], 200.0, 52.0));
        for (i, (name, q, h)) in [
            ("Upper", "12.5", "1.20"),
            ("Lower", "30.1", "2.05"),
            ("Mouth", "41.7", "2.80"),
        ]
        .iter()
        .enumerate()
        {
            let base = 66.0 + 13.0 * i as f64;
            gl.extend(set(name, 20.0, base));
            gl.extend(set(q, 120.0, base));
            gl.extend(set(h, 200.0, base));
        }
        let ls = lines(&gl);
        let runs = figure_runs(&ls, &[], &[]);
        assert_eq!(runs.len(), 1, "{runs:?}");
        let grids = read(&ls, &[], runs[0], 0);
        (gl, grids)
    }

    /// The body rows of a grid read from [`stations`], by their cells' text.
    fn station_rows(gl: &[Glyph], grids: &[Grid]) -> Vec<Vec<String>> {
        assert_eq!(grids.len(), 1, "{grids:?}");
        let n = grids[0].cols();
        let head = grids[0].layout.as_deref().map_or(0, |l| l.header_rows);
        grids[0]
            .cell_texts(gl)
            .chunks(n)
            .skip(head)
            .map(|r| r.to_vec())
            .collect()
    }

    #[test]
    fn a_line_of_units_under_the_header_is_the_header() {
        // `(m3/s)` reads as a figure for its signs, four of its six
        // characters; under the header's names it is the header's last line,
        // not a first row with no values.
        let (gl, grids) = stations(true, ["(m3/s)", "(m)"]);
        let rows = station_rows(&gl, &grids);
        assert_eq!(rows[0], ["Upper", "12.5", "1.20"], "{rows:?}");
        assert!(
            !rows.iter().flatten().any(|c| c.contains("(m3/s)")),
            "{rows:?}"
        );
    }

    #[test]
    fn a_line_of_units_alone_or_of_figures_stays_a_row() {
        // The table's first line, under no names: nothing marks it as a
        // header's.
        let (gl, grids) = stations(false, ["(m3/s)", "(m)"]);
        let rows = station_rows(&gl, &grids);
        assert!(
            rows.iter().flatten().any(|c| c.contains("(m3/s)")),
            "{rows:?}"
        );
        // A value in parentheses is no unit.
        let (gl, grids) = stations(true, ["(3.2 m)", "(m)"]);
        let rows = station_rows(&gl, &grids);
        assert!(
            rows.iter().flatten().any(|c| c.contains("(3.2 m)")),
            "{rows:?}"
        );
    }

    #[test]
    fn a_sign_before_its_figure_stays_with_that_one() {
        // A statement's `$` pinned at the column's left edge, a word space
        // after the figure before it: every figure on the line is bare, so
        // each sign is the next figure's.
        let mut gl = set("1,234", 100.0, 50.0);
        gl.extend(set("$", 131.0, 50.0));
        gl.extend(set("5,678", 190.0, 50.0));
        assert_eq!(chunks(&gl), ["1,234", "$ 5,678"]);
    }

    /// An invoice's line items as a spreadsheet or a web page sets them:
    /// each column's label where its cell starts (cells from 72 at widths
    /// 228, 60, 90 and 90), each figure ending where its cell ends, the
    /// header on baseline 40. `rows` gives each item's first baseline, its
    /// name, and its quantity, price and amount.
    fn line_items(rows: &[(f64, &str, [&str; 3])]) -> Vec<Glyph> {
        let mut gl = Vec::new();
        for (t, x) in [
            ("Description", 78.0),
            ("Qty", 306.0),
            ("Unit price", 366.0),
            ("Amount", 456.0),
        ] {
            gl.extend(set(t, x, 40.0));
        }
        for &(y, name, figures) in rows {
            if !name.is_empty() {
                gl.extend(set(name, 78.0, y));
            }
            for (t, right) in figures.iter().zip([354.0, 444.0, 534.0]) {
                gl.extend(set(t, right - 5.5 * t.len() as f64, y));
            }
        }
        gl
    }

    fn rows_of(g: &Grid, gl: &[Glyph]) -> Vec<String> {
        g.cell_texts(gl)
            .chunks(g.cols())
            .map(|r| r.join(" | "))
            .collect()
    }

    #[test]
    fn labels_one_to_a_column_name_their_columns_in_order() {
        // `Amount`, set where its cell starts, stands as near the prices
        // ending at 444 as the amounts ending at 534: the labels fall one
        // to a column only in their order.
        let gl = line_items(&[
            (60.0, "Hand pump", ["4", "2.50", "10.00"]),
            (78.0, "Hose reel", ["2", "30.00", "60.00"]),
            (96.0, "Fitting kit", ["1", "25.00", "25.00"]),
        ]);
        let runs = figure_runs(&lines(&gl), &[], &[]);
        let grids: Vec<Grid> = runs
            .into_iter()
            .flat_map(|r| read(&lines(&gl), &[], r, 0))
            .collect();
        assert_eq!(grids.len(), 1, "{grids:?}");
        let rows = rows_of(&grids[0], &gl);
        assert_eq!(
            rows[0], "Description | Qty | Unit price | Amount",
            "{rows:?}"
        );
        assert_eq!(rows[1], "Hand pump | 4 | 2.50 | 10.00", "{rows:?}");
    }

    #[test]
    fn an_items_details_in_smaller_type_carry_on_its_name() {
        // Each item's details on a line of their own under its name, a
        // size smaller and looser than the name's own leading: the item's
        // row, the last item's too.
        let mut gl = line_items(&[
            (60.0, "Hand pump", ["4", "2.50", "10.00"]),
            (92.0, "Hose reel", ["2", "30.00", "60.00"]),
            (124.0, "Fitting kit", ["1", "25.00", "25.00"]),
        ]);
        for (t, y) in [
            ("brass, boxed in pairs", 75.0),
            ("with wall bracket", 107.0),
            ("half day on site", 139.0),
        ] {
            gl.extend(set_sized(t, 78.0, y, 8.0));
        }
        let runs = figure_runs(&lines(&gl), &[], &[]);
        let grids: Vec<Grid> = runs
            .into_iter()
            .flat_map(|r| read(&lines(&gl), &[], r, 0))
            .collect();
        assert_eq!(grids.len(), 1, "{grids:?}");
        let rows = rows_of(&grids[0], &gl);
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert_eq!(
            rows[1], "Hand pump brass, boxed in pairs | 4 | 2.50 | 10.00",
            "{rows:?}"
        );
        assert_eq!(
            rows[3], "Fitting kit half day on site | 1 | 25.00 | 25.00",
            "{rows:?}"
        );
    }

    #[test]
    fn a_label_set_as_large_as_the_rows_is_no_items_details() {
        // A line under a row in the rows' own type, opening on a capital,
        // names what follows: no detail of the row above.
        let mut gl = line_items(&[
            (60.0, "Hand pump", ["4", "2.50", "10.00"]),
            (92.0, "Hose reel", ["2", "30.00", "60.00"]),
        ]);
        gl.extend(set("Services", 78.0, 76.0));
        let ls = lines(&gl);
        let cols = [
            (78.0, 140.0),
            (348.0, 354.0),
            (422.0, 444.0),
            (506.0, 534.0),
        ];
        let at = |y: f64| {
            ls.iter()
                .find(|l| (l.base - (y + 2.0)).abs() < 1.0)
                .unwrap()
        };
        assert!(!wraps_stub(&cols, at(60.0), at(76.0), Some(at(92.0))));
        let small = |t: &str| lines(&set_sized(t, 78.0, 75.0, 8.0)).remove(0);
        assert!(wraps_stub(
            &cols,
            at(60.0),
            &small("brass, boxed in pairs"),
            Some(at(92.0))
        ));
        // A field of the item, its label and coded value: a detail too.
        assert!(wraps_stub(
            &cols,
            at(60.0),
            &small("Serial no: KX-2240"),
            Some(at(92.0))
        ));
        // Set small, a label of the rows after it opens on a capital and
        // holds no value: a group's name, closing on its colon or not.
        assert!(!wraps_stub(
            &cols,
            at(60.0),
            &small("The spares range"),
            Some(at(92.0))
        ));
        assert!(!wraps_stub(
            &cols,
            at(60.0),
            &small("Spares by size:"),
            Some(at(92.0))
        ));
    }

    #[test]
    fn a_line_centred_on_the_table_is_a_bands_title() {
        // A band's title, centred over the parts under it, stands well in
        // from the first column's left edge; a label's next line starts at
        // that edge, or within the label.
        let cols = [
            (78.0, 300.0),
            (348.0, 354.0),
            (422.0, 444.0),
            (506.0, 534.0),
        ];
        let mut gl = set("Hand pump", 78.0, 60.0);
        gl.extend(set("4", 348.0, 60.0));
        let up = lines(&gl).remove(0);
        let at = |x: f64| lines(&set("FITTINGS", x, 73.5)).remove(0);
        assert!(centred_band(&cols, &up, &at(280.0)));
        assert!(!centred_band(&cols, &up, &at(78.0)));
        // Off the middle by more than its size: a cell's line.
        assert!(!centred_band(&cols, &up, &at(200.0)));
        // Under a chunk of the row above, starting where it starts: that
        // chunk's next line, a second code under the first.
        let mut gl = set("Hand pump", 78.0, 60.0);
        gl.extend(set("KX-2240", 280.0, 60.0));
        let coded = lines(&gl).remove(0);
        assert!(!centred_band(&cols, &coded, &at(280.0)));
    }

    #[test]
    fn labels_over_a_rows_figures_set_at_its_foot_name_them() {
        // As a spreadsheet sets a row: its label on two lines from the
        // row's top, its figures at the row's foot with no label of their
        // own, rows 34pt apart. The first label's second line opens on a
        // capital, as a name's next words can.
        let mut gl = line_items(&[]);
        let items = [
            (
                "Hand pump",
                "PVC hose, boxed in pairs",
                ["4", "2.50", "10.00"],
            ),
            ("Hose reel", "with wall bracket", ["2", "30.00", "60.00"]),
            ("Fitting kit", "half day on site", ["1", "25.00", "25.00"]),
        ];
        for (i, (name, more, figures)) in items.iter().enumerate() {
            let top = 46.0 + 34.0 * i as f64;
            gl.extend(set_sized(name, 78.0, top + 13.0, 9.0));
            gl.extend(set_sized(more, 78.0, top + 24.0, 9.0));
            for (t, right) in figures.iter().zip([354.0, 444.0, 534.0]) {
                gl.extend(set(t, right - 5.5 * t.len() as f64, top + 29.0));
            }
        }
        let runs = figure_runs(&lines(&gl), &[], &[]);
        let grids: Vec<Grid> = runs
            .into_iter()
            .flat_map(|r| read(&lines(&gl), &[], r, 0))
            .collect();
        assert_eq!(grids.len(), 1, "{grids:?}");
        let rows = rows_of(&grids[0], &gl);
        assert_eq!(
            rows[0], "Description | Qty | Unit price | Amount",
            "{rows:?}"
        );
        assert_eq!(
            rows[1], "Hand pump PVC hose, boxed in pairs | 4 | 2.50 | 10.00",
            "{rows:?}"
        );
        assert_eq!(
            rows[3], "Fitting kit half day on site | 1 | 25.00 | 25.00",
            "{rows:?}"
        );
        assert_eq!(rows.len(), 4, "{rows:?}");
    }

    #[test]
    fn a_name_wrapped_over_many_lines_keeps_its_items_run() {
        // Four lines of a description under each item, a line's leading
        // apart: more than the two label lines a run takes between rows of
        // figures, and still the items' run.
        let mut gl = line_items(&[
            (60.0, "Hand pump", ["4", "2.50", "10.00"]),
            (116.0, "Hose reel", ["2", "30.00", "60.00"]),
            (172.0, "Fitting kit", ["1", "25.00", "25.00"]),
        ]);
        for top in [60.0, 116.0] {
            for (k, t) in [
                "brass body",
                "steel handle",
                "boxed in pairs",
                "spare seals included",
            ]
            .iter()
            .enumerate()
            {
                gl.extend(set_sized(t, 78.0, top + 11.0 * (k + 1) as f64, 9.0));
            }
        }
        let runs = figure_runs(&lines(&gl), &[], &[]);
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert!(runs[0].y0 <= 60.0 && runs[0].y1 >= 172.0, "{runs:?}");
        // Four lines of prose, running on from one to the next past the
        // label column, are no item's.
        let mut gl = line_items(&[
            (60.0, "Hand pump", ["4", "2.50", "10.00"]),
            (116.0, "Hose reel", ["2", "30.00", "60.00"]),
        ]);
        for k in 0..4 {
            gl.extend(set_sized(
                "the goods remain ours until paid in full and",
                78.0 + 40.0 * (k % 2) as f64,
                60.0 + 11.0 * (k + 1) as f64,
                9.0,
            ));
        }
        let runs = figure_runs(&lines(&gl), &[], &[]);
        assert!(
            !runs.iter().any(|r| r.y0 <= 60.0 && r.y1 >= 116.0),
            "{runs:?}"
        );
    }

    #[test]
    fn chunks_inside_a_box_are_left_out() {
        let mut gl = set("Subtotal", 300.0, 50.0);
        gl.extend(set("95.00", 480.0, 50.0));
        gl.extend(set("Note", 20.0, 50.0));
        let boxed = BBox {
            x0: 290.0,
            y0: 30.0,
            x1: 540.0,
            y1: 60.0,
        };
        let left = without_chunks_in(&lines(&gl), &[boxed]);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].chunks.len(), 1);
        assert_eq!(left[0].chunks[0].text, "Note");
    }
}
