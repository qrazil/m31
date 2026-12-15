#!/usr/bin/env bash
# Check every parity workload: the m31 program and its C twin both print
# exactly expected.txt.
#
#   bench/parity/selftest.sh [--time] [workload...]
#
# Each bench/parity/workloads/<name>/ holds main.m31, main.c and expected.txt.
# Optional files in the same directory:
#   c_variants  one line of extra cc flags per C build (e.g. -DLAYOUT=flat16);
#               every variant must match expected.txt. The first line is the
#               primary twin, the one a plain m31-vs-C comparison uses.
#   check.sh    an extra correctness check, run as
#               check.sh <c-binary> <repo-root>; must exit 0
#
# m31 builds with ./build.sh (cc -O2 -ffp-contract=off, runtime as separate
# TUs); C with `cc -O2 -ffp-contract=off main.c -lm`. With --time, each
# binary's user CPU seconds (/usr/bin/time -f %U, one run) is printed beside
# its result -- run it under `heavy` so the numbers mean something.
#
# Binaries go to $PARITY_SELFTEST_DIR (default tmp/parity-selftest/).
# Exits 0 when every workload and variant matches, 1 otherwise.
set -uo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root" || exit 1

CC=${CC:-cc}
out=${PARITY_SELFTEST_DIR:-$root/tmp/parity-selftest}
mkdir -p "$out"

timeit=0
if [ "${1:-}" = "--time" ]; then timeit=1; shift; fi

if [ $# -gt 0 ]; then
    names=("$@")
else
    names=()
    for d in bench/parity/workloads/*/; do names+=("$(basename "$d")"); done
fi

fail=0
# run <label> <binary> <expected>: diff the output, print PASS/FAIL (+time).
run() {
    local label=$1 bin=$2 exp=$3 t=""
    local file=$out/${label//[\/:]/.}
    if [ $timeit = 1 ]; then
        /usr/bin/time -f '%U' -o "$file.time" "$bin" >"$file.out" 2>"$file.err"
        t=$(tail -1 "$file.time")
    else
        "$bin" >"$file.out" 2>"$file.err"
    fi
    if diff -q "$exp" "$file.out" >/dev/null; then
        printf '%-32s PASS %s\n' "$label" "${t:+user=${t}s}"
    else
        printf '%-32s FAIL (diff %s %s)\n' "$label" "$exp" "$file.out"
        fail=1
    fi
}

for name in "${names[@]}"; do
    dir=bench/parity/workloads/$name
    if [ ! -f "$dir/main.m31" ] || [ ! -f "$dir/main.c" ] || [ ! -f "$dir/expected.txt" ]; then
        printf '%-32s FAIL (missing main.m31, main.c or expected.txt)\n' "$name"
        fail=1
        continue
    fi
    if ./build.sh "$dir/main.m31" -o "$out/$name.m31.bin" >"$out/$name.m31.build" 2>&1; then
        run "$name/m31" "$out/$name.m31.bin" "$dir/expected.txt"
    else
        printf '%-32s FAIL (m31 build, see %s)\n' "$name/m31" "$out/$name.m31.build"
        fail=1
    fi

    variants=("")
    if [ -f "$dir/c_variants" ]; then
        mapfile -t variants < <(grep -v '^[[:space:]]*\(#\|$\)' "$dir/c_variants")
    fi
    for flags in "${variants[@]}"; do
        # -DLAYOUT=flat16 -> c:LAYOUT-flat16
        tag=c
        if [ -n "$flags" ]; then
            tag=c:$(printf '%s' "$flags" | sed 's/-D//g; s/[= ]/-/g')
        fi
        bin=$out/$name.${tag//:/.}.bin
        # shellcheck disable=SC2086 # flags is a word list on purpose
        if "$CC" -O2 -ffp-contract=off $flags "$dir/main.c" -lm -o "$bin" >"$bin.build" 2>&1; then
            run "$name/$tag" "$bin" "$dir/expected.txt"
        else
            printf '%-32s FAIL (cc, see %s)\n' "$name/$tag" "$bin.build"
            fail=1
            continue
        fi
        if [ -x "$dir/check.sh" ]; then
            if "$dir/check.sh" "$bin" "$root" >"$out/$name.check" 2>&1; then
                printf '%-32s PASS\n' "$name/$tag/check.sh"
            else
                printf '%-32s FAIL (see %s)\n' "$name/$tag/check.sh" "$out/$name.check"
                fail=1
            fi
        fi
    done
done
exit $fail
