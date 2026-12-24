//! A text track's samples as caption text: what each format stores in a
//! sample or a block, read to the words and the markup the transcript
//! reader takes (`<v Name>` for a speaker, `<i>` and the like for style,
//! which it strips).
//!
//! Text is decoded leniently: bytes that are not UTF-8 are read as the
//! replacement character, never refused, so one bad cue costs its bad
//! bytes, not the track.

use crate::bytes::Cursor;
use crate::probe::bmff::{boxes, child};

/// The text of a 3GPP timed text sample (`tx3g`, 3GPP TS 26.245): a 16-bit
/// length, then that many bytes of text, UTF-8, or UTF-16 big-endian after
/// a byte-order mark; any modifier boxes after it (styles, highlights,
/// karaoke) are presentation, not words. An empty sample is a gap between
/// cues.
pub(crate) fn tx3g(sample: &[u8]) -> String {
    let mut c = Cursor::new(sample);
    let Some(len) = c.u16_be() else {
        return String::new();
    };
    // A length past the sample is read as what the sample holds.
    let text = &sample[2..sample.len().min(2 + usize::from(len))];
    match text.strip_prefix(&[0xFE, 0xFF]) {
        Some(utf16) => {
            let units = utf16
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_be_bytes([p[0], p[1]]));
            char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect()
        }
        None => String::from_utf8_lossy(text).into_owned(),
    }
}

/// Whether a 3GPP timed text sample carries a `frcd` extension after its
/// text: Apple's mark of a forced subtitle (QuickTime File Format,
/// subtitle sample extensions). `steps` counts the boxes walked.
pub(crate) fn tx3g_forced(sample: &[u8], steps: &mut usize) -> bool {
    let Some(len) = Cursor::new(sample).u16_be() else {
        return false;
    };
    sample
        .get(2 + usize::from(len)..)
        .is_some_and(|rest| boxes(rest, steps).iter().any(|b| &b.kind == b"frcd"))
}

/// The cues of a WebVTT sample in an ISO base media file (`wvtt`, ISO/IEC
/// 14496-30): a `vttc` box for each cue showing over the sample's span,
/// its text in a `payl` box, WebVTT cue text with its voice tags; a
/// `vtte` box for a span with no cue, and `vtta` for a comment, neither
/// read. `steps` counts the boxes walked against [`crate::MAX_STEPS`].
pub(crate) fn wvtt(sample: &[u8], steps: &mut usize) -> Vec<String> {
    boxes(sample, steps)
        .iter()
        .filter(|b| &b.kind == b"vttc")
        .filter_map(|cue| {
            let parts = boxes(cue.body, steps);
            child(&parts, b"payl").map(|p| String::from_utf8_lossy(p.body).into_owned())
        })
        .collect()
}

/// The fields of a Matroska ASS or SSA block before its text: `ReadOrder,
/// Layer, Style, Name, MarginL, MarginR, MarginV, Effect` (SSA's `Marked`
/// in `Layer`'s place), as Matroska lays an event out whatever the
/// script's own `Format` line says.
const ASS_FIELDS: usize = 8;

/// A Matroska ASS or SSA block's event as caption text: its `Name` (who
/// speaks, where the script names them) as a voice tag, and its text with
/// its override blocks (`{\i1}`, `{\pos(10,20)}`) taken out, `\N` and `\n`
/// as line breaks and `\h` as a space. Text drawn as a vector shape (in
/// drawing mode, `{\p1}` to `{\p0}`) is a shape's coordinates, not words,
/// and is left out. `None` for a block that is no event.
pub(crate) fn ass(block: &str) -> Option<String> {
    let mut fields = block.splitn(ASS_FIELDS + 1, ',');
    let mut name = "";
    for i in 0..ASS_FIELDS {
        let f = fields.next()?;
        if i == 3 {
            name = f.trim();
        }
    }
    let text = fields.next()?;
    let words = ass_text(text);
    // As WebVTT cue text: its own markup characters escaped, the name a
    // voice tag the transcript reader reads as the speaker.
    let mut out = String::with_capacity(words.len() + name.len() + 4);
    if !name.is_empty() {
        out.push_str("<v ");
        escape_into(&mut out, name);
        out.push('>');
    }
    escape_into(&mut out, &words);
    Some(out)
}

