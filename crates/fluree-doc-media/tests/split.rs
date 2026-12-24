//! Recordings cut into parts and frames (`fluree_doc_media::split`): each
//! fixture's sound separated into a file of its own codec that reads back
//! as a recording, long sound cut into parts that put their answers back on
//! one timeline, and frames kept where the shots change.

use fluree_doc_ffmpeg::{Ffmpeg, Limits};
use fluree_doc_media::{
    held_ms, one_sound_track, probe, request, segment, sendable, split, split_with,
    time_frame_readings, Container, Decoder, FrameOptions, Kept, MediaError, Options, Split,
    SplitOptions, TrackKind, PART_NOT_READ, THRESHOLD,
};
use fluree_doc_model::{Element, TimeSpan};
use serde_json::json;

/// The ffmpeg that is installed. Without one a test that needs it says it
/// skips; `FDOC_TEST_FFMPEG=required`, which CI sets, has it fail instead.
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

/// A fixture cut with `ffmpeg` decoding, from its bytes alone.
fn cut_with(ffmpeg: &Ffmpeg, name: &str, options: &SplitOptions) -> Result<Split, MediaError> {
    let decoder = Decoder {
        ffmpeg: Ok(ffmpeg),
        path: None,
    };
    split_with(&fixture(name), options, &decoder)
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn cut(name: &str) -> Split {
    split(&fixture(name), &SplitOptions::default()).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The container, the one audio codec and the duration `bytes` read back as.
fn reprobe(bytes: &[u8]) -> (Container, String, u64) {
    let p = probe(bytes).unwrap();
    assert!(p.duration_ms.is_some(), "{p:?}");
    let audio: Vec<_> = p
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Audio)
        .collect();
    assert_eq!(audio.len(), 1, "{p:?}");
    assert!(!p.has_video());
    (p.container, audio[0].codec.clone(), p.duration_ms.unwrap())
}

/// `(fixture, the file its sound is separated as, its codec)`.
const SEPARATED: &[(&str, Container, &str)] = &[
    ("bars.mp4", Container::Adts, "AAC"),
    ("bars.mov", Container::Adts, "AAC"),
    ("bars.3gp", Container::Adts, "AAC"),
    ("tone.m4a", Container::Adts, "AAC"),
    ("bars.webm", Container::Ogg, "Opus"),
    ("tone.webm", Container::Ogg, "Opus"),
    ("live.webm", Container::Ogg, "Opus"),
    ("vorbis.mkv", Container::Ogg, "Vorbis"),
    ("flac.mkv", Container::Flac, "FLAC"),
    ("bars.mkv", Container::MpegAudio, "MP3"),
    ("bars.avi", Container::MpegAudio, "MP3"),
    ("bars.flv", Container::MpegAudio, "MP3"),
    ("bars.ts", Container::MpegAudio, "MP2"),
    ("bars.mpg", Container::MpegAudio, "MP2"),
    ("pcm.avi", Container::Wav, "PCM"),
    ("pcm.mov", Container::Wav, "PCM"),
    ("tone.aiff", Container::Wav, "PCM"),
];

#[test]
fn a_video_s_sound_is_separated_without_decoding_and_reads_back_as_its_codec() {
    for &(name, container, codec) in SEPARATED {
        let whole = probe(&fixture(name)).unwrap().duration_ms.unwrap();
        let s = cut(name);
        assert_eq!(s.parts.len(), 1, "{name}");
        assert_eq!(s.audio_left_out, None, "{name}");
        let p = &s.parts[0];
        assert_eq!(p.offset_ms, 0, "{name}");
        let (c, k, ms) = reprobe(&p.bytes);
        assert_eq!((c, k.as_str()), (container, codec), "{name}");
        // It lasts what the recording does, give or take the encoder's
        // padding and a frame, and a program stream's clock (timed from
        // its clock references, 1.6 s, where its 28 MP2 frames last 2.02).
        assert!(ms.abs_diff(whole) <= 450, "{name}: {ms} ms of {whole}");
        assert!(
            p.duration_ms.abs_diff(ms) <= 30,
            "{name}: {} ms, read back as {ms}",
            p.duration_ms
        );
        // And it can be sent.
        assert!(p.request(&Options::default()).is_ok(), "{name}");
        ffprobe::agrees(name, &p.bytes, ms);
    }
}

#[test]
fn an_aiff_is_sent_rewrapped_as_wav() {
    let aiff = fixture("tone.aiff");
    let (sent, p) = sendable(&aiff).unwrap();
    assert_eq!(p.container, Container::Wav);
    assert_eq!(p.duration_ms, Some(2000));
    assert_eq!(request(&p, &Options::default()).unwrap().mime, "audio/wav");
    ffprobe::agrees("tone.aiff", &sent, 2000);
}

#[test]
fn an_aiff_whose_one_sample_is_past_a_megabyte_is_read() {
    // 65,535 channels of 32 bytes each: two sample frames stated, none there.
    let comm: &[u8] = &[
        0xff, 0xff, 0, 0, 0, 2, 1, 0, 0x40, 0x0e, 0xac, 0x44, 0, 0, 0, 0, 0, 0,
    ];
    let sound = [0; 30];
    let mut aiff = b"FORM\0\0\0\x48AIFFCOMM\0\0\0\x12".to_vec();
    aiff.extend(comm);
    aiff.extend(b"SSND\0\0\0\x1e");
    aiff.extend(sound);
    // Read as it can be, and no panic.
    let _ = split(&aiff, &SplitOptions::default());
    let _ = sendable(&aiff);
}

#[test]
fn a_codec_no_provider_takes_is_not_separated_and_the_reading_says_why() {
    let e = split(&fixture("ac3.mkv"), &SplitOptions::default()).unwrap_err();
    let MediaError::NotSendable { why, .. } = e else {
        panic!("{e:?}")
    };
    assert!(why.contains("AC-3") && why.contains("decoding"), "{why}");
    // Windows Media's packets are not listed at all.
    let e = split(&fixture("bars.wmv"), &SplitOptions::default()).unwrap_err();
    assert!(e.to_string().contains("ASF"), "{e}");
}

#[test]
fn a_video_without_an_ffmpeg_still_has_its_sound_separated_and_says_what_is_missing() {
    let s = cut("bars.3gp");
    assert!(s.frames.is_empty());
    assert_eq!(s.parts.len(), 1);
    // One looked for and not found: how to install it is said.
    let missing = fluree_doc_ffmpeg::Error::NotFound("not on PATH".into());
    let decoder = Decoder {
        ffmpeg: Err(&missing),
        path: None,
    };
    let s = split_with(&fixture("bars.mp4"), &SplitOptions::default(), &decoder).unwrap();
    assert_eq!(s.parts.len(), 1);
    assert_eq!(s.frame_report.decoder, None);
    let why = s.frames_left_out.unwrap();
    assert!(
        why.contains("decoded by ffmpeg") && why.contains("apt install ffmpeg"),
        "{why}"
    );
    let e = split_with(&fixture("ac3.mkv"), &SplitOptions::default(), &decoder).unwrap_err();
    let e = e.to_string();
    assert!(
        e.contains("AC-3") && e.contains("apt install ffmpeg"),
        "{e}"
    );
}

#[test]
fn a_sound_no_model_takes_is_decoded_into_flac() {
    let Some(ffmpeg) = ffmpeg() else { return };
    for name in ["ac3.mkv", "bars.wmv"] {
        let whole = probe(&fixture(name)).unwrap().duration_ms.unwrap();
        let s = cut_with(&ffmpeg, name, &SplitOptions::default()).unwrap();
        assert_eq!((s.parts.len(), &s.audio_left_out), (1, &None), "{name}");
        let (container, codec, ms) = reprobe(&s.parts[0].bytes);
        assert_eq!((container, codec.as_str()), (Container::Flac, "FLAC"));
        assert!(ms.abs_diff(whole) <= 150, "{name}: {ms} ms of {whole}");
        let requests = s.requests(&Options::default()).unwrap();
        let answer = Ok(json!({"turns": [], "on_screen": []}).to_string());
        let r = s.place(&requests, &[answer], None).unwrap();
        // What was sent is not what the recording holds, and is said so.
        let read = &r.notes.transcriptions[0];
        assert_eq!(read.decoder, Some(ffmpeg.label()));
        assert_eq!(read.sent.mime, "audio/flac");
    }
}

#[test]
fn a_sound_in_a_file_that_is_not_cut_as_it_is_is_decoded() {
    // FLAC in Ogg, where only Opus and Vorbis are cut.
    let name = "flac.oga";
    let e = split(&fixture(name), &SplitOptions::default()).unwrap_err();
    assert!(e.to_string().contains("only Opus and Vorbis"), "{e}");
    let Some(f) = ffmpeg() else { return };
    let s = cut_with(&f, name, &SplitOptions::default()).unwrap();
    assert_eq!(s.parts.len(), 1);
    assert_eq!(s.parts[0].probe.container, Container::Flac);
    assert_eq!(s.sound_decoder, Some(f.label()));
    assert!(s.parts[0].duration_ms.abs_diff(1000) <= 50, "{:?}", s.parts);
}

#[test]
fn sound_is_put_where_it_is_heard_in_the_recording() {
    // Starting a second in, less what the encoder primes it with.
    for (name, at) in [
        ("late.mp4", 872),
        ("late.mkv", 872),
        ("late.flv", 907),
        ("late.ts", 872),
        ("late.mpg", 970),
    ] {
        let s = split(&fixture(name), &SplitOptions::default()).unwrap();
        let got = s.parts[0].offset_ms;
        assert!(got.abs_diff(at) <= 2, "{name}: {got}");
    }
    // 1.4 s cut off its start by its edit list.
    let s = split(&fixture("trimmed.mp4"), &SplitOptions::default()).unwrap();
    assert_eq!(s.parts[0].offset_ms, 0);
    let lasts = s.parts[0].duration_ms;
    assert!(lasts.abs_diff(4_600) <= 200, "{lasts}");
    // Of it alone no file says when it starts.
    let o = SplitOptions::default().with_audio_track(Some(0));
    assert_eq!(
        one_sound_track(&fixture("late.mp4"), &o)
            .unwrap()
            .1
            .duration_ms,
        Some(4_000)
    );
}

#[test]
fn a_file_cut_short_says_how_much_of_it_is_there() {
    let held = |data: &[u8]| held_ms(data, &probe(data).unwrap());
    for name in [
        "seg.mp4",
        "late.mp4",
        "edits.mp4",
        "late.mkv",
        "seg-vp9.webm",
        "seg.avi",
        "late.flv",
        "late.ts",
        "late.mpg",
        "tone.mp3",
        "tone.flac",
        "tone.ogg",
        "tone.wav",
        "tone.aac",
        "fragmented.mp4",
        "live.webm",
        "tone.m4a",
        "bars.mov",
        "bars.3gp",
    ] {
        assert_eq!(held(&fixture(name)), None, "{name}");
    }
    for name in ["late.mkv", "seg.avi", "tone.mp3"] {
        let data = fixture(name);
        let there = held(&data[..data.len() * 2 / 5]).expect(name);
        let whole = probe(&data).unwrap().duration_ms.unwrap();
        assert!(there + 1000 <= whole, "{name}: {there} of {whole}");
    }
    // One that is whole and states a minute, as its subtitles may last.
    let mut long = fixture("seg.mp4");
    let at = long.windows(4).position(|w| w == b"mvhd").unwrap() + 4;
    long[at + 16..at + 20].copy_from_slice(&60_000u32.to_be_bytes());
    assert_eq!(probe(&long).unwrap().duration_ms, Some(60_000));
    assert_eq!(held(&long), None);
    // Nor where its tracks state it too, with no edit list to say less.
    while let Some(at) = long.windows(4).position(|w| w == b"edts") {
        long[at..at + 4].copy_from_slice(b"free");
    }
    let heads: Vec<usize> = (0..long.len() - 4)
        .filter(|&i| &long[i..i + 4] == b"mdhd")
        .collect();
    for at in heads {
        let scale = u32::from_be_bytes(long[at + 16..at + 20].try_into().unwrap());
        long[at + 20..at + 24].copy_from_slice(&(60 * scale).to_be_bytes());
    }
    assert_eq!(held(&long), None);
    // An MP4 with its index first, as one to be streamed is written: its
    // sample offsets, none of which changes here, go past its end.
    let mut data = fixture("seg.mp4");
    let at = data.windows(4).position(|w| w == b"mdat").unwrap() - 4;
    let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    let moov = data[at + size..].to_vec();
    data.truncate(at + size * 2 / 5);
    data[at..at + 4].copy_from_slice(&(size as u32 * 2 / 5).to_be_bytes());
    data.truncate(at + size * 2 / 5);
    data.extend(moov);
    assert!(
        held(&data).is_some_and(|ms| ms < 3_000),
        "{:?}",
        held(&data)
    );
}

/// An MP4 whose pictures are all before its sound loses its sound first: its
/// pictures, there to the end or nearly, do not hide it.
#[test]
fn an_mp4_whose_sound_alone_is_cut_off_says_so() {
    let mut data = fixture("seg.mp4");
    let tables: Vec<usize> = (0..data.len() - 4)
        .filter(|&i| &data[i..i + 4] == b"stco")
        .collect();
    // The chunks of a track, from its `from`th, past the end of the file.
    let mut lose = |track: usize, from: usize| {
        let at = tables[track] + 12;
        for entry in data[at..at + 4 * 31]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .skip(from)
        {
            entry.copy_from_slice(&0x7FFF_0000u32.to_be_bytes());
        }
        held_ms(&data, &probe(&data).unwrap())
    };
    let sound = lose(1, 1);
    assert!(sound.is_some_and(|ms| ms < 1_000), "{sound:?}");
    assert_eq!(lose(0, 20), sound);
}

/// The edit list of a fragmented file is written before its samples are: how
/// long it says they last is not where they end.
#[test]
fn a_fragmented_file_is_shown_past_what_its_edit_list_lasts() {
    let data = fixture("fragmented.mp4");
    let u32_at = |b: &[u8], at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap());
    let find = |b: &[u8], kind: &[u8]| b.windows(4).position(|w| w == kind).unwrap();
    // Two edits of half a second, the second not where the first ends.
    let mut edts = [
        &48u32.to_be_bytes()[..],
        b"edts",
        &40u32.to_be_bytes(),
        b"elst",
    ]
    .concat();
    for n in [0u32, 2, 500, 0, 1 << 16, 500, 9_000, 1 << 16] {
        edts.extend(n.to_be_bytes());
    }
    let mut edited = data.clone();
    for kind in [b"moov", b"trak"] {
        let at = find(&data, kind) - 4;
        let size = u32_at(&data, at) + edts.len() as u32;
        edited[at..at + 4].copy_from_slice(&size.to_be_bytes());
    }
    // Each fragment says where in the file it is, which is further on.
    let heads: Vec<usize> = (0..data.len() - 4)
        .filter(|&i| &data[i..i + 4] == b"tfhd")
        .collect();
    for at in heads {
        let base = u32_at(&data, at + 16) + edts.len() as u32;
        edited[at + 16..at + 20].copy_from_slice(&base.to_be_bytes());
    }
    let mdia = find(&data, b"mdia") - 4;
    edited.splice(mdia..mdia, edts);

    let options = SplitOptions::default();
    let pictures = |data: &[u8]| {
        let s = segment(data, &options).unwrap();
        let written = &s.parts[0].bytes;
        assert_eq!(s.parts.len(), 1);
        // How many samples its table sizes.
        u32_at(written, find(written, b"stsz") + 12)
    };
    assert_eq!(pictures(&edited), pictures(&data));
}

