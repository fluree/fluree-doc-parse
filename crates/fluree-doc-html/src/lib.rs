//! HTML to DoCO-typed document elements.
//!
//! HTML declares its structure, but unlike Markdown or OOXML it also carries
//! a great deal that is not document content — navigation, scripts, styling
//! wrappers — and real-world markup is frequently malformed. So the parse is
//! spec-compliant (Servo's html5ever) and the walk is selective: non-content
//! subtrees are dropped whole, and only elements that name a document role
//! are emitted. Text the page does not draw is left out with them, and a
//! page that marks its main content is read for that alone.
//!
//! Nesting is resolved by *innermost wins*. A `<p>` inside a `<td>` inside a
//! `<table>` is table content, not a paragraph, and emitting both would
//! duplicate the text — the same double-emission the PDF engine guards
//! against when a grid's glyphs would also become prose.
//!
//! html5ever is used directly rather than through a wrapper offering CSS
//! selectors. The reader needs one query — "the `tr` elements under this
//! table" — which is a descendant walk, and the selector engine behind such a
//! wrapper (`selectors`, `cssparser`) is the only copyleft that would enter
//! the dependency tree. Same parser, four fewer crates, no MPL.
//!
//! There is no geometry: HTML positions nothing until it is laid out, so
//! `bbox` is `None` rather than a zeroed box.

use fluree_doc_model::{DocumentInfo, Element, Link};
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// Subtrees that never carry document content. A `<form>` is not one of
/// them: older pages, and every ASP.NET page, wrap the whole body in one, so
/// only its controls are dropped.
const SKIP: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "head", "nav", "iframe", "canvas", "button",
    "select", "textarea", "datalist", "dialog",
];

/// Landmark roles that are never the document's text, wherever they sit: a
/// navigation block, a search box, a dialog. The banner and contentinfo
/// roles are not among them: mail templates put the sender's name and
/// address in a `contentinfo` footer the reader sees, and a page's own
/// banner and footer already fall outside its `<main>`.
const CHROME_ROLES: &[&str] = &["navigation", "search", "dialog", "alertdialog"];

/// Class names the common style sheets (Bootstrap, WordPress, HTML5
/// Boilerplate) give text that is kept for screen readers and never drawn.
const UNDRAWN_CLASSES: &[&str] = &[
    "sr-only",
    "visually-hidden",
    "visuallyhidden",
    "screen-reader-text",
    "screen-reader-only",
];

/// Does the page leave this subtree undrawn? The `hidden` attribute (except
/// `until-found`, which a find-in-page reveals), an inline `display:none` or
/// `visibility:hidden` — email preheaders are set that way — and the
/// screen-reader-only classes, whose text sits inside a visible phrase
/// ("Read more(opens in a new window)") and would join its words.
fn undrawn(h: &Handle) -> bool {
    if attr_of(h, "hidden").is_some_and(|v| !v.trim().eq_ignore_ascii_case("until-found")) {
        return true;
    }
    if let Some(style) = attr_of(h, "style") {
        let style: String = style
            .to_ascii_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if style.contains("display:none") || style.contains("visibility:hidden") {
            return true;
        }
    }
    attr_of(h, "class").is_some_and(|c| {
        c.split_whitespace()
            .any(|c| UNDRAWN_CLASSES.iter().any(|u| c.eq_ignore_ascii_case(u)))
    })
}

/// The ARIA role an element states, its first token lowercased.
fn role_of(h: &Handle) -> Option<String> {
    attr_of(h, "role")?
        .split_whitespace()
        .next()
        .map(|r| r.to_ascii_lowercase())
}

/// Is this element furniture? A landmark role can say so, and so does an
/// `<aside>` that belongs to the page rather than to an article or section —
/// the rule by which browsers make it a complementary landmark: a sidebar of
/// other stories, not a factbox inside the story.
fn is_chrome(h: &Handle) -> bool {
    if let Some(role) = role_of(h) {
        return CHROME_ROLES.contains(&role.as_str());
    }
    tag_of(h).as_deref() == Some("aside") && !has_ancestor(h, &["article", "section"])
}

fn has_ancestor(h: &Handle, tags: &[&str]) -> bool {
    let mut at = h.parent.take();
    h.parent.set(at.clone());
    while let Some(weak) = at {
        let Some(p) = weak.upgrade() else { break };
        if tag_of(&p).is_some_and(|t| tags.contains(&t.as_str())) {
            return true;
        }
        at = p.parent.take();
        p.parent.set(at.clone());
    }
    false
}

/// Is this subtree left out of the reading: never content, undrawn, or the
/// page's furniture?
fn skipped(h: &Handle) -> bool {
    tag_of(h).is_some_and(|t| SKIP.contains(&t.as_str())) || undrawn(h) || is_chrome(h)
}

/// Parse an HTML document into elements in reading order.
///
/// A page that declares no headings but shows them by keyword and number,
/// as a statute or a contract does (`CHAPTER IV`, `Article 30`), has them
/// read as section titles: see [`fluree_doc_model::outline`]. A mail body,
/// read through [`parse_with_quote_depth`], is not.
pub fn parse(src: &str) -> Vec<Element> {
    let mut elements = read(src, false).0;
    if fluree_doc_model::outline::infer_headings(&mut elements) {
        number(&mut elements);
    }
    elements
}

fn number(elements: &mut [Element]) {
    let renamed: std::collections::HashMap<String, String> = elements
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), format!("elem-{:05}", i + 1)))
        .collect();
    for (i, e) in elements.iter_mut().enumerate() {
        e.id = format!("elem-{:05}", i + 1);
        e.continues = e.continues.take().and_then(|c| renamed.get(&c).cloned());
    }
}

/// Decode an HTML file's bytes. A byte-order mark decides; then UTF-8, when
/// the bytes are valid UTF-8; then the charset the page declares; then
/// Windows-1252.
///
/// Valid UTF-8 is taken before the declaration because a saved page is often
/// re-encoded by whatever fetched it while its `<meta>` still names the old
/// charset, and text in a legacy encoding that uses any byte above ASCII is
/// almost never valid UTF-8 by accident. Labels resolve as browsers resolve
/// them, so `iso-8859-1` is read as Windows-1252, which has the curly quotes
/// pages declared as Latin-1 actually use.
pub fn decode(bytes: &[u8]) -> String {
    if let Some((enc, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc
            .decode_without_bom_handling(&bytes[bom..])
            .0
            .into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let enc = declared_charset(bytes)
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
        // A page cannot declare itself UTF-16 from inside its own bytes.
        .filter(|e| *e != encoding_rs::UTF_16LE && *e != encoding_rs::UTF_16BE)
        .unwrap_or(encoding_rs::WINDOWS_1252);
    enc.decode_without_bom_handling(bytes).0.into_owned()
}

/// The `charset=` a page declares near its top, as written.
fn declared_charset(bytes: &[u8]) -> Option<String> {
    let head = &bytes[..bytes.len().min(4096)];
    let lower: Vec<u8> = head.iter().map(|b| b.to_ascii_lowercase()).collect();
    let at = lower.windows(8).position(|w| w == b"charset=")? + 8;
    let label: String = lower[at..]
        .iter()
        .skip_while(|b| matches!(b, b'"' | b'\'' | b' '))
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
        .map(|b| *b as char)
        .collect();
    (!label.is_empty()).then_some(label)
}

/// The Windows-1252 character a C1 control stands for. Text that holds one
/// was decoded as Latin-1 when it was Windows-1252, the commonest mislabelling
/// on the web: `l\u{92}art` is `l’art`. HTML never means a C1 control in
/// text, and the five codes Windows-1252 leaves undefined stay as they are.
fn repair_c1(c: char) -> char {
    let n = c as u32;
    if !(0x80..=0x9f).contains(&n) {
        return c;
    }
    let byte = [n as u8];
    let (s, _, _) = encoding_rs::WINDOWS_1252.decode(&byte);
    s.chars().next().filter(|r| *r != '\u{fffd}').unwrap_or(c)
}

/// Parse an HTML document into elements in reading order, with how many
/// quotations of another text enclose each one.
///
/// A quotation here is one the markup marks as cited, as mail clients mark
/// a reply's quoted history: a `<blockquote>` with `type="cite"`, a `cite`
/// address, or a class naming a quote (`gmail_quote`), and the containers
/// Gmail, Yahoo and Proton put around one. A plain `<blockquote>` is left
/// out, since Gmail's indent button writes one with no quotation in it.
///
/// Read as a message's body, an image the message shows from one of its
/// own parts (`<img src="cid:…">`) is a `doco:Figure` where it is drawn,
/// after the paragraph or table holding it, its text the image's
/// alternative text and its `figure` the `cid:` URL as the message writes
/// it, for the e-mail reader to resolve to the part. An image on the web is
/// not in the message, and is left out as [`parse`] leaves every image out.
pub fn parse_with_quote_depth(src: &str) -> (Vec<Element>, Vec<usize>) {
    read(src, true)
}

/// The content ids of the images a message's HTML shows from its own parts
/// (`<img src="cid:…">`), as [`parse_with_quote_depth`] reads them: the
/// scheme in any case, percent signs decoded, an image the page does not
/// draw left out.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CidIds {
    /// The images in what the body is read for: what tells which of a
    /// message's files its HTML shows.
    pub shown: Vec<String>,
    /// The images the page draws outside the content it marks as its main
    /// (a template's banner, its footer's logo), which the body is not read
    /// for. The message cites them, so they are not images it carries
    /// without showing; none of them is in `shown`.
    pub around: Vec<String>,
}

/// The content ids of the images a message's HTML cites ([`CidIds`]).
pub fn cid_ids(src: &str) -> CidIds {
    ids_in(&dom(src))
}

/// [`parse_with_quote_depth`] and [`cid_ids`] from one parse of the page:
/// what a message's HTML body is read for.
pub fn parse_message(src: &str) -> (Vec<Element>, Vec<usize>, CidIds) {
    let dom = dom(src);
    let (elements, depths) = read_dom(&dom, true);
    (elements, depths, ids_in(&dom))
}

fn ids_in(dom: &RcDom) -> CidIds {
    let in_roots = |roots: &[Handle]| {
        let mut found = Vec::new();
        for root in roots {
            for c in root.children.borrow().iter() {
                cid_images(c, &mut found);
            }
        }
        found.into_iter().map(|(id, _)| id).collect::<Vec<_>>()
    };
    let roots = read_roots(dom);
    let shown = in_roots(&roots);
    // Read whole, the page leaves nothing around what it is read for.
    let around = if roots.len() == 1 && std::rc::Rc::ptr_eq(&roots[0], &dom.document) {
        Vec::new()
    } else {
        let read: std::collections::HashSet<&str> = shown.iter().map(String::as_str).collect();
        let mut around = in_roots(std::slice::from_ref(&dom.document));
        around.retain(|id| !read.contains(id.as_str()));
        around
    };
    CidIds { shown, around }
}

/// What a page is read for: the content it marks as its main, where some of
/// it holds text, else the whole page. What lies outside a main is the site
/// around the document. One whose main holds no text has marked it wrongly,
/// and is read whole.
fn read_roots(dom: &RcDom) -> Vec<Handle> {
    let mut mains = Vec::new();
    find_mains(&dom.document, &mut mains);
    mains.retain(|m| !text_of(m).0.is_empty());
    if mains.is_empty() {
        vec![dom.document.clone()]
    } else {
        mains
    }
}

fn dom(src: &str) -> RcDom {
    html5ever::parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut src.as_bytes())
        .unwrap_or_default()
}

/// The walk, with or without a message's own images.
fn read(src: &str, cid_images: bool) -> (Vec<Element>, Vec<usize>) {
    read_dom(&dom(src), cid_images)
}

fn read_dom(dom: &RcDom, cid_images: bool) -> (Vec<Element>, Vec<usize>) {
    let mut out = Out {
        cid_images,
        ..Out::default()
    };
    // A page that marks its main content is read for that alone.
    for root in read_roots(dom) {
        walk(&root, &mut out);
    }
    number(&mut out.elements);
    for &(before, after) in &out.links {
        let id = out.elements[before].id.clone();
        out.elements[after].continues = Some(id);
    }
    (out.elements, out.depths)
}

/// The outermost `<main>` elements, or elements in the `main` role, that the
/// page draws.
fn find_mains(h: &Handle, out: &mut Vec<Handle>) {
    for c in h.children.borrow().iter() {
        if tag_of(c).is_none() || skipped(c) {
            continue;
        }
        if tag_of(c).as_deref() == Some("main") || role_of(c).as_deref() == Some("main") {
            out.push(c.clone());
        } else {
            find_mains(c, out);
        }
    }
}

/// What the walk emits: the elements, and beside each the number of cited
/// quotations open where it was read.
#[derive(Default)]
struct Out {
    elements: Vec<Element>,
    depths: Vec<usize>,
    depth: usize,
    /// Read a message's own images (`<img src="cid:…">`) as figures.
    cid_images: bool,
    /// How many list items the walk is inside: a list item's depth.
    items: usize,
    /// Whether the walk is directly in a list, not in one of its items.
    in_list: bool,
    /// The drawing the walk is in: the `data-figure` of the `<figure>`
    /// round a drawing's text, as the XHTML writer sets it.
    figure: Option<String>,
    /// The last table read: its index among the elements and the column
    /// widths it declares.
    last_table: Option<(usize, Vec<(usize, String)>)>,
    /// Whether a CSS page break has come since the last table.
    broke: bool,
    /// Tables a page break cut, by index: the part before, the part after.
    links: Vec<(usize, usize)>,
    /// Each linked part's table's header rows, as its first part sets them,
    /// by the part's index: a part carried on from a part with none of its
    /// own is headed by these.
    heads: std::collections::HashMap<usize, Vec<Vec<String>>>,
    /// Each linked part's table's opening ([`opening_of`]), as its first
    /// part set it, by the part's index.
    openings: std::collections::HashMap<usize, Vec<Vec<String>>>,
    /// Each table's own opening rows, by its index.
    leads: std::collections::HashMap<usize, Vec<Vec<String>>>,
}

impl Out {
    fn push(&mut self, mut e: Element) {
        if e.kind == "doc:ListItem" {
            e.depth = self.items;
        }
        self.elements.push(e);
        self.depths.push(self.depth);
    }

    /// A figure for each of a message's own images drawn under `nodes`
    /// (each node included), in order, where they are read as such.
    fn figures<'a>(&mut self, nodes: impl IntoIterator<Item = &'a Handle>) {
        if !self.cid_images {
            return;
        }
        let mut found = Vec::new();
        for n in nodes {
            cid_images(n, &mut found);
        }
        for (cid, alt) in found {
            let mut f = element("doco:Figure", alt, None);
            f.figure = Some(format!("cid:{cid}"));
            self.push(f);
        }
    }
}

/// The images under a node, the node included, that a message shows from
/// its own parts: `<img src="cid:…">`, by content id (RFC 2392, percent
/// signs decoded), with their alternative text. An image the page does not
/// draw is not shown.
fn cid_images(h: &Handle, out: &mut Vec<(String, String)>) {
    let Some(tag) = tag_of(h) else { return };
    if skipped(h) {
        return;
    }
    if tag == "img" {
        let src = attr_of(h, "src").unwrap_or_default();
        let src = src.trim();
        // By bytes: a source is any text, and its fourth byte can fall
        // inside a character (`日本.png`).
        let id = src
            .get(..4)
            .filter(|scheme| scheme.eq_ignore_ascii_case("cid:"))
            .map(|_| &src[4..]);
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            let alt = attr_of(h, "alt").unwrap_or_default();
            let alt = alt.split_whitespace().collect::<Vec<_>>().join(" ");
            out.push((percent_decoded(id), alt));
        }
        return;
    }
    for c in h.children.borrow().iter() {
        cid_images(c, out);
    }
}

