//! A file of sound alone cut into parts, each a file of the same format
//! that plays on its own, at the boundaries of its frames (or pages, or
//! blocks of samples): nothing is decoded or re-encoded, and no frame is
//! cut. Each part knows where it starts in the whole, so what a model
//! times in it is put back on the whole's timeline.

use super::ogg;
use crate::bytes::Cursor;
use crate::probe::mpeg_audio::{start, Adts, Mpeg};
use crate::probe::{Container, MAX_STEPS};

/// One part: its bytes, a file of its own, and where it sits in the whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Piece {
    pub(crate) bytes: Vec<u8>,
    pub(crate) offset_us: u64,
    pub(crate) duration_us: u64,
}

/// A run of bytes of the file that plays for `dur_us` from `start_us`:
/// a frame, a page, a block of samples.
#[derive(Debug, Clone, Copy)]
struct Unit {
    at: usize,
    len: usize,
    start_us: u64,
    dur_us: u64,
    /// A part may start here (an Ogg page that opens a packet).
    cut: bool,
    /// Samples it holds, where its head counts them (FLAC); else 0.
    samples: u64,
}

/// The bytes a part opens with, given the units it holds, its body's
/// length in bytes (a WAV header states the size of its data), and whether
/// it is the first part.
type Head = Box<dyn Fn(&[Unit], usize, bool) -> Vec<u8>>;

/// How a format's parts are made: what each opens with, and the units.
struct Layout {
    units: Vec<Unit>,
    head: Head,
    /// Ogg pages are rewritten, not copied.
    ogg: Option<OggLayout>,
}

struct OggLayout {
    /// The data pages, one a unit.
    pages: Vec<ogg::Page>,
    /// The granule before each data unit (page) starts.
    before: Vec<u64>,
}

/// `data`, a file of `container`, cut into parts of at most `max_bytes`
/// and `max_us`; or why it cannot be.
pub(crate) fn cut(
    data: &[u8],
    container: Container,
    max_bytes: usize,
    max_us: u64,
) -> Result<Vec<Piece>, String> {
    let layout = match container {
        Container::Adts => adts(data)?,
        Container::MpegAudio => mpeg(data)?,
        Container::Wav => wav(data)?,
        Container::Flac => flac(data)?,
        Container::Ogg => ogg_pages(data)?,
        other => return Err(format!("a {other} file is not cut into parts")),
    };
    if layout.units.is_empty() {
        return Err("it holds no frame that could be read".into());
    }
    let mut pieces = Vec::new();
    let mut i = 0usize;
    let mut first = true;
    while i < layout.units.len() {
        let u0 = layout.units[i];
        let head_len = (layout.head)(&layout.units[i..=i], 0, first).len();
        let mut bytes = head_len;
        let mut j = i;
        while j < layout.units.len() {
            let u = &layout.units[j];
            let dur = (u.start_us + u.dur_us).saturating_sub(u0.start_us);
            // A part ends before a unit past either bound, where a part
            // may start; it holds one unit at least.
            if j > i && u.cut && (bytes + u.len > max_bytes || dur > max_us) {
                break;
            }
            bytes += u.len;
            j += 1;
        }
        if bytes > max_bytes {
            return Err(format!(
                "a frame of it, with what a part opens with, is larger ({bytes} bytes) than a part may be"
            ));
        }
        if j == i + 1 && u0.dur_us > max_us {
            return Err(format!(
                "a frame or page of it lasts {} ms, longer than a part may",
                u0.dur_us / 1000
            ));
        }
        let last = layout.units[j - 1];
        let body_len: usize = (last.at + last.len).saturating_sub(u0.at);
        let mut out = (layout.head)(&layout.units[i..j], body_len, first);
        match &layout.ogg {
            Some(o) => {
                let base = o.before[i];
                for (seq, k) in (out_seq(&out)..).zip(i..j) {
                    let p = o.pages[k];
                    let g = if p.granule == u64::MAX {
                        u64::MAX
                    } else {
                        p.granule.saturating_sub(base)
                    };
                    let flags = (p.flags & 0x01) | if k + 1 == j { 0x04 } else { 0 };
                    ogg::copy_page(&mut out, data, &p, g, seq, flags);
                }
            }
            None => out.extend_from_slice(&data[u0.at..u0.at + body_len]),
        }
        // An Opus part after the first plays from its first sample (its
        // pre-skip set to none), so it starts where its first unit does.
        let offset_us = u0.start_us;
        let end_us = last.start_us + last.dur_us;
        pieces.push(Piece {
            bytes: out,
            offset_us,
            duration_us: end_us.saturating_sub(u0.start_us),
        });
        first = false;
        i = j;
    }
    Ok(pieces)
}

