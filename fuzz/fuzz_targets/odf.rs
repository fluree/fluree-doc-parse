//! An OpenDocument text, spreadsheet or presentation (`.odt`, `.ods`,
//! `.odp`): one entry, which the package's `mimetype` sends to its reader,
//! and the pictures its frames place.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    fluree_doc_parse_fuzz::reading(data, || {
        let Some(format) = fluree_doc_odf::Format::sniff(data) else {
            return;
        };
        // The package opened once, for the document and its pictures, as
        // `convert` opens it.
        let Ok(mut pkg) = fluree_doc_odf::Package::open(data) else {
            return;
        };
        let mut budget = Default::default();
        if let Ok(read) = fluree_doc_odf::parse_package_within(&mut pkg, format, &mut budget) {
            fluree_doc_parse_fuzz::check(&read.elements);
            fluree_doc_parse_fuzz::read_media(&read.media, 8, |part| {
                fluree_doc_odf::read_media(&mut pkg, part)
            });
        }
    });
});
