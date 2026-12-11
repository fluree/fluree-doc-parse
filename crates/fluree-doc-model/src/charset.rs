//! The encoding of text that does not say which it is.
//!
//! A text file, a CSV or a subtitle file has no place to declare its
//! encoding, and a web page may not use the one it has. Each reader takes a
//! byte-order mark first, and UTF-8 where the bytes are valid UTF-8: text
//! in a legacy encoding that uses any byte above ASCII is almost never valid
//! UTF-8 by accident. What is left is a legacy encoding nothing names, and
//! reading it as Windows-1252, the commonest, garbles Cyrillic, Central
//! European, Greek or CJK text with no warning: `Привет` comes out as
//! `Ïðèâåò`.
//!
//! [`decode_undeclared`] guesses it instead, with chardetng, the detector
//! Firefox runs on pages that declare no encoding: it scores the bytes
//! against each legacy encoding a browser supports by how text in that
//! encoding's languages is written (which letters follow which, where
//! case changes), and keeps the likeliest. Western European text, the case
//! the readers had right, still comes out as Windows-1252, which is also
//! what ISO-8859-1 is read as (browsers do so, and the curly quotes text
//! labelled Latin-1 holds are Windows-1252's). The guess is that and no
//! more: a short text in one of the encodings that share most of their
//! letters (ISO-8859-2 and Windows-1250) may be taken for its neighbour.

/// How much of a text is looked at to guess its encoding: more costs time
/// and seldom changes the guess.
pub const SNIFF_BYTES: usize = 256 << 10;

/// The text of `bytes`, which have no byte-order mark, are not UTF-8 and
/// declare no encoding: decoded by the encoding their first
/// [`SNIFF_BYTES`] most likely are in (Windows-1252 where nothing is
/// likelier). Bytes no encoding maps become U+FFFD, as a browser shows
/// them.
pub fn decode_undeclared(bytes: &[u8]) -> String {
    guess(bytes)
        .decode_without_bom_handling(bytes)
        .0
        .into_owned()
}

/// The encoding [`decode_undeclared`] decodes `bytes` by.
fn guess(bytes: &[u8]) -> &'static encoding_rs::Encoding {
    let head = &bytes[..bytes.len().min(SNIFF_BYTES)];
    // ISO-2022-JP is seven-bit, so valid UTF-8, and never reaches here.
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(head, head.len() == bytes.len());
    // No top-level domain to go by; the bytes are known not to be UTF-8.
    detector.guess(None, chardetng::Utf8Detection::Deny)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(text: &str, enc: &'static encoding_rs::Encoding) -> Vec<u8> {
        let (bytes, _, unmappable) = enc.encode(text);
        assert!(!unmappable, "{text} in {}", enc.name());
        bytes.into_owned()
    }

    #[test]
    fn western_european_text_stays_windows_1252() {
        // Curly quotes and a euro sign: Windows-1252's own bytes.
        let text = "The caf\u{e9}\u{2019}s \u{201c}menu\u{201d} costs 12 \u{20ac} \u{2014} \
                    cr\u{e8}me br\u{fb}l\u{e9}e included.";
        let bytes = encoded(text, encoding_rs::WINDOWS_1252);
        assert_eq!(decode_undeclared(&bytes), text);
        // Latin-1's letters are the same bytes.
        let latin1 = b"D\xe9j\xe0 vu, na\xefve fa\xe7ade, \xfcber Stra\xdfe";
        assert_eq!(
            decode_undeclared(latin1),
            "Déjà vu, naïve façade, über Straße"
        );
    }

    #[test]
    fn cyrillic_greek_and_central_european_text_is_read_as_written() {
        for (text, enc) in [
            (
                "Привет, мир! Это проверка кодировки текста без объявленной кодировки.",
                encoding_rs::WINDOWS_1251,
            ),
            (
                "Γειά σου κόσμε! Αυτό είναι ένα κείμενο χωρίς δηλωμένη κωδικοποίηση.",
                encoding_rs::WINDOWS_1253,
            ),
            (
                "Příliš žluťoučký kůň úpěl ďábelské ódy. Zažloutlý kůň v řece.",
                encoding_rs::WINDOWS_1250,
            ),
        ] {
            let bytes = encoded(text, enc);
            assert_eq!(decode_undeclared(&bytes), text, "{}", enc.name());
        }
    }

    #[test]
    fn japanese_text_is_read_as_written() {
        let text = "これは文字コードを宣言していない日本語のテキストです。東京で会議を開きます。";
        for enc in [encoding_rs::SHIFT_JIS, encoding_rs::EUC_JP] {
            let bytes = encoded(text, enc);
            assert_eq!(decode_undeclared(&bytes), text, "{}", enc.name());
        }
    }
}
