//! What a file is, told by how it opens: the one decision [`crate::sniff`]
//! and [`crate::read_within`] both take.
//!
//! A file is read up to its root and no further, character by character:
//! past the XML declaration, comments, processing instructions and a
//! document type with its internal subset, however long they run. Nothing
//! read before the root is kept but a bounded head of the document type
//! (for its name and its public identifier) and of the root's start tag (its name and
//! the namespace it declares), so telling a file costs a few kilobytes of
//! memory whatever its size, and time in proportion to its prolog; and,
//! for a file whose XML declaration names an 8-bit encoding, one pass over
//! its bytes besides, to tell whether they are what the declaration says
//! (see [`crate::record::chars`]).

use crate::record::Syntax;
use crate::vocabulary::{vocabulary_of, Vocabulary};
use crate::Sniffed;
use std::iter::Peekable;

/// How much of a name, an attribute's value or a document type's
/// declaration is kept: no namespace, root name or public identifier a
/// vocabulary is told by runs past it.
const KEPT: usize = 1024;

/// The most the words a head is told by hold at once, in the allocator's
/// blocks ([`crate::record::heap`]): what [`crate::read_within`] charges
/// while the head is told, and gives back once it is.
///
/// Reading the root's start tag holds the most: the document type's public
/// identifier, the root's name, the attribute naming its namespace, an
/// attribute's name, and either its value growing (the block of `KEPT`
/// bytes it leaves and the one it grows into) beside the namespace kept,
/// or its value beside the namespace kept and the one replacing it: the
/// same blocks, `KEPT` bytes taking no more than `KEPT + 3`. Each word is
/// [`KEPT`] characters at most, so up to `KEPT + 3` bytes, in a block
/// grown to twice its length by pushes.
pub(crate) fn most_held() -> usize {
    use crate::record::heap;
    let kept = KEPT + 3;
    let grown = 2 * KEPT;
    heap(kept) // the public identifier
        + heap(grown) // the root's name
        + heap(kept + "xmlns:".len()) // the attribute naming its namespace
        + heap(grown) // an attribute's name
        + heap(grown) // its value
        + 2 * heap(kept) // the block it grew from and the namespace, or two namespaces
}

/// What `chars`, a file's text from its start, is: a record and its
/// notation, a document in an XML document vocabulary, or (`None`)
/// neither.
///
/// Whitespace and a byte order mark aside, a file opening with `<` is XML:
/// an AXF export when its root is `AXFRoot`, a document when its root or
/// its document type declares a document vocabulary ([`root_vocabulary`]),
/// and otherwise an XML record (one with no root is refused by the reader,
/// which says why). A file opening with `{` and then, whitespace aside, a
/// key's `"` or the `}` of an empty object is JSON; one opening with `{`
/// and anything else is no JSON object (an RTF file opens `{\rtf1`). A
/// file opening with `[` and then an object's `{`, a string's `"` or the
/// `]` of an empty array is JSON too, which the reader refuses for what it
/// holds (a record is one object, not a list of them). So is one opening
/// with `[` and a number or a literal (`[1, 2]`, `[null]`) when the whole
/// file is a JSON array: an INI section opens alike (`[1]`), and the file
/// is read to its end, or to its first character that is no JSON, to tell
/// them apart. One opening with `[` and anything else (`[section]`,
/// `[[table]]`) is no JSON.
pub(crate) fn classify(chars: impl Iterator<Item = char>) -> Option<Sniffed> {
    let mut it = chars
        .skip_while(|c| c.is_whitespace() || *c == '\u{feff}')
        .peekable();
    match *it.peek()? {
        '<' => Some(match root(&mut it) {
            Some(root) if root.name == crate::axf::ROOT => Sniffed::Record(Syntax::Axf),
            Some(root) => match root_vocabulary(&root) {
                Some(vocabulary) => Sniffed::Document(vocabulary),
                None => Sniffed::Record(Syntax::Xml),
            },
            None => Sniffed::Record(Syntax::Xml),
        }),
        open @ ('{' | '[') => {
            it.next();
            let mut json = Json { it };
            json.space();
            let next = *json.it.peek()?;
            let is = match (open, next) {
                ('{', _) => matches!(next, '"' | '}'),
                (_, '{' | '"' | ']') => true,
                // A number or a literal could open an INI section
                // (`[1]`, `[n]`) as well as a list: the list is JSON to
                // its end.
                (_, '-' | '0'..='9' | 't' | 'f' | 'n') => json.items(1) && json.ends(),
                _ => false,
            };
            is.then_some(Sniffed::Record(Syntax::Json))
        }
        _ => None,
    }
}

