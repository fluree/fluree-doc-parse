//! A message held as MAPI properties, whatever holds them: Outlook's `.msg`
//! ([`crate::msg`]) and the `winmail.dat` it sends ([`crate::tnef`]) store
//! the same properties, each its own way, and are read here alike.

use crate::mime::Headers;
use crate::{address, date, eml, markup, rtf, AttachedFile, Body};
use encoding_rs::{DecoderResult, Encoding};
use fluree_doc_model::budget::{block_footprint, Budget, TooLarge};
use fluree_doc_model::{Mailbox, Message};
use fluree_doc_rtf::RtfError;
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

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

    /// A note said before all the others, however many there are: the one
    /// on the message's own body, made once its recipients are read. Past
    /// the bound, the last kept is counted instead.
    ///
    /// Only before the messages attached whole are read: each is kept with
    /// the places of its notes ([`Nested`]), which this would move.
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
            if name_damaged {
                left_out.push_with(part);
            }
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
        let damaged = a.take_damaged() || name_damaged;
        let inline = hidden || (content_type.starts_with("image/") && content_id.is_some());
        // What it comes to in its `.eml` is spent before its bytes are
        // copied out of the container: a file refused is never held.
        let named = AttachedFile::new(filename.clone(), content_type, inline, Vec::new())
            .with_content_id(content_id.as_deref());
        if let Err(e) = spend_part(&named, Some(bytes.len()), depth, budget, ahead) {
            left_out.push(format!("attachment {name} ({e})"));
            continue;
        }
        // Said of a file kept: one left out is said to be, and no more.
        if damaged {
            left_out.push_with(part);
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
                m.left_out.push_first(unread_body(&e));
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
        m.left_out.push_first(format!("the body ({e})"));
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
pub(crate) fn noted(name: &str) -> Cow<'_, str> {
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
