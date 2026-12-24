//! `fdoc config` — inspect and set the deep reader's settings.

use crate::cli::ConfigCommands;
use crate::config::{self, Value};
use std::path::PathBuf;

pub(crate) fn run(command: ConfigCommands) -> i32 {
    match command {
        ConfigCommands::Path => path(),
        ConfigCommands::Show => show(),
        ConfigCommands::Init { global } => init(global),
        ConfigCommands::Set { key, value } => set(&key, &value),
        ConfigCommands::Gemini {
            credentials: Some(credentials),
            project,
            model,
            ..
        } => gemini(credentials, project, model),
        ConfigCommands::Gemini {
            api_key_file: Some(key),
            model,
            ..
        } => gemini_api(key, model),
        // clap requires one of the two.
        ConfigCommands::Gemini { .. } => {
            say!("error: give --credentials (Vertex AI) or --api-key-file (the Gemini API)");
            2
        }
    }
}

fn path() -> i32 {
    match config::load() {
        Ok(l) => {
            show!("{}", l.path.display());
            if !l.exists {
                say!("note: no file there yet — `fdoc config init` writes one");
            }
            0
        }
        Err(e) => {
            say!("error: {e}");
            1
        }
    }
}

fn show() -> i32 {
    let l = match config::load() {
        Ok(l) => l,
        Err(e) => {
            say!("error: {e}");
            return 1;
        }
    };
    show!(
        "config   {}{}",
        l.path.display(),
        if l.exists { "" } else { "  (not written yet)" }
    );
    // The mode a `convert` with no flags would read in, decided as it
    // decides it, and where from.
    let mut tiers = crate::commands::common::TierConfig::from_env();
    match tiers.resolve_mode(&Default::default(), false, true) {
        Ok(r) => show!("mode     {}   (from {})", r.mode, r.source),
        Err(e) => show!("mode     not usable: {e}"),
    }
    let e = &l.config.escalation;
    show!("provider {}", e.provider.as_deref().unwrap_or("(unset)"));
    show!("model    {}", l.config.model());
    show!("workers  {}", e.concurrency);
    show!(
        "columns  {}   (escalate pages whose panels a projection cannot see)",
        e.on_column_doubt
    );
    // The path, not the key. A credential file is a secret and printing its
    // location is the useful half.
    let path = |p: &Option<PathBuf>| {
        p.as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "(unset)".into())
    };
    show!(
        "gemini   credentials {}   (Vertex AI)",
        path(&e.gemini.credentials)
    );
    if let Some(p) = &e.gemini.project {
        show!("         project {p}");
    }
    show!(
        "         api_key_file {}   (the Gemini API)",
        path(&e.gemini.api_key_file)
    );
    if let Ok(auth) = l.config.gemini_auth() {
        let from = match &auth {
            config::GeminiAuth::ApiKeyEnv => format!(", its key from {}", config::API_KEY_ENV),
            _ => String::new(),
        };
        show!("         calls {}{from}", auth.service());
    }
    if let Some(why) = l.config.media.not_taken() {
        say!("note: {why}");
    }
    match l.config.media.ffmpeg() {
        Ok(f) => show!("ffmpeg   {}   ({})", f.path().display(), f.version()),
        Err(e) => show!("ffmpeg   {e}"),
    }
    // What a document may take, the environment over the file; what of
    // the file's `[limits]` is not taken, said as every command says it.
    for w in l.config.limits.warnings() {
        say!("warning: {}: {w}", l.path.display());
    }
    match l
        .config
        .limits
        .resolve(&crate::cli::LimitArgs::default(), |v| std::env::var(v).ok())
    {
        Ok(m) => show!(
            "limits   {} MiB of memory, {} steps, {} pages, {} pixels a render",
            m.memory >> 20,
            m.work,
            m.pages,
            m.render_pixels
        ),
        Err(e) => show!("limits   {e}"),
    }
    let w = &l.config.whisper;
    show!(
        "whisper  model {}   vad {}   language {}{}",
        path(&w.model),
        path(&w.vad),
        w.language.as_deref().unwrap_or("auto"),
        if cfg!(feature = "whisper") {
            ""
        } else {
            "   (this build has no Whisper engine)"
        }
    );
    show!(
        "transcribe {}",
        l.config.transcribe.as_deref().unwrap_or(
            "(unset: the model in mode vlm where one is configured, else Whisper where its model is set)"
        )
    );
    show!();
    match l.config.missing() {
        None => show!("the model reader is ready: mode vlm uses it"),
        Some(why) => show!("no model reader: {why}"),
    }
    0
}

