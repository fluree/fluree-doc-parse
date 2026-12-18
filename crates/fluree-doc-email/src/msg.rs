//! Outlook's `.msg`: an OLE compound file that holds a message as its MAPI
//! properties, one stream each, with a storage per recipient and per
//! attachment ([MS-OXMSG]).
//!
//! A message Outlook received keeps its internet header in the transport
//! headers property, which is the most complete account of who sent it to
//! whom, when, and in reply to what. One it sent or drafted has none, and
//! is read from the properties instead.

use crate::mapi::{self, Properties, ATTACH_DATA, INTERNET_CPID, MESSAGE_CODEPAGE, OBJECT};
use crate::{EmailError, Read};
use cfb::CompoundFile;
use encoding_rs::Encoding;
use fluree_doc_model::budget::{Meter, TooLarge};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Cursor, Read as _};

const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// A message's file, and what reading it counts.
struct File<'a> {
    cf: CompoundFile<Cursor<&'a [u8]>>,
    /// The bytes read of the streams, not those the directory says they
    /// have, which one damaged entry puts past any bound. A file holds each
    /// of its streams apart, and each is read once, but two entries of its
    /// directory may name one place: 9,000 recipients of one name of 1 MB, a
    /// 3.4 MB file, aborted at 8 GB. Past twice the file, it is refused.
    read: Meter,
    /// That bound, once passed: no stream is read after it.
    over: Option<TooLarge>,
    /// Whether a stream did not read since this was last asked
    /// ([`Properties::take_damaged`]).
    damaged: bool,
}

impl File<'_> {
    /// A stream's bytes: `None` where there is no such stream, and where it
    /// does not read, which is then said ([`Properties::take_damaged`]).
    fn stream(&mut self, path: &str) -> Option<Vec<u8>> {
        if self.over.is_some() || !self.cf.is_stream(path) {
            return None;
        }
        // At most the sectors the stream names, whatever length it states,
        // so no more than the file before it is counted.
        let mut out = Vec::new();
        let read = self
            .cf
            .open_stream(path)
            .and_then(|mut s| s.read_to_end(&mut out));
        if let Err(e) = self.read.spend_len(out.len()) {
            self.over = Some(e);
            return None;
        }
        self.damaged |= read.is_err();
        read.ok().map(|_| out)
    }
}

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

pub fn read(bytes: &[u8]) -> Result<Read, EmailError> {
    let cf = CompoundFile::open(Cursor::new(bytes)).map_err(|e| EmailError::Msg(e.to_string()))?;
    if !cf.is_stream("/__properties_version1.0") {
        return Err(EmailError::Msg("no message properties".into()));
    }
    let file = RefCell::new(File {
        cf,
        read: Meter::new(
            2 * bytes.len() as u64,
            "bytes of streams, twice the file: some are named again",
        ),
        over: None,
        damaged: false,
    });
    let read = Read::of(&Store::open(&file, String::new(), 32, None), "msg");
    match file.into_inner().over {
        Some(e) => Err(EmailError::TooLarge(e)),
        None => Ok(read),
    }
}

/// A storage's streams and fixed-size properties, read on demand.
struct Store<'c, 'a> {
    file: &'c RefCell<File<'a>>,
    dir: String,
    /// Fixed-size properties by id: the 8 value bytes.
    fixed: HashMap<u16, [u8; 8]>,
    codepage: &'static Encoding,
}

