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
use crate::{date, EmailError, Read};
use encoding_rs::Encoding;
use std::borrow::Cow;
use std::collections::HashMap;

const SIGNATURE: [u8; 4] = [0x78, 0x9F, 0x3E, 0x22];

// Attributes: their number, under the type of their value.
const ATT_FROM: u32 = 0x0000_8000;
const ATT_SUBJECT: u32 = 0x0001_8004;
const ATT_DATE_SENT: u32 = 0x0003_8005;
const ATT_BODY: u32 = 0x0002_800C;
const ATT_ATTACH_DATA: u32 = 0x0006_800F;
const ATT_ATTACH_TITLE: u32 = 0x0001_8010;
/// Opens each file's attributes.
const ATT_ATTACH_REND_DATA: u32 = 0x0006_9002;
const ATT_MESSAGE_PROPS: u32 = 0x0006_9003;
const ATT_RECIPIENT_TABLE: u32 = 0x0006_9004;
const ATT_ATTACHMENT_PROPS: u32 = 0x0006_9005;
const ATT_OEM_CODEPAGE: u32 = 0x0006_9007;

/// The interface an attached message is stored under (`IID_IMessage`).
const IID_MESSAGE: [u8; 16] = [
    0x07, 0x03, 0x02, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46,
];

pub fn is_tnef(bytes: &[u8]) -> bool {
    bytes.starts_with(&SIGNATURE)
}

