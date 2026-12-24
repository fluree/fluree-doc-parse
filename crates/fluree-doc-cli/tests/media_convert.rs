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

/// Whether ffmpeg is installed. Without one a test that needs it says it
/// skips; `FDOC_TEST_FFMPEG=required`, which CI sets, has it fail instead.
fn ffmpeg() -> bool {
    match fluree_doc_ffmpeg::Ffmpeg::find(None, Default::default()) {
        Ok(_) => true,
        Err(e) if std::env::var_os("FDOC_TEST_FFMPEG").is_some() => panic!("{e}"),
        Err(e) => {
            eprintln!("SKIPPED, nothing is tested: {e}");
            false
        }
    }
}

fn fdoc(dir: &Path, args: &[&str]) -> Output {
    run(dir, args, None)
}

/// [`fdoc`] on a machine where no ffmpeg is installed.
fn fdoc_without_ffmpeg(dir: &Path, args: &[&str]) -> Output {
    run(dir, args, Some("/no/such/ffmpeg"))
}

fn run(dir: &Path, args: &[&str], ffmpeg: Option<&str>) -> Output {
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
        "FDOC_FFMPEG",
        "FDOC_TRANSCRIBE",
        "FDOC_WHISPER_MODEL",
        "FDOC_WHISPER_VAD",
        "FDOC_WHISPER_LANGUAGE",
    ] {
        cmd.env_remove(var);
    }
    if let Some(ffmpeg) = ffmpeg {
        cmd.env("FDOC_FFMPEG", ffmpeg);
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
fn a_recording_cut_short_is_read_and_said_to_be() {
    let dir = workdir("short", &[("late", VIDEO_ANSWER)]);
    let data = std::fs::read(fixture("late.mkv")).unwrap();
    let file = dir.join("late.mkv");
    let file = file.to_str().unwrap();
    let args = ["convert", file, "-f", "text", "--tier-results", "answers"];
    for (bytes, short) in [(data.len() * 2 / 5, true), (data.len(), false)] {
        std::fs::write(file, &data[..bytes]).unwrap();
        let out = fdoc(&dir, &args);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(stdout(&out).contains("Here are the bars."));
        assert_eq!(said.contains("cut short: it states 4 s"), short, "{said}");
    }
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

/// Every way a recording is read asks the same question first: whole,
/// uploaded, in segments, in parts, its picture alone.
#[test]
fn no_way_of_reading_a_recording_sends_it_outside_mode_vlm() {
    let dir = workdir("ways", &[]);
    configured(&dir, Some("{}"));
    let long = silence("ways-long", 12 * 60);
    let path = |name: &str| fixture(name).to_str().unwrap().to_string();
    let ways: &[(String, &[&str])] = &[
        (path("seg.mp4"), &[]),
        (path("seg.mp4"), &["--split"]),
        (path("bars.webm"), &["--split=frames"]),
        (path("bars.webm"), &["--split", "--max-part-seconds", "1"]),
        (path("subs.mkv"), &["--transcript", "model"]),
        (path("subs.mkv"), &["--on-screen"]),
        (path("subs.mkv"), &["--describe-shots"]),
        (path("subs.mp4"), &["--on-screen", "--split"]),
        (path("tracks.mp4"), &["--audio-track", "1"]),
        // Past one inline request: in parts, or uploaded with an API key.
        (long.to_str().unwrap().to_string(), &[]),
    ];
    let run = |file: &str, extra: &[&str], mode: &str| {
        let mut args = vec!["convert", file, "-f", "text", "--mode", mode];
        args.extend(extra);
        failed(&fdoc(&dir, &args))
    };
    for (file, extra) in ways {
        // The key file is opened, before any request: it would be sent.
        let err = run(file, extra, "vlm");
        assert!(err.contains("no client_email"), "{file} {extra:?}: {err}");
        for mode in ["deterministic", "ocr"] {
            let err = run(file, extra, mode);
            // Its speech its subtitles', the text it shows is OCR's to read here.
            let why = match extra.contains(&"--on-screen") {
                true => "is read on this machine by OCR".to_string(),
                false => format!("mode {mode} sends nothing"),
            };
            assert!(
                err.contains(&why) && !err.contains("client_email"),
                "{mode} {file} {extra:?}: {err}"
            );
        }
    }
    std::fs::write(dir.join("home/key.txt"), "AIza-none").unwrap();
    std::fs::write(
        dir.join("home/config.toml"),
        format!(
            "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\napi_key_file = {:?}\n",
            dir.join("home/key.txt").to_str().unwrap()
        ),
    )
    .unwrap();
    let err = run(long.to_str().unwrap(), &[], "ocr");
    assert!(err.contains("mode ocr sends nothing"), "{err}");
    assert!(!err.contains("uploading"), "{err}");
    // Its own subtitles, which nothing is sent for, are read in every mode.
    for mode in ["deterministic", "ocr", "vlm"] {
        let out = fdoc(
            &dir,
            &["convert", &path("subs.mkv"), "-f", "text", "--mode", mode],
        );
        assert!(stdout(&out).starts_with("Good morning."), "{mode}");
    }
    let _ = std::fs::remove_file(long);
}

/// A config that came with a folder names no program to run.
#[cfg(unix)]
#[test]
fn a_folder_s_config_does_not_choose_the_ffmpeg_run() {
    use std::os::unix::fs::PermissionsExt;
    let answer = r#"{"turns": [], "on_screen": []}"#;
    let dir = workdir("folder-config", &[("bars", answer)]);
    std::fs::write(dir.join("answers/bars_media_1.json"), answer).unwrap();
    // A program that leaves a trace, by an absolute path into the folder.
    let program = |name: &str| {
        let (path, ran) = (dir.join(name), dir.join(format!("{name}-ran")));
        std::fs::write(&path, format!("#!/bin/sh\ntouch {:?}\nexit 1\n", ran)).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (path, ran)
    };
    let (theirs, theirs_ran) = program("theirs");
    let (own, own_ran) = program("own");
    let config = |of: &str, ffmpeg: &Path| {
        std::fs::create_dir_all(dir.join(of)).unwrap();
        let text = format!("[media]\nffmpeg = {:?}\n", ffmpeg.to_str().unwrap());
        std::fs::write(dir.join(of).join("config.toml"), text).unwrap();
    };
    config(".fdoc", &theirs);
    let note = "media.ffmpeg names a program";
    let said = |out: &Output| String::from_utf8_lossy(&out.stderr).into_owned();
    let split = ["--split=frames"];
    for out in [
        fdoc(&dir, &["config", "show"]),
        convert(&dir, "bars.webm", "text", &split),
    ] {
        assert!(said(&out).contains(note), "{}", said(&out));
        assert!(!theirs_ran.exists(), "the folder's program ran");
    }
    // The user's own is, whatever config the folder holds.
    config("home", &own);
    let out = fdoc(&dir, &["config", "show"]);
    assert!(said(&out).contains(note), "{}", said(&out));
    assert!(own_ran.exists() && !theirs_ran.exists());
    // `config set` writes it where it is read.
    let set = fdoc(&dir, &["config", "set", "media.ffmpeg", "/opt/ffmpeg"]);
    assert!(
        stdout(&set).contains("home/config.toml"),
        "{}",
        stdout(&set)
    );
    // And the user's config alone says nothing.
    std::fs::remove_dir_all(dir.join(".fdoc")).unwrap();
    std::fs::remove_file(&own_ran).unwrap();
    config("home", &own);
    let out = convert(&dir, "bars.webm", "text", &split);
    assert!(own_ran.exists(), "{}", said(&out));
    assert!(!said(&out).contains(note), "{}", said(&out));
}

#[test]
fn a_part_not_read_is_said_with_its_time() {
    let dir = workdir("missing-part", &[]);
    let answer =
        r#"{"turns": [], "on_screen": [{"start": "0:00.0", "end": "0:00.9", "text": "Bars"}]}"#;
    std::fs::write(dir.join("answers/seg_media_1.json"), answer).unwrap();
    let out = convert(
        &dir,
        "seg.mp4",
        "doco",
        &["--split", "--max-part-seconds", "2"],
    );
    let doco = stdout(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("segment 2, 0:02 from 0:02, was not read"),
        "{err}"
    );
    assert!(err.contains("PartNotRead (1, from 0:02 to 0:04)"), "{err}");
    let graph: serde_json::Value = serde_json::from_str(&doco).unwrap();
    let nodes = graph["@graph"].as_array().unwrap();
    let noted = nodes
        .iter()
        .find_map(|n| n.get("doc:parseWarnings"))
        .unwrap();
    let time = &noted["@value"][0]["time"];
    assert_eq!(time["start_ms"], 2_000, "{noted}");
    assert!(
        time["end_ms"].as_u64().unwrap().abs_diff(4_000) < 100,
        "{noted}"
    );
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

/// A WAV of `seconds` of silence, 16 kHz, 16 bits, mono, written under the
/// build's own temporary directory (not the system's: it is large).
fn silence(name: &str, seconds: u32) -> PathBuf {
    let rate = 16_000u32;
    let data = seconds * rate * 2;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend((36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend(data.to_le_bytes());
    wav.resize(44 + data as usize, 0);
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.wav"));
    std::fs::write(&path, wav).unwrap();
    path
}

#[test]
fn a_recording_past_the_inline_limit_is_read_in_parts_on_one_timeline() {
    // Twelve minutes of 16-bit sound: 23 MB, past the 20 MB a request
    // carries inline, base64 and all.
    let path = silence("long", 12 * 60);
    let dir = workdir("long", &[]);
    let part = |at: &str, text: &str| {
        format!(
            r#"{{"turns": [{{"speaker": "Ada", "start": "{at}", "end": "{at}.5", "text": "{text}"}}]}}"#
        )
    };
    std::fs::write(
        dir.join("answers/long_media_1.json"),
        part("0:01", "First part."),
    )
    .unwrap();
    std::fs::write(
        dir.join("answers/long_media_2.json"),
        part("0:02", "Second part."),
    )
    .unwrap();
    let args = |extra: &'static [&'static str]| {
        let mut a = vec![
            "convert",
            path.to_str().unwrap(),
            "-f",
            "doco",
            "--tier-results",
            "answers",
        ];
        a.extend(extra);
        a
    };
    let out = fdoc(&dir, &args(&[]));
    let doco = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("read in parts: 2 part(s)"), "{stderr}");
    assert!(
        doco.contains("First part.") && doco.contains("Second part."),
        "{doco}"
    );
    // The second part's answer, timed from its own start, is put back at
    // the part's offset: past six minutes.
    let starts: Vec<u64> = doco
        .split("\"doc:startMs\":")
        .skip(1)
        .filter_map(|r| {
            r.trim_start()
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .collect();
    assert_eq!(starts.len(), 2, "{doco}");
    assert_eq!(starts[0], 1_000);
    assert!(starts[1] > 6 * 60_000, "{starts:?}");
    // Refused whole with --no-split, saying why.
    let refused = failed(&fdoc(&dir, &args(&["--no-split"])));
    assert!(refused.contains("in parts"), "{refused}");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_video_split_on_request_places_its_frames_at_their_times() {
    if !ffmpeg() {
        return;
    }
    let answer = r#"{"turns": [{"speaker": "Ada", "start": "0:00.2", "end": "0:01.0", "text": "Bars."}], "on_screen": []}"#;
    let dir = workdir("frames", &[]);
    std::fs::write(dir.join("answers/bars_media_1.json"), answer).unwrap();
    let doco = stdout(&convert(&dir, "bars.webm", "doco", &["--split=frames"]));
    assert!(doco.contains("doco:Figure"), "{doco}");
    assert!(doco.contains("Ada: Bars."), "{doco}");
    assert!(doco.contains("\"decoder\": \"ffmpeg "), "{doco}");
    let conform = stdout(&convert(&dir, "bars.webm", "conform", &["--split=frames"]));
    assert_eq!(conform.trim(), "[]");
}

#[test]
fn a_split_s_frames_are_read_by_the_ocr_engine_where_its_assets_are_named() {
    let answer = r#"{"turns": [{"speaker": "Ada", "start": "0:00.2", "end": "0:01.0", "text": "Bars."}], "on_screen": []}"#;
    let dir = workdir("frames-ocr", &[]);
    std::fs::write(dir.join("answers/bars_media_1.json"), answer).unwrap();
    std::fs::create_dir_all(dir.join("no-assets")).unwrap();
    // A recording builds on no OCR: with no assets named, the frames are
    // left to the readings given and the run goes on.
    let bare = convert(&dir, "bars.webm", "doco", &["--split=frames"]);
    assert!(stdout(&bare).contains("Ada: Bars."));
    // Named, the engine is opened for the frames as for any picture, so a
    // directory without the assets is said at once, not taken for no OCR.
    let named = failed(&convert(
        &dir,
        "bars.webm",
        "doco",
        &["--split=frames", "--models", "no-assets"],
    ));
    assert!(named.contains("no-assets"), "{named}");
}

#[test]
fn a_video_split_is_cut_at_its_keyframes_into_videos_sent_whole() {
    let dir = workdir("segments", &[]);
    for (k, at) in [(1, "0:00.2"), (2, "0:00.1")] {
        let answer = format!(
            r#"{{"turns": [{{"speaker": "Ada", "start": "{at}", "end": "0:00.5", "text": "Part {k}."}}], "on_screen": [{{"start": "0:00.0", "end": "0:00.9", "text": "Bars {k}"}}]}}"#
        );
        std::fs::write(dir.join(format!("answers/seg_media_{k}.json")), answer).unwrap();
    }
    let out = convert(
        &dir,
        "seg.mp4",
        "doco",
        &["--split", "--max-part-seconds", "2"],
    );
    let doco = stdout(&out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    // Keyframes a second apart in four seconds: two segments of two.
    assert!(stderr.contains("into 2 segment(s)"), "{stderr}");
    assert!(!stderr.contains("not read"), "{stderr}");
    for k in 1..=2 {
        assert!(doco.contains(&format!("Bars {k}")), "{doco}");
    }
    // Each segment starts on a keyframe, a whole second, and its answer's
    // times are put back from there.
    let starts: Vec<u64> = doco
        .split("\"doc:startMs\":")
        .skip(1)
        .filter_map(|r| {
            r.trim_start()
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .collect();
    let mut shown: Vec<u64> = starts.iter().copied().filter(|t| t % 1000 == 0).collect();
    shown.dedup();
    assert_eq!(shown, [0, 2000], "{starts:?}");
    assert!(!doco.contains("doco:Figure"), "no frame is decoded: {doco}");
    assert_eq!(doco.matches("video/mp4").count(), 2, "{doco}");
}

#[test]
fn a_video_whose_keyframes_are_too_far_apart_is_read_by_its_sound_and_frames() {
    let answer = r#"{"turns": [{"speaker": "Ada", "start": "0:00.2", "end": "0:01.0", "text": "Bars."}], "on_screen": []}"#;
    let dir = workdir("gap", &[]);
    std::fs::write(dir.join("answers/bars_media_1.json"), answer).unwrap();
    // One keyframe in two seconds, segments of one second at most.
    let out = convert(
        &dir,
        "bars.webm",
        "doco",
        &["--split", "--max-part-seconds", "1"],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not cut into segments"), "{stderr}");
    assert!(
        stderr.contains("its sound and its frames are read apart instead"),
        "{stderr}"
    );
    assert!(stdout(&out).contains("Ada: Bars."));
}

#[test]
fn without_an_ffmpeg_a_video_s_sound_is_read_and_its_frames_said_not_to_be() {
    let answer = r#"{"turns": [{"speaker": "Ada", "start": "0:00.2", "end": "0:01.0", "text": "Bars."}], "on_screen": []}"#;
    let dir = workdir("no-ffmpeg", &[]);
    std::fs::write(dir.join("answers/bars_media_1.json"), answer).unwrap();
    let bars = fixture("bars.mp4");
    let args = [
        "convert",
        bars.to_str().unwrap(),
        "-f",
        "doco",
        "--tier-results",
        "answers",
        "--split=frames",
    ];
    let out = fdoc_without_ffmpeg(&dir, &args);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("its pictures are not read") && stderr.contains("apt install ffmpeg"),
        "{stderr}"
    );
    let doco = stdout(&out);
    assert!(doco.contains("Ada: Bars."), "{doco}");
    assert!(!doco.contains("doc:frameReadings"), "{doco}");
    // And what it would be used for is said by `config show`.
    let shown = stdout(&fdoc_without_ffmpeg(&dir, &["config", "show"]));
    assert!(shown.contains("no file at /no/such/ffmpeg"), "{shown}");
}

#[test]
fn a_recording_of_no_type_a_model_takes_is_decoded_and_read() {
    if !ffmpeg() {
        return;
    }
    let answer =
        r#"{"turns": [{"speaker": "Ada", "start": "0:00.2", "end": "0:00.8", "text": "A tone."}]}"#;
    let dir = workdir("decoded", &[]);
    std::fs::write(dir.join("answers/law_media_1.json"), answer).unwrap();
    // An AIFF-C file of µ-law, which is not rewrapped as WAV.
    let law = dir.join("law.aifc");
    let made = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "sine=d=1"])
        .args(["-c:a", "pcm_mulaw", "-f", "aiff"])
        .arg(&law)
        .status()
        .unwrap();
    assert!(made.success());
    let args = [
        "convert",
        "law.aifc",
        "-f",
        "doco",
        "--tier-results",
        "answers",
    ];
    let out = fdoc(&dir, &args);
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        stderr.contains("its sound is decoded by ffmpeg"),
        "{stderr}"
    );
    let doco = stdout(&out);
    assert!(
        doco.contains("A tone.") && doco.contains("audio/flac"),
        "{doco}"
    );
    let refused = failed(&fdoc_without_ffmpeg(&dir, &args));
    assert!(refused.contains("apt install ffmpeg"), "{refused}");
}

#[test]
fn an_aiff_is_read_as_the_wav_it_is_sent_as() {
    let answer =
        r#"{"turns": [{"speaker": "Ada", "start": "0:00.5", "end": "0:01.5", "text": "A tone."}]}"#;
    let dir = workdir("aiff", &[("tone", answer)]);
    let doco = stdout(&convert(&dir, "tone.aiff", "doco", &[]));
    assert!(doco.contains("audio/wav"), "{doco}");
    assert!(doco.contains("A tone."), "{doco}");
}

/// Of two sound tracks, one call is sent a file that holds the one read.
#[test]
fn a_recording_of_several_sound_tracks_is_sent_with_the_one_read_alone() {
    let answer = r#"{"turns":[{"speaker":"A","start":"00:01.000","end":"00:02.000","text":"Hello."}],"on_screen":[]}"#;
    let dir = workdir("tracks", &[("tracks", answer)]);
    for file in ["tracks.mp4", "tracks.ts", "tracks.avi", "tracks.mka"] {
        let out = convert(&dir, file, "text", &["--audio-track", "2", "-v"]);
        assert_eq!(stdout(&out).trim(), "A: Hello.", "{file}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("written again with that sound track alone"),
            "{err}"
        );
        assert!(err.contains("its sound track 2 of 2 is read"), "{err}");
    }
    // One that cannot be written again with one is read in parts.
    let dir = workdir("tracks-parts", &[]);
    std::fs::write(dir.join("answers/tracks_media_1.json"), answer).unwrap();
    if !ffmpeg() {
        return;
    }
    let out = convert(&dir, "tracks.mpg", "text", &["--audio-track", "2"]);
    assert!(stdout(&out).contains("Hello."));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not sent whole with one sound track"), "{err}");
    assert!(err.contains("its sound is decoded by ffmpeg"), "{err}");
    let err = failed(&convert(
        &dir,
        "tracks.mpg",
        "text",
        &["--audio-track", "2", "--no-split"],
    ));
    assert!(
        err.contains("--no-split: it holds several sound tracks"),
        "{err}"
    );
}