/// The sequence number the next page of a part takes: one past the header
/// pages it opens with.
fn out_seq(head: &[u8]) -> u32 {
    let mut at = 0;
    let mut n = 0;
    while let Some(p) = ogg::read_page(head, at) {
        n += 1;
        at = p.end;
    }
    n
}

/// Frames of a sync-word format, from `at`, `parse` giving each one's
/// length and samples; past a stretch that is no frame (a few bytes a
/// muxer left), the next frame two frames confirm. `rate` is the first
/// frame's.
fn frames(
    data: &[u8],
    mut at: usize,
    parse: impl Fn(&[u8]) -> Option<(usize, u64, u32)>,
) -> Vec<Unit> {
    let mut out = Vec::new();
    let Some((_, _, rate)) = data.get(at..).and_then(&parse) else {
        return out;
    };
    let mut samples = 0u64;
    let mut steps = 0usize;
    while at < data.len() && steps < MAX_STEPS {
        steps += 1;
        match data.get(at..).and_then(&parse) {
            Some((len, n, r)) if r == rate && len > 0 && at + len <= data.len() => {
                let start_us = super::demux::us(samples, u64::from(rate));
                samples += n;
                out.push(Unit {
                    at,
                    len,
                    start_us,
                    dur_us: super::demux::us(samples, u64::from(rate)) - start_us,
                    cut: true,
                    samples: 0,
                });
                at += len;
            }
            _ => {
                // Resynchronise within 64 KiB: a frame followed by another.
                let window = data.len().min(at + (64 << 10));
                let next = (at + 1..window).find(|&k| {
                    data.get(k..).and_then(&parse).is_some_and(|(len, _, r)| {
                        r == rate
                            && data
                                .get(k + len..)
                                .and_then(&parse)
                                .is_some_and(|(_, _, r2)| r2 == rate)
                    })
                });
                match next {
                    Some(k) => at = k,
                    None => break,
                }
            }
        }
    }
    out
}

fn adts(data: &[u8]) -> Result<Layout, String> {
    let units = frames(data, start(data), |b| {
        Adts::parse(b).map(|f| (f.len, f.blocks * 1024, f.rate))
    });
    Ok(Layout {
        units,
        head: Box::new(|_: &[Unit], _, _| Vec::new()),
        ogg: None,
    })
}

fn mpeg(data: &[u8]) -> Result<Layout, String> {
    let at = start(data);
    let first = data
        .get(at..)
        .and_then(Mpeg::parse)
        .ok_or("no MPEG audio frame where its frames should start")?;
    // A trailing ID3v1 tag is no frame.
    let end = if data.len() >= 128 && &data[data.len() - 128..data.len() - 125] == b"TAG" {
        data.len() - 128
    } else {
        data.len()
    };
    let mut units = frames(&data[..end], at, |b| {
        Mpeg::parse(b).map(|f| (f.len(), f.samples(), f.rate))
    });
    // A Xing, Info or VBRI frame counts the whole file's frames: it is no
    // sound, and in a part it would state the whole's length.
    let side = match (first.version == 1, first.mono) {
        (true, true) => 17,
        (true, false) => 32,
        (false, true) => 9,
        (false, false) => 17,
    };
    let tagged = data
        .get(at + 4 + side..at + 8 + side)
        .is_some_and(|x| x == b"Xing" || x == b"Info")
        || data.get(at + 36..at + 40) == Some(b"VBRI");
    if tagged && !units.is_empty() {
        let skipped = units.remove(0);
        for u in &mut units {
            u.start_us -= skipped.dur_us.min(u.start_us);
        }
    }
    Ok(Layout {
        units,
        head: Box::new(|_: &[Unit], _, _| Vec::new()),
        ogg: None,
    })
}

