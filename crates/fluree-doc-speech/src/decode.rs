//! A file's sound, decoded and resampled to what an engine hears: 16 kHz
//! mono 32-bit float ([`crate::SAMPLE_RATE`]).
//!
//! Decoding is symphonia's (MPL-2.0, used as published, unmodified), which
//! reads, in pure Rust:
//!
//! - containers: WAV, AIFF, CAF, MP3 and MP2 streams, ADTS (`.aac`), FLAC,
//!   Ogg, ISO base media (MP4, M4A, MOV, 3GP), Matroska and WebM;
//! - codecs: PCM (integer, float, A-law, µ-law), ADPCM (Microsoft, IMA),
//!   MP1, MP2, MP3, AAC-LC, ALAC, FLAC, Vorbis.
//!
//! It does **not** decode Opus, nor AC-3, E-AC-3, DTS or WMA, and reads no
//! AVI, MPEG transport or program stream, FLV or ASF container: such a file
//! is refused, naming what it holds ([`DecodeError`]). A video's sound is
//! its first audio track symphonia decodes; its pictures are not read.
//!
//! Samples are made as they are asked for ([`crate::PcmSource`]), a packet
//! at a time, so decoding holds the file (borrowed, not copied), one
//! packet's samples and the resampler's chunk, never the whole sound.
//!
//! Channels are mixed to one: the low-frequency effects channels left out
//! (no speech is in them), the others averaged, a front centre channel
//! counted twice where there are more than two (in a film's or a
//! broadcast's mix, the dialogue's channel). The rate is converted by
//! rubato (MIT or Apache-2.0): its FFT resampler for the rates audio is
//! made at, its sinc resampler for any other.
//!
//! Hostile files: the sample rate a track states must be between
//! [`MIN_RATE`] and [`MAX_RATE`], its channels at most [`MAX_CHANNELS`];
//! the packets read are bounded ([`Limits`]); a packet that does not decode
//! is skipped and counted ([`Decoded::bad_packets`]); a file cut short ends
//! where its last whole packet does ([`Decoded::truncated`]); a panic in
//! the decoder is caught and the file refused.

use crate::{PcmSource, SpeechError, SAMPLE_RATE};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, Fft, FixedAsync, FixedSync, Resampler, SincInterpolationParameters,
    SincInterpolationType, WindowFunction,
};
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};
use symphonia::core::audio::{Channels, GenericAudioBufferRef, Position};
use symphonia::core::codecs::audio::well_known::*;
use symphonia::core::codecs::audio::{AudioCodecId, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

/// The lowest sample rate read: telephone speech is 8 kHz, and the
/// test tones of this repository 4 kHz. Lower is no recording of speech.
pub const MIN_RATE: u32 = 1_000;

/// The highest sample rate read: 384 kHz, the highest studio rate.
pub const MAX_RATE: u32 = 384_000;

/// The most channels a track may have: a 22.2 mix has 24.
pub const MAX_CHANNELS: usize = 64;

/// The most times a stream may ask for its decoder to be reset (a chained
/// Ogg file, one recording after another, asks once a link).
pub const MAX_RESETS: usize = 256;

/// Malformed packets in a row, none decoding, after which the rest of the
/// file is taken for noise and not read.
pub const MAX_BAD_RUN: usize = 1_000;

/// The frames the resampler converts at once.
const CHUNK: usize = 1024;

/// How much a decoding may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most packets read, of every track: a file of empty packets is
    /// stopped here rather than read for ever. By default one a
    /// millisecond of four hours ([`crate::DEFAULT_MAX_DURATION_MS`]), many
    /// times what any codec packs.
    pub max_packets: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits::for_duration_ms(crate::DEFAULT_MAX_DURATION_MS)
    }
}

impl Limits {
    /// The limits of a recording heard to `ms`: a packet a millisecond,
    /// and a minute more.
    pub fn for_duration_ms(ms: u64) -> Self {
        Limits {
            max_packets: ms.saturating_add(60_000),
        }
    }
}