/// A transport stream starts, for ffmpeg as for what is read here, with its
/// pictures or the sound track read: one left out that starts before both
/// moves nothing.
#[test]
fn decoded_sound_is_not_timed_from_a_track_that_is_not_read() {
    let Some(f) = ffmpeg() else { return };
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("three-starts.ts");
    let source =
        |at: &'static str, what: &'static str| ["-itsoffset", at, "-f", "lavfi", "-i", what];
    let made = std::process::Command::new(f.path())
        .args(["-nostdin", "-y", "-v", "error"])
        .args(source("3", "testsrc=s=64x64:r=25:d=2"))
        .args(source("0", "sine=d=5"))
        .args(source("3", "sine=d=2"))
        .args(["-map", "0", "-map", "1", "-map", "2"])
        .args(["-c:v", "mpeg2video", "-c:a", "ac3"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());
    let data = std::fs::read(&path).unwrap();
    for (track, lasts) in [(0, 5_000), (1, 2_000)] {
        let mut options = SplitOptions::default();
        options.audio_track = Some(track);
        let decoder = Decoder {
            ffmpeg: Ok(&f),
            path: None,
        };
        let s = split_with(&data, &options, &decoder).unwrap();
        let heard: u64 = s.parts.iter().map(|p| p.duration_ms).sum();
        assert!(heard.abs_diff(lasts) < 200, "track {track}: {heard}");
    }
}

#[test]
fn what_an_edit_list_cuts_out_is_neither_heard_nor_shown() {
    // Of four seconds, from 0.5 to 1.5 and from 2 to 3 are played.
    let data = fixture("edits.mp4");
    let s = split(&data, &SplitOptions::default()).unwrap();
    assert_eq!(s.parts[0].offset_ms, 0);
    let lasts = s.parts[0].duration_ms;
    assert!(lasts.abs_diff(2_000) <= 260, "{lasts}");
    // Its pictures are cut in the middle: no segment of them is whole.
    let e = segment(&data, &SplitOptions::default()).unwrap_err();
    assert!(e.to_string().contains("several pieces"), "{e}");
    // The end first: its sound is not what its packets in order are.
    let mut back = data.clone();
    let lists: Vec<usize> = (0..data.len() - 4)
        .filter(|&i| &data[i..i + 4] == b"elst")
        .collect();
    assert_eq!(lists.len(), 2);
    for at in lists {
        let (first, second) = (at + 12, at + 24);
        back[first..second].copy_from_slice(&data[second..second + 12]);
        back[second..second + 12].copy_from_slice(&data[first..second]);
    }
    let e = split(&back, &SplitOptions::default()).unwrap_err();
    assert!(e.to_string().contains("out of order"), "{e}");
    let Some(f) = ffmpeg() else { return };
    let s = cut_with(&f, "edits.mp4", &SplitOptions::default()).unwrap();
    assert!(s.frames.last().unwrap().end_ms <= 2_000, "{:?}", s.frames);
}

#[test]
fn frames_and_decoded_sound_are_on_the_clock_of_the_recording() {
    let Some(f) = ffmpeg() else { return };
    for (name, first, sound) in [
        ("late.ts", 0, 872),
        ("late.mpg", 0, 970),
        ("late.flv", 0, 907),
        ("trimmed.mp4", 0, 0),
        ("from-ten.mkv", 10_000, 9_872),
    ] {
        let s = cut_with(&f, name, &SplitOptions::default()).unwrap();
        let at = s.frames[0].time_ms;
        assert!(at.abs_diff(first) <= 2, "{name}: first frame at {at}");
        assert!(s.frames.last().unwrap().end_ms >= at);
        assert!(
            s.parts[0].offset_ms.abs_diff(sound) <= 2,
            "{name}: {:?}",
            s.parts
        );
    }
}

/// Text is timed by these frames: on the clock the recording plays on, where
/// its picture starts after its sound and where its start is edited out.
#[test]
fn frames_for_text_are_timed_as_the_recording_is_played() {
    let Some(f) = ffmpeg() else { return };
    let dir = std::env::temp_dir().join(format!("fdoc-text-times-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = |name: &str| format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let (slides, tone) = (source("slides.mp4"), source("tone.wav"));
    let cuts = |file: &str, args: &[&str]| -> Vec<u64> {
        let out = dir.join(file);
        let made = std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y"])
            .args(args)
            .arg(&out)
            .status();
        assert!(made.unwrap().success());
        let decoder = Decoder {
            ffmpeg: Ok(&f),
            path: None,
        };
        let options = SplitOptions::default().with_frames(FrameOptions::for_text(Some(100_000)));
        let s = split_with(&std::fs::read(&out).unwrap(), &options, &decoder).unwrap();
        let cuts = s.frames.iter().filter(|f| f.kept == Kept::Cut);
        cuts.map(|f| f.time_ms).collect()
    };
    let whole = cuts("whole.mp4", &["-i", &slides, "-c", "copy"]);
    assert_eq!(whole, [10_000, 20_000, 30_000, 33_000]);
    let both = [
        "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-ar", "48000",
    ];
    let offset = ["-itsoffset", "4", "-i", &slides, "-i", &tone];
    let late = cuts("late.ts", &[&offset[..], &both].concat());
    let edited = cuts("edited.mp4", &["-ss", "4", "-i", &slides, "-c", "copy"]);
    std::fs::remove_dir_all(&dir).ok();
    let shifted = |by: i64| whole.iter().map(move |t| *t as i64 + by);
    for (got, want) in [(late, shifted(4_000)), (edited, shifted(-4_000))] {
        let want: Vec<i64> = want.filter(|t| *t > 0).collect();
        let near = |(g, w): (&u64, &i64)| (*g as i64 - w).abs() <= 100;
        assert!(
            got.len() == want.len() && got.iter().zip(&want).all(near),
            "{got:?}, not {want:?}"
        );
    }
}

#[test]
fn long_sound_is_cut_into_parts_at_its_frames_each_a_recording_with_its_offset() {
    for name in [
        "tone.wav",
        "tone.mp3",
        "tone.aac",
        "tone.flac",
        "tone.ogg",
        "tone.opus",
        "tone.aiff",
        "bars.webm",
        "bars.mp4",
        "vorbis.mkv",
        "bars.ts",
    ] {
        let whole = probe(&fixture(name)).unwrap().duration_ms.unwrap();
        // An Ogg page holds about a second: parts of a second and a half
        // at most.
        let o = SplitOptions::default().with_request(Options::default().with_max_duration_ms(1500));
        let s = split(&fixture(name), &o).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(s.parts.len() >= 2, "{name}: {:?}", s.parts);
        let mut at = 0;
        for p in &s.parts {
            assert!(p.duration_ms <= 1500, "{name}: {p:?}");
            assert!(p.offset_ms + 30 >= at, "{name}: {p:?} after {at}");
            at = p.offset_ms + p.duration_ms;
            let (_, _, ms) = reprobe(&p.bytes);
            assert!(
                ms.abs_diff(p.duration_ms) <= 30,
                "{name}: {p:?} reads back as {ms} ms"
            );
        }
        assert!(
            at.abs_diff(whole) <= 250,
            "{name}: parts end at {at} of {whole}"
        );
    }
}

#[test]
fn a_recording_past_the_split_limit_is_refused_before_anything_is_cut() {
    let o = SplitOptions::default().with_max_duration_ms(1000);
    let e = split(&fixture("tone.wav"), &o).unwrap_err();
    assert!(matches!(e, MediaError::TooLongToSplit { .. }), "{e:?}");
}

/// Slides on one white ground (`fixtures/README.md`): each change is a frame,
/// the one three seconds after another when five have passed, and the last
/// slide is seen again a minute on.
#[test]
fn a_slide_replaced_on_the_same_ground_is_a_frame() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let s = cut_with(&ffmpeg, "slides.mp4", &SplitOptions::default()).unwrap();
    let at: Vec<(u64, u64, Kept)> = s
        .frames
        .iter()
        .map(|f| (f.time_ms, f.end_ms, f.kept))
        .collect();
    assert_eq!(
        at,
        vec![
            (0, 10_000, Kept::First),
            (10_000, 20_000, Kept::Cut),
            (20_000, 30_000, Kept::Cut),
            (30_000, 35_000, Kept::Cut),
            (35_000, 95_000, Kept::Cut),
            (95_000, 100_000, Kept::Floor),
        ]
    );
    // Each a JPEG at the video's size, under the cap.
    for f in &s.frames {
        assert_eq!((f.width, f.height), (320, 180));
        assert_eq!(&f.jpeg[..3], &[0xFF, 0xD8, 0xFF]);
    }
    let r = &s.frame_report;
    assert_eq!(r.decoder, Some(ffmpeg.label()));
    assert_eq!(
        (r.decode_errors, r.cut_short, r.stopped_at_ms),
        (0, false, None)
    );
}

#[test]
fn frames_kept_are_bounded_by_the_gaps_and_the_cap() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let options = |f: FrameOptions| SplitOptions::default().with_frames(f);
    let times = |s: &Split| s.frames.iter().map(|f| f.time_ms).collect::<Vec<_>>();
    let o = options(FrameOptions::default().with_gaps(15_000, 40_000));
    let s = cut_with(&ffmpeg, "slides.mp4", &o).unwrap();
    assert_eq!(times(&s), [0, 15_000, 30_000, 45_000, 85_000]);
    let o = options(FrameOptions::default().with_max_frames(2));
    let s = cut_with(&ffmpeg, "slides.mp4", &o).unwrap();
    assert_eq!(times(&s), [0, 10_000]);
    assert_eq!(s.frame_report.stopped_at_ms, Some(20_000));
}

/// One keyframe in 130 seconds: the frames at each minute are decoded from
/// it.
#[test]
fn a_frame_is_kept_between_sparse_keyframes() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let still = FrameOptions::default().with_threshold(1.0);
    let o = SplitOptions::default().with_frames(still);
    let s = cut_with(&ffmpeg, "sparse-h264.mp4", &o).unwrap();
    let at: Vec<(u64, Kept)> = s.frames.iter().map(|f| (f.time_ms, f.kept)).collect();
    assert_eq!(
        at,
        [
            (0, Kept::First),
            (60_000, Kept::Floor),
            (120_000, Kept::Floor)
        ]
    );
}

