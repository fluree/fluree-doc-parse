//! ISO base media files: MP4, M4A, MOV, 3GP, and QuickTime files from
//! before the format had a file-type box. Boxes nest: the movie box
//! (`moov`) holds a header (`mvhd`, the duration) and a box per track
//! (`trak`: its handler says audio or video, its sample description names
//! the codec). A fragmented file times its samples in movie fragments
//! (`moof`) after the movie box.
//!
//! The same syntax carries still images (HEIF, AVIF) and camera raw files
//! (CR3): told apart by the brands of the file-type box, never taken here.

use super::{Container, Probe, Track, TrackKind, Unreadable};
use crate::bytes::{fourcc_name, ms, Cursor};

/// Brands of the image formats built on the same boxes: HEIF and its
/// profiles, AVIF, camera raw (CR3), JPEG 2000. A file one of them opens is
/// an image's, whatever else it lists.
const IMAGE_BRANDS: &[&[u8; 4]] = &[
    b"mif1", b"msf1", b"miaf", b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"avif",
    b"avis", b"avio", b"MiHA", b"MiHB", b"MiHE", b"MiPr", b"crx ", b"jp2 ", b"jpx ", b"jpm ",
];

/// Brands of audio and video files.
fn media_brand(b: &[u8; 4]) -> bool {
    const BRANDS: &[&[u8; 4]] = &[
        b"isom", b"iso2", b"iso3", b"iso4", b"iso5", b"iso6", b"iso7", b"iso8", b"iso9", b"avc1",
        b"mp41", b"mp42", b"mp71", b"M4A ", b"M4B ", b"M4P ", b"M4V ", b"M4VH", b"M4VP", b"qt  ",
        b"dash", b"msdh", b"msix", b"cmfc", b"cmf2", b"F4V ", b"F4A ", b"F4P ", b"F4B ", b"mmp4",
        b"MSNV", b"NDAS", b"XAVC", b"mjp2", b"mj2s", b"kddi", b"dby1", b"MQT ",
    ];
    BRANDS.contains(&b) || b.starts_with(b"3g")
}

/// A box: its type and its body, cut at the end of what holds it.
pub(crate) struct Bx<'a> {
    pub(crate) kind: [u8; 4],
    pub(crate) body: &'a [u8],
}

/// The boxes of `data`, one after the other, `steps` counting every box
/// read against [`super::MAX_STEPS`] across the whole file.
pub(crate) fn boxes<'a>(data: &'a [u8], steps: &mut usize) -> Vec<Bx<'a>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while *steps < super::MAX_STEPS {
        let mut c = Cursor::at(data, at);
        let (Some(size), Some(kind)) = (c.u32_be(), c.fourcc()) else {
            break;
        };
        let (header, size) = match size {
            0 => (8, (data.len() - at) as u64),
            1 => match c.u64_be() {
                Some(big) => (16, big),
                None => break,
            },
            n => (8, u64::from(n)),
        };
        if size < header as u64 {
            break;
        }
        *steps += 1;
        let end = at
            .saturating_add(usize::try_from(size).unwrap_or(usize::MAX))
            .min(data.len());
        out.push(Bx {
            kind,
            body: &data[(at + header).min(end)..end],
        });
        at = end;
    }
    out
}

pub(crate) fn child<'l, 'a>(list: &'l [Bx<'a>], kind: &[u8; 4]) -> Option<&'l Bx<'a>> {
    list.iter().find(|b| &b.kind == kind)
}

/// A file-type box's major brand and compatible brands (64 at most).
fn brands(ftyp: &[u8]) -> Option<([u8; 4], Vec<[u8; 4]>)> {
    let mut c = Cursor::new(ftyp);
    let major = c.fourcc()?;
    c.skip(4)?;
    let mut compat = Vec::new();
    while compat.len() < 64 {
        match c.fourcc() {
            Some(b) => compat.push(b),
            None => break,
        }
    }
    Some((major, compat))
}

