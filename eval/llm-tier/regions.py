"""Build the region manifest: every table on a page the trigger flagged.

The population under test is deliberately not "all tables" -- it is the
tables `table::suspect_tables` reports as Fragmented or MergedRows, because
those are the only ones an escalation tier would ever see. Measuring a
model on tables we already read correctly would flatter it against a
baseline that never fires.

    python3 regions.py [doc ...]
"""
import json, os, sys, unicodedata

from common import CORPUS, REGIONS, fdoc, save


def shown(name):
    """`name` as `fdoc` prints it on a terminal (`term.rs` in the CLI):
    each control character and each invisible format character escaped as
    Rust's `char::escape_debug` writes it, every other one as it is."""
    def escaped(c):
        o = ord(c)
        return (unicodedata.category(c) == "Cc"
                or o in (0x061C, 0x180E, 0x200B, 0x200E, 0x200F, 0x2028, 0x2029,
                         0xFEFF)
                or 0x202A <= o <= 0x202E
                or 0x2060 <= o <= 0x2064 or 0x2066 <= o <= 0x206F
                or 0xFFF9 <= o <= 0xFFFB or 0xE0000 <= o <= 0xE007F)
    named = {"\t": "\\t", "\r": "\\r", "\n": "\\n", "\0": "\\0"}
    return "".join(named.get(c, "\\u{%x}" % ord(c)) if escaped(c) else c
                   for c in name)


def corpus_docs():
    """{the name `fdoc triage` prints: the document's stem} for the corpus.

    Escaping is not undone: it is not reversible (a name holding the
    characters `\\u{1b}` prints as one holding an ESC). Each PDF's stem is
    escaped as fdoc escapes it instead, and a printed name looked up."""
    stems = [os.path.splitext(f)[0] for f in os.listdir(CORPUS)
             if os.path.splitext(f)[1].lower() == ".pdf"]
    return {shown(stem): stem for stem in stems}


def flagged_pages():
    """{doc: {page, ...}} from `fdoc triage`, the trigger itself."""
    out = {}
    docs = corpus_docs()
    for ln in fdoc("triage", CORPUS).splitlines():
        parts = ln.split("\t")
        if len(parts) < 3 or parts[1] != "TABLE":
            continue
        pages = set()
        for s in parts[2].split(";"):
            s = s.strip()
            if s.startswith("p"):
                pages.add(int(s[1:].split()[0]))
        if pages:
            out[docs.get(parts[0], parts[0])] = pages
    return out


def tables_on(doc, page):
    """Every doco:Table our own reader emits for that page."""
    txt = fdoc("convert", os.path.join(CORPUS, doc + ".pdf"), "-f", "json",
               "--pages", str(page + 1))
    try:
        els = json.loads(txt)
    except Exception:
        return []
    return [e for e in els if e.get("type") == "doco:Table" and e.get("bbox")]


if __name__ == "__main__":
    only = set(sys.argv[1:])
    regions = []
    for doc, pages in sorted(flagged_pages().items()):
        if only and doc not in only:
            continue
        for page in sorted(pages):
            for e in tables_on(doc, page):
                cells = e.get("cells") or []
                # `elem-00276` is the 1-based id of a 0-based element index;
                # the name carries the index so a crop can be traced back to
                # the element that produced it.
                idx = int(e["id"].split("-")[-1]) - 1
                regions.append({
                    "name": f"{doc}_p{page}_t{idx}", "idx": idx,
                    "doc": doc, "page": page, "bbox": e["bbox"],
                    "rows": len(cells), "cols": max((len(r) for r in cells), default=0),
                    "cells": cells,
                })
        print(f"  {doc}: {len(pages)} flagged pages", flush=True)
    save(regions, REGIONS)
    print(f"wrote {REGIONS}: {len(regions)} tables on "
          f"{len({(r['doc'], r['page']) for r in regions})} pages")
