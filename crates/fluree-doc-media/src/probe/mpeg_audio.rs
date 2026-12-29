//! MPEG audio (MP3, and MP1/MP2) and AAC in ADTS frames: no container, only
//! frames, each opening with a sync word. An ID3v2 tag may come first.
//!
//! A sync word is eleven or twelve set bits, which other data holds by
//! chance (a UTF-16 text opens `FF FE`, an MPEG-1 Layer I header for most
//! letters after it), so a file is taken for frames only when the frame its
//! first header announces is followed by another of the same stream; a
//! file tagged ID3 vouches for itself. A file of one frame alone is a few
//! milliseconds of sound, and not taken.

use super::{Container, Probe, Track, TrackKind, Unreadable};
use crate::bytes::ms;

/// The length of an ID3v2 tag opening `data`, header and footer included,
/// if one does.
pub(super) fn id3_len(data: &[u8]) -> Option<usize> {
    let h = data.get(0..10)?;
    if &h[0..3] != b"ID3" || !(2..=4).contains(&h[3]) || h[6..10].iter().any(|&b| b & 0x80 != 0) {
        return None;
    }
    let size = h[6..10]
        .iter()
        .fold(0usize, |n, &b| (n << 7) | usize::from(b));
    let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
    Some(10 + size + footer)
}

/// Where the first frame of a tagged file is: past the tag, and past the
/// zero bytes some writers pad it with beyond its declared size (a
/// kilobyte at most is looked through).
fn after_tag(data: &[u8], tag: usize) -> usize {
    let rest = data.get(tag..).unwrap_or_default();
    let zeros = rest.iter().take(1024).take_while(|&&b| b == 0).count();
    tag + zeros
}

/// One MPEG audio frame header.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mpeg {
    /// 1 for MPEG-1, 2 for MPEG-2, 25 for MPEG-2.5.
    pub(crate) version: u8,
    /// 1, 2 or 3.
    pub(crate) layer: u8,
    /// Kilobits a second.
    pub(crate) kbps: u32,
    pub(crate) rate: u32,
    pub(crate) padding: bool,
    pub(crate) mono: bool,
}

impl Mpeg {
    pub(crate) fn parse(b: &[u8]) -> Option<Mpeg> {
        let h = u32::from_be_bytes(b.get(0..4)?.try_into().ok()?);
        if h >> 21 != 0x7FF {
            return None;
        }
        let version = match (h >> 19) & 3 {
            0 => 25,
            2 => 2,
            3 => 1,
            _ => return None,
        };
        let layer = match (h >> 17) & 3 {
            1 => 3,
            2 => 2,
            3 => 1,
            _ => return None,
        };
        let bi = ((h >> 12) & 0xF) as usize;
        let si = ((h >> 10) & 3) as usize;
        // A free bitrate (0) gives no frame length to check a second frame
        // by; 15 is forbidden; sample rate 3 is reserved.
        if bi == 0 || bi == 15 || si == 3 {
            return None;
        }
        const V1: [[u32; 15]; 3] = [
            [
                0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
            ],
            [
                0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
            ],
            [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ],
        ];
        const V2: [[u32; 15]; 2] = [
            [
                0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
            ],
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        ];
        let kbps = if version == 1 {
            V1[usize::from(layer - 1)][bi]
        } else {
            V2[usize::from(layer != 1)][bi]
        };
        let rate = [44_100, 48_000, 32_000][si]
            / match version {
                1 => 1,
                2 => 2,
                _ => 4,
            };
        Some(Mpeg {
            version,
            layer,
            kbps,
            rate,
            padding: (h >> 9) & 1 == 1,
            mono: (h >> 6) & 3 == 3,
        })
    }

    pub(crate) fn len(&self) -> usize {
        let (br, sr, pad) = (
            self.kbps as usize * 1000,
            self.rate as usize,
            usize::from(self.padding),
        );
        match self.layer {
            1 => (12 * br / sr + pad) * 4,
            3 if self.version != 1 => 72 * br / sr + pad,
            _ => 144 * br / sr + pad,
        }
    }

