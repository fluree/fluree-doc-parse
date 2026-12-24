use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

/// Adaptive document parsing: text and structure (headings, tables, lists,
/// forms) from PDF, Markdown, HTML, DOCX, PPTX and XLSX, speaker turns from
/// WebVTT and SubRip transcripts, and threads from email.
///
/// PDF structure is inferred from layout, with per-page signals telling you
/// which pages would benefit from model-tier escalation; the other formats
/// declare their structure and are read directly. Every source produces the
/// same element model, so all five output formats work for all of them.
#[derive(Parser, Debug)]
#[command(name = "fdoc", version, propagate_version = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,

    /// Enable verbose output (per-document timing on stderr)
    #[arg(long, short = 'v', global = true, conflicts_with = "quiet")]
    pub verbose: bool,

    /// Suppress non-essential output
    #[arg(long, short = 'q', global = true, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Disable colored output (also respects NO_COLOR env var)
    #[arg(long, global = true)]
    pub no_color: bool,

    #[command(flatten)]
    pub limits: LimitArgs,
}

/// What one document may take (`docs/reference/limits.md`). Each flag
/// overrides its `FDOC_MAX_*` variable, which overrides `[limits]` in the
/// config; unset, the built-in default holds.
#[derive(Args, Debug, Clone, Default)]
#[command(next_help_heading = "Limits")]
pub struct LimitArgs {
    /// Memory one document's elements, cells, text and parts may take, in
    /// MiB (default 2560); a PDF past it is read to its last whole page,
    /// the rest listed unread, `PastMemoryLimit` [env: FDOC_MAX_MEMORY]
    #[arg(long, global = true, value_name = "MIB")]
    pub max_memory: Option<u64>,

    /// Steps of the layout passes and parsers' loops one document may take
    /// (default 268435456); a PDF past it is read to its last whole page,
    /// the rest listed unread, `PastWorkLimit` [env: FDOC_MAX_WORK]
    #[arg(long, global = true, value_name = "STEPS")]
    pub max_work: Option<u64>,

    /// Pages a PDF or XPS document is read to; those past it are listed
    /// unread, `PastPageLimit` (default 10000). Past 250000, it also raises
    /// the pages a document may list [env: FDOC_MAX_PAGES]
    #[arg(long, global = true, value_name = "N")]
    pub max_pages: Option<usize>,

    /// Pixels a page is rendered with; a larger page is drawn at the scale
    /// that fits, a larger GIF or BMP sent to a model reduced to fit
    /// (default 64000000) [env: FDOC_MAX_RENDER_PIXELS]
    #[arg(long, global = true, value_name = "N")]
    pub max_render_pixels: Option<u64>,
}

/// An OCR engine this build can run.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum OcrEngineName {
    /// PP-OCRv6 small through oar-ocr, on ONNX Runtime
    #[value(name = "oar-ocr")]
    OarOcr,
}

/// What hears a recording's speech.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranscribeEngine {
    /// The configured multimodal model: speech with its speakers, a
    /// video's text on the screen and its shots
    Model,
    /// Whisper, on this machine: speech only, no speaker, nothing sent
    Whisper,
}

#[derive(Subcommand, Debug)]
// `Convert` carries every flag and is much the largest variant. Boxing it
// would change a public type (`cli` is part of the library), and an outside
// caller that builds or matches `Commands::Convert(ConvertArgs { .. })` would
// break; one `Commands` is parsed per process, so the size costs nothing.
#[expect(
    clippy::large_enum_variant,
    reason = "public API: Convert keeps ConvertArgs unboxed for outside callers"
)]
pub enum Commands {
    /// Convert documents to Markdown, XHTML, DoCO JSON-LD, JSON or text
    ///
    /// Reads PDF and XPS, Markdown, plain text and XML, HTML, DOCX and DOC, PPTX and PPT, XLSX, XLS and XLSB,
    /// ODT, ODS and ODP, RTF, EPUB, MHTML web archives (.mht), CSV and TSV, WebVTT and SubRip transcripts, email (.eml, .msg, winmail.dat) and
    /// images. PDF and XPS structure is inferred from layout; the others
    /// declare theirs and carry no geometry.
    ///
    /// Examples:
    ///   fdoc convert report.pdf
    ///   fdoc convert report.pdf --format json -o report.json
    ///   fdoc convert ./docs/ --out-dir ./out -j 8
    ///   cat report.pdf | fdoc convert -
    Convert(ConvertArgs),