pub fn read(bytes: &[u8]) -> Result<Read, EmailError> {
    let m = Object::message(bytes)
        .ok_or_else(|| EmailError::Msg("it is cut short or damaged".into()))?;
    Ok(Read::of(&m, "tnef"))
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

/// The attributes of a stream, `(number, value)`. `None` where one runs past
/// its end, or there is none. The checksum after each is not checked: what it would refuse is
/// still the only copy of the message. Bytes after the last, as a gateway
/// pads the file, are no attribute.
fn attributes(bytes: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    // The signature, then a key a file is named by, of no use here.
    let mut r = Reader(bytes.get(6..)?);
    let mut out = Vec::new();
    while let [1 | 2, ..] = r.0 {
        r.take(1)?;
        let id = r.u32()?;
        let len = r.u32()? as usize;
        out.push((id, r.take(len)?));
        r.take(2)?;
    }
    (!out.is_empty()).then_some(out)
}

/// A message, a recipient or a file, as its properties.
struct Object<'a> {
    fixed: HashMap<u16, [u8; 8]>,
    /// The values that state their length, by id and type.
    sized: HashMap<(u16, u16), &'a [u8]>,
    codepage: &'static Encoding,
    /// A message's recipients, a list of properties each.
    recipients: Reader<'a>,
    /// A message's files, the attributes of each.
    files: Vec<Vec<(u32, &'a [u8])>>,
}

impl<'a> Object<'a> {
    fn new(codepage: &'static Encoding) -> Self {
        Object {
            fixed: HashMap::new(),
            sized: HashMap::new(),
            codepage,
            recipients: Reader(&[]),
            files: Vec::new(),
        }
    }

    /// The message a whole stream holds.
    fn message(bytes: &'a [u8]) -> Option<Self> {
        if !is_tnef(bytes) {
            return None;
        }
        let attributes = attributes(bytes)?;
        let first = |id| attributes.iter().find(|a| a.0 == id).map(|a| a.1);
        let codepage = first(ATT_OEM_CODEPAGE)
            .and_then(|b| Reader(b).u32())
            .map_or(encoding_rs::WINDOWS_1252, mapi::encoding);
        let mut m = Object::new(codepage);
        for (id, value) in attributes {
            match id {
                ATT_MESSAGE_PROPS => m.properties(&mut Reader(value))?,
                ATT_RECIPIENT_TABLE => {
                    // Read through once for the damage a later reading of
                    // them, one at a time, could only pass over.
                    let mut rows = Reader(value);
                    for _ in 0..rows.u32()? {
                        Object::new(codepage).properties(&mut rows)?;
                    }
                    m.recipients = Reader(&value[4..]);
                }
                ATT_ATTACH_REND_DATA => m.files.push(Vec::new()),
                ATT_ATTACH_DATA | ATT_ATTACH_TITLE | ATT_ATTACHMENT_PROPS => {
                    if let Some(file) = m.files.last_mut() {
                        file.push((id, value));
                    }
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
        // A file damaged is the whole refused, as a recipient is.
        let files = m.files.iter();
        files
            .map(|f| Object::file(f, codepage))
            .collect::<Option<Vec<_>>>()?;
        Some(m)
    }

    /// The file `attributes` describe.
    fn file(attributes: &[(u32, &'a [u8])], codepage: &'static Encoding) -> Option<Self> {
        let mut f = Object::new(codepage);
        for &(id, value) in attributes {
            match id {
                ATT_ATTACH_DATA => f.legacy(ATTACH_DATA, BINARY, value),
                ATT_ATTACH_TITLE => f.legacy(ATTACH_FILENAME, STRING8, value),
                _ => f.properties(&mut Reader(value))?,
            }
        }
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

    /// Read a list of properties. `None` where it is cut short, or holds a
    /// type of value the format does not have, whose length nothing says.
    fn properties(&mut self, r: &mut Reader<'a>) -> Option<()> {
        for _ in 0..r.u32()? {
            let (ty, id) = (r.u16()?, r.u16()?);
            let named = id >= 0x8000;
            if named {
                // The set it belongs to, then its number or its name.
                r.take(16)?;
                match r.u32()? {
                    0 => r.take(4)?,
                    _ => r.sized()?,
                };
            }
            let many = ty & 0x1000 != 0;
            let ty = ty & !0x1000;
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
                _ => return None,
            };
            if many {
                for _ in 0..r.u32()? {
                    r.take(size)?;
                }
                continue;
            }
            let value = r.take(size)?;
            if size <= 8 && !named {
                let mut v = [0u8; 8];
                v[..size].copy_from_slice(value);
                self.fixed.insert(id, v);
            }
        }
        Some(())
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

    fn codepage(&self) -> &'static Encoding {
        self.codepage
    }

    fn recipients(&self) -> impl Iterator<Item = Self> {
        let (mut rows, codepage) = (Reader(self.recipients.0), self.codepage);
        std::iter::from_fn(move || {
            let mut row = Object::new(codepage);
            row.properties(&mut rows).map(|()| row)
        })
    }

    fn attachments(&self) -> impl Iterator<Item = Self> {
        let codepage = self.codepage;
        self.files
            .iter()
            .filter_map(move |f| Object::file(f, codepage))
    }

    fn embedded(&self) -> Option<Self> {
        let object = self.sized.get(&(ATTACH_DATA, OBJECT))?;
        Object::message(object.strip_prefix(&IID_MESSAGE)?)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{parse, Format};

    /// An attribute at `level` (1 a message's, 2 a file's).
    fn attribute(level: u8, id: u32, value: &[u8]) -> Vec<u8> {
        let mut v = vec![level];
        v.extend(id.to_le_bytes());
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
            attribute(1, 0x0008_9006, &[0, 0, 1, 0]),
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

    #[test]
    fn a_stream_cut_short_is_refused_and_none_panics() {
        let bytes = sample();
        let mut read = 0;
        for end in 0..bytes.len() {
            read += usize::from(parse_tnef(&bytes[..end]).is_ok());
        }
        // Between two attributes, nothing says more was to come.
        assert_eq!(read, 12);
        assert!(matches!(
            parse(&bytes[..bytes.len() - 40]),
            Err(EmailError::Msg(_))
        ));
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
            // A type of value the format does not have.
            &[1, 0, 0, 0, 0x77, 0, 0x37, 0, 0, 0, 0, 0],
        ] {
            for id in [ATT_MESSAGE_PROPS, ATT_RECIPIENT_TABLE] {
                let bytes = stream(&[attribute(1, id, properties)]);
                assert!(parse_tnef(&bytes).is_err(), "{properties:?}");
            }
        }
    }

    fn parse_tnef(bytes: &[u8]) -> Result<crate::Email, EmailError> {
        crate::assemble(read(bytes)?)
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
