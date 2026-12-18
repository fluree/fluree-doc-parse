//! The language a document is written in, guessed from its text: what a
//! model is told to write a description of its pictures in
//! (`fluree_doc_image::describe`), where the caller names none.
//!
//! A guess, not a classifier: the words a language cannot write a sentence
//! without (its articles, prepositions, pronouns and auxiliaries) counted
//! in the first words of the text, and the language with most of them
//! taken if they are a good share of the words and well ahead of the next
//! language's. Scripts that belong to one language (Japanese kana, Korean
//! hangul, Greek, Hebrew, Thai) are told by their letters. A text too short,
//! mixed, or in a language not listed has no guess: the model is then asked
//! for the language of the text the picture shows.

/// Most words read: a document's language shows in its first pages, and a
/// guess must not cost a pass over a book.
const MOST_WORDS: usize = 5_000;

/// Least words for a guess: under it, a title and a few labels, too few to
/// tell English from Dutch.
const LEAST_WORDS: usize = 20;

/// Least share of the words read that the winning language's function
/// words must be: running prose in any of the languages listed has a third
/// or more; a list of names or numbers has few.
const LEAST_SHARE: f64 = 0.12;

/// How far ahead of the next language the winner must be: the languages
/// listed share some words (`a`, `in`, `de`, `la`), and a text that is as
/// much one as another is mixed, or none of them.
const LEAD: f64 = 1.5;

/// Function words, lowercase, each language's own. Words two languages
/// share count for both, which [`LEAD`] allows for.
const WORDS: &[(&str, &[&str])] = &[
    (
        "English",
        &[
            "the", "and", "of", "to", "is", "that", "it", "for", "with", "as", "was", "on", "are",
            "be", "this", "by", "from", "which", "have", "has", "not", "or", "but", "were", "they",
            "their", "will", "would", "an", "at",
        ],
    ),
    (
        "French",
        &[
            "le", "la", "les", "et", "des", "du", "un", "une", "est", "que", "qui", "dans", "pour",
            "pas", "sur", "au", "aux", "avec", "ce", "cette", "sont", "par", "il", "elle", "nous",
            "vous", "ne", "plus", "mais", "ou",
        ],
    ),
    (
        "German",
        &[
            "der", "die", "das", "und", "ist", "nicht", "mit", "den", "dem", "von", "zu", "ein",
            "eine", "einer", "auf", "für", "sich", "auch", "es", "wir", "sie", "werden", "wird",
            "im", "bei", "aus", "oder", "nach", "sind", "wie",
        ],
    ),
    (
        "Spanish",
        &[
            "el", "la", "los", "las", "y", "que", "del", "en", "un", "una", "es", "por", "con",
            "para", "se", "no", "su", "sus", "al", "como", "más", "pero", "este", "esta", "son",
            "fue", "ha", "lo", "entre", "también",
        ],
    ),
    (
        "Italian",
        &[
            "il", "lo", "gli", "le", "e", "che", "di", "del", "della", "un", "una", "è", "per",
            "con", "non", "sono", "nel", "nella", "alla", "dei", "delle", "si", "come", "più",
            "ma", "anche", "questo", "questa", "da", "ha",
        ],
    ),
    (
        "Portuguese",
        &[
            "o", "os", "as", "e", "que", "do", "da", "dos", "das", "em", "um", "uma", "é", "não",
            "para", "com", "por", "se", "na", "no", "ao", "mais", "como", "mas", "foi", "são",
            "ser", "sua", "seu", "também",
        ],
    ),
    (
        "Dutch",
        &[
            "de", "het", "een", "en", "van", "is", "dat", "niet", "op", "te", "zijn", "voor",
            "met", "die", "aan", "er", "maar", "ook", "als", "bij", "wordt", "worden", "naar",
            "uit", "dan", "nog", "deze", "heeft", "wij", "hun",
        ],
    ),
    (
        "Polish",
        &[
            "i", "w", "na", "z", "że", "się", "nie", "do", "jest", "to", "jak", "po", "od", "za",
            "ale", "przez", "dla", "są", "lub", "oraz", "który", "która", "które", "tak", "jego",
            "jej", "być", "tylko", "przy", "co",
        ],
    ),
    (
        "Russian",
        &[
            "и",
            "в",
            "не",
            "на",
            "что",
            "с",
            "по",
            "это",
            "как",
            "к",
            "из",
            "для",
            "от",
            "он",
            "она",
            "они",
            "мы",
            "вы",
            "так",
            "его",
            "но",
            "или",
            "был",
            "была",
            "были",
            "уже",
            "только",
            "также",
            "при",
            "все",
        ],
    ),
    (
        "Ukrainian",
        &[
            "і",
            "та",
            "що",
            "не",
            "на",
            "у",
            "в",
            "з",
            "до",
            "як",
            "це",
            "для",
            "від",
            "він",
            "вона",
            "вони",
            "ми",
            "ви",
            "його",
            "але",
            "або",
            "був",
            "була",
            "були",
            "вже",
            "тільки",
            "також",
            "при",
            "усі",
            "які",
        ],
    ),
];

