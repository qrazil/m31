#!/usr/bin/env python3
"""Seeded JSON document generator for the json differential (tests/json/diff.py).

    python3 -I gen.py --seed 1 --n 5000 --out DIR   # write DIR/gen-NNNNN.json
    python3 -I gen.py --seed 1 --n 5000 --stats     # coverage counts only

The same seed and count always give the same bytes. The first documents are
a fixed edge set (deep nesting at 9999/10000/10001 levels, int64 limits,
float edges, every escape at every offset mod 64, wide containers, ...); the
rest are random trees built from the same edge atoms, and about one in seven
of those is broken on purpose (truncated, a stray byte, invalid UTF-8, a
leading zero, ...) so the error side of the parser is compared too.

Documents are written as text directly, not through a JSON library, so the
spelling of every number, escape and whitespace run is chosen here.

--stats prints one line per coverage class with the number of documents that
have it, then the escape-offset coverage, which is measured on the bytes: for
every backslash inside a string, its file offset mod 8/32/64.
"""

import argparse
import decimal
import os
import random
import re
import struct
import sys

INT64_MIN = -(2**63)
INT64_MAX = 2**63 - 1

SHORT_ESCAPES = ['\\"', "\\\\", "\\/", "\\b", "\\f", "\\n", "\\r", "\\t"]

# The classes --stats must show a nonzero count for (tests/json plan, J2).
REQUIRED = [
    "depth_9999_array", "depth_10000_array", "depth_10001_array",
    "depth_9999_object", "depth_10000_object", "depth_10001_object",
    "int64_min", "int64_max", "int64_overflow",
    "float_subnormal", "float_1e308", "float_1e400", "float_neg_zero",
    "float_long_mantissa", "float_halfway",
    "escape_quote", "escape_backslash", "escape_slash", "escape_b", "escape_f",
    "escape_n", "escape_r", "escape_t", "escape_u_lower", "escape_u_upper",
    "escape_u_control", "surrogate_pair_escaped", "surrogate_pair_raw",
    "non_ascii_2byte", "non_ascii_3byte", "non_ascii_4byte",
    "duplicate_keys", "empty_array", "empty_object", "wide_array", "wide_object",
    "records_same_shape", "invalid",
]

ESCAPE_CLASS = {
    '\\"': "escape_quote", "\\\\": "escape_backslash", "\\/": "escape_slash",
    "\\b": "escape_b", "\\f": "escape_f", "\\n": "escape_n", "\\r": "escape_r",
    "\\t": "escape_t",
}


class Doc:
    """One document under construction: its pieces and its coverage tags."""

    def __init__(self):
        self.tags = set()

    def tag(self, name):
        self.tags.add(name)


# --- atoms -------------------------------------------------------------------

def bits_to_float(bits):
    return struct.unpack("<d", struct.pack("<Q", bits))[0]


def halfway(rng):
    """A decimal exactly halfway between two adjacent doubles, all digits."""
    while True:
        bits = rng.choice([
            rng.getrandbits(63),                    # anywhere
            rng.randrange(1, 1 << 52),              # subnormal
            0x4340000000000000 + rng.randrange(4),  # around 2**53
        ])
        low = bits_to_float(bits)
        high = bits_to_float(bits + 1)
        if low != low or high != high or abs(high) == float("inf"):
            continue
        with decimal.localcontext() as ctx:
            ctx.prec = 2000
            mid = (decimal.Decimal(low) + decimal.Decimal(high)) / 2
        if rng.random() < 0.5:
            return format(mid, "e")
        text = format(mid, "f")
        # Without a point the literal is an integer, out of range for most.
        return text if "." in text else text + ".0"


def long_mantissa(rng):
    digits = "".join(rng.choice("0123456789") for _ in range(rng.randint(19, 40)))
    digits = rng.choice("123456789") + digits[1:]
    form = rng.randrange(3)
    if form == 0:
        return digits[:1] + "." + digits[1:] + "e" + str(rng.randint(-330, 310))
    if form == 1:
        point = rng.randint(1, len(digits) - 1)
        return digits[:point] + "." + digits[point:]
    return "0." + digits + "E-" + str(rng.randint(0, 20))


