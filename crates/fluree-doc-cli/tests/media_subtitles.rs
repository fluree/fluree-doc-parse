//! A recording's speech read from its subtitles through `fdoc convert`: a
//! text track of its container, a subtitle file beside it or named with
//! `--subtitles`, chosen by `--transcript`; no model called, unless the
//! picture is asked for too.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fluree-doc-media/tests/fixtures")
        .join(name)
}

/// A working directory of its own, an empty config home (no model), and
/// `answers` as `<stem>_media.json` files in `answers/`.
fn workdir(name: &str, answers: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fdoc-subs-{}-{name}", std::process::id()));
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

fn ok(out: &Output) -> (String, String) {
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    (String::from_utf8_lossy(&out.stdout).into_owned(), err)
}

fn failed(out: &Output) -> String {
    assert!(
        !out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn convert(dir: &Path, file: &Path, extra: &[&str]) -> Output {
    let mut args = vec!["convert", file.to_str().unwrap()];
    args.extend(extra);
    fdoc(dir, &args)
}

#[test]
fn a_track_in_the_speech_s_language_is_read_with_no_model() {
    let dir = workdir("track", &[]);
    let (text, err) = ok(&convert(&dir, &fixture("subs.mkv"), &["-f", "text"]));
    // The English SubRip track: the ASS one is for the hard of hearing,
    // the German forced, the French another language.
    assert_eq!(text.trim(), "Good morning.\n\nMorning.\n\nReady?", "{err}");
    assert!(
        err.contains("its speech is read from its subtitle track 3 (SubRip, eng, \"English\")"),
        "{err}"
    );
    let (doco, _) = ok(&convert(&dir, &fixture("subs.mkv"), &["-f", "doco", "-q"]));
    for needle in [
        "doc:subtitleReadings",
        "\"track\": 3",
        "\"format\": \"SubRip\"",
        "doc:startMs",
    ] {
        assert!(doco.contains(needle), "{needle}: {doco}");
    }
    assert!(!doco.contains("doc:transcriptionReadings"), "{doco}");
    let (json, _) = ok(&convert(&dir, &fixture("subs.mkv"), &["-f", "json", "-q"]));
    assert!(json.contains("\"subtitles\""), "{json}");
    // `-v` says why each other track was not taken.
    let (_, err) = ok(&convert(&dir, &fixture("subs.mkv"), &["-f", "text", "-v"]));
    for needle in [
        "the speech's language: eng",
        "subtitle track 3 (SubRip, eng, \"English\"): chosen",
        "track 4 (ASS, en-GB, default, for the hard of hearing): usable",
        "track 5 (WebVTT, deu, forced): forced",
        "track 6 (ASS, fre): not in the language of the speech",
    ] {
        assert!(err.contains(needle), "{needle}: {err}");
    }
}

#[test]
fn transcript_says_where_the_speech_is_taken_from() {
    let dir = workdir("from", &[]);
    // The model asked for, and none configured: refused, subtitles or not.
    let err = failed(&convert(
        &dir,
        &fixture("subs.mkv"),
        &["--transcript", "model"],
    ));
    assert!(err.contains("multimodal model"), "{err}");
    // No track the rule takes (its speech's language not declared, the
    // track not the default): the model reads it.
    let err = failed(&convert(&dir, &fixture("subs.webm"), &[]));
    assert!(err.contains("multimodal model"), "{err}");
    // Subtitles asked for: a track whatever the rule says.
    let (text, _) = ok(&convert(
        &dir,
        &fixture("subs.webm"),
        &["--transcript", "subtitles", "-f", "text"],
    ));
    // One voice, its cues close: one turn, as a caption file's.
    assert_eq!(text.trim(), "Good morning. Morning, ready?");
    // And none there: said so.
    let err = failed(&convert(
        &dir,
        &fixture("bars.mp4"),
        &["--transcript", "subtitles"],
    ));
    assert!(err.contains("holds no subtitles read here"), "{err}");
}

#[test]
fn a_subtitle_file_given_or_beside_the_recording_is_read() {
    let dir = workdir("file", &[]);
    let vtt = fixture("subtitles/speech.vtt");
    let (text, err) = ok(&convert(
        &dir,
        &fixture("subs.webm"),
        &["--subtitles", vtt.to_str().unwrap(), "-f", "text"],
    ));
    assert_eq!(
        text.trim(),
        "Ada Park: Good morning.\n\nBen Ode: Morning, ready?",
        "{err}"
    );
    assert!(err.contains("speech.vtt, given with --subtitles"), "{err}");
    let err = failed(&convert(
        &dir,
        &fixture("subs.webm"),
        &[
            "--subtitles",
            vtt.to_str().unwrap(),
            "--transcript",
            "model",
        ],
    ));
    assert!(err.contains("--subtitles"), "{err}");
    // Beside it, named for it with a language: read, the speech's
    // language not declared and that file the one named so.
    let rec = dir.join("talks");
    std::fs::create_dir_all(&rec).unwrap();
    std::fs::copy(fixture("subs.webm"), rec.join("talk.webm")).unwrap();
    std::fs::copy(fixture("subtitles/speech.srt"), rec.join("talk.en.srt")).unwrap();
    let (text, err) = ok(&convert(&dir, &rec.join("talk.webm"), &["-f", "doco"]));
    assert!(err.contains("talk.en.srt, beside it"), "{err}");
    assert!(text.contains("\"file\": \"talk.en.srt\""), "{text}");
    // Converting the directory reads it with its recording, not alone.
    let (text, err) = ok(&fdoc(&dir, &["convert", "talks", "-f", "text"]));
    assert!(err.contains("is read as the subtitles of"), "{err}");
    // Read as its track would be: a dash opening a line is another voice,
    // where `fdoc convert talk.en.srt` alone keeps it as written.
    assert_eq!(text.trim(), "Good morning.\n\nMorning.\n\nReady?", "{err}");
    // A forced file is not the speech.
    std::fs::rename(rec.join("talk.en.srt"), rec.join("talk.en.forced.srt")).unwrap();
    let err = failed(&convert(&dir, &rec.join("talk.webm"), &[]));
    assert!(err.contains("multimodal model"), "{err}");
}

#[test]
fn on_screen_asks_the_model_for_the_picture_alone() {
    let answer = r#"{
      "turns": [{"speaker": "A", "start": "0:00.1", "end": "0:00.9", "text": "Not asked."}],
      "on_screen": [{"start": "0:00.000", "end": "0:00.150", "text": "WELCOME"},
                    {"start": "0:01.000", "end": "0:01.900", "text": "AGENDA"}]
    }"#;
    let dir = workdir("screen", &[("subs", answer)]);
    let (text, err) = ok(&convert(
        &dir,
        &fixture("subs.mp4"),
        &["--on-screen", "--tier-results", "answers", "-f", "text"],
    ));
    // The speech from the English track, what is shown from the model, on
    // one timeline; the turns the model gave all the same not taken.
    assert_eq!(
        text.trim(),
        "WELCOME\n\nGood morning.\n\nAGENDA\n\nMorning.\n\nReady?",
        "{err}"
    );
    assert!(err.contains("NotAsked"), "{err}");
    let (doco, _) = ok(&convert(
        &dir,
        &fixture("subs.mp4"),
        &[
            "--on-screen",
            "--tier-results",
            "answers",
            "-f",
            "doco",
            "-q",
        ],
    ));
    for needle in [
        "screen-video-v1",
        "doc:subtitleReadings",
        "doc:transcriptionReadings",
    ] {
        assert!(doco.contains(needle), "{needle}: {doco}");
    }
}
