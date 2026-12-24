pub mod common;
pub mod completions;
pub mod config_cmd;
pub(crate) mod content;
pub mod convert;
pub mod dev;
pub mod forms;
pub(crate) mod hear;
pub mod ocr;
pub(crate) mod read_by;
pub mod render;
pub(crate) mod screen;
pub mod triage;

use crate::cli::{Cli, Commands, ConvertArgs, DevCommands, Format, MdLinks};

/// Dispatch a parsed CLI to its command, returning the process exit code.
///
/// Every command but `config` reads within the limits the `--max-*` flags,
/// the `FDOC_MAX_*` variables and the config's `[limits]` set: resolved
/// once, here, for every document it reads.
pub fn run(cli: Cli) -> i32 {
    if matches!(cli.command, Commands::Config { .. }) {
        return dispatch(cli);
    }
    let limits = match limits(&cli.limits) {
        Ok(l) => l,
        Err(e) => {
            say!("error: {e}");
            return 2;
        }
    };
    fluree_doc_model::budget::limited_to(limits, || dispatch(cli))
}

/// The limits `flags` set, over the environment, over the config file. A
/// config that does not read is warned about, and its limits not taken; a
/// key its `[limits]` does not know, or a value of the wrong type, warned
/// about and ignored.
fn limits(flags: &crate::cli::LimitArgs) -> Result<fluree_doc_model::budget::Limits, String> {
    let config = match crate::config::load() {
        Ok(l) => {
            for w in l.config.limits.warnings() {
                say!("warning: {}: {w}", l.path.display());
            }
            l.config.limits
        }
        Err(e) => {
            say!("warning: {e}");
            say!("         its [limits] are not applied");
            crate::config::Limits::default()
        }
    };
    config.resolve(flags, |v| std::env::var(v).ok())
}

fn dispatch(cli: Cli) -> i32 {
    match cli.command {
        Commands::Convert(args) => convert::run(&args, cli.verbose, cli.quiet),
        Commands::Ocr(args) => ocr::run(&args, cli.verbose, cli.quiet),
        Commands::Forms { pdf } => forms::run(&pdf),
        Commands::Triage { path, mode } => triage::run(&path, mode),
        Commands::Config { command } => config_cmd::run(command),
        Commands::Render {
            path,
            out,
            scale,
            pages,
        } => render::run(&path, &out, scale, pages.as_deref()),
        Commands::Completions { shell } => {
            completions::run(shell);
            0
        }
        Commands::Dev {
            command: DevCommands::Conform { inputs, json },
        } => dev::conform(&inputs, json),
        Commands::Dev { command } => run_dev(command),
        // Hidden single-file compatibility forms of `convert`.
        Commands::Md { pdf } => convert::run(&compat(pdf, Format::Md), false, true),
        Commands::Json { pdf } => convert::run(&compat(pdf, Format::Json), false, true),
        Commands::Xhtml { pdf } => convert::run(&compat(pdf, Format::Xhtml), false, true),
    }
}

pub(crate) fn compat(pdf: std::path::PathBuf, format: Format) -> ConvertArgs {
    ConvertArgs {
        inputs: vec![pdf],
        format,
        md_links: MdLinks::Inline,
        output: None,
        out_dir: None,
        pages: None,
        jobs: 1,
        // The compatibility forms read deterministically, whatever mode the
        // machine's config or environment names. Scripts shell these, and
        // their output has to be reproducible offline by whoever reads it.
        mode: Some(crate::mode::Mode::Deterministic),
        tier_results: None,
        structure_results: None,
        ocr_words: None,
        ocr: None,
        models: None,
        ocr_max_megapixels: None,
        emit_anchors: false,
        probe_images: false,
        unread_regions: false,
        base_iri: None,
        doc_iri: None,
        source_name: None,
        escalate: false,
        no_escalate: false,
        strict: false,
        comments: false,
        describe_images: false,
        describe_language: None,
        describe_shots: false,
        transcribe: None,
        whisper_model: None,
        whisper_language: None,
        transcript: crate::cli::TranscriptFrom::Auto,
        subtitles: None,
        on_screen: false,
        audio_track: None,
        audio_language: None,
        split: None,
        no_split: false,
        max_part_seconds: None,
        no_upload: false,
        attachments: None,
        parse_attachments: false,
        reading_plan: None,
    }
}

/// A `dev` command, and the exit code it ends with: 1 where an input could
/// not be read, for the commands that read a path given or a directory.
fn run_dev(cmd: DevCommands) -> i32 {
    match cmd {
        DevCommands::Probe { dir } => dev::probe(&dir),
        DevCommands::Find { pdf, text } => {
            dev::find(&pdf, &text);
            0
        }
        DevCommands::Lines { pdf, page } => {
            dev::lines(&pdf, page);
            0
        }
        DevCommands::Gaps { path } => dev::gaps(&path),
        DevCommands::Pair { pdf, text } => {
            dev::pair(&pdf, &text);
            0
        }
        DevCommands::Furniture { pdf } => {
            dev::furn(&pdf);
            0
        }
        DevCommands::Leading { path } => dev::leading(&path),
        DevCommands::Blocks { pdf, page } => {
            dev::blocks(&pdf, page);
            0
        }
        DevCommands::Outline { pdf } => {
            dev::outline_cmd(&pdf);
            0
        }
        DevCommands::Links { pdf } => {
            dev::links(&pdf);
            0
        }
        DevCommands::Headings { pdf } => {
            dev::headings(&pdf);
            0
        }
        DevCommands::Rules { pdf, page } => {
            dev::rules(&pdf, page);
            0
        }
        DevCommands::Tables { pdf, page } => {
            dev::tables(&pdf, page);
            0
        }
        DevCommands::Figures { pdf, page } => {
            dev::figures(&pdf, page);
            0
        }
        DevCommands::Fidelity { pdf } => {
            dev::fidelity(&pdf);
            0
        }
        DevCommands::Columns { pdf, page } => {
            dev::columns(&pdf, page);
            0
        }
        DevCommands::Aligned { pdf } => {
            dev::aligned_diag(&pdf);
            0
        }
        DevCommands::Weights { pdf } => dev::weights(&pdf),
        DevCommands::Glyphs { pdf, page, y0, y1 } => dev::glyphs(&pdf, page, y0, y1),
        DevCommands::RenderPages { path, out } => dev::render_pages(&path, &out),
        DevCommands::Timings { path, warmup, runs } => dev::timings(&path, warmup, runs),
        DevCommands::Conform { .. } => unreachable!("dispatched with its exit code"),
        DevCommands::RenderRouted {
            path,
            out,
            ocr_regions,
            stored_resolution,
            mode,
        } => dev::render_routed(&path, &out, ocr_regions, stored_resolution, mode),
        DevCommands::RenderCrops {
            manifest,
            corpus,
            out,
        } => {
            dev::render_crops(&manifest, &corpus, &out);
            0
        }
    }
}
