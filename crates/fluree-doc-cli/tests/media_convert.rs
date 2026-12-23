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

/// `fdoc convert` of a fixture with the model's answers in `answers/`:
/// nothing else, no mode and nothing of OCR's, which a recording does not
/// build on.
fn convert(dir: &Path, file: &str, format: &str, extra: &[&str]) -> Output {
    let path = fixture(file);
    let mut args = vec![
        "convert",
        path.to_str().unwrap(),
        "-f",
        format,
        "--tier-results",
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

fn failed(out: &Output) -> String {
    assert!(!out.status.success());
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_recording_without_a_model_is_refused_saying_what_reads_it() {
    let dir = workdir("none", &[]);
    let path = fixture("tone.mp3");
    let err = failed(&fdoc(&dir, &["convert", path.to_str().unwrap()]));
    assert!(
        err.contains("no provider is set")
            && err.contains("fdoc config gemini")
            && err.contains("--tier-results"),
        "{err}"
    );
    // Asked for no call at all: said so, and what reads it instead.
    let err = failed(&fdoc(
        &dir,
        &["convert", path.to_str().unwrap(), "--no-escalate"],
    ));
    assert!(err.contains("--no-escalate calls none"), "{err}");
}

/// A config in `dir/home` naming Gemini, with `credentials` as its key
/// file's content (`None`: a key file that is not there).
fn configured(dir: &Path, credentials: Option<&str>) {
    let key = dir.join("home").join("key.json");
    if let Some(c) = credentials {
        std::fs::write(&key, c).unwrap();
    }
    std::fs::write(
        dir.join("home").join("config.toml"),
        format!(
            "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\ncredentials = {:?}\n",
            key.to_str().unwrap()
        ),
    )
    .unwrap();
}

#[test]
fn a_recording_is_sent_to_the_configured_model_in_mode_vlm_alone() {
    // No network here: a key file that holds no key is opened before any
    // request, and refused. That it is opened is what shows the recording
    // would be sent; every other mode stops before it.
    let dir = workdir("configured", &[]);
    configured(&dir, Some("{}"));
    let path = fixture("tone.wav");
    let path = path.to_str().unwrap();
    // On its own it builds on no OCR: the mode's assets are not asked for.
    let err = failed(&fdoc(&dir, &["convert", path, "--mode", "vlm"]));
    assert!(err.contains("key.json: no client_email"), "{err}");
    for (extra, mode) in [
        (&[][..], "deterministic"),
        (&["--mode", "deterministic"][..], "deterministic"),
        (&["--mode", "ocr"][..], "ocr"),
        (&["--describe-shots"][..], "deterministic"),
    ] {
        let mut args = vec!["convert", path];
        args.extend(extra);
        let err = failed(&fdoc(&dir, &args));
        assert!(!err.contains("client_email"), "{extra:?}: {err}");
        assert!(
            err.contains("a recording is read only with `--mode vlm`")
                && err.contains(&format!("mode {mode} sends nothing")),
            "{extra:?}: {err}"
        );
    }
    // A folder's recordings are refused one by one, and the run fails.
    let rec = dir.join("mixed");
    std::fs::create_dir_all(&rec).unwrap();
    std::fs::copy(fixture("tone.wav"), rec.join("memo.wav")).unwrap();
    std::fs::write(rec.join("notes.txt"), "Read as before.").unwrap();
    let out = fdoc(
        &dir,
        &["convert", "mixed", "--out-dir", "out", "-f", "text"],
    );
    let err = failed(&out);
    assert!(
        err.contains("`--mode vlm`") && !err.contains("client_email"),
        "{err}"
    );
    let notes = std::fs::read_to_string(dir.join("out").join("notes.txt")).unwrap();
    assert_eq!(notes.trim(), "Read as before.");
    // An e-mail's are said left out, with what reads them.
    std::fs::write(
        dir.join("mail.eml"),
        eml_with("voicemail.wav", &std::fs::read(path).unwrap()),
    )
    .unwrap();
    let out = fdoc(
        &dir,
        &[
            "convert",
            "mail.eml",
            "--attachments",
            "saved",
            "--parse-attachments",
        ],
    );
    stdout(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("voicemail.wav: a recording is read only with `--mode vlm`")
            && !err.contains("client_email"),
        "{err}"
    );
    // A provider set up with a key file that is not there says so.
    let dir = workdir("missing-key", &[]);
    configured(&dir, None);
    let err = failed(&fdoc(&dir, &["convert", path]));
    assert!(err.contains("credentials file is missing"), "{err}");
}

#[test]
fn a_directory_of_recordings_reads_its_answers_with_no_ocr_assets() {
    let answer =
        r#"{"turns": [{"speaker": "A", "start": "0:00.5", "end": "0:01.5", "text": "Hello."}]}"#;
    let dir = workdir("folder", &[("tone", answer)]);
    let rec = dir.join("recordings");
    std::fs::create_dir_all(&rec).unwrap();
    std::fs::copy(fixture("tone.flac"), rec.join("tone.flac")).unwrap();
    let out = fdoc(
        &dir,
        &[
            "convert",
            "recordings",
            "-f",
            "text",
            "--tier-results",
            "answers",
        ],
    );
    assert_eq!(stdout(&out).trim(), "A: Hello.");
    // With a document beside them that OCR may read, the mode's needs are
    // asked for as before.
    std::fs::write(rec.join("notes.pdf"), b"%PDF-1.4\n").unwrap();
    let err = failed(&fdoc(
        &dir,
        &["convert", "recordings", "--tier-results", "answers"],
    ));
    assert!(err.contains("OCR assets"), "{err}");
}

/// A message carrying `file` as an attachment named `name`.
fn eml_with(name: &str, file: &[u8]) -> Vec<u8> {
    let mut m = b"From: a@example.org\r\n\
To: b@example.org\r\n\
Subject: Voicemail\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"mix-41\"\r\n\
\r\n\
--mix-41\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
A message was left for you.\r\n\
--mix-41\r\n"
        .to_vec();
    m.extend(
        format!(
            "Content-Type: audio/wav; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\
             Content-Transfer-Encoding: binary\r\n\r\n"
        )
        .bytes(),
    );
    m.extend(file);
    m.extend(b"\r\n--mix-41--\r\n");
    m
}

#[test]
fn a_recording_attached_to_an_email_is_read_by_the_model_or_said_left_out() {
    let answer = r#"{"turns": [{"speaker": "Caller", "start": "0:00.2", "end": "0:01.8", "text": "Call me back."}]}"#;
    let dir = workdir("email", &[("voicemail", answer)]);
    std::fs::write(
        dir.join("mail.eml"),
        eml_with(
            "voicemail.wav",
            &std::fs::read(fixture("tone.wav")).unwrap(),
        ),
    )
    .unwrap();
    // The message is not a recording: the run builds on OCR as any other
    // does, and words from files stand for its assets.
    let out = fdoc(
        &dir,
        &[
            "convert",
            "mail.eml",
            "-f",
            "text",
            "--attachments",
            "saved",
            "--parse-attachments",
            "--tier-results",
            "answers",
            "--ocr-words",
            "answers",
        ],
    );
    let text = stdout(&out);
    assert!(text.contains("A message was left for you."), "{text}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("1 of 1 attached file(s) converted"), "{err}");
    let converted: Vec<_> = std::fs::read_dir(dir.join("saved").join("mail"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect();
    assert_eq!(converted.len(), 1, "{converted:?}");
    let heard = std::fs::read_to_string(&converted[0]).unwrap();
    assert_eq!(heard.trim(), "Caller: Call me back.");

    // No model: the message is converted, the recording said left out,
    // with why, and the run succeeds.
    let out = fdoc(
        &dir,
        &[
            "convert",
            "mail.eml",
            "-f",
            "text",
            "--attachments",
            "unread",
            "--parse-attachments",
        ],
    );
    let text = stdout(&out);
    assert!(text.contains("A message was left for you."), "{text}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("0 of 1 attached file(s) converted")
            && err.contains("voicemail.wav: a recording is read with `--mode vlm`"),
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
