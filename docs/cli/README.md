# CLI reference

```
fdoc <command> [options]
```

| command | what it does |
|---|---|
| [`convert`](convert.md) | documents → Markdown, XHTML, JSON, DoCO JSON-LD or text |
| [`ocr`](ocr.md) | crops or images → OCR word files, with the built-in engine |
| [`forms`](forms.md) | AcroForm fields with their filled values |
| [`triage`](triage.md) | which pages would escalate, and why |
| [`dev`](dev.md) | pipeline internals, for debugging (**unstable**) |
| [`completions`](completions.md) | shell completions |

`triage` is also available as `route`.

## Global flags

| flag | effect |
|---|---|
| `-v`, `--verbose` | per-document timing on stderr |
| `-q`, `--quiet` | suppress non-essential output |
| `--no-color` | disable color (also respects `NO_COLOR`) |
| `--version` | version |
| `-h`, `--help` | help; works per-subcommand too |

`--verbose` and `--quiet` conflict.

## Exit codes

`0` on success, non-zero when a document fails to convert. In batch mode the
exit code reflects whether any input failed; successful documents are still
written. `fdoc convert` exits `3` where every document converted but one was
read short of a limit; see [convert's exit codes](convert.md#exit-codes).

## What is said on stderr

Warnings, notes and errors go to stderr, one line each, as do the
`--verbose` timings; the document goes to stdout or to the file named. A
line quotes what a file names (its own name, a part's, an image's source,
a sheet's or an attachment's name, a reader's error), and a file can put a
control character in any of them, which a terminal would act on. So each
control character (C0, DEL, C1) and each invisible format character that
reorders or hides text (U+061C, U+200B–U+200F, U+2028, U+2029,
U+202A–U+202E, U+2066–U+2069, U+FEFF) is printed escaped as Rust writes it:
`\u{1b}`, `\n`, `\t`, `\0`, `\u{202e}`. Every other character is printed
as it is, so `C:\Docs\Été 年度.pdf` reads as it is named, and a backslash
is not doubled. The reports `triage`, `config`, `render` and `dev` write to
stdout are escaped alike, `triage`'s each column apart, the tabs between
them kept. The converted document is never escaped this way.

## Stability

`convert`, `forms` and `triage` are compatibility surfaces. **`dev` is not** —
it exposes intermediate layout state and its output may change in any release.

## Environment

Several environment variables choose the mode, configure OCR and the model reader, and some diagnostics;
see [Environment variables](../reference/env-vars.md).
