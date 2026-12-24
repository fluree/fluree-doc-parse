//! A bare image as a one-page document, read by an OCR engine.
//!
//! A PNG screenshot, a phone photo of a form, a scanned TIFF: no text layer,
//! only pixels. This crate decodes the image upright (a phone photo's EXIF
//! orientation applied), hands the pixels to an engine, and lays its words on
//! a one-page document as [`fluree_doc_pdf::ocr`] lays them on a scanned PDF
//! page, so the same layout pass gives paragraphs and tables, each word with
//! its box. The page's units are the image's pixels, one to one, as
//! [`fluree_doc_pdf::image`] sets them.
//!
//! [`read`] gives the document with the words on it, for a caller that
//! analyses it itself; [`elements`] does the analysis too. A document's
//! embedded images (a DOCX's media, an e-mail's inline images) go the same
//! way, one image at a time.
//!
//! Only the first page of a multi-page TIFF is read; [`Decoded::more_pages`]
//! says whether there were more, and [`header`] how many. Of an animated
//! GIF, the first frame is read, and [`Decoded::more_pages`] says there were
//! others; they are moments of one picture, not pages, so [`header`] counts
//! one.
//!
//! Some TIFF codings are not read: CCITT Group 3 fax (Group 4 is), YCbCr and
//! CIELab colour. Such a file is refused with the decoder's error. So is an
//! animated WebP ([`is_animated_webp`]).

use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_pdf::image::Format;
use fluree_doc_pdf::ocr::{self, Crop, Injected};
use fluree_doc_pdf::Document;
use fluree_doc_vision::{Layout, OcrEngine, Pixels};
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageFormat, ImageReader};
use std::io::Cursor;

pub mod describe;

/// An image decoded upright.
#[derive(Debug, Clone)]
pub struct Decoded {
    /// In the layout the image holds: grey, RGB, or RGBA only where it has
    /// transparency.
    pub pixels: Pixels,
    /// One bit per pixel as stored (a fax, a bitonal scan).
    pub bitonal: bool,
    /// More than one page or frame was stored (a multi-page TIFF, an
    /// animated GIF): only the first is decoded.
    pub more_pages: bool,
    /// The file ends before its image does (a JPEG cut short): the decoder
    /// filled in what was missing, so part of the page may be blank.
    pub truncated: bool,
}

/// What an image's header says, without decoding its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Its size upright, by its EXIF orientation: the size [`decode`] gives.
    pub width: u32,
    pub height: u32,
    /// One bit per pixel as stored.
    pub bitonal: bool,
    /// Pages stored: more than one only for a multi-page TIFF, whose pages
    /// are counted up to one past the page limit
    /// ([`Limits::pages`](fluree_doc_model::budget::Limits::pages)): more
    /// than it says the file goes on past it.
    pub pages: usize,
}

/// The most pixels an image may hold to be decoded: 128 million. A file's
/// header states its size, and a few kilobytes of PNG can state a size that
/// takes gigabytes to decode; such a file is refused before anything is
/// allocated. A sixteenth built for the fuzz targets, as the budget is
/// ([`fluree_doc_model::budget::scaled`]).
///
/// What [`decode`] holds at once, under this cap and [`MAX_DECODED_BYTES`]:
/// the image as stored (at most 512 MiB), its eight-bit copy where it is
/// stored deeper, and a second copy while a quarter turn by its EXIF
/// orientation is made. An 8-bit RGBA image at the cap turned a quarter
/// takes about 1 GB (985 MiB measured); unturned, or grey, half that or
/// less. The worst case is a GIF at the cap whose frame does not span its
/// screen's width: the frame is read into RGBA of its own beside the
/// screen's, its indices beside both, nine bytes a pixel, about 1.15 GB
/// (9.0 bytes a pixel measured at 64 million). An OCR engine reading it adds an RGB copy (384 MB
/// at the cap) once the turn is done, and its own working memory.
pub const MAX_PIXELS: u64 = fluree_doc_model::budget::scaled(128_000_000);

/// The most bytes the decoder may produce, in the image's own colour type:
/// an 8-bit image keeps all of [`MAX_PIXELS`], one stored wider gets fewer
/// pixels (64 Mi for 16-bit RGBA). A WebP is counted with what its decoder
/// holds beside it ([`held_to_decode`]): 76 million pixels, 67 with
/// transparency. Scaled as it is.
const MAX_DECODED_BYTES: u64 = fluree_doc_model::budget::scaled(512 << 20);

/// The longest side an image may have to be decoded, in pixels: what bounds
/// one row's buffer, so a one-pixel-high image a hundred million wide is
/// refused too.
pub const MAX_SIDE: u32 = 65_535;

/// What a PNG decoder may allocate besides the image: a colour profile or a
/// text chunk, inflated whole as the header is read. A profile runs to
/// kilobytes; a file of a few hundred kilobytes can inflate one to a
/// gigabyte. Past the budget the decoder drops the chunk and reads on. It
/// bounds no pixels ([`decodable`] does), only chunk data and a row.
const PNG_CHUNK_BUDGET: u64 = 16 << 20;

/// The decoder for `bytes` and its format; with `capped`, refused beyond
/// [`MAX_PIXELS`], for a caller about to decode.
fn decoder(bytes: &[u8], capped: bool) -> Result<(impl ImageDecoder + '_, Format), String> {
    // The formats read are those [`Format`] names. The `image` crate a build
    // links may decode more (an OCR engine's dependencies turn on all of
    // them), and each is one more decoder to trust with untrusted bytes.
    let Some(format) = Format::sniff(bytes) else {
        return Err("not a PNG, JPEG, TIFF, GIF, BMP or WebP image".into());
    };
    if is_animated_webp(bytes) {
        return Err("an animated WebP image: only a still one is read".into());
    }
    let mut reader = ImageReader::with_format(
        Cursor::new(bytes),
        match format {
            Format::Png => ImageFormat::Png,
            Format::Jpeg => ImageFormat::Jpeg,
            Format::Tiff => ImageFormat::Tiff,
            Format::Gif => ImageFormat::Gif,
            Format::Bmp => ImageFormat::Bmp,
            Format::WebP => ImageFormat::WebP,
        },
    );
    // One number, two budgets: the TIFF and JPEG decoders bound their
    // buffers by it, while the PNG decoder bounds its chunks by it, inflated
    // as the header is read, before anything here can look at the size.
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(match format {
        Format::Png => PNG_CHUNK_BUDGET,
        _ => MAX_DECODED_BYTES,
    });
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    let held = decoder.total_bytes();
    match format {
        // A frame is decoded apart from the screen it is laid on. One of
        // more pixels than the screen, which is all a caller is told of, is
        // refused.
        Format::Gif => {
            limits.max_alloc = Some(held);
            decoder.set_limits(limits).map_err(|e| e.to_string())?;
        }
        Format::WebP if lossy_webp_size(bytes).is_some_and(|size| size != (w, h)) => {
            return Err("the WebP image is not of the size its header states".into());
        }
        _ => {}
    }
    let held = held_to_decode(format, (w, h), held);
    if capped {
        decodable(w, h, held)?;
    }
    Ok((decoder, format))
}

/// Whether `b` is a GIF holding a second image, its blocks walked by the lengths they
/// state; `false` where the file ends before one.
pub fn is_animated_gif(b: &[u8]) -> bool {
    if !b.starts_with(b"GIF8") {
        return false;
    }
    // A colour table's bytes, as the flags before it state them.
    let table = |flags: u8| match flags & 0x80 {
        0 => 0,
        _ => 3 << ((flags & 7) + 1),
    };
    let walk = || {
        let mut at = 13 + table(*b.get(10)?);
        let mut images = 0;
        loop {
            match b.get(at)? {
                0x21 => at += 2, // an extension: its label, then its data
                0x2C if images == 1 => return Some(true),
                0x2C => {
                    images += 1;
                    at += 11 + table(*b.get(at + 9)?);
                }
                _ => return Some(false),
            }
            while *b.get(at)? != 0 {
                at += 1 + usize::from(b[at]);
            }
            at += 1;
        }
    };
    walk().unwrap_or(false)
}

/// The bytes held at once to decode an image of `w` × `h` pixels in
/// `format`, `output` of them the image decoded. A WebP's decoder works in
/// a buffer of its own beside it, of four bytes a pixel at most: an opaque
/// lossless image is decoded as RGBA and copied out as RGB (seven bytes a
/// pixel held in all), a lossy one's colour planes and its transparency
/// take less. The other decoders write into the image itself.
fn held_to_decode(format: Format, (w, h): (u32, u32), output: u64) -> u64 {
    match format {
        Format::WebP => output.saturating_add(u64::from(w) * u64::from(h) * 4),
        _ => output,
    }
}

/// Whether a WebP says it is animated (the flag of its extended header).
/// None is read: the decoder trusts the size of an animation's frame, and
/// panics on one that lies about it.
fn is_animated_webp(b: &[u8]) -> bool {
    b.get(8..16) == Some(b"WEBPVP8X") && b.get(20).is_some_and(|flags| flags & 2 != 0)
}

/// The size a lossy WebP's own frame states, which the decoder compares to
/// the file's only once it has decoded it: a few hundred bytes can state
/// one pixel for a frame of 268 million.
fn lossy_webp_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut at = 12usize;
    loop {
        let body = at.checked_add(8)?;
        let head = b.get(at..body)?;
        if head.starts_with(b"VP8 ") {
            let side = |at| {
                Some(u32::from(u16::from_le_bytes(
                    b.get(at..at + 2)?.try_into().ok()?,
                )))
            };
            return Some((side(body + 6)? & 0x3FFF, side(body + 8)? & 0x3FFF));
        }
        let size = u32::from_le_bytes(head[4..].try_into().ok()?) as usize;
        at = body.checked_add(size)?.checked_add(size & 1)?;
    }
}

/// Whether an image of `w` × `h` pixels, `bytes` held to decode it in its
/// own colour type, may be decoded: within [`MAX_PIXELS`], [`MAX_SIDE`] and
/// [`MAX_DECODED_BYTES`].
fn decodable(w: u32, h: u32, bytes: u64) -> Result<(), String> {
    if w.max(h) > MAX_SIDE {
        return Err(format!(
            "the image is {w} × {h} pixels, longer than the {MAX_SIDE} a side that may be decoded"
        ));
    }
    let pixels = u64::from(w) * u64::from(h);
    if pixels > MAX_PIXELS {
        return Err(format!(
            "the image is {w} × {h} pixels, more than the {MAX_PIXELS} that may be decoded"
        ));
    }
    if bytes > MAX_DECODED_BYTES {
        return Err(format!(
            "the image is {w} × {h} pixels of {} bytes each, too large to decode",
            bytes / pixels.max(1)
        ));
    }
    Ok(())
}

/// Decode an image of a format [`Format`] names, turned upright by its EXIF
/// orientation.
/// Refused, before anything is allocated, beyond [`MAX_PIXELS`].
pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let (decoder, format) = decoder(bytes, true)?;
    // A PNG decoder states a one-bit image's colour as the eight bits it
    // expands it to; its header says what is stored.
    let bitonal = is_bitonal(&decoder, bytes);
    // A missing or unreadable orientation tag leaves the image as stored.
    let mut decoder = decoder;
    let orientation = decoder.orientation().ok();
    // Eight bits a channel before it is turned, so a quarter turn copies the
    // smaller image.
    let mut img = eight_bit(DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?);
    if format == Format::Bmp {
        img = opaque_if_unset(img);
    }
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let (w, h) = (img.width(), img.height());
    let (layout, data) = match img {
        DynamicImage::ImageLuma8(b) => (Layout::Luma8, b.into_raw()),
        DynamicImage::ImageRgb8(b) => (Layout::Rgb8, b.into_raw()),
        // Not reached: `eight_bit` gives one of the three.
        other => (Layout::Rgba8, other.into_rgba8().into_raw()),
    };
    let pixels = Pixels::new(w, h, layout, data).ok_or("the image is empty")?;
    let more_pages = match format {
        Format::Tiff => tiff_pages(bytes) > 1,
        Format::Gif => is_animated_gif(bytes),
        _ => false,
    };
    let truncated = format == Format::Jpeg && !jpeg_is_whole(bytes);
    Ok(Decoded {
        pixels,
        bitonal,
        more_pages,
        truncated,
    })
}

