//! A track's sound as a file of its own, its packets copied, not decoded:
//! AAC into ADTS frames, Opus and Vorbis into Ogg, MPEG audio as its
//! frames are, FLAC as a FLAC file, PCM into WAV. The codec is the one
//! the recording carries; only its wrapping changes, so nothing is lost
//! and the file is no larger than the track.
//!
//! Other codecs (AC-3, E-AC-3, DTS, Windows Media Audio, AMR, ALAC) are
//! not separated so: no provider takes them, and turning them into what one
//! takes means decoding them, which ffmpeg does where it is installed
//! ([`super::split_with`]).

use super::demux::{Codec, Pcm, Stream};
use super::ogg;
use crate::probe::Container;

/// When the packets a file was made of are heard: each where its first
/// byte lies in the file, and its time in the recording, in microseconds
/// (below 0 for one only the decoder hears). A file of frames says how long
/// they last, not when they are: a track that starts after its recording,
/// or stops for a while, is joined without a trace of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Heard(pub(crate) Vec<(usize, i64)>);

/// A track's sound as a file: its container and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Extracted {
    pub(crate) container: Container,
    pub(crate) bytes: Vec<u8>,
    /// ffmpeg decoded it: not the packets the recording holds.
    pub(crate) decoded: bool,
    pub(crate) heard: Heard,
}

/// The sound of `s`, a track of `data`, as a file a model takes; or why
/// it is not separated.
pub(crate) fn extract(data: &[u8], s: &Stream) -> Result<Extracted, String> {
    if s.packets.is_empty() {
        return Err(format!(
            "its {} track holds no packet that could be read",
            s.name
        ));
    }
    if s.mixed {
        return Err(format!("its {} sound changes its format", s.name));
    }
    if s.rearranged {
        return Err("its edit list plays its sound out of order".into());
    }
    let mut heard = Heard(Vec::with_capacity(s.packets.len()));
    let h = &mut heard;
    let (container, bytes) = match s.codec {
        Codec::Aac if s.framed => (Container::Adts, joined(data, s, Vec::new(), h)),
        Codec::Aac => (Container::Adts, adts(data, s, h)?),
        Codec::MpegAudio => (Container::MpegAudio, joined(data, s, Vec::new(), h)),
        Codec::Opus => (Container::Ogg, opus(data, s, h)?),
        Codec::Vorbis => (Container::Ogg, vorbis(data, s, h)?),
        Codec::Flac => (Container::Flac, flac(data, s, h)?),
        Codec::Pcm(pcm) => (Container::Wav, wav(data, s, pcm, h)?),
        _ => return Err(not_separated(&s.name)),
    };
    Ok(Extracted {
        container,
        bytes,
        decoded: false,
        heard,
    })
}

/// The packets of `s` one after the other, after `out`.
fn joined(data: &[u8], s: &Stream, mut out: Vec<u8>, heard: &mut Heard) -> Vec<u8> {
    for p in &s.packets {
        heard.0.push((out.len(), s.placed_us(p)));
        out.extend_from_slice(&s.payload(data, p));
    }
    out
}

/// Why a codec's sound is not separated.
pub(crate) fn not_separated(codec: &str) -> String {
    if codec == "encrypted" {
        return "its sound is encrypted".into();
    }
    format!(
        "its {codec} sound is not separated: no provider takes {codec}, and making it a format \
         one takes means decoding it"
    )
}

/// An AudioSpecificConfig's (object type, sampling frequency index,
/// channel configuration) for the AAC core, past an SBR or PS extension's
/// signalling (HE-AAC carried as its core, which a decoder extends as it
/// finds the extension in the frames).
pub(crate) fn asc(config: &[u8]) -> Option<(u8, u8, u8)> {
    struct Bits<'a>(&'a [u8], usize);
    impl Bits<'_> {
        fn take(&mut self, n: usize) -> Option<u32> {
            let mut v = 0u32;
            for _ in 0..n {
                let byte = *self.0.get(self.1 / 8)?;
                v = (v << 1) | u32::from((byte >> (7 - self.1 % 8)) & 1);
                self.1 += 1;
            }
            Some(v)
        }
        fn object(&mut self) -> Option<u8> {
            let t = self.take(5)?;
            Some(if t == 31 {
                32 + self.take(6)? as u8
            } else {
                t as u8
            })
        }
        fn freq(&mut self) -> Option<u8> {
            let f = self.take(4)? as u8;
            if f == 15 {
                // An explicit rate: no ADTS index names it.
                let _ = self.take(24)?;
            }
            Some(f)
        }
    }
    let mut b = Bits(config, 0);
    let mut object = b.object()?;
    let freq = b.freq()?;
    let channels = b.take(4)? as u8;
    if object == 5 || object == 29 {
        let _ext = b.freq()?;
        object = b.object()?;
    }
    Some((object, freq, channels))
}

