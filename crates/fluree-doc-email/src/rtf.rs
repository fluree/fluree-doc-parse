//! The compressed RTF a message keeps its formatted body in
//! ([MS-OXRTFCP]).

/// What the window holds before the first byte: the words RTF opens with.
const WINDOW: &[u8; 207] = b"{\\rtf1\\ansi\\mac\\deff0\\deftab720{\\fonttbl;}\
{\\f0\\fnil \\froman \\fswiss \\fmodern \\fscript \\fdecor \
MS Sans SerifSymbolArialTimes New RomanCourier\
{\\colortbl\\red0\\green0\\blue0\r\n\\par \\pard\\plain\\f0\\fs20\\b\\i\\u\\tab\\tx";

/// The RTF `bytes` hold: two lengths, the kind and a checksum, then the RTF
/// as it is, or compressed, each group of eight runs opening with a byte
/// that tells the letters written out from the references back into the last
/// 4,096. `None` for another kind, or a header cut short. One whose runs are
/// cut short is read as far as it goes.
///
/// Two bytes copy at most 17, so what is made is at most nine times what is
/// read, whatever length the header states.
pub fn inflate(bytes: &[u8]) -> Option<Vec<u8>> {
    let (header, runs) = bytes.split_at_checked(16)?;
    match &header[8..12] {
        b"MELA" => return Some(runs.to_vec()),
        b"LZFu" => {}
        _ => return None,
    }
    // The window is the end of what is made, after what it opens with.
    let mut out = WINDOW.to_vec();
    let mut runs = runs.iter().copied();
    'runs: while let Some(group) = runs.next() {
        for bit in 0..8 {
            let Some(first) = runs.next() else {
                break 'runs;
            };
            if group >> bit & 1 == 0 {
                out.push(first);
                continue;
            }
            let Some(second) = runs.next() else {
                break 'runs;
            };
            // A place in the window, which the writer fills in a circle,
            // and how much from there, past the two bytes this takes.
            let place = usize::from(first) << 4 | usize::from(second >> 4);
            let back = out.len().wrapping_sub(place) % 4096;
            // The place written next ends the text.
            if back == 0 {
                break 'runs;
            }
            for _ in 0..usize::from(second & 15) + 2 {
                // A place nothing was written at holds a zero.
                let b = out.len().checked_sub(back).map_or(0, |at| out[at]);
                out.push(b);
            }
        }
    }
    Some(out.split_off(WINDOW.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `runs` under a header of `kind`.
    fn stored(kind: &[u8; 4], runs: &[u8]) -> Vec<u8> {
        [&[0; 8][..], kind, &[0; 4], runs].concat()
    }

    #[test]
    fn the_formats_own_examples_are_read() {
        let runs = b"\x03\x00\x0a\x00rcpg125\x42\x32\x0a\xf3\x20hel\x09\x00\x20bw\x05\xb0ld}\x0a\x80\x0f\xa0";
        let read = inflate(&stored(b"LZFu", runs)).unwrap();
        assert_eq!(read, b"{\\rtf1\\ansi\\ansicpg1252\\pard hello world}\r\n");
        // A reference into what it is itself writing.
        let runs = b"\x41\x00\x04\x20WXYZ\x0d\x6e}\x01\x0e\xb0";
        let read = inflate(&stored(b"LZFu", runs)).unwrap();
        assert_eq!(read, b"{\\rtf1 WXYZWXYZWXYZWXYZWXYZ}");
    }

    #[test]
    fn what_is_not_compressed_rtf_is_none_and_what_is_cut_short_is_kept() {
        assert_eq!(
            inflate(&stored(b"MELA", b"{\\rtf1 a}")).unwrap(),
            b"{\\rtf1 a}"
        );
        assert_eq!(inflate(&stored(b"LZNT", b"{\\rtf1 a}")), None);
        assert_eq!(inflate(&stored(b"LZFu", b"")[..15]), None);
        assert_eq!(inflate(&stored(b"LZFu", b"")).unwrap(), b"");
        // Seven letters of the eight a group opens, then half a reference.
        assert_eq!(
            inflate(&stored(b"LZFu", b"\x80abcdefg\x01")).unwrap(),
            b"abcdefg"
        );
    }

    #[test]
    fn a_small_input_makes_at_most_nine_times_its_size() {
        // References only, each the longest: the bomb of the format.
        let group = [vec![0xFF], [0x00, 0x0F].repeat(8)].concat();
        let runs = group.repeat(1000);
        let read = inflate(&stored(b"LZFu", &runs)).unwrap();
        assert!(read.len() <= 9 * runs.len(), "{}", read.len());
    }
}
