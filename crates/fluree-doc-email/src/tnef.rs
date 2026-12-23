//! Outlook's `winmail.dat` (`application/ms-tnef`): the message and the
//! files a client sent in Outlook's rich text, in one stream
//! ([MS-OXTNEF]).
//!
//! The stream is a list of attributes, the message's and then each file's.
//! One of each holds the MAPI properties a `.msg` stores, and they are read
//! as a `.msg`'s are ([`crate::mapi`]). The others state a few of the same
//! properties (the subject, a file's name and its bytes) the way the format
//! did before it held those, and a writer gives either.

use crate::mapi::{self, *};
use crate::{date, Body, EmailError, Read, Reading};
use encoding_rs::Encoding;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

const SIGNATURE: [u8; 4] = [0x78, 0x9F, 0x3E, 0x22];

// Attributes, by their number. The type of their value is stated beside it,
// and says nothing more: some writers leave it zero.
const ATT_FROM: u16 = 0x8000;
const ATT_SUBJECT: u16 = 0x8004;
const ATT_DATE_SENT: u16 = 0x8005;
const ATT_BODY: u16 = 0x800C;
const ATT_ATTACH_DATA: u16 = 0x800F;
const ATT_ATTACH_TITLE: u16 = 0x8010;
/// Opens each file's attributes.
const ATT_ATTACH_REND_DATA: u16 = 0x9002;
const ATT_MESSAGE_PROPS: u16 = 0x9003;
const ATT_RECIPIENT_TABLE: u16 = 0x9004;
const ATT_ATTACHMENT_PROPS: u16 = 0x9005;
const ATT_OEM_CODEPAGE: u16 = 0x9007;

/// The interface an attached message is stored under (`IID_IMessage`).
const IID_MESSAGE: [u8; 16] = [
    0x07, 0x03, 0x02, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46,
];

pub fn is_tnef(bytes: &[u8]) -> bool {
    bytes.starts_with(&SIGNATURE)
}

pub fn read(bytes: &[u8], reading: Reading) -> Result<Read, EmailError> {
    let m = Object::message(bytes, Of::File)
        .ok_or_else(|| EmailError::Msg("it is cut short or damaged".into()))?;
    let mut read = Read::of(&m, "tnef", reading);
    if read.header.is_empty()
        && read.body == Body::None
        && read.attachments.is_empty()
        && read.left_out.is_empty()
    {
        read.left_out
            .push("anything (it holds no subject, sender, body or attachment)".into());
    }
    Ok(read)
}

/// The bytes not read yet.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// A value stating its length, padded to four bytes. The padding after
    /// the last one may be left out.
    fn sized(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        let value = self.take(n)?;
        let pad = (n.wrapping_neg() & 3).min(self.0.len());
        self.take(pad)?;
        Some(value)
    }
}

/// An attribute of a stream: its number, and its value.
type Attribute<'a> = (u16, &'a [u8]);

/// The attributes of a stream, `(number, value)`, as far as they read, and
/// what of the stream was not read, if anything: what is past an attribute
/// whose level byte is damaged, which says nothing of where the next one
/// starts; the end of a stream that stops in an attribute's number or
/// length; or the attribute whose value runs past the end of the stream,
/// and what follows it. A stream cut short in a value and a length that is
/// damaged read alike, each a length that the bytes left do not hold, so
/// what is said of it names both. The checksum after each is not checked:
/// what it would refuse is still the only copy of the message. The last
/// one's may be missing whole, as some writers leave it; a stream that ends
/// one byte into a checksum is cut short. Bytes after the last, as a
/// gateway pads the file with zeros or line ends, are no attribute.
fn attributes(bytes: &[u8]) -> (Vec<Attribute<'_>>, Option<&'static str>) {
    // The signature, then a key a file is named by, of no use here.
    let mut r = Reader(bytes.get(6..).unwrap_or_default());
    let mut out = Vec::new();
    while let [1 | 2, ..] = r.0 {
        let mut next = Reader(&r.0[1..]);
        let header = (|| Some((next.u16()?, next.u16()?, next.u32()?)))();
        let Some((id, _type, len)) = header else {
            return (out, Some(CUT_SHORT));
        };
        let Some(value) = next.take(len as usize) else {
            return (out, Some(OVERRUN));
        };
        out.push((id, value));
        r = next;
        match r.0.len() {
            0 => {}
            1 => return (out, Some(CUT_SHORT)),
            _ => r.0 = &r.0[2..],
        }
    }
    let padding = r.0.iter().all(|b| *b == 0 || b.is_ascii_whitespace());
    (out, (!padding).then_some(DAMAGED))
}

/// What is left out of a stream damaged past an attribute.
const DAMAGED: &str = "what follows a damaged attribute";
/// What is left out of a stream that stops in an attribute's number or
/// length.
const CUT_SHORT: &str = "the end of the message (it is cut short)";
/// What is left out of a stream past an attribute longer than the bytes
/// left: the stream is cut short in it, or its length is damaged, and the
/// files after it are lost either way.
const OVERRUN: &str = "the rest of the message, from an attribute longer than \
    what follows it (the message is cut short, or the attribute's length is damaged)";

/// A message, a recipient or a file, as its properties.
struct Object<'a> {
    fixed: HashMap<u16, [u8; 8]>,
    /// The values that state their length, by id and type.
    sized: HashMap<(u16, u16), &'a [u8]>,
    /// The page the stream states its 8-bit strings are in
    /// (`attOemCodepage`), its recipients' and files' with them.
    container: Option<&'static Encoding>,
    pages: Pages,
    /// A message's recipients, a list of properties each.
    recipients: Reader<'a>,
    /// How many of them read, the last perhaps in part ([`End::Unknown`]).
    recipient_rows: u32,
    /// A message's attributes, those of its files among them.
    attributes: Vec<Attribute<'a>>,
    /// A message's files, each the attributes from the one that opens it to
    /// the next file's: a place in `attributes`, not a copy of what is
    /// there, for a stream of a few bytes an attribute can hold millions.
    files: Vec<Range<usize>>,
    /// What of the stream was not read, past its last attribute that reads.
    unread: Option<&'static str>,
    /// The properties passed over, past one of a type whose length nothing
    /// says ([`Properties::dropped`]): a note each, as many as a message
    /// keeps and the rest counted, for a stream can repeat the list that
    /// ends so in a few bytes as often as it likes.
    dropped: LeftOut,
}

/// How a list of properties that reads ends.
enum End {
    /// Whole.
    Whole,
    /// At a property of this type, one the format does not say the length
    /// of: those before it are read, and nothing says where those after it
    /// start.
    Unknown(u16),
}

/// What is said of a list of properties passed over from one of type `ty`,
/// and of what is lost with it: `then`, after it.
fn passed_over(what: &str, ty: u16, then: &str) -> String {
    format!(
        "{what} from one of type {ty:#06X} on{then} (the format does not say \
         how long a value of that type is)"
    )
}

impl<'a> Object<'a> {
    fn new(container: Option<&'static Encoding>, pages: Pages) -> Self {
        Object {
            fixed: HashMap::new(),
            sized: HashMap::new(),
            container,
            pages,
            recipients: Reader(&[]),
            recipient_rows: 0,
            attributes: Vec::new(),
            files: Vec::new(),
            unread: None,
            dropped: LeftOut::default(),
        }
    }

    /// The message a whole stream holds, its 8-bit strings read to find
    /// their page ([`Pages::vote`]).
    fn message(bytes: &'a [u8], of: Of) -> Option<Self> {
        if !is_tnef(bytes) {
            return None;
        }
        let (attributes, unread) = attributes(bytes);
        if attributes.is_empty() {
            return None;
        }
        let first = |id| attributes.iter().find(|a| a.0 == id).map(|a| a.1);
        let container = first(ATT_OEM_CODEPAGE)
            .and_then(|b| Reader(b).u32())
            .and_then(mapi::encoding);
        let pages = Pages::stated(&HashMap::new(), container, of);
        let mut m = Object::new(container, pages);
        m.unread = unread;
        for (at, &(id, value)) in attributes.iter().enumerate() {
            match id {
                ATT_MESSAGE_PROPS => {
                    if let End::Unknown(ty) = m.properties(&mut Reader(value))? {
                        m.dropped
                            .push_with(|| passed_over("the message's properties", ty, ""));
                    }
                }
                ATT_RECIPIENT_TABLE => {
                    // Read through once for the damage a later reading of
                    // them, one at a time, could only pass over, and for
                    // how many read.
                    let mut rows = Reader(value);
                    let mut read = 0;
                    for _ in 0..rows.u32()? {
                        read += 1;
                        let end = Object::new(container, pages).properties(&mut rows)?;
                        if let End::Unknown(ty) = end {
                            // Nothing says where the next row starts.
                            let what = "a recipient's properties";
                            let then = ", and every recipient after it";
                            m.dropped.push_with(|| passed_over(what, ty, then));
                            break;
                        }
                    }
                    m.recipients = Reader(&value[4..]);
                    m.recipient_rows = read;
                }
                ATT_ATTACH_REND_DATA => {
                    if let Some(file) = m.files.last_mut() {
                        file.end = at;
                    }
                    m.files.push(at + 1..attributes.len());
                }
                ATT_SUBJECT => m.legacy(SUBJECT, STRING8, value),
                ATT_BODY => m.legacy(BODY, STRING8, value),
                ATT_FROM => m.sender(value),
                ATT_DATE_SENT => {
                    if let Some(ticks) = sent(value) {
                        let at = m.fixed.entry(CLIENT_SUBMIT_TIME);
                        at.or_insert(ticks.to_le_bytes());
                    }
                }
                _ => {}
            }
        }
        // A file damaged is the whole refused, as a recipient is. Each is
        // read here only to see that it reads, and let go.
        m.attributes = attributes;
        m.pages = Pages::stated(&m.fixed, container, of);
        if !m.files.iter().all(|f| m.file(f).is_some()) {
            return None;
        }
        if m.pages.undecided() {
            m.pages.vote(&m.voters());
        }
        Some(m)
    }

