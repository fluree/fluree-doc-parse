//! Plain text to DoCO-typed document elements.
//!
//! A text file declares nothing but its lines. A blank line ends a
//! paragraph, and the line breaks inside one are kept: a hard-wrapped
//! paragraph keeps its wrap, and an address keeps its lines. A line that
//! starts with a list marker (`-`, `*`, `•`, `1.`, `2)`) is a list item, and
//! the lines after it continue it until the next marker or a blank line.
//!
//! It is not Markdown. A file of text is read for what it shows: an
//! indented line is not code, a row of `=` under a line does not make that
//! line a heading, and `*` and `_` are characters like any other.
//!
//! Its headings are the ones a text shows without declaring them, a line
//! that is a structural keyword and its number (`CHAPTER IV`, `§ 7001.
//! Definitions.`); see [`fluree_doc_model::outline`]. Such a line at the top
//! of a paragraph is set apart from the lines under it, so a heading with
//! its title on the next line reads as a heading and its title, and not as
//! a sentence wrapped across two lines.
//!
//! There is no geometry, and no pages: `bbox` is `None` and `page` is 0.
//!
//! What a text makes is counted against the document's [`Budget`] before
//! it is kept: each line's text as it is read into its paragraph, and each
//! element. Past it, the text is refused ([`TooLarge`]).

use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_model::{charset, outline, Element};

/// Decode a text file's bytes. A byte-order mark decides; then, for an XML
/// document, a first tag readable as UTF-16 alone; then UTF-8, when the
/// bytes are valid UTF-8; then the encoding an XML declaration names; then
/// the legacy encoding they most likely are in (`fluree_doc_model::charset`),
/// Windows-1252 where nothing is likelier. Past a UTF-8 mark, a UTF-16 mark
/// or first tag still decides, as the reader's detection reads them: a
/// converter that marks what it writes as UTF-8 leaves UTF-16 so.
///
/// Bytes handed over owned that are UTF-8 become the string as they are,
/// not copied: a file read whole is then held once.
pub fn decode(bytes: impl Into<Vec<u8>>) -> String {
    let mut bytes = bytes.into();
    // A UTF-8 mark, then what decides past it (a second UTF-8 mark is a
    // character, as it always was).
    let rest = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let utf8 = bytes.len() - rest.len();
    let marked = match encoding_rs::Encoding::for_bom(rest) {
        Some((enc, bom)) if enc != encoding_rs::UTF_8 => Some((enc, utf8 + bom)),
        _ => charset::markup_utf16(rest).map(|enc| (enc, utf8)),
    }
    .or((utf8 > 0).then_some((encoding_rs::UTF_8, utf8)));
    if let Some((enc, bom)) = marked {
        if let std::borrow::Cow::Owned(s) = enc.decode_without_bom_handling(&bytes[bom..]).0 {
            return s;
        }
        // UTF-8 after its mark: the bytes, less the mark.
        bytes.drain(..bom);
    }
    match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => {
            let bytes = e.as_bytes();
            match charset::xml_encoding(bytes) {
                Some(enc) => enc.decode_without_bom_handling(bytes).0.into_owned(),
                None => charset::decode_undeclared(bytes),
            }
        }
    }
}

/// Is this text Markdown saved under a text file's name?
///
/// Notes, a model's answers and converted documents are written in Markdown
/// and saved as `.txt` all the time, and their headings and tables are then
/// in its markup. Only what plain text does not write by chance counts: two
/// headings marked with `#`, the rule row under a table's header
/// (`|---|---|`), a fenced block, two phrases in `**bold**`, or a link
/// written `[label](address)`. A line underlined with dashes does not:
/// plain text underlines a label, a signature and a column's header that
/// way, and Markdown would make each a heading.
///
/// An XML document is none, whatever its comments and values hold: Markdown
/// takes a tag for one of HTML's and drops it, up to the next blank line.
pub fn is_markdown(src: &str) -> bool {
    if is_xml(src) {
        return false;
    }
    let (mut headings, mut fences, mut bold) = (0, 0, 0);
    for line in src.lines() {
        bold += bold_phrases(line);
        if link(line) {
            return true;
        }
        let t = line.trim();
        let hashes = line.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes)
            && line[hashes..].starts_with([' ', '\t'])
            && !line[hashes..].trim().is_empty()
        {
            headings += 1;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fences += 1;
        }
        if table_rule(t) {
            return true;
        }
    }
    headings >= 2 || fences >= 2 || bold >= 2
}

/// Is this text an XML document: one that opens with an XML declaration, or
/// whose first element, past any comment and document type, closes once, at
/// the end, and is XML's? A first element that declares a namespace is. One
/// of HTML's is not otherwise: a page of Markdown may be set in a `<div>` or
/// a `<details>` whole. Nor is one most of whose lines open with words, not
/// tags: a model's answer is Markdown in an `<answer>`.
pub fn is_xml(src: &str) -> bool {
    xml_document(src, None)
}

