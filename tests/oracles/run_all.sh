#!/usr/bin/env bash
# The stdlib oracles, all of them: every expected output that was computed by
# an independent program is computed again and compared, and every stated
# accuracy bound is measured again.
#
#   TMPDIR=$PWD/tmp/<label> tests/oracles/run_all.sh
#   TMPDIR=... tests/oracles/run_all.sh --oracles-only    # just step 1
#   TMPDIR=... ORACLE_CASES=tmp/<label>/cases tests/oracles/run_all.sh --oracles-only
#
#   1. Each <case>/oracle.py under $ORACLE_CASES (default corpus/modules) is
#      run as `python3 -I oracle.py`, in the case directory, with main.in on
#      standard input when the case has one, and its output must be main.out
#      byte for byte. A main.out edited by hand, or regenerated with m31c
#      instead of the oracle, fails here naming the case. The oracles carry
#      their own conventions -- the DIFFERS lines of stdlib-text and the OURS
#      and HAND rows elsewhere are computed inside oracle.py -- so this step
#      adds none. An oracle that imports mpmath is skipped, with a line
#      saying so, when mpmath is not installed.
#   2. tests/math/test_ulp.sh       every lib/math.m31 bound in bounds.txt
#   3. tests/text/test_fixed_sweep.sh   to_fixed against CPython's format
#   4. tests/io/test_seek.sh        File.seek/tell against Python's raw file
#
# Steps 2-4 need ./target/debug/m31c as built (cargo build first); step 1
# needs no compiler. Each line is `ok   ...`, `skip ...` or `FAIL ...`; the
# last line is `ok   stdlib oracles: ...` (exit 0) or `FAILED: ...` (exit 1).
# Without python3 it prints one skip line and exits 0, as the crypto gates
# do. Writes only under $TMPDIR and refuses an unset TMPDIR or one under
# /tmp.
set -uo pipefail
cd "$(dirname "$0")/../.."

die() { echo "run_all.sh: $*" >&2; exit 2; }
oracles_only=0
case "${1:-}" in
  "") ;;
  --oracles-only) oracles_only=1 ;;
  *) die "usage: TMPDIR=<repo>/tmp/<label> tests/oracles/run_all.sh [--oracles-only]" ;;
esac
case "${TMPDIR:-}" in
  "") die "TMPDIR is unset; set TMPDIR=<repo>/tmp/<label> (never /tmp)" ;;
  /tmp|/tmp/*|/var/tmp|/var/tmp/*|/dev/shm|/dev/shm/*)
      die "TMPDIR=$TMPDIR is under /tmp; use <repo>/tmp/<label> instead" ;;
esac
mkdir -p "$TMPDIR" || die "cannot create TMPDIR=$TMPDIR"
export TMPDIR
cases_dir=${ORACLE_CASES:-corpus/modules}
[ -d "$cases_dir" ] || die "no such directory: $cases_dir"

if ! command -v python3 >/dev/null; then
    echo "skip stdlib oracles: python3 not found"
    exit 0
fi
have_mpmath=0
python3 -I -c 'import sys, site; sys.path.append(site.getusersitepackages()); import mpmath' 2>/dev/null \
    && have_mpmath=1

WORK=$(mktemp -d "$TMPDIR/oracles.XXXXXX") || die "mktemp failed under $TMPDIR"
trap 'rm -rf "$WORK"' EXIT

failures=0
passed=0
skipped=0
for oracle in "$cases_dir"/*/oracle.py; do
    [ -f "$oracle" ] || continue
    dir=$(dirname "$oracle")
    name=$(basename "$dir")
    if [ ! -f "$dir/main.out" ]; then
        echo "FAIL oracle $name: has oracle.py but no main.out"
        failures=$((failures + 1)); continue
    fi
    if [ $have_mpmath -eq 0 ] && grep -qE '^[[:space:]]*(import mpmath|from mpmath )' "$oracle"; then
        echo "skip oracle $name: needs mpmath (pip install --user mpmath)"
        skipped=$((skipped + 1)); continue
    fi
    input=/dev/null
    [ -f "$dir/main.in" ] && input=main.in
    if ! (cd "$dir" && python3 -I oracle.py <"$input") >"$WORK/$name.got" 2>"$WORK/$name.err"; then
        echo "FAIL oracle $name: oracle.py exited non-zero"
        tail -3 "$WORK/$name.err" | sed 's/^/     /'
        failures=$((failures + 1)); continue
    fi
    if ! cmp -s "$WORK/$name.got" "$dir/main.out"; then
        lines=$(diff "$WORK/$name.got" "$dir/main.out" | grep -c '^[<>]')
        echo "FAIL oracle $name: main.out differs from oracle.py's output ($lines lines; < oracle, > main.out)"
        diff "$WORK/$name.got" "$dir/main.out" | head -6 | sed 's/^/     /'
        failures=$((failures + 1)); continue
    fi
    passed=$((passed + 1))
done
[ $((passed + failures + skipped)) -gt 0 ] || { echo "FAIL oracles: no */oracle.py under $cases_dir"; failures=1; }
verdict="ok  "
[ $failures -eq 0 ] || verdict=FAIL
echo "$verdict oracles: $passed match main.out, $failures failed, $skipped skipped (in $cases_dir)"

steps=1
if [ $oracles_only -eq 0 ]; then
    for t in tests/math/test_ulp.sh tests/text/test_fixed_sweep.sh tests/io/test_seek.sh; do
        steps=$((steps + 1))
        bash "$t" >"$WORK/step.log" 2>&1
        status=$?
        sed 's/^/     /' "$WORK/step.log" | tail -40
        if [ $status -ne 0 ]; then
            echo "FAIL $t (exit $status)"
            failures=$((failures + 1))
        elif grep -q '^skip' "$WORK/step.log"; then
            echo "skip $t"
        else
            echo "ok   $t"
        fi
    done
fi

if [ $failures -ne 0 ]; then
    echo "FAILED: stdlib oracles, $failures failure(s)"
    exit 1
fi
echo "ok   stdlib oracles: $steps step(s) passed"
