//! A recording's tracks as packets: where each lies in the file, when it
//! is, and whether it is a keyframe; and what its codec needs to be read
//! again (its configuration record, its rate and channels).
//!
//! Read from the container's own index where it has one (an ISO base
//! media file's sample tables, an AVI file's `idx1`), or by walking its
//! packets (Matroska's blocks, Ogg's pages, a transport stream's packets),
//! no packet's payload read. Only one audio track and the first video
//! track are kept: one is what is separated, the other what a video is cut
//! into segments by.
//!
//! Every packet lies within the file, and is not empty: a table pointing
//! past the end, a size that overflows, is cut where the file stops being
//! what it says, never trusted. At most [`MAX_PACKETS`] are listed for a
//! track, so a table of four billion entries costs at most so many.

use crate::probe::{Container, TrackKind};
use std::borrow::Cow;

/// The most packets listed for one track: some 18 hours of 60-frame video,
/// or 26 hours of AAC at 48 kHz. Past it, the rest of the track is not
/// read, and the reading says so ([`Stream::truncated`]).
pub const MAX_PACKETS: usize = 4_000_000;

/// The most bytes a track gathered from scattered packets holds
/// ([`Stream::own`]): 1 GiB, some 18 hours of 128 kbit/s audio.
pub(crate) const MAX_OWNED: usize = 1 << 30;

/// The longest configuration record kept (a codec's private data): far past
/// any real one (a few dozen bytes; Vorbis' three headers some kilobytes).
pub(crate) const MAX_CONFIG: usize = 1 << 20;

/// One packet of a track: `len` bytes at `at` in the file, starting at
/// `time_us` microseconds (its decoding time; its presentation time where
/// the container states no other, [`Stream::presented`]) from the
/// recording's start, presented `cts_us` after it (B-frames).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Packet {
    pub(crate) at: usize,
    pub(crate) len: u32,
    pub(crate) time_us: u64,
    /// When it is shown, from when it is decoded: an ISO base media file's
    /// composition offset (`ctts`, `trun`), an FLV tag's composition time.
    pub(crate) cts_us: i32,
    pub(crate) key: bool,
}

impl Packet {
    /// When it is shown, as its container times it, before any edit.
    pub(crate) fn pts_us(&self) -> u64 {
        self.time_us.saturating_add_signed(i64::from(self.cts_us))
    }
}

/// A stretch of a track that its edit list plays: from `from_us` to `to_us`
/// on the track's own clock (`u64::MAX`, to its end), at `at_us` in the
/// recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edit {
    pub(crate) at_us: u64,
    pub(crate) from_us: u64,
    pub(crate) to_us: u64,
}

/// How a PCM track lays out its samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pcm {
    /// Bits a sample: 8, 16, 24, 32 (64 for a float).
    pub(crate) bits: u16,
    pub(crate) big_endian: bool,
    pub(crate) float: bool,
    /// An 8-bit sample is signed (QuickTime's `twos`), not unsigned as in WAV.
    pub(crate) signed_8: bool,
}

/// The codecs this module tells apart; the others by the name the probe
/// gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Codec {
    Aac,
    /// MPEG audio, layer 1, 2 or 3.
    MpegAudio,
    Opus,
    Vorbis,
    Flac,
    Pcm(Pcm),
    Vp8,
    H264,
    Other,
}

