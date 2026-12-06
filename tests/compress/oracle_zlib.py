#!/usr/bin/env python3
"""Fixtures for tests/compress/t_zlib.m31, and the answers, from Python's zlib.

    python3 -I tests/compress/oracle_zlib.py <dir>

writes one file per case into <dir> and prints, sorted by name, the line the
m31 program must print for it:

    <name> ok <octets> <sha256> <adler32> <crc32> <used>
    <name> err

`<name>.z` is a zlib stream (RFC 1950), read with `zlib.decompress`;
`<name>.raw` is a raw DEFLATE stream (RFC 1951), read with `zlib.inflate_at`
from offset 0, so `<used>` is how many input octets the stream occupied
(`-` for a zlib stream). A name that starts `limit<N>-` is decoded with
`limit: N`, and the oracle's answer is `err` if the output is longer.

The adler32 and crc32 columns are of the OUTPUT, so every decoded fixture is
also a check of `zlib.adler32` and `crc32.sum` against Python's.

Most good cases are zlib's own output at several levels, which covers stored,
fixed and dynamic blocks the way real encoders mix them. A few are built by
hand with the bit writer, because zlib will not emit them on demand: a
fixed-Huffman block, a fixed block with a match, a hand-made stored block,
and the refusals (wrong NLEN, reserved block type, bad counts).
"""
import hashlib
import os
import random
import sys
import zlib


class BitWriter:
    """DEFLATE's bit order: header fields low bit first, Huffman codes high
    bit first. RFC 1951 §3.1.1."""

    def __init__(self):
        self.out = bytearray()
        self.cur = 0
        self.n = 0

    def bits(self, v, n):
        for i in range(n):
            self.cur |= ((v >> i) & 1) << self.n
            self.n += 1
            if self.n == 8:
                self.out.append(self.cur)
                self.cur = 0
                self.n = 0

    def code(self, v, n):
        for i in range(n - 1, -1, -1):
            self.bits((v >> i) & 1, 1)

    def align(self):
        if self.n:
            self.out.append(self.cur)
            self.cur = 0
            self.n = 0

    def done(self):
        self.align()
        return bytes(self.out)


def fixed_literal(w, byte):
    """RFC 1951 §3.2.6's fixed literal/length code."""
    if byte < 144:
        w.code(0x30 + byte, 8)
    else:
        w.code(0x190 + byte - 144, 9)


def wrap(deflate, payload, cmf=0x78, flg=0x01, adler=None):
    a = zlib.adler32(payload) & 0xFFFFFFFF if adler is None else adler
    return bytes([cmf, flg]) + deflate + a.to_bytes(4, "big")


def raw_deflate(payload, level=-1, strategy=zlib.Z_DEFAULT_STRATEGY):
    c = zlib.compressobj(level, zlib.DEFLATED, -15, 8, strategy)
    return c.compress(payload) + c.flush()


