//! What `read` and `read_with` hand back beside the text: the errors they
//! refuse a file with, the pictures they list unread or have read, and the
//! comments they keep when asked.

use fluree_doc_read::{read, Hint, Kind, Options, ReadError};
use std::path::Path;

fn seed(path: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds")
        .join(path);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Each message of `e`'s chain of sources, as `{:#}` and an error report
/// print them.
fn chain(e: &ReadError) -> Vec<String> {
    let mut out = Vec::new();
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(c) = cause {
        out.push(c.to_string());
        cause = c.source();
    }
    out
}

#[test]
fn a_reader_s_error_is_said_once_in_a_chain_of_sources() {
    // Not a package: the DOCX reader's own words, and nothing after them.
    let e = read(
        b"PK\x03\x04 not a zip".to_vec(),
        Kind::Docx,
        &Hint::default(),
        &Options::default(),
    )
    .unwrap_err();
    assert!(matches!(e, ReadError::Reader(_)), "{e}");
    assert_eq!(chain(&e), [e.to_string()]);
    // Markdown that is not UTF-8: its message says where, once.
    let e = read(
        b"# Title\n\xff".to_vec(),
        Kind::Markdown,
        &Hint::default(),
        &Options::default(),
    )
    .unwrap_err();
    assert!(matches!(e, ReadError::NotUtf8(_)), "{e}");
    assert_eq!(chain(&e), [e.to_string()]);
}

#[test]
fn a_document_past_its_budget_says_the_bound_once_and_gives_it() {
    use fluree_doc_model::budget::within;
    let refused = |data: Vec<u8>, kind: Kind| {
        within(64 << 10, || {
            read(data, kind, &Hint::default(), &Options::default()).unwrap_err()
        })
    };
    let markdown = "A paragraph of words.\n\n".repeat(20_000).into_bytes();
    for (e, reader) in [
        // The `.xlsb` seed is a workbook past what a document may take
        // even at the default budget.
        (
            read(
                seed("xlsb/xlsb_text_near.xlsb"),
                Kind::Xlsb,
                &Hint::default(),
                &Options::default(),
            )
            .unwrap_err(),
            true,
        ),
        (refused(seed(DOCX), Kind::Docx), true),
        (refused(markdown, Kind::Markdown), false),
    ] {
        assert_eq!(matches!(e, ReadError::Reader(_)), reader, "{e}");
        assert_eq!(matches!(e, ReadError::TooLarge { .. }), !reader, "{e}");
        // The message says the bound, and nothing after it says it again.
        let bound = e.limit_passed().unwrap_or_else(|| panic!("{e}"));
        assert_eq!(e.to_string().matches(&bound.to_string()).count(), 1, "{e}");
        assert_eq!(chain(&e), [e.to_string()]);
    }
}

#[test]
fn a_document_refused_for_another_reason_passed_no_bound() {
    let e = read(
        b"PK\x03\x04 not a zip".to_vec(),
        Kind::Docx,
        &Hint::default(),
        &Options::default(),
    )
    .unwrap_err();
    assert!(e.limit_passed().is_none(), "{e}");
    let e = read(Vec::new(), Kind::Pdf, &Hint::default(), &Options::default()).unwrap_err();
    assert!(e.limit_passed().is_none(), "{e}");
}

#[test]
fn a_hint_and_options_are_built_from_outside_the_crate() {
    use fluree_doc_read::detect;
    // Known by its type only: the type says what the content cannot.
    let typed = Hint::default().with_media_type("text/csv; charset=utf-8");
    assert_eq!(typed.name, None);
    assert_eq!(typed.media_type, Some("text/csv; charset=utf-8"));
    assert_eq!(detect(b"a,b\n1,2\n", &typed), Kind::Csv);
    // Named and typed: the name is kept, and wins.
    let both = Hint::named("notes.md").with_media_type("text/plain");
    assert_eq!(both.name, Some(Path::new("notes.md")));
    assert_eq!(both.media_type, Some("text/plain"));
    assert_eq!(detect(b"words", &both), Kind::Markdown);
    assert!(Options::default().with_comments(true).comments);
    assert!(
        !Options::default()
            .with_comments(true)
            .with_comments(false)
            .comments
    );
}

/// The DOCX seed places one picture, `word/media/image1.png`, and carries
/// a reviewer's comment.
const DOCX: &str = "docx/seed_text.docx";

#[test]
fn read_lists_each_picture_unread_with_no_images_reader() {
    let reading = read(
        seed(DOCX),
        Kind::Docx,
        &Hint::default(),
        &Options::default(),
    )
    .unwrap();
    let unread = &reading.notes.unread_images;
    assert!(!unread.is_empty(), "no picture listed");
    let figures: Vec<&str> = reading
        .elements
        .iter()
        .filter_map(|e| e.figure.as_deref())
        .collect();
    for u in unread {
        assert_eq!(u.reason, "NotRead", "{u:?}");
        assert_eq!(u.part, "word/media/image1.png", "{u:?}");
        assert!(u.image.starts_with('m'), "{u:?}");
        assert!(figures.contains(&u.figure.as_str()), "{u:?} {figures:?}");
    }
    // Once for each figure drawing it, and no more.
    assert_eq!(unread.len(), figures.len(), "{unread:?}");
    assert!(reading.notes.ocr.is_empty());
}

/// What a reviewer's comment reads as, in each format that carries one.
fn comments(path: &str, kind: Kind, options: &Options) -> Vec<String> {
    let reading = read(seed(path), kind, &Hint::default(), options).unwrap();
    reading
        .elements
        .iter()
        .filter(|e| e.evidence == "comment")
        .map(|e| e.text.clone())
        .collect()
}

#[test]
fn comments_are_kept_only_when_asked_for() {
    for (path, kind) in [
        (DOCX, Kind::Docx),
        ("odf/seed_text.odt", Kind::Odf),
        ("rtf/seed_text.rtf", Kind::Rtf),
    ] {
        let kept = comments(path, kind, &Options::default().with_comments(true));
        assert!(!kept.is_empty(), "{path}: no comment kept");
        assert!(
            kept.iter().all(|t| !t.trim().is_empty()),
            "{path}: {kept:?}"
        );
        let left = comments(path, kind, &Options::default());
        assert!(left.is_empty(), "{path}: {left:?}");
    }
}

/// An [`ImagesReader`] that reads each picture as `seen <part>`, and keeps
/// what it was handed.
#[derive(Default)]
struct Reads {
    heads: Vec<Vec<u8>>,
    lengths: Vec<usize>,
}

impl fluree_doc_read::ImagesReader for Reads {
    fn read(
        &mut self,
        media: Vec<fluree_doc_model::Media>,
        head: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        _: &mut fluree_doc_model::budget::Budget,
    ) -> fluree_doc_read::ImagesRead {
        let mut out = fluree_doc_read::ImagesRead::default();
        for picture in fluree_doc_model::pictures(media) {
            // Nothing outside the file is read.
            let Some(part) = picture.source.part() else {
                continue;
            };
            self.heads.push(head(part).unwrap());
            self.lengths.push(bytes(part).unwrap().len());
            let text = format!("seen {part}");
            let read = vec![fluree_doc_model::Element::new(
                "paragraph",
                text,
                "test",
                "ocr",
            )];
            out.read.extend(picture.after_each_figure(read));
            out.ocr.push(fluree_doc_model::OcrReading {
                page: None,
                image: Some(picture.tag()),
                crop: "full".into(),
                engine: Some("test".into()),
                words: 2,
                mean_confidence: None,
                min_confidence: None,
                set_aside: None,
            });
        }
        out
    }
}

#[test]
fn read_with_places_what_its_images_reader_read_after_each_figure() {
    let mut images = Reads::default();
    let reading = fluree_doc_read::read_with(
        seed(DOCX),
        Kind::Docx,
        &Hint::default(),
        &Options::default(),
        &mut images,
    )
    .unwrap();
    // The reader was handed the picture's first bytes and all of them.
    assert_eq!(images.heads.len(), 1);
    assert!(
        images.heads[0].starts_with(b"\x89PNG"),
        "{:?}",
        images.heads
    );
    assert!(images.lengths[0] >= images.heads[0].len());
    // What it read follows each figure, and nothing is listed unread.
    let els = &reading.elements;
    let figure = els
        .iter()
        .position(|e| e.figure.is_some())
        .expect("a figure");
    let seen = els
        .iter()
        .position(|e| e.text == "seen word/media/image1.png")
        .expect("the picture's reading");
    assert!(figure < seen, "reading at {seen}, figure at {figure}");
    assert!(
        reading.notes.unread_images.is_empty(),
        "{:?}",
        reading.notes.unread_images
    );
    assert_eq!(reading.notes.ocr.len(), 1);
    assert_eq!(reading.notes.ocr[0].engine.as_deref(), Some("test"));
}

/// The seeds of the formats whose pictures are listed as a DOCX's are, each
/// with its kind and the part its one picture is.
const PLACED: &[(&str, Kind, &str)] = &[
    ("pptx/seed_deck.pptx", Kind::Pptx, "ppt/media/image1.png"),
    (
        "odf/seed_text.odt",
        Kind::Odf,
        "Pictures/10000000000000080000000603F7E715.png",
    ),
    (
        "odf/seed_deck.odp",
        Kind::Odf,
        "Pictures/10000000000000080000000603F7E715.png",
    ),
];

#[test]
fn each_formats_picture_is_listed_unread_with_no_images_reader() {
    for &(path, kind, part) in PLACED {
        let reading = read(seed(path), kind, &Hint::default(), &Options::default()).unwrap();
        let figures: Vec<&str> = reading
            .elements
            .iter()
            .filter(|e| e.kind == "doco:Figure")
            .filter_map(|e| e.figure.as_deref())
            .collect();
        assert!(!figures.is_empty(), "{path}: no figure");
        let unread = &reading.notes.unread_images;
        assert_eq!(unread.len(), figures.len(), "{path}: {unread:?}");
        for u in unread {
            assert_eq!(
                (u.reason.as_str(), u.part.as_str()),
                ("NotRead", part),
                "{path}"
            );
            assert!(figures.contains(&u.figure.as_str()), "{path}: {u:?}");
        }
    }
}

#[test]
fn each_formats_picture_is_read_after_its_figure() {
    for &(path, kind, part) in PLACED {
        let mut images = Reads::default();
        let reading = fluree_doc_read::read_with(
            seed(path),
            kind,
            &Hint::default(),
            &Options::default(),
            &mut images,
        )
        .unwrap();
        assert!(images.heads[0].starts_with(b"\x89PNG"), "{path}");
        let els = &reading.elements;
        let seen = format!("seen {part}");
        let read = els
            .iter()
            .position(|e| e.text == seen)
            .unwrap_or_else(|| panic!("{path}: no reading"));
        assert_eq!(els[read - 1].kind, "doco:Figure", "{path}");
        assert!(reading.notes.unread_images.is_empty(), "{path}");
        assert_eq!(reading.notes.ocr.len(), 1, "{path}");
    }
}

#[test]
fn a_web_archives_picture_is_read_after_its_figure_and_one_it_lacks_is_listed() {
    let archive = seed("mhtml/seed.mht");
    let (hint, options) = (Hint::default(), Options::default());
    let reading = read(archive.clone(), Kind::Mhtml, &hint, &options).unwrap();
    let unread: Vec<(&str, &str)> = (reading.notes.unread_images.iter())
        .map(|u| (u.reason.as_str(), u.part.as_str()))
        .collect();
    let part = "https://example.com/x.png";
    assert_eq!(
        unread,
        [
            ("NotRead", part),
            ("NotRead", part),
            ("NotRead", "/gone.png"),
        ]
    );
    let mut images = Reads::default();
    let reading =
        fluree_doc_read::read_with(archive, Kind::Mhtml, &hint, &options, &mut images).unwrap();
    assert_eq!(images.heads.len(), 1);
    assert!(images.heads[0].starts_with(b"\x89PNG"));
    let els = &reading.elements;
    let seen = format!("seen {part}");
    let after: Vec<usize> = (1..els.len()).filter(|&i| els[i].text == seen).collect();
    assert_eq!(after.len(), 2, "{els:#?}");
    assert!(after.iter().all(|&i| els[i - 1].kind == "doco:Figure"));
    assert_eq!(els[after[0] - 1].text, "Logo");
    assert_eq!(reading.left_out, ["the pages in its frames"]);
}

#[test]
fn a_books_picture_is_read_after_each_figure_and_nothing_outside_it_is() {
    let book = seed("epub/seed.epub");
    let reading = read(
        book.clone(),
        Kind::Epub,
        &Hint::default(),
        &Options::default(),
    )
    .unwrap();
    let unread: Vec<(&str, &str)> = reading
        .notes
        .unread_images
        .iter()
        .map(|u| (u.reason.as_str(), u.part.as_str()))
        .collect();
    let part = "OEBPS/images/site plan.png";
    // Each figure, by the picture it draws: the one the book holds, then
    // what its pages name outside it, by the name they give.
    assert_eq!(
        unread,
        [
            ("NotRead", part),
            ("NotRead", part),
            ("NotRead", "../../../etc/passwd"),
            ("NotRead", "https://example.org/a.png"),
        ]
    );
    // The one picture the book holds read once, its text after both figures.
    let mut images = Reads::default();
    let reading = fluree_doc_read::read_with(
        book,
        Kind::Epub,
        &Hint::default(),
        &Options::default(),
        &mut images,
    )
    .unwrap();
    assert_eq!(images.heads.len(), 1);
    assert!(images.heads[0].starts_with(b"\x89PNG"));
    let els = &reading.elements;
    let seen = format!("seen {part}");
    let after: Vec<usize> = (1..els.len()).filter(|&i| els[i].text == seen).collect();
    assert_eq!(after.len(), 2, "{els:#?}");
    assert!(after.iter().all(|&i| els[i - 1].kind == "doco:Figure"));
    assert_eq!(els[after[0] - 1].text, "Site plan");
}

/// A DOCX of a paragraph, a picture drawn twice (`word/media/photo.jpg`,
/// `jpeg`) and a paragraph.
fn docx_with_photo(jpeg: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let picture = "<w:p><w:r><w:drawing><wp:inline><wp:docPr id=\"1\" name=\"Picture 1\"/><a:graphic><a:graphicData>\
         <pic:pic><pic:blipFill><a:blip r:embed=\"rId7\"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>\
         </wp:inline></w:drawing></w:r></w:p>";
    let body = format!(
        "<w:document xmlns:w=\"w\" xmlns:a=\"a\" xmlns:r=\"r\" xmlns:wp=\"wp\" xmlns:pic=\"pic\"><w:body>\
         <w:p><w:r><w:t>Our harbour.</w:t></w:r></w:p>{picture}\
         <w:p><w:r><w:t>Seen again.</w:t></w:r></w:p>{picture}\
         <w:p><w:r><w:t>That is all.</w:t></w:r></w:p></w:body></w:document>"
    );
    let rels = format!(
        "<Relationships><Relationship Id=\"rId7\" Type=\"{rel}/image\" \
         Target=\"media/photo.jpg\"/></Relationships>"
    );
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("word/document.xml", body.as_bytes()),
        ("word/_rels/document.xml.rels", rels.as_bytes()),
        ("word/media/photo.jpg", jpeg),
    ] {
        z.start_file(name, opts).unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap();
    buf.into_inner()
}

/// A JPEG of a photograph, as far as the probe can tell: gradients under
/// noise, 768 × 576.
fn photo_jpeg() -> Vec<u8> {
    use fluree_doc_vision::{Layout, Pixels};
    let (w, h) = (1600u32, 1200u32);
    let mut seed = 0x2545_f491_u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed % 48) as u8
    };
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            data.push((x * 200 / w) as u8 + noise());
            data.push((y * 200 / h) as u8 + noise());
            data.push(((x + y) * 200 / (w + h)) as u8 + noise());
        }
    }
    let image =
        fluree_doc_image::describe::encode(Pixels::new(w, h, Layout::Rgb8, data).unwrap()).unwrap();
    assert_eq!(image.mime, "image/jpeg");
    image.bytes
}

