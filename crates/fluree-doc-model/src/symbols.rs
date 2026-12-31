//! Characters set in Word's symbol fonts, as the Unicode characters they
//! show.
//!
//! Word's Insert Symbol stores a character from Symbol or Wingdings as the
//! font's own code, `<w:sym w:font="Wingdings" w:char="F0E0"/>`, not as a
//! character: the code is a glyph's position in that font, and in any other
//! font it is nothing. Read as text it is lost, and with it an arrow on a
//! pass/fail scale, a `°` or `±` in a limit, or a batch record's check
//! boxes. A run set in one of those fonts is the same: `m` typed in Symbol
//! shows `μ`.
//!
//! A PDF made from Word keeps the same codes: its text map gives a glyph
//! set in Symbol or Wingdings the font's code plus `0xF000`, a private-use
//! character, so `μmole` reads as U+F06D and `mole`, and `=` as U+F03D.
//! The PDF reader maps those by the font's name (see [`pdf_font`]).
//!
//! Symbol is mapped in full. Of the Wingdings, the characters documents
//! actually write with are: arrows, check marks and boxes, bullets, hands,
//! circled numbers. Each goes to the character a reader would search for —
//! `→`, `☐`, `☑` — where Unicode's own mapping of the font names a
//! decorated variant (`🡪`, `🗹`) that means the same.

/// The character a symbol font's code shows, if the font is one of these
/// and the code is mapped. `code` is the font's own code, `0x20`–`0xFF`;
/// Word adds `0xF000` to it, which is stripped here.
pub fn char_for(font: &str, code: u32) -> Option<char> {
    let code = if (0xF000..=0xF0FF).contains(&code) {
        code - 0xF000
    } else {
        code
    };
    if !(0x20..=0xFF).contains(&code) {
        return None;
    }
    let font = font.trim().to_ascii_lowercase();
    let table: &[(u8, char)] = match font.as_str() {
        "symbol" => SYMBOL,
        "wingdings" => WINGDINGS,
        "wingdings 2" => WINGDINGS_2,
        "wp matha" => {
            return (0x21..=0x7E)
                .contains(&code)
                .then(|| WP_MATH_A[(code - 0x21) as usize]);
        }
        "wp greek" => {
            return (0x21..=0x7E)
                .contains(&code)
                .then(|| WP_GREEK[(code - 0x21) as usize]);
        }
        "wp mathb" => WP_MATH_B,
        "wp mathextendeda" => WP_MATH_EXTENDED_A,
        "wp mathextendedb" => WP_MATH_EXTENDED_B,
        "wp typographic" => WP_TYPOGRAPHIC,
        _ => return None,
    };
    table
        .binary_search_by_key(&(code as u8), |&(k, _)| k)
        .ok()
        .map(|i| table[i].1)
}

/// Whether text set in this font is written in its own codes.
pub fn is_symbol_font(font: &str) -> bool {
    matches!(
        font.trim().to_ascii_lowercase().as_str(),
        "symbol" | "wingdings" | "wingdings 2"
    ) || plain_codes(font)
}

/// Whether a font's codes come as plain ASCII, not with Word's `0xF000`
/// added: WordPerfect's fonts, which a PDF's text map, or its encoding,
/// gives as the letters of their codes (`#6 EC` for `≤6 °C`).
pub fn plain_codes(font: &str) -> bool {
    matches!(
        font.trim().to_ascii_lowercase().as_str(),
        "wp matha"
            | "wp greek"
            | "wp mathb"
            | "wp mathextendeda"
            | "wp mathextendedb"
            | "wp typographic"
    )
}

/// The symbol font a PDF's font name is, as [`char_for`] names it: Word
/// writes `SymbolMT`, `Symbol`, `Wingdings-Regular` or `Wingdings2`, and a
/// subset puts a tag before it (`LECFOM+SymbolMT`). Any other font is none,
/// whatever its name begins with.
pub fn pdf_font(name: &str) -> Option<&'static str> {
    let name = name.split_once('+').map_or(name, |(_, n)| n);
    let name = name.split(',').next().unwrap_or(name);
    let mut n: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    while let Some(style) = ["regular", "bold", "italic", "mt", "ps"]
        .iter()
        .find(|s| n.len() > s.len() && n.ends_with(*s))
    {
        n.truncate(n.len() - style.len());
    }
    match n.as_str() {
        "symbol" => Some("symbol"),
        "wingdings" => Some("wingdings"),
        "wingdings2" => Some("wingdings 2"),
        // Some PDFs name the faces by a shortened name: `WPMTHA`, `WPGRCY`.
        "wpmatha" | "wpmtha" => Some("wp matha"),
        "wpgrcy" => Some("wp greek"),
        // WordPerfect's Greek faces, one set in each: `WPGreekHelve`,
        // `WP-GreekCentury`, `WPGreekCourier`.
        n if n.starts_with("wpgreek") => Some("wp greek"),
        "wpmathb" => Some("wp mathb"),
        "wpmathextendeda" => Some("wp mathextendeda"),
        "wpmathextendedb" => Some("wp mathextendedb"),
        "wptypographicsymbols" => Some("wp typographic"),
        _ => None,
    }
}

