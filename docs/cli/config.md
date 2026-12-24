# config

```bash
fdoc config gemini --credentials ~/sa-key.json   # set the deep reader up: Vertex AI
fdoc config gemini --api-key-file ~/gemini-key   # or: the Gemini API
fdoc config show                                 # what is set, and is it ready
fdoc config path                                 # which file is in effect
fdoc config init [--global]                      # write a commented template
fdoc config set <key> <value>                    # one key at a time
```

The config says which [mode](../getting-started/modes.md) a run reads in, and
sets up what the modes past `deterministic` need: the OCR assets and a model
reader. Everything else about a parse is deterministic and takes no settings;
that is what makes a parse reproducible on someone else's machine.

**With no `mode` set, `fdoc` reads deterministic and never reaches the
network.** `mode = "vlm"` is what sends pages to a model.

## Setting up Google Vertex AI

You need a service-account key with the **Vertex AI User** role, from
`IAM & Admin > Service Accounts > Keys > Add key > JSON` in the Google Cloud
console.

```bash
fdoc config gemini --credentials ~/Downloads/sa-key.json
```

```
escalation configured in /Users/you/.config/fluree-doc-parse/config.toml
  provider gemini, model gemini-3-flash-preview, project my-project
  mode = "vlm": `fdoc convert <pdf>` sends a model what OCR cannot read
```

It sets `mode = "vlm"`. `vlm` builds on `ocr`, so it also needs the OCR assets
(`ocr.models`, below); the command says so when they are not set.

The key is read and checked here rather than at the first request, so a wrong
file is caught now and not halfway through a batch. The path is stored
absolute — a relative one would resolve against whatever directory the next
run started in.

`--project` overrides the project in the key; `--model` names a different
model.

## Setting up the Gemini API

The same models are served by the Gemini API (Google AI Studio), which takes
an **API key** instead of a service account: create one in Google AI Studio
under *API keys*, and save it alone in a file only you can read.

```bash
chmod 600 ~/gemini-key
fdoc config gemini --api-key-file ~/gemini-key
```

```
escalation configured in /Users/you/.config/fluree-doc-parse/config.toml
  provider gemini on the Gemini API, model gemini-3-flash-preview, key from /Users/you/gemini-key
```

