//! The video decoders, each behind a Cargo feature, and what a frame is
//! decoded through.
//!
//! | Feature | Codec | Decoder | Licence | Frames between keyframes |
//! |---|---|---|---|---|
//! | `vp8` (default) | VP8 | `image-webp`'s, pure Rust | MIT or Apache-2.0 | no: keyframes only |
//! | `av1` | AV1 | `rav1d`, pure Rust (no assembly built) | BSD-2-Clause | yes |
//! | `h264` | H.264 | `openh264`, Cisco's C++ compiled from source | BSD-2-Clause (code); patents: see below | yes |
//!
//! **H.264 is off by default, and a product that turns it on takes on
//! H.264's patent licensing itself.** H.264 is covered by patents pooled
//! by Via LA, with royalties past 100,000 units a year. Cisco pays those
//! royalties for its own OpenH264 binary, and only for that binary
//! downloaded from Cisco onto an end user's device: not for a build from
//! source, and not for a server. The `openh264` crate compiles OpenH264
//! from source by default, which carries no coverage at all. So this crate
//! ships without H.264 decoding; without it, an H.264 video's sound is
//! still separated (no video decoding is needed for that) and the whole
//! video can still be sent to a model, which decodes it.
//!
//! VP9, HEVC, MPEG-2, MPEG-4 Part 2 and Windows Media video have no
//! decoder here: there is none mature in pure Rust under a permissive
//! licence. Their frames are not read, and the reading says why.

use super::demux::{Codec, Stream};
use super::picture::Picture;

#[cfg(feature = "av1")]
mod av1;
#[cfg(feature = "h264")]
mod h264;
#[cfg(feature = "vp8")]
mod vp8;

/// The most pixels a frame decoded may have: 36 million, past an 8K frame
/// (33 million). A frame header stating more is not decoded: the decoder
/// would allocate its planes at that size first.
pub(crate) const MAX_PIXELS: u64 = 36_000_000;

/// What decodes a video track's frames, each shrunk as it comes out.
pub(crate) trait Decoder {
    /// Decode `packet` (`key` when it is the keyframe a run starts at): the
    /// picture it completes, if it completes one, shrunk.
    fn decode(&mut self, packet: &[u8], key: bool) -> Result<Option<Picture>, String>;
    /// The picture still held back by the decoder (reordered frames), if any.
    fn flush(&mut self) -> Result<Option<Picture>, String> {
        Ok(None)
    }
    /// Forget the frames decoded so far, before a run from another keyframe.
    fn reset(&mut self) -> Result<(), String>;
    /// Whether frames between keyframes are decoded.
    fn inter(&self) -> bool;
}

/// A decoder for the track `s`, its frames shrunk to `max_side`; or why its
/// frames are not read.
pub(crate) fn for_stream(s: &Stream, max_side: u32) -> Result<Box<dyn Decoder>, String> {
    if u64::from(s.width) * u64::from(s.height) > MAX_PIXELS {
        return Err(format!(
            "its frames are {} × {} pixels, past what is decoded",
            s.width, s.height
        ));
    }
    let _ = max_side;
    match s.codec {
        #[cfg(feature = "vp8")]
        Codec::Vp8 => Ok(Box::new(vp8::Vp8::new(max_side))),
        #[cfg(feature = "av1")]
        Codec::Av1 => Ok(Box::new(av1::Av1::new(&s.config, max_side)?)),
        #[cfg(feature = "h264")]
        Codec::H264 => Ok(Box::new(h264::H264::new(&s.config, max_side)?)),
        _ => Err(no_decoder(s.codec, &s.name)),
    }
}

/// Why a codec's frames are not read in this build.
fn no_decoder(codec: Codec, name: &str) -> String {
    match codec {
        Codec::H264 => {
            "its H.264 frames are not decoded: this build has no H.264 decoder (the `h264` \
                        feature, off by default for H.264's patent licensing; see the crate's \
                        documentation)"
                .into()
        }
        Codec::Av1 => {
            "its AV1 frames are not decoded: this build has no AV1 decoder (the `av1` feature)"
                .into()
        }
        Codec::Vp8 => {
            "its VP8 frames are not decoded: this build has no VP8 decoder (the `vp8` feature)"
                .into()
        }
        _ if name == "encrypted" => "its pictures are encrypted".into(),
        _ => format!(
            "its {name} frames are not decoded: no decoder of {name} under a permissive licence is \
             written in pure Rust"
        ),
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

/// Read the planes of a YUV frame through one function: the (Y, U, V) of
/// pixel (x, y), with chroma subsampled by `1 << sx` and `1 << sy`. Every
/// read is checked: a plane shorter than its stride says reads as grey.
pub(crate) fn planes<'a>(
    y: &'a [u8],
    u: &'a [u8],
    v: &'a [u8],
    y_stride: usize,
    uv_stride: usize,
    (sx, sy): (u32, u32),
) -> impl Fn(u32, u32) -> (u8, u8, u8) + 'a {
    move |x, yy| {
        let l = y
            .get(yy as usize * y_stride + x as usize)
            .copied()
            .unwrap_or(128);
        let ci = (yy >> sy) as usize * uv_stride + (x >> sx) as usize;
        (
            l,
            u.get(ci).copied().unwrap_or(128),
            v.get(ci).copied().unwrap_or(128),
        )
    }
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
}
