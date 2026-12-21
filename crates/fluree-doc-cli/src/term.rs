//! What `fdoc` says on a terminal: every line it writes to stderr, and to
//! stdout outside the document it converts, goes through here.
//!
//! Those lines quote what a file names: its own name and its parts', an
//! image's source, a sheet's or an attachment's name, a reader's error.
//! A file can put a control character in any of them (EPUB and ODF image
//! paths are percent-decoded, so `%1b` is an ESC), and a terminal acts on
//! one: it changes colours, moves the cursor, rewrites the title, or, with a
//! bidi override, shows the line's characters in another order than they
//! are. So a line is written with each such character escaped as Rust
//! writes it (`\u{1b}`, `\n`, `\0`, `\u{202e}`), and every other character
//! as it is: an accent, a quote, a backslash in a Windows path, any script.
//!
//! The whole line is escaped, not only the values in it: a message cannot
//! forget a value, and the text fdoc writes itself holds no such character.
//! A message of several lines is several calls. A table row whose columns a
//! tab separates is [`show_row`], which escapes each column and keeps the
//! tabs between them; a line of JSON is [`show_json`], which escapes with
//! JSON's own `\uXXXX`.
//!
//! The readers' own messages are left as they are: they are data, carried
//! into a document's JSON and DoCO where JSON escapes them, and a caller
//! other than a terminal would get them garbled. Escaping is the sink's
//! business, and this is the sink.
//!
//! `print!`, `println!`, `eprint!`, `eprintln!` and `std::io::stderr` are
//! for this module alone; a test fails on any other use in the crate's
//! sources. The document a command converts is written to stdout through
//! `std::io::stdout()`, as it is: escaping it would change what it says.

use std::fmt::{self, Write as _};
use std::io::Write as _;

/// Whether `c` is written escaped: a control character (C0, DEL, C1), or
/// one of the invisible format characters that reorder or hide text: the
/// bidi embeddings, overrides and isolates (U+202A–U+202E, U+2066–U+2069),
/// the Arabic letter mark (U+061C), the zero-width space, joiners and
/// direction marks (U+200B–U+200F), the line and paragraph separators
/// (U+2028, U+2029) and the byte order mark (U+FEFF).
pub(crate) fn is_escaped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// `s` pushed onto `out`, each character [`is_escaped`] names escaped as
/// [`char::escape_debug`] writes it, every other one as it is.
///
/// Not [`str::escape_debug`]: it escapes `\`, `"` and `'` too, so
/// `C:\Docs\report.pdf` would read `C:\\Docs\\report.pdf`.
fn push_escaped(out: &mut String, s: &str) {
    for c in s.chars() {
        if is_escaped(c) {
            out.extend(c.escape_debug());
        } else {
            out.push(c);
        }
    }
}

/// A [`fmt::Write`] that escapes what is written to it into a `String`.
struct Escaping<'a>(&'a mut String);

impl fmt::Write for Escaping<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        push_escaped(self.0, s);
        Ok(())
    }
}

/// `args` escaped, as one line ending in a line feed.
fn line(args: fmt::Arguments<'_>) -> String {
    let mut out = String::new();
    // Writing to a `String` fails only where a `Display` impl does, and
    // `format!` panics there too.
    Escaping(&mut out)
        .write_fmt(args)
        .expect("a Display implementation returned an error");
    out.push('\n');
    out
}

/// `fields` escaped each, separated by tabs, as one line.
fn row(fields: &[&dyn fmt::Display]) -> String {
    let mut out = String::new();
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            out.push('\t');
        }
        write!(Escaping(&mut out), "{field}").expect("a Display implementation returned an error");
    }
    out.push('\n');
    out
}

/// Write `text` to stderr (`stdout` false) or stdout in one write, so that
/// the lines of parallel jobs do not interleave. Fails as `eprintln!` and
/// `println!` do: a line fdoc cannot write is not silently dropped.
fn emit(text: &str, stdout: bool) {
    let written = if stdout {
        std::io::stdout().lock().write_all(text.as_bytes())
    } else {
        std::io::stderr().lock().write_all(text.as_bytes())
    };
    if let Err(e) = written {
        let to = if stdout { "stdout" } else { "stderr" };
        panic!("failed printing to {to}: {e}");
    }
}

/// Write one line to stderr, escaped. What [`say!`] calls.
pub(crate) fn say(args: fmt::Arguments<'_>) {
    emit(&line(args), false);
}

/// Write one line to stdout, escaped. What [`show!`] calls.
pub(crate) fn show(args: fmt::Arguments<'_>) {
    emit(&line(args), true);
}

/// Write one tab-separated row to stdout, each field escaped (a tab in a
/// field among them).
pub(crate) fn show_row(fields: &[&dyn fmt::Display]) {
    emit(&row(fields), true);
}

/// `value` as one line of JSON, each character [`is_escaped`] names
/// written as a JSON `\uXXXX` escape, so that the line is as valid JSON
/// as it is safe on a terminal. `serde_json` escapes the C0 controls
/// itself, but neither DEL, the C1 controls nor the bidi characters; each
/// can only be inside a string, where `\uXXXX` means it. All of them are
/// in the Basic Multilingual Plane: one escape each.
fn json_line(value: &serde_json::Value) -> String {
    let mut out = String::new();
    for c in value.to_string().chars() {
        if is_escaped(c) {
            write!(out, "\\u{:04x}", c as u32).expect("writing to a String");
        } else {
            out.push(c);
        }
    }
    out.push('\n');
    out
}

/// Write `value` to stdout as one line of JSON, escaped for a terminal and
/// still JSON ([`json_line`]).
pub(crate) fn show_json(value: &serde_json::Value) {
    emit(&json_line(value), true);
}