/// A track: its packets, in decoding order, and what reading them needs.
#[derive(Debug, Clone)]
pub(crate) struct Stream {
    pub(crate) kind: TrackKind,
    pub(crate) codec: Codec,
    /// The codec by its common name, as the probe gives it.
    pub(crate) name: String,
    /// The codec's configuration: AAC's AudioSpecificConfig, the Opus
    /// identification header (`OpusHead`), FLAC's metadata blocks
    /// (STREAMINFO first, no `fLaC`), H.264's `avcC` record. Empty where there is none.
    pub(crate) config: Vec<u8>,
    /// Vorbis' three header packets.
    pub(crate) headers: Vec<Vec<u8>>,
    /// Samples a second, for audio; 0 where not stated.
    pub(crate) rate: u32,
    pub(crate) channels: u16,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// How its picture is turned to be shown (a phone held upright stores it
    /// lying on its side): an ISO base media file's track header matrix, or
    /// the same said of a Matroska track's roll. `None` where none is stated.
    pub(crate) matrix: Option<[u8; 36]>,
    /// Bytes each packet lost to Matroska's header stripping, put back
    /// before it is used.
    pub(crate) strip: Vec<u8>,
    pub(crate) packets: Vec<Packet>,
    /// The packets' bytes, where the container scatters them (a transport
    /// stream's payloads, cut in packets of 188 bytes): each packet's `at`
    /// is then in here, not in the file. Empty where packets are in the file.
    pub(crate) own: Vec<u8>,
    /// The packets are already framed as their elementary stream is (AAC
    /// in ADTS frames, as a transport stream carries it): joined, they are
    /// the stream.
    pub(crate) framed: bool,
    /// More packets were indexed than [`MAX_PACKETS`], or the index ran past
    /// the end of the file: the packets listed are what could be read.
    pub(crate) truncated: bool,
    /// The track's duration, where it states one, in microseconds.
    pub(crate) duration_us: Option<u64>,
    /// The track as its container describes it, to be written again into a
    /// file of the same container ([`super::segment`]): an ISO base media
    /// file's sample entry box, a Matroska `TrackEntry` element, an AVI
    /// stream's header (`strh`) and format (`strf`) chunks. Empty where
    /// it was not kept.
    pub(crate) entry: Vec<u8>,
    /// Its clock's units a second, where the container states one (an ISO
    /// base media file's `mdhd`); 0 where times are in microseconds only.
    pub(crate) timescale: u32,
    /// The time its presentation starts at, an edit list's media time: the
    /// first frames before it are not shown (an encoder's B-frame delay).
    pub(crate) shift_us: u64,
    /// How long after the recording starts the track does: the empty edits
    /// its edit list opens with.
    pub(crate) delay_us: u64,
    /// What its edit list plays, where it has one, in the order it does.
    pub(crate) edits: Vec<Edit>,
    /// Its edit list plays it in pieces that copying its packets does not
    /// give: some of it twice or out of order, or pictures cut in the middle.
    pub(crate) rearranged: bool,
    /// Some of its samples are described by another sample entry than the
    /// first, the one kept: what reads them all as the first one's reads
    /// some of them wrong.
    pub(crate) mixed: bool,
    /// How long each of its packets lasts, where the track states it
    /// (Matroska's `DefaultDuration`); else 0.
    pub(crate) frame_us: u64,
    /// Its packets' times are when they are shown, not decoded (Matroska,
    /// which states no decoding time): in decoding order, not time order.
    pub(crate) presented: bool,
    /// The most packets listed for it: [`MAX_PACKETS`], or fewer for a
    /// track whose every packet is kept as more than its place (a text
    /// track's cues, [`crate::subtitles`]).
    pub(crate) max_packets: usize,
    /// The bytes its packets hold in all, as they are read.
    bytes: u64,
}

impl Stream {
    pub(crate) fn new(kind: TrackKind, codec: Codec, name: String) -> Self {
        Stream {
            kind,
            codec,
            name,
            config: Vec::new(),
            headers: Vec::new(),
            rate: 0,
            channels: 0,
            width: 0,
            height: 0,
            matrix: None,
            strip: Vec::new(),
            packets: Vec::new(),
            own: Vec::new(),
            framed: false,
            truncated: false,
            duration_us: None,
            entry: Vec::new(),
            timescale: 0,
            shift_us: 0,
            delay_us: 0,
            edits: Vec::new(),
            rearranged: false,
            mixed: false,
            frame_us: 0,
            presented: false,
            max_packets: MAX_PACKETS,
            bytes: 0,
        }
    }

    /// When packet `p` is shown, on the recording's clock: its decoding time
    /// and composition offset, less the edit list's start, after its delay;
    /// 0 for one before it.
    pub(crate) fn shown_us(&self, p: &Packet) -> u64 {
        self.placed_us(p).max(0) as u64
    }

    /// [`Stream::shown_us`], below 0 for a packet that is decoded and not
    /// shown: what comes before an edit list's start.
    pub(crate) fn placed_us(&self, p: &Packet) -> i64 {
        let at = i128::from(p.pts_us()) + i128::from(self.delay_us) - i128::from(self.shift_us);
        at.clamp(i128::from(i64::MIN / 4), i128::from(i64::MAX / 4)) as i64
    }

