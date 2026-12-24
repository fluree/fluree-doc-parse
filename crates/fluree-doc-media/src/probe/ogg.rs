//! Ogg: pages, each opening `OggS`, carrying the packets of one or more
//! logical streams. A stream's first page (its "beginning of stream" page)
//! holds the packet that names its codec; the granule position of its last
//! page counts its samples.
//!
//! Streams are multiplexed (their first pages together at the head, a
//! video's picture and sound) or chained (one recording after another, each
//! opening with its own first pages once the one before has ended): a
//! chained file lasts as long as its links together, each as long as its
//! longest stream.

use super::{Container, Probe, Track, TrackKind, Unreadable};
use crate::bytes::{ms, Cursor};

pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    (data.starts_with(b"OggS") && data.get(4) == Some(&0)).then_some(Container::Ogg)
}

/// The most pages walked: a page is at least 27 bytes, and a recording
/// some four kilobytes a page, so four million pages are many hours.
const MAX_PAGES: usize = 4_000_000;

/// The most logical streams kept: a file of chained recordings has one a
/// recording.
const MAX_STREAMS: usize = 64;

struct Stream {
    serial: u32,
    /// The link of a chained file it belongs to, from 0.
    link: usize,
    track: Option<Track>,
    /// Samples a second, by which its granule positions count.
    rate: u64,
    /// Samples at the start that are not played (Opus' pre-skip).
    skip: u64,
    last: Option<u64>,
}

/// What a stream's first packet names: its track, its rate and pre-skip.
fn identify(packet: &[u8]) -> Option<(Track, u64, u64)> {
    let audio = |codec: &str| Track::new(TrackKind::Audio, codec.into());
    let video = |codec: &str| Track::new(TrackKind::Video, codec.into());
    if packet.starts_with(b"OpusHead") {
        let skip = Cursor::at(packet, 10).u16_le()?;
        return Some((audio("Opus"), 48_000, u64::from(skip)));
    }
    if packet.starts_with(b"\x01vorbis") {
        let rate = Cursor::at(packet, 12).u32_le()?;
        return Some((audio("Vorbis"), u64::from(rate), 0));
    }
    if packet.starts_with(b"\x7FFLAC") {
        let (rate, _) = super::flac::stream_info(packet.get(17..)?)?;
        return Some((audio("FLAC"), u64::from(rate), 0));
    }
    if packet.starts_with(b"Speex   ") {
        let rate = Cursor::at(packet, 36).u32_le()?;
        return Some((audio("Speex"), u64::from(rate), 0));
    }
    if packet.starts_with(b"\x80theora") {
        return Some((video("Theora"), 0, 0));
    }
    if packet.starts_with(b"OVP80") {
        return Some((video("VP8"), 0, 0));
    }
    None
}

