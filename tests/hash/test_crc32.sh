#!/usr/bin/env bash
# `hash.crc32` against its catalogue check value (0xCBF43926 for
# "123456789"), its own running and range forms, and Python's `zlib.crc32`
# over 200 random inputs from 0 octets to 200 KiB.
#
#   bash tests/hash/test_crc32.sh
#
# Run from the repository root, with the compiler built (`cargo build`).
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

LANGC=${LANGC:-./target/debug/m31c}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$LANGC" -fmt --check tests/hash/t_crc32.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/hash/t_crc32.m31 --out "$WORK/t.c" || exit 1
cc -O2 -I runtime -pthread -o "$WORK/t" "$WORK/t.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1

python3 -I - >"$WORK/vectors" <<'PY'
import random, zlib
rng = random.Random(31)
for i in range(200):
    n = rng.choice([0, 1, 2, 3, 7, 8, 64, 1000, 4096, 65537, 204800])
    data = rng.randbytes(n)
    print(data.hex(), zlib.crc32(data) & 0xFFFFFFFF)
PY
"$WORK/t" "$WORK/vectors" >"$WORK/out" 2>"$WORK/err"
rc=$?
tail -1 "$WORK/out"
grep -v '^crc32:' "$WORK/out" | grep -v 'passed,' | head -10
cat "$WORK/err"
[ $rc -eq 0 ] || { echo "FAILED"; exit 1; }
grep -q ' 0 failed$' "$WORK/out" || { echo "FAILED"; exit 1; }
