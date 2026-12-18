//! A recording heard on this machine, by a local speech engine
//! (`fluree-doc-speech`), instead of a caller's model: the same document,
//! less what only a model gives.
//!
//! The engine hears the recording's sound and nothing else. Its speech
//! becomes turns as a model's does, through the transcript reader's turn
//! builder (`fluree_doc_transcript::utterance_turns`), one `doco:Paragraph`
//! each with its span, in the same DoCO, Markdown and text. What differs:
//!
//! - no speaker: Whisper does not tell voices apart, so a turn names
//!   nobody (no `doc:speaker`, no `Speaker 1:` before its words), and a
//!   turn ends at a pause or a sentence past the turn builder's lengths,
//!   not where a voice changes;
//! - no text on the screen and no shot: a video's pictures are not read.
//!   Its sound is heard, and its notes say its picture was not
//!   ([`PICTURE_NOT_READ`]);
//! - provenance `asr`, evidence `speech` (a model's elements are `vlm`,
//!   `model`);
//! - the reading ([`TranscriptionReading`]) names the engine and its model
//!   file, no prompt, and what the engine was given: the sound decoded,
//!   `audio/pcm` at 16 kHz mono, its bytes and duration.

use crate::probe::{Container, Probe};
use crate::{MediaError, Reading};
use fluree_doc_model::{Element, Notes, ParseWarning, Sent, TimeSpan, TranscriptionReading, Turn};
use fluree_doc_speech::Transcript;
use fluree_doc_transcript::{utterance_turns, Utterance};

/// A video heard by a local engine: its sound read, its picture not.
pub const PICTURE_NOT_READ: &str = "PictureNotRead";
/// Stretches the engine heard as no speech, dropped: Whisper's tags for
/// sound that is not words (`[BLANK_AUDIO]`, `(music)`), and its words over
/// silence.
pub const NON_SPEECH: &str = "NonSpeech";
/// Packets of the sound that did not decode, skipped.
pub const UNDECODED_PACKETS: &str = "UndecodedPackets";
/// The sound ended in an error before the file's end: a file cut short,
/// heard to there.
pub const CUT_SHORT: &str = "CutShort";

/// The media type recorded for what a local engine is given: the sound
/// decoded, 16 kHz mono 32-bit float.
pub const PCM_MIME: &str = "audio/pcm;rate=16000;channels=1;format=f32";

/// Whether a local engine can hear a recording in `container`: one its
/// decoder demuxes (`fluree_doc_speech::decode`). AVI, MPEG transport and
/// program streams, FLV and ASF are not, though their sound may be a codec
/// it decodes.
pub fn decodable(container: Container) -> bool {
    use Container::*;
    matches!(
        container,
        Wav | Aiff | MpegAudio | Adts | Flac | Ogg | Mp4 | QuickTime | ThreeGpp | Matroska | WebM
    )
}

/// The extension a container's files go by, the decoder's hint.
#[cfg(feature = "decode")]
fn extension(container: Container) -> &'static str {
    use Container::*;
    match container {
        Wav => "wav",
        Aiff => "aiff",
        MpegAudio => "mp3",
        Adts => "aac",
        Flac => "flac",
        Ogg => "ogg",
        Mp4 => "mp4",
        QuickTime => "mov",
        ThreeGpp => "3gp",
        Matroska => "mkv",
        WebM => "webm",
        Avi => "avi",
        MpegTs => "ts",
        MpegPs => "mpg",
        Flv => "flv",
        Asf => "wmv",
    }
}

/// Why a recording of `container` is not heard here, if it is not:
/// before anything is decoded.
pub fn not_heard(probe: &Probe) -> Option<MediaError> {
    let why = if !probe.has_audio() {
        "it holds no sound track to hear".to_string()
    } else if !decodable(probe.container) {
        format!(
            "the local decoder reads no {} container; remux its sound (e.g. `ffmpeg -i IN -vn -c:a \
             copy OUT.mka`), or have it read by the model",
            probe.container
        )
    } else {
        return None;
    };
    Some(MediaError::NotHeard {
        container: probe.container,
        why,
    })
}

