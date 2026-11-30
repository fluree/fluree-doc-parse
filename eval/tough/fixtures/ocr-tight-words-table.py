"""Write ocr-tight-words-table.pdf and its OCR words: a scanned page whose
table is ruled with drawn lines, its words read by OCR set tight.

  python3 eval/tough/fixtures/ocr-tight-words-table.py

Invented text, one US Letter page. The page's text is pixels: a picture
covers it (a flat grey scan, no text layer), and over it the table's rules
are drawn as vector lines, as a scanner's PDF that keeps a form's ruling
does. The words are an OCR engine's reading of the page, a box a word, in
`ocr-words/ocr-tight-words-table/`: each cell's words set a tenth of an em
apart, closer than a word gap, as a scan of small type reads.
"""
import json
import os
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "ocr-tight-words-table.pdf")
WORDS = os.path.join(HERE, "ocr-words", "ocr-tight-words-table")

W, H = 612.0, 792.0
SCALE = 2.0  # pixels per point in the reading
SIZE = 10.0  # the type's size, points
GAP = 1.0  # between two words of a cell, points: a tenth of an em

# The table: column edges, row edges (PDF points from the top), cells.
XS = [72.0, 200.0, 540.0]
YS = [100.0, 130.0, 160.0, 190.0, 220.0]
CELLS = [
    ["Item", "Description"],
    ["Valve body", "Cast iron housing with bronze seat ring"],
    ["Gauges", "Dial pressure gauge and spare gasket set"],
    ["Delivery", "Shipped to the warehouse by the end of next month"],
]


def word_width(text):
    # Helvetica-like average advance, half an em a character.
    return len(text) * SIZE * 0.5


def words():
    out = []
    for r, row in enumerate(CELLS):
        top = YS[r] + 9.0
        for c, cell in enumerate(row):
            x = XS[c] + 6.0
            for w in cell.split():
                x1 = x + word_width(w)
                out.append(
                    {
                        "text": w,
                        "box": [x * SCALE, top * SCALE, x1 * SCALE, (top + SIZE * 1.2) * SCALE],
                        "angle": 0.0,
                        "conf": 0.98,
                    }
                )
                x = x1 + GAP
    return out


def pdf():
    # A flat grey picture over the page: what a scan of the page shows.
    img = zlib.compress(bytes([235]) * 16)
    rules = []
    for x in XS:
        rules.append(f"{x} {H - YS[0]} m {x} {H - YS[-1]} l S")
    for y in YS:
        rules.append(f"{XS[0]} {H - y} m {XS[-1]} {H - y} l S")
    content = (
        f"q {W} 0 0 {H} 0 0 cm /Im0 Do Q\n0.8 w\n" + "\n".join(rules) + "\n"
    ).encode()
    objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {W:.0f} {H:.0f}] "
        f"/Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>".encode(),
        b"<< /Length %d >>\nstream\n" % len(content) + content + b"\nendstream",
        b"<< /Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray "
        b"/BitsPerComponent 8 /Filter /FlateDecode /Length %d >>\nstream\n" % len(img)
        + img
        + b"\nendstream",
    ]
    out = b"%PDF-1.4\n"
    offsets = []
    for i, o in enumerate(objs, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % i + o + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)
    for off in offsets:
        out += b"%010d 00000 n \n" % off
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, xref)
    return out


def main():
    with open(OUT, "wb") as f:
        f.write(pdf())
    os.makedirs(WORDS, exist_ok=True)
    reading = {
        "coords": "px",
        "width": W * SCALE,
        "height": H * SCALE,
        "engine": "invented",
        "words": words(),
    }
    with open(os.path.join(WORDS, "ocr-tight-words-table_p0_full.json"), "w") as f:
        json.dump(reading, f, indent=2)
        f.write("\n")


if __name__ == "__main__":
    main()