/// WordPerfect's WP MathA: WordPerfect character set 6 (math and
/// scientific), its characters 0–93 at codes `0x21`–`0x7E`, as libwpd maps
/// the set. Code `#` is `≤`, `E` is `°`, `"` is `±`. Its dot operator
/// (`@`) is read as the centred dot it is drawn as, `·`: WordPerfect
/// documents set it as their lists' bullet.
const WP_MATH_A: [char; 94] = [
    '\u{2212}', '\u{00B1}', '\u{2264}', '\u{2265}', '\u{221D}', '\u{002F}', '\u{2215}', '\u{2216}',
    '\u{00F7}', '\u{2223}', '\u{27E8}', '\u{27E9}', '\u{223C}', '\u{2248}', '\u{2261}', '\u{2208}',
    '\u{2229}', '\u{2225}', '\u{2211}', '\u{221E}', '\u{00AC}', '\u{2192}', '\u{2190}', '\u{2191}',
    '\u{2193}', '\u{2194}', '\u{2195}', '\u{25B8}', '\u{25C2}', '\u{25B4}', '\u{25BE}', '\u{00B7}',
    '\u{00B7}', '\u{2218}', '\u{2219}', '\u{212B}', '\u{00B0}', '\u{00B5}', '\u{203E}', '\u{00D7}',
    '\u{222B}', '\u{220F}', '\u{2213}', '\u{2207}', '\u{2202}', '\u{2032}', '\u{2033}', '\u{2192}',
    '\u{212F}', '\u{2113}', '\u{210F}', '\u{2111}', '\u{211C}', '\u{2118}', '\u{21C4}', '\u{21C6}',
    '\u{21D2}', '\u{21D0}', '\u{21D1}', '\u{21D3}', '\u{21D4}', '\u{21D5}', '\u{2197}', '\u{2198}',
    '\u{2196}', '\u{2199}', '\u{222A}', '\u{2282}', '\u{2283}', '\u{2286}', '\u{2287}', '\u{220D}',
    '\u{2205}', '\u{2308}', '\u{2309}', '\u{230A}', '\u{230B}', '\u{226A}', '\u{226B}', '\u{2220}',
    '\u{2297}', '\u{2295}', '\u{2296}', '\u{2A38}', '\u{2299}', '\u{2227}', '\u{2228}', '\u{22BB}',
    '\u{22A4}', '\u{22A5}', '\u{2312}', '\u{22A2}', '\u{22A3}', '\u{25A1}',
];

/// WordPerfect's Greek faces (WP Greek Helve, Century, Courier):
/// WordPerfect character set 8, its characters 0–93 at codes `0x21`–`0x7E`,
/// as libwpd maps the set. Code `:` is `μ` (U+03BC, the Greek letter the
/// set names), `"` is `α`.
const WP_GREEK: [char; 94] = [
    '\u{0391}', '\u{03B1}', '\u{0392}', '\u{03B2}', '\u{0392}', '\u{03D0}', '\u{0393}', '\u{03B3}',
    '\u{0394}', '\u{03B4}', '\u{0395}', '\u{03B5}', '\u{0396}', '\u{03B6}', '\u{0397}', '\u{03B7}',
    '\u{0398}', '\u{03B8}', '\u{0399}', '\u{03B9}', '\u{039A}', '\u{03BA}', '\u{039B}', '\u{03BB}',
    '\u{039C}', '\u{03BC}', '\u{039D}', '\u{03BD}', '\u{039E}', '\u{03BE}', '\u{039F}', '\u{03BF}',
    '\u{03A0}', '\u{03C0}', '\u{03A1}', '\u{03C1}', '\u{03A3}', '\u{03C3}', '\u{03A3}', '\u{03C2}',
    '\u{03A4}', '\u{03C4}', '\u{03A5}', '\u{03C5}', '\u{03A6}', '\u{03C6}', '\u{03A7}', '\u{03C7}',
    '\u{03A8}', '\u{03C8}', '\u{03A9}', '\u{03C9}', '\u{0386}', '\u{03AC}', '\u{0388}', '\u{03AD}',
    '\u{0389}', '\u{03AE}', '\u{038A}', '\u{03AF}', '\u{03AA}', '\u{03CA}', '\u{038C}', '\u{03CC}',
    '\u{038E}', '\u{03CD}', '\u{03AB}', '\u{03CB}', '\u{038F}', '\u{03CE}', '\u{03B5}', '\u{03D1}',
    '\u{03F0}', '\u{03D6}', '\u{03F1}', '\u{03C2}', '\u{03D2}', '\u{03D5}', '\u{03C9}', '\u{037E}',
    '\u{0387}', '\u{0374}', '\u{0375}', '\u{0384}', '\u{00A8}', '\u{0385}', '\u{1FED}', '\u{1FEF}',
    '\u{1FC0}', '\u{1FBD}', '\u{1FFE}', '\u{037A}', '\u{1FCE}', '\u{1FDE}',
];

