# Decoding recordings

A recording's container is read here, in Rust: its tracks, its duration, its
packets, its subtitles. What is *in* the packets, samples and pictures, is
compressed, and reading it takes a decoder. That part is done by an
**ffmpeg the user installs**, run as a program of its own
(`fluree-doc-ffmpeg`). This project never ships it: it is in no release,
no crate links to it, and nothing downloads it.

## What needs it, and what does not

| needs no ffmpeg | needs ffmpeg |
| --- | --- |
| a recording sent whole to a model, inline or uploaded | a video's frames (`--split=frames`) |
| a video cut at its keyframes into segments, packets copied | the sound of a codec no model takes (AC-3, DTS, WMA, ALAC, AMR, AIFF-C of a codec…) |
| the sound of AAC, MP3, Opus, Vorbis, FLAC or PCM, copied out and cut into parts | the sound of a container whose packets are not read here (ASF) |
| one sound track of several written as a recording of its own | all that Whisper hears: 16 kHz mono samples |
| text subtitles, in the container or beside it | a second sound track a program stream does not tell from the first |

So the way most recordings take, read by a model, works with nothing
installed. Where ffmpeg is needed and missing, the reading says what it did
without and how to install it, and keeps what it could read: a video with no
frames still has its sound.

## Why a program apart

Three things were tried or weighed before.

