//! What a batch counts a document to take before reading it: the memory
//! each document is admitted at ([`convert`](super::convert)'s
//! `job_need`). Read from the file in memory that does not grow with what
//! the document makes of it, and only so far as it can change the count:
//! the estimate is made before the document has any room.
//!
//! A document is counted by its file's bytes, then by what it holds where
//! that counts more: a zip container's parts as they inflate, an image's
//! pixels, the elements and cells a text or markup file and an office
//! package's XML or an e-mail's body make (each costs its output a fixed
//! amount however short its text: a CSV cell of one digit, a paragraph of
//! one letter), and an e-mail's files where its attachments are converted
//! with it.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use fluree_doc_model::budget::{Output, CELL_BYTES};

use super::common;
use fluree_doc_read::Kind;

/// What a batch counts a document to take at the least, whatever its
/// content: the process's own memory and a reader's first allocations.
/// Measured on 865 files (opendataloader, tough, private business
/// documents and PDFs, LibreOffice's DOCX, generated tables), a document
/// peaked at 9 MB at the least, and all but nine under 128 MiB.
pub(crate) const ESTIMATE_BASE: u64 = 128 << 20;

/// What a batch counts a document to take for each byte of its file, past
/// [`ESTIMATE_BASE`]. The most measured was 110: a generated HTML table of
/// 8 MB peaked at 969 MB as DoCO. Real PDFs peaked at 32 at the most
/// (`erp-2023.pdf`, 12 MB, 525 MB). A file of short elements or cells
/// takes more, and is counted by them ([`Content::nodes`]).
pub(crate) const ESTIMATE_PER_FILE_BYTE: u64 = 128;

/// What a batch counts a zip container to take for each byte its parts
/// inflate to, past [`ESTIMATE_BASE`]: their XML, not the file, is what a
/// reader holds. The most measured was 38, a generated DOCX table of 9.4
/// MB of XML in a 0.5 MB file, which peaked at 483 MB as DoCO; by its
/// file's bytes, it was 1,165 for paragraphs.
pub(crate) const ESTIMATE_PER_UNZIPPED_BYTE: u64 = 48;

/// What a batch counts an image to take for each pixel, decoded: four
/// bytes, and as many again for a copy turned, scaled or binarised.
pub(crate) const ESTIMATE_PER_PIXEL: u64 = 8;

/// What a document's content is counted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Look {
    /// The output it is converted to, which sets what each element and
    /// cell costs ([`Output::element_bytes`]).
    pub output: Output,
    /// Whether the files an e-mail carries are converted with it
    /// (`--parse-attachments`).
    pub attachments: bool,
    /// What a document is counted at the most, its whole budget: a count
    /// that could only come to more is not made.
    pub most: u64,
}

/// A document's content, as far as a look at its file tells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Content {
    /// The bytes a zip container's parts (DOCX, XLSX, PPTX, ODF) say they
    /// inflate to; 0 for any other file.
    pub unzipped: u64,
    /// The pixels of an image, by its header.
    pub pixels: u64,
    /// What the elements and cells it makes cost its output, by its own
    /// count of them ([`nodes_cost`]): a text or markup file's lines, cells
    /// and tags, an office package's paragraphs and cells, an e-mail's
    /// body's lines or tags. 0 where not counted.
    pub nodes: u64,
    /// The most one file an e-mail carries is counted to take ([`need`]),
    /// where its attachments are converted with it: one at a time, while
    /// the message is held.
    pub carried: u64,
    /// A zip container whose parts cannot be counted from its directory (a
    /// ZIP64 archive, or a directory that does not read), or a media asset
    /// (`.axf`), whose segments may each copy one object they share, so
    /// that a small file reads to its whole budget. Counted at the whole
    /// budget.
    pub unknown: bool,
}

/// What a document of `input` bytes and content `content` is counted to
/// take past [`ESTIMATE_BASE`]: the most of its file's, its parts' and its
/// elements' counts, its pixels decoded, and the largest file it carries.
/// `None` where it is not known ([`Content::unknown`]).
pub(crate) fn need(input: u64, content: &Content) -> Option<u64> {
    if content.unknown {
        return None;
    }
    let held = input
        .saturating_mul(ESTIMATE_PER_FILE_BYTE)
        .max(content.unzipped.saturating_mul(ESTIMATE_PER_UNZIPPED_BYTE))
        .max(content.nodes);
    let pixels = content
        .pixels
        .min(fluree_doc_image::MAX_PIXELS)
        .saturating_mul(ESTIMATE_PER_PIXEL);
    Some(held.saturating_add(pixels).saturating_add(content.carried))
}