/// `%XX` escapes decoded, as a URL writes the bytes it cannot hold; a `%`
/// that escapes nothing is kept.
fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (
            b[i],
            b.get(i + 1).copied().and_then(hex),
            b.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Does this element's `class` list name `class`?
fn has_class(h: &Handle, class: &str) -> bool {
    attr_of(h, "class").is_some_and(|c| c.split_whitespace().any(|c| c == class))
}

/// Does this element mark its content as quoted from another text?
fn is_citation(h: &Handle) -> bool {
    let class = attr_of(h, "class").unwrap_or_default().to_ascii_lowercase();
    match tag_of(h).as_deref() {
        Some("blockquote") => {
            attr_of(h, "type").is_some_and(|t| t.eq_ignore_ascii_case("cite"))
                || attr_of(h, "cite").is_some()
                || class.contains("quote")
        }
        Some("div") => class.split_whitespace().any(|c| {
            matches!(
                c,
                "gmail_quote" | "gmail_quote_container" | "yahoo_quoted" | "protonmail_quote"
            )
        }),
        _ => false,
    }
}

/// An element node's lowercase tag name, or `None` for text and the rest.
/// What a page declares about itself in its `<head>`: its `<title>` and a
/// `<meta name="author">`. Read from the head alone, because a `<title>`
/// in the body is an SVG drawing's.
pub fn info(src: &str) -> DocumentInfo {
    let dom = html5ever::parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut src.as_bytes())
        .unwrap_or_default();
    let mut info = DocumentInfo::default();
    let html = children_of(&dom.document)
        .into_iter()
        .find(|h| tag_of(h).as_deref() == Some("html"));
    let head = html
        .iter()
        .flat_map(children_of)
        .find(|h| tag_of(h).as_deref() == Some("head"));
    for h in head.iter().flat_map(children_of) {
        match tag_of(&h).as_deref() {
            Some("title") if info.title.is_none() => {
                info.title = Some(text_of(&h).0).filter(|t| !t.is_empty());
            }
            Some("meta") => {
                let named_author =
                    attr_of(&h, "name").is_some_and(|n| n.eq_ignore_ascii_case("author"));
                let content = attr_of(&h, "content")
                    .map(|c| c.split_whitespace().collect::<Vec<_>>().join(" "))
                    .filter(|c| !c.is_empty());
                if let (true, Some(c)) = (named_author, content) {
                    info.creators.push(c);
                }
            }
            _ => {}
        }
    }
    info
}

fn tag_of(h: &Handle) -> Option<String> {
    match &h.data {
        NodeData::Element { name, .. } => Some(name.local.to_ascii_lowercase().to_string()),
        _ => None,
    }
}

fn attr_of(h: &Handle, want: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &h.data else {
        return None;
    };
    let attrs = attrs.borrow();
    attrs.iter().find_map(|a| {
        a.name
            .local
            .as_ref()
            .eq_ignore_ascii_case(want)
            .then(|| a.value.to_string())
    })
}

fn element(kind: &str, text: String, level: Option<usize>) -> Element {
    Element {
        level,
        ..Element::new(kind, text, "html", "html")
    }
}

/// All text under a node, whitespace-collapsed, with any `<a href>` inside it
/// located. Inline markup (`<em>`, `<a>`, `<span>`) is transparent: it styles
/// a phrase, it does not divide one — but an `<a>` also says something about
/// the phrase it styles, and that survives here as a span.
fn text_of(h: &Handle) -> (String, Vec<Link>) {
    let mut raw = String::new();
    let mut anchors = Vec::new();
    collect(h, &mut raw, &mut anchors);
    squeeze(&raw, &anchors)
}

fn collect(h: &Handle, out: &mut String, anchors: &mut Vec<(usize, usize, String)>) {
    for child in h.children.borrow().iter() {
        collect_node(child, out, anchors);
    }
}

/// One node's contribution to the text [`collect`] gathers.
fn collect_node(node: &Handle, out: &mut String, anchors: &mut Vec<(usize, usize, String)>) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Element { .. } => {
            let Some(tag) = tag_of(node) else { return };
            if skipped(node) {
                return;
            }
            if matches!(tag.as_str(), "br" | "td" | "th" | "li" | "p" | "div") {
                out.push(' ');
            }
            let raised = tag == "sup" || (tag == "a" && note_link(node));
            if raised && fluree_doc_model::marks::note_mark(out, &text_of(node).0) {
                out.push(' ');
            }
            // Recorded around the recursion: an anchor's text is whatever
            // its subtree contributes, and nesting is legal markup.
            let start = out.chars().count();
            collect(node, out, anchors);
            if tag == "a" {
                if let Some(href) = attr_of(node, "href").filter(|h| !h.trim().is_empty()) {
                    anchors.push((start, out.chars().count(), href));
                }
            }
        }
        _ => {}
    }
}

/// A link to a note on the same page: a note's mark written as a link
/// rather than in a `<sup>` (Statistics Canada's tables: `Provincial
/// governments<a href="#fn01" class="sd-tablefnref">1</a>`). Its target is
/// a fragment of the page, and the link says it is a note's: by its role
/// (`doc-noteref`), or a class, id, target or label that names a note
/// (`fn`, `note`, `foot`).
fn note_link(node: &Handle) -> bool {
    let Some(href) = attr_of(node, "href").filter(|h| h.trim_start().starts_with('#')) else {
        return false;
    };
    if attr_of(node, "role").is_some_and(|r| r.eq_ignore_ascii_case("doc-noteref")) {
        return true;
    }
    [
        Some(href),
        attr_of(node, "class"),
        attr_of(node, "id"),
        attr_of(node, "aria-label"),
    ]
    .into_iter()
    .flatten()
    .any(|v| {
        let v = v.to_ascii_lowercase();
        v.contains("fn") || v.contains("note") || v.contains("foot")
    })
}

/// Elements that lay out as blocks. Everything else, text included, flows
/// inline within the nearest one.
const BLOCK: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "menu",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

fn is_block(tag: &str) -> bool {
    BLOCK.contains(&tag) || SKIP.contains(&tag)
}

/// Does anything under this node lay out as a block?
fn holds_block(h: &Handle) -> bool {
    h.children.borrow().iter().any(|c| match tag_of(c) {
        Some(_) if skipped(c) => false,
        Some(t) => is_block(&t) || holds_block(c),
        None => false,
    })
}

/// Content that flows inline: text, and elements with no block inside.
fn is_inline(h: &Handle) -> bool {
    match tag_of(h) {
        Some(t) => !is_block(&t) && !holds_block(h),
        None => true,
    }
}

/// A paragraph from a run of inline siblings, when it has any text.
fn flush_run(run: &mut Vec<Handle>, out: &mut Out) {
    let mut raw = String::new();
    let mut anchors = Vec::new();
    for node in run.iter() {
        collect_node(node, &mut raw, &mut anchors);
    }
    let (text, links) = squeeze(&raw, &anchors);
    if !text.is_empty() {
        out.push(linked("doco:Paragraph", text, None, links));
    }
    out.figures(run.iter());
    run.clear();
}

/// Walk a container's children, reading each run of inline content set
/// directly in it as a paragraph.
///
/// A page built of `<div>`s, and nearly every email, sets its text straight
/// in the container with no `<p>` around it, which a walk that emits only
/// named blocks drops whole. A browser lays each such run out in an
/// anonymous block, and so does this: runs end at a block child, and at two
/// `<br>` in a row, which is how that markup separates paragraphs.
fn walk_container(h: &Handle, out: &mut Out) {
    let mut run: Vec<Handle> = Vec::new();
    let mut last_br = false;
    for c in children_of(h) {
        if !is_inline(&c) {
            flush_run(&mut run, out);
            last_br = false;
            walk(&c, out);
            continue;
        }
        // A break set on a line break or a span between pages.
        if breaks_page(&c, "before") || breaks_page(&c, "after") {
            flush_run(&mut run, out);
            out.broke = true;
        }
        let blank =
            matches!(&c.data, NodeData::Text { contents } if contents.borrow().trim().is_empty());
        if tag_of(&c).as_deref() == Some("br") {
            if last_br {
                flush_run(&mut run, out);
                last_br = false;
                continue;
            }
            last_br = true;
        } else if !blank {
            last_br = false;
        }
        run.push(c);
    }
    flush_run(&mut run, out);
}

/// An element's text excluding nested block containers, so a list item that
/// holds a sub-list contributes only its own label.
fn own_text(h: &Handle) -> (String, Vec<Link>) {
    let mut raw = String::new();
    let mut anchors = Vec::new();
    for child in h.children.borrow().iter() {
        match &child.data {
            NodeData::Text { contents } => raw.push_str(&contents.borrow()),
            NodeData::Element { .. } => {
                let Some(tag) = tag_of(child) else { continue };
                if skipped(child) || matches!(tag.as_str(), "ul" | "ol" | "table") {
                    continue;
                }
                raw.push(' ');
                let start = raw.chars().count();
                collect(child, &mut raw, &mut anchors);
                if tag == "a" {
                    if let Some(href) = attr_of(child, "href").filter(|h| !h.trim().is_empty()) {
                        anchors.push((start, raw.chars().count(), href));
                    }
                }
            }
            _ => {}
        }
    }
    squeeze(&raw, &anchors)
}

/// Collapse whitespace the way the readers always have, carrying the anchor
/// offsets through the collapse.
///
/// The offsets are taken against the raw concatenation, and normalising it
/// deletes characters — so they cannot simply be copied across. Each raw
/// character keeps the position it lands on, and an anchor's range becomes the
/// first and last positions its characters occupy.
fn squeeze(raw: &str, anchors: &[(usize, usize, String)]) -> (String, Vec<Link>) {
    let mut out = String::new();
    let mut at: Vec<Option<usize>> = Vec::with_capacity(raw.len());
    let (mut n, mut pending) = (0usize, false);
    for c in raw.chars().map(repair_c1) {
        if c.is_whitespace() {
            pending = n > 0;
            at.push(None);
            continue;
        }
        if pending {
            out.push(' ');
            n += 1;
            pending = false;
        }
        at.push(Some(n));
        out.push(c);
        n += 1;
    }
    let links = spans(&at, anchors);
    (out, links)
}

/// The anchors located in the text a raw concatenation became, given where
/// each raw character landed (`None` for one the text left out).
fn spans(at: &[Option<usize>], anchors: &[(usize, usize, String)]) -> Vec<Link> {
    let mut links: Vec<Link> = anchors
        .iter()
        .filter_map(|(b, e, href)| {
            let range = at.get(*b..(*e).min(at.len()))?;
            let first = range.iter().flatten().next()?;
            let last = range.iter().flatten().next_back()?;
            Some(Link::uri(href.clone()).spanning(*first, last + 1))
        })
        .collect();
    // Emitters splice in one pass, so the spans have to arrive ordered and
    // disjoint. Nested anchors are invalid markup but do occur; the outer one
    // is the one the document drew.
    links.sort_by_key(|l| (l.begin.unwrap_or(0), std::cmp::Reverse(l.end.unwrap_or(0))));
    let mut end = 0usize;
    links.retain(|l| match l.span() {
        Some((b, e)) if b >= end => {
            end = e;
            true
        }
        _ => false,
    });
    links
}

/// A `<pre>`'s text as it is drawn, with any `<a href>` inside it located.
///
/// In a `<pre>` the line breaks, the blank lines and the runs of spaces are
/// the content (HTML, the `pre` element): a hearing transcript or a public
/// law is published as one, its letterhead centred and its witness list set
/// in columns by spaces alone. So nothing is collapsed. A `<br>` is a line
/// break, and a block set inside one starts a line of its own.
fn pre_text(h: &Handle) -> (String, Vec<Link>) {
    let mut raw = Raw::default();
    let mut anchors = Vec::new();
    collect_pre(h, &mut raw, &mut anchors);
    verbatim(&raw.text, &anchors)
}

/// Text gathered in order, with its length in characters kept as it grows:
/// a `<pre>` can run to hundreds of thousands of characters and hold an
/// anchor on every line.
#[derive(Default)]
struct Raw {
    text: String,
    chars: usize,
}

impl Raw {
    fn push_str(&mut self, s: &str) {
        self.text.push_str(s);
        self.chars += s.chars().count();
    }

    /// Start a new line unless one has just begun.
    fn break_line(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.push_str("\n");
        }
    }
}

fn collect_pre(h: &Handle, out: &mut Raw, anchors: &mut Vec<(usize, usize, String)>) {
    for node in h.children.borrow().iter() {
        match &node.data {
            NodeData::Text { contents } => out.push_str(&contents.borrow()),
            NodeData::Element { .. } => {
                let Some(tag) = tag_of(node) else { continue };
                if skipped(node) {
                    continue;
                }
                if tag == "br" {
                    out.push_str("\n");
                    continue;
                }
                let block = is_block(&tag);
                if block {
                    out.break_line();
                }
                let start = out.chars;
                collect_pre(node, out, anchors);
                if tag == "a" {
                    if let Some(href) = attr_of(node, "href").filter(|h| !h.trim().is_empty()) {
                        anchors.push((start, out.chars, href));
                    }
                }
                if block {
                    out.break_line();
                }
            }
            _ => {}
        }
    }
}

/// Preformatted text as written, carrying the anchor offsets through.
///
/// Only what is never drawn goes: the whitespace before the first character
/// and after the last, as every element's text is trimmed, and the spaces a
/// line ends in. A tab stays a tab, since it sets a column; any other space
/// character, a no-break space among them, is a space.
fn verbatim(raw: &str, anchors: &[(usize, usize, String)]) -> (String, Vec<Link>) {
    let chars: Vec<char> = raw
        .chars()
        .map(repair_c1)
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_whitespace() => ' ',
            c => c,
        })
        .collect();
    let Some(first) = chars.iter().position(|c| !c.is_whitespace()) else {
        return (String::new(), Vec::new());
    };
    let last = chars
        .iter()
        .rposition(|c| !c.is_whitespace())
        .unwrap_or(first);
    let mut keep = vec![false; chars.len()];
    // Walked backwards, so a run of spaces knows whether a line break or
    // the end follows it.
    let mut line_end = true;
    for i in (first..=last).rev() {
        match chars[i] {
            '\n' => {
                keep[i] = true;
                line_end = true;
            }
            ' ' | '\t' if line_end => {}
            _ => {
                keep[i] = true;
                line_end = false;
            }
        }
    }
    let mut out = String::with_capacity(raw.len());
    let mut at = Vec::with_capacity(chars.len());
    let mut n = 0usize;
    for (c, k) in chars.iter().zip(&keep) {
        if *k {
            out.push(*c);
            at.push(Some(n));
            n += 1;
        } else {
            at.push(None);
        }
    }
    (out, spans(&at, anchors))
}

/// An element carrying whatever links its text contained.
fn linked(kind: &str, text: String, level: Option<usize>, links: Vec<Link>) -> Element {
    let mut e = element(kind, text, level);
    if !links.is_empty() {
        e.links = Some(links);
    }
    e
}

fn heading_level(tag: &str) -> Option<usize> {
    let b = tag.as_bytes();
    (b.len() == 2 && b[0] == b'h' && (b'1'..=b'6').contains(&b[1])).then(|| (b[1] - b'0') as usize)
}

fn children_of(h: &Handle) -> Vec<Handle> {
    h.children.borrow().iter().cloned().collect()
}

fn walk(h: &Handle, out: &mut Out) {
    // A list set straight in a list rather than in one of its items, as
    // hand-written markup often has it, shows inside the item before it:
    // one deeper.
    let list = matches!(tag_of(h).as_deref(), Some("ul" | "ol"));
    let nested = list && out.in_list;
    out.items += usize::from(nested);
    let in_list = std::mem::replace(&mut out.in_list, list);
    out.broke |= breaks_page(h, "before");
    if is_citation(h) {
        out.depth += 1;
        walk_node(h, out);
        out.depth -= 1;
    } else {
        walk_node(h, out);
    }
    out.broke |= breaks_page(h, "after");
    out.in_list = in_list;
    out.items -= usize::from(nested);
}