/// WordPerfect's WP MathB: the codes whose glyphs the documents that set
/// it were checked against, and no more. Its layout is no set's run in
/// order, as MathA's is, so a code no glyph confirms is left as it reads.
const WP_MATH_B: &[(u8, char)] = &[
    (b'%', '+'),
    (b'&', '\u{2212}'),
    (b'\'', '='),
    (b'(', '\u{2217}'),
];

/// WordPerfect's WP MathExtendedA, as checked against its glyphs: the
/// summation sign, a tall bar, and the bar drawn over a letter (a mean's,
/// `R‾F‾`), read as the overline it draws.
const WP_MATH_EXTENDED_A: &[(u8, char)] = &[(b'&', '\u{203E}'), (b'/', '|'), (b'j', '\u{2211}')];

/// WordPerfect's WP MathExtendedB, as checked against its glyphs.
const WP_MATH_EXTENDED_B: &[(u8, char)] = &[(b'$', '\u{203E}')];

/// WordPerfect's WP TypographicSymbols, as checked against its glyphs: the
/// opening double quote its reference lists open titles with.
const WP_TYPOGRAPHIC: &[(u8, char)] = &[(b'?', '\u{201C}')];

/// Adobe's Symbol encoding.
const SYMBOL: &[(u8, char)] = &[
    (0x20, ' '),
    (0x21, '!'),
    (0x22, '∀'),
    (0x23, '#'),
    (0x24, '∃'),
    (0x25, '%'),
    (0x26, '&'),
    (0x27, '∋'),
    (0x28, '('),
    (0x29, ')'),
    (0x2A, '∗'),
    (0x2B, '+'),
    (0x2C, ','),
    (0x2D, '−'),
    (0x2E, '.'),
    (0x2F, '/'),
    (0x30, '0'),
    (0x31, '1'),
    (0x32, '2'),
    (0x33, '3'),
    (0x34, '4'),
    (0x35, '5'),
    (0x36, '6'),
    (0x37, '7'),
    (0x38, '8'),
    (0x39, '9'),
    (0x3A, ':'),
    (0x3B, ';'),
    (0x3C, '<'),
    (0x3D, '='),
    (0x3E, '>'),
    (0x3F, '?'),
    (0x40, '≅'),
    (0x41, 'Α'),
    (0x42, 'Β'),
    (0x43, 'Χ'),
    (0x44, 'Δ'),
    (0x45, 'Ε'),
    (0x46, 'Φ'),
    (0x47, 'Γ'),
    (0x48, 'Η'),
    (0x49, 'Ι'),
    (0x4A, 'ϑ'),
    (0x4B, 'Κ'),
    (0x4C, 'Λ'),
    (0x4D, 'Μ'),
    (0x4E, 'Ν'),
    (0x4F, 'Ο'),
    (0x50, 'Π'),
    (0x51, 'Θ'),
    (0x52, 'Ρ'),
    (0x53, 'Σ'),
    (0x54, 'Τ'),
    (0x55, 'Υ'),
    (0x56, 'ς'),
    (0x57, 'Ω'),
    (0x58, 'Ξ'),
    (0x59, 'Ψ'),
    (0x5A, 'Ζ'),
    (0x5B, '['),
    (0x5C, '∴'),
    (0x5D, ']'),
    (0x5E, '⊥'),
    (0x5F, '_'),
    (0x60, '‾'),
    (0x61, 'α'),
    (0x62, 'β'),
    (0x63, 'χ'),
    (0x64, 'δ'),
    (0x65, 'ε'),
    (0x66, 'φ'),
    (0x67, 'γ'),
    (0x68, 'η'),
    (0x69, 'ι'),
    (0x6A, 'ϕ'),
    (0x6B, 'κ'),
    (0x6C, 'λ'),
    (0x6D, 'μ'),
    (0x6E, 'ν'),
    (0x6F, 'ο'),
    (0x70, 'π'),
    (0x71, 'θ'),
    (0x72, 'ρ'),
    (0x73, 'σ'),
    (0x74, 'τ'),
    (0x75, 'υ'),
    (0x76, 'ϖ'),
    (0x77, 'ω'),
    (0x78, 'ξ'),
    (0x79, 'ψ'),
    (0x7A, 'ζ'),
    (0x7B, '{'),
    (0x7C, '|'),
    (0x7D, '}'),
    (0x7E, '∼'),
    (0xA0, '€'),
    (0xA1, 'ϒ'),
    (0xA2, '′'),
    (0xA3, '≤'),
    (0xA4, '⁄'),
    (0xA5, '∞'),
    (0xA6, 'ƒ'),
    (0xA7, '♣'),
    (0xA8, '♦'),
    (0xA9, '♥'),
    (0xAA, '♠'),
    (0xAB, '↔'),
    (0xAC, '←'),
    (0xAD, '↑'),
    (0xAE, '→'),
    (0xAF, '↓'),
    (0xB0, '°'),
    (0xB1, '±'),
    (0xB2, '″'),
    (0xB3, '≥'),
    (0xB4, '×'),
    (0xB5, '∝'),
    (0xB6, '∂'),
    (0xB7, '•'),
    (0xB8, '÷'),
    (0xB9, '≠'),
    (0xBA, '≡'),
    (0xBB, '≈'),
    (0xBC, '…'),
    (0xBD, '⏐'),
    (0xBE, '⎯'),
    (0xBF, '↵'),
    (0xC0, 'ℵ'),
    (0xC1, 'ℑ'),
    (0xC2, 'ℜ'),
    (0xC3, '℘'),
    (0xC4, '⊗'),
    (0xC5, '⊕'),
    (0xC6, '∅'),
    (0xC7, '∩'),
    (0xC8, '∪'),
    (0xC9, '⊃'),
    (0xCA, '⊇'),
    (0xCB, '⊄'),
    (0xCC, '⊂'),
    (0xCD, '⊆'),
    (0xCE, '∈'),
    (0xCF, '∉'),
    (0xD0, '∠'),
    (0xD1, '∇'),
    (0xD2, '®'),
    (0xD3, '©'),
    (0xD4, '™'),
    (0xD5, '∏'),
    (0xD6, '√'),
    (0xD7, '⋅'),
    (0xD8, '¬'),
    (0xD9, '∧'),
    (0xDA, '∨'),
    (0xDB, '⇔'),
    (0xDC, '⇐'),
    (0xDD, '⇑'),
    (0xDE, '⇒'),
    (0xDF, '⇓'),
    (0xE0, '◊'),
    (0xE1, '〈'),
    (0xE2, '®'),
    (0xE3, '©'),
    (0xE4, '™'),
    (0xE5, '∑'),
    (0xE6, '⎛'),
    (0xE7, '⎜'),
    (0xE8, '⎝'),
    (0xE9, '⎡'),
    (0xEA, '⎢'),
    (0xEB, '⎣'),
    (0xEC, '⎧'),
    (0xED, '⎨'),
    (0xEE, '⎩'),
    (0xEF, '⎪'),
    (0xF1, '〉'),
    (0xF2, '∫'),
    (0xF3, '⌠'),
    (0xF4, '⎮'),
    (0xF5, '⌡'),
    (0xF6, '⎞'),
    (0xF7, '⎟'),
    (0xF8, '⎠'),
    (0xF9, '⎤'),
    (0xFA, '⎥'),
    (0xFB, '⎦'),
    (0xFC, '⎫'),
    (0xFD, '⎬'),
    (0xFE, '⎭'),
];

