//! What a multimodal model is sent for a recording: the media type to
//! declare, the prompt, the schema its answer must follow, and whether it
//! all fits one inline request. Decided here and capped here; sent by the
//! caller.

use crate::probe::{Container, Probe};
use crate::MediaError;

/// The most a whole request may be by default, its media inline: 20 MB.
///
/// The provider's pages disagree, and this takes the one limit every
/// endpoint documents (checked 2026-12-18): the Gemini API's audio page
/// says "Maximum request size is 20 MB total (including prompts and all
/// files)", its video page "under 20MB total request size", beside a table
/// that gives inline data "< 100MB"; Vertex AI's model pages give a
/// "Maximum inline part size" of 256 MB and an input of 500 MiB
/// compressed, and say that non-migrated Gemini 2.5 endpoints "enforce
/// legacy file size" limits, which they do not state. A caller that knows
/// its endpoint takes more raises it ([`Options::with_max_request_bytes`]).
/// Counted in decimal megabytes, the smaller reading. The media is sent
/// base64-encoded, four bytes for three, so a file of about 15 MB is the
/// most that fits.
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

/// The longest video sent by default: 45 minutes, the "maximum video
/// length (with audio)" Vertex AI gives Gemini 2.5 (checked 2026-12-18).
/// A video is sampled a frame a second, some 300 tokens a second with its
/// sound ([`VIDEO_TOKENS_PER_SECOND`]): 45 minutes is some 810,000, near a
/// context of a million.
pub const DEFAULT_MAX_VIDEO_DURATION_MS: u64 = 45 * 60 * 1000;

/// The most tokens the model is asked to write: Gemini 2.5's output limit.
pub const MAX_OUTPUT_TOKENS: u32 = 65_536;

/// Input tokens a second of audio costs, per the provider's documentation
/// (checked 2026-12-18: the Gemini API's audio page, 32 a second; Vertex AI
/// gives its newest models 25).
pub const AUDIO_TOKENS_PER_SECOND: u64 = 32;

