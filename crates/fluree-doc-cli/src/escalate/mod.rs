//! Reading a document's escalated crops in the same command that converts it.
//!
//! The engine still does not decide to call a model: the crop list comes from
//! the document's own signals, exactly as it does for an external reader, and
//! the readings go back through the same arbitration. What this adds is the
//! step in the middle, so a user with a configured provider gets one command
//! instead of three.
//!
//! With nothing configured this module is never entered and the binary makes
//! no network connection at all.

pub(crate) mod describe;
pub(crate) mod gemini;
pub(crate) mod jobs;

use crate::commands::read_by::Provider;
use crate::config::Config;
use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_pdf::escalate::{self, Crop, CropHints, CropJobs, PageReasons, Readings};
use fluree_doc_pdf::Document;
use std::path::Path;

/// Read a bare image, or an image a document places in its flow: one crop,
/// which is the image itself, read as a whole page, its reading keyed
/// `crop` (`p0_full` for a bare image, `m<n>` for a placed one).
///
/// No rendering step — the bytes already are the page, sent as they are
/// where the model takes their format ([`Sent`]). No crop selection either:
/// an image has no regions to choose between, because there are no
/// glyphs to say where anything is. A GIF or a BMP made a PNG to be sent is
/// charged to `budget` while it is made ([`read_images`]).
pub(crate) fn read_image(
    file: &Path,
    crop: &str,
    bytes: &[u8],
    budget: &mut Budget,
    config: &Config,
    verbose: bool,
) -> Result<Readings, String> {
    let load = &mut |_| Ok(std::borrow::Cow::Borrowed(bytes));
    let mut read = read_images(file, &[crop], load, budget, config, verbose)?;
    match read.failures.pop() {
        Some((_, e)) => Err(e.into()),
        None => Ok(read.readings),
    }
}

/// How long a recording's reading may take, its answer read whole: ten
/// minutes. The model listens to the whole recording and writes its
/// transcript, tens of thousands of tokens for an hour of talk. A request
/// given up may be paid for all the same, so the bound is set well past
/// the slowest reading rather than near an image's, and one that reaches
/// it is not made again.
const MEDIA_TIMEOUT_SECS: u64 = 600;

/// The largest recording uploaded through the Files API.
pub(crate) use gemini::MAX_UPLOAD_BYTES;

/// The configured model, as `fluree-doc-media` asks one: the recording sent
/// inline as one part, the engine's prompt after it, the answer asked as
/// JSON that follows the engine's schema.
pub(crate) struct MediaReader {
    reader: gemini::Reader,
    model: String,
}

impl MediaReader {
    /// The configured reader, or why there is none, for a recording that may
    /// be sent to it.
    pub(crate) fn open(provider: &Provider<'_>) -> Result<MediaReader, String> {
        let config = provider.config();
        Ok(MediaReader {
            reader: open_reader(config)?,
            model: config.model().to_string(),
        })
    }

    /// What its requests were billed so far.
    pub(crate) fn usage(&self) -> gemini::Usage {
        self.reader.usage()
    }

    /// Read a recording through the Files API: upload `media`, wait until
    /// it is processed, send `request` referring to it, and delete it
    /// whatever came of the request. The answer, and why the file could
    /// not be deleted, if it could not (the provider deletes it after 48
    /// hours).
    pub(crate) fn answer_uploaded(
        &self,
        media: &[u8],
        request: &fluree_doc_media::Request,
    ) -> (Result<String, String>, Option<String>) {
        let (file, left) = match self.reader.upload(media, request.mime, "fdoc recording") {
            (Ok(f), left) => (f, left),
            (Err(e), left) => return (Err(format!("the upload failed: {e}")), left),
        };
        let answer = self
            .reader
            .generate(&gemini::Ask {
                media: &[],
                mime: request.mime,
                file_uri: Some(&file.uri),
                prompt: &request.prompt,
                schema: Some(&request.schema),
                max_output_tokens: request.max_output_tokens,
                timeout: std::time::Duration::from_secs(MEDIA_TIMEOUT_SECS),
                resolution: None,
                thinking: None,
                resend_late: false,
            })
            .and_then(|a| a.ok_or_else(|| "the model answered nothing".into()));
        (answer, self.reader.delete(&file).err().or(left))
    }
}

/// The configured Gemini reader, on the service the config names
/// ([`Config::gemini_auth`]), or why there is none.
pub(crate) fn open_reader(config: &Config) -> Result<gemini::Reader, String> {
    gemini::Reader::open(&config.gemini_auth()?, config.model())
}

impl fluree_doc_media::Model for MediaReader {
    fn name(&self) -> Option<&str> {
        Some(&self.model)
    }

    fn answer(&self, media: &[u8], request: &fluree_doc_media::Request) -> Result<String, String> {
        self.reader
            .generate(&gemini::Ask {
                media,
                mime: request.mime,
                file_uri: None,
                prompt: &request.prompt,
                schema: Some(&request.schema),
                max_output_tokens: request.max_output_tokens,
                timeout: std::time::Duration::from_secs(MEDIA_TIMEOUT_SECS),
                resolution: None,
                thinking: None,
                resend_late: false,
            })?
            .ok_or_else(|| "the model answered nothing".into())
    }
}

/// What [`read_images`] gives, by crop.
#[derive(Default)]
pub(crate) struct ImagesRead {
    /// The text read in each image that has any.
    pub(crate) readings: Readings,
    /// The images read that hold no text: a real answer, and a reading.
    pub(crate) empty: Vec<String>,
    /// The images that could not be read, each with why: one the document
    /// had no memory left to make its PNG for apart
    /// ([`NotPng::PastBudget`]), to be listed past the memory limit.
    pub(crate) failures: Vec<(String, NotPng)>,
}

