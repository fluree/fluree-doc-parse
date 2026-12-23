//! Outlook's `.msg`: an OLE compound file that holds a message as its MAPI
//! properties, one stream each, with a storage per recipient and per
//! attachment ([MS-OXMSG]).
//!
//! A message Outlook received keeps its internet header in the transport
//! headers property, which is the most complete account of who sent it to
//! whom, when, and in reply to what. One it sent or drafted has none, and
//! is read from the properties instead.

use crate::mime::Headers;
use crate::{address, date, eml, markup, AttachedFile, Body, EmailError, Read};
use cfb::CompoundFile;
use encoding_rs::{DecoderResult, Encoding};
use fluree_doc_model::budget::{Budget, Meter, TooLarge};
use fluree_doc_model::{Mailbox, Message};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Cursor, Read as _};
use std::rc::Rc;

const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// An embedded message nests a whole message inside an attachment; a bound
/// on how deep that goes keeps a hostile file finite.
const MAX_DEPTH: usize = 8;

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
    /// Whether a stream did not read since this was last asked.
    damaged: bool,
    /// [`Email::left_out`](crate::Email::left_out), those of the messages
    /// attached whole among them.
    left_out: Vec<String>,
}

impl File<'_> {
    /// A stream's bytes: `None` where there is no such stream, and where it
    /// does not read, which is then said ([`File::leave_out`]).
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

    /// Say `what` is left out, where `lost` or a stream of it did not read.
    fn leave_out(&mut self, lost: bool, what: impl FnOnce() -> String) {
        if std::mem::take(&mut self.damaged) || lost {
            self.left_out.push(what());
        }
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
    // One budget for the message and those embedded in it, spent by each
    // HTML body read to choose the text, then by the body.
    let mut budget = Budget::default();
    let mut file = File {
        cf,
        read: Meter::new(
            2 * bytes.len() as u64,
            "bytes of streams, twice the file: some are named again",
        ),
        over: None,
        damaged: false,
        left_out: Vec::new(),
    };
    let m = message(&mut file, "", 32, 0, &mut budget, Of::File);
    if let Some(e) = file.over {
        return Err(EmailError::TooLarge(e));
    }
    Ok(Read {
        own: m.own,
        header: m.header,
        body: m.body,
        attachments: m.attachments,
        set_aside: Vec::new(),
        shown: Vec::new(),
        shown_unread: false,
        budget,
        around: Vec::new(),
        left_out: file.left_out,
        provenance: "msg",
    })
}

struct Msg {
    own: Message,
    header: String,
    body: Body,
    attachments: Vec<AttachedFile>,
}

// Property identifiers, from [MS-OXPROPS].
const SUBJECT: u16 = 0x0037;
const SENT_REPRESENTING_NAME: u16 = 0x0042;
const TRANSPORT_HEADERS: u16 = 0x007D;
const SENDER_ADDR_TYPE: u16 = 0x0C1E;
const SENDER_EMAIL: u16 = 0x0C1F;
const SENDER_NAME: u16 = 0x0C1A;
const RECIPIENT_TYPE: u16 = 0x0C15;
const DISPLAY_BCC: u16 = 0x0E02;
const DISPLAY_CC: u16 = 0x0E03;
const DISPLAY_TO: u16 = 0x0E04;
const BODY: u16 = 0x1000;
const HTML: u16 = 0x1013;
const INTERNET_MESSAGE_ID: u16 = 0x1035;
const INTERNET_REFERENCES: u16 = 0x1039;
const IN_REPLY_TO: u16 = 0x1042;
const DISPLAY_NAME: u16 = 0x3001;
const ADDR_TYPE: u16 = 0x3002;
const EMAIL_ADDRESS: u16 = 0x3003;
const ATTACH_DATA: u16 = 0x3701;
const ATTACH_FILENAME: u16 = 0x3704;
const ATTACH_METHOD: u16 = 0x3705;
const ATTACH_LONG_FILENAME: u16 = 0x3707;
const ATTACH_MIME_TAG: u16 = 0x370E;
const ATTACH_CONTENT_ID: u16 = 0x3712;
const SMTP_ADDRESS: u16 = 0x39FE;
const SENDER_SMTP: u16 = 0x5D01;
const SENT_REPRESENTING_SMTP: u16 = 0x5D02;
const CLIENT_SUBMIT_TIME: u16 = 0x0039;
const DELIVERY_TIME: u16 = 0x0E06;
const CREATION_TIME: u16 = 0x3007;
const INTERNET_CPID: u16 = 0x3FDE;
const MESSAGE_CODEPAGE: u16 = 0x3FFD;
const MESSAGE_LOCALE: u16 = 0x3FF1;
const ATTACHMENT_HIDDEN: u16 = 0x7FFE;
/// An attachment's names, the first that reads standing for it.
const ATTACH_NAMES: [u16; 3] = [ATTACH_LONG_FILENAME, ATTACH_FILENAME, DISPLAY_NAME];
/// `ATTACH_METHOD` for a message attached whole.
const ATTACH_EMBEDDED_MSG: u32 = 5;

/// Where a storage stands, which it takes its code pages from where it
/// states none.
#[derive(Clone, Copy)]
enum Of<'p> {
    /// The file's own message.
    File,
    /// A message attached whole to this one's message: its 8-bit strings are
    /// found to be in its language's page apart.
    Attached(&'p Store<'p>),
    /// A recipient or an attachment of this message: its strings go with
    /// the message's.
    Part(&'p Store<'p>),
}

/// A storage's streams and fixed-size properties, read on demand.
struct Store<'s> {
    dir: &'s str,
    /// Fixed-size properties by id: the 8 value bytes.
    fixed: HashMap<u16, [u8; 8]>,
    /// The code page declared for the 8-bit strings, else the one of the
    /// message or the storage it stands in ([`Of`]).
    declared: Option<&'static Encoding>,
    /// For 8-bit strings, which predate Unicode in the format: the one
    /// declared, else that of the language, else Windows-1252.
    codepage: &'static Encoding,
    /// For the 8-bit strings [`Self::codepage`] does not read: that of the
    /// message's language, where it or the storage it stands in states one.
    locale: Option<&'static Encoding>,
    /// Whether the message's 8-bit strings together are in [`Self::locale`]:
    /// a name of two characters does not tell, the body or the names beside
    /// it do.
    all_in_locale: bool,
    /// The 8-bit strings read to find that out, by stream: the message's,
    /// its recipients' and its attachments'.
    read: Rc<HashMap<String, Vec<u8>>>,
}

