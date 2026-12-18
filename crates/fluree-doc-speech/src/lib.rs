//! Hearing speech on this machine.
//!
//! A recording's speech can be heard by a caller's multimodal model
//! (`fluree-doc-media`'s request and answer) or here, by a speech-to-text
//! engine that runs in the process and sends nothing anywhere. This crate
//! holds what such an engine needs, as `fluree-doc-vision` does for OCR:
//!
//! - the interface of an engine ([`SpeechEngine`]): it hears one stretch of
//!   sound, 16 kHz mono 32-bit float samples ([`SAMPLE_RATE`]), into timed
//!   segments of text ([`Heard`]);
//! - the walk that feeds an engine a recording of any length in windows
//!   ([`transcribe`]), so its memory is bounded by the window, not the
//!   recording, and the time it takes by [`Options::max_duration_ms`];
//! - the language of a recording's speech, from its first thirty seconds
//!   ([`detect_language`]);
//! - with the `whisper` feature, a built-in engine ([`whisper::WhisperEngine`]):
//!   whisper.cpp through `whisper-rs`, its model a ggml file loaded at run
//!   time from a path, never built in.
//!
//! Decoding a recording to those samples, and placing what was heard as a
//! document's elements, are `fluree-doc-media`'s job.

#[cfg(feature = "whisper")]
pub mod whisper;

use std::fmt;

/// The samples an engine hears: 16,000 a second, one channel, 32-bit
/// float in -1.0..=1.0. Whisper's own rate; 1 hour is 230 MB of them.
pub const SAMPLE_RATE: u32 = 16_000;

/// Samples a millisecond at [`SAMPLE_RATE`].
const PER_MS: u64 = SAMPLE_RATE as u64 / 1000;

/// The default of [`Options::window_ms`]: ten minutes, 38 MB of samples.
///
/// An engine is given at most this much sound at once. Whisper's own
/// memory for one call grows with what it is given (its log-mel
/// spectrogram, 32 KB a second, on top of the samples), so a window bounds
/// it whatever the recording's length; whisper.cpp reads in 30-second
/// stretches inside a window anyway, so a longer one gains nothing but a
/// cut every ten minutes fewer.
pub const DEFAULT_WINDOW_MS: u64 = 10 * 60 * 1000;

/// The least [`Options::window_ms`]: a minute, two of Whisper's
/// 30-second stretches, so a window always ends past at least one
/// segment it can keep.
pub const MIN_WINDOW_MS: u64 = 60 * 1000;

/// The default of [`Options::max_duration_ms`]: four hours.
///
/// What bounds the time a transcription takes, which grows with the sound
/// heard (memory does not: see [`DEFAULT_WINDOW_MS`]). Measured on a
/// twelve-core machine shared with other work, Whisper base heard speech
/// 13 to 29 times faster than it was spoken and small 3 to 10 times
/// (`docs/design/speech-engines.md`): four hours is some 8 to 18 minutes
/// of base, 24 to 80 of small.
pub const DEFAULT_MAX_DURATION_MS: u64 = 4 * 60 * 60 * 1000;

/// The shortest sound handed to an engine: whisper.cpp hears nothing in
/// less than a second, so a shorter stretch is padded with silence to this.
pub const MIN_ENGINE_MS: u64 = 1_100;

/// One stretch of speech an engine heard: its times in milliseconds from
/// the start of the sound it was given, and its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// What an engine heard in one stretch of sound.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Heard {
    /// In the order heard.
    pub segments: Vec<Segment>,
    /// The language heard in, as the engine names it (`en`, `fr`): the one
    /// given, or the one it detected.
    pub language: Option<String>,
    /// Segments the engine itself set aside as no speech (Whisper's words
    /// over silence, which it rates as likely no speech): counted with
    /// [`Transcript::non_speech`].
    pub non_speech: usize,
}