/// Read the images a document places in its flow, each as [`read_image`]
/// reads one, with one reader for them all and up to
/// `escalation.concurrency` of them in flight, as a document's crops are
/// read: a message of many pictures pays for one sign-in, not one each, and
/// does not wait on each picture in turn. `images` are their crops; `load`
/// reads the bytes of the `i`-th, as it is about to be sent
/// ([`in_batches`]), so no more of them are held at once than one batch.
/// A GIF or a BMP, sent as a PNG, is charged to `budget`, what the
/// document has left, while the PNG is made ([`write_as_png`]); one it has
/// no room left for is not sent, and why is its answer
/// ([`NotPng::PastBudget`]): the budget can have filled up since the image
/// was counted. One reduced to the pixels of a render is said to be, with
/// `verbose`, as `fdoc render` says a page it drew smaller ([`Reduced`]).
///
/// Returns what came of each image: its reading, keyed by crop, that it
/// held no text, or why it could not be read (its bytes among them). Fails
/// as a whole only when the reader cannot be opened, before any image's
/// bytes are read.
pub(crate) fn read_images<'b>(
    file: &Path,
    images: &[&str],
    load: &mut dyn FnMut(usize) -> Result<std::borrow::Cow<'b, [u8]>, String>,
    budget: &mut Budget,
    config: &Config,
    verbose: bool,
) -> Result<ImagesRead, String> {
    let mut out = ImagesRead::default();
    if images.is_empty() {
        return Ok(out);
    }
    let reader = open_reader(config)?;
    if verbose {
        say!(
            "{}: reading {} image(s) as one page each with {}",
            file.display(),
            images.len(),
            config.model()
        );
    }
    // Prompted as the whole page it is, whatever its reading is keyed by:
    // an image is a whole page, so its reading has to carry structure and
    // not only text.
    let page = Crop {
        name: "p0_full".into(),
        page: 0,
        bbox: None,
        png: Vec::new(),
    };
    let prompt = escalate::prompt_for_crop(&page, &[]);
    let workers = config.escalation.concurrency.clamp(1, 32);
    let mut load = |i: usize| {
        let sent = load(i)
            .map_err(NotPng::Failed)
            .and_then(|b| Sent::of(b, budget))?;
        if let Some(r) = sent.reduced.filter(|_| verbose) {
            say!("{}: {}", file.display(), r.said(images[i]));
        }
        Ok(sent)
    };
    let read = in_batches(images.len(), workers, HELD_BYTES, &mut load, |batch| {
        read_each(batch, workers, |(_, image)| {
            reader.read_typed(&image.bytes, image.mime, &prompt)
        })
        .into_iter()
        .map(|got| got.map_err(NotPng::Failed))
        .collect()
    });
    for (crop, got) in images.iter().zip(read) {
        match got {
            Ok(Some(text)) => out.readings.insert(crop.to_string(), text),
            // An image with nothing printed on it is a real answer.
            Ok(None) => out.empty.push(crop.to_string()),
            Err(e) => out.failures.push((crop.to_string(), e)),
        }
    }
    if verbose {
        say!("{}: {}", file.display(), reader.usage());
    }
    Ok(out)
}

/// An image as the model is sent it.
struct Sent<'b> {
    bytes: std::borrow::Cow<'b, [u8]>,
    mime: &'static str,
    /// The size it was reduced from and to, if it was ([`write_as_png`]).
    reduced: Option<Reduced>,
}

impl<'b> Sent<'b> {
    /// `bytes` as they are, told by what they hold: encoding them again
    /// would spend a decode to lose what the model could have used. A GIF
    /// and a BMP, which the model does not take, go as a PNG, which loses
    /// nothing of either but, past the pixels of a render, its size
    /// ([`write_as_png`], what that holds charged to `budget` while it is
    /// made).
    fn of(bytes: std::borrow::Cow<'b, [u8]>, budget: &mut Budget) -> Result<Self, NotPng> {
        use fluree_doc_pdf::image::Format;
        let format = Format::sniff(&bytes)
            .ok_or_else(|| NotPng::Failed("not an image a model is sent".into()))?;
        if !goes_as_png(format) {
            let mime = format.mime();
            return Ok(Sent {
                bytes,
                mime,
                reduced: None,
            });
        }
        let mut png = Vec::new();
        let reduced = write_as_png(&bytes, &mut png, budget)?;
        Ok(Sent {
            bytes: png.into(),
            mime: Format::Png.mime(),
            reduced,
        })
    }
}

/// A GIF and a BMP, which the model does not take, go to it as a PNG.
fn goes_as_png(format: fluree_doc_pdf::image::Format) -> bool {
    use fluree_doc_pdf::image::Format;
    matches!(format, Format::Gif | Format::Bmp)
}

/// Why an image is not sent to a model as a PNG ([`write_as_png`]), or,
/// from [`read_images`], why a model did not read it.
#[derive(Debug)]
pub(crate) enum NotPng {
    /// Making the PNG would take more memory than the document has left.
    PastBudget(TooLarge),
    /// It does not decode, or states more pixels than may be decoded; or
    /// its bytes could not be loaded, or the model could not read it.
    Failed(String),
}

impl std::fmt::Display for NotPng {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotPng::PastBudget(e) => e.fmt(f),
            NotPng::Failed(e) => f.write_str(e),
        }
    }
}

