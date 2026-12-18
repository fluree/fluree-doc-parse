//! What a multimodal model is sent for a recording: the media type to
//! declare, the prompt, the schema its answer must follow, and whether it
//! all fits one inline request. Decided here and capped here; sent by the
//! caller.

use crate::probe::{Container, Probe};
use crate::MediaError;

/// The most a whole request may be, its media inline: 20 MB, per the
/// provider's documentation (Gemini, December 2026: "Maximum request size
/// is 20 MB total (including prompts and all files)"). Counted in decimal
/// megabytes, the smaller reading. The media is sent base64-encoded, four
/// bytes for three, so a file of about 15 MB is the most that fits.
pub const MAX_REQUEST_BYTES: u64 = 20_000_000;

/// What a request holds besides the media and the prompt and schema: the
/// JSON around them, the field names, the generation settings. A
/// generous bound on what the caller adds.
pub const ENVELOPE_BYTES: u64 = 2048;

/// The longest recording sent by default: one hour.
///
/// A transcript is the answer, and the answer is bounded by the tokens a
/// model may write: 65,536 for Gemini 2.5 ([`MAX_OUTPUT_TOKENS`]). Speech
/// runs at some 150 words a minute; with the times and labels of its turns
/// in JSON, a minute of conversation is some 300 to 500 tokens, so an hour
/// is some 18,000 to 30,000, under half the limit, which leaves room for
/// on-screen text and a dense talk. Past an hour the answer risks being
/// cut short, which the reader refuses rather than takes.
pub const DEFAULT_MAX_DURATION_MS: u64 = 60 * 60 * 1000;

/// The most tokens the model is asked to write: Gemini 2.5's output limit.
pub const MAX_OUTPUT_TOKENS: u32 = 65_536;

/// Input tokens a second of audio costs, per the provider's documentation
/// (Gemini, December 2026: 32 a second).
pub const AUDIO_TOKENS_PER_SECOND: u64 = 32;

/// Input tokens a second of video costs, its sound included, at the
/// provider's default sampling of one frame a second: some 100 at low
/// media resolution, 300 at high, per its documentation (December 2026).
/// The higher is counted, so the estimate is a bound.
pub const VIDEO_TOKENS_PER_SECOND: u64 = 300;

/// What a reading of a recording is asked for, and the bounds on what it
/// costs.
///
/// `#[non_exhaustive]`, so that an option is added without a break: built
/// from `Options::default()` and its `with_*` methods.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Options {
    /// Ask for a description of each shot of a video, each a
    /// `doc:Description` at its time. Off by default, as a picture's
    /// description is: a description is the model's text, not the
    /// recording's, and is paid for. Speech, and for a video the text
    /// shown on the screen, are the recording's content and always asked.
    pub describe_shots: bool,
    /// The longest recording sent ([`DEFAULT_MAX_DURATION_MS`]).
    pub max_duration_ms: u64,
    /// The largest request sent ([`MAX_REQUEST_BYTES`]).
    pub max_request_bytes: u64,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            describe_shots: false,
            max_duration_ms: DEFAULT_MAX_DURATION_MS,
            max_request_bytes: MAX_REQUEST_BYTES,
        }
    }
}

impl Options {
    /// The same, shots described or not ([`Options::describe_shots`]).
    pub fn with_describe_shots(self, describe_shots: bool) -> Self {
        Options {
            describe_shots,
            ..self
        }
    }

    /// The same, recordings up to `max_duration_ms` sent.
    pub fn with_max_duration_ms(self, max_duration_ms: u64) -> Self {
        Options {
            max_duration_ms,
            ..self
        }
    }

    /// The same, requests up to `max_request_bytes` sent.
    pub fn with_max_request_bytes(self, max_request_bytes: u64) -> Self {
        Options {
            max_request_bytes,
            ..self
        }
    }
}

