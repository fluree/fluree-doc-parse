//! `fdoc convert` — the product command: PDFs in, Markdown/XHTML/JSON out.

use crate::cli::{ConvertArgs, Format, SplitHow, TranscriptFrom};
use crate::commands::common::{self, TierConfig};
use crate::commands::content::ESTIMATE_BASE;
use crate::commands::read_by::{Answer, Picture, ReadBy, Speech};
use fluree_doc_media::hear::PICTURE_NOT_READ;
use fluree_doc_pdf::document::Element;
use fluree_doc_pdf::{outline, ExtractOptions};
use fluree_doc_read::{ImagesRead, Kind, Route};
use fluree_doc_speech::clock;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The input being converted, beyond its bytes.
pub(super) struct Source<'a> {
    /// What sidecar files and messages name it by: the file's stem, or
    /// `stdin`.
    pub(super) stem: &'a str,
    /// What this input's outputs are named by in its run: its stem, unless
    /// another input shares that (see [`slots`]).
    slot: String,
    /// Whether `stem` is a file's own name rather than a stand-in.
    named: bool,
    /// What the output records as the input's name: `--source-name`, else
    /// the file's name. Standard input has none.
    name: Option<String>,
    /// The input's bytes as lowercase hex SHA-256.
    sha256: String,
    /// A file an e-mail carries, converted by `--parse-attachments`: the
    /// files it carries in turn are followed, or not, by that run, not
    /// saved by it.
    carried: bool,
    /// The file read, where it is one on disk: what is beside it is looked
    /// at (a recording's subtitle files).
    path: Option<&'a Path>,
}

impl<'a> Source<'a> {
    fn file(path: &'a Path, slot: &str, data: &[u8], args: &ConvertArgs) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        Source {
            stem: common::stem_of(path),
            slot: slot.to_string(),
            named: true,
            name: args.source_name.clone().or(name),
            sha256: fluree_doc_model::sha256_hex(data),
            carried: false,
            path: Some(path),
        }
    }

    fn stdin(data: &[u8], args: &ConvertArgs) -> Self {
        Source {
            stem: "stdin",
            slot: "stdin".to_string(),
            named: false,
            name: args.source_name.clone(),
            sha256: fluree_doc_model::sha256_hex(data),
            carried: false,
            path: None,
        }
    }
}

pub fn run(args: &ConvertArgs, verbose: bool, quiet: bool) -> i32 {
    let status = convert(args, verbose, quiet);
    // An engine opened on its first read that could not open ends the run
    // as one refused before it started did, whatever was converted.
    if matches!(status, 0 | READ_SHORT) && crate::commands::ocr::engine_failed() {
        2
    } else {
        status
    }
}

/// The exit status of a run whose documents were all converted, but one or
/// more of them read short: pages past a limit not read, or the notes
/// asked for (`--comments`) left out past its budget. What was read is
/// written; nothing in it says what is missing but its notes, and a script
/// checking for success would take it as whole. A failed input (`1`) or a
/// refused run (`2`) is said first.
pub(crate) const READ_SHORT: i32 = 3;

thread_local! {
    /// Whether a document converted on this thread was read short
    /// ([`READ_SHORT`]), set as it is said on stderr.
    static SHORT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The subtitle files beside the recordings converted on this thread
    /// that their speech was read from.
    static SUBTITLES: std::cell::RefCell<Vec<PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What converting a document came to, beside its output.
#[derive(Default)]
struct Seen {
    /// It, or one it carries, was read short.
    short: bool,
    /// The subtitle files beside it that were read with it.
    subtitles: Vec<PathBuf>,
}

/// Mark the document converted on this thread as read short.
fn mark_short() {
    SHORT.with(|s| s.set(true));
}

/// `convert` run on this thread, and what it came to for the document it
/// converted, with any it carries.
fn watching<R>(convert: impl FnOnce() -> R) -> (R, Seen) {
    SHORT.with(|s| s.set(false));
    SUBTITLES.with(|s| s.take());
    let r = convert();
    let seen = Seen {
        short: SHORT.with(|s| s.replace(false)),
        subtitles: SUBTITLES.with(|s| s.take()),
    };
    (r, seen)
}

/// `status`, the exit status of writing a converted document, or
/// [`READ_SHORT`] where that succeeded and the document was read short.
fn short_status(status: i32, short: bool) -> i32 {
    if status == 0 && short {
        READ_SHORT
    } else {
        status
    }
}

fn convert(args: &ConvertArgs, verbose: bool, quiet: bool) -> i32 {
    let pages = match args.pages.as_deref().map(parse_pages) {
        Some(Ok(set)) => Some(set),
        Some(Err(e)) => {
            say!("error: --pages: {e}");
            return 2;
        }
        None => None,
    };
    let mut cfg = TierConfig::from_env_with(
        args.tier_results.as_deref(),
        args.structure_results.as_deref(),
        args.ocr_words.as_deref(),
        args.emit_anchors,
    );
    // A run of recordings alone builds on no OCR (`common::recordings_only`).
    let recordings_only = common::recordings_only(&args.inputs);
    // Once per invocation, not once per document.
    let flags = common::ModeFlags {
        recordings_only,
        mode: args.mode,
        escalate: args.escalate,
        no_escalate: args.no_escalate,
        ocr: args.ocr.is_some(),
        models: args.models.as_deref(),
        ocr_words: args.ocr_words.is_some(),
        tier_results: args.tier_results.is_some(),
        emit_anchors: args.emit_anchors,
        plans_only: false,
    };
    let mode = match cfg.resolve_mode(&flags, verbose, quiet) {
        Ok(r) => r.mode,
        Err(e) => {
            say!("error: {e}");
            return 2;
        }
    };
    cfg.verbose = verbose;
    // Descriptions asked for and nobody to ask them of: refused, not passed
    // over, or a run would look described and hold none.
    if args.describe_images {
        if let Some(why) = crate::escalate::describe::check(&cfg.config) {
            say!("error: {why}");
            return 2;
        }
        cfg.describe = Some(fluree_doc_image::describe::Options {
            language: args.describe_language.clone(),
            ..Default::default()
        });
    }
    // A flag beats the environment: an engine asked for on the command line
    // (`--ocr`, or `--mode ocr` or `vlm` with `--models`) reads the pixels,
    // whatever `FDOC_OCR_WORDS` holds (`--ocr` with `--ocr-words` is refused
    // by the parser).
    let engine_flag = args.ocr.is_some()
        || (args.models.is_some() && args.mode.is_some_and(|m| m >= crate::mode::Mode::Ocr));
    if engine_flag && args.ocr_words.is_none() && cfg.ocr_words.take().is_some() && verbose {
        let flag = if args.ocr.is_some() {
            "--ocr"
        } else {
            "--models"
        };
        say!("note: {flag} given, FDOC_OCR_WORDS ignored");
    }
    // A word directory that is not there is a mistake in the command, not
    // a batch with nothing read yet.
    if let Some(dir) = cfg.ocr_words.as_deref().filter(|d| !d.is_dir()) {
        say!("error: --ocr-words: {} is not a directory", dir.display());
        return 2;
    }
    // Words already read win over reading them again with an engine the
    // config names, as `--tier-results` wins over a configured model.
    if cfg.ocr_words.is_none() {
        // A run of recordings alone needs no OCR, but the frames a split
        // keeps are pictures, read as any picture is: where the assets are
        // set up the engine is there for them, opened only if one is read.
        let assets =
            crate::commands::ocr::models_dir(args.models.as_deref(), &cfg.config.ocr).is_some();
        match crate::commands::ocr::engine_for_convert(
            mode >= crate::mode::Mode::Ocr && (!recordings_only || assets),
            args.ocr,
            args.models.as_deref(),
            args.ocr_max_megapixels,
            &cfg.config.ocr,
        ) {
            Ok(engine) => cfg.ocr = engine.map(common::OcrHandle),
            Err(e) => {
                say!("error: --ocr: {e}");
                return 2;
            }
        }
    }
    if args.models.is_some() && cfg.ocr.is_none() && !quiet {
        if cfg.ocr_words.is_some() {
            say!(
                "warning: --models names the OCR engine's assets, but words read from files (--ocr-words or FDOC_OCR_WORDS) supply the text: no engine runs"
            );
        } else {
            say!(
                "warning: --models names the OCR engine's assets, but the mode is {mode}: give --mode ocr to read with them"
            );
        }
    }
    let cfg = &cfg;
    let plan = match args.reading_plan.as_deref().map(reading_plan) {
        Some(Ok(plan)) => Some(plan),
        Some(Err(e)) => {
            say!("error: --reading-plan: {e}");
            return 2;
        }
        None => None,
    };
    let plan = plan.as_ref();

    // Expand directories; `-` means stdin and must be the sole input. The
    // plan is no record of the run when it sits in a directory scanned,
    // under its own name, a link's or a hard link's.
    let stdin_input = args.inputs.len() == 1 && args.inputs[0] == Path::new("-");
    let plan_file = args.reading_plan.as_deref().and_then(FileIdentity::of);
    let not_the_plan = |p: &PathBuf| plan_file.is_none() || FileIdentity::of(p) != plan_file;
    let mut paired = Vec::new();
    let files: Vec<PathBuf> = if stdin_input {
        Vec::new()
    } else {
        let mut v = Vec::new();
        for input in &args.inputs {
            if input.is_dir() {
                let listed = common::sources_in(input).and_then(|mut found| {
                    let records = common::records_in(input, plan.is_some())?;
                    found.extend(records.into_iter().filter(not_the_plan));
                    Ok(found)
                });
                let mut found = match listed {
                    Ok(found) => found,
                    Err(e) => {
                        say!("error: {e}");
                        return 1;
                    }
                };
                found.sort();
                if args.transcript != TranscriptFrom::Model {
                    found = without_paired_subtitles(found, &mut paired);
                }
                v.extend(found);
            } else {
                v.push(input.clone());
            }
        }
        v
    };

    if stdin_input {
        let mut data = Vec::new();
        if let Err(e) = std::io::stdin().lock().read_to_end(&mut data) {
            say!("error: reading stdin: {e}");
            return 1;
        }
        let src = Source::stdin(&data, args);
        // Named as nothing: read by what its content is, through the one
        // dispatch every input takes (`input_kind`), so a format told by
        // its content is read from stdin as from a file.
        let (converted, seen) = watching(|| {
            convert_source(
                Path::new("-"),
                data,
                &src,
                cfg,
                args,
                plan,
                pages.as_deref(),
                quiet,
            )
        });
        return match converted {
            Ok(out) => short_status(write_out(&out, args.output.as_deref()), seen.short),
            Err(e) => {
                say!("error: stdin: {e}");
                1
            }
        };
    }

    // Readings are looked up by stem: two inputs of one stem (`report.pdf`
    // and `report.png`) would each find the other's.
    if (cfg.ocr_words.is_some() || cfg.tier_results.is_some()) && !quiet {
        let mut seen: std::collections::HashMap<&str, &Path> = Default::default();
        for f in &files {
            let stem = common::stem_of(f);
            if let Some(other) = seen.insert(stem, f) {
                say!(
                    "warning: {} and {} share the name {stem}: readings looked up by it may be the other's",
                    other.display(),
                    f.display()
                );
            }
        }
    }

    // A directory's records wait for a plan that says which of their fields
    // are text: the ones left out are said, not passed over in silence.
    let records_unplanned: usize = match plan {
        Some(_) => 0,
        None => args
            .inputs
            .iter()
            .filter(|input| input.is_dir())
            .map(|dir| {
                // Read once already, above, where an error stopped the run.
                common::records_in(dir, true).map_or(0, |found| {
                    found
                        .iter()
                        .filter(|p| fluree_doc_read::Hint::named(p).names_a_record())
                        .count()
                })
            })
            .sum(),
    };
    if files.is_empty() {
        if records_unplanned > 0 {
            say!(
                "error: no input to convert: XML and JSON files are read with --reading-plan, \
                 which says which of their fields are text"
            );
        } else {
            say!("error: no input to convert");
        }
        return 2;
    }
    if records_unplanned > 0 && !quiet {
        say!(
            "note: {records_unplanned} XML or JSON file(s) not converted: they are read with \
             --reading-plan, which says which of their fields are text"
        );
    }
    if files.len() > 1 && args.out_dir.is_none() {
        say!("error: multiple inputs require --out-dir");
        return 2;
    }
    // Given to several inputs, a flag naming one document would name them
    // all alike: one set of node IRIs, so their graphs merge in a store,
    // and one tag, so a retraction removes them together.
    if let (true, Some(flag)) = (files.len() > 1, single_input_flag(args)) {
        say!(
            "error: {flag} names one input, and there are {}",
            files.len()
        );
        return 2;
    }

    // Single file: to stdout or -o.
    if files.len() == 1 && args.out_dir.is_none() {
        let f = &files[0];
        let t0 = std::time::Instant::now();
        let (r, seen) = watching(|| {
            convert_path(
                f,
                common::stem_of(f),
                cfg,
                args,
                plan,
                pages.as_deref(),
                quiet,
            )
        });
        if verbose {
            say!("{}: {:.1}ms", f.display(), t0.elapsed().as_secs_f64() * 1e3);
        }
        left_out(&paired, &seen.subtitles, quiet);
        return match r {
            Ok(out) => short_status(write_out(&out, args.output.as_deref()), seen.short),
            Err(e) => {
                say!("error: {}: {e}", f.display());
                1
            }
        };
    }

    // Batch: one output file per input, worker threads over a shared cursor.
    let out_dir = args.out_dir.as_deref().unwrap();
    if let Err(e) = std::fs::create_dir_all(out_dir) {
        say!("error: cannot create {}: {e}", out_dir.display());
        return 1;
    }
    let cores = std::thread::available_parallelism()
        .map(std::num::NonZero::get)
        .unwrap_or(1);
    // Each input, which its document holds whole beside its budget.
    let sizes: Vec<u64> = files
        .iter()
        .map(|f| std::fs::metadata(f).map_or(0, |m| m.len()))
        .collect();
    // As many as could ever run at once: no document is counted at less
    // than the least a document is, at the smallest input. Each is then
    // counted by its own content as its turn comes ([`job_need`]).
    let smallest = sizes.iter().copied().min().unwrap_or(0);
    let least = ESTIMATE_BASE.min(document_memory(smallest));
    // The OCR engine reads for every document, in memory of its own.
    let ocr = cfg.ocr.as_ref().map_or(0, |e| e.0.most_memory());
    // So does Whisper, for every recording.
    let whisper = super::hear::set_aside(cfg, args, &files);
    let beside = Beside {
        bytes: ocr.saturating_add(whisper),
        what: match (ocr, whisper) {
            (_, 0) => "OCR",
            (0, _) => "Whisper",
            _ => "OCR and Whisper",
        },
    };
    let free = free_memory();
    let (jobs, lowered) = batch_jobs(args.jobs, cores, free, least, beside);
    // Lowered to no fewer than the files there are, it changes nothing.
    if let Some(why) = lowered.filter(|_| !quiet && jobs < files.len()) {
        say!("note: {why}");
    }
    let jobs = jobs.min(files.len());
    super::hear::read_at_once(jobs, &files);
    // `report.pdf` and `report.docx` share a stem, so naming outputs by stem
    // alone makes one silently overwrite the other. Disambiguate only where
    // a stem actually repeats, so the ordinary single-format batch keeps
    // plain names.
    let slots = slots(&files);
    let cursor = AtomicUsize::new(0);
    let failures = AtomicUsize::new(0);
    let shorts = AtomicUsize::new(0);
    let subtitles_read = std::sync::Mutex::new(Vec::new());
    // Each document admitted by its own size: a large input waits for room
    // rather than lowering `-j` for the whole batch.
    let admission = Admission::new(free, beside);
    // What each document's content is counted for: its output, the files
    // an e-mail carries where they are converted with it, and the whole
    // budget, past which nothing is counted.
    let look = super::content::Look {
        output: output_of(args.format),
        attachments: args.parse_attachments,
        most: document_memory(0),
    };
    // Each worker reads within the limits this command was given.
    let limits = fluree_doc_model::budget::limits();
    std::thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| {
                fluree_doc_model::budget::limited_to(limits, || loop {
                    let i = cursor.fetch_add(1, Ordering::Relaxed);
                    let Some(f) = files.get(i) else { break };
                    let content = super::content::content_of(f, &look);
                    let _room = admission.admit(job_need(sizes[i], &content));
                    let t0 = std::time::Instant::now();
                    let (converted, seen) = watching(|| {
                        convert_path(f, &slots[i], cfg, args, plan, pages.as_deref(), quiet)
                    });
                    subtitles_read
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .extend(seen.subtitles);
                    match converted {
                        Ok(out) => {
                            let dst = &out_dir.join(format!("{}.{}", slots[i], ext(args.format)));
                            if let Err(e) = out.write_file(dst) {
                                say!("error: writing {}: {e}", dst.display());
                                failures.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                            if seen.short {
                                shorts.fetch_add(1, Ordering::Relaxed);
                            }
                            if verbose {
                                say!("{}: {:.1}ms", f.display(), t0.elapsed().as_secs_f64() * 1e3);
                            }
                        }
                        Err(e) => {
                            say!("error: {}: {e}", f.display());
                            failures.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                })
            });
        }
    });
    let failed = failures.load(Ordering::Relaxed);
    let short = shorts.load(Ordering::Relaxed);
    let subtitles_read = subtitles_read
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let unread = left_out(&paired, &subtitles_read, quiet);
    if !quiet {
        let mut of_them = String::new();
        if short > 0 {
            of_them += &format!(" ({short} read short)");
        }
        if unread > 0 {
            of_them += &format!(", {unread} subtitle file(s) left out");
        }
        say!(
            "converted {}/{} files{of_them} -> {}",
            files.len() - failed,
            files.len(),
            out_dir.display()
        );
    }
    if failed > 0 {
        1
    } else if short > 0 {
        READ_SHORT
    } else {
        0
    }
}

/// What a document takes beside its budget and its input, whatever the
/// budget: the readers' own bounds on what the budget does not count (an
/// image decoded within 1 GiB, a part read beside the document) are fixed,
/// sized for the shipped budget, and do not shrink with `--max-memory`.
/// 1.25 GiB, half the shipped budget: a document at it was measured to fit
/// in 4 GB.
const LIBRARY_MEMORY: u64 = 5 << 28;

/// What one document of a batch may take at once, its input `input` bytes:
/// its whole budget (the memory of the limits in effect, `MAX_MEMORY`
/// unless `--max-memory` says otherwise), its input, held whole, and
/// [`LIBRARY_MEMORY`]: 3.75 GiB and the input by default. The last two do
/// not shrink with the budget: a margin that did let a lowered
/// `--max-memory` run more documents at once than the memory free holds.
///
/// A page limit past the pages a PDF's page tree may list by default
/// lets the parser keep that many more pages before any is read: what
/// they take is counted too
/// ([`fluree_doc_pdf::page_tree::MAX_PAGE_TREE_PAGES`]).
fn document_memory(input: u64) -> u64 {
    use fluree_doc_pdf::page_tree::{MAX_PAGE_TREE_PAGES, PAGE_TREE_PAGE_BYTES};
    let limits = fluree_doc_model::budget::limits();
    let pages = (limits.pages as u64).saturating_sub(MAX_PAGE_TREE_PAGES);
    limits
        .memory
        .saturating_add(LIBRARY_MEMORY)
        .saturating_add(pages.saturating_mul(PAGE_TREE_PAGE_BYTES))
        .saturating_add(input)
}

/// What one document of a batch is counted to take at once, its input
/// `input` bytes and its content `content`
/// ([`content_of`](super::content::content_of)): [`ESTIMATE_BASE`] and what
/// its content is counted to take ([`need`](super::content::need)), never
/// more than [`document_memory`], what a document may take at its whole
/// budget. A zip container whose parts cannot be counted is counted at
/// that, and so is a media asset (`.axf`): its segments may each copy one
/// object they share, so a 1.3 MB asset can read to the whole budget.
///
/// What it does not see: a PDF whose compressed content draws far more
/// than its bytes (a page of 31 KB drawing 20 million glyphs), images
/// inside a document decoded for OCR, and the records of the binary
/// formats (`.xls`, `.doc`, `.ppt`, `.xlsb`), which are counted by their
/// bytes. Each is still read within its budget; only documents counted too
/// low running together can take more than the memory free.
fn job_need(input: u64, content: &super::content::Content) -> u64 {
    let whole = document_memory(input);
    super::content::need(input, content)
        .map_or(whole, |n| ESTIMATE_BASE.saturating_add(n).min(whole))
}

/// The memory a batch's documents take at once ([`job_need`]),
/// within `room`, the memory free less what the engines set aside: each admitted
/// by its own size, waiting while those in flight leave too little, and
/// admitted alone when none is. `None`, not known: each admitted at once.
struct Admission {
    room: Option<u64>,
    /// What the documents in flight take, and how many they are.
    taken: std::sync::Mutex<(u64, usize)>,
    freed: std::sync::Condvar,
}

/// A document admitted: its memory given back when it is dropped.
struct Admitted<'a> {
    admission: &'a Admission,
    need: u64,
}

impl Admission {
    /// Of the memory `free`, what `beside` leaves.
    fn new(free: Option<u64>, beside: Beside) -> Self {
        Self {
            room: free.map(|f| f.saturating_sub(beside.bytes)),
            taken: std::sync::Mutex::new((0, 0)),
            freed: std::sync::Condvar::new(),
        }
    }

    /// Wait for room for a document that may take `need`, and take it.
    fn admit(&self, need: u64) -> Admitted<'_> {
        let mut taken = self.taken.lock().unwrap_or_else(|e| e.into_inner());
        while !self.fits(*taken, need) {
            taken = self.freed.wait(taken).unwrap_or_else(|e| e.into_inner());
        }
        self.take(&mut taken, need)
    }

    /// [`Admission::admit`], or `None` where it would wait.
    #[cfg(test)]
    fn try_admit(&self, need: u64) -> Option<Admitted<'_>> {
        let mut taken = self.taken.lock().unwrap_or_else(|e| e.into_inner());
        self.fits(*taken, need).then(|| self.take(&mut taken, need))
    }

    /// Whether a document taking `need` runs beside those in flight,
    /// `(taken, count)`: within the room, or alone.
    fn fits(&self, (taken, count): (u64, usize), need: u64) -> bool {
        count == 0
            || self
                .room
                .is_none_or(|room| taken.saturating_add(need) <= room)
    }

    fn take(&self, taken: &mut (u64, usize), need: u64) -> Admitted<'_> {
        *taken = (taken.0.saturating_add(need), taken.1 + 1);
        Admitted {
            admission: self,
            need,
        }
    }
}

impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        let a = self.admission;
        let mut taken = a.taken.lock().unwrap_or_else(|e| e.into_inner());
        *taken = (taken.0.saturating_sub(self.need), taken.1.saturating_sub(1));
        a.freed.notify_all();
    }
}

/// The memory a batch sets aside for the engines its documents share, and
/// what they are.
#[derive(Debug, Clone, Copy)]
struct Beside {
    bytes: u64,
    what: &'static str,
}

/// How many documents a batch converts at once, and why, where it is fewer
/// than `requested` (`0`, one per core of `cores`), a document counted at
/// `document` bytes at the least ([`job_need`]), with `beside` set
/// aside for the engines the documents share.
///
/// No more run together than `memory`, the memory free to the process less
/// `beside`, holds at that, and at least one. Where that is not known, as
/// many as `-j` asks, and one per core for `-j 0`: a batch that waits on
/// the network, not the processor, may ask for more than its cores.
/// Counted here at the least, as many as could ever run at once: each
/// document is then admitted at what it is counted to take ([`Admission`]),
/// so one large input waits for room rather than lowering `-j` for every
/// other. A document past its budget fails on its own, but documents within
/// theirs that together pass what the machine has would abort the whole
/// batch, or have it killed.
fn batch_jobs(
    requested: usize,
    cores: usize,
    memory: Option<u64>,
    document: u64,
    Beside {
        bytes: beside,
        what,
    }: Beside,
) -> (usize, Option<String>) {
    let asked = if requested == 0 { cores } else { requested };
    let Some(free) = memory else {
        return (asked, None);
    };
    let document = document.max(1);
    let bound = usize::try_from(free.saturating_sub(beside) / document)
        .unwrap_or(usize::MAX)
        .max(1);
    let why = if beside == 0 {
        format!(
            "{} MiB of memory free, {} MiB a document",
            free >> 20,
            document >> 20
        )
    } else if beside >= free {
        format!(
            "{} MiB of memory free, less than the {} MiB set aside for {what}, {} MiB a document",
            free >> 20,
            beside >> 20,
            document >> 20
        )
    } else {
        format!(
            "{} MiB of memory free, {} MiB of it for {what}, {} MiB a document",
            free >> 20,
            beside >> 20,
            document >> 20
        )
    };
    if asked <= bound {
        return (asked, None);
    }
    let jobs_flag = if requested == 0 {
        "-j 0 (one per core)".to_string()
    } else {
        format!("-j {requested}")
    };
    (
        bound,
        Some(format!("{jobs_flag} lowered to {bound}: {why}")),
    )
}

/// The memory free to this process. On Linux, the least of: what the
/// system has available (`MemAvailable`), what its control groups leave it
/// (a container's limit), and what its address space may grow to. On
/// macOS, what the system could hand out without swapping, from `vm_stat`
/// and `sysctl` ([`macos_available`]); a limit on the process is not
/// looked at there. `None` where nothing is known (on any other system).
pub(crate) fn free_memory() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let run = |cmd: &str, args: &[&str]| {
            std::process::Command::new(cmd)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        };
        let vm_stat = run("/usr/bin/vm_stat", &[]);
        let sysctl = run(
            "/usr/sbin/sysctl",
            &["-n", "hw.memsize", "kern.memorystatus_level"],
        );
        if let Some(free) = vm_stat
            .as_deref()
            .and_then(|v| macos_available(v, sysctl.as_deref().unwrap_or("")))
        {
            return Some(free);
        }
    }
    free_memory_in(|path| std::fs::read_to_string(path).ok())
}

/// What macOS could hand out without swapping, from `vm_stat`'s report
/// `vm_stat` and `sysctl -n hw.memsize kern.memorystatus_level`'s `sysctl`.
///
/// The least of two measures, where each is there:
/// - The memory less what it holds and cannot drop, as Activity Monitor
///   counts its memory used: the applications' own pages (anonymous, less
///   purgeable), the wired ones, and those the compressor occupies. What is
///   left is free or file cache the system drops for the asking, as Linux's
///   `MemAvailable` counts it.
/// - The share the kernel itself counts free (`kern.memorystatus_level`, a
///   percentage of the memory), by which it decides when to kill processes
///   short of memory: a batch does not count on more than it does.
///
/// Where the report has no anonymous pages (an older system, or a report
/// cut short), the kernel's share alone, which counts the file cache it
/// can drop as free. Where `sysctl` gives neither, the pages `vm_stat`
/// counts free, inactive or speculative, which leaves the file cache out:
/// on a machine that has run for a while, a fraction of what is there (11
/// GiB of 48 GB). `None` where it states no page size, or counts none of
/// them.
#[cfg(any(test, target_os = "macos"))]
fn macos_available(vm_stat: &str, sysctl: &str) -> Option<u64> {
    let page: u64 = vm_stat
        .split("page size of ")
        .nth(1)?
        .split(' ')
        .next()?
        .parse()
        .ok()?;
    let count = |name: &str| -> Option<u64> {
        vm_stat.lines().find_map(|line| {
            let (n, c) = line.split_once(':')?;
            (n.trim() == name)
                .then(|| c.trim().trim_end_matches('.').parse::<u64>().ok())
                .flatten()
        })
    };
    let mut lines = sysctl.lines().map(|l| l.trim().parse::<u64>().ok());
    let memory = lines.next().flatten();
    let level = lines.next().flatten().filter(|l| *l <= 100);
    let held = (|| {
        let anonymous = count("Anonymous pages")?;
        let purgeable = count("Pages purgeable").unwrap_or(0);
        let wired = count("Pages wired down")?;
        let compressed = count("Pages occupied by compressor").unwrap_or(0);
        Some(
            anonymous
                .saturating_sub(purgeable)
                .saturating_add(wired)
                .saturating_add(compressed)
                .saturating_mul(page),
        )
    })();
    let by_pages = memory.zip(held).map(|(m, h)| m.saturating_sub(h));
    let by_kernel = memory.zip(level).map(|(m, l)| m / 100 * l);
    match (by_pages, by_kernel) {
        (Some(p), Some(k)) => Some(p.min(k)),
        (Some(p), None) => Some(p),
        (None, Some(k)) => Some(k),
        (None, None) => ["Pages free", "Pages inactive", "Pages speculative"]
            .iter()
            .filter_map(|n| count(n))
            .reduce(u64::saturating_add)
            .map(|free| free.saturating_mul(page)),
    }
}

/// [`free_memory`], its files read by `read`.
fn free_memory_in(read: impl Fn(&str) -> Option<String>) -> Option<u64> {
    [
        read("/proc/meminfo").and_then(|m| mem_available(&m)),
        read("/proc/self/cgroup").and_then(|c| cgroup_headroom(&c, &read)),
        read("/proc/self/limits").and_then(|l| address_space(&l)),
    ]
    .into_iter()
    .flatten()
    .min()
}

/// `MemAvailable` of `/proc/meminfo`, in bytes.
fn mem_available(meminfo: &str) -> Option<u64> {
    let kb = meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemAvailable:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?;
    Some(kb.saturating_mul(1024))
}