impl<'s> Store<'s> {
    /// `header_len` is the property stream's header: 32 bytes at the root,
    /// 24 in an embedded message, 8 for a recipient or an attachment.
    fn open(file: &mut File, dir: &'s str, header_len: usize, of: Of) -> Self {
        let mut fixed = HashMap::new();
        if let Some(b) = file.stream(&format!("{dir}/__properties_version1.0")) {
            for rec in b.get(header_len..).unwrap_or(&[]).as_chunks::<16>().0 {
                let tag = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
                let mut value = [0u8; 8];
                value.copy_from_slice(&rec[8..16]);
                fixed.insert((tag >> 16) as u16, value);
            }
        }
        let long = |v: &[u8; 8]| u32::from_le_bytes([v[0], v[1], v[2], v[3]]);
        let (around, part) = match of {
            Of::File => (None, None),
            Of::Attached(s) => (Some(s), None),
            Of::Part(s) => (Some(s), Some(s)),
        };
        let own_locale = fixed
            .get(&MESSAGE_LOCALE)
            .and_then(|v| locale_encoding(long(v)));
        // UTF-16 is the page of the Unicode strings, not of the 8-bit ones;
        // a page unknown, or the system's (0), is none declared. A message
        // attached whole that states its language and no page is in its
        // language's, not in a page of another language its message
        // declares; UTF-8, which any language's text may be in, it takes,
        // its strings then telling which of the two they are in.
        let declared = [MESSAGE_CODEPAGE, INTERNET_CPID]
            .iter()
            .filter_map(|id| fixed.get(id).and_then(|v| encoding(long(v))))
            .find(|&page| page != encoding_rs::UTF_16LE && page != encoding_rs::UTF_16BE)
            .or_else(|| match of {
                Of::Attached(_) if own_locale.is_some() => around
                    .and_then(|s| s.declared)
                    .filter(|&page| page == encoding_rs::UTF_8),
                _ => around.and_then(|s| s.declared),
            });
        let locale = own_locale.or(around.and_then(|s| s.locale));
        let mut store = Store {
            dir,
            fixed,
            declared,
            codepage: declared.or(locale).unwrap_or(encoding_rs::WINDOWS_1252),
            locale,
            all_in_locale: part.is_some_and(|p| p.all_in_locale),
            read: part.map(|p| Rc::clone(&p.read)).unwrap_or_default(),
        };
        if let (None, Some(page)) = (part, store.locale) {
            let mut read = HashMap::new();
            // One that does not read is said where its text is needed.
            let damaged = file.damaged;
            for path in store.voters(file) {
                if let Some(b) = file.stream(&path) {
                    read.insert(path, b);
                }
            }
            file.damaged = damaged;
            let texts: Vec<&[u8]> = read.values().map(Vec::as_slice).collect();
            store.all_in_locale = kept_in(page, store.codepage, &texts);
            store.read = Rc::new(read);
        }
        store
    }

    /// The 8-bit streams of the strings that tell a message's page: its
    /// subject, its sender's name and its body, and the names of its
    /// recipients and attachments, each where it has no UTF-16 stream.
    fn voters(&self, file: &File) -> Vec<String> {
        let eight_bit = |dir: &str, id: u16| {
            let path = |ty| stream_path(dir, id, ty);
            (!file.cf.is_stream(path("001F")))
                .then(|| path("001E"))
                .filter(|p| file.cf.is_stream(p))
        };
        let mut out: Vec<String> = [SUBJECT, SENDER_NAME, BODY]
            .iter()
            .filter_map(|&id| eight_bit(self.dir, id))
            .collect();
        for dir in self.children(file, "__recip_version1.0_") {
            out.extend(eight_bit(&dir, DISPLAY_NAME));
        }
        for dir in self.children(file, "__attach_version1.0_") {
            out.extend(ATTACH_NAMES.iter().filter_map(|&id| eight_bit(&dir, id)));
        }
        out
    }

    /// The page the message's 8-bit strings were found in, for text that
    /// tells none itself and is not UTF-8: its language's, where its strings
    /// past ASCII were found to be in it; else the one it declares, where
    /// that reads bytes past ASCII other than UTF-8 does (not UTF-8, which
    /// the text is not in, nor a page of seven bits); else its language's,
    /// where it states one; else Windows-1252. With no 8-bit string past
    /// ASCII, as in a message of Unicode strings, nothing was found either
    /// way, and the page declared stands, as the strings' does, unless it is
    /// Windows-1252, a default stated for a message of any language: its
    /// language's is then taken.
    fn eight_bit_page(&self) -> &'static Encoding {
        let told = self.read.values().any(|b| !b.is_ascii());
        let declared = self
            .declared
            .filter(|&page| page != encoding_rs::UTF_8 && page.is_ascii_compatible());
        match (self.locale, declared) {
            (Some(locale), _) if self.all_in_locale => locale,
            (_, Some(page)) if told || page != encoding_rs::WINDOWS_1252 => page,
            (locale, _) => locale.unwrap_or(encoding_rs::WINDOWS_1252),
        }
    }

    /// The stream of the property `id` in the format's type `ty`.
    fn path(&self, id: u16, ty: &str) -> String {
        stream_path(self.dir, id, ty)
    }

    /// A string property, from its UTF-16 stream or its 8-bit one.
    fn string(&self, file: &mut File, id: u16) -> Option<String> {
        let s = match file.stream(&self.path(id, "001F")) {
            Some(b) => utf16le(&b),
            None => {
                let path = self.path(id, "001E");
                let b = match self.read.get(&path) {
                    Some(b) => Cow::Borrowed(b),
                    None => Cow::Owned(file.stream(&path)?),
                };
                // The message decides those its declared page does not tell.
                // The internet headers are as the message was sent, and are
                // long: a stray byte among them does not move them.
                let page = self
                    .locale
                    .filter(|&page| match (self.all_in_locale, id) {
                        (true, TRANSPORT_HEADERS) => !told_past_loss(page, self.codepage, &b),
                        (true, _) => !told(page, self.codepage, &b),
                        (false, _) => kept_in(page, self.codepage, &[&b]),
                    })
                    .unwrap_or(self.codepage);
                page.decode_without_bom_handling(&b).0.into_owned()
            }
        };
        let s = s.trim_end_matches('\0').trim();
        (!s.is_empty()).then(|| s.to_string())
    }

    fn binary(&self, file: &mut File, id: u16) -> Option<Vec<u8>> {
        file.stream(&self.path(id, "0102"))
    }

    fn long(&self, id: u16) -> Option<u32> {
        self.fixed
            .get(&id)
            .map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }

    fn time(&self, id: u16) -> Option<String> {
        self.fixed
            .get(&id)
            .and_then(|v| date::filetime(u64::from_le_bytes(*v)))
    }

    /// The storages directly under this one whose names start `prefix`.
    fn children(&self, file: &File, prefix: &str) -> Vec<String> {
        let dir = if self.dir.is_empty() { "/" } else { self.dir };
        let mut out: Vec<String> = file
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
}