/// One request: what the caller sends, the recording's bytes as they are,
/// in one part, inline.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The media type to declare for the recording, one the provider
    /// accepts (`audio/mp3`, `video/mp4`).
    pub mime: &'static str,
    /// The prompt, sent as a text part after the recording.
    pub prompt: String,
    /// The prompt's name and version, recorded with the reading.
    pub prompt_name: &'static str,
    /// The schema the answer must follow, in the provider's structured
    /// output form (an OpenAPI subset: `responseSchema` with
    /// `responseMimeType` `application/json` for Gemini).
    pub schema: serde_json::Value,
    /// The most tokens the model is asked to write.
    pub max_output_tokens: u32,
    /// The request's size, the recording base64-encoded, its prompt, its
    /// schema and [`ENVELOPE_BYTES`].
    pub request_bytes: u64,
    /// An upper estimate of the input tokens the recording costs
    /// ([`AUDIO_TOKENS_PER_SECOND`], [`VIDEO_TOKENS_PER_SECOND`]).
    pub estimated_input_tokens: u64,
    /// The recording's duration, as its container states it.
    pub duration_ms: u64,
    /// Text on the screen is asked for (a video).
    pub on_screen: bool,
    /// Shot descriptions are asked for.
    pub shots: bool,
}

/// The media type a recording is declared as, among those the provider
/// lists (Gemini, December 2026: audio `wav`, `mp3`, `aiff`, `aac`, `ogg`,
/// `flac`, `mpeg`, `m4a`, `opus`, `webm`; video `mp4`, `mpeg`, `mov`,
/// `avi`, `x-flv`, `mpg`, `webm`, `wmv`, `3gpp`). A container the provider
/// lists only as video is declared as video when it holds sound alone.
pub fn mime(probe: &Probe) -> Result<&'static str, String> {
    let video = probe.has_video();
    Ok(match probe.container {
        Container::Wav => "audio/wav",
        Container::Aiff => "audio/aiff",
        Container::MpegAudio if probe.tracks.iter().any(|t| t.codec == "MP3") => "audio/mp3",
        Container::MpegAudio => "audio/mpeg",
        Container::Adts => "audio/aac",
        Container::Flac => "audio/flac",
        Container::Ogg if video => {
            return Err(
                "the provider takes no Ogg video (Theora, VP8 in Ogg); convert it to MP4 or WebM"
                    .into(),
            )
        }
        Container::Ogg => "audio/ogg",
        Container::Mp4 if video => "video/mp4",
        Container::Mp4 => "audio/m4a",
        Container::QuickTime => "video/mov",
        Container::ThreeGpp => "video/3gpp",
        Container::Matroska | Container::WebM if video => "video/webm",
        Container::Matroska | Container::WebM => "audio/webm",
        Container::Avi => "video/avi",
        Container::MpegTs | Container::MpegPs => "video/mpeg",
        Container::Flv => "video/x-flv",
        Container::Asf => "video/wmv",
    })
}

/// The time format the prompt asks for, and [`crate::answer`] reads.
const TIME: &str = "MM:SS.mmm (01:15.250 is one minute, 15.25 seconds; HH:MM:SS.mmm past an hour)";

const SPEECH: &str = "\
turns: everything said, word for word, in the language it is spoken in. Do not \
translate, summarise, correct or complete it. One entry per turn, a stretch of speech \
by one speaker. speaker: the speaker's name when the recording says it (they introduce \
themselves, or are addressed by name), else \"Speaker 1\", \"Speaker 2\", and so on in \
the order they first speak, the same label for the same voice throughout. start and \
end: when the turn begins and ends. People talking over each other are two turns whose \
times overlap. Leave out music, noise and silence; write [inaudible] for words that \
cannot be made out. No speech: an empty list.";

const ON_SCREEN: &str = "\
on_screen: text shown in the picture (titles, slides, captions burnt into the picture, \
signs, labels), word for word, once each time it appears: start when it appears, end \
when it goes. Not the speech again. None: an empty list.";

const SHOTS: &str = "\
shots: one entry per shot, a continuous stretch between two cuts: start, end, and \
description, a short factual description of what the shot shows (the place, the \
people, what they do, the objects), in the language spoken in the recording, English \
if none is. Say nothing of who people are unless the recording names them, nothing \
you cannot see, and do not copy the text shown (that is on_screen).";

