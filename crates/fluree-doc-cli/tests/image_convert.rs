//! `fdoc convert` on a bare image: the page it stands for, and the readings
//! it takes. No engine is run: words and readings come from sidecars.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A 300 × 100 grey JPEG; with `orientation`, an EXIF segment saying how to
/// turn it upright.
fn jpeg(orientation: Option<u16>) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(300, 100, image::Rgb([200, 200, 200]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut out),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    let Some(o) = orientation else {
        return out;
    };
    let mut tiff = b"MM\0*".to_vec();
    tiff.extend(8u32.to_be_bytes());
    tiff.extend(1u16.to_be_bytes());
    tiff.extend(0x0112u16.to_be_bytes());
    tiff.extend(3u16.to_be_bytes());
    tiff.extend(1u32.to_be_bytes());
    tiff.extend(o.to_be_bytes());
    tiff.extend([0, 0]);
    tiff.extend(0u32.to_be_bytes());
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend(tiff);
    let mut rotated = out[..2].to_vec();
    rotated.extend([0xFF, 0xE1]);
    rotated.extend(((app1.len() + 2) as u16).to_be_bytes());
    rotated.extend(app1);
    rotated.extend(&out[2..]);
    rotated
}

/// A scratch directory for one test.
fn scratch(test: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("fdoc-image-convert-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `fdoc convert <input> -f doco <args>`, with no reader configured: its
/// JSON-LD output. Model readings from files (`--tier-results`) read in
/// `vlm`, which builds on `ocr`: an empty words directory stands in for
/// the engine where the test names none.
fn convert(input: &Path, args: &[&str]) -> serde_json::Value {
    let home = input.parent().unwrap().join("home");
    let no_words = input.parent().unwrap().join("no-words");
    std::fs::create_dir_all(&no_words).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fdoc"));
    cmd.arg("convert")
        .arg(input)
        .args(["-f", "doco", "-q"])
        .args(args);
    if args.contains(&"--tier-results") && !args.contains(&"--ocr-words") {
        cmd.arg("--ocr-words").arg(&no_words);
    }
    let out = cmd
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &home)
        .env_remove("FDOC_OCR_WORDS")
        .env_remove("FDOC_TIER_RESULTS")
        .env_remove("FDOC_OCR_MODELS")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// The document node of a DoCO output.
fn document(out: &serde_json::Value) -> &serde_json::Value {
    out["@graph"]
        .as_array()
        .and_then(|g| g.iter().find(|n| n.get("doc:pages").is_some()))
        .unwrap_or(out)
}

fn page_size(out: &serde_json::Value) -> (f64, f64) {
    let p = &document(out)["doc:pages"]["@value"][0];
    (p["width"].as_f64().unwrap(), p["height"].as_f64().unwrap())
}

/// A one-block page reading of `text`, as `--tier-results` reads it.
fn tier_reading(dir: &Path, stem: &str, text: &str) {
    let reading = serde_json::json!([{ "parsing_res_list": [
        { "block_label": "text", "block_content": text, "block_order": 0 }
    ]}]);
    std::fs::write(
        dir.join(format!("{stem}_p0_full.json")),
        reading.to_string(),
    )
    .unwrap();
}

#[test]
fn a_photo_turned_by_exif_is_an_upright_page() {
    // Without OCR the image is never decoded; its page is still the size the
    // reader sees it at.
    let dir = scratch("upright");
    let input = dir.join("photo.jpg");
    std::fs::write(&input, jpeg(Some(6))).unwrap();
    let tiers = dir.join("tiers");
    std::fs::create_dir_all(&tiers).unwrap();
    tier_reading(
        &tiers,
        "photo",
        "Account 4417-0093-21 opened on 15 October 1997",
    );
    let out = convert(&input, &["--tier-results", tiers.to_str().unwrap()]);
    assert_eq!(page_size(&out), (100.0, 300.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_short_reading_reads_the_image() {
    // A reading of the whole image read it, however little it held.
    let dir = scratch("short");
    let input = dir.join("stamp.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let tiers = dir.join("tiers");
    std::fs::create_dir_all(&tiers).unwrap();
    tier_reading(&tiers, "stamp", "PAID");
    let out = convert(&input, &["--tier-results", tiers.to_str().unwrap()]);
    let text = out.to_string();
    assert!(text.contains("PAID"), "{text}");
    assert!(document(&out).get("doc:unreadPages").is_none(), "{text}");
    // With no reading at all, it is unread.
    let none = dir.join("none");
    std::fs::create_dir_all(&none).unwrap();
    let out = convert(&input, &["--tier-results", none.to_str().unwrap()]);
    assert!(document(&out).get("doc:unreadPages").is_some(), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_short_reading_reads_the_image_ocr_read_nothing_of() {
    // OCR found no word; a reading of the whole image then read it, however
    // short, as it does without OCR.
    let dir = scratch("short-ocr");
    let input = dir.join("stamp.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let words = dir.join("words");
    std::fs::create_dir_all(&words).unwrap();
    let none = serde_json::json!({ "coords": "px", "width": 300, "height": 100, "words": [] });
    std::fs::write(words.join("stamp_p0_full.json"), none.to_string()).unwrap();
    let tiers = dir.join("tiers");
    std::fs::create_dir_all(&tiers).unwrap();
    tier_reading(&tiers, "stamp", "PAID");
    let out = convert(
        &input,
        &[
            "--ocr-words",
            words.to_str().unwrap(),
            "--tier-results",
            tiers.to_str().unwrap(),
        ],
    );
    let text = out.to_string();
    assert!(text.contains("PAID"), "{text}");
    assert!(document(&out).get("doc:unreadPages").is_none(), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_page_reading_replaces_ocr_on_an_image() {
    // OCR words and a page reading of the same image: the reading wins, as
    // on a PDF page.
    let dir = scratch("tiers");
    let input = dir.join("scan.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let words = dir.join("words");
    std::fs::create_dir_all(&words).unwrap();
    let reading = serde_json::json!({
        "coords": "px", "width": 300, "height": 100,
        "words": [{ "text": "Acc0unt", "box": [20, 30, 120, 50] }]
    });
    std::fs::write(words.join("scan_p0_full.json"), reading.to_string()).unwrap();
    let tiers = dir.join("tiers");
    std::fs::create_dir_all(&tiers).unwrap();
    tier_reading(&tiers, "scan", "Account");
    let ocr_only = convert(&input, &["--ocr-words", words.to_str().unwrap()]).to_string();
    assert!(ocr_only.contains("Acc0unt"), "{ocr_only}");
    let both = convert(
        &input,
        &[
            "--ocr-words",
            words.to_str().unwrap(),
            "--tier-results",
            tiers.to_str().unwrap(),
        ],
    )
    .to_string();
    assert!(
        both.contains("Account") && !both.contains("Acc0unt"),
        "{both}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_confidence_of_the_reading_taken_is_in_the_output() {
    // The engine's own scores, reported on the document node as they came:
    // information for the caller, nothing decided on them.
    let dir = scratch("confidence");
    let input = dir.join("scan.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let words = dir.join("words");
    std::fs::create_dir_all(&words).unwrap();
    let reading = serde_json::json!({
        "coords": "px", "width": 300, "height": 100, "engine": "some-engine",
        "words": [
            { "text": "Account", "box": [20, 30, 120, 50], "conf": 0.98 },
            { "text": "4417", "box": [130, 30, 200, 50], "conf": 0.5 }
        ]
    });
    std::fs::write(words.join("scan_p0_full.json"), reading.to_string()).unwrap();
    let out = convert(&input, &["--ocr-words", words.to_str().unwrap()]);
    let r = &document(&out)["doc:ocrReadings"];
    assert_eq!(r["@type"], "@json", "{out}");
    assert_eq!(
        r["@value"],
        serde_json::json!([{
            "pageIndex": 0, "crop": "full", "engine": "some-engine", "words": 2,
            "meanConfidence": 0.74, "minConfidence": 0.5
        }]),
        "{out}"
    );
    // Without OCR, nothing is said about it.
    let tiers = dir.join("tiers");
    std::fs::create_dir_all(&tiers).unwrap();
    tier_reading(&tiers, "scan", "Account");
    let out = convert(&input, &["--tier-results", tiers.to_str().unwrap()]);
    assert!(document(&out).get("doc:ocrReadings").is_none(), "{out}");
    // Both, and the model's reading of the whole image replaces OCR's: none
    // of OCR's words are in the output, so its reading is not listed either.
    let out = convert(
        &input,
        &[
            "--ocr-words",
            words.to_str().unwrap(),
            "--tier-results",
            tiers.to_str().unwrap(),
        ],
    );
    assert!(document(&out).get("doc:ocrReadings").is_none(), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A one-page PDF, 400 × 400 pt, that is one grey image and no text: a scan.
fn scan_pdf() -> Vec<u8> {
    scan_pdf_of(1)
}

/// A PDF of `pages` such scanned pages, all drawing the same image.
fn scan_pdf_of(pages: usize) -> Vec<u8> {
    let content = "q 400 0 0 400 0 0 cm /Im0 Do Q";
    let pixels = [0x20u8, 0xe0, 0xe0, 0x20];
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", i + 5)).collect();
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {pages} >>",
            kids.join(" ")
        )
        .into_bytes(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
        .into_bytes(),
        [
            b"<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 \
              /ColorSpace /DeviceGray /Length 4 >>\nstream\n"
                .to_vec(),
            pixels.to_vec(),
            b"\nendstream".to_vec(),
        ]
        .concat(),
    ];
    objects.extend((0..pages).map(|_| {
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] \
           /Resources << /XObject << /Im0 4 0 R >> >> /Contents 3 0 R >>"
            .to_vec()
    }));
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).into_bytes());
        out.extend(body);
        out.extend(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).into_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").into_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .into_bytes(),
    );
    out
}

#[test]
fn a_scanned_pdf_pages_reading_is_reported_with_its_confidence() {
    let dir = scratch("pdf-confidence");
    let input = dir.join("scan.pdf");
    std::fs::write(&input, scan_pdf()).unwrap();
    let words = dir.join("words");
    std::fs::create_dir_all(&words).unwrap();
    let reading = serde_json::json!({
        "coords": "page",
        "words": [
            { "text": "Account", "box": [40, 40, 120, 56], "conf": 0.9 },
            { "text": "4417", "box": [130, 40, 180, 56], "conf": 0.7 }
        ]
    });
    std::fs::write(words.join("scan_p0_full.json"), reading.to_string()).unwrap();
    let out = convert(&input, &["--ocr-words", words.to_str().unwrap()]);
    assert_eq!(
        document(&out)["doc:ocrReadings"]["@value"],
        serde_json::json!([{
            "pageIndex": 0, "crop": "full", "words": 2,
            "meanConfidence": 0.8, "minConfidence": 0.7
        }]),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_reading_scored_outside_zero_to_one_reports_no_confidence_aloud() {
    // Tesseract's 0-100 scores, not divided: its 0.7 is not 70 in 100, so
    // the reading reports no confidence at all.
    let dir = scratch("conf-range");
    let words = dir.join("words");
    std::fs::create_dir_all(&words).unwrap();
    let reading = |name: &str, coords: serde_json::Value| {
        let mut r = serde_json::json!({
            "words": [
                { "text": "Account", "box": [40, 40, 120, 56], "conf": 96 },
                { "text": "4417", "box": [130, 40, 180, 56], "conf": 0.7 },
                // Tesseract's row of a line, which holds no text: no word
                // of the reading, nor of the warning's count.
                { "text": "", "box": [40, 40, 180, 56], "conf": -1 }
            ]
        });
        r.as_object_mut()
            .unwrap()
            .extend(coords.as_object().unwrap().clone());
        std::fs::write(words.join(name), r.to_string()).unwrap();
    };
    let run = |input: &Path| {
        let home = dir.join("home");
        let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
            .arg("convert")
            .arg(input)
            .args(["-f", "doco", "--ocr-words"])
            .arg(&words)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env_remove("FDOC_TIER_RESULTS")
            .env_remove("FDOC_OCR_MODELS")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let mean = document(&doc)["doc:ocrReadings"]["@value"][0]["meanConfidence"].clone();
        (String::from_utf8_lossy(&out.stderr).into_owned(), mean)
    };
    // A PDF page's reading.
    let pdf = dir.join("scan.pdf");
    std::fs::write(&pdf, scan_pdf()).unwrap();
    reading("scan_p0_full.json", serde_json::json!({ "coords": "page" }));
    let (err, mean) = run(&pdf);
    assert_eq!(mean, serde_json::Value::Null, "{err}");
    assert!(
        err.contains("scan_p0_full.json: 1 of 2 word score(s) outside 0-1, so no confidence"),
        "{err}"
    );
    // A bare image's, named after the file as `fdoc ocr` names it.
    let image = dir.join("photo.jpg");
    std::fs::write(&image, jpeg(None)).unwrap();
    reading(
        "photo.json",
        serde_json::json!({ "coords": "px", "width": 300, "height": 100 }),
    );
    let (err, mean) = run(&image);
    assert_eq!(mean, serde_json::Value::Null, "{err}");
    assert!(
        err.contains("photo.json: 1 of 2 word score(s) outside 0-1, so no confidence"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_a_reading_taken_is_warned_of_its_scores() {
    let dir = scratch("conf-taken");
    let words = dir.join("words");
    std::fs::create_dir_all(&words).unwrap();
    let reading = |name: &str, conf: f64, size: serde_json::Value| {
        let mut r = serde_json::json!({
            "words": [{ "text": "Account", "box": [40, 40, 120, 56], "conf": conf }]
        });
        r.as_object_mut()
            .unwrap()
            .extend(size.as_object().unwrap().clone());
        std::fs::write(words.join(name), r.to_string()).unwrap();
    };
    // `fdoc convert` without `-q`: its stderr.
    let stderr = |input: &Path, args: &[&str]| {
        let home = dir.join("home");
        let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
            .arg("convert")
            .arg(input)
            .args(["-f", "doco", "--ocr-words"])
            .arg(&words)
            .args(args)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env_remove("FDOC_TIER_RESULTS")
            .env_remove("FDOC_OCR_MODELS")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    // A bare image with two candidates: the one sized as the image is read,
    // the other, scored 0-100, is not, and is not warned of.
    let image = dir.join("photo.jpg");
    std::fs::write(&image, jpeg(None)).unwrap();
    let px = |w: u32, h: u32| serde_json::json!({ "coords": "px", "width": w, "height": h });
    reading("photo.json", 0.9, px(300, 100));
    reading("photo_p0_full.json", 95.0, px(999, 99));
    let err = stderr(&image, &[]);
    assert!(!err.contains("outside 0-1"), "{err}");
    reading("photo.json", 95.0, px(999, 99));
    reading("photo_p0_full.json", 0.9, px(300, 100));
    let err = stderr(&image, &[]);
    assert!(!err.contains("outside 0-1"), "{err}");
    // The same file taken is warned of.
    reading("photo_p0_full.json", 95.0, px(300, 100));
    let err = stderr(&image, &[]);
    assert!(
        err.contains("photo_p0_full.json: 1 of 1 word score(s) outside 0-1"),
        "{err}"
    );
    // So is one whose one word is boxed over all of the image: an image
    // read as a file is not judged noise, and it is taken.
    let noise = serde_json::json!({
        "coords": "px", "width": 300, "height": 100,
        "words": [{ "text": "7", "box": [0, 0, 300, 100], "conf": 66 }]
    });
    std::fs::write(words.join("photo_p0_full.json"), noise.to_string()).unwrap();
    let err = stderr(&image, &[]);
    assert!(
        err.contains("photo_p0_full.json: 1 of 1 word score(s) outside 0-1"),
        "{err}"
    );
    reading("photo_p0_full.json", 95.0, px(300, 100));
    // Nor is one a model's reading replaced, as of a placed picture: the
    // output lists no confidence it could have lost.
    let tiers = dir.join("tiers");
    std::fs::create_dir_all(&tiers).unwrap();
    tier_reading(&tiers, "photo", "Account");
    let err = stderr(&image, &["--tier-results", tiers.to_str().unwrap()]);
    assert!(!err.contains("outside 0-1"), "{err}");
    // A reading set aside is not warned of: most of its words land off
    // the image (or the page), so none is read.
    let strays = |name: &str, size: serde_json::Value| {
        let w = |x: u32| serde_json::json!({ "text": "Account", "box": [x, 40, x + 80, 56], "conf": 95.0 });
        let mut r = serde_json::json!({ "words": [w(40), w(1000), w(2000)] });
        r.as_object_mut()
            .unwrap()
            .extend(size.as_object().unwrap().clone());
        std::fs::write(words.join(name), r.to_string()).unwrap();
    };
    strays("photo_p0_full.json", px(300, 100));
    let err = stderr(&image, &[]);
    assert!(err.contains("could not be placed"), "{err}");
    assert!(!err.contains("outside 0-1"), "{err}");
    // A page not asked for is not read, and not warned of.
    let pdf = dir.join("scan.pdf");
    std::fs::write(&pdf, scan_pdf_of(2)).unwrap();
    let pdf_units = serde_json::json!({ "coords": "page" });
    reading("scan_p0_full.json", 95.0, pdf_units.clone());
    reading("scan_p1_full.json", 0.9, pdf_units);
    let err = stderr(&pdf, &["--pages", "2"]);
    assert!(!err.contains("outside 0-1"), "{err}");
    let err = stderr(&pdf, &[]);
    assert!(
        err.contains("scan_p0_full.json: 1 of 1 word score(s) outside 0-1"),
        "{err}"
    );
    tier_reading(&tiers, "scan", "Account");
    let err = stderr(&pdf, &["--tier-results", tiers.to_str().unwrap()]);
    assert!(!err.contains("outside 0-1"), "{err}");
    strays("scan_p0_full.json", serde_json::json!({ "coords": "page" }));
    let err = stderr(&pdf, &[]);
    assert!(err.contains("could not be placed"), "{err}");
    assert!(!err.contains("outside 0-1"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_the_readings_of_the_pages_asked_for_are_reported() {
    let dir = scratch("pdf-pages");
    let input = dir.join("scan.pdf");
    std::fs::write(&input, scan_pdf_of(2)).unwrap();
    let words = dir.join("words");
    std::fs::create_dir_all(&words).unwrap();
    // The first page's reading came back empty: no word of it in the
    // output tells it is not wanted, only the pages asked for do. Two
    // filters keep it out, each enough alone: `--ocr-words` injects only the
    // readings of the pages asked for, and only theirs are listed. This
    // fails only when both go.
    let account = serde_json::json!([{ "text": "Account", "box": [40, 40, 120, 56] }]);
    for (page, words_of) in [(0, serde_json::json!([])), (1, account)] {
        let reading = serde_json::json!({ "coords": "page", "words": words_of });
        std::fs::write(
            words.join(format!("scan_p{page}_full.json")),
            reading.to_string(),
        )
        .unwrap();
    }
    let all = convert(&input, &["--ocr-words", words.to_str().unwrap()]);
    let listed = |out: &serde_json::Value| -> Vec<u64> {
        document(out)["doc:ocrReadings"]["@value"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["pageIndex"].as_u64().unwrap())
            .collect()
    };
    assert_eq!(listed(&all), [0, 1], "{all}");
    let second = convert(
        &input,
        &["--ocr-words", words.to_str().unwrap(), "--pages", "2"],
    );
    assert_eq!(listed(&second), [1], "{second}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A one-word OCR reading of the whole image, in its pixels.
fn words(w: f64, h: f64, text: &str) -> String {
    serde_json::json!({
        "coords": "px", "width": w, "height": h,
        "words": [{ "text": text, "box": [w * 0.1, h * 0.3, w * 0.6, h * 0.5] }]
    })
    .to_string()
}

#[test]
fn an_images_tables_are_spent_their_doco_copies() {
    // A reading of an image that sets out a table of three long column
    // names over 700 rows: DoCO writes each name again on every cell under
    // it, some 100,000 bytes of copies, past 1 MiB at the budget's costs.
    // Markdown writes each once; DoCO's are refused, nothing left to read
    // short on one page.
    let dir = scratch("copies");
    let (w, h) = (1200u32, 22_000u32);
    let mut png = Vec::new();
    image::GrayImage::from_pixel(w, h, image::Luma([255u8]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let input = dir.join("ledger.png");
    std::fs::write(&input, png).unwrap();
    let words: Vec<serde_json::Value> = (0..700)
        .flat_map(|r| {
            (0..3).map(move |c| {
                let (x, y) = (40.0 + 400.0 * c as f64, 40.0 + 30.0 * r as f64);
                let text = match r {
                    0 => format!("Column{c}NamedAtAGreatLengthToBeCopiedOnEveryCell"),
                    _ => format!("{}.5", (r + c) % 10),
                };
                serde_json::json!({ "text": text, "box": [x, y, x + 360.0, y + 20.0], "conf": 0.95 })
            })
        })
        .collect();
    let reading = serde_json::json!({ "coords": "px", "width": w, "height": h, "words": words });
    let sidecars = dir.join("words");
    std::fs::create_dir_all(&sidecars).unwrap();
    std::fs::write(sidecars.join("ledger.json"), reading.to_string()).unwrap();
    let run = |format: &str| {
        let home = dir.join("home");
        Command::new(env!("CARGO_BIN_EXE_fdoc"))
            .arg("convert")
            .arg(&input)
            .args(["-f", format, "--max-memory", "1", "--ocr-words"])
            .arg(&sidecars)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env_remove("FDOC_OCR_WORDS")
            .env_remove("FDOC_TIER_RESULTS")
            .env_remove("FDOC_MAX_MEMORY")
            .output()
            .unwrap()
    };
    let md = run("md");
    assert!(
        md.status.success(),
        "{}",
        String::from_utf8_lossy(&md.stderr)
    );
    assert!(String::from_utf8_lossy(&md.stdout).contains("Column2NamedAt"));
    let doco = run("doco");
    let e = String::from_utf8_lossy(&doco.stderr);
    assert!(!doco.status.success(), "{e}");
    assert!(
        e.contains("image too large: copies of table cells past the 1 MiB")
            && e.contains("(raise it with --max-memory)"),
        "{e}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn words_named_after_the_image_are_read() {
    // `fdoc ocr photo.jpg` writes `photo.json`: convert finds it.
    let dir = scratch("named");
    let input = dir.join("photo.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    // A line long enough not to leave the page nearly empty, which would be
    // reported as read but sparse (`OcrSparse`).
    let line = "Invoice 2026-0418, services rendered in October";
    std::fs::write(w.join("photo.json"), words(300.0, 100.0, line)).unwrap();
    let out = convert(&input, &["--ocr-words", w.to_str().unwrap()]);
    assert!(out.to_string().contains(line), "{out}");
    assert!(document(&out).get("doc:unreadPages").is_none(), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_image_piped_in_is_read_as_one() {
    // Standard input has no name: the image is told by its first bytes, and
    // its words go by the name `stdin`.
    let dir = scratch("stdin");
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    std::fs::write(w.join("stdin.json"), words(300.0, 100.0, "Invoice")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .args(["convert", "-", "-f", "text", "--ocr-words"])
        .arg(&w)
        .env("FDOC_HOME", dir.join("home"))
        .env_remove("FDOC_OCR_WORDS")
        .env_remove("FDOC_TIER_RESULTS")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), &jpeg(None)).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("Invoice"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn words_already_read_need_no_decode() {
    // A one-bit PNG stating 30,000 × 30,000 pixels: too large to decode,
    // and with words already read, nothing needs decoding.
    let dir = scratch("huge");
    let input = dir.join("huge.png");
    let mut bomb = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut bomb, 30_000, 30_000);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::One);
        let mut writer = enc.write_header().unwrap();
        let mut s = writer.stream_writer().unwrap();
        let row = vec![0xffu8; 30_000 / 8];
        for _ in 0..30_000 {
            std::io::Write::write_all(&mut s, &row).unwrap();
        }
        s.finish().unwrap();
    }
    std::fs::write(&input, bomb).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    std::fs::write(
        w.join("huge_p0_full.json"),
        words(30_000.0, 30_000.0, "Settlement"),
    )
    .unwrap();
    let out = convert(&input, &["--ocr-words", w.to_str().unwrap()]);
    assert!(out.to_string().contains("Settlement"), "{out}");
    assert_eq!(page_size(&out), (30_000.0, 30_000.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_pages_after_the_first_of_a_tiff_are_listed_unread() {
    let dir = scratch("pages");
    let input = dir.join("fax.tif");
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut out).unwrap();
        for _ in 0..3 {
            enc.write_image::<tiff::encoder::colortype::Gray8>(300, 100, &[200u8; 30_000])
                .unwrap();
        }
    }
    std::fs::write(&input, out.into_inner()).unwrap();
    let tiers = dir.join("tiers");
    std::fs::create_dir_all(&tiers).unwrap();
    tier_reading(&tiers, "fax", "Page one only");
    let out = convert(&input, &["--tier-results", tiers.to_str().unwrap()]);
    let unread = document(&out)["doc:unreadPages"].to_string();
    for page in [1, 2] {
        assert!(
            unread.contains(&format!("\"pageIndex\":{page}")),
            "{unread}"
        );
    }
    assert!(unread.contains("LaterPage"), "{unread}");
    assert!(!unread.contains("\"pageIndex\":0"), "{unread}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A one-pixel GIF of `frames` images.
fn one_pixel_gif(frames: usize) -> Vec<u8> {
    let mut b = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
    for _ in 0..frames {
        b.extend(b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0");
    }
    b.push(0x3b);
    b
}

#[test]
fn the_frames_after_the_first_of_a_gif_are_warned_of() {
    let dir = scratch("frames");
    for (name, frames, warned) in [("still.gif", 1, false), ("moving.gif", 2, true)] {
        let input = dir.join(name);
        std::fs::write(&input, one_pixel_gif(frames)).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
            .args(["convert", "-f", "text"])
            .arg(&input)
            .env("HOME", &dir)
            .env("XDG_CONFIG_HOME", &dir)
            .env_remove("FDOC_OCR_WORDS")
            .env_remove("FDOC_TIER_RESULTS")
            .env_remove("FDOC_OCR_MODELS")
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            err.contains("only the first frame"),
            warned,
            "{name}: {err}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_image_crop_is_upright_opaque_and_named_for_its_page() {
    // A transparent PNG: black text on nothing. Its crop is drawn over white.
    let dir = scratch("crop");
    let input = dir.join("shot.png");
    let img = image::RgbaImage::from_fn(40, 20, |x, _| {
        image::Rgba(if x < 20 { [0, 0, 0, 0] } else { [0, 0, 0, 255] })
    });
    image::DynamicImage::ImageRgba8(img)
        .save_with_format(&input, image::ImageFormat::Png)
        .unwrap();
    let crops = dir.join("crops");
    let status = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .args(["dev", "render-routed"])
        .arg(&input)
        .arg(&crops)
        .status()
        .unwrap();
    assert!(status.success());
    let manifest = std::fs::read_to_string(crops.join("manifest.jsonl")).unwrap();
    let rec: serde_json::Value = serde_json::from_str(manifest.lines().next().unwrap()).unwrap();
    assert_eq!(rec["png"], "shot_p0_full.png");
    assert_eq!(rec["kind"], "page");
    assert_eq!(rec["scale"], 1.0);
    let crop = image::open(crops.join("shot_p0_full.png"))
        .unwrap()
        .to_rgba8();
    assert_eq!(crop.dimensions(), (40, 20));
    assert_eq!(
        crop.get_pixel(5, 5).0,
        [255, 255, 255, 255],
        "paper is white"
    );
    assert_eq!(crop.get_pixel(30, 5).0, [0, 0, 0, 255], "ink stays ink");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_grey_image_is_cropped_grey() {
    // A grey scan's crop holds one byte a pixel, as the scan does.
    let dir = scratch("grey-crop");
    let input = dir.join("scan.png");
    image::GrayImage::from_fn(40, 20, |x, _| image::Luma([if x < 20 { 255 } else { 0 }]))
        .save_with_format(&input, image::ImageFormat::Png)
        .unwrap();
    let crops = dir.join("crops");
    let status = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .args(["dev", "render-routed"])
        .arg(&input)
        .arg(&crops)
        .status()
        .unwrap();
    assert!(status.success());
    let crop = image::open(crops.join("scan_p0_full.png")).unwrap();
    assert_eq!(crop.color(), image::ColorType::L8);
    let crop = crop.to_luma8();
    assert_eq!(
        (crop.get_pixel(5, 5).0, crop.get_pixel(30, 5).0),
        ([255], [0])
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_image_ocr_left_unread_goes_to_the_configured_model() {
    // Words for another image only, and a model configured (with a key it
    // cannot use, so nothing leaves the machine): the image goes to it.
    let dir = scratch("to-model");
    let input = dir.join("scan.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    let home = dir.join("fdoc-home");
    std::fs::create_dir_all(&home).unwrap();
    let key = home.join("key.json");
    std::fs::write(&key, "{}").unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "mode = \"vlm\"\n[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\ncredentials = {:?}\n",
            key.to_str().unwrap()
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .current_dir(&dir)
        .arg("convert")
        .arg(&input)
        .args(["-f", "doco", "--ocr-words"])
        .arg(&w)
        .env("FDOC_HOME", &home)
        .env_remove("FDOC_TIER_RESULTS")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("the configured model reads it"), "{err}");
    // Not reported missing before the model is even asked.
    assert!(!err.contains("This output is missing it"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_empty_reading_handed_to_the_model_is_not_warned_of_before_it_reads() {
    // OCR read nothing the image's reading takes: a word scored 96, on
    // Tesseract's 0-100, that lands off the image. The image goes to the
    // configured model, whose reading would replace OCR's: the reading's
    // scores are warned of only once it is known to be listed, not before
    // the model is asked. The model here has a key it cannot use, so nothing
    // leaves the machine and OCR's reading is kept, which was set aside:
    // nothing is listed, and nothing is warned of.
    let dir = scratch("empty-to-model");
    let input = dir.join("scan.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    let write = |words: serde_json::Value| {
        let reading = serde_json::json!({
            "coords": "px", "width": 300, "height": 100, "words": words
        });
        std::fs::write(w.join("scan.json"), reading.to_string()).unwrap();
    };
    write(serde_json::json!([{ "text": "Total", "box": [1000, 20, 1080, 50], "conf": 96 }]));
    let home = dir.join("fdoc-home");
    std::fs::create_dir_all(&home).unwrap();
    let key = home.join("key.json");
    std::fs::write(&key, "{}").unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "mode = \"vlm\"\n[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\ncredentials = {:?}\n",
            key.to_str().unwrap()
        ),
    )
    .unwrap();
    let run = |home: &Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
            .current_dir(&dir)
            .arg("convert")
            .arg(&input)
            .args(["-f", "doco", "--ocr-words"])
            .arg(&w)
            .env("FDOC_HOME", home)
            .env_remove("FDOC_TIER_RESULTS")
            .env_remove("FDOC_OCR_MODELS")
            .output()
            .unwrap();
        (
            out.stdout,
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (_, err) = run(&home);
    assert!(err.contains("the configured model reads it"), "{err}");
    assert!(!err.contains("outside 0-1"), "{err}");
    // With no model, the reading set aside is not listed, nor warned of.
    let (stdout, err) = run(&dir.join("no-config"));
    assert!(!err.contains("outside 0-1"), "{err}");
    let doc: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert!(document(&doc).get("doc:ocrReadings").is_none(), "{doc}");
    // Tesseract's row for a block with no word, an empty text scored -1 on
    // any scale, is no word: the reading that took nothing is listed, and
    // its scores are not warned of.
    write(serde_json::json!([{ "text": "", "box": [0, 0, 300, 100], "conf": -1 }]));
    let (stdout, err) = run(&dir.join("no-config"));
    assert!(!err.contains("outside 0-1"), "{err}");
    let doc: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(
        document(&doc)["doc:ocrReadings"]["@value"],
        serde_json::json!([{ "pageIndex": 0, "crop": "full", "words": 0 }]),
        "{doc}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A one-page text PDF.
fn text_pdf() -> Vec<u8> {
    let content = "BT /F1 12 Tf 40 700 Td (Quarterly report) Tj ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> /Contents 4 0 R >>".to_string(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", i + 1).into_bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).into_bytes());
    for o in offsets {
        out.extend(format!("{o:010} 00000 n \n").into_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .into_bytes(),
    );
    out
}

#[test]
fn inputs_of_one_name_are_not_cropped_into_each_other() {
    let dir = scratch("same-stem");
    let corpus = dir.join("corpus");
    std::fs::create_dir_all(&corpus).unwrap();
    std::fs::write(corpus.join("report.pdf"), text_pdf()).unwrap();
    std::fs::write(corpus.join("report.jpg"), jpeg(None)).unwrap();
    let crops = dir.join("crops");
    let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .args(["dev", "render-routed"])
        .arg(&corpus)
        .arg(&crops)
        .output()
        .unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("another input is named report"), "{err}");
    let manifest = std::fs::read_to_string(crops.join("manifest.jsonl")).unwrap();
    assert!(manifest.lines().count() <= 1, "{manifest}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_image_read_turned_a_quarter_is_the_page_it_shows() {
    // A 200 × 600 scan of a landscape sheet, its three lines running up the
    // image: OCR reads the page turned a quarter, and the page is still the
    // image as shown, every box on it.
    let dir = scratch("sideways");
    let input = dir.join("sideways.png");
    let img = image::GrayImage::from_pixel(200, 600, image::Luma([255]));
    img.save(&input).unwrap();
    let words: Vec<serde_json::Value> =
        [(60.0, "Statement"), (100.0, "Account"), (140.0, "Holloway")]
            .into_iter()
            .map(|(x, text)| {
                serde_json::json!({
                    "text": text, "box": [x - 100.0, 290.0, x + 100.0, 310.0], "angle": 90.0
                })
            })
            .collect();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    let reading =
        serde_json::json!({ "coords": "px", "width": 200, "height": 600, "words": words });
    std::fs::write(w.join("sideways.json"), reading.to_string()).unwrap();
    let out = convert(&input, &["--ocr-words", w.to_str().unwrap()]);
    assert!(out.to_string().contains("Holloway"), "{out}");
    assert_eq!(page_size(&out), (200.0, 600.0), "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_image_reads_the_words_sized_as_it_is() {
    // A shared words directory holding a PDF page's words under the image's
    // stem: the image reads its own, sized as it is.
    let dir = scratch("sized");
    let input = dir.join("scan.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    std::fs::write(
        w.join("scan_p0_full.json"),
        words(1700.0, 2200.0, "PDFPAGEWORD"),
    )
    .unwrap();
    std::fs::write(w.join("scan.json"), words(300.0, 100.0, "IMAGEWORD")).unwrap();
    let out = convert(&input, &["--ocr-words", w.to_str().unwrap()]).to_string();
    assert!(
        out.contains("IMAGEWORD") && !out.contains("PDFPAGEWORD"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ocr_lists_the_pages_after_the_first_of_a_tiff_unread() {
    let dir = scratch("pages-ocr");
    let input = dir.join("fax.tif");
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut enc = tiff::encoder::TiffEncoder::new(&mut out).unwrap();
        for _ in 0..3 {
            enc.write_image::<tiff::encoder::colortype::Gray8>(300, 100, &[200u8; 30_000])
                .unwrap();
        }
    }
    std::fs::write(&input, out.into_inner()).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    std::fs::write(w.join("fax.json"), words(300.0, 100.0, "Cover")).unwrap();
    let out = convert(&input, &["--ocr-words", w.to_str().unwrap()]);
    let unread = document(&out)["doc:unreadPages"].to_string();
    assert!(
        unread.contains("\"pageIndex\":2") && unread.contains("LaterPage"),
        "{unread}"
    );
    assert!(out.to_string().contains("Cover"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_image_ocr_read_nothing_of_is_reported_missing_without_a_model() {
    let dir = scratch("missing");
    let input = dir.join("scan.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .arg("convert")
        .arg(&input)
        .args(["-f", "doco", "--ocr-words"])
        .arg(&w)
        .env("FDOC_HOME", dir.join("no-config"))
        .env_remove("FDOC_TIER_RESULTS")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("This output is missing it"), "{err}");
    assert!(err.contains("warning: scan: fluree-doc-parse:"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_image_nothing_read_is_warned_about_as_a_pdf_page_is() {
    // No OCR, no reading and no model: the image is reported missing from
    // the output, as the same pixels in a PDF are, with what could read it.
    let dir = scratch("unread");
    let input = dir.join("scan.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .arg("convert")
        .arg(&input)
        .args(["-f", "doco"])
        .env("FDOC_HOME", dir.join("no-config"))
        .env_remove("FDOC_TIER_RESULTS")
        .env_remove("FDOC_OCR_WORDS")
        .env_remove("FDOC_OCR_MODELS")
        .output()
        .unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("warning: scan: fluree-doc-parse:"), "{err}");
    assert!(err.contains("This output is missing it"), "{err}");
    assert!(
        err.contains("--mode ocr --models DIR on this machine, --mode vlm with a model reader"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_bare_images_reading_is_taken_as_a_scans_is() {
    // An image read as a file is given to be read: what an engine reads in
    // it is taken, as a scan's lines are, however unsure, where the same
    // words in a picture a document places would be set aside as noise.
    let dir = scratch("noise");
    let input = dir.join("photo.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let reading = |texts: &[&str], conf: f64| {
        let words: Vec<_> = (texts.iter().enumerate())
            .map(|(i, t)| {
                let x = 10.0 + 70.0 * i as f64;
                serde_json::json!({ "text": t, "box": [x, 40.0, x + 50.0, 60.0], "conf": conf })
            })
            .collect();
        serde_json::json!({ "coords": "px", "width": 300, "height": 100, "words": words })
    };
    let run = |reading: serde_json::Value| {
        let w = dir.join("words");
        let _ = std::fs::remove_dir_all(&w);
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(w.join("photo.json"), reading.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
            .arg("convert")
            .arg(&input)
            .args(["-f", "doco", "-v", "--ocr-words"])
            .arg(&w)
            .env("FDOC_HOME", dir.join("no-config"))
            .env_remove("FDOC_TIER_RESULTS")
            .output()
            .unwrap();
        assert!(out.status.success());
        let graph: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        (graph, err)
    };
    for kept in [
        reading(&["I7", "1", "J", "X"], 0.3),
        reading(&["I7", "1", "J", "X"], 0.95),
        reading(&["Invoice", "Total due"], 0.6),
    ] {
        let (out, err) = run(kept.clone());
        let first = kept["words"][0]["text"].as_str().unwrap();
        assert!(out.to_string().contains(first), "{out}");
        // Taken, and read, however short: the floor a scanned PDF's page
        // is held to (`OcrSparse`) does not judge an image given alone.
        assert!(document(&out).get("doc:unreadPages").is_none(), "{out}");
        assert!(!err.contains("OcrSparse"), "{err}");
        assert!(!err.contains("is noise"), "{err}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A model configured in `home`, whose key it cannot sign in with: what is
/// sent to it fails, and nothing leaves the machine.
fn unusable_model(home: &Path) {
    std::fs::create_dir_all(home).unwrap();
    let key = home.join("key.json");
    std::fs::write(&key, "{}").unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "mode = \"vlm\"\n[escalation]\nprovider = \"gemini\"\n[escalation.gemini]\ncredentials = {:?}\n",
            key.to_str().unwrap()
        ),
    )
    .unwrap();
}

#[test]
fn a_stamp_ocr_read_a_word_in_is_read_and_asks_no_model() {
    // A stamp's one word, read by OCR: the image is read, however little it
    // holds, and the configured model is not asked (its key unusable here,
    // so asking it would fail the conversion).
    let dir = scratch("stamp");
    let input = dir.join("stamp.png");
    let img = image::GrayImage::from_pixel(600, 200, image::Luma([250]));
    img.save(&input).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    let reading = serde_json::json!({
        "coords": "px", "width": 600, "height": 200,
        "words": [{ "text": "PAID", "box": [200, 70, 400, 130], "conf": 0.97 }]
    });
    std::fs::write(w.join("stamp.json"), reading.to_string()).unwrap();
    let home = dir.join("fdoc-home");
    unusable_model(&home);
    let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .arg("convert")
        .arg(&input)
        .args(["-f", "doco", "--ocr-words"])
        .arg(&w)
        .env("FDOC_HOME", &home)
        .env_remove("FDOC_TIER_RESULTS")
        .env_remove("FDOC_OCR_MODELS")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(!err.contains("configured model"), "{err}");
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(doc.to_string().contains("PAID"), "{doc}");
    assert!(document(&doc).get("doc:unreadPages").is_none(), "{doc}");
    // Its reading is listed: its word is in the output.
    assert_eq!(
        document(&doc)["doc:ocrReadings"]["@value"],
        serde_json::json!([{
            "pageIndex": 0, "crop": "full", "words": 1,
            "meanConfidence": 0.97, "minConfidence": 0.97
        }]),
        "{doc}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_photo_ocr_took_one_doubtful_word_in_is_kept_and_asks_no_model() {
    // A photograph OCR took one "word" in, at a confidence a placed
    // picture's reading is noise under: the image is still read, its word
    // in the output and its confidence reported, and the configured model
    // is not asked. Its key is unusable here, so asking it would fail (or
    // warn) without a call leaving the machine: OCR's confidence is
    // reported, it routes nothing.
    let dir = scratch("photo-doubt");
    let input = dir.join("photo.png");
    let img = image::GrayImage::from_fn(600, 400, |x, y| {
        image::Luma([((x * 37 + y * 91) % 251) as u8])
    });
    img.save(&input).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    let reading = serde_json::json!({
        "coords": "px", "width": 600, "height": 400,
        "words": [{ "text": "Il", "box": [280, 180, 300, 210], "conf": 0.21 }]
    });
    std::fs::write(w.join("photo.json"), reading.to_string()).unwrap();
    let run = |home: &Path| {
        Command::new(env!("CARGO_BIN_EXE_fdoc"))
            .arg("convert")
            .arg(&input)
            .args(["-f", "doco", "--ocr-words"])
            .arg(&w)
            .env("FDOC_HOME", home)
            .env_remove("FDOC_TIER_RESULTS")
            .env_remove("FDOC_OCR_MODELS")
            .output()
            .unwrap()
    };
    let home = dir.join("fdoc-home");
    unusable_model(&home);
    let bare = dir.join("no-model");
    std::fs::create_dir_all(&bare).unwrap();
    // With a model configured or without one, the same output.
    for home in [&home, &bare] {
        let out = run(home);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        assert!(!err.contains("configured model"), "{err}");
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(doc.to_string().contains("\"Il\""), "{doc}");
        assert!(document(&doc).get("doc:unreadPages").is_none(), "{doc}");
        assert_eq!(
            document(&doc)["doc:ocrReadings"]["@value"],
            serde_json::json!([{
                "pageIndex": 0, "crop": "full", "words": 1,
                "meanConfidence": 0.21, "minConfidence": 0.21
            }]),
            "{doc}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_model_failing_after_ocr_leaves_ocrs_reading() {
    // OCR read the image and took no word (Tesseract's row for a block
    // with none), so the configured model is asked, and fails (its key
    // unusable): the conversion keeps what OCR made of it, warned of,
    // rather than failing; its reading, which took no word, is listed.
    let dir = scratch("model-fails");
    let input = dir.join("scan.jpg");
    std::fs::write(&input, jpeg(None)).unwrap();
    let w = dir.join("words");
    std::fs::create_dir_all(&w).unwrap();
    let reading = serde_json::json!({
        "coords": "px", "width": 300, "height": 100,
        "words": [{ "text": "", "box": [0, 0, 300, 100], "conf": -1 }]
    });
    std::fs::write(w.join("scan.json"), reading.to_string()).unwrap();
    let home = dir.join("fdoc-home");
    unusable_model(&home);
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_fdoc"))
            .arg("convert")
            .arg(&input)
            .args(["-f", "doco"])
            .args(extra)
            .env("FDOC_HOME", &home)
            .env_remove("FDOC_TIER_RESULTS")
            .env_remove("FDOC_OCR_MODELS")
            .output()
            .unwrap()
    };
    let out = run(&["--ocr-words", w.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("the configured model reads it"), "{err}");
    assert!(
        err.contains("warning: scan: the configured model could not read it:"),
        "{err}"
    );
    assert!(err.contains("This output is missing it"), "{err}");
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        document(&doc)["doc:ocrReadings"]["@value"],
        serde_json::json!([{ "pageIndex": 0, "crop": "full", "words": 0 }]),
        "{doc}"
    );
    assert!(document(&doc).get("doc:unreadPages").is_some(), "{doc}");
    // Without OCR, the model failing is the conversion's failure, as it was.
    assert!(!run(&[]).status.success());
    let _ = std::fs::remove_dir_all(dir);
}
