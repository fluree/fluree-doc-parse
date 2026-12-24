//! Shared plumbing: input discovery, the run's configuration and mode, and
//! the model-tier splice used by `convert` and the dev renderers alike.

use std::path::{Path, PathBuf};

/// The reader a file goes to, by its content first, its name only where
/// the content cannot tell (`fluree_doc_read::detect`): what `convert`
/// reads it as, and `render-routed` crops it as.
pub(crate) fn input_kind(path: &Path, data: &[u8]) -> fluree_doc_read::Kind {
    fluree_doc_read::detect(data, &fluree_doc_read::Hint::named(path))
}

/// What an XPS page is read through by OCR: the picture of a page that is
/// only a picture, whole, or the part of a picture under each raster region
/// the router lists on a page of text, its pixels decoded upright, and the
/// box on the page they show. The crop is named as a PDF's is (`p<N>_full`,
/// `p<N>_r<i>`), so its words and its readings go by the same names.
pub(crate) struct XpsCrop {
    pub page: usize,
    pub crop: fluree_doc_pdf::ocr::Crop,
    pub pixels: fluree_doc_vision::Pixels,
    pub bbox: fluree_doc_pdf::geom::BBox,
    /// The manifest's reason: why the router sends it to a reader.
    pub reason: &'static str,
}

/// A crop of an XPS page before its picture is decoded: the picture, and
/// the region of it the crop shows (`None`: all of it).
#[derive(Clone)]
pub(crate) struct XpsCropPlan<'x> {
    pub page: usize,
    pub crop: fluree_doc_pdf::ocr::Crop,
    pub image: &'x fluree_doc_xps::PageImage,
    region: Option<fluree_doc_pdf::geom::BBox>,
    pub reason: &'static str,
}

impl XpsCropPlan<'_> {
    /// The pixels of its picture, `width` × `height` upright, the crop
    /// shows (`[x0, y0, x1, y1)`), and the box on the page they show.
    pub(crate) fn rect(
        &self,
        width: u32,
        height: u32,
    ) -> Option<([u32; 4], fluree_doc_pdf::geom::BBox)> {
        match &self.region {
            None => (width > 0 && height > 0).then_some(([0, 0, width, height], self.image.bbox)),
            Some(region) => crop_rect(width, height, &self.image.bbox, region),
        }
    }

    /// The box on the page the crop shows, by its picture's size alone:
    /// what words read from its pixels are placed by.
    pub(crate) fn bbox(&self, data: &[u8]) -> Result<fluree_doc_pdf::geom::BBox, String> {
        let bytes = fluree_doc_xps::read_image(data, &self.image.part)?;
        let (w, h) = fluree_doc_image::upright_size(&bytes)?;
        self.rect(w, h)
            .map(|(_, b)| b)
            .ok_or_else(|| format!("{}: shows nothing of its picture", self.image.part))
    }
}

/// The crops of an XPS document's pages (all, or those `pages` keeps), in
/// page order, before any picture is decoded. Each page's pictures are
/// found among its own, the document's grouped by page once: a walk of all
/// of them for each page made a document of many pages of small pictures
/// cost their product.
pub(crate) fn xps_crop_plans<'x>(
    xps: &'x fluree_doc_xps::Xps,
    pages: Option<&[usize]>,
) -> Vec<XpsCropPlan<'x>> {
    use fluree_doc_pdf::escalate::CropReason;
    use fluree_doc_pdf::ocr::Crop;
    use fluree_doc_pdf::route::{decide, ocr_regions, Route};
    let mut by_page: std::collections::HashMap<usize, Vec<&fluree_doc_xps::PageImage>> =
        std::collections::HashMap::new();
    for im in &xps.images {
        by_page.entry(im.page).or_default().push(im);
    }
    let mut out = Vec::new();
    for p in &xps.doc.pages {
        if pages.is_some_and(|keep| !keep.contains(&p.index)) {
            continue;
        }
        let on_page = by_page.get(&p.index).map_or(&[][..], Vec::as_slice);
        match decide(p).0 {
            Route::Vlm(reason) => {
                // The page's largest picture, as `Xps::page_image` finds it.
                let area =
                    |b: &fluree_doc_pdf::geom::BBox| b.width().max(0.0) * b.height().max(0.0);
                let largest = on_page
                    .iter()
                    .copied()
                    .max_by(|a, b| area(&a.bbox).total_cmp(&area(&b.bbox)));
                if let Some(image) = largest {
                    out.push(XpsCropPlan {
                        page: p.index,
                        crop: Crop::Page,
                        image,
                        region: None,
                        reason: CropReason::from(reason).as_str(),
                    });
                }
            }
            Route::VlmRegions(routed) => {
                for (i, region) in ocr_regions(p).into_iter().enumerate() {
                    let area = |b: &fluree_doc_pdf::geom::BBox| {
                        (b.x1.min(region.x1) - b.x0.max(region.x0)).max(0.0)
                            * (b.y1.min(region.y1) - b.y0.max(region.y0)).max(0.0)
                    };
                    let Some(image) = on_page
                        .iter()
                        .copied()
                        .filter(|im| area(&im.bbox) > 0.0)
                        .max_by(|a, b| area(&a.bbox).total_cmp(&area(&b.bbox)))
                    else {
                        continue;
                    };
                    out.push(XpsCropPlan {
                        page: p.index,
                        crop: Crop::Region(i),
                        image,
                        region: Some(region),
                        reason: if i < routed.len() {
                            CropReason::Region.as_str()
                        } else {
                            CropReason::SmallRegion.as_str()
                        },
                    });
                }
            }
            Route::Deterministic => {}
        }
    }
    out
}

/// The pictures of an XPS document's pages that none of its crops
/// (`plans`, of every page) is cut from: one beside a page's own
/// picture, one a page of text holds outside its routed regions or under a
/// larger one there, any on a page the router reads as text. Each is read
/// whole, as a figure, as a DOCX's pictures are
/// ([`fluree_doc_xps::place_figures`]).
pub(crate) fn xps_figure_pictures<'x>(
    xps: &'x fluree_doc_xps::Xps,
    plans: &[XpsCropPlan<'x>],
) -> Vec<&'x fluree_doc_xps::PageImage> {
    let cropped: std::collections::HashSet<*const fluree_doc_xps::PageImage> =
        plans.iter().map(|p| std::ptr::from_ref(p.image)).collect();
    xps.images
        .iter()
        .filter(|im| !cropped.contains(&std::ptr::from_ref(*im)))
        .collect()
}

/// The most pixels the pictures one page of an XPS document's crops are cut
/// from may hold, decoded: 512 million, two gigabytes of RGBA. A page's
/// pictures are held while its crops are cut, and let go at the next.
pub(crate) const MAX_XPS_PAGE_CROP_PIXELS: u64 = 1 << 29;

