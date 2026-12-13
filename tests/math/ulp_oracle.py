#!/usr/bin/env python3
"""Reference values and ulp checking for lib/math.m31 (tests/math/test_ulp.sh).

    python3 -I ulp_oracle.py cases                     > cases   (NAME A [B], bits as signed ints)
    python3 -I ulp_oracle.py check CASES GOT BOUNDS            report; exit 1 naming any function over bound

SEED: the sweep is drawn from random.Random(SEED) with SEED = 0x6d3331 ("m31"),
so every run, on every host, asks the same questions in the same order.

Sections, every unary function gets all of them (>= 3000 points each):
  specials      +-0, +-inf, nan, +-1, the subnormal and normal limits, max
                double, 1e22, 1e300, 2^1023, near-multiples of pi/2
                (trig adds the doubles closest to a multiple of pi/2)
  subnormal     random bit patterns with a zero exponent field, both signs
  near-overflow random bit patterns in the top two binades, both signs
  huge          |x| in [2^20, 2^1023], both signs (trig-ready reduction range)
  wide          random sign, exponent and mantissa over every finite double
  domain        the range where the function is interesting (per function)
pow gets its own pairs: specials x specials, whole exponents, fractions,
bases near 1, negative bases.

The reference is mpmath at >= 200 bits (more when an argument or the answer's
scale needs it), rounded ONCE to double with Python's correctly rounded
int/int division, subnormals and overflow included. IEEE special cases
follow C99 Annex F and are spelled out below rather than left to mpmath.

Ulp distance is |ord(got) - ord(want)| over the IEEE order of the bit
patterns (adjacent doubles differ by 1, max double to inf is 1). A NaN must
answer a NaN (any payload) and a zero must carry the right sign; either
mismatch counts as an infinite distance.

Bounds file: `NAME MAX_ULP` per line, `#` comments. `pow:whole` is the
subset of pow cases whose exponent is a whole number. Every function the
sweep covers needs a row, and every row needs cases.
"""
import math
import random
import struct
import sys

try:
    import mpmath
except ImportError:
    # -I leaves out the user site, which is where `pip install --user mpmath`
    # puts it. Add that one directory back, by name, and nothing else.
    import site
    sys.path.append(site.getusersitepackages())
    import mpmath

SEED = 0x6D3331
PER_SECTION = {"subnormal": 300, "near-overflow": 300, "huge": 400, "wide": 1200, "domain": 1000}
UNARY = ["sqrt", "floor", "ceil", "round", "trunc", "exp", "log"]
# Drawn after pow, so adding them left every earlier case as it was.
TRIG = ["sin", "cos", "tan"]
BINARY = ["pow"]
MASK64 = (1 << 64) - 1
INF = float("inf")
NAN = float("nan")


def bits(x):
    """Bit pattern of a double as a signed 64-bit int (m31's to_bits)."""
    return struct.unpack("<q", struct.pack("<d", x))[0]


def from_bits(n):
    return struct.unpack("<d", struct.pack("<Q", n & MASK64))[0]


def rand_double(rng, exp_lo, exp_hi, sign=None):
    """Random sign/mantissa with the biased exponent field in [exp_lo, exp_hi]."""
    s = rng.getrandbits(1) if sign is None else sign
    e = rng.randint(exp_lo, exp_hi)
    m = rng.getrandbits(52)
    return from_bits((s << 63) | (e << 52) | m)


def specials():
    tiny = from_bits(1)
    max_sub = from_bits((1 << 52) - 1)
    min_norm = from_bits(1 << 52)
    big = from_bits(0x7FEFFFFFFFFFFFFF)
    base = [0.0, 1.0, 0.5, 1.5, 2.0, 2.5, 3.0, 10.0, 1e-300, 1e22, 1e300, 2.0**1023,
            tiny, max_sub, min_norm, big, INF, 709.782712893384, 709.79, -745.13321910194122,
            -745.2, 0.49999999999999994, 4503599627370495.5, 4503599627370496.0,
            9007199254740993.0]
    half_pi = math.pi / 2
    for k in (1, 2, 3, 4, 5, 6, 100, 1000, 10**6, 2**20, 2**30):
        v = k * half_pi
        base += [v, math.nextafter(v, 0), math.nextafter(v, INF)]
    out = []
    for v in base:
        out += [v, -v]
    out.append(NAN)
    return out


