//! `--mode deterministic|ocr|vlm`, run through the binary: what each input
//! resolves to, that a mode whose needs are not met stops the run (exit 2)
//! and names what to set, and that a config written before modes reads
//! deterministic and says so. The resolution table itself is tested in
//! `mode.rs`; these check the commands reach it and act on its answer.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn document() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/corpus/jp_stat.pdf")
}

/// A working directory of its own, with `config` (if any) as its
/// `.fdoc/config.toml`, an empty per-user config home, and an empty
/// directory to stand in for word or reading files.
fn workdir(name: &str, config: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fdoc-modes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    if let Some(config) = config {
        std::fs::create_dir_all(dir.join(".fdoc")).unwrap();
        std::fs::write(dir.join(".fdoc/config.toml"), config).unwrap();
    }
    dir
}

fn fdoc(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fdoc"));
    cmd.current_dir(dir)
        .args(args)
        .env("FDOC_HOME", dir.join("home"));
    // Every variable that takes part in choosing the mode, so a developer's
    // shell cannot change what is resolved.
    for var in [
        "FDOC_MODE",
        "FDOC_OCR",
        "FDOC_OCR_MODELS",
        "FDOC_OCR_WORDS",
        "FDOC_TIER_RESULTS",
        "FDOC_VLM_ANCHORS",
        "FDOC_STRUCTURE_RESULTS",
    ] {
        cmd.env_remove(var);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("run fdoc")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// `fdoc convert <document> args…` to stdout as Markdown.
fn convert(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let doc = document();
    let mut all = vec!["convert", doc.to_str().unwrap(), "-f", "md"];
    all.extend_from_slice(args);
    fdoc(dir, &all, env)
}

#[test]
fn deterministic_is_the_default_and_reads_as_the_flags_that_asked_for_it() {
    let dir = workdir("default", None);
    let none = convert(&dir, &["-v"], &[]);
    assert!(none.status.success(), "{}", stderr(&none));
    assert!(!none.stdout.is_empty(), "no output on stdout");
    assert!(
        stderr(&none).contains("mode: deterministic (from the default)"),
        "{}",
        stderr(&none)
    );
    for args in [
        &["--mode", "deterministic"][..],
        &["--no-escalate"][..],
        &["--mode", "ocr", "--no-escalate", "--ocr-words", "empty"][..],
    ] {
        let out = convert(&dir, args, &[]);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        if args.len() < 3 {
            assert_eq!(out.stdout, none.stdout, "{args:?}");
        }
    }
    let env = convert(&dir, &["-v"], &[("FDOC_MODE", "deterministic")]);
    assert!(
        stderr(&env).contains("mode: deterministic (from FDOC_MODE)"),
        "{}",
        stderr(&env)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_mode_whose_needs_are_not_met_stops_the_run_and_names_what_to_set() {
    let dir = workdir("unmet", None);
    /// The arguments, the environment set, and the message the run stops on.
    type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)], &'a str);
    let cases: &[Case] = &[
        (
            &["--mode", "ocr"],
            &[],
            "mode ocr (from --mode) needs the OCR assets",
        ),
        (
            &["--mode", "vlm", "--ocr-words", "empty"],
            &[],
            "mode vlm (from --mode) needs a model reader",
        ),
        (
            &["--mode", "vlm"],
            &[],
            "mode vlm (from --mode) builds on ocr, which needs the OCR assets",
        ),
        (
            &["--tier-results", "empty"],
            &[],
            "mode vlm (from --tier-results, which needs it) builds on ocr",
        ),
        (
            &[],
            &[("FDOC_MODE", "ocr")],
            "mode ocr (from FDOC_MODE) needs the OCR assets",
        ),
        (
            &[],
            &[("FDOC_MODE", "fast")],
            "FDOC_MODE: \"fast\" is not a mode: deterministic, ocr or vlm",
        ),
        (
            &["--mode", "vlm", "--no-escalate"],
            &[],
            "--no-escalate and --mode vlm contradict each other",
        ),
        (
            &["--mode", "deterministic", "--ocr-words", "empty"],
            &[],
            "--ocr-words needs --mode ocr or more",
        ),
        (
            &["--escalate", "--no-escalate"],
            &[],
            "the argument '--escalate' cannot be used with '--no-escalate'",
        ),
    ];
    for (args, env, says) in cases {
        let out = convert(&dir, args, env);
        assert_eq!(
            out.status.code(),
            Some(2),
            "{args:?} {env:?}: {}",
            stderr(&out)
        );
        assert!(out.stdout.is_empty(), "{args:?} {env:?} wrote output");
        assert!(
            stderr(&out).contains(says),
            "{args:?} {env:?}: {}",
            stderr(&out)
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_config_mode_is_used_and_a_flag_beats_it() {
    let dir = workdir("config", Some("mode = \"ocr\"\n"));
    let out = convert(&dir, &[], &[]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("mode ocr (from the config's `mode`) needs the OCR assets"),
        "{}",
        stderr(&out)
    );
    let flag = convert(&dir, &["--mode", "deterministic", "-v"], &[]);
    assert!(flag.status.success(), "{}", stderr(&flag));
    assert!(
        stderr(&flag).contains("mode: deterministic (from --mode)"),
        "{}",
        stderr(&flag)
    );
    let words = convert(&dir, &["--ocr-words", "empty", "-v"], &[]);
    assert!(words.status.success(), "{}", stderr(&words));
    assert!(
        stderr(&words).contains("mode: ocr (from the config's `mode`)"),
        "{}",
        stderr(&words)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_config_written_before_modes_reads_deterministic_and_says_so_once() {
    for (name, config, says) in [
        (
            "legacy-ocr",
            "[ocr]\nengine = \"oar-ocr\"\n".to_string(),
            "note: the config sets up OCR but no mode; reading deterministic. Set mode = \"ocr\"",
        ),
        (
            "legacy-vlm",
            String::new(),
            "note: the config sets up a model reader but no mode; reading deterministic. Set mode = \"vlm\"",
        ),
    ] {
        let dir = workdir(name, None);
        let config = if config.is_empty() {
            // A reader is configured when its key file exists; nothing here
            // reads it, because nothing here calls the model.
            let key = dir.join("key.json");
            std::fs::write(&key, "{}").unwrap();
            format!(
                "[escalation]\nprovider = \"gemini\"\n\n[escalation.gemini]\ncredentials = {:?}\n",
                key.to_str().unwrap()
            )
        } else {
            config
        };
        std::fs::create_dir_all(dir.join(".fdoc")).unwrap();
        std::fs::write(dir.join(".fdoc/config.toml"), config).unwrap();
        let plain = workdir(&format!("{name}-plain"), None);
        let want = convert(&plain, &[], &[]);
        assert!(!want.stdout.is_empty(), "{name}: no output on stdout");

        let out = convert(&dir, &[], &[]);
        assert!(out.status.success(), "{name}: {}", stderr(&out));
        assert_eq!(out.stdout, want.stdout, "{name}: not deterministic");
        assert_eq!(stderr(&out).matches(says).count(), 1, "{name}: {}", stderr(&out));

        let quiet = convert(&dir, &["--quiet"], &[]);
        assert!(!stderr(&quiet).contains("note:"), "{name}: {}", stderr(&quiet));
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&plain).unwrap();
    }
}

#[test]
fn config_show_and_triage_say_the_mode_and_where_it_came_from() {
    let dir = workdir("show", None);
    let show = fdoc(&dir, &["config", "show"], &[]);
    let text = String::from_utf8_lossy(&show.stdout);
    assert!(
        text.contains("mode     deterministic   (from the default)"),
        "{text}"
    );
    let show = fdoc(&dir, &["config", "show"], &[("FDOC_MODE", "ocr")]);
    let text = String::from_utf8_lossy(&show.stdout);
    assert!(
        text.contains("mode     not usable: mode ocr (from FDOC_MODE) needs the OCR assets"),
        "{text}"
    );

    let doc = document();
    let triage = fdoc(&dir, &["triage", doc.to_str().unwrap()], &[]);
    assert!(triage.status.success(), "{}", stderr(&triage));
    assert!(
        stderr(&triage).contains("mode: deterministic (from the default)"),
        "{}",
        stderr(&triage)
    );
    // No config at all: nothing was set up, so no legacy note.
    assert!(
        !stderr(&triage).contains("the config sets up"),
        "{}",
        stderr(&triage)
    );
    let crops = dir.join("crops");
    let routed = fdoc(
        &dir,
        &[
            "dev",
            "render-routed",
            doc.to_str().unwrap(),
            crops.to_str().unwrap(),
        ],
        &[],
    );
    assert!(
        !stderr(&routed).contains("the config sets up"),
        "{}",
        stderr(&routed)
    );
    let triage = fdoc(
        &dir,
        &["triage", doc.to_str().unwrap(), "--mode", "vlm"],
        &[],
    );
    assert!(triage.status.success(), "{}", stderr(&triage));
    assert!(
        stderr(&triage).contains("mode: vlm (from --mode)"),
        "{}",
        stderr(&triage)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_mode_name_is_read_alike_from_the_flag_the_variable_and_the_config() {
    // Any case, from any of the three.
    let dir = workdir("names", None);
    let flag = convert(&dir, &["--mode", "OCR", "--ocr-words", "empty", "-v"], &[]);
    assert!(flag.status.success(), "{}", stderr(&flag));
    assert!(
        stderr(&flag).contains("mode: ocr (from --mode)"),
        "{}",
        stderr(&flag)
    );
    let env = convert(
        &dir,
        &["--ocr-words", "empty", "-v"],
        &[("FDOC_MODE", " Ocr ")],
    );
    assert!(env.status.success(), "{}", stderr(&env));
    assert!(
        stderr(&env).contains("mode: ocr (from FDOC_MODE)"),
        "{}",
        stderr(&env)
    );
    std::fs::remove_dir_all(&dir).unwrap();
    let dir = workdir("names-config", Some("mode = \"OCR\"\n"));
    let config = convert(&dir, &["--ocr-words", "empty", "-v"], &[]);
    assert!(config.status.success(), "{}", stderr(&config));
    assert!(
        stderr(&config).contains("mode: ocr (from the config's `mode`)"),
        "{}",
        stderr(&config)
    );
    std::fs::remove_dir_all(&dir).unwrap();

    // A name none of them knows stops the run, naming the three, wherever
    // it was given: never a quieter run in the default mode.
    let refused = "\"fast\" is not a mode: deterministic, ocr or vlm";
    let dir = workdir("bad-flag", None);
    let out = convert(&dir, &["--mode", "fast"], &[]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains(refused), "{}", stderr(&out));
    std::fs::remove_dir_all(&dir).unwrap();
    let dir = workdir("bad-config", Some("mode = \"fast\"\n"));
    let doc = document();
    for args in [
        &["convert", doc.to_str().unwrap(), "-f", "md"][..],
        &["triage", doc.to_str().unwrap()][..],
        &["md", doc.to_str().unwrap()][..],
    ] {
        let out = fdoc(&dir, args, &[]);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
        assert!(out.stdout.is_empty(), "{args:?} wrote output");
        assert!(stderr(&out).contains(refused), "{args:?}: {}", stderr(&out));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn config_set_refuses_a_value_the_config_would_not_load_with() {
    let dir = workdir("set", None);
    let file = dir.join("home/config.toml");
    let set = fdoc(&dir, &["config", "set", "mode", "ocr"], &[]);
    assert!(set.status.success(), "{}", stderr(&set));
    let before = std::fs::read_to_string(&file).unwrap();
    assert!(before.contains("mode = \"ocr\""), "{before}");
    let set = fdoc(&dir, &["config", "set", "mode", "fast"], &[]);
    assert_eq!(set.status.code(), Some(1), "{}", stderr(&set));
    assert!(stderr(&set).contains("is not a mode"), "{}", stderr(&set));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_compatibility_forms_read_deterministically_whatever_the_config_says() {
    let plain = workdir("compat-plain", None);
    let doc = document();
    let want = fdoc(&plain, &["md", doc.to_str().unwrap()], &[]);
    assert!(want.status.success(), "{}", stderr(&want));
    assert!(!want.stdout.is_empty());
    // `ocr` with no assets would stop the run; `fdoc md` reads as it does
    // with no config at all, and from `FDOC_MODE` too.
    let dir = workdir("compat", Some("mode = \"ocr\"\n"));
    for env in [&[][..], &[("FDOC_MODE", "vlm")][..]] {
        let out = fdoc(&dir, &["md", doc.to_str().unwrap()], env);
        assert!(out.status.success(), "{env:?}: {}", stderr(&out));
        assert_eq!(out.stdout, want.stdout, "{env:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_dir_all(&plain).unwrap();
}

/// A Letter page of prose with, under it, a capture of two lines of text
/// and no glyph over it: a raster region the model would read.
fn page_with_capture() -> Vec<u8> {
    let (w, h, gray) = common::capture();
    let body = "This memo summarises the account review and the record shown below";
    let mut ops: Vec<String> = (0..30)
        .map(|i| format!("BT /F1 10 Tf 56 {} Td ({body}) Tj ET", 760 - i * 14))
        .collect();
    ops.push("q 500 0 0 150 56 60 cm /I0 Do Q".to_string());
    let image = (
        "I0".to_string(),
        format!(
            "/Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {}",
            gray.len()
        ),
        gray,
    );
    common::pdf(
        &[(612.0, 792.0)],
        &ops.join("\n"),
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        &[image],
    )
}

#[test]
fn triage_counts_crops_only_in_the_mode_that_sends_them() {
    let dir = workdir("triage-crops", None);
    let doc = dir.join("memo.pdf");
    std::fs::write(&doc, page_with_capture()).unwrap();
    let doc = doc.to_str().unwrap();
    let vlm = fdoc(&dir, &["triage", doc, "--mode", "vlm"], &[]);
    assert!(vlm.status.success(), "{}", stderr(&vlm));
    let out = String::from_utf8_lossy(&vlm.stdout);
    assert!(out.contains("\tCROPS\t"), "{out}");
    assert!(out.contains("at most"), "{out}");
    for mode in ["deterministic", "ocr"] {
        let below = fdoc(&dir, &["triage", doc, "--mode", mode], &[]);
        assert!(below.status.success(), "{mode}: {}", stderr(&below));
        let out = String::from_utf8_lossy(&below.stdout);
        assert!(!out.contains("CROPS"), "{mode}: {out}");
        assert!(
            stderr(&below).contains(&format!("mode {mode} sends nothing to a model")),
            "{mode}: {}",
            stderr(&below)
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_engine_asked_for_on_the_command_line_beats_words_from_the_environment() {
    let dir = workdir("engine-flag", None);
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    // `--mode ocr --models` asks for the engine as `--ocr` does: the words
    // `FDOC_OCR_WORDS` names are not read. Whether the engine then opens is
    // the build's affair; the words are set aside first.
    let out = convert(
        &dir,
        &["--mode", "ocr", "--models", "assets", "-v"],
        &[("FDOC_OCR_WORDS", "empty")],
    );
    assert!(
        stderr(&out).contains("note: --models given, FDOC_OCR_WORDS ignored"),
        "{}",
        stderr(&out)
    );
    // Words from files given on the command line are read, and the warning
    // says why no engine ran rather than asking for the mode the run is in.
    let out = convert(
        &dir,
        &[
            "--mode",
            "ocr",
            "--ocr-words",
            "empty",
            "--models",
            "assets",
        ],
        &[],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stderr(&out).contains(
            "words read from files (--ocr-words or FDOC_OCR_WORDS) supply the text: no engine runs"
        ),
        "{}",
        stderr(&out)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
