#!/usr/bin/env python3
"""The expected output of main.m31, and the generated half of main.m31.

    python3 -I oracle.py | diff - main.out       # empty when the case is right
    python3 -I oracle.py block                   # the lines between BEGIN/END
                                                 # GENERATED in main.m31

Two parts, both computed here and never by m31c:

SPECIALS -- the IEEE special cases of C99 Annex F that a caller can rely on
to the bit: atan2's signed-zero and infinite quadrants, hypot(inf, nan) = inf,
fmod(x, 0) = nan and fmod's exactness, tanh(+-large) = +-1 exactly, the
zeros, poles and domain errors of the rest. Each value is CPython's `math`
function; where CPython raises (ValueError, OverflowError) the C answer is
written beside it. Every one is exact, so no host libm rounding is involved.

TABLES -- every function at 48 seeded arguments (specials and a spread over
its domain and the whole double range), with mpmath's answer at 200 bits plus
the argument's binary exponent, rounded once to double (CPython's own exact
`fmod`, `copysign`, `degrees` and `radians` for those). main.m31 checks its
answers against the tables at the bounds of tests/math/bounds.txt and prints
one `ok` line per function, so the bounds are checked on every CI target,
mpmath or not.

Run without arguments this script also checks that main.m31 embeds exactly
the block it would generate, and prints a STALE line (which main.out does not
have) if not.
"""
import math
import os
import random
import struct
import sys

try:
    import mpmath
except ImportError:
    # -I leaves out the user site, where `pip install --user mpmath` puts it.
    import site
    sys.path.append(site.getusersitepackages())
    import mpmath

SEED = 0x6D3331
COUNT = 48
NAN_BITS = 0x7FF8000000000000
INF = float("inf")
NAN = float("nan")
PI = math.pi

UNARY = {"asin": 1, "acos": 1, "atan": 1, "sinh": 2, "cosh": 2, "tanh": 2,
         "log2": 1, "log10": 1, "log1p": 1, "expm1": 1, "cbrt": 1,
         "to_degrees": 0, "to_radians": 0}
BINARY = {"atan2": 2, "hypot": 1, "fmod": 0, "copysign": 0}


def bits(x):
    if math.isnan(x):
        return NAN_BITS
    return struct.unpack("<q", struct.pack("<d", x))[0]


def from_bits(n):
    return struct.unpack("<d", struct.pack("<Q", n & ((1 << 64) - 1)))[0]


def c_answer(fn, *args, otherwise=NAN):
    """CPython's answer, or C's where CPython raises instead."""
    try:
        return fn(*args)
    except (ValueError, OverflowError):
        return otherwise


