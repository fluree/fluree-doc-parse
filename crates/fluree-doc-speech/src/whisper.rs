//! The built-in speech engine: OpenAI's Whisper, run by whisper.cpp through
//! `whisper-rs`.
//!
//! whisper.cpp (MIT) is compiled into the build with this feature, as C and
//! C++ (its build needs CMake, a C++ compiler and libclang); its model is
//! not. A model is a ggml file, loaded at run time from the path a caller
//! gives ([`WhisperEngine::open`]), after its SHA-256 is checked against
//! the files this build pins ([`PINNED`]): the files whisper.cpp's author
//! publishes, converted from OpenAI's weights (MIT). A model is parsed by
//! native code and decides what text comes out, so neither an unknown file
//! nor one changed since it was published is loaded; a caller that ships
//! models of its own and vouches for them gives their hashes
//! ([`WhisperEngine::open_pinned`]). `tools/whisper-assets/fetch.py`
//! fetches the pinned files.
//!
//! What is checked is what is loaded: the file is hashed through a handle
//! kept open, and on Linux loaded through that handle (`/proc/self/fd`),
//! so a file put in its place after the check is not the one read.
//! Elsewhere it is loaded again by its path, whose directory must then be
//! no more writable than the binary is.
//!
//! Whisper does not tell speakers apart: what it hears is one voice's
//! words after another's, with no label. With a voice activity detector
//! (Silero VAD, also a pinned ggml file, [`WhisperOptions::vad`]),
//! whisper.cpp hears only the stretches holding speech, which is faster on
//! a recording with long silences and keeps Whisper from writing words
//! into them.

use crate::{Heard, Segment, SpeechEngine, SILENT_PEAK};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperVadContext,
    WhisperVadContextParams, WhisperVadParams,
};

/// The engine's name, recorded with each reading.
pub const ENGINE: &str = "whisper";

