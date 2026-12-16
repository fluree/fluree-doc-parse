//! Every format over the repository's public fixtures (the fuzz seeds,
//! `fuzz/seeds/`, made by `fuzz/make_seeds.py`): told by its bytes and its
//! name, and read, or handed to its own reader.

use fluree_doc_read::{detect, read_any, Hint, Kind, Options, ReadError};
use std::path::{Path, PathBuf};

fn seed(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds")
        .join(path)
}

/// Each fixture, the reader it goes to, and a word its text holds where
/// this crate reads it. The `.xlsb` seeds are all bound cases, a workbook
/// past what a document may take, so the one here is refused by the
/// `.xlsb` reader, which is what shows it went there. The seeds of the `detect` target, and of the `csv`
/// one, open with a byte that picks the target's option (a name, a
/// delimiter); the others are files as they are, so these are taken from
/// each format's own directory, a CSV seed less its first byte.
const FIXTURES: &[(&str, Kind, Option<&str>)] = &[
    ("markdown/seed.md", Kind::Markdown, Some("Title")),
    (
        "text/seed.txt",
        Kind::Text,
        Some("Controller and processor"),
    ),
    ("text/seed_markdown.txt", Kind::Text, None),
    ("text/seed_1252.txt", Kind::Text, None),
    ("text/seed_bom.txt", Kind::Text, None),
    ("html/seed.html", Kind::Html, None),
    ("html/seed_latin1.html", Kind::Html, None),
    ("docx/seed_text.docx", Kind::Docx, None),
    ("pptx/seed_deck.pptx", Kind::Pptx, None),
    ("xlsx/seed_sheet.xlsx", Kind::Xlsx, None),
    ("csv/seed.csv", Kind::Csv, Some("quoted, with comma")),
    ("csv/seed_semi.csv", Kind::Csv, None),
    ("csv/seed_utf16.csv", Kind::Csv, None),
    ("xls/seed_sheet.xls", Kind::Xls, None),
    ("doc/seed_text.doc", Kind::Doc, None),
    ("odf/seed_text.odt", Kind::Odf, None),
    ("odf/seed_sheet.ods", Kind::Odf, None),
    ("odf/seed_deck.odp", Kind::Odf, None),
    (
        "xlsb/xlsb_text_near.xlsb",
        Kind::Xlsb,
        Some("workbook too large"),
    ),
    ("ppt/ppt_ok.ppt", Kind::Ppt, None),
    ("rtf/seed_text.rtf", Kind::Rtf, None),
    ("epub/seed.epub", Kind::Epub, Some("Chapter Two")),
    ("mhtml/seed.mht", Kind::Mhtml, Some("Opens in May")),
    ("mhtml/seed_frames.mht", Kind::Mhtml, Some("Second sheet")),
    ("pdf/seed_text.pdf", Kind::Pdf, None),
    ("xps/seed.xps", Kind::Xps, None),
    ("email/seed.eml", Kind::Email, None),
    ("email/seed.msg", Kind::Email, None),
    ("email/seed_winmail.dat", Kind::Email, None),
    ("image/seed.png", Kind::Image, None),
    ("image/seed_rotated.jpg", Kind::Image, None),
    ("image/seed_pages.tif", Kind::Image, None),
];

