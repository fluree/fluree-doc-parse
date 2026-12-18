# Audio and video

```bash
fdoc convert talk.mp3 -f md                     # Gemini configured: `fdoc config gemini`
fdoc convert demo.mp4 -f doco --describe-shots
fdoc convert demo.mp4 -f md  --tier-results answers/   # answers/demo_media.json
fdoc convert lecture.mp4 -f doco --split        # read in parts, frames kept at its cuts
```

A recording is read by **one call to a multimodal model**, which hears its
speech and sees its pictures, or, past what one call takes, [in
parts](#read-in-parts). The library reads the file's container to know
what it holds, writes the request, and places the answer; it makes no network
call and decodes no sample. `fdoc` sends the request to the configured
provider (Gemini, on Vertex AI or the Gemini API: [`fdoc config
gemini`](../cli/config.md)), in any mode: there is no other reading of a
recording to fall back on. Both services are sent the same request, and the
limits below hold for both.

## Formats

Recognised by their **content first**, then by the file name, then by the
declared media type, as every input is: a `.mp4` that is a WebP image is an
image, a WAV named `notes.txt` is a recording.

| container | extensions | codecs named | declared to the model as |
| --- | --- | --- | --- |
| WAV, RF64, BW64 | `.wav` `.wave` | PCM, IEEE float, A-law, µ-law, ADPCM, MP3 and others by format tag, extensible | `audio/wav` |
| AIFF, AIFF-C | `.aif` `.aiff` `.aifc` | PCM, by compression code | `audio/wav`: Vertex AI lists no AIFF type, so uncompressed PCM (`NONE`, `twos`, `sowt`, `raw `, `in24`, `in32`, `fl32`, `fl64`) is rewrapped as WAV without decoding (big-endian samples byte-swapped); an AIFF-C of a real codec (µ-law, IMA ADPCM…) is refused, saying which |
| MPEG audio | `.mp3` `.mp2` | MP3, MP2, MP1 | `audio/mp3`, `audio/mpeg` |
| ADTS | `.aac` | AAC | `audio/x-aac` |
| FLAC | `.flac` | FLAC | `audio/flac` |
| Ogg | `.ogg` `.oga` `.opus` `.ogv` | Opus, Vorbis, FLAC, Speex; Theora, VP8 | `audio/ogg` (Ogg video is refused: the provider takes none) |
| ISO base media (MP4, M4A, QuickTime, 3GP) | `.mp4` `.m4a` `.m4b` `.m4v` `.mov` `.qt` `.3gp` `.3g2` | H.264, H.265, AV1, VP9, MPEG-4, ProRes…; AAC, ALAC, Opus, MP3, AC-3… (encrypted tracks by their original format) | `video/mp4`, `audio/m4a`, `video/quicktime`, `video/3gpp` |
| Matroska, WebM | `.mkv` `.mka` `.webm` `.weba` | by `CodecID` | `video/webm`, `audio/webm` |
| AVI | `.avi` | by FourCC and format tag | `video/avi` |
| MPEG transport and program streams | `.m2ts` `.mts` `.mpg` `.mpeg` `.vob` | by stream type | `video/mpeg` |
| FLV | `.flv` | H.264, H.263, VP6, HEVC, AV1; AAC, MP3, Speex… | `video/x-flv` |
| ASF (WMA, WMV) | `.wma` `.wmv` `.asf` | WMA, WMV and others | `video/wmv` |

`.ts` is not taken by its name, which names TypeScript as often: a transport
stream is recognised by its content, five packets in sync. An image held in
an ISO base media file (HEIF, AVIF, a camera's raw) or a RIFF file (WebP) is
not a recording. Frames with no container (MP3, ADTS) are taken when one is
followed by another, or an ID3 tag opens the file: a single frame alone is
not, nor a UTF-16 text whose byte-order mark reads as a frame header; a FLAC
file opens with its stream information.

The types declared are those Vertex AI lists for Gemini 2.5 ([audio
understanding][vx-audio], [video understanding][vx-video], checked
2026-12-18): audio `x-aac`, `flac`, `mp3`, `m4a`, `mpeg`, `mpga`, `mp4`,
`ogg`, `pcm`, `wav`, `webm`; video `x-flv`, `quicktime`, `mpeg`, `mpegs`,
`mpg`, `mp4`, `webm`, `wmv`, `3gpp`, and `avi` in its request reference only.
The Gemini API lists `aac`, `aiff` and `opus` besides ([audio][g-audio]),
which Vertex does not.

The container is read for its **duration, tracks and codecs** only, every
length checked against the bytes held, nothing allocated from a size the
file declares. A file whose duration cannot be read (a stream cut before its
end, a live WebM with no timestamps), or is stated as zero, is refused,
because the request says how long the recording is and every time the answer
gives is checked against it. A chained Ogg file (one recording after another)
lasts as long as its links together; a fragmented MP4 whose fragments state
no start is timed by its fragments one after the other.

## What is sent

The whole file, base64-encoded, as one inline part, then the prompt, with a
JSON schema the answer must follow: `responseMimeType: application/json` and
`responseSchema`, the OpenAPI subset Vertex AI's [structured
output][vx-schema] documents, `propertyOrdering` included so the times come
before the text (checked 2026-12-18; Vertex's API reference now marks both
fields deprecated in favour of a `responseFormat` its guide does not yet
document for Gemini 2.5).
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

The answer is read loudly. An answer that is not JSON (a number past what a float holds is
not), not an object, or states a list twice, is refused whole: the
conversion fails. Within it, each entry is checked, and
one that does not hold is dropped and counted in `doc:parseWarnings`
(`pageIndex` 0), and said on stderr:

| kind | an entry… |
| --- | --- |
| `InvalidEntry` | that is not an object with the fields the schema names, as text |
| `InvalidTime` | whose time does not parse (`MM:SS.mmm`, `HH:MM:SS`, plain seconds, `12.5s` and a comma decimal are read) |
| `EndBeforeStart` | that ends before it starts |
| `PastDuration` | that starts after the recording ends |
| `ClampedToDuration` | that ends past the recording's end: kept, cut at the end (2 s past it are taken as the model's rounding, cut and not counted) |
| `EmptyText` | with no text |
| `EntryTooLong` | of more than 10,000 characters |
| `PastEntryLimit` | past the 15,000th: the answer is read to there |
| `NotAsked` | of a list that was not asked for (shots without `--describe-shots`, text on the screen of a recording with no picture) |
| `RepeatedKey` | that states one of its fields twice: which the model meant cannot be told |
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

