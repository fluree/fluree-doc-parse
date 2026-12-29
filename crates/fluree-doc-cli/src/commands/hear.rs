//! A recording heard by Whisper on this machine (`--transcribe whisper`),
//! rather than read by the configured model.
//!
//! Which of the two reads a recording ([`chosen`]): what `--transcribe`,
//! `FDOC_TRANSCRIBE` or the config's `transcribe` names; unset, the model
//! where one is configured and called, in mode `vlm` (or its answer given
//! with `--tier-results`), else Whisper where its model is set, else neither,
//! which `convert` refuses saying what to set. Whisper is never chosen in
//! place of a configured model without being asked: the model hears more
//! (speakers, the screen), and a deployment that configured it meant it.
//!
//! The engine is opened once per invocation, on the first recording, and
//! shared by every recording of the run, which it hears one at a time.

use crate::cli::{ConvertArgs, TranscribeEngine, TranscriptFrom};
use crate::commands::common::{kind_of, TierConfig};
use fluree_doc_read::Kind;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// How Whisper hears this run's recordings, as the command line, the
/// environment and the config set it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WhisperSettings {
    pub model: PathBuf,
    pub vad: Option<PathBuf>,
    pub language: Option<String>,
    pub threads: Option<usize>,
    pub beam_size: Option<usize>,
    pub max_minutes: u64,
}

/// The default of `whisper.max_minutes`: four hours
/// (`fluree_doc_speech::DEFAULT_MAX_DURATION_MS`).
pub(crate) const DEFAULT_MAX_MINUTES: u64 = 240;

/// What a build without the `whisper` feature says when asked for Whisper.
const NOT_BUILT: &str = "this build has no Whisper engine (it was built without the `whisper` \
     feature: `cargo build --release -p fluree-doc-cli --features whisper`); use --transcribe model";

const NO_MODEL: &str = "Whisper needs its model: --whisper-model FILE (or FDOC_WHISPER_MODEL, or \
     whisper.model in the config); `python3 -I tools/whisper-assets/fetch.py DIR --models small-q8_0` \
     fetches one";

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.trim().is_empty())
}

fn parse_engine(s: &str, from: &str) -> Result<TranscribeEngine, String> {
    match s.trim() {
        "model" => Ok(TranscribeEngine::Model),
        "whisper" => Ok(TranscribeEngine::Whisper),
        other => Err(format!(
            "{from}: {other:?} is not what hears a recording (model, whisper)"
        )),
    }
}

/// Whether Whisper hears this run's recordings, and how: `None` where the
/// model reads them, as before this engine existed.
pub(crate) fn chosen(
    cfg: &TierConfig,
    args: &ConvertArgs,
) -> Result<Option<WhisperSettings>, String> {
    chosen_with(cfg, args, var)
}

