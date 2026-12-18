//! H.264, through the `openh264` crate (Cisco's OpenH264, compiled from
//! source). Behind the `h264` feature, off by default: see the licensing in
//! [`super`]. The decoder is given Annex B: an MP4, Matroska or FLV track
//! holds its NAL units length-prefixed, and its parameter sets in its
//! `avcC` record, which are rewritten with start codes and sent before
//! each keyframe.

use super::{planes, Decoder};
use crate::split::picture::{shrink, Picture};
use openh264::decoder::Decoder as OpenH264;
use openh264::formats::YUVSource;

pub(crate) struct H264 {
    decoder: OpenH264,
    /// The parameter sets, with start codes; empty for an Annex B track.
    params: Vec<u8>,
    /// Bytes of the length before each NAL unit: 1, 2 or 4; 0 for Annex B.
    length_size: usize,
    max_side: u32,
}

/// An `avcC` record's NAL length size and its parameter sets as Annex B.
fn avcc(c: &[u8]) -> Option<(usize, Vec<u8>)> {
    let length_size = usize::from(c.get(4)? & 3) + 1;
    let mut out = Vec::new();
    let mut at = 5;
    for kind in 0..2 {
        let n = if kind == 0 {
            usize::from(c.get(at)? & 0x1F)
        } else {
            usize::from(*c.get(at)?)
        };
        at += 1;
        for _ in 0..n {
            let len = usize::from(u16::from_be_bytes([*c.get(at)?, *c.get(at + 1)?]));
            at += 2;
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(c.get(at..at + len)?);
            at += len;
        }
    }
    Some((length_size, out))
}

impl H264 {
    pub(crate) fn new(config: &[u8], max_side: u32) -> Result<Self, String> {
        let (length_size, params) = if config.first() == Some(&1) {
            avcc(config).ok_or("its H.264 configuration record is cut short")?
        } else {
            (0, Vec::new())
        };
        Ok(H264 {
            decoder: OpenH264::new().map_err(|e| e.to_string())?,
            params,
            length_size,
            max_side,
        })
    }

    /// `packet` as Annex B.
    fn annexb(&self, packet: &[u8], key: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(packet.len() + 64);
        if key {
            out.extend_from_slice(&self.params);
        }
        if self.length_size == 0 {
            out.extend_from_slice(packet);
            return out;
        }
        let mut at = 0;
        while at + self.length_size <= packet.len() {
            let len = packet[at..at + self.length_size]
                .iter()
                .fold(0usize, |n, &b| (n << 8) | usize::from(b));
            at += self.length_size;
            let Some(nal) = packet.get(at..at.saturating_add(len)) else {
                break;
            };
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
            at += len;
        }
        out
    }

    fn picture(yuv: &impl YUVSource, max_side: u32) -> Picture {
        let (w, h) = yuv.dimensions();
        let (ys, us, _) = yuv.strides();
        shrink(
            w as u32,
            h as u32,
            max_side,
            planes(yuv.y(), yuv.u(), yuv.v(), ys, us, (1, 1)),
        )
    }
}

impl Decoder for H264 {
    fn decode(&mut self, packet: &[u8], key: bool) -> Result<Option<Picture>, String> {
        let bytes = self.annexb(packet, key);
        let max_side = self.max_side;
        match self.decoder.decode(&bytes) {
            Ok(Some(yuv)) => Ok(Some(Self::picture(&yuv, max_side))),
            Ok(None) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn flush(&mut self) -> Result<Option<Picture>, String> {
        let max_side = self.max_side;
        let left = self.decoder.flush_remaining().map_err(|e| e.to_string())?;
        Ok(left.last().map(|yuv| Self::picture(yuv, max_side)))
    }

    fn reset(&mut self) -> Result<(), String> {
        self.decoder = OpenH264::new().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn inter(&self) -> bool {
        true
    }
}