/// A bitmap whose alpha is zero throughout as the opaque picture it is: many
/// writers fill a 32-bit bitmap's fourth byte with nothing, and a header
/// that names an alpha mask over it would have the picture all transparent,
/// a blank page. Browsers show it opaque.
fn opaque_if_unset(img: DynamicImage) -> DynamicImage {
    match img {
        DynamicImage::ImageRgba8(rgba) if rgba.pixels().all(|p| p.0[3] == 0) => {
            DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba).into_rgb8())
        }
        other => other,
    }
}

/// `img` in the layout it holds, eight bits a channel: grey stays one byte a
/// pixel (a one-bit fax too), colour three, and only an image with
/// transparency takes four. Kept as it is when it already is one of those.
fn eight_bit(img: DynamicImage) -> DynamicImage {
    use DynamicImage::{ImageLuma8, ImageRgb8, ImageRgba8};
    let color = img.color();
    match img {
        ImageLuma8(_) | ImageRgb8(_) | ImageRgba8(_) => img,
        other if color.has_alpha() => ImageRgba8(other.into_rgba8()),
        other if color.has_color() => ImageRgb8(other.into_rgb8()),
        other => ImageLuma8(other.into_luma8()),
    }
}

/// What the image's header says: its size upright, whether it is one bit
/// deep and how many pages it stores, without decoding its pixels. Not
/// bounded by [`MAX_PIXELS`]: nothing is decoded.
pub fn header(bytes: &[u8]) -> Result<Header, String> {
    use image::metadata::Orientation::*;
    let (mut decoder, format) = decoder(bytes, false)?;
    let (w, h) = decoder.dimensions();
    let bitonal = is_bitonal(&decoder, bytes);
    let (width, height) = match decoder.orientation() {
        Ok(Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH) => (h, w),
        _ => (w, h),
    };
    let pages = if format == Format::Tiff {
        tiff_pages(bytes).max(1)
    } else {
        1
    };
    Ok(Header {
        width,
        height,
        bitonal,
        pages,
    })
}

/// The image's width and height upright: [`header`]'s.
pub fn upright_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    header(bytes).map(|h| (h.width, h.height))
}

/// Whether [`decode`] would take `bytes` on: refused, as it refuses them,
/// beyond [`MAX_PIXELS`], [`MAX_SIDE`] or the bytes a decode may produce,
/// from the header alone. For a caller that charges a decode before it
/// makes it, so an image no decode may hold is refused for what it is, not
/// for the memory charged for it.
pub fn may_decode(bytes: &[u8]) -> Result<(), String> {
    decoder(bytes, true).map(|_| ())
}

/// The most pixels of an image that one pixel of it [`reduced`] may cover.
/// `image`'s box filter sums them in 32 bits, up to 255 each, so past some
/// 16.8 million a sum overflows: a white image reduced to one pixel came
/// out nearly black (in a build with overflow checks, it panics).
const MOST_COVERED: u64 = 16_000_000;

/// The most pixels of `from` (one side of an image) that one of the `to`
/// it is reduced to covers, as [`reduced`] reduces it: the box's side
/// rounded up, and one more for the rounding of its edges in floats.
fn covered(from: u32, to: u32) -> u64 {
    u64::from(from.div_ceil(to.max(1))) + 1
}

/// The size an image of `w` × `h` pixels is reduced to so it holds no
/// more than `most` pixels, its sides in the same ratio, rounded down, a
/// pixel at least each: `(w, h)` where it already does. A side that would
/// come to less than a pixel is one, and the other takes what `most` leaves
/// it. However few `most` is, no pixel of the size given covers more than
/// [`reduced`] can average (some 16 million of the image): past that, it
/// is given more pixels than `most`.
pub fn fitted_size(w: u32, h: u32, most: u64) -> (u32, u32) {
    let pixels = u64::from(w) * u64::from(h);
    let mut most = most.max(1);
    loop {
        if pixels <= most {
            return (w, h);
        }
        let (fw, fh) = fitted_within(w, h, most);
        if covered(w, fw) * covered(h, fh) <= MOST_COVERED {
            return (fw, fh);
        }
        most = most.saturating_mul(2);
    }
}

/// [`fitted_size`] for `w` × `h` pixels, more than `most`, `most` one at
/// least, whatever each pixel covers.
fn fitted_within(w: u32, h: u32, most: u64) -> (u32, u32) {
    let pixels = u64::from(w) * u64::from(h);
    let ratio = (most as f64 / pixels as f64).sqrt();
    let side = |n: u32| ((f64::from(n) * ratio).floor() as u32).clamp(1, n);
    let (mut fw, mut fh) = (side(w), side(h));
    // Within a pixel of the ratio, float rounding can still overshoot; and
    // a side held to one pixel leaves the other all of `most`.
    let cap = |n: u32, other: u32| n.min(u32::try_from(most / u64::from(other)).unwrap_or(n));
    fw = cap(fw, fh).max(1);
    fh = cap(fh, fw).max(1);
    (fw, fh)
}

/// `pixels` reduced to `width` × `height`, each pixel the average of the
/// area of the image it covers (`image`'s `thumbnail`): a box filter, fair
/// to text when the image is shrunk, as nearest-neighbour is not. Holds
/// nothing but what it gives beside `pixels`. Averaged as stored, so an
/// image with transparency is best laid over its background first. `None`
/// where `pixels` does not hold the pixels its size and layout say, or
/// where a pixel of `width` × `height` would cover more of them than can
/// be averaged ([`fitted_size`] gives none such).
pub fn reduced(pixels: &Pixels, width: u32, height: u32) -> Option<Pixels> {
    use image::{ImageBuffer, Luma, Pixel, Rgb, Rgba};
    if covered(pixels.width, width) * covered(pixels.height, height) > MOST_COVERED {
        return None;
    }
    fn fit<P: Pixel<Subpixel = u8> + 'static>(p: &Pixels, w: u32, h: u32) -> Option<Vec<u8>> {
        let view = ImageBuffer::<P, &[u8]>::from_raw(p.width, p.height, &p.data[..])?;
        Some(image::imageops::thumbnail(&view, w, h).into_raw())
    }
    let data = match pixels.layout {
        Layout::Luma8 => fit::<Luma<u8>>(pixels, width, height),
        Layout::Rgb8 => fit::<Rgb<u8>>(pixels, width, height),
        Layout::Rgba8 => fit::<Rgba<u8>>(pixels, width, height),
    }?;
    Pixels::new(width, height, pixels.layout, data)
}

/// One bit per pixel as stored. A PNG decoder states a one-bit image's
/// colour as the eight bits it expands it to; its header says what is
/// stored.
fn is_bitonal(decoder: &impl ImageDecoder, bytes: &[u8]) -> bool {
    decoder.original_color_type() == ExtendedColorType::L1 || png_is_one_bit(bytes)
}

/// Whether a JPEG reaches its end-of-image marker, walked to from its first
/// segment: whatever follows it (a phone's trailer, a motion photo's video)
/// is no part of the image, and a file cut short never reaches it.
fn jpeg_is_whole(b: &[u8]) -> bool {
    let mut i = 2usize;
    // Bounded: a hostile file must not walk forever.
    for _ in 0..100_000 {
        // The next marker: 0xFF, any fill bytes, then its code.
        while b.get(i) == Some(&0xFF) && b.get(i + 1) == Some(&0xFF) {
            i += 1;
        }
        if b.get(i) != Some(&0xFF) {
            return false;
        }
        let Some(&code) = b.get(i + 1) else {
            return false;
        };
        i += 2;
        match code {
            0xD9 => return true,
            0x01 | 0xD0..=0xD7 => continue,
            _ => {}
        }
        let Some(len) = b
            .get(i..i + 2)
            .map(|l| usize::from(u16::from_be_bytes([l[0], l[1]])))
        else {
            return false;
        };
        i += len.max(2);
        if code == 0xDA {
            // Entropy-coded data runs to the next marker that is neither a
            // stuffed 0xFF00 nor a restart.
            loop {
                match (b.get(i), b.get(i + 1)) {
                    (Some(0xFF), Some(0x00 | 0xD0..=0xD7)) => i += 2,
                    (Some(0xFF), Some(_)) => break,
                    (Some(_), _) => i += 1,
                    (None, _) => return false,
                }
            }
        }
    }
    false
}

/// Whether a PNG stores one bit of grey per pixel (its IHDR's bit depth 1,
/// colour type 0).
fn png_is_one_bit(b: &[u8]) -> bool {
    b.starts_with(b"\x89PNG\r\n\x1a\n")
        && b.get(12..16) == Some(b"IHDR")
        && b.get(24..26) == Some(&[1, 0])
}

/// How many image directories (pages) a TIFF chains, classic or BigTIFF; 0
/// for a file that is not one. A chain that loops, or runs past the file or
/// one past the page limit ([`max_tiff_pages`]), is counted as far as it
/// goes.
fn tiff_pages(b: &[u8]) -> usize {
    let le = b.starts_with(b"II");
    let at = |o: u64, n: usize| -> Option<u64> {
        let o = usize::try_from(o).ok()?;
        let x = b.get(o..o.checked_add(n)?)?;
        let mut v = 0u64;
        for k in 0..n {
            let byte = if le { x[n - 1 - k] } else { x[k] };
            v = (v << 8) | u64::from(byte);
        }
        Some(v)
    };
    // A BigTIFF (version 43) has 8-byte offsets and counts and 20-byte
    // entries; a classic TIFF (42), 4-byte offsets, 2-byte counts and 12-byte
    // entries.
    let (first, count, entry, offset) = match at(2, 2) {
        Some(43) => (at(8, 8), 8, 20, 8),
        Some(42) => (at(4, 4), 2, 12, 4),
        _ => return 0,
    };
    let mut seen = std::collections::HashSet::new();
    let mut next = first;
    while let Some(ifd) = next.filter(|&o| o != 0) {
        if seen.len() >= max_tiff_pages() || !seen.insert(ifd) {
            break;
        }
        next = at(ifd, count).and_then(|n| {
            let end = ifd
                .checked_add(count as u64)?
                .checked_add(n.checked_mul(entry)?)?;
            at(end, offset)
        });
    }
    seen.len()
}

/// The most pages of a TIFF counted: each one after the first is listed
/// unread in the output, and a few kilobytes can chain a hundred thousand.
/// One past the page limit, so that a file going on past it is told from
/// one that stops at it.
fn max_tiff_pages() -> usize {
    fluree_doc_model::budget::limits().pages.saturating_add(1)
}

/// Whether a decoded image looks like text as the PDF router judges a raster
/// region: its pixels to the probe ([`fluree_doc_vision::texty`]) — a
/// capture, a scanned table or a labelled chart does; a photograph, a
/// gradient or a logo does not — and enough of them on its short side for a
/// line of text ([`fluree_doc_pdf::route::MIN_TEXT_LINE_PX`]), under which
/// an engine misreads what it reads. Transparent pixels are laid over
/// white, as a page draws them.
pub fn texty(image: &Decoded) -> bool {
    let p = &image.pixels;
    p.width.min(p.height) >= fluree_doc_pdf::route::MIN_TEXT_LINE_PX
        && fluree_doc_vision::texty::pixels_look_like_text(p)
}

/// [`texty`] of an image's bytes: `None` where they do not decode.
pub fn looks_like_text(bytes: &[u8]) -> Option<bool> {
    decode(bytes).ok().map(|image| texty(&image))
}

/// What [`read`] gives: the document, its page carrying the engine's words
/// as glyphs, ready for analysis.
pub struct ImageRead {
    pub doc: Document,
    /// The reading as [`ocr::inject`] reports it.
    pub injected: Vec<Injected>,
    /// Pages of the file not read (a multi-page TIFF's after the first).
    pub more_pages: bool,
}

/// The one-page document a decoded image stands for, with no words yet.
pub fn document(image: &Decoded) -> Document {
    fluree_doc_pdf::image::page_of(image.pixels.width, image.pixels.height, image.bitonal)
}

/// Decode an image and read it with an engine, as a scanned page is read:
/// neither the pixel probe nor the noise rule judges it, an image given on
/// its own being given to be read.
pub fn read(bytes: &[u8], engine: &dyn OcrEngine) -> Result<ImageRead, String> {
    let image = decode(bytes)?;
    let mut doc = document(&image);
    let reading = engine.read(&image.pixels)?;
    let injected = ocr::inject(&mut doc, &[(0, Crop::Page, reading)]);
    Ok(ImageRead {
        doc,
        injected,
        more_pages: image.more_pages,
    })
}

