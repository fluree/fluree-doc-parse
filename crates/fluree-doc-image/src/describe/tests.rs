use super::*;
use fluree_doc_model::{MediaSource, MIN_LONG_SIDE_PX};
use std::io::Cursor;

/// `w × h` RGB pixels of a photograph, as far as the probe and an encoder
/// can tell: smooth gradients under fine noise, no ground of one colour.
fn photo(w: u32, h: u32) -> Pixels {
    let mut seed = 0x2545_f491_u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed % 48) as u8
    };
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let r = (x * 200 / w) as u8 + noise();
            let g = (y * 200 / h) as u8 + noise();
            let b = ((x + y) * 200 / (w + h)) as u8 + noise();
            data.extend([r, g, b]);
        }
    }
    Pixels::new(w, h, Layout::Rgb8, data).unwrap()
}

/// `w × h` grey pixels of lines of text on paper, as the probe takes them.
fn page_of_text(w: u32, h: u32) -> Pixels {
    let data = (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                let ink = (12..24).contains(&(y % 40)) && x % 10 < 6 && x < w * 3 / 4;
                if ink {
                    40
                } else {
                    230
                }
            })
        })
        .collect();
    Pixels::new(w, h, Layout::Luma8, data).unwrap()
}

/// `pixels` encoded as `format`.
fn file(pixels: Pixels, format: image::ImageFormat) -> Vec<u8> {
    let img = match pixels.layout {
        Layout::Rgb8 => DynamicImage::ImageRgb8(
            ImageBuffer::from_raw(pixels.width, pixels.height, pixels.data).unwrap(),
        ),
        Layout::Luma8 => DynamicImage::ImageLuma8(
            ImageBuffer::from_raw(pixels.width, pixels.height, pixels.data).unwrap(),
        ),
        Layout::Rgba8 => DynamicImage::ImageRgba8(
            ImageBuffer::from_raw(pixels.width, pixels.height, pixels.data).unwrap(),
        ),
    };
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), format).unwrap();
    out
}

#[test]
fn an_image_is_shrunk_to_the_cap_on_its_long_side_and_never_enlarged() {
    assert_eq!(sent_size(4000, 3000), (768, 576));
    assert_eq!(sent_size(3000, 4000), (576, 768));
    assert_eq!(sent_size(1920, 1080), (768, 432));
    assert_eq!(sent_size(768, 768), (768, 768));
    assert_eq!(sent_size(500, 400), (500, 400));
    // A strip keeps a pixel on its short side.
    assert_eq!(sent_size(10_000, 1), (768, 1));
    let sent = prepare(photo(2000, 1500)).unwrap();
    assert_eq!((sent.width, sent.height), (768, 576));
    let sent = prepare(photo(600, 450)).unwrap();
    assert_eq!((sent.width, sent.height), (600, 450));
}

#[test]
fn a_photograph_is_sent_as_a_jpeg_and_a_flat_drawing_as_what_is_smaller() {
    let sent = prepare(photo(1200, 900)).unwrap();
    assert_eq!(sent.mime, "image/jpeg");
    assert!(sent.bytes.starts_with(&[0xFF, 0xD8]));
    // Four flat bands of colour: a PNG of them is a few hundred bytes, the
    // JPEG thousands.
    let (w, h) = (800, 600);
    let data = (0..h)
        .flat_map(|y| (0..w).flat_map(move |_| [(y / 150 * 60) as u8, 90, 200]))
        .collect();
    let bands = Pixels::new(w, h, Layout::Rgb8, data).unwrap();
    let sent = prepare(bands).unwrap();
    assert_eq!(sent.mime, "image/png");
    assert!(sent.bytes.starts_with(b"\x89PNG"));
}

#[test]
fn an_image_with_transparency_is_sent_as_a_png_and_an_opaque_one_need_not_be() {
    let p = photo(900, 700);
    let rgba = |alpha: u8| {
        let data = p
            .data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], alpha])
            .collect();
        Pixels::new(p.width, p.height, Layout::Rgba8, data).unwrap()
    };
    let mut clear = rgba(255);
    clear.data[3] = 0;
    assert_eq!(prepare(clear).unwrap().mime, "image/png");
    assert_eq!(prepare(rgba(255)).unwrap().mime, "image/jpeg");
}