/// The most pixels all of a document's pictures are decoded to, one page
/// at a time: 8 billion, the time decoding takes. A scan at 300 dpi is
/// about 8.4 million pixels a page, so about 950 such pages are read, where
/// a bound on the whole document as on one page read about 60.
pub(crate) const MAX_XPS_CROP_PIXELS: u64 = 1 << 33;

/// The crops `plans` lists, each handed to `each` as soon as it is cut: a
/// page's pictures are decoded when it is reached and let go when the next
/// is, so a document's pictures are never held at once. Each picture's size
/// is checked against what is left of [`MAX_XPS_PAGE_CROP_PIXELS`] for its
/// page, and of [`MAX_XPS_CROP_PIXELS`] for the document, before it is
/// decoded: past the page's, the picture is not read; past the document's,
/// no more are. Returns a message for each picture that does not decode or
/// is past its page's bound, and one for those past the document's.
pub(crate) fn xps_crops(
    data: &[u8],
    plans: &[XpsCropPlan<'_>],
    each: &mut dyn FnMut(XpsCrop),
) -> Vec<String> {
    xps_crops_within(
        data,
        plans,
        (MAX_XPS_PAGE_CROP_PIXELS, MAX_XPS_CROP_PIXELS),
        each,
    )
}

fn xps_crops_within(
    data: &[u8],
    plans: &[XpsCropPlan<'_>],
    (page_pixels, max_pixels): (u64, u64),
    each: &mut dyn FnMut(XpsCrop),
) -> Vec<String> {
    let mut failed = Vec::new();
    let mut left = max_pixels;
    let mut page_left = page_pixels;
    // The first picture past the budget, and how many more were not read.
    let mut past: Option<(&str, usize)> = None;
    // This page's pictures, decoded: a page may cut several regions from
    // one.
    let mut page = None;
    let mut decoded: std::collections::HashMap<
        &str,
        Option<std::rc::Rc<fluree_doc_vision::Pixels>>,
    > = Default::default();
    for plan in plans {
        if page != Some(plan.page) {
            decoded.clear();
            page = Some(plan.page);
            page_left = page_pixels;
        }
        let part = plan.image.part.as_str();
        let pixels = match decoded.get(part) {
            Some(p) => p.clone(),
            None if past.is_some() => {
                if let Some((_, more)) = past.as_mut() {
                    *more += 1;
                }
                continue;
            }
            None => {
                let (mut over, mut page_over) = (false, false);
                let read = fluree_doc_xps::read_image(data, part).and_then(|bytes| {
                    let (w, h) = fluree_doc_image::upright_size(&bytes)?;
                    let n = u64::from(w) * u64::from(h);
                    if n > page_left {
                        page_over = true;
                        return Err(format!(
                            "not read, past the {page_pixels} pixels a page's pictures are read to"
                        ));
                    }
                    if n > left {
                        over = true;
                        return Err(String::new());
                    }
                    left -= n;
                    page_left -= n;
                    fluree_doc_image::decode(&bytes).map(|d| d.pixels)
                });
                let p = match read {
                    Ok(p) => Some(std::rc::Rc::new(p)),
                    Err(_) if over => {
                        past = Some((part, 0));
                        continue;
                    }
                    Err(e) if page_over => {
                        failed.push(format!("{part}: {e}"));
                        None
                    }
                    Err(e) => {
                        failed.push(format!("{part}: {e}"));
                        None
                    }
                };
                decoded.insert(part, p.clone());
                p
            }
        };
        let Some(pixels) = pixels else {
            continue;
        };
        let Some((rect, bbox)) = plan.rect(pixels.width, pixels.height) else {
            continue;
        };
        let pixels = if rect == [0, 0, pixels.width, pixels.height] {
            // The whole picture: handed over, not copied, where nothing
            // else on the page is cut from it.
            drop(decoded.remove(part));
            std::rc::Rc::try_unwrap(pixels).unwrap_or_else(|p| (*p).clone())
        } else {
            let Some(p) = cut(&pixels, rect) else {
                continue;
            };
            p
        };
        each(XpsCrop {
            page: plan.page,
            crop: plan.crop,
            pixels,
            bbox,
            reason: plan.reason,
        });
    }
    if let Some((part, more)) = past {
        let and = match more {
            0 => String::new(),
            1 => " and the crop after it".into(),
            n => format!(" and the {n} crops after it"),
        };
        failed.push(format!(
            "{part}{and}: not read, past the {max_pixels} pixels a document's pictures are read to"
        ));
    }
    failed
}

/// The part of a picture `width` × `height` drawn at `drawn` that `region`
/// covers: its pixels (`[x0, y0, x1, y1)`), and the box on the page they
/// show.
fn crop_rect(
    width: u32,
    height: u32,
    drawn: &fluree_doc_pdf::geom::BBox,
    region: &fluree_doc_pdf::geom::BBox,
) -> Option<([u32; 4], fluree_doc_pdf::geom::BBox)> {
    let (w, h) = (f64::from(width), f64::from(height));
    let (sx, sy) = (w / drawn.width(), h / drawn.height());
    if !(sx.is_finite() && sy.is_finite()) {
        return None;
    }
    let x0 = ((region.x0.max(drawn.x0) - drawn.x0) * sx)
        .floor()
        .clamp(0.0, w) as u32;
    let y0 = ((region.y0.max(drawn.y0) - drawn.y0) * sy)
        .floor()
        .clamp(0.0, h) as u32;
    let x1 = ((region.x1.min(drawn.x1) - drawn.x0) * sx)
        .ceil()
        .clamp(0.0, w) as u32;
    let y1 = ((region.y1.min(drawn.y1) - drawn.y0) * sy)
        .ceil()
        .clamp(0.0, h) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let bbox = fluree_doc_pdf::geom::BBox {
        x0: drawn.x0 + f64::from(x0) / sx,
        y0: drawn.y0 + f64::from(y0) / sy,
        x1: drawn.x0 + f64::from(x1) / sx,
        y1: drawn.y0 + f64::from(y1) / sy,
    };
    Some(([x0, y0, x1, y1], bbox))
}

/// The pixels `[x0, y0, x1, y1)` of a picture.
fn cut(
    pixels: &fluree_doc_vision::Pixels,
    [x0, y0, x1, y1]: [u32; 4],
) -> Option<fluree_doc_vision::Pixels> {
    let (cw, ch) = (x1 - x0, y1 - y0);
    let n = pixels.layout.channels();
    let mut data = Vec::with_capacity(cw as usize * ch as usize * n);
    for y in y0..y1 {
        let row = (y as usize * pixels.width as usize + x0 as usize) * n;
        data.extend_from_slice(pixels.data.get(row..row + cw as usize * n)?);
    }
    fluree_doc_vision::Pixels::new(cw, ch, pixels.layout, data)
}

/// The flag that raises `limit`, where one does: a reader's own bounds are
/// fixed.
pub(crate) fn raised_by(limit: fluree_doc_model::budget::Limit) -> Option<&'static str> {
    use fluree_doc_model::budget::Limit;
    match limit {
        Limit::Memory => Some("--max-memory"),
        Limit::Work => Some("--max-work"),
        Limit::Pages => Some("--max-pages"),
        _ => None,
    }
}

/// A reader's error as `fdoc` says it: its message and, where it is a
/// limit passed that a flag raises, the flag (`... may take (raise it with
/// --max-memory)`). The limit is the error itself or one of its sources.
pub(crate) fn refused(e: &(dyn std::error::Error + 'static)) -> String {
    match limit_passed(e).and_then(|t| raised_by(t.limit())) {
        Some(flag) => format!("{e} (raise it with {flag})"),
        None => e.to_string(),
    }
}

/// The most items [`listed`] gives of a list.
const LISTED: usize = 20;

/// `items` as a message lists them, between `sep`: the first [`LISTED`] of
/// them, each cut as a part's name is (`short_name`), then how many more
/// there are. How many an input makes, and how long, is the input's choice.
pub(crate) fn listed(items: &[String], sep: &str) -> String {
    let mut shown: Vec<String> = items
        .iter()
        .take(LISTED)
        .map(|item| fluree_doc_ooxml::short_name(item).into_owned())
        .collect();
    if items.len() > LISTED {
        shown.push(format!("and {} more", items.len() - LISTED));
    }
    shown.join(sep)
}

/// The warning of what a reader left out of `stem`, each note once. The
/// reader bounds its own notes and what they name, and counts those past
/// the first 20 in one more: [`listed`], that count would be taken for an
/// item, and said beside another.
pub(crate) fn not_read(stem: &str, left_out: &[String]) -> String {
    let notes = counted(left_out).join(", ");
    format!("warning: {stem}: not read: {notes}")
}

/// Each of `items` once, in the order first met, with how many times it is
/// there where that is more than one.
pub(crate) fn counted(items: &[String]) -> Vec<String> {
    let mut at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut out: Vec<(&str, usize)> = Vec::new();
    for item in items {
        let i = *at.entry(item).or_insert(out.len());
        match out.get_mut(i) {
            Some((_, n)) => *n += 1,
            None => out.push((item, 1)),
        }
    }
    out.into_iter()
        .map(|(item, n)| match n {
            1 => item.to_string(),
            n => format!("{item} ({n} times)"),
        })
        .collect()
}

/// The limit `e` says was passed, where it is the error itself or one of
/// its sources, or one a [`fluree_doc_read::ReadError`] among them holds (it
/// has no source: its message says its cause): none where the reader
/// refused for another reason.
pub(crate) fn limit_passed<'a>(
    e: &'a (dyn std::error::Error + 'static),
) -> Option<&'a fluree_doc_model::budget::TooLarge> {
    let mut cause = Some(e);
    while let Some(c) = cause {
        if let Some(t) = c
            .downcast_ref::<fluree_doc_read::ReadError>()
            .and_then(fluree_doc_read::ReadError::limit_passed)
        {
            return Some(t);
        }
        if let Some(t) = c.downcast_ref::<fluree_doc_model::budget::TooLarge>() {
            return Some(t);
        }
        cause = c.source();
    }
    None
}

