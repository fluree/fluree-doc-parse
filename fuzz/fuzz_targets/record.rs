//! A record: XML, JSON or a media asset (AXF), as `convert` reads one with
//! a reading plan. Read within one document's budget, and on that budget
//! its groups, its tables, and its document: by its default plan for an
//! asset, else by a plan that reads each of its first fields as text, a
//! title or a heading (the input's first byte picks which).
//!
//! The budget's memory is picked by the input's last byte: from 2 to 30
//! times its size and a kilobyte, about what reading a record takes (4 to
//! 19 times, over the corpus), so that most inputs meet the limit at one
//! step or another, or the fuzz targets' default for one in sixteen. A
//! record read is held on a second budget of what it takes and up to 1.75
//! times the input's size and a kilobyte more (0 to 7 quarters of it), and
//! the steps after reading run again on it: a
//! limit they meet. Each
//! step refused leaves the budget as it found it, and each step done
//! leaves it spent at what it keeps (the record at its footprint, the
//! groups at theirs).
#![no_main]
use fluree_doc_model::budget::{limited_to, limits, Budget};
use fluree_doc_record::{Content, ContentKind, ReadingPlan, Record};
use libfuzzer_sys::fuzz_target;

/// A plan reading the record's first fields, `pick` choosing each one's
/// kind.
fn plan_of(record: &fluree_doc_record::Record, pick: u8) -> ReadingPlan {
    let mut content: Vec<Content> = Vec::new();
    for (i, f) in record.fields.iter().enumerate() {
        if content.len() == 8 {
            break;
        }
        if content.iter().any(|c| c.field == f.name) {
            continue;
        }
        let kind = match (usize::from(pick) + i) % 3 {
            0 => ContentKind::Text,
            1 => ContentKind::Title,
            _ => ContentKind::Heading,
        };
        content.push(Content {
            field: f.name.clone(),
            kind,
        });
    }
    let first = record.fields.first().map(|f| f.name.clone());
    ReadingPlan {
        null_values: vec!["null".into()],
        created: first.clone(),
        modified: first,
        content,
        ..Default::default()
    }
}

/// The memory the budget holds for `data`: 2 to 30 times its size and a
/// kilobyte, by its last byte; the default for one input in sixteen
/// (`None`).
fn memory_for(data: &[u8]) -> Option<u64> {
    let last = data.last().copied().unwrap_or(0);
    if last % 16 == 15 {
        return None;
    }
    let size = u64::try_from(data.len()).unwrap_or(u64::MAX);
    Some(
        size.saturating_add(1024)
            .saturating_mul(2 + 2 * u64::from(last % 16)),
    )
}

/// Run `step` on `budget`: refused, it gives back all it spent; done, the
/// budget holds what it held before and what `kept` says the result holds.
fn step<T, E>(
    budget: &mut Budget,
    step: impl FnOnce(&mut Budget) -> Result<T, E>,
    kept: impl FnOnce(&T) -> Option<u64>,
) -> Option<T> {
    let before = budget.memory_spent();
    match step(budget) {
        Ok(out) => {
            if let Some(kept) = kept(&out) {
                assert_eq!(budget.memory_spent(), before + kept);
            }
            Some(out)
        }
        Err(_) => {
            assert_eq!(
                budget.memory_spent(),
                before,
                "a refused step gave back less"
            );
            None
        }
    }
}

/// The steps after reading `record`, on `budget`: its groups, its tables,
/// and its document by `plan`.
fn after_reading(record: &Record, plan: &ReadingPlan, budget: &mut Budget) {
    let groups = step(
        budget,
        |b| fluree_doc_record::groups_within(record, b),
        |g| Some(fluree_doc_record::groups_footprint(g) as u64),
    );
    if let Some(groups) = groups {
        // The tables stay spent at what building them spent.
        let _ = step(
            budget,
            |b| fluree_doc_record::tables_within(record, &groups, b),
            |_| None,
        );
    }
    if let Some(converted) = step(
        budget,
        |b| fluree_doc_record::read_document_within(record, plan, b),
        |_| None,
    ) {
        fluree_doc_parse_fuzz::check(&converted.elements);
    }
}

/// `f` on a budget of `memory` (the default when `None`), at the costs of
/// the output `data` is read for.
fn on_budget<R>(data: &[u8], memory: Option<u64>, f: impl FnOnce(&mut Budget) -> R) -> R {
    let mut held = limits();
    if let Some(memory) = memory {
        held.memory = memory;
    }
    fluree_doc_parse_fuzz::reading(data, || limited_to(held, || f(&mut Budget::default())))
}

fuzz_target!(|data: &[u8]| {
    let _ = fluree_doc_record::sniff(data);
    let plan_for = |record: &Record| {
        fluree_doc_record::default_plan(record)
            .unwrap_or_else(|| plan_of(record, data.first().copied().unwrap_or(0)))
    };
    // Read on the memory the input picks, and the steps after it on the
    // same budget.
    let footprint = |r: &Record| Some(fluree_doc_record::record_footprint(r) as u64);
    let Some(record) = on_budget(data, memory_for(data), |budget| {
        let record = step(
            budget,
            |b| fluree_doc_record::read_within(data, b),
            footprint,
        )?;
        after_reading(&record, &plan_for(&record), budget);
        Some(record)
    }) else {
        return;
    };
    // Then the steps after it on a budget holding the record and up to
    // 1.75 times the input's size and a kilobyte more (0 to 7 quarters of
    // it), the first byte picking: a limit they
    // meet. A caller holding a record read with another budget spends it
    // first.
    let held = fluree_doc_record::record_footprint(&record) as u64;
    let size = u64::try_from(data.len()).unwrap_or(u64::MAX);
    let more = size.saturating_add(1024) * u64::from(data.first().copied().unwrap_or(0) % 8) / 4;
    on_budget(data, Some(held + more), |budget| {
        budget.spend_blocks(held as usize).expect("the record fits");
        after_reading(&record, &plan_for(&record), budget);
    });
});
