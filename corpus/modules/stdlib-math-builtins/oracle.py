#!/usr/bin/env python3
"""The expected output of main.m31, from the host C library, never m31c.

    python3 -I oracle.py | diff - main.out       # empty when the case is right

sqrt, trunc, floor, ceil, round, fabs, copysign and fma are exactly rounded
IEEE operations, so the C library's answers are the only right ones, bit for
bit, and they do not depend on which libm computed them. ARGS, SIGNS and
FMA_CASES must stay in step with main.m31. A NaN prints as `nan` (its sign
and payload differ between x86-64 and aarch64); every other answer prints as
its bit pattern, which tells -0.0 from 0.0.
"""
import ctypes
import ctypes.util
import math
import struct

libm = ctypes.CDLL(ctypes.util.find_library("m"))
for name in ("sqrt", "trunc", "floor", "ceil", "round", "fabs"):
    getattr(libm, name).restype = ctypes.c_double
    getattr(libm, name).argtypes = [ctypes.c_double]
libm.copysign.restype = ctypes.c_double
libm.copysign.argtypes = [ctypes.c_double] * 2
libm.fma.restype = ctypes.c_double
libm.fma.argtypes = [ctypes.c_double] * 3

INF = float("inf")
NAN = float("nan")
ARGS = [0.0, -0.0, 0.3, -0.3, 0.5, -0.5, 1.5, -1.5, 2.5, -2.5,
        0.49999999999999994, -0.49999999999999994,
        4503599627370495.5, -4503599627370495.5, 4503599627370497.0,
        -4503599627370497.0, 9223372036854775808.0, -9223372036854775808.0,
        1e300, -1e300, 5e-324, -5e-324, 1e-310, 2.0, 1.0 / 3.0, -7.75,
        INF, -INF, NAN]
SIGNS = [1.0, -1.0, 0.0, -0.0, INF, -INF]
FMA_CASES = [
    (0.1, 10.0, -1.0),
    (1.0 + 2.0 ** -52, 1.0 - 2.0 ** -52, -1.0),
    (2.0 ** 27 + 1.0, 2.0 ** 27 + 1.0, -(2.0 ** 54)),
    (1e308, 10.0, -1e308),
    (5e-324, 0.5, 0.0),
    (5e-324, 1.5, 0.0),
    (2.2250738585072014e-308, 0.5, 5e-324),
    (-0.0, 1.0, 0.0),
    (0.0, -1.0, -0.0),
    (1.0, 1.0, -1.0),
    (INF, 0.0, 1.0),
    (INF, 1.0, -INF),
    (3.0, 7.0, NAN),
    (-2.5, 4.0, 10.0),
]


def show(x):
    if math.isnan(x):
        return "nan"
    return str(struct.unpack("<q", struct.pack("<d", x))[0])


def main():
    for name in ("sqrt", "trunc", "floor", "ceil", "round", "fabs"):
        f = getattr(libm, name)
        for x in ARGS:
            print(name + " " + show(f(x)))
    for sign in SIGNS:
        for x in ARGS:
            print("copysign " + show(libm.copysign(x, sign)))
    for x, y, z in FMA_CASES:
        print("fma " + show(libm.fma(x, y, z)))


main()