impl From<NotPng> for String {
    fn from(e: NotPng) -> Self {
        match e {
            NotPng::PastBudget(e) => e.to_string(),
            NotPng::Failed(e) => e,
        }
    }
}

/// The bytes a model is sent for `bytes`, as [`Sent::of`] sends them:
/// their own length, or, for a GIF and a BMP, that of the PNG they go as
/// (reduced as it is sent, past the pixels of a render),
/// encoded into a count rather than kept ([`write_as_png`], charged to
/// `budget` while it is made). What a document sends is charged by it: a
/// GIF of a few kilobytes can go as a PNG of many megabytes.
pub(crate) fn sent_size(bytes: &[u8], budget: &mut Budget) -> Result<u64, NotPng> {
    use fluree_doc_pdf::image::Format;
    let format = Format::sniff(bytes)
        .ok_or_else(|| NotPng::Failed("not an image a model is sent".into()))?;
    if !goes_as_png(format) {
        return Ok(bytes.len() as u64);
    }
    let mut count = Counted(0);
    write_as_png(bytes, &mut count, budget)?;
    Ok(count.0)
}

/// `bytes`, a GIF or a BMP, written to `to` as a PNG.
///
/// Its stated size is read before anything is decoded. One of more pixels
/// than a page is rendered with for a model
/// ([`render_pixels`](fluree_doc_model::budget::Limits::render_pixels)) is
/// reduced to fit them, its sides in the same ratio
/// ([`fluree_doc_image::fitted_size`]), as a page that would render larger
/// is drawn at the scale that fits: a few kilobytes of GIF can state a
/// hundred million pixels, and a model is sent no more than a render. What
/// the decoder takes on at all is bounded by its own caps
/// ([`fluree_doc_image::may_decode`]): one past them is refused from its
/// header.
///
/// What decoding it, reducing it and making the PNG hold at their peak
/// ([`sent_peak`]) is then spent from `budget` before anything is decoded,
/// and given back once the PNG is made: an image the document has no memory
/// left for is refused ([`NotPng::PastBudget`]), the budget left as it was.
/// Returns the size it was reduced from and to, if it was.
fn write_as_png(
    bytes: &[u8],
    to: impl std::io::Write,
    budget: &mut Budget,
) -> Result<Option<Reduced>, NotPng> {
    let (w, h) = fluree_doc_image::upright_size(bytes).map_err(NotPng::Failed)?;
    fluree_doc_image::may_decode(bytes).map_err(NotPng::Failed)?;
    let most = fluree_doc_model::budget::limits().render_pixels;
    let fitted = fluree_doc_image::fitted_size(w, h, most);
    let held = sent_peak((w, h), fitted);
    budget
        .attempt(|b| b.spend_blocks(held))
        .map_err(|e| NotPng::PastBudget(e.within("sending it as a PNG:")))?;
    let made = fluree_doc_image::decode(bytes).and_then(|d| {
        let mut pixels = d.pixels;
        // Laid over white before it is reduced: averaged as it is stored,
        // what is transparent would bleed its hidden colour into the edge.
        crate::commands::common::over_white(&mut pixels);
        // What was charged was for the size the header states.
        let from = (pixels.width, pixels.height);
        if from != (w, h) {
            return Err(format!(
                "the image decodes to {} × {} pixels, not the {w} × {h} its header states",
                from.0, from.1
            ));
        }
        let (fw, fh) = fitted;
        let reduced = (from != fitted).then_some(Reduced { from, to: fitted });
        if reduced.is_some() {
            pixels = fluree_doc_image::reduced(&pixels, fw, fh)
                .ok_or("the decoded image does not hold its pixels")?;
        }
        crate::commands::common::write_png(to, &mut pixels).map(|()| reduced)
    });
    budget.free_blocks(held);
    made.map_err(NotPng::Failed)
}

/// A GIF or a BMP sent to a model smaller than it is ([`write_as_png`]):
/// the size it is, and the size it is sent at, both in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reduced {
    pub(crate) from: (u32, u32),
    pub(crate) to: (u32, u32),
}

impl Reduced {
    /// What is said of image `crop` sent smaller, in the words `fdoc
    /// render` says a page drawn smaller in: the scale it is sent at, its
    /// size, and the bound that held it.
    fn said(&self, crop: &str) -> String {
        // Of the two sides, the one reduced the more: a side held to one
        // pixel is reduced less than the other, or not at all.
        let ratio = |to: u32, from: u32| to as f32 / from.max(1) as f32;
        let scale = ratio(self.to.0, self.from.0).min(ratio(self.to.1, self.from.1));
        format!(
            "{crop} sent at {scale}x ({}x{} px), the most {} pixels allow (--max-render-pixels)",
            self.to.0,
            self.to.1,
            fluree_doc_model::budget::limits().render_pixels
        )
    }
}

/// What sending a GIF or a BMP of `size` pixels as a PNG of `fitted`
/// ([`write_as_png`]) holds at its peak, in bytes, at most, counted as the
/// allocator's blocks are: the more of its two costly steps, each over
/// once the next is under way.
///
/// - Decoding it ([`decode_peak`]): nine bytes a pixel of `size` at most.
/// - Making the PNG of `fitted` ([`png_peak`]).
///
/// Reducing it, where `fitted` is smaller, holds the decoded pixels, four
/// bytes each at most, and the reduced ones beside them (the box filter
/// holds nothing else): eight bytes a pixel of `size` at most, as `fitted`
/// is no larger, so never more than the decode before it. It is not
/// counted apart.
///
/// Unreduced, making the PNG is the most (24 bytes a pixel against nine).
/// Reduced to the default 64 million from the 128 million a decode may
/// hold, it still is: 1.5 GB against 1.2.
fn sent_peak(size: (u32, u32), fitted: (u32, u32)) -> usize {
    decode_peak(size.0, size.1).max(png_peak(fitted.0, fitted.1))
}