/// Wingdings, the characters documents write with.
const WINGDINGS: &[(u8, char)] = &[
    (0x20, ' '),
    (0x22, '✂'),
    (0x23, '✁'),
    (0x28, '☎'),
    (0x29, '✆'),
    (0x2A, '✉'),
    (0x36, '⌛'),
    (0x3E, '✇'),
    (0x3F, '✍'),
    (0x41, '✌'),
    (0x43, '👍'),
    (0x44, '👎'),
    (0x45, '☜'),
    (0x46, '☞'),
    (0x47, '☝'),
    (0x48, '☟'),
    (0x4A, '☺'),
    (0x4B, '😐'),
    (0x4C, '☹'),
    (0x4D, '💣'),
    (0x4E, '☠'),
    (0x51, '✈'),
    (0x52, '☼'),
    (0x53, '💧'),
    (0x54, '❄'),
    (0x56, '✞'),
    (0x58, '✠'),
    (0x59, '✡'),
    (0x5A, '☪'),
    (0x5B, '☯'),
    (0x5D, '☸'),
    (0x6C, '●'),
    (0x6D, '❍'),
    (0x6E, '■'),
    (0x6F, '□'),
    (0x70, '◻'),
    (0x71, '❑'),
    (0x72, '❒'),
    (0x73, '⬧'),
    (0x74, '⧫'),
    (0x75, '◆'),
    (0x76, '❖'),
    (0x77, '⬥'),
    (0x78, '⌧'),
    (0x7A, '⌘'),
    (0x80, '⓪'),
    (0x81, '①'),
    (0x82, '②'),
    (0x83, '③'),
    (0x84, '④'),
    (0x85, '⑤'),
    (0x86, '⑥'),
    (0x87, '⑦'),
    (0x88, '⑧'),
    (0x89, '⑨'),
    (0x8A, '⑩'),
    (0x8B, '⓿'),
    (0x8C, '❶'),
    (0x8D, '❷'),
    (0x8E, '❸'),
    (0x8F, '❹'),
    (0x90, '❺'),
    (0x91, '❻'),
    (0x92, '❼'),
    (0x93, '❽'),
    (0x94, '❾'),
    (0x95, '❿'),
    (0x9E, '·'),
    (0x9F, '•'),
    (0xA0, '▪'),
    (0xA1, '○'),
    (0xA4, '◉'),
    (0xA5, '◎'),
    (0xA7, '▪'),
    (0xA8, '☐'),
    (0xAA, '✦'),
    (0xAB, '★'),
    (0xAC, '✶'),
    (0xAD, '✴'),
    (0xAE, '✹'),
    (0xAF, '✵'),
    (0xB1, '⌖'),
    (0xB5, '✪'),
    (0xB6, '✰'),
    (0xD5, '⌫'),
    (0xD6, '⌦'),
    (0xD7, '◀'),
    (0xD8, '➢'),
    (0xD9, '▲'),
    (0xDA, '▼'),
    (0xDB, '◁'),
    (0xDC, '▷'),
    (0xDD, '△'),
    (0xDE, '▽'),
    (0xDF, '←'),
    (0xE0, '→'),
    (0xE1, '↑'),
    (0xE2, '↓'),
    (0xE3, '↖'),
    (0xE4, '↗'),
    (0xE5, '↙'),
    (0xE6, '↘'),
    (0xE7, '←'),
    (0xE8, '→'),
    (0xE9, '↑'),
    (0xEA, '↓'),
    (0xEB, '↖'),
    (0xEC, '↗'),
    (0xED, '↙'),
    (0xEE, '↘'),
    (0xEF, '⇦'),
    (0xF0, '⇨'),
    (0xF1, '⇧'),
    (0xF2, '⇩'),
    (0xF3, '⬄'),
    (0xF4, '⇳'),
    (0xF5, '⬀'),
    (0xF6, '⬁'),
    (0xF7, '⬃'),
    (0xF8, '⬂'),
    (0xFB, '✗'),
    (0xFC, '✔'),
    (0xFD, '☒'),
    (0xFE, '☑'),
];