- **One inline request, 20 MB** in all, prompt and file together, by
  default. The provider's pages disagree, and this is the one limit every
  endpoint documents (checked 2026-12-18): the Gemini API's [audio
  page][g-audio] says "Maximum request size is 20 MB total (including prompts
  and all files)", its [video page][g-video] "under 20MB total request size"
  beside a table giving inline data "< 100MB"; Vertex AI's [Gemini 2.5
  Flash][vx-flash] page gives a "Maximum inline part size" of 256 MB and an
  input of 500 MiB compressed, and its [video page][vx-video] says that
  non-migrated Gemini 2.5 endpoints "enforce legacy file size" limits, which
  it does not state. Base64 makes the file a third larger, so a recording
  of about **15 MB** is the most that fits. A larger one is [read in
  parts](#read-in-parts) by `fdoc`, or refused with `--no-split`. A library
  caller whose endpoint takes more raises the limit
  (`Options::with_max_request_bytes`). This library uploads nothing.
- **One hour** of audio at most by default (`Options::with_max_duration_ms`):
  the answer is at most 65,536 tokens, about an hour of continuous speech.
- **45 minutes** of video at most by default
  (`Options::with_max_video_duration_ms`), the "maximum video length (with
  audio)" Vertex AI gives Gemini 2.5.
- The answer is read to 8 MiB.
- Read in parts: **four hours** at most (`SplitOptions::with_max_duration_ms`),
  in 64 parts at most; each part is bounded as one recording sent whole is.

## Read in parts

A recording past one request (its size or its duration) is read in parts by
`fdoc convert` on its own; `--split` reads one that fits the same way, for a
video's frames, and `--no-split` refuses it instead. The library's
`fluree_doc_media::split` does the cutting, with no network call and **no
decoding of the sound**:

| codec of the sound | separated as | how |
| --- | --- | --- |
| AAC (MP4, MOV, 3GP, Matroska, FLV, AVI, transport stream) | ADTS (`audio/x-aac`) | each packet given its 7-byte ADTS header from the track's AudioSpecificConfig (AAC Main, LC, SSR, LTP; HE-AAC by its core) |
| MP3, MP2 | their frames (`audio/mp3`, `audio/mpeg`) | the frames copied as they are |
| Opus | Ogg (`audio/ogg`) | OpusHead from the track, a comment header, pages of a quarter second, granules from each packet's table of contents |
| Vorbis | Ogg | the track's three headers, granules from the packets' times |
| FLAC | FLAC | `fLaC`, the track's metadata blocks, the frames |
| PCM (WAV, AVI, MOV, AIFF; big- or little-endian, 8 to 32 bits, float) | WAV (`audio/wav`) | a RIFF header, big-endian samples byte-swapped, signed 8-bit made unsigned |
| AC-3, E-AC-3, DTS, WMA, ALAC, AMR… | not separated | no provider takes them, and making them a format one takes means decoding them, which this crate does not do; the reading says so |

A file of sound alone (WAV, MP3, ADTS, FLAC, Ogg) is cut as it is. The sound
is cut **at frame or page boundaries** (an MP3 or ADTS frame, a FLAC frame
found by its header's checksum, a tenth of a second of WAV, an Ogg page
that opens a packet) into parts each under the request limit, its base64,
prompt and schema counted, and under the longest recording sent whole. Each
part is a file of its own, read back with this crate's own probe; it carries
its **offset** in the whole. A FLAC part states its own sample count; an
Opus part after the first plays from its first sample (pre-skip 0).

The answers are put back on **one timeline**: what the model times in a part
is shifted by the part's offset, and speech is grouped into turns once over
all the parts, so a turn a part's end cut is **joined** to the next part's
first when the same speaker goes on within the pause a turn allows. A part
the model gives no reading of is said on stderr, counted as `PartNotRead`
in `doc:parseWarnings` and left out; turns are not joined across it, as its
speech is missing. With no part read, the conversion fails. Each part read
is one `doc:transcriptionReadings` record, timed over its span. Unnamed
speakers (`Speaker 2`) are each part's own: a model hears one part at a
time, and the same label in two parts need not be the same person.

With `--tier-results DIR`, part `k` (from 1) is answered by
`DIR/<stem>_media_<k>.json`, and the frames by `DIR/<stem>_m<n>.json` as a
document's pictures are. Without it, the configured model is called once a
part, each call said on stderr before it is made.

### Frames

A video's frames are chosen among its **keyframes**, which its container
lists without anything being decoded: MP4's sync samples (`stss`, and the
flags of its fragments), Matroska's keyframe flag (a `SimpleBlock`'s, or a
`BlockGroup` with no reference), AVI's `idx1` flags (or the frame's own
header with no index), FLV's frame type. Encoders place a keyframe at each
cut they detect and at a fixed interval, so the keyframes are where shots
change, and a few more. Each candidate is decoded alone, shrunk at once to
**768 pixels** on its long side, and compared with the last frame kept by
the mean difference of their colours over a 32 × 18 grid:

- kept at a **distance of 0.20 or more** (a new shot). Measured on generated
  clips of four shots (`tests/fixtures/cuts*`), in VP8, AV1 and H.264: cuts
  0.38 to 0.53, keyframes within a shot 0.00 to 0.15;
- **at most one every 5 s**: a candidate sooner after the last kept is not
  decoded;
- **at least one every 60 s**: with no new shot for a minute, the last
  candidate before the minute is kept; where keyframes are further apart
  than a minute, the frame at the minute is decoded from the keyframe
  before it, up to 3,600 frames on, with a decoder that reads frames
  between keyframes (AV1, H.264); with VP8's, which reads keyframes alone,
  the gap stays and is said;
- **120 frames** at most, **20,000 decoded** at most, and **40 billion
  pixels decoded** at most (20,000 frames of 1080p: a file listing an 8K
  keyframe many times costs no more than a long ordinary video): past any,
  the rest of the video is not looked at, and stderr says from when.

One decoded frame is held at a time, and the one candidate waiting for the
minute; each frame kept is encoded as a JPEG at once. A frame header stating
more than 36 million pixels is not decoded.

What a measure of this kind does not see is a still picture changing in
part: a slide whose text is replaced on the same ground measures 0.01, as
much as an encoder's noise, and is caught by the minute's floor, not as a
cut.