/// A speech-to-text engine: hears one stretch of sound into timed text.
///
/// `Send + Sync`, as [`fluree_doc_vision::OcrEngine`] is: a caller reading
/// several recordings at once shares one engine, loaded once.
///
/// [`fluree_doc_vision::OcrEngine`]: https://docs.rs/fluree-doc-vision
pub trait SpeechEngine: Send + Sync {
    /// The engine's name, recorded with the reading as its `engine`
    /// (`whisper`).
    fn name(&self) -> &str;

    /// The model it hears with, as recorded with the reading: a file name
    /// (`ggml-base.bin`), never a path, which would say where a machine
    /// keeps its files.
    fn model(&self) -> Option<&str> {
        None
    }

    /// Hear `samples` ([`SAMPLE_RATE`], mono), in `language` (an ISO 639-1
    /// code, `en`) or, `None`, the language the engine detects. Times are
    /// from the first sample.
    fn hear(&self, samples: &[f32], language: Option<&str>) -> Result<Heard, String>;

    /// Where `samples` hold speech, `[start, end)` each, in order. By
    /// default each tenth of a second that is not silence, which music and
    /// noise are not; an engine with a detector says better.
    fn speech(&self, samples: &[f32]) -> Result<Vec<(usize, usize)>, String> {
        Ok(loud(samples))
    }

    /// The language spoken in `speech`, samples of speech alone, as
    /// [`Heard::language`] names it; `None` where the engine detects none,
    /// or is not sure.
    fn language_of(&self, speech: &[f32]) -> Result<Option<String>, String> {
        let _ = speech;
        Ok(None)
    }

    /// The most memory, in bytes, the engine may hold while it hears
    /// `samples` samples: what a caller running other work beside it sets
    /// aside. None of note by default.
    fn most_memory(&self, samples: usize) -> u64 {
        let _ = samples;
        0
    }
}

/// Where the samples come from: a recording being decoded
/// (`fluree_doc_media::hear`), or samples already in memory ([`Samples`]).
pub trait PcmSource {
    /// Append at most `max` samples ([`SAMPLE_RATE`], mono) to `out`, and
    /// say how many; `0` once there are no more.
    fn read(&mut self, out: &mut Vec<f32>, max: usize) -> Result<usize, SpeechError>;
}

/// Samples held in memory, read in turn.
#[derive(Debug, Clone)]
pub struct Samples<'a> {
    rest: &'a [f32],
}

impl<'a> Samples<'a> {
    pub fn new(samples: &'a [f32]) -> Self {
        Samples { rest: samples }
    }
}

impl PcmSource for Samples<'_> {
    fn read(&mut self, out: &mut Vec<f32>, max: usize) -> Result<usize, SpeechError> {
        let n = max.min(self.rest.len());
        out.extend_from_slice(&self.rest[..n]);
        self.rest = &self.rest[n..];
        Ok(n)
    }
}

/// How a recording is transcribed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The language spoken, an ISO 639-1 code (`en`, `fr`), or `None` for
    /// the engine to detect it in the first window that holds speech and
    /// hear the rest in it.
    pub language: Option<String>,
    /// The most sound given to the engine at once ([`DEFAULT_WINDOW_MS`],
    /// at least [`MIN_WINDOW_MS`]).
    pub window_ms: u64,
    /// The longest recording heard ([`DEFAULT_MAX_DURATION_MS`]): past it,
    /// [`SpeechError::TooLong`], said as soon as the sound decoded passes
    /// it, before the engine hears the window that does.
    pub max_duration_ms: u64,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            language: None,
            window_ms: DEFAULT_WINDOW_MS,
            max_duration_ms: DEFAULT_MAX_DURATION_MS,
        }
    }
}

