//! The encoding of text that does not say which it is.
//!
//! A text file, a CSV or a subtitle file has no place to declare its
//! encoding, and a web page may not use the one it has. Each reader takes a
//! byte-order mark first, and UTF-8 where the bytes are valid UTF-8: text
//! in a legacy encoding that uses any byte above ASCII is almost never valid
//! UTF-8 by accident. What is left is a legacy encoding nothing names, and
//! reading it as Windows-1252, the commonest, garbles Cyrillic, Greek,
//! Arabic or CJK text with no warning: `Привет` comes out as `Ïðèâåò`.
//!
//! [`decode_undeclared`] asks chardetng, the detector Firefox runs on pages
//! that declare no encoding, which scores the bytes against each legacy
//! encoding a browser supports by which letters follow which. It is made
//! for pages with a lot of text. Given a few accents or a symbol, all an
//! English price list or a Spanish form may hold, it answers with whatever
//! scores a hair better, and `£2.50` is then `Ł2.50`. So its answer is taken
//! only where the text shows enough of the other alphabet ([`shows`]), and
//! Windows-1252 stands otherwise: it is also what ISO-8859-1 is read as, as
//! browsers read it.
//!
//! What that gives:
//!
//! * A script of its own (Cyrillic, Greek, Arabic, Hebrew, Thai, CJK) is told
//!   within a line or two.
//! * Central European, Baltic and Turkish text shares most of its letters
//!   with Western text. Polish, Czech, Latvian, Lithuanian and Turkish are
//!   told from a page or so, Slovak, Croatian and Slovenian from a page in
//!   ISO-8859-2; in Windows-1250, Slovak half the time (4 of 8), Croatian
//!   and Slovenian never. A shorter text reads as Windows-1252 (`³` for
//!   `ł`), and so does most Hungarian and Romanian, which have few letters
//!   of their own (measured in `docs/inputs/office-and-web.md`).
//! * Two encodings that share most of their letters (ISO-8859-2 and
//!   Windows-1250) may be taken for each other.
//! * Western text reads as Windows-1252, Icelandic and Dutch too, whose
//!   `ð`, `þ` and `ï` the detector may score as Central European letters:
//!   another Latin alphabet is taken only where its text reads as one
//!   language's words more often than in Windows-1252. Portuguese and
//!   Icelandic too, whose `ã`, `õ`, `ð` and `ý` are Windows-1258's `ă`,
//!   `ơ`, `đ` and `ư`: Vietnamese is taken only where three of those show.

use encoding_rs::{Encoding, WINDOWS_1252};
use std::collections::HashSet;

/// How much of a text is looked at to guess its encoding, from its first
/// byte above ASCII on: more costs time and seldom changes the guess.
pub const SNIFF_BYTES: usize = 256 << 10;

/// The text of `bytes`, which have no byte-order mark, are not UTF-8 and
/// declare no encoding: decoded as Windows-1252, or by the encoding their
/// text shows it is in (see the module's description). Bytes no encoding
/// maps become U+FFFD, as a browser shows them.
pub fn decode_undeclared(bytes: &[u8]) -> String {
    guess(bytes)
        .decode_without_bom_handling(bytes)
        .0
        .into_owned()
}

/// The UTF-16 a document of markup (XML, a web page) is in where it opens
/// with a tag written in it, with no byte-order mark: `<?xml` is
/// `<\0?\0x\0m\0l\0` little-endian and `\0<\0?\0x\0m\0l` big-endian. Text in
/// an 8-bit encoding holds no NUL.
pub fn markup_utf16(bytes: &[u8]) -> Option<&'static Encoding> {
    let ascii = |b: u8| b.is_ascii() && b != 0;
    match bytes {
        [b'<', 0, c, 0, ..] if ascii(*c) => Some(encoding_rs::UTF_16LE),
        [0, b'<', 0, c, ..] if ascii(*c) => Some(encoding_rs::UTF_16BE),
        _ => None,
    }
}

/// The encoding an XML document's declaration names (`<?xml version="1.0"
/// encoding="ISO-8859-2"?>`), for bytes found not to be UTF-8: so UTF-8, by
/// whichever of its labels (`utf8` too), is none, nor is UTF-16, which
/// bytes cannot declare from inside themselves ([`markup_utf16`] tells it).
/// Labels resolve as browsers resolve them: `iso-8859-1` is Windows-1252.
/// Those a browser reads as a single U+FFFD (`replacement`, `ISO-2022-KR`,
/// `HZ-GB-2312`), as nothing to decode by, are none either.
///
/// The declaration is taken past whitespace before it, as a file is told to
/// be XML past it: one that opens with a line end is no less in the
/// encoding it names.
pub fn xml_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = &bytes[..bytes.len().min(256)];
    let head = head.trim_ascii_start();
    let end = head.windows(2).position(|w| w == b"?>")?;
    let declaration = head[..end].strip_prefix(b"<?xml")?.to_ascii_lowercase();
    let at = declaration.windows(8).position(|w| w == b"encoding")? + 8;
    let label: Vec<u8> = declaration[at..]
        .iter()
        .skip_while(|b| matches!(b, b'=' | b'"' | b'\'' | b' ' | b'\t' | b'\r' | b'\n'))
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
        .copied()
        .collect();
    Encoding::for_label(&label).filter(|e| {
        ![
            encoding_rs::UTF_8,
            encoding_rs::UTF_16LE,
            encoding_rs::UTF_16BE,
            encoding_rs::REPLACEMENT,
        ]
        .contains(e)
    })
}

