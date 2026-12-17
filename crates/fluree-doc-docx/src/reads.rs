//! The elements read, in reading order, and what follows a paragraph.
//!
//! A text box's content is read on its own and then placed after the
//! paragraph it is anchored in, which may itself be in a text box. Lists of
//! elements are joined at each level, so joining two moves the shorter, at
//! whichever end it goes: text boxes nested in one another would otherwise
//! move all they hold once a level.

use fluree_doc_model::Element;
use std::collections::VecDeque;

/// A numbered paragraph, as the outline sees it.
#[derive(Debug)]
pub(crate) struct Numbered {
    /// The level its number is counted at, from 0.
    pub(crate) level: usize,
    /// The list it is counted in ([`crate::numbering::Numbering::list_of`]).
    pub(crate) list: usize,
    /// Reads as a title: see [`crate::titled`].
    pub(crate) titled: bool,
    /// A title set in capitals.
    pub(crate) capitals: bool,
}

/// Elements read, each with its number in the outline where it has one, so
/// that it keeps it wherever the element is placed.
#[derive(Debug, Default)]
pub(crate) struct Reads(VecDeque<(Element, Option<Numbered>)>);

impl Reads {
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn last(&self) -> Option<&Element> {
        self.0.back().map(|(e, _)| e)
    }

    pub(crate) fn get(&self, at: usize) -> Option<&Element> {
        self.0.get(at).map(|(e, _)| e)
    }

    pub(crate) fn push(&mut self, e: Element) {
        self.0.push_back((e, None));
    }

    /// `e` at `at`, or at the end where there are fewer.
    pub(crate) fn insert(&mut self, at: usize, e: Element) {
        self.0.insert(at.min(self.0.len()), (e, None));
    }

    /// The number of the element at `at`.
    pub(crate) fn number(&mut self, at: usize, numbered: Numbered) {
        if let Some((_, n)) = self.0.get_mut(at) {
            *n = Some(numbered);
        }
    }

    /// All of `other` after what is here, leaving it empty.
    pub(crate) fn join(&mut self, other: &mut Reads) {
        if other.len() > self.len() {
            for read in self.0.drain(..).rev() {
                other.0.push_front(read);
            }
            std::mem::swap(self, other);
        } else {
            self.0.append(&mut other.0);
        }
    }

    /// The text of the paragraphs from `start` on, taken out, joined as a
    /// cell's paragraphs are; the figures among them stay. None when there
    /// is no text, or a table is among them: a table has no place in a
    /// cell's text, nor its text boxes' text away from it.
    pub(crate) fn take_text(&mut self, start: usize) -> Option<String> {
        let start = start.min(self.0.len());
        let text_kind = |e: &Element| {
            matches!(
                e.kind.as_str(),
                "doco:Paragraph"
                    | "doc:ListItem"
                    | "doco:SectionTitle"
                    | "doco:Title"
                    | "doco:Subtitle"
            )
        };
        let taken = || self.0.range(start..).map(|(e, _)| e);
        if taken().any(|e| e.kind == "doco:Table") || !taken().any(text_kind) {
            return None;
        }
        let mut texts: Vec<String> = Vec::new();
        for (e, n) in self.0.split_off(start) {
            if !text_kind(&e) {
                self.0.push_back((e, n));
                continue;
            }
            let t = e.text.trim();
            if !t.is_empty() {
                texts.push(t.to_string());
            }
        }
        Some(texts.join(" "))
    }

    /// The elements, and the numbered ones' numbers by their place.
    pub(crate) fn into_parts(self) -> (Vec<Element>, Vec<(usize, Numbered)>) {
        let mut elements = Vec::with_capacity(self.0.len());
        let mut outline = Vec::new();
        for (e, n) in self.0 {
            outline.extend(n.map(|n| (elements.len(), n)));
            elements.push(e);
        }
        (elements, outline)
    }
}
