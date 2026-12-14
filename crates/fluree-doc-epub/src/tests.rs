use super::*;
use std::io::Write;

/// An EPUB of `files` (name, content), its `mimetype` first and stored, as
/// the format requires.
fn epub(files: &[(&str, &str)]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/epub+zip").unwrap();
    for (name, content) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(content.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    buf.into_inner()
}

const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

const OPF: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="id">urn:uuid:00000000-0000-4000-8000-000000000000</dc:identifier>
    <dc:title>A Sample   Book</dc:title>
    <dc:title>Its Subtitle</dc:title>
    <dc:creator>Ada Sample</dc:creator>
    <dc:creator>Sam Example</dc:creator>
    <dc:language>en</dc:language>
    <dc:date>2026-07-17</dc:date>
    <meta property="dcterms:modified">2026-12-01T10:00:00Z</meta>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="two" href="text/chapter%20two.xhtml" media-type="application/xhtml+xml"/>
    <item id="one" href="text/one.xhtml" media-type="application/xhtml+xml"/>
    <item id="note" href="text/note.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover" href="images/cover.svg" media-type="image/svg+xml"/>
    <item id="gone" href="text/missing.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="cover"/>
    <itemref idref="one"/>
    <itemref idref="note" linear="no"/>
    <itemref idref="gone"/>
    <itemref idref="unknown"/>
    <itemref idref="two"/>
  </spine>
</package>"#;

const ONE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head>
<body><h1>Chapter One</h1><p>The pilot starts in May.</p>
<ul><li>sign the order</li><li>book the kickoff</li></ul></body></html>"#;

const TWO: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Two</title></head>
<body><h1>Chapter Two</h1><p>It runs to June.</p>
<table><tr><th>Region</th><th>Amount</th></tr><tr><td>North</td><td>12</td></tr></table>
</body></html>"#;

const NOTE: &str = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
<p>An auxiliary footnote page.</p></body></html>"#;

fn sample() -> Vec<u8> {
    epub(&[
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", OPF),
        (
            "OEBPS/nav.xhtml",
            "<html><body><nav><ol><li>One</li></ol></nav></body></html>",
        ),
        ("OEBPS/text/chapter two.xhtml", TWO),
        ("OEBPS/text/one.xhtml", ONE),
        ("OEBPS/text/note.xhtml", NOTE),
        ("OEBPS/images/cover.svg", "<svg/>"),
    ])
}

#[test]
fn an_epub_is_told_by_its_mimetype() {
    assert!(is_epub(&sample()));
    // An OpenDocument file is a zip with a mimetype too, but another one.
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    z.start_file("mimetype", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(b"application/vnd.oasis.opendocument.text")
        .unwrap();
    z.finish().unwrap();
    assert!(!is_epub(&buf.into_inner()));
    assert!(!is_epub(b"PK\x03\x04 not a zip"));
    assert!(!is_epub(b"<html></html>"));
}

#[test]
fn the_spine_is_read_in_order_by_the_html_reader() {
    let (els, info) = parse_with_info(&sample()).unwrap();
    let text = fluree_doc_model::to_text(&els);
    // In the spine's order, not the manifest's; the page marked
    // `linear="no"`, the SVG cover, a page the archive does not hold and
    // an id the manifest does not have are left out.
    let one = text.find("Chapter One").expect(&text);
    let two = text.find("Chapter Two").expect(&text);
    assert!(one < two, "{text}");
    assert!(!text.contains("auxiliary"), "{text}");
    // Headings, list items and tables come out as the HTML reader makes
    // them.
    let titles: Vec<&str> = els
        .iter()
        .filter(|e| e.kind == "doco:SectionTitle")
        .map(|e| e.text.as_str())
        .collect();
    assert_eq!(titles, ["Chapter One", "Chapter Two"]);
    assert!(els.iter().any(|e| e.kind == "doc:ListItem"));
    let table = els.iter().find(|e| e.kind == "doco:Table").unwrap();
    assert_eq!(
        table.cells.as_ref().unwrap()[1],
        vec!["North".to_string(), "12".to_string()]
    );
    // One id space for the book, and the book's provenance.
    for (i, e) in els.iter().enumerate() {
        assert_eq!(e.id, format!("elem-{:05}", i + 1));
        assert_eq!(e.provenance, "epub");
        assert!(e.bbox.is_none());
    }
    assert_eq!(info.title.as_deref(), Some("A Sample Book"));
    assert_eq!(info.creators, ["Ada Sample", "Sam Example"]);
    assert_eq!(info.created.as_deref(), Some("2026-07-17"));
    assert_eq!(info.modified.as_deref(), Some("2026-12-01T10:00:00Z"));
}

#[test]
fn every_offset_resolves_in_the_text_projection() {
    let els = parse(&sample()).unwrap();
    let projection = fluree_doc_model::to_text(&els);
    let doco = fluree_doc_model::to_doco(&els, &fluree_doc_model::DocoOptions::default());
    let v: serde_json::Value = serde_json::from_str(&doco).unwrap();
    let mut spans = 0;
    for n in v["@graph"].as_array().unwrap() {
        let (Some(s), Some(e)) = (n["nif:beginIndex"].as_u64(), n["nif:endIndex"].as_u64()) else {
            continue;
        };
        let slice: String = projection
            .chars()
            .skip(s as usize)
            .take((e - s) as usize)
            .collect();
        let want = n["nif:isString"]
            .as_str()
            .or_else(|| n["doc:cellValue"].as_str())
            .unwrap();
        assert_eq!(slice, want);
        spans += 1;
    }
    assert!(spans > 4, "{doco}");
}

#[test]
fn a_book_without_its_package_is_refused_by_what_is_missing() {
    let none = epub(&[]);
    assert!(matches!(parse(&none), Err(EpubError::NoContainer)));
    let unnamed = epub(&[(
        "META-INF/container.xml",
        "<container><rootfiles/></container>",
    )]);
    assert!(matches!(parse(&unnamed), Err(EpubError::NoContainer)));
    let lost = epub(&[("META-INF/container.xml", CONTAINER)]);
    let e = parse(&lost).unwrap_err();
    assert!(e.to_string().contains("OEBPS/content.opf"), "{e}");
    assert!(matches!(parse(b"PK\x03\x04"), Err(EpubError::Zip(_))));
}

#[test]
fn a_book_past_its_budget_is_refused_not_cut() {
    let mut budget = Budget::default();
    let _ = budget.spend_bytes(budget.memory_left() - 64);
    let e = parse_within(&sample(), &mut budget).unwrap_err();
    assert!(matches!(e, EpubError::TooLarge(_)), "{e}");
}

#[test]
fn an_escaped_href_names_its_file() {
    assert_eq!(percent_decoded("chapter%20two.xhtml"), "chapter two.xhtml");
    assert_eq!(percent_decoded("a.xhtml#part2"), "a.xhtml");
    assert_eq!(percent_decoded("100%.xhtml"), "100%.xhtml");
    assert_eq!(percent_decoded("%C3%A9t%C3%A9.xhtml"), "été.xhtml");
    // Bytes that are no UTF-8 keep the name as written.
    assert_eq!(percent_decoded("%FF.xhtml"), "%FF.xhtml");
}

/// A book of these pages, in order.
fn book(pages: &[&str]) -> Vec<u8> {
    let names: Vec<String> = (0..pages.len()).map(|i| format!("p{i}.xhtml")).collect();
    let items: String = names
        .iter()
        .map(|n| format!("<item id=\"{n}\" href=\"{n}\" media-type=\"application/xhtml+xml\"/>"))
        .collect();
    let refs: String = names
        .iter()
        .map(|n| format!("<itemref idref=\"{n}\"/>"))
        .collect();
    let opf = format!("<package><manifest>{items}</manifest><spine>{refs}</spine></package>");
    let paths: Vec<String> = names.iter().map(|n| format!("OEBPS/{n}")).collect();
    let mut files = vec![
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", opf.as_str()),
    ];
    files.extend(paths.iter().map(String::as_str).zip(pages.iter().copied()));
    epub(&files)
}

#[test]
fn a_page_is_read_as_the_xml_it_is() {
    let page = r#"<?xml version="1.0"?>
<!DOCTYPE html [<!ENTITY co "Acme">]>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title/><script src="a.js"/></head>
<body><h1>One</h1><h2/><p><a id="p4"/>For &co;, <![CDATA[a < b]]>.</p></body></html>"#;
    let els = parse(&book(&[page, "<html><body><p>Two</p></body></html>"])).unwrap();
    let texts: Vec<&str> = els.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["One", "For Acme, a < b.", "Two"]);
}
