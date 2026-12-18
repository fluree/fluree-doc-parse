use super::*;
use std::io::Write;

/// An EPUB of `files` (name, content), its `mimetype` first and stored, as
/// the format requires.
fn epub<C: AsRef<[u8]>>(files: &[(&str, C)]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/epub+zip").unwrap();
    for (name, content) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(content.as_ref()).unwrap();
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
    let Epub {
        elements: els,
        info,
        left_out,
        ..
    } = parse(&sample()).unwrap();
    let text = fluree_doc_model::to_text(&els);
    // In the spine's order, not the manifest's; the page marked
    // `linear="no"`, the SVG cover, a page the archive does not hold and
    // an id the manifest does not have are left out.
    let one = text.find("Chapter One").expect(&text);
    let two = text.find("Chapter Two").expect(&text);
    assert!(one < two, "{text}");
    assert!(!text.contains("auxiliary"), "{text}");
    assert_eq!(
        left_out,
        [
            "pages set apart from the reading order",
            "pages that are images or SVG",
            "pages the archive does not hold, or that do not inflate",
        ]
    );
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
    let els = parse(&sample()).unwrap().elements;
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
    let none = epub::<&str>(&[]);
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
    let read = parse(&book(&[page, "<html><body><p>Two</p></body></html>"])).unwrap();
    let texts: Vec<&str> = read.elements.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["One", "For Acme, a < b.", "Two"]);
    assert!(read.left_out.is_empty(), "{:?}", read.left_out);
}

#[test]
fn the_pages_of_a_book_share_one_budget() {
    let refused = |page: &str, memory: u64| {
        let one = parse_within(&book(&[page]), &mut Budget::new(memory, memory));
        assert!(one.is_ok(), "{:?}", one.err());
        let both = parse_within(&book(&[page, page]), &mut Budget::new(memory, memory));
        let e = both.unwrap_err();
        assert!(matches!(e, EpubError::TooLarge(_)), "{e}");
        e.to_string()
    };
    // Each page's elements fit, at 2 KiB each, and the two pages' do not.
    let e = refused(&"<p>word</p>".repeat(300), 1 << 20);
    assert!(e.contains("elements past"), "{e}");
    // So do the bytes of a page that holds nothing to read.
    let e = refused(&format!("<!--{}-->", "x".repeat(300_000)), 1 << 20);
    assert!(e.contains("inflated"), "{e}");
}

/// A book of one page, named by `itemrefs` in its spine, its package
/// document holding `href` for it.
fn cited(href: &str, itemrefs: usize) -> Vec<u8> {
    let opf = format!(
        "<package><manifest><item id=\"p\" href=\"{href}\" \
         media-type=\"application/xhtml+xml\"/></manifest><spine>{}</spine></package>",
        "<itemref idref=\"p\"/>".repeat(itemrefs)
    );
    epub(&[
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", &opf),
        ("OEBPS/p.xhtml", "<p>x</p>"),
    ])
}

#[test]
fn a_spine_is_read_up_to_its_bound_and_says_so() {
    let read = |n| parse(&cited("p.xhtml", n)).unwrap();
    let full = read(MAX_SPINE_ITEMS);
    assert_eq!(full.elements.len(), MAX_SPINE_ITEMS);
    assert!(full.left_out.is_empty(), "{:?}", full.left_out);
    let cut = read(MAX_SPINE_ITEMS + 1);
    assert_eq!(cut.elements.len(), MAX_SPINE_ITEMS);
    assert_eq!(cut.left_out, ["pages past the most a book is read for"]);
}

