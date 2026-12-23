//! `fdoc triage` — per-page routing verdicts and the corpus escalation rate.

use crate::commands::common::{opts_for, sources_in};
use fluree_doc_pdf::extract_file;
use std::path::{Path, PathBuf};

/// How many crops `convert --mode vlm` would pay for at most, before OCR
/// settles any of them: the crop set
/// `render-routed` takes, the anchors of `analysis`, which comes with anchors
/// on, less the tables the structure readings veto; with the reason each
/// whole page among them was chosen for. `extracted` is the document before
/// the analysis changed it.
pub(crate) fn priced(
    extracted: &fluree_doc_pdf::Document,
    analysis: &fluree_doc_pdf::document::Analysis,
    stem: &str,
    tiers: &crate::commands::common::TierConfig,
) -> (usize, fluree_doc_pdf::escalate::PageReasons) {
    let hints = crate::escalate::jobs::hints(tiers);
    let structure = crate::commands::common::structure_backend(tiers.structure_results.as_deref());
    let (jobs, reasons) = crate::escalate::jobs::at_anchors(
        extracted,
        analysis,
        stem,
        &hints,
        structure.as_ref().map(|s| s as _),
    );
    (fluree_doc_pdf::escalate::crop_count(&jobs), reasons)
}

/// Routing decisions with the signals behind them, one line per routed page,
/// with pages numbered the way they are printed.
///
/// 1-based, because this report exists to be acted on and the flag it feeds —
/// `fdoc convert --pages` — is 1-based. Reporting the internal index made
/// `p12` mean page 13: a translation the reader has to do every time and was
/// never told about. The 0-based index is still what `doc:pageIndex` carries
/// in the output, and it stays that way — an index into a sequence is a
/// different thing from a page's printed number.
/// one summary line per file. Timing is wall-clock per document because the
/// router's cost model is the whole point: a routed page costs seconds of GPU
/// against milliseconds here, so the route *rate* is printed with the same
/// prominence as the decisions.
pub fn run(path: &Path, mode: Option<crate::mode::Mode>) -> i32 {
    let files: Vec<PathBuf> = if path.is_dir() {
        // Routing is a property of a rendered page, so this is PDF-only.
        // Directory expansion now yields every readable format, and a deck
        // or a memo is not a triage failure — it simply has no pages to
        // route.
        let found = match sources_in(path) {
            Ok(found) => found,
            Err(e) => {
                say!("error: {e}");
                return 1;
            }
        };
        found
            .into_iter()
            .filter(|p| {
                p.extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| x.eq_ignore_ascii_case("pdf"))
            })
            .collect()
    } else {
        vec![path.to_path_buf()]
    };
    let (mut pages_total, mut pages_routed, mut ms_total) = (0usize, 0usize, 0.0f64);
    let mut failed = 0usize;
    let (mut tables_total, mut tables_suspect) = (0usize, 0usize);
    let mut heading_doubt = 0usize;
    // Once per run: what the config file says about escalation changes the
    // crops `CROPS` counts, as it changes the ones `convert` sends.
    // The mode decided as `convert` decides it, said so the counts are read
    // against it.
    let mut tiers = crate::commands::common::TierConfig::from_env();
    let flags = crate::commands::common::ModeFlags {
        mode,
        plans_only: true,
        ..Default::default()
    };
    let mode = match tiers.resolve_mode(&flags, false, false) {
        Ok(r) => {
            say!("mode: {} (from {})", r.mode, r.source);
            r.mode
        }
        Err(e) => {
            say!("error: {e}");
            return 2;
        }
    };
    // Only `vlm` sends a crop to a model. Below it there is nothing to
    // price, and a count would read as a bill the run never pays.
    let counts_crops = mode == crate::mode::Mode::Vlm;
    if !counts_crops {
        say!("note: mode {mode} sends nothing to a model, so no crops are counted (--mode vlm counts them)");
    }
    let mut whole_for_columns = 0usize;
    for f in &files {
        let t0 = std::time::Instant::now();
        let doc = match extract_file(f) {
            Ok(d) => d,
            Err(e) => {
                // `triage` prices a deployment, so a file it could not read
                // must not look like a file that needs no escalation.
                say!("error: {}: {e}", f.display());
                failed += 1;
                continue;
            }
        };
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        ms_total += ms;
        let mut routed = Vec::new();
        for p in &doc.pages {
            pages_total += 1;
            let (r, s) = fluree_doc_pdf::route::decide(p);
            match r {
                fluree_doc_pdf::route::Route::Vlm(reason) => {
                    pages_routed += 1;
                    routed.push(format!(
                        "p{} {:?} glyphs={} unicode={:.2} img={:.2}",
                        p.index + 1,
                        reason,
                        s.glyphs,
                        s.unicode_rate,
                        s.image_coverage
                    ));
                }
                fluree_doc_pdf::route::Route::VlmRegions(regions) => {
                    pages_routed += 1;
                    routed.push(format!(
                        "p{} Regions({}) glyphs={} img={:.2} {:?}",
                        p.index + 1,
                        regions.len(),
                        s.glyphs,
                        s.image_coverage,
                        regions
                            .iter()
                            .map(|b| (b.x0 as i64, b.y0 as i64, b.x1 as i64, b.y1 as i64))
                            .collect::<Vec<_>>()
                    ));
                }
                fluree_doc_pdf::route::Route::Deterministic => {}
            }
        }
        // Table-structure escalation: regions whose detected structure
        // disagrees with itself. Separate from page routing — the page is
        // readable, one table on it is not.
        let mut suspects = Vec::new();
        let mut doubt: Vec<fluree_doc_pdf::heading::Doubt> = Vec::new();
        let mut figure_doubt: Vec<fluree_doc_pdf::figure::Doubt> = Vec::new();
        let mut column_doubts: Vec<(usize, fluree_doc_pdf::column::Doubt)> = Vec::new();
        let mut crops = 0usize;
        {
            let raw = std::fs::read(f)
                .ok()
                .and_then(|b| fluree_doc_pdf::open(b).ok());
            if let Some((mut d, raw)) =
                raw.and_then(|raw| Some((fluree_doc_pdf::extract_pdf(&raw).ok()?, raw)))
            {
                let ol = fluree_doc_pdf::outline::extract(&raw);
                // Crops are chosen from the document as extracted, which
                // the analysis below changes.
                let extracted = d.clone();
                // Anchors on, so the crop count below is the one a reader
                // would be handed. Heading doubt does not count them.
                let mut ropts = opts_for();
                ropts.emit_anchors = true;
                let a = fluree_doc_pdf::document::analyze_with(&mut d, &ol, &ropts);
                doubt = a.suspect_headings.clone();
                figure_doubt = a.suspect_figures.clone();
                // From the document as extracted, as the crops are chosen,
                // so each COLUMN page is one `CROPS` counts when column
                // doubt escalates.
                column_doubts = extracted
                    .pages
                    .iter()
                    .filter_map(|p| {
                        fluree_doc_pdf::document::column_doubt(p, &a).map(|c| (p.index, c))
                    })
                    .collect();
                if counts_crops {
                    let stem = crate::commands::common::stem_of(f);
                    let (n, reasons) = priced(&extracted, &a, stem, &tiers);
                    crops = n;
                    whole_for_columns += crate::escalate::jobs::whole_for_columns(&reasons);
                }
                tables_total += a.tables;
                tables_suspect += a.suspect_tables.len();
                for s in &a.suspect_tables {
                    suspects.push(format!(
                        "p{} {:?} cols={:?}",
                        s.page + 1,
                        s.reason,
                        s.fragment_cols
                    ));
                }
            }
        }
        let name = f.file_stem().and_then(|x| x.to_str()).unwrap_or("?");
        if !suspects.is_empty() {
            crate::term::show_row(&[&name, &"TABLE", &suspects.join("; ")]);
        }
        if !doubt.is_empty() {
            heading_doubt += 1;
            for d in &doubt {
                crate::term::show_row(&[
                    &name,
                    &"HEADING",
                    &format_args!(
                        "p{} {} of {} elements are titles ({:.0}% in doubt), {} corroborated, {} template",
                        d.page + 1,
                        d.titles,
                        d.elements,
                        d.density * 100.0,
                        d.corroborated,
                        d.template
                    ),
                ]);
            }
        }
        for d in &figure_doubt {
            crate::term::show_row(&[
                &name,
                &"FIGURE",
                &format_args!(
                    "p{} {:.0}% of the page's text sits inside its drawings ({} chars)",
                    d.page + 1,
                    d.share * 100.0,
                    d.chars
                ),
            ]);
        }
        let column_doubt = !column_doubts.is_empty();
        for (page, c) in &column_doubts {
            crate::term::show_row(&[
                &name,
                &"COLUMN",
                &format_args!(
                    "p{} {} column(s) found, {} gutter(s) visible only in a band covering {:.0}% of rows",
                    page + 1, c.found, c.missed, c.band * 100.0
                ),
            ]);
        }
        // What the model would be handed at most, before anything is sent:
        // the number a consumer's cap is measured against. Counted before
        // OCR reads, which settles some of them without the model, so the
        // run sends this many or fewer.
        if crops > 0 {
            crate::term::show_row(&[
                &name,
                &"CROPS",
                &format_args!(
                    "{crops} crop(s) at most would be read by the model (counted before OCR reads)"
                ),
            ]);
        }
        // The report is only useful if it says what to do about it. These
        // pages are the ones that read across their panels, and they do not
        // escalate unless a corpus asks for it; where it does, `CROPS`
        // already counts them.
        if column_doubt && files.len() == 1 {
            if let Some(advice) = crate::escalate::jobs::column_advice(&tiers) {
                show!();
                show!("{advice}");
            }
        }
        if routed.is_empty() {
            // For a single file, show the signals even when nothing routes —
            // threshold tuning needs to see the near-misses.
            if std::env::var_os("FDOC_ROUTE_VERBOSE").is_some() || files.len() == 1 {
                for p in &doc.pages {
                    let (_, s) = fluree_doc_pdf::route::decide(p);
                    crate::term::show_row(&[
                        &name,
                        &"deterministic",
                        &format_args!("{ms:.1}ms"),
                        &format_args!(
                            "p{} glyphs={} unicode={:.2} img={:.2} n_img={} boxes={:?} page={}x{}",
                            p.index + 1,
                            s.glyphs,
                            s.unicode_rate,
                            s.image_coverage,
                            p.images.len(),
                            p.images
                                .iter()
                                .take(3)
                                .map(|b| (
                                    b.bbox.x0 as i64,
                                    b.bbox.y0 as i64,
                                    b.bbox.x1 as i64,
                                    b.bbox.y1 as i64,
                                    b.texty
                                ))
                                .collect::<Vec<_>>(),
                            p.width as i64,
                            p.height as i64
                        ),
                    ]);
                }
            } else {
                crate::term::show_row(&[&name, &"deterministic", &format_args!("{ms:.1}ms")]);
            }
        } else {
            crate::term::show_row(&[
                &name,
                &"ROUTE",
                &format_args!("{ms:.1}ms"),
                &routed.join("; "),
            ]);
        }
    }
    if files.len() > 1 {
        show!(
            "{} tables, {} with disagreeing structure ({:.1}%) — model-tier candidates",
            tables_total,
            tables_suspect,
            tables_suspect as f64 * 100.0 / tables_total.max(1) as f64
        );
        show!(
            "{heading_doubt} of {} documents have a doubtful heading hierarchy ({:.1}%)",
            files.len(),
            heading_doubt as f64 * 100.0 / files.len().max(1) as f64
        );
        show!();
        show!(
            "{} files, {} pages, {} routed ({:.1}%), deterministic parse {:.1}ms total",
            files.len(),
            pages_total,
            pages_routed,
            pages_routed as f64 * 100.0 / pages_total.max(1) as f64,
            ms_total
        );
    }
    if let Some(note) = crate::escalate::jobs::column_note(&tiers, whole_for_columns) {
        say!("{note}");
    }
    if failed > 0 {
        say!("{failed} file(s) could not be read");
        return 1;
    }
    0
}