# (the m31 expression printed, the expected value)
SPECIALS = [
    ("math.atan2(0.0, 0.0)", math.atan2(0.0, 0.0)),
    ("math.atan2(-0.0, 0.0)", math.atan2(-0.0, 0.0)),
    ("math.atan2(0.0, -0.0)", math.atan2(0.0, -0.0)),
    ("math.atan2(-0.0, -0.0)", math.atan2(-0.0, -0.0)),
    ("math.atan2(0.0, -1.0)", math.atan2(0.0, -1.0)),
    ("math.atan2(-0.0, -1.0)", math.atan2(-0.0, -1.0)),
    ("math.atan2(1.0, 0.0)", math.atan2(1.0, 0.0)),
    ("math.atan2(-1.0, -0.0)", math.atan2(-1.0, -0.0)),
    ("math.atan2(1.0, math.inf())", math.atan2(1.0, INF)),
    ("math.atan2(-1.0, math.inf())", math.atan2(-1.0, INF)),
    ("math.atan2(1.0, -math.inf())", math.atan2(1.0, -INF)),
    ("math.atan2(-1.0, -math.inf())", math.atan2(-1.0, -INF)),
    ("math.atan2(math.inf(), math.inf())", math.atan2(INF, INF)),
    ("math.atan2(-math.inf(), math.inf())", math.atan2(-INF, INF)),
    ("math.atan2(math.inf(), -math.inf())", math.atan2(INF, -INF)),
    ("math.atan2(-math.inf(), -math.inf())", math.atan2(-INF, -INF)),
    ("math.atan2(math.inf(), 1.0)", math.atan2(INF, 1.0)),
    ("math.atan2(math.nan(), 1.0)", math.atan2(NAN, 1.0)),
    ("math.hypot(math.inf(), math.nan())", math.hypot(INF, NAN)),
    ("math.hypot(math.nan(), -math.inf())", math.hypot(NAN, -INF)),
    ("math.hypot(math.nan(), 1.0)", math.hypot(NAN, 1.0)),
    ("math.hypot(3.0, -4.0)", math.hypot(3.0, -4.0)),
    ("math.hypot(-0.0, 0.0)", math.hypot(-0.0, 0.0)),
    ("math.hypot(-2.5, -0.0)", math.hypot(-2.5, -0.0)),
    ("math.hypot(float.from_bits(0x7FEFFFFFFFFFFFFF), 1.0)", math.hypot(from_bits(0x7FEFFFFFFFFFFFFF), 1.0)),
    ("math.fmod(5.5, 0.0)", c_answer(math.fmod, 5.5, 0.0)),
    ("math.fmod(5.5, -0.0)", c_answer(math.fmod, 5.5, -0.0)),
    ("math.fmod(math.inf(), 2.0)", c_answer(math.fmod, INF, 2.0)),
    ("math.fmod(5.5, math.inf())", math.fmod(5.5, INF)),
    ("math.fmod(-5.5, -math.inf())", math.fmod(-5.5, -INF)),
    ("math.fmod(-0.0, 3.0)", math.fmod(-0.0, 3.0)),
    ("math.fmod(-7.5, 2.0)", math.fmod(-7.5, 2.0)),
    ("math.fmod(7.5, -2.0)", math.fmod(7.5, -2.0)),
    (f"math.fmod(float.from_bits({bits(1e22)}), 0.1)", math.fmod(1e22, 0.1)),
    (f"math.fmod(float.from_bits({bits(2e300)}), 3.0)", math.fmod(2e300, 3.0)),
    ("math.fmod(float.from_bits(0x7FEFFFFFFFFFFFFF), float.from_bits(3))", math.fmod(from_bits(0x7FEFFFFFFFFFFFFF), from_bits(3))),
    ("math.fmod(6.0, 3.0)", math.fmod(6.0, 3.0)),
    ("math.fmod(-6.0, 3.0)", math.fmod(-6.0, 3.0)),
    ("math.copysign(3.0, -0.0)", math.copysign(3.0, -0.0)),
    ("math.copysign(-3.0, 0.0)", math.copysign(-3.0, 0.0)),
    ("math.copysign(0.0, -1.0)", math.copysign(0.0, -1.0)),
    ("math.copysign(math.inf(), -2.0)", math.copysign(INF, -2.0)),
    ("math.tanh(1000.0)", math.tanh(1000.0)),
    ("math.tanh(-1000.0)", math.tanh(-1000.0)),
    ("math.tanh(22.0)", math.tanh(22.0)),
    ("math.tanh(-30.0)", math.tanh(-30.0)),
    ("math.tanh(math.inf())", math.tanh(INF)),
    ("math.tanh(-math.inf())", math.tanh(-INF)),
    ("math.tanh(-0.0)", math.tanh(-0.0)),
    ("math.sinh(-0.0)", math.sinh(-0.0)),
    ("math.sinh(-math.inf())", math.sinh(-INF)),
    ("math.sinh(1000.0)", c_answer(math.sinh, 1000.0, otherwise=INF)),
    ("math.sinh(-1000.0)", c_answer(math.sinh, -1000.0, otherwise=-INF)),
    ("math.cosh(-0.0)", math.cosh(-0.0)),
    ("math.cosh(-math.inf())", math.cosh(-INF)),
    ("math.cosh(-1000.0)", c_answer(math.cosh, -1000.0, otherwise=INF)),
    ("math.asin(-0.0)", math.asin(-0.0)),
    ("math.asin(1.0)", math.asin(1.0)),
    ("math.asin(-1.0)", math.asin(-1.0)),
    ("math.asin(1.5)", c_answer(math.asin, 1.5)),
    ("math.acos(1.0)", math.acos(1.0)),
    ("math.acos(-1.0)", math.acos(-1.0)),
    ("math.acos(-1.5)", c_answer(math.acos, -1.5)),
    ("math.atan(-0.0)", math.atan(-0.0)),
    ("math.atan(math.inf())", math.atan(INF)),
    ("math.atan(-math.inf())", math.atan(-INF)),
    ("math.log2(0.0)", c_answer(math.log2, 0.0, otherwise=-INF)),
    ("math.log2(-1.0)", c_answer(math.log2, -1.0)),
    ("math.log2(math.inf())", math.log2(INF)),
    ("math.log2(1024.0)", math.log2(1024.0)),
    ("math.log2(0.5)", math.log2(0.5)),
    ("math.log2(float.from_bits(1))", math.log2(from_bits(1))),
    ("math.log10(-0.0)", c_answer(math.log10, -0.0, otherwise=-INF)),
    ("math.log10(1000.0)", math.log10(1000.0)),
    ("math.log10(1.0)", math.log10(1.0)),
    ("math.log1p(-0.0)", math.log1p(-0.0)),
    ("math.log1p(-1.0)", c_answer(math.log1p, -1.0, otherwise=-INF)),
    ("math.log1p(-2.0)", c_answer(math.log1p, -2.0)),
    ("math.log1p(math.inf())", math.log1p(INF)),
    ("math.log1p(float.from_bits(1))", math.log1p(from_bits(1))),
    ("math.expm1(-0.0)", math.expm1(-0.0)),
    ("math.expm1(-math.inf())", math.expm1(-INF)),
    ("math.expm1(1000.0)", c_answer(math.expm1, 1000.0, otherwise=INF)),
    ("math.expm1(-50.0)", math.expm1(-50.0)),
    ("math.expm1(float.from_bits(1))", math.expm1(from_bits(1))),
    # Written out rather than asked of CPython: glibc's cbrt(27.0) is
    # 3.0000000000000004, an ulp off an answer that is exactly a double.
    ("math.cbrt(-8.0)", -2.0),
    ("math.cbrt(27.0)", 3.0),
    ("math.cbrt(1000.0)", 10.0),
    ("math.cbrt(-0.0)", math.cbrt(-0.0)),
    ("math.cbrt(-math.inf())", math.cbrt(-INF)),
    ("math.cbrt(math.nan())", math.cbrt(NAN)),
    ("math.to_degrees(math.HALF_TAU)", math.degrees(math.pi)),
    ("math.to_radians(180.0)", math.radians(180.0)),
    ("math.to_degrees(-0.0)", math.degrees(-0.0)),
]


