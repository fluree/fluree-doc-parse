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
| text on the screen, shots | yes, and shots when asked | not by Whisper: the text by [OCR of the frames](ffmpeg.md#reading-the-text-of-frames) beside it; no shot |
| hesitations ("uh", "is is") | written, as asked | mostly left out |
| numbers | as words or digits, the model's choice | digits ("at 9", "2030, 2040") |
| times | `MM:SS.mmm` the model writes, checked against the duration | the decoder's, to 10 ms; with the detector, where the speech starts |
| what leaves the machine | the whole file, to the provider | nothing |
| cost | about 32 tokens a second of audio, 300 of video, billed | the machine's CPU |
| the same file twice | may differ | the same text (same build, model and settings: measured) |
| formats | every container and codec the provider takes | what the [ffmpeg installed](ffmpeg.md) decodes: in practice all of them |
| limits | one inline request of 20 MB (about 15 MB of file); an hour of audio, 45 minutes of video | `whisper.max_minutes` (four hours by default); memory bounded by a ten-minute window |

So the model is the reader of a recording **as a document**: speakers,
slides, captions burnt into the picture. Whisper is the reader of its
**speech** where nothing may leave the machine, where no provider is
configured, or where the volume makes billing matter, and it takes files of
any size the model's inline request refuses.

## Measured

Six recordings, none in this repository. Two are third-party, both in stereo:
a news **report** of 2:17 (MP3, four voices, read and interviewed speech) and a
documentary **extract** of 0:57 (MP4, H.264 and AAC, one narrator, with titles
on the screen). Four are three minutes of public-domain LibriVox readings:
**French** (*Les anciens canadiens*, chapter 1), **German** (Storm, *Der kleine
Häwelmann*), **English** (Dickens, *Bleak House*, chapter 1), and the same
English with pink **noise** mixed in at about +4.5 dB signal to noise.

The reference is the model call's reading of each (`gemini-3-flash-preview`,
on the Gemini API; of the clean English for the noisy one), and for the first
two faster-whisper with `small.en` beside it. Words are compared in lower
case, accents kept, punctuation, speaker labels and on-screen text removed; in
the first two, number words are written as digits. Against the model, the count
includes the hesitations it writes and Whisper leaves out, so it overstates
Whisper's errors.

These are small measurements: **one extract a language**, one voice each but
the report, and a reference that is **a model's reading, not a person's
transcript**. A difference of a point or less says nothing.

### Every model