#[test]
fn a_long_path_is_resolved_once_however_often_the_spine_names_it() {
    use fluree_doc_model::scaling::assert_linear;
    // Both the path and the spine grow: a path resolved for each item of
    // the spine would take sixteen times as long at four times the size.
    let book = |n: usize| cited(&format!("{}p.xhtml", "a/../".repeat(n)), n);
    assert_eq!(parse(&book(10)).unwrap().elements.len(), 10);
    assert_linear("a path", 2_000, book, |b| {
        let _ = parse(b);
    });
    // One that stays long names no part, and is not looked for as such.
    assert_linear(
        "a name",
        2_000,
        |n| cited(&"a".repeat(5 * n), n),
        |b| {
            let _ = parse(b);
        },
    );
}

#[test]
fn a_book_whose_pages_are_encrypted_is_refused_by_name() {
    let book = |encryption: &str| {
        epub(&[
            ("META-INF/container.xml", CONTAINER),
            ("META-INF/encryption.xml", encryption),
            ("OEBPS/content.opf", OPF),
            ("OEBPS/text/one.xhtml", ONE),
            ("OEBPS/text/chapter two.xhtml", TWO),
        ])
    };
    let data = |method: &str, uri: &str| {
        format!(
            "<encryption xmlns:enc=\"http://www.w3.org/2001/04/xmlenc#\"><enc:EncryptedData>\
             <enc:EncryptionMethod Algorithm=\"{method}\"/><KeyInfo><EncryptedKey>\
             <enc:EncryptionMethod Algorithm=\"http://www.idpf.org/2008/embedding\"/>\
             </EncryptedKey></KeyInfo><enc:CipherData><enc:CipherReference URI=\"{uri}\"/>\
             </enc:CipherData></enc:EncryptedData></encryption>"
        )
    };
    let aes = "http://www.w3.org/2001/04/xmlenc#aes128-cbc";
    let e = parse(&book(&data(aes, "OEBPS/text/chapter%20two.xhtml"))).unwrap_err();
    assert!(matches!(e, EpubError::Encrypted), "{e}");
    assert!(e.to_string().starts_with("encrypted EPUB"), "{e}");
    // A font's obfuscation, or another part than a page, hides no text.
    for readable in [
        data("http://www.idpf.org/2008/embedding", "OEBPS/a.otf"),
        data("http://ns.adobe.com/pdf/enc#RC", "OEBPS/a.otf"),
        data(aes, "OEBPS/images/cover.svg"),
        "not XML <".into(),
    ] {
        assert!(parse(&book(&readable)).is_ok(), "{readable}");
    }
}

#[test]
fn a_package_document_is_read_in_the_encoding_it_declares() {
    let opf = |encoding: &str| {
        OPF.replace("encoding=\"UTF-8\"", &format!("encoding=\"{encoding}\""))
            .replace("Ada Sample", "Ad\u{e9}")
    };
    let latin: Vec<u8> = opf("ISO-8859-1").chars().map(|c| c as u8).collect();
    let utf16 = |bom: &[u8]| -> Vec<u8> {
        let units = opf("UTF-16");
        let bytes = units.encode_utf16().flat_map(u16::to_le_bytes);
        bom.iter().copied().chain(bytes).collect()
    };
    for opf in [latin, utf16(b"\xff\xfe"), utf16(b"")] {
        let book = epub(&[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("OEBPS/content.opf", &opf),
            ("OEBPS/text/one.xhtml", ONE.as_bytes()),
        ]);
        let read = parse(&book).unwrap();
        assert_eq!(read.info.creators[0], "Ad\u{e9}");
        assert_eq!(read.elements[0].text, "Chapter One");
    }
}

/// A book of one page under `manifest`'s item `p`, its package's metadata
/// `metadata`.
fn described(metadata: &str, item: &str) -> Vec<u8> {
    let opf = format!(
        "<package xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><metadata>{metadata}</metadata>\
         <manifest>{item}</manifest><spine><itemref idref=\"p\"/></spine></package>"
    );
    epub(&[
        ("META-INF/container.xml", CONTAINER),
        ("OEBPS/content.opf", &opf),
        ("OEBPS/p.xhtml", "<html><body><p>Read</p></body></html>"),
    ])
}