/// The bytes of an image's start its header is looked for in: a JPEG's
/// size comes after its EXIF block, at most 64 KiB.
const HEADER_BYTES: u64 = 256 << 10;

/// What `path` holds, by its first bytes, then by a pass over what it
/// holds where that may count more than its bytes. A file that does not
/// open is counted by its bytes: it fails on its own when it is read.
pub(crate) fn content_of(path: &Path, look: &Look) -> Content {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Content::default();
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return Content::default();
    };
    let mut head = Vec::new();
    if (&mut file)
        .take(HEADER_BYTES)
        .read_to_end(&mut head)
        .is_err()
    {
        return Content::default();
    }
    if is_media_asset(path, &head) {
        return Content {
            unknown: true,
            ..Content::default()
        };
    }
    let kind = common::input_kind(path, &head);
    look_at(&mut file, len, &head, kind, look)
}

/// Whether the file at `path`, opening with `head`, is a media asset: named
/// one, or written as one whatever its name, as `convert` routes it
/// ([`fluree_doc_read::route`]).
fn is_media_asset(path: &Path, head: &[u8]) -> bool {
    fluree_doc_read::Hint::named(path).names_an_asset() || fluree_doc_read::holds_an_asset(head)
}

/// [`content_of`] for `src`, of `len` bytes, which opens with `head` and
/// is read as `kind`.
fn look_at(
    src: &mut (impl Read + Seek),
    len: u64,
    head: &[u8],
    kind: Kind,
    look: &Look,
) -> Content {
    let mut content = Content::default();
    // Counted by its bytes at the whole budget, nothing in it counts more.
    if len.saturating_mul(ESTIMATE_PER_FILE_BYTE) >= look.most {
        return content;
    }
    if head.starts_with(b"PK\x03\x04") {
        let Some(unzipped) = unzipped(src) else {
            content.unknown = true;
            return content;
        };
        content.unzipped = unzipped;
        if unzipped.saturating_mul(ESTIMATE_PER_UNZIPPED_BYTE) < look.most {
            content.nodes = package_nodes(src).map_or(0, |(elements, cells)| {
                nodes_cost(look.output, kind, elements, cells)
            });
        }
        return content;
    }
    match kind {
        Kind::Image => {
            if let Ok(h) = fluree_doc_image::header(head) {
                content.pixels = u64::from(h.width) * u64::from(h.height);
            }
        }
        Kind::Text | Kind::Markdown | Kind::Csv | Kind::Html | Kind::Transcript => {
            content.nodes = text_nodes(src, kind).map_or(0, |(elements, cells, rows)| {
                nodes_cost(look.output, kind, elements, cells)
                    .saturating_add(rows.saturating_mul(look.output.csv_row_bytes()))
            });
        }
        Kind::Mhtml => {
            let Some(bytes) = whole(src, len) else {
                return content;
            };
            let mut tags = Tags::default();
            fluree_doc_email::mhtml::for_each_page(&bytes, &mut |html| tags.read(html));
            content.nodes = nodes_cost(look.output, kind, tags.elements, tags.cells);
        }
        Kind::Email => {
            let Some(bytes) = whole(src, len) else {
                return content;
            };
            content.nodes = body_nodes(&bytes).map_or(0, |(elements, cells)| {
                nodes_cost(look.output, kind, elements, cells)
            });
            if look.attachments {
                content.carried = carried(&bytes, look).unwrap_or(0);
            }
        }
        _ => {}
    }
    content
}

/// What `elements` elements and `cells` table cells of a `kind` file cost
/// `output`, as a document's budget charges them, their text aside: an
/// element at [`Output::element_bytes`], a cell at its cost and its slot's
/// ([`CELL_BYTES`]), a CSV record's at [`Output::csv_cell_bytes`]. These
/// were measured as the most one takes in each output, so a file of a million one-letter paragraphs is
/// counted at what its paragraphs take, not its bytes.
fn nodes_cost(output: Output, kind: Kind, elements: u64, cells: u64) -> u64 {
    let cell = if kind == Kind::Csv {
        output.csv_cell_bytes()
    } else {
        output.text_cell_bytes()
    };
    elements
        .saturating_mul(output.element_bytes())
        .saturating_add(cells.saturating_mul(cell.saturating_add(CELL_BYTES)))
}