/// [`is_xml`] of a text too long to be looked at whole, by its first
/// characters (`head`) and its last (`tail`), which do not overlap: its
/// prolog and its first element's start tag within `head`, the element
/// closed at the end of `tail` and in neither before, its lines told from
/// those of both. What lies between is not looked at, so a first element
/// closed there and another opened after it are not seen.
pub fn is_xml_at_ends(head: &str, tail: &str) -> bool {
    xml_document(head, Some(tail))
}

/// [`is_xml`] of `head` whole (`tail` `None`), or of a text that opens with
/// `head` and ends with `tail` ([`is_xml_at_ends`]).
fn xml_document(head: &str, tail: Option<&str>) -> bool {
    let rest = head.trim_start_matches('\u{feff}').trim_start();
    if rest.starts_with("<?xml") {
        return true;
    }
    let Some(end) = prolog_end(rest.as_bytes()) else {
        return false;
    };
    // The prolog ends on ASCII, so on a character's boundary.
    let rest = &rest[end..];
    let Some(tag) = rest.strip_prefix('<') else {
        return false;
    };
    let name = tag.split([' ', '\t', '\r', '\n', '>', '/']).next();
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return false;
    };
    let end = format!("</{name}>");
    // The lines inside the element: all of them, or those of each end less
    // the one its window cuts.
    let inside: Vec<&str> = match tail {
        None => {
            let Some(at) = rest.find(&end) else {
                return false;
            };
            if !rest[at + end.len()..].trim().is_empty() {
                return false;
            }
            let Some(open) = tag.find('>').filter(|&o| o < at) else {
                return false;
            };
            if tag[..open].contains("xmlns") {
                return true;
            }
            tag[open + 1..at - 1].lines().collect()
        }
        Some(tail) => {
            let Some(open) = tag.find('>') else {
                return false;
            };
            let Some(before) = tail.trim_end().strip_suffix(end.as_str()) else {
                return false;
            };
            if rest.contains(&end) || before.contains(&end) {
                return false;
            }
            if tag[..open].contains("xmlns") {
                return true;
            }
            let mut first = tag[open + 1..].lines().collect::<Vec<_>>();
            first.pop();
            first.extend(before.lines().skip(1));
            first
        }
    };
    if HTML_ELEMENTS.contains(&name.to_ascii_lowercase().as_str()) {
        return false;
    }
    let lines: Vec<&str> = inside
        .into_iter()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    2 * lines.iter().filter(|l| l.starts_with('<')).count() >= lines.len()
}

/// Where the prolog of a document of markup ends, its first element's `<`
/// or whatever else it opens with: past whitespace, processing
/// instructions, comments and a document type, in any case (`<!doctype`),
/// its quoted literals (`SYSTEM "a[1].dtd"`) and its internal subset
/// between brackets (`<!DOCTYPE r [<!ENTITY a "b">] >`). `None` where one of
/// them is not closed within `head`.
///
/// Each byte is looked at once, so a prolog of a million declarations costs
/// what a million bytes of text do: [`is_xml`] asks this of a whole file.
/// No bound on its length is needed for that, and one would refuse a
/// document that declares its entities in its internal subset; a caller
/// that bounds what it reads ([`is_xml_at_ends`]) bounds the prolog with it.
pub fn prolog_end(head: &[u8]) -> Option<usize> {
    let mut at = 0;
    loop {
        at += space(&head[at..]);
        match prolog_item(&head[at..])? {
            0 => return Some(at),
            len => at += len,
        }
    }
}

/// The processing instructions of the prolog of `head`, each whole
/// (`<?name …?>`), in turn, as far as [`prolog_end`] reads: those the
/// prolog holds itself, not one a comment cites, nor one in a document
/// type's internal subset.
pub fn prolog_instructions(head: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut at = 0;
    std::iter::from_fn(move || loop {
        at += space(&head[at..]);
        let len = prolog_item(&head[at..]).filter(|&len| len > 0)?;
        let item = &head[at..at + len];
        at += len;
        if item.starts_with(b"<?") {
            return Some(item);
        }
    })
}

/// How many bytes of whitespace `rest` opens with.
fn space(rest: &[u8]) -> usize {
    rest.len() - rest.trim_ascii_start().len()
}

/// The length of the item of a prolog `rest` opens with, whole: a
/// processing instruction, a comment or a declaration. `Some(0)` where it
/// opens with none of them, `None` where the one it opens with is not
/// closed.
fn prolog_item(rest: &[u8]) -> Option<usize> {
    if rest.starts_with(b"<?") {
        closed(rest, 2, b"?>")
    } else if rest.starts_with(b"<!--") {
        closed(rest, 4, b"-->")
    } else if rest.starts_with(b"<!") {
        declaration_len(rest)
    } else {
        Some(0)
    }
}