const PAGE_ITEM: &str = "<item id=\"p\" href=\"p.xhtml\" media-type=\"application/xhtml+xml\"/>";

#[test]
fn an_oeb_1_page_is_read_as_html() {
    let item = PAGE_ITEM.replace("application/xhtml+xml", "text/x-oeb1-document");
    let read = parse(&described("", &item)).unwrap();
    assert_eq!(read.elements[0].text, "Read");
    assert!(read.left_out.is_empty(), "{:?}", read.left_out);
}

#[test]
fn a_title_keeps_what_xml_alone_would_not_read() {
    for (metadata, title) in [
        // HTML's entities, and an `&` that starts none, as a package written
        // by hand holds them.
        ("<dc:title>Caf&eacute; &amp; Bar</dc:title>", "Café & Bar"),
        ("<dc:title>T & C</dc:title>", "T & C"),
        ("<dc:title>Caf&eacute; &lt;b&gt;</dc:title>", "Café <b>"),
        // Its words in an element of their own.
        ("<dc:title>Tom <i>and</i> Jerry</dc:title>", "Tom and Jerry"),
        (
            "<dc:title><span><b>Deep</b> in</span> it</dc:title><dc:title>No</dc:title>",
            "Deep in it",
        ),
    ] {
        let read = parse(&described(metadata, PAGE_ITEM)).unwrap();
        assert_eq!(read.info.title.as_deref(), Some(title), "{metadata}");
    }
    let creators = "<dc:creator>Ada <i>Sample</i></dc:creator><dc:creator>Sam</dc:creator>";
    let read = parse(&described(creators, PAGE_ITEM)).unwrap();
    assert_eq!(read.info.creators, ["Ada Sample", "Sam"]);
}

#[test]
fn metadata_in_oeb_1_form_is_read_through_its_groups() {
    for metadata in [
        "<dc-metadata><dc:title>X</dc:title><dc:creator>Y</dc:creator></dc-metadata>",
        // OEB 1's own names, and its other fields in a group of their own.
        "<dc-metadata><dc:Title>X</dc:Title><dc:Creator>Y</dc:Creator></dc-metadata>\
         <x-metadata><meta name=\"cover\" content=\"c\"/></x-metadata>",
    ] {
        let read = parse(&described(metadata, PAGE_ITEM)).unwrap();
        assert_eq!(read.info.title.as_deref(), Some("X"), "{metadata}");
        assert_eq!(read.info.creators, ["Y"], "{metadata}");
    }
}

#[test]
fn a_fields_html_is_read_once_and_only_for_a_field_kept() {
    // A title of a thousand text nodes XML does not unescape, among ten
    // thousand fields this reader does not keep that hold the same.
    let title = "&a;<i/>".repeat(1_000);
    let opf = format!(
        "<package><metadata>{}<dc:title>{title}</dc:title></metadata></package>",
        "<dc:subject>&a;</dc:subject>".repeat(10_000)
    );
    let mut budget = Budget::default();
    let book = package(&opf, &mut budget).unwrap();
    let text = "&a;".repeat(1_000);
    assert_eq!(book.info.title.as_deref(), Some(text.as_str()));
    // What one parse of the whole title spends, and no more: not one for
    // each of its nodes, and none for the fields left.
    let mut once = Budget::default();
    html_text(&text, &mut once).unwrap();
    assert!(once.memory_spent() > 0);
    assert_eq!(budget.memory_spent(), once.memory_spent());
}

#[test]
fn a_packages_html_is_spent_from_the_books_budget() {
    let opf = format!(
        "<package><metadata>{}</metadata></package>",
        "<dc:creator>&a;</dc:creator>".repeat(MAX_CREATORS)
    );
    // Each creator's parse makes an element, at 2 KiB: 256 do not fit in
    // 256 KiB.
    let Err(refused) = package(&opf, &mut Budget::new(256 << 10, 1 << 20)) else {
        panic!("read within 256 KiB");
    };
    // Said as what it is, not as what the HTML reader counts.
    let said = refused.to_string();
    assert!(
        said.starts_with("its package's metadata text past"),
        "{said}"
    );
    assert!(!said.contains("cells"), "{said}");
    let read = package(&opf, &mut Budget::default()).unwrap();
    assert_eq!(read.info.creators.len(), MAX_CREATORS);
}

