//! The `fdoc` binary's panic hook: a panic's message is written escaped,
//! as every other line on stderr is, with a backtrace where
//! `RUST_BACKTRACE` asks for one, as the default hook does.
//!
//! No input makes `fdoc` panic, so this test is a program of its own
//! (`harness = false`): run again as a child, it goes through
//! [`fluree_doc_cli::fdoc_main_from`], which installs the hook, then
//! panics with a message that quotes a hostile name.

use std::process::{Command, Output};

/// Set on the child run only.
const CHILD: &str = "FLUREE_DOC_CLI_PANIC_HOOK_CHILD";

fn child(env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.env(CHILD, "1")
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE");
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn main() {
    if std::env::var_os(CHILD).is_some() {
        let code = fluree_doc_cli::fdoc_main_from(["fdoc", "--version"].map(Into::into));
        assert_eq!(code, 0);
        panic!("cannot read d\u{1b}[31mX\u{202e}: Permission denied");
    }
    // `cargo nextest` asks a test program for its tests before it runs them,
    // and once more for the ignored ones, of which there is none.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--list") {
        if !args.iter().any(|a| a == "--ignored") {
            println!("panic_hook: test");
        }
        return;
    }
    let hint = "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace";
    // What each setting prints after the message: a hint, a backtrace, or
    // its every frame. `RUST_LIB_BACKTRACE` is for `Backtrace::capture`,
    // which the default hook does not read, and neither does this one.
    let cases: [(&[(&str, &str)], bool); 5] = [
        (&[], false),
        (&[("RUST_BACKTRACE", "0")], false),
        (&[("RUST_LIB_BACKTRACE", "1")], false),
        (
            &[("RUST_LIB_BACKTRACE", "0"), ("RUST_BACKTRACE", "1")],
            true,
        ),
        (&[("RUST_BACKTRACE", "full")], true),
    ];
    for (env, traced) in cases {
        let out = child(env);
        assert_eq!(out.status.code(), Some(101), "{env:?}: {out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(
            !err.contains('\u{1b}') && !err.contains('\u{202e}'),
            "{env:?}: {err:?}"
        );
        let mut lines = err.lines();
        assert!(
            lines.next().is_some_and(
                |l| l.starts_with("thread 'main' panicked at ") && l.contains("panic_hook.rs")
            ),
            "{env:?}: {err}"
        );
        assert_eq!(
            lines.next(),
            Some(r"cannot read d\u{1b}[31mX\u{202e}: Permission denied"),
            "{env:?}: {err}"
        );
        assert_eq!(err.contains("stack backtrace:"), traced, "{env:?}: {err}");
        assert_eq!(err.contains(hint), !traced, "{env:?}: {err}");
    }
    // `full` keeps the frames the short form trims.
    let short = String::from_utf8(child(&[("RUST_BACKTRACE", "1")]).stderr).unwrap();
    let full = String::from_utf8(child(&[("RUST_BACKTRACE", "full")]).stderr).unwrap();
    assert!(
        full.lines().count() > short.lines().count(),
        "{short}\n---\n{full}"
    );
    println!("panic_hook: ok");
}
