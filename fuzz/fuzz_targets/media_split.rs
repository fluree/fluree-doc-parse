//! A recording cut into parts and frames (`fluree_doc_media::split`): its
//! packets listed from a container that may lie about them, its sound
//! copied out and cut, its keyframes decoded. Whatever the input, each part
//! cut reads back as a recording of its own, the parts follow one another,
//! the frames kept are in time order and as far apart as asked; an AIFF
//! rewrapped as WAV reads back as WAV. A video cut at its keyframes
//! (`fluree_doc_media::segment`): each segment written reads back as a
//! recording, within its bounds, the segments in order. Its text tracks
//! (`fluree_doc_media::subtitles`): each cue within its bounds and the
//! recording's duration, in time order, the cues and their text within the
//! limits; a track chosen is one of those read, and reads as turns within
//! the recording.
#![no_main]
use fluree_doc_media::{
    probe, probe_as, segment, sendable, split, Container, FrameOptions, Options, SplitOptions,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok((sent, p)) = sendable(data) {
        if probe(data).is_ok_and(|o| o.container == Container::Aiff) {
            assert_eq!(p.container, Container::Wav);
            assert_eq!(probe(&sent).map(|q| q.container).ok(), Some(Container::Wav));
        }
    }
    // Small parts, so that a small input is cut into several; few frames
    // decoded, as a frame stating thousands of pixels a side is a second's
    // work to decode.
    let frames = FrameOptions::default()
        .with_gaps(1_000, 4_000)
        .with_max_frames(8)
        .with_decode_limits(16, 16);
    let options = SplitOptions::default()
        .with_request(Options::default().with_max_duration_ms(2_000))
        .with_frames(frames);
    segments(data);
    text_tracks(data);
    let Ok(s) = split(data, &options) else {
        return;
    };
    let mut end = 0u64;
    for part in &s.parts {
        // Read as what it was cut as: a part of one MP3 frame is not
        // sniffed as one (a single frame alone is not), and is one.
        probe_as(&part.bytes, part.probe.container).expect("a part reads back as a recording");
        assert!(part.duration_ms > 0, "a part lasts some time: {part:?}");
        assert!(
            part.offset_ms + 1 >= end,
            "parts out of order: {:?}",
            s.parts
        );
        assert!(
            part.duration_ms <= 2_000 + 1,
            "a part past its bound: {part:?}"
        );
        end = part.offset_ms + part.duration_ms;
        assert!(
            part.request(&options.request).is_ok(),
            "a part cannot be sent: {part:?}"
        );
    }
    assert!(s.frames.len() <= 8);
    for w in s.frames.windows(2) {
        assert!(
            w[1].time_ms >= w[0].time_ms + 1_000 - 1,
            "frames too close: {:?}",
            s.frames
        );
    }
    for f in &s.frames {
        assert!(f.width <= 768 && f.height <= 768 && f.end_ms >= f.time_ms);
        assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8]);
    }
});

/// Segments of two seconds and 64 KB at most: a small video is cut into
/// several, and each must be written within them.
fn segments(data: &[u8]) {
    let request = Options::default()
        .with_max_request_bytes(64 << 10)
        .with_max_video_duration_ms(2_000);
    let options = SplitOptions::default().with_request(request);
    let Ok(s) = segment(data, &options) else {
        return;
    };
    assert!(!s.parts.is_empty() && s.parts.len() <= 64);
    let mut end = 0u64;
    for part in &s.parts {
        probe_as(&part.bytes, part.probe.container).expect("a segment reads back as a recording");
        assert!(part.duration_ms > 0, "a segment lasts some time: {part:?}");
        assert!(
            part.offset_ms >= end,
            "segments out of order: {:?}",
            s.parts
        );
        end = part.offset_ms + part.duration_ms;
        assert!(part.bytes.len() <= 64 << 10, "a segment past its bound");
        assert!(
            part.request(&options.request).is_ok(),
            "a segment cannot be sent: {part:?}"
        );
    }
}

/// The recording's subtitles, read within their limits, chosen by the rule
/// or by any track, and read as turns.
fn text_tracks(data: &[u8]) {
    use fluree_doc_media::subtitles as subs;
    let found = subs::subtitles(data);
    let (mut cues, mut bytes) = (0usize, 0usize);
    for t in &found.tracks {
        for w in t.cues.windows(2) {
            assert!(w[0].start_ms <= w[1].start_ms, "cues out of order: {t:?}");
        }
        for c in &t.cues {
            assert!(
                c.start_ms <= c.end_ms,
                "a cue ending before it starts: {c:?}"
            );
            assert!(c.text.len() <= subs::MAX_CUE_BYTES, "a cue past its bound");
            assert!(!c.text.trim().is_empty(), "a cue of no words: {c:?}");
            if let Some(d) = found.duration_ms {
                assert!(c.end_ms <= d, "a cue past the recording's end: {c:?}");
            }
            bytes += c.text.len();
        }
        cues += t.cues.len();
    }
    assert!(cues <= subs::MAX_CUES && bytes <= subs::MAX_TEXT_BYTES);
    let selection = subs::select(&found);
    assert_eq!(selection.verdicts.len(), found.tracks.len());
    let any = subs::select_any(&found);
    for i in selection.chosen.into_iter().chain(any) {
        assert!(i < found.tracks.len());
        let Ok(r) = subs::read_track(&found, i) else {
            continue;
        };
        for e in &r.elements {
            let turn = e.turn.as_ref().expect("a subtitle element is a turn");
            assert!(turn.span.start_ms <= turn.span.end_ms);
            if let Some(d) = found.duration_ms {
                assert!(turn.span.end_ms <= d, "a turn past the recording's end");
            }
        }
        let n = r.elements.len();
        assert_eq!(subs::with_turns(Vec::new(), r.elements).len(), n);
    }
}