/// The stream of the property `id` in the storage `dir`, in the format's
/// type `ty`.
fn stream_path(dir: &str, id: u16, ty: &str) -> String {
    format!("{dir}/__substg1.0_{id:04X}{ty}")
}

/// Whether `texts` are in `locale`, the code page of their message's
/// language, and not in `declared`, the one the message names: that may be
/// the one it was sent in (UTF-8, ISO-2022-JP), where Outlook kept the
/// strings in the language's own.
///
/// Of the texts `declared` does not read whole, it does not read half of
/// what they hold past ASCII, and `locale` reads more of it. In a page of
/// two bytes a character, half is enough: by chance, two bytes of a Chinese
/// or Korean character often are a character of UTF-8. A text `declared`
/// reads but for a character cut at its end does not tell, and stays in
/// it; one with a damaged character stays in it too, where it is not half
/// lost in a page of two bytes: Windows-1252 reads any bytes, as other
/// text.
fn kept_in(locale: &'static Encoding, declared: &'static Encoding, texts: &[&[u8]]) -> bool {
    let (mut lost, mut past_ascii, mut left) = (0, 0, 0);
    for b in texts {
        let n = unread(declared, b);
        // One read whole, or but for its end, does not tell, as [`told`]
        // says (and one read whole has no loss to count).
        if n > 0 && !cut_short(declared, b) {
            lost += n;
            past_ascii += b.iter().filter(|c| !c.is_ascii()).count();
            left += unread(locale, b);
        }
    }
    let enough = match locale.is_single_byte() {
        true => 2 * lost > past_ascii,
        false => 2 * lost >= past_ascii,
    };
    enough && left < lost
}

/// Whether `declared` tells the text `b` is in it, beside a message whose
/// other strings are in `locale`: it reads the whole of it, or all but a
/// character cut at its end, and not by chance. A page of one byte a
/// character reads most texts whole, so its doing so says nothing. Text of
/// one is seldom UTF-8 or of any page of more, where the characters past
/// ASCII it reads tell; that of a Chinese, Japanese or Korean page often
/// is, in part, in characters below U+0800, which are two bytes of UTF-8,
/// seldom in those past. Text all ASCII reads alike in both; that of
/// ISO-2022-JP holding Japanese is told.
fn told(locale: &'static Encoding, declared: &'static Encoding, b: &[u8]) -> bool {
    !declared.is_single_byte() && cut_short(declared, b) && telling(locale, declared, b) > 0
}

/// Whether `declared` tells the long text `b` is in it, past a byte or two
/// it does not read: the characters that tell, as [`told`] counts them,
/// outnumber the bytes lost.
///
/// Beside text in a Chinese, Japanese or Korean page, only characters past
/// U+07FF tell, so headers in UTF-8 whose only letters past ASCII are Latin
/// or Cyrillic do not stay in it: `From: Zoé Durand` is read `Zo茅 Durand`
/// in a message found to be in GBK, `José` reads `Jos챕` in one in EUC-KR.
/// Their bytes are those of short headers of that page that UTF-8 happens
/// to read (`通知` is two characters of UTF-8 below U+0800), which are read
/// in the page as they should be; nothing in the bytes tells the two apart.
fn told_past_loss(locale: &'static Encoding, declared: &'static Encoding, b: &[u8]) -> bool {
    !declared.is_single_byte() && telling(locale, declared, b) > unread(declared, b)
}

/// How many of the characters `declared` reads in `b` tell it is in
/// `declared` beside text in `locale`: past ASCII, or past U+07FF where
/// `locale` is of two bytes a character.
fn telling(locale: &'static Encoding, declared: &'static Encoding, b: &[u8]) -> usize {
    let past = match locale.is_single_byte() {
        true => '\u{80}',
        false => '\u{800}',
    };
    declared
        .decode_without_bom_handling(b)
        .0
        .chars()
        .filter(|&c| c >= past && c != char::REPLACEMENT_CHARACTER)
        .count()
}

/// Whether `page` reads all of `b`, or all but a character cut at its end,
/// as a text cut short does, and some character past ASCII before them.
/// A character cut after two of its bytes or more is a cut in any page.
///
/// A text of a page of one byte a character often ends in a letter that
/// starts a character of UTF-8 (`Zoé`, `Мёд`), the rest all ASCII or read:
/// one byte alone is no cut, but in UTF-8 where it starts a character of
/// two bytes (`C2` to `DF`) of the script of one before it: one whose first
/// byte is the same or beside it (`D0` or `D1` in Cyrillic), or in Latin,
/// where both are of `C3` to `C5`, as a Latin or Cyrillic name cut inside
/// its last letter ends (`Zoé Lef` and the first byte of `è`, `Jan Kova`
/// and that of `ř`). Cyrillic letters past `D1` are of another block: a
/// Kazakh name cut inside `Қ` (`D2`) after letters of `D0` alone is no cut,
/// as `D3` starts the character two letters of Windows-1250 read as
/// (`ÓŁ`). Two letters of a page of one byte
/// often read as a character of UTF-8, but seldom as one that starts as the
/// last letter, or beside it: `ÚŽASNÉ` in Windows-1250 (`ÚŽ` reads `ڎ`,
/// then `É`, `C9`), `ВІД` in Windows-1251, are no cut. Where they do, the
/// text is taken for one cut: `NESCAFÉ® FRAPPÉ` in Windows-1252, whose
/// `É®` reads `ɮ`, `C9 AE`, and which ends in `É`, `C9`.
fn cut_short(page: &'static Encoding, b: &[u8]) -> bool {
    let mut decoder = page.new_decoder_without_bom_handling();
    let mut text = [0u8; 1024];
    let (mut at, mut past_ascii) = (0, false);
    loop {
        let (result, read, written) =
            decoder.decode_to_utf8_without_replacement(&b[at..], &mut text, false);
        at += read;
        past_ascii |= !text[..written].is_ascii();
        match result {
            DecoderResult::InputEmpty => break,
            DecoderResult::OutputFull => {}
            DecoderResult::Malformed(..) => return false,
        }
    }
    // The bytes of a character it holds back, which only the end tells.
    let held = match decoder.decode_to_utf8_without_replacement(&[], &mut text, true) {
        (DecoderResult::Malformed(bad, _), _, _) => usize::from(bad),
        _ => 0,
    };
    // Where one byte is held it starts a character (C0 and C1 start none),
    // of two bytes below E0. Every byte before it was read, so one of them
    // of its script starts a character of UTF-8: the same byte or one beside
    // it, or any of C3 to C5 where it is one of them, Latin letters (`á` and
    // `ř` of `Kovář`). E0, beside DF, starts one of three bytes, and is
    // taken as well.
    let latin = |c: u8| (0xC3..=0xC5).contains(&c);
    let two_byte_lead = page == encoding_rs::UTF_8
        && match b.split_last() {
            Some((&last @ ..=0xDF, before)) => before
                .iter()
                .any(|&c| c.abs_diff(last) <= 1 || latin(c) && latin(last)),
            _ => false,
        };
    past_ascii && (held != 1 || two_byte_lead)
}

