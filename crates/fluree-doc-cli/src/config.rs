//! `.fdoc/config.toml` — where a deployment's escalation settings live.
//!
//! The engine itself takes no configuration: a deterministic parse of a
//! document is the same everywhere, and that is the point of it. What needs
//! configuring is the one thing that reaches outside the process — the deep
//! reader — because it costs money, needs credentials, and must therefore be
//! something a user turns on deliberately rather than something that happens
//! to them.
//!
//! Discovery follows the same rule as the Fluree CLI: walk up from the working
//! directory looking for `.fdoc/`, so a project can pin its own settings, and
//! fall back to a per-user directory so `fdoc config` once is enough. The file
//! names a credential path and may hold an API key, so it is created
//! owner-only.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The per-project configuration directory.
pub const FDOC_DIR: &str = ".fdoc";
/// The configuration file inside it.
pub const CONFIG_FILE: &str = "config.toml";
/// Overrides the per-user location, for tests and for pinning a deployment.
pub const HOME_ENV: &str = "FDOC_HOME";

/// What `fdoc` knows about running a deep reader.
///
/// Every field is optional because a partial config is a real state: a user
/// who has named a model but not yet a credential should be told what is
/// missing, not handed a parse error.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Config {
    /// What a run may use beyond the document: `deterministic`, `ocr` or
    /// `vlm` ([`crate::mode`]). Unset is `deterministic`.
    #[serde(default)]
    pub mode: Option<crate::mode::Mode>,
    #[serde(default)]
    pub escalation: Escalation,
    #[serde(default)]
    pub ocr: Ocr,
    #[serde(default)]
    pub media: Media,
    #[serde(default)]
    pub limits: Limits,
    /// What hears a recording's speech: `model` or `whisper`
    /// (`--transcribe`). Unset: the model in mode `vlm` where one is
    /// configured, else Whisper where its model is set.
    #[serde(default)]
    pub transcribe: Option<String>,
    #[serde(default)]
    pub whisper: Whisper,
}

/// Whisper, the local speech engine (`--transcribe whisper`). Like the OCR
/// engine it reaches nothing outside the machine; it is configured so a
/// deployment names its model once.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Whisper {
    /// The ggml model file (`--whisper-model`, `FDOC_WHISPER_MODEL`).
    pub model: Option<PathBuf>,
    /// A Silero VAD ggml file: Whisper then hears only what holds speech
    /// (`FDOC_WHISPER_VAD`). Unset: the whole sound is heard.
    pub vad: Option<PathBuf>,
    /// The language spoken, an ISO 639-1 code, or `auto` (the default).
    pub language: Option<String>,
    /// Threads whisper.cpp hears with, 1 to 64 (default half the cores, at
    /// most 4).
    pub threads: Option<usize>,
    /// Beams searched for the words, 1 (greedy) to 8 (default 5).
    pub beam_size: Option<usize>,
    /// The longest recording heard, in minutes (default 240).
    pub max_minutes: Option<u64>,
}

/// Which ffmpeg decodes a recording, and what one run of it may take. It is
/// a program the user installs, never shipped; what needs none is in
/// `docs/inputs/audio-video.md`.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Media {
    /// The ffmpeg to run, an absolute path. Unset, the first on `PATH`.
    /// [`FFMPEG_ENV`] overrides it. Taken from the per-user config alone: a
    /// folder's may have come with the folder, and would choose a program
    /// that runs as whoever opened it ([`Media::not_taken`]).
    pub ffmpeg: Option<PathBuf>,
    /// The longest it is waited for in one run, in seconds (default 3600).
    /// Time spent on what it gave (a transcription) does not count.
    pub ffmpeg_timeout_seconds: Option<u64>,
    /// The most memory one run of it holds, in MiB (default 2048).
    pub ffmpeg_max_memory: Option<u64>,
    /// The config read, where it is a folder's and not the user's own.
    #[serde(skip)]
    folder: Option<PathBuf>,
}

/// Names the ffmpeg to run, over `media.ffmpeg`.
pub const FFMPEG_ENV: &str = "FDOC_FFMPEG";

impl Media {
    /// The ffmpeg in effect, found and its version checked.
    pub fn ffmpeg(&self) -> Result<fluree_doc_ffmpeg::Ffmpeg, fluree_doc_ffmpeg::Error> {
        self.ffmpeg_with(std::env::var_os(FFMPEG_ENV).map(PathBuf::from))
    }

    /// [`Media::ffmpeg`], `env` what [`FFMPEG_ENV`] holds.
    fn ffmpeg_with(
        &self,
        env: Option<PathBuf>,
    ) -> Result<fluree_doc_ffmpeg::Ffmpeg, fluree_doc_ffmpeg::Error> {
        // Set but empty is unset, as a shell's `VAR=` often means.
        let env = env.filter(|p| !p.as_os_str().is_empty());
        let named = match (&env, &self.folder) {
            (Some(_), _) => None,
            (None, None) => self.ffmpeg.clone(),
            (None, Some(_)) => users_ffmpeg().map_err(fluree_doc_ffmpeg::Error::NotFound)?,
        };
        if let Some(p) = &named {
            // Relative, it would be whatever lies there in the directory a
            // run happens to start in: a program, run.
            if !p.is_absolute() {
                return Err(fluree_doc_ffmpeg::Error::NotFound(format!(
                    "media.ffmpeg is not an absolute path: {}",
                    p.display()
                )));
            }
        }
        let given = env.or(named);
        fluree_doc_ffmpeg::Ffmpeg::find(given.as_deref(), self.limits())
    }

    /// What to say where the config read is a folder's and names an ffmpeg,
    /// which is not run.
    pub fn not_taken(&self) -> Option<String> {
        let (folder, named) = (self.folder.as_ref()?, self.ffmpeg.as_ref()?);
        let own = match user_file() {
            Some(p) => format!("in {}", p.display()),
            None => "in your own config".into(),
        };
        Some(format!(
            "{}: media.ffmpeg names a program ({}), which is not run from a folder's config: \
             set it {own}, or in {FFMPEG_ENV}",
            folder.display(),
            named.display()
        ))
    }