/// Where in `rest`, past `from`, the first `close` ends.
fn closed(rest: &[u8], from: usize, close: &[u8]) -> Option<usize> {
    let at = rest[from..].windows(close.len()).position(|w| w == close)?;
    Some(from + at + close.len())
}

/// The length of the declaration `rest` opens with (`<!…>`): past its
/// quoted literals, which may hold a `[` or a `>`, and its internal subset
/// between brackets, whose own declarations, comments and processing
/// instructions may hold a `]` or a `>`. A `>` closes it, past the
/// subset's `]` and any whitespace after.
fn declaration_len(rest: &[u8]) -> Option<usize> {
    let mut at = 2;
    let mut subset = false;
    while let Some(&b) = rest.get(at) {
        at = match b {
            b'"' | b'\'' => closed(rest, at + 1, &[b])?,
            b'<' if subset && rest[at..].starts_with(b"<!--") => closed(rest, at + 4, b"-->")?,
            b'<' if subset && rest[at..].starts_with(b"<?") => closed(rest, at + 2, b"?>")?,
            b'[' if !subset => {
                subset = true;
                at + 1
            }
            b']' if subset => {
                subset = false;
                at + 1
            }
            b'>' if !subset => return Some(at + 1),
            _ => at + 1,
        };
    }
    None
}

/// The elements of HTML a page of Markdown may be set in whole, and that
/// make it no XML document.
const HTML_ELEMENTS: &[&str] = &[
    "a",
    "article",
    "aside",
    "b",
    "blockquote",
    "body",
    "center",
    "code",
    "details",
    "div",
    "dl",
    "em",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "html",
    "i",
    "main",
    "nav",
    "ol",
    "p",
    "picture",
    "pre",
    "section",
    "small",
    "span",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "ul",
];

/// How many phrases of the line are in `**bold**`. A pair of `**` is also
/// how a path's pattern (`**/target/**`) and a power (`2**3**2`) are
/// written: a phrase in bold opens and closes on a character of its own,
/// and is no part of a word.
fn bold_phrases(line: &str) -> usize {
    let parts: Vec<&str> = line.split("**").collect();
    let in_word = |c: char| c.is_ascii_alphanumeric();
    let edge = |c: char| c == '/' || c.is_whitespace();
    // Every second part is between two marks, where one follows it.
    (1..parts.len().saturating_sub(1))
        .step_by(2)
        .filter(|&i| {
            let phrase = parts[i];
            !phrase.is_empty()
                && !phrase.starts_with(edge)
                && !phrase.ends_with(edge)
                && !parts[i - 1].ends_with(in_word)
                && !parts[i + 1].starts_with(in_word)
        })
        .count()
}

/// A Markdown link on the line: `[label](https://…)`, `](/path)`,
/// `](#anchor)`, `](mailto:…)`.
///
/// Only a `](` after the line's first `[` can close a label, so that `[` is
/// found once: looked for again before each `](`, a line of a megabyte of
/// `](` took seconds, its time growing with its square.
fn link(line: &str) -> bool {
    let Some(open) = line.find('[') else {
        return false;
    };
    line[open..].match_indices("](").any(|(at, _)| {
        let target = &line[open + at + 2..];
        ["http://", "https://", "/", "#", "mailto:"]
            .iter()
            .any(|p| target.starts_with(p))
    })
}

/// A Markdown table's rule row: `|---|:--:|`, `--- | ---`, two cells at
/// least.
fn table_rule(t: &str) -> bool {
    let inner = t.trim_matches('|');
    let cells: Vec<&str> = inner.split('|').map(str::trim).collect();
    t.contains('|')
        && cells.len() >= 2
        && cells.iter().all(|c| {
            let dashes = c.trim_matches(':');
            dashes.len() >= 3 && dashes.chars().all(|ch| ch == '-')
        })
}

/// Parse plain text into elements in reading order, or say why it makes
/// more than one document may.
pub fn parse(src: &str) -> Result<Vec<Element>, TooLarge> {
    parse_within(src, Budget::default())
}

/// [`parse`], against `budget`.
fn parse_within(src: &str, mut budget: Budget) -> Result<Vec<Element>, TooLarge> {
    let src = src.strip_prefix('\u{feff}').unwrap_or(src);
    let mut out = Vec::new();
    // The block of lines read since the last blank one, as the bytes of
    // `src` it spans: held as a list of its lines, a block of a hundred
    // million short ones took 1.6 GB before it was read.
    let mut block: Option<(usize, usize)> = None;
    for (start, line) in lines(src) {
        if line.trim().is_empty() {
            if let Some((b, e)) = block.take() {
                read_block(&src[b..e], &mut out, &mut budget)?;
            }
        } else {
            // Spent as it is read: the line, and the line break its
            // paragraph keeps after it.
            budget.spend_text(line)?;
            budget.spend_text_cost(1)?;
            let end = start + line.len();
            block = Some((block.map_or(start, |(b, _)| b), end));
        }
    }
    if let Some((b, e)) = block {
        read_block(&src[b..e], &mut out, &mut budget)?;
    }
    outline::infer_headings(&mut out);
    for (i, e) in out.iter_mut().enumerate() {
        e.id = format!("elem-{:05}", i + 1);
    }
    Ok(out)
}