/// The model files this build loads, by the name they are published
/// under, and their SHA-256: `ggerganov/whisper.cpp` on Hugging Face at
/// revision `5359861c`, and Silero VAD v6.2.0 from `ggml-org/whisper-vad`
/// at `9ffd54a1` ([`VAD_MODELS`]). `tools/whisper-assets/fetch.py` holds
/// the same table.
pub const PINNED: &[(&str, &str)] = &[
    (
        "ggml-tiny.bin",
        "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
    ),
    (
        "ggml-tiny.en.bin",
        "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f",
    ),
    (
        "ggml-base.bin",
        "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    ),
    (
        "ggml-base.en.bin",
        "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
    ),
    (
        "ggml-small.bin",
        "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    ),
    (
        "ggml-small.en.bin",
        "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d",
    ),
    (
        "ggml-small-q5_1.bin",
        "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    ),
    (
        "ggml-small-q8_0.bin",
        "49c8fb02b65e6049d5fa6c04f81f53b867b5ec9540406812c643f177317f779f",
    ),
    (
        "ggml-medium.bin",
        "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
    ),
    (
        "ggml-medium.en.bin",
        "cc37e93478338ec7700281a7ac30a10128929eb8f427dda2e865faa8f6da4356",
    ),
    (
        "ggml-large-v3-turbo.bin",
        "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    ),
    (
        "ggml-silero-v6.2.0.bin",
        "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
    ),
];

/// The pinned files that are voice activity detectors, not Whisper models.
pub const VAD_MODELS: &[&str] = &["ggml-silero-v6.2.0.bin"];

/// What hearing holds beside the model file and the window's samples
/// ([`most_memory`]): whisper.cpp's state (its key-value caches and compute
/// buffers) with five beams, its voice activity detector, and the process
/// around them. From the peak resident memory of `fdoc` hearing eleven and
/// fifteen minutes (`docs/design/speech-engines.md`), less the two others;
/// rounded up. Greedy decoding takes less. A quantized model's state is its
/// model's. A model not listed is counted at the most of them.
const STATE_MEMORY: &[(&str, u64)] = &[
    ("ggml-tiny", 240 << 20),
    ("ggml-base", 300 << 20),
    ("ggml-small", 500 << 20),
    ("ggml-medium", 880 << 20),
    ("ggml-large-v3-turbo", 570 << 20),
];

/// [`STATE_MEMORY`] of the model file `name`, of any language and
/// quantization.
fn state_memory(name: &str) -> u64 {
    let stem = name.trim_end_matches(".bin").trim_end_matches(".en");
    let stem = stem.split_once("-q").map_or(stem, |(model, _)| model);
    let listed = STATE_MEMORY.iter().find(|(n, _)| *n == stem);
    let most = STATE_MEMORY.iter().map(|(_, m)| *m).max();
    listed.map(|(_, m)| *m).or(most).unwrap_or(0)
}

/// The most memory, in bytes, hearing `samples` samples at once
/// ([`crate::DEFAULT_WINDOW_MS`] by default) with the model at `model` may
/// take, without opening it: its file, what is held beside it, and the
/// samples with their spectrogram.
pub fn most_memory(model: &Path, samples: usize) -> u64 {
    let name = model.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let bytes = std::fs::metadata(model).map_or(0, |m| m.len());
    memory_of(name, bytes, samples)
}

/// [`most_memory`] of the model file `name`, of `bytes`.
fn memory_of(name: &str, bytes: u64, samples: usize) -> u64 {
    // The samples, and the spectrogram: 100 frames a second, of 80 bands,
    // or 128 with the third large model and one not known.
    let known = ["tiny", "base", "small", "medium"];
    let bands = match known.iter().any(|m| name.starts_with(&format!("ggml-{m}"))) {
        true => 80,
        false => 128,
    };
    let window = samples as u64 * 4 + samples as u64 / 160 * bands * 4;
    bytes
        .saturating_add(state_memory(name))
        .saturating_add(window)
}

/// How the engine runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhisperOptions {
    /// Threads whisper.cpp hears with. By default the cores, at most
    /// eight.
    pub threads: usize,
    /// A voice activity detector to hear only what holds speech: a pinned
    /// Silero VAD file ([`VAD_MODELS`]). None: the whole sound is heard.
    pub vad: Option<PathBuf>,
    /// The beams searched for each stretch's words: 1 is greedy decoding,
    /// whisper.cpp's command line uses 5. Default [`DEFAULT_BEAM_SIZE`], at
    /// most [`MAX_BEAM_SIZE`].
    pub beam_size: usize,
}

/// The beams searched by default.
pub const DEFAULT_BEAM_SIZE: usize = 5;

/// The most beams whisper.cpp searches (its `WHISPER_MAX_DECODERS`): asked
/// for more, it hears nothing and fails.
pub const MAX_BEAM_SIZE: usize = 8;

/// The most threads hearing uses, whatever it is asked for: past the cores,
/// more only wait for one another.
pub const MAX_THREADS: usize = 64;

/// The threads `asked` for, held to what hearing takes.
fn held(asked: usize) -> usize {
    asked.clamp(1, MAX_THREADS)
}

/// The threads hearing uses on a machine of `cores`, where none are asked
/// for: whisper.cpp's spin while they wait for one another, so that as many
/// as there are cores nearly stop where other work takes some. Half the
/// cores, four at most: a fifth to a third slower than eight on an idle
/// machine of twelve, where eight take minutes on a busy one
/// (`docs/design/speech-engines.md`).
fn threads_of(cores: usize) -> usize {
    (cores / 2).clamp(1, 4)
}

impl Default for WhisperOptions {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        WhisperOptions {
            threads: threads_of(cores),
            vad: None,
            beam_size: DEFAULT_BEAM_SIZE,
        }
    }
}

/// A checked file, held open.
#[derive(Debug)]
struct Checked {
    path: PathBuf,
    file: File,
    name: &'static str,
    bytes: u64,
}

impl Checked {
    /// The path to load the file by: on Linux the open handle itself.
    fn load_path(&self) -> PathBuf {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!("/proc/self/fd/{}", self.file.as_raw_fd()))
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.path.clone()
        }
    }
}

