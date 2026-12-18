//! A decoded frame, shrunk as it is read out of the decoder, and what it
//! is compared by.
//!
//! A decoder hands its picture as YUV planes; [`shrink`] reads them into an
//! RGB image no larger than [`super::FrameOptions::max_side`] on its long
//! side, its aspect ratio kept, each pixel the mean of the source pixels it
//! covers (sampled on a grid of at most four by four), so a 4K frame is
//! never held as RGB at its own size. [`Signature`] is what two frames are
//! compared by: the mean colour of each cell of a 32 × 18 grid.

/// An RGB image, eight bits a channel.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgb: Vec<u8>,
    /// The pixels of the frame it was shrunk from: what decoding it cost.
    pub(crate) source_pixels: u64,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}×{})", self.width, self.height)
    }
}

/// The YUV planes a decoder hands, read through `sample`, which gives the
/// (Y, U, V) of the pixel at (x, y) of a `width` × `height` frame, eight
/// bits each, video range as decoders give them.
pub(crate) fn shrink(
    width: u32,
    height: u32,
    max_side: u32,
    sample: impl Fn(u32, u32) -> (u8, u8, u8),
) -> Picture {
    let (w, h) = fit(width, height, max_side);
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for oy in 0..h {
        let y0 = u64::from(oy) * u64::from(height) / u64::from(h);
        let y1 = (u64::from(oy + 1) * u64::from(height) / u64::from(h)).max(y0 + 1);
        for ox in 0..w {
            let x0 = u64::from(ox) * u64::from(width) / u64::from(w);
            let x1 = (u64::from(ox + 1) * u64::from(width) / u64::from(w)).max(x0 + 1);
            let (sx, sy) = (((x1 - x0) / 4).max(1), ((y1 - y0) / 4).max(1));
            let (mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32);
            let mut yy = y0;
            while yy < y1 {
                let mut xx = x0;
                while xx < x1 {
                    let (py, pu, pv) = sample(xx as u32, yy as u32);
                    let [pr, pg, pb] = to_rgb(py, pu, pv);
                    r += u32::from(pr);
                    g += u32::from(pg);
                    b += u32::from(pb);
                    n += 1;
                    xx += sx;
                }
                yy += sy;
            }
            let n = n.max(1);
            rgb.extend([(r / n) as u8, (g / n) as u8, (b / n) as u8]);
        }
    }
    Picture {
        width: w,
        height: h,
        rgb,
        source_pixels: u64::from(width) * u64::from(height),
    }
}

/// `width` × `height` shrunk to `cap` on its long side, never enlarged, no
/// side under one pixel.
pub(crate) fn fit(width: u32, height: u32, cap: u32) -> (u32, u32) {
    let (width, height) = (width.max(1), height.max(1));
    let long = width.max(height);
    if long <= cap {
        return (width, height);
    }
    let side = |s: u32| ((u64::from(s) * u64::from(cap) / u64::from(long)) as u32).max(1);
    (side(width), side(height))
}

/// BT.601 video-range YUV to RGB.
fn to_rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let c = (i32::from(y) - 16) * 298;
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    let clamp = |x: i32| ((x + 128) >> 8).clamp(0, 255) as u8;
    [
        clamp(c + 409 * e),
        clamp(c - 100 * d - 208 * e),
        clamp(c + 516 * d),
    ]
}

/// What a frame is compared by: the mean colour of each cell of a 32 × 18
/// grid over it.
///
/// A histogram of colours, the other measure shot detectors use, was tried
/// and dropped: a flat colour lying on one of its bins' edges (colour bars,
/// a slide's ground) moves across the edge with a lossy encoder's noise
/// alone, and two keyframes of one still picture measured 0.35 apart.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Signature {
    /// Red, green and blue of each cell, 0 to 255, row by row.
    grid: Vec<u8>,
}

const GRID_W: u32 = 32;
const GRID_H: u32 = 18;

impl Signature {
    pub(crate) fn of(p: &Picture) -> Signature {
        let mut grid = Vec::with_capacity((GRID_W * GRID_H * 3) as usize);
        let (w, h) = (u64::from(p.width.max(1)), u64::from(p.height.max(1)));
        for gy in 0..u64::from(GRID_H) {
            let y0 = gy * h / u64::from(GRID_H);
            let y1 = ((gy + 1) * h / u64::from(GRID_H)).max(y0 + 1).min(h);
            for gx in 0..u64::from(GRID_W) {
                let x0 = gx * w / u64::from(GRID_W);
                let x1 = ((gx + 1) * w / u64::from(GRID_W)).max(x0 + 1).min(w);
                let mut sum = [0u64; 3];
                let mut n = 0u64;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let i = ((y * w + x) * 3) as usize;
                        if let Some(c) = p.rgb.get(i..i + 3) {
                            sum.iter_mut().zip(c).for_each(|(s, v)| *s += u64::from(*v));
                            n += 1;
                        }
                    }
                }
                grid.extend(sum.map(|s| (s / n.max(1)) as u8));
            }
        }
        Signature { grid }
    }

    /// How far apart two frames are, from 0 (the same) to 1: the mean
    /// difference of their grids' colours, over 255. A frame that moved,
    /// changed its layout or changed its colours moves it alike.
    pub(crate) fn distance(&self, o: &Signature) -> f32 {
        let sum: u32 = self
            .grid
            .iter()
            .zip(&o.grid)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum();
        (sum as f32 / (self.grid.len().max(1) as f32 * 255.0)).clamp(0.0, 1.0)
    }
}

/// `p` encoded as a JPEG of quality `quality`.
pub(crate) fn jpeg(p: &Picture, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode(&p.rgb, p.width, p.height, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(y: u8, u: u8, v: u8) -> Picture {
        shrink(64, 36, 64, |_, _| (y, u, v))
    }

    #[test]
    fn a_frame_is_shrunk_to_the_cap_and_keeps_its_shape() {
        let p = shrink(3840, 2160, 768, |_, _| (128, 128, 128));
        assert_eq!((p.width, p.height), (768, 432));
        assert_eq!(fit(100, 50, 768), (100, 50));
        assert_eq!(fit(10_000, 1, 768), (768, 1));
    }

    #[test]
    fn the_same_frame_is_at_no_distance_and_another_scene_far() {
        let grey = Signature::of(&solid(128, 128, 128));
        assert_eq!(grey.distance(&grey), 0.0);
        let red = Signature::of(&solid(81, 90, 240));
        assert!(
            grey.distance(&red) > crate::split::THRESHOLD,
            "{}",
            grey.distance(&red)
        );
        // A slightly brighter grey: the same scene.
        let lighter = Signature::of(&solid(134, 128, 128));
        assert!(
            grey.distance(&lighter) < 0.05,
            "{}",
            grey.distance(&lighter)
        );
    }

    #[test]
    fn white_and_black_are_converted_as_video_range_says() {
        assert_eq!(to_rgb(235, 128, 128), [255, 255, 255]);
        assert_eq!(to_rgb(16, 128, 128), [0, 0, 0]);
    }
}
