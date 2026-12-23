//! AIFF and AIFF-C: an IFF `FORM` whose `COMM` chunk counts the sample
//! frames and gives their rate.

use super::{Container, Probe, Track, TrackKind, Unreadable};
use crate::bytes::{fourcc_name, Cursor};

pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    (data.get(0..4)? == b"FORM" && matches!(data.get(8..12)?, b"AIFF" | b"AIFC"))
        .then_some(Container::Aiff)
}

pub(super) fn probe(data: &[u8]) -> Result<Probe, Unreadable> {
    let compressed = data.get(8..12) == Some(b"AIFC");
    let mut c = Cursor::at(data, 12);
    let mut steps = 0;
    while steps < 4096 {
        steps += 1;
        let (Some(id), Some(size)) = (c.fourcc(), c.u32_be()) else {
            break;
        };
        let start = c.pos();
        if &id == b"COMM" {
            let mut m = Cursor::at(data, start);
            let _channels = m.u16_be();
            let frames = m.u32_be();
            let _bits = m.u16_be();
            let rate = m.take(10).and_then(extended);
            let codec = if compressed {
                m.fourcc().map_or_else(|| "PCM".into(), |c| aifc_codec(&c))
            } else {
                "PCM".into()
            };
            let duration_ms = match (frames, rate) {
                (Some(f), Some(r)) => Some((f64::from(f) * 1000.0 / r) as u64),
                _ => None,
            };
            return Ok(Probe {
                container: Container::Aiff,
                tracks: vec![Track::new(TrackKind::Audio, codec)],
                duration_ms,
                bytes: data.len() as u64,
            });
        }
        let next = start
            .saturating_add(size as usize)
            .saturating_add(size as usize & 1);
        if next >= data.len() {
            break;
        }
        c = Cursor::at(data, next);
    }
    Err(Unreadable::new("its common chunk (COMM) is missing"))
}

pub(crate) fn aifc_codec(code: &[u8; 4]) -> String {
    match code {
        b"NONE" | b"twos" | b"sowt" | b"raw " | b"in24" | b"in32" => "PCM".into(),
        b"fl32" | b"fl64" | b"FL32" | b"FL64" => "PCM (float)".into(),
        b"alaw" | b"ALAW" => "A-law".into(),
        b"ulaw" | b"ULAW" => "µ-law".into(),
        b"ima4" => "IMA ADPCM".into(),
        _ => fourcc_name(code),
    }
}

/// An IEEE 754 80-bit extended float, as AIFF writes a sample rate: `None`
/// for a rate that is no positive, finite number a recording has (up to
/// ten million a second).
pub(crate) fn extended(b: &[u8]) -> Option<f64> {
    let exp = i32::from(u16::from_be_bytes([b[0], b[1]]) & 0x7FFF);
    let negative = b[0] & 0x80 != 0;
    let mantissa = u64::from_be_bytes(b[2..10].try_into().ok()?);
    if negative || mantissa == 0 || exp == 0x7FFF {
        return None;
    }
    let v = mantissa as f64 * 2f64.powi(exp - 16383 - 63);
    (v.is_finite() && (1.0..=10_000_000.0).contains(&v)).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_aiff_rate_is_read_from_its_extended_float() {
        // 44100 = 0x400E AC44 0000 0000 0000
        let rate = [0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0];
        assert_eq!(extended(&rate), Some(44_100.0));
        assert_eq!(extended(&[0x7F, 0xFF, 0x80, 0, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(extended(&[0; 10]), None);
    }

    #[test]
    fn an_aiff_file_is_timed_by_its_frames() {
        let mut comm = Vec::new();
        comm.extend(1u16.to_be_bytes());
        comm.extend(88_200u32.to_be_bytes());
        comm.extend(16u16.to_be_bytes());
        comm.extend([0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        let mut f = b"FORM\0\0\0\0AIFFCOMM".to_vec();
        f.extend((comm.len() as u32).to_be_bytes());
        f.extend(comm);
        assert_eq!(sniff(&f), Some(Container::Aiff));
        assert_eq!(probe(&f).unwrap().duration_ms, Some(2000));
        assert!(probe(b"FORM\0\0\0\0AIFFSSND\xff\xff\xff\xff").is_err());
    }
}