/// JSON read for its grammar alone, a character at a time: nothing is
/// kept, so the cost is a pass over what is read.
struct Json<I: Iterator<Item = char>> {
    it: std::iter::Peekable<I>,
}

impl<I: Iterator<Item = char>> Json<I> {
    fn space(&mut self) {
        while matches!(self.it.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.it.next();
        }
    }

    /// Whether nothing but whitespace is left.
    fn ends(&mut self) -> bool {
        self.space();
        self.it.next().is_none()
    }

    /// Whether a value follows, `depth` arrays and objects down.
    fn value(&mut self, depth: usize) -> bool {
        self.space();
        match self.it.next() {
            Some('{') => self.members(depth + 1),
            Some('[') => self.items(depth + 1),
            Some('"') => self.string(),
            Some(c @ ('-' | '0'..='9')) => self.number(c),
            Some('t') => self.word("rue"),
            Some('f') => self.word("alse"),
            Some('n') => self.word("ull"),
            _ => false,
        }
    }

    /// The rest of an array, past its `[`.
    fn items(&mut self, depth: usize) -> bool {
        if depth > crate::json::MAX_DEPTH {
            return false;
        }
        self.space();
        if self.it.next_if_eq(&']').is_some() {
            return true;
        }
        loop {
            if !self.value(depth) {
                return false;
            }
            self.space();
            match self.it.next() {
                Some(',') => {}
                Some(']') => return true,
                _ => return false,
            }
        }
    }

    /// The rest of an object, past its `{`.
    fn members(&mut self, depth: usize) -> bool {
        if depth > crate::json::MAX_DEPTH {
            return false;
        }
        self.space();
        if self.it.next_if_eq(&'}').is_some() {
            return true;
        }
        loop {
            self.space();
            if self.it.next() != Some('"') || !self.string() {
                return false;
            }
            self.space();
            if self.it.next() != Some(':') || !self.value(depth) {
                return false;
            }
            self.space();
            match self.it.next() {
                Some(',') => {}
                Some('}') => return true,
                _ => return false,
            }
        }
    }

    /// The rest of a string, past its `"`.
    fn string(&mut self) -> bool {
        loop {
            match self.it.next() {
                None => return false,
                Some('"') => return true,
                Some('\\') => match self.it.next() {
                    Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => {}
                    Some('u') => {
                        if !(0..4).all(|_| self.it.next().is_some_and(|c| c.is_ascii_hexdigit())) {
                            return false;
                        }
                    }
                    _ => return false,
                },
                Some(c) if c < ' ' => return false,
                Some(_) => {}
            }
        }
    }

    /// The rest of a number, past its first character:
    /// `-?(0|[1-9][0-9]*)(.[0-9]+)?([eE][+-]?[0-9]+)?`.
    fn number(&mut self, first: char) -> bool {
        let first = match first {
            '-' => match self.it.next() {
                Some(c) if c.is_ascii_digit() => c,
                _ => return false,
            },
            c => c,
        };
        if first != '0' {
            self.digits();
        }
        if self.it.next_if_eq(&'.').is_some() && self.digits() == 0 {
            return false;
        }
        if self.it.next_if(|c| matches!(c, 'e' | 'E')).is_some() {
            self.it.next_if(|c| matches!(c, '+' | '-'));
            if self.digits() == 0 {
                return false;
            }
        }
        true
    }

    fn digits(&mut self) -> usize {
        let mut n = 0;
        while self.it.next_if(char::is_ascii_digit).is_some() {
            n += 1;
        }
        n
    }

    /// Whether the rest of a literal follows.
    fn word(&mut self, rest: &str) -> bool {
        rest.chars().all(|c| self.it.next() == Some(c))
    }
}

/// An XML file's root element, as much of it as tells what the file is.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Root {
    /// The root's name as written, its prefix included.
    pub(crate) name: String,
    /// The namespace the root declares for its own name: `xmlns`, or
    /// `xmlns:p` for a root named `p:…`.
    pub(crate) namespace: Option<String>,
    /// The public identifier of the document type, when one is declared
    /// before the root.
    pub(crate) public_id: Option<String>,
    /// Whether the document type declared before the root is named `html`
    /// (`<!DOCTYPE html>`), in any case.
    pub(crate) html_doctype: bool,
}

