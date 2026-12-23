//! What reading a `winmail.dat` holds at most, as the allocator counts it,
//! where it repeats a list of properties that ends in a type the format
//! gives no length for: a few bytes of the stream each, and a note each of
//! what was passed over. The notes are bounded, so the stream is held at
//! about its own size, not at a note's per few bytes. One test alone in its
//! binary, so no other thread allocates meanwhile.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The system allocator, counting the bytes held and the most held.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(n: usize) {
    PEAK.fetch_max(HELD.fetch_add(n, Relaxed) + n, Relaxed);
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
        HELD.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, size) };
        if !q.is_null() {
            if size > layout.size() {
                grew(size - layout.size());
            } else {
                HELD.fetch_sub(layout.size() - size, Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// A TNEF attribute at `level` (1 a message's, 2 a file's).
fn attribute(level: u8, id: u16, value: &[u8]) -> Vec<u8> {
    let mut v = vec![level];
    v.extend(id.to_le_bytes());
    v.extend([0x06, 0]);
    v.extend((value.len() as u32).to_le_bytes());
    v.extend(value);
    let sum = value.iter().fold(0u16, |s, &b| s.wrapping_add(b.into()));
    v.extend(sum.to_le_bytes());
    v
}

const ATT_BODY: u16 = 0x800C;
const ATT_ATTACH_REND_DATA: u16 = 0x9002;
const ATT_MESSAGE_PROPS: u16 = 0x9003;
const ATT_ATTACHMENT_PROPS: u16 = 0x9005;

/// A stream of about `size` bytes: a body, then `id`, at `level`, over and
/// over, each a list of one property of a server's entry id (0x00FB), a
/// type nothing says the length of. A file's are set in one file. With
/// how many lists it holds.
fn repeated(level: u8, id: u16, size: usize) -> (Vec<u8>, usize) {
    let mut v = vec![0x78, 0x9F, 0x3E, 0x22, 0x01, 0x00];
    v.extend(attribute(1, ATT_BODY, b"Body text."));
    if level == 2 {
        v.extend(attribute(2, ATT_ATTACH_REND_DATA, &[0; 14]));
    }
    let list = [1u32.to_le_bytes(), [0xFB, 0x00, 0x00, 0x37]].concat();
    let one = attribute(level, id, &list);
    let mut lists = 0;
    while v.len() < size {
        v.extend(&one);
        lists += 1;
    }
    (v, lists)
}

#[test]
fn properties_passed_over_by_the_hundred_thousand_are_held_at_the_streams_size() {
    const SIZE: usize = 5_000_000;
    // A note a list; the file, which holds no bytes, one more for that.
    for (level, id, of, others) in [
        (1, ATT_MESSAGE_PROPS, "the message's properties", 0),
        (
            2,
            ATT_ATTACHMENT_PROPS,
            "attachment with no name: its properties",
            1,
        ),
    ] {
        let (bytes, lists) = repeated(level, id, SIZE);

        let base = HELD.load(Relaxed);
        PEAK.store(base, Relaxed);
        let email = fluree_doc_email::parse(&bytes).unwrap();
        let peak = PEAK.load(Relaxed) - base;
        // As many notes as a message keeps, and the rest counted.
        let notes = &email.left_out;
        assert_eq!(notes.len(), 21, "{notes:?}");
        assert!(notes[0].starts_with(of), "{}", notes[0]);
        let more: usize = notes[20]
            .strip_prefix("and ")
            .and_then(|n| n.strip_suffix(" more"))
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("{}", notes[20]));
        assert_eq!(more + 20, lists + others, "{more} more of {lists}");
        // A note each, some 95 bytes per 19 of the stream, then cloned,
        // was 18 times its size; a file's attributes copied out of the
        // stream's list, 5 times. What is held now is that list, 24 bytes
        // an attribute, as it grows.
        assert!(peak < 3 * SIZE, "{peak} bytes held at most, level {level}");
    }
}
