# MHTML web archives

```bash
fdoc convert saved-page.mht -f doco
```

An `.mht` or `.mhtml` file is a web page saved whole, with what it draws, in
one file: a browser's "Webpage, Single File", Word's and Excel's "Single File
Web Page". It is written as an e-mail is (RFC 2557): header fields, then a
`multipart/related` body whose root part is the page's HTML and whose other
parts are the images, style sheets and frames it names. The page is read by
the [HTML reader](office-and-web.md#html) as any saved page is: headings,
lists, tables and links come out as they do from its `.html`, and there is
no geometry. The [pictures](#pictures) it draws, which the archive holds
where a saved `.html` leaves them beside it, are read too. Provenance is
`mhtml`, the evidence the HTML reader's.

- **The page** is the part the body's `start` names (by its `Content-ID`,
  with its angle brackets or without) where that part is HTML, else the
  first HTML part no other part sets in a frame (one it shows itself aside,
  which may frame the site again), also where it is set in a multipart of its
  own beside its text, as WizMime and Internet Explorer 8 may set it. A root
  whose type is not said (no `Content-Type`, or `application/octet-stream`)
  is the page where it opens as one does (a doctype, `<html>`). A page in
  XHTML (`application/xhtml+xml`) is read as XML means it, as an
  [`.xhtml` page](office-and-web.md#html) is.
- **A frameset** shows other pages and holds none of its own: the pages its
  frames show are read in its place, in the order it sets them (by
  `Content-Location`, or `cid:` and `Content-ID`), a frame that is a frameset
  in turn as its own frames. Excel saves a workbook so, a sheet a frame. One
  none of whose frames the archive holds is read as the page it is. A frame
  that shows no HTML (a text file, an image) is not read, and is said.
- **The pages a page read links to** (`<a>`, an image map's `<area>`), where
  the archive holds them, are read too, each once, after the page, and after
  all the frames a frameset shows: a table of contents' chapters, the page a
  sheet links to. A browser saves no page for a link to it, so one that is
  held was put there to be read. A sheet's link to another leaves the sheets
  in the tabs' order.
- **Navigation**: a frame that shows no text outside its links, one of which
  opens a page the archive holds in another frame (by its `target`, or the
  page's `<base target>`), is the frameset's navigation, as Excel's sheet
  tabs and a site's menu are. The pages it opens in other frames are read in
  its place (each sheet of the workbook), and its links are not in the
  output. A frame that shows text of its own (a menu with an address, an
  essay with a note's link) is read as a page, as is any page that navigation
  opens.
- **Addresses**: a frame's, a link's or an image's source names a part by the
  address its `Content-Location` gives, whichever of the ways to write one
  address each uses (`%20` or a space, a host's case, `./`, a Windows path,
  quotes or angle brackets around it, an encoded word). One that is relative,
  or a page that gives none, is from the `Content-Base` or the
  `Content-Location` of the multipart or the file that holds it.
- **Frames set in a page** (`<iframe>`) are for the most part advertising and
  widgets, and are left out, as they are from a saved `.html`, but for one
  that a page read links to as well.
- **What is not read is said**, on stderr and to a library caller in
  `Reading::left_out`. Of a page: `not read: the pages in its frames`. Of a
  frameset, and of a page that shows no text (one whose `<frameset>` is set
  in its body, where a browser takes none), each HTML part that nothing read
  shows or links to, by its address (`not read: page
  file:///C:/Book1_files/sheet004.htm`): a workbook's hidden sheet, a
  presentation's slides, which a script opens, an `<iframe>`'s page; and each
  other part a frame shows: the first 20 and how many more, each named by the
  first 100 characters of its address.
- **The other HTML parts of a page with text**, which no frame names and no
  link opens, are not read and not said: Word saves a document's page header
  and footer so (`header.htm`), drawn in through the page's style sheet.
- **The message's own header** (who saved the page, when, from which
  address) is no text of the page, and is not in the output.
- **Encoding**: a part is decoded by the charset its header declares, else as
  a web page is. `x-user-defined`, which Internet Explorer writes of a page
  whose charset it did not know, declares none, as browsers take it; in the
  page's own `<meta>`, it is read as Windows-1252, as browsers read it there.
- **Metadata**: the page's `<title>` and `<meta name="author">`. Where it has
  no title, the archive's `Subject` is, as browsers repeat the title there.
  The archive's date is when the page was saved, and is left out.

## Pictures

**Output change:** an image a page read draws (`<img src>`, an SVG `<image>`
by its `href` or `xlink:href`) is a `doco:Figure` where the HTML reader reads
it: after the paragraph, list item or table holding it, as an
[EPUB's](epub.md#pictures) images are. Before, an archive's images were left
out. Its text is its alternative text (`alt`), on one line; its id is
`figure-0-<n>`, `n` counted through the archive from 1, past any id a page
names itself. Its image is read by the rules a
[DOCX picture](office-and-web.md#docx)'s is: OCR (mode `ocr`, `--ocr-words`
`<stem>_m<n>.json`), a reading supplied (`--tier-results`), or the configured
model, the text placed after the figure; `fdoc dev render-routed` writes
`<stem>_m<n>.png`; one nothing read is listed in
[`doc:unreadImages`](../formats/doco.md#images-nothing-read), and counted in
the note on stderr. An archive with images does not convert as it did, in
mode `deterministic` either: each is a figure in every format, the elements
after it numbered one further.

- **A source names a part of the archive**, as a frame's does:
  - by its `Content-Location`: the source made absolute from the page's
    first `<base href>` (itself taken from where the page was saved, if
    relative) where it has one, and from that alone, as a browser does; else
    from the page's own `Content-Location`, else as it is written, for an
    archive whose parts have relative addresses: these are looked up past a
    `<base>` too, where it leads to the page's own directory, or where the
    page does not say where that is. The query counts, and a fragment only
    between parts that differ by theirs;
  - by `cid:` and its `Content-ID`, as it is written or with its `%XX`
    decoded.

  Of two parts that say the same, the first is meant. A part whose address is
  written as the page's is comes first; else the first whose address means
  the same: a character written `%XX` or as itself (but for those that
  separate an address's parts, `%2F`), the scheme, the host and a Windows
  drive in either case, `.` and `..`, and a Windows path as Word and Internet
  Explorer write it (`file://C:\Docs\x.png` for `file:///C:/Docs/x.png`).
  The case of a path counts. An address folded over two lines of its header
  is read with the space of the fold, else without it.
- **Nothing outside the archive is read.** A source that names no part of it
  (a URL it does not hold, `file:`, a file beside the archive) is a figure
  whose image is not in the file (`Missing`), never fetched or opened.
- An image whose source holds its bytes (`data:`), one with no source, and
  one the page hides (`hidden`, `display:none`, in a `<nav>`, …) are no
  figure. So are those of a page that is not read: one set in an
  `<iframe>`, a frameset's navigation.
- A page read from a frame draws its own images, each found from that page's
  address: two sheets that each draw `image001.png` draw two images.
- What an image is, is told from its bytes, not from the `Content-Type` its
  part declares.
- A part drawn several times, by its address or its `Content-ID`, is read
  once, its text after each figure that draws it. `part` is its
  `Content-Location`, or its `cid:` URL where it has none, or where that is
  an earlier part's. Each figure, its listing and its source are spent from
  the archive's budget as its other elements are; its bytes are not, so a
  picture nobody reads never costs the page its text. At most 256 pictures
  are read, of 64 MiB each ([limits](../reference/limits.md)).

## Detection

An archive opens as a [message](email.md#detection) does, and an HTML message
with its images is a `multipart/related` too. An archive is told, whatever
its name, by holding none of the fields a message has and no archive does (a
recipient, a `Sender`, a `Reply-To`, a `Message-ID`, a route such as
`Received`, a newsgroup, or the `X-Unsent` of a draft), and then by one of two
things:

- What saved it signs it: `From: <Saved by Blink>`, `From: "Saved by Windows
  Internet Explorer 8"`, WizMime's name, or a `Snapshot-Content-Location`.
- No one sent it (its sender, if it has one, is no address), its page says
  where it was saved from (`Content-Location`, its own or of what holds it),
  and no file is attached to it,
  as one is to a message's draft.

A message saved as `.mht` is read as the message it is. So is an archive
written with a message's fields or shape: a wiki's "Export to Word", which
gives it a `Message-ID`, or one whose body is a `multipart/mixed` or a
`multipart/alternative`. Its text is read either way, with a message's header
before it. A plain HTML page or delimited text named `.mht` is read as the
page or the table it is.

A byte-order mark or blank lines before the first field are passed over. An
archive whose lines end in a carriage return alone is not read.

An archive with no HTML part is refused (`not a web archive: no HTML part`).
One whose page holds no text, as one cut short of its page's body does,
converts to nothing, and `fdoc` says so on stderr.
Its pages are read within one [budget](../reference/limits.md), the
archive's, each decoded as its turn comes.