/// The name of the root element of the XML text `chars`, as written, its
/// prefix included; `None` when the text does not open with `<`
/// (whitespace and a byte order mark aside) or ends before its root.
pub(crate) fn root_name(chars: impl Iterator<Item = char>) -> Option<String> {
    let mut it = chars
        .skip_while(|c| c.is_whitespace() || *c == '\u{feff}')
        .peekable();
    if *it.peek()? != '<' {
        return None;
    }
    root(it).map(|root| root.name)
}

/// The document vocabulary `root` is in, if any: by its namespace, its
/// document type's public identifier, or a root or a document type named
/// `html` (an HTML5 page may leave its `<html>` tag out).
pub(crate) fn root_vocabulary(root: &Root) -> Option<Vocabulary> {
    let local = root
        .name
        .split_once(':')
        .map_or(root.name.as_str(), |(_, l)| l);
    if local.eq_ignore_ascii_case("html") || root.html_doctype {
        return Some(Vocabulary::Xhtml);
    }
    vocabulary_of(root.namespace.as_deref(), root.public_id.as_deref())
}

/// The root element of the XML text `chars`, read past whatever comes
/// before it; `None` when the text ends first, or closes an element before
/// opening any.
pub(crate) fn root(chars: impl Iterator<Item = char>) -> Option<Root> {
    let mut it = chars.peekable();
    let mut public_id = None;
    let mut html_doctype = false;
    loop {
        // Text before the root is passed over, as a lenient parser does.
        it.find(|c| *c == '<')?;
        match *it.peek()? {
            '?' => past(&mut it, "?>")?,
            '!' => {
                it.next();
                if it.next_if_eq(&'-').is_some() && it.next_if_eq(&'-').is_some() {
                    past(&mut it, "-->")?;
                    continue;
                }
                let declaration = declaration(&mut it)?;
                let keyword = declaration.get(..7).unwrap_or_default();
                if keyword.eq_ignore_ascii_case("DOCTYPE") {
                    public_id = public_id_of(&declaration);
                    html_doctype = doctype_name_of(&declaration).eq_ignore_ascii_case("html");
                }
            }
            '/' => return None,
            _ => {
                let mut root = start_tag(&mut it, public_id);
                root.html_doctype = html_doctype;
                return Some(root);
            }
        }
    }
}

/// Read past the next `end`; `None` when the text ends first.
fn past(it: &mut impl Iterator<Item = char>, end: &str) -> Option<()> {
    let end: Vec<char> = end.chars().collect();
    let mut matched = 0;
    for c in it {
        // A mismatch restarts the match, at this character when it opens
        // `end`; a third dash keeps the two before it (`--->` closes a
        // comment).
        if c == end[matched] {
            matched += 1;
            if matched == end.len() {
                return Some(());
            }
        } else if end.len() == 3 && matched == 2 && c == '-' {
            // `---`: still two dashes in a row.
        } else {
            matched = usize::from(c == end[0]);
        }
    }
    None
}

/// A markup declaration after its `<!`, read to its closing `>`: quoted
/// literals, and a document type's internal subset in brackets with the
/// comments and processing instructions in it, are read through. A quote
/// or a bracket inside a comment or a processing instruction is a
/// character of it and opens nothing. Returns its first [`KEPT`]
/// characters; `None` when the text ends first.
fn declaration<I: Iterator<Item = char>>(it: &mut Peekable<I>) -> Option<String> {
    let mut kept = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    // The last three characters read, for a comment opening in the subset.
    let mut last = ['\0'; 3];
    loop {
        let c = it.next()?;
        if kept.len() < KEPT {
            kept.push(c);
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '[' => depth += 1,
                ']' => depth = depth.saturating_sub(1),
                '>' if depth == 0 => return Some(kept),
                // A comment or a processing instruction in the subset may
                // hold a quote, a bracket or a `>`.
                '-' if depth > 0 && last == ['<', '!', '-'] => past(it, "-->")?,
                '?' if depth > 0 && last[2] == '<' => past(it, "?>")?,
                _ => {}
            },
        }
        last = [last[1], last[2], c];
    }
}

