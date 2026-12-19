//! An ffmpeg the user installed, run as a subprocess to decode what this
//! repository does not: a recording's sound as samples ([`Ffmpeg::pcm`]) or
//! as FLAC ([`Ffmpeg::flac`]), a video's frames as pictures
//! ([`Ffmpeg::frames`]).
//!
//! **ffmpeg is never shipped**, linked or downloaded: it is found
//! ([`Ffmpeg::find`]) at a path the caller gives, else on `PATH`, and a
//! reading that needs it says what to install where it is not there. Why it
//! is a program apart and not a decoder in the tree (licences, patents,
//! codecs, isolation) is in `docs/design/ffmpeg.md`.
//!
//! # What it runs in
//!
//! A recording is untrusted, and ffmpeg is a large body of C reading it. So
//! each run:
//!
//! - is given its arguments as a list, no shell between, the input always
//!   as `file:` and an absolute path, so that no file name is an option, a
//!   protocol or a pattern;
//! - is told the container (`-f`), so that a file cannot pass for a
//!   playlist that names others, and may open nothing but files and pipes
//!   (`-protocol_whitelist file,pipe`);
//! - has nothing on its standard input, and an environment cleared but for
//!   what finds its libraries (no `FFREPORT`);
//! - is killed once the time spent *waiting for it* passes
//!   [`Limits::wait`]: a caller that takes an hour over what it read does
//!   not use it up;
//! - has its memory capped ([`Limits::memory`]), and what it writes bounded
//!   by its reader;
//! - is killed, with what it started, when its handle is dropped: on every
//!   way out, an error or a panic included.
//!
//! How much of that each system enforces differs:
//!
//! | | Linux | macOS | Windows |
//! | --- | --- | --- | --- |
//! | memory cap | the kernel's (`RLIMIT_DATA`), set before ffmpeg starts | looked at every 100 ms, and ffmpeg killed past it | the kernel's (a job object), set just after it starts |
//! | writes no file | the kernel's (`RLIMIT_FSIZE` 0) | the kernel's (`RLIMIT_FSIZE` 0) | by its arguments alone |
//! | killed with what it started | its process group | its process group | its job |
//! | if this process is killed or interrupted | killed by the kernel; what it started is not, and ends at its next write | it and what it started end at their next write, their pipe closed | killed with its job |
//!
//! It is not a sandbox: ffmpeg runs as the user, and on no system is it kept
//! from reading the user's files or the network by anything but its
//! arguments.

#![warn(missing_docs)]

mod filter;
mod find;
mod input;
mod os;
mod run;

pub use filter::{FrameOptions, FrameRun, Picture};
pub use input::{Demuxer, Input, Track};
pub use run::Pcm;

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The oldest ffmpeg run: 5.1 (2022), the first with `-fps_mode`.
pub const MIN_VERSION: (u32, u32) = (5, 1);

/// The samples a second [`Ffmpeg::pcm`] and [`Ffmpeg::flac`] give.
pub const SAMPLE_RATE: u32 = 16_000;

/// What one run may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most time spent waiting for it: an hour.
    pub wait: Duration,
    /// The most memory it holds, in bytes: 2 GiB. Decoding 4K HEVC on four
    /// threads takes some 600 MB.
    pub memory: u64,
    /// The threads it decodes with: four. Each holds frames of its own.
    pub threads: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            wait: Duration::from_secs(3600),
            memory: 2 << 30,
            threads: 4,
        }
    }
}

/// Why ffmpeg gave nothing, or not all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// There is none: where it was looked for.
    NotFound(String),
    /// The file found is not an ffmpeg that runs: why.
    NotRunnable {
        /// The file tried.
        path: PathBuf,
        /// What running it came to.
        why: String,
    },
    /// Older than [`MIN_VERSION`].
    TooOld {
        /// The file found.
        path: PathBuf,
        /// The version it states.
        version: String,
    },
    /// Killed: the time waiting for it passed [`Limits::wait`].
    TimedOut(Duration),
    /// Killed, or refused memory, at [`Limits::memory`] bytes.
    Memory(u64),
    /// What it gave passed the bound on it, in bytes.
    TooMuch(u64),
    /// It ended in an error: what it said last.
    Failed(String),
    /// The input could not be handed to it.
    Input(String),
}

