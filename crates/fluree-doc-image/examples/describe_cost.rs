//! What an image costs to send to be described, at each cap its long side
//! could be shrunk to: the size sent, its bytes as a JPEG and as a PNG, and
//! the tokens Gemini 2.x bills for it by its documented tiling (258 tokens
//! for an image whose sides both fit in 384 pixels, else 258 per 768 × 768
//! tile). How `describe::MAX_SENT_SIDE` was chosen.
//!
//! ```text
//! cargo run -p fluree-doc-image --example describe_cost -- photo.jpg chart.png
//! cargo run -p fluree-doc-image --example describe_cost -- --generated
//! ```
//!
//! `--generated` measures three images made here: a photograph's noise and
//! gradients, a bar chart of flat colours, a page of text.

use fluree_doc_image::describe::encode_within;
use fluree_doc_vision::{Layout, Pixels};

const CAPS: [u32; 3] = [768, 1024, 1536];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let images: Vec<(String, Pixels)> = if args.iter().any(|a| a == "--generated") {
        generated()
    } else {
        args.iter()
            .map(|path| {
                let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
                let d = fluree_doc_image::decode(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
                (path.clone(), d.pixels)
            })
            .collect()
    };
    println!("| image | size | cap | sent | JPEG bytes | PNG bytes | chosen | Gemini 2.x tokens |");
    println!("|---|---|---|---|---|---|---|---|");
    for (name, pixels) in images {
        // Whether it would be sent at all, by the floor and the pixel probe.
        if let Err(why) = fluree_doc_image::describe::prepare(pixels.clone()) {
            println!("| {name} | not sent: {why} | | | | | | |");
        }
        for cap in CAPS {
            let jpeg = sized(&pixels, cap, image::ImageFormat::Jpeg);
            let png = sized(&pixels, cap, image::ImageFormat::Png);
            let chosen = encode_within(pixels.clone(), cap).expect("encodes");
            println!(
                "| {name} | {}×{} | {cap} | {}×{} | {} | {} | {} | {} |",
                pixels.width,
                pixels.height,
                chosen.width,
                chosen.height,
                jpeg,
                png,
                chosen.mime,
                tokens(chosen.width, chosen.height)
            );
        }
    }
}

/// Gemini 2.x's documented count: 258 tokens for an image whose sides both
/// fit in 384 pixels, else 258 for each 768 × 768 tile it is cut into.
fn tokens(w: u32, h: u32) -> u32 {
    if w <= 384 && h <= 384 {
        return 258;
    }
    258 * w.div_ceil(768) * h.div_ceil(768)
}

/// The bytes of `pixels` shrunk to `cap` and encoded as `format` alone.
fn sized(pixels: &Pixels, cap: u32, format: image::ImageFormat) -> usize {
    let img = match pixels.layout {
        Layout::Luma8 => image::DynamicImage::ImageLuma8(
            image::ImageBuffer::from_raw(pixels.width, pixels.height, pixels.data.clone()).unwrap(),
        ),
        Layout::Rgb8 => image::DynamicImage::ImageRgb8(
            image::ImageBuffer::from_raw(pixels.width, pixels.height, pixels.data.clone()).unwrap(),
        ),
        Layout::Rgba8 => image::DynamicImage::ImageRgba8(
            image::ImageBuffer::from_raw(pixels.width, pixels.height, pixels.data.clone()).unwrap(),
        ),
    };
    let long = pixels.width.max(pixels.height);
    let img = if long > cap {
        let s = f64::from(cap) / f64::from(long);
        let side = |v: u32| ((f64::from(v) * s).round() as u32).max(1);
        img.thumbnail_exact(side(pixels.width), side(pixels.height))
    } else {
        img
    };
    let mut out = Vec::new();
    match format {
        image::ImageFormat::Jpeg => img
            .to_rgb8()
            .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut out,
                fluree_doc_image::describe::JPEG_QUALITY,
            ))
            .unwrap(),
        _ => img
            .write_to(&mut std::io::Cursor::new(&mut out), format)
            .unwrap(),
    }
    out.len()
}

fn generated() -> Vec<(String, Pixels)> {
    let (w, h) = (2400u32, 1600u32);
    let mut seed = 0x2545_f491_u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed % 48) as u8
    };
    let photo: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            [
                (x * 200 / w) as u8,
                (y * 200 / h) as u8,
                ((x + y) * 200 / (w + h)) as u8,
            ]
        })
        .map(|c| c.saturating_add(noise()))
        .collect();
    // Six bars on a white ground over a grey axis.
    let chart: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let bar = (x.saturating_sub(200)) / 350;
            let top = h - 200 - (bar + 1) * 180;
            let in_bar = x >= 200 && x % 350 < 250 && bar < 6 && y > top && y < h - 200;
            if y == h - 200 || x == 200 {
                [90, 90, 90]
            } else if in_bar {
                [40, 90 + bar as u8 * 20, 200]
            } else {
                [255, 255, 255]
            }
        })
        .collect();
    let text: Vec<u8> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            if (12..24).contains(&(y % 40)) && x % 10 < 6 && x < w * 3 / 4 {
                40
            } else {
                235
            }
        })
        .collect();
    vec![
        (
            "generated photograph".into(),
            Pixels::new(w, h, Layout::Rgb8, photo).unwrap(),
        ),
        (
            "generated bar chart".into(),
            Pixels::new(w, h, Layout::Rgb8, chart).unwrap(),
        ),
        (
            "generated page of text".into(),
            Pixels::new(w, h, Layout::Luma8, text).unwrap(),
        ),
    ]
}