impl Options {
    /// The language, checked: two or three lowercase ASCII letters, or
    /// `auto` (or empty) for none.
    pub fn with_language(self, language: Option<&str>) -> Result<Self, SpeechError> {
        let language = match language.map(str::trim) {
            None | Some("") | Some("auto") => None,
            Some(l) if (2..=3).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_lowercase()) => {
                Some(l.to_string())
            }
            Some(l) => return Err(SpeechError::Language(l.to_string())),
        };
        Ok(Options { language, ..self })
    }

    pub fn with_max_duration_ms(self, max_duration_ms: u64) -> Self {
        Options {
            max_duration_ms,
            ..self
        }
    }

    pub fn with_window_ms(self, window_ms: u64) -> Self {
        Options { window_ms, ..self }
    }
}

/// What a recording's speech came to, on one timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    /// In time order, times from the start of the recording; none empty,
    /// none outside it.
    pub segments: Vec<Segment>,
    /// The language heard in: the one asked for, else the one the engine
    /// detected in the first window that holds speech; `None` where none does.
    pub language: Option<String>,
    /// How long the sound heard lasts, as decoded: not what the container
    /// states, which a file cut short or lying does not hold.
    pub duration_ms: u64,
    /// The samples the engine was given, windows heard again included.
    pub samples_heard: u64,
    /// How many windows the engine heard.
    pub windows: usize,
    /// Segments dropped as no speech: text that is only a bracketed tag
    /// (`[BLANK_AUDIO]`, `(music)`), which Whisper writes for what it hears
    /// that is not words, and those the engine set aside
    /// ([`Heard::non_speech`]).
    pub non_speech: usize,
}

/// Why a recording was not transcribed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechError {
    /// Its sound could not be decoded: why, in words for whoever sent it.
    Decode(String),
    /// It holds no sound to hear.
    NoSound,
    /// Its sound runs past [`Options::max_duration_ms`].
    TooLong { heard_ms: u64, limit_ms: u64 },
    /// The language asked for is no language code.
    Language(String),
    /// The engine failed.
    Engine(String),
}

impl fmt::Display for SpeechError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpeechError::Decode(why) => f.write_str(why),
            SpeechError::NoSound => f.write_str("it holds no sound track to hear"),
            SpeechError::TooLong { heard_ms, limit_ms } => write!(
                f,
                "its sound runs past {} ({} decoded), the longest a local transcription hears; \
                 raise the limit, or cut the recording",
                clock(*limit_ms),
                clock(*heard_ms)
            ),
            SpeechError::Language(l) => write!(
                f,
                "{l:?} is no language code: give an ISO 639-1 code such as `en` or `fr`, or `auto`"
            ),
            SpeechError::Engine(why) => write!(f, "the speech engine failed: {why}"),
        }
    }
}

impl std::error::Error for SpeechError {}

