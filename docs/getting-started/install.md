# Install

## Prebuilt binaries

Each [release](https://github.com/fluree/fluree-doc-parse/releases) carries
`fdoc` for macOS on Apple silicon, Linux on x86-64 and ARM64 (glibc), and
Windows on x86-64, one archive each with its SHA-256 checksum:

```bash
curl -LO https://github.com/fluree/fluree-doc-parse/releases/latest/download/fluree-doc-cli-aarch64-apple-darwin.tar.xz
tar xf fluree-doc-cli-aarch64-apple-darwin.tar.xz
fluree-doc-cli-aarch64-apple-darwin/fdoc --version
```

The OCR assets are not in the archive; see [Requirements](#requirements).

## Build from source

```bash
git clone https://github.com/fluree/fluree-doc-parse
cd fluree-doc-parse
cargo build --release
```

The binary lands at `target/release/fdoc`. There is nothing else to install:
no models to download, no Python, no system PDF library. The dependency tree
is Rust but for one C library, Oniguruma, which the OCR engine's tokenizer
builds, and is entirely permissively licensed (run `cargo tree` to confirm).

```bash
target/release/fdoc --version
target/release/fdoc convert --help
```

The release binary carries no symbol table, which keeps it a fifth smaller.
A panic still names the file and line it happened at, but a backtrace has no
function names: `RUST_BACKTRACE=1` prints no frames at all, and
`RUST_BACKTRACE=full` only addresses. To chase one, build with the names
kept, which is cargo's own release default:

```bash
CARGO_PROFILE_RELEASE_STRIP=debuginfo cargo build --release
```

(`=false` would keep the standard library's debug info as well, a binary
nearly a third larger than that.)

## Requirements

To build: Rust 1.97 or newer (the crates' `rust-version`) and a C
compiler (Xcode's command line tools, `build-essential`, or Visual Studio's
C++ build tools). To run mode `deterministic`, the default, nothing more.

Mode `ocr` also needs the OCR assets, a directory of models and ONNX Runtime
built by a script in this repository ([the assets
directory](../cli/ocr.md#the-assets-directory)). Mode `vlm` also needs a model
reader: a Google Vertex AI service account's key or a Gemini API key
([`fdoc config gemini`](../cli/config.md)), or
readings produced by a model you run yourself and handed over as files
([Model readings](../integration/escalation-tiers.md)). None of the three
needs a GPU or a Python runtime; see [modes](modes.md).

## Shell completions

```bash
fdoc completions zsh  > ~/.zfunc/_fdoc
fdoc completions bash > /etc/bash_completion.d/fdoc
```

See [`fdoc completions`](../cli/completions.md).

## Cold start

There is no model to load and no cache to warm, so the first document costs
the same as the thousandth — the deterministic tier measures ~8 ms per
document. This is the property that makes it viable in a Lambda-style
environment where a model container is not.
