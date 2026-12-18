//! Word's list numbering, computed.
//!
//! A clause numbered `9.1.5.` by Word's list numbering holds no number in
//! its text: Word computes it when it lays the page out, from the paragraph's
//! list and level and from every paragraph of that list before it. Read as
//! text alone, the number is gone, and with it the way a reader cites the
//! clause. This module computes it the way Word does, so the reader can put
//! the label at the head of the paragraph where Word shows it.
//!
//! A paragraph is in a list through its own `w:numPr` or through its style's,
//! a style inheriting it from the style it is based on. The list (`w:num`)
//! names an abstract numbering, whose levels (`w:lvl`) give each level's
//! format, its label pattern (`%1.%2.`) and where it starts. Counters belong
//! to the abstract numbering, so two lists drawn from one carry on from each
//! other, unless a list overrides where a level starts. A level's counter
//! restarts when a shallower level advances, unless `w:lvlRestart` says
//! otherwise.

use fluree_doc_model::budget::{text_cost, Budget, TooLarge};
use fluree_doc_ooxml::{attr, local};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;

/// The deepest level Word numbers: `w:ilvl` runs 0 to 8.
const LEVELS: usize = 9;

/// One level of a numbering definition.
#[derive(Debug, Clone, Default)]
struct Level {
    start: u32,
    format: String,
    text: String,
    /// `w:lvlRestart`: restart after the given (1-based) level is used; 0
    /// never restarts. Absent, any shallower level restarts it.
    restart: Option<u32>,
    /// `w:isLgl`: every level's number in this level's label is shown in
    /// decimal, as legal numbering does (`1.1.1` under `I`, `A`).
    legal: bool,
    /// `w:suff`: what follows the label; Word's default is a tab.
    suffix_nothing: bool,
    /// `w:pStyle`: the paragraph style this level is linked to.
    style: Option<String>,
}

/// A list: the abstract numbering it draws on, and the levels it overrides.
#[derive(Debug, Default)]
struct Num {
    /// Which abstract numbering, by its place among them.
    list: usize,
    /// `w:lvlOverride/w:startOverride`: where a level starts in this list.
    starts: HashMap<usize, u32>,
    /// `w:lvlOverride/w:lvl`: a level this list defines for itself.
    levels: HashMap<usize, Level>,
    /// Whether a paragraph was counted in it, which starts it.
    started: bool,
}

/// An abstract numbering: its levels, where the file defines them, and the
/// counters of the lists drawn from it.
#[derive(Debug, Default)]
struct Abstract {
    levels: [Option<Level>; LEVELS],
    counters: [Option<u32>; LEVELS],
}

/// A list a paragraph or a style names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListRef {
    /// `numId` 0: numbering switched off.
    Off,
    /// A list, by its place among them; none where the file defines no such
    /// one.
    Num(Option<usize>),
}

/// What a paragraph style says about numbering, as written on the style.
#[derive(Debug, Clone, Copy, Default)]
struct StyleNum {
    list: Option<ListRef>,
    ilvl: Option<usize>,
    /// The style it is based on, by its place among them.
    based_on: Option<usize>,
}

/// A document's numbering definitions, and the counters a reading keeps.
///
/// Lists, abstract numberings and styles name one another, by names as long
/// as the file makes them: each is given its place among its kind where the
/// file writes its name, and is followed by it from there on.
#[derive(Debug, Default)]
pub struct Numbering {
    abstracts: Vec<Abstract>,
    abstract_ids: HashMap<String, usize>,
    nums: Vec<Num>,
    num_ids: HashMap<String, usize>,
    styles: Vec<StyleNum>,
    style_ids: HashMap<String, usize>,
}

impl Numbering {
    /// Read `numbering.xml` and the numbering `styles.xml` attaches to
    /// paragraph styles. Either may be absent; a document without numbering
    /// numbers nothing.
    pub fn new(numbering_xml: Option<&str>, styles_xml: Option<&str>) -> Self {
        let mut n = Numbering::default();
        if let Some(xml) = numbering_xml {
            n.read_numbering(xml);
        }
        // The lists a style names are those read.
        if let Some(xml) = styles_xml {
            n.read_styles(xml);
        }
        n
    }

