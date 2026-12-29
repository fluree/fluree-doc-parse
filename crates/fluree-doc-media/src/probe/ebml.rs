//! Matroska and WebM: EBML elements, each an ID and a size, both
//! variable-length integers. The header names the document type
//! (`matroska` or `webm`); the segment holds the information element (its
//! timestamp scale and duration), the tracks (each its type and codec ID)
//! and the clusters of blocks.
//!
//! A recording written live (a browser's `MediaRecorder`) leaves the
//! segment's and the clusters' sizes unknown and writes no duration: it is
//! timed by its last block, the clusters walked by their elements' headers,
//! no block read past its own.

use super::{Container, Probe, Track, TrackKind, Unreadable};

pub(crate) const EBML: u32 = 0x1A45_DFA3;
pub(crate) const DOC_TYPE: u32 = 0x4282;
pub(crate) const SEGMENT: u32 = 0x1853_8067;
pub(crate) const INFO: u32 = 0x1549_A966;
pub(crate) const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
pub(crate) const DURATION: u32 = 0x4489;
pub(crate) const TRACKS: u32 = 0x1654_AE6B;
pub(crate) const TRACK_ENTRY: u32 = 0xAE;
pub(crate) const TRACK_TYPE: u32 = 0x83;
pub(crate) const CODEC_ID: u32 = 0x86;
pub(crate) const TRACK_NUMBER: u32 = 0xD7;
pub(crate) const NAME: u32 = 0x536E;
pub(crate) const LANGUAGE: u32 = 0x22_B59C;
pub(crate) const LANGUAGE_BCP47: u32 = 0x22_B59D;
pub(crate) const FLAG_DEFAULT: u32 = 0x88;
pub(crate) const CLUSTER: u32 = 0x1F43_B675;
pub(crate) const TIMESTAMP: u32 = 0xE7;
pub(crate) const SIMPLE_BLOCK: u32 = 0xA3;
pub(crate) const BLOCK_GROUP: u32 = 0xA0;
pub(crate) const BLOCK: u32 = 0xA1;
pub(crate) const BLOCK_DURATION: u32 = 0x9B;

/// The elements a segment holds, any of which ends a cluster of unknown
/// size.
pub(crate) const TOP_LEVEL: [u32; 9] = [
    0x114D_9B74,
    INFO,
    TRACKS,
    CLUSTER,
    0x1C53_BB6B,
    0x1043_A770,
    0x1254_C367,
    0x1941_A469,
    SEGMENT,
];

/// An element's header at `at`: its ID, its size (`None` for unknown), and
/// where its data starts.
fn header(data: &[u8], at: usize) -> Option<(u32, Option<u64>, usize)> {
    let first = *data.get(at)?;
    let id_len = first.leading_zeros() as usize + 1;
    if id_len > 4 {
        return None;
    }
    let id = data
        .get(at..at + id_len)?
        .iter()
        .fold(0u32, |n, &b| (n << 8) | u32::from(b));
    let s = at + id_len;
    let lead = *data.get(s)?;
    let len = lead.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let bytes = data.get(s..s + len)?;
    let mut v = u64::from(lead & (0xFFu16 >> len) as u8);
    for &b in &bytes[1..] {
        v = (v << 8) | u64::from(b);
    }
    let all_ones = v == (1u64 << (7 * len)) - 1;
    Some((id, (!all_ones).then_some(v), s + len))
}

/// An element: its ID, where its data is, and where it ends (the end of
/// what holds it, for one of unknown size or a size past it).
pub(crate) struct El {
    pub(crate) id: u32,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) sized: bool,
    /// Its size goes past what holds it: the file was cut short.
    pub(crate) cut: bool,
}

pub(crate) fn element(data: &[u8], at: usize, limit: usize) -> Option<El> {
    let (id, size, start) = header(data, at)?;
    if start > limit {
        return None;
    }
    let stated = size.map(|n| start.saturating_add(usize::try_from(n).unwrap_or(usize::MAX)));
    let end = stated.map_or(limit, |end| end.min(limit));
    Some(El {
        id,
        start,
        end,
        sized: size.is_some(),
        cut: stated.is_some_and(|end| end > limit),
    })
}

pub(crate) fn string(data: &[u8], e: &El) -> String {
    String::from_utf8_lossy(&data[e.start..e.end])
        .trim_end_matches('\0')
        .trim()
        .to_string()
}

