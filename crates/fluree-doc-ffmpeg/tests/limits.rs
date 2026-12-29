//! What a run is held to, shown on programs that stand for an ffmpeg gone
//! wrong (`fake/`): shell scripts, so on Unix alone.
#![cfg(unix)]

use fluree_doc_ffmpeg::{Demuxer, Error, Ffmpeg, Input, Limits, Track};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn fake(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fake")
        .join(name)
}

fn found(name: &str, limits: Limits) -> Ffmpeg {
    Ffmpeg::find(Some(&fake(name)), limits).unwrap()
}

fn input() -> Input<'static> {
    Input::file(Path::new("any.wav"), Demuxer::Wav)
}

/// Reads a run to its end: the samples, and the error it ended in.
fn all(ffmpeg: &Ffmpeg) -> (Vec<f32>, Option<Error>) {
    let mut samples = Vec::new();
    let mut pcm = ffmpeg.pcm(&input(), Track::Nth(0), 1000).unwrap();
    loop {
        match pcm.read(&mut samples) {
            Ok(0) => return (samples, None),
            Ok(_) => {}
            Err(e) => return (samples, Some(e)),
        }
    }
}

fn short(wait: Duration) -> Limits {
    Limits {
        wait,
        ..Limits::default()
    }
}

#[test]
fn a_program_that_is_not_ffmpeg_or_is_too_old_is_refused() {
    let e = Ffmpeg::find(Some(&fake("other")), Limits::default()).unwrap_err();
    assert!(matches!(e, Error::NotRunnable { .. }), "{e}");
    let e = Ffmpeg::find(Some(&fake("old")), Limits::default()).unwrap_err();
    assert!(matches!(e, Error::TooOld { .. }), "{e}");
    assert!(e.to_string().contains("5.1 or later"), "{e}");
    let unrunnable = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let e = Ffmpeg::find(Some(&unrunnable), Limits::default()).unwrap_err();
    assert!(matches!(e, Error::NotRunnable { .. }), "{e}");
}

#[test]
fn one_that_gives_nothing_is_stopped_at_the_wait() {
    let ffmpeg = found("hangs", short(Duration::from_millis(500)));
    let start = Instant::now();
    let (samples, e) = all(&ffmpeg);
    assert!(samples.is_empty());
    assert_eq!(e, Some(Error::TimedOut(Duration::from_millis(500))));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_time_the_caller_takes_is_not_the_wait() {
    let ffmpeg = found("floods", short(Duration::from_millis(400)));
    let mut pcm = ffmpeg.pcm(&input(), Track::Nth(0), 1000).unwrap();
    let mut samples = Vec::new();
    assert!(pcm.read(&mut samples).unwrap() > 0);
    std::thread::sleep(Duration::from_millis(1000));
    assert!(pcm.read(&mut samples).unwrap() > 0);
}

#[test]
fn what_is_taken_of_one_that_gives_without_end_is_bounded() {
    let ffmpeg = found("floods", Limits::default());
    let e = ffmpeg.flac(&input(), Track::Nth(0), 1 << 20).unwrap_err();
    assert_eq!(e, Error::TooMuch(1 << 20));
}

#[test]
fn one_that_fails_gives_what_it_read_and_says_why() {
    let (samples, e) = all(&found("fails", Limits::default()));
    assert_eq!(samples, [0.5]);
    assert_eq!(
        e,
        Some(Error::Failed("aac: the first error; the second".into()))
    );
}

#[test]
fn dropped_it_is_killed_with_what_it_started() {
    let ffmpeg = found("leaves-a-child", Limits::default());
    let mut pcm = ffmpeg.pcm(&input(), Track::Nth(0), 1000).unwrap();
    pcm.read(&mut Vec::new()).unwrap();
    let start = Instant::now();
    let child: libc::pid_t = loop {
        if let Some(said) = pcm.errors().1 {
            break said.strip_prefix("child ").unwrap().parse().unwrap();
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    };
    // SAFETY: signal 0 asks whether the process is there.
    let there = || unsafe { libc::kill(child, 0) } == 0;
    assert!(there());
    drop(pcm);
    // It is left to init, which takes a moment to wait for it.
    let start = Instant::now();
    while there() && !is_zombie(child) {
        assert!(start.elapsed() < Duration::from_secs(10), "{child} lives");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn what_it_leaves_running_once_it_has_ended_is_killed() {
    let ffmpeg = found("ends-before-its-child", Limits::default());
    let mut pcm = ffmpeg.pcm(&input(), Track::Nth(0), 1000).unwrap();
    let start = Instant::now();
    while pcm.read(&mut Vec::new()).unwrap() > 0 {}
    assert!(start.elapsed() < Duration::from_secs(10));
    let said = pcm.errors().1.unwrap();
    let child: libc::pid_t = said.strip_prefix("child ").unwrap().parse().unwrap();
    // SAFETY: signal 0 asks whether the process is there.
    while unsafe { libc::kill(child, 0) } == 0 && !is_zombie(child) {
        assert!(start.elapsed() < Duration::from_secs(10), "{child} lives");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Dead and not waited for yet, where that can be told.
fn is_zombie(pid: libc::pid_t) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(") Z "))
}

#[test]
fn it_is_given_no_environment_and_the_input_as_an_absolute_file() {
    std::env::set_var("FFREPORT", "file=/nowhere");
    let ffmpeg = found("says-its-environment", Limits::default());
    let e = all(&ffmpeg).1.unwrap().to_string();
    let (environment, args) = e.split_once('|').unwrap();
    assert!(environment.contains("PATH"), "{e}");
    for absent in ["FFREPORT", "HOME"] {
        assert!(!environment.contains(absent), "{absent} in {e}");
    }
    for part in ["-nostdin", "-protocol_whitelist file,pipe -f wav -i file:/"] {
        assert!(args.contains(part), "{e}");
    }
}

#[test]
fn one_that_holds_too_much_memory_is_stopped() {
    let limits = Limits {
        memory: 64 << 20,
        wait: Duration::from_secs(60),
        ..Limits::default()
    };
    let e = all(&found("holds-memory", limits)).1.unwrap();
    // The kernel refuses it memory on Linux, and the shell says so; macOS
    // has it killed from here.
    assert!(!matches!(e, Error::TimedOut(_)), "{e:?}");
}