/// What decoding the sound noted, for the reading's notes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Decoding {
    /// Packets that did not decode, skipped.
    pub undecoded_packets: usize,
    /// The sound ended in an error: the file was heard to there.
    pub cut_short: bool,
}

/// Place what `engine` (with `model`) heard in the recording `probe`
/// describes: its segments as turns, nobody's, on one timeline; the
/// reading and what was noted in the notes.
pub fn place_heard(
    probe: &Probe,
    transcript: &Transcript,
    engine: &str,
    model: Option<&str>,
    decoding: Decoding,
) -> Reading {
    let utterances: Vec<Utterance> = transcript
        .segments
        .iter()
        .map(|s| Utterance {
            speaker: None,
            start_ms: s.start_ms,
            end_ms: s.end_ms,
            text: s.text.clone(),
        })
        .collect();
    let elements: Vec<Element> = utterance_turns(&utterances)
        .into_iter()
        .enumerate()
        .map(|(i, (turn, text))| {
            let turn: Turn = turn;
            Element {
                id: format!("elem-{:05}", i + 1),
                turn: Some(turn),
                ..Element::new("doco:Paragraph", text, "asr", "speech")
            }
        })
        .collect();
    let mut warnings = Vec::new();
    let mut warn = |kind: &str, count: usize| {
        if count > 0 {
            warnings.push(ParseWarning {
                page: 0,
                kind: kind.into(),
                count,
            });
        }
    };
    warn(CUT_SHORT, usize::from(decoding.cut_short));
    warn(NON_SPEECH, transcript.non_speech);
    warn(PICTURE_NOT_READ, usize::from(probe.has_video()));
    warn(UNDECODED_PACKETS, decoding.undecoded_packets);
    warnings.sort_by(|a, b| a.kind.cmp(&b.kind));
    let notes = Notes {
        warnings,
        transcriptions: vec![TranscriptionReading {
            time: TimeSpan::new(0, transcript.duration_ms),
            engine: Some(engine.to_string()),
            model: model.map(String::from),
            prompt: String::new(),
            language: transcript.language.clone(),
            sent: Sent {
                mime: PCM_MIME.into(),
                bytes: transcript.duration_ms.saturating_mul(16 * 4),
                width: None,
                height: None,
                duration_ms: Some(transcript.duration_ms),
            },
            decoder: None,
        }],
        ..Notes::default()
    };
    Reading { elements, notes }
}

