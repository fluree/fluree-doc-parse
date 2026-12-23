//! Outlook's `.msg`: an OLE compound file that holds a message as its MAPI
//! properties, one stream each, with a storage per recipient and per
//! attachment ([MS-OXMSG]).
//!
//! A message Outlook received keeps its internet header in the transport
//! headers property, which is the most complete account of who sent it to
//! whom, when, and in reply to what. One it sent or drafted has none, and
//! is read from the properties instead.

use crate::mapi::{
    Of, Pages, Properties, ATTACH_DATA, ATTACH_NAMES, DISPLAY_NAME, OBJECT, STRING8, UNICODE,
    VOTERS,
};
use crate::{EmailError, Read, Reading};
use cfb::CompoundFile;
use fluree_doc_model::budget::{Meter, TooLarge};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Cursor, Read as _};
use std::rc::Rc;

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

pub fn read(bytes: &[u8], reading: Reading) -> Result<Read, EmailError> {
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
    let message = Store::message(&file, String::new(), 32, Of::File);
    let read = Read::of(&message, "msg", reading);
    drop(message);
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
    pages: Pages,
    /// The 8-bit strings read to find the message's page ([`Pages::vote`]),
    /// by stream: the message's, its recipients' and its attachments'.
    read: Rc<HashMap<String, Vec<u8>>>,
}

impl<'c, 'a> Store<'c, 'a> {
    /// `header_len` is the property stream's header: 32 bytes at the root,
    /// 24 in an embedded message, 8 for a recipient or an attachment.
    fn open(file: &'c RefCell<File<'a>>, dir: String, header_len: usize, of: Of) -> Self {
        let mut fixed = HashMap::new();
        let properties = file
            .borrow_mut()
            .stream(&format!("{dir}/__properties_version1.0"));
        if let Some(b) = properties {
            for rec in b.get(header_len..).unwrap_or(&[]).as_chunks::<16>().0 {
                let tag = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
                let mut value = [0u8; 8];
                value.copy_from_slice(&rec[8..16]);
                fixed.insert((tag >> 16) as u16, value);
            }
        }
        let pages = Pages::stated(&fixed, None, of);
        Store {
            file,
            dir,
            fixed,
            pages,
            read: Rc::default(),
        }
    }

    /// The message in this storage, its 8-bit strings read to find their
    /// page: each once, kept for where its text is needed.
    fn message(file: &'c RefCell<File<'a>>, dir: String, header_len: usize, of: Of) -> Self {
        let mut store = Store::open(file, dir, header_len, of);
        if store.pages.undecided() {
            // One that does not read is said where its text is needed.
            let damaged = file.borrow().damaged;
            let mut read = HashMap::new();
            for path in store.voters() {
                let bytes = file.borrow_mut().stream(&path);
                read.extend(bytes.map(|b| (path, b)));
            }
            file.borrow_mut().damaged = damaged;
            let strings: Vec<&[u8]> = read.values().map(Vec::as_slice).collect();
            store.pages.vote(&strings);
            store.read = Rc::new(read);
        }
        store
    }

    /// The 8-bit streams of the strings that tell a message's page
    /// ([`VOTERS`]), each where it has no UTF-16 stream.
    fn voters(&self) -> Vec<String> {
        let recipients = self.storages("__recip_version1.0_");
        let attachments = self.storages("__attach_version1.0_");
        let file = self.file.borrow();
        let eight_bit = |dir: &str, id: u16| {
            (!file.cf.is_stream(stream_path(dir, id, UNICODE)))
                .then(|| stream_path(dir, id, STRING8))
                .filter(|p| file.cf.is_stream(p))
        };
        let own = VOTERS.iter().filter_map(|&id| eight_bit(&self.dir, id));
        let to = (recipients.iter()).filter_map(|dir| eight_bit(dir, DISPLAY_NAME));
        let files = (attachments.iter())
            .flat_map(|dir| ATTACH_NAMES.iter().filter_map(|&id| eight_bit(dir, id)));
        own.chain(to).chain(files).collect()
    }

    /// The storages directly under this one whose names start `prefix`, a
    /// recipient's or an attachment's each.
    fn storages(&self, prefix: &str) -> Vec<String> {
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
        out
    }

    /// [`Self::storages`], opened, their strings read as the message's are.
    fn children(&self, prefix: &str) -> impl Iterator<Item = Self> {
        let (file, pages, read) = (self.file, self.pages, Rc::clone(&self.read));
        self.storages(prefix).into_iter().map(move |dir| Store {
            read: Rc::clone(&read),
            ..Store::open(file, dir, 8, Of::Part(&pages))
        })
    }
}

/// The stream of the property `id` in the storage `dir`, stored as a `ty`.
fn stream_path(dir: &str, id: u16, ty: u16) -> String {
    format!("{dir}/__substg1.0_{id:04X}{ty:04X}")
}