fn span_schema(text: &str, what: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "ARRAY",
        "items": {
            "type": "OBJECT",
            "properties": {
                "start": { "type": "STRING", "description": "MM:SS.mmm" },
                "end": { "type": "STRING", "description": "MM:SS.mmm" },
                text: { "type": "STRING", "description": what },
            },
            "required": ["start", "end", text],
            "propertyOrdering": ["start", "end", text],
        },
    })
}

/// The schema of the answer: the lists asked for, each required.
pub(crate) fn schema(on_screen: bool, shots: bool) -> serde_json::Value {
    let mut turn = span_schema("text", "the words said, verbatim");
    turn["items"]["properties"]["speaker"] = serde_json::json!({ "type": "STRING" });
    turn["items"]["required"] = serde_json::json!(["speaker", "start", "end", "text"]);
    turn["items"]["propertyOrdering"] = serde_json::json!(["speaker", "start", "end", "text"]);
    let mut properties = serde_json::Map::new();
    let mut order = vec!["turns"];
    properties.insert("turns".into(), turn);
    if on_screen {
        properties.insert(
            "on_screen".into(),
            span_schema("text", "the text shown, verbatim"),
        );
        order.push("on_screen");
    }
    if shots {
        properties.insert(
            "shots".into(),
            span_schema("description", "what the shot shows"),
        );
        order.push("shots");
    }
    serde_json::json!({
        "type": "OBJECT",
        "properties": properties,
        "required": order,
        "propertyOrdering": order,
    })
}

/// A duration as the prompt writes times: `MM:SS.mmm`, or `HH:MM:SS.mmm`.
pub(crate) fn clock(ms: u64) -> String {
    let (h, m, s, f) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}.{f:03}")
    } else {
        format!("{m:02}:{s:02}.{f:03}")
    }
}

/// The request for a recording `probe` describes, of `bytes` bytes, or why
/// it is not sent: its type has none the provider takes, its duration is
/// not known or past [`Options::max_duration_ms`], or the request would be
/// past [`Options::max_request_bytes`].
pub fn request(probe: &Probe, options: &Options) -> Result<Request, MediaError> {
    let mime = mime(probe).map_err(|why| MediaError::NotSendable {
        container: probe.container,
        why,
    })?;
    let duration_ms = probe.duration_ms.ok_or(MediaError::NoDuration {
        container: probe.container,
    })?;
    if duration_ms > options.max_duration_ms {
        return Err(MediaError::TooLong {
            duration_ms,
            limit_ms: options.max_duration_ms,
        });
    }
    let on_screen = probe.has_video();
    let shots = on_screen && options.describe_shots;
    let (prompt_name, what) = match (on_screen, shots) {
        (false, _) => ("transcribe-audio-v1", "recording"),
        (true, false) => ("transcribe-video-v1", "video"),
        (true, true) => ("transcribe-video-shots-v1", "video"),
    };
    let mut prompt = format!(
        "Transcribe this {what}, which lasts {}. Answer in JSON only, as the schema says. \
         Every start and end is a time from the beginning of the {what}, as {TIME}, no \
         later than its end.\n\n{SPEECH}",
        clock(duration_ms)
    );
    if on_screen {
        prompt.push_str("\n\n");
        prompt.push_str(ON_SCREEN);
    }
    if shots {
        prompt.push_str("\n\n");
        prompt.push_str(SHOTS);
    }
    let schema = schema(on_screen, shots);
    let request_bytes = base64_len(probe.bytes)
        + prompt.len() as u64
        + serde_json::to_string(&schema).map_or(0, |s| s.len() as u64)
        + ENVELOPE_BYTES;
    if request_bytes > options.max_request_bytes {
        return Err(MediaError::TooLarge {
            request_bytes,
            limit: options.max_request_bytes,
        });
    }
    let rate = if on_screen {
        VIDEO_TOKENS_PER_SECOND
    } else {
        AUDIO_TOKENS_PER_SECOND
    };
    Ok(Request {
        mime,
        prompt,
        prompt_name,
        schema,
        max_output_tokens: MAX_OUTPUT_TOKENS,
        request_bytes,
        estimated_input_tokens: duration_ms.div_ceil(1000) * rate,
        duration_ms,
        on_screen,
        shots,
    })
}

