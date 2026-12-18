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
use std::ops::Range;

/// An embedded message nests a whole message inside an attachment; a bound
/// on how deep that goes keeps a hostile file finite.
pub const MAX_DEPTH: usize = 8;

/// The most notes [`crate::Email::left_out`] keeps of an Outlook message,
/// the rest counted in one more ([`LeftOut`]). A file can name far more that
/// it does not hold than anyone reads, and each message attached whole
/// lifts its notes into those of the message it is in.
pub const MAX_NOTES: usize = 20;

/// The most characters of a name a note gives ([`noted`]): a subject of
/// any length names a message attached whole, and is said before each
/// note of what that message leaves out.
const NOTED_CHARS: usize = 100;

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
    /// What else it holds is read all the same. Its notes are bounded as
    /// those of a message are, however many lists a file passes over.
    fn dropped(&self) -> Option<&LeftOut> {
        None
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
    pub left_out: LeftOut,
    /// The messages attached whole in it, in the order of
    /// [`Msg::attachments`].
    pub nested: Vec<Nested>,
}

/// What a message leaves out, in words ([`crate::Email::left_out`]): the
/// first [`MAX_NOTES`] notes, then how many more there are. Those of a
/// message attached whole in it count as its own, so however many and
/// however deep, a message says at most [`MAX_NOTES`] and one more.
#[derive(Debug, Default)]
pub struct LeftOut {
    said: Vec<String>,
    more: usize,
}

impl LeftOut {
    pub fn push(&mut self, note: String) {
        self.push_with(|| note);
    }

    /// A note made only where it is kept: one past the bound is counted.
    pub(crate) fn push_with(&mut self, note: impl FnOnce() -> String) {
        if self.said.len() < MAX_NOTES {
            self.said.push(note());
        } else {
            self.more += 1;
        }
    }

    /// The notes of a message attached whole in this one, or of a list of
    /// properties passed over, each said with `of`, and those it counts.
    fn lift(&mut self, inner: &LeftOut, of: impl Fn(&str) -> String) {
        for note in &inner.said {
            self.push_with(|| of(note));
        }
        self.more = self.more.saturating_add(inner.more);
    }

    /// The notes as [`crate::Email::left_out`] gives them.
    pub fn into_vec(self) -> Vec<String> {
        let mut said = self.said;
        if self.more > 0 {
            said.push(format!("and {} more", self.more));
        }
        said
    }
}

impl Extend<String> for LeftOut {
    fn extend<I: IntoIterator<Item = String>>(&mut self, notes: I) {
        notes.into_iter().for_each(|n| self.push(n));
    }
}

impl std::ops::Deref for LeftOut {
    type Target = [String];

    /// The notes kept.
    fn deref(&self) -> &[String] {
        &self.said
    }
}

/// A message attached whole in another, as the `.eml` it is written into.
pub struct Nested {
    /// Its `.eml`'s place in the outer message's attachments.
    at: usize,
    /// The memory its `.eml` is spent at, which stays spent while it is
    /// held: given back once the outer message is itself written into an
    /// `.eml` and let go, or once it is left out of that `.eml`.
    held: usize,
    /// What the outer message's `left_out` says of it.
    notes: Range<usize>,
    /// How many of its notes the outer message's `left_out` counts rather
    /// than says.
    counted: usize,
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

