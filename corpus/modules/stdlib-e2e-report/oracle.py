#!/usr/bin/env python3
"""main.m31's order report, written again in CPython.

    python3 -I oracle.py < main.in | diff - main.out

`f'{n:,}'` and `format(x, ',.2f')` are `text.group_digits` over `to_str` and
`to_fixed(2)`. Padding counts terminal cells the way `unicode.width` does for
the characters main.in uses: East Asian wide or fullwidth is two, everything
else one; any mark or control is refused here rather than guessed at.
`unicode.pad`'s `Center` puts the odd cell on the right, as `format(s, '^n')`.
`unicode.wrap` is `textwrap.wrap(" ".join(s.split()), n,
break_on_hyphens=False)`, its words here all shorter than a line.
"""
import sys
import textwrap
import unicodedata


def cells(s):
    n = 0
    for c in s:
        assert unicodedata.category(c)[0] not in ("M", "C"), c
        n += 2 if unicodedata.east_asian_width(c) in ("W", "F") else 1
    return n


def pad(s, columns, align):
    fill = max(0, columns - cells(s))
    if align == "left":
        return s + " " * fill
    if align == "right":
        return " " * fill + s
    left = fill // 2
    return " " * left + s + " " * (fill - left)


def table_row(row, widths):
    padded = [pad(c, w, "left" if i == 0 else "right") for i, (c, w) in enumerate(zip(row, widths))]
    return "  ".join(padded).rstrip(" \t\n\r\f\v")


def money(x):
    return format(x, ",.2f")


def main():
    title = note = ""
    orders = []
    for raw in sys.stdin.buffer.read().decode("utf-8").split("\n"):
        line = raw[:-1] if raw.endswith("\r") else raw
        fields = line.split("\t")
        if fields[0] == "title":
            title = fields[1]
        elif fields[0] == "note":
            note = fields[1]
        elif len(fields) == 3 and fields[0] != "item":
            orders.append((fields[0], int(fields[1]), float(fields[2])))
    rows = [["Item", "Units", "Unit price", "Amount"]]
    total_units = 0
    total_amount = 0.0
    for item, units, price in orders:
        amount = float(units) * price
        total_units += units
        total_amount = total_amount + amount
        rows.append([item, f"{units:,}", money(price), money(amount)])
    footer = ["Total", f"{total_units:,}", "", money(total_amount)]
    widths = [max(cells(r[i]) for r in rows + [footer]) for i in range(4)]
    rule = "  ".join("-" * w for w in widths)
    table_width = sum(widths) + 2 * (len(widths) - 1)
    out = []
    out.append(pad(title, table_width, "center").rstrip(" \t\n\r\f\v"))
    out.append("=" * table_width)
    out.append(table_row(rows[0], widths))
    out.append(rule)
    for row in rows[1:]:
        out.append(table_row(row, widths))
    out.append(rule)
    out.append(table_row(footer, widths))
    out.append("")
    mean = total_amount / float(total_units)
    out.append("%d lines, mean price per unit %s" % (len(orders), format(mean, ".4f")))
    out.append("")
    for line in textwrap.wrap(" ".join(note.split()), table_width - 2, break_on_hyphens=False):
        out.append("  " + line)
    sys.stdout.write("\n".join(out) + "\n")


main()