/// The elements and table cells a text or markup file of `kind` makes at
/// the most, and a delimited file's records, counted in one pass over
/// `src`, `(elements, cells, records)`: a
/// paragraph or a line, by its lines that hold anything; a delimited
/// file's cells, by the separators of each record that holds anything
/// ([`Records`]); a Markdown table's,
/// by its pipes; an HTML page's, by its start tags, a `<td>` or `<th>` a
/// cell and any other an element. Each counts at least what its reader
/// makes: a line is one element at the most, a start tag one node.
fn text_nodes(src: &mut (impl Read + Seek), kind: Kind) -> Option<(u64, u64, u64)> {
    src.seek(SeekFrom::Start(0)).ok()?;
    let mut lines = Lines::default();
    let mut tags = Tags::default();
    let mut records = Records::default();
    let mut cells = 0u64;
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        for &b in &buf[..n] {
            match kind {
                Kind::Html => tags.feed(b, html_node),
                Kind::Csv => records.feed(b),
                _ => {
                    lines.feed(b);
                    if kind == Kind::Markdown && b == b'|' {
                        cells += 1;
                    }
                }
            }
        }
    }
    Some(match kind {
        Kind::Html => (tags.elements, tags.cells, 0),
        Kind::Csv => {
            let cells = records.end();
            (0, cells, records.rows)
        }
        _ => (lines.end(), cells, 0),
    })
}

/// Lines that hold anything, counted a byte at a time. A line ends at LF,
/// CR LF or a CR alone, as the readers split them: the classic Mac OS ends
/// a line with CR, and a file of them is as many lines as a file of LF.
#[derive(Default)]
struct Lines {
    count: u64,
    filled: bool,
}

impl Lines {
    fn feed(&mut self, b: u8) {
        match b {
            // CR LF closes the line at CR, then a blank one at LF.
            b'\n' | b'\r' => {
                self.count += u64::from(self.filled);
                self.filled = false;
            }
            b' ' | b'\t' => {}
            _ => self.filled = true,
        }
    }

    /// The lines counted, the last one too.
    fn end(&self) -> u64 {
        self.count + u64::from(self.filled)
    }
}

/// A delimited file's cells, counted a byte at a time: each record's
/// separators and one more, where the record holds anything past them. A
/// record of separators alone (`,,,`) is a blank one, which makes nothing.
/// A record ends where a line does ([`Lines`]). Quotes are not followed: a
/// separator or a line's end inside a quoted field counts as one, which
/// only counts more.
#[derive(Default)]
struct Records {
    cells: u64,
    /// The records that hold anything, each a row ([`Output::csv_row_bytes`]).
    rows: u64,
    /// The current record's separators, and whether it holds anything else.
    separators: u64,
    filled: bool,
}

impl Records {
    fn feed(&mut self, b: u8) {
        match b {
            b'\n' | b'\r' => self.close(),
            b',' | b';' | b'\t' | b'|' => self.separators += 1,
            b' ' => {}
            _ => self.filled = true,
        }
    }

    fn close(&mut self) {
        if self.filled {
            self.cells = self.cells.saturating_add(self.separators + 1);
            self.rows = self.rows.saturating_add(1);
        }
        self.separators = 0;
        self.filled = false;
    }

    /// The cells counted, the last record's too.
    fn end(&mut self) -> u64 {
        self.close();
        self.cells
    }
}

/// What a start tag's name makes: an element, a table cell, or nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Node {
    Element,
    Cell,
}

/// An HTML start tag: a `<td>` or `<th>` a cell, any other an element.
fn html_node(name: &[u8]) -> Option<Node> {
    Some(if matches!(name, b"td" | b"th") {
        Node::Cell
    } else {
        Node::Element
    })
}

/// An office package's start tag, by its local name, as the readers match
/// them whatever the prefix a writer chose: a paragraph or a heading
/// (`w:p` in Word, `a:p` in PowerPoint, `text:p` and `text:h` in
/// OpenDocument) an element; a table cell (`w:tc`, `a:tc`,
/// `table:table-cell`) or a sheet's cell (`c`, or `x:c` as some writers
/// prefix SpreadsheetML) a cell. An OpenDocument cell repeated by
/// `table:number-columns-repeated` counts once.
fn package_node(name: &[u8]) -> Option<Node> {
    match name {
        b"p" | b"h" => Some(Node::Element),
        b"tc" | b"table-cell" | b"c" => Some(Node::Cell),
        _ => None,
    }
}

