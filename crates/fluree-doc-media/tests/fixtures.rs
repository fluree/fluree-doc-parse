//! Each committed fixture, made by `ffmpeg` from its synthetic test sources
//! (`tests/fixtures/README.md`), is recognised by its content and read as
//! `ffprobe` reads it: its container, its tracks' codecs, its duration.

use fluree_doc_media::{probe, request, sniff, Container, Options, TrackKind};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

/// `(file, container, codecs video first, duration in ms as ffprobe gives
/// it, give or take `slack`, the type declared)`. The slack is a frame or
/// a clock tick: an MP3 timed by its frame count keeps the encoder's delay
/// and padding, a transport stream is timed from its first clock reference
/// to its last, not to its last frame's end.
type Expected = (
    &'static str,
    Container,
    &'static [&'static str],
    u64,
    u64,
    &'static str,
);
const EXPECTED: &[Expected] = &[
    ("tone.wav", Container::Wav, &["PCM"], 2000, 0, "audio/wav"),
    (
        "tone.aiff",
        Container::Aiff,
        &["PCM"],
        2000,
        0,
        // Vertex lists no type for AIFF: read, and sent only rewrapped as
        // WAV (`sendable`, tests/split.rs).
        "-",
    ),
    (
        "tone.mp3",
        Container::MpegAudio,
        &["MP3"],
        2000,
        200,
        "audio/mp3",
    ),
    (
        "tone.aac",
        Container::Adts,
        &["AAC"],
        2175,
        130,
        "audio/x-aac",
    ),
    ("tone.m4a", Container::Mp4, &["AAC"], 2000, 0, "audio/m4a"),
    (
        "tone.flac",
        Container::Flac,
        &["FLAC"],
        2000,
        0,
        "audio/flac",
    ),
    (
        "tone.ogg",
        Container::Ogg,
        &["Vorbis"],
        2000,
        0,
        "audio/ogg",
    ),
    (
        "tone.opus",
        Container::Ogg,
        &["Opus"],
        2006,
        10,
        "audio/ogg",
    ),
    (
        "tone.webm",
        Container::WebM,
        &["Opus"],
        2008,
        0,
        "audio/webm",
    ),
    (
        "live.webm",
        Container::WebM,
        &["Opus"],
        2000,
        30,
        "audio/webm",
    ),
    (
        "bars.mp4",
        Container::Mp4,
        &["H.264", "AAC"],
        2000,
        0,
        "video/mp4",
    ),
    (
        "fragmented.mp4",
        Container::Mp4,
        &["H.264"],
        2000,
        0,
        "video/mp4",
    ),
    (
        "bars.mov",
        Container::QuickTime,
        &["H.264", "AAC"],
        2000,
        0,
        "video/quicktime",
    ),
    (
        "bars.3gp",
        Container::ThreeGpp,
        &["MPEG-4 Part 2", "AAC"],
        2000,
        0,
        "video/3gpp",
    ),
    (
        "bars.webm",
        Container::WebM,
        &["VP8", "Opus"],
        2008,
        0,
        "video/webm",
    ),
    (
        "bars.mkv",
        Container::Matroska,
        &["MPEG-4 Part 2", "MP3"],
        2138,
        0,
        "video/webm",
    ),
    (
        "bars.avi",
        Container::Avi,
        &["MPEG-4 Part 2", "MP3"],
        2200,
        200,
        "video/avi",
    ),
    (
        "bars.ts",
        Container::MpegTs,
        &["MPEG-2 video", "MP2"],
        2030,
        250,
        "video/mpeg",
    ),
    (
        "bars.mpg",
        Container::MpegPs,
        &["MPEG-1/2 video", "MPEG audio"],
        1656,
        400,
        "video/mpeg",
    ),
    (
        "bars.flv",
        Container::Flv,
        &["Sorenson H.263", "MP3"],
        2100,
        150,
        "video/x-flv",
    ),
    (
        "bars.wmv",
        Container::Asf,
        &["WMV 8", "WMA 2"],
        2128,
        100,
        "video/wmv",
    ),
    (
        "rotated.mkv",
        Container::Matroska,
        &["H.264", "AAC"],
        4128,
        200,
        "video/webm",
    ),
    (
        "rotated-back.mkv",
        Container::Matroska,
        &["H.264", "AAC"],
        4128,
        200,
        "video/webm",
    ),
    (
        "rotated.mov",
        Container::QuickTime,
        &["H.264", "AAC"],
        4000,
        150,
        "video/quicktime",
    ),
    (
        "rotated.mp4",
        Container::Mp4,
        &["H.264", "AAC"],
        4000,
        150,
        "video/mp4",
    ),
    (
        "seg.mp4",
        Container::Mp4,
        &["H.264", "AAC"],
        4000,
        150,
        "video/mp4",
    ),
    (
        "seg-h264.mkv",
        Container::Matroska,
        &["H.264", "AAC"],
        4128,
        200,
        "video/webm",
    ),
    (
        "seg-vp9.webm",
        Container::WebM,
        &["VP9", "Opus"],
        4008,
        150,
        "video/webm",
    ),
    (
        "seg.avi",
        Container::Avi,
        &["MPEG-4 Part 2", "MP3"],
        4200,
        250,
        "video/avi",
    ),
    (
        "seg-h264.avi",
        Container::Avi,
        &["H.264", "MP3"],
        4200,
        250,
        "video/avi",
    ),
    (
        "seg.flv",
        Container::Flv,
        &["H.264", "AAC"],
        4200,
        250,
        "video/x-flv",
    ),
    (
        "seg.ts",
        Container::MpegTs,
        &["H.264", "AAC"],
        4128,
        250,
        "video/mpeg",
    ),
];