    /// What one run may take: zero, as no value, is the default.
    fn limits(&self) -> fluree_doc_ffmpeg::Limits {
        let mut l = fluree_doc_ffmpeg::Limits::default();
        if let Some(s) = self.ffmpeg_timeout_seconds.filter(|s| *s > 0) {
            l.wait = std::time::Duration::from_secs(s);
        }
        if let Some(m) = self.ffmpeg_max_memory.filter(|m| *m > 0) {
            l.memory = m.saturating_mul(1 << 20);
        }
        l
    }
}

/// What one document may take, where the built-in defaults do not suit
/// (`docs/reference/limits.md`). The `--max-*` flags and the `FDOC_MAX_*`
/// variables override each.
///
/// A key the table does not know, and a value of the wrong type (`"64"`,
/// `-1`, `2.5`), are set aside, to be warned about ([`Limits::warnings`]),
/// not refused: refused, either made the whole file unreadable, and with it
/// the escalation settings beside it, for a typo in a limit. The other
/// tables accept keys a later build may add; this one says so, since a
/// misspelt limit silently not applied is a document read within a bound
/// its user thinks they raised.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    /// Memory one document may take, in MiB.
    pub max_memory: Option<u64>,
    /// Steps of work one document may take.
    pub max_work: Option<u64>,
    /// Pages a paged document is read to.
    pub max_pages: Option<usize>,
    /// Pixels a page is rendered with.
    pub max_render_pixels: Option<u64>,
    /// The keys of the table this build does not know.
    other: BTreeMap<String, toml::Value>,
    /// The known keys whose value is no whole number the limit holds, with
    /// the value as written.
    invalid: BTreeMap<String, String>,
}

/// Each known key read on its own, so a value of the wrong type loses that
/// limit alone.
impl<'de> serde::Deserialize<'de> for Limits {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut table = BTreeMap::<String, toml::Value>::deserialize(d)?;
        let mut invalid = BTreeMap::new();
        let mut take = |key: &str| -> Option<i64> {
            let v = table.remove(key)?;
            let n = v.as_integer().filter(|n| *n >= 0);
            if n.is_none() {
                invalid.insert(key.to_string(), v.to_string());
            }
            n
        };
        let max_memory = take("max_memory").map(|n| n as u64);
        let max_work = take("max_work").map(|n| n as u64);
        let max_pages = take("max_pages").map(|n| usize::try_from(n).unwrap_or(usize::MAX));
        let max_render_pixels = take("max_render_pixels").map(|n| n as u64);
        Ok(Self {
            max_memory,
            max_work,
            max_pages,
            max_render_pixels,
            other: table,
            invalid,
        })
    }
}

impl Limits {
    /// The keys of the table this build does not know, in order: each is
    /// ignored, and worth a warning.
    pub fn unknown(&self) -> impl Iterator<Item = &str> {
        self.other.keys().map(String::as_str)
    }

    /// What is wrong with the table, a line each, to be warned about: a key
    /// it does not know, a value that is no whole number of zero or more.
    /// Each is ignored, the rest of the table taken.
    pub fn warnings(&self) -> Vec<String> {
        let unknown = self
            .unknown()
            .map(|key| format!("[limits] has no key {key:?}; it is ignored"));
        let invalid = self
            .invalid
            .iter()
            .map(|(key, v)| format!("[limits] {key} = {v} is not a whole number; it is ignored"));
        unknown.chain(invalid).collect()
    }

    /// The limits in effect: each flag in `flags`, else its variable read
    /// by `env`, else this, else the default. A variable read that is not a
    /// number, or a limit of zero, is an error naming where it was set; a
    /// variable a flag overrides is not read, and one set empty is unset.
    pub fn resolve(
        &self,
        flags: &crate::cli::LimitArgs,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<fluree_doc_model::budget::Limits, String> {
        /// One limit: its flag, its variable and its config key by name, the
        /// value each holds, and the default.
        fn pick<T: std::str::FromStr + PartialEq + Default + Copy>(
            (flag, var, key): (&str, &str, &str),
            given: Option<T>,
            env: &impl Fn(&str) -> Option<String>,
            config: Option<T>,
            default: T,
        ) -> Result<T, String> {
            let (v, from) = if let Some(v) = given {
                (v, flag.to_string())
            } else if let Some(v) = env(var).filter(|v| !v.trim().is_empty()) {
                // Set but empty is unset, as a shell's `VAR=` often means.
                let n = v
                    .trim()
                    .parse::<T>()
                    .map_err(|_| format!("{var}: not a number: {v:?}"))?;
                (n, var.to_string())
            } else if let Some(v) = config {
                (v, format!("[limits] {key}"))
            } else {
                return Ok(default);
            };
            if v == T::default() {
                return Err(format!("{from}: a limit of zero reads nothing"));
            }
            Ok(v)
        }
        let default = fluree_doc_model::budget::Limits::default();
        let mut l = default;
        l.memory = pick(
            ("--max-memory", "FDOC_MAX_MEMORY", "max_memory"),
            flags.max_memory,
            &env,
            self.max_memory,
            default.memory >> 20,
        )?
        .saturating_mul(1 << 20);
        l.work = pick(
            ("--max-work", "FDOC_MAX_WORK", "max_work"),
            flags.max_work,
            &env,
            self.max_work,
            default.work,
        )?;
        l.pages = pick(
            ("--max-pages", "FDOC_MAX_PAGES", "max_pages"),
            flags.max_pages,
            &env,
            self.max_pages,
            default.pages,
        )?;
        l.render_pixels = pick(
            (
                "--max-render-pixels",
                "FDOC_MAX_RENDER_PIXELS",
                "max_render_pixels",
            ),
            flags.max_render_pixels,
            &env,
            self.max_render_pixels,
            default.render_pixels,
        )?;
        Ok(l)
    }
}

/// The built-in OCR engine. Unlike a model reader it reaches nothing outside
/// the machine: it is configured here only so a deployment names its assets
/// once. `--ocr` and `--models` override it per run.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Ocr {
    /// Which engine reads routed pixels. Only `oar-ocr` is built in.
    pub engine: Option<String>,
    /// The assets directory: the models and ONNX Runtime.
    pub models: Option<PathBuf>,
    /// ONNX Runtime threads per crop read (default 1).
    pub threads: Option<usize>,
    /// Most crops the engine reads in one document (default
    /// [`DEFAULT_OCR_MAX_CROPS`], `0` for no limit). Past it, pages read
    /// whole come first, then routed regions, then small ones, and a note
    /// says how many were left.
    ///
    /// Its own limit rather than `escalation.max_crops`: a scanned page is
    /// one crop, so a model's budget of 200 would leave page 201 of a long
    /// scan unread, and a crop costs a fraction of a second of this
    /// machine's time rather than a paid call.
    pub max_crops: Option<usize>,
    /// Most small regions the engine reads on one page, the largest first
    /// (default `0`, every one: [`fluree_doc_pdf::ocr::DEFAULT_SMALL_REGIONS_PER_PAGE`]).
    /// Routed regions and pages read whole are always read. Set it where a
    /// page's time must be bounded: a drawing's callouts can make a hundred
    /// crops of one page.
    pub max_small_regions_per_page: Option<usize>,
    /// Most megapixels the engine's detector reads in one pass (default
    /// 12.5: a page scanned at 300 dpi, or a 12 Mpx photo). A larger image
    /// is read in overlapping strips, or, too wide for them, shrunk. What
    /// bounds a reading's memory, about 230 bytes a pixel.
    pub max_megapixels: Option<f64>,
    /// The memory, in MiB, the passes the engine reads at once may take
    /// (default a third of the memory free, at most 8192), each counted at
    /// about 230 bytes a pixel: a pass that does not fit waits for others
    /// to finish.
    pub max_memory: Option<u64>,
}

