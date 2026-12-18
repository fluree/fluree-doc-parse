//! Fluree PDF extraction core.
//!
//! Two layers. The extraction layer parses a PDF into positioned glyphs,
//! normalizes the text while preserving the offset→bbox mapping, and resolves
//! entity spans back to rectangles for overlay rendering ([`extract_file`],
//! [`Glyph`], [`text`], [`overlay`]).
//!
//! Above it, the layout layer infers structure from geometry: glyphs into
//! [lines](mod@line) and [`block`]s, [columns](mod@column) and reading order, [`heading`] levels
//! cross-checked against the PDF [`outline`] tree, [`rule`]-driven and
//! clustered [`table`] grids, page [`furniture`] stripped before assembly, and
//! [`doco`] emission on top. [`route`] and [`arbiter`] decide, per region,
//! where deterministic inference is too weak to trust and a model tier should
//! arbitrate the structure.
//!
//! # What is a compatibility surface
//!
//! Two tiers, and the distinction is load-bearing because most of this crate
//! is `pub` for a mechanical reason rather than a deliberate one: `fdoc` is a
//! separate crate, so everything `fdoc dev` inspects has to be reachable.
//!
//! **Supported.** These follow semver and are what a consumer should build on:
//!
//! - [`extract_file`] / [`extract_bytes`] → [`Document`], and [`extract_pdf`]
//!   for a document already [`open`]ed ([`extract_pdf_within`] spending a
//!   budget the caller keeps)
//! - [`open`] — a PDF as hayro-syntax reads it, its page tree's depth
//!   bounded first ([`page_tree`])
//! - [`image::page_of`] — a bare raster image as a one-page document
//! - [`document::analyze_with`] → `Analysis`, plus [`document::to_markdown`]
//!   and [`document::to_xhtml`]
//! - [`spend_table_copies`] — the copies DoCO writes of the tables, spent
//!   from that budget before the output is written
//! - [`doco::to_doco`] / [`doco::write_doco`] / [`doco::to_text`] and [`doco::DocoOptions`]
//! - [`route::decide`] and [`route::signals`] — escalation verdicts
//! - [`unread_pages`] and [`unread_regions`] — what the router sent a reader
//!   to and nothing read, and [`past_limit`], the pages past the page limit
//! - [`parse_warnings`] — what the PDF interpreter reported, per page
//! - [`forms::fields`] — AcroForm values
//! - [`outline::extract`] — the PDF bookmark tree
//! - [`link::extract`] / [`link::attach`] — link annotations and their anchors
//! - [`annot::annotations`] / [`annot::embedded_files`] — notes left on the
//!   pages, and the files the document embeds
//! - [`arbiter::TierBackend`] and [`arbiter::splice`] — the model-tier contract
//! - [`ocr::inject`] and [`ocr::mark_provenance`] — OCR words as glyphs
//! - [`overlay::rects_for_glyph_range`] — glyph span → highlight rectangles
//! - [`overlay::highlight`] — a text-projection span → its page and rectangles
//! - `render::page` — rasterising a page, behind the `render` feature
//!
//! The element model itself lives in `fluree-doc-model`, which is the crate to
//! depend on if you only consume elements and never parse a PDF.
//!
//! **Internal.** Everything else — [`block`], [columns](mod@column), [`dedup`],
//! [`furniture`], [`geom`], [`heading`], [lines](mod@line), [`rule`],
//! [`table`], [`text`] — is layout machinery whose shape follows whatever the
//! measurements demand. It is documented because the reasoning is worth
//! reading, not because it is stable, and it may change in any release. This
//! is the same promise `fdoc dev` makes about its output.

pub(crate) mod accent;
pub mod annot;
pub mod arbiter;
pub mod block;
pub(crate) mod cells;
pub mod column;
pub mod dedup;
pub mod describe;
pub mod doco;
pub mod document;
#[cfg(feature = "render")]
pub mod escalate;
pub(crate) mod extract;
pub(crate) mod faces;
pub mod fidelity;
pub mod figure;
pub mod forms;
pub mod furniture;
pub mod geom;
pub(crate) mod glyph;
pub mod heading;
pub mod image;
pub mod info;
pub(crate) mod ligature;
pub mod line;
pub mod link;
pub(crate) mod marked;
pub mod ocr;
pub mod outline;
pub mod overlay;
pub mod page_tree;
pub(crate) mod region;

/// The [`unread_pages`] reason of a page an OCR reading read whole that
/// still holds next to no text.
pub const OCR_SPARSE: &str = "OcrSparse";

/// Pages the router says carry content, which the final element stream does
/// not hold.
///
/// Called after the tiers, because "unread" is only true once whatever was
/// going to read it has run. The router's verdict alone is not the answer: a
/// page that escalated and came back is read, and a page nobody escalated is
/// not.
///
/// Routing is not consulted for every page — it is not free, and a page with
/// a normal amount of text cannot be one of these. Only pages the output is
/// nearly empty for are asked about.
pub fn unread_pages(
    doc: &Document,
    elements: &[fluree_doc_model::Element],
) -> Vec<fluree_doc_model::UnreadPage> {
    /// Characters a page's elements must fall below to be worth asking the
    /// router about. A page holding real prose is not an unread page whatever
    /// the router would say.
    const NEARLY_EMPTY: usize = 40;
    let mut out = Vec::new();
    let by_page = on_pages(elements);
    for p in &doc.pages {
        let on_page = by_page.get(&p.index).map_or(&[][..], Vec::as_slice);
        // A running header kept once, a note left on the page, or a model's
        // description of a picture on it, says nothing about whether the
        // page under it was read.
        let text: usize = on_page
            .iter()
            .filter(|e| !matches!(e.evidence, "header" | "footer" | "annotation"))
            .filter(|e| e.kind != fluree_doc_model::DESCRIPTION)
            .map(|e| e.text.trim().chars().count())
            .sum();
        // A page a model's page reading read whole was read, however little
        // it held: the model is the last reader there is.
        let page_read = on_page.iter().any(|e| e.evidence == "page-tier");
        if text >= NEARLY_EMPTY || page_read {
            continue;
        }
        // A page an OCR reading read whole was read, and asks no model for
        // more; but an engine that gave a few words for a dense scan it could
        // not read leaves the page as unread as before. Said, so it is not
        // taken for a page with nothing on it.
        if p.ocr.as_ref().is_some_and(|o| o.whole) {
            out.push(fluree_doc_model::UnreadPage {
                index: p.index,
                reason: OCR_SPARSE.into(),
            });
            continue;
        }
        if let route::Route::Vlm(reason) = p.routing().route {
            out.push(fluree_doc_model::UnreadPage {
                index: p.index,
                reason: format!("{reason:?}"),
            });
        }
    }
    out.extend(past_limit(doc));
    out
}