/// What decoding a GIF or a BMP of `w` × `h` pixels holds at its peak, in
/// bytes, at most: nine bytes a pixel, and 64 KiB for the GIF decoder's own
/// tables, whatever the image's size.
///
/// - A GIF whose frame is narrower than its screen or set off its left
///   edge (one of a single frame, `left` 1, will do) is read into a frame
///   of its own, RGBA, beside the screen's RGBA, and the frame's indices,
///   a byte a pixel, beside both (`image` 0.25): nine bytes a pixel. A
///   frame laid on the whole width of its screen is read into it: five.
/// - A 32-bit BMP whose alpha is unset: its RGBA, then the RGB it is
///   made, seven.
///
/// Measured, a frame set a pixel off the left of its screen: 9.0 bytes a
/// pixel at 4096 × 4096 and 8000 × 8000; 9.29 at 65,535 × 2, where the
/// tables, some 38 KB over the nine bytes a pixel at every size measured
/// (16 × 16 up), weigh the most.
fn decode_peak(w: u32, h: u32) -> usize {
    const DECODER_TABLES: u64 = 64 << 10;
    let held = u64::from(w)
        .saturating_mul(u64::from(h))
        .saturating_mul(9)
        .saturating_add(DECODER_TABLES);
    usize::try_from(held).unwrap_or(usize::MAX)
}

/// What decoding a GIF or a BMP of `w` × `h` pixels and encoding it as a
/// PNG ([`sent_peak`]) holds at its peak, in bytes, at most, counted
/// as the allocator's blocks are (a list's capacity, not its length):
/// 24 bytes a pixel, some 1.5 GB at the default 64 million pixels.
///
/// - The decoded pixels, four bytes each at most (RGBA). While it is
///   decoded, it holds more ([`decode_peak`]): what is past the four is
///   freed before the PNG is made.
/// - png 0.17, at its default (fast) compression, builds the whole
///   compressed stream in a list before it writes any of it: for rows of
///   `4w + 1` bytes, up to half again their bytes (literals of up to 12
///   bits), held in a list grown by doubling, so up to three times them.
/// - Where that stream came out larger than the rows stored as they are
///   (noise does), a second list of the rows stored, up to twice their
///   bytes, made while the first is still held. Written to a list (to be
///   sent), the PNG takes up to twice their bytes again, once the first is
///   dropped.
///
/// Measured at 8000 × 8000 pixels of noise: 1.09 GB at most of blocks for
/// an RGBA BMP or a GIF (17.1 bytes a pixel) counted, 1.29 GB (20.1)
/// kept to be sent; 0.93 GB (14.6) for an RGB BMP. Resident, 0.79 GB and
/// 0.65 GB: what a list has not yet written is not.
fn png_peak(w: u32, h: u32) -> usize {
    let pixels = u64::from(w).saturating_mul(u64::from(h));
    let rows = pixels.saturating_mul(4).saturating_add(u64::from(h));
    let held = pixels
        .saturating_mul(4)
        .saturating_add(rows.saturating_mul(5));
    usize::try_from(held).unwrap_or(usize::MAX)
}

/// A writer that keeps only the count of the bytes written to it: the PNG
/// is not kept whole a second time. What the encoder holds is not saved
/// by it: png builds the image's whole compressed stream in memory
/// before it writes any of it ([`png_peak`]).
struct Counted(u64);

impl std::io::Write for Counted {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl AsRef<[u8]> for Sent<'_> {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

/// The bytes of the images [`read_images`] holds to send at once, past the
/// first of a batch: 64 MiB, the most one image part is read to
/// (`MAX_MEDIA_BYTES`). With the image loaded last, a batch never holds more
/// than twice that, however many images a document sends (a GIF or a BMP
/// loaded as its PNG, more: what its pixels make, reduced to those of a
/// render, [`write_as_png`]): a DOCX of two
/// hundred parts of 64 MiB each, a few megabytes zipped, would otherwise be
/// held whole, some 12.8 GiB, until its last image was read.
const HELD_BYTES: usize = 64 << 20;

/// `read` applied to the `n` items `load` gives, in batches: each of at
/// most `workers` items, loaded one after the other until the batch holds
/// `held` bytes or more, read, and dropped before the next batch is loaded.
/// An item that cannot be loaded is answered with why. The answers in the
/// order of the items.
fn in_batches<B: AsRef<[u8]>, E>(
    n: usize,
    workers: usize,
    held: usize,
    load: &mut dyn FnMut(usize) -> Result<B, E>,
    mut read: impl FnMut(&[(usize, B)]) -> Vec<Answer<E>>,
) -> Vec<Answer<E>> {
    let mut answers: Vec<Option<Answer<E>>> = (0..n).map(|_| None).collect();
    let mut next = 0;
    while next < n {
        let mut batch: Vec<(usize, B)> = Vec::new();
        let mut bytes = 0usize;
        while next < n && batch.len() < workers.max(1) && (batch.is_empty() || bytes < held) {
            match load(next) {
                Ok(b) => {
                    bytes += b.as_ref().len();
                    batch.push((next, b));
                }
                Err(e) => answers[next] = Some(Err(e)),
            }
            next += 1;
        }
        for ((i, _), got) in batch.iter().zip(read(&batch)) {
            answers[*i] = Some(got);
        }
    }
    answers
        .into_iter()
        .map(|a| a.expect("each item is answered"))
        .collect()
}

/// What a reader answers for one image: its text, `None` for an image with
/// nothing printed on it, or why it could not be read.
pub(crate) type Answer<E = String> = Result<Option<String>, E>;

/// `read` applied to each of `items` by up to `workers` threads, the
/// results in the order of `items`. A panic in `read` is not caught: the
/// scope raises it again once the threads are joined, as it would be raised
/// on one thread.
pub(crate) fn read_each<T: Sync>(
    items: &[T],
    workers: usize,
    read: impl Fn(&T) -> Answer + Sync,
) -> Vec<Answer> {
    let workers = workers.clamp(1, items.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: std::sync::Mutex<Vec<Option<Answer>>> = std::sync::Mutex::new(vec![None; items.len()]);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                let got = read(item);
                out.lock().unwrap()[i] = Some(got);
            });
        }
    });
    // Past the scope, every worker returned, so every item has its answer.
    out.into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .into_iter()
        .map(|r| r.expect("each item is answered"))
        .collect()
}

