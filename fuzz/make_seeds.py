# /// script
# requires-python = ">=3.10"
# dependencies = ["pypdf>=5", "pillow>=10"]
# ///
"""Write the seed corpora of the fuzz targets under fuzz/seeds/<target>/.

Small, valid files of every format a target reads, each with the features
its reader knows (tables, merged cells, lists, notes, comments, pictures,
attachments), so a fuzzer starts from inputs that reach deep into a reader
rather than from bytes its first check refuses.

Flat OpenDocument sources are written by hand and converted by LibreOffice
(`soffice`, or set SOFFICE) to the office formats; XPS, RTF, CSV, e-mail,
Outlook messages, web pages, Markdown, plain text, an EPUB, web archives, and a Word and an Excel file of
merged cells are written here directly; Pillow writes the images; pypdf
adds notes and an embedded file to a PDF. Run from the repository root:

    uv run fuzz/make_seeds.py [--extra DIR ...] [--local-extra DIR ...] [--local fuzz/corpus]

Generated files of at most `--max-size` bytes (64 KiB) are seeds, kept in
the repository; larger ones go to the local corpus under `--local`, if
given. `--extra DIR` adds the files directly in DIR (hostile inputs kept
elsewhere) to the target their extension names: as seeds those of at most
`--max-extra` bytes (8 KiB), to the local corpus the rest. `--local-extra
DIR` adds them to the local corpus only.
"""

from __future__ import annotations

import argparse
import base64
import email.message
import email.policy
import io
import os
import shutil
import struct
import subprocess
import tempfile
import zipfile
import zlib
from pathlib import Path

SEEDS = Path(__file__).resolve().parent / "seeds"
SOFFICE = os.environ.get("SOFFICE", "soffice")
# RTF control words start with one; kept out of the literals that hold them.
BACKSLASH = chr(92)

# The detect target's first byte picks the name (fuzz_targets/detect.rs).
DETECT_NAMES = [
    "f", "f.pdf", "f.csv", "f.tsv", "f.txt", "f.xls", "f.xlsx", "f.xlsb", "f.doc", "f.docx",
    "f.ppt", "f.pptx", "f.odt", "f.ods", "f.odp", "f.rtf", "f.xps", "f.oxps", "f.eml", "f.msg",
    "f.vtt", "f.srt", "f.html", "f.md", "f.png", "f.jpg", "f.tif", "f.pages", "f.key",
    "f.numbers", "f.mht", "f.PDF", "f.xml", "f.json", "f.axf", "f.epub", "f.gif", "f.bmp",
    "f.webp", "-",
]

# The target each extension's files seed.
TARGET_OF = {
    ".csv": "csv", ".tsv": "csv", ".xls": "xls", ".xlsb": "xlsb", ".doc": "doc", ".ppt": "ppt",
    ".odt": "odf", ".ods": "odf", ".odp": "odf", ".rtf": "rtf", ".xps": "xps", ".oxps": "xps",
    ".docx": "docx", ".xlsx": "xlsx", ".pptx": "pptx", ".pdf": "pdf", ".eml": "email",
    ".msg": "email", ".html": "html", ".htm": "html", ".md": "markdown", ".txt": "text", ".png": "image",
    ".jpg": "image", ".jpeg": "image", ".tif": "image", ".tiff": "image", ".gif": "image",
    ".bmp": "image", ".webp": "image", ".epub": "epub",
    ".mht": "mhtml",
    ".xml": "record", ".json": "record", ".axf": "record",
}


def png(width: int = 4, height: int = 3) -> bytes:
    """A small RGB PNG."""

    def chunk(kind: bytes, data: bytes) -> bytes:
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
        )

    raw = b"".join(
        b"\0" + b"".join(bytes((x * 60 % 256, y * 80 % 256, 128)) for x in range(width))
        for y in range(height)
    )
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


# --- OpenDocument sources, converted by LibreOffice -----------------------

FODT = """<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
 xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
 xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
 xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
 xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
 xmlns:xlink="http://www.w3.org/1999/xlink"
 xmlns:dc="http://purl.org/dc/elements/1.1/"
 xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0"
 xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
 xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"
 office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.text">
 <office:meta><dc:title>Seed report</dc:title><dc:creator>Ada Park</dc:creator></office:meta>
 <office:master-styles><style:master-page style:name="Standard">
  <style:header><text:p>Running header</text:p></style:header>
  <style:footer><text:p>Page footer</text:p></style:footer>
 </style:master-page></office:master-styles>
 <office:body><office:text>
  <text:h text:outline-level="1">Quarterly report</text:h>
  <text:p>First paragraph with a note<text:note text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p>A footnote.</text:p></text:note-body></text:note> and an endnote<text:note text:note-class="endnote"><text:note-citation>i</text:note-citation><text:note-body><text:p>An endnote.</text:p></text:note-body></text:note>.</text:p>
  <text:p><office:annotation><dc:creator>Kai Moreno</dc:creator><dc:date>2026-07-16T08:42:00</dc:date><text:p>Check this figure.</text:p></office:annotation>Commented text <text:a xlink:href="https://example.com/">with a link</text:a>, émoji ✓ and RTL שלום.</text:p>
  <text:h text:outline-level="2">Items</text:h>
  <text:list><text:list-item><text:p>One</text:p></text:list-item><text:list-item><text:p>Two</text:p>
   <text:list><text:list-item><text:p>Two point one</text:p></text:list-item></text:list></text:list-item></text:list>
  <table:table table:name="T1"><table:table-column table:number-columns-repeated="3"/>
   <table:table-row><table:table-cell><text:p>Region</text:p></table:table-cell><table:table-cell><text:p>Q1</text:p></table:table-cell><table:table-cell><text:p>Q2</text:p></table:table-cell></table:table-row>
   <table:table-row><table:table-cell table:number-columns-spanned="2"><text:p>North (merged)</text:p></table:table-cell><table:covered-table-cell/><table:table-cell><text:p>12</text:p></table:table-cell></table:table-row>
   <table:table-row><table:table-cell><text:p>South</text:p></table:table-cell><table:table-cell><text:p>3.5</text:p></table:table-cell><table:table-cell><text:p>-4</text:p></table:table-cell></table:table-row>
  </table:table>
  <text:p><draw:frame svg:width="2cm" svg:height="1.5cm" draw:name="pic"><draw:image><office:binary-data>{png}</office:binary-data></draw:image><svg:desc>A small picture</svg:desc></draw:frame></text:p>
  <text:p>Last paragraph.</text:p>
 </office:text></office:body>
</office:document>
"""

FODS = """<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
 xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
 xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
 xmlns:dc="http://purl.org/dc/elements/1.1/"
 xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
 xmlns:number="urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0"
 xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2"
 office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.spreadsheet">
 <office:meta><dc:title>Seed workbook</dc:title></office:meta>
 <office:automatic-styles>
  <number:date-style style:name="D1"><number:year number:style="long"/><number:text>-</number:text><number:month number:style="long"/><number:text>-</number:text><number:day number:style="long"/></number:date-style>
  <number:percentage-style style:name="P1"><number:number number:decimal-places="1" number:min-integer-digits="1"/><number:text>%</number:text></number:percentage-style>
  <style:style style:name="cd" style:family="table-cell" style:data-style-name="D1"/>
  <style:style style:name="cp" style:family="table-cell" style:data-style-name="P1"/>
 </office:automatic-styles>
 <office:body><office:spreadsheet>
  <table:table table:name="Sales">
   <table:table-row><table:table-cell office:value-type="string"><text:p>Region</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Date</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Amount</text:p></table:table-cell><table:table-cell office:value-type="string"><text:p>Share</text:p></table:table-cell></table:table-row>
   <table:table-row><table:table-cell office:value-type="string"><text:p>North</text:p></table:table-cell><table:table-cell table:style-name="cd" office:value-type="date" office:date-value="2026-07-16"><text:p>2026-07-16</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="1234.5"><text:p>1234.5</text:p></table:table-cell><table:table-cell table:style-name="cp" office:value-type="percentage" office:value="0.125"><text:p>12.5%</text:p></table:table-cell></table:table-row>
   <table:table-row><table:table-cell table:number-columns-spanned="2" office:value-type="string"><text:p>South (merged)</text:p></table:table-cell><table:covered-table-cell/><table:table-cell table:formula="of:=[.C2]*2" office:value-type="float" office:value="2469"><text:p>2469</text:p></table:table-cell><table:table-cell office:value-type="boolean" office:boolean-value="true"><text:p>TRUE</text:p></table:table-cell></table:table-row>
   <table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="3" office:value-type="string"><text:p>rep</text:p></table:table-cell></table:table-row>
  </table:table>
  <table:table table:name="Notes &amp; more">
   <table:table-row><table:table-cell office:value-type="string"><text:p>Second sheet ✓</text:p></table:table-cell></table:table-row>
  </table:table>
 </office:spreadsheet></office:body>
</office:document>
"""