/// Why a file's sound was not decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// No container symphonia reads.
    NotRead,
    /// A container symphonia reads, which it could not open: what it said.
    Unreadable(String),
    /// A container read, with no audio track.
    NoSound,
    /// Audio tracks, none of a codec decoded here: their codecs' names.
    Codecs(Vec<String>),
    /// A track's sample rate or channels out of bounds, or the stream
    /// failing before any sound.
    Invalid(String),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecodeError::NotRead => f.write_str(
                "its sound is in no container the decoder reads (WAV, AIFF, CAF, MP3, ADTS AAC, \
                 FLAC, Ogg, MP4/M4A/MOV/3GP, Matroska/WebM)",
            ),
            DecodeError::Unreadable(why) => {
                write!(
                    f,
                    "the decoder (symphonia) could not open its container: {why}"
                )
            }
            DecodeError::NoSound => f.write_str("it holds no sound track to hear"),
            DecodeError::Codecs(names) => {
                let opus = names.iter().any(|n| n == "Opus");
                write!(
                    f,
                    "its sound is {}, which the decoder (symphonia) does not decode",
                    names.join(", ")
                )?;
                if opus {
                    f.write_str(": symphonia has no Opus decoder yet")?;
                }
                f.write_str(
                    "; convert the sound first (e.g. `ffmpeg -i IN -vn -c:a flac OUT.flac`), or \
                     have it read by the model",
                )
            }
            DecodeError::Invalid(why) => f.write_str(why),
        }
    }
}

impl From<DecodeError> for SpeechError {
    fn from(e: DecodeError) -> Self {
        match e {
            DecodeError::NoSound => SpeechError::NoSound,
            e => SpeechError::Decode(e.to_string()),
        }
    }
}

/// The common name of a codec symphonia names but does not decode.
fn codec_name(id: AudioCodecId) -> String {
    let named = [
        (CODEC_ID_OPUS, "Opus"),
        (CODEC_ID_AC3, "AC-3"),
        (CODEC_ID_EAC3, "E-AC-3"),
        (CODEC_ID_AC4, "AC-4"),
        (CODEC_ID_DCA, "DTS"),
        (CODEC_ID_TRUEHD, "Dolby TrueHD"),
        (CODEC_ID_WMA, "WMA"),
        (CODEC_ID_SPEEX, "Speex"),
        (CODEC_ID_MUSEPACK, "Musepack"),
        (CODEC_ID_ATRAC3, "ATRAC3"),
        (
            CODEC_ID_AAC,
            "AAC other than LC in one or two channels (HE-AAC, or 5.1)",
        ),
    ];
    named
        .iter()
        .find(|(c, _)| *c == id)
        .map_or_else(|| format!("codec {id:?}"), |(_, n)| n.to_string())
}

/// A file's sound, decoded as it is read: a [`PcmSource`].
pub struct Decoded<'a> {
    format: Box<dyn FormatReader + 'a>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    limits: Limits,
    packets: u64,
    resets: usize,
    bad_run: usize,
    /// Samples ready, at [`SAMPLE_RATE`], from `ready_at` on.
    ready: Vec<f32>,
    ready_at: usize,
    /// The conversion of the current rate, if it is not 16 kHz.
    rate: u32,
    resampler: Option<Converter>,
    /// One channel's samples, and the planes of the last packet.
    mono: Vec<f32>,
    planes: Vec<Vec<f32>>,
    weights: Option<(Channels, Vec<f32>)>,
    ended: bool,
    /// The codec decoded, as symphonia names it (`mp3`, `aac`).
    pub codec: String,
    /// The track's rate and channels, as first decoded.
    pub source_rate: u32,
    pub source_channels: usize,
    /// Packets that did not decode, skipped.
    pub bad_packets: usize,
    /// The stream ended in an error past its first sound: a file cut short.
    pub truncated: bool,
    /// Samples given out.
    pub samples: u64,
}

impl std::fmt::Debug for Decoded<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoded")
            .field("codec", &self.codec)
            .field("source_rate", &self.source_rate)
            .field("source_channels", &self.source_channels)
            .field("samples", &self.samples)
            .finish()
    }
}