/// The first `len` bytes of `bytes`, or all of them where there are fewer:
/// less the start of a UTF-8 character the cut splits, where every byte
/// before it is UTF-8. A head cut from a UTF-8 text is then UTF-8, and read
/// as such, not taken for a legacy encoding for its last byte or two.
pub fn head(bytes: &[u8], len: usize) -> &[u8] {
    let head = &bytes[..bytes.len().min(len)];
    match std::str::from_utf8(head) {
        // Cut short, not invalid: no byte after it is wrong, it is missing.
        Err(e) if head.len() < bytes.len() && e.error_len().is_none() => &head[..e.valid_up_to()],
        _ => head,
    }
}

/// The encoding [`decode_undeclared`] decodes `bytes` by.
fn guess(bytes: &[u8]) -> &'static Encoding {
    let (sample, whole) = sample(bytes);
    // ISO-2022-JP is seven-bit, so valid UTF-8, and never reaches here.
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(&sample, whole);
    // No top-level domain to go by; the bytes are known not to be UTF-8.
    let guessed = detector.guess(None, chardetng::Utf8Detection::Deny);
    if guessed != WINDOWS_1252 && shows(&sample, guessed) {
        guessed
    } else {
        WINDOWS_1252
    }
}

/// What of `bytes` says how they are encoded: each different word that holds
/// a byte above ASCII, a space before it, from the first [`SNIFF_BYTES`]
/// that start with one. And whether the last word is whole.
///
/// Once each, as a word set in every row of a table says no more the second
/// time, and the detector adds its score up. A symbol alone (`£` before a
/// price) is no word, and says nothing.
fn sample(bytes: &[u8]) -> (Vec<u8>, bool) {
    // Spaces, digits and most punctuation are below `@`, where no encoding
    // has the second byte of a letter, GB 18030's rarest aside.
    let between = |b: &u8| *b < b'@';
    let first = bytes.iter().position(|b| !b.is_ascii());
    let first = first.unwrap_or(bytes.len());
    let start = bytes[..first]
        .iter()
        .rposition(between)
        .map_or(0, |i| i + 1);
    // A window cut short of its first byte above ASCII would show none.
    let start = start.max(first.saturating_sub(SNIFF_BYTES / 2));
    let end = bytes.len().min(start + SNIFF_BYTES);
    let mut seen = HashSet::new();
    let mut sample = Vec::new();
    for word in bytes[start..end].split(between) {
        if word.len() > 1 && !word.is_ascii() && seen.insert(word) {
            sample.push(b' ');
            sample.extend_from_slice(word);
        }
    }
    (sample, end == bytes.len())
}

/// Whether `sample`'s words show that they are in `enc`, not in
/// Windows-1252. The thresholds are set so that Western text does not pass
/// them, whatever symbols it holds: text in another encoding left as
/// Windows-1252 is as it was before there was a guess, and Western text
/// misread is not.
fn shows(sample: &[u8], enc: &'static Encoding) -> bool {
    let text = enc.decode_without_bom_handling(sample).0;
    if enc == encoding_rs::WINDOWS_1258 {
        let western = WINDOWS_1252.decode_without_bom_handling(sample).0;
        shows_latin(&text, &western, false) && shows_vietnamese(&text)
    } else if LATIN.contains(&enc.name()) {
        let western = WINDOWS_1252.decode_without_bom_handling(sample).0;
        shows_latin(&text, &western, true)
    } else {
        shows_script(&text)
    }
}

/// The encodings of other Latin alphabets, whose letters stand among ASCII's
/// as Western accented letters do.
const LATIN: &[&str] = &[
    "ISO-8859-2",
    "ISO-8859-4",
    "ISO-8859-13",
    "windows-1250",
    "windows-1254",
    "windows-1257",
    "windows-1258",
];

