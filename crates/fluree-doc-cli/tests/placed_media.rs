//! `fdoc convert` on the pictures a PPTX, an OpenDocument file, an EPUB, a
//! web archive and an XPS document place: each a figure, its image read as a
//! DOCX picture's is, the words read in it after the figure. Words come from a
//! sidecar (`--ocr-words`); no engine is run and no model is called.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fdoc-placed-media-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A fuzz seed, a small file of its format with a picture.
fn seed(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds")
        .join(path)
}

/// `fdoc convert input -f format`, with `extra`, in a home of its own.
fn convert(dir: &Path, input: &Path, format: &str, extra: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .arg("convert")
        .arg(input)
        .args(["-f", format])
        .args(extra)
        .env("FDOC_HOME", dir.join("home"))
        .env("HOME", dir.join("home"))
        .env("XDG_CONFIG_HOME", dir.join("home"))
        .env_remove("FDOC_OCR_WORDS")
        .env_remove("FDOC_TIER_RESULTS")
        .output()
        .unwrap()
}

/// Words read in the picture `<stem>_<tag>`, written for `--ocr-words`.
fn words(dir: &Path, name: &str, text: &str) {
    let reading = serde_json::json!({
        "width": 300, "height": 100,
        "words": [{ "text": text, "box": [20, 30, 200, 50] }]
    });
    std::fs::write(dir.join(format!("{name}.json")), reading.to_string()).unwrap();
}

/// The document node of a DoCO graph.
fn document(doco: &[u8]) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_slice(doco).unwrap();
    v["@graph"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["@type"] == "foaf:Document")
        .unwrap()
        .clone()
}

