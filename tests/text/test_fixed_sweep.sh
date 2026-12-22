#!/usr/bin/env bash
# `x.to_fixed(places)` against CPython's format(x, f'.{places}f') over the
# seeded sweep in fixed_oracle.py: 20000 doubles x places 0..17, plus the
# edges of lib/__floatfmt.m31's one-int fast path at places 0..27.
#
#   TMPDIR=$PWD/tmp/<label> tests/text/test_fixed_sweep.sh
#
# fixed_driver.m31 is compiled once to C and built with cc -O2
# -ffp-contract=off, as build.sh builds a program. No float arithmetic is
# involved (the digits are big-integer work in lib/__floatfmt.m31), so one
# compiler is enough. Prints `ok   to_fixed: 0 mismatches in N cases` and
# exits 0, or prints the first mismatches and exits 1.
#
# Uses ./target/debug/m31c as built (the stdlib is embedded in it, so
# rebuild after editing lib/__floatfmt.m31). Writes only under $TMPDIR and
# refuses an unset TMPDIR or one under /tmp. Skips with exit 0 when python3
# is missing.
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./config.sh
. ./runtime/arch.sh

die() { echo "test_fixed_sweep.sh: $*" >&2; exit 2; }
case "${TMPDIR:-}" in
  "") die "TMPDIR is unset; set TMPDIR=<repo>/tmp/<label> (never /tmp)" ;;
  /tmp|/tmp/*|/var/tmp|/var/tmp/*|/dev/shm|/dev/shm/*)
      die "TMPDIR=$TMPDIR is under /tmp; use <repo>/tmp/<label> instead" ;;
esac
mkdir -p "$TMPDIR" || die "cannot create TMPDIR=$TMPDIR"
compiler=./target/debug/$LANG_BIN
[ -x "$compiler" ] || die "$compiler is not built (cargo build first)"
command -v python3 >/dev/null || { echo "skip to_fixed sweep: python3 not found"; exit 0; }

WORK=$(mktemp -d "$TMPDIR/fixed.XXXXXX") || die "mktemp failed under $TMPDIR"
trap 'rm -rf "$WORK"' EXIT

CC=${CC:-cc}
"$compiler" -emit-c tests/text/fixed_driver.m31 --out "$WORK/driver.c" \
    || { echo "FAIL compile fixed_driver.m31"; exit 1; }
"$CC" -O2 -ffp-contract=off ${RT_CFLAGS:-} -pthread -I runtime -o "$WORK/driver" "$WORK/driver.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" 2>"$WORK/cc.err" \
    || { echo "FAIL $CC build"; head "$WORK/cc.err"; exit 1; }

python3 -I tests/text/fixed_oracle.py cases >"$WORK/cases" || { echo "FAIL fixed_oracle.py cases"; exit 1; }
"$WORK/driver" <"$WORK/cases" >"$WORK/got" 2>"$WORK/err" \
    || { echo "FAIL driver exited $?"; tail -3 "$WORK/err"; exit 1; }
python3 -I tests/text/fixed_oracle.py check "$WORK/cases" "$WORK/got"
