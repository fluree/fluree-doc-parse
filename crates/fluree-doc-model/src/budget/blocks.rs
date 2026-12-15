//! What the allocator takes for a block: the model a reader that spends
//! its budget block by block ([`Budget::spend_blocks`]) measures with.
//!
//! The unit costs of the budget ([`ELEMENT_BYTES`], [`TEXT_BYTES`], …) are
//! each measured once, from a reader through any output, and cover whatever
//! a unit takes on the way. A reader whose structures are its own and are
//! not the document's elements (a record's fields and paths, the tables
//! laid out from them) can do better: it knows the size of each block it is
//! about to ask for, and spends what the allocator will take for it. Two
//! allocators are modelled, the two a Linux build links: glibc's, and
//! musl's (mallocng, which the static builds use). A block is counted at
//! the larger of the two, so a reader that spends every block it allocates
//! before allocating it holds no more than its budget under either.
//! Other allocators (jemalloc, mimalloc) are not modelled, nor what an
//! allocator keeps beyond the blocks it hands out.
//!
//! [`Budget::spend_blocks`]: super::Budget::spend_blocks
//! [`ELEMENT_BYTES`]: super::ELEMENT_BYTES
//! [`TEXT_BYTES`]: super::TEXT_BYTES

/// The bytes the allocator takes for a block of `capacity` bytes, at most,
/// whichever of the two a Linux build links: none for none, else the larger
/// of glibc's block and musl's (mallocng's). One
/// estimate for both, so the budget holds under either: the static builds
/// link musl, the others glibc.
///
/// A string of one byte takes 32 (glibc's least block), which is what makes
/// a million one-letter values cost 32 MB and not one. A block of 157 bytes
/// to 128 KiB may take about half as much again as glibc gives it, which is
/// what musl may give it: 1.5 times, rounded up to the class's 16 bytes
/// (8,192 for 5,437 to 5,448 bytes, 1.5015 times glibc's 5,456, at the
/// most).
pub fn block_footprint(capacity: usize) -> usize {
    if capacity == 0 {
        return 0;
    }
    glibc_block(capacity).max(mallocng_block(capacity))
}

/// The bytes the allocator takes for the block of a hash table of entries
/// `T` (std's `HashMap` and `HashSet`) made to hold `items`: as many
/// buckets as the table takes for them (4 or 8 for fewer than 8, else a
/// power of two at least 8/7 of them), each an entry and a control byte,
/// and a group of 16 control bytes more, in one block
/// ([`block_footprint`]).
pub fn hash_table_footprint<T>(items: usize) -> usize {
    let buckets = match items {
        0 => return 0,
        1..=3 => 4,
        4..=7 => 8,
        _ => (items.saturating_mul(8) / 7).next_power_of_two(),
    };
    let entries = buckets
        .saturating_mul(std::mem::size_of::<T>())
        .saturating_add(15)
        & !15;
    block_footprint(entries.saturating_add(buckets + 16))
}

/// The pages a block of `bytes` is mapped in, when it is mapped on its own.
fn pages(bytes: usize) -> usize {
    bytes.saturating_add(4095) & !4095
}

/// What glibc's `malloc` takes for `capacity` bytes: the block with its
/// 8-byte header rounded up to 16, 32 at least; for a block of 128 KiB or
/// more, which it may map on its own, the pages that hold it and 8 bytes
/// more.
fn glibc_block(capacity: usize) -> usize {
    let chunk = capacity.saturating_add(8 + 15).max(32) & !15;
    if chunk >= 128 << 10 {
        pages(chunk.saturating_add(8))
    } else {
        chunk
    }
}

/// mallocng's size classes (musl 1.2.1 and later), in 16-byte units: a
/// block takes the slot of the first class that holds it and its 4-byte
/// header.
const MALLOCNG_CLASSES: [u16; 48] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 15, 18, 20, 25, 31, 36, 42, 50, 63, 72, 84, 102, 127, 146,
    170, 204, 255, 292, 340, 409, 511, 584, 682, 818, 1023, 1169, 1364, 1637, 2047, 2340, 2730,
    3276, 4095, 4680, 5460, 6552, 8191,
];

