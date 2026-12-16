"""Write invoice-line-items.pdf: invoice line items set as aligned columns, unruled.

  python3 eval/tough/fixtures/invoice-line-items.py

Invented text, US Letter pages, standard Helvetica (no fonts embedded). Each
page is an invoice: a ruled address table, a block of line items printed as
aligned columns with no rules, then a ruled totals table. The pages differ in
the line items, each with items of its own so that one page's table cannot
stand in for another's:

1. two columns, a description and an amount;
2. each item's details on a second line in smaller type, a row's gap down;
3. one item, a reference line in smaller type under it;
4. the header ruled, the items under it two lines each, the figures set at
   the foot of the row as a spreadsheet sets them;
5. the header ruled, the items four to six lines each, the figures on the
   first line;
6. one description longer than its column, run on across the Qty column's
   space.
"""
import os

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "invoice-line-items.pdf")
WIDTHS = [228, 60, 90, 90]
HEAD = ["Description", "Qty", "Unit price", "Amount"]


def esc(s):
    return s.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")


class Page:
    def __init__(self):
        self.ops = []

    def text(self, x, y, s, size=10, bold=False):
        font = "F2" if bold else "F1"
        self.ops.append(f"BT /{font} {size} Tf {x} {y} Td ({esc(s)}) Tj ET")

    def grid(self, x0, y_top, widths, row_h, rows):
        total = sum(widths)
        y_bot = y_top - row_h * rows
        for r in range(rows + 1):
            y = y_top - r * row_h
            self.ops.append(f"{x0} {y} m {x0 + total} {y} l S")
        x = x0
        for w in widths + [0]:
            self.ops.append(f"{x} {y_top} m {x} {y_bot} l S")
            x += w

    def table(self, x0, y_top, widths, rows, row_h=18, ruled=True, header=False):
        """Rows of cells: a cell holding line breaks prints a line per 11 pt
        from the row's top, the others sit at the row's foot."""
        if ruled:
            self.grid(x0, y_top, widths, row_h, len(rows))
        for r, cells in enumerate(rows):
            base = y_top - (r + 1) * row_h + 5
            x = x0
            for w, c in zip(widths, cells):
                bold = header and r == 0
                if "\n" in c:
                    for k, part in enumerate(c.split("\n")):
                        self.text(x + 6, y_top - r * row_h - 13 - 11 * k, part, 9)
                elif c and c[0].isdigit() and w < 120:
                    # Figures right-aligned, as invoices print them.
                    self.text(x + w - 6 - 5.0 * len(c), base, c, bold=bold)
                else:
                    self.text(x + 6, base, c, bold=bold)
                x += w
        return y_top - row_h * len(rows)


def money(v):
    return f"{v:.2f}"


def invoice(number, items_block):
    """An invoice page; `items_block(page)` prints the line items from
    y 620 down and returns where they end and the subtotal."""
    p = Page()
    p.text(72, 740, "INVOICE", 18, True)
    p.text(72, 718, f"Example Trading Co.  -  Invoice EX-{number}  -  Date 2026-02-0{number % 10}")
    p.table(
        72,
        700,
        [234, 234],
        [
            ["Bill to", "Ship to"],
            ["Sample Buyer Ltd", "Sample Buyer Ltd, Gate 4"],
            ["2 Placeholder Lane", "7 Placeholder Wharf"],
        ],
        header=True,
    )
    p.text(72, 630, "Items", 12, True)
    end, subtotal = items_block(p)
    p.text(72, end - 30, "Totals", 12, True)
    tax = round(subtotal * 0.1, 2)
    last = p.table(
        300,
        end - 40,
        [120, 90],
        [
            ["Subtotal", money(subtotal)],
            ["Tax 10%", money(tax)],
            ["Total due", money(subtotal + tax)],
        ],
    )
    p.text(72, last - 30, "Thank you for your business.")
    return p


def two_columns(p):
    items = [("Desk study, phase one", 410.0), ("Site visit, two days", 980.0), ("Final report", 350.0)]
    rows = [["Description", "Amount"]] + [[d, money(a)] for d, a in items]
    return p.table(72, 620, [378, 90], rows, ruled=False, header=True), sum(a for _, a in items)


