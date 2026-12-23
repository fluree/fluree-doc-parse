//! One run of ffmpeg: started in its limits, read, and ended.

use crate::os::{self, Guard};
use crate::{Error, Ffmpeg, Input, Limits, Track, SAMPLE_RATE};
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::marker::PhantomData;
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How often a run is looked at.
const TICK: Duration = Duration::from_millis(100);

/// The longest line of what it says that is kept, in bytes.
const LINE: usize = 1000;

/// The last lines it said that an error quotes.
const QUOTED: usize = 3;

/// What the thread that reads and the one that watches share.
struct Watched {
    guard: Guard,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// The time spent waiting for it, the current wait aside.
    spent: Duration,
    /// When the current wait began; `None` while the caller is busy.
    waiting: Option<Instant>,
    /// It has ended and been waited for: its number may be another's.
    over: bool,
    /// Why it was killed.
    killed: Option<Error>,
}

impl Errors {
    fn note(&mut self, line: String) {
        self.count += 1;
        if self.last.len() == QUOTED {
            self.last.remove(0);
        }
        self.last.push(line);
    }
}

/// Takes `m`. A panic while it was held leaves plain values, all valid.
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Watched {
    fn state(&self) -> MutexGuard<'_, State> {
        locked(&self.state)
    }

    fn watch(&self, limits: Limits) {
        let mut s = self.state();
        while !s.over && s.killed.is_none() {
            let waited = s.spent + s.waiting.map_or(Duration::ZERO, |w| w.elapsed());
            if waited > limits.wait {
                s.killed = Some(Error::TimedOut(limits.wait));
            } else if self.guard.resident().is_some_and(|n| n > limits.memory) {
                s.killed = Some(Error::Memory(limits.memory));
            }
            if s.killed.is_some() {
                self.guard.kill();
                return;
            }
            s = match self.changed.wait_timeout(s, TICK) {
                Ok((s, _)) => s,
                Err(e) => e.into_inner().0,
            };
        }
    }
}

/// A line of what it says on its standard error.
enum Said {
    /// The time of a frame it gives, in seconds, as its `metadata` filter
    /// prints it.
    Time(f64),
    /// The scene score of that frame.
    Score(f64),
    /// Anything else: it runs at the level of errors.
    Error(String),
}

/// The errors it reported: how many, and the last [`QUOTED`].
#[derive(Default)]
struct Errors {
    count: u64,
    last: Vec<String>,
}

/// The most frames whose time is waited for at once: a recording whose own
/// text passes for those lines does not fill the memory here.
const TIMES: usize = 100_000;

/// An ffmpeg that runs. Dropped, it is killed, with what it started.
///
/// Kept on the thread that started it: Linux kills a process whose parent
/// *thread* ends, which is what ends ffmpeg if this process is killed.
pub(crate) struct Running {
    child: Child,
    out: ChildStdout,
    watched: Arc<Watched>,
    /// The time and the score of each frame it gives, with the errors
    /// reported before it, closed when it says no more.
    times: Receiver<(f64, f64, u64)>,
    errors: Arc<Mutex<Errors>>,
    memory: u64,
    _on_its_thread: PhantomData<*const ()>,
}