/// The part of a picture drawn at `drawn` that `region` covers: its pixels,
/// and the box on the page they show.
#[cfg(test)]
fn crop_pixels(
    pixels: &fluree_doc_vision::Pixels,
    drawn: &fluree_doc_pdf::geom::BBox,
    region: &fluree_doc_pdf::geom::BBox,
) -> Option<(fluree_doc_vision::Pixels, fluree_doc_pdf::geom::BBox)> {
    let (rect, bbox) = crop_rect(pixels.width, pixels.height, drawn, region)?;
    Some((cut(pixels, rect)?, bbox))
}

/// The files in a directory `convert` reads, in name order; why not, where
/// the directory cannot be read (`cannot read <dir>: <why>`).
///
/// An error, not a panic: a panic's message is printed by the panic hook,
/// and a directory the user did not name (one inside the one given) can
/// carry a name of any characters.
pub(crate) fn sources_in(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && fluree_doc_read::Kind::by_name(p).is_some())
        .collect();
    v.sort();
    Ok(v)
}

/// `path` alone, or the files [`sources_in`] the directory it is; `None`,
/// the error said on stderr, where that directory cannot be read.
pub(crate) fn files_of(path: &Path) -> Option<Vec<PathBuf>> {
    if !path.is_dir() {
        return Some(vec![path.to_path_buf()]);
    }
    sources_in(path).map_err(|e| say!("error: {e}")).ok()
}

/// The records in a directory `convert` reads, in name order: media assets
/// (`.axf`) always, since what every asset holds is known, and `.xml` and
/// `.json` files when `planned` (a reading plan says how to read them).
///
/// Kept apart from [`sources_in`], which the other commands share: those
/// read documents, and a record is one only to `convert`.
///
/// Why not, as [`sources_in`] says it, where the directory cannot be read.
pub(crate) fn records_in(dir: &Path, planned: bool) -> Result<Vec<PathBuf>, String> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            let hint = fluree_doc_read::Hint::named(p);
            p.is_file() && (hint.names_an_asset() || (planned && hint.names_a_record()))
        })
        .collect();
    v.sort();
    Ok(v)
}

/// What the file at `path` is, told as `convert` tells it, by its name and the
/// first `SNIFFED` bytes; `None` where it cannot be read.
pub(crate) fn kind_of(path: &Path) -> Option<fluree_doc_read::Kind> {
    use std::io::Read;
    /// Enough of a file for every container `fluree-doc-media` tells by its
    /// head, five transport packets and a file-type box included.
    const SNIFFED: u64 = 64 << 10;
    let mut head = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(SNIFFED).read_to_end(&mut head))
        .ok()?;
    Some(input_kind(path, &head))
}

/// Whether the file at `path` is an audio or video recording ([`kind_of`]).
fn is_recording(path: &Path) -> bool {
    kind_of(path) == Some(fluree_doc_read::Kind::Media)
}