/// What [`elements`] gives: an image's elements and its page.
#[derive(Debug, Clone)]
pub struct ImageElements {
    /// Marked `provenance: "ocr"`, boxed in the image's pixels.
    pub elements: Vec<fluree_doc_model::Element>,
    /// The page the boxes are on: the image upright, in pixels.
    pub size: fluree_doc_model::PageSize,
    /// The pixel probe does not take the image for text ([`texty`]): a
    /// photograph, a chart, a logo. Nothing read it, `elements` is empty,
    /// and the image is not read.
    pub not_texty: bool,
    /// The reading was noise ([`ocr::is_noise`]): a photograph or a chart
    /// read for text it does not hold. Its words are set aside, so
    /// `elements` is empty, and the image is not read.
    pub noise: bool,
    /// Why the reading was set aside where [`ocr::inject`] refused it: its
    /// words could not be placed on the image (an origin or a scale not the
    /// image's). `elements` is then empty, and the image is not read.
    pub refused: Option<&'static str>,
    /// Pages of the file not read (a multi-page TIFF's after the first).
    pub more_pages: bool,
    /// The reading taken, with the engine's confidence, as
    /// [`ocr::readings`] reports it: on page 0, the image.
    pub ocr: Vec<fluree_doc_model::OcrReading>,
    /// The limit passed where what the reading makes is past what is left
    /// of the document's budget ([`spend_reading`]): `elements` and `ocr`
    /// are then empty, nothing of it spent, and the image is not read. A
    /// document's picture is listed unread past the limit
    /// ([`fluree_doc_model::past_limit_reason`]), as a PDF's page past its
    /// budget is, rather than the document refused.
    pub past_budget: Option<TooLarge>,
    /// What OCR's reading holds, for the description decision
    /// ([`describe::ocr_verdict`]): its words, their confidence, the share
    /// of the image they cover. `None` where nothing read the image
    /// ([`ImageElements::not_texty`]). Read by nothing else: OCR's reading
    /// and the elements it makes are the same with or without it.
    pub ocr_evidence: Option<describe::OcrEvidence>,
}

/// Decode an image, read it and analyse it: an image the pixel probe does
/// not take for text ([`texty`]) is not read, and comes back
/// [`ImageElements::not_texty`]. What an engine reads in one it takes for
/// text is still held to the noise rule ([`without_noise`]).
///
/// The image is a document of its own: what its reading makes is spent from
/// a budget of its own ([`Budget::default`]), and past it the image is
/// refused, as an `Err`: it is one page, so nothing is left to read short.
pub fn elements(bytes: &[u8], engine: &dyn OcrEngine) -> Result<ImageElements, String> {
    let image = decode(bytes)?;
    if !texty(&image) {
        return Ok(not_texty(&image));
    }
    let read = read_texty(image, engine, &mut Budget::default())?;
    match read.past_budget {
        Some(e) => Err(format!("image too large: {e}")),
        None => Ok(read),
    }
}

/// As [`elements`], of an image a caller has decoded and chosen to read,
/// having found it [`texty`] or reading it whatever the probe makes of it
/// (a document's picture, [`read_placed`]): it is neither decoded nor
/// probed again. What the engine reads is still held to the noise rule.
/// What the reading makes is spent from `budget`, the document's the image
/// is placed in ([`spend_reading`]): past it, the image comes back
/// [`ImageElements::past_budget`], with nothing read.
pub fn read_texty(
    image: Decoded,
    engine: &dyn OcrEngine,
    budget: &mut Budget,
) -> Result<ImageElements, String> {
    let reading = engine.read(&image.pixels)?;
    analysed(document(&image), image.more_pages, reading, budget)
}

/// What [`elements`] gives for an image the pixel probe does not take for
/// text: nothing read in it.
fn not_texty(image: &Decoded) -> ImageElements {
    ImageElements {
        elements: Vec::new(),
        size: fluree_doc_model::PageSize {
            index: 0,
            width: f64::from(image.pixels.width),
            height: f64::from(image.pixels.height),
            folio: None,
        },
        not_texty: true,
        noise: false,
        refused: None,
        more_pages: image.more_pages,
        ocr: Vec::new(),
        past_budget: None,
        ocr_evidence: None,
    }
}

/// As [`elements`], from the words an engine already read in the image
/// (decoded upright, as [`decode`] gives it). Only the image's header is
/// read, for the page the words are on: the pixel probe is not run, the
/// caller has chosen to read it. What the words make is spent from
/// `budget`, as [`read_texty`] spends it.
pub fn elements_from_words(
    bytes: &[u8],
    reading: fluree_doc_vision::WordReading,
    budget: &mut Budget,
) -> Result<ImageElements, String> {
    // Only the header: the words are already read.
    let h = header(bytes)?;
    let doc = fluree_doc_pdf::image::page_of(h.width, h.height, h.bitonal);
    analysed(doc, h.pages > 1, reading, budget)
}

/// `reading`, an engine's reading of the one page of `doc`, a picture, with
/// its words set aside where they are noise ([`ocr::is_noise`]), and whether
/// they were. A picture need not hold any text, and the pixel probe can
/// take a photograph or a gradient for text: the words of a reading of it
/// that is noise are set aside, as those of an OCR reading of a PDF
/// region are, and the picture is left unread.
pub fn without_noise(
    doc: &Document,
    reading: fluree_doc_vision::WordReading,
) -> (fluree_doc_vision::WordReading, bool) {
    let (reading, noise) = set_aside_noise(doc, reading);
    (reading, noise.is_some())
}

/// As [`without_noise`], with the words set aside and the engine's
/// confidence in them, for the reading to be listed as one set aside.
fn set_aside_noise(
    doc: &Document,
    reading: fluree_doc_vision::WordReading,
) -> (fluree_doc_vision::WordReading, Option<ocr::Noise>) {
    match ocr::noise_of(&doc.pages[0], &reading) {
        Some(noise) => {
            let words = Vec::new();
            (
                fluree_doc_vision::WordReading { words, ..reading },
                Some(noise),
            )
        }
        None => (reading, None),
    }
}

/// What the words make is spent from `budget` ([`spend_reading`]): past it,
/// the image comes back [`ImageElements::past_budget`], with nothing read.
fn analysed(
    mut doc: Document,
    more_pages: bool,
    reading: fluree_doc_vision::WordReading,
    budget: &mut Budget,
) -> Result<ImageElements, String> {
    let (reading, noise) = set_aside_noise(&doc, reading);
    let mut injected = ocr::inject(&mut doc, &[(0, Crop::Page, reading)]);
    // Listed as set aside, with what it held: the confidence of a reading
    // that came back as noise is what tells it apart from one of a blank
    // picture.
    if let (Some(r), Some(_)) = (injected.first_mut(), noise) {
        r.noise = noise;
    }
    // A page OCR turned a quarter to read is still the image as shown.
    let (width, height) = doc.pages[0].display_size();
    let ocr_evidence = Some(describe::OcrEvidence::of_picture(&injected, width, height));
    let size = fluree_doc_model::PageSize {
        index: 0,
        width,
        height,
        folio: None,
    };
    let mut analysis = fluree_doc_pdf::document::analyze(&mut doc, &[]);
    ocr::mark_provenance(&mut analysis.elements, &injected);
    let past_budget = spend_reading(budget, &analysis.elements).err();
    if past_budget.is_some() {
        analysis.elements.clear();
    }
    let ocr = match past_budget {
        Some(_) => Vec::new(),
        None => ocr::readings(&injected, &analysis.elements),
    };
    Ok(ImageElements {
        elements: analysis.elements,
        size,
        not_texty: false,
        noise: noise.is_some(),
        refused: injected.first().and_then(|r| r.refused),
        more_pages,
        ocr,
        past_budget,
        ocr_evidence,
    })
}

/// Spend from `budget`, the document's, what the output keeps of
/// `elements`, a reading of a picture placed in it (or of an image that is
/// the document): each element and its text, a table's cells and their
/// text, and the copies DoCO writes of its cells
/// ([`Budget::spend_copies`]). Its tables are counted apart from the
/// document's ([`Budget::apart`]): their ids are the reading's own.
///
/// All or nothing: past the budget, nothing is spent, and the reading is
/// not to be kept. A document's pictures are read one after the other from
/// what the document and the pictures before left, so together they take
/// no more than one document may, however many there are; each alone is
/// still bounded by its pixels ([`fluree_doc_model::Allowance`]).
pub fn spend_reading(
    budget: &mut Budget,
    elements: &[fluree_doc_model::Element],
) -> Result<(), TooLarge> {
    budget.apart(|budget| {
        // Spent on a copy, kept only whole. Apart, the copy holds no table
        // of the document's to clone.
        let mut b = budget.clone();
        for e in elements {
            b.spend_elements(1)?;
            b.spend_text(&e.text)?;
            if let Some(cells) = &e.cells {
                let slots = cells.iter().map(Vec::len).sum::<usize>();
                b.spend_cells(slots as u64)?;
                b.spend_cell_texts(cells.iter().flatten().map(String::as_str))?;
            }
            b.spend_copies(e)?;
        }
        *budget = b;
        Ok(())
    })
}

/// What an engine made of the images a document places in its flow.
#[derive(Debug, Clone, Default)]
pub struct PlacedRead {
    /// The elements read in each image, once after each figure drawing it,
    /// for [`place_after_figures`].
    pub read: Vec<(String, Vec<fluree_doc_model::Element>)>,
    /// The images not read, as `doc:unreadImages` lists them, once for each
    /// figure drawing them, with why: `Missing` (not in the file),
    /// `UnsupportedFormat` (no [`Format`]: a drawing kept as EMF or WMF),
    /// `PastAllowance` (past what one document may have read,
    /// [`fluree_doc_model::Allowance::DOCUMENT`]), `PastMemoryLimit` (what its
    /// reading makes past what is left of the document's budget,
    /// [`ImageElements::past_budget`]), `Failed` (its bytes or its
    /// reading failed, or was set aside as one whose words could not be
    /// placed: [`ImageElements::refused`]) or `NotTexty` (its reading was
    /// noise: [`ImageElements::noise`]). Never `NotRead`: each image held
    /// is read.
    pub unread: Vec<fluree_doc_model::UnreadImage>,
    /// What went wrong with each image `UnsupportedFormat` or `Failed`, by
    /// the name it goes by (`m1`).
    pub errors: Vec<(String, String)>,
    /// Images of more than one page (a multi-page TIFF), of which only the
    /// first was read.
    pub first_page_only: Vec<fluree_doc_model::Picture>,
    /// The readings taken, with the engine's confidence, as
    /// `doc:ocrReadings` lists them: by the name each image goes by (`m1`).
    pub ocr: Vec<fluree_doc_model::OcrReading>,
}

