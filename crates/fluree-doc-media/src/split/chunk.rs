//! A file of sound alone cut into parts, each a file of the same format
//! that plays on its own, at the boundaries of its frames (or pages, or
//! blocks of samples): nothing is decoded or re-encoded, and no frame is
//! cut. Each part knows where it starts in the whole, so what a model
//! times in it is put back on the whole's timeline.

use super::audio::Heard;
use super::ogg;
use crate::bytes::Cursor;
use crate::probe::mpeg_audio::{start, Adts, Mpeg};
use crate::probe::{Container, MAX_STEPS};

/// One part: its bytes, a file of its own, and where it sits in the whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Piece {
    pub(crate) bytes: Vec<u8>,
    /// Where it starts in the recording.
    pub(crate) offset_us: u64,
    /// How long it plays.
    pub(crate) duration_us: u64,
    pub(crate) holes: Holes,
}

/// Where a part's sound was joined over a hole in the recording's: from a
/// time in the part on, how much later than its offset says it is heard, in
/// milliseconds, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Holes(pub(crate) Vec<(u64, u64)>);

impl Holes {
    /// When something from `start` to `end` in the part is, from the part's
    /// offset. What ends as a hole opens ends before it.
    pub(crate) fn span(&self, start: u64, end: u64) -> (u64, u64) {
        let late = |k: usize| k.checked_sub(1).map_or(0, |k| self.0[k].1);
        let from = start.saturating_add(late(self.0.partition_point(|h| h.0 <= start)));
        let to = end.saturating_add(late(self.0.partition_point(|h| h.0 < end)));
        (from, to.max(from))
    }
}

/// How far the times a container gives its sound may be from where its
/// frames add up to before the frames are taken to have stopped for a
/// while: a tenth of a second, past what clocks round and packets jitter.
const HOLE_US: i64 = 100_000;

/// Where the file's clock, its frames' lengths added up, meets the
/// recording's: `(file, recording)` times, the first unit's and each after
/// a hole. Empty for a file that is the recording.
fn anchors(units: &[Unit], heard: &Heard) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    let mut k = 0;
    for (i, &(at, time)) in heard.0.iter().enumerate() {
        // The packet's time is that of the first frame that opens in it; one
        // that opens none times nothing.
        while units.get(k).is_some_and(|u| u.at < at) {
            k += 1;
        }
        let Some(u) = units.get(k) else { break };
        if heard.0.get(i + 1).is_some_and(|next| u.at >= next.0) {
            continue;
        }
        let time = time.max(0) as u64;
        match out.last() {
            None => out.push((u.start_us, time)),
            Some(&(file, rec)) => {
                let due = rec.saturating_add(u.start_us.saturating_sub(file));
                if time as i64 - due as i64 > HOLE_US {
                    out.push((u.start_us, time));
                }
            }
        }
    }
    out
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

/// Why a file was not cut into parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotCut {
    /// It would be cut into this many at least, past the most taken.
    TooMany(usize),
    /// Its format, or what it holds, is not cut here.
    Why(String),
}

impl From<String> for NotCut {
    fn from(why: String) -> Self {
        NotCut::Why(why)
    }
}

