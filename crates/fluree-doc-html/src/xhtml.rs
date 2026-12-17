//! An XHTML page written as HTML, for the HTML parser to read as XML means
//! it.
//!
//! XHTML is XML, and the two disagree on a few things a page may well hold.
//! An element closed in its own tag (`<title/>`, `<a id="p4"/>`) is whole in
//! XML, where HTML takes the tag for an opening one: an empty `<title/>` or
//! `<script src="…"/>` then takes in the rest of the page, and an anchor or
//! a `<div/>` what comes after it. A CDATA section is text in XML and a
//! comment in HTML. And a name the page's document type declares
//! (`<!ENTITY co "Acme">`) stands for its value in XML alone.
//!
//! [`xhtml`] rewrites those, in one pass, and leaves everything else as it
//! is. The page is not parsed as XML instead: books hold pages that are not
//! well formed, which an XML parser refuses whole, and one parser reads both
//! alike once these are out of the way.

use crate::{internal_subset, name_len, subset_item_end, xml_space};
use fluree_doc_model::budget::{Budget, TooLarge};
use std::borrow::Cow;
use std::collections::HashMap;

/// Elements HTML reads as whole without an end tag: one added to them would
/// be a second element (`</br>`) or nothing.
const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "image", "img",
    "input", "keygen", "link", "meta", "param", "source", "track", "wbr",
];

/// Elements HTML reads as text up to their end tag, whose text means
/// nothing in this rewriting. Not `<title>` and `<textarea>`, where it reads
/// entities too.
const RAW_TEXT: &[&str] = &[
    "iframe", "noembed", "noframes", "noscript", "script", "style", "xmp",
];

/// The names XML gives itself, which HTML reads alike. A document type may
/// declare them again, in a form written for XML alone (`"&#38;#60;"`).
const PREDEFINED: &[&str] = &["amp", "apos", "gt", "lt", "quot"];

/// The XHTML page `src` as the HTML parser is to be given it: each element
/// closed in its own tag given an end tag, each CDATA section as text, and
/// each entity the page's document type declares by its value. `src` itself
/// where it holds none of them.
///
/// What this adds to the page is spent from `budget`: an entity's value may
/// name others, each ten times the one before it.
pub fn xhtml<'a>(src: &'a str, budget: &mut Budget) -> Result<Cow<'a, str>, TooLarge> {
    let mut entities = HashMap::new();
    let mut from = 0;
    if let Some(subset) = internal_subset(src) {
        from = subset.end;
        declare(&src[subset], &mut entities, budget)?;
    }
    rewrite(src, from, &entities, budget)
}

/// The entities declared in a document type's internal `subset`, by name,
/// the first of a name as XML has it. One that names a file is left out.
fn declare<'a>(
    subset: &'a str,
    entities: &mut HashMap<&'a str, String>,
    budget: &mut Budget,
) -> Result<(), TooLarge> {
    let mut at = 0;
    while let Some(open) = subset[at..].find('<').map(|k| at + k) {
        let Some(end) = subset_item_end(subset, open) else {
            break;
        };
        at = end;
        let Some(entity) = subset[open..end].strip_prefix("<!ENTITY") else {
            continue;
        };
        let entity = entity.trim_start();
        let (name, value) = entity.split_at(name_len(entity.as_bytes()));
        let value = value.trim_start();
        let quoted = value
            .chars()
            .next()
            .filter(|q| matches!(q, '"' | '\''))
            .and_then(|q| value[1..].split_once(q));
        if let (Some((value, _)), false) = (quoted, PREDEFINED.contains(&name)) {
            if !name.is_empty() && !entities.contains_key(name) {
                budget.spend_bytes(value.len() as u64)?;
                let value = rewrite(value, 0, entities, budget)?.into_owned();
                entities.insert(name, value);
            }
        }
    }
    Ok(())
}

/// The page being written: what is rewritten of it, and up to where.
struct Page<'a, 'b> {
    src: &'a str,
    out: String,
    /// What of `src` is in `out` already.
    copied: usize,
    budget: &'b mut Budget,
}