/// Open `data`'s sound: its container probed, by its content and, as a
/// hint, its `extension`; its first audio track that decodes chosen.
pub fn open<'a>(
    data: &'a [u8],
    extension: Option<&str>,
    limits: Limits,
) -> Result<Decoded<'a>, DecodeError> {
    catch_unwind(AssertUnwindSafe(|| open_inner(data, extension, limits)))
        .unwrap_or_else(|_| Err(DecodeError::Invalid(panicked())))
}

fn panicked() -> String {
    "the decoder failed on this file (symphonia panicked reading it): it is malformed".into()
}

fn open_inner<'a>(
    data: &'a [u8],
    extension: Option<&str>,
    limits: Limits,
) -> Result<Decoded<'a>, DecodeError> {
    let mss = MediaSourceStream::new(
        Box::new(Cursor::new(data)),
        MediaSourceStreamOptions::default(),
    );
    let mut hint = Hint::new();
    if let Some(ext) = extension {
        hint.with_extension(ext);
    }
    let format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| match e {
            symphonia::core::errors::Error::Unsupported(_) => DecodeError::NotRead,
            e => DecodeError::Unreadable(e.to_string()),
        })?;
    let (track, decoder, codec) = pick(&*format)?;
    Ok(Decoded {
        format,
        decoder,
        track,
        limits,
        packets: 0,
        resets: 0,
        bad_run: 0,
        ready: Vec::new(),
        ready_at: 0,
        rate: 0,
        resampler: None,
        mono: Vec::new(),
        planes: Vec::new(),
        weights: None,
        ended: false,
        codec,
        source_rate: 0,
        source_channels: 0,
        bad_packets: 0,
        truncated: false,
        samples: 0,
    })
}