/// How many of the bytes of `b` past ASCII `page` does not read.
fn unread(page: &'static Encoding, b: &[u8]) -> usize {
    let mut decoder = page.new_decoder_without_bom_handling();
    let mut text = [0u8; 1024];
    let (mut at, mut unread) = (0, 0);
    loop {
        let (result, read, _) =
            decoder.decode_to_utf8_without_replacement(&b[at..], &mut text, true);
        at += read;
        match result {
            DecoderResult::InputEmpty => return unread,
            DecoderResult::OutputFull => {}
            // Bytes not read, then bytes read past them.
            DecoderResult::Malformed(bad, past) => {
                let end = at - usize::from(past);
                let bad = &b[end - usize::from(bad)..end];
                unread += bad.iter().filter(|c| !c.is_ascii()).count();
            }
        }
    }
}

fn utf16le(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// A Windows code page's encoding, for the ones mail is written in; `None`
/// for one unknown, and for 0, which stands for the system's.
fn encoding(cp: u32) -> Option<&'static Encoding> {
    use encoding_rs::*;
    Some(match cp {
        65001 | 20127 => UTF_8,
        1200 => UTF_16LE,
        1201 => UTF_16BE,
        866 => IBM866,
        1252 | 28591 => WINDOWS_1252,
        874 => WINDOWS_874,
        932 => SHIFT_JIS,
        936 => GBK,
        949 | 51949 => EUC_KR,
        950 => BIG5,
        1250 => WINDOWS_1250,
        1251 => WINDOWS_1251,
        1253 => WINDOWS_1253,
        1254 | 28599 => WINDOWS_1254,
        1255 => WINDOWS_1255,
        1256 => WINDOWS_1256,
        1257 => WINDOWS_1257,
        1258 => WINDOWS_1258,
        20866 => KOI8_R,
        21866 => KOI8_U,
        28592 => ISO_8859_2,
        28593 => ISO_8859_3,
        28594 => ISO_8859_4,
        28595 => ISO_8859_5,
        28596 => ISO_8859_6,
        28597 => ISO_8859_7,
        28598 => ISO_8859_8,
        38598 => ISO_8859_8_I,
        28603 => ISO_8859_13,
        28605 => ISO_8859_15,
        50220..=50222 => ISO_2022_JP,
        51932 => EUC_JP,
        54936 => GB18030,
        _ => return None,
    })
}

/// The code page Windows gives a locale's 8-bit text, by its language and
/// script; `None` for a locale of no language (neutral, the user's or the
/// system's default), for a language Windows gives none (Hindi, Georgian,
/// Armenian), and for a locale this table does not list: those of fewer
/// speakers, such as Hawaiian or Inuktitut in Latin script, are left out.
fn locale_encoding(lcid: u32) -> Option<&'static Encoding> {
    let cp = match (lcid & 0x3FF, lcid & 0xFFFF) {
        // The invariant locale's.
        (_, 0x007F) => 1252,
        // Chinese: simplified in China and Singapore, else traditional.
        (0x04, 0x0804 | 0x1004 | 0x0004 | 0x7804) => 936,
        (0x04, _) => 950,
        (0x11, _) => 932,
        (0x12, _) => 949,
        (0x1E, _) => 874,
        (0x2A, _) => 1258,
        // Serbian and Bosnian in Cyrillic script share their language's
        // number with Croatian.
        (0x1A, 0x0C1A | 0x1C1A | 0x201A | 0x281A | 0x301A | 0x641A | 0x6C1A) => 1251,
        // Azerbaijani, Uzbek and Mongolian in Cyrillic script.
        (_, 0x082C | 0x742C | 0x0843 | 0x7843 | 0x0050 | 0x7850) => 1251,
        // Punjabi and Sindhi in Arabic script; Central Kurdish.
        (_, 0x0846 | 0x7C46 | 0x0859 | 0x7C59) | (0x92, _) => 1256,
        // Czech, Hungarian, Polish, Romanian, Croatian, Slovak, Albanian,
        // Slovenian, Turkmen.
        (0x05 | 0x0E | 0x15 | 0x18 | 0x1A | 0x1B | 0x1C | 0x24 | 0x42, _) => 1250,
        // Bulgarian, Russian, Ukrainian, Belarusian, Tajik, Macedonian,
        // Kazakh, Kyrgyz, Tatar, Bashkir, Yakut, Mongolian in Cyrillic.
        (0x02 | 0x19 | 0x22 | 0x23 | 0x28 | 0x2F | 0x3F | 0x40 | 0x44 | 0x6D | 0x85, _)
        | (_, 0x0450) => 1251,
        (0x08, _) => 1253,
        // Turkish; Azerbaijani and Uzbek in Latin script.
        (0x1F | 0x2C | 0x43, _) => 1254,
        (0x0D, _) => 1255,
        // Arabic, Urdu, Persian, Uyghur, Dari.
        (0x01 | 0x20 | 0x29 | 0x80 | 0x8C, _) => 1256,
        // Estonian, Latvian, Lithuanian.
        (0x25..=0x27, _) => 1257,
        // Catalan, Danish, German, English, Spanish, Finnish, French,
        // Icelandic, Italian, Dutch, Norwegian, Portuguese, Romansh,
        // Swedish, Indonesian.
        (0x03 | 0x06 | 0x07 | 0x09..=0x0C | 0x0F | 0x10 | 0x13 | 0x14 | 0x16 | 0x17, _)
        | (0x1D | 0x21, _)
        // Basque, Sorbian, Tswana, Xhosa, Zulu, Afrikaans, Faroese, Sami,
        // Irish, Malay, Swahili, Welsh, Galician, Frisian, Filipino.
        | (0x2D | 0x2E | 0x32 | 0x34..=0x36 | 0x38 | 0x3B | 0x3C | 0x3E | 0x41, _)
        | (0x52 | 0x56 | 0x62 | 0x64, _)
        // Hausa, Yoruba, Quechua, Sotho, Luxembourgish, Greenlandic, Igbo,
        // Mapudungun, Mohawk, Breton, Occitan, Corsican, Alsatian, K'iche',
        // Kinyarwanda, Wolof, Scottish Gaelic.
        | (0x68 | 0x6A..=0x6C | 0x6E..=0x70 | 0x7A | 0x7C | 0x7E, _)
        | (0x82..=0x84 | 0x86..=0x88 | 0x91, _) => 1252,
        _ => return None,
    };
    encoding(cp)
}

