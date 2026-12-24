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
//!   ([`PICTURE_NOT_READ`]), for a caller that reads the text of its frames
//!   beside it ([`merge_screen_text`](crate::merge_screen_text)) to drop;
//! - provenance `asr`, evidence `speech` (a model's elements are `vlm`,
//!   `model`);
//! - the reading ([`TranscriptionReading`]) names the engine and its model
//!   file, no prompt, and what the engine was given: the sound decoded,
//!   `audio/pcm` at 16 kHz mono, its bytes and duration.

use crate::probe::Probe;
use crate::{Decoder, MediaError, Reading};
use fluree_doc_ffmpeg::{Ffmpeg, Pcm};
use fluree_doc_model::{Element, Notes, ParseWarning, Sent, TimeSpan, TranscriptionReading, Turn};
use fluree_doc_speech::{PcmSource, SpeechEngine, SpeechError, Transcript};
use fluree_doc_transcript::{utterance_turns, Utterance};

/// A video heard by a local engine: its sound read, its picture not.
pub const PICTURE_NOT_READ: &str = "PictureNotRead";
/// Stretches the engine heard as no speech, dropped: Whisper's tags for
/// sound that is not words (`[BLANK_AUDIO]`, `(music)`), and its words over
/// silence.
pub const NON_SPEECH: &str = "NonSpeech";
/// Errors decoding the sound: what would not decode is left out, or heard
/// as it came.
pub const SOUND_DAMAGED: &str = "SoundDamaged";
/// The sound ended in an error before the file's end, or the file before the
/// size it states: a file cut short, heard to there.
pub const CUT_SHORT: &str = "CutShort";
/// The sound ended, with no error, well before the duration the recording
/// states: a file cut short where its container does not show it, or one
/// whose sound ends before its picture.
pub const SOUND_SHORTER: &str = "SoundShorterThanStated";

/// Segments that say the same over and over, or more than can be said in
/// their time, which the engine may have made up: kept, and to be checked
/// ([`Transcript::doubtful`]).
pub const DOUBTFUL_SPEECH: &str = "DoubtfulSpeech";
/// The sound runs past the longest heard: the rest is not.
pub const PAST_LIMIT: &str = "SoundPastLimit";

/// The media type recorded for what a local engine is given: the sound
/// decoded, 16 kHz mono 32-bit float.
pub const PCM_MIME: &str = "audio/pcm;rate=16000;channels=1;format=f32";

/// What decoding the sound noted, for the reading's record and notes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Decoding {
    /// What decoded it: `ffmpeg 8.0.1`.
    pub decoder: Option<String>,
    /// Errors decoding it.
    pub errors: u64,
    /// The file ends before its sound does: it was heard to there.
    pub cut_short: bool,
    /// The sound ends before the recording is stated to, and nothing says why.
    pub shorter: bool,
}

/// A recording's sound as ffmpeg decodes it, a window at a time: what an
/// engine is fed. ffmpeg reads the file, where the recording has a path, so
/// neither it nor its sound is held.
struct Sound {
    pcm: Pcm,
    /// Decoded and not yet asked for.
    rest: Vec<f32>,
    /// ffmpeg ended in an error, after what it gave.
    failed: bool,
    /// The samples given so far.
    given: usize,
}

impl PcmSource for Sound {
    fn read(&mut self, out: &mut Vec<f32>, max: usize) -> Result<usize, SpeechError> {
        while self.rest.is_empty() {
            match self.pcm.read(&mut self.rest) {
                Ok(0) => return Ok(0),
                Ok(_) => {}
                // What it gave before a failure is heard; one stopped by its
                // limits is no reading of the recording.
                Err(fluree_doc_ffmpeg::Error::Failed(_)) if self.given > 0 => {
                    self.failed = true;
                    return Ok(0);
                }
                Err(e) => return Err(SpeechError::Decode(e.to_string())),
            }
        }
        let n = max.min(self.rest.len());
        out.extend(self.rest.drain(..n));
        self.given += n;
        Ok(n)
    }
}