/// A fixture's bytes, as a file holds them.
fn bytes(path: &str) -> Vec<u8> {
    let mut b = std::fs::read(seed(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    if path.starts_with("csv/") {
        b.remove(0);
    }
    b
}

#[test]
fn every_fixture_goes_to_its_reader_and_reads() {
    for &(path, kind, holds) in FIXTURES {
        let bytes = bytes(path);
        let name = Path::new(path).file_name().unwrap();
        let hint = Hint::named(name);
        assert_eq!(detect(&bytes, &hint), kind, "{path}");
        match read_any(bytes, &hint, &Options::default()) {
            Ok(reading) => {
                assert!(kind.is_read_here(), "{path}");
                let text = fluree_doc_model::to_text(&reading.elements);
                assert!(!text.trim().is_empty(), "{path}: no text");
                if let Some(word) = holds {
                    assert!(text.contains(word), "{path}: {text}");
                }
            }
            Err(ReadError::OwnReader(k)) => {
                assert_eq!(k, kind, "{path}");
                assert!(!kind.is_read_here(), "{path}");
            }
            // The `.xlsb` reader's own refusal of a bound case.
            Err(e @ ReadError::Reader(_)) if kind == Kind::Xlsb => {
                assert!(e.to_string().contains(holds.unwrap()), "{path}: {e}");
            }
            Err(e) => panic!("{path}: {e}"),
        }
    }
}

#[test]
fn a_file_with_a_signature_is_told_without_its_name() {
    // An e-mail is told by its headers, or its compound file's streams.
    for &(path, kind, _) in FIXTURES {
        let signed = matches!(
            kind,
            Kind::Pdf
                | Kind::Image
                | Kind::Docx
                | Kind::Pptx
                | Kind::Xlsx
                | Kind::Xls
                | Kind::Doc
                | Kind::Ppt
                | Kind::Odf
                | Kind::Xlsb
                | Kind::Xps
                | Kind::Rtf
                | Kind::Epub
                | Kind::Mhtml
                | Kind::Email
        );
        let bytes = bytes(path);
        // A web page by its content where nothing names it; a name says
        // which text format it is where the content does not.
        if kind == Kind::Html {
            assert_eq!(detect(&bytes, &Hint::default()), kind, "{path}");
            continue;
        }
        if !signed {
            continue;
        }
        assert_eq!(detect(&bytes, &Hint::default()), kind, "{path}");
        // Nor does a wrong name change it.
        assert_eq!(detect(&bytes, &Hint::named("renamed.txt")), kind, "{path}");
    }
}

#[test]
fn a_transcript_is_told_by_its_content_and_read_a_turn_a_paragraph() {
    let vtt = b"WEBVTT\n\n00:00:01.000 --> 00:00:04.000\n<v Ada>The pilot starts in May.\n\n\
                00:00:05.000 --> 00:00:07.000\n<v Sam>And runs to June.\n";
    for hint in [
        Hint::default(),
        Hint::named("call.txt"),
        Hint::named("call.vtt"),
    ] {
        assert_eq!(detect(vtt, &hint), Kind::Transcript);
    }
    let reading = read_any(vtt.to_vec(), &Hint::default(), &Options::default()).unwrap();
    let text = fluree_doc_model::to_text(&reading.elements);
    assert!(text.contains("The pilot starts in May."), "{text}");
    assert!(text.contains("And runs to June."), "{text}");
}

#[test]
fn a_format_no_reader_reads_is_refused_by_name() {
    let e = read_any(
        b"PK\x03\x04".to_vec(),
        &Hint::named("deck.key"),
        &Options::default(),
    )
    .unwrap_err();
    assert!(matches!(e, ReadError::Unsupported(_)), "{e}");
    assert!(e.to_string().contains("Apple Keynote"), "{e}");
}

/// A file sent with an XML `Content-Type` is read as its name and content
/// say, as one sent with none is: a record or a media asset is handed back
/// for the record reader, an Office document saved as XML is refused, and
/// an XHTML page is read as a page, not as its tags.
#[test]
fn an_xml_media_type_is_read_as_its_name_and_content_say() {
    let typed = |name: &'static str| Hint {
        name: Some(Path::new(name)),
        media_type: Some("application/xml"),
    };
    let read = |data: &[u8], hint: &Hint| read_any(data.to_vec(), hint, &Options::default());
    let asset = std::fs::read(seed("record/seed.axf")).unwrap();
    let record = std::fs::read(seed("record/seed.xml")).unwrap();
    for (data, name) in [(&asset, "clip.axf"), (&record, "data.xml")] {
        let e = read(data, &typed(name)).unwrap_err();
        assert!(matches!(e, ReadError::OwnReader(Kind::Pdf)), "{name}: {e}");
    }
    let word = b"<?xml version=\"1.0\"?>\n\
        <w:wordDocument xmlns:w=\"http://schemas.microsoft.com/office/word/2003/wordml\">\
        <w:body/></w:wordDocument>";
    let e = read(word, &typed("report.xml")).unwrap_err();
    assert!(
        e.to_string().contains("a Word document saved as XML"),
        "{e}"
    );
    let xhtml = b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Text</p></body></html>";
    let hint = Hint {
        name: Some(Path::new("page.xml")),
        media_type: Some("text/xml"),
    };
    let text = fluree_doc_model::to_text(&read(xhtml, &hint).unwrap().elements);
    assert_eq!(text.trim(), "Text");
}

/// The record fuzz target's seeds (`fuzz/seeds/record/`): each sent to the
/// PDF reader by `detect`, its name naming no reader, and from there to the
/// record reader, plan or not (with none, where the PDF reader refuses it
/// first): by its name, or as standard input by its content.
#[test]
fn a_record_s_seeds_go_to_the_record_reader() {
    use fluree_doc_read::{route, Route};
    for name in ["seed.xml", "seed_1252.xml", "seed.json", "seed.axf"] {
        let bytes = std::fs::read(seed(&format!("record/{name}"))).unwrap();
        for hint in [Hint::named(name), Hint::named("-"), Hint::default()] {
            let kind = detect(&bytes, &hint);
            assert_eq!(kind, Kind::Pdf, "{name}");
            assert_eq!(route(&bytes, &hint, kind, true), Route::Record, "{name}");
            assert_eq!(route(&bytes, &hint, kind, false), Route::Record, "{name}");
        }
        // Named as a format another reader takes, it goes to that reader
        // with no plan, as it did before records were.
        let hint = Hint::named("seed.txt");
        let kind = detect(&bytes, &hint);
        assert_eq!(kind, Kind::Text, "{name}");
        assert_eq!(route(&bytes, &hint, kind, false), Route::Kind, "{name}");
    }
}

#[test]
fn a_page_declared_xhtml_is_read_as_xml_means_it() {
    let page = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title/></head>\
                <body><p>Text</p></body></html>";
    let read = |hint: &Hint| {
        let read = fluree_doc_read::read_any(page.into(), hint, &Options::default()).unwrap();
        fluree_doc_model::to_text(&read.elements)
    };
    assert_eq!(read(&Hint::named("page.xhtml")).trim(), "Text");
    let typed = Hint {
        media_type: Some("application/xhtml+xml; charset=utf-8"),
        ..Hint::default()
    };
    assert_eq!(read(&typed).trim(), "Text");
    // Named `.html`, it is HTML, whose `<title/>` opens a title.
    assert_eq!(read(&Hint::named("page.html")).trim(), "");
}

#[test]
fn text_in_an_undeclared_legacy_encoding_is_read_in_the_one_it_is_in() {
    // `Договор поставки` in Windows-1251: as text, as a page that names no
    // charset and as a table.
    let line = b"\xc4\xee\xe3\xee\xe2\xee\xf0 \xef\xee\xf1\xf2\xe0\xe2\xea\xe8";
    let page = [b"<html><body><p>".as_slice(), line, b"</p></body></html>"].concat();
    let table = [b"N;".as_slice(), line, b"\n1;", line, b"\n"].concat();
    for (name, bytes) in [
        ("contract.txt", line.to_vec()),
        ("contract.html", page),
        ("contract.csv", table),
    ] {
        let reading = read_any(bytes, &Hint::named(name), &Options::default()).unwrap();
        let text = fluree_doc_model::to_text(&reading.elements);
        assert!(text.contains("Договор поставки"), "{name}: {text}");
    }
}

#[test]
fn an_xml_file_read_as_text_is_decoded_by_its_declaration() {
    for (label, bytes, text) in [
        ("ISO-8859-2", &b"Za\xbf\xf3\xb3\xe6"[..], "Zażółć"),
        ("windows-1250", b"\xa3\xf3d\x9f", "Łódź"),
        ("Shift_JIS", b"\x93\x8c\x8b\x9e", "東京"),
    ] {
        let head = format!("<?xml version=\"1.0\" encoding=\"{label}\"?>\n<r><v>");
        let xml = [head.as_bytes(), bytes, b"</v></r>\n"].concat();
        // Named by an extension no reader takes, or named as nothing and
        // opening with a line end. (Named `.xml`, it is a record's.)
        for (name, xml) in [
            ("data.xsd", xml.clone()),
            ("data", [b"\n", &xml[..]].concat()),
        ] {
            let reading = read_any(xml, &Hint::named(name), &Options::default()).unwrap();
            let read = fluree_doc_model::to_text(&reading.elements);
            assert!(
                read.contains(&format!("<v>{text}</v>")),
                "{label} {name}: {read}"
            );
        }
    }
}

#[test]
fn what_a_book_leaves_out_is_handed_back() {
    // The seed's spine names a page set apart and an SVG page.
    let reading = read_any(
        bytes("epub/seed.epub"),
        &Hint::named("book.epub"),
        &Options::default(),
    )
    .unwrap();
    assert_eq!(
        reading.left_out,
        [
            "pages set apart from the reading order",
            "pages that are images or SVG"
        ]
    );
}
