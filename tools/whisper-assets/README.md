# Whisper assets

`fetch.py` fetches the files `fdoc --transcribe whisper --whisper-model FILE`
loads: Whisper models in whisper.cpp's ggml format and, with `--vad`, the
Silero voice activity detector. `fdoc` checks each file against the SHA-256
it was built with (`PINNED` in `crates/fluree-doc-speech/src/whisper.rs`)
before it loads it, not against the `SHA256SUMS` written beside them: a list
beside the files vouches for nothing to someone able to replace both. A
file of another hash is refused; another model is another `fdoc` build.

```bash
python3 -I tools/whisper-assets/fetch.py ~/assets/whisper                        # small-q8_0
python3 -I tools/whisper-assets/fetch.py ~/assets/whisper --models small-q8_0,base --vad
fdoc config set whisper.model ~/assets/whisper/ggml-small-q8_0.bin
fdoc config set whisper.vad ~/assets/whisper/ggml-silero-v6.2.0.bin              # what --vad fetched
fdoc convert talk.mp3 --transcribe whisper
```

Nothing is converted. Each file is its publisher's own, at a pinned
revision, checked twice, as downloaded and as written, against the hash
pinned in `fetch.py`: the one Hugging Face states for that revision, which a
test keeps in step with `PINNED`. Downloads are cached under
`~/.cache/fdoc-whisper-assets` (`--cache`). Models are never committed to
this repository.

| file | bytes (the multilingual one; `.en` within 15 kB) | source | licence |
|---|---:|---|---|
| `ggml-tiny.bin`, `ggml-tiny.en.bin` | 77,691,713 | `ggerganov/whisper.cpp` on Hugging Face, revision `5359861c` | MIT |
| `ggml-base.bin`, `ggml-base.en.bin` | 147,951,465 | the same | MIT |
| `ggml-small.bin`, `ggml-small.en.bin` | 487,601,967 | the same | MIT |
| `ggml-small-q8_0.bin` (8-bit weights) | 264,464,607 | the same | MIT |
| `ggml-small-q5_1.bin` (5-bit weights) | 190,085,487 | the same | MIT |
| `ggml-medium.bin`, `ggml-medium.en.bin` | 1,533,763,059 | the same | MIT |
| `ggml-large-v3-turbo.bin` | 1,624,555,275 | the same | MIT |
| `ggml-silero-v6.2.0.bin` (`--vad`) | 885,098 | `ggml-org/whisper-vad`, revision `9ffd54a1` | MIT |

The models are OpenAI's Whisper weights (MIT, 2022), converted to ggml by
whisper.cpp's authors (MIT); the detector is Silero VAD v6.2.0 (MIT),
converted by the ggml organisation. The MIT licence asks that its text
travel with the files, so the directory carries `LICENSE.txt` (the text,
with the three copyrights) and `NOTICE` (each file's source). A deployment
that ships them should name them in its own third-party notices: they are
data loaded at run time, which a scan of the Rust dependencies does not
see.

**Which model.** `small-q8_0`, which `fetch.py` fetches unless told
otherwise: the smallest that kept small's words on the measurements in
[speech engines](../../docs/design/speech-engines.md#small-quantized), in
710 MiB of memory against 920. `small-q5_1` is smaller, and lost words in
German and in noise, and time. `base` is two to three times faster and as good
on clear English only; `tiny` is for tests; `medium` and `large-v3-turbo` are
better in French, for a deployment with 2 GiB or more and three to five times
the time. `.en` models hear English only; the
others hear 99 languages and detect which. The measurements are one extract
of three minutes a language, against a model's reading and not a person's
transcript. `fdoc` takes no model by default: `whisper.model` names it.