FODP = """<?xml version="1.0" encoding="UTF-8"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
 xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
 xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"
 xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0"
 xmlns:presentation="urn:oasis:names:tc:opendocument:xmlns:presentation:1.0"
 xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"
 xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0"
 xmlns:dc="http://purl.org/dc/elements/1.1/"
 office:version="1.3" office:mimetype="application/vnd.oasis.opendocument.presentation">
 <office:meta><dc:title>Seed deck</dc:title></office:meta>
 <office:master-styles><style:master-page style:name="Default"/></office:master-styles>
 <office:body><office:presentation>
  <draw:page draw:name="Intro" draw:master-page-name="Default">
   <draw:frame presentation:class="title" svg:x="1cm" svg:y="1cm" svg:width="20cm" svg:height="3cm"><draw:text-box><text:p>Seed deck title</text:p></draw:text-box></draw:frame>
   <draw:frame presentation:class="outline" svg:x="1cm" svg:y="5cm" svg:width="20cm" svg:height="8cm"><draw:text-box>
    <text:list><text:list-item><text:p>First bullet</text:p></text:list-item><text:list-item><text:p>Second bullet</text:p><text:list><text:list-item><text:p>Nested</text:p></text:list-item></text:list></text:list-item></text:list>
   </draw:text-box></draw:frame>
   <presentation:notes><draw:frame presentation:class="notes" svg:x="1cm" svg:y="14cm" svg:width="18cm" svg:height="10cm"><draw:text-box><text:p>Speaker notes.</text:p></draw:text-box></draw:frame></presentation:notes>
  </draw:page>
  <draw:page draw:name="Table" draw:master-page-name="Default">
   <draw:frame svg:x="1cm" svg:y="2cm" svg:width="15cm" svg:height="4cm"><table:table>
    <table:table-column table:number-columns-repeated="2"/>
    <table:table-row><table:table-cell><text:p>Name</text:p></table:table-cell><table:table-cell><text:p>Value</text:p></table:table-cell></table:table-row>
    <table:table-row><table:table-cell><text:p>Alpha</text:p></table:table-cell><table:table-cell><text:p>42</text:p></table:table-cell></table:table-row>
   </table:table></draw:frame>
   <draw:frame svg:x="17cm" svg:y="2cm" svg:width="3cm" svg:height="2cm"><draw:image><office:binary-data>{png}</office:binary-data></draw:image><svg:title>Logo</svg:title></draw:frame>
  </draw:page>
 </office:presentation></office:body>
</office:document>
"""


def soffice(src: Path, fmt: str, out: Path) -> Path | None:
    """Convert `src` to `fmt` with LibreOffice; the file, or None where it failed."""
    with tempfile.TemporaryDirectory(dir=out) as profile:
        r = subprocess.run(
            [
                SOFFICE,
                f"-env:UserInstallation=file://{profile}",
                "--headless",
                "--convert-to",
                fmt,
                "--outdir",
                str(out),
                str(src),
            ],
            capture_output=True,
            timeout=180,
        )
    produced = out / (src.stem + "." + fmt.split(":")[0])
    if r.returncode != 0 or not produced.exists():
        print(f"  soffice {src.name} -> {fmt} failed: {r.stderr.decode(errors='replace')[:200]}")
        return None
    return produced


def office(work: Path) -> dict[str, list[tuple[str, bytes]]]:
    """The office formats LibreOffice writes from the flat sources."""
    import base64

    picture = base64.b64encode(png(8, 6)).decode()
    sources = {
        "seed_text.fodt": (FODT, ["odt", "docx", "doc", "rtf", "pdf"]),
        "seed_sheet.fods": (FODS, ["ods", "xlsx", "xls", "pdf", "csv"]),
        "seed_deck.fodp": (FODP, ["odp", "pptx", "ppt", "pdf"]),
    }
    out: dict[str, list[tuple[str, bytes]]] = {}
    for name, (xml, formats) in sources.items():
        src = work / name
        src.write_text(xml.replace("{png}", picture), encoding="utf-8")
        for fmt in formats:
            f = soffice(src, fmt, work)
            if f is None:
                continue
            target = TARGET_OF["." + fmt]
            out.setdefault(target, []).append((f.name, f.read_bytes()))
    return out


# --- Formats written here -------------------------------------------------

def zipped(parts: list[tuple[str, bytes]], stored_first: bool = False) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for i, (name, data) in enumerate(parts):
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = (
                zipfile.ZIP_STORED if stored_first and i == 0 else zipfile.ZIP_DEFLATED
            )
            z.writestr(info, data)
    return buf.getvalue()


def xps() -> list[tuple[str, bytes]]:
    rels = (
        b'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        b'<Relationship Id="r1" Type="http://schemas.microsoft.com/xps/2005/06/fixedrepresentation" Target="/FixedDocSeq.fdseq"/>'
        b'<Relationship Id="r2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="/docProps/core.xml"/>'
        b"</Relationships>"
    )
    core = (
        b'<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" '
        b'xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Seed XPS</dc:title><dc:creator>Ada Park</dc:creator></cp:coreProperties>'
    )
    types = (
        b'<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        b'<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        b'<Default Extension="png" ContentType="image/png"/>'
        b'<Default Extension="fpage" ContentType="application/vnd.ms-package.xps-fixedpage+xml"/>'
        b"</Types>"
    )
    seq = b'<FixedDocumentSequence xmlns="http://schemas.microsoft.com/xps/2005/06"><DocumentReference Source="/Documents/1/Doc.fdoc"/></FixedDocumentSequence>'
    doc = (
        b'<FixedDocument xmlns="http://schemas.microsoft.com/xps/2005/06">'
        b'<PageContent Source="/Documents/1/Pages/1.fpage"/><PageContent Source="/Documents/1/Pages/2.fpage"/></FixedDocument>'
    )
    page1 = (
        '<FixedPage xmlns="http://schemas.microsoft.com/xps/2005/06" Width="816" Height="1056" xml:lang="en-US">'
        '<Canvas RenderTransform="1,0,0,1,48,48">'
        '<Glyphs OriginX="0" OriginY="20" FontRenderingEmSize="24" FontUri="/Resources/f.odttf" UnicodeString="Seed heading" Fill="#ff000000"/>'
        '<Glyphs OriginX="0" OriginY="60" FontRenderingEmSize="11" FontUri="/Resources/f.odttf" UnicodeString="A paragraph of body text on the first page." Indices=";;;;,50"/>'
        '<Glyphs OriginX="0" OriginY="76" FontRenderingEmSize="11" FontUri="/Resources/f.odttf" UnicodeString="{}{}Escaped braces and ✓ marks."/>'
        '<Path Data="M 0,100 L 400,100" Stroke="#ff000000" StrokeThickness="1"/>'
        '<Glyphs OriginX="0" OriginY="120" FontRenderingEmSize="11" UnicodeString="Name"/>'
        '<Glyphs OriginX="200" OriginY="120" FontRenderingEmSize="11" UnicodeString="Value"/>'
        '<Glyphs OriginX="0" OriginY="140" FontRenderingEmSize="11" UnicodeString="Alpha"/>'
        '<Glyphs OriginX="200" OriginY="140" FontRenderingEmSize="11" UnicodeString="42"/>'
        '<Glyphs OriginX="0" OriginY="160" FontRenderingEmSize="11" BidiLevel="1" UnicodeString="שלום"/>'
        # A picture beside the text, which no crop of the page is cut from:
        # a figure, its image read whole.
        '<Path AutomationProperties.Name="Seed logo" Data="M 0,200 L 120,200 L 120,290 L 0,290 Z">'
        '<Path.Fill><ImageBrush ImageSource="/Resources/img.png" Viewbox="0,0,8,6" ViewboxUnits="Absolute" '
        'Viewport="0,200,120,90" ViewportUnits="Absolute"/></Path.Fill></Path>'
        "</Canvas></FixedPage>"
    ).encode()
    page2 = (
        b'<FixedPage xmlns="http://schemas.microsoft.com/xps/2005/06" Width="816" Height="1056">'
        b'<Path Data="M 48,48 L 448,48 L 448,348 L 48,348 Z"><Path.Fill><ImageBrush ImageSource="/Resources/img.png" '
        b'Viewbox="0,0,8,6" ViewboxUnits="Absolute" Viewport="48,48,400,300" ViewportUnits="Absolute"/></Path.Fill></Path>'
        b"</FixedPage>"
    )
    parts = [
        ("[Content_Types].xml", types),
        ("_rels/.rels", rels),
        ("docProps/core.xml", core),
        ("FixedDocSeq.fdseq", seq),
        ("Documents/1/Doc.fdoc", doc),
        ("Documents/1/Pages/1.fpage", page1),
        ("Documents/1/Pages/2.fpage", page2),
        ("Resources/img.png", png(8, 6)),
    ]
    return [("seed.xps", zipped(parts))]


