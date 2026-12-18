# Speech engines: a model or Whisper

A recording's speech can be heard two ways ([Audio and
video](../inputs/audio-video.md)): by one call to a multimodal model, or on
the machine by Whisper (`--transcribe whisper`, a build with the `whisper`
feature). This note says what each gives and costs, as measured, so that a
deployment can choose.

## What each hears

| | multimodal model (Gemini) | Whisper |
| --- | --- | --- |
| speech, word for word | yes | yes |
| who speaks | `Speaker 1`, `Speaker 2`, or the name the recording says | **no**: Whisper does not tell voices apart; turns name nobody |
| where a turn ends | where the voice changes | at a pause, or at a sentence past the turn builder's length |
| text on the screen, shots | yes, and shots when asked | **no**: the picture is not read (`PictureNotRead`) |
| hesitations ("uh", "is is") | written, as asked | mostly left out |
| numbers | as words or digits, the model's choice | digits ("at 9", "2030, 2040") |
| times | `MM:SS.mmm` the model writes, checked against the duration | the decoder's, to 10 ms; with the detector, where the speech starts |
| what leaves the machine | the whole file, to the provider | nothing |
| cost | about 32 tokens a second of audio, 300 of video, billed | the machine's CPU |
| the same file twice | may differ | the same text (same build, model and settings: measured) |
| formats | every container and codec the provider takes | what symphonia decodes: no Opus, HE-AAC or 5.1 AAC, AC-3, DTS, WMA; no AVI, MPEG-TS/PS, FLV, ASF |
| limits | one inline request of 20 MB (about 15 MB of file); an hour of audio, 45 minutes of video | `whisper.max_minutes` (four hours by default); memory bounded by a ten-minute window |

So the model is the reader of a recording **as a document**: speakers,
slides, captions burnt into the picture. Whisper is the reader of its
**speech** where nothing may leave the machine, where no provider is
configured, or where the volume makes billing matter, and it takes files of
any size the model's inline request refuses.

## Measured

Two recordings, both third-party and kept out of this repository: a news
report of 2:17 (MP3, four voices, read and interviewed speech) and a
documentary extract of 0:57 (MP4, H.264 and AAC, one narrator, with titles
on the screen). The reference is the model call's reading of each
(`gemini-3-flash-preview`, on the Gemini API), and faster-whisper with
`small.en` beside it. Word error rate is counted on words in lower case,
punctuation, speaker labels and on-screen text removed, number words
written as digits; against the model, it counts the hesitations the model
writes and Whisper leaves out, so it overstates Whisper's errors.

Measured 2026-12-18 on one machine: 12 cores, Linux, `fdoc` release build
(`GGML_NATIVE` on), `whisper.threads = 4`, five beams unless said, **the
machine shared with other builds** (load average 16 to 28 on 12 cores).
Times are the best of two runs and vary by up to two times between runs;
peak memory is the process's resident peak and does not vary.

### The report (2:17, 440 words)

| | wall | peak memory | model file | words wrong, vs the model | vs faster-whisper |
| --- | ---: | ---: | ---: | ---: | ---: |
| model call (Gemini) | 7.1 s | (the provider) | | — | 3.0 % |
| tiny | 10.4 s | 267 MiB | 74 MiB | 6.8 % | 4.2 % |
| tiny, detector | 4.8 s | 279 MiB | | 3.9 % | 1.2 % |
| base | 9.3 s | 398 MiB | 141 MiB | 4.1 % | 2.1 % |
| base, detector | 8.3 s | 408 MiB | | 4.1 % | 2.6 % |
| base, detector, greedy | 5.2 s | 363 MiB | | 4.8 % | 2.8 % |
| small | 30.2 s | 908 MiB | 465 MiB | 4.3 % | 1.6 % |
| small, detector | 32.6 s | 918 MiB | | 3.6 % | 2.1 % |
| small, detector, greedy | 16.6 s | 802 MiB | | 3.4 % | 2.1 % |

