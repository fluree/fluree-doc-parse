# Whisper assets

`fetch.py` fetches the files `fdoc --transcribe whisper --whisper-model FILE`
loads: Whisper models in whisper.cpp's ggml format and, with `--vad`, the
Silero voice activity detector. `fdoc` checks each file against the SHA-256
it was built with (`PINNED` in `crates/fluree-doc-speech/src/whisper.rs`)
before it loads it, not against the `SHA256SUMS` written beside them: a list
beside the files vouches for nothing to someone able to replace both. A
file of another hash is refused; another model is another `fdoc` build.

```bash
python3 -I tools/whisper-assets/fetch.py ~/assets/whisper                        # base
python3 -I tools/whisper-assets/fetch.py ~/assets/whisper --models tiny,small --vad
fdoc convert talk.mp3 --transcribe whisper --whisper-model ~/assets/whisper/ggml-base.bin
```

Nothing is converted. Each file is its publisher's own, at a pinned
revision, checked twice: the download against the hash Hugging Face states
for it, and the file written against the hash pinned in `fetch.py`, which a
test keeps in step with `PINNED`. Downloads are cached under
`~/.cache/fdoc-whisper-assets` (`--cache`). Models are never committed to
this repository.

| file | bytes (the multilingual one; `.en` within 15 kB) | source | licence |
|---|---:|---|---|
| `ggml-tiny.bin`, `ggml-tiny.en.bin` | 77,691,713 | `ggerganov/whisper.cpp` on Hugging Face, revision `5359861c` | MIT |
| `ggml-base.bin`, `ggml-base.en.bin` | 147,951,465 | the same | MIT |
| `ggml-small.bin`, `ggml-small.en.bin` | 487,601,967 | the same | MIT |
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

**Which model.** `.en` models hear English only and are a little better at
it; the others hear 99 languages and detect which. On the measurements in
[speech engines](../../docs/design/speech-engines.md), `base` is the smallest
that keeps most words, `small` the one that keeps numbers and names; `tiny`
is for tests. `medium` and `large-v3-turbo` are pinned for a deployment
with the memory and time for them; neither was measured here.