/// The first audio track of `format` a decoder is had for: its id, its
/// decoder and its codec's short name.
fn pick(
    format: &(dyn FormatReader + '_),
) -> Result<(u32, Box<dyn AudioDecoder>, String), DecodeError> {
    let registry = symphonia::default::get_codecs();
    let mut undecoded = Vec::new();
    let audio: Vec<_> = format
        .tracks()
        .iter()
        .filter_map(|t| Some((t.id, t.codec_params.as_ref()?.audio()?)))
        .collect();
    // The default audio track first, then the others in order.
    let first = format.default_track(TrackType::Audio).map(|t| t.id);
    let order = audio
        .iter()
        .filter(|(id, _)| Some(*id) == first)
        .chain(audio.iter().filter(|(id, _)| Some(*id) != first));
    for (id, params) in order {
        if let Some(rate) = params.sample_rate {
            check_rate(rate)?;
        }
        if let Some(ch) = &params.channels {
            check_channels(ch.count())?;
        }
        match registry.make_audio_decoder(params, &AudioDecoderOptions::default()) {
            Ok(d) => {
                let name = d.codec_info().short_name.to_string();
                return Ok((*id, d, name));
            }
            Err(_) => undecoded.push(codec_name(params.codec)),
        }
    }
    if audio.is_empty() {
        return Err(DecodeError::NoSound);
    }
    undecoded.dedup();
    Err(DecodeError::Codecs(undecoded))
}

fn check_rate(rate: u32) -> Result<(), DecodeError> {
    if (MIN_RATE..=MAX_RATE).contains(&rate) {
        Ok(())
    } else {
        Err(DecodeError::Invalid(format!(
            "its sound states a rate of {rate} Hz, outside the {MIN_RATE} to {MAX_RATE} Hz read"
        )))
    }
}

fn check_channels(n: usize) -> Result<(), DecodeError> {
    if (1..=MAX_CHANNELS).contains(&n) {
        Ok(())
    } else {
        Err(DecodeError::Invalid(format!(
            "its sound states {n} channels, outside the 1 to {MAX_CHANNELS} read"
        )))
    }
}

/// How much each channel counts in the mix to one ([`decode`](self)).
fn weights(channels: &Channels) -> Vec<f32> {
    let n = channels.count();
    let mut w = vec![1.0f32; n];
    if let Channels::Positioned(p) = channels {
        // Planes are in the order of their position's bit.
        for (i, pos) in p.iter().enumerate() {
            if pos == Position::LFE1 || pos == Position::LFE2 {
                w[i] = 0.0;
            } else if pos == Position::FRONT_CENTER && n > 2 {
                w[i] = 2.0;
            }
        }
    }
    let sum: f32 = w.iter().sum();
    if sum > 0.0 {
        w.iter_mut().for_each(|x| *x /= sum);
    } else {
        // Only low-frequency channels: heard as they are.
        w.iter_mut().for_each(|x| *x = 1.0 / n as f32);
    }
    w
}

impl Decoded<'_> {
    /// Decode packets until some samples are ready or the stream ends.
    fn step(&mut self) -> Result<(), SpeechError> {
        loop {
            if self.packets >= self.limits.max_packets {
                return Err(SpeechError::Decode(format!(
                    "it holds more than the {} packets read for a recording of the length heard",
                    self.limits.max_packets
                )));
            }
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return self.finish(),
                Err(Error::ResetRequired) => {
                    self.reset()?;
                    continue;
                }
                Err(Error::DecodeError(_)) if self.bad_run < MAX_BAD_RUN => {
                    self.packets += 1;
                    self.bad_packets += 1;
                    self.bad_run += 1;
                    continue;
                }
                Err(e) => {
                    if self.samples == 0 && self.ready.is_empty() && self.rate == 0 {
                        return Err(SpeechError::Decode(format!(
                            "its sound could not be read: {e}"
                        )));
                    }
                    self.truncated = true;
                    return self.finish();
                }
            };
            self.packets += 1;
            if packet.track_id != self.track {
                continue;
            }
            let buf = match self.decoder.decode(&packet) {
                Ok(b) => b,
                Err(Error::DecodeError(_)) | Err(Error::IoError(_))
                    if self.bad_run < MAX_BAD_RUN =>
                {
                    self.bad_packets += 1;
                    self.bad_run += 1;
                    continue;
                }
                Err(Error::ResetRequired) => {
                    self.reset()?;
                    continue;
                }
                Err(Error::DecodeError(_)) | Err(Error::IoError(_)) => {
                    self.truncated = true;
                    return self.finish();
                }
                Err(e) => {
                    return Err(SpeechError::Decode(format!(
                        "its sound could not be decoded: {e}"
                    )))
                }
            };
            self.bad_run = 0;
            let (rate, channels) = (buf.spec().rate(), buf.spec().channels().clone());
            check_rate(rate)?;
            check_channels(channels.count())?;
            if self.source_rate == 0 {
                self.source_rate = rate;
                self.source_channels = channels.count();
            }
            mix(
                &buf,
                &channels,
                &mut self.planes,
                &mut self.weights,
                &mut self.mono,
            );
            if rate != self.rate {
                // A new rate: what the old one holds is converted first.
                if let Some(mut r) = self.resampler.take() {
                    r.flush(&mut self.ready)?;
                }
                self.rate = rate;
                self.resampler = if rate == SAMPLE_RATE {
                    None
                } else {
                    Some(Converter::new(rate)?)
                };
            }
            match &mut self.resampler {
                None => self.ready.extend_from_slice(&self.mono),
                Some(r) => r.push(&self.mono, &mut self.ready)?,
            }
            if self.ready.len() > self.ready_at {
                return Ok(());
            }
        }
    }

    fn reset(&mut self) -> Result<(), SpeechError> {
        self.resets += 1;
        if self.resets > MAX_RESETS {
            return Err(SpeechError::Decode(format!(
                "its stream changes more than {MAX_RESETS} times"
            )));
        }
        let (track, decoder, _) = pick(&*self.format)?;
        self.track = track;
        self.decoder = decoder;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), SpeechError> {
        if let Some(mut r) = self.resampler.take() {
            r.flush(&mut self.ready)?;
        }
        self.ended = true;
        Ok(())
    }
}