impl Page<'_, '_> {
    /// Write `pieces` where `src` has `at`.
    fn put(&mut self, at: std::ops::Range<usize>, pieces: &[&str]) -> Result<(), TooLarge> {
        let added: usize = pieces.iter().map(|p| p.len()).sum();
        self.budget
            .spend_bytes(added.saturating_sub(at.len()) as u64)?;
        self.out.push_str(&self.src[self.copied..at.start]);
        pieces.iter().for_each(|p| self.out.push_str(p));
        self.copied = at.end;
        Ok(())
    }
}

/// [`xhtml`], from `from` on, with the `entities` declared. One pass: each
/// construct is looked at once, and one that never ends, whose end was
/// looked for to the end of the page, ends it there.
fn rewrite<'a>(
    src: &'a str,
    from: usize,
    entities: &HashMap<&str, String>,
    budget: &mut Budget,
) -> Result<Cow<'a, str>, TooLarge> {
    let b = src.as_bytes();
    let mut page = Page {
        src,
        out: String::new(),
        copied: 0,
        budget,
    };
    // Past the first `end` from `at`.
    let past = |at: usize, end: &str| src[at..].find(end).map(|k| at + k + end.len());
    // The entity named at the `&` at `at`, with where its `;` ends.
    let entity = |at: usize| {
        let end = at + 1 + name_len(&b[at + 1..]);
        let value = entities.get(&src[at + 1..end])?;
        (b.get(end) == Some(&b';')).then_some((end + 1, value))
    };
    let mut i = from;
    while let Some(k) = b[i..].iter().position(|c| matches!(c, b'<' | b'&')) {
        i += k;
        let rest = &src[i..];
        if b[i] == b'&' {
            i = match entity(i) {
                Some((end, value)) => {
                    page.put(i..end, &[value])?;
                    end
                }
                None => i + 1,
            };
            continue;
        }
        let end = if rest.starts_with("<!--") {
            past(i + 4, "-->")
        } else if rest.starts_with("<![CDATA[") {
            let end = past(i + 9, "]]>");
            if let Some(end) = end {
                let text = src[i + 9..end - 3]
                    .replace('&', "&amp;")
                    .replace('<', "&lt;");
                page.put(i..end, &[&text])?;
            }
            end
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            past(i, ">")
        } else if rest.starts_with("</") {
            let end = past(i, ">");
            // `<br></br>` is one line break, which HTML makes two of.
            if let Some(end) = end.filter(|&e| names(&src[i + 2..e - 1], &["br"])) {
                page.put(i..end, &[])?;
            }
            end
        } else if b.get(i + 1).is_some_and(u8::is_ascii_alphabetic) {
            tag(&mut page, i, &entity)?
        } else {
            Some(i + 1)
        };
        let Some(end) = end else { break };
        i = end;
    }
    if page.copied == 0 {
        return Ok(src.into());
    }
    page.out.push_str(&src[page.copied..]);
    Ok(page.out.into())
}

/// Whether `name`, spaces after it aside, is one of `of`, in any case.
fn names(name: &str, of: &[&str]) -> bool {
    of.iter().any(|n| n.eq_ignore_ascii_case(name.trim_end()))
}