On a less loaded run of the same build (eight threads, load about 25),
tiny took 3.2 s, base 5.5 s (4.7 s with the detector) and small 53 s
without the detector, 13.7 s with it: without it, small spent most of
its time retrying stretches at higher temperatures.

### The extract (0:57, 142 words)

| | wall | peak memory | words wrong, vs the model | vs faster-whisper |
| --- | ---: | ---: | ---: | ---: |
| model call (Gemini) | 6.1 s | (the provider) | — | 2.1 % |
| tiny | 2.4 s | 260 MiB | 3.5 % | 1.4 % |
| tiny, detector | 2.4 s | 267 MiB | 2.8 % | 2.1 % |
| base | 4.4 s | 390 MiB | 2.1 % | 0 |
| base, detector | 3.9 s | 397 MiB | 2.1 % | 0 |
| base, detector, greedy | 2.6 s | 353 MiB | 2.8 % | 0.7 % |
| small | 10.6 s | 901 MiB | 2.1 % | 0 |
| small, detector | 18.4 s | 908 MiB | 2.1 % | 0 |
| small, detector, greedy | 13.4 s | 791 MiB | 2.1 % | 0 |

The model's reading of the extract also gave four titles shown on the
screen, which Whisper does not read.

### Every model, the detector on

A second session, the same build rebuilt at the branch's head, the
detector on, four threads, five beams, two runs each. The machine was
still shared, less: the load average (one minute, at the run's start) is
given beside each time, because it is what the time depends on most. Each
pair of runs gave the same text; their times differed by up to 19 times
(base on the report: 5.8 s at load 6, 109 s at load 21).

| report (2:17) | wall, run 1 (load) | wall, run 2 (load) | peak memory | vs the model | vs faster-whisper |
| --- | ---: | ---: | ---: | ---: | ---: |
| tiny | 3.4 s (6.6) | 3.3 s (6.3) | 277 MiB | 3.9 % | 1.2 % |
| base | 5.8 s (6.3) | 109 s (21.0) | 408 MiB | 4.1 % | 2.6 % |
| small | 22.3 s (21.8) | 34.3 s (18.9) | 918 MiB | 3.6 % | 2.1 % |
| medium | 78.8 s (16.3) | 88.7 s (11.4) | 2,283 MiB | 3.4 % | 1.2 % |
| large-v3-turbo | 75.7 s (10.5) | 60.2 s (8.5) | 2,060 MiB | 2.7 % | 1.6 % |

| extract (0:57) | wall, run 1 (load) | wall, run 2 (load) | peak memory | vs the model | vs faster-whisper |
| --- | ---: | ---: | ---: | ---: | ---: |
| tiny | 1.6 s (6.6) | 1.6 s (6.3) | 267 MiB | 2.8 % | 2.1 % |
| base | 79.4 s (6.0) | 11.0 s (24.3) | 397 MiB | 2.1 % | 0 |
| small | 13.6 s (21.1) | 32.4 s (16.1) | 907 MiB | 2.1 % | 0 |
| medium | 38.0 s (13.3) | 33.1 s (13.4) | 2,272 MiB | 1.4 % | 0.7 % |
| large-v3-turbo | 36.6 s (11.1) | 35.8 s (8.4) | 2,047 MiB | 2.1 % | 0 |

(The base extract's 79 s, started at load 6, is not a misprint: other
builds started during it, and its user time was 159 s against 31 s in the
other run, whisper.cpp's threads spinning while they waited for a core.)

### Other languages, and noise

Public-domain LibriVox recordings (not in this repository): three minutes
of a French reading (*Les anciens canadiens*, chapter 1), three of a
German one (Storm, *Der kleine Häwelmann*), three of an English one
(Dickens, *Bleak House*, chapter 1), and the same English three minutes
with pink noise mixed in at about +4.5 dB signal to noise. The reference is
the model's reading of each (`gemini-3-flash-preview`), of the clean
English for the noisy one; the words are compared in lower case, accents
kept. Detector on, four threads, load 3 to 13.

| | base | small | medium | large-v3-turbo | wall, small (load) |
| --- | ---: | ---: | ---: | ---: | ---: |
| French | 16.3 % | 7.9 % | | 4.9 % | 77.5 s (3.7) |
| German | 8.5 % | 5.5 % | | 6.5 % | 21.5 s (5.5) |
| English, clean | 6.2 % | 6.4 % | 3.6 % | 4.6 % | 22.3 s (5.8) |
| English, noisy | 10.5 % | 5.4 % | 5.4 % | 4.9 % | 20.7 s (5.8) |

- **Language detection** heard `fr` and `de` from the first 30 seconds
  with every model tried. `--whisper-language fr` (or `de`) gave the same text,
  word for word, as detection.
- **A wrong `--whisper-language`** is obeyed and recorded: the French
  heard as `en` by small came out in French all the same (22.8 % of the
  words wrong, against 7.9 %), and the reading says `language: "en"`,
  the language asked, not checked. Leave it at `auto` unless the
  language is known.
- **Base is not enough for French**: one word in six wrong (names,
  liaisons); small halves it, large-v3-turbo cuts it further. German held
  better with base.
- **Noise** at +4.5 dB cost base four points (6.2 to 10.5 %) and medium
  two (3.6 to 5.4 %), small and large-v3-turbo nothing measurable; the
  model's reading of the noisy file differed from its reading of the clean
  one by one word in 390. With small on the noisy file, the detector took
  the same time and left 5.4 % wrong against 7.4 % without it.

### A Lambda's share, and a file of gigabytes

A function's resources stood in for by a cgroup: `systemd-run
-p MemoryMax=2G -p CPUQuota=100%` (or `200%`), `whisper.threads` set to
match, detector on, the first 15 minutes of the English reading (MP3).

| 15:00 of speech | 1 CPU, 2 GB | 2 CPUs, 2 GB | peak memory |
| --- | ---: | ---: | ---: |
| tiny | 51.9 s (load 3.5) | 43.3 s (load 6.6) | 348 MiB |
| base | 112.8 s (load 14.2) | 58.1 s (load 12.8) | 478 MiB |
| base, no detector | 91.0 s (load 9.3) | | 444 MiB |
| small | | 155.1 s (load 4.5) | 1,004 MiB |

All fit in 900 seconds with room: at one CPU base hears about eight times
faster than the speech plays, so at that speed 900 s would hold about two
hours of speech (reckoned, not run), less sound that is not speech, which
takes longer. Medium (2.3
GiB) and large-v3-turbo (2.1 GiB) do not fit in 2 GB.

The file is read whole before it is heard (the window bounds the
*decoded* sound, not the file). A WAV of 1.42 GiB (2:11:52, 48 kHz stereo)
was heard by tiny under a 2 GB cap at a peak of 1,816 MiB, in 171 s; one of
1.70 GiB (2:38) was killed under 2 GB and heard under 4 GB at a peak of
2,095 MiB, in 266 s. Peak memory is the file plus some 360 MiB: a
recording is heard only where its file fits in memory beside the model.

### What the numbers say

- **Words.** From base up, Whisper writes what the model writes within
  2 to 4 % of the words, most of the difference being hesitations and
  numbers set as digits. Tiny loses more ("silver rise" for "sea level
  rise", "20, 30, 20, 40" for "2030, 2040"); tiny and base hear "ways to
  protect" as "waste to protect", small does not. Base was as good as
  small on these two recordings; on French and on noise it was not (see
  [other languages, and noise](#other-languages-and-noise)). Medium and
  large-v3-turbo wrote 1.4 to 3.4 % of the words otherwise than the model,
  the fewest on the report, at one to four times small's time and 2.0 to
  2.3 GiB.
- **Times.** With the detector, the first turn starts at 3.58 s, where the
  model places it (0:03); without it, at 0:00: Whisper times the stretch it
  heard, silence before the speech included. Turns are longer than the
  model's, which cuts at each change of voice: the report is two or three
  turns, against the model's four, of three speakers.
- **Speed.** Base heard these recordings 13 to 29 times faster than they
  play and small 3 to 10 times, on a loaded machine; the model call took 6 to 7 s
  whatever the length, but is one request of at most 15 MB.
- **Greedy decoding** (`whisper.beam_size = 1`) was 27 to 49 % faster, for
  three words more wrong in 440 with base and none with small; five beams
  stay the default, as in whisper.cpp's own command line.
- **The detector** cut tiny's errors on the report from 6.8 to 3.9 % and
  made small four times faster on it in the less loaded run (13.7 s against
  53 s); on base it changed little. It costs about 10 MiB. It lost one word once ("risk", at the join of two
  stretches of speech, small with five beams).
- **Memory** is the model file, whisper.cpp's state (about 110 MiB tiny,
  175 base, 380 small), the file read and one window of sound. The report
  repeated 26 times (59:46, an 86 MB MP3) was heard by base with the
  detector in 2:02 at a peak of 572 MiB, against 408 MiB for 2:17: the
  difference is the file held and a ten-minute window (38 MB of samples,
  and the detector's copy of its speech), not the hour's 230 MB. Its every
  repetition's last sentence was heard, 23 of 26 first sentences word for
  word (the others at a join), 98 % of the words of 26 times one hearing.

## Choosing

- Speakers, slides or titles matter, the file fits one request, and the
  recording may be sent: **the model**.
- Nothing may leave the machine, or there is no provider: **Whisper base
  with the detector** for English; **small** for other languages or hard
  sound; large-v3-turbo where 2 GiB and the time are there.
- A recording past 15 MB or an hour: **Whisper**, or cut it for the model.
- Lambda (900 s): base and the detector (small with two vCPUs),
  `whisper.threads` the vCPUs the function has, and `whisper.max_minutes`
  what it hears in 900 s with a margin: measured, 15 minutes took base
  113 s on one CPU ([above](#a-lambdas-share-and-a-file-of-gigabytes)).
  A file must fit in the function's memory beside the model.

## How it is built

- `fluree-doc-speech` holds the engine interface (`SpeechEngine`: 16 kHz
  mono `f32` samples in, segments with start, end and text out, and the
  language), the walk over windows (`transcribe`), and behind features the
  decoder (`decode`: symphonia, rubato) and Whisper (`whisper`:
  whisper-rs 0.16, whisper.cpp 1.8.3). Engines are interchangeable: a test
  engine, or another recogniser, hears through the same walk.
- `fluree-doc-media` places what was heard (`hear::place_heard`) as it
  places a model's answer, through the transcript reader's turn builder, so
  a turn is the same element from either.
- The walk decodes a window (ten minutes), hears it, and keeps its
  segments; a window's last segment, if it starts in the window's second
  half, is dropped and the next window starts at it, so a sentence cut by
  the window is heard whole. The language detected in the first window is
  kept for the rest.
- whisper.cpp applies its voice activity detector only in the call that
  owns its context, not in the one on a separate state that whisper-rs
  uses, so the detector is run here: its stretches of speech, widened by
  200 ms and joined with 100 ms of silence between, are heard as one
  sound, and the times mapped back. A stretch Whisper rates as no speech
  (over 0.9, or over 0.6 with words it doubts) is dropped, as OpenAI's
  reference transcriber does; whisper.cpp keeps them. A window quieter
  than -60 dBFS throughout is not heard at all, and no 30-second stretch is
  heard with the text of the one before as its prompt, which made Whisper
  repeat a sentence into the silence after it.
- The model file is checked against a pinned SHA-256 before it is loaded,
  read through the handle that was hashed, as the OCR models are. Models
  are fetched by `tools/whisper-assets/fetch.py`, never built in or
  committed.