    fn list_ref(&self, num_id: &str) -> ListRef {
        match num_id {
            "0" => ListRef::Off,
            id => ListRef::Num(self.num_ids.get(id).copied()),
        }
    }

    /// The place of the style `id`, one that says nothing of numbering where
    /// the file does not define it.
    fn style_at(&mut self, id: String) -> usize {
        place(&mut self.style_ids, &mut self.styles, id)
    }

    /// The place of the abstract numbering `id`, one of no levels where the
    /// file has not defined it: the lists that name it share its counters.
    fn abstract_at(&mut self, id: String) -> usize {
        place(&mut self.abstract_ids, &mut self.abstracts, id)
    }

    fn read_numbering(&mut self, xml: &str) {
        let mut r = Reader::from_str(xml);
        let mut buf = Vec::new();
        // Where a `w:lvl` being read belongs: an abstract numbering, or a
        // list's override.
        let mut in_abstract: Option<usize> = None;
        let mut in_num: Option<usize> = None;
        let mut override_lvl: Option<usize> = None;
        let mut lvl: Option<(usize, Level)> = None;
        loop {
            match r.read_event_into(&mut buf) {
                Err(_) | Ok(Event::Eof) => break,
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local(e.name().as_ref()) {
                    "abstractNum" => {
                        in_abstract = attr(&e, "abstractNumId").map(|id| self.abstract_at(id));
                    }
                    "num" if in_abstract.is_none() => {
                        in_num = attr(&e, "numId").map(|id| {
                            let known = self.num_ids.contains_key(&id);
                            let num = place(&mut self.num_ids, &mut self.nums, id);
                            if !known {
                                self.nums[num].list = self.abstract_at(String::new());
                            }
                            num
                        });
                    }
                    "abstractNumId" => {
                        if let (Some(num), Some(id)) = (in_num, attr(&e, "val")) {
                            self.nums[num].list = self.abstract_at(id);
                        }
                    }
                    "lvlOverride" => {
                        override_lvl = attr(&e, "ilvl").and_then(|v| v.parse().ok());
                    }
                    "startOverride" => {
                        if let (Some(num), Some(l), Some(v)) = (
                            in_num,
                            override_lvl,
                            attr(&e, "val").and_then(|v| v.parse().ok()),
                        ) {
                            self.nums[num].starts.insert(l, v);
                        }
                    }
                    "lvl" => {
                        let ilvl = attr(&e, "ilvl")
                            .and_then(|v| v.parse::<usize>().ok())
                            .or(override_lvl)
                            .unwrap_or(0);
                        lvl = Some((
                            ilvl,
                            Level {
                                start: 1,
                                format: "decimal".into(),
                                ..Level::default()
                            },
                        ));
                    }
                    tag => {
                        if let Some((_, l)) = lvl.as_mut() {
                            let v = attr(&e, "val");
                            match tag {
                                "start" => l.start = v.and_then(|v| v.parse().ok()).unwrap_or(1),
                                "numFmt" => l.format = v.unwrap_or_else(|| "decimal".into()),
                                "lvlText" => l.text = v.unwrap_or_default(),
                                "lvlRestart" => l.restart = v.and_then(|v| v.parse().ok()),
                                "isLgl" => {
                                    l.legal = !matches!(v.as_deref(), Some("0" | "false" | "off"))
                                }
                                "suff" => l.suffix_nothing = v.as_deref() == Some("nothing"),
                                "pStyle" => l.style = v,
                                _ => {}
                            }
                        }
                    }
                },
                Ok(Event::End(e)) => match local(e.name().as_ref()) {
                    "lvl" => {
                        if let Some((ilvl, level)) = lvl.take() {
                            if ilvl < LEVELS {
                                if let Some(at) = in_abstract {
                                    self.abstracts[at].levels[ilvl] = Some(level);
                                } else if let Some(num) = in_num {
                                    self.nums[num].levels.insert(ilvl, level);
                                }
                            }
                        }
                    }
                    "abstractNum" => in_abstract = None,
                    "num" => in_num = None,
                    "lvlOverride" => override_lvl = None,
                    _ => {}
                },
                _ => {}
            }
            buf.clear();
        }
    }

