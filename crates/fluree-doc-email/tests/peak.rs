//! What reading a message holds at most, as the allocator counts it: a file
//! a forwarded message carries, past the budget, is refused before it is
//! copied out of the `winmail.dat`. One test alone in its binary, so no
//! other thread allocates meanwhile.

use fluree_doc_model::budget::within;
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

fn stream(attributes: &[Vec<u8>]) -> Vec<u8> {
    let mut v = vec![0x78, 0x9F, 0x3E, 0x22, 0x01, 0x00];
    v.extend(attributes.concat());
    v
}

/// A list of one property whose value states its length.
fn property(id: u16, ty: u16, value: &[u8]) -> Vec<u8> {
    let mut v = 1u32.to_le_bytes().to_vec();
    v.extend([ty.to_le_bytes(), id.to_le_bytes()].concat());
    v.extend(1u32.to_le_bytes());
    v.extend((value.len() as u32).to_le_bytes());
    v.extend(value);
    v.resize(v.len().next_multiple_of(4), 0);
    v
}

const ATT_BODY: u16 = 0x800C;
const ATT_ATTACH_DATA: u16 = 0x800F;
const ATT_ATTACH_TITLE: u16 = 0x8010;
const ATT_ATTACH_REND_DATA: u16 = 0x9002;
const ATT_MESSAGE_PROPS: u16 = 0x9003;
const ATT_ATTACHMENT_PROPS: u16 = 0x9005;
const IID_MESSAGE: [u8; 16] = [
    0x07, 0x03, 0x02, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46,
];

#[test]
fn a_file_past_the_budget_in_a_forwarded_message_is_refused_before_it_is_copied() {
    const FILE: usize = 3_000_000;
    let opens_file = || attribute(2, ATT_ATTACH_REND_DATA, &[0; 14]);
    let subject: Vec<u8> = "Scan".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let inner = stream(&[
        attribute(1, ATT_MESSAGE_PROPS, &property(0x0037, 0x001F, &subject)),
        opens_file(),
        attribute(2, ATT_ATTACH_TITLE, b"scan.tif\0"),
        attribute(2, ATT_ATTACH_DATA, &vec![7u8; FILE]),
    ]);
    let object = [&IID_MESSAGE[..], &inner].concat();
    let bytes = stream(&[
        attribute(1, ATT_BODY, b"Forwarded."),
        opens_file(),
        attribute(2, ATT_ATTACHMENT_PROPS, &property(0x3701, 0x000D, &object)),
    ]);
    drop((inner, object));

    let base = HELD.load(Relaxed);
    PEAK.store(base, Relaxed);
    let email = within(1 << 20, || fluree_doc_email::parse(&bytes)).unwrap();
    let peak = PEAK.load(Relaxed) - base;
    assert_eq!(email.attachments.len(), 1);
    assert_eq!(email.left_out.len(), 1, "{:?}", email.left_out);
    assert!(
        email.left_out[0].starts_with("in Scan.eml: attachment scan.tif (its .eml would hold"),
        "{}",
        email.left_out[0]
    );
    // Copied, the file alone would be 3 MB held.
    assert!(peak < 1 << 20, "{peak} bytes held at most");
}