    /// The bytes of `p`, as the codec reads them.
    pub(crate) fn payload<'a>(&'a self, data: &'a [u8], p: &Packet) -> Cow<'a, [u8]> {
        let from = if self.own.is_empty() { data } else { &self.own };
        let body = &from[p.at..p.at + p.len as usize];
        if self.strip.is_empty() {
            Cow::Borrowed(body)
        } else {
            let mut v = Vec::with_capacity(self.strip.len() + body.len());
            v.extend_from_slice(&self.strip);
            v.extend_from_slice(body);
            Cow::Owned(v)
        }
    }

    /// Add a packet of `len` bytes at `at`, if it lies within `data` and is
    /// not empty, and the track is under [`MAX_PACKETS`]. `false` once no
    /// more is taken: a caller stops its walk.
    pub(crate) fn push(
        &mut self,
        data_len: usize,
        at: usize,
        len: u64,
        time_us: u64,
        key: bool,
    ) -> bool {
        self.push_shown(data_len, at, len, time_us, 0, key)
    }

    /// [`Stream::push`], the packet shown `cts_us` after it is decoded.
    pub(crate) fn push_shown(
        &mut self,
        data_len: usize,
        at: usize,
        len: u64,
        time_us: u64,
        cts_us: i32,
        key: bool,
    ) -> bool {
        if self.packets.len() >= self.max_packets.min(MAX_PACKETS) {
            self.truncated = true;
            return false;
        }
        let Ok(len32) = u32::try_from(len) else {
            self.truncated = true;
            return false;
        };
        let Some(end) = at.checked_add(len32 as usize) else {
            self.truncated = true;
            return false;
        };
        if end > data_len {
            self.truncated = true;
            return false;
        }
        if len32 > 0 {
            // Packets do not overlap: a track whose packets hold more than
            // twice the file lists the same bytes again and again, and would
            // be written out at any size.
            self.bytes += len + self.strip.len() as u64;
            if self.bytes / 2 > data_len as u64 {
                self.truncated = true;
                return false;
            }
            self.packets.push(Packet {
                at,
                len: len32,
                time_us,
                cts_us,
                key,
            });
        }
        true
    }

    /// Add `bytes` as a packet held by the stream ([`Stream::own`]), within
    /// [`MAX_OWNED`] bytes in all.
    pub(crate) fn push_owned(&mut self, bytes: &[u8], time_us: u64, key: bool) -> bool {
        if self.own.len().saturating_add(bytes.len()) > MAX_OWNED {
            self.truncated = true;
            return false;
        }
        let at = self.own.len();
        self.own.extend_from_slice(bytes);
        let len = self.own.len();
        self.push(len, at, bytes.len() as u64, time_us, key)
    }

    /// When the track ends: its stated duration, else its last packet's
    /// time.
    pub(crate) fn end_us(&self) -> u64 {
        let last = self.packets.last().map_or(0, |p| p.time_us);
        self.duration_us.unwrap_or(last).max(last)
    }
}

/// The tracks kept of a recording.
#[derive(Debug, Default)]
pub(crate) struct Demuxed {
    pub(crate) audio: Option<Stream>,
    pub(crate) video: Option<Stream>,
}

impl Demuxed {
    /// When the first thing it holds is shown or heard, on its container's
    /// clock, which may start later than 0: a Matroska file cut out of a
    /// longer one keeps the times it had there. ffmpeg counts from here.
    pub(crate) fn start_us(&self) -> u64 {
        // The first picture shown is among the first few decoded.
        [&self.audio, &self.video]
            .into_iter()
            .flatten()
            .filter_map(|s| s.packets.iter().take(64).map(|p| s.shown_us(p)).min())
            .min()
            .unwrap_or(0)
    }
}

/// Why a recording's packets could not be listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotDemuxed(pub(crate) String);

