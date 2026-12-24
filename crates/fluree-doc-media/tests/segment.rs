//! Videos cut at their keyframes into segments (`fluree_doc_media::segment`),
//! picture and sound copied without decoding: each fixture's segments read
//! back as videos of the container a model takes, follow one another
//! without a gap, stay under their bounds, and put their answers back on
//! one timeline.

use fluree_doc_media::{
    one_sound_track, probe, request, segment, Container, Cut, MediaError, Options, SplitOptions,
    TrackKind,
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
    let answers = [Ok(json!({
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
        Ok(json!({"turns": [], "on_screen": []}).to_string())];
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

/// Two sound tracks: English silence, then a French tone, the default.
const TRACKS: [&str; 3] = ["tracks.mp4", "tracks.mkv", "tracks.ts"];

/// The one sound track of `bytes`, beside one of video.
fn only_sound(bytes: &[u8]) -> fluree_doc_media::Track {
    let p = probe(bytes).unwrap();
    assert_eq!(p.tracks.len(), 2, "{p:?}");
    assert!(p.has_video());
    let sound = p.audio_tracks().next().unwrap().clone();
    sound
}

#[test]
fn a_recording_says_the_language_the_name_and_the_default_of_its_sound_tracks() {
    for name in TRACKS.into_iter().chain(["tracks.mka"]) {
        let p = probe(&fixture(name)).unwrap();
        let spoken: Vec<_> = p.audio_tracks().map(|t| t.language.as_deref()).collect();
        assert_eq!(spoken, [Some("eng"), Some("fra")], "{name}");
        // A transport stream flags no default: its first is read.
        let read = match name {
            "tracks.mp4" | "tracks.mkv" => 1,
            _ => 0,
        };
        assert_eq!(p.audio_track(None).unwrap().0, read, "{name}");
        assert_eq!(p.audio_track(Some(0)).unwrap().0, 0, "{name}");
        assert_eq!(p.audio_track(Some(2)), None, "{name}");
        assert_eq!(p.audio_in("fr"), Some(1), "{name}");
        assert_eq!(p.audio_in("de"), None, "{name}");
    }
    let p = probe(&fixture("tracks.mkv")).unwrap();
    assert_eq!(
        p.audio_track(None).unwrap().1.name.as_deref(),
        Some("Doublage")
    );
    // AVI declares none of it, and tells its streams by their number.
    let p = probe(&fixture("tracks.avi")).unwrap();
    let told: Vec<_> = p
        .audio_tracks()
        .map(|t| (t.id, t.language.clone()))
        .collect();
    assert_eq!(told, [(Some(1), None), (Some(2), None)]);
}

/// The tone compresses to more than the silence: which of the two a
/// segment holds is told by its sound's bytes.
#[test]
fn each_segment_holds_the_sound_track_chosen_alone() {
    for name in TRACKS.into_iter().chain(["tracks.avi"]) {
        let data = fixture(name);
        let mut size = [0usize; 2];
        for (nth, size) in size.iter_mut().enumerate() {
            let s = segment(&data, &short().with_audio_track(Some(nth))).unwrap();
            assert!(s.parts.len() > 1, "{name}");
            for p in &s.parts {
                only_sound(&p.bytes);
                *size += p.bytes.len();
            }
        }
        assert!(size[1] > size[0] + 500, "{name}: {size:?}");
        let unasked = segment(&data, &short()).unwrap();
        let unasked: usize = unasked.parts.iter().map(|p| p.bytes.len()).sum();
        let read = probe(&data).unwrap().audio_track(None).unwrap().0;
        assert_eq!(unasked, size[read], "{name}");
        assert!(matches!(
            segment(&data, &short().with_audio_track(Some(2))),
            Err(MediaError::NotSegmented { .. })
        ));
    }
}

#[test]
fn a_recording_of_several_sound_tracks_is_written_again_with_one() {
    for name in TRACKS.into_iter().chain(["tracks.avi"]) {
        let data = fixture(name);
        let whole = probe(&data).unwrap().duration_ms.unwrap();
        for nth in [0, 1] {
            let o = SplitOptions::default().with_audio_track(Some(nth));
            let (bytes, p) = one_sound_track(&data, &o).unwrap_or_else(|e| panic!("{name}: {e}"));
            only_sound(&bytes);
            assert_eq!(probe(&bytes).unwrap().container, p.container);
            let d = p.duration_ms.unwrap();
            assert!(d.abs_diff(whole) <= 250, "{name}: {d} of {whole}");
            assert!(request(&p, &Options::default()).is_ok(), "{name}");
        }
    }
    // Sound alone: that track's, as it is separated.
    let o = SplitOptions::default().with_audio_track(Some(1));
    let (bytes, p) = one_sound_track(&fixture("tracks.mka"), &o).unwrap();
    assert_eq!(p.container, Container::Flac);
    assert_eq!(probe(&bytes).unwrap().tracks.len(), 1);
}

/// What ffprobe would read of a transport stream cut: its program map
/// names the streams kept alone, its checksum right.
#[test]
fn a_transport_stream_s_map_names_the_sound_kept_alone() {
    let data = fixture("tracks.ts");
    let o = SplitOptions::default().with_audio_track(Some(1));
    let (bytes, _) = one_sound_track(&data, &o).unwrap();
    let pids: std::collections::BTreeSet<u16> = bytes
        .chunks(188)
        .map(|p| (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2]))
        .collect();
    assert!(pids.contains(&0x102) && !pids.contains(&0x101), "{pids:?}");
    let map = bytes
        .chunks(188)
        .filter(|p| (u16::from(p[1] & 0x1F) << 8) | u16::from(p[2]) == 0x1000)
        .collect::<Vec<_>>();
    assert_eq!(map.len(), 1);
    let len = (usize::from(map[0][6] & 0x0F) << 8) | usize::from(map[0][7]);
    // The checksum of a section with its own checksum is nought.
    let crc = map[0][5..8 + len].iter().fold(u32::MAX, |crc, b| {
        (0..8).fold(crc ^ (u32::from(*b) << 24), |crc, _| {
            (crc << 1) ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
        })
    });
    assert_eq!(crc, 0);
}

/// The matrix of the video track's header in an ISO base media file, read
/// byte by byte: past the 40 bytes before it, or the 52 of version 1.
fn picture_matrix(bytes: &[u8]) -> [u32; 9] {
    bytes
        .windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"tkhd")
        .find_map(|(i, _)| {
            let body = &bytes[i + 4..];
            let at = if body[0] == 1 { 52 } else { 40 };
            let word = |k: usize| u32::from_be_bytes(body[at + 4 * k..][..4].try_into().unwrap());
            // A sound's is 0 wide.
            (word(9) > 0).then(|| std::array::from_fn(word))
        })
        .expect("a video track")
}

/// A phone held upright stores its picture lying on its side and says so in
/// the track's matrix: each segment says it too, and a copy with one sound
/// track, or the model is sent the picture on its side.
#[test]
fn a_video_filmed_upright_is_turned_the_same_in_each_segment() {
    let upright = [0, 0xFFFF_0000, 0, 0x1_0000, 0, 0, 0, 0, 0x4000_0000];
    let other_way = [0, 0x1_0000, 0, 0xFFFF_0000, 0, 0, 0, 0, 0x4000_0000];
    let level = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];
    for (name, matrix) in [
        ("rotated.mp4", upright),
        ("rotated.mov", upright),
        ("rotated.mkv", upright),
        ("rotated-back.mkv", other_way),
        ("seg.mp4", level),
        ("seg-h264.mkv", level),
    ] {
        let data = fixture(name);
        if !name.ends_with(".mkv") {
            assert_eq!(picture_matrix(&data), matrix, "{name}");
        }
        let s = segment(&data, &short()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(s.parts.len() >= 3, "{name}");
        for p in &s.parts {
            assert_eq!(picture_matrix(&p.bytes), matrix, "{name}: {p:?}");
        }
        let (whole, _) = one_sound_track(&data, &SplitOptions::default()).unwrap();
        assert_eq!(picture_matrix(&whole), matrix, "{name}: whole");
    }
}
