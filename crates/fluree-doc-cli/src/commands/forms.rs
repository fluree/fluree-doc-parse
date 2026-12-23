//! `fdoc forms` — AcroForm fields as JSON: the filled-in values the glyph
//! pass never sees.
//!
//! PDF-only by nature: an AcroForm is a PDF construct, and the structural
//! formats have no equivalent. Handed anything else this says so and exits
//! non-zero, rather than panicking on the parse.

use std::io::Write as _;
use std::path::Path;

#[expect(
    clippy::disallowed_methods,
    reason = "the command's document, written as it is, not a message about it"
)]
pub fn run(pdf: &Path) -> i32 {
    let data = match std::fs::read(pdf) {
        Ok(d) => d,
        Err(e) => {
            say!("error: cannot read {}: {e}", pdf.display());
            return 1;
        }
    };
    let raw = match fluree_doc_pdf::open(data) {
        Ok(raw) => raw,
        // Past a bound, it says which, rather than that it is no PDF.
        Err(e @ fluree_doc_pdf::ExtractError::TooLarge(_)) => {
            say!(
                "error: {}: {}",
                pdf.display(),
                crate::commands::common::refused(&e)
            );
            return 1;
        }
        Err(_) => {
            say!(
                "error: {} is not a readable PDF — `forms` reads AcroForm fields, \
                 which only PDFs have",
                pdf.display()
            );
            return 1;
        }
    };
    let fields = fluree_doc_pdf::forms::fields(&raw);
    // The fields are the command's document, not a message about it: written
    // as they are, as `convert` writes the document it converts.
    let json = serde_json::to_string_pretty(&fields).unwrap();
    if let Err(e) = writeln!(std::io::stdout().lock(), "{json}") {
        say!("error: writing stdout: {e}");
        return 1;
    }
    0
}