/// The sound track of `data` that [`Hearing`] names, decoded by ffmpeg for
/// at most `max_ms`.
fn decode<T>(
    data: &[u8],
    probe: &Probe,
    hearing: &Hearing<'_>,
    max_ms: u64,
    hear: impl FnOnce(&mut Sound, &Ffmpeg) -> Result<T, SpeechError>,
) -> Result<T, MediaError> {
    let refused = |why: String| MediaError::NotHeard {
        container: probe.container,
        why,
    };
    let Some((n, track)) = probe.audio_track(hearing.audio_track) else {
        return Err(refused(match hearing.audio_track {
            Some(n) if probe.has_audio() => format!("it holds no sound track {}", n + 1),
            _ => "it holds no sound track to hear".into(),
        }));
    };
    let ffmpeg = hearing
        .decoder
        .ffmpeg
        .map_err(|e| refused(format!("its sound is decoded by ffmpeg: {e}")))?;
    let input = crate::split::input(data, hearing.decoder.path, probe.container)
        .map_err(|e| refused(e.to_string()))?;
    let pcm = ffmpeg
        .pcm(&input, crate::split::ffmpeg_track(probe, n, track), max_ms)
        .map_err(|e| refused(e.to_string()))?;
    let mut sound = Sound {
        pcm,
        rest: Vec::new(),
        failed: false,
        given: 0,
    };
    hear(&mut sound, ffmpeg).map_err(|e| refused(e.to_string()))
}

/// How a recording is decoded to be heard, and which of its sound tracks is.
#[derive(Debug, Clone, Copy)]
pub struct Hearing<'a> {
    /// What decodes it: every recording heard is.
    pub decoder: Decoder<'a>,
    /// The sound track, as [`crate::SplitOptions::audio_track`] names it.
    pub audio_track: Option<usize>,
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
            warnings.push(ParseWarning::new(0, kind, count));
        }
    };
    warn(CUT_SHORT, usize::from(decoding.cut_short));
    warn(NON_SPEECH, transcript.non_speech);
    warn(DOUBTFUL_SPEECH, transcript.doubtful);
    warn(PAST_LIMIT, usize::from(transcript.past_limit));
    warn(SOUND_SHORTER, usize::from(decoding.shorter));
    warn(PICTURE_NOT_READ, usize::from(probe.has_video()));
    warn(
        SOUND_DAMAGED,
        usize::try_from(decoding.errors).unwrap_or(usize::MAX),
    );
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
            decoder: decoding.decoder,
        }],
        ..Notes::default()
    };
    Reading { elements, notes }
}

