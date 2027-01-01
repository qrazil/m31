#!/usr/bin/env bash
# Compile a source file to an executable. The C backend is an implementation
# detail: it emits C, hands it to cc, and cleans up after itself.
#
#   ./build.sh examples/tour.m31            -> ./tour
#   ./build.sh examples/tour.m31 -o mybin   -> ./mybin
#   ./build.sh examples/tour.m31 --heapwatch [-o mybin]
#                                           -> a heap watch build
#                                              (docs/heap-watch-design.md)
#   ./build.sh examples/tour.m31 --simd=scalar [-o mybin]
#                                           -> vector ops on the portable
#                                              scalar lowering (cc gets
#                                              -DM31_SIMD_SCALAR); --simd=simd
#                                              is the default
#   ./build.sh examples/tour.m31 --alloc=glibc [-o mybin]
#                                           -> every allocation from glibc
#                                              (-DRT_ALLOC_GLIBC=1);
#                                              --alloc=own, our allocator for
#                                              small blocks, is the default
#                                              (docs/allocator.md)
set -euo pipefail
cd "$(dirname "$0")"
. ./config.sh
. ./runtime/arch.sh

usage="usage: ./build.sh <source> [--heapwatch] [--simd=simd|scalar] [--alloc=own|glibc] [-o out]"
src=""
out=""
hw=""
simd=""
alloc=""
while [ $# -gt 0 ]; do
    case $1 in
        -o) out=${2:?-o needs a name}; shift 2 ;;
        --heapwatch) hw=-DRT_HEAPWATCH; shift ;;
        --simd=simd) simd=""; shift ;;
        --simd=scalar) simd=-DM31_SIMD_SCALAR; shift ;;
        --alloc=own) alloc=""; shift ;;
        --alloc=glibc) alloc=-DRT_ALLOC_GLIBC=1; shift ;;
        -*) echo "$usage" >&2; exit 2 ;;
        *)
            [ -z "$src" ] || { echo "$usage" >&2; exit 2; }
            src=$1
            shift
            ;;
    esac
done
[ -n "$src" ] || { echo "$usage" >&2; exit 2; }
[ -n "$out" ] || out=$(basename "$src" ".$LANG_EXT")

CC=${CC:-cc}
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT

"./target/debug/$LANG_BIN" -emit-c "$src" --out "$tmp/out.c"
# `spawn` and `Chan` are always green threads now (docs/concurrency-decision.md),
# so every program links the Phase 1-3 runtime unconditionally: the scheduler,
# the epoll reactor, and the context switch they are both built on
# ($RT_CTX_ASM, picked per-architecture by runtime/arch.sh above).
# Heap watch is compiled in only with --heapwatch, into the program and the
# runtime both: without it a build has none of its code (rt.h, RT_HEAPWATCH).
# --simd=scalar forces the portable scalar lowering of the vector helpers
# m31c emits into out.c (docs/simd-decision.md).
# -ffp-contract=off: a C compiler may otherwise fuse `a * b + c` into one
# fused multiply-add, which rounds once instead of twice, so float results
# would differ between targets with and without FMA and lib/math.m31's
# exact-arithmetic steps would break. Same flag as scripts/run.sh.
"$CC" -O2 -ffp-contract=off -pthread $RT_PLACE_CFLAGS $hw $simd $alloc -I runtime -o "$out" "$tmp/out.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM"
echo "$out"