fn chosen_with(
    cfg: &TierConfig,
    args: &ConvertArgs,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<WhisperSettings>, String> {
    let asked = match (args.transcribe, env("FDOC_TRANSCRIBE")) {
        (Some(e), _) => Some(e),
        (None, Some(v)) => Some(parse_engine(&v, "FDOC_TRANSCRIBE")?),
        (None, None) => match &cfg.config.transcribe {
            Some(v) => Some(parse_engine(v, "transcribe")?),
            None => None,
        },
    };
    let model = model_file(cfg, args, &env);
    match asked {
        Some(TranscribeEngine::Model) => return Ok(None),
        Some(TranscribeEngine::Whisper) => {}
        None => {
            // As `read_by::answer` finds one.
            let model_reads = cfg.tier_results.is_some() || cfg.escalate;
            if model_reads || model.is_none() {
                return Ok(None);
            }
        }
    }
    if !cfg!(feature = "whisper") {
        return Err(NOT_BUILT.into());
    }
    settings(cfg, args, model.ok_or(NO_MODEL)?, env).map(Some)
}

/// How Whisper tells the language of a recording's speech, for choosing its
/// subtitles, whatever reads the speech: `None` where this build has no
/// Whisper, or no model of it is named.
pub(crate) fn teller(cfg: &TierConfig, args: &ConvertArgs) -> Option<WhisperSettings> {
    let model = model_file(cfg, args, &var).filter(|_| cfg!(feature = "whisper"))?;
    settings(cfg, args, model, var).ok()
}

/// What a batch over `files` sets aside for Whisper: what it may take where
/// it hears this run's recordings, or may tell their language ([`teller`]), and
/// there is one, or an e-mail whose attached files, not looked into, are
/// converted too.
pub(crate) fn set_aside(cfg: &TierConfig, args: &ConvertArgs, files: &[PathBuf]) -> u64 {
    let said = args.whisper_language.as_deref().map(str::trim);
    let told =
        args.transcript == TranscriptFrom::Model || said.is_some_and(|l| !matches!(l, "" | "auto"));
    let tells = || teller(cfg, args).filter(|w| w.vad.is_some() && !told);
    let Some(w) = chosen(cfg, args).ok().flatten().or_else(tells) else {
        return 0;
    };
    let opens = |f: &PathBuf| match kind_of(f) {
        Some(Kind::Media) => true,
        Some(Kind::Email) => args.parse_attachments,
        _ => false,
    };
    match files.iter().any(opens) {
        true => built::most_memory(&w),
        false => 0,
    }
}

/// The Whisper model named: the flag's, the variable's, the config's.
fn model_file(
    cfg: &TierConfig,
    args: &ConvertArgs,
    env: &impl Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    args.whisper_model
        .clone()
        .or_else(|| env("FDOC_WHISPER_MODEL").map(PathBuf::from))
        .or_else(|| cfg.config.whisper.model.clone())
}

fn settings(
    cfg: &TierConfig,
    args: &ConvertArgs,
    model: PathBuf,
    env: impl Fn(&str) -> Option<String>,
) -> Result<WhisperSettings, String> {
    let w = &cfg.config.whisper;
    // What the command line says of the speech is over what is set for
    // every recording.
    let spoken = args.audio_language.as_deref();
    let language = args
        .whisper_language
        .clone()
        .or_else(|| spoken.and_then(fluree_doc_media::subtitles::engine_code))
        .or_else(|| env("FDOC_WHISPER_LANGUAGE"))
        .or_else(|| w.language.clone());
    // Checked now, so a bad code is said before any recording is decoded.
    fluree_doc_speech::Options::default()
        .with_language(language.as_deref())
        .map_err(|e| e.to_string())?;
    if let Some(l) = language.as_deref().filter(|l| !matches!(*l, "" | "auto")) {
        built::knows(l)?;
    }
    if matches!(w.threads, Some(0) | Some(65..)) {
        return Err("whisper.threads: from 1 to 64".into());
    }
    // whisper.cpp fails with more (`fluree_doc_speech::whisper::MAX_BEAM_SIZE`).
    if matches!(w.beam_size, Some(0) | Some(9..)) {
        return Err("whisper.beam_size: from 1 (greedy) to 8".into());
    }
    let max_minutes = w.max_minutes.unwrap_or(DEFAULT_MAX_MINUTES);
    if max_minutes == 0 {
        return Err("whisper.max_minutes: 0 minutes hear nothing".into());
    }
    Ok(WhisperSettings {
        model,
        vad: env("FDOC_WHISPER_VAD")
            .map(PathBuf::from)
            .or_else(|| w.vad.clone()),
        language,
        threads: w.threads,
        beam_size: w.beam_size,
        max_minutes,
    })
}

/// Whether this run reads other files while it hears one ([`read_at_once`]):
/// asked when the engine is opened, once for the run.
static BESIDE: AtomicBool = AtomicBool::new(false);

/// Says that `workers` read `files` at once: Whisper leaves cores to those
/// that read anything but a recording. Those that hold one wait for their
/// turn to be heard.
pub(crate) fn read_at_once(workers: usize, files: &[PathBuf]) {
    let others = |f: &PathBuf| kind_of(f) != Some(Kind::Media);
    BESIDE.store(workers > 1 && files.iter().any(others), Ordering::Relaxed);
}

/// The threads Whisper hears with: those `asked` for, else `alone`, or two at
/// most `beside` other work, which slows a third thread more than it helps
/// (`docs/design/speech-engines.md`).
#[cfg_attr(not(feature = "whisper"), allow(dead_code))]
fn threads(asked: Option<usize>, alone: usize, beside: bool) -> usize {
    asked.unwrap_or(match beside {
        true => alone.min(2),
        false => alone,
    })
}

/// What this build has of Whisper.
#[cfg(feature = "whisper")]
mod built {
    use super::WhisperSettings;
    use fluree_doc_speech::whisper::{self, WhisperEngine, WhisperOptions};
    use fluree_doc_speech::{SpeechEngine, DEFAULT_WINDOW_MS, SAMPLE_RATE};

    pub(super) use fluree_doc_speech::whisper::knows;

    /// The engine of this run, opened on the first recording heard: a failure
    /// to open is every recording's error.
    pub(super) fn engine(
        settings: &WhisperSettings,
        verbose: bool,
    ) -> Result<&'static dyn SpeechEngine, String> {
        static ENGINE: std::sync::OnceLock<Result<WhisperEngine, String>> =
            std::sync::OnceLock::new();
        let opened = ENGINE.get_or_init(|| {
            let defaults = WhisperOptions::default();
            let options = WhisperOptions {
                threads: super::threads(
                    settings.threads,
                    defaults.threads,
                    super::BESIDE.load(super::Ordering::Relaxed),
                ),
                vad: settings.vad.clone(),
                beam_size: settings.beam_size.unwrap_or(defaults.beam_size),
            };
            if verbose {
                say!("Whisper: {} thread(s)", options.threads);
            }
            WhisperEngine::open(&settings.model, &options)
        });
        match opened {
            Ok(engine) => Ok(engine),
            Err(e) => Err(format!("Whisper: {e}")),
        }
    }

    /// The most memory Whisper may take as `settings` say, its engine shared
    /// by every recording of the run and hearing one at a time
    /// (`fluree_doc_speech::whisper::most_memory`).
    pub(super) fn most_memory(settings: &WhisperSettings) -> u64 {
        let samples = DEFAULT_WINDOW_MS / 1000 * u64::from(SAMPLE_RATE);
        whisper::most_memory(&settings.model, samples as usize)
    }
}

