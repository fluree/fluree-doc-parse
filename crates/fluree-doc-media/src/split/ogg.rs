//! Ogg, written and cut: pages of packets, each page checksummed and
//! stamped with the granule position (samples played) at the end of the
//! last packet it completes (RFC 3533); Opus' identification and comment
//! headers (RFC 7845); and the time an Opus packet lasts, read from its
//! table of contents byte (RFC 6716, section 3.1).

/// The most a page's body is filled to before a new page is opened: some
/// 4 KiB, as encoders write them.
const PAGE_BODY: usize = 4096;

/// Ogg's CRC-32: polynomial 0x04C11DB7, no reflection, no final xor.
fn crc(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut r = (i as u32) << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 {
                    (r << 1) ^ 0x04C1_1DB7
                } else {
                    r << 1
                };
            }
            *e = r;
        }
        t
    });
    data.iter()
        .fold(0u32, |c, &b| (c << 8) ^ t[((c >> 24) as u8 ^ b) as usize])
}

/// One page: `flags` (0x01 continued, 0x02 first, 0x04 last), its granule
/// position, its sequence number, the lacing values and the body.
pub(crate) fn page(
    out: &mut Vec<u8>,
    flags: u8,
    granule: u64,
    serial: u32,
    seq: u32,
    lacing: &[u8],
    body: &[u8],
) {
    let start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0);
    out.push(flags);
    out.extend(granule.to_le_bytes());
    out.extend(serial.to_le_bytes());
    out.extend(seq.to_le_bytes());
    out.extend([0u8; 4]);
    out.push(lacing.len() as u8);
    out.extend_from_slice(lacing);
    out.extend_from_slice(body);
    let c = crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&c.to_le_bytes());
}

/// Writes one logical stream's packets as pages.
pub(crate) struct Writer {
    pub(crate) out: Vec<u8>,
    serial: u32,
    seq: u32,
    lacing: Vec<u8>,
    body: Vec<u8>,
    /// The granule of the last packet completed on the page being filled.
    granule: Option<u64>,
    /// The page being filled continues a packet begun on the page before.
    continued: bool,
    first: bool,
}

impl Writer {
    pub(crate) fn new(serial: u32) -> Self {
        Writer {
            out: Vec::new(),
            serial,
            seq: 0,
            lacing: Vec::new(),
            body: Vec::new(),
            granule: None,
            continued: false,
            first: true,
        }
    }

    fn flush(&mut self, last: bool) {
        if self.lacing.is_empty() && !last {
            return;
        }
        let mut flags = 0;
        if self.continued {
            flags |= 0x01;
        }
        if self.first {
            flags |= 0x02;
        }
        if last {
            flags |= 0x04;
        }
        page(
            &mut self.out,
            flags,
            self.granule.unwrap_or(u64::MAX),
            self.serial,
            self.seq,
            &self.lacing,
            &self.body,
        );
        self.seq += 1;
        self.first = false;
        self.lacing.clear();
        self.body.clear();
        self.granule = None;
    }

    /// End the page being filled here, if it holds anything: a page is
    /// where a part may be cut, so pages are kept short in time.
    pub(crate) fn end_page(&mut self) {
        let mid = self.lacing.last() == Some(&255);
        self.flush(false);
        self.continued = mid;
    }

    /// Add a packet whose end is at `granule`; `alone` puts it on a page of
    /// its own (the headers, which must be).
    pub(crate) fn packet(&mut self, packet: &[u8], granule: u64, alone: bool) {
        if alone {
            self.flush(false);
            self.continued = false;
        }
        let mut rest = packet;
        loop {
            if self.lacing.len() == 255 || (self.body.len() >= PAGE_BODY && !self.lacing.is_empty())
            {
                // A full page: the packet goes on in the next, if it is not done.
                let mid = self.lacing.last() == Some(&255);
                self.flush(false);
                self.continued = mid;
            }
            let n = rest.len().min(255);
            self.lacing.push(n as u8);
            self.body.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
            if n < 255 {
                break;
            }
            if rest.is_empty() {
                // A packet of a multiple of 255 bytes ends with a zero.
                if self.lacing.len() == 255 {
                    self.flush(false);
                    self.continued = true;
                }
                self.lacing.push(0);
                break;
            }
        }
        self.granule = Some(granule);
        if alone {
            self.flush(false);
            self.continued = false;
        }
    }

    /// The pages written, the last one flagged the end of the stream.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        self.flush(true);
        self.out
    }
}

/// An Opus comment header naming the writer and no comment.
pub(crate) fn opus_tags() -> Vec<u8> {
    let vendor = b"fluree-doc-media";
    let mut t = b"OpusTags".to_vec();
    t.extend((vendor.len() as u32).to_le_bytes());
    t.extend_from_slice(vendor);
    t.extend(0u32.to_le_bytes());
    t
}

/// Samples at 48 kHz an Opus packet lasts, by its table of contents: its
/// frame size times its frame count; `None` for a packet too short or
/// lasting past the 120 ms a packet may.
pub(crate) fn opus_samples(packet: &[u8]) -> Option<u64> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    let frame: u64 = match config {
        0..=11 => [480, 960, 1920, 2880][usize::from(config % 4)],
        12..=15 => [480, 960][usize::from(config % 2)],
        _ => [120, 240, 480, 960][usize::from(config % 4)],
    };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u64::from(*packet.get(1)? & 0x3F),
    };
    let n = frame * frames;
    (n > 0 && n <= 5760).then_some(n)
}