/// The language `text` is written in, by its English name (`French`), as a
/// model is told it; `None` where the text does not say.
pub fn guess(text: &str) -> Option<&'static str> {
    if let Some(script) = by_script(text) {
        return Some(script);
    }
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .take(MOST_WORDS)
        .map(str::to_lowercase)
        .collect();
    if words.len() < LEAST_WORDS {
        return None;
    }
    let mut counts: Vec<(usize, &'static str)> = WORDS
        .iter()
        .map(|(language, list)| {
            let n = words.iter().filter(|w| list.contains(&w.as_str())).count();
            (n, *language)
        })
        .collect();
    counts.sort_by_key(|c| std::cmp::Reverse(c.0));
    let (best, language) = counts[0];
    let next = counts.get(1).map_or(0, |c| c.0);
    let enough = best as f64 >= LEAST_SHARE * words.len() as f64;
    let ahead = best as f64 >= LEAD * next as f64;
    (enough && ahead).then_some(language)
}

/// Most characters of a document's elements read for [`of_elements`]:
/// past [`MOST_WORDS`] words, with room for long words.
const MOST_CHARS: usize = 60_000;

/// The language `elements` are written in ([`guess`]), from the text of
/// the first of them, a model's descriptions left out: the document's own
/// words.
pub fn of_elements(elements: &[crate::Element]) -> Option<&'static str> {
    let mut text = String::new();
    for e in elements.iter().filter(|e| e.kind != crate::DESCRIPTION) {
        let room = MOST_CHARS.saturating_sub(text.len());
        if room == 0 {
            break;
        }
        // An element of a hundred megabytes is not copied whole: only what
        // fits, cut at a character.
        let cut = (e.text.char_indices().map(|(i, _)| i))
            .find(|&i| i >= room)
            .unwrap_or(e.text.len());
        text.push_str(&e.text[..cut]);
        text.push('\n');
    }
    guess(&text)
}

