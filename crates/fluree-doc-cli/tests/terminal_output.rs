//! What `fdoc` writes to a terminal about a file (its warnings, errors,
//! `--verbose` timings, the rows `triage` reports) quotes the names the file
//! holds, and a file can put a control character in one. Each such
//! character is printed escaped (`\u{1b}`, `\n`, `\u{202e}`); every other
//! one, an accent, a script, a quote, a backslash, as it is.

mod common;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fdoc-terminal-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `fdoc args…` run in `dir`, in a home of its own.
fn fdoc(dir: &Path, args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .args(args)
        .current_dir(dir)
        .env("FDOC_HOME", dir.join("home"))
        .env("HOME", dir.join("home"))
        .env("XDG_CONFIG_HOME", dir.join("home"))
        .env_remove("FDOC_OCR_WORDS")
        .env_remove("FDOC_TIER_RESULTS")
        .output()
        .unwrap()
}

/// The characters a terminal acts on rather than shows, none of which may
/// reach it from a file.
fn acted_on(c: char) -> bool {
    c.is_control() && c != '\n'
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn assert_escaped(stream: &[u8]) -> String {
    assert!(!stream.contains(&0x1b), "an ESC byte: {stream:?}");
    let text = String::from_utf8(stream.to_vec()).unwrap();
    assert!(!text.chars().any(acted_on), "{text:?}");
    text
}

/// The fuzz seed's EPUB, its first chapter given one more image, at `src`.
fn epub_with_image(src: &str) -> Vec<u8> {
    let seed = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/epub/seed.epub");
    let mut book = zip::ZipArchive::new(std::fs::File::open(seed).unwrap()).unwrap();
    let mut out = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut out);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for i in 0..book.len() {
        let mut entry = book.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        if name == "OEBPS/text/one.xhtml" {
            let text = String::from_utf8(data).unwrap();
            data = text
                .replace("</body>", &format!("<p><img src=\"{src}\"/></p></body>"))
                .into_bytes();
        }
        z.start_file(name, stored).unwrap();
        z.write_all(&data).unwrap();
    }
    z.finish().unwrap();
    out.into_inner()
}

/// The report's case: an EPUB image path is percent-decoded, so `%1b` is an
/// ESC, and the warning that the book does not hold it quoted it raw.
#[test]
fn an_epub_image_path_is_warned_about_escaped() {
    let dir = scratch("epub");
    let input = dir.join("book.epub");
    std::fs::write(
        &input,
        epub_with_image("../images/%1b[31mRED%1b[0m%e2%80%aeevil%0a%00.png"),
    )
    .unwrap();
    for format in ["md", "doco"] {
        let out = fdoc(
            &dir,
            &[
                "convert".as_ref(),
                input.as_os_str(),
                "-f".as_ref(),
                format.as_ref(),
            ],
        );
        assert!(out.status.success(), "{out:?}");
        let err = assert_escaped(&out.stderr);
        assert!(
            err.lines().any(|l| l.starts_with("warning: book_")
                && l.contains(r"/\u{1b}[31mRED\u{1b}[0m\u{202e}evil\n\0.png: ")),
            "{err}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A directory converted whole holds names nobody chose on the command
/// line: the `--verbose` timing, an error and the summary print them
/// escaped, and a name of accents, Chinese, quotes and a backslash as it is.
#[test]
fn the_names_a_directory_holds_are_printed_escaped() {
    let dir = scratch("dir");
    let inputs = dir.join("in");
    std::fs::create_dir_all(&inputs).unwrap();
    let hostile = "\u{1b}[31mred\u{202e}txt.\nwarning: forged";
    std::fs::write(inputs.join(format!("{hostile}.txt")), "Some text.\n").unwrap();
    std::fs::write(inputs.join("\u{1b}]0;title\u{7}.pdf"), "not a PDF at all").unwrap();
    let plain = r#"Été 年度报告 "q" 'a' C:\Docs\report"#;
    std::fs::write(inputs.join(format!("{plain}.txt")), "More text.\n").unwrap();
    let out = fdoc(
        &dir,
        &[
            "-v".as_ref(),
            "convert".as_ref(),
            inputs.as_os_str(),
            "--out-dir".as_ref(),
            dir.join("out").as_os_str(),
        ],
    );
    let err = assert_escaped(&out.stderr);
    assert!(
        err.contains(r"\u{1b}[31mred\u{202e}txt.\nwarning: forged.txt: "),
        "{err}"
    );
    assert!(
        !err.lines().any(|l| l.starts_with("warning: forged")),
        "{err}"
    );
    assert!(
        err.lines()
            .any(|l| l.starts_with("error: ") && l.contains(r"\u{1b}]0;title\u{7}.pdf: ")),
        "{err}"
    );
    assert!(err.contains(&format!("{plain}.txt: ")), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `triage` reports a row per page on stdout, the file's name its first
/// column: escaped, a tab in it too, and the tabs between columns kept.
#[test]
fn a_triage_row_names_its_file_escaped() {
    let dir = scratch("triage");
    let content = "BT /F1 12 Tf 72 700 Td (Quarterly report) Tj ET";
    let font = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let pdf = common::pdf(&[(612.0, 792.0)], content, font, &[]);
    let input = dir.join("\u{1b}[2J\u{2066}a\tb.pdf");
    std::fs::write(&input, &pdf).unwrap();
    let plain = dir.join(r"C:\Docs\Été 年度.pdf");
    std::fs::write(&plain, &pdf).unwrap();
    let out = fdoc(&dir, &["triage".as_ref(), input.as_os_str()]);
    assert!(out.status.success(), "{out:?}");
    let rows = String::from_utf8(out.stdout.clone()).unwrap();
    assert!(
        !rows.contains('\u{1b}') && !rows.contains('\u{2066}'),
        "{rows:?}"
    );
    assert!(
        rows.lines()
            .any(|l| l.starts_with("\\u{1b}[2J\\u{2066}a\\tb\tdeterministic\t")),
        "{rows:?}"
    );
    let out = fdoc(&dir, &["triage".as_ref(), plain.as_os_str()]);
    let rows = String::from_utf8(out.stdout).unwrap();
    assert!(
        rows.lines()
            .any(|l| l.starts_with("C:\\Docs\\Été 年度\tdeterministic\t")),
        "{rows:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A config found walking up from the working directory may be a file
/// someone else wrote: what is wrong with it is said on one line, escaped.
#[test]
fn a_config_that_does_not_read_is_said_escaped_on_one_line() {
    let dir = scratch("config");
    std::fs::create_dir_all(dir.join(".fdoc")).unwrap();
    std::fs::write(
        dir.join(".fdoc/config.toml"),
        "[escalation]\nprovider = \"\u{1b}[31mgemini\u{202e}\n",
    )
    .unwrap();
    std::fs::write(dir.join("a.txt"), "Some text.\n").unwrap();
    let out = fdoc(&dir, &["convert".as_ref(), "a.txt".as_ref()]);
    let err = assert_escaped(&out.stderr);
    let first = err.lines().next().unwrap_or_default();
    assert!(
        first.starts_with("warning: ") && first.contains("config.toml: line 2, column "),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
