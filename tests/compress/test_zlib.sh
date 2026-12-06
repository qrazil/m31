#!/usr/bin/env bash
# `compress.zlib` and `hash.crc32` against Python's zlib.
#
# tests/compress/oracle_zlib.py writes the fixtures -- zlib and raw DEFLATE
# streams with stored, fixed and dynamic blocks, the output limit, and the
# refusals (truncated, corrupt, bad header, bad check value) -- and the
# answers; tests/compress/t_zlib.m31 must print the same lines. Every decoded
# output also carries its Adler-32 and CRC-32, so both check values are
# compared with Python's on every fixture.
#
#   bash tests/compress/test_zlib.sh
#
# Run from the repository root, with the compiler built (`cargo build`).
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

LANGC=${LANGC:-./target/debug/m31c}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$LANGC" -fmt --check tests/compress/t_zlib.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/compress/t_zlib.m31 --out "$WORK/t.c" || exit 1
cc -O2 -I runtime -pthread -o "$WORK/t" "$WORK/t.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1

python3 -I tests/compress/oracle_zlib.py "$WORK/z" | LC_ALL=C sort >"$WORK/want" || exit 1
"$WORK/t" "$WORK/z" 2>"$WORK/err" | LC_ALL=C sort >"$WORK/got"
if ! diff "$WORK/got" "$WORK/want" >"$WORK/diff"; then
    echo "FAILED: t_zlib differs from Python's zlib"
    head -20 "$WORK/diff"
    exit 1
fi
n=$(wc -l <"$WORK/want")
errs=$(grep -c ' err$' "$WORK/want")
echo "passed: $n fixtures match Python's zlib ($errs of them refusals)"
grep '^inflate:' "$WORK/err"