/// A model that describes every picture alike.
struct Describes;

impl fluree_doc_image::describe::Describer for Describes {
    fn model(&self) -> Option<String> {
        Some("a-model".into())
    }
    fn describe(
        &self,
        _: &fluree_doc_image::describe::Image,
        _: &str,
    ) -> fluree_doc_image::describe::Answer {
        Ok(Some("A photograph of a harbour at dusk.".into()))
    }
}

/// An [`ImagesReader`] that reads no text and describes each picture, as
/// `fdoc convert --describe-images` does with its configured model.
struct Describing;

impl fluree_doc_read::ImagesReader for Describing {
    fn read(
        &mut self,
        media: Vec<fluree_doc_model::Media>,
        _: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        _: &mut fluree_doc_model::budget::Budget,
    ) -> fluree_doc_read::ImagesRead {
        use fluree_doc_image::describe;
        let asked = describe::picture_requests(
            media,
            bytes,
            &Default::default(),
            &describe::Options::default(),
        );
        assert!(asked.declined.is_empty(), "{:?}", asked.declined);
        let described = describe::describe_with(asked.requests, &Describes);
        let mut out = fluree_doc_read::ImagesRead::default();
        out.read.extend(
            (described.elements.into_iter())
                .filter_map(|e| Some((e.describes.as_deref()?.clone(), vec![e]))),
        );
        out.descriptions = described.readings;
        out
    }
}