    /// Paragraph styles' own numbering properties, and the styles they are
    /// based on.
    fn read_styles(&mut self, xml: &str) {
        let mut r = Reader::from_str(xml);
        let mut buf = Vec::new();
        let mut style: Option<usize> = None;
        let mut in_ppr = false;
        loop {
            match r.read_event_into(&mut buf) {
                Err(_) | Ok(Event::Eof) => break,
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local(e.name().as_ref()) {
                    "style" => {
                        style = (attr(&e, "type").as_deref() == Some("paragraph"))
                            .then(|| attr(&e, "styleId"))
                            .flatten()
                            .map(|id| self.style_at(id));
                    }
                    "pPr" => in_ppr = true,
                    "basedOn" => {
                        if let (Some(s), Some(v)) = (style, attr(&e, "val")) {
                            self.styles[s].based_on = Some(self.style_at(v));
                        }
                    }
                    "numId" if in_ppr => {
                        if let (Some(s), Some(v)) = (style, attr(&e, "val")) {
                            self.styles[s].list = Some(self.list_ref(&v));
                        }
                    }
                    "ilvl" if in_ppr => {
                        let v = attr(&e, "val").and_then(|v| v.parse().ok());
                        if let (Some(s), Some(v)) = (style, v) {
                            self.styles[s].ilvl = Some(v);
                        }
                    }
                    _ => {}
                },
                Ok(Event::End(e)) => match local(e.name().as_ref()) {
                    "style" => style = None,
                    "pPr" => in_ppr = false,
                    _ => {}
                },
                _ => {}
            }
            buf.clear();
        }
    }

    /// The list and level a paragraph is numbered in, from its own
    /// `w:numPr` (either part of which may be missing) and its style's.
    ///
    /// The style's numbering is followed up the styles it is based on. A
    /// style that names its list but no level takes the level linked to it
    /// (`w:lvl/w:pStyle`), as Word does for outline headings. `numId` 0
    /// switches numbering off. The list is none where the file does not
    /// define the one named, and the paragraph is still at a level.
    pub fn resolve(
        &self,
        num_id: Option<&str>,
        ilvl: Option<usize>,
        style: Option<&str>,
    ) -> Option<(Option<usize>, usize)> {
        let (mut style_list, mut style_lvl) = (None, None);
        let mut at = style.and_then(|s| self.style_ids.get(s)).copied();
        for _ in 0..16 {
            let Some(s) = at.map(|i| self.styles[i]) else {
                break;
            };
            style_list = style_list.or(s.list);
            style_lvl = style_lvl.or(s.ilvl);
            at = s.based_on;
        }
        let ListRef::Num(num) = num_id.map(|id| self.list_ref(id)).or(style_list)? else {
            return None;
        };
        let level = ilvl.or(style_lvl).or_else(|| {
            let style = style?;
            let levels = &self.abstracts[self.nums[num?].list].levels;
            levels
                .iter()
                .position(|l| l.as_ref().and_then(|l| l.style.as_deref()) == Some(style))
        });
        Some((num, level.unwrap_or(0).min(LEVELS - 1)))
    }

    /// The list paragraphs numbered in `num` count in, by a number of its
    /// own. Lists that share an abstract definition share its counters, so
    /// they are one list as numbered.
    pub fn list_of(&self, num: usize) -> usize {
        self.nums[num].list
    }