impl Running {
    pub(crate) fn start(
        program: &Path,
        args: &[OsString],
        limits: Limits,
    ) -> Result<Running, Error> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear();
        for name in os::ENVIRONMENT {
            if let Some(v) = std::env::var_os(name) {
                command.env(name, v);
            }
        }
        // Not the working directory: Windows looks for libraries in it.
        if let Some(dir) = program.parent() {
            command.current_dir(dir);
        }
        os::prepare(&mut command, limits.memory);
        let failed = |e: std::io::Error| Error::Failed(e.to_string());
        let mut child = command.spawn().map_err(failed)?;
        let guard = Guard::new(&child, limits.memory).map_err(|e| {
            let _ = child.kill();
            let _ = child.wait();
            failed(e)
        })?;
        let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
            unreachable!("both are piped above")
        };
        let watched = Arc::new(Watched {
            guard,
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let errors = Arc::<Mutex<Errors>>::default();
        let (tell, times) = std::sync::mpsc::sync_channel(TIMES);
        let e = Arc::clone(&errors);
        std::thread::spawn(move || {
            let mut time = None;
            listen(BufReader::new(err), |said| match said {
                Said::Time(t) => time = Some(t),
                // Full, the time is lost, and the frame refused for it.
                Said::Score(s) => {
                    if let Some(t) = time.take() {
                        let _ = tell.try_send((t, s, locked(&e).count));
                    }
                }
                Said::Error(line) => locked(&e).note(line),
            });
        });
        let w = Arc::clone(&watched);
        std::thread::spawn(move || w.watch(limits));
        Ok(Running {
            child,
            out,
            watched,
            times,
            errors,
            memory: limits.memory,
            _on_its_thread: PhantomData,
        })
    }

    /// Runs `f`, the time it takes counted as waiting for ffmpeg.
    fn waiting<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.watched.state().waiting = Some(Instant::now());
        let out = f(self);
        let mut s = self.watched.state();
        let waited = s.waiting.take().map_or(Duration::ZERO, |w| w.elapsed());
        s.spent += waited;
        out
    }

    fn killed(&self) -> Option<Error> {
        self.watched.state().killed.clone()
    }

    /// The next of its output; 0 at its end.
    pub(crate) fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let n = self.waiting(|r| loop {
            match r.out.read(buf) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                n => return n,
            }
        });
        match (self.killed(), n) {
            (Some(why), _) => Err(why),
            (None, n) => n.map_err(|e| Error::Failed(e.to_string())),
        }
    }

    /// Fills `buf`; `false` where its output ends at or before its end.
    pub(crate) fn fill(&mut self, mut buf: &mut [u8]) -> Result<bool, Error> {
        while !buf.is_empty() {
            match self.waiting(|r| r.out.read(buf)) {
                Ok(0) => return self.killed().map_or(Ok(false), Err),
                Ok(n) => buf = &mut buf[n..],
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(self.killed().unwrap_or(Error::Failed(e.to_string()))),
            }
        }
        Ok(true)
    }

    /// The time and the scene score of the next frame it gives, and the
    /// errors it reported before that frame.
    pub(crate) fn frame_time(&mut self) -> Option<(f64, f64, u64)> {
        self.waiting(|r| r.times.recv()).ok()
    }

    /// All it gives, at most `most` bytes, once it has ended well.
    pub(crate) fn read_to_end(&mut self, most: u64) -> Result<Vec<u8>, Error> {
        let mut all = Vec::new();
        let mut buf = vec![0; 64 << 10];
        loop {
            let n = self.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if (all.len() + n) as u64 > most {
                return Err(Error::TooMuch(most));
            }
            all.extend_from_slice(&buf[..n]);
        }
        self.finish()?;
        Ok(all)
    }

    /// Waits for it to end, its output read: an error where it ended in one.
    pub(crate) fn finish(&mut self) -> Result<(), Error> {
        let status = self.waiting(|r| {
            let mut pause = Duration::from_millis(1);
            loop {
                {
                    let mut s = r.watched.state();
                    // Ended, and not waited for yet: its number, and its
                    // group's, are still its own, and what it started and
                    // left running is killed by them. The state is held: the
                    // watch does not kill a number that is another's.
                    match r.watched.guard.ended(&mut r.child) {
                        Ok(false) => {}
                        ended => {
                            r.watched.guard.kill();
                            s.over = true;
                            r.watched.changed.notify_all();
                            return ended.and_then(|_| r.child.wait());
                        }
                    }
                }
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(20));
            }
        });
        // What it said last is on its way; a process that left its group,
        // outlives it and holds its standard error is not waited for,
        // whatever it goes on saying.
        let by = Instant::now() + Duration::from_secs(1);
        while self
            .times
            .recv_timeout(by.saturating_duration_since(Instant::now()))
            .is_ok()
        {}
        if let Some(why) = self.killed() {
            return Err(why);
        }
        match status {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => {
                let said = locked(&self.errors).last.join("; ");
                if said.contains("Cannot allocate memory") {
                    return Err(Error::Memory(self.memory));
                }
                Err(Error::Failed(if said.is_empty() {
                    s.to_string()
                } else {
                    said
                }))
            }
            Err(e) => Err(Error::Failed(e.to_string())),
        }
    }

    /// The errors it reported, and the last of them.
    pub(crate) fn errors(&self) -> (u64, Option<String>) {
        let e = locked(&self.errors);
        (e.count, e.last.last().cloned())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut s = self.watched.state();
        if !s.over {
            self.watched.guard.kill();
            // Killed: it ends at once, and its number is freed here.
            let _ = self.child.wait();
            s.over = true;
        }
        self.watched.changed.notify_all();
    }
}

