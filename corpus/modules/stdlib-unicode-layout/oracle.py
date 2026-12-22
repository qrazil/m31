#!/usr/bin/env python3
"""The expected output of main.m31.

    python3 -I oracle.py | diff - main.out

ASCII rows are CPython's: `pad` is `format(s, f"{fill}{align}{n}")` with
`<`, `>` and `^`, and `wrap` is `textwrap.wrap` on the text with its runs of
space collapsed, `break_long_words=True`, `break_on_hyphens=False`, each line
with trailing spaces stripped. That strip is the one difference: when a long
word is due next and only its space fits, `textwrap` ends the line in that
space; `unicode.wrap` does not. Stripping cannot change anything else, as a
`textwrap` line never ends in a space otherwise.

The space is `str.trim`'s six bytes; `str.split()` with no argument splits on
those and more, but main.m31 never writes the others into an ASCII row.

HAND rows count terminal cells, which CPython cannot: each is the module's
promise worked out by hand and written here as a literal, with the
reasoning beside it.
"""
import textwrap

out = []


def p(s):
    out.append(s)


def show(xs):
    return "%d [%s]" % (len(xs), "|".join(xs))


def b(s):
    return "[" + s + "]"


def pad(s, n, align, fill=" "):
    return format(s, f"{fill}{align}{n}")


def wrap(s, n):
    lines = textwrap.wrap(" ".join(s.split()), width=n,
                          break_long_words=True, break_on_hyphens=False)
    return [line.rstrip(" ") for line in lines]


# --- pad, ASCII ---------------------------------------------------------------
for s in ["", "a", "ab", "abc", "hello", "hello world"]:
    for n in range(13):
        p("pad %s %d L %s R %s C %s C* %s" % (
            b(s), n, b(pad(s, n, "<")), b(pad(s, n, ">")), b(pad(s, n, "^")),
            b(pad(s, n, "^", "*"))))
p("pad zero fill " + pad("42", 6, ">", "0"))
p("pad an accented fill " + pad("x", 4, "<", "é"))

# --- pad, by cells: HAND-VERIFIED ---------------------------------------------
KAN, JI = "漢", "字"
p("HAND cjk L " + b(KAN + JI + "  "))          # 4 cells + 2
p("HAND cjk R " + b("  " + KAN + JI))
p("HAND cjk C " + b(" " + KAN + JI + "  "))    # 3 missing: 1 left, 2 right
p("HAND cjk already wide " + b(KAN + JI))      # 4 >= 3: unchanged
p("HAND combining mark counts zero " + b("  é"))  # 1 cell + 2
p("HAND emoji with skin tone is two " + b("\U0001f44d\U0001f3fd  "))
p("HAND flag is two " + b(" \U0001f1ec\U0001f1e7  "))  # 3 missing: 1, 2
p("HAND ZWJ family is two " + b(".\U0001f468‍\U0001f469‍\U0001f467"))
p("HAND fill with a combining mark is one cell " + b("xéé"))
# name, its width, padded to 8 cells, width right-aligned in 3
for name, cells in (("id", 2), ("名前", 4), ("café", 4),
                    ("\U0001f600ok", 4)):
    p("HAND table |%s%s|%3d|" % (name, " " * (8 - cells), cells))

# --- wrap, ASCII ----------------------------------------------------------------
TEXTS = [
    "",
    "   ",
    "word",
    "the quick brown fox jumps over the lazy dog",
    "  leading and   inner\tand trailing \n space\r\n ",
    "abcd efghij",
    "ab cdefghij",
    "abc defghijklm",
    "a b c d e f g h i j k l m n o p",
    "supercalifragilisticexpialidocious is a long word",
    "x yy zzz wwww vvvvv uuuuuu ttttttt ssssssss",
    "line\none\x0bvertical\x0cform feed",
]
for t, s in enumerate(TEXTS):
    for n in range(1, 16):
        p("wrap %d %d %s" % (t, n, show(wrap(s, n))))

LETTERS = "abcdefghijklmnopqrstuvwxyz"
SPACES = " \t\n\r\x0c\x0b"
seed = 31


def step():
    global seed
    seed = (seed * 1103515245 + 12345) % 2147483648
    return seed


for t in range(60):
    parts = []
    word_count = step() % 12
    for _ in range(word_count):
        length = step() % 14 + 1
        for _ in range(length):
            parts.append(LETTERS[step() % 26])
        gap = step() % 3 + 1
        for _ in range(gap):
            parts.append(SPACES[step() % 6])
    generated = "".join(parts)
    for n in range(1, 21):
        p("gen %d %d %s" % (t, n, show(wrap(generated, n))))

# --- wrap, by cells: HAND-VERIFIED -----------------------------------------------
# Five ideographs, two cells each: one word of 10 cells.
K = ["漢", "字", "の", "文", "章"]
p("HAND wrap kanji 4 " + show([K[0] + K[1], K[2] + K[3], K[4]]))
# 5 cells: two fit (4), the third would make 6.
p("HAND wrap kanji 5 " + show([K[0] + K[1], K[2] + K[3], K[4]]))
# 1 cell: a 2-cell cluster is never split, so each stands alone, one over.
p("HAND wrap kanji 1, each alone and one over " + show(K))
# "ab" (2) + space leaves 2 of 5 cells: one ideograph joins the line.
p("HAND wrap kanji after a word, 5 " + show(["ab " + K[0], K[1] + K[2], K[3] + K[4]]))
# 6 cells: "ab " leaves 3, one ideograph (2) fits, then lines of three (6).
p("HAND wrap kanji after a word, 6 " + show(["ab " + K[0], K[1] + K[2] + K[3], K[4]]))
# "漢字" 4, " ab" makes 7 > 6, so a new line; "ab 文章" is 2+1+4 = 7 > 6;
# "文章 cd" is 4+1+2 = 7 > 6.
p("HAND wrap mixed words " + show([K[0] + K[1], "ab", K[3] + K[4], "cd"]))
# Four clusters "e" + U+0301, one cell each: two per line, never split.
E = "é"
p("HAND wrap combining marks are not split " + show([E + E, E + E]))
# Three clusters of two cells: thumbs with skin tone, a flag, a ZWJ family.
THUMB = "\U0001f44d\U0001f3fd"
FLAG = "\U0001f1ec\U0001f1e7"
FAMILY = "\U0001f468‍\U0001f469‍\U0001f467"
p("HAND wrap emoji clusters " + show([THUMB + FLAG, FAMILY]))
# "ok" 2 + " " + thumb 2 = 5; "go" 2 + " " + flag 2 = 5; "now".
p("HAND wrap emoji in a sentence " + show(["ok " + THUMB, "go " + FLAG, "now"]))
# U+00A0 is not one of the six space bytes: "a b" is one 3-cell word.
p("HAND wrap no-break space is not a space " + show(["a b", "c"]))
# 9 cells: "one two" | "three" | "four five" | "six" -- four lines.
p("HAND wrap joins back 4")

print("\n".join(out))
