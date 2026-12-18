"""Write subs-apple.mov: a QuickTime movie whose subtitle tracks are tagged as
Apple's QuickTime File Format specification says (checked 2026-12-18), its
boxes written one by one, as no tool here writes them:

- every track's language as an extended language tag (`elng`, a full box
  holding a NULL-terminated BCP 47 tag, a peer of `mdhd` in `mdia`), the
  `mdhd` code the most compatible one (`eng`), or `und` for the sound,
  so that only `elng` says its language;
- the subtitle tracks are `sbtl` media of `tx3g` samples;
- the regular track (2) is for the hard of hearing by its media
  characteristic tags (`tagc` in the track's `udta`: no version, no
  terminating NULL), and names its forced-only pair by a `forc` track
  reference;
- the forced-only track (3) says only that some samples are forced
  (display flags `0x40000000`), each of its samples carrying a `frcd`
  extension, and is not enabled, as the alternate-group rules ask.

    python3 subtitles/apple.py subs-apple.mov
"""
import struct
import sys


def box(kind: bytes, *parts: bytes) -> bytes:
    body = b"".join(parts)
    return struct.pack(">I", 8 + len(body)) + kind + body


def full(kind: bytes, version: int, flags: int, *parts: bytes) -> bytes:
    return box(kind, struct.pack(">I", (version << 24) | flags), *parts)


def packed(code: str) -> int:
    return sum((ord(c) - 0x60) << (10 - 5 * i) for i, c in enumerate(code))


def sample(text: str, forced: bool = False) -> bytes:
    data = text.encode()
    return struct.pack(">H", len(data)) + data + (box(b"frcd") if forced else b"")


SCALE, DURATION = 1000, 2000
MATRIX = struct.pack(">9I", 0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000)
# (track ID, handler, mdhd code, tkhd flags, display flags, samples: (ms, bytes))
TRACKS = [
    (1, b"soun", "und", 3, None, []),
    (2, b"sbtl", "eng", 3, 0, [
        (200, sample("")),
        (800, sample("Good morning.")),
        (100, sample("")),
        (800, sample("[door closes] Morning.")),
        (100, sample("")),
    ]),
    (3, b"sbtl", "eng", 2, 0x40000000, [
        (500, sample("")),
        (400, sample("EXIT", forced=True)),
        (1100, sample("")),
    ]),
]


def trak(track_id, handler, code, flags, display, samples, at):
    tkhd = full(b"tkhd", 0, flags, struct.pack(">IIIII", 0, 0, track_id, 0, DURATION),
                b"\0" * 8, struct.pack(">HHHH", 0, 2 if handler == b"sbtl" else 1,
                                       0x100 if handler == b"soun" else 0, 0),
                MATRIX, struct.pack(">II", 0, 0))
    mdhd = full(b"mdhd", 0, 0, struct.pack(">IIII", 0, 0, SCALE, DURATION),
                struct.pack(">HH", packed(code), 0))
    elng = full(b"elng", 0, 0, b"en-US\0")
    hdlr = full(b"hdlr", 0, 0, b"mhlr", handler, b"\0" * 12, b"\0")
    if handler == b"soun":
        entry = box(b"sowt", b"\0" * 6, struct.pack(">H", 1), b"\0" * 8,
                    struct.pack(">HHHHI", 1, 16, 0, 0, 8000 << 16))
    else:
        entry = box(b"tx3g", b"\0" * 6, struct.pack(">H", 1), struct.pack(">I", display),
                    b"\x01\xff", b"\0" * 4, b"\0" * 8,
                    struct.pack(">HHHBB", 0, 0, 1, 0, 18), b"\xff" * 4,
                    box(b"ftab", struct.pack(">HHB", 1, 1, 9), b"Helvetica"))
    stsd = full(b"stsd", 0, 0, struct.pack(">I", 1), entry)
    stts = full(b"stts", 0, 0, struct.pack(">I", len(samples)),
                *(struct.pack(">II", 1, d) for d, _ in samples))
    stsc = full(b"stsc", 0, 0, struct.pack(">I", 1 if samples else 0),
                *([struct.pack(">III", 1, len(samples), 1)] if samples else []))
    stsz = full(b"stsz", 0, 0, struct.pack(">II", 0, len(samples)),
                *(struct.pack(">I", len(s)) for _, s in samples))
    stco = full(b"stco", 0, 0, struct.pack(">I", 1 if samples else 0),
                *([struct.pack(">I", at)] if samples else []))
    header = full(b"smhd", 0, 0, b"\0" * 4) if handler == b"soun" else full(b"nmhd", 0, 0)
    dinf = box(b"dinf", full(b"dref", 0, 0, struct.pack(">I", 1), full(b"alis", 0, 1)))
    minf = box(b"minf", header, dinf, box(b"stbl", stsd, stts, stsc, stsz, stco))
    parts = [tkhd]
    if track_id == 2:
        parts.append(box(b"tref", box(b"forc", struct.pack(">I", 3))))
    parts.append(box(b"mdia", mdhd, elng, hdlr, minf))
    if track_id == 2:
        parts.append(box(b"udta",
                         box(b"tagc", b"public.accessibility.transcribes-spoken-dialog"),
                         box(b"tagc", b"public.accessibility.describes-music-and-sound")))
    return box(b"trak", *parts)


def movie(mdat_at: int) -> bytes:
    mvhd = full(b"mvhd", 0, 0, struct.pack(">IIII", 0, 0, SCALE, DURATION),
                struct.pack(">IH", 0x00010000, 0x0100), b"\0" * 10, MATRIX, b"\0" * 24,
                struct.pack(">I", len(TRACKS) + 1))
    traks, at = [], mdat_at
    for t in TRACKS:
        traks.append(trak(*t, at))
        at += sum(len(s) for _, s in t[5])
    return box(b"moov", mvhd, *traks)


ftyp = box(b"ftyp", b"qt  ", struct.pack(">I", 0x200), b"qt  ")
payload = b"".join(s for t in TRACKS for _, s in t[5])
head = ftyp + movie(0)
open(sys.argv[1], "wb").write(ftyp + movie(len(head) + 8) + box(b"mdat", payload))
