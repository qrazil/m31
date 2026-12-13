#!/usr/bin/env bash
# JSONTestSuite conformance for lib/encoding/json.m31: every vendored case in
# tests/json/JSONTestSuite/test_parsing (upstream sha in UPSTREAM_SHA) through
# tests/json/suite.m31, which reads the file as octets, decodes it with
# `bytes.utf8()` and calls `json.parse`.
#
#   bash tests/json/suite.sh          check every case
#   bash tests/json/suite.sh --pin    rewrite expected_i.txt from this run
#
# Every y_ case must be accepted and every n_ case rejected. An i_ case
# (implementation-defined) may go either way, but its verdict must match the
# one pinned in tests/json/expected_i.txt, so a change in behaviour is seen.
# No case may crash (a trap, a signal, a read error) or run past 2 s.
#
# Run from anywhere, with the compiler built (`cargo build`). LANGC picks the
# compiler; by default target/debug/m31c, else target/release/m31c.
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

pin=0
[ "${1:-}" = "--pin" ] && pin=1

if [ -z "${LANGC:-}" ]; then
    LANGC=./target/debug/m31c
    [ -x "$LANGC" ] || LANGC=./target/release/m31c
fi
CASES=tests/json/JSONTestSuite/test_parsing
EXPECTED=tests/json/expected_i.txt
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$LANGC" -fmt --check tests/json/suite.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/json/suite.m31 --out "$WORK/suite.c" || { echo "FAILED: emit-c"; exit 1; }
cc -O2 -I runtime -pthread -o "$WORK/suite" "$WORK/suite.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || { echo "FAILED: cc"; exit 1; }

y_total=0 y_ok=0 n_total=0 n_ok=0 i_total=0 i_ok=0 crashes=0 timeouts=0 bad=0
: >"$WORK/verdicts"
for path in "$CASES"/*.json; do
    name=$(basename "$path")
    out=$(WITH_TIMEOUT_NO_DIAG=1 bash runtime/tools/with_timeout.sh 2 "$WORK/suite" "$path" 2>"$WORK/err")
    rc=$?
    case $rc in
        0) verdict=accept ;;
        1) verdict=reject ;;
        124)
            verdict=timeout
            timeouts=$((timeouts + 1))
            ;;
        *)
            verdict=crash
            crashes=$((crashes + 1))
            ;;
    esac
    echo "$name $verdict" >>"$WORK/verdicts"
    # Invalid UTF-8 and surrogates must be a reject (or a pinned i_), never
    # a crash: listed so the run shows each one's verdict and reason.
    case $(echo "$name" | tr 'A-Z' 'a-z') in
        *utf8* | *utf-8* | *surrogate*)
            echo "utf8 case: $name $verdict ($out)"
            ;;
    esac
    case $name in
        y_*)
            y_total=$((y_total + 1))
            if [ $verdict = accept ]; then y_ok=$((y_ok + 1)); else
                echo "FAIL $name: want accept, got $verdict ($out)"
                head -3 "$WORK/err"
                bad=$((bad + 1))
            fi
            ;;
        n_*)
            n_total=$((n_total + 1))
            if [ $verdict = reject ]; then n_ok=$((n_ok + 1)); else
                echo "FAIL $name: want reject, got $verdict ($out)"
                head -3 "$WORK/err"
                bad=$((bad + 1))
            fi
            ;;
        i_*)
            i_total=$((i_total + 1))
            [ $pin -eq 1 ] && continue
            want=$(awk -v n="$name" '$1 == n { print $2 }' "$EXPECTED")
            if [ -n "$want" ] && [ "$want" = "$verdict" ]; then i_ok=$((i_ok + 1)); else
                echo "FAIL $name: pinned ${want:-nothing}, got $verdict ($out)"
                head -3 "$WORK/err"
                bad=$((bad + 1))
            fi
            ;;
    esac
done

if [ $pin -eq 1 ]; then
    if [ $crashes -ne 0 ] || [ $timeouts -ne 0 ]; then
        echo "FAILED: will not pin a crash or a timeout"
        exit 1
    fi
    {
        sed -n '/^#/p' "$EXPECTED" 2>/dev/null
        grep '^i_' "$WORK/verdicts"
    } >"$WORK/expected"
    mv "$WORK/expected" "$EXPECTED"
    i_ok=$i_total
    echo "pinned $i_total i_ verdicts in $EXPECTED"
fi

echo "y: $y_ok/$y_total accepted, n: $n_ok/$n_total rejected, i: $i_ok pinned, $crashes crashes, $timeouts timeouts"
if [ $bad -ne 0 ] || [ $crashes -ne 0 ] || [ $timeouts -ne 0 ] || [ $i_ok -ne $i_total ]; then
    echo "FAILED"
    exit 1
fi
