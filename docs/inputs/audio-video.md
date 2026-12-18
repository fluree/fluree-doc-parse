# Audio and video

```bash
fdoc convert talk.mp3 -f md  --mode vlm                 # Gemini configured: `fdoc config gemini`
fdoc convert demo.mp4 -f doco --mode vlm --describe-shots
fdoc convert demo.mp4 -f md  --tier-results answers/ --ocr-words answers/   # answers/demo_media.json
```

A recording is read by **one call to a multimodal model**, which hears its
speech and sees its pictures. The library reads the file's container to know
what it holds, writes the request, and places the answer; it makes no network
call and decodes no sample. `fdoc` sends the request to the configured
provider (Gemini).

## Formats

Recognised by their **content first**, then by the file name, then by the
declared media type, as every input is: a `.mp4` that is a WebP image is an
image, a WAV named `notes.txt` is a recording.

| container | extensions | codecs named | declared to the model as |
| --- | --- | --- | --- |
| WAV, RF64, BW64 | `.wav` `.wave` | PCM, IEEE float, A-law, µ-law, ADPCM, MP3 and others by format tag, extensible | `audio/wav` |
| AIFF, AIFF-C | `.aif` `.aiff` `.aifc` | PCM, by compression code | `audio/aiff` |
| MPEG audio | `.mp3` `.mp2` | MP3, MP2, MP1 | `audio/mp3`, `audio/mpeg` |
| ADTS | `.aac` | AAC | `audio/aac` |
| FLAC | `.flac` | FLAC | `audio/flac` |
| Ogg | `.ogg` `.oga` `.opus` `.ogv` | Opus, Vorbis, FLAC, Speex; Theora, VP8 | `audio/ogg` (Ogg video is refused: the provider takes none) |
| ISO base media (MP4, M4A, QuickTime, 3GP) | `.mp4` `.m4a` `.m4b` `.m4v` `.mov` `.qt` `.3gp` `.3g2` | H.264, H.265, AV1, VP9, MPEG-4, ProRes…; AAC, ALAC, Opus, MP3, AC-3… (encrypted tracks by their original format) | `video/mp4`, `audio/m4a`, `video/mov`, `video/3gpp` |
| Matroska, WebM | `.mkv` `.mka` `.webm` `.weba` | by `CodecID` | `video/webm`, `audio/webm` |
| AVI | `.avi` | by FourCC and format tag | `video/avi` |
| MPEG transport and program streams | `.m2ts` `.mts` `.mpg` `.mpeg` `.vob` | by stream type | `video/mpeg` |
| FLV | `.flv` | H.264, H.263, VP6, HEVC, AV1; AAC, MP3, Speex… | `video/x-flv` |
| ASF (WMA, WMV) | `.wma` `.wmv` `.asf` | WMA, WMV and others | `video/wmv` |

`.ts` is not taken by its name, which names TypeScript as often: a transport
stream is recognised by its content. An image held in an ISO base media file
(HEIF, AVIF, a camera's raw) or a RIFF file (WebP) is not a recording.

The container is read for its **duration, tracks and codecs** only, every
length checked against the bytes held, nothing allocated from a size the
file declares. A file whose duration cannot be read (a stream cut before its
end, a live WebM with no timestamps) is refused, because the request says how
long the recording is and every time the answer gives is checked against it.

## What is sent

The whole file, base64-encoded, as one inline part, then the prompt, with a
JSON schema the answer must follow (`responseMimeType: application/json`).
Three prompts, each named and versioned and recorded with the reading:

| prompt | asked for |
| --- | --- |
| `transcribe-audio-v1` | `turns`: each turn of speech, word for word, with its speaker and times |
| `transcribe-video-v1` | `turns`, and `on_screen`: the text shown in the picture (titles, slides, burnt-in captions, signs), each time it appears |
| `transcribe-video-shots-v1` | the same, and `shots`: a short factual description of each shot, asked only with `--describe-shots` |

Speech is asked for verbatim, in its own language, never translated or
summarised; a speaker is named only where the recording names them, else
`Speaker 1`, `Speaker 2` in order of first speech. Text on the screen is
always asked for a video: it is the video's content as much as its speech.
A shot's description is the model's text, not the recording's, so it is off
by default.

Times are asked as `MM:SS.mmm` (`HH:MM:SS.mmm` past an hour), the format the
provider documents for its own timestamps.

## What comes back

The answer is read loudly. An answer that is not JSON, or not an object, is
refused whole: the conversion fails. Within it, each entry is checked, and
one that does not hold is dropped and counted in `doc:parseWarnings`
(`pageIndex` 0), and said on stderr:

| kind | an entry… |
| --- | --- |
| `InvalidEntry` | that is not an object with the fields the schema names, as text |
| `InvalidTime` | whose time does not parse (`MM:SS.mmm`, `HH:MM:SS`, plain seconds, `12.5s` and a comma decimal are read) |
| `EndBeforeStart` | that ends before it starts |
| `PastDuration` | that starts after the recording ends |
| `ClampedToDuration` | that ends past the recording's end: kept, cut at the end (2 s past it are taken as the model's rounding, not counted) |
| `EmptyText` | with no text |
| `EntryTooLong` | of more than 10,000 characters |
| `PastEntryLimit` | past the 15,000th: the answer is read to there |
| `NotAsked` | of a list that was not asked for (shots without `--describe-shots`, text on the screen of a recording with no picture) |
| `OverlappingSpeech` | a turn that starts before another speaker's has ended: **kept**, people talk over each other |