fn walk_node(h: &Handle, out: &mut Out) {
    if let Some(tag) = tag_of(h) {
        let t = tag.as_str();
        if skipped(h) {
            return;
        }
        if t == "table" {
            if is_layout(h) {
                walk_container(h, out);
            } else {
                // The caption is where a table states its subject or unit
                // (`Price list, prices in EUR`); it reads before the table.
                for c in children_of(h) {
                    if tag_of(&c).as_deref() == Some("caption") {
                        let (text, links) = text_of(&c);
                        if !text.is_empty() {
                            out.push(linked("doco:Paragraph", text, None, links));
                        }
                    }
                }
                emit_table(h, out); // innermost wins: cells own their text
                out.figures([h]);
            }
            return;
        }
        if let Some(level) = heading_level(t) {
            let (text, links) = text_of(h);
            if !text.is_empty() {
                out.push(linked("doco:SectionTitle", text, Some(level), links));
            }
            out.figures([h]);
            return;
        }
        match t {
            "li" => {
                // A nested list inside an item is walked separately; the
                // item's own text stops at it.
                let (own, links) = own_text(h);
                if !own.is_empty() {
                    out.push(linked("doc:ListItem", own, None, links));
                }
                let children = children_of(h);
                out.figures(
                    children
                        .iter()
                        .filter(|c| !matches!(tag_of(c).as_deref(), Some("ul" | "ol" | "table"))),
                );
                for c in children {
                    match tag_of(&c).as_deref() {
                        // A list in an item is one deeper than the item.
                        Some("ul" | "ol") => {
                            out.items += 1;
                            walk(&c, out);
                            out.items -= 1;
                        }
                        // A table's cells start afresh.
                        Some("table") => {
                            let items = std::mem::take(&mut out.items);
                            walk(&c, out);
                            out.items = items;
                        }
                        _ => {}
                    }
                }
                return;
            }
            // A quotation or a caption that holds paragraphs of its own is a
            // container of them, not one paragraph run together.
            "blockquote" | "figcaption" | "dd" | "dt" if holds_block(h) => {}
            // One paragraph, its lines and spacing kept, as a Markdown code
            // block is read.
            "pre" => {
                let (text, links) = pre_text(h);
                if !text.is_empty() {
                    out.push(linked("doco:Paragraph", text, None, links));
                }
                return;
            }
            // A drawing's text, as the XHTML writer sets it: a block for
            // each fragment in the drawing's `<figure>`, read back as one
            // fragment of that drawing.
            "figure" if attr_of(h, "data-figure").is_some() => {
                let outer = out
                    .figure
                    .replace(attr_of(h, "data-figure").unwrap_or_default());
                walk_container(h, out);
                out.figure = outer;
                return;
            }
            "div" if has_class(h, fluree_doc_model::emit::FIGURE_TEXT_CLASS) => {
                let (text, links) = text_of(h);
                if !text.is_empty() {
                    let mut e = linked("doco:Figure", text, None, links);
                    e.figure = out.figure.clone();
                    out.push(e);
                }
                return;
            }
            "p" | "blockquote" | "figcaption" | "dd" | "dt" => {
                let (text, links) = text_of(h);
                if !text.is_empty() {
                    out.push(linked("doco:Paragraph", text, None, links));
                }
                out.figures([h]);
                return;
            }
            _ => {}
        }
    }
    walk_container(h, out);
}

/// Every `tr` under a node, at any depth — `thead`/`tbody`/`tfoot` are
/// transparent, and html5ever inserts a `tbody` even where the source had
/// none. This is the one query the reader needs, as a descendant walk.
fn rows_under(h: &Handle, out: &mut Vec<Handle>) {
    for c in h.children.borrow().iter() {
        match tag_of(c).as_deref() {
            Some(_) if skipped(c) => {}
            Some("tr") => out.push(c.clone()),
            // Do not descend into a nested table: its rows are its own.
            Some("table") => {}
            _ => rows_under(c, out),
        }
    }
}

/// Is this table laid out rather than tabulated?
///
/// Email is set almost entirely in tables, and older pages often are: a
/// column of boxes, a logo beside a banner, tables inside tables to centre
/// a column. Read as data, a whole message becomes one cell. The test
/// follows the one a browser makes before it tells a screen reader there is
/// a table (Gecko's): the author's word, a header, the shape. Except that a
/// table holding a table, or of one row, is laid out whatever its cells are
/// called, because email frameworks set their columns in `<th>`. A layout
/// table's cells are read as the containers they are.
fn is_layout(table: &Handle) -> bool {
    let role = attr_of(table, "role").map(|r| r.trim().to_ascii_lowercase());
    if matches!(role.as_deref(), Some("presentation" | "none")) {
        return true;
    }
    if holds_table(table) {
        return true;
    }
    let mut trs = Vec::new();
    rows_under(table, &mut trs);
    let widths: Vec<usize> = trs
        .iter()
        .map(|tr| {
            children_of(tr)
                .iter()
                .filter(|c| matches!(tag_of(c).as_deref(), Some("td" | "th")))
                .map(|c| num_attr(c, "colspan"))
                .sum::<usize>()
        })
        .filter(|w| *w > 0)
        .collect();
    if widths.len() <= 1 {
        return true;
    }
    let headed = children_of(table)
        .iter()
        .any(|c| matches!(tag_of(c).as_deref(), Some("caption" | "thead" | "tfoot")))
        || trs.iter().any(|tr| {
            children_of(tr)
                .iter()
                .any(|c| tag_of(c).as_deref() == Some("th"))
        });
    // One column is a stack of boxes, unless a header says it is a list of
    // values.
    !headed && widths.iter().all(|w| *w <= 1)
}

fn holds_table(h: &Handle) -> bool {
    h.children
        .borrow()
        .iter()
        .any(|c| tag_of(c).as_deref() == Some("table") || holds_table(c))
}

fn num_attr(h: &Handle, name: &str) -> usize {
    attr_of(h, name)
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(1)
}

/// What one cell of a row says about the row.
struct CellMark {
    /// It holds text.
    filled: bool,
    th: bool,
    /// A `<td>` set as a header is: bold throughout, or ruled beneath.
    styled: bool,
    /// Its text is a caption in brackets, the units a filer sets in the
    /// label column of its header row: `(in millions)`.
    caption: bool,
    /// Its text is a bare figure, set neither bold nor in `<th>`: a value
    /// however it is ruled.
    figure: bool,
}

/// What a table row is, for finding where the header ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowKind {
    /// No text in any cell: a spacer.
    Blank,
    /// Its text is all in `<th>` cells. An empty `<td>` may stand before
    /// them, the corner over the row labels.
    Th { cells: usize },
    /// Its text is in two cells or more, each a `<th>` or a `<td>` set as a
    /// header: the header row a filer's table, an SEC inline-XBRL
    /// statement among them, writes in `<td>`. A units caption in the
    /// label column may stand plain beside them. `labelled` where the label
    /// column holds text other than such a caption.
    Styled { labelled: bool },
    /// One `<td>` set as a header over a value column, the label column
    /// left empty or given to the units: `Annual Output`, or a contents
    /// page's `Page`.
    StyledOne,
    /// Values: text in a `<td>` not set as a header.
    Data,
    /// Anything else: a row of one label, set bold (`Revenues`), or a
    /// `<th>` label beside empty `<td>` values.
    Other,
}

fn row_kind(marks: &[CellMark]) -> RowKind {
    let filled: Vec<&CellMark> = marks.iter().filter(|m| m.filled).collect();
    if filled.is_empty() {
        return RowKind::Blank;
    }
    // The heads: every filled cell but a units caption in the label column,
    // which a filer sets plain beside heads that are bold or ruled.
    let heads: Vec<(usize, &CellMark)> = marks
        .iter()
        .enumerate()
        .filter(|(i, m)| m.filled && !(*i == 0 && m.caption && !m.th))
        .collect();
    if heads.iter().any(|(_, m)| !m.th && !m.styled) {
        return RowKind::Data;
    }
    let first_th = marks.iter().position(|m| m.th);
    let empty_td_after_th = first_th.is_some_and(|f| marks[f..].iter().any(|m| !m.th));
    if filled.iter().all(|m| m.th) && !(filled.len() == 1 && empty_td_after_th) {
        return RowKind::Th {
            cells: filled.len(),
        };
    }
    // Two heads or more; or one over a value column, the label cell left
    // empty or given to the units. One label alone in the label column is
    // a band (`Revenues`).
    if heads.len() >= 2 {
        return RowKind::Styled {
            labelled: heads[0].0 == 0,
        };
    }
    // A lone figure ruled beneath is the line under the values before a
    // subtotal, not a head.
    if heads.first().is_some_and(|(i, m)| *i > 0 && !m.figure) {
        return RowKind::StyledOne;
    }
    RowKind::Other
}

/// How many rows from the top are the header.
///
/// HTML states its header, in `<th>` and `<thead>`, but not always both, and
/// not always all of it:
/// - With no `<thead>`, the header is the leading rows whose text is all in
///   `<th>`, an empty `<td>` corner over the row labels notwithstanding.
/// - A `<thead>` ends the header, except that rows of several `<th>` at the
///   top of the body go on with it: a statistical table sets its units
///   (`thousands of units`, `% change`) there, under the periods. A single
///   `<th>` across the table there is a band over the rows beneath it, not
///   a header row.
/// - A filer's table sets its header in `<td>` cells, bold or ruled
///   beneath, and nothing else so. Such leading rows are the header when
///   rows of plain values follow.
///
/// Blank spacer rows inside the header are part of it; the header ends at
/// its last row of labels.
fn header_rows(kinds: &[RowKind], thead: usize) -> usize {
    let values_follow = |from: usize| kinds[from..].contains(&RowKind::Data);
    // The next row with text after `from`.
    let next = |from: usize| kinds[from..].iter().find(|k| **k != RowKind::Blank);
    let mut end = thead;
    for (i, kind) in kinds.iter().enumerate().skip(thead) {
        let header = match kind {
            RowKind::Blank => continue,
            RowKind::Th { cells } => thead == 0 || *cells >= 2,
            RowKind::Styled { .. } => values_follow(i + 1),
            // One head over a column heads it when what follows is the
            // body or more of the header. A styled row with a label of its
            // own after it is a contents page's entry under its `Page`.
            RowKind::StyledOne => {
                values_follow(i + 1)
                    && !matches!(next(i + 1), Some(RowKind::Styled { labelled: true }))
            }
            RowKind::Data | RowKind::Other => false,
        };
        if !header {
            break;
        }
        end = i + 1;
    }
    end
}

/// A row of one head names a column of figures: `Annual Output` over
/// output, a contents page's `Page` over page numbers. One over names and
/// titles is a signature's line (`/s/ Jane Q. Signer` ruled above the
/// signer), and is no header. Columns are counted by `colspan`.
fn heads_over_figures(rows: &[Vec<(String, usize, usize)>], kinds: &mut [RowKind]) {
    let spans = |row: &[(String, usize, usize)]| {
        let mut c = 0usize;
        row.iter()
            .map(|(text, colspan, _)| {
                let span = (c, c + (*colspan).max(1));
                c = span.1;
                (text.trim().to_string(), span)
            })
            .collect::<Vec<_>>()
    };
    for r in 0..rows.len() {
        if kinds[r] != RowKind::StyledOne {
            continue;
        }
        let Some((_, (a, b))) = spans(&rows[r])
            .into_iter()
            .skip(1)
            .find(|(t, _)| !t.is_empty())
        else {
            continue;
        };
        let figures = rows[r + 1..].iter().any(|row| {
            spans(row)
                .iter()
                .any(|(t, (x, y))| *x < b && a < *y && t.chars().any(|c| c.is_ascii_digit()))
        });
        if !figures {
            kinds[r] = RowKind::Other;
        }
    }
}

/// Fewest rows of a list of fields that set a label beside a value.
const MIN_FIELDS: usize = 2;

/// Do the rows list fields: every row that sets a label in its first filled
/// cell beside a value in a later one ends the label on a colon (`FOR:`,
/// `CONTACT:`), [`MIN_FIELDS`] of them or more? A row with no value (`News
/// Release`), or a value with no label (a contact's second line), says
/// nothing either way.
fn lists_fields(rows: &[Vec<(String, usize, usize)>]) -> bool {
    let mut fields = 0usize;
    for row in rows {
        let filled: Vec<&str> = row
            .iter()
            .map(|(t, ..)| t.trim())
            .filter(|t| !t.is_empty())
            .collect();
        let starts_on_label = row.first().is_some_and(|(t, ..)| !t.trim().is_empty());
        if filled.len() < 2 || !starts_on_label {
            continue;
        }
        if !filled[0].ends_with(':') {
            return false;
        }
        fields += 1;
    }
    fields >= MIN_FIELDS
}

/// Is this cell set as a header: ruled beneath, or bold throughout?
fn header_styled(cell: &Handle) -> bool {
    ruled_below(cell) || bold_throughout(cell, false) == Some(true)
}