/// `ms` as `H:MM:SS`, or `M:SS` under an hour.
pub fn clock(ms: u64) -> String {
    let (h, m, s) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Hear everything `source` holds with `engine`, a window at a time.
///
/// The engine is given at most [`Options::window_ms`] of sound at once.
/// A window that the recording goes on past may end in the middle of a
/// word, so its last segment is not kept: the next window starts where
/// that segment did, and hears it whole. Only where that would move on by
/// less than half a window (a window that is one long segment, or none) is
/// the window kept whole and the next started at its end. The language
/// detected in the first window that holds speech is the one the others are
/// heard in, so a recording is not heard in two languages across a cut.
pub fn transcribe(
    source: &mut dyn PcmSource,
    engine: &dyn SpeechEngine,
    options: &Options,
) -> Result<Transcript, SpeechError> {
    let window = (options.window_ms.max(MIN_WINDOW_MS) * PER_MS) as usize;
    let limit = options.max_duration_ms.saturating_mul(PER_MS);
    let mut language = options.language.clone();
    let mut buf: Vec<f32> = Vec::with_capacity(window);
    // The sample `buf[0]` is, from the start of the recording, and how many
    // were decoded in all.
    let mut at: u64 = 0;
    let mut decoded: u64 = 0;
    let mut ended = false;
    let mut out = Transcript {
        segments: Vec::new(),
        language: None,
        duration_ms: 0,
        samples_heard: 0,
        windows: 0,
        non_speech: 0,
    };
    loop {
        while !ended && buf.len() < window {
            let want = window - buf.len();
            let n = source.read(&mut buf, want)?;
            decoded += n as u64;
            ended = n == 0;
        }
        if decoded > limit {
            return Err(SpeechError::TooLong {
                heard_ms: decoded / PER_MS,
                limit_ms: options.max_duration_ms,
            });
        }
        if buf.is_empty() {
            break;
        }
        let len = buf.len();
        let len_ms = len as u64 / PER_MS;
        let min = (MIN_ENGINE_MS * PER_MS) as usize;
        if len < min {
            buf.resize(min, 0.0);
        }
        let heard = engine
            .hear(&buf, language.as_deref())
            .map_err(SpeechError::Engine)?;
        buf.truncate(len);
        out.windows += 1;
        out.samples_heard += len as u64;
        out.non_speech += heard.non_speech;
        let detected = heard.language;
        let mut segments = Vec::with_capacity(heard.segments.len());
        for s in heard.segments {
            let text = clean(&s.text);
            if text.is_empty() {
                continue;
            }
            if is_tag(&text) {
                out.non_speech += 1;
                continue;
            }
            let start = s.start_ms.min(len_ms);
            segments.push(Segment {
                start_ms: start,
                end_ms: s.end_ms.clamp(start, len_ms),
                text,
            });
        }
        // A window of music or noise has no language, whatever the engine
        // guesses: the next is not heard in it.
        if language.is_none() && !segments.is_empty() {
            language = detected;
        }
        segments.sort_by_key(|s| (s.start_ms, s.end_ms));
        // Where the next window starts, in this one's samples.
        let mut next = len;
        if !ended {
            if let Some(last) = segments.last() {
                let cut = (last.start_ms * PER_MS) as usize;
                if cut >= window / 2 {
                    segments.pop();
                    next = cut;
                }
            }
        }
        let offset = at / PER_MS;
        out.segments.extend(segments.into_iter().map(|s| Segment {
            start_ms: s.start_ms + offset,
            end_ms: s.end_ms + offset,
            text: s.text,
        }));
        buf.drain(..next);
        at += next as u64;
        if ended && buf.is_empty() {
            break;
        }
    }
    out.language = language;
    out.duration_ms = decoded / PER_MS;
    Ok(out)
}

/// The loudest a sample of sound with nothing in it reaches: -60 dBFS.
pub(crate) const SILENT_PEAK: f32 = 0.001;

/// The tenths of a second of `samples` that are not silence.
fn loud(samples: &[f32]) -> Vec<(usize, usize)> {
    const PIECE: usize = SAMPLE_RATE as usize / 10;
    samples
        .chunks(PIECE)
        .enumerate()
        .filter(|(_, piece)| piece.iter().any(|s| s.abs() > SILENT_PEAK))
        .map(|(k, piece)| (k * PIECE, k * PIECE + piece.len()))
        .collect()
}

/// The speech a language is told from: thirty seconds, what Whisper reads
/// at once.
const LANGUAGE_MS: u64 = 30_000;

/// How far into a recording speech is looked for to tell its language: ten
/// minutes, past any opening music.
const LANGUAGE_WITHIN_MS: u64 = 10 * 60 * 1000;

/// The language spoken in what `source` holds, told by `engine` from the
/// first thirty seconds of speech ([`SpeechEngine::speech`]) in its first
/// ten minutes; `None` where there is none, or the engine is not sure.
///
/// Held: a minute decoded, and the speech found.
pub fn detect_language(
    source: &mut dyn PcmSource,
    engine: &dyn SpeechEngine,
) -> Result<Option<String>, SpeechError> {
    let want = (LANGUAGE_MS * PER_MS) as usize;
    let minute = 60 * SAMPLE_RATE as usize;
    let mut speech: Vec<f32> = Vec::with_capacity(want);
    let mut buf: Vec<f32> = Vec::with_capacity(minute);
    let (mut decoded, mut ended) = (0u64, false);
    while !ended && speech.len() < want && decoded < LANGUAGE_WITHIN_MS * PER_MS {
        buf.clear();
        while !ended && buf.len() < minute {
            let room = minute - buf.len();
            ended = source.read(&mut buf, room)? == 0;
        }
        decoded += buf.len() as u64;
        for (a, b) in engine.speech(&buf).map_err(SpeechError::Engine)? {
            let b = b.min(buf.len()).min(a + want - speech.len());
            speech.extend_from_slice(buf.get(a..b).unwrap_or_default());
        }
    }
    // Under a second says nothing to tell it by.
    if speech.len() < SAMPLE_RATE as usize {
        return Ok(None);
    }
    engine.language_of(&speech).map_err(SpeechError::Engine)
}

/// `s` with its whitespace collapsed and its control characters gone.
fn clean(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text that is only a bracketed tag, `[BLANK_AUDIO]`, `(music)`,
/// `[Applause]`, or a run of them: what Whisper writes for sound that is
/// not words.
fn is_tag(text: &str) -> bool {
    let mut rest = text.trim();
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let close = match rest.as_bytes()[0] {
            b'[' => ']',
            b'(' => ')',
            b'*' => '*',
            _ => return false,
        };
        let Some(end) = rest[1..].find(close) else {
            return false;
        };
        rest = rest[end + 2..].trim_start();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// An engine that says what it was given, as the next of its scripted
    /// answers: each a list of `(start_ms, end_ms, text)`, times in the
    /// window given.
    /// One window's scripted segments.
    type Answer = Vec<(u64, u64, &'static str)>;

    struct Scripted {
        answers: Mutex<Vec<Answer>>,
        given: Mutex<Vec<(usize, Option<String>)>>,
        detects: Option<&'static str>,
    }

    impl Scripted {
        fn new(answers: Vec<Answer>) -> Self {
            Scripted {
                answers: Mutex::new(answers.into_iter().rev().collect()),
                given: Mutex::new(Vec::new()),
                detects: Some("en"),
            }
        }
    }

    impl SpeechEngine for Scripted {
        fn name(&self) -> &str {
            "scripted"
        }
        fn hear(&self, samples: &[f32], language: Option<&str>) -> Result<Heard, String> {
            self.given
                .lock()
                .unwrap()
                .push((samples.len(), language.map(String::from)));
            let answer = self.answers.lock().unwrap().pop().unwrap_or_default();
            Ok(Heard {
                segments: answer
                    .into_iter()
                    .map(|(start_ms, end_ms, text)| Segment {
                        start_ms,
                        end_ms,
                        text: text.into(),
                    })
                    .collect(),
                language: language
                    .map(String::from)
                    .or(self.detects.map(String::from)),
                non_speech: 0,
            })
        }
    }

    fn silence(ms: u64) -> Vec<f32> {
        vec![0.0; (ms * PER_MS) as usize]
    }

    #[test]
    fn a_short_recording_is_heard_in_one_window() {
        let pcm = silence(5_000);
        let engine = Scripted::new(vec![vec![
            (0, 2_000, " Hello  there. "),
            (2_000, 4_800, "Bye."),
        ]]);
        let t = transcribe(&mut Samples::new(&pcm), &engine, &Options::default()).unwrap();
        assert_eq!(t.windows, 1);
        assert_eq!(t.duration_ms, 5_000);
        assert_eq!(t.language.as_deref(), Some("en"));
        let texts: Vec<&str> = t.segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["Hello there.", "Bye."]);
    }

    #[test]
    fn a_window_s_last_segment_is_heard_again_whole_in_the_next() {
        // 110 s in windows of 60: the first window's last segment starts
        // at 50 s and may be cut, so the second starts there.
        let pcm = silence(110_000);
        let engine = Scripted::new(vec![
            vec![
                (0, 20_000, "one"),
                (20_000, 50_000, "two"),
                (50_000, 60_000, "thr"),
            ],
            vec![(0, 15_000, "three"), (15_000, 60_000, "four")],
        ]);
        let o = Options::default().with_window_ms(60_000);
        let t = transcribe(&mut Samples::new(&pcm), &engine, &o).unwrap();
        let got: Vec<(u64, u64, &str)> = t
            .segments
            .iter()
            .map(|s| (s.start_ms, s.end_ms, s.text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (0, 20_000, "one"),
                (20_000, 50_000, "two"),
                (50_000, 65_000, "three"),
                (65_000, 110_000, "four")
            ]
        );
        // The second window is the 60 s from the cut to the end, heard in
        // the language the first detected.
        let given = engine.given.lock().unwrap().clone();
        assert_eq!(given.len(), 2);
        assert_eq!(given[1], ((60_000 * PER_MS) as usize, Some("en".into())));
        assert_eq!(t.samples_heard, 120_000 * PER_MS);
        assert_eq!(t.duration_ms, 110_000);
    }

    #[test]
    fn a_window_without_speech_does_not_choose_the_language() {
        // A minute of music, tagged, then speech: each window is asked what
        // it is in until one holds words, and nothing heard is in none.
        let pcm = silence(150_000);
        let music = || vec![(0, 60_000, "[Music]")];
        let engine = Scripted::new(vec![music(), vec![(0, 59_000, "Bonjour.")], vec![]]);
        let o = Options::default().with_window_ms(60_000);
        let t = transcribe(&mut Samples::new(&pcm), &engine, &o).unwrap();
        let given = engine.given.lock().unwrap().clone();
        let asked: Vec<_> = given.iter().map(|(_, l)| l.as_deref()).collect();
        assert_eq!(asked, [None, None, Some("en")]);
        assert_eq!(t.language.as_deref(), Some("en"));
        let engine = Scripted::new(vec![music(), music(), music()]);
        let t = transcribe(&mut Samples::new(&pcm), &engine, &o).unwrap();
        assert_eq!((t.language, t.non_speech), (None, 3));
    }

    #[test]
    fn a_window_of_one_long_segment_is_kept_whole_and_the_walk_moves_on() {
        // The last segment starts in the first half: kept, and the next
        // window starts at the end of this one, so the walk always moves on.
        let pcm = silence(150_000);
        let engine = Scripted::new(vec![vec![(10_000, 60_000, "a long one")], vec![], vec![]]);
        let o = Options::default().with_window_ms(60_000);
        let t = transcribe(&mut Samples::new(&pcm), &engine, &o).unwrap();
        assert_eq!(t.windows, 3);
        assert_eq!(t.segments.len(), 1);
        assert_eq!(t.samples_heard, 150_000 * PER_MS);
    }

    #[test]
    fn tags_for_what_is_not_speech_are_dropped_and_counted() {
        let pcm = silence(4_000);
        let engine = Scripted::new(vec![vec![
            (0, 1_000, "[BLANK_AUDIO]"),
            (1_000, 2_000, " (music) [Applause] "),
            (2_000, 3_000, "(laughs) yes"),
            (3_000, 3_500, "   "),
        ]]);
        let t = transcribe(&mut Samples::new(&pcm), &engine, &Options::default()).unwrap();
        assert_eq!(t.non_speech, 2);
        assert_eq!(t.segments.len(), 1, "words beside a tag are speech");
    }

    #[test]
    fn times_past_the_window_are_held_to_it() {
        let pcm = silence(3_000);
        let engine = Scripted::new(vec![vec![(2_500, 9_000, "late"), (8_000, 4_000, "after")]]);
        let t = transcribe(&mut Samples::new(&pcm), &engine, &Options::default()).unwrap();
        for s in &t.segments {
            assert!(s.start_ms <= s.end_ms && s.end_ms <= 3_000, "{s:?}");
        }
    }

    #[test]
    fn sound_past_the_limit_is_refused_before_the_engine_hears_it() {
        let pcm = silence(130_000);
        let engine = Scripted::new(vec![]);
        let o = Options::default()
            .with_window_ms(60_000)
            .with_max_duration_ms(100_000);
        let e = transcribe(&mut Samples::new(&pcm), &engine, &o).unwrap_err();
        assert!(
            matches!(
                e,
                SpeechError::TooLong {
                    limit_ms: 100_000,
                    ..
                }
            ),
            "{e}"
        );
        // The first window, within it, was heard; not the one past it.
        assert_eq!(engine.given.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_stretch_shorter_than_a_second_is_padded_and_no_sound_is_no_window() {
        let pcm = silence(300);
        let engine = Scripted::new(vec![vec![(0, 300, "hi")]]);
        let t = transcribe(&mut Samples::new(&pcm), &engine, &Options::default()).unwrap();
        assert_eq!(
            engine.given.lock().unwrap()[0].0,
            (MIN_ENGINE_MS * PER_MS) as usize
        );
        assert_eq!((t.duration_ms, t.segments[0].end_ms), (300, 300));
        let none = transcribe(&mut Samples::new(&[]), &engine, &Options::default()).unwrap();
        assert_eq!((none.windows, none.segments.len()), (0, 0));
    }

    #[test]
    fn a_language_is_a_code_or_auto() {
        let o = Options::default();
        assert_eq!(
            o.clone()
                .with_language(Some("fr"))
                .unwrap()
                .language
                .as_deref(),
            Some("fr")
        );
        assert_eq!(
            o.clone().with_language(Some("auto")).unwrap().language,
            None
        );
        for bad in ["French", "e", "en-US", "EN", "e\0"] {
            assert!(o.clone().with_language(Some(bad)).is_err(), "{bad}");
        }
    }

    /// Says how much speech it was given to tell a language from.
    struct Telling(Mutex<Vec<usize>>);

    impl SpeechEngine for Telling {
        fn name(&self) -> &str {
            "telling"
        }
        fn hear(&self, _: &[f32], _: Option<&str>) -> Result<Heard, String> {
            unreachable!("nothing is heard to tell a language")
        }
        fn language_of(&self, speech: &[f32]) -> Result<Option<String>, String> {
            assert!(speech.iter().all(|s| *s != 0.0), "silence is left out");
            self.0.lock().unwrap().push(speech.len());
            Ok(Some("fr".into()))
        }
    }

    #[test]
    fn a_language_is_told_from_the_first_thirty_seconds_of_speech() {
        let seconds = |n: usize, v: f32| vec![v; n * SAMPLE_RATE as usize];
        // A minute and a half of silence, then speech on both sides of a pause.
        let pcm = [
            seconds(90, 0.0),
            seconds(20, 0.1),
            seconds(15, 0.0),
            seconds(40, 0.1),
        ]
        .concat();
        let engine = Telling(Mutex::new(Vec::new()));
        let l = detect_language(&mut Samples::new(&pcm), &engine).unwrap();
        assert_eq!(l.as_deref(), Some("fr"));
        assert_eq!(*engine.0.lock().unwrap(), [30 * SAMPLE_RATE as usize]);
        // No speech, or not within ten minutes: none is told, or asked.
        for pcm in [
            seconds(5, 0.0),
            [seconds(601, 0.0), seconds(40, 0.1)].concat(),
        ] {
            let l = detect_language(&mut Samples::new(&pcm), &engine).unwrap();
            // Ten minutes and a second are decoded by whole minutes.
            assert_eq!(l, None);
        }
        assert_eq!(engine.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_engine_failure_is_said() {
        struct Failing;
        impl SpeechEngine for Failing {
            fn name(&self) -> &str {
                "failing"
            }
            fn hear(&self, _: &[f32], _: Option<&str>) -> Result<Heard, String> {
                Err("out of memory".into())
            }
        }
        let pcm = silence(2_000);
        let e = transcribe(&mut Samples::new(&pcm), &Failing, &Options::default()).unwrap_err();
        assert_eq!(e.to_string(), "the speech engine failed: out of memory");
    }
}