/// Whether every file `inputs` name, each given or in a directory given,
/// is an audio or video recording, told as `convert` tells it, by its name
/// and its first bytes ([`is_recording`]); `false` for stdin, read only later,
/// for a directory holding records, and for nothing at all.
///
/// A recording is read by a model and by nothing under it: a run of
/// recordings alone needs no OCR assets for the mode a model's readings
/// raise it to.
pub(crate) fn recordings_only(inputs: &[PathBuf]) -> bool {
    let mut files = Vec::new();
    for input in inputs {
        if input == Path::new("-") {
            return false;
        }
        if input.is_dir() {
            // A directory that does not list is said by the run itself.
            match (records_in(input, true), sources_in(input)) {
                (Ok(records), Ok(sources)) if records.is_empty() => files.extend(sources),
                _ => return false,
            }
        } else {
            files.push(input.clone());
        }
    }
    !files.is_empty() && files.iter().all(|f| is_recording(f))
}

pub(crate) fn stem_of(pdf: &Path) -> &str {
    pdf.file_stem().and_then(|x| x.to_str()).unwrap_or("doc")
}

/// The crop render scale, the library's: the crops `render-routed`
/// writes and the ones `convert --escalate` sends are the same pixels.
pub(crate) use fluree_doc_pdf::escalate::VLM_RENDER_SCALE;

/// An opened OCR engine, shared by every document of a run.
#[derive(Clone)]
pub(crate) struct OcrHandle(pub std::sync::Arc<dyn fluree_doc_vision::OcrEngine>);

impl std::fmt::Debug for OcrHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OcrHandle({})", self.0.name())
    }
}

/// Where the optional model tiers read their sidecar files from. Flags
/// override the corresponding `FDOC_*` environment variables; the environment
/// remains so benchmark harnesses can configure tiers without touching the
/// adapter command line.
#[derive(Debug, Clone, Default)]
pub(crate) struct TierConfig {
    pub tier_results: Option<PathBuf>,
    pub structure_results: Option<PathBuf>,
    /// OCR word readings, added as glyphs before analysis.
    pub ocr_words: Option<PathBuf>,
    /// An OCR engine reading routed pixels in this run, opened once.
    pub ocr: Option<OcrHandle>,
    pub emit_anchors: bool,
    /// Call the configured reader during this run.
    pub escalate: bool,
    /// Describe pictures with the configured reader, and how
    /// (`--describe-images`): checked configured before it is set.
    pub describe: Option<fluree_doc_image::describe::Options>,
    /// The mode this run reads in ([`Self::resolve_mode`]).
    pub mode: crate::mode::Mode,
    /// What the config file says, loaded once per invocation rather than per
    /// document — a batch of a thousand files must not read it a thousand
    /// times.
    pub config: crate::config::Config,
    /// The file `config` was read from, when [`Self::configured`] found one.
    pub config_path: Option<PathBuf>,
    /// What [`COLUMNS_ENV`](crate::escalate::jobs::COLUMNS_ENV) decides about
    /// column doubt for this run, over `config`: `Some(false)` for `0`,
    /// `Some(true)` for any other value, `None` unset. Read once with the
    /// rest of the environment, so every command resolves column doubt from
    /// the same two inputs ([`crate::escalate::jobs::escalates_columns`]).
    pub columns: Option<bool>,
    pub verbose: bool,
    /// `FDOC_TABLE_CONF`: print each table's confidence signals.
    pub table_conf_debug: bool,
}

impl TierConfig {
    pub fn from_env() -> Self {
        Self {
            tier_results: std::env::var_os("FDOC_TIER_RESULTS").map(PathBuf::from),
            structure_results: std::env::var_os("FDOC_STRUCTURE_RESULTS").map(PathBuf::from),
            ocr_words: std::env::var_os("FDOC_OCR_WORDS").map(PathBuf::from),
            ocr: None,
            emit_anchors: std::env::var_os("FDOC_VLM_ANCHORS").is_some(),
            escalate: false,
            describe: None,
            mode: crate::mode::Mode::Deterministic,
            config: crate::config::Config::default(),
            config_path: None,
            columns: crate::escalate::jobs::columns_override(
                std::env::var_os(crate::escalate::jobs::COLUMNS_ENV).as_deref(),
            ),
            verbose: false,
            table_conf_debug: std::env::var_os("FDOC_TABLE_CONF").is_some(),
        }
    }

    /// Environment config with per-flag overrides on top.
    pub fn from_env_with(
        tier_results: Option<&Path>,
        structure_results: Option<&Path>,
        ocr_words: Option<&Path>,
        emit_anchors: bool,
    ) -> Self {
        Self::from_env().with_flags(tier_results, structure_results, ocr_words, emit_anchors)
    }

    /// `self` with the flags of [`Self::from_env_with`] on top. What no flag
    /// overrides is kept, column doubt among it: `convert` takes it from the
    /// environment as `triage` and `render-routed` do.
    fn with_flags(
        self,
        tier_results: Option<&Path>,
        structure_results: Option<&Path>,
        ocr_words: Option<&Path>,
        emit_anchors: bool,
    ) -> Self {
        Self {
            tier_results: tier_results.map(Path::to_path_buf).or(self.tier_results),
            structure_results: structure_results
                .map(Path::to_path_buf)
                .or(self.structure_results),
            ocr_words: ocr_words.map(Path::to_path_buf).or(self.ocr_words),
            emit_anchors: emit_anchors || self.emit_anchors,
            ..self
        }
    }

