# Audio and video

```bash
fdoc convert talk.mp3 -f md                     # Gemini configured: `fdoc config gemini`
fdoc convert demo.mp4 -f doco --describe-shots
fdoc convert demo.mp4 -f md  --tier-results answers/   # answers/demo_media.json
fdoc convert talk.mp3 -f md  --transcribe whisper --whisper-model ggml-base.bin  # on this machine
```

A recording is read by **one call to a multimodal model**, which hears its
speech and sees its pictures, or, in a build with the `whisper` feature, its
speech is heard **on this machine by Whisper**, with nothing sent anywhere
([below](#whisper-on-this-machine)). The library reads the file's container to know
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
| AIFF, AIFF-C | `.aif` `.aiff` `.aifc` | PCM, by compression code | none: read, and refused, as Vertex AI lists no AIFF type; convert it to WAV or FLAC |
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
  of about **15 MB** is the most that fits. A larger one is refused, naming
  the size: cut it into parts under the limit (not done by `fdoc` yet), or
  send it through the provider's file API. A library caller whose endpoint
  takes more raises the limit (`Options::with_max_request_bytes`). This
  library uploads nothing.
- **One hour** of audio at most by default (`Options::with_max_duration_ms`):
  the answer is at most 65,536 tokens, about an hour of continuous speech.
- **45 minutes** of video at most by default
  (`Options::with_max_video_duration_ms`), the "maximum video length (with
  audio)" Vertex AI gives Gemini 2.5.
- The answer is read to 8 MiB.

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
provider configured, or with `--no-escalate`, it is heard by Whisper where
its model is set ([below](#whisper-on-this-machine)); else the conversion
fails and says what to set, unless the model's answer is given with
`--tier-results DIR` (the file `DIR/<stem>_media.json`, the JSON the model
answers). A run of
recordings alone builds on no OCR: `--tier-results` raises it to `vlm`
without asking for the OCR assets, which a run with any other document still
needs.

An e-mail's recording attachment is converted with `--parse-attachments`
by the same rules; where no model reads it, the message is converted and
the recording listed as not converted, with why.

## Whisper, on this machine

```bash
cargo build --release -p fluree-doc-cli --features whisper      # cmake and a C++ compiler
python3 -I tools/whisper-assets/fetch.py ~/assets/whisper --models base --vad
fdoc config set whisper.model ~/assets/whisper/ggml-base.bin    # or --whisper-model, FDOC_WHISPER_MODEL
fdoc convert talk.mp3 -f md --transcribe whisper
```

[Whisper](https://github.com/openai/whisper), OpenAI's speech recogniser,
run by [whisper.cpp](https://github.com/ggml-org/whisper.cpp) in the
process: the recording's sound is decoded, resampled to 16 kHz mono and
heard on the machine's CPU. Nothing leaves the machine, nothing is billed,
and the same file gives the same text on the same build, model and
settings. It is an
alternative to the model, not its equal: it hears **speech only**.

- **No speaker.** Whisper does not tell voices apart. A turn names nobody
  (no `doc:speaker`, no `Speaker 1:` in the Markdown or text), and turns are
  cut where the transcript reader's turn builder cuts a long monologue: at
  a pause, or at a sentence's end past its length, not where a voice
  changes.
- **No picture.** A video is heard from its sound track; its text on the
  screen and its shots are not read, `--describe-shots` does nothing, and
  its notes say so (`PictureNotRead` in `doc:parseWarnings`).
- **Numbers as digits**, punctuation and capitals Whisper's own: "at 9",
  "2030, 2040".
- Otherwise **the same document**: a turn is a `doco:Paragraph` with
  `doc:startMs` and `doc:endMs`, on one timeline, in the same DoCO,
  Markdown and text; its `provenance` is `asr`, its `evidence` `speech`. The
  reading is recorded in
  [`doc:transcriptionReadings`](../formats/doco.md#transcription-readings)
  with `engine: "whisper"`, the model file, the language heard, and what
  the engine was given (`audio/pcm`, its bytes and duration).

What each costs and gets right, measured against the model on the same
recordings, is in [speech engines](../design/speech-engines.md).

### Choosing it

| set | heard by |
| --- | --- |
| `--transcribe whisper` (or `FDOC_TRANSCRIBE=whisper`, or `transcribe = "whisper"` in the config) | Whisper; an error if this build has no `whisper` feature or no model is set |
| `--transcribe model` (or the variable, or the key) | the model, as without this engine |
| nothing, a provider configured (and no `--no-escalate`), or `--tier-results` | the model |
| nothing, no provider (or `--no-escalate`), `whisper.model` set | Whisper |
| nothing, neither | refused, saying what to set |

Whisper is never chosen over a configured model without being asked: the
model hears more. The flag wins over the variable, the variable over the
config. An e-mail's recording attachment (`--parse-attachments`) is heard by
the same rule.

| setting | |
| --- | --- |
| `--whisper-model FILE`, `FDOC_WHISPER_MODEL`, `whisper.model` | the ggml model, a file `fetch.py` fetches ([Whisper assets](https://github.com/fluree/fluree-doc-parse/tree/main/tools/whisper-assets)). Checked against the SHA-256 this build pins before it is loaded: a file of another hash is refused, whatever its name |
| `FDOC_WHISPER_VAD`, `whisper.vad` | the Silero voice activity detector (`fetch.py --vad`): only the stretches that hold speech are heard, which keeps Whisper from writing words into silence and music and makes times start where the speech does. Unset: the whole sound is heard |
| `--whisper-language CODE`, `FDOC_WHISPER_LANGUAGE`, `whisper.language` | the language spoken, an ISO 639-1 code (`en`, `fr`); `auto` (the default) detects it from the first 30 seconds. A code given is taken as it is, not checked against the sound, and is the language the reading records: a wrong one makes more words wrong. A `.en` model hears English only |
| `whisper.threads` | the threads whisper.cpp uses (default the cores, at most 8). On a machine shared with other work, fewer: whisper.cpp's threads wait on each other spinning, so a busy machine slows it far more than its share |
| `whisper.beam_size` | the beams searched, 1 (greedy) to 16 (default 5) |
| `whisper.max_minutes` | the longest recording heard (default 240) |

### What it decodes

The sound is decoded by [symphonia](https://github.com/pdeljanov/Symphonia)
(MPL-2.0, used unmodified) and resampled by
[rubato](https://github.com/HEnquist/rubato) (MIT or Apache-2.0), every
channel mixed into one (the bass channel left out, the centre counted twice).

| | heard |
| --- | --- |
| containers | WAV, AIFF, CAF, MP3 and other MPEG audio, ADTS AAC, FLAC, Ogg, MP4/M4A/MOV/3GP, Matroska/WebM |
| codecs | PCM (integer, float, A-law, µ-law), ADPCM, MP1, MP2, MP3, AAC-LC in one or two channels, ALAC, FLAC, Vorbis |
| **not** decoded | **Opus** (symphonia has no Opus decoder: most WebM and `.opus` files), HE-AAC and 5.1 AAC, AC-3, E-AC-3, DTS, WMA; the AVI, MPEG transport and program stream, FLV and ASF containers |

A recording it cannot decode is refused before anything is heard, naming
the codec or container, with what to do: convert its sound
(`ffmpeg -i IN -vn -c:a flac OUT.flac`), or have it read by the model,
which takes all of them. Packets that do not decode are skipped and
counted (`UndecodedPackets`); a file cut short is heard to where it ends
(`CutShort`); stretches Whisper itself marks as no speech (`[BLANK_AUDIO]`,
`(music)`, a word written over silence) are dropped and counted
(`NonSpeech`).

### Memory and time

- **Memory is bounded by a window, not by the recording.** The sound is
  decoded and heard ten minutes at a time (38 MB of samples); an hour,
  decoded whole, would be 230 MB. A window's last sentence, cut by the
  window's end, is heard again whole at the start of the next. Beside the
  window, the process holds the file read, the model (78 MB tiny, 148 MB
  base, 488 MB small) and whisper.cpp's state: in all about 280 MiB with
  tiny, 410 MiB with base and 920 MiB with small for a recording of a few
  minutes, and 572 MiB for an hour with base, the file held and the
  window added ([speech engines](../design/speech-engines.md)). **The file
  itself is held whole**: a 1.42 GiB WAV peaked at 1.8 GiB with tiny, one
  of 1.70 GiB was killed under a 2 GB limit, so a recording must fit in
  memory beside the model. Medium takes 2.3 GiB and large-v3-turbo 2.1
  GiB for a few minutes of sound.
- **Time grows with the sound heard**, so it is bounded by
  `whisper.max_minutes` (four hours by default): a recording whose
  container states more is refused before it is decoded, and one that
  decodes past it (a container that understates) is stopped there. Sound
  that is not speech can take Whisper several times longer than speech
  (it retries a stretch it cannot read at higher temperatures): the
  detector (`whisper.vad`) keeps it from hearing it at all.
- One recording is heard at a time per process; `--jobs` runs other
  documents beside it, not a second hearing. A recording waiting its turn
  holds its file and one window decoded, so a batch of many long
  recordings with many jobs takes a window's 38 MB per job beside the
  model.

**On AWS Lambda** (900 seconds, up to 10 GB of memory, but 2 GB is common):
tiny, base and small fit in 2 GB, medium and large-v3-turbo do not. In a
cgroup of 2 GB standing in for a function (not run on Lambda), 15 minutes
of speech took tiny 52 s and base 113 s on one CPU, and base 58 s and small
155 s on two ([measured](../design/speech-engines.md#a-lambdas-share-and-a-file-of-gigabytes)).
Lambda
gives a 2 GB function about one vCPU, and a 10 GB one six, so a function
should set `whisper.threads` to the vCPUs it has and `whisper.max_minutes`
to what it can hear in 900 seconds at that speed (at most two hours with
base on one vCPU, reckoned from those 15 minutes), keeping a margin for sound that is not speech, rather than
the four-hour default; past it, the
standalone server, with its cores, is the place for long recordings, or the
model. The whisper.cpp in the build is compiled for the CPU it was built on
(`GGML_NATIVE`), so a binary built for Lambda should be built with
`GGML_NATIVE=OFF` (portable, slower) or on the instance type it runs on.

### Building it

The `whisper` feature is off by default: it builds whisper.cpp 1.8.3 from
the source `whisper-rs-sys` vendors, which needs **cmake**, a C++ compiler
and libclang (for bindgen). It adds 4.6 MB to `fdoc` (31.0 MB to 35.6 MB,
release, symbols stripped) and some 25 seconds to a clean release build
on twelve cores (45 for a debug one: whisper.cpp is optimised either way).
No model is built in: models are fetched by `tools/whisper-assets/fetch.py`
and loaded at run time, as the OCR models are, and never committed.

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

A local engine is anything implementing `fluree_doc_speech::SpeechEngine`
(it hears 16 kHz mono samples into timed segments); with the `decode`
feature `fluree_doc_media::hear::hear(&bytes, &options, &engine)` decodes,
windows, hears and places, and `hear::place_heard` places a transcript a
caller made its own way. Whisper is `fluree_doc_speech::whisper::WhisperEngine`
(feature `whisper`).

[g-audio]: https://ai.google.dev/gemini-api/docs/audio
[g-video]: https://ai.google.dev/gemini-api/docs/video-understanding
[vx-audio]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/audio-understanding
[vx-video]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/video-understanding
[vx-flash]: https://cloud.google.com/vertex-ai/generative-ai/docs/models/gemini/2-5-flash
[vx-schema]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/control-generated-output