/// The crops of `jobs` a run reads: those on the pages `keep` names, and of
/// those at most `escalation.max_crops`, the most valuable first
/// ([`fluree_doc_pdf::escalate::within_budget`]). Says on stderr how many
/// are about to be paid for, and how many the ceiling left out.
///
/// `reasons` are those the selection that chose `jobs` gave its whole
/// pages ([`fluree_doc_pdf::escalate::crops_at_anchors_explained`]), by
/// which the budget ranks them.
pub(crate) fn to_read(
    file: &Path,
    mut jobs: CropJobs,
    reasons: &PageReasons,
    config: &Config,
    keep: Option<&[usize]>,
) -> CropJobs {
    // `--pages` narrows what is *read*, not only what is printed. Paying for
    // a whole document to print one page of it is the kind of surprise a
    // metered API should never hand anyone.
    if let Some(keep) = keep {
        jobs.retain(|(page, _)| keep.contains(page));
    }
    if jobs.is_empty() {
        return jobs;
    }
    // Say what is about to be paid for, before the first call. A chart of
    // a thousand templated tables asked for a reading each and printed
    // nothing for six minutes.
    let planned = fluree_doc_pdf::escalate::crop_count(&jobs);
    say!(
        "note: {}: {planned} crop(s) to read with {}",
        file.display(),
        config.model()
    );
    let max = config.escalation.max_crops;
    if max > 0 && planned > max {
        let (kept, dropped) = fluree_doc_pdf::escalate::within_budget(jobs, reasons, max);
        say!(
            "note: {}: reading the {max} most valuable and leaving {dropped} to the deterministic pass — raise `escalation.max_crops` (0 for no limit) to read them all",
            file.display()
        );
        kept
    } else {
        jobs
    }
}

/// Read the crops a document asks for: `jobs`, from
/// [`fluree_doc_pdf::escalate::crops_at_anchors`] narrowed by [`to_read`],
/// with the `hints` they were chosen with. `doc` is the document as
/// analysed, whose pages give link anchors their text.
///
/// Returns an empty set — not an error — when the document asks for nothing,
/// which is the common case and must stay silent.
pub(crate) fn read_document(
    file: &Path,
    jobs: CropJobs,
    hints: &CropHints,
    doc: &Document,
    pdf: &hayro_syntax::Pdf,
    config: &Config,
    verbose: bool,
) -> Result<Readings, String> {
    if jobs.is_empty() {
        return Ok(Readings::default());
    }
    let crops = escalate::render_crops(pdf, &jobs);
    if crops.is_empty() {
        return Ok(Readings::default());
    }
    let reader = open_reader(config)?;

    // The addresses the file states, so the reader is told rather than left
    // to invent one.
    let links = fluree_doc_pdf::link::extract(pdf);

    if verbose {
        say!(
            "{}: escalating {} crop(s) to {}",
            file.display(),
            crops.len(),
            config.model()
        );
    }

    let workers = config.escalation.concurrency.clamp(1, 32).min(crops.len());
    let read = read_crops(
        &crops,
        workers,
        |crop| {
            let anchors = escalate::links_in(&links, crop, doc);
            escalate::prompt_for_crop_with(crop, hints, &anchors)
        },
        |crop, prompt| reader.read(&crop.png, prompt),
    );
    if verbose {
        say!("{}: {}", file.display(), reader.usage());
    }
    read
}

/// Read every crop with `read`, prompted by `prompt`, on `workers` threads,
/// and file each answer under its crop's name.
///
/// Apart from [`read_document`], which hands it the configured model, so
/// what is filed can be checked with a stand-in reader and no network.
fn read_crops(
    crops: &[Crop],
    workers: usize,
    prompt: impl Fn(&Crop) -> String + Sync,
    read: impl Fn(&Crop, &str) -> Result<Option<String>, String> + Sync,
) -> Result<Readings, String> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
    let failures: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(crop) = crops.get(i) else { break };
                match read(crop, &prompt(crop)) {
                    Ok(text) => out.lock().unwrap().push(answer(&crop.name, text)),
                    Err(e) => failures.lock().unwrap().push(format!("{}: {e}", crop.name)),
                }
            });
        }
    });

    let failures = failures.into_inner().map_err(|_| "worker panicked")?;
    if !failures.is_empty() {
        // A partial reading is worse than none: the crops that answered would
        // be spliced and the crops that failed would silently keep their
        // deterministic reading, with nothing in the output saying which was
        // which.
        return Err(format!(
            "{} of {} crop(s) could not be read — {}",
            failures.len(),
            crops.len(),
            failures.join("; ")
        ));
    }
    Ok(Readings::from_map(
        out.into_inner()
            .map_err(|_| "worker panicked")?
            .into_iter()
            .collect(),
    ))
}