    /// Decide the run's mode ([`crate::mode::resolve`]) from its flags, the
    /// environment and the config, once per invocation, and set what follows
    /// from it: whether a model is called, and which readings from files are
    /// used. Says its notes once, and with `verbose` the mode; an unmet need
    /// is the error returned.
    pub fn resolve_mode(
        &mut self,
        flags: &ModeFlags<'_>,
        verbose: bool,
        quiet: bool,
    ) -> Result<crate::mode::Resolved, String> {
        use crate::mode::{Given, Inputs, Mode};
        // A config that does not load stops the run, as a mode whose needs
        // are not met does: read without it, a run would quietly drop the
        // mode and the readers it names.
        let l = crate::config::load()?;
        self.config_path = l.exists.then_some(l.path);
        self.config = l.config;
        let given = |flag: bool, env: bool| match (flag, env) {
            (true, _) => Given::Flag,
            (false, true) => Given::Env,
            _ => Given::No,
        };
        let set = |var: &str| std::env::var_os(var).is_some_and(|v| !v.is_empty());
        let inputs = Inputs {
            flag: flags.mode,
            env: std::env::var("FDOC_MODE").ok(),
            config: self.config.mode,
            escalate: flags.escalate,
            no_escalate: flags.no_escalate,
            ocr: given(flags.ocr, set("FDOC_OCR")),
            ocr_words: given(flags.ocr_words, self.ocr_words.is_some()),
            tier_results: given(flags.tier_results, self.tier_results.is_some()),
            emit_anchors: given(flags.emit_anchors, self.emit_anchors),
            assets: flags.plans_only
                || crate::commands::ocr::models_dir(flags.models, &self.config.ocr).is_some(),
            provider: flags.plans_only || self.config.reader_is_configured(),
            legacy_ocr: self.config.ocr.engine.is_some(),
            // From the config itself, not `provider` above: a command that
            // only plans stands that in, and has no reader to have lost.
            legacy_vlm: self.config.escalation.enabled && self.config.reader_is_configured(),
            recordings_only: flags.recordings_only,
        };
        let r = crate::mode::resolve(&inputs)?;
        // Readings from files a variable named, under a flag's lower mode,
        // are not used: [`crate::mode::resolve`] has said so.
        if r.mode < Mode::Vlm {
            if !flags.tier_results {
                self.tier_results = None;
            }
            if !flags.emit_anchors {
                self.emit_anchors = false;
            }
        }
        if r.mode < Mode::Ocr && !flags.ocr_words {
            self.ocr_words = None;
        }
        self.mode = r.mode;
        self.escalate = r.call_model;
        if !quiet {
            for note in &r.notes {
                say!("{note}");
            }
            // The layout detector's path is gone, and its variables with it:
            // said once, so a pipeline that still sets them learns they do
            // nothing.
            for var in ["FDOC_TITLE_BOXES", "FDOC_INSERT_TABLES"] {
                if set(var) {
                    say!("note: {var} is no longer read: the layout detector's path was removed");
                }
            }
            if r.mode == Mode::Vlm && self.tier_results.is_some() && inputs.provider {
                say!("note: --tier-results supplies the readings; not calling the model");
            }
        }
        if verbose {
            say!("mode: {} (from {})", r.mode, r.source);
        }
        Ok(r)
    }

    pub fn options_for(&self) -> fluree_doc_pdf::document::AnalyzeOptions {
        fluree_doc_pdf::document::AnalyzeOptions {
            // Anchors whenever this run splices readings, from sidecars or
            // from a reader it calls itself: a region or table reading lands
            // only at its anchor, and one with nowhere
            // to land was paid for and dropped. The splice removes every
            // anchor no reading answers, so none reaches the output unless
            // `--emit-anchors` asked for them.
            emit_anchors: self.emit_anchors || self.tier_results.is_some() || self.escalate,
            table_conf_debug: self.table_conf_debug,
        }
    }
}

/// The flags a command was given that bear on its mode
/// ([`TierConfig::resolve_mode`]); readings from files given by their
/// variables are read from the environment.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ModeFlags<'a> {
    pub mode: Option<crate::mode::Mode>,
    pub escalate: bool,
    pub no_escalate: bool,
    /// `--ocr` was given.
    pub ocr: bool,
    pub models: Option<&'a Path>,
    /// `--ocr-words` was given.
    pub ocr_words: bool,
    /// `--tier-results` was given.
    pub tier_results: bool,
    /// `--emit-anchors` was given.
    pub emit_anchors: bool,
    /// Every input is an audio or video recording ([`recordings_only`]).
    pub recordings_only: bool,
    /// The command plans or renders crops for a reader, reading none itself
    /// (`triage`, `dev render-routed`): the mode is decided as `convert`
    /// decides it, but what reading needs is not asked of it.
    pub plans_only: bool,
}

/// Build core options from the CLI's environment variables.
pub(crate) fn opts_for() -> fluree_doc_pdf::document::AnalyzeOptions {
    TierConfig::from_env().options_for()
}

/// The OCR word readings `dir` holds for one document: for each page, the
/// whole-page reading `{stem}_p{N}_full.json` and one `{stem}_p{N}_r{i}.json`
/// per region the router routes, in page and crop order.
///
/// The names are asked for, not searched: a batch shares one directory, and
/// listing it once per document would cost every document the whole batch.
/// Region readings are asked for only up to the page's routed regions; a
/// whole-page reading is asked for on every page, so one the router would
/// not send a reader is still found and refused aloud.
///
/// Unlike the model-tier sidecars, a file that does not parse is reported
/// (unless `--quiet`): a word reading is produced by the embedder's own
/// pipeline, and one it cannot read is a defect in it, not a partial batch.
/// Scores out of range are not: [`warn_scores_out_of_range`] says so of the
/// readings the caller takes, once it has chosen them.
pub(crate) fn ocr_readings(
    dir: &Path,
    stem: &str,
    doc: &fluree_doc_pdf::Document,
    quiet: bool,
) -> Vec<(
    usize,
    fluree_doc_pdf::ocr::Crop,
    fluree_doc_pdf::ocr::WordReading,
)> {
    use fluree_doc_pdf::ocr::{Crop, WordReading};
    let mut out = Vec::new();
    // Numbered as the analysis's anchors and crops are.
    for p in &fluree_doc_pdf::document::routing_pages(doc) {
        // The regions no model is sent too: an engine reads them all.
        let regions = fluree_doc_pdf::route::ocr_regions(p).len();
        let crops = std::iter::once(Crop::Page).chain((0..regions).map(Crop::Region));
        for crop in crops {
            let name = format!("{stem}_p{}_{}.json", p.index, crop.tag());
            let path = dir.join(&name);
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    if !quiet {
                        say!("warning: --ocr-words: {name}: {e}");
                    }
                    continue;
                }
            };
            match WordReading::from_json(&text) {
                Ok(r) => out.push((p.index, crop, r)),
                Err(e) => {
                    if !quiet {
                        say!("warning: --ocr-words: {name}: {e}");
                    }
                }
            }
        }
    }
    out
}

/// Say (unless `--quiet`) that `name` reports no confidence, `n` of its
/// `words` scores being outside 0-1
/// ([`WordReading::scores_out_of_range`](fluree_doc_pdf::ocr::WordReading::scores_out_of_range)).
/// The sidecar's `conf` is 0-1: a reading scored 0-100, as Tesseract
/// scores, would otherwise lose its confidence without a word of why, and
/// with it the noise rule's judgement by confidence of a reading of a
/// region or of a picture
/// ([`MIN_PICTURE_CONFIDENCE`](fluree_doc_pdf::ocr::MIN_PICTURE_CONFIDENCE)):
/// only its boxes are judged, as those of a reading scored not at all are.
/// A reading of a whole page, or of an image read as a file, is not judged
/// noise at all.
pub(crate) fn warn_scores_out_of_range(name: &str, n: usize, words: usize, quiet: bool) {
    if n > 0 && !quiet {
        say!(
            "warning: --ocr-words: {name}: {n} of {words} word score(s) outside 0-1, so no confidence is reported for it, nor, for a region or a picture, is it judged noise by its confidence (`conf` is 0-1)"
        );
    }
}