/// Read the images a document places in its flow with `engine`
/// ([`fluree_doc_model::read_pictures`]): each image once however many
/// figures draw it, one at a time, within what one document may have read.
/// `bytes` reads one by the part the file holds it under; it is decoded,
/// read and dropped before the next, so a document of many large pictures
/// is never held decoded at once. Each is read whatever the pixel probe
/// makes of it ([`texty`]), unlike a bare image read by [`elements`]: the
/// probe keeps a billed model's call from a photograph or a logo, and an
/// engine costs nothing per image; what it reads in one that holds no text
/// is held to the noise rule ([`without_noise`]).
///
/// What each reading makes is spent from `budget`, the document's, as the
/// document left it ([`spend_reading`]), in the order the pictures are
/// read: a picture whose reading is past what is left is listed unread
/// (`PastMemoryLimit`), and the document, and the pictures before it, are
/// kept.
pub fn read_placed(
    media: Vec<fluree_doc_model::Media>,
    bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    engine: &dyn OcrEngine,
    budget: &mut Budget,
) -> PlacedRead {
    use fluree_doc_model::{Picture, PictureReader, Unread};
    struct Engine<'e> {
        engine: &'e dyn OcrEngine,
        /// The document's budget, which each reading is spent from.
        budget: &'e mut Budget,
        /// The picture being read, by tag.
        current: String,
        /// The pictures whose bytes are no image OCR decodes, by tag.
        unsupported: std::collections::HashSet<String>,
    }
    impl PictureReader for Engine<'_> {
        type Reading = ImageElements;
        fn ready(&mut self, picture: &Picture) -> bool {
            self.current = picture.tag();
            true
        }
        fn pixels(&mut self, image: &[u8]) -> Result<u64, String> {
            // A part emptied or cut short failed; it is no drawing.
            if image.len() < Format::SNIFFED {
                return Err(format!(
                    "its part holds {} byte(s), too few for an image",
                    image.len()
                ));
            }
            // A drawing kept as EMF or WMF is no image OCR decodes.
            header(image)
                .map(|h| u64::from(h.width) * u64::from(h.height))
                .inspect_err(|_| {
                    if Format::sniff(image).is_none() {
                        self.unsupported.insert(self.current.clone());
                    }
                })
        }
        fn read(&mut self, _: &Picture, image: &[u8]) -> Result<ImageElements, String> {
            read_texty(decode(image)?, self.engine, self.budget)
        }
    }
    // Each picture's place among the document's, by the name it goes by.
    let mut order: std::collections::HashMap<String, usize> = Default::default();
    for (i, m) in media.iter().enumerate() {
        order.entry(m.tag()).or_insert(i);
    }
    let mut reader = Engine {
        engine,
        budget,
        current: String::new(),
        unsupported: Default::default(),
    };
    let reads = fluree_doc_model::read_pictures(
        media,
        bytes,
        &mut reader,
        fluree_doc_model::Allowance::DOCUMENT,
    );
    let mut out = PlacedRead::default();
    let mut unread: Vec<(fluree_doc_model::Picture, &str)> = Vec::new();
    for (picture, r) in reads.read {
        let tag = picture.tag();
        // A picture has no page of the document's: its reading goes by its
        // name, as its words do.
        let listed = |ocr: Vec<fluree_doc_model::OcrReading>| {
            ocr.into_iter().map(|o| fluree_doc_model::OcrReading {
                page: None,
                image: Some(tag.clone()),
                ..o
            })
        };
        // What it read is past what the document has left: not read, as a
        // PDF's page past its budget is not.
        if let Some(e) = &r.past_budget {
            unread.push((picture, fluree_doc_model::past_limit_reason(e.limit())));
            continue;
        }
        // A reading that is noise is set aside: listed all the same, with
        // the words it held and the engine's confidence in them.
        if r.noise {
            out.ocr.extend(listed(r.ocr));
            unread.push((picture, "NotTexty"));
            continue;
        }
        // A reading set aside because its words could not be placed on the
        // image (an origin or a scale not the image's) read nothing of it:
        // listed as failed, as a PDF page it is refused on stays unread, not
        // taken for a picture with no text in it.
        if let Some(why) = r.refused {
            out.errors.push((tag.clone(), why.to_string()));
            unread.push((picture, "Failed"));
            continue;
        }
        if r.more_pages {
            out.first_page_only.push(picture.clone());
        }
        out.ocr.extend(listed(r.ocr));
        out.read.extend(picture.after_each_figure(r.elements));
    }
    for (picture, why) in reads.unread {
        let reason = match &why {
            Unread::NotInPackage => "Missing",
            Unread::PastAllowance => "PastAllowance",
            Unread::NotAsked => "NotRead",
            Unread::Failed(e) => {
                out.errors.push((picture.tag(), e.clone()));
                if reader.unsupported.contains(&picture.tag()) {
                    "UnsupportedFormat"
                } else {
                    "Failed"
                }
            }
        };
        unread.push((picture, reason));
    }
    // In the order the document first draws them.
    unread.sort_by_key(|(picture, _)| order.get(&picture.tag()).copied());
    for (picture, reason) in unread {
        for figure in picture.figures() {
            out.unread.push(fluree_doc_model::UnreadImage {
                figure: figure.to_string(),
                image: picture.tag(),
                part: picture.source.name().to_string(),
                reason: reason.into(),
            });
        }
    }
    out
}