/// AAC frames in ADTS headers. ADTS names the object types 1 to 4 (Main,
/// LC, SSR, LTP), a rate of its table, and a channel configuration of 1
/// to 7: anything else (a program configuration element, USAC, a low
/// delay object) is refused.
fn adts(data: &[u8], s: &Stream, heard: &mut Heard) -> Result<Vec<u8>, String> {
    let (object, freq, channels) = asc(&s.config).ok_or("its AAC track states no configuration")?;
    if !(1..=4).contains(&object) {
        return Err(format!(
            "its AAC is of object type {object}, which ADTS frames cannot carry"
        ));
    }
    if freq > 12 {
        return Err("its AAC is at a sample rate ADTS frames cannot state".into());
    }
    if channels == 0 || channels > 7 {
        return Err("its AAC lays out its channels in a way ADTS frames cannot state".into());
    }
    let mut out = Vec::with_capacity(s.packets.iter().map(|p| p.len as usize + 7).sum());
    for p in &s.packets {
        let frame = s.payload(data, p);
        let len = frame.len() + 7;
        if len >= 1 << 13 {
            return Err("an AAC frame is longer than an ADTS frame can be".into());
        }
        heard.0.push((out.len(), s.placed_us(p)));
        out.extend_from_slice(&[
            0xFF,
            0xF1,
            ((object - 1) << 6) | (freq << 2) | (channels >> 2),
            ((channels & 3) << 6) | (len >> 11) as u8,
            (len >> 3) as u8,
            ((len as u8 & 7) << 5) | 0x1F,
            0xFC,
        ]);
        out.extend_from_slice(&frame);
    }
    Ok(out)
}

/// Pages a second an Ogg file written here holds about: each page is a
/// place a part may start, so a part's length is bounded to a quarter of
/// a second, for some 30 bytes of page header each.
const PAGES_A_SECOND: u64 = 4;

/// Opus packets in Ogg: the identification header the track holds, a
/// comment header, then the packets, each page's granule the samples (at
/// 48 kHz) played by its end as the packets' tables of contents count them.
fn opus(data: &[u8], s: &Stream, heard: &mut Heard) -> Result<Vec<u8>, String> {
    if !s.config.starts_with(b"OpusHead") || s.config.len() < 19 {
        return Err("its Opus track states no identification header".into());
    }
    let mut w = ogg::Writer::new(0x4F50_5553);
    w.packet(&s.config, 0, true);
    w.packet(&ogg::opus_tags(), 0, true);
    let (mut granule, mut paged) = (0u64, 0u64);
    for p in &s.packets {
        // A page's first packet is the one it is timed by.
        if granule == paged {
            heard.0.push((w.out.len(), s.placed_us(p)));
        }
        let packet = s.payload(data, p);
        granule += ogg::opus_samples(&packet).ok_or("an Opus packet states no duration")?;
        w.packet(&packet, granule, false);
        if granule - paged >= 48_000 / PAGES_A_SECOND {
            w.end_page();
            paged = granule;
        }
    }
    Ok(w.finish())
}

/// Vorbis packets in Ogg: the three headers the track holds, then the
/// packets, each granule the samples played by its end, from the packets'
/// times (Vorbis' own block sizes would need its setup header decoded).
fn vorbis(data: &[u8], s: &Stream, heard: &mut Heard) -> Result<Vec<u8>, String> {
    if s.headers.len() != 3 || !s.headers[0].starts_with(b"\x01vorbis") {
        return Err("its Vorbis track states no headers".into());
    }
    let rate = u64::from(u32::from_le_bytes(
        s.headers[0]
            .get(12..16)
            .and_then(|b| b.try_into().ok())
            .ok_or("its Vorbis header is cut short")?,
    ));
    let mut w = ogg::Writer::new(0x564F_5242);
    w.packet(&s.headers[0], 0, true);
    w.packet(&s.headers[1], 0, false);
    w.packet(&s.headers[2], 0, true);
    let start = s.packets[0].time_us;
    let end = s.end_us();
    // Its pages are timed by the packets' times already: where it starts
    // is all they do not say.
    heard.0.push((w.out.len(), s.placed_us(&s.packets[0])));
    let mut paged = 0u64;
    for (i, p) in s.packets.iter().enumerate() {
        let next = s
            .packets
            .get(i + 1)
            .map_or(end, |n| n.time_us)
            .max(p.time_us);
        let granule =
            u64::try_from(u128::from(next.saturating_sub(start)) * u128::from(rate) / 1_000_000)
                .unwrap_or(u64::MAX);
        w.packet(&s.payload(data, p), granule, false);
        if granule.saturating_sub(paged) >= rate / PAGES_A_SECOND {
            w.end_page();
            paged = granule;
        }
    }
    Ok(w.finish())
}

