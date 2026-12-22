#!/usr/bin/env bash
# Parity regression guard: run every parity workload against its C twin and
# fail when a workload got slower than its recorded threshold or printed the
# wrong output.
#
#   scripts/parity-check.sh [-n N] [-c core] [--selftest]
#
#   -n N        timed rounds per workload (default 5, PARITY_ROUNDS overrides).
#               5, not the 7 the M8 plan named: at -n 7 a full check took
#               282-320 s, at the 5-minute budget; -n 5 keeps about 20%
#               headroom. Thresholds are ratios, so they hold for any N.
#   -c core     CPU to pin to (passed to run.sh; default: run.sh's, the last CPU)
#   --selftest  check that the guard bites: build with a known slowdown
#               (knob slowcall2, two extra noipa calls per emitted function;
#               PARITY_ABLATE overrides the knob) and exit 0 only when at
#               least PARITY_SELFTEST_MIN (default 2) workloads are
#               REGRESSED and every output is right; exit 1 otherwise.
#
# Steps:
#   1. cargo build --release (a no-op when m31c is fresh), so the check
#      measures the tree, not a stale compiler. PARITY_NO_BUILD=1 skips it.
#   2. bench/parity/run.sh -n N --all, results into tmp/parity-check/
#      (PARITY_RESULTS overrides), never into bench/parity/results/.
#   3. Compare each row's ratio (m31_med / c_med) with
#      bench/parity/thresholds.txt (PARITY_THRESHOLDS overrides).
#   4. Print this script's own elapsed time ("parity-check: elapsed ..."):
#      from its start to its exit, so the wait for the tree lock and for
#      heavy (./dev parity-check takes both first) is not in it.
#
# thresholds.txt: one line per workload, "<workload> <max_ratio>  # comment";
# blank lines and lines starting with # are ignored. A threshold is
# max(median ratio x 1.10, worst ratio x 1.02) over several runs of the
# tip, rounded up to two decimals (bench/parity/thresholds.sh,
# ./dev parity-thresholds, writes it).
#
# Fails (exit 1) when
#   - any output is WRONG-OUTPUT or BUILD-FAIL (run.sh exits 1),
#   - any workload's ratio is above its threshold,
#   - a workload has no threshold, or a threshold names no workload.
# Each failure is printed as "REGRESSED <workload> ...", "WRONG <workload>",
# "NO-THRESHOLD <workload>" or "NO-WORKLOAD <workload>".
#
# Self-test: --selftest (above). PARITY_ABLATE=<knob> without --selftest
# passes --ablate <knob> to run.sh (knobs are bench/parity/ablate/<knob>.sh)
# and reports like a normal check.
#
# Why slowcall2 and a minimum of 2: the extra calls sit next to the stack
# probe, and F3 removed the probe from leaf functions, so only call-heavy
# workloads slow down by much. On the M8T tip (f09ce13) fib moved +39%
# (slowcall) and +92% (slowcall2) over its threshold and stdlib_math +2% and
# +32%. resopt_opt_str, sha256 and spectral moved 0-3% over theirs, or 32%
# for resopt_opt_str under slowcall and 2% under slowcall2: code-layout
# luck, not a margin. Requiring more than the two call-heavy workloads
# would make the self-test pass or fail on noise.
#
# Run it through heavy (./dev parity-check does): timings are only
# comparable when nothing else heavy runs. Not wired into gates.sh.
#
# Exit: 0 pass (or, with --selftest, the guard bit), 1 regression or wrong
# output (with --selftest: the guard did not bite enough), 2 usage or setup
# error.
set -euo pipefail

t0=$(date +%s)
elapsed() {
    local s=$(( $(date +%s) - t0 ))
    printf 'parity-check: elapsed %dm%02ds (own run time; lock and heavy wait excluded)\n' $((s / 60)) $((s % 60))
}
trap elapsed EXIT

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; }

rounds=${PARITY_ROUNDS:-5}
core_args=()
selftest=0
while [ $# -gt 0 ]; do
    case $1 in
        -n) rounds=${2:?-n needs a count}; shift 2 ;;
        -c) core_args=(-c "${2:?-c needs a core}"); shift 2 ;;
        --selftest) selftest=1; shift ;;
        -h|--help) trap - EXIT; usage; exit 0 ;;
        *) trap - EXIT; echo "parity-check: unknown argument $1" >&2; usage >&2; exit 2 ;;
    esac
done

TH=${PARITY_THRESHOLDS:-$ROOT/bench/parity/thresholds.txt}
OUT=${PARITY_RESULTS:-$ROOT/tmp/parity-check}
knob=${PARITY_ABLATE:-}
selftest_min=${PARITY_SELFTEST_MIN:-2}
if [ $selftest = 1 ]; then
    knob=${knob:-slowcall2}
    [[ $selftest_min =~ ^[1-9][0-9]*$ ]] || { echo "parity-check: PARITY_SELFTEST_MIN must be a positive count" >&2; exit 2; }
fi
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
awk -v knob="$knob" -v selftest="$selftest" -v smin="$selftest_min" '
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
        if (out != "OK") { printf "  WRONG        %-16s output %s\n", w, out; fail++; other++; next }
        if (!(w in th)) { printf "  NO-THRESHOLD %-16s ratio %s\n", w, ratio; fail++; other++; next }
        if (ratio + 0 > th[w] + 0) {
            printf "  REGRESSED    %-16s ratio %s > threshold %s (+%.0f%%)\n", w, ratio, th[w], (ratio / th[w] - 1) * 100
            reg = reg " " w; nreg++; fail++
        } else {
            printf "  ok           %-16s ratio %s <= %s\n", w, ratio, th[w]
        }
    }
    END {
        for (w in th) if (!(w in seen)) { printf "  NO-WORKLOAD  %-16s threshold %s has no row\n", w, th[w]; fail++; other++ }
        if (bad) exit 2
        if (reg != "") printf "parity-check: regressed (%d):%s\n", nreg, reg
        if (selftest) {
            if (other == 0 && nreg >= smin) {
                printf "parity-check: SELFTEST PASS, the guard bit: %d workload(s) REGRESSED under ablate %s (need >= %d)\n", nreg, knob, smin
                exit 0
            }
            printf "parity-check: SELFTEST FAIL: %d workload(s) REGRESSED under ablate %s (need >= %d), %d other problem(s)\n", nreg, knob, smin, other
            exit 1
        }
        if (fail) {
            printf "parity-check: FAIL, %d problem(s)%s\n", fail, (knob != "" ? " (ablate " knob ")" : "")
            exit 1
        }
        print "parity-check: PASS" (knob != "" ? " (ablate " knob ")" : "")
    }' "$TH" "$res" && status=0 || status=$?

echo "parity-check: results in ${res#"$ROOT"/}"
[ $rc = 1 ] && [ $status = 0 ] && status=1
exit $status
