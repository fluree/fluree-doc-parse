//! Finding ffmpeg and checking its version.

use crate::run::Running;
use crate::{Error, Ffmpeg, Limits, MIN_VERSION};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long `ffmpeg -version` may take: it reads nothing.
const VERSION_WAIT: Duration = Duration::from_secs(20);

const NAME: &str = if cfg!(windows) {
    "ffmpeg.exe"
} else {
    "ffmpeg"
};

pub(crate) fn find(given: Option<&Path>, limits: Limits) -> Result<Ffmpeg, Error> {
    let path = match given {
        Some(p) if p.is_file() => {
            std::path::absolute(p).map_err(|e| Error::NotFound(format!("{}: {e}", p.display())))?
        }
        Some(p) => return Err(Error::NotFound(format!("no file at {}", p.display()))),
        None => on_path(std::env::var_os("PATH").as_deref())
            .ok_or_else(|| Error::NotFound("not on PATH".into()))?,
    };
    let limits_then = Limits {
        wait: VERSION_WAIT.min(limits.wait),
        ..limits
    };
    let not_runnable = |why: String| Error::NotRunnable {
        path: path.clone(),
        why,
    };
    let args = ["-version"].map(OsString::from);
    let mut run = Running::start(&path, &args, limits_then).map_err(|e| match e {
        Error::Failed(why) => not_runnable(why),
        e => e,
    })?;
    let said = run
        .read_to_end(1 << 20)
        .map_err(|e| not_runnable(e.to_string()))?;
    let said = String::from_utf8_lossy(&said);
    let version = version(&said)
        .ok_or_else(|| not_runnable("it does not say it is ffmpeg".into()))?
        .to_string();
    if !new_enough(&version) {
        return Err(Error::TooOld { path, version });
    }
    Ok(Ffmpeg {
        path,
        version,
        limits,
    })
}

/// The first ffmpeg in the absolute directories of `path`.
fn on_path(path: Option<&OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(NAME))
        .find(|f| f.is_file())
}

/// The version `ffmpeg -version` states on its first line.
fn version(said: &str) -> Option<&str> {
    said.lines()
        .next()?
        .strip_prefix("ffmpeg version ")?
        .split_whitespace()
        .next()
        .filter(|v| v.len() <= 100)
}

/// Whether `version` is [`MIN_VERSION`] or later. A release is `8.0.1`,
/// `n7.1` or `5.1.6-0+deb12u1`; a build of the development branch
/// (`N-118000-g0123abc`, `2024-06-01-git-…`) states no release, and is
/// taken: what it lacks, if it is older, its first run says.
fn new_enough(version: &str) -> bool {
    let v = version.strip_prefix('n').unwrap_or(version);
    let mut parts = v.split(|c: char| !c.is_ascii_digit());
    let number = |s: Option<&str>| s.and_then(|s| s.parse::<u32>().ok());
    match number(parts.next()) {
        Some(major) if major < 1000 => (major, number(parts.next()).unwrap_or(0)) >= MIN_VERSION,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_read_off_the_first_line() {
        assert_eq!(
            version("ffmpeg version 8.0.1-3ubuntu2 Copyright (c) 2000-2025 the FFmpeg\nbuilt"),
            Some("8.0.1-3ubuntu2")
        );
        assert_eq!(version("sox 14.4"), None);
        assert_eq!(version(""), None);
    }

    #[test]
    fn a_release_before_5_1_is_too_old_and_a_development_build_is_taken() {
        for v in [
            "5.1",
            "5.1.6-0+deb12u1",
            "6.1.1-3ubuntu5",
            "n7.1",
            "8.0.1",
            "10.0",
        ] {
            assert!(new_enough(v), "{v}");
        }
        for v in ["4.4.2-0ubuntu0.22.04.1", "5.0.3", "n4.4", "3.4", "5"] {
            assert!(!new_enough(v), "{v}");
        }
        for v in ["N-118000-g0123abc", "2024-06-01-git-2c5d"] {
            assert!(new_enough(v), "{v}");
        }
    }

    #[test]
    fn a_relative_directory_of_the_path_is_not_looked_in() {
        let dir = std::env::temp_dir().join(format!("fdoc-on-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(NAME), b"").unwrap();
        let joined = std::env::join_paths([Path::new("."), Path::new(""), &dir]).unwrap();
        let found = on_path(Some(&joined));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, Some(dir.join(NAME)));
        let relative = std::env::join_paths([Path::new("."), Path::new("bin")]).unwrap();
        assert_eq!(on_path(Some(&relative)), None);
        assert_eq!(on_path(None), None);
    }

    #[test]
    fn none_where_it_is_said_to_be_says_where_and_how_to_install_it() {
        let e = find(Some(Path::new("/no/such/ffmpeg")), Limits::default()).unwrap_err();
        let said = e.to_string();
        assert!(matches!(e, Error::NotFound(_)), "{e:?}");
        for part in [
            "/no/such/ffmpeg",
            "apt install",
            "media.ffmpeg",
            "FDOC_FFMPEG",
        ] {
            assert!(said.contains(part), "{said}");
        }
    }
}
