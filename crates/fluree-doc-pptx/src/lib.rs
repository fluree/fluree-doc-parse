//! PPTX (OOXML) to DoCO-typed document elements.
//!
//! A deck is the one structural format with a real page concept: each slide
//! is a page, so `page` carries the slide index and the DoCO graph keeps the
//! deck's pagination. Geometry is still absent — shapes have positions in
//! EMUs, but they describe a canvas layout rather than a text flow's box, and
//! reporting them as `bbox` would invite consumers to treat a deck like a
//! scanned page.
//!
//! The mapping is declared, not inferred: a shape whose placeholder type is
//! `title` or `ctrTitle` is the slide's heading, `a:tbl` is a real table with
//! `gridSpan` / `rowSpan` merges, and paragraphs with a bullet character or a
//! non-zero outline level are list items.
//!
//! Slides are read in the deck's order: the slide list in
//! `ppt/presentation.xml`, each entry resolved through the presentation's
//! relationships to its part. A slide moved in PowerPoint keeps its part's
//! name, so `slide2.xml` can come first. A package with no usable list is
//! read in the numeric order of its slide parts' names.
//!
//! **Charts carry their data.** A chart in a deck is not ink: `c:cat` and
//! `c:val` hold the categories and values outright, cached beside the
//! formula that produced them. So a pie of employees by region yields
//! `EMEA -> 28` as a fact, where the same chart printed to PDF is vector
//! strokes from which the pairing cannot be recovered. Each chart becomes a
//! table — categories down, one column per series — so its numbers are
//! queryable like any other table's. A cache of numbers is read as a
//! workbook's cells are, through its format code: each cell shows what the
//! chart shows and keeps what the cache stores (`datums`), and a series
//! whose cells were deleted since (`#REF!`) is no column.
//!
//! **A picture is a figure.** A `p:pic` on a slide is an empty
//! `doco:Figure` where it sits in the slide's order, its alternative text
//! (`descr`) its text, and its image listed as [`Media`] by the part the
//! slide's relationships name ([`parse_package_within`]), so a caller reads
//! it (OCR, a description) as it reads a DOCX's pictures. A picture filling
//! a shape or a slide's background is decoration, and not listed.

use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_model::{Datum, DocumentInfo, Element, Media};
use fluree_doc_ooxml::{attr, local};
/// The opened package [`parse_package_within`] reads, and the bytes of an
/// image part it lists, whole or only its first, as the DOCX and XLSX
/// readers give them.
pub use fluree_doc_ooxml::{read_media, read_media_head, Package};
use fluree_doc_xlsx::{custom_fmt, NumFmt};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug)]
pub enum PptxError {
    Zip(String),
    Xml(String),
    NoSlides,
    /// Past what one document may make ([`Budget`]), naming it.
    TooLarge(TooLarge),
}

impl std::fmt::Display for PptxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Zip(e) => write!(f, "not a readable .pptx: {e}"),
            Self::Xml(e) => write!(f, "malformed slide XML: {e}"),
            Self::NoSlides => write!(f, "package has no slides"),
            Self::TooLarge(e) => write!(f, "PPTX deck too large: {e}"),
        }
    }
}

/// A bound passed is the error's source: [`TooLarge::limit`] says which.
impl std::error::Error for PptxError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TooLarge(e) => Some(e),
            _ => None,
        }
    }
}

impl From<TooLarge> for PptxError {
    fn from(e: TooLarge) -> Self {
        Self::TooLarge(e)
    }
}

/// Parse a `.pptx` file's bytes into elements, in slide order.
pub fn parse(bytes: &[u8]) -> Result<Vec<Element>, PptxError> {
    parse_with_info(bytes).map(|(elements, _)| elements)
}

/// [`parse`], with what the file declares about itself in its core
/// properties, read from the one opening of the package.
pub fn parse_with_info(bytes: &[u8]) -> Result<(Vec<Element>, DocumentInfo), PptxError> {
    let mut pkg = Package::open(bytes).map_err(PptxError::Zip)?;
    parse_package_within(&mut pkg, &mut Budget::default())
        .map(|(elements, info, _)| (elements, info))
}

/// [`parse_with_info`] of an opened package, within `budget`, with the
/// pictures its slides place ([`Media`]): each `p:pic`'s figure
/// (`figure-<slide>-<n>`, `n` counted through the deck from 1) and the part
/// its image is, for a caller to read
/// ([`fluree_doc_ooxml::read_pictures`]).
pub fn parse_package_within(
    pkg: &mut Package<'_>,
    budget: &mut Budget,
) -> Result<(Vec<Element>, DocumentInfo, Vec<Media>), PptxError> {
    // What the deck makes, slide by slide, is spent from one budget as it
    // is made, and each part it is read from, inflated whole, before: a
    // slide listed a thousand times is read a thousand times, and its
    // relationships once.
    let (parts, slides) = slide_parts(pkg, budget)?;
    if slides.is_empty() {
        return Err(PptxError::NoSlides);
    }

    let mut out = Vec::new();
    // Each chart part read once, by its name, however many slides or
    // frames name it: `None` where it holds no series.
    let mut parsed: HashMap<String, Option<Chart>> = HashMap::new();
    // Each slide's charts by relationship id, the first of an id that
    // names a chart with series, resolved once for its part however many
    // times the deck lists it, and spent once: read again for each
    // listing, a slide of 300,000 chart relationships listed 100 times
    // took 17 s, and the budget allows a million listings.
    let mut slide_charts: HashMap<usize, HashMap<String, String>> = HashMap::new();
    // Each slide's notes part, by the slide's own relationship to it
    // (`notesSlide3` can be slide 4's), found with its charts.
    let mut slide_notes: HashMap<usize, Option<String>> = HashMap::new();
    // Each slide's image relationships, found with its charts: its
    // pictures name their images by them. Only those are kept, a slide's
    // relationships being a few images but possibly a great many charts.
    // Kept by id, the first of each, so a slide listed many times is not
    // indexed again for each listing.
    let mut slide_rels: HashMap<usize, HashMap<String, fluree_doc_ooxml::Relationship>> =
        HashMap::new();
    let mut notes = Vec::new();
    let mut media = Vec::new();
    let mut pictures = Pictures::default();
    let names = fluree_doc_ooxml::PartNames::new(pkg);
    for (idx, at) in slides.iter().enumerate() {
        let name = &parts[*at];
        let Some(xml) = pkg.read_within(name, budget)? else {
            continue;
        };
        if !slide_charts.contains_key(at) {
            // Charts live in their own parts; the slide only names a
            // relationship id, so resolve those before walking it.
            let mut by_id: HashMap<String, String> = HashMap::new();
            let mut notes_part = None;
            let rels = pkg.relationships(name).map_err(PptxError::Zip)?;
            for r in rels.iter().cloned() {
                if notes_part.is_none() && r.is("notesSlide") && !r.external {
                    notes_part = Some(r.target.clone());
                }
                if !r.is("chart") || r.external || by_id.contains_key(&r.id) {
                    continue;
                }
                if !parsed.contains_key(&r.target) {
                    let chart = match pkg.read_within(&r.target, budget)? {
                        Some(cx) => parse_chart(&cx, budget)?,
                        None => None,
                    };
                    parsed.insert(r.target.clone(), chart);
                }
                if parsed[&r.target].is_some() {
                    budget.spend_text(&r.id)?;
                    budget.spend_text(&r.target)?;
                    by_id.insert(r.id, r.target);
                }
            }
            slide_charts.insert(*at, by_id);
            slide_notes.insert(*at, notes_part);
            let mut images = HashMap::new();
            for r in rels.into_iter().filter(|r| r.is("image")) {
                images.entry(r.id.clone()).or_insert(r);
            }
            slide_rels.insert(*at, images);
        }
        // The slide's speaker notes, read within the deck's budget as the
        // slide is, and spent as the slide's text is.
        if let Some(part) = &slide_notes[at] {
            if let Some(nx) = pkg.read_within(part, budget)? {
                notes.extend(parse_notes(&nx, idx, budget)?);
            }
        }
        let by_id = &slide_charts[at];
        let chart = |id: &str| parsed.get(by_id.get(id)?)?.as_ref();
        out.extend(parse_slide(&xml, idx, &chart, &mut pictures, budget)?);
        // Each picture's image, by the slide's relationship its blip names.
        // Indexed for this listing's own pictures alone.
        let named: Vec<fluree_doc_ooxml::Relationship> = (pictures.placed.iter())
            .filter_map(|(_, rid)| slide_rels[at].get(rid).cloned())
            .collect();
        let rels = fluree_doc_ooxml::Relations::new(&named);
        for (figure, rid) in pictures.placed.drain(..) {
            media.push(Media {
                figure,
                source: names.resolve(&rels, &rid, budget)?,
                index: 0,
            });
        }
    }
    // After the last slide, in slide order: see `Element::notes_for`.
    out.extend(notes);
    for (i, e) in out.iter_mut().enumerate() {
        e.id = format!("elem-{:05}", i + 1);
    }
    Ok((out, pkg.info(), media))
}

/// A slide's picture (`p:pic`) as it is read.
#[derive(Default)]
struct SlidePic {
    /// Its alternative text and title (`p:cNvPr`'s `descr` and `title`).
    descr: String,
    title: String,
    /// The relationship naming its image, once its blip is read.
    rid: Option<String>,
}

/// The pictures a deck's slides place, as they are read: counted through
/// the deck, so each figure's id, and the name its image goes by
/// ([`Media::tag`]), is the deck's alone.
#[derive(Default)]
struct Pictures {
    /// Figures made so far, in the whole deck.
    count: usize,
    /// The figures the slide being read placed, each with the relationship
    /// id its image is named by, to be resolved against the slide's.
    placed: Vec<(String, String)>,
}

/// The package's part names, and the deck's slides among them, in its
/// order, each by its place: a deck may list a slide a hundred thousand
/// times, in eighteen bytes each, and a part's name be 64 KB long.
///
/// The presentation part lists the slides as relationship ids
/// (`<p:sldId r:id="rId2"/>`), and its relationships name each one's part.
/// A package without that list, or whose list names no part it holds, is
/// read in the numeric order of its slide parts' names, where `slide10`
/// comes after `slide2`.
fn slide_parts(
    pkg: &mut Package<'_>,
    budget: &mut Budget,
) -> Result<(Vec<String>, Vec<usize>), PptxError> {
    let presentation = pkg.main_part("ppt/presentation.xml");
    let rels = pkg.relationships(&presentation).map_err(PptxError::Zip)?;
    let names = pkg.part_names();
    // Each slide listed found in one lookup of its relationship's id, the
    // part that names found once, however often it is listed: a scan of
    // the relationships and of the parts for every listing made the
    // listing's cost their product.
    let held: HashMap<&str, usize> = names.iter().map(String::as_str).zip(0..).collect();
    let mut part_of: HashMap<&str, Option<usize>> = HashMap::new();
    for r in rels.iter().filter(|r| !r.external) {
        part_of
            .entry(r.id.as_str())
            .or_insert_with(|| held.get(r.target.as_str()).copied());
    }
    let listed = pkg
        .read_within(&presentation, budget)?
        .map(|xml| listed_slides(&xml, &|id| part_of.get(id).copied().flatten()))
        .unwrap_or_default();
    if !listed.is_empty() {
        return Ok((names, listed));
    }
    let mut numbered: Vec<(usize, &str, usize)> = names
        .iter()
        .enumerate()
        .filter_map(|(at, n)| Some((slide_number(n)?, n.as_str(), at)))
        .collect();
    numbered.sort_unstable();
    let order = numbered.into_iter().map(|(_, _, at)| at).collect();
    Ok((names, order))
}