#[test]
fn an_image_under_the_floor_or_taken_for_text_is_not_sent() {
    assert_eq!(
        prepare(photo(300, 200)),
        Err(Declined::Small {
            width: 300,
            height: 200
        })
    );
    assert_eq!(
        prepare(photo(MIN_LONG_SIDE_PX, 40)),
        Err(Declined::Small {
            width: MIN_LONG_SIDE_PX,
            height: 40
        })
    );
    assert!(matches!(
        prepare(page_of_text(1200, 1600)),
        Err(Declined::TextForOcr(TextEvidence::LineProbe { .. }))
    ));
    // A drawing whose text the layer holds is not probed.
    assert!(prepare_drawing(page_of_text(1200, 1600)).is_ok());
    assert!(matches!(
        prepare_drawing(page_of_text(100, 100)),
        Err(Declined::Small { .. })
    ));
}

#[test]
fn an_encoded_image_is_measured_before_it_is_decoded() {
    let png = file(photo(1000, 800), image::ImageFormat::Png);
    let sent = prepare_encoded(&png).unwrap();
    assert_eq!((sent.width, sent.height), (768, 614));
    // A strip a pixel high is under the floor, whatever its length.
    let strip = file(photo(10_000, 1), image::ImageFormat::Png);
    assert!(matches!(
        prepare_encoded(&strip),
        Err(Declined::Small {
            width: 10_000,
            height: 1
        })
    ));
    // A JPEG cut short decodes with part of it blank: not sent.
    let jpeg = file(photo(1000, 800), image::ImageFormat::Jpeg);
    let cut = &jpeg[..jpeg.len() / 2];
    assert!(matches!(prepare_encoded(cut), Err(Declined::Unreadable(_))));
    // Not an image this crate decodes.
    assert!(matches!(
        prepare_encoded(b"GIF89a\x10\x00\x10\x00\x00\x00\x00;"),
        Err(Declined::Unreadable(_))
    ));
    assert!(matches!(prepare_encoded(b""), Err(Declined::Unreadable(_))));
}

