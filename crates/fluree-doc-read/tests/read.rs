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
            let part = picture.source.part().expect("a part of the package");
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

/// A model that describes every picture alike, and the prompts it was
/// sent.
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
/// `fdoc convert --describe-images` does with its configured model, in the
/// document's language; the prompts it sent.
#[derive(Default)]
struct Describing {
    options: fluree_doc_image::describe::Options,
    prompts: Vec<String>,
}

impl fluree_doc_read::ImagesReader for Describing {
    fn elements_read(&mut self, elements: &[fluree_doc_model::Element]) {
        self.options = self.options.in_language_of(elements);
    }

    fn read(
        &mut self,
        media: Vec<fluree_doc_model::Media>,
        _: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
        _: &mut fluree_doc_model::budget::Budget,
    ) -> fluree_doc_read::ImagesRead {
        use fluree_doc_image::describe;
        let asked = describe::picture_requests(media, bytes, &self.options);
        assert!(asked.declined.is_empty(), "{:?}", asked.declined);
        self.prompts
            .extend(asked.requests.iter().map(|r| r.prompt.clone()));
        let described = describe::describe_with(asked.requests, &Describes);
        let mut out = fluree_doc_read::ImagesRead::default();
        out.read.extend(
            (described.elements.into_iter()).filter_map(|e| Some((e.describes.clone()?, vec![e]))),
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
        &mut Describing::default(),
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
    assert_eq!(els[2].describes, els[1].figure);
    assert_eq!(els[5].describes, els[4].figure);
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

/// A PPTX of one slide: a paragraph of French, then a picture.
fn pptx_with_photo(jpeg: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let ns = "xmlns:a=\"a\" xmlns:p=\"p\" xmlns:r=\"r\"";
    let slide = format!(
        "<p:sld {ns}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Le port de la ville est \
         au bord de la mer et les bateaux qui sont dans le port partent avec la marée pour la \
         pêche du jour.</a:t></a:r></a:p></p:txBody></p:sp>\
         <p:pic><p:nvPicPr><p:cNvPr id=\"2\" name=\"Image\"/></p:nvPicPr>\
         <p:blipFill><a:blip r:embed=\"rId3\"/></p:blipFill></p:pic></p:spTree></p:cSld></p:sld>"
    );
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        (
            "ppt/presentation.xml",
            format!("<p:presentation {ns}><p:sldIdLst><p:sldId id=\"256\" r:id=\"rId1\"/></p:sldIdLst></p:presentation>")
                .into_bytes(),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            format!("<Relationships><Relationship Id=\"rId1\" Type=\"{rel}/slide\" Target=\"slides/slide1.xml\"/></Relationships>")
                .into_bytes(),
        ),
        ("ppt/slides/slide1.xml", slide.into_bytes()),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            format!("<Relationships><Relationship Id=\"rId3\" Type=\"{rel}/image\" Target=\"../media/photo.jpg\"/></Relationships>")
                .into_bytes(),
        ),
        ("ppt/media/photo.jpg", jpeg.to_vec()),
    ] {
        z.start_file(name, opts).unwrap();
        z.write_all(&bytes).unwrap();
    }
    z.finish().unwrap();
    buf.into_inner()
}

#[test]
fn a_decks_picture_is_described_in_the_decks_language() {
    let mut describing = Describing::default();
    let reading = fluree_doc_read::read_with(
        pptx_with_photo(&photo_jpeg()),
        Kind::Pptx,
        &Hint::default(),
        &Options::default(),
        &mut describing,
    )
    .unwrap();
    let kinds: Vec<&str> = reading.elements.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "doco:Paragraph",
            "doco:Figure",
            fluree_doc_model::DESCRIPTION
        ]
    );
    assert_eq!(reading.elements[2].describes, reading.elements[1].figure);
    assert_eq!(reading.notes.descriptions.len(), 1);
    assert_eq!(describing.prompts.len(), 1);
    assert!(
        describing.prompts[0].contains("Write in this language: French."),
        "{}",
        describing.prompts[0]
    );
}

#[test]
fn a_decks_picture_nothing_reads_is_listed_unread() {
    let reading = fluree_doc_read::read(
        pptx_with_photo(&photo_jpeg()),
        Kind::Pptx,
        &Hint::default(),
        &Options::default(),
    )
    .unwrap();
    assert_eq!(reading.notes.unread_images.len(), 1);
    assert_eq!(reading.notes.unread_images[0].figure, "figure-0-1");
}