def epub() -> list[tuple[str, bytes]]:
    """A book of two chapters read in the spine's order, not the manifest's,
    one under an escaped name, a page the spine skips (`linear="no"`), a
    cover that is no page, and the package's title, creators and dates.
    Its pages draw a picture twice, by a source relative to the page and
    one from the package's root, and name images it does not hold: one
    past its root, one on the web."""
    container = (
        '<?xml version="1.0"?><container version="1.0" '
        'xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
        '<rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>'
        "</rootfiles></container>"
    )
    opf = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">'
        '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
        '<dc:identifier id="id">urn:uuid:00000000-0000-4000-8000-000000000000</dc:identifier>'
        "<dc:title>Seed Book</dc:title><dc:creator>Ada Park</dc:creator>"
        "<dc:date>2026-07-17</dc:date>"
        '<meta property="dcterms:modified">2026-12-01T10:00:00Z</meta></metadata>'
        "<manifest>"
        '<item id="two" href="text/chapter%20two.xhtml" media-type="application/xhtml+xml"/>'
        '<item id="one" href="text/one.xhtml" media-type="application/xhtml+xml"/>'
        '<item id="note" href="text/note.xhtml" media-type="application/xhtml+xml"/>'
        '<item id="cover" href="images/cover.svg" media-type="image/svg+xml"/>'
        "</manifest>"
        '<spine><itemref idref="cover"/><itemref idref="one"/>'
        '<itemref idref="note" linear="no"/><itemref idref="two"/></spine></package>'
    )
    page = (
        '<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml">'
        "<head><title>{0}</title></head><body>{1}</body></html>"
    )
    one = page.format(
        "One",
        "<h1>Chapter One</h1><p>The pilot starts in <em>May</em>.</p>"
        "<ul><li>sign the order</li><li>book the kickoff</li></ul>"
        '<p>The site <img src="../images/site%20plan.png" alt="Site plan"/></p>'
        '<p><img src="../../../etc/passwd"/><img src="https://example.org/a.png"/></p>',
    )
    two = page.format(
        "Two",
        "<h1>Chapter Two</h1><p>It runs to June.</p><table><tr><th>Region</th>"
        "<th>Amount</th></tr><tr><td>North</td><td>12</td></tr></table>"
        '<div><img src="/OEBPS/images/site plan.png"/></div>',
    )
    parts = [
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", container.encode()),
        ("OEBPS/content.opf", opf.encode()),
        ("OEBPS/text/one.xhtml", one.encode()),
        ("OEBPS/text/chapter two.xhtml", two.encode()),
        ("OEBPS/text/note.xhtml", page.format("Note", "<p>A footnote page.</p>").encode()),
        ("OEBPS/images/cover.svg", b'<svg xmlns="http://www.w3.org/2000/svg"/>'),
        ("OEBPS/images/site plan.png", png(8, 6)),
    ]
    return [("seed.epub", zipped(parts, stored_first=True))]


def mhtml() -> list[tuple[str, bytes]]:
    """A page as Chrome saves one, its image drawn twice (by its address and
    by its id), one it does not hold, and a frame; and a workbook as Excel
    saves one, a frameset whose sheets are its frames, one drawing a picture
    beside it whose declared type is not its own."""

    def archive(head: list[str], parts: list[tuple[list[str], str]]) -> bytes:
        lines = [*head, "MIME-Version: 1.0",
                 'Content-Type: multipart/related; type="text/html"; boundary="----B"', "", ""]
        for header, body in parts:
            lines += ["------B", *header, "", body]
        return "\r\n".join([*lines, "------B--", ""]).encode()

    page = [
        (["Content-Type: text/html", "Content-ID: <frame-A@mhtml.blink>",
          "Content-Transfer-Encoding: quoted-printable", "Content-Location: https://example.com/rates"],
         "<!DOCTYPE html><html><head><title>Rates</title></head><body><h1>Caf=C3=A9 rates</h1>"
         '<p>Opens <a href=3D"https://example.com/m=\r\nay">in May</a>.</p><ul><li>One<li>Two</ul>'
         '<img alt=3D"Logo" src=3D"https://example.com/x.png"><img src=3D"cid:x@mhtml.blink">'
         '<img src=3D"/gone.png"><iframe src=3D"cid:frame-B@mhtml.blink">'
         "</iframe></body></html>"),
        (["Content-Type: image/png", "Content-Transfer-Encoding: base64",
          "Content-ID: <x@mhtml.blink>", "Content-Location: https://example.com/x.png"], base64.b64encode(png()).decode()),
        (["Content-Type: text/html", "Content-ID: <frame-B@mhtml.blink>"], "<p>An advertisement</p>"),
    ]
    book = [
        (["Content-Location: file:///C:/A1/Book1.htm", 'Content-Type: text/html; charset="us-ascii"'],
         '<html><frameset rows="*,39"><frame src="Book1_files/sheet001.htm">'
         '<frame src="Book1_files/sheet002.htm"></frameset></html>'),
        (["Content-Location: file:///C:/A1/Book1_files/sheet001.htm", "Content-Type: text/html; charset=windows-1252",
          "Content-Transfer-Encoding: base64"],
         base64.b64encode("<table><tr><th>Site<th>Coût<tr><td>Leeds<td>12</table>".encode("cp1252")).decode()),
        (["Content-Location: file:///C:/A1/Book1_files/sheet002.htm", "Content-Type: text/html"],
         '<p>Second sheet</p><img src="image001.gif" alt="Chart">'),
        (["Content-Location: file:///C:/A1/Book1_files/image001.gif", "Content-Type: image/gif",
          "Content-Transfer-Encoding: base64"], base64.b64encode(png()).decode()),
    ]
    blink = ["From: <Saved by Blink>", "Snapshot-Content-Location: https://example.com/rates",
             "Subject: =?utf-8?Q?Rates?=", "Date: Fri, 17 Jul 2026 18:48:00 -0000"]
    return [("seed.mht", archive(blink, page)), ("seed_frames.mht", archive([], book))]


