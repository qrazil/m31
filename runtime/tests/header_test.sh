#!/usr/bin/env bash
# The object header: its size in a normal build, where each part of the word
# sits, and that a count past 2^31 - 1 traps, in a debug and a normal build
# (runtime/tests/header_test.c).
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./config.sh
. ./runtime/arch.sh

# Bytes of sizeof(Obj) without and with heap watch.
NORMAL=16
HEAPWATCH=24

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
fail=0
bad() { echo "FAILED [$1]: $2"; fail=1; }

for cc in gcc clang; do
    command -v "$cc" >/dev/null || continue
    for flags in "-O2" "-O2 -DRC_DEBUG" "-O0 -DRC_DEBUG -DRT_HEAPWATCH"; do
        label="$cc $flags"
        want=$NORMAL
        case "$flags" in *HEAPWATCH*) want=$HEAPWATCH ;; esac
        # shellcheck disable=SC2086
        if ! "$cc" $flags -Wall -Wextra -Werror -I runtime -pthread runtime/tests/header_test.c \
                runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" \
                -o "$WORK/t" 2>"$WORK/err"; then
            bad "$label" "does not build: $(head -3 "$WORK/err")"
            continue
        fi
        out=$("$WORK/t" layout 2>&1) || bad "$label" "$out"
        grep -qx "sizeof(Obj) = $want" <<<"$out" || bad "$label" "want $want bytes: $out"
        out=$("$WORK/t" overflow 2>&1)
        rc=$?
        [ $rc -eq 134 ] && grep -q '^trap: an object has more than 2147483647 references$' <<<"$out" \
            || bad "$label" "a count overflow does not trap (exit $rc): $out"
    done
done
[ $fail -eq 0 ] && echo "object header: $NORMAL bytes, $HEAPWATCH with heap watch; overflow traps"
exit $fail
