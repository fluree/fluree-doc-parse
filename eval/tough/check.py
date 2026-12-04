#!/usr/bin/env python3
"""Tough cases: real documents the engine once read wrong, checked so it does
not again.

Each case file names one document and the facts about it that a fix made
true: a row of a table read whole, under the right column names, or a column
name that must not appear. Every document is also held to the offset
contract: each element's string is exactly what its offsets cut from the
text projection, and to the projection contract: each format, read back with
our own reader, says what the element model says (docs/design/conformance.md),
or fails no more ways than the known list for it records.

    eval/tough/check.py                  # every case
    eval/tough/check.py --fetch          # download the public documents first
    eval/tough/check.py nist-sec         # one case, every failure shown
    eval/tough/check.py --fdoc PATH      # another binary
    eval/tough/check.py --conform-update # write the known conformance counts

Public cases live in eval/tough/cases/ and fetch their document from its
publisher, checking it against the SHA-256 the checks were written on.
Cases whose document cannot be published live in eval/tough/private/, which
is not tracked, and name a local path instead. A check marked "open" records
a known failure: it does not fail the run, and the run says when it starts
passing. See eval/tough/README.md.
"""

import argparse
import hashlib
import json
import os
import subprocess
import sys
import urllib.request
from collections import defaultdict
from pathlib import Path

# What `fdoc convert` exits with when a document converted but was read
# short past a limit (pages, memory, notes), not failed.
READ_SHORT = 3

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
DOCS = HERE / "docs"
# Conformance violations known per case, by format and class, until each
# class is fixed: a file per case, so that two changes to two cases' lists
# never meet in one file. The tracked cases' are in `conform-known/`, other
# directories' in a `conform/` of their own, out of the way of their case
# files.
KNOWN = HERE / "conform-known"
# Before the split, each directory kept its cases' lists in one file. A case
# with no file of its own reads its entry there; the file is no longer
# written, and goes once its last entries have files of their own.
SHARED_KNOWN = HERE / "conform-known.json"


def known_path(case):
    d = case["_dir"]
    f = (KNOWN if d == HERE / "cases" else d / "conform") / f"{case['_id']}.json"
    if f == shared_known_path(case):
        raise SystemExit(f"case {case['_id']}: its known list would be the shared file {f}; rename the case")
    return f


def shared_known_path(case):
    d = case["_dir"]
    return SHARED_KNOWN if d == HERE / "cases" else d / "conform" / "known.json"


def known_text(counts):
    return json.dumps(dict(sorted(counts.items())), indent=1, ensure_ascii=False) + "\n"


def norm(s):
    return " ".join(str(s).split())


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load_cases(dirs, only):
    cases = []
    for d in dirs:
        for f in sorted(Path(d).glob("*.json")):
            case = json.loads(f.read_text(encoding="utf-8"))
            case["_id"] = f.stem
            case["_dir"] = f.parent
            if not only or f.stem in only:
                cases.append(case)
    return cases


def document_path(case):
    doc = case["document"]
    if "path" in doc:
        p = Path(doc["path"]).expanduser()
        return p if p.is_absolute() else case["_dir"] / p
    return DOCS / doc["file"]


def fetch(case, path):
    url = case["document"]["url"]
    print(f"fetching {path.name} from {url}")
    req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (fdoc eval)"})
    path.parent.mkdir(parents=True, exist_ok=True)
    with urllib.request.urlopen(req, timeout=60) as r:
        path.write_bytes(r.read())


# Deterministic whatever mode the machine's config names (`--no-escalate`
# only rules out a model, and a config's `mode = "vlm"` would read in `ocr`).
# A variable rather than `--mode`, so a binary from before modes, run as an
# A/B base, still takes the command; a case's own flags (`--ocr-words`) still
# raise the mode they need.
FDOC_ENV = {**os.environ, "FDOC_MODE": "deterministic"}


def convert(fdoc, path, fmt, extra=()):
    run = subprocess.run(
        [fdoc, "convert", str(path), "--no-escalate", "-f", fmt, *extra],
        capture_output=True,
        env=FDOC_ENV,
    )
    # 3: converted, but read short past a limit; what was read is written,
    # and the case's checks say whether it is enough.
    if run.returncode not in (0, READ_SHORT):
        raise subprocess.CalledProcessError(run.returncode, run.args, run.stdout, run.stderr)
    return run.stdout.decode("utf-8")


