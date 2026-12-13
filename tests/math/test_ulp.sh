#!/usr/bin/env bash
# Max ulp error of every lib/math.m31 function in tests/math/bounds.txt,
# against mpmath, over the fixed seeded sweep in ulp_oracle.py.
#
#   TMPDIR=$PWD/tmp/<label> tests/math/test_ulp.sh
#   TMPDIR=... ULP_BOUNDS=path/to/bounds.txt tests/math/test_ulp.sh
#
# driver.m31 is compiled once to C and built twice, with gcc and clang at
# -O2 -ffp-contract=off; the two must print the same bits (fused a*b+c
# would make the answers compiler-dependent). Then ulp_oracle.py checks the
# gcc answers and exits 1 naming any function over its bound.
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

WORK=$(mktemp -d "$TMPDIR/ulp.XXXXXX") || die "mktemp failed under $TMPDIR"
trap 'rm -rf "$WORK"' EXIT

"$compiler" -emit-c tests/math/driver.m31 --out "$WORK/driver.c" || { echo "FAIL compile driver.m31"; exit 1; }
for cc in gcc clang; do
    command -v "$cc" >/dev/null || { echo "FAIL $cc not found"; exit 1; }
    "$cc" -O2 -ffp-contract=off ${RT_CFLAGS:-} -pthread -I runtime -o "$WORK/driver-$cc" "$WORK/driver.c" \
        runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" 2>"$WORK/$cc.err" \
        || { echo "FAIL $cc build"; head "$WORK/$cc.err"; exit 1; }
done

python3 -I tests/math/ulp_oracle.py cases >"$WORK/cases" || { echo "FAIL ulp_oracle.py cases"; exit 1; }
for cc in gcc clang; do
    "$WORK/driver-$cc" <"$WORK/cases" >"$WORK/got-$cc" 2>"$WORK/err-$cc" \
        || { echo "FAIL driver-$cc exited $?"; tail -3 "$WORK/err-$cc"; exit 1; }
done
if ! cmp -s "$WORK/got-gcc" "$WORK/got-clang"; then
    echo "FAIL gcc and clang builds disagree on $(diff "$WORK/got-gcc" "$WORK/got-clang" | grep -c '^<') of $(wc -l <"$WORK/cases") cases"
    exit 1
fi
echo "ok   gcc and clang -O2 -ffp-contract=off agree bit for bit on $(wc -l <"$WORK/cases") cases"

python3 -I tests/math/ulp_oracle.py check "$WORK/cases" "$WORK/got-gcc" "$bounds"