/// The name a document type's declaration gives its root (`html` in
/// `DOCTYPE html PUBLIC "…"`); empty when it gives none.
fn doctype_name_of(doctype: &str) -> &str {
    let rest = doctype.get(7..).unwrap_or_default().trim_start();
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '[' | '>'))
        .unwrap_or(rest.len());
    &rest[..end]
}

/// The public identifier of a document type's declaration: the quoted
/// literal after `PUBLIC` (`html PUBLIC "-//W3C//DTD XHTML 1.0 Strict//EN"
/// "…"`).
pub(crate) fn public_id_of(doctype: &str) -> Option<String> {
    let at = doctype.find("PUBLIC")?;
    let rest = doctype[at + "PUBLIC".len()..].trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    rest[1..].split_once(quote).map(|(id, _)| id.to_string())
}

/// The root's start tag, after its `<`: its name and the namespace it
/// declares for it. Read to the tag's end, or to the end of the text.
fn start_tag<I: Iterator<Item = char>>(it: &mut Peekable<I>, public_id: Option<String>) -> Root {
    let ends_name = |c: &char| c.is_whitespace() || matches!(c, '>' | '/' | '=');
    let name = word(it, ends_name);
    let wanted = match name.split_once(':') {
        Some((prefix, _)) => format!("xmlns:{prefix}"),
        None => "xmlns".to_string(),
    };
    let mut namespace = None;
    loop {
        while it.next_if(|c| c.is_whitespace()).is_some() {}
        match it.peek() {
            None | Some('>' | '/') => break,
            Some(_) => {}
        }
        let attribute = word(it, ends_name);
        while it.next_if(|c| c.is_whitespace()).is_some() {}
        if it.next_if_eq(&'=').is_none() {
            // An attribute with no value is no well-formed XML; the reader
            // says so. Nothing to keep of it here.
            if attribute.is_empty() {
                it.next();
            }
            continue;
        }
        while it.next_if(|c| c.is_whitespace()).is_some() {}
        let value = match it.next_if(|c| matches!(c, '"' | '\'')) {
            Some(q) => {
                let value = word(it, |c| *c == q);
                it.next();
                value
            }
            None => word(it, |c| c.is_whitespace() || matches!(c, '>' | '/')),
        };
        if attribute == wanted {
            namespace = Some(value.trim().to_string());
        }
    }
    Root {
        name,
        namespace,
        public_id,
        html_doctype: false,
    }
}

