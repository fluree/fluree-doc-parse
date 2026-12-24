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
fn what_is_decoded_of_a_stream_is_timed_from_its_first_packet_of_either_track() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let picture = "color=red:s=64x64:r=25:d=2[a];color=blue:s=64x64:r=25:d=2[b];[a][b]concat";
    let options = FrameOptions {
        threshold: 0.02,
        min_gap_ms: 100,
        max_gap_ms: 60_000,
        max_frames: 10,
        max_side: 32,
    };
    for (ext, demuxer) in [("ts", Demuxer::MpegTs), ("mpg", Demuxer::MpegPs)] {
        // One track, then the other, starts 1.5 s after the first.
        for (name, picture_at, sound_at) in [("sound", "0", "1.5"), ("picture", "1.5", "0")] {
            let path = made(
                &ffmpeg,
                &format!("late-{name}.{ext}"),
                &[
                    ["-itsoffset", picture_at, "-f", "lavfi", "-i", picture],
                    ["-itsoffset", sound_at, "-f", "lavfi", "-i", "sine=d=2"],
                    ["-c:v", "mpeg2video", "-fps_mode", "vfr", "-c:a", "mp2"],
                ]
                .concat(),
            );
            let input = Input::file(&path, demuxer);
            let heard = samples(&ffmpeg, &input, Track::Nth(0), 60_000);
            let first = heard.iter().position(|s| s.abs() > 0.05).unwrap() / 16;
            let at = if sound_at == "0" { 0 } else { 1500 };
            assert!(first.abs_diff(at) < 100, "{name}.{ext}: heard at {first}");
            let (got, _) = frames_of(&ffmpeg, &input, &options);
            let change = got.last().unwrap().time_ms;
            let at = if picture_at == "0" { 2000 } else { 3500 };
            assert!(change.abs_diff(at) < 100, "{name}.{ext}: shown at {change}");
        }
    }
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
    let [mono, _] = ["m4a", "mp3"].map(|ext| {
        let mono = peak(&format!("loud-1.{ext}"), "mono|c0=c0");
        assert!((0.8..0.95).contains(&mono), "{ext}: {mono}");
        let stereo = peak(&format!("loud-2.{ext}"), "stereo|c0=c0|c1=c0");
        assert!((stereo - mono).abs() < 0.05, "{ext}: {stereo}, mono {mono}");
        mono
    });
    let six = peak("loud-6.m4a", "5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0");
    assert!((0.5..1.0).contains(&six), "{six}");
    // Speech in the centre alone is 7.4 dB quieter, and twice a front channel.
    let one = |name: &str, k: usize| {
        let gains: Vec<String> = (0..6)
            .map(|c| format!("c{c}={}*c0", u8::from(c == k)))
            .collect();
        peak(name, &format!("5.1|{}", gains.join("|"))) / mono
    };
    let (front, centre, behind) = (one("fl.m4a", 0), one("fc.m4a", 2), one("bl.m4a", 4));
    assert!((0.39..0.46).contains(&centre), "{centre}");
    assert!((0.19..0.24).contains(&front), "{front}");
    assert!((0.05..0.10).contains(&behind), "{behind}");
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
    frames_of(ffmpeg, &Input::file(path, Demuxer::Matroska), options)
}

fn frames_of(
    ffmpeg: &Ffmpeg,
    input: &Input<'_>,
    options: &FrameOptions,
) -> (Vec<Picture>, Option<u64>) {
    let mut out = Vec::new();
    let run = ffmpeg.frames(input, options, &mut |p| out.push(p));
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

/// A transport stream cut after its picture's parameters, which are sent
/// with its keyframes: its size is not known, and its sound is read still.
#[test]
fn the_sound_beside_a_picture_not_made_out_is_decoded() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let path = made(
        &ffmpeg,
        "whole.ts",
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=64x64:r=25:d=3",
            "-f",
            "lavfi",
            "-i",
            "sine=d=3",
            "-c:v",
            "mpeg2video",
            "-g",
            "500",
            "-bf",
            "0",
            "-c:a",
            "ac3",
        ],
    );
    // The picture's packets (the first track's, 0x100) before its third one.
    let mut pictures = 0;
    let cut: Vec<u8> = std::fs::read(&path)
        .unwrap()
        .chunks(188)
        .filter(|p| {
            let video = (u16::from(p[1] & 0x1F) << 8 | u16::from(p[2])) == 0x100;
            pictures += usize::from(video && p[1] & 0x40 != 0);
            !video || pictures >= 3
        })
        .flatten()
        .copied()
        .collect();
    let input = Input::bytes(&cut, Demuxer::MpegTs).unwrap();
    // Not `samples`: ffmpeg reports the picture it cannot make out.
    let mut sound = Vec::new();
    let mut pcm = ffmpeg.pcm(&input, Track::Nth(0), 60_000).unwrap();
    while pcm.read(&mut sound).unwrap() > 0 {}
    assert!(sound.len() > 40_000, "{}", sound.len());
    assert!(loudest(&sound, 500, 1000) > 0.05);
    assert!(ffmpeg.flac(&input, Track::Nth(0), 1 << 20).is_ok());
}
