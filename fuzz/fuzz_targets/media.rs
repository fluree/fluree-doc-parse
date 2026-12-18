//! Audio and video: a recording's container read without decoding, and a
//! model's answer read and placed. The first byte picks: even, the rest is
//! a recording, sniffed, probed and asked for; odd, the rest is a model's
//! answer to a minute of video (bit 1 set: with shots asked for), placed
//! and rendered through the output its bytes pick.
#![no_main]
use fluree_doc_media::{
    place, probe_as, request, sniff, Container, Options, Probe, Track, TrackKind,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Some((&pick, rest)) = data.split_first() else {
        return;
    };
    if pick & 1 == 0 {
        if let Some(c) = sniff(rest) {
            if let Ok(p) = probe_as(rest, c) {
                assert_eq!(p.bytes, rest.len() as u64);
                assert_ne!(p.duration_ms, Some(0), "a duration of zero is none");
                let _ = request(&p, &Options::default().with_describe_shots(true));
            }
        }
        return;
    }
    let probe = Probe {
        container: Container::Mp4,
        tracks: vec![
            Track {
                kind: TrackKind::Video,
                codec: "H.264".into(),
            },
            Track {
                kind: TrackKind::Audio,
                codec: "AAC".into(),
            },
        ],
        duration_ms: Some(60_000),
        bytes: 1000,
    };
    let options = Options::default().with_describe_shots(pick & 2 != 0);
    let Ok(request) = request(&probe, &options) else {
        return;
    };
    let answer = String::from_utf8_lossy(rest);
    fluree_doc_parse_fuzz::reading(data, || {
        if let Ok(read) = place(&probe, &request, &answer, Some("fuzz")) {
            for e in &read.elements {
                let span = e
                    .time_span()
                    .expect("every element of a recording is timed");
                assert!(span.start_ms <= span.end_ms && span.end_ms <= 60_000);
            }
            let starts: Vec<u64> = read
                .elements
                .iter()
                .filter_map(|e| e.time_span())
                .map(|t| t.start_ms)
                .collect();
            assert!(
                starts.windows(2).all(|w| w[0] <= w[1]),
                "out of time order: {starts:?}"
            );
            fluree_doc_parse_fuzz::check_with(&read.elements, &read.notes);
        }
    });
});
