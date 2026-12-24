# Audio and video

```bash
fdoc convert talk.mp3 --mode vlm -f md          # Gemini configured: `fdoc config gemini`
fdoc convert demo.mp4 --mode vlm -f doco --describe-shots
fdoc convert demo.mp4 -f md  --tier-results answers/   # answers/demo_media.json
fdoc convert lecture.mp4 -f doco --split        # cut at its keyframes, each segment sent whole
fdoc convert lecture.mp4 -f doco --split=frames # its sound in parts, its frames read as pictures
fdoc convert talk.mp3 -f md  --transcribe whisper --whisper-model ggml-small-q8_0.bin  # on this machine
fdoc convert film.mkv -f md                     # its English subtitle track: no model call
fdoc convert talk.mp4 --subtitles talk.vtt      # the speech from this file
fdoc convert demo.mp4 --on-screen               # speech from subtitles, and the text on the screen
fdoc convert demo.mp4 --transcribe whisper --on-screen --mode ocr  # speech and picture, on this machine
fdoc convert dubbed.mkv --audio-language fr     # its French sound track, and its French subtitles
```

A recording is read by **one call to a multimodal model**, which hears its
speech and sees its pictures, or, past what one call takes inline,
[uploaded or in parts](#past-one-request); or, in a build with the `whisper`
feature, its speech is heard **on this machine by Whisper**, and, asked for
with `--on-screen`, the text a video shows read by OCR, with nothing sent anywhere
([below](#whisper-on-this-machine)). The library reads the file's container to know
what it holds, writes the request, and places the answer; it makes no network
call. What has to be decoded (a video's frames, a sound no model takes, all
that Whisper hears) is decoded by [an ffmpeg you install](#ffmpeg); nothing else needs it. `fdoc` sends the request to the configured
provider (Gemini, on Vertex AI or the Gemini API: [`fdoc config
gemini`](../cli/config.md)) in [mode](../getting-started/modes.md) `vlm`
alone: the other modes send nothing, and there is no other reading of a
recording to fall back on, so they refuse it. `fdoc config gemini` writes
`mode = "vlm"`, which spares the flag. Both services are sent the same
request, and the limits below hold for both. A recording whose
[subtitles](#subtitles) say what is spoken is read from them instead, in any
mode, with no call.

## Formats

Recognised by their **content first**, then by the file name, then by the
declared media type, as every input is: a `.mp4` that is a WebP image is an
image, a WAV named `notes.txt` is a recording.

| container | extensions | codecs named | declared to the model as |
| --- | --- | --- | --- |
| WAV, RF64, BW64 | `.wav` `.wave` | PCM, IEEE float, A-law, µ-law, ADPCM, MP3 and others by format tag, extensible | `audio/wav` |
| AIFF, AIFF-C | `.aif` `.aiff` `.aifc` | PCM, by compression code | `audio/wav`: Vertex AI lists no AIFF type, so uncompressed PCM (`NONE`, `twos`, `sowt`, `raw `, `in24`, `in32`, `fl32`, `fl64`) is rewrapped as WAV without decoding (big-endian samples byte-swapped); an AIFF-C of a real codec (µ-law, IMA ADPCM…) is [decoded](#read-in-parts) |
| MPEG audio | `.mp3` `.mp2` | MP3, MP2, MP1 | `audio/mp3`, `audio/mpeg` |
| ADTS | `.aac` | AAC | `audio/x-aac` |
| FLAC | `.flac` | FLAC | `audio/flac` |
| Ogg | `.ogg` `.oga` `.opus` `.ogv` | Opus, Vorbis, FLAC, Speex; Theora, VP8 | `audio/ogg` (the provider takes no Ogg video: its sound is [decoded](#read-in-parts), its frames read apart) |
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

A file cut short, as a download that stopped is, is read for what it holds.
Where it is an MP4, Matroska, AVI, MP3 or FLAC file that states a second or
more than is there, `fdoc` says so on stderr, with both lengths, the second to
where the first of an MP4's tracks stops. The other
containers state no more than they hold, and nothing tells that they were
longer.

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
  of about **15 MB** is the most that fits. A larger one is [uploaded or
  read in parts](#past-one-request) by `fdoc`, or refused with
  `--no-split`. A library caller whose endpoint takes more raises the limit
  (`Options::with_max_request_bytes`). The library uploads nothing; `fdoc`
  uploads through the Gemini API's Files API only.
- **One hour** of audio at most by default (`Options::with_max_duration_ms`):
  the answer is at most 65,536 tokens, about an hour of continuous speech.
- **45 minutes** of video at most by default
  (`Options::with_max_video_duration_ms`), the "maximum video length (with
  audio)" Vertex AI gives Gemini 2.5.
- The answer is read to 8 MiB.
- Read in parts: **four hours** at most (`SplitOptions::with_max_duration_ms`),
  in 64 parts at most; each part is bounded as one recording sent whole is.

## Past one request

A recording past what one request takes inline is read, by `fdoc convert`
on its own, the first of these ways that applies:

1. **Uploaded** through the [Files API](#uploaded), when the provider is
   the Gemini API (an API key), the file is 2 GB at most, its duration
   within what one request reads (45 minutes of video, an hour of audio),
   and `--no-upload` is not given. One call, as if sent inline.
2. **In segments** (`fluree_doc_media::segment`), a video: cut [at its
   keyframes](#segments) into videos of its own, each read whole.
3. **In parts** (`fluree_doc_media::split`): its [sound](#read-in-parts)
   cut into parts, and its [frames](#frames), decoded by ffmpeg.

A video that cannot be cut into segments (below) is said why on stderr and
read the next way. `--split` asks for segments even of a recording that
fits one request, `--split=frames` for its sound and frames;
`--max-part-seconds N` bounds each part or segment shorter; `--no-split`
refuses a recording past one request instead. On Vertex AI there is no
Files API: a file is sent inline or from Cloud Storage, which `fdoc` does
not write to, so a recording past one request is read in segments or parts.

### Uploaded

With the Gemini API ([Files API][g-files], [file input methods][g-input],
checked 2026-12-18), `fdoc` uploads the recording by the resumable protocol
(`POST /upload/v1beta/files`, `X-Goog-Upload-Protocol: resumable`, a start
then one `upload, finalize`), waits, polling every 5 seconds for at most 15
minutes, until the file is `ACTIVE`, reads
it with a `fileData` part (`fileUri`, `mimeType`) in place of the inline
data, and deletes it (`DELETE /v1beta/files/{name}`) whatever came of it: read
or not, ended `FAILED`, never `ACTIVE`, its state not answered, or `fdoc`
interrupted (Ctrl-C, `SIGTERM` or `SIGHUP`). It then exits with status 130,
within 10 seconds where the network is down; a second Ctrl-C ends it at
once, and the files stay. A signal it was started to ignore, as `nohup` has
it ignore the end of its terminal, stays ignored. A file still being sent
when it is interrupted has no name yet, and cannot be deleted.
A file is 2 GB at most, a project holds 20 GB, and a file left behind is
deleted by the provider after 48 hours: a deletion that fails is said on
stderr, and so is an upload whose answer was lost, sent again, which may have
left a file whose name was never learnt. A killed `fdoc` (`SIGKILL`, a power
cut) deletes nothing. The key is sent in the `x-goog-api-key` header, as for every call,
never in a URL, to Google's addresses alone, and never written out. The upload is said on stderr before
it starts, with the estimate of what it costs: what is billed is the call's
tokens, as inline; the storage is free. With `--tier-results DIR`, where
the configuration would upload, the one answer is `DIR/<stem>_media.json`,
as for a recording sent inline.

### Segments

A video is cut **at its keyframes** into videos each under the request
limit and the longest video sent whole, and each segment is read as a
recording sent whole is: picture and sound together, by one call. Nothing
is decoded: the packets are copied and the container written anew around
them, so a segment needs no decoder of its codec, in this crate or any
other, and the model sees every frame it would see of the whole, turned as
the original says to show it (a phone held upright). Where the video was
encoded with open groups of pictures (H.264, HEVC, MPEG-2 or MPEG-4), the two
or three pictures shown just before a cut's keyframe and decoded after it, a
tenth of a second, are not shown. Each
segment starts at a keyframe, the sound cut at the same instant, and
carries its **offset**: the answers are put back on one timeline as parts'
are (below), the text on the screen and a turn cut at a segment's start
joined to the one before when it is the same text or the same speaker's,
and a word both segments heard at the cut said once. The segments are made
as even as the keyframes allow.

| container in | codecs | segments written as |
| --- | --- | --- |
| MP4, MOV, 3GP (also fragmented) | any | the same container: one `moov` (sample tables rebuilt, `stsd` copied, composition offsets kept for B-frames, an edit list where the first frame shown is not the first decoded), one `mdat` |
| Matroska, WebM | VP8, VP9, AV1 with Opus, Vorbis or none | WebM, the track entries copied |
| Matroska | H.264, HEVC, AV1 with AAC, MP3, Opus or none | MP4 (`avcC`, `hvcC`, `av1C`, `esds`, `dOps` from the codec private data) |
| AVI | H.264 with AAC, MP3 or none | MP4, the H.264 rewritten from Annex B to length-prefixed |
| AVI | any other | AVI (`strh`/`strf` copied, an `idx1` written, dropped frames kept as empty chunks so the clock holds) |
| FLV | H.264 with AAC, MP3 or none | MP4 |
| MPEG transport stream | H.264, HEVC, MPEG-2 video | transport stream (`video/mpeg`): its PAT and PMT, then its packets from a keyframe found by the random-access indicator or the picture's own header |

Not cut, and said why: an MPEG **program stream** and **ASF/WMV** (their
packets are not read here), a track that is **encrypted**, a codec
pairing the written container does not carry (VP9 with AAC in Matroska,
an FLV of Sorenson H.263 or VP6), an MP4 whose edit list cuts a track in
several pieces, and keyframes **further apart** than one
segment holds (its size or its duration): a stretch from one keyframe to
the next is never cut. Each segment is bounded: 64 segments at most, each
written within its bound or refused.

Measured on a 12-minute public-domain video (640 × 360 H.264, 73 MB, a
keyframe every 5 s or so), read by `gemini-3-flash-preview`:

| way | calls | prompt tokens | answer tokens | wall time | words matching a reference transcript | turns timed | on-screen texts |
| --- | --- | --- | --- | --- | --- | --- | --- |
| uploaded, one call | 1 | 66,440 | 14,059 | 85 s | 95 % | within 1 s | 52, of which 8 name captions said again where none was shown |
| 6 segments of about 2 minutes | 6 | 68,342 | 21,731 | 99 s | 97 % | within 1 s | 48, every name caption checked shown |
| `--split=frames`, its sound in one part | 1 sound + 9 frames | 31,322 | 6,350 | 36 s | 95 % | up to 104 s early | 48, from OCR and the model on 46 frames |
| `--split=frames`, parts of a minute, 116 frames, on 2026-12-18 | 13 sound + 19 frames | 48,528 | 14,288, and 7,108 of thinking | 122 s | 97 % | within 1.3 s | 141, from OCR and the model |

That last run sent the model some frames in which OCR had found no word. Since
2026-12-19 it is [not sent them](#frames): fewer calls, not measured again.

Speakers in the segments were named from the captions shown with them;
uploaded whole, the same people were nine unnamed speakers. The sound read
whole as 12 minutes timed its turns ever earlier toward the end: the model's
own times drift on a long sound, so a video's sound read apart from its
frames is cut into parts of a minute ([measured](../design/ffmpeg.md#keeping-times-near-the-frames)).

### Read in parts

A recording's sound is cut into parts by `fluree_doc_media::split`, with no
network call, and **not decoded** where its codec is one a model takes:

| codec of the sound | separated as | how |
| --- | --- | --- |
| AAC (MP4, MOV, 3GP, Matroska, FLV, AVI, transport stream) | ADTS (`audio/x-aac`) | each packet given its 7-byte ADTS header from the track's AudioSpecificConfig (AAC Main, LC, SSR, LTP; HE-AAC by its core) |
| MP3, MP2 | their frames (`audio/mp3`, `audio/mpeg`) | the frames copied as they are |
| Opus | Ogg (`audio/ogg`) | OpusHead from the track, a comment header, pages of a quarter second, granules from each packet's table of contents |
| Vorbis | Ogg | the track's three headers, granules from the packets' times |
| FLAC | FLAC | `fLaC`, the track's metadata blocks, the frames |
| PCM (WAV, AVI, MOV, AIFF; big- or little-endian, 8 to 32 bits, float) | WAV (`audio/wav`) | a RIFF header, big-endian samples byte-swapped, signed 8-bit made unsigned |
| AC-3, E-AC-3, DTS, WMA, ALAC, AMR… and any sound whose packets are not read here (ASF) | FLAC, 16 kHz mono | decoded by [ffmpeg](#ffmpeg): no provider takes them. Without it the sound is not read, and the reading says so |

A file of sound alone (WAV, MP3, ADTS, FLAC, Ogg) is cut as it is. A FLAC or Speex
sound in Ogg and an MP3 in WAV are decoded by ffmpeg too. The sound
is cut **at frame or page boundaries** (an MP3 or ADTS frame, a FLAC frame
found by its header's checksum, a tenth of a second of WAV, an Ogg page
that opens a packet) into parts each under the request limit, its base64,
prompt and schema counted, and under the longest recording sent whole. A video's sound, read beside its
frames, is cut into even parts of about **a minute**, so that the times a
model gives stay near the frames they go with; a recording of sound alone
keeps long parts, its unnamed speakers being numbered afresh in each
(`--max-part-seconds 60` asks for short ones). Each
part is a file of its own, read back with this crate's own probe; it carries
its **offset** in the whole. A FLAC part states its own sample count; an
Opus part after the first plays from its first sample (pre-skip 0).

What an MP4's **edit list** cuts out, at either end or in the middle, is not
sent, and what follows a cut is timed as it plays. A sound the list plays
twice or out of order is decoded by ffmpeg.

The answers are put back on **one timeline**: what the model times in a part
is shifted by the part's offset, and speech is grouped into turns once over
all the parts, so a turn a part's end cut is **joined** to the next part's
first when the same speaker goes on within the pause a turn allows. A speaker
with a number for a name must also speak through the cut, the speech running
up to it and on from it or the same word heard on both sides. A part
the model gives no reading of is left out, and said on stderr and in
`doc:parseWarnings` with the stretch it held (`PartNotRead`, its `time`); turns are not joined across it, as its
speech is missing. With no part read, the conversion fails. Each part read
is one `doc:transcriptionReadings` record, timed over its span. Unnamed
speakers (`Speaker 2`) are each part's own: a model hears one part at a
time, and the same label in two parts need not be the same person. A
segment's names are those the recording shows or says, so a speaker
introduced by a caption is named in every segment that shows it.

With `--tier-results DIR`, part `k` (from 1) is answered by
`DIR/<stem>_media_<k>.json`, and the frames by `DIR/<stem>_m<n>.json` as a
document's pictures are. Without it, the configured model is called once a
part, each call said on stderr before it is made.

### Frames

A video's frames are decoded by [ffmpeg](#ffmpeg), of any codec and
container it reads, each shrunk to **768 pixels** on its long side, and one is
kept where the picture **changes**:

- where ffmpeg's scene score, each picture against the one before, passes
  **0.02**, low enough for a slide whose text is replaced on the same ground
  ([how it was measured](../design/ffmpeg.md#choosing-frames));
- **at most one every 5 s**: a change sooner after the last kept is kept at
  the end of the 5 s, as it then shows;
- **at least one every 60 s**: a picture that does not change, or changes by
  a line, is seen again each minute;
- **120 frames** at most: past it the rest of the video is not looked at,
  and stderr says from when.

One frame is held at a time, encoded as a JPEG at once. A picture of more
than 36 million pixels is not decoded. Which ffmpeg decoded, and the rule the
frames were kept by, are recorded in
[`doc:frameReadings`](../formats/doco.md#frame-readings).

Each frame kept is a `doco:Figure` (`figure-0-<n>`) with `doc:startMs` and
`doc:endMs` (until the next frame kept, or the video's end), placed on the
timeline with the text on the screen. It is read as a document's placed
pictures are, by OCR. With a model configured, one is sent to it only where all
of this holds: OCR kept no text of it but found some, read too unsurely; its
pixels [look like text](images.md); and it is within `escalation.max_crops`.
One OCR finds no word in is not sent, whatever its pixels look like: of the 116
frames kept of a 12-minute film, 11 are sent, and 25 were by the pixels alone
([what that leaves out](../design/ffmpeg.md#frames-with-no-text)). `-v` says
why each other is not. One that is to be sent and that the model does not read
(it cannot be had, or the frame is past `escalation.max_crops`) is in
[`doc:unreadImages`](../formats/doco.md#images-nothing-read), and so is one
whose text OCR sees and reads too unsurely where no model is asked. Words given with `--ocr-words` are judged alike, and a
frame they hold no file for by its pixels. What it shows follows its figure,
marked `doc:onScreen`, each text [once, for the time it is
seen](#what-is-taken-for-text-shown). A frame's description is not asked for on
this path: `--describe-shots` says so.

### ffmpeg

Frames, a sound no model takes, and all that [Whisper](#whisper-on-this-machine)
hears are decoded by an [ffmpeg](https://ffmpeg.org) **you install**. It is not part of this
project: no release holds it and nothing downloads it.

```bash
apt install ffmpeg        # Debian, Ubuntu
brew install ffmpeg       # macOS
winget install ffmpeg     # Windows
fdoc config show          # which one is found, and its version
```

Version 5.1 (2022) or later, found at `FDOC_FFMPEG`, else `media.ffmpeg` in
your own [config](../cli/config.md#recordings), never a folder's, else on
`PATH`. The licences and
patents of its codecs are between you and where it came from. It runs as a
program of its own, with a time limit, a memory cap and no shell, and reads
one file; it is not a sandbox. [Decoding recordings](../design/ffmpeg.md) says
why it is so, and what each system enforces.

Without one, everything that decodes nothing still works: recordings sent
whole, uploaded or in segments, the sound of common codecs cut into parts,
and subtitles. What could not be read is said with how to install it.

## Several sound tracks

A dubbed film, or one with a commentary, holds several sound tracks, and
**one is read**:

1. the one `--audio-track N` names, counted from 1;
2. else the one declared in `--audio-language LANG`, the default one first. A
   recording that declares others and not this one is refused, its tracks
   listed;
3. else the one its container marks as the **default** (Matroska
   `FlagDefault`, an MP4 track enabled), else the first.

`fdoc` says which on stderr, and `-v` lists them all:

```text
film: its sound tracks: 1 (AAC, eng), 2 (AAC, fra, "Doublage", default)
```

The others go **to no model**. Segments and parts hold the one read alone,
and a recording that would go whole goes as a copy with that track alone, its
packets not decoded (a transport stream's program map is rewritten without
the others). One that cannot be copied so is read [in parts](#read-in-parts):
a program stream, ASF, or a track whose sound starts a tenth of a second late
or more or stops on the way, which the copy would not say.

The track's language is the speech's, and picks the
[subtitles](#subtitles). `--audio-language` states it where the container is
wrong or silent: with one track, or with `--audio-track`, that track is read
whatever it declares. Languages are read from MP4, QuickTime, Matroska, WebM
and transport streams (the ISO 639 descriptor); AVI, FLV, ASF and program
streams declare none.

## Subtitles

```bash
fdoc convert film.mkv -v                          # which track, and why not the others
fdoc convert film.mkv --transcript model          # the model, whatever subtitles it has
fdoc convert film.mkv --transcript subtitles      # a track whatever the rule says; an error with none
fdoc convert talk.mp4 --subtitles notes/talk.srt  # this file's cues are its speech
fdoc convert demo.mp4 --on-screen --describe-shots
```

A recording's speech is read from its **subtitles** where they say what is
spoken, in place of a transcription: no model is called, nothing is paid
and the words are those the author published. `--transcript auto` (the
default) takes, in this order:

1. the WebVTT or SubRip file `--subtitles FILE` names (a single input);
2. else a `.vtt` or `.srt` file **beside the recording, named for it**:
   `talk.vtt`, else `talk.srt`; else one whose name gives the speech's
   language (`talk.en.srt`, `talk.en.sdh.srt`), one not marked for the hard
   of hearing first (`hi` is Hindi alone, and for the hard of hearing
   beside a language: `talk.en.hi.srt`); else, the speech's language not declared, the one
   file named with a language, if there is one only. A file marked
   `forced` (`talk.en.forced.srt`) is never taken. A sidecar is taken as
   it is, with no coverage test: one put there names itself. What makes it
   [doubtful](#doubtful-subtitles) is said.
3. else a **text track of its container**, chosen by the rule below;
4. else the model, as without subtitles.

A subtitle file, named or beside, is read **as a track holding its cues
would be**, through the same grouping (`fluree_doc_transcript::captions`,
then `caption_turns_within`): a line opening with a dash is another voice,
and the `NOTE`s before a WebVTT file's first cue, which a track has no
place for, are not read. The same file converted on its own (`fdoc convert
talk.srt`) is a transcript, its dashes kept as written and its notes read.

<a id="doubtful-subtitles"></a>**Doubtful subtitles** are read, and noted on
stderr and in `doc:parseWarnings`, a file as a track:

- `PastDuration`, `ClampedToDuration`: cues that start after the recording
  ends are dropped, and those that run past it cut. A file with no cue
  within the recording is another's: it is not read as its subtitles;
- `PartialSubtitles`: the cues cover less than 2 % of the recording, as an
  unfinished file's do. `--transcript model` has the model read the speech;
- `SpeechLanguageUnknown`: the speech's language is not declared, so they may
  be a translation. `--audio-language` says it.

`--transcript subtitles` takes any track read where the rule takes none
(the default first, then the most covering) and fails where there is none;
`--transcript model` has the speech transcribed whatever there is, by the
model or by [Whisper](#choosing-it). `fdoc` says on
stderr where the speech came from (`note: film: its speech is read from its
subtitle track 3 (SubRip, eng, "English"), not transcribed by a model`); `-v` names
the speech's language, each track and why it was or was not taken, and the
tracks of kinds not read.

**The rule.** A track is taken when it is read, holds cues, is not forced,
is **in the language of the speech** and is **not partial**:

- *Language*: the track's (Matroska `LanguageBCP47`, else `Language`,
  `eng` where absent as the format says; MP4 `elng`, else `mdhd`) and the
  speech's are compared by their primary subtag, ISO 639-1 and 639-2 B/T
  alike (`en-GB` is `eng`, `fre` is `fra`); `und`, `mul`, `zxx` and `mis`
  are not declared. The speech's is what `--audio-language` says, else what
  the [sound track read](#several-sound-tracks) declares. Where either is
  not declared, only the **default** track is taken; where the speech's is
  not, that track may be a translation, which stderr and
  `doc:parseWarnings` say (`SpeechLanguageUnknown`). A language neither
  states is [heard by Whisper](#the-language-of-the-speech) where its model
  and detector are set.
- *Forced*: Matroska `FlagForced`; MP4 a `kind` box of
  `urn:mpeg:dash:role:2011` `forced-subtitle` (as FFmpeg writes a forced
  disposition), a `tx3g` all-samples-forced flag, a `forc` track reference
  naming it (Apple's pairing of a regular track with its forced-only one),
  or every cue of it marked forced (Apple's `frcd` sample extension); or the
  track's name holds the word `forced`. Forced subtitles carry
  only the lines not in the speech's language: they are not its transcript.
- *Partial*: its cues together (their union, overlaps counted once) cover
  **less than 2 % of the recording**, or **less than a third of what the
  most covering other track covers** (a forced track not counted). Measured
  on real films: dialogue-light ones are covered 8.5 to 9 % (Sintel, ten
  tracks of 26 cues, 76 to 78 s of 888 s), 18 to 37 % (Tears of Steel, a
  Spanish and an English track; the Matroska test suite's tracks, 29 to
  33 %), a lecture 69 % (a NASA briefing, Whisper's segments); a full
  track's translations stay within a few percent of one another, so a
  third leaves room for a terser translation and none for a track of the
  few lines a forced track holds but is not flagged so.

Among the tracks that pass, one declared in the speech's language comes
first, then one not for the hard of hearing (its text is the speech alone),
then the default, then the most covering, then the first.

**What is read.** Without decoding, as the container's packets are listed
for a split, every cue bounded:

| container | codecs read |
| --- | --- |
| MP4, MOV, 3GP | `tx3g` (3GPP timed text: UTF-8, or UTF-16 with its byte-order mark; style records ignored), `wvtt` (WebVTT in ISO/IEC 14496-30: each `vttc` cue's `payl`); in the movie's sample tables or in fragments |
| Matroska, WebM | `S_TEXT/UTF8` and `S_TEXT/ASCII` (SubRip), `S_TEXT/ASS`, `S_TEXT/SSA` (and `S_ASS`, `S_SSA`), `S_TEXT/WEBVTT`, WebM's `D_WEBVTT/SUBTITLES` and `D_WEBVTT/CAPTIONS`; blocks compressed by zlib or header stripping |

ASS and SSA events keep their dialogue: the `Name` field is the speaker
(written as a WebVTT voice), style overrides (`{\i1}`) and drawings
(`{\p1}…{\p0}`) are dropped, `\N` is a line break. WebVTT voices (`<v Ada
Park>`) are speakers; SubRip and timed text name none, and a line opening
with a dash is another voice. The cues become turns as a caption file's do
([Transcripts](../inputs/transcripts.md#turns)), through the same grouping.
A track's name, language, and default, forced and hearing-impaired flags
(Matroska `FlagHearingImpaired`, `D_WEBVTT/CAPTIONS`; MP4 `kind`
`caption`, or Apple's `tagc` media characteristic
`public.accessibility.describes-music-and-sound`; a name holding `SDH` or
`CC`) are recorded. Matroska WebVTT's BlockAdditions (each cue's settings,
identifier and the comments before it, as mkvmerge writes them) hold no
words and are not read; a SubRip cue's CRLF line ends are one break.

Checked on files written by FFmpeg 8.0 (MP4 `tx3g`, fragmented or not;
Matroska SubRip, ASS, `D_WEBVTT`; WebM), by mkvmerge 99.0 (`S_TEXT/SSA`,
`S_TEXT/WEBVTT` with BlockAdditions, zlib), and, for what no tool here
writes, on files written box by box from the specifications: MP4 `wvtt`
(ISO/IEC 14496-30), Apple's `elng`, `tagc`, `forc` and `frcd` (QuickTime
File Format), header stripping (a mkvmerge file rewritten; FFmpeg reads it
back). No file from an Apple tool was at hand.

**Not read yet**, listed with `-v` and in the error of `--transcript
subtitles`: bitmap subtitles (Blu-ray PGS `S_HDMV/PGS`, DVD VobSub
`S_VOBSUB`, DVB `S_DVBSUB`, MP4 `subp`), closed captions (CEA-608/708: MP4
`c608`/`c708`, or carried in the video's own stream), TTML (`stpp`,
`S_TEXT/TTML`), QuickTime `text`, MPEG-4 `mp4s`, Matroska tracks compressed
by bzip2 or LZO, or encrypted. A transport stream's, AVI's, FLV's or Ogg's
text tracks are not read.

**Sounds for the hard of hearing** (`[music]`, `(door slams)`, `♪ … ♪`)
are kept as written, not marked or dropped: they are part of the published
text, a track for the hard of hearing is ranked after a plain one, and the
reading's record says `hearingImpaired` so a consumer can filter them.

**Provenance.** A turn read from a track has provenance and evidence
`subtitles`; one read from a file, the transcript reader's (`vtt`, `srt`).
The reading is recorded in
[`doc:subtitleReadings`](../formats/doco.md#subtitle-readings) (the track's
ID or the file's name, its format, language, name, flags and cue count) in
place of `doc:transcriptionReadings`: no model, no prompt. The output's
shape is that of a transcription: the same turns, in DoCO, Markdown, text
and JSON.

**The picture.** A video's speech read from its subtitles is read from
them alone: the text it shows is not read, and `-v` says so: reading it would turn
a conversion of milliseconds into one of minutes, or a call. `--on-screen`
asks for it: with no model configured, outside mode `vlm`, or with
`--transcribe whisper`, the picture is read [on this
machine](#the-picture-on-this-machine). With one, `--on-screen` (or
`--describe-shots`) asks the model for the **picture alone**: the
request (`screen-video-v1`, `screen-video-shots-v1`) asks for the text on
the screen, and the shots where asked, not for the speech, and turns the
model gives all the same are dropped and counted `NotAsked`. The subtitles'
turns are put among what the picture shows by their start (what is shown at
the same instant first), both readings recorded. Past one request (or
with `--split`), the video is uploaded or cut into segments as when the
speech is asked, each segment asked for its picture alone: a segment is the
video's packets copied, so its sound goes with it, but no turn is taken
from the answer. Read in parts (`--split=frames`), its sound is not cut or
sent: its frames are read as [pictures](#frames), with no `--on-screen`
needed. Where none of its frames can be decoded (no ffmpeg is installed), the
subtitles' turns are kept and stderr says the picture is not read.

**In a directory.** A `.vtt` or `.srt` file named for a recording beside
it (forced ones aside) is not converted on its own: the recording is read
from one of them, and those left out, translations mostly, are each named on
stderr and counted in the summary (`converted 2/2 files, 2 subtitle file(s)
left out`); with `--transcript model` it is converted on its
own as a transcript.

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

A recording whose [subtitles](#subtitles) are read needs no model, and is
read in every mode. There is no other deterministic reading of a recording:
it is never read short, only read or refused. It is sent to the configured
model in mode `vlm`, and in no other: `deterministic` (the mode of a run that
names none) and `ocr` send nothing. In those, without a provider configured,
or with `--no-escalate`, it is heard by Whisper where its model is set
([below](#whisper-on-this-machine)); else the conversion fails and says what
to set, unless the
model's answer is given with `--tier-results DIR` (the file
`DIR/<stem>_media.json`, the JSON the model answers). In a folder, each
recording is refused so, the other files are converted, and the run exits 1.

A run of recordings alone builds on no OCR: neither `--mode vlm` nor
`--tier-results`, which raises it to `vlm`, asks for the OCR assets. A run
with any other document in it, a folder or an e-mail, still needs them.
Where the assets are set up (`--models`, `FDOC_OCR_MODELS` or `ocr.models`),
the engine is there for the frames a split keeps, in mode `ocr` or `vlm`,
and opened only if one is read.

A request not answered in ten minutes is given up and not sent again, as the
service may bill it all the same; one refused before it was read (no
connection, a rate limit, a 5xx status) is made again, four times in all.

An e-mail's recording attachment is converted with `--parse-attachments`
by the same rules: one with a subtitle track the rule takes is read from it
with no model; where neither subtitles nor a model read it, the message is
converted and the recording listed as not converted, with why. An
attachment has no directory, so no subtitle file is paired with it: a
`.srt` attached beside a video is converted on its own, as a transcript,
and `--subtitles` names the speech of the input given, never of a file it
carries.

## Whisper, on this machine

```bash
cargo build --release -p fluree-doc-cli --features whisper      # cmake and a C++ compiler
python3 -I tools/whisper-assets/fetch.py ~/assets/whisper --models small-q8_0 --vad
fdoc config set whisper.model ~/assets/whisper/ggml-small-q8_0.bin    # or --whisper-model, FDOC_WHISPER_MODEL
fdoc config set whisper.vad ~/assets/whisper/ggml-silero-v6.2.0.bin   # or FDOC_WHISPER_VAD: only speech is heard
fdoc convert talk.mp3 -f md --transcribe whisper
```

[Whisper](https://github.com/openai/whisper), OpenAI's speech recogniser,
run by [whisper.cpp](https://github.com/ggml-org/whisper.cpp) in the
process: the recording's sound is decoded by [ffmpeg](#ffmpeg), resampled to 16 kHz mono and
heard on the machine's CPU. Nothing leaves the machine, nothing is billed,
and the same file gives the same text on the same build, model and
settings. It is an
alternative to the model, not its equal:

- **No speaker.** Whisper does not tell voices apart. A turn names nobody
  (no `doc:speaker`, no `Speaker 1:` in the Markdown or text), and turns are
  cut where the transcript reader's turn builder cuts a long monologue: at
  a pause, or at a sentence's end past its length, not where a voice
  changes.
- **The picture only on request.** Whisper hears the sound track; with
  `--on-screen`, the text a video shows is read beside it by OCR
  ([below](#the-picture-on-this-machine)). Without it, stderr says once that
  `--on-screen` reads it, and the output that it is not read
  (`PictureNotRead` in `doc:parseWarnings`). No shot is described.
- **Numbers as digits**, punctuation and capitals Whisper's own: "at 9",
  "2030, 2040".
- Otherwise **the same document**: a turn is a `doco:Paragraph` with
  `doc:startMs` and `doc:endMs`, on one timeline, in the same DoCO,
  Markdown and text; its `provenance` is `asr`, its `evidence` `speech`. The
  reading is recorded in
  [`doc:transcriptionReadings`](../formats/doco.md#transcription-readings)
  with `engine: "whisper"`, the model file, the language heard, what
  the engine was given (`audio/pcm`, its bytes and duration), and the ffmpeg
  that decoded it (`decoder`).

**Which model.** `small-q8_0`, small with its weights in 8 bits: 264 MB, some
710 MiB of memory, and small's words in French, German and English, clear or
noisy. Base is two to three times faster and as good on clear English only;
medium and large-v3-turbo are better in French, for three to five times the
time and 2 GiB or more. That is
measured on one three-minute extract a language, against a model's reading
and not a person's transcript: try it on your own recordings. What each model
costs and gets right is in [speech
engines](../design/speech-engines.md#small-quantized). None is taken by
default: `whisper.model` names the file.

### Choosing it

| set | heard by |
| --- | --- |
| `--transcribe whisper` (or `FDOC_TRANSCRIBE=whisper`, or `transcribe = "whisper"` in the config) | Whisper; an error if this build has no `whisper` feature or no model is set |
| `--transcribe model` (or the variable, or the key) | the model, as without this engine |
| nothing, a provider configured and mode `vlm`, or `--tier-results` | the model |
| nothing, no provider, or a mode other than `vlm` (`--no-escalate` included), `whisper.model` set | Whisper |
| nothing, neither | refused, saying what to set |

Whisper is never chosen over a model that is called without being asked: the
model hears more. Outside mode `vlm` none is called, and nothing is sent. The flag wins over the variable, the variable over the
config. An e-mail's recording attachment (`--parse-attachments`) is heard by
the same rule.

| setting | |
| --- | --- |
| `--whisper-model FILE`, `FDOC_WHISPER_MODEL`, `whisper.model` | the ggml model, a file `fetch.py` fetches ([Whisper assets](https://github.com/fluree/fluree-doc-parse/tree/main/tools/whisper-assets)). Checked against the SHA-256 this build pins before it is loaded: a file of another hash is refused, whatever its name |
| `FDOC_WHISPER_VAD`, `whisper.vad` | the Silero voice activity detector (`fetch.py --vad`): only the stretches that hold speech are heard, which keeps Whisper from writing words into silence and music and makes times start where the speech does. Unset: the whole sound is heard |
| `--whisper-language CODE`, `FDOC_WHISPER_LANGUAGE`, `whisper.language` | the language spoken, an ISO 639-1 code (`en`, `fr`); `auto` (the default) detects it from the first 30 seconds, of speech with the detector, of any sound without it, and keeps it to the end. stderr says which (`note: talk: heard in en to its end`), for it is a guess: an announcement in another language before the talk, or music with no detector, has the whole recording heard in the wrong one, as fluent sentences nobody said. `--audio-language` is taken where `--whisper-language` is not given. A code given is taken as it is, not checked against the sound, and is the language the reading records: a wrong one makes more words wrong. A `.en` model hears English only |
| `whisper.threads` | the threads whisper.cpp uses, 1 to 64 (default half the cores, at most 4, and at most 2 in a batch that reads other files than recordings at once). More are a little faster on an idle machine and nearly stop on a busy one, whisper.cpp's threads spinning while they wait for each other ([measured](../design/speech-engines.md#threads)). The detector takes one |
| `whisper.beam_size` | the beams searched, 1 (greedy) to 8 (default 5) |
| `whisper.max_minutes` | the longest recording heard (default 240): one whose container states more is refused, one that runs past it unstated is heard to there (`SoundPastLimit`) |

### The picture, on this machine

`--on-screen` has the picture of a video heard by Whisper read too, as beside
subtitles with no model, and so does `--split=frames`, which asks for the
frames by name. Without either it is not read: it takes [about as long as the
hearing](../design/ffmpeg.md#reading-the-text-of-frames). The run must read with
OCR: mode `ocr` or above, with the [OCR assets](images.md), or `--ocr-words`.
Without OCR, or an ffmpeg, `--on-screen` is an error before anything is heard.
ffmpeg decodes the frames, the OCR engine reads them as a document's pictures,
and no frame is sent to a model, even one configured. A video with no sound
track is then read by its picture alone.

The output is the model's: each text a `doco:Paragraph` marked `doc:onScreen`,
on the timeline with the speech, and no figure. `--split=frames` adds the
frames as figures, kept where the [picture changes](#frames).

**Which frames.** One a second at most and one every two seconds at least,
between them where the picture changes, up to 1280 pixels on their long side.
Past twenty minutes they are spread further apart, to stay under **1,200**: one
every three to six seconds in an hour. A text shown for less than that may be
missed. The frames held take 512 MiB at most, past which the rest of the video
is not looked at, and stderr says from when.

#### What is taken for text shown

An OCR engine reads a film's texture as words, misses a frame here and there,
and reads a caption once in each frame. The rules below were set on [two
films](../design/ffmpeg.md#reading-the-text-of-frames):

- a line read with **less than 0.9** confidence is dropped, and one of one or
  two letters unless as many longer ones are beside it, as in a table: `OK` or
  `2°C` alone on the screen is not kept. Words an engine wrote one by one
  (`--ocr-words`) are judged by the line they are on;
- a text of under six letters read in one frame, and not in the frames within
  four seconds of it, is dropped, unless it is a number in itself: `19:45`,
  `€1,250,000` and `5%` are kept, `47158` is not. Nor is a number that runs: a
  clock, a timecode, a timer or a price alone on its line, where a frame within
  four seconds shows another written the same but for its figures. It is read
  where it stops, in two frames running;
- the same text in one frame after another is **one element**, in the words read
  most often; up to four seconds without it do not end it. Texts are compared
  word by word, and the same one is read with **one letter otherwise in words of
  five letters or more**: `Martina Keller` and `Martino Keller` are one text,
  `John` and `Joan`, `Step 1` and `Step 2`, `Option A` and `Option B` are two.
  In Chinese, Japanese, Thai, Lao, Burmese and Khmer, written without spaces,
  each character is a word, so a caption with another character is another,
  unless one frame alone reads it so right after a caption that stays.
  Words an engine joins or splits (`Good morning`, `Goodmorning`) are the same;
- a reading in **one frame alone, among those of another text**, a fifth of its
  characters or less read otherwise, is that text misread. Two captions of one
  frame each, so alike, are then one;
- a text read in **two frames running is never lost**: it is an element, or it
  is in a longer one shown over the same frames. `Our plan covers costs, two
  hires, main risks` and then `Main risks` alone are two elements, and so are
  `Allowed` and `Not allowed`, or `Male patients` and `Female patients`;
- a **number** is another where its figures are, or where the same figures are
  clearly another value: a decimal point or comma in one where they touch in
  the other (`1.5%`, `15%`; `12.50`, `1,250`), a minus where the other has no
  dash (`Change -5%`, `Change 5%`), or another unit or none (`$500`, `€500`;
  `5%`, `5`). An engine writes the marks of one number
  otherwise from a frame to the next, so nothing else tells two apart: `12,50`
  and `12.50`, `1.250` and `1250`, `10:30` and `1030`, `1 5` and `15`, `.5` and
  `5`, `-$5` and `$5`, `-5 apples` (a bullet's dash, perhaps) and `5 apples` are
  each one text. A value seen in single frames among the other's, never in two
  running, is the other misread;
- a text that **fills in**, a slide line by line or a title fading in or out, is
  one element, its fullest reading, from its first words to its last. It fills
  in where what is there first is how the whole begins, and does not stay once
  the whole is gone;
- a text that **moves**, rolling credits or a ticker, is an element again each
  time what is in view of it has lost some words and gained others: all of it
  is read, and some of it more than once. A counter or a clock with words
  beside it is an element for each value read;
- its **time** runs from the first frame that shows it to the last: not until
  the next frame, which shows it gone. One frame alone is an instant;
- a text that comes back is an element again, but a channel's logo, seen in a
  quarter of the frames and three times or more, is one, from its first frame
  to its last.

They hold for the frames `--split=frames` keeps for a model's reading too.
What OCR cannot do stays: a map's labels and a scoreboard are text on the
screen like a title, and a caption in letters it does not know is not read.

In `doc:ocrReadings` the frames are one reading, `"image": "frames"`.

### What reads what

`text` is the text on the screen. "OCR" is mode `ocr` or above with its
assets, or `--ocr-words`; "model", one configured and mode `vlm`, or
`--tier-results`.

| a video's speech from | flags | text | |
| --- | --- | --- | --- |
| the model | none, `--on-screen`, `--split` | the model | `--on-screen` adds nothing: it is always asked |
| | `--describe-shots` | the model | and its shots |
| | `--split=frames` | OCR, or the model for [a frame OCR sees text in and cannot read](#frames) | `--describe-shots`: a note, no shot is described |
| Whisper | none | not read | a note that `--on-screen` reads it, and `PictureNotRead` |
| | `--on-screen` | OCR | without OCR or ffmpeg: an error, before anything is heard |
| | `--split=frames` | OCR, or the frames' readings in `--tier-results`; the frames as figures | with neither: the figures alone, and a note; with `--on-screen` too, an error |
| | `--describe-shots` | as without | a note: no shot is described |
| subtitles | none | not read | `-v` says so |
| | `--on-screen`, a model | the model | with `--describe-shots`, its shots |
| | `--on-screen`, no model | OCR | without OCR: an error |
| | `--split=frames`, a model | OCR, or the model for [a frame OCR sees text in and cannot read](#frames), the frames as figures | `--describe-shots`: a note |
| | `--split=frames`, no model | OCR, the frames as figures | without OCR: the figures alone, and a note; with `--on-screen` too, an error; `--describe-shots`: a note |
| | `--describe-shots`, a model | the model | and its shots |
| | `--describe-shots`, no model | | an error: only a model describes shots; where Whisper is [chosen](#choosing-it), a note |

- `--transcribe whisper` says that nothing of a recording goes to a model:
  with subtitles and `--on-screen` or `--split=frames`, the picture is read by
  OCR though a model is configured. Modes other than `vlm`, and
  `--no-escalate`, send none of it either.
  Who hears, who reads the picture and whether a model may be called at all are
  decided once for a recording, before anything of it is read.
- `--transcript` says where the words come from before what hears them:
  `auto` takes subtitles first, with either engine; `model` passes over them
  and has the engine chosen, Whisper included, hear the speech; `subtitles`
  takes a track or is an error. With `--subtitles`, `model` is an error.
- A mode other than `vlm`, or `--no-escalate`, with no subtitles and no Whisper
  model is an error, as `--transcribe model` with either is.
- `--split`, `--split=segments` and `--max-part-seconds` cut a recording for a
  model: where none reads it, a note says they do nothing. So does
  `--split=frames` for a recording with no picture.
- `--on-screen` and `--describe-shots` for a recording with no picture: a
  note.
- ffmpeg missing or failing on the picture: the speech is kept, with a warning
  and `PictureNotRead`. With no speech, an error.

### What it decodes

The sound is decoded by [the ffmpeg you install](#ffmpeg), which Whisper
always needs: every container in the [table above](#formats), and every codec
that ffmpeg reads, Opus, HE-AAC, AC-3, DTS and WMA among them. It is made
16 kHz mono, its channels mixed into one, a stretch the container leaves
empty kept as silence so that times stay the recording's. Sound that starts
late is timed so in every container but an Ogg of Vorbis, or of several
streams: what starts late there is timed from 0, and said to be shorter than
it states. Of several sound
tracks [the one chosen](#several-sound-tracks) is heard.

Errors ffmpeg reports while decoding are counted (`SoundDamaged`); a file
cut short is heard to where it ends (`CutShort`), and where nothing but the
duration it states tells so, that is said
(`SoundShorterThanStated`: a video whose sound ends two seconds or more before
its picture says it too). A file that ends early is said to once on stderr,
however many of these tell it, and all of them are in the notes. Damage to its
pictures well before that end is said too. Stretches
Whisper itself marks as no speech (`[BLANK_AUDIO]`, `(music)`, a word written over silence)
are dropped and counted (`NonSpeech`).

**Words that were not said.** Over music, noise or a long silence Whisper can
write a phrase again and again, or a paragraph in a second. What tells itself
so is **kept, warned of and counted** (`DoubtfulSpeech`): thirty letters or more
that are the same few said four times running, within a stretch or over
several, or more than 45 letters a second. A refrain or a chant is counted too.
What does not tell itself is not seen: a sentence that reads well and nobody
said, a phrase said three times, a loop whose words change. The detector
(`whisper.vad`) prevents most of them.

With no ffmpeg installed, the
conversion fails and says how to install it.

### The language of the speech

A recording whose container declares no language, with
[subtitles](#subtitles) that declare theirs, leaves a question: is the
default track what is spoken, or a translation? In a build with the
`whisper` feature, with a Whisper model named (`whisper.model`,
`FDOC_WHISPER_MODEL` or `--whisper-model`) and its voice activity detector
(`whisper.vad` or `FDOC_WHISPER_VAD`), Whisper answers it from the
**first thirty seconds of speech**, looked for in the first ten minutes, and
the subtitles in that language are read. stderr says so (`note: talk: its
speech is in en, as Whisper hears it`). It is done whatever transcribes the
recording, and only where it decides something: not where
`--audio-language`, `--whisper-language` or the container says the language,
nor where a file beside the recording is named for it alone, nor where every
track that declares a language is forced or partial. Where Whisper gives no language
half its confidence or more, the model is a `.en` one, or there is no detector,
none is told, and the default track is read with the warning as before. The
detector is needed because Whisper is as sure of music and noise: base gave a
chord `en` and pink noise `nn`.

### Memory and time

- **Memory is bounded by a window, not by the recording.** The sound is
  decoded and heard ten minutes at a time (38 MB of samples); an hour,
  decoded whole, would be 230 MB. A window's last sentence, cut by the
  window's end, is heard again whole at the start of the next. Beside the
  window, the process holds the model (78 MB tiny, 148 MB
  base, 488 MB small) and whisper.cpp's state: in all about 280 MiB with
  tiny, 410 MiB with base, 710 MiB with small-q8_0 and 920 MiB with small for a recording of a few
  minutes ([speech engines](../design/speech-engines.md)). ffmpeg takes some
  15 MiB more, in its own process. **The file is not held**: ffmpeg
  reads it itself, and past 64 MiB `fdoc` maps it, pages the system takes
  back when it needs them. A 3.3 GiB WAV of 1 h 41 was heard under a 2 GB
  limit with 348 MiB of the process's own. (A file made shorter by another
  program while it is mapped ends `fdoc` by a signal; a recording from
  standard input or an e-mail is held, and written to a private temporary
  file for ffmpeg.) Medium takes 2.2 GiB and large-v3-turbo 2.0
  GiB for a few minutes of sound.
- **Time grows with the sound heard**, so it is bounded by
  `whisper.max_minutes` (four hours by default): a recording whose
  container states more is refused before it is decoded, and one that
  decodes past it (a container that understates) is heard to there, with a
  warning and `SoundPastLimit` in `doc:parseWarnings`. Sound
  that is not speech can take Whisper several times longer than speech
  (it retries a stretch it cannot read at higher temperatures): the
  detector (`whisper.vad`) keeps it from hearing it at all.
- One recording is heard at a time per process; `--jobs` runs other
  documents beside it, not a second hearing. A recording waiting its turn
  holds one window decoded, so a batch of many long
  recordings with many jobs takes a window's 38 MB per job beside the
  model.

**On AWS Lambda** (900 seconds, up to 10 GB of memory, but 2 GB is common):
tiny, base and small fit in 2 GB, medium and large-v3-turbo do not. In a
cgroup of 2 GB standing in for a function (not run on Lambda), 15 minutes
of speech took tiny 52 s and base 113 s on one CPU, and base 50 s, small 152 s
and small-q8_0 145 s (in 783 MiB) on two ([measured](../design/speech-engines.md#a-lambdas-share-and-a-file-of-gigabytes)).
Lambda
gives a 2 GB function about one vCPU, and a 10 GB one six, so a function
should set `whisper.threads` to the vCPUs it has and `whisper.max_minutes`
to what it can hear in 900 seconds at that speed (at most two hours with
base on one vCPU, reckoned from those 15 minutes), keeping a margin for sound that is not speech, rather than
the four-hour default; past it,
use a machine with more cores, or the model. The whisper.cpp in the build is compiled for the CPU it was built on
(`GGML_NATIVE`), so a binary built for Lambda should be built with
`GGML_NATIVE=OFF` (portable, slower) or on the instance type it runs on.

### Building it

The `whisper` feature is off by default: it builds whisper.cpp 1.8.3 from
the source `whisper-rs-sys` vendors, which needs **cmake**, a C++ compiler
and libclang (for bindgen). It adds 1.6 MB to `fdoc` (31.8 MB to 33.4 MB,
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

`held_ms(&bytes, &info)` tells how much of a file cut short is there.

`fluree_doc_media::request` and `place` are the two halves of `read`, for a
caller that sends the request its own way. `sendable` gives the bytes to
send (an AIFF rewrapped as WAV) and what they are.

In parts:

```rust,ignore
use fluree_doc_media::{read_split, Decoder, SplitOptions};

let ffmpeg = fluree_doc_ffmpeg::Ffmpeg::find(None, Default::default());
let decoder = Decoder { ffmpeg: ffmpeg.as_ref(), path: Some("talk.mp4".as_ref()) };
let (reading, cut) = read_split(&bytes, &SplitOptions::default(), &decoder, &MyModel)?;
// cut.parts: the sound's parts, each with offset_ms; cut.frames: the JPEGs
// kept, each at time_ms. cut.media() names them as placed pictures, and
// cut.frame_bytes(part) gives one's bytes, to read as a document's pictures;
// time_frame_readings then puts what was read at each frame's time.
```

The `Decoder` is the ffmpeg to run, or why there is none, and the
recording's path if it has one; with none, the frames and a sound no model
takes are left out, with why. `split_with` cuts without asking a model, and
`split` without decoding anything. `SplitOptions::with_audio_track` chooses the sound track
(`Probe::audio_track`, `Probe::audio_in`), and `one_sound_track` writes a
recording again with it alone.

A local engine is anything implementing `fluree_doc_speech::SpeechEngine`
(it hears 16 kHz mono samples into timed segments);
`fluree_doc_media::hear::hear(&bytes, &hearing, &options, &engine)` decodes,
windows, hears and places (`Hearing`: the `Decoder`, and the sound track),
`hear::language` tells the language spoken, and `hear::place_heard` places a transcript a
caller made its own way. Whisper is `fluree_doc_speech::whisper::WhisperEngine`
(feature `whisper`).

[g-audio]: https://ai.google.dev/gemini-api/docs/audio
[g-video]: https://ai.google.dev/gemini-api/docs/video-understanding
[vx-audio]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/audio-understanding
[vx-video]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/video-understanding
[vx-flash]: https://cloud.google.com/vertex-ai/generative-ai/docs/models/gemini/2-5-flash
[g-files]: https://ai.google.dev/gemini-api/docs/files
[g-input]: https://ai.google.dev/gemini-api/docs/file-input-methods
[vx-schema]: https://cloud.google.com/vertex-ai/generative-ai/docs/multimodal/control-generated-output