fn wav(data: &[u8]) -> Result<Layout, String> {
    use crate::probe::riff::chunks;
    let list = chunks(data.get(12..).ok_or("it is cut short")?, 4096);
    let fmt = list
        .iter()
        .find(|c| &c.id == b"fmt ")
        .ok_or("its format chunk (fmt) is missing")?;
    let d = list
        .iter()
        .find(|c| &c.id == b"data")
        .ok_or("its data chunk is missing")?;
    let byte_rate = u64::from(Cursor::at(fmt.data, 8).u32_le().unwrap_or(0));
    let align = usize::from(Cursor::at(fmt.data, 12).u16_le().unwrap_or(0)).max(1);
    if byte_rate == 0 {
        return Err("its format states no byte rate".into());
    }
    // PCM and its kin are cut anywhere a block ends; a codec whose frames
    // are not blocks of the format's alignment (MP3 in WAV, align 1) is not
    // cut, rather than cut through a frame.
    let tag = Cursor::at(fmt.data, 0).u16_le().unwrap_or(0);
    if !matches!(tag, 1 | 3 | 6 | 7 | 0xFFFE) && align <= 1 {
        return Err(format!(
            "its {} sound is not cut: its frames are not blocks the file states",
            crate::probe::riff::wave_codec(tag)
        ));
    }
    let fmt_chunk: Vec<u8> = fmt.data.to_vec();
    let start = super::demux::offset_in(data, d.data);
    let len = d.data.len() / align * align;
    // Units of about a tenth of a second, whole blocks each.
    let unit = ((byte_rate as usize) / 10 / align).max(1) * align;
    let mut units = Vec::new();
    let mut at = 0usize;
    while at < len && units.len() < MAX_STEPS {
        let n = unit.min(len - at);
        units.push(Unit {
            at: start + at,
            len: n,
            start_us: super::demux::us(at as u64, byte_rate),
            dur_us: super::demux::us((at + n) as u64, byte_rate)
                - super::demux::us(at as u64, byte_rate),
            cut: true,
            samples: 0,
        });
        at += n;
    }
    let head = move |_: &[Unit], body: usize, _: bool| -> Vec<u8> {
        let mut h = b"RIFF".to_vec();
        let fmt_len = fmt_chunk.len() + (fmt_chunk.len() & 1);
        h.extend(((4 + 8 + fmt_len + 8 + body) as u32).to_le_bytes());
        h.extend_from_slice(b"WAVEfmt ");
        h.extend((fmt_chunk.len() as u32).to_le_bytes());
        h.extend_from_slice(&fmt_chunk);
        if fmt_chunk.len() & 1 == 1 {
            h.push(0);
        }
        h.extend_from_slice(b"data");
        h.extend((body as u32).to_le_bytes());
        h
    };
    Ok(Layout {
        units,
        head: Box::new(head),
        ogg: None,
    })
}

/// FLAC's CRC-8 (polynomial 0x07), over a frame header.
fn crc8(b: &[u8]) -> u8 {
    b.iter().fold(0u8, |mut c, &x| {
        c ^= x;
        for _ in 0..8 {
            c = if c & 0x80 != 0 {
                (c << 1) ^ 0x07
            } else {
                c << 1
            };
        }
        c
    })
}

/// A FLAC frame header at the start of `b`: (its block size, the number
/// it is coded with: a frame number for a fixed block size, a sample
/// number for a variable one), if it is one whose checksum holds.
fn flac_frame(b: &[u8]) -> Option<(u64, u64, bool)> {
    if b.len() < 6 || b[0] != 0xFF || b[1] & 0xFE != 0xF8 {
        return None;
    }
    let variable = b[1] & 1 == 1;
    let bs_code = b[2] >> 4;
    let sr_code = b[2] & 0x0F;
    if bs_code == 0 || sr_code == 15 || b[3] >> 4 >= 11 || b[3] & 1 != 0 {
        return None;
    }
    // The UTF-8-like coded number.
    let lead = b[4];
    let extra = match lead.leading_ones() {
        0 => 0,
        n @ 2..=7 => n as usize - 1,
        _ => return None,
    };
    let mut num = u64::from(lead & (0x7F >> extra.min(6)));
    if extra == 6 {
        num = 0;
    }
    let mut at = 5;
    for _ in 0..extra {
        let c = *b.get(at)?;
        if c & 0xC0 != 0x80 {
            return None;
        }
        num = (num << 6) | u64::from(c & 0x3F);
        at += 1;
    }
    let block = match bs_code {
        1 => 192,
        2..=5 => 576 << (bs_code - 2),
        6 => {
            at += 1;
            u64::from(*b.get(at - 1)?) + 1
        }
        7 => {
            at += 2;
            u64::from(u16::from_be_bytes([*b.get(at - 2)?, *b.get(at - 1)?])) + 1
        }
        _ => 256 << (bs_code - 8),
    };
    at += match sr_code {
        12 => 1,
        13 | 14 => 2,
        _ => 0,
    };
    let crc = *b.get(at)?;
    (crc8(&b[..at]) == crc).then_some((block, num, variable))
}

