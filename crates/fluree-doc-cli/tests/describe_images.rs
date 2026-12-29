//! `fdoc convert --describe-images`: which pictures are sent to be
//! described, read on their own, placed in a DOCX, a PPTX, an OpenDocument
//! file, an EPUB or an XPS document, drawn in a PDF. No model
//! is called: the one configured has a key it cannot use, so each picture
//! sent comes back dropped (`failed`), and `-v` says what was to be sent.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fdoc-describe-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A configuration home with a model reader configured whose key it cannot
/// use, so nothing leaves the machine.
fn model_home(dir: &Path) -> PathBuf {
    let home = dir.join("model-home");
    std::fs::create_dir_all(&home).unwrap();
    let key = home.join("key.json");
    std::fs::write(&key, "{}").unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "mode = \"deterministic\"\n[escalation]\nprovider = \"gemini\"\n\
             [escalation.gemini]\ncredentials = {:?}\n",
            key.to_str().unwrap()
        ),
    )
    .unwrap();
    home
}

/// `fdoc convert <input> <args>` with the configuration in `home`: the exit
/// code, stdout and stderr.
fn run(input: &Path, home: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .arg("convert")
        .arg(input)
        .args(args)
        .env("FDOC_HOME", home)
        .env_remove("FDOC_MODE")
        .env_remove("FDOC_OCR_WORDS")
        .env_remove("FDOC_TIER_RESULTS")
        .env_remove("FDOC_OCR_MODELS")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A picture a run was about to send, as `-v` says each on stderr
/// (`note: photo_p0_full: to describe: image/jpeg, 768 × 576 pixels, …`).
#[derive(Debug, PartialEq)]
struct Sent {
    /// The document's stem and the picture's name.
    image: String,
    mime: String,
    width: u32,
    height: u32,
}

fn sent(err: &str) -> Vec<Sent> {
    err.lines()
        .filter_map(|l| l.strip_prefix("note: ")?.split_once(": to describe: "))
        .map(|(image, what)| {
            let mut parts = what.split(", ");
            let mime = parts.next().unwrap().to_string();
            let size = parts.next().unwrap().strip_suffix(" pixels").unwrap();
            let (w, h) = size.split_once(" × ").unwrap();
            Sent {
                image: image.to_string(),
                mime,
                width: w.parse().unwrap(),
                height: h.parse().unwrap(),
            }
        })
        .collect()
}

/// The descriptions of a DoCO graph, and that it lists no reading of an
/// answer dropped, which every one here is.
fn descriptions(doco: &str) -> usize {
    let v: serde_json::Value = serde_json::from_str(doco).unwrap();
    let graph = v["@graph"].as_array().unwrap();
    assert!(!doco.contains("doc:descriptionReadings\":{"), "{doco}");
    graph
        .iter()
        .filter(|n| n["@type"] == "doc:Description")
        .count()
}

/// An image of `w` × `h` pixels, encoded as `format`: a photograph's
/// gradients under noise, or, `text`, lines of dark marks on white.
fn image(w: u32, h: u32, text: bool, format: image::ImageFormat) -> Vec<u8> {
    let mut seed = 0x2545_f491_u32;
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let n = (seed % 48) as u8;
        if text {
            let ink = (12..24).contains(&(y % 40)) && x % 10 < 6 && x < w * 3 / 4;
            image::Rgb(if ink { [30, 30, 30] } else { [245, 245, 245] })
        } else {
            image::Rgb([
                (x * 200 / w) as u8 + n,
                (y * 200 / h) as u8 + n,
                ((x + y) * 200 / (w + h)) as u8 + n,
            ])
        }
    });
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), format)
        .unwrap();
    out
}