def number(doc, rng):
    # A number out of range makes the whole document an error, so those two
    # are rare: most documents should make it to stringify.
    roll = rng.random()
    if roll < 0.004:
        kind = 2
    elif roll < 0.008:
        kind = 5
    else:
        kind = rng.choice([0, 1, 3, 4, 6, 7, 8] + list(range(9, 22)))
    if kind == 0:
        doc.tag("int64_min")
        return str(INT64_MIN)
    if kind == 1:
        doc.tag("int64_max")
        return str(INT64_MAX)
    if kind == 2:
        doc.tag("int64_overflow")
        return rng.choice([str(INT64_MAX + 1), str(INT64_MIN - 1),
                           str(rng.randint(INT64_MAX, 10**30)),
                           "-" + str(rng.randint(INT64_MAX + 2, 10**30))])
    if kind == 3:
        doc.tag("float_subnormal")
        value = bits_to_float(rng.randrange(1, 1 << 52))
        return rng.choice([repr(value), "5e-324", "4.9406564584124654e-324",
                           "2.2250738585072009e-308", "2.2250738585072014e-308"])
    if kind == 4:
        doc.tag("float_1e308")
        return rng.choice(["1e308", "1E308", "1.7976931348623157e308",
                           "-1.7976931348623157e+308", "1.7976931348623158e308"])
    if kind == 5:
        doc.tag("float_1e400")
        return rng.choice(["1e400", "-1e400", "1E+400", "1.7976931348623159e308"])
    if kind == 6:
        doc.tag("float_neg_zero")
        return rng.choice(["-0.0", "-0e0", "-0E-5", "-0.000"])
    if kind == 7:
        doc.tag("float_long_mantissa")
        return long_mantissa(rng)
    if kind == 8:
        doc.tag("float_halfway")
        doc.tag("float_long_mantissa")
        return halfway(rng)
    if kind == 9:
        return rng.choice(["0", "-0", "1e-400", "0e0", "0.0", "1E2", "1e+2", "0.1",
                           "0.30000000000000004", "1e16", "1e17", "123456789012345678"])
    if kind < 15:
        return str(rng.randint(-10**rng.randint(1, 18), 10**rng.randint(1, 18)))
    value = bits_to_float(rng.getrandbits(64))
    if value != value or value in (float("inf"), float("-inf")):
        value = rng.uniform(-1e6, 1e6)
    text = repr(value)
    if rng.random() < 0.3:
        text = text.replace("e", "E")
    return text


def codepoint(rng, size):
    if size == 2:
        return chr(rng.randint(0x80, 0x7FF))
    if size == 3:
        while True:
            cp = rng.randint(0x800, 0xFFFF)
            if not 0xD800 <= cp <= 0xDFFF:
                return chr(cp)
    return chr(rng.randint(0x10000, 0x10FFFF))


def u_escape(doc, rng, cp):
    upper = rng.random() < 0.5
    doc.tag("escape_u_upper" if upper else "escape_u_lower")
    if cp < 0x20:
        doc.tag("escape_u_control")
    text = "\\u%04x" % cp
    return text.upper().replace("\\U", "\\u") if upper else text


def string_body(doc, rng, max_parts=8):
    """The inside of a string literal: plain runs, non-ASCII and escapes."""
    parts = []
    for _ in range(rng.randint(0, max_parts)):
        kind = rng.randrange(10)
        if kind < 3:
            parts.append("".join(rng.choice("abcdefghijklmnopqrstuvwxyz ABC0123456789-_.\x7f")
                                 for _ in range(rng.choice([0, 1, 3, 7, 8, 15, 16, 31, 32, 63, 64, 100]))))
        elif kind == 3:
            size = rng.choice([2, 3, 4])
            doc.tag("non_ascii_%dbyte" % size)
            parts.append(codepoint(rng, size))
        elif kind == 4:
            esc = rng.choice(SHORT_ESCAPES)
            doc.tag(ESCAPE_CLASS[esc])
            parts.append(esc)
        elif kind == 5:
            parts.append(u_escape(doc, rng, rng.choice([rng.randint(0, 0x1F), 0x7F, 0x22, 0x5C,
                                                         rng.randint(0x20, 0xD7FF),
                                                         rng.randint(0xE000, 0xFFFF)])))
        elif kind == 6:
            doc.tag("surrogate_pair_escaped")
            cp = rng.randint(0x10000, 0x10FFFF) - 0x10000
            parts.append(u_escape(doc, rng, 0xD800 + (cp >> 10)) + u_escape(doc, rng, 0xDC00 + (cp & 0x3FF)))
        elif kind == 7:
            doc.tag("surrogate_pair_raw")
            doc.tag("non_ascii_4byte")
            parts.append(codepoint(rng, 4))
        elif kind == 8:
            parts.append("\x7f")
        else:
            parts.append("é日\U0001F600")
            doc.tag("non_ascii_2byte")
            doc.tag("non_ascii_3byte")
            doc.tag("non_ascii_4byte")
    return "".join(parts)