#[test]
fn an_image_stating_more_pixels_than_may_be_decoded_is_refused_before_it_is() {
    // A PNG header stating 60,000 × 60,000, its IHDR's checksum made
    // good, and no pixels.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = b"IHDR".to_vec();
    ihdr.extend(60_000u32.to_be_bytes());
    ihdr.extend(60_000u32.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    png.extend(13u32.to_be_bytes());
    png.extend(&ihdr);
    png.extend(crc32(&ihdr).to_be_bytes());
    // An IDAT, which the decoder reads to before it states a size.
    let idat = b"IDATx\x9c\x03\x00\x00\x00\x00\x01";
    png.extend(8u32.to_be_bytes());
    png.extend(idat);
    png.extend(crc32(idat).to_be_bytes());
    png.extend(0u32.to_be_bytes());
    png.extend(b"IEND");
    png.extend(crc32(b"IEND").to_be_bytes());
    let got = prepare_encoded(&png);
    assert!(
        matches!(&got, Err(Declined::Unreadable(e)) if e.contains("may be decoded")),
        "{got:?}"
    );
}

/// The CRC-32 a PNG chunk carries.
fn crc32(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

#[test]
fn the_prompt_names_the_language_asked_for_and_otherwise_english() {
    let p = prompt(Some("fr"));
    assert!(p.contains("Write in this language: fr."));
    assert!(p.contains(NOTHING));
    assert!(p.contains("Do not list its labels"));
    let p = prompt(None);
    assert!(p.contains("Write in English."), "{p}");
    assert!(!p.contains("the language of the text"), "{p}");
    assert_eq!(prompt(Some("  ")), p);
}

#[test]
fn an_answer_is_kept_as_one_paragraph_and_an_empty_or_refused_one_is_dropped() {
    assert_eq!(
        kept(Some("  A bar chart of sales\nby region,\n\n rising.  ")),
        Ok("A bar chart of sales by region, rising.".into())
    );
    assert_eq!(kept(None), Err("empty"));
    assert_eq!(kept(Some(" \n ")), Err("empty"));
    assert_eq!(kept(Some("NONE")), Err("empty"));
    assert_eq!(kept(Some("None.")), Err("empty"));
    assert_eq!(
        kept(Some("I'm sorry, I can't help with that.")),
        Err("refused")
    );
    assert_eq!(kept(Some("I cannot describe this image.")), Err("refused"));
    assert_eq!(kept(Some("I\u{2019}m unable to see it.")), Err("refused"));
    let long = "A photograph of a harbour. ".repeat(80);
    assert_eq!(kept(Some(&long)), Err("invalid"));
    // A character no format writes is taken out.
    assert_eq!(kept(Some("A logo\u{7}.")), Ok("A logo.".into()));
}

fn request(figures: &[&str], image: &str) -> Request {
    Request {
        figures: figures.iter().map(|f| f.to_string()).collect(),
        image: image.into(),
        page: None,
        sent: prepare(photo(800, 600)).unwrap(),
        prompt: prompt(None),
    }
}

#[test]
fn an_answer_kept_is_a_description_after_each_figure_and_every_answer_a_reading() {
    let requests = vec![
        request(&["figure-0-1", "figure-0-4"], "m1"),
        request(&["figure-0-2"], "m2"),
        request(&["figure-0-3"], "m3"),
    ];
    let answers = vec![
        Ok(Some("A company logo, a red circle.".into())),
        Ok(Some("NONE".into())),
        Err("quota exceeded".into()),
    ];
    let d = settle(requests, answers, Some("a-model".into()));
    let described: Vec<(&str, Option<&str>)> = d
        .elements
        .iter()
        .map(|e| (e.text.as_str(), e.describes.as_deref().map(String::as_str)))
        .collect();
    assert_eq!(
        described,
        [
            ("A company logo, a red circle.", Some("figure-0-1")),
            ("A company logo, a red circle.", Some("figure-0-4")),
        ]
    );
    assert!(d
        .elements
        .iter()
        .all(|e| e.kind == DESCRIPTION && e.provenance == "vlm" && e.evidence == "model"));
    assert_eq!(d.readings.len(), 3);
    let r = &d.readings[0];
    assert_eq!(r.figure.as_deref(), Some("figure-0-1"));
    assert_eq!(r.image.as_deref(), Some("m1"));
    assert_eq!(r.model.as_deref(), Some("a-model"));
    assert_eq!(r.prompt, PROMPT_NAME);
    assert_eq!(r.sent.mime, "image/jpeg");
    assert_eq!((r.sent.width, r.sent.height), (Some(768), Some(576)));
    assert_eq!(r.dropped, None);
    assert_eq!(d.readings[1].dropped.as_deref(), Some("empty"));
    assert_eq!(d.readings[2].dropped.as_deref(), Some("failed"));
    assert_eq!(
        d.dropped,
        [
            ("m2".to_string(), "empty".to_string()),
            ("m3".to_string(), "failed: quota exceeded".to_string()),
        ]
    );
}

/// A model that answers what it is told to, counting the calls.
struct Fake {
    answer: fn(&Image) -> Answer,
    calls: std::sync::atomic::AtomicUsize,
}

impl Describer for Fake {
    fn model(&self) -> Option<String> {
        Some("fake".into())
    }
    fn describe(&self, image: &Image, prompt: &str) -> Answer {
        assert!(prompt.starts_with("Describe this image"));
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        (self.answer)(image)
    }
}

#[test]
fn a_describer_is_sent_each_request_once() {
    let fake = Fake {
        answer: |i| Ok(Some(format!("A photograph, {} pixels wide.", i.width))),
        calls: Default::default(),
    };
    let d = describe_with(
        vec![request(&["figure-0-1"], "m1"), request(&[], "p0_full")],
        &fake,
    );
    assert_eq!(fake.calls.into_inner(), 2);
    assert_eq!(d.elements.len(), 2);
    assert_eq!(d.elements[1].describes, None);
    assert_eq!(d.readings[1].model.as_deref(), Some("fake"));
}

fn el(kind: &str, text: &str, page: usize, figure: Option<&str>) -> Element {
    Element {
        id: format!("elem-{text}"),
        page,
        figure: figure.map(str::to_string),
        ..Element::new(kind, text, "rust", "layout")
    }
}

#[test]
fn a_description_is_placed_after_the_last_element_of_its_figure() {
    let mut els = vec![
        el("doco:Paragraph", "before", 0, None),
        el("doco:Figure", "Sales", 0, Some("figure-0-1")),
        el("doco:Figure", "40%", 0, Some("figure-0-1")),
        el("doco:Paragraph", "after", 0, None),
        el("doco:Paragraph", "next page", 1, None),
    ];
    let d = |text: &str, figure: Option<&str>, page: usize| Element {
        page,
        ..Element::description(text, figure.map(str::to_string), "vlm")
    };
    place(
        &mut els,
        vec![
            d("A bar chart.", Some("figure-0-1"), 0),
            d("A photograph.", None, 0),
            d("A figure no element draws.", Some("figure-1-9"), 1),
        ],
    );
    let got: Vec<(&str, &str)> = els
        .iter()
        .map(|e| (e.id.as_str(), e.text.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("elem-before", "before"),
            ("elem-Sales", "Sales"),
            ("elem-40%", "40%"),
            ("desc-00001", "A bar chart."),
            ("elem-after", "after"),
            ("desc-00002", "A photograph."),
            ("elem-next page", "next page"),
            ("desc-00003", "A figure no element draws."),
        ]
    );
}

#[test]
fn a_description_read_with_a_pictures_text_stays_a_description_after_it() {
    let mut els = vec![el("doco:Figure", "", 0, Some("figure-0-1"))];
    let read = vec![
        el("doco:SectionTitle", "Screen title", 0, None),
        Element::description("A screenshot of a form.", Some("figure-0-1".into()), "vlm"),
    ];
    crate::place_after_figures(&mut els, vec![("figure-0-1".into(), read)]);
    let kinds: Vec<&str> = els.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["doco:Figure", "doco:Paragraph", DESCRIPTION]);
    assert_eq!(
        els[2].describes.as_deref().map(String::as_str),
        Some("figure-0-1")
    );
}

/// Media drawing the parts named, each part's figure `figure-0-<i+1>`.
fn media(parts: &[&str]) -> Vec<Media> {
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| Media {
            figure: format!("figure-0-{}", i + 1),
            source: MediaSource::Part(p.to_string()),
            index: 0,
        })
        .collect()
}