/// Input tokens a second of video costs, its sound included, at the
/// provider's default sampling of one frame a second (checked 2026-12-18):
/// Vertex AI tokenises a frame at 258 tokens at the default resolution for
/// models before Gemini 3 (66 at low; 70 for Gemini 3 and later, 280 at
/// high), and the sound at 32 a second, so some 290 a second; the Gemini
/// API's video page says "approximately 300 tokens per second" at high
/// resolution, 100 at low. The higher is counted, so the estimate is a
/// bound.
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
    /// The longest video sent, a recording with pictures
    /// ([`DEFAULT_MAX_VIDEO_DURATION_MS`]); [`Options::max_duration_ms`]
    /// bounds it too.
    pub max_video_duration_ms: u64,
    /// The largest request sent ([`MAX_REQUEST_BYTES`]).
    pub max_request_bytes: u64,
    /// Ask for the speech. On by default; off where the speech is read
    /// from the recording's subtitles ([`crate::subtitles`]) and the model
    /// is asked for a video's picture alone: the text on its screen, and
    /// its shots where asked. A recording with no picture then has nothing
    /// to ask for, and is not sent.
    pub speech: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            describe_shots: false,
            max_duration_ms: DEFAULT_MAX_DURATION_MS,
            max_video_duration_ms: DEFAULT_MAX_VIDEO_DURATION_MS,
            max_request_bytes: MAX_REQUEST_BYTES,
            speech: true,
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

    /// The same, videos up to `max_video_duration_ms` sent.
    pub fn with_max_video_duration_ms(self, max_video_duration_ms: u64) -> Self {
        Options {
            max_video_duration_ms,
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

    /// The same, the speech asked for or not ([`Options::speech`]).
    pub fn with_speech(self, speech: bool) -> Self {
        Options { speech, ..self }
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
    /// The speech is asked for ([`Options::speech`]).
    pub speech: bool,
    /// Text on the screen is asked for (a video).
    pub on_screen: bool,
    /// Shot descriptions are asked for.
    pub shots: bool,
}

/// The media type a recording is declared as, among those Vertex AI lists
/// for Gemini 2.5 (checked 2026-12-18): audio `x-aac`, `flac`, `mp3`,
/// `m4a`, `mpeg`, `mpga`, `mp4`, `ogg`, `pcm`, `wav`, `webm`; video
/// `x-flv`, `quicktime`, `mpeg`, `mpegs`, `mpg`, `mp4`, `webm`, `wmv`,
/// `3gpp`, and, in its request reference, `avi`. The Gemini API lists
/// `aac`, `aiff` and `opus` besides, which Vertex does not: AIFF is refused
/// here, as no type of Vertex's names it; [`crate::sendable`] rewraps an
/// AIFF of PCM as WAV first. A container listed only as video is
/// declared as video when it holds sound alone.
pub fn mime(probe: &Probe) -> Result<&'static str, String> {
    let video = probe.has_video();
    Ok(match probe.container {
        Container::Wav => "audio/wav",
        Container::Aiff => {
            return Err(
                "Vertex AI lists no media type for AIFF; rewrap it as WAV first \
                 (`fluree_doc_media::sendable` does, for PCM)"
                    .into(),
            )
        }
        Container::MpegAudio if probe.tracks.iter().any(|t| t.codec == "MP3") => "audio/mp3",
        Container::MpegAudio => "audio/mpeg",
        Container::Adts => "audio/x-aac",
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
        Container::QuickTime => "video/quicktime",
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
pub(crate) fn schema(speech: bool, on_screen: bool, shots: bool) -> serde_json::Value {
    let mut properties = serde_json::Map::new();
    let mut order = Vec::new();
    if speech {
        let mut turn = span_schema("text", "the words said, verbatim");
        turn["items"]["properties"]["speaker"] = serde_json::json!({ "type": "STRING" });
        turn["items"]["required"] = serde_json::json!(["speaker", "start", "end", "text"]);
        turn["items"]["propertyOrdering"] = serde_json::json!(["speaker", "start", "end", "text"]);
        properties.insert("turns".into(), turn);
        order.push("turns");
    }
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
    let on_screen = probe.has_video();
    let limit_ms = if on_screen {
        options.max_video_duration_ms.min(options.max_duration_ms)
    } else {
        options.max_duration_ms
    };
    if duration_ms > limit_ms {
        return Err(MediaError::TooLong {
            duration_ms,
            limit_ms,
        });
    }
    let shots = on_screen && options.describe_shots;
    let speech = options.speech;
    if !speech && !on_screen {
        return Err(MediaError::NotSendable {
            container: probe.container,
            why: "a recording with no picture holds nothing to read but its speech, and its \
                  speech is not asked for"
                .into(),
        });
    }
    let (prompt_name, what) = match (speech, on_screen, shots) {
        (true, false, _) => ("transcribe-audio-v1", "recording"),
        (true, true, false) => ("transcribe-video-v1", "video"),
        (true, true, true) => ("transcribe-video-shots-v1", "video"),
        (false, _, false) => ("screen-video-v1", "video"),
        (false, _, true) => ("screen-video-shots-v1", "video"),
    };
    let mut prompt = if speech {
        format!(
            "Transcribe this {what}, which lasts {}. Answer in JSON only, as the schema says. \
             Every start and end is a time from the beginning of the {what}, as {TIME}, no \
             later than its end.\n\n{SPEECH}",
            clock(duration_ms)
        )
    } else {
        format!(
            "Read what this video shows, which lasts {}; its speech is not asked for. Answer \
             in JSON only, as the schema says. Every start and end is a time from the \
             beginning of the video, as {TIME}, no later than its end.",
            clock(duration_ms)
        )
    };
    if on_screen {
        prompt.push_str("\n\n");
        prompt.push_str(ON_SCREEN);
    }
    if shots {
        prompt.push_str("\n\n");
        prompt.push_str(SHOTS);
    }
    let schema = schema(speech, on_screen, shots);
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
        speech,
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
    fn the_picture_alone_is_asked_for_where_the_speech_is_read_elsewhere() {
        let p = probe(Container::Mp4, true, 10, 1000);
        let r = request(&p, &Options::default().with_speech(false)).unwrap();
        assert_eq!((r.prompt_name, r.speech), ("screen-video-v1", false));
        assert_eq!(r.schema["required"], serde_json::json!(["on_screen"]));
        assert!(!r.prompt.contains("turns:"));
        let r = request(
            &p,
            &Options::default()
                .with_speech(false)
                .with_describe_shots(true),
        )
        .unwrap();
        assert_eq!(r.prompt_name, "screen-video-shots-v1");
        assert_eq!(
            r.schema["required"],
            serde_json::json!(["on_screen", "shots"])
        );
        // Sound alone, its speech not asked: nothing to ask.
        assert!(matches!(
            request(
                &probe(Container::Mp4, false, 10, 1000),
                &Options::default().with_speech(false)
            ),
            Err(MediaError::NotSendable { .. })
        ));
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
    fn a_video_is_held_to_the_length_the_provider_reads_a_video_to() {
        let talk = probe(Container::Mp4, true, 50 * 60, 1000);
        assert!(matches!(
            request(&talk, &Options::default()),
            Err(MediaError::TooLong { limit_ms, .. }) if limit_ms == DEFAULT_MAX_VIDEO_DURATION_MS
        ));
        assert!(request(
            &talk,
            &Options::default().with_max_video_duration_ms(3_600_000)
        )
        .is_ok());
        // The same length of sound alone is sent.
        assert!(request(
            &probe(Container::Mp4, false, 50 * 60, 1000),
            &Options::default()
        )
        .is_ok());
    }

    #[test]
    fn each_container_is_declared_by_a_type_vertex_lists() {
        let declared =
            |c, video| request(&probe(c, video, 1, 100), &Options::default()).map(|r| r.mime);
        assert_eq!(declared(Container::Adts, false).unwrap(), "audio/x-aac");
        assert_eq!(
            declared(Container::QuickTime, true).unwrap(),
            "video/quicktime"
        );
        assert!(matches!(
            declared(Container::Aiff, false),
            Err(MediaError::NotSendable { .. })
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

    /// Every key and type of `schema` is one of the OpenAPI subset Vertex
    /// AI's structured output documents (checked 2026-12-18), and each
    /// object's `propertyOrdering` and `required` name its properties.
    fn within_the_documented_subset(schema: &serde_json::Value) {
        const KEYS: &[&str] = &[
            "type",
            "properties",
            "items",
            "required",
            "propertyOrdering",
            "description",
        ];
        let o = schema.as_object().expect("an object");
        for k in o.keys() {
            assert!(KEYS.contains(&k.as_str()), "{k}");
        }
        let t = o["type"].as_str().unwrap();
        assert!(["OBJECT", "ARRAY", "STRING"].contains(&t), "{t}");
        if t == "OBJECT" {
            let props = o["properties"].as_object().unwrap();
            let mut names: Vec<&str> = props.keys().map(String::as_str).collect();
            let mut order: Vec<&str> = o["propertyOrdering"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            for v in o["required"].as_array().unwrap() {
                assert!(props.contains_key(v.as_str().unwrap()));
            }
            names.sort_unstable();
            order.sort_unstable();
            assert_eq!(names, order);
            props.values().for_each(within_the_documented_subset);
        }
        if t == "ARRAY" {
            within_the_documented_subset(&o["items"]);
        }
    }

    #[test]
    fn every_schema_asked_is_within_what_vertex_takes() {
        for (speech, on_screen, shots) in [
            (true, false, false),
            (true, true, false),
            (true, true, true),
            (false, true, false),
            (false, true, true),
        ] {
            within_the_documented_subset(&schema(speech, on_screen, shots));
        }
    }

    #[test]
    fn times_are_written_as_the_prompt_asks() {
        assert_eq!(clock(75_250), "01:15.250");
        assert_eq!(clock(3_725_004), "01:02:05.004");
    }
}
