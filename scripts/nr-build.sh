#!/usr/bin/env bash
# Build neo_reader at one commit against one or more m31 runtime trees, so a
# runtime change can be measured on the real server (A/B or A/B/C).
#
#   scripts/nr-build.sh [--rev REV] [--out DIR] [--m31c PATH] NAME=TREE...
#
#   --rev REV    neo_reader commit to build (default: HEAD of $M31_NEO_READER)
#   --out DIR    output dir (default: target/nr-build in this tree); gets
#                src/, out.c and one binary nr-NAME per NAME=TREE
#   --m31c PATH  compiler used for the single emit (default: this tree's
#                target/release/m31c)
#   NAME=TREE    an m31 tree whose runtime/ is linked into nr-NAME
#
# The C is emitted once: the trees are expected to differ in runtime/ only.
# Needs M31_NEO_READER (a neo_reader git checkout). Run it via ./dev nr-build.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)

REV=
OUT=$ROOT/target/nr-build
M31C=$ROOT/target/release/m31c
while [ $# -gt 0 ]; do
    case $1 in
        --rev) REV=$2; shift 2 ;;
        --out) OUT=$2; shift 2 ;;
        --m31c) M31C=$2; shift 2 ;;
        --*) echo "nr-build: unknown option $1" >&2; exit 2 ;;
        *) break ;;
    esac
done
[ $# -gt 0 ] || { echo "nr-build: need at least one NAME=TREE" >&2; exit 2; }
NR=${M31_NEO_READER:?nr-build needs M31_NEO_READER (a neo_reader checkout)}
[ -x "$M31C" ] || { echo "nr-build: no compiler at $M31C (./dev build)" >&2; exit 2; }
REV=$(git -C "$NR" rev-parse --short "${REV:-HEAD}")

# Fresh source export at REV with the commit stamped in.
rm -rf "$OUT/src" "$OUT/out.c"
mkdir -p "$OUT/src"
git -C "$NR" archive "$REV" | tar -x -C "$OUT/src"
sed -i "s/^pub const str COMMIT = \"\";\$/pub const str COMMIT = \"$REV\";/" \
    "$OUT/src/core/NR_build.m31"
"$M31C" -emit-c "$OUT/src/neo_reader.m31" --out "$OUT/out.c"

for spec in "$@"; do
    name=${spec%%=*}
    tree=$(cd "${spec#*=}" && pwd)
    (
        cd "$tree"
        . runtime/arch.sh
        cc -O2 -ffp-contract=off -pthread $RT_PLACE_CFLAGS -I runtime -o "$OUT/nr-$name" "$OUT/out.c" \
            runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM"
    )
    echo "built $OUT/nr-$name (neo_reader $REV, runtime $tree)"
done
