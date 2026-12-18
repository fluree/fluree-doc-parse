//! A recording cut into parts and frames (`fluree_doc_media::split`): its
//! packets listed from a container that may lie about them, its sound
//! copied out and cut, its keyframes decoded. Whatever the input, each part
//! cut reads back as a recording of its own, the parts follow one another,
//! the frames kept are in time order and as far apart as asked; an AIFF
//! rewrapped as WAV reads back as WAV.
#![no_main]
use fluree_doc_media::{
    probe, probe_as, sendable, split, Container, FrameOptions, Options, SplitOptions,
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
