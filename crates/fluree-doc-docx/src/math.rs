//! Word equations (OMML, `m:oMath`) as the linear text they say.
//!
//! An equation's text sits in `m:t` runs, and read in order they lose what
//! the layout says: the fraction t<sub>R</sub> over t<sub>0</sub> reads
//! `tRt0`, and the factor 1 over 2.5 reads `12.5`, a number 31 times the one
//! the equation states. Before the body is read, each equation
//! is replaced by one run holding its linear form, in the spirit of
//! UnicodeMath: a fraction `a/b` (a part of more than one term in
//! parentheses), a subscript `RT_STD`, a superscript `10²` or `x^(n+1)`, a
//! root `√(x)`, a delimiter with its own characters, an n-ary operator
//! `∑_(i=1)^n x_i`. Text a tracked change deleted is not read. Anything
//! else reads as its parts in order.

use crate::{shifted, Vert};
use fluree_doc_model::budget::{Budget, TooLarge, CELL_BYTES};
use fluree_doc_ooxml::{attributes, local};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::borrow::Cow;

/// The most elements an equation nests. One read in Word nests a few per
/// structure, a few dozen in all; the tree is read by recursion, which a
/// file of 5,000 nested roots, 1.2 KB of .docx, ran out of stack on.
const MAX_DEPTH: usize = 256;

/// `xml` with each `m:oMath` replaced by a `w:r` holding its linear text.
/// Text without an equation comes back as it is, and so does an equation
/// nested past [`MAX_DEPTH`], which the body's reader reads as its runs in a
/// row, those a tracked change deleted among them.
///
/// An equation is held as a tree while it is read, so each node is spent
/// from `budget` before it is made: 60 million of `<a/>`, a 234 KB .docx,
/// aborted the process at 8 GB.
pub(crate) fn linearize<'a>(xml: &'a str, budget: &mut Budget) -> Result<Cow<'a, str>, TooLarge> {
    if !xml.contains("oMath") {
        return Ok(Cow::Borrowed(xml));
    }
    let mut r = Reader::from_str(xml);
    r.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut out = String::with_capacity(xml.len());
    let mut copied = 0usize;
    // The equation being read: where it starts, and its tree so far.
    let mut start = 0usize;
    let mut stack: Vec<Node> = Vec::new();
    // The elements open past `MAX_DEPTH`, and whether this equation had any.
    let mut past = 0usize;
    let mut too_deep = false;
    loop {
        let before = r.buffer_position() as usize;
        let event = r.read_event_into(&mut buf);
        match event {
            Err(_) => return Ok(Cow::Borrowed(xml)), // the body's reader reports it
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let tag = local(e.name().as_ref()).to_string();
                if stack.is_empty() && tag != "oMath" {
                    buf.clear();
                    continue;
                }
                if stack.is_empty() {
                    start = before;
                }
                if stack.len() == MAX_DEPTH {
                    past += 1;
                    too_deep = true;
                    buf.clear();
                    continue;
                }
                spend(budget, &e)?;
                stack.push(Node::new(tag, &e));
            }
            Ok(Event::Empty(e)) => {
                if let Some(top) = stack.last_mut() {
                    spend(budget, &e)?;
                    top.children
                        .push(Node::new(local(e.name().as_ref()).to_string(), &e));
                }
            }
            Ok(Event::Text(t)) => {
                if let Some(top) = stack.last_mut() {
                    if top.tag == "t" {
                        top.text.push_str(&t.unescape().unwrap_or_default());
                    }
                }
            }
            Ok(Event::End(_)) if past > 0 => past -= 1,
            Ok(Event::End(_)) => {
                if let Some(done) = stack.pop() {
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(done),
                        None if std::mem::take(&mut too_deep) => {}
                        None => {
                            let end = r.buffer_position() as usize;
                            out.push_str(&xml[copied..start]);
                            out.push_str("<w:r><w:t xml:space=\"preserve\">");
                            out.push_str(&escape(&lin(&done)));
                            out.push_str("</w:t></w:r>");
                            copied = end;
                        }
                    }
                }
            }
            _ => {}
        }
        buf.clear();
    }
    if copied == 0 {
        return Ok(Cow::Borrowed(xml));
    }
    out.push_str(&xml[copied..]);
    Ok(Cow::Owned(out))
}

