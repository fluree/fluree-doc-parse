//! Content detection: the reader `convert` sends a file to, by its content
//! and its name (`fluree_doc_read::detect`), why it refuses it where it
//! does (`fluree_doc_read::refusal`), and where it goes from there: the
//! record reader, an XML document's, or the reader of its kind
//! (`fluree_doc_read::route`, as `fluree_doc_cli::dispatch` applies it,
//! the PDF reader first where no plan is given). The first byte picks the
//! name from the extensions the CLI knows, none, or standard input (`-`),
//! and whether a reading plan is given (its quotient by the names' count,
//! odd); the rest is the file.
#![no_main]
use libfuzzer_sys::fuzz_target;

const NAMES: &[&str] = &[
    "f",
    "f.pdf",
    "f.csv",
    "f.tsv",
    "f.txt",
    "f.xls",
    "f.xlsx",
    "f.xlsb",
    "f.doc",
    "f.docx",
    "f.ppt",
    "f.pptx",
    "f.odt",
    "f.ods",
    "f.odp",
    "f.rtf",
    "f.xps",
    "f.oxps",
    "f.eml",
    "f.msg",
    "f.vtt",
    "f.srt",
    "f.html",
    "f.md",
    "f.png",
    "f.jpg",
    "f.tif",
    "f.pages",
    "f.key",
    "f.numbers",
    "f.mht",
    "f.PDF",
    "f.xml",
    "f.json",
    "f.axf",
    "f.epub",
    "f.gif",
    "f.bmp",
    "f.webp",
    "-",
];

fuzz_target!(|data: &[u8]| {
    let Some((&pick, data)) = data.split_first() else {
        return;
    };
    let name = NAMES[pick as usize % NAMES.len()];
    let planned = (pick as usize / NAMES.len()) % 2 == 1;
    let hint = fluree_doc_read::Hint::named(name);
    let _ = fluree_doc_read::detect(data, &hint);
    let _ = fluree_doc_read::refusal(data, &hint);
    let (kind, route) = fluree_doc_cli::dispatch(name, data, planned);
    // With no plan, a file goes to the reader of the kind it was read as
    // before records were, whatever its name: what reads as a web page (or
    // delimited text, …) never goes to the record reader. Only one sent to
    // the PDF reader may be looked at as a record or an XML document, and
    // only once that reader, given it first, refused it as no PDF (a PDF
    // past one of its limits is refused as one): told here by the reader
    // itself, opened and extracted as `convert` does with no option (no
    // image probed or keyed), not by a test of the bytes.
    let pdf_refuses = || {
        let mut options = fluree_doc_pdf::ExtractOptions::default();
        options.probe_images = false;
        options.probe_small_images = false;
        options.key_images = false;
        matches!(
            fluree_doc_pdf::open(data.to_vec()).and_then(|raw| {
                fluree_doc_pdf::extract_pdf_within(&raw, &options, &mut Default::default())
            }),
            Err(e) if !matches!(e, fluree_doc_pdf::ExtractError::TooLarge(_))
        )
    };
    if !planned && !matches!(route.as_deref(), None | Some("Kind")) {
        assert_eq!(kind, "Pdf", "{name} {route:?} {data:?}");
        assert!(pdf_refuses(), "{name} {route:?} {data:?}");
    }
    if name != "-" {
        return;
    }
    let sniffed = fluree_doc_record::sniff(data);
    // A media asset is told by its root, whatever else it looks like.
    if sniffed
        == Some(fluree_doc_record::Sniffed::Record(
            fluree_doc_record::Syntax::Axf,
        ))
    {
        return;
    }
    let text = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    let text = text.trim_ascii_start().to_ascii_lowercase();
    // What opens as a web page on standard input (an `html` or a `table`
    // element first) is read as one, plan or not: never taken for a record
    // or an XML document.
    let opens_on = |tag: &[u8]| {
        text.starts_with(tag)
            && text
                .get(tag.len())
                .is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'))
    };
    if opens_on(b"<html") || opens_on(b"<table") {
        assert!(
            matches!(route.as_deref(), None | Some("Kind")),
            "{kind} {route:?} {data:?}"
        );
    }
    // What opens like a record and holds nothing a page or a PDF is told
    // by is read as a record, with a plan or where no reader took it (the
    // PDF reader, given it first, refused it): never as a page (a kind
    // read before a record is looked for, a spreadsheet in XML, aside).
    let holds = |s: &[u8]| text.windows(s.len()).any(|w| w == s);
    if route.is_some()
        && (planned || (kind == "Pdf" && pdf_refuses()))
        && matches!(sniffed, Some(fluree_doc_record::Sniffed::Record(_)))
        && !holds(b"<html")
        && !holds(b"<table")
        && !holds(b"<!doctype")
        && !holds(b"%pdf-")
    {
        assert_eq!(route.as_deref(), Some("Record"), "{kind} {data:?}");
    }
});