def rtf() -> list[tuple[str, bytes]]:
    doc = (
        r"{\rtf1\ansi\ansicpg1252\deff0\uc1{\fonttbl{\f0\froman Times;}{\f1\fnil\fcharset128 MS Gothic;}}"
        r"{\colortbl;\red255\green0\blue0;}{\info{\title Seed RTF}{\author Ada Park}}"
        r"{\header \pard Running header\par}"
        r"{\pard\s1\outlinelevel0\b\fs32 Heading one\par}"
        r"\pard Body text with \i italics\i0 , a footnote{\super\chftn}{\footnote\pard\plain{\super\chftn} The note.}"
        r" and unicode " + BACKSLASH + r"u10003? and \'e9t\'e9.\par"
        r"{\f1\'82\'a0 Japanese}\par"
        r"{\*\annotation{\*\atnauthor Kai} A comment.}"
        r"{\field{\*\fldinst HYPERLINK \"https://example.com/\"}{\fldrslt link text}}\par"
        r"{\pntext\'b7\tab}{\*\pn\pnlvlblt}\pard\ls1\ilvl0 Bullet one\par"
        r"\trowd\cellx2000\cellx4000\intbl Name\cell Value\cell\row"
        r"\trowd\clmgf\cellx2000\clmrg\cellx4000\intbl Merged\cell\cell\row"
        r"\pard After the table.\par}"
    )
    return [("seed.rtf", doc.encode("latin-1"))]


def docx() -> list[tuple[str, bytes]]:
    """A Word table merged each way: a cell down two rows (`w:vMerge`), one
    across two columns (`w:gridSpan`), a band across the table."""
    w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"

    def tc(text: str, pr: str = "") -> str:
        return f"<w:tc><w:tcPr>{pr}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"

    rows = [
        tc("Group") + tc("Code") + tc("Note"),
        tc("Fruit", '<w:vMerge w:val="restart"/>') + tc("F-1") + tc("Fresh"),
        tc("", "<w:vMerge/>") + tc("F-2") + tc("Dried"),
        tc("Vegetables", '<w:gridSpan w:val="3"/>'),
        tc("Leaf") + tc("Spans two", '<w:gridSpan w:val="2"/>'),
    ]
    table = "<w:tbl>" + "".join(f"<w:tr>{r}</w:tr>" for r in rows) + "</w:tbl>"
    document = (
        f'<w:document xmlns:w="{w}"><w:body><w:p><w:r><w:t>Merged cells</w:t></w:r></w:p>'
        f"{table}</w:body></w:document>"
    )
    types = (
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        "</Types>"
    )
    rels = (
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
        "</Relationships>"
    )
    parts = [("[Content_Types].xml", types), ("_rels/.rels", rels), ("word/document.xml", document)]
    return [("seed_merges.docx", zipped([(n, d.encode()) for n, d in parts]))]


def xlsx() -> list[tuple[str, bytes]]:
    """An Excel sheet whose table has a cell merged down over the cells it
    covers, one merged across, and a band across the table."""
    main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
    rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"

    def cell(ref: str, value: str) -> str:
        if value.lstrip("-").replace(".", "", 1).isdigit():
            return f'<c r="{ref}"><v>{value}</v></c>'
        return f'<c r="{ref}" t="inlineStr"><is><t>{value}</t></is></c>'

    grid = [
        ["Group", "Q1", "Q2"],
        ["Fruit", "12", "14"],
        ["", "3", "4"],
        ["Vegetables", "", ""],
        ["Leaf", "Both quarters", ""],
        ["Root", "7", "8"],
    ]
    rows = "".join(
        f'<row r="{r}">'
        + "".join(cell(f"{'ABC'[c]}{r}", v) for c, v in enumerate(values) if v)
        + "</row>"
        for r, values in enumerate(grid, start=1)
    )
    merges = '<mergeCells count="3"><mergeCell ref="A2:A3"/><mergeCell ref="A4:C4"/><mergeCell ref="B5:C5"/></mergeCells>'
    sheet = f'<worksheet xmlns="{main}"><sheetData>{rows}</sheetData>{merges}</worksheet>'
    workbook = (
        f'<workbook xmlns="{main}" xmlns:r="{rel}"><sheets>'
        '<sheet name="Merges" sheetId="1" r:id="rId1"/></sheets></workbook>'
    )
    types = (
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
        '<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
        "</Types>"
    )
    package_rels = (
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        f'<Relationship Id="rId1" Type="{rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>'
    )
    workbook_rels = (
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        f'<Relationship Id="rId1" Type="{rel}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>'
    )
    parts = [
        ("[Content_Types].xml", types),
        ("_rels/.rels", package_rels),
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", workbook_rels),
        ("xl/worksheets/sheet1.xml", sheet),
    ]
    return [("seed_merges.xlsx", zipped([(n, d.encode()) for n, d in parts]))]


def csv() -> list[tuple[str, bytes]]:
    return [
        ("seed.csv", b'Region,Amount,Note\r\nNorth,1234.5,"quoted, with comma"\r\nSouth,-4,"multi\nline"\r\n'),
        ("seed_semi.csv", "Région;Montant\nNord;1 234,5\nSud;3,5\n".encode("cp1252")),
        ("seed_utf16.csv", "﻿Name\tValue\nAlpha\t42\nBeta\t✓\n".encode("utf-16-le")),
        ("seed.tsv", b"a\tb\tc\n1\t2\t3\n\t\t\n4\t5\n"),
    ]


def html() -> list[tuple[str, bytes]]:
    """Web pages: the roles the reader keeps and drops, a table of spans and
    a band, links, a quotation, and the shapes that cost the most: a long
    label over many cells, spans, nesting, formatting elements the parser
    makes again at each paragraph, and a tag of many attributes."""
    page = (
        '<!DOCTYPE html><html><head><meta charset="utf-8"><title>Seed page</title>'
        '<meta name="author" content="Ada Park"></head><body>'
        "<nav><a href=\"/\">Home</a></nav><main><h1>Report</h1>"
        '<p>See <a href="https://example.org/q">the quote</a> &amp; more.</p>'
        "<ul><li>One<ul><li>Nested</li></ul></li><li>Two</li></ul>"
        '<table><caption>Prices, in EUR</caption><thead><tr><th colspan="2">Price</th>'
        "<th>Item</th></tr><tr><th>Unit</th><th>Line</th><th></th></tr></thead>"
        '<tbody><tr><td colspan="3">Food</td></tr><tr><td rowspan="2">3</td><td>6</td>'
        "<td>Bread</td></tr><tr><td>9</td><td>Milk</td></tr></tbody></table>"
        '<blockquote type="cite"><div>Quoted <b>text</b></div></blockquote>'
        '<img src="cid:logo@x" alt="Logo"><p hidden>Not drawn</p>'
        '<span class="sr-only">Screen reader</span></main></body></html>'
    )
    label = "w" * 2000
    wide = "<table><tr><th>H</th>" + "<th>c</th>" * 60 + "</tr>" + (
        f"<tr><td>{label}</td>" + "<td>1</td>" * 60 + "</tr>") * 3 + "</table>"
    spans = '<table><tr><td colspan="1000000000" rowspan="1000000000">x</td></tr></table>'
    nested = "<div>" * 600 + "deep" + "</div>" * 600
    remade = "<p>" + "".join(f"<b id=b{i}>" for i in range(200)) + "<p>x" * 2000
    attrs = "<p " + " ".join(f"a{i}=1" for i in range(5000)) + ">x</p>"
    # An XHTML page whose document type holds an internal subset: literals,
    # a comment and a processing instruction holding a `>`, and a parameter
    # entity reference, which the reader sets aside before parsing.
    subset = (
        '<?xml version="1.0"?>\n<!-- prolog -->\n'
        '<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Strict//EN" "xhtml1-strict.dtd" [\n'
        '  <!ENTITY a "x>y"> <!ENTITY b \'it"s ]>\'> <!-- a > b -->\n'
        '  <!ATTLIST p lang CDATA "en"> <!ELEMENT q (#PCDATA)> <?pi data?> %ext;\n'
        ']>\n<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Subset</title></head>'
        "<body><p>Para [one] ]&gt; two</p><p>&a; &amp;</p></body></html>"
    )
    # One the reader leaves as written: a stray apostrophe opens no literal.
    loose = (
        "<!DOCTYPE html [ <!ENTITY a don't> ]><p>Real</p><p>It's here</p>\n]>"
        "<table><tr><td>Cell</td></tr></table>"
    )
    return [
        ("seed.html", page.encode()),
        ("seed_latin1.html", '<html><head><meta charset="iso-8859-1"></head><body><p>Caf\xe9 l\x92art</p></body></html>'.encode("latin-1")),
        ("seed_wide.html", wide.encode()),
        ("seed_spans.html", spans.encode()),
        ("seed_nested.html", nested.encode()),
        ("seed_remade.html", remade.encode()),
        ("seed_attrs.html", attrs.encode()),
        ("seed_subset.html", subset.encode()),
        ("seed_subset_loose.html", loose.encode()),
    ]


