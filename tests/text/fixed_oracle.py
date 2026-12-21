#!/usr/bin/env python3
"""Oracle for `x.to_fixed(places)` (reference §6.5a): CPython's
format(x, f'.{places}f'), which is correctly rounded from the exact binary
value with ties to even, and spells nan/inf/-inf as to_fixed does.

    python3 -I fixed_oracle.py cases > CASES          sweep: "BITS PLACES" per line
    python3 -I fixed_oracle.py check CASES GOT        exit 1 on any mismatch
    python3 -I fixed_oracle.py corpus STEM            write STEM.m31 and STEM.out

BITS is the IEEE-754 bit pattern as a signed decimal int (what `to_bits()`
gives), so the float parser and printer are not part of what is measured.

SEED: random.Random(0x6d3331) ("m31"), so every run on every host asks the
same questions. The sweep is 20000 doubles, each at places 0..17, then the
fast-path edges (edge_cases below) at places 0..27:
  wide     random sign, exponent and mantissa over every finite double
  report   |x| in [1e-6, 1e12] spread evenly over the decades: report values
  ties     k / 2^n for small n, whose exact value often ends in a 5 right
           after the last place kept, so half-to-even decides
  decimal  short decimals (cents, thousandths) whose double is just above or
           below the halfway point, like 2.675
plus a fixed head of special values (zeros, nan, inf, subnormals, 1e22,
max double).
"""
import random
import struct
import sys

SEED = 0x6D3331
SWEEP_DOUBLES = 20000
SWEEP_PLACES = range(0, 18)


def bits_of(x):
    return struct.unpack("<q", struct.pack("<d", x))[0]


def float_of(bits):
    return struct.unpack("<d", struct.pack("<q", bits))[0]


def want(bits, places):
    return format(float_of(bits), f".{places}f")


SPECIALS = [
    0.0, -0.0, 1.0, -1.0, 0.5, 1.5, 2.5, -2.5, 2.675, 0.125, 0.375, 1e22,
    1e23, 1e300, -1e300, 5e-324, -5e-324, 2.2250738585072014e-308,
    2.225073858507201e-308, 1.7976931348623157e308, 2.0 ** 1023, 2.0 ** 53,
    2.0 ** 53 + 2, 9007199254740995.0, 0.1, 0.2, 0.3, 1 / 3, 2 / 3, 9.995,
    0.005, 0.015, 0.045, 1e-7, 123456789.125, float("inf"), float("-inf"),
]
NAN_BITS = [0x7FF8000000000000, bits_of(float("-nan")), 0x7FF0000000000001,
            -1]  # quiet, negative, signalling-pattern, all ones


def sweep_doubles(rng):
    out = []
    while len(out) < SWEEP_DOUBLES:
        kind = len(out) % 4
        if kind == 0:
            sign = rng.getrandbits(1) << 63
            exp = rng.randrange(0, 2047)
            mant = rng.getrandbits(52)
            b = sign | exp << 52 | mant
            if b >= 1 << 63:
                b -= 1 << 64
            out.append(b)
        elif kind == 1:
            x = 10.0 ** rng.uniform(-6, 12)
            out.append(bits_of(-x if rng.random() < 0.3 else x))
        elif kind == 2:
            n = rng.randrange(1, 30)
            k = rng.randrange(-(1 << 40), 1 << 40)
            out.append(bits_of(k / 2.0 ** n))
        else:
            d = rng.randrange(1, 6)
            k = rng.randrange(-10 ** 9, 10 ** 9)
            out.append(bits_of(float(f"{k}e-{d}")))
    return out


# lib/__floatfmt.m31's fixed_small answers in one int when
# significand * 5^places * 2^shift fits (places <= 27, shift = binary
# exponent + places), and hands everything else to the big integers. The
# edges are doubles on both sides of each of its limits, at places 0..27:
# shift around 0 and 63 (the left-shift limit), drop = -shift around 62, 63
# and 64 (the right-shift limits), and significands at the extremes and
# around largest // 5^places (the product limit).
EDGE_PLACES = range(0, 28)
EDGE_SHIFTS = [-66, -65, -64, -63, -62, -61, -54, -53, -52, -2, -1, 0, 1, 2,
               9, 10, 11, 60, 61, 62, 63, 64]


def edge_cases():
    largest = (1 << 63) - 1
    lines = []
    for p in EDGE_PLACES:
        limit = largest // 5 ** p
        sigs = [1 << 52, (1 << 52) + 1, (1 << 53) - 1, (1 << 52) | 0x5555555555555]
        sigs += [s for s in (limit - 1, limit, limit + 1) if 1 << 52 <= s < 1 << 53]
        for shift in EDGE_SHIFTS:
            e = shift - p + 1075  # the biased exponent: binary_exponent + 1075
            if not 1 <= e <= 2046:
                continue
            for s in sigs:
                b = e << 52 | (s & ((1 << 52) - 1))
                lines.append(f"{b} {p}")
                lines.append(f"{(b | 1 << 63) - (1 << 64)} {p}")  # the same, negative
        # Subnormals: binary exponent -1074, so shift is p - 1074.
        for s in (1, 2, 3, (1 << 52) - 1):
            lines.append(f"{s} {p}")
    return lines