/// Splice model-tier readings (VLM crops, and optionally table-structure
/// readings for the three-way veto) into the element stream. The readings
/// of the region crops named in `screens` ([`pasted_regions`]) are a
/// screen's, their headings read as paragraphs ([`screen_blocks`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_tiers(
    tier_results: Option<&Path>,
    structure_results: Option<&Path>,
    emit_anchors: bool,
    stem: &str,
    elements: &mut Vec<fluree_doc_pdf::document::Element>,
    pages: &[Vec<String>],
    furniture: &[(String, bool)],
    screens: &std::collections::HashSet<String>,
) {
    let Some(dir) = tier_results else {
        return;
    };
    let vlm = fluree_doc_pdf::arbiter::FixtureBackend::new(dir.to_path_buf());
    let structure = structure_backend(structure_results);
    splice(
        emit_anchors,
        elements,
        stem,
        &vlm,
        structure.as_ref().map(|s| s as _),
        pages,
        furniture,
        screens,
    );
}

/// The structure readings in `structure_results`, for the three-way veto.
/// One per run of a document, so the crops chosen and the splice read each
/// file once between them.
pub(crate) fn structure_backend(
    structure_results: Option<&Path>,
) -> Option<fluree_doc_pdf::arbiter::FixtureBackend> {
    structure_results.map(|d| fluree_doc_pdf::arbiter::FixtureBackend::new(d.to_path_buf()))
}

/// Splice readings into the element stream, from sidecars or from a reader
/// called in this run.
///
/// `structure` is read for the three-way veto whichever produced
/// `readings`: a table reading is as likely to be wrong from a model called
/// here as from a sidecar, and the structure reading is what overrules it.
///
/// An anchor no reading answers drops, unless the anchors were asked for
/// (`--emit-anchors`): then it stays where it is for a later tier to fill,
/// and only what was read in this run lands. The readings of the region
/// crops named in `screens` ([`pasted_regions`]) are a screen's, their
/// headings read as paragraphs ([`screen_blocks`]).
#[allow(clippy::too_many_arguments)]
pub(crate) fn splice(
    emit_anchors: bool,
    elements: &mut Vec<fluree_doc_pdf::document::Element>,
    stem: &str,
    readings: &dyn fluree_doc_pdf::arbiter::TierBackend,
    structure: Option<&dyn fluree_doc_pdf::arbiter::TierBackend>,
    pages: &[Vec<String>],
    furniture: &[(String, bool)],
    screens: &std::collections::HashSet<String>,
) {
    let readings = Screens {
        inner: readings,
        crops: screens,
    };
    if emit_anchors {
        fluree_doc_pdf::arbiter::splice_leaving_unanswered(
            elements, stem, &readings, structure, pages,
        );
    } else {
        fluree_doc_pdf::arbiter::splice_with_page(elements, stem, &readings, structure, pages);
    }
    // The same furniture the deterministic pass already stripped, so a page
    // reads the same whether or not it escalated.
    fluree_doc_pdf::arbiter::scrub_furniture(elements, furniture);
}