#[test]
fn each_picture_is_sent_once_and_those_past_the_allowance_are_not() {
    let big = file(photo(1600, 1200), image::ImageFormat::Jpeg);
    let small = file(photo(120, 90), image::ImageFormat::Png);
    let text = file(page_of_text(1000, 800), image::ImageFormat::Png);
    let reads = std::cell::Cell::new(0);
    let mut bytes = |part: &str| -> Result<Vec<u8>, String> {
        reads.set(reads.get() + 1);
        match part {
            "logo.jpg" | "other.jpg" => Ok(big.clone()),
            "icon.png" => Ok(small.clone()),
            "scan.png" => Ok(text.clone()),
            "drawing.emf" => Ok(b"\x01\x00\x00\x00 an EMF record".to_vec()),
            _ => Err("no such part".into()),
        }
    };
    let options = Options {
        language: Some("de".into()),
        allowance: Allowance {
            images: 1,
            bytes: 32 << 20,
        },
    };
    let got = picture_requests(
        media(&[
            "icon.png",
            "scan.png",
            "drawing.emf",
            "logo.jpg",
            "logo.jpg",
            "other.jpg",
        ]),
        &mut bytes,
        &Default::default(),
        &options,
    );
    assert_eq!(got.requests.len(), 1);
    let r = &got.requests[0];
    assert_eq!(r.figures, ["figure-0-4", "figure-0-5"]);
    assert_eq!(r.image, "m4");
    assert!(r.prompt.contains("Write in this language: de."));
    let declined: Vec<(&str, &Declined)> =
        got.declined.iter().map(|(n, d)| (n.as_str(), d)).collect();
    assert!(matches!(declined[0], ("m1", Declined::Small { .. })));
    assert!(matches!(
        declined[1],
        ("m2", Declined::TextForOcr(TextEvidence::LineProbe { .. }))
    ));
    assert!(matches!(declined[2], ("m3", Declined::Unsupported(_))));
    // Past the one image the document may send, the last is not read.
    assert_eq!(declined[3], ("m6", &Declined::PastAllowance));
    assert_eq!(reads.get(), 4);
}