#[test]
fn a_picture_described_is_described_after_each_figure_drawing_it() {
    let reading = fluree_doc_read::read_with(
        docx_with_photo(&photo_jpeg()),
        Kind::Docx,
        &Hint::default(),
        &Options::default(),
        &mut Describing,
    )
    .unwrap();
    let els = &reading.elements;
    let shape: Vec<(&str, &str)> = els
        .iter()
        .map(|e| (e.kind.as_str(), e.text.as_str()))
        .collect();
    let d = (
        fluree_doc_model::DESCRIPTION,
        "A photograph of a harbour at dusk.",
    );
    assert_eq!(
        shape,
        [
            ("doco:Paragraph", "Our harbour."),
            ("doco:Figure", ""),
            d,
            ("doco:Paragraph", "Seen again."),
            ("doco:Figure", ""),
            d,
            ("doco:Paragraph", "That is all."),
        ]
    );
    assert_eq!(els[2].describes.as_deref(), els[1].figure.as_ref());
    assert_eq!(els[5].describes.as_deref(), els[4].figure.as_ref());
    // Read once: one reading, of what was sent.
    let r = &reading.notes.descriptions;
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].image.as_deref(), Some("m1"));
    assert_eq!(r[0].sent.mime, "image/jpeg");
    assert_eq!((r[0].sent.width, r[0].sent.height), (Some(768), Some(576)));
    // In the text, the description is its own block, after its figure.
    let text = fluree_doc_model::to_text(els);
    assert!(
        text.contains("Our harbour.\n\nA photograph of a harbour at dusk.\n\nSeen again."),
        "{text}"
    );
}