/// Default for `ocr.max_crops`: enough for a thousand-page scan read whole.
/// A form's checkbox and rule masks, which once made a crop each, never
/// count toward it: an image too small to hold a line of text is not read
/// (`route::MIN_TEXT_LINE_PX`).
pub const DEFAULT_OCR_MAX_CROPS: usize = 1000;

impl Ocr {
    /// `max_crops`, or its default.
    pub fn max_crops(&self) -> usize {
        self.max_crops.unwrap_or(DEFAULT_OCR_MAX_CROPS)
    }

    /// `max_small_regions_per_page`, or its default.
    pub fn max_small_regions_per_page(&self) -> usize {
        self.max_small_regions_per_page
            .unwrap_or(fluree_doc_pdf::ocr::DEFAULT_SMALL_REGIONS_PER_PAGE)
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Escalation {
    /// Once whether a configured reader ran when no flag said otherwise. The
    /// mode is the switch now ([`crate::mode`]); this only decides whether a
    /// config with a reader and no `mode` is told what it no longer does.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Which service reads the crops. Only `gemini` is implemented.
    pub provider: Option<String>,
    /// Model name, passed to the provider unchanged.
    pub model: Option<String>,
    /// Crops read at once. The reader is network-bound, so this is a
    /// politeness and rate-limit setting rather than a CPU one.
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    /// Also escalate a page whose columns the page-global projection cannot
    /// see — panels side by side under a full-width heading, where reading
    /// order runs across the panels instead of down them.
    ///
    /// Off by default, and the default is a measurement rather than caution:
    /// over the evaluation corpus this flags 22 documents, gains less in
    /// total than heading doubt alone and makes five worse. On layout-heavy
    /// material — decks, brochures, one-pagers — it marks exactly the pages
    /// that read across their panels. Nothing on the page separates the two
    /// populations, so it is a fact about a corpus and belongs in a corpus's
    /// configuration.
    #[serde(default)]
    pub on_column_doubt: bool,
    /// Most crops one document may send to the reader. Past it, the most
    /// valuable crops are read and the rest keep their deterministic
    /// reading, with a note saying how many. Zero means no limit.
    ///
    /// The deterministic pass is complete on its own; every crop only
    /// improves on it. So the limit truncates rather than fails, and the
    /// default is sized for a report, not a thousand-table chart — which
    /// is the document that needs it.
    #[serde(default = "default_max_crops")]
    pub max_crops: usize,
    #[serde(default)]
    pub gemini: Gemini,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Gemini {
    /// Path to a Google service-account JSON key: Gemini on Vertex AI.
    pub credentials: Option<PathBuf>,
    /// Cloud project, for Vertex AI. Read from the key file when absent,
    /// which is almost always the right answer.
    pub project: Option<String>,
    /// Path to a file holding a Gemini API key (Google AI Studio): the
    /// Gemini API. The file, not the key: a config is shown, copied and
    /// shared, and a key in it would travel with it.
    pub api_key_file: Option<PathBuf>,
}

/// The variable a Gemini API key may be given in, the name Google's own
/// tools read.
pub const API_KEY_ENV: &str = "GEMINI_API_KEY";

/// How the Gemini reader signs in, and so which service it calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeminiAuth {
    /// Vertex AI, with a service account's key (`gemini.credentials`).
    ServiceAccount {
        credentials: PathBuf,
        project: Option<String>,
    },
    /// The Gemini API, with an API key held in a file
    /// (`gemini.api_key_file`).
    ApiKeyFile(PathBuf),
    /// The Gemini API, with an API key in [`API_KEY_ENV`].
    ApiKeyEnv,
}

impl GeminiAuth {
    /// The service it calls, as a user names it.
    pub fn service(&self) -> &'static str {
        match self {
            GeminiAuth::ServiceAccount { .. } => "Vertex AI",
            GeminiAuth::ApiKeyFile(_) | GeminiAuth::ApiKeyEnv => "the Gemini API",
        }
    }
}

fn yes() -> bool {
    true
}

fn default_concurrency() -> usize {
    6
}

fn default_max_crops() -> usize {
    200
}

impl Default for Escalation {
    fn default() -> Self {
        Escalation {
            enabled: true,
            provider: None,
            model: None,
            concurrency: default_concurrency(),
            on_column_doubt: false,
            max_crops: default_max_crops(),
            gemini: Gemini::default(),
        }
    }
}

/// The default model, when the config names a provider but not a model.
pub const DEFAULT_MODEL: &str = "gemini-3-flash-preview";

impl Config {
    /// Is there enough here to run a deep reader?
    ///
    /// Deliberately not "is the file present": a config naming a provider with
    /// no credential is configured for nothing, and reporting it as ready
    /// turns a setup mistake into a runtime failure halfway through a batch.
    pub fn reader_is_configured(&self) -> bool {
        self.missing().is_none()
    }