- **A Rust media library.** `symphonia` covers the common sound codecs,
  and is under the MPL-2.0. This repository holds no copyleft, as a
  [release constraint](../reference/crate-map.md#third-party). It reads no
  video, and Whisper, which it first fed, heard no Opus, HE-AAC or AC-3 and
  nothing in AVI, MPEG-TS, FLV or ASF.
- **A crate for each codec.** The permissive pure-Rust AAC decoders are
  months old, with little behind them to say what they do on the files people
  have. For pictures the repository had three: VP8 (`image-webp`), AV1
  (`rav1d`) and H.264 (OpenH264, C compiled from source). Two were off by
  default, so most videos gave no frame, and HEVC, VP9 and MPEG-2 had none.
- **Writing decoders.** H.264, HEVC and AAC are each years of work, and
  hostile input reaches every line.

Two reasons hold whichever library it is:

- **Patents.** H.264, HEVC and AAC, which most recordings are in, are covered
  by patent pools. Whoever ships a decoder takes on the licensing. Cisco pays
  it for its own binary of OpenH264 and not for a build from source, which is
  what the crate makes. A decoder the user installs is the user's.
- **Isolation.** A decoder is the largest attack surface a recording has. In
  this process, a crash ends the conversion of everything else with it, and a
  runaway has no limit. In its own process it has a limit the system holds.

ffmpeg reads every codec above, is packaged on every system, and has the
scene detection the frames need. Its price is an installation, a process a
run, and a program whose version varies: 5.1 (2022) is the oldest accepted,
and the one that ran is recorded with the reading (`decoder`).

## How it runs

It is found at `FDOC_FFMPEG`, else `media.ffmpeg` in the user's own config,
else on `PATH`, where a relative entry is not followed. A `.fdoc/config.toml`
may come with a folder someone else made, so the program it names is not run,
and `fdoc` says so. `ffprobe` is not used: the
containers are probed here.

A recording is untrusted, so each run is bounded:

- its arguments are a list, with no shell. The input is `file:` and an
  absolute path, so that no file's name can be an option or a protocol;
- the container is told (`-f`), so that a file cannot pass for a playlist
  naming others, and only files and pipes may be opened
  (`-protocol_whitelist file,pipe`);
- it has no standard input (`-nostdin`, and nothing there) and an environment
  of the variables that find its libraries alone;
- it is killed after an hour waited for (`media.ffmpeg_timeout_seconds`).
  Only the time spent waiting for it counts, not what is done with each
  picture;
- it has 2 GiB of memory (`media.ffmpeg_max_memory`), and its output is read
  in bounded pieces: one picture, one window of sound;
- it is killed, with anything it started, whenever its reader stops, and what
  it started and left running is killed when it ends.

What each system enforces differs:

| | Linux | macOS | Windows |
| --- | --- | --- | --- |
| memory cap | the kernel's, from before it starts (`RLIMIT_DATA`) | looked at every 100 ms, and killed past it: a burst between two looks is not stopped | the kernel's (a job object), from just after it starts |
| writes no file | the kernel's (`RLIMIT_FSIZE` 0) | the kernel's (`RLIMIT_FSIZE` 0) | by its arguments alone |
| killed with what it started | its process group | its process group | its job |
| when `fdoc` itself is killed or interrupted | killed by the kernel; what it started is not | it and what it started end at their next write, their pipe closed | killed with its job |

Where `media.ffmpeg` names a script that runs ffmpeg, that ffmpeg is what the
script started: if `fdoc` is interrupted (Ctrl-C, `SIGTERM`) or killed, it runs
on until it next writes to the pipe `fdoc` held, or ends. A script that hands
over with `exec` leaves nothing behind.

**It is not a sandbox.** It runs as the user, and nothing but its arguments
keeps it from the user's files or the network. Where recordings come from
strangers, run `fdoc` in a container. The tests run on Linux, with ffmpeg
5.1.9 and 8.0.1; the macOS and Windows code is compiled for those systems
and has not been run on them.

A file given by its path is read by ffmpeg itself. One that has no path
(standard input, an e-mail's attachment) is written to a private file in the
temporary directory, removed after. An `fdoc` interrupted or killed while
ffmpeg reads it leaves it there.

## Mixing channels

A sound is given as one channel of 16 kHz samples. ffmpeg's own mix of two
(`-ac 1`) adds them at 0.707 each where the codec decodes to floats, as AAC and
MP3 do: speech alike in both comes out 3 dB louder, past full scale, and is
clipped. The weights are scaled to sum to 1 at most (`rematrix_maxval=1`):
stereo is the average of its channels, and nothing is louder than it was.

Of more channels, the centre weighs twice a front one (`clev=1`) and each one
behind about a third of one (`slev=0.354`): a film's speech is in the centre.
Alone there it comes out 7.4 dB quieter, against 10.7 dB with ffmpeg's weights
(0.707 for both). Word errors of whisper's `small` model on 150 s of speech in
a 5.1 mix, against its transcript of the speech alone, the other channels
pink noise at three levels, each twice the one before:

| speech in | weights | low | middle | high |
| --- | --- | --- | --- | --- |
| the centre, noise in front and behind | ffmpeg's | 13 % | 48 % | 88 % |
| | these | 4 % | 17 % | 53 % |
| both front channels, noise behind | ffmpeg's | 3 % | 11 % | 35 % |
| | these | 1 % | 3 % | 11 % |

A voice heard in a channel behind alone is 6 dB quieter than with ffmpeg's.

## Choosing frames

ffmpeg's scene score compares each picture with the one before, from 0 to 1.
A frame is kept where it passes **0.02**, at least 5 seconds after the last
kept; a change sooner waits for the 5 seconds to end, and the picture shown
then is kept. With no change for 60 seconds, one is kept all the same.

The case that set it is a slide replaced on the same ground. The measure it
replaces, the distance of two keyframes over a 32 × 18 grid, gave it 0.010
against a threshold of 0.20, and missed it.

| scene score | |
| --- | --- |
| a slide's title and text replaced, white ground (`slides.mp4`, four changes) | 0.037 to 0.069 |
| one line added to a slide | 0.012 |
| the highest between changes in `slides.mp4` | 0.002 |

On a 12-minute public-domain video (640 × 360, 84 cuts scored 0.1 or more):

| threshold | 0.005 | 0.01 | **0.02** | 0.03 | 0.05 | 0.1 | 0.2 | 0.3 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| frames kept | 143 | 137 | **116** | 98 | 77 | 68 | 56 | 35 |
| cuts whose shot is shown within 5 s | 84 | 84 | **84** | 84 | 84 | 84 | 76 | 54 |

0.02 sees every slide replaced with room to spare, and stays under the 120
frames kept of one video. A line added to a slide is under it, and is seen by
the 60 seconds. Every picture is compared: at five a second, two neighbours
differ more, and the same threshold kept 140 frames.

## Reading the text of frames

Where [the machine reads a video's
picture](../inputs/audio-video.md#the-picture-on-this-machine), the frames are
looked at for their text: a caption is shown for a few seconds, and five
seconds between frames land in its fades. They are one a second at most, at a
change, and one every two seconds at least. They are larger than a model is
sent, 1280 pixels against 768: of three lines 12 to 16 pixels high in a 1080p
picture, two had a letter misread at 768 and none at 1280 (one drawn frame).

The rules that tell text from texture were set on two films, 640 × 360, read a
frame a second: the documentary above and a minute of a news channel's. A line
is text where it is read again, a character in five changed at most, within
three seconds; lines of three letters or more:

| confidence | under 0.6 | 0.6 to 0.8 | 0.8 to 0.9 | 0.9 to 0.95 | 0.95 and more |
| --- | ---: | ---: | ---: | ---: | ---: |
| read again | 4 | 36 | 52 | 80 | 664 |
| read once | 61 | 31 | 13 | 7 | 17 |

**0.9** keeps 89 % of what is read again and 19 % of what is not, most of it
real: titles shown for a second, words on a suit or a hull. What the cut loses
of a caption is mostly its fades, its other frames being read surely.

Against the multimodal model's reading of the same pictures, whole for the
news and in segments for the documentary:

| | news, 0:57 | documentary, 12:06 |
| --- | ---: | ---: |
| frames read | 35 | 450 |
| texts the model lists | 4 | 48 |
| read here, whole or in part | 4 | 32 |
| words of them read here | all | 237 of 312 |
| elements here | 12 | 101 |

Both lists are readings, not a truth. The sixteen not read here are mostly a
logo or a word painted on a hull, a suit or a crate. The other elements here
are text the model left out (a timeline's dates, instrument labels, a
channel's logo) and some ten misread: words set in a circle on a mission
patch (`HURMLAEGYNUS`), or caught in a transition (`Hatocone`). A card of
eight lines is up to eight elements here, and one from the model.

Reading the documentary's 450 frames took 40 s, decoding included, and 141 s of
CPU (load 5, four images at once). With the speech heard by Whisper small-q8_0
too, 81 s and 453 s of CPU, against 41 s and 309 s for the hearing alone: the
picture takes about as long as the hearing, a third of the CPU, and doubles the
wait. The news took 6 s for its picture, 5 s for its speech, 12 s for both. The
process peaked at 1.5 GiB with both, 1.1 GiB with the picture alone. On a
machine under a load of 15, an earlier run of both on the documentary took
234 s: Whisper's threads suffer most.

### Frames with no text

Can a frame that shows no text be told before OCR, and skipped? The engine
does part of it already: its detector looks for boxes of text, and its
recogniser reads those boxes alone. A frame with no box costs its detection,
and that is most of what any frame costs.

Measured on the same two films (640 × 360, enlarged to 736 on the short side
for the detector), one frame at a time, one thread a model; frames are decoded
by ffmpeg together:

| | news, 35 frames | documentary, 450 frames |
| --- | ---: | ---: |
| decoded by ffmpeg, as JPEG | 0.2 s | 1.8 s |
| decoded from JPEG | 0.02 s | 0.3 s |
| the pixel test (`looks_like_text`) | 0.01 s | 0.1 s |
| detected | 6.5 s | 76 s |
| recognised | 1.0 s | 10 s |
| frames with no box | 1 | 174 |
| frames with a line of three letters or more read at 0.9 | 29 | 106 |

What would skip some of it, each tried on both films, the elements made by the
same rules from what is left:

| | news | documentary | text lost |
| --- | ---: | ---: | --- |
| every frame read, as it is | 7.5 s | 85 s | |
| skipped where the pixel test finds no text | 1.1 s | 34 s | 10 of 12 elements of the news, 26 of 101 of the documentary |
| skipped where a first detection at 480 finds no box | 9.9 s | 71 s | a `000` of the documentary |
| the same at 368 | 8.9 s | 54 s | `Canada`, twice, and the `000` |
| detected at 600 and not 736 | 4.3 s, for 6.5 s at 736 | 70 s, for 84 s at 736 | `NASA`, the `000`, a word misread |
| detected at 480 | 2.9 s | 44 s | eight words or more, a name caption's among them |
| skipped where no block of 16 pixels changed by 12 levels in 255 since the frame before | none skipped | 4 frames skipped | not read again to see |

The first four rows of times are sums of what each frame took; the two smaller
detectors were run over all the frames, the news at a load of 3, the
documentary while other programs ran (load 3 rising to 10), so its two times
are rough and probably too long. The first table was taken at a load of 3 to 9.

**Nothing is added.** The pixel test is made for documents, ink on paper, and
takes a caption laid over a film for a photograph. A first, smaller detection
pays only in a film with many empty frames, makes one with text in each of them
slower, and loses text. A smaller detector saves on both, and loses words that
are there. Frames are looked at where the picture changes, so in a film hardly
two are alike; a recorded slide show, where they are, was not measured.

Whether a frame goes to a **model** is another matter: a call is billed. With
`--split=frames` and a model, one goes where OCR kept no text, and the pixel
test finds some. Of the documentary's 116 frames kept for that, 25 went; in 14
of them OCR had found no word, sure or not. Looked at one by one, eleven show
nothing to read (faces, a launch pad, an orbit), two a name painted on a hull,
in part, and one screens too small to read. So a frame OCR finds no word in is
not sent, and 11 go. What that leaves out is what those last three show.

## Keeping times near the frames

The model gives the times of what it hears, and on a long sound they drift.
The sound of the same 12 minutes, read by `gemini-3-flash-preview` and
compared with a transcript by Whisper, turn by turn:

| parts | error, median | error, largest |
| --- | --- | --- |
| whole, as ADTS | 1.5 s | 79 s early |
| whole, as M4A | 52 s | 125 s early |
| 300 s | 0.8 s | 5 s |
| 240 s | 1.4 s | 20 s early |
| 180 s | 0.9 s | 4 s |
| 120 s | 0.5 s | 11 s |
| 60 s (4 minutes of it, twice) | 0.3 s | 1 s |

With parts of a minute, the whole video read with `--split=frames` came back
within 1.3 s, where it had been 125 s early.

Nothing is misplaced here: the one part starts at zero, and the same samples
in two containers drift by different amounts. The times of a part start
again at its offset, so short parts bound the error. Beside frames, where a
time says which picture the words go with, the sound is cut into parts of a
**minute**, for some 8 % more prompt tokens. A video sent whole or in
segments does not drift (under 1.1 s): the model has its pictures to time by.

A recording that is **sound alone** keeps parts as long as a request takes,
and its times can drift. Cutting it shorter costs something else: a speaker
nobody names is numbered afresh in each part. `--max-part-seconds 60` asks
for it.

## Samples for Whisper

`Ffmpeg::pcm` gives the sound track chosen as 16 kHz mono 32-bit floats, read
from ffmpeg's output as the engine asks for them
([speech engines](speech-engines.md)). Nothing is written to disk, and a pipe
that is full has ffmpeg wait, so memory does not grow with the recording.
Where a container's packets leave a hole, or the sound starts after the
picture, silence is put in its place (`aresample=async=1:first_pts=0`): a
time heard is the recording's.

ffmpeg reports damage and reads on. `fdoc` counts what it reports, hears what
was decoded, and says of a recording that decodes to two seconds less than it
states, with errors, that it was cut short. Of an MP3, a WAV or an AVI cut
short ffmpeg reports nothing: the size a WAV or an AVI states tells, the frames
an MP3 counts, and else a
recording that decodes to less than it states is said to
(`SoundShorterThanStated`). One timed here by its own packets, an FLV or an Ogg,
states nothing more than it holds, and gives no sign. One stopped by its time or memory
limit is an error, not a shorter reading.

Each container and codec is tested against a tone whose frequency and length
are measured in what comes out: PCM, FLAC, MP3, AAC, HE-AAC, Vorbis, Opus,
AC-3, MP2 and WMA, in WAV, AIFF, MP4, QuickTime, 3GP, Ogg, Matroska, WebM,
AVI, MPEG transport and program streams, FLV and ASF. The HE-AAC file is
signalled as such and has no replicated upper band, for want of a free
encoder: the band's reconstruction is ffmpeg's and is not checked here.
