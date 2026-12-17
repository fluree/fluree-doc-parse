//! A message held as MAPI properties, whatever holds them: Outlook's `.msg`
//! ([`crate::msg`]) and the `winmail.dat` it sends ([`crate::tnef`]) store
//! the same properties, each its own way, and are read here alike.

use crate::mime::{self, Headers};
use crate::{address, date, eml, markup, rtf, AttachedFile, Body};
use encoding_rs::Encoding;
use fluree_doc_model::budget::{block_footprint, Budget, TooLarge};
use fluree_doc_model::{Mailbox, Message};
use fluree_doc_rtf::RtfError;
use std::borrow::Cow;

/// An embedded message nests a whole message inside an attachment; a bound
/// on how deep that goes keeps a hostile file finite.
pub const MAX_DEPTH: usize = 8;

// Property identifiers, from [MS-OXPROPS].
pub const SUBJECT: u16 = 0x0037;
pub const SENT_REPRESENTING_NAME: u16 = 0x0042;
pub const TRANSPORT_HEADERS: u16 = 0x007D;
pub const SENDER_ADDR_TYPE: u16 = 0x0C1E;
pub const SENDER_EMAIL: u16 = 0x0C1F;
pub const SENDER_NAME: u16 = 0x0C1A;
pub const RECIPIENT_TYPE: u16 = 0x0C15;
pub const DISPLAY_BCC: u16 = 0x0E02;
pub const DISPLAY_CC: u16 = 0x0E03;
pub const DISPLAY_TO: u16 = 0x0E04;
pub const BODY: u16 = 0x1000;
pub const RTF_COMPRESSED: u16 = 0x1009;
pub const HTML: u16 = 0x1013;
pub const INTERNET_MESSAGE_ID: u16 = 0x1035;
pub const INTERNET_REFERENCES: u16 = 0x1039;
pub const IN_REPLY_TO: u16 = 0x1042;
pub const DISPLAY_NAME: u16 = 0x3001;
pub const ADDR_TYPE: u16 = 0x3002;
pub const EMAIL_ADDRESS: u16 = 0x3003;
pub const ATTACH_DATA: u16 = 0x3701;
pub const ATTACH_FILENAME: u16 = 0x3704;
pub const ATTACH_LONG_FILENAME: u16 = 0x3707;
pub const ATTACH_MIME_TAG: u16 = 0x370E;
pub const ATTACH_CONTENT_ID: u16 = 0x3712;
pub const SMTP_ADDRESS: u16 = 0x39FE;
pub const SENDER_SMTP: u16 = 0x5D01;
pub const SENT_REPRESENTING_SMTP: u16 = 0x5D02;
pub const CLIENT_SUBMIT_TIME: u16 = 0x0039;
pub const DELIVERY_TIME: u16 = 0x0E06;
pub const CREATION_TIME: u16 = 0x3007;
pub const INTERNET_CPID: u16 = 0x3FDE;
pub const MESSAGE_CODEPAGE: u16 = 0x3FFD;
pub const ATTACHMENT_HIDDEN: u16 = 0x7FFE;

// Property types ([MS-OXCDATA]) of the values that state their length: an
// 8-bit string, a UTF-16 one, bytes, and an object.
pub const STRING8: u16 = 0x001E;
pub const UNICODE: u16 = 0x001F;
pub const BINARY: u16 = 0x0102;
pub const OBJECT: u16 = 0x000D;

/// A message's properties, or those of one of its recipients or of a file
/// it carries.
pub trait Properties: Sized {
    /// The value of a property that states its length, stored as a `ty`.
    fn sized(&self, id: u16, ty: u16) -> Option<Cow<'_, [u8]>>;

    /// The value of a property of a fixed size, in its first bytes.
    fn fixed(&self, id: u16) -> Option<[u8; 8]>;

    /// The encoding of its 8-bit strings, which predate Unicode in both
    /// formats.
    fn codepage(&self) -> &'static Encoding;

    /// A message's recipients.
    fn recipients(&self) -> impl Iterator<Item = Self>;

    /// The files a message carries.
    fn attachments(&self) -> impl Iterator<Item = Self>;