/// Hear the recording `data` with `engine`: probed, refused before any
/// decoding where it holds no sound or states it is longer than
/// `options.max_duration_ms`; its sound decoded by ffmpeg a window at a time
/// and heard ([`fluree_doc_speech::transcribe`]); placed ([`place_heard`]).
pub fn hear(
    data: &[u8],
    hearing: &Hearing<'_>,
    options: &fluree_doc_speech::Options,
    engine: &dyn SpeechEngine,
) -> Result<Reading, MediaError> {
    let probe = crate::probe(data)?;
    // Where its sound starts on the recording's clock: hours in, in a file
    // saved from a live stream, which holds nothing of what came before.
    let from = crate::split::decoded_from_ms(data, &probe, hearing.audio_track);
    let stated = probe.duration_ms.map(|ms| ms.saturating_sub(from));
    if let Some(ms) = stated.filter(|&ms| ms > options.max_duration_ms) {
        return Err(MediaError::NotHeard {
            container: probe.container,
            why: format!(
                "it states {} of sound, past {}, the longest a local transcription hears; raise \
                 the limit, or cut the recording",
                fluree_doc_speech::clock(ms),
                fluree_doc_speech::clock(options.max_duration_ms)
            ),
        });
    }
    // A little past the limit, so that sound that runs past it is seen to.
    let max_ms = options.max_duration_ms.saturating_add(1_000);
    let (transcript, decoding) = decode(data, &probe, hearing, max_ms, |sound, ffmpeg| {
        let mut transcript = fluree_doc_speech::transcribe(sound, engine, options)?;
        for s in &mut transcript.segments {
            (s.start_ms, s.end_ms) = (
                s.start_ms.saturating_add(from),
                s.end_ms.saturating_add(from),
            );
        }
        let (errors, _) = sound.pcm.errors();
        // ffmpeg reads a file cut short to where it ends and does not fail:
        // what it gave then ends well before what is stated. It says so of
        // some containers, and of others (MP3, WAV, AVI) says nothing.
        let stated = probe.duration_ms.unwrap_or(0);
        let ends = from.saturating_add(transcript.duration_ms);
        let short = ends.saturating_add(SHORT_MS) < stated;
        let cut_short = sound.failed
            || (errors > 0 && short)
            || crate::split::riff_cut(data)
            || crate::held_ms(data, &probe).is_some();
        let decoding = Decoding {
            decoder: Some(ffmpeg.label()),
            errors,
            cut_short,
            shorter: short && !cut_short,
        };
        Ok((transcript, decoding))
    })?;
    Ok(place_heard(
        &probe,
        &transcript,
        engine.name(),
        engine.model(),
        decoding,
    ))
}

/// How much less than its stated duration a damaged recording decodes to
/// before it is taken as cut short: a track may end a little before the
/// others.
const SHORT_MS: u64 = 2_000;