def cases():
    rng = random.Random(SEED)
    doubles = [bits_of(x) for x in SPECIALS] + NAN_BITS
    doubles += sweep_doubles(rng)[: SWEEP_DOUBLES - len(doubles)]
    lines = []
    for b in doubles:
        for p in SWEEP_PLACES:
            lines.append(f"{b} {p}")
    lines += edge_cases()
    sys.stdout.write("\n".join(lines) + "\n")


def check(cases_path, got_path):
    with open(cases_path) as f:
        asked = [line.split() for line in f if line.strip()]
    with open(got_path) as f:
        got = f.read().split("\n")
    if got and got[-1] == "":
        got.pop()
    if len(got) != len(asked):
        print(f"FAIL to_fixed: {len(asked)} cases asked, {len(got)} answers")
        return 1
    bad = 0
    for (b, p), g in zip(asked, got):
        w = want(int(b), int(p))
        if g != w:
            bad += 1
            if bad <= 10:
                print(f"  mismatch: {float_of(int(b))!r} ({b}) at {p}: got {g!r}, want {w!r}")
    edges = len(edge_cases())
    doubles = len({b for b, _ in asked[: len(asked) - edges]})
    print(f"{'ok  ' if bad == 0 else 'FAIL'} to_fixed: {bad} mismatches in {len(asked)} cases "
          f"({doubles} doubles x places {SWEEP_PLACES.start}..{SWEEP_PLACES.stop - 1}, "
          f"{edges} fast-path edges at places {EDGE_PLACES.start}..{EDGE_PLACES.stop - 1})")
    return 1 if bad else 0


# ---------------------------------------------------------------------------
# The corpus case: a readable fixed list, every value with a comment.

def corpus_rows():
    rows = []  # (bits, places, comment)

    def add(x, places, note=None):
        rows.append((bits_of(x), places, note or repr(x)))

    # The pinned examples (docs/stdlib-roundout-decision.md §4.1).
    for x, p in [(2.675, 2), (0.125, 2), (0.5, 0), (1.5, 0), (2.5, 0),
                 (-0.0, 2), (-0.0, 0), (0.0, 0), (-0.001, 2), (1e22, 0),
                 (5e-324, 330), (-5e-324, 2), (1.7976931348623157e308, 0),
                 (2.0 ** 1023, 1), (2.2250738585072014e-308, 310), (1e300, 2)]:
        add(x, p)
    rows.append((0x7FF8000000000000, 2, "nan"))
    rows.append((bits_of(float("-nan")), 0, "-nan prints as nan"))
    rows.append((0x7FF0000000000001, 3, "nan with a payload"))
    add(float("inf"), 2)
    add(float("-inf"), 0)
    # Every places from 0 to 20 on a few values.
    for x in [1 / 3, 0.1, 123.456, -2.5, 1e-7, 9.995, 0.05, 1e22, 2.0 ** -20]:
        for p in range(0, 21):
            add(x, p)
    # Halves at 0 places: ties to even.
    for k in range(-6, 7):
        add(k + 0.5, 0)
    # Quarters and eighths at the place where they tie.
    for k in range(0, 8):
        add(k / 8 + 1, 2)
        add(k / 4 + 10, 1)
    # Cents that sit just above or below the halfway point.
    for c in ["0.005", "0.015", "0.025", "0.035", "0.045", "1.005", "1.015",
              "1.115", "2.345", "2.355", "10.075", "99.995", "1234.565"]:
        add(float(c), 2)
        add(-float(c), 2)
    # Seeded values at report precision.
    rng = random.Random(SEED)
    for _ in range(80):
        x = round(rng.uniform(-1e6, 1e6), rng.randrange(0, 7))
        add(x, rng.randrange(0, 9))
    return rows


def corpus(stem):
    rows = corpus_rows()
    out = []
    src = [
        "// `x.to_fixed(places)`, reference §6.5a: exactly `places` digits after the",
        "// point, correctly rounded from the exact binary value with ties to even,",
        "// never an exponent. 2.675 is 2.67 because the double is just below it.",
        "//",
        "// Expected output from Python 3: format(x, f'.{places}f') for every row,",
        "// generated with tests/text/fixed_oracle.py corpus. The values are given",
        "// by their bits so the float literal parser is not part of the test.",
        "",
        "void t(int bits, int places) {",
        "    print(float.from_bits(bits).to_fixed(places));",
        "}",
        "",
    ]
    for b, p, note in rows:
        lit = "-9223372036854775807 - 1" if b == -(1 << 63) else str(b)
        src.append(f"t({lit}, {p});  // {note}")
        out.append(want(b, p))
    src += [
        "// The receiver may be any float expression.",
        "print(2.675.to_fixed(1));",
        "print((1.0 / 3.0).to_fixed(4));",
        "print(float(7).to_fixed(3));",
    ]
    out += [format(2.675, ".1f"), format(1 / 3, ".4f"), format(7.0, ".3f")]
    with open(stem + ".m31", "w") as f:
        f.write("\n".join(src) + "\n")
    with open(stem + ".out", "w") as f:
        f.write("\n".join(out) + "\n")
    print(f"{len(rows) + 3} rows -> {stem}.m31, {stem}.out")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "cases":
        cases()
    elif len(sys.argv) == 4 and sys.argv[1] == "check":
        sys.exit(check(sys.argv[2], sys.argv[3]))
    elif len(sys.argv) == 3 and sys.argv[1] == "corpus":
        corpus(sys.argv[2])
    else:
        sys.exit(__doc__)
