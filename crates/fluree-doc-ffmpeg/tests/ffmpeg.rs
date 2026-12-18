//! The ffmpeg that is installed, run on recordings it makes itself. Without
//! one these tests say they skip; `FDOC_TEST_FFMPEG=required`, which CI
//! sets, has them fail instead.

use fluree_doc_ffmpeg::{Demuxer, Error, Ffmpeg, FrameOptions, Input, Limits, Picture, Track};
use std::path::{Path, PathBuf};
use std::process::Command;

fn ffmpeg() -> Option<Ffmpeg> {
    match Ffmpeg::find(None, Limits::default()) {
        Ok(f) => Some(f),
        Err(e) if std::env::var_os("FDOC_TEST_FFMPEG").is_some() => panic!("{e}"),
        Err(e) => {
            eprintln!("SKIPPED, nothing is tested: {e}");
            None
        }
    }
}

/// A recording made by `args`, which end before the file's name.
fn made(ffmpeg: &Ffmpeg, name: &str, args: &[&str]) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let out = Command::new(ffmpeg.path())
        .args(["-nostdin", "-y", "-v", "error"])
        .args(args)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    path
}

fn samples(ffmpeg: &Ffmpeg, input: &Input<'_>, track: Track, max_ms: u64) -> Vec<f32> {
    let mut pcm = ffmpeg.pcm(input, track, max_ms).unwrap();
    let mut out = Vec::new();
    while pcm.read(&mut out).unwrap() > 0 {}
    assert_eq!(pcm.errors().0, 0, "{:?}", pcm.errors());
    out
}

