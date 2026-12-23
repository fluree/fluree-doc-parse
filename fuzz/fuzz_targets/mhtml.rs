//! A web archive: its page and frames read by the HTML reader, and the
//! pictures they draw.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    fluree_doc_parse_fuzz::reading(data, || {
        let _ = fluree_doc_email::mhtml::is_mhtml(data);
        if let Ok(read) = fluree_doc_email::mhtml::parse(data) {
            fluree_doc_parse_fuzz::check(&read.elements);
            fluree_doc_parse_fuzz::read_media(&read.media, 8, |part| {
                let _ = read.media_head(part, 32);
                read.media_bytes(part)
            });
        }
    });
});
