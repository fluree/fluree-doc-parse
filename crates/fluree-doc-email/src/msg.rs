//! Outlook's `.msg`: an OLE compound file that holds a message as its MAPI
//! properties, one stream each, with a storage per recipient and per
//! attachment ([MS-OXMSG]).
//!
//! A message Outlook received keeps its internet header in the transport
//! headers property, which is the most complete account of who sent it to
//! whom, when, and in reply to what. One it sent or drafted has none, and
//! is read from the properties instead.

use crate::mapi::{self, Properties, ATTACH_DATA, INTERNET_CPID, MESSAGE_CODEPAGE, OBJECT};
use crate::{EmailError, Read, Reading};
use cfb::CompoundFile;
use encoding_rs::Encoding;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Cursor, Read as _};

const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

type Cf<'a> = CompoundFile<Cursor<&'a [u8]>>;

pub fn is_compound(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAGIC)
}

/// A compound file with a message's property stream at its root.
pub fn is_msg(bytes: &[u8]) -> bool {
    is_compound(bytes)
        && CompoundFile::open(Cursor::new(bytes)).is_ok_and(|cf| {
            cf.is_stream("/__properties_version1.0")
                && cf
                    .read_root_storage()
                    .any(|e| e.name().starts_with("__substg1.0_"))
        })
}

pub fn read(bytes: &[u8], reading: Reading) -> Result<Read, EmailError> {
    let cf = CompoundFile::open(Cursor::new(bytes)).map_err(|e| EmailError::Msg(e.to_string()))?;
    if !cf.is_stream("/__properties_version1.0") {
        return Err(EmailError::Msg("no message properties".into()));
    }
    let cf = RefCell::new(cf);
    Ok(Read::of(
        &Store::open(&cf, String::new(), 32, None),
        "msg",
        reading,
    ))
}

/// A storage's streams and fixed-size properties, read on demand.
struct Store<'c, 'a> {
    cf: &'c RefCell<Cf<'a>>,
    dir: String,
    /// Fixed-size properties by id: the 8 value bytes.
    fixed: HashMap<u16, [u8; 8]>,
    codepage: &'static Encoding,
}

impl<'c, 'a> Store<'c, 'a> {
    /// `header_len` is the property stream's header: 32 bytes at the root,
    /// 24 in an embedded message, 8 for a recipient or an attachment.
    fn open(
        cf: &'c RefCell<Cf<'a>>,
        dir: String,
        header_len: usize,
        codepage: Option<&'static Encoding>,
    ) -> Self {
        let mut fixed = HashMap::new();
        if let Some(b) = stream(cf, &format!("{dir}/__properties_version1.0")) {
            for rec in b.get(header_len..).unwrap_or(&[]).chunks_exact(16) {
                let tag = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
                let mut value = [0u8; 8];
                value.copy_from_slice(&rec[8..16]);
                fixed.insert((tag >> 16) as u16, value);
            }
        }
        let own = [MESSAGE_CODEPAGE, INTERNET_CPID]
            .iter()
            .find_map(|id| fixed.get(id))
            .map(|v| mapi::encoding(u32::from_le_bytes([v[0], v[1], v[2], v[3]])));
        Store {
            cf,
            dir,
            fixed,
            codepage: own.or(codepage).unwrap_or(encoding_rs::WINDOWS_1252),
        }
    }

    /// The storages directly under this one whose names start `prefix`, a
    /// recipient's or an attachment's each.
    fn children(&self, prefix: &str) -> impl Iterator<Item = Self> {
        let dir = if self.dir.is_empty() { "/" } else { &self.dir };
        let mut out: Vec<String> = self
            .cf
            .borrow()
            .read_storage(dir)
            .map(|entries| {
                entries
                    .filter(|e| e.is_storage() && e.name().starts_with(prefix))
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        let (cf, codepage) = (self.cf, self.codepage);
        out.into_iter()
            .map(move |dir| Store::open(cf, dir, 8, Some(codepage)))
    }
}

impl Properties for Store<'_, '_> {
    fn sized(&self, id: u16, ty: u16) -> Option<Cow<'_, [u8]>> {
        stream(
            self.cf,
            &format!("{}/__substg1.0_{id:04X}{ty:04X}", self.dir),
        )
        .map(Cow::Owned)
    }

    fn fixed(&self, id: u16) -> Option<[u8; 8]> {
        self.fixed.get(&id).copied()
    }

    fn codepage(&self) -> &'static Encoding {
        self.codepage
    }

