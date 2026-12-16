# Dev setup

```bash
git clone https://github.com/fluree/fluree-doc-parse
cd fluree-doc-parse
cargo build --release
cargo test --workspace
```

A Rust toolchain is the only requirement. No models, no Python, no system PDF
library.

## Layout

See the [crate map](../reference/crate-map.md). The short version:
`fluree-doc-model` holds the element model and emitters, one crate per input
format sits on top of it, and `fluree-doc-pdf` holds everything specific to
PDF.

## Debugging extraction

[`fdoc dev`](../cli/dev.md) exposes every intermediate stage, and it is
usually faster than adding print statements:

```bash
fdoc dev glyphs   report.pdf 0        # raw glyphs, draw order
fdoc dev lines    report.pdf 0        # after line assembly
fdoc dev blocks   report.pdf 0        # after furniture + paragraphs
fdoc dev headings report.pdf          # what was detected, on what evidence
fdoc dev rules    report.pdf 12       # table geometry
fdoc dev tables   report.pdf 12       # the grid derived from it
```

Work down the [pipeline](../design/pipeline.md) in order — a wrong table is
often a wrong line, and a wrong line is often a wrong gap threshold.

## Rendering

```bash
fdoc render            report.pdf ./pages     # every page, 2×
fdoc dev render-routed report.pdf ./crops     # routed regions + manifest
```

Looking at the render answers questions the geometry dump cannot — whether
text really is bold, whether a "rule-less" table has per-cell segments, whether
a region is genuinely a picture.

## Documentation

```bash
cargo doc --no-deps --open           # API docs
mdbook serve docs                    # this book, at localhost:3000
```

`mdbook` is not a build dependency; install it with `cargo install mdbook` if
you want to preview.

## Before you push

```bash
cargo fmt --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo build --release --workspace
cargo test --workspace
./eval/run.sh                        # if you touched extraction or layout
```

The first four are what CI runs, on the toolchain `rust-toolchain.toml`
pins (rustup installs it on first use). A new Rust release brings new
clippy lints only when the pin moves: moving it, in that file and in
`.github/workflows/ci.yml`, means fixing what clippy then finds, or allowing
a lint on the item with a comment saying why.

The crates also promise a minimum supported Rust version (MSRV), older
than the pin: `rust-version` in the root `Cargo.toml`, 1.97, which every
crate inherits. CI's `msrv` job checks it:

```bash
cargo +1.97.0 check --locked --workspace --all-targets --all-features
```

`+1.97.0` is needed, since `rust-toolchain.toml` wins otherwise. Code that
needs a newer compiler (a standard library function, a language feature or
a dependency update that raises its own `rust-version`) fails this check;
moving the MSRV is a deliberate change, made in `Cargo.toml`
(`[workspace.package]`) and in the `msrv` job of
`.github/workflows/ci.yml` together, and it raises the compiler every
downstream build needs. The MSRV never moves past the pin.
`.cargo/config.toml` sets `incompatible-rust-versions = "fallback"`, so a
`cargo update` on the pinned toolchain keeps to dependency releases the
MSRV can build, where one exists.