/// What musl's `malloc` (mallocng, musl 1.2.5) takes for `capacity` bytes,
/// at most, whatever it has served before:
///
/// - the slot of its size class, or of the class above when the class is
///   even, from 4 to 30 but 6, which mallocng serves from the odd class
///   above while it is little used;
/// - 16 bytes more past 2 KiB, where a slot may be a group of its own and
///   take the group's header;
/// - from 12 KiB, where a block of a little-used class may be mapped on
///   its own, the pages that hold it and its 20 bytes of headers;
/// - in the classes of 13,088 to 26,192 bytes (34 to 38, 35 aside), the
///   pages of the largest block of the class and its headers: mallocng
///   keeps the last group of a class it sees allocated and freed again
///   and again (a class that "bounces", 7 to 38), and a group of one slot
///   mapped for one block serves any smaller one of its class after it, a
///   quarter larger than its slot at most (`free.c`, `okay_to_free`);
/// - from 131,052 bytes, which it maps on its own, the pages that hold it,
///   its headers and 4,080 bytes more: the offset mallocng starts a mapped
///   block at, up to 255 units of 16, which `realloc` keeps when it grows
///   the mapping (`realloc.c`), a page more at most.
///
/// What it does not bound: a block shrunk in place by `realloc`, which
/// mallocng leaves in its slot when the smaller size is of the class below
/// it. A reader that spends blocks shrinks none.
fn mallocng_block(capacity: usize) -> usize {
    const MMAP_THRESHOLD: usize = 131_052;
    // The largest offset of a mapped block, in bytes.
    const MAPPED_OFFSET: usize = 255 * 16;
    if capacity >= MMAP_THRESHOLD {
        return pages(capacity.saturating_add(4 + 16 + MAPPED_OFFSET));
    }
    let mut class = MALLOCNG_CLASSES.partition_point(|&units| 16 * (units as usize) < capacity + 4);
    if (4..32).contains(&class) && class != 6 && class % 2 == 0 {
        class += 1;
    }
    let size = 16 * MALLOCNG_CLASSES[class] as usize;
    let mut slot = size;
    if slot > 2048 {
        slot += 16;
    }
    // The classes a group of one slot, mapped for a larger block of the
    // class than this one, may serve it from: those that may bounce (7 to
    // 38), whose blocks are large enough to be mapped on their own (from 12
    // KiB, 34 and up), and whose largest block's pages are more than its
    // slot (35's are not).
    if (34..=38).contains(&class) {
        slot = slot.max(pages(size + 16));
    }
    if capacity + 20 > 12 << 10 {
        slot = slot.max(pages(capacity + 4 + 16));
    }
    slot
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block is counted at the most either allocator was measured to
    /// take for it: glibc 2.43 (the block's size field, or the pages it is
    /// mapped in) and musl 1.2.5 (the slot mallocng's headers name, or the
    /// pages of a group of one slot, from a fresh start, where it serves
    /// sizes from its coarse classes). The allocators themselves are
    /// measured by `fluree-doc-record`'s `tests/peak_memory.rs`, which
    /// reads their headers.
    #[test]
    fn a_block_is_the_most_either_allocator_takes() {
        assert_eq!(block_footprint(0), 0);
        for (size, glibc, musl) in [
            (1, 32, 16),
            (12, 32, 16),
            (24, 32, 32),
            (25, 48, 32),
            (29, 48, 48),
            (157, 176, 240),
            (328, 336, 496),
            (2_717, 2_736, 4_096),
            (5_437, 5_456, 8_192),
            (12_281, 12_304, 16_384),
            (65_536, 65_552, 69_632),
            (131_052, 135_168, 131_072),
            (131_053, 135_168, 135_168),
            (200_000, 200_704, 200_704),
            (1 << 20, 1_052_672, 1_052_672),
            // A block of a class mallocng sees bounce, served from a group
            // of one slot mapped for the largest block of its class.
            (11_000, 11_024, 16_384),
            (24_000, 24_016, 28_672),
            // A mapped block grown by `realloc`, its offset kept.
            (196_550, 196_608, 200_704),
        ] {
            let b = block_footprint(size);
            assert!(b >= glibc.max(musl), "{size}: {b}");
        }
        // Exactly, where a class is taken as mallocng takes it.
        assert_eq!(block_footprint(157), 240);
        assert_eq!(block_footprint(1), 32);
        assert_eq!(block_footprint(1 << 20), 1_052_672 + 4_096);
        // The pages of the largest block of the class, not of this one.
        assert_eq!(block_footprint(11_000), 16_384);
    }

    /// About half again as much as glibc's block, at the most, past the
    /// smallest: 1.5015 times from 5,437 to 5,448 bytes, where class 30 is
    /// served from 31.
    #[test]
    fn a_block_is_at_most_about_half_again_glibcs() {
        let (mut worst, mut at) = (0f64, 0);
        for size in 157..(128 << 10) {
            let r = block_footprint(size) as f64 / glibc_block(size) as f64;
            if r > worst {
                (worst, at) = (r, size);
            }
        }
        assert_eq!(at, 5_437);
        assert_eq!(block_footprint(5_448), block_footprint(5_437));
        assert_eq!(glibc_block(5_448), glibc_block(5_437));
        assert!((1.5..1.502).contains(&worst), "{worst}");
    }

    /// Never less for a larger block: a block grown in place keeps a slot
    /// its new size is counted at.
    #[test]
    fn a_larger_block_never_counts_less() {
        let mut last = 0;
        for size in 0..300_000 {
            let b = block_footprint(size);
            assert!(b >= last, "{size}");
            last = b;
        }
    }

    #[test]
    fn a_hash_table_is_its_buckets_in_one_block() {
        assert_eq!(hash_table_footprint::<u64>(0), 0);
        // 4 buckets of 8 bytes, 4 control bytes and a group of 16.
        assert_eq!(hash_table_footprint::<u64>(3), block_footprint(32 + 4 + 16));
        // 8/7 of 100, to the next power of two: 128 buckets.
        assert_eq!(
            hash_table_footprint::<u64>(100),
            block_footprint(128 * 8 + 128 + 16)
        );
    }
}