    /// What stands between this config and a working reader, in words a user
    /// can act on. `None` when nothing does.
    pub fn missing(&self) -> Option<String> {
        self.missing_with(|v| std::env::var(v).ok())
    }

    /// [`Config::missing`], the environment read through `env`.
    fn missing_with(&self, env: impl Fn(&str) -> Option<String>) -> Option<String> {
        match self.escalation.provider.as_deref() {
            None => Some("no provider is set".into()),
            Some("gemini") => self.gemini_auth_with(env).err(),
            Some(other) => Some(format!("provider {other:?} is not one this build knows")),
        }
    }

    /// How the Gemini reader signs in, or why it cannot.
    pub fn gemini_auth(&self) -> Result<GeminiAuth, String> {
        self.gemini_auth_with(|v| std::env::var(v).ok())
    }

    /// [`Config::gemini_auth`], the environment read through `env`.
    ///
    /// A file the config names wins over [`API_KEY_ENV`], which is read only
    /// when it names none: the variable is Google's, set in a shell for
    /// other tools as often as for this one, and the two services are not
    /// interchangeable — they bill, and keep what they are sent, under
    /// different terms — so a variable that happens to be set must not move
    /// a deployment configured for Vertex AI onto the Gemini API. A config
    /// naming both files is refused rather than one picked.
    fn gemini_auth_with(&self, env: impl Fn(&str) -> Option<String>) -> Result<GeminiAuth, String> {
        let g = &self.escalation.gemini;
        let exists = |what: &str, p: &Path| {
            if p.exists() {
                Ok(())
            } else {
                Err(format!(
                    "the gemini {what} file is missing: {}",
                    p.display()
                ))
            }
        };
        match (&g.credentials, &g.api_key_file) {
            (Some(_), Some(_)) => Err(
                "gemini names both credentials (Vertex AI) and api_key_file (the Gemini API): \
                 keep one"
                    .into(),
            ),
            (Some(c), None) => {
                exists("credentials", c)?;
                Ok(GeminiAuth::ServiceAccount {
                    credentials: c.clone(),
                    project: g.project.clone(),
                })
            }
            (None, Some(k)) => {
                exists("API key", k)?;
                Ok(GeminiAuth::ApiKeyFile(k.clone()))
            }
            (None, None) if env(API_KEY_ENV).is_some_and(|k| !k.trim().is_empty()) => {
                Ok(GeminiAuth::ApiKeyEnv)
            }
            (None, None) => Err(format!(
                "no credentials are set for gemini: a service-account key (credentials), \
                 an API key file (api_key_file) or {API_KEY_ENV}"
            )),
        }
    }

    pub fn model(&self) -> &str {
        self.escalation.model.as_deref().unwrap_or(DEFAULT_MODEL)
    }
}

/// Where the config was found, and what it says.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub path: PathBuf,
    /// False when no file exists at `path` — the config is the default and
    /// `path` is where writing one would put it.
    pub exists: bool,
    pub config: Config,
}

/// Find and read the configuration.
///
/// Never fails on absence: a missing file is the default config, which
/// escalates nothing. A malformed file *does* fail, because silently ignoring
/// a config a user wrote is worse than stopping.
pub fn load() -> Result<Loaded, String> {
    let path = locate().unwrap_or_else(|| default_path().join(CONFIG_FILE));
    if !path.is_file() {
        return Ok(Loaded {
            path,
            exists: false,
            config: Config::default(),
        });
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut config: Config = parsed(&path, &text)?;
    if !is_users(&path) {
        config.media.folder = Some(path.clone());
    }
    Ok(Loaded {
        path,
        exists: true,
        config,
    })
}

fn parsed(path: &Path, text: &str) -> Result<Config, String> {
    toml::from_str(text)
        .map_err(|e: toml::de::Error| toml_error(path.display(), text, e.message(), e.span()))
}

/// The per-user config file, where there is a place for one.
pub fn user_file() -> Option<PathBuf> {
    user_dir().map(|d| d.join(CONFIG_FILE))
}

/// Whether the config at `path` is the user's own, however it was found.
fn is_users(path: &Path) -> bool {
    let Some(own) = user_file() else { return false };
    match (path.canonicalize(), own.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The ffmpeg the per-user config names, read where a folder's config is
/// the one in effect.
fn users_ffmpeg() -> Result<Option<PathBuf>, String> {
    let Some(path) = user_file().filter(|p| p.is_file()) else {
        return Ok(None);
    };
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(parsed(&path, &text)?.media.ffmpeg)
}

/// Where a config file's TOML does not read, and why, on one line:
/// `path: line 3, column 7: message`.
///
/// Not the parser's own message, which is several lines that quote the
/// line at fault: every message fdoc writes to a terminal is one line,
/// escaped whole (`crate::term`), and a config found walking up from the
/// working directory may be a file someone else wrote.
fn toml_error(
    path: impl std::fmt::Display,
    text: &str,
    message: &str,
    span: Option<std::ops::Range<usize>>,
) -> String {
    let message = message.trim_end();
    match span.and_then(|s| text.get(..s.start)) {
        Some(before) => {
            let line = before.matches('\n').count() + 1;
            let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
            format!("{path}: line {line}, column {column}: {message}")
        }
        None => format!("{path}: {message}"),
    }
}

/// The config file in effect, if one exists: nearest `.fdoc/` walking up from
/// the working directory, else the per-user one.
fn locate() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let candidate = dir.join(FDOC_DIR).join(CONFIG_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            break;
        }
    }
    let global = default_path().join(CONFIG_FILE);
    global.is_file().then_some(global)
}

/// The per-user configuration directory: `$FDOC_HOME`, else the platform's
/// own config location.
///
/// Resolved here rather than through a crate. The rule is three lines per
/// platform, and the obvious dependency for it carries an MPL-2.0 transitive
/// — which would put the first copyleft licence into a tree that has none,
/// for less code than this comment.
pub fn default_path() -> PathBuf {
    user_dir().unwrap_or_else(|| PathBuf::from(FDOC_DIR))
}

/// [`default_path`], or `None` where nothing says where the user's own
/// configuration is: a directory relative to the working one is a folder's.
fn user_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os(HOME_ENV).filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(home));
    }
    let name = "fluree-doc-parse";
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"));
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    base.filter(|b| b.is_absolute()).map(|b| b.join(name))
}

