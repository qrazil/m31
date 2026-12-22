#!/usr/bin/env python3
"""main.m31's word-frequency tool, written again in CPython.

    python3 -I oracle.py < main.in | diff - main.out

Lines are split as `io.read_line_of` splits them: on `\\n`, with one `\\r`
before it dropped and a last line without a newline still a line. Case is
`str.lower` (full case mapping, as `unicode.lower`), words are `str.split()`
after the punctuation is replaced by spaces, and `format(x, '.1f')` is what
`x.to_fixed(1)` promises. `rjust` is `text.pad_left` (code points).

`unicode.width` is checked only on text where it is plain: every character is
asserted to be neither East Asian wide nor a mark, so a cell is a code point
and a control character (the tabs) is none.
"""
import sys
import unicodedata

PUNCTUATION = [".", ",", ";", ":", "!", "?", '"', "(", ")", "-"]


def read_lines(data):
    lines = data.split(b"\n")
    if lines and lines[-1] == b"":
        lines.pop()
    out = []
    for raw in lines:
        if raw.endswith(b"\r"):
            raw = raw[:-1]
        out.append(raw.decode("utf-8"))
    return out


def width(line):
    cells = 0
    for c in line:
        assert unicodedata.east_asian_width(c) not in ("W", "F"), c
        assert not unicodedata.category(c).startswith("M"), c
        if unicodedata.category(c) in ("Cc", "Cf"):
            continue
        cells += 1
    return cells


def words_of(line):
    cleaned = line.lower()
    for mark in PUNCTUATION:
        cleaned = cleaned.replace(mark, " ")
    return cleaned.split()


def main():
    top = 12
    lines = read_lines(sys.stdin.buffer.read())
    counts = {}
    blank = 0
    words = 0
    widest = 0
    for line in lines:
        if line.strip(" \t\n\r\f\v") == "":
            blank += 1
        widest = max(widest, width(line))
        for word in words_of(line):
            words += 1
            counts[word] = counts.get(word, 0) + 1
    order = sorted(counts, key=lambda w: w.encode("utf-8"))
    order = sorted(order, key=lambda w: -counts[w])
    once = sum(1 for w in order if counts[w] == 1)
    out = []
    out.append("lines: %d (blank: %d)" % (len(lines), blank))
    out.append("words: %d" % words)
    out.append("distinct: %d (seen once: %d)" % (len(order), once))
    out.append("widest line: %d cells" % widest)
    out.append("top %d:" % top)
    for word in order[:top]:
        share = float(counts[word]) * 100.0 / float(words)
        out.append(
            str(counts[word]).rjust(4) + "  " + format(share, ".1f").rjust(5) + "%  " + word
        )
    sys.stdout.write("\n".join(out) + "\n")


main()
