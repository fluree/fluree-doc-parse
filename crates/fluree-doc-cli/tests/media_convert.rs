//! Audio and video through `fdoc convert`: the model's answer given with
//! `--tier-results` as `<stem>_media.json` (the same answer the configured
//! model would return), placed on one timeline and written in every
//! format; a recording with no model to read it refused with what to set.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fluree-doc-media/tests/fixtures")
        .join(name)
}

/// A working directory of its own, an empty config home, and `answers`
/// as `<stem>_media.json` files in `answers/`.
fn workdir(name: &str, answers: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fdoc-media-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("home")).unwrap();
    std::fs::create_dir_all(dir.join("answers")).unwrap();
    for (stem, answer) in answers {
        std::fs::write(
            dir.join("answers").join(format!("{stem}_media.json")),
            answer,
        )
        .unwrap();
    }
    dir
}

fn fdoc(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fdoc"));
    cmd.current_dir(dir)
        .args(args)
        .env("FDOC_HOME", dir.join("home"));
    for var in [
        "FDOC_MODE",
        "FDOC_OCR",
        "FDOC_OCR_MODELS",
        "FDOC_OCR_WORDS",
        "FDOC_TIER_RESULTS",
        "FDOC_VLM_ANCHORS",
    ] {
        cmd.env_remove(var);
    }
    cmd.output().expect("run fdoc")
}

fn stdout(out: &Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

const VIDEO_ANSWER: &str = r#"{
  "turns": [
    {"speaker": "Speaker 1", "start": "00:00.200", "end": "00:01.100", "text": "Here are the bars."},
    {"speaker": "Speaker 2", "start": "00:01.000", "end": "00:01.900", "text": "Thank you."}
  ],
  "on_screen": [{"start": "00:00.000", "end": "00:02.000", "text": "TEST PATTERN"}],
  "shots": [{"start": "00:00.000", "end": "00:02.000", "description": "Colour bars with a moving counter."}]
}"#;

fn convert(dir: &Path, file: &str, format: &str, extra: &[&str]) -> Output {
    let path = fixture(file);
    // `--tier-results` is the vlm mode's, which builds on OCR: no words
    // are read from `answers/`, it only stands for the OCR assets.
    let mut args = vec![
        "convert",
        path.to_str().unwrap(),
        "-f",
        format,
        "--tier-results",
        "answers",
        "--ocr-words",
        "answers",
    ];
    args.extend(extra);
    fdoc(dir, &args)
}

#[test]
fn a_video_is_written_in_every_format_its_speech_and_text_shown_on_one_timeline() {
    let dir = workdir("every", &[("bars", VIDEO_ANSWER)]);
    let text = stdout(&convert(&dir, "bars.mp4", "text", &[]));
    let on_screen = text.find("TEST PATTERN").expect(&text);
    let first = text.find("Speaker 1: Here are the bars.").expect(&text);
    let second = text.find("Speaker 2: Thank you.").expect(&text);
    assert!(on_screen < first && first < second, "{text}");
    // Shots were not asked for: none is placed.
    assert!(!text.contains("Colour bars"), "{text}");

    let doco = stdout(&convert(&dir, "bars.mp4", "doco", &[]));
    for needle in [
        "doc:startMs",
        "doc:onScreen",
        "doc:speaker",
        "doc:transcriptionReadings",
        "duration_ms",
        "transcribe-video-v1",
        "video/mp4",
        "NotAsked",
    ] {
        assert!(doco.contains(needle), "{needle}: {doco}");
    }
    for format in ["md", "json", "xhtml"] {
        let out = stdout(&convert(&dir, "bars.mp4", format, &[]));
        assert!(out.contains("Thank you."), "{format}: {out}");
    }
    // What the writers make of it reads back as what was placed.
    let conform = stdout(&convert(&dir, "bars.mp4", "conform", &["--describe-shots"]));
    assert_eq!(conform.trim(), "[]");
}

#[test]
fn shots_are_described_only_on_request() {
    let dir = workdir("shots", &[("bars", VIDEO_ANSWER)]);
    let doco = stdout(&convert(&dir, "bars.mp4", "doco", &["--describe-shots"]));
    assert!(doco.contains("doc:Description"), "{doco}");
    assert!(
        doco.contains("Colour bars with a moving counter."),
        "{doco}"
    );
    assert!(doco.contains("transcribe-video-shots-v1"), "{doco}");
    let out = convert(&dir, "bars.mp4", "md", &[]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("NotAsked"));
}

#[test]
fn an_audio_file_is_a_transcript() {
    let answer = r#"{"turns": [{"speaker": "Ada Park", "start": "0:00.5", "end": "0:01.5", "text": "A tone, then silence."}]}"#;
    let dir = workdir("audio", &[("tone", answer)]);
    for file in ["tone.mp3", "tone.wav", "tone.opus", "tone.m4a"] {
        let text = stdout(&convert(&dir, file, "text", &[]));
        assert_eq!(text.trim(), "Ada Park: A tone, then silence.", "{file}");
    }
}

#[test]
fn a_recording_without_a_model_is_refused_saying_what_reads_it() {
    let dir = workdir("none", &[]);
    let path = fixture("tone.mp3");
    let out = fdoc(&dir, &["convert", path.to_str().unwrap()]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("--mode vlm") && err.contains("gemini"),
        "{err}"
    );
}

#[test]
fn an_answer_that_is_no_reading_fails_the_conversion() {
    let dir = workdir("garbage", &[("tone", "I could not listen to this file.")]);
    let out = convert(&dir, "tone.wav", "md", &[]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no reading"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_file_named_as_a_recording_and_holding_none_says_so() {
    let dir = workdir("named", &[]);
    std::fs::write(dir.join("talk.mp3"), b"just some words").unwrap();
    let out = fdoc(&dir, &["convert", "talk.mp3"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not an audio or video file"));
}