    let mut left_out = LeftOut::default();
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
    if let Some(dropped) = props.dropped() {
        left_out.lift(dropped, str::to_string);
    }
    Msg {
        own,
        header,
        body,
        attachments: Vec::new(),
        left_out,
        nested: Vec::new(),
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
/// the messages attached whole in it to `nested`. Each such message is read
/// as its outer one is, its own body before the files it carries, and
/// written into an `.eml` ([`embed`]). In a message attached whole,
/// `depth` 1 or more, what each file comes to in the `.eml`s it is written
/// into is spent from `budget` as it is read ([`reserve`]), added to
/// `ahead`; one that does not fit is left out, and said.
pub fn files(
    props: &impl Properties,
    depth: usize,
    budget: &mut Budget,
    left_out: &mut LeftOut,
    nested: &mut Vec<Nested>,
    ahead: &mut usize,
) -> Vec<AttachedFile> {
    let mut out = Vec::new();
    for a in props.attachments() {
        let filename = [ATTACH_LONG_FILENAME, ATTACH_FILENAME, DISPLAY_NAME]
            .iter()
            .find_map(|&id| a.string(id))
            .and_then(|n| crate::base_name(&n));
        let name = noted(filename.as_deref().unwrap_or("with no name"));
        let of = |what: &str| format!("attachment {name}: {what}");
        if let Some(dropped) = a.dropped() {
            left_out.lift(dropped, of);
        }
        if let Some(embedded) = a.embedded().filter(|_| depth < MAX_DEPTH) {
            // A message attached whole comes back as an `.eml` of its own,
            // so it reaches its reader as any forwarded message does.
            let (inner, written) = embed(&embedded, depth, budget);
            let (bytes, held) = match written {
                Ok(written) => written,
                Err(e) => {
                    left_out.push(format!("attachment {name} ({e})"));
                    continue;
                }
            };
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
            let file = AttachedFile::new(
                Some(format!("{stem}.eml")),
                "message/rfc822".into(),
                false,
                bytes,
            );
            let stem = noted(&stem);
            if let Err(e) = spend_part(&file, None, depth, budget, ahead) {
                budget.free_blocks(held);
                left_out.push(format!("attachment {stem}.eml ({e})"));
                continue;
            }
            // The `.eml` written has no place to say it.
            let (from, counted) = (left_out.len(), left_out.more);
            left_out.lift(&inner.left_out, |what| format!("in {stem}.eml: {what}"));
            nested.push(Nested {
                at: out.len(),
                held,
                notes: from..left_out.len(),
                counted: left_out.more - counted,
            });
            out.push(file);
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
        // What it comes to in its `.eml` is spent before its bytes are
        // copied out of the container: a file refused is never held.
        let named = AttachedFile::new(filename.clone(), content_type, inline, Vec::new())
            .with_content_id(content_id.as_deref());
        if let Err(e) = spend_part(&named, Some(bytes.len()), depth, budget, ahead) {
            left_out.push(format!("attachment {name} ({e})"));
            continue;
        }
        let mut file = AttachedFile::new(
            named.info.filename,
            named.info.content_type,
            inline,
            bytes.into_owned(),
        );
        file.content_id = named.content_id;
        out.push(file);
    }
    out
}

/// Spend ahead, into `ahead`, what `file` comes to as a part of the `.eml`
/// of its message, `depth` deep: its part's header, and its `bytes` where
/// they are not spent already (a file's length, rather than `None` for an
/// `.eml` written). Nothing of the message read itself, depth 0, which is
/// no `.eml`.
fn spend_part(
    file: &AttachedFile,
    bytes: Option<usize>,
    depth: usize,
    budget: &mut Budget,
    ahead: &mut usize,
) -> Result<(), TooLarge> {
    if depth == 0 {
        return Ok(());
    }
    let mut cost = reserve(part_head(file).len() + 2, depth - 1);
    if let Some(n) = bytes {
        cost = cost.saturating_add(reserve(n, depth));
    }
    budget
        .attempt(|b| b.spend_blocks(cost))
        .map_err(|e| e.within("its .eml would hold"))?;
    *ahead = ahead.saturating_add(cost);
    Ok(())
}

/// The message `embedded` attached whole in one `depth` deep, and the
/// `.eml` written of it with the memory it stays spent at; or why none is.
///
/// What it holds is spent as it is read at what it comes to in the `.eml`s
/// it is written into ([`reserve`]): its header and its body first, so
/// that a message's own text comes before what it forwards, then each of
/// its files. What does not fit is left out, and said, before it is read
/// further: a message too large to hold is not read whole and then left
/// out, which kept less as the budget grew. While its `.eml` is written,
/// what it holds is spent at its size.
fn embed(
    embedded: &impl Properties,
    depth: usize,
    budget: &mut Budget,
) -> (Msg, Result<(Vec<u8>, usize), TooLarge>) {
    let deep = depth + 1;
    let mut m = message(embedded, budget);
    // The text read of an RTF body, spent while it is held.
    let mut text_held = 0;
    if let Body::Rtf(b) = &m.body {
        m.body = match rtf_text(b, budget) {
            Ok(text) => {
                text_held = block_footprint(text.len());
                Body::Plain(text)
            }
            Err(e) => {
                m.left_out.push(unread_body(&e));
                Body::None
            }
        };
    }
    // Its header and its body as its `.eml` holds them, the opening and
    // closing of its files' `multipart/mixed` with them.
    let ahead_of = |m: &Msg| reserve(Eml::of(m).size() + Eml::multipart(), depth);
    let mut ahead = ahead_of(&m);
    if let Err(e) = budget.attempt(|b| b.spend_blocks(ahead)) {
        let e = e.within("its .eml would hold");
        if matches!(m.body, Body::None) {
            return (m, Err(e));
        }
        m.left_out.push(format!("the body ({e})"));
        m.body = Body::None;
        budget.free_blocks(std::mem::take(&mut text_held));
        ahead = ahead_of(&m);
        if let Err(e) = budget.attempt(|b| b.spend_blocks(ahead)) {
            return (m, Err(e.within("its .eml would hold")));
        }
    }
    m.attachments = files(
        embedded,
        deep,
        budget,
        &mut m.left_out,
        &mut m.nested,
        &mut ahead,
    );
    m.left_out.extend(embedded.unread().map(String::from));
    // From here what it holds is spent at its size: its text, its files,
    // and the `.eml`s of the messages in it.
    let mut files_held = 0usize;
    let mut real = 0usize;
    let mut nested = m.nested.iter_mut().peekable();
    for (i, a) in m.attachments.iter().enumerate() {
        let size = block_footprint(a.bytes.len());
        match nested.next_if(|n| n.at == i) {
            Some(n) => {
                ahead = ahead.saturating_add(n.held);
                n.held = size;
            }
            None => files_held = files_held.saturating_add(size),
        }
        real = real.saturating_add(size);
    }
    budget.free_blocks(ahead.saturating_sub(real));
    let written = write_fitting(&mut m, &mut text_held, &mut files_held, budget);
    // What it holds is let go with it, written into its own.
    budget.free_blocks(text_held.saturating_add(files_held));
    for n in &m.nested {
        budget.free_blocks(n.held);
    }
    // Spent at its size while it was written, its `.eml` is spent from
    // here at what it comes to in those of the messages it is in, which
    // what it held, given back, made room for.
    let written = written.map(|bytes| {
        let size = block_footprint(bytes.len());
        let ahead = match depth {
            // In no other message's `.eml`: it grows no more.
            0 => size,
            _ => reserve(bytes.len(), depth),
        };
        let more = ahead.saturating_sub(size);
        let held = match budget.attempt(|b| b.spend_blocks(more)) {
            Ok(()) => ahead,
            Err(_) => size,
        };
        (bytes, held)
    });
    (m, written)
}

/// `name` as a note gives it: its first [`NOTED_CHARS`] characters, and
/// `…` where it goes on.
fn noted(name: &str) -> Cow<'_, str> {
    match name.char_indices().nth(NOTED_CHARS) {
        Some((at, _)) => Cow::Owned(format!("{}…", &name[..at])),
        None => Cow::Borrowed(name),
    }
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
        // Made in the block spent, never grown into another.
        debug_assert_eq!((text.len(), text.capacity()), (len, len));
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

/// The `.eml` of `m`, a message attached whole, spent from `budget` at its
/// size; or, where it does not fit, of less of it, what is left out said in
/// its `left_out`: the messages attached in it, from the last, as many as
/// it takes; then its body, whose text `text_held` is given back; then its
/// files, `files_held`, its header alone. What it holds was spent ahead as
/// it was read ([`embed`]), at no less than its `.eml` takes
/// ([`block_bound`]), so this is a safeguard, for what that does not
/// foresee.
fn write_fitting(
    m: &mut Msg,
    text_held: &mut usize,
    files_held: &mut usize,
    budget: &mut Budget,
) -> Result<Vec<u8>, TooLarge> {
    let mut e = match write_eml(m, budget) {
        Ok(bytes) => return Ok(bytes),
        Err(e) => e,
    };
    if !m.nested.is_empty() {
        // How many fit, by the size each part adds: one sum, not an `.eml`
        // sized again for each one left out.
        let eml = Eml::of(m);
        let lens: Vec<usize> = eml.part_lens().collect();
        let mut size = eml.size();
        let mut left = budget.memory_left();
        let mut keep = m.nested.len();
        let over = |size: usize, left: u64| {
            u64::try_from(block_footprint(size)).unwrap_or(u64::MAX) > left
        };
        while keep > 0 && over(size, left) {
            keep -= 1;
            let n = &m.nested[keep];
            size = size.saturating_sub(lens[n.at + 1]);
            left = left.saturating_add(u64::try_from(n.held).unwrap_or(u64::MAX));
        }
        leave_out(m, keep, &e, budget);
        match write_eml(m, budget) {
            Ok(bytes) => return Ok(bytes),
            Err(again) => e = again,
        }
    }
    if !matches!(m.body, Body::None) {
        m.left_out.push(format!("the body ({e})"));
        m.body = Body::None;
        budget.free_blocks(std::mem::take(text_held));
        match write_eml(m, budget) {
            Ok(bytes) => return Ok(bytes),
            Err(again) => e = again,
        }
    }
    if m.attachments.is_empty() {
        return Err(e);
    }
    leave_out(m, 0, &e, budget);
    budget.free_blocks(std::mem::take(files_held));
    for a in std::mem::take(&mut m.attachments) {
        let name = noted(a.info.filename.as_deref().unwrap_or("with no name"));
        m.left_out.push(format!("attachment {name} ({e})"));
    }
    write_eml(m, budget)
}

/// Leave out of `m` the messages attached in it past the first `keep`,
/// given back to `budget`: what its `left_out` said of each is replaced by
/// why it is not kept, `e` the `.eml` of `m` refused with them.
fn leave_out(m: &mut Msg, keep: usize, e: &TooLarge, budget: &mut Budget) {
    let gone = m.nested.split_off(keep.min(m.nested.len()));
    if gone.is_empty() {
        return;
    }
    let mut file = vec![false; m.attachments.len()];
    let mut note = vec![false; m.left_out.len()];
    let mut names = Vec::with_capacity(gone.len());
    for n in &gone {
        budget.free_blocks(n.held);
        file[n.at] = true;
        note[n.notes.clone()].fill(true);
        m.left_out.more -= n.counted;
        names.push(m.attachments[n.at].info.filename.clone());
    }
    let mut i = 0;
    m.attachments.retain(|_| {
        i += 1;
        !file[i - 1]
    });
    let mut i = 0;
    m.left_out.said.retain(|_| {
        i += 1;
        !note[i - 1]
    });
    let why = e
        .clone()
        .within("left out: with it, this message's .eml would hold");
    for name in names {
        let name = noted(name.as_deref().unwrap_or("with no name"));
        m.left_out.push(format!("attachment {name} ({why})"));
    }
}

/// What `n` bytes of a message attached `depth` deep are spent at, ahead:
/// the most they come to be held at once. Base64 at 76 characters a line
/// makes them 4/3 × 78/76 as large in the `.eml` of their message, and as
/// much again in that of each message it is attached in, up to the one
/// the message read carries, whose writing holds them twice, in the
/// `.eml` attached in it and in its own. Spent so as they are read, what a
/// message attached whole holds is refused before it is read and written
/// rather than once a message it is in finds its `.eml` too large, when
/// all of it would be left out. Of the message read itself, depth 0, what
/// `n` is. Each block is counted at [`block_bound`], so that what a message
/// holds, spent part by part, covers its `.eml` in one block.
fn reserve(n: usize, depth: usize) -> usize {
    let grown = |times: usize| (0..times).fold(n, |n, _| base64_lines_len(n));
    match depth {
        0 => block_bound(n),
        d => block_bound(grown(d - 1)).saturating_add(block_bound(grown(d))),
    }
}

/// At least the [`block_footprint`] of any block of `n` bytes, and never
/// more for one block than for the same bytes in several. The footprint
/// itself steps from one of the allocator's sizes to the next, so one block
/// can take more than those it is made of: an `.eml` that did, spent ahead
/// at its parts' footprints, was found too large once all it held was read,
/// and messages were left out of it with all they held.
fn block_bound(n: usize) -> usize {
    n.saturating_add((n / 2).min(32 << 10)).saturating_add(64)
}

/// An embedded message as RFC 5322 bytes: its header, its body, and its own
/// attachments base64-encoded in a `multipart/mixed`. Its size is spent
/// from `budget` before it is made, and stays spent: base64 makes a body or
/// a file 4/3 as large, and a message attached in it, written so before,
/// 4/3 again.
fn write_eml(m: &Msg, budget: &mut Budget) -> Result<Vec<u8>, TooLarge> {
    let eml = Eml::of(m);
    let size = eml.size();
    budget
        .attempt(|b| b.spend_block(size))
        .map_err(|e| e.within("its .eml would hold"))?;
    let mut out = String::with_capacity(size);
    out.push_str(&eml.head);
    for (part_head, bytes) in &eml.parts {
        out.push_str(part_head);
        push_base64_lines(&mut out, bytes);
        out.push_str("\r\n");
    }
    out.push_str(&eml.close);
    debug_assert_eq!(out.len(), size);
    Ok(out.into_bytes())
}

/// What separates the parts of an `.eml` [`write_eml`] writes.
const BOUNDARY: &str = "=_fluree-doc-email-embedded";

/// The header of `a`'s part in an `.eml` [`write_eml`] writes.
fn part_head(a: &AttachedFile) -> String {
    let name = a
        .info
        .filename
        .as_deref()
        .unwrap_or("attachment")
        .replace('"', "'");
    // The id its body shows it by, so the message written keeps its images
    // where they are drawn. A line break would end the header.
    let cid = a
        .content_id
        .as_deref()
        .filter(|id| !id.contains(['\r', '\n']))
        .map(|id| format!("Content-ID: <{id}>\r\n"))
        .unwrap_or_default();
    format!(
        "--{BOUNDARY}\r\nContent-Type: {}\r\n{cid}Content-Disposition: {}; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n",
        a.info.content_type,
        if a.info.inline { "inline" } else { "attachment" },
    )
}

/// What [`write_eml`] writes of a message, before it is written.
struct Eml<'m> {
    /// Its header, and the opening of its `multipart/mixed` where it has
    /// files.
    head: String,
    /// Each part's header and the bytes it holds in base64: its body's,
    /// then each of its files', in the order of [`Msg::attachments`].
    parts: Vec<(String, &'m [u8])>,
    /// What closes its `multipart/mixed`, where it has one.
    close: String,
}

impl<'m> Eml<'m> {
    fn of(m: &'m Msg) -> Self {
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
        let body_head = format!(
            "Content-Type: {kind}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n"
        );
        let multipart = !m.attachments.is_empty();
        if multipart {
            head.push_str(&Self::open());
        }
        let mut parts = vec![(body_head, text.as_bytes())];
        parts.extend((m.attachments.iter()).map(|a| (part_head(a), a.bytes.as_slice())));
        let close = if multipart {
            Self::close()
        } else {
            String::new()
        };
        Eml { head, parts, close }
    }

    /// What opens a `multipart/mixed` in the header, and what closes it.
    fn open() -> String {
        format!("Content-Type: multipart/mixed; boundary=\"{BOUNDARY}\"\r\n\r\n--{BOUNDARY}\r\n")
    }

    fn close() -> String {
        format!("--{BOUNDARY}--\r\n")
    }

    /// What a `multipart/mixed` adds to an `.eml` that has files.
    fn multipart() -> usize {
        Self::open().len() + Self::close().len()
    }

    /// The length of each part as it is written: its header, its bytes in
    /// base64, and the line break that ends it.
    fn part_lens(&self) -> impl Iterator<Item = usize> + '_ {
        self.parts
            .iter()
            .map(|(head, bytes)| head.len() + base64_lines_len(bytes.len()) + 2)
    }

    /// The length of what is written.
    fn size(&self) -> usize {
        self.part_lens()
            .fold(self.head.len() + self.close.len(), usize::saturating_add)
    }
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

    #[test]
    fn a_block_is_bounded_by_no_less_than_it_takes_and_no_more_than_its_parts() {
        for n in 1..300_000 {
            assert!(block_bound(n) >= block_footprint(n), "{n}");
        }
        let sizes = [
            1,
            57,
            200,
            1_000,
            5_437,
            12_300,
            65_000,
            65_537,
            131_052,
            1 << 20,
        ];
        for a in sizes {
            for b in sizes {
                let (one, two) = (block_bound(a + b), block_bound(a) + block_bound(b));
                assert!(one <= two, "{a} and {b}: {one} in one, {two} in two");
            }
        }
        // The footprint itself can take more for one block than for two.
        assert!(block_footprint(20_000) > 2 * block_footprint(10_000));
    }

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

    /// A message attached whole as it is written: a body of `body` bytes,
    /// `nested` messages of `forwarded` bytes in it, `Fwd0.eml`…, each with
    /// what its notes say of it, then a file of `file` bytes. What it holds
    /// is spent from `budget` as [`embed`] leaves it: (its text, its file).
    fn outer(
        [body, forwarded, nested, file]: [usize; 4],
        budget: &mut Budget,
    ) -> (Msg, usize, usize) {
        let mut m = Msg {
            own: Message {
                subject: Some("Outer".into()),
                ..Message::default()
            },
            header: String::new(),
            body: Body::Plain("b".repeat(body)),
            attachments: Vec::new(),
            left_out: LeftOut::default(),
            nested: Vec::new(),
        };
        m.left_out.push("the sender's address".into());
        for k in 0..nested {
            let held = block_footprint(forwarded);
            budget.spend_blocks(held).unwrap();
            let (at, counted) = (m.left_out.len(), m.left_out.more);
            m.left_out.push(format!("in Fwd{k}.eml: a note"));
            m.nested.push(Nested {
                at: m.attachments.len(),
                held,
                notes: at..m.left_out.len(),
                counted: m.left_out.more - counted,
            });
            let (name, bytes) = (format!("Fwd{k}.eml"), vec![b'f'; forwarded]);
            let eml = AttachedFile::new(Some(name), "message/rfc822".into(), false, bytes);
            m.attachments.push(eml);
        }
        let (text, held) = (block_footprint(body), block_footprint(file));
        budget.spend_blocks(text + held).unwrap();
        let bytes = vec![b'p'; file];
        let plan = AttachedFile::new(
            Some("plan.pdf".into()),
            "application/pdf".into(),
            false,
            bytes,
        );
        m.attachments.push(plan);
        (m, text, held)
    }

    /// `m`'s `.eml` written within a budget of `room`, what it holds spent
    /// first: what is left of it, and the memory spent once it is written.
    fn fitted(shape: [usize; 4], room: u64) -> (Msg, Result<Vec<u8>, TooLarge>, u64) {
        let mut budget = Budget::new(room, u64::MAX);
        let (mut m, mut text, mut file) = outer(shape, &mut budget);
        let written = write_fitting(&mut m, &mut text, &mut file, &mut budget);
        if written.is_ok() {
            // Given back once it is written, as `embed` does.
            budget.free_blocks(text + file);
            m.nested.iter().for_each(|n| budget.free_blocks(n.held));
        }
        (m, written, budget.memory_spent())
    }

    /// The memory the `.eml` of `m` takes, as it is written.
    fn eml_size(m: &Msg) -> u64 {
        block_footprint(Eml::of(m).size()) as u64
    }

    /// The names of the files `m` keeps, and of what it says it does not.
    fn names(m: &Msg) -> (Vec<&str>, Vec<&str>) {
        let kept = (m.attachments.iter())
            .map(|a| a.info.filename.as_deref().unwrap_or(""))
            .collect();
        let said = (m.left_out.iter())
            .map(|s| s.split(" (").next().unwrap_or(""))
            .collect();
        (kept, said)
    }

    #[test]
    fn an_eml_too_large_leaves_out_what_it_forwards_from_the_last_then_its_body() {
        // Room for two of the three it forwards, and the rest.
        let shape = [10_000, 30_000, 3, 1_000];
        let mut probe = Budget::new(u64::MAX, u64::MAX);
        let (two, text, file) = outer([10_000, 30_000, 2, 1_000], &mut probe);
        let room = probe.memory_spent() + eml_size(&two);
        let (m, written, spent) = fitted(shape, room);
        let (kept, said) = names(&m);
        assert_eq!(kept, ["Fwd0.eml", "Fwd1.eml", "plan.pdf"]);
        assert_eq!(
            said,
            [
                "the sender's address",
                "in Fwd0.eml: a note",
                "in Fwd1.eml: a note",
                "attachment Fwd2.eml"
            ]
        );
        let why = &m.left_out[3];
        assert!(
            why.contains("(left out: with it, this message's .eml would hold"),
            "{why}"
        );
        assert!(matches!(m.body, Body::Plain(_)));
        assert_eq!(written.unwrap().len(), Eml::of(&two).size());
        let held = two.nested.iter().map(|n| n.held as u64).sum::<u64>();
        assert_eq!(spent, room - held - (text + file) as u64);

        // A body too large once none is forwarded: the file is kept.
        let (m, written, _) = fitted([100_000, 100, 3, 1_000], room);
        assert!(written.is_ok());
        let (kept, said) = names(&m);
        assert_eq!(kept, ["plan.pdf"]);
        let gone = [
            "attachment Fwd0.eml",
            "attachment Fwd1.eml",
            "attachment Fwd2.eml",
        ];
        assert_eq!(
            said,
            [&["the sender's address"][..], &gone, &["the body"]].concat()
        );
        assert!(matches!(m.body, Body::None));

        // A file too large even so: the header alone.
        let (m, written, _) = fitted([1_000, 100, 3, 100_000], room);
        assert!(written.is_ok());
        let (kept, said) = names(&m);
        assert!(kept.is_empty() && m.nested.is_empty());
        let rest = ["the body", "attachment plan.pdf"];
        assert_eq!(said, [&["the sender's address"][..], &gone, &rest].concat());

        // Not even that: none written.
        let (_, written, _) = fitted([0, 0, 0, 10], 64);
        assert!(written.is_err());
    }

    #[test]
    fn notes_counted_of_a_message_left_out_are_counted_no_more() {
        // Twenty-five forwarded, their `.eml`s held, and room to write two
        // of them: the notes of the last six were counted, not said, and
        // go with them, each said in its place as far as there is room.
        let shape = [10_000, 1_000, 25, 1_000];
        let mut probe = Budget::new(u64::MAX, u64::MAX);
        let (two, _, _) = outer([10_000, 1_000, 2, 1_000], &mut probe);
        let mut all = Budget::new(u64::MAX, u64::MAX);
        outer(shape, &mut all);
        let (m, written, _) = fitted(shape, all.memory_spent() + eml_size(&two));
        assert!(written.is_ok());
        let kept = m.nested.len();
        assert!((1..19).contains(&kept), "{kept} kept");
        let notes = m.left_out.into_vec();
        assert_eq!(notes.len(), MAX_NOTES + 1);
        assert_eq!(notes[kept], format!("in Fwd{}.eml: a note", kept - 1));
        assert!(notes[kept + 1].starts_with(&format!("attachment Fwd{kept}.eml (left out")));
        assert_eq!(notes[MAX_NOTES], "and 6 more");
    }

    #[test]
    fn a_name_in_a_note_is_cut_after_its_first_characters() {
        assert_eq!(noted("Q3 report.pdf"), "Q3 report.pdf");
        let long = "é".repeat(NOTED_CHARS);
        assert_eq!(noted(&long), long);
        assert_eq!(noted(&format!("{long}x")), format!("{long}…"));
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