/// Whether `text` shows letters of its own beside `western`, the same bytes
/// read as Windows-1252: enough words that read otherwise, and more than one
/// letter doing so. One letter alone is what a language's own letter taken
/// for another gives (`ñ` for `ń` through a whole Spanish text). A symbol in
/// Windows-1252 counts inside a word only: at its edge it is a quote, a
/// currency or a unit.
///
/// And, where `text` is in an alphabet of [`OTHER_LATIN`] (all but
/// Vietnamese's, `listed`; [`shows_vietnamese`] checks that one), more of its
/// words read as words of one of those languages than read as words of one
/// Western language in Windows-1252.
/// Icelandic read as Windows-1250 shows `đ`, `ţ` and `ć`, letters of three
/// languages, where in Windows-1252 it is Icelandic throughout; a Hungarian
/// text shows a Czech name here and there, and in Windows-1252 `õ` and `û`
/// beside `ü`, of no one language. A word as much of one as of the other
/// (Catalan's `diàleg` is Slovak's `diŕleg`) stays Western.
fn shows_latin(text: &str, western: &str, listed: bool) -> bool {
    let chars: Vec<(char, char)> = text.chars().zip(western.chars()).collect();
    let mut words = HashSet::new();
    let mut letters = HashSet::new();
    for word in chars.split(|(c, _)| !c.is_alphabetic()) {
        let inside = 1..word.len().saturating_sub(1);
        let mut own = word
            .iter()
            .enumerate()
            .filter(|(i, (c, w))| c != w && (is_letter(*w) || inside.contains(i)))
            .flat_map(|(_, (c, _))| c.to_lowercase())
            .peekable();
        if own.peek().is_some() {
            words.insert(word);
            letters.extend(own);
        }
    }
    let enough =
        (letters.len() >= 4 && words.len() >= 8) || (letters.len() >= 2 && words.len() >= 20);
    let other = most(&chars, OTHER_LATIN, other_word);
    let western = most(&chars, WESTERN, western_word);
    enough && (!listed || other > western)
}

/// Whether `text`, guessed to be in Windows-1258, holds at least three of
/// the four letters it has and Windows-1252 has not, as Vietnamese of any
/// length does. Vietnamese is in no list of [`OTHER_LATIN`] (it writes its
/// marks apart from its letters), so this stands in for the Western-language
/// check the other Latin alphabets pass: those four are the bytes of
/// Portuguese's `ã` and `õ` and Icelandic's `ð` and `ý`, and either language,
/// misread, shows two of them.
fn shows_vietnamese(text: &str) -> bool {
    let own: HashSet<char> = text
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| VIETNAMESE.contains(*c))
        .collect();
    own.len() >= 3
}

/// The letters of Windows-1258 that Windows-1252 has not, lowercase.
const VIETNAMESE: &str = "ăđơư";

/// How many words of `chars`, `(guessed, western)` character by character,
/// are words of one of `languages` by `of`: the most for any of them.
fn most<F>(chars: &[(char, char)], languages: &[&str], of: F) -> usize
where
    F: Fn(&str, &[(char, char)]) -> bool,
{
    let words = || chars.split(|(c, _)| !c.is_alphabetic()).map(unquoted);
    let count = |language: &&str| words().filter(|w| of(language, w)).count();
    languages.iter().map(count).max().unwrap_or(0)
}

/// Whether a character of Windows-1252 is a letter of a word: `µ`, `ª` and
/// `º` are letters to Unicode, and in Western text a unit (`µm`) and
/// ordinals (`1ª`, `2º`).
fn is_letter(western: char) -> bool {
    western.is_alphabetic() && !matches!(western, 'µ' | 'ª' | 'º')
}

/// `word`, `(guessed, western)` character by character, but for the
/// symbols Windows-1252 reads at its edges: quotes, currencies and units,
/// letters of the guess (`¿` is `ż`, `£` is `Ł`) that are no letter of the
/// word.
fn unquoted(word: &[(char, char)]) -> &[(char, char)] {
    let letter = |(_, w): &(char, char)| is_letter(*w);
    let start = word.iter().position(letter).unwrap_or(word.len());
    let end = word.iter().rposition(letter).map_or(start, |i| i + 1);
    &word[start..end]
}

/// Whether `word`, `(guessed, western)` character by character, reads as
/// guessed as a word of `language` (one of [`OTHER_LATIN`]): its letters
/// beyond ASCII that language's.
fn other_word(language: &str, word: &[(char, char)]) -> bool {
    word.iter()
        .filter(|(c, _)| !c.is_ascii())
        .flat_map(|(c, _)| c.to_lowercase())
        .all(|l| language.contains(l))
}

/// The letters beyond ASCII of the Western languages Windows-1252 is written
/// in, each language's (Danish's and Norwegian's together), lowercase.
const WESTERN: &[&str] = &[
    "áéíóúýþæöð",       // Icelandic
    "áíóúýæøð",         // Faroese
    "æøåéèêóòô",        // Danish, Norwegian
    "åäöé",             // Swedish
    "äöåšž",            // Finnish
    "äöüß",             // German
    "äöõüšž",           // Estonian
    "áéíóúàèëïöüêç",    // Dutch
    "àâæçéèêëîïôœùûüÿ", // French
    "áéíóúñü",          // Spanish, Galician
    "áâãàçéêíóôõú",     // Portuguese
    "àèéìíîòóùú",       // Italian
    "àçèéíïòóúü",       // Catalan
    "áéíóú",            // Irish
];

