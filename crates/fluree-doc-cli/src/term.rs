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
//! The `fdoc` binary also writes clap's errors ([`clap_error`]) and every
//! panic's message ([`install_panic_hook`]) through here.
//!
//! `print!`, `println!`, `eprint!`, `eprintln!`, `dbg!` and the names
//! `stdout` and `stderr` are for this module alone; a test fails on any
//! other use in the crate's sources, but for the sinks that write a
//! command's document, as it is (escaping it would change what it says):
//! `convert`'s output to stdout, `forms`' JSON, the shell completions.

use std::fmt::{self, Write as _};
use std::io::Write as _;

/// Whether `c` is written escaped: a control character (C0, DEL, C1), or
/// one of the invisible format characters that reorder or hide text: the
/// bidi embeddings, overrides and isolates (U+202A–U+202E, U+2066–U+2069),
/// the Arabic letter mark (U+061C), the Mongolian vowel separator
/// (U+180E), the zero-width space, joiners and direction marks
/// (U+200B–U+200F), the line and paragraph separators (U+2028, U+2029),
/// the word joiner and invisible operators (U+2060–U+2064), the deprecated
/// shaping and digit controls (U+206A–U+206F), the byte order mark
/// (U+FEFF), the interlinear annotation marks (U+FFF9–U+FFFB) and the tags
/// (U+E0000–U+E007F).
pub(crate) fn is_escaped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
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
/// the lines of parallel jobs do not interleave.
fn write(text: &str, stdout: bool) -> std::io::Result<()> {
    if stdout {
        std::io::stdout().lock().write_all(text.as_bytes())
    } else {
        std::io::stderr().lock().write_all(text.as_bytes())
    }
}

