//! Recordings cut into parts and frames (`fluree_doc_media::split`): each
//! fixture's sound separated into a file of its own codec that reads back
//! as a recording, long sound cut into parts that put their answers back on
//! one timeline, and frames kept where the shots change.

use fluree_doc_media::{
    probe, request, sendable, split, Container, MediaError, Options, Split, SplitOptions,
    TrackKind, PART_NOT_READ,
};
#[cfg(feature = "vp8")]
use fluree_doc_media::{time_frame_readings, FrameOptions, Kept};
#[cfg(feature = "vp8")]
use fluree_doc_model::{Element, TimeSpan};
use serde_json::json;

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
fn a_video_whose_frames_are_not_decoded_still_has_its_sound_separated() {
    let s = cut("bars.3gp");
    assert!(s.frames.is_empty());
    assert!(
        s.frames_left_out
            .as_deref()
            .unwrap()
            .contains("MPEG-4 Part 2"),
        "{s:?}"
    );
    assert_eq!(s.parts.len(), 1);
    #[cfg(not(feature = "h264"))]
    {
        let s = cut("bars.mp4");
        assert!(
            s.frames_left_out
                .as_deref()
                .unwrap()
                .contains("`h264` feature"),
            "{s:?}"
        );
        assert_eq!(s.parts.len(), 1);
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

#[cfg(feature = "vp8")]
#[test]
fn a_frame_is_kept_at_each_cut_of_a_vp8_video() {
    let s = cut("cuts.webm");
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
            (30_000, 40_000, Kept::Cut)
        ]
    );
    // Each a JPEG at the video's size, under the cap.
    for f in &s.frames {
        assert_eq!((f.width, f.height), (128, 72));
        assert_eq!(&f.jpeg[..3], &[0xFF, 0xD8, 0xFF]);
    }
    let r = &s.frame_report;
    assert_eq!(r.candidates, 12);
    // Keyframes within five seconds of the last kept are not decoded.
    assert!(r.decoded < r.candidates, "{r:?}");
    assert_eq!(r.decode_errors, 0);
}

#[cfg(feature = "vp8")]
#[test]
fn frames_kept_are_bounded_by_the_gaps_and_the_cap() {
    let data = fixture("cuts.webm");
    let o = SplitOptions::default().with_frames(FrameOptions::default().with_gaps(15_000, 60_000));
    let s = split(&data, &o).unwrap();
    // The first keyframe fifteen seconds on is at 18 s, a cut from the
    // first shot; the next past 33 s at 34 s, a cut from the second.
    assert_eq!(
        s.frames.iter().map(|f| f.time_ms).collect::<Vec<_>>(),
        vec![0, 18_000, 34_000]
    );
    let o = SplitOptions::default().with_frames(FrameOptions::default().with_max_frames(2));
    let s = split(&data, &o).unwrap();
    assert_eq!(s.frames.len(), 2);
    // The next keyframe, at 14 s, is where the walk stopped.
    assert_eq!(s.frame_report.stopped_at_ms, Some(14_000));
}

#[cfg(feature = "vp8")]
#[test]
fn a_keyframe_only_decoder_leaves_a_gap_it_cannot_fill_and_counts_it() {
    // The fixture's keyframes are four seconds apart: a three-second floor
    // is past what a decoder of keyframes alone can hold.
    let o = SplitOptions::default().with_frames(FrameOptions::default().with_gaps(1_000, 3_000));
    let s = split(&fixture("cuts.webm"), &o).unwrap();
    assert!(s.frame_report.gaps_left > 0, "{:?}", s.frame_report);
}

#[cfg(feature = "av1")]
#[test]
fn av1_frames_are_kept_at_cuts_and_filled_at_the_minute_between_sparse_keyframes() {
    let s = cut("cuts-av1.mp4");
    assert_eq!(
        s.frames.iter().map(|f| f.time_ms).collect::<Vec<_>>(),
        vec![0, 10_000, 20_000, 30_000]
    );
    // One keyframe in 130 s: the frames at the minute decoded from it.
    let s = cut("sparse-av1.mkv");
    assert_eq!(
        s.frames
            .iter()
            .map(|f| (f.time_ms, f.kept))
            .collect::<Vec<_>>(),
        vec![
            (0, Kept::First),
            (60_000, Kept::Floor),
            (120_000, Kept::Floor)
        ]
    );
    assert_eq!(s.frame_report.gaps_left, 0);
}

#[cfg(feature = "h264")]
#[test]
fn h264_frames_are_kept_at_cuts_and_filled_at_the_minute_between_sparse_keyframes() {
    let s = cut("cuts-h264.mp4");
    assert_eq!(
        s.frames.iter().map(|f| f.time_ms).collect::<Vec<_>>(),
        vec![0, 10_000, 20_000, 30_000]
    );
    let s = cut("sparse-h264.mp4");
    assert_eq!(
        s.frames.iter().map(|f| f.time_ms).collect::<Vec<_>>(),
        vec![0, 60_000, 120_000]
    );
    assert_eq!(s.frame_report.gaps_left, 0);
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
    let not_read = r
        .notes
        .warnings
        .iter()
        .find(|w| w.kind == PART_NOT_READ)
        .map(|w| w.count);
    assert_eq!(not_read, Some(1));
    assert_eq!(r.notes.transcriptions.len(), 3);
    // With no part read, the reading fails.
    let none = vec![Err("down".to_string()); 4];
    assert!(s.place(&requests, &none, None).is_err());
}

#[cfg(feature = "vp8")]
#[test]
fn frames_are_figures_at_their_times_and_what_is_read_in_them_takes_their_time() {
    let s = cut("cuts.webm");
    let r = s.place(&[], &[], None).unwrap();
    let figures: Vec<(Option<&str>, Option<TimeSpan>)> = r
        .elements
        .iter()
        .map(|e| (e.figure.as_deref(), e.time))
        .collect();
    assert_eq!(
        figures[1],
        (Some("figure-0-2"), Some(TimeSpan::new(10_000, 20_000)))
    );
    let media = s.media();
    assert_eq!(media.len(), 4);
    assert_eq!(media[1].tag(), "m2");
    let fluree_doc_model::MediaSource::Part(part) = &media[1].source else {
        panic!()
    };
    assert_eq!(s.frame_bytes(part), Some(s.frames[1].jpeg.as_slice()));
    // What a reader placed after a figure takes its time and is on screen.
    let mut elements = r.elements.clone();
    elements.insert(2, Element::new("doco:Paragraph", "SMPTE", "ocr", "ocr"));
    time_frame_readings(&mut elements);
    assert_eq!(elements[2].time, Some(TimeSpan::new(10_000, 20_000)));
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
    #[cfg(feature = "vp8")]
    {
        let s = split(&fixture("bars.webm"), &options).unwrap();
        assert!(s.parts.is_empty(), "{:?}", s.parts.len());
        assert_eq!(
            s.audio_left_out.as_deref(),
            Some("its speech is not asked for")
        );
        assert!(!s.frames.is_empty());
    }
}
