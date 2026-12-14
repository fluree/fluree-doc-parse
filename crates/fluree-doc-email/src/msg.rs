//! Outlook's `.msg`: an OLE compound file that holds a message as its MAPI
//! properties, one stream each, with a storage per recipient and per
//! attachment ([MS-OXMSG]).
//!
//! A message Outlook received keeps its internet header in the transport
//! headers property, which is the most complete account of who sent it to
//! whom, when, and in reply to what. One it sent or drafted has none, and
//! is read from the properties instead.

use crate::mime::{self, Headers};
use crate::{address, date, eml, markup, AttachedFile, Body, EmailError, Read};
use cfb::CompoundFile;
use encoding_rs::{DecoderResult, Encoding};
use fluree_doc_model::budget::{Budget, Meter, TooLarge};
use fluree_doc_model::{Mailbox, Message};
use std::collections::HashMap;
use std::io::{Cursor, Read as _};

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
    let m = message(&mut file, "", 32, 0, &mut budget);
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
/// `ATTACH_METHOD` for a message attached whole.
const ATTACH_EMBEDDED_MSG: u32 = 5;

/// A storage's streams and fixed-size properties, read on demand.
struct Store<'s> {
    dir: &'s str,
    /// Fixed-size properties by id: the 8 value bytes.
    fixed: HashMap<u16, [u8; 8]>,
    /// For 8-bit strings, which predate Unicode in the format.
    codepage: &'static Encoding,
    /// For the 8-bit strings [`Self::codepage`] does not read: that of the
    /// message's language, where it states one.
    locale: Option<&'static Encoding>,
}

