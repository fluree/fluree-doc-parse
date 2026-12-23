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
        || matches!(
            c,
            '\u{61C}'
                | '\u{180E}'
                | '\u{200B}'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

fn assert_escaped(stream: &[u8]) -> String {
    assert!(!stream.contains(&0x1b), "an ESC byte: {stream:?}");
    let text = String::from_utf8(stream.to_vec()).unwrap();
    assert!(!text.chars().any(acted_on), "{text:?}");
    text
}

/// [`assert_escaped`] for rows whose columns tabs separate.
fn assert_escaped_rows(stream: &[u8]) -> String {
    let cells: Vec<u8> = stream.iter().copied().filter(|&b| b != b'\t').collect();
    assert_escaped(&cells);
    String::from_utf8(stream.to_vec()).unwrap()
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

/// An image the book names outside it (a climbing path, a URL) is not read
/// and is said as the file names it: not percent-decoded, but the page's
/// own characters, a bidi override and a C1 control among them.
#[test]
fn an_image_outside_the_book_is_warned_about_escaped() {
    let dir = scratch("epub-outside");
    let input = dir.join("book.epub");
    let book = epub_with_image("../../../\u{202e}gnp.exe\u{85}x.png");
    std::fs::write(&input, book).unwrap();
    let out = fdoc(&dir, &["convert".as_ref(), input.as_os_str()]);
    assert!(out.status.success(), "{out:?}");
    let err = assert_escaped(&out.stderr);
    assert!(
        err.lines().any(|l| l.starts_with("warning: book_")
            && l.ends_with(r": ../../../\u{202e}gnp.exe\u{85}x.png (outside the file)")),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A directory that cannot be read is an error that names it, escaped,
/// where it was a panic the default hook printed raw.
#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_read_is_an_error_escaped() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("unreadable");
    let shut = dir.join("d\u{1b}[31mX\u{202e}");
    std::fs::create_dir_all(&shut).unwrap();
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads it anyway: nothing to test there.
    if std::fs::read_dir(&shut).is_err() {
        let out_dir = dir.join("out");
        for args in [
            vec![
                "convert".as_ref(),
                shut.as_os_str(),
                "--out-dir".as_ref(),
                out_dir.as_os_str(),
            ],
            vec!["triage".as_ref(), shut.as_os_str()],
        ] {
            let out = fdoc(&dir, &args);
            assert_eq!(out.status.code(), Some(1), "{out:?}");
            let err = assert_escaped(&out.stderr);
            assert!(!err.contains("panicked"), "{err}");
            assert!(
                err.lines().any(|l| l.starts_with("error: cannot read ")
                    && l.contains(r"d\u{1b}[31mX\u{202e}: ")),
                "{err}"
            );
        }
    }
    std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

/// A `dev` command handed a file that is not there, or a directory that
/// cannot be read, says so escaped and exits 1 (it panicked, or said it and
/// exited 0).
#[test]
fn a_dev_command_on_what_cannot_be_read_says_it_escaped_and_fails() {
    let dir = scratch("dev");
    let missing = dir.join("\u{1b}[31m\u{202e}bad.pdf");
    for command in [
        &["dev", "weights"][..],
        &["dev", "glyphs"],
        &["dev", "gaps"],
        &["dev", "timings"],
    ] {
        let mut args: Vec<&std::ffi::OsStr> = command.iter().map(|a| a.as_ref()).collect();
        args.push(missing.as_os_str());
        let out = fdoc(&dir, &args);
        let err = assert_escaped(&out.stderr);
        assert!(!err.contains("panicked"), "{command:?}: {err}");
        if command[1] == "weights" || command[1] == "glyphs" {
            assert_eq!(out.status.code(), Some(1), "{command:?}: {out:?}");
            assert!(
                err.contains(r"error: cannot read ")
                    && err.contains(r"\u{1b}[31m\u{202e}bad.pdf: "),
                "{command:?}: {err}"
            );
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let shut = dir.join("d\u{1b}[31mX");
        std::fs::create_dir_all(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&shut).is_err() {
            let out_dir = dir.join("out");
            for args in [
                vec!["dev".as_ref(), "probe".as_ref(), shut.as_os_str()],
                vec!["dev".as_ref(), "gaps".as_ref(), shut.as_os_str()],
                vec!["dev".as_ref(), "leading".as_ref(), shut.as_os_str()],
                vec!["dev".as_ref(), "timings".as_ref(), shut.as_os_str()],
                vec![
                    "dev".as_ref(),
                    "render-pages".as_ref(),
                    shut.as_os_str(),
                    out_dir.as_os_str(),
                ],
                vec![
                    "dev".as_ref(),
                    "render-routed".as_ref(),
                    shut.as_os_str(),
                    out_dir.as_os_str(),
                ],
            ] {
                let out = fdoc(&dir, &args);
                assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
                let err = assert_escaped(&out.stderr);
                assert!(
                    err.contains(r"error: cannot read ") && err.contains(r"d\u{1b}[31mX: "),
                    "{args:?}: {err}"
                );
            }
        }
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// clap's error quotes the argument it did not expect, and a shell glob
/// (`fdoc convert *`) puts any file's name there: written escaped, and
/// without clap's own colours, so nothing on the line is a sequence.
#[test]
fn an_argument_clap_does_not_expect_is_quoted_escaped() {
    let dir = scratch("clap");
    let arg = "--\u{1b}[31mRED\u{1b}]0;pwned\u{7}\u{202e}.txt";
    let out = fdoc(&dir, &["convert".as_ref(), arg.as_ref()]);
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = assert_escaped(&out.stderr);
    assert!(
        err.starts_with(
            r"error: unexpected argument '--\u{1b}[31mRED\u{1b}]0;pwned\u{7}\u{202e}.txt' found"
        ),
        "{err}"
    );
    // On a terminal clap would colour, and pass the name's sequences on:
    // run under a pseudo-terminal where `script` is there to make one.
    let script = Command::new("script")
        .args([
            "-qec",
            r#"exec "$FDOC_BIN" convert "$FDOC_ARG""#,
            "/dev/null",
        ])
        .env("FDOC_BIN", env!("CARGO_BIN_EXE_fdoc"))
        .env("FDOC_ARG", arg)
        .env("FDOC_HOME", dir.join("home"))
        .env_remove("NO_COLOR")
        .current_dir(&dir)
        .stdin(std::process::Stdio::null())
        .output();
    if let Some(out) = script.ok().filter(|o| !o.stdout.is_empty()) {
        // The terminal's own line ends are CR LF.
        let seen: Vec<u8> = out.stdout.into_iter().filter(|&b| b != b'\r').collect();
        let text = assert_escaped(&seen);
        assert!(
            text.contains(r"'--\u{1b}[31mRED\u{1b}]0;pwned\u{7}\u{202e}.txt'"),
            "{text}"
        );
    }
    // Help is clap's, coloured or not, and quotes nothing typed.
    let out = fdoc(&dir, &["--help".as_ref()]);
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("convert"));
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

/// A bar chart with its labels set small around the bars, under three
/// lines of prose: a page whose text is mostly inside its drawing, so that
/// `triage` reports a `FIGURE` (and a `COLUMN`) row.
fn chart() -> Vec<u8> {
    let mut content = String::new();
    for (i, l) in [
        "The regional results for the year are shown in the chart below.",
        "Each bar gives the orders booked in one region, in thousands.",
        "Growth was strongest in the north and the west this year.",
    ]
    .iter()
    .enumerate()
    {
        content += &format!("BT /F1 11 Tf 72 {} Td ({l}) Tj ET\n", 720 - i * 16);
    }
    let bars = ["North", "South", "East", "West", "Centre", "Coast"];
    for (i, (name, v)) in bars.iter().zip([120, 80, 150, 60, 100, 130]).enumerate() {
        let x = 100 + i * 50;
        content += &format!("0.3 0.4 0.8 rg {x} 300 30 {v} re f\n");
        content += &format!("BT /F1 7 Tf {x} {} Td ({v} units) Tj ET\n", 304 + v);
        content += &format!("BT /F1 7 Tf {x} 290 Td ({name}) Tj ET\n");
        content += &format!("BT /F1 7 Tf {x} 281 Td (FY{}) Tj ET\n", 2020 + i);
    }
    let font = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    common::pdf(&[(612.0, 792.0)], &content, font, &[])
}

/// Each kind of row `triage` writes names its file in its first column,
/// escaped: tables, headings and columns in doubt, a figure holding the
/// text, the crops the model would read, a page routed.
#[test]
fn every_kind_of_triage_row_names_its_file_escaped() {
    let dir = scratch("triage-kinds");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let name = "\u{1b}[2J\u{202e}x\ty";
    let shown = r"\u{1b}[2J\u{202e}x\ty";
    let inputs: [(&str, Vec<u8>, &[&str]); 4] = [
        (
            "table",
            std::fs::read(root.join("eval/tables/fixtures/probe-bands.pdf")).unwrap(),
            &["TABLE", "CROPS"],
        ),
        (
            "heading",
            std::fs::read(root.join("eval/tables/fixtures/w1-d015.pdf")).unwrap(),
            &["HEADING"],
        ),
        (
            "scan",
            std::fs::read(root.join("eval/tough/fixtures/ocr-tight-words-table.pdf")).unwrap(),
            &["ROUTE", "CROPS"],
        ),
        ("chart", chart(), &["FIGURE", "COLUMN"]),
    ];
    for (what, pdf, kinds) in inputs {
        let input = dir.join(format!("{name}{what}.pdf"));
        std::fs::write(&input, pdf).unwrap();
        let out = fdoc(
            &dir,
            &[
                "triage".as_ref(),
                input.as_os_str(),
                "--mode".as_ref(),
                "vlm".as_ref(),
            ],
        );
        assert!(out.status.success(), "{out:?}");
        let rows = assert_escaped_rows(&out.stdout);
        for kind in kinds {
            assert!(
                rows.lines()
                    .any(|l| l.starts_with(&format!("{shown}{what}\t{kind}\t"))),
                "{what}: no {kind} row in {rows}"
            );
        }
    }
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
