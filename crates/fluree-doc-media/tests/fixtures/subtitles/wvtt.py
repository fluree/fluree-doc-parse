"""Write subs-wvtt.mp4: an MP4 of one WebVTT text track (`wvtt`, ISO/IEC
14496-30), which FFmpeg reads but does not write. Two seconds, English, its
cues the ones `speech.vtt` would hold, a gap (`vtte`) between them.

    python3 subtitles/wvtt.py subs-wvtt.mp4
"""
import struct
import sys


def box(kind: bytes, *parts: bytes) -> bytes:
    body = b"".join(parts)
    return struct.pack(">I", 8 + len(body)) + kind + body


def full(kind: bytes, version: int, flags: int, *parts: bytes) -> bytes:
    return box(kind, struct.pack(">I", (version << 24) | flags), *parts)


def cue(text: str, settings: str = "") -> bytes:
    parts = [box(b"sttg", settings.encode())] if settings else []
    return box(b"vttc", *parts, box(b"payl", text.encode()))


SCALE = 1000
# (duration in ms, sample)
SAMPLES = [
    (200, box(b"vtte")),
    (800, cue("<v Ada Park>Good morning.", "line:0")),
    (100, box(b"vtte")),
    (800, cue("<v Ben Ode>Morning.") + cue("Ready?")),
    (100, box(b"vtte")),
]
DURATION = sum(d for d, _ in SAMPLES)


def movie(mdat_at: int) -> bytes:
    mvhd = full(b"mvhd", 0, 0, struct.pack(">IIII", 0, 0, SCALE, DURATION),
                struct.pack(">IH", 0x00010000, 0x0100), b"\0" * 10,
                struct.pack(">9I", 0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000),
                b"\0" * 24, struct.pack(">I", 2))
    tkhd = full(b"tkhd", 0, 3, struct.pack(">IIIII", 0, 0, 1, 0, DURATION), b"\0" * 8,
                struct.pack(">HHHH", 0, 0, 0, 0),
                struct.pack(">9I", 0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000),
                struct.pack(">II", 0, 0))
    # English: e, n, g as five-bit letters offset by 0x60.
    lang = ((ord("e") - 0x60) << 10) | ((ord("n") - 0x60) << 5) | (ord("g") - 0x60)
    mdhd = full(b"mdhd", 0, 0, struct.pack(">IIII", 0, 0, SCALE, DURATION), struct.pack(">HH", lang, 0))
    hdlr = full(b"hdlr", 0, 0, b"\0" * 4, b"text", b"\0" * 12, b"TextHandler\0")
    wvtt = box(b"wvtt", b"\0" * 6, struct.pack(">H", 1), box(b"vttC", b"WEBVTT"))
    stsd = full(b"stsd", 0, 0, struct.pack(">I", 1), wvtt)
    stts = full(b"stts", 0, 0, struct.pack(">I", len(SAMPLES)),
                *(struct.pack(">II", 1, d) for d, _ in SAMPLES))
    stsc = full(b"stsc", 0, 0, struct.pack(">IIII", 1, 1, len(SAMPLES), 1))
    stsz = full(b"stsz", 0, 0, struct.pack(">II", 0, len(SAMPLES)),
                *(struct.pack(">I", len(s)) for _, s in SAMPLES))
    stco = full(b"stco", 0, 0, struct.pack(">II", 1, mdat_at))
    stbl = box(b"stbl", stsd, stts, stsc, stsz, stco)
    dinf = box(b"dinf", full(b"dref", 0, 0, struct.pack(">I", 1), full(b"url ", 0, 1)))
    minf = box(b"minf", full(b"nmhd", 0, 0), dinf, stbl)
    trak = box(b"trak", tkhd, box(b"mdia", mdhd, hdlr, minf),
               box(b"udta", box(b"name", b"English")))
    return box(b"moov", mvhd, trak)


ftyp = box(b"ftyp", b"isom", struct.pack(">I", 0x200), b"isom", b"iso6", b"mp41")
payload = b"".join(s for _, s in SAMPLES)
# The movie's size does not depend on where the data is.
head = ftyp + movie(0)
data = ftyp + movie(len(head) + 8) + box(b"mdat", payload)
open(sys.argv[1], "wb").write(data)