/// A model's reading of a screen pasted into a document (a picture a DOCX,
/// an XLSX or an e-mail places, or a region of a PDF's page of text), with
/// its headings read as paragraphs: they
/// are the screen's, not the document's, and as headings they would put the
/// document's own text under them. A title block is read as text, and a
/// line marked up as a Markdown heading loses its marks; a table is left as
/// it is.
pub(crate) fn screen_blocks(
    blocks: Vec<fluree_doc_pdf::arbiter::Block>,
) -> Vec<fluree_doc_pdf::arbiter::Block> {
    blocks
        .into_iter()
        .map(|mut b| {
            if matches!(b.label.as_str(), "title" | "doc_title" | "paragraph_title") {
                b.label = "text".into();
            }
            if !b.content.trim_start().starts_with("<table") {
                b.content = b
                    .content
                    .lines()
                    .map(|line| {
                        let t = line.trim_start();
                        let marks = t.len() - t.trim_start_matches('#').len();
                        let rest = &t[marks..];
                        if (1..=6).contains(&marks) && rest.starts_with([' ', '\t']) {
                            rest.trim_start()
                        } else {
                            line
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            b
        })
        .collect()
}

/// The crops a screen pasted into a page fills, whose readings are read as
/// a screen's: the region crops (`p<N>_r<i>`) of the anchors in `elements`
/// a pasted region fills ([`fluree_doc_pdf::route::pasted`]), the rule
/// OCR's reading of it follows ([`fluree_doc_pdf::ocr::mark_provenance`]).
/// A region that, with the images it abuts, covers half its page or more is
/// the page's content, a scan under a stamped line the text layer carries,
/// whole or stored in strips, and keeps its headings.
///
/// A page read whole (`p<N>_full`) keeps its headings, even one near blank
/// but for such a screen, where OCR demotes those whose words land in the
/// screen: a model's reading has no positions to tell the screen's title
/// from the page's own, a cover's drawn in outlines or a caption that
/// repeats the screen's name.
pub(crate) fn pasted_regions(
    elements: &[fluree_doc_pdf::document::Element],
    pages: &[fluree_doc_pdf::Page],
) -> std::collections::HashSet<String> {
    // The anchors by page, each judged with its page's other anchors
    // ([`fluree_doc_pdf::route::pasted_set`]): the page's pictures are
    // measured once.
    let mut by_page: Vec<(
        &fluree_doc_pdf::Page,
        Vec<String>,
        Vec<fluree_doc_pdf::BBox>,
    )> = Vec::new();
    for e in elements {
        let Some(crop) = (e.text.strip_prefix("[[VLM:")).and_then(|t| t.strip_suffix("]]")) else {
            continue;
        };
        let (Some(b), Some(page)) = (e.bbox, pages.iter().find(|p| p.index == e.page)) else {
            continue;
        };
        let at = match by_page.iter().position(|(p, ..)| p.index == page.index) {
            Some(at) => at,
            None => {
                by_page.push((page, Vec::new(), Vec::new()));
                by_page.len() - 1
            }
        };
        // An element's box is in the display frame, the page's images in
        // its reading frame.
        by_page[at].1.push(crop.replace(':', "_"));
        by_page[at].2.push(page.from_display(b));
    }
    by_page
        .into_iter()
        .flat_map(|(page, crops, boxes)| {
            let pasted = fluree_doc_pdf::route::pasted_set(page, &boxes);
            crops
                .into_iter()
                .zip(pasted)
                .filter_map(|(c, p)| p.then_some(c))
        })
        .collect()
}

/// Model readings whose crops named in `crops` are read as a screen's
/// ([`screen_blocks`]).
struct Screens<'a> {
    inner: &'a dyn fluree_doc_pdf::arbiter::TierBackend,
    crops: &'a std::collections::HashSet<String>,
}

impl fluree_doc_pdf::arbiter::TierBackend for Screens<'_> {
    fn read(&self, stem: &str, crop: &str) -> Option<Vec<fluree_doc_pdf::arbiter::Block>> {
        let blocks = self.inner.read(stem, crop)?;
        Some(if self.crops.contains(crop) {
            screen_blocks(blocks)
        } else {
            blocks
        })
    }
}

/// `pixels` laid over white where they are transparent, in place: every
/// pixel opaque after, its layout kept. Nothing to do for one without
/// transparency.
pub(crate) fn over_white(pixels: &mut fluree_doc_vision::Pixels) {
    if pixels.layout != fluree_doc_vision::Layout::Rgba8 {
        return;
    }
    for p in pixels.data.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        for c in &mut p[..3] {
            *c = ((u16::from(*c) * a + 255 * (255 - a)) / 255) as u8;
        }
        p[3] = 255;
    }
}

/// Write an image as an 8-bit PNG in the layout it was decoded in, over
/// white where it is transparent (as the renderer draws a page). A
/// transparent screenshot is black ink on nothing: flattened by a reader
/// that drops the alpha channel, it would be black on black.
pub(crate) fn write_png(
    to: impl std::io::Write,
    pixels: &mut fluree_doc_vision::Pixels,
) -> Result<(), String> {
    over_white(pixels);
    let color = match pixels.layout {
        fluree_doc_vision::Layout::Luma8 => png::ColorType::Grayscale,
        fluree_doc_vision::Layout::Rgb8 => png::ColorType::Rgb,
        fluree_doc_vision::Layout::Rgba8 => png::ColorType::Rgba,
    };
    let mut enc = png::Encoder::new(to, pixels.width, pixels.height);
    enc.set_color(color);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(&pixels.data))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluree_doc_model::element::Element;

    #[test]
    fn a_message_lists_the_first_of_many_items_and_counts_the_rest() {
        let item = |s: &str| s.to_string();
        assert_eq!(listed(&[item("a"), item("b")], ", "), "a, b");
        let many: Vec<String> = (0..50_000).map(|i| format!("file{i}")).collect();
        let said = listed(&many, "; ");
        assert!(said.starts_with("file0; file1; "), "{said}");
        assert!(said.ends_with("file19; and 49980 more"), "{said}");
        let long = listed(&["é".repeat(100_000)], ", ");
        assert_eq!(long.chars().count(), 121);
        assert_eq!(
            counted(&[item("a"), item("b"), item("a"), item("a")]),
            ["a (3 times)", "b"]
        );
    }

    /// `convert`'s flags override the environment they name and keep the
    /// rest of it: `FDOC_ESCALATE_COLUMNS` decides column doubt for
    /// `convert` as for the commands that take no flag.
    #[test]
    fn the_flags_keep_what_the_environment_says_about_column_doubt() {
        for columns in [None, Some(false), Some(true)] {
            let env = TierConfig {
                tier_results: Some(PathBuf::from("env-readings")),
                columns,
                ..Default::default()
            };
            let cfg = env.with_flags(Some(Path::new("flag-readings")), None, None, true);
            assert_eq!(cfg.columns, columns);
            assert_eq!(cfg.tier_results, Some(PathBuf::from("flag-readings")));
            assert!(cfg.emit_anchors);
        }
    }

    #[test]
    fn a_screens_headings_are_read_as_paragraphs() {
        let block = |label: &str, content: &str| fluree_doc_pdf::arbiter::Block {
            label: label.into(),
            content: content.into(),
        };
        let got = screen_blocks(vec![
            block("doc_title", "SCREENSHOT"),
            block("text", "## Balance 9,876.54\n#7781 opened\n####### not one"),
            block("table", "<table><tr><td># kept</td></tr></table>"),
        ]);
        let got: Vec<(&str, &str)> = got
            .iter()
            .map(|b| (b.label.as_str(), b.content.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("text", "SCREENSHOT"),
                ("text", "Balance 9,876.54\n#7781 opened\n####### not one"),
                ("table", "<table><tr><td># kept</td></tr></table>"),
            ]
        );
    }

    #[test]
    fn a_reading_of_a_pasted_region_is_spliced_as_a_screens() {
        // The configured model's readings and those supplied go through
        // the same splice: a region crop named a screen loses its heading,
        // another keeps it.
        struct Titled;
        impl fluree_doc_pdf::arbiter::TierBackend for Titled {
            fn read(&self, _: &str, crop: &str) -> Option<Vec<fluree_doc_pdf::arbiter::Block>> {
                // Region crops only: a whole page's reading would replace it.
                crop.contains("_r").then(|| {
                    vec![fluree_doc_pdf::arbiter::Block {
                        label: "doc_title".into(),
                        content: format!("Balance of {crop}"),
                    }]
                })
            }
        }
        let anchor = |region: &str| {
            Element::new(
                "doco:Paragraph",
                format!("[[VLM:p0:{region}]]"),
                "rust",
                "region-anchor",
            )
        };
        let mut elements = vec![anchor("r0"), anchor("r1")];
        let screens = std::collections::HashSet::from(["p0_r0".to_string()]);
        splice(
            false,
            &mut elements,
            "doc",
            &Titled,
            None,
            &[],
            &[],
            &screens,
        );
        // A reading is Markdown: the heading kept is a section title.
        let read: Vec<(&str, &str)> = elements
            .iter()
            .map(|e| (e.kind.as_str(), e.text.as_str()))
            .collect();
        assert_eq!(
            read,
            [
                ("doco:Paragraph", "Balance of p0_r0"),
                ("doco:SectionTitle", "Balance of p0_r1")
            ]
        );
    }

    /// An XPS package of `pages` (each a `FixedPage`), holding `parts`.
    fn xps_package(pages: &[String], parts: &[(String, Vec<u8>)]) -> Vec<u8> {
        use std::io::Write;
        let contents: String = (0..pages.len())
            .map(|n| format!("<PageContent Source=\"/p{n}.fpage\"/>"))
            .collect();
        let mut all: Vec<(String, Vec<u8>)> = vec![
            (
                "_rels/.rels".into(),
                b"<Relationships><Relationship Id=\"R0\" Type=\"http://schemas.microsoft.com/xps/2005/06/fixedrepresentation\" Target=\"/s.fdseq\"/></Relationships>".to_vec(),
            ),
            (
                "s.fdseq".into(),
                b"<FixedDocumentSequence><DocumentReference Source=\"/d.fdoc\"/></FixedDocumentSequence>".to_vec(),
            ),
            (
                "d.fdoc".into(),
                format!("<FixedDocument>{contents}</FixedDocument>").into_bytes(),
            ),
        ];
        for (n, page) in pages.iter().enumerate() {
            all.push((format!("p{n}.fpage"), page.clone().into_bytes()));
        }
        all.extend(parts.iter().cloned());
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        for (name, body) in &all {
            z.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap();
        buf.into_inner()
    }

    #[test]
    fn an_xps_documents_crops_and_figures_are_found_in_time_linear_in_its_pictures() {
        // Pages that are each a picture, with small ones on them: each
        // page's crop is its largest, and the small ones are figures, found
        // among the page's own pictures, not the document's.
        let path = |x: u32, y: u32, w: u32, h: u32| {
            format!(
                "<Path Data=\"M {x},{y} L {r},{y} L {r},{b} L {x},{b} Z\"><Path.Fill>\
                 <ImageBrush ImageSource=\"/i.png\" Viewbox=\"0,0,8,6\" ViewboxUnits=\"Absolute\" \
                 Viewport=\"{x},{y},{w},{h}\" ViewportUnits=\"Absolute\"/></Path.Fill></Path>",
                r = x + w,
                b = y + h
            )
        };
        let page = |small: usize| {
            let logos: String = (0..small as u32)
                .map(|k| path(10 + 20 * k, 10, 8, 8))
                .collect();
            format!(
                "<FixedPage Width=\"816\" Height=\"1056\">{}{logos}</FixedPage>",
                path(48, 48, 700, 900)
            )
        };
        let mut png = Vec::new();
        image::GrayImage::from_pixel(8, 6, image::Luma([255u8]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let parts = [("i.png".to_string(), png)];
        let small = xps_package(&[page(3), page(0)], &parts);
        let xps = fluree_doc_xps::parse(&small).unwrap();
        let plans = xps_crop_plans(&xps, None);
        let crops: Vec<(usize, f64)> = plans.iter().map(|p| (p.page, p.image.bbox.x0)).collect();
        // In PDF units: three quarters of the page's.
        assert_eq!(crops, [(0, 36.0), (1, 36.0)]);
        let figures: Vec<(usize, f64)> = xps_figure_pictures(&xps, &plans)
            .iter()
            .map(|im| (im.page, im.bbox.x0))
            .collect();
        assert_eq!(figures, [(0, 7.5), (0, 22.5), (0, 37.5)]);
        assert_eq!(xps_crop_plans(&xps, Some(&[1])).len(), 1);
        fluree_doc_model::scaling::assert_linear(
            "an XPS document's crops among many pages of pictures",
            50,
            |n| {
                let pages: Vec<String> = (0..n).map(|_| page(8)).collect();
                fluree_doc_xps::parse(&xps_package(&pages, &parts)).unwrap()
            },
            |xps| {
                let plans = xps_crop_plans(xps, None);
                assert_eq!(plans.len(), xps.doc.pages.len());
                assert_eq!(xps_figure_pictures(xps, &plans).len(), 8 * plans.len());
            },
        );
    }

    #[test]
    fn an_xps_documents_pictures_are_read_within_a_pixel_budget() {
        // Three pages, each only a picture of 10 × 10 pixels.
        let mut png = Vec::new();
        image::GrayImage::from_pixel(10, 10, image::Luma([255u8]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let page = |n: usize| {
            format!(
                "<FixedPage Width=\"816\" Height=\"1056\"><Path Data=\"M 0,0 L 816,0 816,1056 0,1056 Z\">\
                 <Path.Fill><ImageBrush ImageSource=\"/i{n}.png\" Viewport=\"0,0,816,1056\"/></Path.Fill></Path></FixedPage>"
            )
        };
        let parts: Vec<(String, Vec<u8>)> =
            (0..3).map(|n| (format!("i{n}.png"), png.clone())).collect();
        let data = xps_package(&(0..3).map(page).collect::<Vec<_>>(), &parts);
        let xps = fluree_doc_xps::parse(&data).unwrap();
        let plans = xps_crop_plans(&xps, None);
        assert_eq!(plans.len(), 3);
        // Room for two pictures' pixels in the document: the third is not
        // decoded.
        let mut read = Vec::new();
        let failed = xps_crops_within(&data, &plans, (100, 250), &mut |c| read.push(c.page));
        assert_eq!(read, [0, 1]);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(
            failed[0].starts_with("i2.png: not read, past"),
            "{failed:?}"
        );
        let mut read = Vec::new();
        let failed = xps_crops_within(&data, &plans, (100, 150), &mut |c| read.push(c.page));
        assert_eq!(read, [0]);
        assert!(
            failed[0].starts_with("i1.png and the crop after it: not read"),
            "{failed:?}"
        );
        // The page's bound is a page's: each page's picture fits it, and
        // all are read, however many pages there are.
        let mut read = Vec::new();
        let failed = xps_crops_within(&data, &plans, (100, 1_000), &mut |c| read.push(c.page));
        assert_eq!(read, [0, 1, 2]);
        assert!(failed.is_empty(), "{failed:?}");
        // A picture past its page's bound is not read; the next page's is.
        let mut read = Vec::new();
        let failed = xps_crops_within(&data, &plans, (99, 1_000), &mut |c| read.push(c.page));
        assert!(read.is_empty());
        assert_eq!(failed.len(), 3, "{failed:?}");
        assert!(failed[0].contains("a page's pictures"), "{failed:?}");
        // A page crop records the box its picture is drawn in.
        let b = plans[0].bbox(&data).unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (0.0, 0.0, 612.0, 792.0));
    }

    #[test]
    fn a_region_crops_the_part_of_the_picture_under_it() {
        use fluree_doc_pdf::geom::BBox;
        // 4 × 2 pixels drawn over 40 × 20 units, each pixel its own value.
        let rgba: Vec<u8> = (0u8..8).flat_map(|v| [v, v, v, 255]).collect();
        let pixels =
            fluree_doc_vision::Pixels::new(4, 2, fluree_doc_vision::Layout::Rgba8, rgba).unwrap();
        let drawn = BBox {
            x0: 100.0,
            y0: 50.0,
            x1: 140.0,
            y1: 70.0,
        };
        // The region runs past the picture's right edge: cut to it.
        let region = BBox {
            x0: 110.0,
            y0: 50.0,
            x1: 160.0,
            y1: 60.0,
        };
        let (crop, bbox) = crop_pixels(&pixels, &drawn, &region).unwrap();
        assert_eq!((crop.width, crop.height), (3, 1));
        assert_eq!(
            crop.data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[0])
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert_eq!(
            (bbox.x0, bbox.y0, bbox.x1, bbox.y1),
            (110.0, 50.0, 140.0, 60.0)
        );
        // A region beside the picture covers none of it.
        let beside = BBox {
            x0: 0.0,
            y0: 0.0,
            x1: 50.0,
            y1: 50.0,
        };
        assert!(crop_pixels(&pixels, &drawn, &beside).is_none());
    }
}