def convert_args(case):
    """Arguments a case's document is converted with: the OCR word readings
    it names, a directory relative to the case file, read as `--ocr-words`
    reads them. A reading stored with the case reads the same on every
    machine, with no engine or models."""
    words = case["document"].get("ocr_words")
    return ("--ocr-words", str(case["_dir"] / words)) if words else ()


def conform_counts(fdoc, path, extra):
    """The document's conformance violations counted by `format class`, and
    the first of each; None where the binary has no conformance check."""
    try:
        vs = json.loads(convert(fdoc, path, "conform", extra))
    except subprocess.CalledProcessError as e:
        if b"conform" in e.stderr and b"invalid value" in e.stderr:
            return None
        raise
    counts, first = defaultdict(int), {}
    for v in vs:
        k = f"{v['format']} {v['class']}"
        counts[k] += 1
        first.setdefault(k, v.get("detail", ""))
    return dict(counts), first


def conform_check(got, known):
    """Hold a document's conformance counts to its known list: a class may
    fail no more often than it is known to. Returns (ok, detail, fewer)."""
    counts, first = got
    over = {k: (n, known.get(k, 0)) for k, n in counts.items() if n > known.get(k, 0)}
    fewer = {k: (counts.get(k, 0), n) for k, n in known.items() if counts.get(k, 0) < n}
    detail = "; ".join(f"{k}: {n} (known {m}), e.g. {first[k][:80]}" for k, (n, m) in sorted(over.items()))
    return not over, detail or None, fewer


class Reading:
    """A document's DoCO graph and text projection, indexed for the checks."""

    def __init__(self, doco, text, again=None):
        graph = json.loads(doco)["@graph"]
        self.doco = doco
        self.again = again
        self.text = text
        self.nodes = {n["@id"]: n for n in graph}
        self.cells = [n for n in graph if n.get("@type") == "doc:TableCell"]
        # A table's rows are keyed by the first part of the table they belong
        # to, so a table the page break split reads as one. A cell under no
        # column name is keyed by its column, `#0`.
        self.rows = defaultdict(dict)
        for t in (n for n in graph if n.get("@type") == "doco:Table"):
            first = t
            while first.get("doc:continues") in self.nodes:
                first = self.nodes[first["doc:continues"]]
            for cid in t.get("po:contains", []):
                c = self.nodes.get(cid, {})
                if c.get("@type") != "doc:TableCell":
                    continue
                key = (first["@id"], c["doc:rowIndex"])
                name = c.get("doc:columnHeader", f"#{c['doc:columnIndex']}")
                # Columns can share a name; an empty cell, a cell too, keeps
                # the value one of them holds.
                value = norm(c["doc:cellValue"])
                if value or norm(name) not in self.rows[key]:
                    self.rows[key][norm(name)] = value
        # Each section as (its title, its level, the title of the section
        # directly holding it), titles exactly as their `nif:isString`.
        title = lambda s: self.nodes.get(s.get("po:containsAsHeader"), {}).get("nif:isString")
        sections = [n for n in graph if n.get("@type") == "doco:Section"]
        held_by = {c: s for s in sections for c in s.get("po:contains", [])}
        self.sections = [
            (title(s), s.get("doc:sectionLevel"), title(held_by[s["@id"]]) if s["@id"] in held_by else None)
            for s in sections
        ]
        # The title of the section each element falls in, through any list
        # or figure that holds it.
        parent = {c: n["@id"] for n in graph for c in n.get("po:contains", [])}

        def section_of(eid):
            seen = set()
            while eid in parent and eid not in seen:
                seen.add(eid)
                eid = parent[eid]
                if self.nodes[eid].get("@type") == "doco:Section":
                    return title(self.nodes[eid])
            return None

        self.section_of = section_of
        # Each list's items, their strings in order.
        self.lists = [
            [self.nodes.get(c, {}).get("nif:isString") for c in n.get("po:contains", [])]
            for n in graph
            if n.get("@type") == "doco:List"
        ]
        # Each list nested in an item, under that item's string: the items
        # of every list the item contains.
        self.nested = defaultdict(list)
        for n in graph:
            for c in n.get("po:contains", []):
                sub = self.nodes.get(c, {})
                if n.get("doc:xhtmlTag") == "li" and sub.get("@type") == "doco:List":
                    self.nested[n.get("nif:isString", "")].append(
                        [self.nodes.get(k, {}).get("nif:isString") for k in sub.get("po:contains", [])]
                    )
        # Each page's printed number, by its place in the file from 1.
        pages = next((n["doc:pages"]["@value"] for n in graph if "doc:pages" in n), [])
        self.folios = {p["pageIndex"] + 1: p.get("folio") for p in pages}
        # The lines read as running text: heads and feet the pages repeat,
        # kept out of the body and listed once on the document.
        running = next((n["doc:runningText"] for n in graph if "doc:runningText" in n), [])
        if isinstance(running, dict):
            running = running.get("@value", [])
        self.running = [norm(t) for t in running]

    def offsets(self):
        """Elements whose string is not what their offsets cut."""
        bad = []
        for n in self.nodes.values():
            if "nif:beginIndex" not in n:
                continue
            b, e = int(n["nif:beginIndex"]), int(n["nif:endIndex"])
            want = n.get("nif:isString", n.get("doc:cellValue"))
            if want is not None and want != self.text[b:e]:
                bad.append(f"{n['@id']}: {want[:40]!r} vs {self.text[b:e][:40]!r}")
        return bad

    def has_row(self, want):
        want = {norm(k): norm(v) for k, v in want.items()}
        return any(all(row.get(k) == v for k, v in want.items()) for row in self.rows.values())

    def nearest_rows(self, want, n=2):
        want = {norm(k): norm(v) for k, v in want.items()}
        score = lambda row: sum(row.get(k) == v for k, v in want.items())
        return sorted(self.rows.values(), key=score, reverse=True)[:n]