def ws(rng):
    if rng.random() < 0.8:
        return ""
    return "".join(rng.choice(" \t\n\r") for _ in range(rng.randint(1, 4)))


KEYS = ["id", "name", "a", "b", "z", "title", "tab\\tkey", "\\u00e9", "日", "k\\\"q", "", "x" * 40]


def value(doc, rng, depth):
    kind = rng.randrange(12 if depth < 5 else 7)
    if kind == 0:
        return rng.choice(["true", "false", "null"])
    if kind < 4:
        return number(doc, rng)
    if kind < 7:
        return '"' + string_body(doc, rng) + '"'
    if kind < 9:
        width = rng.choice([0, 0, 1, 2, 3, 5, 8])
        if width == 0:
            doc.tag("empty_array")
        items = [ws(rng) + value(doc, rng, depth + 1) + ws(rng) for _ in range(width)]
        return "[" + ",".join(items) + "]" if items else "[" + ws(rng) + "]"
    if kind < 11:
        return obj(doc, rng, depth)
    return records(doc, rng, depth)


def obj(doc, rng, depth):
    width = rng.choice([0, 0, 1, 2, 3, 4, 6])
    if width == 0:
        doc.tag("empty_object")
        return "{" + ws(rng) + "}"
    keys = [rng.choice(KEYS) if rng.random() < 0.6 else string_body(doc, rng, 3) for _ in range(width)]
    if len(set(keys)) < len(keys):
        doc.tag("duplicate_keys")
    members = [ws(rng) + '"' + key + '"' + ws(rng) + ":" + ws(rng) + value(doc, rng, depth + 1) + ws(rng)
               for key in keys]
    return "{" + ",".join(members) + "}"


def records(doc, rng, depth):
    """A list of objects of one shape, keys in shuffled orders: the writer's shape cache."""
    doc.tag("records_same_shape")
    keys = rng.sample(KEYS, rng.randint(1, 5))
    out = []
    for _ in range(rng.randint(2, 12)):
        order = keys[:] if rng.random() < 0.5 else rng.sample(keys, len(keys))
        out.append("{" + ",".join('"%s":%s' % (key, value(doc, rng, depth + 2)) for key in order) + "}")
    return "[" + ",".join(out) + "]"


# --- broken documents ----------------------------------------------------------

MUTATIONS = [
    "truncate", "stray_byte", "trailing_comma", "leading_zero", "bad_escape", "raw_control",
    "bad_utf8", "lone_surrogate_escape", "single_quote", "nan", "two_values", "bom",
]


def mutate(doc, rng, text):
    doc.tag("invalid")
    kind = rng.choice(MUTATIONS)
    doc.tag("invalid_" + kind)
    data = text.encode("utf-8")
    if kind == "truncate" and len(data) > 1:
        return data[:rng.randrange(1, len(data))]
    if kind == "stray_byte":
        at = rng.randrange(len(data) + 1)
        return data[:at] + bytes([rng.choice(b"{}[],:\"x0-.eE\\ ")]) + data[at:]
    if kind == "trailing_comma":
        return b"[" + data + b",]"
    if kind == "leading_zero":
        return b"[0" + str(rng.randint(0, 99)).encode() + b"]"
    if kind == "bad_escape":
        return b'["a\\' + bytes([rng.choice(b"xUa0'v ")]) + b'"]'
    if kind == "raw_control":
        return b'["a' + bytes([rng.randint(0, 0x1F)]) + b'b"]'
    if kind == "bad_utf8":
        bad = rng.choice([b"\xff", b"\xc0\xaf", b"\xed\xa0\x80", b"\x80", b"\xe6\x97", b"\xf4\x90\x80\x80"])
        return b'["' + bad + b'"]'
    if kind == "lone_surrogate_escape":
        return rng.choice([b'["\\ud800"]', b'["\\udc00x"]', b'["\\ud83d\\u0041"]'])
    if kind == "single_quote":
        return b"['a']"
    if kind == "nan":
        return rng.choice([b"[NaN]", b"[Infinity]", b"-Infinity", b"[.5]", b"[1.]", b"[+1]", b"[1e]"])
    if kind == "two_values":
        return data + b" " + data
    return b"\xef\xbb\xbf" + data