/// `elements` by the page each is on, in their order: what [`unread_pages`]
/// and [`unread_regions`] look at for a page, found without a walk of every
/// element for each page, which made a document of many pages and many
/// elements (an XPS document's small pictures, each a figure) cost their
/// product.
fn on_pages(
    elements: &[fluree_doc_model::Element],
) -> std::collections::HashMap<usize, Vec<&fluree_doc_model::Element>> {
    let mut by_page: std::collections::HashMap<usize, Vec<&fluree_doc_model::Element>> =
        std::collections::HashMap::new();
    for e in elements {
        by_page.entry(e.page).or_default().push(e);
    }
    by_page
}

/// The pages after the last one read ([`Document::pages_past_limit`]),
/// each listed by the limit that left it unread, so a document cut short
/// is never taken for a whole one: `PastMemoryLimit` or `PastWorkLimit`
/// from the page the budget ran out on to the page limit
/// ([`Document::cut_short`]), `PastPageLimit` past that.
pub fn past_limit(doc: &Document) -> impl Iterator<Item = fluree_doc_model::UnreadPage> {
    let first = doc.pages.last().map_or(0, |p| p.index + 1);
    let (budget, reason) = doc.cut_short.map_or((0, ""), |c| {
        (c.pages, fluree_doc_model::past_limit_reason(c.limit))
    });
    (first..first + doc.pages_past_limit).map(move |index| fluree_doc_model::UnreadPage {
        index,
        reason: if index < first + budget {
            reason
        } else {
            fluree_doc_model::PAST_PAGE_LIMIT
        }
        .into(),
    })
}

/// Raster regions nothing read: those the router sends a reader to, then
/// those it declines.
///
/// The region-level counterpart of [`unread_pages`], for a page whose text
/// layer is fine but which carries a screenshot or a scanned table the text
/// layer does not cover ([`route::Route::VlmRegions`]). Such a page holds
/// plenty of text, so it is never an unread page, and without this the
/// region's content would be missing with nothing saying so.
///
/// Called after the tiers, like [`unread_pages`]. A region counts as read
/// when an OCR reading was taken for it (or for its whole page), when a
/// model's reading of it was spliced in (an element `region-splice` or
/// `region-chart` in its box), or when a model's reading of the whole page
/// replaced the page. A reading that came back empty, or a whole-page one
/// the splice refused as truncated, read nothing.
///
/// Listed with the reason `Region`. After them, on any page not read whole,
/// the regions the router declines to send a model to
/// ([`route::declined_regions`]), so a caller can decide for itself:
/// `Small`, texty but under a tenth of the page (and not a checkbox or an
/// icon), which an OCR engine reads and is not listed once it has; and
/// `NotTexty`, a tenth of the page or more whose pixels the probe does not
/// take for text, which nothing reads and is always listed; and
/// `Unprobed`, an image extraction did not decode
/// ([`ExtractOptions::probe_images`] off), half an inch or more on its
/// longer side, which nothing reads and is always listed. Only `Region` is
/// worth a warning ([`fluree_doc_model::Notes::summary`]): the declined and
/// the unprobed ones are logos, photographs and charts as often as content.
pub fn unread_regions(
    doc: &Document,
    elements: &[fluree_doc_model::Element],
) -> Vec<fluree_doc_model::UnreadRegion> {
    let mut out = Vec::new();
    let by_page = on_pages(elements);
    for p in &doc.pages {
        // An OCR reading of the whole page read all of it: its glyphs can
        // turn the page Deterministic, and the image under them would then
        // look declined.
        if p.ocr.as_ref().is_some_and(|o| o.whole) {
            continue;
        }
        // As routed before analysis cleaned the page: the numbers an OCR
        // reading, a crop and an anchor name a region by.
        let routing = p.routing();
        let regions: &[BBox] = match &routing.route {
            route::Route::Vlm(_) => continue,
            route::Route::VlmRegions(r) => r,
            route::Route::Deterministic => &[],
        };
        let on_page = || by_page.get(&p.index).into_iter().flatten();
        // A model's reading of the whole page holds its regions too.
        if on_page().any(|e| e.evidence == "page-tier") {
            continue;
        }
        // The boxes listed on this page: an image the page draws twice in
        // one place is one region to read, and one to report.
        let mut listed = std::collections::HashSet::new();
        for (i, b) in regions.iter().enumerate() {
            if p.ocr_read_region(i) {
                continue;
            }
            // Spliced in at the anchor's place, the reading keeps the box
            // the anchor was given: the region's, as displayed.
            let shown = p.to_display(*b);
            if listed.contains(&box_key(&shown)) {
                continue;
            }
            let spliced = on_page().any(|e| {
                matches!(e.evidence, "region-splice" | "region-chart")
                    && e.bbox.is_some_and(|eb| same_box(&eb, &shown))
            });
            if !spliced {
                listed.insert(box_key(&shown));
                out.push(fluree_doc_model::UnreadRegion {
                    page: p.index,
                    bbox: shown,
                    reason: "Region".into(),
                });
            }
        }
        // A small region is numbered among the regions an OCR engine reads
        // after the routed ones; that number says whether it was read. One
        // the probe does not take for text has none: nothing reads it.
        for &(b, why, ocr_number) in &routing.declined {
            if ocr_number.is_some_and(|i| p.ocr_read_region(i)) {
                continue;
            }
            let shown = p.to_display(b);
            if listed.insert(box_key(&shown)) {
                out.push(fluree_doc_model::UnreadRegion {
                    page: p.index,
                    bbox: shown,
                    reason: format!("{why:?}"),
                });
            }
        }
    }
    out
}

