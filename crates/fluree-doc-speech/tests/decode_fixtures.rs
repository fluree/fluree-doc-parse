//! Every committed recording decoded, or refused naming why: the media
//! crate's synthetic fixtures (`fluree-doc-media/tests/fixtures`), each two
//! seconds of a 440 Hz tone, and this crate's spoken ones.
#![cfg(feature = "decode")]

use fluree_doc_speech::decode::{open, DecodeError, Limits};
use fluree_doc_speech::{PcmSource, SpeechError, SAMPLE_RATE};
use std::path::PathBuf;

fn media_fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../fluree-doc-media/tests/fixtures")
        .join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The whole sound of `data`, at 16 kHz.
fn decode(data: &[u8], ext: &str) -> Result<Vec<f32>, SpeechError> {
    let mut d = open(data, Some(ext), Limits::default())?;
    let mut out = Vec::new();
    while d.read(&mut out, 1 << 16)? > 0 {}
    Ok(out)
}

/// The tone's frequency, from its upward zero crossings.
fn frequency(s: &[f32]) -> f32 {
    let crossings = s.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    crossings as f32 * SAMPLE_RATE as f32 / s.len() as f32
}

#[test]
fn every_container_and_codec_symphonia_reads_gives_the_tone_for_its_two_seconds() {
    // (file, the codec in it). A 4 kHz tone (WAV, AIFF, FLAC) still holds
    // a 440 Hz one, converted to 16 kHz.
    let decoded = [
        ("tone.wav", "PCM unsigned 8-bit"),
        ("tone.aiff", "PCM"),
        ("tone.flac", "FLAC"),
        ("tone.mp3", "MP3"),
        ("tone.aac", "AAC in ADTS"),
        ("tone.m4a", "AAC in MP4"),
        ("tone.ogg", "Vorbis"),
        ("bars.mp4", "AAC, beside H.264"),
        ("bars.mov", "AAC, beside H.264"),
        ("bars.3gp", "AAC, beside MPEG-4 part 2"),
        ("bars.mkv", "MP3 in Matroska, beside MPEG-4 part 2"),
    ];
    let mut wrong = Vec::new();
    for (name, what) in decoded {
        let ext = name.rsplit('.').next().unwrap();
        match decode(&media_fixture(name), ext) {
            Ok(pcm) => {
                // Two seconds, give or take an encoder's priming and padding.
                let ms = pcm.len() as u64 * 1000 / SAMPLE_RATE as u64;
                if !(1_900..=2_200).contains(&ms) {
                    wrong.push(format!("{name} ({what}): {ms} ms"));
                }
                let mid = &pcm[pcm.len() / 4..pcm.len() * 3 / 4];
                let hz = frequency(mid);
                if (hz - 440.0).abs() > 10.0 {
                    wrong.push(format!("{name} ({what}): {hz} Hz"));
                }
            }
            Err(e) => wrong.push(format!("{name} ({what}): {e}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn opus_is_refused_by_name_and_what_is_not_read_says_so() {
    for name in ["tone.opus", "tone.webm", "live.webm", "bars.webm"] {
        let ext = name.rsplit('.').next().unwrap();
        let e = decode(&media_fixture(name), ext).unwrap_err().to_string();
        assert!(
            e.contains("Opus") && e.contains("no Opus decoder"),
            "{name}: {e}"
        );
    }
    // Containers symphonia reads none of: AVI, MPEG transport streams,
    // FLV, ASF; refused as such, or, where its probe takes bytes inside
    // one for an MPEG audio frame, as a container it could not open. (A
    // program stream's MPEG audio frames are found by its MP3
    // reader's frame sync, between the stream's own headers: not read as a
    // container, so `fluree-doc-media` refuses it by its container before
    // decoding.)
    for name in ["bars.avi", "bars.ts", "bars.flv", "bars.wmv"] {
        let ext = name.rsplit('.').next().unwrap();
        let e = decode(&media_fixture(name), ext).unwrap_err().to_string();
        assert!(
            e.contains("no container the decoder reads")
                || e.contains("could not open its container"),
            "{name}: {e}"
        );
    }
    // A video with no sound track.
    let e = decode(&media_fixture("fragmented.mp4"), "mp4").unwrap_err();
    assert_eq!(e, SpeechError::NoSound);
}

#[test]
fn a_fixture_cut_at_every_kilobyte_is_decoded_or_refused_never_a_panic() {
    for name in [
        "tone.mp3",
        "tone.m4a",
        "tone.ogg",
        "tone.flac",
        "bars.mp4",
        "bars.mkv",
    ] {
        let data = media_fixture(name);
        let ext = name.rsplit('.').next().unwrap();
        for cut in (0..data.len()).step_by(97) {
            let _ = decode(&data[..cut], ext);
        }
    }
}

#[test]
fn a_fixture_whose_header_words_lie_is_decoded_or_refused_never_a_panic() {
    for name in [
        "tone.wav",
        "tone.aiff",
        "tone.mp3",
        "tone.m4a",
        "tone.flac",
        "bars.mkv",
    ] {
        let data = media_fixture(name);
        let ext = name.rsplit('.').next().unwrap();
        for at in (0..data.len().min(512)).step_by(3) {
            for word in [[0xFF; 4], [0; 4], [0x7F, 0xFF, 0xFF, 0xFF]] {
                let mut lie = data.clone();
                let end = (at + 4).min(lie.len());
                lie[at..end].copy_from_slice(&word[..end - at]);
                let mut d = match open(&lie, Some(ext), Limits::for_duration_ms(60_000)) {
                    Ok(d) => d,
                    Err(_) => continue,
                };
                let mut out = Vec::new();
                // Read to the end, or to a minute past what the file holds.
                while let Ok(n) = d.read(&mut out, 1 << 16) {
                    if n == 0 || out.len() > 60 * SAMPLE_RATE as usize {
                        break;
                    }
                    out.clear();
                }
            }
        }
    }
}

#[test]
fn a_refusal_names_what_to_do() {
    let e = DecodeError::NotRead.to_string();
    assert!(e.contains("MP4") && e.contains("Matroska"), "{e}");
}
