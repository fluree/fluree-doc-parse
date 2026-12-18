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

/// A SubRip file of the speech of `seg.mp4`'s four seconds: a line at its
/// first second, two voices at its third.
const SEG_SRT: &str = "1\n00:00:00,300 --> 00:00:01,200\nFirst line.\n\n\
2\n00:00:02,500 --> 00:00:03,400\n- Second.\n- Third.\n";

#[test]
fn on_screen_in_segments_asks_each_for_its_picture_and_keeps_the_subtitles_once() {
    let answer = |k: u32| {
        format!(
            r#"{{"turns": [{{"speaker": "A", "start": "0:00.1", "end": "0:00.5", "text": "Model {k}."}}],
                 "on_screen": [{{"start": "0:00.0", "end": "0:00.9", "text": "CARD {k}"}}]}}"#
        )
    };
    let dir = workdir("segments", &[]);
    for k in 1..=3 {
        std::fs::write(dir.join(format!("answers/seg_media_{k}.json")), answer(k)).unwrap();
    }
    std::fs::copy(fixture("seg.mp4"), dir.join("seg.mp4")).unwrap();
    std::fs::write(dir.join("seg.srt"), SEG_SRT).unwrap();
    let args = |format: &str| {
        let mut a = vec!["--on-screen", "--split", "--max-part-seconds", "2"];
        a.extend(["--tier-results", "answers", "-f", format]);
        a.into_iter().map(String::from).collect::<Vec<_>>()
    };
    let run = |format: &str| {
        let a = args(format);
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        ok(&convert(&dir, &dir.join("seg.mp4"), &a))
    };
    let (text, err) = run("text");
    assert!(err.contains("into 3 segment(s)"), "{err}");
    // Each segment's text on the screen at its own offset, the subtitles'
    // turns among them once, the model's turns not asked for and dropped.
    let order: Vec<&str> = text.split("\n\n").map(str::trim).collect();
    assert_eq!(
        order,
        [
            "CARD 1",
            "First line.",
            "CARD 2",
            "Second.",
            "Third.",
            "CARD 3"
        ],
        "{err}"
    );
    assert!(err.contains("NotAsked (3)"), "{err}");
    let (doco, _) = run("doco");
    assert_eq!(doco.matches("screen-video-v1").count(), 3, "{doco}");
    assert!(doco.contains("doc:subtitleReadings"), "{doco}");
}

#[test]
fn on_screen_by_frames_reads_the_frames_alone_with_no_model() {
    // No model, no answers: the sound is not sent, the frames are the
    // picture read (by OCR, here none configured).
    let dir = workdir("frames", &[]);
    for video in ["bars.webm", "seg-vp9.webm"] {
        std::fs::copy(fixture(video), dir.join(video)).unwrap();
        let stem = video.trim_end_matches(".webm");
        std::fs::write(dir.join(format!("{stem}.srt")), SEG_SRT).unwrap();
    }
    // Without an ffmpeg: the subtitles kept, the picture said not read.
    let args = [
        "convert",
        "seg-vp9.webm",
        "--on-screen",
        "--split=frames",
        "-f",
        "text",
    ];
    let (text, err) = ok(&fdoc_without_ffmpeg(&dir, &args));
    assert!(err.contains("its picture is not read"), "{err}");
    assert!(err.contains("apt install ffmpeg"), "{err}");
    assert_eq!(text.trim(), "First line.\n\nSecond.\n\nThird.");
    if !ffmpeg() {
        return;
    }
    let frames = ["--on-screen", "--split=frames", "-f", "doco"];
    let (doco, err) = ok(&convert(&dir, &dir.join("bars.webm"), &frames));
    assert!(!err.contains("warning"), "{err}");
    assert!(err.contains("its sound is not sent"), "{err}");
    assert!(!err.contains("warning: bars: its sound"), "{err}");
    for needle in [
        "First line.",
        "Third.",
        "doc:subtitleReadings",
        "doco:Figure",
        "frame-1.jpg",
        "doc:frameReadings",
    ] {
        assert!(doco.contains(needle), "{needle}: {doco}");
    }
    assert!(!doco.contains("doc:transcriptionReadings"), "{doco}");
}

/// A message carrying `file` as an attachment named `name`.
fn eml_with(name: &str, file: &[u8]) -> Vec<u8> {
    let mut m = b"From: a@example.org\r\nTo: b@example.org\r\nSubject: Recording\r\n\
MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix-7\"\r\n\r\n\
--mix-7\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe recording.\r\n--mix-7\r\n"
        .to_vec();
    m.extend(
        format!(
            "Content-Type: video/x-matroska; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\
             Content-Transfer-Encoding: binary\r\n\r\n"
        )
        .bytes(),
    );
    m.extend(file);
    m.extend(b"\r\n--mix-7--\r\n");
    m
}