/// The entries of a PDF array as written, each a reference or an object,
/// up to the first that does not read.
///
/// hayro-syntax's `Array::raw_iter` unwraps each entry, trusting that an
/// array its parser could skip over reads back entry by entry; one that
/// does not (`[+ ]`: a lone sign skips as a number but does not read as one)
/// panics. So each entry is read here first, without the document's
/// context, which reads whatever it reads (a reference is not followed, a
/// string is decrypted or not but read either way), and the array's own
/// iterator is taken no further than those that read.
///
/// Each entry is read as it is asked for, not the whole array first: a
/// link or an outline item asks for its destination's first entry, and
/// 20,000 links sharing one destination of 100,000 entries read it whole
/// each time, 48 s.
pub(crate) fn array_entries<'a>(
    array: &hayro_syntax::object::Array<'a>,
) -> impl Iterator<Item = hayro_syntax::object::MaybeRef<hayro_syntax::object::Object<'a>>> {
    use hayro_syntax::object::{MaybeRef, Object};
    use hayro_syntax::reader::{Reader, ReaderContext, ReaderExt};
    let ctx = ReaderContext::dummy();
    let mut r = Reader::new(array.data());
    let mut raw = array.raw_iter();
    std::iter::from_fn(move || {
        r.skip_white_spaces_and_comments();
        if r.at_end() || r.read_with_context::<MaybeRef<Object<'_>>>(&ctx).is_none() {
            return None;
        }
        raw.next()
    })
    .fuse()
}

/// What the PDF interpreter reported on each page ([`Page::warnings`]),
/// once per page and kind, with how many times, in page order.
pub fn parse_warnings(doc: &Document) -> Vec<fluree_doc_model::ParseWarning> {
    let mut out: Vec<fluree_doc_model::ParseWarning> = Vec::new();
    for p in &doc.pages {
        // Only this page's entries are searched, a kind or two: searched
        // from the first page's, a document of a warning on each of many
        // pages took a time quadratic in its pages.
        let start = out.len();
        for &kind in &p.warnings {
            match out[start..].iter_mut().find(|w| w.kind == kind) {
                Some(w) => w.count += 1,
                None => out.push(fluree_doc_model::ParseWarning {
                    page: p.index,
                    kind: kind.into(),
                    count: 1,
                }),
            }
        }
    }
    out
}

/// Spend from `budget`, the document's, the copies the output writes of the
/// tables among `elements`
/// ([`Budget::spend_copies`](fluree_doc_model::budget::Budget::spend_copies)),
/// in the order they are written, once the elements are those that will be:
/// after the analysis, the tiers' readings and the notes placed, and after
/// any page not asked for is left out.
///
/// The analysis sizes a table by its cells, as it reads them; DoCO writes
/// more of it than that, each cell's column header, row label and band, a
/// value merged down in each row it covers, and on a part a page break
/// carries on (`continues`), the header and band it takes from the part
/// before. A table of a few kilobytes of cells can be gigabytes of those.
/// Every other reader spends them as it keeps each table; a PDF's, an XPS
/// document's and an OCR reading's tables are made by the layout, which has
/// no budget, so they are spent here, before the output is written.
///
/// Past the budget, the document is read short, as it is past the budget
/// while its pages are read ([`Document::cut_short`]): to the most pages
/// whose own spending, as [`extract_pdf_within`] counted it page by page,
/// and whose tables' copies fit together, the pages dropped giving back
/// what they spent. The rest of `doc.pages` is dropped and listed unread
/// past the limit ([`past_limit`]; `PastMemoryLimit`, as the pages it had
/// already cut short are now), and the elements on them left out with it.
/// Where that would leave no element, the document is refused with the
/// limit passed, as one whose first page is past the budget is.
pub fn spend_table_copies(
    doc: &mut Document,
    elements: &mut Vec<fluree_doc_model::Element>,
    budget: &mut PageBudget,
) -> Result<(), fluree_doc_model::budget::TooLarge> {
    use fluree_doc_model::budget::Budget;
    /// `elements` on the pages before `end`, in order, spent from `b`.
    fn spend(
        mut b: Budget,
        elements: &[fluree_doc_model::Element],
        end: usize,
    ) -> Result<Budget, fluree_doc_model::budget::TooLarge> {
        for e in elements.iter().filter(|e| e.page < end) {
            b.spend_copies(e)?;
        }
        Ok(b)
    }
    let err = match spend(budget.now.clone(), elements, usize::MAX) {
        Ok(spent) => {
            budget.now = spent;
            return Ok(());
        }
        Err(err) => err,
    };
    // The first `n` pages kept: the fewer, the less their glyphs and their
    // tables spend, so the most that fit are found by halving, each try a
    // pass over the elements. All of them do not fit; none always does.
    let end = |n: usize| doc.pages.get(n).map_or(usize::MAX, |p| p.index);
    let fits = |n: usize| spend(budget.after_pages(n), elements, end(n)).ok();
    let (mut lo, mut hi, mut kept) = (0, doc.pages.len(), None);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        match fits(mid) {
            Some(b) => (lo, kept) = (mid, Some(b)),
            None => hi = mid,
        }
    }
    let cut = end(lo);
    let Some(spent) = kept.filter(|_| elements.iter().any(|e| e.page < cut)) else {
        return Err(err);
    };
    budget.now = spent;
    let dropped = doc.pages.len() - lo;
    doc.pages.truncate(lo);
    elements.retain(|e| e.page < cut);
    doc.pages_past_limit += dropped;
    doc.cut_short = Some(CutShort {
        limit: err.limit(),
        pages: dropped + doc.cut_short.map_or(0, |c| c.pages),
    });
    Ok(())
}