/// Every container a video comes in, ASF and program streams included, whose
/// packets this crate does not list or cut.
#[test]
fn a_frame_is_read_of_every_container() {
    let Some(ffmpeg) = ffmpeg() else { return };
    for name in [
        "bars.mp4",
        "bars.mov",
        "bars.3gp",
        "bars.webm",
        "bars.mkv",
        "bars.avi",
        "bars.flv",
        "bars.ts",
        "bars.mpg",
        "bars.wmv",
    ] {
        let s = cut_with(&ffmpeg, name, &SplitOptions::default()).unwrap();
        assert!(!s.frames.is_empty(), "{name}: {:?}", s.frames_left_out);
        assert!(s.frames[0].time_ms <= 200, "{name}: {:?}", s.frames[0]);
        assert_eq!(s.parts.len(), 1, "{name}: {:?}", s.audio_left_out);
    }
}

/// The answers of the parts placed on one timeline: what the model timed
/// in a part put back at the part's offset, a turn a part's end cut joined
/// to the same speaker's going on, a part that failed left out and counted.
#[test]
fn the_parts_answers_are_put_back_on_one_timeline_and_a_cut_turn_is_joined() {
    let o = SplitOptions::default().with_request(Options::default().with_max_duration_ms(500));
    let s = split(&fixture("tone.wav"), &o).unwrap();
    // Units of a tenth of a second: four parts of half a second.
    assert_eq!(s.parts.len(), 4);
    let requests = s.requests(&o.request).unwrap();
    let turn = |who: &str, start: &str, end: &str, text: &str| json!({"speaker": who, "start": start, "end": end, "text": text});
    let answers = vec![
        Ok(
            json!({"turns": [turn("Ada", "0:00.100", "0:00.500", "We start")], "on_screen": []})
                .to_string(),
        ),
        Ok(
            json!({"turns": [turn("Ada", "0:00.000", "0:00.200", "here."),
                            turn("Bo", "0:00.300", "0:00.450", "Yes.")], "on_screen": []})
            .to_string(),
        ),
        Err("the provider timed out".to_string()),
        Ok(
            json!({"turns": [turn("Bo", "0:00.100", "0:00.400", "Done.")], "on_screen": []})
                .to_string(),
        ),
    ];
    let r = s.place(&requests, &answers, Some("fake")).unwrap();
    let turns: Vec<(String, u64, u64, String)> = r
        .elements
        .iter()
        .map(|e| {
            let t = e.turn.as_ref().unwrap();
            (
                t.speaker.clone().unwrap(),
                t.span.start_ms,
                t.span.end_ms,
                e.text.clone(),
            )
        })
        .collect();
    let at = |k: usize| s.parts[k].offset_ms;
    assert_eq!(
        turns,
        vec![
            ("Ada".into(), 100, at(1) + 200, "Ada: We start here.".into()),
            // Not joined across the part that was not read.
            ("Bo".into(), at(1) + 300, at(1) + 450, "Bo: Yes.".into()),
            ("Bo".into(), at(3) + 100, at(3) + 400, "Bo: Done.".into()),
        ]
    );
    // Which stretch nobody read is said, not only that one was not.
    let not_read: Vec<_> = r
        .notes
        .warnings
        .iter()
        .filter(|w| w.kind == PART_NOT_READ)
        .map(|w| (w.count, w.time))
        .collect();
    assert_eq!(not_read, vec![(1, Some(TimeSpan::new(at(2), at(3))))]);
    assert_eq!(r.notes.transcriptions.len(), 3);
    // With no part read, the reading fails.
    let none = vec![Err("down".to_string()); 4];
    assert!(s.place(&requests, &none, None).is_err());
}

