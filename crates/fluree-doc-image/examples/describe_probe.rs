//! How the description decision judges images: for each, at the size it
//! would be sent, the lines of text the probe finds, the share of the image
//! they cover and the share of its ink inside them, whether OCR's probe
//! takes it for text, and what describe makes of it without OCR
//! (`probe_verdict`). With `--words=DIR`, the words an engine read in each
//! image (`DIR/<stem>.json`, as `fdoc ocr --out DIR` writes them) are laid
//! on it as `fdoc convert` lays them, and what that reading holds and what
//! describe makes of it after OCR (`ocr_verdict`) are added.
//!
//! ```text
//! fdoc ocr --out words photo.jpg chart.png page.png
//! cargo run -p fluree-doc-image --example describe_probe -- --words=words photo.jpg chart.png page.png
//! ```

use fluree_doc_image::describe::{self, DescribeVerdict};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut cap = describe::MAX_SENT_SIDE;
    let mut words: Option<std::path::PathBuf> = None;
    args.retain(|a| {
        if let Some(c) = a.strip_prefix("--cap=") {
            cap = c.parse().expect("a cap in pixels");
        } else if let Some(d) = a.strip_prefix("--words=") {
            words = Some(d.into());
        } else {
            return true;
        }
        false
    });
    println!(
        "| image | size | lines | cover | ink in lines | OCR's probe | without OCR | OCR words | mean conf | min conf | OCR cover | after OCR |"
    );
    println!("|---|---|--:|--:|--:|:-:|---|--:|--:|--:|--:|---|");
    for path in &args {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let d = fluree_doc_image::decode(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
        let file = std::path::Path::new(path);
        let name = file
            .file_name()
            .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
        let size = format!("{}×{}", d.pixels.width, d.pixels.height);
        let ocr_probe = fluree_doc_image::texty(&d);
        let lines = describe::lines_within(d.pixels.clone(), cap).expect("shrinks");
        let prepared = describe::sendable(d.pixels);
        let said = |v: DescribeVerdict| match v {
            DescribeVerdict::Describe => "described".to_string(),
            DescribeVerdict::TextForOcr(_) => "**text**".to_string(),
        };
        let without = match &prepared {
            Ok(p) => said(p.verdict(None)),
            Err(why) => format!("not sent: {why}"),
        };
        let (n, cover, ink) = lines.map_or(("-".into(), "-".into(), "-".into()), |l| {
            (
                l.lines.to_string(),
                format!("{:.3}", l.cover),
                format!("{:.2}", l.ink_share),
            )
        });
        let evidence = words.as_deref().and_then(|dir| {
            let stem = file.file_stem()?.to_string_lossy().into_owned();
            let text = std::fs::read_to_string(dir.join(format!("{stem}.json"))).ok()?;
            let reading = fluree_doc_vision::WordReading::from_json(&text).ok()?;
            let mut budget = fluree_doc_model::budget::Budget::default();
            fluree_doc_image::elements_from_words(&bytes, reading, &mut budget)
                .ok()?
                .ocr_evidence
        });
        let conf = |c: Option<f64>| c.map_or("-".to_string(), |c| format!("{c:.3}"));
        let (ow, mean, min, oc, after) = match (&evidence, &prepared) {
            (Some(e), Ok(p)) => (
                e.words.to_string(),
                conf(e.mean_confidence),
                conf(e.min_confidence),
                format!("{:.3}", e.cover),
                said(p.verdict(Some(e))),
            ),
            (Some(e), Err(_)) => (
                e.words.to_string(),
                conf(e.mean_confidence),
                conf(e.min_confidence),
                format!("{:.3}", e.cover),
                "not sent".into(),
            ),
            (None, _) => ("-".into(), "-".into(), "-".into(), "-".into(), "-".into()),
        };
        println!(
            "| {name} | {size} | {n} | {cover} | {ink} | {} | {without} | {ow} | {mean} | {min} | {oc} | {after} |",
            if ocr_probe { "text" } else { "-" }
        );
    }
}