/// The parts of `presentation.xml`'s slide list, in order, each the one
/// `part` finds by its relationship id; an id it finds none by is no slide.
///
/// A `p:sldId` carries two ids: its own number, `id`, and the relationship
/// id under the relationships namespace, `r:id`. Only the prefixed one names
/// a part.
fn listed_slides(xml: &str, part: &dyn Fn(&str) -> Option<usize>) -> Vec<usize> {
    let mut out = Vec::new();
    let mut r = Reader::from_str(xml);
    let mut buf = Vec::new();
    while let Ok(ev) = r.read_event_into(&mut buf) {
        match ev {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == "sldId" => {
                let rel = fluree_doc_ooxml::attributes(&e).find(|a| {
                    let key = a.key.as_ref();
                    key.contains(&b':') && local(key) == "id"
                });
                out.extend(rel.and_then(|a| part(&String::from_utf8_lossy(&a.value))));
            }
            _ => {}
        }
        buf.clear();
    }
    out
}

/// A named series and the values it plots.
pub type Series = (String, Vec<String>);

/// A chart's declared data: title, category labels, and one series per
/// plotted column.
pub type ChartData = (String, Vec<String>, Vec<Series>);

/// One chart's declared data: a title, the category labels, and one named
/// series of values per plotted column.
#[derive(Default)]
struct Chart {
    title: String,
    categories: Vec<String>,
    series: Vec<Series>,
    /// What each category and each series' point stores, typed, beside
    /// what it shows: see `Element::datums`.
    category_datums: Vec<Option<Datum>>,
    series_datums: Vec<Vec<Option<Datum>>>,
}

/// A cached number as the chart shows it, and what it stores, through the
/// cache's format code, as a workbook's cell is read: `0.062432` for
/// `6.2432000000000015E-2` under `General`, `2000-01-01` for the serial
/// `36526` under `mmm-yy` (see `fluree_doc_xlsx::format_general` for the
/// fifteen figures General shows). `format` is the code read, once for
/// its cache; `None` is General.
fn cached_number(
    raw: &str,
    format: Option<Arc<NumFmt>>,
    date1904: bool,
) -> (String, Option<Datum>) {
    use fluree_doc_xlsx::{cell_datum, format_number, CellStyle};
    let style = CellStyle {
        format: format.unwrap_or_else(|| Arc::new(NumFmt::General)),
        ..CellStyle::default()
    };
    (
        format_number(raw, &style, date1904),
        cell_datum("n", raw, &style, date1904),
    )
}

/// What the file declares about itself in its core properties: title,
/// author, and when it was made and last saved. Empty where there are none
/// or the file is not a package.
pub fn info(bytes: &[u8]) -> DocumentInfo {
    fluree_doc_ooxml::info(bytes)
}

/// Most points a chart's cache is read to: a `ptCount` or an `idx` beyond
/// it is a malformed part, not a chart anyone plotted.
const MAX_POINTS: usize = 100_000;

/// Read a chart part, within a budget of its own. Values come from the cached `c:strCache`/`c:numCache`
/// blocks, which hold what the chart actually plots — the `c:f` formula
/// beside them points into a workbook that may not travel with the deck.
///
/// A cache states how many points it has (`c:ptCount`) and each point's
/// place (`c:pt idx`), and leaves out the ones with no value: a bar not
/// drawn is a point not written. So each value goes to its index, and a
/// series' gaps stay gaps instead of moving its later values onto earlier
/// categories. Of a multi-level category axis, the first level is read: the
/// labels next to the plot, one per point.
pub fn parse_chart_xml(xml: &str) -> Result<Option<ChartData>, PptxError> {
    let chart = parse_chart(xml, &mut Budget::default())?;
    Ok(chart.map(|c| (c.title, c.categories, c.series)))
}

/// [`parse_chart_xml`], with each point's stored value beside what it
/// shows, what it makes spent from the deck's `budget` before it is made:
/// each point read, and each series' or category list's values laid out
/// by index, as many as its cache declares. A cache of numbers is read
/// through its format code (see `cached_number`). A series whose values
/// formula names cells deleted since (`Sheet1!#REF!`) plots nothing and is
/// left out; one whose name alone does has no name.
fn parse_chart(xml: &str, budget: &mut Budget) -> Result<Option<Chart>, TooLarge> {
    let mut r = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut chart = Chart::default();

    // Which part of a series the current cache belongs to.
    #[derive(PartialEq, Clone, Copy)]
    enum Slot {
        None,
        Name,
        Cat,
        Val,
    }
    let mut slot = Slot::None;
    let mut in_title = false;
    let mut in_v = false;
    // The cache being read: its declared size, the point being read, how
    // many category levels have opened, and its values by index.
    let mut count = 0usize;
    let mut point: Option<usize> = None;
    let mut level = 0usize;
    let mut pending: Vec<(usize, String, Option<Datum>)> = Vec::new();
    let mut series_name = String::new();
    let mut text = String::new();
    let mut depth_title = 0usize;
    // The cache being read holds numbers, and the format code it shows
    // them through, read once for the cache, not again for each point; a
    // point can name its own.
    let mut numeric = false;
    let mut cache_code: Option<Arc<NumFmt>> = None;
    let mut point_code: Option<String> = None;
    let mut in_code = false;
    // Reading the formula the current part of a series reads its cells by.
    let mut in_formula = false;
    let mut name_broken = false;
    let mut values_broken = false;
    let mut date1904 = false;

    while let Ok(ev) = r.read_event_into(&mut buf) {
        match ev {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => match local(e.name().as_ref()) {
                "title" => {
                    in_title = true;
                    depth_title = 0;
                }
                "ser" => {
                    pending.clear();
                    series_name.clear();
                    name_broken = false;
                    values_broken = false;
                }
                "date1904" => date1904 = attr(&e, "val").is_some_and(|v| v == "1" || v == "true"),
                "numCache" | "numLit" => {
                    numeric = true;
                    cache_code = None;
                }
                "strCache" | "strLit" | "multiLvlStrCache" => {
                    numeric = false;
                    cache_code = None;
                }
                "formatCode" => in_code = true,
                "f" => {
                    in_formula = true;
                    text.clear();
                }
                "ptCount" => {
                    count = attr(&e, "val")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0)
                        .min(MAX_POINTS);
                }
                "pt" => {
                    point = attr(&e, "idx").and_then(|v| v.parse().ok());
                    point_code = attr(&e, "formatCode");
                }
                "lvl" => level += 1,
                "tx" => slot = Slot::Name,
                "cat" | "xVal" => slot = Slot::Cat,
                "val" | "yVal" => slot = Slot::Val,
                "v" => in_v = true,
                "t" if in_title => in_v = true,
                _ => {}
            },
            Event::Text(t) => {
                if in_v || in_code || in_formula {
                    text.push_str(&t.unescape().unwrap_or_default());
                }
            }
            Event::End(e) => match local(e.name().as_ref()) {
                "formatCode" => {
                    cache_code = Some(Arc::new(custom_fmt(&std::mem::take(&mut text))));
                    in_code = false;
                }
                "f" if in_formula => {
                    let formula = std::mem::take(&mut text);
                    in_formula = false;
                    if formula.contains("#REF!") {
                        match slot {
                            Slot::Name => name_broken = true,
                            Slot::Val => values_broken = true,
                            _ => {}
                        }
                    }
                }
                "v" | "t" => {
                    if in_v {
                        let val = std::mem::take(&mut text);
                        if in_title && depth_title == 0 {
                            if !chart.title.is_empty() {
                                chart.title.push(' ');
                            }
                            chart.title.push_str(val.trim());
                        } else {
                            match slot {
                                Slot::Name => series_name = val.trim().to_string(),
                                Slot::Cat | Slot::Val if level <= 1 => {
                                    // A point with no index follows the
                                    // one before it.
                                    let at = point.take().unwrap_or_else(|| {
                                        pending.last().map_or(0, |(i, ..)| i + 1)
                                    });
                                    if at < MAX_POINTS {
                                        budget.spend_cells(1)?;
                                        let (shown, datum) = if numeric {
                                            let format = (point_code.take())
                                                .map(|c| Arc::new(custom_fmt(&c)))
                                                .or_else(|| cache_code.clone());
                                            cached_number(&val, format, date1904)
                                        } else {
                                            (val.trim().to_string(), None)
                                        };
                                        // Spent as soon as made: a format
                                        // code's text is shown in each
                                        // point it formats.
                                        budget.spend_text(&shown)?;
                                        if let Some(d) = &datum {
                                            budget.spend_text(&d.value)?;
                                        }
                                        pending.push((at, shown, datum));
                                    }
                                }
                                Slot::Cat | Slot::Val | Slot::None => {}
                            }
                        }
                        in_v = false;
                    }
                }
                "title" => in_title = false,
                "pt" => point = None,
                "cat" | "xVal" => {
                    let (points, datums) = by_index(&mut pending, &mut count, budget)?;
                    if chart.categories.is_empty() {
                        chart.categories = points;
                        chart.category_datums = datums;
                    }
                    slot = Slot::None;
                    level = 0;
                }
                "val" | "yVal" => {
                    let (points, datums) = by_index(&mut pending, &mut count, budget)?;
                    let name = std::mem::take(&mut series_name);
                    if !values_broken {
                        let name = if name_broken { String::new() } else { name };
                        chart.series.push((name, points));
                        chart.series_datums.push(datums);
                    }
                    slot = Slot::None;
                }
                "tx" => {
                    pending.clear();
                    count = 0;
                    slot = Slot::None;
                }
                _ => {}
            },
            _ => {}
        }
        buf.clear();
    }
    Ok((!chart.series.is_empty()).then_some(chart))
}

/// A cache's values laid out by index: as many as it declares or holds,
/// blank where it wrote no point, and what each stores, spent from
/// `budget` before they are made (a series with none still one slot).
/// Leaves the cache state empty for the next.
fn by_index(
    points: &mut Vec<(usize, String, Option<Datum>)>,
    count: &mut usize,
    budget: &mut Budget,
) -> Result<(Vec<String>, Vec<Option<Datum>>), TooLarge> {
    let n = points
        .iter()
        .map(|(i, ..)| i + 1)
        .max()
        .unwrap_or(0)
        .max(*count);
    budget.spend_cells(2 * n.max(1) as u64)?;
    let mut out = vec![String::new(); n];
    let mut datums = vec![None; n];
    for (i, v, d) in points.drain(..) {
        out[i] = v;
        datums[i] = d;
    }
    *count = 0;
    Ok((out, datums))
}