/// Nothing of it: [`chosen`] says so before any of this is asked.
#[cfg(not(feature = "whisper"))]
mod built {
    use super::{WhisperSettings, NOT_BUILT};
    use fluree_doc_speech::SpeechEngine;

    pub(super) fn knows(_language: &str) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn engine(
        _settings: &WhisperSettings,
        _verbose: bool,
    ) -> Result<&'static dyn SpeechEngine, String> {
        Err(NOT_BUILT.into())
    }

    pub(super) fn most_memory(_settings: &WhisperSettings) -> u64 {
        0
    }
}

/// What a kind of note on a local hearing means, `count` times; `None` of
/// any other.
fn warning(kind: &str, count: usize) -> Option<String> {
    use fluree_doc_media::hear as h;
    let what = match kind {
        h::NON_SPEECH => format!("{count} stretches heard as no speech, dropped"),
        h::DOUBTFUL_SPEECH => format!(
            "{count} stretches repeat themselves or go faster than speech does: Whisper may have \
             made their words up, which are kept; listen to them"
        ),
        h::PAST_LIMIT => "its sound runs past whisper.max_minutes: heard to there".to_string(),
        h::SOUND_DAMAGED => format!("{count} errors decoding its sound, read past"),
        h::CUT_SHORT => "the file ends before its sound does: heard to there".to_string(),
        h::SOUND_SHORTER => "its sound ends before the duration it states: the file may be cut \
                             short, and is heard to there"
            .to_string(),
        _ => return None,
    };
    Some(format!("{kind}: {what}"))
}

/// Whether [`hear`] says what it notes of this `kind`.
pub(super) fn said(kind: &str) -> bool {
    warning(kind, 1).is_some()
}

