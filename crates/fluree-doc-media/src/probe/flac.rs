//! FLAC: `fLaC`, then metadata blocks, the first of which, STREAMINFO,
//! gives the sample rate and the total of samples.

use super::{Container, Probe, Track, TrackKind, Unreadable};

pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    data.starts_with(b"fLaC").then_some(Container::Flac)
}

/// A STREAMINFO block's rate and total of samples, its 34 bytes from
/// `info`: `(rate, samples)`, `samples` zero where the encoder did not know.
pub(super) fn stream_info(info: &[u8]) -> Option<(u32, u64)> {
    let b = info.get(10..18)?;
    let rate = (u32::from(b[0]) << 12) | (u32::from(b[1]) << 4) | (u32::from(b[2]) >> 4);
    let samples =
        (u64::from(b[3] & 0x0F) << 32) | u64::from(u32::from_be_bytes(b[4..8].try_into().ok()?));
    Some((rate, samples))
}

/// `at` is where `fLaC` is (past an ID3 tag, for a tagged file).
pub(super) fn probe(data: &[u8], at: usize) -> Result<Probe, Unreadable> {
    let block = data.get(at + 4..).unwrap_or_default();
    // The first block is STREAMINFO (type 0), 34 bytes.
    let (kind, len) = match block.get(0..4) {
        Some(h) => (
            h[0] & 0x7F,
            (usize::from(h[1]) << 16) | (usize::from(h[2]) << 8) | usize::from(h[3]),
        ),
        None => return Err(Unreadable::new("it ends before its stream information")),
    };
    if kind != 0 || len < 34 {
        return Err(Unreadable::new(
            "its first block is not its stream information",
        ));
    }
    let (rate, samples) = stream_info(&block[4..])
        .ok_or_else(|| Unreadable::new("its stream information is cut short"))?;
    let duration_ms = (samples > 0)
        .then(|| crate::bytes::ms(samples, u64::from(rate)))
        .flatten();
    Ok(Probe {
        container: Container::Flac,
        tracks: vec![Track::new(TrackKind::Audio, "FLAC".into())],
        duration_ms,
        bytes: data.len() as u64,
    })
}