#[test]
fn an_image_read_on_its_own_is_one_request_for_the_whole_document() {
    let png = file(photo(900, 900), image::ImageFormat::Png);
    let r = image_request(sendable_encoded(&png).unwrap(), None, &Options::default()).unwrap();
    assert!(r.figures.is_empty());
    assert_eq!((r.image.as_str(), r.page), ("p0_full", Some(0)));
    let text = file(page_of_text(1000, 800), image::ImageFormat::Png);
    assert!(matches!(
        image_request(sendable_encoded(&text).unwrap(), None, &Options::default()),
        Err(Declined::TextForOcr(TextEvidence::LineProbe { .. }))
    ));
}

#[test]
fn a_sparse_screen_of_text_is_declined_and_a_chart_without_lines_of_text_is_sent() {
    // A 1,920 × 1,080 screen, light, with four lines of 14-pixel text at
    // its top: shrunk to 768 wide, its lines are 5 or 6 pixels high, and
    // still lines.
    let (w, h) = (1920u32, 1080u32);
    let data = (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                let line = (40..200).contains(&y) && (y - 40) % 40 < 14;
                if line && x > 60 && x < 1400 && x % 11 < 6 && x % 97 > 8 {
                    30
                } else {
                    245
                }
            })
        })
        .collect();
    let screen = Pixels::new(w, h, Layout::Luma8, data).unwrap();
    assert!(matches!(prepare(screen), Err(Declined::TextForOcr(_))));
    // Six bars on white over an axis: dark marks on a light ground, which
    // OCR's rule takes for text and a description is for.
    let (w, h) = (2400u32, 1600u32);
    let data = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let bar = x.saturating_sub(200) / 350;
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
    let chart = Pixels::new(w, h, Layout::Rgb8, data).unwrap();
    assert!(fluree_doc_vision::texty::pixels_look_like_text(&chart));
    let sent = prepare(chart).unwrap();
    assert_eq!(
        (sent.mime, sent.width, sent.height),
        ("image/png", 768, 512)
    );
}

/// `w × h` RGB pixels of a bar chart on white whose title and axis labels
/// stay legible lines of text at the size sent: a title over six bars, a
/// label under each.
fn labelled_chart(w: u32, h: u32) -> Pixels {
    let text = |x: u32, y: u32, y0: u32, rows: u32, x0: u32, x1: u32| {
        (y0..y0 + rows).contains(&y) && (x0..x1).contains(&x) && x % 14 < 8 && x % 90 > 12
    };
    let data = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let bar = x.saturating_sub(150) / 220;
            let top = 200 + (bar % 3) * 150;
            let in_bar = x >= 150 && x % 220 < 150 && bar < 6 && y > top && y < h - 160;
            let title = text(x, y, 40, 26, 300, w - 300);
            let label = bar < 6 && text(x, y, h - 110, 24, 150 + bar * 220, 150 + bar * 220 + 150);
            if title || label {
                [20, 20, 20]
            } else if in_bar {
                [40, 90 + bar as u8 * 20, 200]
            } else {
                [255, 255, 255]
            }
        })
        .collect();
    Pixels::new(w, h, Layout::Rgb8, data).unwrap()
}