/// The notes of a hearing to say, of a file that ends early once only: not
/// its end where it is said already (`cut_short`), nor, of one that ends
/// early, the damage ffmpeg finds there.
fn to_say(warnings: &[fluree_doc_model::ParseWarning], cut_short: bool) -> Vec<String> {
    use fluree_doc_media::hear as h;
    let ends = |k: &str| k == h::CUT_SHORT || k == h::SOUND_SHORTER;
    let early = cut_short || warnings.iter().any(|w| ends(&w.kind));
    (warnings.iter())
        .filter(|w| !(cut_short && ends(&w.kind)) && !(early && w.kind == h::SOUND_DAMAGED))
        .filter_map(|w| warning(&w.kind, w.count))
        .collect()
}

/// Hear the recording `data` named `stem` with Whisper, as `settings`
/// say; what it noted said on stderr unless `quiet`. `cut_short`: that its file
/// ends early is said already.
pub(crate) fn hear(
    data: &[u8],
    stem: &str,
    hearing: &fluree_doc_media::hear::Hearing<'_>,
    settings: &WhisperSettings,
    cut_short: bool,
    verbose: bool,
    quiet: bool,
) -> Result<fluree_doc_media::Reading, String> {
    let engine = built::engine(settings, verbose)?;
    let options = fluree_doc_speech::Options::default()
        .with_language(settings.language.as_deref())
        .map_err(|e| e.to_string())?
        .with_max_duration_ms(settings.max_minutes.saturating_mul(60_000));
    let started = std::time::Instant::now();
    let reading =
        fluree_doc_media::hear::hear(data, hearing, &options, engine).map_err(|e| e.to_string())?;
    let heard_in = reading.notes.transcriptions[0].language.as_deref();
    if !quiet {
        for w in to_say(&reading.notes.warnings, cut_short) {
            say!("note: {stem}: {w}");
        }
        if reading.elements.is_empty() {
            say!("note: {stem}: Whisper heard no speech");
        } else if let Some(l) = told_language(heard_in, settings, engine) {
            say!(
                "note: {stem}: heard in {l} to its end, the language Whisper tells from its \
                 opening; --whisper-language CODE says another"
            );
        }
    }
    if verbose {
        let r = &reading.notes.transcriptions[0];
        say!(
            "{stem}: heard {} with {} ({}), language {}, in {:.1} s",
            fluree_doc_speech::clock(r.sent.duration_ms.unwrap_or(0)),
            engine.name(),
            engine.model().unwrap_or("?"),
            r.language.as_deref().unwrap_or("?"),
            started.elapsed().as_secs_f64()
        );
    }
    Ok(reading)
}

/// The language a recording was `heard` in, where `engine` told it itself: a guess from the opening kept for the whole recording. A wrong one
/// gives fluent sentences nobody said, and no error. A model of English alone
/// guesses none.
fn told_language<'r>(
    heard: Option<&'r str>,
    settings: &WhisperSettings,
    engine: &dyn fluree_doc_speech::SpeechEngine,
) -> Option<&'r str> {
    let given = |l: &str| !matches!(l.trim(), "" | "auto");
    if settings.language.as_deref().is_some_and(given) || engine.knows("fr").is_err() {
        return None;
    }
    heard
}