/// Wingdings 2: its check marks and boxes, which forms use for their
/// answers.
const WINGDINGS_2: &[(u8, char)] = &[
    (0x20, ' '),
    (0x4F, '✗'),
    (0x50, '✓'),
    (0x51, '☒'),
    (0x52, '☑'),
    (0x53, '☒'),
    (0x54, '☒'),
    (0x97, '•'),
    (0x98, '●'),
    (0xA3, '☐'),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_sorted_for_lookup() {
        for t in [
            SYMBOL,
            WINGDINGS,
            WINGDINGS_2,
            WP_MATH_B,
            WP_MATH_EXTENDED_A,
            WP_MATH_EXTENDED_B,
            WP_TYPOGRAPHIC,
        ] {
            assert!(t.windows(2).all(|w| w[0].0 < w[1].0));
        }
    }

    #[test]
    fn codes_read_as_what_they_show() {
        assert_eq!(char_for("Wingdings", 0xF0E0), Some('→'));
        assert_eq!(char_for("Wingdings", 0xF0DF), Some('←'));
        assert_eq!(char_for("Wingdings", 0xF0A8), Some('☐'));
        assert_eq!(char_for("Wingdings", 0xF0FE), Some('☑'));
        assert_eq!(char_for("Symbol", 0xF0B0), Some('°'));
        assert_eq!(char_for("Symbol", 0xF0B1), Some('±'));
        assert_eq!(char_for("symbol", 'm' as u32), Some('μ'));
        assert_eq!(char_for("Wingdings 2", 0xF052), Some('☑'));
        assert_eq!(char_for("Arial", 0xF0B0), None);
    }

    #[test]
    fn a_pdf_font_name_is_read_without_its_tag_and_style() {
        for (name, font) in [
            ("SymbolMT", "symbol"),
            ("LECFOM+SymbolMT", "symbol"),
            ("Symbol", "symbol"),
            ("Symbol,Bold", "symbol"),
            ("Wingdings-Regular", "wingdings"),
            ("NXEDYI+Wingdings-Regular", "wingdings"),
            ("Wingdings2", "wingdings 2"),
            ("WP-MathA", "wp matha"),
            ("HNNOLL+WPMathA", "wp matha"),
            ("WP-GreekHelve", "wp greek"),
            ("ABCDEF+WPGreekHelve", "wp greek"),
            ("ABCDEF+WPMTHA", "wp matha"),
            ("ABCDEF+WPGRCY", "wp greek"),
        ] {
            assert_eq!(pdf_font(name), Some(font), "{name}");
        }
        for name in [
            "Arial",
            "SymbolSigns",
            "Wingdings3",
            "MT",
            "AdvMT_SY",
            "Symbola",
            "WP-MathC",
        ] {
            assert_eq!(pdf_font(name), None, "{name}");
        }
        let micro = pdf_font("SymbolMT").and_then(|f| char_for(f, 0xF06D));
        assert_eq!(micro, Some('μ'));
    }

    #[test]
    fn wordperfect_math_codes_are_its_characters() {
        // WordPerfect's codes come plain: `#6 EC` set in WP MathA is `≤6 °C`.
        assert_eq!(char_for("wp matha", '#' as u32), Some('≤'));
        assert_eq!(char_for("wp matha", 'E' as u32), Some('°'));
        assert_eq!(char_for("wp matha", '"' as u32), Some('±'));
        assert_eq!(char_for("wp matha", '!' as u32), Some('−'));
        // Past the set's first 94 characters, nothing is guessed.
        assert_eq!(char_for("wp matha", 0x7F), None);
        assert_eq!(char_for("wp matha", ' ' as u32), None);
        assert!(plain_codes("wp matha"));
        // WordPerfect's Greek: `:g/L` set in WP Greek Helve is `μg/L`.
        assert_eq!(char_for("wp greek", ':' as u32), Some('μ'));
        assert_eq!(char_for("wp greek", '"' as u32), Some('α'));
        assert!(plain_codes("wp greek"));
        // MathB's operators, as their glyphs draw them: `% dry weight ' g`
        // is `% dry weight = g`.
        assert_eq!(char_for("wp mathb", '\'' as u32), Some('='));
        assert_eq!(char_for("wp mathb", '%' as u32), Some('+'));
        assert_eq!(char_for("wp mathb", '&' as u32), Some('−'));
        // A code no glyph confirmed is not guessed.
        assert_eq!(char_for("wp mathb", 'a' as u32), None);
        assert_eq!(char_for("wp mathextendeda", 'j' as u32), Some('∑'));
        assert_eq!(char_for("wp typographic", '?' as u32), Some('“'));
        assert_eq!(pdf_font("WP-MathB"), Some("wp mathb"));
        assert_eq!(pdf_font("ABCDEF+WPMathExtendedA"), Some("wp mathextendeda"));
        assert_eq!(pdf_font("WPTypographicSymbols"), Some("wp typographic"));
        // Word's symbol fonts add 0xF000; their plain codes stay letters.
        assert!(!plain_codes("symbol"));
    }
}