/// The longest local name [`Tags`] tells apart: `table-cell`'s and HTML's
/// are shorter.
const TAG_NAME: usize = 16;

/// Start tags counted a byte at a time, by their local names (a prefix,
/// up to its colon, is dropped), lowercased.
#[derive(Default)]
struct Tags {
    elements: u64,
    cells: u64,
    /// After `<`, and then in the name.
    open: bool,
    name: [u8; TAG_NAME],
    /// The name's length so far, past [`TAG_NAME`] for a longer one.
    len: usize,
}

impl Tags {
    /// Count a whole HTML page's ([`html_node`]).
    fn read(&mut self, html: &str) {
        html.bytes().for_each(|b| self.feed(b, html_node));
    }

    fn feed(&mut self, b: u8, node: fn(&[u8]) -> Option<Node>) {
        if self.open {
            // A prefix ends: the local name starts after it.
            if b == b':' && self.len > 0 {
                self.len = 0;
                return;
            }
            if b.is_ascii_alphanumeric() || (self.len > 0 && matches!(b, b'-' | b'_' | b'.')) {
                if self.len < TAG_NAME {
                    self.name[self.len] = b.to_ascii_lowercase();
                }
                self.len += 1;
                return;
            }
            // A start tag's name begins with a letter: `</p>`, `<!--` and
            // `<?xml` are none.
            if self.len > 0 && self.name[0].is_ascii_alphabetic() && self.len <= TAG_NAME {
                match node(&self.name[..self.len]) {
                    Some(Node::Element) => self.elements += 1,
                    Some(Node::Cell) => self.cells += 1,
                    None => {}
                }
            }
            self.open = false;
            self.len = 0;
        }
        if b == b'<' {
            self.open = true;
        }
    }
}

/// The paragraphs and cells an office package's XML parts hold, `(elements,
/// cells)`, each part inflated a buffer at a time ([`package_node`]). `None`
/// where the archive does not read.
fn package_nodes(src: &mut (impl Read + Seek)) -> Option<(u64, u64)> {
    src.seek(SeekFrom::Start(0)).ok()?;
    let mut archive = zip::ZipArchive::new(src).ok()?;
    let mut tags = Tags::default();
    let mut buf = vec![0u8; 64 << 10];
    for i in 0..archive.len() {
        let Ok(part) = archive.by_index(i) else {
            continue;
        };
        if !part.name().is_ok_and(|n| n.ends_with(".xml")) {
            continue;
        }
        // No more than the part says it inflates to: the count the
        // directory gave.
        let size = part.size();
        let mut part = part.take(size);
        loop {
            let n = match part.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for &b in &buf[..n] {
                tags.feed(b, package_node);
            }
        }
        // A name cut at a part's end is not the next part's.
        tags.open = false;
        tags.len = 0;
    }
    Some((tags.elements, tags.cells))
}