/// What the memory control groups of this process, as `/proc/self/cgroup`
/// names them, leave it: the least, over its group and each above it, of
/// its limit less what the group uses, a group without a limit not
/// counting. What it uses is its working set, as docker and the kubelet
/// count it: its use less the file cache the kernel reclaims first under
/// the limit (`inactive_file` in its `memory.stat`), which a group that has
/// read or written much keeps near its limit. `read` reads a file under
/// `/sys/fs/cgroup`. cgroup v2 names one group (`0::/path`), whose
/// `memory.max`, `memory.current` and `memory.stat` are read; v1 a group
/// per controller, the memory one's `memory.limit_in_bytes`,
/// `memory.usage_in_bytes` and `memory.stat` (`total_inactive_file`, its
/// subgroups' included, as its use) read under `/sys/fs/cgroup/memory`. A container
/// sees its own group at the root of the mount and its path from the host,
/// so each group from the path's to the mount's root is read where it is
/// there. `None` where no group has a limit.
fn cgroup_headroom(cgroup: &str, read: impl Fn(&str) -> Option<String>) -> Option<u64> {
    let number = |path: String| read(&path)?.trim().parse::<u64>().ok();
    let mut least: Option<u64> = None;
    for line in cgroup.lines() {
        let mut fields = line.splitn(3, ':');
        let (Some(id), Some(controllers), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let (root, limit, usage, cache) = if id == "0" && controllers.is_empty() {
            (
                "/sys/fs/cgroup",
                "memory.max",
                "memory.current",
                "inactive_file",
            )
        } else if controllers.split(',').any(|c| c == "memory") {
            (
                "/sys/fs/cgroup/memory",
                "memory.limit_in_bytes",
                "memory.usage_in_bytes",
                "total_inactive_file",
            )
        } else {
            continue;
        };
        // The group, then each above it, to the mount's root.
        let mut dir = path.trim_end_matches('/');
        loop {
            // `max` (v2) is no limit, and does not parse; v1 writes a huge
            // number, which counts for nothing beside the others.
            if let (Some(max), Some(used)) = (
                number(format!("{root}{dir}/{limit}")),
                number(format!("{root}{dir}/{usage}")),
            ) {
                let reclaimable = read(&format!("{root}{dir}/memory.stat"))
                    .and_then(|stat| stat_field(&stat, cache))
                    .unwrap_or(0);
                let left = max.saturating_sub(used.saturating_sub(reclaimable));
                least = Some(least.map_or(left, |l| l.min(left)));
            }
            match dir.rfind('/') {
                Some(i) => dir = &dir[..i],
                None => break,
            }
        }
    }
    least
}

/// The value of `key` in a cgroup's `memory.stat` (`key value` lines).
fn stat_field(stat: &str, key: &str) -> Option<u64> {
    stat.lines().find_map(|l| {
        let (k, v) = l.split_once(' ')?;
        (k == key).then(|| v.trim().parse().ok())?
    })
}

/// The soft limit on the address space in `/proc/self/limits`, in bytes;
/// `None` where it is `unlimited`.
fn address_space(limits: &str) -> Option<u64> {
    limits
        .lines()
        .find_map(|l| l.strip_prefix("Max address space"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// `found`, the files of a directory, without the subtitle files named for
/// a recording among them (`fluree_doc_media::subtitles::sidecar_name`,
/// forced ones aside): they are its subtitles, of which it is read by those
/// in the language spoken, and no documents of their own. Each goes to
/// `paired`, to be said if it is read with none ([`left_out`]).
fn without_paired_subtitles(found: Vec<PathBuf>, paired_files: &mut Vec<Paired>) -> Vec<PathBuf> {
    use fluree_doc_media::subtitles::sidecar_name;
    let recordings: Vec<&Path> = found
        .iter()
        .map(PathBuf::as_path)
        .filter(|p| Kind::by_name(p) == Some(Kind::Media))
        .collect();
    let paired = |p: &Path| {
        let name = p.file_name()?.to_str()?;
        recordings
            .iter()
            .find(|r| sidecar_name(common::stem_of(r), name).is_some_and(|n| !n.forced))
    };
    let mut kept = Vec::with_capacity(found.len());
    for p in &found {
        if Kind::by_name(p) != Some(Kind::Transcript) {
            kept.push(p.clone());
            continue;
        }
        match paired(p) {
            Some(r) => paired_files.push(Paired {
                file: p.clone(),
                recording: r.to_path_buf(),
            }),
            None => kept.push(p.clone()),
        }
    }
    kept
}

/// A subtitle file of a directory, and the recording it is named for.
struct Paired {
    file: PathBuf,
    recording: PathBuf,
}

/// How many of the `paired` subtitle files are in no output: a recording is
/// read by one of its own at most (`read`), and its translations are left
/// out, each said on stderr with what reads it.
fn left_out(paired: &[Paired], read: &[PathBuf], quiet: bool) -> usize {
    let mut unread = 0;
    for p in paired.iter().filter(|p| !read.contains(&p.file)) {
        unread += 1;
        if !quiet {
            say!(
                "note: {} is left out: it holds subtitles of {}, whose speech is not read from \
                 it (convert the recording alone with --subtitles FILE to read it so, or give \
                 the file itself as an input)",
                p.file.display(),
                p.recording.display()
            );
        }
    }
    unread
}

/// The first flag given that names a single document.
fn single_input_flag(args: &ConvertArgs) -> Option<&'static str> {
    [
        ("--doc-iri", args.doc_iri.is_some()),
        ("--base-iri", args.base_iri.is_some()),
        ("--source-name", args.source_name.is_some()),
        ("--subtitles", args.subtitles.is_some()),
    ]
    .into_iter()
    .find_map(|(flag, given)| given.then_some(flag))
}

fn convert_path(
    path: &Path,
    slot: &str,
    cfg: &TierConfig,
    args: &ConvertArgs,
    plan: Option<&fluree_doc_record::ReadingPlan>,
    pages: Option<&[usize]>,
    quiet: bool,
) -> Result<Rendered, String> {
    // What the OCR engine says about an image it reads names this file.
    let _doc = super::ocr::Reading::of(path);
    if let Some(recording) = mapped(path)? {
        let src = Source::file(path, slot, &recording, args);
        return fluree_doc_model::budget::converting_to(output_of(args.format), || {
            convert_media(&recording, &src, cfg, args, quiet)
        });
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let src = Source::file(path, slot, &data, args);
    convert_source(path, data, &src, cfg, args, plan, pages, quiet)
}

/// A file from which a recording is read where it lies: 64 MiB. A smaller
/// one is held, as every other input is.
const MAPPED: u64 = 64 << 20;

/// The file at `path` mapped, where it is a recording past [`MAPPED`]: hours
/// of sound take gigabytes uncompressed, and neither its container's reader
/// nor ffmpeg, which is given its path, needs more of it than a few pages at
/// a time. The system takes the pages back as it needs them.
fn mapped(path: &Path) -> Result<Option<memmap2::Mmap>, String> {
    // Looked at before it is opened: a named pipe opened and closed again
    // would lose its writer.
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() <= MAPPED {
        return Ok(None);
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    // SAFETY: the bytes are only read. Nothing keeps another process from
    // writing the file meanwhile: its new bytes are then read, which every
    // reader here takes as it takes any input, and a file made shorter ends
    // this process by a signal, as it ends any program that maps its input.
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| e.to_string())?;
    Ok((common::input_kind(path, &map) == Kind::Media).then_some(map))
}

/// Convert `data`, named by `path` (whose extension may say what it is),
/// as the input `src`.
///
/// Every input is read through here, so here the readers are told the
/// output: a document's budget counts what that output writes of it
/// (`fluree_doc_model::budget::Output`), so a table too large for DoCO,
/// which writes each cell as a node, still converts to Markdown.
#[allow(clippy::too_many_arguments)]
fn convert_source(
    path: &Path,
    data: Vec<u8>,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    plan: Option<&fluree_doc_record::ReadingPlan>,
    pages: Option<&[usize]>,
    quiet: bool,
) -> Result<Rendered, String> {
    fluree_doc_model::budget::converting_to(output_of(args.format), || {
        read_source(path, data, src, cfg, args, plan, pages, quiet)
    })
}

/// What a document's budget counts at for `format`
/// (`fluree_doc_model::budget::Output`).
fn output_of(format: Format) -> fluree_doc_model::budget::Output {
    use fluree_doc_model::budget::Output;
    match format {
        Format::Doco => Output::Doco,
        Format::Text => Output::Text,
        // Conformance writes Markdown and XHTML from the elements.
        Format::Md | Format::Xhtml | Format::Json | Format::Conform => Output::Flat,
    }
}

/// [`convert_source`], within its output's budget.
#[allow(clippy::too_many_arguments)]
fn read_source(
    path: &Path,
    data: Vec<u8>,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    plan: Option<&fluree_doc_record::ReadingPlan>,
    pages: Option<&[usize]>,
    quiet: bool,
) -> Result<Rendered, String> {
    // By its content where that says, else by its name (`input_kind`).
    let kind = common::input_kind(path, &data);
    match kind {
        Kind::Email => return convert_email(&data, src, cfg, args, plan, quiet),
        Kind::Image => return convert_image(data, src, cfg, args, quiet),
        Kind::Xps => return convert_xps(&data, src, cfg, args, pages, quiet),
        Kind::Media => return convert_media(&data, src, cfg, args, quiet),
        _ => {}
    }
    let (route, data) = match dispatch(path, data, kind, plan.is_some(), cfg, args) {
        Dispatched::Pdf(read) => return convert_pdf(*read, src, cfg, args, pages, quiet),
        Dispatched::Refused(e) => return Err(e),
        Dispatched::Route(route, data) => (route, data),
    };
    let hint = fluree_doc_read::Hint::named(path);
    match route {
        // Named a media asset and holding none: said so, rather than given
        // the hint of an XML or JSON record, which a plan would read.
        Route::Record
            if plan.is_none()
                && hint.names_an_asset()
                && !fluree_doc_read::holds_an_asset(&data) =>
        {
            return Err(NOT_AN_ASSET.into());
        }
        Route::Record => return convert_record(&data, src, plan, args, quiet),
        Route::XmlDocument(vocabulary) => {
            return convert_xml_document(&data, src, vocabulary, args)
        }
        Route::Kind => {}
    }
    if kind == Kind::Pdf {
        return convert_bytes(data, src, cfg, args, pages, quiet);
    }
    // Standard input that could be a record, read as the web page it opens
    // as: the plan given is not applied to it, which is worth a word.
    if plan.is_some()
        && !quiet
        && path == Path::new("-")
        && kind == Kind::Html
        && matches!(
            fluree_doc_record::sniff(&data),
            Some(fluree_doc_record::Sniffed::Record(_))
        )
    {
        say!("note: stdin: read as a web page; --reading-plan not applied");
    }
    // Every other format, a format no reader reads refused by name: the
    // library's reader for it, which carries no geometry since the source
    // declares what a PDF makes us infer. The images a DOCX, an XLSX, a
    // PowerPoint deck (PPTX or 97-2003), an OpenDocument file, an EPUB
    // or a web archive places in its flow are read as a bare image's are, their text placed
    // after their figures.
    let options = fluree_doc_read::Options::default().with_comments(args.comments);
    let mut images = Images::of(src.stem, cfg, quiet);
    let read = fluree_doc_read::read_with(data, kind, &hint, &options, &mut images)
        .map_err(|e| common::refused(&e))?;
    // What a document holds and its reader leaves out (a Word 97-2003
    // one's headers and footers, whose list of stories does not read; the
    // pages of a saved web page no frame shows) is said, rather than lost
    // without a word.
    if !read.left_out.is_empty() && !quiet {
        say!("{}", common::not_read(src.stem, &read.left_out));
    }
    // A transcript with no cues converts to nothing, and says so, because
    // that output is otherwise indistinguishable from a file that was not
    // read.
    if kind == Kind::Transcript && read.elements.is_empty() && !quiet {
        say!(
            "note: {}: the transcript holds no cues, so the output is empty",
            src.stem
        );
    }
    // So does a web archive whose page holds no text, as one cut short of
    // its page's body is: read as a message, it showed a header.
    if kind == Kind::Mhtml && read.elements.is_empty() && !quiet {
        say!(
            "note: {}: the web archive's page holds no text, so the output is empty",
            src.stem
        );
    }
    Ok(render(read.elements, src, args, Vec::new(), &read.notes))
}

/// A recording as it is read: its bytes, what they are, which of its sound
/// tracks is read, and what is sent of it whole.
#[derive(Clone, Copy)]
pub(super) struct Recording<'a> {
    pub(super) data: &'a [u8],
    /// The file that holds those bytes, for ffmpeg to read itself.
    pub(super) file: Option<&'a Path>,
    pub(super) probe: &'a fluree_doc_media::Probe,
    /// The sound track read, where it holds several
    /// (`fluree_doc_media::SplitOptions::audio_track`).
    track: Option<usize>,
    /// Its file ends before it should, which is said already: what decoding
    /// it then meets at the end is not said again.
    pub(super) cut_short: bool,
    /// What one call is sent: itself, or, of several sound tracks, the same
    /// with the one read alone. `None` where it cannot be written again so.
    whole: Option<(&'a [u8], &'a fluree_doc_media::Probe)>,
}

/// Whether another program that opens `path` reads what was read here: a file
/// on disk, not a pipe, which is read already, nor a name for what this
/// process has open (`/dev/stdin`, `/dev/fd/3`), which is another's there;
/// nor one whose bytes were `rewrapped`, as an AIFF's are.
fn decodable(path: &Path, rewrapped: bool) -> bool {
    !rewrapped && path.is_file() && !["/dev", "/proc"].iter().any(|d| path.starts_with(d))
}

/// The sound track of a recording that is read, and its speech's language.
struct Sound {
    /// Its place among several; `None` where there is one at most.
    track: Option<usize>,
    /// As `--audio-language` says, else as its container declares it.
    language: Option<String>,
}

/// Which sound track of `probe` is read: the one `--audio-track` names;
/// else the one in `--audio-language`; else the one its container flags as
/// the default, else its first (`fluree_doc_media::Probe::audio_track`).
/// `-v` lists them.
fn sound(
    probe: &fluree_doc_media::Probe,
    stem: &str,
    args: &ConvertArgs,
    verbose: bool,
    quiet: bool,
) -> Result<Sound, String> {
    let count = probe.audio_tracks().count();
    let listed = || {
        probe
            .audio_tracks()
            .enumerate()
            .map(|(n, t)| format!("{} ({})", n + 1, t.describe()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let asked = args.audio_language.as_deref();
    let nth = match (args.audio_track, asked) {
        (Some(n), _) if usize::from(n) > count => {
            return Err(format!(
                "--audio-track {n}: it holds {count} sound track(s): {}",
                listed()
            ))
        }
        (Some(n), _) => Some(usize::from(n) - 1),
        (None, Some(l)) if count > 1 => Some(probe.audio_in(l).ok_or_else(|| {
            format!(
                "--audio-language {l}: none of its {count} sound tracks is declared in it: {}; \
                 --audio-track N reads one",
                listed()
            )
        })?),
        _ => None,
    };
    let read = probe.audio_track(nth);
    if let (true, Some((n, t))) = (count > 1, read) {
        if !quiet {
            say!(
                "note: {stem}: its sound track {} of {count} is read ({}); --audio-track or \
                 --audio-language reads another",
                n + 1,
                t.describe()
            );
        }
        if verbose {
            say!("{stem}: its sound tracks: {}", listed());
        }
    }
    Ok(Sound {
        track: read.filter(|_| count > 1).map(|(n, _)| n),
        language: asked
            .map(String::from)
            .or_else(|| read.and_then(|(_, t)| t.language.clone())),
    })
}

/// An audio or video recording, read by one call to a multimodal model:
/// its container read (`fluree_doc_media::probe`), the request the engine
/// makes for it, the answer from the configured model, in mode `vlm`, or
/// from `<stem>_media.json` in `--tier-results`, placed on one timeline.
fn convert_media(
    data: &[u8],
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    quiet: bool,
) -> Result<Rendered, String> {
    use fluree_doc_media::Model;
    let stem = src.stem;
    let probe = fluree_doc_media::probe(data).map_err(|e| e.to_string())?;
    let sound = sound(&probe, stem, args, cfg.verbose, quiet)?;
    let ffmpeg = cfg.config.media.ffmpeg();
    let decoder = |path| fluree_doc_media::Decoder {
        ffmpeg: ffmpeg.as_ref(),
        path,
    };
    let hearing = fluree_doc_media::hear::Hearing {
        decoder: decoder(src.path.filter(|p| decodable(p, false))),
        audio_track: sound.track,
    };
    let by = ReadBy::decide(cfg, args, &probe, || {
        let tell = || spoken(data, &hearing, stem, cfg, args, quiet);
        subtitled(data, &sound, &tell, src, args, cfg.verbose, quiet)
    })?;
    let (by, subtitles) = (&by, by.subtitles());
    // An AIFF of PCM is sent rewrapped as WAV, which the provider lists;
    // one of another codec is read in parts, decoded.
    // Read on this machine, it is sent nowhere, and is read as it is.
    let (data, probe) = match by.here() {
        true => (std::borrow::Cow::Borrowed(data), probe),
        false => match fluree_doc_media::sendable(data) {
            Err(fluree_doc_media::MediaError::NotSendable { .. }) if !args.no_split => {
                (std::borrow::Cow::Borrowed(data), probe)
            }
            r => r.map_err(|e| e.to_string())?,
        },
    };
    // The file that holds those bytes, not the AIFF they were rewrapped from.
    let rewrapped = matches!(data, std::borrow::Cow::Owned(_));
    let file = src.path.filter(|p| decodable(p, rewrapped));
    let data = &*data;
    let held = fluree_doc_media::held_ms(data, &probe);
    let cut_short = held.is_some();
    if let (Some(held), Some(stated), false) = (held, probe.duration_ms, quiet) {
        say!(
            "warning: {stem}: cut short: it states {} s and holds {}; the rest is not read",
            stated / 1000,
            held / 1000
        );
    }
    if !quiet {
        flag_notes(stem, &probe, args, by.here());
    }
    if by.here() {
        // What is asked for and cannot be read is said before it is heard.
        let readable = super::screen::readable(cfg, args);
        if probe.has_video() && args.on_screen && !readable {
            return Err(format!("--on-screen: {}", super::screen::NO_READER));
        }
        // Whisper hears nothing without it either: its model is not loaded.
        let pictured = args.on_screen && probe.has_video();
        if let (true, Speech::Whisper(_), Err(e)) = (pictured, by.speech(), ffmpeg.as_ref()) {
            return Err(format!(
                "--on-screen: a video's frames are decoded by ffmpeg: {e}"
            ));
        }
        // Read only where asked: it takes about as long as the hearing.
        let picture = by.picture() == Picture::Here;
        if picture || matches!(by.speech(), Speech::Whisper(_)) {
            not_taken_note(cfg, quiet);
        }
        let said = match by.speech() {
            Speech::Subtitles(said) => Some((**said).clone()),
            // A silent video.
            Speech::Whisper(_) if picture && !probe.has_audio() => None,
            Speech::Whisper(_) if probe.has_video() && !probe.has_audio() => {
                return Err(
                    "it holds no sound track to hear; --on-screen reads the text it shows".into(),
                )
            }
            Speech::Whisper(w) => Some(super::hear::hear(
                data,
                stem,
                &hearing,
                w,
                cut_short,
                cfg.verbose,
                quiet,
            )?),
            Speech::Model => unreachable!("read on this machine"),
        };
        if picture {
            let r = Recording {
                data,
                file,
                probe: &probe,
                track: sound.track,
                cut_short,
                whole: None,
            };
            return super::screen::read(&r, src, cfg, args, by, said.as_ref(), quiet);
        }
        if subtitles.is_some() && probe.has_video() && cfg.verbose {
            say!("{stem}: the text the video shows is not read (--on-screen asks for it)");
        }
        let unread = said.iter().flat_map(|s| &s.notes.warnings);
        for w in unread.filter(|w| w.kind == PICTURE_NOT_READ && !quiet) {
            say!("note: {stem}: {}", media_warning(w));
        }
        let notes = Default::default();
        return Ok(heard(Vec::new(), notes, said.as_ref(), src, args, quiet));
    }
    let options = fluree_doc_media::Options::default()
        .with_describe_shots(args.describe_shots)
        .with_speech(subtitles.is_none());
    // Of several sound tracks a model would hear any: what it is sent whole
    // holds the one read alone.
    let alone = match sound.track {
        Some(_) if args.split.is_none() => {
            let options = fluree_doc_media::SplitOptions::default().with_audio_track(sound.track);
            match fluree_doc_media::one_sound_track(data, &options) {
                Ok((bytes, p)) => {
                    if cfg.verbose {
                        say!(
                            "{stem}: written again with that sound track alone, to send whole: {}, \
                             {} bytes of {}",
                            p.container,
                            bytes.len(),
                            data.len()
                        );
                    }
                    Some((bytes, p))
                }
                Err(e) if args.no_split => {
                    return Err(format!(
                        "--no-split: it holds several sound tracks, and is not sent whole with \
                         one: {e}"
                    ))
                }
                Err(e) => {
                    if !quiet {
                        say!("note: {stem}: not sent whole with one sound track: {e}");
                    }
                    None
                }
            }
        }
        _ => None,
    };
    let recording = Recording {
        data,
        file,
        probe: &probe,
        track: sound.track,
        cut_short,
        whole: match (&alone, sound.track) {
            (Some((bytes, p)), _) => Some((bytes, p)),
            (None, Some(_)) => None,
            (None, None) => Some((data, &probe)),
        },
    };
    let r = &recording;
    // A recording past what one request takes inline is uploaded or read in
    // parts, as one asked to be split is.
    let Some((sent, sent_probe)) = r.whole else {
        return match args.split {
            Some(SplitHow::Segments) => convert_segments(r, src, cfg, args, options, by, quiet),
            _ => convert_split(r, src, cfg, args, options, by, quiet),
        };
    };
    let request = match fluree_doc_media::request(sent_probe, &options) {
        _ if args.split == Some(SplitHow::Frames) => {
            return convert_split(r, src, cfg, args, options, by, quiet)
        }
        _ if args.split == Some(SplitHow::Segments) => {
            return convert_segments(r, src, cfg, args, options, by, quiet)
        }
        Err(e @ fluree_doc_media::MediaError::TooLarge { .. }) if !args.no_split => {
            if upload_fits(r, options) && uploads(cfg, args) {
                return convert_uploaded(r, src, cfg, args, options, by, quiet);
            }
            if !quiet {
                say!(
                    "note: {stem}: {}",
                    e.to_string().split(';').next().unwrap_or("")
                );
            }
            return convert_segments(r, src, cfg, args, options, by, quiet);
        }
        // Of no type the provider takes: its sound decoded into one it does,
        // a video's frames read apart.
        Err(fluree_doc_media::MediaError::NotSendable { .. }) if !args.no_split => {
            return convert_split(r, src, cfg, args, options, by, quiet)
        }
        Err(fluree_doc_media::MediaError::TooLong { .. }) if !args.no_split => {
            return convert_segments(r, src, cfg, args, options, by, quiet)
        }
        r => r.map_err(|e| e.to_string())?,
    };
    // After what the file is and whether it can be sent: a file that is no
    // recording, or one too large, is said so whether a model is set or not.
    let (answer, model) = match by.model()? {
        Answer::File(dir) => {
            let path = dir.join(format!("{stem}_media.json"));
            let answer =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            (answer, None)
        }
        Answer::Call(provider) => {
            let reader = crate::escalate::MediaReader::open(provider)?;
            // Said before the call: it is paid for.
            if !quiet {
                say!(
                "note: {stem}: sending {} of {} ({}, {:.1} MB) to {}, some {} input tokens at most",
                clock(request.duration_ms),
                if request.on_screen { "video" } else { "audio" },
                request.mime,
                request.request_bytes as f64 / 1e6,
                cfg.config.model(),
                request.estimated_input_tokens
            );
            }
            let answer = reader
                .answer(sent, &request)
                .map_err(|e| format!("the model gave no reading: {e}"))?;
            if cfg.verbose {
                say!("{stem}: {}", reader.usage());
            }
            (answer, Some(cfg.config.model().to_string()))
        }
    };
    let reading = fluree_doc_media::place(sent_probe, &request, &answer, model.as_deref())
        .map_err(|e| e.to_string())?;
    if !quiet && reading.elements.is_empty() && subtitles.is_none() {
        say!("note: {stem}: the model heard no speech and saw no text, so the output is empty");
    }
    Ok(heard(
        reading.elements,
        reading.notes,
        subtitles,
        src,
        args,
        quiet,
    ))
}

/// The flags of a recording's reading that ask for nothing here, said on
/// stderr: none is ignored without a word. `here`: no model reads it.
fn flag_notes(stem: &str, probe: &fluree_doc_media::Probe, args: &ConvertArgs, here: bool) {
    let frames = args.split == Some(SplitHow::Frames);
    if !probe.has_video() {
        if args.describe_shots {
            say!("note: {stem}: a recording with no picture has no shots to describe");
        }
        if args.on_screen {
            say!("note: {stem}: --on-screen: a recording with no picture shows no text");
        }
    } else if args.describe_shots && (here || frames) {
        let why = match frames {
            true => "with --split=frames",
            false => "with no model reading this recording",
        };
        say!("note: {stem}: --describe-shots: no shot is described {why}");
    }
    if here {
        let cut = match args.split {
            Some(SplitHow::Segments) => Some("--split=segments"),
            Some(SplitHow::Frames) if !probe.has_video() => Some("--split=frames"),
            _ => args.max_part_seconds.map(|_| "--max-part-seconds"),
        };
        if let Some(flag) = cut {
            say!("note: {stem}: {flag} cuts a recording for a model, and none reads this one");
        }
    }
}

/// What was read of a recording's picture, with its speech where it was
/// read apart, from its subtitles or by Whisper
/// (`fluree_doc_media::subtitles::with_turns`), rendered; its warnings said
/// on stderr.
pub(super) fn heard(
    elements: Vec<Element>,
    mut notes: fluree_doc_model::Notes,
    said: Option<&fluree_doc_media::Reading>,
    src: &Source,
    args: &ConvertArgs,
    quiet: bool,
) -> Rendered {
    let elements = match said {
        Some(said) => {
            notes.subtitles.extend(said.notes.subtitles.iter().cloned());
            (notes.transcriptions).extend(said.notes.transcriptions.iter().cloned());
            notes.warnings.extend(said.notes.warnings.iter().cloned());
            fluree_doc_media::subtitles::with_turns(elements, said.elements.clone())
        }
        None => elements,
    };
    if !quiet {
        // What was met hearing it is said by what heard it (`hear::hear`),
        // and a picture not read by what would have read it, with why.
        let said = |kind: &str| super::hear::said(kind) || kind == PICTURE_NOT_READ;
        for w in notes.warnings.iter().filter(|w| !said(&w.kind)) {
            say!("warning: {}: {}", src.stem, media_warning(w));
        }
    }
    render(elements, src, args, Vec::new(), &notes)
}

/// The language a recording is spoken in, told by Whisper where this build
/// has it and its model is named (`hear::teller`), whatever then reads the
/// speech: said on stderr, with why where it could not be told.
fn spoken(
    data: &[u8],
    hearing: &fluree_doc_media::hear::Hearing<'_>,
    stem: &str,
    cfg: &TierConfig,
    args: &ConvertArgs,
    quiet: bool,
) -> Option<String> {
    // Said for this recording, it is not listened for.
    let said = args.whisper_language.as_deref().map(str::trim);
    if let Some(l) = said.filter(|l| !matches!(*l, "" | "auto")) {
        return Some(l.to_string());
    }
    let whisper = super::hear::teller(cfg, args)?;
    if whisper.vad.is_none() {
        if !quiet {
            say!(
                "note: {stem}: the language it is in is not told: Whisper needs its voice \
                 activity detector for it (whisper.vad or FDOC_WHISPER_VAD)"
            );
        }
        return None;
    }
    let told = super::hear::language(data, hearing, &whisper, cfg.verbose);
    if !quiet {
        match &told {
            Ok(Some(l)) => say!("note: {stem}: its speech is in {l}, as Whisper hears it"),
            Ok(None) => say!("note: {stem}: Whisper could not tell the language it is in"),
            Err(e) => say!("note: {stem}: the language it is in is not told: {e}"),
        }
    }
    told.ok().flatten()
}

/// Whether knowing the language spoken could change the track of `found`
/// that is read, its own language unset: one would be read for the language
/// it declares, which none is that is forced or too partial to be the speech;
/// or, where `any` track with cues will do, another than is read without it.
fn language_decides(found: &mut fluree_doc_media::subtitles::Subtitles, any: bool) -> bool {
    use fluree_doc_media::subtitles as subs;
    let declared: std::collections::BTreeSet<String> = found
        .tracks
        .iter()
        .filter_map(|t| t.language.clone())
        .collect();
    let unknown = subs::select_any(found);
    let decides = declared.into_iter().any(|l| {
        found.audio_language = Some(l);
        if any {
            return subs::select_any(found) != unknown;
        }
        let chosen = subs::select(found).chosen;
        chosen.is_some_and(|i| found.tracks[i].language.is_some())
    });
    found.audio_language = None;
    decides
}

/// A recording's speech read from its subtitles, where `--transcript` and
/// what there is say so (`fluree_doc_media::subtitles`), in this order:
/// the file `--subtitles` names; else a WebVTT or SubRip file named for it
/// beside it (`subtitles::sidecar`); else the text track of its container
/// `subtitles::select` chooses (`--transcript subtitles`: any track read,
/// `subtitles::select_any`). `None` where the model reads its speech.
///
/// The speech's language is the one of `sound`; where it has none and the
/// subtitles there declare theirs, the one `tell` hears.
#[allow(clippy::too_many_arguments)]
fn subtitled(
    data: &[u8],
    sound: &Sound,
    tell: &dyn Fn() -> Option<String>,
    src: &Source,
    args: &ConvertArgs,
    verbose: bool,
    quiet: bool,
) -> Result<Option<fluree_doc_media::Reading>, String> {
    use fluree_doc_media::subtitles as subs;
    let stem = src.stem;
    if args.transcript == TranscriptFrom::Model {
        if args.subtitles.is_some() {
            return Err("--subtitles names the file the speech is read from, and \
                        --transcript model has the model read it"
                .into());
        }
        return Ok(None);
    }
    let mut found = subs::subtitles(data);
    found.audio_language = sound.language.clone();
    let said = |how: &str| {
        if !quiet {
            say!("note: {stem}: its speech is read from {how}, not transcribed by a model");
        }
    };
    if let Some(file) = &args.subtitles {
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let named = subs::sidecar_name(stem, &name);
        let reading = subs::read_subtitle_file(&bytes, &name, named.as_ref(), &found)
            .map_err(|e| e.to_string())?;
        said(&format!("{name}, given with --subtitles"));
        return Ok(Some(reading));
    }
    let beside = src.path.and_then(Path::parent).map(|dir| {
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        let files: Vec<String> = std::fs::read_dir(dir)
            .map(|d| {
                d.filter_map(Result::ok)
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .filter_map(|e| e.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        (dir, files)
    });
    // Heard only where it decides something: a file beside it that says its
    // language, or a track that does and would be read for it, and no file
    // named for the recording alone.
    if found.audio_language.is_none() && found.has_audio {
        let named: Vec<_> = beside
            .iter()
            .flat_map(|(_, files)| files)
            .filter_map(|f| subs::sidecar_name(stem, f))
            .filter(|n| !n.forced)
            .collect();
        let settled = named.iter().any(|n| n.language.is_none());
        let any = args.transcript == TranscriptFrom::Subtitles;
        if !settled && (!named.is_empty() || language_decides(&mut found, any)) {
            found.audio_language = tell();
        }
    }
    if let Some((dir, files)) = beside {
        if let Some((name, named)) = subs::sidecar(stem, &files, found.audio_language.as_deref()) {
            let file = dir.join(name);
            let read = std::fs::read(&file)
                .map_err(|e| e.to_string())
                .and_then(|b| {
                    subs::read_subtitle_file(&b, name, Some(&named), &found)
                        .map_err(|e| e.to_string())
                });
            match read {
                Ok(reading) => {
                    said(&format!("{name}, beside it"));
                    SUBTITLES.with(|s| s.borrow_mut().push(file));
                    return Ok(Some(reading));
                }
                Err(e) if !quiet => say!("warning: {stem}: {e}; not read as its subtitles"),
                Err(_) => {}
            }
        }
    }
    let selection = subs::select(&found);
    let chosen = match args.transcript {
        TranscriptFrom::Subtitles => subs::select_any(&found),
        _ => selection.chosen,
    };
    if verbose {
        let speech = found.audio_language.as_deref().unwrap_or("not declared");
        say!("{stem}: the speech's language: {speech}");
        for (t, v) in found.tracks.iter().zip(&selection.verdicts) {
            let v = if chosen.is_some_and(|c| std::ptr::eq(&found.tracks[c], t)) {
                "chosen".to_string()
            } else {
                v.to_string()
            };
            say!("{stem}: subtitle {}: {v}", t.describe());
        }
        for u in &found.unread {
            say!(
                "{stem}: subtitle track {} ({}, {}): a kind not read",
                u.id,
                u.codec,
                u.language.as_deref().unwrap_or("no language")
            );
        }
    }
    match chosen {
        Some(i) => {
            let reading = subs::read_track(&found, i).map_err(|e| e.to_string())?;
            said(&format!("its subtitle {}", found.tracks[i].describe()));
            Ok(Some(reading))
        }
        None if args.transcript == TranscriptFrom::Subtitles => Err(format!(
            "--transcript subtitles: it holds no subtitles read here{}",
            if found.unread.is_empty() {
                String::new()
            } else {
                format!(
                    " ({} of a kind not read: {})",
                    found.unread.len(),
                    found
                        .unread
                        .iter()
                        .map(|u| u.codec.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        )),
        None => Ok(None),
    }
}

/// Whether a recording past one inline request may be uploaded through the
/// provider's Files API: the configured service is the Gemini API (an API
/// key), and `--no-upload` is not given. Read from the configuration, not
/// a reader, so that an answer given with `--tier-results` takes the same
/// path a call would.
fn uploads(cfg: &TierConfig, args: &ConvertArgs) -> bool {
    use crate::config::GeminiAuth;
    !args.no_upload
        && matches!(
            cfg.config.gemini_auth(),
            Ok(GeminiAuth::ApiKeyFile(_) | GeminiAuth::ApiKeyEnv)
        )
}

/// Whether a recording is one the Files API takes and one call reads: the
/// file 2 GB at most, its duration within what one request reads, whatever
/// its size.
fn upload_fits(r: &Recording<'_>, options: fluree_doc_media::Options) -> bool {
    r.whole.is_some_and(|(data, probe)| {
        data.len() as u64 <= crate::escalate::MAX_UPLOAD_BYTES
            && fluree_doc_media::request(probe, &options.with_max_request_bytes(u64::MAX)).is_ok()
    })
}

/// The bounds a recording read in parts is cut to: each part's request,
/// and `--max-part-seconds`.
pub(super) fn split_options(
    r: &Recording<'_>,
    args: &ConvertArgs,
    options: fluree_doc_media::Options,
) -> fluree_doc_media::SplitOptions {
    fluree_doc_media::SplitOptions::default()
        .with_request(options)
        .with_audio_track(r.track)
        .with_max_part_ms(args.max_part_seconds.map(|s| s.saturating_mul(1000)))
}

/// A recording past one inline request read by one call all the same: the
/// file uploaded through the Gemini API's Files API, read by its URI, then
/// deleted (`MediaReader::answer_uploaded`); or answered from
/// `<stem>_media.json` in `--tier-results`, as a recording sent inline is.
/// Its duration is bounded as one sent inline is.
fn convert_uploaded(
    r: &Recording<'_>,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    options: fluree_doc_media::Options,
    by: &ReadBy<'_>,
    quiet: bool,
) -> Result<Rendered, String> {
    let stem = src.stem;
    let (data, probe) = r
        .whole
        .ok_or("it cannot be sent whole with one sound track")?;
    // The request as if inline, its size the Files API's to bound.
    let request = fluree_doc_media::request(probe, &options.with_max_request_bytes(u64::MAX))
        .map_err(|e| e.to_string())?;
    let (answer, model) = match by.model()? {
        Answer::File(dir) => {
            let path = dir.join(format!("{stem}_media.json"));
            let answer =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            (answer, None)
        }
        Answer::Call(provider) => {
            let reader = crate::escalate::MediaReader::open(provider)?;
            if !quiet {
                say!(
                    "note: {stem}: uploading {} of {} ({}, {:.1} MB) through the Gemini API's \
                     Files API, past the {:.0} MB one request takes inline, to read with {}, some \
                     {} input tokens at most; the file is deleted once read",
                    clock(request.duration_ms),
                    if request.on_screen { "video" } else { "audio" },
                    request.mime,
                    data.len() as f64 / 1e6,
                    options.max_request_bytes as f64 / 1e6,
                    cfg.config.model(),
                    request.estimated_input_tokens
                );
            }
            let (answer, undeleted) = reader.answer_uploaded(data, &request);
            // Said with --quiet too: it is no progress, but where a
            // recording someone may want nowhere else still is.
            if let Some(why) = undeleted {
                say!(
                    "warning: {stem}: the file uploaded could not be deleted ({why}); the \
                     provider deletes it after 48 hours"
                );
            }
            let answer = answer.map_err(|e| format!("the model gave no reading: {e}"))?;
            if cfg.verbose {
                say!("{stem}: {}", reader.usage());
            }
            (answer, Some(cfg.config.model().to_string()))
        }
    };
    let reading = fluree_doc_media::place(probe, &request, &answer, model.as_deref())
        .map_err(|e| e.to_string())?;
    Ok(heard(
        reading.elements,
        reading.notes,
        by.subtitles(),
        src,
        args,
        quiet,
    ))
}

/// A video read in segments (`fluree_doc_media::segment`): cut at its
/// keyframes, each segment a video of its own, picture and sound, sent
/// whole by one call or answered by `<stem>_media_<k>.json` in
/// `--tier-results`, the answers put back on one timeline. A video that
/// cannot be cut so (its container, its codecs, keyframes further apart
/// than a segment holds) is said why, and read another way: uploaded where
/// it fits one request's duration and the Files API is there, else its
/// sound in parts and its frames (`convert_split`).
fn convert_segments(
    r: &Recording<'_>,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    options: fluree_doc_media::Options,
    by: &ReadBy<'_>,
    quiet: bool,
) -> Result<Rendered, String> {
    let stem = src.stem;
    if !r.probe.has_video() {
        return convert_split(r, src, cfg, args, options, by, quiet);
    }
    // Whether a model can be had is said before anything is cut.
    by.model()?;
    match fluree_doc_media::segment(r.data, &split_options(r, args, options)) {
        Ok(split) => convert_parts(split, r.cut_short, src, cfg, args, options, by, quiet),
        Err(e @ fluree_doc_media::MediaError::NotSegmented { .. }) => {
            let upload = args.split.is_none() && upload_fits(r, options) && uploads(cfg, args);
            if !quiet {
                say!(
                    "note: {stem}: {e}; {}",
                    if upload {
                        "uploaded whole instead"
                    } else {
                        "its sound and its frames are read apart instead"
                    }
                );
            }
            if upload {
                convert_uploaded(r, src, cfg, args, options, by, quiet)
            } else {
                convert_split(r, src, cfg, args, options, by, quiet)
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

/// A recording read in parts (`fluree_doc_media::split`): its sound cut
/// into parts each one request takes inline, and a video's frames, kept at
/// its changes of picture, read as a document's pictures are (OCR, or
/// `<stem>_m<n>.json` in `--tier-results`), what they show placed after
/// each frame's figure at its time.
///
/// A frame's description is not asked for here: a frame is a placed
/// picture (`fluree_doc_media::Split::media`), and describing placed
/// pictures is a request of its own, which this path does not make yet.
fn convert_split(
    r: &Recording<'_>,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    options: fluree_doc_media::Options,
    by: &ReadBy<'_>,
    quiet: bool,
) -> Result<Rendered, String> {
    // Come to from another way of reading it: one asked for is said so
    // already (`flag_notes`).
    let shots = args.describe_shots && r.probe.has_video() && args.split != Some(SplitHow::Frames);
    if shots && !quiet {
        say!(
            "note: {}: --describe-shots: no shot is described, its frames are read apart",
            src.stem
        );
    }
    // Whether its sound can be read is said before the video is decoded;
    // its speech read from its subtitles, its sound is not sent.
    if r.probe.has_audio() && options.speech {
        by.model()?;
    }
    let ffmpeg = cfg.config.media.ffmpeg();
    not_taken_note(cfg, quiet);
    let decoder = fluree_doc_media::Decoder {
        ffmpeg: ffmpeg.as_ref(),
        path: r.file,
    };
    let split =
        match fluree_doc_media::split_with(r.data, &split_options(r, args, options), &decoder) {
            Ok(split) => split,
            // Its speech read from its subtitles and none of its frames
            // decoded: what it says is kept, and the picture said not read.
            Err(e @ fluree_doc_media::MediaError::NotSendable { .. })
                if by.subtitles().is_some() =>
            {
                if !quiet {
                    say!(
                        "warning: {}: its picture is not read ({e}); its speech is read from its \
                     subtitles alone",
                        src.stem
                    );
                }
                let notes = fluree_doc_model::Notes {
                    warnings: vec![super::screen::not_read()],
                    ..Default::default()
                };
                return Ok(heard(Vec::new(), notes, by.subtitles(), src, args, quiet));
            }
            Err(e) => return Err(e.to_string()),
        };
    convert_parts(split, r.cut_short, src, cfg, args, options, by, quiet)
}

/// The parts of a recording cut (its sound's, or its segments), each read
/// by the configured model or from `<stem>_media_<k>.json` (`k` from 1) in
/// `--tier-results`, the answers put back on one timeline; its frames, if
/// any, read as pictures.
#[allow(clippy::too_many_arguments)]
fn convert_parts(
    split: fluree_doc_media::Split,
    cut_short: bool,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    options: fluree_doc_media::Options,
    by: &ReadBy<'_>,
    quiet: bool,
) -> Result<Rendered, String> {
    use fluree_doc_media::Model;
    let stem = src.stem;
    if !quiet {
        split_notes(stem, &split, options.speech, cut_short);
    }
    let what = match split.cut {
        fluree_doc_media::Cut::Segments => "segment",
        _ => "part",
    };
    // Parts of its sound alone hold nothing to ask for where its speech is
    // read from its subtitles: its frames are what is read of its picture.
    let sent = options.speech || split.cut == fluree_doc_media::Cut::Segments;
    let requests = if sent {
        split.requests(&options).map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    let mut answers: Vec<Result<String, String>> = Vec::with_capacity(requests.len());
    let mut model = None;
    if sent && !split.parts.is_empty() {
        match by.model()? {
            Answer::File(dir) => {
                for k in 1..=split.parts.len() {
                    let path = dir.join(format!("{stem}_media_{k}.json"));
                    answers.push(
                        std::fs::read_to_string(&path)
                            .map_err(|e| format!("{}: {e}", path.display())),
                    );
                }
            }
            Answer::Call(provider) => {
                let reader = crate::escalate::MediaReader::open(provider)?;
                let n = split.parts.len();
                for (k, (part, request)) in split.parts.iter().zip(&requests).enumerate() {
                    // Said before each call: each is paid for.
                    if !quiet {
                        say!(
                            "note: {stem}: sending {what} {} of {n}, {} from {} ({}, {:.1} MB), to {}, \
                             some {} input tokens at most",
                            k + 1,
                            clock(request.duration_ms),
                            clock(part.offset_ms),
                            request.mime,
                            request.request_bytes as f64 / 1e6,
                            cfg.config.model(),
                            request.estimated_input_tokens
                        );
                    }
                    answers.push(reader.answer(&part.bytes, request));
                }
                if cfg.verbose {
                    say!("{stem}: {}", reader.usage());
                }
                model = Some(cfg.config.model().to_string());
            }
        }
    }
    if !quiet {
        for (k, (a, part)) in answers.iter().zip(&split.parts).enumerate() {
            if let Err(e) = a {
                say!(
                    "warning: {stem}: {what} {}, {} from {}, was not read: {e}",
                    k + 1,
                    clock(part.duration_ms),
                    clock(part.offset_ms)
                );
            }
        }
    }
    let reading = split
        .place(&requests, &answers, model.as_deref())
        .map_err(|e| format!("no part of the recording was read: {e}"))?;
    let mut elements = reading.elements;
    let mut notes = reading.notes;
    // Frames were looked for, and none is there to read.
    if split.frames_left_out.is_some() {
        notes.warnings.push(super::screen::not_read());
    }
    if !split.frames.is_empty() {
        let mut budget = fluree_doc_model::budget::Budget::default();
        let images = Images {
            quiet,
            ..Images::of_frames(stem, cfg, by)
        };
        let media = read_frames(&images, &split, split.media(), &mut budget);
        fluree_doc_image::place_after_figures(&mut elements, media.read);
        fluree_doc_media::time_frame_readings(&mut elements);
        elements = fluree_doc_media::merge_screen_text(elements, &split.frames, true);
        // Each was read by nothing: one that shows no text was looked at.
        let unread = media.unread.iter().filter(|u| u.reason != "NotTexty");
        if unread.count() == split.frames.len() {
            notes.warnings.push(super::screen::not_read());
        }
        notes.unread_images = media.unread;
        notes.ocr = media.ocr;
    }
    Ok(heard(elements, notes, by.subtitles(), src, args, quiet))
}

/// Says, where a recording is decoded, that the ffmpeg a folder's config
/// names is not the one run.
fn not_taken_note(cfg: &TierConfig, quiet: bool) {
    if let Some(why) = cfg.config.media.not_taken().filter(|_| !quiet) {
        say!("note: {why}");
    }
}

/// What cutting a recording came to, on stderr: its parts, its frames, and
/// why either is missing.
fn split_notes(stem: &str, s: &fluree_doc_media::Split, speech: bool, cut_short: bool) {
    if s.cut == fluree_doc_media::Cut::Segments {
        say!(
            "note: {stem}: cut at its keyframes into {} segment(s), each sent whole, picture and \
             sound, nothing decoded",
            s.parts.len()
        );
        return;
    }
    let r = &s.frame_report;
    say!(
        "note: {stem}: read in parts: {} part(s) of sound, {} frame(s) kept{}",
        s.parts.len(),
        s.frames.len(),
        r.decoder
            .as_deref()
            .map_or(String::new(), |d| format!(" ({d})"))
    );
    if let Some(d) = &s.sound_decoder {
        say!("note: {stem}: its sound is decoded by {d}, and sent as FLAC");
    }
    match &s.audio_left_out {
        // Its speech read from its subtitles: its sound is left out on
        // purpose.
        Some(_) if !speech => {
            say!("note: {stem}: its sound is not sent: its speech is read from its subtitles")
        }
        Some(why) => say!("warning: {stem}: its sound is not read: {why}"),
        None => {}
    }
    if let Some(why) = &s.frames_left_out {
        say!("warning: {stem}: its pictures are not read: {why}");
    }
    frame_notes(stem, s, cut_short);
}

/// What decoding a video's frames met, on stderr; of a file `cut_short`,
/// said already, not what ffmpeg meets at its end, but what went wrong
/// before it: damage, or ffmpeg failing or stopped.
pub(super) fn frame_notes(stem: &str, s: &fluree_doc_media::Split, cut_short: bool) {
    let r = &s.frame_report;
    if cut_short && r.errors_inside > 0 {
        say!(
            "warning: {stem}: its pictures are damaged before that too: {} error(s) decoding them",
            r.errors_inside
        );
    }
    if !s.frames.is_empty() {
        let why = r.error.as_deref().unwrap_or("");
        if r.cut_short && (r.cut_inside || !cut_short) {
            say!(
                "warning: {stem}: no frame is kept past {}: {why}",
                clock(s.frames.last().map_or(0, |f| f.time_ms))
            );
        } else if r.decode_errors > 0 && !cut_short {
            say!(
                "warning: {stem}: its pictures are damaged: {} error(s) decoding them, the last: \
                 {why}",
                r.decode_errors
            );
        }
    }
    if let Some(at) = r.stopped_at_ms {
        say!(
            "warning: {stem}: no frame is kept from {} on: past the most kept of one video",
            clock(at)
        );
    }
}

/// What a note on a recording's reading means.
fn media_warning(w: &fluree_doc_model::ParseWarning) -> String {
    use fluree_doc_media as m;
    let (kind, count) = (w.kind.as_str(), w.count);
    let what = match kind {
        m::subtitles::SPEECH_LANGUAGE_UNKNOWN => {
            "the speech's language is not declared, so its subtitles may be a translation: \
             --audio-language LANG says it"
        }
        m::subtitles::PARTIAL_SUBTITLES => {
            "its subtitles cover less than 2 % of it, so they may hold only part of its speech: \
             --transcript model has the model read it"
        }
        m::INVALID_ENTRY => "malformed entries of the model's answer, dropped",
        m::INVALID_TIME => "entries whose time does not parse, dropped",
        m::END_BEFORE_START => "entries ending before they start, dropped",
        m::PAST_DURATION => "entries starting after the recording ends, dropped",
        m::CLAMPED_TO_DURATION => "entries running past the recording's end, cut at it",
        m::EMPTY_TEXT => "entries holding no text, dropped",
        m::ENTRY_TOO_LONG => "entries holding more text than one turn can, dropped",
        m::PAST_ENTRY_LIMIT => "entries past the most an answer is read to, dropped",
        m::NOT_ASKED => "entries of a list not asked for, dropped",
        m::REPEATED_KEY => "entries stating a field twice, dropped",
        m::OVERLAPPING_SPEECH => "turns over another speaker's, kept: people talk over each other",
        PICTURE_NOT_READ => {
            "the text its picture shows is not read: --on-screen reads it, with OCR (--mode ocr, \
             with its assets)"
        }
        m::PART_NOT_READ => "parts of the recording the model gave no reading of, left out",
        _ => "entries noted",
    };
    match w.time {
        Some(t) => format!(
            "{kind} ({count}, from {} to {}): {what}",
            clock(t.start_ms),
            clock(t.end_ms)
        ),
        None => format!("{kind} ({count}): {what}"),
    }
}

/// What tells a file from any other whatever path names it, for the
/// reading plan found in a directory scanned: its device and inode on Unix,
/// where a hard link is one more name of the same file; elsewhere its
/// canonical path, which tells a link, not a hard link.
#[derive(Debug, PartialEq, Eq)]
struct FileIdentity {
    #[cfg(unix)]
    id: (u64, u64),
    #[cfg(not(unix))]
    id: PathBuf,
}

impl FileIdentity {
    /// The file at `path`, followed through links; none where it cannot be
    /// read.
    fn of(path: &Path) -> Option<Self> {
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::metadata(path).ok()?;
            (meta.dev(), meta.ino())
        };
        #[cfg(not(unix))]
        let id = std::fs::canonicalize(path).ok()?;
        Some(Self { id })
    }
}

/// Where [`read_source`] sends a file of `kind` that is no transcript,
/// message, picture or XPS document ([`dispatch`]).
pub(crate) enum Dispatched {
    /// Read by the PDF reader, with no plan, before a record was looked for.
    Pdf(Box<PdfRead>),
    /// To [`fluree_doc_read::route`]'s reader, with the file's bytes.
    Route(Route, Vec<u8>),
    /// Refused by the PDF reader, with no plan, past one of its limits:
    /// its message, as `convert` said it before it read records.
    Refused(String),
}

/// Where [`read_source`] sends the file at `path` holding `data`, of
/// `kind`, with a reading plan given or not (`planned`): the reader
/// [`fluree_doc_read::route`] names.
///
/// With no plan, a file `convert` read before it read records is read the
/// same way. [`fluree_doc_read::route`] names a record there only for a file sent
/// to the PDF reader, by its name or by default, and that reader is given
/// it first: what it takes is read as a PDF, and only what it refuses is
/// read as a record. No test of the bytes tells what it salvages (a header
/// after a prefix, a truncated file, objects with no header). What it
/// refuses past one of its limits (pages, memory, work, or a bound of its
/// own) it found to be a PDF, too large: refused as it was before records
/// were, with the flag that raises the limit, not read as a record.
pub(crate) fn dispatch(
    path: &Path,
    data: Vec<u8>,
    kind: Kind,
    planned: bool,
    cfg: &TierConfig,
    args: &ConvertArgs,
) -> Dispatched {
    let route = fluree_doc_read::route(&data, &fluree_doc_read::Hint::named(path), kind, planned);
    if planned || route == Route::Kind {
        return Dispatched::Route(route, data);
    }
    match read_pdf(data, cfg, args) {
        Ok(read) => Dispatched::Pdf(Box::new(read)),
        Err((_, refusal)) if refusal.past_a_limit => Dispatched::Refused(refusal.message),
        Err((data, _)) => Dispatched::Route(route, data),
    }
}

/// The reading plan a `--reading-plan` file holds.
fn reading_plan(path: &Path) -> Result<fluree_doc_record::ReadingPlan, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// A record or a media asset: the fields the plan names as text, in its
/// order, and its tracks read as speech or sections.
///
/// A media asset with no plan is read by the default one (its title, its
/// dates, its caption track). An XML or JSON record has no default: which
/// of its fields are text is the plan's to say.
///
/// One budget for the document, as every reader has
/// (`fluree_doc_model::budget::Budget::default`, the limits `--max-memory`
/// sets): the record is read within it, and its document read from what
/// the record leaves of it.
/// What an input named `.axf` that holds no AXF export is refused with.
const NOT_AN_ASSET: &str = "named as a media asset (.axf) but not one: \
                            an AXF export's root element is AXFRoot";

fn convert_record(
    data: &[u8],
    src: &Source,
    plan: Option<&fluree_doc_record::ReadingPlan>,
    args: &ConvertArgs,
    quiet: bool,
) -> Result<Rendered, String> {
    use fluree_doc_record::{Sniffed, Syntax};
    const NO_PLAN: &str = "an XML or JSON record is read with --reading-plan, \
                           which says which of its fields are text";
    const HTML_FRAGMENT: &str = "this looks like a fragment of an HTML page, not a record: \
                                 a page is read as one from a file named .html";
    let stem = src.stem;
    // Only a media asset has a plan by default: an XML record or a JSON
    // object with none is refused by its head, before it is read. A JSON
    // array is read, and refused for being no record (one object).
    let object = || {
        let text = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
        text.trim_ascii_start().starts_with(b"{")
    };
    // A fragment of a web page on standard input (`<div>…`) opens like an
    // XML record: a plan would read it as one, so the hint is the page's.
    let html_fragment = || {
        fluree_doc_record::root_name(data)
            .is_some_and(|name| fluree_doc_read::is_html_element(&name))
    };
    if plan.is_none() {
        match fluree_doc_record::sniff(data) {
            Some(Sniffed::Record(Syntax::Xml)) if html_fragment() => {
                return Err(HTML_FRAGMENT.into());
            }
            Some(Sniffed::Record(Syntax::Xml)) => return Err(NO_PLAN.into()),
            Some(Sniffed::Record(Syntax::Json)) if object() => return Err(NO_PLAN.into()),
            _ => {}
        }
    }
    let mut budget = fluree_doc_model::budget::Budget::default();
    let record =
        fluree_doc_record::read_within(data, &mut budget).map_err(|e| common::refused(&e))?;
    // A media asset read by the run's plan rather than its own default.
    let planned_asset = plan.is_some() && record.syntax == Syntax::Axf;
    let default;
    let plan = match plan {
        Some(plan) => plan,
        None => {
            default = fluree_doc_record::default_plan(&record).ok_or(NO_PLAN)?;
            &default
        }
    };
    let converted = fluree_doc_record::read_document_within(&record, plan, &mut budget)
        .map_err(|e| common::refused(&e))?;
    drop(record);
    if !quiet {
        for w in &converted.warnings {
            say!("note: {stem}: {w}");
        }
        if converted.elements.is_empty() && planned_asset {
            // One plan reads every input of a run: a record's finds
            // nothing in an asset, which its default plan reads.
            say!(
                "note: {stem}: the reading plan finds no text in this record; \
                 it is the run's --reading-plan, applied to this media asset too: \
                 convert the asset in a run of its own, with no plan for its \
                 default reading or with one of its own"
            );
        } else if converted.elements.is_empty() {
            say!("note: {stem}: the reading plan finds no text in this record");
        }
    }
    let notes = fluree_doc_model::Notes {
        info: converted.info,
        ..Default::default()
    };
    Ok(render(converted.elements, src, args, Vec::new(), &notes))
}

/// An XML file in a document vocabulary, named `.xml` or on standard
/// input, where a record would be looked for: read as the document it is
/// when `convert` has a reader for its vocabulary (XHTML, read as HTML),
/// refused otherwise, saying what it is.
fn convert_xml_document(
    data: &[u8],
    src: &Source,
    vocabulary: fluree_doc_record::Vocabulary,
    args: &ConvertArgs,
) -> Result<Rendered, String> {
    match vocabulary {
        fluree_doc_record::Vocabulary::Xhtml => {
            // In the encoding the record reader told it by, which is the
            // one it sniffed the page in; else as a web page is decoded, by
            // the charset its `<meta>` declares, as an `.html` file is.
            let text = match fluree_doc_record::decode_strict(data) {
                Ok(text) => text,
                Err(_) => fluree_doc_html::decode(data),
            };
            let elements = fluree_doc_html::parse(&text)
                .map_err(|e| format!("HTML document too large: {}", common::refused(&e)))?;
            let notes = fluree_doc_model::Notes {
                info: fluree_doc_html::info(&text),
                ..Default::default()
            };
            Ok(render(elements, src, args, Vec::new(), &notes))
        }
        other => Err(format!(
            "{}, which convert has no reader for (and which is no record)",
            other.what()
        )),
    }
}

/// What reads the images a document [`fluree_doc_read::read_with`] reads
/// places in its flow: [`read_media_with`], by the run's configuration.
#[derive(Clone, Copy)]
pub(super) struct Images<'a> {
    stem: &'a str,
    cfg: &'a TierConfig,
    quiet: bool,
    /// What the document sent the configured model before its placed
    /// images, counted against the same limits.
    sent: SentToModel,
    /// Who reads the recording, where they are a video's frames: of their
    /// words, those that are text shown are taken (`fluree_doc_media::legible`),
    /// and a model is sent one only where it may be sent the recording.
    frames: Option<&'a ReadBy<'a>>,
}

impl<'a> Images<'a> {
    /// A document's, none of them sent yet.
    fn of(stem: &'a str, cfg: &'a TierConfig, quiet: bool) -> Self {
        Images {
            stem,
            cfg,
            quiet,
            sent: SentToModel::default(),
            frames: None,
        }
    }

    /// The frames of a video, read as `by` says; what becomes of each not
    /// said.
    pub(super) fn of_frames(stem: &'a str, cfg: &'a TierConfig, by: &'a ReadBy<'a>) -> Self {
        Images {
            frames: Some(by),
            ..Images::of(stem, cfg, true)
        }
    }

    /// Whether an OCR engine reads them, as many at once as it does.
    pub(super) fn engine(&self) -> bool {
        self.cfg.ocr.is_some()
    }
}

/// The frames `media` of `split` read as a document's pictures are.
pub(super) fn read_frames(
    images: &Images<'_>,
    split: &fluree_doc_media::Split,
    media: Vec<fluree_doc_model::Media>,
    budget: &mut fluree_doc_model::budget::Budget,
) -> ImagesRead {
    let bytes = |part: &str| {
        let bytes = split.frame_bytes(part);
        bytes.ok_or_else(|| format!("{part}: no such frame"))
    };
    read_held(images, media, &bytes, budget)
}

/// What a document has sent the configured model: images, against
/// `escalation.max_crops`, and their bytes, against
/// [`MOST_BYTES_SENT_TO_MODEL`]. Both limits are the document's, whatever
/// its images were sent as: an XPS document's pictured pages and its
/// figures' images are counted together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SentToModel {
    images: usize,
    bytes: u64,
}

impl fluree_doc_read::ImagesReader for Images<'_> {
    fn read(
        &mut self,
        media: Vec<fluree_doc_model::Media>,
        head: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        budget: &mut fluree_doc_model::budget::Budget,
    ) -> ImagesRead {
        let read = read_media_with(self, media, head, bytes, budget);
        say_dropped(self.stem, &read.descriptions, self.quiet);
        read
    }
}

/// An email: each message of its thread, and its attachments described.
///
/// An attachment is a document of its own, so it is not in this output.
/// `--attachments DIR` saves the files for converting on their own; without
/// it, the note on stderr says what was left out. An image the body shows
/// is also drawn where it is shown, and its text, read by OCR, placed there.
fn convert_email(
    data: &[u8],
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    plan: Option<&fluree_doc_record::ReadingPlan>,
    quiet: bool,
) -> Result<Rendered, String> {
    let stem = src.stem;
    let mut email = fluree_doc_email::parse(data).map_err(|e| common::refused(&e))?;
    if !email.left_out.is_empty() && !quiet {
        say!("{}", common::not_read(stem, &email.left_out));
    }
    // The images the body shows: a pasted screenshot's text follows its
    // figure, read as a DOCX picture's is, within what the message left of
    // its budget.
    let mut budget = std::mem::take(&mut email.budget);
    let media = read_media(
        stem,
        email.media.clone(),
        &|part| {
            email
                .media_bytes(part)
                .ok_or_else(|| format!("{part}: not in the message"))
        },
        &mut budget,
        cfg,
        quiet,
    );
    say_dropped(stem, &media.descriptions, quiet);
    // An image the body shows, read into the body where it is shown, is
    // converted with the message; any other file is a document of its own,
    // and this output does not hold it. So is an image read with no text in
    // it: the body holds nothing of it.
    // A description is a model's sentence about the image, not its
    // content: an image only described is not converted with the message.
    let read_into_body =
        |els: &[Element]| els.iter().any(|e| e.kind != fluree_doc_model::DESCRIPTION);
    let read: std::collections::HashSet<usize> = email
        .media
        .iter()
        .filter(|m| {
            (media.read.iter()).any(|(figure, els)| *figure == m.figure && read_into_body(els))
        })
        .filter_map(|m| email.media_attachment(m.source.part()?))
        .collect();
    let files: Vec<(&fluree_doc_model::Attachment, &[u8])> = email
        .attachments
        .iter()
        .map(|a| (&a.info, a.bytes.as_slice()))
        .collect();
    let read: Vec<usize> = read.into_iter().collect();
    save_attachments(&files, src, args, &read, "attachment", quiet)?;
    if args.parse_attachments {
        convert_attachments(&email, src, cfg, args, plan, quiet)?;
    }
    let notes = fluree_doc_model::Notes {
        unread_images: media.unread,
        ocr: media.ocr,
        descriptions: media.descriptions,
        ..email.notes()
    };
    let mut elements = email.elements;
    fluree_doc_image::place_after_figures(&mut elements, media.read);
    Ok(render(elements, src, args, Vec::new(), &notes))
}

/// Save the files a document carries (an e-mail's attachments, a PDF's
/// embedded files, `what` names them) under `--attachments DIR`, in the
/// input's own directory; without it, say on stderr what was left out. The
/// files at `read` (images read into the body) were converted with it and
/// are not counted as left out. A carried file's files are not saved: an
/// attached message's are converted by the run that carries it, and of any
/// other's, what is left out is said without asking for a directory the run
/// was given.
fn save_attachments(
    files: &[(&fluree_doc_model::Attachment, &[u8])],
    src: &Source,
    args: &ConvertArgs,
    read: &[usize],
    what: &str,
    quiet: bool,
) -> Result<(), String> {
    let stem = src.stem;
    let count = files.len();
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    match &args.attachments {
        Some(dir) if count > 0 => {
            // The slot, not the stem: two `mail.eml` in one batch would
            // otherwise save their attachments over each other's.
            let dir = dir.join(&src.slot);
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
            let mut taken = std::collections::HashSet::new();
            for (i, (info, bytes)) in files.iter().enumerate() {
                let path = dir.join(file_name(info.filename.as_deref(), i, &mut taken));
                std::fs::write(&path, bytes)
                    .map_err(|e| format!("writing {}: {e}", path.display()))?;
            }
            if !quiet {
                say!(
                    "note: {stem}: {count} {what}{} saved to {}",
                    plural(count),
                    dir.display()
                );
            }
        }
        None if src.carried && what == "attachment" => {}
        None if count > 0 && !quiet => {
            let names: Vec<String> = files
                .iter()
                .enumerate()
                .filter(|(i, _)| !read.contains(i))
                .map(|(_, (info, _))| {
                    info.filename
                        .clone()
                        .unwrap_or_else(|| info.content_type.clone())
                })
                .collect();
            let left = names.len();
            let images = if read.is_empty() {
                String::new()
            } else {
                format!(
                    "; {} inline image{} read into the body",
                    read.len(),
                    plural(read.len())
                )
            };
            let hint = if src.carried {
                "; the files a carried file holds are not saved"
            } else {
                "; pass --attachments DIR to save them"
            };
            if left > 0 {
                say!(
                    "note: {stem}: {left} {what}{} not converted ({}){images}{hint}",
                    plural(left),
                    common::listed(&names, ", ")
                );
            }
        }
        _ => {}
    }
    Ok(())
}

/// Convert the files an e-mail carries, down through attached messages
/// (`fluree_doc_email::parse_attachments`, its default bounds), each into
/// `DIR/<slot>/<sha256>.<format>` beside the saved files: one output per
/// file, by its bytes, however often and under whatever names it was sent.
///
/// Each output is written as it is made, so no more than one is held at a
/// time, and each file is converted within what the message itself leaves
/// of a document's budget ([`attachments_share`]): the message is held
/// while its files are read.
///
/// A file is converted as `convert` would convert it on its own, by its
/// content and the extension of its name, but as a document of its own: the
/// flags naming the e-mail's document (`--doc-iri`, `--base-iri`,
/// `--source-name`) are not its, and it saves no files of its own (the
/// attachments of a message attached are followed here). An image the body
/// shows is converted with the body, not again; another image only when
/// something is configured to read it. An attached record (`.xml`, `.json`)
/// is read by the run's reading plan (`plan`), as a record given on its own.
fn convert_attachments(
    email: &fluree_doc_email::Email,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    plan: Option<&fluree_doc_record::ReadingPlan>,
    quiet: bool,
) -> Result<(), String> {
    use fluree_doc_email::Outcome;
    let Some(dir) = args.attachments.as_ref().map(|d| d.join(&src.slot)) else {
        return Ok(());
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let child_args = ConvertArgs {
        doc_iri: None,
        base_iri: None,
        source_name: None,
        attachments: None,
        parse_attachments: false,
        // The file named is the speech of the input given, not of a
        // recording it carries.
        subtitles: None,
        ..args.clone()
    };
    // A conversion that cannot be written stops the run, as the message's
    // own output would.
    let mut unwritten: Option<String> = None;
    let mut read = |f: &fluree_doc_email::AttachedFile, _depth: usize| {
        if unwritten.is_some() {
            return Some(Err(
                "not converted: an earlier output was not written".to_string()
            ));
        }
        let out = convert_carried(f, cfg, &child_args, plan, None, quiet)?;
        Some(out.and_then(|out| {
            let path = dir.join(format!("{}.{}", f.info.sha256, ext(args.format)));
            out.write_file(&path).map_err(|e| {
                let e = format!("writing {}: {e}", path.display());
                unwritten = Some(e.clone());
                e
            })
        }))
    };
    let children = walk_carried(email, &mut read);
    if let Some(e) = unwritten {
        return Err(e);
    }
    let mut converted = 0usize;
    let mut left: Vec<String> = Vec::new();
    for c in &children {
        let name = c
            .info
            .filename
            .clone()
            .unwrap_or_else(|| c.info.content_type.clone());
        match &c.outcome {
            Outcome::Read(()) => converted += 1,
            Outcome::NoReader => left.push(format!("{name}: no reader")),
            Outcome::Failed(e) => left.push(format!("{name}: {e}")),
            Outcome::Skipped(why) => left.push(format!("{name}: {why}")),
        }
    }
    if !quiet && !children.is_empty() {
        let tail = if left.is_empty() {
            String::new()
        } else {
            format!("; not converted: {}", common::listed(&left, "; "))
        };
        say!(
            "note: {}: {converted} of {} attached file(s) converted to {}{tail}",
            src.stem,
            children.len(),
            dir.display()
        );
    }
    Ok(())
}

/// Walk the files `email` carries with `read`, as `--parse-attachments`
/// does (`fluree_doc_email::parse_attachments`, its default bounds),
/// within what the message leaves of the budget ([`attachments_share`]):
/// each file, and each attached message the walk opens to follow its
/// files, is read within that share, not on a budget of its own beside
/// the message it came in.
pub(crate) fn walk_carried<T>(
    email: &fluree_doc_email::Email,
    read: &mut fluree_doc_email::ReadAttachment<'_, T>,
) -> Vec<fluree_doc_email::Child<T>> {
    fluree_doc_model::budget::within(attachments_share(email), || {
        fluree_doc_email::parse_attachments(email, &Default::default(), read)
    })
}

/// The memory each file an e-mail carries may be converted within: a
/// document's budget less what the message holds while they are read, its
/// elements and their text at their costs, and its files' bytes, each held
/// by the message and by the walk over them, at a part's two bytes a byte.
/// Nothing where the message alone spends the whole budget.
fn attachments_share(email: &fluree_doc_email::Email) -> u64 {
    let mut held = fluree_doc_model::budget::Budget::default();
    let spent = (|| {
        held.spend_elements(email.elements.len() as u64)?;
        for e in &email.elements {
            held.spend_text(&e.text)?;
        }
        let files: usize = email.attachments.iter().map(|a| a.bytes.len()).sum();
        held.spend_bytes(files as u64)
    })();
    match spent {
        Ok(()) => held.memory_left(),
        Err(_) => 0,
    }
}

/// Convert a file an e-mail carries, as `--parse-attachments` does (within
/// what [`walk_carried`] leaves it), with
/// `args` for a child (no attachments of its own saved), the run's reading
/// plan `plan` for an attached record, its pages `pages`;
/// `None` where no reader takes it: a format with none, or an image no
/// tier is configured to read and none asked to be described (a signature's logo, drawn in the body, never).
pub(crate) fn convert_carried(
    f: &fluree_doc_email::AttachedFile,
    cfg: &TierConfig,
    args: &ConvertArgs,
    plan: Option<&fluree_doc_record::ReadingPlan>,
    pages: Option<&[usize]>,
    quiet: bool,
) -> Option<Result<Rendered, String>> {
    let readable_images = cfg.ocr.is_some()
        || cfg.ocr_words.is_some()
        || cfg.tier_results.is_some()
        || cfg.escalate
        || cfg.describe.is_some();
    let name = f
        .info
        .filename
        .clone()
        .unwrap_or_else(|| f.info.sha256.clone());
    let path = Path::new(&name);
    match common::input_kind(path, &f.bytes) {
        Kind::Unsupported => return None,
        Kind::Image if f.info.inline || !readable_images => return None,
        // A recording is read from its subtitle track where it has one the
        // rule takes, else by a model, called or read from a file: with
        // neither, its conversion says why (`convert_media`), and it is
        // said as one left out.
        _ => {}
    }
    let child = Source {
        stem: common::stem_of(path),
        slot: f.info.sha256.clone(),
        named: true,
        name: Some(name.clone()),
        sha256: f.info.sha256.clone(),
        carried: true,
        path: None,
    };
    Some(convert_source(
        path,
        f.bytes.clone(),
        &child,
        cfg,
        args,
        plan,
        pages,
        quiet,
    ))
}

/// A safe, unique file name for an attachment: its own name with any path
/// taken off, or a numbered stand-in, and unique within its email.
///
/// A name is the sender's bytes: a control character (a NUL, which no file
/// system takes, a line break) is written `_`, and a name is cut to
/// [`MAX_FILE_NAME_BYTES`], its extension kept, so that one file's name
/// cannot fail the whole input when it is saved.
///
/// A name of the form `--parse-attachments` writes a conversion under
/// (`<sha256>.<format>`, beside the saved files) is the sender's to choose,
/// and would pass a file of theirs off as another's conversion: it is saved
/// with a `_` before it, which no conversion's name has.
fn file_name(
    name: Option<&str>,
    index: usize,
    taken: &mut std::collections::HashSet<String>,
) -> String {
    let base = name
        .and_then(|n| n.rsplit(['/', '\\']).next())
        .map(|n| {
            let n: String = n
                .chars()
                .map(|c| if c.is_control() { '_' } else { c })
                .collect();
            shortened(n.trim().trim_start_matches('.'))
        })
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("attachment-{}", index + 1));
    let base = if names_a_conversion(&base) {
        format!("_{base}")
    } else {
        base
    };
    let mut candidate = base.clone();
    let mut n = 2;
    while !taken.insert(candidate.clone()) {
        candidate = match base.rsplit_once('.') {
            Some((stem, ext)) => format!("{stem} ({n}).{ext}"),
            None => format!("{base} ({n})"),
        };
        n += 1;
    }
    candidate
}

/// The most bytes of an attachment's name kept: most file systems take 255,
/// and a name made unique (`name (2).pdf`) is a few bytes longer.
const MAX_FILE_NAME_BYTES: usize = 200;

/// `name`, at most [`MAX_FILE_NAME_BYTES`] of it, cut on a character and
/// keeping a short extension (`.pdf`).
fn shortened(name: &str) -> String {
    if name.len() <= MAX_FILE_NAME_BYTES {
        return name.to_string();
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e)
        .filter(|e| !e.is_empty() && e.len() <= 16)
        .map_or(String::new(), |e| format!(".{e}"));
    let mut stem = String::new();
    for c in name.chars() {
        if stem.len() + c.len_utf8() + ext.len() > MAX_FILE_NAME_BYTES {
            break;
        }
        stem.push(c);
    }
    stem + &ext
}

/// Whether `name` is one a conversion's output could take: 64 hexadecimal
/// digits, in either case (a file system may not tell them apart), alone or
/// before a `.`.
fn names_a_conversion(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() >= 64
        && b[..64].iter().all(u8::is_ascii_hexdigit)
        && matches!(b.get(64), None | Some(b'.'))
}

/// A bare image: one page of pixels, read by an OCR engine or a model.
///
/// With an OCR engine (`--ocr`), or the words one wrote (`--ocr-words`,
/// `<stem>_p0_full.json` or `<stem>.json`), its words are laid out like a
/// scanned page's. Otherwise, or where OCR read nothing, only the deep reader
/// can read it.
///
/// Every other source has a deterministic reading to fall back on. This one
/// has none, so with no reader configured the honest output is nothing — and
/// saying so matters more here than anywhere else, because an empty document
/// is otherwise indistinguishable from a blank image.
///
/// With `--describe-images`, a picture that is not text (a photograph, a
/// chart, even with labels in it) is also described, after whatever was read
/// in it.
fn convert_image(
    data: Vec<u8>,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    quiet: bool,
) -> Result<Rendered, String> {
    // Prepared before it is read, so the image is decoded for it and
    // dropped before OCR decodes it again: one decoded copy at a time.
    // Whether it is described is decided once it is read: by what OCR read
    // in it where OCR read it, else by the lines probe.
    let prepared = cfg
        .describe
        .as_ref()
        .map(|_| fluree_doc_image::describe::sendable_encoded(&data));
    let mut out = read_image(&data, src, cfg, args, quiet)?;
    drop(data);
    let request = prepared.zip(cfg.describe.as_ref()).map(|(p, o)| {
        p.and_then(|p| fluree_doc_image::describe::image_request(p, out.ocr_evidence.as_ref(), o))
    });
    match request {
        Some(Ok(request)) => {
            let described = crate::escalate::describe::describe(
                src.stem,
                vec![request],
                &cfg.config,
                cfg.verbose,
                quiet,
            );
            fluree_doc_image::describe::place(&mut out.elements, described.elements);
            out.notes.descriptions = described.readings;
            say_dropped(src.stem, &out.notes.descriptions, quiet);
        }
        Some(Err(why)) => report_declined(src.stem, &[("p0_full".into(), why)], cfg.verbose, quiet),
        None => {}
    }
    Ok(render(out.elements, src, args, out.sizes, &out.notes))
}

/// What reading a bare image made, to be rendered once it is described.
struct ImageOut {
    elements: Vec<Element>,
    sizes: Vec<fluree_doc_model::PageSize>,
    notes: fluree_doc_model::Notes,
    /// What OCR's reading of it holds, where OCR read it, whatever read it
    /// after: what the description decision weighs (`--describe-images`).
    ocr_evidence: Option<fluree_doc_image::describe::OcrEvidence>,
}

/// A bare image read: by OCR, from words written for it, by a model's
/// reading someone already has or the configured model, as a scanned PDF
/// page is; its warnings said.
fn read_image(
    data: &[u8],
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    quiet: bool,
) -> Result<ImageOut, String> {
    let stem = src.stem;
    let format = fluree_doc_pdf::image::Format::sniff(data).ok_or("not a recognised image")?;
    // Upright: a phone photo's page is the size the reader sees it at, as
    // OCR's is. Only the header is read.
    let header = fluree_doc_image::header(data).ok();
    let pages = header.map_or(1, |h| h.pages);
    if pages > 1 && !quiet {
        say!("warning: {stem}: only the first of its {pages} pages is read");
    }
    if !quiet && fluree_doc_image::is_animated_gif(data) {
        say!("warning: {stem}: only the first frame of an animated GIF is read");
    }
    // A model may read what OCR leaves unread, as on a scanned PDF page.
    let model_after = cfg.escalate && cfg.tier_results.is_none();
    // What OCR made of it when it took no word: kept should the model fail,
    // and its reading, empty, listed should the model read nothing either.
    let mut ocr_read = None;
    if cfg.ocr.is_some() || cfg.ocr_words.is_some() {
        match ocr_image(data, header, src, cfg, quiet) {
            // Whatever OCR's confidence in the words it took: it is reported
            // (`doc:ocrReadings`), not a reason to send the image to a model.
            // Whether a model reads an image OCR read is the run's to say.
            Ok(read) if read.read_something || !model_after => {
                return Ok(image_ocr_out(read, src, args, quiet));
            }
            Ok(read) => {
                if !quiet {
                    say!("note: {stem}: OCR read nothing; the configured model reads it");
                }
                ocr_read = Some(read);
            }
            Err(e) if model_after => {
                if !quiet {
                    say!("warning: {stem}: {e}; the configured model reads it");
                }
            }
            Err(e) => return Err(e),
        }
    }
    // What OCR read, however little, for the description decision.
    let ocr_evidence = ocr_read.as_ref().and_then(|r| r.ocr_evidence);
    let (w, h) = header
        .map(|h| (h.width, h.height))
        .or_else(|| fluree_doc_pdf::image::dimensions(data))
        .filter(|&(w, h)| w > 0 && h > 0)
        .ok_or_else(|| format!("{} header declares no usable size", format.mime()))?;
    let mut doc = fluree_doc_pdf::image::page_of(w, h, false);
    let sizes: Vec<fluree_doc_model::PageSize> = doc
        .pages
        .iter()
        .map(|p| fluree_doc_model::PageSize {
            index: p.index,
            width: p.width,
            height: p.height,
            folio: None,
        })
        .collect();
    let mut elements: Vec<Element> = Vec::new();
    let page = "p0_full";
    let readings = match image_readings(stem, page, data, cfg, cfg.escalate) {
        Ok(readings) => readings,
        // OCR read it and took no word: the model failing leaves that
        // reading, as it leaves a placed picture's, not the conversion
        // failed. Where OCR had no reading of it (no words written for it),
        // the model was its only reader, and its failure the conversion's.
        Err(e) => match ocr_read {
            Some(read) if read.readings > 0 => {
                if !quiet {
                    say!("warning: {stem}: the configured model could not read it: {e}");
                }
                return Ok(image_ocr_out(read, src, args, quiet));
            }
            _ => return Err(e),
        },
    };
    if let Some(readings) = readings {
        // One synthetic element for the splice to replace, so the image
        // travels the same page-tier path a scanned PDF page does.
        elements.push(Element {
            bbox: Some(doc.pages[0].images[0].bbox),
            ..Element::new("doco:Paragraph", String::new(), "rust", "layout")
        });
        // No line of OCR's to check the model's reading against: the model
        // reads an image OCR took no word in.
        splice_image_reading(&mut elements, stem, page, readings.as_ref(), &[]);
        // The tables of the reading, their copies spent as a PDF's are.
        fluree_doc_pdf::spend_table_copies(
            &mut doc,
            &mut elements,
            &mut fluree_doc_pdf::PageBudget::default(),
        )
        .map_err(|e| format!("image too large: {}", common::refused(&e)))?;
    }
    // An image nothing read is listed unread, so the output says so too. A
    // reading of the whole image read it, however short.
    let mut unread = if elements.is_empty() {
        fluree_doc_pdf::unread_pages(&doc, &elements)
    } else {
        Vec::new()
    };
    unread.extend(later_pages(pages));
    let mut notes = fluree_doc_model::Notes {
        unread,
        ..Default::default()
    };
    // The model read nothing either: OCR's reading, which took no word, is
    // still the image's, as an empty reading of a PDF page is.
    if let Some(read) = ocr_read.filter(|_| elements.is_empty()) {
        warn_listed_scores(read.scores, &read.notes.ocr, quiet);
        notes.ocr = read.notes.ocr;
    }
    // Warned about as a PDF's page nothing read is, with what could read it.
    if !quiet {
        if let Some(note) = notes.summary() {
            say!("warning: {stem}: {note}");
        }
        if elements.is_empty() {
            say!(
                "note: {stem}: {}",
                if cfg.tier_results.is_some() {
                    "--tier-results holds no reading of it (`<stem>_p0_full.json`)"
                } else if cfg.escalate {
                    "the configured model returned nothing for it"
                } else {
                    "read it with --mode ocr --models DIR on this machine, --mode vlm with a \
                     model reader (`fdoc config gemini`), or readings from --ocr-words or --tier-results"
                }
            );
        }
    }
    past_limits(stem, &notes, args.format, quiet);
    Ok(ImageOut {
        elements,
        sizes,
        notes,
        ocr_evidence,
    })
}

/// The model readings of an image read whole, as a page: a reading someone
/// already has (`--tier-results`, `<stem>_<crop>.json`), else, where `live`
/// allows it, the configured reader, as for a scanned PDF page. `None` where
/// neither has one to give. The image's bytes are sent only to a live
/// reader.
fn image_readings(
    stem: &str,
    crop: &str,
    image: &[u8],
    cfg: &TierConfig,
    live: bool,
) -> Result<Option<Box<dyn fluree_doc_pdf::arbiter::TierBackend>>, String> {
    if let Some(dir) = cfg.tier_results.as_deref() {
        return Ok(Some(Box::new(
            fluree_doc_pdf::arbiter::FixtureBackend::new(dir.to_path_buf()),
        )));
    }
    if !live {
        return Ok(None);
    }
    // The image is the document: the GIF or BMP made a PNG to be sent is
    // charged to a budget of its own.
    let readings = crate::escalate::read_image(
        std::path::Path::new(stem),
        crop,
        image,
        &mut fluree_doc_model::budget::Budget::default(),
        &cfg.config,
        cfg.verbose,
    )?;
    Ok((!readings.is_empty()).then(|| Box::new(readings) as Box<_>))
}

/// Splice the reading of an image read whole (`crop`: `p0_full` for a bare
/// image, `m<n>` for a placed one) over `elements`, what was read of it
/// before (a synthetic page element, or what OCR read), as a scanned PDF
/// page's reading replaces the page: unless it lost most of `lines`, the
/// words already read. Returns whether the reading was taken. A placed
/// image's headings are the screen's, not the document's: read as
/// paragraphs ([`common::screen_blocks`]), as OCR's are; a bare image's are
/// its own.
fn splice_image_reading(
    elements: &mut Vec<Element>,
    stem: &str,
    crop: &str,
    readings: &dyn fluree_doc_pdf::arbiter::TierBackend,
    lines: &[String],
) -> bool {
    /// A reading of `crop`, served as the whole page it stands for.
    struct AsPage<'a> {
        inner: &'a dyn fluree_doc_pdf::arbiter::TierBackend,
        crop: &'a str,
    }
    impl fluree_doc_pdf::arbiter::TierBackend for AsPage<'_> {
        fn read(&self, stem: &str, crop: &str) -> Option<Vec<fluree_doc_pdf::arbiter::Block>> {
            let blocks = (crop == "p0_full")
                .then(|| self.inner.read(stem, self.crop))
                .flatten()?;
            Some(if self.crop == "p0_full" {
                blocks
            } else {
                common::screen_blocks(blocks)
            })
        }
    }
    let page = AsPage {
        inner: readings,
        crop,
    };
    fluree_doc_pdf::arbiter::splice_with_page(elements, stem, &page, None, &[lines.to_vec()]);
    elements.retain(|e| !e.text.trim().is_empty());
    elements.iter().any(|e| e.evidence == "page-tier")
}

/// Read the images a document places in its flow, each once however many
/// figures draw it ([`fluree_doc_model::read_pictures`]), within what one
/// document may have read ([`fluree_doc_model::Allowance::DOCUMENT`]), each
/// by the rules a bare image is read by: OCR, with the engine or from the
/// words one wrote (`<stem>_m<n>.json` under `--ocr-words`, named by the
/// first figure drawing it); a model's reading someone already has
/// (`<stem>_m<n>.json` under `--tier-results`), which replaces what OCR read
/// as it replaces a scanned page's; else the configured model, for an image
/// OCR did not read any text in that a call is worth ([`declined_by_model`]:
/// its header read, over a floor of pixels, taken for text by the pixel
/// probe), within the document's `escalation.max_crops` and the bytes one
/// document sends, counting what the document sent it before
/// ([`Images::sent`]): the images it reads are sent together, through one
/// reader, as a document's crops are.
/// A video's frame ([`TierConfig::frames`]) OCR found no word at all in is
/// not sent either, whatever the probe makes of it.
/// The probe gates the model's call alone, as it is billed and sends the
/// image off the machine: what OCR reads and a reading supplied are taken
/// whatever it makes of the image. What was read is placed after each
/// figure drawing the image. An image nothing read is listed, with why
/// ([`fluree_doc_model::UnreadImage::reason`]), once for each figure drawing
/// it, for the output to say so, and counted in one note, unless no engine
/// decodes its format, it is under the floor a model is sent or it is not
/// taken for text (`UnsupportedFormat`, `Small`, `NotTexty`): the output's
/// silence is not mistaken for an empty image. `bytes` reads one image's
/// bytes by the part the file holds it under; it is called only when
/// something is there to read them, one image at a time, and again for
/// each image the model is sent, as it is sent: no image's bytes are held
/// past its reading. `head` reads its first bytes, which tell its format
/// before anything else is read.
///
/// What each reading makes is spent from `budget`, what the document left
/// of its own ([`fluree_doc_image::spend_reading`]): OCR's and one supplied
/// as each image is read, in the order they are first drawn, the
/// configured model's once it has read those sent to it. An image whose
/// reading is past what is left is listed unread past the limit
/// (`PastMemoryLimit`), and the model is not sent it; the document and the
/// images read before it are kept.
fn read_media_with(
    images: &Images<'_>,
    media: Vec<fluree_doc_model::Media>,
    head: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    budget: &mut fluree_doc_model::budget::Budget,
) -> ImagesRead {
    use fluree_doc_model::{Picture, Unread};
    let Images {
        stem,
        cfg,
        quiet,
        sent,
        frames,
    } = *images;
    // Each picture's place among the document's, by the name it goes by:
    // the order its first figure is drawn in.
    let mut order: HashMap<String, usize> = HashMap::new();
    for (i, m) in media.iter().enumerate() {
        order.entry(m.tag()).or_insert(i);
    }
    let total = fluree_doc_model::pictures(media.clone()).len();
    // Described apart from their reading, once it is done: each picture's
    // bytes read again, one at a time, as they are read for it.
    let to_describe = cfg.describe.as_ref().map(|o| (o, media.clone()));
    let mut reader = MediaReader {
        stem,
        cfg,
        frames,
        head,
        given: cfg
            .tier_results
            .as_deref()
            .map(|dir| fluree_doc_pdf::arbiter::FixtureBackend::new(dir.to_path_buf())),
        asked: sent.images,
        over_budget: 0,
        sent_bytes: sent.bytes,
        over_bytes: 0,
        verdicts: HashMap::new(),
        budget: &mut *budget,
        quiet,
    };
    let reads = fluree_doc_model::read_pictures(
        media,
        bytes,
        &mut reader,
        fluree_doc_model::Allowance::DOCUMENT,
    );
    // Each picture as read so far, in the order it is first drawn, settled
    // once the model has read those sent to it.
    let mut placed: Vec<(Picture, Placed)> = reads.read;
    let mut past = 0usize;
    for (picture, why) in reads.unread {
        let tag = picture.tag();
        let p = match why {
            // Told before its bytes were read: its format, or that nothing
            // was there to read it.
            Unread::NotAsked => reader
                .verdicts
                .remove(&tag)
                .unwrap_or_else(|| Placed::new(tag, None)),
            // An image the file does not hold (a link to an outside file, a
            // relationship it does not define) has nothing to read.
            Unread::NotInPackage => {
                if !quiet {
                    say!("warning: {stem}_{tag}: {}", picture.source);
                }
                Placed::new(tag, Some(("Missing", String::new())))
            }
            Unread::PastAllowance => {
                past += 1;
                Placed::new(tag, Some(("PastAllowance", String::new())))
            }
            // Its bytes could not be read (a part that is not there, one
            // past the cap).
            Unread::Failed(e) => {
                if !quiet {
                    say!("warning: {stem}_{tag}: {e}");
                }
                Placed::new(tag, Some(("Failed", e)))
            }
        };
        placed.push((picture, p));
    }
    placed.sort_by_key(|(picture, _)| order.get(&picture.tag()).copied());
    let (over_budget, over_bytes) = (reader.over_budget, reader.over_bytes);
    // What OCR read in each picture, by its name: what a description of it
    // is decided by, where OCR read it.
    let ocr_evidence: HashMap<String, fluree_doc_image::describe::OcrEvidence> = placed
        .iter()
        .filter_map(|(_, p)| Some((p.tag.clone(), p.ocr_evidence?)))
        .collect();
    read_by_model(stem, &mut placed, bytes, budget, cfg, quiet);
    let mut out = ImagesRead::default();
    // Images whose reading was past what the document had left.
    let mut past_memory = 0usize;
    for (picture, p) in placed {
        // Of a reading listed only, taken or set aside as noise: one refused,
        // or one a model's replaced, says nothing in the output.
        if let (Some((n, words)), false) = (p.scores, p.ocr_read.is_empty()) {
            let name = format!("{stem}_{}.json", p.tag);
            common::warn_scores_out_of_range(&name, n, words, quiet);
        }
        // Taken, or set aside as noise and listed as one, with its words'
        // confidence.
        out.ocr.extend(p.ocr_read);
        match p.read {
            Some(elements) => out.read.extend(picture.after_each_figure(elements)),
            None => {
                let reason = match &p.failure {
                    Some((reason, _)) => reason,
                    None if p.unsupported => "UnsupportedFormat",
                    None => "NotRead",
                };
                if fluree_doc_model::is_past_limit(reason) {
                    past_memory += 1;
                }
                for figure in picture.figures() {
                    out.unread.push(fluree_doc_model::UnreadImage {
                        figure: figure.to_string(),
                        image: p.tag.clone(),
                        part: picture.source.name().to_string(),
                        reason: reason.into(),
                    });
                }
            }
        }
    }
    if !quiet {
        for note in not_sent_notes(
            stem,
            over_budget,
            over_bytes,
            cfg.config.escalation.max_crops,
        ) {
            say!("{note}");
        }
        if past > 0 {
            let a = fluree_doc_model::Allowance::DOCUMENT;
            say!(
                "note: {stem}: {past} image(s) past what one document may have read \
                 ({} images, {} GiB of their parts, {} million pixels)",
                a.pictures,
                a.bytes >> 30,
                a.pixels / 1_000_000
            );
        }
        if past_memory > 0 {
            say!(
                "note: {stem}: {past_memory} image(s) past the memory one document may take, \
                 not read (raise it with --max-memory)"
            );
        }
    }
    // An image no engine decodes (a vector drawing) is listed, not counted:
    // it was not left out by a failure. So is one under the floor the model
    // is sent (`Small`), as a PDF's region too small for a model is: nearly
    // every signed e-mail carries such a logo, and a note on each message
    // would be noise. `--verbose` names each, with `--ocr` to read it. So
    // is one the pixel probe does not take for text, so no model was sent
    // it, or whose OCR reading was noise (`NotTexty`), as a PDF's region the
    // probe does not take for text is: a photograph is what it is as often
    // as not. Counted by image, however many figures draw it.
    let mut unread: Vec<(&str, &str)> = out
        .unread
        .iter()
        .map(|u| (u.image.as_str(), u.reason.as_str()))
        .collect();
    unread.dedup();
    let quiet_unread = unread
        .iter()
        .filter(|(_, reason)| matches!(*reason, "UnsupportedFormat" | "Small" | "NotTexty"))
        .count();
    if unread.len() > quiet_unread && !quiet {
        let ocr = cfg.ocr.is_some() || cfg.ocr_words.is_some();
        let hint = if !ocr && cfg.tier_results.is_none() && !cfg.escalate {
            " (read them with --mode ocr or vlm, --ocr-words or --tier-results)"
        } else {
            ""
        };
        say!(
            "note: {stem}: {} of {} image(s) in the document were not read{hint}",
            unread.len() - quiet_unread,
            total - quiet_unread,
        );
    }
    // Each description after the text read in its picture, with it.
    if let Some((options, media)) = to_describe {
        let described = describe_pictures(stem, media, bytes, &ocr_evidence, options, cfg, quiet);
        out.read.extend(
            (described.elements.into_iter())
                .filter_map(|e| Some((e.describes.as_deref()?.clone(), vec![e]))),
        );
        out.descriptions = described.readings;
    }
    out
}

/// The pictures a document places in its flow (`media`), described by the
/// configured reader ([`fluree_doc_image::describe::picture_requests`]):
/// each image once, read one at a time by `bytes`, decided by what OCR read
/// in it where it did (`ocr`, by the picture's name), within what one
/// document sends. What was not sent is said ([`report_declined`]).
fn describe_pictures(
    stem: &str,
    media: Vec<fluree_doc_model::Media>,
    bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    ocr: &HashMap<String, fluree_doc_image::describe::OcrEvidence>,
    options: &fluree_doc_image::describe::Options,
    cfg: &TierConfig,
    quiet: bool,
) -> fluree_doc_image::describe::Described {
    let asked = fluree_doc_image::describe::picture_requests(media, bytes, ocr, options);
    report_declined(stem, &asked.declined, cfg.verbose, quiet);
    crate::escalate::describe::describe(stem, asked.requests, &cfg.config, cfg.verbose, quiet)
}

/// Say on stderr which descriptions were dropped, as the summary of the
/// notes does: an output but Markdown and XHTML holds nothing of them. For
/// a document whose whole summary is not said, as a PDF's and an XPS
/// document's are.
fn say_dropped(stem: &str, readings: &[fluree_doc_model::DescriptionReading], quiet: bool) {
    if quiet {
        return;
    }
    let notes = fluree_doc_model::Notes {
        descriptions: readings.to_vec(),
        ..Default::default()
    };
    if let Some(note) = notes.summary() {
        say!("warning: {stem}: {note}");
    }
}

/// Say on stderr what was not sent to be described: each picture that
/// could not be read, by name; those past what one document sends, in one
/// note; those left out by choice (under the floor, text, a scan)
/// or in a format nothing here decodes (an EMF drawing), each
/// by name under `--verbose` only, as a signature's logo is in every
/// e-mail.
fn report_declined(
    stem: &str,
    declined: &[(String, fluree_doc_image::describe::Declined)],
    verbose: bool,
    quiet: bool,
) {
    use fluree_doc_image::describe::{Allowance, Declined};
    if quiet {
        return;
    }
    let mut past = 0usize;
    for (name, why) in declined {
        match why {
            Declined::PastAllowance => past += 1,
            Declined::Unreadable(e) => say!("warning: {stem}_{name}: not described: {e}"),
            other if verbose => say!("note: {stem}_{name}: not described: {other}"),
            _ => {}
        }
    }
    if past > 0 {
        let a = Allowance::DOCUMENT;
        say!(
            "note: {stem}: {past} picture(s) not described, past the {} images or {} MiB one \
             document sends",
            a.images,
            a.bytes >> 20
        );
    }
}

/// The notes for a document's images not sent to the model: past
/// `escalation.max_crops` (`max`), and past the bytes one document sends
/// ([`MOST_BYTES_SENT_TO_MODEL`]).
fn not_sent_notes(stem: &str, over_budget: usize, over_bytes: usize, max: usize) -> Vec<String> {
    let mut notes = Vec::new();
    if over_budget > 0 {
        notes.push(format!(
            "note: {stem}: {over_budget} image(s) not sent to the model, past `escalation.max_crops` ({max})"
        ));
    }
    if over_bytes > 0 {
        notes.push(format!(
            "note: {stem}: {over_bytes} image(s) not sent to the model, past the {} MiB of images one document sends",
            MOST_BYTES_SENT_TO_MODEL >> 20
        ));
    }
    notes
}

/// What reads a document's placed images for [`read_media_with`], one
/// picture at a time.
struct MediaReader<'a> {
    stem: &'a str,
    cfg: &'a TierConfig,
    /// As [`Images::frames`].
    frames: Option<&'a ReadBy<'a>>,
    /// Reads an image's first bytes, by its part.
    head: &'a mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    /// The readings someone already has (`--tier-results`).
    given: Option<fluree_doc_pdf::arbiter::FixtureBackend>,
    /// Images sent to the configured model so far, by the document too
    /// ([`Images::sent`]).
    asked: usize,
    /// Images not sent to it, past `escalation.max_crops`.
    over_budget: usize,
    /// Bytes of the images sent to it so far, by the document too.
    sent_bytes: u64,
    /// Images not sent to it, past [`MOST_BYTES_SENT_TO_MODEL`].
    over_bytes: usize,
    /// What became of each picture told apart before its bytes were read,
    /// by the name it goes by.
    verdicts: HashMap<String, Placed>,
    /// What the document left of its budget, each reading spent from it.
    budget: &'a mut fluree_doc_model::budget::Budget,
    quiet: bool,
}

impl MediaReader<'_> {
    /// Whether the configured model may be asked for a picture: no reading of
    /// it is supplied (`--tier-results`), which would be taken instead, and
    /// the video a frame is of may be sent to it.
    fn asks_model(&self) -> bool {
        let cfg = self.cfg;
        cfg.escalate && cfg.tier_results.is_none() && self.frames.is_none_or(ReadBy::calls)
    }
}

impl fluree_doc_model::PictureReader for MediaReader<'_> {
    type Reading = Placed;

    fn ready(&mut self, picture: &fluree_doc_model::Picture) -> bool {
        let tag = picture.tag();
        let name = format!("{}_{tag}", self.stem);
        // An image no engine decodes and no model is sent (an EMF or WMF
        // drawing), told by its first bytes before
        // anything else, whatever reads the others: listed as what it is,
        // and nothing more of it is read. A part that cannot be read, or
        // that ends before its format could be told (empty, or cut short),
        // is no format at all: it failed, and is counted, whether or not
        // anything was there to read it.
        let failed = |e: String, quiet: bool| {
            if !quiet {
                say!("warning: {name}: {e}");
            }
            Placed::new(tag.clone(), Some(("Failed", e)))
        };
        let verdict = match picture.source.part().map(|part| (self.head)(part)) {
            Some(Err(e)) => Some(failed(e, self.quiet)),
            Some(Ok(h)) if fluree_doc_pdf::image::Format::sniff(&h).is_none() => {
                Some(if h.len() < fluree_doc_pdf::image::Format::SNIFFED {
                    let e = format!("its part holds {} byte(s), too few for an image", h.len());
                    failed(e, self.quiet)
                } else {
                    Placed {
                        unsupported: true,
                        ..Placed::new(tag.clone(), None)
                    }
                })
            }
            _ => None,
        };
        if let Some(p) = verdict {
            self.verdicts.insert(tag, p);
            return false;
        }
        let cfg = self.cfg;
        let ocr = cfg.ocr.is_some() || cfg.ocr_words.is_some();
        ocr || cfg.tier_results.is_some() || self.asks_model()
    }

    fn pixels(&mut self, image: &[u8]) -> Result<u64, String> {
        // An image is charged the pixels its header states: what decoding
        // it costs, for OCR and the pixel probe, whatever it stores a pixel
        // in (an uncompressed scan, a 16-bit PNG). One whose size cannot be
        // read is charged a pixel for each of its bytes: nothing tells what
        // decoding it would cost, and a document of many such parts (a
        // PNG's signature, then zeros) is bounded by its bytes, as one of
        // many images is by their pixels. It is not refused here: a reading
        // supplied for it, or OCR's words, may still read it; no model is
        // sent it ([`declined_by_model`]). What its parts inflate is bounded
        // apart, by their bytes (`Allowance::bytes`), and so is what a model
        // is sent ([`MOST_BYTES_SENT_TO_MODEL`]).
        let bytes = image.len() as u64;
        Ok(fluree_doc_image::header(image)
            .map_or(bytes, |h| u64::from(h.width) * u64::from(h.height)))
    }

    fn read(&mut self, picture: &fluree_doc_model::Picture, b: &[u8]) -> Result<Placed, String> {
        let (stem, cfg, quiet) = (self.stem, self.cfg, self.quiet);
        let tag = picture.tag();
        let name = format!("{stem}_{tag}");
        let ocr = cfg.ocr.is_some() || cfg.ocr_words.is_some();
        let model = self.asks_model();
        let frames = self.frames.is_some();
        // Decoded once, for the engine and the pixel probe both, and only
        // for them: words written for it need only its header.
        let mut decoded = cfg.ocr.is_some().then(|| fluree_doc_image::decode(b));
        // What the probe makes of it, judged before the engine takes the
        // decoded image, where a model may be sent it.
        let probed = decoded
            .as_ref()
            .filter(|_| model)
            .map(|d| d.as_ref().ok().map(fluree_doc_image::texty));
        // Why it is not read, should nothing read it.
        let mut failure: Option<(&'static str, String)> = None;
        // What OCR read in it: `None` where OCR did not read it.
        let mut read: Option<Vec<Element>> = None;
        // The OCR reading behind `read`, for `doc:ocrReadings`.
        let mut ocr_read: Vec<fluree_doc_model::OcrReading> = Vec::new();
        // A video's frame OCR found no word in, not one read unsurely either:
        // it shows no text, and the pixel probe takes many such for text.
        let mut blank = false;
        // Its words' scores outside 0-1, of how many, where a sidecar gave them.
        let mut scores: Option<(usize, usize)> = None;
        // What OCR's reading holds, for the description decision.
        let mut ocr_evidence = None;
        // The budget before OCR's reading is spent from it, should a reading
        // supplied replace OCR's: its tables apart, which are not cloned.
        let before = self
            .given
            .is_some()
            .then(|| self.budget.apart(|b| b.clone()));
        let budget = &mut *self.budget;
        if ocr {
            // The words an engine wrote, where they are what is read.
            let words = match &cfg.ocr {
                Some(_) => Some(None),
                None => cfg
                    .ocr_words
                    .as_deref()
                    .map(|dir| std::fs::read_to_string(dir.join(format!("{name}.json"))).ok()),
            };
            let got = match (&words, &cfg.ocr) {
                // No words were written for it: OCR did not read it.
                (Some(None), None) => None,
                (Some(Some(text)), _) => Some(
                    fluree_doc_vision::WordReading::from_json(text).and_then(|reading| {
                        scores = Some((reading.scores_out_of_range(), reading.words_with_text()));
                        blank = frames && reading.words_with_text() == 0;
                        let reading = match frames {
                            true => super::screen::legible_words(reading),
                            false => reading,
                        };
                        fluree_doc_image::elements_from_words(b, reading, budget)
                    }),
                ),
                // Read by the engine whatever the pixel probe makes of it,
                // as a DOCX's pictures were before the probe judged them:
                // OCR costs nothing per image and sends nothing off the
                // machine, and a reading that is noise is set aside below.
                (_, Some(engine)) => Some(
                    decoded
                        .take()
                        .expect("decoded for the engine")
                        .and_then(|image| {
                            let legible = super::screen::Legible::new(engine.0.as_ref());
                            let engine: &dyn fluree_doc_vision::OcrEngine = match frames {
                                true => &legible,
                                false => engine.0.as_ref(),
                            };
                            let read = fluree_doc_image::read_texty(image, engine, budget);
                            blank = legible.blank();
                            read
                        }),
                ),
                _ => unreachable!("words or an engine"),
            };
            ocr_evidence = (got.as_ref())
                .and_then(|g| g.as_ref().ok())
                .and_then(|image| image.ocr_evidence);
            match got {
                // What it read is past what the document has left: not read,
                // nothing of it spent, and no model is sent it, whose reading
                // would be past it as well. Counted, with the flag that
                // raises it.
                Some(Ok(fluree_doc_image::ImageElements {
                    past_budget: Some(e),
                    ..
                })) => {
                    if cfg.verbose {
                        say!("ocr: {name}: past the memory limit, not read: {e}");
                    }
                    failure = Some((
                        fluree_doc_model::past_limit_reason(e.limit()),
                        e.to_string(),
                    ));
                }
                // A reading that is noise (a photograph or a chart read for
                // text it does not hold) is set aside: the image is not
                // read, and a model may still be sent it.
                Some(Ok(image)) if image.noise => {
                    if cfg.verbose {
                        say!("ocr: {name}: the reading is noise, set aside");
                    }
                    failure = Some(("NotTexty", String::new()));
                    // Listed all the same, as one set aside, with the words
                    // it held and the engine's confidence in them.
                    ocr_read.extend(image.ocr.into_iter().map(|r| fluree_doc_model::OcrReading {
                        page: None,
                        image: Some(tag.clone()),
                        ..r
                    }));
                }
                // A reading set aside because its words could not be placed
                // on the image (an origin or a scale not the image's) read
                // nothing of it: a failure, warned of and counted, as a PDF
                // page it is refused on stays unread; a model may still be
                // sent it.
                Some(Ok(fluree_doc_image::ImageElements {
                    refused: Some(why), ..
                })) => {
                    if !quiet {
                        say!("warning: {name}: {why}");
                    }
                    failure = Some(("Failed", why.to_string()));
                }
                // Read, whatever it held: a photo with no text was read too.
                Some(Ok(image)) => {
                    if cfg.verbose {
                        say!("ocr: {name}: {} element(s)", image.elements.len());
                    }
                    if image.more_pages && !quiet {
                        say!("warning: {name}: only the first page or frame of the image is read");
                    }
                    // A picture has no page of the document's: it goes by
                    // its name, as its words do.
                    ocr_read.extend(image.ocr.into_iter().map(|r| fluree_doc_model::OcrReading {
                        page: None,
                        image: Some(tag.clone()),
                        ..r
                    }));
                    read = Some(image.elements);
                }
                // A picture that could not be read is the user's to know
                // about, as a PDF page that failed is.
                Some(Err(e)) => {
                    if !quiet {
                        say!("warning: {name}: {e}");
                    }
                    failure = Some(("Failed", e));
                }
                None => {}
            }
        }
        // A model's reading: one someone already has, over what OCR read,
        // whatever the image looks like; else the configured model, for an
        // image OCR read no text in.
        let ocr_read_text = read.as_ref().is_some_and(|r| !r.is_empty());
        let past = (failure.as_ref()).is_some_and(|(why, _)| fluree_doc_model::is_past_limit(why));
        let live = model && !ocr_read_text && !past && !blank;
        if model && blank && cfg.verbose {
            say!("model: {name}: not sent (OCR finds no text in it)");
        }
        // A frame's text, seen and not kept, is read by a model or by nobody:
        // it is listed where none does.
        let unsure = frames && !ocr_read_text && !blank;
        let mut p = Placed {
            read: read.filter(|_| !unsure),
            failure,
            ocr_read,
            scores,
            ocr_evidence,
            ..Placed::new(tag, None)
        };
        let max = cfg.config.escalation.max_crops;
        if let Some(given) = &self.given {
            // A reading supplied replaces OCR's, and what OCR's spent is
            // given back before it is spent in its place.
            if p.take(stem, given, cfg.verbose) {
                if let Some(before) = before {
                    self.budget.apart(|b| *b = before);
                }
                p.spend(self.budget);
            }
        } else if live {
            // Held to what a call is worth (see `declined_by_model`): its
            // header read, a floor of pixels, the pixel probe. OCR, which
            // costs nothing per image, has read it already, whatever it is.
            let probe = || probed.unwrap_or_else(|| fluree_doc_image::looks_like_text(b));
            if let Some((why, e)) = declined_by_model(b, probe) {
                if cfg.verbose {
                    let hint = if ocr || why != "Small" {
                        ""
                    } else {
                        "; --mode ocr reads it"
                    };
                    say!("model: {name}: not sent ({why}){hint}");
                }
                if why == "Failed" && p.failure.is_none() && !quiet {
                    say!("warning: {name}: {e}");
                }
                p.failure.get_or_insert((why, e));
            } else if max == 0 || self.asked < max {
                // Its bytes are read again when it is sent, not held until
                // then, and charged to what the document sends: the bytes
                // that go out, a GIF's or a BMP's those of the PNG it goes
                // as. One that cannot go as a PNG failed, and takes no place.
                // Making that PNG is charged to what the document has left,
                // and given back once it is counted: one past it is not
                // sent, and is listed past the memory limit, as a picture
                // OCR had no room left to read is.
                match crate::escalate::sent_size(b, self.budget) {
                    Err(crate::escalate::NotPng::PastBudget(e)) => {
                        let why = fluree_doc_model::past_limit_reason(e.limit());
                        if cfg.verbose {
                            say!("model: {name}: not sent ({why}): {e}");
                        }
                        p.failure.get_or_insert((why, e.to_string()));
                    }
                    Err(crate::escalate::NotPng::Failed(e)) => {
                        if cfg.verbose {
                            say!("model: {name}: not sent (Failed)");
                        }
                        if p.failure.is_none() && !quiet {
                            say!("warning: {name}: {e}");
                        }
                        p.failure.get_or_insert(("Failed", e));
                    }
                    Ok(size) if self.sent_bytes.saturating_add(size) > MOST_BYTES_SENT_TO_MODEL => {
                        self.over_bytes += 1;
                    }
                    Ok(size) => {
                        self.sent_bytes += size;
                        self.asked += 1;
                        p.send = true;
                    }
                }
            } else {
                self.over_budget += 1;
            }
        }
        Ok(p)
    }
}

/// The most bytes of its images one document sends the configured model:
/// 512 MiB. An image's header can state a few pixels for a part of 64 MiB,
/// one that does not decode is sent all the same (the model may read what
/// the decoder refuses), and a document can hold hundreds of them: the
/// pixels the document may have read ([`fluree_doc_model::Allowance`]) do
/// not bound what it sends. Charged as each image is chosen to be sent, by
/// the bytes that go out (a GIF's or a BMP's, the PNG it is sent as:
/// [`crate::escalate::sent_size`]); one past it is not sent, and counted in
/// a note.
const MOST_BYTES_SENT_TO_MODEL: u64 = 512 << 20;

/// Why an image a document places is not sent to the configured model, and
/// what went wrong where something did; `None` where it is sent.
///
/// - `Failed`: its header does not parse. Nothing says what it is or how
///   large, and a part that only opens like an image (a PNG's signature,
///   then zeros) would otherwise cost a billed request each.
/// - `Small`: under the floor ([`fluree_doc_model::under_model_floor`]) in its own
///   pixels, whatever holds it: an e-mail's image has no page to measure it
///   against, and a DOCX's or an XLSX's is held to the same floor, so one
///   picture is sent or not wherever it is pasted.
/// - `NotTexty`: the pixel probe (`texty`, asked last, as it decodes the
///   image) does not take it for text: a photograph, a chart, a logo, as a
///   PDF's region the probe does not take for text is not sent. A capture
///   of a few lines on a wide screen is sent. One whose header reads but
///   that does not decode (`None`) is not judged, and is sent: the model may
///   read what the decoder refuses.
fn declined_by_model(
    bytes: &[u8],
    texty: impl FnOnce() -> Option<bool>,
) -> Option<(&'static str, String)> {
    let h = match fluree_doc_image::header(bytes) {
        Ok(h) => h,
        Err(e) => return Some(("Failed", format!("its header does not parse: {e}"))),
    };
    if fluree_doc_model::under_model_floor(h.width, h.height) {
        return Some(("Small", String::new()));
    }
    (texty() == Some(false)).then(|| ("NotTexty", String::new()))
}

/// The pages whose running header and footer are kept
/// ([`keep_running`](fluree_doc_pdf::furniture::keep_running)): the first
/// and last asked for, the last no further than the last page read, once
/// the document is read short past its budget.
fn running_pages(pages: Option<&[usize]>, doc: &fluree_doc_pdf::Document) -> (usize, usize) {
    let read = doc.pages.last().map_or(0, |p| p.index);
    match pages {
        Some(keep) => (
            keep.iter().copied().min().unwrap_or(0),
            keep.iter().copied().max().unwrap_or(0).min(read),
        ),
        None => (0, read),
    }
}

/// [`read_media_with`] for a source that holds its images' bytes in memory
/// (an e-mail's): an image's first bytes are a slice of them, and only an
/// image read is copied, one at a time.
pub(super) fn read_media<'a>(
    stem: &str,
    media: Vec<fluree_doc_model::Media>,
    bytes: &dyn Fn(&str) -> Result<&'a [u8], String>,
    budget: &mut fluree_doc_model::budget::Budget,
    cfg: &TierConfig,
    quiet: bool,
) -> ImagesRead {
    read_held(&Images::of(stem, cfg, quiet), media, bytes, budget)
}

fn read_held<'a>(
    images: &Images<'_>,
    media: Vec<fluree_doc_model::Media>,
    bytes: &dyn Fn(&str) -> Result<&'a [u8], String>,
    budget: &mut fluree_doc_model::budget::Budget,
) -> ImagesRead {
    let sniffed = fluree_doc_pdf::image::Format::SNIFFED;
    read_media_with(
        images,
        media,
        &mut |p| bytes(p).map(|b| b[..b.len().min(sniffed)].to_vec()),
        &mut |p| bytes(p).map(<[u8]>::to_vec),
        budget,
    )
}

/// An image a document places in its flow, as read so far
/// ([`read_media_with`]).
struct Placed {
    /// Its name among the document's images (`m<n>`), which its readings
    /// are keyed by.
    tag: String,
    /// What was read in it: `None` where nothing read it.
    read: Option<Vec<Element>>,
    /// Why it is not read, should nothing read it.
    failure: Option<(&'static str, String)>,
    /// The OCR reading behind `read`, for `doc:ocrReadings`.
    ocr_read: Vec<fluree_doc_model::OcrReading>,
    /// Of the words a sidecar gave it, those scored outside 0-1, of how
    /// many: warned of only once its reading is taken, not when the reading
    /// is set aside or a model's replaces it.
    scores: Option<(usize, usize)>,
    /// Its bytes are no image OCR or a model reads (EMF, WMF).
    unsupported: bool,
    /// It is to be sent to the configured model: its bytes are read again
    /// then, not held until the model reads them.
    send: bool,
    /// What OCR's reading of it holds, where OCR read it: what the
    /// description decision weighs (`--describe-images`), and nothing else.
    ocr_evidence: Option<fluree_doc_image::describe::OcrEvidence>,
}

impl Placed {
    /// An image nothing is to read, `failure` saying why where it is not
    /// that nothing was asked to.
    fn new(tag: String, failure: Option<(&'static str, String)>) -> Self {
        Placed {
            tag,
            read: None,
            failure,
            ocr_read: Vec::new(),
            scores: None,
            unsupported: false,
            send: false,
            ocr_evidence: None,
        }
    }

    /// Take a model's reading of it from `readings`, over what OCR read,
    /// unless it lost most of that, and say whether it was taken. A reading
    /// that holds nothing to place (the model's sentence that the image has
    /// no text, the furniture of a screen) read it all the same.
    fn take(
        &mut self,
        stem: &str,
        readings: &dyn fluree_doc_pdf::arbiter::TierBackend,
        verbose: bool,
    ) -> bool {
        if readings.read(stem, &self.tag).is_some() {
            self.read_empty();
        }
        let mut els = self.read.clone().unwrap_or_default();
        let lines: Vec<String> = els
            .iter()
            .flat_map(|e| e.text.lines().map(str::to_string).collect::<Vec<_>>())
            .collect();
        if splice_image_reading(&mut els, stem, &self.tag, readings, &lines) {
            if verbose {
                say!("model: {stem}_{}: read", self.tag);
            }
            self.read = Some(els);
            self.failure = None;
            // The model's reading replaced OCR's words.
            self.ocr_read.clear();
            return true;
        }
        false
    }

    /// Spend what was read of it from `budget`, what the document left of
    /// its own: past it, it is not read, and listed past the limit.
    fn spend(&mut self, budget: &mut fluree_doc_model::budget::Budget) {
        let Some(read) = &self.read else {
            return;
        };
        if let Err(e) = fluree_doc_image::spend_reading(budget, read) {
            self.read = None;
            self.failure = Some((
                fluree_doc_model::past_limit_reason(e.limit()),
                e.to_string(),
            ));
        }
    }

    /// The model read it and found no text in it: read, as an image OCR
    /// read with no text in it is.
    fn read_empty(&mut self) {
        self.read.get_or_insert_with(Vec::new);
        self.failure = None;
    }

    /// The model could not read it: a failure, unless OCR read it.
    fn not_read_by_model(&mut self, e: String) {
        if self.read.is_none() {
            self.failure = Some(("Failed", e));
        }
    }

    /// It was not sent, the document having no memory left to make the PNG
    /// it goes as (filled up since it was counted): listed past the limit,
    /// as one refused when counted is, unless OCR read it.
    fn past_budget_for_model(&mut self, e: &fluree_doc_model::budget::TooLarge) {
        if self.read.is_none() {
            self.failure = Some((
                fluree_doc_model::past_limit_reason(e.limit()),
                e.to_string(),
            ));
        }
    }
}

/// Send the images of `placed` that are to go to the configured model
/// together, through one reader, and take what it read of each. Each
/// image's bytes are read again by `bytes`, by its part, as it is sent
/// ([`crate::escalate::read_images`]): a document of many large pictures
/// is not held whole until the last is read.
fn read_by_model(
    stem: &str,
    placed: &mut [(fluree_doc_model::Picture, Placed)],
    bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    budget: &mut fluree_doc_model::budget::Budget,
    cfg: &TierConfig,
    quiet: bool,
) {
    let (sent, parts): (Vec<&str>, Vec<&str>) = placed
        .iter()
        .filter(|(_, p)| p.send)
        .filter_map(|(picture, p)| Some((p.tag.as_str(), picture.source.part()?)))
        .unzip();
    if sent.is_empty() {
        return;
    }
    let got = crate::escalate::read_images(
        std::path::Path::new(stem),
        &sent,
        &mut |i| bytes(parts[i]).map(std::borrow::Cow::Owned),
        budget,
        &cfg.config,
        cfg.verbose,
    );
    // A reader that cannot be opened is said once, for the document.
    if let (Err(e), false) = (&got, quiet) {
        say!("warning: {stem}: the configured model: {e}");
    }
    settle(
        stem,
        placed.iter_mut().map(|(_, p)| p),
        &got,
        budget,
        cfg.verbose,
        quiet,
    );
}

/// Take what the model made of each image of `placed` sent to it, each
/// reading taken spent from `budget`, what the document left of its own, in
/// the order of `placed`.
fn settle<'p>(
    stem: &str,
    placed: impl IntoIterator<Item = &'p mut Placed>,
    got: &Result<crate::escalate::ImagesRead, String>,
    budget: &mut fluree_doc_model::budget::Budget,
    verbose: bool,
    quiet: bool,
) {
    for p in placed {
        if !std::mem::take(&mut p.send) {
            continue;
        }
        match got {
            Ok(read) => match read.failures.iter().find(|(crop, _)| *crop == p.tag) {
                // Sent past what the document had left: listed past the
                // limit, as it would be had it been refused when counted.
                Some((_, crate::escalate::NotPng::PastBudget(e))) => {
                    if verbose {
                        let why = fluree_doc_model::past_limit_reason(e.limit());
                        say!("model: {stem}_{}: not sent ({why}): {e}", p.tag);
                    }
                    p.past_budget_for_model(e);
                }
                Some((_, crate::escalate::NotPng::Failed(e))) => {
                    if !quiet {
                        say!("warning: {stem}_{}: the configured model: {e}", p.tag);
                    }
                    p.not_read_by_model(e.clone());
                }
                // Read, and found to hold no text: read all the same.
                None if read.empty.contains(&p.tag) => p.read_empty(),
                None => {
                    if p.take(stem, &read.readings, verbose) {
                        p.spend(budget);
                    }
                }
            },
            Err(e) => p.not_read_by_model(e.clone()),
        }
    }
}

/// Warn of a bare image's sidecar reading scored outside 0-1, once it is
/// known to be listed (`listed`, the image's readings in the output), as a
/// PDF page's is: one set aside, or one a model's reading replaced, says
/// nothing in the output.
fn warn_listed_scores(
    scores: Option<(String, usize, usize)>,
    listed: &[fluree_doc_model::OcrReading],
    quiet: bool,
) {
    if let (Some((name, n, words)), false) = (scores, listed.is_empty()) {
        common::warn_scores_out_of_range(&name, n, words, quiet);
    }
}

/// The output of a bare image as OCR read it ([`ocr_image`]), warned about
/// as a PDF's page nothing read is.
fn image_ocr_out(read: ImageOcr, src: &Source, args: &ConvertArgs, quiet: bool) -> ImageOut {
    warn_listed_scores(read.scores, &read.notes.ocr, quiet);
    if let (Some(note), false) = (read.notes.summary(), quiet) {
        say!("warning: {}: {note}", src.stem);
    }
    past_limits(src.stem, &read.notes, args.format, quiet);
    ImageOut {
        elements: read.elements,
        sizes: read.sizes,
        notes: read.notes,
        ocr_evidence: read.ocr_evidence,
    }
}

/// What OCR made of a bare image.
struct ImageOcr {
    elements: Vec<Element>,
    sizes: Vec<fluree_doc_model::PageSize>,
    notes: fluree_doc_model::Notes,
    /// Some word was taken, or a model's reading supplied spliced over the
    /// page.
    read_something: bool,
    /// The OCR readings of it, taken or set aside: none where no words
    /// were written for it.
    readings: usize,
    /// The sidecar reading taken, by its file's name, with those of its
    /// words' scores outside 0-1, of how many: warned of only where the
    /// reading is listed, which the caller decides.
    scores: Option<(String, usize, usize)>,
    /// What OCR's readings hold, for the description decision
    /// (`--describe-images`): `None` where no reading of it was made.
    ocr_evidence: Option<fluree_doc_image::describe::OcrEvidence>,
}

/// A bare image read by OCR: its words laid on a one-page document and
/// analysed like a scanned page. An engine reads the image decoded upright;
/// words already read (`--ocr-words`) need only its header for the page.
fn ocr_image(
    data: &[u8],
    header: Option<fluree_doc_image::Header>,
    src: &Source,
    cfg: &TierConfig,
    quiet: bool,
) -> Result<ImageOcr, String> {
    let stem = src.stem;
    // With the words of the sidecar reading taken, those scored outside 0-1.
    let (mut doc, flag, injected, scores) = match &cfg.ocr {
        Some(engine) => {
            let image = fluree_doc_image::decode(data)?;
            if image.truncated && !quiet {
                say!(
                    "warning: {stem}: the file ends before its image does; part of it may be blank"
                );
            }
            let mut doc = fluree_doc_image::document(&image);
            let reading = engine
                .0
                .read(&image.pixels)
                .map_err(|e| format!("--ocr: {e}"))?;
            let page = fluree_doc_pdf::ocr::Crop::Page;
            let injected = fluree_doc_pdf::ocr::inject(&mut doc, &[(0, page, reading)]);
            (doc, "--ocr", injected, None)
        }
        None => {
            let h = header.ok_or("the image's header could not be read")?;
            let mut doc = fluree_doc_pdf::image::page_of(h.width, h.height, h.bitonal);
            let dir = cfg.ocr_words.as_deref().expect("words or an engine");
            // The words of its crop (`<stem>_p0_full.json`), or of the
            // image file (`<stem>.json`, as `fdoc ocr` names them): in a
            // directory shared with a PDF of the same stem, the one read on
            // this image is the one sized as it is.
            let mut readings: Vec<_> = common::ocr_readings(dir, stem, &doc, quiet)
                .into_iter()
                .map(|r| (format!("{stem}_p{}_{}.json", r.0, r.1.tag()), r))
                .collect();
            readings.extend(image_words(dir, stem, quiet).map(|r| (format!("{stem}.json"), r)));
            let sized = |r: &fluree_doc_pdf::ocr::WordReading| {
                r.coords == fluree_doc_pdf::ocr::Coords::Page
                    || (r.width, r.height) == (Some(f64::from(h.width)), Some(f64::from(h.height)))
            };
            let pages = readings
                .iter()
                .filter(|(_, r)| r.1 == fluree_doc_pdf::ocr::Crop::Page)
                .count();
            let (name, readings) = if let Some(k) = readings.iter().position(|(_, r)| sized(&r.2)) {
                let (name, taken) = readings.swap_remove(k);
                (name, vec![taken])
            } else {
                if !readings.is_empty() && !quiet {
                    say!(
                        "warning: --ocr-words: {stem}: no reading is sized as the image ({} × {}): none read",
                        h.width, h.height
                    );
                }
                (String::new(), Vec::new())
            };
            if pages > 1 && !quiet {
                say!(
                    "warning: --ocr-words: {stem}: both {stem}_p0_full.json and {stem}.json; read the one sized as the image"
                );
            }
            // Of the reading taken only: the other candidate is not read.
            let scores = readings
                .first()
                .map(|(_, _, r)| (name, r.scores_out_of_range(), r.words_with_text()));
            let injected = fluree_doc_pdf::ocr::inject(&mut doc, &readings);
            (doc, "--ocr-words", injected, scores)
        }
    };
    report_ocr(stem, flag, &injected, cfg.verbose, quiet);
    let mut a = fluree_doc_pdf::document::analyze_with(&mut doc, &[], &cfg.options_for());
    // Readings someone already has (`--tier-results`, `--structure-results`)
    // replace what OCR made of the page, as on a PDF page.
    let page_text: Vec<Vec<String>> = doc
        .pages
        .iter()
        .map(|p| fluree_doc_pdf::fidelity::page_lines(&p.glyphs))
        .collect();
    common::apply_tiers(
        cfg.tier_results.as_deref(),
        cfg.structure_results.as_deref(),
        cfg.emit_anchors,
        stem,
        &mut a.elements,
        &page_text,
        &a.furniture,
        &Default::default(),
    );
    fluree_doc_pdf::ocr::mark_provenance(&mut a.elements, &injected);
    // Its tables' copies, as a PDF's are (`spend_table_copies`): one page,
    // so past the budget the image is refused rather than read short.
    fluree_doc_pdf::spend_table_copies(
        &mut doc,
        &mut a.elements,
        &mut fluree_doc_pdf::PageBudget::default(),
    )
    .map_err(|e| format!("image too large: {}", common::refused(&e)))?;
    let sizes: Vec<fluree_doc_model::PageSize> = doc
        .pages
        .iter()
        .map(|p| {
            // A page OCR turned a quarter to read is still the image as shown.
            let (width, height) = p.display_size();
            fluree_doc_model::PageSize {
                index: p.index,
                width,
                height,
                folio: None,
            }
        })
        .collect();
    // Given on its own, an image is read once OCR took a word in it, however
    // few: a stamp's `PAID`, a label's one line. The floor a scanned PDF's
    // page is held to (`OcrSparse`: a page read whole under 40 characters,
    // an engine that gave two words for a dense scan) judges a page among
    // pages of text, not an image whose few words may be all it holds.
    let read_something = injected.iter().any(|r| r.refused.is_none() && r.taken > 0)
        || a.elements.iter().any(|e| e.evidence == "page-tier");
    // However unsure OCR is of them: its confidence is reported
    // (`doc:ocrReadings`), and routes nothing.
    let unread = if read_something {
        Vec::new()
    } else {
        fluree_doc_pdf::unread_pages(&doc, &a.elements)
    };
    let mut notes = fluree_doc_model::Notes {
        unread,
        ocr: fluree_doc_pdf::ocr::readings(&injected, &a.elements),
        ..Default::default()
    };
    // The pages after the first of a multi-page TIFF, never read.
    notes
        .unread
        .extend(later_pages(header.map_or(1, |h| h.pages)));
    let ocr_evidence = sizes
        .first()
        .filter(|_| !injected.is_empty())
        .map(|s| fluree_doc_image::describe::OcrEvidence::of_picture(&injected, s.width, s.height));
    Ok(ImageOcr {
        elements: a.elements,
        sizes,
        notes,
        read_something,
        readings: injected.len(),
        scores,
        ocr_evidence,
    })
}

/// Where a limit left a document's pages unread, the page it was read to
/// and the flag that raises the limit that stopped it, on stderr: the
/// budget's where it ran out first, else the page limit's.
///
/// Said under `--quiet` too where the output carries no notes (`-f json`,
/// `-f text`): nothing else would tell a document read short from a whole
/// one. The others list each page in band.
/// The document is marked read short ([`READ_SHORT`]) either way.
fn past_limits(stem: &str, notes: &fluree_doc_model::Notes, format: Format, quiet: bool) {
    let first = (notes.unread.iter())
        .filter(|u| fluree_doc_model::is_past_limit(&u.reason))
        .min_by_key(|u| u.index);
    if first.is_some() {
        mark_short();
    }
    if quiet && !matches!(format, Format::Json | Format::Text) {
        return;
    }
    if let Some(first) = first {
        let flag = match first.reason.as_str() {
            fluree_doc_model::PAST_MEMORY_LIMIT => "--max-memory",
            fluree_doc_model::PAST_WORK_LIMIT => "--max-work",
            _ => "--max-pages",
        };
        say!(
            "note: {stem}: read to page {} (raise it with {flag})",
            first.index
        );
    }
}

/// The pages after the first of a file of `pages` (a multi-page TIFF): never
/// read, so listed unread, for the output to say so. Counted to one past
/// the page limit (`fluree_doc_image::Header::pages`), that one is listed
/// `PastPageLimit`: the file goes on, uncounted, from there.
fn later_pages(pages: usize) -> impl Iterator<Item = fluree_doc_model::UnreadPage> {
    let limit = fluree_doc_model::budget::limits().pages;
    (1..pages).map(move |index| fluree_doc_model::UnreadPage {
        index,
        reason: if index < limit {
            "LaterPage"
        } else {
            fluree_doc_model::PAST_PAGE_LIMIT
        }
        .into(),
    })
}

/// The words `fdoc ocr` read from the image file itself: `<stem>.json`.
fn image_words(
    dir: &Path,
    stem: &str,
    quiet: bool,
) -> Option<(
    usize,
    fluree_doc_pdf::ocr::Crop,
    fluree_doc_pdf::ocr::WordReading,
)> {
    let path = dir.join(format!("{stem}.json"));
    let text = std::fs::read_to_string(&path).ok()?;
    match fluree_doc_pdf::ocr::WordReading::from_json(&text) {
        Ok(r) => Some((0, fluree_doc_pdf::ocr::Crop::Page, r)),
        Err(e) => {
            if !quiet {
                say!("warning: --ocr-words: {}: {e}", path.display());
            }
            None
        }
    }
}

/// A document converted, to be written: as its text, or, for DoCO, as
/// the elements and options [`fluree_doc_model::doco::write_doco`] writes
/// straight to the output. A DoCO graph is never held whole: a table's
/// cells are each a node of it, and a table of half a million made 200 MB.
pub(crate) enum Rendered {
    Text(String),
    Doco {
        elements: Vec<Element>,
        opts: Box<fluree_doc_pdf::doco::DocoOptions>,
    },
}

impl Rendered {
    /// Write it to `out`, buffered.
    fn write_to(&self, out: impl std::io::Write) -> std::io::Result<()> {
        match self {
            Rendered::Text(text) => {
                let mut out = out;
                out.write_all(text.as_bytes())?;
                out.flush()
            }
            Rendered::Doco { elements, opts } => {
                fluree_doc_pdf::doco::write_doco(elements, opts, out)
            }
        }
    }

    /// Write it to the file `path`, whole or not at all: into a file of its
    /// own beside `path`, then renamed over it. A DoCO graph is written as
    /// it is made, so a write that fails partway (a full disk) would leave
    /// half a graph where the previous output was; it leaves that output.
    /// The file is not forced to disk before the rename: the rename is what
    /// keeps a failed write from replacing the output, and a flush to disk
    /// for every file (`F_FULLFSYNC` on macOS) made a batch of small
    /// documents about 70% slower. As for any write, a crash of the system
    /// itself can still lose what was written last.
    ///
    /// Only a path with nothing there yet, or a regular file that is not a
    /// link and has no other name, is replaced that way: renaming over
    /// anything else would change what it is. Everything else is opened and
    /// written into, as a plain `-o` does, so a write that fails partway can
    /// leave part of an output there, and the exit code says so:
    /// - a symbolic link, written through, so the link stays a link and the
    ///   file it names, wherever that is, gets the output;
    /// - a file with several names (hard links), which all keep sharing it;
    /// - a device or a FIFO (`/dev/null`), where nothing can be made beside.
    ///
    /// The process's own standard output named by a path (`/dev/stdout`,
    /// `/dev/fd/1`) is written to as standard output: opening it again
    /// would, on Linux, start the file it is redirected to over from the
    /// start, and lose what `>>` appends to.
    #[expect(
        clippy::disallowed_methods,
        reason = "the command's document, written as it is, not a message about it"
    )]
    fn write_file(&self, path: &Path) -> std::io::Result<()> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if names_stdout(path) {
            return self.write_to(std::io::stdout().lock());
        }
        let existing = match std::fs::symlink_metadata(path) {
            Ok(m) if is_replaceable(&m) => Some(m.permissions()),
            Ok(_) => return self.write_to(std::fs::File::create(path)?),
            Err(_) => None,
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".{name}.{}.{n}.part", std::process::id()));
        let written = std::fs::File::create(&tmp).and_then(|f| {
            // The file replaced keeps its mode, as a write into it would.
            if let Some(perms) = existing {
                f.set_permissions(perms)?;
            }
            self.write_to(&f)
        });
        match written.and_then(|()| std::fs::rename(&tmp, path)) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }

    /// It as one string, for a caller that holds the output.
    pub(crate) fn into_string(self) -> String {
        match self {
            Rendered::Text(text) => text,
            Rendered::Doco { elements, opts } => fluree_doc_pdf::doco::to_doco(&elements, &opts),
        }
    }
}

/// Whether `path` names this process's standard output.
fn names_stdout(path: &Path) -> bool {
    ["/dev/stdout", "/dev/fd/1", "/proc/self/fd/1"]
        .iter()
        .any(|p| path == Path::new(p))
}

/// Whether an output found at a path, not followed if a link, can be
/// replaced by a file renamed over it and stay what it was: a regular file
/// with no other name.
fn is_replaceable(m: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    let one_name = {
        use std::os::unix::fs::MetadataExt;
        m.nlink() == 1
    };
    #[cfg(not(unix))]
    let one_name = true;
    m.file_type().is_file() && one_name
}

/// Emit an element stream in the requested format. Shared by every source.
fn render(
    mut elements: Vec<Element>,
    src: &Source,
    args: &ConvertArgs,
    pages: Vec<fluree_doc_model::PageSize>,
    notes: &fluree_doc_model::Notes,
) -> Rendered {
    // No source writes a stray control character into what it emits: a
    // model's reading or another format's text can carry one as surely as a
    // PDF's font.
    if elements.iter().any(|e| {
        e.text.chars().any(fluree_doc_model::is_stray_control)
            || e.cells
                .iter()
                .flatten()
                .flatten()
                .any(|c| c.chars().any(fluree_doc_model::is_stray_control))
    }) {
        elements.iter_mut().for_each(Element::scrub_controls);
    }
    let text = Rendered::Text;
    match args.format {
        Format::Md => text(fluree_doc_model::to_markdown_with_options(
            &elements,
            notes,
            &fluree_doc_model::MarkdownOptions {
                links: args.md_links.into(),
            },
        )),
        Format::Xhtml => text(fluree_doc_model::to_xhtml_with(&elements, notes)),
        Format::Json => text(serde_json::to_string_pretty(&elements).unwrap()),
        Format::Doco => {
            // A caller naming the document names its nodes too: they are
            // minted under its IRI, so they cost the store no namespace the
            // document IRI does not.
            let base_iri = args
                .base_iri
                .clone()
                .or_else(|| args.doc_iri.clone())
                .unwrap_or_else(|| {
                    fluree_doc_model::doco::default_base_iri(
                        src.named.then_some(src.stem),
                        &src.sha256,
                    )
                });
            let opts = fluree_doc_pdf::doco::DocoOptions {
                base_iri,
                doc_iri: args.doc_iri.clone(),
                pages,
                unread: notes.unread.clone(),
                unread_regions: notes.unread_regions.clone(),
                warnings: notes.warnings.clone(),
                unread_images: notes.unread_images.clone(),
                ocr_readings: notes.ocr.clone(),
                description_readings: notes.descriptions.clone(),
                transcription_readings: notes.transcriptions.clone(),
                subtitle_readings: notes.subtitles.clone(),
                frame_readings: notes.frames.clone(),
                running_text: notes.running_text.clone(),
                info: notes.info.clone(),
                attachments: notes.attachments.clone(),
                sha256: Some(src.sha256.clone()),
                source_name: src.name.clone(),
            };
            Rendered::Doco {
                elements,
                opts: Box::new(opts),
            }
        }
        Format::Text => text(fluree_doc_pdf::doco::to_text(&elements)),
        Format::Conform => {
            text(serde_json::to_string(&fluree_doc_conform::conform(&elements, notes)).unwrap())
        }
    }
}

/// The conformance violations of one file as JSON: its elements read as
/// `convert` reads them, deterministically, each format written from them
/// and read back.
pub(crate) fn conform_report(path: &Path) -> Result<String, String> {
    // Read deterministically: never a paid call.
    let args = ConvertArgs {
        no_escalate: true,
        ..super::compat(path.to_path_buf(), Format::Conform)
    };
    let mut cfg = TierConfig::from_env_with(None, None, None, false);
    let deterministic = common::ModeFlags {
        mode: Some(crate::mode::Mode::Deterministic),
        ..Default::default()
    };
    cfg.resolve_mode(&deterministic, false, true)?;
    let slot = slots(std::slice::from_ref(&args.inputs[0])).remove(0);
    convert_path(path, &slot, &cfg, &args, None, None, true).map(Rendered::into_string)
}

/// The note when a document has more OCR crops than `ocr.max_crops`.
pub(crate) fn ocr_crowded_note(stem: &str, small: usize, crowded: usize) -> String {
    format!(
        "note: --ocr: {stem}: leaving {crowded} small region(s) unread on crowded pages (the {small} largest on a page are read) — raise `ocr.max_small_regions_per_page` (0 for no limit) to read them all"
    )
}

pub(crate) fn ocr_cap_note(stem: &str, max: usize, capped: usize) -> String {
    format!(
        "note: --ocr: {stem}: reading {max} crops and leaving {capped} unread (pages read whole first, then routed regions, then small ones) — raise `ocr.max_crops` (0 for no limit) to read them all"
    )
}

/// One stderr line per OCR reading set aside, and with `--verbose` one per
/// reading taken.
/// Name, with `-v`, each crop an engine read but left to the model.
fn report_left(stem: &str, flag: &str, left: &[(String, &'static str)], verbose: bool) {
    if verbose {
        for (crop, why) in left {
            say!("ocr: {stem}_{crop}: left to the model: {why} ({flag})");
        }
    }
}

/// Name, with `-v`, each crop whose reading was set aside as artwork.
fn report_set_aside(stem: &str, flag: &str, aside: &[String], verbose: bool) {
    if verbose {
        for crop in aside {
            say!("ocr: {stem}_{crop}: set aside: the engine is unsure of it ({flag})");
        }
    }
}

fn report_ocr(
    stem: &str,
    flag: &str,
    injected: &[fluree_doc_pdf::ocr::Injected],
    verbose: bool,
    quiet: bool,
) {
    for r in injected {
        let name = format!("{stem}_p{}_{}", r.page, r.crop.tag());
        match r.refused {
            Some(why) if !quiet => say!("warning: {flag}: {name}: {why}"),
            None if verbose => say!(
                "ocr: {name}: {} words taken, {} dropped, skew {:.1}°{}",
                r.taken,
                r.dropped,
                r.skew_deg,
                r.mean_conf
                    .map(|c| format!(", mean confidence {c:.3}"))
                    .unwrap_or_default()
            ),
            _ => {}
        }
    }
}

fn convert_bytes(
    data: Vec<u8>,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    pages: Option<&[usize]>,
    quiet: bool,
) -> Result<Rendered, String> {
    let read = read_pdf(data, cfg, args).map_err(|(_, e)| e.message)?;
    convert_pdf(read, src, cfg, args, pages, quiet)
}

/// A PDF the PDF reader took ([`read_pdf`]): opened, its outline and its
/// pages read.
pub(crate) struct PdfRead {
    raw: hayro_syntax::Pdf,
    ol: Vec<outline::OutlineItem>,
    doc: fluree_doc_pdf::Document,
    budget: fluree_doc_pdf::PageBudget,
}

/// Why the PDF reader refused a file ([`read_pdf`]).
pub(crate) struct PdfRefusal {
    /// As `fdoc` says it ([`common::refused`]).
    pub(crate) message: String,
    /// Past one of the reader's limits ([`common::limit_passed`]): what it
    /// refused is a PDF, too large, where any other refusal says it read no
    /// PDF there.
    pub(crate) past_a_limit: bool,
}

impl PdfRefusal {
    /// The refusal `e`, its message after `prefix`.
    fn of(prefix: &str, e: &fluree_doc_pdf::ExtractError) -> Self {
        Self {
            message: format!("{prefix}{}", common::refused(e)),
            past_a_limit: common::limit_passed(e).is_some(),
        }
    }
}

/// `data` read by the PDF reader as `convert` reads a PDF for `cfg` and
/// `args`: opened, its outline taken and its pages extracted. Where the
/// reader refuses it, why, with `data` handed back: with no reading plan,
/// what the reader refuses may yet be a record ([`read_source`]).
pub(crate) fn read_pdf(
    data: Vec<u8>,
    cfg: &TierConfig,
    args: &ConvertArgs,
) -> Result<PdfRead, (Vec<u8>, PdfRefusal)> {
    // Shared with the reader, not copied: once it refuses them, the bytes
    // are this function's alone again.
    let data = std::sync::Arc::new(data);
    let read = (|| {
        // Opened once, for the outline, the links and the renders as well
        // as the extraction.
        let raw = fluree_doc_pdf::open(std::sync::Arc::clone(&data))
            .map_err(|e| PdfRefusal::of("", &e))?;
        let ol = outline::extract(&raw);
        let mut budget = fluree_doc_pdf::PageBudget::default();
        let doc =
            fluree_doc_pdf::extract_pdf_within(&raw, &extract_options(cfg, args), &mut budget)
                .map_err(|e| PdfRefusal::of("extract: ", &e))?;
        Ok(PdfRead {
            raw,
            ol,
            doc,
            budget,
        })
    })();
    read.map_err(|e: PdfRefusal| {
        let data = std::sync::Arc::try_unwrap(data).unwrap_or_else(|shared| (*shared).clone());
        (data, e)
    })
}

/// How [`read_pdf`] extracts a PDF's pages for `cfg` and `args`.
fn extract_options(cfg: &TierConfig, args: &ConvertArgs) -> ExtractOptions {
    let opts = cfg.options_for();
    // Images are probed for whatever reads their pixels' verdict: the
    // router, when it runs for escalation or for the anchors and sidecars
    // analysis routes for; OCR words, which go only where it sends a reader;
    // an OCR engine; and a caller who asks for the verdicts
    // (`--probe-images`). The images too small to route are probed only
    // for OCR, which reads the texty ones, and for that caller: without
    // them nothing would read those, and they are most of the decode. A
    // deterministic parse decodes none, and reports each image the text
    // layer does not cover as not examined
    // ([`fluree_doc_pdf::route::Declined::Unprobed`]).
    let ocr = cfg.ocr_words.is_some() || cfg.ocr.is_some();
    let mut eopts = ExtractOptions::default();
    eopts.probe_images = args.probe_images || cfg.escalate || ocr || opts.emit_anchors;
    eopts.probe_small_images = ocr || args.probe_images;
    // What each image shows, so an engine reads an image drawn again once
    // (`ocr::copies`): read by OCR alone, and a hash of every image's
    // stream (decrypted, in an encrypted file) a run without it never uses.
    eopts.key_images = ocr;
    eopts
}

/// Convert the PDF [`read_pdf`] read as the input `src`.
fn convert_pdf(
    read: PdfRead,
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    pages: Option<&[usize]>,
    quiet: bool,
) -> Result<Rendered, String> {
    let stem = src.stem;
    // The document's budget, spent by its pages as they were read, then by
    // the copies DoCO writes of its tables once its elements are final.
    let PdfRead {
        raw,
        ol,
        mut doc,
        mut budget,
    } = read;
    let opts = cfg.options_for();
    // OCR words become glyphs before anything measures the pages: the
    // analysis reads them like any text, and a region they fill no longer
    // asks a model for a reading.
    // Where a model reads too, in this run or from its readings, a reading
    // that is not enough on its own is left to it.
    let modelled = cfg.escalate || cfg.tier_results.is_some();
    // With the words of each sidecar reading, those scored outside 0-1, by
    // page and crop: warned of once the readings listed are known (below).
    let (injected, scores) = if let Some(engine) = &cfg.ocr {
        let max = cfg.config.ocr.max_crops();
        // At the stored resolution of what is under each crop (#11): an
        // engine reads small text a 2× render loses.
        let small = cfg.config.ocr.max_small_regions_per_page();
        let pass = fluree_doc_pdf::ocr::read_pages_leaving(
            &mut doc,
            &raw,
            engine.0.as_ref(),
            pages,
            fluree_doc_pdf::escalate::CropScale::Stored,
            (max, small),
            modelled,
        );
        if pass.crowded > 0 && !quiet {
            say!("{}", ocr_crowded_note(stem, small, pass.crowded));
        }
        report_left(stem, "--ocr", &pass.left, cfg.verbose);
        report_set_aside(stem, "--ocr", &pass.set_aside, cfg.verbose);
        for (crop, e) in &pass.failed {
            if !quiet {
                say!("warning: --ocr: {stem}_{crop}: {e}");
            }
        }
        if pass.capped > 0 && !quiet {
            say!("{}", ocr_cap_note(stem, max, pass.capped));
        }
        report_ocr(stem, "--ocr", &pass.injected, cfg.verbose, quiet);
        (pass.injected, Vec::new())
    } else if let Some(dir) = cfg.ocr_words.as_deref() {
        // Only the pages asked for, as the engine reads only those: words
        // already read for the others must not change how these read.
        let mut readings = common::ocr_readings(dir, stem, &doc, quiet);
        if let Some(keep) = pages {
            readings.retain(|(page, _, _)| keep.contains(page));
        }
        // A region showing what an earlier one shows has no crop of its own
        // to read (`render-routed --ocr-regions` cuts it once): it takes the
        // earlier one's reading, as `--ocr` gives it.
        let mut readings = fluree_doc_pdf::ocr::with_copies(&doc, pages, readings);
        if modelled {
            let left = fluree_doc_pdf::ocr::leave(&doc, &mut readings);
            report_left(stem, "--ocr-words", &left, cfg.verbose);
        }
        let aside = fluree_doc_pdf::ocr::set_aside_unsure(&doc, &mut readings);
        report_set_aside(stem, "--ocr-words", &aside, cfg.verbose);
        let injected = fluree_doc_pdf::ocr::inject(&mut doc, &readings);
        let scores = readings
            .iter()
            .map(|(page, crop, r)| {
                (
                    *page,
                    crop.tag(),
                    r.scores_out_of_range(),
                    r.words_with_text(),
                )
            })
            .collect();
        report_ocr(stem, "--ocr-words", &injected, cfg.verbose, quiet);
        (injected, scores)
    } else {
        (Vec::new(), Vec::new())
    };
    // A configured reader reads the whole pages chosen from the document as
    // extracted, which the analysis below changes.
    let read_here = cfg.escalate && cfg.tier_results.is_none();
    let extracted = read_here.then(|| doc.clone());
    let mut a = fluree_doc_pdf::document::analyze_with(&mut doc, &ol, &opts);
    // The page's own text, so the arbiter can ask whether an escalated
    // reading says anything the page does not.
    let page_text: Vec<Vec<String>> = doc
        .pages
        .iter()
        .map(|p| fluree_doc_pdf::fidelity::page_lines(&p.glyphs))
        .collect();
    // The regions a screen pasted into a page of text fills: a model's
    // reading of one keeps the document's outline, as OCR's does.
    let screens = common::pasted_regions(&a.elements, &doc.pages);
    common::apply_tiers(
        cfg.tier_results.as_deref(),
        cfg.structure_results.as_deref(),
        cfg.emit_anchors,
        stem,
        &mut a.elements,
        &page_text,
        &a.furniture,
        &screens,
    );
    // A configured reader, in this same command. Sidecars win where both are
    // present: `--tier-results` names readings someone already has, and
    // paying to produce them again would be surprising.
    if let Some(extracted) = &extracted {
        read_in_run(
            &mut a,
            extracted,
            cfg,
            stem,
            &page_text,
            &screens,
            pages,
            |jobs, hints| {
                crate::escalate::read_document(
                    std::path::Path::new(stem),
                    jobs,
                    hints,
                    &doc,
                    &raw,
                    &cfg.config,
                    cfg.verbose,
                )
            },
        )?;
    }
    // The files it embeds, described as an e-mail's attachments are, and
    // saved with them under `--attachments`.
    let (embedded, skipped) = fluree_doc_pdf::annot::embedded_files(&raw);
    if !quiet {
        for s in &skipped {
            if s.reason == "PastAnnotations" {
                say!(
                    "warning: {stem}: the pages' annotations were looked through for attached files only in part; a file attached past them, if any, was not taken out"
                );
                continue;
            }
            say!(
                "warning: {stem}: embedded file {} not taken out ({})",
                s.name.as_deref().unwrap_or("(unnamed)"),
                s.reason
            );
        }
    }
    let files: Vec<(&fluree_doc_model::Attachment, &[u8])> = embedded
        .iter()
        .map(|f| (&f.info, f.bytes.as_slice()))
        .collect();
    save_attachments(&files, src, args, &[], "embedded file", quiet)?;
    if let Some(keep) = pages {
        a.elements.retain(|e: &Element| keep.contains(&e.page));
    }
    // After every reading of the pages, so a description follows the text
    // the figure ends up with; on the pages asked for.
    let descriptions = match &cfg.describe {
        Some(options) => describe_pdf(
            stem, &mut a, &doc, &raw, pages, &injected, options, cfg, quiet,
        ),
        None => Vec::new(),
    };
    // The elements are those written from here, but for the notes: their
    // tables' copies are spent, the document read short to the most pages
    // whose glyphs and copies fit, before the notes, the pages and the
    // unread pages are told from `doc`.
    fluree_doc_pdf::spend_table_copies(&mut doc, &mut a.elements, &mut budget)
        .map_err(|e| common::refused(&fluree_doc_pdf::ExtractError::TooLarge(e)))?;
    // After the tiers, which replace whole pages, and after the document is
    // read short, so the footer kept is the last page read's; before the
    // links, which a footer carries as often as the body does.
    let (first, last) = running_pages(pages, &doc);
    fluree_doc_pdf::furniture::keep_running(&mut a.elements, &a.running, first, last);
    // After the tiers, whose splices keep their own provenance, and after the
    // running lines kept once, which may be OCR's too.
    fluree_doc_pdf::ocr::mark_provenance(&mut a.elements, &injected);
    // After the tiers: an escalated reading replaces the text an anchor has to
    // be found in.
    fluree_doc_pdf::link::attach(
        &mut a.elements,
        &fluree_doc_pdf::link::extract(&raw),
        &doc.pages,
    );
    // The notes a reader left on the pages read, when asked for
    // (`--comments`), after each page's own text, from what the document
    // left of its budget once its pages and their tables are final: past
    // it, the notes are left out with a warning, all of them, and give back
    // what they spent; the pages are kept whole, not read short for notes
    // nobody prints. A markup quoting the text it marks would say that text
    // twice, and is left out. The notes on the pages read are spent, those
    // `--pages` leaves out among them.
    if args.comments {
        let notes =
            budget.spend_whole(|b| fluree_doc_pdf::annot::annotations(&raw, doc.pages.len(), b));
        match notes {
            Ok(mut annotations) => {
                fluree_doc_pdf::annot::drop_quoting_markups(&mut annotations, &doc.pages);
                annotations.retain(|n| pages.is_none_or(|keep| keep.contains(&n.page)));
                fluree_doc_pdf::annot::place(
                    &mut a.elements,
                    fluree_doc_pdf::annot::elements(&annotations),
                );
            }
            // Said under `-q` too: notes asked for and left out are text
            // the output cannot say it lacks, as a document read short is.
            Err(e) => {
                mark_short();
                say!("warning: {stem}: notes left out: {}", common::refused(&e));
            }
        }
    }
    // Page geometry travels with the graph: a bbox cannot be placed on a
    // rendered page without the size of the page it came from.
    let sizes = doc
        .pages
        .iter()
        .filter(|p| pages.is_none_or(|keep| keep.contains(&p.index)))
        .map(|p| {
            let (width, height) = p.display_size();
            fluree_doc_model::PageSize {
                index: p.index,
                width,
                height,
                folio: a.folios.get(p.index).cloned().flatten(),
            }
        })
        .collect();
    // After the tiers: a page or a region is unread only once whatever was
    // going to read it has run. Only on the pages asked for: one left out
    // was not read because nobody asked, which the output need not say.
    let asked = |page: usize| pages.is_none_or(|keep| keep.contains(&page));
    let mut unread = fluree_doc_pdf::unread_pages(&doc, &a.elements);
    unread.retain(|u| asked(u.index));
    let mut unread_regions = fluree_doc_pdf::unread_regions(&doc, &a.elements);
    unread_regions.retain(|u| asked(u.page));
    let mut warnings = fluree_doc_pdf::parse_warnings(&doc);
    warnings.retain(|w| asked(w.page));
    let mut ocr = fluree_doc_pdf::ocr::readings(&injected, &a.elements);
    // Nothing to drop while `--ocr` reads only the pages asked for and
    // `--ocr-words` injects only their readings. A second guard behind
    // those: an empty reading of a page left out has no element to tell it
    // is not wanted, and would otherwise be listed.
    ocr.retain(|r| r.page.is_none_or(asked));
    // Of the readings listed only, as of a placed picture: one of a page not
    // asked for, one set aside, or one a model's reading replaced says
    // nothing in the output.
    for (page, tag, n, words) in scores {
        if ocr.iter().any(|r| r.page == Some(page) && r.crop == tag) {
            let name = format!("{stem}_p{page}_{tag}.json");
            common::warn_scores_out_of_range(&name, n, words, quiet);
        }
    }
    let mut notes = fluree_doc_model::Notes {
        unread,
        unread_regions,
        warnings,
        // A page number identifies nothing, bare or as `Page 3 of 15`; the
        // rest of the running block is the document's own name for itself.
        running_text: a
            .furniture
            .iter()
            .filter(|(text, vary)| fluree_doc_pdf::furniture::says_something(text, *vary))
            .map(|(text, _)| text.clone())
            .collect(),
        info: fluree_doc_pdf::info::read(&raw),
        ocr,
        descriptions,
        attachments: embedded.iter().map(|f| f.info.clone()).collect(),
        ..Default::default()
    };
    if let (Some(note), false) = (notes.summary(), quiet) {
        say!("warning: {stem}: {note}");
    }
    past_limits(stem, &notes, args.format, quiet);
    if !quiet {
        for line in parse_warning_lines(&notes.warnings) {
            say!("warning: {stem}: {line}");
        }
    }
    let asked_pages = doc.pages.iter().filter(|p| asked(p.index)).count();
    if let Some(why) = read_nothing(doc.pages.len(), asked_pages, &a.elements, &notes) {
        if args.strict {
            return Err(why);
        }
        if !quiet {
            say!("warning: {stem}: {why}");
        }
    }
    // The regions were said on stderr. A region may hold content or may
    // be a photograph a probe took for text, so the output lists them only
    // for a caller who asks: a graph store would keep the list as a fact
    // about the document, and it is one about this run.
    if !args.unread_regions {
        notes.unread_regions.clear();
    }
    Ok(render(a.elements, src, args, sizes, &notes))
}

/// A PDF's figures and photographs described by the configured reader
/// ([`fluree_doc_pdf::describe::plan`]): each cut from its page's render,
/// one page at a time, prepared and charged to what one document sends
/// ([`fluree_doc_image::describe::crop_request`]), sent, and each
/// description placed after its figure; a photograph with no figure around
/// it gets one, where its description was kept. The readings, for the
/// notes.
#[allow(clippy::too_many_arguments)]
fn describe_pdf(
    stem: &str,
    a: &mut fluree_doc_pdf::document::Analysis,
    doc: &fluree_doc_pdf::Document,
    pdf: &hayro_syntax::Pdf,
    pages: Option<&[usize]>,
    injected: &[fluree_doc_pdf::ocr::Injected],
    options: &fluree_doc_image::describe::Options,
    cfg: &TierConfig,
    quiet: bool,
) -> Vec<fluree_doc_model::DescriptionReading> {
    use fluree_doc_image::describe::{self, Declined};
    let plan = fluree_doc_pdf::describe::plan(
        doc,
        &a.elements,
        &a.figures,
        pages,
        options.allowance.images,
    );
    // Left out by choice: named under `--verbose`, as a placed picture is.
    if cfg.verbose && !quiet {
        for (name, why) in &plan.declined {
            let why = match *why {
                "small" => format!(
                    "its pixels are under the {} × {} a model is sent",
                    fluree_doc_model::MIN_SHORT_SIDE_PX,
                    fluree_doc_model::MIN_LONG_SIDE_PX
                ),
                _ => "a scanned page, which OCR reads".to_string(),
            };
            say!("note: {stem}_{name}: not described: {why}");
        }
    }
    let mut declined: Vec<(String, Declined)> = Vec::new();
    declined.extend((0..plan.past).map(|_| (String::new(), Declined::PastAllowance)));
    let mut left = options.allowance;
    let mut requests = Vec::new();
    fluree_doc_pdf::describe::for_each_crop(pdf, doc, &plan, |c, pixels| {
        // Spent: the rest are counted, not shrunk and encoded for nothing.
        if left.is_spent() {
            declined.push((c.name.clone(), Declined::PastAllowance));
            return;
        }
        // Decided by what OCR read in it where OCR read it: a drawing's
        // text is the layer's, and nothing OCR read is weighed for it.
        let read = (!c.drawing)
            .then(|| describe::OcrEvidence::of_region(injected, c.page, &c.bbox))
            .flatten();
        let asked = describe::crop_request(
            &c.name,
            c.page,
            c.figures.clone(),
            pixels,
            c.drawing,
            read.as_ref(),
            options,
            &mut left,
        );
        match asked {
            Ok(r) => requests.push(r),
            Err(why) => declined.push((c.name.clone(), why)),
        }
    });
    report_declined(stem, &declined, cfg.verbose, quiet);
    let described =
        crate::escalate::describe::describe(stem, requests, &cfg.config, cfg.verbose, quiet);
    let figures: Vec<&str> = (described.elements.iter())
        .filter_map(|e| e.describes.as_deref().map(String::as_str))
        .collect();
    fluree_doc_pdf::describe::insert_figures(&mut a.elements, &plan, &figures);
    describe::place(&mut a.elements, described.elements);
    let mut readings = described.readings;
    fluree_doc_pdf::describe::forget_unplaced_figures(&mut readings, &plan);
    readings
}

/// The pictured pages of an XPS document nothing read (`unread`) that the
/// configured model is sent, each by its crop with its bytes, in page
/// order: at most `max` of them (`escalation.max_crops`, 0 for no limit) and
/// `most` bytes ([`MOST_BYTES_SENT_TO_MODEL`]), counted as a figure's image
/// is, by the bytes that go out (a GIF's or a BMP's, the PNG it is sent as,
/// made within `budget`: [`crate::escalate::sent_size`]); a page past the
/// bytes is left for the next. Those past either are counted, for the
/// notes, and a page past `max` is not read. A page whose picture cannot be
/// read, or is of no format a model is sent (JPEG XR), or cannot go as a
/// PNG, is warned of and takes no place among the `max`. A page's picture
/// is read to be told, at most [`fluree_doc_xps::MAX_PART_BYTES`], and
/// dropped when it is not sent: the pages a model is sent are held in
/// memory until it is.
fn xps_pages_to_send(
    stem: &str,
    pictured: &[(usize, &fluree_doc_xps::PageImage)],
    unread: &std::collections::HashSet<usize>,
    image: &dyn Fn(&fluree_doc_xps::PageImage) -> Result<Vec<u8>, String>,
    (max, most): (usize, u64),
    budget: &mut fluree_doc_model::budget::Budget,
    quiet: bool,
) -> PagesToSend {
    let mut out = PagesToSend::default();
    for (page, img) in pictured.iter().filter(|(p, _)| unread.contains(p)) {
        if max != 0 && out.sent.len() >= max {
            out.over_budget += 1;
            continue;
        }
        let crop = format!("p{page}_full");
        let read = image(img).and_then(|b| {
            let size = crate::escalate::sent_size(&b, budget)?;
            Ok((b, size))
        });
        match read {
            Ok((_, size)) if out.counted.bytes.saturating_add(size) > most => out.over_bytes += 1,
            Ok((b, size)) => {
                out.counted.images += 1;
                out.counted.bytes += size;
                out.sent.push((crop, b));
            }
            Err(e) => {
                if !quiet {
                    say!("warning: {stem}_{crop}: {e}");
                }
            }
        }
    }
    out
}

/// The pictured pages of an XPS document the configured model is sent
/// ([`xps_pages_to_send`]).
#[derive(Default)]
struct PagesToSend {
    /// Each page's crop name and its picture's bytes.
    sent: Vec<(String, Vec<u8>)>,
    /// What they count for against the figures' images sent after them.
    counted: SentToModel,
    /// The pages past `escalation.max_crops`.
    over_budget: usize,
    /// The pages past the bytes one document sends.
    over_bytes: usize,
}

/// An XPS or OpenXPS document: its pages' glyphs laid out by the PDF
/// pipeline, as a PDF's are, with their geometry.
///
/// A page that is only a picture (a screen printed to XPS) routes as a
/// scanned PDF page does, and is read the ways one is: by OCR (`--ocr`,
/// which reads the picture's own pixels; `--ocr-words`,
/// `<stem>_p<N>_full.json`), by a reading someone already has
/// (`--tier-results`, `<stem>_p<N>_full.json`), or by the configured model,
/// sent the picture's bytes. A page nothing read is listed unread.
fn convert_xps(
    data: &[u8],
    src: &Source,
    cfg: &TierConfig,
    args: &ConvertArgs,
    pages: Option<&[usize]>,
    quiet: bool,
) -> Result<Rendered, String> {
    use fluree_doc_pdf::ocr::{Crop, WordReading};
    let stem = src.stem;
    let xps = fluree_doc_xps::parse(data).map_err(|e| common::refused(&e))?;
    let mut doc = xps.doc.clone();
    let asked = |page: usize| pages.is_none_or(|keep| keep.contains(&page));
    let image = |img: &fluree_doc_xps::PageImage| fluree_doc_xps::read_image(data, &img.part);
    // Every page's crops, for the pictures none is cut from (below), and
    // the crops of the pages kept, which are read.
    let all_plans = common::xps_crop_plans(&xps, None);
    let plans: Vec<common::XpsCropPlan<'_>> = all_plans
        .iter()
        .filter(|p| asked(p.page))
        .cloned()
        .collect();
    // The pages that are pictures nothing else on them reads: the router
    // sends them to a reader as it would a scan.
    let pictured: Vec<(usize, &fluree_doc_xps::PageImage)> = plans
        .iter()
        .filter(|p| p.crop == Crop::Page)
        .map(|p| (p.page, p.image))
        .collect();
    let injected = if let Some(engine) = &cfg.ocr {
        // The picture's own pixels, whole for a page that is a picture, in
        // part under each raster region of a page of text, its words placed
        // where it is drawn; each crop read as it is cut, a page's pictures
        // at a time.
        let mut readings = Vec::new();
        let failed = common::xps_crops(data, &plans, &mut |c| {
            let name = format!("{stem}_p{}_{}", c.page, c.crop.tag());
            match engine.0.read(&c.pixels) {
                Ok(r) => {
                    let r = fluree_doc_xps::reading_on_page(
                        r,
                        &c.bbox,
                        c.pixels.width,
                        c.pixels.height,
                    );
                    readings.push((c.page, c.crop, r));
                }
                Err(e) => {
                    if !quiet {
                        say!("warning: --ocr: {name}: {e}");
                    }
                }
            }
        });
        for e in failed {
            if !quiet {
                say!("warning: --ocr: {stem}: {e}");
            }
        }
        let injected = fluree_doc_pdf::ocr::inject(&mut doc, &readings);
        report_ocr(stem, "--ocr", &injected, cfg.verbose, quiet);
        injected
    } else if let Some(dir) = cfg.ocr_words.as_deref() {
        let mut readings: Vec<(usize, Crop, WordReading)> =
            common::ocr_readings(dir, stem, &doc, quiet);
        readings.retain(|(page, _, _)| asked(*page));
        // A crop is of the picture's own pixels, not of the page: its words
        // are placed by the box it shows, as `--ocr` places them, so the
        // three steps read what `--ocr` reads. A reading of no crop this
        // document has is placed as a PDF page's is.
        let readings: Vec<(usize, Crop, WordReading)> = readings
            .into_iter()
            .map(|(page, crop, reading)| {
                let plan = plans.iter().find(|p| p.page == page && p.crop == crop);
                let (Some(plan), Some(w), Some(h)) = (plan, reading.width, reading.height) else {
                    return (page, crop, reading);
                };
                match plan.bbox(data) {
                    Ok(b) => {
                        let (w, h) = (w.round() as u32, h.round() as u32);
                        (
                            page,
                            crop,
                            fluree_doc_xps::reading_on_page(reading, &b, w, h),
                        )
                    }
                    Err(e) => {
                        if !quiet {
                            say!("warning: --ocr-words: {stem}_p{page}_{}: {e}", crop.tag());
                        }
                        (page, crop, reading)
                    }
                }
            })
            .collect();
        let injected = fluree_doc_pdf::ocr::inject(&mut doc, &readings);
        report_ocr(stem, "--ocr-words", &injected, cfg.verbose, quiet);
        injected
    } else {
        Vec::new()
    };
    let opts = cfg.options_for();
    let mut a = fluree_doc_pdf::document::analyze_with(&mut doc, &[], &opts);
    let page_text: Vec<Vec<String>> = doc
        .pages
        .iter()
        .map(|p| fluree_doc_pdf::fidelity::page_lines(&p.glyphs))
        .collect();
    // The regions a screen pasted into a page of text fills, as a PDF's.
    let screens = common::pasted_regions(&a.elements, &doc.pages);
    common::apply_tiers(
        cfg.tier_results.as_deref(),
        cfg.structure_results.as_deref(),
        cfg.emit_anchors,
        stem,
        &mut a.elements,
        &page_text,
        &a.furniture,
        &screens,
    );
    // The configured model, for a pictured page nothing read yet, sent the
    // picture as it is, within the document's `escalation.max_crops`; what
    // it is sent is counted against the figures' images (below).
    let mut to_model = SentToModel::default();
    // The document's: a GIF or a BMP made a PNG to be sent is charged to it
    // while it is made, a page's picture as a figure's image, then what the
    // figures' readings make.
    let mut budget = fluree_doc_model::budget::Budget::default();
    if cfg.escalate && cfg.tier_results.is_none() {
        let unread: std::collections::HashSet<usize> =
            fluree_doc_pdf::unread_pages(&doc, &a.elements)
                .iter()
                .map(|u| u.index)
                .collect();
        let max = cfg.config.escalation.max_crops;
        let PagesToSend {
            sent,
            counted,
            over_budget,
            over_bytes,
        } = xps_pages_to_send(
            stem,
            &pictured,
            &unread,
            &image,
            (max, MOST_BYTES_SENT_TO_MODEL),
            &mut budget,
            quiet,
        );
        to_model = counted;
        if !quiet {
            for note in not_sent_notes(stem, over_budget, over_bytes, max) {
                say!("{note}");
            }
        }
        if !sent.is_empty() {
            let crops: Vec<&str> = sent.iter().map(|(c, _)| c.as_str()).collect();
            match crate::escalate::read_images(
                Path::new(stem),
                &crops,
                &mut |i| Ok(std::borrow::Cow::Borrowed(sent[i].1.as_slice())),
                &mut budget,
                &cfg.config,
                cfg.verbose,
            ) {
                // A picture read and found to hold no text leaves its page
                // unread, as a page of a PDF is left.
                Ok(read) => {
                    for (crop, e) in &read.failures {
                        if !quiet {
                            say!("warning: {stem}_{crop}: the configured model: {e}");
                        }
                    }
                    fluree_doc_pdf::arbiter::splice_with_page(
                        &mut a.elements,
                        stem,
                        &read.readings,
                        None,
                        &page_text,
                    );
                }
                Err(e) => {
                    if !quiet {
                        say!("warning: {stem}: the configured model: {e}");
                    }
                }
            }
        }
    }
    // Each picture no crop of its page reads (one beside a page's own
    // picture, one a page of text holds outside its routed regions or
    // under a larger one, any on a page the router reads as text): a
    // figure where it is drawn, its image read whole as a DOCX picture's
    // is, from the package opened once, its text placed after the figure.
    // Numbered through the whole document, whatever `--pages` keeps, so a
    // figure's crop and words go by the name `render-routed` gives them;
    // only those on the pages kept are read.
    let placed = common::xps_figure_pictures(&xps, &all_plans);
    let mut media = fluree_doc_xps::place_figures(&mut a.elements, &placed, &mut budget)
        .map_err(|e| common::refused(&fluree_doc_xps::XpsError::TooLarge(e)))?;
    if pages.is_some() {
        let kept: std::collections::HashSet<&str> = a
            .elements
            .iter()
            .filter(|e| asked(e.page))
            .filter_map(|e| e.figure.as_deref())
            .collect();
        media.retain(|m| kept.contains(m.figure.as_str()));
    }
    let pictures = if media.is_empty() {
        ImagesRead::default()
    } else {
        let pkg = fluree_doc_ooxml::Package::open(data)
            .map_err(|e| common::refused(&fluree_doc_xps::XpsError::Zip(e)))?;
        let pkg = std::cell::RefCell::new(pkg);
        // Within what one document sends, the pictured pages counted.
        let images = Images {
            sent: to_model,
            ..Images::of(stem, cfg, quiet)
        };
        read_media_with(
            &images,
            media,
            &mut |part| fluree_doc_ooxml::read_media_head(&mut pkg.borrow_mut(), part),
            &mut |part| fluree_doc_ooxml::read_media(&mut pkg.borrow_mut(), part),
            &mut budget,
        )
    };
    fluree_doc_image::place_after_figures(&mut a.elements, pictures.read);
    if pages.is_some() {
        a.elements.retain(|e: &Element| asked(e.page));
    }
    // Its tables' copies, as a PDF's are (`spend_table_copies`), from a
    // budget of their own: what the package's pages take is bounded by the
    // reader's own bounds, not spent from one.
    fluree_doc_pdf::spend_table_copies(
        &mut doc,
        &mut a.elements,
        &mut fluree_doc_pdf::PageBudget::default(),
    )
    .map_err(|e| common::refused(&fluree_doc_xps::XpsError::TooLarge(e)))?;
    // Once the document is read short, as a PDF's.
    let (first, last) = running_pages(pages, &doc);
    fluree_doc_pdf::furniture::keep_running(&mut a.elements, &a.running, first, last);
    fluree_doc_pdf::ocr::mark_provenance(&mut a.elements, &injected);
    let sizes = doc
        .pages
        .iter()
        .filter(|p| asked(p.index))
        .map(|p| fluree_doc_model::PageSize {
            index: p.index,
            width: p.width,
            height: p.height,
            folio: a.folios.get(p.index).cloned().flatten(),
        })
        .collect();
    let mut unread = fluree_doc_pdf::unread_pages(&doc, &a.elements);
    unread.retain(|u| asked(u.index));
    let mut unread_regions = fluree_doc_pdf::unread_regions(&doc, &a.elements);
    unread_regions.retain(|u| asked(u.page));
    let mut ocr = fluree_doc_pdf::ocr::readings(&injected, &a.elements);
    ocr.retain(|r| r.page.is_none_or(asked));
    // A page part that would not read, read as blank.
    let mut warnings = fluree_doc_pdf::parse_warnings(&doc);
    warnings.retain(|w| asked(w.page));
    let mut notes = fluree_doc_model::Notes {
        unread,
        unread_regions,
        running_text: a
            .furniture
            .iter()
            .filter(|(text, _)| fluree_doc_pdf::furniture::names_something(text))
            .map(|(text, _)| text.clone())
            .collect(),
        info: xps.info.clone(),
        ocr,
        warnings,
        unread_images: pictures.unread,
        descriptions: pictures.descriptions,
        ..Default::default()
    };
    notes.ocr.extend(pictures.ocr);
    if let (Some(note), false) = (notes.summary(), quiet) {
        say!("warning: {stem}: {note}");
    }
    past_limits(stem, &notes, args.format, quiet);
    if !quiet {
        for line in parse_warning_lines(&notes.warnings) {
            say!("warning: {stem}: {line}");
        }
    }
    let asked_pages = doc.pages.iter().filter(|p| asked(p.index)).count();
    if let Some(why) = read_nothing(doc.pages.len(), asked_pages, &a.elements, &notes) {
        if args.strict {
            return Err(why);
        }
        if !quiet {
            say!("warning: {stem}: {why}");
        }
    }
    // The regions were said on stderr. A region may hold content or may
    // be a photograph a probe took for text, so the output lists them only
    // for a caller who asks: a graph store would keep the list as a fact
    // about the document, and it is one about this run.
    if !args.unread_regions {
        notes.unread_regions.clear();
    }
    Ok(render(a.elements, src, args, sizes, &notes))
}

/// How many pages a parser warning names on stderr; `doc:parseWarnings`
/// lists them all.
const LISTED_PAGES: usize = 10;

/// One line per kind of parser warning, naming its pages (1-based, the
/// first [`LISTED_PAGES`] of them) and what it costs the output.
fn parse_warning_lines(warnings: &[fluree_doc_model::ParseWarning]) -> Vec<String> {
    let mut kinds: Vec<&str> = warnings.iter().map(|w| w.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    kinds
        .into_iter()
        .map(|kind| {
            let all: Vec<usize> = warnings
                .iter()
                .filter(|w| w.kind == kind)
                .map(|w| w.page + 1)
                .collect();
            let mut pages: Vec<String> = all
                .iter()
                .take(LISTED_PAGES)
                .map(usize::to_string)
                .collect();
            if all.len() > LISTED_PAGES {
                pages.push(format!("and {} more", all.len() - LISTED_PAGES));
            }
            let what = match kind {
                "ImageDecodeFailure" => "an image could not be decoded; what it shows is missing",
                "MissingPagePart" => "the page's part is missing or unreadable; read as blank",
                // Any other kind the interpreter may name (it declares
                // `UnsupportedFont`, but never reports it).
                _ => "the parser reported a problem",
            };
            format!(
                "{kind} on page{} {}: {what}",
                if all.len() == 1 { "" } else { "s" },
                pages.join(", ")
            )
        })
        .collect()
}

/// Why a PDF's output holds nothing at all, when it does: no element, and
/// nothing reported unread.
///
/// Every page the router can tell carries content is reported unread when
/// nothing read it, so an output that is empty *and* reports nothing is a
/// document with no text layer and no image: blank, its text drawn as
/// vector outlines (the router does not count drawing operations), or one
/// the parser could not open properly: a page tree that loops or nests
/// past what the parser follows, or a reference one flipped bit broke, all
/// come out as a valid, empty document. They cannot be told apart from
/// here, and a batch must not take any of them for a successful parse in
/// silence.
///
/// `pages` is the document's page count, `asked` how many of them `--pages`
/// kept. A selection that keeps none of them read nothing either: page
/// numbers past the end of a document, in a batch, must not pass in silence.
fn read_nothing(
    pages: usize,
    asked: usize,
    elements: &[Element],
    notes: &fluree_doc_model::Notes,
) -> Option<String> {
    if !elements.is_empty() || !notes.unread.is_empty() || !notes.unread_regions.is_empty() {
        return None;
    }
    Some(match (pages, asked) {
        (0, _) => "nothing was read: no page was found (the file may be damaged)".into(),
        (n, 0) => format!(
            "nothing was read: --pages selects none of its {n} page{}",
            if n == 1 { "" } else { "s" }
        ),
        (_, n) => format!(
            "nothing was read: {n} page{} with no text layer and no image \
             (blank, drawn as vector outlines, or damaged)",
            if n == 1 { "" } else { "s" }
        ),
    })
}

/// Take the crops the analysis asks for, have `read` read them, and splice
/// what it returned into that analysis.
///
/// The crops are the analysis's own anchors
/// ([`fluree_doc_pdf::escalate::crops_at_anchors`]), so each reading fills
/// the anchor its crop was named after; `extracted`, the document before
/// the analysis changed it, chooses the whole pages. A table the
/// `--structure-results` veto would keep deterministic whatever the model
/// read is left out.
///
/// The splice runs even when `read` returned nothing: the analysis carries an
/// anchor for every crop it could have asked for, and a crop goes unread when
/// `--pages` or `escalation.max_crops` leaves it out or the reader finds
/// nothing printed on it. The splice is what drops an anchor no reading
/// answers, so skipping it would print the bare token where nobody asked for
/// one. With `--emit-anchors` the splice keeps it, on purpose.
///
/// `read` is the reader `convert` calls, taken as an argument so a test can
/// stand one in without the network. It is handed the crops
/// [`crate::escalate::to_read`] leaves: those on the pages `pages` names,
/// within `escalation.max_crops`, ranked by the reasons they were chosen for.
#[allow(clippy::too_many_arguments)]
fn read_in_run(
    a: &mut fluree_doc_pdf::document::Analysis,
    extracted: &fluree_doc_pdf::Document,
    cfg: &TierConfig,
    stem: &str,
    page_text: &[Vec<String>],
    screens: &std::collections::HashSet<String>,
    pages: Option<&[usize]>,
    read: impl FnOnce(
        fluree_doc_pdf::escalate::CropJobs,
        &fluree_doc_pdf::escalate::CropHints,
    ) -> Result<fluree_doc_pdf::escalate::Readings, String>,
) -> Result<(), String> {
    let hints = crate::escalate::jobs::hints(cfg);
    // A table the structure readings veto keeps its grid whatever the model
    // reads, so reading it would be paid for and thrown away, and take the
    // place of a crop under `escalation.max_crops`. One backend for the
    // choice and the splice, which read the same structure files.
    let structure = common::structure_backend(cfg.structure_results.as_deref());
    let structure = structure
        .as_ref()
        .map(|s| s as &dyn fluree_doc_pdf::arbiter::TierBackend);
    let (jobs, reasons) = crate::escalate::jobs::at_anchors(extracted, a, stem, &hints, structure);
    let jobs = crate::escalate::to_read(
        std::path::Path::new(stem),
        jobs,
        &reasons,
        &cfg.config,
        pages,
    );
    let readings = read(jobs, &hints)?;
    common::splice(
        cfg.emit_anchors,
        &mut a.elements,
        stem,
        &readings,
        structure,
        page_text,
        &a.furniture,
        screens,
    );
    Ok(())
}

/// A name per input for its outputs in one run: its stem, unless another
/// input shares it, then with its source extension (`report.docx`), then
/// numbered (`report.md (2)`) where even that repeats, as `a/report.md` and
/// `b/report.md` do. Allocated before any conversion starts, so no two
/// inputs write one file or one attachment directory. Compared without
/// case, as the file systems that ignore it would.
fn slots(files: &[PathBuf]) -> Vec<String> {
    let mut stems: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for f in files {
        *stems.entry(common::stem_of(f).to_lowercase()).or_default() += 1;
    }
    let mut taken = std::collections::HashSet::new();
    files
        .iter()
        .map(|f| {
            let stem = common::stem_of(f);
            let base = match f.extension().and_then(|x| x.to_str()) {
                Some(src) if stems[&stem.to_lowercase()] > 1 => format!("{stem}.{src}"),
                _ => stem.to_string(),
            };
            let mut slot = base.clone();
            let mut n = 2;
            while !taken.insert(slot.to_lowercase()) {
                slot = format!("{base} ({n})");
                n += 1;
            }
            slot
        })
        .collect()
}

#[expect(
    clippy::disallowed_methods,
    reason = "the command's document, written as it is, not a message about it"
)]
fn write_out(out: &Rendered, dst: Option<&Path>) -> i32 {
    let (written, to) = match dst {
        Some(p) => (out.write_file(p), p.display().to_string()),
        None => (out.write_to(std::io::stdout().lock()), "stdout".into()),
    };
    match written {
        Ok(()) => 0,
        Err(e) => {
            say!("error: writing {to}: {e}");
            1
        }
    }
}

fn ext(format: Format) -> &'static str {
    match format {
        Format::Md => "md",
        Format::Xhtml => "xhtml",
        Format::Json => "json",
        Format::Doco => "jsonld",
        Format::Text => "txt",
        Format::Conform => "conform.json",
    }
}

/// Parse a 1-based page-range list (`3`, `1-5`, `1,4,9-12`) into 0-based
/// page indices.
pub(crate) fn parse_pages(spec: &str) -> Result<Vec<usize>, String> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (lo, hi) = match part.split_once('-') {
            Some((a, b)) => (parse_page(a)?, parse_page(b)?),
            None => {
                let p = parse_page(part)?;
                (p, p)
            }
        };
        if lo > hi {
            return Err(format!("range '{part}' is descending"));
        }
        out.extend(lo - 1..hi);
    }
    if out.is_empty() {
        return Err("no pages selected".into());
    }
    Ok(out)
}

fn parse_page(s: &str) -> Result<usize, String> {
    match s.trim().parse::<usize>() {
        Ok(0) => Err("pages are 1-based".into()),
        Ok(n) => Ok(n),
        Err(_) => Err(format!("'{s}' is not a page number")),
    }
}

// The bench harness compatibility contract: `fdoc md <pdf>` must emit exactly
// what `convert <pdf>` emits, environment tiers applied, no page filter.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_is_listened_for_only_where_a_track_would_be_read_for_it() {
        use fluree_doc_media::subtitles as subs;
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fluree-doc-media/tests/fixtures/subs.mkv");
        let all = subs::subtitles(&std::fs::read(file).unwrap());
        // A track of `language`, whole unless `partial`.
        let track = |language: Option<&str>, default: bool, partial: bool| {
            let mut t = all.tracks[0].clone();
            t.language = language.map(String::from);
            (t.default, t.forced, t.hearing_impaired) = (default, false, false);
            t.cues.truncate(1);
            (t.cues[0].start_ms, t.cues[0].end_ms) = (0, if partial { 10 } else { 60_000 });
            t
        };
        let decides = |tracks: Vec<subs::TextTrack>, any: bool| {
            let mut s = all.clone();
            (s.tracks, s.audio_language, s.duration_ms) = (tracks, None, Some(60_000));
            let decides = language_decides(&mut s, any);
            assert_eq!(s.audio_language, None);
            decides
        };
        let (fr, en) = (
            track(Some("fr"), true, false),
            track(Some("en"), false, false),
        );
        assert!(decides(vec![fr.clone(), en.clone()], false));
        assert!(decides(vec![fr.clone(), en.clone()], true));
        // One alone: the speech's, or a translation not to be read.
        assert!(decides(vec![en.clone()], false));
        assert!(!decides(vec![en], true), "read whatever is spoken");
        // Signs alone, or no language to choose by: nothing changes.
        assert!(!decides(vec![track(Some("en"), true, true)], false));
        assert!(!decides(vec![track(None, true, false)], false));
        assert!(!decides(vec![], false));
    }

    #[test]
    fn another_program_is_given_no_name_of_what_this_one_has_open() {
        let file = Path::new(env!("CARGO_MANIFEST_PATH"));
        assert!(decodable(file, false));
        assert!(!decodable(file, true), "its bytes are not those read");
        assert!(!decodable(Path::new("no such file"), false));
        for open in ["/dev/stdin", "/dev/fd/0", "/proc/self/exe"] {
            assert!(!decodable(Path::new(open), false), "{open}");
        }
    }

    // The bytes the PDF reader refuses are handed back as they were given,
    // not copied: with no plan, a record the size of the memory limit is
    // read after it, and a copy would hold it twice for a moment.
    #[test]
    fn the_bytes_the_pdf_reader_refuses_are_handed_back_not_copied() {
        let args = crate::commands::compat("f.xml".into(), crate::cli::Format::Md);
        let data = b"<record><title>T</title></record>".to_vec();
        let at = data.as_ptr();
        let Err((back, refusal)) = read_pdf(data, &TierConfig::default(), &args) else {
            panic!("read as a PDF");
        };
        assert_eq!(back.as_ptr(), at);
        assert!(!refusal.past_a_limit, "{}", refusal.message);
    }

    fn for_ocr(bytes: u64) -> Beside {
        Beside { bytes, what: "OCR" }
    }

    /// [`batch_jobs`] with each document counted at its whole budget, its
    /// input `input` bytes.
    fn batch_jobs_at(
        requested: usize,
        cores: usize,
        memory: Option<u64>,
        input: u64,
        beside: u64,
    ) -> (usize, Option<String>) {
        batch_jobs(
            requested,
            cores,
            memory,
            document_memory(input),
            for_ocr(beside),
        )
    }

    #[test]
    fn a_batch_runs_no_more_documents_at_once_than_memory_holds() {
        use fluree_doc_model::budget::MAX_MEMORY;
        // Room for three documents: -j 8 and one per core of 12 lowered.
        let doc = document_memory(0);
        let three = Some(3 * doc + (doc >> 1));
        let (jobs, why) = batch_jobs_at(8, 12, three, 0, 0);
        assert_eq!(jobs, 3);
        assert!(why.unwrap().starts_with("-j 8 lowered to 3: "));
        let (jobs, why) = batch_jobs_at(0, 12, three, 0, 0);
        assert_eq!(jobs, 3);
        assert!(why.unwrap().starts_with("-j 0 (one per core) lowered to 3"));
        // Within it: as asked, unsaid.
        assert_eq!(batch_jobs_at(2, 12, three, 0, 0), (2, None));
        assert_eq!(batch_jobs_at(0, 2, three, 0, 0), (2, None));
        // A budget each is not room enough: what goes with it counts.
        assert_eq!(batch_jobs_at(4, 12, Some(3 * MAX_MEMORY), 0, 0).0, 2);
        // Less than one document's room: still one.
        assert_eq!(batch_jobs_at(4, 12, Some(1 << 30), 0, 0).0, 1);
        // A smaller memory limit makes room for more.
        let mut small = fluree_doc_model::budget::Limits::default();
        small.memory = MAX_MEMORY / 4;
        let more =
            fluree_doc_model::budget::limited_to(small, || batch_jobs_at(8, 12, three, 0, 0));
        assert_eq!(more.0, 7);
        // But what goes with a budget does not shrink with it: under a
        // budget of 1 MiB, 4 GiB free holds three documents, not 2,730.
        let mut tiny = fluree_doc_model::budget::Limits::default();
        tiny.memory = 1 << 20;
        let four = Some(4u64 << 30);
        let (jobs, why) =
            fluree_doc_model::budget::limited_to(tiny, || batch_jobs_at(64, 12, four, 0, 0));
        assert_eq!(jobs, 3);
        assert!(why
            .unwrap()
            .ends_with("4096 MiB of memory free, 1281 MiB a document"));
        // And a document holds its input whole: inputs of 400 MiB at the
        // least make it two.
        let (jobs, _) = fluree_doc_model::budget::limited_to(tiny, || {
            batch_jobs_at(64, 12, four, 400 << 20, 0)
        });
        assert_eq!(jobs, 2);
        assert_eq!(batch_jobs_at(1, 12, Some(0), 0, 0), (1, None));
        // Not known: one per core for `-j 0`, else as many as asked, past
        // the cores (a batch waiting on the network).
        assert_eq!(batch_jobs_at(0, 6, None, 0, 0), (6, None));
        assert_eq!(batch_jobs_at(16, 6, None, 0, 0), (16, None));
    }

    #[test]
    fn the_memory_free_on_macos_counts_the_file_cache_the_system_drops() {
        // 48 GB in 16 KiB pages: 11.3 GiB free, inactive or speculative,
        // but 25.7 GiB not held by applications, wired or compressed.
        let report = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
            Pages free:                               30000.\n\
            Pages active:                           1200000.\n\
            Pages inactive:                          690000.\n\
            Pages speculative:                        20000.\n\
            Pages throttled:                              0.\n\
            Pages wired down:                        300000.\n\
            Pages purgeable:                          40000.\n\
            \"Translation faults\":                 123456789.\n\
            File-backed pages:                      1400000.\n\
            Anonymous pages:                        1000000.\n\
            Pages occupied by compressor:            200000.\n";
        let memory = 48u64 << 30;
        let not_held = memory - (1_000_000 - 40_000 + 300_000 + 200_000) * 16384;
        assert_eq!(
            macos_available(report, &format!("{memory}\n90\n")),
            Some(not_held)
        );
        // The kernel counting less free: its count.
        assert_eq!(
            macos_available(report, &format!("{memory}\n40\n")),
            Some(memory / 100 * 40)
        );
        // Without the kernel's level, the pages not held.
        assert_eq!(
            macos_available(report, &format!("{memory}\n")),
            Some(not_held)
        );
        // Without the memory size: free, inactive and speculative, as
        // before.
        let before = 740_000 * 16384;
        assert_eq!(macos_available(report, ""), Some(before));
        // On a report without anonymous pages, the kernel's share where
        // `sysctl` gives it, else free, inactive and speculative.
        let older = "Mach Virtual Memory Statistics: (page size of 4096 bytes)\n\
            Pages free: 10.\nPages inactive: 20.\nPages wired down: 5.\n";
        assert_eq!(macos_available(older, "8589934592\n"), Some(30 * 4096));
        assert_eq!(
            macos_available(older, "8589934592\n1\n"),
            Some(8589934592 / 100)
        );
        assert_eq!(macos_available("Pages free: 10.\n", ""), None);
        assert_eq!(
            macos_available("(page size of 4096 bytes)\nPages active: 3.\n", ""),
            None
        );
    }

    #[test]
    fn the_memory_free_on_a_loaded_48_gb_mac_is_the_kernels_share() {
        // What a 48 GB Mac printed under load, as it was sent: no
        // anonymous or compressor lines. Free, inactive and speculative
        // come to 11.1 GiB, leaving the file cache out; the kernel counts
        // 47 % free, 22.6 GiB, the cache in.
        let report = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
            Pages free:                                4389.\n\
            Pages active:                            724638.\n\
            Pages inactive:                          712397.\n\
            Pages speculative:                        11161.\n\
            Pages wired down:                        409513.\n\
            Pages purgeable:                              0.\n";
        let memory = 51_539_607_552u64;
        let free = macos_available(report, &format!("{memory}\n47\n")).unwrap();
        assert_eq!(free, memory / 100 * 47);
        assert_eq!(free >> 20, 23_101);
        // Sixteen one-page PDFs run sixteen at once in it.
        let one = ESTIMATE_BASE + 128 * 30_000;
        assert_eq!(batch_jobs(16, 12, Some(free), one, for_ocr(0)), (16, None));
    }

    #[test]
    fn a_batch_sets_aside_what_its_ocr_engine_may_take() {
        // Room for three documents and a half; an engine that may take one
        // document's worth leaves room for two.
        let doc = document_memory(0);
        let free = Some(3 * doc + (doc >> 1));
        let (jobs, why) = batch_jobs_at(8, 12, free, 0, doc);
        assert_eq!(jobs, 2);
        assert!(why.unwrap().contains(&format!(
            "MiB of memory free, {} MiB of it for OCR",
            doc >> 20
        )));
        // An engine that may take more than is free still leaves one, and
        // the note does not say it takes more than there is.
        let (jobs, why) = batch_jobs_at(8, 12, Some(doc), 0, 2 * doc);
        assert_eq!(jobs, 1);
        assert!(why.unwrap().ends_with(&format!(
            "{} MiB of memory free, less than the {} MiB set aside for OCR, {} MiB a document",
            doc >> 20,
            (2 * doc) >> 20,
            doc >> 20
        )));
        // Nor is a document admitted into what is set aside.
        let room = Admission::new(free, for_ocr(doc));
        let held = (room.try_admit(doc).unwrap(), room.try_admit(doc).unwrap());
        assert!(room.try_admit(doc).is_none());
        drop(held);
        // Free memory not known: one per core for `-j 0`, whatever the engine.
        assert_eq!(batch_jobs_at(0, 6, None, 0, doc), (6, None));
    }

    #[test]
    fn a_batch_counts_each_document_by_its_content() {
        use crate::commands::content::Content;
        let mib = 1u64 << 20;
        let stored = Content::default();
        // A small file: the least a document takes.
        assert_eq!(job_need(10_000, &stored), ESTIMATE_BASE + 1_280_000);
        // A zip container by what its parts inflate to, where that counts
        // more than its file.
        let parts = |n| Content {
            unzipped: n,
            ..Content::default()
        };
        assert_eq!(
            job_need(mib, &parts(20 * mib)),
            ESTIMATE_BASE + 48 * 20 * mib
        );
        assert_eq!(job_need(mib, &parts(mib)), ESTIMATE_BASE + 128 * mib);
        // An image by its pixels decoded, within the most decoded.
        let pixels = Content {
            pixels: 1000 * 1000,
            ..Content::default()
        };
        assert_eq!(
            job_need(mib, &pixels),
            ESTIMATE_BASE + 128 * mib + 8_000_000
        );
        // By its elements and cells, where they cost more than its bytes.
        let nodes = Content {
            nodes: 300 * mib,
            ..Content::default()
        };
        assert_eq!(job_need(mib, &nodes), ESTIMATE_BASE + 300 * mib);
        // An e-mail beside the largest file it carries.
        let carrying = Content {
            carried: 800 * mib,
            ..Content::default()
        };
        assert_eq!(
            job_need(mib, &carrying),
            ESTIMATE_BASE + 128 * mib + 800 * mib
        );
        // Never more than a whole budget, and at it where it is not known.
        let whole = document_memory(100 * mib);
        assert_eq!(job_need(100 * mib, &stored), whole);
        assert_eq!(job_need(mib, &parts(u64::MAX)), document_memory(mib));
        let unknown = Content {
            unknown: true,
            ..Content::default()
        };
        assert_eq!(job_need(mib, &unknown), document_memory(mib));
        // Sixteen small PDFs with 11.3 GiB free run sixteen at once, where
        // each counted at its whole budget ran two.
        let free = Some(11_571 * mib);
        assert_eq!(
            batch_jobs(16, 16, free, ESTIMATE_BASE, for_ocr(0)),
            (16, None)
        );
        assert_eq!(batch_jobs_at(16, 16, free, 0, 0).0, 3);
        let room = Admission::new(free, for_ocr(0));
        let small = job_need(30_000, &stored);
        let held: Vec<_> = (0..16).map(|_| room.try_admit(small).unwrap()).collect();
        assert_eq!(held.len(), 16);
    }

    #[test]
    fn free_memory_is_read_from_proc() {
        let meminfo =
            "MemTotal:       65536000 kB\nMemFree:  1000 kB\nMemAvailable:   48000000 kB\n";
        assert_eq!(mem_available(meminfo), Some(48_000_000 * 1024));
        assert_eq!(mem_available("MemTotal: 1 kB\n"), None);
        let limits = "Limit                     Soft Limit           Hard Limit           Units\n\
                      Max stack size            8388608              unlimited            bytes\n\
                      Max address space         4096000000           unlimited            bytes\n";
        assert_eq!(address_space(limits), Some(4_096_000_000));
        let unlimited =
            "Max address space         unlimited            unlimited            bytes\n";
        assert_eq!(address_space(unlimited), None);
    }

    #[test]
    fn a_batch_admits_each_document_by_its_own_size() {
        // Room for three small documents: a large input waits for room,
        // runs alone if it needs it, and leaves the others their `-j`.
        let small = document_memory(0);
        let room = Admission::new(Some(3 * small + (small >> 1)), for_ocr(0));
        let a = room.try_admit(small).unwrap();
        let b = room.try_admit(small).unwrap();
        let large = document_memory(2 << 30);
        assert!(room.try_admit(large).is_none());
        let c = room.try_admit(small).unwrap();
        assert!(room.try_admit(small).is_none());
        drop((a, b, c));
        // Alone, whatever it needs: past the room, nothing runs beside it.
        let l = room.try_admit(4 * large).unwrap();
        assert!(room.try_admit(1).is_none());
        drop(l);
        assert!(room.try_admit(small).is_some());
        // The memory not known: every document at once.
        let unknown = Admission::new(None, for_ocr(0));
        let held: Vec<_> = (0..10).map(|_| unknown.try_admit(large).unwrap()).collect();
        assert_eq!(held.len(), 10);
        // A worker waiting is woken as one before it finishes.
        let room = Admission::new(Some(small), for_ocr(0));
        let first = room.admit(small);
        std::thread::scope(|s| {
            let waiting = s.spawn(|| drop(room.admit(small)));
            std::thread::sleep(std::time::Duration::from_millis(20));
            drop(first);
            waiting.join().unwrap();
        });
        // And the workers are counted at the smallest input: one 2 GiB file
        // among small ones lowers no `-j`.
        let free = Some(3 * small + (small >> 1));
        assert_eq!(batch_jobs_at(3, 12, free, 0, 0), (3, None));
    }

    #[test]
    fn a_page_limit_past_the_trees_bound_is_counted_in_a_documents_memory() {
        let mut l = fluree_doc_model::budget::Limits::default();
        l.pages = 1_250_000;
        let more = fluree_doc_model::budget::limited_to(l, || document_memory(0));
        assert_eq!(
            more - document_memory(0),
            1_000_000 * fluree_doc_pdf::page_tree::PAGE_TREE_PAGE_BYTES
        );
    }

    #[test]
    fn a_control_groups_limit_bounds_the_memory_free() {
        use std::collections::HashMap;
        let fs = |files: &[(&str, &str)]| {
            let files: HashMap<String, String> = files
                .iter()
                .map(|(p, c)| (p.to_string(), c.to_string()))
                .collect();
            move |p: &str| files.get(p).cloned()
        };
        // cgroup v2: the group's limit less its use, and a group above with
        // less left wins; the root has no limit, a group may say `max`.
        let v2 = "0::/user.slice/batch.scope\n";
        let read = fs(&[
            (
                "/sys/fs/cgroup/user.slice/batch.scope/memory.max",
                "3221225472\n",
            ),
            (
                "/sys/fs/cgroup/user.slice/batch.scope/memory.current",
                "221225472\n",
            ),
            ("/sys/fs/cgroup/user.slice/memory.max", "max\n"),
            ("/sys/fs/cgroup/user.slice/memory.current", "9000000000\n"),
        ]);
        assert_eq!(cgroup_headroom(v2, &read), Some(3_000_000_000));
        let read = fs(&[
            (
                "/sys/fs/cgroup/user.slice/batch.scope/memory.max",
                "3221225472\n",
            ),
            (
                "/sys/fs/cgroup/user.slice/batch.scope/memory.current",
                "221225472\n",
            ),
            ("/sys/fs/cgroup/user.slice/memory.max", "2000000000\n"),
            ("/sys/fs/cgroup/user.slice/memory.current", "1500000000\n"),
        ]);
        assert_eq!(cgroup_headroom(v2, &read), Some(500_000_000));
        // A container: its group at the mount's root, its path the host's.
        let container = "0::/system.slice/docker-1234.scope\n";
        let read = fs(&[
            ("/sys/fs/cgroup/memory.max", "3000000000\n"),
            ("/sys/fs/cgroup/memory.current", "1000000000\n"),
        ]);
        assert_eq!(cgroup_headroom(container, &read), Some(2_000_000_000));
        // Over its limit (pages it may reclaim): nothing left, not a wrap.
        let read = fs(&[
            ("/sys/fs/cgroup/memory.max", "1000\n"),
            ("/sys/fs/cgroup/memory.current", "2000\n"),
        ]);
        assert_eq!(cgroup_headroom("0::/\n", &read), Some(0));
        // Its file cache the kernel reclaims first is not counted as used:
        // 3.3 GB of a group's 3.4 GB is cache written and let go.
        let stat_v2 = "anon 90000000\nfile 3310000000\nkernel 4000000\n\
                       active_anon 80000000\ninactive_anon 0\n\
                       active_file 10000000\ninactive_file 3300000000\n\
                       shmem 0\n";
        let read = fs(&[
            ("/sys/fs/cgroup/batch.scope/memory.max", "9000000000\n"),
            ("/sys/fs/cgroup/batch.scope/memory.current", "3400000000\n"),
            ("/sys/fs/cgroup/batch.scope/memory.stat", stat_v2),
        ]);
        assert_eq!(
            cgroup_headroom("0::/batch.scope\n", &read),
            Some(8_900_000_000)
        );
        // More cache than use, as the counters are read apart: all of it
        // free, not a wrap.
        let read = fs(&[
            ("/sys/fs/cgroup/memory.max", "1000\n"),
            ("/sys/fs/cgroup/memory.current", "200\n"),
            ("/sys/fs/cgroup/memory.stat", "inactive_file 300\n"),
        ]);
        assert_eq!(cgroup_headroom("0::/\n", &read), Some(1000));
        // cgroup v1: the memory controller's line, its huge "no limit"
        // beside a real one.
        let v1 = "12:pids:/docker/abc\n4:cpu,cpuacct:/docker/abc\n\
                  9:memory:/docker/abc\n1:name=systemd:/docker/abc\n";
        let read = fs(&[
            (
                "/sys/fs/cgroup/memory/docker/abc/memory.limit_in_bytes",
                "3000000000\n",
            ),
            (
                "/sys/fs/cgroup/memory/docker/abc/memory.usage_in_bytes",
                "500000000\n",
            ),
            (
                "/sys/fs/cgroup/memory/memory.limit_in_bytes",
                "9223372036854771712\n",
            ),
            (
                "/sys/fs/cgroup/memory/memory.usage_in_bytes",
                "8000000000\n",
            ),
        ]);
        assert_eq!(cgroup_headroom(v1, &read), Some(2_500_000_000));
        // v1's cache is its hierarchy's, `total_inactive_file`; the group's
        // own `inactive_file` beside it is not what its use counts.
        let stat_v1 = "cache 2100000000\nrss 400000000\ninactive_file 5\n\
                       total_cache 2100000000\ntotal_rss 400000000\n\
                       total_inactive_file 2000000000\n";
        let read = fs(&[
            (
                "/sys/fs/cgroup/memory/docker/abc/memory.limit_in_bytes",
                "3000000000\n",
            ),
            (
                "/sys/fs/cgroup/memory/docker/abc/memory.usage_in_bytes",
                "2500000000\n",
            ),
            ("/sys/fs/cgroup/memory/docker/abc/memory.stat", stat_v1),
        ]);
        assert_eq!(cgroup_headroom(v1, &read), Some(2_500_000_000));
        // No limit anywhere, or no group: not known.
        let read = fs(&[
            ("/sys/fs/cgroup/memory.max", "max\n"),
            ("/sys/fs/cgroup/memory.current", "1000\n"),
        ]);
        assert_eq!(cgroup_headroom("0::/\n", &read), None);
        assert_eq!(cgroup_headroom("", &read), None);
        // A container of 3 GB on a host with 23 GB available: the
        // container's, and no more jobs than it leaves room for.
        let read = fs(&[
            ("/proc/meminfo", "MemAvailable:   23000000 kB\n"),
            ("/proc/self/cgroup", container),
            ("/sys/fs/cgroup/memory.max", "3000000000\n"),
            ("/sys/fs/cgroup/memory.current", "1000000\n"),
        ]);
        let free = free_memory_in(&read);
        assert_eq!(free, Some(2_999_000_000));
        let (jobs, why) = batch_jobs_at(4, 12, free, 0, 0);
        assert_eq!(jobs, 1);
        assert!(why.unwrap().contains("2860 MiB of memory free"));
        // Under an address space smaller still, that.
        let read = fs(&[
            ("/proc/meminfo", "MemAvailable:   23000000 kB\n"),
            ("/proc/self/cgroup", container),
            ("/sys/fs/cgroup/memory.max", "3000000000\n"),
            ("/sys/fs/cgroup/memory.current", "1000000\n"),
            (
                "/proc/self/limits",
                "Max address space         2000000000           unlimited            bytes\n",
            ),
        ]);
        assert_eq!(free_memory_in(&read), Some(2_000_000_000));
    }

    #[test]
    fn an_emails_files_share_what_the_message_leaves() {
        use fluree_doc_model::budget::{
            text_cost, ELEMENT_BYTES, MAX_MEMORY, PART_BYTES, TEXT_BYTES,
        };
        let mail = "From: Alex Sample <alex@example.com>\r\nSubject: Orders\r\nMIME-Version: 1.0\r\n\
                    Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
                    --b\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n\
                    --b\r\nContent-Type: text/csv\r\nContent-Disposition: attachment; filename=\"orders.csv\"\r\n\r\n\
                    Customer,Amount\r\nAlex Sample,12.50\r\n--b--\r\n";
        let email = fluree_doc_email::parse(mail.as_bytes()).unwrap();
        let files: u64 = email.attachments.iter().map(|a| a.bytes.len() as u64).sum();
        assert!(files > 0);
        let text: u64 = email.elements.iter().map(|e| text_cost(&e.text)).sum();
        let held =
            email.elements.len() as u64 * ELEMENT_BYTES + text * TEXT_BYTES + files * PART_BYTES;
        assert_eq!(attachments_share(&email), MAX_MEMORY - held);
        // A share already given bounds it too.
        assert_eq!(
            fluree_doc_model::budget::within(held, || attachments_share(&email)),
            0
        );
        // The walk reads each file within that share, and so opens an
        // attached message within it too.
        let mut left = Vec::new();
        walk_carried(&email, &mut |_: &fluree_doc_email::AttachedFile, _| {
            left.push(fluree_doc_model::budget::Budget::default().memory_left());
            Some(Ok(()))
        });
        assert_eq!(left, [MAX_MEMORY - held]);
    }

    #[test]
    fn an_attachment_cannot_take_a_conversions_name() {
        let sha = fluree_doc_model::sha256_hex(b"invoice");
        let mut taken = std::collections::HashSet::new();
        for (name, saved) in [
            (format!("{sha}.md"), format!("_{sha}.md")),
            (
                format!("{}.json", sha.to_uppercase()),
                format!("_{}.json", sha.to_uppercase()),
            ),
            (sha.clone(), format!("_{sha}")),
            (format!("x/{sha}.md"), format!("_{sha} (2).md")),
            // Not 64 digits before the dot: the sender's name, as given.
            (format!("{}.md", &sha[..63]), format!("{}.md", &sha[..63])),
            (format!("{sha}0.md"), format!("{sha}0.md")),
            ("invoice.pdf".into(), "invoice.pdf".into()),
        ] {
            assert_eq!(file_name(Some(&name), 0, &mut taken), saved, "{name}");
        }
    }

    #[test]
    fn an_attachments_name_is_one_a_file_system_takes() {
        let mut taken = std::collections::HashSet::new();
        // A NUL, which no file system takes, failed the whole input.
        assert_eq!(
            file_name(Some("orders\0.csv"), 0, &mut taken),
            "orders_.csv"
        );
        assert_eq!(file_name(Some("a\nb.txt"), 1, &mut taken), "a_b.txt");
        // A name past what a file system takes is cut, its extension kept.
        let long = format!("{}.pdf", "é".repeat(400));
        let saved = file_name(Some(&long), 2, &mut taken);
        assert!(saved.len() <= MAX_FILE_NAME_BYTES, "{}", saved.len());
        assert!(saved.ends_with("é.pdf"), "{saved}");
        let dir = std::env::temp_dir().join(format!("fdoc-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["orders_.csv", "a_b.txt", saved.as_str()] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parser_warnings_read_as_one_line_a_kind() {
        let w = |page, kind: &str| fluree_doc_model::ParseWarning::new(page, kind, 1);
        let lines = parse_warning_lines(&[
            w(2, "ImageDecodeFailure"),
            w(0, "UnsupportedFont"),
            w(4, "ImageDecodeFailure"),
        ]);
        assert_eq!(
            lines,
            [
                "ImageDecodeFailure on pages 3, 5: an image could not be decoded; what it shows is missing",
                "UnsupportedFont on page 1: the parser reported a problem",
            ]
        );
        // A long document names its first pages, and counts the rest.
        let many: Vec<_> = (0..13).map(|p| w(p, "ImageDecodeFailure")).collect();
        let line = &parse_warning_lines(&many)[0];
        assert!(
            line.contains("pages 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, and 3 more:"),
            "{line}"
        );
        assert!(parse_warning_lines(&[]).is_empty());
    }

    #[test]
    fn an_image_the_model_found_no_text_in_was_read() {
        let mut placed = vec![
            Placed::new("m1".into(), None),
            Placed::new("m2".into(), None),
        ];
        for p in &mut placed {
            p.send = true;
        }
        let got = Ok(crate::escalate::ImagesRead {
            empty: vec!["m1".into()],
            failures: vec![(
                "m2".into(),
                crate::escalate::NotPng::Failed("refused".into()),
            )],
            ..Default::default()
        });
        settle(
            "report",
            placed.iter_mut(),
            &got,
            &mut fluree_doc_model::budget::Budget::default(),
            false,
            true,
        );
        assert!(placed[0].read.as_ref().is_some_and(Vec::is_empty));
        assert!(placed[0].failure.is_none());
        assert!(placed[1].read.is_none());
        assert_eq!(placed[1].failure, Some(("Failed", "refused".into())));
        // A reading that says, in prose, that the image holds no text has
        // nothing to place, and read it all the same.
        let mut placed = [Placed::new("m1".into(), None)];
        placed[0].send = true;
        let mut readings = fluree_doc_pdf::escalate::Readings::default();
        readings.insert(
            "m1".into(),
            "The image does not contain any printed text to transcribe.".into(),
        );
        let got = Ok(crate::escalate::ImagesRead {
            readings,
            ..Default::default()
        });
        settle(
            "report",
            placed.iter_mut(),
            &got,
            &mut fluree_doc_model::budget::Budget::default(),
            false,
            true,
        );
        assert!(placed[0].read.as_ref().is_some_and(Vec::is_empty));
        assert!(placed[0].failure.is_none());
    }

    #[test]
    fn an_image_refused_as_sent_for_the_budget_is_listed_past_the_memory_limit() {
        // Counted with room for its PNG, then refused when sent, the budget
        // having filled up meanwhile: past the memory limit, not Failed,
        // unless OCR read it.
        use crate::escalate::NotPng;
        use fluree_doc_model::budget::{Limit, TooLarge};
        let past = || TooLarge::new(Limit::Memory, 1, "memory").within("sending it as a PNG:");
        let mut placed = vec![
            Placed::new("m1".into(), Some(("NotTexty", String::new()))),
            Placed::new("m2".into(), None),
        ];
        placed[1].read = Some(Vec::new());
        for p in &mut placed {
            p.send = true;
        }
        let got = Ok(crate::escalate::ImagesRead {
            failures: vec![
                ("m1".into(), NotPng::PastBudget(past())),
                ("m2".into(), NotPng::PastBudget(past())),
            ],
            ..Default::default()
        });
        settle(
            "report",
            placed.iter_mut(),
            &got,
            &mut fluree_doc_model::budget::Budget::default(),
            false,
            true,
        );
        let (why, e) = placed[0].failure.clone().expect("not read, and why");
        assert_eq!(why, fluree_doc_model::past_limit_reason(Limit::Memory));
        assert!(e.starts_with("sending it as a PNG:"), "{e}");
        assert!(placed[0].read.is_none());
        // What OCR read of it stands.
        assert!(placed[1].read.is_some());
        assert!(placed[1].failure.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn an_output_file_is_written_whole_or_left_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("fdoc-write-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.md");
        std::fs::write(&path, "previous").unwrap();
        // Written whole, over the previous output, nothing left beside it.
        Rendered::Text("new".into()).write_file(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // The file replaced keeps its mode.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        Rendered::Text("newer".into()).write_file(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        Rendered::Text("new".into()).write_file(&path).unwrap();
        // A write that cannot be made leaves the previous output. Root
        // writes into a read-only directory, so there it is not tried.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let probe = dir.join(".probe");
        let root = std::fs::write(&probe, "").is_ok();
        let _ = std::fs::remove_file(&probe);
        let failed = (!root).then(|| Rendered::Text("lost".into()).write_file(&path));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        if let Some(failed) = failed {
            assert!(failed.is_err());
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn an_output_that_is_not_a_regular_file_is_written_where_it_points() {
        use std::os::unix::fs::FileTypeExt;
        let dir = std::env::temp_dir().join(format!("fdoc-write-through-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A device: nothing can be made beside it, so it is written to.
        Rendered::Text("gone".into())
            .write_file(Path::new("/dev/null"))
            .unwrap();
        // A link stays a link; the file it names gets the output.
        let target = dir.join("target.md");
        std::fs::write(&target, "previous").unwrap();
        let link = dir.join("link.md");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        Rendered::Text("new".into()).write_file(&link).unwrap();
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        // A link to nothing yet creates its target, as a plain write does.
        let ahead = dir.join("ahead.md");
        let dangling = dir.join("dangling.md");
        std::os::unix::fs::symlink(&ahead, &dangling).unwrap();
        Rendered::Text("made".into()).write_file(&dangling).unwrap();
        assert_eq!(std::fs::read_to_string(&ahead).unwrap(), "made");
        assert!(std::fs::symlink_metadata(&dangling)
            .unwrap()
            .file_type()
            .is_symlink());
        // A file of two names: both still name it, and both read the output.
        let first = dir.join("first.md");
        let second = dir.join("second.md");
        std::fs::write(&first, "previous").unwrap();
        std::fs::hard_link(&first, &second).unwrap();
        Rendered::Text("shared".into()).write_file(&first).unwrap();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "shared");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "shared");
        // A FIFO is written into, for whatever reads it.
        let fifo = dir.join("pipe");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success());
        if made {
            let reader = {
                let fifo = fifo.clone();
                std::thread::spawn(move || std::fs::read_to_string(fifo).unwrap())
            };
            Rendered::Text("piped".into()).write_file(&fifo).unwrap();
            assert_eq!(reader.join().unwrap(), "piped");
            assert!(std::fs::metadata(&fifo).unwrap().file_type().is_fifo());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The picture a page of an XPS document is, its part named `part`.
    fn xps_page(page: usize, part: &str) -> fluree_doc_xps::PageImage {
        fluree_doc_xps::PageImage {
            page,
            part: part.into(),
            bbox: fluree_doc_pdf::geom::BBox {
                x0: 0.0,
                y0: 0.0,
                x1: 600.0,
                y1: 800.0,
            },
            alt: String::new(),
        }
    }

    #[test]
    fn an_xps_documents_pages_are_sent_the_model_within_the_bytes_one_document_sends() {
        // Four pictured pages, a PNG's signature then zeros to the size its
        // part names: one nothing read is sent, within the bytes left, a
        // page past them left for the next; page 2 was read already.
        let images = [
            xps_page(0, "60"),
            xps_page(1, "50"),
            xps_page(2, "10"),
            xps_page(3, "40"),
        ];
        let pictured: Vec<(usize, &fluree_doc_xps::PageImage)> =
            images.iter().map(|im| (im.page, im)).collect();
        let image = |im: &fluree_doc_xps::PageImage| {
            let size: usize = im.part.parse().unwrap();
            let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
            b.resize(size, 0);
            Ok(b)
        };
        let unread: std::collections::HashSet<usize> = [0, 1, 3].into();
        let mut budget = fluree_doc_model::budget::Budget::default();
        let mut to_send = |limits| {
            xps_pages_to_send("doc", &pictured, &unread, &image, limits, &mut budget, true)
        };
        let all = to_send((0, 100));
        let crops: Vec<&str> = all.sent.iter().map(|(c, _)| c.as_str()).collect();
        assert_eq!(crops, ["p0_full", "p3_full"]);
        assert_eq!(
            all.counted,
            SentToModel {
                images: 2,
                bytes: 100
            }
        );
        assert_eq!(all.over_bytes, 1);
        // `escalation.max_crops` still stops it, past the bytes too, and
        // the pages past it are counted, for a note, as those past the
        // bytes are.
        let one = to_send((1, 100));
        assert_eq!(one.sent.len(), 1);
        assert_eq!(one.counted.images, 1);
        assert_eq!((one.over_budget, one.over_bytes), (2, 0));
    }

    #[test]
    fn an_image_whose_header_does_not_parse_is_charged_and_never_sent() {
        use fluree_doc_model::PictureReader;
        // A PNG's signature, then zeros: it opens like an image, and no
        // header says what it holds. Charged a pixel a byte, so a document
        // of many is bounded by their bytes; declined for the model before
        // the probe decodes it.
        let fake = [&b"\x89PNG\r\n\x1a\n"[..], &[0u8; 4096]].concat();
        let cfg = TierConfig {
            escalate: true,
            ..Default::default()
        };
        let mut head = |_: &str| Ok(Vec::new());
        let mut budget = fluree_doc_model::budget::Budget::default();
        let mut reader = MediaReader {
            frames: None,
            stem: "report",
            cfg: &cfg,
            head: &mut head,
            given: None,
            asked: 0,
            over_budget: 0,
            sent_bytes: 0,
            over_bytes: 0,
            verdicts: HashMap::new(),
            budget: &mut budget,
            quiet: true,
        };
        assert_eq!(reader.pixels(&fake), Ok(fake.len() as u64));
        let declined = declined_by_model(&fake, || panic!("probed"));
        assert!(
            declined
                .as_ref()
                .is_some_and(|(why, e)| *why == "Failed" && e.contains("header does not parse")),
            "{declined:?}"
        );
        // Read as a picture of the document: not sent, and why.
        let picture = fluree_doc_model::Picture {
            source: fluree_doc_model::MediaSource::Part("word/media/image1.png".into()),
            uses: vec![fluree_doc_model::Media {
                figure: "figure-0-1".into(),
                source: fluree_doc_model::MediaSource::Part("word/media/image1.png".into()),
                index: 0,
            }],
        };
        let p = reader.read(&picture, &fake).unwrap();
        assert!(!p.send);
        assert_eq!(p.failure.map(|f| f.0), Some("Failed"));
        assert_eq!(reader.asked, 0);
    }

    /// A PNG stating `w` × `h` in grey whose image data is broken, then
    /// zeros to `len` bytes: its header parses, it does not decode.
    fn png_broken_then_zeros(w: u32, h: u32, len: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&vec![255u8; (w * h) as usize])
            .unwrap();
        // The first byte of the image data, past the chunk's type.
        let data = out.windows(4).position(|t| t == b"IDAT").unwrap() + 4;
        out[data] ^= 0xFF;
        out.resize(len, 0);
        out
    }

    #[test]
    fn uncompressed_scans_are_charged_their_pixels_and_all_read_by_ocr() {
        /// An engine that counts what it is asked to read, and reads nothing.
        struct Counting(std::sync::atomic::AtomicUsize);
        impl fluree_doc_vision::OcrEngine for Counting {
            fn name(&self) -> &str {
                "counting"
            }
            fn read(
                &self,
                image: &fluree_doc_vision::Pixels,
            ) -> Result<fluree_doc_vision::WordReading, String> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(fluree_doc_vision::WordReading {
                    coords: fluree_doc_vision::Coords::Px,
                    width: Some(f64::from(image.width)),
                    height: Some(f64::from(image.height)),
                    engine: Some("counting".into()),
                    words: Vec::new(),
                    rules: Vec::new(),
                })
            }
        }
        // Twenty-five pages scanned at 300 dpi, 2550 × 3300 in RGB, stored
        // uncompressed as TIFFs: about 3 bytes a pixel, 25 MB for 8.4
        // million pixels each, 210 million in all. Charged their pixels,
        // they fit in one document's 512 million, and OCR reads every one.
        let (w, h) = (2550u32, 3300u32);
        let mut tif = std::io::Cursor::new(Vec::new());
        tiff::encoder::TiffEncoder::new(&mut tif)
            .unwrap()
            .write_image::<tiff::encoder::colortype::RGB8>(w, h, &vec![200u8; (w * h * 3) as usize])
            .unwrap();
        let tif = tif.into_inner();
        assert!(tif.len() as u64 > u64::from(w * h) * 3);
        let engine = std::sync::Arc::new(Counting(Default::default()));
        let cfg = TierConfig {
            ocr: Some(common::OcrHandle(engine.clone())),
            ..Default::default()
        };
        let mut head = |_: &str| Ok(tif[..64].to_vec());
        let mut budget = fluree_doc_model::budget::Budget::default();
        let mut reader = MediaReader {
            frames: None,
            stem: "report",
            cfg: &cfg,
            head: &mut head,
            given: None,
            asked: 0,
            over_budget: 0,
            sent_bytes: 0,
            over_bytes: 0,
            verdicts: HashMap::new(),
            budget: &mut budget,
            quiet: true,
        };
        let media = (0..25)
            .map(|i| {
                let source =
                    fluree_doc_model::MediaSource::Part(format!("word/media/image{i}.tif"));
                fluree_doc_model::Media {
                    figure: format!("figure-0-{i}"),
                    source,
                    index: 0,
                }
            })
            .collect();
        let reads = fluree_doc_model::read_pictures(
            media,
            &mut |_| Ok(tif.clone()),
            &mut reader,
            fluree_doc_model::Allowance::DOCUMENT,
        );
        assert!(reads.unread.is_empty(), "{:?}", reads.unread);
        assert_eq!(reads.read.len(), 25);
        assert_eq!(engine.0.load(std::sync::atomic::Ordering::Relaxed), 25);
    }

    #[test]
    fn a_document_sends_the_model_at_most_its_bytes_of_images() {
        use fluree_doc_model::PictureReader;
        // Two hundred parts of 64 MiB, each stating 400 × 400 and not
        // decoding: each is charged 160,000 pixels and sent a model all the
        // same, which may read what the decoder refuses. Eight fill the
        // 512 MiB one document sends; the others are not sent, and counted.
        let part = png_broken_then_zeros(400, 400, 64 << 20);
        assert!(fluree_doc_image::header(&part).is_ok());
        assert_eq!(fluree_doc_image::looks_like_text(&part), None);
        assert_eq!(declined_by_model(&part, || None), None);
        let cfg = TierConfig {
            escalate: true,
            ..Default::default()
        };
        let mut head = |_: &str| Ok(Vec::new());
        let mut budget = fluree_doc_model::budget::Budget::default();
        let mut reader = MediaReader {
            frames: None,
            stem: "report",
            cfg: &cfg,
            head: &mut head,
            given: None,
            asked: 0,
            over_budget: 0,
            sent_bytes: 0,
            over_bytes: 0,
            verdicts: HashMap::new(),
            budget: &mut budget,
            quiet: true,
        };
        assert_eq!(reader.pixels(&part), Ok(160_000));
        let mut sent = 0;
        for i in 0..200 {
            let source = fluree_doc_model::MediaSource::Part(format!("word/media/image{i}.png"));
            let picture = fluree_doc_model::Picture {
                source: source.clone(),
                uses: vec![fluree_doc_model::Media {
                    figure: format!("figure-0-{i}"),
                    source,
                    index: 0,
                }],
            };
            sent += usize::from(reader.read(&picture, &part).unwrap().send);
        }
        assert_eq!(sent, 8);
        assert_eq!(reader.asked, 8);
        assert_eq!(reader.sent_bytes, MOST_BYTES_SENT_TO_MODEL);
        assert_eq!(reader.over_bytes, 192);
        // Said in a note, as those past `escalation.max_crops` are.
        assert_eq!(
            not_sent_notes("report", 0, reader.over_bytes, 200),
            ["note: report: 192 image(s) not sent to the model, past the 512 MiB of images one document sends"]
        );
        // A part whose header does not parse is still charged a pixel for
        // each of its bytes.
        let fake = [&b"\x89PNG\r\n\x1a\n"[..], &[0u8; 4096]].concat();
        assert_eq!(reader.pixels(&fake), Ok(fake.len() as u64));
    }

    #[test]
    fn a_gif_is_charged_the_png_it_is_sent_as() {
        use fluree_doc_model::PictureReader;
        // Lines of marks, as a capture of text holds, grey speckled so that
        // the PNG it goes as is larger than the GIF.
        let img = image::GrayImage::from_fn(600, 200, |x, y| {
            let ink = (y / 4) % 3 == 0 && (x / 3) % 2 == 0;
            let speckle = ((x * 7919 + y * 104_729) % 13) as u8;
            image::Luma([if ink { 20 + speckle } else { 230 + speckle }])
        });
        let mut gif = Vec::new();
        image::DynamicImage::ImageLuma8(img)
            .to_rgb8()
            .write_to(&mut std::io::Cursor::new(&mut gif), image::ImageFormat::Gif)
            .unwrap();
        assert_eq!(declined_by_model(&gif, || Some(true)), None);
        let png = crate::escalate::sent_size(&gif, &mut Default::default()).unwrap();
        assert!(png > gif.len() as u64, "{png} <= {}", gif.len());
        let cfg = TierConfig {
            escalate: true,
            ..Default::default()
        };
        let mut head = |_: &str| Ok(Vec::new());
        let mut budget = fluree_doc_model::budget::Budget::default();
        let mut reader = MediaReader {
            frames: None,
            stem: "report",
            cfg: &cfg,
            head: &mut head,
            given: None,
            asked: 0,
            over_budget: 0,
            // Room for the GIF's bytes, not for the PNG's.
            sent_bytes: MOST_BYTES_SENT_TO_MODEL - png + 1,
            over_bytes: 0,
            verdicts: HashMap::new(),
            budget: &mut budget,
            quiet: true,
        };
        let source = fluree_doc_model::MediaSource::Part("word/media/image1.gif".into());
        let picture = fluree_doc_model::Picture {
            source: source.clone(),
            uses: vec![fluree_doc_model::Media {
                figure: "figure-0-1".into(),
                source,
                index: 0,
            }],
        };
        let p = reader.read(&picture, &gif).unwrap();
        assert!(!p.send);
        assert_eq!((reader.asked, reader.over_bytes), (0, 1));
        // With room for the PNG, it is sent, and charged it.
        reader.sent_bytes = 0;
        assert!(reader.read(&picture, &gif).unwrap().send);
        assert_eq!(reader.sent_bytes, png);
        // Making the PNG was charged to the document and given back.
        assert_eq!(reader.budget.memory_spent(), 0);
    }

    #[test]
    fn a_gif_the_document_has_no_memory_left_to_make_a_png_of_is_not_sent() {
        use fluree_doc_model::PictureReader;
        // Lines of marks, as a capture of text holds: the probe sends it.
        let img = image::GrayImage::from_fn(600, 200, |x, y| {
            let ink = (y / 4) % 3 == 0 && (x / 3) % 2 == 0;
            image::Luma([if ink { 20 } else { 230 }])
        });
        let mut gif = Vec::new();
        image::DynamicImage::ImageLuma8(img)
            .to_rgb8()
            .write_to(&mut std::io::Cursor::new(&mut gif), image::ImageFormat::Gif)
            .unwrap();
        let probe = || fluree_doc_image::looks_like_text(&gif);
        assert_eq!(declined_by_model(&gif, probe), None);
        let cfg = TierConfig {
            escalate: true,
            ..Default::default()
        };
        let mut head = |_: &str| Ok(Vec::new());
        // What the document has spent leaves less than the 2.9 MB making
        // a PNG of 600 × 200 pixels may hold.
        let mut budget = fluree_doc_model::budget::Budget::new(4 << 20, 1 << 20);
        budget.spend_blocks(2 << 20).unwrap();
        let mut reader = MediaReader {
            frames: None,
            stem: "report",
            cfg: &cfg,
            head: &mut head,
            given: None,
            asked: 0,
            over_budget: 0,
            sent_bytes: 0,
            over_bytes: 0,
            verdicts: HashMap::new(),
            budget: &mut budget,
            quiet: true,
        };
        let source = fluree_doc_model::MediaSource::Part("word/media/image1.gif".into());
        let picture = fluree_doc_model::Picture {
            source: source.clone(),
            uses: vec![fluree_doc_model::Media {
                figure: "figure-0-1".into(),
                source,
                index: 0,
            }],
        };
        let p = reader.read(&picture, &gif).unwrap();
        assert!(!p.send);
        let (why, e) = p.failure.expect("not sent, and why");
        assert_eq!(
            why,
            fluree_doc_model::past_limit_reason(fluree_doc_model::budget::Limit::Memory)
        );
        assert!(e.contains("sending it as a PNG"), "{e}");
        assert_eq!((reader.asked, reader.sent_bytes), (0, 0));
        // Nothing of the refused PNG stays spent.
        assert_eq!(reader.budget.memory_spent(), 2 << 20);
    }

    #[test]
    fn the_engine_reads_a_picture_the_probe_does_not_take_for_text_and_no_model_is_sent_it() {
        use fluree_doc_model::PictureReader;
        /// An engine that counts what it is asked to read, and reads nothing.
        struct Counting(std::sync::atomic::AtomicUsize);
        impl fluree_doc_vision::OcrEngine for Counting {
            fn name(&self) -> &str {
                "counting"
            }
            fn read(
                &self,
                image: &fluree_doc_vision::Pixels,
            ) -> Result<fluree_doc_vision::WordReading, String> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(fluree_doc_vision::WordReading {
                    coords: fluree_doc_vision::Coords::Px,
                    width: Some(f64::from(image.width)),
                    height: Some(f64::from(image.height)),
                    engine: Some("counting".into()),
                    words: Vec::new(),
                    rules: Vec::new(),
                })
            }
        }
        // A flat grey picture over the model's floor: no text, to the probe.
        let grey = {
            let img = image::RgbImage::from_pixel(600, 400, image::Rgb([200, 200, 200]));
            let mut out = Vec::new();
            image::DynamicImage::ImageRgb8(img)
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .unwrap();
            out
        };
        assert_eq!(fluree_doc_image::looks_like_text(&grey), Some(false));
        let engine = std::sync::Arc::new(Counting(Default::default()));
        let cfg = TierConfig {
            escalate: true,
            ocr: Some(common::OcrHandle(engine.clone())),
            ..Default::default()
        };
        let mut head = |_: &str| Ok(Vec::new());
        let mut budget = fluree_doc_model::budget::Budget::default();
        let mut reader = MediaReader {
            frames: None,
            stem: "report",
            cfg: &cfg,
            head: &mut head,
            given: None,
            asked: 0,
            over_budget: 0,
            sent_bytes: 0,
            over_bytes: 0,
            verdicts: HashMap::new(),
            budget: &mut budget,
            quiet: true,
        };
        let source = fluree_doc_model::MediaSource::Part("word/media/image1.png".into());
        let picture = fluree_doc_model::Picture {
            source: source.clone(),
            uses: vec![fluree_doc_model::Media {
                figure: "figure-0-1".into(),
                source,
                index: 0,
            }],
        };
        let p = reader.read(&picture, &grey).unwrap();
        // OCR read it, as it read every picture before the probe judged
        // them; it found no text, and the probe keeps the model's call.
        assert_eq!(engine.0.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(p.read.as_ref().is_some_and(Vec::is_empty));
        assert!(!p.send);
        assert_eq!(p.failure.map(|f| f.0), Some("NotTexty"));
    }

    /// An engine that reads one word, so surely; or none.
    struct One(Option<f64>);
    impl fluree_doc_vision::OcrEngine for One {
        fn name(&self) -> &str {
            "one"
        }
        fn read(
            &self,
            image: &fluree_doc_vision::Pixels,
        ) -> Result<fluree_doc_vision::WordReading, String> {
            let words: Vec<_> = (self.0.iter())
                .map(|c| serde_json::json!({"text": "Agenda", "box": [9, 9, 99, 29], "conf": c}))
                .collect();
            let (w, h) = (image.width, image.height);
            let json = serde_json::json!({"width": w, "height": h, "words": words});
            fluree_doc_vision::WordReading::from_json(&json.to_string())
        }
    }

    /// Lines of marks: text, to the pixel probe.
    fn marks_png() -> Vec<u8> {
        let img = image::RgbImage::from_fn(600, 400, |x, y| {
            let ink = y % 24 < 12 && x % 8 < 4;
            image::Rgb([if ink { 0 } else { 255 }; 3])
        });
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn a_frame_whose_text_nobody_read_is_listed_unread() {
        let png = marks_png();
        let media: Vec<_> = (1..=3)
            .map(|i| fluree_doc_model::Media {
                figure: format!("figure-0-{i}"),
                source: fluree_doc_model::MediaSource::Part(format!("frame-{i}.jpg")),
                index: 0,
            })
            .collect();
        let (escalate, given) = (std::cell::Cell::new(true), std::cell::Cell::new(false));
        let unread = |conf: Option<f64>, frames: bool| -> Vec<String> {
            let mut cfg = TierConfig {
                escalate: escalate.get(),
                tier_results: given.get().then(|| PathBuf::from("no-such-answers")),
                ocr: Some(common::OcrHandle(std::sync::Arc::new(One(conf)))),
                ..Default::default()
            };
            // Two are sent a model that cannot be had; the third is past them.
            cfg.config.escalation.max_crops = 2;
            let mut budget = fluree_doc_model::budget::Budget::default();
            let bytes = |_: &str| Ok(&png[..]);
            let by = ReadBy::its_picture_by_the_model(&cfg.config);
            let images = Images {
                frames: frames.then_some(&by),
                ..Images::of("talk", &cfg, true)
            };
            let got = read_held(&images, media.clone(), &bytes, &mut budget);
            got.unread.into_iter().map(|u| u.reason).collect()
        };
        assert_eq!(unread(Some(0.5), true), ["Failed", "Failed", "NotRead"]);
        // Read surely, or with nothing there to read: not listed.
        assert!(unread(Some(0.97), true).is_empty());
        assert!(unread(None, true).is_empty());
        // With no model to ask, or its answers given and none for these.
        escalate.set(false);
        assert_eq!(unread(Some(0.5), true), ["NotRead"; 3]);
        assert!(unread(Some(0.97), true).is_empty());
        assert!(unread(None, true).is_empty());
        given.set(true);
        assert_eq!(unread(Some(0.5), true), ["NotRead"; 3]);
        // A document's picture read for nothing it holds was read.
        assert!(unread(Some(0.97), false).is_empty());
    }

    #[test]
    fn a_frame_is_sent_to_the_model_only_where_ocr_saw_text_it_could_not_read() {
        use fluree_doc_model::PictureReader;
        let png = marks_png();
        assert_eq!(fluree_doc_image::looks_like_text(&png), Some(true));
        let ask = |cfg: &TierConfig, frames: bool| {
            let by = ReadBy::its_picture_by_the_model(&cfg.config);
            let mut head = |_: &str| Ok(Vec::new());
            let mut budget = fluree_doc_model::budget::Budget::default();
            let mut reader = MediaReader {
                frames: frames.then_some(&by),
                stem: "talk",
                cfg,
                head: &mut head,
                given: None,
                asked: 0,
                over_budget: 0,
                sent_bytes: 0,
                over_bytes: 0,
                verdicts: HashMap::new(),
                budget: &mut budget,
                quiet: true,
            };
            let source = fluree_doc_model::MediaSource::Part("frame-1.jpg".into());
            let picture = fluree_doc_model::Picture {
                source: source.clone(),
                uses: vec![fluree_doc_model::Media {
                    figure: "figure-0-1".into(),
                    source,
                    index: 0,
                }],
            };
            reader.read(&picture, &png).unwrap().send
        };
        let sent = |conf: Option<f64>, frames: bool| {
            let cfg = TierConfig {
                escalate: true,
                ocr: Some(common::OcrHandle(std::sync::Arc::new(One(conf)))),
                ..Default::default()
            };
            ask(&cfg, frames)
        };
        // Read; seen, and read too unsurely to keep; nothing there.
        assert!(!sent(Some(0.97), true));
        assert!(sent(Some(0.5), true));
        assert!(!sent(None, true));
        // A document's picture is sent by the probe alone.
        assert!(sent(None, false));
        // The same of words an engine wrote (`--ocr-words`); a frame it
        // wrote none for is sent by the probe.
        let dir = std::env::temp_dir().join(format!("fdoc-frame-words-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let given = |words: Option<&str>, frames: bool| {
            let file = dir.join("talk_m1.json");
            let _ = std::fs::remove_file(&file);
            if let Some(words) = words {
                let json = format!(r#"{{"width": 600, "height": 400, "words": [{words}]}}"#);
                std::fs::write(&file, json).unwrap();
            }
            let cfg = TierConfig {
                escalate: true,
                ocr_words: Some(dir.clone()),
                ..Default::default()
            };
            ask(&cfg, frames)
        };
        let word =
            |conf: f64| format!(r#"{{"text": "Agenda", "box": [9, 9, 99, 29], "conf": {conf}}}"#);
        assert!(!given(Some(&word(0.97)), true));
        assert!(given(Some(&word(0.5)), true));
        assert!(!given(Some(""), true));
        assert!(given(Some(""), false));
        assert!(given(None, true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn colliding_stems_get_disambiguated() {
        let slots = |names: &[&str]| slots(&names.iter().map(PathBuf::from).collect::<Vec<_>>());
        // Five sources named `demo` wrote one file and silently lost four.
        assert_eq!(
            slots(&["demo.md", "demo.docx", "report.pdf"]),
            ["demo.md", "demo.docx", "report"]
        );
        // The same name in two directories, and a name differing in case,
        // which a case-insensitive file system holds as one.
        assert_eq!(
            slots(&["a/report.md", "b/report.md", "c/Report.md"]),
            ["report.md", "report.md (2)", "Report.md (3)"]
        );
        // A plain stem that a disambiguated name already took.
        assert_eq!(
            slots(&["x/report.md", "y/report.md", "report.md.txt"]),
            ["report.md", "report.md (2)", "report.md (3)"]
        );
    }

    #[test]
    fn a_flag_naming_one_document_refuses_several_inputs() {
        use clap::Parser;
        let convert = |extra: &[&str]| {
            let argv = ["fdoc", "convert", "a.md", "b.md", "--out-dir", "out"];
            let cli = crate::cli::Cli::try_parse_from(argv.iter().chain(extra)).unwrap();
            match cli.command {
                crate::cli::Commands::Convert(args) => args,
                _ => unreachable!(),
            }
        };
        for flag in ["--doc-iri", "--base-iri", "--source-name"] {
            let args = convert(&[flag, "urn:doc:a"]);
            assert_eq!(single_input_flag(&args), Some(flag));
            assert_eq!(run(&args, false, true), 2, "{flag}");
        }
        assert_eq!(single_input_flag(&convert(&[])), None);
    }

    /// A text page with a raster table the glyph layer cannot read: prose
    /// above and below, a texty image between. The router asks for that
    /// region alone, which is what a live reader is then paid to read.
    fn page_with_a_raster_region() -> fluree_doc_pdf::Document {
        let mut doc = fluree_doc_pdf::image::page_of(600, 800, false);
        let page = &mut doc.pages[0];
        page.images[0].bbox = fluree_doc_pdf::BBox {
            x0: 50.0,
            y0: 300.0,
            x1: 550.0,
            y1: 550.0,
        };
        let line = "The figures below are printed as an image of a table.";
        let baselines = (0..14)
            .map(|i| 60.0 + 14.0 * f64::from(i))
            .chain((0..14).map(|i| 580.0 + 14.0 * f64::from(i)));
        for y in baselines {
            for (i, c) in line.chars().enumerate() {
                let x = 50.0 + 5.0 * i as f64;
                let draw_index = page.glyphs.len();
                page.glyphs.push(fluree_doc_pdf::Glyph {
                    text: c.to_string(),
                    bbox: (c != ' ').then_some(fluree_doc_pdf::BBox {
                        x0: x,
                        y0: y - 8.0,
                        x1: x + 5.0,
                        y1: y,
                    }),
                    page: 0,
                    origin: (x, y),
                    rotation_deg: 0.0,
                    font_size: 10.0,
                    advance: Some(5.0),
                    weight: None,
                    italic: false,
                    draw_index,
                    ocr: None,
                });
            }
        }
        doc
    }

    /// `convert --escalate` with a configured reader and no sidecars, with a
    /// stand-in for the network: the options it analyses with, then
    /// [`read_in_run`] as `convert_bytes` calls it, with a reader answering
    /// the crop it is asked for with `answer`, or with nothing.
    fn convert_live(emit_anchors: bool, answer: Option<&str>) -> Vec<Element> {
        let cfg = TierConfig {
            escalate: true,
            emit_anchors,
            ..Default::default()
        };
        let extracted = page_with_a_raster_region();
        let mut doc = extracted.clone();
        let mut a = fluree_doc_pdf::document::analyze_with(&mut doc, &[], &cfg.options_for());
        let page_text = vec![fluree_doc_pdf::fidelity::page_lines(&doc.pages[0].glyphs)];
        read_in_run(
            &mut a,
            &extracted,
            &cfg,
            "doc",
            &page_text,
            &Default::default(),
            None,
            |jobs, _| {
                let crops: Vec<String> = jobs
                    .iter()
                    .flat_map(|(page, regions)| {
                        regions
                            .iter()
                            .flatten()
                            .map(move |(tag, _)| format!("p{page}_{tag}"))
                    })
                    .collect();
                assert_eq!(crops, ["p0_r0"], "the region alone is read");
                let mut readings = fluree_doc_pdf::escalate::Readings::default();
                if let Some(text) = answer {
                    readings.insert(crops[0].clone(), text.into());
                }
                Ok(readings)
            },
        )
        .expect("a stand-in reader does not fail");
        a.elements
    }

    /// A page of prose with two raster regions, A above B, and a label
    /// printed over A in faux bold: each of its ten letters drawn twice at
    /// one spot. As extracted, A holds twenty glyphs and the glyph layer
    /// reads it; once the analysis drops the doubles it holds ten, and A is
    /// a region the router asks a reader for, as B is.
    fn page_with_faux_bold_over_a_region() -> fluree_doc_pdf::Document {
        let mut doc = page_with_a_raster_region();
        let page = &mut doc.pages[0];
        let (a, b) = (
            fluree_doc_pdf::BBox {
                x0: 50.0,
                y0: 260.0,
                x1: 550.0,
                y1: 400.0,
            },
            fluree_doc_pdf::BBox {
                x0: 50.0,
                y0: 420.0,
                x1: 550.0,
                y1: 560.0,
            },
        );
        page.images[0].bbox = a;
        let mut second = page.images[0];
        second.bbox = b;
        page.images.push(second);
        // Prose above and below the two regions only.
        page.glyphs.retain(|g| {
            let y = g.origin.1;
            !(a.y0..=b.y1).contains(&y)
        });
        for pass in 0..2 {
            for (i, c) in "LABELTEXTS".chars().enumerate() {
                let x = 200.0 + 6.0 * i as f64;
                let draw_index = page.glyphs.len();
                page.glyphs.push(fluree_doc_pdf::Glyph {
                    text: c.to_string(),
                    bbox: Some(fluree_doc_pdf::BBox {
                        x0: x + 0.1 * f64::from(pass),
                        y0: 322.0,
                        x1: x + 5.0 + 0.1 * f64::from(pass),
                        y1: 330.0,
                    }),
                    page: 0,
                    origin: (x + 0.1 * f64::from(pass), 330.0),
                    rotation_deg: 0.0,
                    font_size: 10.0,
                    advance: Some(6.0),
                    weight: None,
                    italic: false,
                    draw_index,
                    ocr: None,
                });
            }
        }
        doc
    }

    /// A reading lands where the crop it was read from sits. The crops a
    /// live run sends and the anchors its analysis mints are one set: a
    /// region the analysis counts the router out of as extracted is still
    /// asked for, and every reading is filed under the anchor of its own
    /// crop, not under a neighbour's that took its index.
    /// An OCR reading names its region as the analysis's anchors do: a
    /// label in faux bold over a capture covers it as drawn and not once
    /// cleaned, and both count it.
    #[test]
    fn an_ocr_reading_and_an_anchor_name_a_region_alike() {
        let doc = page_with_faux_bold_over_a_region();
        let regions = match &fluree_doc_pdf::document::region_routes(&doc)[0] {
            fluree_doc_pdf::route::Route::VlmRegions(r) => r.clone(),
            other => panic!("{other:?}"),
        };
        let mut analysed = doc.clone();
        let a = fluree_doc_pdf::document::analyze_with(
            &mut analysed,
            &[],
            &fluree_doc_pdf::document::AnalyzeOptions {
                emit_anchors: true,
                ..Default::default()
            },
        );
        let anchors: Vec<(String, f64)> = a
            .elements
            .iter()
            .filter(|e| e.evidence == "route")
            .map(|e| (e.text.clone(), e.rect().y0))
            .collect();
        assert_eq!(
            anchors,
            regions
                .iter()
                .enumerate()
                .map(|(i, b)| (format!("[[VLM:p0:r{i}]]"), b.y0))
                .collect::<Vec<_>>()
        );
        assert_eq!(anchors.len(), 2, "{anchors:?}");
        // A reading of the second region is looked up under its name.
        let dir = std::env::temp_dir().join(format!(
            "fdoc-ocr-names-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let words = r#"{"coords":"px","width":100,"height":100,"words":[{"text":"B","box":[10,10,20,20]}]}"#;
        std::fs::write(dir.join("doc_p0_r1.json"), words).unwrap();
        let read = common::ocr_readings(&dir, "doc", &doc, true);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].1, fluree_doc_pdf::ocr::Crop::Region(1));
    }

    #[test]
    fn a_live_region_reading_lands_at_its_own_crop() {
        let cfg = TierConfig {
            escalate: true,
            ..Default::default()
        };
        let extracted = page_with_faux_bold_over_a_region();
        let mut doc = extracted.clone();
        let mut a = fluree_doc_pdf::document::analyze_with(&mut doc, &[], &cfg.options_for());
        let page_text = vec![fluree_doc_pdf::fidelity::page_lines(&doc.pages[0].glyphs)];
        read_in_run(
            &mut a,
            &extracted,
            &cfg,
            "doc",
            &page_text,
            &Default::default(),
            None,
            |jobs, _| {
                let mut readings = fluree_doc_pdf::escalate::Readings::default();
                for (page, regions) in &jobs {
                    for (tag, bbox) in regions.iter().flatten() {
                        readings.insert(
                            format!("p{page}_{tag}"),
                            format!("Reading of the crop at y0={}.", bbox.y0),
                        );
                    }
                }
                Ok(readings)
            },
        )
        .expect("a stand-in reader does not fail");
        let read: Vec<(f64, &str)> = a
            .elements
            .iter()
            .filter(|e| e.provenance == "vlm")
            .map(|e| (e.rect().y0, e.text.as_str()))
            .collect();
        assert_eq!(
            read,
            [
                (260.0, "Reading of the crop at y0=260."),
                (420.0, "Reading of the crop at y0=420."),
            ]
        );
    }

    /// The crops `dev render-routed` writes for an external reader
    /// (`jobs::to_render`, from an analysis with anchors on, as that command
    /// makes it) are named after the anchor of `convert --tier-results` each
    /// fills, so a sidecar reading lands where its crop sits, as a live one
    /// does. So are the crops of the library's `plan`, for a caller that
    /// has only the extracted document.
    #[test]
    fn render_routed_names_its_crops_after_the_anchors_they_fill() {
        let cfg = TierConfig {
            tier_results: Some(PathBuf::from("readings")),
            ..Default::default()
        };
        let extracted = page_with_faux_bold_over_a_region();
        let hints = fluree_doc_pdf::escalate::CropHints::default();
        let rendered = {
            let options = fluree_doc_pdf::document::AnalyzeOptions {
                emit_anchors: true,
                ..TierConfig::default().options_for()
            };
            let a = fluree_doc_pdf::document::analyze_with(&mut extracted.clone(), &[], &options);
            let (jobs, _, vetoed) =
                crate::escalate::jobs::to_render(&extracted, &a, "doc", &hints, None);
            assert!(vetoed.is_empty());
            jobs
        };
        let planned = fluree_doc_pdf::escalate::plan(&extracted, &[], &cfg.options_for(), &hints);
        let mut doc = extracted.clone();
        let a = fluree_doc_pdf::document::analyze_with(&mut doc, &[], &cfg.options_for());
        let anchors: Vec<(String, f64)> = a
            .elements
            .iter()
            .filter(|e| e.evidence == "route")
            .map(|e| (e.text.clone(), e.rect().y0))
            .collect();
        assert_eq!(
            anchors,
            [
                ("[[VLM:p0:r0]]".into(), 260.0),
                ("[[VLM:p0:r1]]".into(), 420.0)
            ]
        );
        let crops = |jobs: &fluree_doc_pdf::escalate::CropJobs| -> Vec<(String, f64)> {
            jobs.iter()
                .flat_map(|(page, regions)| {
                    regions
                        .iter()
                        .flatten()
                        .map(move |(tag, bbox)| (format!("[[VLM:p{page}:{tag}]]"), bbox.y0))
                })
                .collect()
        };
        assert_eq!(crops(&rendered), anchors);
        assert_eq!(crops(&planned), anchors);
    }

    /// `triage` prices the crops a live run is about to pay for, from the
    /// same anchors: on a page where the analysis counts a region the page
    /// as extracted does not, it counts both regions, as the run reads both.
    #[test]
    fn triage_prices_the_crops_a_live_run_reads() {
        let cfg = TierConfig {
            escalate: true,
            ..Default::default()
        };
        let extracted = page_with_faux_bold_over_a_region();
        let mut doc = extracted.clone();
        let mut a = fluree_doc_pdf::document::analyze_with(&mut doc, &[], &cfg.options_for());
        let priced = crate::commands::triage::priced(&extracted, &a, "doc", &cfg).0;
        let mut read = 0;
        read_in_run(
            &mut a,
            &extracted,
            &cfg,
            "doc",
            &[],
            &Default::default(),
            None,
            |jobs, _| {
                read = fluree_doc_pdf::escalate::crop_count(&jobs);
                Ok(fluree_doc_pdf::escalate::Readings::default())
            },
        )
        .expect("a stand-in reader does not fail");
        assert_eq!((priced, read), (2, 2));
    }

    /// Two pages read whole: a scan, and before it a page that routes a
    /// region as extracted and reads as a scan once its faux-bold label
    /// counts once, so it is read whole in place of that region.
    fn a_scan_after_a_page_read_whole_for_its_region() -> fluree_doc_pdf::Document {
        let mut doc = page_with_a_raster_region();
        let mut scan = doc.pages[0].clone();
        scan.index = 1;
        scan.glyphs.clear();
        let page = &mut doc.pages[0];
        page.images[0].bbox = fluree_doc_pdf::BBox {
            x0: 0.0,
            y0: 0.0,
            x1: 600.0,
            y1: 500.0,
        };
        page.glyphs.clear();
        for line in 0..6 {
            for (i, c) in "LABELTEXTS".chars().enumerate() {
                for pass in 0..2 {
                    let x = 50.0 + 6.0 * i as f64 + 0.1 * f64::from(pass);
                    let y = 600.0 + 14.0 * f64::from(line);
                    let draw_index = page.glyphs.len();
                    page.glyphs.push(fluree_doc_pdf::Glyph {
                        text: c.to_string(),
                        bbox: Some(fluree_doc_pdf::BBox {
                            x0: x,
                            y0: y - 8.0,
                            x1: x + 5.0,
                            y1: y,
                        }),
                        page: 0,
                        origin: (x, y),
                        rotation_deg: 0.0,
                        font_size: 10.0,
                        advance: Some(6.0),
                        weight: None,
                        italic: false,
                        draw_index,
                        ocr: None,
                    });
                }
            }
        }
        doc.pages.push(scan);
        doc
    }

    /// Under `escalation.max_crops`, a page that routes a region as drawn and
    /// reads as a scan once its faux-bold label counts once ranks as the scan
    /// every reader takes it for: two scans, the earlier first.
    #[test]
    fn under_the_ceiling_a_page_that_reads_as_a_scan_once_cleaned_ranks_as_one() {
        let mut cfg = TierConfig {
            escalate: true,
            ..Default::default()
        };
        cfg.config.escalation.max_crops = 1;
        let extracted = a_scan_after_a_page_read_whole_for_its_region();
        let mut doc = extracted.clone();
        let mut a = fluree_doc_pdf::document::analyze_with(&mut doc, &[], &cfg.options_for());
        assert!(matches!(
            fluree_doc_pdf::route::decide(&extracted.pages[0]).0,
            fluree_doc_pdf::route::Route::VlmRegions(_)
        ));
        assert!(matches!(
            fluree_doc_pdf::route::decide(&doc.pages[0]).0,
            fluree_doc_pdf::route::Route::Vlm(_)
        ));
        let mut asked = Vec::new();
        read_in_run(
            &mut a,
            &extracted,
            &cfg,
            "doc",
            &[],
            &Default::default(),
            None,
            |jobs, _| {
                asked = jobs;
                Ok(fluree_doc_pdf::escalate::Readings::default())
            },
        )
        .expect("a stand-in reader does not fail");
        assert_eq!(asked, [(0, None)], "two scans, by place");
    }

    /// `dev render-routed` writes a reason for every whole page it writes:
    /// a page that reads as a scan once its label counts once gives that.
    #[test]
    fn render_routed_gives_a_page_that_reads_as_a_scan_that_reason() {
        let cfg = TierConfig::default();
        let extracted = a_scan_after_a_page_read_whole_for_its_region();
        let mut doc = extracted.clone();
        let a = fluree_doc_pdf::document::analyze_with(
            &mut doc,
            &[],
            &fluree_doc_pdf::document::AnalyzeOptions {
                emit_anchors: true,
                ..cfg.options_for()
            },
        );
        let hints = crate::escalate::jobs::hints(&cfg);
        let (jobs, reasons, _) =
            crate::escalate::jobs::to_render(&extracted, &a, "doc", &hints, None);
        assert_eq!(jobs, [(0, None), (1, None)]);
        let named: Vec<&str> = jobs
            .iter()
            .map(|(page, _)| reasons.get(page).expect("a reason").as_str())
            .collect();
        assert_eq!(named, ["scanned", "near_blank"]);
    }

    /// A page of prose in three panels under a full-width header: a page-wide
    /// projection finds one gutter of the two, so the page is in column
    /// doubt.
    fn page_in_column_doubt() -> fluree_doc_pdf::Document {
        let mut doc = page_with_a_raster_region();
        let page = &mut doc.pages[0];
        page.images.clear();
        page.glyphs.clear();
        let mut put = |x: f64, y: f64| {
            let draw_index = page.glyphs.len();
            page.glyphs.push(fluree_doc_pdf::Glyph {
                text: "x".into(),
                bbox: Some(fluree_doc_pdf::BBox {
                    x0: x,
                    y0: y,
                    x1: x + 9.0,
                    y1: y + 10.0,
                }),
                page: 0,
                origin: (x, y + 10.0),
                rotation_deg: 0.0,
                font_size: 10.0,
                advance: None,
                weight: None,
                italic: false,
                draw_index,
                ocr: None,
            });
        };
        for row in 0..7 {
            for i in 0..30 {
                put(50.0 + f64::from(i) * 10.0, 100.0 + f64::from(row) * 12.0);
            }
        }
        for i in 0..45 {
            put(50.0 + f64::from(i) * 10.0, 184.0);
        }
        for row in 0..14 {
            for x0 in [50.0, 250.0, 460.0] {
                for i in 0..12 {
                    put(x0 + f64::from(i) * 10.0, 220.0 + f64::from(row) * 12.0);
                }
            }
        }
        doc
    }

    /// `triage` reads the configuration a live run reads: a page in column
    /// doubt is read whole when `escalation.on_column_doubt` says so, or
    /// `FDOC_ESCALATE_COLUMNS` over it, and counted then, and neither
    /// otherwise.
    #[test]
    fn triage_prices_column_doubt_as_the_configuration_has_it() {
        let counts = |on_column_doubt: bool, columns: Option<bool>| {
            let mut cfg = TierConfig {
                escalate: true,
                columns,
                ..Default::default()
            };
            cfg.config.escalation.on_column_doubt = on_column_doubt;
            let extracted = page_in_column_doubt();
            let mut doc = extracted.clone();
            let mut a = fluree_doc_pdf::document::analyze_with(&mut doc, &[], &cfg.options_for());
            assert!(
                fluree_doc_pdf::document::column_doubt(&extracted.pages[0], &a).is_some(),
                "the page is in column doubt"
            );
            let priced = crate::commands::triage::priced(&extracted, &a, "doc", &cfg).0;
            let mut read = 0;
            read_in_run(
                &mut a,
                &extracted,
                &cfg,
                "doc",
                &[],
                &Default::default(),
                None,
                |jobs, _| {
                    read = fluree_doc_pdf::escalate::crop_count(&jobs);
                    Ok(fluree_doc_pdf::escalate::Readings::default())
                },
            )
            .expect("a stand-in reader does not fail");
            (priced, read)
        };
        // `TierConfig` holds the run's override; the default one has none,
        // whatever this process's environment says.
        assert_eq!(counts(true, None), (1, 1));
        assert_eq!(counts(false, None), (0, 0));
        assert_eq!(counts(true, Some(false)), (0, 0));
        assert_eq!(counts(false, Some(true)), (1, 1));
    }

    /// A crop the reader found nothing on was read: asked for anchors, the
    /// run still drops its anchor, as no one is left to fill it.
    #[test]
    fn asked_for_anchors_a_crop_found_empty_leaves_none() {
        let elements = convert_live(true, Some(""));
        assert!(elements.iter().all(|e| !e.text.contains("[[VLM")));
        assert!(elements.iter().all(|e| e.provenance != "vlm"));
    }

    #[test]
    fn a_region_a_live_reader_reads_lands_in_the_output() {
        let elements = convert_live(false, Some("Revenue rose 12% to 4.2 billion."));
        let read: Vec<&Element> = elements.iter().filter(|e| e.provenance == "vlm").collect();
        assert_eq!(read.len(), 1, "the reading was paid for and must be used");
        assert_eq!(read[0].text, "Revenue rose 12% to 4.2 billion.");
        assert!(elements.iter().all(|e| !e.text.contains("[[VLM")));
    }

    #[test]
    fn a_region_no_reading_answers_leaves_no_anchor_behind() {
        let elements = convert_live(false, None);
        assert!(!elements.is_empty());
        assert!(
            elements.iter().all(|e| !e.text.contains("[[VLM")),
            "an unanswered anchor must drop, not print"
        );
    }

    /// Asked for anchors, a run that reads some of them itself leaves the
    /// rest for whoever fills anchors: what it read lands, what it did not
    /// stays marked.
    #[test]
    fn asked_for_anchors_a_live_run_leaves_the_unanswered_ones() {
        let unanswered = convert_live(true, None);
        let anchors: Vec<&str> = unanswered
            .iter()
            .filter(|e| e.text.contains("[[VLM"))
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(anchors, ["[[VLM:p0:r0]]"]);
        let answered = convert_live(true, Some("Revenue rose 12% to 4.2 billion."));
        assert!(answered.iter().all(|e| !e.text.contains("[[VLM")));
        assert!(answered.iter().any(|e| e.provenance == "vlm"));
    }

    /// The prose of [`page_with_a_raster_region`] without its image: a page
    /// nothing routes, whose crops are those of the anchors its analysis is
    /// given.
    fn page_of_prose() -> fluree_doc_pdf::Document {
        let mut doc = page_with_a_raster_region();
        doc.pages[0].images.clear();
        doc
    }

    /// A table anchor and the 2x2 grid it labels.
    fn an_anchored_grid() -> Vec<Element> {
        vec![
            Element::new(
                "doco:Figure",
                "[[VLMTAB:p0:t0]]",
                "rust",
                "table-confidence",
            ),
            Element {
                cells: Some(vec![
                    vec!["12".into(), "34".into()],
                    vec!["56".into(), "78".into()],
                ]),
                ..Element::new("doco:Table", "12 34 56 78", "rust", "grid")
            },
        ]
    }

    /// A deep reading of that table, of its own shape: unopposed, it wins.
    const DEEP_READING: &str =
        "<table><tr><td>12</td><td>34</td></tr><tr><td>56</td><td>78</td></tr></table>";

    /// A directory holding `doc_p0_t0.json`, a reading of one table block
    /// `html`, in the sidecar format; removed with the returned guard.
    struct Sidecars(PathBuf);

    impl Sidecars {
        fn holding(kind: &str, html: &str) -> Self {
            // Unique per test, not per clock tick: tests run in parallel, and
            // a clock that ticks in microseconds gave two the same name.
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("fdoc-{kind}-{}-{n}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let block = serde_json::json!([{"parsing_res_list": [
                {"block_label": "table", "block_content": html}
            ]}]);
            std::fs::write(dir.join("doc_p0_t0.json"), block.to_string()).unwrap();
            Self(dir)
        }
    }

    impl Drop for Sidecars {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The same two rows with one column fewer than the grid: the structure
    /// reading that corroborates it.
    fn corroborating_structure() -> Sidecars {
        Sidecars::holding(
            "structure",
            "<table><tr><td>12 34</td></tr><tr><td>56 78</td></tr></table>",
        )
    }

    /// A live reader's reading of a table answers to the structure reading
    /// as a sidecar's does: where `--structure-results` corroborates the
    /// grid, the three-way veto keeps it. And since the veto would discard
    /// whatever the model read, the model is not asked to read it. Asked for
    /// anchors, the vetoed table's anchor is answered all the same, by the
    /// veto, and drops rather than waiting for a reading the veto discards.
    #[test]
    fn a_live_table_reading_answers_to_the_structure_veto() {
        let structure = corroborating_structure();
        let read_live = |structure_results: Option<PathBuf>, emit_anchors: bool| {
            let cfg = TierConfig {
                escalate: true,
                emit_anchors,
                structure_results,
                ..Default::default()
            };
            let extracted = page_of_prose();
            let mut a = fluree_doc_pdf::document::analyze_with(
                &mut extracted.clone(),
                &[],
                &cfg.options_for(),
            );
            a.elements = an_anchored_grid();
            let mut asked = Vec::new();
            let mut pages = Vec::new();
            read_in_run(
                &mut a,
                &extracted,
                &cfg,
                "doc",
                &[],
                &Default::default(),
                None,
                |jobs, _| {
                    pages = jobs.iter().map(|(page, _)| *page).collect();
                    let mut readings = fluree_doc_pdf::escalate::Readings::default();
                    for (page, regions) in &jobs {
                        for (tag, _) in regions.iter().flatten() {
                            let crop = format!("p{page}_{tag}");
                            readings.insert(crop.clone(), DEEP_READING.into());
                            asked.push(crop);
                        }
                    }
                    Ok(readings)
                },
            )
            .expect("a stand-in reader does not fail");
            (pages, asked, a.elements)
        };
        let (pages, asked, unopposed) = read_live(None, false);
        assert_eq!(pages, [0]);
        assert_eq!(asked, ["p0_t0"]);
        assert_eq!(unopposed.len(), 1);
        assert_eq!(unopposed[0].provenance, "vlm", "the reading alone wins");
        for emit_anchors in [false, true] {
            let (pages, asked, vetoed) = read_live(Some(structure.0.clone()), emit_anchors);
            assert!(asked.is_empty(), "a vetoed table is not paid for");
            assert!(
                pages.is_empty(),
                "nor is the page it leaves with nothing to read"
            );
            assert_eq!(vetoed.len(), 1, "{emit_anchors}: {vetoed:?}");
            assert_eq!(vetoed[0].provenance, "rust", "the veto keeps the grid");
        }
    }

    /// `triage` does not price a table the structure readings veto, as a
    /// live run does not read it.
    #[test]
    fn triage_does_not_price_a_vetoed_table() {
        let structure = corroborating_structure();
        let priced = |structure_results: Option<PathBuf>| {
            let cfg = TierConfig {
                escalate: true,
                structure_results,
                ..Default::default()
            };
            let extracted = page_of_prose();
            let mut a = fluree_doc_pdf::document::analyze_with(
                &mut extracted.clone(),
                &[],
                &cfg.options_for(),
            );
            a.elements = an_anchored_grid();
            crate::commands::triage::priced(&extracted, &a, "doc", &cfg).0
        };
        assert_eq!(priced(None), 1);
        assert_eq!(priced(Some(structure.0.clone())), 0);
    }

    /// `dev render-routed` writes a table the structure readings veto, since
    /// the structure reader reads it too, and names it apart: less what it
    /// names, it writes the crops `triage` counts and a live run sends.
    #[test]
    fn render_routed_writes_a_vetoed_table_and_names_it() {
        let structure = corroborating_structure();
        let cfg = TierConfig {
            escalate: true,
            structure_results: Some(structure.0.clone()),
            ..Default::default()
        };
        let extracted = page_of_prose();
        let mut a =
            fluree_doc_pdf::document::analyze_with(&mut extracted.clone(), &[], &cfg.options_for());
        a.elements = an_anchored_grid();
        let hints = crate::escalate::jobs::hints(&cfg);
        let names = |jobs: &fluree_doc_pdf::escalate::CropJobs| -> Vec<String> {
            jobs.iter()
                .flat_map(|(page, regions)| {
                    regions
                        .iter()
                        .flatten()
                        .map(move |(tag, _)| format!("p{page}_{tag}"))
                })
                .collect()
        };
        let render = |structure_results| {
            crate::escalate::jobs::to_render(&extracted, &a, "doc", &hints, structure_results)
        };
        let (written, _, vetoed) = render(cfg.structure_results.as_deref());
        assert_eq!(
            names(&written),
            ["p0_t0"],
            "written for the structure reader"
        );
        assert_eq!(vetoed, ["p0_t0"]);
        let structure = common::structure_backend(cfg.structure_results.as_deref());
        let (sent, _) = crate::escalate::jobs::at_anchors(
            &extracted,
            &a,
            "doc",
            &hints,
            structure.as_ref().map(|s| s as _),
        );
        let left: Vec<String> = names(&written)
            .into_iter()
            .filter(|n| !vetoed.contains(n))
            .collect();
        assert_eq!(left, names(&sent));
        assert_eq!(
            crate::commands::triage::priced(&extracted, &a, "doc", &cfg).0,
            left.len()
        );
        let (written, _, vetoed) = render(None);
        assert_eq!(names(&written), ["p0_t0"]);
        assert!(
            vetoed.is_empty(),
            "nothing vetoes without structure readings"
        );
    }

    /// `--tier-results` with `--structure-results`: the sidecar reading of a
    /// table answers to the same veto.
    #[test]
    fn a_sidecar_table_reading_answers_to_the_structure_veto() {
        let tiers = Sidecars::holding("tiers", DEEP_READING);
        let structure = corroborating_structure();
        let splice = |structure_results: Option<&std::path::Path>| {
            let mut elements = an_anchored_grid();
            common::apply_tiers(
                Some(&tiers.0),
                structure_results,
                false,
                "doc",
                &mut elements,
                &[],
                &[],
                &Default::default(),
            );
            elements
        };
        let unopposed = splice(None);
        assert_eq!(unopposed.len(), 1);
        assert_eq!(unopposed[0].provenance, "vlm", "the reading alone wins");
        let vetoed = splice(Some(&structure.0));
        assert_eq!(vetoed.len(), 1);
        assert_eq!(vetoed[0].provenance, "rust", "the veto keeps the grid");
    }

    #[test]
    fn an_xps_picture_no_model_is_sent_takes_no_place_among_those_sent() {
        // A JPEG XR picture first, then a part that cannot be read, a JPEG
        // on a page read already, and a PNG; one picture may be sent.
        let images = [
            xps_page(0, "jxr"),
            xps_page(1, "none"),
            xps_page(2, "jpeg"),
            xps_page(3, "png"),
        ];
        let pictured: Vec<(usize, &fluree_doc_xps::PageImage)> =
            images.iter().map(|im| (im.page, im)).collect();
        let png = b"\x89PNG\r\n\x1a\n".to_vec();
        let image = |im: &fluree_doc_xps::PageImage| match im.part.as_str() {
            "jxr" => Ok(b"II\xbc\x01 a JPEG XR picture".to_vec()),
            "jpeg" => Ok(vec![0xFF, 0xD8, 0xFF]),
            "png" => Ok(png.clone()),
            _ => Err("no such part".into()),
        };
        let mut budget = fluree_doc_model::budget::Budget::default();
        let mut to_send = |unread: &[usize], max| {
            let unread = unread.iter().copied().collect();
            let limits = (max, MOST_BYTES_SENT_TO_MODEL);
            xps_pages_to_send("doc", &pictured, &unread, &image, limits, &mut budget, true)
        };
        let one = to_send(&[0, 1, 3], 1);
        assert_eq!(one.sent, vec![("p3_full".to_string(), png.clone())]);
        assert_eq!(one.counted.images, 1);
        assert_eq!((one.over_budget, one.over_bytes), (0, 0));
        // No ceiling: each one a model is sent, on a page unread.
        let all = to_send(&[0, 1, 2, 3], 0);
        let crops: Vec<&str> = all.sent.iter().map(|(c, _)| c.as_str()).collect();
        assert_eq!(crops, ["p2_full", "p3_full"]);
    }

    #[test]
    fn an_xps_page_that_is_a_gif_is_charged_the_png_it_is_sent_as() {
        // Speckled, so that the PNG it goes as is larger than the GIF.
        let img = image::GrayImage::from_fn(600, 200, |x, y| {
            image::Luma([200 + ((x * 7919 + y * 104_729) % 13) as u8])
        });
        let mut gif = Vec::new();
        image::DynamicImage::ImageLuma8(img)
            .to_rgb8()
            .write_to(&mut std::io::Cursor::new(&mut gif), image::ImageFormat::Gif)
            .unwrap();
        let png = crate::escalate::sent_size(&gif, &mut Default::default()).unwrap();
        assert!(png > gif.len() as u64, "{png} <= {}", gif.len());
        let images = [xps_page(0, "gif")];
        let pictured = [(0, &images[0])];
        let unread: std::collections::HashSet<usize> = [0].into();
        let image = |_: &fluree_doc_xps::PageImage| Ok(gif.clone());
        let to_send = |most, budget: &mut fluree_doc_model::budget::Budget| {
            xps_pages_to_send("doc", &pictured, &unread, &image, (0, most), budget, true)
        };
        let mut budget = fluree_doc_model::budget::Budget::default();
        // Room for the GIF's bytes, not for the PNG's.
        let over = to_send(png - 1, &mut budget);
        assert_eq!((over.sent.len(), over.over_bytes), (0, 1));
        let sent = to_send(png, &mut budget);
        assert_eq!(
            sent.counted,
            SentToModel {
                images: 1,
                bytes: png
            }
        );
        // Making the PNG was charged to the document and given back.
        assert_eq!(budget.memory_spent(), 0);
        // With no memory left to make it, the page is not sent, and takes
        // no place.
        let mut spent = fluree_doc_model::budget::Budget::new(1 << 20, 1 << 20);
        let none = to_send(png, &mut spent);
        assert!(none.sent.is_empty());
        assert_eq!(none.counted, SentToModel::default());
    }

    #[test]
    fn page_ranges_parse() {
        assert_eq!(parse_pages("3").unwrap(), vec![2]);
        assert_eq!(parse_pages("1-3").unwrap(), vec![0, 1, 2]);
        assert_eq!(parse_pages("1,4,6-8").unwrap(), vec![0, 3, 5, 6, 7]);
        assert!(parse_pages("0").is_err());
        assert!(parse_pages("5-2").is_err());
        assert!(parse_pages("x").is_err());
    }
}