/// A page read: where it starts and ends, its flags, its granule, its
/// serial, and the packets that end on it (their count).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Page {
    pub(crate) at: usize,
    pub(crate) end: usize,
    pub(crate) flags: u8,
    pub(crate) granule: u64,
    pub(crate) serial: u32,
    /// Packets completed on the page.
    pub(crate) completes: usize,
}

/// The page at `at`, if one is there whole.
pub(crate) fn read_page(data: &[u8], at: usize) -> Option<Page> {
    let h = data.get(at..at.checked_add(27)?)?;
    if &h[0..4] != b"OggS" || h[4] != 0 {
        return None;
    }
    let n = usize::from(h[26]);
    let lacing = data.get(at + 27..at + 27 + n)?;
    let body: usize = lacing.iter().map(|&l| usize::from(l)).sum();
    let end = at + 27 + n + body;
    if end > data.len() {
        return None;
    }
    Some(Page {
        at,
        end,
        flags: h[5],
        granule: u64::from_le_bytes(h[6..14].try_into().ok()?),
        serial: u32::from_le_bytes(h[14..18].try_into().ok()?),
        completes: lacing.iter().filter(|&&l| l < 255).count(),
    })
}

/// When the sound of `data`, a file of one Opus stream, starts: what the
/// first page that ends a packet of sound is timed at, less what it plays.
/// A Vorbis packet does not say how long it plays: none is told.
pub(crate) fn opus_starts_ms(data: &[u8]) -> Option<u64> {
    let first = read_page(data, 0)?;
    let body = |p: &Page| 27 + usize::from(data[p.at + 26]);
    let id = &data[first.at + body(&first)..first.end];
    let skip = u64::from(u16::from_le_bytes(
        id.strip_prefix(b"OpusHead")?.get(2..4)?.try_into().ok()?,
    ));
    let (mut at, mut headers, mut plays) = (first.end, first.completes, 0u64);
    // The comments may hold a picture, of many pages.
    for _ in 0..4_096 {
        let p = read_page(data, at).filter(|p| p.serial == first.serial)?;
        at = p.end;
        if headers < 2 {
            headers += p.completes;
            continue;
        }
        // Of each packet that starts on the page, how long it plays.
        let (mut from, mut starts) = (p.at + body(&p), p.flags & 1 == 0);
        for &l in &data[p.at + 27..p.at + body(&p)] {
            let to = from + usize::from(l);
            if starts {
                plays += opus_samples(&data[from..to])?;
            }
            (from, starts) = (to, l < 255);
        }
        if p.completes > 0 {
            return Some(p.granule.saturating_sub(plays + skip) / 48);
        }
    }
    None
}

/// Make a page's checksum again, after its bytes were changed.
pub(crate) fn rechecksum(page: &mut [u8]) {
    if page.len() < 27 {
        return;
    }
    page[22..26].copy_from_slice(&[0; 4]);
    let c = crc(page);
    page[22..26].copy_from_slice(&c.to_le_bytes());
}

/// The page at `at` copied into `out` with its granule and sequence
/// number changed, and its checksum made again.
pub(crate) fn copy_page(
    out: &mut Vec<u8>,
    data: &[u8],
    p: &Page,
    granule: u64,
    seq: u32,
    flags: u8,
) {
    let start = out.len();
    out.extend_from_slice(&data[p.at..p.end]);
    out[start + 5] = flags;
    out[start + 6..start + 14].copy_from_slice(&granule.to_le_bytes());
    out[start + 18..start + 22].copy_from_slice(&seq.to_le_bytes());
    out[start + 22..start + 26].copy_from_slice(&[0; 4]);
    let c = crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&c.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_ogg_s() {
        // A page of libogg's, its checksum zeroed, checks to what it held.
        let mut out = Vec::new();
        page(&mut out, 2, 0, 0x1234, 0, &[3], b"abc");
        let c = u32::from_le_bytes(out[22..26].try_into().unwrap());
        out[22..26].copy_from_slice(&[0; 4]);
        assert_eq!(crc(&out), c);
        assert_eq!(crc(b""), 0);
        // CRC-32/MPEG-2 without its initial value and final xor: "123456789".
        assert_eq!(crc(b"123456789"), 0x89A1_897F);
    }

    #[test]
    fn a_packet_larger_than_a_page_goes_on_in_the_next_and_ends_with_a_zero_when_it_must() {
        let mut w = Writer::new(1);
        w.packet(&[1; 10], 0, true);
        w.packet(&vec![2; 255 * 300], 960, false);
        w.packet(&[3; 255], 1920, false);
        let pages = w.finish();
        let mut at = 0;
        let mut seen = Vec::new();
        while let Some(p) = read_page(&pages, at) {
            seen.push(p);
            at = p.end;
        }
        assert_eq!(at, pages.len());
        assert_eq!(seen[0].flags & 2, 2);
        assert!(seen[1].completes == 0 && seen[1].granule == u64::MAX);
        assert_eq!(seen[2].flags & 1, 1);
        assert_eq!(seen.last().unwrap().flags & 4, 4);
        let completed: usize = seen.iter().map(|p| p.completes).sum();
        assert_eq!(completed, 3);
    }

    #[test]
    fn an_opus_packet_lasts_what_its_table_of_contents_says() {
        // CELT 20 ms, one frame.
        assert_eq!(opus_samples(&[31 << 3]), Some(960));
        // SILK 60 ms, two frames.
        assert_eq!(opus_samples(&[(3 << 3) | 1]), Some(5760));
        // Three frames of 60 ms: past what a packet may last.
        assert_eq!(opus_samples(&[(3 << 3) | 3, 3]), None);
        assert_eq!(opus_samples(&[]), None);
    }
}