/// The container a file is, if it is audio or video in this syntax.
pub(super) fn sniff(data: &[u8]) -> Option<Container> {
    if data.get(4..8) == Some(b"ftyp") {
        let mut steps = 0;
        let top = boxes(data, &mut steps);
        let (major, compat) = brands(child(&top, b"ftyp")?.body)?;
        if IMAGE_BRANDS.contains(&&major) {
            return None;
        }
        let image = compat.iter().any(|b| IMAGE_BRANDS.contains(&b));
        let media = media_brand(&major) || compat.iter().any(media_brand);
        if media {
            return Some(by_brand(&major, &compat));
        }
        if image {
            return None;
        }
        // A brand of nobody's list: media when it holds a track of sound or
        // pictures.
        return has_media_track(&top).then_some(Container::Mp4);
    }
    // A QuickTime file older than the file-type box opens with a movie, its
    // data, or free space, and holds a movie box.
    let first = data.get(4..8)?;
    if [&b"moov"[..], b"mdat", b"free", b"skip", b"wide", b"pnot"].contains(&first) {
        let mut steps = 0;
        let top = boxes(data, &mut steps);
        return (child(&top, b"moov").is_some() && has_media_track(&top))
            .then_some(Container::QuickTime);
    }
    None
}

fn by_brand(major: &[u8; 4], compat: &[[u8; 4]]) -> Container {
    if major == b"qt  " {
        Container::QuickTime
    } else if major.starts_with(b"3g") {
        Container::ThreeGpp
    } else if !media_brand(major) && compat.iter().any(|b| b == b"qt  ") {
        Container::QuickTime
    } else {
        Container::Mp4
    }
}