/// A chart as a table: categories down the first column, one column per
/// series. The numbers become cells, so a consumer can ask what EMEA's share
/// was without looking at a picture.
///
/// Its grid, a row for each category or value of the longest series and a
/// column for each series, is spent from `budget` before it is made, and
/// its cells that hold text and their text after: a chart its frames name
/// many times is read once and made once for each.
#[cfg(test)]
fn chart_element(
    (title, categories, series): &ChartData,
    page: usize,
    budget: &mut Budget,
) -> Result<Vec<Element>, TooLarge> {
    let chart = Chart {
        title: title.clone(),
        categories: categories.clone(),
        series: series.clone(),
        ..Default::default()
    };
    chart_table(&chart, page, budget)
}

/// As [`chart_element`], with what each cell stores beside what it shows,
/// spent with the grid when the chart stores any.
fn chart_table(chart: &Chart, page: usize, budget: &mut Budget) -> Result<Vec<Element>, TooLarge> {
    let Chart {
        title,
        categories,
        series,
        category_datums,
        series_datums,
    } = chart;
    let mut out = Vec::new();
    if !title.is_empty() {
        keep(
            &mut out,
            element("doco:SectionTitle", title.clone(), Some(2), page),
            budget,
        )?;
    }
    let n = categories
        .len()
        .max(series.iter().map(|(_, v)| v.len()).max().unwrap_or(0));
    let width = 1 + series.len();
    let stores = (category_datums.iter())
        .chain(series_datums.iter().flatten())
        .any(Option::is_some);
    let grids = if stores { 2 } else { 1 };
    budget.spend_cells(
        (n as u64 + 1)
            .saturating_mul(width as u64)
            .saturating_mul(grids),
    )?;
    let mut header = vec![String::new()];
    for (name, _) in series {
        header.push(name.clone());
    }
    let mut rows = vec![header];
    for i in 0..n {
        let mut row = vec![categories.get(i).cloned().unwrap_or_default()];
        for (_, vals) in series {
            row.push(vals.get(i).cloned().unwrap_or_default());
        }
        rows.push(row);
    }
    let text = rows
        .iter()
        .map(|r| r.join(" | "))
        .collect::<Vec<_>>()
        .join("\n");
    let mut e = element("doco:Table", text, None, page);
    e.header_rows = Some(1);
    if stores {
        let mut datums = vec![vec![None; width]];
        for i in 0..rows.len() - 1 {
            let mut row = vec![category_datums.get(i).cloned().flatten()];
            for d in series_datums {
                row.push(d.get(i).cloned().flatten());
            }
            row.resize(width, None);
            datums.push(row);
        }
        for d in datums.iter().flatten().flatten() {
            budget.spend_text(&d.value)?;
        }
        e.datums = Some(datums);
    }
    e.cells = Some(rows);
    e.evidence = "pptx-chart";
    spend_table(&e, budget)?;
    out.push(e);
    Ok(out)
}

/// `ppt/slides/slide12.xml` → 12. Notes and layouts are not slides.
fn slide_number(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("ppt/slides/slide")?;
    rest.strip_suffix(".xml")?.parse().ok()
}

#[derive(Default)]
struct Cell {
    text: String,
    span: usize,
    h_continue: bool,
    v_continue: bool,
}

/// Parse one slide's XML into elements tagged with `page`.
pub fn parse_slide_xml(xml: &str, page: usize) -> Result<Vec<Element>, PptxError> {
    parse_slide_with_charts(xml, page, &[])
}

/// As [`parse_slide_xml`], with the slide's chart parts resolved so each
/// chart is emitted where its frame sits in reading order.
pub fn parse_slide_with_charts(
    xml: &str,
    page: usize,
    charts: &[(String, String)],
) -> Result<Vec<Element>, PptxError> {
    let mut budget = Budget::default();
    let mut parsed = Vec::new();
    for (id, cx) in charts {
        if let Some(chart) = parse_chart(cx, &mut budget)? {
            parsed.push((id.clone(), chart));
        }
    }
    // The first of an id, as a scan finds it.
    let mut by_id: HashMap<&str, &Chart> = HashMap::new();
    for (id, chart) in &parsed {
        by_id.entry(id.as_str()).or_insert(chart);
    }
    parse_slide(
        xml,
        page,
        &|id| by_id.get(id).copied(),
        &mut Pictures::default(),
        &mut budget,
    )
}

/// An `mc:AlternateContent` a slide is read inside: the figures the slide
/// had made when it opened, how many of its fallbacks are open (a fallback
/// may hold another, which is within the first), and whether they repeat
/// a picture one of its choices placed.
#[derive(Default)]
struct Alternatives {
    before: usize,
    fallbacks: usize,
    repeating: bool,
}

/// [`parse_slide_with_charts`], what the slide makes spent from the deck's
/// `budget` as it is made.
///
/// `chart` finds the chart a frame names by relationship id in one lookup:
/// a scan of the slide's charts for each frame made the slide's cost their
/// product.
/// A picture (`p:pic`) is a `doco:Figure` where it ends, its alternative
/// text its text, listed in `pictures` with the relationship id of its
/// image (`a:blip r:embed`).
fn parse_slide<'c>(
    xml: &str,
    page: usize,
    chart: &dyn Fn(&str) -> Option<&'c Chart>,
    pictures: &mut Pictures,
    budget: &mut Budget,
) -> Result<Vec<Element>, PptxError> {
    let mut r = Reader::from_str(xml);
    r.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out: Vec<Element> = Vec::new();

    let mut text = String::new();
    let mut in_text = false;
    // Shape state: a placeholder's type decides whether its text is a title.
    let mut shape = Shape::Body;
    let mut para_level = 0usize;
    let mut para_bullet = false;
    let mut in_table = 0usize;
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut row: Vec<Cell> = Vec::new();
    let mut cell = Cell::default();
    let mut in_cell = false;
    // The cell slots the table's cells and rows were spent at as they were
    // read, which its grid's spending counts as its own.
    let mut held = 0u64;
    // Whether the deck's subtitle is read, kept rather than looked for in
    // `out` at each paragraph of its shape: a subtitle of many paragraphs
    // made that a scan of the slide for each.
    let mut subtitled = false;
    // The picture being read: its alternative text and title, and its
    // image's relationship id once its blip is read.
    let mut pic: Option<SlidePic> = None;
    // The `mc:AlternateContent`s the slide is inside, innermost last
    // ([`Alternatives`]). A picture a fallback repeats for readers that
    // cannot show the choice (a 3D model's, an ink drawing's still) is the
    // same picture, and is not listed twice, however deep the alternatives
    // nest. `repeats` counts the alternatives whose fallback, repeating a
    // choice's picture, is open, so a picture is told in one step whatever
    // the depth.
    let mut alternatives: Vec<Alternatives> = Vec::new();
    let mut repeats = 0usize;

    loop {
        match r.read_event_into(&mut buf) {
            Err(e) => return Err(PptxError::Xml(e.to_string())),
            Ok(Event::Eof) => break,
            // A picture that holds nothing names no image, and has no end
            // to close it by.
            Ok(Event::Empty(e))
                if matches!(
                    local(e.name().as_ref()),
                    "pic" | "AlternateContent" | "Fallback"
                ) => {}
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local(e.name().as_ref()) {
                "t" => in_text = true,
                "br" => push(&mut text, &mut cell, in_cell, " "),
                "ph" => {
                    if let Some(t) = attr(&e, "type") {
                        shape = match t.as_str() {
                            // The title slide's title is the deck's.
                            "ctrTitle" if page == 0 => Shape::DeckTitle,
                            "subTitle" if page == 0 => Shape::DeckSubtitle,
                            "title" | "ctrTitle" => Shape::SlideTitle,
                            _ => Shape::Body,
                        };
                    }
                }
                "pPr" => {
                    para_level = attr(&e, "lvl").and_then(|v| v.parse().ok()).unwrap_or(0);
                }
                "AlternateContent" => alternatives.push(Alternatives {
                    before: pictures.count,
                    ..Alternatives::default()
                }),
                // Its choices come before it: one placed a picture where
                // figures were made since the alternatives opened. A
                // fallback inside the fallback is within it, and decides
                // nothing again.
                "Fallback" => {
                    if let Some(a) = alternatives.last_mut() {
                        if a.fallbacks == 0 {
                            a.repeating = pictures.count > a.before;
                            repeats += usize::from(a.repeating);
                        }
                        a.fallbacks += 1;
                    }
                }
                "pic" if repeats == 0 => pic = Some(SlidePic::default()),
                "cNvPr" => {
                    if let Some(p) = pic.as_mut() {
                        p.descr = attr(&e, "descr").unwrap_or_default();
                        p.title = attr(&e, "title").unwrap_or_default();
                    }
                }
                // Its image, held by the package (`r:embed`) or linked to a
                // file outside it (`r:link`), as a DOCX's.
                "blip" => {
                    if let Some(p) = pic.as_mut() {
                        if p.rid.is_none() {
                            p.rid = attr(&e, "embed").or_else(|| attr(&e, "link"));
                        }
                    }
                }
                "buChar" | "buAutoNum" => para_bullet = true,
                "buNone" => para_bullet = false,
                "tbl" => {
                    in_table += 1;
                    if in_table == 1 {
                        rows.clear();
                    }
                }
                "chart" => {
                    // The frame names its part by relationship id.
                    if let Some(id) = attr(&e, "id") {
                        if let Some(chart) = chart(&id) {
                            out.extend(chart_table(chart, page, budget)?);
                        }
                    }
                }
                "tc" => {
                    in_cell = true;
                    cell = Cell {
                        span: attr(&e, "gridSpan")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(1),
                        h_continue: attr(&e, "hMerge").is_some(),
                        v_continue: attr(&e, "vMerge").is_some(),
                        ..Default::default()
                    };
                }
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if in_text {
                    let s = t.unescape().unwrap_or_default().to_string();
                    push(&mut text, &mut cell, in_cell, &s);
                }
            }
            Ok(Event::End(e)) => match local(e.name().as_ref()) {
                "t" => in_text = false,
                "Fallback" => {
                    if let Some(a) = alternatives.last_mut() {
                        a.fallbacks = a.fallbacks.saturating_sub(1);
                        if a.fallbacks == 0 {
                            repeats -= usize::from(std::mem::take(&mut a.repeating));
                        }
                    }
                }
                "AlternateContent" => {
                    if let Some(a) = alternatives.pop() {
                        repeats -= usize::from(a.repeating);
                    }
                }
                "pic" => {
                    if let Some(SlidePic {
                        descr,
                        title,
                        rid: Some(rid),
                    }) = pic.take()
                    {
                        let alt = fluree_doc_ooxml::alt_text(&descr, &title);
                        pictures.count += 1;
                        let id = format!("figure-{page}-{}", pictures.count);
                        budget.spend_media(&rid)?;
                        let mut f = element("doco:Figure", alt, None, page);
                        f.figure = Some(id.clone());
                        keep(&mut out, f, budget)?;
                        pictures.placed.push((id, rid));
                    }
                }
                "p" => {
                    if in_cell {
                        if !cell.text.is_empty() && !cell.text.ends_with(' ') {
                            cell.text.push(' ');
                        }
                    } else {
                        flush(
                            &mut out,
                            &mut text,
                            (
                                page,
                                shape,
                                (para_bullet || para_level > 0).then_some(para_level),
                            ),
                            &mut subtitled,
                            budget,
                        )?;
                        para_bullet = false;
                        para_level = 0;
                    }
                }
                // Each cell and row is spent as it is kept, not when the
                // table ends: a megabyte zipped of `<a:tc></a:tc>` held
                // gigabytes of cells before its grid was spent.
                "tc" => {
                    in_cell = false;
                    budget.spend_cells(1)?;
                    held += 1;
                    row.push(std::mem::take(&mut cell));
                }
                "tr" => {
                    budget.spend_cells(1)?;
                    held += 1;
                    rows.push(std::mem::take(&mut row));
                }
                "tbl" => {
                    in_table = in_table.saturating_sub(1);
                    if in_table == 0 {
                        let rows = std::mem::take(&mut rows);
                        emit_table(&mut out, rows, page, std::mem::take(&mut held), budget)?;
                    }
                }
                "sp" => {
                    // A shape's title-ness does not leak into the next shape.
                    flush(
                        &mut out,
                        &mut text,
                        (page, shape, None),
                        &mut subtitled,
                        budget,
                    )?;
                    shape = Shape::Body;
                }
                _ => {}
            },
            _ => {}
        }
        buf.clear();
    }
    flush(
        &mut out,
        &mut text,
        (page, Shape::Body, None),
        &mut subtitled,
        budget,
    )?;
    // A subtitle follows its title, whichever shape the slide lists first:
    // the subtitle and what the slide lists after it, up to the title, go
    // after the title. With no title it subtitles nothing, and is text.
    match (
        out.iter().position(|e| e.kind == "doco:Subtitle"),
        out.iter().position(|e| e.kind == "doco:Title"),
    ) {
        (Some(s), Some(t)) if s < t => {
            let run: Vec<Element> = out.drain(s..t).collect();
            out.splice(s + 1..s + 1, run);
        }
        (Some(s), None) => out[s].kind = "doco:Paragraph".into(),
        _ => {}
    }
    Ok(out)
}