/// A track entry's language: `LanguageBCP47` where there is one, else
/// `Language`, which absent is English, Matroska's default.
pub(crate) fn language(data: &[u8], fields: &[El]) -> Option<String> {
    let find = |id: u32| fields.iter().find(|f| f.id == id).map(|f| string(data, f));
    find(LANGUAGE_BCP47)
        .filter(|l| !l.is_empty())
        .or_else(|| Some(find(LANGUAGE).unwrap_or_else(|| "eng".into())))
}

/// The children of `data[start..end]`, `steps` counting each against
/// [`super::MAX_STEPS`].
pub(crate) fn children(data: &[u8], start: usize, end: usize, steps: &mut usize) -> Vec<El> {
    let mut out = Vec::new();
    let mut at = start;
    while at < end && *steps < super::MAX_STEPS {
        let Some(e) = element(data, at, end) else {
            break;
        };
        *steps += 1;
        at = e.end;
        out.push(e);
    }
    out
}

pub(crate) fn uint(b: &[u8]) -> Option<u64> {
    (b.len() <= 8).then(|| b.iter().fold(0u64, |n, &x| (n << 8) | u64::from(x)))
}

/// A rate or a duration: never below nought.
pub(crate) fn float(b: &[u8]) -> Option<f64> {
    signed_float(b).filter(|v| *v >= 0.0)
}

/// A float that may be below nought, as an angle is.
pub(crate) fn signed_float(b: &[u8]) -> Option<f64> {
    let v = match b.len() {
        4 => f64::from(f32::from_be_bytes(b.try_into().ok()?)),
        8 => f64::from_be_bytes(b.try_into().ok()?),
        _ => return None,
    };
    v.is_finite().then_some(v)
}

/// The document type an EBML header names.
pub(crate) fn doc_type(data: &[u8]) -> Option<(String, usize)> {
    let head = element(data, 0, data.len()).filter(|e| e.id == EBML)?;
    let mut steps = 0;
    let doc = children(data, head.start, head.end, &mut steps)
        .into_iter()
        .find(|e| e.id == DOC_TYPE)
        .map(|e| {
            String::from_utf8_lossy(&data[e.start..e.end])
                .trim_end_matches('\0')
                .to_string()
        })?;
    Some((doc, head.end))
}

pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    if !data.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return None;
    }
    match doc_type(data)?.0.as_str() {
        "webm" => Some(Container::WebM),
        "matroska" => Some(Container::Matroska),
        _ => None,
    }
}

pub(super) fn probe(data: &[u8], container: Container) -> Result<Probe, Unreadable> {
    let (_, after_header) =
        doc_type(data).ok_or_else(|| Unreadable::new("its EBML header is cut short"))?;
    let mut steps = 0;
    // The segment, after any void element.
    let mut at = after_header;
    let segment = loop {
        let e =
            element(data, at, data.len()).ok_or_else(|| Unreadable::new("it holds no segment"))?;
        if e.id == SEGMENT {
            break e;
        }
        steps += 1;
        if steps > 64 {
            return Err(Unreadable::new("it holds no segment"));
        }
        at = e.end;
    };
    let mut scale: u64 = 1_000_000;
    let mut declared: Option<f64> = None;
    let mut tracks = Vec::new();
    // The latest a block ends, in timestamp units.
    let mut last: Option<u64> = None;
    let mut at = segment.start;
    while at < segment.end && steps < super::MAX_STEPS {
        let Some(e) = element(data, at, segment.end) else {
            break;
        };
        steps += 1;
        match e.id {
            INFO => {
                for c in children(data, e.start, e.end, &mut steps) {
                    match c.id {
                        TIMESTAMP_SCALE => {
                            scale = uint(&data[c.start..c.end])
                                .filter(|&s| s > 0)
                                .unwrap_or(scale)
                        }
                        DURATION => declared = float(&data[c.start..c.end]),
                        _ => {}
                    }
                }
            }
            TRACKS => {
                for t in children(data, e.start, e.end, &mut steps)
                    .into_iter()
                    .filter(|c| c.id == TRACK_ENTRY)
                {
                    let fields = children(data, t.start, t.end, &mut steps);
                    let kind = fields
                        .iter()
                        .find(|f| f.id == TRACK_TYPE)
                        .and_then(|f| uint(&data[f.start..f.end]));
                    let codec = fields
                        .iter()
                        .find(|f| f.id == CODEC_ID)
                        .map(|f| {
                            String::from_utf8_lossy(&data[f.start..f.end])
                                .trim_end_matches('\0')
                                .to_string()
                        })
                        .unwrap_or_default();
                    let kind = match kind {
                        Some(1) => TrackKind::Video,
                        Some(2) => TrackKind::Audio,
                        _ => continue,
                    };
                    if tracks.len() < super::MAX_TRACKS {
                        let find = |id: u32| fields.iter().find(|f| f.id == id);
                        let number = |id: u32| find(id).and_then(|f| uint(&data[f.start..f.end]));
                        tracks.push(Track {
                            id: number(TRACK_NUMBER),
                            name: find(NAME)
                                .map(|f| string(data, f))
                                .filter(|n| !n.is_empty()),
                            // Set where absent, as Matroska says.
                            default: kind == TrackKind::Audio
                                && number(FLAG_DEFAULT).is_none_or(|v| v != 0),
                            ..Track::new(kind, codec_name(&codec))
                                .with_language(language(data, &fields))
                        });
                    }
                }
            }
            CLUSTER => {
                let end = cluster(data, &e, &mut steps, &mut last);
                at = end;
                continue;
            }
            _ => {}
        }
        at = e.end;
    }
    // The duration stated, or, where it states none that is a time, the
    // end of its last block.
    let duration_ms = declared
        .map(|d| d * scale as f64 / 1_000_000.0)
        .filter(|v| *v > 0.0 && *v < 1e15)
        .map(|v| v as u64)
        .or_else(|| {
            last.and_then(|t| u64::try_from(u128::from(t) * u128::from(scale) / 1_000_000).ok())
        });
    if tracks.is_empty() {
        return Err(Unreadable::new(
            "its tracks element is missing or names no audio or video track",
        ));
    }
    Ok(Probe {
        container,
        tracks,
        duration_ms,
        bytes: data.len() as u64,
    })
}