/// The language spoken in the recording `data`, told by `engine` from its
/// first thirty seconds of speech ([`fluree_doc_speech::detect_language`]),
/// for choosing its subtitles where its container declares none; `None`
/// where the engine is not sure.
pub fn language(
    data: &[u8],
    hearing: &Hearing<'_>,
    engine: &dyn SpeechEngine,
) -> Result<Option<String>, MediaError> {
    let probe = crate::probe(data)?;
    // It stops reading after ten minutes at most.
    decode(data, &probe, hearing, 11 * 60 * 1000, |sound, _| {
        fluree_doc_speech::detect_language(sound, engine)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{Container, Track, TrackKind};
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
            doubtful: 0,
            past_limit: false,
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
        let t = Transcript {
            doubtful: 4,
            past_limit: true,
            ..transcript(&[(0, 1_000, "Hi.")])
        };
        let d = Decoding {
            decoder: Some("ffmpeg 8.0.1".into()),
            errors: 3,
            cut_short: true,
            shorter: true,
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
                (DOUBTFUL_SPEECH, 4),
                (NON_SPEECH, 2),
                (PICTURE_NOT_READ, 1),
                (SOUND_DAMAGED, 3),
                (PAST_LIMIT, 1),
                (SOUND_SHORTER, 1)
            ]
        );
        assert!(r
            .elements
            .iter()
            .all(|e| !e.on_screen && e.kind != fluree_doc_model::DESCRIPTION));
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

    /// An engine that hears every window as one sentence over its length,
    /// and keeps what it was given.
    #[derive(Default)]
    struct Echo(std::sync::Mutex<Vec<f32>>);

    impl SpeechEngine for Echo {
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
            self.0.lock().unwrap().extend_from_slice(samples);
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
        fn language_of(&self, speech: &[f32]) -> Result<Option<String>, String> {
            Ok((speech.len() > 16_000).then(|| "en".into()))
        }
    }

    /// The ffmpeg that is installed. Without one a test that needs it says
    /// it skips; `FDOC_TEST_FFMPEG=required`, which CI sets, fails instead.
    fn ffmpeg() -> Option<Ffmpeg> {
        match Ffmpeg::find(None, Default::default()) {
            Ok(f) => Some(f),
            Err(e) if std::env::var_os("FDOC_TEST_FFMPEG").is_some() => panic!("{e}"),
            Err(e) => {
                eprintln!("SKIPPED, nothing is tested: {e}");
                None
            }
        }
    }

    fn by(ffmpeg: &Ffmpeg, audio_track: Option<usize>) -> Hearing<'_> {
        Hearing {
            decoder: Decoder {
                ffmpeg: Ok(ffmpeg),
                path: None,
            },
            audio_track,
        }
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn a_recording_is_decoded_heard_and_placed() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let o = fluree_doc_speech::Options::default();
        let r = hear(
            &fixture("tone.mp3"),
            &by(&ffmpeg, None),
            &o,
            &Echo::default(),
        )
        .unwrap();
        assert_eq!(r.elements.len(), 1);
        assert_eq!(r.elements[0].text, "A tone.");
        let t = &r.notes.transcriptions[0];
        assert_eq!(
            (t.engine.as_deref(), t.model.as_deref()),
            (Some("echo"), Some("echo.bin"))
        );
        assert_eq!(t.decoder, Some(ffmpeg.label()));
        assert!((1_900..=2_200).contains(&t.time.end_ms), "{:?}", t.time);
        assert!(r.notes.warnings.is_empty(), "{:?}", r.notes.warnings);
        // A video: its sound heard, its picture said not read.
        let r = hear(
            &fixture("bars.mp4"),
            &by(&ffmpeg, None),
            &o,
            &Echo::default(),
        )
        .unwrap();
        assert!(r.notes.warnings.iter().any(|w| w.kind == PICTURE_NOT_READ));
    }

    /// A 440 Hz tone, of two seconds (one in `ac3.mkv`), in each container probed and the codecs
    /// recordings are in, those no permissive crate decodes among them.
    #[test]
    fn every_container_and_codec_is_heard() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let mut wrong = Vec::new();
        for (name, what) in [
            ("tone.wav", "PCM"),
            ("tone.aiff", "PCM in AIFF"),
            ("tone.flac", "FLAC"),
            ("tone.mp3", "MP3"),
            ("tone.aac", "AAC in ADTS"),
            ("tone.m4a", "AAC in MP4"),
            ("tone-he.m4a", "HE-AAC"),
            ("tone.ogg", "Vorbis"),
            ("tone.opus", "Opus in Ogg"),
            ("tone.webm", "Opus in WebM"),
            ("bars.mp4", "AAC, beside H.264"),
            ("bars.mov", "AAC in QuickTime"),
            ("bars.3gp", "AAC in 3GP"),
            ("bars.mkv", "MP3 in Matroska"),
            ("bars.webm", "Opus, beside VP9"),
            ("ac3.mkv", "AC-3"),
            ("bars.avi", "AVI"),
            ("bars.ts", "a transport stream"),
            ("bars.mpg", "a program stream"),
            ("bars.flv", "FLV"),
            ("bars.wmv", "WMA in ASF"),
        ] {
            let echo = Echo::default();
            let o = fluree_doc_speech::Options::default();
            let r = match hear(&fixture(name), &by(&ffmpeg, None), &o, &echo) {
                Ok(r) => r,
                Err(e) => {
                    wrong.push(format!("{name} ({what}): {e}"));
                    continue;
                }
            };
            let pcm = echo.0.into_inner().unwrap();
            let ms = pcm.len() / 16;
            let middle = &pcm[pcm.len() / 4..pcm.len() * 3 / 4];
            // Its frequency, by how often it rises through nought.
            let rises = middle
                .windows(2)
                .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
                .count();
            let hz = rises as f32 * 16_000.0 / middle.len() as f32;
            let long = if name == "ac3.mkv" { 1_000 } else { 2_000 };
            if !(long - 150..=long + 400).contains(&ms) || (hz - 440.0).abs() > 10.0 {
                wrong.push(format!("{name} ({what}): {hz} Hz for {ms} ms"));
            }
            let noted: Vec<_> = r
                .notes
                .warnings
                .iter()
                .filter(|w| w.kind != PICTURE_NOT_READ)
                .collect();
            if !noted.is_empty() {
                wrong.push(format!("{name} ({what}): {noted:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn the_sound_track_chosen_is_the_one_heard_and_its_language_told() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        for name in ["tracks.mp4", "tracks.mkv", "tracks.ts", "tracks.mpg"] {
            for (nth, tone) in [(0, false), (1, true)] {
                let echo = Echo::default();
                let hearing = by(&ffmpeg, Some(nth));
                let data = fixture(name);
                hear(&data, &hearing, &Default::default(), &echo).unwrap();
                let loud = echo.0.into_inner().unwrap().iter().any(|s| s.abs() > 0.05);
                assert_eq!(loud, tone, "{name} {nth}");
                // Three seconds of a tone are told a language by this
                // engine; silence is not asked about.
                let l = language(&data, &hearing, &Echo::default()).unwrap();
                assert_eq!(l.is_some(), tone, "{name} {nth}");
            }
        }
    }

    #[test]
    fn sound_alone_that_starts_late_is_timed_as_its_file_says() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        // Seconds of nothing stated before its sound, with no picture.
        let o = fluree_doc_speech::Options::default();
        for (name, at) in [("late.m4a", 5_872), ("late.opus", 7_000), ("tone.opus", 0)] {
            let r = hear(&fixture(name), &by(&ffmpeg, None), &o, &Echo::default()).unwrap();
            let span = r.elements[0].turn.as_ref().unwrap().span;
            assert!(span.start_ms.abs_diff(at) <= 50, "{name}: {span:?}");
            assert!(span.end_ms.abs_diff(at + 2_000) <= 200, "{name}: {span:?}");
            assert!(r.notes.warnings.is_empty(), "{:?}", r.notes.warnings);
        }
    }

    #[test]
    fn the_limit_is_on_the_sound_held_not_on_the_clock_it_is_timed_by() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        // Two seconds of sound, the first of them seven seconds in.
        let hear = |ms| {
            let o = fluree_doc_speech::Options::default().with_max_duration_ms(ms);
            hear(
                &fixture("late.opus"),
                &by(&ffmpeg, None),
                &o,
                &Echo::default(),
            )
        };
        assert_eq!(hear(3_000).unwrap().elements.len(), 1);
        let e = hear(1_000).unwrap_err().to_string();
        assert!(e.contains("it states 0:02 of sound, past 0:01"), "{e}");
    }

    #[test]
    fn a_recording_cut_short_is_heard_to_where_it_ends_and_says_so() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        // Its duration is stated first, then its packets, cut.
        let whole = fixture("tracks.mkv");
        let cut = &whole[..whole.len() / 4];
        let r = hear(
            cut,
            &by(&ffmpeg, None),
            &Default::default(),
            &Echo::default(),
        )
        .unwrap();
        let kinds: Vec<_> = r.notes.warnings.iter().map(|w| w.kind.as_str()).collect();
        assert!(kinds.contains(&CUT_SHORT), "{kinds:?}");
        assert!(kinds.contains(&SOUND_DAMAGED), "{kinds:?}");
    }

    /// An ffmpeg that ends in an error: after some sound, what it gave is
    /// heard and said to be cut short; after none, the recording is refused.
    #[cfg(unix)]
    #[test]
    fn an_ffmpeg_that_fails_midway_gives_no_whole_transcript() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("fdoc-hear-fails-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |sound: &str| {
            let path = dir.join(format!("ffmpeg-{}", sound.len()));
            let script = format!(
                "#!/bin/sh\n[ \"$1\" = -version ] && echo 'ffmpeg version 8.0.1' && exit 0\n\
                 {sound}\necho 'it broke' >&2\nexit 1\n"
            );
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            let ffmpeg = Ffmpeg::find(Some(&path), Default::default()).unwrap();
            let o = Default::default();
            hear(
                &fixture("tone.mp3"),
                &by(&ffmpeg, None),
                &o,
                &Echo::default(),
            )
        };
        // A second of samples, and a byte of the next.
        let r = run("head -c 64001 /dev/zero").unwrap();
        assert_eq!(r.notes.transcriptions[0].time.end_ms, 1_000);
        assert!(r.notes.warnings.iter().any(|w| w.kind == CUT_SHORT));
        let e = run("").unwrap_err().to_string();
        assert!(e.contains("it broke"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_recording_cut_short_where_ffmpeg_says_nothing_is_not_taken_for_whole() {
        let Some(ffmpeg) = ffmpeg() else {
            return;
        };
        let noted = |data: &[u8]| -> Vec<String> {
            let o = Default::default();
            let r = hear(data, &by(&ffmpeg, None), &o, &Echo::default()).unwrap();
            let kinds = r.notes.warnings.into_iter().map(|w| w.kind);
            kinds.filter(|k| k != PICTURE_NOT_READ).collect()
        };
        // An MP3 that states 1,000 frames, 26 seconds, and holds two.
        let mut mp3 = fixture("tone.mp3");
        let at = mp3
            .windows(4)
            .position(|w| w == b"Info" || w == b"Xing")
            .unwrap();
        mp3[at + 8..at + 12].copy_from_slice(&1_000u32.to_be_bytes());
        assert_eq!(noted(&mp3), [CUT_SHORT]);
        // A whole file whose sound ends before its picture.
        let dir = std::env::temp_dir().join(format!("fdoc-shorter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shorter.mkv");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .args(["color=s=64x64:r=2:d=6", "-f", "lavfi", "-i", "sine=d=2"])
            .args(["-c:v", "mpeg4", "-c:a", "flac"])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        assert_eq!(noted(&std::fs::read(&path).unwrap()), [SOUND_SHORTER]);
        let _ = std::fs::remove_dir_all(dir);
        // A third of a WAV; an AVI that states more than it holds.
        let (wav, mut avi) = (fixture("tone.wav"), fixture("pcm.avi"));
        assert_eq!(noted(&wav), [""; 0]);
        assert_eq!(noted(&avi), [""; 0]);
        let third = noted(&wav[..wav.len() / 3]);
        assert!(third.iter().any(|k| k == CUT_SHORT), "{third:?}");
        avi[4..8].copy_from_slice(&1_000_000u32.to_le_bytes());
        let short = noted(&avi);
        assert!(short.iter().any(|k| k == CUT_SHORT), "{short:?}");
        // One whose writer never stated its size says nothing of it.
        for size in [0u32, 0x7FFF_FFFF, u32::MAX] {
            let mut wav = fixture("tone.wav");
            wav[4..8].copy_from_slice(&size.to_le_bytes());
            assert_eq!(noted(&wav), [""; 0], "{size:#x}");
        }
    }

    #[test]
    fn what_cannot_be_heard_says_why() {
        let missing = fluree_doc_ffmpeg::Error::NotFound("no PATH".into());
        let without = Hearing {
            decoder: Decoder {
                ffmpeg: Err(&missing),
                path: None,
            },
            audio_track: None,
        };
        let o = fluree_doc_speech::Options::default();
        let refused = |name: &str, hearing: &Hearing<'_>, o: &fluree_doc_speech::Options| {
            hear(&fixture(name), hearing, o, &Echo::default())
                .unwrap_err()
                .to_string()
        };
        let e = refused("tone.mp3", &without, &o);
        assert!(
            e.contains("decoded by ffmpeg") && e.contains("apt install"),
            "{e}"
        );
        let e = refused("fragmented.mp4", &without, &o);
        assert!(e.contains("no sound track"), "{e}");
        let third = Hearing {
            audio_track: Some(2),
            ..without
        };
        let e = refused("tracks.mp4", &third, &o);
        assert!(e.contains("no sound track 3"), "{e}");
        // Stated longer than the limit: refused before anything is decoded.
        let short = fluree_doc_speech::Options::default().with_max_duration_ms(1_000);
        let e = refused("tone.mp3", &without, &short);
        assert!(e.contains("past 0:01"), "{e}");
    }
}