    /// The message a file is, attached whole.
    fn embedded(&self) -> Option<Self>;

    /// What of a message its container does not hold, where the container
    /// is cut short or damaged and the message read as far as it goes: said
    /// in [`Msg::left_out`], of a message attached to another as of the
    /// outer one.
    fn unread(&self) -> Option<&'static str> {
        None
    }

    /// The properties its container holds and that were passed over, each
    /// list from one whose value nothing says the length of, said in
    /// [`Msg::left_out`]: of a file as of it, prefixed with the file's name.
    /// What else it holds is read all the same.
    fn dropped(&self) -> Vec<String> {
        Vec::new()
    }

    /// A string property, from its UTF-16 value or its 8-bit one.
    fn string(&self, id: u16) -> Option<String> {
        let s = match self.sized(id, UNICODE) {
            Some(b) => utf16le(&b),
            None => {
                let b = self.sized(id, STRING8)?;
                let (text, _) = self.codepage().decode_without_bom_handling(&b);
                text.into_owned()
            }
        };
        let s = s.trim_end_matches('\0').trim();
        (!s.is_empty()).then(|| s.to_string())
    }

    fn binary(&self, id: u16) -> Option<Cow<'_, [u8]>> {
        self.sized(id, BINARY)
    }

    fn long(&self, id: u16) -> Option<u32> {
        self.fixed(id)
            .map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }

    fn time(&self, id: u16) -> Option<String> {
        self.fixed(id)
            .and_then(|v| date::filetime(u64::from_le_bytes(v)))
    }
}

/// A message, read from its properties: its header and its body by
/// [`message`], the files it carries by [`files`].
pub struct Msg {
    pub own: Message,
    pub header: String,
    pub body: Body,
    pub attachments: Vec<AttachedFile>,
    /// [`crate::Email::left_out`].
    pub left_out: Vec<String>,
    /// The memory spent on the `.eml`s written of the messages attached
    /// whole in it, which stay spent while they are held: given back once
    /// this message is itself written into an `.eml` and let go.
    pub held: usize,
}

