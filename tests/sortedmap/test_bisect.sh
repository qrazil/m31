#!/usr/bin/env bash
# SortedMap against a sorted Python list (bisect): random set, remove, get,
# contains, first, last, ranges, loops that change the map, clear and copy,
# with int, str and user keys, on maps of a few to 100 000 keys, under
# ASan+UBSan where clang can link them. Every answer must agree, and now and
# then the rules of the tree are checked (rules.m31.part).
#
#   bash tests/sortedmap/test_bisect.sh [COUNT] [SEED]
#
# COUNT is 400000 by default; SANITIZE=0 builds without the sanitizers, for
# a large one. Run from the repository root, with the compiler built.
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

COUNT=${1:-400000}
SEED=${2:-31}
LANGC=${LANGC:-./target/debug/m31c}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

build=(cc -O2)
SAN="-fsanitize=address,undefined -fno-sanitize-recover=all -fno-omit-frame-pointer"
if [ "${SANITIZE:-1}" != 0 ]; then
    echo 'int main(void) { return 0; }' >"$WORK/probe.c"
    # shellcheck disable=SC2086
    if clang $SAN "$WORK/probe.c" -o "$WORK/probe" 2>/dev/null; then
        # shellcheck disable=SC2206
        build=(clang -O1 $SAN)
    else
        echo "sanitizers skipped: clang cannot link a sanitized program here"
    fi
fi

# The module as it is, with the rules behind it, under a name of its own.
cat lib/sortedmap.m31 tests/sortedmap/rules.m31.part >"$WORK/TEST_sortedmap.m31"
sed 's/sortedmap/TEST_sortedmap/g' tests/sortedmap/operations.m31 >"$WORK/operations.m31"
"$LANGC" -fmt --check tests/sortedmap/*.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c "$WORK/operations.m31" --out "$WORK/t.c" || exit 1
"${build[@]}" -I runtime -pthread -o "$WORK/t" "$WORK/t.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1

"$WORK/t" "$SEED" "$COUNT" >"$WORK/got" || { echo "FAILED: exit $?"; exit 1; }
python3 -I tests/sortedmap/test_bisect.py "$SEED" "$COUNT" >"$WORK/want" || exit 1
diff "$WORK/want" "$WORK/got" || { echo "FAILED"; exit 1; }
[ "$(wc -l <"$WORK/got")" -eq 12 ] || { echo "FAILED: not 12 runs"; exit 1; }
echo "$COUNT operations, seed $SEED: equal to a sorted list"