/// `buf`'s channels mixed to one, into `mono`.
fn mix(
    buf: &GenericAudioBufferRef<'_>,
    channels: &Channels,
    planes: &mut Vec<Vec<f32>>,
    cached: &mut Option<(Channels, Vec<f32>)>,
    mono: &mut Vec<f32>,
) {
    buf.copy_to_vecs_planar::<f32>(planes);
    if cached.as_ref().is_none_or(|(c, _)| c != channels) {
        *cached = Some((channels.clone(), weights(channels)));
    }
    let w = &cached.as_ref().expect("set above").1;
    let frames = buf.frames();
    mono.clear();
    mono.resize(frames, 0.0);
    for (plane, &k) in planes.iter().zip(w) {
        if k == 0.0 {
            continue;
        }
        for (m, &s) in mono.iter_mut().zip(plane.iter().take(frames)) {
            *m += k * s;
        }
    }
    for m in mono.iter_mut() {
        if !m.is_finite() {
            *m = 0.0;
        }
        *m = m.clamp(-1.0, 1.0);
    }
}

impl PcmSource for Decoded<'_> {
    fn read(&mut self, out: &mut Vec<f32>, max: usize) -> Result<usize, SpeechError> {
        let mut given = 0;
        while given < max {
            if self.ready_at >= self.ready.len() {
                self.ready.clear();
                self.ready_at = 0;
                if self.ended {
                    break;
                }
                catch_unwind(AssertUnwindSafe(|| self.step()))
                    .unwrap_or_else(|_| Err(SpeechError::Decode(panicked())))?;
                continue;
            }
            let n = (max - given).min(self.ready.len() - self.ready_at);
            out.extend_from_slice(&self.ready[self.ready_at..self.ready_at + n]);
            self.ready_at += n;
            given += n;
        }
        self.samples += given as u64;
        Ok(given)
    }
}

/// One rate converted to [`SAMPLE_RATE`], a chunk at a time, its delay
/// trimmed and its tail flushed, so `n` frames in make `n × 16000 / rate`
/// out.
struct Converter {
    inner: Box<dyn Resampler<f32>>,
    rate: u32,
    pending: Vec<f32>,
    out: Vec<f32>,
    /// Frames of delay still to drop from the start of the output.
    delay: usize,
    frames_in: u64,
    frames_out: u64,
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

impl Converter {
    fn new(rate: u32) -> Result<Self, SpeechError> {
        let fail = |e: rubato::ResamplerConstructionError| {
            SpeechError::Decode(format!(
                "its sound's rate of {rate} Hz cannot be converted: {e}"
            ))
        };
        // The FFT resampler works in blocks of the two rates' ratio: for
        // the rates audio is made at (8, 11.025, 22.05, 44.1, 48 kHz…) a
        // few hundred frames at most. Another rate, which may be prime, is
        // converted by the sinc resampler, whatever its ratio.
        let inner: Box<dyn Resampler<f32>> = if rate / gcd(rate, SAMPLE_RATE) <= 1_024 {
            Box::new(
                Fft::<f32>::new(
                    rate as usize,
                    SAMPLE_RATE as usize,
                    CHUNK,
                    1,
                    FixedSync::Input,
                )
                .map_err(fail)?,
            )
        } else {
            let params = SincInterpolationParameters {
                sinc_len: 128,
                f_cutoff: None,
                oversampling_factor: 128,
                interpolation: SincInterpolationType::Cubic,
                window: WindowFunction::BlackmanHarris2,
            };
            Box::new(
                Async::<f32>::new_sinc(
                    SAMPLE_RATE as f64 / rate as f64,
                    1.0,
                    &params,
                    CHUNK,
                    1,
                    FixedAsync::Input,
                )
                .map_err(fail)?,
            )
        };
        let delay = inner.output_delay();
        let out = vec![0.0; inner.output_frames_max()];
        Ok(Converter {
            inner,
            rate,
            pending: Vec::with_capacity(CHUNK * 2),
            out,
            delay,
            frames_in: 0,
            frames_out: 0,
        })
    }

    /// The frames owed for what came in.
    fn owed(&self) -> u64 {
        (self.frames_in * SAMPLE_RATE as u64).div_ceil(self.rate as u64)
    }

    fn push(&mut self, mono: &[f32], ready: &mut Vec<f32>) -> Result<(), SpeechError> {
        self.frames_in += mono.len() as u64;
        self.pending.extend_from_slice(mono);
        while self.pending.len() >= self.inner.input_frames_next() {
            let need = self.inner.input_frames_next();
            self.chunk(need, None, ready)?;
            self.pending.drain(..need);
        }
        Ok(())
    }