/// The lines of `s`, each with the byte it starts at. Windows ends a line
/// with CR LF and the classic Mac OS, as Word still exports, with CR alone:
/// each is a line's end, as LF is. They are told apart in place, where the
/// text with its ends rewritten to LF took two more copies of it.
fn lines(s: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = Some(0);
    std::iter::from_fn(move || {
        let start = at?;
        let rest = &s[start..];
        let Some(end) = rest.find(['\r', '\n']) else {
            at = None;
            return Some((start, rest));
        };
        let ending = if rest[end..].starts_with("\r\n") {
            2
        } else {
            1
        };
        at = Some(start + end + ending);
        Some((start, &rest[..end]))
    })
}

/// The text after a list marker at the start of a line: `- `, `* `, `• `,
/// `1. `, `2) `. A bullet is dropped; a number is kept, since a clause's
/// number is how it is cited.
fn item(line: &str) -> Option<&str> {
    let t = line.trim_start();
    for bullet in ["- ", "* ", "• ", "· ", "▪ ", "◦ "] {
        if let Some(rest) = t.strip_prefix(bullet) {
            return Some(rest.trim());
        }
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    let rest = &t[digits..];
    ((1..=2).contains(&digits) && (rest.starts_with(". ") || rest.starts_with(") ")))
        .then(|| t.trim())
}

/// The elements of one block of lines with no blank line between them,
/// each spent as it is made; its lines' text was spent as they were read.
fn read_block(block: &str, out: &mut Vec<Element>, budget: &mut Budget) -> Result<(), TooLarge> {
    let mut lines = lines(block).map(|(_, line)| line).peekable();
    // A heading opening the block is a paragraph of its own, and so is a
    // heading straight under it (`TITLE 11. LAW` over `DIVISION 6.`). One
    // further down is left in its paragraph: there it is more likely a
    // reference wrapped onto a line of its own (`… as set out in` /
    // `Article 11.`).
    while let Some(first) = lines.next_if(|l| outline::is_heading(l) && item(l).is_none()) {
        budget.spend_elements(1)?;
        out.push(paragraph(first.trim().to_string()));
    }
    // The paragraph or item being read, its lines joined as they come.
    let mut text = String::new();
    let mut in_item = false;
    let flush = |text: &mut String,
                 in_item: bool,
                 out: &mut Vec<Element>,
                 budget: &mut Budget|
     -> Result<(), TooLarge> {
        if !text.is_empty() {
            budget.spend_elements(1)?;
            let joined = std::mem::take(text);
            out.push(if in_item {
                element("doc:ListItem", joined)
            } else {
                paragraph(joined)
            });
        }
        Ok(())
    };
    let join = |text: &mut String, line: &str| {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
    };
    for line in lines {
        if let Some(rest) = item(line) {
            flush(&mut text, in_item, out, budget)?;
            in_item = true;
            if !rest.is_empty() {
                join(&mut text, rest);
            }
            continue;
        }
        join(&mut text, line.trim());
    }
    flush(&mut text, in_item, out, budget)
}

fn paragraph(text: String) -> Element {
    element("doco:Paragraph", text)
}

fn element(kind: &str, text: String) -> Element {
    Element::new(kind, text, "text", "text")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluree_doc_model::scaling::assert_linear;

    fn read(src: &str) -> Vec<(String, String)> {
        parse(src)
            .unwrap()
            .into_iter()
            .map(|e| (e.kind, e.text))
            .collect()
    }

    fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(k, t)| (k.to_string(), t.to_string()))
            .collect()
    }

    #[test]
    fn a_heading_over_its_title_is_a_heading_and_its_title() {
        // The statute as plain text, each heading's title on the line under
        // it with no blank line between.
        let els = parse(
            "CHAPTER IV\nController and processor\n\nArticle 30\nRecords of processing activities\n\n\
             1. Each controller shall maintain a record.\n",
        )
        .unwrap();
        let got: Vec<(&str, &str, Option<usize>)> = els
            .iter()
            .map(|e| (e.kind.as_str(), e.text.as_str(), e.level))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "doco:SectionTitle",
                    "CHAPTER IV Controller and processor",
                    Some(1)
                ),
                (
                    "doco:SectionTitle",
                    "Article 30 Records of processing activities",
                    Some(2)
                ),
                (
                    "doc:ListItem",
                    "1. Each controller shall maintain a record.",
                    None
                ),
            ]
        );
        assert!(els
            .iter()
            .all(|e| e.provenance == "text" && e.bbox.is_none()));
        assert_eq!(els[2].id, "elem-00003");
    }

    #[test]
    fn paragraphs_keep_their_lines_and_lists_are_items() {
        assert_eq!(
            read("Dear Ada,\r\n\r\nThe pilot starts in May and\r\nruns to June.\r\n\r\nNext steps:\r\n- sign the order\r\n- book the kickoff\r\n  for May\r\n\r\nBen Ruiz\r\nOperations\r\n"),
            pairs(&[
                ("doco:Paragraph", "Dear Ada,"),
                ("doco:Paragraph", "The pilot starts in May and\nruns to June."),
                ("doco:Paragraph", "Next steps:"),
                ("doc:ListItem", "sign the order"),
                ("doc:ListItem", "book the kickoff\nfor May"),
                ("doco:Paragraph", "Ben Ruiz\nOperations"),
            ])
        );
    }

    #[test]
    fn it_is_not_markdown() {
        assert_eq!(
            read("Totals\n======\n\n    indented, not code\n\n# not a heading *or* _emphasis_"),
            pairs(&[
                ("doco:Paragraph", "Totals\n======"),
                ("doco:Paragraph", "indented, not code"),
                ("doco:Paragraph", "# not a heading *or* _emphasis_"),
            ])
        );
    }

    #[test]
    fn headings_stacked_at_the_top_of_a_block_each_stand_alone() {
        let els = read(
            "TITLE 11. LAW\nDIVISION 6. PRIVACY AGENCY\n\n§ 7001. Definitions.\n\nThese apply, as set out in\nArticle 11.\n",
        );
        assert_eq!(
            els,
            pairs(&[
                ("doco:SectionTitle", "TITLE 11. LAW"),
                ("doco:SectionTitle", "DIVISION 6. PRIVACY AGENCY"),
                ("doco:SectionTitle", "§ 7001. Definitions."),
                // A reference wrapped onto its own line stays in its sentence.
                ("doco:Paragraph", "These apply, as set out in\nArticle 11."),
            ])
        );
    }

    /// A build file, its values and its comments holding what Markdown would
    /// take for its own: patterns for bold, a link, headings.
    const BUILD_FILE: &str = r#"<project xmlns="http://maven.apache.org/POM/4.0.0">
  <groupId>com.example</groupId>
  <artifactId>ledger-tools</artifactId>

  <!--