/// Hear the recording `data` with `engine`: probed, refused before any
/// decoding where it cannot be heard here ([`not_heard`]) or its container
/// states it is longer than `options.max_duration_ms`; its sound decoded a
/// window at a time and heard ([`fluree_doc_speech::transcribe`]); placed
/// ([`place_heard`]).
#[cfg(feature = "decode")]
pub fn hear(
    data: &[u8],
    options: &fluree_doc_speech::Options,
    engine: &dyn fluree_doc_speech::SpeechEngine,
) -> Result<Reading, MediaError> {
    use fluree_doc_speech::decode;
    let probe = crate::probe(data)?;
    if let Some(e) = not_heard(&probe) {
        return Err(e);
    }
    let refused = |why: String| MediaError::NotHeard {
        container: probe.container,
        why,
    };
    if let Some(ms) = probe.duration_ms.filter(|&ms| ms > options.max_duration_ms) {
        return Err(refused(format!(
            "it states {} of sound, past {}, the longest a local transcription hears; raise \
             the limit, or cut the recording",
            fluree_doc_speech::clock(ms),
            fluree_doc_speech::clock(options.max_duration_ms)
        )));
    }
    let limits = decode::Limits::for_duration_ms(options.max_duration_ms);
    let mut sound = decode::open(data, Some(extension(probe.container)), limits)
        .map_err(|e| refused(e.to_string()))?;
    let transcript = fluree_doc_speech::transcribe(&mut sound, engine, options)
        .map_err(|e| refused(e.to_string()))?;
    let decoding = Decoding {
        undecoded_packets: sound.bad_packets,
        cut_short: sound.truncated,
    };
    Ok(place_heard(
        &probe,
        &transcript,
        engine.name(),
        engine.model(),
        decoding,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{Track, TrackKind};
    use fluree_doc_speech::Segment;

    fn probe(container: Container, video: bool, ms: u64) -> Probe {
        let mut tracks = vec![Track::new(TrackKind::Audio, "AAC".into())];
        if video {
            tracks.push(Track::new(TrackKind::Video, "H.264".into()));
        }
        Probe {
            container,
            tracks,
            duration_ms: Some(ms),
            bytes: 1000,
        }
    }

    fn transcript(segments: &[(u64, u64, &str)]) -> Transcript {
        Transcript {
            segments: segments
                .iter()
                .map(|&(start_ms, end_ms, t)| Segment {
                    start_ms,
                    end_ms,
                    text: t.into(),
                })
                .collect(),
            language: Some("en".into()),
            duration_ms: 20_000,
            samples_heard: 320_000,
            windows: 1,
            non_speech: 2,
        }
    }

    #[test]
    fn segments_become_turns_that_name_nobody() {
        let t = transcript(&[
            (0, 2_000, "Good morning."),
            (2_100, 4_000, "Shall we start?"),
            (9_000, 12_000, "Yes."),
        ]);
        let r = place_heard(
            &probe(Container::Mp4, false, 20_000),
            &t,
            "whisper",
            Some("ggml-base.bin"),
            Decoding::default(),
        );
        // The first two join (no pause between them), the third is a turn
        // of its own after five seconds.
        let texts: Vec<&str> = r.elements.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["Good morning. Shall we start?", "Yes."]);
        for e in &r.elements {
            let turn = e.turn.as_ref().unwrap();
            assert_eq!(turn.speaker, None);
            assert_eq!((e.provenance, e.evidence), ("asr", "speech"));
            assert!(!e.on_screen);
        }
        assert_eq!(r.elements[0].id, "elem-00001");
        let span = r.elements[1].turn.as_ref().unwrap().span;
        assert_eq!((span.start_ms, span.end_ms), (9_000, 12_000));
    }

    #[test]
    fn the_reading_names_the_engine_its_model_and_what_it_heard() {
        let t = transcript(&[(0, 1_000, "Hi.")]);
        let r = place_heard(
            &probe(Container::Mp4, false, 20_000),
            &t,
            "whisper",
            Some("ggml-base.bin"),
            Decoding::default(),
        );
        let reading = &r.notes.transcriptions[0];
        assert_eq!(reading.engine.as_deref(), Some("whisper"));
        assert_eq!(reading.model.as_deref(), Some("ggml-base.bin"));
        assert_eq!(reading.language.as_deref(), Some("en"));
        assert_eq!(reading.prompt, "");
        assert_eq!(reading.sent.mime, PCM_MIME);
        assert_eq!(reading.sent.duration_ms, Some(20_000));
        assert_eq!(reading.sent.bytes, 20_000 * 64);
        assert_eq!((reading.time.start_ms, reading.time.end_ms), (0, 20_000));
        // Serialized, no prompt is written, and the engine and language are.
        let json = serde_json::to_value(reading).unwrap();
        assert!(json.get("prompt").is_none(), "{json}");
        assert_eq!(json["engine"], "whisper");
        assert_eq!(json["language"], "en");
    }

    #[test]
    fn a_video_s_picture_not_read_and_what_was_dropped_are_noted() {
        let t = transcript(&[(0, 1_000, "Hi.")]);
        let d = Decoding {
            undecoded_packets: 3,
            cut_short: true,
        };
        let r = place_heard(&probe(Container::Mp4, true, 20_000), &t, "whisper", None, d);
        let kinds: Vec<(&str, usize)> = r
            .notes
            .warnings
            .iter()
            .map(|w| (w.kind.as_str(), w.count))
            .collect();
        assert_eq!(
            kinds,
            [
                (CUT_SHORT, 1),
                (NON_SPEECH, 2),
                (PICTURE_NOT_READ, 1),
                (UNDECODED_PACKETS, 3)
            ]
        );
        assert!(r
            .elements
            .iter()
            .all(|e| !e.on_screen && e.kind != fluree_doc_model::DESCRIPTION));
    }

    #[test]
    fn a_recording_with_no_sound_or_in_a_container_not_decoded_is_refused_first() {
        let silent = Probe {
            tracks: vec![Track::new(TrackKind::Video, "H.264".into())],
            ..probe(Container::Mp4, true, 1_000)
        };
        let e = not_heard(&silent).unwrap().to_string();
        assert!(e.contains("no sound track"), "{e}");
        for c in [
            Container::Avi,
            Container::MpegTs,
            Container::MpegPs,
            Container::Flv,
            Container::Asf,
        ] {
            let e = not_heard(&probe(c, true, 1_000)).unwrap().to_string();
            assert!(e.contains("reads no") && e.contains("ffmpeg"), "{c}: {e}");
        }
        assert!(not_heard(&probe(Container::WebM, true, 1_000)).is_none());
    }

    #[test]
    fn nothing_heard_is_an_empty_document_with_its_reading() {
        let t = Transcript {
            segments: Vec::new(),
            ..transcript(&[])
        };
        let r = place_heard(
            &probe(Container::Wav, false, 20_000),
            &t,
            "whisper",
            None,
            Decoding::default(),
        );
        assert!(r.elements.is_empty());
        assert_eq!(r.notes.transcriptions.len(), 1);
    }

    /// An engine that hears every window as one sentence over its length.
    #[cfg(feature = "decode")]
    struct Echo;

    #[cfg(feature = "decode")]
    impl fluree_doc_speech::SpeechEngine for Echo {
        fn name(&self) -> &str {
            "echo"
        }
        fn model(&self) -> Option<&str> {
            Some("echo.bin")
        }
        fn hear(
            &self,
            samples: &[f32],
            _: Option<&str>,
        ) -> Result<fluree_doc_speech::Heard, String> {
            Ok(fluree_doc_speech::Heard {
                segments: vec![Segment {
                    start_ms: 0,
                    end_ms: samples.len() as u64 / 16,
                    text: "A tone.".into(),
                }],
                language: Some("en".into()),
                non_speech: 0,
            })
        }
    }

    #[cfg(feature = "decode")]
    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap()
    }

    #[cfg(feature = "decode")]
    #[test]
    fn a_recording_is_decoded_heard_and_placed() {
        let o = fluree_doc_speech::Options::default();
        let r = super::hear(&fixture("tone.mp3"), &o, &Echo).unwrap();
        assert_eq!(r.elements.len(), 1);
        assert_eq!(r.elements[0].text, "A tone.");
        let t = &r.notes.transcriptions[0];
        assert_eq!(
            (t.engine.as_deref(), t.model.as_deref()),
            (Some("echo"), Some("echo.bin"))
        );
        assert!((1_900..=2_200).contains(&t.time.end_ms), "{:?}", t.time);
        assert!(r.notes.warnings.is_empty(), "{:?}", r.notes.warnings);
        // A video: its sound heard, its picture said not read.
        let r = super::hear(&fixture("bars.mp4"), &o, &Echo).unwrap();
        assert!(r.notes.warnings.iter().any(|w| w.kind == PICTURE_NOT_READ));
    }

    #[cfg(feature = "decode")]
    #[test]
    fn what_cannot_be_heard_is_refused_before_the_engine() {
        let o = fluree_doc_speech::Options::default();
        for (name, says) in [
            ("bars.avi", "reads no AVI"),
            ("bars.mpg", "reads no"),
            ("tone.opus", "no Opus decoder"),
            ("fragmented.mp4", "no sound track"),
        ] {
            let e = super::hear(&fixture(name), &o, &Echo)
                .unwrap_err()
                .to_string();
            assert!(e.contains(says), "{name}: {e}");
        }
        // Stated longer than the limit: refused before decoding.
        let short = fluree_doc_speech::Options::default().with_max_duration_ms(1_000);
        let e = super::hear(&fixture("tone.mp3"), &short, &Echo)
            .unwrap_err()
            .to_string();
        assert!(e.contains("past 0:01"), "{e}");
    }
}