fn has_media_track(top: &[Bx<'_>]) -> bool {
    let mut steps = 0;
    let Some(moov) = child(top, b"moov") else {
        return false;
    };
    boxes(moov.body, &mut steps)
        .iter()
        .filter(|b| &b.kind == b"trak")
        .any(|t| {
            let mut s = 0;
            let mdia = boxes(t.body, &mut s);
            child(&mdia, b"mdia")
                .and_then(|m| handler(&boxes(m.body, &mut s)))
                .is_some_and(|h| &h == b"soun" || &h == b"vide")
        })
}

fn handler(mdia: &[Bx<'_>]) -> Option<[u8; 4]> {
    Cursor::at(child(mdia, b"hdlr")?.body, 8).fourcc()
}

/// A full box's version, then a (timescale, duration) pair as `mvhd` and
/// `mdhd` lay them out: 32-bit times for version 0, 64-bit for 1.
fn timed(body: &[u8]) -> Option<(u64, u64)> {
    let mut c = Cursor::new(body);
    let version = c.u8()?;
    c.skip(3)?;
    if version == 1 {
        c.skip(16)?;
        let scale = c.u32_be()?;
        let dur = c.u64_be()?;
        Some((u64::from(scale), dur))
    } else {
        c.skip(8)?;
        let scale = c.u32_be()?;
        let dur = c.u32_be()?;
        // All ones: the duration is not known.
        let dur = if dur == u32::MAX {
            u64::MAX
        } else {
            u64::from(dur)
        };
        Some((u64::from(scale), dur))
    }
}

/// A duration in `scale` units, unless it is none (zero, or all ones).
fn known(scale: u64, dur: u64) -> Option<u64> {
    (dur > 0 && dur != u64::MAX)
        .then(|| ms(dur, scale))
        .flatten()
}

/// A `tkhd`'s track ID and flags.
pub(crate) fn tkhd(body: &[u8]) -> Option<(u32, u32)> {
    let mut c = Cursor::new(body);
    let version = c.u8()?;
    let flags = u32::from_be_bytes([0, c.u8()?, c.u8()?, c.u8()?]);
    c.skip(if version == 1 { 16 } else { 8 })?;
    Some((c.u32_be()?, flags))
}

/// An `mdhd`'s language, past its version, flags and times.
fn mdhd_language(body: &[u8]) -> Option<String> {
    let version = *body.first()?;
    let at = if version == 1 { 4 + 28 } else { 4 + 16 };
    crate::subtitles::lang::mdhd(Cursor::at(body, at).u16_be()?)
}

/// An `elng` box's BCP 47 tag, past its version and flags.
fn elng(body: &[u8]) -> Option<String> {
    let tag = String::from_utf8_lossy(body.get(4..)?)
        .trim_end_matches('\0')
        .trim()
        .to_string();
    (!tag.is_empty() && tag.len() <= 64).then_some(tag)
}

/// A track's language, from its media box: the `elng` box (BCP 47) where
/// there is one, else `mdhd`'s packed ISO 639-2/T code.
pub(crate) fn language(mdia: &[Bx<'_>]) -> Option<String> {
    child(mdia, b"elng")
        .and_then(|b| elng(b.body))
        .or_else(|| child(mdia, b"mdhd").and_then(|b| mdhd_language(b.body)))
}

/// A track's name, from its user data: the `name` box, where FFmpeg and
/// QuickTime write its title.
pub(crate) fn name(udta: &[Bx<'_>]) -> Option<String> {
    child(udta, b"name")
        .map(|b| {
            String::from_utf8_lossy(b.body)
                .trim_end_matches('\0')
                .trim()
                .to_string()
        })
        .filter(|n| !n.is_empty())
}

struct Trak {
    id: u32,
    track: Track,
    scale: u64,
    duration_ms: Option<u64>,
}

pub(super) fn probe(data: &[u8], container: Container) -> Result<Probe, Unreadable> {
    let mut steps = 0;
    let top = boxes(data, &mut steps);
    let moov = child(&top, b"moov").ok_or_else(|| {
        Unreadable::new("it holds no movie box (moov): cut short before it, or not a recording")
    })?;
    let movie = boxes(moov.body, &mut steps);
    let movie_ms = child(&movie, b"mvhd")
        .and_then(|b| timed(b.body))
        .and_then(|(s, d)| known(s, d));
    // A fragmented file may state its whole duration in `mehd`.
    let mvex = child(&movie, b"mvex").map(|b| boxes(b.body, &mut steps));
    let movie_scale = child(&movie, b"mvhd")
        .and_then(|b| timed(b.body))
        .map_or(0, |(s, _)| s);
    let fragment_ms = mvex.as_ref().and_then(|m| child(m, b"mehd")).and_then(|b| {
        let mut c = Cursor::new(b.body);
        let version = c.u8()?;
        c.skip(3)?;
        let d = if version == 1 {
            c.u64_be()?
        } else {
            u64::from(c.u32_be()?)
        };
        known(movie_scale, d)
    });
    let mut traks: Vec<Trak> = Vec::new();
    for t in movie.iter().filter(|b| &b.kind == b"trak") {
        if traks.len() >= super::MAX_TRACKS {
            break;
        }
        let parts = boxes(t.body, &mut steps);
        let head = child(&parts, b"tkhd").and_then(|b| tkhd(b.body));
        let id = head.map_or(0, |h| h.0);
        let Some(mdia) = child(&parts, b"mdia").map(|m| boxes(m.body, &mut steps)) else {
            continue;
        };
        let kind = match handler(&mdia).as_ref() {
            Some(b"soun") => TrackKind::Audio,
            Some(b"vide") => TrackKind::Video,
            _ => continue,
        };
        let (scale, dur) = child(&mdia, b"mdhd")
            .and_then(|b| timed(b.body))
            .unwrap_or((0, 0));
        let codec = child(&mdia, b"minf")
            .map(|m| boxes(m.body, &mut steps))
            .and_then(|minf| child(&minf, b"stbl").map(|s| boxes(s.body, &mut steps)))
            .and_then(|stbl| {
                child(&stbl, b"stsd").and_then(|s| sample_codec(s.body, kind, &mut steps))
            })
            .unwrap_or_else(|| "unknown".into());
        let udta = child(&parts, b"udta").map(|u| boxes(u.body, &mut steps));
        let track = Track {
            name: name(udta.as_deref().unwrap_or_default()),
            // *Track enabled*, which FFmpeg and Apple set on the track a
            // player takes unasked.
            default: kind == TrackKind::Audio && head.is_some_and(|h| h.1 & 1 != 0),
            ..Track::new(kind, codec).with_language(language(&mdia))
        };
        traks.push(Trak {
            id,
            track: match head {
                Some(_) => track.with_id(u64::from(id)),
                None => track,
            },
            scale,
            duration_ms: known(scale, dur),
        });
    }
    let mut duration_ms = movie_ms
        .or(fragment_ms)
        .or_else(|| traks.iter().filter_map(|t| t.duration_ms).max());
    if duration_ms.is_none() {
        duration_ms = fragments(&top, &traks, mvex.as_deref(), &mut steps);
    }
    Ok(Probe {
        container,
        tracks: traks.into_iter().map(|t| t.track).collect(),
        duration_ms,
        bytes: data.len() as u64,
    })
}

/// The end of the last sample the movie fragments time, of any track, in
/// milliseconds: each track fragment's base decode time (`tfdt`) and the
/// durations of its samples (`trun`, else its default from `tfhd` or the
/// track's `trex`). A fragment with no base decode time starts where the
/// track's fragment before it ended, as the format has it.
fn fragments(
    top: &[Bx<'_>],
    traks: &[Trak],
    mvex: Option<&[Bx<'_>]>,
    steps: &mut usize,
) -> Option<u64> {
    // Each listed track's default sample duration, from the first `trex`
    // naming it: read once, not once a fragment, so a file of many of
    // both costs their sum, not their product.
    let mut defaults: Vec<Option<u32>> = vec![None; traks.len()];
    for b in mvex.into_iter().flatten().filter(|b| &b.kind == b"trex") {
        let (Some(id), Some(d)) = (
            Cursor::at(b.body, 4).u32_be(),
            Cursor::at(b.body, 12).u32_be(),
        ) else {
            continue;
        };
        if let Some(i) = traks.iter().position(|t| t.id == id) {
            defaults[i].get_or_insert(d);
        }
    }
    let mut end: Option<u64> = None;
    // Where each track's last fragment ended, in its own units, by the
    // track's place in `traks`: a fragment of a track the movie does not
    // list has no timescale to time it by, and is passed over.
    let mut track_end: Vec<u64> = vec![0; traks.len()];
    for moof in top.iter().filter(|b| &b.kind == b"moof") {
        for traf in boxes(moof.body, steps)
            .iter()
            .filter(|b| &b.kind == b"traf")
        {
            let parts = boxes(traf.body, steps);
            let Some(tfhd) = child(&parts, b"tfhd") else {
                continue;
            };
            let mut c = Cursor::new(tfhd.body);
            let flags = c.u32_be().unwrap_or(0) & 0x00FF_FFFF;
            let id = c.u32_be().unwrap_or(0);
            if flags & 0x01 != 0 {
                c.skip(8);
            }
            if flags & 0x02 != 0 {
                c.skip(4);
            }
            let Some(slot) = traks.iter().position(|t| t.id == id) else {
                continue;
            };
            let default = if flags & 0x08 != 0 {
                c.u32_be().unwrap_or(0)
            } else {
                defaults[slot].unwrap_or(0)
            };
            let base = child(&parts, b"tfdt").and_then(|b| {
                let mut c = Cursor::new(b.body);
                let v = c.u8()?;
                c.skip(3)?;
                if v == 1 {
                    c.u64_be()
                } else {
                    c.u32_be().map(u64::from)
                }
            });
            let mut total = base.unwrap_or(track_end[slot]);
            for trun in parts.iter().filter(|b| &b.kind == b"trun") {
                total = total.saturating_add(run_duration(trun.body, default));
            }
            track_end[slot] = total;
            end = end.max(ms(total, traks[slot].scale));
        }
    }
    end.filter(|&e| e > 0)
}

/// The summed durations of a track run's samples.
fn run_duration(body: &[u8], default: u32) -> u64 {
    let mut c = Cursor::new(body);
    let flags = c.u32_be().unwrap_or(0) & 0x00FF_FFFF;
    let count = u64::from(c.u32_be().unwrap_or(0));
    if flags & 0x100 == 0 {
        return count.saturating_mul(u64::from(default));
    }
    if flags & 0x01 != 0 {
        c.skip(4);
    }
    if flags & 0x04 != 0 {
        c.skip(4);
    }
    let per = 4 * [0x100, 0x200, 0x400, 0x800]
        .iter()
        .filter(|&&f| flags & f != 0)
        .count();
    let mut total = 0u64;
    // As many samples as the run holds bytes for, whatever count it states.
    for _ in 0..count {
        let Some(entry) = c.take(per) else { break };
        total = total.saturating_add(u64::from(u32::from_be_bytes([
            entry[0], entry[1], entry[2], entry[3],
        ])));
    }
    total
}

/// The codec the first entry of a sample description names.
fn sample_codec(stsd: &[u8], kind: TrackKind, steps: &mut usize) -> Option<String> {
    let entries = boxes(stsd.get(8..)?, steps);
    let entry = entries.first()?;
    let mut code = entry.kind;
    // The children of a sample entry, past its fixed fields.
    let fixed = match kind {
        TrackKind::Video => 78,
        TrackKind::Audio => match Cursor::at(entry.body, 8).u16_be() {
            Some(1) => 44,
            Some(2) => 64,
            _ => 28,
        },
    };
    let children = boxes(entry.body.get(fixed..).unwrap_or_default(), steps);
    // Encrypted: the original format is in the protection scheme box.
    if &code == b"encv" || &code == b"enca" {
        if let Some(f) = child(&children, b"sinf")
            .map(|s| boxes(s.body, steps))
            .and_then(|s| child(&s, b"frma").and_then(|f| Cursor::new(f.body).fourcc()))
        {
            code = f;
        }
    }
    if &code == b"mp4a" || &code == b"mp4v" {
        if let Some(name) = child(&children, b"esds")
            .and_then(|e| object_type(e.body))
            .and_then(object_name)
        {
            return Some(name.into());
        }
    }
    Some(sample_name(&code))
}

/// An elementary stream descriptor's object type indication.
fn object_type(esds: &[u8]) -> Option<u8> {
    let mut c = Cursor::at(esds, 4);
    let descriptor = |c: &mut Cursor<'_>, tag: u8| -> Option<()> {
        (c.u8()? == tag).then_some(())?;
        // A length of up to four bytes, seven bits each.
        for _ in 0..4 {
            if c.u8()? & 0x80 == 0 {
                break;
            }
        }
        Some(())
    };
    descriptor(&mut c, 0x03)?;
    c.skip(2)?;
    let flags = c.u8()?;
    if flags & 0x80 != 0 {
        c.skip(2)?;
    }
    if flags & 0x40 != 0 {
        let n = c.u8()?;
        c.skip(usize::from(n))?;
    }
    if flags & 0x20 != 0 {
        c.skip(2)?;
    }
    descriptor(&mut c, 0x04)?;
    c.u8()
}

pub(crate) fn object_name(oti: u8) -> Option<&'static str> {
    Some(match oti {
        0x40 | 0x66..=0x68 => "AAC",
        0x69 | 0x6B => "MP3",
        0xA5 => "AC-3",
        0xA6 => "E-AC-3",
        0xAD => "Opus",
        0xDD => "Vorbis",
        0x20 => "MPEG-4 Part 2",
        0x21 => "H.264",
        0x60..=0x65 => "MPEG-2 video",
        0x6A => "MPEG-1 video",
        0x6C => "JPEG",
        _ => return None,
    })
}

pub(crate) fn sample_name(code: &[u8; 4]) -> String {
    match code {
        b"avc1" | b"avc3" => "H.264".into(),
        b"hvc1" | b"hev1" => "H.265".into(),
        b"dvh1" | b"dvhe" => "H.265 (Dolby Vision)".into(),
        b"av01" => "AV1".into(),
        b"vp08" => "VP8".into(),
        b"vp09" => "VP9".into(),
        b"mp4v" => "MPEG-4 Part 2".into(),
        b"s263" | b"h263" => "H.263".into(),
        b"jpeg" | b"mjpa" | b"mjpb" => "Motion JPEG".into(),
        b"apch" | b"apcn" | b"apcs" | b"apco" | b"ap4h" | b"ap4x" => "ProRes".into(),
        b"mp4a" => "AAC".into(),
        b"Opus" => "Opus".into(),
        b"fLaC" => "FLAC".into(),
        b"alac" => "ALAC".into(),
        b"ac-3" => "AC-3".into(),
        b"ec-3" => "E-AC-3".into(),
        b"samr" => "AMR".into(),
        b"sawb" => "AMR-WB".into(),
        b".mp3" => "MP3".into(),
        b"lpcm" | b"sowt" | b"twos" | b"in24" | b"in32" | b"raw " | b"NONE" => "PCM".into(),
        b"fl32" | b"fl64" => "PCM (float)".into(),
        b"ulaw" => "µ-law".into(),
        b"alaw" => "A-law".into(),
        _ => fourcc_name(code),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend(kind);
        v.extend(body);
        v
    }

    pub(crate) fn ftyp(major: &[u8; 4], compat: &[&[u8; 4]]) -> Vec<u8> {
        let mut b = major.to_vec();
        b.extend([0; 4]);
        for c in compat {
            b.extend(*c);
        }
        bx(b"ftyp", &b)
    }

    /// A movie of one track of `handler` and sample entry `code`, of
    /// `secs` seconds at a timescale of 1000.
    pub(crate) fn movie(tracks: &[(&[u8; 4], &[u8; 4])], secs: u32) -> Vec<u8> {
        let mut mvhd = vec![0; 4 + 8];
        mvhd.extend(1000u32.to_be_bytes());
        mvhd.extend((secs * 1000).to_be_bytes());
        mvhd.resize(100, 0);
        let mut moov = bx(b"mvhd", &mvhd);
        for (handler, code) in tracks {
            let mut hdlr = vec![0; 8];
            hdlr.extend(*handler);
            hdlr.resize(24, 0);
            let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
            stsd.extend(bx(code, &[0; 78]));
            let stbl = bx(b"stbl", &bx(b"stsd", &stsd));
            let minf = bx(b"minf", &stbl);
            let mdia = bx(b"mdia", &[bx(b"hdlr", &hdlr), minf].concat());
            moov.extend(bx(b"trak", &mdia));
        }
        bx(b"moov", &moov)
    }

    #[test]
    fn an_mp4_with_a_video_track_is_media_and_timed_by_its_movie_header() {
        let f = [
            ftyp(b"isom", &[b"isom", b"avc1"]),
            movie(&[(b"vide", b"avc1"), (b"soun", b"mp4a")], 3),
            bx(b"mdat", &[0; 16]),
        ]
        .concat();
        assert_eq!(sniff(&f), Some(Container::Mp4));
        let p = probe(&f, Container::Mp4).unwrap();
        assert_eq!(p.duration_ms, Some(3000));
        assert_eq!(p.tracks.len(), 2);
        assert_eq!(p.tracks[0].codec, "H.264");
        assert_eq!(p.tracks[1].codec, "AAC");
    }

    #[test]
    fn heif_avif_and_raw_images_are_not_media() {
        let heic = [ftyp(b"heic", &[b"mif1", b"heic"]), bx(b"meta", &[0; 8])].concat();
        let avif = [
            ftyp(b"avif", &[b"avif", b"mif1", b"miaf", b"iso8"]),
            bx(b"meta", &[0; 8]),
        ]
        .concat();
        let mif1 = [
            ftyp(b"mif1", &[b"mif1", b"heic"]),
            movie(&[(b"vide", b"hvc1")], 1),
        ]
        .concat();
        // An image sequence holds a track of pictures, and is still an image.
        let avis = [
            ftyp(b"avis", &[b"avis", b"msf1", b"iso8"]),
            movie(&[(b"pict", b"av01")], 1),
        ]
        .concat();
        let cr3 = [
            ftyp(b"crx ", &[b"crx ", b"isom"]),
            movie(&[(b"vide", b"CRAW")], 1),
        ]
        .concat();
        for (name, f) in [
            ("heic", heic),
            ("avif", avif),
            ("mif1", mif1),
            ("avis", avis),
            ("cr3", cr3),
        ] {
            assert_eq!(sniff(&f), None, "{name}");
        }
    }

    #[test]
    fn brands_name_quicktime_and_3gp() {
        let mov = [ftyp(b"qt  ", &[b"qt  "]), movie(&[(b"vide", b"avc1")], 1)].concat();
        assert_eq!(sniff(&mov), Some(Container::QuickTime));
        let gp = [ftyp(b"3gp4", &[b"3gp4"]), movie(&[(b"soun", b"samr")], 1)].concat();
        assert_eq!(sniff(&gp), Some(Container::ThreeGpp));
        // A QuickTime movie with no file-type box at all.
        let old = [bx(b"wide", &[]), movie(&[(b"soun", b"twos")], 2)].concat();
        assert_eq!(sniff(&old), Some(Container::QuickTime));
        assert_eq!(
            probe(&old, Container::QuickTime).unwrap().duration_ms,
            Some(2000)
        );
        // A file opening with a box called `free` and holding no movie.
        assert_eq!(sniff(&bx(b"free", b"just bytes")), None);
    }

    #[test]
    fn a_box_size_past_the_file_reads_what_there_is() {
        let mut f = [ftyp(b"isom", &[]), movie(&[(b"soun", b"mp4a")], 4)].concat();
        let moov = f.len() - movie(&[(b"soun", b"mp4a")], 4).len();
        f[moov..moov + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        let p = probe(&f, Container::Mp4).unwrap();
        assert_eq!(p.duration_ms, Some(4000));
        // A size of one with no 64-bit size after it ends the walk.
        let cut = [ftyp(b"isom", &[]), vec![0, 0, 0, 1, b'm', b'o', b'o', b'v']].concat();
        assert!(probe(&cut, Container::Mp4).is_err());
    }

    /// A fragment of track 1: its header with a default duration, an
    /// optional base decode time, and a run of `count` samples.
    fn fragment(base: Option<u32>, count: u32, default: u32) -> Vec<u8> {
        let mut tfhd = vec![0, 0, 0, 0x08];
        tfhd.extend(1u32.to_be_bytes());
        tfhd.extend(default.to_be_bytes());
        let mut traf = bx(b"tfhd", &tfhd);
        if let Some(b) = base {
            let mut t = vec![0; 4];
            t.extend(b.to_be_bytes());
            traf.extend(bx(b"tfdt", &t));
        }
        let mut trun = vec![0; 4];
        trun.extend(count.to_be_bytes());
        traf.extend(bx(b"trun", &trun));
        bx(b"moof", &bx(b"traf", &traf))
    }

    /// A fragmented movie of one audio track at a timescale of 1000, no
    /// duration stated anywhere.
    fn fragmented(fragments: &[Vec<u8>]) -> Vec<u8> {
        let mut tkhd = vec![0; 12];
        tkhd.extend(1u32.to_be_bytes());
        let mut mdhd = vec![0; 12];
        mdhd.extend(1000u32.to_be_bytes());
        mdhd.extend(0u32.to_be_bytes());
        let mut hdlr = vec![0; 8];
        hdlr.extend(b"soun");
        let mdia = bx(b"mdia", &[bx(b"mdhd", &mdhd), bx(b"hdlr", &hdlr)].concat());
        let trak = bx(b"trak", &[bx(b"tkhd", &tkhd), mdia].concat());
        [
            ftyp(b"iso6", &[b"iso6"]),
            bx(b"moov", &trak),
            fragments.concat(),
        ]
        .concat()
    }

    #[test]
    fn fragments_with_no_base_time_follow_one_another() {
        let f = fragmented(&[fragment(None, 10, 100), fragment(None, 10, 100)]);
        assert_eq!(probe(&f, Container::Mp4).unwrap().duration_ms, Some(2000));
        // A base time states where a fragment starts, whatever came before.
        let f = fragmented(&[fragment(None, 10, 100), fragment(Some(5000), 10, 100)]);
        assert_eq!(probe(&f, Container::Mp4).unwrap().duration_ms, Some(6000));
    }

    #[test]
    fn a_track_run_stating_more_samples_than_it_holds_counts_what_it_holds() {
        let mut run = vec![0, 0, 1, 0];
        run.extend(u32::MAX.to_be_bytes());
        run.extend(1000u32.to_be_bytes());
        run.extend(500u32.to_be_bytes());
        assert_eq!(run_duration(&run, 0), 1500);
    }
}
