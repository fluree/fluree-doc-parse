//! What `read` and `read_with` hand back beside the text: the errors they
//! refuse a file with, the pictures they list unread or have read, and the
//! comments they keep when asked.

use fluree_doc_model::budget::TooLarge;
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
fn a_reader_past_its_budget_has_the_bound_among_its_sources() {
    // The `.xlsb` seed is a workbook past what a document may take: the
    // bound is found by its sources, as `fdoc` finds the flag to raise.
    let e = read(
        seed("xlsb/xlsb_text_near.xlsb"),
        Kind::Xlsb,
        &Hint::default(),
        &Options::default(),
    )
    .unwrap_err();
    assert!(matches!(e, ReadError::Reader(_)), "{e}");
    let chain = chain(&e);
    // The reader's message, then the bound it names: the reader's error is
    // not said a second time between them.
    assert_eq!(chain.len(), 2, "{chain:?}");
    assert_ne!(chain[0], chain[1], "{chain:?}");
    let mut cause = std::error::Error::source(&e);
    let mut found = false;
    while let Some(c) = cause {
        found |= c.downcast_ref::<TooLarge>().is_some();
        cause = c.source();
    }
    assert!(found, "{chain:?}");
}