/// The language a script belongs to alone, where most of the text's
/// letters are in one: kana for Japanese (whose kanji are Chinese
/// characters too, so Han alone is Chinese), hangul, Greek, Hebrew, Thai.
fn by_script(text: &str) -> Option<&'static str> {
    let (mut letters, mut kana, mut han, mut hangul, mut greek, mut hebrew, mut thai) =
        (0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    for c in text
        .chars()
        .filter(|c| c.is_alphabetic())
        .take(MOST_WORDS * 4)
    {
        letters += 1;
        match c as u32 {
            0x3040..=0x30FF => kana += 1,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF => han += 1,
            0xAC00..=0xD7AF | 0x1100..=0x11FF => hangul += 1,
            0x0370..=0x03FF => greek += 1,
            0x0590..=0x05FF => hebrew += 1,
            0x0E00..=0x0E7F => thai += 1,
            _ => {}
        }
    }
    if letters < LEAST_WORDS {
        return None;
    }
    let most = |n: usize| n * 2 > letters;
    if kana > 0 && most(kana + han) && kana * 10 >= letters {
        return Some("Japanese");
    }
    [
        (han, "Chinese"),
        (hangul, "Korean"),
        (greek, "Greek"),
        (hebrew, "Hebrew"),
        (thai, "Thai"),
    ]
    .into_iter()
    .find(|&(n, _)| most(n))
    .map(|(_, language)| language)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_prose_is_told_by_its_function_words() {
        let cases = [
            (
                "The committee met on Tuesday to review the budget, and it was agreed that the \
                 report would be published by the end of the month with the figures for this year.",
                "English",
            ),
            (
                "Le comité s'est réuni mardi pour examiner le budget et il a été convenu que le \
                 rapport serait publié à la fin du mois avec les chiffres de cette année pour \
                 les membres qui ne sont pas venus.",
                "French",
            ),
            (
                "Der Ausschuss hat sich am Dienstag getroffen, um den Haushalt zu prüfen, und es \
                 wurde vereinbart, dass der Bericht am Ende des Monats mit den Zahlen für das Jahr \
                 veröffentlicht wird.",
                "German",
            ),
            (
                "El comité se reunió el martes para revisar el presupuesto y se acordó que el \
                 informe se publicaría a finales del mes con las cifras de este año para los \
                 miembros que no estaban.",
                "Spanish",
            ),
            (
                "Il comitato si è riunito martedì per esaminare il bilancio e si è convenuto che \
                 la relazione sarà pubblicata alla fine del mese con le cifre di questo anno per \
                 i membri che non erano presenti.",
                "Italian",
            ),
            (
                "Het comité kwam dinsdag bijeen om de begroting te bekijken en er werd besloten \
                 dat het verslag aan het einde van de maand met de cijfers van dit jaar wordt \
                 gepubliceerd voor de leden die er niet waren.",
                "Dutch",
            ),
        ];
        for (text, language) in cases {
            assert_eq!(guess(text), Some(language), "{text}");
        }
    }

    #[test]
    fn a_script_of_one_language_is_told_by_its_letters() {
        assert_eq!(
            guess("委員会は火曜日に会合を開き、予算を検討しました。報告書は月末に公表されます。"),
            Some("Japanese")
        );
        assert_eq!(
            guess("委员会周二开会审查预算，并同意在月底公布报告和今年的数字。"),
            Some("Chinese")
        );
        assert_eq!(
            guess("위원회는 화요일에 모여 예산을 검토했으며 보고서는 월말에 발표됩니다."),
            Some("Korean")
        );
    }

    #[test]
    fn a_documents_language_is_its_own_words_not_its_descriptions() {
        let p = |text: &str| crate::Element::new("doco:Paragraph", text, "rust", "layout");
        let fr = "Le comité s'est réuni mardi pour examiner le budget et il a été convenu que le \
                  rapport serait publié à la fin du mois avec les chiffres de cette année.";
        let en = "A photograph of a harbour at dusk, with the boats moored along the quay and \
                  the lights of the town on the hill behind them, which is the subject of it.";
        let els = vec![
            p(fr),
            crate::Element::description(en, Some("figure-0-1".into()), "vlm"),
        ];
        assert_eq!(of_elements(&els), Some("French"));
        assert_eq!(of_elements(&els[1..]), None);
    }

    #[test]
    fn too_little_text_or_no_prose_has_no_guess() {
        assert_eq!(guess("Revenue by quarter"), None);
        assert_eq!(guess(""), None);
        // A list of names and numbers: few function words.
        let list = (0..40)
            .map(|i| format!("Item{i} Widget Gadget 12.50"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(guess(&list), None);
    }

    #[test]
    fn a_text_half_one_language_and_half_another_has_no_guess() {
        let en = "The committee met on Tuesday to review the budget and it was agreed that the \
                  report would be published by the end of the month.";
        let fr = "Le comité s'est réuni mardi pour examiner le budget et il a été convenu que le \
                  rapport serait publié à la fin du mois pour les membres.";
        assert_eq!(guess(&format!("{en} {fr}")), None);
    }
}
