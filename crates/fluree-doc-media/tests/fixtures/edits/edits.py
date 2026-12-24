"""Writes an MP4 again with another edit list: `edits.py IN OUT FROM-TO…`,
in seconds of what IN shows, each stretch played after the one before. The
movie box must come after the samples, as FFmpeg writes it by default."""
import struct
import sys


def boxes(b):
    at = 0
    while at + 8 <= len(b):
        size = struct.unpack(">I", b[at : at + 4])[0]
        yield b[at + 4 : at + 8], b[at + 8 : at + size]
        at += size


def box(kind, body):
    return struct.pack(">I", len(body) + 8) + kind + body


def scale(full):
    return struct.unpack(">I", full[20:24] if full[0] else full[12:16])[0]


def track(trak, movie, edits):
    parts = dict(boxes(trak))
    media = scale(dict(boxes(parts[b"mdia"]))[b"mdhd"])
    old = dict(boxes(parts.get(b"edts", b""))).get(b"elst")
    start = struct.unpack(">i", old[12:16])[0] if old else 0
    elst = struct.pack(">II", 0, len(edits))
    for a, b in edits:
        elst += struct.pack(">IiI", round((b - a) * movie), start + round(a * media), 1 << 16)
    out = b""
    for kind, body in boxes(trak):
        if kind != b"edts":
            out += box(kind, body)
        if kind == b"tkhd":
            out += box(b"edts", box(b"elst", elst))
    return out


source, target, *spans = sys.argv[1:]
edits = [tuple(map(float, s.split("-"))) for s in spans]
out = b""
for kind, body in boxes(open(source, "rb").read()):
    if kind == b"moov":
        movie = scale(dict(boxes(body))[b"mvhd"])
        lasts = round(sum(b - a for a, b in edits) * movie)
        new = b""
        for k, b in boxes(body):
            if k == b"mvhd":
                b = b[:16] + struct.pack(">I", lasts) + b[20:]
            new += box(k, track(b, movie, edits) if k == b"trak" else b)
        body = new
    out += box(kind, body)
open(target, "wb").write(out)