/// Walk one cluster, raising `last` to the latest a block in it ends;
/// returns where the cluster ends: its end, or for one of unknown size the
/// first element that is no child of a cluster.
fn cluster(data: &[u8], e: &El, steps: &mut usize, last: &mut Option<u64>) -> usize {
    let mut base: u64 = 0;
    let mut at = e.start;
    while at < e.end && *steps < super::MAX_STEPS {
        let Some(c) = element(data, at, e.end) else {
            return e.end;
        };
        if !e.sized && TOP_LEVEL.contains(&c.id) {
            return at;
        }
        *steps += 1;
        match c.id {
            TIMESTAMP => base = uint(&data[c.start..c.end]).unwrap_or(base),
            SIMPLE_BLOCK => *last = (*last).max(block_time(&data[c.start..c.end], base, 0)),
            BLOCK_GROUP => {
                let parts = children(data, c.start, c.end, steps);
                let dur = parts
                    .iter()
                    .find(|p| p.id == BLOCK_DURATION)
                    .and_then(|p| uint(&data[p.start..p.end]))
                    .unwrap_or(0);
                if let Some(b) = parts.iter().find(|p| p.id == BLOCK) {
                    *last = (*last).max(block_time(&data[b.start..b.end], base, dur));
                }
            }
            _ => {}
        }
        at = c.end;
    }
    e.end
}

/// When a block ends: its cluster's timestamp, its own relative one (past
/// its track number), and its duration.
fn block_time(block: &[u8], base: u64, duration: u64) -> Option<u64> {
    let lead = *block.first()?;
    let len = lead.leading_zeros() as usize + 1;
    let rel = i16::from_be_bytes(block.get(len..len + 2)?.try_into().ok()?);
    let t = i128::from(base) + i128::from(rel) + i128::from(duration);
    u64::try_from(t.max(0)).ok()
}