/// What a file is to be, and how it is had.
struct Asset {
    name: &'static str,
    fetched_by: &'static str,
}

const MODEL: Asset = Asset {
    name: "model this build loads",
    fetched_by: "DIR --models NAME (tiny, base, small, medium, large-v3-turbo)",
};

const DETECTOR: Asset = Asset {
    name: "voice activity detector this build loads",
    fetched_by: "DIR --vad",
};

/// Open `path` and check it hashes to one of `pins`, whose name it then
/// goes by whatever it is called on disk.
fn check(path: &Path, pins: &[(&'static str, &str)], what: Asset) -> Result<Checked, String> {
    let path = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut file = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bytes = file
        .metadata()
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let name = pins
        .iter()
        .find(|(_, want)| want.eq_ignore_ascii_case(&got))
        .map(|(n, _)| *n)
        .ok_or_else(|| {
            format!(
                "{} is not a {} (sha256 {got}): fetch one with tools/whisper-assets/fetch.py {}",
                path.display(),
                what.name,
                what.fetched_by
            )
        })?;
    Ok(Checked {
        path,
        file,
        name,
        bytes,
    })
}

/// Whisper, a model loaded once and shared.
///
/// A recording is heard at a time: a caller hearing several at once waits
/// its turn, since whisper.cpp uses every thread it is given, and each
/// hearing at once would hold a state of its own (some hundreds of MB).
pub struct WhisperEngine {
    ctx: WhisperContext,
    model: Checked,
    vad: Option<Checked>,
    /// The detector, loaded once; behind the turn's lock, as it is used
    /// mutably.
    detector: Option<Mutex<WhisperVadContext>>,
    beam_size: usize,
    threads: usize,
    turn: Mutex<()>,
}

impl std::fmt::Debug for WhisperEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WhisperEngine")
            .field("model", &self.model.name)
            .field("vad", &self.vad.as_ref().map(|v| v.name))
            .field("threads", &self.threads)
            .finish()
    }
}

impl WhisperEngine {
    /// Check the model at `model` (and the detector `options.vad` names)
    /// against [`PINNED`], and load it. Slow (a model of 75 MB to 1.6 GB is
    /// hashed and read), so open once and share.
    pub fn open(model: &Path, options: &WhisperOptions) -> Result<WhisperEngine, String> {
        Self::open_pinned(model, PINNED, options)
    }

