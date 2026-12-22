#!/usr/bin/env bash
# Parity regression guard: run every parity workload against its C twin and
# fail when a workload got slower than its recorded threshold or printed the
# wrong output.
#
#   scripts/parity-check.sh [-n N] [-c core]
#
#   -n N     timed rounds per workload (default 5, PARITY_ROUNDS overrides).
#            5, not the 7 the M8 plan named: at -n 7 a full check took
#            282-320 s, at the 5-minute budget; -n 5 keeps about 20%
#            headroom. Thresholds are ratios, so they hold for any N.
#   -c core  CPU to pin to (passed to run.sh; default: run.sh's, the last CPU)
#
# Steps:
#   1. cargo build --release (a no-op when m31c is fresh), so the check
#      measures the tree, not a stale compiler. PARITY_NO_BUILD=1 skips it.
#   2. bench/parity/run.sh -n N --all, results into tmp/parity-check/
#      (PARITY_RESULTS overrides), never into bench/parity/results/.
#   3. Compare each row's ratio (m31_med / c_med) with
#      bench/parity/thresholds.txt (PARITY_THRESHOLDS overrides).
#
# thresholds.txt: one line per workload, "<workload> <max_ratio>  # comment";
# blank lines and lines starting with # are ignored. A threshold is the
# worst ratio over several runs of the post-fix tip x 1.10, rounded up to
# two decimals (bench/parity/thresholds.sh, ./dev parity-thresholds, writes it).
#
# Fails (exit 1) when
#   - any output is WRONG-OUTPUT or BUILD-FAIL (run.sh exits 1),
#   - any workload's ratio is above its threshold,
#   - a workload has no threshold, or a threshold names no workload.
# Each failure is printed as "REGRESSED <workload> ...", "WRONG <workload>"
# or "NO-THRESHOLD <workload>".
#
# Self-test: PARITY_ABLATE=<knob> passes --ablate <knob> to run.sh (knobs are
# bench/parity/ablate/<knob>.sh). PARITY_ABLATE=slowcall adds one noinline
# call per emitted function and must fail on the call-heavy workloads.
#
# Run it through heavy (./dev parity-check does): timings are only
# comparable when nothing else heavy runs. Not wired into gates.sh.
#
# Exit: 0 pass, 1 regression or wrong output, 2 usage or setup error.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; }

rounds=${PARITY_ROUNDS:-5}
core_args=()
while [ $# -gt 0 ]; do
    case $1 in
        -n) rounds=${2:?-n needs a count}; shift 2 ;;
        -c) core_args=(-c "${2:?-c needs a core}"); shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "parity-check: unknown argument $1" >&2; usage >&2; exit 2 ;;
    esac
done

TH=${PARITY_THRESHOLDS:-$ROOT/bench/parity/thresholds.txt}
OUT=${PARITY_RESULTS:-$ROOT/tmp/parity-check}
knob=${PARITY_ABLATE:-}
[ -f "$TH" ] || { echo "parity-check: no thresholds file $TH" >&2; exit 2; }
mkdir -p "$OUT"

if [ "${PARITY_NO_BUILD:-0}" != 1 ]; then
    cargo build --release --quiet || { echo "parity-check: cargo build --release failed" >&2; exit 2; }
fi

label=check${knob:+-ablate-$knob}
args=(-n "$rounds" "${core_args[@]}" -l "$label")
[ -n "$knob" ] && args+=(--ablate "$knob")

log=$OUT/$label.log
echo "parity-check: run.sh ${args[*]} --all (thresholds: ${TH#"$ROOT"/})"
set +e
PARITY_RESULTS=$OUT bash bench/parity/run.sh "${args[@]}" --all >"$log" 2>&1
rc=$?
set -e
cat "$log"
case $rc in
    0|1) ;;
    *) echo "parity-check: run.sh failed (exit $rc)" >&2; exit 2 ;;
esac

# run.sh ends with "results: <path>".
res=$(sed -n 's/^results: //p' "$log" | tail -1)
[ -n "$res" ] && [ -f "$res" ] || { echo "parity-check: run.sh wrote no results file in $OUT" >&2; exit 2; }

echo
echo "parity-check: ratio vs threshold (${res#"$ROOT"/})"
awk -v knob="$knob" '
    FNR == NR {
        sub(/#.*/, "")
        if (NF == 0) next
        if (NF != 2 || $2 !~ /^[0-9]+(\.[0-9]+)?$/) {
            printf "parity-check: bad thresholds line %d: %s\n", FNR, $0 > "/dev/stderr"
            bad = 1; next
        }
        th[$1] = $2; next
    }
    /^#/ || NF == 0 { next }
    {
        w = $1; ratio = $6; out = $11; seen[w] = 1
        if (out != "OK") { printf "  WRONG        %-16s output %s\n", w, out; fail++; next }
        if (!(w in th)) { printf "  NO-THRESHOLD %-16s ratio %s\n", w, ratio; fail++; next }
        if (ratio + 0 > th[w] + 0) {
            printf "  REGRESSED    %-16s ratio %s > threshold %s (+%.0f%%)\n", w, ratio, th[w], (ratio / th[w] - 1) * 100
            reg = reg " " w; fail++
        } else {
            printf "  ok           %-16s ratio %s <= %s\n", w, ratio, th[w]
        }
    }
    END {
        for (w in th) if (!(w in seen)) { printf "  NO-WORKLOAD  %-16s threshold %s has no row\n", w, th[w]; fail++ }
        if (bad) exit 2
        if (fail) {
            printf "parity-check: FAIL, %d problem(s)%s\n", fail, (knob != "" ? " (ablate " knob ")" : "")
            if (reg != "") printf "parity-check: regressed:%s\n", reg
            exit 1
        }
        print "parity-check: PASS" (knob != "" ? " (ablate " knob ")" : "")
    }' "$TH" "$res" && status=0 || status=$?

echo "parity-check: results in ${res#"$ROOT"/}"
[ $rc = 1 ] && [ $status = 0 ] && status=1
exit $status
