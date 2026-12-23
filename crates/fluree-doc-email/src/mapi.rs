//! A message held as MAPI properties, whatever holds them: Outlook's `.msg`
//! ([`crate::msg`]) and the `winmail.dat` it sends ([`crate::tnef`]) store
//! the same properties, each its own way, and are read here alike.

use crate::mime::Headers;
use crate::{address, date, eml, markup, rtf, AttachedFile, Body};
use encoding_rs::{DecoderResult, Encoding};
use fluree_doc_model::budget::Budget;
use fluree_doc_model::{Mailbox, Message};
use fluree_doc_rtf::RtfError;
use std::borrow::Cow;
use std::collections::HashMap;

/// An embedded message nests a whole message inside an attachment; a bound
/// on how deep that goes keeps a hostile file finite.
pub const MAX_DEPTH: usize = 8;

/// The most notes [`crate::Email::left_out`] keeps of an Outlook message,
/// and [`crate::mhtml::Archive::left_out`] of a web archive, the rest
/// counted in one more ([`LeftOut`]). A file can name far more that it does
/// not hold than anyone reads, and each message attached whole lifts its
/// notes into those of the message it is in.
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
pub const MESSAGE_LOCALE: u16 = 0x3FF1;
pub const ATTACHMENT_HIDDEN: u16 = 0x7FFE;
/// An attachment's names, the first that reads standing for it.
pub const ATTACH_NAMES: [u16; 3] = [ATTACH_LONG_FILENAME, ATTACH_FILENAME, DISPLAY_NAME];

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

    /// The code pages its 8-bit strings, which predate Unicode in both
    /// formats, are read in.
    fn pages(&self) -> &Pages;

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

    /// Whether a value the container holds did not read since this was last
    /// asked, of this object or of any other in the same container: asked
    /// once an object's values are read, for what was lost to be said as
    /// its own, in [`Msg::left_out`].
    fn take_damaged(&self) -> bool {
        false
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
                let page = self.pages().of_string(id, &b);
                page.decode_without_bom_handling(&b).0.into_owned()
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

/// Where an object stands, which it takes its code pages from where it
/// states none.
#[derive(Clone, Copy)]
pub enum Of<'p> {
    /// The file's own message.
    File,
    /// A message attached whole to the message of these pages: its 8-bit
    /// strings are found to be in its language's page apart.
    Attached(&'p Pages),
    /// A recipient or an attachment of the message of these pages: its
    /// strings go with the message's.
    Part(&'p Pages),
}

/// The code pages the 8-bit strings of a message are read in, and those of
/// its recipients and attachments with them.
#[derive(Debug, Clone, Copy)]
pub struct Pages {
    /// The one declared for the 8-bit strings, else the one of the message
    /// or the object it stands in ([`Of`]).
    declared: Option<&'static Encoding>,
    /// The one declared, else that of the language, else Windows-1252.
    codepage: &'static Encoding,
    /// For the 8-bit strings [`Self::codepage`] does not read: that of the
    /// message's language, where it or the object it stands in states one.
    locale: Option<&'static Encoding>,
    /// Whether the message's 8-bit strings together are in [`Self::locale`]:
    /// a name of two characters does not tell, the body or the names beside
    /// it do.
    all_in_locale: bool,
    /// Whether one of those strings has a byte past ASCII.
    told: bool,
}

impl Pages {
    /// The pages that the fixed-size properties of an object standing at
    /// `of` state. `container` is the page its container states for every
    /// 8-bit string it holds, as a `winmail.dat` does (`attOemCodepage`):
    /// the strings read are the container's, so it comes before the
    /// properties, which say it of the message where that was stored.
    pub fn stated(
        fixed: &HashMap<u16, [u8; 8]>,
        container: Option<&'static Encoding>,
        of: Of,
    ) -> Self {
        let long = |id| {
            let v: &[u8; 8] = fixed.get(&id)?;
            Some(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
        };
        let (around, part) = match of {
            Of::File => (None, None),
            Of::Attached(p) => (Some(p), None),
            Of::Part(p) => (Some(p), Some(p)),
        };
        let own_locale = long(MESSAGE_LOCALE).and_then(locale_encoding);
        // UTF-16 is the page of the Unicode strings, not of the 8-bit ones;
        // a page unknown, or the system's (0), is none declared. A message
        // attached whole that states its language and no page is in its
        // language's, not in a page of another language its message
        // declares; UTF-8, which any language's text may be in, it takes,
        // its strings then telling which of the two they are in.
        let declared = [MESSAGE_CODEPAGE, INTERNET_CPID]
            .into_iter()
            .filter_map(|id| long(id).and_then(encoding));
        let declared = (container.into_iter().chain(declared))
            .find(|&page| page != encoding_rs::UTF_16LE && page != encoding_rs::UTF_16BE)
            .or_else(|| match of {
                Of::Attached(_) if own_locale.is_some() => around
                    .and_then(|p| p.declared)
                    .filter(|&page| page == encoding_rs::UTF_8),
                _ => around.and_then(|p| p.declared),
            });
        let locale = own_locale.or(around.and_then(|p| p.locale));
        Pages {
            declared,
            codepage: declared.or(locale).unwrap_or(encoding_rs::WINDOWS_1252),
            locale,
            all_in_locale: part.is_some_and(|p| p.all_in_locale),
            told: part.is_some_and(|p| p.told),
        }
    }

    /// Whether the message's strings have yet to tell whether they are in
    /// the page of its language: it states one, or the message it is
    /// attached to does.
    pub fn undecided(&self) -> bool {
        self.locale.is_some()
    }

    /// Find that out from `strings`, the message's 8-bit strings that tell
    /// its page ([`VOTERS`]).
    pub fn vote(&mut self, strings: &[&[u8]]) {
        if let Some(page) = self.locale {
            self.all_in_locale = kept_in(page, self.codepage, strings);
            self.told = strings.iter().any(|b| !b.is_ascii());
        }
    }

    /// The page the 8-bit value `b` of the string property `id` is in.
    fn of_string(&self, id: u16, b: &[u8]) -> &'static Encoding {
        // The message decides those its declared page does not tell. The
        // internet headers are as the message was sent, and are long: a
        // stray byte among them does not move them.
        self.locale
            .filter(|&page| match (self.all_in_locale, id) {
                (true, TRANSPORT_HEADERS) => !told_past_loss(page, self.codepage, b),
                (true, _) => !told(page, self.codepage, b),
                (false, _) => kept_in(page, self.codepage, &[b]),
            })
            .unwrap_or(self.codepage)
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
        let declared = self
            .declared
            .filter(|&page| page != encoding_rs::UTF_8 && page.is_ascii_compatible());
        match (self.locale, declared) {
            (Some(locale), _) if self.all_in_locale => locale,
            (_, Some(page)) if self.told || page != encoding_rs::WINDOWS_1252 => page,
            (locale, _) => locale.unwrap_or(encoding_rs::WINDOWS_1252),
        }
    }
}

/// The strings that tell a message's page, each where it has no UTF-16
/// value: its subject, its sender's name and its body; beside them, the
/// names of its recipients ([`DISPLAY_NAME`]) and of its attachments
/// ([`ATTACH_NAMES`]).
pub const VOTERS: [u16; 3] = [SUBJECT, SENDER_NAME, BODY];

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

/// A message, read from its properties.
pub struct Msg {
    pub own: Message,
    pub header: String,
    pub body: Body,
    pub attachments: Vec<AttachedFile>,
    /// [`crate::Email::left_out`].
    pub left_out: LeftOut,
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

    /// A note said before all the others, however many there are: the one
    /// on the message's own body, made once its files are listed. Past the
    /// bound, the last kept is counted instead.
    pub(crate) fn push_first(&mut self, note: String) {
        if self.said.len() == MAX_NOTES {
            self.said.pop();
            self.more = self.more.saturating_add(1);
        }
        self.said.insert(0, note);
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

/// The message `props` holds: its header, its body and the files it
/// carries. `depth` is how many messages it is embedded in.
pub fn message(props: &impl Properties, depth: usize, budget: &mut Budget) -> Msg {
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
    // Said after what the message itself lost, its body above all, which
    // many recipients would otherwise put past the bound.
    let mut of_recipients = LeftOut::default();
    let mut damaged = false;
    if own.to.is_empty() && own.cc.is_empty() && own.bcc.is_empty() {
        // What the message's own values lost is told apart from a
        // recipient's.
        damaged = props.take_damaged();
        recipients(props, &mut own, &mut of_recipients);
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
            // Outlook ends what it compresses with a NUL, or with several:
            // no text, and a paragraph where one is taken for it.
            Some(Some(mut r)) => {
                r.truncate(r.iter().rposition(|&b| b != 0).map_or(0, |at| at + 1));
                Body::Rtf(r)
            }
            Some(None) => {
                left_out.push("the body (its compressed RTF does not read)".into());
                Body::None
            }
            None => Body::None,
        },
    };
    if props.take_damaged() || damaged {
        left_out.push_with(|| {
            let of = noted(own.subject.as_deref().unwrap_or("with no subject"));
            format!("part of message {of}")
        });
    }
    left_out.lift(&of_recipients, str::to_string);
    if let Some(dropped) = props.dropped() {
        left_out.lift(dropped, str::to_string);
    }
    let attachments = attachments(props, depth, budget, &mut left_out);
    left_out.extend(props.unread().map(String::from));
    Msg {
        own,
        header,
        body,
        attachments,
        left_out,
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

fn recipients(props: &impl Properties, own: &mut Message, left_out: &mut LeftOut) {
    for r in props.recipients() {
        let name = r.string(DISPLAY_NAME);
        let address = r.string(SMTP_ADDRESS).or_else(|| {
            let smtp = r
                .string(ADDR_TYPE)
                .is_some_and(|t| t.eq_ignore_ascii_case("SMTP"));
            smtp.then(|| r.string(EMAIL_ADDRESS)).flatten()
        });
        let none = name.is_none() && address.is_none();
        if r.take_damaged() || none {
            left_out.push_with(|| match &name {
                Some(n) => format!("part of recipient {}", noted(n)),
                None => "a recipient with no name or SMTP address that reads".into(),
            });
        }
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
                None => fluree_doc_html::decode_or(&b, props.pages().eight_bit_page()),
            },
            _ if weak => fluree_doc_html::decode_or(&b, encoding_rs::WINDOWS_1252),
            // One unknown, or the system's (0), is none: a byte-order mark
            // tells, else UTF-8 where the bytes are valid, else the charset
            // the page declares, else the page the message's 8-bit strings
            // are found in.
            _ => match cpid.and_then(encoding) {
                Some(page) => page.decode(&b).0.into_owned(),
                None => fluree_doc_html::decode_or(&b, props.pages().eight_bit_page()),
            },
        };
        return Some(text).filter(|t| !t.trim().is_empty());
    }
    props.string(HTML)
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
pub fn unmarked_utf16(b: &[u8]) -> Option<(&'static Encoding, &[u8])> {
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
    props: &impl Properties,
    depth: usize,
    budget: &mut Budget,
    left_out: &mut LeftOut,
) -> Vec<AttachedFile> {
    let mut out = Vec::new();
    for a in props.attachments() {
        let filename = ATTACH_NAMES
            .iter()
            .find_map(|&id| a.string(id))
            .and_then(|n| crate::base_name(&n));
        let name = noted(filename.as_deref().unwrap_or("with no name"));
        let of = |what: &str| format!("attachment {name}: {what}");
        if let Some(dropped) = a.dropped() {
            left_out.lift(dropped, of);
        }
        // Whether its name did not read, told apart from its data.
        let name_damaged = a.take_damaged();
        let part = || format!("part of attachment {name}");
        // Opened once: what it reads is counted.
        let embedded = a.embedded();
        let attached_whole = embedded.is_some();
        if let Some(embedded) = embedded.filter(|_| depth < MAX_DEPTH) {
            if name_damaged {
                left_out.push_with(part);
            }
            // A message attached whole comes back as an `.eml` of its own,
            // so it reaches its reader as any forwarded message does.
            let mut inner = message(&embedded, depth + 1, budget);
            if let Body::Rtf(b) = &inner.body {
                // Its elements are let go once their text is taken, so what
                // they spent is given back: a message forwarding many in
                // rich text keeps the budget for its own body. The text is
                // kept, in the `.eml`, as an attachment's bytes are.
                let text = budget.released(|budget| {
                    let (els, _) = fluree_doc_rtf::parse_within(b, budget)?;
                    Ok(fluree_doc_model::to_text(&els))
                });
                inner.body = match text {
                    Ok(text) => Body::Plain(text),
                    Err(e) => {
                        inner.left_out.push(unread_body(&e));
                        Body::None
                    }
                };
            }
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
            // The `.eml` written has no place to say it.
            let noted_stem = noted(&stem);
            left_out.lift(&inner.left_out, |what| {
                format!("in {noted_stem}.eml: {what}")
            });
            out.push(AttachedFile::new(
                Some(format!("{stem}.eml")),
                "message/rfc822".into(),
                false,
                bytes,
            ));
            continue;
        }
        let data = a.binary(ATTACH_DATA);
        let data_damaged = a.take_damaged();
        let Some(bytes) = data else {
            // A file kept elsewhere, by its path or its address, is named
            // and no more.
            left_out.push_with(|| match (attached_whole, data_damaged) {
                (true, _) => {
                    format!("attachment {name} (messages attached more than {MAX_DEPTH} deep)")
                }
                (_, true) => format!("attachment {name} (it does not read)"),
                _ => format!("attachment {name} (the message does not hold it)"),
            });
            continue;
        };
        let content_type = a
            .string(ATTACH_MIME_TAG)
            .map(|t| t.to_ascii_lowercase())
            .unwrap_or_else(|| guess_type(filename.as_deref()).to_string());
        let hidden = a.fixed(ATTACHMENT_HIDDEN).is_some_and(|v| v[0] != 0);
        let content_id = a.string(ATTACH_CONTENT_ID);
        if a.take_damaged() || name_damaged {
            left_out.push_with(part);
        }
        let inline = hidden || (content_type.starts_with("image/") && content_id.is_some());
        out.push(
            AttachedFile::new(filename, content_type, inline, bytes.into_owned())
                .with_content_id(content_id.as_deref()),
        );
    }
    out
}

/// `name` as a note gives it: its first [`NOTED_CHARS`] characters, and
/// `…` where it goes on.
pub(crate) fn noted(name: &str) -> Cow<'_, str> {
    match name.char_indices().nth(NOTED_CHARS) {
        Some((at, _)) => Cow::Owned(format!("{}…", &name[..at])),
        None => Cow::Borrowed(name),
    }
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
        // An embedded message's RTF was read into its text as it was met.
        Body::Rtf(_) | Body::None => ("text/plain", ""),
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

pub fn base64_lines(bytes: &[u8]) -> String {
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
pub fn encoding(cp: u32) -> Option<&'static Encoding> {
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
    fn a_name_in_a_note_is_cut_after_its_first_characters() {
        assert_eq!(noted("Q3 report.pdf"), "Q3 report.pdf");
        let long = "é".repeat(NOTED_CHARS);
        assert_eq!(noted(&long), long);
        assert_eq!(noted(&format!("{long}x")), format!("{long}…"));
    }

    #[test]
    fn base64_encodes_in_lines() {
        assert_eq!(base64_lines(b"Hello"), "SGVsbG8=");
        assert_eq!(
            crate::mime::base64(base64_lines(&[7u8; 200]).as_bytes()),
            vec![7u8; 200]
        );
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
}