#[test]
fn creators_are_kept_up_to_their_bound_and_the_rest_said() {
    // A package of millions of tiny creators compresses to little.
    let creators = |n: usize| {
        (0..n)
            .map(|i| format!("<dc:creator>c{i}</dc:creator>"))
            .collect::<String>()
    };
    let read = parse(&described(&creators(MAX_CREATORS), PAGE_ITEM)).unwrap();
    assert_eq!(read.info.creators.len(), MAX_CREATORS);
    assert!(read.left_out.is_empty(), "{:?}", read.left_out);

    let read = parse(&described(&creators(100_000), PAGE_ITEM)).unwrap();
    assert_eq!(read.info.creators.len(), MAX_CREATORS);
    assert_eq!(
        read.info.creators[MAX_CREATORS - 1],
        format!("c{}", MAX_CREATORS - 1)
    );
    let said = format!("creators past the first {MAX_CREATORS} its metadata names");
    assert_eq!(read.left_out, [said.as_str()]);
    // Those past it are not even decoded: their HTML spends nothing.
    let opf = format!(
        "<package><metadata>{}{}</metadata></package>",
        creators(MAX_CREATORS),
        "<dc:creator>&a;</dc:creator>".repeat(1_000)
    );
    let mut budget = Budget::default();
    package(&opf, &mut budget).unwrap();
    assert_eq!(budget.memory_spent(), 0);
}

#[test]
fn a_date_is_read_by_the_event_it_names() {
    let dates = |metadata: &str| {
        let info = parse(&described(metadata, PAGE_ITEM)).unwrap().info;
        (info.created, info.modified)
    };
    let date = |d: &str| Some(d.to_string());
    let modified = "<dc:date opf:event=\"modification\">2026-12-01</dc:date>";
    // A modification listed first is not the creation date.
    assert_eq!(
        dates(&format!(
            "{modified}<dc:date opf:event=\"publication\">2026-07-17</dc:date>"
        )),
        (date("2026-07-17"), date("2026-12-01"))
    );
    assert_eq!(
        dates(&format!("{modified}<dc:date>2026-07-17</dc:date>")),
        (date("2026-07-17"), date("2026-12-01"))
    );
    // A creation date is the one, whichever is listed first; a
    // publication date, or one of no event, only where there is none.
    let creation = "<dc:date opf:event=\"creation\">2025-01-01</dc:date>";
    for other in [
        "<dc:date opf:event=\"publication\">2026-07-17</dc:date>",
        "<dc:date>2026-07-17</dc:date>",
    ] {
        for metadata in [format!("{creation}{other}"), format!("{other}{creation}")] {
            assert_eq!(dates(&metadata).0, date("2025-01-01"), "{metadata}");
        }
        assert_eq!(dates(other).0, date("2026-07-17"), "{other}");
    }
    // Of each, the first real one.
    assert_eq!(
        dates(&format!(
            "<dc:date opf:event=\"creation\">soon</dc:date>{creation}\
             <dc:date opf:event=\"creation\">2024-01-01</dc:date>"
        ))
        .0,
        date("2025-01-01")
    );
    // An event not of these is not kept.
    assert_eq!(
        dates("<dc:date opf:event=\"conversion\">2026-01-01</dc:date>"),
        (None, None)
    );
    // EPUB 3's own modification date is the one, wherever it is listed.
    let meta = "<meta property=\"dcterms:modified\">2026-12-15T00:00:00Z</meta>";
    for metadata in [format!("{modified}{meta}"), format!("{meta}{modified}")] {
        assert_eq!(
            dates(&metadata).1,
            date("2026-12-15T00:00:00Z"),
            "{metadata}"
        );
    }
    // One that is no real date leaves the date read before it.
    let bad = "<meta property=\"dcterms:modified\">soon</meta>";
    assert_eq!(dates(&format!("{modified}{bad}")).1, date("2026-12-01"));
}