/// The tracks of `data`, a file of `container`. A container whose packets
/// this module does not list (ASF) is refused, with why. Its sound is the
/// track `audio` tells, by what its container tells it by
/// ([`crate::Track::id`]); the first, where it tells none.
pub(crate) fn demux(
    data: &[u8],
    container: Container,
    audio: Option<u64>,
) -> Result<Demuxed, NotDemuxed> {
    match container {
        Container::Mp4 | Container::QuickTime | Container::ThreeGpp => {
            super::bmff::demux(data, audio)
        }
        Container::Matroska | Container::WebM => super::mkv::demux(data, audio),
        Container::Avi => super::avi::demux(data, audio),
        Container::MpegTs => super::ts::demux_ts(data, audio),
        Container::MpegPs => super::ts::demux_ps(data),
        Container::Flv => super::flv::demux(data),
        Container::Asf => Err(NotDemuxed(
            "its packets are not read here (ASF holds Windows Media codecs, which no model \
             takes once separated)"
                .into(),
        )),
        // AIFF's PCM is big-endian, which WAV is not: it is rewritten.
        Container::Aiff => aiff(data),
        // Files of audio alone are their own elementary stream.
        Container::Wav
        | Container::MpegAudio
        | Container::Adts
        | Container::Flac
        | Container::Ogg => Err(NotDemuxed("it is audio alone".into())),
    }
}

/// An AIFF or AIFF-C file's PCM, from its `COMM` and `SSND` chunks, in
/// packets of a second or so of whole sample frames.
fn aiff(data: &[u8]) -> Result<Demuxed, NotDemuxed> {
    let compressed = data.get(8..12) == Some(b"AIFC");
    let mut at = 12usize;
    let (mut comm, mut ssnd) = (None, None);
    for _ in 0..4096 {
        let (Some(id), Some(size)) = (data.get(at..at + 4), data.get(at + 4..at + 8)) else {
            break;
        };
        let size = u32::from_be_bytes(size.try_into().unwrap_or_default()) as usize;
        let body = &data[at + 8..data.len().min((at + 8).saturating_add(size))];
        match id {
            b"COMM" => comm = Some(body),
            b"SSND" => ssnd = Some(body),
            _ => {}
        }
        at = (at + 8).saturating_add(size).saturating_add(size & 1);
    }
    let comm = comm.ok_or_else(|| NotDemuxed("its common chunk (COMM) is missing".into()))?;
    let ssnd = ssnd.ok_or_else(|| NotDemuxed("its sound data chunk (SSND) is missing".into()))?;
    let mut c = crate::bytes::Cursor::at(comm, 0);
    let short = || NotDemuxed("its common chunk (COMM) is cut short".into());
    let channels = c.u16_be().ok_or_else(short)?;
    let frames = c.u32_be().ok_or_else(short)?;
    let bits = c.u16_be().ok_or_else(short)?;
    let rate = c
        .take(10)
        .and_then(crate::probe::aiff::extended)
        .ok_or_else(short)?;
    let code = if compressed {
        c.fourcc().ok_or_else(short)?
    } else {
        *b"NONE"
    };
    // A sample of 12 or 20 bits is stored in whole bytes, left-justified:
    // as WAV stores it, with its bytes' width as its bits.
    let stored = bits.div_ceil(8).saturating_mul(8);
    let pcm = |big_endian, float, signed_8| Pcm {
        bits: stored,
        big_endian,
        float,
        signed_8,
    };
    let codec = match &code {
        b"NONE" | b"twos" | b"in24" | b"in32" => Codec::Pcm(pcm(true, false, true)),
        b"sowt" => Codec::Pcm(pcm(false, false, true)),
        b"raw " => Codec::Pcm(pcm(false, false, false)),
        b"fl32" | b"FL32" | b"fl64" | b"FL64" => Codec::Pcm(pcm(true, true, false)),
        _ => Codec::Other,
    };
    let name = if matches!(codec, Codec::Pcm(_)) {
        "PCM".to_string()
    } else {
        crate::probe::aiff::aifc_codec(&code)
    };
    let mut s = Stream::new(TrackKind::Audio, codec, name);
    s.channels = channels;
    s.rate = rate as u32;
    // Sample frames are whole bytes: AIFF rounds a sample up to its bytes.
    let block = usize::from(channels) * usize::from(bits.div_ceil(8));
    let offset = crate::bytes::Cursor::at(ssnd, 0).u32_be().unwrap_or(0) as usize;
    let start = offset_in(data, ssnd)
        .saturating_add(8)
        .saturating_add(offset);
    let end = offset_in(data, ssnd) + ssnd.len();
    let wanted = (frames as usize).saturating_mul(block);
    let end = end.min(start.saturating_add(wanted));
    if block == 0 || start >= end {
        return Ok(Demuxed {
            audio: Some(s),
            video: None,
        });
    }
    // A second at most, and a megabyte, of whole sample frames: one at least,
    // which 65,535 channels make larger than that.
    let second = (s.rate as usize).max(1).saturating_mul(block);
    let step = second.min(1 << 20).max(block) / block * block;
    let mut at = start;
    while at < end {
        let len = step.min(end - at);
        let time = us(((at - start) / block) as u64, u64::from(s.rate));
        if !s.push(data.len(), at, len as u64, time, true) {
            break;
        }
        at += len;
    }
    s.duration_us = Some(us(((end - start) / block) as u64, u64::from(s.rate)));
    Ok(Demuxed {
        audio: Some(s),
        video: None,
    })
}