# --- tables ----------------------------------------------------------------

def round_once(v):
    """A finite mpf rounded once to the nearest double, ties to even."""
    if v == 0:
        return 0.0
    sign, man, exp, bc = v._mpf_
    if exp + bc > 1030:
        mag = INF
    elif exp + bc < -1080:
        mag = 0.0
    else:
        try:
            mag = float(man << exp) if exp >= 0 else man / (1 << -exp)
        except OverflowError:
            mag = INF
    return -mag if sign else mag


def mp(fn, *xs):
    extra = max([math.frexp(x)[1] for x in xs if math.isfinite(x) and x != 0] + [0])
    with mpmath.workprec(200 + extra):
        return round_once(fn(*[mpmath.mpf(x) for x in xs]))


def reference(name, args):
    """C99 Annex F for the special values, mpmath for the rest."""
    if name in ("fmod", "copysign", "to_degrees", "to_radians"):
        fn = {"fmod": math.fmod, "copysign": math.copysign,
              "to_degrees": math.degrees, "to_radians": math.radians}[name]
        return c_answer(fn, *args)
    if name == "atan2":
        y, x = args
        if math.isnan(x) or math.isnan(y) or math.isinf(x) or math.isinf(y) or x == 0 or y == 0:
            return math.atan2(y, x)  # CPython follows Annex F here
        return mp(mpmath.atan2, y, x)
    if name == "hypot":
        x, y = args
        if math.isinf(x) or math.isinf(y) or math.isnan(x) or math.isnan(y):
            return math.hypot(x, y)
        return mp(mpmath.hypot, x, y)
    x = args[0]
    if math.isnan(x):
        return NAN
    if x == 0:
        return {"cosh": 1.0, "acos": PI / 2, "log2": -INF, "log10": -INF}.get(name, x)
    if math.isinf(x):
        return {"asin": NAN, "acos": NAN, "atan": math.copysign(PI / 2, x), "sinh": x, "cosh": INF,
                "tanh": math.copysign(1.0, x), "cbrt": x, "log2": NAN if x < 0 else x,
                "log10": NAN if x < 0 else x, "log1p": NAN if x < 0 else x,
                "expm1": -1.0 if x < 0 else x}[name]
    if name in ("asin", "acos") and abs(x) > 1:
        return NAN
    if name in ("log2", "log10") and x < 0:
        return NAN
    if name == "log1p" and x <= -1:
        return -INF if x == -1 else NAN
    if name in ("sinh", "cosh", "expm1") and abs(x) > 1000:
        if name == "expm1" and x < 0:
            return -1.0
        return INF if name == "cosh" or x > 0 else -INF
    if name == "tanh" and abs(x) > 40:
        return math.copysign(1.0, x)
    if name == "cbrt":
        return math.copysign(mp(mpmath.cbrt, abs(x)), x)
    fn = {"asin": mpmath.asin, "acos": mpmath.acos, "atan": mpmath.atan, "sinh": mpmath.sinh,
          "cosh": mpmath.cosh, "tanh": mpmath.tanh, "log2": lambda v: mpmath.log(v, 2),
          "log10": mpmath.log10, "log1p": mpmath.log1p, "expm1": mpmath.expm1}[name]
    return mp(fn, x)