    pub(crate) fn samples(&self) -> u64 {
        match self.layer {
            1 => 384,
            3 if self.version != 1 => 576,
            _ => 1152,
        }
    }

    pub(crate) fn same_stream(&self, o: &Mpeg) -> bool {
        (self.version, self.layer, self.rate) == (o.version, o.layer, o.rate)
    }

    fn codec(&self) -> &'static str {
        match self.layer {
            3 => "MP3",
            2 => "MP2",
            _ => "MP1",
        }
    }
}

/// One ADTS frame header: its length and what it holds.
pub(crate) struct Adts {
    pub(crate) len: usize,
    pub(crate) rate: u32,
    /// Raw data blocks, each of 1024 samples.
    pub(crate) blocks: u64,
}

impl Adts {
    pub(crate) fn parse(b: &[u8]) -> Option<Adts> {
        let h = b.get(0..7)?;
        if h[0] != 0xFF || h[1] & 0xF6 != 0xF0 {
            return None;
        }
        const RATES: [u32; 13] = [
            96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025,
            8_000, 7_350,
        ];
        let rate = *RATES.get(usize::from((h[2] >> 2) & 0xF))?;
        let len = (usize::from(h[3] & 3) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5);
        let header = if h[1] & 1 == 0 { 9 } else { 7 };
        (len >= header).then_some(Adts {
            len,
            rate,
            blocks: u64::from(h[6] & 3) + 1,
        })
    }
}

/// Whether the frame at `at` of `len` bytes is followed by another the
/// `same` test accepts.
fn confirmed(data: &[u8], at: usize, len: usize, same: impl Fn(&[u8]) -> bool) -> bool {
    data.get(at.saturating_add(len)..).is_some_and(&same)
}

/// The container frames at `at` are: MPEG audio, ADTS, or (past a tag) FLAC.
/// `tagged`: an ID3 tag came first, which vouches for one frame alone.
fn frames_at(data: &[u8], at: usize, tagged: bool) -> Option<Container> {
    let b = data.get(at..)?;
    if b.starts_with(b"fLaC") && tagged {
        return Some(Container::Flac);
    }
    if let Some(f) = Mpeg::parse(b) {
        let ok = tagged
            || confirmed(data, at, f.len(), |n| {
                Mpeg::parse(n).is_some_and(|g| f.same_stream(&g))
            });
        return ok.then_some(Container::MpegAudio);
    }
    if let Some(f) = Adts::parse(b) {
        let ok = tagged
            || confirmed(data, at, f.len, |n| {
                Adts::parse(n).is_some_and(|g| g.rate == f.rate)
            });
        return ok.then_some(Container::Adts);
    }
    None
}

pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    match id3_len(data) {
        // A tag over frames none of these: tagged MPEG audio said so, and
        // its reading says what is wrong.
        Some(tag) => frames_at(data, after_tag(data, tag), true).or(Some(Container::MpegAudio)),
        None => frames_at(data, 0, false),
    }
}

/// Where the frames start: past an ID3 tag, if there is one.
pub(crate) fn start(data: &[u8]) -> usize {
    id3_len(data).map_or(0, |tag| after_tag(data, tag))
}

/// The most frames walked to time a stream: past it the walk stops and
/// the duration is that of the frames walked. Twenty million ADTS frames
/// are some 120 hours of audio.
const MAX_FRAMES: u64 = 20_000_000;