def domain(rng, name, count):
    out = []
    for _ in range(count):
        if name == "exp":
            out.append(rng.uniform(-746.0, 710.0) if rng.random() < 0.8 else rng.uniform(-1.0, 1.0))
        elif name == "log":
            r = rng.random()
            if r < 0.4:
                out.append(1.0 + rng.uniform(-2.0**-rng.randint(1, 52), 2.0**-rng.randint(1, 52)))
            elif r < 0.7:
                out.append(rng.uniform(0.5, 2.0))
            else:
                out.append(rand_double(rng, 0, 2046, sign=0))
        elif name == "sqrt":
            out.append(rand_double(rng, 0, 2046, sign=0))
        elif name in TRIG:
            r = rng.random()
            if r < 0.4:
                out.append(rng.uniform(-8.0, 8.0))
            elif r < 0.6:  # a few ulps from a multiple of pi/2, where y cancels
                v = rng.randint(1, 2**20) * (math.pi / 2)
                for _ in range(rng.randint(0, 3)):
                    v = math.nextafter(v, rng.choice((INF, -INF)))
                out.append(v)
            elif r < 0.8:  # the Cody-Waite range and either side of its 2^20 edge
                out.append(rng.uniform(-1.1 * 2.0**20, 1.1 * 2.0**20))
            else:
                out.append(rand_double(rng, 1023 - 30, 1023 + 30))
        else:  # floor, ceil, round, trunc: halves, near-integers, around 2^52
            r = rng.random()
            n = rng.randint(-(2**53), 2**53)
            if r < 0.3:
                out.append(n / 2.0 if abs(n) < 2**52 else float(n))
            elif r < 0.6:
                v = float(rng.randint(-10**6, 10**6))
                out.append(math.nextafter(v, rng.choice((INF, -INF))))
            else:
                out.append(rng.uniform(-1e6, 1e6))
    return out


def unary_inputs(rng, name):
    xs = list(specials())
    xs += [rand_double(rng, 0, 0) for _ in range(PER_SECTION["subnormal"])]
    xs += [rand_double(rng, 2045, 2046) for _ in range(PER_SECTION["near-overflow"])]
    xs += [rand_double(rng, 1023 + 20, 2046) for _ in range(PER_SECTION["huge"])]
    xs += [rand_double(rng, 0, 2046) for _ in range(PER_SECTION["wide"])]
    xs += domain(rng, name, PER_SECTION["domain"])
    if name in TRIG:
        # The double closest to a multiple of pi/2 (2^-61 away), and the
        # closest of those below 2^20, where Cody-Waite reduces instead: 29
        # times pi/2, 2^-60.5 away (a search of every n below 2^20).
        xs += [6381956970095103 * 2.0**797, -(6381956970095103 * 2.0**797),
               45.553093477052, -45.553093477052]
    return [(x,) for x in xs]


def pow_inputs(rng):
    sp = [0.0, -0.0, 1.0, -1.0, 0.5, -0.5, 2.0, -2.0, 3.0, -3.0, INF, -INF, NAN,
          from_bits(1), 1e300, -1e300, 2.0**53, -(2.0**53), 2.0**53 + 2, 1e22]
    pairs = [(x, y) for x in sp for y in sp]
    for _ in range(800):  # whole exponents, both signs of base
        x = rng.uniform(-10.0, 10.0) if rng.random() < 0.7 else rand_double(rng, 0, 2046)
        y = float(rng.randint(-70, 70)) if rng.random() < 0.8 else float(rng.randint(-2000, 2000))
        pairs.append((x, y))
    for _ in range(1000):  # fractional exponents, positive base, mostly in range
        x = math.exp(rng.uniform(-20.0, 20.0))
        y = rng.uniform(-30.0, 30.0)
        pairs.append((x, y))
    for _ in range(400):  # base near 1, large exponent
        x = 1.0 + rng.uniform(-1e-6, 1e-6)
        y = rng.uniform(-1e8, 1e8)
        pairs.append((x, y))
    for _ in range(300):  # negative base: fractional gives nan, whole gives a sign
        x = -rng.uniform(0.1, 10.0)
        y = rng.uniform(-20.0, 20.0) if rng.random() < 0.5 else float(rng.randint(-40, 40))
        pairs.append((x, y))
    for _ in range(300):  # anything at all
        pairs.append((rand_double(rng, 0, 2046), rand_double(rng, 0, 2046)))
    return pairs