#[test]
fn a_page_in_another_format_is_said_to_be_one() {
    let left_out = |media_type: &str| {
        let item = PAGE_ITEM.replace("application/xhtml+xml", media_type);
        let opf = format!(
            "<package><manifest>{item}{PAGE_ITEM}</manifest>\
             <spine><itemref idref=\"x\"/><itemref idref=\"p\"/></spine></package>"
        )
        .replacen("id=\"p\"", "id=\"x\"", 1);
        let book = epub(&[
            ("META-INF/container.xml", CONTAINER),
            ("OEBPS/content.opf", &opf),
            ("OEBPS/p.xhtml", "<p>Read</p>"),
        ]);
        parse(&book).unwrap().left_out
    };
    for other in ["application/x-dtbook+xml", "text/plain", ""] {
        assert_eq!(left_out(other), ["pages in a format not read"], "{other}");
    }
    assert_eq!(left_out("image/png"), ["pages that are images or SVG"]);
}

/// A book of one page, `body` the page's body, holding `files` beside it.
fn book_of(body: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let opf = r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata/>
      <manifest><item id="p" href="text/page.xhtml" media-type="application/xhtml+xml"/></manifest>
      <spine><itemref idref="p"/></spine></package>"#;
    let page = format!(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xlink=\"http://www.w3.org/1999/xlink\">\
         <body>{body}</body></html>"
    );
    let mut all: Vec<(&str, &[u8])> = vec![
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OEBPS/content.opf", opf.as_bytes()),
        ("OEBPS/text/page.xhtml", page.as_bytes()),
    ];
    all.extend_from_slice(files);
    epub(&all)
}

#[test]
fn an_image_a_page_draws_is_a_figure_listed_by_its_part() {
    use fluree_doc_model::MediaSource::{External, Part};
    let body = "<p>Harbour <img src=\"../images/a%20b.png\" alt=\" A  harbour \"/> at dusk.</p>\
        <div><img src=\"/OEBPS/images/a b.png\"/></div>\
        <p><img src=\"../../../../etc/passwd\"/><img src=\"..%2F..%2F..%2Fetc%2Fpasswd\"/>\
        <img src=\"https://example.org/remote.png\"/><img src=\"file:///etc/passwd\"/>\
        <img src=\"data:image/png;base64,iVBORw0KGgo=\"/><img src=\"\"/>\
        <img src=\"../images/gone.png\"/><img src=\"../IMAGES/A B.PNG\"/></p>\
        <div style=\"display:none\"><img src=\"../images/hidden.png\"/></div>\
        <div><svg xmlns=\"http://www.w3.org/2000/svg\"><image xlink:href=\"../images/cover.jpg\"/></svg></div>";
    let book = book_of(
        body,
        &[
            ("OEBPS/images/a b.png", b"png"),
            ("OEBPS/images/cover.jpg", b"jpg"),
            ("etc/passwd", b"root"),
        ],
    );
    let read = parse(&book).unwrap();
    let figures: Vec<(&str, Option<&str>)> = read
        .elements
        .iter()
        .filter(|e| e.kind == "doco:Figure")
        .map(|e| (e.text.as_str(), e.figure.as_deref()))
        .collect();
    assert_eq!(figures.len(), 9, "{figures:?}");
    assert_eq!(figures[0], ("A harbour", Some("figure-0-1")));
    assert!(read.elements.iter().all(|e| e.provenance == "epub"));
    // The paragraph, then the figure it draws.
    assert_eq!(read.elements[0].text, "Harbour at dusk.");
    let listed: Vec<&fluree_doc_model::MediaSource> =
        read.media.iter().map(|m| &m.source).collect();
    assert_eq!(
        listed,
        [
            &Part("OEBPS/images/a b.png".into()),
            &Part("OEBPS/images/a b.png".into()),
            // Never a part outside the package, even one the archive holds
            // at the root it would climb to.
            &External("../../../../etc/passwd".into()),
            &External("..%2F..%2F..%2Fetc%2Fpasswd".into()),
            &External("https://example.org/remote.png".into()),
            &External("file:///etc/passwd".into()),
            &Part("OEBPS/images/gone.png".into()),
            &Part("OEBPS/images/a b.png".into()),
            &Part("OEBPS/images/cover.jpg".into()),
        ]
    );
    let ids: Vec<&str> = read.media.iter().map(|m| m.figure.as_str()).collect();
    assert_eq!(ids[8], "figure-0-9");
    // One image drawn three times is one picture to read.
    assert_eq!(fluree_doc_model::pictures(read.media).len(), 7);
}

