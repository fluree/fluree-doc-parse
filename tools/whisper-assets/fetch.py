#!/usr/bin/env python3
"""Fetch the Whisper models `fdoc --transcribe whisper` loads.

  python3 -I tools/whisper-assets/fetch.py OUT_DIR [--models small-q8_0,base] [--vad] [--cache DIR]

Each model is the ggml conversion whisper.cpp's author publishes on Hugging Face
(`ggerganov/whisper.cpp`), at a pinned revision, of OpenAI's Whisper weights
(MIT); the voice activity detector is Silero VAD's ggml conversion
(`ggml-org/whisper-vad`, MIT). Nothing is converted here. Every file is checked
twice, the download and the file written, against the hash pinned below: the one
Hugging Face states for it at that revision (its Git LFS object id, the file's
SHA-256), and the one `fdoc` checks before it loads the file (`PINNED` in
crates/fluree-doc-speech/src/whisper.rs).

The output holds each file under its published name, `SHA256SUMS` over them, and
LICENSE.txt and NOTICE naming each file's source and licence. A file already
in OUT_DIR with its pinned hash is kept; any other file there is left alone.
Downloads are cached under ~/.cache/fdoc-whisper-assets (--cache), so a rerun
reads nothing from the network. Standard library only: Python 3.9+.
"""
import argparse
import hashlib
import http.client
import os
import shutil
import sys
import urllib.request

# whisper.cpp's model repository, at the revision of 2024-10-29 (its last
# change); OpenAI's Whisper weights converted to ggml, MIT.
WHISPER_REV = "5359861c739e955e79d9a303bcbc70fb988958b1"
WHISPER_URL = "https://huggingface.co/ggerganov/whisper.cpp/resolve/{rev}/{name}"
# Silero VAD v6.2.0 converted to ggml by the ggml organisation, MIT.
VAD_REV = "9ffd54a1e1ee413ddf265af9913beaf518d1639b"
VAD_URL = "https://huggingface.co/ggml-org/whisper-vad/resolve/{rev}/{name}"

# name: (size in bytes, sha256). Kept in step with PINNED in
# crates/fluree-doc-speech/src/whisper.rs (a test there checks it).
MODELS = {
    "ggml-tiny.bin": (77691713, "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21"),
    "ggml-tiny.en.bin": (77704715, "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f"),
    "ggml-base.bin": (147951465, "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe"),
    "ggml-base.en.bin": (147964211, "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002"),
    "ggml-small.bin": (487601967, "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b"),
    "ggml-small.en.bin": (487614201, "c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d"),
    "ggml-small-q5_1.bin": (190085487, "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb"),
    "ggml-small-q8_0.bin": (264464607, "49c8fb02b65e6049d5fa6c04f81f53b867b5ec9540406812c643f177317f779f"),
    "ggml-medium.bin": (1533763059, "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208"),
    "ggml-medium.en.bin": (1533774781, "cc37e93478338ec7700281a7ac30a10128929eb8f427dda2e865faa8f6da4356"),
    "ggml-large-v3-turbo.bin": (1624555275, "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69"),
}
VAD = {
    "ggml-silero-v6.2.0.bin": (885098, "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987"),
}

# The MIT text both sources are published under, written beside the files: the
# licence asks that it travel with them.
MIT = """MIT License

Copyright (c) 2022 OpenAI (the Whisper weights)
Copyright (c) 2023-2024 The ggml authors (the ggml conversion)
Copyright (c) 2020-present Silero Team (Silero VAD)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"""


def sha256_of(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def fetch(cache, url, name, size, want):
    """The cached file `name`, downloaded from `url` if absent, checked."""
    path = os.path.join(cache, name)
    if not (os.path.exists(path) and sha256_of(path) == want):
        tmp = path + ".part"
        print(f"downloading {name} ({size / 1e6:.0f} MB)", file=sys.stderr)
        try:
            with urllib.request.urlopen(url, timeout=600) as r, open(tmp, "wb") as f:
                shutil.copyfileobj(r, f, 1 << 20)
        except (OSError, http.client.HTTPException) as e:
            # No address, refused, cut off, or no such file: said in a line.
            if os.path.exists(tmp):
                os.remove(tmp)
            sys.exit(f"{name}: not downloaded from {url}: {e}")
        got = sha256_of(tmp)
        if os.path.getsize(tmp) != size or got != want:
            os.remove(tmp)
            sys.exit(f"{name}: sha256 {got}, expected {want}: not the pinned file")
        os.replace(tmp, path)
    return path


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out")
    ap.add_argument("--models", default="small-q8_0", help="comma-separated: " + ", ".join(
        n[len("ggml-"):-len(".bin")] for n in MODELS))
    ap.add_argument("--vad", action="store_true", help="also the Silero voice activity detector")
    ap.add_argument("--cache", default=os.path.expanduser("~/.cache/fdoc-whisper-assets"))
    a = ap.parse_args()
    wanted = []
    names = [s.strip() for s in a.models.split(",") if s.strip()]
    if not names:
        sys.exit("--models names no model: " + ", ".join(n[len("ggml-"):-len(".bin")] for n in MODELS))
    for m in names:
        name = f"ggml-{m}.bin"
        if name not in MODELS:
            sys.exit(f"{m}: not a pinned model ({', '.join(n[5:-4] for n in MODELS)})")
        wanted.append((name, WHISPER_URL.format(rev=WHISPER_REV, name=name), *MODELS[name]))
    if a.vad:
        for name, (size, h) in VAD.items():
            wanted.append((name, VAD_URL.format(rev=VAD_REV, name=name), size, h))
    os.makedirs(a.cache, exist_ok=True)
    os.makedirs(a.out, exist_ok=True)
    for name, url, size, want in wanted:
        dst = os.path.join(a.out, name)
        if os.path.exists(dst) and sha256_of(dst) == want:
            continue
        shutil.copyfile(fetch(a.cache, url, name, size, want), dst + ".part")
        if sha256_of(dst + ".part") != want:
            sys.exit(f"{dst}: written file does not hash to its pin")
        os.replace(dst + ".part", dst)
    pinned = {**MODELS, **VAD}
    present = sorted(n for n in os.listdir(a.out) if n in pinned)
    with open(os.path.join(a.out, "SHA256SUMS"), "w") as f:
        for n in present:
            f.write(f"{pinned[n][1]}  {n}\n")
    with open(os.path.join(a.out, "LICENSE.txt"), "w") as f:
        f.write(MIT)
    with open(os.path.join(a.out, "NOTICE"), "w") as f:
        f.write("ggml-*.bin except ggml-silero-*: OpenAI Whisper weights, converted to ggml by "
                f"whisper.cpp, huggingface.co/ggerganov/whisper.cpp revision {WHISPER_REV}, MIT.\n"
                "ggml-silero-*.bin: Silero VAD, converted to ggml, "
                f"huggingface.co/ggml-org/whisper-vad revision {VAD_REV}, MIT.\n")
    for n in present:
        print(os.path.join(a.out, n))


if __name__ == "__main__":
    main()
