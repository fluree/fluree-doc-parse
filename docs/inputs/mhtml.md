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
lists, tables and links come out as they do from its `.html`, there is no
geometry and nothing to escalate. Provenance is `mhtml`, the evidence the
HTML reader's.

- **The page** is the part the body's `start` names (by its `Content-ID`,
  with its angle brackets or without) where that part is HTML, else the
  first HTML part no other part sets in a frame, also where it is set in a
  multipart of its own beside its text, as WizMime and Internet Explorer 8
  may set it. A page in XHTML (`application/xhtml+xml`) is read as XML
  means it, as an [`.xhtml` page](office-and-web.md#html) is.
- **A frameset** shows other pages and holds none of its own: the pages its
  frames show are read in its place, in the order it sets them (by
  `Content-Location`, or `cid:` and `Content-ID`), a frame that is a frameset
  in turn as its own frames. Excel saves a workbook so, a sheet a frame. A
  frame whose links open pages the archive holds in another frame is the
  frameset's navigation, as Excel's sheet tabs and a site's menu are: the
  pages it opens are read in its place (each sheet of the workbook), each as
  the page of the frame its link targets, and its links are not. A page whose
  links open no page the archive holds (a browser saves the pages shown, not
  the others a menu names) is read as a page. A page so opened is read as a
  page whatever it links to, never taken for navigation in turn: a news page
  linking to a sub-menu keeps its text. The pages it opens that nothing else
  does, in its own frame (a sheet's link to the next, a table of contents'
  chapters) or in another (the sub-menu, and the articles that opens), are
  read once the rest is, as pages too: a menu so read gives the text of its
  links, and no page it opens is lost. A page a frameset sets in a frame is
  not opened so: an article's link back to its section's menu leaves the
  menu navigation. A frameset none of whose frames the archive holds is read
  as the page it is.
- **Frames set in a page** (`<iframe>`) are for the most part advertising and
  widgets, and are left out, as they are from a saved `.html`. `fdoc` says so
  on stderr (`not read: the pages in its frames`), and a library caller finds
  it in `Reading::left_out`.
- **Other HTML parts**, which no frame names, are not read and not said:
  Word saves a document's page header and footer so (`header.htm`), drawn in
  through the page's style sheet.
- **Images** are not read, by OCR or otherwise, nor listed: an `<img>` leaves
  nothing in the output, as on a web page. The message's own header (who saved the page, when, from which
  address) is no text of the page, and is not in the output.
- **Encoding**: a part is decoded by the charset its header declares, else as
  a web page is. `x-user-defined`, which Internet Explorer writes of a page
  whose charset it did not know, declares none, as browsers take it; in the
  page's own `<meta>`, it is read as Windows-1252, as browsers read it there.
- **Metadata**: the page's `<title>` and `<meta name="author">`. Where it has
  no title, the archive's `Subject` is, as browsers repeat the title there.
  The archive's date is when the page was saved, and is left out.

## Detection

An archive opens as a [message](email.md#detection) does, and an HTML message
with its images is a `multipart/related` too. An archive is told, whatever
its name, by having been sent to no one (no recipient and no mail route), and
then by one of two things:

- What saved it signs it: `From: <Saved by Blink>`, `From: "Saved by Windows
  Internet Explorer 8"`, WizMime's name, or a `Snapshot-Content-Location`.
- No one sent it (its sender, if it has one, is no address), its page says
  where it was saved from (`Content-Location`), and no file is attached to it,
  as one is to a message's draft.

A message saved as `.mht` is read as the message it is.

An archive with no HTML part is refused (`not a web archive: no HTML part`).
One whose page holds no text, as one cut short of its page's body does,
converts to nothing, and `fdoc` says so on stderr.
Its pages are read within one [budget](../reference/limits.md), the
archive's, each decoded as its turn comes.