/// Parse a slide's notes part into the elements of its speaker notes,
/// tagged with the slide's index as `page` and `notes_for`.
///
/// The notes are the page's `body` placeholder: paragraphs, and list items
/// where a paragraph carries a bullet or an outline level, as on a slide.
/// The rest of a notes page is the slide's picture, its number, and the
/// header, footer and date the notes master repeats on every page.
pub fn parse_notes_xml(xml: &str, page: usize) -> Result<Vec<Element>, PptxError> {
    parse_notes(xml, page, &mut Budget::default())
}

/// [`parse_notes_xml`], what the notes make spent from the deck's `budget`
/// as it is made, as a slide's text is.
fn parse_notes(xml: &str, page: usize, budget: &mut Budget) -> Result<Vec<Element>, PptxError> {
    let mut r = Reader::from_str(xml);
    r.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out: Vec<Element> = Vec::new();
    let mut text = String::new();
    let mut in_text = false;
    let mut in_body = false;
    let mut para_level = 0usize;
    let mut para_bullet = false;
    loop {
        match r.read_event_into(&mut buf) {
            Err(e) => return Err(PptxError::Xml(e.to_string())),
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local(e.name().as_ref()) {
                "sp" => in_body = false,
                "ph" => in_body = attr(&e, "type").as_deref() == Some("body"),
                "t" => in_text = in_body,
                "br" if in_body => text.push(' '),
                "pPr" => {
                    para_level = attr(&e, "lvl").and_then(|v| v.parse().ok()).unwrap_or(0);
                }
                "buChar" | "buAutoNum" => para_bullet = true,
                "buNone" => para_bullet = false,
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if in_text {
                    text.push_str(&t.unescape().unwrap_or_default());
                }
            }
            Ok(Event::End(e)) => match local(e.name().as_ref()) {
                "t" => in_text = false,
                "p" => {
                    if in_body {
                        let item = (para_bullet || para_level > 0).then_some(para_level);
                        flush(
                            &mut out,
                            &mut text,
                            (page, Shape::Body, item),
                            &mut false,
                            budget,
                        )?;
                    }
                    text.clear();
                    para_bullet = false;
                    para_level = 0;
                }
                "sp" => {
                    text.clear();
                    in_body = false;
                }
                _ => {}
            },
            _ => {}
        }
        buf.clear();
    }
    for e in &mut out {
        e.notes_for = Some(page);
    }
    Ok(out)
}

fn push(text: &mut String, cell: &mut Cell, in_cell: bool, s: &str) {
    if in_cell {
        cell.text.push_str(s);
    } else {
        text.push_str(s);
    }
}

fn element(kind: &str, text: String, level: Option<usize>, page: usize) -> Element {
    Element {
        page,
        level,
        ..Element::new(kind, text, "pptx", "pptx")
    }
}

/// What a shape's text is, by its placeholder type.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Body,
    /// A slide's title: the deck's section heading.
    SlideTitle,
    /// The title on the deck's title slide: the deck's own.
    DeckTitle,
    /// The subtitle on the deck's title slide: the deck's subtitle, its
    /// first paragraph. The ones after it (a presenter, a date under the
    /// subtitle) are text.
    DeckSubtitle,
}

/// `e` kept, it and its text spent from `budget` first.
fn keep(out: &mut Vec<Element>, e: Element, budget: &mut Budget) -> Result<(), TooLarge> {
    budget.spend_elements(1)?;
    budget.spend_text(&e.text)?;
    out.push(e);
    Ok(())
}

/// A table's element, its cells that hold text and their text spent from
/// `budget` (its grid was, before it was made), and what DoCO copies of
/// its cells.
fn spend_table(e: &Element, budget: &mut Budget) -> Result<(), TooLarge> {
    budget.spend_elements(1)?;
    budget.spend_cell_texts(e.cells.iter().flatten().flatten().map(String::as_str))?;
    budget.spend_copies(e)
}

/// The text gathered in `buf` as an element of the slide `page`, by the
/// shape it is in. `item` is a list item's depth, its paragraph's outline
/// level `lvl`, for a paragraph read as one.
fn flush(
    out: &mut Vec<Element>,
    buf: &mut String,
    (page, shape, item): (usize, Shape, Option<usize>),
    subtitled: &mut bool,
    budget: &mut Budget,
) -> Result<(), TooLarge> {
    let t = std::mem::take(buf)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if t.is_empty() {
        return Ok(());
    }
    let e = if shape == Shape::DeckTitle {
        element("doco:Title", t, None, page)
    } else if shape == Shape::DeckSubtitle && !*subtitled {
        *subtitled = true;
        element("doco:Subtitle", t, None, page)
    } else if shape == Shape::SlideTitle {
        element("doco:SectionTitle", t, Some(1), page)
    } else if let Some(depth) = item {
        Element {
            depth,
            ..element("doc:ListItem", t, None, page)
        }
    } else {
        element("doco:Paragraph", t, None, page)
    };
    keep(out, e, budget)
}

