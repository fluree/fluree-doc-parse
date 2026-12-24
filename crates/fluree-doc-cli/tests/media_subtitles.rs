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
    run_with(
        dir,
        args,
        &ffmpeg
            .map(|f| ("FDOC_FFMPEG", Some(f)))
            .into_iter()
            .collect::<Vec<_>>(),
    )
}

/// [`fdoc`] with `env` set, or unset.
fn run_with(dir: &Path, args: &[&str], env: &[(&str, Option<&str>)]) -> Output {
    command(dir, args, env).output().expect("run fdoc")
}

fn command(dir: &Path, args: &[&str], env: &[(&str, Option<&str>)]) -> Command {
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
    for (var, value) in env {
        match value {
            Some(value) => cmd.env(var, value),
            None => cmd.env_remove(var),
        };
    }
    cmd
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
    assert!(!err.contains("left out"), "{err}");
    // Read as its track would be: a dash opening a line is another voice,
    // where `fdoc convert talk.en.srt` alone keeps it as written.
    assert_eq!(text.trim(), "Good morning.\n\nMorning.\n\nReady?", "{err}");
    // A forced file is not the speech.
    std::fs::rename(rec.join("talk.en.srt"), rec.join("talk.en.forced.srt")).unwrap();
    let err = failed(&convert(&dir, &rec.join("talk.webm"), &[]));
    assert!(err.contains("multimodal model"), "{err}");
}

/// Of the files named for a recording one is read: the others are in no
/// output, and said so, not taken for read.
#[test]
fn the_translations_beside_a_recording_are_said_left_out_and_counted() {
    let dir = workdir("translations", &[]);
    let rec = dir.join("talks");
    std::fs::create_dir_all(&rec).unwrap();
    std::fs::copy(fixture("subs.webm"), rec.join("talk.webm")).unwrap();
    for lang in ["en", "fr", "de"] {
        std::fs::copy(
            fixture("subtitles/speech.srt"),
            rec.join(format!("talk.{lang}.srt")),
        )
        .unwrap();
    }
    std::fs::write(rec.join("notes.txt"), "Notes.").unwrap();
    let run = |extra: &[&str]| {
        let mut args = vec!["convert", "talks", "-f", "text", "--out-dir", "out"];
        args.extend(extra);
        ok(&fdoc(&dir, &args)).1
    };
    let err = run(&["--audio-language", "en"]);
    assert!(err.contains("talk.en.srt, beside it"), "{err}");
    let left: Vec<&str> = err.lines().filter(|l| l.contains("is left out")).collect();
    assert_eq!(left.len(), 2, "{err}");
    assert!(left[0].contains("talk.de.srt") && left[1].contains("talk.fr.srt"));
    assert!(
        err.contains("converted 2/2 files, 2 subtitle file(s) left out"),
        "{err}"
    );
    // One left out is read when it is asked for.
    let (_, err) = ok(&convert(
        &dir,
        &rec.join("talk.webm"),
        &["--subtitles", rec.join("talk.fr.srt").to_str().unwrap()],
    ));
    assert!(err.contains("talk.fr.srt, given"), "{err}");
    // Every file read, nothing is said to be left out.
    for lang in ["fr", "de"] {
        std::fs::remove_file(rec.join(format!("talk.{lang}.srt"))).unwrap();
    }
    let err = run(&["--audio-language", "en"]);
    assert!(
        err.contains("converted 2/2 files ->") && !err.contains("left out"),
        "{err}"
    );
}

/// A subtitle file is read as it was put there, and what makes it doubtful
/// is said; one of another recording is not read as this one's.
#[test]
fn a_doubtful_subtitle_file_is_said_to_be() {
    let dir = workdir("doubtful", &[]);
    // Two minutes and more: a cue of a second is under 2 % of it.
    std::fs::copy(fixture("sparse-h264.mp4"), dir.join("talk.mp4")).unwrap();
    let talk = dir.join("talk.mp4");
    let srt = |text: &str| std::fs::write(dir.join("talk.fr.srt"), text).unwrap();
    srt("1\n00:00:01,000 --> 00:00:02,000\nBonjour.\n\n\
         2\n01:40:00,000 --> 01:40:02,000\nAilleurs.\n");
    let (text, err) = ok(&convert(&dir, &talk, &["-f", "text"]));
    assert_eq!(text.trim(), "Bonjour.", "{err}");
    assert!(err.contains("PartialSubtitles (1)"), "{err}");
    assert!(err.contains("PastDuration (1)"), "{err}");
    let (doco, _) = ok(&convert(&dir, &talk, &["-q", "-f", "doco"]));
    assert!(doco.contains("\"kind\": \"PartialSubtitles\""), "{doco}");
    srt("1\n01:40:00,000 --> 01:40:02,000\nAilleurs.\n");
    let err = failed(&convert(&dir, &talk, &[]));
    assert!(
        err.contains("no cue within the recording; not read as its subtitles"),
        "{err}"
    );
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

/// The same lines, said long enough to be the speech of a video of 100 s.
const LONG_SRT: &str = "1\n00:00:00,300 --> 00:00:01,200\nFirst line.\n\n\
2\n00:00:02,500 --> 00:00:06,000\n- Second.\n- Third.\n";

#[test]
fn on_screen_in_segments_asks_each_for_its_picture_and_keeps_the_subtitles_once() {
    let answer = |k: u32| {
        format!(
            r#"{{"turns": [{{"speaker": "A", "start": "0:00.1", "end": "0:00.5", "text": "Model {k}."}}],
                 "on_screen": [{{"start": "0:00.0", "end": "0:00.9", "text": "CARD {k}"}}]}}"#
        )
    };
    let dir = workdir("segments", &[]);
    for k in 1..=2 {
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
    assert!(err.contains("into 2 segment(s)"), "{err}");
    // Each segment's text on the screen at its own offset, the subtitles'
    // turns among them once, the model's turns not asked for and dropped.
    let order: Vec<&str> = text.split("\n\n").map(str::trim).collect();
    assert_eq!(
        order,
        ["CARD 1", "First line.", "CARD 2", "Second.", "Third."],
        "{err}"
    );
    assert!(err.contains("NotAsked (2)"), "{err}");
    let (doco, _) = run("doco");
    assert_eq!(doco.matches("screen-video-v1").count(), 2, "{doco}");
    assert!(doco.contains("doc:subtitleReadings"), "{doco}");
}

