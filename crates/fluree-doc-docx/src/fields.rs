//! The fields being read, and whether what they show is a page number.
//!
//! A field holds its instruction (`PAGE`, `REF _Ref1 \h`) and its result,
//! the text Word last computed for it. A page number's result is the page
//! Word last laid out, and is no part of the text: whether a text is in one
//! is asked of every text read, so it is kept rather than looked for.

/// The fields that show a page number.
const PAGES: [&str; 3] = ["PAGE", "NUMPAGES", "SECTIONPAGES"];

/// The longest word of [`PAGES`]: a longer one names none of them.
const LONGEST: usize = "SECTIONPAGES".len();

/// The fields open where a document is read, the innermost last.
#[derive(Debug, Default)]
pub(crate) struct Fields {
    open: Vec<Field>,
    /// How many of them show a page number and are in their result.
    pages: usize,
}

/// A field: the first word of its instruction, which names it.
#[derive(Debug, Default)]
struct Field {
    /// No longer than [`LONGEST`] and one more character.
    name: String,
    /// Whether the word has ended.
    named: bool,
    /// Whether its result is being read.
    result: bool,
}

impl Field {
    fn shows_page(&self) -> bool {
        self.result && PAGES.iter().any(|p| self.name.eq_ignore_ascii_case(p))
    }
}

impl Fields {
    /// A field begins, its instruction to come.
    pub(crate) fn begin(&mut self) {
        self.open.push(Field::default());
    }

    /// A field written whole (`w:fldSimple`) begins, its result to come.
    pub(crate) fn simple(&mut self, instruction: &str) {
        self.begin();
        self.instruct(instruction);
        self.separate();
    }

    /// More of the innermost field's instruction.
    pub(crate) fn instruct(&mut self, text: &str) {
        self.change(|field| {
            if field.named {
                return;
            }
            for c in text.chars() {
                if !c.is_whitespace() {
                    field.name.push(c);
                }
                if c.is_whitespace() && !field.name.is_empty() || field.name.len() > LONGEST {
                    field.named = true;
                    break;
                }
            }
        });
    }

    /// The innermost field's result begins.
    pub(crate) fn separate(&mut self) {
        self.change(|field| field.result = true);
    }

    /// The innermost field ends.
    pub(crate) fn end(&mut self) {
        if let Some(field) = self.open.pop() {
            self.pages -= usize::from(field.shows_page());
        }
    }

    /// Whether the text being read is in a page number's result.
    pub(crate) fn in_page_number(&self) -> bool {
        self.pages > 0
    }

    fn change(&mut self, f: impl FnOnce(&mut Field)) {
        if let Some(field) = self.open.last_mut() {
            let before = field.shows_page();
            f(field);
            self.pages = self.pages - usize::from(before) + usize::from(field.shows_page());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a field of `instruction`, given in parts, shows a page.
    fn page(instruction: &[&str]) -> bool {
        let mut f = Fields::default();
        f.begin();
        for part in instruction {
            f.instruct(part);
            assert!(!f.in_page_number(), "before its result");
        }
        f.separate();
        let page = f.in_page_number();
        f.end();
        assert!(!f.in_page_number(), "after its end");
        page
    }

    #[test]
    fn a_page_numbers_field_is_known_by_its_first_word() {
        for instruction in [
            "PAGE",
            " page \\* MERGEFORMAT ",
            "\tNumPages\n",
            "SECTIONPAGES ",
        ] {
            assert!(page(&[instruction]), "{instruction}");
        }
        for instruction in [
            "",
            "  ",
            "PAGEREF _Ref1 \\h",
            "REF PAGE",
            "SECTIONPAGESX",
            "é PAGE",
        ] {
            assert!(!page(&[instruction]), "{instruction}");
        }
        // Split over runs, as Word splits it.
        assert!(page(&[" ", "PA", "GE ", "REF"]));
        assert!(!page(&["PAGE", "REF x"]));
    }

    #[test]
    fn a_text_is_in_a_page_number_while_one_is_open_around_it() {
        let mut f = Fields::default();
        f.simple("PAGE");
        f.simple("REF x");
        assert!(f.in_page_number());
        f.end();
        assert!(f.in_page_number());
        f.end();
        f.end();
        assert!(!f.in_page_number());
        // An instruction written on after the result began still counts.
        f.begin();
        f.separate();
        f.instruct("PAGE");
        assert!(f.in_page_number());
        f.instruct("REF x");
        assert!(!f.in_page_number());
    }
}