def build():
    """Every case, as (file name, stream)."""
    rng = random.Random(31)
    cases = []

    def z(name, stream):
        cases.append((name + ".z", stream))

    def r(name, stream):
        cases.append((name + ".raw", stream))

    text = b"the quick brown fox jumps over the lazy dog\n" * 300
    big = b"".join(b"line %d of a file that compresses\n" % i for i in range(60000))
    noise = rng.randbytes(65536)

    # --- zlib streams, from zlib ---------------------------------------------
    z("empty", zlib.compress(b""))
    z("abc", zlib.compress(b"abc"))
    z("onebyte", zlib.compress(b"\x00"))
    z("allbytes", zlib.compress(bytes(range(256))))
    z("text-dynamic", zlib.compress(text, 9))
    z("run", zlib.compress(b"a" * 5000, 9))
    # A match whose distance is shorter than its length: how DEFLATE spells
    # a repeat, and the case a block copy gets wrong.
    z("overlap", zlib.compress(b"abc" * 4000, 9))
    z("stored", zlib.compress(rng.randbytes(1000), 0))
    # Over 65535 octets, so it is several stored blocks and not one.
    z("stored-multi", zlib.compress(b"x" * 200000, 0))
    z("incompressible", zlib.compress(noise, 9))
    z("big", zlib.compress(big, 6))
    # Z_FIXED forces fixed-Huffman blocks from zlib itself.
    c = zlib.compressobj(9, zlib.DEFLATED, 15, 8, zlib.Z_FIXED)
    z("fixed-zlib", c.compress(text) + c.flush())
    # Z_HUFFMAN_ONLY: dynamic blocks with literals and no matches.
    c = zlib.compressobj(9, zlib.DEFLATED, 15, 8, zlib.Z_HUFFMAN_ONLY)
    z("huffman-only", c.compress(text) + c.flush())
    # Several blocks of mixed kinds in one stream: a full flush between
    # pieces ends a block, and the levels change the kind.
    c = zlib.compressobj(6)
    mixed = c.compress(text) + c.flush(zlib.Z_FULL_FLUSH)
    mixed += c.compress(noise[:5000]) + c.flush(zlib.Z_FULL_FLUSH)
    mixed += c.compress(big[:30000]) + c.flush()
    z("mixed-blocks", mixed)

    # --- hand-built zlib streams ---------------------------------------------
    w = BitWriter()
    w.bits(1, 1)          # final block
    w.bits(1, 2)          # fixed Huffman
    for b in b"fixed-huffman block, literals only":
        fixed_literal(w, b)
    w.code(0, 7)          # end of block
    z("fixed-byhand", wrap(w.done(), b"fixed-huffman block, literals only"))

    # A fixed block with a match: literal 'a', then length 3 distance 1.
    w = BitWriter()
    w.bits(1, 1)
    w.bits(1, 2)
    fixed_literal(w, ord("a"))
    w.code(1, 7)          # length symbol 257 -> length 3
    w.code(0, 5)          # distance symbol 0 -> distance 1
    w.code(0, 7)
    z("fixed-match", wrap(w.done(), b"aaaa"))

    w = BitWriter()
    w.bits(1, 1)
    w.bits(0, 2)
    w.align()
    body = b"stored by hand"
    w.out += len(body).to_bytes(2, "little")
    w.out += (len(body) ^ 0xFFFF).to_bytes(2, "little")
    w.out += body
    z("stored-byhand", wrap(w.done(), body))

    # --- raw DEFLATE streams, as a zip entry holds them ---------------------
    r("raw-empty", raw_deflate(b""))
    r("raw-text", raw_deflate(text, 9))
    r("raw-stored", raw_deflate(rng.randbytes(3000), 0))
    r("raw-stored-multi", raw_deflate(b"y" * 140000, 0))
    r("raw-fixed", raw_deflate(text, 9, zlib.Z_FIXED))
    r("raw-big", raw_deflate(big, 1))
    r("raw-noise", raw_deflate(noise, 6))
    # Trailing octets after the stream: inflate stops at end-of-block and
    # `used` says where; zip entries and packfiles are laid out this way.
    r("raw-trailing", raw_deflate(text, 6) + b"NEXT-ENTRY-HEADER")

    # --- the output limit, the zip-bomb guard -------------------------------
    z("limit5000-run-at", zlib.compress(b"a" * 5000, 9))
    z("limit4999-run-over", zlib.compress(b"a" * 5000, 9))
    z("limit100-stored-over", zlib.compress(b"x" * 200000, 0))
    r("limit1000000-bomb", raw_deflate(b"\x00" * 4000000, 9))

    # --- refusals -----------------------------------------------------------
    z("bad-empty", b"")
    z("bad-onebyte", b"\x78")
    z("bad-header", b"\x00\x00\x01\x00")
    cmf, flg = 0x78, 0x20
    flg |= (31 - (cmf * 256 + flg) % 31) % 31
    z("bad-preset", bytes([cmf, flg]) + zlib.compress(b"hi")[2:])
    ok = zlib.compress(b"the quick brown fox jumps over the lazy dog\n" * 30, 9)
    for cut in (3, 8, len(ok) // 2, len(ok) - 5, len(ok) - 1):
        z("bad-cut%d" % cut, ok[:cut])
    flipped = bytearray(ok)
    flipped[len(ok) // 2] ^= 0x55
    z("bad-flip", bytes(flipped))
    z("bad-adler", ok[:-4] + b"\x00\x00\x00\x00")
    w = BitWriter()
    w.bits(1, 1)
    w.bits(3, 2)
    z("bad-blocktype", wrap(w.done(), b""))
    w = BitWriter()
    w.bits(1, 1)
    w.bits(0, 2)
    w.align()
    w.out += (4).to_bytes(2, "little")
    w.out += (0).to_bytes(2, "little")
    w.out += b"abcd"
    z("bad-nlen", wrap(w.done(), b"abcd"))
    w = BitWriter()
    w.bits(1, 1)
    w.bits(0, 2)
    w.align()
    w.out += (100).to_bytes(2, "little")
    w.out += (100 ^ 0xFFFF).to_bytes(2, "little")
    w.out += b"abcd"
    z("bad-storedshort", wrap(w.done(), b""))
    w = BitWriter()
    w.bits(1, 1)
    w.bits(2, 2)
    w.bits(31, 5)     # HLIT -> 288 codes, past the 286 that have meaning
    w.bits(29, 5)
    w.bits(15, 4)
    z("bad-hlit", wrap(w.done(), b""))
    rawok = raw_deflate(text, 9)
    for cut in (0, 1, len(rawok) // 2, len(rawok) - 1):
        r("bad-raw-cut%d" % cut, rawok[:cut])
    rawflip = bytearray(rawok)
    rawflip[10] ^= 0xFF
    r("bad-raw-flip", bytes(rawflip))
    return cases


def limit_of(name):
    if not name.startswith("limit"):
        return -1
    return int(name[5:name.index("-")])


def answer(file_name, stream):
    name, kind = file_name.rsplit(".", 1)
    limit = limit_of(name)
    used = "-"
    try:
        if kind == "z":
            got = zlib.decompress(stream)
        else:
            d = zlib.decompressobj(-15)
            got = d.decompress(stream) + d.flush()
            if not d.eof:
                raise zlib.error("truncated")
            used = str(len(stream) - len(d.unused_data))
    except zlib.error:
        return "%s err" % name
    if limit >= 0 and len(got) > limit:
        return "%s err" % name
    return "%s ok %d %s %d %d %s" % (
        name, len(got), hashlib.sha256(got).hexdigest(),
        zlib.adler32(got) & 0xFFFFFFFF, zlib.crc32(got) & 0xFFFFFFFF, used)


def main():
    d = sys.argv[1]
    os.makedirs(d, exist_ok=True)
    lines = []
    for file_name, stream in build():
        with open(os.path.join(d, file_name), "wb") as f:
            f.write(stream)
        lines.append(answer(file_name, stream))
    lines.sort()
    print("\n".join(lines))


if __name__ == "__main__":
    main()