Then every kept entry is placed on **one timeline**, in time order:

- a turn is a paragraph with `doc:speaker`, `doc:startMs` and `doc:endMs`,
  its text `<speaker>: <words>`, made by the transcript reader's turn builder;
  a speaker label the model repeated at the head of the words is said once;
- text on the screen is a paragraph with its times and `doc:onScreen true`;
  the same text shown again within a second of its last showing is one entry;
- a shot is a `doc:Description` with its times (it describes no figure:
  no `doc:describes`).

At the same instant, a shot comes before the text on the screen, and that
before the speech. Every element is `provenance: "vlm"`. The reading is
recorded in [`doc:transcriptionReadings`](../formats/doco.md#transcription-readings):
the time it covers (the whole recording), the model, the prompt's name, and
what was sent (`mime`, bytes, and the duration, which the provider bills by).

## Limits

- **One inline request, 20 MB** in all, prompt and file together (Gemini,
  December 2026). Base64 makes the file a third larger, so a recording of
  about **15 MB** is the most that fits. A larger one is refused, naming the
  size: cut it into parts under the limit (not done by `fdoc` yet), or send it
  through the provider's file API. This library uploads nothing.
- **One hour** at most by default (`Options::with_max_duration_ms`): the
  answer is at most 65,536 tokens, about an hour of continuous speech.
- The answer is read to 8 MiB.

## Cost

Per the provider's documentation (December 2026): audio is about **32 tokens
a second** (115,200 an hour); video about **100 tokens a second** at the
default resolution and 1 frame a second, about **300** at high resolution,
its sound included. `fdoc` says the estimate, at the higher rate, on stderr
before it sends. The output is about as many tokens as the transcript has
words, plus the times. Check the provider's price per token for the model
configured.

## Without a model

There is no deterministic reading of a recording. Without `--mode vlm` and a
configured provider, or the model's answer given with `--tier-results DIR`
(the file `DIR/<stem>_media.json`, the JSON the model answers), the
conversion fails and says what to set. An e-mail's recording attachment is
converted with `--parse-attachments` only when a model reads it.

## As a library

```rust,ignore
use fluree_doc_media::{probe, read, Model, Options, Request};

struct MyModel;
impl Model for MyModel {
    fn name(&self) -> Option<&str> { Some("my-model") }
    fn answer(&self, media: &[u8], request: &Request) -> Result<String, String> {
        // Send `media` as `request.mime`, `request.prompt` and
        // `request.schema`; return the model's text.
        todo!()
    }
}

let bytes = std::fs::read("talk.mp3")?;
let info = probe(&bytes)?;                      // container, tracks, duration
let reading = read(&bytes, &Options::default(), &MyModel)?;
// reading.elements: the timeline; reading.notes: warnings, the reading
```

`fluree_doc_media::request` and `place` are the two halves of `read`, for a
caller that sends the request its own way.