fn flac(data: &[u8]) -> Result<Layout, String> {
    let at = start(data);
    if data.get(at..at + 4) != Some(b"fLaC") {
        return Err("it does not open with fLaC".into());
    }
    let mut p = at + 4;
    let mut blocks = Vec::new();
    let mut steps = 0;
    loop {
        steps += 1;
        let h = data
            .get(p..p + 4)
            .ok_or("its metadata blocks are cut short")?;
        let len = (usize::from(h[1]) << 16) | (usize::from(h[2]) << 8) | usize::from(h[3]);
        let end = p + 4 + len;
        let block = data
            .get(p..end)
            .ok_or("its metadata blocks are cut short")?;
        // Pictures and padding are left out of the parts.
        if !matches!(h[0] & 0x7F, 1 | 6) {
            blocks.push(block.to_vec());
        }
        p = end;
        if h[0] & 0x80 != 0 || steps > 1024 {
            break;
        }
    }
    let info = blocks
        .first()
        .filter(|b| b[0] & 0x7F == 0 && b.len() >= 38)
        .ok_or("its first block is not its stream information")?;
    let rate = u64::from(
        (u32::from(info[14]) << 12) | (u32::from(info[15]) << 4) | (u32::from(info[16]) >> 4),
    );
    let fixed_block = u64::from(u16::from_be_bytes([info[4], info[5]]));
    if rate == 0 {
        return Err("its stream information states no sample rate".into());
    }
    // The frames: each header found by its sync code and checksum.
    let mut starts: Vec<(usize, u64, u64)> = Vec::new();
    let mut k = p;
    let mut steps = 0usize;
    while k + 6 <= data.len() && steps < MAX_STEPS * 4 {
        steps += 1;
        if data[k] == 0xFF && data[k + 1] & 0xFE == 0xF8 {
            if let Some((block, num, variable)) = flac_frame(&data[k..]) {
                let sample = if variable {
                    num
                } else {
                    num * fixed_block.max(block)
                };
                if starts.last().is_none_or(|&(_, s, _)| sample > s) {
                    starts.push((k, sample, block));
                    k += 6;
                    continue;
                }
            }
        }
        k += 1;
    }
    let mut units = Vec::with_capacity(starts.len());
    for (i, &(a, s, block)) in starts.iter().enumerate() {
        let b = starts.get(i + 1).map_or(data.len(), |&(b, ..)| b);
        // A frame holds the samples its header says.
        let end_sample = s + block;
        let start_us = super::demux::us(s, rate);
        units.push(Unit {
            at: a,
            len: b - a,
            start_us,
            dur_us: super::demux::us(end_sample, rate).saturating_sub(start_us),
            cut: true,
            samples: block,
        });
    }
    let head = move |part: &[Unit], _: usize, _: bool| -> Vec<u8> {
        let samples: u64 = part
            .iter()
            .map(|u| u.samples)
            .sum::<u64>()
            .min((1 << 36) - 1);
        let mut h = b"fLaC".to_vec();
        for (i, b) in blocks.iter().enumerate() {
            let mut b = b.clone();
            b[0] = (b[0] & 0x7F) | if i + 1 == blocks.len() { 0x80 } else { 0 };
            if i == 0 {
                // A part's total of samples is its frames'; its checksum
                // of the decoded samples is not the whole's: stated as
                // unknown.
                b[4 + 13] = (b[4 + 13] & 0xF0) | (samples >> 32) as u8;
                b[4 + 14..4 + 18].copy_from_slice(&(samples as u32).to_be_bytes());
                b[4 + 18..4 + 34].fill(0);
            }
            h.extend(b);
        }
        h
    };
    Ok(Layout {
        units,
        head: Box::new(head),
        ogg: None,
    })
}