/// Rewrite the opening tag at `at`: the entities in its attributes by their
/// value, and, where it closes itself, its end tag after it. Past it, or
/// past its text where HTML reads that as no markup; `None` where either
/// never ends.
fn tag<'e>(
    page: &mut Page<'_, '_>,
    at: usize,
    entity: &impl Fn(usize) -> Option<(usize, &'e String)>,
) -> Result<Option<usize>, TooLarge> {
    let src = page.src;
    let b = src.as_bytes();
    let space = |i: usize| i + b[i..].iter().take_while(|c| xml_space(**c)).count();
    let word = |i: usize, ends: &[u8]| {
        let in_word = |c: &&u8| !xml_space(**c) && !ends.contains(*c);
        i + b[i..].iter().take_while(in_word).count()
    };
    let named = word(at + 1, b"/>");
    let name = &src[at + 1..named];
    let mut i = named;
    let closed = loop {
        i = space(i);
        match b.get(i) {
            None => return Ok(None),
            Some(b'>') => break false,
            Some(b'/') if b.get(i + 1) == Some(&b'>') => break true,
            Some(b'/') => i += 1,
            Some(_) => {
                // A name, then its value, quoted or, as HTML alone has it,
                // not: a `/` it ends in is then the value's own.
                i = space(word(i, b"=/>").max(i + 1));
                if b.get(i) != Some(&b'=') {
                    continue;
                }
                i = space(i + 1);
                let Some(&quote @ (b'"' | b'\'')) = b.get(i) else {
                    i = word(i, b">");
                    continue;
                };
                i += 1;
                loop {
                    match b.get(i) {
                        None => return Ok(None),
                        Some(c) if *c == quote => break,
                        Some(b'&') => match entity(i) {
                            Some((end, value)) => {
                                let value = value.replace('"', "&quot;").replace('\'', "&#39;");
                                page.put(i..end, &[&value])?;
                                i = end;
                            }
                            None => i += 1,
                        },
                        Some(_) => i += 1,
                    }
                }
                i += 1;
            }
        }
    };
    if closed {
        if !names(name, VOID) {
            page.put(i..i + 2, &["></", name, ">"])?;
        }
        return Ok(Some(i + 2));
    }
    i += 1;
    if !names(name, RAW_TEXT) {
        return Ok(Some(i));
    }
    // To the first end tag of its name.
    while let Some(k) = src[i..].find("</") {
        i += k;
        let end = i + 2 + name.len();
        if b.get(i + 2..end)
            .is_some_and(|n| n.eq_ignore_ascii_case(name.as_bytes()))
        {
            return Ok(Some(i));
        }
        i += 2;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluree_doc_model::scaling::assert_linear;

    fn written(page: &str) -> String {
        xhtml(page, &mut Budget::default()).unwrap().into_owned()
    }

    /// The texts read from `page` as XHTML.
    fn read(page: &str) -> Vec<String> {
        let elements = crate::parse(&written(page)).unwrap();
        elements.into_iter().map(|e| e.text).collect()
    }

    #[test]
    fn an_element_closed_in_its_own_tag_takes_in_nothing() {
        let page = |head: &str, body: &str| {
            format!(
                "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\">\
                 <head>{head}</head><body><h1>One</h1>{body}<p>Two</p><p>Three</p></body></html>"
            )
        };
        for head in [
            "<title/>",
            "<script src=\"a.js\"/>",
            "<script src='a.js' />",
            "<style type=\"text/css\"/>",
            "<link rel=\"stylesheet\" href=\"a.css\"/><meta charset=\"utf-8\"/>",
        ] {
            assert_eq!(read(&page(head, "")), ["One", "Two", "Three"], "{head}");
        }
        for body in [
            "<iframe src=\"a.html\"/>",
            "<textarea/>",
            "<h2/>",
            "<div/>",
            "<div class=\"a>b\"/>",
            "<p/>",
            "<a id=\"p4\"/>",
            "<table/>",
        ] {
            assert_eq!(read(&page("", body)), ["One", "Two", "Three"], "{body}");
        }
        // What an element left open would do to the rest is not in the
        // texts alone: a `<h2/>` would make a heading of it, an anchor a
        // link.
        let body = "<h2/><a href=\"#n\"/><b/>";
        let elements = crate::parse(&written(&page("", body))).unwrap();
        assert_eq!(elements[1].kind, "doco:Paragraph");
        assert!(elements.iter().all(|e| e.links.is_none()));
    }

    #[test]
    fn elements_html_reads_as_whole_are_left_as_they_are() {
        let page = "<p>a<br/>b<img src=\"x.png\"/></p><hr /><svg><image/></svg>";
        assert!(matches!(
            xhtml(page, &mut Budget::default()),
            Ok(Cow::Borrowed(_))
        ));
        // One line break, not two.
        assert_eq!(written("<p>a<br></br>b</p>"), "<p>a<br>b</p>");
        // A `/` that ends a value with no quotes is the value's.
        let page = "<p><a href=http://example.com/>link</a></p>";
        assert_eq!(written(page), page);
    }

    #[test]
    fn a_cdata_section_is_text() {
        assert_eq!(
            read("<p>If <![CDATA[a < b && c > d]]> then</p><p>Next</p>"),
            ["If a < b && c > d then", "Next"]
        );
        // In a script it is the script's.
        let page = "<script>//<![CDATA[\nif (a<b) x=\"<p/>\";\n//]]></script><p>Text</p>";
        assert_eq!(written(page), page);
    }

    #[test]
    fn an_entity_the_document_type_declares_is_its_value() {
        let page = |subset: &str, body: &str| {
            format!("<!DOCTYPE html [{subset}]><html><body>{body}</body></html>")
        };
        let subset = "<!ENTITY co \"Acme &amp; Sons\"><!-- <!ENTITY co \"no\"> -->\n\
                      <!ENTITY co 'again'><!ENTITY full '&co; <b>Ltd</b><i/>'>\
                      <!ENTITY amp \"&#38;#38;\"><!ENTITY file SYSTEM \"f.txt\">";
        assert_eq!(
            read(&page(
                subset,
                "<p>&full; &amp; co</p><p>&eacute; &file; &nbsp</p>"
            )),
            ["Acme & Sons Ltd & co", "é &file;"]
        );
        // In an attribute, whatever quotes it holds.
        let quoted = page(
            "<!ENTITY u 'a\"b'>",
            "<p><a href=\"http://example.com/&u;\">x</a> y</p>",
        );
        let elements = crate::parse(&written(&quoted)).unwrap();
        let fluree_doc_model::Target::Uri { uri } = &elements[0].links.as_ref().unwrap()[0].target
        else {
            panic!("no link");
        };
        assert!(uri.contains("a\"b") || uri.contains("a%22b"), "{uri}");
        assert_eq!(elements[0].text, "x y");
    }

    #[test]
    fn entities_that_name_each_other_are_refused_past_the_budget() {
        let mut subset = "<!ENTITY e0 \"word word word\">".to_string();
        for i in 1..12 {
            let value = format!("&e{};", i - 1).repeat(10);
            subset.push_str(&format!("<!ENTITY e{i} \"{value}\">"));
        }
        let page = format!("<!DOCTYPE html [{subset}]><p>&e11;</p>");
        assert!(xhtml(&page, &mut Budget::new(1 << 20, 1 << 20)).is_err());
    }

    #[test]
    fn what_never_ends_is_left_as_it_is() {
        for page in [
            "<p>a</p><!-- b",
            "<p>a</p><![CDATA[ b",
            "<p>a</p><a href=\"b/>",
            "<p>a</p><script>b<p/>",
            "<p>a</p><a b/",
            "<p>a</p><",
            "&",
            "&é;<é/>",
            "",
        ] {
            assert_eq!(written(page), page);
        }
    }

    #[test]
    fn writing_a_page_takes_time_in_step_with_it() {
        for (what, piece) in [
            ("tags", "<a id=\"x\"/>"),
            ("sections", "<![CDATA[a&b]]>"),
            ("openings", "<![CDATA["),
            ("comments", "<!--"),
            ("scripts", "<script>"),
            ("quotes", "<a b=\""),
            ("ampersands", "&a"),
            ("slashes", "<a / / /"),
        ] {
            let make = |n: usize| format!("<!DOCTYPE html [<!ENTITY z 'z'>]>{}", piece.repeat(n));
            assert_linear(what, 20_000, make, |p| {
                let _ = xhtml(p, &mut Budget::default());
            });
        }
    }
}