/// Whether `word`, `(guessed, western)` character by character, reads in
/// Windows-1252 as a word of `language` (one of [`WESTERN`]): its letters
/// beyond ASCII that language's, and no symbol where the guess has a letter.
fn western_word(language: &str, word: &[(char, char)]) -> bool {
    word.iter().all(|&(c, w)| {
        w.is_ascii()
            || if is_letter(w) {
                w.to_lowercase().all(|l| language.contains(l))
            } else {
                c == w
            }
    })
}

/// The letters beyond ASCII of the languages the other Latin encodings are
/// written in, each language's (Croatian's, Bosnian's and Slovenian's
/// together), lowercase. Vietnamese, in Windows-1258, writes its marks apart
/// from its letters, and is not listed.
const OTHER_LATIN: &[&str] = &[
    "ąćęłńóśźż",         // Polish
    "áčďéěíňóřšťúůýž",   // Czech
    "áäčďéíĺľňóôŕšťúýž", // Slovak
    "áéíóöőúüű",         // Hungarian
    "ăâîșțşţ",           // Romanian
    "čćđšž",             // Croatian, Bosnian, Slovenian
    "ąčęėįšųūž",         // Lithuanian
    "āčēģīķļņšūž",       // Latvian
    "äöõüšž",            // Estonian
    "âçğıîöşûüi\u{307}", // Turkish, `İ` lowercase a dotted `i`
];