/// The length of `n` bytes base64-encoded, padded.
fn base64_len(n: u64) -> u64 {
    n.div_ceil(3) * 4
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{Track, TrackKind};

    fn probe(container: Container, video: bool, secs: u64, bytes: u64) -> Probe {
        let mut tracks = vec![Track::new(TrackKind::Audio, "AAC".into())];
        if video {
            tracks.push(Track::new(TrackKind::Video, "H.264".into()));
        }
        Probe {
            container,
            tracks,
            duration_ms: Some(secs * 1000),
            bytes,
        }
    }

    #[test]
    fn an_audio_request_asks_for_speech_only() {
        let r = request(&probe(Container::Mp4, false, 90, 1000), &Options::default()).unwrap();
        assert_eq!(r.mime, "audio/m4a");
        assert_eq!(r.prompt_name, "transcribe-audio-v1");
        assert!(!r.prompt.contains("on_screen") && !r.prompt.contains("shots:"));
        assert!(r.prompt.contains("lasts 01:30.000"));
        assert_eq!(r.schema["required"], serde_json::json!(["turns"]));
        assert_eq!(r.estimated_input_tokens, 90 * 32);
    }

    #[test]
    fn a_video_request_always_asks_for_the_text_shown_and_shots_only_when_asked() {
        let p = probe(Container::Mp4, true, 10, 1000);
        let r = request(&p, &Options::default()).unwrap();
        assert_eq!((r.mime, r.on_screen, r.shots), ("video/mp4", true, false));
        assert_eq!(
            r.schema["required"],
            serde_json::json!(["turns", "on_screen"])
        );
        let r = request(&p, &Options::default().with_describe_shots(true)).unwrap();
        assert_eq!(r.prompt_name, "transcribe-video-shots-v1");
        assert_eq!(
            r.schema["required"],
            serde_json::json!(["turns", "on_screen", "shots"])
        );
        // Shots of a recording with no pictures are not asked for.
        let audio = request(
            &probe(Container::Wav, false, 10, 1000),
            &Options::default().with_describe_shots(true),
        )
        .unwrap();
        assert!(!audio.shots);
    }

    #[test]
    fn a_request_past_the_inline_limit_is_refused_counting_base64() {
        // 15 MB encodes to 20 MB: past the limit once the prompt is added.
        let e = request(
            &probe(Container::Mp4, true, 60, 15_000_000),
            &Options::default(),
        )
        .unwrap_err();
        assert!(matches!(e, MediaError::TooLarge { .. }), "{e}");
        assert!(request(
            &probe(Container::Mp4, true, 60, 14_900_000),
            &Options::default()
        )
        .is_ok());
    }

    #[test]
    fn a_recording_too_long_or_of_unknown_length_is_refused() {
        let long = probe(Container::Wav, false, 2 * 3600, 1000);
        assert!(matches!(
            request(&long, &Options::default()),
            Err(MediaError::TooLong { .. })
        ));
        assert!(request(
            &long,
            &Options::default().with_max_duration_ms(3 * 3_600_000)
        )
        .is_ok());
        let mut unknown = probe(Container::Wav, false, 1, 1000);
        unknown.duration_ms = None;
        assert!(matches!(
            request(&unknown, &Options::default()),
            Err(MediaError::NoDuration { .. })
        ));
    }

    #[test]
    fn ogg_video_has_no_type_the_provider_takes() {
        let mut p = probe(Container::Ogg, true, 1, 100);
        p.tracks = vec![Track::new(TrackKind::Video, "Theora".into())];
        assert!(matches!(
            request(&p, &Options::default()),
            Err(MediaError::NotSendable { .. })
        ));
    }

    #[test]
    fn times_are_written_as_the_prompt_asks() {
        assert_eq!(clock(75_250), "01:15.250");
        assert_eq!(clock(3_725_004), "01:02:05.004");
    }
}