#[test]
fn every_fixture_is_read_as_ffprobe_reads_it() {
    let mut wrong = Vec::new();
    for &(name, container, codecs, ms, slack, mime) in EXPECTED {
        let data = fixture(name);
        if sniff(&data) != Some(container) {
            wrong.push(format!("{name}: sniffed {:?}", sniff(&data)));
            continue;
        }
        let p = match probe(&data) {
            Ok(p) => p,
            Err(e) => {
                wrong.push(format!("{name}: {e}"));
                continue;
            }
        };
        let mut tracks = p.tracks.clone();
        tracks.sort_by_key(|t| t.kind != TrackKind::Video);
        let got: Vec<&str> = tracks.iter().map(|t| t.codec.as_str()).collect();
        if got != codecs {
            wrong.push(format!("{name}: codecs {got:?}"));
        }
        match p.duration_ms {
            Some(d) if d.abs_diff(ms) <= slack => {}
            d => wrong.push(format!("{name}: {d:?} ms, ffprobe {ms}")),
        }
        assert_eq!(p.bytes, data.len() as u64);
        match request(&p, &Options::default()) {
            Ok(r) if r.mime == mime && r.on_screen == p.has_video() => {}
            Err(fluree_doc_media::MediaError::NotSendable { .. }) if mime == "-" => {}
            Ok(r) => wrong.push(format!("{name}: declared {}", r.mime)),
            Err(e) => wrong.push(format!("{name}: {e}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Sniff and, where taken, probe `data`: never a panic, and a probe never
/// counts more bytes than it was given.
fn read_any(data: &[u8]) {
    if let Some(c) = sniff(data) {
        if let Ok(p) = fluree_doc_media::probe_as(data, c) {
            assert_eq!(p.bytes, data.len() as u64);
            assert!(p.tracks.len() <= fluree_doc_media::MAX_TRACKS);
            assert_ne!(p.duration_ms, Some(0));
        }
    }
}

#[test]
fn a_fixture_cut_at_every_byte_is_refused_or_read_never_a_panic() {
    for &(name, ..) in EXPECTED {
        let data = fixture(name);
        for cut in 0..=data.len() {
            read_any(&data[..cut]);
        }
    }
}

#[test]
fn a_fixture_whose_every_size_lies_is_refused_or_read_never_a_panic() {
    // Each of the first kilobyte's four-byte words, where the sizes and
    // counts of the headers are, set to the largest and to the smallest a
    // field holds, and one byte at a time to all ones: a size past the
    // file, a size of zero (a box to the end, an element that never ends),
    // a 64-bit size, a count of billions.
    for &(name, ..) in EXPECTED {
        let data = fixture(name);
        for at in 0..data.len().min(1024) {
            for word in [[0xFF; 4], [0; 4], [0, 0, 0, 1]] {
                let mut lie = data.clone();
                let end = (at + 4).min(lie.len());
                lie[at..end].copy_from_slice(&word[..end - at]);
                read_any(&lie);
            }
            let mut one = data.clone();
            one[at] = 0xFF;
            read_any(&one);
        }
    }
}

/// Each fixture seeds the two fuzz targets that read recordings, as
/// `fuzz/make_seeds.py` writes them: `media` behind a zero byte (which
/// picks a recording over a model's answer), `media_split` as it is. A
/// fixture added without its seeds leaves the fuzzer to find its features
/// alone. Skipped where the repository's `fuzz/` is not there (a packaged
/// crate).
#[test]
fn every_fixture_seeds_the_media_fuzz_targets() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let seeds = root.join("../../fuzz/seeds");
    if !seeds.is_dir() {
        return;
    }
    let mut missing = Vec::new();
    for f in std::fs::read_dir(root.join("tests/fixtures")).unwrap() {
        let path = f.unwrap().path();
        if !path.is_file() || path.extension().is_some_and(|e| e == "md") {
            continue;
        }
        let name = path.file_name().unwrap();
        let data = std::fs::read(&path).unwrap();
        let media = [&[0u8][..], &data].concat();
        for (target, want) in [("media", &media), ("media_split", &data)] {
            if std::fs::read(seeds.join(target).join(name)).ok().as_ref() != Some(want) {
                missing.push(format!("{target}/{}", name.to_string_lossy()));
            }
        }
    }
    assert!(missing.is_empty(), "run fuzz/make_seeds.py: {missing:?}");
}