/// An element's inline style, lowercase and without whitespace.
fn style_of(h: &Handle) -> String {
    attr_of(h, "style")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// Does the cell draw a rule along its bottom edge: `border-bottom: 1px
/// solid`, or `border-bottom-style: solid`? A rule on every side is a
/// grid's, and says nothing of a header.
///
/// Any width above zero is a rule. Filings draw theirs at half a point
/// (`border-bottom: 0.5pt solid #000`), which reading every width that
/// began with a `0` as none took for no rule at all.
fn ruled_below(cell: &Handle) -> bool {
    const LINES: &[&str] = &[
        "solid", "double", "dotted", "dashed", "groove", "ridge", "inset", "outset",
    ];
    style_of(cell).split(';').any(|d| match d.split_once(':') {
        Some(("border-bottom", v)) => {
            // The width leads the shorthand when it is given first; the
            // declaration's spaces are already gone (`0.5ptsolid#000`).
            let width: String = v
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let zero = width.parse::<f64>().is_ok_and(|w| w <= 0.0);
            !v.is_empty() && !v.contains("none") && !v.contains("hidden") && !zero
        }
        Some(("border-bottom-style", v)) => LINES.contains(&v),
        _ => false,
    })
}

fn bold_style(h: &Handle) -> bool {
    let style = style_of(h);
    style.split(';').any(|d| {
        d.strip_prefix("font-weight:").is_some_and(|w| {
            matches!(w, "bold" | "bolder") || w.parse::<u32>().is_ok_and(|n| n >= 600)
        })
    })
}

/// Is every word under this node set bold? `None` where it holds no text.
fn bold_throughout(h: &Handle, inherited: bool) -> Option<bool> {
    throughout(h, inherited, &|h| {
        bold_style(h) || matches!(tag_of(h).as_deref(), Some("b" | "strong"))
    })
}

/// Is every word under this node set as `set` says, by the node itself or
/// one around it? `None` where it holds no text.
fn throughout(h: &Handle, inherited: bool, set: &dyn Fn(&Handle) -> bool) -> Option<bool> {
    let on = inherited || set(h);
    let mut seen = None;
    for c in h.children.borrow().iter() {
        let here = match &c.data {
            NodeData::Text { contents } if !contents.borrow().trim().is_empty() => Some(on),
            NodeData::Element { .. } if !skipped(c) => throughout(c, on, set),
            _ => None,
        };
        match here {
            Some(false) => return Some(false),
            Some(true) => seen = Some(true),
            None => {}
        }
    }
    seen
}

/// An element's inline style declarations, lowercase, each value with its
/// spaces: a shorthand's values are parted by them (`padding: 2px 1pt`).
fn declarations(h: &Handle) -> Vec<(String, String)> {
    attr_of(h, "style")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .split(';')
        .filter_map(|d| {
            let (k, v) = d.split_once(':')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

/// A CSS length in points: `pt`, `px` (three-quarters of a point), `em`
/// at a 10 pt text, a bare `0`. `None` for a share of the parent or a
/// keyword, which says nothing of the text's own size.
fn css_points(v: &str) -> Option<f64> {
    let v = v.trim();
    let num = |s: &str| s.trim().parse::<f64>().ok();
    if let Some(n) = v.strip_suffix("pt") {
        num(n)
    } else if let Some(n) = v.strip_suffix("px") {
        num(n).map(|n| n * 0.75)
    } else if let Some(n) = v.strip_suffix("em") {
        num(n).map(|n| n * 10.0)
    } else {
        num(v).filter(|n| *n == 0.0)
    }
}

/// How far in from its box an element sets its text: its left padding and
/// margin and its first line's indent, in points.
fn left_indent(h: &Handle) -> f64 {
    let (mut padding, mut margin, mut indent) = (0.0, 0.0, 0.0);
    // A shorthand's left value: the fourth of four, else the second.
    let left = |v: &str| {
        let parts: Vec<&str> = v.split_whitespace().collect();
        let at = match parts.len() {
            4 => 3,
            2 | 3 => 1,
            _ => 0,
        };
        parts.get(at).and_then(|p| css_points(p)).unwrap_or(0.0)
    };
    for (k, v) in declarations(h) {
        match k.as_str() {
            "padding" => padding = left(&v),
            "padding-left" => padding = css_points(&v).unwrap_or(0.0),
            "margin" => margin = left(&v),
            "margin-left" => margin = css_points(&v).unwrap_or(0.0),
            "text-indent" => indent = css_points(&v).unwrap_or(0.0),
            _ => {}
        }
    }
    padding + margin + indent
}

/// The indent of the text in this node: its own, and each one's on the way
/// down to its first word.
fn text_indent(h: &Handle) -> f64 {
    let own = left_indent(h);
    for c in h.children.borrow().iter() {
        match &c.data {
            NodeData::Text { contents } if !contents.borrow().trim().is_empty() => return own,
            NodeData::Element { .. } if !skipped(c) && !text_of(c).0.is_empty() => {
                return own + text_indent(c);
            }
            _ => {}
        }
    }
    own
}

/// The one size, in points, all the text under this node is set in, where
/// it says: `None` where it says nothing or its words differ.
fn size_throughout(h: &Handle) -> Option<f64> {
    fn sizes(h: &Handle, inherited: Option<f64>, out: &mut Vec<Option<f64>>) {
        let mut size = inherited;
        for (k, v) in declarations(h) {
            if k == "font-size" {
                size = css_points(&v);
            }
        }
        for c in h.children.borrow().iter() {
            match &c.data {
                NodeData::Text { contents } if !contents.borrow().trim().is_empty() => {
                    out.push(size)
                }
                NodeData::Element { .. } if !skipped(c) => sizes(c, size, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    sizes(h, None, &mut out);
    let first = (*out.first()?)?;
    out.iter()
        .all(|s| s.is_some_and(|s| (s - first).abs() < 0.01))
        .then_some(first)
}

/// How a row of one cell across the table is set: what tells a band over
/// a group of rows from the rows it groups, and from a band beside it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct BandStyle {
    /// Bold throughout, or a `<th>`.
    strong: bool,
    underline: bool,
    italic: bool,
    /// In points, where the cell's text is all one size and says so.
    size: Option<f64>,
    /// How far in, in points, its text starts.
    indent: f64,
}

impl BandStyle {
    fn of(cell: &Handle, th: bool) -> BandStyle {
        let underline = |h: &Handle| {
            tag_of(h).as_deref() == Some("u")
                || declarations(h).iter().any(|(k, v)| {
                    (k == "text-decoration" || k == "text-decoration-line")
                        && v.contains("underline")
                })
        };
        let italic = |h: &Handle| {
            matches!(tag_of(h).as_deref(), Some("i" | "em"))
                || declarations(h)
                    .iter()
                    .any(|(k, v)| k == "font-style" && (v == "italic" || v == "oblique"))
        };
        BandStyle {
            strong: th || bold_throughout(cell, false) == Some(true),
            underline: throughout(cell, false, &underline) == Some(true),
            italic: throughout(cell, false, &italic) == Some(true),
            size: size_throughout(cell),
            indent: text_indent(cell),
        }
    }

    /// Does a band set as `self` group the rows set as `other`: at least as
    /// prominent in every way the two say, and more so in one? Bolder,
    /// underlined, upright over italic, larger, or set further out. A band
    /// set as the one beside it is its sibling, and groups none of it.
    fn stands_over(&self, other: &BandStyle) -> bool {
        // Half a point either way is the same indent; a hundredth, the same
        // size.
        let ranks = [
            (self.strong as i8 as f64, other.strong as i8 as f64, 0.0),
            (
                self.underline as i8 as f64,
                other.underline as i8 as f64,
                0.0,
            ),
            (!self.italic as i8 as f64, !other.italic as i8 as f64, 0.0),
            (-self.indent, -other.indent, 0.5),
        ];
        let mut ranks = ranks.to_vec();
        if let (Some(a), Some(b)) = (self.size, other.size) {
            ranks.push((a, b, 0.01));
        }
        ranks.iter().all(|(a, b, tol)| a >= &(b - tol))
            && ranks.iter().any(|(a, b, tol)| a > &(b + tol))
    }
}

/// The body rows that are bands: one cell across the whole table, labelling
/// the rows beneath it (`<td colspan="4">Food</td>` over the dishes) rather
/// than a row of data itself.
///
/// A band labels the rows under it up to the next row of one cell that it
/// does not stand over ([`BandStyle::stands_over`]): the next band of its
/// own level or above. It is a band only where those rows hold data. So a
/// group set over its sub-groups (`Power` bold over `Average (W)` in plain)
/// labels the sub-groups' rows too, and the two are read one over the
/// other. Rows of one cell set alike, one under another, are siblings:
/// each labels nothing, and is a row of its own. They are a list set in a
/// table, a subsidiaries' list's names under each bold country, or a
/// table's numbered notes. Read as bands, each carried every name above it.
///
/// A row that opens on a note's mark under rows of data is a note to them,
/// not a band: a note follows what it marks, and a band comes before what
/// it labels. Read as bands, a statement's notes (`(1) Amounts reclassified
/// …`) labelled the next year's rows.
///
/// Blank rows hold no data, and the last row has nothing beneath it to
/// label.
fn bands(
    cells: &[Vec<String>],
    full_width: &[bool],
    styles: &[Option<BandStyle>],
    header_rows: usize,
) -> Vec<usize> {
    let n = cells.len();
    let has_text = |r: usize| cells[r].iter().any(|t| !t.trim().is_empty());
    let data_above = |r: usize| (header_rows..r).any(|s| !full_width[s] && has_text(s));
    // Rows of one cell across, which end the rows a band labels where it
    // does not stand over them, whether or not they can be bands.
    let one_cell: Vec<bool> = (0..n)
        .map(|r| {
            r >= header_rows
                && full_width[r]
                && cells[r].first().is_some_and(|t| !t.trim().is_empty())
        })
        .collect();
    let candidate =
        |r: usize| one_cell[r] && r + 1 < n && !(opens_on_note_mark(&cells[r][0]) && data_above(r));
    let style = |r: usize| styles.get(r).copied().flatten().unwrap_or_default();
    // From the foot up: whether a row is a band rests on the rows under it.
    let mut band = vec![false; n];
    for r in (0..n).rev().filter(|&r| candidate(r)) {
        band[r] = (r + 1..n)
            .take_while(|&s| !one_cell[s] || style(r).stands_over(&style(s)))
            .any(|s| has_text(s) && !band[s]);
    }
    (0..n).filter(|&r| band[r]).collect()
}

/// Does a line open on a note's mark: a number or a letter in brackets
/// (`(1)`, `(a)`, `1)`), a symbol (`*`, `†`, `‡`, `§`), a raised figure
/// (`¹`), or a note's word (`Note:`, `Source:`)? Not a number closed by a
/// point, which numbers a section as often (`1. Basis of presentation`).
fn opens_on_note_mark(text: &str) -> bool {
    let t = text.trim_start();
    let Some(first) = t.chars().next() else {
        return false;
    };
    if matches!(
        first,
        '*' | '†' | '‡' | '§' | '¹' | '²' | '³' | '\u{2070}'..='\u{2079}'
    ) {
        return true;
    }
    let lower = t.to_lowercase();
    if ["note:", "notes:", "source:", "sources:"]
        .iter()
        .any(|w| lower.starts_with(w))
    {
        return true;
    }
    let label = match t.strip_prefix('(') {
        Some(rest) => rest.split_once(')').map(|(l, _)| l),
        None => t.split_once(')').map(|(l, _)| l),
    };
    label.is_some_and(|l| {
        let n = l.chars().count();
        (1..=3).contains(&n) && l.chars().all(|c| c.is_ascii_digit())
            || (n == 1 && l.chars().all(|c| c.is_ascii_lowercase()))
    })
}

/// Build the flat grid, carrying `colspan` / `rowspan` into the model's merge
/// flags — the same convention DOCX's gridSpan/vMerge map to and the PDF
/// engine derives from ruling.
fn emit_table(table: &Handle, out: &mut Out) {
    let mut trs = Vec::new();
    rows_under(table, &mut trs);

    let mut rows: Vec<Vec<(String, usize, usize)>> = Vec::new();
    let mut kinds: Vec<RowKind> = Vec::new();
    // How each row's first cell with text is set, to rank the rows that are
    // one cell across the table.
    let mut styles: Vec<Option<BandStyle>> = Vec::new();
    // Where each row with cells stands among all the table's rows. A row
    // with no cells is still a row (HTML's "processing rows"): a cell
    // spanning down over it takes it up as one of the rows it spans.
    let mut source: Vec<usize> = Vec::new();
    for (at, tr) in trs.iter().enumerate() {
        let mut cells = Vec::new();
        let mut marks = Vec::new();
        let mut style = None;
        for cell in children_of(tr) {
            let th = match tag_of(&cell).as_deref() {
                Some("th") => true,
                Some("td") => false,
                _ => continue,
            };
            // A table cell's text becomes a grid position, which has no
            // room for an anchor span; the link is dropped with it.
            let text = text_of(&cell).0;
            let caption = {
                let t = text.trim();
                t.len() > 2 && t.starts_with('(') && t.ends_with(')')
            };
            marks.push(CellMark {
                filled: !text.is_empty(),
                th,
                styled: !th && !text.is_empty() && header_styled(&cell),
                caption,
                figure: !th
                    && text.chars().any(|c| c.is_ascii_digit())
                    && !text.chars().any(char::is_alphabetic)
                    && bold_throughout(&cell, false) != Some(true),
            });
            if style.is_none() && !text.is_empty() {
                style = Some(BandStyle::of(&cell, th));
            }
            cells.push((text, num_attr(&cell, "colspan"), num_attr(&cell, "rowspan")));
        }
        if cells.is_empty() {
            continue;
        }
        kinds.push(row_kind(&marks));
        source.push(at);
        rows.push(cells);
        styles.push(style);
    }
    if rows.is_empty() {
        return;
    }
    heads_over_figures(&rows, &mut kinds);
    let mut thead_trs = Vec::new();
    for c in children_of(table) {
        if tag_of(&c).as_deref() == Some("thead") {
            rows_under(&c, &mut thead_trs);
        }
    }
    let thead = thead_trs
        .iter()
        .filter(|tr| {
            children_of(tr)
                .iter()
                .any(|c| matches!(tag_of(c).as_deref(), Some("td" | "th")))
        })
        .count()
        .min(rows.len());
    let mut header_rows = header_rows(&kinds, thead);
    // A list of fields has no header: under bold `<td>` cells at its top (a
    // press release's letterhead, `FOR IMMEDIATE RELEASE` beside `EXHIBIT
    // 99.1`), each row that sets a label beside a value labels it with a
    // colon (`FOR:`, `CONTACT:`). Read as a header, the letterhead named
    // every field's value. A header a `<thead>` or `<th>` states stands.
    if thead == 0
        && kinds[..header_rows]
            .iter()
            .all(|k| matches!(k, RowKind::Styled { .. } | RowKind::Blank))
        && lists_fields(&rows[header_rows..])
    {
        header_rows = 0;
    }
    let width = rows
        .iter()
        .map(|r| r.iter().map(|c| c.1).sum::<usize>())
        .max()
        .unwrap_or(0)
        .max(1);
    let n = rows.len();
    let mut grid = vec![String::new(); n * width];
    let mut m_left = vec![false; n * width];
    let mut m_down = vec![false; n * width];
    // Occupancy, so a rowspan from an earlier row displaces later cells the
    // way a browser lays them out.
    let mut taken = vec![false; n * width];
    // Rows that are one cell across the whole width, as laid out.
    let mut full_width = vec![false; n];

    for (r, cells) in rows.iter().enumerate() {
        let mut c = 0usize;
        for (text, colspan, rowspan) in cells {
            while c < width && taken[r * width + c] {
                c += 1;
            }
            if c >= width {
                break;
            }
            let cs = (*colspan).min(width - c);
            // The rows with cells among the `rowspan` rows from this one.
            let end = source[r].saturating_add(*rowspan);
            let rs = (r..n).take_while(|&k| source[k] < end).count();
            full_width[r] = cells.len() == 1 && c == 0 && cs == width && width > 1;
            grid[r * width + c] = text.clone();
            for dr in 0..rs {
                for dc in 0..cs {
                    taken[(r + dr) * width + c + dc] = true;
                    if dc > 0 {
                        m_left[(r + dr) * width + c + dc] = true;
                    }
                    if dr > 0 {
                        m_down[(r + dr) * width + c + dc] = true;
                    }
                }
            }
            c += cs;
        }
    }
    // A row holding nothing of its own, every cell either one above it
    // running down into it or an empty spacer, is the second line of the
    // record over it, not a row: a page laying each record over two rows
    // (`rowspan="2"` on every column) sets the second row as a lone spacer
    // cell, and read as a row it repeated the record. Not where a cell
    // starting in it runs on down: it is that cell's first row.
    let hollow: Vec<bool> = (0..n)
        .map(|r| {
            let row = r * width..(r + 1) * width;
            r > 0
                && row.clone().any(|i| m_down[i])
                && row.clone().all(|i| m_down[i] || grid[i].trim().is_empty())
                && (r + 1 >= n
                    || (0..width).all(|c| !m_down[(r + 1) * width + c] || m_down[r * width + c]))
        })
        .collect();
    let styles: Vec<Option<BandStyle>> =
        (0..n).filter(|&r| !hollow[r]).map(|r| styles[r]).collect();
    let (grid, m_left, m_down, full_width, header_rows, n) = if hollow.iter().any(|h| *h) {
        let keep = |r: usize| !hollow[r];
        let rows_of = |v: &[bool]| -> Vec<bool> {
            (0..n)
                .filter(|&r| keep(r))
                .flat_map(|r| v[r * width..(r + 1) * width].iter().copied())
                .collect()
        };
        let grid: Vec<String> = (0..n)
            .filter(|&r| keep(r))
            .flat_map(|r| grid[r * width..(r + 1) * width].iter().cloned())
            .collect();
        let full: Vec<bool> = (0..n).filter(|&r| keep(r)).map(|r| full_width[r]).collect();
        let header = header_rows - (0..header_rows.min(n)).filter(|&r| hollow[r]).count();
        let kept = full.len();
        (grid, rows_of(&m_left), rows_of(&m_down), full, header, kept)
    } else {
        (grid, m_left, m_down, full_width, header_rows, n)
    };
    let cells: Vec<Vec<String>> = (0..n)
        .map(|r| grid[r * width..(r + 1) * width].to_vec())
        .collect();
    let text = cells
        .iter()
        .map(|r| r.join(" | "))
        .collect::<Vec<_>>()
        .join("\n");
    let header_rows = header_rows.min(n);
    let sub_headers = bands(&cells, &full_width, &styles, header_rows);
    let mut e = element("doco:Table", text, None);
    e.header_rows = Some(header_rows);
    e.sub_headers = (!sub_headers.is_empty()).then_some(sub_headers);
    e.cells = Some(cells);
    e.merged_left = m_left.iter().any(|x| *x).then_some(m_left);
    e.merged_down = m_down.iter().any(|x| *x).then_some(m_down);
    let widths = column_widths(&trs);
    // A header row of its own over the table's first values: `<th>` cells
    // or cells set as a header, under any title rows.
    let opens_header = kinds
        .iter()
        .take_while(|k| !matches!(k, RowKind::Data))
        .any(|k| matches!(k, RowKind::Th { .. } | RowKind::Styled { .. }));
    let lead = opening_of(e.cells.as_deref().unwrap_or_default());
    link_across_break(&mut e, widths.as_deref(), opens_header, &lead, out);
    out.leads.insert(out.elements.len(), lead);
    out.last_table = widths.map(|w| (out.elements.len(), w));
    out.broke = false;
    out.push(e);
}

/// A table's opening: its first row with text, and where its first row of
/// several cells comes later, the rows down to that one (a title, the
/// company's name, the column names). A row saying the table goes on
/// (`Exhibit 21 (continued)`) is not of it.
fn opening_of(cells: &[Vec<String>]) -> Vec<Vec<String>> {
    let filled = |r: &Vec<String>| r.iter().filter(|t| !t.trim().is_empty()).count();
    let continued = |r: &Vec<String>| {
        let t = r.join(" ").to_lowercase();
        t.contains("continued") && t.split_whitespace().count() <= 8
    };
    let rows: Vec<&Vec<String>> = cells
        .iter()
        .filter(|r| filled(r) > 0)
        .skip_while(|r| continued(r))
        .collect();
    match rows.iter().position(|r| filled(r) > 1) {
        Some(k) => rows[..=k].iter().map(|r| (*r).clone()).collect(),
        None => rows.first().map(|r| vec![(*r).clone()]).unwrap_or_default(),
    }
}

/// A CSS page break on `side` (`before` or `after`) of this element:
/// `page-break-after: always`, `break-before: page` and the like. A filing
/// set as pages puts one between them, often on an empty `<hr>` or `<div>`.
fn breaks_page(h: &Handle, side: &str) -> bool {
    let (old, new) = (format!("page-break-{side}"), format!("break-{side}"));
    declarations(h).iter().any(|(k, v)| {
        let v = v.trim_end_matches("!important").trim();
        (*k == old && matches!(v, "always" | "left" | "right" | "page"))
            || (*k == new && matches!(v, "page" | "left" | "right" | "recto" | "verso" | "always"))
    })
}

/// The column widths a table declares on the first row that declares any,
/// each cell's span with its width (`98.9%`, `40pt`, empty where a cell
/// declares none).
fn column_widths(trs: &[Handle]) -> Option<Vec<(usize, String)>> {
    trs.iter().find_map(|tr| {
        let cells: Vec<Handle> = children_of(tr)
            .into_iter()
            .filter(|c| matches!(tag_of(c).as_deref(), Some("td" | "th")))
            .collect();
        let widths: Vec<String> = cells
            .iter()
            .map(|c| {
                declarations(c)
                    .into_iter()
                    .find(|(k, _)| k == "width")
                    .map(|(_, v)| v)
                    .or_else(|| attr_of(c, "width"))
                    .unwrap_or_default()
                    .replace(' ', "")
                    .to_ascii_lowercase()
            })
            .collect();
        widths.iter().any(|w| !w.is_empty()).then(|| {
            cells
                .iter()
                .map(|c| num_attr(c, "colspan"))
                .zip(widths)
                .collect()
        })
    })
}

/// Two tables' declared widths are one layout: cell for cell the same span
/// and the same width, to a hundredth of it (a share rounded another way).
fn same_widths(a: &[(usize, String)], b: &[(usize, String)]) -> bool {
    let split = |w: &str| {
        let end = w
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(w.len());
        (w[..end].parse::<f64>().ok(), w[end..].to_string())
    };
    a.len() == b.len()
        && a.len() >= 2
        && a.iter().zip(b).all(|((sa, wa), (sb, wb))| {
            sa == sb
                && match (split(wa), split(wb)) {
                    ((Some(x), ua), (Some(y), ub)) => ua == ub && (x - y).abs() <= 0.01 * x.max(y),
                    _ => wa == wb,
                }
        })
}

/// Is `e`, read between two parts of a table, the page's furniture: a folio
/// (`2`, `Page 3`, `- ii -`), a note at the page's foot (`* denotes
/// Guarantor`), a line saying the table goes on (`Exhibit 21
/// (continued)`), or a running head the document set before (`EXHIBIT
/// 21.1` at each page's head)?
fn page_furniture(e: &Element, earlier: &[Element]) -> bool {
    if !matches!(e.kind.as_str(), "doco:Paragraph" | "doco:SectionTitle") {
        return false;
    }
    let t = e.text.trim();
    let lower = t.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let folio = words.len() <= 4
        && words.iter().all(|w| {
            let w = w.trim_matches(|c: char| !c.is_alphanumeric());
            w.is_empty()
                || w == "page"
                || w == "of"
                || w.chars().all(|c| c.is_ascii_digit())
                || (w.len() <= 6 && w.chars().all(|c| "ivxlcdm".contains(c)))
        });
    let continued = words.len() <= 8 && lower.contains("continued");
    let note = e.kind == "doco:Paragraph" && opens_on_note_mark(t);
    let running = earlier.iter().any(|x| x.text.trim() == t);
    folio || continued || note || running
}

/// Link a table a page break cut to its part on the page before.
///
/// A filing set as pages (`<hr style="page-break-after:always">` between
/// them) closes a long table at each page's foot and opens it again at the
/// next page's head: a list of subsidiaries is one table per page. The part
/// after a break carries on the table before it where only the page's
/// furniture stands between them ([`page_furniture`]), its cells declare the
/// same widths, and it opens with no header of its own or with the table's
/// header over again. A table opening on another header is another table,
/// whatever its widths; a part that is the one before over again, every
/// row, is the next copy of a form.
fn link_across_break(
    e: &mut Element,
    widths: Option<&[(usize, String)]>,
    opens_header: bool,
    lead: &[Vec<String>],
    out: &mut Out,
) {
    let (Some(widths), true, Some((p, before))) = (widths, out.broke, out.last_table.as_ref())
    else {
        return;
    };
    let p = *p;
    if !same_widths(before, widths)
        || !out.elements[p + 1..]
            .iter()
            .all(|x| page_furniture(x, &out.elements[..p]))
    {
        return;
    }
    let (Some(prev), Some(rows)) = (out.elements[p].cells.as_ref(), e.cells.as_ref()) else {
        return;
    };
    let same = |a: &[String], b: &[String]| {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(x, y)| x.split_whitespace().eq(y.split_whitespace()))
    };
    if prev.len() == rows.len() && prev.iter().zip(rows).all(|(a, b)| same(a, b)) {
        return;
    }
    // The part after opens on a row laid out as one of the part before's:
    // its text in columns one of them fills (some of them, where the break
    // cut a cell and its rest opens the part). A table the break cut goes
    // on with rows like its own; a new table opens on rows of its own
    // (`Lease Month | Annual Basic Rent Rate | Monthly Basic Rent` under a
    // lease's two-column terms).
    // A row saying the table goes on (`Exhibit 21 (continued)`) opens the
    // part as its page's furniture does: the part's rows start under it.
    let continued = |r: &[String]| {
        let t = r.join(" ").to_lowercase();
        t.contains("continued") && t.split_whitespace().count() <= 8
    };
    let lines = |v: &[Vec<String>]| -> Vec<usize> {
        (0..v.len())
            .filter(|&r| v[r].iter().any(|t| !t.trim().is_empty()))
            .collect()
    };
    let bl: Vec<usize> = {
        let all = lines(rows);
        let skip = all.iter().take_while(|&&r| continued(&rows[r])).count();
        all[skip..].to_vec()
    };
    let Some(first) = bl.first().map(|&r| &rows[r]) else {
        return;
    };
    let fills = |r: &[String]| {
        r.len() == first.len()
            && first
                .iter()
                .zip(r)
                .all(|(f, t)| f.trim().is_empty() || !t.trim().is_empty())
    };
    if !prev.iter().any(|r| fills(r)) {
        return;
    }
    // The table's opening, as its first part set it ([`opening_of`]).
    let opening: Vec<Vec<String>> = out
        .openings
        .get(&p)
        .cloned()
        .unwrap_or_else(|| out.leads.get(&p).cloned().unwrap_or_default());
    let restates = opening.first().is_some_and(|o| same(o, first));
    // A part setting a header row of its own over its values, `<th>` cells
    // or cells set as a header, is another table unless it opens on the
    // table's opening row over again: a budget's `Section | Scorpius Service
    // Fee | Invoice Amount` under one whose columns were `… | Estimated
    // Consumables`, or the next statement of a filing's financial
    // statements, under the company's name and its own title.
    if opens_header && e.header_rows.unwrap_or(0) == 0 && !restates {
        return;
    }
    let own = out.elements[p].header_rows.unwrap_or(0).min(prev.len());
    let head: Vec<Vec<String>> = if own > 0 {
        prev[..own].to_vec()
    } else {
        out.heads.get(&p).cloned().unwrap_or_default()
    };
    // The header over again, its rows with text in turn, whatever blank
    // sizing rows either side sets.
    let hl = lines(&head);
    let repeats = !hl.is_empty()
        && bl.len() > hl.len()
        && hl.iter().zip(&bl).all(|(&h, &b)| same(&head[h], &rows[b]));
    if e.header_rows.unwrap_or(0) > 0 && !repeats {
        return;
    }
    // A part opening as the table opened but under title rows of its own
    // is a new table set the same way: a statement after a statement, each
    // under the company's name and its own title.
    let titles = |v: &[Vec<String>]| -> Vec<Vec<String>> {
        v.iter()
            .filter(|r| r.iter().filter(|t| !t.trim().is_empty()).count() == 1)
            .cloned()
            .collect()
    };
    let (theirs, mine) = (titles(&opening), titles(lead));
    if restates
        && (theirs.len() != mine.len() || !theirs.iter().zip(&mine).all(|(a, b)| same(a, b)))
    {
        return;
    }
    let header = if repeats { bl[hl.len() - 1] + 1 } else { 0 };
    e.header_rows = Some(header);
    if let Some(subs) = e.sub_headers.take() {
        let subs: Vec<usize> = subs.into_iter().filter(|&r| r >= header).collect();
        e.sub_headers = (!subs.is_empty()).then_some(subs);
    }
    let at = out.elements.len();
    if !head.is_empty() {
        out.heads.insert(at, head);
    }
    if !opening.is_empty() {
        out.openings.insert(at, opening);
    }
    out.links.push((p, at));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(e: &[Element]) -> Vec<&str> {
        e.iter().map(|x| x.kind.as_str()).collect()
    }

    #[test]
    fn a_page_declares_its_title_and_author_in_its_head() {
        let info = info(
            "<html><head><title>Quarterly\n  report</title>\
             <meta name=\"Author\" content=\"Ada Park\"></head>\
             <body><svg><title>a chart</title></svg><p>Text</p></body></html>",
        );
        assert_eq!(info.title.as_deref(), Some("Quarterly report"));
        assert_eq!(info.creators, ["Ada Park"]);
        // A drawing's title is not the page's.
        let bare = super::info("<p>Text</p><svg><title>a chart</title></svg>");
        assert_eq!(bare.title, None);
    }

    #[test]
    fn a_messages_own_image_is_a_figure_where_it_is_drawn() {
        let src = "<p>See below.</p><p><img src=\"cid:shot1%40example.org\" alt=\"  Record \n screen \"></p>\
                   <table><tr><td>Name</td><td>Logo <img src=\"CID:logo@x\"></td></tr>\
                   <tr><td>a</td><td>b</td></tr></table>\
                   <ul><li>Item <img src=\"cid:i@x\"><ul><li>Inner <img src=\"cid:j@x\"></li></ul></li></ul>\
                   <div>Loose <img src=\"cid:k@x\"> text<img src=\"https://example.org/web.png\"><img src=\"日本.png\"><img src=\"aéé.png\"></div>\
                   <p style=\"display:none\"><img src=\"cid:hidden@x\"></p>";
        let (els, depths) = parse_with_quote_depth(src);
        assert_eq!(els.len(), depths.len());
        let got: Vec<(&str, Option<&str>)> = els
            .iter()
            .map(|e| (e.kind.as_str(), e.figure.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("doco:Paragraph", None),
                ("doco:Figure", Some("cid:shot1@example.org")),
                ("doco:Table", None),
                ("doco:Figure", Some("cid:logo@x")),
                ("doc:ListItem", None),
                ("doco:Figure", Some("cid:i@x")),
                ("doc:ListItem", None),
                ("doco:Figure", Some("cid:j@x")),
                ("doco:Paragraph", None),
                ("doco:Figure", Some("cid:k@x")),
            ]
        );
        assert_eq!(els[1].text, "Record screen");
        assert_eq!(els[8].text, "Loose text");
        // One parse for both, as a message's body is read.
        let (body, _, ids) = parse_message(src);
        assert_eq!(body.len(), els.len());
        assert_eq!(
            ids.shown,
            ["shot1@example.org", "logo@x", "i@x", "j@x", "k@x"]
        );
        assert!(ids.around.is_empty());
        assert_eq!(ids, cid_ids(src));
        // Read as a page, not a message, no image is anything.
        assert!(parse(src).iter().all(|e| e.kind != "doco:Figure"));
    }

    #[test]
    fn a_messages_image_outside_its_main_content_is_not_shown() {
        // A body that marks its main content is read for that alone: an
        // image of the template around it is not shown in the message, so
        // no figure draws it and the e-mail reader is not told it is shown
        // (it would draw it at the end of the message).
        let src = "<div><img src=\"cid:banner@x\"></div>\
                   <main><p>Totals below.</p><p><img src=\"cid:shot@x\"></p></main>\
                   <footer><img src=\"cid:logo@x\"></footer>";
        let (els, _, ids) = parse_message(src);
        let figures: Vec<&str> = els.iter().filter_map(|e| e.figure.as_deref()).collect();
        assert_eq!(figures, ["cid:shot@x"]);
        assert_eq!(ids.shown, ["shot@x"]);
        // Cited around it, they are the template's, told from an image the
        // message never cites.
        assert_eq!(ids.around, ["banner@x", "logo@x"]);
        assert_eq!(cid_ids(src), ids);
        // A main with no text is no main: the page is read whole.
        let src = "<main><img src=\"cid:shot@x\"></main><p>Hi <img src=\"cid:logo@x\"></p>";
        assert_eq!(cid_ids(src).shown, ["shot@x", "logo@x"]);
        assert!(cid_ids(src).around.is_empty());
    }

    #[test]
    fn headings_paragraphs_and_items() {
        let els =
            parse("<h1>Title</h1><p>Body <em>text</em> here.</p><ul><li>one</li><li>two</li></ul>");
        assert_eq!(
            kinds(&els),
            [
                "doco:SectionTitle",
                "doco:Paragraph",
                "doc:ListItem",
                "doc:ListItem"
            ]
        );
        assert_eq!(els[0].level, Some(1));
        // Inline markup styles a phrase; it does not divide one.
        assert_eq!(els[1].text, "Body text here.");
    }

    fn texts(e: &[Element]) -> Vec<&str> {
        e.iter().map(|x| x.text.as_str()).collect()
    }

    #[test]
    fn text_set_straight_in_a_container_is_read() {
        // How a div-built page, and nearly every email, sets its text.
        let els = parse(
            "<body><div>Hi Ada,<div><br></div><div>The pilot starts <b>in May</b>.</div>\
             <div>Thanks<br>Ben</div>Loose text<p>A paragraph</p>after it</div></body>",
        );
        assert_eq!(
            texts(&els),
            vec![
                "Hi Ada,",
                "The pilot starts in May.",
                "Thanks Ben",
                "Loose text",
                "A paragraph",
                "after it"
            ]
        );
        assert!(kinds(&els).iter().all(|k| *k == "doco:Paragraph"));
    }

    #[test]
    fn two_line_breaks_in_a_row_end_a_paragraph() {
        let els = parse("<div>One line<br>still one<br><br>Two</div>");
        assert_eq!(texts(&els), vec!["One line still one", "Two"]);
    }

    #[test]
    fn cited_quotations_are_counted_and_an_indent_is_not() {
        let (els, depths) = parse_with_quote_depth(
            "<div>Reply</div><blockquote type=\"cite\"><div>Quoted</div>\
             <div class=\"gmail_quote\"><div>Attribution</div>\
             <blockquote class=\"gmail_quote\"><p>Deeper</p></blockquote></div>\
             <div>Back</div></blockquote>\
             <blockquote style=\"margin:0 0 0 40px\"><p>Indented</p></blockquote>",
        );
        assert_eq!(
            texts(&els),
            [
                "Reply",
                "Quoted",
                "Attribution",
                "Deeper",
                "Back",
                "Indented"
            ]
        );
        assert_eq!(depths, [0, 1, 2, 3, 1, 0]);
    }

    #[test]
    fn a_pre_keeps_its_lines_blank_lines_and_spacing() {
        // How a hearing transcript or a public law is published: the whole
        // document one `<pre>`, its letterhead and addresses set by spaces.
        let els = parse(
            "<body><pre>\nCOMMITTEE ON ENERGY AND COMMERCE\n\nWashington, DC 20515\n\n\
             \x20   Dear Chairman Example:\n\n    Line with   three   spaces.\n</pre></body>",
        );
        assert_eq!(kinds(&els), ["doco:Paragraph"]);
        assert_eq!(
            els[0].text,
            "COMMITTEE ON ENERGY AND COMMERCE\n\nWashington, DC 20515\n\n\
             \x20   Dear Chairman Example:\n\n    Line with   three   spaces."
        );
        // Text outside a `<pre>` still flows.
        let p = parse("<p>one\n\n   two</p><pre>a\n  b</pre><p>three</p>");
        assert_eq!(texts(&p), ["one two", "a\n  b", "three"]);
    }

    #[test]
    fn a_pre_keeps_its_links_columns_and_breaks() {
        let e = parse(
            "<pre>Name\tRoom   \nAda Park\t214\nwrite to <a href=\"mailto:a@example.org\">the\n  clerk</a>\
             <br>l\u{92}art\u{a0}x  \n\n\n</pre>",
        );
        // A tab sets a column and stays; the spaces a line ends in are not
        // drawn; a `<br>` breaks the line; a no-break space is a space.
        assert_eq!(
            e[0].text,
            "Name\tRoom\nAda Park\t214\nwrite to the\n  clerk\nl\u{2019}art x"
        );
        let l = &e[0].links.as_ref().expect("links")[0];
        let (b, end) = l.span().unwrap();
        let anchor: String = e[0].text.chars().skip(b).take(end - b).collect();
        assert_eq!(anchor, "the\n  clerk");
        assert_eq!(l.href(), "mailto:a@example.org");
        // A block set inside one starts a line of its own.
        let d = parse("<pre><div>a</div><div>b</div>c</pre>");
        assert_eq!(d[0].text, "a\nb\nc");
    }

    #[test]
    fn a_statute_without_heading_markup_reads_as_sections() {
        // How the Official Journal publishes a regulation: its outline is in
        // classes and identifiers of its own, with no heading element.
        let els = parse(
            "<div id=\"cpt_IV\"><p class=\"oj-ti-section-1\"><span class=\"oj-italic\">CHAPTER IV</span></p>\
             <div class=\"eli-title\"><p class=\"oj-ti-section-2\">Controller and processor</p></div>\
             <div class=\"eli-subdivision\" id=\"art_30\"><p class=\"oj-ti-art\">Article\u{a0}30</p>\
             <div class=\"eli-title\"><p class=\"oj-sti-art\">Records of processing activities</p></div>\
             <p class=\"oj-normal\">1.\u{a0}\u{a0}\u{a0}Each controller shall maintain a record.</p></div></div>",
        );
        assert_eq!(
            kinds(&els),
            ["doco:SectionTitle", "doco:SectionTitle", "doco:Paragraph"]
        );
        assert_eq!(
            texts(&els)[..2],
            [
                "CHAPTER IV Controller and processor",
                "Article 30 Records of processing activities"
            ]
        );
        assert_eq!((els[0].level, els[1].level), (Some(1), Some(2)));
        let ids: Vec<&str> = els.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["elem-00001", "elem-00002", "elem-00003"]);
        // A page that declares its headings keeps them as declared.
        let declared = parse("<h1>Terms</h1><p>Article 1</p><p>Scope</p>");
        assert_eq!(
            kinds(&declared),
            ["doco:SectionTitle", "doco:Paragraph", "doco:Paragraph"]
        );
    }

    #[test]
    fn a_quotation_holding_paragraphs_is_their_container() {
        let els = parse("<blockquote><p>First.</p><div>Second.</div></blockquote><blockquote>Short one.</blockquote>");
        assert_eq!(texts(&els), vec!["First.", "Second.", "Short one."]);
    }

    #[test]
    fn a_link_in_loose_text_keeps_its_anchor() {
        let els = parse("<div>See <a href=\"https://example.org/q\">the quote</a> today.</div>");
        let l = &els[0].links.as_ref().unwrap()[0];
        assert_eq!(l.span(), Some((4, 13)));
        assert_eq!(l.href(), "https://example.org/q");
    }

    #[test]
    fn non_content_subtrees_are_dropped() {
        let els = parse(
            "<head><title>t</title></head><body><script>var x=1;</script>\
             <style>p{}</style><nav>Home About</nav><p>real</p></body>",
        );
        assert_eq!(els.len(), 1);
        assert_eq!(els[0].text, "real");
    }

    #[test]
    fn table_cells_own_their_text() {
        // A <p> inside a cell must not also emit as a paragraph, or the text
        // appears twice.
        let els = parse(
            "<table><tr><td><p>cell</p></td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>",
        );
        assert_eq!(kinds(&els), ["doco:Table"]);
        assert_eq!(els[0].cells.as_ref().unwrap()[0][0], "cell");
    }

    /// A filing's table of subsidiaries, set as pages: each page's part a
    /// table of its own, sized by an empty first row, its folio under it
    /// and a page break after.
    fn paged(parts: &[&str], between: &str) -> String {
        let sizing = r#"<tr><td style="width:60%"></td><td style="width:40%"></td></tr>"#;
        parts
            .iter()
            .enumerate()
            .map(|(i, rows)| {
                let brk = if i + 1 < parts.len() {
                    format!(
                        r#"<p>{}</p><hr style="page-break-after:always">{between}"#,
                        i + 1
                    )
                } else {
                    String::new()
                };
                format!("<table>{sizing}{rows}</table>{brk}")
            })
            .collect()
    }

    fn tables(els: &[Element]) -> Vec<&Element> {
        els.iter().filter(|e| e.kind == "doco:Table").collect()
    }

    #[test]
    fn a_table_a_page_break_cut_carries_on() {
        let head = "<tr><th>Name</th><th>Jurisdiction</th></tr>";
        let rows = |a: &str, b: &str| {
            format!("<tr><td>{a} LLC</td><td>Delaware</td></tr><tr><td>{b} Ltd</td><td>Ireland</td></tr>")
        };
        // The second part, no header of its own, after the folio and break.
        let html = paged(
            &[
                &format!("{head}{}", rows("Acme", "Acme")),
                &rows("Beta", "Beta"),
            ],
            "",
        );
        let els = parse(&html);
        let t = tables(&els);
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].continues.as_deref(), Some(t[0].id.as_str()));
        assert_eq!(t[1].header_rows, Some(0));
        // A part setting the header over again keeps it as its header, a
        // running head at the next page's top between them.
        let html = paged(
            &[
                &format!("{head}{}", rows("Acme", "Acme")),
                &format!("{head}{}", rows("Beta", "Beta")),
            ],
            "<p>Exhibit 21.1</p>",
        );
        let els = parse(&format!("<p>Exhibit 21.1</p>{html}"));
        let t = tables(&els);
        assert_eq!(t[1].continues.as_deref(), Some(t[0].id.as_str()));
        assert_eq!(t[1].header_rows, Some(2));
    }

    #[test]
    fn tables_of_one_layout_stay_apart_without_a_break_or_under_another_header() {
        let rows = "<tr><td>Revenue</td><td>$732</td></tr><tr><td>Net income</td><td>$41</td></tr>";
        let head = |h: &str| format!("<tr><th>Item</th><th>{h}</th></tr>");
        // No page break between them: two tables.
        let one = format!(
            r#"<table><tr><td style="width:60%"></td><td style="width:40%"></td></tr>{}{rows}</table>"#,
            head("2026")
        );
        let els = parse(&format!("{one}{one}"));
        assert!(tables(&els).iter().all(|t| t.continues.is_none()));
        // Across a break, the same widths under another header: another
        // table, the year before's.
        let html = paged(
            &[
                &format!("{}{rows}", head("2026")),
                &format!("{}{rows}", head("2025")),
            ],
            "",
        );
        assert!(tables(&parse(&html)).iter().all(|t| t.continues.is_none()));
        // Text of the page's own between the parts: no carry-on either.
        let html = paged(
            &[
                &format!("{}{rows}", head("2026")),
                "<tr><td>Assets</td><td>$90</td></tr>",
            ],
            "<p>The table below sets out the company's assets at the year's end.</p>",
        );
        assert!(tables(&parse(&html)).iter().all(|t| t.continues.is_none()));
        // Another column layout: no carry-on.
        let html = paged(&[&format!("{}{rows}", head("2026")), rows], "")
            .replacen("width:60%", "width:70%", 3)
            .replacen("width:70%", "width:60%", 1);
        assert!(tables(&parse(&html)).iter().all(|t| t.continues.is_none()));
        // A statement after a statement, each under the company's name and
        // a title of its own, set bold: the second opens as the first did,
        // then sets its own title.
        let statement = |title: &str| {
            format!("<tr><td><b>Acme Inc.</b></td><td></td></tr><tr><td><b>{title}</b></td><td></td></tr><tr><th>Item</th><th>2026</th></tr>{rows}")
        };
        let html = paged(
            &[
                &statement("Balance Sheets"),
                &statement("Statements of Cash Flows"),
            ],
            "",
        );
        assert!(tables(&parse(&html)).iter().all(|t| t.continues.is_none()));
    }

    #[test]
    fn a_drawings_text_reads_back_a_fragment_a_block() {
        // The XHTML writer's figure: a block for each fragment, read back as
        // one fragment of the drawing it names.
        let els = parse(
            "<p>Our partners:</p>\
             <figure data-figure=\"figure-2-0\">\
             <div class=\"doco-figure-text\">STATE AND FEDERAL AGENCIES</div>\
             <div class=\"doco-figure-text\">UNIVERSITIES</div>\
             <div class=\"doco-figure-text\"></div>\
             </figure>",
        );
        assert_eq!(
            kinds(&els),
            ["doco:Paragraph", "doco:Figure", "doco:Figure"]
        );
        assert_eq!(
            texts(&els)[1..],
            ["STATE AND FEDERAL AGENCIES", "UNIVERSITIES"]
        );
        assert!(els[1..]
            .iter()
            .all(|e| e.figure.as_deref() == Some("figure-2-0")));
        // A page's own figure, its picture captioned, reads as before.
        let els = parse(
            "<figure><img src=\"a.png\"><figcaption>Figure 1. Survey vessels</figcaption></figure>",
        );
        assert_eq!(kinds(&els), ["doco:Paragraph"]);
    }

    #[test]
    fn a_layout_table_reads_as_its_cells_content() {
        // How an email sets a message: a centred column inside a frame,
        // with the one data table it carries inside that.
        let els = parse(
            "<table width=\"100%\"><tr><td align=\"center\">\
               <table><tr><td><h2>Your bill</h2></td></tr>\
                 <tr><td>Your balance is ready.<br><br>Details below.</td></tr>\
                 <tr><td><table>\
                   <tr><td>Invoice Date</td><td>Amount Due</td></tr>\
                   <tr><td>03/14/2026</td><td>$1,200.00</td></tr>\
                 </table></td></tr>\
               </table>\
             </td></tr></table>",
        );
        assert_eq!(
            kinds(&els),
            [
                "doco:SectionTitle",
                "doco:Paragraph",
                "doco:Paragraph",
                "doco:Table"
            ]
        );
        assert_eq!(
            texts(&els)[..3],
            ["Your bill", "Your balance is ready.", "Details below."]
        );
        assert_eq!(
            els[3].cells.as_ref().unwrap()[1],
            vec!["03/14/2026", "$1,200.00"]
        );
    }

    #[test]
    fn a_table_is_laid_out_by_its_authors_word_or_its_shape() {
        let one_row = parse("<table><tr><td>Logo</td><td>Banner</td></tr></table>");
        assert_eq!(texts(&one_row), ["Logo", "Banner"]);
        let one_column = parse("<table><tr><td>Top</td></tr><tr><td>Bottom</td></tr></table>");
        assert_eq!(texts(&one_column), ["Top", "Bottom"]);
        let said = parse(
            "<table role=\"presentation\"><tr><td>a</td><td>b</td></tr>\
             <tr><td>c</td><td>d</td></tr></table>",
        );
        assert!(kinds(&said).iter().all(|k| *k == "doco:Paragraph"));
        // A header over a column says it is a list of values.
        let headed = parse("<table><tr><th>Total</th></tr><tr><td>12</td></tr></table>");
        assert_eq!(kinds(&headed), ["doco:Table"]);
    }

    #[test]
    fn columns_set_in_th_are_still_laid_out() {
        // How Foundation for Emails sets a message: each column a `<th>`,
        // each holding a table of its own.
        let els = parse(
            "<table class=\"row\"><tr>\
               <th class=\"columns\"><table><tr><th><p>Hello Ada,</p></th></tr></table></th>\
               <th class=\"columns\"><table><tr><th><p>Your statement is ready.</p></th></tr></table></th>\
             </tr></table>",
        );
        assert_eq!(texts(&els), ["Hello Ada,", "Your statement is ready."]);
        assert!(kinds(&els).iter().all(|k| *k == "doco:Paragraph"));
    }

    #[test]
    fn header_rows_come_from_th() {
        let els = parse(
            "<table><thead><tr><th>Year</th><th>Total</th></tr></thead>\
             <tbody><tr><td>2024</td><td>12</td></tr></tbody></table>",
        );
        let t = &els[0];
        assert_eq!(t.header_rows, Some(1));
        assert_eq!(t.cells.as_ref().unwrap()[1], vec!["2024", "12"]);
    }

    fn header(html: &str) -> (Option<usize>, Vec<Vec<String>>) {
        let els = parse(html);
        let t = els
            .iter()
            .find(|e| e.kind == "doco:Table")
            .expect("a table");
        (t.header_rows, t.cells.clone().unwrap())
    }

    #[test]
    fn a_records_second_row_of_spanned_cells_and_a_spacer_is_no_row() {
        // Each record over two rows, every column spanning both, the second
        // row a lone spacer cell; a group label spanning the records.
        let (heads, cells) = header(
            "<table><tr><th>Brand</th><th>Model</th><th>Price</th><td>&nbsp;</td></tr>\
             <tr><td rowspan=\"4\">Acme</td><td rowspan=\"2\">A-1</td>\
                 <td rowspan=\"2\">$5</td><td>&nbsp;</td></tr><tr><td>&nbsp;</td></tr>\
             <tr><td rowspan=\"2\">A-2</td><td rowspan=\"2\">$7</td><td>&nbsp;</td></tr>\
                 <tr><td>&nbsp;</td></tr></table>",
        );
        assert_eq!(heads, Some(1));
        let rows: Vec<Vec<&str>> = cells
            .iter()
            .map(|r| r.iter().map(|c| c.trim()).collect())
            .collect();
        assert_eq!(
            rows,
            vec![
                vec!["Brand", "Model", "Price", ""],
                vec!["Acme", "A-1", "$5", ""],
                vec!["", "A-2", "$7", ""],
            ]
        );
        // A row whose cell starts a span of its own is that cell's first row.
        let (_, cells) = header(
            "<table><tr><th>A</th><th>B</th></tr>\
             <tr><td rowspan=\"2\">x</td><td>1</td></tr>\
             <tr><td rowspan=\"2\"></td></tr><tr><td>y</td></tr></table>",
        );
        assert_eq!(cells.len(), 4);
    }

    #[test]
    fn a_letterhead_over_a_list_of_fields_is_no_header() {
        let letterhead = "<table><tr><td style=\"font-weight:700\">FOR IMMEDIATE RELEASE</td>\
             <td></td><td style=\"font-weight:700\">EXHIBIT 99.1</td></tr>\
             <tr><td>FOR:</td><td>&#160;</td><td>EMCOR GROUP, INC.</td></tr>\
             <tr><td>News Release</td><td></td><td></td></tr>\
             <tr><td>CONTACT:</td><td></td><td>Andy Backman</td></tr></table>";
        assert_eq!(header(letterhead).0, Some(0));
        // Bold heads over values that are not fields stay the header.
        let heads = "<table><tr><td style=\"font-weight:700\">Item</td>\
             <td style=\"font-weight:700\">Amount</td></tr>\
             <tr><td>Rent:</td><td>100</td></tr><tr><td>Heat</td><td>20</td></tr></table>";
        assert_eq!(header(heads).0, Some(1));
    }

    #[test]
    fn a_units_row_of_th_under_the_thead_goes_on_with_the_header() {
        let (n, cells) = header(
            "<table><thead><tr><th></th><th>March<br/>2026</th><th>April<br/>2026<sup>r</sup></th>\
             <th>March to April 2026</th></tr></thead><tbody>\
             <tr><th></th><th>thousands of units</th><th>thousands of units</th><th>% change</th></tr>\
             <tr><th>North</th><td>1,204</td><td>1,250</td><td>3.8</td></tr>\
             <tr><th>South</th><td>980</td><td>1,011</td><td>3.2</td></tr></tbody></table>",
        );
        assert_eq!(n, Some(2));
        // A revised mark is a note on the header, not part of its year.
        assert_eq!(cells[0][2], "April 2026 r");
    }

    #[test]
    fn an_empty_td_corner_does_not_make_a_header_row_data() {
        let (n, _) = header(
            "<table><tr><td></td><th colspan=\"2\">12-month rate (%)</th><th colspan=\"2\">1-month rate (%)</th></tr>\
             <tr><td></td><th>May 2026</th><th>June 2026</th><th>May 2026</th><th>June 2026</th></tr>\
             <tr><th>All items</th><td>3.6</td><td>3.7</td><td>0.4</td><td>0.5</td></tr>\
             <tr><th>Food</th><td>2.1</td><td>2.4</td><td>0.2</td><td>0.3</td></tr></table>",
        );
        assert_eq!(n, Some(2));
        // A label beside empty values is a row, not a header.
        let (n, _) = header(
            "<table><tr><th>Region</th><td></td><td></td></tr>\
             <tr><th>North</th><td>1</td><td>2</td></tr><tr><th>South</th><td>3</td><td>4</td></tr></table>",
        );
        assert_eq!(n, Some(0));
    }

    #[test]
    fn a_filers_header_in_bold_or_ruled_td_cells_is_the_header() {
        let ruled = "font-weight:bold;border-bottom:1px solid #000";
        let (n, _) = header(&format!(
            "<table><tr><td style=\"{ruled}\">Region</td><td style=\"{ruled}\">2024</td>\
             <td style=\"{ruled}\">2023</td></tr>\
             <tr><td>North</td><td>120</td><td>110</td></tr><tr><td>South</td><td>95</td><td>90</td></tr></table>"
        ));
        assert_eq!(n, Some(1));
        // As an SEC statement sets it: two rows of bold labels, spans and a
        // spacer row, then a bold band over the values, which is not header.
        let (n, cells) = header(
            "<table><tr><td></td><td colspan=\"2\" style=\"font-weight:bold\">Three months ended</td>\
               <td colspan=\"2\" style=\"font-weight:bold\">Nine months ended</td></tr>\
             <tr><td></td><td></td><td></td><td></td><td></td></tr>\
             <tr><td><b>(in millions)</b></td><td><b>2018</b></td><td><b>2017</b></td>\
               <td style=\"border-bottom: 1px solid\">2018</td><td style=\"border-bottom-style:solid\">2017</td></tr>\
             <tr><td><b>Revenues</b></td><td></td><td></td><td></td><td></td></tr>\
             <tr><td>Premiums</td><td>321.1</td><td>282.8</td><td>914.5</td><td>750.6</td></tr></table>",
        );
        assert_eq!(n, Some(3));
        assert_eq!(cells[3][0], "Revenues");
        // Bold everywhere is emphasis, not a header; so is a grid's rule on
        // every cell.
        for html in [
            "<table><tr><td><b>A</b></td><td><b>1</b></td></tr><tr><td><b>B</b></td><td><b>2</b></td></tr></table>",
            "<table><tr><td style=\"border-bottom:1px solid\">A</td><td style=\"border-bottom:1px solid\">1</td></tr>\
             <tr><td style=\"border-bottom:1px solid\">B</td><td style=\"border-bottom:1px solid\">2</td></tr></table>",
            "<table><tr><td style=\"border-bottom:none\">A</td><td style=\"border-bottom-color:#000\">1</td></tr>\
             <tr><td>B</td><td>2</td></tr></table>",
        ] {
            assert_eq!(header(html).0, Some(0), "{html}");
        }
    }

    #[test]
    fn a_hairline_under_the_heads_is_a_rule() {
        // A filing's unit caption over bold heads, each cell ruled beneath
        // at half a point or less; the caption is plain.
        for width in ["0.5pt", "0.75pt", ".5pt", "0.4px", "1px", "thin"] {
            let r = format!("border-bottom:{width} solid #000");
            let (n, _) = header(&format!(
                "<table><tr><td style=\"{r}\">(in thousand tonnes)</td>\
                 <td style=\"{r}\"><b>2024</b></td><td style=\"{r}\"><b>2023</b></td></tr>\
                 <tr><td>North plant</td><td>1,240</td><td>1,180</td></tr>\
                 <tr><td>South plant</td><td>615</td><td>590</td></tr></table>"
            ));
            assert_eq!(n, Some(1), "{width}");
        }
        // A width of zero draws nothing.
        for width in ["0", "0px", "0.0pt"] {
            let r = format!("border-bottom:{width} solid #000");
            let (n, _) = header(&format!(
                "<table><tr><td style=\"{r}\">A</td><td style=\"{r}\">1</td></tr>\
                 <tr><td>B</td><td>2</td></tr><tr><td>C</td><td>3</td></tr></table>"
            ));
            assert_eq!(n, Some(0), "{width}");
        }
    }

    #[test]
    fn a_units_caption_or_an_empty_label_cell_leaves_the_heads_a_header() {
        let r = "border-bottom:0.5pt solid #000";
        // The units in the label column, plain, beside ruled year heads.
        let (n, _) = header(&format!(
            "<table><tr><td>(in millions)</td><td style=\"{r}\">2024</td><td style=\"{r}\">2023</td></tr>\
             <tr><td>Northfield Power</td><td>214</td><td>198</td></tr>\
             <tr><td>Lakeside Gas</td><td>11</td><td>12</td></tr></table>"
        ));
        assert_eq!(n, Some(1));
        // One head over the value column, the label cell left empty.
        let (n, _) = header(&format!(
            "<table><tr><td style=\"{r}\">&#160;</td><td style=\"{r}\"><b>Annual Output</b></td></tr>\
             <tr><td>North plant</td><td>1,240</td></tr><tr><td>South plant</td><td>615</td></tr></table>"
        ));
        assert_eq!(n, Some(1));
        // A contents page's `Page` over its numbers, then a bold article
        // with its page: the article is an entry, not a second header row.
        let (n, _) = header(
            "<table><tr><td></td><td><b>Page</b></td></tr>\
             <tr><td><b>ARTICLE I DEFINITIONS</b></td><td><b>1</b></td></tr>\
             <tr><td>Section 1.1 Definitions</td><td>1</td></tr>\
             <tr><td><b>ARTICLE II TERM</b></td><td><b>5</b></td></tr></table>",
        );
        assert_eq!(n, Some(0));
        // A signature ruled above the signer's name and title heads nothing.
        let (n, _) = header(&format!(
            "<table><tr><td></td><td style=\"{r}\">/s/ Jane Q. Signer</td></tr>\
             <tr><td>By:</td><td>Jane Q. Signer</td></tr>\
             <tr><td>Its:</td><td>President</td></tr></table>"
        ));
        assert_eq!(n, Some(0));
        // A plain label that is no caption is a row's, and the row is data;
        // a bold label alone in the label column is a band.
        for html in [
            format!(
                "<table><tr><td>Net income</td><td style=\"{r}\">221</td><td style=\"{r}\">204</td></tr>\
                 <tr><td>North</td><td>1</td><td>2</td></tr></table>"
            ),
            "<table><tr><td><b>Revenues</b></td><td></td></tr>\
             <tr><td>North</td><td>1</td></tr></table>"
                .to_string(),
        ] {
            assert_eq!(header(&html).0, Some(0), "{html}");
        }
    }

    #[test]
    fn one_head_over_every_value_column_beside_a_blank_corner_is_the_header() {
        let r = "border-bottom:1px solid";
        let (n, _) = header(&format!(
            "<table><tr><td></td><td colspan=\"2\"><b>Year Ended December 31,</b></td></tr>\
             <tr><td></td><td style=\"{r}\"><b>2024</b></td><td style=\"{r}\"><b>2023</b></td></tr>\
             <tr><td>Revenue</td><td>120</td><td>110</td></tr>\
             <tr><td>Costs</td><td>80</td><td>75</td></tr></table>"
        ));
        assert_eq!(n, Some(2));
        // A year set bold over a single column of values heads it.
        let (n, _) = header(
            "<table><tr><td></td><td><b>2024</b></td></tr>\
             <tr><td>Revenue</td><td>120</td></tr><tr><td>Costs</td><td>80</td></tr></table>",
        );
        assert_eq!(n, Some(1));
    }

    #[test]
    fn emphasis_or_a_rule_beside_a_label_is_not_a_header() {
        for html in [
            // A key-value table's bold value.
            "<table><tr><td>Borrower:</td><td><b>Acme Corp</b></td></tr>\
             <tr><td>Amount:</td><td>$100</td></tr></table>",
            // The figures underlined before a subtotal, with or without a
            // label beside them.
            "<table><tr><td>Cost of sales</td><td style=\"border-bottom:1px solid\">(60)</td>\
             <td style=\"border-bottom:1px solid\">(50)</td></tr>\
             <tr><td>Gross profit</td><td>40</td><td>40</td></tr></table>",
            "<table><tr><td></td><td style=\"border-bottom:1px solid\">(60)</td></tr>\
             <tr><td>Gross profit</td><td>40</td></tr></table>",
        ] {
            assert_eq!(header(html).0, Some(0), "{html}");
        }
    }

    #[test]
    fn a_note_mark_written_as_a_link_stands_apart() {
        let t = |html: &str| parse(html)[0].text.clone();
        assert_eq!(
            t(
                "<p>Provincial governments<a href=\"#fn01\" class=\"btn sd-tablefnref\" \
               aria-label=\"Table note 1\" role=\"button\">1</a> rose</p>"
            ),
            "Provincial governments 1 rose"
        );
        assert_eq!(
            t("<p>Revenue<a role=\"doc-noteref\" href=\"#n3\">3</a></p>"),
            "Revenue 3"
        );
        // A link that is no note's, or goes elsewhere, is read as written.
        assert_eq!(t("<p>Part<a href=\"#part2\">2</a></p>"), "Part2");
        assert_eq!(
            t("<p>Table<a href=\"https://example.org/fn\">5</a></p>"),
            "Table5"
        );
    }

    #[test]
    fn a_raised_note_mark_stands_apart_and_a_power_does_not() {
        let t = |html: &str| parse(html)[0].text.clone();
        assert_eq!(
            t("<p>Acrylonitrile<sup>a</sup> and Revenue<sup>1</sup></p>"),
            "Acrylonitrile a and Revenue 1"
        );
        assert_eq!(t("<p>Net income<sup>*</sup></p>"), "Net income *");
        assert_eq!(
            t("<p>10 m<sup>2</sup>, 10<sup>6</sup>, the 1<sup>st</sup> and 2<sup>e</sup></p>"),
            "10 m2, 106, the 1st and 2e"
        );
        // After a quantity or a bracket of words, a number is a note's; a
        // unit of length takes a power whatever its name's length.
        assert_eq!(
            t("<p>up to 26TB<sup>1</sup>, 11 lbf (49 N)<sup>5</sup>, 1000 PIES<sup>2</sup></p>"),
            "up to 26TB 1, 11 lbf (49 N) 5, 1000 PIES2"
        );
    }

    /// A table's cells, trimmed, and which of them continue the one above.
    fn grid_of(html: &str) -> (Vec<Vec<String>>, Vec<Vec<bool>>) {
        let els = parse(html);
        let t = els.iter().find(|e| e.cells.is_some()).expect("a table");
        let cells: Vec<Vec<String>> = t
            .cells
            .clone()
            .unwrap()
            .iter()
            .map(|r| r.iter().map(|c| c.trim().to_string()).collect())
            .collect();
        let cols = cells[0].len();
        let down = t
            .merged_down
            .clone()
            .unwrap_or(vec![false; cells.len() * cols]);
        let down = down.chunks(cols).map(<[bool]>::to_vec).collect();
        (cells, down)
    }

    #[test]
    fn a_row_with_no_cells_takes_up_a_row_of_a_span_over_it() {
        // A span of three rows over two rows with no cells: the span ends
        // with them, and the rows after keep their cells.
        let (cells, down) = grid_of(
            "<table><tr><th>A</th><th>B</th><th>C</th></tr>\
               <tr><td>a0</td><td>b0</td><td>c0</td></tr>\
               <tr><td rowspan=\"3\">x</td><td rowspan=\"3\">y</td><td rowspan=\"3\">z</td></tr>\
               <tr></tr><tr></tr>\
               <tr><td>r1</td><td>r2</td><td>r3</td></tr>\
               <tr><td>s1</td><td>s2</td><td>s3</td></tr>\
               <tr><td>t1</td><td>t2</td><td>t3</td></tr></table>",
        );
        let want = [
            ["A", "B", "C"],
            ["a0", "b0", "c0"],
            ["x", "y", "z"],
            ["r1", "r2", "r3"],
            ["s1", "s2", "s3"],
            ["t1", "t2", "t3"],
        ];
        assert_eq!(cells, want.map(|r| r.map(String::from).to_vec()).to_vec());
        assert!(down.iter().flatten().all(|d| !d), "no cell spans a row");
    }

    #[test]
    fn a_span_runs_on_past_a_row_with_no_cells_for_the_rows_it_has_left() {
        // Three rows from `x`: its own, the empty one, and the next.
        let (cells, down) = grid_of(
            "<table><tr><th>A</th><th>B</th></tr>\
               <tr><td rowspan=\"3\">x</td><td>1</td></tr>\
               <tr></tr>\
               <tr><td>2</td></tr>\
               <tr><td>p</td><td>3</td></tr></table>",
        );
        assert_eq!(
            cells,
            [["A", "B"], ["x", "1"], ["", "2"], ["p", "3"]]
                .map(|r| r.map(String::from).to_vec())
                .to_vec()
        );
        assert!(down[2][0] && !down[3][0], "the span ends after `2`'s row");
    }

    #[test]
    fn a_row_with_no_cells_and_no_span_over_it_changes_nothing() {
        let with = grid_of(
            "<table><tr><th>A</th><th>B</th></tr><tr></tr>\
               <tr><td rowspan=\"2\">x</td><td>1</td></tr>\
               <tr><td>2</td></tr><tr></tr>\
               <tr><td>p</td><td>3</td></tr><tr></tr></table>",
        );
        let without = grid_of(
            "<table><tr><th>A</th><th>B</th></tr>\
               <tr><td rowspan=\"2\">x</td><td>1</td></tr>\
               <tr><td>2</td></tr>\
               <tr><td>p</td><td>3</td></tr></table>",
        );
        assert_eq!(with, without);
        assert!(with.1[2][0], "the span over two rows with cells stands");
    }

    #[test]
    fn colspan_and_rowspan_become_merge_flags() {
        let els = parse(
            "<table>\
               <tr><td colspan=\"2\">Banner</td></tr>\
               <tr><td rowspan=\"2\">Left</td><td>A</td></tr>\
               <tr><td>B</td></tr>\
             </table>",
        );
        let t = &els[0];
        let cells = t.cells.as_ref().unwrap();
        assert_eq!(cells[0][0], "Banner");
        let ml = t.merged_left.as_ref().expect("colspan recorded");
        assert!(ml[1], "second column continues the banner");
        let md = t.merged_down.as_ref().expect("rowspan recorded");
        assert!(md[2 * 2], "row 3 col 0 continues the rowspan cell");
        // The rowspan displaces B into column 1, as a browser would.
        assert_eq!(cells[2][1], "B");
    }

    #[test]
    fn a_full_width_body_row_is_a_section_band() {
        let els = parse(
            "<table><tr><th>Item</th><th>Qty</th><th>Price</th></tr>\
               <tr><td colspan=\"3\">Food</td></tr>\
               <tr><td>Fish pie</td><td>2</td><td>14.50</td></tr>\
               <tr><th colspan=\"3\">Drinks</th></tr>\
               <tr><td>Lemonade</td><td></td><td>3.20</td></tr>\
               <tr><td colspan=\"3\">Thank you</td></tr>\
             </table>",
        );
        let t = &els[0];
        assert_eq!(t.header_rows, Some(1));
        // A row with a missing value is data; the last row labels nothing.
        assert_eq!(t.sub_headers, Some(vec![1, 3]));
    }

    #[test]
    fn a_th_band_in_the_body_is_a_band_not_a_header_row() {
        // `<th colspan scope=rowgroup>` at the top of `<tbody>`: the header
        // ends where `<thead>` does.
        let els = parse(
            "<table><thead><tr><th>Name</th><th>Ext.</th></tr></thead><tbody>\
               <tr><th colspan=\"2\" scope=\"rowgroup\">Finance</th></tr>\
               <tr><td>Ana Ruiz</td><td>214</td></tr>\
               <tr><th colspan=\"2\" scope=\"rowgroup\">Logistics</th></tr>\
               <tr><td>Bo Lind</td><td>220</td></tr>\
             </tbody></table>",
        );
        let t = &els[0];
        assert_eq!(t.header_rows, Some(1));
        assert_eq!(t.sub_headers, Some(vec![1, 3]));
    }

    #[test]
    fn a_list_set_in_a_table_is_rows_under_its_bold_heads() {
        // A subsidiaries' list: every row one cell across, each country
        // bold and underlined over its companies, a blank row between.
        let row = |t: &str, head: bool| {
            let style = if head {
                "font-weight:700;text-decoration:underline"
            } else {
                "font-weight:400"
            };
            format!("<tr><td colspan=\"3\"><font style=\"{style}\">{t}</font></td></tr>")
        };
        let blank = "<tr><td colspan=\"3\"></td></tr>";
        let html = format!(
            "<table><tr><td></td><td></td><td></td></tr>{}{}{}{blank}{}{}{blank}{}</table>",
            row("Switzerland", true),
            row("Alpine Holdings SA", false),
            row("Alpine Trading SA", false),
            row("Bermuda", true),
            row("Greenleaf, Ltd.", false),
            row("Closing note", false),
        );
        let t = &parse(&html)[0];
        // The countries, not the companies: rows set alike are siblings,
        // and each labels nothing.
        assert_eq!(t.sub_headers, Some(vec![1, 5]));
    }

    #[test]
    fn bands_set_alike_are_siblings_and_a_group_stands_over_its_sub_groups() {
        let band =
            |t: &str, style: &str| format!("<tr><td colspan=\"2\" style=\"{style}\">{t}</td></tr>");
        let data = |a: &str, b: &str| format!("<tr><td>{a}</td><td>{b}</td></tr>");
        let bold = "font-weight:bold";
        // `Power` bold over `Average (W)` and `Peak (W)` in plain: a group
        // over its sub-groups, each a band.
        let html = format!(
            "<table><tr><th>Item</th><th>Value</th></tr>{}{}{}{}{}{}</table>",
            band("Power", bold),
            band("Average (W)", ""),
            data("Idle", "4.1"),
            band("Peak (W)", ""),
            data("Write", "6.8"),
            data("Total", "10.9"),
        );
        assert_eq!(parse(&html)[0].sub_headers, Some(vec![1, 2, 4]));
        // Set alike, one straight over the other, the first labels nothing:
        // it is a row of its own.
        let html = format!(
            "<table><tr><th>Item</th><th>Value</th></tr>{}{}{}{}</table>",
            band("Company name", bold),
            band("Statement title", bold),
            data("Revenue", "12"),
            data("Total", "12"),
        );
        assert_eq!(parse(&html)[0].sub_headers, Some(vec![2]));
    }

    #[test]
    fn notes_under_a_tables_rows_are_no_bands() {
        let band = |t: &str| format!("<tr><td colspan=\"2\">{t}</td></tr>");
        let data = |a: &str, b: &str| format!("<tr><td>{a}</td><td>{b}</td></tr>");
        // One year's rows, their notes, then the next year's rows: the notes
        // mark the rows above them and label none under them.
        let html = format!(
            "<table><tr><th>Item</th><th>Value</th></tr>{}{}{}{}{}{}</table>",
            data("Balance at January 1", "(251)"),
            band("(1) Amounts reclassified included gains."),
            band("(2) Amounts reclassified included losses."),
            data("Balance at January 1", "(156)"),
            band("* Restated."),
            data("Total", "(407)"),
        );
        assert_eq!(parse(&html)[0].sub_headers, None);
        // A band over the rows stays one, whatever its text opens on.
        let html = format!(
            "<table><tr><th>Item</th><th>Value</th></tr>{}{}{}</table>",
            band("(a) Retail"),
            data("Stores", "12"),
            data("Total", "12"),
        );
        assert_eq!(parse(&html)[0].sub_headers, Some(vec![1]));
    }

    #[test]
    fn a_caption_reads_before_its_table() {
        let els = parse(
            "<table><caption>Price list, prices in EUR</caption>\
               <tr><th>Code</th><th>Price</th></tr><tr><td>PX-210</td><td>1,250.00</td></tr>\
             </table>",
        );
        assert_eq!(els[0].kind, "doco:Paragraph");
        assert_eq!(els[0].text, "Price list, prices in EUR");
        assert_eq!(els[1].kind, "doco:Table");
        let cells = els[1].cells.as_ref().unwrap();
        assert!(cells.iter().flatten().all(|c| !c.contains("Price list")));
    }

    #[test]
    fn nothing_claims_geometry() {
        let els = parse("<h1>T</h1><p>p</p>");
        assert!(els.iter().all(|e| e.bbox.is_none()));
        assert!(els.iter().all(|e| e.provenance == "html"));
    }

    #[test]
    fn malformed_markup_still_parses() {
        // Unclosed tags are what a spec-compliant parser is here for.
        let els = parse("<p>one<p>two<ul><li>a<li>b</ul>");
        assert!(els.len() >= 4, "got {:?}", kinds(&els));
    }

    #[test]
    fn a_nested_list_does_not_duplicate_its_parent_item() {
        let els = parse("<ul><li>outer<ul><li>inner</li></ul></li></ul>");
        let texts: Vec<&str> = els.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["outer", "inner"]);
    }

    #[test]
    fn a_list_in_an_item_is_one_deeper() {
        let els = parse(
            "<ul><li>Fruit<ol><li>Apples<ul><li>Seedless</li></ul></li><li>Pears</li></ol></li>\
             <li>Vegetables<table><tr><td><ul><li>In a cell</li></ul></td></tr></table></li></ul>",
        );
        let got: Vec<(&str, usize)> = els
            .iter()
            .filter(|e| e.kind == "doc:ListItem")
            .map(|e| (e.text.as_str(), e.depth))
            .collect();
        assert_eq!(
            got,
            [
                ("Fruit", 0),
                ("Apples", 1),
                ("Seedless", 2),
                ("Pears", 1),
                ("Vegetables", 0),
                // A list in a table's cell starts afresh.
                ("In a cell", 0)
            ]
        );
        // A list set straight in a list, as a browser shows it.
        let els = parse("<ul><li>Fruit</li><ul><li>Apples</li></ul><li>Vegetables</li></ul>");
        let got: Vec<usize> = els.iter().map(|e| e.depth).collect();
        assert_eq!(got, [0, 1, 0]);
    }

    #[test]
    fn a_nested_table_keeps_its_own_rows() {
        // A table that holds a table is laid out; the inner one is the grid,
        // and its rows are read once, by it.
        let els = parse(
            "<table><tr><th>Item</th></tr><tr><td>outer\
               <table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td>d</td></tr></table>\
             </td></tr></table>",
        );
        assert_eq!(
            kinds(&els),
            ["doco:Paragraph", "doco:Paragraph", "doco:Table"]
        );
        assert_eq!(els[2].cells.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn an_anchor_survives_whitespace_collapse() {
        // The newline and the run of spaces both collapse; the span has to
        // move with them.
        let e = parse("<p>See\n   <a href=\"https://sec.example/x\">the\n filing</a> now.</p>");
        let links = e[0].links.as_ref().expect("links");
        let (b, end) = links[0].span().unwrap();
        let anchor: String = e[0].text.chars().skip(b).take(end - b).collect();
        assert_eq!(e[0].text, "See the filing now.");
        assert_eq!(anchor, "the filing");
        assert_eq!(links[0].href(), "https://sec.example/x");
    }

    #[test]
    fn an_anchor_without_a_destination_is_not_a_link() {
        let e = parse("<p>See <a>the filing</a> now.</p>");
        assert!(e[0].links.is_none());
    }

    #[test]
    fn spans_arrive_ordered_and_disjoint() {
        // Nesting anchors is invalid, and html5ever repairs it by closing the
        // first — so this is two links, and the emitters need them in order
        // and not overlapping to splice in one pass.
        let e = parse(
            "<p><a href=\"https://outer.example\">a <a href=\"https://inner.example\">b</a></a></p>",
        );
        let links = e[0].links.as_ref().expect("links");
        let mut end = 0;
        for l in links {
            let (b, e) = l.span().expect("span");
            assert!(b >= end, "{links:?}");
            end = e;
        }
    }

    #[test]
    fn a_form_around_the_page_is_read_and_its_controls_are_not() {
        // ASP.NET and older pages wrap the whole body in one form.
        let els = parse(
            "<body><form action=\"/x\"><p>The story.</p><input name=\"q\">\
             <button>Search</button><select><option>One</option></select>\
             <textarea>draft</textarea></form></body>",
        );
        assert_eq!(texts(&els), vec!["The story."]);
    }

    #[test]
    fn undrawn_text_is_left_out() {
        let els = parse(
            "<div style=\"display: none; max-height:0\">Preheader</div>\
             <p>Read <a href=\"/a\">the report<span class=\"sr-only\">(opens in a new window)</span></a> now.</p>\
             <p hidden>Gone</p><p style=\"VISIBILITY:hidden\">Gone too</p>\
             <p hidden=\"until-found\">Folded</p><p aria-hidden=\"true\">Drawn</p>",
        );
        assert_eq!(texts(&els), vec!["Read the report now.", "Folded", "Drawn"]);
        assert_eq!(els[0].links.as_ref().unwrap()[0].span(), Some((5, 15)));
    }

    #[test]
    fn a_page_with_a_main_is_read_for_it_alone() {
        let els = parse(
            "<body><header><p>Site name</p></header><div>Menu</div>\
             <main><h1>Story</h1><p>Body.</p></main><footer><p>Copyright</p></footer></body>",
        );
        assert_eq!(texts(&els), vec!["Story", "Body."]);
        // A main with no text in it was marked wrongly; the page is read whole.
        let els = parse("<body><main> </main><p>Everything</p></body>");
        assert_eq!(texts(&els), vec!["Everything"]);
        let els = parse("<body><div>Nav</div><div role=\"main\"><p>Here</p></div></body>");
        assert_eq!(texts(&els), vec!["Here"]);
    }

    #[test]
    fn a_page_sidebar_is_furniture_and_a_factbox_is_not() {
        let els = parse(
            "<main><article><p>Story.</p><aside><p>Factbox.</p></aside></article>\
             <aside><p>Other stories</p></aside></main>",
        );
        assert_eq!(texts(&els), vec!["Story.", "Factbox."]);
    }

    #[test]
    fn landmark_roles_drop_navigation_and_dialogs_but_keep_a_mail_footer() {
        // Mail templates mark their visible footer, with the sender's address,
        // as contentinfo.
        let els = parse(
            "<div role=\"navigation\">Home</div><div role=\"dialog\">Accept cookies</div>\
             <dialog open>Modal</dialog><p>Text.</p>\
             <div role=\"contentinfo\"><p>Acme Ltd, 1 High St</p></div>",
        );
        assert_eq!(texts(&els), vec!["Text.", "Acme Ltd, 1 High St"]);
    }

    #[test]
    fn windows_1252_read_as_latin_1_is_repaired() {
        let els = parse("<p>l\u{92}art \u{93}cit\u{e9}\u{94} \u{81}</p>");
        assert_eq!(els[0].text, "l\u{2019}art \u{201c}cit\u{e9}\u{201d} \u{81}");
    }

    #[test]
    fn bytes_decode_by_mark_then_utf8_then_the_declared_charset() {
        let latin = b"<meta charset=\"iso-8859-1\"><p>l\x92\xe9t\xe9</p>";
        assert_eq!(
            decode(latin),
            "<meta charset=\"iso-8859-1\"><p>l\u{2019}\u{e9}t\u{e9}</p>"
        );
        // Re-saved as UTF-8 under its old declaration: the bytes win.
        let resaved = "<meta http-equiv=\"Content-Type\" content=\"text/html; charset=iso-8859-1\"><p>été</p>";
        assert_eq!(decode(resaved.as_bytes()), resaved);
        assert_eq!(decode(b"\xef\xbb\xbf<p>x</p>"), "<p>x</p>");
        // No declaration and not UTF-8: Windows-1252.
        assert_eq!(decode(b"<p>\x93q\x94</p>"), "<p>\u{201c}q\u{201d}</p>");
    }
}