    /// As [`WhisperEngine::open`], checked against `pins`, `(name, SHA-256
    /// hex)`: for a caller that ships models of its own and vouches for
    /// them. A pin named in [`VAD_MODELS`] is taken only as a detector.
    pub fn open_pinned(
        model: &Path,
        pins: &[(&'static str, &str)],
        options: &WhisperOptions,
    ) -> Result<WhisperEngine, String> {
        let models: Vec<_> = pins
            .iter()
            .copied()
            .filter(|(n, _)| !VAD_MODELS.contains(n))
            .collect();
        let detectors: Vec<_> = pins
            .iter()
            .copied()
            .filter(|(n, _)| VAD_MODELS.contains(n))
            .collect();
        let checked = check(model, &models, MODEL)?;
        let vad = match &options.vad {
            Some(p) => Some(check(p, &detectors, DETECTOR)?),
            None => None,
        };
        install_quiet_logging();
        let params = WhisperContextParameters {
            use_gpu: false,
            ..WhisperContextParameters::default()
        };
        let ctx = WhisperContext::new_with_params(checked.load_path(), params).map_err(|e| {
            format!(
                "{}: whisper.cpp could not load it: {e}",
                checked.path.display()
            )
        })?;
        let detector = match &vad {
            Some(v) => {
                let mut p = WhisperVadContextParams::new();
                // It hears a thirtieth of a second at a time: threads wait for
                // one another more than they work (`docs/design/speech-engines.md`).
                p.set_n_threads(1);
                p.set_use_gpu(false);
                let ctx = WhisperVadContext::new(&v.load_path().display().to_string(), p).map_err(
                    |e| format!("{}: whisper.cpp could not load it: {e}", v.path.display()),
                )?;
                Some(Mutex::new(ctx))
            }
            None => None,
        };
        Ok(WhisperEngine {
            ctx,
            model: checked,
            vad,
            detector,
            beam_size: options.beam_size,
            threads: held(options.threads),
            turn: Mutex::new(()),
        })
    }

    /// The turn to run whisper.cpp, held while it runs.
    fn turn(&self) -> std::sync::MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The detector heard with, if any, by its pinned name.
    pub fn vad(&self) -> Option<&str> {
        self.vad.as_ref().map(|v| v.name)
    }

    /// Whether the model hears other languages than English: the `.en`
    /// models do not.
    fn multilingual(&self) -> bool {
        self.ctx.is_multilingual()
    }
}

/// Whether Whisper hears `language`, an ISO 639-1 code: asked with no model
/// opened. One of its `.en` models hears English alone.
pub fn knows(language: &str) -> Result<(), String> {
    // whisper.cpp says so itself, else.
    install_quiet_logging();
    match whisper_rs::get_lang_id(language) {
        Some(_) => Ok(()),
        None => Err(format!("{language:?} is not a language Whisper knows")),
    }
}

/// whisper.cpp and ggml write their progress to stderr unless a logger is
/// set: one that drops it, since nothing it says is the caller's to read.
fn install_quiet_logging() {
    whisper_rs::install_logging_hooks();
}

impl SpeechEngine for WhisperEngine {
    fn name(&self) -> &str {
        ENGINE
    }

    fn model(&self) -> Option<&str> {
        Some(self.model.name)
    }

    fn knows(&self, language: &str) -> Result<(), String> {
        knows(language)?;
        if language != "en" && !self.multilingual() {
            return Err(format!(
                "{} hears English only, not {language:?}: use a model without `.en`",
                self.model.name
            ));
        }
        Ok(())
    }

    fn hear(&self, samples: &[f32], language: Option<&str>) -> Result<Heard, String> {
        if let Some(l) = language {
            self.knows(l)?;
        }
        let lang = match language {
            Some(l) => l,
            None if self.multilingual() => "auto",
            None => "en",
        };
        let nothing = || Heard {
            segments: Vec::new(),
            language: language.map(String::from),
            non_speech: 0,
        };
        if samples.iter().all(|s| s.abs() <= SILENT_PEAK) {
            return Ok(nothing());
        }
        let _turn = self.turn();
        // With a detector, only what holds speech is heard, its stretches
        // put end to end; their times are mapped back after.
        let (heard, map) = match &self.detector {
            None => (std::borrow::Cow::Borrowed(samples), None),
            Some(d) => {
                let regions = speech_regions(d, samples)?;
                if regions.is_empty() {
                    return Ok(nothing());
                }
                let (joined, map) = join(samples, &regions);
                (std::borrow::Cow::Owned(joined), Some(map))
            }
        };
        let heard = if heard.len() < (crate::MIN_ENGINE_MS * 16) as usize {
            let mut padded = heard.into_owned();
            padded.resize((crate::MIN_ENGINE_MS * 16) as usize, 0.0);
            std::borrow::Cow::Owned(padded)
        } else {
            heard
        };
        let mut state = self
            .ctx
            .create_state()
            .map_err(|e| format!("whisper.cpp could not make a state: {e}"))?;
        let mut params = if self.beam_size <= 1 {
            FullParams::new(SamplingStrategy::Greedy { best_of: 5 })
        } else {
            FullParams::new(SamplingStrategy::BeamSearch {
                beam_size: self.beam_size.min(MAX_BEAM_SIZE) as i32,
                patience: -1.0,
            })
        };
        params.set_n_threads(self.threads as i32);
        params.set_language(Some(lang));
        params.set_translate(false);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_suppress_nst(true);
        // Each 30-second stretch is heard without the text of the one
        // before as its prompt: with it, Whisper repeats a sentence into
        // the silence after it (measured: the tiny model wrote a sentence
        // seven times into 45 s of silence after it).
        params.set_n_max_text_ctx(0);
        state
            .full(params, &heard)
            .map_err(|e| format!("whisper.cpp failed: {e}"))?;
        let mut segments = Vec::new();
        let mut non_speech = 0;
        for seg in state.as_iter() {
            if no_speech(&seg) {
                non_speech += 1;
                continue;
            }
            let text = seg
                .to_str_lossy()
                .map_err(|e| format!("whisper.cpp gave no text: {e}"))?
                .into_owned();
            // Centiseconds; never negative, never reversed, as given.
            let t0 = seg.start_timestamp().max(0) as u64 * 10;
            let t1 = (seg.end_timestamp().max(0) as u64 * 10).max(t0);
            let (t0, t1) = match &map {
                None => (t0, t1),
                Some(m) => (m.start(t0), m.end(t1)),
            };
            segments.push(Segment {
                start_ms: t0,
                end_ms: t1.max(t0),
                text,
            });
        }
        let detected = whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(String::from);
        Ok(Heard {
            segments,
            language: language.map(String::from).or(detected),
            non_speech,
        })
    }

    /// With the detector, what it finds; else what is not silence.
    fn speech(&self, samples: &[f32]) -> Result<Vec<(usize, usize)>, String> {
        match &self.detector {
            Some(d) => speech_regions(d, samples),
            None => Ok(crate::loud(samples)),
        }
    }

    /// Whisper's own guess, where it gives it half or more. A
    /// `.en` model knows one language, and tells none; nor is any told without
    /// a detector, since Whisper is as sure of the language of music and of
    /// noise (base and small gave a chord `en` and `la`, and pink noise `nn`).
    fn language_of(&self, speech: &[f32]) -> Result<Option<String>, String> {
        if !self.multilingual() || self.detector.is_none() {
            return Ok(None);
        }
        let _turn = self.turn();
        let mut state = self
            .ctx
            .create_state()
            .map_err(|e| format!("whisper.cpp could not make a state: {e}"))?;
        let (id, sure) = state
            .pcm_to_mel(speech, self.threads)
            .and_then(|()| state.lang_detect(0, self.threads))
            .map_err(|e| format!("whisper.cpp could not tell the language: {e}"))?;
        let sure = usize::try_from(id).ok().and_then(|id| sure.get(id));
        Ok(sure
            .filter(|p| **p >= LANGUAGE_SURE)
            .and_then(|_| whisper_rs::get_lang_str(id))
            .map(String::from))
    }

    /// As [`most_memory`] counts it.
    fn most_memory(&self, samples: usize) -> u64 {
        memory_of(self.model.name, self.model.bytes, samples)
    }
}

/// The share of Whisper's guesses a language must have to be told. Under
/// it, the speech is too short or unclear: a subtitle track chosen by a
/// wrong guess is worse than one chosen by none.
const LANGUAGE_SURE: f32 = 0.5;

/// Whisper's own test of a stretch it heard nothing in: the model rates
/// it as likely no speech and its words as unlikely. OpenAI's reference
/// transcriber drops a stretch rated over 0.6 whose words' mean log
/// probability is under -1; whisper.cpp computes both and keeps the words
/// (it only leaves them out of the next stretch's prompt).
/// On silence Whisper writes a word anyway ("You", "Thank you."), rated
/// over 0.9 with a mean of -0.93 by the tiny model (measured): so a
/// stretch rated over [`NO_SPEECH_SURE`] is dropped whatever its words.
fn no_speech(seg: &whisper_rs::WhisperSegment<'_>) -> bool {
    let p = seg.no_speech_probability();
    if p > NO_SPEECH_SURE {
        return true;
    }
    if p <= 0.6 {
        return false;
    }
    let n = seg.n_tokens();
    if n <= 0 {
        return true;
    }
    let sum: f64 = (0..n)
        .filter_map(|i| seg.get_token(i))
        .map(|t| f64::from(t.token_probability().max(1e-10)).ln())
        .sum();
    sum / f64::from(n) < -1.0
}

/// The rating of no speech past which a stretch is dropped whatever its
/// words ([`no_speech`]). Speech is rated under 0.01.
const NO_SPEECH_SURE: f32 = 0.9;

/// The stretches of `samples` holding speech, as the detector finds them,
/// each widened by [`SPEECH_PAD_MS`] and those that then touch joined: in
/// samples, `[start, end)`.
fn speech_regions(
    detector: &Mutex<WhisperVadContext>,
    samples: &[f32],
) -> Result<Vec<(usize, usize)>, String> {
    let found = detector
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .segments_from_samples(WhisperVadParams::new(), samples)
        .map_err(|e| format!("the voice activity detector failed: {e}"))?;
    let pad = (SPEECH_PAD_MS * 16) as usize;
    let mut out: Vec<(usize, usize)> = Vec::new();
    for s in found {
        // Centiseconds, as floats.
        let a = ((s.start.max(0.0) as f64) * 160.0) as usize;
        let b = ((s.end.max(0.0) as f64) * 160.0) as usize;
        let (a, b) = (
            a.saturating_sub(pad),
            b.saturating_add(pad).min(samples.len()),
        );
        if a >= b {
            continue;
        }
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    Ok(out)
}

/// What each stretch of speech is widened by on either side: the
/// detector's edges fall at the first and last loud sample, and a word's
/// first consonant is quieter.
const SPEECH_PAD_MS: u64 = 200;

/// The silence put between two stretches of speech joined end to end.
const GAP_MS: u64 = 100;

/// Where each stretch of speech went in the joined samples:
/// `(joined start, original start, length)`, in samples.
struct Joined(Vec<(usize, usize, usize)>);

impl Joined {
    /// Where words that start at `ms` of the joined samples start in the
    /// original's. Whisper often times a sentence from the end of the one
    /// before, which falls in what was widened of that one's stretch or in
    /// the gap after it: the words are then the next stretch's, which may be
    /// minutes later, and start where it does.
    fn start(&self, ms: u64) -> u64 {
        let at = (ms * 16) as usize;
        let pad = (SPEECH_PAD_MS * 16) as usize;
        let next = self.0.partition_point(|&(joined, ..)| joined <= at);
        let Some(&(joined, orig, len)) = next.checked_sub(1).and_then(|i| self.0.get(i)) else {
            return 0;
        };
        match self.0.get(next) {
            Some(&(_, after, _)) if at + pad >= joined + len => after as u64 / 16,
            _ => (orig + (at - joined).min(len)) as u64 / 16,
        }
    }

    /// Where words that end at `ms` of the joined samples end in the
    /// original's: in a stretch, where it was; in the gap before one, or in
    /// what it was widened by, at the end of the one before.
    fn end(&self, ms: u64) -> u64 {
        let at = (ms * 16) as usize;
        let pad = (SPEECH_PAD_MS * 16) as usize;
        let next = self.0.partition_point(|&(joined, ..)| joined + pad < at);
        let Some(&(joined, orig, len)) = next.checked_sub(1).and_then(|i| self.0.get(i)) else {
            // Before any words: where the first stretch starts.
            return self.0.first().map_or(0, |r| r.1 as u64 / 16);
        };
        (orig + (at - joined).min(len)) as u64 / 16
    }
}

/// `regions` of `samples` end to end, [`GAP_MS`] of silence between.
fn join(samples: &[f32], regions: &[(usize, usize)]) -> (Vec<f32>, Joined) {
    let gap = (GAP_MS * 16) as usize;
    let total: usize = regions.iter().map(|(a, b)| b - a + gap).sum();
    let mut out = Vec::with_capacity(total);
    let mut map = Vec::with_capacity(regions.len());
    for (i, &(a, b)) in regions.iter().enumerate() {
        if i > 0 {
            out.resize(out.len() + gap, 0.0);
        }
        map.push((out.len(), a, b - a));
        out.extend_from_slice(&samples[a..b]);
    }
    (out, Joined(map))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hearing_is_counted_at_no_less_than_it_was_measured_to_take() {
        let window = crate::DEFAULT_WINDOW_MS as usize * 16;
        // The file and the peak, in MiB.
        for (name, file, peak) in [
            ("ggml-tiny.bin", 74, 353),
            ("ggml-base.bin", 141, 482),
            ("ggml-small.bin", 465, 994),
            ("ggml-small-q8_0.bin", 252, 788),
            ("ggml-medium.bin", 1463, 2366),
            ("ggml-large-v3-turbo.bin", 1549, 2151),
        ] {
            let counted = memory_of(name, file << 20, window) >> 20;
            assert!((peak..peak + 60).contains(&counted), "{name}: {counted}");
        }
        // Whatever its language; a model not known, at the most.
        assert_eq!(
            state_memory("ggml-tiny.en.bin"),
            state_memory("ggml-tiny.bin")
        );
        assert_eq!(state_memory("ggml-large-v3.bin"), 880 << 20);
        // The large models hear in 128 bands, an hour of which is 184 MB.
        let hour = |name| memory_of(name, 0, 3_600 * 16_000) - state_memory(name);
        assert_eq!(hour("ggml-medium.bin"), 345_600_000);
        assert_eq!(hour("ggml-large-v3-turbo.bin"), 414_720_000);
    }

    #[test]
    fn each_pin_is_the_hash_fetch_py_writes_for_its_file() {
        // The fetcher holds the same table: a pin changed in one place and
        // not the other is a build that refuses every model it is given.
        let fetch = include_str!("../../../tools/whisper-assets/fetch.py");
        for (name, hash) in PINNED {
            let quoted = format!("\"{name}\": (");
            let at = fetch
                .find(&quoted)
                .unwrap_or_else(|| panic!("fetch.py does not pin {name}"));
            let line = &fetch[at..fetch[at..].find('\n').map_or(fetch.len(), |e| at + e)];
            assert!(
                line.contains(&format!("\"{hash}\"")),
                "fetch.py pins {name} to another hash"
            );
        }
    }

    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fdoc-whisper-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_whose_hash_is_not_pinned_is_refused_by_path() {
        let dir = scratch("unpinned");
        let path = dir.join("ggml-base.bin");
        std::fs::write(&path, b"not a model").unwrap();
        let e = WhisperEngine::open(&path, &WhisperOptions::default()).unwrap_err();
        assert!(
            e.contains("is not a model this build loads") && e.contains("fetch.py"),
            "{e}"
        );
        // A detector is had otherwise than a model.
        let e = check(&path, &[], DETECTOR).unwrap_err();
        assert!(e.contains("not a voice activity detector"), "{e}");
        assert!(e.contains("--vad") && !e.contains("tiny"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_cannot_be_fetched_is_said_in_a_line() {
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/whisper-assets/fetch.py"
        );
        let dir = std::env::temp_dir().join(format!("fdoc-fetch-{}", std::process::id()));
        let fetch = |models: &str| {
            std::process::Command::new("python3")
                .args(["-I", script])
                .arg(dir.join("out"))
                .args(["--models", models, "--cache"])
                .arg(dir.join("cache"))
                // No one listens there.
                .env("https_proxy", "http://127.0.0.1:9")
                .output()
        };
        let Ok(none) = fetch(" , ") else { return };
        let said = String::from_utf8_lossy(&none.stderr);
        assert!(
            !none.status.success() && said.contains("names no model"),
            "{said}"
        );
        let out = fetch("tiny").unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && said.contains("not downloaded"),
            "{said}"
        );
        assert!(!said.contains("Traceback"), "{said}");
        let left = std::fs::read_dir(dir.join("cache")).map_or(0, |d| d.count());
        assert_eq!(left, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn hearing_leaves_cores_to_other_work() {
        let of = [1, 2, 4, 6, 8, 12, 96].map(threads_of);
        assert_eq!(of, [1, 1, 2, 3, 4, 4, 4]);
        assert_eq!([0, 1, 64, 65, 9_999].map(held), [1, 1, 64, 64, 64]);
    }

    #[test]
    fn whisper_s_languages_are_known_with_no_model() {
        assert!(knows("fr").is_ok() && knows("en").is_ok());
        assert!(knows("zz").unwrap_err().contains("zz"));
    }

    #[test]
    fn a_pinned_file_goes_by_its_pinned_name_and_a_detector_is_no_model() {
        let dir = scratch("renamed");
        let path = dir.join("my-model.bin");
        std::fs::write(&path, b"bytes").unwrap();
        let real: String = Sha256::digest(b"bytes")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let pins: &[(&'static str, &str)] = &[("ggml-x.bin", &real)];
        let c = check(&path, pins, MODEL).unwrap();
        assert_eq!(c.name, "ggml-x.bin");
        assert!(c.path.is_absolute());
        // A pin listed as a detector is not taken for a model.
        let as_vad: &[(&'static str, &str)] = &[("ggml-silero-v6.2.0.bin", &real)];
        let e = WhisperEngine::open_pinned(&path, as_vad, &WhisperOptions::default()).unwrap_err();
        assert!(e.contains("is not a model"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn times_in_joined_speech_are_mapped_back_to_the_recording() {
        // Speech at 1-2 s and 5-6 s of an eight-second recording: joined,
        // 1 s, a gap of 0.1 s, 1 s.
        let samples = vec![0.0f32; 8 * 16_000];
        let (joined, map) = join(&samples, &[(16_000, 32_000), (80_000, 96_000)]);
        assert_eq!(joined.len(), 2 * 16_000 + 1_600);
        assert_eq!((map.start(0), map.start(500)), (1_000, 1_500));
        assert_eq!((map.end(500), map.end(1_000)), (1_500, 2_000));
        assert_eq!((map.start(1_600), map.end(1_600)), (5_500, 5_500));
        assert_eq!((map.start(2_100), map.end(2_100)), (6_000, 6_000));
        let past = (map.start(9_000), map.end(9_000));
        assert_eq!(past, (6_000, 6_000), "past the end: the last stretch's");
    }

    #[test]
    fn words_timed_between_two_stretches_are_the_next_one_s() {
        // A sentence, four minutes of silence, another. Whisper times the
        // second from the end of the first, or a little after it.
        let samples = vec![0.0f32; 260 * 16_000];
        let (_, map) = join(&samples, &[(0, 32_000), (4_000_000, 4_032_000)]);
        for at in [1_850, 2_000, 2_050, 2_100] {
            assert_eq!(map.start(at), 250_000, "{at}");
        }
        // And the first to the start of the second, or a little after it.
        for at in [2_000, 2_050, 2_100, 2_250] {
            assert_eq!(map.end(at), 2_000, "{at}");
        }
        // Past what a stretch was widened by, they are its own.
        assert_eq!((map.start(1_790), map.end(2_310)), (1_790, 250_210));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_file_loaded_is_the_file_checked() {
        let dir = scratch("swapped");
        let path = dir.join("m.bin");
        std::fs::write(&path, b"checked").unwrap();
        let real: String = Sha256::digest(b"checked")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let pins: &[(&'static str, &str)] = &[("m.bin", &real)];
        let c = check(&path, pins, MODEL).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"another").unwrap();
        assert_eq!(std::fs::read(c.load_path()).unwrap(), b"checked");
        let _ = std::fs::remove_dir_all(dir);
    }
}