#[test]
fn a_book_of_thousands_of_images_spends_each_figure() {
    let body = "<p><img src=\"../images/one.png\"/></p>".repeat(5_000);
    let book = book_of(&body, &[("OEBPS/images/one.png", b"png")]);
    let read = parse(&book).unwrap();
    assert_eq!(read.media.len(), 5_000);
    assert_eq!(fluree_doc_model::pictures(read.media).len(), 1);
    // Each figure and its image are spent: the same book drawing images
    // its sources hold (`data:`, no figure), sources as long, spends less
    // by at least an image a figure.
    let inline = "data:image/x;b,AA";
    assert_eq!(inline.len(), "../images/one.png".len());
    let plain = book_of(&body.replace("../images/one.png", inline), &[]);
    let spent = |book: &[u8]| {
        let mut b = Budget::default();
        let left = b.memory_left();
        let read = parse_within(book, &mut b).unwrap();
        (left - b.memory_left(), read.media.len())
    };
    let ((with, n), (without, none)) = (spent(&book), spent(&plain));
    assert_eq!((n, none), (5_000, 0));
    assert!(
        with >= without + 5_000 * fluree_doc_model::budget::MEDIA_BYTES,
        "{with} {without}"
    );
}

#[test]
fn an_image_drawn_is_numbered_past_the_figures_a_page_names() {
    // A page written by the XHTML writer names its drawings' figures
    // itself: an image drawn beside one is not given its id, which would
    // place the image's text after the drawing and list it under it.
    let body = "<figure data-figure=\"figure-0-1\"><div class=\"doco-figure-text\">A drawing</div></figure>\
        <p>See <img src=\"../images/a.png\" alt=\"A photo\"/></p>\
        <figure data-figure=\"figure-0-3\"><div class=\"doco-figure-text\">Another</div></figure>\
        <p><img src=\"../images/a.png\" alt=\"Again\"/><img src=\"../images/a.png\" alt=\"Third\"/></p>";
    let book = book_of(body, &[("OEBPS/images/a.png", b"png")]);
    let read = parse(&book).unwrap();
    let figures: Vec<(&str, Option<&str>)> = read
        .elements
        .iter()
        .filter(|e| e.kind == "doco:Figure")
        .map(|e| (e.text.as_str(), e.figure.as_deref()))
        .collect();
    assert_eq!(
        figures,
        [
            ("A drawing", Some("figure-0-1")),
            ("A photo", Some("figure-0-2")),
            ("Another", Some("figure-0-3")),
            ("Again", Some("figure-0-4")),
            ("Third", Some("figure-0-5")),
        ]
    );
    let listed: Vec<(&str, String)> = read
        .media
        .iter()
        .map(|m| (m.figure.as_str(), m.tag()))
        .collect();
    assert_eq!(
        listed,
        [
            ("figure-0-2", "m2".to_string()),
            ("figure-0-4", "m4".to_string()),
            ("figure-0-5", "m5".to_string()),
        ]
    );
}