# --- the fixed edge set ----------------------------------------------------------

def nested_array(depth):
    return "[" * depth + "]" * depth


def nested_object(depth):
    return '{"k":' * (depth - 1) + "{}" + "}" * (depth - 1)


def edge_docs():
    """Fixed documents, independent of the seed. Each is (tags, bytes)."""
    out = []
    for depth in (9999, 10000, 10001):
        out.append(({"depth_%d_array" % depth}, nested_array(depth).encode()))
        out.append(({"depth_%d_object" % depth}, nested_object(depth).encode()))
    for depth in (500, 1000):
        out.append((set(), ('[1,{"a":' * depth + "null" + "}]" * depth).encode()))
    out.append(({"int64_min", "int64_max"}, ("[%d,%d]" % (INT64_MIN, INT64_MAX)).encode()))
    for big in (INT64_MAX + 1, INT64_MIN - 1, 10**19, 10**40):
        out.append(({"int64_overflow"}, ("[%d]" % big).encode()))
    floats = ["5e-324", "-5e-324", "2.2250738585072011e-308", "2.2250738585072012e-308", "1e-320",
              "1e308", "1.7976931348623157e308", "1e400", "-1e400", "1e-400", "-0.0", "-0", "0.0",
              "9007199254740993", "9007199254740993.0", "9007199254740992.5", "1234567890123456789012.5",
              "0.1000000000000000055511151231257827021181583404541015625",
              "2.4703282292062327e-324", "2.4703282292062328e-324", "7.2057594037927933e16"]
    tags = {"float_subnormal", "float_1e308", "float_1e400", "float_neg_zero", "float_long_mantissa",
            "float_halfway"}
    for text in floats:
        out.append((tags if text == floats[0] else set(), ("[" + text + "]").encode()))
    for esc, cls in ESCAPE_CLASS.items():
        out.append(({cls}, ('"' + esc + '"').encode()))
    every_control = "".join("\\u%04x" % cp for cp in range(0x20)) + "\\u007f\\u007F\x7f"
    out.append(({"escape_u_lower", "escape_u_upper", "escape_u_control"}, ('"' + every_control + '"').encode()))
    out.append(({"surrogate_pair_escaped"}, b'["\\ud83d\\ude00","\\uD834\\uDD1E","\\udbff\\udfff"]'))
    out.append(({"surrogate_pair_raw", "non_ascii_4byte", "non_ascii_3byte", "non_ascii_2byte"},
                '["\U0001F600\U0010FFFF","日￿","é߿"]'.encode()))
    # An escape at every in-string offset 0..127 and so every file offset mod 64,
    # for each short form and a \u one; and a quote to escape on output after
    # every length of plain run, from text with no escapes in it at all.
    for offset in range(128):
        for esc in ("\\n", '\\"', "\\u0001", "\\\\"):
            out.append((set(), ('["' + "a" * offset + esc + "b" * (offset % 7) + '"]').encode()))
    out.append(({"duplicate_keys"}, b'{"a":1,"a":2,"b":{"x":[],"x":{}},"a":3}'))
    out.append(({"empty_array", "empty_object"}, b'[[],{},[{}],{"":[]},""]'))
    out.append(({"wide_array"}, ("[" + ",".join(str(i) for i in range(20000)) + "]").encode()))
    out.append(({"wide_object"}, ("{" + ",".join('"k%05d":%d' % (i, i) for i in range(5000)) + "}").encode()))
    out.append(({"wide_object", "records_same_shape"},
                ("[" + ",".join('{"id":%d,"name":"n%d","ok":true}' % (i, i) for i in range(3000)) + "]").encode()))
    for text in ("", " ", "[", "]", "{", '{"a"}', '{"a":}', "[1,]", "[,1]", "01", "1.", ".1", "-", "--1",
                 "tru", "nul", '"', '"\\', '"\\u12"', "[1 2]", '{"a" 1}', "[\x00]"):
        out.append(({"invalid"}, text.encode()))
    return out


