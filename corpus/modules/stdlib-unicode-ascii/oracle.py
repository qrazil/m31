#!/usr/bin/env python3
"""The expected output of main.m31, from CPython, never m31c.

    python3 -I oracle.py | diff - main.out       # empty when the case is right

str.upper(), str.lower() (with the final sigma rule) and str.casefold()
are Unicode's full default case mappings; every character used here maps
the same in Unicode 15.0 (CPython 3.12) and 16.0 (lib/text/unicode.m31).
CASES must stay in step with main.m31.
"""
ASCII = "".join(chr(c) for c in range(128))
CASES = [
    ("all 128", ASCII),
    ("all 128 after e-acute", "é" + ASCII),
    ("all 128 before a final sigma", ASCII + "ΑΣ"),
    ("all 128 around ΟΔΟΣ", ASCII[:64] + "ΟΔΟΣ" + ASCII[64:]),
    ("127", chr(127)),
    ("128", chr(128)),
    ("127 128 mixed", "".join(chr(c) for c in (65, 127, 128, 97, 90, 122))),
    ("sigma after an ASCII letter", "AΣ"),
    ("sigma after a digit", "1Σ"),
    ("sigma then apostrophe then a letter", "ΟΔΟΣ's"),
    ("sigma then a full stop then a letter", "ΟΔΟΣ.a"),
    ("sigma then a space then a letter", "ΟΔΟΣ a"),
    ("sigma before an ASCII letter", "Σa"),
    ("mixed case words", "Hello ΚΌΣΜΕ, Straße and École"),
]


def hexed(s):
    return s.encode("utf-8").hex()


for name, text in CASES:
    print(name)
    print("  in    " + hexed(text))
    print("  upper " + hexed(text.upper()))
    print("  lower " + hexed(text.lower()))
    print("  fold  " + hexed(text.casefold()))
