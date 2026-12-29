//! A WebM file written from frames already encoded: its EBML header, a
//! segment of known size holding its information (a millisecond clock, its
//! duration), its tracks (each `TrackEntry` copied from the file it came
//! from), then clusters of `SimpleBlock`s, a new cluster at each video
//! keyframe or every five seconds.

/// One frame to write: its track number (as its `TrackEntry` states it),
/// its time in milliseconds from the file's start, whether it is a
/// keyframe, its bytes as its track stores them.
pub(crate) struct Block<'a> {
    pub(crate) track: u64,
    pub(crate) time_ms: i64,
    pub(crate) key: bool,
    pub(crate) bytes: &'a [u8],
    /// A video keyframe: a cluster starts at it.
    pub(crate) opens: bool,
}

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const CLUSTER: u32 = 0x1F43_B675;
const TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;

/// The longest a cluster lasts.
const CLUSTER_MS: i64 = 5_000;

fn id_bytes(id: u32) -> Vec<u8> {
    let b = id.to_be_bytes();
    let skip = b.iter().position(|&x| x != 0).unwrap_or(3);
    b[skip..].to_vec()
}

/// A size as an EBML variable-length integer of eight bytes.
fn size(n: usize) -> [u8; 8] {
    let mut b = (n as u64).to_be_bytes();
    b[0] = 0x01;
    b
}

/// An element of `id` holding `body`.
pub(crate) fn element(id: u32, body: &[u8]) -> Vec<u8> {
    let mut e = id_bytes(id);
    e.extend(size(body.len()));
    e.extend(body);
    e
}

fn uint(id: u32, v: u64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let skip = b.iter().position(|&x| x != 0).unwrap_or(7);
    element(id, &b[skip..])
}

/// A track number as a block's header writes it.
fn vint(n: u64) -> Vec<u8> {
    for len in 1..=8u32 {
        if n < (1u64 << (7 * len)) - 1 {
            let mut b = n.to_be_bytes()[8 - len as usize..].to_vec();
            b[0] |= 0x80 >> (len - 1);
            return b;
        }
    }
    let mut b = vec![0x01];
    b.extend(&n.to_be_bytes()[1..]);
    b
}

/// A WebM file of `entries` (whole `TrackEntry` elements) and `blocks`, in
/// the order they are stored, lasting `duration_ms`.
pub(crate) fn write(entries: &[&[u8]], blocks: &[Block<'_>], duration_ms: u64) -> Vec<u8> {
    let mut header = Vec::new();
    header.extend(uint(0x4286, 1)); // EBMLVersion
    header.extend(uint(0x42F7, 1)); // EBMLReadVersion
    header.extend(uint(0x42F2, 4)); // EBMLMaxIDLength
    header.extend(uint(0x42F3, 8)); // EBMLMaxSizeLength
    header.extend(element(0x4282, b"webm")); // DocType
    header.extend(uint(0x4287, 4)); // DocTypeVersion
    header.extend(uint(0x4285, 2)); // DocTypeReadVersion
    let mut info = uint(0x2A_D7B1, 1_000_000); // TimestampScale: 1 ms
    info.extend(element(0x4489, &(duration_ms as f64).to_be_bytes()));
    info.extend(element(0x4D80, b"fluree-doc-media"));
    info.extend(element(0x5741, b"fluree-doc-media"));
    let mut body = element(INFO, &info);
    body.extend(element(TRACKS, &entries.concat()));
    let mut cluster: Vec<u8> = Vec::new();
    let mut start: Option<i64> = None;
    let flush = |cluster: &mut Vec<u8>, start: Option<i64>, body: &mut Vec<u8>| {
        if let Some(s) = start {
            let mut c = uint(TIMESTAMP, s.max(0) as u64);
            c.append(cluster);
            body.extend(element(CLUSTER, &c));
        }
    };
    for b in blocks {
        let rel = start.map(|s| b.time_ms - s);
        let new = match rel {
            None => true,
            Some(r) => {
                (b.opens && r > 0) || r >= CLUSTER_MS || r < i64::from(i16::MIN) || r > 30_000
            }
        };
        if new {
            flush(&mut cluster, start, &mut body);
            start = Some(b.time_ms.max(0));
        }
        let rel = (b.time_ms - start.unwrap_or(0)).clamp(i64::from(i16::MIN), i64::from(i16::MAX));
        let mut sb = vint(b.track);
        sb.extend((rel as i16).to_be_bytes());
        sb.push(if b.key { 0x80 } else { 0 });
        sb.extend(b.bytes);
        cluster.extend(element(SIMPLE_BLOCK, &sb));
    }
    flush(&mut cluster, start, &mut body);
    let mut out = element(EBML, &header);
    out.extend(element(SEGMENT, &body));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_ebml_reads_them() {
        assert_eq!(vint(1), vec![0x81]);
        assert_eq!(vint(126), vec![0xFE]);
        assert_eq!(vint(127), vec![0x40, 0x7F]);
        assert_eq!(id_bytes(0xA3), vec![0xA3]);
        assert_eq!(id_bytes(SEGMENT), vec![0x18, 0x53, 0x80, 0x67]);
    }
}
