//! The built-in engine end to end, on a real model: ignored by `cargo
//! test`, as the models are not in the repository. Run with a model fetched
//! by `tools/whisper-assets/fetch.py` (tiny is enough):
//!
//! ```sh
//! FDOC_WHISPER_MODEL=~/assets/whisper/ggml-tiny.bin \
//! FDOC_WHISPER_VAD=~/assets/whisper/ggml-silero-v6.2.0.bin \
//!   cargo test -p fluree-doc-speech --features whisper --test whisper_engine -- --ignored
//! ```
//!
//! The fixtures are decoded by the ffmpeg installed, which they need.
//! `FDOC_WHISPER_VAD` is optional; the tests that need it say so and pass
//! without it.
#![cfg(feature = "whisper")]

use fluree_doc_ffmpeg::{Demuxer, Ffmpeg, Input, Track};
use fluree_doc_speech::whisper::{WhisperEngine, WhisperOptions};
use fluree_doc_speech::{
    detect_language, transcribe, Options, Samples, SpeechEngine, Transcript, SAMPLE_RATE,
};
use std::path::PathBuf;
use std::sync::OnceLock;

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// One engine for every test: a model is loaded once.
fn engine(vad: bool) -> &'static WhisperEngine {
    static PLAIN: OnceLock<WhisperEngine> = OnceLock::new();
    static WITH_VAD: OnceLock<Option<WhisperEngine>> = OnceLock::new();
    let model =
        || var("FDOC_WHISPER_MODEL").expect("set FDOC_WHISPER_MODEL to a pinned ggml model");
    let options = |vad| WhisperOptions {
        threads: 4,
        vad,
        ..WhisperOptions::default()
    };
    if vad {
        if let Some(e) = WITH_VAD.get_or_init(|| {
            var("FDOC_WHISPER_VAD")
                .map(|v| WhisperEngine::open(&model(), &options(Some(v))).unwrap())
        }) {
            return e;
        }
    }
    PLAIN.get_or_init(|| WhisperEngine::open(&model(), &options(None)).unwrap())
}

/// The sound of a fixture, decoded.
fn sound(name: &str) -> Vec<f32> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let ffmpeg = Ffmpeg::find(None, Default::default()).unwrap();
    let demuxer = if name.ends_with(".mp3") {
        Demuxer::Mp3
    } else {
        Demuxer::Mov
    };
    let input = Input::file(&path, demuxer);
    let mut pcm = ffmpeg.pcm(&input, Track::Nth(0), 60_000).unwrap();
    let mut out = Vec::new();
    while pcm.read(&mut out).unwrap() > 0 {}
    out
}

fn heard(name: &str, vad: bool) -> Transcript {
    let pcm = sound(name);
    transcribe(&mut Samples::new(&pcm), engine(vad), &Options::default()).unwrap()
}