    /// Advance the counters for a paragraph numbered in list `num` at
    /// `ilvl`, and give its label as Word shows it (`9.1.5.`), with what
    /// follows the label: a space, or nothing where the level says so.
    /// `None` for a bullet, a level with no label, or a list the document
    /// does not define. The counters advance for every numbered paragraph,
    /// shown or not, as Word's do.
    ///
    /// A label is a copy of the level's text, written once in the file and
    /// shown on each paragraph: it is spent from `budget`.
    pub fn next(
        &mut self,
        num: usize,
        ilvl: usize,
        budget: &mut Budget,
    ) -> Result<Option<String>, TooLarge> {
        let num = &mut self.nums[num];
        let Abstract { levels, counters } = &mut self.abstracts[num.list];
        let (own, levels) = (&num.levels, &*levels);
        let level = |k: usize| own.get(&k).or(levels[k].as_ref());
        let Some(at) = level(ilvl) else {
            return Ok(None);
        };
        if !num.started {
            num.started = true;
            for (&k, &s) in &num.starts {
                if k < LEVELS {
                    counters[k] = Some(s.saturating_sub(1));
                }
            }
        }
        counters[ilvl] = Some(counters[ilvl].map_or(at.start, |n| n + 1));
        for (d, slot) in counters.iter_mut().enumerate().skip(ilvl + 1) {
            let restarts = match level(d).and_then(|l| l.restart) {
                Some(0) => false,
                Some(after) => (ilvl as u32) < after,
                None => true,
            };
            if restarts {
                *slot = None;
            }
        }
        if matches!(at.format.as_str(), "bullet" | "none") {
            return Ok(None);
        }
        let label = shown(at, counters, level);
        // Read whole, however little of it shows.
        budget.spend_text_cost(text_cost(&label).max(text_cost(&at.text)))?;
        let label = label.trim();
        let suffix = if at.suffix_nothing { "" } else { " " };
        Ok((!label.is_empty()).then(|| format!("{label}{suffix}")))
    }
}

/// The label of a paragraph at level `at`, the space around it included,
/// from its list's counters and levels.
fn shown<'l>(
    at: &Level,
    counters: &[Option<u32>; LEVELS],
    level: impl Fn(usize) -> Option<&'l Level>,
) -> String {
    let mut label = String::new();
    let mut chars = at.text.chars().peekable();
    while let Some(c) = chars.next() {
        let k = match (c, chars.peek()) {
            ('%', Some(d)) if ('1'..='9').contains(d) => *d as usize - '1' as usize,
            _ => {
                label.push(c);
                continue;
            }
        };
        chars.next();
        let of = level(k);
        let n = counters[k].unwrap_or_else(|| of.map_or(1, |l| l.start));
        let format = if at.legal {
            "decimal"
        } else {
            of.map_or("decimal", |l| l.format.as_str())
        };
        label.push_str(&format_number(n, format));
    }
    label
}

/// The place of `id` in `all`, a new one where it has none.
pub(crate) fn place<T: Default>(
    ids: &mut HashMap<String, usize>,
    all: &mut Vec<T>,
    id: String,
) -> usize {
    *ids.entry(id).or_insert_with(|| {
        all.push(T::default());
        all.len() - 1
    })
}

/// The most letters a letter label repeats (`aaaa…`): past them, and past
/// what Roman numerals write (3,999), a number is written in decimal. A
/// label's length otherwise grows with the number, and a document of a
/// million notes or list items with it, as their square.
const MAX_LABEL_LETTERS: u32 = 16;

/// A counter's value in one of Word's number formats. Formats without a
/// rule here (`ordinal`, `cardinalText`, the East Asian ones) are written in
/// decimal, which keeps the number if not its spelling; so are numbers past
/// [`MAX_LABEL_LETTERS`] letters or 3,999.
pub(crate) fn format_number(n: u32, format: &str) -> String {
    let letters = matches!(format, "lowerLetter" | "upperLetter");
    let numerals = matches!(format, "lowerRoman" | "upperRoman");
    if (letters && (n.max(1) - 1) / 26 >= MAX_LABEL_LETTERS) || (numerals && n > 3_999) {
        return n.to_string();
    }
    match format {
        "lowerLetter" | "upperLetter" => {
            // Word repeats the letter past z: aa, bb, … not Excel's aa, ab.
            let n = n.max(1);
            let letter = (b'a' + ((n - 1) % 26) as u8) as char;
            let s: String = std::iter::repeat_n(letter, ((n - 1) / 26 + 1) as usize).collect();
            if format == "upperLetter" {
                s.to_uppercase()
            } else {
                s
            }
        }
        "lowerRoman" => roman(n),
        "upperRoman" => roman(n).to_uppercase(),
        "decimalZero" if n < 10 => format!("0{n}"),
        _ => n.to_string(),
    }
}

fn roman(mut n: u32) -> String {
    let mut out = String::new();
    for (v, s) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}
