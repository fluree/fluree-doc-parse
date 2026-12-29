//! Languages as containers declare them, compared by the language they
//! name: an ISO 639-2 code, bibliographic (`fre`) or terminological
//! (`fra`), an ISO 639-1 code (`fr`), or a BCP 47 tag (`fr-CA`), which
//! Matroska's `LanguageBCP47` and an ISO base media file's `elng` hold.
//!
//! Two declarations name the same language when their primary subtags
//! do, once each is brought to its three-letter terminological code: `en`,
//! `eng` and `en-GB` are English, `ger` and `de-AT` German. A region or a
//! script is not compared: `pt-BR` speech is Portuguese, and so is a
//! `pt-PT` subtitle of it, closer than any model's guess would be.

/// ISO 639-1 codes and their ISO 639-2/T codes, with the bibliographic
/// code where it differs: every two-letter code ISO 639-1 lists.
const CODES: &[(&str, &str, &str)] = &[
    ("aa", "aar", ""),
    ("ab", "abk", ""),
    ("ae", "ave", ""),
    ("af", "afr", ""),
    ("ak", "aka", ""),
    ("am", "amh", ""),
    ("an", "arg", ""),
    ("ar", "ara", ""),
    ("as", "asm", ""),
    ("av", "ava", ""),
    ("ay", "aym", ""),
    ("az", "aze", ""),
    ("ba", "bak", ""),
    ("be", "bel", ""),
    ("bg", "bul", ""),
    ("bi", "bis", ""),
    ("bm", "bam", ""),
    ("bn", "ben", ""),
    ("bo", "bod", "tib"),
    ("br", "bre", ""),
    ("bs", "bos", ""),
    ("ca", "cat", ""),
    ("ce", "che", ""),
    ("ch", "cha", ""),
    ("co", "cos", ""),
    ("cr", "cre", ""),
    ("cs", "ces", "cze"),
    ("cu", "chu", ""),
    ("cv", "chv", ""),
    ("cy", "cym", "wel"),
    ("da", "dan", ""),
    ("de", "deu", "ger"),
    ("dv", "div", ""),
    ("dz", "dzo", ""),
    ("ee", "ewe", ""),
    ("el", "ell", "gre"),
    ("en", "eng", ""),
    ("eo", "epo", ""),
    ("es", "spa", ""),
    ("et", "est", ""),
    ("eu", "eus", "baq"),
    ("fa", "fas", "per"),
    ("ff", "ful", ""),
    ("fi", "fin", ""),
    ("fj", "fij", ""),
    ("fo", "fao", ""),
    ("fr", "fra", "fre"),
    ("fy", "fry", ""),
    ("ga", "gle", ""),
    ("gd", "gla", ""),
    ("gl", "glg", ""),
    ("gn", "grn", ""),
    ("gu", "guj", ""),
    ("gv", "glv", ""),
    ("ha", "hau", ""),
    ("he", "heb", ""),
    ("hi", "hin", ""),
    ("ho", "hmo", ""),
    ("hr", "hrv", ""),
    ("ht", "hat", ""),
    ("hu", "hun", ""),
    ("hy", "hye", "arm"),
    ("hz", "her", ""),
    ("ia", "ina", ""),
    ("id", "ind", ""),
    ("ie", "ile", ""),
    ("ig", "ibo", ""),
    ("ii", "iii", ""),
    ("ik", "ipk", ""),
    ("io", "ido", ""),
    ("is", "isl", "ice"),
    ("it", "ita", ""),
    ("iu", "iku", ""),
    ("ja", "jpn", ""),
    ("jv", "jav", ""),
    ("ka", "kat", "geo"),
    ("kg", "kon", ""),
    ("ki", "kik", ""),
    ("kj", "kua", ""),
    ("kk", "kaz", ""),
    ("kl", "kal", ""),
    ("km", "khm", ""),
    ("kn", "kan", ""),
    ("ko", "kor", ""),
    ("kr", "kau", ""),
    ("ks", "kas", ""),
    ("ku", "kur", ""),
    ("kv", "kom", ""),
    ("kw", "cor", ""),
    ("ky", "kir", ""),
    ("la", "lat", ""),
    ("lb", "ltz", ""),
    ("lg", "lug", ""),
    ("li", "lim", ""),
    ("ln", "lin", ""),
    ("lo", "lao", ""),
    ("lt", "lit", ""),
    ("lu", "lub", ""),
    ("lv", "lav", ""),
    ("mg", "mlg", ""),
    ("mh", "mah", ""),
    ("mi", "mri", "mao"),
    ("mk", "mkd", "mac"),
    ("ml", "mal", ""),
    ("mn", "mon", ""),
    ("mr", "mar", ""),
    ("ms", "msa", "may"),
    ("mt", "mlt", ""),
    ("my", "mya", "bur"),
    ("na", "nau", ""),
    ("nb", "nob", ""),
    ("nd", "nde", ""),
    ("ne", "nep", ""),
    ("ng", "ndo", ""),
    ("nl", "nld", "dut"),
    ("nn", "nno", ""),
    ("no", "nor", ""),
    ("nr", "nbl", ""),
    ("nv", "nav", ""),
    ("ny", "nya", ""),
    ("oc", "oci", ""),
    ("oj", "oji", ""),
    ("om", "orm", ""),
    ("or", "ori", ""),
    ("os", "oss", ""),
    ("pa", "pan", ""),
    ("pi", "pli", ""),
    ("pl", "pol", ""),
    ("ps", "pus", ""),
    ("pt", "por", ""),
    ("qu", "que", ""),
    ("rm", "roh", ""),
    ("rn", "run", ""),
    ("ro", "ron", "rum"),
    ("ru", "rus", ""),
    ("rw", "kin", ""),
    ("sa", "san", ""),
    ("sc", "srd", ""),
    ("sd", "snd", ""),
    ("se", "sme", ""),
    ("sg", "sag", ""),
    ("si", "sin", ""),
    ("sk", "slk", "slo"),
    ("sl", "slv", ""),
    ("sm", "smo", ""),
    ("sn", "sna", ""),
    ("so", "som", ""),
    ("sq", "sqi", "alb"),
    ("sr", "srp", ""),
    ("ss", "ssw", ""),
    ("st", "sot", ""),
    ("su", "sun", ""),
    ("sv", "swe", ""),
    ("sw", "swa", ""),
    ("ta", "tam", ""),
    ("te", "tel", ""),
    ("tg", "tgk", ""),
    ("th", "tha", ""),
    ("ti", "tir", ""),
    ("tk", "tuk", ""),
    ("tl", "tgl", ""),
    ("tn", "tsn", ""),
    ("to", "ton", ""),
    ("tr", "tur", ""),
    ("ts", "tso", ""),
    ("tt", "tat", ""),
    ("tw", "twi", ""),
    ("ty", "tah", ""),
    ("ug", "uig", ""),
    ("uk", "ukr", ""),
    ("ur", "urd", ""),
    ("uz", "uzb", ""),
    ("ve", "ven", ""),
    ("vi", "vie", ""),
    ("vo", "vol", ""),
    ("wa", "wln", ""),
    ("wo", "wol", ""),
    ("xh", "xho", ""),
    ("yi", "yid", ""),
    ("yo", "yor", ""),
    ("za", "zha", ""),
    ("zh", "zho", "chi"),
    ("zu", "zul", ""),
    // Withdrawn two-letter codes still written.
    ("iw", "heb", ""),
    ("in", "ind", ""),
    ("ji", "yid", ""),
    ("jw", "jav", ""),
    ("mo", "ron", ""),
];

