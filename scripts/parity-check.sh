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
#               REGRESSED (in both runs, as below) and every output is right;
#               exit 1 otherwise.
#
# Steps:
#   1. cargo build --release (a no-op when m31c is fresh), so the check
#      measures the tree, not a stale compiler. PARITY_NO_BUILD=1 skips it.
#   2. bench/parity/run.sh -n N --all, results into tmp/parity-check/
#      (PARITY_RESULTS overrides), never into bench/parity/results/.
#   3. Compare each row's ratio (m31_med / c_med) with
#      bench/parity/thresholds.txt (PARITY_THRESHOLDS overrides).
#   4. Confirm: rerun only the workloads that were REGRESSED in step 3, once
#      (run.sh -n N <those workloads>, label check-confirm), and count a
#      workload as REGRESSED only when it is above its line in both runs.
#      Those cleared on the rerun are printed as noise. Why: on the unchanged
#      M8T tip (ce59c6e) fib measured 3.42-3.85 across check runs against a
#      line of 3.80 (the earlier 3-run baseline saw only 3.42-3.64), so a
#      single pass false-failed about one run in two; a real slowdown
#      repeats. The six-run line (84f4439) is 4.07.
#   5. Print this script's own elapsed time ("parity-check: elapsed ..."):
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
#   - any workload's ratio is above its threshold in the first pass and
#     again on the confirm rerun,
#   - a workload has no threshold, or a threshold names no workload.
# Each failure is printed as "REGRESSED <workload> ...", "WRONG <workload>",
# "NO-THRESHOLD <workload>" or "NO-WORKLOAD <workload>".
#
# Self-test: --selftest (above). PARITY_ABLATE=<knob> without --selftest
# passes --ablate <knob> to run.sh (knobs are bench/parity/ablate/<knob>.sh)
# and reports like a normal check.
#
# Why slowcall2 and a minimum of 2: only call-heavy workloads slow down by
# much. The extra calls are in every function now; when they sat next to the
# stack probe, which leaf functions did not have, this was measured. On the M8T tip (f09ce13) fib moved +39%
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

# run_pass <label> <workload args...>: run.sh into $OUT, log to $OUT/<label>.log,
# sets $res to the results file. Exit 2 on a setup failure.
run_pass() {
    local lab=$1; shift
    local args=(-n "$rounds" "${core_args[@]}" -l "$lab")
    [ -n "$knob" ] && args+=(--ablate "$knob")
    local log=$OUT/$lab.log
    echo "parity-check: run.sh ${args[*]} $* (thresholds: ${TH#"$ROOT"/})"
    set +e
    PARITY_RESULTS=$OUT bash bench/parity/run.sh "${args[@]}" "$@" >"$log" 2>&1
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
}

# compare <results> <tag> [only-workloads...]: print each row against its
# threshold; regressed names go to $OUT/<tag>.regressed, the count of other
# problems (WRONG, NO-THRESHOLD, NO-WORKLOAD) to $OUT/<tag>.other. With a
# list of workloads, only those rows count and NO-WORKLOAD is not checked.
compare() {
    local f=$1 tag=$2; shift 2
    echo
    echo "parity-check: ratio vs threshold, $tag (${f#"$ROOT"/})"
    awk -v only="$*" -v regf="$OUT/$tag.regressed" -v othf="$OUT/$tag.other" '
        BEGIN { n = split(only, o, " "); for (i = 1; i <= n; i++) want[o[i]] = 1; printf "" > regf }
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
        n && !($1 in want) { next }
        {
            w = $1; ratio = $6; out = $11; seen[w] = 1
            if (out != "OK") { printf "  WRONG        %-16s output %s\n", w, out; other++; next }
            if (!(w in th)) { printf "  NO-THRESHOLD %-16s ratio %s\n", w, ratio; other++; next }
            if (ratio + 0 > th[w] + 0) {
                printf "  REGRESSED    %-16s ratio %s > threshold %s (+%.0f%%)\n", w, ratio, th[w], (ratio / th[w] - 1) * 100
                print w > regf
            } else {
                printf "  ok           %-16s ratio %s <= %s\n", w, ratio, th[w]
            }
        }
        END {
            if (!n) for (w in th) if (!(w in seen)) { printf "  NO-WORKLOAD  %-16s threshold %s has no row\n", w, th[w]; other++ }
            print other + 0 > othf
            if (bad) exit 2
        }' "$TH" "$f" || exit 2
}

run_pass "$label" --all
rc1=$rc
res1=$res
compare "$res1" first
mapfile -t reg1 <"$OUT/first.regressed"
other=$(cat "$OUT/first.other")

# Confirm: rerun only the REGRESSED workloads once; a workload fails only
# when it is above its line in both runs. On the unchanged tip fib alone
# drifted 3.42-3.85 (earlier three-run line 3.80) between runs; a real
# slowdown repeats.
confirmed=()
rc2=0
if [ ${#reg1[@]} -gt 0 ]; then
    echo
    echo "parity-check: ${#reg1[@]} REGRESSED in the first pass (${reg1[*]}); rerunning them once to confirm"
    run_pass "$label-confirm" "${reg1[@]}"
    rc2=$rc
    res2=$res
    compare "$res2" confirm "${reg1[@]}"
    mapfile -t confirmed <"$OUT/confirm.regressed"
    other=$(( other + $(cat "$OUT/confirm.other") ))
fi

echo
nreg=${#confirmed[@]}
cleared=()
for w in "${reg1[@]}"; do
    [[ " ${confirmed[*]} " == *" $w "* ]] || cleared+=("$w")
done
[ ${#cleared[@]} -gt 0 ] && echo "parity-check: cleared on rerun (noise, not counted): ${cleared[*]}"
[ $nreg -gt 0 ] && echo "parity-check: regressed in both runs ($nreg): ${confirmed[*]}"
[ $rc1 = 1 ] || [ $rc2 = 1 ] && [ "$other" = 0 ] && other=1

if [ $selftest = 1 ]; then
    if [ "$other" = 0 ] && [ $nreg -ge "$selftest_min" ]; then
        echo "parity-check: SELFTEST PASS, the guard bit: $nreg workload(s) REGRESSED in both runs under ablate $knob (need >= $selftest_min)"
        status=0
    else
        echo "parity-check: SELFTEST FAIL: $nreg workload(s) REGRESSED in both runs under ablate $knob (need >= $selftest_min), $other other problem(s)"
        status=1
    fi
elif [ $nreg -gt 0 ] || [ "$other" != 0 ]; then
    echo "parity-check: FAIL, $((nreg + other)) problem(s)${knob:+ (ablate $knob)}"
    status=1
else
    echo "parity-check: PASS${knob:+ (ablate $knob)}"
    status=0
fi
echo "parity-check: results in ${res1#"$ROOT"/}${res2:+ and ${res2#"$ROOT"/}}"
exit $status