def markdown() -> list[tuple[str, bytes]]:
    """Markdown: headings, lists, a table with a band and a long row label,
    which DoCO copies into each cell of its row."""
    doc = (
        "# Title\n\nSome *text* with a [link](https://example.org).\n\n"
        "- one\n  - nested\n- two\n\n1. first\n2. second\n\n"
        "| Item | Cost | Note |\n|---|---:|---|\n| **Food** | | |\n| Bread | 3 | fresh |\n"
        "| Milk | 2 | |\n\n> quoted\n\n```\ncode\n```\n"
    )
    label = "w" * 2000
    wide = "| H |" + " c |" * 60 + "\n|---|" + "---|" * 60 + "\n" + (
        f"| {label} |" + " 1 |" * 60 + "\n") * 3
    links = "[a](b) " * 20000 + "\n"
    return [
        ("seed.md", doc.encode()),
        ("seed_wide.md", wide.encode()),
        ("seed_links.md", links.encode()),
    ]


def text() -> list[tuple[str, bytes]]:
    """Plain text: paragraphs, lists and headings in CRLF, CR and LF, text in
    Windows-1252 and behind a byte-order mark, Markdown saved as text, and a
    line of `](` that `is_markdown` once read in time quadratic in it."""
    letter = (
        "CHAPTER IV\r\nController and processor\r\n\r\nDear Ada,\r\n\r\n"
        "The pilot starts in May and\r\nruns to June.\r\n\r\nNext steps:\r\n"
        "- sign the order\r\n- book the kickoff\r\n  for May\r\n1. first\r\n2) second\r\n"
    )
    notes = "# Minutes\n\nSee [the filing](https://example.org/f).\n\n## Attendance\n| A | B |\n|---|---|\n"
    return [
        ("seed.txt", letter.encode()),
        ("seed_mac.txt", letter.replace("\r\n", "\r").encode()),
        ("seed_1252.txt", "\u201cCaf\u00e9\u201d \u00a7 7001. Definitions.\n".encode("cp1252")),
        ("seed_bom.txt", "Name\nValue\n".encode("utf-16")),
        ("seed_markdown.txt", notes.encode()),
        ("seed_brackets.txt", ("x" + "](" * 3000 + "\n").encode()),
    ]


def image() -> list[tuple[str, bytes]]:
    """Images: a PNG, a one-bit PNG, a JPEG turned by its EXIF orientation,
    a TIFF of two pages, a GIF of two frames, a BMP, and a lossy and a lossless
    WebP, the second with transparency."""
    from PIL import Image

    def saved(img: "Image.Image", fmt: str, **kw) -> bytes:
        out = io.BytesIO()
        img.save(out, fmt, **kw)
        return out.getvalue()

    rgb = Image.new("RGB", (48, 32), (200, 200, 200))
    for x in range(8, 40):
        rgb.putpixel((x, 12), (0, 0, 0))
    exif = Image.Exif()
    exif[0x0112] = 6
    pages = [Image.new("L", (16, 16), 255), Image.new("L", (16, 16), 0)]
    return [
        ("seed.png", png(8, 6)),
        ("seed_1bit.png", saved(rgb.convert("1"), "PNG")),
        ("seed_rotated.jpg", saved(rgb, "JPEG", quality=50, exif=exif)),
        ("seed_pages.tif", saved(pages[0], "TIFF", save_all=True, append_images=pages[1:])),
        ("seed_frames.gif", saved(pages[0], "GIF", save_all=True, append_images=pages[1:])),
        ("seed.bmp", saved(rgb, "BMP")),
        ("seed.webp", saved(rgb, "WEBP", quality=50)),
        ("seed_alpha.webp", saved(rgb.convert("RGBA"), "WEBP", lossless=True, exact=True)),
    ]


def eml() -> list[tuple[str, bytes]]:
    inner = email.message.EmailMessage(policy=email.policy.SMTP)
    inner["From"] = "Kai Moreno <kai@example.com>"
    inner["To"] = "ops@example.com"
    inner["Subject"] = "Budget"
    inner["Date"] = "Thu, 16 Jul 2026 08:42:00 +0000"
    inner.set_content("Can you approve it?\n")
    inner.add_attachment(b"col1,col2\n1,2\n", maintype="text", subtype="csv", filename="data.csv")

    msg = email.message.EmailMessage(policy=email.policy.SMTP)
    msg["From"] = "=?utf-8?q?L=C3=A9na_Holt?= <lena@example.com>"
    msg["To"] = "Kai Moreno <kai@example.com>, ops@example.com"
    msg["Cc"] = "audit@example.com"
    msg["Subject"] = "RE: Budget ✓"
    msg["Date"] = "Fri, 17 Jul 2026 09:00:00 +0200"
    msg["Message-ID"] = "<seed-1@example.com>"
    msg.set_content(
        "Approved.\n\nFrom: Kai Moreno <kai@example.com>\nSent: Thursday, July 16, 2026 8:42 AM\n"
        "Subject: Budget\n\n> Can you approve it?\n"
    )
    msg.add_alternative(
        '<html><body><p>Approved.</p><p><img src="cid:logo@x" alt="Logo"></p>'
        "<table><tr><th>Item</th><th>Cost</th></tr><tr><td>A</td><td>1</td></tr></table>"
        "<blockquote>Can you approve it?</blockquote></body></html>",
        subtype="html",
    )
    msg.get_payload()[1].add_related(png(), maintype="image", subtype="png", cid="<logo@x>")
    msg.add_attachment(b"%PDF-1.4\n%%EOF\n", maintype="application", subtype="pdf", filename="report.pdf")
    msg.add_attachment(inner)
    plain = (
        b"From: a@example.com\r\nTo: b@example.com\r\nSubject: =?iso-8859-1?b?Q2Fm6Q==?=\r\n"
        b"Content-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n"
        b"Caf=E9 au lait=\r\n continues.\r\n"
    )
    return [("seed.eml", msg.as_bytes()), ("seed_qp.eml", plain)]


# --- A minimal compound-file writer, for Outlook's .msg -------------------