    /// One chunk: `need` frames of `pending`, the first `partial` of them
    /// real where given, the rest silence.
    fn chunk(
        &mut self,
        need: usize,
        partial: Option<usize>,
        ready: &mut Vec<f32>,
    ) -> Result<(), SpeechError> {
        let fail = |e: rubato::ResampleError| {
            SpeechError::Decode(format!("converting its sound's rate failed: {e}"))
        };
        let mut input = std::mem::take(&mut self.pending);
        if input.len() < need {
            input.resize(need, 0.0);
        }
        let out_len = self.out.len();
        let result = {
            let i = InterleavedSlice::new(&input[..need], 1, need)
                .map_err(|e| SpeechError::Decode(e.to_string()))?;
            let mut o = InterleavedSlice::new_mut(&mut self.out[..], 1, out_len)
                .map_err(|e| SpeechError::Decode(e.to_string()))?;
            let idx = rubato::Indexing {
                partial_len: partial,
                ..Default::default()
            };
            self.inner.process_into_buffer(&i, &mut o, Some(&idx))
        };
        if let Some(p) = partial {
            input.truncate(p);
        }
        self.pending = input;
        let (_, written) = result.map_err(fail)?;
        let skip = self.delay.min(written);
        self.delay -= skip;
        let owed = self.owed().saturating_sub(self.frames_out) as usize;
        let take = (written - skip).min(owed);
        ready.extend_from_slice(&self.out[skip..skip + take]);
        self.frames_out += take as u64;
        Ok(())
    }

    /// Convert what is pending, and run silence through until every frame
    /// owed is out.
    fn flush(&mut self, ready: &mut Vec<f32>) -> Result<(), SpeechError> {
        // A bound on the rounds: the delay still to come out and the frames
        // owed, in the frames a chunk gives, and a few more.
        let per =
            (self.inner.input_frames_next() as u64 * SAMPLE_RATE as u64 / self.rate as u64).max(1);
        let left = self.owed().saturating_sub(self.frames_out) + self.delay as u64;
        let mut rounds = left / per + 4;
        while self.frames_out < self.owed() && rounds > 0 {
            let need = self.inner.input_frames_next();
            let real = self.pending.len().min(need);
            self.chunk(need, Some(real), ready)?;
            self.pending.drain(..real);
            rounds -= 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV of `channels` channels of 16-bit PCM at `rate`, each frame
    /// made by `f(frame, channel)`.
    pub(crate) fn wav(
        rate: u32,
        channels: u16,
        frames: usize,
        f: impl Fn(usize, u16) -> f32,
    ) -> Vec<u8> {
        let data_len = frames * channels as usize * 2;
        let mut v = Vec::with_capacity(44 + data_len);
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&channels.to_le_bytes());
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        v.extend_from_slice(&(channels * 2).to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(data_len as u32).to_le_bytes());
        for i in 0..frames {
            for c in 0..channels {
                let s = (f(i, c).clamp(-1.0, 1.0) * 32767.0) as i16;
                v.extend_from_slice(&s.to_le_bytes());
            }
        }
        v
    }

    fn all(data: &[u8]) -> Result<(Vec<f32>, Decoded<'_>), SpeechError> {
        let mut d = open(data, Some("wav"), Limits::default())?;
        let mut out = Vec::new();
        while d.read(&mut out, 4096)? > 0 {}
        Ok((out, d))
    }

    fn sine(rate: u32, hz: f32) -> impl Fn(usize, u16) -> f32 {
        move |i, _| 0.5 * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin()
    }

    /// The tone's frequency, from its zero crossings.
    fn frequency(s: &[f32]) -> f32 {
        let crossings = s.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        crossings as f32 * SAMPLE_RATE as f32 / s.len() as f32
    }

    #[test]
    fn a_tone_at_any_rate_comes_out_at_16_khz_as_long_and_as_high() {
        for rate in [
            8_000, 11_025, 16_000, 22_050, 44_100, 48_000, 96_000, 44_101,
        ] {
            let wav = wav(rate, 1, rate as usize * 2, sine(rate, 440.0));
            let (pcm, d) = all(&wav).unwrap();
            assert_eq!(d.source_rate, rate);
            let want = 32_000usize;
            assert!(
                pcm.len().abs_diff(want) <= 1,
                "{rate}: {} samples",
                pcm.len()
            );
            let hz = frequency(&pcm[1000..pcm.len() - 1000]);
            assert!((hz - 440.0).abs() < 5.0, "{rate}: {hz} Hz");
        }
    }

    #[test]
    fn channels_are_mixed_to_one_and_the_bass_channel_left_out() {
        // A stereo file with the tone on the left only: heard, at half.
        let stereo = wav(16_000, 2, 16_000, |i, c| {
            if c == 0 {
                sine(16_000, 300.0)(i, 0)
            } else {
                0.0
            }
        });
        let (pcm, d) = all(&stereo).unwrap();
        assert_eq!(d.source_channels, 2);
        let peak = pcm.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.25).abs() < 0.02, "{peak}");
        // Six channels, WAV order FL FR FC LFE BL BR (a plain WAV of six
        // channels states no mask, so symphonia takes the default 5.1):
        // a tone in the LFE alone is not heard, in the centre it is.
        let lfe = wav(16_000, 6, 16_000, |i, c| {
            if c == 3 {
                sine(16_000, 300.0)(i, 0)
            } else {
                0.0
            }
        });
        let (pcm, d) = all(&lfe).unwrap();
        assert_eq!(d.source_channels, 6);
        let lfe_peak = pcm.iter().fold(0f32, |m, s| m.max(s.abs()));
        let centre = wav(16_000, 6, 16_000, |i, c| {
            if c == 2 {
                sine(16_000, 300.0)(i, 0)
            } else {
                0.0
            }
        });
        let (pcm, _) = all(&centre).unwrap();
        let centre_peak = pcm.iter().fold(0f32, |m, s| m.max(s.abs()));
        // Weights 1 1 2 0 1 1: the centre is a third of the mix.
        assert_eq!(lfe_peak, 0.0);
        assert!((centre_peak - 0.5 / 3.0).abs() < 0.005, "{centre_peak}");
    }

