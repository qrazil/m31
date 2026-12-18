#!/usr/bin/env bash
# Max ulp error of every lib/math.m31 function in tests/math/bounds.txt,
# against mpmath, over the fixed seeded sweep in ulp_oracle.py.
#
#   TMPDIR=$PWD/tmp/<label> tests/math/test_ulp.sh
#   TMPDIR=... ULP_BOUNDS=path/to/bounds.txt tests/math/test_ulp.sh
#
# driver.m31 is compiled once to C and built twice, with gcc and clang at
# -O2 -ffp-contract=off; the two must print the same bits (fused a*b+c
# would make the answers compiler-dependent). It is built a third time
# from C emitted with M31C_MATH_SPEC=1, which compiles lib/math.m31's own
# bodies for the functions the compiler otherwise makes CPU instructions
# (sqrt, floor, fma, ...; src/middle/lower/mathbuiltin.rs): that build must
# print the same bits too. Then ulp_oracle.py checks the gcc answers and
# exits 1 naming any function over its bound.
#
# Uses ./target/debug/m31c as built (the stdlib is embedded in it, so
# rebuild after editing lib/math.m31). Writes only under $TMPDIR and refuses
# an unset TMPDIR or one under /tmp. Skips with exit 0 when python3 or
# mpmath is missing, like the crypto gates.
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./config.sh
. ./runtime/arch.sh

die() { echo "test_ulp.sh: $*" >&2; exit 2; }
case "${TMPDIR:-}" in
  "") die "TMPDIR is unset; set TMPDIR=<repo>/tmp/<label> (never /tmp)" ;;
  /tmp|/tmp/*|/var/tmp|/var/tmp/*|/dev/shm|/dev/shm/*)
      die "TMPDIR=$TMPDIR is under /tmp; use <repo>/tmp/<label> instead" ;;
esac
mkdir -p "$TMPDIR" || die "cannot create TMPDIR=$TMPDIR"
bounds=${ULP_BOUNDS:-tests/math/bounds.txt}
[ -f "$bounds" ] || die "no bounds file: $bounds"
compiler=./target/debug/$LANG_BIN
[ -x "$compiler" ] || die "$compiler is not built (cargo build first)"

if ! python3 -I -c 'import sys, site; sys.path.append(site.getusersitepackages()); import mpmath' 2>/dev/null; then
    echo "skip math ulp: python3 with mpmath not found (pip install --user mpmath)"
    exit 0
fi

# exp and log tables must be what tests/math/tables.py derives.
python3 -I tests/math/tables.py --check || exit 1

WORK=$(mktemp -d "$TMPDIR/ulp.XXXXXX") || die "mktemp failed under $TMPDIR"
trap 'rm -rf "$WORK"' EXIT

"$compiler" -emit-c tests/math/driver.m31 --out "$WORK/driver.c" || { echo "FAIL compile driver.m31"; exit 1; }
M31C_MATH_SPEC=1 "$compiler" -emit-c tests/math/driver.m31 --out "$WORK/driver-spec.c" \
    || { echo "FAIL compile driver.m31 with M31C_MATH_SPEC=1"; exit 1; }
for cc in gcc clang spec; do
    src=$WORK/driver.c bin=$cc
    [ "$cc" = spec ] && { src=$WORK/driver-spec.c; bin=gcc; }
    command -v "$bin" >/dev/null || { echo "FAIL $bin not found"; exit 1; }
    "$bin" -O2 -ffp-contract=off ${RT_CFLAGS:-} -pthread -I runtime -o "$WORK/driver-$cc" "$src" \
        runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" 2>"$WORK/$cc.err" \
        || { echo "FAIL $cc build"; head "$WORK/$cc.err"; exit 1; }
done

python3 -I tests/math/ulp_oracle.py cases >"$WORK/cases" || { echo "FAIL ulp_oracle.py cases"; exit 1; }
for cc in gcc clang spec; do
    "$WORK/driver-$cc" <"$WORK/cases" >"$WORK/got-$cc" 2>"$WORK/err-$cc" \
        || { echo "FAIL driver-$cc exited $?"; tail -3 "$WORK/err-$cc"; exit 1; }
done
if ! cmp -s "$WORK/got-gcc" "$WORK/got-clang"; then
    echo "FAIL gcc and clang builds disagree on $(diff "$WORK/got-gcc" "$WORK/got-clang" | grep -c '^<') of $(wc -l <"$WORK/cases") cases"
    exit 1
fi
echo "ok   gcc and clang -O2 -ffp-contract=off agree bit for bit on $(wc -l <"$WORK/cases") cases"
if ! cmp -s "$WORK/got-gcc" "$WORK/got-spec"; then
    echo "FAIL the built-ins and lib/math.m31's own bodies (M31C_MATH_SPEC=1) disagree on" \
         "$(diff "$WORK/got-gcc" "$WORK/got-spec" | grep -c '^<') cases:"
    paste -d' ' "$WORK/cases" "$WORK/got-gcc" "$WORK/got-spec" | awk '$(NF-1) != $NF' | head -5
    exit 1
fi
echo "ok   the built-ins and lib/math.m31's own bodies agree bit for bit"

python3 -I tests/math/ulp_oracle.py check "$WORK/cases" "$WORK/got-gcc" "$bounds"