/// How to install ffmpeg, said wherever it is missing.
pub const INSTALL: &str = "install it (`apt install ffmpeg`, `brew install ffmpeg`, `winget \
     install ffmpeg`; https://ffmpeg.org/download.html), or name it with media.ffmpeg in the \
     config or FDOC_FFMPEG";

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (major, minor) = MIN_VERSION;
        match self {
            Error::NotFound(looked) => write!(
                f,
                "ffmpeg is not installed ({looked}): {INSTALL}; it is not part of this program"
            ),
            Error::NotRunnable { path, why } => {
                write!(
                    f,
                    "{} does not run as ffmpeg: {why}; {INSTALL}",
                    path.display()
                )
            }
            Error::TooOld { path, version } => write!(
                f,
                "{} is ffmpeg {version}, and {major}.{minor} or later is needed: {INSTALL}",
                path.display()
            ),
            Error::TimedOut(d) => write!(
                f,
                "ffmpeg was stopped after {} s waiting for it (media.ffmpeg_timeout_seconds)",
                d.as_secs()
            ),
            Error::Memory(n) => write!(
                f,
                "ffmpeg was stopped at its memory cap, {} MiB (media.ffmpeg_max_memory)",
                n >> 20
            ),
            Error::TooMuch(n) => write!(f, "ffmpeg gave more than the {n} bytes taken of it"),
            Error::Failed(why) => write!(f, "ffmpeg failed: {why}"),
            Error::Input(why) => write!(f, "the recording could not be given to ffmpeg: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// An ffmpeg found, its version checked, and what its runs may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ffmpeg {
    path: PathBuf,
    version: String,
    limits: Limits,
}

impl Ffmpeg {
    /// The ffmpeg at `given`, or, `None`, the first on `PATH`; run once for
    /// its version, which must be [`MIN_VERSION`] or later.
    ///
    /// `PATH` is walked here, its absolute directories only: a system that
    /// also looks in the working directory would run a file of that name
    /// lying beside a recording.
    pub fn find(given: Option<&Path>, limits: Limits) -> Result<Ffmpeg, Error> {
        find::find(given, limits)
    }

    /// The file run.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its version as it states it: `8.0.1-3ubuntu2`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Its name and version, as a reading records what decoded it:
    /// `ffmpeg 8.0.1-3ubuntu2`.
    pub fn label(&self) -> String {
        format!("ffmpeg {}", self.version)
    }

    /// What its runs may take.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The sound `track` of `input`, decoded: [`SAMPLE_RATE`], mono, 32-bit
    /// float samples, read as they are made, so that neither the file nor
    /// its sound is held. At most `max_ms` of it is decoded.
    ///
    /// The samples are on the recording's clock: a track that starts after
    /// the recording does, or stops for a while, is silence there. Channels
    /// are mixed as ffmpeg mixes them, the low-frequency one left out.
    pub fn pcm(&self, input: &Input<'_>, track: Track, max_ms: u64) -> Result<Pcm, Error> {
        run::pcm(self, input, track, max_ms)
    }

    /// The sound `track` of `input`, decoded as [`Ffmpeg::pcm`] decodes it,
    /// as a FLAC file of 16-bit samples, at most `max_bytes` long.
    pub fn flac(&self, input: &Input<'_>, track: Track, max_bytes: u64) -> Result<Vec<u8>, Error> {
        run::flac(self, input, track, max_bytes)
    }

    /// The frames to keep of the first video track of `input`, each handed
    /// to `each` as it is decoded: one is held at a time. See
    /// [`FrameOptions`] for which are kept.
    pub fn frames(
        &self,
        input: &Input<'_>,
        options: &FrameOptions,
        each: &mut dyn FnMut(Picture),
    ) -> FrameRun {
        filter::frames(self, input, options, each)
    }
}