/// `eprintln!`, with the line escaped ([`is_escaped`]).
macro_rules! say {
    () => {
        $crate::term::say(format_args!(""))
    };
    ($($arg:tt)*) => {
        $crate::term::say(format_args!($($arg)*))
    };
}

/// `println!`, with the line escaped ([`is_escaped`]). For what a command
/// reports, never for the document it converts.
macro_rules! show {
    () => {
        $crate::term::show(format_args!(""))
    };
    ($($arg:tt)*) => {
        $crate::term::show(format_args!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name holding an ESC sequence, a bidi override, a line feed and a NUL.
    const HOSTILE: &str = "\u{1b}[31mRED\u{1b}[0m\u{202e}fdp.exe\nwarning: forged\0.png";
    const HOSTILE_SHOWN: &str = r"\u{1b}[31mRED\u{1b}[0m\u{202e}fdp.exe\nwarning: forged\0.png";
    /// Names that are printed as they are.
    const PLAIN: &[&str] = &[
        "Électricité_été.docx",
        "年度报告.pdf",
        "\"quoted\" and 'single'.epub",
        r"C:\Docs\report.pdf",
        "עברית العربية Ελληνικά",
        "e\u{301}.txt",
    ];

    fn escape(s: &str) -> String {
        let mut out = String::new();
        push_escaped(&mut out, s);
        out
    }

    fn assert_clean(out: &str) {
        let body = out.strip_suffix('\n').unwrap_or(out);
        assert!(
            !body.chars().any(is_escaped),
            "a character left unescaped in {out:?}"
        );
    }

    #[test]
    fn a_warning_line_escapes_what_a_name_holds() {
        let stem = "book";
        let source = HOSTILE;
        let out = line(format_args!("warning: {stem}_img1: {source}"));
        assert_eq!(out, format!("warning: book_img1: {HOSTILE_SHOWN}\n"));
        assert_clean(&out);
    }

    #[test]
    fn an_error_line_escapes_a_display_that_quotes_its_input() {
        let e = std::io::Error::other(format!("cannot open {HOSTILE}"));
        let out = line(format_args!("error: {e}"));
        assert_eq!(out, format!("error: cannot open {HOSTILE_SHOWN}\n"));
    }

    #[test]
    fn a_path_line_escapes_a_name_from_a_directory() {
        let path = std::path::PathBuf::from(format!("in/{HOSTILE}"));
        let out = line(format_args!("{}: {:.1}ms", path.display(), 1.25));
        assert_eq!(out, format!("in/{HOSTILE_SHOWN}: 1.2ms\n"));
    }

    #[test]
    fn a_row_escapes_each_field_and_keeps_its_tabs() {
        let name = format!("a\t{HOSTILE}");
        let out = row(&[&name, &"TABLE", &format_args!("p{} {}", 3, "x")]);
        assert_eq!(out, format!("a\\t{HOSTILE_SHOWN}\tTABLE\tp3 x\n"));
    }

    #[test]
    fn accents_scripts_quotes_and_windows_paths_are_printed_as_they_are() {
        for name in PLAIN {
            assert_eq!(escape(name), *name);
            assert_eq!(
                line(format_args!("warning: {name}: x")),
                format!("warning: {name}: x\n")
            );
            assert_eq!(row(&[name, &"y"]), format!("{name}\ty\n"));
        }
    }

    #[test]
    fn every_invisible_format_character_named_is_escaped() {
        for c in "\u{7f}\u{85}\u{9b}\u{61c}\u{200b}\u{200c}\u{200d}\u{200e}\u{200f}\u{2028}\u{2029}\
                  \u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\u{feff}\
                  \r\t"
            .chars()
        {
            let out = escape(&c.to_string());
            assert!(out.starts_with('\\'), "{:04x} printed as {out:?}", c as u32);
        }
        // A character next to them is not: the soft hyphen and a combining
        // accent are shown by a terminal, not acted on.
        assert_eq!(escape("\u{ad}\u{301}"), "\u{ad}\u{301}");
    }

    #[test]
    fn a_json_line_is_escaped_and_still_reads_as_the_same_json() {
        let value = serde_json::json!({ "file": HOSTILE, "plain": PLAIN, "del": "\u{7f}\u{9b}" });
        let out = json_line(&value);
        assert_clean(&out);
        assert_eq!(out.matches('\n').count(), 1);
        let back: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(back, value);
        assert!(out.contains(r"\u202e") && out.contains(r"\u007f"), "{out}");
        for name in PLAIN {
            assert!(out.contains(&serde_json::to_string(name).unwrap()), "{out}");
        }
    }

    /// `print!`, `println!`, `eprint!`, `eprintln!` and `std::io::stderr`
    /// outside this module would print a file's names unescaped: any use of
    /// them in the crate's sources fails here.
    #[test]
    fn nothing_prints_to_a_terminal_but_this_module() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![src.clone()];
        let mut found = Vec::new();
        let raw = ["print!(", "println!(", "eprint!(", "eprintln!(", "stderr()"];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|x| x != "rs") || path.ends_with("src/term.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for (n, l) in text.lines().enumerate() {
                    let code = l.split("//").next().unwrap_or_default();
                    // `print!(` is in `eprint!(`: a match counts only
                    // where no letter or underscore of a longer name
                    // comes before it.
                    let raw_use = raw.iter().any(|m| {
                        code.match_indices(m).any(|(i, _)| {
                            !code[..i]
                                .chars()
                                .next_back()
                                .is_some_and(|c| c.is_alphanumeric() || c == '_')
                        })
                    });
                    if raw_use {
                        found.push(format!("{}:{}: {}", path.display(), n + 1, l.trim()));
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "write through term::say!/show!/show_row instead:\n{}",
            found.join("\n")
        );
    }
}