#[test]
fn a_chart_whose_labels_are_legible_lines_is_described_and_a_page_is_not() {
    let chart = labelled_chart(1536, 1024);
    // Its title and labels are lines of text at the size sent, which the
    // probe's rule alone took for text: most of its ink is its bars.
    let lines = lines_as_sent(chart.clone()).unwrap().unwrap();
    assert!(lines.hold_text(), "{lines:?}");
    assert!(lines.ink_share < MIN_TEXT_INK_SHARE, "{lines:?}");
    assert_eq!(probe_verdict(&lines), DescribeVerdict::Describe);
    assert!(prepare(chart).is_ok());
    let page = lines_as_sent(page_of_text(1600, 1200)).unwrap().unwrap();
    assert!(left_to_ocr(&page), "{page:?}");
}

#[test]
fn an_image_is_text_by_the_ink_its_lines_hold_or_the_area_they_cover() {
    let lines = |lines: usize, cover: f64, ink_share: f64| LineMeasure {
        lines,
        row_share: cover,
        cover,
        ink_share,
    };
    // As measured at the size sent (docs/design/image-description.md).
    let page = lines(38, 0.43, 0.99);
    let memo = lines(6, 0.07, 0.89);
    let screen = lines(20, 0.289, 0.41);
    let form = lines(15, 0.168, 0.31);
    assert!([page, memo, screen, form].iter().all(left_to_ocr));
    let slanted_labels = lines(3, 0.107, 0.05);
    let flowchart = lines(5, 0.05, 0.24);
    let curves = lines(3, 0.106, 0.18);
    assert!(![slanted_labels, flowchart, curves].iter().any(left_to_ocr));
    // No lines, whatever their shares: not text.
    assert!(!left_to_ocr(&lines(0, 0.0, 0.0)));
}

/// Whether the probe's measure leaves a picture to OCR.
fn left_to_ocr(lines: &LineMeasure) -> bool {
    matches!(probe_verdict(lines), DescribeVerdict::TextForOcr(_))
}

/// What an OCR reading holds, as [`OcrEvidence`] says it.
fn read(words: usize, mean: Option<f64>, cover: f64) -> OcrEvidence {
    OcrEvidence {
        words,
        mean_confidence: mean,
        min_confidence: mean,
        cover,
    }
}

#[test]
fn a_picture_ocr_read_is_text_by_the_words_their_confidence_and_their_cover() {
    let text = |r: &OcrEvidence| matches!(ocr_verdict(r), DescribeVerdict::TextForOcr(_));
    // A page of text, a page in coloured panels, a memo.
    assert!(text(&read(38, Some(0.99), 0.30)));
    assert!(text(&read(78, Some(0.997), 0.25)));
    assert!(text(&read(MIN_OCR_TEXT_WORDS, None, MIN_OCR_TEXT_COVER)));
    // A chart's labels: few words over little of it.
    assert!(!text(&read(4, Some(1.0), 0.01)));
    // Many words over little of it: a map's names, a diagram's labels.
    assert!(!text(&read(40, Some(0.95), MIN_OCR_TEXT_COVER / 2.0)));
    // Words over much of it the engine is unsure of: a photograph's grain,
    // handwriting it misreads.
    assert!(!text(&read(30, Some(MIN_OCR_TEXT_CONFIDENCE - 0.01), 0.3)));
    // Nothing read, or a reading set aside as noise.
    assert!(!text(&OcrEvidence::default()));
}

#[test]
fn where_ocr_read_a_picture_its_reading_is_weighed_then_the_probe() {
    // A page of text the probe frames as lines, which OCR read nothing in
    // (a reading set aside, a script its models do not read): the probe
    // still shows it to be text.
    let page = sendable(page_of_text(1200, 1600)).unwrap();
    assert!(matches!(
        page.verdict(None),
        DescribeVerdict::TextForOcr(TextEvidence::LineProbe { .. })
    ));
    assert!(matches!(
        page.verdict(Some(&OcrEvidence::default())),
        DescribeVerdict::TextForOcr(TextEvidence::LineProbe { .. })
    ));
    // Read as text by OCR too, it is said so by its reading.
    assert!(matches!(
        page.verdict(Some(&read(40, Some(0.99), 0.3))),
        DescribeVerdict::TextForOcr(TextEvidence::OcrReading { words: 40, .. })
    ));
    // A picture the probe finds no lines in, which OCR read as a page of
    // text: left to OCR, the reading saying so.
    let panels = sendable(photo(1200, 900)).unwrap();
    assert_eq!(panels.clone().verdict(None), DescribeVerdict::Describe);
    let ocr = read(60, Some(0.99), 0.3);
    assert_eq!(
        panels.decide(Some(&ocr)),
        Err(Declined::TextForOcr(TextEvidence::OcrReading {
            words: 60,
            cover: 0.3
        }))
    );
    // A drawing is described whatever OCR made of it: its text is the
    // layer's, and nothing of the probe is there to weigh.
    let drawing = sendable_drawing(page_of_text(1200, 1600)).unwrap();
    assert_eq!(drawing.verdict(None), DescribeVerdict::Describe);
}

