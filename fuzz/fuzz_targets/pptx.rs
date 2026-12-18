//! A PowerPoint presentation (`.pptx`), and the pictures its slides place.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    fluree_doc_parse_fuzz::reading(data, || {
        // The package opened once, for the deck and its pictures, as
        // `convert` opens it.
        let Ok(mut pkg) = fluree_doc_pptx::Package::open(data) else {
            return;
        };
        let mut budget = Default::default();
        if let Ok((elements, _info, media)) =
            fluree_doc_pptx::parse_package_within(&mut pkg, &mut budget)
        {
            fluree_doc_parse_fuzz::check(&elements);
            fluree_doc_parse_fuzz::read_media(&media, 8, |part| {
                fluree_doc_pptx::read_media(&mut pkg, part)
            });
        }
    });
});
