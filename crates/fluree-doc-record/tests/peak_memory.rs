//! What reading a record and building its document, its groups and its
//! tables allocate, measured by the allocator, against the limit they are
//! given.
//!
//! The budget is the document's (`fluree_doc_model::budget::Budget`), which
//! a record's reader and the steps after it spend block by block, at an
//! estimate of what the allocator takes for each block, as they go; this
//! is the check that it holds what it says: the heap at its peak, the
//! caller's bytes aside, against the limit. One budget for the record and
//! all that is built of it, as `fdoc convert` makes it. The inputs are the shapes a budget exists for:
//! a field of one-character lines, a title of one-letter words, an asset
//! of many short captions, a caption of a voice tag every few bytes or of
//! one-letter words; and malformed text whose error would quote a name or
//! a token of megabytes. Before them, the blocks an allocator that has
//! served others hands out, against the estimate.
//!
//! One test, its cases one after the other: the allocator's count is the
//! whole process's.
//!
//! The count is of the blocks the allocator takes, as its own headers say
//! (glibc's chunk, the slot mallocng gives it in a static musl build, a
//! block either maps on its own at its pages): what the estimate models.
//! Counting the sizes asked alone would hide the rounding, a third or more
//! of what a small block takes, and about half again for some sizes under
//! musl. The count is the same on every run, and the largest cases sit
//! close to the limit (above 0.95 of it under glibc): a change that makes
//! an allocation a little larger can turn this red. Before raising a
//! case's size or the threshold, look at what grew: an allocation made
//! before it is charged is the bug this test is for.
//!
//! CI runs it under musl too (the `record-memory-musl` job): `cargo test
//! --target x86_64-unknown-linux-musl --test peak_memory`.