pub(super) fn probe(data: &[u8]) -> Result<Probe, Unreadable> {
    let mut streams: Vec<Stream> = Vec::new();
    let mut at = 0usize;
    let mut pages = 0usize;
    // The link the pages are in, and whether a page that opens no stream
    // has been read in it: a first page after one opens the next link.
    let (mut link, mut past_head) = (0usize, false);
    while pages < MAX_PAGES {
        let Some(head) = data.get(at..at.saturating_add(27)) else {
            break;
        };
        if &head[0..4] != b"OggS" || head[4] != 0 {
            break;
        }
        pages += 1;
        let flags = head[5];
        let granule = u64::from_le_bytes(head[6..14].try_into().unwrap_or_default());
        let serial = u32::from_le_bytes(head[14..18].try_into().unwrap_or_default());
        let n = usize::from(head[26]);
        let Some(lacing) = data.get(at + 27..at + 27 + n) else {
            break;
        };
        let body_len: usize = lacing.iter().map(|&l| usize::from(l)).sum();
        let body_at = at + 27 + n;
        let body = &data[body_at.min(data.len())..(body_at + body_len).min(data.len())];
        if flags & 2 == 0 {
            past_head = true;
        } else if past_head {
            link += 1;
            past_head = false;
        }
        if flags & 2 != 0
            && streams.len() < MAX_STREAMS
            && !streams.iter().any(|s| s.serial == serial && s.link == link)
        {
            // The first packet: the segments up to the first shorter than 255.
            let first: usize = lacing
                .iter()
                .scan(false, |done, &l| {
                    if *done {
                        return None;
                    }
                    *done = l < 255;
                    Some(usize::from(l))
                })
                .sum();
            let packet = &body[..first.min(body.len())];
            let (track, rate, skip) = match identify(packet) {
                Some((t, r, s)) => (Some(t), r, s),
                None => (None, 0, 0),
            };
            streams.push(Stream {
                serial,
                link,
                track,
                rate,
                skip,
                last: None,
            });
        }
        // A granule of all ones: no packet ends on this page.
        if granule != u64::MAX {
            if let Some(s) = streams.iter_mut().rev().find(|s| s.serial == serial) {
                s.last = Some(granule);
            }
        }
        at = body_at + body_len;
    }
    if pages == 0 {
        return Err(Unreadable::new("its first page is cut short"));
    }
    // Each link as long as its longest stream, the links one after another.
    let mut links: Vec<Option<u64>> = Vec::new();
    for s in streams.iter().filter(|s| s.rate > 0) {
        if links.len() <= s.link {
            links.resize(s.link + 1, None);
        }
        let d = s.last.and_then(|l| ms(l.saturating_sub(s.skip), s.rate));
        links[s.link] = links[s.link].max(d);
    }
    let duration_ms = links
        .into_iter()
        .flatten()
        .try_fold(None::<u64>, |sum, d| {
            Some(Some(sum.unwrap_or(0).checked_add(d)?))
        })
        .flatten();
    // The links of a chained file play one after the other, as one
    // recording: its tracks are those of the first that names any, not
    // tracks to choose among.
    let first = streams.iter().find(|s| s.track.is_some()).map(|s| s.link);
    let tracks: Vec<Track> = streams
        .into_iter()
        .filter(|s| Some(s.link) == first)
        .filter_map(|s| s.track)
        .collect();
    if tracks.is_empty() {
        return Err(Unreadable::new(
            "none of its streams is audio or video this reader names",
        ));
    }
    Ok(Probe {
        container: Container::Ogg,
        tracks,
        duration_ms,
        bytes: data.len() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn page(flags: u8, granule: u64, serial: u32, body: &[u8]) -> Vec<u8> {
        let mut p = b"OggS\0".to_vec();
        p.push(flags);
        p.extend(granule.to_le_bytes());
        p.extend(serial.to_le_bytes());
        p.extend([0; 8]);
        let mut lacing = vec![255u8; body.len() / 255];
        lacing.push((body.len() % 255) as u8);
        p.push(lacing.len() as u8);
        p.extend(lacing);
        p.extend(body);
        p
    }

    #[test]
    fn an_opus_stream_is_timed_by_its_last_granule_less_its_pre_skip() {
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend(312u16.to_le_bytes());
        head.extend([0; 7]);
        let f = [
            page(2, 0, 7, &head),
            page(0, u64::MAX, 7, b"x"),
            page(4, 48_312, 7, b"y"),
        ]
        .concat();
        assert_eq!(sniff(&f), Some(Container::Ogg));
        let p = probe(&f).unwrap();
        assert_eq!(p.tracks[0].codec, "Opus");
        assert_eq!(p.duration_ms, Some(1000));
    }

    fn opus_head() -> Vec<u8> {
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend(0u16.to_le_bytes());
        head.extend([0; 7]);
        head
    }

    #[test]
    fn a_chained_file_lasts_as_long_as_its_links_together() {
        // Two recordings one after the other, the second reusing the
        // first's serial number, as a stream cut and joined does.
        let f = [
            page(2, 0, 7, &opus_head()),
            page(4, 48_000, 7, b"x"),
            page(2, 0, 7, &opus_head()),
            page(4, 96_000, 7, b"y"),
        ]
        .concat();
        let p = probe(&f).unwrap();
        assert_eq!(p.duration_ms, Some(3000));
        // Multiplexed streams, their first pages together: the longest.
        let f = [
            page(2, 0, 7, &opus_head()),
            page(2, 0, 8, &opus_head()),
            page(0, 48_000, 7, b"x"),
            page(4, 96_000, 8, b"y"),
        ]
        .concat();
        assert_eq!(probe(&f).unwrap().duration_ms, Some(2000));
    }

    #[test]
    fn an_ogg_file_of_streams_nobody_names_is_unreadable() {
        let f = page(2, 0, 1, b"fishead\0");
        assert!(probe(&f).is_err());
    }
}