fn ogg_pages(data: &[u8]) -> Result<Layout, String> {
    let mut pages = Vec::new();
    let mut at = 0usize;
    while let Some(p) = ogg::read_page(data, at) {
        if pages.len() >= MAX_STEPS {
            break;
        }
        pages.push(p);
        at = p.end;
    }
    let first = pages.first().ok_or("it holds no page")?;
    if pages.iter().any(|p| p.serial != first.serial) {
        return Err("it holds more than one stream, and only a single stream is cut".into());
    }
    // The first packet names the codec, and how many headers it has.
    let body = 27 + usize::from(data[first.at + 26]);
    let id = &data[first.at + body..first.end];
    let (headers, rate, pre_skip) = if id.starts_with(b"OpusHead") {
        (
            2,
            48_000u64,
            u64::from(Cursor::at(id, 10).u16_le().unwrap_or(0)),
        )
    } else if id.starts_with(b"\x01vorbis") {
        (3, u64::from(Cursor::at(id, 12).u32_le().unwrap_or(0)), 0)
    } else {
        return Err("only Opus and Vorbis in Ogg are cut into parts".into());
    };
    if rate == 0 {
        return Err("its header states no sample rate".into());
    }
    // The header pages: up to the one completing the last header packet.
    let mut done = 0usize;
    let mut h = 0usize;
    while h < pages.len() && done < headers {
        done += pages[h].completes;
        h += 1;
    }
    if done < headers || h >= pages.len() {
        return Err("it holds its headers and no sound".into());
    }
    let header_pages: Vec<ogg::Page> = pages[..h].to_vec();
    let data_pages: Vec<ogg::Page> = pages[h..].to_vec();
    let mut units = Vec::new();
    let mut before = Vec::new();
    let mut last = 0u64;
    for p in &pages[h..] {
        let g = if p.granule == u64::MAX {
            last
        } else {
            p.granule.max(last)
        };
        let start_us = super::demux::us(last.saturating_sub(pre_skip), rate);
        units.push(Unit {
            at: p.at,
            len: p.end - p.at,
            start_us,
            dur_us: super::demux::us(g.saturating_sub(pre_skip), rate).saturating_sub(start_us),
            cut: p.flags & 0x01 == 0,
            samples: 0,
        });
        before.push(last);
        last = g;
    }
    let source: Vec<u8> = data[..header_pages.last().map_or(0, |p| p.end)].to_vec();
    let head = move |_: &[Unit], _: usize, first: bool| -> Vec<u8> {
        let mut out = Vec::new();
        for (seq, p) in header_pages.iter().enumerate() {
            let start = out.len();
            ogg::copy_page(&mut out, &source, p, p.granule, seq as u32, p.flags & 0x03);
            if !first && seq == 0 && pre_skip > 0 {
                // An Opus part after the first plays from its first sample.
                let at = start + 27 + usize::from(out[start + 26]) + 10;
                if let Some(b) = out.get_mut(at..at + 2) {
                    b.copy_from_slice(&[0, 0]);
                }
                ogg::rechecksum(&mut out[start..]);
            }
        }
        out
    };
    Ok(Layout {
        units,
        head: Box::new(head),
        ogg: Some(OggLayout {
            pages: data_pages,
            before,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flac_s_header_checksum_tells_a_frame_from_a_sync_code_by_chance() {
        // A frame header: fixed blocks of 4096 (code 12), 44.1 kHz (9),
        // stereo, 16 bits, frame 0.
        let mut h = vec![0xFF, 0xF8, 0xC9, 0x18, 0x00];
        h.push(crc8(&h));
        assert_eq!(flac_frame(&h), Some((4096, 0, false)));
        h[5] ^= 1;
        assert_eq!(flac_frame(&h), None);
    }
}