## Excluded
## See [the guide](https://example.org/guide)
  -->
  <excludes>
    <exclude>**/generated/**</exclude>
    <exclude>**/fixtures/**</exclude>
  </excludes>
</project>
"#;

    #[test]
    fn an_xml_document_is_read_as_the_text_it_is_throughout() {
        let declared = format!("<?xml version=\"1.0\"?>\n{BUILD_FILE}");
        let commented = format!("\u{feff}<!-- a -->\n<!DOCTYPE project>\n<!-- b -->\n{BUILD_FILE}");
        for src in [BUILD_FILE, &declared, &commented] {
            assert!(!is_markdown(src), "{src}");
            // Every line of it is in what is read, its tags with it.
            let read = read(src);
            let mut lines = read.iter().flat_map(|(_, text)| text.lines());
            for line in src.trim_start_matches('\u{feff}').lines().map(str::trim) {
                assert!(
                    line.is_empty() || lines.any(|l| l.trim() == line),
                    "{line} is lost"
                );
            }
        }
        // Markdown that opens with a tag of HTML is Markdown all the same,
        // closing it before its text or closing others after.
        let badge = "<p align=\"center\">Ledger</p>\n\n## Install\n\n## Use\n";
        assert!(is_markdown(badge));
        assert!(is_markdown(&format!(
            "{badge}\n<p align=\"center\">End</p>\n"
        )));
        assert!(is_markdown("<!-- toc -->\n## Install\n\n## Use\n"));
        // Markdown set whole in a tag of HTML, or in a model's own, opens
        // its lines with words.
        for wrapped in [
            "<div align=\"center\">\n\n# Project\n\n[link](https://example.com)\n\n</div>\n",
            "<details>\n<summary>More</summary>\n\n## A\n\n**x** and **y**\n\n</details>\n",
            "<div>\n<img src=\"logo.png\">\n<p>Badges</p>\n\n## Install\n\n## Use\n</div>\n",
            "<answer>\n# Findings\n\nThe **first** and **second** items.\n\n## Next\n</answer>\n",
        ] {
            assert!(!is_xml(wrapped), "{wrapped}");
            assert!(is_markdown(wrapped), "{wrapped}");
        }
        // An element of XML's whose lines are tags is XML, a namespace or
        // not; one of HTML's with a namespace is too.
        let config = "<config>\n  <path>**/target/**</path>\n  <path>**/build/**</path>\n</config>";
        assert!(is_xml(config));
        assert!(!is_markdown(config));
        assert!(is_xml("<note><to>Ann</to></note>"));
        assert!(is_xml(
            "<div xmlns=\"http://www.w3.org/1999/xhtml\">\n# Not a heading\n</div>"
        ));
        for opens in [
            "<",
            "<>",
            "<!-- ",
            "<!DOCTYPE",
            "</a>",
            "< a",
            "<?pi",
            "<!DOCTYPE r [",
        ] {
            assert!(!is_xml(opens), "{opens}");
        }
        // Past a document type in any case, its internal subset, and a
        // processing instruction.
        for prolog in [
            "<!doctype svg>\n",
            "<!DOCTYPE r [\n<!ENTITY co \"Example > Co\">\n]>\n",
            "<?oxygen RNGSchema=\"r.rng\"?>\n<!-- r -->\n",
        ] {
            let xml = format!("{prolog}<r>\n<a>&co;</a>\n</r>\n");
            assert!(is_xml(&xml), "{xml}");
        }
    }

    #[test]
    fn a_long_xml_document_is_told_by_its_two_ends() {
        // A first element of XML's opened in the head and closed once, at
        // the end of the tail, its lines tags, the line each end cuts aside.
        let head = "<?oxygen a?>\n<log>\n<e>1</e>\n<e>2</e>\nthe line the window cu";
        let tail = "t short\n<e>3</e>\n<e>4</e>\n</log>\n";
        assert!(is_xml_at_ends(head, tail));
        assert!(is_xml_at_ends("<?xml version=\"1.0\"?>", "no end"));
        // Its namespace makes it XML whatever its lines; HTML's element does
        // not, nor lines of words.
        let words = "\nSome words.\nMore words.\n";
        let ns = format!("<answer xmlns=\"urn:a\">{words}");
        assert!(is_xml_at_ends(&ns, &format!("x{words}</answer>")));
        for (head, tail) in [
            (format!("<answer>{words}"), format!("x{words}</answer>")),
            ("<div>\n<p>a</p>\n".into(), "x\n<p>b</p>\n</div>".into()),
            // Most lines words, the line each end cuts, a tag's part, aside.
            ("<log>\nwords\n<e".into(), "x>\nwords\n<e/>\n</log>".into()),
            (
                "<log>\nwords\n<e/>\nab".into(),
                "<cut\nwords\n</log>".into(),
            ),
            // Not closed at the end, or closed before it, in either end.
            ("<log>\n<e/>\n".into(), "x\n<e/>\n</log>\n<log/>".into()),
            ("<log>\n<e/>\n".into(), "x\n<e/>\n".into()),
            ("<log>\n</log>\n<log>\n".into(), "x\n<e/>\n</log>".into()),
            ("<log>\n<e/>\n".into(), "x\n</log>\n<log>\n</log>".into()),
            // Its start tag, or its prolog, not closed within the head.
            ("<log a=\"1\"".into(), "x\n<e/>\n</log>".into()),
            ("<!-- a".into(), "x\n<e/>\n</log>".into()),
            ("words".into(), "x\n</log>".into()),
        ] {
            assert!(!is_xml_at_ends(&head, &tail), "{head} … {tail}");
        }
    }

    #[test]
    fn a_prolog_ends_where_its_last_item_closes_and_not_before() {
        let root = |prolog: &str| Some(prolog.len());
        for prolog in [
            "",
            " \n",
            "<?xml version=\"1.0\"?>\n<?pi a=\"?\"?>\n",
            "<!-- a > b, a -- b -->",
            // Brackets and `>` in quoted literals, none of them a subset.
            "<!DOCTYPE r SYSTEM \"a[1].dtd\">",
            "<!DOCTYPE r PUBLIC '-//A//B>' \"r.dtd\">",
            // A subset whose declarations, comments and instructions hold
            // a `]>` or a quote, closed with whitespace before the `>`.
            "<!DOCTYPE r [\n<!ENTITY a \"]>\">\n<!-- ]> isn't -->\n<?pi ]>?>\n] >\n",
            "<!doctype r [ <!ENTITY b 'x'> ]\n>",
        ] {
            let xml = format!("{prolog}<r/>");
            assert_eq!(prolog_end(xml.as_bytes()), root(prolog), "{xml}");
        }
        // An item not closed is no prolog, whatever follows it.
        for open in [
            "<?pi",
            "<?>",
            "<!-- a",
            "<!-->",
            "<!DOCTYPE r",
            "<!DOCTYPE r [<!ENTITY a \"b\">",
            "<!DOCTYPE r SYSTEM \"a.dtd>",
            "<!DOCTYPE r [<!-- ]> ",
        ] {
            assert_eq!(prolog_end(open.as_bytes()), None, "{open}");
        }
    }

    #[test]
    fn a_prologs_instructions_are_its_own_not_those_it_cites() {
        let xml = b"<?xml version=\"1.0\"?>\n<!-- <?cited?> -->\
            <!DOCTYPE r [<?subset?>]>\n<?own a?><r><?body?></r>";
        let found: Vec<&[u8]> = prolog_instructions(xml).collect();
        assert_eq!(found, [&b"<?xml version=\"1.0\"?>"[..], b"<?own a?>"]);
        // As far as the prolog reads.
        assert_eq!(prolog_instructions(b"<?a?><!-- <?b?>").count(), 1);
        // Nor past an instruction never closed, which holds no other.
        assert_eq!(prolog_instructions(b"<?a?><?b").count(), 1);
    }

    #[test]
    fn a_long_prolog_is_read_in_time_linear_in_it() {
        // A megabyte of declarations: each looked for a `[` up to the end
        // of the text, and this took 24 seconds, from a `.txt` file too.
        for item in ["<!a>", "<?a?>", "<!--a-->", "<!a [<!b>] >", "<!a 'b'>"] {
            assert_linear(
                &format!("a prolog of {item}"),
                25_000,
                |n| format!("{}<r/>", item.repeat(n)),
                |text| {
                    assert_eq!(prolog_end(text.as_bytes()), Some(text.len() - 4));
                    assert!(!is_markdown(text));
                },
            );
        }
    }

    #[test]
    fn a_pattern_or_a_power_is_not_bold() {
        for line in [
            "**/target/** and **/build/**",
            "src/**/*.rs docs/**/*.md",
            "x = 2**3**2 + a**b**c",
            "call(**options, **rest)",
            "f(**n**2) + g(**m**3)",
            "a ** b ** c ** d",
            "****",
        ] {
            assert_eq!(bold_phrases(line), 0, "{line}");
        }
        assert!(!is_markdown("**/target/**\n**/build/**\n"));
        for (line, n) in [
            ("**Source:** Reuters, **Author:** A. Park", 2),
            ("(**one**), **two**", 2),
            ("\u{91cd}**\u{70b9}**\u{5185}", 1),
        ] {
            assert_eq!(bold_phrases(line), n, "{line}");
        }
    }

    #[test]
    fn markdown_saved_as_text_is_told_by_its_markup() {
        assert!(is_markdown("# Minutes\n\nText.\n\n## Attendance\n"));
        assert!(is_markdown("| Year | Total |\n|---|---:|\n| 2024 | 12 |\n"));
        assert!(is_markdown("Run it:\n\n```\nfdoc convert a.pdf\n```\n"));
        assert!(is_markdown("**Source:** Reuters\n**Author:** A. Park\n"));
        assert!(is_markdown("See [the filing](https://example.org/f).\n"));
        // What plain text writes by chance.
        assert!(!is_markdown(
            "# of units\n\nPOLICY NUMBER:\n--------------\n"
        ));
        assert!(!is_markdown("/s/ Ada Park\n------------\nName  | Room\n"));
        assert!(!is_markdown("CHAPTER IV\nController and processor\n"));
        assert!(!is_markdown("Note [1] (see above) and **one** emphasis.\n"));
        // A `](` before any `[` closes no label.
        assert!(!is_markdown("](https://example.org) [x]\n"));
        assert!(is_markdown("](/a) then [b](/c)\n"));
    }

    #[test]
    fn a_long_line_is_told_in_time_linear_in_it() {
        // A megabyte of `](` on one line, with a `[` before it or none:
        // each `](` used to look back over the whole line for a `[`, and
        // this took over eight seconds.
        for open in ["", "["] {
            assert_linear(
                &format!("a line of `](` after {open:?}"),
                50_000,
                |n| format!("{open}x{}", "](".repeat(n)),
                |line| assert!(!is_markdown(line)),
            );
        }
    }

    #[test]
    fn text_in_a_legacy_encoding_is_read_in_the_one_it_is_in() {
        let encoded =
            |text: &str, enc: &'static encoding_rs::Encoding| enc.encode(text).0.into_owned();
        // Windows-1252, and Latin-1, whose letters are the same bytes.
        let western = "Le caf\u{e9} \u{201c}cr\u{e8}me\u{201d} co\u{fb}te 3 \u{20ac}.";
        assert_eq!(decode(encoded(western, encoding_rs::WINDOWS_1252)), western);
        assert_eq!(
            decode(b"D\xe9j\xe0 vu, na\xefve fa\xe7ade".to_vec()),
            "Déjà vu, naïve façade"
        );
        // Read as Windows-1252, these came out as `Ïðîòîêîë` and the like.
        for (text, enc) in [
            (
                "Протокол заседания совета директоров от двенадцатого декабря.",
                encoding_rs::WINDOWS_1251,
            ),
            (
                "Příliš žluťoučký kůň úpěl ďábelské ódy u řeky. Dělníci začnou v únoru, řekl ředitel.",
                encoding_rs::WINDOWS_1250,
            ),
            (
                "これは文字コードを宣言していない日本語のテキストです。",
                encoding_rs::SHIFT_JIS,
            ),
        ] {
            assert_eq!(decode(encoded(text, enc)), text, "{}", enc.name());
        }
        // UTF-16 by its mark, and UTF-8.
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("Протокол".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(decode(utf16), "Протокол");
        assert_eq!(decode("Протокол".as_bytes()), "Протокол");
    }

    #[test]
    fn bytes_decode_by_mark_then_utf8_then_the_declaration_then_a_guess() {
        use encoding_rs::*;
        assert_eq!(decode(b"\xef\xbb\xbfcaf\xc3\xa9"), "café");
        assert_eq!(decode("café".as_bytes()), "café");
        assert_eq!(decode(b"\x93caf\xe9\x94"), "\u{201c}café\u{201d}");
        assert_eq!(decode(vec![0xef, 0xbb, 0xbf, b'a']), "a");
        // UTF-8 handed over owned is the string, not a copy of it.
        for bytes in [b"text".to_vec(), b"\xef\xbb\xbftext".to_vec()] {
            let at = bytes.as_ptr();
            let text = decode(bytes);
            assert_eq!(text.as_ptr(), at);
        }
        assert_eq!(decode(b"\xff\xfea\x00".to_vec()), "a");
        // An XML document by its declaration, past UTF-8, and in UTF-16 by
        // its first tag, marked or not.
        for (label, enc, text) in [
            ("ISO-8859-2", ISO_8859_2, "Zażółć gęślą jaźń"),
            ("iso-8859-7", ISO_8859_7, "Ωmega Αθήνα"),
            ("iso-8859-15", ISO_8859_15, "12 € cœur"),
            ("Shift_JIS", SHIFT_JIS, "東京"),
            ("windows-1250", WINDOWS_1250, "Łódź"),
        ] {
            let xml = format!("<?xml version=\"1.0\" encoding=\"{label}\"?>\n<r>{text}</r>");
            assert_eq!(decode(enc.encode(&xml).0.into_owned()), xml, "{label}");
        }
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><r>é</r>";
        let le: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = xml.encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(decode(le), xml);
        assert_eq!(decode(be), xml);
        // UTF-8 as it says, or as it is whatever it says.
        let xml = "<?xml version=\"1.0\" encoding=\"ISO-8859-2\"?><r>é</r>";
        assert_eq!(decode(xml.as_bytes()), xml);
        // Classic Mac line ends.
        assert_eq!(read("one\rtwo\r\rthree").len(), 2);
    }

    #[test]
    fn past_a_utf8_mark_a_utf16_mark_or_tag_still_decides() {
        let le = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        let be = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
        let utf8 = b"\xEF\xBB\xBF".as_slice();
        for text in ["Déjà vu\n", "<r>\n<v>café</v>\n</r>\n"] {
            assert_eq!(decode([utf8, b"\xFF\xFE", &le(text)].concat()), text);
            assert_eq!(decode([utf8, b"\xFE\xFF", &be(text)].concat()), text);
        }
        // A first tag in UTF-16, unmarked past the UTF-8 mark.
        let xml = "<r>café</r>";
        assert_eq!(decode([utf8, &le(xml)].concat()), xml);
        // A second UTF-8 mark is a character, as it was.
        assert_eq!(decode([utf8, utf8, b"a"].concat()), "\u{FEFF}a");
    }

    #[test]
    fn a_line_ends_at_lf_cr_lf_or_cr_alone() {
        let got: Vec<(usize, &str)> = lines("a\r\nbc\rd\n\r\r\ne\r\r\n").collect();
        assert_eq!(
            got,
            [
                (0, "a"),
                (3, "bc"),
                (6, "d"),
                (8, ""),
                (9, ""),
                (11, "e"),
                (13, ""),
                (15, "")
            ]
        );
        assert_eq!(lines("").collect::<Vec<_>>(), [(0, "")]);
        // Read as the text with its ends rewritten to LF reads.
        let src = "Dear Ada,\r\rThe pilot\r\nruns.\r\n\r\n- one\r- two\r\n  more\rEnd";
        assert_eq!(
            read(src),
            read(&src.replace("\r\n", "\n").replace('\r', "\n"))
        );
        assert_eq!(read(src).len(), 4);
    }

    #[test]
    fn lines_past_the_budget_are_refused_before_they_are_made() {
        use fluree_doc_model::budget::{ELEMENT_BYTES, TEXT_BYTES};
        // A block of 10,000 lines of `abcd`, each held before the block is
        // read: its text and line breaks, and the one paragraph it makes.
        let src = "abcd\n".repeat(10_000);
        let need = 10_000 * 5 * TEXT_BYTES + ELEMENT_BYTES;
        let within = |memory: u64| parse_within(&src, Budget::new(memory, u64::MAX));
        assert_eq!(within(need).unwrap().len(), 1);
        let err = within(need - 1).unwrap_err().to_string();
        assert!(err.contains("past"), "{err}");
        // Refused as the lines are read, before the block is: a budget the
        // lines pass is not reached by the paragraph.
        let lines = within(10_000 * 5 * TEXT_BYTES - 1).unwrap_err().to_string();
        assert!(lines.starts_with("text past"), "{lines}");
    }
}