impl<'c, 'a> Store<'c, 'a> {
    /// `header_len` is the property stream's header: 32 bytes at the root,
    /// 24 in an embedded message, 8 for a recipient or an attachment.
    fn open(
        file: &'c RefCell<File<'a>>,
        dir: String,
        header_len: usize,
        codepage: Option<&'static Encoding>,
    ) -> Self {
        let mut fixed = HashMap::new();
        let properties = file
            .borrow_mut()
            .stream(&format!("{dir}/__properties_version1.0"));
        if let Some(b) = properties {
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
            file,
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
            .file
            .borrow()
            .cf
            .read_storage(dir)
            .map(|entries| {
                entries
                    .filter(|e| e.is_storage() && e.name().starts_with(prefix))
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        let (file, codepage) = (self.file, self.codepage);
        out.into_iter()
            .map(move |dir| Store::open(file, dir, 8, Some(codepage)))
    }
}

impl Properties for Store<'_, '_> {
    fn sized(&self, id: u16, ty: u16) -> Option<Cow<'_, [u8]>> {
        let path = format!("{}/__substg1.0_{id:04X}{ty:04X}", self.dir);
        self.file.borrow_mut().stream(&path).map(Cow::Owned)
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
        let is_storage = self.file.borrow().cf.is_storage(&dir);
        is_storage.then(|| Store::open(self.file, dir, 24, None))
    }

    fn take_damaged(&self) -> bool {
        std::mem::take(&mut self.file.borrow_mut().damaged)
    }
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

    /// Where `bytes`, a compound file of 512-byte sectors, writes the place
    /// and length of each of its streams of `size` bytes: twelve bytes of
    /// its directory entry.
    fn places(bytes: &[u8], size: u64) -> Vec<usize> {
        (512..bytes.len() - 127)
            .step_by(128)
            .filter(|&at| bytes[at + 66] == 2 && bytes[at + 120..at + 128] == size.to_le_bytes())
            .map(|at| at + 116)
            .collect()
    }

    /// A message of attachments of these sizes, `file0` and on.
    fn carrying(sizes: &[usize]) -> Vec<u8> {
        let mut cf =
            CompoundFile::create_with_version(cfb::Version::V3, Cursor::new(Vec::new())).unwrap();
        put(&mut cf, "/__properties_version1.0", &[0u8; 32]);
        put(&mut cf, "/__substg1.0_0037001F", &unicode("Files"));
        put(&mut cf, "/__substg1.0_1000001F", &unicode("See the files."));
        for (i, &size) in sizes.iter().enumerate() {
            let dir = format!("/__attach_version1.0_#{i:08X}");
            cf.create_storage(&dir).unwrap();
            put(
                &mut cf,
                &format!("{dir}/__substg1.0_3707001F"),
                &unicode(&format!("file{i}")),
            );
            put(
                &mut cf,
                &format!("{dir}/__substg1.0_37010102"),
                &vec![b'a' + i as u8; size],
            );
        }
        cf.flush().unwrap();
        cf.into_inner().into_inner()
    }

    /// A message of these streams, the storages they are in made.
    fn holding(streams: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut cf =
            CompoundFile::create_with_version(cfb::Version::V3, Cursor::new(Vec::new())).unwrap();
        for (path, bytes) in streams {
            let (dir, _) = path.rsplit_once('/').unwrap();
            cf.create_storage_all(format!("{dir}/")).unwrap();
            put(&mut cf, path, bytes);
        }
        cf.flush().unwrap();
        cf.into_inner().into_inner()
    }

    #[test]
    fn streams_named_again_past_twice_the_file_are_refused() {
        // `n` small attachments after a large one, their entries made to
        // name its data.
        let shared = |n: usize| {
            let mut bytes = carrying(&[&[400_000][..], &vec![5_000; n]].concat());
            let large = places(&bytes, 400_000)[0];
            let large = bytes[large..large + 12].to_vec();
            for at in places(&bytes, 5_000) {
                bytes[at..at + 12].copy_from_slice(&large);
            }
            crate::parse(&bytes)
        };
        let email = shared(1).unwrap();
        assert_eq!(email.attachments[1].bytes.len(), 400_000);
        assert!(email.left_out.is_empty());
        let err = shared(4).map(|e| e.attachments.len()).unwrap_err();
        assert!(matches!(err, EmailError::TooLarge(_)), "{err}");
        assert!(err.to_string().contains("twice the file"), "{err}");
    }

    #[test]
    fn a_stream_that_states_more_than_it_holds_is_left_out_alone() {
        let clean = carrying(&[5_000, 6_000, 7_000]);
        let file = clean.len() as u64;
        for stated in [u64::from(u32::MAX >> 1), 3 * file, file - 1] {
            let mut bytes = clean.clone();
            for size in [5_000, 6_000] {
                let at = places(&bytes, size)[0];
                bytes[at + 4..at + 12].copy_from_slice(&stated.to_le_bytes());
            }
            let email = crate::parse(&bytes).unwrap();
            assert_eq!(email.elements[1].text, "See the files.", "{stated}");
            assert_eq!(email.attachments.len(), 1, "{stated}");
            assert_eq!(
                email.left_out,
                [
                    "attachment file0 (it does not read)",
                    "attachment file1 (it does not read)"
                ],
                "{stated}"
            );
        }
    }

    #[test]
    fn a_part_of_the_message_not_read_is_said_as_the_messages() {
        let message = |sender: usize, body: usize| {
            let mut bytes = holding(&[
                ("/__properties_version1.0", vec![0u8; 32]),
                ("/__substg1.0_0037001F", unicode("Plan")),
                ("/__substg1.0_0C1A001E", vec![b'L'; sender]),
                ("/__substg1.0_1000001E", vec![b'x'; body]),
                (
                    "/__recip_version1.0_#00000000/__substg1.0_3001001F",
                    unicode("Kai"),
                ),
            ]);
            // Where a stream of 6,000 bytes is: past the file's end.
            for at in places(&bytes, 6_000) {
                bytes[at..at + 4].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
            }
            crate::parse(&bytes).unwrap()
        };
        assert!(message(5, 10).left_out.is_empty());
        // Its body, read after its recipients; its sender, read before them.
        for (sender, body) in [(5, 6_000), (6_000, 10)] {
            let email = message(sender, body);
            assert_eq!(email.left_out, ["part of message Plan"], "{sender} {body}");
            let head = email.elements[0].message.as_deref().unwrap();
            assert_eq!(head.to[0].name.as_deref(), Some("Kai"));
        }
    }

    #[test]
    fn a_body_not_read_is_said_before_any_number_of_recipients() {
        let mut cf = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        put(&mut cf, "/__properties_version1.0", &[0u8; 32]);
        put(&mut cf, "/__substg1.0_0037001F", &unicode("Plan"));
        put(&mut cf, "/__substg1.0_10090102", b"no compressed RTF");
        for i in 0..30 {
            cf.create_storage(format!("/__recip_version1.0_#{i:08X}"))
                .unwrap();
        }
        cf.flush().unwrap();
        let said = crate::parse(&cf.into_inner().into_inner())
            .unwrap()
            .left_out;
        assert_eq!(said.len(), 21);
        assert_eq!(said[0], "the body (its compressed RTF does not read)");
        assert!(said[1].starts_with("a recipient with no name"), "{said:?}");
        assert_eq!(said[20], "and 11 more");
    }

    #[test]
    fn an_attachment_the_message_does_not_hold_is_said_whatever_its_name() {
        // Its name does not read, which says nothing of its data.
        let mut bytes = holding(&[
            ("/__properties_version1.0", vec![0u8; 32]),
            ("/__substg1.0_0037001F", unicode("Plan")),
            (
                "/__attach_version1.0_#00000000/__substg1.0_3707001E",
                vec![b'n'; 6_000],
            ),
        ]);
        let at = places(&bytes, 6_000)[0];
        bytes[at..at + 4].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
        assert_eq!(
            crate::parse(&bytes).unwrap().left_out,
            ["attachment with no name (the message does not hold it)"]
        );
    }

    #[test]
    fn an_attachment_or_a_recipient_not_read_is_said() {
        // The second's data starts past the file's end.
        let mut bytes = carrying(&[5_000, 6_000, 7_000]);
        let at = places(&bytes, 6_000)[0];
        bytes[at..at + 4].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
        let email = crate::parse(&bytes).unwrap();
        let names: Vec<&str> = email
            .attachments
            .iter()
            .filter_map(|a| a.info.filename.as_deref())
            .collect();
        assert_eq!(names, ["file0", "file2"]);
        assert_eq!(email.left_out, ["attachment file1 (it does not read)"]);
        // Said too to a caller that takes the files alone.
        let (files, left_out) =
            crate::parse_attachments_of::<()>(&bytes, &Default::default(), &mut |_, _| None)
                .unwrap();
        assert_eq!((files.len(), left_out), (2, email.left_out));
        // One the message names and does not hold, as a file kept online.
        let mut cf = CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        put(&mut cf, "/__properties_version1.0", &[0u8; 32]);
        put(&mut cf, "/__substg1.0_0037001F", &unicode("Files"));
        let a = "/__attach_version1.0_#00000000";
        cf.create_storage(a).unwrap();
        put(
            &mut cf,
            &format!("{a}/__substg1.0_3707001F"),
            &unicode("plan.docx"),
        );
        cf.create_storage("/__recip_version1.0_#00000000").unwrap();
        cf.flush().unwrap();
        let email = crate::parse(&cf.into_inner().into_inner()).unwrap();
        assert_eq!(
            email.left_out,
            [
                "a recipient with no name or SMTP address that reads",
                "attachment plan.docx (the message does not hold it)",
            ]
        );
        assert!(crate::parse(&sample()).unwrap().left_out.is_empty());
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