impl<'s> Store<'s> {
    /// `header_len` is the property stream's header: 32 bytes at the root,
    /// 24 in an embedded message, 8 for a recipient or an attachment.
    fn open(file: &mut File, dir: &'s str, header_len: usize, parent: Option<&Store>) -> Self {
        let mut fixed = HashMap::new();
        if let Some(b) = file.stream(&format!("{dir}/__properties_version1.0")) {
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
            .map(|v| encoding(u32::from_le_bytes([v[0], v[1], v[2], v[3]])));
        let locale = fixed
            .get(&MESSAGE_LOCALE)
            .and_then(|v| locale_encoding(u32::from_le_bytes([v[0], v[1], v[2], v[3]])));
        Store {
            dir,
            fixed,
            codepage: own
                .or(parent.map(|p| p.codepage))
                .unwrap_or(encoding_rs::WINDOWS_1252),
            locale: locale.or(parent.and_then(|p| p.locale)),
        }
    }

    /// A string property, from its UTF-16 stream or its 8-bit one.
    fn string(&self, file: &mut File, id: u16) -> Option<String> {
        let s = match file.stream(&format!("{}/__substg1.0_{id:04X}001F", self.dir)) {
            Some(b) => utf16le(&b),
            None => {
                let b = file.stream(&format!("{}/__substg1.0_{id:04X}001E", self.dir))?;
                let (text, damaged) = self.codepage.decode_without_bom_handling(&b);
                match self.locale {
                    Some(page) if damaged && kept_in(page, self.codepage, &b) => {
                        page.decode_without_bom_handling(&b).0.into_owned()
                    }
                    _ => text.into_owned(),
                }
            }
        };
        let s = s.trim_end_matches('\0').trim();
        (!s.is_empty()).then(|| s.to_string())
    }

    fn binary(&self, file: &mut File, id: u16) -> Option<Vec<u8>> {
        file.stream(&format!("{}/__substg1.0_{id:04X}0102", self.dir))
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

/// Whether the text `b` is in `locale`, the code page of its message's
/// language, and not in `declared`, the one the message names: that may be
/// the one it was sent in (UTF-8, ISO-2022-JP), where Outlook kept the
/// strings in the language's own.
///
/// `declared` does not read most of what `b` holds past ASCII, and `locale`
/// reads more of it. A text in `declared` with a damaged character, or cut
/// inside one, stays in it: Windows-1252 reads any bytes, as other text.
fn kept_in(locale: &'static Encoding, declared: &'static Encoding, b: &[u8]) -> bool {
    let past_ascii = b.iter().filter(|c| !c.is_ascii()).count();
    let unread = unread(declared, b);
    2 * unread > past_ascii && self::unread(locale, b) < unread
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
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// A Windows code page's encoding, for the ones mail is written in.
fn encoding(cp: u32) -> &'static Encoding {
    use encoding_rs::*;
    match cp {
        65001 | 20127 => UTF_8,
        1200 => UTF_16LE,
        874 => WINDOWS_874,
        932 => SHIFT_JIS,
        936 => GBK,
        949 => EUC_KR,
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
        28603 => ISO_8859_13,
        28605 => ISO_8859_15,
        50220..=50222 => ISO_2022_JP,
        51932 => EUC_JP,
        54936 => GB18030,
        _ => WINDOWS_1252,
    }
}

/// The code page Windows gives a locale's 8-bit text, by its language;
/// `None` for a locale of no language (neutral, invariant, the system's).
fn locale_encoding(lcid: u32) -> Option<&'static Encoding> {
    let cp = match (lcid & 0x3FF, lcid & 0xFFFF) {
        (0x00 | 0x7F, _) => return None,
        // Chinese: simplified in China and Singapore, else traditional.
        (0x04, 0x0804 | 0x1004 | 0x0004) => 936,
        (0x04, _) => 950,
        (0x11, _) => 932,
        (0x12, _) => 949,
        (0x1E, _) => 874,
        (0x2A, _) => 1258,
        // Serbian in Cyrillic script shares its language with Croatian.
        (0x1A, 0x0C1A | 0x1C1A | 0x201A | 0x281A | 0x301A) => 1251,
        // Czech, Hungarian, Polish, Romanian, Croatian, Slovak, Albanian,
        // Slovenian.
        (0x05 | 0x0E | 0x15 | 0x18 | 0x1A | 0x1B | 0x1C | 0x24, _) => 1250,
        // Bulgarian, Russian, Ukrainian, Belarusian, Macedonian, Kazakh.
        (0x02 | 0x19 | 0x22 | 0x23 | 0x2F | 0x3F, _) => 1251,
        (0x08, _) => 1253,
        (0x1F, _) => 1254,
        (0x0D, _) => 1255,
        // Arabic, Urdu, Persian.
        (0x01 | 0x20 | 0x29, _) => 1256,
        // Estonian, Latvian, Lithuanian.
        (0x25..=0x27, _) => 1257,
        _ => 1252,
    };
    Some(encoding(cp))
}

fn message(
    file: &mut File,
    dir: &str,
    header_len: usize,
    depth: usize,
    budget: &mut Budget,
) -> Msg {
    let props = Store::open(file, dir, header_len, None);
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
        let r = Store::open(file, &dir, 8, Some(props));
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
        let cp = props.long(INTERNET_CPID).map(encoding);
        let text = match cp {
            Some(e) => e.decode(&b).0.into_owned(),
            None => mime::decode_charset(&b, None),
        };
        return Some(text).filter(|t| !t.trim().is_empty());
    }
    props.string(file, HTML)
}

fn attachments(
    file: &mut File,
    props: &Store,
    depth: usize,
    budget: &mut Budget,
) -> Vec<AttachedFile> {
    let mut out = Vec::new();
    for dir in props.children(file, "__attach_version1.0_") {
        let a = Store::open(file, &dir, 8, Some(props));
        let filename = [ATTACH_LONG_FILENAME, ATTACH_FILENAME, DISPLAY_NAME]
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
            let inner = message(file, &embedded, 24, depth + 1, budget);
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
        let data = a.binary(file, ATTACH_DATA);
        let damaged = file.damaged;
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
            mime::base64(base64_lines(&[7u8; 200]).as_bytes()),
            vec![7u8; 200]
        );
    }
}