    /// The 8-bit strings that tell a message's page ([`VOTERS`]), each where
    /// it has no UTF-16 value.
    fn voters(&self) -> Vec<&'a [u8]> {
        fn eight_bit<'a>(of: &Object<'a>, id: u16) -> Option<&'a [u8]> {
            let sized = |ty| of.sized.get(&(id, ty)).copied();
            sized(STRING8).filter(|_| sized(UNICODE).is_none())
        }
        let own = VOTERS.iter().filter_map(|&id| eight_bit(self, id));
        let to = self.recipients();
        let to = to.filter_map(|r| eight_bit(&r, DISPLAY_NAME));
        let files = self.attachments();
        let files = files.flat_map(|f| ATTACH_NAMES.map(|id| eight_bit(&f, id)));
        own.chain(to).chain(files.flatten()).collect()
    }

    /// The file the attributes at `range` describe, those of the message
    /// among them passed over.
    fn file(&self, range: &Range<usize>) -> Option<Self> {
        let mut f = Object::new(self.container, self.pages);
        for &(id, value) in &self.attributes[range.clone()] {
            match id {
                ATT_ATTACH_DATA => f.legacy(ATTACH_DATA, BINARY, value),
                ATT_ATTACH_TITLE => f.legacy(ATTACH_FILENAME, STRING8, value),
                ATT_ATTACHMENT_PROPS => {
                    if let End::Unknown(ty) = f.properties(&mut Reader(value))? {
                        f.dropped
                            .push_with(|| passed_over("its properties", ty, ""));
                    }
                }
                _ => {}
            }
        }
        f.pages = Pages::stated(&f.fixed, f.container, Of::Part(&self.pages));
        Some(f)
    }

    /// Keep what an attribute says of a property the list of them may give.
    fn legacy(&mut self, id: u16, ty: u16, value: &'a [u8]) {
        self.sized.entry((id, ty)).or_insert(value);
    }

    /// The sender: two numbers, the lengths of a name and an address, then
    /// each, the address after its kind (`SMTP:ada@example.com`).
    fn sender(&mut self, value: &'a [u8]) {
        let mut r = Reader(value);
        let read = (|| {
            r.take(4)?;
            let (name, address) = (r.u16()?, r.u16()?);
            Some((r.take(name.into())?, r.take(address.into())?))
        })();
        let Some((name, address)) = read else {
            return;
        };
        self.legacy(SENDER_NAME, STRING8, name);
        if let Some(at) = address.iter().position(|&b| b == b':') {
            self.legacy(SENDER_ADDR_TYPE, STRING8, &address[..at]);
            self.legacy(SENDER_EMAIL, STRING8, &address[at + 1..]);
        }
    }

    /// Read a list of properties. `None` where it is cut short; where it
    /// holds a type of value whose length the format does not say, read up
    /// to it ([`End::Unknown`]).
    fn properties(&mut self, r: &mut Reader<'a>) -> Option<End> {
        for _ in 0..r.u32()? {
            let (tag, id) = (r.u16()?, r.u16()?);
            let named = id >= 0x8000;
            if named {
                // The set it belongs to, then its number or its name.
                r.take(16)?;
                match r.u32()? {
                    0 => r.take(4)?,
                    _ => r.sized()?,
                };
            }
            let many = tag & 0x1000 != 0;
            let ty = tag & !0x1000;
            let size = match ty {
                // Each value stating its length comes after their number.
                STRING8 | UNICODE | BINARY | OBJECT => {
                    for _ in 0..r.u32()? {
                        let value = r.sized()?;
                        if !many && !named {
                            self.sized.insert((id, ty), value);
                        }
                    }
                    continue;
                }
                // 16 and 32 bits, an error and a yes or no, each padded to
                // four bytes.
                0x0002 | 0x0003 | 0x0004 | 0x000A | 0x000B => 4,
                // 64 bits: a number, an amount, a time.
                0x0005 | 0x0006 | 0x0007 | 0x0014 | 0x0040 => 8,
                // A class's identifier.
                0x0048 => 16,
                // A placeholder, which holds nothing ([MS-OXCDATA]); a list
                // of them the format has not.
                0x0001 if !many => 0,
                // Another the format does not give a length for (a server's
                // entry id, 0x00FB, an unspecified type, 0x0000), or none
                // it has.
                _ => return Some(End::Unknown(tag)),
            };
            if many {
                for _ in 0..r.u32()? {
                    r.take(size)?;
                }
                continue;
            }
            let value = r.take(size)?;
            if (1..=8).contains(&size) && !named {
                let mut v = [0u8; 8];
                v[..size].copy_from_slice(value);
                self.fixed.insert(id, v);
            }
        }
        Some(End::Whole)
    }
}

/// A date as an attribute holds one, in UTC: the year, the month, the day,
/// the hour, the minute, the second and the weekday.
fn sent(value: &[u8]) -> Option<u64> {
    let mut r = Reader(value);
    let mut next = || r.u16().map(u32::from);
    date::to_filetime((next()?, next()?, next()?), (next()?, next()?, next()?))
}

