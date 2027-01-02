#!/usr/bin/env bash
# What an allocation and a free cost with our allocator and with
# glibc (docs/allocator.md has the table).
#
#   ./dev alloc-bench [-n ROUNDS] [-c CORE]
#
# Builds bench/alloc/alloc.c twice, with and without -DRT_ALLOC_GLIBC=1, and
# runs each case ROUNDS times (default 7), pinned, in turn: ours, ours giving
# memory back at once (M31_MEMORY_RETURN_MS=0), and glibc. They run on
# CORE (default the last; `remote` also gets the core two below it, which is
# another physical core where siblings are numbered apart). Prints the median
# and the best ns per object, one allocation and one free together.
set -euo pipefail
cd "$(dirname "$0")/../.."
. ./config.sh
. ./runtime/arch.sh

rounds=7
core=$(($(nproc) - 1))
while [ $# -gt 0 ]; do
    case $1 in
        -n) rounds=${2:?-n needs a count}; shift 2 ;;
        -c) core=${2:?-c needs a core}; shift 2 ;;
        *) echo "usage: bench/alloc/run.sh [-n ROUNDS] [-c CORE]" >&2; exit 2 ;;
    esac
done

CC=${CC:-cc}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
build() {
    local out=$1
    shift
    # shellcheck disable=SC2086
    "$CC" -O2 -ffp-contract=off -pthread $RT_PLACE_CFLAGS "$@" -I runtime -o "$WORK/$out" bench/alloc/alloc.c \
        runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" -lm
}
build own
build glibc -DRT_ALLOC_GLIBC=1

# Median and best of the sorted times in $1.
of() { sort -n "$WORK/$1" | awk '{ t[NR] = $1 } END { printf "%.1f (best %.1f)", t[int((NR + 1) / 2)], t[1] }'; }

echo "| case | own, ns | own at once, ns | glibc, ns |"
echo "|---|---|---|---|"
for c in pair middle large batch build shuffle remote; do
    cores=$core
    [ "$c" = remote ] && cores=$core,$((core - 2))
    rm -f "$WORK"/*.t
    for _ in $(seq "$rounds"); do
        taskset -c "$cores" "$WORK/own" "$c" >>"$WORK/own.t"
        taskset -c "$cores" "$WORK/own" "$c" 0 >>"$WORK/once.t"
        taskset -c "$cores" "$WORK/glibc" "$c" >>"$WORK/glibc.t"
    done
    echo "| $c | $(of own.t) | $(of once.t) | $(of glibc.t) |"
done
