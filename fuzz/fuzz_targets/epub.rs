//! An EPUB book: its spine's pages read by the HTML reader, and the
//! pictures they draw.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    fluree_doc_parse_fuzz::reading(data, || {
        let _ = fluree_doc_epub::is_epub(data);
        if let Ok(read) = fluree_doc_epub::parse(data) {
            fluree_doc_parse_fuzz::check(&read.elements);
            // The package opened once for its pictures, as `convert` opens it.
            if let Ok(mut pkg) = fluree_doc_epub::Package::open(data) {
                fluree_doc_parse_fuzz::read_media(&read.media, 8, |part| {
                    fluree_doc_epub::read_media(&mut pkg, part)
                });
            }
        }
    });
});