/// A table's rows as a `doco:Table`, its grid (its rows padded to its
/// widest) spent from `budget` before it is made, but for the cells and
/// rows `held` as they were read, spent already.
fn emit_table(
    out: &mut Vec<Element>,
    rows: Vec<Vec<Cell>>,
    page: usize,
    held: u64,
    budget: &mut Budget,
) -> Result<(), TooLarge> {
    let rows: Vec<Vec<Cell>> = rows.into_iter().filter(|r| !r.is_empty()).collect();
    if rows.is_empty() {
        return Ok(());
    }
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if width == 0 {
        return Ok(());
    }
    let n = rows.len();
    budget.spend_cells((n as u64).saturating_mul(width as u64).saturating_sub(held))?;
    let mut grid = vec![String::new(); n * width];
    let mut m_left = vec![false; n * width];
    let mut m_down = vec![false; n * width];
    for (r, cells) in rows.iter().enumerate() {
        for (c, cell) in cells.iter().enumerate().take(width) {
            grid[r * width + c] = cell.text.split_whitespace().collect::<Vec<_>>().join(" ");
            // PowerPoint emits every grid cell and marks continuations, so
            // the flags come straight off the cell rather than from spans.
            if cell.h_continue && c > 0 {
                m_left[r * width + c] = true;
            }
            if cell.v_continue && r > 0 {
                m_down[r * width + c] = true;
            }
            // A span is cut at the grid's edge.
            for k in 1..cell.span.max(1).min(width - c) {
                m_left[r * width + c + k] = true;
            }
        }
    }
    let cells: Vec<Vec<String>> = (0..n)
        .map(|r| grid[r * width..(r + 1) * width].to_vec())
        .collect();
    let text = cells
        .iter()
        .map(|r| r.join(" | "))
        .collect::<Vec<_>>()
        .join("\n");
    let mut e = element("doco:Table", text, None, page);
    e.header_rows = Some(1.min(n));
    e.cells = Some(cells);
    e.merged_left = m_left.iter().any(|x| *x).then_some(m_left);
    e.merged_down = m_down.iter().any(|x| *x).then_some(m_down);
    spend_table(&e, budget)?;
    out.push(e);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluree_doc_model::scaling::assert_linear;

    const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;

    fn slide(body: &str) -> String {
        format!("<p:sld {NS}><p:cSld><p:spTree>{body}</p:spTree></p:cSld></p:sld>")
    }

    fn shape(ph: Option<&str>, paras: &str) -> String {
        let nv = ph
            .map(|t| format!("<p:nvSpPr><p:nvPr><p:ph type=\"{t}\"/></p:nvPr></p:nvSpPr>"))
            .unwrap_or_default();
        format!("<p:sp>{nv}<p:txBody>{paras}</p:txBody></p:sp>")
    }

    fn para(text: &str) -> String {
        format!("<a:p><a:r><a:t>{text}</a:t></a:r></a:p>")
    }

    #[test]
    fn a_subtitle_of_many_paragraphs_is_read_in_linear_time() {
        // Each paragraph after the first looked for a subtitle among the
        // slide's elements so far, past a title of `n` paragraphs.
        fluree_doc_model::scaling::assert_linear(
            "a subtitle's paragraphs",
            5_000,
            |n| {
                slide(&format!(
                    "{}{}",
                    shape(Some("ctrTitle"), &para("Quarterly Review").repeat(n)),
                    shape(Some("subTitle"), &para("Q3 2026").repeat(n))
                ))
            },
            |x| assert!(parse_slide_xml(x, 0).is_ok()),
        );
    }

    #[test]
    fn the_title_slides_title_is_the_decks() {
        let first = slide(&format!(
            "{}{}",
            shape(Some("ctrTitle"), &para("Quarterly Review")),
            shape(Some("subTitle"), &para("Q3 2026"))
        ));
        let els = parse_slide_xml(&first, 0).unwrap();
        assert_eq!(els[0].kind, "doco:Title");
        assert_eq!(els[1].kind, "doco:Subtitle");
        // Listed before the title, the subtitle still follows it, and the
        // subtitle's next paragraph is text.
        let first = slide(&format!(
            "{}{}",
            shape(
                Some("subTitle"),
                &format!("{}{}", para("Q3 2026"), para("Ada Park"))
            ),
            shape(Some("ctrTitle"), &para("Quarterly Review")),
        ));
        let kinds: Vec<(String, String)> = parse_slide_xml(&first, 0)
            .unwrap()
            .into_iter()
            .map(|e| (e.kind, e.text))
            .collect();
        assert_eq!(
            kinds,
            [
                ("doco:Title".to_string(), "Quarterly Review".to_string()),
                ("doco:Subtitle".to_string(), "Q3 2026".to_string()),
                ("doco:Paragraph".to_string(), "Ada Park".to_string()),
            ]
        );
        // A later title slide, a section divider, is a heading like any
        // slide's title.
        let later = slide(&shape(Some("ctrTitle"), &para("Appendix")));
        assert_eq!(
            parse_slide_xml(&later, 7).unwrap()[0].kind,
            "doco:SectionTitle"
        );
    }

    #[test]
    fn slide_numbers_order_the_deck_not_the_archive() {
        assert_eq!(slide_number("ppt/slides/slide10.xml"), Some(10));
        assert_eq!(slide_number("ppt/slides/slide2.xml"), Some(2));
        assert_eq!(slide_number("ppt/slideLayouts/slideLayout2.xml"), None);
        assert_eq!(slide_number("ppt/notesSlides/notesSlide1.xml"), None);
        let mut v = [("slide10", 10), ("slide2", 2)];
        v.sort_by_key(|(_, n)| *n);
        assert_eq!(v[0].1, 2, "slide10 must not sort before slide2");
    }

    #[test]
    fn a_title_placeholder_is_the_slides_heading() {
        let x = slide(&format!(
            "{}{}",
            shape(Some("title"), &para("Quarterly Review")),
            shape(None, &para("Revenue grew."))
        ));
        let els = parse_slide_xml(&x, 3).unwrap();
        assert_eq!(els[0].kind, "doco:SectionTitle");
        assert_eq!(els[0].text, "Quarterly Review");
        assert_eq!(els[1].kind, "doco:Paragraph");
        assert!(els.iter().all(|e| e.page == 3), "slide index is the page");
    }

    #[test]
    fn bulleted_and_outlined_paragraphs_are_list_items() {
        let x = slide(&shape(
            None,
            "<a:p><a:pPr><a:buChar a:char=\"•\"/></a:pPr><a:r><a:t>bullet</a:t></a:r></a:p>\
             <a:p><a:pPr lvl=\"1\"/><a:r><a:t>indented</a:t></a:r></a:p>",
        ));
        let els = parse_slide_xml(&x, 0).unwrap();
        assert_eq!(els[0].kind, "doc:ListItem");
        assert_eq!(els[1].kind, "doc:ListItem");
        // An outline level is a list item's depth.
        assert_eq!((els[0].depth, els[1].depth), (0, 1));
    }

    #[test]
    fn tables_carry_declared_merges() {
        let x = slide(&format!(
            "<p:graphicFrame><a:graphic><a:graphicData><a:tbl>\
               <a:tr><a:tc><a:txBody>{}</a:txBody></a:tc>\
                     <a:tc hMerge=\"1\"><a:txBody>{}</a:txBody></a:tc></a:tr>\
               <a:tr><a:tc><a:txBody>{}</a:txBody></a:tc>\
                     <a:tc><a:txBody>{}</a:txBody></a:tc></a:tr>\
             </a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
            para("Banner"),
            para(""),
            para("A"),
            para("B")
        ));
        let els = parse_slide_xml(&x, 0).unwrap();
        let t = els.iter().find(|e| e.kind == "doco:Table").unwrap();
        assert_eq!(t.cells.as_ref().unwrap()[1], vec!["A", "B"]);
        assert!(t.merged_left.as_ref().expect("hMerge recorded")[1]);
    }

    /// A chart part as PowerPoint writes it: the plotted values are cached
    /// beside the formula that produced them.
    fn chart_xml(series: &str) -> String {
        format!(
            "<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\">\
               <c:chart><c:title><c:tx><c:rich><a:p><a:r><a:t>Employees by region</a:t></a:r></a:p></c:rich></c:tx></c:title>\
               <c:plotArea>{series}</c:plotArea></c:chart></c:chartSpace>"
        )
    }

    fn ser(name: &str, cats: &[&str], vals: &[&str]) -> String {
        let pts = |v: &[&str]| {
            v.iter()
                .enumerate()
                .map(|(i, x)| format!("<c:pt idx=\"{i}\"><c:v>{x}</c:v></c:pt>"))
                .collect::<String>()
        };
        format!(
            "<c:ser><c:tx><c:strRef><c:f>Sheet1!$B$1</c:f><c:strCache><c:pt idx=\"0\"><c:v>{name}</c:v></c:pt></c:strCache></c:strRef></c:tx>\
             <c:cat><c:strRef><c:f>Sheet1!$A$2</c:f><c:strCache>{}</c:strCache></c:strRef></c:cat>\
             <c:val><c:numRef><c:f>Sheet1!$B$2</c:f><c:numCache>{}</c:numCache></c:numRef></c:val></c:ser>",
            pts(cats),
            pts(vals)
        )
    }

    #[test]
    fn a_chart_yields_its_categories_paired_with_values() {
        // The pairing a printed chart destroys: in a deck it is declared.
        let x = chart_xml(&ser(
            "Share",
            &["North America", "EMEA", "Asia Pacific"],
            &["34.5", "28.0", "17.5"],
        ));
        let chart = parse_chart_xml(&x).unwrap().expect("series found");
        let (title, cats, series) = &chart;
        assert_eq!(title, "Employees by region");
        assert_eq!(*cats, ["North America", "EMEA", "Asia Pacific"]);
        assert_eq!(series.len(), 1);
        assert_eq!(series[0].0, "Share");
        // A cache with no format code shows its numbers in General, as the
        // chart does: `28.0` is `28`.
        assert_eq!(series[0].1, ["34.5", "28", "17.5"]);

        let els = chart_element(&chart, 0, &mut Budget::default()).unwrap();
        let t = els.iter().find(|e| e.kind == "doco:Table").unwrap();
        let cells = t.cells.as_ref().unwrap();
        assert_eq!(cells[0], vec!["", "Share"]);
        assert_eq!(cells[2], vec!["EMEA", "28"], "EMEA keeps its own value");
        assert_eq!(t.evidence, "pptx-chart");
    }

    #[test]
    fn multiple_series_become_multiple_columns() {
        let x = chart_xml(&format!(
            "{}{}",
            ser("Americas", &["2023", "2024"], &["31.2", "34.5"]),
            ser("EMEA", &["2023", "2024"], &["24.1", "28.0"])
        ));
        let chart = parse_chart_xml(&x).unwrap().unwrap();
        let (_, cats, series) = &chart;
        assert_eq!(cats, &["2023", "2024"], "categories are read once");
        assert_eq!(series.len(), 2);
        let els = chart_element(&chart, 0, &mut Budget::default()).unwrap();
        let t = els.iter().find(|e| e.kind == "doco:Table").unwrap();
        let cells = t.cells.as_ref().unwrap();
        assert_eq!(cells[0], vec!["", "Americas", "EMEA"]);
        assert_eq!(cells[2], vec!["2024", "34.5", "28"]);
    }

    #[test]
    fn a_part_with_no_series_is_not_a_chart() {
        assert!(parse_chart_xml("<c:chartSpace/>").unwrap().is_none());
    }

    #[test]
    fn a_chart_keeps_each_point_at_its_index() {
        // B has no value: PowerPoint writes no point for it, and C's value
        // must not move up to B.
        let x = chart_xml(
            "<c:ser><c:tx><c:v>Revenue</c:v></c:tx>\
             <c:cat><c:strLit><c:ptCount val=\"3\"/><c:pt idx=\"0\"><c:v>A</c:v></c:pt>\
             <c:pt idx=\"1\"><c:v>B</c:v></c:pt><c:pt idx=\"2\"><c:v>C</c:v></c:pt></c:strLit></c:cat>\
             <c:val><c:numLit><c:ptCount val=\"3\"/><c:pt idx=\"0\"><c:v>10</c:v></c:pt>\
             <c:pt idx=\"2\"><c:v>30</c:v></c:pt></c:numLit></c:val></c:ser>",
        );
        let (_, cats, series) = parse_chart_xml(&x).unwrap().unwrap();
        assert_eq!(cats, ["A", "B", "C"]);
        assert_eq!(series[0].1, ["10", "", "30"]);
        // A trailing point left out still has its row.
        let x = chart_xml(
            "<c:ser><c:cat><c:strLit><c:ptCount val=\"2\"/><c:pt idx=\"0\"><c:v>A</c:v></c:pt>\
             <c:pt idx=\"1\"><c:v>B</c:v></c:pt></c:strLit></c:cat>\
             <c:val><c:numLit><c:ptCount val=\"2\"/><c:pt idx=\"0\"><c:v>5</c:v></c:pt></c:numLit></c:val></c:ser>",
        );
        assert_eq!(parse_chart_xml(&x).unwrap().unwrap().2[0].1, ["5", ""]);
    }

    #[test]
    fn a_charts_cache_reads_as_the_chart_shows_it() {
        // Monthly categories stored as serial days under a date format, one
        // point naming its own; values under General, one with a computed
        // value's last binary digits.
        let x = chart_xml(
            "<c:ser><c:tx><c:strRef><c:f>Sheet1!$B$1</c:f><c:strCache><c:pt idx=\"0\"><c:v>Share</c:v></c:pt></c:strCache></c:strRef></c:tx>\
             <c:cat><c:numRef><c:f>Sheet1!$A$2:$A$3</c:f><c:numCache><c:formatCode>d\\-mmm\\-yy</c:formatCode><c:ptCount val=\"2\"/>\
             <c:pt idx=\"0\" formatCode=\"mmm\\-yy\"><c:v>36526</c:v></c:pt><c:pt idx=\"1\"><c:v>36557</c:v></c:pt></c:numCache></c:numRef></c:cat>\
             <c:val><c:numRef><c:f>Sheet1!$B$2:$B$3</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"2\"/>\
             <c:pt idx=\"0\"><c:v>6.2432000000000015E-2</c:v></c:pt><c:pt idx=\"1\"><c:v>9.3014240000000008</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>",
        );
        let chart = parse_chart(&x, &mut Budget::default()).unwrap().unwrap();
        assert_eq!(chart.categories, ["2000-01-01", "2000-02-01"]);
        assert_eq!(chart.series[0].1, ["0.062432", "9.301424"]);
        // What it stores is kept, at full precision, typed.
        let d = chart.series_datums[0][0].as_ref().unwrap();
        assert_eq!(
            (d.datatype, d.value.as_str()),
            ("xsd:decimal", "0.062432000000000015")
        );
        assert_eq!(
            chart.category_datums[0].as_ref().unwrap().datatype,
            "xsd:date"
        );
        let table = chart_table(&chart, 0, &mut Budget::default()).unwrap();
        let t = table.iter().find(|e| e.kind == "doco:Table").unwrap();
        assert_eq!(t.cells.as_ref().unwrap()[1], ["2000-01-01", "0.062432"]);
        assert!(t.datums.as_ref().unwrap()[0].iter().all(Option::is_none));
    }

    #[test]
    fn a_series_whose_cells_were_deleted_is_no_column() {
        let series = |name_f: &str, val_f: &str, name: &str| {
            format!(
                "<c:ser><c:tx><c:strRef><c:f>{name_f}</c:f><c:strCache><c:pt idx=\"0\"><c:v>{name}</c:v></c:pt></c:strCache></c:strRef></c:tx>\
                 <c:cat><c:strLit><c:pt idx=\"0\"><c:v>2025</c:v></c:pt></c:strLit></c:cat>\
                 <c:val><c:numRef><c:f>{val_f}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:pt idx=\"0\"><c:v>1</c:v></c:pt></c:numCache></c:numRef></c:val></c:ser>"
            )
        };
        let x = chart_xml(&format!(
            "{}{}{}",
            series("Sheet1!$A$2", "Sheet1!$B$2", "Reference"),
            // Name and values both point at deleted cells: it plots nothing.
            series("Sheet1!#REF!", "Sheet1!#REF!", "#REF!"),
            // Its name alone does: a column without a name.
            series("Sheet1!#REF!", "Sheet1!$B$4", "#REF!"),
        ));
        let (_, _, series) = parse_chart_xml(&x).unwrap().unwrap();
        let names: Vec<&str> = series.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["Reference", ""]);
    }

    #[test]
    fn a_multi_level_axis_reads_the_level_next_to_the_plot() {
        let x = chart_xml(
            "<c:ser><c:cat><c:multiLvlStrRef><c:multiLvlStrCache><c:ptCount val=\"2\"/>\
             <c:lvl><c:pt idx=\"0\"><c:v>Q1</c:v></c:pt><c:pt idx=\"1\"><c:v>Q2</c:v></c:pt></c:lvl>\
             <c:lvl><c:pt idx=\"0\"><c:v>2026</c:v></c:pt></c:lvl>\
             </c:multiLvlStrCache></c:multiLvlStrRef></c:cat>\
             <c:val><c:numLit><c:pt idx=\"0\"><c:v>1</c:v></c:pt><c:pt idx=\"1\"><c:v>2</c:v></c:pt></c:numLit></c:val></c:ser>",
        );
        assert_eq!(parse_chart_xml(&x).unwrap().unwrap().1, ["Q1", "Q2"]);
    }

    #[test]
    fn a_charts_declared_points_are_spent_before_they_are_made() {
        // One series declaring 100,000 points it does not write: refused
        // by a budget of 8,192 cells before its values are laid out.
        let x = chart_xml(
            "<c:ser><c:val><c:numCache><c:ptCount val=\"100000\"/></c:numCache></c:val></c:ser>",
        );
        let mut small = Budget::new(8_192 * fluree_doc_model::budget::CELL_BYTES, 0);
        assert!(parse_chart(&x, &mut small).is_err());
        assert!(parse_chart(&x, &mut Budget::default()).unwrap().is_some());
    }

    #[test]
    fn a_tables_cell_costs_what_a_sheets_does() {
        use fluree_doc_model::budget::{Output, ELEMENT_BYTES, FLAT_CELL_BYTES, TEXT_BYTES};
        let mut e = Element::new("doco:Table", String::new(), "pptx", "pptx");
        e.cells = Some(vec![vec!["ab".into(), String::new()]]);
        let spend =
            |output, memory| spend_table(&e, &mut Budget::new(memory, 0).for_output(output));
        // The table, and its cell that holds text written once in its row,
        // or as a node of its own in DoCO, a node at a time, at the same
        // cost; its grid was spent as it was made.
        let need = ELEMENT_BYTES + FLAT_CELL_BYTES + 2 * TEXT_BYTES;
        for output in [Output::Flat, Output::Doco] {
            assert!(spend(output, need).is_ok());
            assert!(spend(output, need - 1).is_err());
        }
    }

    /// A stored package of `parts`.
    fn package(parts: &[(String, String)]) -> Vec<u8> {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, body) in parts {
            z.start_file(name.as_str(), opts).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        buf.into_inner()
    }

    #[test]
    fn a_slide_listed_is_found_among_the_relationships_in_one_lookup() {
        // 20,000 slides listed by an id none of 200,000 relationships has,
        // then one that is: a scan of them all for each listing took 24 s
        // in a release build.
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
        let bytes = |n: usize| {
            let listed: String = (0..n)
                .map(|i| format!("<p:sldId id=\"{}\" r:id=\"rIdXXXXXXX\"/>", 256 + i))
                .collect();
            let others: String = (0..10 * n)
                .map(|i| format!("<Relationship Id=\"rId{i:07}\" Target=\"a\"/>"))
                .collect();
            let parts = vec![
                (
                    "ppt/presentation.xml".to_string(),
                    format!(
                        "<p:presentation {NS}><p:sldIdLst>{listed}\
                     <p:sldId id=\"1\" r:id=\"rId1\"/></p:sldIdLst></p:presentation>"
                    ),
                ),
                (
                    "ppt/_rels/presentation.xml.rels".to_string(),
                    format!(
                        "<Relationships>{others}<Relationship Id=\"rId1\" Type=\"{rel}\" \
                     Target=\"slides/slide1.xml\"/></Relationships>"
                    ),
                ),
                (
                    "ppt/slides/slide1.xml".to_string(),
                    slide(&shape(None, &para("listed"))),
                ),
            ];
            package(&parts)
        };
        assert_linear("slides listed among relationships", 1_000, bytes, |b| {
            parse(b).unwrap();
        });
        let els = parse(&bytes(2_000)).unwrap();
        let texts: Vec<&str> = els.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["listed"]);
    }

    #[test]
    fn a_slide_listed_again_copies_nothing_of_its_parts_name() {
        // 200,000 listings of one slide, of a part name of 60,000
        // characters, a 130 KB .pptx, aborted the process at 8 GB.
        let name = format!("ppt/{}/slide1.xml", "d".repeat(60_000));
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
        let bytes = package(&[
            (
                "ppt/presentation.xml".to_string(),
                format!(
                    "<p:presentation {NS}><p:sldIdLst>{}</p:sldIdLst></p:presentation>",
                    "<p:sldId r:id=\"a\"/>".repeat(100_000)
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels".to_string(),
                format!(
                    "<Relationships><Relationship Id=\"a\" Type=\"{rel}\" Target=\"/{name}\"/>\
                     </Relationships>"
                ),
            ),
            (name, slide("")),
        ]);
        let mut pkg = Package::open(&bytes).unwrap();
        let (parts, slides) = slide_parts(&mut pkg, &mut Budget::default()).unwrap();
        assert_eq!(slides.len(), 100_000);
        assert_eq!(parts.len(), 3);
        assert!(slides.iter().all(|&at| parts[at].ends_with("/slide1.xml")));
    }

    #[test]
    fn a_slides_part_is_found_among_the_packages_in_one_lookup() {
        // 200,000 slides listed by a relationship to a part the package
        // does not hold, among 30,000 parts: a scan of the parts for each
        // listing took 4.7 s in a release build. A deck that lists no part it
        // holds is read in its parts' order.
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
        let bytes = |n: usize| {
            let listed = "<p:sldId id=\"256\" r:id=\"rId1\"/>".repeat(20 * n);
            let mut parts =
                vec![
            (
                "ppt/presentation.xml".to_string(),
                format!("<p:presentation {NS}><p:sldIdLst>{listed}</p:sldIdLst></p:presentation>"),
            ),
            (
                "ppt/_rels/presentation.xml.rels".to_string(),
                format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{rel}\" \
                     Target=\"slides/gone.xml\"/></Relationships>"
                ),
            ),
            (
                "ppt/slides/slide1.xml".to_string(),
                slide(&shape(None, &para("unlisted"))),
            ),
        ];
            parts.extend((0..3 * n).map(|i| (format!("ppt/other/p{i}.xml"), String::new())));
            package(&parts)
        };
        assert_linear("slides listed among parts", 500, bytes, |b| {
            parse(b).unwrap();
        });
        let els = parse(&bytes(1_000)).unwrap();
        let texts: Vec<&str> = els.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["unlisted"]);
    }

    #[test]
    fn a_frames_chart_is_found_among_the_slides_in_one_lookup() {
        // 20,000 frames naming an id none of the slide's 200,000 chart
        // relationships has: a scan of them all for each frame took 24 s in
        // a release build.
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
        let frame = "<p:graphicFrame><a:graphic><a:graphicData>\
                     <c:chart xmlns:c=\"c\" r:id=\"rIdXXXXXXX\"/></a:graphicData></a:graphic></p:graphicFrame>";
        let bytes = |n: usize| {
            let charts: String = (0..10 * n)
            .map(|i| {
                format!(
                    "<Relationship Id=\"rId{i:07}\" Type=\"{rel}\" Target=\"../charts/chart1.xml\"/>"
                )
            })
            .collect();
            let parts = vec![
                (
                    "ppt/charts/chart1.xml".to_string(),
                    chart_xml(&ser("Share", &["EMEA"], &["28.0"])),
                ),
                ("ppt/slides/slide1.xml".to_string(), slide(&frame.repeat(n))),
                (
                    "ppt/slides/_rels/slide1.xml.rels".to_string(),
                    format!("<Relationships>{charts}</Relationships>"),
                ),
            ];
            package(&parts)
        };
        assert_linear("frames among chart relationships", 1_000, bytes, |b| {
            parse(b).unwrap();
        });
        let els = parse(&bytes(2_000)).unwrap();
        assert!(els.iter().all(|e| e.kind != "doco:Table"));
    }

    #[test]
    fn a_slides_relationships_are_read_once_however_often_it_is_listed() {
        // A slide of 200,000 chart relationships listed 200 times: its
        // relationships read and resolved again for each listing, 300,000
        // listed 100 times took 17 s in a release build.
        let chart = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
        let slide_rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
        let frame = "<p:graphicFrame><a:graphic><a:graphicData>\
                     <c:chart xmlns:c=\"c\" r:id=\"rId0000007\"/></a:graphicData></a:graphic></p:graphicFrame>";
        let bytes = |n: usize| {
            let charts: String = (0..1_000 * n)
            .map(|i| {
                format!(
                    "<Relationship Id=\"rId{i:07}\" Type=\"{chart}\" Target=\"../charts/chart1.xml\"/>"
                )
            })
            .collect();
            let listed = "<p:sldId id=\"256\" r:id=\"rIdS\"/>".repeat(n);
            let parts =
                vec![
            (
                "ppt/presentation.xml".to_string(),
                format!("<p:presentation {NS}><p:sldIdLst>{listed}</p:sldIdLst></p:presentation>"),
            ),
            (
                "ppt/_rels/presentation.xml.rels".to_string(),
                format!(
                    "<Relationships><Relationship Id=\"rIdS\" Type=\"{slide_rel}\" \
                     Target=\"slides/slide1.xml\"/></Relationships>"
                ),
            ),
            (
                "ppt/charts/chart1.xml".to_string(),
                chart_xml(&ser("Share", &["EMEA"], &["28.0"])),
            ),
            ("ppt/slides/slide1.xml".to_string(), slide(frame)),
            (
                "ppt/slides/_rels/slide1.xml.rels".to_string(),
                format!("<Relationships>{charts}</Relationships>"),
            ),
        ];
            package(&parts)
        };
        assert_linear("a slide listed many times", 10, bytes, |b| {
            parse(b).unwrap();
        });
        let els = parse(&bytes(20)).unwrap();
        let tables = els.iter().filter(|e| e.kind == "doco:Table").count();
        assert_eq!(tables, 20, "the chart, at each listing");
    }

    #[test]
    fn a_chart_named_by_many_frames_is_read_once() {
        // A chart part of 1 MiB, named by each of 1,300 slides and twice by
        // the first: read once, it spends 2 MiB of the budget; read for
        // each slide, 2.6 GB, past it.
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
        let frame = "<p:graphicFrame><a:graphic><a:graphicData>\
                     <c:chart xmlns:c=\"c\" r:id=\"rId1\"/></a:graphicData></a:graphic></p:graphicFrame>";
        let padded = format!(
            "{}{}",
            ser("Share", &["EMEA"], &["28.0"]),
            " ".repeat(1 << 20)
        );
        let mut parts = vec![("ppt/charts/chart1.xml".to_string(), chart_xml(&padded))];
        let slides = 1_300;
        for k in 1..=slides {
            let frames = if k == 1 { 2 } else { 1 };
            parts.push((
                format!("ppt/slides/slide{k}.xml"),
                slide(&frame.repeat(frames)),
            ));
            parts.push((
                format!("ppt/slides/_rels/slide{k}.xml.rels"),
                format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{rel}\" \
                     Target=\"../charts/chart1.xml\"/></Relationships>"
                ),
            ));
        }
        let els = parse(&package(&parts)).unwrap();
        let tables = els.iter().filter(|e| e.kind == "doco:Table").count();
        assert_eq!(tables, slides + 1, "one table for each frame");
    }

    #[test]
    fn slides_are_read_in_the_decks_order_not_their_parts_names() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
        for (name, body) in [
            (
                "ppt/presentation.xml",
                format!(
                    "<p:presentation {NS}><p:sldIdLst><p:sldId id=\"257\" r:id=\"rId2\"/>\
                     <p:sldId id=\"256\" r:id=\"rId1\"/></p:sldIdLst></p:presentation>"
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{rel}\" Target=\"slides/slide1.xml\"/>\
                     <Relationship Id=\"rId2\" Type=\"{rel}\" Target=\"/ppt/slides/slide1.xml\" TargetMode=\"External\"/>\
                     <Relationship Id=\"rId2\" Type=\"{rel}\" Target=\"/ppt/slides/slide2.xml\"/>\
                     <Relationship Id=\"rId2\" Type=\"{rel}\" Target=\"slides/slide1.xml\"/></Relationships>"
                ),
            ),
            // An id stated again names the first part of the package.
            ("ppt/slides/slide1.xml", slide(&shape(None, &para("moved to second")))),
            ("ppt/slides/slide2.xml", slide(&shape(None, &para("moved to first")))),
        ] {
            z.start_file(name, opts).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let els = parse(buf.get_ref()).unwrap();
        let read: Vec<(usize, &str)> = els.iter().map(|e| (e.page, e.text.as_str())).collect();
        assert_eq!(read, [(0, "moved to first"), (1, "moved to second")]);
    }

    fn notes_page(body: &str) -> String {
        format!("<p:notes {NS}><p:cSld><p:spTree>{body}</p:spTree></p:cSld></p:notes>")
    }

    #[test]
    fn a_notes_page_is_read_from_its_body_placeholder() {
        let x = notes_page(&format!(
            "{}{}{}{}{}",
            shape(Some("sldImg"), ""),
            shape(
                Some("body"),
                &format!(
                    "{}<a:p><a:pPr><a:buChar char=\"•\"/></a:pPr><a:r><a:t>A point</a:t></a:r></a:p>",
                    para("What the presenter says.")
                )
            ),
            shape(Some("sldNum"), &para("4")),
            shape(Some("ftr"), &para("Footer")),
            shape(None, &para("4")),
        ));
        let els = parse_notes_xml(&x, 3).unwrap();
        let read: Vec<(&str, &str)> = els
            .iter()
            .map(|e| (e.kind.as_str(), e.text.as_str()))
            .collect();
        assert_eq!(
            read,
            [
                ("doco:Paragraph", "What the presenter says."),
                ("doc:ListItem", "A point")
            ]
        );
        assert!(els.iter().all(|e| e.notes_for == Some(3) && e.page == 3));
    }

    #[test]
    fn a_slides_notes_follow_the_last_slide_by_its_own_relationship() {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let base = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let notes_rel = |target: &str| {
            format!(
                "<Relationships><Relationship Id=\"rId9\" Type=\"{base}/notesSlide\" \
                 Target=\"../notesSlides/{target}\"/></Relationships>"
            )
        };
        for (name, body) in [
            (
                "ppt/presentation.xml",
                format!(
                    "<p:presentation {NS}><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId1\"/>\
                     <p:sldId id=\"257\" r:id=\"rId2\"/></p:sldIdLst></p:presentation>"
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{base}/slide\" Target=\"slides/slide1.xml\"/>\
                     <Relationship Id=\"rId2\" Type=\"{base}/slide\" Target=\"slides/slide2.xml\"/></Relationships>"
                ),
            ),
            ("ppt/slides/slide1.xml", slide(&shape(None, &para("Slide one")))),
            ("ppt/slides/slide2.xml", slide(&shape(None, &para("Slide two")))),
            // Named the other way round: the relationship says whose they are.
            ("ppt/slides/_rels/slide1.xml.rels", notes_rel("notesSlide2.xml")),
            ("ppt/slides/_rels/slide2.xml.rels", notes_rel("notesSlide1.xml")),
            ("ppt/notesSlides/notesSlide2.xml", notes_page(&shape(Some("body"), &para("About one")))),
            ("ppt/notesSlides/notesSlide1.xml", notes_page(&shape(Some("body"), &para("About two")))),
        ] {
            z.start_file(name, opts).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let els = parse(buf.get_ref()).unwrap();
        let read: Vec<(&str, Option<usize>)> =
            els.iter().map(|e| (e.text.as_str(), e.notes_for)).collect();
        assert_eq!(
            read,
            [
                ("Slide one", None),
                ("Slide two", None),
                ("About one", Some(0)),
                ("About two", Some(1))
            ]
        );
    }

    #[test]
    fn nothing_claims_geometry() {
        let x = slide(&shape(Some("title"), &para("T")));
        let els = parse_slide_xml(&x, 0).unwrap();
        assert!(els.iter().all(|e| e.bbox.is_none()));
        assert!(els.iter().all(|e| e.provenance == "pptx"));
    }

    #[test]
    fn a_non_archive_is_an_error_not_a_panic() {
        assert!(parse(b"not a zip").is_err());
    }

    /// A slide with a table of one column: `first`, then `rows - 1` cells
    /// continuing it (`vMerge`).
    fn merged_down(first: &str, rows: usize) -> String {
        let row = |attr: &str, text: &str| {
            format!(
                "<a:tr><a:tc{attr}><a:txBody>{}</a:txBody></a:tc></a:tr>",
                para(text)
            )
        };
        slide(&format!(
            "<p:graphicFrame><a:graphic><a:graphicData><a:tbl>{}{}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
            row("", first),
            row(" vMerge=\"1\"", "").repeat(rows - 1)
        ))
    }

    #[test]
    fn a_long_value_merged_down_is_refused_rather_than_copied_into_each_row() {
        let long = "y".repeat(200_000);
        assert!(parse_slide_xml(&merged_down(&long, 3), 0).is_ok());
        let err = parse_slide_xml(&merged_down(&long, 3_000), 0).unwrap_err();
        assert!(matches!(err, PptxError::TooLarge(_)), "{err}");
    }

    #[test]
    fn a_span_past_the_grid_is_cut_at_its_edge() {
        // A span of 2^63 columns over a table two wide marks one.
        let x = slide(&format!(
            "<p:graphicFrame><a:graphic><a:graphicData><a:tbl>\
               <a:tr><a:tc gridSpan=\"9223372036854775807\"><a:txBody>{}</a:txBody></a:tc>\
                     <a:tc hMerge=\"1\"><a:txBody>{}</a:txBody></a:tc></a:tr>\
             </a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
            para("Banner"),
            para("")
        ));
        let els = parse_slide_xml(&x, 0).unwrap();
        let t = els.iter().find(|e| e.kind == "doco:Table").unwrap();
        assert_eq!(*t.merged_left.as_ref().unwrap(), [false, true]);
    }

    #[test]
    fn a_tables_grid_is_spent_before_it_is_made() {
        // One row of 4,000 cells over 4,000 rows of one: sixteen million
        // cells of padding.
        let wide = format!("<a:tr>{}</a:tr>", "<a:tc></a:tc>".repeat(4_000));
        let tall = "<a:tr><a:tc></a:tc></a:tr>".repeat(4_000);
        let x = slide(&format!(
            "<p:graphicFrame><a:graphic><a:graphicData><a:tbl>{wide}{tall}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"
        ));
        let mut small = Budget::new(1 << 30, 0);
        let err = parse_slide(&x, 0, &|_| None, &mut Pictures::default(), &mut small).unwrap_err();
        assert!(matches!(err, PptxError::TooLarge(_)), "{err}");
    }

    #[test]
    fn a_tables_cells_are_spent_as_they_are_read() {
        // 100,000 empty cells in a table that never ends: held until it did,
        // and never spent, they are refused by a budget of 10,000 as they
        // are read. A megabyte zipped of them held gigabytes.
        let cells = "<a:tc></a:tc>".repeat(100_000);
        let open = slide(&format!(
            "<p:graphicFrame><a:graphic><a:graphicData><a:tbl><a:tr>{cells}"
        ));
        let cell = fluree_doc_model::budget::CELL_BYTES;
        let mut small = Budget::new(10_000 * cell, 0);
        let err =
            parse_slide(&open, 0, &|_| None, &mut Pictures::default(), &mut small).unwrap_err();
        assert!(matches!(err, PptxError::TooLarge(_)), "{err}");
        // A table that ends is spent at its grid, what it was spent at as
        // it was read part of it, not on top: 3,000 cells and 1,000 rows
        // read, a grid of 3,000, the table's element, and the 2,997 empty
        // cells under its header DoCO writes as nodes all the same, each
        // written once made, at a cell's cost.
        let rows = "<a:tr><a:tc></a:tc><a:tc></a:tc><a:tc></a:tc></a:tr>".repeat(1_000);
        let x = slide(&format!(
            "<p:graphicFrame><a:graphic><a:graphicData><a:tbl>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"
        ));
        let (node, element) = (
            fluree_doc_model::budget::FLAT_CELL_BYTES,
            fluree_doc_model::budget::ELEMENT_BYTES,
        );
        let mut fits = Budget::new(4_100 * cell + element + 3_000 * node, 0);
        parse_slide(&x, 0, &|_| None, &mut Pictures::default(), &mut fits).unwrap();
        // Those nodes are spent: a budget short of them refuses it.
        let mut short = Budget::new(4_100 * cell + element + 2_000 * node, 0);
        let err = parse_slide(&x, 0, &|_| None, &mut Pictures::default(), &mut short).unwrap_err();
        assert!(matches!(err, PptxError::TooLarge(_)), "{err}");
    }

    #[test]
    fn a_picture_on_a_slide_is_a_figure_whose_image_is_listed_by_its_part() {
        let image = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
        let slide_rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
        let pic = |rid: &str, alt: &str| {
            format!(
                "<p:pic><p:nvPicPr><p:cNvPr id=\"4\" name=\"Picture 3\" descr=\"{alt}\"/></p:nvPicPr>\
                 <p:blipFill><a:blip r:embed=\"{rid}\"/></p:blipFill></p:pic>"
            )
        };
        // A shape filled with a picture is decoration: not listed.
        let filled =
            "<p:sp><p:spPr><a:blipFill><a:blip r:embed=\"rId2\"/></a:blipFill></p:spPr></p:sp>";
        let parts = vec![
            (
                "ppt/presentation.xml".to_string(),
                format!(
                    "<p:presentation {NS}><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId1\"/>\
                     <p:sldId id=\"257\" r:id=\"rId2\"/></p:sldIdLst></p:presentation>"
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels".to_string(),
                format!(
                    "<Relationships><Relationship Id=\"rId1\" Type=\"{slide_rel}\" Target=\"slides/slide1.xml\"/>\
                     <Relationship Id=\"rId2\" Type=\"{slide_rel}\" Target=\"slides/slide2.xml\"/></Relationships>"
                ),
            ),
            (
                "ppt/slides/slide1.xml".to_string(),
                slide(&format!(
                    "{}{}{filled}",
                    shape(None, &para("Our harbour")),
                    pic("rId2", "A harbour\n at dusk")
                )),
            ),
            (
                "ppt/slides/_rels/slide1.xml.rels".to_string(),
                format!(
                    "<Relationships><Relationship Id=\"rId2\" Type=\"{image}\" Target=\"../media/image1.png\"/></Relationships>"
                ),
            ),
            (
                "ppt/slides/slide2.xml".to_string(),
                slide(&format!(
                    "{}{}<p:pic><p:nvPicPr><p:cNvPr id=\"9\" name=\"Linked\" title=\"Map\"/></p:nvPicPr>\
                     <p:blipFill><a:blip r:link=\"rId6\"/></p:blipFill></p:pic><p:pic/>",
                    pic("rId5", ""),
                    pic("rId9", "gone")
                )),
            ),
            (
                "ppt/slides/_rels/slide2.xml.rels".to_string(),
                format!(
                    "<Relationships><Relationship Id=\"rId5\" Type=\"{image}\" Target=\"../media/image1.png\"/>\
                     <Relationship Id=\"rId6\" Type=\"{image}\" Target=\"https://example.org/map.png\" TargetMode=\"External\"/></Relationships>"
                ),
            ),
            ("ppt/media/image1.png".to_string(), "not really a png".to_string()),
        ];
        let bytes = package(&parts);
        let mut pkg = Package::open(&bytes).unwrap();
        let (els, _, media) = parse_package_within(&mut pkg, &mut Budget::default()).unwrap();
        let figures: Vec<(&str, Option<&str>, usize)> = els
            .iter()
            .filter(|e| e.kind == "doco:Figure")
            .map(|e| (e.text.as_str(), e.figure.as_deref(), e.page))
            .collect();
        assert_eq!(
            figures,
            [
                ("A harbour at dusk", Some("figure-0-1"), 0),
                ("", Some("figure-1-2"), 1),
                ("gone", Some("figure-1-3"), 1),
                ("Map", Some("figure-1-4"), 1),
            ]
        );
        let listed: Vec<(&str, &fluree_doc_model::MediaSource, String)> = media
            .iter()
            .map(|m| (m.figure.as_str(), &m.source, m.tag()))
            .collect();
        use fluree_doc_model::MediaSource::{External, Missing, Part};
        assert_eq!(
            listed,
            [
                (
                    "figure-0-1",
                    &Part("ppt/media/image1.png".into()),
                    "m1".to_string()
                ),
                (
                    "figure-1-2",
                    &Part("ppt/media/image1.png".into()),
                    "m2".to_string()
                ),
                ("figure-1-3", &Missing("rId9".into()), "m3".to_string()),
                (
                    "figure-1-4",
                    &External("https://example.org/map.png".into()),
                    "m4".to_string()
                ),
            ]
        );
        // The deck's text is as it was: the figure after the slide's text.
        assert_eq!(els[0].text, "Our harbour");
        // Read through `parse`, the same figures.
        let parsed: Vec<(String, Option<String>)> = (parse(&bytes).unwrap().into_iter())
            .map(|e| (e.text, e.figure))
            .collect();
        let read: Vec<(String, Option<String>)> =
            els.into_iter().map(|e| (e.text, e.figure)).collect();
        assert_eq!(parsed, read);
    }

    #[test]
    fn a_picture_a_fallback_repeats_is_listed_once() {
        let pic = |rid: &str| {
            format!("<p:pic><p:blipFill><a:blip r:embed=\"{rid}\"/></p:blipFill></p:pic>")
        };
        let xml = slide(&format!(
            "<mc:AlternateContent><mc:Choice Requires=\"p14\">{}</mc:Choice>\
             <mc:Fallback>{}</mc:Fallback></mc:AlternateContent>\
             <mc:AlternateContent><mc:Choice Requires=\"am3d\"><p:graphicFrame/></mc:Choice>\
             <mc:Fallback>{}</mc:Fallback></mc:AlternateContent>",
            pic("rId1"),
            pic("rId2"),
            pic("rId3")
        ));
        let mut pictures = Pictures::default();
        let els = parse_slide(&xml, 0, &|_| None, &mut pictures, &mut Budget::default()).unwrap();
        assert_eq!(els.len(), 2);
        let rids: Vec<&str> = pictures.placed.iter().map(|(_, r)| r.as_str()).collect();
        assert_eq!(rids, ["rId1", "rId3"]);
    }

    #[test]
    fn a_picture_a_fallback_repeats_is_listed_once_however_deep_the_alternatives_nest() {
        let pic = |rid: &str| {
            format!("<p:pic><p:blipFill><a:blip r:embed=\"{rid}\"/></p:blipFill></p:pic>")
        };
        let alternate = |choice: &str, fallback: &str| {
            format!(
                "<mc:AlternateContent><mc:Choice Requires=\"x\">{choice}</mc:Choice>\
                 <mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"
            )
        };
        let xml = slide(
            &[
                // Alternatives inside a fallback: past them, the fallback
                // still repeats its choice's picture.
                alternate(
                    &pic("rId1"),
                    &format!("{}{}", alternate("<p:sp/>", "<p:sp/>"), pic("rId2")),
                ),
                // A choice's picture inside alternatives of its own: the outer
                // fallback repeats it, the inner one too.
                alternate(&alternate(&pic("rId3"), &pic("rId4")), &pic("rId5")),
                // A choice of no picture: its fallback's alternatives are read
                // as alternatives, their own fallback a repeat.
                alternate("<p:sp/>", &alternate(&pic("rId6"), &pic("rId7"))),
                // An empty alternative opens nothing.
                "<mc:AlternateContent/><mc:Fallback/>".to_string(),
                pic("rId8"),
            ]
            .concat(),
        );
        let mut pictures = Pictures::default();
        parse_slide(&xml, 0, &|_| None, &mut pictures, &mut Budget::default()).unwrap();
        let rids: Vec<&str> = pictures.placed.iter().map(|(_, r)| r.as_str()).collect();
        assert_eq!(rids, ["rId1", "rId3", "rId6", "rId8"]);
        // Thousands of alternatives deep, each picture told in one step.
        fluree_doc_model::scaling::assert_linear(
            "pictures inside deep alternatives",
            2_000,
            |n| {
                slide(&format!(
                    "{}{}{}",
                    "<mc:AlternateContent><mc:Choice Requires=\"x\">".repeat(n),
                    pic("rId1").repeat(n),
                    "</mc:Choice></mc:AlternateContent>".repeat(n)
                ))
            },
            |xml| {
                let mut pictures = Pictures::default();
                parse_slide(xml, 0, &|_| None, &mut pictures, &mut Budget::default()).unwrap();
                assert!(!pictures.placed.is_empty());
            },
        );
    }

    #[test]
    fn a_fallback_inside_a_fallback_leaves_the_pictures_after_them_listed() {
        let pic = |rid: &str| {
            format!("<p:pic><p:blipFill><a:blip r:embed=\"{rid}\"/></p:blipFill></p:pic>")
        };
        // A fallback that holds a fallback of its own, with no alternatives
        // between them: the pictures in either repeat the choice's, and
        // the slide's pictures after them are its own.
        let xml = slide(&format!(
            "<mc:AlternateContent><mc:Choice Requires=\"x\">{}</mc:Choice>\
             <mc:Fallback><mc:Fallback>{}</mc:Fallback>{}</mc:Fallback></mc:AlternateContent>{}",
            pic("rId1"),
            pic("rId2"),
            pic("rId3"),
            pic("rId4"),
        ));
        let mut pictures = Pictures::default();
        parse_slide(&xml, 0, &|_| None, &mut pictures, &mut Budget::default()).unwrap();
        let rids: Vec<&str> = pictures.placed.iter().map(|(_, r)| r.as_str()).collect();
        assert_eq!(rids, ["rId1", "rId4"]);
    }
}