/// Two boxes for the same region, computed the same way: equal but for
/// floating-point noise.
pub(crate) fn same_box(a: &BBox, b: &BBox) -> bool {
    const EPS: f64 = 0.01;
    (a.x0 - b.x0).abs() < EPS
        && (a.y0 - b.y0).abs() < EPS
        && (a.x1 - b.x1).abs() < EPS
        && (a.y1 - b.y1).abs() < EPS
}

/// A box as a set key, to the hundredth of a unit [`same_box`] tolerates:
/// the same image drawn twice in one place gives the same box, computed the
/// same way, and the set keeps listing it from walking the list per region.
fn box_key(b: &BBox) -> [i64; 4] {
    [b.x0, b.y0, b.x1, b.y1].map(|v| (v * 100.0).round() as i64)
}

#[cfg(feature = "render")]
pub mod render;
pub mod route;
pub mod rule;
pub mod table;
pub(crate) mod tex;
pub mod text;
pub mod textart;
pub mod textgrid;
pub mod watermark;

pub use block::Block;
pub use extract::{
    extract_bytes, extract_bytes_with, extract_file, extract_pdf, extract_pdf_with,
    extract_pdf_within, CutShort, Document, ExtractError, ExtractOptions, ImagePlacement, Page,
    PageBudget,
};
pub use furniture::Furniture;
pub use geom::BBox;
pub use glyph::Glyph;
pub use line::Line;
pub use page_tree::open;
pub use text::PageText;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_array_is_read_up_to_the_first_entry_that_does_not_read() {
        use hayro_syntax::object::{Array, MaybeRef};
        use hayro_syntax::reader::{Reader, ReaderContext, ReaderExt};
        // `+` alone skips as a number but does not read as one, and the
        // array's own iterator panicked on it: as a link's or an outline
        // item's destination, or in a page's list of annotations.
        let ctx = ReaderContext::dummy();
        let read = |src: &'static [u8]| {
            Reader::new(src)
                .read_with_context::<Array<'_>>(&ctx)
                .expect("the array skips")
        };
        let entries: Vec<_> = array_entries(&read(b"[3 0 R /XYZ + 1]")).collect();
        assert_eq!(entries.len(), 2);
        assert!(matches!(entries[0], MaybeRef::Ref(_)));
        assert_eq!(array_entries(&read(b"[+ ]")).count(), 0);
        assert_eq!(array_entries(&read(b"[1 2 (x)]")).count(), 3);
    }

    #[test]
    fn an_arrays_first_entry_is_read_alone() {
        use hayro_syntax::object::Array;
        use hayro_syntax::reader::{Reader, ReaderContext, ReaderExt};
        // A destination of n entries, its first asked for n times, as n
        // links sharing it ask: the array was read whole each time.
        let ctx = ReaderContext::dummy();
        fluree_doc_model::scaling::assert_linear(
            "a shared destination's first entry",
            2_000,
            |n| format!("[3 0 R{}]", " 1".repeat(n)).into_bytes(),
            |src| {
                let array = Reader::new(src)
                    .read_with_context::<Array<'_>>(&ctx)
                    .unwrap();
                let n = src.len() / 2;
                for _ in 0..n {
                    assert!(array_entries(&array).next().is_some());
                }
            },
        );
    }
    use crate::extract::{ImagePlacement, OcrRead};
    use fluree_doc_model::Element;

    fn b(x0: f64, y0: f64, x1: f64, y1: f64) -> BBox {
        BBox { x0, y0, x1, y1 }
    }

    /// A page of prose in its top band (1,500 glyphs between y 10 and 20),
    /// with these texty images and no glyph over them.
    fn page(images: &[BBox]) -> Page {
        let glyphs = (0..1500)
            .map(|i| Glyph {
                text: "a".into(),
                bbox: Some(b(10.0, 10.0, 15.0, 20.0)),
                page: 0,
                origin: (10.0, 20.0),
                rotation_deg: 0.0,
                font_size: 10.0,
                weight: None,
                italic: false,
                advance: None,
                draw_index: i,
                ocr: None,
            })
            .collect();
        Page {
            index: 0,
            glyphs,
            images: images
                .iter()
                .map(|&bbox| ImagePlacement {
                    bbox,
                    texty: Some(true),
                    ppi: None,
                    bitonal: false,
                    grid: (1000, 1000),
                    key: None,
                })
                .collect(),
            rules: Vec::new(),
            routing: None,
            dots: Vec::new(),
            traces: Vec::new(),
            ticks: Vec::new(),
            fills: Vec::new(),
            width: 600.0,
            height: 800.0,
            rotation: 0,
            ocr: None,
            warnings: Vec::new(),
        }
    }

    const BIG: BBox = BBox {
        x0: 50.0,
        y0: 300.0,
        x1: 550.0,
        y1: 500.0,
    };
    const OTHER: BBox = BBox {
        x0: 50.0,
        y0: 550.0,
        x1: 550.0,
        y1: 750.0,
    };

    /// A model's reading spliced in where the splice puts one.
    fn spliced(bbox: BBox, evidence: &'static str) -> Element {
        Element {
            bbox: Some(bbox),
            ..Element::new("doco:Paragraph", "Account 4417", "vlm", evidence)
        }
    }

    #[test]
    fn a_routed_region_nothing_read_is_unread_with_its_box() {
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[BIG, OTHER])],
            title: None,
        };
        let got = unread_regions(&doc, &[]);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!((got[0].page, got[0].bbox), (0, BIG));
        assert_eq!(got[0].reason, "Region");
        assert_eq!(got[1].bbox, OTHER);
        // A page of prose is never an unread page: the region is the trace.
        assert!(unread_pages(&doc, &[]).is_empty());
    }

    #[test]
    fn a_region_a_model_read_is_not_unread() {
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[BIG, OTHER])],
            title: None,
        };
        for evidence in ["region-splice", "region-chart"] {
            let got = unread_regions(&doc, &[spliced(BIG, evidence)]);
            assert_eq!(got.len(), 1, "{evidence}: {got:?}");
            assert_eq!(got[0].bbox, OTHER);
        }
        // An anchor left in place (`--emit-anchors`, no reading) is not one.
        let anchor = Element {
            bbox: Some(BIG),
            ..Element::new("doco:Figure", "[[VLM:p0:r0]]", "rust", "route")
        };
        assert_eq!(unread_regions(&doc, &[anchor]).len(), 2);
        // A reading elsewhere on the page does not read this region.
        let elsewhere = spliced(b(50.0, 100.0, 550.0, 200.0), "region-splice");
        assert_eq!(unread_regions(&doc, &[elsewhere]).len(), 2);
        // Nor does one on another page.
        let mut other_page = spliced(BIG, "region-splice");
        other_page.page = 1;
        assert_eq!(unread_regions(&doc, &[other_page]).len(), 2);
    }

    #[test]
    fn an_image_drawn_twice_in_one_place_is_one_unread_region() {
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[BIG, OTHER, BIG])],
            title: None,
        };
        let got: Vec<BBox> = unread_regions(&doc, &[]).iter().map(|u| u.bbox).collect();
        assert_eq!(got, [BIG, OTHER]);
        // The same box on another page is another region.
        let mut next = page(&[BIG]);
        next.index = 1;
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[BIG]), next],
            title: None,
        };
        assert_eq!(unread_regions(&doc, &[]).len(), 2);
    }

    #[test]
    fn a_whole_page_reading_reads_every_region() {
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[BIG, OTHER])],
            title: None,
        };
        let whole = Element::new("doco:Paragraph", "the page", "vlm", "page-tier");
        assert!(unread_regions(&doc, &[whole]).is_empty());
    }

    #[test]
    fn a_pages_elements_are_found_in_time_linear_in_the_document() {
        // Pages of nothing, each with elements of its own (an XPS page's
        // small pictures, each a figure): a page's are found without a walk
        // of all of them.
        fluree_doc_model::scaling::assert_linear(
            "the unread pages and regions of many pages of many elements",
            500,
            |n| {
                let pages = (0..n)
                    .map(|index| Page {
                        index,
                        glyphs: Vec::new(),
                        ..page(&[])
                    })
                    .collect();
                let doc = Document {
                    pages_past_limit: 0,
                    cut_short: None,
                    pages,
                    title: None,
                };
                let elements: Vec<Element> = (0..8 * n)
                    .map(|i| Element {
                        page: i / 8,
                        ..Element::new("doco:Figure", "", "rust", "layout")
                    })
                    .collect();
                (doc, elements)
            },
            |(doc, elements)| {
                assert!(unread_pages(doc, elements).is_empty());
                assert!(unread_regions(doc, elements).is_empty());
            },
        );
        // Each page's own: a page a model read whole is read, and the page
        // beside it, of the same few characters, is asked about as before.
        let mut scanned = page(&[]);
        scanned.glyphs.clear();
        scanned.images.push(ImagePlacement {
            bbox: b(0.0, 0.0, 600.0, 800.0),
            texty: Some(true),
            ppi: None,
            bitonal: false,
            grid: (1000, 1000),
            key: None,
        });
        let other = Page {
            index: 1,
            ..scanned.clone()
        };
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![scanned, other],
            title: None,
        };
        let read = Element::new("doco:Paragraph", "a few words", "vlm", "page-tier");
        let unread: Vec<usize> = unread_pages(&doc, &[read])
            .iter()
            .map(|u| u.index)
            .collect();
        assert_eq!(unread, [1]);
    }

    #[test]
    fn a_region_ocr_read_is_not_unread() {
        let mut p = page(&[BIG, OTHER]);
        p.ocr = Some(OcrRead {
            first_glyph: 1500,
            whole: false,
            replaced: false,
            regions: vec![1],
            region_boxes: Vec::new(),
            rules: Vec::new(),
        });
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![p.clone()],
            title: None,
        };
        let got = unread_regions(&doc, &[]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].bbox, BIG);
        // A whole-page OCR reading read them all.
        p.ocr.as_mut().unwrap().whole = true;
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![p],
            title: None,
        };
        assert!(unread_regions(&doc, &[]).is_empty());
    }

    /// `(reason, bbox)` of each unread region.
    fn reasons(doc: &Document) -> Vec<(String, BBox)> {
        unread_regions(doc, &[])
            .into_iter()
            .map(|u| (u.reason, u.bbox))
            .collect()
    }

    #[test]
    fn a_region_too_small_for_a_model_is_listed_as_small_until_ocr_reads_it() {
        // A logo-sized capture: an OCR engine is offered it, a model not.
        // Listed, for a caller to judge, after the routed regions.
        let small = b(50.0, 100.0, 250.0, 130.0);
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[small, BIG])],
            title: None,
        };
        assert_eq!(route::ocr_regions(&doc.pages[0]), vec![BIG, small]);
        assert_eq!(
            reasons(&doc),
            [("Region".into(), BIG), ("Small".into(), small)]
        );
        // OCR read it: region 1 among those an engine reads.
        let mut p = page(&[small, BIG]);
        p.ocr = Some(OcrRead {
            first_glyph: 1500,
            whole: false,
            replaced: false,
            regions: vec![1],
            region_boxes: Vec::new(),
            rules: Vec::new(),
        });
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![p],
            title: None,
        };
        assert_eq!(reasons(&doc), [("Region".to_string(), BIG)]);
        // Alone on a page of prose, it is listed too: the page routes
        // nothing, and the region is still the router's to decline.
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[small])],
            title: None,
        };
        assert_eq!(reasons(&doc), [("Small".to_string(), small)]);
    }

    #[test]
    fn an_image_not_probed_is_listed_as_unprobed_at_any_share_of_the_page() {
        // Not decoded: a capture, a small one and an icon. Nothing is routed,
        // no engine is offered any, and the two from half an inch up are
        // listed; the icon is not.
        let small = b(50.0, 100.0, 250.0, 130.0);
        let icon = b(50.0, 140.0, 70.0, 160.0);
        let mut p = page(&[BIG, small, icon]);
        for i in &mut p.images {
            i.texty = None;
        }
        let doc = Document {
            pages: vec![p],
            pages_past_limit: 0,
            cut_short: None,
            title: None,
        };
        assert_eq!(route::decide(&doc.pages[0]).0, route::Route::Deterministic);
        assert!(route::ocr_regions(&doc.pages[0]).is_empty());
        assert_eq!(
            reasons(&doc),
            [("Unprobed".into(), BIG), ("Unprobed".into(), small)]
        );
    }

    #[test]
    fn a_large_image_the_probe_does_not_take_for_text_is_listed_as_not_texty() {
        let mut p = page(&[BIG, b(50.0, 100.0, 70.0, 120.0)]);
        // A photograph a fifth of the page, and an icon: only the first is
        // worth a caller's look.
        for i in &mut p.images {
            i.texty = Some(false);
        }
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![p.clone()],
            title: None,
        };
        assert_eq!(route::decide(&doc.pages[0]).0, route::Route::Deterministic);
        assert_eq!(reasons(&doc), [("NotTexty".to_string(), BIG)]);
        // No OCR engine is offered it, so no reading of a region can clear
        // it: it stays listed.
        assert!(route::ocr_regions(&doc.pages[0]).is_empty());
        let mut read = p.clone();
        read.ocr = Some(OcrRead {
            first_glyph: 1500,
            whole: false,
            replaced: false,
            regions: vec![0],
            region_boxes: Vec::new(),
            rules: Vec::new(),
        });
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![read],
            title: None,
        };
        assert_eq!(reasons(&doc), [("NotTexty".to_string(), BIG)]);
        // Under text the page's own glyphs cover, it is not listed: the text
        // layer reads it (a background behind real text).
        let mut covered = p;
        covered.glyphs.extend((0..40).map(|i| Glyph {
            text: "b".into(),
            bbox: Some(b(100.0, 350.0, 105.0, 360.0)),
            page: 0,
            origin: (100.0, 360.0),
            rotation_deg: 0.0,
            font_size: 10.0,
            weight: None,
            italic: false,
            advance: None,
            draw_index: 1500 + i,
            ocr: None,
        }));
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![covered],
            title: None,
        };
        assert!(reasons(&doc).is_empty());
        // A model's reading of the whole page reads it too.
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[BIG])],
            title: None,
        };
        let mut photo = doc.clone();
        photo.pages[0].images[0].texty = Some(false);
        let whole = Element::new("doco:Paragraph", "the page", "vlm", "page-tier");
        assert!(unread_regions(&photo, &[whole]).is_empty());
    }

    #[test]
    fn a_declined_image_drawn_twice_in_one_place_is_listed_once() {
        let small = b(50.0, 100.0, 250.0, 130.0);
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![page(&[small, BIG, small])],
            title: None,
        };
        assert_eq!(
            reasons(&doc),
            [("Region".into(), BIG), ("Small".into(), small)]
        );
        let mut p = page(&[BIG, BIG]);
        for i in &mut p.images {
            i.texty = Some(false);
        }
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![p],
            title: None,
        };
        assert_eq!(reasons(&doc), [("NotTexty".to_string(), BIG)]);
    }

    #[test]
    fn a_scan_ocr_read_whole_lists_no_region() {
        // A scan the probe does not take for text, read whole by OCR: the
        // OCR glyphs route the page Deterministic, and its image is not a
        // declined region for that.
        let mut p = page(&[b(0.0, 0.0, 600.0, 800.0)]);
        p.images[0].texty = Some(false);
        for (i, g) in p.glyphs.iter_mut().take(150).enumerate() {
            g.bbox = Some(b(
                50.0,
                100.0 + i as f64 * 4.0,
                55.0,
                103.0 + i as f64 * 4.0,
            ));
        }
        p.glyphs.truncate(150);
        p.ocr = Some(OcrRead {
            first_glyph: 0,
            whole: true,
            replaced: false,
            regions: Vec::new(),
            region_boxes: Vec::new(),
            rules: Vec::new(),
        });
        assert_eq!(route::decide(&p).0, route::Route::Deterministic);
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![p],
            title: None,
        };
        assert!(unread_regions(&doc, &[]).is_empty());
        // Handed no element, the reading left the page under the floor: it
        // is listed as one OCR read sparsely, not as an unread scan.
        let pages = unread_pages(&doc, &[]);
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].reason, OCR_SPARSE);
    }

    #[test]
    fn a_turned_pages_region_is_reported_as_displayed() {
        // Read in a turned frame, the region's box is turned back to where
        // the page shows it, the frame every element's box is in.
        let mut p = page(&[BIG]);
        p.rotation = 90;
        let shown = p.to_display(BIG);
        assert_ne!(shown, BIG);
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![p],
            title: None,
        };
        let got = unread_regions(&doc, &[]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].bbox, shown);
        // And a reading spliced at the displayed box reads it.
        assert!(unread_regions(&doc, &[spliced(shown, "region-splice")]).is_empty());
    }

    #[test]
    fn parser_warnings_are_listed_once_a_page_and_kind() {
        let mut a = page(&[]);
        a.warnings = vec![
            "ImageDecodeFailure",
            "UnsupportedFont",
            "ImageDecodeFailure",
        ];
        let mut b = page(&[]);
        b.index = 1;
        b.warnings = vec!["ImageDecodeFailure"];
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![a, page(&[]), b],
            title: None,
        };
        let got = parse_warnings(&doc);
        let got: Vec<(usize, &str, usize)> = got
            .iter()
            .map(|w| (w.page, w.kind.as_str(), w.count))
            .collect();
        assert_eq!(
            got,
            [
                (0, "ImageDecodeFailure", 2),
                (0, "UnsupportedFont", 1),
                (1, "ImageDecodeFailure", 1)
            ]
        );
        // A warning on each of many pages: one entry a page, each counted
        // on its own page, found among that page's entries alone.
        let pages: Vec<Page> = (0..5000)
            .map(|i| {
                let mut p = page(&[]);
                p.index = i;
                p.warnings = vec!["ImageDecodeFailure"; 1 + i % 3];
                p
            })
            .collect();
        let got = parse_warnings(&Document {
            pages,
            title: None,
            pages_past_limit: 0,
            cut_short: None,
        });
        assert_eq!(got.len(), 5000);
        assert!(got
            .iter()
            .enumerate()
            .all(|(i, w)| w.page == i && w.count == 1 + i % 3));
    }

    #[test]
    fn a_page_read_whole_by_the_router_has_no_regions() {
        // A scan is an unread page, not a page of unread regions.
        let mut p = page(&[b(0.0, 0.0, 600.0, 800.0)]);
        p.glyphs.clear();
        let doc = Document {
            pages_past_limit: 0,
            cut_short: None,
            pages: vec![p],
            title: None,
        };
        assert!(unread_regions(&doc, &[]).is_empty());
        assert_eq!(unread_pages(&doc, &[]).len(), 1);
        // A model's reading of the page read it, however short.
        let whole = Element::new("doco:Paragraph", "Short note", "vlm", "page-tier");
        assert!(unread_pages(&doc, &[whole]).is_empty());
        // Short text of another kind does not.
        let layout = Element::new("doco:Paragraph", "Short note", "rust", "layout");
        assert_eq!(unread_pages(&doc, &[layout]).len(), 1);
        // Nor does a description of a picture on it, however long: a
        // model's sentence about the picture, not the page's text.
        let described = Element::description("A photograph of a harbour. ".repeat(4), None, "vlm");
        assert_eq!(unread_pages(&doc, &[described]).len(), 1);
    }
}