def all_cases():
    rng = random.Random(SEED)
    cases = []
    for name in UNARY:
        cases += [(name, args) for args in unary_inputs(rng, name)]
    for name in BINARY:
        cases += [(name, args) for args in pow_inputs(rng)]
    for name in TRIG:
        cases += [(name, args) for args in unary_inputs(rng, name)]
    return cases


# --- reference -------------------------------------------------------------

def round_once(v):
    """An mpf (finite) rounded once to the nearest double, ties to even."""
    if v == 0:
        return 0.0
    sign, man, exp, bc = mpmath.mpf(v)._mpf_
    if exp + bc > 1030:
        mag = INF
    elif exp + bc < -1080:
        mag = 0.0
    else:
        try:
            if exp >= 0:
                mag = float(man << exp)  # int -> float is correctly rounded
            else:
                mag = man / (1 << -exp)  # int / int too, subnormals included
        except OverflowError:
            mag = INF
    return -mag if sign else mag


def precision_for(*xs):
    """200 bits, plus the binary scale of any huge argument."""
    extra = 0
    for x in xs:
        if math.isfinite(x) and x != 0:
            extra = max(extra, math.frexp(x)[1])
    return 200 + extra


def is_odd_int(y):
    return math.isfinite(y) and y == math.floor(y) and abs(y) < 2.0**53 and int(y) % 2 == 1


def ref_round(x):
    """C round(): halves away from zero, sign of zero kept."""
    if not math.isfinite(x) or abs(x) >= 2.0**52:
        return x
    whole = math.floor(abs(x))
    if abs(x) - whole >= 0.5:  # exact: below 2^52 the fraction has room
        whole += 1
    return math.copysign(float(whole), x)


def ref_integral(fn, x):
    if not math.isfinite(x):
        return x
    return math.copysign(float(fn(x)), x)


def ref_pow(x, y):
    """C99 Annex F.9.4.4, then mpmath for the finite remainder."""
    if y == 0 or x == 1:
        return 1.0
    if math.isnan(x) or math.isnan(y):
        return NAN
    if math.isinf(y):
        if abs(x) == 1:
            return 1.0
        return INF if (abs(x) > 1) == (y > 0) else 0.0
    odd = is_odd_int(y)
    whole = y == math.floor(y)
    if x == 0:
        mag = INF if y < 0 else 0.0
        return math.copysign(mag, x) if odd else mag
    if math.isinf(x):
        mag = 0.0 if y < 0 else INF
        return -mag if (x < 0 and odd) else mag
    if x < 0 and not whole:
        return NAN
    negative = x < 0 and odd
    with mpmath.workprec(precision_for(x, y)):
        ax, my = mpmath.mpf(abs(x)), mpmath.mpf(y)
        scale = my * mpmath.log(ax, 2)  # log2 of the answer
        if scale > 1100:
            mag = INF
        elif scale < -1200:
            mag = 0.0
        else:
            with mpmath.extraprec(64 + max(0, int(abs(scale)).bit_length())):
                mag = round_once(mpmath.power(ax, my))
    return -mag if negative else mag