#[test]
fn frames_are_figures_at_their_times_and_what_is_read_in_them_takes_their_time() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let s = cut_with(&ffmpeg, "slides.mp4", &SplitOptions::default()).unwrap();
    let r = s.place(&[], &[], None).unwrap();
    let figures: Vec<(Option<&str>, Option<TimeSpan>)> = r
        .elements
        .iter()
        .map(|e| (e.figure.as_deref(), e.time_span()))
        .collect();
    assert_eq!(
        figures[1],
        (Some("figure-0-2"), Some(TimeSpan::new(10_000, 20_000)))
    );
    let how = &r.notes.frames[0];
    assert_eq!((how.frames, how.threshold), (6, THRESHOLD));
    assert_eq!(how.decoder, ffmpeg.label());
    assert_eq!(how.time, TimeSpan::new(0, 100_000));
    let media = s.media();
    assert_eq!(media.len(), 6);
    assert_eq!(media[1].tag(), "m2");
    let fluree_doc_model::MediaSource::Part(part) = &media[1].source else {
        panic!()
    };
    assert_eq!(s.frame_bytes(part), Some(s.frames[1].jpeg.as_slice()));
    // What a reader placed after a figure takes its time and is on screen.
    let mut elements = r.elements.clone();
    elements.insert(2, Element::new("doco:Paragraph", "SMPTE", "ocr", "ocr"));
    time_frame_readings(&mut elements);
    assert_eq!(elements[2].time_span(), Some(TimeSpan::new(10_000, 20_000)));
    assert!(elements[2].on_screen);
}

