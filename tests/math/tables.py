#!/usr/bin/env python3
"""Writes, and checks, the tables and constants of lib/math.m31's exp and log.

    python3 -I tests/math/tables.py          print them, in m31
    python3 -I tests/math/tables.py --check  exit 1 unless lib/math.m31
                                             holds exactly these values

Everything is computed with mpmath at 300 bits and rounded once to double.

exp (exp_table):
  EXP2_HIGH[i]        2^(i/128), i in 0 .. 128
  EXP2_LOW[i]         the double nearest 2^(i/128) - EXP2_HIGH[i]
  EXP_STEPS_PER_UNIT  128/ln2
  EXP_STEP_HIGH       ln2/128 cut to a multiple of 2^-43 (36 significant
                      bits, so k * EXP_STEP_HIGH is exact for |k| < 2^17)
  EXP_STEP_LOW        the double nearest ln2/128 - EXP_STEP_HIGH

log (log_table), for c = i/128 with i in 91 .. 182 (LOG_FIRST = 91):
  LOG_C_HIGH[i - 91]     log(c)
  LOG_C_LOW[i - 91]      the double nearest log(c) - LOG_C_HIGH
  LOG_C_INVERSE[i - 91]  1/c = 128/i
"""
import math
import re
import sys

try:
    import mpmath
except ImportError:
    import site
    sys.path.append(site.getusersitepackages())
    import mpmath

mpmath.mp.prec = 300
LOG_FIRST, LOG_LAST = 91, 181


def split(exact):
    high = float(exact)
    return high, float(exact - mpmath.mpf(high))


def values():
    lists = {"EXP2_HIGH": [], "EXP2_LOW": [], "LOG_C_HIGH": [], "LOG_C_LOW": [], "LOG_C_INVERSE": []}
    for i in range(128):
        h, l = split(mpmath.power(2, mpmath.mpf(i) / 128))
        lists["EXP2_HIGH"].append(h)
        lists["EXP2_LOW"].append(l)
    for i in range(LOG_FIRST, LOG_LAST + 1):
        h, l = split(mpmath.log(mpmath.mpf(i) / 128))
        lists["LOG_C_HIGH"].append(h)
        lists["LOG_C_LOW"].append(l)
        lists["LOG_C_INVERSE"].append(128 / i)
    step = mpmath.log(2) / 128
    step_high = math.floor(step * 2**43) / 2**43
    consts = {
        "EXP_STEPS_PER_UNIT": float(128 / mpmath.log(2)),
        "EXP_STEP_HIGH": step_high,
        "EXP_STEP_LOW": float(step - mpmath.mpf(step_high)),
        "LOG_FIRST": LOG_FIRST,
    }
    return lists, consts


def lines(values, width=79):
    out, line = [], "   "
    for j, v in enumerate(values):
        item = " " + repr(v) + ("," if j < len(values) - 1 else "")
        if len(line) + len(item) > width:
            out.append(line)
            line = "   "
        line += item
    out.append(line)
    return "\n".join(out)


def check(text, lists, consts):
    ok = True
    for name, want in lists.items():
        m = re.search(r"const List<float> " + name + r" = \[(.*?)\];", text, re.S)
        got = [float(v) for v in m.group(1).replace("\n", " ").split(",")] if m else None
        if got != want:
            print(f"FAIL {name} differs from tests/math/tables.py")
            ok = False
    for name, want in consts.items():
        m = re.search(r"const (?:float|int) " + name + r" = ([^;]+);", text)
        if m is None or float(m.group(1)) != want:
            print(f"FAIL {name} differs from tests/math/tables.py")
            ok = False
    if ok:
        print("ok   exp and log tables match tests/math/tables.py")
    return ok


def main(argv):
    lists, consts = values()
    if argv[1:] == ["--check"]:
        return 0 if check(open("lib/math.m31").read(), lists, consts) else 1
    for name, v in consts.items():
        kind = "int" if isinstance(v, int) else "float"
        print(f"const {kind} {name} = {v!r};")
    for name, vs in lists.items():
        print(f"const List<float> {name} = [\n{lines(vs)}\n];")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
