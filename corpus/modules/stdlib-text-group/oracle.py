#!/usr/bin/env python3
"""The expected output of main.m31, computed with CPython.

    python3 -I oracle.py | diff - main.out

Ints are `f'{n:,}'` and floats `f'{x:,.{p}f}'`; the float's own text is
`format(x, f'.{p}f')`, which is what `x.to_fixed(p)` promises to print. Other
separators are `,` swapped for them, CPython's format spec having only `,` and
`_`. The lines main.m31 marks OURS have no CPython spelling and are written out
here by hand, from the docstring of `text.group_digits`.
"""
import struct

out = []


def p(s):
    out.append(s)


def int_row(n):
    p("int %d -> %s" % (n, f"{n:,}"))


def float_row(x, places):
    fixed = format(x, f".{places}f")
    p("float %s -> %s" % (fixed, format(x, f",.{places}f")))


def from_bits(b):
    return struct.unpack("<d", struct.pack("<q", b))[0]


power = 1
for k in range(19):
    int_row(power)
    int_row(power - 1)
    int_row(-power)
    int_row(power + power // 7)
    if k < 18:
        power *= 10
int_row(0)
int_row(9223372036854775807)
int_row(-9223372036854775808)
for n in (1000, 999, -1000, -999):
    int_row(n)

seed = 12345
for i in range(200):
    seed = (seed * 1103515245 + 12345) % 2147483648
    value = seed * (seed % 4096 + 1)
    if i % 2 == 1:
        value = -value
    int_row(value)

for x, places in ((1234.5, 2), (-1234.567, 3), (0.001, 2), (999.995, 2),
                  (999999.5, 0), (1e15, 1), (123456789.125, 2), (-0.0, 2),
                  (1e22, 0), (from_bits(9221120237041090560), 2),
                  (from_bits(9218868437227405312), 2),
                  (from_bits(-4503599627370496), 2)):
    float_row(x, places)
seed = 777
for i in range(100):
    seed = (seed * 1103515245 + 12345) % 2147483648
    x = float(seed) * float(seed % 1000 + 1) / 64.0
    if i % 3 == 0:
        x = -x
    float_row(x, i % 5)

p("sep _ " + f"{1234567:_}")
p("sep space " + format(-1234567.891, ",.3f").replace(",", " "))
p("sep . " + f"{1234567:,}".replace(",", "."))
p("sep long " + f"{1234567:,}".replace(",", "<>"))
p("sep empty 1234567")

p("OURS empty []")
p("OURS sign only -")
p("OURS plus " + f"{1234567:+,}")
p("OURS nan nan")
p("OURS -inf -inf")
p("OURS exponent 1,234,567e+17")
p("OURS stops early 12,345abc6789")
p("OURS no leading digits abc1234567")
p("OURS leading zeros 0,001,234")
p("OURS non-ASCII digits are not digits １２３４")

print("\n".join(out))