pub(super) fn mpeg(data: &[u8]) -> Result<Probe, Unreadable> {
    let at = start(data);
    let first = data
        .get(at..)
        .and_then(Mpeg::parse)
        .ok_or_else(|| Unreadable::new("no MPEG audio frame where its frames should start"))?;
    // A VBR file's first frame usually carries a Xing (or Info) or VBRI
    // header with the count of its frames. A file without one may be of
    // either kind, which its first frame does not say: it is timed by
    // walking its frames.
    let side = match (first.version == 1, first.mono) {
        (true, true) => 17,
        (true, false) => 32,
        (false, true) => 9,
        (false, false) => 17,
    };
    let frame = &data[at..];
    let xing = frame
        .get(4 + side..4 + side + 12)
        .filter(|x| &x[0..4] == b"Xing" || &x[0..4] == b"Info")
        .filter(|x| x[7] & 1 == 1)
        .map(|x| u32::from_be_bytes([x[8], x[9], x[10], x[11]]));
    let vbri = frame
        .get(36..36 + 18)
        .filter(|v| &v[0..4] == b"VBRI")
        .map(|v| u32::from_be_bytes([v[14], v[15], v[16], v[17]]));
    let duration_ms = match xing.or(vbri).filter(|&n| n > 0) {
        Some(frames) => ms(u64::from(frames) * first.samples(), u64::from(first.rate)),
        None => {
            let end = if data.len() >= 128 && &data[data.len() - 128..data.len() - 125] == b"TAG" {
                data.len() - 128
            } else {
                data.len()
            };
            walked(data, at, end, &first)
        }
    };
    Ok(Probe {
        container: Container::MpegAudio,
        tracks: vec![Track::new(TrackKind::Audio, first.codec().into())],
        duration_ms,
        bytes: data.len() as u64,
    })
}

/// How long the frames from `at` to `end` play, as each frame's header says
/// its length: a few bytes read for each, no payload. What no frame of the
/// stream follows (bytes lost or added in the middle, or past
/// [`MAX_FRAMES`]) is counted at the rate of the frames before it, so that
/// speech after it is not taken for speech past the end.
fn walked(data: &[u8], start: usize, end: usize, first: &Mpeg) -> Option<u64> {
    let (mut at, mut frames) = (start, 0u64);
    while frames < MAX_FRAMES && at < end {
        let Some(f) = data.get(at..end).and_then(Mpeg::parse) else {
            break;
        };
        if !first.same_stream(&f) {
            break;
        }
        frames += 1;
        at += f.len().max(1);
    }
    let played = ms(frames * first.samples(), u64::from(first.rate))?;
    let (read, left) = ((at - start) as u64, end.saturating_sub(at) as u64);
    // In 128 bits: a file's length times its duration.
    let rest = u128::from(left) * u128::from(played) / u128::from(read.max(1));
    Some(played.saturating_add(u64::try_from(rest).ok()?))
}

