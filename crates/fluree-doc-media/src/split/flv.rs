//! The packets of a Flash Video file: tags one after the other, each an
//! audio or video packet timed in milliseconds. AAC's configuration comes
//! in a tag of its own before its frames, as does H.264's (`avcC`); a
//! video tag flags a keyframe in its first byte.

use super::demux::{Codec, Demuxed, NotDemuxed, Stream, MAX_CONFIG};
use crate::bytes::Cursor;
use crate::probe::{TrackKind, MAX_STEPS};

pub(crate) fn demux(data: &[u8]) -> Result<Demuxed, NotDemuxed> {
    let header = Cursor::at(data, 5).u32_be().unwrap_or(9) as usize;
    let mut at = header.saturating_add(4);
    let mut out = Demuxed::default();
    let mut steps = 0usize;
    while at + 11 <= data.len() && steps < MAX_STEPS {
        steps += 1;
        let t = &data[at..at + 11];
        let kind = t[0] & 0x1F;
        let size = (usize::from(t[1]) << 16) | (usize::from(t[2]) << 8) | usize::from(t[3]);
        let ms = (u64::from(t[7]) << 24)
            | (u64::from(t[4]) << 16)
            | (u64::from(t[5]) << 8)
            | u64::from(t[6]);
        let body = at + 11;
        let end = body.saturating_add(size);
        if end > data.len() {
            for s in [&mut out.audio, &mut out.video].into_iter().flatten() {
                s.truncated = true;
            }
            break;
        }
        let b = &data[body..end];
        let time_us = ms.saturating_mul(1000);
        match kind {
            8 if !b.is_empty() => {
                let format = b[0] >> 4;
                let s = out.audio.get_or_insert_with(|| {
                    let (codec, name) = match format {
                        10 => (Codec::Aac, "AAC"),
                        2 | 14 => (Codec::MpegAudio, "MP3"),
                        _ => (Codec::Other, audio_name(format)),
                    };
                    let mut s = Stream::new(TrackKind::Audio, codec, name.into());
                    s.rate = [5_512, 11_025, 22_050, 44_100][usize::from((b[0] >> 2) & 3)];
                    s.channels = 1 + u16::from(b[0] & 1);
                    s
                });
                // An AAC tag after its configuration and an MP3 tag past
                // their headers' bytes: the packet.
                let skip = match s.codec {
                    Codec::Aac if b.len() > 2 && b[1] == 0 => {
                        s.config = b[2..].iter().copied().take(MAX_CONFIG).collect();
                        None
                    }
                    Codec::Aac if b.len() > 2 => Some(2),
                    Codec::MpegAudio if b.len() > 1 => Some(1),
                    _ => None,
                };
                if let Some(k) = skip {
                    if !s.push(data.len(), body + k, (size - k) as u64, time_us, true) {
                        break;
                    }
                }
            }
            9 if b.len() > 5 => {
                let key = b[0] >> 4 == 1;
                let codec = b[0] & 0x0F;
                // Enhanced FLV (a codec named by a four-character code) is
                // flagged in the top bit: not read.
                let s = out.video.get_or_insert_with(|| {
                    let (c, name) = if b[0] & 0x80 == 0 && codec == 7 {
                        (Codec::H264, "H.264")
                    } else {
                        (Codec::Other, video_name(codec))
                    };
                    Stream::new(TrackKind::Video, c, name.into())
                });
                if s.codec == Codec::H264 {
                    // The composition time, signed, in milliseconds.
                    let cts = ((i32::from(b[2]) << 24)
                        | (i32::from(b[3]) << 16)
                        | (i32::from(b[4]) << 8))
                        >> 8;
                    if b[1] == 0 {
                        s.config = b[5..].iter().copied().take(MAX_CONFIG).collect();
                    } else if b[1] == 1
                        && !s.push_shown(
                            data.len(),
                            body + 5,
                            (size - 5) as u64,
                            time_us,
                            cts.saturating_mul(1000),
                            key,
                        )
                    {
                        break;
                    }
                }
            }
            _ => {}
        }
        at = end.saturating_add(4);
    }
    if out.audio.is_none() && out.video.is_none() {
        return Err(NotDemuxed("it holds no audio or video tag".into()));
    }
    Ok(out)
}

fn audio_name(format: u8) -> &'static str {
    match format {
        0 | 3 => "PCM",
        1 => "ADPCM",
        4..=6 => "Nellymoser",
        7 => "A-law",
        8 => "µ-law",
        11 => "Speex",
        _ => "unknown",
    }
}

fn video_name(codec: u8) -> &'static str {
    match codec {
        2 => "Sorenson H.263",
        3 => "Screen video",
        4 | 5 => "VP6",
        6 => "Screen video 2",
        12 => "H.265",
        _ => "unknown",
    }
}