/// The reading a crop is filed under: what the reader read, or an empty
/// reading where it found nothing printed.
///
/// A crop with nothing printed on it is a real answer, and the splice must
/// see it as one. Left out, the crop would look unread: with
/// `--emit-anchors` its anchor would stay in the output, and whoever fills
/// anchors downstream would pay for the same reading again. An empty
/// reading answers the anchor with no text, so it drops.
fn answer(crop: &str, text: Option<String>) -> (String, String) {
    (crop.to_string(), text.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gif_and_a_bmp_are_sent_as_a_png_and_the_others_as_they_are() {
        use image::ImageFormat::{Bmp, Gif, Jpeg, Png, WebP};
        let shown = image::RgbImage::from_fn(40, 20, |x, y| {
            image::Rgb(if x > y { [250; 3] } else { [20; 3] })
        });
        for format in [Bmp, Gif, Jpeg, Png, WebP] {
            let mut bytes = std::io::Cursor::new(Vec::new());
            shown.write_to(&mut bytes, format).unwrap();
            let bytes = bytes.into_inner();
            let sent = Sent::of(bytes.as_slice().into(), &mut Budget::default()).unwrap();
            if matches!(format, Bmp | Gif) {
                assert_eq!(sent.mime, "image/png", "{format:?}");
                let png = fluree_doc_image::decode(&sent.bytes).unwrap();
                assert_eq!(png.pixels.to_rgb(), *shown.as_raw(), "{format:?}");
            } else {
                assert_eq!(sent.mime, format.to_mime_type());
                assert_eq!(sent.bytes, bytes, "{format:?}");
            }
        }
        // A BMP whose pixels do not decode is said, not sent.
        let mut bmp = b"BM".to_vec();
        bmp.extend([0; 12]);
        bmp.extend([40, 0, 0, 0]);
        let budget = &mut Budget::default();
        assert!(Sent::of(bmp.into(), budget).is_err());
        assert!(Sent::of(b"a WMF drawing, say".as_slice().into(), budget).is_err());
    }

    /// A GIF of a `w` × `h` screen holding one black pixel: a few dozen
    /// bytes whatever size it states.
    fn gif_stating(w: u16, h: u16) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend(w.to_le_bytes());
        out.extend(h.to_le_bytes());
        out.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        out.extend([0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
        // Codes of two bits plus one: clear, black, end.
        out.extend([2, 2, 0x44, 0x01, 0, 0x3B]);
        out
    }

    #[test]
    fn a_gif_past_the_pixels_of_a_render_is_sent_reduced_to_them() {
        let mut limits = fluree_doc_model::budget::Limits::default();
        limits.render_pixels = 200;
        fluree_doc_model::budget::limited_to(limits, || {
            let budget = &mut Budget::default();
            // Within them, sent as it is.
            let sent = Sent::of(gif_stating(20, 10).into(), budget).unwrap();
            assert_eq!(sent.reduced, None);
            let png = fluree_doc_image::decode(&sent.bytes).unwrap();
            assert_eq!((png.pixels.width, png.pixels.height), (20, 10));
            // Past them, reduced, its sides in the same ratio: 400 × 100,
            // four to one, is sent at 28 × 7, 196 pixels.
            let gif = gif_stating(400, 100);
            let sent = Sent::of(gif.as_slice().into(), budget).unwrap();
            assert_eq!(sent.mime, "image/png");
            let png = fluree_doc_image::decode(&sent.bytes).unwrap();
            assert_eq!((png.pixels.width, png.pixels.height), (28, 7));
            let reduced = Reduced {
                from: (400, 100),
                to: (28, 7),
            };
            assert_eq!(sent.reduced, Some(reduced));
            // The bytes counted to what the document sends are the reduced
            // PNG's.
            assert_eq!(sent_size(&gif, budget).unwrap(), sent.bytes.len() as u64);
            // Said as `fdoc render` says a page it drew smaller.
            assert_eq!(
                reduced.said("p0_full"),
                "p0_full sent at 0.07x (28x7 px), the most 200 pixels allow \
                 (--max-render-pixels)"
            );
            // Nothing stays spent.
            assert_eq!(budget.memory_spent(), 0);
        });
    }

    #[test]
    fn a_gif_reduced_on_one_side_only_is_said_at_the_scale_of_the_other() {
        // One pixel wide, 65,535 high, sent at 1 × 200: its height is
        // what was reduced.
        let reduced = Reduced {
            from: (1, 65_535),
            to: (1, 200),
        };
        let said = reduced.said("p0_full");
        assert!(said.starts_with("p0_full sent at 0.00305"), "{said}");
        let reduced = Reduced {
            from: (65_535, 1),
            to: (200, 1),
        };
        assert!(reduced
            .said("p0_full")
            .starts_with("p0_full sent at 0.00305"));
    }

    #[test]
    fn decoding_a_gif_whose_frame_is_set_off_its_screen_is_charged_what_it_holds() {
        // The peaks counted by an allocator decoding a GIF of one frame set a
        // pixel off the left of its screen (`image` 0.25): its own RGBA
        // beside the screen's, and its indices. Each within what is charged.
        for ((w, h), measured) in [
            ((256, 256), 627_032),
            ((1_024, 1_024), 9_470_552),
            ((4_096, 4_096), 151_012_952),
            ((8_000, 8_000), 575_998_488),
            ((65_535, 1), 628_298),
            ((65_535, 2), 1_218_108),
            ((65_535, 16), 9_475_448),
        ] {
            // Reduced to a few pixels, so the decode is the most it holds.
            let fitted = fluree_doc_image::fitted_size(w, h, 1_000);
            assert!(decode_peak(w, h) >= measured, "{w} × {h}");
            assert!(sent_peak((w, h), fitted) >= measured, "{w} × {h}");
        }
    }

    #[test]
    fn a_transparent_gif_is_laid_over_white_before_it_is_reduced() {
        // A pixel left transparent and one white, reduced to one: white,
        // as the page they are laid on is, not the grey the transparent
        // pixel's hidden black would make of an average taken first.
        let shown = image::RgbaImage::from_raw(2, 1, vec![0, 0, 0, 0, 255, 255, 255, 255]).unwrap();
        let mut gif = std::io::Cursor::new(Vec::new());
        shown.write_to(&mut gif, image::ImageFormat::Gif).unwrap();
        let mut limits = fluree_doc_model::budget::Limits::default();
        limits.render_pixels = 1;
        fluree_doc_model::budget::limited_to(limits, || {
            let sent = Sent::of(gif.get_ref().as_slice().into(), &mut Budget::default()).unwrap();
            let png = fluree_doc_image::decode(&sent.bytes).unwrap();
            assert_eq!((png.pixels.width, png.pixels.height), (1, 1));
            assert_eq!(png.pixels.to_rgb(), vec![255, 255, 255]);
        });
    }

    #[test]
    fn a_gif_reduced_is_refused_past_the_memory_limit_when_its_decode_does_not_fit() {
        let mut limits = fluree_doc_model::budget::Limits::default();
        limits.render_pixels = 200;
        fluree_doc_model::budget::limited_to(limits, || {
            // Decoding 400 × 100 pixels, nine bytes each at most and the
            // decoder's tables, is the most it holds: more than the reduced
            // image's PNG.
            let held = sent_peak((400, 100), (28, 7));
            assert_eq!(held, 9 * 400 * 100 + (64 << 10));
            assert!(held > png_peak(28, 7));
            let gif = gif_stating(400, 100);
            let mut budget = Budget::new(held as u64 - 1, 1 << 20);
            for e in [
                sent_size(&gif, &mut budget).unwrap_err(),
                Sent::of(gif.as_slice().into(), &mut budget).err().unwrap(),
            ] {
                match e {
                    NotPng::PastBudget(e) => {
                        assert_eq!(e.limit(), fluree_doc_model::budget::Limit::Memory);
                        assert!(e.to_string().starts_with("sending it as a PNG:"), "{e}");
                    }
                    other => panic!("{other:?}"),
                }
            }
            assert_eq!(budget.memory_spent(), 0);
            // With room for it, sent.
            let mut budget = Budget::new(held as u64, 1 << 20);
            assert!(Sent::of(gif.into(), &mut budget).unwrap().reduced.is_some());
            assert_eq!(budget.memory_spent(), 0);
        });
    }

    #[test]
    fn a_small_gif_stating_more_pixels_than_may_be_decoded_is_refused_before_it_is() {
        // 132 million pixels, past the 128 million any decode may hold: a
        // few dozen bytes refused from its header, whatever the budget, and
        // nothing charged for it.
        let gif = gif_stating(12_000, 11_000);
        assert!(gif.len() < 64);
        assert_eq!(fluree_doc_image::upright_size(&gif), Ok((12_000, 11_000)));
        let budget = &mut Budget::new(1 << 20, 1 << 20);
        let e = String::from(sent_size(&gif, budget).unwrap_err());
        assert!(e.contains("that may be decoded"), "{e}");
        assert!(matches!(
            Sent::of(gif.into(), budget).err(),
            Some(NotPng::Failed(_))
        ));
        assert_eq!(budget.memory_spent(), 0);
        // A hundred million, within it and past the pixels of a render, is
        // charged what reducing it holds: past a budget with less, refused
        // before it is decoded.
        let gif = gif_stating(10_000, 10_000);
        let fitted = fluree_doc_image::fitted_size(10_000, 10_000, 64_000_000);
        assert_eq!(fitted, (8_000, 8_000));
        let held = sent_peak((10_000, 10_000), fitted);
        let mut budget = Budget::new(held as u64 - 1, 1 << 20);
        assert!(matches!(
            sent_size(&gif, &mut budget),
            Err(NotPng::PastBudget(_))
        ));
        assert_eq!(budget.memory_spent(), 0);
    }

    #[test]
    fn making_the_png_is_charged_to_the_budget_and_given_back() {
        // 400 × 300 pixels: what making the PNG may hold, 24 bytes a
        // pixel and five a row.
        let gif = gif_stating(400, 300);
        let held = png_peak(400, 300);
        assert_eq!(held, 24 * 400 * 300 + 5 * 300);
        // Not reduced, making the PNG is the most sending it holds.
        assert_eq!(sent_peak((400, 300), (400, 300)), held);
        // With room for it, it is spent while the PNG is made, then given
        // back: what was spent before is all that stays.
        let mut budget = Budget::new(10 << 20, 1 << 20);
        budget.spend_blocks(1000).unwrap();
        assert!(sent_size(&gif, &mut budget).is_ok());
        assert!(Sent::of(gif.as_slice().into(), &mut budget).is_ok());
        assert_eq!(budget.memory_spent(), 1000);
        // With a byte less left than it holds, it is refused before it is
        // decoded, past the memory limit, and the budget is as it was.
        let mut budget = Budget::new(1000 + held as u64 - 1, 1 << 20);
        budget.spend_blocks(1000).unwrap();
        match sent_size(&gif, &mut budget) {
            Err(NotPng::PastBudget(e)) => {
                assert_eq!(e.limit(), fluree_doc_model::budget::Limit::Memory);
                assert!(e.to_string().starts_with("sending it as a PNG:"), "{e}");
            }
            other => panic!("{other:?}"),
        }
        // Refused as it is sent, too, with the typed reason the image is
        // listed by: the budget can have filled up since it was counted.
        let e = Sent::of(gif.as_slice().into(), &mut budget).err().unwrap();
        assert!(matches!(e, NotPng::PastBudget(_)), "{e:?}");
        assert!(
            e.to_string().contains("of memory a document may take"),
            "{e}"
        );
        assert_eq!(budget.memory_spent(), 1000);
        // A PNG or a JPEG, sent as it is, is not decoded, and not charged.
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(400, 300)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert!(sent_size(png.get_ref(), &mut budget).is_ok());
    }

    #[test]
    fn images_sent_are_held_a_batch_at_a_time() {
        // Two hundred images of 64 units each, sent four at a time with 100
        // units held past the first: each is loaded only as its batch is
        // read, so what is held at once stays under twice the bound, not
        // the 12,800 units of the whole document. One that cannot be
        // loaded is answered with why, in its place.
        let loaded = std::cell::Cell::new(0usize);
        let mut load = |i: usize| -> Result<Vec<u8>, String> {
            if i == 7 {
                return Err("gone".into());
            }
            loaded.set(loaded.get() + 1);
            Ok(vec![0; 64])
        };
        let mut most = 0usize;
        let mut batches = 0usize;
        let answers = in_batches(200, 4, 100, &mut load, |batch| {
            batches += 1;
            let held: usize = batch.iter().map(|(_, b)| b.len()).sum();
            most = most.max(held);
            // Nothing past this batch has been loaded yet.
            let last = batch.last().map_or(0, |(i, _)| *i);
            assert!(loaded.get() <= last + 1);
            batch.iter().map(|(i, _)| Ok(Some(i.to_string()))).collect()
        });
        assert_eq!(answers.len(), 200);
        assert!(most <= 128, "{most}");
        assert!(batches >= 100, "{batches}");
        assert_eq!(answers[7], Err("gone".into()));
        assert_eq!(answers[8], Ok(Some("8".into())));
        assert_eq!(answers[199], Ok(Some("199".into())));
    }

    #[test]
    fn images_are_read_side_by_side_and_answered_in_order() {
        // Eight images, four workers, each read taking a while: more than
        // one is in flight at once, and each answer stays with its image.
        let images: Vec<usize> = (0..8).collect();
        let in_flight = std::sync::atomic::AtomicUsize::new(0);
        let most = std::sync::atomic::AtomicUsize::new(0);
        let got = read_each(&images, 4, |&i| {
            use std::sync::atomic::Ordering::SeqCst;
            let now = in_flight.fetch_add(1, SeqCst) + 1;
            most.fetch_max(now, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(30));
            in_flight.fetch_sub(1, SeqCst);
            match i {
                3 => Err("refused".into()),
                5 => Ok(None),
                _ => Ok(Some(format!("image {i}"))),
            }
        });
        assert!(most.into_inner() > 1);
        assert_eq!(got.len(), 8);
        assert_eq!(got[0], Ok(Some("image 0".into())));
        assert_eq!(got[3], Err("refused".into()));
        assert_eq!(got[5], Ok(None));
        assert_eq!(got[7], Ok(Some("image 7".into())));
    }

    fn crop(name: &str) -> Crop {
        Crop {
            name: name.into(),
            page: 0,
            bbox: None,
            png: Vec::new(),
        }
    }

    /// What `read_document` files for each crop its reader answers: the
    /// reading, or an empty one where the reader found nothing printed.
    #[test]
    fn a_crop_the_reader_found_nothing_on_is_answered() {
        let crops = [crop("p0_r0"), crop("p0_r1")];
        let readings = read_crops(
            &crops,
            2,
            |_| String::new(),
            |c, _| Ok((c.name == "p0_r1").then(|| "Revenue rose.".to_string())),
        )
        .expect("a stand-in reader does not fail");
        let filed = readings.to_map();
        assert_eq!(filed.get("p0_r0").map(String::as_str), Some(""));
        assert_eq!(
            filed.get("p0_r1").map(String::as_str),
            Some("Revenue rose.")
        );
    }

    /// One crop that fails fails the document, rather than leaving it
    /// partly read.
    #[test]
    fn a_crop_that_cannot_be_read_fails_the_document() {
        let crops = [crop("p0_r0"), crop("p0_r1")];
        let read = read_crops(
            &crops,
            1,
            |_| String::new(),
            |c, _| match c.name.as_str() {
                "p0_r1" => Err("quota".into()),
                _ => Ok(None),
            },
        );
        assert!(read.is_err_and(|e| e.contains("p0_r1: quota")));
    }
}