/// The language a declaration names, as its three-letter ISO 639-2/T code
/// in lower case; `None` where it names none: empty, `und`
/// (undetermined), `mul` (several), `zxx` (no linguistic content), `mis`
/// (not coded), or not shaped as a code.
pub(crate) fn key(declared: &str) -> Option<String> {
    let primary = declared
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    if matches!(primary.as_str(), "und" | "mul" | "zxx" | "mis") {
        return None;
    }
    let found = CODES
        .iter()
        .find(|(one, t, b)| *one == primary || *t == primary || (!b.is_empty() && *b == primary));
    match found {
        Some((_, t, _)) => Some((*t).to_string()),
        // A three-letter code no two-letter one stands for (`fil`, `yue`):
        // itself. A two-letter one not listed names nothing known.
        None if primary.len() == 3 => Some(primary),
        None => None,
    }
}

/// The same language by its two-letter ISO 639-1 code, where it has one.
pub(crate) fn short(declared: &str) -> Option<String> {
    let key = key(declared)?;
    let one = CODES
        .iter()
        .find(|(_, t, _)| *t == key)
        .map(|(one, ..)| *one);
    Some(one.map_or(key, String::from))
}

/// Both declarations name a language, and the same one.
pub fn same_language(a: &str, b: &str) -> bool {
    matches!((key(a), key(b)), (Some(x), Some(y)) if x == y)
}

/// The languages QuickTime numbers rather than codes (an `mdhd` language
/// under 0x400), as ISO 639-2/T, for the first codes of Apple's list.
const MAC: &[&str] = &[
    "eng", "fra", "deu", "ita", "nld", "swe", "spa", "dan", "por", "nor", "heb", "jpn", "ara",
    "fin", "ell", "isl", "mlt", "tur", "hrv", "zho", "urd", "hin", "tha", "kor",
];

/// An `mdhd` language: three letters packed five bits each, offset by
/// 0x60; or, under 0x400, a QuickTime language number. `None` for `und`,
/// for QuickTime's "unspecified" (0x7FFF), and for anything else that
/// names no language.
pub(crate) fn mdhd(packed: u16) -> Option<String> {
    if packed == 0x7FFF {
        return None;
    }
    if packed < 0x400 {
        return MAC.get(usize::from(packed)).map(|s| (*s).to_string());
    }
    let letters: String = [10u16, 5, 0]
        .iter()
        .map(|shift| (((packed >> shift) & 0x1F) as u8 + 0x60) as char)
        .collect();
    letters
        .bytes()
        .all(|b| b.is_ascii_lowercase())
        .then_some(letters)
        .filter(|l| key(l).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_is_one_however_it_is_written() {
        for (a, b) in [
            ("eng", "en"),
            ("en-GB", "eng"),
            ("fre", "fra"),
            ("fr-CA", "fre"),
            ("ger", "de-AT"),
            ("chi", "zh-Hant"),
            ("iw", "heb"),
            ("pt_BR", "por"),
            ("FIL", "fil"),
        ] {
            assert!(same_language(a, b), "{a} {b}");
        }
        for (a, b) in [("eng", "fra"), ("und", "und"), ("", "eng"), ("mul", "mul")] {
            assert!(!same_language(a, b), "{a} {b}");
        }
        assert_eq!(key("zz"), None);
        assert_eq!(key("e1g"), None);
    }

    #[test]
    fn an_mdhd_language_is_unpacked_or_numbered() {
        assert_eq!(mdhd(0x15C7).as_deref(), Some("eng"));
        assert_eq!(mdhd(0x1A41).as_deref(), Some("fra"));
        assert_eq!(mdhd(0x55C4), None);
        assert_eq!(mdhd(0x7FFF), None);
        assert_eq!(mdhd(1).as_deref(), Some("fra"));
        assert_eq!(mdhd(0x3FF), None);
    }
}