/// The characters up to the first `ends` (left unread), the first
/// [`KEPT`] of them kept.
fn word<I: Iterator<Item = char>>(it: &mut Peekable<I>, ends: impl Fn(&char) -> bool) -> String {
    let mut kept = String::new();
    while let Some(c) = it.next_if(|c| !ends(c)) {
        if kept.len() < KEPT {
            kept.push(c);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> Option<Sniffed> {
        classify(text.chars())
    }

    fn root_of(text: &str) -> Option<Root> {
        root(text.chars())
    }

    #[test]
    fn the_root_is_found_past_the_prolog_however_long() {
        let notice = "x".repeat(200_000);
        let page = format!(
            "<?xml version='1.0'?>\n<!-- {notice} -->\n<?pi {notice}?>\
             <html xmlns=\"http://www.w3.org/1999/xhtml\"><body/></html>"
        );
        assert_eq!(of(&page), Some(Sniffed::Document(Vocabulary::Xhtml)));
        let asset = format!("<!-- {notice} --><AXFRoot><MAObject/></AXFRoot>");
        assert_eq!(of(&asset), Some(Sniffed::Record(Syntax::Axf)));
    }

    #[test]
    fn a_root_is_named_as_written_past_the_prolog() {
        let name = |text: &str| root_name(text.chars());
        assert_eq!(
            name("\u{feff} <?xml version='1.0'?><!-- c --><!DOCTYPE a><dc:item x='1'>"),
            Some("dc:item".into())
        );
        assert_eq!(
            name("<article><title>T</title></article>"),
            Some("article".into())
        );
        assert_eq!(name("{\"a\": 1}"), None);
        assert_eq!(name("text <b>"), None);
        assert_eq!(name("<!-- never ends"), None);
    }

    #[test]
    fn a_document_type_s_subset_is_read_through() {
        // An internal subset with a `>` in a literal and in a comment, a
        // quote in a comment, and an entity longer than what is kept.
        let entity = "y".repeat(5_000);
        let book = format!(
            "<!DOCTYPE book PUBLIC \"-//OASIS//DTD DocBook XML V4.5//EN\" \"x.dtd\" [\n\
             <!ENTITY big \"{entity}\">\n<!ENTITY gt2 '>'><!ENTITY close \"]><decoy/>\">\n<!-- don't > stop -->\n]>\n<book/>"
        );
        let r = root_of(&book).unwrap();
        assert_eq!(r.name, "book");
        assert_eq!(
            r.public_id.as_deref(),
            Some("-//OASIS//DTD DocBook XML V4.5//EN")
        );
        assert_eq!(of(&book), Some(Sniffed::Document(Vocabulary::DocBook)));
    }

    // A processing instruction in the subset is read through like a
    // comment: a quote in it opens no literal, and a bracket in it neither
    // closes the subset nor hides the root behind it.
    #[test]
    fn a_processing_instruction_in_the_subset_holds_what_it_holds() {
        let page = "<!DOCTYPE html [ <?pi don't?> ]>                    <html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Para</p></body></html>";
        assert_eq!(of(page), Some(Sniffed::Document(Vocabulary::Xhtml)));
        assert!(matches!(
            crate::read(page.as_bytes()),
            Err(crate::RecordError::NotARecord(_))
        ));
        let r = root_of("<!DOCTYPE r [ <?pi a]b?> <!ENTITY e 'x'> ]><r/>").unwrap();
        assert_eq!(r.name, "r");
        // A decoy root inside the instruction is none.
        let record =
            "<!DOCTYPE r [ <?pi ]><html xmlns='http://www.w3.org/1999/xhtml'>?> ]><r><a>1</a></r>";
        assert_eq!(root_of(record).unwrap().name, "r");
        assert_eq!(of(record), Some(Sniffed::Record(Syntax::Xml)));
    }

    // An HTML5 page may leave its `<html>` tag out: a document type named
    // `html` says it is one, whatever its root, in any case. One named
    // otherwise, or one whose name only opens with `html`, says nothing.
    #[test]
    fn a_document_type_named_html_makes_a_page() {
        for page in [
            "<!DOCTYPE html>\n<p>No html element.</p>",
            "<!doctype HTML><div><p>x</p></div>",
            "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\"><body><p>x</p></body>",
            "<!DOCTYPE html[<!ENTITY e 'x'>]><p>&e;</p>",
        ] {
            assert_eq!(
                of(page),
                Some(Sniffed::Document(Vocabulary::Xhtml)),
                "{page}"
            );
        }
        for record in [
            "<!DOCTYPE record><record><p>x</p></record>",
            "<!DOCTYPE htmlish><record/>",
            "<!-- <!DOCTYPE html> --><record/>",
        ] {
            assert_eq!(of(record), Some(Sniffed::Record(Syntax::Xml)), "{record}");
        }
    }

    #[test]
    fn the_root_s_own_namespace_is_the_one_read() {
        let r =
            root_of(r#"<s:svg a = 'x' xmlns:t="urn:t" xmlns:s = "http://www.w3.org/2000/svg">"#)
                .unwrap();
        assert_eq!(r.name, "s:svg");
        assert_eq!(r.namespace.as_deref(), Some("http://www.w3.org/2000/svg"));
        let r = root_of(r#"<story xmlns:h="http://www.w3.org/1999/xhtml"/>"#).unwrap();
        assert_eq!(r.namespace, None);
    }

    #[test]
    fn a_comment_ends_at_its_first_close_whatever_dashes_precede_it() {
        assert_eq!(root_of("<!-- a ---><r/>").unwrap().name, "r");
        assert_eq!(root_of("<!-- a --><r/>").unwrap().name, "r");
    }

    #[test]
    fn no_root_is_none() {
        assert_eq!(
            root_of("<?xml version='1.0'?><!-- only a comment -->"),
            None
        );
        assert_eq!(root_of("<!-- never closed"), None);
        assert_eq!(root_of("</end>"), None);
        assert_eq!(root_of("plain text"), None);
        // XML with no root is still sniffed as XML: the reader says why it
        // is no record.
        assert_eq!(of("<!-- only -->"), Some(Sniffed::Record(Syntax::Xml)));
    }

    #[test]
    fn json_opens_with_a_key_or_an_empty_object() {
        assert_eq!(of(" {\"a\": 1}"), Some(Sniffed::Record(Syntax::Json)));
        assert_eq!(of("{\n\t}"), Some(Sniffed::Record(Syntax::Json)));
        assert_eq!(of("{\\rtf1\\ansi Hello}"), None);
        assert_eq!(of("{ 1: 2 }"), None);
        assert_eq!(of("{"), None);
        // An array is JSON, which the reader refuses as no record; a
        // bracket opening anything else is not.
        assert_eq!(of("[{\"a\": 1}]"), Some(Sniffed::Record(Syntax::Json)));
        assert_eq!(of(" [\n \"a\"]"), Some(Sniffed::Record(Syntax::Json)));
        assert_eq!(of("[ ]"), Some(Sniffed::Record(Syntax::Json)));
        assert_eq!(of("[section]\nkey = 1"), None);
        assert_eq!(of("[[table]]"), None);
        assert_eq!(of("["), None);
        // A number or a literal after the bracket is JSON when the whole
        // file is a JSON array; an INI section opens like one, and is not.
        for json in [
            "[1, 2]",
            "\n[ null ]\n",
            "[-1.5e3, true, false, {\"a\": [0]}, \"\\u00e9\\n\"]",
        ] {
            assert_eq!(of(json), Some(Sniffed::Record(Syntax::Json)), "{json}");
        }
        for not in [
            "[1]\nkey = 1",
            "[n]\nkey = 1",
            "[1, 2",
            "[1, 2] x",
            "[01]",
            "[1.]",
            "[-]",
            "[1e]",
            "[tru]",
            "[1, \"a\\x\"]",
            "[1, {\"a\" 1}]",
            "[1, {a: 1}]",
        ] {
            assert_eq!(of(not), None, "{not}");
        }
        // Read to its end, an array nests no deeper than the reader takes:
        // a million brackets or objects open are no JSON, and do not
        // overflow the stack telling it.
        let deep = 100;
        let nested = format!("[1, {}{}]", "[".repeat(deep), "]".repeat(deep));
        assert_eq!(of(&nested), Some(Sniffed::Record(Syntax::Json)));
        assert_eq!(of(&format!("[1, {}", "[".repeat(1_000_000))), None);
        assert_eq!(of(&format!("[1, {}", "{\"a\": ".repeat(1_000_000))), None);
    }

    #[test]
    fn what_is_kept_is_bounded() {
        let long = "n".repeat(3 * KEPT);
        let r = root_of(&format!("<{long} xmlns='{long}'/>")).unwrap();
        assert_eq!((r.name.len(), r.namespace.unwrap().len()), (KEPT, KEPT));
    }

    // What telling a head holds at its peak is never more than
    // `most_held`, which `read_within` charges while it is told, for heads
    // shaped to keep the most: every word at its longest, in characters of
    // four bytes, the root's namespace declared twice.
    #[test]
    fn what_a_head_holds_is_within_what_is_charged() {
        // Words of `KEPT + 1` bytes and more: one byte, then characters of
        // four, kept to `KEPT + 1`, in a block grown to twice `KEPT`.
        let four = |n: usize| format!("a{}", "\u{1D11E}".repeat(n));
        let long = four(2 * KEPT);
        // A prefix and a public identifier kept whole.
        let (prefix, id) = (four(255), four(251));
        let heads = [
            format!(
                "<!DOCTYPE r PUBLIC \"{id}\" \"x\"><{prefix}:{long} xmlns:{prefix}='{long}' {long}='{long}' xmlns:{prefix}=\"{long}\">"
            ),
            format!("<!DOCTYPE {long} [ <!ENTITY e '{long}'> ]><{long} xmlns='{long}' xmlns='{long}'/>"),
            format!("<?xml version='1.0'?><!-- {long} --><r/>"),
        ];
        for head in &heads {
            let (_, held) = crate::counting::peak_of(|| classify(head.chars()));
            assert!(held <= most_held(), "{held} past {}", most_held());
            // The bound is the words' own, not a margin far above them.
            if head.starts_with("<!DOCTYPE r") {
                assert_eq!(held, most_held());
            }
        }
    }
}
