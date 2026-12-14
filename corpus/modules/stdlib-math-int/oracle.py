#!/usr/bin/env python3
"""The expected output of main.m31: math's int helpers and constants.

    python3 -I oracle.py | diff - main.out       # empty when the case is right

Every answer is CPython's: `math.gcd`, `math.lcm`, `pow` on ints, `min`/`max`
for clamp and fclamp, and the bit patterns of `math.tau`, `math.pi` and
`math.e` by `struct`, printed as the signed ints `to_bits()` gives. The
arguments are listed once here, in CASES, and main.m31 must ask them in the
same order: this script checks that each line of its own appears in
main.m31, and prints a STALE line (which main.out does not have) if not.
"""
import math
import os
import struct

INT_MIN = -(2**63)
INT_MAX = 2**63 - 1
INF = float("inf")


def bits(x):
    return struct.unpack("<q", struct.pack("<d", x))[0]


def show(x):
    """A float the way the language prints it."""
    if isinstance(x, int):
        return str(x)
    if math.isnan(x):
        return "nan"
    if x == 0:
        return "-0" if math.copysign(1.0, x) < 0 else "0"
    if math.isfinite(x) and x == int(x) and abs(x) < 2**53:
        return str(int(x))
    return repr(x)


def clamp(value, low, high):
    return min(max(value, low), high)


# (the m31 expression printed, the expected value)
CASES = [
    # main.m31 binds the constants to locals first: `m31c -fmt` currently
    # prints `math.TAU.to_bits()` back as `math.TAU.to_bits`.
    ("tau.to_bits()", bits(math.tau)),
    ("half_tau.to_bits()", bits(math.pi)),
    ("euler.to_bits()", bits(math.e)),
    ("math.gcd(12, 18)", math.gcd(12, 18)),
    ("math.gcd(-4, 6)", math.gcd(-4, 6)),
    ("math.gcd(4, -6)", math.gcd(4, -6)),
    ("math.gcd(0, 0)", math.gcd(0, 0)),
    ("math.gcd(0, -9)", math.gcd(0, -9)),
    ("math.gcd(17, 5)", math.gcd(17, 5)),
    ("math.gcd(INT_MIN, 6)", math.gcd(INT_MIN, 6)),
    ("math.gcd(INT_MIN, -1)", math.gcd(INT_MIN, -1)),
    ("math.gcd(INT_MAX, INT_MIN)", math.gcd(INT_MAX, INT_MIN)),
    ("math.gcd(1 << 62, INT_MIN)", math.gcd(1 << 62, INT_MIN)),
    ("math.lcm(4, 6)", math.lcm(4, 6)),
    ("math.lcm(-4, 6)", math.lcm(-4, 6)),
    ("math.lcm(0, 7)", math.lcm(0, 7)),
    ("math.lcm(7, 0)", math.lcm(7, 0)),
    ("math.lcm(21, 6)", math.lcm(21, 6)),
    ("math.lcm(1 << 61, 6)", math.lcm(1 << 61, 6)),
    ("math.lcm(INT_MAX, -1)", math.lcm(INT_MAX, -1)),
    ("math.int_pow(2, 10)", pow(2, 10)),
    ("math.int_pow(0, 0)", pow(0, 0)),
    ("math.int_pow(7, 0)", pow(7, 0)),
    ("math.int_pow(0, 5)", pow(0, 5)),
    ("math.int_pow(-3, 3)", pow(-3, 3)),
    ("math.int_pow(-2, 63)", pow(-2, 63)),
    ("math.int_pow(2, 62)", pow(2, 62)),
    ("math.int_pow(-1, 1000000000000000001)", pow(-1, 1000000000000000001)),
    ("math.int_pow(1, INT_MAX)", pow(1, INT_MAX)),
    ("math.int_pow(10, 18)", pow(10, 18)),
    ("math.int_pow(3, 39)", pow(3, 39)),
    ("math.clamp(5, 1, 10)", clamp(5, 1, 10)),
    ("math.clamp(-5, 1, 10)", clamp(-5, 1, 10)),
    ("math.clamp(50, 1, 10)", clamp(50, 1, 10)),
    ("math.clamp(3, 3, 3)", clamp(3, 3, 3)),
    ("math.clamp(INT_MIN, -1, 1)", clamp(INT_MIN, -1, 1)),
    ("math.fclamp(0.5, 0.0, 1.0)", clamp(0.5, 0.0, 1.0)),
    ("math.fclamp(-2.5, -1.0, 1.0)", clamp(-2.5, -1.0, 1.0)),
    ("math.fclamp(2.5, -1.0, 1.0)", clamp(2.5, -1.0, 1.0)),
    ("math.fclamp(math.inf(), -1.0, 1.0)", clamp(INF, -1.0, 1.0)),
    ("math.fclamp(-0.0, 0.0, 1.0)", -0.0),  # equal to the bound: value itself
    ("math.fclamp(0.0, -0.0, -0.0)", 0.0),
    ("math.fclamp(math.nan(), 0.0, 1.0)", float("nan")),
    ("math.fclamp(5.0, 0.0 - math.inf(), math.inf())", clamp(5.0, -INF, INF)),
]


def expected():
    out = [show(value) for _, value in CASES]
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(here, "main.m31")) as f:
        lines = [line.strip() for line in f]
    asked = [line[len("print("):-len(");")] for line in lines if line.startswith("print(")]
    if asked != [expression for expression, _ in CASES]:
        out.append("STALE: main.m31 does not ask the cases this script lists")
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    print(expected(), end="")