/// What `doc:unreadImages` lists, as (figure, part, reason).
fn unread(doc: &serde_json::Value) -> Vec<(String, String, String)> {
    doc["doc:unreadImages"]["@value"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|u| {
                    let s = |k: &str| u[k].as_str().unwrap().to_string();
                    (s("figure"), s("part"), s("reason"))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn each_formats_picture_is_read_after_its_figure_or_listed_unread() {
    // Each with what the output reads before the picture's words: its
    // figure's text, or the slide's first line where the picture says
    // nothing of itself.
    for (path, stem, before) in [
        ("pptx/seed_deck.pptx", "seed_deck", "Seed deck title"),
        ("odf/seed_text.odt", "seed_text", "A small picture"),
        ("odf/seed_deck.odp", "seed_deck", "Logo"),
        ("epub/seed.epub", "seed", "Site plan"),
        ("mhtml/seed.mht", "seed", "Logo"),
        ("mhtml/seed_frames.mht", "seed_frames", "Chart"),
        ("xps/seed.xps", "seed", "Seed logo"),
    ] {
        let dir = scratch(&path.replace('/', "-"));
        let input = dir.join(Path::new(path).file_name().unwrap());
        std::fs::copy(seed(path), &input).unwrap();
        // Nothing asked to read it: listed, and said on stderr.
        let out = convert(&dir, &input, "doco", &[]);
        assert!(
            out.status.success(),
            "{path}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("image(s) in the document were not read"),
            "{path}: {err}"
        );
        let listed = unread(&document(&out.stdout));
        assert!(
            listed.iter().any(|(_, _, reason)| reason == "NotRead"),
            "{path}: {listed:?}"
        );
        // Read, its words follow its figure, and it is no longer listed.
        let ocr = dir.join("words");
        std::fs::create_dir_all(&ocr).unwrap();
        words(&ocr, &format!("{stem}_m1"), "Quarterly revenue grew");
        let out = convert(
            &dir,
            &input,
            "text",
            &["--ocr-words".as_ref(), ocr.as_os_str()],
        );
        assert!(
            out.status.success(),
            "{path}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        let (at, read) = (
            text.find(before)
                .unwrap_or_else(|| panic!("{path}: {text}")),
            text.find("Quarterly revenue grew")
                .unwrap_or_else(|| panic!("{path}: {text}")),
        );
        assert!(at < read, "{path}: {text}");
        let out = convert(
            &dir,
            &input,
            "doco",
            &["--ocr-words".as_ref(), ocr.as_os_str()],
        );
        let still = unread(&document(&out.stdout));
        assert!(
            still.iter().all(|(_, _, reason)| reason != "NotRead"),
            "{path}: {still:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_books_image_outside_it_is_never_read() {
    let dir = scratch("epub-outside");
    let input = dir.join("seed.epub");
    std::fs::copy(seed("epub/seed.epub"), &input).unwrap();
    // A file the path would climb to, were it resolved on the disk.
    let ocr = dir.join("words");
    std::fs::create_dir_all(&ocr).unwrap();
    for tag in ["m2", "m3"] {
        words(&ocr, &format!("seed_{tag}"), "never read");
    }
    let out = convert(
        &dir,
        &input,
        "doco",
        &["--ocr-words".as_ref(), ocr.as_os_str()],
    );
    assert!(out.status.success());
    let listed = unread(&document(&out.stdout));
    let outside: Vec<(&str, &str)> = listed
        .iter()
        .filter(|(_, part, _)| !part.starts_with("OEBPS/"))
        .map(|(_, part, reason)| (part.as_str(), reason.as_str()))
        .collect();
    assert_eq!(
        outside,
        [
            ("../../../etc/passwd", "Missing"),
            ("https://example.org/a.png", "Missing")
        ]
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("(outside the file)"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_web_archives_images_are_read_from_it_alone_by_what_they_hold() {
    let dir = scratch("mhtml");
    // Beside the archive, a file its sources name: never opened.
    std::fs::write(dir.join("near.png"), png(8, 6)).unwrap();
    let near = format!("file://{}", dir.join("near.png").display());
    let input = dir.join("page.mht");
    // Each part's declared type is not its own.
    let mut archive = format!(
        "From: <Saved by Blink>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/related; boundary=\"B\"\r\n\r\n--B\r\n\
         Content-Type: text/html\r\nContent-Location: https://example.com/a/p.htm\r\n\r\n\
         <html><head><base href=\"../img/\"></head><body><p>Shown</p>\
         <img src=\"a.png\"><img src=\"/img/a.png\"><img src=\"cid:text\">\
         <img src=\"near.png\"><img src=\"{near}\"></body></html>\r\n\
         --B\r\nContent-Type: image/jpeg\r\nContent-Location: https://example.com/img/a.png\r\n\r\n"
    )
    .into_bytes();
    archive.extend(png(8, 6));
    archive.extend(
        b"\r\n--B\r\nContent-Type: image/png\r\nContent-ID: <text>\r\n\r\nthis part holds no image\r\n--B--\r\n",
    );
    std::fs::write(&input, archive).unwrap();
    let ocr = dir.join("words");
    std::fs::create_dir_all(&ocr).unwrap();
    for n in 1..=5 {
        words(&ocr, &format!("page_m{n}"), &format!("read as m{n}"));
    }
    let with: [&std::ffi::OsStr; 2] = ["--ocr-words".as_ref(), ocr.as_os_str()];
    let out = convert(&dir, &input, "doco", &with);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    let listed = unread(&document(&out.stdout));
    let listed: Vec<(&str, &str)> = (listed.iter())
        .map(|(_, part, reason)| (part.as_str(), reason.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            ("cid:text", "UnsupportedFormat"),
            ("near.png", "Missing"),
            (near.as_str(), "Missing")
        ]
    );
    // Drawn twice, read once, its words after each figure.
    let out = convert(&dir, &input, "text", &with);
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.matches("read as m1").count(), 2, "{text}");
    assert_eq!(text.matches("read as").count(), 2, "{text}");
    // `render-routed` writes it under the name its reading takes.
    let crops = dir.join("crops");
    let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .args(["dev", "render-routed"])
        .arg(&input)
        .arg(&crops)
        .env("HOME", dir.join("home"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let manifest = std::fs::read_to_string(crops.join("manifest.jsonl")).unwrap();
    let records: Vec<serde_json::Value> = (manifest.lines())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(records.len(), 1, "{manifest}");
    assert_eq!(records[0]["png"], "page_m1.png");
    assert_eq!(records[0]["part"], "https://example.com/img/a.png");
    assert!(crops.join("page_m1.png").is_file());
    let _ = std::fs::remove_dir_all(dir);
}

/// A PNG of `w` × `h` grey pixels.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::GrayImage::from_pixel(w, h, image::Luma([200u8]))
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// A PNG whose header states `w` × `h` pixels, and whose data holds a
/// byte: its size is read, and decoding it would take what it states.
fn png_header(w: u32, h: u32) -> Vec<u8> {
    let chunk = |kind: &[u8], data: &[u8]| {
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
        out
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]);
    // A zlib stream of one stored block holding one zero byte.
    let idat = [
        0x78, 0x01, 0x01, 0x01, 0x00, 0xFE, 0xFF, 0x00, 0x00, 0x01, 0x00, 0x01,
    ];
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    out.extend(chunk(b"IHDR", &ihdr));
    out.extend(chunk(b"IDAT", &idat));
    out.extend(chunk(b"IEND", &[]));
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// An XPS document of one page: a line of text, then each of `pictures`
/// (part, top) drawn 120 × 90 below it, holding `parts`.
fn xps(pictures: &[(&str, f64)], parts: &[(&str, Vec<u8>)]) -> Vec<u8> {
    xps_pages(&[pictures], parts)
}

/// An XPS document of a page for each of `pages`, as [`xps`] makes one.
fn xps_pages(pages: &[&[(&str, f64)]], parts: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let pages: Vec<String> = pages.iter().map(|p| text_page(p)).collect();
    xps_of(&pages, parts)
}

/// A page of a line of text, then each of `pictures` (part, top) drawn
/// 120 × 90 below it, beside a column of text.
fn text_page(pictures: &[(&str, f64)]) -> String {
    let paths: String = pictures
        .iter()
        .map(|(part, y)| {
            format!(
                "<Path Data=\"M 48,{y} L 168,{y} L 168,{b} L 48,{b} Z\"><Path.Fill>\
                 <ImageBrush ImageSource=\"{part}\" Viewbox=\"0,0,8,6\" ViewboxUnits=\"Absolute\" \
                 Viewport=\"48,{y},120,90\" ViewportUnits=\"Absolute\"/></Path.Fill></Path>",
                b = y + 90.0
            )
        })
        .collect();
    // A page of text beside them, so the router reads it as text: no
    // crop of the page is cut from them.
    let body: String = (0..30)
        .map(|i| {
            format!(
                "<Glyphs OriginX=\"400\" OriginY=\"{}\" FontRenderingEmSize=\"12\" \
                 UnicodeString=\"Line {i} of the body text beside the figures\"/>",
                100 + i * 20
            )
        })
        .collect();
    format!(
        "<FixedPage xmlns=\"http://schemas.microsoft.com/xps/2005/06\" Width=\"816\" Height=\"1056\">\
         <Glyphs OriginX=\"48\" OriginY=\"60\" FontRenderingEmSize=\"12\" UnicodeString=\"The figures below\"/>\
         {paths}{body}</FixedPage>"
    )
}

/// An XPS document of `pages` (each a `FixedPage`), holding `parts`.
fn xps_of(pages: &[String], parts: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let contents: String = (0..pages.len())
        .map(|i| format!("<PageContent Source=\"/p{i}.fpage\"/>"))
        .collect();
    let mut all: Vec<(String, Vec<u8>)> = vec![
        (
            "_rels/.rels".into(),
            b"<Relationships><Relationship Id=\"R0\" Type=\"http://schemas.microsoft.com/xps/2005/06/fixedrepresentation\" Target=\"/s.fdseq\"/></Relationships>".to_vec(),
        ),
        (
            "s.fdseq".into(),
            b"<FixedDocumentSequence><DocumentReference Source=\"/d.fdoc\"/></FixedDocumentSequence>".to_vec(),
        ),
        (
            "d.fdoc".into(),
            format!("<FixedDocument>{contents}</FixedDocument>").into_bytes(),
        ),
    ];
    for (i, page) in pages.iter().enumerate() {
        all.push((format!("p{i}.fpage"), page.clone().into_bytes()));
    }
    all.extend(parts.iter().map(|(n, b)| (n.to_string(), b.clone())));
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    for (name, body) in &all {
        z.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(body).unwrap();
    }
    z.finish().unwrap();
    buf.into_inner()
}

#[test]
fn an_xps_pictures_are_read_once_each_and_a_missing_or_huge_one_said() {
    let dir = scratch("xps-hostile");
    let input = dir.join("doc.xps");
    // One image drawn twice, one the package does not hold, one whose
    // header states more pixels than a document may have read.
    std::fs::write(
        &input,
        xps(
            &[
                ("/a.png", 100.0),
                ("/gone.png", 200.0),
                ("/a.png", 300.0),
                ("/huge.png", 400.0),
            ],
            &[
                ("a.png", png(8, 6)),
                ("huge.png", png_header(60_000, 60_000)),
            ],
        ),
    )
    .unwrap();
    let ocr = dir.join("words");
    std::fs::create_dir_all(&ocr).unwrap();
    for tag in ["m1", "m2", "m3", "m4"] {
        words(&ocr, &format!("doc_{tag}"), &format!("read as {tag}"));
    }
    let out = convert(
        &dir,
        &input,
        "doco",
        &["--ocr-words".as_ref(), ocr.as_os_str()],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let listed = unread(&document(&out.stdout));
    let listed: Vec<(&str, &str)> = listed
        .iter()
        .map(|(_, part, reason)| (part.as_str(), reason.as_str()))
        .collect();
    assert_eq!(
        listed,
        [("gone.png", "Failed"), ("huge.png", "PastAllowance")]
    );
    let out = convert(
        &dir,
        &input,
        "text",
        &["--ocr-words".as_ref(), ocr.as_os_str()],
    );
    let text = String::from_utf8(out.stdout).unwrap();
    // The image drawn twice read once, by its first figure's name, its
    // words after each figure.
    assert_eq!(text.matches("read as m1").count(), 2, "{text}");
    assert!(!text.contains("read as m3"), "{text}");
    assert!(text.find("The figures below").unwrap() < text.find("read as m1").unwrap());
    assert!(!text.contains("read as m4"), "{text}");
    // Cropped as `convert` reads them: the image drawn twice once, the one
    // missing and the one past what a document may have read not at all,
    // its pixels never decoded.
    let crops = dir.join("crops");
    let out = Command::new(env!("CARGO_BIN_EXE_fdoc"))
        .args(["dev", "render-routed"])
        .arg(&input)
        .arg(&crops)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let manifest = std::fs::read_to_string(crops.join("manifest.jsonl")).unwrap();
    let media: Vec<serde_json::Value> = manifest
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .filter(|r| r["kind"] == "media")
        .collect();
    assert_eq!(media.len(), 1, "{manifest}");
    assert_eq!(media[0]["png"], "doc_m1.png");
    assert_eq!(
        media[0]["figures"],
        serde_json::json!(["figure-0-1", "figure-0-3"])
    );
    assert_eq!(media[0]["part"], "a.png");
    assert!(crops.join("doc_m1.png").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_xps_figure_keeps_its_name_whatever_pages_are_converted() {
    let dir = scratch("xps-pages");
    let input = dir.join("doc.xps");
    std::fs::write(
        &input,
        xps_pages(
            &[&[("/a.png", 100.0)], &[("/b.png", 100.0)]],
            &[("a.png", png(8, 6)), ("b.png", png(8, 6))],
        ),
    )
    .unwrap();
    let ocr = dir.join("words");
    std::fs::create_dir_all(&ocr).unwrap();
    words(&ocr, "doc_m1", "read on page one");
    words(&ocr, "doc_m2", "read on page two");
    // The second page alone: its picture is still the document's second.
    let out = convert(
        &dir,
        &input,
        "text",
        &[
            "--pages".as_ref(),
            "2".as_ref(),
            "--ocr-words".as_ref(),
            ocr.as_os_str(),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("read on page two"), "{text}");
    assert!(!text.contains("read on page one"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A screen capture's pixels: rows of dark marks on white, which the pixel
/// probe takes for text, and over the floor a model is sent.
fn screen(w: u32, h: u32) -> Vec<u8> {
    let img = image::GrayImage::from_fn(w, h, |x, y| {
        let ink = (y / 4) % 3 == 0 && (x / 3) % 2 == 0;
        image::Luma([if ink { 20 } else { 250 }])
    });
    let mut out = Vec::new();
    image::DynamicImage::ImageLuma8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// The package or web archive `bytes`, each PNG it holds replaced by `image`, its part's
/// name kept: a picture's format is told by its content.
fn with_pictures(bytes: &[u8], image: &[u8]) -> Vec<u8> {
    use std::io::{Read, Write};
    if !bytes.starts_with(b"PK") {
        // A web archive, its image a line of base64.
        use base64::Engine;
        let image = base64::engine::general_purpose::STANDARD.encode(image);
        let archive = std::str::from_utf8(bytes).unwrap();
        let lines = archive.split("\r\n").map(|line| match line {
            png if png.starts_with("iVBOR") => image.as_str(),
            other => other,
        });
        return lines.collect::<Vec<_>>().join("\r\n").into_bytes();
    }
    let mut from = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut to = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..from.len() {
        let mut part = from.by_index(i).unwrap();
        let mut body = Vec::new();
        part.read_to_end(&mut body).unwrap();
        if body.starts_with(b"\x89PNG") {
            body = image.to_vec();
        }
        // An OpenDocument file's and a book's `mimetype` is stored as it is.
        let options =
            zip::write::SimpleFileOptions::default().compression_method(part.compression());
        to.start_file(part.name().unwrap(), options).unwrap();
        to.write_all(&body).unwrap();
    }
    to.finish().unwrap().into_inner()
}

#[test]
fn a_gif_a_bmp_and_a_webp_a_document_places_are_read_as_a_png_is() {
    // One capture in each format, placed in each kind of file: read by
    // OCR's words, listed with the same reason, and sent the model, as the
    // PNG is. A model is configured whose key it cannot use, so nothing
    // leaves the machine.
    let shot = image::load_from_memory(&screen(600, 200))
        .unwrap()
        .to_rgb8();
    let as_format = |format| {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(shot.clone())
            .write_to(&mut std::io::Cursor::new(&mut out), format)
            .unwrap();
        out
    };
    use image::ImageFormat::{Bmp, Gif, Png, WebP};
    for path in [
        "pptx/seed_deck.pptx",
        "odf/seed_text.odt",
        "odf/seed_deck.odp",
        "epub/seed.epub",
        "mhtml/seed.mht",
        "xps/seed.xps",
    ] {
        let dir = scratch(&format!("formats-{}", path.replace('/', "-")));
        let input = dir.join(Path::new(path).file_name().unwrap());
        let stem = input.file_stem().unwrap().to_str().unwrap().to_string();
        let package = std::fs::read(seed(path)).unwrap();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let config = home.join("config.toml");
        let key = home.join("key.json");
        std::fs::write(&key, "{}").unwrap();
        let ocr = dir.join("words");
        std::fs::create_dir_all(&ocr).unwrap();
        words(&ocr, &format!("{stem}_m1"), "Quarterly revenue grew");
        let read = |format| {
            std::fs::write(&input, with_pictures(&package, &as_format(format))).unwrap();
            let run = |format: &str, extra: &[&std::ffi::OsStr]| {
                let out = convert(&dir, &input, format, extra);
                let err = String::from_utf8_lossy(&out.stderr).into_owned();
                assert!(out.status.success(), "{path}: {err}");
                (out.stdout, err)
            };
            let _ = std::fs::remove_file(&config);
            let (plain, _) = run("doco", &[]);
            let (text, _) = run("text", &["--ocr-words".as_ref(), ocr.as_os_str()]);
            std::fs::write(
                &config,
                format!(
                    "mode = \"vlm\"\n[escalation]\nprovider = \"gemini\"\n\
                     [escalation.gemini]\ncredentials = {:?}\n",
                    key.to_str().unwrap()
                ),
            )
            .unwrap();
            let none = dir.join("no-words");
            std::fs::create_dir_all(&none).unwrap();
            let (_, sent) = run("text", &["--ocr-words".as_ref(), none.as_os_str()]);
            (
                unread(&document(&plain)),
                String::from_utf8(text).unwrap(),
                sent.matches("the configured model").count(),
            )
        };
        let png = read(Png);
        assert!(png.1.contains("Quarterly revenue grew"), "{path}: {png:?}");
        assert!(png.2 > 0, "{path}: {png:?}");
        for format in [Gif, Bmp, WebP] {
            assert_eq!(read(format), png, "{path}: {format:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn an_xps_documents_pages_and_figures_are_sent_the_model_within_one_limit() {
    // A page that is a picture, then a page of text with a screenshot on
    // it, each sent the model as it is; a model configured whose key it
    // cannot use, so nothing leaves the machine, and one image a document.
    let dir = scratch("xps-max-crops");
    let input = dir.join("doc.xps");
    let pictured = "<FixedPage xmlns=\"http://schemas.microsoft.com/xps/2005/06\" Width=\"816\" Height=\"1056\">\
        <Path Data=\"M 0,0 L 816,0 L 816,1056 L 0,1056 Z\"><Path.Fill><ImageBrush ImageSource=\"/scan.png\" \
        Viewbox=\"0,0,600,800\" ViewboxUnits=\"Absolute\" Viewport=\"0,0,816,1056\" ViewportUnits=\"Absolute\"/>\
        </Path.Fill></Path></FixedPage>"
        .to_string();
    std::fs::write(
        &input,
        xps_of(
            &[pictured, text_page(&[("/shot.png", 100.0)])],
            &[
                ("scan.png", screen(600, 800)),
                ("shot.png", screen(600, 200)),
            ],
        ),
    )
    .unwrap();
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let key = home.join("key.json");
    std::fs::write(&key, "{}").unwrap();
    let config = |max: usize| {
        format!(
            "mode = \"vlm\"\n[escalation]\nprovider = \"gemini\"\nmax_crops = {max}\n\
             [escalation.gemini]\ncredentials = {:?}\n",
            key.to_str().unwrap()
        )
    };
    let words = dir.join("no-words");
    std::fs::create_dir_all(&words).unwrap();
    let run = || {
        let out = convert(
            &dir,
            &input,
            "text",
            &["--ocr-words".as_ref(), words.as_os_str()],
        );
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    // With room for both, both are sent: the page, then the figure's image.
    std::fs::write(home.join("config.toml"), config(2)).unwrap();
    let err = run();
    assert_eq!(err.matches("the configured model").count(), 2, "{err}");
    // With room for one, the page takes it and the figure's image is not
    // sent: the limit is the document's.
    std::fs::write(home.join("config.toml"), config(1)).unwrap();
    let err = run();
    assert_eq!(err.matches("the configured model").count(), 1, "{err}");
    assert!(
        err.contains("1 image(s) not sent to the model, past `escalation.max_crops` (1)"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_xps_documents_pages_past_max_crops_are_counted_in_a_note() {
    // Two pages that are pictures and room for one: the second is not
    // sent, and a note says so, as it says of a figure's image. A model is
    // configured whose key it cannot use, so nothing leaves the machine.
    let dir = scratch("xps-pages-max-crops");
    let input = dir.join("doc.xps");
    let pictured = |part: &str| {
        format!(
            "<FixedPage xmlns=\"http://schemas.microsoft.com/xps/2005/06\" Width=\"816\" Height=\"1056\">\
             <Path Data=\"M 0,0 L 816,0 L 816,1056 L 0,1056 Z\"><Path.Fill><ImageBrush ImageSource=\"/{part}\" \
             Viewbox=\"0,0,600,800\" ViewboxUnits=\"Absolute\" Viewport=\"0,0,816,1056\" ViewportUnits=\"Absolute\"/>\
             </Path.Fill></Path></FixedPage>"
        )
    };
    std::fs::write(
        &input,
        xps_of(
            &[pictured("one.png"), pictured("two.png")],
            &[("one.png", screen(600, 800)), ("two.png", screen(600, 800))],
        ),
    )
    .unwrap();
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let key = home.join("key.json");
    std::fs::write(&key, "{}").unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!(
            "mode = \"vlm\"\n[escalation]\nprovider = \"gemini\"\nmax_crops = 1\n\
             [escalation.gemini]\ncredentials = {:?}\n",
            key.to_str().unwrap()
        ),
    )
    .unwrap();
    let words = dir.join("no-words");
    std::fs::create_dir_all(&words).unwrap();
    let out = convert(
        &dir,
        &input,
        "text",
        &["--ocr-words".as_ref(), words.as_os_str()],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert_eq!(err.matches("the configured model").count(), 1, "{err}");
    assert!(
        err.contains(
            "note: doc: 1 image(s) not sent to the model, past `escalation.max_crops` (1)"
        ),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