/// `data`, a file of `container`, cut into at most `max_parts` parts of at
/// most `max_bytes` and `max_us`; or why it cannot be.
pub(crate) fn cut(
    data: &[u8],
    container: Container,
    max_bytes: usize,
    max_us: u64,
    max_parts: usize,
    heard: &Heard,
) -> Result<Vec<Piece>, NotCut> {
    let layout = match container {
        Container::Adts => adts(data)?,
        Container::MpegAudio => mpeg(data)?,
        Container::Wav => wav(data)?,
        Container::Flac => flac(data)?,
        Container::Ogg => ogg_pages(data)?,
        other => return Err(format!("a {other} file is not cut into parts").into()),
    };
    if layout.units.is_empty() {
        return Err("it holds no frame that could be read".to_string().into());
    }
    // Planned whole before a byte is copied: a file that would make too
    // many parts costs none.
    let mut plan: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    // What a part opens with: the same length whichever units it holds.
    let first_head = (layout.head)(&layout.units[..1], 0, true).len();
    let head = (layout.head)(&layout.units[..1], 0, false).len();
    while i < layout.units.len() {
        let u0 = layout.units[i];
        let head_len = if i == 0 { first_head } else { head };
        // A part is the file from its first unit to its last, with what
        // lies between two of them.
        let bytes_to = |u: &Unit| head_len + (u.at + u.len).saturating_sub(u0.at);
        let mut j = i;
        while j < layout.units.len() {
            let u = &layout.units[j];
            let dur = (u.start_us + u.dur_us).saturating_sub(u0.start_us);
            // A part ends before a unit past either bound, where a part
            // may start; it holds one unit at least.
            if j > i && u.cut && (bytes_to(u) > max_bytes || dur > max_us) {
                break;
            }
            j += 1;
        }
        let bytes = bytes_to(&layout.units[j - 1]);
        if bytes > max_bytes {
            return Err(format!(
                "a frame of it, with what a part opens with, is larger ({bytes} bytes) than a part may be"
            )
            .into());
        }
        if j == i + 1 && u0.dur_us > max_us {
            return Err(format!(
                "a frame or page of it lasts {} ms, longer than a part may",
                u0.dur_us / 1000
            )
            .into());
        }
        plan.push((i, j));
        i = j;
    }
    if plan.len() > max_parts {
        return Err(NotCut::TooMany(plan.len()));
    }
    let anchors = anchors(&layout.units, heard);
    let mut pieces = Vec::with_capacity(plan.len());
    for (i, j) in plan {
        let first = i == 0;
        let u0 = layout.units[i];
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
        let end_us = last.start_us + last.dur_us;
        let from = anchors.partition_point(|a| a.0 <= u0.start_us);
        let offset_us = match from.checked_sub(1).map(|k| anchors[k]) {
            Some((file, rec)) => rec.saturating_add(u0.start_us - file),
            None => u0.start_us,
        };
        let holes = anchors[from..]
            .iter()
            .take_while(|a| a.0 < end_us)
            .map(|&(file, rec)| {
                let into = file - u0.start_us;
                let late = rec.saturating_sub(offset_us).saturating_sub(into);
                (into / 1000, late / 1000)
            })
            .collect();
        pieces.push(Piece {
            bytes: out,
            offset_us,
            duration_us: end_us.saturating_sub(u0.start_us),
            holes: Holes(holes),
        });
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
/// length, samples and rate. A stretch that is no frame (a tag with its
/// cover art, where files were joined end to end; bytes a damaged file
/// holds) is passed however long it is, up to the next frame that another
/// of its rate confirms; so is a change of rate.
fn frames(
    data: &[u8],
    mut at: usize,
    parse: impl Fn(&[u8]) -> Option<(usize, u64, u32)>,
) -> Vec<Unit> {
    let mut out = Vec::new();
    let frame = |at: usize| data.get(at..).and_then(&parse).filter(|f| f.0 > 0);
    let Some((_, _, mut rate)) = frame(at) else {
        return out;
    };
    // The samples at this rate, and when the first of them plays.
    let (mut from_us, mut samples) = (0u64, 0u64);
    while at < data.len() && out.len() < MAX_STEPS {
        match frame(at) {
            Some((len, n, r)) if r == rate && at + len <= data.len() => {
                let start_us = from_us + super::demux::us(samples, u64::from(rate));
                samples += n;
                out.push(Unit {
                    at,
                    len,
                    start_us,
                    dur_us: from_us + super::demux::us(samples, u64::from(rate)) - start_us,
                    cut: true,
                    samples: 0,
                });
                at += len;
            }
            _ => {
                let next = (at..data.len()).find_map(|k| {
                    let (len, _, r) = frame(k)?;
                    let (_, _, then) = frame(k + len)?;
                    (then == r).then_some((k, r))
                });
                let Some((k, r)) = next else { break };
                if r != rate {
                    from_us += super::demux::us(samples, u64::from(rate));
                    (rate, samples) = (r, 0);
                }
                at = k;
            }
        }
    }
    out
}

/// Where the first frame of `data` is, `parse` giving a frame's length: what
/// stands there, or, in a sound cut from a longer one in the middle of a
/// frame, as a broadcast's recording is, the first that another follows.
fn first_frame(data: &[u8], parse: impl Fn(&[u8]) -> Option<usize>) -> Option<usize> {
    let at = start(data);
    let frame = |at: usize| data.get(at..).and_then(&parse).filter(|&len| len > 0);
    let within = at..data.len().min(at.saturating_add(LONGEST_FRAME));
    frame(at).map(|_| at).or_else(|| {
        within
            .into_iter()
            .find(|&k| frame(k).is_some_and(|len| frame(k + len).is_some()))
    })
}

/// The longest frame of MPEG audio or ADTS: the 13 bits ADTS states one in.
const LONGEST_FRAME: usize = 1 << 13;

fn adts(data: &[u8]) -> Result<Layout, String> {
    let at = first_frame(data, |b| Adts::parse(b).map(|f| f.len))
        .ok_or("no ADTS frame where its frames should start")?;
    let units = frames(data, at, |b| {
        Adts::parse(b).map(|f| (f.len, f.blocks * 1024, f.rate))
    });
    Ok(Layout {
        units,
        head: Box::new(|_: &[Unit], _, _| Vec::new()),
        ogg: None,
    })
}

fn mpeg(data: &[u8]) -> Result<Layout, String> {
    let at = first_frame(data, |b| Mpeg::parse(b).map(|f| f.len()));
    let (at, first) = at
        .and_then(|at| Some((at, Mpeg::parse(data.get(at..)?)?)))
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
    // It is no sound, and in a part it would state the whole's length.
    if counts_frames(data, at, &first) && !units.is_empty() {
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

/// Whether the MPEG audio frame `first`, at `at`, is a Xing, Info or VBRI
/// one, which counts the whole file's frames.
fn counts_frames(data: &[u8], at: usize, first: &Mpeg) -> bool {
    let side = match (first.version == 1, first.mono) {
        (true, true) => 17,
        (true, false) => 32,
        (false, true) => 9,
        (false, false) => 17,
    };
    data.get(at + 4 + side..at + 8 + side)
        .is_some_and(|x| x == b"Xing" || x == b"Info")
        || data.get(at + 36..at + 40) == Some(b"VBRI")
}

/// How long the frames `data` holds play, for a FLAC or MPEG audio file that
/// counts them in its head too; `None` for one timed by what it holds.
pub(super) fn held_us(data: &[u8], container: Container) -> Option<u64> {
    let layout = match container {
        Container::Flac => flac(data),
        Container::MpegAudio => {
            let at = start(data);
            let first = data.get(at..).and_then(Mpeg::parse)?;
            if !counts_frames(data, at, &first) {
                return None;
            }
            mpeg(data)
        }
        _ => return None,
    };
    let last = layout.ok()?.units.last().copied()?;
    Some(last.start_us.saturating_add(last.dur_us))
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
    // The longest frame, where the file states it; else as long as one can
    // be taken to be.
    let longest = match u32::from_be_bytes([0, info[11], info[12], info[13]]) {
        0 => 1 << 20,
        n => n as usize,
    };
    // The frames: each header found by its sync code and checksum, and
    // numbered where the one before ends. Eight bits of checksum let
    // through, once in some megabytes, bytes inside a frame that look like
    // a header: their number is any, and taken, it would hide every true
    // frame numbered below it. A number past the next is taken only once no
    // frame can still be going on: frames of the file are missing there.
    let mut starts: Vec<(usize, u64, u64)> = Vec::new();
    let mut k = p;
    while k + 6 <= data.len() && starts.len() < MAX_STEPS {
        if data[k] == 0xFF && data[k + 1] & 0xFE == 0xF8 {
            if let Some((block, num, variable)) = flac_frame(&data[k..]) {
                let sample = if variable {
                    num
                } else {
                    num * fixed_block.max(block)
                };
                let next = starts.last().is_none_or(|&(at, s, n)| {
                    sample == s + n || (sample > s + n && k - at > longest)
                });
                if next {
                    starts.push((k, sample, block));
                    k += 6;
                    continue;
                }
            }
        }
        k += 1;
    }
    // A file cut out of a longer one numbers its first frame as it was.
    let first = starts.first().map_or(0, |f| f.1);
    let mut units = Vec::with_capacity(starts.len());
    for (i, &(a, s, block)) in starts.iter().enumerate() {
        let b = starts.get(i + 1).map_or(data.len(), |&(b, ..)| b);
        // A frame holds the samples its header says.
        let s = s - first;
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

    /// A FLAC file of frames of 4096 samples at 44.1 kHz, each `frame`
    /// bytes long and numbered as `numbers` says; its body holds no sync
    /// code but what `body` puts in it.
    fn flac_of(numbers: impl Iterator<Item = u64>, frame: usize, body: &[u8]) -> Vec<u8> {
        let mut f = b"fLaC".to_vec();
        f.extend([0x80, 0, 0, 34, 0x10, 0, 0x10, 0]);
        f.extend([0, 0, 0]);
        f.extend(&(frame as u32).to_be_bytes()[1..]);
        f.extend([0x0A, 0xC4, 0x42, 0xF0, 0, 0, 0, 0]);
        f.extend([0; 16]);
        for n in numbers {
            let at = f.len();
            f.extend([0xFF, 0xF8, 0xC9, 0x18]);
            match n {
                0..0x80 => f.push(n as u8),
                _ => f.extend([0xC0 | (n >> 6) as u8, 0x80 | (n & 0x3F) as u8]),
            }
            let c = crc8(&f[at..]);
            f.push(c);
            f.extend(body);
            f.resize(at + frame, 0);
        }
        f
    }

    #[test]
    fn a_hole_in_the_sound_or_a_late_start_puts_what_follows_later() {
        let f = mp3(300, false);
        let frame = 1152 * 1_000_000 / 44_100;
        // Starts 5 s late, jitters, and stops for 20 s after 200 frames.
        let heard = |n: i64| {
            let jitter = if n % 2 == 0 { 0 } else { 40_000 };
            5_000_000 + n * frame + jitter + if n >= 200 { 20_000_000 } else { 0 }
        };
        let heard = Heard((0..300).map(|n| (n as usize * 417, heard(n))).collect());
        let p = cut(&f, Container::MpegAudio, 1 << 20, 4_000_000, 64, &heard).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].offset_us, p[0].holes.0.len()), (5_000_000, 0));
        let second = p[1].offset_us;
        assert!(
            second.abs_diff(5_000_000 + 153 * frame as u64) < 200,
            "{second}"
        );
        // What is said before the hole, up to it, and after it.
        let hole = (200 * frame as u64 - (second - 5_000_000)) / 1000;
        let holes = &p[1].holes;
        assert_eq!(holes.span(0, hole), (0, hole));
        let (from, to) = holes.span(hole + 1, hole + 5);
        assert_eq!(to - from, 4);
        assert!(from.abs_diff(hole + 20_001) <= 2, "{from}");
    }

    /// A sound cut in the middle of a frame opens with what is left of it.
    #[test]
    fn a_sound_that_opens_in_the_middle_of_a_frame_is_cut_from_the_next() {
        let whole = mp3(100, true);
        let len = Mpeg::parse(&whole).unwrap().len();
        let f = &whole[len / 2..];
        // Its one packet is timed by the first frame that opens in it.
        let heard = Heard(vec![(0, 2_000_000)]);
        let p = cut(f, Container::MpegAudio, 1 << 20, 60_000_000, 64, &heard).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(
            (p[0].offset_us, &p[0].bytes[..]),
            (2_000_000, &whole[len..])
        );
        // Nothing follows what looks like a frame: it holds none.
        let one = [&[0u8; 10][..], &whole[..len]].concat();
        assert!(cut(
            &one,
            Container::MpegAudio,
            1 << 20,
            60_000_000,
            64,
            &Heard(vec![])
        )
        .is_err());
    }

    #[test]
    fn a_flac_file_cut_short_holds_the_frames_that_are_there() {
        let whole = flac_of(0..100, 1_000, &[]);
        let held = |data: &[u8]| held_us(data, Container::Flac).unwrap();
        let half = held(&whole[..whole.len() / 2]);
        assert!(half < held(&whole) * 6 / 10 && half > 0, "{half}");
        // A file of MPEG audio that counts no frames states no length.
        assert_eq!(held_us(&mp3(100, true), Container::MpegAudio), None);
    }

    fn total_us(p: &[Piece]) -> u64 {
        p.iter().map(|p| p.duration_us).sum()
    }

    #[test]
    fn a_flac_file_past_sixteen_megabytes_is_cut_to_its_end() {
        // 600 frames of 40 kB: 24 MB.
        let f = flac_of(0..600, 40_000, &[]);
        let p = cut(
            &f,
            Container::Flac,
            5_000_000,
            u64::MAX,
            64,
            &Heard::default(),
        )
        .unwrap();
        assert_eq!(p.len(), 5);
        assert!(p.iter().all(|p| p.bytes.len() <= 5_000_000));
        assert_eq!(total_us(&p), crate::split::demux::us(600 * 4096, 44_100));
    }

    #[test]
    fn bytes_that_pass_for_a_flac_header_inside_a_frame_hide_no_frame() {
        // A header numbered 1500, its checksum right, in every frame.
        let mut chance = vec![0xFF, 0xF8, 0xC9, 0x18, 0xC0 | (1500 >> 6) as u8, 0x80 | 28];
        chance.push(crc8(&chance));
        let f = flac_of(0..20, 1000, &chance);
        let p = cut(&f, Container::Flac, 1 << 20, 200_000, 64, &Heard::default()).unwrap();
        // Two frames of 93 ms a part.
        assert_eq!(p.len(), 10);
        // Frames lost: the ones after them are still read.
        let f = flac_of((0..10).chain(500..510), 1000, &[]);
        let p = cut(
            &f,
            Container::Flac,
            1 << 20,
            u64::MAX,
            64,
            &Heard::default(),
        )
        .unwrap();
        assert!(p[0].duration_us > 46_000_000, "{}", p[0].duration_us);
        // A file cut out of a longer one starts at its own start.
        let f = flac_of(700..710, 1000, &[]);
        let p = cut(
            &f,
            Container::Flac,
            1 << 20,
            u64::MAX,
            64,
            &Heard::default(),
        )
        .unwrap();
        assert_eq!(p[0].offset_us, 0);
    }

    /// `n` MP3 frames of silence: 128 kbit/s, mono, at 44.1 kHz (417 bytes)
    /// or 48 kHz (384 bytes).
    fn mp3(n: usize, khz48: bool) -> Vec<u8> {
        let (b2, len) = if khz48 { (0x94, 384) } else { (0x90, 417) };
        let mut f = vec![0xFF, 0xFB, b2, 0xC0];
        f.resize(len, 0);
        f.repeat(n)
    }

    #[test]
    fn the_sound_after_a_tag_inside_a_file_or_at_another_rate_is_read() {
        let mut f = mp3(100, false);
        // Cover art of 200 kB, in the tag of the file joined to the first.
        f.extend(b"ID3\x04\0\0\0\x0c\x1a\x40");
        f.extend(vec![0x55; 200_000]);
        f.extend(mp3(100, false));
        f.extend(mp3(100, true));
        let p = cut(
            &f,
            Container::MpegAudio,
            1 << 20,
            u64::MAX,
            64,
            &Heard::default(),
        )
        .unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(total_us(&p), 200 * 1152 * 1_000_000 / 44_100 + 2_400_000);
        // The tag counts in the size of the part it is in.
        for p in cut(
            &f,
            Container::MpegAudio,
            220_000,
            u64::MAX,
            64,
            &Heard::default(),
        )
        .unwrap()
        {
            assert!(p.bytes.len() <= 220_000, "{}", p.bytes.len());
        }
    }

    #[test]
    fn a_file_of_too_many_parts_is_refused_before_one_is_made() {
        let f = mp3(100, false);
        assert_eq!(
            cut(
                &f,
                Container::MpegAudio,
                1 << 20,
                100_000,
                10,
                &Heard::default()
            ),
            Err(NotCut::TooMany(34))
        );
    }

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
