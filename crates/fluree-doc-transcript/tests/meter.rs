//! What grouping captions into turns allocates, measured by the allocator,
//! against what it tells its [`Meter`].
//!
//! A meter told of every block before it is allocated, and of every block
//! freed, holds at its most at least what the grouping held at its peak, and
//! at the end exactly the turns returned. The captions are the shapes that
//! cost far more than their length: a voice tag every few bytes, words of
//! one letter, a label on every line.
//!
//! A refused grouping gives back what it held and tells the meter: after
//! the refusal, the meter holds nothing of it, and one meter shared across
//! a refused grouping and a later one counts the later one alone.
//!
//! One test, its cases one after the other: the allocator's count is the
//! whole process's.

use fluree_doc_transcript::{caption_turns, caption_turns_within, Caption, Meter, Refused};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The system allocator, counting what is held and its peak.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let held = HELD.fetch_add(by, Ordering::Relaxed) + by;
    PEAK.fetch_max(held, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grew(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // Both blocks are held while the bytes are copied across.
        grew(size);
        let q = unsafe { System.realloc(p, layout, size) };
        if q.is_null() {
            HELD.fetch_sub(size, Ordering::Relaxed);
        } else {
            HELD.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        q
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A meter that allows up to `limit` bytes held, and keeps its most. A
/// block it refuses is not held: never allocated, never freed.
struct Held {
    limit: usize,
    now: usize,
    most: usize,
    /// The blocks asked for, and the one to refuse whatever its size.
    asked: usize,
    refuse: Option<usize>,
}

impl Held {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            now: 0,
            most: 0,
            asked: 0,
            refuse: None,
        }
    }

    /// A meter that refuses the `nth` block asked for, counted from 1.
    fn refusing(nth: usize) -> Self {
        Self {
            refuse: Some(nth),
            ..Self::new(usize::MAX)
        }
    }
}

impl Meter for Held {
    fn allocate(&mut self, bytes: usize) -> Result<(), Refused> {
        self.asked += 1;
        if self.now + bytes > self.limit || self.refuse == Some(self.asked) {
            return Err(Refused);
        }
        self.now += bytes;
        self.most = self.most.max(self.now);
        Ok(())
    }

    fn free(&mut self, bytes: usize) {
        self.now = self
            .now
            .checked_sub(bytes)
            .expect("freed more than allocated");
    }
}

fn cap(start_ms: u64, text: String) -> Caption {
    Caption {
        start_ms,
        end_ms: start_ms + 900,
        text,
    }
}

/// One caption of `unit` repeated `n` times.
fn long(unit: &str, n: usize) -> Vec<Caption> {
    vec![cap(0, unit.repeat(n))]
}

/// `n` captions, the `i`-th `f(i)`, a second apart.
fn many(n: usize, f: impl Fn(usize) -> String) -> Vec<Caption> {
    (0..n).map(|i| cap(i as u64 * 1_000, f(i))).collect()
}

#[test]
fn the_meter_holds_what_grouping_holds() {
    let cases: Vec<(&str, Vec<Caption>)> = vec![
        ("voice tags", long("x<v>", 20_000)),
        ("named voices", long("x<v a>y<v b>", 10_000)),
        ("voices closed", long("<v Ada Park>x</v> ", 10_000)),
        ("one-letter words", long("x ", 50_000)),
        ("one-letter lines", long("x\n", 20_000)),
        ("dashes", long("- x\n", 20_000)),
        (
            "overrides and references",
            long("{\\an8}a &amp; b &lt; ", 10_000),
        ),
        ("stray angles", long("a < b ", 10_000)),
        ("labels", many(5_000, |i| format!("Ada Park: line {i}."))),
        (
            "numbered labels",
            many(5_000, |i| format!("Speaker {}: yes.", i % 3)),
        ),
        ("label alone", many(5_000, |_| "Ada Park:".into())),
        (
            "rolling",
            many(5_000, |i| format!("line {i}\nline {}", i + 1)),
        ),
        ("words", many(20_000, |i| format!("- Word {i}."))),
    ];
    for (case, captions) in &cases {
        let mut meter = Held::new(usize::MAX);
        let before = HELD.load(Ordering::Relaxed);
        PEAK.store(before, Ordering::Relaxed);
        let turns = caption_turns_within(captions, &mut meter).unwrap();
        let peak = PEAK.load(Ordering::Relaxed) - before;
        let kept = HELD.load(Ordering::Relaxed) - before;
        assert!(
            peak <= meter.most,
            "{case}: the grouping held {peak} bytes, the meter {}",
            meter.most
        );
        assert_eq!(kept, meter.now, "{case}: what is kept is the turns");
        assert_eq!(turns, caption_turns(captions), "{case}");
        // A meter that allows less than the most is refused, and holds
        // nothing once it is: refused at any point of the grouping, every
        // block it held is given back and told.
        for limit in (0..20).map(|k| meter.most / 20 * k).chain([meter.most - 1]) {
            let mut short = Held::new(limit);
            let before = HELD.load(Ordering::Relaxed);
            assert_eq!(
                caption_turns_within(captions, &mut short),
                Err(Refused),
                "{case} at {limit}"
            );
            assert_eq!(
                short.now, 0,
                "{case}: refused at {limit}, the meter still holds"
            );
            assert_eq!(HELD.load(Ordering::Relaxed), before, "{case} at {limit}");
        }
    }

    // Refused at each block in turn, on captions small enough to try them
    // all: every way out of the grouping gives back what it held.
    let small: Vec<(&str, Vec<Caption>)> = vec![
        ("voice tags", long("x<v>", 3)),
        ("named voices", long("x<v a>y<v b>", 3)),
        ("voices closed", long("<v Ada Park>x</v> ", 3)),
        ("dashes", long("- x\n", 3)),
        (
            "overrides and references",
            long("{\\an8}a &amp; b &lt; ", 3),
        ),
        ("labels", many(4, |i| format!("Ada Park: line {i}."))),
        ("label alone", many(3, |_| "Ada Park:".into())),
        ("rolling", many(4, |i| format!("line {i}\nline {}", i + 1))),
        (
            "labels and lines that go on",
            many(6, |i| {
                if i % 3 == 0 {
                    format!("Speaker {}: so.", i % 2)
                } else {
                    format!("and on {i}")
                }
            }),
        ),
    ];
    for (case, captions) in &small {
        let mut meter = Held::new(usize::MAX);
        caption_turns_within(captions, &mut meter).unwrap();
        for nth in 1..=meter.asked {
            let mut refusing = Held::refusing(nth);
            let before = HELD.load(Ordering::Relaxed);
            assert_eq!(
                caption_turns_within(captions, &mut refusing),
                Err(Refused),
                "{case}: block {nth}"
            );
            assert_eq!(refusing.now, 0, "{case}: refused at block {nth}");
            assert_eq!(HELD.load(Ordering::Relaxed), before, "{case}: block {nth}");
        }
    }

    // One meter across two groupings, the first refused, the second within
    // what is left: what the meter holds after both is the second's turns.
    let large = long("x<v a>y<v b>", 10_000);
    let small = many(100, |i| format!("- Word {i}."));
    let mut alone = Held::new(usize::MAX);
    let turns = caption_turns_within(&small, &mut alone).unwrap();
    let mut shared = Held::new(alone.most * 2);
    assert_eq!(caption_turns_within(&large, &mut shared), Err(Refused));
    assert_eq!(shared.now, 0);
    assert_eq!(caption_turns_within(&small, &mut shared).unwrap(), turns);
    assert_eq!(shared.now, alone.now);
}