def details_below(p):
    items = [
        ("Hinge, brass", "polished, packed in pairs", "6", "4.20", "25.20"),
        ("Bracket, angled", "with screws and plugs", "3", "7.10", "21.30"),
        ("Fitting service", "weekday, two hours", "1", "60.00", "60.00"),
    ]
    y = 620
    p.table(72, y, WIDTHS, [HEAD], ruled=False, header=True)
    y -= 18
    for desc, more, qty, unit, amt in items:
        p.table(72, y, WIDTHS, [[desc, qty, unit, amt]], ruled=False)
        p.text(78, y - 28, more, 8)
        y -= 32
    return y, sum(float(i[4]) for i in items)


def one_item(p):
    end = p.table(72, 620, WIDTHS, [HEAD, ["Cable reel, 50 m", "2", "18.40", "36.80"]], ruled=False, header=True)
    p.text(78, end - 12, "Ref. PO-5512 / delivery note DN-0310", 8)
    return end - 16, 36.80


def figures_at_foot(p):
    items = [
        ["Lamp, desk\nLED, warm white", "5", "12.00", "60.00"],
        ["Shade, linen\nfits lamps above", "5", "6.50", "32.50"],
        ["Assembly\nin store, same day", "1", "15.00", "15.00"],
    ]
    end = p.table(72, 620, WIDTHS, [HEAD], ruled=True, header=True)
    end = p.table(72, end, WIDTHS, items, row_h=34, ruled=False)
    return end, sum(float(i[3]) for i in items)


def many_lines(p):
    items = [
        ["Pump, compact\nstainless body, sealed\nboxed singly\nbatch 7-C, warranty 12 months", "2", "48.00", "96.00"],
        ["Filter set\nwith spare cartridges and\nhousing clips (4)\nincludes seals\nsize: medium", "3", "9.50", "28.50"],
        [
            "Commissioning\non site, full day\none engineer\nincludes travel within zone 2\ncertificate by post\nwithin 10 days",
            "1",
            "120.00",
            "120.00",
        ],
    ]
    end = p.table(72, 620, WIDTHS, [HEAD], ruled=True, header=True)
    end = p.table(72, end, WIDTHS, items, row_h=72, ruled=False)
    return end, sum(float(i[3]) for i in items)


def overwide(p):
    items = [
        ["Quarterly inspection of all fire doors, inclusive of reports", "1", "640.00", "640.00"],
        ["Door closer, heavy", "2", "35.00", "70.00"],
        ["Signage, set of six", "1", "22.00", "22.00"],
    ]
    end = p.table(72, 620, WIDTHS, [HEAD] + items, ruled=False, header=True)
    return end, sum(float(i[3]) for i in items)


def pdf(pages):
    fonts = [
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>",
    ]
    # 1 catalog, 2 pages, 3-4 fonts, then a page and its contents each.
    first = 5
    kids = " ".join(f"{first + 2 * i} 0 R" for i in range(len(pages)))
    objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Kids [{kids}] /Count {len(pages)} >>".encode(),
    ] + fonts
    for i, p in enumerate(pages):
        stream = "\n".join(p.ops).encode()
        objs.append(
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {first + 2 * i + 1} 0 R "
            "/Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>".encode()
        )
        objs.append(b"<< /Length %d >>\nstream\n" % len(stream) + stream + b"\nendstream")
    out = bytearray(b"%PDF-1.4\n")
    offs = []
    for i, o in enumerate(objs, 1):
        offs.append(len(out))
        out += b"%d 0 obj\n" % i + o + b"\nendobj\n"
    x = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)
    out += b"".join(b"%010d 00000 n \n" % o for o in offs)
    out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, x)
    return bytes(out)


def main():
    blocks = [two_columns, details_below, one_item, figures_at_foot, many_lines, overwide]
    pages = [invoice(2001 + i, b) for i, b in enumerate(blocks)]
    with open(OUT, "wb") as f:
        f.write(pdf(pages))


if __name__ == "__main__":
    main()