/// The message `props` holds: its header and its body. The files it
/// carries are read after its body is ([`files`]), so that what they take
/// leaves the body its room.
pub fn message(props: &impl Properties, budget: &mut Budget) -> Msg {
    let transport = props.string(TRANSPORT_HEADERS).map(|t| Headers::parse(&t));
    let mut own = transport
        .as_ref()
        .filter(|h| h.len() > 0)
        .map(eml::message)
        .unwrap_or_default();

    if own.subject.is_none() {
        own.subject = props.string(SUBJECT);
    }
    if own.from.is_empty() {
        let name = props
            .string(SENDER_NAME)
            .or_else(|| props.string(SENT_REPRESENTING_NAME));
        let address = sender_address(props);
        if name.is_some() || address.is_some() {
            own.from = vec![Mailbox { name, address }];
        }
    }
    if own.to.is_empty() && own.cc.is_empty() && own.bcc.is_empty() {
        recipients(props, &mut own);
    }
    if own.date.is_none() {
        own.date = [CLIENT_SUBMIT_TIME, DELIVERY_TIME, CREATION_TIME]
            .iter()
            .find_map(|&id| props.time(id));
    }
    if own.message_id.is_none() {
        own.message_id = props
            .string(INTERNET_MESSAGE_ID)
            .map(|s| s.trim_matches(['<', '>']).to_string());
    }
    for (id, slot) in [
        (IN_REPLY_TO, &mut own.in_reply_to),
        (INTERNET_REFERENCES, &mut own.references),
    ] {
        if slot.is_empty() {
            if let Some(v) = props.string(id) {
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

    let mut left_out = Vec::new();
    // The plain text, unless a sender's converter left markup in it.
    let body = match (
        props.string(BODY).map(|b| b.replace("\r\n", "\n")),
        html(props),
    ) {
        (Some(p), Some(h)) if markup::unrendered(&p, &h, budget) => Body::Html(h),
        (Some(p), _) => Body::Plain(p),
        (None, Some(h)) => Body::Html(h),
        (None, None) => match props.binary(RTF_COMPRESSED).map(|b| rtf::inflate(&b)) {
            Some(Some(r)) => Body::Rtf(r),
            Some(None) => {
                left_out.push("the body (its compressed RTF does not read)".into());
                Body::None
            }
            None => Body::None,
        },
    };
    left_out.extend(props.dropped());
    Msg {
        own,
        header,
        body,
        attachments: Vec::new(),
        left_out,
        held: 0,
    }
}

/// What [`crate::Email::left_out`] says of a body in RTF that its reader
/// refuses, for `why`: what else the message holds is read all the same.
pub fn unread_body(why: &RtfError) -> String {
    format!("the body ({why})")
}

/// The sender's internet address. Exchange addresses a sender inside the
/// organisation by directory path (`/O=EXCHANGELABS/OU=…`), which is not an
/// address anyone can write to; the SMTP property holds the one that is.
fn sender_address(props: &impl Properties) -> Option<String> {
    props
        .string(SENDER_SMTP)
        .or_else(|| props.string(SENT_REPRESENTING_SMTP))
        .or_else(|| {
            let smtp = props
                .string(SENDER_ADDR_TYPE)
                .is_some_and(|t| t.eq_ignore_ascii_case("SMTP"));
            smtp.then(|| props.string(SENDER_EMAIL)).flatten()
        })
}

fn recipients(props: &impl Properties, own: &mut Message) {
    for r in props.recipients() {
        let name = r.string(DISPLAY_NAME);
        let address = r.string(SMTP_ADDRESS).or_else(|| {
            let smtp = r
                .string(ADDR_TYPE)
                .is_some_and(|t| t.eq_ignore_ascii_case("SMTP"));
            smtp.then(|| r.string(EMAIL_ADDRESS)).flatten()
        });
        if name.is_none() && address.is_none() {
            continue;
        }
        let mailbox = Mailbox { name, address };
        match r.long(RECIPIENT_TYPE) {
            Some(2) => own.cc.push(mailbox),
            Some(3) => own.bcc.push(mailbox),
            _ => own.to.push(mailbox),
        }
    }
    // A message without recipient storages still lists their names.
    if own.to.is_empty() && own.cc.is_empty() && own.bcc.is_empty() {
        for (id, slot) in [
            (DISPLAY_TO, &mut own.to),
            (DISPLAY_CC, &mut own.cc),
            (DISPLAY_BCC, &mut own.bcc),
        ] {
            if let Some(v) = props.string(id) {
                *slot = address::loose(&v);
            }
        }
    }
}

/// The HTML body, in the code page the message declares for its internet
/// form.
fn html(props: &impl Properties) -> Option<String> {
    if let Some(b) = props.binary(HTML) {
        let cp = props.long(INTERNET_CPID).map(encoding);
        let text = match cp {
            Some(e) => e.decode(&b).0.into_owned(),
            None => mime::decode_charset(&b, None),
        };
        return Some(text).filter(|t| !t.trim().is_empty());
    }
    props.string(HTML)
}

/// The files the message `props` holds carries, `depth` being how many
/// messages it is embedded in; what is said of them goes to `left_out`, and
/// the memory spent on the messages attached whole in it to `held`. Each
/// such message is read as its outer one is, its own body before the files
/// it carries, and written into an `.eml` spent from `budget` before it is
/// made.
pub fn files(
    props: &impl Properties,
    depth: usize,
    budget: &mut Budget,
    left_out: &mut Vec<String>,
    held: &mut usize,
) -> Vec<AttachedFile> {
    let mut out = Vec::new();
    for a in props.attachments() {
        let filename = [ATTACH_LONG_FILENAME, ATTACH_FILENAME, DISPLAY_NAME]
            .iter()
            .find_map(|&id| a.string(id))
            .and_then(|n| crate::base_name(&n));
        let name = filename.as_deref().unwrap_or("with no name");
        let of = |what| format!("attachment {name}: {what}");
        left_out.extend(a.dropped().into_iter().map(of));
        if let Some(embedded) = a.embedded().filter(|_| depth < MAX_DEPTH) {
            // A message attached whole comes back as an `.eml` of its own,
            // so it reaches its reader as any forwarded message does.
            let mut inner = message(&embedded, budget);
            // The text read of an RTF body, spent while it is held: read
            // before the files the message carries, as the outer message's
            // body is, so that a message's own text comes before what it
            // forwards.
            let mut text_held = 0;
            if let Body::Rtf(b) = &inner.body {
                inner.body = match rtf_text(b, budget) {
                    Ok(text) => {
                        text_held = block_footprint(text.len());
                        Body::Plain(text)
                    }
                    Err(e) => {
                        inner.left_out.push(unread_body(&e));
                        Body::None
                    }
                };
            }
            inner.attachments = files(
                &embedded,
                depth + 1,
                budget,
                &mut inner.left_out,
                &mut inner.held,
            );
            inner.left_out.extend(embedded.unread().map(String::from));
            // Its `.eml` is spent before it is written, and stays spent:
            // its text, a value merged down in a table copied on every row,
            // can be far more than the file holds. Without its body when
            // that does not fit, and not at all when even that does not.
            let mut written = write_eml(&inner, budget);
            if let Err(e) = &written {
                if !matches!(inner.body, Body::None) {
                    inner.left_out.push(format!("the body ({e})"));
                    inner.body = Body::None;
                    budget.free_blocks(text_held);
                    text_held = 0;
                    written = write_eml(&inner, budget);
                }
            }
            budget.free_blocks(text_held);
            // What it holds is let go with it, written into its own.
            budget.free_blocks(inner.held);
            let bytes = match written {
                Ok(bytes) => bytes,
                Err(e) => {
                    left_out.push(format!("attachment {name} ({e})"));
                    continue;
                }
            };
            *held = held.saturating_add(block_footprint(bytes.len()));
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
            // The `.eml` written has no place to say it.
            let of = |what: &String| format!("in {stem}.eml: {what}");
            left_out.extend(inner.left_out.iter().map(of));
            out.push(AttachedFile::new(
                Some(format!("{stem}.eml")),
                "message/rfc822".into(),
                false,
                bytes,
            ));
            continue;
        }
        let Some(bytes) = a.binary(ATTACH_DATA) else {
            // A file kept elsewhere, by its path or its address, is named
            // and no more.
            let why = match a.embedded() {
                Some(_) => format!("messages attached more than {MAX_DEPTH} deep"),
                None => "the message does not hold it".into(),
            };
            left_out.push(format!("attachment {name} ({why})"));
            continue;
        };
        let content_type = a
            .string(ATTACH_MIME_TAG)
            .map(|t| t.to_ascii_lowercase())
            .unwrap_or_else(|| guess_type(filename.as_deref()).to_string());
        let hidden = a.fixed(ATTACHMENT_HIDDEN).is_some_and(|v| v[0] != 0);
        let content_id = a.string(ATTACH_CONTENT_ID);
        let inline = hidden || (content_type.starts_with("image/") && content_id.is_some());
        out.push(
            AttachedFile::new(filename, content_type, inline, bytes.into_owned())
                .with_content_id(content_id.as_deref()),
        );
    }
    out
}

/// The text of an attached message's RTF `body`, for its `.eml`, spent
/// from `budget` and kept spent. Its elements are let go once their text is
/// made, so what they spent is given back ([`Budget::released`]): a message
/// forwarding many in rich text keeps the budget for its own body. The text
/// is spent while they are still counted, so the peak checked is both, and
/// made in the one block spent for it.
fn rtf_text(body: &[u8], budget: &mut Budget) -> Result<String, RtfError> {
    let text = budget.released(|budget| {
        let (els, _) = fluree_doc_rtf::parse_within(body, budget)?;
        let len = fluree_doc_model::doco::text_len(&els);
        budget.spend_block(len).map_err(RtfError::TooLarge)?;
        let mut text = String::with_capacity(len);
        fluree_doc_model::to_text_into(&els, &mut text);
        debug_assert_eq!(text.len(), len);
        Ok(text)
    })?;
    // Given back with the elements, the text is spent again as it is kept.
    budget
        .attempt(|b| b.spend_block(text.len()))
        .map_err(RtfError::TooLarge)?;
    Ok(text)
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
        "xml" => "application/xml",
        "md" => "text/markdown",
        "vtt" => "text/vtt",
        "srt" => "application/x-subrip",
        "eml" => "message/rfc822",
        "msg" => "application/vnd.ms-outlook",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "tif" | "tiff" => "image/tiff",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "epub" => "application/epub+zip",
        "mht" | "mhtml" => "multipart/related",
        "zip" => "application/zip",
        "ics" => "text/calendar",
        _ => "application/octet-stream",
    }
}

/// An embedded message as RFC 5322 bytes: its header, its body, and its own
/// attachments base64-encoded in a `multipart/mixed`. Its size is spent
/// from `budget` before it is made, and stays spent: base64 makes a body or
/// a file 4/3 as large, and a message attached in it, written so before,
/// 4/3 again.
fn write_eml(m: &Msg, budget: &mut Budget) -> Result<Vec<u8>, TooLarge> {
    const BOUNDARY: &str = "=_fluree-doc-email-embedded";
    let list = |b: &[Mailbox]| {
        b.iter()
            .map(Mailbox::display)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut head = String::new();
    for (name, boxes) in [("From", &m.own.from), ("To", &m.own.to), ("Cc", &m.own.cc)] {
        if !boxes.is_empty() {
            head.push_str(&format!("{name}: {}\r\n", list(boxes)));
        }
    }
    if let Some(d) = m.own.date.as_deref().and_then(date::to_rfc5322) {
        head.push_str(&format!("Date: {d}\r\n"));
    }
    if let Some(s) = &m.own.subject {
        head.push_str(&format!("Subject: {s}\r\n"));
    }
    if let Some(id) = &m.own.message_id {
        head.push_str(&format!("Message-ID: <{id}>\r\n"));
    }
    head.push_str("MIME-Version: 1.0\r\n");
    let (kind, text) = match &m.body {
        Body::Plain(t) => ("text/plain", t.as_str()),
        Body::Html(h) => ("text/html", h.as_str()),
        // An embedded message's RTF was read into its text as it was met.
        Body::Rtf(_) | Body::None => ("text/plain", ""),
    };
    let body_head =
        format!("Content-Type: {kind}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n");
    let multipart = !m.attachments.is_empty();
    if multipart {
        head.push_str(&format!(
            "Content-Type: multipart/mixed; boundary=\"{BOUNDARY}\"\r\n\r\n--{BOUNDARY}\r\n"
        ));
    }
    let parts: Vec<(String, &[u8])> = m
        .attachments
        .iter()
        .map(|a| {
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
            let part_head = format!(
                "--{BOUNDARY}\r\nContent-Type: {}\r\n{cid}Content-Disposition: {}; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n",
                a.info.content_type,
                if a.info.inline { "inline" } else { "attachment" },
            );
            (part_head, a.bytes.as_slice())
        })
        .collect();
    let close = format!("--{BOUNDARY}--\r\n");
    let part_len = |head: &str, bytes: &[u8]| head.len() + base64_lines_len(bytes.len()) + 2;
    let mut size = head.len() + part_len(&body_head, text.as_bytes());
    for (part_head, bytes) in &parts {
        size = size.saturating_add(part_len(part_head, bytes));
    }
    if multipart {
        size += close.len();
    }
    budget
        .attempt(|b| b.spend_block(size))
        .map_err(|e| e.within("its .eml would hold"))?;
    let mut out = String::with_capacity(size);
    out.push_str(&head);
    for (part_head, bytes) in
        std::iter::once((&body_head, text.as_bytes())).chain(parts.iter().map(|(h, b)| (h, *b)))
    {
        out.push_str(part_head);
        push_base64_lines(&mut out, bytes);
        out.push_str("\r\n");
    }
    if multipart {
        out.push_str(&close);
    }
    debug_assert_eq!(out.len(), size);
    Ok(out.into_bytes())
}

/// `bytes` in base64, in lines of 76 characters: what [`write_eml`] writes
/// of a part, for tests to compare with.
#[cfg(test)]
pub fn base64_lines(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(base64_lines_len(bytes.len()));
    push_base64_lines(&mut out, bytes);
    out
}

/// The length of [`base64_lines`] of `n` bytes: four characters for each
/// three, and a line break after each 76 but the last.
fn base64_lines_len(n: usize) -> usize {
    let groups = n.div_ceil(3);
    groups * 4 + groups.saturating_sub(1) / 19 * 2
}

/// Write `bytes` into `out` in base64, in lines of 76 characters.
fn push_base64_lines(out: &mut String, bytes: &[u8]) {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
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
}

fn utf16le(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

/// A Windows code page's encoding, for the ones mail is written in.
pub fn encoding(cp: u32) -> &'static Encoding {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A `.msg` holding nothing but `streams`, and the storages they are in.
    fn msg(streams: &[(String, &[u8])]) -> Vec<u8> {
        use std::io::Write as _;
        let mut cf = cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())).unwrap();
        let properties = ("/__properties_version1.0".to_string(), &[0u8; 32][..]);
        for (path, bytes) in [&[properties], streams].concat() {
            let (dir, _) = path.rsplit_once('/').unwrap();
            cf.create_storage_all(format!("{dir}/")).unwrap();
            cf.create_stream(&path).unwrap().write_all(bytes).unwrap();
        }
        cf.into_inner().into_inner()
    }

    #[test]
    fn what_a_msg_names_and_does_not_hold_is_said() {
        let attached = "/__attach_version1.0_#00000000";
        let embedded = format!("{attached}/__substg1.0_3701000D");
        // A file by its name alone, as one kept online is.
        let bytes = msg(&[
            ("/__substg1.0_0037001E".into(), b"Plan"),
            ("/__substg1.0_10090102".into(), b"damaged"),
            (format!("{attached}/__substg1.0_3707001E"), b"plan.docx"),
        ]);
        let email = crate::parse(&bytes).unwrap();
        assert_eq!(email.info.title.as_deref(), Some("Plan"));
        assert_eq!(
            email.left_out,
            [
                "the body (its compressed RTF does not read)",
                "attachment plan.docx (the message does not hold it)",
            ]
        );
        // A message in a message, past how deep they are followed.
        let subject = |depth: usize| {
            let path = format!("{}/__substg1.0_0037001E", embedded.repeat(depth));
            (path, &b"Deep"[..])
        };
        let email = crate::parse(&msg(&[subject(MAX_DEPTH)])).unwrap();
        assert!(email.left_out.is_empty(), "{:?}", email.left_out);
        let email = crate::parse(&msg(&[subject(MAX_DEPTH + 1)])).unwrap();
        assert_eq!(email.left_out.len(), 1);
        assert!(
            email.left_out[0].ends_with("(messages attached more than 8 deep)"),
            "{:?}",
            email.left_out
        );
    }

    #[test]
    fn a_file_that_declares_no_type_is_typed_by_its_extension() {
        for (name, ty) in [
            ("shot.BMP", "image/bmp"),
            ("shot.webp", "image/webp"),
            ("book.epub", "application/epub+zip"),
            ("page.mht", "multipart/related"),
            ("page.mhtml", "multipart/related"),
            ("data.xml", "application/xml"),
            ("logo.gif", "image/gif"),
            ("noname", "application/octet-stream"),
        ] {
            assert_eq!(guess_type(Some(name)), ty, "{name}");
        }
        assert_eq!(guess_type(None), "application/octet-stream");
    }

    #[test]
    fn base64_encodes_in_lines() {
        for n in [0, 1, 2, 3, 56, 57, 58, 113, 114, 115, 1000] {
            assert_eq!(
                base64_lines_len(n),
                base64_lines(&vec![7u8; n]).len(),
                "{n}"
            );
        }
        assert_eq!(base64_lines(b"Hello"), "SGVsbG8=");
        assert_eq!(
            mime::base64(base64_lines(&[7u8; 200]).as_bytes()),
            vec![7u8; 200]
        );
    }
}