impl Properties for Object<'_> {
    fn sized(&self, id: u16, ty: u16) -> Option<Cow<'_, [u8]>> {
        let value = |ty| self.sized.get(&(id, ty)).copied();
        // An object that is no message (an embedded sheet), or a message
        // not followed, is a file, after the interface it is stored under.
        let file = || value(OBJECT).filter(|_| (id, ty) == (ATTACH_DATA, BINARY));
        value(ty)
            .or_else(|| file()?.get(IID_MESSAGE.len()..))
            .map(Cow::Borrowed)
    }

    fn fixed(&self, id: u16) -> Option<[u8; 8]> {
        self.fixed.get(&id).copied()
    }

    fn pages(&self) -> &Pages {
        &self.pages
    }

    fn recipients(&self) -> impl Iterator<Item = Self> {
        let mut rows = Reader(self.recipients.0);
        let (container, pages) = (self.container, self.pages);
        // The last read may be read in part, and what follows it is not.
        (0..self.recipient_rows).map_while(move |_| {
            let mut row = Object::new(container, pages);
            row.properties(&mut rows)?;
            row.pages = Pages::stated(&row.fixed, container, Of::Part(&pages));
            Some(row)
        })
    }

    fn attachments(&self) -> impl Iterator<Item = Self> {
        self.files.iter().filter_map(|f| self.file(f))
    }

    fn embedded(&self) -> Option<Self> {
        let object = self.sized.get(&(ATTACH_DATA, OBJECT))?;
        Object::message(
            object.strip_prefix(&IID_MESSAGE)?,
            Of::Attached(&self.pages),
        )
    }

    fn unread(&self) -> Option<&'static str> {
        self.unread
    }

    fn dropped(&self) -> Option<&LeftOut> {
        Some(&self.dropped)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{parse, Format};

    /// An attribute at `level` (1 a message's, 2 a file's).
    fn attribute(level: u8, id: u16, value: &[u8]) -> Vec<u8> {
        let mut v = vec![level];
        v.extend(id.to_le_bytes());
        v.extend([0x06, 0]);
        v.extend((value.len() as u32).to_le_bytes());
        v.extend(value);
        let sum = value.iter().fold(0u16, |s, &b| s.wrapping_add(b.into()));
        v.extend(sum.to_le_bytes());
        v
    }

    fn stream(attributes: &[Vec<u8>]) -> Vec<u8> {
        let mut v = SIGNATURE.to_vec();
        v.extend([0x01, 0x00]);
        v.extend(attributes.concat());
        v
    }

    /// A property whose value states its length.
    fn sized(id: u16, ty: u16, value: &[u8]) -> Vec<u8> {
        let mut v = [ty.to_le_bytes(), id.to_le_bytes()].concat();
        v.extend(1u32.to_le_bytes());
        v.extend((value.len() as u32).to_le_bytes());
        v.extend(value);
        v.resize(v.len().next_multiple_of(4), 0);
        v
    }

    fn text(id: u16, s: &str) -> Vec<u8> {
        let units: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
        sized(id, UNICODE, &units)
    }

    fn long(id: u16, value: u32) -> Vec<u8> {
        let mut v = [3u16.to_le_bytes(), id.to_le_bytes()].concat();
        v.extend(value.to_le_bytes());
        v
    }

    fn list(properties: &[Vec<u8>]) -> Vec<u8> {
        let mut v = (properties.len() as u32).to_le_bytes().to_vec();
        v.extend(properties.concat());
        v
    }

    /// The RTF `rtf`, stored as it is ("MELA").
    fn rtf(rtf: &str) -> Vec<u8> {
        let mut v = (rtf.len() as u32 + 12).to_le_bytes().to_vec();
        v.extend((rtf.len() as u32).to_le_bytes());
        v.extend(b"MELA\0\0\0\0");
        v.extend(rtf.bytes());
        v
    }

    /// Opens a file's attributes.
    fn opens_file() -> Vec<u8> {
        attribute(2, ATT_ATTACH_REND_DATA, &[0; 14])
    }

    /// The message that `streams`, those of a `.msg` by their paths, hold,
    /// as a `winmail.dat`: the same properties, each in its list, under the
    /// code page `oem` where one is stated.
    pub fn of_msg(streams: &[(&str, Vec<u8>)], oem: Option<u32>) -> Vec<u8> {
        stored(streams, "", 32, oem)
    }

    /// The message in the storage `dir` of `streams`, whose property stream
    /// opens with `header_len` bytes.
    fn stored(
        streams: &[(&str, Vec<u8>)],
        dir: &str,
        header_len: usize,
        oem: Option<u32>,
    ) -> Vec<u8> {
        let under = |prefix: &str| {
            let prefix = format!("{dir}/{prefix}");
            let mut dirs: Vec<String> = (streams.iter())
                .filter_map(|(path, _)| {
                    let rest = path.strip_prefix(&prefix)?;
                    Some(format!("{prefix}{}", rest.split_once('/')?.0))
                })
                .collect();
            dirs.sort();
            dirs.dedup();
            dirs
        };
        let mut out = vec![attribute(1, 0x9006, &[0, 0, 1, 0])];
        out.extend(oem.map(|cp| {
            let pages = [cp.to_le_bytes(), [0; 4]].concat();
            attribute(1, ATT_OEM_CODEPAGE, &pages)
        }));
        let rows = under("__recip_version1.0_");
        if !rows.is_empty() {
            let mut table = (rows.len() as u32).to_le_bytes().to_vec();
            table.extend(rows.iter().flat_map(|r| properties_in(streams, r, 8)));
            out.push(attribute(1, ATT_RECIPIENT_TABLE, &table));
        }
        let own = properties_in(streams, dir, header_len);
        out.push(attribute(1, ATT_MESSAGE_PROPS, &own));
        for file in under("__attach_version1.0_") {
            out.push(opens_file());
            let properties = properties_in(streams, &file, 8);
            out.push(attribute(2, ATT_ATTACHMENT_PROPS, &properties));
        }
        stream(&out)
    }

    /// The list of the properties in the storage `dir` of `streams`, a
    /// message attached whole among them.
    fn properties_in(streams: &[(&str, Vec<u8>)], dir: &str, header_len: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let object = format!("{dir}/__substg1.0_{ATTACH_DATA:04X}{OBJECT:04X}");
        let inside = format!("{object}/");
        if streams.iter().any(|(path, _)| path.starts_with(&inside)) {
            let inner = stored(streams, &object, 24, None);
            out.push(sized(
                ATTACH_DATA,
                OBJECT,
                &[&IID_MESSAGE[..], &inner].concat(),
            ));
        }
        for (path, bytes) in streams {
            let Some(name) = path.strip_prefix(dir).and_then(|p| p.strip_prefix('/')) else {
                continue;
            };
            if name == "__properties_version1.0" {
                for rec in bytes[header_len.min(bytes.len())..].as_chunks::<16>().0 {
                    // Not a named one, whose name the list would hold.
                    if u16::from_le_bytes([rec[2], rec[3]]) >= 0x8000 {
                        continue;
                    }
                    let size = match u16::from_le_bytes([rec[0], rec[1]]) {
                        0x0002 | 0x0003 | 0x000B => 4,
                        0x0040 => 8,
                        // A string's, which says its length alone.
                        _ => continue,
                    };
                    out.push([&rec[..4], &rec[8..8 + size]].concat());
                }
            } else if let Some(tag) = (name.strip_prefix("__substg1.0_"))
                .filter(|t| t.len() == 8)
                .and_then(|t| u32::from_str_radix(t, 16).ok())
            {
                let (id, ty) = ((tag >> 16) as u16, tag as u16);
                if id < 0x8000 && [STRING8, UNICODE, BINARY].contains(&ty) {
                    out.push(sized(id, ty, bytes));
                }
            }
        }
        list(&out)
    }

    /// What Outlook sends as `winmail.dat`: a body in rich text only, two
    /// recipients, a file and a message attached whole.
    fn sample() -> Vec<u8> {
        let inner = stream(&[attribute(
            1,
            ATT_MESSAGE_PROPS,
            &list(&[
                text(SUBJECT, "Kickoff"),
                text(SENDER_NAME, "Kai Moreno"),
                sized(
                    RTF_COMPRESSED,
                    BINARY,
                    &rtf("{\\rtf1 See you Tuesday.\\par}"),
                ),
            ]),
        )]);
        let recipient = |name, smtp, kind| {
            list(&[
                text(DISPLAY_NAME, name),
                text(SMTP_ADDRESS, smtp),
                long(RECIPIENT_TYPE, kind),
            ])
        };
        // A named property, by its number then by its name, and several
        // values of one: passed over, whatever they say.
        let set = [0u8; 16];
        let numbered = [
            &[0x0B, 0, 0x01, 0x80][..],
            &set,
            &[0; 4],
            &[6, 0x85, 0, 0],
            &[1, 0, 0, 0],
        ];
        let named = [
            &[0x1F, 0, 0x02, 0x80][..],
            &set,
            &[1, 0, 0, 0, 6, 0, 0, 0],
            b"a\0b\0\0\0\0\0",
            &[1, 0, 0, 0, 2, 0, 0, 0, b'x', 0, 0, 0],
        ];
        let several = [&[0x03, 0x10, 0x10, 0x10][..], &[2, 0, 0, 0], &[7; 8]];
        stream(&[
            attribute(1, 0x9006, &[0, 0, 1, 0]),
            attribute(1, ATT_OEM_CODEPAGE, &[0xE3, 4, 0, 0, 0, 0, 0, 0]),
            attribute(1, ATT_SUBJECT, b"\xC1\xFE\xE4\xE6\xE5\xF2\0"),
            attribute(1, ATT_DATE_SENT, &[0xEA, 7, 7, 0, 17, 0, 18, 0, 48, 0, 0, 0, 5, 0]),
            attribute(
                1,
                ATT_FROM,
                b"\0\0\0\0\x0a\0\x15\0Lena Holt\0SMTP:lena@example.com",
            ),
            attribute(
                1,
                ATT_RECIPIENT_TABLE,
                &[
                    2u32.to_le_bytes().to_vec(),
                    recipient("Kai Moreno", "kai@example.com", 1),
                    recipient("Ops Team", "ops@example.com", 2),
                ]
                .concat(),
            ),
            attribute(
                1,
                ATT_MESSAGE_PROPS,
                &list(&[
                    numbered.concat(),
                    named.concat(),
                    several.concat(),
                    sized(
                        RTF_COMPRESSED,
                        BINARY,
                        &rtf("{\\rtf1 Approved.\\par From: Kai Moreno\\line Sent: Thursday, July 16, 2026 8:42 AM\\line Subject: Budget\\par Can you approve it?\\par}"),
                    ),
                ]),
            ),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"BUDGET~1.PDF\0"),
            attribute(2, ATT_ATTACH_DATA, b"%PDF-1.7 stand-in"),
            attribute(2, ATT_ATTACHMENT_PROPS, &list(&[text(ATTACH_LONG_FILENAME, "budget 2026.pdf")])),
            opens_file(),
            attribute(
                2,
                ATT_ATTACHMENT_PROPS,
                &list(&[sized(ATTACH_DATA, OBJECT, &[&IID_MESSAGE[..], &inner].concat())]),
            ),
        ])
    }

    #[test]
    fn a_winmail_dat_reads_as_the_message_it_is() {
        let bytes = sample();
        assert_eq!(Format::sniff(&bytes), Some(Format::Tnef));
        let email = parse(&bytes).unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        // In the code page the stream declares.
        assert_eq!(head.subject.as_deref(), Some("Бюджет"));
        assert_eq!(head.from[0].display(), "Lena Holt <lena@example.com>");
        assert_eq!(head.to[0].address.as_deref(), Some("kai@example.com"));
        assert_eq!(head.cc[0].name.as_deref(), Some("Ops Team"));
        assert_eq!(head.date.as_deref(), Some("2026-07-17T18:48:00Z"));
        // The body, in rich text only, and the message it quotes.
        assert_eq!(email.elements[1].text, "Approved.");
        let quoted = email.elements[2].message.as_deref().unwrap();
        assert!(quoted.quoted);
        assert_eq!(quoted.from[0].name.as_deref(), Some("Kai Moreno"));
        assert_eq!(email.elements[3].text, "Can you approve it?");
        assert!(email.elements.iter().all(|e| e.provenance == "tnef"));

        assert_eq!(email.attachments.len(), 2);
        let file = &email.attachments[0];
        assert_eq!(file.info.filename.as_deref(), Some("budget 2026.pdf"));
        assert_eq!(file.info.content_type, "application/pdf");
        assert_eq!(file.bytes, b"%PDF-1.7 stand-in");
        let fwd = &email.attachments[1];
        assert_eq!(fwd.info.filename.as_deref(), Some("Kickoff.eml"));
        let inner = parse(&fwd.bytes).unwrap();
        assert_eq!(inner.info.title.as_deref(), Some("Kickoff"));
        assert_eq!(inner.elements[1].text, "See you Tuesday.");
    }

    #[test]
    fn the_code_page_a_stream_states_comes_before_its_messages() {
        use encoding_rs::{UTF_8, WINDOWS_1250, WINDOWS_1251, WINDOWS_1252};
        let russian = "Отчёт за июль";
        let german = "Grüße aus Köln";
        for (oem, cpid, locale, page, text) in [
            // Over a page its properties state, and its language's.
            (Some(1251), 65001, None, WINDOWS_1251, russian),
            (Some(1251), 1252, Some(1031), WINDOWS_1251, russian),
            (Some(1252), 1251, Some(1049), WINDOWS_1252, german),
            (Some(65001), 1252, Some(1031), UTF_8, german),
            // One that reads the strings not whole: its language's is.
            (Some(65001), 1251, Some(1031), WINDOWS_1252, german),
            // One unknown, the system's (0), or UTF-16's states none: the
            // properties', then the language's.
            (Some(437), 1251, None, WINDOWS_1251, russian),
            (Some(0), 1250, Some(1033), WINDOWS_1250, "Dział sprzedaży"),
            (Some(1200), 0, Some(1049), WINDOWS_1251, russian),
            (None, 1251, None, WINDOWS_1251, russian),
        ] {
            let bytes = || page.encode(text).0.into_owned();
            let mut properties = vec![long(INTERNET_CPID, cpid)];
            properties.extend(locale.map(|l| long(MESSAGE_LOCALE, l)));
            let to = [
                &1u32.to_le_bytes()[..],
                &list(&[sized(DISPLAY_NAME, STRING8, &bytes())]),
            ];
            let stated = oem.map(|cp: u32| attribute(1, ATT_OEM_CODEPAGE, &cp.to_le_bytes()));
            let attributes = [
                attribute(1, ATT_SUBJECT, &bytes()),
                attribute(1, ATT_BODY, &bytes()),
                attribute(1, ATT_RECIPIENT_TABLE, &to.concat()),
                attribute(1, ATT_MESSAGE_PROPS, &list(&properties)),
                opens_file(),
                attribute(2, ATT_ATTACH_TITLE, &bytes()),
                attribute(2, ATT_ATTACH_DATA, b"x"),
            ];
            let all: Vec<Vec<u8>> = stated.into_iter().chain(attributes).collect();
            let email = parse(&stream(&all)).unwrap();
            let head = email.elements[0].message.as_deref().unwrap();
            let read = [
                head.subject.as_deref(),
                Some(email.elements[1].text.as_str()),
                head.to[0].name.as_deref(),
                email.attachments[0].info.filename.as_deref(),
            ];
            assert_eq!(read, [Some(text); 4], "{oem:?} {cpid} {locale:?}");
        }
    }

    #[test]
    fn a_plain_body_and_a_file_known_by_its_attributes_alone_are_read() {
        let bytes = stream(&[
            attribute(1, ATT_BODY, b"See the sheet.\r\n\0"),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"figures.csv\0"),
            attribute(2, ATT_ATTACH_DATA, b"a,b\n"),
        ]);
        // As a gateway pads it.
        let padded = [&bytes[..], b"\r\n\0\0"].concat();
        for bytes in [&bytes, &padded] {
            let email = parse(bytes).unwrap();
            let texts: Vec<&str> = email.elements.iter().map(|e| e.text.as_str()).collect();
            assert_eq!(texts, ["See the sheet."]);
            let file = &email.attachments[0].info;
            assert_eq!(file.filename.as_deref(), Some("figures.csv"));
            assert_eq!(file.content_type, "text/csv");
        }
    }

    #[test]
    fn a_winmail_dat_an_email_carries_is_followed_for_its_files() {
        let mail = format!(
            "From: a@example.com\r\nSubject: Budget\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=b\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nApproved.\r\n\
             --b\r\nContent-Type: application/ms-tnef; name=winmail.dat\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}\r\n--b--\r\n",
            mapi::base64_lines(&sample())
        );
        let email = parse(mail.as_bytes()).unwrap();
        assert_eq!(email.attachments.len(), 1);
        let files = crate::parse_attachments::<()>(&email, &Default::default(), &mut |_, _| None);
        let names: Vec<_> = files
            .iter()
            .map(|f| (f.info.filename.as_deref().unwrap_or(""), f.depth))
            .collect();
        assert_eq!(
            names,
            [
                ("winmail.dat", 1),
                ("budget 2026.pdf", 2),
                ("Kickoff.eml", 2)
            ]
        );
    }

    #[test]
    fn a_body_whose_rtf_does_not_read_is_said_and_the_rest_is_read() {
        let carrying = |rtf: &[u8]| {
            stream(&[
                attribute(1, ATT_SUBJECT, b"Budget\0"),
                attribute(
                    1,
                    ATT_MESSAGE_PROPS,
                    &list(&[sized(RTF_COMPRESSED, BINARY, rtf)]),
                ),
                opens_file(),
                attribute(2, ATT_ATTACH_TITLE, b"figures.csv\0"),
                attribute(2, ATT_ATTACH_DATA, b"a,b\n"),
            ])
        };
        for (body, said) in [
            (
                rtf("not rich text"),
                "the body (not an RTF document: it does not open with {\\rtf)",
            ),
            (
                b"cut short".to_vec(),
                "the body (its compressed RTF does not read)",
            ),
        ] {
            let email = parse(&carrying(&body)).unwrap();
            assert_eq!(email.info.title.as_deref(), Some("Budget"));
            assert_eq!(email.elements.len(), 1);
            assert_eq!(email.attachments.len(), 1);
            assert_eq!(email.left_out, [said]);

            // The same in a message attached to another.
            let object = [&IID_MESSAGE[..], &carrying(&body)].concat();
            let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
            let email = parse(&stream(&[
                opens_file(),
                attribute(2, ATT_ATTACHMENT_PROPS, &properties),
            ]))
            .unwrap();
            let inner = parse(&email.attachments[0].bytes).unwrap();
            assert_eq!(inner.attachments.len(), 1);
            assert_eq!(email.left_out, [format!("in Budget.eml: {said}")]);
        }
        assert!(parse(&sample()).unwrap().left_out.is_empty());
    }

    #[test]
    fn a_body_that_does_not_read_is_noted_within_the_bound() {
        // Twenty-five files named and not held, then a body whose RTF does
        // not read: the body's note, made last, is said first, and the
        // files' past the first 19 counted, not said as a 22nd.
        let mut attributes = vec![attribute(
            1,
            ATT_MESSAGE_PROPS,
            &list(&[sized(RTF_COMPRESSED, BINARY, &rtf("not rich text"))]),
        )];
        for _ in 0..25 {
            attributes.push(opens_file());
            attributes.push(attribute(2, ATT_ATTACH_TITLE, b"plan.docx\0"));
        }
        let email = parse(&stream(&attributes)).unwrap();
        assert_eq!(email.left_out.len(), mapi::MAX_NOTES + 1);
        assert!(
            email.left_out[0].starts_with("the body ("),
            "{:?}",
            email.left_out
        );
        assert_eq!(
            email.left_out[1],
            "attachment plan.docx (the message does not hold it)"
        );
        assert_eq!(email.left_out[mapi::MAX_NOTES], "and 6 more");
    }

    #[test]
    fn a_file_named_and_not_held_is_said() {
        let bytes = stream(&[
            attribute(1, ATT_BODY, b"See the plan."),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"plan.docx\0"),
            opens_file(),
        ]);
        let email = parse(&bytes).unwrap();
        assert!(email.attachments.is_empty());
        assert_eq!(
            email.left_out,
            [
                "attachment plan.docx (the message does not hold it)",
                "attachment with no name (the message does not hold it)",
            ]
        );
    }

    #[test]
    fn a_file_is_the_attributes_from_its_own_opening_to_the_next() {
        const SERVER_ID: u16 = 0x00FB;
        let passed_over = |what: &str| {
            format!(
                "{what} from one of type 0x00FB on (the format does not say how long \
                 a value of that type is)"
            )
        };
        let files = |email: &crate::Email| -> Vec<(String, Vec<u8>)> {
            (email.attachments.iter())
                .map(|a| (a.info.filename.clone().unwrap(), a.bytes.clone()))
                .collect()
        };
        let file = |name: &str, bytes: &[u8]| (name.to_string(), bytes.to_vec());

        // The message's attributes between a file's: read as the message's,
        // and none of them the file's.
        let bytes = stream(&[
            attribute(1, ATT_BODY, b"Body."),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"a.txt\0"),
            attribute(1, ATT_SUBJECT, b"Subject mid-file\0"),
            attribute(2, ATT_ATTACH_DATA, b"file one"),
            attribute(1, ATT_MESSAGE_PROPS, &list(&[typed(0x6740, SERVER_ID)])),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"b.txt\0"),
            attribute(
                1,
                ATT_FROM,
                b"\0\0\0\0\x0a\0\x15\0Lena Holt\0SMTP:lena@example.com",
            ),
            attribute(2, ATT_ATTACH_DATA, b"file two"),
            attribute(
                2,
                ATT_ATTACHMENT_PROPS,
                &list(&[
                    text(ATTACH_LONG_FILENAME, "b-long.txt"),
                    typed(0x6740, SERVER_ID),
                ]),
            ),
        ]);
        let email = parse(&bytes).unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("Subject mid-file"));
        assert_eq!(head.from[0].display(), "Lena Holt <lena@example.com>");
        assert_eq!(
            files(&email),
            [file("a.txt", b"file one"), file("b-long.txt", b"file two")]
        );
        assert_eq!(
            email.left_out,
            [
                passed_over("the message's properties"),
                format!("attachment b-long.txt: {}", passed_over("its properties")),
            ]
        );

        // A file's attributes before the first opens one: of no file.
        let bytes = stream(&[
            attribute(1, ATT_BODY, b"Body."),
            attribute(2, ATT_ATTACH_DATA, b"orphan data"),
            attribute(2, ATT_ATTACH_TITLE, b"orphan.txt\0"),
            attribute(
                2,
                ATT_ATTACHMENT_PROPS,
                &list(&[
                    text(ATTACH_LONG_FILENAME, "orph.txt"),
                    typed(0x6740, SERVER_ID),
                ]),
            ),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"real.txt\0"),
            attribute(2, ATT_ATTACH_DATA, b"real data"),
        ]);
        let email = parse(&bytes).unwrap();
        assert_eq!(email.info.title, None);
        assert_eq!(files(&email), [file("real.txt", b"real data")]);
        assert!(email.left_out.is_empty(), "{:?}", email.left_out);

        // A file opened and closed at once, between two, and one opened
        // last with nothing after it: each a file with nothing in it.
        let bytes = stream(&[
            attribute(1, ATT_SUBJECT, b"Two\0"),
            opens_file(),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"second.txt\0"),
            attribute(2, ATT_ATTACH_DATA, b"second"),
            opens_file(),
        ]);
        let email = parse(&bytes).unwrap();
        assert_eq!(email.info.title.as_deref(), Some("Two"));
        assert_eq!(files(&email), [file("second.txt", b"second")]);
        let empty = "attachment with no name (the message does not hold it)";
        assert_eq!(email.left_out, [empty, empty]);
    }

    #[test]
    fn an_attribute_is_told_by_its_number_whatever_type_it_states() {
        let mut bytes = stream(&[opens_file(), attribute(2, ATT_ATTACH_DATA, b"a,b\n")]);
        let at = bytes
            .windows(2)
            .position(|w| w == ATT_ATTACH_DATA.to_le_bytes());
        bytes[at.unwrap() + 2] = 0;
        let email = parse(&bytes).unwrap();
        assert_eq!(email.attachments[0].bytes, b"a,b\n");
        assert!(email.left_out.is_empty());
    }

    #[test]
    fn a_stream_damaged_past_an_attribute_says_what_it_did_not_read() {
        let body = attribute(1, ATT_BODY, b"See the plan.");
        let file = [opens_file(), attribute(2, ATT_ATTACH_TITLE, b"plan.docx\0")].concat();
        // A level byte no attribute has, before the file's.
        let email = parse(&stream(&[body.clone(), vec![7], file])).unwrap();
        assert!(email.attachments.is_empty());
        assert_eq!(email.left_out, ["what follows a damaged attribute"]);
        // Padding after the last attribute is none.
        for pad in [&b"\0\0\0\0"[..], b"\r\n"] {
            let padded = [stream(std::slice::from_ref(&body)), pad.to_vec()].concat();
            assert!(parse(&padded).unwrap().left_out.is_empty());
        }
    }

    #[test]
    fn a_stream_that_holds_nothing_read_here_says_so() {
        // A version number alone.
        let email = parse(&stream(&[attribute(1, 0x9006, &[0, 0, 1, 0])])).unwrap();
        assert_eq!(
            email.left_out,
            ["anything (it holds no subject, sender, body or attachment)"]
        );
    }

    /// A message attached to a message, `depth` times.
    fn nested(depth: usize) -> Vec<u8> {
        (0..depth).fold(
            stream(&[attribute(1, ATT_BODY, b"Innermost")]),
            |inner, _| {
                let object = [&IID_MESSAGE[..], &inner].concat();
                let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
                stream(&[
                    opens_file(),
                    attribute(2, ATT_ATTACHMENT_PROPS, &properties),
                ])
            },
        )
    }

    #[test]
    fn a_message_nested_too_deep_is_kept_as_the_file_it_is() {
        // Past the depth followed, nothing is lost: the file is there, for
        // a caller to read.
        let mut bytes = nested(MAX_DEPTH + 3);
        for _ in 0..MAX_DEPTH {
            let mut email = parse(&bytes).unwrap();
            assert_eq!(email.attachments[0].info.content_type, "message/rfc822");
            bytes = email.attachments.remove(0).bytes;
        }
        let email = parse(&bytes).unwrap();
        assert!(is_tnef(&email.attachments[0].bytes));
        assert_eq!(
            parse(&email.attachments[0].bytes)
                .unwrap()
                .attachments
                .len(),
            1
        );
    }

    /// Where each attribute of `bytes` starts and where it ends, its
    /// checksum with it.
    fn spans_of(bytes: &[u8]) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        let mut at = 6;
        while at < bytes.len() {
            let len = u32::from_le_bytes(bytes[at + 5..at + 9].try_into().unwrap());
            spans.push((at, at + 9 + len as usize + 2));
            at = spans.last().unwrap().1;
        }
        spans
    }

    /// What a stream cut at `end` says it left out of the message: nothing
    /// after an attribute, its checksum there or missing whole; its end in
    /// an attribute's number or length, or one byte into its checksum; its
    /// rest in an attribute's value.
    fn cut_at(spans: &[(usize, usize)], end: usize) -> Option<&'static str> {
        let &(start, stop) = spans.iter().find(|s| end < s.1)?;
        if end == start || end == stop - 2 {
            None
        } else if end < start + 9 || end == stop - 1 {
            Some(CUT_SHORT)
        } else {
            Some(OVERRUN)
        }
    }

    /// What of `left_out` says what a stream did not hold.
    fn unread(left_out: &[String]) -> Vec<&str> {
        let said = |l: &&String| [CUT_SHORT, OVERRUN, DAMAGED].contains(&l.as_str());
        left_out.iter().filter(said).map(String::as_str).collect()
    }

    #[test]
    fn a_stream_cut_short_is_read_as_far_as_it_goes_and_none_panics() {
        let bytes = sample();
        let spans = spans_of(&bytes);
        for end in 0..bytes.len() {
            let read = parse_tnef(&bytes[..end]);
            // Not an attribute whole, and nothing is read.
            if end < spans[0].1 - 2 {
                assert!(read.is_err(), "{end}");
                continue;
            }
            // Where its checksum is missing, the rest is no damage either.
            let email = read.unwrap();
            let said: Vec<_> = cut_at(&spans, end).into_iter().collect();
            assert_eq!(unread(&email.left_out), said, "{end}");
        }
        // Cut in its file, a message keeps what came before it.
        let email = parse(&bytes[..bytes.len() - 40]).unwrap();
        assert_eq!(email.info.title.as_deref(), Some("Бюджет"));
        assert_eq!(email.left_out.last().map(String::as_str), Some(OVERRUN));

        // A message attached whole, cut short in its body or in its file,
        // says so in the message it is attached to.
        let inner = stream(&[
            attribute(1, ATT_SUBJECT, b"Plan\0"),
            attribute(1, ATT_BODY, b"See the plan."),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"plan.csv\0"),
            attribute(2, ATT_ATTACH_DATA, b"a,b\n1,2\n"),
        ]);
        let inner_spans = spans_of(&inner);
        for end in inner_spans[0].1..inner.len() {
            let object = [&IID_MESSAGE[..], &inner[..end]].concat();
            let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
            let outer = stream(&[
                attribute(1, ATT_BODY, b"Forwarded."),
                opens_file(),
                attribute(2, ATT_ATTACHMENT_PROPS, &properties),
            ]);
            let email = parse(&outer).unwrap();
            assert_eq!(
                email.attachments[0].info.filename.as_deref(),
                Some("Plan.eml")
            );
            let said = |what: &str| format!("in Plan.eml: {what}");
            let cut = cut_at(&inner_spans, end).map(said);
            let inner_unread: Vec<&String> = (email.left_out.iter())
                .filter(|l| [CUT_SHORT, OVERRUN, DAMAGED].iter().any(|w| **l == said(w)))
                .collect();
            assert_eq!(inner_unread, cut.iter().collect::<Vec<_>>(), "{end}");
            // The file it is cut in is said not to be held, as one that
            // the message names alone is.
            let data = inner_spans[4];
            if (data.0 + 1..data.1 - 2).contains(&end) {
                let missing = said("attachment plan.csv (the message does not hold it)");
                assert_eq!(email.left_out, [missing, cut.clone().unwrap()], "{end}");
            }
        }
        // The same stream, a length in it longer than what follows: what
        // follows is said lost, which may be a cut or damage.
        let mut damaged = sample();
        let (start, _) = spans_of(&damaged)[2];
        damaged[start + 5..start + 9].copy_from_slice(&u32::MAX.to_le_bytes());
        let email = parse(&damaged).unwrap();
        assert!(email.attachments.is_empty());
        assert_eq!(unread(&email.left_out), [OVERRUN]);
        // A count or a length of four billion costs nothing.
        for properties in [
            &[0xFF; 4][..],
            &[
                0xFF, 0xFF, 0xFF, 0xFF, 0x1E, 0, 0x37, 0, 0xFF, 0xFF, 0xFF, 0xFF,
            ],
            &[
                1, 0, 0, 0, 2, 1, 0x37, 0, 1, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF,
            ],
            &[1, 0, 0, 0, 3, 0x10, 0x37, 0, 0xFF, 0xFF, 0xFF, 0xFF],
        ] {
            for id in [ATT_MESSAGE_PROPS, ATT_RECIPIENT_TABLE] {
                let bytes = stream(&[attribute(1, id, properties)]);
                assert!(parse_tnef(&bytes).is_err(), "{properties:?}");
            }
        }
    }

    /// A property of type `ty` and a value of four bytes, which may be read
    /// as the next property's tag.
    fn typed(id: u16, ty: u16) -> Vec<u8> {
        [&ty.to_le_bytes()[..], &id.to_le_bytes(), &[1, 0, 0, 0]].concat()
    }

    #[test]
    fn a_placeholder_property_is_passed_over() {
        let null = [1u16.to_le_bytes(), 0x6740u16.to_le_bytes()].concat();
        let bytes = stream(&[
            attribute(
                1,
                ATT_MESSAGE_PROPS,
                &list(&[
                    null.clone(),
                    text(SUBJECT, "Budget"),
                    sized(RTF_COMPRESSED, BINARY, &rtf("{\\rtf1 Approved.\\par}")),
                ]),
            ),
            opens_file(),
            attribute(2, ATT_ATTACH_DATA, b"a,b\n"),
            attribute(
                2,
                ATT_ATTACHMENT_PROPS,
                &list(&[null, text(ATTACH_LONG_FILENAME, "figures.csv")]),
            ),
        ]);
        let email = parse(&bytes).unwrap();
        assert_eq!(email.info.title.as_deref(), Some("Budget"));
        assert_eq!(email.elements[1].text, "Approved.");
        assert_eq!(email.attachments.len(), 1);
        assert_eq!(
            email.attachments[0].info.filename.as_deref(),
            Some("figures.csv")
        );
        assert!(email.left_out.is_empty(), "{:?}", email.left_out);
        // It holds no value: a code page it stands for is none, and the
        // HTML is read in the charset it shows.
        let null_cpid = [1u16.to_le_bytes(), INTERNET_CPID.to_le_bytes()].concat();
        let html = "<html><body><p>Grüße</p></body></html>";
        let props = list(&[null_cpid, sized(HTML, BINARY, html.as_bytes())]);
        let email = parse(&stream(&[attribute(1, ATT_MESSAGE_PROPS, &props)])).unwrap();
        assert_eq!(email.elements[0].text, "Grüße");
        // A list of them the format has not: four billion would be no
        // bytes, read in no time, and are passed over as a type of no
        // known length.
        let many = [&[1, 0, 0, 0, 1, 0x10, 0x37, 0][..], &[0xFF; 4]].concat();
        let email = parse(&stream(&[attribute(1, ATT_MESSAGE_PROPS, &many)])).unwrap();
        assert_eq!(email.left_out.len(), 1);
        assert!(
            email.left_out[0].contains("type 0x1001"),
            "{:?}",
            email.left_out
        );
    }

    #[test]
    fn properties_past_one_of_a_type_of_no_known_length_are_said_and_the_rest_read() {
        const SERVER_ID: u16 = 0x00FB;
        let said = |what: &str, ty: u16| {
            format!(
                "{what} from one of type {ty:#06X} on (the format does not say how long \
                 a value of that type is)"
            )
        };
        let recipient = |name, more: Vec<u8>| list(&[text(DISPLAY_NAME, name), more]);
        let bytes = stream(&[
            attribute(
                1,
                ATT_MESSAGE_PROPS,
                &list(&[
                    text(SUBJECT, "Budget"),
                    sized(RTF_COMPRESSED, BINARY, &rtf("{\\rtf1 Approved.\\par}")),
                    typed(0x6740, SERVER_ID),
                    text(SENDER_NAME, "Lena Holt"),
                ]),
            ),
            attribute(
                1,
                ATT_RECIPIENT_TABLE,
                &[
                    2u32.to_le_bytes().to_vec(),
                    // Its tag alone: were the rows not counted, the next would
                    // be read from where it stops.
                    recipient("Kai Moreno", typed(0x0FFF, 0x0000)[..4].to_vec()),
                    recipient("Ops Team", long(RECIPIENT_TYPE, 2)),
                ]
                .concat(),
            ),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"FIGURES.CSV\0"),
            attribute(2, ATT_ATTACH_DATA, b"a,b\n"),
            attribute(
                2,
                ATT_ATTACHMENT_PROPS,
                &list(&[
                    typed(0x0FF9, 0x1077),
                    text(ATTACH_LONG_FILENAME, "figures.csv"),
                ]),
            ),
            opens_file(),
            attribute(2, ATT_ATTACH_TITLE, b"plan.txt\0"),
            attribute(2, ATT_ATTACH_DATA, b"Plan"),
        ]);
        let email = parse(&bytes).unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        // What comes before it is read, in its list, and its other lists.
        assert_eq!(head.subject.as_deref(), Some("Budget"));
        assert!(head.from.is_empty());
        assert_eq!(email.elements[1].text, "Approved.");
        // The recipient it is in is read as far as it goes, and those after
        // it are not found.
        let to: Vec<_> = head.to.iter().map(|m| m.name.as_deref()).collect();
        assert_eq!(to, [Some("Kai Moreno")]);
        assert!(head.cc.is_empty());
        let files: Vec<_> = (email.attachments.iter())
            .map(|a| (a.info.filename.as_deref().unwrap(), a.bytes.as_slice()))
            .collect();
        assert_eq!(
            files,
            [("FIGURES.CSV", &b"a,b\n"[..]), ("plan.txt", b"Plan")]
        );
        assert_eq!(
            email.left_out,
            [
                said("the message's properties", SERVER_ID),
                "a recipient's properties from one of type 0x0000 on, and every \
                 recipient after it (the format does not say how long a value of \
                 that type is)"
                    .to_string(),
                format!("attachment FIGURES.CSV: {}", said("its properties", 0x1077)),
            ]
        );

        // In a message attached whole, as in it, said in the outer one.
        let object = [&IID_MESSAGE[..], &bytes].concat();
        let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
        let outer = parse(&stream(&[
            attribute(1, ATT_BODY, b"Forwarded."),
            opens_file(),
            attribute(2, ATT_ATTACHMENT_PROPS, &properties),
        ]))
        .unwrap();
        assert_eq!(outer.attachments.len(), 1);
        assert_eq!(
            outer.left_out[0],
            format!(
                "in Budget.eml: {}",
                said("the message's properties", SERVER_ID)
            )
        );
        assert_eq!(outer.left_out.len(), 3);
    }

    #[test]
    fn what_messages_attached_deep_leave_out_is_said_in_a_bounded_list() {
        // Four messages each attached in the one before, each with a
        // subject of 2,000 characters; the last carries 500 files, each
        // with a property of no known length. Each subject prefixed whole
        // to each note of the messages in it made 8.1 MB of notes from
        // 44 KB; a subject of 50,000 characters over 20,000 files, 2 GB.
        const SERVER_ID: u16 = 0x00FB;
        let subject = |d: usize| format!("{d}{}", "s".repeat(2_000));
        let file = [
            opens_file(),
            attribute(2, ATT_ATTACHMENT_PROPS, &list(&[typed(0x6740, SERVER_ID)])),
        ]
        .concat();
        let mut inner = stream(
            &[
                vec![attribute(
                    1,
                    ATT_MESSAGE_PROPS,
                    &list(&[text(SUBJECT, &subject(4))]),
                )],
                vec![file; 500],
            ]
            .concat(),
        );
        for d in (0..4).rev() {
            let object = [&IID_MESSAGE[..], &inner].concat();
            inner = stream(&[
                attribute(1, ATT_MESSAGE_PROPS, &list(&[text(SUBJECT, &subject(d))])),
                opens_file(),
                attribute(
                    2,
                    ATT_ATTACHMENT_PROPS,
                    &list(&[sized(ATTACH_DATA, OBJECT, &object)]),
                ),
            ]);
        }
        let email = parse(&inner).unwrap();
        let said: usize = email.left_out.iter().map(String::len).sum();
        assert_eq!(email.left_out.len(), mapi::MAX_NOTES + 1, "{said} bytes");
        assert!(said < 30_000, "{said} bytes");
        // The first notes, each naming the messages it is in by the start
        // of their subjects, then how many more there are in all.
        let note = &email.left_out[0];
        assert!(
            note.starts_with(&format!("in 1{}….eml: in 2", "s".repeat(99)))
                && note.ends_with("attachment with no name: its properties from one of type 0x00FB on (the format does not say how long a value of that type is)"),
            "{note}"
        );
        // Two notes a file: the property, and the file it does not hold.
        assert_eq!(
            email.left_out[mapi::MAX_NOTES],
            format!("and {} more", 2 * 500 - mapi::MAX_NOTES)
        );
    }

    #[test]
    fn messages_attached_in_rich_text_leave_the_budget_to_the_body() {
        // Twenty paragraphs, about 45 KB of the budget read.
        let body = |what: &str| {
            let paragraphs = format!("{what}\\par ").repeat(20);
            sized(
                RTF_COMPRESSED,
                BINARY,
                &rtf(&format!("{{\\rtf1 {paragraphs}}}")),
            )
        };
        let forwarded = |n: usize| {
            let inner = stream(&[attribute(
                1,
                ATT_MESSAGE_PROPS,
                &list(&[text(SUBJECT, &format!("Report {n}")), body("Figures.")]),
            )]);
            let object = [&IID_MESSAGE[..], &inner].concat();
            let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
            [
                opens_file(),
                attribute(2, ATT_ATTACHMENT_PROPS, &properties),
            ]
            .concat()
        };
        let mut attributes = vec![attribute(1, ATT_MESSAGE_PROPS, &list(&[body("Approved.")]))];
        attributes.extend((0..10).map(forwarded));
        let bytes = stream(&attributes);
        // Room for two bodies at once, not for eleven.
        let email = fluree_doc_model::budget::within(128 << 10, || parse(&bytes)).unwrap();
        assert!(email.left_out.is_empty(), "{:?}", email.left_out);
        assert_eq!(email.elements.len(), 20);
        assert!(email.elements.iter().all(|e| e.text == "Approved."));
        assert_eq!(email.attachments.len(), 10);
        for a in &email.attachments {
            let inner = parse(&a.bytes).unwrap();
            assert_eq!(inner.elements.last().unwrap().text, "Figures.");
        }
    }

    #[test]
    fn messages_attached_with_text_merged_down_are_held_to_the_budget() {
        // A value merged down a table is copied on every row it covers:
        // 3.8 KB of RTF make 36 KB of text, and an `.eml` of 50 KB.
        let value = "Quarterly figures ".repeat(20);
        let rows = "\\trowd\\clvmrg\\cellx1000 \\cell\\row ".repeat(100);
        let body = rtf(&format!(
            "{{\\rtf1\\trowd\\clvmgf\\cellx1000 {value}\\cell\\row {rows}}}"
        ));
        let forwarded = |n: usize| {
            let inner = stream(&[attribute(
                1,
                ATT_MESSAGE_PROPS,
                &list(&[
                    text(SUBJECT, &format!("Report {n}")),
                    sized(RTF_COMPRESSED, BINARY, &body),
                ]),
            )]);
            let object = [&IID_MESSAGE[..], &inner].concat();
            let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
            [
                opens_file(),
                attribute(2, ATT_ATTACHMENT_PROPS, &properties),
            ]
            .concat()
        };
        let mut attributes = vec![attribute(1, ATT_BODY, b"Outer.")];
        attributes.extend((0..30).map(forwarded));
        let bytes = stream(&attributes);
        const BUDGET: usize = 1 << 20;
        let email = fluree_doc_model::budget::within(BUDGET as u64, || parse(&bytes)).unwrap();
        // Thirty would hold 1.5 MB.
        let kept: usize = email.attachments.iter().map(|a| a.bytes.len()).sum();
        assert!(kept <= BUDGET, "{kept} bytes kept");
        assert_eq!(email.attachments.len(), 30);
        assert_eq!(email.elements.last().unwrap().text, "Outer.");
        // Those read are read whole, each row its copy of the value; those
        // past the budget lose their body, and say so.
        let figures = |a: &crate::AttachedFile| -> usize {
            let inner = parse(&a.bytes).unwrap();
            inner
                .elements
                .iter()
                .map(|e| e.text.matches("Quarterly figures").count())
                .sum()
        };
        let read: Vec<usize> = email.attachments.iter().map(figures).collect();
        assert!(read.iter().all(|&n| n == 0 || n == 20 * 101), "{read:?}");
        let unread = read.iter().filter(|&&n| n == 0).count();
        assert!((1..30).contains(&unread), "{read:?}");
        // The first said, the rest counted.
        let said = unread.min(mapi::MAX_NOTES);
        let mut notes = email.left_out.clone();
        if unread > said {
            assert_eq!(notes.pop(), Some(format!("and {} more", unread - said)));
        }
        assert_eq!(notes.len(), said, "{notes:?}");
        for said in &notes {
            assert!(
                said.starts_with("in Report ") && said.contains(".eml: the body ("),
                "{said}"
            );
        }
    }

    /// A message whose RTF body holds a value merged down a table of `rows`
    /// rows below it, 36 KB of text from 3.8 KB of RTF at 100, forwarding
    /// `fanout` messages of its kind, each `depth - 1` deep in turn; each
    /// named by its place, `L0.1.2`.
    fn forwarding(depth: usize, fanout: usize, rows: usize, name: &str) -> Vec<u8> {
        let value = "Quarterly figures ".repeat(20);
        let merged = "\\trowd\\clvmrg\\cellx1000 \\cell\\row ".repeat(rows);
        let body = rtf(&format!(
            "{{\\rtf1\\trowd\\clvmgf\\cellx1000 {value}\\cell\\row {merged}}}"
        ));
        let mut attributes = vec![attribute(
            1,
            ATT_MESSAGE_PROPS,
            &list(&[text(SUBJECT, name), sized(RTF_COMPRESSED, BINARY, &body)]),
        )];
        for k in 0..if depth > 0 { fanout } else { 0 } {
            let inner = forwarding(depth - 1, fanout, rows, &format!("{name}.{k}"));
            let object = [&IID_MESSAGE[..], &inner].concat();
            let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
            attributes.push(opens_file());
            attributes.push(attribute(2, ATT_ATTACHMENT_PROPS, &properties));
        }
        stream(&attributes)
    }

    /// Of `email` and the messages attached in it, at any depth: how many
    /// are kept, and how many of those with their body read. Files are not
    /// counted.
    fn kept(email: &crate::Email) -> (usize, usize) {
        let read = email
            .elements
            .iter()
            .any(|e| e.text.contains("Quarterly figures"));
        let mut kept = (1, usize::from(read));
        let messages = |a: &&crate::AttachedFile| a.info.content_type == "message/rfc822";
        for a in email.attachments.iter().filter(messages) {
            let (messages, bodies) = self::kept(&crate::parse(&a.bytes).unwrap());
            kept = (kept.0 + messages, kept.1 + bodies);
        }
        kept
    }

    #[test]
    fn a_message_forwarding_in_rich_text_is_not_refused_for_what_it_forwards() {
        // Five messages forwarded each in the one before, all in rich text,
        // the outer one too. Each `.eml` stays spent while it is held.
        let bytes = forwarding(5, 1, 100, "L0");
        // The outer body takes 958 KB of this: made first, it leaves the
        // others no room to read theirs, and they are kept without it. Read
        // after them, as it was, it found none, and the message was refused.
        let email = fluree_doc_model::budget::within(1 << 20, || parse(&bytes)).unwrap();
        assert_eq!(kept(&email), (6, 1));
        assert_eq!(email.left_out.len(), 5, "{:?}", email.left_out);
        assert!(email.left_out[0].starts_with("in L0.0.eml: the body ("));
        // Room for the six bodies and the `.eml`s: all read.
        let email = fluree_doc_model::budget::within(3 << 20, || parse(&bytes)).unwrap();
        assert!(email.left_out.is_empty(), "{:?}", email.left_out);
        assert_eq!(kept(&email), (6, 6));
    }

    /// A message of a short plain body, with a file of `file` bytes unless
    /// none, forwarding two of its kind, each `depth - 1` deep in turn, each
    /// named by its place as [`forwarding`]'s are.
    fn alike(depth: usize, file: usize, name: &str) -> Vec<u8> {
        let body = format!("Quarterly figures {}", "x".repeat(182));
        let mut attributes = vec![attribute(
            1,
            ATT_MESSAGE_PROPS,
            &list(&[text(SUBJECT, name), text(mapi::BODY, &body)]),
        )];
        for k in 0..if depth > 0 { 2 } else { 0 } {
            let inner = alike(depth - 1, file, &format!("{name}.{k}"));
            let object = [&IID_MESSAGE[..], &inner].concat();
            let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
            attributes.push(opens_file());
            attributes.push(attribute(2, ATT_ATTACHMENT_PROPS, &properties));
        }
        if file > 0 {
            let properties = list(&[text(ATTACH_LONG_FILENAME, "scan.bin")]);
            attributes.push(opens_file());
            attributes.push(attribute(2, ATT_ATTACH_DATA, &vec![7u8; file]));
            attributes.push(attribute(2, ATT_ATTACHMENT_PROPS, &properties));
        }
        stream(&attributes)
    }

    /// What a message attached whole holds is kept as it is met while it
    /// fits, and none is read whole and then left out with all it holds. So
    /// a larger budget can keep fewer messages only by what it keeps in
    /// their place, an early file or a message deeper down, each held in the
    /// `.eml` of every message above it. Of a tree whose messages are alike
    /// it keeps at least three quarters as many, and as many of their
    /// bodies, as any smaller one where they carry no file, and two fifths
    /// where each carries one: the least measured, four to eight deep over
    /// budgets a tenth apart, were 80.6% and 42.9%. Of any tree it is not so: a
    /// message forwarding one with a file of 300 KB, then 40 each with a
    /// body of 19 KB, keeps 21 of their bodies under 704 KiB, the file left
    /// out, and 9 under 720 KiB, the file kept.
    #[test]
    fn a_larger_budget_keeps_no_far_fewer_messages_nor_bodies_of_a_tree_of_alike_messages() {
        for (tree, bytes, messages, (least, of)) in [
            ("rich, 5 deep", forwarding(5, 2, 20, "L0"), 63, (3, 4)),
            ("plain, 6 deep", alike(6, 0, "L0"), 127, (3, 4)),
            ("plain, 8 deep", alike(8, 0, "L0"), 511, (3, 4)),
            ("files, 6 deep", alike(6, 4_096, "L0"), 127, (2, 5)),
            ("files, 8 deep", alike(8, 4_096, "L0"), 511, (2, 5)),
        ] {
            let mut most = (0, 0);
            for kib in [256, 384, 512, 768, 1024, 1536, 2048, 3072, 4096, 6144] {
                let at = format!("{tree}, {kib} KiB");
                let budget = kib << 10;
                let email = fluree_doc_model::budget::within(budget, || parse(&bytes)).unwrap();
                let held: usize = email.attachments.iter().map(|a| a.bytes.len()).sum();
                assert!(held as u64 <= budget, "{at}: {held} bytes held");
                let left_out = &email.left_out;
                let late = left_out.iter().find(|n| n.contains("left out: with it"));
                assert_eq!(late, None, "{at}: read, then left out");
                let now = kept(&email);
                assert!(
                    of * now.0 >= least * most.0 && of * now.1 >= least * most.1,
                    "{at}: {now:?} after {most:?}"
                );
                // What is not kept is said.
                let whole = now == (messages, messages);
                assert!(whole || !left_out.is_empty(), "{at}: {now:?}");
                most = (most.0.max(now.0), most.1.max(now.1));
                if left_out.is_empty() {
                    break;
                }
            }
            // Room for all but the largest, of 5 MB in the files it holds.
            if tree != "files, 8 deep" {
                assert_eq!(most, (messages, messages), "{tree}");
            }
        }
    }

    #[test]
    fn messages_forwarded_side_by_side_are_each_held_at_their_size_once_written() {
        // Ten of 100 KB of text, each an `.eml` of 137 KB that grows no
        // more: held at what was spent ahead for it, the last would find no
        // room.
        let forwarded = |n: usize| {
            let inner = stream(&[attribute(
                1,
                ATT_MESSAGE_PROPS,
                &list(&[
                    text(SUBJECT, &format!("Report {n}")),
                    text(mapi::BODY, &"x".repeat(100_000)),
                ]),
            )]);
            let object = [&IID_MESSAGE[..], &inner].concat();
            let properties = list(&[sized(ATTACH_DATA, OBJECT, &object)]);
            [
                opens_file(),
                attribute(2, ATT_ATTACHMENT_PROPS, &properties),
            ]
            .concat()
        };
        let bytes = stream(&(0..10).map(forwarded).collect::<Vec<_>>());
        let email = fluree_doc_model::budget::within(1_600_000, || parse(&bytes)).unwrap();
        assert!(email.left_out.is_empty(), "{:?}", email.left_out);
        assert_eq!(email.attachments.len(), 10);
    }

    #[test]
    fn a_file_a_forwarded_message_carries_is_spent_as_its_eml_holds_it() {
        let inner = stream(&[
            attribute(1, ATT_MESSAGE_PROPS, &list(&[text(SUBJECT, "Scan")])),
            opens_file(),
            attribute(2, ATT_ATTACH_DATA, &vec![7u8; 600_000]),
            attribute(
                2,
                ATT_ATTACHMENT_PROPS,
                &list(&[text(ATTACH_LONG_FILENAME, "scan.tif")]),
            ),
        ]);
        let object = [&IID_MESSAGE[..], &inner].concat();
        let bytes = stream(&[
            attribute(1, ATT_BODY, b"Forwarded."),
            opens_file(),
            attribute(
                2,
                ATT_ATTACHMENT_PROPS,
                &list(&[sized(ATTACH_DATA, OBJECT, &object)]),
            ),
        ]);
        // In base64 in its message's `.eml`, then held with it while the
        // file is too: 1.4 MB.
        let email = fluree_doc_model::budget::within(1 << 20, || parse(&bytes)).unwrap();
        let forwarded = parse(&email.attachments[0].bytes).unwrap();
        assert!(forwarded.attachments.is_empty());
        assert_eq!(email.left_out.len(), 1, "{:?}", email.left_out);
        assert!(
            email.left_out[0].starts_with("in Scan.eml: attachment scan.tif (its .eml would hold"),
            "{}",
            email.left_out[0]
        );
        let email = fluree_doc_model::budget::within(2 << 20, || parse(&bytes)).unwrap();
        assert!(email.left_out.is_empty(), "{:?}", email.left_out);
        let forwarded = parse(&email.attachments[0].bytes).unwrap();
        assert_eq!(forwarded.attachments[0].bytes.len(), 600_000);
    }

    fn parse_tnef(bytes: &[u8]) -> Result<crate::Email, EmailError> {
        crate::assemble(read(bytes, Reading::Elements)?)
    }

    #[test]
    fn reading_takes_time_in_step_with_the_file() {
        use fluree_doc_model::scaling::assert_linear;
        let recipients = |n: usize| {
            let row = list(&[text(DISPLAY_NAME, "A")]);
            let rows = [(n as u32).to_le_bytes().to_vec(), row.repeat(n)].concat();
            stream(&[attribute(1, ATT_RECIPIENT_TABLE, &rows)])
        };
        let files = |n: usize| {
            let file = [opens_file(), attribute(2, ATT_ATTACH_DATA, b"x")].concat();
            stream(&[file.repeat(n)])
        };
        assert_linear("recipients", 20_000, recipients, |b| {
            parse(b).unwrap();
        });
        assert_linear("files", 5_000, files, |b| {
            parse(b).unwrap();
        });
    }
}