#[test]
fn a_subtitled_recording_attached_to_an_email_is_read_with_no_model() {
    let dir = workdir("email", &[]);
    let mkv = std::fs::read(fixture("subs.mkv")).unwrap();
    std::fs::write(dir.join("mail.eml"), eml_with("talk.mkv", &mkv)).unwrap();
    let srt = fixture("subtitles/speech.srt");
    let run = |out: &str, extra: &[&str]| {
        let mut a = vec!["convert", "mail.eml", "-f", "text", "--attachments", out];
        a.push("--parse-attachments");
        a.extend(extra);
        fdoc(&dir, &a)
    };
    let (text, err) = ok(&run("saved", &[]));
    assert!(text.contains("The recording."), "{text}");
    assert!(err.contains("1 of 1 attached file(s) converted"), "{err}");
    let heard: Vec<String> = std::fs::read_dir(dir.join("saved/mail"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].trim(), "Good morning.\n\nMorning.\n\nReady?");
    // The model asked for: left out, none being configured.
    let (_, err) = ok(&run("model", &["--transcript", "model"]));
    assert!(
        err.contains("0 of 1 attached file(s) converted") && err.contains("multimodal model"),
        "{err}"
    );
    // A file --subtitles names is the speech of the input given, not of
    // the recordings it carries: the track is read, not the file.
    let (_, err) = ok(&run("named", &["--subtitles", srt.to_str().unwrap()]));
    assert!(err.contains("its subtitle track 3"), "{err}");
    assert!(!err.contains("given with --subtitles"), "{err}");
}

/// Two sound tracks, English and French (the default), and subtitles in
/// both, the English the default.
#[test]
fn the_sound_track_read_chooses_the_subtitles() {
    let dir = workdir("sound-track", &[]);
    let file = fixture("tracks.mkv");
    for (flags, track, subtitles) in [
        (&[][..], 2, "subtitle track 5"),
        (&["--audio-language", "en"], 1, "subtitle track 4"),
        (&["--audio-track", "1"], 1, "subtitle track 4"),
        // The track named, its speech said to be in another language.
        (
            &["--audio-track", "2", "--audio-language", "eng"],
            2,
            "subtitle track 4",
        ),
    ] {
        let (_, err) = ok(&convert(&dir, &file, flags));
        let read = format!("its sound track {track} of 2 is read");
        assert!(err.contains(&read), "{flags:?}: {err}");
        assert!(err.contains(subtitles), "{flags:?}: {err}");
        assert!(!err.contains("SpeechLanguageUnknown"), "{err}");
    }
    let (_, err) = ok(&convert(&dir, &file, &["-v"]));
    assert!(
        err.contains("its sound tracks: 1 (Opus, eng), 2 (Opus, fra, \"Doublage\", default)"),
        "{err}"
    );
    let err = failed(&convert(&dir, &file, &["--audio-language", "de"]));
    assert!(
        err.contains("none of its 2 sound tracks is declared in it: 1 (Opus, eng)"),
        "{err}"
    );
    let err = failed(&convert(&dir, &file, &["--audio-track", "3"]));
    assert!(err.contains("it holds 2 sound track(s)"), "{err}");
    let err = failed(&convert(&dir, &file, &["--audio-language", "und"]));
    assert!(err.contains("not a language's code"), "{err}");
}

/// Speech in a language its container does not name: the default subtitles
/// are read, and said to be.
#[test]
fn undeclared_speech_takes_the_default_subtitles_and_says_so() {
    let dir = workdir("undeclared", &[]);
    let file = dir.join("undeclared.mkv");
    let mut data = std::fs::read(fixture("subs.mkv")).unwrap();
    // The sound track's language, the first declared, made `und`.
    let at = data
        .windows(7)
        .position(|w| w == b"\x22\xB5\x9C\x83eng")
        .expect("a declared language");
    data[at + 4..at + 7].copy_from_slice(b"und");
    std::fs::write(&file, data).unwrap();
    let (_, err) = ok(&convert(&dir, &file, &[]));
    assert!(
        err.contains("SpeechLanguageUnknown (1): the speech's language"),
        "{err}"
    );
    let (_, err) = ok(&convert(&dir, &file, &["--audio-language", "en"]));
    assert!(!err.contains("SpeechLanguageUnknown"), "{err}");
}

