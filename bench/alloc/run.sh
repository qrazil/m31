#!/usr/bin/env bash
# What an allocation and a free cost with our allocator for small blocks and
# with glibc (docs/allocator.md has the table).
#
#   ./dev alloc-bench [-n ROUNDS] [-c CORE]
#
# Builds bench/alloc/alloc.c twice, with and without -DRT_ALLOC_GLIBC=1, and
# runs each case ROUNDS times (default 7), the two builds in turn, pinned to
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

echo "| case | own, ns | glibc, ns | own / glibc |"
echo "|---|---|---|---|"
for c in pair batch build shuffle remote; do
    cores=$core
    [ "$c" = remote ] && cores=$core,$((core - 2))
    : >"$WORK/own.t"
    : >"$WORK/glibc.t"
    for _ in $(seq "$rounds"); do
        for b in own glibc; do taskset -c "$cores" "$WORK/$b" "$c" >>"$WORK/$b.t"; done
    done
    sort -n -o "$WORK/own.t" "$WORK/own.t"
    sort -n -o "$WORK/glibc.t" "$WORK/glibc.t"
    mid=$(((rounds + 1) / 2))
    paste <(sed -n "1p;${mid}p" "$WORK/own.t") <(sed -n "1p;${mid}p" "$WORK/glibc.t") |
        awk -v c="$c" 'NR == 1 { ob = $1; gb = $2; om = $1; gm = $2 } NR == 2 { om = $1; gm = $2 }
            END { printf "| %s | %.1f (best %.1f) | %.1f (best %.1f) | %.2f |\n", c, om, ob, gm, gb, om / gm }'
done