def random_doc(rng):
    doc = Doc()
    top = rng.randrange(10)
    if top < 6:
        text = value(doc, rng, 0)
        if text[0] not in "[{":
            text = "[" + text + "]"
    elif top < 8:
        text = obj(doc, rng, 0)
    else:
        text = records(doc, rng, 0)
    text = ws(rng) + text + ws(rng)
    if rng.random() < 0.14:
        return doc.tags, mutate(doc, rng, text)
    return doc.tags, text.encode("utf-8")


def generate(seed, count):
    """Yield (name, tags, bytes) for `count` documents."""
    rng = random.Random(seed)
    fixed = edge_docs()
    for index in range(count):
        if index < len(fixed):
            tags, data = fixed[index]
        else:
            tags, data = random_doc(rng)
        yield "gen-%05d.json" % index, tags, data


STRING_RE = re.compile(rb'"(?:[^"\\]|\\.)*"', re.S)


def boundary_docs(seed, count):
    """Documents for the parser's 16- and 64-byte blocks: runs of backslashes,
    quotes and structurals moved to every offset, in strings of length 0..130.
    Some are left unterminated or with an odd run, so verdicts differ too."""
    rng = random.Random(seed)
    for index in range(count):
        length = index % 131
        parts = []
        size = 0
        while size < length:
            part = rng.choice(["a" * rng.randint(1, 20), "\\\\" * rng.randint(1, 9), '\\"',
                               "\\\\" * rng.randint(0, 4) + '\\"', "{", "}", "[", "]", ":", ",", " "])
            parts.append(part)
            size += len(part)
        body = "".join(parts)
        lead = " " * rng.randrange(70)
        shape = rng.randrange(8)
        if shape == 0:  # broken: one byte missing
            text = lead + '["' + body + '"]'
            cut = rng.randrange(len(text))
            text = text[:cut] + text[cut + 1:]
        elif shape == 1:  # a lone backslash before the closing quote
            text = lead + '["' + body + '\\"]'
        elif shape < 4:
            text = lead + '{"' + body + '":"' + body[::-1].replace('"\\', '\\"') + '"}'
        elif shape == 4:
            text = lead + "[" + str(rng.randint(-10**18, 10**18)) + ',"' + body + '",12.5e3,true]'
        else:
            text = lead + '["' + body + '",null]'
        yield "boundary-%05d.json" % index, set(), text.encode("utf-8")


def escape_offsets(data, seen):
    for match in STRING_RE.finditer(data):
        start = match.start()
        for found in re.finditer(rb"\\", match.group()):
            seen.add((start + found.start()) % 64)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--n", type=int, default=5000)
    parser.add_argument("--out", help="directory to write the documents into")
    parser.add_argument("--stats", action="store_true", help="print coverage counts")
    parser.add_argument("--boundary", action="store_true",
                        help="documents that straddle the parser's block boundaries")
    args = parser.parse_args()
    if args.boundary:
        if not args.out:
            parser.error("--boundary needs --out DIR")
        os.makedirs(args.out, exist_ok=True)
        for name, _, data in boundary_docs(args.seed, args.n):
            with open(os.path.join(args.out, name), "wb") as handle:
                handle.write(data)
        return 0
    if not args.out and not args.stats:
        parser.error("give --out DIR, --stats or both")
    if args.n < len(edge_docs()):
        print("note: --n %d is below the %d fixed edge documents; some are left out"
              % (args.n, len(edge_docs())), file=sys.stderr)
    if args.out:
        os.makedirs(args.out, exist_ok=True)
    counts = {name: 0 for name in REQUIRED}
    offsets = set()
    for name, tags, data in generate(args.seed, args.n):
        for tag in tags:
            counts[tag] = counts.get(tag, 0) + 1
        escape_offsets(data, offsets)
        if args.out:
            with open(os.path.join(args.out, name), "wb") as handle:
                handle.write(data)
    if args.stats:
        for name in sorted(counts):
            print("%-28s %d" % (name, counts[name]))
        for width in (8, 32, 64):
            got = len({offset % width for offset in offsets})
            print("escape_offset_mod%-11d %d/%d" % (width, got, width))
        missing = [name for name in REQUIRED if counts[name] == 0]
        if missing or len(offsets) < 64:
            print("MISSING: " + " ".join(missing or ["escape offsets"]))
            return 1
        print("coverage: all %d required classes nonzero" % len(REQUIRED))
    return 0


if __name__ == "__main__":
    sys.exit(main())