/// An ASS event's text, its overrides out.
fn ass_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut drawing = false;
    let mut rest = text;
    while let Some(i) = rest.find(['{', '\\']) {
        if !drawing {
            out.push_str(&rest[..i]);
        }
        let at = &rest[i..];
        if let Some(block) = at.strip_prefix('{') {
            let Some(end) = block.find('}') else {
                // An unclosed brace is text.
                if !drawing {
                    out.push_str(at);
                }
                return out;
            };
            if let Some(p) = drawing_mode(&block[..end]) {
                drawing = p;
            }
            rest = &block[end + 1..];
            continue;
        }
        // A backslash escape: `\N`, `\n` a line break, `\h` a space.
        let mut chars = at[1..].chars();
        match chars.next() {
            Some('N' | 'n') => {
                if !drawing {
                    out.push('\n');
                }
                rest = &at[2..];
            }
            Some('h') => {
                if !drawing {
                    out.push(' ');
                }
                rest = &at[2..];
            }
            _ => {
                if !drawing {
                    out.push('\\');
                }
                rest = &at[1..];
            }
        }
    }
    if !drawing {
        out.push_str(rest);
    }
    out
}

/// The drawing mode an override block sets, if it sets one: `\p1` (or any
/// scale above 0) on, `\p0` off. The last `\p` in the block holds.
fn drawing_mode(block: &str) -> Option<bool> {
    let mut mode = None;
    for tag in block.split('\\').skip(1) {
        if let Some(n) = tag.strip_prefix('p') {
            let digits: String = n.chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() && digits.len() == n.trim_end().len() {
                mode = Some(!digits.trim_start_matches('0').is_empty());
            }
        }
    }
    mode
}

/// `s` with WebVTT's markup characters escaped, onto `out`.
fn escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &[u8], extra: &[u8]) -> Vec<u8> {
        let mut s = (text.len() as u16).to_be_bytes().to_vec();
        s.extend(text);
        s.extend(extra);
        s
    }

    #[test]
    fn a_timed_text_sample_is_its_text_in_utf8_or_utf16() {
        assert_eq!(
            tx3g(&sample(b"Good morning.", b"\0\0\0\x0cstyl\0\0\0\0")),
            "Good morning."
        );
        let utf16: Vec<u8> = [0xFE, 0xFF, 0, b'O', 0, b'k'].to_vec();
        assert_eq!(tx3g(&sample(&utf16, b"")), "Ok");
        assert_eq!(tx3g(&[0, 0]), "");
        assert_eq!(tx3g(&[0]), "");
        // A length past the sample, and bytes that are not UTF-8.
        assert_eq!(tx3g(&[0, 200, b'h', 0xFF, b'i']), "h\u{FFFD}i");
    }

    #[test]
    fn a_webvtt_sample_holds_a_cue_per_vttc_box() {
        let bx = |k: &[u8; 4], body: &[u8]| {
            let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            b.extend(k);
            b.extend(body);
            b
        };
        let cue = |t: &str| {
            bx(
                b"vttc",
                &[bx(b"sttg", b"line:0"), bx(b"payl", t.as_bytes())].concat(),
            )
        };
        let s = [cue("<v Ada>Hello"), bx(b"vtta", b"a note"), cue("Two")].concat();
        let mut steps = 0;
        assert_eq!(wvtt(&s, &mut steps), vec!["<v Ada>Hello", "Two"]);
        assert!(wvtt(&bx(b"vtte", b""), &mut steps).is_empty());
    }

    #[test]
    fn an_ass_event_is_its_words_with_its_speaker_as_a_voice() {
        assert_eq!(
            ass("3,0,Default,Ada Park,0,0,0,,{\\i1}Good{\\i0} morning,\\Nall.").as_deref(),
            Some("<v Ada Park>Good morning,\nall.")
        );
        // Commas in the text are the text's; markup characters are escaped.
        assert_eq!(
            ass("1,0,Default,,0,0,0,,a, b <c> & d\\hend").as_deref(),
            Some("a, b &lt;c&gt; &amp; d end")
        );
        // A shape drawn is not words; text after it is.
        assert_eq!(
            ass("1,0,Default,,0,0,0,,{\\p1}m 0 0 l 10 0{\\p0}Sign").as_deref(),
            Some("Sign")
        );
        assert_eq!(
            ass("1,0,Default,,0,0,0,,{\\an8 unclosed").as_deref(),
            Some("{\\an8 unclosed")
        );
        assert_eq!(ass("not an event"), None);
    }
}
