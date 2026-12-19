"""Rewrite a Matroska file so that its SubRip track's blocks are stored by
header stripping (ContentCompAlgo 3), as no muxer writes a text track today.

    python3 strip.py IN.mkv OUT.mkv

Every block of the first `S_TEXT/UTF8` track must open with the same bytes
(the cues of `italic.srt` all open with `<i>`): those bytes are taken off
each block and written once, as the track's `ContentCompSettings`. The
segment is written anew around the changed elements, its sizes counted
again; its `SeekHead`, `Cues` and `Void` elements, which point at byte
offsets that no longer hold, are left out (all three are optional). A
reader that undoes header stripping, FFmpeg's, reads the cues back whole.
"""

import sys

SEGMENT, TRACKS, TRACK_ENTRY, CLUSTER, BLOCK_GROUP = 0x18538067, 0x1654AE6B, 0xAE, 0x1F43B675, 0xA0
BLOCK, SIMPLE_BLOCK, TRACK_NUMBER, CODEC_ID = 0xA1, 0xA3, 0xD7, 0x86
DROPPED = {0x114D9B74, 0x1C53BB6B, 0xEC}
MASTERS = {SEGMENT, TRACKS, TRACK_ENTRY, CLUSTER, BLOCK_GROUP}


def vint(data, at):
    """A variable-size integer at `at`: (value with its marker, value, length)."""
    first = data[at]
    n = 8 - first.bit_length() + 1
    raw = int.from_bytes(data[at:at + n], "big")
    return raw, raw & ((1 << (7 * n)) - 1), n


def elements(data, at, end):
    while at < end:
        ident, _, n = vint(data, at)
        _, size, m = vint(data, at + n)
        body = at + n + m
        yield ident, data[body:body + size]
        at = body + size


def size(n):
    for length in range(1, 9):
        if n < (1 << (7 * length)) - 1:
            return ((1 << (7 * length)) | n).to_bytes(length, "big")
    raise ValueError(n)


def el(ident, body):
    return ident.to_bytes((ident.bit_length() + 7) // 8, "big") + size(len(body)) + body


def uint(ident, n):
    return el(ident, n.to_bytes(max(1, (n.bit_length() + 7) // 8), "big"))


def track_of(block):
    _, number, n = vint(block, 0)
    return number, n + 3


def main(src, dst):
    data = open(src, "rb").read()
    head = next(elements(data, 0, len(data)))
    segment_at = len(el(head[0], head[1]))
    seg_id, segment = next(elements(data, segment_at, len(data)))
    assert seg_id == SEGMENT
    tracks = [dict(elements(t, 0, len(t)))
              for i, b in elements(segment, 0, len(segment)) if i == TRACKS
              for j, t in elements(b, 0, len(b)) if j == TRACK_ENTRY]
    srt = next(t for t in tracks if t.get(CODEC_ID, b"").rstrip(b"\0") == b"S_TEXT/UTF8")
    number = int.from_bytes(srt[TRACK_NUMBER], "big")
    frames = []

    def walk(body, collect):
        for ident, part in elements(body, 0, len(body)):
            if ident in MASTERS:
                walk(part, collect)
            elif ident in (BLOCK, SIMPLE_BLOCK) and track_of(part)[0] == number:
                collect.append(part[track_of(part)[1]:])

    walk(segment, frames)
    prefix = frames[0]
    for f in frames:
        while not f.startswith(prefix):
            prefix = prefix[:-1]
    assert prefix, "the blocks share no opening bytes"

    def rewrite(ident, body):
        if ident in DROPPED:
            return b""
        if ident == TRACK_ENTRY and dict(elements(body, 0, len(body))).get(TRACK_NUMBER) == srt[TRACK_NUMBER]:
            compression = el(0x5034, uint(0x4254, 3) + el(0x4255, prefix))
            encoding = el(0x6240, uint(0x5031, 0) + uint(0x5032, 1) + uint(0x5033, 0) + compression)
            return el(ident, body + el(0x6D80, encoding))
        if ident in MASTERS:
            return el(ident, b"".join(rewrite(i, p) for i, p in elements(body, 0, len(body))))
        if ident in (BLOCK, SIMPLE_BLOCK) and track_of(body)[0] == number:
            at = track_of(body)[1]
            return el(ident, body[:at] + body[at + len(prefix):])
        return el(ident, body)

    open(dst, "wb").write(data[:segment_at] + rewrite(SEGMENT, segment))
    print(f"track {number}: {len(frames)} blocks, {prefix!r} stripped")


if __name__ == "__main__":
    main(*sys.argv[1:3])
