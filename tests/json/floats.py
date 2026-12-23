#!/usr/bin/env python3
"""Float text of json.stringify against C's rule, computed independently.

    python3 -I tests/json/floats.py DRIVER [--n 10000000] [--seed 1] [--work DIR]

DRIVER is tests/json/floats.m31, built. The doubles are random bit patterns,
subnormals, powers of ten and of two with their neighbours, short decimals,
+-0, the largest and smallest. Each must be written as the runtime wrote it
before the formatter was language source -- C's %.{p}g with the smallest p
that reads back, a whole number below 1e17 in full, and `.0` on a text with
neither `.` nor `e` -- and must parse back to the same bits. Prints
'<N> diffs' and exits 1 when N is not 0.

With --parse the other direction is checked: N number literals (shortest and
17..19 digit spellings of random doubles, more than 19 digits, halfway points,
subnormals, huge exponents, integers at the int64 limits) through json.parse,
against CPython's float() and int().
"""

import argparse
import decimal
import math
import os
import random
import struct
import subprocess
import sys
import tempfile

BATCH = 500_000


def to_float(bits):
    return struct.unpack("<d", struct.pack("<q", bits))[0]


def to_bits(x):
    return struct.unpack("<q", struct.pack("<d", x))[0]


def expected(x):
    if x == 0:
        text = "-0" if math.copysign(1.0, x) < 0 else "0"
    elif x == int(x) and abs(x) < 1e17:
        text = str(int(x))
    else:
        for precision in range(1, 18):
            text = "%.*g" % (precision, x)
            if float(text) == x:
                break
    return text if "." in text or "e" in text else text + ".0"


def edges():
    out = [0.0, -0.0, 5e-324, 2.2250738585072014e-308, 2.225073858507201e-308,
           1.7976931348623157e308, 1e16, 1e17, 9999999999999999.0,
           99999999999999984.0, 2.0 ** 53, 0.0001, 0.00001, 0.1, 0.5, 2.5]
    seeds = [float("1e%d" % e) for e in range(-323, 309)]
    seeds += [math.ldexp(1.0, e) for e in range(-1074, 1024)]
    for x in seeds:
        out += [x, math.nextafter(x, 0.0), math.nextafter(x, math.inf)]
    out = [x for x in out if math.isfinite(x)]
    return [to_bits(y) for x in out for y in (x, -x)]


def randoms(rng, n):
    for i in range(n):
        kind = i % 4
        if kind == 0:
            bits = rng.getrandbits(64) - (1 << 63)
        elif kind == 1:  # subnormal, either sign
            bits = rng.getrandbits(52) - (1 << 63) * rng.getrandbits(1)
        elif kind == 2:  # a short decimal
            bits = to_bits(rng.randrange(-10**7, 10**7) / 10 ** rng.randrange(12))
        else:  # a coordinate
            bits = to_bits(rng.uniform(-180.0, 180.0))
        if math.isfinite(to_float(bits)):
            yield bits


def check(driver, batch, path):
    with open(path, "w") as f:
        f.write("".join("%d\n" % b for b in batch))
    run = subprocess.run([driver, path], capture_output=True, text=True, check=True)
    lines = run.stdout.split("\n")[:-1]
    if len(lines) != len(batch):
        sys.exit("driver wrote %d lines for %d doubles" % (len(lines), len(batch)))
    diffs = 0
    for bits, got in zip(batch, lines):
        want = expected(to_float(bits))
        if got != want or to_bits(float(got)) != bits:
            diffs += 1
            if diffs <= 5:
                print("bits %d: got %s, want %s" % (bits, got, want))
    return diffs


def literals(rng, n):
    edge = [str(v) for v in (2**63 - 1, -2**63, 2**63, -2**63 - 1, 10**18, 10**19)]
    edge += ["0", "-0", "-0.0", "1e400", "-1e400", "1e-400", "5e-324", "2.4703282292062327e-324",
             "2.4703282292062328e-324", "1.7976931348623159e308", "9007199254740993.0",
             "0.000000000000000000000001", "1e+000000000000000000001", "1e99999999999"]
    yield from edge
    for i in range(n):
        x = to_float(rng.getrandbits(64) - (1 << 63))
        if not math.isfinite(x):
            x = rng.uniform(-1e6, 1e6)
        kind = i % 6
        if kind == 0:
            yield repr(x)
        elif kind == 1:
            yield "%.*e" % (rng.randint(16, 18), x)
        elif kind == 2:  # between two doubles, or as near as 19 digits get
            above = math.nextafter(x, math.inf)
            if not math.isfinite(above):
                above = x
            with decimal.localcontext() as ctx:
                ctx.prec = 800
                mid = (decimal.Decimal(x) + decimal.Decimal(above)) / 2
            yield format(mid, rng.choice([".17e", ".18e", ".30e", "e"]))
        elif kind == 3:
            digits = str(rng.randrange(1, 10 ** rng.randint(1, 25)))
            yield "%s.%se%d" % (digits, rng.randrange(10**6), rng.randint(-360, 320))
        elif kind == 4:
            yield repr(rng.uniform(-180.0, 180.0))
        else:
            yield str(rng.randint(-10 ** rng.randint(1, 19), 10 ** rng.randint(1, 19)))


def parsed(text):
    if any(c in text for c in ".eE"):
        return "f %d" % to_bits(float(text))
    value = int(text)
    return "i %d" % value if -2**63 <= value < 2**63 else "error"


def check_parse(driver, batch, path):
    with open(path, "w") as f:
        f.write("".join(t + "\n" for t in batch))
    run = subprocess.run([driver, path, "--parse"], capture_output=True, text=True, check=True)
    lines = run.stdout.split("\n")[:-1]
    if len(lines) != len(batch):
        sys.exit("driver wrote %d lines for %d literals" % (len(lines), len(batch)))
    wrong = [(t, got) for t, got in zip(batch, lines) if got != parsed(t)]
    for text, got in wrong[:5]:
        print("%s: got %s, want %s" % (text, got, parsed(text)))
    return len(wrong)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("driver")
    ap.add_argument("--n", type=int, default=10_000_000)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--work")
    ap.add_argument("--parse", action="store_true")
    args = ap.parse_args()
    if args.parse:
        source, run, batch = literals, check_parse, []
    else:
        source, run, batch = randoms, check, edges()
    diffs, total = 0, 0
    with tempfile.TemporaryDirectory(dir=args.work) as work:
        path = os.path.join(work, "bits.txt")
        for item in source(random.Random(args.seed), args.n):
            batch.append(item)
            if len(batch) >= BATCH:
                diffs += run(os.path.abspath(args.driver), batch, path)
                total += len(batch)
                batch = []
        if batch:
            diffs += run(os.path.abspath(args.driver), batch, path)
            total += len(batch)
    print("%d %s, %d diffs" % (total, "literals" if args.parse else "doubles", diffs))
    return 1 if diffs else 0


if __name__ == "__main__":
    sys.exit(main())
