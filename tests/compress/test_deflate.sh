#!/usr/bin/env bash
# `zlib.deflate` and `zlib.compress` (real compression) against Python's zlib.
#
# Python writes the inputs -- empty, one octet, text, random, runs longer
# than the longest match, 200 KiB of zeros (many blocks), structured binary,
# a 1 MiB mix -- tests/compress/t_deflate.m31 compresses each, and:
#
#   - its own zlib.decompress gives every input back;
#   - Python's zlib.decompress reads every `.zz` back to the input, and
#     zlib.decompressobj(-15) every raw `.raw`;
#   - on the compressible inputs the output is at most 10% larger than
#     Python's zlib at level 6, and on the random one at most 0.1% plus
#     64 octets larger than the input (stored blocks).
#
#   bash tests/compress/test_deflate.sh
#
# Run from the repository root, with the compiler built (`cargo build`).
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

LANGC=${LANGC:-./target/debug/m31c}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$LANGC" -fmt --check tests/compress/t_deflate.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/compress/t_deflate.m31 --out "$WORK/t.c" || exit 1
cc -O2 -I runtime -pthread -o "$WORK/t" "$WORK/t.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1

mkdir "$WORK/in"
python3 -I - "$WORK/in" <<'PY' || exit 1
import os, random, sys
d = sys.argv[1]
rng = random.Random(7)
words = [b"deflate", b"huffman", b"the", b"of", b"stream", b"block", b"match", b"literal", b"\n"]
cases = {
    "empty": b"",
    "one": b"x",
    "text": b" ".join(rng.choice(words) for _ in range(40000)),
    "random": bytes(rng.randrange(256) for _ in range(300000)),
    "runs": b"a" * 1000 + b"b" * 70000 + b"ab" * 5000,
    "zeros": bytes(200 * 1024),
    "structured": b"".join(i.to_bytes(4, "big") + bytes([i % 7, 0, 255]) for i in range(60000)),
    "mix": b"".join(rng.choice([bytes(rng.randrange(256) for _ in range(200)), b"pattern-" * 30, bytes(300)]) for _ in range(3000)),
}
for name, data in cases.items():
    open(os.path.join(d, name + ".bin"), "wb").write(data)
PY
"$WORK/t" "$WORK/in" >"$WORK/out" 2>"$WORK/err"
if grep -q FAIL "$WORK/out" || [ "$(grep -c ' ok ' "$WORK/out")" != 8 ]; then
    echo "FAILED: t_deflate"
    cat "$WORK/out"
    exit 1
fi
python3 -I - "$WORK/in" <<'PY' || exit 1
import os, sys, zlib
d = sys.argv[1]
bad = 0
for name in sorted(os.listdir(d)):
    if not name.endswith(".bin"):
        continue
    data = open(os.path.join(d, name), "rb").read()
    wrapped = open(os.path.join(d, name + ".zz"), "rb").read()
    raw = open(os.path.join(d, name + ".raw"), "rb").read()
    inflater = zlib.decompressobj(-15)
    ok = zlib.decompress(wrapped) == data and inflater.decompress(raw) + inflater.flush() == data and inflater.eof
    ours, python = len(wrapped), len(zlib.compress(data, 6))
    if name == "random.bin":
        ok = ok and ours <= len(data) * 1.001 + 64
    elif len(data) > 1000:
        ok = ok and ours <= python * 1.10
    print("%s %s: %d octets -> %d (Python level 6: %d)" % ("ok  " if ok else "FAILED", name, len(data), ours, python))
    bad += not ok
sys.exit(1 if bad else 0)
PY
echo "passed: 8 inputs read back by Python's zlib, sizes within 10% of level 6"
grep '^deflate:' "$WORK/err"