#[test]
fn a_placed_picture_ocr_read_as_text_is_not_described_and_one_it_read_nothing_in_is() {
    let photo = file(photo(1600, 1200), image::ImageFormat::Jpeg);
    let text = file(page_of_text(1000, 800), image::ImageFormat::Png);
    let mut bytes = |part: &str| -> Result<Vec<u8>, String> {
        match part {
            "photo.jpg" | "other.jpg" => Ok(photo.clone()),
            "scan.png" => Ok(text.clone()),
            _ => Err("no such part".into()),
        }
    };
    // The same photograph twice over, by two parts: one OCR read as a page
    // of text (a page in coloured panels, as the probe sees it), one OCR
    // read nothing in; and a page of text OCR read nothing in.
    let ocr: std::collections::HashMap<String, OcrEvidence> = [
        ("m1".to_string(), read(50, Some(0.98), 0.4)),
        ("m2".to_string(), OcrEvidence::default()),
        ("m3".to_string(), OcrEvidence::default()),
    ]
    .into_iter()
    .collect();
    let got = picture_requests(
        media(&["photo.jpg", "other.jpg", "scan.png"]),
        &mut bytes,
        &ocr,
        &Options::default(),
    );
    let sent: Vec<&str> = got.requests.iter().map(|r| r.image.as_str()).collect();
    assert_eq!(sent, ["m2"]);
    let declined: Vec<(&str, &Declined)> =
        got.declined.iter().map(|(n, d)| (n.as_str(), d)).collect();
    assert!(matches!(
        declined.as_slice(),
        [
            (
                "m1",
                Declined::TextForOcr(TextEvidence::OcrReading { words: 50, .. })
            ),
            ("m3", Declined::TextForOcr(TextEvidence::LineProbe { .. })),
        ]
    ));
}

#[test]
fn a_ribbon_too_thin_once_shrunk_is_not_sent() {
    // 3,000 × 150 is above the floor, but would be sent 768 × 38.
    let why = prepare(photo(3000, 150)).unwrap_err();
    assert_eq!(
        why,
        Declined::Thin {
            width: 3000,
            height: 150
        }
    );
    assert!(why.to_string().contains("768 × 38"), "{why}");
    // A panorama of 10 to 1 is sent, 768 × 77.
    let sent = prepare(photo(2000, 200)).unwrap();
    assert_eq!((sent.width, sent.height), (768, 77));
    // Judged from the header alone, before decoding.
    let strip = file(photo(4000, 60), image::ImageFormat::Png);
    assert!(matches!(
        prepare_encoded(&strip),
        Err(Declined::Thin { .. })
    ));
}

#[test]
fn a_request_left_without_an_answer_is_dropped_as_failed() {
    let request = |name: &str| Request {
        figures: vec![format!("figure-0-{name}")],
        image: name.into(),
        page: None,
        sent: prepare(photo(600, 450)).unwrap(),
        prompt: prompt(None),
    };
    let d = settle(
        vec![request("m1"), request("m2")],
        vec![Ok(Some("A photograph of a field.".into()))],
        None,
    );
    assert_eq!(d.elements.len(), 1);
    let dropped: Vec<Option<&str>> = d.readings.iter().map(|r| r.dropped.as_deref()).collect();
    assert_eq!(dropped, [None, Some("failed")]);
    assert_eq!(d.dropped[0].0, "m2");
}