/// Whether `text` is written in letters other than Latin: in runs of them,
/// of several different letters. A letter on its own among ASCII ones is
/// what an accented letter read in that script gives (`Señal` as `Seсal`),
/// and is no run.
fn shows_script(text: &str) -> bool {
    let runs: HashSet<&str> = text
        .split(|c: char| !c.is_alphabetic())
        .flat_map(|word| word.split(|c: char| c.is_ascii()))
        .filter(|run| run.chars().nth(1).is_some())
        .collect();
    let letters: HashSet<char> = runs.iter().flat_map(|r| r.chars()).collect();
    letters.len() >= 5
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::*;

    fn encoded(text: &str, enc: &'static Encoding) -> Vec<u8> {
        let (bytes, _, unmappable) = enc.encode(text);
        assert!(!unmappable, "{text} in {}", enc.name());
        bytes.into_owned()
    }

    #[track_caller]
    fn reads_as_written(text: &str, enc: &'static Encoding) {
        let bytes = encoded(text, enc);
        let shown: String = text.chars().take(60).collect();
        assert_eq!(decode_undeclared(&bytes), text, "{}: {shown}", enc.name());
    }

    #[test]
    fn an_xml_declaration_names_the_encoding_but_utf_8_and_utf_16() {
        let declared = |d: &str| xml_encoding(format!("{d}<r>\u{e9}</r>").as_bytes());
        for (declaration, enc) in [
            (
                "<?xml version=\"1.0\" encoding=\"ISO-8859-2\"?>",
                Some(ISO_8859_2),
            ),
            (
                "<?xml version='1.0' encoding='windows-1250'?>",
                Some(WINDOWS_1250),
            ),
            (
                "<?xml version=\"1.0\" ENCODING = \"Shift_JIS\" ?>",
                Some(SHIFT_JIS),
            ),
            (
                "<?xml version=\"1.0\" encoding=\"iso-8859-1\"?>",
                Some(WINDOWS_1252),
            ),
            ("<?xml version=\"1.0\" encoding=\"UTF-8\"?>", None),
            ("<?xml version=\"1.0\" encoding=\"utf8\"?>", None),
            ("<?xml version=\"1.0\" encoding=\"UTF-16\"?>", None),
            ("<?xml version=\"1.0\" encoding=\"x-unknown\"?>", None),
            ("<?xml version=\"1.0\"?>", None),
            ("<r encoding=\"ISO-8859-2\"?>", None),
            (
                "\r\n <?xml version=\"1.0\" encoding=\"ISO-8859-2\"?>",
                Some(ISO_8859_2),
            ),
            ("<?xml version=\"1.0\" encoding=\"replacement\"?>", None),
            ("<?xml version=\"1.0\" encoding=\"ISO-2022-KR\"?>", None),
            ("<?xml version=\"1.0\" encoding=\"HZ-GB-2312\"?>", None),
        ] {
            assert_eq!(declared(declaration), enc, "{declaration}");
        }
        let xml = "<?xml version=\"1.0\"?><r/>";
        let le: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = xml.encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(markup_utf16(&le), Some(UTF_16LE));
        assert_eq!(markup_utf16(&be), Some(UTF_16BE));
        assert_eq!(markup_utf16(xml.as_bytes()), None);
        let page: Vec<u8> = "<html/>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(markup_utf16(&page), Some(UTF_16LE));
        assert_eq!(markup_utf16(b"<\0\0\0"), None);
    }

    #[test]
    fn western_european_text_stays_windows_1252() {
        // Curly quotes and a euro sign: Windows-1252's own bytes.
        let text = "The caf\u{e9}\u{2019}s \u{201c}menu\u{201d} costs 12 \u{20ac} \u{2014} \
                    cr\u{e8}me br\u{fb}l\u{e9}e included.";
        reads_as_written(text, WINDOWS_1252);
        // Latin-1's letters are the same bytes.
        let latin1 = b"D\xe9j\xe0 vu, na\xefve fa\xe7ade, \xfcber Stra\xdfe";
        assert_eq!(
            decode_undeclared(latin1),
            "Déjà vu, naïve façade, über Straße"
        );
    }

    #[test]
    fn western_text_with_few_accents_or_symbols_alone_stays_windows_1252() {
        for text in [
            "item;price\npen;£2.50\n",
            "Tolerance: ±0.1 mm",
            "A 25 µm film at 20 °C",
            "bore Ø 12",
            "total ¥1200",
            "a naïve reader",
            "Señal de tráfico",
            "København Ø",
            "l’œil",
            "¡Hola!",
            "¿Qué?",
            "© 2026 Example Ltd®",
            "§ 12 Abs. 3",
            "½ cup, ¼ cup, ¾ cup",
            "«Oui»",
            "“Yes” – ‘no’ … ™",
            "Müller",
            "Ærø",
            "Þórður Ágústsson",
            "Ação e reação não são opções",
            "Curaçao",
            "Œuvres complètes",
            "L·L: col·lecció",
        ] {
            reads_as_written(text, WINDOWS_1252);
            // Said again and again, it is still the same evidence.
            reads_as_written(&format!("{text}\r\n").repeat(400), WINDOWS_1252);
            // After text that shows nothing.
            let late = format!("{}{text}", "plain words, then ".repeat(400));
            reads_as_written(&late, WINDOWS_1252);
        }
        // A different price on each line.
        let prices: String = (0..400)
            .map(|i| format!("item {i};£{i}.50;±{i} µm\n"))
            .collect();
        reads_as_written(&prices, WINDOWS_1252);
    }

    #[test]
    fn western_text_of_many_accented_words_stays_windows_1252() {
        for text in [
            // Spanish, Portuguese, Danish, Icelandic, French.
            "El año pasado la compañía señaló que el diseño español sería más pequeño; \
             mañana enseñará en Logroño la campaña del otoño, y el niño soñó con montañas.",
            "A direção não autorizou as alterações: as condições das opções são iguais às \
             das ações, e a comissão dará informações à associação até às três.",
            "Københavns Østerbro får nye boliger på åen. Børnene går i skole på Ærø, og \
             æblerne gøres færdige før påske; søndag åbner færgen.",
            "Íslenska þjóðin þráði frið. Það er öðruvísi á Þingvöllum þegar sólin sest og \
             fólkið fer á fætur, því að vorið kemur ávallt síðar í sveitunum við ána.",
            "L’été dernier, le théâtre a été rénové : l’œuvre où l’élève naïf rêve d’être \
             maître à Noël a plu. « Ça ira », répéta-t-il à l’hôtel, près du château.",
        ] {
            reads_as_written(text, WINDOWS_1252);
            reads_as_written(
                &format!("£5 µm ±3 Ø9 ¥7\n{text}\n").repeat(50),
                WINDOWS_1252,
            );
        }
    }

    #[test]
    fn western_text_whose_letters_another_alphabet_has_stays_windows_1252() {
        // Short lines, as an interface's strings or a list of places: the
        // detector scores `ð`, `þ`, `æ` and `ï` as Windows-1250's `đ`, `ţ`,
        // `ć` and `ď`, letters of three languages.
        let icelandic = [
            "Hittítíska, mið\n",
            "Heppnaðar sendingar\n",
            "Armenska, mið\n",
            "%s bæti\n",
            "Súmerska\n",
            "Virkja &hraðatakmarkanir\n",
            "Mið-Aymara\n",
            "Grísk tungumál\n",
            "Uppfærsla fannst\n",
            "Nota þjón sem nú er tengst\n",
            "Suður-Roglai\n",
            "Yupik, miðhluti\n",
            "Nisu, norðvestur\n",
            "Akkadíska\n",
            "Módem\n",
            "Filippínsk tungumál\n",
            "Rómaníska\n",
            "Breskt táknmál\n",
            "Jamaíkanskt táknmál\n",
            "Dakóta\n",
            "Húnaþing vestra\n",
            "Þjóðverjar\n",
            "Hittítíska, mið\n",
            "Heppnaðar sendingar\n",
            "Armenska, mið\n",
            "%s bæti\n",
            "Baga Sobané\n",
            "Súmerska\n",
            "Virkja &hraðatakmarkanir\n",
            "Mið-Aymara\n",
            "Grísk tungumál\n",
            "Uppfærsla fannst\n",
            "Nisu, norðvestur\n",
            "Bolívar Soberano\n",
            "Akkadíska\n",
            "Módem\n",
            "Lyklaborð\n",
            "Fidjí-hindí\n",
            "Nota þjón sem nú er tengst\n",
            "Banda-Mbrès\n",
            "Dakóta\n",
            "Àhàn\n",
            "Suður-Roglai\n",
            "Yupik, miðhluti\n",
            "Himarimã\n",
            "Mnong, suður\n",
            "Tælenskt táknmál\n",
        ];
        let dutch = [
            "%s is geïnstalleerd\n",
            "Ústí nad Labem\n",
            "Oekraïens\n",
            "Békés\n",
            "Järva\n",
            "Caquetá\n",
            "Thái Bình\n",
            "Noord-Sinaï\n",
            "De taalondersteuning kon niet volledig geïnstalleerd worden\n",
            "Húnaþing vestra\n",
            "Code voor server naar cliënt:\n",
            "Corrèze\n",
            "Šakiai\n",
            "Zoundwéogo\n",
            "Phú Yên\n",
            "Afbeeldingsoriëntatie respecteren\n",
            "Of privé-browsen is ingeschakeld\n",
            "Drâa-Tafilalet\n",
            "kan de pas geïnstalleerde versie niet verwijderen\n",
            "Tarrafal de São Nicolau\n",
        ];
        reads_as_written(&icelandic.concat(), WINDOWS_1252);
        reads_as_written(&dutch.concat(), WINDOWS_1252);
    }

    #[test]
    fn text_in_a_script_of_its_own_is_read_as_written() {
        for (text, encodings) in [
            (
                "Совет директоров утвердил годовой отчёт и бюджет на следующий год. \
                 Договор поставки вступает в силу с первого января.",
                &[WINDOWS_1251, KOI8_R, ISO_8859_5, IBM866][..],
            ),
            (
                "Το διοικητικό συμβούλιο ενέκρινε την ετήσια έκθεση και τον προϋπολογισμό \
                 του επόμενου έτους. Η σύμβαση αρχίζει να ισχύει τον Ιανουάριο.",
                &[WINDOWS_1253, ISO_8859_7],
            ),
            (
                "وافق مجلس الإدارة على التقرير السنوي وميزانية العام المقبل. \
                 يبدأ العمل بالعقد في أول يناير.",
                &[WINDOWS_1256, ISO_8859_6],
            ),
            (
                "取締役会は年次報告書と来年度の予算を承認しました。契約は一月一日に発効します。\
                 東京で会議を開きます。",
                &[SHIFT_JIS, EUC_JP],
            ),
            (
                "董事会批准了年度报告和明年的预算。供货合同自一月一日起生效。会议将在北京举行。",
                &[GBK],
            ),
            (
                "董事會批准了年度報告和明年的預算。供貨合約自一月一日起生效。會議將在臺北舉行。",
                &[BIG5],
            ),
            (
                "이사회는 연례 보고서와 내년 예산을 승인했습니다. 공급 계약은 일월 일일부터 \
                 효력이 발생합니다. 회의는 서울에서 열립니다.",
                &[EUC_KR],
            ),
        ] {
            for enc in encodings {
                reads_as_written(text, enc);
            }
        }
    }

    #[test]
    fn central_european_text_of_some_length_is_read_as_written() {
        let polish = "Zarząd spółki zatwierdził roczne sprawozdanie i budżet na przyszły rok. \
            Umowa wchodzi w życie pierwszego stycznia, a płatności będą dokonywane co miesiąc.\n\
            Łódź i Kraków otrzymają środki na remont dróg, które ucierpiały podczas powodzi.\n\
            Mieszkańcy mogą zgłaszać uwagi do końca września; spotkanie odbędzie się w sobotę.\n";
        let czech = "Správní rada schválila výroční zprávu a rozpočet na příští rok. Smlouva \
            nabývá účinnosti prvního ledna a platby budou prováděny měsíčně.\n\
            Město dostane peníze na opravu silnic, které byly poškozeny při povodni.\n\
            Obyvatelé mohou své připomínky posílat do konce září; schůzka se koná v sobotu \
            v budově úřadu, kde bude také výstava o dějinách řeky a lidí, kteří u ní žili.\n\
            Ředitel řekl, že dělníci začnou už v únoru a že práce skončí během několika týdnů.\n";
        for enc in [WINDOWS_1250, ISO_8859_2] {
            reads_as_written(polish, enc);
            reads_as_written(czech, enc);
        }
        // Two lines are enough, though their `ł`, read in Windows-1252, is a
        // symbol in a word otherwise Western.
        let opening: String = polish.split_inclusive('\n').take(2).collect();
        for enc in [WINDOWS_1250, ISO_8859_2] {
            reads_as_written(&opening, enc);
        }
        // A line of it shows too little, and stays what it was.
        let line = encoded("Příští schůze", WINDOWS_1250);
        assert_eq!(guess(&line), WINDOWS_1252);
    }

    #[test]
    fn words_of_a_western_language_as_much_as_of_another_stay_western() {
        // Catalan's `à`, `è`, `ò` and `ï` are ISO-8859-2's Slovak `ŕ`, `č`,
        // `ň` and `ď`, and its `é`, `í`, `ó` and `ú` are the same: each word
        // is as much one language's as the other's.
        let catalan = "diàleg memòria Colòmbia sundanès República Eslovènia Orà \
            deixarà transferència paràmetre francès irlandès gaèlic sòrab països \
            veïns raïm";
        let (bytes, _, _) = WINDOWS_1252.encode(catalan);
        let slovak = ISO_8859_2.decode_without_bom_handling(&bytes).0;
        assert_ne!(slovak, catalan);
        assert!(!shows_latin(&slovak, catalan, true));
        // So too where symbols at their edges, and units and ordinals, are
        // ISO-8859-2's letters (`«` is `Ť`, `¿` is `ż`, `µ` is `ľ`).
        let quoted = "«diàleg» ¿memòria? «Colòmbia» ¿sundanès? 5µm 1ª 2º «República» \
            ¿Eslovènia? «Orà» «deixarà» ¿transferència? «paràmetre» 3µs ¿països? 4º";
        let (bytes, _, _) = WINDOWS_1252.encode(quoted);
        let slovak = ISO_8859_2.decode_without_bom_handling(&bytes).0;
        assert!(!shows_latin(&slovak, quoted, true));
    }

    #[test]
    fn a_symbol_at_the_edge_of_a_word_is_no_letter_of_its_own() {
        // German, and Hungarian more in ISO-8859-2, whose `ő` and `ű` two
        // names show for `õ` and `û`: the symbols about its words, letters
        // there, show nothing more.
        let german = "»Lösche« ©Dateien ¿Löwe? Võru Crûe ±Höhe ¼Möchten ½Grün ¾Tür \
            ®Übung® «Prüfung» ¡Schön! £Öl ¥Bürger";
        let (bytes, _, _) = WINDOWS_1252.encode(german);
        let hungarian = ISO_8859_2.decode_without_bom_handling(&bytes).0;
        assert!(!shows_latin(&hungarian, german, true));
    }

    #[test]
    fn many_words_show_an_alphabet_of_few_letters_of_its_own() {
        // Turkish's own letters beside Windows-1252's are `ı`, `ş` and `ğ`:
        // three, too few in a few words, enough in twenty.
        let turkish = "kışın yağışlı ılık başlık değil şimdi kırık dağ yaşlı ışık \
            sığ karışık soğuk bıçak taşınmış ağaç kaşık doğru yazılı sayışım";
        let (bytes, _, _) = WINDOWS_1254.encode(turkish);
        let western = WINDOWS_1252.decode_without_bom_handling(&bytes).0;
        assert!(shows_latin(turkish, &western, true));
        let few: String = turkish.split(' ').take(8).collect::<Vec<_>>().join(" ");
        let (bytes, _, _) = WINDOWS_1254.encode(&few);
        let western = WINDOWS_1252.decode_without_bom_handling(&bytes).0;
        assert!(!shows_latin(&few, &western, true));
    }

    #[test]
    fn a_dotted_capital_i_is_a_turkish_letter() {
        // Read in Windows-1252, `ı`, `ş`, `ğ` and `İ` are Icelandic's `ý`,
        // `þ`, `ð` and `Ý`: only `ç` is Turkish's alone, and `İ`, whose
        // lowercase is two characters.
        let turkish = "İstanbul İzmir İnsan İdare kışın yağışlı başlık ışık ağaç bıçak";
        let (bytes, _, _) = WINDOWS_1254.encode(turkish);
        let western = WINDOWS_1252.decode_without_bom_handling(&bytes).0;
        assert!(shows_latin(turkish, &western, true));
    }

    #[test]
    fn a_head_cut_within_a_utf8_character_leaves_it_out() {
        let text = "ab中文";
        // Cut one and two bytes into `中`.
        assert_eq!(head(text.as_bytes(), 3), b"ab");
        assert_eq!(head(text.as_bytes(), 4), b"ab");
        assert_eq!(head(text.as_bytes(), 5), "ab中".as_bytes());
        assert_eq!(head(text.as_bytes(), 99), text.as_bytes());
        // What is cut short of nothing is the whole, however it ends.
        assert_eq!(head(b"ab\xe4\xb8", 4), b"ab\xe4\xb8");
        // Bytes that are not UTF-8 before the cut are left as they are.
        assert_eq!(head(b"\xe9t\xe9 \xe4\xb8\xad", 6), b"\xe9t\xe9 \xe4\xb8");
    }

    #[test]
    fn a_word_said_again_is_sampled_once() {
        let (sample, whole) = sample("żółw, żółw; żółw i żółw".as_bytes());
        assert_eq!(sample, " żółw".as_bytes());
        assert!(whole);
    }

    #[test]
    fn vietnamese_is_read_as_written_whatever_its_letters_look_like() {
        // As Windows-1258 writes it: a tone mark apart from its letter
        // wherever the letter with it has no byte of its own.
        let text = "Hô\u{323}i đô\u{300}ng qua\u{309}n tri\u{323} đa\u{303} phê duyê\u{323}t báo cáo thươ\u{300}ng niên và ngân sách cho năm tơ\u{301}i. Hơ\u{323}p đô\u{300}ng cung câ\u{301}p có hiê\u{323}u lư\u{323}c tư\u{300} ngày mô\u{323}t tháng mô\u{323}t, và các khoa\u{309}n thanh toán se\u{303} đươ\u{323}c thư\u{323}c hiê\u{323}n hàng tháng.\nNgươ\u{300}i dân có thê\u{309} gư\u{309}i y\u{301} kiê\u{301}n đê\u{301}n cuô\u{301}i tháng chín; cuô\u{323}c ho\u{323}p se\u{303} diê\u{303}n ra vào thư\u{301} ba\u{309}y ta\u{323}i tru\u{323} sơ\u{309} u\u{309}y ban.\n";
        reads_as_written(text, WINDOWS_1258);
    }

    #[test]
    fn windows_1258_is_taken_only_for_letters_windows_1252_has_not() {
        // Windows-1258's `ă`, `ơ`, `đ` and `ư` are Windows-1252's `ã`, `õ`,
        // `ð` and `ý`: Portuguese misread shows two of them, Icelandic two
        // others, in as many words as it takes.
        let portuguese = "não são mão pão irmão cidadão órgão chão alemão razão \
            ações opções nações lições funções emoções relações noções questões \
            sessões regiões estações condições informações direções eleições";
        let icelandic = "það maður verður síðan aðeins fyrir yfir ýmsir skýrt kýr \
            nýtt lýsa býr sýna hýsa mýri rými þýða kýli frið jörð orð borð \
            garður norður suður";
        for text in [portuguese, icelandic] {
            let (sample, _) = sample(&encoded(text, WINDOWS_1252));
            assert!(!shows(&sample, WINDOWS_1258), "{text}");
            reads_as_written(text, WINDOWS_1252);
        }
        // Vietnamese of a sentence or two shows three of them or all four.
        let text = "Hô\u{323}i đô\u{300}ng qua\u{309}n tri\u{323} đa\u{303} phê duyê\u{323}t \
            báo cáo thươ\u{300}ng niên và ngân sách cho năm tơ\u{301}i.";
        assert!(shows_vietnamese(text));
        assert!(!shows_vietnamese("năm mơ\u{301}i"));
    }

    #[test]
    fn text_is_looked_at_from_its_first_byte_above_ascii() {
        let russian = "Совет директоров утвердил годовой отчёт и бюджет.";
        let late = format!(
            "{}{russian}",
            "GET /index.html 200\n".repeat(SNIFF_BYTES / 10)
        );
        reads_as_written(&late, WINDOWS_1251);
        // One word longer than what is looked at.
        let late = format!("{}{russian}", "x".repeat(2 * SNIFF_BYTES));
        reads_as_written(&late, WINDOWS_1251);
    }

    #[test]
    fn a_text_longer_than_what_is_looked_at_may_be_cut_within_a_character() {
        let sentence = "董事会批准了年度报告和明年的预算";
        for before in ["", "a"] {
            let text = format!("{before}{}", sentence.repeat(SNIFF_BYTES / 16));
            reads_as_written(&text, GBK);
        }
    }

    #[test]
    fn bytes_of_any_kind_are_guessed_in_step_with_their_number() {
        use crate::scaling::assert_linear;
        for piece in [&b"a\xe9"[..], b"\xe9 ", b"\xe9", b"a\xe9\xe8b ", b"\xff@"] {
            // Under what is looked at, for all of it to count.
            assert_linear(
                "a guess",
                SNIFF_BYTES / 64,
                |n| {
                    let mut text = piece.repeat(n / piece.len());
                    text.truncate(n);
                    text
                },
                |text| {
                    let _ = decode_undeclared(text);
                },
            );
        }
    }
}
