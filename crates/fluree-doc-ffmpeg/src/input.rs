//! What ffmpeg is given to read, and how it is named to it.

use crate::Error;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The container a recording is in, as the caller read it: ffmpeg is told,
/// not left to guess, so that it opens the file as that and nothing else (a
/// playlist that names other files, say).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Demuxer {
    Wav,
    Aiff,
    /// MPEG audio frames.
    Mp3,
    /// AAC in ADTS frames.
    Adts,
    Flac,
    Ogg,
    /// MP4, MOV, 3GP.
    Mov,
    /// Matroska and WebM.
    Matroska,
    Avi,
    MpegTs,
    /// An MPEG program stream.
    MpegPs,
    Flv,
    Asf,
}

impl Demuxer {
    /// ffmpeg's name for it.
    fn name(self) -> &'static str {
        match self {
            Demuxer::Wav => "wav",
            Demuxer::Aiff => "aiff",
            Demuxer::Mp3 => "mp3",
            Demuxer::Adts => "aac",
            Demuxer::Flac => "flac",
            Demuxer::Ogg => "ogg",
            Demuxer::Mov => "mov",
            Demuxer::Matroska => "matroska",
            Demuxer::Avi => "avi",
            Demuxer::MpegTs => "mpegts",
            Demuxer::MpegPs => "mpeg",
            Demuxer::Flv => "flv",
            Demuxer::Asf => "asf",
        }
    }
}

/// Which of a recording's sound tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    /// The `n`-th, from 0, in the container's order.
    Nth(usize),
    /// The one the container numbers so: an ISO base media file's track ID,
    /// a transport stream's PID.
    Id(u32),
}

impl Track {
    /// ffmpeg's `-map` for it.
    pub(crate) fn map(self) -> String {
        match self {
            Track::Nth(n) => format!("0:a:{n}"),
            Track::Id(id) => format!("0:i:{id}"),
        }
    }
}

/// A recording ffmpeg reads.
#[derive(Debug)]
pub struct Input<'a> {
    path: std::borrow::Cow<'a, Path>,
    demuxer: Demuxer,
    /// The sound track read with its pictures ([`Input::with_sound`]).
    sound: Track,
    /// The file written for a recording held in memory, removed with it.
    _held: Option<Temporary>,
}

impl<'a> Input<'a> {
    /// The file at `path`: ffmpeg reads it itself, and nothing of it is
    /// held here.
    pub fn file(path: &'a Path, demuxer: Demuxer) -> Input<'a> {
        Input {
            path: path.into(),
            demuxer,
            sound: Track::Nth(0),
            _held: None,
        }
    }

    /// The same, its sound track the one `track` says, not the first: a
    /// recording starts with the first of its pictures or of that sound,
    /// and all ffmpeg gives is timed from there, whichever it is asked for.
    pub fn with_sound(self, track: Track) -> Self {
        Input {
            sound: track,
            ..self
        }
    }

    /// A recording held in memory (an e-mail's attachment, what was piped
    /// in), written to a file of the system's temporary directory that only
    /// its user reads, and that is removed when this is dropped: most
    /// containers are read by seeking, which a pipe does not do.
    pub fn bytes(data: &[u8], demuxer: Demuxer) -> Result<Input<'static>, Error> {
        let held = Temporary::write(data).map_err(|e| {
            Error::Input(format!(
                "writing it to {}: {e}",
                std::env::temp_dir().display()
            ))
        })?;
        Ok(Input {
            path: held.0.clone().into(),
            demuxer,
            sound: Track::Nth(0),
            _held: Some(held),
        })
    }

    /// The options and the name it is given to ffmpeg by. The name is
    /// `file:` and an absolute path: no name is then an option (`-y`), a
    /// protocol (`http:…`), or read as a pattern, the demuxer being named.
    pub(crate) fn args(&self) -> Result<Vec<OsString>, Error> {
        let path = std::path::absolute(&self.path)
            .map_err(|e| Error::Input(format!("{}: {e}", self.path.display())))?;
        let mut name = OsString::from("file:");
        name.push(path);
        let mut args: Vec<OsString> = ["-protocol_whitelist", "file,pipe", "-f"]
            .map(OsString::from)
            .to_vec();
        args.push(self.demuxer.name().into());
        args.push("-i".into());
        args.push(name);
        Ok(args)
    }

    /// What follows a run's own output. Of a transport or program stream,
    /// ffmpeg counts time from the first packet of the tracks it is asked
    /// for, not of the file: asked for the sound alone, one that starts
    /// three seconds after the picture is given from 0. A second output of
    /// both tracks, of no length and written nowhere, has it count from the
    /// first of the two.
    pub(crate) fn clock(&self) -> Vec<OsString> {
        if !matches!(self.demuxer, Demuxer::MpegTs | Demuxer::MpegPs) {
            return Vec::new();
        }
        let sound = format!("{}?", self.sound.map());
        [
            "-map", "0:V:0?", "-map", &sound, "-c", "copy", "-t", "0", "-f", "null", "-",
        ]
        .map(OsString::from)
        .to_vec()
    }
}

/// A file of this process's own, removed when dropped.
#[derive(Debug)]
struct Temporary(PathBuf);

impl Temporary {
    fn write(data: &[u8]) -> std::io::Result<Temporary> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut last = None;
        for _ in 0..16 {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            let path = std::env::temp_dir().join(format!(
                "fdoc-{}-{}-{nanos:08x}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let mut open = std::fs::OpenOptions::new();
            // New, or not at all: never a file or a link put there before.
            open.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                open.mode(0o600);
            }
            match open.open(&path) {
                Ok(mut f) => {
                    let held = Temporary(path);
                    f.write_all(data)?;
                    return Ok(held);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| std::io::ErrorKind::AlreadyExists.into()))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_name_is_never_an_option_a_protocol_or_a_relative_name() {
        for name in [
            "-y",
            "http://host/x",
            "concat:a|b",
            "x%03d.png",
            "a b'\"$(id)",
        ] {
            let args = Input::file(Path::new(name), Demuxer::Mov).args().unwrap();
            let last = args.last().unwrap().to_string_lossy().into_owned();
            let path = last
                .strip_prefix("file:")
                .unwrap_or_else(|| panic!("{last}"));
            assert!(Path::new(path).is_absolute(), "{last}");
            assert_eq!(args[args.len() - 2], "-i");
            assert_eq!(args[2..4], ["-f", "mov"].map(OsString::from));
        }
    }

    #[test]
    fn a_recording_in_memory_is_a_private_file_removed_with_it() {
        let i = Input::bytes(b"abc", Demuxer::Wav).unwrap();
        let path = i.path.to_path_buf();
        assert_eq!(std::fs::read(&path).unwrap(), b"abc");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        drop(i);
        assert!(!path.exists());
    }
}