/// Place the text read from a document's images in its flow, each image's
/// elements right after the figure it is drawn as (`Element::figure`).
///
/// They take the figure's page. Their boxes are the image's own pixels,
/// which mean nothing on a page without geometry, so they are dropped. A
/// heading read in a screenshot is a heading of the screen, not of the
/// document: it is read as a paragraph, so the document's outline stays its
/// own. Tables stay tables, and a description of the image
/// ([`describe::settle`]) stays a description, placed after the text read
/// in it where it follows that text in the reading. Ids are renumbered in
/// order, and an element's
/// reference to another by id (`resumes`, `continues`) follows it: the
/// document's to the document's elements, a reading's to that reading's
/// own, and one a reading makes to an element it does not hold is dropped.
pub fn place_after_figures(
    elements: &mut Vec<fluree_doc_model::Element>,
    readings: Vec<(String, Vec<fluree_doc_model::Element>)>,
) {
    if readings.is_empty() {
        return;
    }
    // A figure may hold several images (a group of pictures): their texts
    // follow it in order.
    let mut by_figure: std::collections::HashMap<String, Vec<Vec<fluree_doc_model::Element>>> =
        std::collections::HashMap::new();
    for (figure, read) in readings {
        by_figure.entry(figure).or_default().push(read);
    }
    let mut out = Vec::with_capacity(elements.len());
    // Each reading's elements are named apart from the document's before the
    // renaming below, by a name no element of a document has: a reading's
    // own ids (`elem-00001`… from its analysis) name nothing of this
    // document, and kept, they would take the place of the document's
    // elements of the same id. A reference inside a reading (a table of the
    // screen continued under it) follows its element; one to an element the
    // reading does not hold names nothing here, and is dropped.
    let mut readings = 0usize;
    for e in elements.drain(..) {
        let read = e.figure.as_ref().and_then(|f| by_figure.remove(f));
        let page = e.page;
        out.push(e);
        for mut read in read.into_iter().flatten() {
            readings += 1;
            let own: std::collections::HashMap<String, String> = read
                .iter()
                .filter(|r| !r.id.is_empty())
                .map(|r| (r.id.clone(), format!("\0reading-{readings}-{}", r.id)))
                .collect();
            for mut r in read.drain(..) {
                r.id = own.get(&r.id).cloned().unwrap_or_default();
                for to in [&mut r.resumes, &mut r.continues] {
                    *to = to.take().and_then(|id| own.get(&id).cloned());
                }
                r.page = page;
                r.bbox = None;
                if r.kind != "doco:Table" && !describe::is_description(&r) {
                    r.kind = "doco:Paragraph".into();
                    r.level = None;
                }
                out.push(r);
            }
        }
    }
    let mut renamed = std::collections::HashMap::new();
    for (i, e) in out.iter_mut().enumerate() {
        let id = format!("elem-{:05}", i + 1);
        let old = std::mem::replace(&mut e.id, id.clone());
        if !old.is_empty() {
            renamed.insert(old, id);
        }
    }
    for e in &mut out {
        for r in [&mut e.resumes, &mut e.continues].into_iter().flatten() {
            if let Some(id) = renamed.get(r.as_str()) {
                r.clone_from(id);
            }
        }
    }
    *elements = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_is_fitted_to_the_pixels_given_in_its_own_ratio() {
        // Within them, as it is.
        assert_eq!(fitted_size(20, 10, 200), (20, 10));
        // Past them, both sides by the same ratio, rounded down.
        assert_eq!(fitted_size(400, 100, 200), (28, 7));
        assert_eq!(fitted_size(12_000, 9_000, 64_000_000), (9_237, 6_928));
        // A side that would be under a pixel is one; the other takes the rest.
        assert_eq!(fitted_size(65_535, 1, 200), (200, 1));
        assert_eq!(fitted_size(1, 65_535, 200), (1, 200));
        for (w, h, most) in [(65_535, 65_535, 64_000_000), (3, 3, 1), (7, 5, 0)] {
            let (fw, fh) = fitted_size(w, h, most);
            assert!(
                u64::from(fw) * u64::from(fh) <= most.max(1),
                "{w} {h} {most}"
            );
            assert!(fw >= 1 && fh >= 1);
        }
    }

    #[test]
    fn no_pixel_of_an_image_reduced_covers_more_than_can_be_averaged() {
        // 4,200 × 4,200 white pixels, 17.6 million: summed into one pixel,
        // past what 32 bits hold.
        let side = 4_200;
        let white =
            Pixels::new(side, side, Layout::Luma8, vec![255; (side * side) as usize]).unwrap();
        // Asked for one pixel, it is given more, none covering more than
        // can be averaged; and reduced to them, white stays white.
        let (fw, fh) = fitted_size(side, side, 1);
        assert!((fw, fh) > (1, 1), "{fw} × {fh}");
        assert!(covered(side, fw) * covered(side, fh) <= MOST_COVERED);
        let small = reduced(&white, fw, fh).unwrap();
        assert!(small.data.iter().all(|&v| v == 255));
        // Asked to cover them all with one pixel, `reduced` declines.
        assert!(reduced(&white, 1, 1).is_none());
        // Where one pixel can cover them all, `most` is kept to.
        assert_eq!(fitted_size(3_000, 3_000, 1), (1, 1));
    }

    #[test]
    fn an_image_reduced_averages_the_area_each_pixel_covers() {
        // Two dark columns and two light ones, halved: one of each.
        let grey = Pixels::new(4, 2, Layout::Luma8, vec![0, 0, 200, 200, 0, 0, 200, 200]).unwrap();
        let half = reduced(&grey, 2, 1).unwrap();
        assert_eq!((half.width, half.height, half.data), (2, 1, vec![0, 200]));
        // Alternating columns, halved: their average.
        let rgb = Pixels::new(2, 1, Layout::Rgb8, vec![0, 0, 0, 200, 100, 50]).unwrap();
        assert_eq!(reduced(&rgb, 1, 1).unwrap().data, vec![100, 50, 25]);
        // Pixels that do not hold their size are not reduced.
        let mut short = grey.clone();
        short.data.pop();
        assert!(reduced(&short, 2, 1).is_none());
    }
    use fluree_doc_vision::{Coords, OcrWord, WordReading};

    /// A PNG of `w` × `h` grey pixels.
    /// A `w × h` PNG the pixel probe takes for text: lines of strokes a
    /// letter wide on a light ground, as a capture holds.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let ink = (12..24).contains(&(y % 40)) && x % 10 < 6 && x < w * 3 / 4;
            image::Rgb(if ink { [40, 40, 40] } else { [200, 200, 200] })
        });
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// A `w × h` PNG of one grey: no text, to the probe or to anyone.
    fn flat_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 200, 200]));
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    /// An engine that must not be asked to read anything.
    struct Unasked;

    impl OcrEngine for Unasked {
        fn name(&self) -> &str {
            "unasked"
        }
        fn read(&self, _: &Pixels) -> Result<WordReading, String> {
            panic!("an image the probe does not take for text was read")
        }
    }

    #[test]
    fn a_picture_too_thin_for_a_line_of_text_is_not_read() {
        // The floor a PDF's region is held to: from 10 pixels on its short
        // side, whichever side that is, the line is read; under it, it is
        // not, as an engine misreads it.
        assert_eq!(looks_like_text(&line_png(700, 10)), Some(true));
        assert_eq!(looks_like_text(&line_png(700, 9)), Some(false));
        let read = elements(&line_png(700, 9), &Unasked).unwrap();
        assert!(read.not_texty);
        let read = elements(&line_png(700, 10), &TwoLines).unwrap();
        assert!(!read.not_texty);
    }

    #[test]
    fn a_picture_the_probe_does_not_take_for_text_is_not_read() {
        assert_eq!(looks_like_text(&flat_png(600, 400)), Some(false));
        assert_eq!(looks_like_text(&png(600, 400)), Some(true));
        assert_eq!(looks_like_text(b"not an image"), None);
        let read = elements(&flat_png(600, 400), &Unasked).unwrap();
        assert!(read.not_texty && !read.noise && read.elements.is_empty());
        assert_eq!((read.size.width, read.size.height), (600.0, 400.0));
        let media = fluree_doc_model::Media {
            figure: "figure-0-1".into(),
            source: fluree_doc_model::MediaSource::Part("word/media/image1.png".into()),
            index: 0,
        };
        // A document's picture is read by the engine all the same: the
        // probe gates a billed model's call, not OCR. It holds nothing.
        let blank = Blank(Default::default());
        let r = read_placed(
            vec![media],
            &mut |_| Ok(flat_png(600, 400)),
            &blank,
            &mut Budget::default(),
        );
        assert_eq!(blank.0.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(r.read.len(), 1);
        assert_eq!(r.read[0].0, "figure-0-1");
        assert!(r.read[0].1.is_empty());
        assert!(r.unread.is_empty() && r.errors.is_empty());
    }

    /// An engine that reads no word in whatever it is shown, and counts
    /// what it is shown.
    struct Blank(std::sync::atomic::AtomicUsize);

    impl OcrEngine for Blank {
        fn name(&self) -> &str {
            "blank"
        }
        fn read(&self, image: &Pixels) -> Result<WordReading, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(WordReading {
                coords: Coords::Px,
                width: Some(image.width as f64),
                height: Some(image.height as f64),
                engine: Some("blank".into()),
                words: Vec::new(),
                rules: Vec::new(),
            })
        }
    }

    /// An engine that reads two lines across whatever it is shown.
    struct TwoLines;

    impl OcrEngine for TwoLines {
        fn name(&self) -> &str {
            "two-lines"
        }
        fn read(&self, image: &Pixels) -> Result<WordReading, String> {
            let (w, h) = (image.width as f64, image.height as f64);
            let line = |text: &str, y: f64| OcrWord {
                text: text.into(),
                bbox: [w * 0.1, h * y, w * 0.8, h * y + 24.0],
                angle: None,
                conf: Some(0.95),
                ink: None,
            };
            Ok(WordReading {
                coords: Coords::Px,
                width: Some(w),
                height: Some(h),
                engine: Some("two-lines".into()),
                words: vec![
                    line("Account 4417-0093-21", 0.2),
                    line("Date of birth 15-OCT-1997", 0.4),
                ],
                rules: Vec::new(),
            })
        }
    }

    #[test]
    fn a_part_too_short_for_any_format_failed() {
        // Emptied, or cut short within the bytes a format is told by: failed,
        // as the CLI lists it; a part long enough to tell holds another
        // format.
        let mut parts = [&b""[..], b"\x89PNG", b"\x01\x00\x00\x00 an EMF record"].into_iter();
        let media = (1..=3)
            .map(|n| fluree_doc_model::Media {
                figure: format!("figure-0-{n}"),
                source: fluree_doc_model::MediaSource::Part(format!("word/media/image{n}")),
                index: 0,
            })
            .collect();
        let r = read_placed(
            media,
            &mut |_| Ok(parts.next().unwrap().to_vec()),
            &TwoLines,
            &mut Budget::default(),
        );
        let reasons: Vec<&str> = r.unread.iter().map(|u| u.reason.as_str()).collect();
        assert_eq!(reasons, ["Failed", "Failed", "UnsupportedFormat"]);
        assert_eq!(
            r.errors[0],
            (
                "m1".to_string(),
                "its part holds 0 byte(s), too few for an image".to_string()
            )
        );
    }

    /// A `w × h` PNG of one line of strokes, a pixel of paper above and
    /// below: text, to the probe, however thin.
    fn line_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::GrayImage::from_fn(w, h, |x, y| {
            let ink = y > 0 && y + 1 < h && x % 6 < 3;
            image::Luma([if ink { 30 } else { 230 }])
        });
        let mut out = Vec::new();
        DynamicImage::ImageLuma8(img)
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn an_image_reads_as_a_page_of_text() {
        let ImageElements {
            elements,
            size,
            not_texty,
            noise,
            refused,
            more_pages,
            ocr,
            past_budget,
            ocr_evidence,
        } = elements(&png(600, 400), &TwoLines).unwrap();
        assert_eq!((size.width, size.height), (600.0, 400.0));
        assert!(past_budget.is_none());
        assert!(!not_texty);
        assert!(!noise);
        assert_eq!(refused, None);
        assert!(!more_pages);
        // The reading, with the engine that made it and its confidence.
        assert_eq!(ocr.len(), 1, "{ocr:?}");
        assert_eq!(ocr[0].engine.as_deref(), Some("two-lines"));
        assert_eq!(ocr[0].words, 2);
        assert_eq!(ocr[0].mean_confidence, Some(0.95));
        // What the description decision weighs of it: the two lines, as
        // sure, over their share of the picture (two boxes 480 × 24 of
        // 600 × 400, less the gaps between their characters' boxes).
        let read = ocr_evidence.unwrap();
        assert_eq!((read.words, read.mean_confidence), (2, Some(0.95)));
        assert!(read.cover > 0.05 && read.cover <= 0.096, "{read:?}");
        let text: String = elements
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("4417-0093-21") && text.contains("15-OCT-1997"),
            "{text}"
        );
        assert!(
            elements.iter().all(|e| e.provenance == "ocr"),
            "{elements:?}"
        );
    }

    /// A reading of a 600 × 400 picture: `words`, in its pixels, each
    /// scored `conf`.
    fn reading(words: &[(&str, [f64; 4])], conf: Option<f64>) -> WordReading {
        reading_of((600.0, 400.0), words, conf)
    }

    /// A reading of a picture of `size` pixels, as [`reading`].
    fn reading_of(size: (f64, f64), words: &[(&str, [f64; 4])], conf: Option<f64>) -> WordReading {
        WordReading {
            coords: Coords::Px,
            width: Some(size.0),
            height: Some(size.1),
            engine: None,
            words: words
                .iter()
                .map(|&(text, bbox)| OcrWord {
                    text: text.into(),
                    bbox,
                    angle: None,
                    conf,
                    ink: None,
                })
                .collect(),
            rules: Vec::new(),
        }
    }

    #[test]
    fn a_pictures_reading_that_is_noise_reads_nothing() {
        let image = png(600, 400);
        let strokes = [
            ("Account 4417", [40.0, 60.0, 240.0, 84.0]),
            ("Balance 9,876.54", [40.0, 100.0, 300.0, 124.0]),
        ];
        let fragments = [
            ("I7", [40.0, 60.0, 60.0, 84.0]),
            ("1", [300.0, 100.0, 310.0, 124.0]),
            ("J", [500.0, 300.0, 510.0, 324.0]),
        ];
        let all_of_it = [("7", [0.0, 0.0, 600.0, 400.0])];
        // Unsure in the mean, fragments not sure enough to be a chart's, or
        // boxed over the whole picture however sure: a photograph's or a
        // gradient's noise.
        for r in [
            reading(&strokes, Some(0.3)),
            reading(&all_of_it, None),
            reading(&all_of_it, Some(0.66)),
        ] {
            let read = elements_from_words(&image, r, &mut Budget::default()).unwrap();
            assert!(read.noise);
            assert!(read.elements.is_empty(), "{:?}", read.elements);
        }
        // Fragments not sure enough to be a chart's are noise in a picture
        // under the pixels a model is sent, as in a PDF's small region.
        let small = png(300, 100);
        let strokes_in_small = [
            ("I7", [10.0, 10.0, 30.0, 30.0]),
            ("1", [100.0, 40.0, 110.0, 60.0]),
            ("J", [250.0, 70.0, 260.0, 90.0]),
        ];
        let read = elements_from_words(
            &small,
            reading_of((300.0, 100.0), &strokes_in_small, Some(0.6)),
            &mut Budget::default(),
        )
        .unwrap();
        assert!(read.noise);
        // In a larger one they can be a raster timetable of one- and
        // two-digit cells, kept when read over the confidence floor.
        let timetable: Vec<(String, [f64; 4])> = (0..12)
            .flat_map(|row| {
                (0..8).map(move |col| {
                    let (x, y) = (40.0 + 140.0 * f64::from(col), 30.0 + 60.0 * f64::from(row));
                    (
                        format!("{}", (row * 8 + col) % 60),
                        [x, y, x + 30.0, y + 24.0],
                    )
                })
            })
            .collect();
        let cells: Vec<(&str, [f64; 4])> =
            timetable.iter().map(|(t, b)| (t.as_str(), *b)).collect();
        let read = elements_from_words(
            &png(1200, 800),
            reading_of((1200.0, 800.0), &cells, Some(0.7)),
            &mut Budget::default(),
        )
        .unwrap();
        assert!(!read.noise);
        assert!(!read.elements.is_empty());
        // Read with confidence it is text: words, fragments as sure as a
        // chart's axis, a large word over most of it too.
        let large = [("SALE", [60.0, 60.0, 540.0, 340.0])];
        for r in [
            reading(&strokes, Some(0.6)),
            reading(&fragments, Some(0.9)),
            reading(&large, Some(0.99)),
        ] {
            let read = elements_from_words(&image, r, &mut Budget::default()).unwrap();
            assert!(!read.noise);
            assert!(!read.elements.is_empty());
        }
    }

    /// A table of three columns under their names, forty rows, on a page of
    /// 1400 × 1800 pixels: DoCO writes each name again on every cell under
    /// it.
    fn table_reading() -> WordReading {
        let words: Vec<OcrWord> = (0..40)
            .flat_map(|r| {
                (0..3).map(move |c| {
                    let x = 100.0 + 400.0 * c as f64;
                    let y = 60.0 + 40.0 * r as f64;
                    OcrWord {
                        text: match r {
                            0 => ["Name", "Value", "Unit"][c].into(),
                            _ => format!("{}.5", (r + c) % 10),
                        },
                        bbox: [x, y, x + 120.0, y + 24.0],
                        angle: None,
                        conf: Some(0.95),
                        ink: None,
                    }
                })
            })
            .collect();
        WordReading {
            coords: Coords::Px,
            width: Some(1400.0),
            height: Some(1800.0),
            engine: None,
            words,
            rules: Vec::new(),
        }
    }

    #[test]
    fn a_reading_is_spent_whole_from_the_documents_budget_or_not_kept() {
        let reading = table_reading();
        let image = png(1400, 1800);
        let mut whole = Budget::new(fluree_doc_model::budget::MAX_MEMORY, 0);
        let read = elements_from_words(&image, reading.clone(), &mut whole).unwrap();
        assert!(read.elements.iter().any(|e| e.cells.is_some()), "a table");
        assert!(read.past_budget.is_none() && !read.ocr.is_empty());
        let spent = fluree_doc_model::budget::MAX_MEMORY - whole.memory_left();
        // Its elements, its cells and the copies DoCO writes of them: the
        // names on each of the 117 cells under them, each cell a node DoCO
        // writes a node at a time, at a cell's cost.
        assert!(
            spent > 117 * fluree_doc_model::budget::FLAT_CELL_BYTES,
            "{spent}"
        );
        // What a document left that holds it, exactly, keeps it.
        let mut exact = Budget::new(spent, 0);
        let read = elements_from_words(&image, reading.clone(), &mut exact).unwrap();
        assert!(read.past_budget.is_none(), "{:?}", read.past_budget);
        assert_eq!(exact.memory_left(), 0);
        // A byte less, and nothing of it is kept or spent: the next picture
        // of the document has what this one found.
        let mut short = Budget::new(spent - 1, 0);
        let read = elements_from_words(&image, reading, &mut short).unwrap();
        assert!(read.past_budget.is_some());
        assert!(read.elements.is_empty() && read.ocr.is_empty());
        assert_eq!(short.memory_left(), spent - 1);
    }

    /// An engine that reads [`table_reading`] in whatever it is shown.
    struct Tables;

    impl OcrEngine for Tables {
        fn name(&self) -> &str {
            "tables"
        }
        fn read(&self, _: &Pixels) -> Result<WordReading, String> {
            Ok(table_reading())
        }
    }

    #[test]
    fn a_documents_pictures_are_read_within_what_the_document_left() {
        // What one picture's reading takes.
        let mut one = Budget::new(fluree_doc_model::budget::MAX_MEMORY, 0);
        elements_from_words(&png(1400, 1800), table_reading(), &mut one).unwrap();
        let each = fluree_doc_model::budget::MAX_MEMORY - one.memory_left();
        // Five pictures, each alone well within a document's budget, in a
        // document that has left room for two and a half of them: the first
        // two are read, the others listed unread past the memory limit, and
        // the document is not refused.
        let media: Vec<fluree_doc_model::Media> = (1..=5)
            .map(|n| fluree_doc_model::Media {
                figure: format!("figure-0-{n}"),
                source: fluree_doc_model::MediaSource::Part(format!("word/media/image{n}.png")),
                index: 0,
            })
            .collect();
        let mut budget = Budget::new(5 * each / 2, 0);
        let r = read_placed(media, &mut |_| Ok(png(600, 400)), &Tables, &mut budget);
        let read: Vec<&str> = r.read.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(read, ["figure-0-1", "figure-0-2"]);
        let unread: Vec<(&str, &str)> = (r.unread.iter())
            .map(|u| (u.image.as_str(), u.reason.as_str()))
            .collect();
        assert_eq!(
            unread,
            [
                ("m3", "PastMemoryLimit"),
                ("m4", "PastMemoryLimit"),
                ("m5", "PastMemoryLimit")
            ]
        );
        // The readings kept are those listed, and what they took is spent.
        assert!(r
            .ocr
            .iter()
            .all(|o| matches!(o.image.as_deref(), Some("m1" | "m2"))));
        assert_eq!(budget.memory_left(), 5 * each / 2 - 2 * each);
    }

    /// An engine that reads one unsure stroke in whatever it is shown.
    struct Unsure;

    impl OcrEngine for Unsure {
        fn name(&self) -> &str {
            "unsure"
        }
        fn read(&self, _: &Pixels) -> Result<WordReading, String> {
            Ok(reading(&[("M", [40.0, 60.0, 200.0, 220.0])], Some(0.2)))
        }
    }

    #[test]
    fn an_image_read_as_a_file_is_not_judged() {
        // Read as a scan is: an unsure stroke a placed picture would set
        // aside is taken, and a flat image the probe takes for no text is
        // read all the same.
        let read = read(&png(600, 400), &Unsure).unwrap();
        assert_eq!(read.injected[0].taken, 1);
        assert!(!read.doc.pages[0].glyphs.is_empty());
        let read = super::read(&flat_png(600, 400), &Unsure).unwrap();
        assert_eq!(read.injected[0].taken, 1);
    }

    #[test]
    fn a_placed_picture_read_as_noise_is_listed_unread() {
        let media = fluree_doc_model::Media {
            figure: "figure-0-1".into(),
            source: fluree_doc_model::MediaSource::Part("word/media/image1.png".into()),
            index: 0,
        };
        let r = read_placed(
            vec![media],
            &mut |_| Ok(png(600, 400)),
            &Unsure,
            &mut Budget::default(),
        );
        assert!(r.read.is_empty(), "{:?}", r.read);
        let reasons: Vec<&str> = r.unread.iter().map(|u| u.reason.as_str()).collect();
        assert_eq!(reasons, ["NotTexty"]);
        assert!(r.errors.is_empty());
        // Its reading is listed all the same, set aside as noise, with the
        // word it held and the engine's confidence in it: what tells it
        // apart from a reading of a blank picture.
        assert_eq!(
            r.ocr,
            [fluree_doc_model::OcrReading {
                page: None,
                image: Some("m1".into()),
                crop: "full".into(),
                engine: None,
                words: 1,
                mean_confidence: Some(0.2),
                min_confidence: Some(0.2),
                set_aside: Some("noise".into()),
            }]
        );
    }

    /// An engine whose words land off the picture it read, as an origin or
    /// a scale not the picture's puts them, all of them or all but one
    /// (`one_on`), scored `conf`.
    struct Astray {
        conf: f64,
        one_on: bool,
    }

    impl OcrEngine for Astray {
        fn name(&self) -> &str {
            "astray"
        }
        fn read(&self, _: &Pixels) -> Result<WordReading, String> {
            let mut words = vec![
                ("Total", [1000.0, 20.0, 1080.0, 50.0]),
                ("4471", [1100.0, 20.0, 1160.0, 50.0]),
                ("0093", [1200.0, 20.0, 1260.0, 50.0]),
            ];
            if self.one_on {
                words.push(("Account", [20.0, 20.0, 100.0, 50.0]));
            }
            Ok(reading(&words, Some(self.conf)))
        }
    }

    #[test]
    fn a_placed_picture_whose_reading_lands_off_it_is_listed_failed() {
        // Unsure or not, a reading that lands off the picture is refused
        // before it is judged noise: the picture failed, it is not one with
        // no text in it.
        let none = "none of the reading could be placed";
        let most = "most of the reading could not be placed";
        for (conf, one_on, why) in [(0.9, false, none), (0.3, false, none), (0.3, true, most)] {
            let engine = Astray { conf, one_on };
            let media = fluree_doc_model::Media {
                figure: "figure-0-1".into(),
                source: fluree_doc_model::MediaSource::Part("word/media/image1.png".into()),
                index: 0,
            };
            let read = elements(&png(600, 400), &engine).unwrap();
            assert_eq!((read.refused, read.noise), (Some(why), false), "{conf}");
            assert!(read.elements.is_empty() && read.ocr.is_empty(), "{conf}");
            // Not taken for a picture with no text in it: listed, with why.
            let r = read_placed(
                vec![media],
                &mut |_| Ok(png(600, 400)),
                &engine,
                &mut Budget::default(),
            );
            assert!(r.read.is_empty(), "{:?}", r.read);
            let reasons: Vec<&str> = r.unread.iter().map(|u| u.reason.as_str()).collect();
            assert_eq!(reasons, ["Failed"], "{conf} {one_on}");
            assert_eq!(r.errors, [("m1".to_string(), why.to_string())]);
            assert!(r.ocr.is_empty(), "{:?}", r.ocr);
        }
    }

    #[test]
    fn an_images_text_follows_its_figure() {
        use fluree_doc_model::Element;
        let mut figure = Element::new("doco:Figure", "A screenshot", "docx", "docx");
        figure.figure = Some("figure-0-1".into());
        // The figure's page, which the image's text takes for its own.
        figure.page = 3;
        let mut els = vec![
            Element::new("doco:Paragraph", "See below.", "docx", "docx"),
            figure,
            Element::new("doco:Paragraph", "After.", "docx", "docx"),
        ];
        let read = elements(&png(600, 400), &TwoLines).unwrap().elements;
        assert!(read.iter().all(|e| e.bbox.is_some()));
        place_after_figures(&mut els, vec![("figure-0-1".into(), read)]);
        let texts: Vec<&str> = els.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts[0..2], ["See below.", "A screenshot"]);
        assert_eq!(texts.last(), Some(&"After."));
        assert!(
            texts[2..texts.len() - 1].join(" ").contains("4417-0093-21"),
            "{texts:?}"
        );
        assert!(els[2..els.len() - 1]
            .iter()
            .all(|e| e.bbox.is_none() && e.provenance == "ocr" && e.page == 3));
        let ids: std::collections::HashSet<&str> = els.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids.len(), els.len());
    }

    #[test]
    fn an_element_naming_another_by_id_still_names_it_once_text_is_placed() {
        // A message's opener, a picture, a quote, then the message going on
        // after it (`resumes`) and a table continued (`continues`): the text
        // read in the picture moves every id after it. That text comes with
        // ids of its own analysis, the same `elem-0000N` as the document's,
        // which must not be taken for the document's.
        use fluree_doc_model::Element;
        let el = |kind: &str, text: &str, id: &str, by: &'static str| {
            let mut e = Element::new(kind, text, "eml", by);
            e.id = id.into();
            e
        };
        let opener = el("doco:Paragraph", "From: A", "elem-00001", "eml");
        let mut figure = el("doco:Figure", "", "elem-00002", "eml");
        figure.figure = Some("figure-0-1".into());
        let quoted = el("doco:Table", "", "elem-00003", "eml");
        let mut back = el("doco:Paragraph", "A's signature", "elem-00004", "eml");
        back.resumes = Some("elem-00001".into());
        let mut part = el("doco:Table", "", "elem-00005", "eml");
        part.continues = Some("elem-00003".into());
        let mut els = vec![opener, figure, quoted, back, part];
        // The reading's own table continued under its first part, and a
        // reference to an element the reading does not hold.
        let mut read2 = el("doco:Table", "Read 2", "elem-00002", "ocr");
        read2.continues = Some("elem-00001".into());
        let mut read3 = el("doco:Paragraph", "Read 3", "elem-00003", "ocr");
        read3.resumes = Some("elem-00004".into());
        let read = vec![
            el("doco:Table", "Read 1", "elem-00001", "ocr"),
            read2,
            read3,
        ];
        place_after_figures(&mut els, vec![("figure-0-1".into(), read)]);
        let texts: Vec<&str> = els.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "From: A",
                "",
                "Read 1",
                "Read 2",
                "Read 3",
                "",
                "A's signature",
                ""
            ]
        );
        assert_eq!(els[6].resumes.as_deref(), Some("elem-00001"));
        assert_eq!(els[7].continues.as_deref(), Some("elem-00006"));
        // The reading's table goes on in the reading's own first part, not
        // in the document's opener its old id named; and nothing the
        // reading does not hold is named from it.
        assert_eq!(els[3].continues.as_deref(), Some("elem-00003"));
        assert_eq!(els[4].resumes, None);
        assert!(els.iter().all(|e| !e.id.starts_with('\0')));
    }

    #[test]
    fn a_heading_in_a_picture_is_a_paragraph_of_the_document() {
        // A screen's title is no section of the document; a table stays one.
        // Two images of one figure (a group) follow it in order.
        use fluree_doc_model::Element;
        let mut figure = Element::new("doco:Figure", "", "docx", "docx");
        figure.figure = Some("figure-0-1".into());
        let mut els = vec![figure];
        let mut heading = Element::new("doco:SectionTitle", "Account summary", "rust", "ocr");
        heading.level = Some(1);
        let table = Element::new("doco:Table", "a | b", "rust", "ocr");
        let after = Element::new("doco:Paragraph", "Second screen", "rust", "ocr");
        place_after_figures(
            &mut els,
            vec![
                ("figure-0-1".into(), vec![heading, table]),
                ("figure-0-1".into(), vec![after]),
            ],
        );
        let got: Vec<(&str, &str, Option<usize>)> = els
            .iter()
            .map(|e| (e.kind.as_str(), e.text.as_str(), e.level))
            .collect();
        assert_eq!(
            got,
            [
                ("doco:Figure", "", None),
                ("doco:Paragraph", "Account summary", None),
                ("doco:Table", "a | b", None),
                ("doco:Paragraph", "Second screen", None),
            ]
        );
    }

    #[test]
    fn a_phone_photo_is_read_upright() {
        // A 300 × 100 JPEG whose EXIF says "rotate 90° clockwise": the page,
        // and the pixels the engine sees, are 100 × 300.
        let img = image::RgbImage::from_pixel(300, 100, image::Rgb([90, 90, 90]));
        let mut jpeg = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        let rotated = with_exif_orientation(&jpeg, 6);
        let d = decode(&rotated).unwrap();
        assert_eq!((d.pixels.width, d.pixels.height), (100, 300));
        let doc = document(&d);
        assert_eq!((doc.pages[0].width, doc.pages[0].height), (100.0, 300.0));
    }

    #[test]
    fn an_image_is_decoded_in_the_layout_it_holds() {
        let encode = |img: DynamicImage, format| {
            let mut out = Vec::new();
            img.write_to(&mut Cursor::new(&mut out), format).unwrap();
            out
        };
        let grey = image::GrayImage::from_pixel(30, 10, image::Luma([200]));
        let d = decode(&encode(grey.clone().into(), image::ImageFormat::Png)).unwrap();
        assert_eq!((d.pixels.layout, d.pixels.data.len()), (Layout::Luma8, 300));
        let rgb = image::RgbImage::from_pixel(30, 10, image::Rgb([1, 2, 3]));
        let d = decode(&encode(rgb.into(), image::ImageFormat::Png)).unwrap();
        assert_eq!(d.pixels.layout, Layout::Rgb8);
        // Sixteen bits of grey are one byte of grey.
        let deep =
            image::ImageBuffer::<image::Luma<u16>, _>::from_pixel(30, 10, image::Luma([0x8000]));
        let d = decode(&encode(
            DynamicImage::ImageLuma16(deep),
            image::ImageFormat::Png,
        ))
        .unwrap();
        assert_eq!((d.pixels.layout, d.pixels.data[0]), (Layout::Luma8, 0x80));
        // Grey with transparency keeps it, and reads as paper.
        let clear = image::GrayAlphaImage::from_pixel(30, 10, image::LumaA([0, 0]));
        let d = decode(&encode(clear.into(), image::ImageFormat::Png)).unwrap();
        assert_eq!(d.pixels.layout, Layout::Rgba8);
        assert_eq!(d.pixels.to_rgb()[..3], [255, 255, 255]);
        // A grey photo turned upright stays grey.
        let mut jpeg = Vec::new();
        DynamicImage::ImageLuma8(image::GrayImage::from_pixel(300, 100, image::Luma([90])))
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        let d = decode(&with_exif_orientation(&jpeg, 6)).unwrap();
        assert_eq!(
            (d.pixels.width, d.pixels.height, d.pixels.layout),
            (100, 300, Layout::Luma8)
        );
    }

    #[test]
    fn an_image_read_turned_a_quarter_keeps_its_size() {
        // A 200 × 600 scan of a landscape sheet, its three lines running up
        // the image: the page is read turned a quarter, and is still the
        // image as shown.
        let words = [60.0, 100.0, 140.0]
            .into_iter()
            .zip(["Statement", "Account", "Holloway"])
            .map(|(x, text)| OcrWord {
                text: text.into(),
                bbox: [x - 100.0, 290.0, x + 100.0, 310.0],
                angle: Some(90.0),
                conf: Some(0.95),
                ink: None,
            })
            .collect();
        let reading = WordReading {
            coords: Coords::Px,
            width: Some(200.0),
            height: Some(600.0),
            engine: None,
            words,
            rules: Vec::new(),
        };
        let read = elements_from_words(&png(200, 600), reading, &mut Budget::default()).unwrap();
        assert_eq!(read.ocr[0].words, 3, "{:?}", read.ocr);
        assert_eq!((read.size.width, read.size.height), (200.0, 600.0));
        for e in &read.elements {
            let b = e.bbox.as_ref().expect("a box");
            assert!(b.x1 <= 200.0 && b.y1 <= 600.0, "{b:?}");
        }
    }

    #[test]
    fn a_bitonal_image_is_noted() {
        let img = image::GrayImage::from_fn(64, 8, |x, _| {
            image::Luma([if x % 2 == 0 { 0 } else { 255 }])
        });
        let mut tiff = Vec::new();
        DynamicImage::ImageLuma8(img)
            .write_to(&mut Cursor::new(&mut tiff), image::ImageFormat::Tiff)
            .unwrap();
        // Eight bits stored: not one-bit, and one page.
        let d = decode(&tiff).unwrap();
        assert!(!d.bitonal && !d.more_pages);
    }

    #[test]
    fn a_one_bit_png_is_noted() {
        // A PNG of one bit of grey per pixel, as a fax saved to PNG is: the
        // decoder expands it to eight, the header says one.
        let mut png1 = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png1, 16, 2);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::One);
            enc.write_header()
                .unwrap()
                .write_image_data(&[0x0f, 0xf0, 0xf0, 0x0f])
                .unwrap();
        }
        assert!(decode(&png1).unwrap().bitonal);
        assert!(!decode(&png(16, 2)).unwrap().bitonal);
    }

    #[test]
    fn an_image_too_large_to_decode_is_refused_before_it_is() {
        // A PNG whose header states 30,000 × 30,000 pixels: 3.6 GB as RGBA,
        // from a few hundred bytes. Refused on its header.
        let mut bomb = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bomb, 30_000, 30_000);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::One);
            let mut writer = enc.write_header().unwrap();
            {
                let mut w = writer.stream_writer().unwrap();
                let row = vec![0u8; 30_000 / 8];
                for _ in 0..30_000 {
                    std::io::Write::write_all(&mut w, &row).unwrap();
                }
                w.finish().unwrap();
            }
            drop(writer);
        }
        let e = decode(&bomb).unwrap_err();
        assert!(e.contains("30000 × 30000"), "{e}");
        // Its size can still be read, for a model sent the file as it is.
        assert_eq!(upright_size(&bomb).unwrap(), (30_000, 30_000));
    }

    #[test]
    fn the_upright_size_is_read_without_decoding() {
        let img = image::RgbImage::from_pixel(300, 100, image::Rgb([90, 90, 90]));
        let mut jpeg = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        assert_eq!(upright_size(&jpeg).unwrap(), (300, 100));
        assert_eq!(
            upright_size(&with_exif_orientation(&jpeg, 6)).unwrap(),
            (100, 300)
        );
        assert_eq!(
            upright_size(&with_exif_orientation(&jpeg, 3)).unwrap(),
            (300, 100)
        );
        // Turned a quarter and mirrored: still turned.
        for o in [5, 7] {
            assert_eq!(
                upright_size(&with_exif_orientation(&jpeg, o)).unwrap(),
                (100, 300),
                "orientation {o}"
            );
        }
    }

    #[test]
    fn a_bigtiff_chain_is_counted() {
        // A BigTIFF: version 43, 8-byte offsets, two IFDs.
        let mut t = b"II".to_vec();
        t.extend(43u16.to_le_bytes());
        t.extend(8u16.to_le_bytes()); // offset size
        t.extend(0u16.to_le_bytes());
        t.extend(16u64.to_le_bytes()); // first IFD at 16
        t.extend(0u64.to_le_bytes()); // no entries
        t.extend(32u64.to_le_bytes()); // next IFD at 32
        t.extend(0u64.to_le_bytes());
        t.extend(0u64.to_le_bytes());
        assert_eq!(tiff_pages(&t), 2);
        t[24..32].copy_from_slice(&0u64.to_le_bytes());
        assert_eq!(tiff_pages(&t), 1);
        // A directory that points back at itself ends the count.
        t[24..32].copy_from_slice(&16u64.to_le_bytes());
        assert_eq!(tiff_pages(&t), 1);
    }

    /// A BigTIFF of `pages` grey pages, written by the TIFF encoder.
    fn bigtiff(pages: usize) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        let mut enc = tiff::encoder::TiffEncoder::new_big(&mut out).unwrap();
        for _ in 0..pages {
            enc.write_image::<tiff::encoder::colortype::Gray8>(40, 20, &[120u8; 800])
                .unwrap();
        }
        out.into_inner()
    }

    #[test]
    fn a_bigtiff_is_read() {
        let t = bigtiff(3);
        let d = decode(&t).unwrap();
        assert_eq!((d.pixels.width, d.pixels.height), (40, 20));
        assert!(d.more_pages);
        assert_eq!(header(&t).unwrap().pages, 3);
        assert_eq!(
            fluree_doc_pdf::image::Format::sniff(&t),
            Some(fluree_doc_pdf::image::Format::Tiff)
        );
    }

    #[test]
    fn a_jpeg_cut_short_is_marked_truncated() {
        let img = image::RgbImage::from_fn(200, 200, |x, y| image::Rgb([(x ^ y) as u8, 90, 90]));
        let mut jpeg = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        assert!(!decode(&jpeg).unwrap().truncated);
        let mut padded = jpeg.clone();
        padded.extend([0u8; 16]);
        assert!(!decode(&padded).unwrap().truncated, "padding is not a cut");
        // The decoder fills in what is missing without a word.
        let half = &jpeg[..jpeg.len() * 2 / 3];
        assert!(decode(half).unwrap().truncated);
        // Data after the image (a phone's trailer, a motion photo's video)
        // is no truncation, even when it holds marker-like bytes.
        let mut trailer = jpeg.clone();
        trailer.extend(b"\xff\xd8 vendor trailer \xff\xda\x00\x02 more");
        assert!(!decode(&trailer).unwrap().truncated);
    }

    #[test]
    fn only_what_fits_is_decoded() {
        assert!(decodable(1000, 1000, 4_000_000).is_ok());
        assert!(decodable(20_000, 20_000, 4).is_err(), "too many pixels");
        let e = decodable(100_000, 1, 100_000).unwrap_err();
        assert!(e.contains("longer than"), "{e}");
        assert!(decodable(MAX_SIDE, 1, 4).is_ok());
        // Within the pixels, too many bytes: floating-point RGBA.
        let e = decodable(10_000, 10_000, 1_600_000_000).unwrap_err();
        assert!(e.contains("16 bytes each"), "{e}");
        // 8-bit RGBA at the cap is decoded; 16-bit RGBA is, up to 64 Mi
        // pixels.
        assert!(decodable(11_313, 11_313, 11_313 * 11_313 * 4).is_ok());
        let e = decodable(11_313, 11_313, 11_313 * 11_313 * 8).unwrap_err();
        assert!(e.contains("8 bytes each"), "{e}");
        assert!(decodable(8192, 8192, 8192 * 8192 * 8).is_ok());
    }

    /// [`png`]'s picture, stored as `format`.
    fn stored_as(format: image::ImageFormat, w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::load_from_memory(&png(w, h))
            .unwrap()
            .write_to(&mut Cursor::new(&mut out), format)
            .unwrap();
        out
    }

    #[test]
    fn a_gif_a_bmp_and_a_webp_read_as_a_png_does() {
        use image::ImageFormat::{Bmp, Gif, WebP};
        let shown = decode(&png(600, 400)).unwrap().pixels.to_rgb();
        for format in [Gif, Bmp, WebP] {
            let bytes = stored_as(format, 600, 400);
            assert_eq!(upright_size(&bytes), Ok((600, 400)), "{format:?}");
            let image = decode(&bytes).unwrap();
            assert!(!image.more_pages && !image.truncated && !image.bitonal);
            assert_eq!(image.pixels.to_rgb(), shown, "{format:?}");
            assert!(!elements(&bytes, &TwoLines).unwrap().elements.is_empty());
        }
    }

    /// A 32-bit bitmap of `width` by `height`, its header a V5 one that
    /// names an alpha mask, each pixel `bgra`.
    fn bitmap_v5(width: u32, height: u32, bgra: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| bgra(x, y))
            .collect();
        let mut header = Vec::new();
        header.extend(124u32.to_le_bytes());
        header.extend(width.to_le_bytes());
        header.extend(height.to_le_bytes());
        header.extend([1, 0, 32, 0]);
        header.extend(3u32.to_le_bytes()); // BI_BITFIELDS
        header.extend((pixels.len() as u32).to_le_bytes());
        header.extend([0; 16]);
        for mask in [0xFF_0000u32, 0xFF00, 0xFF, 0xFF00_0000] {
            header.extend(mask.to_le_bytes());
        }
        header.extend(b"BGRs");
        header.resize(124, 0);
        let mut bmp = b"BM".to_vec();
        bmp.extend((14 + 124 + pixels.len() as u32).to_le_bytes());
        bmp.extend([0; 4]);
        bmp.extend((14u32 + 124).to_le_bytes());
        bmp.extend(header);
        bmp.extend(pixels);
        bmp
    }

    #[test]
    fn a_bitmap_whose_alpha_is_unset_is_read_opaque() {
        // Black bars on white, the fourth byte of each pixel left zero.
        let bar = |x: u32, _| {
            if (10..30).contains(&x) {
                [0, 0, 0, 0]
            } else {
                [255, 255, 255, 0]
            }
        };
        let image = decode(&bitmap_v5(60, 40, bar)).unwrap();
        assert_eq!(image.pixels.layout, Layout::Rgb8);
        let rgb = image.pixels.to_rgb();
        assert_eq!(&rgb[..3], [255, 255, 255]);
        assert_eq!(&rgb[3 * 15..3 * 16], [0, 0, 0]);
        // Alpha set anywhere is the picture's own, and kept.
        let some = |x: u32, y: u32| {
            if (x, y) == (0, 0) {
                [0, 0, 0, 255]
            } else {
                bar(x, y)
            }
        };
        assert_eq!(
            decode(&bitmap_v5(60, 40, some)).unwrap().pixels.layout,
            Layout::Rgba8
        );
    }

    #[test]
    fn an_image_cut_short_is_refused_or_read_never_a_panic() {
        use image::ImageFormat::{Bmp, Gif, WebP};
        for format in [Gif, Bmp, WebP] {
            let bytes = stored_as(format, 48, 32);
            for end in 0..bytes.len() {
                let _ = header(&bytes[..end]);
                let _ = decode(&bytes[..end]);
            }
            assert!(decode(&bytes[..bytes.len() / 2]).is_err(), "{format:?}");
        }
    }

    #[test]
    fn other_formats_are_not_read() {
        // Whatever decoders the build links: a QOI, an icon, a drawing.
        for bytes in [
            &b"qoif\0\0\0\x01\0\0\0\x01\x03\0\0\0\0\0\0\0"[..],
            &[
                0, 0, 1, 0, 1, 0, 16, 16, 0, 0, 1, 0, 32, 0, 0, 0, 0, 0, 22, 0,
            ],
            b"not an image, but words",
        ] {
            let e = decode(bytes).unwrap_err();
            assert!(e.contains("not a PNG, JPEG, TIFF, GIF, BMP or WebP"), "{e}");
            assert!(upright_size(bytes).is_err());
        }
    }

    /// A GIF of a `screen` holding frames each of a size and of one colour
    /// of the palette (black, white, red).
    fn gif(screen: (u16, u16), frames: &[((u16, u16), u8)]) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend(screen.0.to_le_bytes());
        out.extend(screen.1.to_le_bytes());
        // A palette of four colours, then no background and no ratio.
        out.extend([0x81, 0, 0]);
        out.extend([0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0, 0]);
        for &((w, h), colour) in frames {
            out.extend([0x2C, 0, 0, 0, 0]);
            out.extend(w.to_le_bytes());
            out.extend(h.to_le_bytes());
            // Codes of three bits, the table cleared before each pixel so
            // that they never grow.
            out.extend([0, 2]);
            let mut codes = Vec::new();
            for _ in 0..usize::from(w) * usize::from(h) {
                codes.extend([4, colour]);
            }
            codes.push(5);
            let mut packed = Vec::new();
            let (mut bits, mut n) = (0u32, 0);
            for c in codes {
                bits |= u32::from(c) << n;
                n += 3;
                while n >= 8 {
                    packed.push(bits as u8);
                    bits >>= 8;
                    n -= 8;
                }
            }
            packed.push(bits as u8);
            for block in packed.chunks(255) {
                out.push(block.len() as u8);
                out.extend(block);
            }
            out.push(0);
        }
        out.push(0x3B);
        out
    }

    #[test]
    fn the_first_frame_of_an_animated_gif_is_read() {
        let bytes = gif((4, 3), &[((4, 3), 2), ((4, 3), 0)]);
        assert_eq!(header(&bytes).unwrap().pages, 1, "frames are not pages");
        let image = decode(&bytes).unwrap();
        assert!(image.more_pages);
        assert_eq!(image.pixels.to_rgb(), [255, 0, 0].repeat(12));
        assert!(!decode(&gif((4, 3), &[((4, 3), 2)])).unwrap().more_pages);
        // Cut anywhere, the walk ends within the file.
        for n in 0..bytes.len() {
            is_animated_gif(&bytes[..n]);
        }
    }

    #[test]
    fn a_gif_frame_larger_than_its_screen_is_refused() {
        // Only the screen's size is stated to a caller, who charges the
        // image by it.
        let frame = gif((2, 2), &[((8, 8), 1)]);
        assert_eq!(upright_size(&frame), Ok((2, 2)));
        assert!(decode(&frame).is_err());
        // One that covers part of it leaves the rest see-through: paper.
        let part = decode(&gif((4, 1), &[((2, 1), 0)])).unwrap();
        assert_eq!(part.pixels.to_rgb(), [[0; 6], [255; 6]].concat());
    }

    /// A WebP of one `chunk`, after an extended header stating `flags` and
    /// a canvas `w` × `h`.
    fn webp(flags: u8, (w, h): (u32, u32), chunk: &[u8]) -> Vec<u8> {
        let mut x = b"WEBPVP8X".to_vec();
        x.extend(10u32.to_le_bytes());
        x.extend([flags, 0, 0, 0]);
        x.extend(&(w - 1).to_le_bytes()[..3]);
        x.extend(&(h - 1).to_le_bytes()[..3]);
        x.extend(chunk);
        let mut out = b"RIFF".to_vec();
        out.extend((x.len() as u32).to_le_bytes());
        out.extend(x);
        out
    }

    #[test]
    fn a_webp_frame_not_of_its_canvas_size_is_refused_before_it_is_decoded() {
        // A lossy frame stating 16,383 × 16,383 pixels on a canvas of one.
        let mut vp8 = b"VP8 ".to_vec();
        vp8.extend(10u32.to_le_bytes());
        vp8.extend([0x10, 0, 0, 0x9D, 0x01, 0x2A, 0xFF, 0x3F, 0xFF, 0x3F]);
        let e = decode(&webp(0, (1, 1), &vp8)).unwrap_err();
        assert!(e.contains("not of the size its header states"), "{e}");
        // After a chunk of an odd length, padded to an even one.
        let after = [b"ICCP\x01\0\0\0\0\0".as_slice(), &vp8].concat();
        let e = decode(&webp(0, (1, 1), &after)).unwrap_err();
        assert!(e.contains("not of the size its header states"), "{e}");
    }

    #[test]
    fn an_animated_webp_is_refused() {
        let e = decode(&webp(2, (8, 8), b"ANIM\x06\0\0\0\0\0\0\0\0\0")).unwrap_err();
        assert!(e.contains("animated WebP"), "{e}");
    }

    #[test]
    fn a_webp_is_charged_what_its_decoder_holds_beside_the_image() {
        // An opaque lossless WebP is decoded as RGBA beside its RGB output:
        // seven bytes a pixel. With transparency, eight.
        let (w, h) = (1_000, 1_000);
        let px = u64::from(w) * u64::from(h);
        assert_eq!(held_to_decode(Format::WebP, (w, h), 3 * px), 7 * px);
        assert_eq!(held_to_decode(Format::WebP, (w, h), 4 * px), 8 * px);
        assert_eq!(held_to_decode(Format::Png, (w, h), 3 * px), 3 * px);
        // An opaque one just past the bytes at seven a pixel, within them at
        // six, is refused.
        let side = 9_000u32;
        let px = u64::from(side) * u64::from(side);
        assert!(6 * px <= MAX_DECODED_BYTES && 7 * px > MAX_DECODED_BYTES);
        let e = decodable(
            side,
            side,
            held_to_decode(Format::WebP, (side, side), 3 * px),
        );
        assert!(e.is_err_and(|e| e.contains("too large to decode")));
    }

    #[test]
    fn a_small_file_stating_a_huge_image_is_refused() {
        // A GIF, a BMP and a WebP of a few bytes: within the longest side,
        // past the pixels, or the bytes, that may be decoded.
        let mut bmp = b"BM".to_vec();
        bmp.extend([0; 8]);
        bmp.extend(54u32.to_le_bytes());
        bmp.extend(40u32.to_le_bytes());
        bmp.extend(40_000i32.to_le_bytes());
        bmp.extend(40_000i32.to_le_bytes());
        bmp.extend([1, 0, 24, 0]);
        bmp.extend([0; 24]);
        // Lossless, 10,000 × 10,000 pixels.
        let mut vp8l = b"VP8L".to_vec();
        vp8l.extend(6u32.to_le_bytes());
        vp8l.push(0x2F);
        vp8l.extend((9_999u32 | 9_999 << 14).to_le_bytes());
        vp8l.push(0);
        for (bytes, why) in [
            (gif((40_000, 40_000), &[((1, 1), 0)]), "more than the"),
            (bmp, "more than the"),
            (webp(0, (10_000, 10_000), &vp8l), "too large to decode"),
        ] {
            assert!(header(&bytes).is_ok());
            let e = decode(&bytes).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
    }

    #[test]
    fn a_long_tiff_chain_is_counted_up_to_its_cap() {
        // Empty directories chained one after the other, past the cap.
        let n = max_tiff_pages() + 50;
        let mut t = b"II*\0".to_vec();
        t.extend(8u32.to_le_bytes());
        for k in 0..n {
            let next = if k + 1 < n { 8 + 6 * (k as u32 + 1) } else { 0 };
            t.extend(0u16.to_le_bytes());
            t.extend(next.to_le_bytes());
        }
        assert_eq!(tiff_pages(&t), fluree_doc_model::budget::MAX_PAGES + 1);
        // Under a lower page limit, to one past it.
        let mut l = fluree_doc_model::budget::Limits::default();
        l.pages = 7;
        assert_eq!(
            fluree_doc_model::budget::limited_to(l, || tiff_pages(&t)),
            8
        );
    }

    #[test]
    fn a_tiff_chain_is_counted() {
        // Two IFDs, the first pointing to the second: built by hand.
        let mut t = b"II*\0".to_vec();
        t.extend(8u32.to_le_bytes()); // first IFD at 8
        t.extend(0u16.to_le_bytes()); // no entries
        t.extend(14u32.to_le_bytes()); // next IFD at 14
        t.extend(0u16.to_le_bytes());
        t.extend(0u32.to_le_bytes());
        assert_eq!(tiff_pages(&t), 2);
        t[10..14].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(tiff_pages(&t), 1);
        assert_eq!(tiff_pages(b"not a tiff"), 0);
    }

    /// A PNG of one grey pixel claiming `(width, height)`, and with an
    /// `iCCP` chunk holding `profile` zero bytes when given.
    fn png_claiming(width: u32, height: u32, profile: Option<usize>) -> Vec<u8> {
        fn crc(bytes: &[u8]) -> u32 {
            let mut c = 0xffff_ffffu32;
            for &b in bytes {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 == 1 {
                        0xedb8_8320 ^ (c >> 1)
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend((data.len() as u32).to_be_bytes());
            let body = [kind, data].concat();
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let ihdr = [width.to_be_bytes(), height.to_be_bytes()].concat();
        chunk(&mut out, b"IHDR", &[&ihdr[..], &[8, 0, 0, 0, 0]].concat());
        if let Some(n) = profile {
            chunk(
                &mut out,
                b"iCCP",
                &[b"p\0\0".as_slice(), &zlib_zeros(n)].concat(),
            );
        }
        // One row: filter byte 0, one grey pixel, as a stored zlib block.
        chunk(
            &mut out,
            b"IDAT",
            &[0x78, 0x01, 1, 2, 0, 0xfd, 0xff, 0, 128, 0, 0x81, 0, 0x81],
        );
        chunk(&mut out, b"IEND", &[]);
        out
    }

    /// A zlib stream of `n` zero bytes, `n - 1` a multiple of 258: one
    /// literal zero, then matches of 258 a distance of 1 back, in a block
    /// of the fixed codes, a few bytes per 64 KiB.
    fn zlib_zeros(n: usize) -> Vec<u8> {
        assert_eq!((n - 1) % 258, 0);
        let mut bits: Vec<bool> = Vec::new();
        let mut put = |code: u32, len: u32, msb_first: bool| {
            for i in 0..len {
                let bit = if msb_first { len - 1 - i } else { i };
                bits.push(code >> bit & 1 == 1);
            }
        };
        put(1, 1, false); // final block
        put(1, 2, false); // fixed codes
        put(0x30, 8, true); // literal 0
        for _ in 0..(n - 1) / 258 {
            put(0b1100_0101, 8, true); // length 258
            put(0, 5, true); // distance 1
        }
        put(0, 7, true); // end of block
        let mut out = vec![0x78, 0x01];
        for byte in bits.chunks(8) {
            out.push(byte.iter().enumerate().map(|(i, &b)| (b as u8) << i).sum());
        }
        let b = (n % 65521) as u32;
        out.extend(((b << 16) | 1).to_be_bytes());
        out
    }

    #[test]
    fn a_png_colour_profile_is_inflated_within_a_budget() {
        // The fixture is a real PNG: one pixel reads.
        let one = decode(&png_claiming(1, 1, None)).unwrap();
        assert_eq!((one.pixels.width, one.pixels.layout), (1, Layout::Luma8));
        // A profile of 33 MB from a file of a quarter of that, past the
        // chunk budget: dropped as the header is read, the image read on,
        // whether its size alone is asked for or its pixels.
        let bomb = png_claiming(1, 1, Some(258 * 130_000 + 1));
        assert!(bomb.len() < 250_000, "33 MB from a small file");
        let profile = |b: &[u8]| {
            let (mut d, _) = decoder(b, false).unwrap();
            d.icc_profile().unwrap().map(|p| p.len())
        };
        assert_eq!(profile(&bomb), None);
        assert_eq!(header(&bomb).unwrap().width, 1);
        assert!(decode(&bomb).is_ok());
        // A profile of a normal size is kept.
        assert_eq!(profile(&png_claiming(1, 1, Some(258 * 4 + 1))), Some(1033));
        // A header claiming more than may be decoded is refused before any
        // pixel is allocated; its size can still be read.
        let big = png_claiming(20_000, 20_000, None);
        assert!(decode(&big).unwrap_err().contains("more than"));
        assert_eq!(upright_size(&big).unwrap(), (20_000, 20_000));
        assert!(decode(&png_claiming(100_000, 1, None)).is_err());
    }

    /// `jpeg` with an APP1 EXIF segment carrying `orientation`, right after
    /// the SOI marker.
    fn with_exif_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
        let mut tiff = b"MM\0*".to_vec();
        tiff.extend(8u32.to_be_bytes());
        tiff.extend(1u16.to_be_bytes()); // one entry
        tiff.extend(0x0112u16.to_be_bytes()); // Orientation
        tiff.extend(3u16.to_be_bytes()); // SHORT
        tiff.extend(1u32.to_be_bytes()); // count
        tiff.extend(orientation.to_be_bytes());
        tiff.extend([0, 0]);
        tiff.extend(0u32.to_be_bytes()); // no next IFD
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend(tiff);
        let mut out = jpeg[..2].to_vec();
        out.extend([0xFF, 0xE1]);
        out.extend(((app1.len() + 2) as u16).to_be_bytes());
        out.extend(app1);
        out.extend(&jpeg[2..]);
        out
    }
}