/// The loudest sample of `ms` of a recording from `from_ms`.
fn loudest(samples: &[f32], from_ms: usize, ms: usize) -> f32 {
    let s = &samples[from_ms * 16..(from_ms + ms) * 16];
    s.iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn a_track_is_samples_on_the_recording_s_clock() {
    let Some(ffmpeg) = ffmpeg() else { return };
    // A silent track, and a tone that starts 2 s in.
    let path = made(
        &ffmpeg,
        "two tracks; $(x).mka",
        &[
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo:d=4",
            "-itsoffset",
            "2",
            "-f",
            "lavfi",
            "-i",
            "sine=f=440:r=44100:d=2",
            "-map",
            "0:a",
            "-map",
            "1:a",
            "-c:a",
            "flac",
        ],
    );
    let input = Input::file(&path, Demuxer::Matroska);
    let silent = samples(&ffmpeg, &input, Track::Nth(0), 60_000);
    assert_eq!(loudest(&silent, 0, 3900), 0.0);
    let tone = samples(&ffmpeg, &input, Track::Nth(1), 60_000);
    assert!((63_000..=65_000).contains(&tone.len()), "{}", tone.len());
    assert!(loudest(&tone, 0, 1900) < 0.001);
    assert!(loudest(&tone, 2100, 1000) > 0.05);
    // At most what was asked for.
    assert_eq!(samples(&ffmpeg, &input, Track::Nth(0), 1500).len(), 24_000);
    // The same from memory.
    let data = std::fs::read(&path).unwrap();
    let held = Input::bytes(&data, Demuxer::Matroska).unwrap();
    assert_eq!(samples(&ffmpeg, &held, Track::Nth(1), 60_000), tone);
    // And as FLAC.
    let flac = ffmpeg.flac(&input, Track::Nth(1), 1 << 20).unwrap();
    assert!(flac.starts_with(b"fLaC"));
    let e = ffmpeg.flac(&input, Track::Nth(1), 100).unwrap_err();
    assert_eq!(e, Error::TooMuch(100));
    // A track that is not there.
    let mut pcm = ffmpeg.pcm(&input, Track::Nth(7), 1000).unwrap();
    let e = pcm.read(&mut Vec::new()).unwrap_err();
    assert!(matches!(e, Error::Failed(_)), "{e:?}");
}

#[test]
fn channels_mixed_to_one_are_no_louder_than_they_were() {
    let Some(ffmpeg) = ffmpeg() else { return };
    // A tone of 0.89 of full scale in AAC or MP3, which decode to floats.
    let peak = |name: &str, pan: &str| {
        let (codec, rate, demuxer) = match name.ends_with(".mp3") {
            true => ("libmp3lame", "320k", Demuxer::Mp3),
            false => ("aac", "384k", Demuxer::Mov),
        };
        let filter = format!("volume=17dB,aformat=sample_fmts=fltp,pan={pan}");
        let path = made(
            &ffmpeg,
            name,
            &["-f", "lavfi", "-i", "sine=f=440:d=2", "-af", &filter]
                .into_iter()
                .chain(["-c:a", codec, "-b:a", rate])
                .collect::<Vec<_>>(),
        );
        let input = Input::file(&path, demuxer);
        loudest(&samples(&ffmpeg, &input, Track::Nth(0), 60_000), 500, 1000)
    };
    for ext in ["m4a", "mp3"] {
        let mono = peak(&format!("loud-1.{ext}"), "mono|c0=c0");
        assert!((0.8..0.95).contains(&mono), "{ext}: {mono}");
        let stereo = peak(&format!("loud-2.{ext}"), "stereo|c0=c0|c1=c0");
        assert!((stereo - mono).abs() < 0.05, "{ext}: {stereo}, mono {mono}");
    }
    let six = peak("loud-6.m4a", "5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0");
    assert!((0.5..1.0).contains(&six), "{six}");
}

#[test]
fn a_file_is_read_as_the_container_named_and_names_no_other() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let tone = made(&ffmpeg, "named.wav", &["-f", "lavfi", "-i", "sine=d=1"]);
    let list = Path::new(env!("CARGO_TARGET_TMPDIR")).join("list.wav");
    std::fs::write(
        &list,
        format!("ffconcat version 1.0\nfile '{}'\n", tone.display()),
    )
    .unwrap();
    let mut pcm = ffmpeg
        .pcm(&Input::file(&list, Demuxer::Wav), Track::Nth(0), 1000)
        .unwrap();
    let mut out = Vec::new();
    assert!(pcm.read(&mut out).is_err());
    assert!(out.is_empty());
    // Nor a playlist, whatever container it is said to be.
    std::fs::write(
        &list,
        format!(
            "#EXTM3U\n#EXTINF:1,\nfile:{}\n#EXT-X-ENDLIST\n",
            tone.display()
        ),
    )
    .unwrap();
    for demuxer in [
        Demuxer::Mp3,
        Demuxer::Mov,
        Demuxer::MpegTs,
        Demuxer::Matroska,
    ] {
        let mut pcm = ffmpeg
            .pcm(&Input::file(&list, demuxer), Track::Nth(0), 1000)
            .unwrap();
        let _ = pcm.read(&mut out);
        assert!(out.is_empty(), "{demuxer:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_file_s_name_is_never_an_option_a_protocol_or_a_pattern() {
    use std::os::unix::ffi::OsStrExt;
    let Some(ffmpeg) = ffmpeg() else { return };
    let tone = made(&ffmpeg, "plain.wav", &["-f", "lavfi", "-i", "sine=d=1"]);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("names");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let names: [&[u8]; 7] = [
        b"-y",
        b"concat:a|b.wav",
        b"http:x.wav",
        b"pipe:0",
        b"two\nlines.wav",
        b"%03d.wav",
        b"not utf-8 \xff\xfe.wav",
    ];
    for name in names {
        let path = dir.join(std::ffi::OsStr::from_bytes(name));
        // A file system that takes no such name (APFS, not UTF-8).
        if std::fs::copy(&tone, &path).is_err() {
            continue;
        }
        let got = samples(
            &ffmpeg,
            &Input::file(&path, Demuxer::Wav),
            Track::Nth(0),
            5000,
        );
        assert_eq!(got.len(), 16_000, "{}", path.display());
    }
}

fn frames(ffmpeg: &Ffmpeg, path: &Path, options: &FrameOptions) -> (Vec<Picture>, Option<u64>) {
    let mut out = Vec::new();
    let input = Input::file(path, Demuxer::Matroska);
    let run = ffmpeg.frames(&input, options, &mut |p| out.push(p));
    assert_eq!(run.error, None);
    assert_eq!(run.damage, (0, None));
    (out, run.stopped_ms)
}

#[test]
fn a_frame_is_kept_at_a_change_once_the_least_gap_has_passed_and_at_the_most() {
    let Some(ffmpeg) = ffmpeg() else { return };
    // Black; white from 10 s, black from 12 s: too soon, so kept at 15 s;
    // then nothing changes.
    let path = made(
        &ffmpeg,
        "changes.mkv",
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=64x48:r=5:d=50,\
             drawbox=c=white:t=fill:enable='between(t,10,11.9)'",
            "-c:v",
            "ffv1",
        ],
    );
    let options = FrameOptions {
        threshold: 0.02,
        min_gap_ms: 5000,
        max_gap_ms: 20_000,
        max_frames: 10,
        max_side: 32,
    };
    let (all, stopped) = frames(&ffmpeg, &path, &options);
    let times: Vec<u64> = all.iter().map(|p| p.time_ms).collect();
    assert_eq!(times, [0, 10_000, 15_000, 35_000]);
    assert_eq!(stopped, None);
    assert!(all[1].score > 0.5, "{}", all[1].score);
    assert!(all[1].rgb.iter().all(|&c| c > 250));
    assert!(all[2].rgb.iter().all(|&c| c < 5));
    assert_eq!((all[0].width, all[0].height), (32, 24));
    // One more than the most: when it is shown is said.
    let two = FrameOptions {
        max_frames: 2,
        ..options
    };
    let (all, stopped) = frames(&ffmpeg, &path, &two);
    assert_eq!((all.len(), stopped), (2, Some(15_000)));
}

#[test]
fn a_frame_s_pixels_are_made_square() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let path = made(
        &ffmpeg,
        "wide-pixels.mkv",
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=72x58:r=5:d=1,setsar=2",
            "-c:v",
            "ffv1",
        ],
    );
    let options = FrameOptions {
        threshold: 0.02,
        min_gap_ms: 5000,
        max_gap_ms: 20_000,
        max_frames: 10,
        max_side: 768,
    };
    let (all, _) = frames(&ffmpeg, &path, &options);
    assert_eq!((all[0].width, all[0].height), (144, 58));
}

#[test]
#[cfg(target_os = "linux")]
fn the_memory_cap_is_the_kernel_s() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let path = made(
        &ffmpeg,
        "big.mkv",
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=3840x2160:r=5:d=2",
            "-c:v",
            "ffv1",
        ],
    );
    let small = Limits {
        memory: 40 << 20,
        ..Limits::default()
    };
    // Enough to say its version, not to decode 4K.
    let Ok(ffmpeg) = Ffmpeg::find(Some(ffmpeg.path()), small) else {
        return;
    };
    let options = FrameOptions {
        threshold: 0.02,
        min_gap_ms: 5000,
        max_gap_ms: 20_000,
        max_frames: 10,
        max_side: 768,
    };
    let mut n = 0;
    let run = ffmpeg.frames(
        &Input::file(&path, Demuxer::Matroska),
        &options,
        &mut |_| n += 1,
    );
    assert!(run.error.is_some() || run.damage.0 > 0, "{n} frames");
}