fn words(t: &Transcript) -> String {
    t.segments
        .iter()
        .map(|s| s.text.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
#[ignore = "needs a Whisper model: FDOC_WHISPER_MODEL"]
fn spoken_words_are_heard_in_english_and_timed_within_the_recording() {
    // "The harbour opens at nine in the morning, and the last ship leaves
    // at noon.", synthesised (tests/fixtures/README.md).
    for name in ["speech.mp3", "speech.mp4"] {
        let t = heard(name, false);
        let w = words(&t);
        // Words the tiny model hears in both (it writes "nine" as "9", or
        // hears "at nine" as "that night", and "ship" as "should").
        for word in ["harbo", "morning", "last", "leave", "noon"] {
            assert!(w.contains(word), "{name}: {word:?} not in {w:?}");
        }
        assert_eq!(t.language.as_deref(), Some("en"), "{name}");
        assert!(
            (4_400..=4_600).contains(&t.duration_ms),
            "{name}: {}",
            t.duration_ms
        );
        for s in &t.segments {
            assert!(
                s.start_ms <= s.end_ms && s.end_ms <= t.duration_ms,
                "{name}: {s:?}"
            );
        }
        assert_eq!(
            engine(false).model(),
            std::path::Path::new(&var("FDOC_WHISPER_MODEL").unwrap())
                .file_name()
                .and_then(|n| n.to_str())
        );
    }
}

#[test]
#[ignore = "needs a Whisper model: FDOC_WHISPER_MODEL"]
fn the_language_asked_for_is_the_one_heard_in() {
    let pcm = sound("speech.mp3");
    let o = Options::default().with_language(Some("en")).unwrap();
    let t = transcribe(&mut Samples::new(&pcm), engine(false), &o).unwrap();
    assert_eq!(t.language.as_deref(), Some("en"));
    let e = engine(false).hear(&[0.0; 16_000], Some("xx")).unwrap_err();
    assert!(e.contains("not a language Whisper knows"), "{e}");
}

#[test]
#[ignore = "needs a Whisper model: FDOC_WHISPER_MODEL"]
fn silence_is_heard_as_no_speech() {
    // Ten seconds of silence, and of a faint hiss (-50 dBFS): nothing
    // placed, with the detector or without.
    let silence = vec![0.0f32; 10 * SAMPLE_RATE as usize];
    let hiss: Vec<f32> = (0..10 * SAMPLE_RATE as usize)
        .map(|i| 0.003 * (((i * 7919) % 1000) as f32 / 500.0 - 1.0))
        .collect();
    let t = transcribe(&mut Samples::new(&hiss), engine(false), &Options::default()).unwrap();
    assert!(t.segments.is_empty(), "hiss: {:?}", t.segments);
    let t = transcribe(
        &mut Samples::new(&silence),
        engine(false),
        &Options::default(),
    )
    .unwrap();
    assert!(t.segments.is_empty(), "{:?}", t.segments);
    let t = transcribe(
        &mut Samples::new(&silence),
        engine(true),
        &Options::default(),
    )
    .unwrap();
    assert!(t.segments.is_empty(), "with the detector: {:?}", t.segments);
}

/// Run again on its own, the one test of its process: it counts its threads.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a Whisper model: FDOC_WHISPER_MODEL"]
fn the_detector_takes_one_thread_whatever_is_asked_for() {
    use std::sync::atomic::{AtomicBool, Ordering};
    const ALONE: &str = "FDOC_TEST_ALONE";
    if var("FDOC_WHISPER_VAD").is_none() {
        return;
    }
    if var(ALONE).is_none() {
        let name = "the_detector_takes_one_thread_whatever_is_asked_for";
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--ignored", "--nocapture"])
            .env(ALONE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{said}");
        return;
    }
    let options = WhisperOptions {
        threads: 8,
        vad: var("FDOC_WHISPER_VAD"),
        ..WhisperOptions::default()
    };
    let engine = WhisperEngine::open(&var("FDOC_WHISPER_MODEL").unwrap(), &options).unwrap();
    let running = || std::fs::read_dir("/proc/self/task").unwrap().count();
    // A hiss holds no speech: the detector alone hears it.
    let hiss: Vec<f32> = (0..60 * SAMPLE_RATE as usize)
        .map(|i| 0.01 * (((i * 7919) % 1000) as f32 / 500.0 - 1.0))
        .collect();
    let done = AtomicBool::new(false);
    std::thread::scope(|s| {
        let most = s.spawn(|| {
            let mut most = 0;
            while !done.load(Ordering::Relaxed) {
                most = most.max(running());
            }
            most
        });
        let before = running();
        let heard = engine.hear(&hiss, Some("en")).unwrap();
        done.store(true, Ordering::Relaxed);
        assert!(heard.segments.is_empty());
        assert_eq!(most.join().unwrap(), before);
    });
}

#[test]
#[ignore = "needs a Whisper model: FDOC_WHISPER_MODEL"]
fn speech_in_a_long_silence_is_heard_across_windows_at_its_time() {
    // The sentence at 70 s into two minutes of silence, heard in windows of
    // a minute: found in the second, at its time from the start.
    let pcm = sound("speech.mp3");
    let mut long = vec![0.0f32; 70 * SAMPLE_RATE as usize];
    long.extend_from_slice(&pcm);
    long.resize(120 * SAMPLE_RATE as usize, 0.0);
    let o = Options {
        window_ms: 60_000,
        ..Options::default()
    };
    for vad in [false, true] {
        let t = transcribe(&mut Samples::new(&long), engine(vad), &o).unwrap();
        let w = words(&t);
        assert!(w.contains("noon"), "{w:?}");
        // Heard once: not repeated into the silence after it.
        assert_eq!(w.matches("noon").count(), 1, "{w:?}");
        let first = t.segments.first().unwrap();
        // With the detector, the speech is timed where it is. Without it,
        // Whisper may time it from the start of the silence before it (here
        // the second window's, at 60 s): it times the stretches it writes, not
        // the words in them.
        let from = if vad { 69_000 } else { 60_000 };
        assert!(
            (from..=72_000).contains(&first.start_ms),
            "vad {vad}: {first:?}"
        );
        assert!(
            first.end_ms >= 73_000 && first.end_ms <= 76_000,
            "vad {vad}: {first:?}"
        );
        assert!(t.windows >= 2);
    }
}

#[test]
#[ignore = "needs a Whisper model: FDOC_WHISPER_MODEL"]
fn the_language_spoken_is_told_past_silence_and_music_which_have_none() {
    let mut pcm = vec![0.0f32; 70 * SAMPLE_RATE as usize];
    pcm.extend(sound("speech.mp3"));
    let told = |pcm: &[f32], vad| detect_language(&mut Samples::new(pcm), engine(vad)).unwrap();
    let silence = vec![0.0f32; 30 * SAMPLE_RATE as usize];
    // A minute of a chord: Whisper gives it a language, so without a detector
    // to say it is no speech none is told.
    let chord: Vec<f32> = (0..60 * SAMPLE_RATE)
        .map(|i| i as f32 / SAMPLE_RATE as f32 * std::f32::consts::TAU)
        .map(|t| 0.2 * ((262.0 * t).sin() + (330.0 * t).sin() + (392.0 * t).sin()))
        .collect();
    let opening = [&chord[..], &sound("speech.mp3")].concat();
    for pcm in [&pcm, &silence, &chord, &opening] {
        assert_eq!(told(pcm, false), None);
    }
    if engine(true).vad().is_none() {
        eprintln!("SKIPPED, no language is told without a detector: set FDOC_WHISPER_VAD");
        return;
    }
    assert_eq!(told(&pcm, true).as_deref(), Some("en"));
    assert_eq!(told(&opening, true).as_deref(), Some("en"));
    assert_eq!(told(&silence, true), None);
    assert_eq!(told(&chord, true), None);
}