fn init(global: bool) -> i32 {
    let dir = if global {
        config::default_path()
    } else {
        match std::env::current_dir() {
            Ok(d) => d.join(config::FDOC_DIR),
            Err(e) => {
                say!("error: {e}");
                return 1;
            }
        }
    };
    let path = dir.join(config::CONFIG_FILE);
    if path.exists() {
        say!("error: {} already exists", path.display());
        return 1;
    }
    // Writing through `set` would drop the template's comments, which are the
    // point of `init` — the file is documentation as much as configuration.
    if let Err(e) = std::fs::create_dir_all(&dir) {
        say!("error: {}: {e}", dir.display());
        return 1;
    }
    if let Err(e) = std::fs::write(&path, config::TEMPLATE) {
        say!("error: {}: {e}", path.display());
        return 1;
    }
    restrict(&path);
    show!("wrote {}", path.display());
    show!(
        "next: fdoc config gemini --credentials <service-account.json>, or --api-key-file <file>"
    );
    0
}

fn restrict(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        if let Some(d) = path.parent() {
            let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Where `key` is written: the config in effect, but for the program to
/// run, which is read from the user's own alone.
fn target_path(key: &str) -> Result<PathBuf, String> {
    if key == "media.ffmpeg" {
        return config::user_file().ok_or_else(|| {
            "media.ffmpeg is read from your own config, and there is no home directory to \
             keep it in: set FDOC_HOME"
                .into()
        });
    }
    let l = config::load()?;
    Ok(l.path)
}

fn set(key: &str, value: &str) -> i32 {
    let path = match target_path(key) {
        Ok(p) => p,
        Err(e) => {
            say!("error: {e}");
            return 1;
        }
    };
    if let Err(e) = config::set(&path, key, Value::parse(value)) {
        say!("error: {e}");
        return 1;
    }
    show!("{key} = {value}   ({})", path.display());
    0
}

/// The guided setup: point at a service-account key and the reader is on.
fn gemini(credentials: PathBuf, project: Option<String>, model: Option<String>) -> i32 {
    // Resolve before storing. A relative path in a config file resolves
    // against whatever directory the next run happens to start in, which is
    // a credential that works until someone changes directory.
    let credentials = match credentials.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            say!("error: {}: {e}", credentials.display());
            return 1;
        }
    };
    // Read it now, so a wrong file is caught here rather than mid-batch.
    let text = match std::fs::read_to_string(&credentials) {
        Ok(t) => t,
        Err(e) => {
            say!("error: {}: {e}", credentials.display());
            return 1;
        }
    };
    let key: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            say!("error: {} is not JSON: {e}", credentials.display());
            return 1;
        }
    };
    for field in ["client_email", "private_key", "project_id"] {
        if key.get(field).and_then(serde_json::Value::as_str).is_none() {
            say!(
                "error: {} has no {field} — this does not look like a service-account key",
                credentials.display()
            );
            say!("       create one under IAM > Service Accounts > Keys, with the Vertex AI User role");
            return 1;
        }
    }
    let path = match target_path("escalation") {
        Ok(p) => p,
        Err(e) => {
            say!("error: {e}");
            return 1;
        }
    };
    let write = |k: &str, v: Value| -> Result<(), String> { config::set(&path, k, v) };
    let result = (|| -> Result<(), String> {
        // One service: a file left naming both is one no run would load.
        config::remove(&path, "escalation.gemini.api_key_file")?;
        write("mode", Value::Str("vlm".into()))?;
        write("escalation.provider", Value::Str("gemini".into()))?;
        write(
            "escalation.gemini.credentials",
            Value::Str(credentials.display().to_string()),
        )?;
        if let Some(p) = &project {
            write("escalation.gemini.project", Value::Str(p.clone()))?;
        }
        if let Some(m) = &model {
            write("escalation.model", Value::Str(m.clone()))?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        say!("error: {e}");
        return 1;
    }
    let project = project.or_else(|| {
        key.get("project_id")
            .and_then(serde_json::Value::as_str)
            .map(String::from)
    });
    show!("escalation configured in {}", path.display());
    show!(
        "  provider gemini on Vertex AI, model {}, project {}",
        model.as_deref().unwrap_or(config::DEFAULT_MODEL),
        project.as_deref().unwrap_or("(from the key)")
    );
    configured_next();
    0
}

/// The guided setup for the Gemini API: point at a file holding an API key
/// and the reader is on. The config names the file, never the key.
fn gemini_api(key_file: PathBuf, model: Option<String>) -> i32 {
    // Absolute, as a service account's key is stored.
    let key_file = match key_file.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            say!("error: {}: {e}", key_file.display());
            return 1;
        }
    };
    // Read it now, so a wrong file is caught here rather than mid-batch;
    // what it holds is never printed.
    let text = match std::fs::read_to_string(&key_file) {
        Ok(t) => t,
        Err(e) => {
            say!("error: {}: {e}", key_file.display());
            return 1;
        }
    };
    let key = text.trim();
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        say!(
            "error: {} does not hold an API key alone on one line",
            key_file.display()
        );
        say!(
            "       create one in Google AI Studio, under API keys, and save it alone in the file"
        );
        return 1;
    }
    if key.starts_with('{') {
        say!(
            "error: {} looks like a JSON key: give a service account's key as --credentials",
            key_file.display()
        );
        return 1;
    }
    warn_if_shared(&key_file);
    let path = match target_path("escalation") {
        Ok(p) => p,
        Err(e) => {
            say!("error: {e}");
            return 1;
        }
    };
    let write = |k: &str, v: Value| -> Result<(), String> { config::set(&path, k, v) };
    let result = (|| -> Result<(), String> {
        // One service: a file left naming both is one no run would load.
        config::remove(&path, "escalation.gemini.credentials")?;
        config::remove(&path, "escalation.gemini.project")?;
        write("mode", Value::Str("vlm".into()))?;
        write("escalation.provider", Value::Str("gemini".into()))?;
        write(
            "escalation.gemini.api_key_file",
            Value::Str(key_file.display().to_string()),
        )?;
        if let Some(m) = &model {
            write("escalation.model", Value::Str(m.clone()))?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        say!("error: {e}");
        return 1;
    }
    show!("escalation configured in {}", path.display());
    show!(
        "  provider gemini on the Gemini API, model {}, key from {}",
        model.as_deref().unwrap_or(config::DEFAULT_MODEL),
        key_file.display()
    );
    configured_next();
    0
}

/// Say that a key file others on the machine can read is a key they hold.
fn warn_if_shared(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = std::fs::metadata(path) {
            if m.permissions().mode() & 0o077 != 0 {
                say!(
                    "warning: {} is readable by others on this machine: `chmod 600` it",
                    path.display()
                );
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// What the guided setups say once the reader is on.
fn configured_next() {
    show!("  mode = \"vlm\": `fdoc convert <pdf>` sends a model what OCR cannot read");
    let assets = crate::config::load()
        .ok()
        .is_some_and(|l| crate::commands::ocr::models_dir(None, &l.config.ocr).is_some());
    if !assets {
        show!();
        show!("vlm builds on ocr, which needs the OCR assets: set ocr.models (or FDOC_OCR_MODELS)");
    }
    show!("`--no-escalate` or `--mode ocr` turns the model off for one run; `fdoc triage <pdf>` shows what would go.");
}