/// A recording past the size from which it is read where it lies, not held:
/// a WAV whose silence is a hole in the file.
#[test]
fn a_large_recording_is_read_where_it_lies() {
    let d = workdir("large", &[]);
    let data: u32 = 80 << 20;
    let mut head = Vec::new();
    head.extend(b"RIFF");
    head.extend((36 + data).to_le_bytes());
    head.extend(b"WAVEfmt ");
    head.extend(16u32.to_le_bytes());
    head.extend([1, 0, 1, 0]);
    head.extend(48_000u32.to_le_bytes());
    head.extend(96_000u32.to_le_bytes());
    head.extend([2, 0, 16, 0]);
    head.extend(b"data");
    head.extend(data.to_le_bytes());
    let wav = d.join("long.wav");
    std::fs::write(&wav, head).unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&wav).unwrap();
    file.set_len(44 + u64::from(data)).unwrap();
    std::fs::write(
        d.join("long.srt"),
        "1\n00:00:01,000 --> 00:13:00,000\nOne long sentence.\n",
    )
    .unwrap();
    let (out, _) = ok(&convert(&d, &wav, &["-f", "md"]));
    assert!(out.contains("One long sentence."), "{out}");
}

/// The whole of what Whisper does for a recording, on a real model:
/// ignored by `cargo test`, as `fluree-doc-speech`'s
/// `tests/whisper_engine.rs`, and run the same way.
#[cfg(feature = "whisper")]
#[test]
#[ignore = "needs a Whisper model: FDOC_WHISPER_MODEL"]
fn whisper_tells_the_language_that_chooses_the_subtitles_and_hears_the_rest() {
    assert!(ffmpeg(), "the sound is decoded by ffmpeg");
    let d = workdir("whisper", &[]);
    let model = std::env::var("FDOC_WHISPER_MODEL").expect("set FDOC_WHISPER_MODEL");
    let vad = std::env::var("FDOC_WHISPER_VAD").expect("set FDOC_WHISPER_VAD");
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fluree-doc-speech/tests/fixtures/speech-subtitled.mkv");
    // Its sound says no language, its default track is French. With no
    // detector to tell speech from music, none is told, and why is said.
    let (out, err) = ok(&convert(
        &d,
        &file,
        &["--whisper-model", &model, "-f", "md"],
    ));
    assert!(out.contains("Le port ouvre"), "{out}");
    assert!(err.contains("voice activity detector"), "{err}");
    std::fs::write(
        d.join("home/config.toml"),
        format!("[whisper]\nvad = {vad:?}\n"),
    )
    .unwrap();
    // Heard, it is English, and that track is read.
    let (out, err) = ok(&convert(
        &d,
        &file,
        &["--whisper-model", &model, "-f", "md"],
    ));
    assert!(out.contains("The harbour opens"), "{out}{err}");
    assert!(err.contains("its speech is in en"), "{err}");
    // Said, it is not listened for.
    let (out, err) = ok(&convert(
        &d,
        &file,
        &[
            "--whisper-model",
            &model,
            "-f",
            "md",
            "--audio-language",
            "fr",
        ],
    ));
    assert!(out.contains("Le port ouvre"), "{out}");
    assert!(!err.contains("as Whisper hears it"), "{err}");
    // As Whisper is told it for this run.
    let asked = ["--whisper-model", &model, "-f", "md"];
    let asked = [&asked[..], &["--whisper-language", "fr"]].concat();
    let (out, err) = ok(&convert(&d, &file, &asked));
    assert!(out.contains("Le port ouvre"), "{out}");
    assert!(!err.contains("as Whisper hears it"), "{err}");
    // No model is configured, so the speech itself is Whisper's to hear.
    let (out, _) = ok(&convert(
        &d,
        &file,
        &[
            "--whisper-model",
            &model,
            "-f",
            "doco",
            "--transcript",
            "model",
        ],
    ));
    assert!(out.contains("\"engine\": \"whisper\""), "{out}");
    assert!(out.contains("\"decoder\": \"ffmpeg "), "{out}");
    assert!(out.contains("noon"), "{out}");
    // Without ffmpeg the language is not told, and the default is taken.
    let (out, err) = ok(&fdoc_without_ffmpeg(
        &d,
        &[
            "convert",
            file.to_str().unwrap(),
            "--whisper-model",
            &model,
            "-f",
            "md",
        ],
    ));
    assert!(out.contains("Le port ouvre"), "{out}");
    assert!(err.contains("the language it is in is not told"), "{err}");
}