/// The package `data` with the part `name` holding `bytes`, its other parts
/// as they are.
fn with_part(data: &[u8], name: &str, bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut from = zip::ZipArchive::new(std::io::Cursor::new(data)).unwrap();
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
    assert!(found, "no part {name}");
    to.finish().unwrap();
    buf.into_inner()
}

#[test]
fn each_formats_picture_is_described_after_its_figures_as_a_docxs_is() {
    let photo = photo_jpeg();
    let book = ("epub/seed.epub", Kind::Epub, "OEBPS/images/site plan.png");
    for &(path, kind, part) in PLACED.iter().chain([&book]) {
        let file = with_part(&seed(path), part, &photo);
        // The figures drawing the picture, as they are listed unread; the
        // book's others draw nothing it holds.
        let plain = read(file.clone(), kind, &Hint::default(), &Options::default()).unwrap();
        let drawing: Vec<String> = (plain.notes.unread_images.iter())
            .filter(|u| u.part == part)
            .map(|u| u.figure.clone())
            .collect();
        assert!(!drawing.is_empty(), "{path}");
        assert!(plain.notes.descriptions.is_empty(), "{path}");
        let reading = fluree_doc_read::read_with(
            file,
            kind,
            &Hint::default(),
            &Options::default(),
            &mut Describing,
        )
        .unwrap();
        // One reading, whatever the figures: the picture is sent once.
        let r = &reading.notes.descriptions;
        assert_eq!(r.len(), 1, "{path}: {r:?}");
        assert_eq!(r[0].figure.as_ref(), Some(&drawing[0]), "{path}");
        assert_eq!(r[0].model.as_deref(), Some("a-model"), "{path}");
        assert_eq!((r[0].sent.width, r[0].sent.height), (Some(768), Some(576)));
        // A description after each figure drawing it, on its page, and none
        // elsewhere; what it does not add is as without it.
        let (described, rest): (Vec<_>, Vec<_>) = (reading.elements.iter().enumerate())
            .partition(|(_, e)| e.kind == fluree_doc_model::DESCRIPTION);
        let after: Vec<String> = described
            .iter()
            .map(|&(i, d)| {
                let figure = &reading.elements[i - 1];
                assert_eq!(figure.kind, "doco:Figure", "{path}");
                assert_eq!(
                    (d.describes.as_deref(), d.page),
                    (figure.figure.as_ref(), figure.page),
                    "{path}"
                );
                assert_eq!(d.text, "A photograph of a harbour at dusk.", "{path}");
                d.describes.as_deref().unwrap().clone()
            })
            .collect();
        assert_eq!(after, drawing, "{path}");
        let said = |e: &fluree_doc_model::Element| (e.kind.clone(), e.text.clone(), e.page);
        assert_eq!(
            rest.iter().map(|(_, e)| said(e)).collect::<Vec<_>>(),
            plain.elements.iter().map(said).collect::<Vec<_>>(),
            "{path}"
        );
    }
}
