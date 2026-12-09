//! The system allocator, counting for each thread the blocks it holds and
//! their peak, at the estimate's blocks ([`crate::record::heap`]): what a
//! test compares a budget's charge with, so the sizes asked are checked
//! here and the blocks the allocators really take in
//! `tests/peak_memory.rs`. Tests run side by side,
//! each on its own thread, so each counts its own.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

pub(crate) struct Counting;

thread_local! {
    static HELD: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn grew(size: usize) {
    let by = crate::record::heap(size) as isize;
    let _ = HELD.try_with(|held| {
        held.set(held.get() + by);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(held.get())));
    });
}

fn shrank(size: usize) {
    let by = crate::record::heap(size) as isize;
    let _ = HELD.try_with(|held| held.set(held.get() - by));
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
        shrank(layout.size());
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // Both blocks are held while the bytes are copied across.
        grew(size);
        let q = unsafe { System.realloc(p, layout, size) };
        shrank(if q.is_null() { size } else { layout.size() });
        q
    }
}

/// What this thread holds.
pub(crate) fn held() -> usize {
    HELD.with(Cell::get) as usize
}

/// The most `f` held at once on this thread beyond what it held before.
pub(crate) fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = HELD.with(Cell::get);
    PEAK.with(|peak| peak.set(before));
    let out = f();
    (out, (PEAK.with(Cell::get) - before) as usize)
}
