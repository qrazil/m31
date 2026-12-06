#!/usr/bin/env bash
# `net.httpfile`: Range parsing (single, open-ended, suffix, one octet;
# multi-range and malformed ignored as 200; start past the end 416 with
# `bytes */size`; If-Range), and `serve_file` responses read back through
# `http.read_response` -- see tests/http/t_range.m31.
#
#   bash tests/http/test_range.sh
#
# Run from the repository root, with the compiler built (`cargo build`).
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

LANGC=${LANGC:-./target/debug/m31c}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$LANGC" -fmt --check tests/http/t_range.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/http/t_range.m31 --out "$WORK/t.c" || exit 1
cc -O2 -I runtime -pthread -o "$WORK/t" "$WORK/t.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1
mkdir "$WORK/d"
"$WORK/t" "$WORK/d" >"$WORK/out" 2>&1
rc=$?
cat "$WORK/out"
[ $rc -eq 0 ] && grep -q ' 0 failed$' "$WORK/out" || { echo "FAILED"; exit 1; }