/// Spend what a node costs, its name and value no longer than its tag: one
/// of `<a/>` was measured at about 130 bytes, its place in its parent's
/// children included.
fn spend(budget: &mut Budget, e: &BytesStart<'_>) -> Result<(), TooLarge> {
    budget.spend_cells(1 + (e.len() as u64).div_ceil(CELL_BYTES))
}

struct Node {
    tag: String,
    /// The element's `m:val`, where it has one (a delimiter's or an
    /// operator's character).
    val: Option<String>,
    text: String,
    children: Vec<Node>,
}

impl Node {
    fn new(tag: String, e: &BytesStart<'_>) -> Self {
        let val = attributes(e)
            .find(|a| local(a.key.as_ref()) == "val")
            .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()));
        Node {
            tag,
            val,
            text: String::new(),
            children: Vec::new(),
        }
    }

    fn child(&self, tag: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.tag == tag)
    }

    /// A property's `m:val` (`m:begChr` in `m:dPr`, `m:chr` in `m:naryPr`).
    fn prop(&self, pr: &str, tag: &str) -> Option<&str> {
        self.child(pr)?.child(tag)?.val.as_deref()
    }
}

/// The linear text of an equation or a part of one.
fn lin(n: &Node) -> String {
    match n.tag.as_str() {
        "t" => n.text.clone(),
        // A tracked change's deletion, kept for review: no longer the text.
        "del" | "moveFrom" => String::new(),
        // Formatting, and the properties each structure carries.
        tag if tag.ends_with("Pr") => String::new(),
        "f" => {
            let num = part(n, "num");
            let den = part(n, "den");
            format!("{}/{}", group(&num), group(&den))
        }
        "sSub" => format!("{}_{}", part(n, "e"), group(&part(n, "sub"))),
        "sSup" => format!("{}{}", part(n, "e"), raised(&part(n, "sup"))),
        "sSubSup" => format!(
            "{}_{}{}",
            part(n, "e"),
            group(&part(n, "sub")),
            raised(&part(n, "sup"))
        ),
        "sPre" => format!(
            "_{}{} {}",
            group(&part(n, "sub")),
            raised(&part(n, "sup")),
            part(n, "e")
        ),
        "rad" => {
            let deg = part(n, "deg");
            let root = if deg.trim().is_empty() {
                "√".to_string()
            } else {
                format!("{}√", raised(&deg).trim_start_matches('^'))
            };
            format!("{root}({})", part(n, "e"))
        }
        "d" => {
            let beg = n.prop("dPr", "begChr").unwrap_or("(");
            let end = n.prop("dPr", "endChr").unwrap_or(")");
            // One character, as the format has it: it is written between
            // every two parts, and one of 80 KB between 20,000 of them, a
            // 621-byte .docx, asked for 1.6 GB.
            let sep = n.prop("dPr", "sepChr").unwrap_or(",");
            let sep = &sep[..sep.chars().next().map_or(0, char::len_utf8)];
            let parts: Vec<String> = n
                .children
                .iter()
                .filter(|c| c.tag == "e")
                .map(lin)
                .collect();
            format!("{beg}{}{end}", parts.join(&format!("{sep} ")))
        }
        "nary" => {
            let op = n.prop("naryPr", "chr").unwrap_or("∫");
            let sub = part(n, "sub");
            let sup = part(n, "sup");
            let mut s = op.to_string();
            if !sub.trim().is_empty() {
                s.push('_');
                s.push_str(&group(&sub));
            }
            if !sup.trim().is_empty() {
                s.push('^');
                s.push_str(&group(&sup));
            }
            format!("{s} {}", part(n, "e"))
        }
        "func" => {
            let e = part(n, "e");
            let name = part(n, "fName");
            if e.starts_with('(') {
                format!("{name}{e}")
            } else {
                format!("{name} {e}")
            }
        }
        // A mark over or under one character, as Unicode combines it: an
        // accent's own (a circumflex where it names none), a bar over or,
        // where it says no place, under. What it marks is read once: read
        // again at each level, nested marks cost twice as much a level.
        "acc" | "bar" => {
            let mut s = children(n);
            if s.chars().count() == 1 {
                s.push_str(match n.tag.as_str() {
                    "acc" => n.prop("accPr", "chr").unwrap_or("\u{0302}"),
                    _ if n.prop("barPr", "pos") == Some("top") => "\u{0305}",
                    _ => "\u{0332}",
                });
            }
            s
        }
        "eqArr" => n
            .children
            .iter()
            .filter(|c| c.tag == "e")
            .map(lin)
            .collect::<Vec<_>>()
            .join("; "),
        "limLow" => format!("{}_{}", part(n, "e"), group(&part(n, "lim"))),
        "limUpp" => format!("{}^{}", part(n, "e"), group(&part(n, "lim"))),
        _ => children(n),
    }
}