The config names the file, never the key: a config is shown (`fdoc config
show`), copied and shared, and a key in it would travel with it. The file is
read and checked now (a key alone on one line; a JSON file is refused as a
service account's key given to the wrong option), and a file others on the
machine can read is warned about. `--model` names a different model;
`--project` is Vertex AI's and is refused here.

Without a key file in the config, the key may instead be given in
`GEMINI_API_KEY`, the variable Google's own tools read, with the provider
named (`fdoc config set escalation.provider gemini`, and a mode that calls a
model). A credential the config names always wins over the variable: it is
set in a shell for other tools as often as for this one, and the two
services are not interchangeable — they bill, and keep what they are sent,
under their own terms (the Gemini API's free tier may use what it is sent to
improve Google's products; see its pricing page) — so a variable that
happens to be set never moves a deployment configured for Vertex AI onto the
Gemini API. A config naming both a service account's key and a key file is
refused until one is removed; `fdoc config gemini` removes the other when it
sets one.

The key is sent in the `x-goog-api-key` header, never in the URL, which is
what proxies and servers log, and an error message that quotes it has it
replaced by `[redacted]`. Both services take the same request: what is sent
for a page, an image or a recording does not depend on which is configured.

## Where the config lives

Nearest first:

1. `./.fdoc/config.toml`, walking up from the working directory — so a project
   can pin its own settings
2. `$FDOC_HOME/config.toml`
3. the per-user config directory: `~/.config/fluree-doc-parse/config.toml` on
   Linux, `~/Library/Application Support/fluree-doc-parse/` on macOS

`fdoc config path` prints the one in effect. Written files are owner-only
(`0600`), because the file names the path to a private key.

## The file

```toml
mode = "vlm"

[escalation]
provider = "gemini"
model = "gemini-3-flash-preview"
concurrency = 6

[escalation.gemini]
credentials = "/Users/you/sa-key.json"
project = "my-project"          # optional; read from the key when absent
# or, for the Gemini API instead:
# api_key_file = "/Users/you/gemini-key"
```

| key | means |
|---|---|
| `mode` | `deterministic` (the default), `ocr` or `vlm`: see [modes](../getting-started/modes.md). `--mode` and `FDOC_MODE` override it |
| `escalation.provider` | `gemini` is the one this build implements |
| `model` | passed to the provider unchanged |
| `concurrency` | crops read at once |
| `on_column_doubt` | also escalate pages that read across their panels |
| `max_crops` | most crops one document sends; past it the most valuable are read and the rest keep their deterministic reading (default 200, `0` for no limit) |
| `gemini.credentials` | path to the service-account JSON key: Gemini on Vertex AI |
| `gemini.project` | overrides the project named in the key (Vertex AI only) |
| `gemini.api_key_file` | path to a file holding a Gemini API key: the Gemini API. With neither file set, `GEMINI_API_KEY` is read |

## Limits

What one document may take, where the defaults do not suit a deployment:

```toml
[limits]
max_memory = 4096            # MiB (default 2560)
max_work = 268435456         # steps (default)
max_pages = 20000            # pages of a PDF or XPS read (default 10000)
max_render_pixels = 64000000 # pixels a page is rendered with (default)
```

Each is overridden by its `FDOC_MAX_*` variable and its `--max-*` flag
([Environment variables](../reference/env-vars.md#limits)). A key the
table does not know (`max_memroy`), and a value that is not a whole number
(`max_memory = "64"`, `-1`), are warned about on every command, `fdoc
config show` included, and ignored, that limit alone, the rest of the file
read: refused, a typo in a limit would make the whole file unreadable, and
the escalation settings beside it with it. A zero is an error naming where
it was set. `fdoc config show` prints the
limits in effect. What each bounds, and what none does, is in
[Limits](../reference/limits.md#setting-the-limits).

## OCR

```toml
[ocr]
engine = "oar-ocr"
models = "/opt/fluree/assets/ocr"
threads = 1
max_megapixels = 12.5
max_memory = 8192
max_small_regions_per_page = 0
```

| key | means |
|---|---|
| `engine` | the built-in engine that reads pixels in mode `ocr` and `vlm`; `oar-ocr`, the one this build has, is the default |
| `models` | the OCR assets directory (models and ONNX Runtime) |
| `threads` | ONNX Runtime threads per crop read (default 1: a batch runs one per worker) |
| `max_megapixels` | most megapixels the engine reads in one pass (default 12.5, from 1 to 128): a page scanned at 300 dpi or a 12 Mpx photo is read whole, a larger image in overlapping strips, one too wide for them shrunk with a warning. A pass costs about 230 bytes a pixel while it is read ([how an image is sized](ocr.md#how-an-image-is-sized)) |
| `max_memory` | the memory, in MiB, the passes the engine reads at once may take, each counted at about 230 bytes a pixel (default: a third of the memory free, at most 8192); a pass that does not fit waits for others to end, one larger than all of it is read alone ([memory and speed](ocr.md#memory-and-speed)). Env: `FDOC_OCR_MAX_MEMORY` |
| `max_crops` | most crops the engine reads in one document; past it pages read whole come first, then routed regions, then small ones, and a note names how many were left (default 1000, `0` for no limit). Separate from `escalation.max_crops`: a scanned page is one crop, and a model's 200 would leave page 201 of a long scan unread |
| `max_small_regions_per_page` | most small regions (pictures too small for a model's call) the engine reads on one page, the largest first, and a note names how many were left (default `0`: every one is read). Routed regions and pages read whole are always read. Set it where a page's time must be bounded: a drawing's callouts or a paper's figure labels can make a hundred crops of one page, each read on its own. At 8, such a page reads in about a tenth of the time, and a corpus loses about 2.6% of its OCR'd lines, mostly callouts and labels, but some of them a drawing's notes or problems set as images |

`--models` and `--ocr-max-megapixels` override these per run, and
`FDOC_OCR_MODELS` and `FDOC_OCR_MAX_MEGAPIXELS` override the file. Naming an
engine does not turn OCR on; the mode does (`mode = "ocr"`). Unlike the model reader, OCR runs on the
machine and calls nothing outside it.

## Whisper

```toml
transcribe = "whisper"          # or "model"; unset: the model in mode "vlm",
                                # else Whisper where its model is set

[whisper]
model = "/opt/fluree/assets/whisper/ggml-small-q8_0.bin"
vad = "/opt/fluree/assets/whisper/ggml-silero-v6.2.0.bin"
language = "auto"
threads = 4
beam_size = 5
max_minutes = 240
```

| key | means |
|---|---|
| `transcribe` | what hears a recording's speech, `model` or `whisper` (top level, not in `[whisper]`). Unset: the model in mode `vlm` where a provider is configured, else Whisper where `whisper.model` is set. `--transcribe` and `FDOC_TRANSCRIBE` override it |
| `model` | the ggml model file, as `tools/whisper-assets/fetch.py` fetches it, checked against the hash the build pins. `--whisper-model` and `FDOC_WHISPER_MODEL` override it |
| `vad` | the Silero voice activity detector (`fetch.py --vad`): only what holds speech is heard. `FDOC_WHISPER_VAD` overrides it |
| `language` | an ISO 639-1 code, or `auto` (the default). `--audio-language` and `--whisper-language` override it |
| `threads` | whisper.cpp's threads, 1 to 64 (default half the cores, at most 4, and 2 where a batch reads other files than recordings beside it); more [nearly stop on a busy machine](../design/speech-engines.md#threads) |
| `beam_size` | beams searched, 1 (greedy) to 8 (default 5) |
| `max_minutes` | the longest recording heard (default 240): refused where it states more, heard to there where it does not |

Whisper runs on the machine and calls nothing outside it, like OCR. Its
sound is decoded by the ffmpeg of [`[media]`](#recordings). With `model` and
`vad` set, it also tells the [language of a
recording](../inputs/audio-video.md#the-language-of-the-speech) that declares
none, to choose its subtitles, whatever transcribes it. A
build without the `whisper` feature refuses `--transcribe whisper`, and a
config that would choose Whisper, saying so. See [Audio and
video](../inputs/audio-video.md#whisper-on-this-machine).

## Recordings

```toml
[media]
ffmpeg = "/opt/homebrew/bin/ffmpeg"
ffmpeg_timeout_seconds = 3600
ffmpeg_max_memory = 2048
```

| key | means |
|---|---|
| `ffmpeg` | the [ffmpeg you installed](../inputs/audio-video.md#ffmpeg), 5.1 or later, by its absolute path; without it, the one on `PATH`. `FDOC_FFMPEG` overrides it. It is a program `fdoc` runs, so it is read from your own config alone (2 and 3 [above](#where-the-config-lives)): a project's `.fdoc/config.toml` may have come with the folder, and one it names is not run, with a note saying so. `fdoc config set media.ffmpeg` writes it to your own |
| `ffmpeg_timeout_seconds` | the longest one run is waited for (default 3600) |
| `ffmpeg_max_memory` | the memory one run may take, in MiB (default 2048): enforced by the system on Linux and Windows, looked at ten times a second on macOS |

It decodes a video's frames, and a sound no model takes; a recording that
needs neither runs none. `fdoc config show` says which is found.

## Pages that read across their panels

A page laid out as panels side by side under a full-width heading has columns
a page-global whitespace projection cannot see — the heading spans the gutters,
so the projection finds no gap and reading order runs across the panels:

```
The charities I support are extremely important to
What happens to our
me — how do I maximize
child's inheritance
```

`fdoc triage <file>` reports those pages as `COLUMN`, and they do **not**
escalate by default:

```
report  COLUMN  p7 2 column(s) found, 3 gutter(s) visible only in a band covering 57% of rows

COLUMN pages do not escalate by default — `fdoc config set escalation.on_column_doubt true`
```

The default is a measurement, not caution. Over a 200-document corpus of
reports and papers this flags 22 documents, gains less in total than the
heading signal alone, and makes five worse. On layout-heavy material — decks,
brochures, one-pagers — it marks exactly the pages that need it. Nothing on
the page separates the two populations, so it is a fact about a corpus and
lives in a corpus's configuration.

```bash
fdoc config set escalation.on_column_doubt true
```

`fdoc triage` and `fdoc dev render-routed` follow it too, so that they count
and write the crops `convert` in mode `vlm` sends; each says on stderr when the
file made it read pages whole. `FDOC_ESCALATE_COLUMNS=0` turns it off for one
run, as a benchmark run that must not depend on the machine does.

## How much one document may send

`fdoc convert` says what it is about to pay for before the first call:

```
note: chart.pdf: 21 crop(s) to read with gemini-3-flash-preview
```

and `fdoc triage <file>` prints the same count as a `CROPS` line without
sending anything, given the same structure readings
(`FDOC_STRUCTURE_RESULTS`): a table they veto is not read. Past `max_crops` the most valuable crops are read — a
scanned page before a doubted table — and the rest keep their deterministic
reading, with a note saying how many were left. The deterministic pass is
complete on its own, so the limit truncates rather than fails; see [how many
readings a document asks for](../concepts/escalation.md#how-many-readings-a-document-asks-for).

The images a document places in its flow (a DOCX's, an XLSX's, a
presentation's, an OpenDocument file's, an EPUB's, a web archive's, an XPS
document's, an e-mail's) are also held to the bytes they send: at most
512 MiB of them for one document, counted as each is sent, a GIF or a BMP by
the PNG it is sent as. A part's header can state a few pixels for 64 MiB of
bytes, and one that does not decode is sent all the same, so their pixels do
not bound what goes out.
Past it the rest are not sent, are listed as `NotRead`, and a note says how
many:

```
note: report: 3 image(s) not sent to the model, past the 512 MiB of images one document sends
```

```bash
fdoc config set escalation.max_crops 500
```

Editing through `fdoc config set` preserves comments and any key this build
does not recognise, so a file can be hand-written and machine-edited in turn.

## Choosing the mode

| you run | what happens |
|---|---|
| no `mode`, no flag | `deterministic`: silent, no network |
| `mode = "ocr"` | the OCR engine reads pages and regions whose text is pixels; an error if `ocr.models` is not set |
| `mode = "vlm"` | and the model reads what OCR cannot; an error if the OCR assets or the provider are not set up |
| `--mode <mode>` | that mode for this run, whatever the config says |
| `--no-escalate` | no model is called: a `vlm` from the config reads as `ocr` |

A mode whose needs are not met stops the run and says what to set. It never
reads in a lower mode instead, because a batch run under a wrong assumption
otherwise looks like a working one:

```
error: mode vlm (from the config's `mode`) builds on ocr, which needs the OCR assets: set --models DIR (or FDOC_OCR_MODELS, or ocr.models in the config), or read words from files with --ocr-words
```

A config that sets up a provider or an OCR engine but no `mode` no longer
turns them on by itself. It reads `deterministic`, or the mode an input such
as `--ocr` asks for, and says once what it leaves out:

```
note: the config sets up a model reader but no mode; reading deterministic. Set mode = "vlm" in the config, or give --mode vlm
```

`escalation.enabled`, which once turned a configured reader on by itself, no
longer switches anything: the mode is the one switch. Set to `false`, it only
keeps that note from being said.

The mode's name is read alike wherever it is given (`--mode`, `FDOC_MODE`,
`mode`), in any case. A name that is none of the three stops the run with
the three listed; in the config it stops every run that reads the file, as
any malformed value does, and `fdoc config set` refuses it, leaving the file
as it was.

`fdoc config show` prints the mode a run with no flags would read in, and
where it came from.

Two paths never call a model: `--tier-results` supplies readings someone
already has, so paying to produce them again would be surprising; and the
hidden `fdoc md` / `json` / `xhtml` forms, which scripts shell, read in mode
`deterministic` whatever the config or `FDOC_MODE` names, so what is set up
on the machine that runs one cannot change its output. The benchmark adapter
reads deterministic for the same reason, unless `FDOC_MODE` asks for another
mode.

## What it costs

`fdoc triage <file>` prices a run before you make it — it reports what would
escalate and why, without sending anything. Over the 200-document evaluation
corpus, 113 documents ask for nothing at all.

`--pages` narrows what is *read*, not only what is printed, so inspecting one
page of a long deck costs one crop.
