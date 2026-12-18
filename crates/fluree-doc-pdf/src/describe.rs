//! Which of a PDF's figures a model is sent to describe, on request: the
//! figures the analysis found (a chart, a diagram, a picture with its
//! labels), and the pictures it placed with no figure around them (a
//! photograph), each cut from its page's render (`render` feature).
//!
//! The rules, beside those every described picture is held to
//! (`fluree_doc_image::describe`):
//!
//! - **A scan is not described.** A page the router reads as a scan
//!   ([`crate::route::Reason::Scanned`]) is OCR's or the escalation's,
//!   pictures and all; so is an image covering nine tenths of its page each
//!   way ([`PAGE_SIZED`]), a scan bound into a born-digital document or a
//!   page's background.
//! - **A picture that is text is not described**, but that is judged on
//!   its crop, by the decision every described picture is held to
//!   (`fluree_doc_image::describe::DescribeVerdict`): by OCR's reading of
//!   it where OCR read its region ([`OcrEvidence::of_region`]), else by the
//!   lines probe at the size sent. The router's probe
//!   ([`crate::ImagePlacement::texty`]) takes a chart with legible labels
//!   for text as readily as a capture of a page, and its OCR reading and a
//!   description can stand side by side. Such a picture, and a figure
//!   drawn over one, is cut and judged ([`Candidate::drawing`] false)
//!   rather than sent as a drawing. The router's routing, and what OCR
//!   reads, are as they are without a description.
//! - **A picture under the floor a model is sent is not described**, by its
//!   own pixels ([`crate::ImagePlacement::grid`]): a logo or an icon drawn
//!   large holds no more than its pixels show.
//! - **Each image once**: a picture drawn at several places with the same
//!   pixels ([`crate::ImagePlacement::key`]) is cut and sent once, and its
//!   description placed after each.
//!
//! A figure's text is in the text layer, so a drawing is not probed for
//! text: its labels would make the probe take a chart for a page of text.
//!
//! At most `max` candidates are kept, in reading order, and at most `max`
//! more among the pictures the router's probe took for text, since many of
//! those are text and declined once cut: so a document of screenshots of
//! pages does not crowd its photographs out, and no more than twice `max`
//! crops are cut.

use crate::extract::Document;
use crate::geom::BBox;
use crate::route::{Reason, Route};
use fluree_doc_model::Element;

/// A figure the analysis found ([`crate::document::Analysis::figures`]).
#[derive(Debug, Clone, PartialEq)]
pub struct FigureRegion {
    /// The id its elements carry (`Element::figure`).
    pub id: String,
    pub page: usize,
    /// Its drawing and the labels taken around it, in PDF units, display
    /// frame, as an element's box.
    pub bbox: BBox,
}

/// Share of its page's width and height, each, from which an image is the
/// page's: a scan bound into the document, or a background.
pub const PAGE_SIZED: f64 = 0.9;

/// Share of a picture inside a figure from which it is that figure's, and
/// described with it.
const INSIDE_FIGURE: f64 = 0.5;

/// What is cut from a page and sent to be described.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// `p<page>_d<n>`: the crop's name, and the reading's image.
    pub name: String,
    pub page: usize,
    /// Where it is cut, in PDF units, display frame.
    pub bbox: BBox,
    /// The figures its description is placed after, in reading order: a
    /// figure's own id, or, for a picture drawn with no figure around it,
    /// one made for each place it is drawn ([`Candidate::new_figures`]).
    pub figures: Vec<String>,
    /// A drawing, whose text the layer holds: not probed for text. False
    /// for a picture, and for a figure drawn over a picture the router's
    /// probe took for text: their crop is probed.
    pub drawing: bool,
    /// The router's probe took its picture for text: it may be, and is
    /// counted apart from the others against `max` ([`plan`]).
    pub maybe_text: bool,
    /// The figures no element draws yet, made for it, each with its page
    /// and box ([`insert_figures`]).
    pub new_figures: Vec<(String, usize, BBox)>,
}