/// FLAC frames after `fLaC` and the track's metadata blocks, the last of
/// them flagged so.
fn flac(data: &[u8], s: &Stream, heard: &mut Heard) -> Result<Vec<u8>, String> {
    let blocks = &s.config;
    // STREAMINFO first.
    if blocks.first().map(|b| b & 0x7F) != Some(0) || blocks.len() < 4 + 34 {
        return Err("its FLAC track states no stream information".into());
    }
    let mut out = b"fLaC".to_vec();
    let mut at = 0usize;
    let mut kept: Vec<(usize, usize)> = Vec::new();
    while at + 4 <= blocks.len() && kept.len() < 128 {
        let len = (usize::from(blocks[at + 1]) << 16)
            | (usize::from(blocks[at + 2]) << 8)
            | usize::from(blocks[at + 3]);
        let end = at + 4 + len;
        if end > blocks.len() {
            break;
        }
        kept.push((at, end));
        let last = blocks[at] & 0x80 != 0;
        at = end;
        if last {
            break;
        }
    }
    for (i, &(a, b)) in kept.iter().enumerate() {
        let mut block = blocks[a..b].to_vec();
        block[0] = (block[0] & 0x7F) | if i + 1 == kept.len() { 0x80 } else { 0 };
        out.extend(block);
    }
    Ok(joined(data, s, out, heard))
}

/// PCM in a WAV file: little-endian, an 8-bit sample unsigned, as WAV lays
/// them out; the samples otherwise as they are.
fn wav(data: &[u8], s: &Stream, pcm: Pcm, heard: &mut Heard) -> Result<Vec<u8>, String> {
    let bytes_per = usize::from(pcm.bits / 8);
    let valid = if pcm.float {
        matches!(pcm.bits, 32 | 64)
    } else {
        matches!(pcm.bits, 8 | 16 | 24 | 32)
    };
    if !valid || s.channels == 0 || s.rate == 0 {
        return Err(format!(
            "its PCM ({} bits, {} channels, {} Hz) is not laid out as WAV can say",
            pcm.bits, s.channels, s.rate
        ));
    }
    let size: usize = s.packets.iter().map(|p| p.len as usize).sum();
    let size32 = u32::try_from(size).map_err(|_| "its PCM is past the 4 GB a WAV file holds")?;
    let block = u32::from(s.channels) * u32::from(pcm.bits / 8);
    let mut out = Vec::with_capacity(44 + size);
    out.extend_from_slice(b"RIFF");
    out.extend(size32.saturating_add(36).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend((if pcm.float { 3u16 } else { 1u16 }).to_le_bytes());
    out.extend(s.channels.to_le_bytes());
    out.extend(s.rate.to_le_bytes());
    out.extend((s.rate.saturating_mul(block)).to_le_bytes());
    out.extend((block as u16).to_le_bytes());
    out.extend(pcm.bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend(size32.to_le_bytes());
    let start = out.len();
    let mut out = joined(data, s, out, heard);
    let samples = &mut out[start..];
    if pcm.big_endian && bytes_per > 1 {
        for chunk in samples.chunks_exact_mut(bytes_per) {
            chunk.reverse();
        }
    }
    if bytes_per == 1 && pcm.signed_8 {
        samples.iter_mut().for_each(|b| *b ^= 0x80);
    }
    if size % 2 == 1 {
        out.push(0);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_audio_specific_config_names_its_core_past_an_sbr_extension() {
        // AAC LC, 44.1 kHz, stereo.
        assert_eq!(asc(&[0x12, 0x10]), Some((2, 4, 2)));
        // HE-AAC explicitly signalled: SBR (5), 24 kHz core, stereo, 48 kHz
        // extension, then LC.
        assert_eq!(asc(&[0x2B, 0x11, 0x88, 0x00]), Some((2, 6, 2)));
        assert_eq!(asc(&[]), None);
    }
}