/// `ffprobe`, when installed, reads what was separated as this crate's
/// probe does. Optional: the crate's own probe is the check that always runs.
mod ffprobe {
    pub fn agrees(name: &str, bytes: &[u8], ms: u64) {
        let installed = std::process::Command::new("ffprobe")
            .arg("-version")
            .output()
            .is_ok_and(|o| o.status.success());
        if !installed {
            return;
        }
        let path =
            std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("separated-{name}"));
        std::fs::write(&path, bytes).unwrap();
        let out = std::process::Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "csv=p=0",
            ])
            .arg(&path)
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let theirs: f64 = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(-1.0);
        assert!(
            (theirs * 1000.0 - ms as f64).abs() <= 300.0,
            "{name}: ffprobe {theirs} s, probe {ms} ms"
        );
    }
}

#[test]
fn a_recording_whose_speech_is_not_asked_for_is_cut_into_its_frames_alone() {
    // Its speech read from its subtitles: no part of its sound is made.
    let options = SplitOptions::default().with_request(Options::default().with_speech(false));
    let tone = split(&fixture("tone.mp3"), &options).unwrap_err();
    assert!(
        matches!(&tone, MediaError::NotSendable { why, .. } if why.contains("speech is not asked for")),
        "{tone}"
    );
    let Some(ffmpeg) = ffmpeg() else { return };
    let s = cut_with(&ffmpeg, "bars.webm", &options).unwrap();
    assert!(s.parts.is_empty(), "{:?}", s.parts.len());
    assert_eq!(
        s.audio_left_out.as_deref(),
        Some("its speech is not asked for")
    );
    assert!(!s.frames.is_empty());
}

