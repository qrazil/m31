#!/usr/bin/env python3
"""main.m31's export summary, written again in CPython.

    python3 -I oracle.py < main.in | diff - main.out

Lines are `text.lines`: split on `\\n`, a `\\r` before it dropped, a final
newline a terminator. `text.parse_int`'s grammar and its three reasons are
written out (an optional sign, then ASCII digits, inside a 64-bit int), and
the sentences are `ParseError.to_str`'s. A price is accepted only if it is a
plain decimal, which `float()` and `str.parse_float` read alike; the script
asserts every accepted price has that shape. `format(x, '.Nf')` is
`x.to_fixed(N)`, `rjust`/`ljust` are `text.pad_left`/`pad_right`.
"""
import re
import sys

FIELDS = 6
INT_MIN, INT_MAX = -(2**63), 2**63 - 1


def lines_of(s):
    parts = s.split("\n")
    if parts[-1] == "":
        parts.pop()
    return [p[:-1] if p.endswith("\r") else p for p in parts]


def parse_int(s):
    body = s[1:] if s[:1] in ("+", "-") else s
    if body == "":
        return None, "no digits to parse"
    if not all("0" <= c <= "9" for c in body):
        return None, "invalid digit"
    n = int(s)
    if n < INT_MIN or n > INT_MAX:
        return None, "the number is outside an int's range"
    return n, None


def parse_price(s):
    try:
        x = float(s)
    except ValueError:
        return None
    assert re.fullmatch(r"-?[0-9]+(\.[0-9]+)?", s), s
    return x


def problem_with(fields):
    if len(fields) != FIELDS:
        return "expected %d fields, got %d" % (FIELDS, len(fields))
    if fields[1] == "":
        return "empty region"
    _, reason = parse_int(fields[3])
    if reason is not None:
        return 'qty "%s": %s' % (fields[3], reason)
    if parse_price(fields[4]) is None:
        return 'price "%s" is not a number' % fields[4]
    return ""


class Totals:
    def __init__(self):
        self.rows = 0
        self.quantity = 0
        self.revenue = 0.0

    def add(self, quantity, amount):
        self.rows += 1
        self.quantity += quantity
        self.revenue = self.revenue + amount


def average(t):
    if t.quantity == 0:
        return "-"
    return format(t.revenue / float(t.quantity), ".3f")


def row(name, t):
    return (
        name.ljust(8)
        + str(t.rows).rjust(5)
        + str(t.quantity).rjust(6)
        + format(t.revenue, ".2f").rjust(10)
        + average(t).rjust(8)
    )


def main():
    out = []
    lines = lines_of(sys.stdin.buffer.read().decode("utf-8"))
    comments = blanks = records = zero_rows = 0
    has_header = False
    rejected = []
    by_region = {}
    by_tag = {}
    dates = []
    grand = Totals()
    for index, line in enumerate(lines):
        where = "line %d: " % (index + 1)
        if line.strip(" \t\n\r\f\v") == "":
            blanks += 1
            continue
        if line.startswith("#"):
            comments += 1
            continue
        if not has_header:
            has_header = True
            continue
        records += 1
        fields = line.split("\t")
        problem = problem_with(fields)
        if problem:
            rejected.append(where + problem)
            continue
        quantity, _ = parse_int(fields[3])
        if quantity == 0:
            zero_rows += 1
            continue
        amount = float(quantity) * parse_price(fields[4])
        totals = by_region.setdefault(fields[1], Totals())
        totals.add(quantity, amount)
        grand.add(quantity, amount)
        if fields[5] != "":
            for tag in fields[5].split(","):
                by_tag[tag] = by_tag.get(tag, 0) + 1
        dates.append(fields[0])
    out.append(
        "read %d lines: %d comments, %d blank, 1 header, %d records"
        % (len(lines), comments, blanks, records)
    )
    out.append("rejected %d:" % len(rejected))
    for reason in rejected:
        out.append("  " + reason)
    out.append("kept %d (dropped %d with qty 0)" % (grand.rows, zero_rows))
    dates.sort(key=lambda d: d.encode("utf-8"))
    out.append("dates %s .. %s" % (dates[0], dates[-1]))
    out.append("")
    out.append("region".ljust(8) + "rows".rjust(5) + "qty".rjust(6) + "revenue".rjust(10) + "avg".rjust(8))
    for region in sorted(by_region, key=lambda r: r.encode("utf-8")):
        out.append(row(region, by_region[region]))
    out.append(row("total", grand))
    out.append("")
    tags = sorted(by_tag, key=lambda t: t.encode("utf-8"))
    out.append("tags: " + " ".join("%s=%d" % (t, by_tag[t]) for t in tags))
    sys.stdout.write("\n".join(out) + "\n")


main()