/// The `len` bytes of `src`, read whole: an e-mail or a web archive is
/// looked at decoded. The look holds the message, its body and its files decoded, bytes
/// [`ESTIMATE_PER_FILE_BYTE`] times fewer than the whole budget at the
/// most.
fn whole(src: &mut (impl Read + Seek), len: u64) -> Option<Vec<u8>> {
    src.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = Vec::with_capacity(usize::try_from(len).ok()?);
    src.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The elements and cells an e-mail's own body makes, `(elements, cells)`,
/// counted as a file of its kind is ([`text_nodes`]): its plain text by its
/// lines, its HTML by its start tags, its rich text by its paragraphs' and
/// its cells' ends. Its bytes alone count a body sent
/// base64 or quoted-printable, or a dense HTML table, short. `None` where
/// it is not a message or has no body.
fn body_nodes(bytes: &[u8]) -> Option<(u64, u64)> {
    match fluree_doc_email::body_of(bytes).ok()? {
        fluree_doc_email::Body::Plain(text) => {
            let mut lines = Lines::default();
            text.bytes().for_each(|b| lines.feed(b));
            // The message's header, an element of its own.
            Some((lines.end() + 1, 0))
        }
        fluree_doc_email::Body::Html(html) => {
            let mut tags = Tags::default();
            tags.read(&html);
            Some((tags.elements + 1, tags.cells))
        }
        fluree_doc_email::Body::Rtf(rtf) => {
            // The words that end one: `\par` counts `\pard` too, never too few.
            let words = |w: &[u8]| rtf.windows(w.len()).filter(|s| *s == w).count() as u64;
            Some((words(b"\\par") + 2, words(b"\\cell")))
        }
        fluree_doc_email::Body::None => None,
    }
}

/// The most one file an e-mail carries is counted to take, each by its
/// own content ([`need`]), down through attached messages within the
/// bounds `--parse-attachments` follows them by
/// (`fluree_doc_email::parse_attachments_of`): converted one at a time,
/// the largest is what the message is counted to hold beside its own.
/// `None` where it is not a message.
fn carried(bytes: &[u8], look: &Look) -> Option<u64> {
    // A file it carries is converted as a document of its own: its own
    // files are followed here, not by its conversion.
    let inner = Look {
        attachments: false,
        ..*look
    };
    let (children, _) = fluree_doc_email::parse_attachments_of(
        bytes,
        &fluree_doc_email::AttachmentLimits::default(),
        &mut |f: &fluree_doc_email::AttachedFile, _| {
            let len = f.bytes.len() as u64;
            let head = &f.bytes[..f.bytes.len().min(HEADER_BYTES as usize)];
            let name = Path::new(f.info.filename.as_deref().unwrap_or(""));
            let kind = common::input_kind(name, head);
            let content = look_at(&mut std::io::Cursor::new(&f.bytes), len, head, kind, &inner);
            Some(Ok(need(len, &content).unwrap_or(look.most)))
        },
    )
    .ok()?;
    Some(
        children
            .iter()
            .filter_map(|c| match &c.outcome {
                fluree_doc_email::Outcome::Read(n) => Some(*n),
                _ => None,
            })
            .max()
            .unwrap_or(0),
    )
}

/// The bytes a zip archive's entries say they inflate to, read from its
/// central directory one entry at a time. `None` for an archive it does not
/// count: ZIP64, or not read.
fn unzipped(file: &mut (impl Read + Seek)) -> Option<u64> {
    // The end of central directory record: 22 bytes, then a comment of at
    // most 64 KiB.
    let len = file.seek(SeekFrom::End(0)).ok()?;
    let tail_len = len.min(22 + 0xFFFF);
    file.seek(SeekFrom::Start(len - tail_len)).ok()?;
    let mut tail = vec![0; usize::try_from(tail_len).ok()?];
    file.read_exact(&mut tail).ok()?;
    let at = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&i| tail[i..].starts_with(b"PK\x05\x06"))?;
    let eocd = &tail[at..];
    let u16_at = |b: &[u8], i: usize| u64::from(u16::from_le_bytes([b[i], b[i + 1]]));
    let u32_at =
        |b: &[u8], i: usize| u64::from(u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]));
    let entries = u16_at(eocd, 10);
    let offset = u32_at(eocd, 16);
    // ZIP64 marks its counts and offsets with all ones.
    if entries == 0xFFFF || offset == 0xFFFF_FFFF {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut dir = std::io::BufReader::new(file);
    let mut total = 0u64;
    let mut record = [0u8; 46];
    for _ in 0..entries {
        dir.read_exact(&mut record).ok()?;
        if !record.starts_with(b"PK\x01\x02") {
            return None;
        }
        let size = u32_at(&record, 24);
        if size == 0xFFFF_FFFF {
            return None;
        }
        total = total.saturating_add(size);
        let skip = u16_at(&record, 28) + u16_at(&record, 30) + u16_at(&record, 32);
        std::io::copy(&mut (&mut dir).take(skip), &mut std::io::sink()).ok()?;
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluree_doc_model::budget::{CSV_ROW_BYTES, ELEMENT_BYTES};
    use std::io::Write;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("fdoc-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    /// A look for `output`, attachments not converted, at 3.75 GiB.
    fn look(output: Output) -> Look {
        Look {
            output,
            attachments: false,
            most: 15 << 28,
        }
    }

    fn zip_of(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in parts {
            z.start_file(*name, deflated).unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn a_zip_container_is_counted_at_what_its_parts_inflate_to() {
        let path = scratch("parts.docx");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        z.start_file("word/document.xml", deflated).unwrap();
        z.write_all(&vec![b'a'; 3_000_000]).unwrap();
        z.start_file("word/styles.xml", deflated).unwrap();
        z.write_all(&vec![b'b'; 500_000]).unwrap();
        z.set_comment("a comment the end record is found past")
            .unwrap();
        z.finish().unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() < 100_000);
        let content = content_of(&path, &look(Output::Doco));
        assert_eq!(content.unzipped, 3_500_000);
        // Letters, no paragraph.
        assert_eq!(content.nodes, 0);
    }

    #[test]
    fn a_zip_whose_directory_does_not_read_is_not_counted() {
        let path = scratch("cut.xlsx");
        let bytes = zip_of(&[("a.xml", b"<a/>")]);
        // The directory's first record broken: its signature lost.
        let dir = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        let mut broken = bytes.clone();
        broken[dir] = b'X';
        std::fs::write(&path, &broken).unwrap();
        assert!(content_of(&path, &look(Output::Doco)).unknown);
        // Cut before its end record: none found.
        std::fs::write(&path, &bytes[..bytes.len() - 10]).unwrap();
        assert!(content_of(&path, &look(Output::Doco)).unknown);
    }

    // A media asset whose segments share one caption copies it once each:
    // its bytes say nothing of what it reads to, so it is counted at its
    // whole budget, by its name or by its content under another.
    #[test]
    fn a_media_asset_is_counted_at_its_whole_budget() {
        let asset = "<AXFRoot><MAObject mdclass='PROGRAM'><GUID>a</GUID>\
                     </MAObject></AXFRoot>";
        for name in ["asset.axf", "asset.xml"] {
            let path = scratch(name);
            std::fs::write(&path, asset).unwrap();
            assert!(content_of(&path, &look(Output::Doco)).unknown, "{name}");
        }
        // A record of another kind is counted as stored.
        let path = scratch("record.xml");
        std::fs::write(&path, "<record><title>T</title></record>").unwrap();
        assert!(!content_of(&path, &look(Output::Doco)).unknown);
    }

    #[test]
    fn an_image_is_counted_at_its_pixels_and_anything_else_as_stored() {
        let path = scratch("wide.png");
        let mut png = std::io::Cursor::new(Vec::new());
        image::GrayImage::new(3000, 2)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, png.into_inner()).unwrap();
        assert_eq!(content_of(&path, &look(Output::Doco)).pixels, 6000);
        let pdf = scratch("a.pdf");
        std::fs::write(&pdf, b"%PDF-1.7\n%%EOF\n").unwrap();
        assert_eq!(content_of(&pdf, &look(Output::Doco)), Content::default());
        assert_eq!(
            content_of(&scratch("missing.html"), &look(Output::Doco)),
            Content::default()
        );
    }

    #[test]
    fn short_cells_and_paragraphs_are_counted_at_what_each_costs_its_output() {
        // 1,000 records of twenty one-digit cells: 2 bytes a cell.
        let csv = scratch("dense.csv");
        std::fs::write(&csv, format!("{}\n", ["1"; 20].join(",")).repeat(1000)).unwrap();
        let cells = 20 * 1000;
        assert_eq!(
            content_of(&csv, &look(Output::Doco)).nodes,
            cells * (Output::Doco.csv_cell_bytes() + CELL_BYTES) + 1000 * CSV_ROW_BYTES
        );
        assert_eq!(
            content_of(&csv, &look(Output::Flat)).nodes,
            cells * (Output::Flat.csv_cell_bytes() + CELL_BYTES)
        );
        // As the text, each record a row of the projection too.
        assert_eq!(
            content_of(&csv, &look(Output::Text)).nodes,
            cells * (Output::Text.csv_cell_bytes() + CELL_BYTES) + 1000 * CSV_ROW_BYTES
        );
        // As DoCO, more than its bytes count: 384 B a cell of 2 bytes, not
        // 256 B.
        let len = std::fs::metadata(&csv).unwrap().len();
        let content = content_of(&csv, &look(Output::Doco));
        assert!(need(len, &content).unwrap() > len * ESTIMATE_PER_FILE_BYTE);
        // Records of separators alone are blank, and make nothing.
        let blank = scratch("blank.csv");
        std::fs::write(&blank, ",,,,\n".repeat(1000) + "1,,2\n").unwrap();
        assert_eq!(
            content_of(&blank, &look(Output::Doco)).nodes,
            3 * (Output::Doco.csv_cell_bytes() + CELL_BYTES) + CSV_ROW_BYTES
        );
        // Paragraphs of one letter, blank lines between them not counted.
        let text = scratch("short.txt");
        std::fs::write(&text, "a\n\n".repeat(500)).unwrap();
        assert_eq!(
            content_of(&text, &look(Output::Flat)).nodes,
            500 * ELEMENT_BYTES
        );
        // HTML that leaves out `</td>`: each `<td>` a cell, each other
        // start tag an element; closing tags, comments and the doctype
        // none.
        let html = scratch("open.html");
        let rows = "<tr><td>1<td>2<TD>3\n".repeat(100);
        std::fs::write(
            &html,
            format!("<!DOCTYPE html><!-- x --><table>{rows}</table></html>"),
        )
        .unwrap();
        assert_eq!(
            content_of(&html, &look(Output::Doco)).nodes,
            101 * ELEMENT_BYTES + 300 * (Output::Doco.text_cell_bytes() + CELL_BYTES)
        );
    }

    #[test]
    fn an_office_package_is_counted_by_its_paragraphs_and_cells() {
        // A sheet's cells, a document's paragraphs and table cells: names
        // that only start the same (`w:pPr`, `cols`) are not counted.
        let sheet = format!(
            "<worksheet><cols><col/></cols><sheetData>{}</sheetData></worksheet>",
            "<row><c r=\"A1\"><v>1</v></c><c><v>2</v></c></row>".repeat(50)
        );
        let doc = format!(
            "<w:document><w:body>{}<w:tbl><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>",
            "<w:p><w:pPr/><w:r><w:t>a</w:t></w:r></w:p>".repeat(30)
        );
        let path = scratch("cells.xlsx");
        std::fs::write(
            &path,
            zip_of(&[
                ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
                ("word/document.xml", doc.as_bytes()),
                ("docProps/thumbnail.jpeg", b"<w:p><w:p>"),
            ]),
        )
        .unwrap();
        let content = content_of(&path, &look(Output::Doco));
        assert_eq!(
            content.nodes,
            31 * ELEMENT_BYTES + 101 * (Output::Doco.text_cell_bytes() + CELL_BYTES)
        );
    }

    #[test]
    fn an_email_is_counted_with_the_largest_file_it_carries() {
        // A message of a few kilobytes carrying a DOCX whose parts inflate
        // to 2 MB of paragraphs, and a small text file.
        let docx = zip_of(&[(
            "word/document.xml",
            "<w:p><w:r><w:t>a</w:t></w:r></w:p>"
                .repeat(60_000)
                .as_bytes(),
        )]);
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&docx);
        let mail = format!(
            "From: Alex Sample <alex@example.com>\r\nTo: Sam Example <sam@example.com>\r\n\
             Subject: report\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nSee attached.\r\n\
             --b\r\nContent-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document\r\n\
             Content-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=\"report.docx\"\r\n\r\n{b64}\r\n\
             --b\r\nContent-Type: text/plain\r\n\
             Content-Disposition: attachment; filename=\"notes.txt\"\r\n\r\nLedger notes\r\n\
             --b--\r\n"
        );
        let path = scratch("report.eml");
        std::fs::write(&path, &mail).unwrap();
        let docx_content = Content {
            unzipped: 2_040_000,
            nodes: 60_000 * ELEMENT_BYTES,
            ..Content::default()
        };
        let docx_need = need(docx.len() as u64, &docx_content).unwrap();
        let attached = Look {
            attachments: true,
            ..look(Output::Doco)
        };
        assert_eq!(content_of(&path, &attached).carried, docx_need);
        // Far more than the message's own bytes count.
        assert!(docx_need > mail.len() as u64 * ESTIMATE_PER_FILE_BYTE * 10);
        // Attachments not converted: the message alone.
        assert_eq!(content_of(&path, &look(Output::Doco)).carried, 0);
    }

    #[test]
    fn a_line_or_record_ends_at_a_carriage_return_alone() {
        // The classic Mac OS's line ends: as many lines as LF makes.
        let lf = scratch("lf.txt");
        let cr = scratch("cr.txt");
        let crlf = scratch("crlf.txt");
        std::fs::write(&lf, "a\n".repeat(500)).unwrap();
        std::fs::write(&cr, "a\r".repeat(500)).unwrap();
        std::fs::write(&crlf, "a\r\n".repeat(500)).unwrap();
        let counted = |p: &Path| content_of(p, &look(Output::Flat)).nodes;
        assert_eq!(counted(&lf), 500 * ELEMENT_BYTES);
        assert_eq!(counted(&cr), counted(&lf));
        assert_eq!(counted(&crlf), counted(&lf));
        // A delimited file's records likewise.
        let csv = scratch("cr.csv");
        std::fs::write(&csv, "1,2\r".repeat(500)).unwrap();
        assert_eq!(
            content_of(&csv, &look(Output::Doco)).nodes,
            1000 * (Output::Doco.csv_cell_bytes() + CELL_BYTES) + 500 * CSV_ROW_BYTES
        );
    }

    #[test]
    fn an_email_is_counted_by_what_its_body_makes() {
        use base64::Engine;
        // An HTML table of 2,000 one-digit cells, sent base64: its bytes
        // show no tag.
        let table = format!("<table>{}</table>", "<tr><td>1<td>2</tr>".repeat(1000));
        let b64 = base64::engine::general_purpose::STANDARD.encode(&table);
        let mail = format!(
            "From: Alex Sample <alex@example.com>\r\nSubject: figures\r\n\
             MIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{b64}\r\n"
        );
        let path = scratch("figures.eml");
        std::fs::write(&path, &mail).unwrap();
        assert_eq!(
            content_of(&path, &look(Output::Doco)).nodes,
            // The header, the table, its rows; then its cells.
            1002 * ELEMENT_BYTES + 2000 * (Output::Doco.text_cell_bytes() + CELL_BYTES)
        );
        // Plain text by its lines, the header one more.
        let plain = "From: Alex Sample <alex@example.com>\r\nSubject: short\r\n\r\n".to_string()
            + &"a\r\n".repeat(300);
        let path = scratch("short.eml");
        std::fs::write(&path, &plain).unwrap();
        assert_eq!(
            content_of(&path, &look(Output::Flat)).nodes,
            301 * ELEMENT_BYTES
        );
    }

    #[test]
    fn a_web_archive_is_counted_by_what_its_pages_make() {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD
            .encode(format!("<table>{}</table>", "<td>1".repeat(2000)));
        let archive = format!(
            "From: <Saved by Blink>\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/related; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/html\r\nContent-Location: https://example.com/\r\n\r\n\
             <p>Figures\r\n\
             --b\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: base64\r\n\r\n\
             {b64}\r\n--b--\r\n"
        );
        let path = scratch("figures.mht");
        std::fs::write(&path, &archive).unwrap();
        assert_eq!(
            content_of(&path, &look(Output::Doco)).nodes,
            2 * ELEMENT_BYTES + 2000 * (Output::Doco.text_cell_bytes() + CELL_BYTES)
        );
    }

    #[test]
    fn a_prefixed_office_part_is_counted_by_its_local_names() {
        // SpreadsheetML as some writers prefix it, and WordprocessingML
        // under a prefix of its own.
        let sheet = format!(
            "<x:worksheet xmlns:x=\"s\"><x:sheetData>{}</x:sheetData></x:worksheet>",
            "<x:row><x:c r=\"A1\"><x:v>1</x:v></x:c><x:c><x:v>2</x:v></x:c></x:row>".repeat(50)
        );
        let doc = format!(
            "<ns0:document><ns0:body>{}</ns0:body></ns0:document>",
            "<ns0:p><ns0:pPr/><ns0:r><ns0:t>a</ns0:t></ns0:r></ns0:p>".repeat(30)
        );
        let path = scratch("prefixed.xlsx");
        std::fs::write(
            &path,
            zip_of(&[
                ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
                ("word/document.xml", doc.as_bytes()),
            ]),
        )
        .unwrap();
        assert_eq!(
            content_of(&path, &look(Output::Doco)).nodes,
            30 * ELEMENT_BYTES + 100 * (Output::Doco.text_cell_bytes() + CELL_BYTES)
        );
    }

    #[test]
    fn a_file_counted_at_the_whole_budget_by_its_bytes_is_not_read_further() {
        let csv = scratch("past.csv");
        std::fs::write(&csv, "1,".repeat(1000)).unwrap();
        let tight = Look {
            most: 2000 * ESTIMATE_PER_FILE_BYTE,
            ..look(Output::Doco)
        };
        assert_eq!(content_of(&csv, &tight), Content::default());
        assert!(content_of(&csv, &look(Output::Doco)).nodes > 0);
    }
}