/// Set one dotted key, creating the file if it does not exist.
///
/// `toml_edit` rather than a serialize round-trip, so comments and any key
/// this build does not know about survive being edited by it.
pub fn set(path: &Path, key: &str, value: Value) -> Result<(), String> {
    use toml_edit::{DocumentMut, Item};

    let mut doc: DocumentMut = match fs::read_to_string(path) {
        Ok(text) => text.parse().map_err(|e: toml_edit::TomlError| {
            toml_error(path.display(), &text, e.message(), e.span())
        })?,
        Err(_) => DocumentMut::new(),
    };
    let parts: Vec<&str> = key.split('.').collect();
    let (last, parents) = parts.split_last().ok_or("empty key")?;
    let mut node = doc.as_item_mut();
    for p in parents {
        // Implicit tables so `escalation.gemini.credentials` writes
        // `[escalation.gemini]` rather than an empty `[escalation]` above it.
        node = &mut node[*p];
        if node.is_none() {
            *node = Item::Table(toml_edit::Table::new());
        }
        if let Some(t) = node.as_table_mut() {
            t.set_implicit(true);
        }
    }
    node[*last] = match value {
        Value::Str(s) => toml_edit::value(s),
        Value::Bool(b) => toml_edit::value(b),
        Value::Int(i) => toml_edit::value(i),
        Value::Float(f) => toml_edit::value(f),
    };
    // A value the config would not load with is refused, the file left as
    // it was: written, it would stop every run that reads the config.
    let text = doc.to_string();
    // Why alone: a line and column would be in the text as edited, which
    // is not the file, and the key is what the user gave.
    toml::from_str::<Config>(&text)
        .map_err(|e| format!("{key} not set: {}", e.message().trim_end()))?;
    write(path, &text)
}

/// Remove one dotted key, if the file holds it; nothing else changes.
///
/// For a setting that replaces another: `fdoc config gemini` names one of
/// two services, and a file left naming both is one no run would load
/// ([`Config::gemini_auth`]).
pub fn remove(path: &Path, key: &str) -> Result<(), String> {
    use toml_edit::DocumentMut;

    let Ok(text) = fs::read_to_string(path) else {
        return Ok(());
    };
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let parts: Vec<&str> = key.split('.').collect();
    let (last, parents) = parts.split_last().ok_or("empty key")?;
    let mut node: Option<&mut dyn toml_edit::TableLike> = Some(doc.as_table_mut());
    for p in parents {
        node = node
            .and_then(|t| t.get_mut(p))
            .and_then(|i| i.as_table_like_mut());
    }
    let removed = node.and_then(|t| t.remove(last)).is_some();
    if removed {
        write(path, &doc.to_string())?;
    }
    Ok(())
}

/// A value a config key may take, as the CLI can express it.
pub enum Value {
    Str(String),
    Bool(bool),
    Int(i64),
    Float(f64),
}

impl Value {
    /// Parse a command-line value, preferring the type the key implies.
    ///
    /// `true`/`false`, bare integers and decimals (`12.5`) become their own
    /// types; everything else is a string. A path that happens to be `42` is not a real risk,
    /// and a boolean written as a string silently disables a setting.
    pub fn parse(raw: &str) -> Value {
        match raw {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => match (raw.parse::<i64>(), raw.parse::<f64>()) {
                (Ok(i), _) => Value::Int(i),
                (_, Ok(f)) if f.is_finite() && raw.contains('.') => Value::Float(f),
                _ => Value::Str(raw.to_string()),
            },
        }
    }
}

/// Write the config, owner-only.
///
/// The file names the path to a private key and may come to hold a token, so
/// it must not be group- or world-readable. `fs::write` honours the umask,
/// which is typically `0o644`, so the mode is set explicitly afterwards.
fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        restrict(dir, 0o700)?;
    }
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    restrict(path, 0o600)
}

