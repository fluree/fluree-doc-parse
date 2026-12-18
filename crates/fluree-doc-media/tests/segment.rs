//! Videos cut at their keyframes into segments (`fluree_doc_media::segment`),
//! picture and sound copied without decoding: each fixture's segments read
//! back as videos of the container a model takes, follow one another
//! without a gap, stay under their bounds, and put their answers back on
//! one timeline.

use fluree_doc_media::{
    probe, segment, Container, Cut, MediaError, Options, SplitOptions, TrackKind,
};
use serde_json::json;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// Segments of 1.5 s at most: the fixtures have a keyframe a second.
fn short() -> SplitOptions {
    SplitOptions::default().with_max_part_ms(Some(1_500))
}

/// `(fixture, what its segments are written as, their codecs, video first)`.
const CUT: &[(&str, Container, [&str; 2])] = &[
    ("seg.mp4", Container::Mp4, ["H.264", "AAC"]),
    ("seg-h264.mkv", Container::Mp4, ["H.264", "AAC"]),
    ("seg-vp9.webm", Container::WebM, ["VP9", "Opus"]),
    ("seg.avi", Container::Avi, ["MPEG-4 Part 2", "MP3"]),
    ("seg-h264.avi", Container::Mp4, ["H.264", "MP3"]),
    ("seg.flv", Container::Mp4, ["H.264", "AAC"]),
    ("seg.ts", Container::MpegTs, ["H.264", "AAC"]),
];

#[test]
fn each_video_is_cut_at_its_keyframes_into_videos_a_model_takes() {
    for &(name, container, codecs) in CUT {
        let data = fixture(name);
        let whole = probe(&data).unwrap().duration_ms.unwrap();
        let s = segment(&data, &short()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(s.cut, Cut::Segments);
        assert!(s.frames.is_empty());
        assert!((3..=5).contains(&s.parts.len()), "{name}: {:?}", s.parts);
        let mut end = 0;
        for (k, p) in s.parts.iter().enumerate() {
            let again = probe(&p.bytes).unwrap_or_else(|e| panic!("{name} {k}: {e}"));
            assert_eq!(again.container, container, "{name} {k}");
            let mut tracks = again.tracks.clone();
            tracks.sort_by_key(|t| t.kind != TrackKind::Video);
            let got: Vec<&str> = tracks.iter().map(|t| t.codec.as_str()).collect();
            assert_eq!(got, codecs, "{name} {k}");
            assert_eq!(p.offset_ms, end, "{name}: segments follow one another");
            assert!(p.duration_ms <= 1_500, "{name} {k}: {p:?}");
            end = p.offset_ms + p.duration_ms;
            let r = p.request(&Options::default()).unwrap();
            assert!(r.on_screen, "{name}: a segment is asked as a video");
            assert_eq!(r.duration_ms, p.duration_ms);
        }
        assert!(end.abs_diff(whole) <= 250, "{name}: {end} of {whole}");
    }
}

#[test]
fn a_segment_is_bounded_by_the_request_its_base64_counted() {
    let data = fixture("seg.mp4");
    // Some 10 KB of room: about a second of this video each.
    let o = SplitOptions::default().with_request(Options::default().with_max_request_bytes(20_000));
    let s = segment(&data, &o).unwrap();
    assert!(s.parts.len() >= 3, "{:?}", s.parts);
    for p in &s.parts {
        assert!(p.request(&o.request).is_ok(), "{p:?}");
    }
}

#[test]
fn keyframes_further_apart_than_a_segment_holds_are_refused_with_why() {
    let data = fixture("sparse-h264.mp4");
    let e = segment(&data, &short()).unwrap_err();
    let MediaError::NotSegmented { why, .. } = &e else {
        panic!("{e:?}")
    };
    assert!(why.contains("02:10.000 later"), "{why}");
}

#[test]
fn what_is_not_cut_so_says_why() {
    for (name, said) in [
        ("tone.mp3", "no picture"),
        ("bars.mpg", "program stream"),
        ("bars.wmv", "ASF"),
        ("bars.mkv", "MPEG-4 Part 2 with MP3"),
        ("bars.flv", "in FLV is not rewritten"),
    ] {
        match segment(&fixture(name), &short()) {
            Err(MediaError::NotSegmented { why, .. }) => {
                assert!(why.contains(said), "{name}: {why}")
            }
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn the_answers_of_segments_are_put_back_on_one_timeline_joined_at_their_cuts() {
    let data = fixture("seg.mp4");
    let s = segment(&data, &short()).unwrap();
    let requests = s.requests(&Options::default()).unwrap();
    // The same speaker and the same caption either side of the cut at 1 s.
    let answers = vec![
        Ok(json!({
            "turns": [{"speaker": "Ada", "start": "00:00.200", "end": "00:01.000", "text": "Here is"}],
            "on_screen": [{"start": "00:00.500", "end": "00:01.000", "text": "Plan"}],
        })
        .to_string()),
        Ok(json!({
            "turns": [{"speaker": "Ada", "start": "00:00.000", "end": "00:00.600", "text": "the plan."}],
            "on_screen": [{"start": "00:00.000", "end": "00:00.900", "text": "Plan"}],
        })
        .to_string()),
        Ok(json!({"turns": [], "on_screen": [{"start": "00:00.100", "end": "00:00.400", "text": "End"}]})
            .to_string()),
        Ok(json!({"turns": [], "on_screen": []}).to_string()),
    ];
    let reading = s
        .place(&requests, &answers[..s.parts.len()], Some("m"))
        .unwrap();
    let texts: Vec<(&str, u64, u64)> = reading
        .elements
        .iter()
        .map(|e| {
            let t = e.time_span().unwrap();
            (e.text.as_str(), t.start_ms, t.end_ms)
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            ("Ada: Here is the plan.", 200, 1600),
            ("Plan", 500, 1900),
            ("End", 2100, 2400)
        ],
        "{texts:?}"
    );
    assert_eq!(reading.notes.transcriptions.len(), s.parts.len());
    assert_eq!(reading.notes.transcriptions[1].sent.mime, "video/mp4");
}