Measured 2026-12-18 on one machine: 12 cores, Linux, `fdoc` release build
(`GGML_NATIVE` on), the sound decoded by ffmpeg 8.0.1 with its [channels
averaged](ffmpeg.md#mixing-channels), the detector on, five beams,
`whisper.threads = 4`, one hearing at a time and no build running. Each model
heard each recording twice, in two passes over all of them; both gave the same
text, in times within 2 % of each other. The load average at the start of a
run was 1.3 to 4.5, most of it the run before.

Words otherwise than the model's reading, in %:

| | tiny | base | small | small-q8_0 | small-q5_1 | medium | large-v3-turbo |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| report | 4.1 | 4.1 | 4.3 | 3.0 | 3.6 | 3.9 | 3.6 |
| report, against faster-whisper | 1.9 | 1.9 | 1.6 | 2.1 | 1.4 | 1.4 | 1.2 |
| extract | 2.1 | 2.8 | 1.4 | 2.1 | 2.1 | 1.4 | 2.1 |
| extract, against faster-whisper | 1.4 | 0.7 | 0.7 | 0 | 0 | 0.7 | 0 |
| French | 31.2 | 20.0 | 8.4 | 7.9 | 8.2 | 4.7 | 5.1 |
| German | 12.5 | 8.8 | 5.5 | 5.5 | 6.9 | 6.5 | 6.0 |
| English | 6.2 | 5.1 | 6.2 | 6.2 | 5.9 | 3.6 | 4.9 |
| English, noisy | 16.7 | 11.0 | 5.6 | 5.6 | 8.5 | 7.4 | 4.6 |

Wall time in seconds, the faster of the two passes. The last row is the first
15 minutes of the English reading, held to 2 CPUs and 2 GB, with two threads:

| | tiny | base | small | small-q8_0 | small-q5_1 | medium | large-v3-turbo |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| report (2:17) | 3.4 | 5.7 | 15.7 | 15.0 | 19.3 | 44.9 | 54.5 |
| extract (0:57) | 1.6 | 2.9 | 8.8 | 6.8 | 7.9 | 25.5 | 27.0 |
| French (3:00) | 5.3 | 8.1 | 21.1 | 20.1 | 25.1 | 61.2 | 87.8 |
| German (3:00) | 5.5 | 8.4 | 21.1 | 21.5 | 23.4 | 55.7 | 79.7 |
| English (3:00) | 3.9 | 6.4 | 20.2 | 19.1 | 22.5 | 58.7 | 94.2 |
| English, noisy (3:00) | 3.9 | 6.5 | 18.3 | 17.3 | 20.6 | 54.2 | 78.0 |
| 15:00, 2 CPUs, 2 GB | 28.4 | 50.3 | 152.1 | 145.3 | 178.4 | not run | not run |

Peak resident memory of `fdoc` in MiB; ffmpeg's own 16 are beside it:

| | tiny | base | small | small-q8_0 | small-q5_1 | medium | large-v3-turbo |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| model file | 74 | 141 | 465 | 252 | 181 | 1,463 | 1,549 |
| extract (0:57) | 270 | 399 | 910 | 697 | 626 | 2,274 | 2,050 |
| report (2:17) | 281 | 410 | 920 | 708 | 637 | 2,285 | 2,063 |
| the three-minute readings, the most | 287 | 415 | 926 | 713 | 642 | 2,290 | 2,068 |
| 15:00, 2 CPUs, 2 GB | 353 | 482 | 994 | 783 | 727 | | |

The model call took 7.1 s for the report and 6.1 s for the extract, measured
earlier the same day. Its reading of the extract also gave four titles shown
on the screen, which Whisper does not read.

### Small, quantized

whisper.cpp's author also publishes small with its weights in 8 bits
(`small-q8_0`) and in 5 (`small-q5_1`).

- **`small-q8_0` is the one to take.** It is the smallest that keeps small's
  words: within a point of small everywhere but on the report, where it is
  nearer the model by 1.3. It takes small's time or a little less, half its
  file and 210 MiB less.
- **`small-q5_1` is not.** It loses words in German and in noise ("person on
  this" for "parsimonious"), and is slower than `small-q8_0` on this CPU by a
  tenth to three tenths, for 70 MiB less.
- **Medium and large-v3-turbo are better in French**, 4.7 and 5.1 % of the
  words against 7.9, and closer in clean English; in German neither is. Medium
  takes 2.6 to 3.8 times `small-q8_0`'s time and large-v3-turbo 3.6 to 4.9
  times, each in 2 GiB or a little more.

### Without the detector, and greedy

An **older** session: the sound was decoded by another decoder, and the machine
was shared with other builds (load average 16 to 28 on 12 cores), so these
times compare with each other, loosely, and not with the ones above. Four
threads, the better of two runs; memory does not vary. "Detector" is this
session's own run with the settings above.

| | | detector | no detector | detector, greedy |
| --- | --- | ---: | ---: | ---: |
| report, words vs the model | tiny | 3.9 % | 6.8 % | |
| | base | 4.1 % | 4.1 % | 4.8 % |
| | small | 3.6 % | 4.3 % | 3.4 % |
| report, wall | tiny | 4.8 s | 10.4 s | |
| | base | 8.3 s | 9.3 s | 5.2 s |
| | small | 32.6 s | 30.2 s | 16.6 s |
| report, peak memory | tiny | 279 MiB | 267 MiB | |
| | base | 408 MiB | 398 MiB | 363 MiB |
| | small | 918 MiB | 908 MiB | 802 MiB |
| extract, words vs the model | tiny | 2.8 % | 3.5 % | |
| | base | 2.1 % | 2.1 % | 2.8 % |
| | small | 2.1 % | 2.1 % | 2.1 % |
| extract, wall | tiny | 2.4 s | 2.4 s | |
| | base | 3.9 s | 4.4 s | 2.6 s |
| | small | 18.4 s | 10.6 s | 13.4 s |

On a less loaded run of the same build (eight threads, load about 25), small
took 53 s on the report without the detector and 13.7 s with it: without it,
it spent most of its time retrying stretches at higher temperatures.

### Other languages, and noise

- **Language detection** heard `fr` and `de` from the first 30 seconds
  with every model tried. With the detector, tiny, base and `small-q8_0` told
  `fr`, `de` and `en` of these recordings, also behind a minute of a chord or
  of pink noise, and told nothing of the chord or the noise alone. Without it,
  base took the chord for `en` and the noise for `nn`, and `small-q8_0` for
  `la` and `nn`, each over half sure: so the language that chooses subtitles is
  told only with the detector. `--whisper-language fr` (or `de`) gave the same text,
  word for word, as detection.
- **A wrong `--whisper-language`** is obeyed and recorded: the French
  heard as `en` by small came out in French all the same, with three times as
  many words wrong (an older run: 22.8 % against 7.9 %), and the reading says `language: "en"`,
  the language asked, not checked. Leave it at `auto` unless the
  language is known.
- **Base is not enough for French**: one word in five otherwise than the
  model's (names, liaisons), against one in twelve with small and one in
  twenty with medium or large-v3-turbo. It loses three points to small in
  German, and is as good in clean English.
- **Noise** at +4.5 dB cost tiny ten points, base six and medium four, small,
  `small-q8_0` and large-v3-turbo nothing measurable, small-q5_1 under three;
  the model's reading of the noisy file differed from its reading of the clean
  one by one word in 390. In an older run, small on the noisy file took the
  same time with the detector and without, and left 5.4 % of the words wrong
  with it against 7.4 % without.

### Threads

Measured 2026-12-19 on the same machine (12 logical cores, 6 physical), the
English report, with the detector, the better of two runs. "Busy" is that many
processes doing nothing but counting. The text is the same in every run.

| base, threads | idle | 4 busy | 12 busy |
| ---: | ---: | ---: | ---: |
| 1 | 16.2 s | 17.7 s | 28.3 s |
| 2 | 9.4 s | 13.5 s | 32.4 s |
| 4 | 5.9 s | 9.1 s | 50.1 s |
| 6 | 5.1 s | 6.5 s | not done in 240 s |
| 8 | 5.0 s | 6.4 s | not done in 240 s |

whisper.cpp's threads share each step and spin until the last is done: where a
core is taken from one, all wait. Past four, threads gain a seventh on an idle
machine and lose everything on a full one, so the default is **half the cores,
four at most**. The 8-bit small gains more from eight: 13.1 s against 17.3 s
with four, a quarter less, on the idle machine (2026-12-19).

One recording is heard at a time, so a batch of recordings keeps that default:
its other workers wait for their turn. Where it reads other files too, whose
work takes the cores, it is **two**.
Nothing here tells what a machine of another size does: `whisper.threads`
sets it.

The detector takes **one thread**, whatever is set. It hears a thirtieth of a
second at a time, too little to share: on 240 s of sound, four threads took
0.30 s on an idle machine and over 45 s beside 4 busy processes, where one
took under a second.

### A Lambda's share, and a file of gigabytes

A function's resources stood in for by a cgroup: `systemd-run
-p MemoryMax=2G -p CPUQuota=200%`, `whisper.threads` set to match, detector on,
the first 15 minutes of the English reading (MP3). At 2 CPUs the five models
that fit took 28 s (tiny) to 178 s (`small-q5_1`), `small-q8_0` 145 s, as in
the tables [above](#every-model).

At **1 CPU**, an older run on a loaded machine, not measured again:

| 15:00 of speech, 1 CPU, 2 GB | wall (load) |
| --- | ---: |
| tiny | 51.9 s (3.5) |
| base | 112.8 s (14.2) |
| base, no detector | 91.0 s (9.3), peak 444 MiB |

All fit in 900 seconds with room: at one CPU base heard about eight times
faster than the speech plays, so at that speed 900 s would hold about two
hours of speech (reckoned, not run), less sound that is not speech, which
takes longer. Medium (2.2 GiB) and large-v3-turbo (2.0 GiB, with nothing left
for ffmpeg and the window of a longer recording) do not fit in 2 GB.

The file is not held: ffmpeg reads it by its path, and `fdoc` maps it to
read its container. A WAV of 3.26 GiB (1:41:08, 96 kHz stereo, 24 bits) was
heard by tiny, detector on, under a 2 GB cap in 148 s (an older run, load 13): `fdoc`
itself took 348 MiB, ffmpeg 16 MiB. The cgroup filled to its 2 GB with the
file's pages, which the kernel takes back as it needs them, and nothing was
killed. A tool that counts resident memory counts those pages too. Before
this, when the file was read whole, one of 1.70 GiB was killed under the same
cap.

### What the numbers say

- **Words.** On the report and the extract every model writes what the
  multimodal model writes within 1 to 4 % of the words, most of the difference
  being hesitations and numbers set as digits: these two do not tell the
  models apart, though tiny and base hear "ways to protect" as
  "waste to protect" and "waste, protect".
  The [other readings](#other-languages-and-noise) do: in French and in noise,
  tiny and base lose two to four times the words small does.
- **Times.** With the detector, the first turn of the report starts at 0:03,
  as the model places it, with every model; without it (older runs), at 0:00:
  Whisper times the stretch it heard, silence before the speech included.
  Turns are longer than the model's, which cuts at each change of voice: the
  report is two or three turns, against the model's four, of three speakers.
- **Speed.** With four threads, base heard these recordings 19 to 28 times
  faster than they play, `small-q8_0` 8 to 10 times, medium 2 to 3 and
  large-v3-turbo about 2; the model call took 6 to 7 s for the two it was timed
  on, but is one request of at most 15 MB. Other work on the machine slows
  Whisper far more than its share, its threads spinning while they wait for
  each other: base on the report, 5.7 s here, once took 109 s at load 21.
- **Greedy decoding** (`whisper.beam_size = 1`) took 27 to 49 % less time in
  the [older session](#without-the-detector-and-greedy), for three words more
  wrong in 440 with base and none with small; five beams stay the default, as
  in whisper.cpp's own command line.
- **The detector**, in that session, cut tiny's errors on the report from 6.8
  to 3.9 % and made small four times faster on it in the less loaded run; on
  base it changed little. It costs about 10 MiB. It can lose a word at the join
  of two stretches of speech: "risk" on the report, with small, then and now.
- **Memory** is the model file, what is held beside it (whisper.cpp's state,
  its detector and the process: up to 240 MiB with tiny, 300 base, 500 small,
  570 large-v3-turbo, 880 medium, which is what a
  [batch](../reference/limits.md#batches) sets aside) and one window of sound: 15 minutes take 65 to 85 MiB
  more than three. In an older run, the report
  repeated 26 times (59:46, an 86 MB MP3) was heard by base with the
  detector in 2:02 at a peak of 572 MiB, against 408 MiB for 2:17, when
  the file was still held: the difference is the file and a ten-minute window (38 MB of samples,
  and the detector's copy of its speech), not the hour's 230 MB. Its every
  repetition's last sentence was heard, 23 of 26 first sentences word for
  word (the others at a join), 98 % of the words of 26 times one hearing.

## Choosing

- Speakers, slides or titles matter, the file fits one request, and the
  recording may be sent: **the model**.
- Nothing may leave the machine, or there is no provider: **Whisper
  `small-q8_0` with the detector** ([why](#small-quantized)). Base is two to
  three times faster and as good on clear English, and loses words in other
  languages and in noise. For French, medium or large-v3-turbo is better where
  2 GiB or more and three to five times the time are there.
- A recording past 15 MB or an hour: **Whisper**, or cut it for the model.
- Lambda (900 s): base and the detector (`small-q8_0` with two vCPUs),
  `whisper.threads` the vCPUs the function has, and `whisper.max_minutes`
  what it hears in 900 s with a margin: 15 minutes took base 113 s on one CPU
  and `small-q8_0` 145 s on two
  ([above](#a-lambdas-share-and-a-file-of-gigabytes)).
  The function needs an ffmpeg: a layer, or an image that holds one.

## How it is built

- `fluree-doc-speech` holds the engine interface (`SpeechEngine`: 16 kHz
  mono `f32` samples in, segments with start, end and text out, and the
  language), the walk over windows (`transcribe`), the language of a
  recording's first speech (`detect_language`), and behind a feature
  Whisper (`whisper`: whisper-rs 0.16, whisper.cpp 1.8.3). Engines are interchangeable: a test
  engine, or another recogniser, hears through the same walk.
- `fluree-doc-media` decodes the sound track chosen, through
  [ffmpeg](ffmpeg.md), as samples read from a pipe as the engine asks for
  them: ffmpeg waits while the engine hears, and neither the file nor its
  sound is held.
- `fluree-doc-media` places what was heard (`hear::place_heard`) as it
  places a model's answer, through the transcript reader's turn builder, so
  a turn is the same element from either.
- The walk decodes a window (ten minutes), hears it, and keeps its
  segments; a window's last segment, if it starts in the window's second
  half, is dropped and the next window starts at it, so a sentence cut by
  the window is heard whole. The language detected in the first window that
  holds speech is kept for the rest.
- whisper.cpp applies its voice activity detector only in the call that
  owns its context, not in the one on a separate state that whisper-rs
  uses, so the detector is run here: its stretches of speech, widened by
  200 ms and joined with 100 ms of silence between, are heard as one
  sound, and the times mapped back. Whisper often times a sentence from the
  end of the one before: a start that falls at a stretch's end is the start of
  the next stretch, and an end at a stretch's start the end of the one before. A stretch Whisper rates as no speech
  (over 0.9, or over 0.6 with words it doubts) is dropped, as OpenAI's
  reference transcriber does; whisper.cpp keeps them. A window quieter
  than -60 dBFS throughout is not heard at all, and no 30-second stretch is
  heard with the text of the one before as its prompt, which made Whisper
  repeat a sentence into the silence after it.
- The model file is checked against a pinned SHA-256 before it is loaded,
  read through the handle that was hashed, as the OCR models are. Models
  are fetched by `tools/whisper-assets/fetch.py`, never built in or
  committed.
