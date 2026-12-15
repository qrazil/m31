#!/usr/bin/env bash
# Dynamic runtime counts for one program: how many times it called rc_inc,
# rc_dec, rt_alloc and rt_stack_check, and how many objects it freed.
#
#   bench/parity/counters.sh <file.m31 | dir | workload-name> [args...]
#   ./dev counters <...>                 (under flock and heavy)
#
# A directory means its main.m31, or its only .m31 file. A bare name means
# bench/parity/workloads/<name>. Extra arguments go to the program.
#
# Builds with -O2 -DRC_DEBUG -DRT_COUNT_OPS (runtime/rc_debug.h) and prints
# the program's __rt_*= and __rc_live= lines, nothing else. The counted
# build does an atomic add per call: count with it, never time it.
#
# The static side -- where those calls are in the emitted C -- is
# bench/parity/emitstat.sh. Scratch goes in $TMPDIR (./dev sets it to
# target/tmp), never /tmp.
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo"
. ./config.sh
. ./runtime/arch.sh

die() { echo "counters.sh: $*" >&2; exit 2; }
[ $# -ge 1 ] || die "usage: bench/parity/counters.sh <file.$LANG_EXT | dir | workload> [args...]"

arg=$1; shift
if [ ! -e "$arg" ] && [ -d "bench/parity/workloads/$arg" ]; then
    arg=bench/parity/workloads/$arg
fi
if [ -d "$arg" ]; then
    if [ -f "$arg/main.$LANG_EXT" ]; then
        src=$arg/main.$LANG_EXT
    else
        mapfile -t found < <(find "$arg" -maxdepth 1 -name "*.$LANG_EXT" | sort)
        [ ${#found[@]} -eq 1 ] || die "$arg: want main.$LANG_EXT or exactly one .$LANG_EXT file"
        src=${found[0]}
    fi
else
    [ -f "$arg" ] || die "no such program or workload: $arg"
    src=$arg
fi

LANGC=${LANGC:-}
if [ -z "$LANGC" ]; then
    LANGC=./target/release/$LANG_BIN
    [ -x "$LANGC" ] || LANGC=./target/debug/$LANG_BIN
fi
[ -x "$LANGC" ] || die "no compiler at $LANGC; run ./dev build"
CC=${CC:-gcc}

case "${TMPDIR:-}" in
    "" | /tmp | /tmp/* | /var/tmp | /var/tmp/* | /dev/shm | /dev/shm/*)
        TMPDIR=$repo/target/tmp ;;
esac
mkdir -p "$TMPDIR"
work=$(mktemp -d "$TMPDIR/counters.XXXXXX")
trap 'rm -rf "$work"' EXIT

"$LANGC" -emit-c "$src" --out "$work/prog.c"
"$CC" -O2 -ffp-contract=off -DRC_DEBUG -DRT_COUNT_OPS -I runtime "$work/prog.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" \
    -lpthread -lm -o "$work/prog"
"$work/prog" "$@" | grep -E '^__(rt_[a-z_]+|rc_live)='
