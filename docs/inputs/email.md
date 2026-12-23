# Email: .eml, .msg and winmail.dat

```bash
fdoc convert reply.eml -f doco
fdoc convert reply.msg -f md
fdoc convert reply.eml --attachments ./attachments
```

An `.eml` is a message as it travels between mail servers (RFC 5322 and
MIME); every client can save one. A `.msg` is Outlook's own format, and
[`winmail.dat`](#winmaildat) what it sends a message in rich text as. All
are read into the same elements.

An email is usually a thread. A reply carries the earlier messages in its
body, each written by someone else, at another time, to other people. Read
as one body, every claim in it would belong to whoever sent the last reply.
So the body is split into its messages:

```
From: Lena Holt <lena@example.com>
To: Kai Moreno <kai@example.com>
Date: Fri, 17 Jul 2026 13:48:00 -0500
Subject: RE: Pilot

The credit is fair.

On Fri, Jul 17, 2026 at 10:05 AM Kai Moreno <kai@example.com> wrote:

We will apply a credit of $15,000.
```

Each message opens with its header and continues with its body. The header
stays **in the text**, the way a printed thread shows it, so an extractor
reading the text sees who wrote each part. There is no geometry
(`bbox` is absent and `page` is `0`), and nothing to escalate.

## Messages

The element that opens each message carries its header as structured
fields, in `message`:

| field | meaning |
|---|---|
| `from`, `to`, `cc`, `bcc` | mailboxes: `{name?, address?}` |
| `date` | when it was sent, ISO 8601 |
| `subject` | the subject line |
| `message_id`, `in_reply_to`, `references` | message identifiers, without angle brackets |
| `quoted` | `true` for a message quoted or forwarded in another's body |

The elements after it, up to the next element that opens a message or
returns to one, are that message's body. A message can go on after a quote
nested in it (see [below](#text-after-a-quote)); the element where it does
carries `resumes`, the `id` of the element that opened it.

- **The file's own message** takes its header from the file's headers. Its
  `date` keeps the sender's UTC offset: `2026-07-17T13:48:00-05:00`.
- **A quoted message** takes its header from the text that introduces it,
  and is as complete as that text is. An attribution line (`On Fri, Jul 17,
  2026 at 10:05 AM Kai Moreno <kai@example.com> wrote:`) gives a sender and
  a time. An Outlook header block (`From:`, `Sent:`, `To:`, `Subject:`) gives
  more. Its `date` has no offset, because the quote does not state one.

In [DoCO](../formats/doco.md#emails-are-threads-of-messages), each message
is a `doc:Message` node containing its elements, and each sender or
recipient is a `doc:Mailbox` node you can join to a contact by its
address.

## Quoted and forwarded messages

Clients quote in two ways, and both are read, alone or mixed in one thread:

- **Attribution and `>`**, as Gmail, Apple Mail and most others write it:
  an `On … wrote:` line (possibly wrapped over two or three lines), then the
  quoted text with `>` before each line, nested a level deeper for each
  earlier reply. Gmail writes the attribution outside the quote; Apple Mail
  writes it inside, as the quote's first line. The `>` marks are removed.
- **Header blocks**, as Outlook writes it: an optional separator
  (`-----Original Message-----`, a line of underscores,
  `---------- Forwarded message ---------`, `Begin forwarded message:`),
  then `From:`, `Sent:` or `Date:`, `To:`, `Cc:` and `Subject:` lines, with
  the earlier message under them unmarked. Outlook sets the separator
  straight under the reply's last line, and wraps a long recipient list
  over several lines; both are read.

A thread that passed through both kinds of client carries both: an Apple
Mail reply quotes an Outlook thread as a run of header blocks inside its
`>` quote, and each block is a message of its own, with its own sender,
date and subject.

Quoted text with nothing to say whose it is, a `>` quote with no
attribution above it, is a quoted message all the same. Its `message` says
only that it is quoted.

In HTML, a quote is what the markup marks as one: a `<blockquote>` with
`type="cite"` (Apple Mail, Thunderbird), Gmail's `gmail_quote`, and the
containers Yahoo and Proton put around a quote. Gmail's indent button also
writes a `<blockquote>`, with no quotation in it, and is not taken for one.

All of these are recognised in English, German, French, Spanish and Dutch.
Messages appear in reading order, newest first, the way a reply sets them.

### Text after a quote

A message does not always end where the quote in it starts. Gmail can set a
reply's signature below the message it quotes, and a mail server adds its
footer below everything:

```
> On Sep 29, 2026, at 5:05 PM, Kai Moreno <kai@example.com> wrote:
>
> Is the ontology included?
>
> On Tue, Sep 29, 2026 at 1:01 PM Lena Holt <lena@example.com> wrote:
>> The brief is attached.
>
> --
> Kai Moreno, Senior Director
> 1 Main Street, Springfield
```

The signature is Kai's, though it comes after Lena's message. Text that
returns to a shallower quote level, or out of a quote altogether, returns
to the message open at that level. The element where it does carries
`resumes`, and in DoCO its elements go back into that message's
`doc:Message`. A reply written below the quote it answers is the sender's
own text, the same way.

Outlook quotes without marks, so its header blocks follow one another at
one level, and nothing in a thread of them says where a message would go
on. Text after the last block is the last message's.

## Signatures

Each message's signature is marked: the sign-off, the name, title and
company under it, phones, the office address, and a legal footer. Every
element in it carries `signature: true`. In DoCO the elements sit in a
`doc:Signature` inside the message, with `doc:signer` pointing at the
message's sender.

```
Thanks so much,

-Ada Park
Executive Director, Learner Network
Example State University
```

A signature belongs to whoever sent the message it ends, quoted messages
included, so each signature in a thread is its own sender's. That is what
lets a consumer keep what a signature says, an office address above all,
on the sender and their organisation, rather than on whatever company the
message discusses.

A signature is found from the end of each message, by the lines that open
one:

- `-- `, which sets a signature apart by convention. Everything after it is
  signature.
- A sign-off (`Thanks,`, `Best regards`, `Mit freundlichen Grüßen`,
  `Cordialement`) with a name under it, or on its line (`Thanks, Kai`).
- The sender's name on a line of its own, as the header gives it, or their
  first name with a surname: `Kai`, `Kai Moreno`, `Moreno, Kai`.
- A name after a dash: `-Kai`, `— Kai`.

The lowest of these lines is in the signature, and the signature runs up
from it over blank lines, rules and more of the same: `Best,` over `Kai`
over a blank line over `Kai Moreno` is one signature. It runs down to the
end of the message, or to a paragraph of prose: terms pasted under a
sign-off are not part of it, though a legal footer below them is, as a
second signature. A message with none of these lines but a legal footer at
its end has that footer for its signature.

A message does not start with its signature unless it is little else: a
notification that opens with the sender's name has a masthead, not a
signature. A message's text after a quote nested in it can start with its
signature, and often does.

## Bodies

A message sent as both plain text and HTML (`multipart/alternative`, which
is what Gmail and Outlook send) is read from its **plain text**. The plain
text states the quoting outright, while the HTML states it in markup that
each client writes differently, and both carry the same words. A message
sent only as HTML is read by the [HTML reader](office-and-web.md#html),
and split into messages the same way.

Some senders, mostly billing and notification systems, build the plain
text by stripping the tags from the HTML and stopping there. The style
sheet's rules and the character references (`03&#47;14&#47;2026`) are left
in it as text, or whole runs of markup are. Such a plain text is set aside
and the HTML is read instead. Markup only counts when the HTML does not show
it as text, so a message that writes `&amp;` or `<td>` on purpose, as one
about markup might, keeps its plain text.

In plain text, a blank line ends a paragraph, and the line breaks inside a
paragraph are kept, so a signature's name, title and company stay on
separate lines. Lines starting with `-`, `*`, `•` or `1.` are list items.
`format=flowed` text is rejoined where the sender's client wrapped it.
Placeholders for inline images, Outlook's `[cid:image001.png@…]` and Apple
Mail's `<image001.png>`, are not text: they are removed, and the image they
name is drawn there (see [Images in the body](#images-in-the-body)). So are
the zero-width characters clients leave at the ends of lines.

Bodies are decoded from base64 and quoted-printable, and from their declared
charset. Text labelled `us-ascii` or `iso-8859-1` that is valid UTF-8 is
read as UTF-8, since that mislabelling is common. A body that names no
charset and is not valid UTF-8 is read as Windows-1252, not guessed at as
an undeclared [text file](office-and-web.md#text-encodings) is: the MIME
standard gives a text part with no charset parameter US-ASCII (RFC 2046
§4.1.2; RFC 2045 §5.2 does the same for a part with no Content-Type),
which is read, as browsers read the label, as Windows-1252, the same as a
body labelled `us-ascii`.
Headers encoded as `=?utf-8?Q?…?=`, and attachment names encoded as
`filename*=utf-8''…`, are decoded.

## Attachments

An attachment is a document of its own, so its content is **not** part of
this output. Attachments are described instead:

- In DoCO, on the document node as `doc:attachments`: filename, content
  type, size in bytes, the SHA-256 of its bytes, and whether the file is
  shown inline in the body (an image pasted into the message).
- On stderr, `fdoc` names the first 20 files it left out and counts the
  others. An inline image read into the body (see
  [Images in the body](#images-in-the-body)) is not one of them: the note
  counts it apart, as read.
- What an Outlook message (`.msg`, `winmail.dat`) holds and `fdoc` cannot
  read is said too (`warning: …: not read: attachment plan.docx (the message
  does not hold it)`): an attachment, a recipient or a part of the message
  whose data is damaged, a file the message names and keeps elsewhere, or a
  body whose rich text is damaged, said before anything else. Its header and
  its other files are read all the same. It is `Email::left_out` in the
  library. What the messages attached whole in it leave out is said with it,
  each named by the first 100 characters of its subject (`in Budget.eml:
  …`); past the first 20 things, the rest are counted (`and 980 more`).

`--attachments DIR` saves each email's files under `DIR/<email name>/`, the
name without its extension (two inputs of one name in a batch keep theirs,
then are numbered), so you can convert them on their own:

```bash
fdoc convert reply.eml --attachments ./att
fdoc convert ./att/reply/
```

A saved attachment converted on its own has that same SHA-256 as its
document's `doc:sha256`, which is the join from an email to the documents it
carried. The same file forwarded in fifty threads has one hash, whatever it
was called each time.

A message forwarded *as an attachment* comes back as an `.eml` of its own,
including one embedded in an Outlook `.msg`. Signature parts
(`application/pkcs7-signature`, `application/pgp-signature`) are skipped.
Attachment names never contain a directory: `../../report.pdf` is
`report.pdf`. A name `--parse-attachments` could write a conversion under
(64 hexadecimal digits, alone or before a `.`) is saved with a `_` before
it, so no file the sender names passes for another's conversion.

In Rust, `fluree_doc_email::parse` returns the attachments beside the
elements, as bytes with their description, for your own pipeline to read:

```rust
let email = fluree_doc_email::parse(&bytes)?;
for file in &email.attachments {
    // file.info.filename, file.info.content_type, file.info.sha256, file.bytes
}
let notes = email.notes(); // document info and attachment descriptions, for the emitters
```

### Reading the attachments too

`--parse-attachments` (with `--attachments DIR`) also converts each file,
in the format asked for, into `DIR/<email name>/<sha256>.<format>` beside
the saved files: one output per file by its bytes, however often and under
whatever names it was sent, so the output's name is the join to
`doc:attachments`. A message attached to the message is converted too, and
its own attachments followed, three levels deep. Each file is converted as
`convert` would convert it on its own, but as a document of its own: the
flags naming the e-mail's document (`--doc-iri`, `--base-iri`,
`--source-name`) are not its. An image the body shows is read with the body
(see below), not again; another image only when something is configured to
read it. At most 200 files, of 64 MiB each and 256 MiB in all, are
converted; one note on stderr counts what was and says why each other was
not (`no reader`, its error, `TooLarge`, `TooMany`). Each output is written
as soon as it is made, and each file is converted within what the message
leaves of a document's memory budget, since the message is held while its
files are read: a file the message leaves too little room for fails as too
large, and the others still convert. A message attached is opened again
for its own files within that share too, without its body being made a
second time, so its files are followed even where it was too large to
convert (see
[Limits](../reference/limits.md#files-an-e-mail-carries)).

```bash
fdoc convert reply.eml --attachments ./att --parse-attachments -f doco
```

In Rust, `fluree_doc_email::parse_attachments` does the walk with a reader
you supply, so this crate still compiles no other reader:

```rust
let children = fluree_doc_email::parse_attachments(
    &email,
    &fluree_doc_email::AttachmentLimits::default(), // depth 3, 64 MiB, 256 MiB, 200 files
    &mut |file, depth| match file.info.content_type.as_str() {
        "text/csv" => Some(fluree_doc_csv::parse(&file.bytes).map_err(|e| e.to_string())),
        _ => None, // no reader: `Outcome::NoReader`
    },
);
for c in &children {
    // c.info (sha256 is the key), c.depth, c.parent (the attached message's sha256), c.outcome
}
```

## Images in the body

An image the message shows in its body — a screenshot pasted into a reply,
a scanned form, a signature's logo — is one of its files, listed with
`inline: true`, and it is also drawn where the body shows it: a
`doco:Figure`, `figure-0-<n>` in the order the body first shows its images,
after the paragraph, list item or table holding it. The body says where by
Outlook's `[cid:…]` or Apple Mail's `<name.png>` in plain text, or by
`<img src="cid:…">` in HTML, matched to the file by its `Content-ID` (or
its name): the one written exactly so, else one written in another case.
An image shown twice is one image, its figure drawn twice.

A figure's text is the image's alternative text (`alt`), where the HTML
gives it one, and nothing where the plain text marks it. A signature's
icons carry such text (`LinkedIn`, `Logo`), which would otherwise read as
words of nearly every corporate message: the reader leaves out the
alternative text of an image under the floor a model is sent (below), its
size read from its PNG, JPEG, TIFF, GIF, BMP or WebP header, and keeps its
figure. An image whose header gives no size keeps its text. In Markdown and
plain text a figure with no words prints nothing; in the graph, JSON and
XHTML it still marks where the image is shown. In Rust,
`fluree_doc_email::parse` reads them so too: `email.elements` holds no
alternative text for such an icon, and `fluree_doc_model::under_model_floor`
and `stored_size` are the rule, for a caller to judge an image by it. In
mode `deterministic`, each image the body shows is a figure all
the same, the elements after it numbered one further, and the graph lists
it in [`doc:unreadImages`](../formats/doco.md#images-nothing-read)
(`NotRead`).

Its text is read as a DOCX picture's is (see
[Office files](office-and-web.md#docx)): by OCR (mode `ocr`, `--ocr-words`,
`<stem>_m<n>.json`), by a model's reading supplied (`--tier-results`,
`<stem>_m<n>.json`) or by the configured model, and placed right after its
figure, within what the message left of its memory budget
(`email.budget`): an image whose reading is past it is listed
`PastMemoryLimit`, the message and the images before it kept. `fdoc dev
render-routed` writes each
image as `<stem>_m<n>.png`, `kind: "media"`, reason `embedded_image`
(`small_image` under the floor a model is sent, below; `untexty_image` where
the pixel probe does not take it for text, for OCR only), with
its `figure` and its `part`: the `cid:` URL the message names it by, or
`attachment <n>` (its place in `doc:attachments`, from 1) where no
Content-ID names that part alone. Each part is one image, whatever its file
name: two pasted images a client called `image.png` alike are read apart. An
image nothing read is counted on stderr and listed in
[`doc:unreadImages`](../formats/doco.md#images-nothing-read); one no engine
decodes, such as a logo kept as EMF or WMF, is told by its first bytes
whatever is configured, and listed there as `UnsupportedFormat`, but neither
counted nor warned about.

With a model configured and no OCR, an image the body shows is sent to it
as a document's picture is ([the rules](office-and-web.md#docx)): when its
header reads, when it has at least 400 pixels on its longer side and 48 on
its shorter (a message has no page to measure it against, and a small
signature logo, a social icon or a rule is under that floor), and when the
pixel probe takes it for text: a capture of a few lines on a wide screen, a
one-line capture of a form, a labelled chart or a phone's photograph of a
page are sent, each a request the provider bills, and each image leaving
the machine. A photograph, a logo drawn large or an illustration the probe
does not take for text is not sent, and listed as `NotTexty`, not counted on
stderr either. A small dialog box can be under the floor (380 pixels wide):
an image not sent is listed in `doc:unreadImages` as `Small`, and not
counted in the note on stderr, since a PNG logo is under the floor on nearly
every signed message; `--verbose` names each, and mode `ocr` reads them.
`escalation.max_crops` caps how many a message sends, and `--no-escalate`
sends none. OCR reads first in mode `vlm`, so only an image OCR read no text in
is sent; with `--tier-results`, none is. OCR reads every image, whatever the
probe makes of it, and words written for an image (`--ocr-words`) and a
reading supplied (`--tier-results`) are taken whatever it shows: neither
costs a call.

Where the body does not mark it — the plain text is read and only the HTML
version shows the image, as most clients send it — an inline image is drawn
at the end of the file's own message, before anything it quotes. An image
the HTML shows by its `cid:` is inline whatever its part's disposition
says, wherever the message nests its `multipart/related` (inside the
`multipart/alternative` or around it): some libraries mark a related image
`attachment` for its file name. The `cid:` is read as the HTML body reads
it (RFC 2392): `CID:` as `cid:`, `%40` as `@`, and an image the HTML hides
shows nothing; it is matched to its part as a figure's is, so a message
reads the same whichever version is its body. The HTML versions that are
not the body are read for their images after the body, from what it leaves
of the message's memory, so a long one never costs the body its text: one
past what is left marks every image a `cid:` names as shown. An image an HTML version
shows only outside the content it marks as its main (`<main>`: a
template's banner, a logo in its footer) is the template's, not the
message's: it is not drawn at the end either, where a model could be sent
it. An inline image no version shows at all still is. A mark
naming no image the message carries is dropped as before: a reply keeps the
`[cid:…]` of images its quoted messages no longer hold. A message without
images converts as it did.

In Rust, `email.media` lists the images (figure, `cid:` or `attachment <n>`
part),
`email.media_bytes(&m)` gives one's bytes, and
`fluree_doc_image::place_after_figures` puts what was read after its
figure.

## Document metadata

The file's own message is the document's metadata:

| DoCO, on `foaf:Document` | from |
|---|---|
| `dcterms:title` | `Subject` |
| `dcterms:creator` | `From` |
| `dcterms:created` | `Date` |

## Outlook .msg

A `.msg` that Outlook received keeps the message's original internet
headers, and those are read first. One that Outlook sent or saved as a
draft has no internet headers, so it is read from Outlook's own
properties. Its date is then in UTC. Senders inside an Exchange
organisation are given their SMTP address, not their internal directory
name.

Messages saved without Unicode, by older versions of Outlook, are decoded
from the code page they name, or, where they name none (or UTF-16, the page
of the Unicode strings, or one unknown), from that of the language they
state, else Windows-1252. A message attached whole that states no language
takes the page and the language of the one it is attached to, where it names
no page itself; one that states its language and no page is in that
language's page, not in a page of another language the one it is attached to
names: where that one names UTF-8, which any language may be written in, it
is in UTF-8 or in its language's page as its own strings tell, as below. A
message sent in UTF-8 or ISO-2022-JP may have kept its text in its
language's page all the same, so where it states a language the message is
read as a whole first: its subject, its sender's name, its body, and its
recipients' and attachments' names. Of those strings its named page does not
read entire, where it loses more than half of what they hold past ASCII and
the language's page reads more, the message is in the language's page; in a
page of two bytes a character (Chinese, Japanese, Korean), half is enough. A
string the named page reads but for a character cut at its end does not
count. A cut is two bytes of the character or more, or, in UTF-8, the first
byte alone of a character of two bytes (`C2` to `DF`) of the script of a
character before it in the string: one whose first byte is the same or
beside it (`D0` or `D1` in Cyrillic; `E0`, which starts a character of three
bytes, is taken beside `DF`), or, in Latin, where both first bytes are of
`C3` to `C5`, as a Latin or Cyrillic name cut inside its last letter ends
(`Иван Петро` and the first byte of `в`, `Jan Kova` and that of `ř`). One byte alone that starts a character of three bytes or four
is as often a letter of the language's page (`Мёд` in Windows-1251, `Zoé` in
Windows-1252), and is not a cut; nor is one of two bytes with no character
of UTF-8 of its script before it, as where two letters of a page of one
byte read as a character of another (`ÚŽASNÉ` in Windows-1250, `ВІД` in
Windows-1251). Its recipients and attachments go with it.

A string the named page reads entire, or but for a character cut at its
end, still stays in it where that is not by chance: the named page is not
one of one byte a character, which reads most bytes, and the string holds a
character past ASCII where the language's page is one of one byte, past
U+07FF where it is not, as Chinese, Japanese or Korean in UTF-8 do. Other
strings take the message's page; in a message found to be in its named
page, a string is read in the language's where the named page loses as much
of it as above and the language's reads more. The original internet headers
are as the message was sent, and long, so a stray byte among them does not
move them: in a message found to be in the language's page, they stay in
the named page only where the characters past ASCII it reads, counted as
above, outnumber the bytes it loses. A damaged character or two are shown
as U+FFFD, the text around them as written.

What this does not tell apart: a name of Latin, Greek or Cyrillic letters
in UTF-8 beside text kept in a Chinese, Japanese or Korean page is read in
that page, as two bytes of its characters often are such a letter of UTF-8;
a single short string damaged in its middle so that it loses half of what
it holds past ASCII can have a message in UTF-8 read in a Chinese, Japanese
or Korean page; a string of a page of one byte in which two letters past
ASCII read as a character of UTF-8 whose first byte is its last letter or
one beside it (or both of `C3` to `C5`), that letter the first byte of a
character of two, is taken for one in UTF-8 cut inside its last letter
(`NESCAFÉ® FRAPPÉ` in Windows-1252, where `É®` reads `ɮ`, whose first byte
is that of `É`); a name in UTF-8 cut inside a Cyrillic letter past the
Russian alphabet (`Қ`, `Ә`, whose first bytes are `D2` and `D3`) after
letters of it alone is not taken for a cut, as `D3` is also what two
letters of Windows-1250 read as (`ÓŁ` in `DÓŁ Ń`); and a
code page that reads a message's every byte (Windows-1252, KOI8-R, or GBK
reading Cyrillic) is taken as its page whatever its language: a German
message named Windows-1251 whose subject holds `F6 E4 FC` reads `цдь`, not
`öäü`. Telling the two apart by the letters of the language would misread
others: a French sentence under a Russian locale whose only accented letter
is a word alone (`à`, `è`) would turn Cyrillic, and a short Arabic, Hebrew
or Greek string under a Latin locale would turn Latin. Where a
message is in its language's page, a short string of that page that reads
whole as UTF-8 by chance (`Её` in Windows-1251, which UTF-8 reads as `Ÿ`)
is still read as UTF-8, and so are internet headers of that page in which
UTF-8 reads more such characters than it loses bytes. The other way,
internet headers in UTF-8 whose only letters past ASCII are Latin, Greek or
Cyrillic, in a message found to be in a Chinese, Japanese or Korean page,
are read in that page: `From: Zoé Durand` reads `Zo茅 Durand` beside text
in GBK, `José` reads `Jos챕` beside text in EUC-KR. Their bytes are those of
short headers of that page that UTF-8 happens to read (`通知` is two
characters of UTF-8 below U+0800), which are read in that page as they
should be.

The HTML body is read in the code page the message names for its internet
form. Where it names none, one unknown, or the system's (0), a byte-order
mark decides, then UTF-8 where the bytes are valid, then the charset the
page's `<meta>` declares (as the [HTML reader](office-and-web.md#html)
reads it), then the page the message's 8-bit strings are found in: that of
its language where its strings past ASCII were found to be in it; else the
one it names for them, unless that is UTF-8, which the bytes are not in, or
a page of seven bits (ISO-2022-JP); else that of its language; else
Windows-1252. A message whose 8-bit strings are all ASCII, or which has
only Unicode strings, tells nothing either way: its HTML body is read in
the page it names for its 8-bit strings, as its strings are, unless that is
Windows-1252, a default named for a message of any language, and then in
its language's page.

UTF-16 may be named for the Unicode strings rather than for these bytes:
they are read in it where they show it, by a byte-order mark or by NULs at
the odd places of their units (little-endian) or at the even ones
(big-endian), at least four times as many as at the others and at an eighth
of the units or more, as markup in UTF-16 has, with a first unit that is an
ASCII character, as the `<` of markup is; and otherwise as
where none is named. A body of 8-bit text with a piece of UTF-16 in it (a
file's name pasted in) starts with two characters of one byte, and is read
as 8-bit text. NULs that end the bytes, padding or a terminator, count for
neither, and a byte alone past the last unit is left out. US-ASCII (20127),
Latin-1 (28591) and Windows-1252 are named for UTF-8 as often as in mail:
UTF-8 where the bytes are valid, or the charset the page declares, before
Windows-1252. A page named otherwise is believed.

The body is read from the plain text Outlook stores beside the formatted
one, or from the HTML when markup was left in the plain text, as with
`.eml`. A `.msg` whose body exists only as compressed RTF, which is rare, is
read from it, by [the RTF reader](rtf.md): its paragraphs,
lists and tables, without the pictures it draws. Rich text marks a quoted
message by indenting it, which is not read; a header block still opens one.

## winmail.dat

A message sent in Outlook's rich text reaches other mail clients as a plain
message with one attachment, `winmail.dat` (`application/ms-tnef`), that holds
the formatted body and the files it carried. Given on its own, it is read as
the message it is:

- its subject, sender, recipients and date, where it repeats them (most leave
  them to the message that carries it, and then the output opens on the body);
- its body, chosen as a `.msg`'s is: in plain text or in HTML where it holds
  one, else in compressed RTF, as most do;
- its attachments, listed with their long names and their types. A message
  attached whole is an `.eml` of its own. Past 8 messages deep, and for an
  object that is no message (a sheet embedded in the text), the file listed is
  what the stream holds.

Its 8-bit strings are decoded as a [`.msg`](#outlook-msg)'s are, its HTML body
too, with one page more to go by: the stream states its own code page
(`attOemCodepage`), for every 8-bit string it holds. That one comes first,
before those the message's properties name; where it is unknown, the system's
(0) or UTF-16, theirs count. Where the page that counts does not read the
strings, they are in the page of the message's language, as in a `.msg`, the
message's strings deciding together. A message attached whole has a stream, and
a code page, of its own.

Inside an `.eml`, it is one of the message's attachments, and
`--parse-attachments` converts it and follows it for its own, as a forwarded
message.

A stream cut short is read up to the record it is cut in, and the rest is
said not to be, except where it ends between two of its records, which
nothing tells from a whole one. Cut in a record's number or length, it says
`not read: the end of the message (it is cut short)`. Cut in a record's
value, it reads as a record whose length is damaged does, a length longer
than the bytes left, and nothing tells the two apart: it says `not read: the
rest of the message, from an attribute longer than what follows it (the
message is cut short, or the attribute's length is damaged)`, which also
covers the files after it, lost either way. A message attached whole that is
cut short says so in the message it is attached to (`not read: in Plan.eml:
…`), as any part of it not read does. One whose record opens with a level
byte no record has is read up to it, and what follows is said not to be
(`not read: what follows a damaged attribute`): nothing in it says where the
next one starts. One whose first record does not read, or whose properties,
recipients or a file are damaged within a record, is refused
(`EmailError::Msg`). A property of a type whose length the format does not
say (a server's entry id, `0x00FB`, or a type it does not define) ends what
is read of its list, the message's properties, its recipients' or a file's:
what comes before it is read, and the message's other lists and its files,
and the rest is said not to be (`not read: the message's properties from one
of type 0x00FB on (the format does not say how long a value of that type
is)`, of a file `not read: attachment plan.docx: its properties from one of
…`). In a recipient it ends the recipients read too, as nothing says where
the next starts (`not read: a recipient's properties from one of type … on,
and every recipient after it (…)`). A placeholder (`0x0001`), which holds no
value, is passed over. Its checksums are not verified, and the last may be
missing whole; one that ends a byte into it is cut short. Named properties,
and a picture's preview, are not read. A stream that holds nothing `fdoc`
reads (a read receipt's, say) is said to.

## Detection

An email is recognised by its **content**, so a message saved as `.txt`,
or with no extension, still reads as one:

- **.msg**: an OLE compound file with Outlook's message properties at its
  root. Word, Excel and PowerPoint's old binary formats share the container
  and are not mistaken for mail.
- **winmail.dat**: the four bytes it opens with.
- **.eml**: header fields from the first line, among them a sender with a
  date, subject or recipient, or a mail route (`Received:`, `Message-ID:`).
  A web page a browser saved as `.mht` opens the same way, and is read as
  [the page it is](mhtml.md#detection).

Files named `.eml` or `.msg` are read as email whatever their content, and
need only one message header to be read, but for a web archive: one named
`.eml` is read as [the page it holds](mhtml.md#detection) all the same. The
same content check applies to `fdoc convert -` on stdin.

## Errors

A file with no message headers is not an email: `EmailError::NotAnEmail`.
A compound file that is not an Outlook message, or a `.msg` or `winmail.dat`
that cannot be read, is `EmailError::Msg`. A formatted body that makes more
than one document may ([limits on what one document may
make](../reference/limits.md)) is `EmailError::TooLarge`. A message with no
body is not an error; its header and attachments are still read.