/// What [`plan`] chose.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// What is sent, by page and from the top of each.
    pub candidates: Vec<Candidate>,
    /// What is not, by a name for it (`figure-2-0`, `p2_image3`), with why:
    /// `scan`, `small`.
    pub declined: Vec<(String, &'static str)>,
    /// Candidates past `max` ([`plan`]), not cut.
    pub past: usize,
}

/// The figures and pictures of `doc` to describe, on the pages `pages`
/// names (all where `None`), the first in reading order kept: at most
/// `max` of them, and `max` more the router's probe took for text
/// ([`Candidate::maybe_text`]). `figures` are those the analysis found,
/// `elements` what it made of them.
pub fn plan(
    doc: &Document,
    elements: &[Element],
    figures: &[FigureRegion],
    pages: Option<&[usize]>,
    max: usize,
) -> Plan {
    let mut out = Plan::default();
    let drawn: std::collections::HashSet<&str> = elements
        .iter()
        .filter_map(|e| e.figure.as_deref())
        .collect();
    let mut found: Vec<Candidate> = Vec::new();
    // Each picture's candidate, by the key its pixels go by.
    let mut by_key: std::collections::HashMap<u64, usize> = Default::default();
    for page in &doc.pages {
        let pi = page.index;
        if pages.is_some_and(|keep| !keep.contains(&pi)) {
            continue;
        }
        let on_page: Vec<&FigureRegion> = figures.iter().filter(|f| f.page == pi).collect();
        let scanned = matches!(page.routing().route, Route::Vlm(Reason::Scanned));
        let (pw, ph) = page.display_size();
        let images: Vec<(usize, BBox, &crate::extract::ImagePlacement)> = page
            .images
            .iter()
            .enumerate()
            .map(|(k, im)| (k, page.to_display(im.bbox), im))
            .collect();
        for f in &on_page {
            if scanned {
                out.declined.push((f.id.clone(), "scan"));
                continue;
            }
            let over_text = images.iter().any(|(_, b, im)| {
                im.texty == Some(true) && crate::figure::share_inside(b, &f.bbox) >= INSIDE_FIGURE
            });
            let new_figures = if drawn.contains(f.id.as_str()) {
                Vec::new()
            } else {
                vec![(f.id.clone(), pi, f.bbox)]
            };
            found.push(Candidate {
                name: String::new(),
                page: pi,
                bbox: f.bbox,
                figures: vec![f.id.clone()],
                drawing: !over_text,
                maybe_text: over_text,
                new_figures,
            });
        }
        for (k, b, im) in images {
            let name = format!("p{pi}_image{k}");
            if on_page
                .iter()
                .any(|f| crate::figure::share_inside(&b, &f.bbox) >= INSIDE_FIGURE)
            {
                continue;
            }
            let page_sized =
                pw > 0.0 && ph > 0.0 && b.width() / pw > PAGE_SIZED && b.height() / ph > PAGE_SIZED;
            if scanned || page_sized {
                out.declined.push((name, "scan"));
                continue;
            }
            if fluree_doc_model::under_model_floor(im.grid.0, im.grid.1) {
                out.declined.push((name, "small"));
                continue;
            }
            let figure = format!("figure-{pi}-image{k}");
            if let Some(&at) = im.key.as_ref().and_then(|key| by_key.get(key)) {
                let c: &mut Candidate = &mut found[at];
                c.figures.push(figure.clone());
                c.new_figures.push((figure, pi, b));
                continue;
            }
            if let Some(key) = im.key {
                by_key.insert(key, found.len());
            }
            found.push(Candidate {
                name: String::new(),
                page: pi,
                bbox: b,
                figures: vec![figure.clone()],
                drawing: false,
                maybe_text: im.texty == Some(true),
                new_figures: vec![(figure, pi, b)],
            });
        }
    }
    // Reading order, near enough: by page, then from the top.
    found.sort_by(|a, b| {
        (a.page, a.bbox.y0, a.bbox.x0)
            .partial_cmp(&(b.page, b.bbox.y0, b.bbox.x0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let (mut sure, mut maybe) = (0usize, 0usize);
    for mut c in found {
        let kept = if c.maybe_text { &mut maybe } else { &mut sure };
        if *kept >= max {
            out.past += 1;
            continue;
        }
        *kept += 1;
        c.name = format!("p{}_d{}", c.page, out.candidates.len());
        out.candidates.push(c);
    }
    out
}

/// Put in `elements` a figure for each picture the plan describes that no
/// element draws ([`Candidate::new_figures`]): an empty `doco:Figure`, its
/// box the picture's, so the description has a figure to follow and to
/// name (`doc:describes`). Each goes before the first element of its page
/// set lower than it (the top of its box under the picture's top), after
/// the page's last where none is, and after the last element of any page
/// before where its page has none. Named `figure-elem-<n>`, so the elements
/// around keep their ids. Only the figures `described` names are put in: a
/// picture whose description was dropped gets none, and the document stays
/// as read without asking.
pub fn insert_figures(elements: &mut Vec<Element>, plan: &Plan, described: &[&str]) {
    let mut new: Vec<(usize, BBox, String)> = plan
        .candidates
        .iter()
        .flat_map(|c| c.new_figures.iter())
        .filter(|(id, ..)| described.contains(&id.as_str()))
        .map(|(id, page, b)| (*page, *b, id.clone()))
        .collect();
    if new.is_empty() {
        return;
    }
    new.sort_by(|a, b| {
        (a.0, a.1.y0, a.1.x0)
            .partial_cmp(&(b.0, b.1.y0, b.1.x0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut placed: Vec<(usize, usize, Element)> = Vec::with_capacity(new.len());
    for (n, (page, b, id)) in new.into_iter().enumerate() {
        let lower = elements
            .iter()
            .position(|e| e.page == page && e.bbox.is_some_and(|eb| eb.y0 > b.y0));
        let at = lower.unwrap_or_else(|| {
            elements
                .iter()
                .rposition(|e| e.page <= page)
                .map_or(0, |i| i + 1)
        });
        placed.push((
            at,
            n,
            Element {
                id: format!("figure-elem-{:05}", n + 1),
                page,
                bbox: Some(b),
                figure: Some(id),
                ..Element::new("doco:Figure", String::new(), "rust", "picture")
            },
        ));
    }
    placed.sort_by_key(|(at, n, _)| (*at, *n));
    let mut out = Vec::with_capacity(elements.len() + placed.len());
    let mut placed = placed.into_iter().peekable();
    for (i, e) in std::mem::take(elements).into_iter().enumerate() {
        while let Some((_, _, f)) = placed.next_if(|(at, ..)| *at == i) {
            out.push(f);
        }
        out.push(e);
    }
    out.extend(placed.map(|(_, _, f)| f));
    *elements = out;
}

/// Name by what exists the readings of `plan`'s pictures whose figure was
/// never put in: a picture with no figure around it gets one only where its
/// description was kept ([`insert_figures`]), so a reading dropped for it
/// would name a figure the output does not hold. Such a reading names its
/// picture alone (`DescriptionReading::image`, its crop's name) and its
/// page.
pub fn forget_unplaced_figures(readings: &mut [fluree_doc_model::DescriptionReading], plan: &Plan) {
    let new: std::collections::HashSet<&str> = plan
        .candidates
        .iter()
        .flat_map(|c| c.new_figures.iter().map(|(id, ..)| id.as_str()))
        .collect();
    for r in readings.iter_mut().filter(|r| r.dropped.is_some()) {
        if r.figure.as_deref().is_some_and(|f| new.contains(f)) {
            r.figure = None;
        }
    }
}

/// What an OCR reading found in a picture, as the description decision
/// weighs it (`fluree_doc_image::describe::ocr_verdict`): how many words it
/// took, how sure the engine was of them, and how much of the picture they
/// cover. Information about the reading, not a verdict on it: the reading,
/// its words and its place in the output are OCR's, and stay as they are
/// whatever a description makes of this.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OcrEvidence {
    /// Words taken (lines, for an engine that boxes lines, as the built-in
    /// one does). A reading set aside as noise, or refused, took none.
    pub words: usize,
    /// Mean and lowest confidence (0-1) of the words taken, where the
    /// engine gave one.
    pub mean_confidence: Option<f64>,
    pub min_confidence: Option<f64>,
    /// Share of the picture's area under the characters taken: each
    /// character's box, as [`crate::ocr::Injected::chars`] gives it, whose
    /// centre lies in the picture, summed and held to 1. A page of text is
    /// covered far more than a chart whose labels OCR read.
    pub cover: f64,
}

impl OcrEvidence {
    /// Of a picture read on its own (an image given as the document, a
    /// picture a document places): every reading of `injected`, each of
    /// the one page `width` × `height` the picture is, in the display
    /// frame. A reading refused (its words could not be placed) took none.
    pub fn of_picture(injected: &[crate::ocr::Injected], width: f64, height: f64) -> OcrEvidence {
        let area = BBox {
            x0: 0.0,
            y0: 0.0,
            x1: width,
            y1: height,
        };
        let taken: Vec<(&crate::ocr::Injected, usize)> = injected
            .iter()
            .map(|r| (r, if r.refused.is_some() { 0 } else { r.taken }))
            .collect();
        Self::gathered(&taken, &area)
    }

    /// Of a picture of a PDF page, cut at `bbox` (display frame) on `page`:
    /// the readings of the regions OCR read that lie mostly in it, or that
    /// it lies mostly in ([`INSIDE_FIGURE`]). `None` where OCR read no such
    /// region: the picture was not read (no engine, no words written for
    /// it, or a picture the router sends no reader), and the description is
    /// decided without OCR.
    ///
    /// A region's words are counted as far as they are the crop's: in the
    /// share of the region's characters ([`crate::ocr::Injected::chars`],
    /// by their centre) that lie in the crop, all of them for a region the
    /// crop holds whole. A crop that is part of a larger region (one of two
    /// figures cut from one picture) is not given the words of the rest,
    /// which its cover does not count either. The confidence is the
    /// reading's, which a reading of several regions gives for them all.
    pub fn of_region(
        injected: &[crate::ocr::Injected],
        page: usize,
        bbox: &BBox,
    ) -> Option<OcrEvidence> {
        let centre = |c: &BBox| ((c.x0 + c.x1) * 0.5, (c.y0 + c.y1) * 0.5);
        let mut taken: Vec<(&crate::ocr::Injected, usize)> = Vec::new();
        for r in injected.iter().filter(|r| r.page == page) {
            let mut read = false;
            let mut words = 0.0;
            for (region, n) in r.region_words() {
                if crate::figure::share_inside(&region, bbox) < INSIDE_FIGURE
                    && crate::figure::share_inside(bbox, &region) < INSIDE_FIGURE
                {
                    continue;
                }
                read = true;
                let (mut all, mut here) = (0usize, 0usize);
                for c in &r.chars {
                    let (x, y) = centre(c);
                    if region.contains(x, y) {
                        all += 1;
                        here += usize::from(bbox.contains(x, y));
                    }
                }
                words += if all == 0 {
                    n as f64
                } else {
                    n as f64 * here as f64 / all as f64
                };
            }
            if !read {
                continue;
            }
            let words = if r.refused.is_some() {
                0
            } else {
                words.round() as usize
            };
            taken.push((r, words));
        }
        (!taken.is_empty()).then(|| Self::gathered(&taken, bbox))
    }

    /// `taken`, each reading with the words of it counted, over `area`: the
    /// confidence of the readings that took a word, the mean weighted by
    /// their words.
    fn gathered(taken: &[(&crate::ocr::Injected, usize)], area: &BBox) -> OcrEvidence {
        let words: usize = taken.iter().map(|(_, n)| n).sum();
        let (mut sum, mut weight, mut min) = (0.0, 0usize, None::<f64>);
        for (r, n) in taken.iter().filter(|(_, n)| *n > 0) {
            if let Some(m) = r.mean_conf {
                sum += m * *n as f64;
                weight += n;
            }
            if let Some(m) = r.min_conf {
                min = Some(min.map_or(m, |v| v.min(m)));
            }
        }
        let size = (area.width() * area.height()).max(1e-9);
        // Folded from 0: a float sum of nothing is -0.
        let under = taken
            .iter()
            .filter(|(r, n)| *n > 0 && r.refused.is_none())
            .flat_map(|(r, _)| r.chars.iter())
            .filter(|c| area.contains((c.x0 + c.x1) * 0.5, (c.y0 + c.y1) * 0.5))
            .fold(0.0, |sum, c| sum + c.width() * c.height());
        OcrEvidence {
            words,
            mean_confidence: (weight > 0).then(|| sum / weight as f64),
            min_confidence: min,
            cover: (under / size).min(1.0),
        }
    }
}

/// Each candidate of `plan` cut from its page's render at the model's scale
/// ([`crate::escalate::VLM_RENDER_SCALE`]), handed to `f` one at a time with
/// its pixels: a page is rendered once for all its candidates, and dropped
/// before the next.
#[cfg(feature = "render")]
pub fn for_each_crop(
    pdf: &hayro_syntax::Pdf,
    doc: &Document,
    plan: &Plan,
    mut f: impl FnMut(&Candidate, fluree_doc_vision::Pixels),
) {
    let mut jobs: crate::escalate::CropJobs = Vec::new();
    for c in &plan.candidates {
        let tag = c.name.split_once('_').map_or("", |(_, t)| t).to_string();
        match jobs.last_mut() {
            Some((p, Some(regions))) if *p == c.page => regions.push((tag, c.bbox)),
            _ => jobs.push((c.page, Some(vec![(tag, c.bbox)]))),
        }
    }
    let by_name: std::collections::HashMap<&str, &Candidate> = plan
        .candidates
        .iter()
        .map(|c| (c.name.as_str(), c))
        .collect();
    crate::escalate::for_each_displayed_crop_of(
        pdf,
        doc,
        &jobs,
        crate::escalate::CropScale::Model,
        |crop| {
            if let Some(c) = by_name.get(crop.name.as_str()) {
                f(c, crop.pixels);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bbox(x0: f64, y0: f64, x1: f64, y1: f64) -> BBox {
        BBox { x0, y0, x1, y1 }
    }

    fn el(page: usize, y0: f64, text: &str) -> Element {
        Element {
            id: format!("elem-{text}"),
            page,
            bbox: Some(bbox(50.0, y0, 500.0, y0 + 12.0)),
            ..Element::new("doco:Paragraph", text, "rust", "layout")
        }
    }

    fn candidate(page: usize, id: &str, b: BBox) -> Candidate {
        Candidate {
            name: format!("p{page}_d0"),
            page,
            bbox: b,
            figures: vec![id.into()],
            drawing: false,
            maybe_text: false,
            new_figures: vec![(id.into(), page, b)],
        }
    }

    #[test]
    fn a_picture_with_no_figure_gets_one_at_its_place_on_its_page() {
        let mut els = vec![
            el(0, 100.0, "top"),
            el(0, 400.0, "below the photo"),
            el(1, 100.0, "next page"),
            el(3, 100.0, "page four"),
        ];
        let plan = Plan {
            candidates: vec![
                candidate(0, "figure-0-image0", bbox(50.0, 150.0, 500.0, 350.0)),
                candidate(1, "figure-1-image0", bbox(50.0, 500.0, 500.0, 700.0)),
                candidate(2, "figure-2-image1", bbox(50.0, 50.0, 500.0, 300.0)),
                candidate(3, "figure-3-image0", bbox(50.0, 50.0, 500.0, 300.0)),
            ],
            ..Default::default()
        };
        insert_figures(
            &mut els,
            &plan,
            &["figure-0-image0", "figure-1-image0", "figure-2-image1"],
        );
        let got: Vec<(&str, Option<&str>)> = els
            .iter()
            .map(|e| (e.id.as_str(), e.figure.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("elem-top", None),
                ("figure-elem-00001", Some("figure-0-image0")),
                ("elem-below the photo", None),
                ("elem-next page", None),
                ("figure-elem-00002", Some("figure-1-image0")),
                // A page of nothing but the picture: after the page before.
                ("figure-elem-00003", Some("figure-2-image1")),
                // Its description dropped, it gets no figure.
                ("elem-page four", None),
            ]
        );
        assert!(els[1].text.is_empty());
        assert_eq!(els[1].kind, "doco:Figure");
        assert_eq!(els[1].bbox, Some(bbox(50.0, 150.0, 500.0, 350.0)));
    }

    /// An image placed on a page: its box, what the probe made of it, its
    /// own pixels and its key.
    type Placed = (BBox, Option<bool>, (u32, u32), Option<u64>);

    /// A page of `glyphs` glyphs, 600 × 800, with `images`.
    fn page(index: usize, glyphs: usize, images: Vec<Placed>) -> crate::extract::Page {
        let glyph = |i: usize| crate::glyph::Glyph {
            text: "a".into(),
            bbox: Some(bbox(10.0, 10.0, 15.0, 20.0)),
            page: index,
            origin: (10.0, 20.0),
            rotation_deg: 0.0,
            font_size: 10.0,
            weight: None,
            italic: false,
            advance: None,
            draw_index: i,
            ocr: None,
        };
        crate::extract::Page {
            index,
            glyphs: (0..glyphs).map(glyph).collect(),
            images: images
                .into_iter()
                .map(|(bbox, texty, grid, key)| crate::extract::ImagePlacement {
                    bbox,
                    texty,
                    ppi: None,
                    bitonal: false,
                    grid,
                    key,
                })
                .collect(),
            rules: Vec::new(),
            routing: None,
            fills: Vec::new(),
            dots: Vec::new(),
            traces: Vec::new(),
            ticks: Vec::new(),
            width: 600.0,
            height: 800.0,
            rotation: 0,
            ocr: None,
            warnings: Vec::new(),
        }
    }

    fn doc(pages: Vec<crate::extract::Page>) -> Document {
        Document {
            pages,
            pages_past_limit: 0,
            cut_short: None,
            title: None,
        }
    }

    #[test]
    fn figures_and_pictures_are_planned_and_scans_and_icons_are_not() {
        let photo = bbox(50.0, 300.0, 400.0, 550.0);
        let d = doc(vec![
            page(
                0,
                400,
                vec![
                    // A photograph, then the same drawn again lower down.
                    (photo, Some(false), (1600, 1200), Some(7)),
                    (
                        bbox(50.0, 600.0, 400.0, 790.0),
                        Some(false),
                        (1600, 1200),
                        Some(7),
                    ),
                    // A capture the router's probe took for text, routed
                    // to OCR: cut, to be probed as described pictures are.
                    (
                        bbox(420.0, 300.0, 590.0, 500.0),
                        Some(true),
                        (900, 900),
                        None,
                    ),
                    // An icon drawn large from 64 pixels.
                    (
                        bbox(420.0, 600.0, 590.0, 790.0),
                        Some(false),
                        (64, 64),
                        None,
                    ),
                    // Inside the chart below: the chart's.
                    (bbox(60.0, 60.0, 200.0, 200.0), None, (800, 800), None),
                ],
            ),
            // A scan: one image the size of the page, no text.
            page(
                1,
                0,
                vec![(bbox(0.0, 0.0, 600.0, 800.0), Some(true), (2550, 3300), None)],
            ),
            // A page of text under a background the size of the page.
            page(
                2,
                400,
                vec![(
                    bbox(0.0, 0.0, 600.0, 800.0),
                    Some(false),
                    (2550, 3300),
                    None,
                )],
            ),
        ]);
        let figures = vec![
            FigureRegion {
                id: "figure-0-0".into(),
                page: 0,
                bbox: bbox(40.0, 40.0, 300.0, 250.0),
            },
            FigureRegion {
                id: "figure-1-0".into(),
                page: 1,
                bbox: bbox(40.0, 40.0, 300.0, 250.0),
            },
        ];
        let mut chart = Element::new("doco:Figure", "Sales", "rust", "fills");
        chart.figure = Some("figure-0-0".into());
        let plan = plan(&d, &[chart], &figures, None, 10);
        let got: Vec<(&str, &[String], bool, bool, usize)> = plan
            .candidates
            .iter()
            .map(|c| {
                (
                    c.name.as_str(),
                    c.figures.as_slice(),
                    c.drawing,
                    c.maybe_text,
                    c.new_figures.len(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("p0_d0", &["figure-0-0".to_string()][..], true, false, 0),
                (
                    "p0_d1",
                    &["figure-0-image0".to_string(), "figure-0-image1".to_string()][..],
                    false,
                    false,
                    2
                ),
                (
                    "p0_d2",
                    &["figure-0-image2".to_string()][..],
                    false,
                    true,
                    1
                ),
            ]
        );
        assert_eq!(plan.candidates[1].bbox, photo);
        assert_eq!(
            plan.declined,
            [
                ("p0_image3".to_string(), "small"),
                ("figure-1-0".to_string(), "scan"),
                ("p1_image0".to_string(), "scan"),
                ("p2_image0".to_string(), "scan"),
            ]
        );
        // Past the most one document sends, the first in reading order
        // are kept, and as many again of those that may be text; only on
        // the pages asked for.
        let few = super::plan(&d, &[], &figures, None, 1);
        assert_eq!((few.candidates.len(), few.past), (2, 1));
        assert_eq!(few.candidates[0].new_figures.len(), 1);
        assert!(few.candidates[1].maybe_text);
        assert_eq!(few.candidates[1].name, "p0_d1");
        let none = super::plan(&d, &[], &figures, Some(&[2]), 10);
        assert!(none.candidates.is_empty());
    }

    /// A whole OCR reading of `page`, `regions` read with the words taken
    /// in each, its characters boxed at `chars`.
    fn injected(
        page: usize,
        regions: Vec<BBox>,
        taken: Vec<(usize, usize)>,
        chars: Vec<BBox>,
        mean: f64,
    ) -> crate::ocr::Injected {
        crate::ocr::Injected {
            page,
            crop: crate::ocr::Crop::Page,
            refused: None,
            taken: taken.iter().map(|(_, n)| n).sum(),
            dropped: 0,
            mean_conf: Some(mean),
            min_conf: Some(mean - 0.1),
            engine: None,
            noise: None,
            skew_deg: 0.0,
            chars,
            regions_taken: taken,
            regions,
        }
    }

    #[test]
    fn what_ocr_read_in_a_picture_is_its_words_their_confidence_and_their_cover() {
        // Two regions on page 1: a capture under the candidate, and a
        // table elsewhere; ten characters of 10 × 10 in the capture.
        let capture = bbox(100.0, 100.0, 300.0, 200.0);
        let chars: Vec<BBox> = (0..10)
            .map(|i| {
                let x = 110.0 + 15.0 * f64::from(i);
                bbox(x, 120.0, x + 10.0, 130.0)
            })
            .collect();
        let far = bbox(400.0, 500.0, 410.0, 510.0);
        let read = vec![injected(
            1,
            vec![capture, bbox(50.0, 400.0, 500.0, 700.0)],
            vec![(0, 3), (1, 40)],
            chars.iter().copied().chain([far]).collect(),
            0.97,
        )];
        let got = OcrEvidence::of_region(&read, 1, &bbox(95.0, 95.0, 305.0, 205.0)).unwrap();
        // The capture's region's words alone, and its characters' boxes
        // over the candidate's area (210 × 110).
        assert_eq!(got.words, 3);
        assert!(
            (got.mean_confidence.unwrap() - 0.97).abs() < 1e-9,
            "{got:?}"
        );
        assert!(
            (got.cover - 1000.0 / (210.0 * 110.0)).abs() < 1e-9,
            "{got:?}"
        );
        // No region read under a picture of another page, or elsewhere on
        // this one: OCR did not read it.
        assert_eq!(OcrEvidence::of_region(&read, 0, &capture), None);
        assert_eq!(
            OcrEvidence::of_region(&read, 1, &bbox(0.0, 0.0, 50.0, 50.0)),
            None
        );
        // A region read whose words were all set aside as noise: read, and
        // nothing taken.
        let noise = vec![injected(1, vec![capture], Vec::new(), Vec::new(), 0.4)];
        let got = OcrEvidence::of_region(&noise, 1, &capture).unwrap();
        assert_eq!((got.words, got.mean_confidence, got.cover), (0, None, 0.0));
        // A picture read on its own: every reading's words, over all of it.
        let whole = OcrEvidence::of_picture(&read, 600.0, 800.0);
        assert_eq!(whole.words, 43);
        assert!((whole.cover - 1100.0 / 480_000.0).abs() < 1e-9, "{whole:?}");
        let mut refused = read;
        refused[0].refused = Some("words off the picture");
        assert_eq!(OcrEvidence::of_picture(&refused, 600.0, 800.0).words, 0);
    }

    #[test]
    fn a_regions_reading_is_counted_by_its_routed_index() {
        // The reading of a page's third routed region: its one region, its
        // words keyed by the region's index on the page, 2.
        let region = bbox(100.0, 100.0, 300.0, 200.0);
        let chars: Vec<BBox> = (0..12)
            .map(|i| {
                let x = 105.0 + 15.0 * f64::from(i);
                bbox(x, 120.0, x + 10.0, 130.0)
            })
            .collect();
        let mut read = injected(1, vec![region], vec![(2, 12)], chars, 0.99);
        read.crop = crate::ocr::Crop::Region(2);
        assert_eq!(read.region_words(), [(region, 12)]);
        let got = OcrEvidence::of_region(&[read], 1, &region).unwrap();
        assert_eq!(got.words, 12, "{got:?}");
    }

    #[test]
    fn a_crop_that_is_part_of_a_region_is_given_the_words_of_its_part() {
        // One picture read as one region, two figures cut from it: twenty
        // characters in its left half, none in its right.
        let region = bbox(0.0, 0.0, 400.0, 200.0);
        let chars: Vec<BBox> = (0..20)
            .map(|i| {
                let (x, y) = (
                    10.0 + 18.0 * f64::from(i % 10),
                    20.0 + 40.0 * f64::from(i / 10),
                );
                bbox(x, y, x + 12.0, y + 20.0)
            })
            .collect();
        let read = vec![injected(1, vec![region], vec![(0, 30)], chars, 0.99)];
        let left = OcrEvidence::of_region(&read, 1, &bbox(0.0, 0.0, 200.0, 200.0)).unwrap();
        let right = OcrEvidence::of_region(&read, 1, &bbox(200.0, 0.0, 400.0, 200.0)).unwrap();
        assert_eq!((left.words, right.words), (30, 0), "{left:?} {right:?}");
        assert_eq!(right.cover, 0.0);
        // The top left quarter holds the first line's ten characters: half
        // the characters, half the words.
        let top = OcrEvidence::of_region(&read, 1, &bbox(0.0, 0.0, 200.0, 50.0)).unwrap();
        assert_eq!(top.words, 15, "{top:?}");
    }

    #[test]
    fn a_reading_dropped_for_a_picture_with_no_figure_names_the_picture() {
        let reading = |figure: &str, dropped: Option<&str>| fluree_doc_model::DescriptionReading {
            figure: Some(figure.into()),
            image: Some("p0_d0".into()),
            page: Some(0),
            time: None,
            model: None,
            prompt: "describe-image-v1".into(),
            sent: fluree_doc_model::Sent {
                mime: "image/png".into(),
                bytes: 1,
                width: None,
                height: None,
                duration_ms: None,
            },
            dropped: dropped.map(str::to_string),
        };
        let plan = Plan {
            candidates: vec![candidate(0, "figure-0-image3", bbox(0.0, 0.0, 9.0, 9.0))],
            ..Default::default()
        };
        let mut readings = [
            reading("figure-0-image3", Some("failed")),
            reading("figure-0-image3", None),
            // A figure the analysis found exists, dropped or not.
            reading("figure-0-1", Some("empty")),
        ];
        forget_unplaced_figures(&mut readings, &plan);
        let figures: Vec<Option<&str>> = readings.iter().map(|r| r.figure.as_deref()).collect();
        assert_eq!(figures, [None, Some("figure-0-image3"), Some("figure-0-1")]);
    }
}