#[test]
fn describing_with_no_reader_configured_is_an_error_that_says_so() {
    let dir = scratch("none");
    let input = dir.join("photo.png");
    std::fs::write(&input, image(800, 600, false, image::ImageFormat::Png)).unwrap();
    let home = dir.join("empty-home");
    std::fs::create_dir_all(&home).unwrap();
    let (code, out, err) = run(&input, &home, &["--describe-images"]);
    assert_eq!(code, 2, "{err}");
    assert!(out.is_empty());
    assert!(err.contains("--describe-images"), "{err}");
    assert!(err.contains("no provider is set"), "{err}");
    assert!(err.contains("fdoc config gemini"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn describing_and_calling_no_model_contradict_each_other() {
    let dir = scratch("no-escalate");
    let home = model_home(&dir);
    let input = dir.join("photo.png");
    std::fs::write(&input, image(800, 600, false, image::ImageFormat::Png)).unwrap();
    let args = ["--describe-images", "--no-escalate", "-v"];
    let (code, out, err) = run(&input, &home, &args);
    assert_eq!(code, 2, "{err}");
    assert!(out.is_empty());
    assert!(err.contains("cannot be used with"), "{err}");
    assert!(sent(&err).is_empty(), "{err}");
    // Each alone is taken.
    let (code, _, err) = run(&input, &home, &["--describe-images", "-v"]);
    assert_eq!((code, sent(&err).len()), (0, 1), "{err}");
    let (code, _, err) = run(&input, &home, &["--no-escalate", "-v"]);
    assert_eq!((code, sent(&err).len()), (0, 0), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_picture_attached_to_an_email_is_described_as_on_its_own() {
    let dir = scratch("attached");
    let home = model_home(&dir);
    let photo = image(1200, 900, false, image::ImageFormat::Jpeg);
    let mut mail = b"From: a@example.org\r\nTo: b@example.org\r\nSubject: Harbour\r\n\
        MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix-7\"\r\n\r\n\
        --mix-7\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee the picture.\r\n\
        --mix-7\r\nContent-Type: image/jpeg; name=\"c.jpg\"\r\n\
        Content-Disposition: attachment; filename=\"c.jpg\"\r\n\
        Content-Transfer-Encoding: binary\r\n\r\n"
        .to_vec();
    mail.extend(photo);
    mail.extend(b"\r\n--mix-7--\r\n");
    let input = dir.join("mail.eml");
    std::fs::write(&input, mail).unwrap();
    let saved = dir.join("saved");
    let carried = [
        "--attachments",
        saved.to_str().unwrap(),
        "--parse-attachments",
        "-v",
    ];
    let (code, _, err) = run(
        &input,
        &home,
        &[&["--describe-images"], &carried[..]].concat(),
    );
    assert_eq!(code, 0, "{err}");
    let asked = sent(&err);
    assert_eq!(asked.len(), 1, "{err}");
    assert_eq!(
        (asked[0].image.as_str(), asked[0].width),
        ("c_p0_full", 768)
    );
    assert!(err.contains("1 of 1 attached file(s) converted"), "{err}");
    // With nothing to read it nor asked to describe it, it is left out.
    let (_, _, err) = run(&input, &home, &carried);
    assert!(err.contains("c.jpg: no reader"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_photograph_read_on_its_own_is_sent_shrunk_and_one_of_text_is_not() {
    let dir = scratch("bare");
    let home = model_home(&dir);
    let photo = dir.join("photo.png");
    std::fs::write(&photo, image(2000, 1500, false, image::ImageFormat::Png)).unwrap();
    let args = ["-f", "doco", "--describe-images", "-v"];
    let (code, out, err) = run(&photo, &home, &args);
    assert_eq!(code, 0, "{err}");
    let only = Sent {
        image: "photo_p0_full".into(),
        mime: "image/jpeg".into(),
        width: 768,
        height: 576,
    };
    assert_eq!(sent(&err), [only]);
    assert!(
        err.contains("1 description asked of a model was dropped (failed)"),
        "{err}"
    );
    // The reader could not be opened: no description, said once on stderr.
    assert_eq!(descriptions(&out), 0);
    assert!(err.contains("1 picture(s) to describe"), "{err}");
    assert!(
        err.contains("warning: photo: no picture described: "),
        "{err}"
    );
    assert!(!err.contains("photo_p0_full: no description"), "{err}");
    // Without the flag, no reading is asked for.
    let (_, _, err) = run(&photo, &home, &["-f", "doco", "-v"]);
    assert!(!err.contains("to describe"), "{err}");
    // A page of text is OCR's.
    let scan = dir.join("scan.png");
    std::fs::write(&scan, image(1700, 2200, true, image::ImageFormat::Png)).unwrap();
    let (code, _, err) = run(&scan, &home, &args);
    assert_eq!(code, 0, "{err}");
    assert!(sent(&err).is_empty(), "{err}");
    // No OCR read it: its lines of text, as the probe measures them, say so.
    assert!(
        err.contains("not described: its lines of text hold"),
        "{err}"
    );
    assert!(err.contains("text, left to OCR"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The words an engine read in a picture of `w` × `h` pixels, as `fdoc
/// ocr` writes them: `lines` lines of 40 characters, each 40 pixels high,
/// down its left side, all read at `conf`.
fn words(w: u32, h: u32, lines: usize, conf: f64) -> String {
    let words: Vec<String> = (0..lines)
        .map(|i| {
            let y = 40 + 45 * i;
            format!(
                "{{\"text\":\"the quarterly report of the board {i:>6}\",\"box\":[40,{y},{},{}],\"conf\":{conf}}}",
                w * 9 / 10,
                y + 40
            )
        })
        .collect();
    format!(
        "{{\"coords\":\"px\",\"width\":{w},\"height\":{h},\"words\":[{}]}}",
        words.join(",")
    )
}

#[test]
fn where_ocr_read_a_picture_its_reading_decides_what_is_text() {
    let dir = scratch("after-ocr");
    let home = model_home(&dir);
    let words_dir = dir.join("words");
    std::fs::create_dir_all(&words_dir).unwrap();
    // A picture the probe finds no lines in, which OCR read as a page of
    // text: twenty lines over most of it, read surely. Not described.
    let page = dir.join("page.png");
    std::fs::write(&page, image(1200, 1000, false, image::ImageFormat::Png)).unwrap();
    std::fs::write(words_dir.join("page.json"), words(1200, 1000, 20, 0.99)).unwrap();
    let ocr = ["--ocr-words", words_dir.to_str().unwrap()];
    let args = [&["-f", "doco", "--describe-images", "-v"][..], &ocr[..]].concat();
    let (code, _, err) = run(&page, &home, &args);
    assert_eq!(code, 0, "{err}");
    assert!(sent(&err).is_empty(), "{err}");
    assert!(
        err.contains("not described: its OCR reading holds 20 words over"),
        "{err}"
    );
    // The same picture, its words read unsurely (a manuscript, a
    // photograph's grain): described, as it was without OCR.
    std::fs::write(words_dir.join("page.json"), words(1200, 1000, 20, 0.7)).unwrap();
    let (code, _, err) = run(&page, &home, &args);
    assert_eq!(code, 0, "{err}");
    assert_eq!(sent(&err).len(), 1, "{err}");
    // Without --describe-images, OCR's output is the same whatever the
    // decision would be.
    std::fs::write(words_dir.join("page.json"), words(1200, 1000, 20, 0.99)).unwrap();
    let plain = [&["-f", "doco", "-v"][..], &ocr[..]].concat();
    let (_, sure, err) = run(&page, &home, &plain);
    assert!(!err.contains("to describe"), "{err}");
    assert!(sure.contains("the quarterly report of the board"), "{sure}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A DOCX of a paragraph and, after it, a picture of each part of `parts`
/// (`(name, bytes)`), drawn in that order, the first part drawn twice.
fn docx(parts: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let picture = |i: usize| {
        format!(
            "<w:p><w:r><w:drawing><wp:inline><wp:docPr id=\"{i}\" name=\"Picture {i}\"/><a:graphic><a:graphicData>\
             <pic:pic><pic:blipFill><a:blip r:embed=\"rId{i}\"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>\
             </wp:inline></w:drawing></w:r></w:p>"
        )
    };
    let mut drawn: Vec<usize> = (1..=parts.len()).collect();
    drawn.push(1);
    let body = format!(
        "<w:document xmlns:w=\"w\" xmlns:a=\"a\" xmlns:r=\"r\" xmlns:wp=\"wp\" xmlns:pic=\"pic\"><w:body>\
         <w:p><w:r><w:t>See the pictures.</w:t></w:r></w:p>{}</w:body></w:document>",
        drawn.into_iter().map(picture).collect::<String>()
    );
    let rels: String = parts
        .iter()
        .enumerate()
        .map(|(i, (name, _))| {
            format!(
                "<Relationship Id=\"rId{}\" Type=\"{rel}/image\" Target=\"media/{name}\"/>",
                i + 1
            )
        })
        .collect();
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let opts = zip::write::SimpleFileOptions::default();
    z.start_file("word/document.xml", opts).unwrap();
    z.write_all(body.as_bytes()).unwrap();
    z.start_file("word/_rels/document.xml.rels", opts).unwrap();
    z.write_all(format!("<Relationships>{rels}</Relationships>").as_bytes())
        .unwrap();
    for (name, bytes) in parts {
        z.start_file(format!("word/media/{name}"), opts).unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap();
    buf.into_inner()
}

#[test]
fn a_documents_pictures_are_sent_once_each_and_its_icons_and_screens_are_not() {
    let dir = scratch("docx");
    let home = model_home(&dir);
    let input = dir.join("report.docx");
    std::fs::write(
        &input,
        docx(&[
            (
                "photo.jpg",
                image(1200, 900, false, image::ImageFormat::Jpeg),
            ),
            ("icon.png", image(64, 64, false, image::ImageFormat::Png)),
            (
                "screen.png",
                image(1000, 800, true, image::ImageFormat::Png),
            ),
            (
                "drawing.emf",
                b"\x01\x00\x00\x00 an EMF header, not decoded".to_vec(),
            ),
        ]),
    )
    .unwrap();
    let (code, out, err) = run(&input, &home, &["-f", "doco", "--describe-images", "-v"]);
    assert_eq!(code, 0, "{err}");
    // The photograph alone, once, though it is drawn twice.
    let sent = sent(&err);
    assert_eq!(sent.len(), 1, "{err}");
    assert_eq!((sent[0].image.as_str(), sent[0].width), ("report_m1", 768));
    assert!(err.contains("not written: figure-0-1."), "{err}");
    assert_eq!(descriptions(&out), 0);
    // Left out by choice, and quietly: no warning for the icon, the screen
    // or the drawing.
    let (_, _, err) = run(&input, &home, &["-f", "doco", "--describe-images"]);
    assert!(err.contains("1 picture(s) to describe"), "{err}");
    assert!(!err.contains("not described"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_pdfs_photograph_is_cut_from_its_page_and_sent() {
    let dir = scratch("pdf");
    let home = model_home(&dir);
    // A page of a line of text and a photograph 400 × 300 points, drawn
    // from 800 × 600 pixels.
    let (w, h) = (800u32, 600u32);
    let rgb = image::load_from_memory(&image(w, h, false, image::ImageFormat::Png))
        .unwrap()
        .to_rgb8()
        .into_raw();
    let content = "BT /F1 12 Tf 72 740 Td (Annual report of the harbour authority) Tj ET\n\
                   q 400 0 0 300 72 380 cm /Im0 Do Q";
    let pdf = common::pdf(
        &[(612.0, 792.0)],
        content,
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>",
        &[(
            "Im0".into(),
            format!(
                "/Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {}",
                rgb.len()
            ),
            rgb,
        )],
    );
    let input = dir.join("report.pdf");
    std::fs::write(&input, pdf).unwrap();
    let (code, out, err) = run(&input, &home, &["-f", "doco", "--describe-images", "-v"]);
    assert_eq!(code, 0, "{err}");
    let sent = sent(&err);
    assert_eq!(sent.len(), 1, "{out}\n{err}");
    assert_eq!(sent[0].image, "report_p0_d0");
    // Its description dropped, the figure it would have had is not made,
    // and nothing names it: the summary names the picture.
    assert!(err.contains("image p0_d0"), "{err}");
    assert!(!err.contains("figure-0-image0"), "{err}");
    // Cut at twice its size in points, with the crop's margin, then shrunk.
    assert_eq!(sent[0].width, 768);
    // Its description dropped, the page gains no figure for it.
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let figures = v["@graph"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["@type"] == "doco:Figure")
        .count();
    assert_eq!(figures, 0, "{out}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The fuzz seed `path` with its picture, the part `name`, holding `bytes`.
fn seed_with(path: &str, name: &str, bytes: &[u8]) -> Vec<u8> {
    let seed = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds")
        .join(path);
    let seed = std::fs::read(seed).unwrap();
    let mut from = zip::ZipArchive::new(std::io::Cursor::new(seed)).unwrap();
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut to = zip::ZipWriter::new(&mut buf);
    let mut found = false;
    for i in 0..from.len() {
        let part = from.by_index_raw(i).unwrap();
        if part.name().unwrap() == name {
            found = true;
            to.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            to.write_all(bytes).unwrap();
        } else {
            to.raw_copy_file(part).unwrap();
        }
    }
    assert!(found, "{path}: no part {name}");
    to.finish().unwrap();
    buf.into_inner()
}

/// Each format whose pictures are figures read as a DOCX's are: a seed of
/// it, and the part its picture is.
const PLACED: &[(&str, &str)] = &[
    ("pptx/seed_deck.pptx", "ppt/media/image1.png"),
    (
        "odf/seed_text.odt",
        "Pictures/10000000000000080000000603F7E715.png",
    ),
    (
        "odf/seed_deck.odp",
        "Pictures/10000000000000080000000603F7E715.png",
    ),
    ("epub/seed.epub", "OEBPS/images/site plan.png"),
    ("xps/seed.xps", "Resources/img.png"),
];

#[test]
fn each_formats_picture_is_sent_once_and_decided_as_a_docxs_is() {
    for &(path, part) in PLACED {
        let dir = scratch(&path.replace('/', "-"));
        let home = model_home(&dir);
        let input = dir.join(Path::new(path).file_name().unwrap());
        let stem = input.file_stem().unwrap().to_str().unwrap().to_string();
        // A photograph: sent once, shrunk, under its first figure's name.
        let photo = image(1200, 900, false, image::ImageFormat::Jpeg);
        std::fs::write(&input, seed_with(path, part, &photo)).unwrap();
        let args = ["-f", "doco", "--describe-images", "-v"];
        let (code, out, err) = run(&input, &home, &args);
        assert_eq!(code, 0, "{path}: {err}");
        let got = sent(&err);
        assert_eq!(got.len(), 1, "{path}: {out}\n{err}");
        assert_eq!(got[0].image, format!("{stem}_m1"), "{path}");
        assert_eq!(got[0].width, 768, "{path}");
        assert!(
            err.contains("dropped (failed), not written: figure-"),
            "{path}: {err}"
        );
        assert_eq!(descriptions(&out), 0, "{path}");
        // Without the flag, nothing is asked for.
        let (_, _, err) = run(&input, &home, &["-f", "doco", "-v"]);
        assert!(!err.contains("to describe"), "{path}: {err}");
        // OCR read it as a page of text: its reading decides, after it.
        let ocr = dir.join("words");
        std::fs::create_dir_all(&ocr).unwrap();
        std::fs::write(
            ocr.join(format!("{stem}_m1.json")),
            words(1200, 900, 18, 0.99),
        )
        .unwrap();
        let after = [&args[..], &["--ocr-words", ocr.to_str().unwrap()]].concat();
        let (code, _, err) = run(&input, &home, &after);
        assert_eq!(code, 0, "{path}: {err}");
        assert!(sent(&err).is_empty(), "{path}: {err}");
        assert!(
            err.contains("_m1: not described: its OCR reading holds 18 words over"),
            "{path}: {err}"
        );
        // A page of text no OCR read: its lines say so.
        let page = image(1000, 800, true, image::ImageFormat::Png);
        std::fs::write(&input, seed_with(path, part, &page)).unwrap();
        let (code, _, err) = run(&input, &home, &args);
        assert_eq!(code, 0, "{path}: {err}");
        assert!(sent(&err).is_empty(), "{path}: {err}");
        assert!(
            err.contains("_m1: not described: its lines of text hold"),
            "{path}: {err}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