Each frame kept is a `doco:Figure` (`figure-0-<n>`) with `doc:startMs` and
`doc:endMs` (until the next frame kept, or the video's end), placed on the
timeline with the text on the screen. It is read as a document's placed
pictures are: OCR, or the model under the rules of [images](images.md);
what it shows follows its figure, at its time, marked `doc:onScreen`. A
frame's description is not asked for on this path yet.

| video codec | frames | Cargo feature | decoder, licence |
| --- | --- | --- | --- |
| VP8 | keyframes | `vp8`, on by default | `image-webp`'s, pure Rust, MIT or Apache-2.0 |
| AV1 | keyframes and frames between | `av1`, off | `rav1d`, pure Rust built without its assembly, BSD-2-Clause; called through its C interface, the `unsafe` in one module |
| H.264 | keyframes and frames between | `h264`, **off** | OpenH264 compiled from source by the `openh264` crate, BSD-2-Clause code: see below |
| VP9, HEVC, MPEG-2, MPEG-4 Part 2, H.263, WMV, ProRes… | none | — | no decoder of them in pure Rust under a permissive licence; the sound is still separated, and the reading says why there are no frames |

Frames are read from MP4, MOV, 3GP, Matroska, WebM, AVI and FLV, whose
keyframes are indexed or flagged; not from MPEG transport or program
streams, whose pictures are not listed here (their sound is).

**H.264 and patents.** H.264 is covered by patents licensed through a pool
(Via LA), with royalties past 100,000 units a year. Cisco pays them for its
own OpenH264 binary only, downloaded from Cisco onto an end user's device:
not for a build from source, which is what the `openh264` crate makes by
default, and not for use on a server. So `h264` is off, and **a product that
enables it takes on H.264's patent licensing itself**. Without it an H.264
video's sound is still separated and read in parts, and a video that fits
one request is still sent whole, the provider decoding it.

## Cost

Per the provider's documentation (checked 2026-12-18): audio is about **32
tokens a second** (115,200 an hour; the Gemini API's [audio page][g-audio]),
Vertex AI giving its newest models 25. Video is sampled at 1 frame a second:
Vertex AI tokenises a frame at 258 tokens at the default resolution for
models before Gemini 3 (66 at low; 70 for Gemini 3 and later, 280 at high),
plus the sound ([video understanding][vx-video]); the Gemini API's [video
page][g-video] says about 100 tokens a second at low resolution and 300 at
high. `fdoc` says the estimate, at **300 a second** for a video, on stderr
before it sends. The output is about as many tokens as the transcript has
words, plus the times. Check the provider's price per token for the model
configured.

## Without a model

There is no deterministic reading of a recording, so the configured model
is called for it **in any mode**, `deterministic` included, without `--mode
vlm`: a recording is never read short, only read or refused. Without a
provider configured, or with `--no-escalate`, the conversion fails and says
what to set, unless the model's answer is given with `--tier-results DIR`
(the file `DIR/<stem>_media.json`, the JSON the model answers). A run of
recordings alone builds on no OCR: `--tier-results` raises it to `vlm`
without asking for the OCR assets, which a run with any other document still
needs. Where the assets are set up (`--models`, `FDOC_OCR_MODELS` or
`ocr.models`), the engine is there for the frames a split keeps, in mode
`ocr` or `vlm`, and opened only if one is read.

An e-mail's recording attachment is converted with `--parse-attachments`
by the same rules; where no model reads it, the message is converted and
the recording listed as not converted, with why.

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
caller that sends the request its own way. `sendable` gives the bytes to
send (an AIFF rewrapped as WAV) and what they are.

In parts:

```rust,ignore
use fluree_doc_media::{read_split, split, SplitOptions};

let (reading, cut) = read_split(&bytes, &SplitOptions::default(), &MyModel)?;
// cut.parts: the sound's parts, each with offset_ms; cut.frames: the JPEGs
// kept, each at time_ms. cut.media() names them as placed pictures, and
// cut.frame_bytes(part) gives one's bytes, to read as a document's pictures;
// time_frame_readings then puts what was read at each frame's time.
```

[g-audio]: https://ai.google.dev/gemini-api/docs/audio
[g-video]: https://ai.google.dev/gemini-api/docs/video-understanding
[vx-audio]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/audio-understanding
[vx-video]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/video-understanding
[vx-flash]: https://cloud.google.com/vertex-ai/generative-ai/docs/models/gemini/2-5-flash
[vx-schema]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/control-generated-output
