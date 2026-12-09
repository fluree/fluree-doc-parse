//! Every record of a directory reads, its tables hold it whole, and its
//! default plan reads it alike within a document's default budget.
//!
//! Ignored by default: the corpus is not in the repository. Run it on a
//! directory of exports with
//!
//! ```text
//! RECORD_CORPUS_DIR=/path/to/exports \
//!     cargo test -p fluree-doc-record --test corpus -- --ignored --nocapture
//! ```
//!
//! It prints what it saw: files read, the tables found and how many rows
//! each group holds across the corpus.

use fluree_doc_model::budget::Budget;
use fluree_doc_record::{
    default_plan, groups, groups_within, read, read_document, read_document_within, sniff, tables,
    tables_within, Record, RecordTable, TableKind,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn corpus() -> Vec<PathBuf> {
    let dir = std::env::var_os("RECORD_CORPUS_DIR")
        .expect("RECORD_CORPUS_DIR names the directory of records to read");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("RECORD_CORPUS_DIR is a readable directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files
}

/// What is wrong with a record's tables, if anything is.
fn check(record: &Record, tables: &[RecordTable]) -> Result<(), String> {
    let root = tables.first().ok_or("no table")?;
    if root.kind != TableKind::Root || root.rows.len() != 1 || root.rows[0].parent.is_some() {
        return Err(format!("root table {} is not one row", root.name));
    }
    for t in tables {
        let parent_rows = match &t.kind {
            TableKind::Root => continue,
            TableKind::Track => 1,
            TableKind::Group { parent } => tables
                .iter()
                .find(|p| &p.name == parent)
                .ok_or_else(|| format!("{}: no parent table {parent}", t.name))?
                .rows
                .len(),
        };
        let mut seen: BTreeMap<usize, usize> = BTreeMap::new();
        for r in &t.rows {
            let parent = r
                .parent
                .ok_or_else(|| format!("{}: a row with no parent", t.name))?;
            if parent >= parent_rows {
                return Err(format!("{}: parent row {parent} out of range", t.name));
            }
            let next = seen.entry(parent).or_default();
            if r.position != *next {
                return Err(format!("{}: position {} after {next}", t.name, r.position));
            }
            *next += 1;
            if (t.kind == TableKind::Track) != r.start_ms.is_some() {
                return Err(format!("{}: timing on the wrong rows", t.name));
            }
        }
        let used: BTreeSet<&String> = t.rows.iter().flat_map(|r| r.cells.keys()).collect();
        let columns: BTreeSet<&String> = t.columns.iter().collect();
        if used != columns || columns.len() != t.columns.len() {
            return Err(format!("{}: columns are not the cells' keys", t.name));
        }
    }
    let held: usize = tables
        .iter()
        .flat_map(|t| &t.rows)
        .flat_map(|r| r.cells.values())
        .map(Vec::len)
        .sum();
    let fields = record.fields.len()
        + record
            .tracks
            .iter()
            .flat_map(|t| &t.segments)
            .map(|s| s.fields.len())
            .sum::<usize>();
    if held != fields {
        return Err(format!("{held} values in cells for {fields} fields"));
    }
    Ok(())
}

#[test]
#[ignore = "reads the directory RECORD_CORPUS_DIR names"]
fn every_record_reads_and_its_tables_hold_it() {
    let files = corpus();
    let mut records = Vec::new();
    let mut failures = Vec::new();
    for path in &files {
        let bytes = std::fs::read(path).expect("a readable file");
        if !matches!(sniff(&bytes), Some(fluree_doc_record::Sniffed::Record(_))) {
            failures.push(format!("{}: not sniffed as a record", path.display()));
            continue;
        }
        match read(&bytes) {
            Ok(r) => records.push(r),
            Err(e) => failures.push(format!("{}: {e}", path.display())),
        }
    }
    // The groups of the kind: what any record of the same syntax and root
    // shows, found alike within a default budget.
    let mut kinds: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for (r, path) in records.iter().zip(&files) {
        let shown = groups(r);
        if groups_within(r, &mut Budget::default()).as_ref() != Ok(&shown) {
            failures.push(format!(
                "{}: groups otherwise within the limit",
                path.display()
            ));
        }
        kinds
            .entry((r.syntax.tag().to_string(), r.root.clone()))
            .or_default()
            .extend(shown);
    }

    // Table name to (records holding a row of it, rows).
    let mut seen: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut read_elements = 0;
    for (r, path) in records.iter().zip(&files) {
        let known = &kinds[&(r.syntax.tag().to_string(), r.root.clone())];
        let t = tables(r, known);
        if let Err(e) = check(r, &t) {
            failures.push(format!("{}: {e}", path.display()));
        }
        // Within a default budget, a real export's tables are the same.
        if tables_within(r, known, &mut Budget::default()).as_ref() != Ok(&t) {
            failures.push(format!(
                "{}: tables otherwise within the limit",
                path.display()
            ));
        }
        for table in &t {
            let entry = seen.entry(table.name.clone()).or_default();
            entry.0 += usize::from(!table.rows.is_empty());
            entry.1 += table.rows.len();
        }
        if let Some(plan) = default_plan(r) {
            let whole = read_document(r, &plan);
            // Within a default budget, a real export reads as it does
            // without one.
            match read_document_within(r, &plan, &mut Budget::default()) {
                Ok(within)
                    if serde_json::to_string(&within.elements).ok()
                        == serde_json::to_string(&whole.elements).ok() => {}
                Ok(_) => failures.push(format!(
                    "{}: read otherwise within the limit",
                    path.display()
                )),
                Err(e) => failures.push(format!("{}: {e}", path.display())),
            }
            read_elements += whole.elements.len();
        }
    }

    println!(
        "files: {}, read: {}, failures: {}",
        files.len(),
        records.len(),
        failures.len()
    );
    for ((syntax, root), groups) in &kinds {
        let n = records
            .iter()
            .filter(|r| r.syntax.tag() == syntax && &r.root == root)
            .count();
        println!("kind {syntax} root={root:?}: {n} records, groups {groups:?}");
    }
    println!("tables: {} distinct", seen.len());
    for (name, (holding, rows)) in &seen {
        println!("  {name}: {rows} rows in {holding} records");
    }
    println!("elements read by the default plans: {read_elements}");
    for f in failures.iter().take(20) {
        println!("failure: {f}");
    }
    assert!(!files.is_empty(), "the directory holds no file");
    assert!(failures.is_empty(), "{} failures", failures.len());
}