    #[test]
    fn a_rate_out_of_bounds_is_refused() {
        for rate in [1, 999, 1_000_000] {
            let w = wav(rate, 1, 100, |_, _| 0.0);
            let e = open(&w, Some("wav"), Limits::default())
                .map(|_| ())
                .unwrap_err();
            assert!(
                matches!(&e, DecodeError::Invalid(why) if why.contains("rate"))
                    || matches!(e, DecodeError::NotRead | DecodeError::Unreadable(_)),
                "{rate}: {e}"
            );
        }
    }

    #[test]
    fn a_file_cut_short_gives_what_it_holds() {
        let w = wav(16_000, 1, 16_000, sine(16_000, 440.0));
        let cut = &w[..w.len() / 2 + 1];
        let (pcm, _) = all(cut).unwrap();
        assert!((7_900..=8_100).contains(&pcm.len()), "{}", pcm.len());
    }

    #[test]
    fn what_is_not_sound_is_not_read() {
        assert_eq!(
            open(b"%PDF-1.7 not a recording at all", None, Limits::default())
                .map(|_| ())
                .unwrap_err(),
            DecodeError::NotRead
        );
        assert!(DecodeError::NotRead.to_string().contains("WAV"));
    }

    #[test]
    fn the_packets_read_are_bounded() {
        let w = wav(16_000, 1, 160_000, |_, _| 0.0);
        let mut d = open(&w, Some("wav"), Limits { max_packets: 3 }).unwrap();
        let mut out = Vec::new();
        let e = loop {
            match d.read(&mut out, 4096) {
                Ok(0) => panic!("read to the end past the packet limit"),
                Ok(_) => {}
                Err(e) => break e,
            }
        };
        assert!(e.to_string().contains("packets"), "{e}");
    }

    #[test]
    fn opus_is_refused_by_name() {
        let e = DecodeError::Codecs(vec!["Opus".into()]).to_string();
        assert!(e.contains("Opus") && e.contains("no Opus decoder"), "{e}");
    }
}