fn message(
    file: &mut File,
    dir: &str,
    header_len: usize,
    depth: usize,
    budget: &mut Budget,
    of: Of,
) -> Msg {
    let props = Store::open(file, dir, header_len, of);
    let transport = props
        .string(file, TRANSPORT_HEADERS)
        .map(|t| Headers::parse(&t));
    let mut own = transport
        .as_ref()
        .filter(|h| h.len() > 0)
        .map(eml::message)
        .unwrap_or_default();

    if own.subject.is_none() {
        own.subject = props.string(file, SUBJECT);
    }
    if own.from.is_empty() {
        let name = props
            .string(file, SENDER_NAME)
            .or_else(|| props.string(file, SENT_REPRESENTING_NAME));
        let address = sender_address(file, &props);
        if name.is_some() || address.is_some() {
            own.from = vec![Mailbox { name, address }];
        }
    }
    if own.to.is_empty() && own.cc.is_empty() && own.bcc.is_empty() {
        recipients(file, &props, &mut own);
    }
    if own.date.is_none() {
        own.date = [CLIENT_SUBMIT_TIME, DELIVERY_TIME, CREATION_TIME]
            .iter()
            .find_map(|&id| props.time(id));
    }
    if own.message_id.is_none() {
        own.message_id = props
            .string(file, INTERNET_MESSAGE_ID)
            .map(|s| s.trim_matches(['<', '>']).to_string());
    }
    for (id, slot) in [
        (IN_REPLY_TO, &mut own.in_reply_to),
        (INTERNET_REFERENCES, &mut own.references),
    ] {
        if slot.is_empty() {
            if let Some(v) = props.string(file, id) {
                *slot = v
                    .split_whitespace()
                    .map(|s| s.trim_matches(['<', '>']).to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
    }

    let raw_date = transport
        .as_ref()
        .and_then(|h| h.get("date"))
        .map(str::to_string);
    let shown = raw_date.or_else(|| own.date.as_deref().and_then(date::to_rfc5322));
    let header = crate::header_text(&own, shown.as_deref());

    // The plain text, unless a sender's converter left markup in it.
    let body = match (
        props.string(file, BODY).map(|b| b.replace("\r\n", "\n")),
        html(file, &props),
    ) {
        (Some(p), Some(h)) if markup::unrendered(&p, &h, budget) => Body::Html(h),
        (Some(p), _) => Body::Plain(p),
        (None, Some(h)) => Body::Html(h),
        (None, None) => Body::None,
    };
    file.leave_out(false, || {
        let of = own.subject.as_deref().unwrap_or("with no subject");
        format!("part of message {of}")
    });
    let attachments = attachments(file, &props, depth, budget);
    Msg {
        own,
        header,
        body,
        attachments,
    }
}

/// The sender's internet address. Exchange addresses a sender inside the
/// organisation by directory path (`/O=EXCHANGELABS/OU=…`), which is not an
/// address anyone can write to; the SMTP property holds the one that is.
fn sender_address(file: &mut File, props: &Store) -> Option<String> {
    props
        .string(file, SENDER_SMTP)
        .or_else(|| props.string(file, SENT_REPRESENTING_SMTP))
        .or_else(|| {
            let smtp = props
                .string(file, SENDER_ADDR_TYPE)
                .is_some_and(|t| t.eq_ignore_ascii_case("SMTP"));
            smtp.then(|| props.string(file, SENDER_EMAIL)).flatten()
        })
}

fn recipients(file: &mut File, props: &Store, own: &mut Message) {
    // What the message's own streams lost is told apart from a recipient's.
    let damaged = std::mem::take(&mut file.damaged);
    for dir in props.children(file, "__recip_version1.0_") {
        let r = Store::open(file, &dir, 8, Of::Part(props));
        let name = r.string(file, DISPLAY_NAME);
        let address = r.string(file, SMTP_ADDRESS).or_else(|| {
            let smtp = r
                .string(file, ADDR_TYPE)
                .is_some_and(|t| t.eq_ignore_ascii_case("SMTP"));
            smtp.then(|| r.string(file, EMAIL_ADDRESS)).flatten()
        });
        let none = name.is_none() && address.is_none();
        file.leave_out(none, || match &name {
            Some(n) => format!("part of recipient {n}"),
            None => "a recipient with no name or SMTP address that reads".into(),
        });
        if none {
            continue;
        }
        let mailbox = Mailbox { name, address };
        match r.long(RECIPIENT_TYPE) {
            Some(2) => own.cc.push(mailbox),
            Some(3) => own.bcc.push(mailbox),
            _ => own.to.push(mailbox),
        }
    }
    file.damaged = damaged;
    // A message without recipient storages still lists their names.
    if own.to.is_empty() && own.cc.is_empty() && own.bcc.is_empty() {
        for (id, slot) in [
            (DISPLAY_TO, &mut own.to),
            (DISPLAY_CC, &mut own.cc),
            (DISPLAY_BCC, &mut own.bcc),
        ] {
            if let Some(v) = props.string(file, id) {
                *slot = address::loose(&v);
            }
        }
    }
}

/// The HTML body, in the code page the message declares for its internet
/// form.
fn html(file: &mut File, props: &Store) -> Option<String> {
    if let Some(b) = props.binary(file, HTML) {
        let cpid = props.long(INTERNET_CPID);
        // US-ASCII, Latin-1 and Windows-1252 are stated as often for UTF-8,
        // as in mail (`mime::decode_charset`): UTF-8 where the bytes are, or
        // the charset the page declares, else Windows-1252, which all three
        // are read as. Other pages are believed.
        let weak =
            cpid == Some(20127) || cpid.and_then(encoding) == Some(encoding_rs::WINDOWS_1252);
        let text = match cpid {
            // UTF-16 is the page of the Unicode strings, and may be stated
            // for those and not for these bytes, which then are read as in
            // a page of none, unless they show it: a byte-order mark, or
            // NULs beside many of their bytes, those of ASCII characters.
            Some(1200 | 1201) => match unmarked_utf16(&b) {
                Some((page, units)) => page.decode_without_bom_handling(units).0.into_owned(),
                None => fluree_doc_html::decode_or(&b, props.eight_bit_page()),
            },
            _ if weak => fluree_doc_html::decode_or(&b, encoding_rs::WINDOWS_1252),
            // One unknown, or the system's (0), is none: a byte-order mark
            // tells, else UTF-8 where the bytes are valid, else the charset
            // the page declares, else the page the message's 8-bit strings
            // are found in.
            _ => match cpid.and_then(encoding) {
                Some(page) => page.decode(&b).0.into_owned(),
                None => fluree_doc_html::decode_or(&b, props.eight_bit_page()),
            },
        };
        return Some(text).filter(|t| !t.trim().is_empty());
    }
    props.string(file, HTML)
}

/// The UTF-16 that bytes with no byte-order mark show they are in, and the
/// bytes of its units: NULs at odd places (little-endian, the high bytes of
/// ASCII characters) or at even ones (big-endian), at least four times as
/// many as at the others and at an eighth of the units or more, as markup
/// in UTF-16 has beside Chinese, Japanese or Korean text, whose units hold
/// few, and a first unit that is an ASCII character, as the `<` of markup
/// is (`<\0` little-endian, `\0<` big-endian): 8-bit text
/// with a piece of UTF-16 in it, such as a file's name, starts with two
/// characters of one byte. NULs that end the bytes, padding or a
/// terminator, are left out but for the high byte of the last unit, and so
/// is a byte alone past it.
fn unmarked_utf16(b: &[u8]) -> Option<(&'static Encoding, &[u8])> {
    if Encoding::for_bom(b).is_some() {
        return None;
    }
    let text = b.len() - b.iter().rev().take_while(|&&c| c == 0).count();
    let units = &b[..(text + 1).min(b.len()) & !1];
    let n = units.len() / 2;
    let nuls = |from: usize| {
        units
            .iter()
            .skip(from)
            .step_by(2)
            .filter(|&&c| c == 0)
            .count()
    };
    // Whether the first unit, in this order of its bytes, is an ASCII
    // character.
    let starts_ascii = |unit: fn([u8; 2]) -> u16| {
        units
            .first_chunk::<2>()
            .is_some_and(|&u| (1..0x80).contains(&unit(u)))
    };
    let (odd, even) = (nuls(1), nuls(0));
    // No units at all show nothing: they have no first unit.
    let shows = |one: usize, other: usize| one >= 4 * other && 8 * one >= n;
    if shows(odd, even) && starts_ascii(u16::from_le_bytes) {
        Some((encoding_rs::UTF_16LE, units))
    } else if shows(even, odd) && starts_ascii(u16::from_be_bytes) {
        Some((encoding_rs::UTF_16BE, units))
    } else {
        None
    }
}

fn attachments(
    file: &mut File,
    props: &Store,
    depth: usize,
    budget: &mut Budget,
) -> Vec<AttachedFile> {
    let mut out = Vec::new();
    for dir in props.children(file, "__attach_version1.0_") {
        let a = Store::open(file, &dir, 8, Of::Part(props));
        let filename = ATTACH_NAMES
            .iter()
            .find_map(|&id| a.string(file, id))
            .and_then(|n| crate::base_name(&n));
        let label = format!(
            "attachment {}",
            filename.as_deref().unwrap_or("with no name")
        );
        let embedded = format!("{dir}/__substg1.0_{ATTACH_DATA:04X}000D");
        if a.long(ATTACH_METHOD) == Some(ATTACH_EMBEDDED_MSG) || file.cf.is_storage(&embedded) {
            let held = file.cf.is_storage(&embedded);
            let lost = depth >= MAX_DEPTH || !held;
            file.leave_out(lost, || match (lost, held) {
                (true, true) => format!("{label} (messages attached more than {MAX_DEPTH} deep)"),
                (true, false) => format!("{label} (the message does not hold it)"),
                _ => format!("part of {label}"),
            });
            if lost {
                continue;
            }
            // A message attached whole comes back as an `.eml` of its own,
            // so it reaches its reader as any forwarded message does.
            let inner = message(file, &embedded, 24, depth + 1, budget, Of::Attached(props));
            let bytes = write_eml(&inner);
            let stem = inner
                .own
                .subject
                .clone()
                .or_else(|| {
                    filename
                        .as_deref()
                        .map(|f| f.trim_end_matches(".msg").to_string())
                })
                .unwrap_or_else(|| "message".into());
            out.push(AttachedFile::new(
                Some(format!("{stem}.eml")),
                "message/rfc822".into(),
                false,
                bytes,
            ));
            continue;
        }
        let name_damaged = std::mem::take(&mut file.damaged);
        let data = a.binary(file, ATTACH_DATA);
        let damaged = file.damaged;
        file.damaged |= name_damaged;
        let Some(bytes) = data else {
            file.leave_out(true, || match damaged {
                true => format!("{label} (it does not read)"),
                false => format!("{label} (the message does not hold it)"),
            });
            continue;
        };
        let content_type = a
            .string(file, ATTACH_MIME_TAG)
            .map(|t| t.to_ascii_lowercase())
            .unwrap_or_else(|| guess_type(filename.as_deref()).to_string());
        let hidden = a.fixed.get(&ATTACHMENT_HIDDEN).is_some_and(|v| v[0] != 0);
        let content_id = a.string(file, ATTACH_CONTENT_ID);
        file.leave_out(false, || format!("part of {label}"));
        let inline = hidden || (content_type.starts_with("image/") && content_id.is_some());
        out.push(
            AttachedFile::new(filename, content_type, inline, bytes)
                .with_content_id(content_id.as_deref()),
        );
    }
    out
}

/// A type for an attachment that does not declare one, by its extension.
fn guess_type(filename: Option<&str>) -> &'static str {
    let ext = filename
        .and_then(|f| f.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "ppt" => "application/vnd.ms-powerpoint",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "htm" | "html" => "text/html",
        "md" => "text/markdown",
        "vtt" => "text/vtt",
        "srt" => "application/x-subrip",
        "eml" => "message/rfc822",
        "msg" => "application/vnd.ms-outlook",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "tif" | "tiff" => "image/tiff",
        "zip" => "application/zip",
        "ics" => "text/calendar",
        _ => "application/octet-stream",
    }
}

/// An embedded message as RFC 5322 bytes: its header, its body, and its own
/// attachments base64-encoded in a `multipart/mixed`.
fn write_eml(m: &Msg) -> Vec<u8> {
    let list = |b: &[Mailbox]| {
        b.iter()
            .map(Mailbox::display)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = String::new();
    for (name, boxes) in [("From", &m.own.from), ("To", &m.own.to), ("Cc", &m.own.cc)] {
        if !boxes.is_empty() {
            out.push_str(&format!("{name}: {}\r\n", list(boxes)));
        }
    }
    if let Some(d) = m.own.date.as_deref().and_then(date::to_rfc5322) {
        out.push_str(&format!("Date: {d}\r\n"));
    }
    if let Some(s) = &m.own.subject {
        out.push_str(&format!("Subject: {s}\r\n"));
    }
    if let Some(id) = &m.own.message_id {
        out.push_str(&format!("Message-ID: <{id}>\r\n"));
    }
    out.push_str("MIME-Version: 1.0\r\n");
    let (kind, text) = match &m.body {
        Body::Plain(t) => ("text/plain", t.as_str()),
        Body::Html(h) => ("text/html", h.as_str()),
        Body::None => ("text/plain", ""),
    };
    let body_part = format!(
        "Content-Type: {kind}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        base64_lines(text.as_bytes())
    );
    if m.attachments.is_empty() {
        out.push_str(&body_part);
        return out.into_bytes();
    }
    let boundary = "=_fluree-doc-email-embedded";
    out.push_str(&format!(
        "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n--{boundary}\r\n{body_part}"
    ));
    for a in &m.attachments {
        let name = a
            .info
            .filename
            .as_deref()
            .unwrap_or("attachment")
            .replace('"', "'");
        // The id its body shows it by, so the message written keeps its
        // images where they are drawn. A line break would end the header.
        let cid = a
            .content_id
            .as_deref()
            .filter(|id| !id.contains(['\r', '\n']))
            .map(|id| format!("Content-ID: <{id}>\r\n"))
            .unwrap_or_default();
        out.push_str(&format!(
            "--{boundary}\r\nContent-Type: {}\r\n{cid}Content-Disposition: {}; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            a.info.content_type,
            if a.info.inline { "inline" } else { "attachment" },
            base64_lines(&a.bytes)
        ));
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    out.into_bytes()
}

fn base64_lines(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + bytes.len() / 57 * 2 + 4);
    for (i, chunk) in bytes.chunks(3).enumerate() {
        if i > 0 && i % 19 == 0 {
            out.push_str("\r\n");
        }
        let n =
            chunk.iter().fold(0u32, |acc, &b| acc << 8 | u32::from(b)) << (8 * (3 - chunk.len()));
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write as _;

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
            let email = crate::parse(&holding(&[
                ("/__properties_version1.0", pages(cpid, locale)),
                ("/__substg1.0_0037001E", subject),
            ]))
            .unwrap();
            assert_eq!(
                email.elements[0].text,
                format!("Subject: {read}"),
                "{cpid} {locale:?}"
            );
        }
    }

    #[test]
    fn the_bytes_not_read_are_those_of_the_damaged_character_alone() {
        // A GB18030 sequence broken by its third byte, read past and put
        // back: the é after it is not among those lost.
        let damaged = b"\x81\x30!\xa8\xa6 end";
        assert_eq!(unread(encoding_rs::GB18030, damaged), 1);
        assert_eq!(unread(encoding_rs::UTF_8, "été".as_bytes()), 0);
    }

    #[test]
    fn one_byte_alone_is_a_cut_where_it_starts_a_character_of_two_bytes_of_utf8() {
        use encoding_rs::{GBK, UTF_8, WINDOWS_1251};
        let inside = |text: &str| text.as_bytes()[..text.len() - 1].to_vec();
        assert!(cut_short(UTF_8, &inside("Иван Петров")));
        assert!(cut_short(UTF_8, &inside("Zoé Lefè")));
        assert!(cut_short(UTF_8, &inside("Jan Kovář")));
        assert!(cut_short(UTF_8, &inside("报告")));
        // A letter of a page of one byte that starts one of three bytes.
        assert!(!cut_short(UTF_8, &WINDOWS_1251.encode("Мёд").0));
        assert!(!cut_short(UTF_8, &WINDOWS_1251.encode("Пёс").0));
        assert!(!cut_short(UTF_8, &GBK.encode("涓办").0));
        assert!(!cut_short(
            UTF_8,
            &encoding_rs::WINDOWS_1252.encode("Zoé").0
        ));
        // One that starts one of two bytes, where two letters before it
        // read as a character of UTF-8 of another script.
        for (page, text) in [
            (encoding_rs::WINDOWS_1250, "ÚŽASNÉ"),
            (WINDOWS_1251, "ВІД"),
            (WINDOWS_1251, "ДІМ"),
            (encoding_rs::WINDOWS_1250, "DÓŁ Ń"),
            (encoding_rs::WINDOWS_1253, "ΚΊ Σ"),
        ] {
            let b = page.encode(text).0;
            assert!((0xC2..=0xDF).contains(&b[b.len() - 1]), "{text}");
            assert!(!cut_short(UTF_8, &b), "{text}");
        }
        // Where the two read as one of the same script, it is taken for a
        // cut: what nothing tells apart.
        assert!(cut_short(
            UTF_8,
            &encoding_rs::WINDOWS_1252.encode("NESCAFÉ® FRAPPÉ").0
        ));
        // The script of one before it is that of its first byte or of one
        // beside it, from C2 to DF, or in Latin any of C3 to C5; beside DF,
        // E0 is taken as well.
        let ending = |text: &str, last: u8| [text.as_bytes(), &[last]].concat();
        assert!(cut_short(UTF_8, &ending("ёсть ", 0xD0)));
        assert!(cut_short(UTF_8, &ending("Zoé ", 0xC2)));
        assert!(cut_short(UTF_8, &ending("Zoé ", 0xC5)));
        assert!(cut_short(UTF_8, &ending("ř ", 0xC3)));
        assert!(cut_short(UTF_8, &ending("\u{7c0} ", 0xDF)));
        assert!(cut_short(UTF_8, &ending("\u{800} ", 0xDF)));
        assert!(!cut_short(UTF_8, &ending("ёсть ", 0xCF)));
        assert!(!cut_short(UTF_8, &ending("Zoé ", 0xC1)));
        assert!(!cut_short(UTF_8, &ending("© ", 0xC1)));
        assert!(!cut_short(UTF_8, &ending("© ", 0xC4)));
        assert!(!cut_short(UTF_8, &ending("ƀ ", 0xC3)));
        assert!(!cut_short(UTF_8, &ending("\u{7c0} ", 0xE0)));
        // Cyrillic past D1 is another block: what is not told apart from
        // `DÓŁ Ń`, whose `ÓŁ` reads as a character of D3.
        assert!(!cut_short(UTF_8, &inside("Иван Қ")));
        // Nor where no character past ASCII is before it.
        assert!(!cut_short(UTF_8, b"Zoe \xc3"));
        // In a page of two bytes a character, a byte alone is no cut, even
        // one that would start a character of two bytes of UTF-8.
        let gbk = GBK.encode("王伟").0;
        assert_eq!(gbk[gbk.len() - 2], 0xCE);
        assert!(!cut_short(GBK, &gbk[..gbk.len() - 1]));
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
            let email = crate::parse(&holding(&[
                ("/__properties_version1.0", pages(65001, Some(locale))),
                ("/__substg1.0_0037001E", bytes(subject)),
                ("/__substg1.0_0C1A001E", bytes(name)),
                ("/__substg1.0_1000001E", bytes(body)),
                (
                    "/__recip_version1.0_#00000000/__substg1.0_3001001E",
                    bytes(name),
                ),
            ]))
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
        crate::parse(&holding(&streams)).unwrap()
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
                let email = crate::parse(&holding(&[
                    ("/__properties_version1.0", pages(cpid, Some(lcid))),
                    ("/__substg1.0_007D001E", raw_bytes),
                    ("/__substg1.0_0037001E", page.encode(body).0.into_owned()),
                    ("/__substg1.0_1000001E", page.encode(body).0.into_owned()),
                ]))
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
        let email = crate::parse(&holding(&streams)).unwrap();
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
                let email = crate::parse(&holding(&[
                    ("/__properties_version1.0", pages(65001, Some(lcid))),
                    ("/__substg1.0_007D001E", kept.encode(headers).0.into_owned()),
                    ("/__substg1.0_1000001E", page.encode(body).0.into_owned()),
                ]))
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
        let email = crate::parse(&holding(&[
            ("/__properties_version1.0", pages(1253, Some(0x0419))),
            ("/__substg1.0_007D001E", russian("Subject: Отчёт\r\n\r\n")),
            ("/__substg1.0_1000001E", russian("Тя Т")),
        ]))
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
            let email = crate::parse(&holding(&[
                ("/__properties_version1.0", pages(cpid, Some(lcid))),
                ("/__substg1.0_0037001E", bytes(subject)),
                ("/__substg1.0_0C1A001E", bytes(name)),
                ("/__substg1.0_1000001E", bytes(body)),
            ]))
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
            let email = crate::parse(&holding(&[
                ("/__properties_version1.0", pages(cpid, lcid)),
                ("/__substg1.0_0037001E", page.encode(text).0.into_owned()),
            ]))
            .unwrap();
            assert_eq!(email.elements[0].text, format!("Subject: {text}"), "{cpid}");
        }
        // Hebrew, in ISO-8859-8 and not Windows-1255, where A4 is `₪`.
        let email = crate::parse(&holding(&[
            ("/__properties_version1.0", pages(38598, None)),
            ("/__substg1.0_0037001E", b"\xf9\xec\xe5\xed \xa4".to_vec()),
        ]))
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
            let email = crate::parse(&holding(&[
                ("/__properties_version1.0", pages(cpid, lcid)),
                ("/__substg1.0_10130102", bytes),
            ]))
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
        let email = crate::parse(&holding(&streams)).unwrap();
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
            let email = crate::parse(&holding(&streams)).unwrap();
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
        let email = crate::parse(&holding(&[
            ("/__properties_version1.0", pages(65001, Some(0x0804))),
            ("/__substg1.0_0037001E", gbk("通知")),
            (&format!("{at}/__substg1.0_3707001E"), b"  ".to_vec()),
            (&format!("{at}/__substg1.0_3704001E"), gbk("合同.txt")),
            (&format!("{at}/__substg1.0_37010102"), b"x".to_vec()),
        ]))
        .unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("通知"));
        assert_eq!(
            email.attachments[0].info.filename.as_deref(),
            Some("合同.txt")
        );
    }

    #[test]
    fn a_string_its_unicode_stream_holds_takes_no_part_in_finding_the_page() {
        // An 8-bit copy beside it, in Chinese's page, is not what the
        // message reads: the name stays in the page declared.
        let email = crate::parse(&holding(&[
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
        ]))
        .unwrap();
        let head = email.elements[0].message.as_deref().unwrap();
        assert_eq!(head.subject.as_deref(), Some("会议"));
        assert_eq!(head.to[0].name.as_deref(), Some("José"));
    }

    #[test]
    fn a_page_of_one_byte_a_character_that_reads_a_string_whole_does_not_tell() {
        // ISO-8859-8 reads Russian's small letters in Windows-1251 as Hebrew,
        // and none of its capitals.
        let email = crate::parse(&holding(&[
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
        ]))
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
            let email = crate::parse(&holding(&[
                ("/__properties_version1.0", props),
                ("/__substg1.0_0037001E", subject),
            ]))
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
    fn a_language_is_read_in_the_page_windows_gives_it() {
        for (page, lcids) in [
            ("GBK", &[0x0804, 0x1004, 0x0004][..]),
            ("Big5", &[0x0404, 0x0C04, 0x1404]),
            ("Shift_JIS", &[0x0411]),
            ("EUC-KR", &[0x0412]),
            ("windows-874", &[0x041E]),
            (
                "windows-1250",
                &[0x0405, 0x040E, 0x0415, 0x041A, 0x081A, 0x0424, 0x0442],
            ),
            (
                "windows-1251",
                &[0x0402, 0x0419, 0x0422, 0x043F, 0x0440, 0x0444, 0x0450],
            ),
            (
                "windows-1251",
                &[
                    0x082C, 0x742C, 0x0843, 0x7843, 0x0C1A, 0x6C1A, 0x641A, 0x0050, 0x7850,
                ],
            ),
            (
                "windows-1252",
                &[
                    0x0407, 0x0409, 0x040C, 0x080C, 0x0413, 0x0816, 0x0436, 0x007F,
                ],
            ),
            ("windows-1253", &[0x0408]),
            ("windows-1254", &[0x041F, 0x042C, 0x0443]),
            ("windows-1255", &[0x040D]),
            (
                "windows-1256",
                &[
                    0x0401, 0x0420, 0x0429, 0x0480, 0x048C, 0x0846, 0x0859, 0x0492,
                ],
            ),
            ("windows-1257", &[0x0425, 0x0426, 0x0427]),
            ("windows-1258", &[0x042A]),
        ] {
            for &lcid in lcids {
                assert_eq!(
                    locale_encoding(lcid).map(Encoding::name),
                    Some(page),
                    "{lcid:04X}"
                );
            }
        }
        // Neutral, the user's, the system's; Hindi, Georgian, Armenian, and
        // Mongolian in its own script.
        for lcid in [0, 0x0400, 0x0800, 0x0439, 0x0437, 0x042B, 0x0850] {
            assert_eq!(locale_encoding(lcid), None, "{lcid:04X}");
        }
    }

    #[test]
    fn a_recipient_and_an_attachment_are_in_their_messages_language() {
        let email = crate::parse(&holding(&[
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
        ]))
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
    fn base64_encodes_in_lines() {
        assert_eq!(base64_lines(b"Hello"), "SGVsbG8=");
        assert_eq!(
            crate::mime::base64(base64_lines(&[7u8; 200]).as_bytes()),
            vec![7u8; 200]
        );
    }
}