pub(super) fn adts(data: &[u8]) -> Result<Probe, Unreadable> {
    let mut at = start(data);
    let first = data
        .get(at..)
        .and_then(Adts::parse)
        .ok_or_else(|| Unreadable::new("no ADTS frame where its frames should start"))?;
    // Each frame says its length, so the stream is timed by walking them:
    // a header a few bytes long each, no payload read.
    let (mut blocks, mut frames) = (0u64, 0u64);
    while frames < MAX_FRAMES {
        let Some(f) = data.get(at..).and_then(Adts::parse) else {
            break;
        };
        if f.rate != first.rate {
            break;
        }
        blocks += f.blocks;
        frames += 1;
        at += f.len;
    }
    Ok(Probe {
        container: Container::Adts,
        tracks: vec![Track::new(TrackKind::Audio, "AAC".into())],
        duration_ms: ms(blocks * 1024, u64::from(first.rate)),
        bytes: data.len() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MPEG-1 Layer III frame at 128 kbps, 44.1 kHz, stereo: 417 bytes.
    fn mp3_frame() -> Vec<u8> {
        let mut f = vec![0xFF, 0xFB, 0x90, 0x00];
        f.resize(417, 0);
        f
    }

    fn adts_frame(len: usize) -> Vec<u8> {
        // 44.1 kHz (index 4), one block, no CRC.
        let mut f = vec![0xFF, 0xF1, 0x50, 0x80, 0, 0, 0xFC];
        f[3] |= ((len >> 11) & 3) as u8;
        f[4] = ((len >> 3) & 0xFF) as u8;
        f[5] = (((len & 7) << 5) as u8) | 0x1F;
        f.resize(len, 0);
        f
    }

    #[test]
    fn two_frames_in_a_row_are_mpeg_audio_and_one_sync_word_is_not() {
        let two = [mp3_frame(), mp3_frame()].concat();
        assert_eq!(sniff(&two), Some(Container::MpegAudio));
        let p = mpeg(&two).unwrap();
        assert_eq!(p.tracks[0].codec, "MP3");
        // 834 bytes at 128 kbps.
        assert_eq!(p.duration_ms, Some(834 * 8 / 128));
        // What follows the frames is counted at their rate.
        let mut more = two.repeat(10);
        more.extend([0; 4170]);
        assert_eq!(
            mpeg(&more).unwrap().duration_ms,
            ms(20 * 1152, 44_100).map(|t| t + t / 2)
        );
        // A sync word followed by anything but another frame is no MP3.
        let mut lone = mp3_frame();
        lone.extend(b"and then some text that is not a frame");
        assert_eq!(sniff(&lone), None);
    }

    #[test]
    fn an_mp3_of_a_varying_rate_that_does_not_say_so_is_timed_by_its_frames() {
        // The first frame at 320 kbps, the others at 64: by its size at the
        // first one's rate, a fifth of its length.
        let frame = |index: u8, len: usize| {
            let mut f = vec![0xFF, 0xFB, index << 4, 0x00];
            f.resize(len, 0);
            f
        };
        let mut f = frame(14, 1044);
        for _ in 0..999 {
            f.extend(frame(5, 208));
        }
        assert_eq!(
            mpeg(&f).unwrap().duration_ms,
            ms(1000 * 1152, 44_100),
            "26 seconds"
        );
    }

    #[test]
    fn a_tag_vouches_for_the_frames_after_it() {
        let mut f = b"ID3\x04\0\0\0\0\0\x0a".to_vec();
        f.extend([0; 10]);
        f.extend(mp3_frame());
        f.extend(b"junk");
        assert_eq!(sniff(&f), Some(Container::MpegAudio));
        assert!(mpeg(&f).is_ok());
        // A tag over nothing is still tagged audio, unreadable.
        let bare = b"ID3\x04\0\0\0\0\0\0garbage".to_vec();
        assert_eq!(sniff(&bare), Some(Container::MpegAudio));
        assert!(mpeg(&bare).is_err());
    }

    #[test]
    fn adts_frames_are_walked_and_timed() {
        let f = [adts_frame(100), adts_frame(120), adts_frame(90)].concat();
        assert_eq!(sniff(&f), Some(Container::Adts));
        let p = adts(&f).unwrap();
        assert_eq!(p.duration_ms, ms(3 * 1024, 44_100));
    }

    #[test]
    fn a_utf16_text_as_long_as_the_frame_its_mark_reads_as_is_no_audio() {
        // `FF FE`, then `T`: an MPEG-1 Layer I header at 160 kbps, 48 kHz,
        // announcing a frame of 160 bytes, which the text is.
        let mut text = vec![0xFF, 0xFE];
        for c in "To whom it may concern, ".encode_utf16().cycle().take(79) {
            text.extend(c.to_le_bytes());
        }
        assert_eq!(text.len(), 160);
        assert!(Mpeg::parse(&text).is_some_and(|f| f.len() == 160));
        assert_eq!(sniff(&text), None);
        // One frame alone, untagged, is not taken either.
        assert_eq!(sniff(&mp3_frame()), None);
        assert_eq!(sniff(&adts_frame(100)), None);
    }

    #[test]
    fn a_jpeg_opening_is_no_frame() {
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10]), None);
    }
}