#[test]
fn split_in_frames_reads_the_frames_alone_with_no_model() {
    // No model, no answers: the sound is not sent, the frames are the
    // picture read (by OCR, here none configured).
    let dir = workdir("frames", &[]);
    for video in ["bars.webm", "seg-vp9.webm"] {
        std::fs::copy(fixture(video), dir.join(video)).unwrap();
        let stem = video.trim_end_matches(".webm");
        std::fs::write(dir.join(format!("{stem}.srt")), SEG_SRT).unwrap();
    }
    // Without an ffmpeg: the subtitles kept, the picture said not read.
    let args = ["convert", "seg-vp9.webm", "--split=frames", "-f", "text"];
    let (text, err) = ok(&fdoc_without_ffmpeg(&dir, &args));
    assert!(err.contains("its picture is not read"), "{err}");
    assert!(err.contains("apt install ffmpeg"), "{err}");
    assert_eq!(text.trim(), "First line.\n\nSecond.\n\nThird.");
    if !ffmpeg() {
        return;
    }
    let frames = ["--split=frames", "--audio-language", "en", "-f", "doco"];
    let (doco, err) = ok(&convert(&dir, &dir.join("bars.webm"), &frames));
    assert!(!err.contains("warning"), "{err}");
    assert!(err.contains("frame(s) were not read: the text"), "{err}");
    assert!(!err.contains("looked at"), "{err}");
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

/// `slides.mp4` in `dir` (four slides, replaced at 10, 20, 30 and 33 s, no
/// sound), and in `dir/words` what an engine reads in each frame looked at,
/// one every two seconds and one at 33 s: its slide's title with a channel's
/// logo, missed here and there, and the texture a film reads as.
fn slides(dir: &Path) -> PathBuf {
    let video = dir.join("slides.mp4");
    std::fs::copy(fixture("slides.mp4"), &video).unwrap();
    std::fs::create_dir_all(dir.join("words")).unwrap();
    let mut times: Vec<u64> = (0..=32).step_by(2).collect();
    times.extend((33..100).step_by(2));
    for (i, t) in times.iter().enumerate() {
        let title = match t {
            0..=9 => "Quarterly results",
            10..=19 => "Outlook for next year",
            20..=29 => "Hiring plan",
            30..=32 => "Risks",
            _ => "Questions",
        };
        let word = |text: &str, y: u32, conf: f64| serde_json::json!({"text": text, "box": [20, y, 200, y + 20], "conf": conf});
        let mut words = vec![word(title, 20, 0.97), word("Ilxx vv", 90, 0.55)];
        if i % 7 != 3 {
            words.push(word("Harbour TV", 150, 0.96));
        }
        let read = serde_json::json!({
            "coords": "px", "width": 320, "height": 180, "engine": "test", "words": words
        });
        let name = format!("words/slides_m{}.json", i + 1);
        std::fs::write(dir.join(name), read.to_string()).unwrap();
    }
    video
}

/// The texts of a DoCO document with their times, and how many figures it
/// holds.
fn timed(doco: &str) -> (Vec<(String, u64, u64)>, usize) {
    let doc: serde_json::Value = serde_json::from_str(doco).unwrap();
    let mut texts = Vec::new();
    let mut figures = 0;
    fn walk(v: &serde_json::Value, each: &mut dyn FnMut(&serde_json::Value)) {
        match v {
            serde_json::Value::Array(a) => a.iter().for_each(|v| walk(v, each)),
            serde_json::Value::Object(o) => {
                each(v);
                o.values().for_each(|v| walk(v, each));
            }
            _ => {}
        }
    }
    walk(&doc, &mut |v| {
        figures += usize::from(v["@type"] == "doco:Figure");
        if let (Some(s), Some(e)) = (v["doc:startMs"].as_u64(), v["doc:endMs"].as_u64()) {
            if v["@type"] == "doco:Paragraph" {
                texts.push((v["nif:isString"].as_str().unwrap_or("?").into(), s, e));
            }
        }
    });
    (texts, figures)
}

/// What `slides.mp4` shows, beside the logo.
const SLIDES: [(&str, u64, u64); 5] = [
    ("Quarterly results", 0, 8_000),
    ("Outlook for next year", 10_000, 18_000),
    ("Hiring plan", 20_000, 28_000),
    ("Risks", 30_000, 32_000),
    ("Questions", 33_000, 100_000),
];

#[test]
fn the_text_a_video_shows_is_read_on_this_machine_once_for_the_time_it_is_shown() {
    if !ffmpeg() {
        return;
    }
    let dir = workdir("on-screen-here", &[]);
    let video = slides(&dir);
    std::fs::write(dir.join("slides.srt"), LONG_SRT).unwrap();
    let read = |extra: &[&str]| {
        let words = dir.join("words");
        let mut args = vec!["--ocr-words", words.to_str().unwrap(), "-f", "doco"];
        args.extend(extra);
        ok(&convert(&dir, &video, &args))
    };
    let said = ["First line.", "Second.", "Third."];
    // Not asked for, beside subtitles it is not read, nor decoded.
    let (doco, _) = read(&[]);
    assert!(!doco.contains("Quarterly"), "{doco}");
    let (doco, err) = read(&["--on-screen"]);
    let (texts, figures) = timed(&doco);
    let shown: Vec<_> = (texts.iter())
        .filter(|(t, ..)| !said.contains(&t.as_str()) && t != "Harbour TV")
        .map(|(t, s, e)| (t.as_str(), *s, *e))
        .collect();
    assert_eq!(shown, SLIDES, "{err}");
    let logo: Vec<_> = texts.iter().filter(|(t, ..)| t == "Harbour TV").collect();
    assert_eq!(logo.len(), 1, "{logo:?}");
    assert_eq!(texts.len(), SLIDES.len() + 1 + said.len(), "{texts:?}");
    assert_eq!(figures, 0);
    assert!(doco.contains("\"doc:onScreen\": true"), "{doco}");
    assert!(doco.contains("doc:frameReadings"), "{doco}");
    assert_eq!(doco.matches("\"image\": \"frames\"").count(), 1, "{doco}");
    assert!(!doco.contains("PictureNotRead"), "{doco}");
    assert!(!err.contains("warning"), "{err}");
    // With its frames as figures, where the picture changes.
    let (doco, _) = read(&["--split=frames"]);
    let (texts, figures) = timed(&doco);
    assert_eq!(texts.len(), SLIDES.len() + 1 + said.len(), "{texts:?}");
    // At 0, 10, 20, 30 and 35 s (33 is too soon after 30), and 95.
    assert_eq!(figures, 6, "{doco}");
}

/// `slides.mp4`, its index moved before its pictures, as a file made to be
/// downloaded has it, encoded with no slide apart from the others.
fn downloadable(dir: &Path) -> Vec<u8> {
    let file = dir.join("whole.mp4");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-i", fixture("slides.mp4").to_str().unwrap()])
        .args(["-vf", "noise=alls=20:allf=t", "-c:v", "mpeg4", "-g", "5"])
        .args(["-movflags", "+faststart"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::read(file).unwrap()
}

#[test]
fn a_picture_cut_short_ends_where_its_file_does_and_damage_before_it_is_said() {
    if !ffmpeg() {
        return;
    }
    let dir = workdir("picture-cut", &[]);
    let whole = downloadable(&dir);
    let cut = &whole[..whole.len() * 6 / 10];
    let video = dir.join("cut.mp4");
    std::fs::write(dir.join("cut.srt"), LONG_SRT).unwrap();
    std::fs::create_dir_all(dir.join("words")).unwrap();
    for i in 1..120 {
        let read = r#"{"width": 320, "height": 180, "words":
            [{"text": "Harbour news", "box": [20, 20, 200, 40], "conf": 0.98}]}"#;
        std::fs::write(dir.join(format!("words/cut_m{i}.json")), read).unwrap();
    }
    let read = |bytes: &[u8]| {
        std::fs::write(&video, bytes).unwrap();
        let words = dir.join("words");
        let args = ["--ocr-words", words.to_str().unwrap(), "--on-screen"];
        ok(&convert(
            &dir,
            &video,
            &[&args[..], &["-f", "doco"]].concat(),
        ))
    };
    let (doco, err) = read(cut);
    let shown = timed(&doco).0.into_iter().find(|t| t.0 == "Harbour news");
    let (_, start, end) = shown.unwrap();
    assert!(start == 0 && (40_000..80_000).contains(&end), "{end}");
    assert_eq!(err.matches("warning").count(), 1, "{err}");
    // Its pictures from a quarter to a third in do not decode.
    let mut damaged = cut.to_vec();
    let (a, b) = (whole.len() / 4, whole.len() / 3);
    damaged[a..b]
        .iter_mut()
        .step_by(37)
        .for_each(|b| *b ^= 0x5a);
    let (_, err) = read(&damaged);
    assert!(err.contains("cut short: it states"), "{err}");
    assert!(err.contains("damaged before that too"), "{err}");
    assert_eq!(err.matches("warning").count(), 2, "{err}");
}

/// An ffmpeg that gives the first `frames` pictures of 320 × 180 asked of it,
/// then does `then`: `exit 1`, `sleep 60`. Asked for anything else, it is
/// the one installed.
#[cfg(unix)]
fn failing_ffmpeg(dir: &Path, frames: usize, then: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let name: String = then.chars().filter(|c| c.is_alphanumeric()).collect();
    let path = dir.join(format!("ffmpeg-{frames}-{name}"));
    let bytes = frames * ("P6\n320 180\n255\n".len() + 320 * 180 * 3);
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n*scene_score*) ffmpeg \"$@\" | {{ head -c {bytes}; cat >/dev/null; }}; {then};;\n\
         *) exec ffmpeg \"$@\";;\nesac\n"
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Of a file cut short too, whose end is said and is no reason for it, up to
/// its last pictures; but not the damage ffmpeg finds at that end.
#[cfg(unix)]
#[test]
fn an_ffmpeg_that_fails_or_hangs_partway_is_said_of_a_file_cut_short_too() {
    if !ffmpeg() {
        return;
    }
    let dir = workdir("ffmpeg-partway", &[]);
    let whole = downloadable(&dir);
    std::fs::write(dir.join("cut.mp4"), &whole[..whole.len() * 7 / 10]).unwrap();
    // One picture a second, where ffmpeg reads most of a minute ahead.
    let slow = dir.join("slow-whole.mp4");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-i", dir.join("whole.mp4").to_str().unwrap()])
        .args(["-r", "1", "-c:v", "mpeg4", "-g", "5"])
        .args(["-movflags", "+faststart"])
        .arg(&slow)
        .status()
        .unwrap();
    assert!(made.success());
    let slow = std::fs::read(slow).unwrap();
    std::fs::write(dir.join("slow.mp4"), &slow[..slow.len() * 7 / 10]).unwrap();
    for name in ["cut", "slow"] {
        std::fs::write(dir.join(name).with_extension("srt"), LONG_SRT).unwrap();
    }
    std::fs::create_dir_all(dir.join("words")).unwrap();
    let home = dir.join("home/config.toml");
    std::fs::write(home, "[media]\nffmpeg_timeout_seconds = 3\n").unwrap();
    let args = |file| ["convert", file, "--ocr-words", "words", "--on-screen"];
    // After the fourth picture, the twentieth, and all there are.
    for (file, frames, then, why) in [
        ("cut.mp4", 4, "exit 1", "ffmpeg failed"),
        ("cut.mp4", 4, "sleep 60", "stopped after 3 s"),
        ("slow.mp4", 20, "exit 1", "ffmpeg failed"),
        ("slow.mp4", 20, "sleep 60", "stopped after 3 s"),
        ("slow.mp4", 999, "sleep 60", "stopped after 3 s"),
    ] {
        let ffmpeg = failing_ffmpeg(&dir, frames, then);
        let (_, err) = ok(&run(&dir, &args(file), ffmpeg.to_str()));
        assert!(err.contains("cut short: it states"), "{err}");
        assert!(err.contains("no frame is kept past "), "{err}");
        assert!(err.contains(why), "{err}");
    }
    let at_end = failing_ffmpeg(&dir, 999, "echo 'Invalid data found' >&2; exit 1");
    for file in ["cut.mp4", "slow.mp4"] {
        let (_, err) = ok(&run(&dir, &args(file), at_end.to_str()));
        assert_eq!(err.matches("warning").count(), 1, "{err}");
    }
    // Failing there with no damage told, it is not the end that failed it.
    let mute = failing_ffmpeg(&dir, 998, "exit 1");
    let told =
        r#"{ ffmpeg "$@" 2>&1 >&3 | grep --line-buffered -E '^(frame:|lavfi)' >&2; } 3>&1 |"#;
    let script = std::fs::read_to_string(&mute).unwrap();
    std::fs::write(&mute, script.replace("ffmpeg \"$@\" |", told)).unwrap();
    let (_, err) = ok(&run(&dir, &args("cut.mp4"), mute.to_str()));
    assert!(err.contains("ffmpeg failed: exit status: 1"), "{err}");
}

/// What keeps the picture from being read is said once, with why.
#[test]
fn a_picture_not_decoded_is_said_once() {
    let dir = workdir("not-decoded", &[]);
    let video = slides(&dir);
    std::fs::write(dir.join("slides.srt"), SEG_SRT).unwrap();
    let words = dir.join("words");
    let args = [
        "convert",
        video.to_str().unwrap(),
        "--on-screen",
        "-f",
        "doco",
    ];
    let words = ["--ocr-words", words.to_str().unwrap()];
    let said_once = |args: &[&str]| {
        let (doco, err) = ok(&fdoc_without_ffmpeg(&dir, &[args, &words].concat()));
        assert!(
            doco.contains("First line.") && doco.contains("PictureNotRead"),
            "{doco}"
        );
        assert_eq!(err.matches("not read").count(), 1, "{err}");
        assert!(!err.contains("not asked for"), "{err}");
    };
    said_once(&args);
    // With a sound track, which is not asked for: no reason for anything.
    std::fs::copy(fixture("bars.mp4"), dir.join("bars.mp4")).unwrap();
    std::fs::write(dir.join("bars.srt"), SEG_SRT).unwrap();
    said_once(&["convert", "bars.mp4", "--on-screen", "-f", "doco"]);
}

/// Where a model would have read it too, as where nothing is configured.
#[test]
fn a_picture_a_model_would_read_and_nothing_decodes_is_noted_not_read() {
    let answer = r#"{"turns": [{"start": "0:00.1", "end": "0:00.9", "text": "Good morning."}]}"#;
    let dir = workdir(
        "not-decoded-model",
        &[("bars", answer), ("bars_media_1", answer)],
    );
    let one = dir.join("answers/bars_media_1.json");
    std::fs::rename(dir.join("answers/bars_media_1_media.json"), one).unwrap();
    std::fs::copy(fixture("bars.mp4"), dir.join("bars.mp4")).unwrap();
    let args = ["convert", "bars.mp4", "--split=frames", "-f", "doco"];
    let args = [&args[..], &["--tier-results", "answers"]].concat();
    // The speech from the model, then from subtitles.
    for speech in ["Good morning.", "First line."] {
        let (doco, err) = ok(&fdoc_without_ffmpeg(&dir, &args));
        assert!(doco.contains(speech), "{err}");
        assert_eq!(doco.matches("PictureNotRead").count(), 1, "{doco}");
        // Decoded, and none of its frames read.
        if ffmpeg() {
            let (doco, err) = ok(&fdoc(&dir, &args));
            assert!(doco.contains("frame-1.jpg"), "{err}");
            assert_eq!(doco.matches("PictureNotRead").count(), 1, "{doco}");
        }
        std::fs::write(dir.join("bars.srt"), SEG_SRT).unwrap();
    }
}

/// Beside subtitles, with no model to send it to.
#[test]
fn a_frame_whose_text_is_seen_and_not_read_is_listed() {
    if !ffmpeg() {
        return;
    }
    let dir = workdir("unsure-frames", &[]);
    let video = slides(&dir);
    std::fs::write(dir.join("slides.srt"), SEG_SRT).unwrap();
    let words = dir.join("words");
    // The first two, whose figure is kept of one; and one with no word.
    let frame = |n: usize, words: &str| {
        let read = format!(r#"{{"width": 320, "height": 180, "words": [{words}]}}"#);
        std::fs::write(dir.join(format!("words/slides_m{n}.json")), read).unwrap();
    };
    let unsure = r#"{"text": "Quarterly", "box": [20, 20, 200, 40], "conf": 0.5}"#;
    (1..3).for_each(|n| frame(n, unsure));
    frame(3, "");
    let args = ["--ocr-words", words.to_str().unwrap(), "-f", "doco"];
    let read = || {
        ok(&convert(
            &dir,
            &video,
            &[&args[..], &["--split=frames"]].concat(),
        ))
    };
    let (doco, err) = read();
    assert!(doco.contains("doc:unreadImages"), "{doco}");
    assert_eq!(doco.matches("\"reason\": \"NotRead\"").count(), 1, "{doco}");
    assert!(
        err.contains("2 frame(s) hold text read too unsurely"),
        "{err}"
    );
    assert!(!err.contains("were not read"), "{err}");
    assert!(!doco.contains("PictureNotRead"), "{doco}");
    // Of none is anything read.
    (1..60).for_each(|n| frame(n, unsure));
    assert!(read().0.contains("PictureNotRead"));
}

#[test]
fn a_flag_that_asks_for_what_this_machine_cannot_read_says_so() {
    let dir = workdir("flags", &[]);
    let video = slides(&dir);
    std::fs::write(dir.join("slides.srt"), SEG_SRT).unwrap();
    let run = |extra: &[&str]| convert(&dir, &video, &[extra, &["-f", "text"]].concat());
    for cut in [
        &[][..],
        &["--split=segments"],
        &["--split=frames"],
        &["--max-part-seconds", "9"],
    ] {
        let err = failed(&run(&[&["--on-screen"], cut].concat()));
        assert!(err.contains("--mode ocr"), "{err}");
    }
    // Only a model describes a shot.
    let err = failed(&run(&["--describe-shots"]));
    assert!(err.contains("multimodal model"), "{err}");
    let (_, err) = ok(&run(&["--split"]));
    assert!(
        err.contains("--split=segments cuts a recording for a model"),
        "{err}"
    );
    let (_, err) = ok(&run(&["--max-part-seconds", "30"]));
    assert!(err.contains("--max-part-seconds cuts"), "{err}");
    let (_, err) = ok(&run(&[]));
    assert!(!err.contains("cuts a recording"), "{err}");
    // Sound alone shows nothing.
    std::fs::copy(fixture("tone.mp3"), dir.join("tone.mp3")).unwrap();
    std::fs::write(dir.join("tone.srt"), SEG_SRT).unwrap();
    let args = ["--on-screen", "--split=frames", "-f", "text"];
    let (_, err) = ok(&convert(&dir, &dir.join("tone.mp3"), &args));
    assert!(err.contains("no picture shows no text"), "{err}");
    assert!(err.contains("--split=frames cuts a recording"), "{err}");
}

/// A video with no sound track, which Whisper has nothing to hear of: its
/// picture is read where it is asked for, and no Whisper model is opened.
#[cfg(feature = "whisper")]
#[test]
fn where_whisper_hears_the_picture_is_read_only_where_asked_for() {
    if !ffmpeg() {
        return;
    }
    let dir = workdir("whisper-silent", &[]);
    let video = slides(&dir);
    let words = dir.join("words");
    let whisper = ["--transcribe", "whisper", "--whisper-model", "none.bin"];
    let words = ["--ocr-words", words.to_str().unwrap(), "-f", "doco"];
    let with = |extra: &[&'static str]| [&whisper[..], &words, extra].concat();
    let asked = with(&["--on-screen", "--describe-shots"]);
    let (doco, err) = ok(&convert(&dir, &video, &asked));
    assert_eq!(timed(&doco).0.len(), SLIDES.len() + 1, "{doco}");
    assert!(err.contains("no shot is described"), "{err}");
    let (doco, _) = ok(&convert(&dir, &video, &with(&["--split=frames"])));
    assert_eq!(timed(&doco), (timed(&doco).0, 6), "{doco}");
    assert_eq!(timed(&doco).0.len(), SLIDES.len() + 1, "{doco}");
    // Its frames' text given by a model already, in place of OCR.
    let block = r#"[{"parsing_res_list": [{"block_label": "text", "block_content": "Quarterly results"}]}]"#;
    std::fs::write(dir.join("answers/slides_m1.json"), block).unwrap();
    let given = ["--on-screen", "--tier-results", "answers", "-f", "doco"];
    let given = [&whisper[..], &given].concat();
    let (doco, _) = ok(&convert(
        &dir,
        &video,
        &[&given[..], &["--split=frames"]].concat(),
    ));
    assert!(doco.contains("Quarterly results"), "{doco}");
    // They are by frame, which is not asked for here.
    let err = failed(&convert(&dir, &video, &given));
    assert!(err.contains("--on-screen: the text a video shows"), "{err}");
    // Not asked for, there is only the sound it does not have, though OCR is
    // set up.
    let err = failed(&convert(&dir, &video, &with(&[])));
    assert!(err.contains("no sound track to hear; --on-screen"), "{err}");
}

/// What `--on-screen` needs is looked for before the Whisper model, here a
/// file that is not there, is opened.
#[cfg(feature = "whisper")]
#[test]
fn on_screen_that_cannot_be_honoured_is_an_error_before_anything_is_heard() {
    let dir = workdir("whisper-asked", &[]);
    let video = fixture("bars.mp4");
    let video = video.to_str().unwrap();
    let hear = ["convert", video, "--whisper-model", "none.bin"];
    let hear = [&hear[..], &["--transcribe", "whisper", "--on-screen"]].concat();
    let err = failed(&fdoc(&dir, &hear));
    assert!(err.contains("--on-screen: the text a video shows"), "{err}");
    assert!(!err.contains("none.bin"), "{err}");
    let words = [&hear[..], &["--ocr-words", "."]].concat();
    let err = failed(&fdoc_without_ffmpeg(&dir, &words));
    assert!(err.contains("frames are decoded by ffmpeg"), "{err}");
    assert!(!err.contains("none.bin"), "{err}");
    // Of sound alone there is no frame to decode: not the reason given.
    let tone = fixture("tone.mp3");
    let sound = [&["convert", tone.to_str().unwrap()], &words[2..]].concat();
    let err = failed(&fdoc_without_ffmpeg(&dir, &sound));
    assert!(!err.contains("frames are decoded"), "{err}");
    assert!(err.contains("no picture shows no text"), "{err}");
}

/// Counted from its file, here larger than any machine's memory and not
/// opened: the recordings have subtitles.
#[cfg(all(feature = "whisper", target_os = "linux"))]
#[test]
fn a_batch_of_recordings_whisper_hears_sets_aside_what_it_may_take() {
    let dir = workdir("whisper-batch", &[]);
    let model = std::fs::File::create(dir.join("ggml-small.bin")).unwrap();
    // The most one file of ext4 holds is 16 TiB.
    model.set_len(8 << 40).unwrap();
    std::fs::create_dir_all(dir.join("in")).unwrap();
    for name in ["a.mkv", "b.mkv"] {
        std::fs::copy(fixture("subs.mkv"), dir.join("in").join(name)).unwrap();
    }
    let batch = ["convert", "in", "--out-dir", "out", "-j", "2", "-f", "text"];
    let whisper = [
        "--transcribe",
        "whisper",
        "--whisper-model",
        "ggml-small.bin",
    ];
    let (_, err) = ok(&fdoc(&dir, &[&batch[..], &whisper].concat()));
    assert!(err.contains("-j 2 lowered to 1"), "{err}");
    assert!(err.contains("set aside for Whisper"), "{err}");
    let (_, err) = ok(&fdoc(&dir, &batch));
    assert!(!err.contains("lowered"), "{err}");
    // With no recording, nothing is set aside.
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    for name in ["a.txt", "b.txt"] {
        std::fs::write(dir.join("notes").join(name), "Notes.").unwrap();
    }
    let notes = [&["convert", "notes"], &batch[2..], &whisper].concat();
    let (_, err) = ok(&fdoc(&dir, &notes));
    assert!(!err.contains("lowered"), "{err}");
    let saved = ["--attachments", "saved", "--parse-attachments"];
    let attached = [&notes[..], &saved].concat();
    let (_, err) = ok(&fdoc(&dir, &attached));
    assert!(!err.contains("lowered"), "{err}");
    // An e-mail may carry one, which is not looked for.
    std::fs::create_dir_all(dir.join("mail")).unwrap();
    let mkv = std::fs::read(fixture("subs.mkv")).unwrap();
    for name in ["a.eml", "b.eml"] {
        std::fs::write(dir.join("mail").join(name), eml_with("talk.mkv", &mkv)).unwrap();
    }
    let mail = [&["convert", "mail"], &batch[2..], &whisper].concat();
    let (_, err) = ok(&fdoc(&dir, &mail));
    assert!(!err.contains("lowered"), "{err}");
    let (_, err) = ok(&fdoc(&dir, &[&mail[..], &saved].concat()));
    assert!(err.contains("set aside for Whisper"), "{err}");
    // Not what hears them, it may still be asked the language they are in,
    // with its detector and where no one said it.
    std::fs::create_dir_all(dir.join("told")).unwrap();
    for name in ["a.mkv", "b.mkv"] {
        std::fs::copy(fixture("tracks.mkv"), dir.join("told").join(name)).unwrap();
    }
    let tells = ["--transcribe", "model", "--whisper-model", "ggml-small.bin"];
    let tells = [&["convert", "told"], &batch[2..], &tells].concat();
    let (_, err) = ok(&fdoc(&dir, &tells));
    assert!(!err.contains("lowered"), "{err}");
    std::fs::write(
        dir.join("home/config.toml"),
        "[whisper]\nvad = \"vad.bin\"\n",
    )
    .unwrap();
    let (_, err) = ok(&fdoc(&dir, &tells));
    assert!(err.contains("set aside for Whisper"), "{err}");
    let said = [&tells[..], &["--whisper-language", "en"]].concat();
    let (_, err) = ok(&fdoc(&dir, &said));
    assert!(!err.contains("lowered"), "{err}");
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
        err.contains("0 of 1 attached file(s) converted")
            && err.contains("a recording is read with `--mode vlm`"),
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
/// a WAV of a gigabyte whose silence is a hole in the file, read with a
/// quarter of that to hold things in (Linux's limit leaves a mapping out).
#[test]
fn a_large_recording_is_read_where_it_lies() {
    let d = workdir("large", &[]);
    let data: u32 = 1 << 30;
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
    let args = ["convert", wav.to_str().unwrap(), "-f", "md"];
    let (out, _) = ok(&match cfg!(target_os = "linux") {
        true => Command::new("sh")
            .args(["-c", "ulimit -d 262144; exec \"$0\" \"$@\""])
            .arg(env!("CARGO_BIN_EXE_fdoc"))
            .args(args)
            .current_dir(&d)
            .env("FDOC_HOME", d.join("home"))
            .env("RAYON_NUM_THREADS", "2")
            .output()
            .expect("run fdoc"),
        false => fdoc(&d, &args),
    });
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
    let whole = ["--whisper-model", &model, "-f", "doco"];
    let whole = [&whole[..], &["--transcript", "model"]].concat();
    let (out, err) = ok(&convert(&d, &file, &whole));
    // The language it is heard in is a guess, which is said; one given is not.
    let guess = "heard in en to its end";
    assert!(
        err.contains(guess) && err.contains("--whisper-language"),
        "{err}"
    );
    let (_, err) = ok(&convert(
        &d,
        &file,
        &[&whole[..], &["--whisper-language", "en"]].concat(),
    ));
    assert!(!err.contains(guess), "{err}");
    assert!(out.contains("\"engine\": \"whisper\""), "{out}");
    assert!(out.contains("\"decoder\": \"ffmpeg "), "{out}");
    assert!(out.contains("noon"), "{out}");
    // The same speech under a picture, which is read beside it where it is
    // asked for, on one timeline.
    let talk = d.join("talk.mkv");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-i", file.to_str().unwrap(), "-f", "lavfi"])
        .args(["-i", "color=c=white:s=64x64:r=2:d=4.5", "-map", "1:v"])
        .args(["-map", "0:a", "-c:v", "mpeg4", "-c:a", "copy"])
        .arg(&talk)
        .status()
        .unwrap();
    assert!(made.success());
    let hear = ["--whisper-model", &model, "-f", "doco"];
    let (out, err) = ok(&convert(&d, &talk, &hear));
    assert!(
        out.contains("noon") && out.contains("PictureNotRead"),
        "{out}"
    );
    assert_eq!(err.matches("--on-screen reads it").count(), 1, "{err}");
    let word = r#"{"coords": "px", "width": 64, "height": 64, "words":
        [{"text": "Harbour news", "box": [2, 20, 60, 30], "conf": 0.98}]}"#;
    let words = d.join("words");
    std::fs::create_dir_all(&words).unwrap();
    std::fs::write(words.join("talk_m1.json"), word).unwrap();
    let hear = [&hear[..], &["--ocr-words", words.to_str().unwrap()]].concat();
    let (out, err) = ok(&convert(&d, &talk, &hear));
    assert!(
        !out.contains("Harbour news") && out.contains("PictureNotRead"),
        "{out}"
    );
    assert_eq!(err.matches("--on-screen reads it").count(), 1, "{err}");
    let hear = [&hear[..], &["--on-screen"]].concat();
    let (out, _) = ok(&convert(&d, &talk, &hear));
    let texts = timed(&out).0;
    assert!(texts.iter().any(|t| t.0 == "Harbour news"), "{texts:?}");
    assert!(out.contains("noon"), "{out}");
    assert!(out.contains("\"engine\": \"whisper\""), "{out}");
    assert!(!out.contains("PictureNotRead"), "{out}");
    // Cut short, its file says so and its sound and picture do: said once.
    let data = std::fs::read(&talk).unwrap();
    let half = d.join("half.mkv");
    std::fs::write(&half, &data[..data.len() / 2]).unwrap();
    let (out, err) = ok(&convert(&d, &half, &hear));
    assert!(err.contains("cut short: it states 4 s"), "{err}");
    let about = |l: &&str| {
        ["short", "ends before", "errors", "damaged", "no frame is"]
            .iter()
            .any(|w| l.contains(w))
    };
    assert_eq!(err.lines().filter(about).count(), 1, "{err}");
    assert!(out.contains("CutShort"), "{out}");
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

/// One recording is heard at a time: others wait, and take no core from it.
#[cfg(feature = "whisper")]
#[test]
fn whisper_leaves_cores_to_other_files_and_not_to_other_recordings() {
    if !ffmpeg() {
        return;
    }
    let d = workdir("threads", &[]);
    let media = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fluree-doc-media/tests/fixtures");
    for name in ["a.mp3", "b.mp3", "c.mp3"] {
        std::fs::copy(media.join("tone.mp3"), d.join(name)).unwrap();
    }
    std::fs::write(d.join("notes.md"), "Some notes.").unwrap();
    // The threads it says it opens with: its model is not there to be.
    let threads = |files: &[&str]| -> usize {
        let whisper = ["--transcribe", "whisper", "--whisper-model", "none.bin"];
        let batch = ["-v", "-j", "3", "--out-dir", "out"];
        let args = [&["convert"], files, &whisper, &batch].concat();
        let out = fdoc(&d, &args);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        let said = err.lines().find_map(|l| l.strip_prefix("Whisper: "));
        let said = said.and_then(|l| l.split(' ').next()?.parse().ok());
        said.unwrap_or_else(|| panic!("{err}"))
    };
    let alone = threads(&["a.mp3"]);
    assert_eq!(threads(&["a.mp3", "b.mp3", "c.mp3"]), alone);
    assert_eq!(threads(&["a.mp3", "b.mp3", "notes.md"]), alone.min(2));
}

#[cfg(feature = "whisper")]
#[test]
fn a_language_whisper_does_not_know_is_said_once() {
    let d = workdir("unknown", &[]);
    std::fs::write(d.join("a.mp3"), "").unwrap();
    let whisper = ["--transcribe", "whisper", "--whisper-model", "none.bin"];
    let flags = ["convert", "a.mp3", "--whisper-language", "zz"];
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../fluree-doc-media/tests/fixtures/tone.mp3");
    std::fs::copy(file, d.join("a.mp3")).unwrap();
    let out = fdoc(&d, &[&flags[..], &whisper].concat());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("is not a language Whisper knows"), "{err}");
    assert_eq!(err.lines().count(), 1, "{err}");
}

/// What a provider's service is asked, counted: every request goes through
/// a proxy that takes none.
#[cfg(feature = "whisper")]
struct Asked {
    port: u16,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(feature = "whisper")]
impl Asked {
    /// Counting from now, the provider configured in `dir`.
    fn of(dir: &Path) -> Asked {
        let key = dir.join("key.txt");
        std::fs::write(&key, "no-key").unwrap();
        let config = format!(
            "[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\napi_key_file = {key:?}\n"
        );
        std::fs::write(dir.join("home/config.toml"), config).unwrap();
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = proxy.local_addr().unwrap().port();
        let calls = std::sync::Arc::<std::sync::atomic::AtomicUsize>::default();
        let counted = std::sync::Arc::clone(&calls);
        std::thread::spawn(move || {
            use std::io::Write;
            for asked in proxy.incoming() {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = asked.map(|mut a| a.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n"));
            }
        });
        Asked { port, calls }
    }

    /// The environment that has each request made here.
    fn env(proxy: &str) -> Vec<(&str, Option<&str>)> {
        let proxies = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
        let mut env: Vec<_> = proxies.iter().map(|v| (*v, Some(proxy))).collect();
        env.extend([("NO_PROXY", None), ("no_proxy", None)]);
        env
    }

    fn proxy(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Runs `fdoc` with `args`.
    fn run(&self, dir: &Path, args: &[&str]) -> Output {
        run_with(dir, args, &Asked::env(&self.proxy()))
    }

    /// Whether `fdoc` with `args` makes a request: stopped at the first, which
    /// it would make again and again.
    fn is_asked_by(&self, dir: &Path, args: &[&str]) -> bool {
        let before = self.calls();
        let mut run = command(dir, args, &Asked::env(&self.proxy()))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("run fdoc");
        while self.calls() == before {
            if run.try_wait().unwrap().is_some() {
                return self.calls() > before;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = run.kill();
        let _ = run.wait();
        true
    }
}

/// A provider is configured and would be sent a frame OCR reads unsurely, or
/// the recording: where Whisper hears it, no request is made, whatever else
/// is asked for, of a file as of one an e-mail carries.
#[cfg(feature = "whisper")]
#[test]
fn what_whisper_hears_is_sent_to_no_model_whatever_the_flags() {
    if !ffmpeg() {
        return;
    }
    let dir = workdir("private", &[]);
    // Its frames large enough to be sent a model, and drawn as lines of words
    // are: declined, else ("Small", "NotTexty").
    let lines = "color=white:s=640x360:r=5:d=12,format=gray,geq=\
                 lum='if(lt(mod(Y,24),12)*lt(mod(X,9),3)*gt(mod(X,70),12),0,255)'";
    let video = dir.join("slides.mp4");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .args([lines, "-c:v", "mpeg4", "-q:v", "2"])
        .arg(&video)
        .status();
    assert!(made.unwrap().success());
    std::fs::create_dir_all(dir.join("words")).unwrap();
    let unsure = r#"{"width": 640, "height": 360, "words":
        [{"text": "Quarterly", "box": [20, 20, 400, 80], "conf": 0.5}]}"#;
    for n in 1..60 {
        std::fs::write(dir.join(format!("words/slides_m{n}.json")), unsure).unwrap();
    }
    let mail = eml_with("slides.mp4", &std::fs::read(&video).unwrap());
    std::fs::write(dir.join("mail.eml"), mail).unwrap();
    let asked = Asked::of(&dir);
    let words = ["--ocr-words", "words", "-f", "text"];
    let of = |what: &[&str]| [&["convert"], what, &words[..]].concat().join("\n");
    let asks = |what: &[&str]| {
        let args = of(what);
        asked.is_asked_by(&dir, &args.split('\n').collect::<Vec<_>>())
    };
    let mail = |saved| ["mail.eml", "--attachments", saved, "--parse-attachments"];
    // Asked of the model, it is sent: the frames among the rest, where the
    // speech is its subtitles'.
    assert!(asks(&[
        "slides.mp4",
        "--transcribe",
        "model",
        "--mode",
        "vlm"
    ]));
    assert!(asks(&[&mail("saved")[..], &["--mode", "vlm"]].concat()));
    std::fs::write(dir.join("slides.srt"), SEG_SRT).unwrap();
    assert!(asks(&["slides.mp4", "--split=frames", "--mode", "vlm"]));
    let whisper = ["--transcribe", "whisper", "--whisper-model", "none.bin"];
    let before = asked.calls();
    for flags in [
        &[][..],
        &["--on-screen"],
        &["--on-screen", "--describe-shots"],
        &["--on-screen", "--split=frames"],
        &["--on-screen", "--split=segments"],
        &["--split=frames"],
        &["--split=frames", "--describe-shots"],
        &["--split", "--max-part-seconds", "9"],
        &["--no-split", "--describe-shots"],
        &["--transcript", "model", "--split=frames"],
        &["--transcript", "subtitles", "--on-screen"],
    ] {
        let modes = [
            ("a", &[][..]),
            ("b", &["--mode", "ocr"]),
            ("c", &["--mode", "vlm"]),
            ("d", &["--escalate"]),
        ];
        std::thread::scope(|s| {
            for (saved, mode) in modes {
                // Its speech its subtitles', then Whisper's, though it has none.
                for input in [&["slides.mp4"][..], &mail(saved)] {
                    let args = of(&[input, &whisper, flags, mode].concat());
                    let (asked, dir) = (&asked, &dir);
                    s.spawn(move || {
                        let out = asked.run(dir, &args.split('\n').collect::<Vec<_>>());
                        let err = String::from_utf8_lossy(&out.stderr);
                        assert_eq!(asked.calls(), before, "{args}: {err}");
                        assert!(!err.contains("unexpected argument"), "{args}: {err}");
                    });
                }
            }
        });
    }
    // Nor of one whose subtitles are its speech and no picture is asked for,
    // or none may be sent: outside mode vlm OCR reads it here.
    for what in [
        &["--mode", "vlm"][..],
        &["--on-screen", "--mode", "ocr"],
        &["--on-screen", "--no-escalate"],
    ] {
        let what = [&["slides.mp4"][..], what].concat();
        assert!(!asks(&what), "{what:?}");
    }
}