use fluree_doc_model::budget::{block_footprint, Budget, MAX_WORK};
use fluree_doc_record::{
    read_document_within, read_within, record_footprint, ReadingPlan, RecordError,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The system allocator, counting what is held and its peak, in the
/// allocator's own blocks ([`block`]).
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// `p` as an address the compiler knows nothing of: reading the
/// allocator's header before a block `malloc` returned is reading outside
/// the block, which pointer arithmetic on `p` itself (`p.sub`) makes
/// undefined behaviour, and the optimizer may then treat the path as
/// unreachable. The address is hidden from it and stepped back from with
/// `wrapping_sub`, which promises nothing about bounds.
#[cfg(all(target_os = "linux", any(target_env = "gnu", target_env = "musl")))]
fn hidden(p: *mut u8) -> *const u8 {
    std::hint::black_box(p as usize) as *const u8
}

/// The bytes glibc's `malloc` took for the block at `p`: its chunk, from
/// the size word before it, or for a chunk it mapped on its own (flag 2),
/// the pages of the mapping, 16 bytes more.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
unsafe fn block(p: *mut u8, _size: usize) -> usize {
    let word = unsafe { hidden(p).wrapping_sub(8).cast::<usize>().read_volatile() };
    let chunk = word & !7;
    if word & 2 != 0 {
        chunk + 16
    } else {
        chunk
    }
}

/// The bytes musl's `malloc` (mallocng, musl 1.2.1 and later) took for the
/// block at `p`: the slot of its group's size class, read from the group
/// the slot's header points at; for a group of one slot mapped on its own,
/// its pages. Reads mallocng's layout (`meta.h`): a slot's offset in its
/// group in the two bytes before it (four, before those, when it does not
/// fit), the group's header 16 bytes before its first slot, pointing at
/// its `meta`, whose fifth word holds the size class and the mapping's
/// pages.
#[cfg(all(target_os = "linux", target_env = "musl"))]
unsafe fn block(p: *mut u8, size: usize) -> usize {
    const CLASSES: [usize; 48] = [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 15, 18, 20, 25, 31, 36, 42, 50, 63, 72, 84, 102, 127,
        146, 170, 204, 255, 292, 340, 409, 511, 584, 682, 818, 1023, 1169, 1364, 1637, 2047, 2340,
        2730, 3276, 4095, 4680, 5460, 6552, 8191,
    ];
    let p = hidden(p);
    let taken = unsafe {
        let mut offset = usize::from(p.wrapping_sub(2).cast::<u16>().read_unaligned());
        if p.wrapping_sub(4).read_volatile() != 0 {
            offset = p.wrapping_sub(8).cast::<u32>().read_unaligned() as usize;
        }
        let group = p.wrapping_sub(16 * offset + 16);
        let meta = group.cast::<*const usize>().read_volatile();
        let word = meta.add(4).read_volatile();
        let (last, class, pages) = (word & 31, (word >> 6) & 63, word >> 12);
        if last == 0 && pages != 0 {
            pages * 4096
        } else {
            16 * CLASSES[class]
        }
    };
    assert!(taken >= size + 4, "mallocng's layout is not the one read");
    taken
}

/// Elsewhere, glibc's block by its size: the size and an 8-byte header,
/// rounded up to 16, and 32 at least.
#[cfg(not(all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))))]
unsafe fn block(_p: *mut u8, size: usize) -> usize {
    (size + 8 + 15).max(32) & !15
}

fn grew(by: usize) {
    let held = HELD.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(held, Ordering::Relaxed);
}

fn shrank(by: usize) {
    HELD.fetch_sub(by, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grew(unsafe { block(p, layout.size()) });
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        shrank(unsafe { block(p, layout.size()) });
        unsafe { System.dealloc(p, layout) };
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let old = unsafe { block(p, layout.size()) };
        let q = unsafe { System.realloc(p, layout, size) };
        if q.is_null() {
            return q;
        }
        let new = unsafe { block(q, size) };
        if q == p {
            // Grown or shrunk where it was.
            shrank(old);
            grew(new);
        } else {
            // Both blocks were held while the bytes were copied across.
            grew(new);
            shrank(old);
        }
        q
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const LIMIT: usize = 16 << 20;

/// A larger limit, for the shapes that need room to show what they hold.
const LARGE: usize = 256 << 20;

/// A document's budget of `limit` bytes of memory.
fn budget(limit: usize) -> Budget {
    Budget::new(limit as u64, MAX_WORK)
}

/// The most `f` held at once beyond what was held before it.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = HELD.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let out = f();
    (out, PEAK.load(Ordering::Relaxed) - before)
}

/// Read `bytes` and build its document by `plan`, or by the record's
/// default plan, both within [`LIMIT`]: whether it was read, and the peak,
/// as a share of the limit. The plan is the caller's, made before.
fn read(bytes: &[u8], plan: Option<&ReadingPlan>) -> (bool, f64) {
    let default;
    let plan = match plan {
        Some(plan) => plan,
        None => {
            let record = fluree_doc_record::read(bytes).expect("a record");
            default = fluree_doc_record::default_plan(&record).expect("an asset");
            &default
        }
    };
    let (read, peak) = peak_of(|| {
        let mut budget = budget(LIMIT);
        let record = read_within(bytes, &mut budget)?;
        read_document_within(&record, plan, &mut budget).map(|_| ())
    });
    (read.is_ok(), peak as f64 / LIMIT as f64)
}

fn plan(json: &str) -> ReadingPlan {
    serde_json::from_str(json).unwrap()
}

/// An asset of `n` captions, each a segment pointing at its own object.
fn asset(n: usize) -> String {
    let mut out = String::from(
        "<AXFRoot><MAObject mdclass=\"PROGRAM\"><GUID>a</GUID>\
         <Meta name=\"MAINTITLE\">T</Meta><StratumEx name=\"SUBTITLES\"><Group>",
    );
    for i in 0..n {
        out.push_str(&format!(
            "<Segment contentid=\"c{i}\" begin=\"{}\" end=\"{}\"/>",
            i * 1000,
            i * 1000 + 900
        ));
    }
    out.push_str("</Group></StratumEx></MAObject>");
    for i in 0..n {
        out.push_str(&format!(
            "<MAObject mdclass=\"CUE\"><GUID>c{i}</GUID><Meta name=\"TEXT\">- Word {i}.</Meta></MAObject>"
        ));
    }
    out.push_str("</AXFRoot>");
    out
}

/// An asset of two captions, the first `unit` repeated `n` times: a caption
/// shaped to cost far more to group into turns than its length.
fn long_caption(unit: &str, n: usize) -> String {
    format!(
        "<AXFRoot><MAObject mdclass=\"PROGRAM\"><GUID>a</GUID>\
         <Meta name=\"MAINTITLE\">T</Meta><StratumEx name=\"SUBTITLES\"><Group>\
         <Segment contentid=\"c0\" begin=\"0\" end=\"900\"/>\
         <Segment contentid=\"c1\" begin=\"1000\" end=\"1900\"/>\
         </Group></StratumEx></MAObject>\
         <MAObject mdclass=\"CUE\"><GUID>c0</GUID><Meta name=\"TEXT\">{}</Meta></MAObject>\
         <MAObject mdclass=\"CUE\"><GUID>c1</GUID><Meta name=\"TEXT\">End.</Meta></MAObject>\
         </AXFRoot>",
        unit.repeat(n)
    )
}

/// The blocks an allocator that has served others before hands out, read
/// from its headers, against the estimate: a class mallocng sees allocated
/// and freed again and again ("bouncing") keeps a group of one slot mapped
/// for a large block of the class and serves a smaller one from it, and
/// `realloc` grows a mapped block keeping where it starts in its pages.
/// Through `System`, outside the count.
fn a_busy_allocator_s_blocks_are_within_the_estimate() {
    let layout = |size: usize| Layout::from_size_align(size, 8).unwrap();
    // The largest and the least block of mallocng's classes 34, 36, 37 and
    // 38, and two between.
    for (large, small) in [
        (13_084, 10_909),
        (13_000, 11_000),
        (18_700, 16_369),
        (21_820, 18_705),
        (26_188, 21_825),
        (26_180, 24_000),
    ] {
        // Kept from the optimizer, which may drop a block allocated and
        // freed unused.
        for _ in 0..150 {
            let p = std::hint::black_box(unsafe { System.alloc(layout(large)) });
            unsafe { System.dealloc(p, layout(large)) };
        }
        let p = unsafe { System.alloc(layout(small)) };
        let taken = unsafe { block(p, small) };
        unsafe { System.dealloc(p, layout(small)) };
        assert!(
            taken <= block_footprint(small),
            "{small} after {large}: {taken} past {}",
            block_footprint(small)
        );
    }
    let mut size = 192_000;
    let mut p = unsafe { System.alloc(layout(size)) };
    for grown in [196_550, 260_000, 400_000, 1 << 20] {
        p = unsafe { System.realloc(p, layout(size), grown) };
        size = grown;
        let taken = unsafe { block(p, size) };
        assert!(
            taken <= block_footprint(size),
            "{size} grown: {taken} past {}",
            block_footprint(size)
        );
    }
    unsafe { System.dealloc(p, layout(size)) };
}

#[test]
fn reading_and_building_stay_within_the_limit() {
    a_busy_allocator_s_blocks_are_within_the_estimate();
    let text = plan(r#"{"content": [{"field": "a"}]}"#);
    let title = plan(r#"{"content": [{"field": "t", "kind": "title"}]}"#);
    let nothing = plan("{}");
    let lines = |n: usize| format!("<r><a>{}</a></r>", "x\n".repeat(n));
    let words = |n: usize| format!("<r><t>{}</t></r>", "x ".repeat(n));

    let mut cases: Vec<(String, bool, f64)> = Vec::new();
    // A field of one-character lines and a title of one-letter words, from
    // well within the limit to well past it.
    for n in [1_000, 100_000, 1_000_000, 4_000_000] {
        let (ok, share) = read(lines(n).as_bytes(), Some(&text));
        cases.push((format!("{n} lines read as text"), ok, share));
        let (ok, share) = read(words(n).as_bytes(), Some(&title));
        cases.push((format!("{n} words read as a title"), ok, share));
    }
    // An asset of many captions: read alone, and by its default plan.
    for n in [1_000, 20_000, 60_000] {
        let bytes = asset(n);
        let (ok, share) = read(bytes.as_bytes(), Some(&nothing));
        cases.push((format!("{n} captions read"), ok, share));
        let (ok, share) = read(bytes.as_bytes(), None);
        cases.push((format!("{n} captions read by the default plan"), ok, share));
    }

    // One caption of a voice tag every four bytes, of named voices, and of
    // one-letter words: each piece, voice and word is a block of its own.
    for n in [1_000, 100_000, 400_000, 1_000_000] {
        for (name, unit) in [
            ("voice tags", "x&lt;v&gt;"),
            ("named voices", "x&lt;v a&gt;y&lt;v b&gt;"),
            ("one-letter words", "x "),
        ] {
            let (ok, share) = read(long_caption(unit, n).as_bytes(), None);
            cases.push((
                format!("a caption of {n} {name} read by the default plan"),
                ok,
                share,
            ));
        }
    }

    // One long value, as an attribute, an element's text, a JSON string or
    // key, an AXF field: past the limit, refused before it is copied; at
    // two fifths of it, read, and an attribute moved into its field rather
    // than copied there. Read by a plan, its text is an element's, spent
    // at the document's unit cost (`TEXT_BYTES` a byte, for the outputs
    // written after): a twentieth of the limit is read, two fifths are not.
    let at = plan(r#"{"content": [{"field": "@a"}]}"#);
    for (size, name) in [
        (LIMIT / 20, "0.05"),
        (LIMIT / 5 * 2, "0.4"),
        (LIMIT / 5 * 6, "1.2"),
    ] {
        let long = "x".repeat(size);
        for (shape, bytes, plan) in [
            ("an attribute", format!("<r a=\"{long}\"/>"), Some(&at)),
            ("an attribute", format!("<r a=\"{long}\"/>"), Some(&nothing)),
            (
                "an element's text",
                format!("<r><a>{long}</a></r>"),
                Some(&nothing),
            ),
            (
                "a JSON string",
                format!("{{\"a\": \"{long}\"}}"),
                Some(&nothing),
            ),
            (
                "a JSON string with an escape",
                format!("{{\"a\": \"\\n{long}\"}}"),
                Some(&nothing),
            ),
            ("a JSON key", format!("{{\"{long}\": 1}}"), Some(&nothing)),
            (
                "a JSON number",
                format!("{{\"a\": 1{}}}", "0".repeat(size)),
                Some(&nothing),
            ),
            ("an AXF field", long_caption(&long, 1), Some(&nothing)),
            (
                "an AXF class",
                format!("<AXFRoot><MAObject mdclass=\"{long}\"/></AXFRoot>"),
                Some(&nothing),
            ),
        ] {
            let (ok, share) = read(bytes.as_bytes(), plan);
            let plan = if plan == Some(&at) { " by a plan" } else { "" };
            cases.push((
                format!("{shape} of {name} times the limit read{plan}"),
                ok,
                share,
            ));
        }
    }

    // Groups and tables, on the budget the record was read with: the
    // caller holds the groups while the tables are made, and spends
    // nothing of its own.
    let tables_within = |bytes: &[u8], limit: usize| {
        let (read, peak) = peak_of(|| {
            let mut budget = budget(limit);
            let record = read_within(bytes, &mut budget)?;
            let groups = fluree_doc_record::groups_within(&record, &mut budget)?;
            fluree_doc_record::tables_within(&record, &groups, &mut budget).map(|_| ())
        });
        (read.is_ok(), peak as f64 / limit as f64)
    };
    let tables = |bytes: &[u8]| tables_within(bytes, LIMIT);
    for (shape, bytes) in [
        ("1000000 lines", lines(1_000_000)),
        ("60000 captions", asset(60_000)),
        ("20000 captions", asset(20_000)),
        (
            "an attribute of 0.4 times the limit",
            format!("<r a=\"{}\"/>", "x".repeat(LIMIT / 5 * 2)),
        ),
    ]
    .into_iter()
    .chain([3_000, 1_000].map(|per| {
        (
            "a list of objects",
            format!(
                "{{\"a\": [{}{{\"b\": 1}}]}}",
                "{\"b\": 1},".repeat(LIMIT / per)
            ),
        )
    }))
    // Sixty levels of long keys, each under an array: a group at each
    // level, each named by the ones above it, their names taking memory in
    // the square of the depth. The record reads well within the limit.
    .chain(
        [
            ("sixty levels of keys of 2000 bytes", 2_000),
            ("sixty levels of keys of 12500 bytes", 12_500),
            ("sixty levels of keys of 25000 bytes", 25_000),
        ]
        .map(|(shape, len)| (shape, deep_keys(60, len))),
    )
    // A key of a ninth of the limit, which the record holds twice (its
    // path and its name) and its tables three times more: built.
    .chain([(
        "a JSON key of 0.11 times the limit",
        format!("{{\"{}\": 1}}", "k".repeat(LIMIT / 9)),
    )])
    // Many keys, each of a list of one object: a table of one row and one
    // column per key, where a table's first blocks (its list of rows, its
    // list and set of columns) are most of what it takes.
    .chain(
        [
            ("5000 keys of one object each", 5_000),
            ("30000 keys of one object each", 30_000),
        ]
        .map(|(shape, n)| (shape, wide(n))),
    ) {
        let (ok, share) = tables(bytes.as_bytes());
        cases.push((
            format!("{shape} of {} bytes as tables", bytes.len()),
            ok,
            share,
        ));
    }
    // Sixty levels of keys of 30 to 47 kB, at the larger limit: groups
    // of 55 to 86 MB, which fit, held while tables making three more
    // copies of their names are made. The set held is a quarter of what
    // the names take, and the tables must charge it.
    for len in [30_000, 40_000, 47_000] {
        let (ok, share) = tables_within(deep_keys(60, len).as_bytes(), LARGE);
        cases.push((
            format!("sixty levels of keys of {len} bytes as tables at the larger limit"),
            ok,
            share,
        ));
    }
    // At the larger limit: 128500 keys of one object each, and sixty
    // levels of keys of 100 bytes holding 20000 fields at the bottom, each
    // named by the sixty keys above it, so that a column's name is 6 kB
    // and its copies (the set and the list of columns, the cell) are most
    // of what the tables take.
    for (shape, bytes) in [
        ("128500 keys of one object each", wide(128_500)),
        (
            "sixty levels of keys of 100 bytes over 20000 fields",
            deep_wide(60, 100, 20_000),
        ),
    ] {
        let (ok, share) = tables_within(bytes.as_bytes(), LARGE);
        cases.push((format!("{shape} as tables at the larger limit"), ok, share));
    }

    // At three fifths of the limit, a value copied before it is charged
    // passes the limit: an attribute moved into its field reads, a JSON
    // string is refused when it would be copied past the text set aside.
    let long = "x".repeat(LIMIT / 5 * 3);
    for (shape, bytes) in [
        ("an attribute", format!("<r a=\"{long}\"/>")),
        ("a JSON string", format!("{{\"a\": \"{long}\"}}")),
    ] {
        let (ok, share) = read(bytes.as_bytes(), Some(&nothing));
        cases.push((format!("{shape} of 0.6 times the limit read"), ok, share));
    }
    // Malformed text whose error would quote a name or a token of
    // megabytes: refused, its message quoting a few characters of it,
    // within the limit, a small one too.
    let long = |c: &str, n: usize| c.repeat(n);
    for (shape, bytes, limit) in [
        (
            "an end tag closing nothing",
            format!("<r/></{}>", long("x", 10_000_000)),
            LIMIT,
        ),
        (
            "an end tag and no root",
            format!("</{}>", long("x", 10_000_000)),
            LIMIT,
        ),
        (
            "an end tag closing another element",
            format!(
                "<r><{}></{}></r>",
                long("a", 2_700_000),
                long("b", 2_700_000)
            ),
            LIMIT,
        ),
        (
            "an element never closed",
            format!("<r><{}>", long("a", 3_000_000)),
            LIMIT,
        ),
        (
            "a token that is no JSON number",
            format!("{{\"a\": 0{}}}", long("-", 10_000_000)),
            LIMIT,
        ),
        (
            "an end tag closing nothing, at a limit of 1 MiB,",
            format!("<r/></{}>", long("x", 1_000_000)),
            1 << 20,
        ),
    ] {
        let (read, peak) = peak_of(|| read_within(bytes.as_bytes(), &mut budget(limit)));
        match &read {
            Err(RecordError::Malformed(m)) => assert!(m.len() <= 300, "{shape}: {m}"),
            other => panic!("{shape}: {other:?}"),
        }
        cases.push((
            format!("{shape} refused"),
            false,
            peak as f64 / limit as f64,
        ));
    }

    // A JSON list, charged as it grows.
    for n in [100_000, 1_000_000] {
        let nulls = format!("{{\"a\": [{}null]}}", "null,".repeat(n));
        let (ok, share) = read(nulls.as_bytes(), Some(&nothing));
        cases.push((format!("a JSON list of {n} nulls read"), ok, share));
    }

    // An element of many attributes, each of its own name.
    for n in [10_000, 100_000] {
        let attributes: Vec<String> = (0..n).map(|i| format!("a{i}=\"1\"")).collect();
        let bytes = format!("<r {}/>", attributes.join(" "));
        let (ok, share) = read(bytes.as_bytes(), Some(&nothing));
        cases.push((format!("an element of {n} attributes read"), ok, share));
    }

    // What the groups of a record hold at their peak, measured, against
    // the least limit `groups_within` builds them in, on a budget the
    // caller spent the record's footprint on: the charge bounds what the
    // record and its groups hold. Many groups of names of 24
    // bytes, where what the set holds besides the names counts most: a
    // name's block is rounded up by 8 bytes at most under glibc, so the
    // slot the estimate gives each name is what keeps the charge above the
    // count.
    let items: Vec<String> = (0..5_000)
        .map(|i| format!("\"k{i:023}\": [{{\"a\": 1}}]"))
        .collect();
    let bytes = format!("{{{}}}", items.join(", "));
    let before = HELD.load(Ordering::Relaxed);
    let record = read_within(bytes.as_bytes(), &mut budget(LIMIT)).unwrap();
    let record_held = HELD.load(Ordering::Relaxed) - before;
    let holding = |limit: usize| {
        let mut budget = budget(limit);
        let _ = budget.spend_blocks(record_footprint(&record));
        budget
    };
    let (groups, groups_peak) =
        peak_of(|| fluree_doc_record::groups_within(&record, &mut holding(LIMIT)));
    assert_eq!(groups.map(|g| g.len()), Ok(5_000));
    let (mut refused, mut built) = (0, LIMIT);
    while refused + 1 < built {
        let mid = refused + (built - refused) / 2;
        if fluree_doc_record::groups_within(&record, &mut holding(mid)).is_ok() {
            built = mid;
        } else {
            refused = mid;
        }
    }
    println!(
        "5000 groups: the record holds {record_held}, its groups {groups_peak} at their peak, \
         the least limit {built}"
    );
    assert!(record_held + groups_peak <= built);

    for (case, ok, share) in &cases {
        println!(
            "{case}: {} at {share:.3} of the limit",
            if *ok { "read" } else { "refused" }
        );
    }
    let over: Vec<_> = cases.iter().filter(|(_, _, share)| *share > 1.0).collect();
    assert!(over.is_empty(), "past the limit: {over:?}");
    // The shapes past the limit are refused, the ones well within it read.
    assert!(cases.iter().any(|(_, ok, _)| !ok));
    let within = |case: &str| cases.iter().any(|(c, ok, _)| c == case && *ok);
    assert!(within("1000 lines read as text") && within("1000 words read as a title"));
    assert!(within("1000 captions read by the default plan"));
    assert!(within(
        "a caption of 1000 voice tags read by the default plan"
    ));
    assert!(within(
        "a caption of 1000 one-letter words read by the default plan"
    ));
    assert!(within("an attribute of 0.4 times the limit read"));
    assert!(within(
        "an attribute of 0.05 times the limit read by a plan"
    ));
    assert!(!within(
        "an attribute of 0.4 times the limit read by a plan"
    ));
    assert!(within("an element's text of 0.4 times the limit read"));
    assert!(within("an AXF field of 0.4 times the limit read"));
    assert!(within("a JSON string of 0.4 times the limit read"));
    assert!(within("an attribute of 0.6 times the limit read"));
    assert!(within("an element of 10000 attributes read"));
    let built = |case: &str| cases.iter().any(|(c, ok, _)| c.starts_with(case) && *ok);
    let refused = |case: &str| cases.iter().any(|(c, ok, _)| c.starts_with(case) && !ok);
    assert!(built("sixty levels of keys of 2000 bytes"));
    assert!(refused("sixty levels of keys of 25000 bytes"));
    assert!(built("sixty levels of keys of 30000 bytes"));
    assert!(refused("sixty levels of keys of 47000 bytes"));
    assert!(built("a JSON key of 0.11 times the limit"));
    assert!(built("5000 keys of one object each"));
    assert!(refused("30000 keys of one object each"));
    assert!(refused("128500 keys of one object each"));
}

/// A JSON record of `n` keys, each a list of one object of one field.
fn wide(n: usize) -> String {
    let keys: Vec<String> = (0..n).map(|i| format!("\"k{i}\":[{{\"a\":1}}]")).collect();
    format!("{{{}}}", keys.join(","))
}

/// A JSON record of `levels` keys of `len` bytes, each under an array, the
/// last holding an object of `fields` fields.
fn deep_wide(levels: usize, len: usize, fields: usize) -> String {
    let fields: Vec<String> = (0..fields).map(|i| format!("\"k{i}\":1")).collect();
    deep_keys(levels, len).replacen('1', &format!("{{{}}}", fields.join(",")), 1)
}

/// A JSON record of `levels` keys of `len` bytes, each under an array.
fn deep_keys(levels: usize, len: usize) -> String {
    let mut out = String::new();
    for i in 0..levels {
        let key = char::from(b'A' + (i % 26) as u8).to_string().repeat(len);
        out.push_str(&format!("{{\"{key}\":["));
    }
    out.push('1');
    out.push_str(&"]}".repeat(levels));
    out
}