def reference(name, args):
    x = args[0]
    if name == "pow":
        return ref_pow(x, args[1])
    if math.isnan(x):
        return NAN
    if name == "floor":
        return ref_integral(math.floor, x)
    if name == "ceil":
        return ref_integral(math.ceil, x)
    if name == "trunc":
        return ref_integral(math.trunc, x)
    if name == "round":
        return ref_round(x)
    if name == "sqrt":
        if x == 0 or x == INF:
            return x
        if x < 0:
            return NAN
        with mpmath.workprec(precision_for(x)):
            return round_once(mpmath.sqrt(mpmath.mpf(x)))
    if name == "exp":
        if math.isinf(x):
            return INF if x > 0 else 0.0
        with mpmath.workprec(precision_for(x)):
            return round_once(mpmath.exp(mpmath.mpf(x)))
    if name == "log":
        if x < 0:
            return NAN
        if x == 0:
            return -INF
        if x == INF:
            return INF
        with mpmath.workprec(precision_for(x)):
            return round_once(mpmath.log(mpmath.mpf(x)))
    if name in TRIG:
        if math.isinf(x):
            return NAN
        if x == 0:
            return 1.0 if name == "cos" else x  # sin and tan keep the sign
        with mpmath.workprec(precision_for(x)):
            fn = {"sin": mpmath.sin, "cos": mpmath.cos, "tan": mpmath.tan}[name]
            return round_once(fn(mpmath.mpf(x)))
    raise SystemExit(f"ulp_oracle.py: no reference for {name}")


# --- checking --------------------------------------------------------------

def ordered(b):
    """IEEE order of a signed bit pattern: -0 and +0 both map to 0."""
    return -(b & 0x7FFFFFFFFFFFFFFF) if b < 0 else b


def distance(got, want):
    g, w = from_bits(got), from_bits(want)
    if math.isnan(w) or math.isnan(g):
        return 0 if (math.isnan(w) and math.isnan(g)) else math.inf
    if g == 0 and w == 0 and got != want:
        return math.inf  # wrong sign of zero
    return abs(ordered(got) - ordered(want))


def read_bounds(path):
    bounds = {}
    with open(path) as f:
        for raw in f:
            line = raw.split("#", 1)[0].split()
            if not line:
                continue
            if len(line) != 2:
                raise SystemExit(f"ulp_oracle.py: bad bounds line: {raw.rstrip()}")
            bounds[line[0]] = int(line[1])
    return bounds


def fmt(x):
    return repr(x)


def check(cases_path, got_path, bounds_path):
    bounds = read_bounds(bounds_path)
    with open(cases_path) as f:
        cases = [line.split() for line in f if line.strip()]
    with open(got_path) as f:
        got = [int(line) for line in f if line.strip()]
    if len(got) != len(cases):
        print(f"FAIL driver answered {len(got)} of {len(cases)} cases")
        return 1
    stats = {}  # group -> [count, max, worst]

    def note(group, d, detail):
        s = stats.setdefault(group, [0, -1, None])
        s[0] += 1
        if d > s[1]:
            s[1], s[2] = d, detail

    for fields, g in zip(cases, got):
        name, args = fields[0], [from_bits(int(a)) for a in fields[1:]]
        want = bits(reference(name, args))
        d = distance(g, want)
        detail = f"{name}({', '.join(fmt(a) for a in args)}) = {fmt(from_bits(g))}, want {fmt(from_bits(want))}"
        note(name, d, detail)
        if name == "pow" and math.isfinite(args[1]) and args[1] == math.floor(args[1]):
            note("pow:whole", d, detail)

    failed = []
    for group in sorted(set(stats) | set(bounds)):
        if group not in bounds:
            print(f"FAIL {group}: no row in {bounds_path}")
            failed.append(group)
            continue
        if group not in stats:
            print(f"FAIL {group}: bound row but no cases")
            failed.append(group)
            continue
        count, worst, detail = stats[group]
        shown = "inf" if worst == math.inf else str(worst)
        ok = worst <= bounds[group]
        print(f"{'ok  ' if ok else 'FAIL'} {group:<10} max ulp {shown:>3}  bound {bounds[group]}  ({count} cases)")
        if worst > 0:
            print(f"     worst: {detail}")
        if not ok:
            failed.append(group)
    if failed:
        print("FAIL over bound: " + " ".join(failed))
        return 1
    return 0


def main(argv):
    if len(argv) == 2 and argv[1] == "cases":
        out = sys.stdout
        for name, args in all_cases():
            out.write(name + " " + " ".join(str(bits(a)) for a in args) + "\n")
        return 0
    if len(argv) == 5 and argv[1] == "check":
        return check(argv[2], argv[3], argv[4])
    print(__doc__.split("\n\n")[1], file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