/// An element's children, linear, in order.
fn children(n: &Node) -> String {
    n.children.iter().map(lin).collect()
}

/// A structure's part by name, linear.
fn part(n: &Node, tag: &str) -> String {
    n.child(tag).map(lin).unwrap_or_default()
}

/// A part that is one term reads as it is; one of several in parentheses,
/// so `a+b/c` is never read for `(a+b)/c`.
fn group(s: &str) -> String {
    let s = s.trim();
    if !s.is_empty() && one_term(s) {
        s.to_string()
    } else {
        format!("({s})")
    }
}

/// A name or number, subscripted or not (`4.7`, `RT_STD`, `A_(NA2HP, i)`),
/// or a part already in parentheses.
fn one_term(s: &str) -> bool {
    let word = |t: &str| {
        !t.is_empty()
            && t.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '.' | ',' | '\u{0300}'..='\u{036F}'))
    };
    let wrapped = |t: &str| t.starts_with('(') && t.ends_with(')') && balanced(&t[1..t.len() - 1]);
    if word(s) || wrapped(s) {
        return true;
    }
    match s.split_once('_') {
        Some((base, sub)) => word(base) && (word(sub) || wrapped(sub)),
        None => false,
    }
}

fn balanced(s: &str) -> bool {
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// A superscript: its own characters where every one has a raised form
/// (`10²`, `x⁻¹`, `Na⁺`), else `^` and the part.
fn raised(s: &str) -> String {
    let s = s.trim();
    // A bracket opened on the line closes there, as in a raised run.
    let paired = s.contains('(') && s.contains(')');
    let up: Option<String> = s
        .chars()
        .map(|c| {
            if matches!(c, '(' | ')') && !paired {
                Some(c)
            } else {
                shifted(c, Vert::Super)
            }
        })
        .collect();
    match up {
        Some(u) if !u.is_empty() => u,
        _ => format!("^{}", group(s)),
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluree_doc_model::scaling::assert_linear;

    fn linearize(xml: &str) -> Cow<'_, str> {
        super::linearize(xml, &mut Budget::default()).unwrap()
    }

    fn eq(body: &str) -> String {
        let xml = format!(
            "<w:p xmlns:w=\"w\" xmlns:m=\"m\"><w:r><w:t>before </w:t></w:r><m:oMath>{body}</m:oMath><w:r><w:t> after</w:t></w:r></w:p>"
        );
        let out = linearize(&xml).into_owned();
        let start = out.find("preserve\">").expect("replaced") + "preserve\">".len();
        let end = out[start..].find("</w:t>").unwrap() + start;
        out[start..end].to_string()
    }

    fn r(t: &str) -> String {
        format!("<m:r><m:rPr><m:sty m:val=\"p\"/></m:rPr><w:rPr><w:rFonts w:ascii=\"Cambria Math\"/></w:rPr><m:t>{t}</m:t></m:r>")
    }

    fn sub(e: &str, s: &str) -> String {
        format!(
            "<m:sSub><m:sSubPr><m:ctrlPr/></m:sSubPr><m:e>{}</m:e><m:sub>{}</m:sub></m:sSub>",
            r(e),
            r(s)
        )
    }

    #[test]
    fn a_fraction_of_subscripts_reads_as_a_ratio() {
        let f = format!(
            "<m:f><m:fPr><m:ctrlPr/></m:fPr><m:num>{}</m:num><m:den>{}</m:den></m:f>",
            sub("t", "R"),
            sub("t", "0")
        );
        assert_eq!(eq(&format!("{}{f}", r("k="))), "k=t_R/t_0");
    }

    #[test]
    fn one_over_a_number_is_never_another_number() {
        let f = format!(
            "<m:f><m:num>{}</m:num><m:den>{}</m:den></m:f>",
            r("1"),
            r("2.5")
        );
        assert_eq!(
            eq(&format!("{}{}{f}{}", r("a"), r("•"), r("•d"))),
            "a•1/2.5•d"
        );
    }

    #[test]
    fn a_part_of_several_terms_is_grouped() {
        let f = format!(
            "<m:f><m:num>{}</m:num><m:den>{}</m:den></m:f>",
            r("a+b"),
            r("c")
        );
        assert_eq!(eq(&f), "(a+b)/c");
        let s = format!(
            "<m:sSub><m:e>{}</m:e><m:sub>{}</m:sub></m:sSub>",
            r("C"),
            r("KCl, i")
        );
        assert_eq!(eq(&s), "C_(KCl, i)");
        let f = format!("<m:f><m:num>{s}</m:num><m:den>{}</m:den></m:f>", r("a"));
        assert_eq!(eq(&f), "C_(KCl, i)/a");
    }

    #[test]
    fn a_superscript_of_digits_is_raised() {
        let s = format!(
            "<m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup>",
            r("10"),
            r("2")
        );
        assert_eq!(eq(&s), "10²");
        let s = format!(
            "<m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup>",
            r("x"),
            r("n+1")
        );
        assert_eq!(eq(&s), "x^(n+1)");
        let s = format!(
            "<m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup>",
            r("Na"),
            r("+")
        );
        assert_eq!(eq(&s), "Na\u{207A}");
        let s = format!(
            "{}<m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup>",
            r("(1 g∙c"),
            r("m"),
            r("-3)")
        );
        assert_eq!(eq(&s), "(1 g∙cm\u{207B}\u{B3})");
    }

    #[test]
    fn accents_and_bars_keep_their_own_marks() {
        let acc = |pr: &str| format!("<m:acc>{pr}<m:e>{}</m:e></m:acc>", r("x"));
        assert_eq!(eq(&acc("")), "x\u{0302}");
        assert_eq!(
            eq(&acc("<m:accPr><m:chr m:val=\"\u{0307}\"/></m:accPr>")),
            "x\u{0307}"
        );
        let bar = |pr: &str| format!("<m:bar>{pr}<m:e>{}</m:e></m:bar>", r("x"));
        assert_eq!(
            eq(&bar("<m:barPr><m:pos m:val=\"top\"/></m:barPr>")),
            "x\u{0305}"
        );
        assert_eq!(eq(&bar("")), "x\u{0332}");
    }

    #[test]
    fn text_a_tracked_change_deleted_is_not_read() {
        let body = format!(
            "{}<w:del w:id=\"1\" w:author=\"A\">{}</w:del><w:ins w:id=\"2\" w:author=\"A\">{}</w:ins>",
            r("x="),
            r("2"),
            r("3")
        );
        assert_eq!(eq(&body), "x=3");
    }

    #[test]
    fn delimiters_roots_and_sums_keep_their_characters() {
        let d = format!("<m:d><m:dPr><m:begChr m:val=\"[\"/><m:endChr m:val=\"]\"/></m:dPr><m:e>{}</m:e><m:e>{}</m:e></m:d>", r("a"), r("b"));
        assert_eq!(eq(&d), "[a, b]");
        let rad = format!(
            "<m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/><m:e>{}</m:e></m:rad>",
            r("x")
        );
        assert_eq!(eq(&rad), "√(x)");
        let n = format!(
            "<m:nary><m:naryPr><m:chr m:val=\"∑\"/></m:naryPr><m:sub>{}</m:sub><m:sup>{}</m:sup><m:e>{}</m:e></m:nary>",
            r("i=1"),
            r("n"),
            sub("x", "i")
        );
        assert_eq!(eq(&n), "∑_(i=1)^n x_i");
    }

    #[test]
    fn an_element_of_many_attributes_is_read_in_linear_time() {
        // Read with quick-xml's check for a name given twice, 100,000
        // attributes (a 224 KB .docx) took 6 s in a release build.
        let xml = |n: usize| {
            let many: String = (0..n).map(|i| format!(" a{i}=\"\"")).collect();
            format!("<m:oMath><m:r{many}><m:t>x</m:t></m:r></m:oMath>")
        };
        assert_linear("one element's attributes", 2_000, xml, |x| {
            assert!(matches!(linearize(x), Cow::Owned(_)));
        });
    }

    /// `x` under `n` of `tag`, one in the other's `m:e`.
    fn nested(tag: &str, n: usize) -> String {
        let open = format!("<m:{tag}><m:e>").repeat(n);
        let close = format!("</m:e></m:{tag}>").repeat(n);
        format!("<m:oMath>{open}<m:r><m:t>x</m:t></m:r>{close}</m:oMath>")
    }

    #[test]
    fn an_equation_nested_past_the_bound_is_left_as_it_is() {
        // `m:oMath`, two elements a root, a box, then `m:r` and `m:t`.
        let boxed = |n: usize| {
            nested("rad", n)
                .replace("<m:r>", "<m:box><m:r>")
                .replace("</m:r>", "</m:r></m:box>")
        };
        let most = (MAX_DEPTH - 4) / 2;
        assert_eq!(2 * most + 4, MAX_DEPTH);
        assert!(linearize(&boxed(most)).contains("√(x)"));
        let past = nested("rad", most + 1); // one element past it
        assert!(matches!(linearize(&past), Cow::Borrowed(_)));
        // Far past it, on the 2 MiB of a spawned thread's stack.
        let deep = nested("rad", 100_000);
        assert!(matches!(linearize(&deep), Cow::Borrowed(_)));
        // An equation inside it, after the deep part, is still inside it.
        let inner = deep.replace("</m:oMath>", &format!("{}</m:oMath>", nested("rad", 1)));
        assert!(matches!(linearize(&inner), Cow::Borrowed(_)));
        // The equation after it reads.
        let both = format!("{deep}{}", nested("rad", 1));
        let out = linearize(&both);
        assert!(out.starts_with(&deep) && out.ends_with(">√(x)</w:t></w:r>"));
    }

    #[test]
    fn an_equation_is_held_within_the_budget() {
        let xml = format!("<m:oMath>{}</m:oMath>", "<a/>".repeat(1_000));
        let spent = 2 * 1_001 * CELL_BYTES;
        assert!(super::linearize(&xml, &mut Budget::new(spent, 0)).is_ok());
        assert!(super::linearize(&xml, &mut Budget::new(spent - 1, 0)).is_err());
    }

    #[test]
    fn a_separator_is_one_character() {
        let d = |sep: &str| {
            let e = "<m:e><m:r><m:t>x</m:t></m:r></m:e>".repeat(3);
            eq(&format!(
                "<m:d><m:dPr><m:sepChr m:val=\"{sep}\"/></m:dPr>{e}</m:d>"
            ))
        };
        assert_eq!(d("│"), "(x│ x│ x)");
        assert_eq!(d(""), "(x x x)");
        assert_eq!(d(&"│".repeat(1_000)), "(x│ x│ x)");
    }

    #[test]
    fn nested_marks_are_each_read_once() {
        // Read twice a level, 120 levels would never end.
        for (tag, marked) in [("acc", "x\u{0302}"), ("bar", "x\u{0332}")] {
            let out = linearize(&nested(tag, 120)).into_owned();
            assert!(out.contains(&format!(">{marked}</w:t>")), "{out}");
        }
    }

    #[test]
    fn text_around_the_equation_is_kept_and_text_without_one_is_untouched() {
        let xml = "<w:p><w:r><w:t>a &amp; b</w:t></w:r></w:p>";
        assert!(matches!(linearize(xml), Cow::Borrowed(_)));
        let out = linearize("<w:p><w:r><w:t>x</w:t></w:r><m:oMath><m:r><m:t>a&lt;b</m:t></m:r></m:oMath><w:r><w:t>y</w:t></w:r></w:p>");
        assert_eq!(out, "<w:p><w:r><w:t>x</w:t></w:r><w:r><w:t xml:space=\"preserve\">a&lt;b</w:t></w:r><w:r><w:t>y</w:t></w:r></w:p>");
    }
}