    /// Read crops or images with the built-in OCR engine into word files
    ///
    /// Writes one `--ocr-words` sidecar per image, `<image stem>.json`, for
    /// `fdoc convert --ocr-words`. Given the directory `fdoc dev
    /// render-routed` wrote, reads only the crops whose words a page takes
    /// (by the manifest's `reason`); given image files, reads them all.
    ///
    /// Examples:
    ///   fdoc dev render-routed report.pdf crops/
    ///   fdoc ocr crops/ --models ~/assets/ocr --out words/
    ///   fdoc convert report.pdf --ocr-words words/
    Ocr(OcrArgs),

    /// Extract AcroForm fields: name, type, value, bbox (JSON)
    ///
    /// Filled-in form values live in widget annotations, not the content
    /// stream, so a completed form converts as its blank template; this
    /// command reads the values, with placement in render coordinates.
    Forms {
        /// PDF file to read
        pdf: PathBuf,
    },

    /// Per-page routing verdicts: which pages need model escalation
    ///
    /// Every page is measured (glyph counts, Unicode resolution, image
    /// coverage) and reported as deterministic, or as needing escalation:
    /// Scanned / NearBlank (the text is pixels), BrokenText (glyphs whose
    /// Unicode cannot be trusted), or raster regions the text layer cannot
    /// read. Over a directory this prints the escalation rate — the number
    /// that prices a deployment.
    #[command(visible_alias = "route")]
    Triage {
        /// PDF file or directory of PDFs
        path: PathBuf,
        /// The mode to count crops for, as `convert --mode` decides it: only
        /// `vlm` sends crops to a model, and `CROPS` counts them before OCR
        /// reads, so a run sends that many or fewer [env: FDOC_MODE]
        #[arg(long, value_name = "MODE")]
        mode: Option<crate::mode::Mode>,
    },

    /// Show or set configuration: the deep reader's provider and credentials
    ///
    /// With nothing configured, `fdoc convert` never leaves the deterministic
    /// tier and never reaches the network. Naming a provider is what turns
    /// escalation on.
    ///
    /// Examples:
    ///   fdoc config gemini --credentials ~/sa-key.json
    ///   fdoc config gemini --api-key-file ~/.config/gemini-api-key
    ///   fdoc config show
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },

    /// Render pages to PNG, in the coordinate space the output's bboxes use
    ///
    /// The images an annotation overlay is drawn on. Rendering elsewhere and
    /// positioning with our coordinates means reconciling two PDF
    /// implementations; these come from the same parse, so they agree by
    /// construction.
    ///
    /// Coordinates in `--format json` and `doco` are PDF user units with a
    /// top-left origin: multiply by the scale to get pixels.
    Render {
        /// PDF file or directory of PDFs
        path: PathBuf,
        /// Directory to write `<stem>_p<N>.png` into
        #[arg(default_value = "page-renders")]
        out: PathBuf,
        /// Oversampling factor; 2 is ~144 dpi
        #[arg(long, default_value_t = 2.0, value_name = "N")]
        scale: f32,
        /// Restrict to these 1-based pages, e.g. `3`, `1-5`, or `1,4,9-12`
        #[arg(long, value_name = "RANGES")]
        pages: Option<String>,
    },

    /// Generate shell completions
    Completions {
        /// Shell to generate completions for
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },

    /// Pipeline-internals commands for debugging extraction (unstable)
    ///
    /// These expose intermediate layout state — raw glyphs, assembled lines,
    /// blocks, detected furniture, table geometry. Their output formats are
    /// not a compatibility surface and may change at any time.
    Dev {
        #[command(subcommand)]
        command: DevCommands,
    },

    // Hidden single-file compatibility forms of `convert` (equivalent to
    // `convert <pdf> --format <fmt> --no-escalate`); scripts shell these.
    #[command(hide = true)]
    Md { pdf: PathBuf },
    #[command(hide = true)]
    Json { pdf: PathBuf },
    #[command(hide = true)]
    Xhtml { pdf: PathBuf },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// GitHub-flavored Markdown
    Md,
    /// XHTML fragments (h1-h6/p/ul/table)
    Xhtml,
    /// DoCO-typed elements with bounding boxes (flat JSON, not JSON-LD)
    Json,
    /// DoCO JSON-LD graph: sections, containment, table cells, char offsets,
    /// page/bbox provenance — insertable into a Fluree ledger directly
    Doco,
    /// Plain-text projection; `doco` char offsets index into exactly this
    Text,
    /// Projection conformance (dev): each format written, read back and
    /// held to the element model; the violations as JSON
    #[value(hide = true)]
    Conform,
}