impl Properties for Store<'_, '_> {
    fn sized(&self, id: u16, ty: u16) -> Option<Cow<'_, [u8]>> {
        let path = stream_path(&self.dir, id, ty);
        if let Some(b) = self.read.get(&path) {
            return Some(Cow::Borrowed(b));
        }
        self.file.borrow_mut().stream(&path).map(Cow::Owned)
    }

    fn fixed(&self, id: u16) -> Option<[u8; 8]> {
        self.fixed.get(&id).copied()
    }

    fn pages(&self) -> &Pages {
        &self.pages
    }

    fn recipients(&self) -> impl Iterator<Item = Self> {
        self.children("__recip_version1.0_")
    }

    fn attachments(&self) -> impl Iterator<Item = Self> {
        self.children("__attach_version1.0_")
    }

    fn embedded(&self) -> Option<Self> {
        let dir = stream_path(&self.dir, ATTACH_DATA, OBJECT);
        let is_storage = self.file.borrow().cf.is_storage(&dir);
        is_storage.then(|| Store::message(self.file, dir, 24, Of::Attached(&self.pages)))
    }

    fn take_damaged(&self) -> bool {
        std::mem::take(&mut self.file.borrow_mut().damaged)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mapi::*;
    use crate::mime::Headers;
    use encoding_rs::Encoding;
    use fluree_doc_model::Mailbox;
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

    /// A compound file of 512-byte sectors holding `streams`, the storages
    /// of their paths made.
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

    /// What `streams` hold, read from a `.msg` of them, and the same read
    /// from a `winmail.dat` of their properties.
    fn in_both(streams: &[(&str, Vec<u8>)]) -> Result<crate::Email, EmailError> {
        let msg = crate::parse(&holding(streams))?;
        let tnef = crate::parse(&crate::tnef::tests::of_msg(streams, None))?;
        let said = |email: &crate::Email| {
            let elements: Vec<(String, String)> = (email.elements.iter())
                .map(|e| (e.kind.clone(), e.text.clone()))
                .collect();
            let files: Vec<(Option<String>, Vec<u8>)> = (email.attachments.iter())
                .map(|a| (a.info.filename.clone(), a.bytes.clone()))
                .collect();
            (elements, files, email.left_out.clone())
        };
        assert_eq!(said(&msg), said(&tnef));
        Ok(msg)
    }

    #[test]
    fn real_messages_read_alike_from_a_winmail_dat_of_their_properties() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/msg");
        let mut read = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "msg") {
                continue;
            }
            let mut cf = cfb::open(&path).unwrap();
            let paths: Vec<_> = (cf.walk().filter(|e| e.is_stream()))
                .map(|e| e.path().to_path_buf())
                .collect();
            let streams: Vec<(String, Vec<u8>)> = (paths.iter())
                .map(|p| {
                    let mut bytes = Vec::new();
                    cf.open_stream(p).unwrap().read_to_end(&mut bytes).unwrap();
                    (p.to_str().unwrap().to_string(), bytes)
                })
                .collect();
            let streams: Vec<(&str, Vec<u8>)> = (streams.iter())
                .map(|(p, b)| (p.as_str(), b.clone()))
                .collect();
            assert!(in_both(&streams).is_ok(), "{}", path.display());
            read += 1;
        }
        assert!(read >= 8, "{read}");
    }

    #[test]
    fn a_message_attached_past_the_depth_followed_is_said_and_opened_once() {
        // `depth` messages, each attached to the one before; the last holds
        // two, the second's properties at the place of the first's: read
        // once each, they are no more than twice the file.
        let held = |depth: usize, size: usize| {
            let at = |i: usize| format!("/__attach_version1.0_#{i:08X}/__substg1.0_3701000D");
            let inner = at(0).repeat(depth);
            let sizes = [size, 5_000];
            let mut streams = vec![("/__properties_version1.0".to_string(), vec![0u8; 32])];
            for i in 1..=depth {
                let dir = at(0).repeat(i);
                streams.push((format!("{dir}/__substg1.0_0037001F"), unicode("Within")));
            }
            for (i, size) in sizes.into_iter().enumerate() {
                let file = format!("{inner}/__attach_version1.0_#{i:08X}");
                let name = unicode(&format!("last{i}"));
                streams.push((format!("{file}/__substg1.0_3707001F"), name));
                let properties = format!("{inner}{}/__properties_version1.0", at(i));
                streams.push((properties, vec![0u8; size]));
            }
            let streams: Vec<(&str, Vec<u8>)> = (streams.iter())
                .map(|(p, b)| (p.as_str(), b.clone()))
                .collect();
            let mut bytes = holding(&streams);
            let large = places(&bytes, size as u64)[0];
            let large = bytes[large..large + 12].to_vec();
            for at in places(&bytes, 5_000) {
                bytes[at..at + 12].copy_from_slice(&large);
            }
            crate::parse(&bytes)
        };
        let past = held(MAX_DEPTH, 400_000).unwrap();
        let within = "in Within.eml: ".repeat(MAX_DEPTH);
        let said = ["last0", "last1"].map(|name| {
            format!("{within}attachment {name} (messages attached more than {MAX_DEPTH} deep)")
        });
        assert_eq!(past.left_out, said);
        // One less, and they are followed.
        assert!(held(MAX_DEPTH - 1, 400_000).unwrap().left_out.is_empty());
    }

    /// A message's property stream: the code page it was sent in and its
    /// language, where it states one.
    fn pages(cpid: u64, locale: Option<u64>) -> Vec<u8> {
        let mut p = vec![0u8; 32];
        p.extend(prop(INTERNET_CPID, 0x0003, cpid));
        p.extend(
            locale
                .into_iter()
                .flat_map(|l| prop(MESSAGE_LOCALE, 0x0003, l)),
        );
        p
    }

    #[test]
    fn eight_bit_text_its_code_page_does_not_read_is_in_its_languages() {
        let encoded = |page: &'static Encoding, text: &str, then: &[u8]| {
            [&page.encode(text).0[..], then].concat()
        };
        let french = "Réunion déplacée à jeudi, été, café.";
        let german = "Grüße aus Köln, bis übermorgen: Straße gesperrt";
        let japanese = "会議は木曜日に変更されました。";
        let chinese = "会议改到星期四。";
        use encoding_rs::{GBK, SHIFT_JIS, UTF_8, WINDOWS_1252};
        for (subject, cpid, locale, read) in [
            // Sent as UTF-8, kept in German's code page; then really UTF-8.
            (b"\xf6\xe4\xfc".to_vec(), 65001, Some(1031), "öäü".into()),
            ("öäü".into(), 65001, Some(1031), "öäü".into()),
            (
                encoded(WINDOWS_1252, german, b""),
                65001,
                Some(1031),
                german.into(),
            ),
            // Sent as ISO-2022-JP, kept in Shift_JIS.
            (
                encoded(SHIFT_JIS, japanese, b""),
                50220,
                Some(1041),
                japanese.into(),
            ),
            // A code page that reads the text wins over the language's.
            (b"\xe0\xe2".to_vec(), 1251, Some(1033), "ав".into()),
            // One that reads all but a damaged character does too: other
            // pages read its every byte, as other text.
            (
                encoded(UTF_8, french, b"\xe9 fin"),
                65001,
                Some(1036),
                format!("{french}\u{fffd} fin"),
            ),
            (
                encoded(UTF_8, french, b"\xc3"),
                65001,
                None,
                format!("{french}\u{fffd}"),
            ),
            (
                encoded(SHIFT_JIS, japanese, b"\x85\x40 end"),
                932,
                Some(1033),
                format!("{japanese}\u{fffd}@ end"),
            ),
            (
                encoded(GBK, chinese, b"\xff end"),
                936,
                Some(1033),
                format!("{chinese}\u{fffd} end"),
            ),
            // The language's page reads no more of it: the declared stays.
            (
                b"\xc3\xa9\xff\xff\xff".to_vec(),
                65001,
                Some(1041),
                "é\u{fffd}\u{fffd}\u{fffd}".into(),
            ),
            // No language stated, none to read it in: LCID 0 states none.
            // Cut inside a character of three bytes: half is lost, which a
            // text of a page of one byte a character loses more than.
            (
                b"\xc3\xa9\xe2\x80".to_vec(),
                65001,
                Some(1036),
                "é\u{fffd}".into(),
            ),
            // Damaged twice in its middle, half lost: it stays.
            (
                b"\xe9x\xc3\xa9\xe9".to_vec(),
                65001,
                Some(1036),
                "\u{fffd}xé\u{fffd}".into(),
            ),
            (b"caf\xe9".to_vec(), 65001, None, "caf\u{fffd}".into()),
            (b"caf\xe9".to_vec(), 65001, Some(0), "caf\u{fffd}".into()),
        ] {
            let email = in_both(&[
                ("/__properties_version1.0", pages(cpid, locale)),
                ("/__substg1.0_0037001E", subject),
            ])
            .unwrap();
            assert_eq!(
                email.elements[0].text,
                format!("Subject: {read}"),
                "{cpid} {locale:?}"
            );
        }
    }

    #[test]
    fn a_name_too_short_to_tell_is_in_the_page_of_the_body_beside_it() {
        use encoding_rs::{EUC_KR, GBK, WINDOWS_1251};
        // Alone, half or all of each reads as UTF-8.
        for (page, locale, subject, name, body) in [
            (GBK, 0x0804, "合同", "通知", "会议改到星期四，请准备合同。"),
            (GBK, 0x0804, "通知", "联通", "会议改到星期四，请准备合同。"),
            // Its last character's two bytes start one of UTF-8: it reads
            // as UTF-8 cut short, of nothing past U+07FF.
            (
                GBK,
                0x0804,
                "通知",
                "通知涓",
                "会议改到星期四，请准备合同。",
            ),
            // Its last byte alone starts one: no cut, a letter of the page.
            (GBK, 0x0804, "合同", "涓办", "会议改到星期四，请准备合同。"),
            (WINDOWS_1251, 0x0419, "Отчёт", "Пёс", "Встреча перенесена."),
            (WINDOWS_1251, 0x0419, "Отчёт", "Мёд", "Встреча перенесена."),
            (
                EUC_KR,
                0x0412,
                "회의",
                "부산",
                "회의 일정이 변경되었습니다.",
            ),
        ] {
            let bytes = |text: &str| page.encode(text).0.into_owned();
            let email = in_both(&[
                ("/__properties_version1.0", pages(65001, Some(locale))),
                ("/__substg1.0_0037001E", bytes(subject)),
                ("/__substg1.0_0C1A001E", bytes(name)),
                ("/__substg1.0_1000001E", bytes(body)),
                (
                    "/__recip_version1.0_#00000000/__substg1.0_3001001E",
                    bytes(name),
                ),
            ])
            .unwrap();
            let head = email.elements[0].message.as_deref().unwrap();
            assert_eq!(head.subject.as_deref(), Some(subject));
            assert_eq!(head.from[0].name.as_deref(), Some(name));
            assert_eq!(head.to[0].name.as_deref(), Some(name));
            assert_eq!(email.elements[1].text, body);
        }
    }

    /// The message's recipient and attachment, after its sender, subject and
    /// body, by the property streams `strings` names in that order.
    fn of_five(props: Vec<u8>, strings: [Vec<u8>; 5]) -> crate::Email {
        let names = [
            "/__substg1.0_0037001E",
            "/__substg1.0_0C1A001E",
            "/__substg1.0_1000001E",
            "/__recip_version1.0_#00000000/__substg1.0_3001001E",
            "/__attach_version1.0_#00000000/__substg1.0_3707001E",
        ];
        let mut streams: Vec<(&str, Vec<u8>)> = names
            .into_iter()
            .zip(strings)
            .filter(|(_, b)| !b.is_empty())
            .collect();
        streams.push(("/__properties_version1.0", props));
        streams.push((
            "/__attach_version1.0_#00000000/__substg1.0_37010102",
            b"x".to_vec(),
        ));
        in_both(&streams).unwrap()
    }

    /// Subject, sender, body, recipient and attachment, as read.
    fn five(email: &crate::Email) -> [String; 5] {
        let head = email.elements[0].message.as_deref().unwrap();
        let name = |m: &[Mailbox]| m.first().and_then(|m| m.name.clone());
        [
            head.subject.clone(),
            name(&head.from),
            email.elements.get(1).map(|e| e.text.clone()),
            name(&head.to),
            email.attachments[0].info.filename.clone(),
        ]
        .map(Option::unwrap_or_default)
    }

    #[test]
    fn a_name_in_utf8_stays_in_it_beside_text_in_the_languages_page() {
        use encoding_rs::*;
        for (page, lcid, text) in [
            (
                WINDOWS_1252,
                0x040C,
                [
                    "Réunion",
                    "Hélène",
                    "Déplacée à jeudi.",
                    "Zoé",
                    "résumé.txt",
                ],
            ),
            (
                WINDOWS_1250,
                0x0415,
                [
                    "Żółw",
                    "Łukasz",
                    "Zażółć gęślą jaźń",
                    "Świętosław",
                    "źródło.txt",
                ],
            ),
            (
                WINDOWS_1251,
                0x0419,
                ["Отчёт", "Иван", "Встреча перенесена.", "Ян", "отчёт.txt"],
            ),
            (
                WINDOWS_1253,
                0x0408,
                [
                    "Αναφορά",
                    "Νίκος",
                    "Η συνάντηση μεταφέρθηκε.",
                    "Εύα",
                    "αναφορά.txt",
                ],
            ),
            (
                WINDOWS_1254,
                0x041F,
                [
                    "Toplantı",
                    "Şükrü",
                    "Toplantı perşembeye alındı.",
                    "Işık",
                    "özet.txt",
                ],
            ),
            (
                WINDOWS_1255,
                0x040D,
                ["פגישה", "דוד", "הפגישה נדחתה ליום חמישי", "רן", "דוח.txt"],
            ),
            (
                WINDOWS_1256,
                0x0401,
                [
                    "اجتماع",
                    "محمد",
                    "تم تأجيل الاجتماع إلى الخميس",
                    "علي",
                    "تقرير.txt",
                ],
            ),
            (
                WINDOWS_1257,
                0x0427,
                [
                    "Ataskaita",
                    "Žydrūnas",
                    "Susitikimas perkeltas į ketvirtadienį",
                    "Rūta",
                    "ąžuolas.txt",
                ],
            ),
            (
                WINDOWS_874,
                0x041E,
                [
                    "ประชุม",
                    "สมชาย",
                    "เลื่อนการประชุมเป็นวันพฤหัสบดี",
                    "นก",
                    "รายงาน.txt",
                ],
            ),
            (
                GBK,
                0x0804,
                [
                    "通知",
                    "联通",
                    "会议改到星期四，请准备合同。",
                    "王伟",
                    "合同.txt",
                ],
            ),
            (
                BIG5,
                0x0404,
                [
                    "通知",
                    "王偉",
                    "會議改到星期四，請準備合約。",
                    "陳明",
                    "合約.txt",
                ],
            ),
            (
                SHIFT_JIS,
                0x0411,
                [
                    "会議",
                    "田中",
                    "会議は木曜日に変更されました。",
                    "佐藤",
                    "資料.txt",
                ],
            ),
            (
                EUC_KR,
                0x0412,
                [
                    "회의",
                    "부산",
                    "회의 일정이 변경되었습니다.",
                    "김철수",
                    "자료.txt",
                ],
            ),
        ] {
            let kept = |i: usize| page.encode(text[i]).0.into_owned();
            let sent = |i: usize| text[i].as_bytes().to_vec();
            for strings in [
                [kept(0), kept(1), kept(2), sent(3), sent(4)],
                [sent(0), sent(1), kept(2), sent(3), sent(4)],
                [kept(0), kept(1), sent(2), kept(3), kept(4)],
            ] {
                let email = of_five(pages(65001, Some(lcid)), strings);
                assert_eq!(five(&email), text.map(String::from), "{lcid:04X}");
            }
        }
        // As ISO-2022-JP beside Shift_JIS.
        let text = [
            "会議",
            "田中",
            "会議は木曜日に変更されました。",
            "佐藤",
            "資料.txt",
        ];
        let kept = |i: usize| SHIFT_JIS.encode(text[i]).0.into_owned();
        let sent = |i: usize| ISO_2022_JP.encode(text[i]).0.into_owned();
        for strings in [
            [sent(0), sent(1), kept(2), sent(3), sent(4)],
            [kept(0), kept(1), kept(2), sent(3), kept(4)],
        ] {
            let email = of_five(pages(50220, Some(0x0411)), strings);
            assert_eq!(five(&email), text.map(String::from));
        }
        // A quotation mark of Windows-1252 in a body otherwise UTF-8.
        let text = ["Meeting", "John", "It’s moved.", "José", "Résumé.txt"];
        let mut strings = text.map(|t| t.as_bytes().to_vec());
        strings[2] = WINDOWS_1252.encode(text[2]).0.into_owned();
        let email = of_five(pages(65001, Some(0x0409)), strings);
        assert_eq!(five(&email), text.map(String::from));
    }

    #[test]
    fn the_internet_headers_stay_in_their_declared_page_beside_a_body_in_the_languages() {
        use encoding_rs::{ISO_2022_JP, SHIFT_JIS, UTF_8, WINDOWS_1252};
        let japanese = "From: 田中 <tanaka@example.jp>\r\nTo: 佐藤 <sato@example.jp>\r\n\
                        Subject: 会議の件\r\n\r\n";
        let french = "From: Zoé Müller <zoe@example.com>\r\nTo: José <jose@example.com>\r\n\
                      Subject: Réunion déplacée\r\n\r\n";
        for (cpid, lcid, headers, page, read, body) in [
            (
                50220,
                0x0411,
                ISO_2022_JP,
                SHIFT_JIS,
                japanese,
                "会議は木曜日に変更されました。",
            ),
            (
                65001,
                0x0411,
                UTF_8,
                SHIFT_JIS,
                japanese,
                "会議は木曜日に変更されました。",
            ),
            (
                65001,
                0x040C,
                UTF_8,
                WINDOWS_1252,
                french,
                "Réunion déplacée à jeudi.",
            ),
        ] {
            // Then with a byte of Windows-1252 among them: the headers are
            // not decided by the strings Outlook kept.
            let stray = [&b"X-Note: caf\xe9\r\n"[..], b"\r\n"].concat();
            let kept = headers.encode(read).0.into_owned();
            for raw_bytes in [kept.clone(), [&kept[..kept.len() - 2], &stray].concat()] {
                let email = in_both(&[
                    ("/__properties_version1.0", pages(cpid, Some(lcid))),
                    ("/__substg1.0_007D001E", raw_bytes),
                    ("/__substg1.0_0037001E", page.encode(body).0.into_owned()),
                    ("/__substg1.0_1000001E", page.encode(body).0.into_owned()),
                ])
                .unwrap();
                let head = email.elements[0].message.as_deref().unwrap();
                let raw = Headers::parse(read);
                let named = |field: &str| raw.get(field).map(str::to_string);
                assert_eq!(head.subject, named("subject"), "{cpid}");
                assert_eq!(Some(head.from[0].display()), named("from"), "{cpid}");
                assert_eq!(Some(head.to[0].display()), named("to"), "{cpid}");
                assert_eq!(email.elements[1].text, body, "{cpid}");
            }
        }
    }

    #[test]
    fn a_utf8_name_cut_short_stays_in_utf8_and_does_not_tell() {
        use encoding_rs::WINDOWS_1252;
        let cut = |text: &str| [text.as_bytes(), &"…".as_bytes()[..2]].concat();
        let kept = |text: &str| WINDOWS_1252.encode(text).0.into_owned();
        let sent = |text: &str| text.as_bytes().to_vec();
        let russian = |text: &str| encoding_rs::WINDOWS_1251.encode(text).0.into_owned();
        let inside = |text: &str| text.as_bytes()[..text.len() - 1].to_vec();
        for (lcid, strings, read) in [
            // Beside text kept in Windows-1252.
            (
                0x040C,
                [
                    kept("Réunion"),
                    vec![],
                    kept("Déplacée à jeudi."),
                    cut("Zoé Dupont"),
                    b"a.txt".to_vec(),
                ],
                [
                    "Réunion",
                    "",
                    "Déplacée à jeudi.",
                    "Zoé Dupont\u{fffd}",
                    "a.txt",
                ],
            ),
            // Beside text sent in UTF-8, in a language of a page of two
            // bytes a character: it does not have the message read in it.
            (
                0x0804,
                [
                    sent("Réunion à Zürich"),
                    sent("Zoé"),
                    sent("Café compris."),
                    cut("é"),
                    b"a.txt".to_vec(),
                ],
                [
                    "Réunion à Zürich",
                    "Zoé",
                    "Café compris.",
                    "é\u{fffd}",
                    "a.txt",
                ],
            ),
            // Cut inside its last letter, of two bytes, beside text kept in
            // Windows-1251 or Windows-1252.
            (
                0x0419,
                [
                    russian("Отчёт"),
                    vec![],
                    russian("Встреча перенесена."),
                    inside("Иван Петров"),
                    b"a.txt".to_vec(),
                ],
                [
                    "Отчёт",
                    "",
                    "Встреча перенесена.",
                    "Иван Петро\u{fffd}",
                    "a.txt",
                ],
            ),
            (
                0x040C,
                [
                    kept("Réunion"),
                    vec![],
                    kept("Déplacée à jeudi."),
                    inside("Zoé Lefè"),
                    b"a.txt".to_vec(),
                ],
                [
                    "Réunion",
                    "",
                    "Déplacée à jeudi.",
                    "Zoé Lef\u{fffd}",
                    "a.txt",
                ],
            ),
            // A name of Windows-1252 that ends in a letter starting a
            // character of UTF-8 is not one cut short.
            (
                0x040C,
                [
                    sent("Réunion"),
                    vec![],
                    sent("Déplacée à jeudi."),
                    kept("Zoé"),
                    b"a.txt".to_vec(),
                ],
                ["Réunion", "", "Déplacée à jeudi.", "Zoé", "a.txt"],
            ),
        ] {
            let email = of_five(pages(65001, Some(lcid)), strings);
            assert_eq!(five(&email), read.map(String::from), "{lcid:04X}");
        }
    }

    /// The message `outer` holds, of properties `own` and streams `inner`,
    /// attached whole to it, as read from its bytes.
    fn attached_to(
        outer: &[(&str, Vec<u8>)],
        own: Vec<u8>,
        inner: &[(&str, Vec<u8>)],
    ) -> crate::Email {
        let at = "/__attach_version1.0_#00000000";
        let method = prop(ATTACH_METHOD, 0x0003, u64::from(ATTACH_EMBEDDED_MSG));
        let props = |dir: &str| format!("{dir}/__properties_version1.0");
        let inner_dir = format!("{at}/__substg1.0_3701000D");
        let mut streams: Vec<(String, Vec<u8>)> = outer
            .iter()
            .map(|(path, b)| (path.to_string(), b.clone()))
            .collect();
        streams.push((props(at), [vec![0u8; 8], method].concat()));
        streams.push((props(&inner_dir), [vec![0u8; 24], own].concat()));
        streams.extend(
            inner
                .iter()
                .map(|(path, b)| (format!("{inner_dir}{path}"), b.clone())),
        );
        let streams: Vec<(&str, Vec<u8>)> = streams
            .iter()
            .map(|(p, b)| (p.as_str(), b.clone()))
            .collect();
        let email = in_both(&streams).unwrap();
        crate::parse(&email.attachments[0].bytes).unwrap()
    }

    #[test]
    fn short_internet_headers_are_in_the_page_their_bytes_tell() {
        use encoding_rs::{GBK, UTF_8, WINDOWS_1251};
        for (lcid, page, headers, body) in [
            (
                0x0804,
                GBK,
                "Subject: 通知\r\nFrom: 联通 <a@example.com>\r\n\r\n",
                "会议改到星期四，请准备合同。",
            ),
            (
                0x0419,
                WINDOWS_1251,
                "Subject: Её\r\nFrom: Ян <a@example.com>\r\n\r\n",
                "Встреча перенесена.",
            ),
            // As many characters that tell as bytes lost: the message's
            // strings decide.
            (
                0x0419,
                WINDOWS_1251,
                "Subject: Её Я\r\nFrom: a@example.com\r\n\r\n",
                "Встреча перенесена.",
            ),
        ] {
            // Kept in the language's page, as the strings beside them, or
            // in the page declared, which they read in.
            for kept in [page, UTF_8] {
                let email = in_both(&[
                    ("/__properties_version1.0", pages(65001, Some(lcid))),
                    ("/__substg1.0_007D001E", kept.encode(headers).0.into_owned()),
                    ("/__substg1.0_1000001E", page.encode(body).0.into_owned()),
                ])
                .unwrap();
                let head = email.elements[0].message.as_deref().unwrap();
                let raw = Headers::parse(headers);
                assert_eq!(head.subject.as_deref(), raw.get("subject"), "{headers}");
                assert_eq!(
                    Some(head.from[0].display()),
                    raw.get("from").map(str::to_string),
                    "{headers}"
                );
            }
        }
        // A page of one byte a character that reads them says nothing. The
        // body is of letters Windows-1253 does not read.
        let russian = |text: &str| WINDOWS_1251.encode(text).0.into_owned();
        let email = in_both(&[
            ("/__properties_version1.0", pages(1253, Some(0x0419))),
            ("/__substg1.0_007D001E", russian("Subject: Отчёт\r\n\r\n")),
            ("/__substg1.0_1000001E", russian("Тя Т")),
        ])
        .unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("Отчёт"));
    }

    #[test]
    fn a_message_attached_whole_takes_its_pages_from_the_one_it_is_attached_to() {
        use encoding_rs::GBK;
        let gbk = |text: &str| GBK.encode(text).0.into_owned();
        let outer = [
            ("/__properties_version1.0", pages(65001, Some(0x0804))),
            ("/__substg1.0_0037001E", gbk("通知")),
            ("/__substg1.0_1000001E", gbk("会议改到星期四，请准备合同。")),
        ];
        // States none, or UTF-16 alone.
        for own in [vec![], prop(INTERNET_CPID, 0x0003, 1200)] {
            let attached = attached_to(
                &outer,
                own,
                &[
                    ("/__substg1.0_0037001E", gbk("联通")),
                    ("/__substg1.0_0C1A001E", gbk("王伟")),
                    ("/__substg1.0_1000001E", gbk("会议改到星期四。")),
                ],
            );
            let head = attached.elements[0].message.as_deref().unwrap();
            assert_eq!(head.subject.as_deref(), Some("联通"));
            assert_eq!(head.from[0].name.as_deref(), Some("王伟"));
            assert_eq!(attached.elements[1].text, "会议改到星期四。");
        }
    }

    #[test]
    fn a_message_attached_whole_finds_its_own_page() {
        use encoding_rs::GBK;
        let gbk = |text: &str| GBK.encode(text).0.into_owned();
        let outer = [
            ("/__properties_version1.0", pages(65001, Some(0x0804))),
            ("/__substg1.0_0037001E", gbk("通知")),
            ("/__substg1.0_1000001E", gbk("会议改到星期四，请准备合同。")),
        ];
        // Its message is kept in Chinese's page, it is in UTF-8.
        let attached = attached_to(
            &outer,
            vec![],
            &[("/__substg1.0_0037001E", "Réunion à Zürich".into())],
        );
        let head = attached.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("Réunion à Zürich"));
        // It declares UTF-8 and is in Chinese's page: its own strings tell,
        // where its subject alone reads as UTF-8.
        let own = [
            prop(INTERNET_CPID, 0x0003, 65001),
            prop(MESSAGE_LOCALE, 0x0003, 0x0804),
        ]
        .concat();
        let attached = attached_to(
            &outer,
            own,
            &[
                ("/__substg1.0_0037001E", gbk("通知")),
                ("/__substg1.0_1000001E", gbk("会议改到星期四。")),
            ],
        );
        let head = attached.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("通知"));
        assert_eq!(attached.elements[1].text, "会议改到星期四。");
    }

    #[test]
    fn a_message_attached_whole_that_states_its_language_is_in_its_page() {
        use encoding_rs::{GBK, WINDOWS_1251, WINDOWS_1252};
        let russian = |text: &str| WINDOWS_1251.encode(text).0.into_owned();
        // Its message declares a page, of one byte a character or of more.
        for (cpid, lcid, page, subject) in [
            (936, 0x0804, GBK, "通知"),
            (1252, 0x0409, WINDOWS_1252, "Meeting"),
        ] {
            let outer = [
                ("/__properties_version1.0", pages(cpid, Some(lcid))),
                ("/__substg1.0_0037001E", page.encode(subject).0.into_owned()),
            ];
            let attached = attached_to(
                &outer,
                prop(MESSAGE_LOCALE, 0x0003, 0x0419),
                &[
                    ("/__substg1.0_0037001E", russian("Отчёт")),
                    ("/__substg1.0_0C1A001E", russian("Иван Петров")),
                    ("/__substg1.0_1000001E", russian("Встреча перенесена.")),
                ],
            );
            let head = attached.elements[0].message.as_deref().unwrap();
            assert_eq!(head.subject.as_deref(), Some("Отчёт"), "{cpid}");
            assert_eq!(head.from[0].name.as_deref(), Some("Иван Петров"), "{cpid}");
            assert_eq!(attached.elements[1].text, "Встреча перенесена.", "{cpid}");
        }
    }

    #[test]
    fn a_message_attached_whole_that_states_its_language_takes_utf8_from_its_message() {
        use encoding_rs::{UTF_8, WINDOWS_1251};
        let outer = [
            ("/__properties_version1.0", pages(65001, Some(0x0409))),
            ("/__substg1.0_0037001E", b"Forwarded".to_vec()),
            ("/__substg1.0_1000001E", b"See the message below.".to_vec()),
        ];
        for (lcid, page, [subject, name, body]) in [
            (
                0x0419,
                UTF_8,
                ["Отчёт", "Иван Петров", "Встреча перенесена."],
            ),
            (
                0x040C,
                UTF_8,
                ["Réunion", "Zoé Durand", "Réunion déplacée à jeudi."],
            ),
            (
                0x0804,
                UTF_8,
                ["通知", "王伟", "会议改到星期四，请准备合同。"],
            ),
            (
                0x0411,
                UTF_8,
                ["会議", "田中", "会議は木曜日に変更されました。"],
            ),
            // Kept in its language's page all the same, which its strings
            // tell.
            (
                0x0419,
                WINDOWS_1251,
                ["Отчёт", "Иван Петров", "Встреча перенесена."],
            ),
        ] {
            let bytes = |text: &str| page.encode(text).0.into_owned();
            let attached = attached_to(
                &outer,
                prop(MESSAGE_LOCALE, 0x0003, lcid),
                &[
                    ("/__substg1.0_0037001E", bytes(subject)),
                    ("/__substg1.0_0C1A001E", bytes(name)),
                    ("/__substg1.0_1000001E", bytes(body)),
                ],
            );
            let head = attached.elements[0].message.as_deref().unwrap();
            assert_eq!(head.subject.as_deref(), Some(subject), "{lcid:04X}");
            assert_eq!(head.from[0].name.as_deref(), Some(name), "{lcid:04X}");
            assert_eq!(attached.elements[1].text, body, "{lcid:04X}");
        }
    }

    #[test]
    fn eight_bit_text_of_other_scripts_is_read_in_its_page() {
        // What Outlook writes and the public test messages lack: 8-bit
        // strings in Korean, Simplified Chinese, Greek and Central European
        // pages, named as they are or under the internet page the message
        // was sent in.
        use encoding_rs::{EUC_KR, GBK, WINDOWS_1250, WINDOWS_1253};
        let korean = [
            "회의 일정 변경",
            "김민수",
            "회의가 목요일로 변경되었습니다.",
        ];
        let chinese = ["会议通知", "王伟", "会议改到星期四，请准备合同。"];
        let greek = [
            "Αναφορά",
            "Γιώργος Παπαδόπουλος",
            "Η συνάντηση μετακινήθηκε την Πέμπτη.",
        ];
        let czech = [
            "Schůzka",
            "Jiří Dvořák",
            "Schůzka se přesouvá na čtvrtek, příliš žluťoučký kůň.",
        ];
        let polish = [
            "Spotkanie",
            "Łukasz Wiśniewski",
            "Spotkanie przeniesione na czwartek, zażółć gęślą jaźń.",
        ];
        for (page, cpid, lcid, [subject, name, body]) in [
            (EUC_KR, 949, 0x0412, korean),
            (EUC_KR, 65001, 0x0412, korean),
            (EUC_KR, 51949, 0x0412, korean),
            (GBK, 936, 0x0804, chinese),
            (GBK, 65001, 0x0804, chinese),
            (GBK, 0, 0x0804, chinese),
            (WINDOWS_1253, 1253, 0x0408, greek),
            (WINDOWS_1253, 65001, 0x0408, greek),
            (WINDOWS_1253, 0, 0x0408, greek),
            (WINDOWS_1250, 1250, 0x0405, czech),
            (WINDOWS_1250, 65001, 0x0405, czech),
            (WINDOWS_1250, 1250, 0x0415, polish),
            (WINDOWS_1250, 65001, 0x0415, polish),
            (WINDOWS_1250, 0, 0x0415, polish),
        ] {
            let bytes = |text: &str| page.encode(text).0.into_owned();
            let email = in_both(&[
                ("/__properties_version1.0", pages(cpid, Some(lcid))),
                ("/__substg1.0_0037001E", bytes(subject)),
                ("/__substg1.0_0C1A001E", bytes(name)),
                ("/__substg1.0_1000001E", bytes(body)),
            ])
            .unwrap();
            let head = email.elements[0].message.as_deref().unwrap();
            assert_eq!(head.subject.as_deref(), Some(subject), "{cpid} {lcid:04X}");
            assert_eq!(
                head.from[0].name.as_deref(),
                Some(name),
                "{cpid} {lcid:04X}"
            );
            assert_eq!(email.elements[1].text, body, "{cpid} {lcid:04X}");
        }
    }

    #[test]
    fn a_message_of_8_bit_text_attached_whole_to_one_of_8_bit_text_is_read_in_its_page() {
        // Both saved without Unicode, in the same page or each in its own.
        use encoding_rs::{EUC_KR, WINDOWS_1250, WINDOWS_1251, WINDOWS_1253};
        let greek = [
            "Αναφορά",
            "Γιώργος Παπαδόπουλος",
            "Η συνάντηση μετακινήθηκε.",
        ];
        let korean = ["회의 일정", "김민수", "회의가 목요일로 변경되었습니다."];
        let czech = ["Schůzka", "Jiří Dvořák", "Schůzka se přesouvá na čtvrtek."];
        for ((outer_page, outer_subject), cpid, lcid, page, own_lcid, [subject, name, body]) in [
            // The attached one states nothing: it is its message's.
            (
                (WINDOWS_1253, "Προώθηση"),
                1253,
                0x0408,
                WINDOWS_1253,
                None,
                greek,
            ),
            ((EUC_KR, "전달"), 949, 0x0412, EUC_KR, None, korean),
            (
                (WINDOWS_1250, "Přeposláno"),
                1250,
                0x0405,
                WINDOWS_1250,
                None,
                czech,
            ),
            // It states its language, another than its message's.
            (
                (WINDOWS_1251, "Пересылка"),
                1251,
                0x0419,
                WINDOWS_1253,
                Some(0x0408),
                greek,
            ),
            (
                (WINDOWS_1250, "Přeposláno"),
                1250,
                0x0405,
                EUC_KR,
                Some(0x0412),
                korean,
            ),
            (
                (WINDOWS_1253, "Προώθηση"),
                1253,
                0x0408,
                WINDOWS_1250,
                Some(0x0405),
                czech,
            ),
        ] {
            let outer = [
                ("/__properties_version1.0", pages(cpid, Some(lcid))),
                (
                    "/__substg1.0_0037001E",
                    outer_page.encode(outer_subject).0.into_owned(),
                ),
            ];
            let own = own_lcid
                .map(|l| prop(MESSAGE_LOCALE, 0x0003, l))
                .unwrap_or_default();
            let bytes = |text: &str| page.encode(text).0.into_owned();
            let attached = attached_to(
                &outer,
                own,
                &[
                    ("/__substg1.0_0037001E", bytes(subject)),
                    ("/__substg1.0_0C1A001E", bytes(name)),
                    ("/__substg1.0_1000001E", bytes(body)),
                ],
            );
            let head = attached.elements[0].message.as_deref().unwrap();
            assert_eq!(
                head.subject.as_deref(),
                Some(subject),
                "{cpid} {own_lcid:?}"
            );
            assert_eq!(
                head.from[0].name.as_deref(),
                Some(name),
                "{cpid} {own_lcid:?}"
            );
            assert_eq!(attached.elements[1].text, body, "{cpid} {own_lcid:?}");
        }
    }

    #[test]
    fn a_page_unknown_or_the_systems_is_none_declared() {
        use encoding_rs::{EUC_KR, IBM866, ISO_8859_8_I, WINDOWS_1251, WINDOWS_1252};
        for (cpid, lcid, page, text) in [
            (0, Some(0x0419), WINDOWS_1251, "Отчёт"),
            (1361, Some(0x0419), WINDOWS_1251, "Отчёт"),
            // With no language, Windows-1252.
            (0, None, WINDOWS_1252, "Réunion"),
            // One known is read, its language's page aside.
            (866, Some(0x0419), IBM866, "Отчёт"),
            (28591, Some(0x0419), WINDOWS_1252, "Réunion"),
            (51949, None, EUC_KR, "회의"),
            (38598, None, ISO_8859_8_I, "שלום"),
        ] {
            let email = in_both(&[
                ("/__properties_version1.0", pages(cpid, lcid)),
                ("/__substg1.0_0037001E", page.encode(text).0.into_owned()),
            ])
            .unwrap();
            assert_eq!(email.elements[0].text, format!("Subject: {text}"), "{cpid}");
        }
        // Hebrew, in ISO-8859-8 and not Windows-1255, where A4 is `₪`.
        let email = in_both(&[
            ("/__properties_version1.0", pages(38598, None)),
            ("/__substg1.0_0037001E", b"\xf9\xec\xe5\xed \xa4".to_vec()),
        ])
        .unwrap();
        assert_eq!(email.elements[0].text, "Subject: שלום ¤");
    }

    #[test]
    fn an_html_body_of_no_page_known_is_read_as_its_bytes_and_its_language_tell() {
        use encoding_rs::{EUC_KR, IBM866, ISO_8859_8, UTF_8, WINDOWS_1251, WINDOWS_1252};
        let html = |page: &'static Encoding, text: &str| page.encode(text).0.into_owned();
        let russian = "<p>Привет</p>";
        let french = "<p>Zoé</p>";
        let named = |charset: &str, text: &str| {
            format!("<html><head><meta charset=\"{charset}\"></head><body>{text}</body></html>")
        };
        // Encoding to UTF-16 writes UTF-8: the units are put by hand.
        let utf16: Vec<u8> = [0xFEFF]
            .into_iter()
            .chain(french.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        for (cpid, lcid, bytes, read) in [
            // Of no page, or one unknown: UTF-8 where the bytes are, else
            // the page of the message's language, else Windows-1252.
            (0, None, html(UTF_8, french), "Zoé"),
            (0, None, html(WINDOWS_1252, french), "Zoé"),
            (99999, None, html(WINDOWS_1252, french), "Zoé"),
            (0, Some(0x0419), html(WINDOWS_1251, russian), "Привет"),
            (1361, Some(0x0419), html(WINDOWS_1251, russian), "Привет"),
            (0, Some(0x0419), html(UTF_8, russian), "Привет"),
            // The charset the page declares stands before the language's.
            (
                0,
                Some(0x0419),
                html(WINDOWS_1252, &named("windows-1252", french)),
                "Zoé",
            ),
            (
                0,
                None,
                html(WINDOWS_1251, &named("windows-1251", russian)),
                "Привет",
            ),
            // UTF-16 is the page of the Unicode strings, not of these bytes,
            // unless they start with its mark.
            (1200, None, html(UTF_8, french), "Zoé"),
            (1201, None, html(UTF_8, french), "Zoé"),
            (1200, Some(0x0419), html(WINDOWS_1251, russian), "Привет"),
            (1200, None, utf16, "Zoé"),
            // One known is read as declared, its language's page aside.
            (866, None, html(IBM866, russian), "Привет"),
            (866, Some(0x0409), html(IBM866, russian), "Привет"),
            (51949, None, html(EUC_KR, "<p>회의</p>"), "회의"),
            (38598, None, html(ISO_8859_8, "<p>שלום</p>"), "שלום"),
        ] {
            let email = in_both(&[
                ("/__properties_version1.0", pages(cpid, lcid)),
                ("/__substg1.0_10130102", bytes),
            ])
            .unwrap();
            assert_eq!(email.elements[0].text, read, "{cpid} {lcid:?}");
        }
    }

    /// The text of the HTML body `bytes` of a message of properties `props`,
    /// beside a subject of 8-bit bytes `subject`, where any.
    fn html_read(props: Vec<u8>, subject: &[u8], bytes: Vec<u8>) -> String {
        let mut streams = vec![
            ("/__properties_version1.0", props),
            ("/__substg1.0_10130102", bytes),
        ];
        if !subject.is_empty() {
            streams.push(("/__substg1.0_0037001E", subject.to_vec()));
        }
        let email = in_both(&streams).unwrap();
        email.elements.last().unwrap().text.clone()
    }

    #[test]
    fn an_html_body_under_utf16_is_in_it_where_its_bytes_show_it() {
        let french = "<p>Zoé</p>";
        let le: Vec<u8> = french.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = french.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for cpid in [1200, 1201] {
            assert_eq!(
                html_read(pages(cpid, None), b"", le.clone()),
                "Zoé",
                "{cpid}"
            );
            assert_eq!(
                html_read(pages(cpid, None), b"", be.clone()),
                "Zoé",
                "{cpid}"
            );
        }
        // NULs that end the bytes, a terminator or padding, and a byte
        // alone past the last unit are left out.
        let units = |text: &str| {
            text.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>()
        };
        let mut cut = units("<p>Hello Zoé</p>");
        cut.pop();
        for (bytes, read) in [
            ([&le[..], b"\0"].concat(), "Zoé"),
            ([&le[..], b"\0\0"].concat(), "Zoé"),
            ([&le[..], &[0; 9]].concat(), "Zoé"),
            (cut, "Hello Zoé"),
            ([&le[..], b" "].concat(), "Zoé"),
        ] {
            assert_eq!(
                html_read(pages(1200, None), b"", bytes.clone()),
                read,
                "{bytes:?}"
            );
        }
        assert_eq!(
            unmarked_utf16(&[&be[..], b"\0\0\0"].concat()),
            Some((encoding_rs::UTF_16BE, &be[..]))
        );
        // Markup beside Chinese text, whose units hold no NUL.
        let chinese =
            units("<html><body><p>会议改到星期四下午三点，请大家准时参加</p></body></html>");
        assert_eq!(
            html_read(pages(1200, Some(0x0804)), b"", chinese),
            "会议改到星期四下午三点，请大家准时参加"
        );
        // Text of one byte a character padded with NULs is not UTF-16.
        let padded = [&b"<p>R\xe9union d\xe9plac\xe9e</p>"[..], &[0; 64]].concat();
        assert_eq!(unmarked_utf16(&padded), None);
        assert_eq!(
            html_read(pages(1200, Some(0x040C)), b"", padded),
            "Réunion déplacée"
        );
        // NULs at both: four times as many at one are needed, and an
        // eighth of the units.
        assert_eq!(unmarked_utf16(b"a\0b\0c\0\0d"), None);
        assert_eq!(
            unmarked_utf16(b"a\0b\0c\0d\0\0e"),
            Some((encoding_rs::UTF_16LE, &b"a\0b\0c\0d\0\0e"[..]))
        );
        assert_eq!(
            unmarked_utf16(b"\0a\0b\0c\0de\0"),
            Some((encoding_rs::UTF_16BE, &b"\0a\0b\0c\0de\0"[..]))
        );
        assert_eq!(unmarked_utf16(b"a\0cdefghijklmnopqr"), None);
        assert_eq!(
            unmarked_utf16(b"a\0cdefghijklmnop").map(|(page, _)| page),
            Some(encoding_rs::UTF_16LE)
        );
        // The first unit is an ASCII character.
        assert_eq!(unmarked_utf16(b"abcdefg\0ijklmnop"), None);
        assert_eq!(
            unmarked_utf16(b" \0\n\0<\0\x01\x4e").map(|(page, _)| page),
            Some(encoding_rs::UTF_16LE)
        );
        assert_eq!(
            unmarked_utf16(b"\0 \0<\x4e\x01").map(|(page, _)| page),
            Some(encoding_rs::UTF_16BE)
        );
        assert_eq!(unmarked_utf16(b"\x01\x4e<\0p\0>\0"), None);
        assert_eq!(unmarked_utf16(b"\xe9\0<\0p\0>\0"), None);
        assert_eq!(unmarked_utf16(b"\0\0<\0p\0>\0x"), None);
        // 8-bit text with a file's name in UTF-16 in it.
        let mut mixed = b"<p>Voir </p><p>".to_vec();
        mixed.extend(units(r"C:\Users\zoe\Documents\compte-rendu.docx"));
        mixed.extend(b"</p><p>R\xe9union d\xe9plac\xe9e</p>");
        assert_eq!(unmarked_utf16(&mixed), None);
        let read = html_read(pages(1200, Some(0x040C)), b"", mixed);
        assert_eq!(read, "Réunion déplacée");
        assert_eq!(unmarked_utf16(b"\xff\xfea\0b\0"), None);
        assert_eq!(unmarked_utf16(b"\0\0\0\0"), None);
        // Text of one byte a character is no UTF-16.
        assert_eq!(unmarked_utf16(b"<p>Zo\xe9</p>"), None);
    }

    #[test]
    fn an_html_body_of_no_page_known_is_in_the_page_of_the_messages_strings() {
        use encoding_rs::{GBK, SHIFT_JIS, WINDOWS_1250, WINDOWS_1251, WINDOWS_1252};
        let with = |codepage: u64, lcid: u64| {
            let mut p = vec![0u8; 32];
            p.extend(prop(MESSAGE_CODEPAGE, 0x0003, codepage));
            p.extend(prop(MESSAGE_LOCALE, 0x0003, lcid));
            p
        };
        let html = |page: &'static Encoding, text: &str| page.encode(text).0.into_owned();
        // Their declared page, where strings past ASCII were not found to be
        // in their language's.
        let read = html_read(
            with(1252, 0x0419),
            b"R\xe9union",
            html(WINDOWS_1252, "<p>Zoé</p>"),
        );
        assert_eq!(read, "Zoé");
        let russian = WINDOWS_1251.encode("Отчёт о встрече").0;
        let read = html_read(
            with(1251, 0x0409),
            &russian,
            html(WINDOWS_1251, "<p>Привет</p>"),
        );
        assert_eq!(read, "Привет");
        // Where no string past ASCII tells, as in a message of Unicode
        // strings alone, the page declared, as its 8-bit strings are read
        // in; but for Windows-1252, a default stated for any language,
        // where its language's is taken.
        for subject in [&b""[..], b"Report"] {
            let read = html_read(
                with(1252, 0x0419),
                subject,
                html(WINDOWS_1251, "<p>Привет</p>"),
            );
            assert_eq!(read, "Привет");
            let read = html_read(
                with(1251, 0x0409),
                subject,
                html(WINDOWS_1251, "<p>Привет</p>"),
            );
            assert_eq!(read, "Привет");
        }
        let unicode = |props: Vec<u8>, subject: &str, body: Vec<u8>| {
            let streams = [
                ("/__properties_version1.0", props),
                (
                    "/__substg1.0_0037001F",
                    subject.encode_utf16().flat_map(u16::to_le_bytes).collect(),
                ),
                ("/__substg1.0_10130102", body),
            ];
            let email = in_both(&streams).unwrap();
            email.elements.last().unwrap().text.clone()
        };
        let read = unicode(
            with(1252, 0x0419),
            "Отчёт",
            html(WINDOWS_1251, "<p>Привет</p>"),
        );
        assert_eq!(read, "Привет");
        for (props, page, text) in [
            (with(1251, 0x0409), WINDOWS_1251, "Привет"),
            (with(932, 0x0409), SHIFT_JIS, "会議は木曜日です"),
            (with(1250, 0x0407), WINDOWS_1250, "Schůzka přesunuta"),
            // UTF-16 stated for the Unicode strings, beside the page of the
            // 8-bit ones.
            (
                [
                    &pages(1200, Some(0x0409))[..],
                    &prop(MESSAGE_CODEPAGE, 0x0003, 936),
                ]
                .concat(),
                GBK,
                "会议改到星期四",
            ),
        ] {
            let read = unicode(props, "Termin", html(page, &format!("<p>{text}</p>")));
            assert_eq!(read, text);
        }
        // Their language's where they were found to be in it, beside a page
        // declared of two bytes a character, which does not read letters
        // alone.
        let read = html_read(
            with(936, 0x0419),
            &WINDOWS_1251.encode("в и к о с у я ж").0,
            html(WINDOWS_1251, "<p>Привет</p>"),
        );
        assert_eq!(read, "Привет");
        // A page of seven bits does not read 8-bit bytes: its language's.
        let read = html_read(with(50220, 0x0411), b"", html(SHIFT_JIS, "<p>会議</p>"));
        assert_eq!(read, "会議");
        // Their language's, where it is, and where the page declared is
        // UTF-8, which the body is not in.
        let read = html_read(
            with(65001, 0x0419),
            &russian,
            html(WINDOWS_1251, "<p>Привет</p>"),
        );
        assert_eq!(read, "Привет");
        let read = html_read(
            with(65001, 0x0419),
            b"",
            html(WINDOWS_1251, "<p>Привет</p>"),
        );
        assert_eq!(read, "Привет");
        let read = html_read(
            with(65001, 0x0419),
            "Отчёт".as_bytes(),
            html(WINDOWS_1251, "<p>Привет</p>"),
        );
        assert_eq!(read, "Привет");
        let read = html_read(
            with(50220, 0x0419),
            &russian,
            html(WINDOWS_1251, "<p>Привет</p>"),
        );
        assert_eq!(read, "Привет");
    }

    #[test]
    fn an_html_body_under_us_ascii_latin_1_or_windows_1252_is_read_as_mail_reads_them() {
        use encoding_rs::{UTF_8, WINDOWS_1251, WINDOWS_1252};
        let html = |page: &'static Encoding, text: &str| page.encode(text).0.into_owned();
        let named = format!("<meta charset=\"windows-1251\"><p>{}</p>", "Привет");
        for cpid in [20127, 28591, 1252] {
            let read = |bytes| html_read(pages(cpid, Some(0x0419)), b"", bytes);
            assert_eq!(read(html(UTF_8, "<p>Zoé</p>")), "Zoé", "{cpid}");
            assert_eq!(read(html(WINDOWS_1252, "<p>Zoé</p>")), "Zoé", "{cpid}");
            assert_eq!(read(html(WINDOWS_1251, &named)), "Привет", "{cpid}");
        }
        // A page named otherwise is believed.
        let read = html_read(pages(1250, None), b"", html(UTF_8, "<p>Zoé</p>"));
        assert_eq!(read, "ZoĂ©");
        let read = html_read(pages(1251, None), b"", html(UTF_8, "<p>Привет</p>"));
        assert_eq!(read, "РџСЂРёРІРµС‚");
    }

    #[test]
    fn a_message_with_no_body_is_found_in_its_language_by_its_names() {
        use encoding_rs::{EUC_KR, GBK};
        for (page, lcid, text) in [
            (GBK, 0x0804, ["通知", "联通", "", "王伟", "合同.txt"]),
            (EUC_KR, 0x0412, ["회의", "부산", "", "김철수", "자료.txt"]),
            // The subject, alone, reads as UTF-8; a sender's, a recipient's
            // or an attachment's name, half lost to it, tells.
            (GBK, 0x0804, ["通知", "联通", "", "", ""]),
            // A name that reads as the start of a character of UTF-8, and as
            // nothing before it, is not a cut.
            (GBK, 0x0804, ["通知", "涓", "", "", ""]),
            (GBK, 0x0804, ["通知", "", "", "王伟", ""]),
            (GBK, 0x0804, ["通知", "", "", "", "合同.txt"]),
        ] {
            let mut strings = text.map(|t| page.encode(t).0.into_owned());
            let mut want = text.map(String::from);
            if text[4].is_empty() {
                // The attachment is kept, under a name of ASCII.
                strings[4] = b"a.txt".to_vec();
                want[4] = "a.txt".into();
            }
            let email = of_five(pages(65001, Some(lcid)), strings);
            assert_eq!(five(&email), want, "{lcid:04X}");
        }
    }

    #[test]
    fn each_name_of_an_attachment_tells_its_messages_page() {
        // Its long name is blank, its short one in Chinese's page.
        let gbk = |text: &str| encoding_rs::GBK.encode(text).0.into_owned();
        let at = "/__attach_version1.0_#00000000";
        let email = in_both(&[
            ("/__properties_version1.0", pages(65001, Some(0x0804))),
            ("/__substg1.0_0037001E", gbk("通知")),
            (&format!("{at}/__substg1.0_3707001E"), b"  ".to_vec()),
            (&format!("{at}/__substg1.0_3704001E"), gbk("合同.txt")),
            (&format!("{at}/__substg1.0_37010102"), b"x".to_vec()),
        ])
        .unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("通知"));
        assert_eq!(
            email.attachments[0].info.filename.as_deref(),
            Some("合同.txt")
        );
    }

    #[test]
    fn the_strings_that_tell_the_page_are_read_once_whosever_they_are() {
        let name = |text: &str| encoding_rs::GBK.encode(text).0.into_owned();
        let bytes = holding(&[
            ("/__properties_version1.0", pages(65001, Some(0x0804))),
            ("/__substg1.0_0037001E", name("通知")),
            (
                "/__recip_version1.0_#00000000/__substg1.0_3001001E",
                name("王伟"),
            ),
            (
                "/__attach_version1.0_#00000000/__substg1.0_3707001E",
                name("合同.txt"),
            ),
        ]);
        let file = RefCell::new(File {
            cf: CompoundFile::open(Cursor::new(&bytes[..])).unwrap(),
            read: Meter::new(u64::MAX, "bytes"),
            over: None,
            damaged: false,
        });
        let message = Store::message(&file, String::new(), 32, Of::File);
        // Past this, what is read from the file is read again.
        file.borrow_mut().over = Meter::new(0, "bytes").spend(1).err();
        assert_eq!(message.string(SUBJECT).as_deref(), Some("通知"));
        let to: Vec<_> = message
            .recipients()
            .map(|r| r.string(DISPLAY_NAME))
            .collect();
        assert_eq!(to, [Some("王伟".to_string())]);
        let files: Vec<_> = message.attachments().map(|a| a.string(0x3707)).collect();
        assert_eq!(files, [Some("合同.txt".to_string())]);
    }

    #[test]
    fn a_string_its_unicode_stream_holds_takes_no_part_in_finding_the_page() {
        // An 8-bit copy beside it, in Chinese's page, is not what the
        // message reads: the name stays in the page declared.
        let email = in_both(&[
            ("/__properties_version1.0", pages(65001, Some(0x0804))),
            ("/__substg1.0_0037001F", unicode("会议")),
            (
                "/__substg1.0_0037001E",
                encoding_rs::GBK
                    .encode("会议改到星期四，请准备合同。")
                    .0
                    .into_owned(),
            ),
            (
                "/__recip_version1.0_#00000000/__substg1.0_3001001E",
                "José".as_bytes().to_vec(),
            ),
        ])
        .unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("会议"));
        assert_eq!(head.to[0].name.as_deref(), Some("José"));
    }

    #[test]
    fn a_page_of_one_byte_a_character_that_reads_a_string_whole_does_not_tell() {
        // ISO-8859-8 reads Russian's small letters in Windows-1251 as Hebrew,
        // and none of its capitals.
        let email = in_both(&[
            ("/__properties_version1.0", pages(28598, Some(0x0419))),
            (
                "/__substg1.0_0037001E",
                encoding_rs::WINDOWS_1251.encode("привет").0.into_owned(),
            ),
            (
                "/__substg1.0_1000001E",
                encoding_rs::WINDOWS_1251
                    .encode("ПРИВЕТ МИР")
                    .0
                    .into_owned(),
            ),
        ])
        .unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("привет"));
        assert_eq!(email.elements[1].text, "ПРИВЕТ МИР");
    }

    #[test]
    fn a_message_that_declares_no_8_bit_page_is_read_in_its_languages() {
        let russian = || encoding_rs::WINDOWS_1251.encode("Отчёт").0.into_owned();
        let locale = |l| prop(MESSAGE_LOCALE, 0x0003, l);
        // UTF-16 is the page of the Unicode strings, as declared none.
        for (props, subject, read) in [
            (locale(0x0419), russian(), "Отчёт"),
            (
                [pages(1200, None), locale(0x0419)].concat(),
                russian(),
                "Отчёт",
            ),
            (
                [pages(1201, None), locale(0x0419)].concat(),
                russian(),
                "Отчёт",
            ),
            (pages(1200, None), b"caf\xe9".to_vec(), "café"),
            (
                [pages(1251, None), prop(MESSAGE_CODEPAGE, 0x0003, 1200)].concat(),
                russian(),
                "Отчёт",
            ),
        ] {
            let props = match props.len() {
                16 => [vec![0u8; 32], props].concat(),
                _ => props,
            };
            let email = in_both(&[
                ("/__properties_version1.0", props),
                ("/__substg1.0_0037001E", subject),
            ])
            .unwrap();
            assert_eq!(email.elements[0].text, format!("Subject: {read}"));
        }
    }

    #[test]
    fn a_name_that_does_not_read_is_said_for_its_attachment_alone() {
        // The message's language has its names read first, to find its
        // page: that one does not read is said once, for its attachment.
        let mut bytes = holding(&[
            ("/__properties_version1.0", pages(65001, Some(0x0409))),
            ("/__substg1.0_0037001F", unicode("Plan")),
            (
                "/__attach_version1.0_#00000000/__substg1.0_3707001E",
                vec![b'n'; 6_000],
            ),
            (
                "/__attach_version1.0_#00000000/__substg1.0_37010102",
                b"text".to_vec(),
            ),
        ]);
        let at = places(&bytes, 6_000)[0];
        bytes[at..at + 4].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
        let email = crate::parse(&bytes).unwrap();
        assert_eq!(email.left_out, ["part of attachment with no name"]);
        assert_eq!(email.attachments.len(), 1);
    }

    #[test]
    fn a_recipient_and_an_attachment_are_in_their_messages_language() {
        let email = in_both(&[
            ("/__properties_version1.0", pages(65001, Some(1031))),
            ("/__substg1.0_0037001F", unicode("Files")),
            (
                "/__recip_version1.0_#00000000/__substg1.0_3001001E",
                b"J\xfcrgen".to_vec(),
            ),
            (
                "/__attach_version1.0_#00000000/__substg1.0_3707001E",
                b"\xdcbersicht.txt".to_vec(),
            ),
            (
                "/__attach_version1.0_#00000000/__substg1.0_37010102",
                b"text".to_vec(),
            ),
        ])
        .unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.to[0].name.as_deref(), Some("Jürgen"));
        assert_eq!(
            email.attachments[0].info.filename.as_deref(),
            Some("Übersicht.txt")
        );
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

    /// Where a message attached whole is, in the message it is attached to.
    const WITHIN: &str = "/__attach_version1.0_#00000000/__substg1.0_3701000D";

    /// A message with the body `body`, of 30 recipients that do not read,
    /// in the storage `dir`.
    fn of_lost_recipients(dir: &str, body: (&str, Vec<u8>)) -> Vec<(String, Vec<u8>)> {
        let mut streams = vec![
            (format!("{dir}/__substg1.0_0037001F"), unicode("Plan")),
            (format!("{dir}/{}", body.0), body.1),
        ];
        for i in 0..30 {
            let recipient = format!("{dir}/__recip_version1.0_#{i:08X}");
            streams.push((format!("{recipient}/__properties_version1.0"), vec![0; 8]));
        }
        streams
    }

    #[test]
    fn a_body_made_after_the_recipients_are_read_is_said_before_them() {
        // Stored as it is, and no RTF: it inflates, and its reader refuses
        // it, once the recipients have been said to be lost.
        let rtf = [&[0; 8][..], b"MELA", &[0; 4], b"no RTF"].concat();
        let root = || ("/__properties_version1.0".to_string(), vec![0u8; 32]);
        for (dir, of) in [("", ""), (WITHIN, "in Plan.eml: ")] {
            let mut streams = vec![root()];
            streams.extend(of_lost_recipients(
                dir,
                ("__substg1.0_10090102", rtf.clone()),
            ));
            let streams: Vec<(&str, Vec<u8>)> = (streams.iter())
                .map(|(p, b)| (p.as_str(), b.clone()))
                .collect();
            let said = in_both(&streams).unwrap().left_out;
            assert_eq!(said.len(), 21, "{said:?}");
            assert!(said[0].starts_with(&format!("{of}the body (")), "{said:?}");
            assert!(said[1].starts_with(&format!("{of}a recipient")), "{said:?}");
            assert_eq!(said[20], "and 11 more");
        }
        // Nor does a body too large for what is left come after them.
        let mut streams = vec![root()];
        let body = ("__substg1.0_1000001F", unicode(&"x".repeat(400_000)));
        streams.extend(of_lost_recipients(WITHIN, body));
        let streams: Vec<(&str, Vec<u8>)> = (streams.iter())
            .map(|(p, b)| (p.as_str(), b.clone()))
            .collect();
        let email = fluree_doc_model::budget::within(512 << 10, || in_both(&streams)).unwrap();
        let said = email.left_out;
        let body = "in Plan.eml: the body (its .eml would hold";
        assert!(said[0].starts_with(body), "{said:?}");
        assert_eq!(said[20], "and 11 more");
    }

    #[test]
    fn an_attachment_left_out_is_said_once_whatever_else_of_it_does_not_read() {
        // In a message attached whole: a file whose name does not read. The
        // `n` bytes of its data fit the budget, or do not.
        let file = format!("{WITHIN}/__attach_version1.0_#00000000");
        let carrying = |n: usize| {
            let mut bytes = holding(&[
                ("/__properties_version1.0", vec![0u8; 32]),
                (&format!("{WITHIN}/__substg1.0_0037001F"), unicode("Within")),
                (&format!("{file}/__substg1.0_3707001E"), vec![b'n'; 6_000]),
                (&format!("{file}/__substg1.0_37010102"), vec![b'x'; n]),
            ]);
            let at = places(&bytes, 6_000)[0];
            bytes[at..at + 4].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
            let read = || crate::parse(&bytes).unwrap();
            fluree_doc_model::budget::within(512 << 10, read).left_out
        };
        let named = "in Within.eml: ";
        assert_eq!(
            carrying(10),
            [format!("{named}part of attachment with no name")]
        );
        let said = carrying(400_000);
        assert_eq!(said.len(), 1, "{said:?}");
        let left = format!("{named}attachment with no name (its .eml would hold");
        assert!(said[0].starts_with(&left), "{said:?}");

        // The message attached whole itself, its name not read: its subject
        // of `n` characters fits, or does not.
        let attached = |n: usize| {
            let mut bytes = holding(&[
                ("/__properties_version1.0", vec![0u8; 32]),
                (
                    "/__attach_version1.0_#00000000/__substg1.0_3707001E",
                    vec![b'n'; 6_000],
                ),
                (
                    &format!("{WITHIN}/__substg1.0_0037001F"),
                    unicode(&"s".repeat(n)),
                ),
            ]);
            let at = places(&bytes, 6_000)[0];
            bytes[at..at + 4].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
            let read = || crate::parse(&bytes).unwrap();
            fluree_doc_model::budget::within(512 << 10, read)
        };
        let email = attached(4);
        assert_eq!(email.attachments.len(), 1);
        assert_eq!(email.left_out, ["part of attachment with no name"]);
        let email = attached(600_000);
        assert!(email.attachments.is_empty());
        assert_eq!(email.left_out.len(), 1, "{:?}", email.left_out);
        let left = "attachment with no name (its .eml would hold";
        assert!(email.left_out[0].starts_with(left), "{:?}", email.left_out);
    }

    #[test]
    fn the_nuls_that_end_a_rich_text_body_are_no_text_wherever_it_is() {
        let rtf = [&[0; 8][..], b"MELA", &[0; 4], b"{\\rtf1 Approved.}\0\0\0"].concat();
        let email = in_both(&[
            ("/__properties_version1.0", vec![0u8; 32]),
            ("/__substg1.0_0037001F", unicode("Outer")),
            ("/__substg1.0_10090102", rtf.clone()),
            (&format!("{WITHIN}/__substg1.0_0037001F"), unicode("Within")),
            (&format!("{WITHIN}/__substg1.0_10090102"), rtf),
        ])
        .unwrap();
        let within = crate::parse(&email.attachments[0].bytes).unwrap();
        for (read, subject) in [(&email, "Outer"), (&within, "Within")] {
            let texts: Vec<&str> = read.elements.iter().map(|e| e.text.as_str()).collect();
            assert_eq!(texts, [&format!("Subject: {subject}"), "Approved."]);
        }
    }

    #[test]
    fn a_message_refused_for_its_body_says_which_body() {
        let html = "<p>Quarterly figures</p>".repeat(5_000).into_bytes();
        let rich = format!("{{\\rtf1 {}}}", "Quarterly figures\\par ".repeat(5_000));
        let rich = [&[0; 8][..], b"MELA", &[0; 4], rich.as_bytes()].concat();
        for (stream, body, named) in [
            ("/__substg1.0_10130102", html, "its HTML body, "),
            ("/__substg1.0_10090102", rich, "its rich text body, "),
        ] {
            let streams = [("/__properties_version1.0", vec![0u8; 32]), (stream, body)];
            let tnef = crate::tnef::tests::of_msg(&streams, None);
            for bytes in [holding(&streams), tnef] {
                let read = || crate::parse(&bytes);
                let refused = fluree_doc_model::budget::within(256 << 10, read);
                let why = refused.map(|e| e.elements.len()).unwrap_err().to_string();
                assert!(
                    why.starts_with(&format!("email too large: {named}")),
                    "{why}"
                );
            }
        }
    }

    #[test]
    fn a_tree_of_messages_attached_whole_is_left_out_alike_in_both_formats() {
        // Two attached in each, five deep, their text and names in 8 bits
        // of the page of their language: what the strings read to find it
        // take, read once, is not spent twice in a `.msg`.
        let text = |s: &str| encoding_rs::GBK.encode(s).0.into_owned();
        let mut streams = vec![(
            "/__properties_version1.0".to_string(),
            pages(65001, Some(0x0804)),
        )];
        let mut level = vec![String::new()];
        for depth in 0..=5 {
            let mut next = Vec::new();
            for dir in &level {
                let body = text(&"报告已批准。".repeat(200));
                streams.push((format!("{dir}/__substg1.0_0037001E"), text("通知")));
                streams.push((format!("{dir}/__substg1.0_1000001E"), body));
                for i in 0..if depth < 5 { 2 } else { 0 } {
                    let file = format!("{dir}/__attach_version1.0_#{i:08X}");
                    next.push(format!("{file}/__substg1.0_3701000D"));
                }
            }
            level = next;
        }
        let streams: Vec<(&str, Vec<u8>)> = (streams.iter())
            .map(|(p, b)| (p.as_str(), b.clone()))
            .collect();
        for kib in [128, 256, 512, 1024, 4096] {
            let read = || in_both(&streams).unwrap();
            let email = fluree_doc_model::budget::within(kib << 10, read);
            assert_eq!(email.left_out.is_empty(), kib == 4096, "{kib} KiB");
            let late = (email.left_out.iter()).find(|n| n.contains("left out: with it"));
            assert_eq!(late, None, "{kib} KiB");
            assert!(email.elements[1].text.starts_with("报告已批准。"));
        }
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
}