/// Reads what it says, line by line, a long one cut.
fn listen(mut err: impl BufRead, mut tell: impl FnMut(Said)) {
    let mut line = Vec::new();
    loop {
        let (used, ended) = match err.fill_buf() {
            Ok([]) | Err(_) => break,
            Ok(b) => {
                let end = b.iter().position(|&c| c == b'\n');
                let part = &b[..end.unwrap_or(b.len())];
                let room = LINE.saturating_sub(line.len());
                line.extend_from_slice(&part[..part.len().min(room)]);
                (end.map_or(b.len(), |e| e + 1), end.is_some())
            }
        };
        err.consume(used);
        if ended {
            tell_line(&mut line, &mut tell);
        }
    }
    tell_line(&mut line, &mut tell);
}

fn tell_line(line: &mut Vec<u8>, tell: &mut impl FnMut(Said)) {
    let text = String::from_utf8_lossy(line).into_owned();
    line.clear();
    if let Some(s) = said(&text) {
        tell(s);
    }
}

/// One line of it. A frame's time and score are looked for anywhere in the
/// line: ffmpeg writes an error in pieces, and one may fall between two.
fn said(line: &str) -> Option<Said> {
    let number = |key: &str| {
        let (_, rest) = line.split_once(key)?;
        let n: f64 = rest.split_whitespace().next()?.parse().ok()?;
        n.is_finite().then_some(n)
    };
    if let Some(t) = number(" pts_time:") {
        return Some(Said::Time(t));
    }
    if let Some(s) = number("lavfi.scene_score=") {
        return Some(Said::Score(s));
    }
    // `[h264 @ 0x55d0c8a3f2c0] text`: the address says nothing.
    let text = match line.strip_prefix('[').and_then(|l| l.split_once("] ")) {
        Some((head, text)) => match head.split_once(" @ ") {
            Some((name, _)) => format!("{name}: {text}"),
            None => line.to_string(),
        },
        None => line.to_string(),
    };
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    // Said of sound Matroska holds while the file is opened, whatever is
    // read of it, and of nothing wrong: a packet the decoder refuses is
    // said in other words.
    if text == "opus: Error parsing Opus packet header." {
        return None;
    }
    (!text.is_empty()).then(|| Said::Error(text.to_string()))
}

/// The options every run over a recording begins with.
pub(crate) fn options(ffmpeg: &Ffmpeg) -> Vec<OsString> {
    let threads = ffmpeg.limits.threads.max(1).to_string();
    [
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-threads",
        &threads,
    ]
    .map(OsString::from)
    .to_vec()
}

/// The filter that makes a track the samples [`Ffmpeg::pcm`] gives: what is
/// missing of it (a late start, a hole) filled with silence, and its
/// channels mixed by weights that sum to 1 at most. Where a codec decodes to
/// floats (AAC, MP3), ffmpeg's own weights (`-ac 1`) sum to more: two
/// channels alike come out 3 dB louder, past full scale, and are clipped.
/// The centre, where a film's speech is, weighs twice a front channel, and
/// one behind about a third of one.
const SOUND: &str =
    "aresample=16000:async=1:first_pts=0:ochl=mono:rematrix_maxval=1:clev=1:slev=0.354";

/// What has ffmpeg count time from the start of `input` ([`Input::clock`]),
/// where it takes it: it copies no track it could not make out, a picture
/// whose size is not stated among what is there of it, and would end there,
/// with nothing given of the other. Tried alone first, at the cost of
/// opening the file.
pub(crate) fn clock(ffmpeg: &Ffmpeg, input: &Input<'_>) -> Result<Vec<OsString>, Error> {
    let clock = input.clock();
    if clock.is_empty() {
        return Ok(clock);
    }
    let mut args = options(ffmpeg);
    args.extend(input.args()?);
    args.extend(clock.iter().cloned());
    let mut run = Running::start(&ffmpeg.path, &args, ffmpeg.limits)?;
    match run.read_to_end(0) {
        Ok(_) => Ok(clock),
        Err(_) => Ok(Vec::new()),
    }
}