/// [`write`], failing as `eprintln!` and `println!` do: a line fdoc cannot
/// write is not silently dropped.
fn emit(text: &str, stdout: bool) {
    if let Err(e) = write(text, stdout) {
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
/// itself, but neither DEL, the C1 controls nor the format characters;
/// each can only be inside a string, where `\uXXXX` means it. A tag
/// (U+E0000–U+E007F) is past the Basic Multilingual Plane, and JSON
/// writes it as its UTF-16 surrogate pair, two escapes.
fn json_line(value: &serde_json::Value) -> String {
    let mut out = String::new();
    for c in value.to_string().chars() {
        if is_escaped(c) {
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(out, "\\u{unit:04x}").expect("writing to a String");
            }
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

/// What clap would print for `e`, written as fdoc writes its own lines.
/// Help and the version go to stdout as clap writes them: they quote
/// nothing the user typed. An error quotes the arguments, and a file name
/// a shell glob expanded into them (`fdoc convert *`) is any characters:
/// it is written one line at a time through [`say`], without clap's
/// colours. Returns the exit code clap would.
pub(crate) fn clap_error(e: &clap::Error, args: Vec<std::ffi::OsString>) -> i32 {
    match clap_lines(e, args) {
        Some(text) => emit(&text, false),
        None => {
            let _ = e.print();
        }
    }
    e.exit_code()
}

/// The lines [`clap_error`] writes to stderr for `e`, the error parsing
/// `args` gave, escaped each; `None` for what clap writes to stdout (help,
/// the version).
///
/// Not `e.render().to_string()`: it takes every escape sequence out, the
/// file name's along with clap's colours, and leaves the rest of what the
/// name holds (a bidi override, a NUL) raw. The arguments are parsed again
/// without styles, so the text holds nothing but what clap says and what
/// was typed, and that is escaped.
fn clap_lines(
    e: &clap::Error,
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> Option<String> {
    use clap::CommandFactory as _;
    if !e.use_stderr() {
        return None;
    }
    let plain = crate::cli::Cli::command()
        .styles(clap::builder::styling::Styles::plain())
        .try_get_matches_from(args)
        .err()
        .filter(|plain| plain.kind() == e.kind());
    let text = match plain {
        Some(plain) => plain.render().ansi().to_string(),
        None => e.render().to_string(),
    };
    Some(text.lines().map(|l| line(format_args!("{l}"))).collect())
}

/// What the panic hook writes: the default hook's first lines, the
/// message escaped. A panic's message can quote what a file holds (a
/// reader's assertion, a path), and a panic a reader catches
/// (`catch_unwind`) has been said by the hook before it is caught.
fn panic_head(
    thread: Option<&str>,
    at: Option<&std::panic::Location<'_>>,
    payload: &(dyn std::any::Any + Send),
) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("Box<dyn Any>");
    let thread = thread.unwrap_or("<unnamed>");
    let mut out = match at {
        Some(at) => line(format_args!("thread '{thread}' panicked at {at}:")),
        None => line(format_args!("thread '{thread}' panicked:")),
    };
    out.push_str(&line(format_args!("{message}")));
    out
}

/// Make every panic's message written as [`say`] writes, with a backtrace
/// where `RUST_BACKTRACE` asks for one (`full` for every frame), as the
/// default hook does. For the
/// `fdoc` binary: a process has one hook, and a program that mounts these
/// commands keeps its own.
pub(crate) fn install_panic_hook() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static NOTED: AtomicBool = AtomicBool::new(false);
    std::panic::set_hook(Box::new(|info| {
        let mut out = panic_head(
            std::thread::current().name(),
            info.location(),
            info.payload(),
        );
        // `RUST_BACKTRACE` alone, as the default hook reads it:
        // `Backtrace::capture` would read `RUST_LIB_BACKTRACE` first.
        let style = std::env::var_os("RUST_BACKTRACE");
        let style = style.as_ref().map(|s| s.to_string_lossy());
        if let Some(style) = style.filter(|s| s != "0") {
            let trace = std::backtrace::Backtrace::force_capture();
            let text = if style == "full" {
                format!("{trace:#}")
            } else {
                format!("{trace}")
            };
            out.push_str(&line(format_args!("stack backtrace:")));
            for l in text.lines() {
                out.push_str(&line(format_args!("{l}")));
            }
        } else if !NOTED.swap(true, Ordering::Relaxed) {
            out.push_str(&line(format_args!(
                "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace"
            )));
        }
        // A hook that panicked would abort: a write that fails is dropped.
        let _ = write(&out, false);
    }));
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
        for c in "\u{7f}\u{85}\u{9b}\u{61c}\u{180e}\u{200b}\u{200c}\u{200d}\u{200e}\u{200f}\
                  \u{2028}\u{2029}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2060}\u{2061}\u{2062}\
                  \u{2063}\u{2064}\u{2066}\u{2067}\u{2068}\u{2069}\u{206a}\u{206b}\u{206c}\u{206d}\
                  \u{206e}\u{206f}\u{feff}\u{fff9}\u{fffa}\u{fffb}\u{e0000}\u{e0001}\u{e0041}\u{e007f}\
                  \r\t"
            .chars()
        {
            let out = escape(&c.to_string());
            assert!(out.starts_with('\\'), "{:04x} printed as {out:?}", c as u32);
        }
        // A character next to them is not: the soft hyphen and a combining
        // accent are shown by a terminal, not acted on.
        assert_eq!(escape("\u{ad}\u{301}"), "\u{ad}\u{301}");
        // Nor are their neighbours: U+2065 is unassigned, U+FFFC the object
        // replacement character a terminal shows, U+E0080 past the tags.
        assert_eq!(
            escape("\u{2065}\u{fffc}\u{e0080}\u{e0100}"),
            "\u{2065}\u{fffc}\u{e0080}\u{e0100}"
        );
        assert_eq!(escape("\u{e0001}x"), r"\u{e0001}x");
    }

    #[test]
    fn a_json_line_is_escaped_and_still_reads_as_the_same_json() {
        let value = serde_json::json!({
            "file": HOSTILE,
            "plain": PLAIN,
            "del": "\u{7f}\u{9b}",
            "tags": "\u{e0001}\u{e0065}\u{e006e}\u{e007f} flag",
            "invisible": "\u{2061}\u{180e}\u{fffb}",
        });
        let out = json_line(&value);
        assert_clean(&out);
        assert_eq!(out.matches('\n').count(), 1);
        let back: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(back, value);
        assert!(out.contains(r"\u202e") && out.contains(r"\u007f"), "{out}");
        // A tag as JSON writes it, a surrogate pair, not `\ue0001`.
        assert!(out.contains(r"\udb40\udc01\udb40\udc65"), "{out}");
        assert!(!out.contains(r"\ue00"), "{out}");
        for name in PLAIN {
            assert!(out.contains(&serde_json::to_string(name).unwrap()), "{out}");
        }
    }

    #[test]
    fn a_panic_is_said_as_the_default_hook_says_it_its_message_escaped() {
        let at = std::panic::Location::caller();
        let message: Box<dyn std::any::Any + Send> =
            Box::new(format!("cannot read d{HOSTILE}: Permission denied"));
        let out = panic_head(Some("main"), Some(at), message.as_ref());
        assert_eq!(
            out,
            format!(
                "thread 'main' panicked at {at}:\ncannot read d{HOSTILE_SHOWN}: Permission denied\n"
            )
        );
        let fixed: Box<dyn std::any::Any + Send> = Box::new("plain");
        assert_eq!(
            panic_head(None, None, fixed.as_ref()),
            "thread '<unnamed>' panicked:\nplain\n"
        );
    }

    #[test]
    fn a_clap_error_quoting_an_argument_is_written_escaped_without_colour() {
        use clap::Parser as _;
        let arg = "--\u{1b}[31mRED\u{1b}]0;pwned\u{7}.txt";
        let args = ["fdoc", "convert", arg, "\u{202e}x\0"];
        let e = crate::cli::Cli::try_parse_from(args).unwrap_err();
        let out = clap_lines(&e, args.map(Into::into)).expect("an error goes to stderr");
        assert_clean(&out.replace('\n', ""));
        assert!(
            out.contains(r"'--\u{1b}[31mRED\u{1b}]0;pwned\u{7}.txt'"),
            "{out}"
        );
        assert!(out.starts_with("error: unexpected argument"), "{out}");
        // Help is clap's to write, to stdout.
        let help = crate::cli::Cli::try_parse_from(["fdoc", "--help"]).unwrap_err();
        assert!(clap_lines(&help, ["fdoc", "--help"].map(Into::into)).is_none());
    }

    /// `text` with its comments, string literals and character literals
    /// blanked (their newlines kept, so lines keep their numbers): what is
    /// left is code. Lifetimes (`'a`) are code. With it, each string
    /// literal's text and the line it starts on.
    fn code_of(text: &str) -> (String, Vec<(usize, String)>) {
        let c: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut strings = Vec::new();
        let mut i = 0;
        while i < c.len() {
            let rest = &c[i..];
            let ident_before = i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_');
            // A raw string's opening: `r`, `br` or `cr`, then `#`s, then `"`.
            let raw_open = (!ident_before).then(|| {
                let prefix = usize::from(matches!(rest.first(), Some('b' | 'c')));
                (rest.get(prefix) == Some(&'r')).then_some(())?;
                let hashes = rest[prefix + 1..]
                    .iter()
                    .take_while(|&&ch| ch == '#')
                    .count();
                (rest.get(prefix + 1 + hashes) == Some(&'"'))
                    .then_some((prefix + 1 + hashes, hashes))
            });
            let (end, string) = if rest.starts_with(&['/', '/']) {
                // A line comment, doc comments too.
                let n = rest.iter().position(|&ch| ch == '\n').unwrap_or(rest.len());
                (i + n, None)
            } else if rest.starts_with(&['/', '*']) {
                let (mut depth, mut j) = (0usize, i);
                while j < c.len() {
                    if c[j..].starts_with(&['/', '*']) {
                        depth += 1;
                        j += 2;
                    } else if c[j..].starts_with(&['*', '/']) {
                        depth -= 1;
                        j += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        j += 1;
                    }
                }
                (j, None)
            } else if let Some(Some((open, hashes))) = raw_open {
                let mut close = vec!['"'];
                close.extend(std::iter::repeat_n('#', hashes));
                let mut j = i + open + 1;
                while j < c.len() && !c[j..].starts_with(&close) {
                    j += 1;
                }
                let body: String = c[(i + open + 1).min(j)..j].iter().collect();
                ((j + close.len()).min(c.len()), Some(body))
            } else if rest[0] == '"' {
                let mut j = i + 1;
                while j < c.len() && c[j] != '"' {
                    j += if c[j] == '\\' { 2 } else { 1 };
                }
                let j = j.min(c.len());
                ((j + 1).min(c.len()), Some(c[i + 1..j].iter().collect()))
            } else if rest[0] == '\'' && rest.get(1) == Some(&'\\') {
                // `'\n'`, `'\''`, `'\u{1b}'`.
                let mut j = i + 3;
                while j < c.len() && c[j] != '\'' {
                    j += 1;
                }
                ((j + 1).min(c.len()), None)
            } else if rest[0] == '\'' && rest.get(2) == Some(&'\'') {
                (i + 3, None)
            } else {
                out.push(rest[0]);
                i += 1;
                continue;
            };
            if let Some(body) = string {
                strings.push((out.matches('\n').count() + 1, body));
            }
            out.extend(
                c[i..end]
                    .iter()
                    .map(|&ch| if ch == '\n' { '\n' } else { ' ' }),
            );
            i = end;
        }
        (out, strings)
    }

    /// The sinks that write a command's document to stdout, as it is: how
    /// many times each file names `stdout`, exactly.
    const DOCUMENT_SINKS: &[(&str, usize)] = &[
        // `Rendered::write_to` for `-o -`, and `write_out` without `-o`.
        ("commands/convert.rs", 2),
        // The AcroForm fields, as JSON.
        ("commands/forms.rs", 1),
        // The shell completion script.
        ("commands/completions.rs", 1),
    ];

    /// Where `text` prints past this module, by line, and how many times
    /// its code names `stdout`. A line is reported where its code
    ///
    /// - writes `print!`, `println!`, `eprint!`, `eprintln!` or `dbg!`,
    ///   with any brackets (not `print != 2`), or names one of them in a
    ///   `use` (`use std::eprintln as warn;`) or after `::`;
    /// - names `stderr`, or `stdout` as the `sinks`th and more, as a whole
    ///   identifier (`std::io::stderr`, a `use` of it, `let err =
    ///   std::io::stderr;`), but not a field or a method of something else
    ///   (`output.stdout`, `command.stderr(..)`) nor a field set
    ///   (`Output { stdout: .. }`);
    ///
    /// or where a string literal holds `/dev/stderr` or `/dev/tty` (not
    /// `/dev/stdout`: `convert` names it, as an output that is stdout).
    fn bypasses(text: &str, sinks: usize) -> (Vec<usize>, usize) {
        let (code, strings) = code_of(text);
        let chars: Vec<char> = code.chars().collect();
        let ident = |ch: char| ch.is_alphanumeric() || ch == '_';
        let after = |k: usize| chars[k..].iter().copied().find(|ch| !ch.is_whitespace());
        let before = |k: usize| {
            chars[..k]
                .iter()
                .rev()
                .copied()
                .find(|ch| !ch.is_whitespace())
        };
        let mut found = Vec::new();
        let (mut line, mut in_use, mut named) = (1usize, false, 0usize);
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '\n' => line += 1,
                ';' => in_use = false,
                _ => {}
            }
            if !ident(chars[i]) || (i > 0 && ident(chars[i - 1])) {
                i += 1;
                continue;
            }
            let start = i;
            while i < chars.len() && ident(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let macro_form = after(i) == Some('!')
                && chars[i..]
                    .iter()
                    .copied()
                    .filter(|ch| !ch.is_whitespace())
                    .nth(1)
                    != Some('=');
            let pathed = start >= 2 && chars[..start].ends_with(&[':', ':']);
            let member = before(start) == Some('.');
            let field_set = after(i) == Some(':') && !chars[i..].starts_with(&[':', ':']);
            let bad = match word.as_str() {
                "use" => {
                    in_use = true;
                    false
                }
                "print" | "println" | "eprint" | "eprintln" | "dbg" => {
                    macro_form || pathed || in_use
                }
                "stderr" | "Stderr" => !member && !field_set,
                "stdout" | "Stdout" if !member && !field_set => {
                    named += 1;
                    named > sinks
                }
                _ => false,
            };
            if bad && found.last() != Some(&line) {
                found.push(line);
            }
        }
        for (line, body) in strings {
            if ["/dev/stderr", "/dev/tty"].iter().any(|t| body.contains(t)) {
                found.push(line);
            }
        }
        found.sort_unstable();
        found.dedup();
        (found, named)
    }

    #[test]
    fn the_scan_sees_code_and_not_text() {
        let text = "let a = \"// eprintln!(x)\"; eprintln!{\"{a}\"};\n\
                    /* println!(\"y\") /* nested */ stdout() */ let b = '\"';\n\
                    let err = std::io::stderr; // print!(\"z\")\n\
                    let s = r#\"dbg!(\"q\")\"#; fn f<'a>(x: &'a str) {}\n\
                    std :: io :: stdout().lock(); print ! (\"w\");\n\
                    use std::eprintln as warn;\n\
                    use std::{io, println};\n\
                    let t = std::fs::write(\"/dev/tty\", b\"x\");\n\
                    let u = \"/dev/stderr\";\n";
        let (found, stdouts) = bypasses(text, 0);
        assert_eq!(found, [1, 3, 5, 6, 7, 8, 9]);
        assert_eq!(stdouts, 1);
        assert_eq!(bypasses(text, 1).0, [1, 3, 5, 6, 7, 8, 9]);
        let (code, _) = code_of(text);
        assert!(!code.contains("dbg") && code.contains("fn f<'a>(x: &'a str)"));
        // Not a print, nor the process's streams.
        let fine = "say!(\"{x}\"); show_row(&[]); let my_stdout = o.stdout.len();\n\
                    let e = out.stderr; cmd.stderr(Stdio::null());\n\
                    if print != 2 { let o = Output { stdout: v, stderr: w, status }; }\n\
                    let p = \"stdout\"; // stderr()\n";
        assert_eq!(bypasses(fine, 0), (vec![], 0));
    }

    /// A raw string that holds a quote: read as a plain string it would
    /// end at that quote, and what follows in it would be code.
    #[test]
    fn the_scan_reads_a_raw_string_to_its_end() {
        for text in [
            "let a = r#\"a\" eprintln!(x) \"#;",
            "let a = br##\"a\"# std::io::stderr() \"##;",
            "let a = cr#\"a\"b dbg!(1) \"#;",
        ] {
            assert_eq!(bypasses(text, 0), (vec![], 0), "{text}");
        }
        assert_eq!(bypasses("let a = r\"x\"; eprintln!(y);", 0).0, [1]);
    }

    /// A line printed past this module would print a file's names
    /// unescaped: any such line in the crate's sources fails here
    /// ([`bypasses`]), and so does a document sink named a number of times
    /// other than [`DOCUMENT_SINKS`] says. What the scan cannot see: a
    /// handle on stdout one of the document sinks passes on and something
    /// else writes a message to, a terminal reached another way (a raw file
    /// descriptor, a path built at run time), a macro defined outside the
    /// crate that prints, and what the crate's dependencies print
    /// themselves.
    #[test]
    fn nothing_prints_to_a_terminal_but_this_module() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![src.clone()];
        let mut found = Vec::new();
        let mut sinks_seen = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let rel = path
                    .strip_prefix(&src)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if path.extension().is_none_or(|x| x != "rs") || rel == "term.rs" {
                    continue;
                }
                let sinks = DOCUMENT_SINKS
                    .iter()
                    .find(|(file, _)| *file == rel)
                    .map_or(0, |(_, n)| *n);
                let text = std::fs::read_to_string(&path).unwrap();
                let (lines, named) = bypasses(&text, sinks);
                for n in lines {
                    let l = text.lines().nth(n - 1).unwrap_or_default();
                    found.push(format!("src/{rel}:{n}: {}", l.trim()));
                }
                if sinks > 0 {
                    sinks_seen.push((rel.clone(), named));
                    if named != sinks {
                        found.push(format!(
                            "src/{rel}: names stdout {named} time(s), DOCUMENT_SINKS says {sinks}"
                        ));
                    }
                }
            }
        }
        assert_eq!(sinks_seen.len(), DOCUMENT_SINKS.len(), "{sinks_seen:?}");
        assert!(
            found.is_empty(),
            "write through term::say!/show!/show_row/show_json instead:\n{}",
            found.join("\n")
        );
    }
}