/// Of two sound tracks, the parts hold the one chosen, copied or decoded.
/// The second is a tone, the first silence: the sizes tell them apart.
#[test]
fn the_parts_hold_the_sound_track_chosen() {
    let size = |s: &Split| s.parts.iter().map(|p| p.bytes.len()).sum::<usize>();
    let one = |nth| {
        SplitOptions::default()
            .with_pictures(false)
            .with_audio_track(Some(nth))
    };
    for name in [
        "tracks.mp4",
        "tracks.mkv",
        "tracks.ts",
        "tracks.avi",
        "tracks.mka",
    ] {
        let data = fixture(name);
        let [first, second] = [0, 1].map(|nth| split(&data, &one(nth)).unwrap());
        assert!(size(&second) > size(&first) + 500, "{name}");
        let gone = split(&data, &one(2)).unwrap_err().to_string();
        assert!(gone.contains("no sound track 3"), "{gone}");
    }
    // Decoded: a program stream tells its tracks by no name of its own.
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    let [first, second] = [0, 1].map(|nth| cut_with(&ffmpeg, "tracks.mpg", &one(nth)).unwrap());
    assert_eq!(first.sound_decoder, None, "the first is separated");
    assert!(second.sound_decoder.is_some());
    assert_eq!(second.parts[0].probe.container, Container::Flac);
    // A tone at full rate: far more than silence's FLAC would hold.
    assert!(size(&second) > 10_000, "{}", size(&second));
}