fn restrict(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("cannot restrict {}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

/// The commented starting point `fdoc config init` writes.
pub const TEMPLATE: &str = r#"# fluree-doc-parse configuration.

# What a run may use beyond the document, each mode building on the one
# before:
#   deterministic  the document alone; nothing leaves the machine (default)
#   ocr            and the built-in OCR engine, on pages and regions whose
#                  text is pixels; needs [ocr] models
#   vlm            and a model reader, for what OCR cannot do and for audio
#                  and video; needs [ocr] models (not for recordings alone)
#                  and a provider below
# `--mode` and FDOC_MODE override it per run.
# mode = "deterministic"

# What hears a recording's speech: "model" (the provider below) or
# "whisper" (on this machine, nothing sent; a build with the `whisper`
# feature). Unset: the model where one is configured, in mode vlm, else
# Whisper where [whisper] model is set. `--transcribe` and FDOC_TRANSCRIBE override it.
# transcribe = "model"

[escalation]

# The only provider this build implements.
# provider = "gemini"

# Passed to the provider unchanged.
# model = "gemini-3-flash-preview"

# Crops read at once.
# concurrency = 6

# Also escalate pages whose columns a page-global projection cannot see:
# panels side by side under a full-width heading, where reading order runs
# across the panels instead of down them. Off by default -- on a corpus of
# reports it costs more than it gains, and on decks and brochures it marks
# exactly the pages that need it. `fdoc triage <file>` reports which pages
# this would add, without sending anything.
# on_column_doubt = false

# Most crops one document may send. Past it the most valuable are read and
# the rest keep their deterministic reading, with a note. 0 means no limit.
# `fdoc triage <file>` prints the count a document would send.
# max_crops = 200

[escalation.gemini]
# One of two ways to reach Gemini.
#
# Vertex AI: a Google service-account JSON key with the Vertex AI User role.
# `fdoc config gemini --credentials <path>` writes this for you.
# credentials = "/path/to/service-account.json"

# Vertex AI only; read from the key file when absent, which is usually right.
# project = "my-gcp-project"

# The Gemini API (Google AI Studio): a file holding an API key, alone, and
# readable by you only. `fdoc config gemini --api-key-file <path>` writes
# this for you. With neither key set, GEMINI_API_KEY is read.
# api_key_file = "/path/to/gemini-api-key"

[whisper]
# A ggml model this build pins: python3 -I tools/whisper-assets/fetch.py DIR
# --models small-q8_0 fetches ggml-small-q8_0.bin. FDOC_WHISPER_MODEL overrides it.
# model = "/path/to/ggml-small-q8_0.bin"
# Silero VAD (fetch.py --vad): heard only where there is speech.
# vad = "/path/to/ggml-silero-v6.2.0.bin"
# language = "auto"
# threads = 8
# beam_size = 5           # 1 is greedy decoding: faster, a little less exact
# max_minutes = 240

[media]
# The ffmpeg that decodes a recording: a video's frames (--split=frames) and
# a sound no model takes as it is (AC-3, WMA...). It is a program you
# install, not part of this one; unset, the first on PATH. An absolute path;
# FDOC_FFMPEG overrides it. Read from your own config alone, never from a
# folder's .fdoc/config.toml. `fdoc config show` says which is found.
# ffmpeg = "/usr/bin/ffmpeg"
# ffmpeg_timeout_seconds = 3600   # the longest one run is waited for
# ffmpeg_max_memory = 2048        # MiB

[limits]
# What one document may take; past it the document is refused, or a paged
# one read to its last page within the limit. The --max-* flags and the
# FDOC_MAX_* variables override these. See docs/reference/limits.md.
# max_memory = 2560          # MiB
# max_work = 268435456       # steps
# max_pages = 10000
# max_render_pixels = 64000000
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_that_does_not_read_is_said_in_one_line_with_where() {
        let text = "[escalation]\nprovider = \"gemini\nmodel = 1\n";
        let e = toml::from_str::<Config>(text).unwrap_err();
        let why = toml_error("cfg.toml", text, e.message(), e.span());
        assert!(why.starts_with("cfg.toml: line 2, column "), "{why}");
        assert!(!why.contains('\n'), "{why}");
        // A value of the wrong type, the TOML itself fine.
        let text = "[escalation]\non_column_doubt = \"yes\"\n";
        let e = toml::from_str::<Config>(text).unwrap_err();
        let why = toml_error("cfg.toml", text, e.message(), e.span());
        assert!(why.starts_with("cfg.toml: line 2, column 19: "), "{why}");
        assert!(!why.contains('\n'), "{why}");
        assert_eq!(toml_error("cfg.toml", "", "bad\n", None), "cfg.toml: bad");
    }

    #[test]
    fn the_per_user_path_is_under_a_home_and_named_for_the_tool() {
        // $FDOC_HOME wins outright; without it the platform's own location is
        // used, which must at least be absolute and ours.
        let p = default_path();
        assert!(
            p.ends_with("fluree-doc-parse") || p.ends_with(FDOC_DIR),
            "{p:?}"
        );
    }

    #[test]
    fn an_absent_config_escalates_nothing() {
        let c = Config::default();
        assert!(!c.reader_is_configured());
        assert_eq!(c.missing().as_deref(), Some("no provider is set"));
    }

    #[test]
    fn a_provider_without_a_credential_is_not_configured() {
        let c: Config = toml::from_str("[escalation]\nprovider = \"gemini\"\n").unwrap();
        assert!(c.missing_with(NO_ENV).unwrap().contains("credentials"));
    }

    #[test]
    fn a_credential_that_is_not_there_is_reported_by_path() {
        let c: Config = toml::from_str(
            "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\ncredentials = \"/nope/key.json\"\n",
        )
        .unwrap();
        assert!(c.missing_with(NO_ENV).unwrap().contains("/nope/key.json"));
    }

    /// A config read as TOML, whatever this machine's environment holds.
    fn parsed(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    const NO_ENV: fn(&str) -> Option<String> = |_| None;

    #[test]
    fn an_api_key_file_reaches_the_gemini_api() {
        let dir = std::env::temp_dir().join(format!("fdoc-cfg-key-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let key = dir.join("key");
        fs::write(&key, "k").unwrap();
        let c = parsed(&format!(
            "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\napi_key_file = {:?}\n",
            key.display().to_string()
        ));
        assert_eq!(c.missing_with(NO_ENV), None);
        assert_eq!(c.gemini_auth_with(NO_ENV), Ok(GeminiAuth::ApiKeyFile(key)));
        let _ = fs::remove_dir_all(&dir);
        // Gone, it is reported by path, as a service account's key is.
        let c = parsed(
            "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\napi_key_file = \"/nope/key\"\n",
        );
        let why = c.missing_with(NO_ENV).unwrap();
        assert!(why.contains("API key file is missing: /nope/key"), "{why}");
    }

    #[test]
    fn the_environment_s_key_is_read_only_where_the_config_names_none() {
        let env = |v: &str| (v == API_KEY_ENV).then(|| "k".to_string());
        let bare = parsed("[escalation]\nprovider = \"gemini\"\n");
        assert_eq!(bare.gemini_auth_with(env), Ok(GeminiAuth::ApiKeyEnv));
        // Empty is unset.
        let blank = |_: &str| Some("  ".to_string());
        assert!(bare.missing_with(blank).unwrap().contains(API_KEY_ENV));
        // A config set up for Vertex AI stays on it, the variable set or not.
        let dir = std::env::temp_dir().join(format!("fdoc-cfg-sa-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let sa = dir.join("sa.json");
        fs::write(&sa, "{}").unwrap();
        let vertex = parsed(&format!(
            "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\ncredentials = {:?}\n",
            sa.display().to_string()
        ));
        assert_eq!(
            vertex.gemini_auth_with(env).map(|a| a.service()),
            Ok("Vertex AI")
        );
        let _ = fs::remove_dir_all(&dir);
        // No provider, no reader, whatever the environment holds.
        assert_eq!(
            Config::default().missing_with(env).as_deref(),
            Some("no provider is set")
        );
    }

    #[test]
    fn a_config_naming_both_services_is_refused_rather_than_one_picked() {
        let c = parsed(
            "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\n\
             credentials = \"/a.json\"\napi_key_file = \"/b\"\n",
        );
        assert!(c.missing_with(NO_ENV).unwrap().contains("keep one"));
    }

    #[test]
    fn an_unknown_provider_says_so_rather_than_trying() {
        let c: Config = toml::from_str("[escalation]\nprovider = \"parrot\"\n").unwrap();
        assert!(c.missing().unwrap().contains("parrot"));
    }

    #[test]
    fn enabled_defaults_on_so_configuring_a_reader_uses_it() {
        let c: Config = toml::from_str("[escalation]\nprovider = \"gemini\"\n").unwrap();
        assert!(c.escalation.enabled);
        assert_eq!(c.escalation.concurrency, 6);
        assert_eq!(c.model(), DEFAULT_MODEL);
    }

    #[test]
    fn column_doubt_escalation_is_off_until_a_corpus_asks_for_it() {
        let c: Config = toml::from_str("[escalation]\nprovider = \"gemini\"\n").unwrap();
        assert!(!c.escalation.on_column_doubt);
        let c: Config = toml::from_str("[escalation]\non_column_doubt = true\n").unwrap();
        assert!(c.escalation.on_column_doubt);
    }

    #[test]
    fn a_value_the_config_would_not_read_with_is_refused_by_its_key() {
        let tmp = std::env::temp_dir().join(format!("fdoc-cfg-refused-{}", std::process::id()));
        let path = tmp.join(CONFIG_FILE);
        let _ = fs::remove_dir_all(&tmp);
        let e = set(
            &path,
            "escalation.on_column_doubt",
            Value::Str("yes".into()),
        )
        .unwrap_err();
        // No line or column: they would be in the text as edited, not the file.
        assert!(e.starts_with("escalation.on_column_doubt not set: "), "{e}");
        assert!(!e.contains("line ") && !e.contains('\n'), "{e}");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn setting_a_nested_key_writes_one_table() {
        let tmp = std::env::temp_dir().join(format!("fdoc-cfg-{}", std::process::id()));
        let path = tmp.join(CONFIG_FILE);
        let _ = fs::remove_dir_all(&tmp);
        set(&path, "escalation.provider", Value::Str("gemini".into())).unwrap();
        set(
            &path,
            "escalation.gemini.credentials",
            Value::Str("/k.json".into()),
        )
        .unwrap();
        set(&path, "escalation.enabled", Value::Bool(false)).unwrap();
        let c: Config = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(c.escalation.provider.as_deref(), Some("gemini"));
        assert_eq!(
            c.escalation.gemini.credentials.as_deref(),
            Some(Path::new("/k.json"))
        );
        assert!(!c.escalation.enabled);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn removing_a_key_leaves_the_rest_of_its_table() {
        let tmp = std::env::temp_dir().join(format!("fdoc-cfg-rm-{}", std::process::id()));
        let path = tmp.join(CONFIG_FILE);
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(
            &path,
            "# keep me\n[escalation.gemini]\ncredentials = \"/a.json\"\nproject = \"p\"\n",
        )
        .unwrap();
        remove(&path, "escalation.gemini.credentials").unwrap();
        // Absent, the key and the file are nothing to remove.
        remove(&path, "escalation.gemini.credentials").unwrap();
        remove(&tmp.join("none.toml"), "escalation.gemini.credentials").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("# keep me") && text.contains("project"),
            "{text}"
        );
        assert!(!text.contains("credentials"), "{text}");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn editing_keeps_comments_and_unknown_keys() {
        let tmp = std::env::temp_dir().join(format!("fdoc-cfg-keep-{}", std::process::id()));
        let path = tmp.join(CONFIG_FILE);
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(&path, "# keep me\n[escalation]\nfuture_key = 1\n").unwrap();
        set(&path, "escalation.provider", Value::Str("gemini".into())).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# keep me"), "{text}");
        assert!(text.contains("future_key"), "{text}");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_template_parses_and_configures_nothing() {
        let c: Config = toml::from_str(TEMPLATE).unwrap();
        assert!(!c.reader_is_configured());
        assert_eq!(c.limits, Limits::default());
    }

    #[test]
    fn the_ffmpeg_run_is_the_variable_s_over_the_config_s() {
        let c: Config = toml::from_str(
            "[media]\nffmpeg = \"/from/config\"\nffmpeg_timeout_seconds = 9\nffmpeg_max_memory = 100\n",
        )
        .unwrap();
        let l = c.media.limits();
        assert_eq!((l.wait.as_secs(), l.memory), (9, 100 << 20));
        let said = |env: Option<&str>| {
            c.media
                .ffmpeg_with(env.map(PathBuf::from))
                .unwrap_err()
                .to_string()
        };
        let config = if cfg!(windows) {
            // Not absolute there: refused as such.
            "not an absolute path"
        } else {
            "no file at /from/config"
        };
        assert!(said(None).contains(config), "{}", said(None));
        assert!(said(Some("")).contains(config));
        assert!(said(Some("/from/env")).contains("no file at /from/env"));
        let relative: Config = toml::from_str("[media]\nffmpeg = \"bin/ffmpeg\"\n").unwrap();
        let e = relative.media.ffmpeg_with(None).unwrap_err().to_string();
        assert!(e.contains("not an absolute path: bin/ffmpeg"), "{e}");
    }

    #[test]
    fn a_limit_is_a_flag_over_its_variable_over_the_config() {
        use fluree_doc_model::budget::Limits as Bounds;
        let c: Config = toml::from_str(
            "[limits]\nmax_memory = 100\nmax_pages = 7\nmax_work = 9\nmax_render_pixels = 11\n",
        )
        .unwrap();
        let none = |_: &str| None;
        let got = c
            .limits
            .resolve(&crate::cli::LimitArgs::default(), none)
            .unwrap();
        assert_eq!(
            (got.memory, got.work, got.pages, got.render_pixels),
            (100 << 20, 9, 7, 11)
        );
        let env = |v: &str| (v == "FDOC_MAX_PAGES").then(|| " 20 ".to_string());
        assert_eq!(
            c.limits.resolve(&Default::default(), env).unwrap().pages,
            20
        );
        let flags = crate::cli::LimitArgs {
            max_pages: Some(30),
            max_memory: Some(1),
            ..Default::default()
        };
        let got = c.limits.resolve(&flags, env).unwrap();
        assert_eq!((got.pages, got.memory, got.work), (30, 1 << 20, 9));
        // Nothing set: the defaults.
        assert_eq!(
            Limits::default()
                .resolve(&Default::default(), none)
                .unwrap(),
            Bounds::default()
        );
        // A variable that is not a number, or a zero, is said.
        let bad = |v: &str| (v == "FDOC_MAX_WORK").then(|| "lots".to_string());
        let e = Limits::default()
            .resolve(&Default::default(), bad)
            .unwrap_err();
        assert!(e.contains("FDOC_MAX_WORK"), "{e}");
        let zero = crate::cli::LimitArgs {
            max_render_pixels: Some(0),
            ..Default::default()
        };
        let e = Limits::default().resolve(&zero, none).unwrap_err();
        assert!(e.starts_with("--max-render-pixels: "), "{e}");
        // A zero is said where it was set, the variable's and the config's.
        let zero = |v: &str| (v == "FDOC_MAX_PAGES").then(|| "0".to_string());
        let e = Limits::default()
            .resolve(&Default::default(), zero)
            .unwrap_err();
        assert!(e.starts_with("FDOC_MAX_PAGES: "), "{e}");
        let c: Config = toml::from_str("[limits]\nmax_memory = 0\n").unwrap();
        let e = c.limits.resolve(&Default::default(), none).unwrap_err();
        assert!(e.starts_with("[limits] max_memory: "), "{e}");
        // A flag set, its variable is not read, nor refused.
        let bad = |v: &str| (v == "FDOC_MAX_MEMORY").then(|| "lots".to_string());
        assert_eq!(c.limits.resolve(&flags, bad).unwrap().memory, 1 << 20);
        // A key the table does not know is set aside, to be said, and the
        // rest of the file read: a typo in a limit loses no other setting.
        let c: Config = toml::from_str(
            "[escalation]\nprovider = \"gemini\"\n[limits]\nmax_pagez = 3\nmax_pages = 4\n",
        )
        .unwrap();
        assert_eq!(c.limits.unknown().collect::<Vec<_>>(), ["max_pagez"]);
        assert_eq!(c.limits.max_pages, Some(4));
        assert_eq!(c.escalation.provider.as_deref(), Some("gemini"));
        assert_eq!(
            c.limits.warnings(),
            ["[limits] has no key \"max_pagez\"; it is ignored"]
        );
        // A variable set empty is unset: the config's value holds.
        let empty = |v: &str| (v == "FDOC_MAX_PAGES").then(|| " ".to_string());
        assert_eq!(
            c.limits.resolve(&Default::default(), empty).unwrap().pages,
            4
        );
    }

    #[test]
    fn a_limit_of_the_wrong_type_loses_that_limit_alone() {
        let c: Config = toml::from_str(
            "[escalation]\nprovider = \"gemini\"\n[limits]\nmax_memory = \"64\"\n\
             max_work = -1\nmax_pages = 2.5\nmax_render_pixels = 9\n",
        )
        .unwrap();
        assert_eq!(c.escalation.provider.as_deref(), Some("gemini"));
        let l = &c.limits;
        assert_eq!(
            (l.max_memory, l.max_work, l.max_pages, l.max_render_pixels),
            (None, None, None, Some(9))
        );
        assert_eq!(
            l.warnings(),
            [
                "[limits] max_memory = \"64\" is not a whole number; it is ignored",
                "[limits] max_pages = 2.5 is not a whole number; it is ignored",
                "[limits] max_work = -1 is not a whole number; it is ignored",
            ]
        );
        assert_eq!(
            l.resolve(&Default::default(), |_| None)
                .unwrap()
                .render_pixels,
            9
        );
        // A table that holds them right warns about nothing.
        let c: Config = toml::from_str("[limits]\nmax_pages = 4\n").unwrap();
        assert!(c.limits.warnings().is_empty());
    }
}
