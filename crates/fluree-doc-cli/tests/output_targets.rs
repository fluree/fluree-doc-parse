//! `fdoc convert -o <path>` where the path is not a plain file: the
//! process's own standard output, redirected by a shell with `>` or `>>`.
#![cfg(unix)]

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fdoc-outputs-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `fdoc convert <input> -f md -o <out>`, its standard output sent to
/// `stdout`.
fn convert_to(dir: &Path, input: &Path, out: &str, stdout: std::fs::File) -> std::process::Output {
    let home = dir.join("home");
    Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .arg("convert")
        .arg(input)
        .args(["-f", "md", "--no-escalate", "-o", out])
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &home)
        .env("FDOC_HOME", &home)
        .stdout(Stdio::from(stdout))
        .output()
        .unwrap()
}

#[test]
fn dev_stdout_redirected_to_a_file_gets_the_output() {
    let dir = scratch("redirect");
    let input = dir.join("in.txt");
    std::fs::write(&input, "Hello there.\n").unwrap();
    let out = dir.join("out.md");

    // `fdoc convert in.txt -o /dev/stdout > out.md`
    std::fs::write(&out, "stale\n").unwrap();
    let file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&out)
        .unwrap();
    let o = convert_to(&dir, &input, "/dev/stdout", file);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let first = std::fs::read_to_string(&out).unwrap();
    assert!(first.contains("Hello there."), "{first:?}");
    assert!(!first.contains("stale"), "{first:?}");

    // `fdoc convert in.txt -o /dev/stdout >> out.md`: appended after what
    // is there, which stays.
    let file = OpenOptions::new().append(true).open(&out).unwrap();
    let o = convert_to(&dir, &input, "/dev/stdout", file);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let both = std::fs::read_to_string(&out).unwrap();
    assert_eq!(both, format!("{first}{first}"));
    let _ = std::fs::remove_dir_all(&dir);
}