def cfb(entries: list[tuple[str, bytes | None]]) -> bytes:
    """A version 3 compound file holding `entries`: ("a/b", bytes) for a
    stream, ("a", None) for a storage. Streams under 4 KiB live in the mini
    stream, as every Outlook message's do; larger ones are not supported."""
    SECT, MINI = 512, 64
    FREE, END, FAT_SECT = 0xFFFFFFFF, 0xFFFFFFFE, 0xFFFFFFFD
    STORAGE, STREAM, ROOT = 1, 2, 5

    # Directory entries: 0 is the root; children of each storage in a tree.
    nodes = [{"name": "Root Entry", "type": ROOT, "children": [], "data": b""}]
    index: dict[str, int] = {"": 0}
    for path, data in entries:
        parent = path.rpartition("/")[0]
        n = {"name": path.rpartition("/")[2], "type": STREAM if data is not None else STORAGE,
             "children": [], "data": data or b""}
        index[path] = len(nodes)
        nodes.append(n)
        nodes[index[parent]]["children"].append(index[path])

    # Mini stream.
    mini = bytearray()
    minifat: list[int] = []
    for n in nodes[1:]:
        if n["type"] != STREAM:
            continue
        assert len(n["data"]) < 4096
        if not n["data"]:
            n["start"] = END
            continue
        count = (len(n["data"]) + MINI - 1) // MINI
        n["start"] = len(minifat)
        minifat.extend(range(len(minifat) + 1, len(minifat) + count))
        minifat.append(END)
        mini += n["data"].ljust(count * MINI, b"\0")

    def key(i: int):
        name = nodes[i]["name"]
        return (len(name), name.upper())

    # Each storage's children as a balanced binary search tree, all black.
    left = [FREE] * len(nodes)
    right = [FREE] * len(nodes)
    child = [FREE] * len(nodes)

    def tree(ids: list[int]) -> int:
        if not ids:
            return FREE
        mid = len(ids) // 2
        left[ids[mid]] = tree(ids[:mid])
        right[ids[mid]] = tree(ids[mid + 1:])
        return ids[mid]

    for i, n in enumerate(nodes):
        child[i] = tree(sorted(n["children"], key=key))

    # Sector layout: [FAT][directory][mini stream][mini FAT].
    def sectors(n: int) -> int:
        return (n + SECT - 1) // SECT

    dir_bytes = len(nodes) * 128
    n_dir, n_mini, n_minifat = sectors(dir_bytes), sectors(len(mini)), sectors(len(minifat) * 4)
    n_fat = 1
    while (n_fat + n_dir + n_mini + n_minifat) > n_fat * (SECT // 4):
        n_fat += 1
    fat: list[int] = [FAT_SECT] * n_fat
    def chain(count: int) -> int:
        if count == 0:
            return END
        start = len(fat)
        fat.extend(range(start + 1, start + count))
        fat.append(END)
        return start
    dir_start, mini_start, minifat_start = chain(n_dir), chain(n_mini), chain(n_minifat)
    fat += [FREE] * (n_fat * (SECT // 4) - len(fat))

    nodes[0]["start"] = mini_start
    nodes[0]["data"] = bytes(mini)

    def entry(i: int) -> bytes:
        n = nodes[i]
        name = n["name"].encode("utf-16-le") + b"\0\0"
        return (
            name.ljust(64, b"\0")
            + struct.pack("<HBB", len(name), n["type"], 1)
            + struct.pack("<III", left[i], right[i], child[i])
            + b"\0" * 16 + b"\0" * 4 + b"\0" * 16
            + struct.pack("<IQ", n.get("start", END) if n["type"] != STORAGE else 0,
                          len(n["data"]) if n["type"] != STORAGE else 0)
        )

    directory = b"".join(entry(i) for i in range(len(nodes)))
    header = (
        bytes.fromhex("D0CF11E0A1B11AE1") + b"\0" * 16
        + struct.pack("<HHHHH", 0x3E, 3, 0xFFFE, 9, 6) + b"\0" * 6
        + struct.pack("<IIIIIIIII", 0, n_fat, dir_start, 0, 4096,
                      minifat_start if n_minifat else END, n_minifat, END, 0)
        + b"".join(struct.pack("<I", i) for i in range(n_fat))
        + struct.pack("<I", FREE) * (109 - n_fat)
    )
    body = b"".join(struct.pack("<I", x) for x in fat)
    body += directory.ljust(n_dir * SECT, b"\0")
    body += bytes(mini).ljust(n_mini * SECT, b"\0")
    body += b"".join(struct.pack("<I", x) for x in minifat).ljust(n_minifat * SECT, b"\xff")
    return header.ljust(SECT, b"\0") + body


def msg() -> list[tuple[str, bytes]]:
    def u(s: str) -> bytes:
        return s.encode("utf-16-le")

    def prop(tag: int, kind: int, value: int) -> bytes:
        return struct.pack("<IIQ", (tag << 16) | kind, 6, value)

    root_props = b"\0" * 32 + prop(0x0039, 0x0040, 134_287_876_800_000_000)
    entries: list[tuple[str, bytes | None]] = [
        ("__properties_version1.0", root_props),
        ("__substg1.0_0037001F", u("RE: Budget")),
        ("__substg1.0_0C1A001F", u("Lena Holt")),
        ("__substg1.0_5D01001F", u("lena@example.com")),
        ("__substg1.0_1000001F", u("Approved.\r\n\r\nFrom: Kai Moreno <kai@example.com>\r\n"
                                     "Sent: Thursday, July 16, 2026 8:42 AM\r\nSubject: Budget\r\n\r\n"
                                     "Can you approve it?\r\n")),
        ("__substg1.0_1013001F", u("<html><body><p>Approved.</p><img src=\"cid:img1\"></body></html>")),
    ]
    for i, (name, addr, kind) in enumerate([("Kai Moreno", "kai@example.com", 1),
                                             ("Ops Team", "ops@example.com", 2)]):
        d = f"__recip_version1.0_#{i:08X}"
        entries += [
            (d, None),
            (f"{d}/__properties_version1.0", b"\0" * 8 + prop(0x0C15, 0x0003, kind)),
            (f"{d}/__substg1.0_3001001F", u(name)),
            (f"{d}/__substg1.0_39FE001F", u(addr)),
        ]
    a0 = "__attach_version1.0_#00000000"
    entries += [
        (a0, None),
        (f"{a0}/__properties_version1.0", b"\0" * 8 + prop(0x3705, 0x0003, 1)),
        (f"{a0}/__substg1.0_3707001F", u("data.csv")),
        (f"{a0}/__substg1.0_370E001F", u("text/csv")),
        (f"{a0}/__substg1.0_37010102", b"a,b\n1,2\n"),
    ]
    a1 = "__attach_version1.0_#00000001"
    entries += [
        (a1, None),
        (f"{a1}/__properties_version1.0", b"\0" * 8 + prop(0x3705, 0x0003, 1)),
        (f"{a1}/__substg1.0_3707001F", u("img1.png")),
        (f"{a1}/__substg1.0_3712001F", u("img1")),
        (f"{a1}/__substg1.0_370E001F", u("image/png")),
        (f"{a1}/__substg1.0_37010102", png()),
    ]
    return [("seed.msg", cfb(entries))]


def winmail() -> list[tuple[str, bytes]]:
    """A `winmail.dat`: a body in compressed RTF, a recipient, a file and a
    message attached whole."""
    def attribute(level: int, number: int, value: bytes) -> bytes:
        return struct.pack("<BII", level, number, len(value)) + value + struct.pack("<H", sum(value) & 0xFFFF)

    def sized(tag: int, kind: int, value: bytes) -> bytes:
        pad = b"\0" * (-len(value) % 4)
        return struct.pack("<HHII", kind, tag, 1, len(value)) + value + pad

    def text(tag: int, s: str) -> bytes:
        return sized(tag, 0x001F, s.encode("utf-16-le") + b"\0\0")

    def props(*entries: bytes) -> bytes:
        return struct.pack("<I", len(entries)) + b"".join(entries)

    def stream(*attributes: bytes) -> bytes:
        return b"\x78\x9f\x3e\x22\x01\x00" + b"".join(attributes)

    # The compressed RTF of "{\\rtf1\\ansi\\ansicpg1252\\pard hello world}",
    # as the format's specification gives it.
    rtf = bytes.fromhex(
        "2d0000002b0000004c5a4675f1c5c7a703000a007263706731323542320af32068656c0900206277"
        "05b06c647d0a800fa0")
    inner = stream(attribute(1, 0x00069003, props(text(0x0037, "Kickoff"), text(0x1000, "See you Tuesday."))))
    message_interface = bytes.fromhex("0703020000000000c000000000000046")
    opens_file = attribute(2, 0x00069002, b"\0" * 14)
    return [("seed_winmail.dat", stream(
        attribute(1, 0x00089006, b"\0\0\1\0"),
        attribute(1, 0x00069007, struct.pack("<II", 1252, 0)),
        attribute(1, 0x00018004, b"RE: Budget\0"),
        attribute(1, 0x00038005, struct.pack("<7H", 2026, 7, 17, 18, 48, 0, 5)),
        attribute(1, 0x00008000, struct.pack("<4H", 0, 0, 10, 22) + b"Lena Holt\0SMTP:lena@example.com\0"),
        attribute(1, 0x00069004, struct.pack("<I", 1) + props(
            text(0x3001, "Kai Moreno"), text(0x39FE, "kai@example.com"), struct.pack("<HHI", 3, 0x0C15, 1))),
        attribute(1, 0x00069003, props(sized(0x1009, 0x0102, rtf))),
        opens_file,
        attribute(2, 0x00018010, b"data.csv\0"),
        attribute(2, 0x0006800F, b"a,b\n1,2\n"),
        opens_file,
        attribute(2, 0x00069005, props(sized(0x3701, 0x000D, message_interface + inner))),
    ))]


def annotated_pdf(base: bytes) -> bytes:
    """`base` with a note, a free-text note and a file embedded."""
    from pypdf import PdfReader, PdfWriter
    from pypdf.annotations import FreeText, Text

    w = PdfWriter(clone_from=PdfReader(io.BytesIO(base)))
    w.add_annotation(0, Text(rect=(50, 550, 200, 650), text="A sticky note", open=True))
    w.add_annotation(0, FreeText(text="Free text note", rect=(50, 400, 300, 450)))
    w.add_attachment("data.csv", b"a,b\n1,2\n")
    w.add_metadata({"/Title": "Seed PDF", "/Author": "Ada Park"})
    out = io.BytesIO()
    w.write(out)
    return out.getvalue()


def records() -> list[tuple[str, bytes]]:
    """Records: an XML article with attributes and repeated items, a JSON
    record of nested lists and objects, one in Windows-1252 by its
    declaration, and a media asset (AXF) with a title, dates, a caption
    track of voices and a section track."""
    article = (
        "<?xml version='1.0'?><article id='a1' lang='en'><title>Title &amp; more</title>"
        "<date>2024-01-31T10:00:00Z</date><body><p>One <b>bold</b> line.</p><p>Two.</p></body>"
        "<tags><tag>a</tag><tag>b</tag></tags><authors><author><name>Ada</name></author>"
        "<author><name>Bob</name></author></authors><![CDATA[raw <text>]]></article>"
    )
    record = (
        '{"id": 7, "title": "T\\u00e9", "when": "20230101", "body": ["p1", "p2"],'
        ' "people": [{"name": "Ada", "roles": ["x", "y"]}, {"name": "Bob", "roles": []}],'
        ' "n": 1.5e3, "ok": true, "none": null}'
    )
    latin = "<?xml version='1.0' encoding='windows-1252'?><r><t>Caf\u00e9 \u201cquoted\u201d</t></r>"
    cues = "".join(
        f'<Segment contentid="c{i}" begin="{i * 1000}" end="{i * 1000 + 900}"/>' for i in range(4))
    texts = ["&lt;v Ada&gt;Hello there.", "- How are you?", "&lt;v Bob&gt;Fine.", "Thanks."]
    objects = "".join(
        f'<MAObject mdclass="CUE"><GUID>c{i}</GUID><Meta name="TEXT">{t}</Meta></MAObject>'
        for i, t in enumerate(texts))
    asset = (
        '<AXFRoot><MAObject mdclass="PROGRAM"><GUID>a</GUID><Meta name="MAINTITLE">A title</Meta>'
        '<Meta name="CREATED">2024-01-31T10:00:00</Meta>'
        f'<StratumEx name="SUBTITLES"><Group>{cues}</Group></StratumEx>'
        '<StratumEx name="SECTIONS"><Group><Segment begin="0" end="2000"><Meta name="TITLE">Part one'
        '</Meta></Segment></Group></StratumEx></MAObject>'
        f'{objects}</AXFRoot>'
    )
    return [
        ("seed.xml", article.encode()),
        ("seed.json", record.encode()),
        ("seed_1252.xml", latin.encode("cp1252")),
        ("seed.axf", asset.encode()),
    ]


def with_prefix(target: str, name: str, data: bytes) -> bytes:
    """`data` as `target` takes it: the CSV target's first byte picks the
    delimiter (odd: tab), the detect target's the name."""
    if target == "csv":
        return bytes([1 if name.endswith(".tsv") else 0]) + data
    return data


def detection(name: str, data: bytes, anonymous: bool) -> tuple[str, bytes]:
    """A detection seed: `data` under the name its extension is, or none."""
    if anonymous:
        return "anon_" + name, b"\0" + data
    ext = Path(name).suffix.lower()
    pick = next((i for i, n in enumerate(DETECT_NAMES) if n.endswith(ext)), 0)
    return name, bytes([pick]) + data


def stdin_seeds() -> list[tuple[str, bytes]]:
    """Detection seeds on standard input (`-`), with no reading plan and
    with one (the first byte's quotient by the names' count, odd): HTML
    fragments and pages (one whose table is in Outlook's conditional
    comments), and records that hold what a page holds (a field named like
    an HTML element, HTML in CDATA, a table as markup), so the
    target's oracles on what is a page and what is a record are reached."""
    inputs = [
        ("fragment", b"<table><tr><td>a</td></tr></table>"),
        ("body", b"<body><p>x</p><table></table></body>"),
        ("bold", b"<b>x</b>"),
        ("page", b"<!DOCTYPE html><html><body><p>x</p></body></html>"),
        ("record", b"<article><title>T</title><body>B</body></article>"),
        ("htmlfield", b"<article><title>T</title><htmlBody>x</htmlBody><body>B</body></article>"),
        ("cdata", b"<article><body><![CDATA[<p>B</p><table><tr><td>9</td></tr></table>]]></body></article>"),
        ("story", b"<story><content><table><tr><td>9</td></tr></table></content></story>"),
        ("mso", b"<div><!--[if mso]><table><tr><td><![endif]--><p>x</p>"
                b"<!--[if mso]></td></tr></table><![endif]--></div>"),
        ("json", b'{"title": "T", "body": "<table>x</table>"}'),
        ("array", b'[{"title": "T"}]'),
    ]
    stdin = DETECT_NAMES.index("-")
    return [
        (f"stdin_{name}{'_planned' if planned else ''}",
         bytes([stdin + planned * len(DETECT_NAMES)]) + data)
        for name, data in inputs for planned in (0, 1)
    ]


def tiny_pdf() -> bytes:
    """A one-page PDF saying a line, its header's comment line ASCII: no
    binary bytes, so with a prefix before its header and no `%%EOF` at its
    end, nothing in its bytes says PDF but what the PDF reader salvages."""
    text = b"BT /F1 12 Tf 72 720 Td (Salvaged line.) Tj ET"
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R"
        b" /Resources << /Font << /F1 5 0 R >> >> >>",
        b"<< /Length %d >>\nstream\n%s\nendstream" % (len(text), text),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
    ]
    out = bytearray(b"%PDF-1.4\n%abcd\n")
    offsets = []
    for i, body in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (i, body)
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    out += b"".join(b"%010d 00000 n \n" % o for o in offsets)
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (
        len(objects) + 1, xref)
    return bytes(out)


def salvaged_seeds() -> list[tuple[str, bytes]]:
    """Detection seeds of PDFs the PDF reader salvages though nothing in
    their bytes says PDF, under a record's name or opening like a record on
    standard input, with no reading plan: `convert` gives them to the PDF
    reader before it looks for a record, and the target's oracle asks that
    reader whether it refuses what goes to the record reader. A header
    after a prefix in a truncated file named `.xml`, objects with no header
    named `.json`, and a PDF behind an XML declaration or a JSON object."""
    pdf = tiny_pdf()
    header = len(b"%PDF-1.4\n")
    inputs = [
        ("salvaged_prefixed", "f.xml", b"HTTP 200\r\n" + pdf[:-7]),
        ("salvaged_headless", "f.json", pdf[header:]),
        ("salvaged_xml_stdin", "-", b"<?xml version='1.0'?>\n" + pdf),
        ("salvaged_json_stdin", "-", b'{"a":1}\n' + pdf),
    ]
    return [(seed, bytes([DETECT_NAMES.index(name)]) + data) for seed, name, data in inputs]


def headless_pdf(objects: list[str]) -> bytes:
    """A PDF of `objects`, numbered from 1, with no header."""
    out = bytearray()
    offsets = []
    for i, o in enumerate(objects):
        offsets.append(len(out))
        out += f"{i + 1} 0 obj\n{o}\nendobj\n".encode()
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n0000000000 65535 f \n".encode()
    for o in offsets:
        out += f"{o:010} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    return bytes(out)


def limit_seeds() -> list[tuple[str, bytes]]:
    """Detection seeds of a PDF the PDF reader refuses past one of its
    limits, with no header, named `.xml` and with no plan: its page tree
    nests 257 deep, past the 256 levels it may. `convert` refuses it as a
    PDF, as it did before it read records, and the target's oracle holds
    that only a refusal of another kind goes to the record reader.

    The depth limit, not the page limit: a tree just under the 250,000
    pages it may list is walked whole when opened, about 1.4 KB a page,
    and that bound is the shipped one even in a fuzz build, so a seed past
    it is a mutation or two from an input that takes 360 MB, past the
    targets' memory limit. A tree just under 256 levels takes next to
    nothing. The page limit's refusal is `fluree-doc-cli`'s test."""
    nodes = [f"<< /Type /Pages /Kids [{i + 3} 0 R] >>" for i in range(257)]
    pdf = headless_pdf(["<< /Type /Catalog /Pages 2 0 R >>", *nodes, "<< /Type /Page >>"])
    return [("limit_headless", bytes([DETECT_NAMES.index("f.xml")]) + pdf)]


MEDIA_FIXTURES = Path(__file__).resolve().parent.parent / "crates/fluree-doc-media/tests/fixtures"

MEDIA_ANSWERS = [
    ("answer_speech.json", 1, b'{"turns": [{"speaker": "Speaker 1", "start": "00:01.000", "end": "00:04.500", '
     b'"text": "Good morning."}, {"speaker": "Speaker 2", "start": "00:04.000", "end": "00:06.000", '
     b'"text": "Morning."}], "on_screen": []}'),
    ("answer_video.json", 3, b'{"turns": [{"speaker": "Ada Park", "start": "0:00.5", "end": "0:02", '
     b'"text": "Here is the plan."}], "on_screen": [{"start": "00:00.000", "end": "00:10.000", '
     b'"text": "Q3 plan"}, {"start": "00:10.500", "end": "00:12.000", "text": "Q3 plan"}], '
     b'"shots": [{"start": "00:00.000", "end": "01:30.000", "description": "A slide."}]}'),
    ("answer_fenced.json", 1, b'```json\n{"turns": [{"speaker": "", "start": "1:00:00", "end": "x", '
     b'"text": "bad"}, {"speaker": null, "start": 5, "end": 6.5, "text": "seconds"}]}\n```'),
    ("answer_repeated.json", 1, b'{"turns": [{"speaker": "A", "start": "0:01", "end": "0:02", "text": "one", '
     b'"text": "two"}, {"speaker": "\xe8\xa9\xb1\xe8\x80\x85\xef\xbc\x9a", "start": 1e20, "end": -1, '
     b'"text": "\xe8\xa9\xb1\xe8\x80\x85\xef\xbc\x9a hi"}], "on_screen": [], "on_screen": []}'),
]


def damaged_clock() -> bytes:
    """A transport stream of seven packets whose first clock reference is at
    the top of its base with an extension of 511, past the 299 it counts to,
    and whose last is zero."""

    def packet(pid: int, payload: bytes = b"", clock: bytes | None = None) -> bytes:
        head = bytes([0x47, 0x40 | pid >> 8, pid & 0xFF, 0x10 if clock is None else 0x30])
        return (head + (b"" if clock is None else b"\x07\x10" + clock) + payload).ljust(188, b"\xff")

    def table(kind: int, body: bytes) -> bytes:
        return bytes([0, kind, 0xB0, len(body) + 9, 0, 1, 0xC1, 0, 0]) + body + bytes(4)

    streams = bytes([0xE1, 0x01, 0xF0, 0x00, 0x1B, 0xE1, 0x01, 0xF0, 0x00])
    return b"".join([
        packet(0, table(0, bytes([0, 1, 0xE1, 0x00]))),
        packet(0x100, table(2, streams)),
        packet(0x101, clock=b"\xff" * 6),
        *[packet(0x101)] * 3,
        packet(0x101, clock=bytes(6)),
    ])


def media() -> list[tuple[str, bytes]]:
    """The media target's seeds: each committed recording (`fluree-doc-media`'s
    fixtures, made by ffmpeg from synthetic sources) after a 0, read as a
    recording, and model answers after an odd byte, placed."""
    out = [(f.name, b"\0" + f.read_bytes()) for f in media_fixtures()]
    out.append(("damaged_clock.ts", b"\0" + damaged_clock()))
    out += [(name, bytes([pick]) + data) for name, pick, data in MEDIA_ANSWERS]
    return out


def media_fixtures() -> list[Path]:
    """The committed recordings: the fixtures directory's files, its README
    and the subtitle sources and scripts under `subtitles/` left out."""
    return [f for f in sorted(MEDIA_FIXTURES.iterdir()) if f.is_file() and f.suffix != ".md"]


def media_split() -> list[tuple[str, bytes]]:
    """The media_split target's seeds: each committed recording as it is,
    its text tracks read as its packets are."""
    return [(f.name, f.read_bytes()) for f in media_fixtures()]


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--extra", action="append", default=[], type=Path,
                    help="hostile inputs: seeds where small, local corpus where not")
    ap.add_argument("--local-extra", action="append", default=[], type=Path,
                    help="inputs for the local corpus only")
    ap.add_argument("--local", type=Path, help="local corpus root (corpus/<target>/)")
    ap.add_argument("--max-size", type=int, default=64 << 10,
                    help="largest generated file kept as a seed")
    ap.add_argument("--max-extra", type=int, default=8 << 10,
                    help="largest --extra file kept as a seed")
    ap.add_argument("--out", type=Path, default=SEEDS)
    args = ap.parse_args()

    generated: dict[str, list[tuple[str, bytes]]] = {}
    # Under the fuzz directory, not /tmp: a confined LibreOffice (a snap)
    # sees neither the system's /tmp nor what is written there.
    with tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent) as tmp:
        for target, files in office(Path(tmp)).items():
            generated.setdefault(target, []).extend(files)
    for target, files in [("xps", xps()), ("rtf", rtf()), ("epub", epub()), ("mhtml", mhtml()), ("csv", csv()), ("email", eml()),
                          ("email", msg() + winmail()), ("docx", docx()), ("xlsx", xlsx()),
                          ("html", html()), ("markdown", markdown()), ("text", text()),
                          ("record", records()),
                          ("image", image())]:
        generated.setdefault(target, []).extend(files)
    # The text's PDF, with notes and an embedded file added.
    for name, data in list(generated.get("pdf", [])):
        if name == "seed_text.pdf":
            generated["pdf"].append(("seed_annotated.pdf", annotated_pdf(data)))

    seeds: dict[str, list[tuple[str, bytes]]] = {}
    local: dict[str, list[tuple[str, bytes]]] = {}

    def keep(target: str, name: str, data: bytes, small: bool) -> None:
        (seeds if small else local).setdefault(target, []).append(
            (name, with_prefix(target, name, data)))

    # Every generated file seeds its reader and detection, named and not.
    for target, files in generated.items():
        for name, data in files:
            small = len(data) <= args.max_size
            keep(target, name, data, small)
            for anonymous in (False, True):
                n, d = detection(name, data, anonymous)
                (seeds if small else local).setdefault("detect", []).append((n, d))
    seeds.setdefault("detect", []).extend(stdin_seeds())
    seeds["detect"].extend(salvaged_seeds())
    seeds["detect"].extend(limit_seeds())
    # Committed recordings and model answers, read as they are written.
    seeds["media"] = media()
    seeds["media_split"] = media_split()
    for extra, committed in [(e, True) for e in args.extra] + [(e, False) for e in args.local_extra]:
        for f in sorted(extra.glob("*")):
            target = TARGET_OF.get(f.suffix.lower())
            if not (f.is_file() and target):
                continue
            data = f.read_bytes()
            small = committed and len(data) <= args.max_extra
            keep(target, f.name, data, small)
            n, d = detection(f.name, data, anonymous=False)
            local.setdefault("detect", []).append((n, d))

    if args.out.exists():
        shutil.rmtree(args.out)
    for root, sets in [(args.out, seeds), (args.local, local)]:
        if root is None:
            continue
        for target, files in sorted(sets.items()):
            d = root / target
            d.mkdir(parents=True, exist_ok=True)
            for name, data in files:
                (d / name).write_bytes(data)
            print(f"{root.name}/{target:6} {len(files):4} files, {sum(len(b) for _, b in files):8} bytes")


if __name__ == "__main__":
    main()