pub(crate) fn codec_name(id: &str) -> String {
    let name = match id {
        "V_VP8" => "VP8",
        "V_VP9" => "VP9",
        "V_AV1" => "AV1",
        "V_MPEG4/ISO/AVC" => "H.264",
        "V_MPEGH/ISO/HEVC" => "H.265",
        "V_MPEG1" => "MPEG-1 video",
        "V_MPEG2" => "MPEG-2 video",
        "V_THEORA" => "Theora",
        "V_MJPEG" => "Motion JPEG",
        "A_OPUS" => "Opus",
        "A_VORBIS" => "Vorbis",
        "A_FLAC" => "FLAC",
        "A_MPEG/L3" => "MP3",
        "A_MPEG/L2" => "MP2",
        "A_AC3" => "AC-3",
        "A_EAC3" => "E-AC-3",
        "A_ALAC" => "ALAC",
        "A_DTS" => "DTS",
        _ if id.starts_with("V_MPEG4/ISO/") => "MPEG-4 Part 2",
        _ if id.starts_with("A_AAC") => "AAC",
        _ if id.starts_with("A_PCM/") => "PCM",
        _ => {
            return id
                .chars()
                .filter(|c| c.is_ascii_graphic())
                .take(32)
                .collect()
        }
    };
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(id: u32, body: &[u8]) -> Vec<u8> {
        let mut v: Vec<u8> = id
            .to_be_bytes()
            .iter()
            .copied()
            .skip_while(|&b| b == 0)
            .collect();
        // An eight-byte size, as a writer that reserves room does.
        v.push(0x01);
        v.extend(&(body.len() as u64).to_be_bytes()[1..]);
        v.extend(body);
        v
    }

    fn unknown(id: u32, body: &[u8]) -> Vec<u8> {
        let mut v: Vec<u8> = id
            .to_be_bytes()
            .iter()
            .copied()
            .skip_while(|&b| b == 0)
            .collect();
        v.extend([0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        v.extend(body);
        v
    }

    fn head(doc: &str) -> Vec<u8> {
        el(EBML, &el(DOC_TYPE, doc.as_bytes()))
    }

    fn track(kind: u8, codec: &str) -> Vec<u8> {
        el(
            TRACK_ENTRY,
            &[el(TRACK_TYPE, &[kind]), el(CODEC_ID, codec.as_bytes())].concat(),
        )
    }

    fn simple_block(rel: i16) -> Vec<u8> {
        let mut b = vec![0x81];
        b.extend(rel.to_be_bytes());
        b.push(0x80);
        el(SIMPLE_BLOCK, &b)
    }

    #[test]
    fn a_webm_file_declares_its_duration_in_its_information() {
        let info = el(
            INFO,
            &[
                el(TIMESTAMP_SCALE, &[0x0F, 0x42, 0x40]),
                el(DURATION, &2500f64.to_be_bytes()),
            ]
            .concat(),
        );
        let f = [
            head("webm"),
            el(
                SEGMENT,
                &[
                    info,
                    el(TRACKS, &[track(1, "V_VP8"), track(2, "A_OPUS")].concat()),
                ]
                .concat(),
            ),
        ]
        .concat();
        assert_eq!(sniff(&f), Some(Container::WebM));
        let p = probe(&f, Container::WebM).unwrap();
        assert_eq!(p.duration_ms, Some(2500));
        assert_eq!(
            (p.tracks[0].codec.as_str(), p.tracks[1].codec.as_str()),
            ("VP8", "Opus")
        );
    }

    #[test]
    fn a_live_recording_is_timed_by_its_last_block() {
        // Segment and clusters of unknown size, no duration: the second
        // cluster opens where the first ends, on its own ID.
        let c1 = unknown(
            CLUSTER,
            &[el(TIMESTAMP, &[0]), simple_block(0), simple_block(980)].concat(),
        );
        let c2 = unknown(
            CLUSTER,
            &[
                el(TIMESTAMP, &[0x07, 0xD0]),
                simple_block(-20),
                simple_block(1500),
            ]
            .concat(),
        );
        let f = [
            head("webm"),
            unknown(SEGMENT, &[el(TRACKS, &track(2, "A_OPUS")), c1, c2].concat()),
        ]
        .concat();
        assert_eq!(probe(&f, Container::WebM).unwrap().duration_ms, Some(3500));
    }

    #[test]
    fn a_stated_duration_of_zero_or_past_any_clock_gives_way_to_the_blocks() {
        for stated in [0f64, 1e300] {
            let c = el(
                CLUSTER,
                &[el(TIMESTAMP, &[0x03, 0xE8]), simple_block(500)].concat(),
            );
            let f = [
                head("webm"),
                el(
                    SEGMENT,
                    &[
                        el(INFO, &el(DURATION, &stated.to_be_bytes())),
                        el(TRACKS, &track(2, "A_OPUS")),
                        c,
                    ]
                    .concat(),
                ),
            ]
            .concat();
            assert_eq!(
                probe(&f, Container::WebM).unwrap().duration_ms,
                Some(1500),
                "{stated}"
            );
        }
    }

    #[test]
    fn another_ebml_document_is_not_media() {
        assert_eq!(sniff(&head("ebml-other")), None);
        assert_eq!(sniff(&head("matroska")), Some(Container::Matroska));
        // An ID of more than four bytes, or a size of more than eight.
        assert!(header(&[0x08, 0x81], 0).is_none());
        assert!(header(&[0x81, 0x00], 0).is_none());
    }
}