    fn recipients(&self) -> impl Iterator<Item = Self> {
        self.children("__recip_version1.0_")
    }

    fn attachments(&self) -> impl Iterator<Item = Self> {
        self.children("__attach_version1.0_")
    }

    fn embedded(&self) -> Option<Self> {
        let dir = format!("{}/__substg1.0_{ATTACH_DATA:04X}{OBJECT:04X}", self.dir);
        let is_storage = self.cf.borrow().is_storage(&dir);
        is_storage.then(|| Store::open(self.cf, dir, 24, None))
    }
}

fn stream(cf: &RefCell<Cf>, path: &str) -> Option<Vec<u8>> {
    let mut s = cf.borrow_mut().open_stream(path).ok()?;
    let mut out = Vec::new();
    s.read_to_end(&mut out).ok()?;
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mapi::{CLIENT_SUBMIT_TIME, RECIPIENT_TYPE};
    use std::io::Write as _;

    /// `PidTagAttachMethod`, and its value for a message attached whole.
    const ATTACH_METHOD: u16 = 0x3705;
    const ATTACH_EMBEDDED_MSG: u32 = 5;

    /// A property stream entry: tag (type | id << 16), flags, 8 value bytes.
    fn prop(id: u16, ty: u16, value: u64) -> Vec<u8> {
        let mut v = (u32::from(id) << 16 | u32::from(ty)).to_le_bytes().to_vec();
        v.extend(6u32.to_le_bytes());
        v.extend(value.to_le_bytes());
        v
    }

    fn put(cf: &mut CompoundFile<Cursor<Vec<u8>>>, path: &str, bytes: &[u8]) {
        cf.create_stream(path).unwrap().write_all(bytes).unwrap();
    }

    fn unicode(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// A small Outlook message built the way Outlook lays one out: a sent
    /// item with no transport headers, two recipients, a PDF and a message
    /// attached whole.
    pub fn sample() -> Vec<u8> {
        let mut cf = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        let mut root = vec![0u8; 32];
        root.extend(prop(CLIENT_SUBMIT_TIME, 0x0040, 134_287_876_800_000_000));
        put(&mut cf, "/__properties_version1.0", &root);
        put(&mut cf, "/__substg1.0_0037001F", &unicode("RE: Budget"));
        put(&mut cf, "/__substg1.0_0C1A001F", &unicode("Lena Holt"));
        put(
            &mut cf,
            "/__substg1.0_5D01001F",
            &unicode("lena@example.com"),
        );
        put(
            &mut cf,
            "/__substg1.0_1000001F",
            &unicode("Approved.\r\n\r\nFrom: Kai Moreno <kai@example.com>\r\nSent: Thursday, July 16, 2026 8:42 AM\r\nSubject: Budget\r\n\r\nCan you approve it?\r\n"),
        );
        for (i, (name, addr, kind)) in [
            ("Kai Moreno", "kai@example.com", 1u64),
            ("Ops Team", "ops@example.com", 2),
        ]
        .iter()
        .enumerate()
        {
            let dir = format!("/__recip_version1.0_#{i:08X}");
            cf.create_storage(&dir).unwrap();
            let mut p = vec![0u8; 8];
            p.extend(prop(RECIPIENT_TYPE, 0x0003, *kind));
            put(&mut cf, &format!("{dir}/__properties_version1.0"), &p);
            put(
                &mut cf,
                &format!("{dir}/__substg1.0_3001001F"),
                &unicode(name),
            );
            put(
                &mut cf,
                &format!("{dir}/__substg1.0_39FE001F"),
                &unicode(addr),
            );
        }
        let a0 = "/__attach_version1.0_#00000000";
        cf.create_storage(a0).unwrap();
        let mut p = vec![0u8; 8];
        p.extend(prop(ATTACH_METHOD, 0x0003, 1));
        put(&mut cf, &format!("{a0}/__properties_version1.0"), &p);
        put(
            &mut cf,
            &format!("{a0}/__substg1.0_3707001F"),
            &unicode("budget.pdf"),
        );
        put(
            &mut cf,
            &format!("{a0}/__substg1.0_37010102"),
            b"%PDF-1.7 stand-in",
        );

        let a1 = "/__attach_version1.0_#00000001";
        cf.create_storage(a1).unwrap();
        let mut p = vec![0u8; 8];
        p.extend(prop(ATTACH_METHOD, 0x0003, u64::from(ATTACH_EMBEDDED_MSG)));
        put(&mut cf, &format!("{a1}/__properties_version1.0"), &p);
        let inner = format!("{a1}/__substg1.0_3701000D");
        cf.create_storage(&inner).unwrap();
        put(
            &mut cf,
            &format!("{inner}/__properties_version1.0"),
            &[0u8; 24],
        );
        put(
            &mut cf,
            &format!("{inner}/__substg1.0_0037001F"),
            &unicode("Kickoff"),
        );
        put(
            &mut cf,
            &format!("{inner}/__substg1.0_0C1A001F"),
            &unicode("Kai Moreno"),
        );
        put(
            &mut cf,
            &format!("{inner}/__substg1.0_1000001F"),
            &unicode("See you Tuesday."),
        );
        cf.flush().unwrap();
        cf.into_inner().into_inner()
    }

    #[test]
    fn an_outlook_message_reads_like_an_email() {
        let bytes = sample();
        assert!(is_msg(&bytes));
        let email = crate::parse(&bytes).unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.from[0].display(), "Lena Holt <lena@example.com>");
        assert_eq!(head.to[0].address.as_deref(), Some("kai@example.com"));
        assert_eq!(head.cc[0].name.as_deref(), Some("Ops Team"));
        assert_eq!(head.date.as_deref(), Some("2026-07-17T18:48:00Z"));
        assert!(email.elements[0]
            .text
            .contains("Date: Fri, 17 Jul 2026 18:48:00 +0000"));
        assert_eq!(email.elements[1].text, "Approved.");
        // The Outlook header block in the body opens the quoted message.
        let quoted = email.elements[2].message.as_deref().unwrap();
        assert!(quoted.quoted);
        assert_eq!(quoted.from[0].name.as_deref(), Some("Kai Moreno"));
        assert_eq!(email.elements[3].text, "Can you approve it?");
        assert_eq!(email.elements[0].provenance, "msg");

        assert_eq!(email.attachments.len(), 2);
        assert_eq!(
            email.attachments[0].info.filename.as_deref(),
            Some("budget.pdf")
        );
        assert_eq!(email.attachments[0].info.content_type, "application/pdf");
        assert_eq!(email.attachments[0].bytes, b"%PDF-1.7 stand-in");
        // The message attached whole comes back as an email of its own.
        let fwd = &email.attachments[1];
        assert_eq!(fwd.info.filename.as_deref(), Some("Kickoff.eml"));
        let inner = crate::parse(&fwd.bytes).unwrap();
        assert_eq!(inner.info.title.as_deref(), Some("Kickoff"));
        assert_eq!(inner.elements[1].text, "See you Tuesday.");
    }

    #[test]
    fn an_outlook_screenshot_is_drawn_where_its_body_marks_it() {
        let mut cf = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        put(&mut cf, "/__properties_version1.0", &[0u8; 32]);
        put(&mut cf, "/__substg1.0_0037001F", &unicode("Record"));
        put(&mut cf, "/__substg1.0_0C1A001F", &unicode("Lena Holt"));
        put(
            &mut cf,
            "/__substg1.0_1000001F",
            &unicode("The record:\r\n\r\n[cid:image001.png@01DC0000.00000000]\r\n\r\nLena\r\n"),
        );
        let a0 = "/__attach_version1.0_#00000000";
        cf.create_storage(a0).unwrap();
        let mut p = vec![0u8; 8];
        p.extend(prop(ATTACH_METHOD, 0x0003, 1));
        put(&mut cf, &format!("{a0}/__properties_version1.0"), &p);
        put(
            &mut cf,
            &format!("{a0}/__substg1.0_3707001F"),
            &unicode("image001.png"),
        );
        put(
            &mut cf,
            &format!("{a0}/__substg1.0_370E001F"),
            &unicode("image/png"),
        );
        put(
            &mut cf,
            &format!("{a0}/__substg1.0_3712001F"),
            &unicode("image001.png@01DC0000.00000000"),
        );
        put(&mut cf, &format!("{a0}/__substg1.0_37010102"), b"pixels");
        cf.flush().unwrap();
        let email = crate::parse(&cf.into_inner().into_inner()).unwrap();
        let got: Vec<(&str, &str)> = email
            .elements
            .iter()
            .skip(1)
            .map(|e| (e.kind.as_str(), e.figure.as_deref().unwrap_or(&e.text)))
            .collect();
        assert_eq!(
            got,
            [
                ("doco:Paragraph", "The record:"),
                ("doco:Figure", "figure-0-1"),
                ("doco:Paragraph", "Lena"),
            ]
        );
        assert_eq!(
            email.media[0].source.name(),
            "cid:image001.png@01DC0000.00000000"
        );
        assert_eq!(
            email.media_bytes(email.media[0].source.name()),
            Some(&b"pixels"[..])
        );
        assert!(email.attachments[0].info.inline);
    }

    #[test]
    fn a_body_outlook_keeps_in_rich_text_only_is_read() {
        let mut cf = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        put(&mut cf, "/__properties_version1.0", &[0u8; 32]);
        put(&mut cf, "/__substg1.0_0037001F", &unicode("Subj"));
        let rtf = b"{\\rtf1 The budget is agreed.\\par\\trowd\\cellx1\\cellx2\\intbl Item\\cell Cost\\cell\\row}";
        let stored = [&[0; 8][..], b"MELA", &[0; 4], rtf].concat();
        put(&mut cf, "/__substg1.0_10090102", &stored);
        cf.flush().unwrap();
        let email = crate::parse(&cf.into_inner().into_inner()).unwrap();
        assert_eq!(email.elements[1].text, "The budget is agreed.");
        assert_eq!(email.elements[1].provenance, "msg");
        let cells = email.elements[2].cells.as_ref().unwrap();
        assert_eq!(cells[0], ["Item", "Cost"]);
    }

    // An HTML body whose document type has an XML internal subset, and a
    // frameset or a `<noframes>` before its body after it, is read as
    // written: the text after the frameset and the `<noframes>` stay.
    #[test]
    fn an_outlook_html_body_with_a_subset_and_a_frameset_keeps_its_text() {
        let subset = "<!DOCTYPE html [ <!ENTITY a \"x\"> ]>";
        for (html, read) in [
            (
                "<frameset><frame></frameset><p>Msg after frameset</p>",
                &["]>", "Msg after frameset"][..],
            ),
            (
                "<html><head><title>T</title><noframes>Msg noframes</noframes></head>\
                 <body><p>B</p></body></html>",
                &["]>TMsg noframes", "B"],
            ),
        ] {
            let mut cf = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
            put(&mut cf, "/__properties_version1.0", &[0u8; 32]);
            put(&mut cf, "/__substg1.0_0037001F", &unicode("Subj"));
            put(&mut cf, "/__substg1.0_0C1A001F", &unicode("Lena Holt"));
            put(
                &mut cf,
                "/__substg1.0_1013001F",
                &unicode(&format!("{subset}{html}")),
            );
            cf.flush().unwrap();
            let email = crate::parse(&cf.into_inner().into_inner()).unwrap();
            let texts: Vec<&str> = email.elements[1..]
                .iter()
                .map(|e| e.text.as_str())
                .collect();
            assert_eq!(texts, read, "{html}");
        }
    }

    #[test]
    fn a_compound_file_that_is_not_a_message_is_refused() {
        let mut cf = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        put(&mut cf, "/WordDocument", b"not mail");
        cf.flush().unwrap();
        let bytes = cf.into_inner().into_inner();
        assert!(!is_msg(&bytes));
        assert!(matches!(crate::parse(&bytes), Err(EmailError::Msg(_))));
    }
}