/// The language Whisper tells the speech of `data` to be in, from its first
/// thirty seconds (`fluree_doc_media::hear::language`).
pub(crate) fn language(
    data: &[u8],
    hearing: &fluree_doc_media::hear::Hearing<'_>,
    settings: &WhisperSettings,
    verbose: bool,
) -> Result<Option<String>, String> {
    fluree_doc_media::hear::language(data, hearing, built::engine(settings, verbose)?)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn args(extra: &[&str]) -> ConvertArgs {
        let mut argv = vec!["fdoc", "convert", "talk.mp3"];
        argv.extend_from_slice(extra);
        match crate::cli::Cli::parse_from(argv).command {
            crate::cli::Commands::Convert(a) => a,
            _ => unreachable!(),
        }
    }

    fn cfg(toml: &str) -> TierConfig {
        TierConfig {
            config: toml::from_str(toml).unwrap(),
            ..TierConfig::default()
        }
    }

    #[test]
    fn a_file_that_ends_early_is_said_to_once() {
        use fluree_doc_media::hear as h;
        let noted = |kinds: &[&str]| -> Vec<_> {
            let of = |k: &&str| fluree_doc_model::ParseWarning::new(0, *k, 1);
            kinds.iter().map(of).collect()
        };
        for end in [h::CUT_SHORT, h::SOUND_SHORTER] {
            let w = noted(&[end, h::SOUND_DAMAGED, h::NON_SPEECH]);
            // By its container, or by what was decoded.
            let said = to_say(&w, true);
            assert!(said.len() == 1 && said[0].contains("no speech"), "{said:?}");
            let said = to_say(&w, false);
            assert!(
                said.len() == 2 && said[0].contains("heard to there"),
                "{said:?}"
            );
        }
        assert_eq!(to_say(&noted(&[h::SOUND_DAMAGED]), false).len(), 1);
    }

    /// Of a model that hears English alone, or of any language.
    struct Model {
        english: bool,
    }

    impl fluree_doc_speech::SpeechEngine for Model {
        fn name(&self) -> &str {
            "whisper"
        }
        fn knows(&self, language: &str) -> Result<(), String> {
            match self.english && language != "en" {
                true => Err("English only".into()),
                false => Ok(()),
            }
        }
        fn hear(&self, _: &[f32], _: Option<&str>) -> Result<fluree_doc_speech::Heard, String> {
            unreachable!("heard already")
        }
    }

    #[test]
    fn the_language_whisper_tells_is_said_and_one_it_is_given_is_not() {
        let told = |language: Option<&str>, english| {
            let settings = WhisperSettings {
                model: "/m/a.bin".into(),
                vad: None,
                language: language.map(String::from),
                threads: None,
                beam_size: None,
                max_minutes: 1,
            };
            told_language(Some("en"), &settings, &Model { english }).map(String::from)
        };
        for unsaid in [None, Some("auto"), Some("")] {
            assert_eq!(told(unsaid, false).as_deref(), Some("en"), "{unsaid:?}");
        }
        assert_eq!(told(Some("en"), false), None);
        assert_eq!(told(None, true), None);
    }

    const PROVIDER: &str =
        "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\napi_key_file = \"/dev/null\"\n";

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn whisper_leaves_cores_to_the_documents_read_beside_it() {
        assert_eq!(threads(None, 4, false), 4);
        assert_eq!(threads(None, 4, true), 2);
        assert_eq!(threads(None, 1, true), 1);
        // What is asked for is what is used.
        assert_eq!(threads(Some(8), 4, true), 8);
    }

    #[test]
    fn unset_the_model_reads_where_one_is_configured() {
        let c = cfg(&format!(
            "{PROVIDER}[whisper]\nmodel = \"/m/ggml-base.bin\"\n"
        ));
        // In mode vlm, which calls it.
        let c = TierConfig {
            escalate: true,
            ..c
        };
        assert_eq!(chosen_with(&c, &args(&[]), none), Ok(None));
    }

    #[test]
    fn unset_whisper_hears_where_no_model_is_configured_and_its_model_is_set() {
        let c = cfg("[whisper]\nmodel = \"/m/ggml-base.bin\"\nlanguage = \"fr\"\n");
        let got = chosen_with(&c, &args(&[]), none);
        if cfg!(feature = "whisper") {
            let s = got.unwrap().unwrap();
            assert_eq!(s.model, PathBuf::from("/m/ggml-base.bin"));
            assert_eq!(s.language.as_deref(), Some("fr"));
            assert_eq!(s.max_minutes, DEFAULT_MAX_MINUTES);
        } else {
            assert!(got.unwrap_err().contains("without the `whisper` feature"));
        }
        // With a model configured but not called, outside mode vlm or with
        // --no-escalate, Whisper too: nothing is sent.
        let c = cfg(&format!(
            "{PROVIDER}[whisper]\nmodel = \"/m/ggml-base.bin\"\n"
        ));
        for extra in [&["--no-escalate"][..], &["--mode", "ocr"], &[]] {
            let got = chosen_with(&c, &args(extra), none);
            match cfg!(feature = "whisper") {
                true => assert!(got.unwrap().is_some(), "{extra:?}"),
                false => assert!(got.is_err(), "{extra:?}"),
            }
        }
        // Neither: the model path, which says what to set.
        assert_eq!(chosen_with(&cfg(""), &args(&[]), none), Ok(None));
    }

    #[test]
    fn asked_for_whisper_needs_its_model_and_the_feature() {
        let e = chosen_with(&cfg(PROVIDER), &args(&["--transcribe", "whisper"]), none).unwrap_err();
        if cfg!(feature = "whisper") {
            assert!(
                e.contains("--whisper-model") && e.contains("fetch.py"),
                "{e}"
            );
        } else {
            assert!(e.contains("without the `whisper` feature"), "{e}");
        }
    }

    #[test]
    fn the_flag_is_over_the_variable_over_the_config() {
        let c = cfg("transcribe = \"whisper\"\n[whisper]\nmodel = \"/m/a.bin\"\n");
        assert_eq!(
            chosen_with(&c, &args(&["--transcribe", "model"]), none),
            Ok(None)
        );
        let env = |v: &str| (v == "FDOC_TRANSCRIBE").then(|| "model".to_string());
        assert_eq!(chosen_with(&c, &args(&[]), env), Ok(None));
        let bad = |v: &str| (v == "FDOC_TRANSCRIBE").then(|| "gemini".to_string());
        let e = chosen_with(&c, &args(&[]), bad).unwrap_err();
        assert!(
            e.contains("FDOC_TRANSCRIBE") && e.contains("model, whisper"),
            "{e}"
        );
    }

    #[cfg(feature = "whisper")]
    #[test]
    fn the_speech_s_language_is_the_one_whisper_hears_in() {
        let c = cfg("[whisper]\nmodel = \"/m/a.bin\"\nlanguage = \"de\"\n");
        let heard_in = |extra: &[&str]| chosen_with(&c, &args(extra), none).unwrap().unwrap();
        assert_eq!(heard_in(&[]).language.as_deref(), Some("de"));
        let l = heard_in(&["--audio-language", "fra"]).language;
        assert_eq!(l.as_deref(), Some("fr"));
        let both = ["--audio-language", "fra", "--whisper-language", "auto"];
        assert_eq!(heard_in(&both).language.as_deref(), Some("auto"));
    }

    #[cfg(feature = "whisper")]
    #[test]
    fn a_bad_language_or_limit_is_refused_before_any_recording() {
        let c = cfg("[whisper]\nmodel = \"/m/a.bin\"\n");
        let e = chosen_with(&c, &args(&["--whisper-language", "French"]), none).unwrap_err();
        assert!(e.contains("ISO 639-1"), "{e}");
        // A code of the right form that Whisper does not know.
        let e = chosen_with(&c, &args(&["--whisper-language", "zz"]), none).unwrap_err();
        assert!(e.contains("not a language Whisper knows"), "{e}");
        let threads = |n: usize| {
            let toml = format!("[whisper]\nmodel = \"/m/a.bin\"\nthreads = {n}\n");
            chosen_with(&cfg(&toml), &args(&[]), none)
        };
        let most = fluree_doc_speech::whisper::MAX_THREADS;
        assert!(threads(1).is_ok() && threads(most).is_ok());
        assert!(threads(0).is_err() && threads(most + 1).is_err());
        let c = cfg("[whisper]\nmodel = \"/m/a.bin\"\nmax_minutes = 0\n");
        assert!(chosen_with(&c, &args(&[]), none)
            .unwrap_err()
            .contains("max_minutes"));
        let beams = |n: usize| {
            let toml = format!("[whisper]\nmodel = \"/m/a.bin\"\nbeam_size = {n}\n");
            chosen_with(&cfg(&toml), &args(&[]), none)
        };
        let most = fluree_doc_speech::whisper::MAX_BEAM_SIZE;
        assert!(beams(most).is_ok());
        assert!(beams(most + 1).unwrap_err().contains("beam_size"));
    }
}