/// What ffmpeg hears in a recording written again with one sound track is
/// the track chosen: the first silent, the second a tone.
#[test]
fn ffmpeg_hears_the_sound_track_kept_in_what_is_written_again() {
    use fluree_doc_ffmpeg::{Demuxer, Input, Track};
    let Some(ffmpeg) = ffmpeg() else {
        return;
    };
    for name in ["tracks.mp4", "tracks.mkv", "tracks.ts", "tracks.avi"] {
        for (nth, tone) in [(0, false), (1, true)] {
            let o = SplitOptions::default().with_audio_track(Some(nth));
            let (bytes, p) = one_sound_track(&fixture(name), &o).unwrap();
            let demuxer = match p.container {
                Container::MpegTs => Demuxer::MpegTs,
                Container::Avi => Demuxer::Avi,
                Container::Matroska | Container::WebM => Demuxer::Matroska,
                _ => Demuxer::Mov,
            };
            let input = Input::bytes(&bytes, demuxer).unwrap();
            let mut pcm = ffmpeg.pcm(&input, Track::Nth(0), 60_000).unwrap();
            let mut heard = Vec::new();
            while pcm.read(&mut heard).unwrap() > 0 {}
            assert_eq!(pcm.errors(), (0, None), "{name} {nth}");
            let seconds = heard.len() as f64 / 16_000.0;
            assert!((2.7..3.4).contains(&seconds), "{name} {nth}: {seconds} s");
            let middle = &heard[16_000..32_000];
            let loud = middle.iter().map(|s| s.abs()).fold(0.0, f32::max) > 0.05;
            assert_eq!(loud, tone, "{name} {nth}");
        }
    }
}
