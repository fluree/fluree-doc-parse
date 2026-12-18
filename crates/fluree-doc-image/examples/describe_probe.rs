//! How the probe that keeps text away from description judges images: for
//! each, at the size it would be sent, the lines of text found, the share
//! of the image they cover and the share of its ink inside them, whether
//! OCR's probe takes it for text, and what describe makes of it.
//!
//! ```text
//! cargo run -p fluree-doc-image --example describe_probe -- photo.jpg chart.png page.png
//! ```

fn main() {
    println!(
        "| image | size | lines | row share | cover | ink in lines | OCR's probe | described |"
    );
    println!("|---|---|--:|--:|--:|--:|:-:|---|");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (cap, paths) = match args.first().and_then(|a| a.strip_prefix("--cap=")) {
        Some(c) => (c.parse::<u32>().expect("a cap in pixels"), &args[1..]),
        None => (fluree_doc_image::describe::MAX_SENT_SIDE, &args[..]),
    };
    for path in paths {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let d = fluree_doc_image::decode(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
        let name = std::path::Path::new(&path)
            .file_name()
            .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
        let size = format!("{}×{}", d.pixels.width, d.pixels.height);
        let ocr = fluree_doc_image::texty(&d);
        let lines =
            fluree_doc_image::describe::text_lines_within(d.pixels.clone(), cap).expect("shrinks");
        let verdict = match fluree_doc_image::describe::prepare(d.pixels) {
            Ok(_) => "yes".to_string(),
            Err(why) => format!("no: {why}"),
        };
        let (n, rows, cover, ink) =
            lines.map_or(("-".into(), "-".into(), "-".into(), "-".into()), |l| {
                (
                    l.lines.to_string(),
                    format!("{:.2}", l.row_share),
                    format!("{:.3}", l.cover),
                    format!("{:.2}", l.ink_share),
                )
            });
        println!(
            "| {name} | {size} | {n} | {rows} | {cover} | {ink} | {} | {verdict} |",
            if ocr { "text" } else { "-" }
        );
    }
}