/// `n` units of `1 / scale` second, in microseconds, signed, within what
/// a packet's composition offset holds.
pub(crate) fn us_signed(n: i64, scale: u64) -> i32 {
    if scale == 0 {
        return 0;
    }
    let v = i128::from(n) * 1_000_000 / i128::from(scale);
    v.clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

/// `n` units of `1 / scale` second, in microseconds, saturating.
pub(crate) fn us(n: u64, scale: u64) -> u64 {
    if scale == 0 {
        return 0;
    }
    u64::try_from(u128::from(n) * 1_000_000 / u128::from(scale)).unwrap_or(u64::MAX)
}

/// Where `part`, a slice of `data`, starts in it.
pub(crate) fn offset_in(data: &[u8], part: &[u8]) -> usize {
    (part.as_ptr() as usize).saturating_sub(data.as_ptr() as usize)
}

/// A codec named by the probe's common name, for the codecs told apart.
pub(crate) fn codec_of(name: &str) -> Codec {
    match name {
        "AAC" => Codec::Aac,
        "MP3" | "MP2" | "MP1" | "MPEG audio" => Codec::MpegAudio,
        "Opus" => Codec::Opus,
        "Vorbis" => Codec::Vorbis,
        "FLAC" => Codec::Flac,
        "VP8" => Codec::Vp8,
        "H.264" => Codec::H264,
        _ => Codec::Other,
    }
}

/// The NAL units of an H.264 Annex B stream (start codes `00 00 01` or
/// `00 00 00 01` before each), their start codes left out.
pub(crate) fn annexb_nals(b: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= b.len() && starts.len() < 4096 {
        if b[i] == 0 && b[i + 1] == 0 && b[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|&s| {
            let mut e = s - 3;
            while e > 0 && b[e - 1] == 0 {
                e -= 1;
            }
            e
        })
        .chain(std::iter::once(b.len()))
        .collect();
    starts
        .into_iter()
        .zip(ends)
        .filter(|(s, e)| s < e)
        .map(move |(s, e)| &b[s..e])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annex_b_nal_units_are_split_at_their_start_codes() {
        let b = [
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 4, 5,
        ];
        let nals: Vec<&[u8]> = annexb_nals(&b).collect();
        assert_eq!(nals, vec![&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 4, 5]]);
        assert_eq!(annexb_nals(&[1, 2, 3]).count(), 0);
    }

    #[test]
    fn a_packet_past_the_file_or_empty_is_not_listed() {
        let mut s = Stream::new(TrackKind::Audio, Codec::Aac, "AAC".into());
        assert!(s.push(100, 0, 10, 0, true));
        assert!(s.push(100, 10, 0, 0, true));
        assert!(!s.push(100, 95, 10, 0, true));
        assert!(!s.push(100, usize::MAX, 10, 0, true));
        assert_eq!(s.packets.len(), 1);
        assert!(s.truncated);
    }

    #[test]
    fn times_are_microseconds_and_saturate() {
        assert_eq!(us(48_000, 48_000), 1_000_000);
        assert_eq!(us(1, 0), 0);
        assert_eq!(us(u64::MAX, 1), u64::MAX);
    }
}