/// How `--split` cuts a recording.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitHow {
    /// A video cut at its keyframes into segments, each sent whole
    Segments,
    /// The sound cut into parts, a video's frames read as pictures
    Frames,
}

/// Where `--transcript` takes a recording's speech from.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TranscriptFrom {
    /// Its subtitles where they say what is spoken, else the model
    #[default]
    Auto,
    /// Its subtitles, whatever they are; an error where there are none
    Subtitles,
    /// The model, whatever subtitles it has
    Model,
}

/// How `--format md` writes a link.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdLinks {
    /// `[words](address)`, or `<address>` where the words are the address
    Inline,
    /// The words alone; the addresses stay in json, doco and xhtml
    Text,
}

impl From<MdLinks> for fluree_doc_model::MdLinks {
    fn from(m: MdLinks) -> Self {
        match m {
            MdLinks::Inline => Self::Inline,
            MdLinks::Text => Self::Text,
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct ConvertArgs {
    /// Input documents: files, directories, or `-` for stdin (a PDF, a
    /// transcript, an email, a web archive, an image (PNG, JPEG, TIFF, GIF, BMP,
    /// WebP), a Word, Excel or PowerPoint 97-2003 file, an Excel binary
    /// workbook, an OpenDocument file, an EPUB book, RTF, an XML document, an
    /// audio or video recording, a media asset or a record)
    #[arg(required = true, value_name = "FILE|DIR|-")]
    pub inputs: Vec<PathBuf>,

    /// Output format
    #[arg(long, short = 'f', value_enum, default_value_t = Format::Md)]
    pub format: Format,

    /// How `--format md` writes links
    #[arg(long, value_enum, default_value_t = MdLinks::Inline, value_name = "MODE")]
    pub md_links: MdLinks,

    /// Write output to this file (single input only; default stdout)
    #[arg(long, short = 'o', value_name = "FILE", conflicts_with = "out_dir")]
    pub output: Option<PathBuf>,

    /// Write one output file per input into this directory
    #[arg(long, value_name = "DIR")]
    pub out_dir: Option<PathBuf>,

    /// Restrict output to these 1-based pages, e.g. `3`, `1-5`, or `1,4,9-12`
    #[arg(long, value_name = "RANGES")]
    pub pages: Option<String>,

    /// Parallel workers for batch conversion (0 = one per core)
    #[arg(long, short = 'j', default_value_t = 0, value_name = "N")]
    pub jobs: usize,

    /// What the run may use beyond the document [env: FDOC_MODE]
    ///
    /// `deterministic` (the default): the document alone, nothing leaves the
    /// machine. `ocr`: and the built-in OCR engine on pages and regions
    /// whose text is pixels; needs the OCR assets (`--models`). `vlm`: and
    /// the configured model reader, for what OCR cannot do and for audio and
    /// video; needs the assets (not for recordings alone) and a reader
    /// (`fdoc config gemini`). Overrides `mode` in the config.
    /// A mode whose needs are not met is an error.
    #[arg(long, value_name = "MODE")]
    pub mode: Option<crate::mode::Mode>,

    /// Directory of model-tier readings (`<stem>_<crop>.json`; `<stem>_m<n>.json`
    /// for an image a document places in its flow: DOCX, XLSX, PPTX, .ppt,
    /// OpenDocument, EPUB, web archive, XPS, e-mail) to splice into
    /// the output [env: FDOC_TIER_RESULTS]
    #[arg(long, value_name = "DIR")]
    pub tier_results: Option<PathBuf>,

    /// Directory of table-structure readings for three-way arbitration
    /// [env: FDOC_STRUCTURE_RESULTS]
    #[arg(long, value_name = "DIR")]
    pub structure_results: Option<PathBuf>,

    /// Directory of OCR word readings (`<stem>_p<N>_full.json`,
    /// `<stem>_p<N>_r<i>.json`; `<stem>.json` for a bare image,
    /// `<stem>_m<n>[_<k>].json` for a DOCX's or an XLSX's pictures and an
    /// e-mail's inline images) read as glyphs on the
    /// pages and regions the router sends a reader [env: FDOC_OCR_WORDS]
    #[arg(long, value_name = "DIR", conflicts_with = "ocr")]
    pub ocr_words: Option<PathBuf>,

    /// Read routed pages and regions with this OCR engine [env: FDOC_OCR]
    ///
    /// Superseded by `--mode ocr`; still names the engine, and asks for
    /// `ocr` at least. Needs the assets directory (`--models`). Overrides
    /// `ocr.engine` in the config.
    #[arg(long, value_enum, value_name = "ENGINE")]
    pub ocr: Option<OcrEngineName>,

    /// The OCR assets directory: the models and ONNX Runtime, each checked
    /// against the hash this build pins before loading [env: FDOC_OCR_MODELS]
    #[arg(long, value_name = "DIR")]
    pub models: Option<PathBuf>,

    /// Most megapixels the OCR engine reads in one pass (default 12.5); a
    /// larger image is read in overlapping strips [env:
    /// FDOC_OCR_MAX_MEGAPIXELS]
    ///
    /// Overrides `ocr.max_megapixels` in the config. A pass costs about 230
    /// bytes a pixel while it is read.
    #[arg(long, value_name = "MPX")]
    pub ocr_max_megapixels: Option<f64>,

    /// Emit [[VLM:...]] anchor tokens where escalated crops belong, for an
    /// external tier to fill. With a reader (--tier-results, or a model
    /// called in the run), keep the ones it did not answer
    /// [env: FDOC_VLM_ANCHORS]
    #[arg(long)]
    pub emit_anchors: bool,

    /// Decode the images to tell those holding text from pictures, without
    /// reading them
    ///
    /// Escalation, OCR and the anchors probe the images already. A plain
    /// run does not, and counts each image the text layer does not cover as
    /// not examined (`Unprobed` under `--unread-regions`); with this flag it
    /// counts them as the router sees them (`Region`, `Small`, `NotTexty`).
    /// The decode is most of what an image costs.
    #[arg(long)]
    pub probe_images: bool,

    /// Write the raster regions no reader transcribed into the output:
    /// `doc:unreadRegions` in DoCO, with every region listed and why, and a
    /// comment in Markdown and XHTML for those the router sent a reader to
    ///
    /// Without it, those are said on stderr only. A region may hold content
    /// or not (a probe can take a photograph for text), and the output says
    /// what the document holds, not where a run did not look.
    #[arg(long)]
    pub unread_regions: bool,

    /// What every node IRI minted by `--format doco` starts with, as
    /// `<IRI>-element-3` (default: the `--doc-iri`, else
    /// `urn:fluree-doc-parse:<stem>-<first 12 hex digits of the SHA-256>`).
    /// One input only
    #[arg(long, value_name = "IRI")]
    pub base_iri: Option<String>,

    /// Stamp `--format doco` nodes with `doc:sourceDocument <IRI>` — the tag
    /// a re-extraction's cleanup transaction retracts by. One input only
    #[arg(long, value_name = "IRI")]
    pub doc_iri: Option<String>,

    /// What `--format doco` records as the input's name, `doc:sourceName`
    /// (default: the input's file name; none from stdin). One input only
    #[arg(long, value_name = "NAME")]
    pub source_name: Option<String>,

    /// Superseded by `--mode vlm`, which it asks for
    #[arg(long, conflicts_with = "no_escalate")]
    pub escalate: bool,

    /// Never call a model, whatever `--mode`'s variable or the config says:
    /// `vlm` reads as `ocr`
    #[arg(long)]
    pub no_escalate: bool,

    /// Fail a PDF that yields nothing: no text, and no page or region
    /// reported unread
    ///
    /// Such a PDF is warned about either way: a damaged file (a broken
    /// page tree, a flipped byte) reads exactly like a blank one, or one
    /// whose text is drawn as vector outlines. With this
    /// flag it counts as a failed input, and the exit status is non-zero.
    #[arg(long)]
    pub strict: bool,

    /// Also read the notes reviewers left: a PDF's annotations (sticky
    /// notes, free text, the comments on highlights) and the comments of a
    /// Word, OpenDocument or RTF document
    ///
    /// Each is marked as what it is (`evidence` `annotation` or `comment`):
    /// a PDF's after its page's text, a document's comments after the rest.
    /// Off by default: they are not the document's own text, and a
    /// highlight's note often repeats the text it marks.
    #[arg(long)]
    pub comments: bool,

    /// Ask the configured model reader (`fdoc config gemini`) for a short
    /// description of each picture: an image given on its own, the pictures
    /// a document places in its flow (DOCX, XLSX, PPTX, .ppt, OpenDocument,
    /// EPUB, web archive, XPS, e-mail), a PDF's figures and photographs
    ///
    /// Each written as a `doc:Description` after the figure it describes,
    /// in every format, and recorded in `doc:descriptionReadings`. Not sent:
    /// pictures under 48 × 400 pixels, those that are text (a page, a
    /// screen, a form: OCR's), a PDF's scanned pages; a chart or a photograph
    /// with some text in it is described, and OCR still reads its text. Each
    /// image once, shrunk to 768 pixels on its long side, at most 64 a
    /// document. Works in any mode, and is an error without a configured
    /// reader or with --no-escalate. Off by default: a description is a model's sentence, not the
    /// document's.
    #[arg(long, conflicts_with = "no_escalate")]
    pub describe_images: bool,

    /// The language descriptions are written in, as the model is told it
    /// (`fr`, `German`): the document's, where the caller knows it;
    /// default: English
    #[arg(long, value_name = "LANGUAGE", requires = "describe_images")]
    pub describe_language: Option<String>,

    /// Also ask for a description of each shot of a video, each placed at
    /// its time as a description (`doc:Description`)
    ///
    /// A recording's speech, and a video's text on the screen, are always
    /// asked for: they are its content. A shot's description is the
    /// model's text, not the recording's, so it is asked for only with
    /// this flag. A recording is read by the configured model, with --mode
    /// vlm, or from its answer given with --tier-results.
    #[arg(long)]
    pub describe_shots: bool,

    /// What hears a recording's speech: `model` (the configured model) or
    /// `whisper` (Whisper, on this machine) [env: FDOC_TRANSCRIBE]
    ///
    /// Unset, the model hears it where one is configured and called, with
    /// --mode vlm, and Whisper elsewhere where a Whisper model is set.
    /// Whisper sends nothing anywhere, names no speaker and describes no
    /// shot; --on-screen has the text a video shows read beside it by OCR.
    /// Needs a build with the `whisper` feature. Overrides `transcribe` in the config.
    #[arg(long, value_enum, value_name = "ENGINE")]
    pub transcribe: Option<TranscribeEngine>,

    /// The Whisper model: a ggml file this build pins, as
    /// tools/whisper-assets/fetch.py fetches it (`ggml-small-q8_0.bin`)
    /// [env: FDOC_WHISPER_MODEL]
    ///
    /// Checked against its SHA-256 before it is loaded. Overrides
    /// `whisper.model` in the config.
    #[arg(long, value_name = "FILE")]
    pub whisper_model: Option<PathBuf>,

    /// The language Whisper hears, an ISO 639-1 code (`en`, `fr`), or
    /// `auto` to detect it (the default) [env: FDOC_WHISPER_LANGUAGE]
    ///
    /// Detected from the opening and kept to the end, and said on stderr: an
    /// opening in another language has the rest heard in that one.
    #[arg(long, value_name = "CODE")]
    pub whisper_language: Option<String>,

    /// Where a recording's speech is taken from: `auto` (its subtitles
    /// where they say what is spoken, else the model), `subtitles`, or
    /// `model`
    ///
    /// `auto` reads a subtitle file given with --subtitles, else a `.vtt`
    /// or `.srt` named for the recording beside it (`talk.vtt`,
    /// `talk.en.srt`), else a text track of its container (MP4 `tx3g` or
    /// `wvtt`; Matroska or WebM SubRip, ASS, SSA or WebVTT) in the
    /// language of its sound, neither forced nor partial; else the model
    /// is called, as without subtitles. Subtitles read make no model
    /// call, unless the picture is asked of it too (--on-screen,
    /// --describe-shots). `model` has the speech heard whatever subtitles
    /// there are, by what --transcribe names. `-v` names the track chosen and says why each
    /// other was not.
    #[arg(long, value_enum, default_value_t = TranscriptFrom::Auto, value_name = "FROM")]
    pub transcript: TranscriptFrom,

    /// The subtitle file (WebVTT or SubRip) a recording's speech is read
    /// from, in place of a transcription (single input only)
    #[arg(long, value_name = "FILE")]
    pub subtitles: Option<PathBuf>,

    /// With a video's speech read from its subtitles or heard by Whisper,
    /// read the text on its screen too: beside subtitles by the model, its
    /// speech not asked, else by OCR on this machine
    ///
    /// Without it (or --split=frames) only the speech is read, and the text
    /// the video shows is not. Nothing to read it (no OCR set up, and no
    /// model where one may be asked) is an error. Beside subtitles,
    /// --describe-shots asks the model for the picture too.
    #[arg(long)]
    pub on_screen: bool,

    /// Read a recording's sound track in this language (`fr`, `fra`,
    /// `en-GB`), and its subtitles in the same one
    ///
    /// Of several sound tracks, the one its container declares in the
    /// language is read, the one it flags as the default first; a recording
    /// that declares others and not this one is refused, its tracks listed.
    /// The one track of a recording, or the one --audio-track names, is
    /// read whatever it declares, its speech taken to be in LANG. Without
    /// this flag, the track flagged as the default is read, else the first,
    /// and its speech is in the language it declares.
    #[arg(long, value_name = "LANG", value_parser = language)]
    pub audio_language: Option<String>,

    /// Read this sound track of a recording, counted from 1 as `-v` lists
    /// them
    ///
    /// The others are sent to no model: a recording of several is sent as
    /// one that holds this one alone.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..))]
    pub audio_track: Option<u16>,

    /// Read a recording in parts even when one request would take it:
    /// `--split` or `--split=segments` cuts a video at its keyframes,
    /// `--split=frames` reads its sound and its frames apart
    ///
    /// A recording past what one request takes inline (20 MB, or the
    /// longest a recording is sent whole) is read on its own, in this
    /// order: uploaded whole through the Gemini API's Files API (with an
    /// API key; not with --no-upload); else, a video, cut at its keyframes
    /// into segments, each a video of its own sent whole, picture and
    /// sound, copied without decoding; else its sound alone separated and
    /// cut into parts, a video's frames kept at its changes of picture. Each part is one call, the answers put back
    /// on one timeline.
    ///
    /// `segments` is the default: the model sees every second of the picture. `frames` sends the sound alone and reads the
    /// frames kept (at most one every five seconds, at least one a minute)
    /// as pictures; it sends less of the picture, and needs ffmpeg, which you
    /// install (`media.ffmpeg`): without it the sound alone is read.
    ///
    /// Where no model reads the recording (--transcribe whisper, subtitles),
    /// `frames` reads its picture on this machine and keeps its frames as
    /// figures, and `segments` does nothing but say so.
    #[arg(
        long,
        value_enum,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "segments",
        value_name = "HOW",
        conflicts_with = "no_split"
    )]
    pub split: Option<SplitHow>,

    /// Refuse a recording too large for one request rather than read it in
    /// parts
    #[arg(long)]
    pub no_split: bool,

    /// The longest a part of a recording read in parts lasts, in seconds
    ///
    /// A video's segments are cut at its keyframes, so a part lasts up to
    /// this, as far as the keyframes before it allow. Without it, a part is
    /// as long as one request takes; a video's sound, read apart from its
    /// frames, is cut into parts of a minute, so that the times a model
    /// gives in it stay near its frames'.
    #[arg(long, value_name = "SECONDS", value_parser = clap::value_parser!(u64).range(1..=86_400))]
    pub max_part_seconds: Option<u64>,

    /// Never upload a recording through the provider's Files API: read one
    /// past one inline request in parts instead
    ///
    /// An uploaded file is deleted once read, and kept by the provider for
    /// 48 hours at most if it cannot be.
    #[arg(long)]
    pub no_upload: bool,

    /// Save each email's attachments, and the files each PDF embeds, under
    /// DIR/<input stem>/, to convert on their own
    ///
    /// An attachment is a document of its own. Without this flag the
    /// output describes the attachments and does not include them.
    #[arg(long, value_name = "DIR")]
    pub attachments: Option<PathBuf>,

    /// Also convert each email's attachments, and those of the messages
    /// attached to it, into DIR/<email stem>/<sha256>.<format>
    ///
    /// Each file once, by the SHA-256 of its bytes, in the format asked
    /// for; three levels of attached messages deep, at most 200 files of
    /// 64 MiB each and 256 MiB in all. Needs --attachments.
    #[arg(long, requires = "attachments")]
    pub parse_attachments: bool,

    /// Read XML and JSON records, and media assets (AXF), as this reading
    /// plan says
    ///
    /// A JSON file naming the fields that are text, in reading order, the
    /// fields holding the title and dates, and the tracks read as speech or
    /// sections. An `.xml` or `.json` input is read as a record only with a
    /// plan; a media asset without one is read as its title, its dates and
    /// its caption track.
    #[arg(long, value_name = "FILE")]
    pub reading_plan: Option<PathBuf>,
}

/// A `--audio-language`: a code that names a language.
fn language(code: &str) -> Result<String, String> {
    if fluree_doc_media::subtitles::names_a_language(code) {
        Ok(code.to_string())
    } else {
        Err("not a language's code (`en`, `eng`, `en-GB`)".into())
    }
}

#[derive(Args, Debug)]
pub struct OcrArgs {
    /// A crops directory with its `manifest.jsonl`, or image files (PNG,
    /// JPEG, TIFF, GIF, BMP, WebP)
    #[arg(required = true, value_name = "DIR|IMAGE")]
    pub inputs: Vec<PathBuf>,