def run_check(check, reading):
    """(passed, detail) for one check."""
    if "row" in check:
        ok = reading.has_row(check["row"])
        return ok, None if ok else f"nearest rows: {reading.nearest_rows(check['row'])}"
    if "no_row" in check:
        ok = not reading.has_row(check["no_row"])
        return ok, None if ok else "the row is there"
    if "cell" in check:
        # A cell with each of these: its value and, where given, the names
        # it carries.
        keys = {"value": "doc:cellValue", "column": "doc:columnHeader", "row": "doc:rowHeader", "section": "doc:sectionLabel"}
        want = {keys[k]: norm(v) for k, v in check["cell"].items()}
        ok = any(all(norm(c.get(k, "")) == v for k, v in want.items()) for c in reading.cells)
        return ok, None if ok else "no such cell"
    if "columns" in check:
        # The table holding a cell of this value has exactly this many
        # columns: its cells' `doc:columnIndex` run 0..count-1.
        want = check["columns"]
        found = []
        for t in (n for n in reading.nodes.values() if n.get("@type") == "doco:Table"):
            cells = [reading.nodes.get(c, {}) for c in t.get("po:contains", [])]
            cells = [c for c in cells if c.get("@type") == "doc:TableCell"]
            if any(norm(c.get("doc:cellValue", "")) == norm(want["with"]) for c in cells):
                found.append(sorted({c["doc:columnIndex"] for c in cells}))
        ok = any(idx == list(range(want["count"])) for idx in found)
        return ok, None if ok else f"column indexes {found}"
    if "continues" in check and "paragraph" in check["continues"]:
        # The paragraph holding `paragraph` carries on, through
        # `doc:continues`, the paragraph holding `from`: a paragraph a page
        # break cut, read as one.
        want = check["continues"]
        has = lambda n, t: norm(t) in norm(n.get("nif:isString", ""))
        paras = [n for n in reading.nodes.values() if n.get("@type") == "doco:Paragraph"]
        for p in (p for p in paras if has(p, want["paragraph"])):
            seen, part = set(), p
            while part.get("doc:continues") and part.get("@id") not in seen:
                seen.add(part.get("@id"))
                part = reading.nodes.get(part["doc:continues"], {})
                if has(part, want["from"]):
                    return True, None
        return False, "not carried on from that paragraph"
    if "no_continues" in check:
        # No paragraph carries on the one whose text is `from` (or, with
        # `"match": "opens"`, opens on it): what a page break left at a
        # page's foot that no paragraph runs on from, a folio, a label, a
        # caption.
        want = check["no_continues"]
        exact = want.get("match", "exact") == "exact"
        is_from = lambda n: (
            norm(n.get("nif:isString", "")) == norm(want["from"])
            if exact
            else norm(n.get("nif:isString", "")).startswith(norm(want["from"]))
        )
        froms = {n.get("@id") for n in reading.nodes.values() if n.get("@type") == "doco:Paragraph" and is_from(n)}
        if not froms:
            return False, "no such paragraph"
        on = [n for n in reading.nodes.values() if n.get("doc:continues") in froms]
        return not on, None if not on else f"carried on by {norm(on[0].get('nif:isString', ''))[:60]!r}"
    if "continues" in check:
        # The table holding a cell of value `cell` carries on, through
        # `doc:continues`, the table holding a cell of value `from`: a table
        # a page break split, read as one.
        want = check["continues"]

        def holds(t, value):
            return any(
                norm(reading.nodes.get(c, {}).get("doc:cellValue", "")) == norm(value)
                for c in t.get("po:contains", [])
            )

        tables = [n for n in reading.nodes.values() if n.get("@type") == "doco:Table"]
        for t in (t for t in tables if holds(t, want["cell"])):
            seen, part = set(), t
            while part.get("doc:continues") and part.get("@id") not in seen:
                seen.add(part.get("@id"))
                part = reading.nodes.get(part["doc:continues"], {})
                if holds(part, want["from"]):
                    return True, None
        return False, "not carried on from that table"
    if "no_table" in check:
        # No table on this page (its place in the file, from 1): a picture
        # whose drawing is no table's ruling, a diagram's boxes or a
        # screen's frames, reads as no table.
        page = check["no_table"]["page"] - 1
        found = [
            n for n in reading.nodes.values()
            if n.get("@type") == "doco:Table" and n.get("doc:pageIndex") == page
        ]
        return not found, None if not found else f"{len(found)} table(s) on the page"
    if "running" in check:
        # A line read as running text, exactly `count` times where one is
        # given: `0` for a body line that must not be taken.
        hits = reading.running.count(norm(check["running"]))
        ok = hits == check["count"] if "count" in check else hits > 0
        return ok, None if ok else f"running text: {reading.running}"
    if "text" in check:
        # Where a count is given, exactly that many times: a line kept once
        # fails as surely by coming back on every page as by going.
        hits = norm(reading.text).count(norm(check["text"]))
        ok = hits == check["count"] if "count" in check else hits > 0
        return ok, None if ok else f"{hits} times in the text projection"
    if "md_text" in check:
        # In the Markdown, where a span is written once: text a span hides
        # is lost there, and found in the text projection all the same.
        hits = norm(reading.md()).count(norm(check["md_text"]))
        ok = hits == check["count"] if "count" in check else hits > 0
        return ok, None if ok else f"{hits} times in the Markdown"
    if "no_text" in check:
        hits = norm(reading.text).count(norm(check["no_text"]))
        return hits == 0, None if hits == 0 else f"{hits} times in the text projection"
    if "element" in check:
        # An element of this type with exactly this string, line breaks and
        # all, and where given, this evidence: what the text projection's
        # runs of whitespace cannot tell apart, a heading from the line under
        # it, or a header from the body.
        # Where a count is given, exactly that many: zero for a reading that
        # must be gone, such as a link cut short at a line break.
        want = check["element"]
        hits = sum(
            n.get("@type") == want.get("type", n.get("@type"))
            and n.get("nif:isString", "") == want.get("text", n.get("nif:isString", ""))
            and n.get("doc:evidence") == want.get("evidence", n.get("doc:evidence"))
            for n in reading.nodes.values()
        )
        ok = hits == check["count"] if "count" in check else hits > 0
        return ok, None if ok else f"{hits} such elements"
    if "list" in check:
        # One list holding all these items, by their strings: a list carried
        # on past what the page sets between its items, not parted in two.
        want = check["list"]["holds"]
        ok = any(all(w in items for w in want) for items in reading.lists)
        if ok:
            return True, None
        parts = [items for items in reading.lists if any(w in items for w in want)]
        return False, f"in {len(parts)} lists"
    if "nested" in check:
        # A list nested in an item whose string begins with `under`, holding
        # all these items: a sub-list set under its parent's text.
        want = check["nested"]
        lists = [
            items
            for item, subs in reading.nested.items()
            if item.startswith(want["under"])
            for items in subs
        ]
        ok = any(all(w in items for w in want["holds"]) for items in lists)
        return ok, None if ok else f"{len(lists)} lists nested under it"
    if "no_column_header" in check:
        # Anywhere in the name: under a stacked header a row read as header
        # is one label in a path (`A / B / C`).
        name = norm(check["no_column_header"])
        hits = [c["doc:columnHeader"] for c in reading.cells if name in norm(c.get("doc:columnHeader", ""))]
        return not hits, None if not hits else f"{len(hits)} cells, e.g. {hits[0]!r}"
    if "section" in check:
        # A section headed by exactly this title and, where given, at this
        # level and directly inside the section with this title: the outline
        # a document shows, which no single element states.
        want = check["section"]
        ok = any(
            t == want["title"]
            and level == want.get("level", level)
            and within == want.get("within", within)
            for t, level, within in reading.sections
        )
        if ok:
            return True, None
        near = [s for s in reading.sections if s[0] == want["title"]]
        return False, f"as (title, level, within): {near[:2]}" if near else "no section has this title"
    if "under" in check:
        # An element with exactly this string in the section with this
        # title: what a reader takes the text to be about. A table cell is
        # matched by its value, and is in its table's section.
        want = check["under"]
        found = [
            reading.section_of(i)
            for i, n in reading.nodes.items()
            if n.get("nif:isString", n.get("doc:cellValue")) == want["text"]
            and n.get("@type") != "doco:SectionTitle"
        ]
        ok = want["section"] in found
        return ok, None if ok else f"in sections {found[:3]}" if found else "no element has this string"
    if "folio" in check:
        # The page, by its place in the file from 1, carries this printed
        # number, or none where `value` is null: what a reader reassembling
        # the pages goes by.
        want = check["folio"]
        got = reading.folios.get(want["page"])
        return got == want["value"], None if got == want["value"] else f"folio {got!r}"
    if "no_section" in check:
        # No section headed by a title that begins with this: a line that
        # must stay text, wherever and however often it occurs.
        hits = [s[0] for s in reading.sections if (s[0] or "").startswith(check["no_section"])]
        return not hits, None if not hits else f"{len(hits)} sections, e.g. {hits[0]!r}"
    if "same_every_run" in check:
        # The same DoCO, byte for byte, from this many more runs of one
        # binary: what a build gives for a document is all a diff between
        # two builds can rest on.
        runs = [reading.again() for _ in range(check["same_every_run"])]
        differ = sum(r != reading.doco for r in runs)
        return differ == 0, None if differ == 0 else f"{differ} of {len(runs)} runs differ from the first"
    raise SystemExit(f"unknown check kind in {check.get('id')}: {sorted(check)}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("cases", nargs="*", help="case ids (file stems) to run; default all")
    ap.add_argument("--fdoc", default=str(ROOT / "target" / "release" / "fdoc"))
    ap.add_argument("--fetch", action="store_true", help="download missing public documents")
    ap.add_argument("--dir", action="append", default=[], help="another directory of case files")
    ap.add_argument(
        "--conform-update",
        action="store_true",
        help="write each case's conformance counts to its known list",
    )
    args = ap.parse_args()

    dirs = [HERE / "cases"]
    if (HERE / "private").is_dir():
        dirs.append(HERE / "private")
    dirs += [Path(d) for d in args.dir]
    cases = load_cases(dirs, set(args.cases))
    if not cases:
        raise SystemExit("no cases found")

    shared_files = {}

    def shared_for(case):
        f = shared_known_path(case)
        if f not in shared_files:
            shared_files[f] = json.loads(f.read_text()) if f.is_file() else {}
        return shared_files[f]

    def known_for(case):
        f = known_path(case)
        if f.is_file():
            return json.loads(f.read_text())
        return shared_for(case).get(case["_id"], {})

    # Known lists written or removed by --conform-update.
    wrote, removed = [], []

    def update_known(case, counts, now):
        """Write a case's counts to its own file where they differ from what
        it reads now, or where it has a file already. A case with none needs
        no file, unless the shared file lists some for it: an empty file of
        its own then says it has none."""
        f = known_path(case)
        if not f.is_file() and counts == now:
            return
        if counts or case["_id"] in shared_for(case):
            text = known_text(counts)
            if not f.is_file() or f.read_text() != text:
                f.parent.mkdir(parents=True, exist_ok=True)
                f.write_text(text)
                wrote.append(f)
        elif f.is_file():
            f.unlink()
            removed.append(f)

    failed = missing = opened = fixed = passed = 0
    for case in cases:
        path = document_path(case)
        doc = case["document"]
        if not path.is_file() and args.fetch and "url" in doc:
            fetch(case, path)
        if not path.is_file():
            hint = " (run with --fetch)" if "url" in doc else ""
            print(f"MISSING {case['_id']}: {path}{hint}")
            missing += 1
            continue
        if doc.get("sha256") and sha256(path) != doc["sha256"]:
            print(f"note    {case['_id']}: {path.name} differs from the copy these checks were written on")
        extra = convert_args(case)
        again = lambda: convert(args.fdoc, path, "doco", extra)
        reading = Reading(again(), convert(args.fdoc, path, "text", extra), again)
        # The Markdown, read once and only for a check that asks for it.
        markdown = {}

        def md(path=path, extra=extra):
            if "md" not in markdown:
                markdown["md"] = convert(args.fdoc, path, "md", extra)
            return markdown["md"]

        reading.md = md

        results = []
        bad = reading.offsets()
        offsets = {"id": "offsets", "issue": "an element's string is not what its offsets cut from the text"}
        results.append((offsets, not bad, f"{len(bad)} elements, e.g. {bad[:2]}" if bad else None))
        for check in case["checks"]:
            ok, detail = run_check(check, reading)
            results.append((check, ok, detail))
        got = conform_counts(args.fdoc, path, extra)
        shrunk = None
        if got is not None:
            known = known_for(case)
            if args.conform_update:
                update_known(case, got[0], known)
                known = got[0]
            ok, detail, fewer = conform_check(got, known)
            conform = {"id": "conform", "issue": "a projection, read back, says other than the element model"}
            results.append((conform, ok, detail))
            if fewer and not args.conform_update:
                shrunk = ", ".join(f"{k} {n} (known {m})" for k, (n, m) in sorted(fewer.items()))

        lines = []
        for check, ok, detail in results:
            is_open = check.get("status") == "open"
            if ok and is_open:
                fixed += 1
                lines.append(f"  NOW PASSES {check['id']}: mark it fixed")
            elif ok:
                passed += 1
            elif is_open:
                opened += 1
                lines.append(f"  open       {check['id']}")
            else:
                failed += 1
                lines.append(f"  FAIL       {check['id']}: {check.get('issue', '')}")
                if detail:
                    lines.append(f"             {detail}")
        if shrunk:
            lines.append(f"  conform    fewer than known: {shrunk}; run --conform-update")
        status = "FAIL" if any(l.startswith("  FAIL") for l in lines) else "ok"
        print(f"{status:7} {case['_id']} ({len(results)} checks)")
        for l in lines:
            print(l)

    shown = lambda f: f.relative_to(HERE) if f.is_relative_to(HERE) else f
    for f in wrote:
        print(f"wrote   {shown(f)}")
    for f in removed:
        print(f"removed {shown(f)}")
    print(
        f"\n{passed} passed, {failed} failed, {opened} open, {fixed} open now passing, "
        f"{missing} documents missing"
    )
    sys.exit(1 if failed or missing else 0)


if __name__ == "__main__":
    main()