#[cfg(test)]
mod copies_tests {
    use super::*;
    use fluree_doc_model::budget::{Budget, Limit, FLAT_CELL_BYTES, TEXT_BYTES};
    use fluree_doc_model::doco::{table_copies, Copies, TableCopies};
    use fluree_doc_model::Element;

    /// A PDF of `pages` pages, each a ruled table of three columns and
    /// `rows` rows, its first page's first row the header (`Name`, `Value`,
    /// `Unit`); a page after it holds rows only, so its part carries on the
    /// first's under its header.
    fn ruled_tables(pages: usize, rows: usize) -> Vec<u8> {
        let page = |p: usize| {
            let x = [72, 222, 372, 522];
            let (top, h) = (720, 18);
            let mut s = vec!["0.5 w".to_string()];
            for r in 0..=rows {
                let y = top - r * h;
                s.push(format!("{} {y} m {} {y} l S", x[0], x[3]));
            }
            for c in x {
                s.push(format!("{c} {top} m {c} {} l S", top - rows * h));
            }
            s.push("BT /F1 10 Tf".into());
            for r in 0..rows {
                for c in 0..3 {
                    let t = match (p, r) {
                        (0, 0) => ["Name", "Value", "Unit"][c].to_string(),
                        _ => format!("r{p}x{r}c{c}"),
                    };
                    let y = top - r * h - 13;
                    s.push(format!("1 0 0 1 {} {y} Tm ({t}) Tj", x[c] + 4));
                }
            }
            s.push("ET".into());
            s.join("\n")
        };
        let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {pages} >>",
                kids.join(" ")
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        for i in 0..pages {
            let content = page(i);
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                 /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
                5 + 2 * i
            ));
            objects.push(format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ));
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for o in offsets {
            out.extend(format!("{o:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        out
    }

    /// The document of `pdf`, and its elements as the analysis makes them.
    fn analysed(pdf: Vec<u8>) -> (Document, Vec<Element>) {
        let mut doc = extract_bytes(pdf).unwrap();
        let elements = document::analyze(&mut doc, &[]).elements;
        (doc, elements)
    }

    /// What DoCO's copies `c` are spent at.
    fn cost(c: Copies) -> u64 {
        c.cells * FLAT_CELL_BYTES + c.text * TEXT_BYTES
    }

    /// What the copies of `elements`' tables are spent, each part with what
    /// it carries on from the part before.
    fn copies_cost(elements: &[Element]) -> u64 {
        let mut tables = TableCopies::default();
        elements
            .iter()
            .map(|e| cost(tables.count(e, u64::MAX)))
            .sum()
    }

    /// `elements` spent from a budget of `memory`, with what it left.
    fn spent(memory: u64, pdf: Vec<u8>) -> (Result<(), TooLarge>, Document, Vec<Element>) {
        let (mut doc, mut elements) = analysed(pdf);
        let mut budget = PageBudget::new(Budget::new(memory, 0));
        let r = spend_table_copies(&mut doc, &mut elements, &mut budget);
        (r, doc, elements)
    }

    use fluree_doc_model::budget::TooLarge;

    #[test]
    fn what_is_spent_whole_is_kept_whole_or_given_back() {
        let mut budget = PageBudget::new(Budget::new(10 * TEXT_BYTES, 0));
        budget.spend_whole(|b| b.spend_text("abcd")).unwrap();
        assert_eq!(budget.budget().memory_left(), 6 * TEXT_BYTES);
        // Past what is left, partly spent on the way: none of it kept.
        let past = budget.spend_whole(|b| {
            b.spend_text("abcd")?;
            b.spend_text("abcd")
        });
        assert!(past.is_err());
        assert_eq!(budget.budget().memory_left(), 6 * TEXT_BYTES);
    }

    #[test]
    fn a_pdf_whose_tables_copies_are_past_the_budget_is_read_short_or_refused() {
        let pdf = || ruled_tables(3, 8);
        let (_, elements) = analysed(pdf());
        let tables: Vec<&Element> = elements.iter().filter(|e| e.cells.is_some()).collect();
        assert_eq!(
            tables.iter().map(|t| t.page).collect::<Vec<_>>(),
            [0, 1, 2],
            "a table a page"
        );
        let need = copies_cost(&elements);
        let last = {
            let mut tables = TableCopies::default();
            elements
                .iter()
                .map(|e| cost(tables.count(e, u64::MAX)))
                .last()
                .unwrap()
        };
        assert!(last > 0, "its last part's cells carry labels");
        // Within it, every element is kept, nothing said.
        let (r, doc, kept) = spent(need, pdf());
        assert!(r.is_ok());
        assert_eq!(
            (kept.len(), doc.pages.len(), doc.cut_short),
            (elements.len(), 3, None)
        );
        // A byte short, read to the page before the last table, the last
        // page listed past the memory limit.
        let (r, doc, kept) = spent(need - 1, pdf());
        assert!(r.is_ok());
        assert!(kept.iter().all(|e| e.page < 2) && kept.iter().any(|e| e.page == 1));
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages_past_limit, 1);
        let unread = unread_pages(&doc, &kept);
        assert_eq!(unread.len(), 1, "{unread:?}");
        assert_eq!(
            (unread[0].index, unread[0].reason.as_str()),
            (2, "PastMemoryLimit")
        );
        // The first table past it leaves nothing to read: refused.
        let first = cost(table_copies(tables[0]));
        let (r, _, _) = spent(first - 1, pdf());
        assert_eq!(r.unwrap_err().limit(), Limit::Memory);
    }

    #[test]
    fn a_table_split_over_pages_is_spent_what_it_carries_on() {
        let pdf = || ruled_tables(2, 10);
        let (_, elements) = analysed(pdf());
        let tables: Vec<&Element> = elements.iter().filter(|e| e.cells.is_some()).collect();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[1].continues.as_deref(), Some(tables[0].id.as_str()));
        assert_eq!(tables[1].header_rows, Some(0), "no header of its own");
        // The second part's cells carry the first's column names, which
        // are not in its own cells.
        let alone: u64 = tables.iter().map(|t| cost(table_copies(t))).sum();
        let carried = copies_cost(&elements);
        assert!(carried > alone, "{carried} > {alone}");
        let (r, doc, kept) = spent(carried, pdf());
        assert!(r.is_ok());
        assert_eq!((kept.len(), doc.pages.len()), (elements.len(), 2));
        // Counted alone, the parts would fit; with what the second carries,
        // it does not, and the document is read to the first page.
        let (r, doc, kept) = spent(alone, pdf());
        assert!(r.is_ok());
        assert!(kept.iter().all(|e| e.page == 0));
        assert_eq!((doc.pages.len(), doc.pages_past_limit), (1, 1));
    }

    /// `pdf` read within a byte past the least budget that keeps two of
    /// its pages: cut short while its pages are read, with next to nothing
    /// left.
    fn read_short(pdf: Vec<u8>) -> (Document, PageBudget) {
        let keeps_two = |memory: u64| {
            let mut budget = PageBudget::new(Budget::new(memory, u64::MAX));
            let raw = open(pdf.clone()).unwrap();
            extract_pdf_within(&raw, &ExtractOptions::default(), &mut budget)
                .is_ok_and(|d| d.pages.len() > 1)
        };
        let (mut lo, mut hi) = (0u64, 1u64 << 32);
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            if keeps_two(mid) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let mut budget = PageBudget::new(Budget::new(hi + 1, u64::MAX));
        let raw = open(pdf).unwrap();
        let doc = extract_pdf_within(&raw, &ExtractOptions::default(), &mut budget).unwrap();
        assert!(doc.cut_short.is_some() && doc.pages.len() > 1);
        (doc, budget)
    }

    #[test]
    fn a_pdf_read_short_by_its_pages_leaves_the_budget_to_the_pages_kept() {
        // What the page dropped spent before it stopped is not left spent:
        // what is made of the pages kept is spent from what they left.
        let (mut doc, mut budget) = read_short(ruled_tables(6, 30));
        assert!(budget.budget().memory_left() > 0);
        let mut kept = vec![Element::new("doco:Paragraph", "Kept", "rust", "layout")];
        spend_table_copies(&mut doc, &mut kept, &mut budget).unwrap();
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn the_pages_a_cut_drops_give_back_what_they_spent() {
        // Read short by its glyphs, next to nothing is left: its first
        // table's copies do not fit in that, but do in what the pages after
        // it spent. It is read to fewer pages, not refused.
        let (mut doc, mut budget) = read_short(ruled_tables(6, 30));
        let read = doc.pages.len();
        let mut elements = document::analyze(&mut doc, &[]).elements;
        let first = elements.iter().find(|e| e.cells.is_some()).unwrap();
        assert!(cost(table_copies(first)) > budget.budget().memory_left());
        spend_table_copies(&mut doc, &mut elements, &mut budget).unwrap();
        let kept = doc.pages.len();
        assert!(kept >= 1 && kept < read, "{kept} of {read}");
        assert!(elements.iter().all(|e| e.page < kept));
        assert!(elements.iter().any(|e| e.page == kept - 1));
        assert_eq!(doc.cut_short.unwrap().limit, Limit::Memory);
        assert_eq!(doc.pages_past_limit, 6 - kept);
        // The pages kept are the most that fit: one more does not.
        let mut more = budget.after_pages(kept + 1);
        let (_, all) = analysed(ruled_tables(6, 30));
        let spent_more = all
            .iter()
            .filter(|e| e.page <= kept)
            .try_for_each(|e| more.spend_copies(e));
        assert!(spent_more.is_err());
    }
}