    /// The engine
    #[arg(long, value_enum, default_value_t = OcrEngineName::OarOcr)]
    pub engine: OcrEngineName,

    /// The OCR assets directory [env: FDOC_OCR_MODELS]
    #[arg(long, value_name = "DIR")]
    pub models: Option<PathBuf>,

    /// Where to write the word files
    #[arg(long, value_name = "DIR")]
    pub out: PathBuf,

    /// Most megapixels the engine reads in one pass (default 12.5); a
    /// larger image is read in overlapping strips [env:
    /// FDOC_OCR_MAX_MEGAPIXELS]
    #[arg(long, value_name = "MPX")]
    pub max_megapixels: Option<f64>,

    /// Images read at once, each on one thread (0 = one per core)
    #[arg(long, short = 'j', default_value_t = 0, value_name = "N")]
    pub jobs: usize,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommands {
    /// Print the config file in effect, or where one would be written
    Path,
    /// Show the current settings, and whether escalation is ready
    Show,
    /// Write a commented starting config
    Init {
        /// Write the per-user config instead of `./.fdoc/config.toml`
        #[arg(long)]
        global: bool,
    },
    /// Set one dotted key, e.g. `mode ocr`
    Set {
        /// Dotted key, e.g. `escalation.model`
        key: String,
        /// Value; `true`/`false` and integers keep their type
        value: String,
    },
    /// Configure Gemini as the deep reader, on Vertex AI or the Gemini API
    ///
    /// Vertex AI: point --credentials at a service-account JSON key holding
    /// the Vertex AI User role. The Gemini API (Google AI Studio): point
    /// --api-key-file at a file holding the API key alone. The file is
    /// checked here rather than mid-batch; the key itself is never written
    /// to the config.
    #[command(group(clap::ArgGroup::new("service").required(true).args(["credentials", "api_key_file"])))]
    Gemini {
        /// Path to the service-account JSON key (Vertex AI)
        #[arg(long, value_name = "FILE")]
        credentials: Option<PathBuf>,
        /// Path to a file holding a Gemini API key (the Gemini API)
        #[arg(long, value_name = "FILE")]
        api_key_file: Option<PathBuf>,
        /// Cloud project, for Vertex AI; read from the key file when omitted
        #[arg(long, value_name = "ID", conflicts_with = "api_key_file")]
        project: Option<String>,
        /// Model name, passed to the service unchanged
        #[arg(long, value_name = "NAME")]
        model: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum DevCommands {
    /// T0/T1 metrics over a corpus directory
    Probe { dir: PathBuf },
    /// Resolve a text span to overlay rectangles
    Find { pdf: PathBuf, text: String },
    /// Assembled lines (layout pass 1)
    Lines { pdf: PathBuf, page: Option<usize> },
    /// Horizontal gap distribution (word/block-split tuning)
    Gaps { path: PathBuf },
    /// Measured gap around a character pair
    Pair { pdf: PathBuf, text: String },
    /// Detected headers/footers/watermarks
    Furniture { pdf: PathBuf },
    /// Vertical gap distribution (leading vs paragraph breaks)
    Leading { path: PathBuf },
    /// Paragraph blocks with furniture stripped
    Blocks { pdf: PathBuf, page: Option<usize> },
    /// PDF bookmark tree (heading ground truth)
    Outline { pdf: PathBuf },
    /// Link annotations with the anchor text each one covers
    Links { pdf: PathBuf },
    /// Detected headings with evidence and level
    Headings { pdf: PathBuf },
    /// Ruling lines and fills (table geometry)
    Rules { pdf: PathBuf, page: Option<usize> },
    /// Detected table grids with cell text
    Tables { pdf: PathBuf, page: Option<usize> },
    /// Chart and diagram regions inferred from drawn shapes
    Figures { pdf: PathBuf, page: Option<usize> },
    /// Fidelity control: our own text checked against the page's glyphs
    Fidelity { pdf: PathBuf },
    /// Column regions with x-occupancy profiles
    Columns { pdf: PathBuf, page: Option<usize> },
    /// Aligned-table candidates before/after corroboration
    Aligned { pdf: PathBuf },
    /// Glyph weight histogram by font size (bold detection)
    Weights { pdf: PathBuf },
    /// Raw glyphs in draw order, optionally restricted to a y-band
    Glyphs {
        pdf: PathBuf,
        #[arg(default_value_t = 0)]
        page: usize,
        y0: Option<f64>,
        y1: Option<f64>,
    },
    /// Render every page to PNG at 2x
    RenderPages {
        path: PathBuf,
        #[arg(default_value = "page-renders")]
        out: PathBuf,
    },
    /// Render routed pages/regions to PNG crops with a splice manifest
    RenderRouted {
        path: PathBuf,
        #[arg(default_value = "routed-crops")]
        out: PathBuf,
        /// Also crop the raster regions too small to be worth a model's call,
        /// which an OCR engine still reads (reason `small_region`)
        #[arg(long)]
        ocr_regions: bool,
        /// Render each crop at the resolution of the image under it (up to
        /// 300 dpi) rather than the model's 2×, for an OCR engine. The
        /// manifest records each crop's `scale` either way
        #[arg(long)]
        stored_resolution: bool,
        /// The mode whose crops to render, as `convert --mode` decides it;
        /// `ocr` and over crop the small regions too [env: FDOC_MODE]
        #[arg(long, value_name = "MODE")]
        mode: Option<crate::mode::Mode>,
    },
    /// Render a region manifest's crops via the pipeline's own crop path
    RenderCrops {
        manifest: PathBuf,
        corpus: PathBuf,
        #[arg(default_value = "crops")]
        out: PathBuf,
    },
    /// Each format's projection read back and held to the element model:
    /// violations by format and class (docs/design/conformance.md)
    Conform {
        /// Files or directories to check
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        /// One JSON line per file, every violation listed
        #[arg(long)]
        json: bool,
    },
    /// Per-stage wall clock over a file or corpus, measured in one process
    Timings {
        path: PathBuf,
        /// Discard this many passes before measuring.
        #[arg(long, default_value_t = 1)]
        warmup: usize,
        /// Report the median of this many measured passes.
        #[arg(long, default_value_t = 5)]
        runs: usize,
    },
}