def any_double(rng):
    return from_bits(rng.getrandbits(1) << 63 | rng.randint(0, 2046) << 52 | rng.getrandbits(52))


def domain(rng, name):
    """One argument where the function is interesting."""
    if name in ("asin", "acos"):
        return rng.uniform(-1.0, 1.0) if rng.random() < 0.7 else rng.choice((1.0, -1.0)) * (1.0 - 2.0**-rng.randint(1, 52))
    if name in ("sinh", "cosh"):
        return rng.uniform(-25.0, 25.0) if rng.random() < 0.6 else rng.uniform(-711.0, 711.0)
    if name == "tanh":
        return rng.uniform(-25.0, 25.0) if rng.random() < 0.5 else rng.uniform(-1.0, 1.0)
    if name in ("log2", "log10"):
        return 1.0 + rng.uniform(-1e-6, 1e-6) if rng.random() < 0.3 else math.ldexp(rng.random() + 0.5, rng.randint(-1074, 1023))
    if name == "log1p":
        return rng.uniform(-1.0, 1.0) if rng.random() < 0.6 else rng.random() * 2.0**-rng.randint(1, 60)
    if name == "expm1":
        return rng.uniform(-1.0, 1.0) if rng.random() < 0.5 else rng.uniform(-45.0, 709.7)
    return rng.uniform(-10.0, 10.0)


def unary_args(rng, name):
    xs = [0.0, -0.0, 1.0, -1.0, 0.5, 22.0, 1e22, 1e300, -1e300, 2.0**1023, from_bits(1),
          -from_bits(1), INF, -INF, NAN]
    while len(xs) < COUNT:
        xs.append(domain(rng, name) if rng.random() < 0.7 else any_double(rng))
    return [(x,) for x in xs]


def binary_args(rng, name):
    pairs = [(0.0, 0.0), (-0.0, -1.0), (1.0, -INF), (INF, -INF), (NAN, 1.0), (1e300, 1e-300),
             (from_bits(1), 3.0), (3.0, from_bits(1)), (2.0**1023, 2.0**1023), (-7.5, 2.0)]
    while len(pairs) < COUNT:
        if rng.random() < 0.5:
            pairs.append((rng.uniform(-10.0, 10.0), rng.uniform(-10.0, 10.0)))
        else:
            pairs.append((any_double(rng), any_double(rng)))
    return pairs


def tables():
    rng = random.Random(SEED)
    out = []
    for name in UNARY:
        out.append((name, unary_args(rng, name)))
    for name in BINARY:
        out.append((name, binary_args(rng, name)))
    return out


def block():
    lines = ["// BEGIN GENERATED -- by `python3 -I oracle.py block`; do not edit"]
    for expression, _ in SPECIALS:
        lines.append(f"print({expression});")
    for name, cases in tables():
        bound = UNARY.get(name, BINARY.get(name))
        lines.append(f'check("{name}", {name.upper()}, {len(cases[0])}, {bound});')
    for name, cases in tables():
        values = []
        for args in cases:
            values += [bits(a) for a in args] + [bits(reference(name, args))]
        lines.append("")  # m31c -fmt puts a blank line between items
        lines.append(f"const List<int> {name.upper()} = [")
        for i in range(0, len(values), 4):
            # Hex, as the language wants for a bit pattern: INT_MIN (-0.0) has
            # no decimal literal.
            lines.append("    " + ", ".join(f"0x{v & ((1 << 64) - 1):016X}" for v in values[i:i + 4]) + ",")
        lines[-1] = lines[-1].rstrip(",")
        lines.append("];")
    lines += ["", "// END GENERATED"]
    return "\n".join(lines) + "\n"


def show(x):
    """A float the way the language prints it."""
    if math.isnan(x):
        return "nan"
    if x == 0:
        return "-0" if math.copysign(1.0, x) < 0 else "0"
    if math.isfinite(x) and x == int(x) and abs(x) < 2**53:
        return str(int(x))
    return repr(x)


def expected():
    out = [show(value) for _, value in SPECIALS]
    for name, cases in tables():
        bound = UNARY.get(name, BINARY.get(name))
        out.append(f"{name} ok: {len(cases)} cases within {bound} ulp")
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(here, "main.m31")) as f:
        source = f.read()
    start = source.find("// BEGIN GENERATED")
    end = source.find("// END GENERATED")
    embedded = source[start:source.find("\n", end) + 1] if start >= 0 and end >= 0 else ""
    if embedded != block():
        out.append("STALE: main.m31 does not embed the block this script generates")
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    if sys.argv[1:] == ["block"]:
        sys.stdout.write(block())
    elif len(sys.argv) == 1:
        sys.stdout.write(expected())
    else:
        print(__doc__.split("\n\n")[1], file=sys.stderr)
        sys.exit(2)
