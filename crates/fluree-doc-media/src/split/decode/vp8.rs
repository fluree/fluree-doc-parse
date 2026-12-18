//! VP8 keyframes, through `image-webp`'s decoder: a lossy WebP image is a
//! single VP8 keyframe, and a VP8 keyframe in a WebM, Matroska, AVI or MP4
//! file is the same bytes (RFC 6386: a frame tag, the start code
//! `9d 01 2a`, the size, then the frame). The decoder reads keyframes only,
//! so the frames between them are not read.

use super::{planes, Decoder, MAX_PIXELS};
use crate::split::picture::{shrink, Picture};

pub(crate) struct Vp8 {
    max_side: u32,
}

impl Vp8 {
    pub(crate) fn new(max_side: u32) -> Self {
        Vp8 { max_side }
    }
}

/// A VP8 keyframe's size, from its header: `None` for a frame that is no
/// keyframe or whose header is cut short.
pub(crate) fn keyframe_size(frame: &[u8]) -> Option<(u32, u32)> {
    let h = frame.get(0..10)?;
    if h[0] & 1 != 0 || h[3..6] != [0x9D, 0x01, 0x2A] {
        return None;
    }
    let w = u32::from(u16::from_le_bytes([h[6], h[7]]) & 0x3FFF);
    let hh = u32::from(u16::from_le_bytes([h[8], h[9]]) & 0x3FFF);
    Some((w, hh))
}

impl Decoder for Vp8 {
    fn decode(&mut self, packet: &[u8], _key: bool) -> Result<Option<Picture>, String> {
        let (w, h) = keyframe_size(packet).ok_or("a VP8 frame that is no keyframe")?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
            return Err(format!("a VP8 keyframe of {w} × {h} pixels"));
        }
        let f = image_webp::vp8::Vp8Decoder::decode_frame(std::io::Cursor::new(packet))
            .map_err(|e| e.to_string())?;
        let (fw, fh) = (u32::from(f.width), u32::from(f.height));
        // The luma plane is as wide as the frame's macroblocks; the chroma
        // planes half that.
        let stride = (fw as usize).div_ceil(16) * 16;
        let sample = planes(&f.ybuf, &f.ubuf, &f.vbuf, stride, stride / 2, (1, 1));
        Ok(Some(shrink(fw, fh, self.max_side, sample)))
    }

    fn reset(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn inter(&self) -> bool {
        false
    }
}