fn sound_args(ffmpeg: &Ffmpeg, input: &Input<'_>, track: Track) -> Result<Vec<OsString>, Error> {
    let mut args = options(ffmpeg);
    args.extend(input.args()?);
    args.push("-map".into());
    args.push(track.map().into());
    args.extend(["-vn", "-sn", "-dn", "-af", SOUND].map(OsString::from));
    Ok(args)
}

pub(crate) fn pcm(
    ffmpeg: &Ffmpeg,
    input: &Input<'_>,
    track: Track,
    max_ms: u64,
) -> Result<Pcm, Error> {
    let mut args = sound_args(ffmpeg, input, track)?;
    let most = format!("{}.{:03}", max_ms / 1000, max_ms % 1000);
    args.extend(["-t", &most, "-c:a", "pcm_f32le", "-f", "f32le", "pipe:1"].map(OsString::from));
    args.extend(clock(ffmpeg, input)?);
    Ok(Pcm {
        run: Running::start(&ffmpeg.path, &args, ffmpeg.limits)?,
        buf: vec![0; 64 << 10],
        held: 0,
        ended: false,
    })
}

pub(crate) fn flac(
    ffmpeg: &Ffmpeg,
    input: &Input<'_>,
    track: Track,
    max_bytes: u64,
) -> Result<Vec<u8>, Error> {
    let mut args = sound_args(ffmpeg, input, track)?;
    args.extend(
        [
            "-c:a",
            "flac",
            "-sample_fmt",
            "s16",
            "-map_metadata",
            "-1",
            "-f",
            "flac",
            "pipe:1",
        ]
        .map(OsString::from),
    );
    args.extend(clock(ffmpeg, input)?);
    let mut run = Running::start(&ffmpeg.path, &args, ffmpeg.limits)?;
    run.read_to_end(max_bytes)
}

/// A recording's sound as it is decoded: see [`Ffmpeg::pcm`].
pub struct Pcm {
    run: Running,
    buf: Vec<u8>,
    /// The bytes of a sample cut by the end of a read, at the buffer's start.
    held: usize,
    ended: bool,
}

impl Pcm {
    /// Appends the next samples to `out`: how many, 0 at the end. ffmpeg
    /// ending in an error is that error, once, after the samples it gave.
    pub fn read(&mut self, out: &mut Vec<f32>) -> Result<usize, Error> {
        if self.ended {
            return Ok(0);
        }
        loop {
            let n = match self.run.read(&mut self.buf[self.held..]) {
                Ok(n) => n,
                Err(e) => {
                    self.ended = true;
                    return Err(e);
                }
            };
            if n == 0 {
                self.ended = true;
                return self.run.finish().map(|()| 0);
            }
            let have = self.held + n;
            let whole = have / 4;
            out.extend(self.buf[..whole * 4].as_chunks::<4>().0.iter().map(|b| {
                let s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                // A float recording may hold anything.
                if s.is_finite() {
                    s.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            }));
            self.buf.copy_within(whole * 4..have, 0);
            self.held = have - whole * 4;
            if whole > 0 {
                return Ok(whole);
            }
        }
    }

    /// The errors ffmpeg reported so far (damage it read past, mostly), and
    /// the last of them.
    pub fn errors(&self) -> (u64, Option<String>) {
        self.run.errors()
    }
}

impl std::fmt::Debug for Pcm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pcm")
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

/// Keeps the sample rate and the filter in step.
const _: () = assert!(SAMPLE_RATE == 16_000);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_s_time_is_read_even_inside_an_error() {
        let Some(Said::Time(t)) = said("[h264 @ 0x55d0] frame:3    pts:640     pts_time:12.8")
        else {
            panic!()
        };
        assert_eq!(t, 12.8);
        assert!(matches!(
            said("lavfi.scene_score=0.067"),
            Some(Said::Score(s)) if s == 0.067
        ));
    }

    #[test]
    fn an_error_is_quoted_without_its_address_and_a_long_one_is_cut() {
        let mut all = Vec::new();
        let long = format!(
            "[aac @ 0x55d0] bad\x1b[0m frame\n\n{}\nlast",
            "x".repeat(5000)
        );
        listen(long.as_bytes(), |s| {
            if let Said::Error(e) = s {
                all.push(e);
            }
        });
        assert_eq!(all.len(), 3);
        assert_eq!(all[0], "aac: bad[0m frame");
        assert_eq!(all[1].len(), LINE);
        assert_eq!(all[2], "last");
        assert!(said("[opus @ 0x55d0] Error parsing Opus packet header.").is_none());
    }
}
