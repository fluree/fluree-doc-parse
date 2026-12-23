# Input formats

Many sources, one [element model](../concepts/element-model.md). The format is
detected from the file extension, and a transcript, an email, an Office
97-2003 file, an OpenDocument file, an Excel binary workbook, RTF, an
Office package, an XPS document, a web page, a web archive or a media asset
from its content as well; `-` reads any of those, or a PDF, from stdin. An
XML or JSON record is read when a [reading plan](records.md#the-reading-plan)
says which of its fields are text, from a file or, with the plan, from stdin.

```bash
fdoc convert report.pdf
fdoc convert notes.md
fdoc convert statute.txt
fdoc convert page.html
fdoc convert report.docx
fdoc convert deck.pptx
fdoc convert book.xlsx
fdoc convert orders.csv
fdoc convert memo.odt
fdoc convert old-deck.ppt
fdoc convert printed.xps
fdoc convert call.vtt
fdoc convert reply.eml
fdoc convert episode.axf
fdoc convert talk.mp3                      # with a model configured
fdoc convert article.xml --reading-plan plan.json
```

## What each reader knows

|  | [PDF, XPS](pdf.md) | [DOCX](office-and-web.md#docx) | [DOC](office-and-web.md#word-97-2003-doc) | [PPTX](office-and-web.md#pptx) | [PPT](office-and-web.md#powerpoint-97-2003-ppt) | [XLSX, XLS](office-and-web.md#xlsx) | [ODT, ODS, ODP](opendocument.md) | [CSV, TSV](csv.md) | [RTF](rtf.md) | [HTML](office-and-web.md) | [Markdown](office-and-web.md) | [WebVTT, SubRip](transcripts.md) | [Email](email.md) | [Plain text](office-and-web.md#plain-text) | [AXF](media-assets.md) | [XML, JSON records](records.md) |
| --- | :--: | :--: | :--: | :--: | :--: | :--: | :--: | :--: | :--: | :--: | :--: | :--: | :--: | — | :--: | :--: |
| structure is | measured | declared | declared | declared | declared | measured from the grid | declared; sheets measured from the grid | declared, one table | declared | declared | declared | declared, turns decided | declared, thread split | lines, headings shown | by a reading plan, turns decided | by a reading plan |
| bounding boxes | ✅ | — | — | — | — | — | — | — | — | — | — | — | — | — | — | — |
| pages | ✅ | — | — | slides | slides | sheets | slides, sheets | — | — | — | — | — | — | — | — | — |
| headings | inferred | ✅ | — | ✅ | slide titles | sheet names, titled blocks | ✅ | — | ✅ | ✅ | ✅ | — | HTML bodies | by keyword | the title, section tracks | fields read as title or heading |
| tables | inferred | ✅ | ✅ | ✅ + charts | ✅ rebuilt | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | — | HTML bodies | — | — | — |
| lists | inferred | ✅ | — | ✅ | ✅ | — | ✅ | — | ✅ | ✅ | ✅ | — | ✅ | ✅ | — | — |
| forms | ✅ AcroForm | — | — | — | — | — | — | — | — | — | — | — | — | — | — | — |
| speakers and times | — | — | — | — | — | — | — | — | — | — | — | ✅ | senders and dates | — | times, changes of voice | — |
| source field | — | — | — | — | — | — | — | — | — | — | — | — | — | — | ✅ | ✅ |
| can escalate | ✅ | — | — | — | — | — | — | — | — | — | — | — | — | — | — | — |
| can fail | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | — | — | ✅ | ✅ | — | ✅ | ✅ |

The two axes that matter are **geometry** and **certainty**, and they trade
against each other. PDF is the only source with coordinates, and the only one
where structure is a guess. The others know their structure exactly and have
no idea where anything sits. See [Measured vs declared
structure](../concepts/geometry-vs-declared.md).

## Detection

By extension: `.pdf`, `.md`/`.markdown`, `.html`/`.htm`, `.docx`, `.doc`, `.pptx`, `.ppt`, `.xlsx`,
`.xls`, `.xlsb`, `.odt`/`.ods`/`.odp`, `.rtf`, `.epub`, `.mht`/`.mhtml`, `.csv`, `.tsv`, `.xps`/`.oxps`, `.vtt`, `.srt`, `.eml`, `.msg`, `winmail.dat`, and plain text, `.txt`/`.text`. A
text file that writes Markdown's markup is read as Markdown. A transcript, an email or a
[web archive](mhtml.md#detection) is also recognised by its content whatever its name, because each often arrives
renamed or untyped; see [Transcripts](transcripts.md#detection) and
[Email](email.md#detection). An audio or video recording is recognised by its
container (WAV, MP3, MP4, WebM, …), and read only by a multimodal model:
see [Audio and video](audio-video.md). An XML document whose name says nothing of
it is read as text, its tags with it: one named as nothing, or by an
extension no reader takes (`.svg`, `.rss`), that opens with an XML
declaration or with a first element of XML's (closed at its end; in a file
past 128 KiB, told by its first and last 64 KiB alone, so that one with no
declaration whose prolog or first start tag runs past 64 KiB is not taken
for XML), or one typed
`application/xml` under such a name (see [Text](office-and-web.md)); one
whose root is `html` is a web page. Its encoding is its declaration's, and
UTF-16 is told by its byte-order mark or by its first tag. An `.xml` file,
XML on stdin and a media asset whatever its name go where
[records](records.md#detection) do, an `.xml` file and a media asset typed as
XML too: an XML media type says what a file is written in, as `.xml` does,
not which reader takes it. So does `application/xhtml+xml`, which makes a
web page of neither, nor of an Office document saved as XML. A PDF-only
command given another format fails cleanly rather than producing empty
output.

A format with no reader yet is refused by name: `convert` fails on it with
`unsupported format (.key, Apple Keynote presentation): no reader for it
yet`, rather than reading it as a PDF and failing as a corrupt one. That holds
for WordPerfect's `.wpd`, Apple's
`.pages`, `.numbers` and `.key`, flat OpenDocument's `.fodt`, `.fods` and
`.fodp`, and for an OLE compound file that is no
document a reader here reads nor an Outlook message, whatever its name, on
stdin too. Word, Excel and PowerPoint 97-2003 files, and [OpenDocument](opendocument.md)
files by their `mimetype`, [EPUB](epub.md) by its `mimetype` and [RTF](rtf.md) by its opening, are recognised by their content and read. A
directory's files of these formats are listed with the rest, so a batch
counts them among its failures.

Content wins over the name. A file whose first bytes say what it is is read
as that, whatever its extension: a PDF (`%PDF-`), an image, an OLE compound
file by the stream that makes it an Outlook message or a Word, Excel or
PowerPoint 97-2003 file, a zip by the part that makes it an XPS document,
an OpenDocument file, an Excel binary workbook, an EPUB book or an Office
package, and RTF (`{\rtf`). So a PDF named `.doc` or `.csv` is read as a PDF, a
screenshot named `.doc` as an image. A PDF whose header comes a few bytes
in, within its first kilobyte (a mail gateway's or a download's prefix
before it), is read as a PDF whatever its name too, when it holds what a
PDF does past its header (the line of binary bytes writers put after it,
or the `%%EOF` marker within its last kilobyte), unless it is named as
Markdown or HTML, or reads as a web page or a table, any of which may quote
a header: a one-column list of file signatures named `.csv` is a table.
Named `.csv` or `.tsv`, the marker counts only in a file that also holds a
NUL byte, as a PDF's compressed streams do and text does not, so such a
list is still a table when it names `%%EOF` too. The extension only decides between
formats the content cannot tell apart, and the CSV reader refuses binary
content (a NUL in its first 64 KiB of text) rather than read it as a table.

A file named as a Word, Excel or PowerPoint 97-2003 one that is no compound
file is read as what it holds: a web page or comma-, semicolon- or
tab-separated text (an export named `.xls`, as many systems write one), or
an Office package or XPS document renamed. An Office document saved as one
XML file (Excel's and Word's 2003 formats, a flat Office package, a flat
OpenDocument file) is refused by name, whether it is named `.xml`, `.fodt` or
as nothing: `unsupported format (an Excel 2003 XML spreadsheet): no reader for
it yet; save it as .xlsx`. Read as XML, each of its words would come out in a
thicket of tags. Each is told by the instruction Office opens it with,
`<?mso-application progid="…"?>`, in its prolog (not one a comment there
cites), else by its root element: Excel's `Workbook`, Word's
`wordDocument`, a flat Office package's `package` and a flat OpenDocument
file's `document`, in that case, each in the namespace the root declares for
it (`urn:schemas-microsoft-com:office:spreadsheet`,
`http://schemas.microsoft.com/office/word/2003/wordml`,
`http://schemas.microsoft.com/office/2006/xmlPackage`,
`urn:oasis:names:tc:opendocument:xmlns:office:1.0`), whatever its
prefix, its start tag read to its `>` (within 64 KiB, as Word declares
many namespaces on it). What a document holds below its root says nothing,
and a web page is none, whatever its head names: the page Word saves holds
its settings in a `<w:WordDocument>`, and is read as a page. An Office
package, an XPS document, a web page or delimited text is recognised on stdin
too, and in a file named with no extension. Any other file named as a
format a reader takes goes to that reader, which says what is wrong with it:
never to the PDF reader, whose `parse: Invalid` would read as a corrupt
PDF.

A media asset is recognised by its content, its root element `AXFRoot`:
whatever its name with `--reading-plan`; without one, only in a file sent
to the PDF reader (named `.axf` or `.pdf`, named as no format a reader
takes, or standard input) that the reader refuses as no PDF. Named as a
format another reader takes (`.html`, `.txt`, `.md`, `.csv`, …), it goes
to that reader, as it did before records were. `.axf` is what a
directory is scanned for, plan or not. An `.xml` or `.json` file is read as a record only with
`--reading-plan`: those extensions name data of every kind, and only a
plan says which fields of it are text. A file whose signature names its
format (a PDF, a DOCX, …) is read as that format whatever its name, plan
or not. Without a plan, every input `convert` read before records is read
as it was, with the same output and exit code: a web page or delimited
text named `.xml` or `.json` is read as one, and a file sent to the PDF
reader is given to it first. Only what that reader refuses as no PDF is
looked at as a record (an asset is read, a record is an error); a PDF it
refuses past one of its limits is refused as before, with the flag that
raises the limit (`--max-pages`, `--max-memory`). What changed is
listed in [`convert`'s inputs](../cli/convert.md#inputs): a directory
scan lists `.axf` files, an e-mail's media asset is read, and a note
counts a directory's `.xml` and `.json` files left out. See
[Records](records.md#detection).

This detection is a library's, `fluree-doc-read` (`fluree_doc_read::detect`,
and `fluree_doc_read::route` for records), which `fdoc` calls for every
input: a program reading files with the crates
sends each to the reader `fdoc` does. It also takes a declared media type (an
upload's `Content-Type`) where the caller has no name, read as an extension
is; see [Read a non-PDF source](../getting-started/rust-library.md#read-a-non-pdf-source).

## Pages

- **PDF, XPS** — real pages, 0-based. An [XPS](xps.md) document is read by
  the PDF pipeline, with its geometry.
- **PPTX, PPT, ODP** — slides are pages, so `page` is the slide index.
- **XLSX, XLS, ODS** — sheets are pages, so `page` is the sheet's index in the workbook.
- **DOCX, DOC, ODT, HTML, MHTML, EPUB, Markdown, CSV**, plain text — no pagination; `page` is `0` throughout. A DOCX
  has page breaks only once something lays it out, and that something is not
  this.
- **Transcripts** — no pagination either. A turn is placed in time instead,
  by its `start_ms` and `end_ms`.
- **Email** — no pagination. A message is placed by its sender and date,
  in its `message` header.
- **Media assets** — no pagination. A turn and a section are placed in
  time, by `start_ms` and `end_ms`, and every element by the track or field
  it was read from, in its `source_path` and `source_field`; a turn and a
  section by the segments of its track, in its `track_span`.
- **Records** — no pagination. An element is placed by the field it was
  read from, in its `source_path` and `source_field`, and by the
  occurrence of the group the field is in, in its `group`.
