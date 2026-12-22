#!/usr/bin/env bash
# m31 vs C parity runner: build each workload's m31 program and its
# same-algorithm C twin with identical flags, check both outputs, then time
# them alternately, pinned to one core, and write one results file.
#
#   bench/parity/run.sh [-n N] [-c core] [-l label] [--ablate knob]
#                       [--all | workload|dir ...]
#
#   -n N          timed rounds per workload (default 5); each round runs
#                 m31 once and C once, alternating which goes first (ABBA)
#   -c core       CPU to pin both binaries to with taskset (default: last CPU)
#   -l label      results file label (default: run, or ablate-<knob>)
#   --ablate knob source bench/parity/ablate/<knob>.sh before building; see
#                 "Ablation hook" below. Exit 2 if it does not exist.
#   --all         every bench/parity/workloads/<name>/ with a main.m31
#
# A workload is bench/parity/workloads/<name>/{main.m31,main.c,expected.txt}
# (PARITY_WORKLOADS overrides the directory). A path to any directory with
# those three files works too, e.g. a tmp copy.
#
# Build (into tmp/parity-build/, git-ignored):
#   m31: $M31C -emit-c main.m31 --out out.c, then
#        $CC $PARITY_CFLAGS -pthread -I runtime -c out.c, linked against the
#        runtime compiled as separate objects (rt.c, scheduler.c, and the
#        reactor and context switch runtime/arch.sh picks), -lm
#   C:   $CC $PARITY_CFLAGS -pthread main.c -lm
#   PARITY_CFLAGS defaults to "-O2 -ffp-contract=off" plus the code-placement
#   flags of runtime/arch.sh (rt_place_cflags $CC), the same as build.sh, for
#   both sides: on the i7-8750H a hot loop's jump placement alone moved
#   m31 fannkuch about 20% (docs/perf-board.md, "JF2 measurements").
#
# Timing: CPU time = user + sys of the child (wait4 rusage, microseconds),
# peak RSS from the same rusage. One untimed run of each binary checks its
# stdout against expected.txt first; every timed run is checked again.
#
# Results: bench/parity/results/<YYYY-MM-DD>-<label>.txt (a -HHMMSS suffix
# is added when that name exists), also printed. Header lines start with
# "# ": git sha, m31c, gcc and clang versions, flags, CPU, core, rounds,
# load average. One row per workload, whitespace-separated:
#   workload m31_med m31_min c_med c_min ratio spread% m31_rss c_rss load output verdict
#   - times in seconds, rss in MiB, ratio = m31_med / c_med
#   - spread% = the larger of the two sides' interquartile range / median
#   - load = highest 1-minute load average seen around the workload's rounds
#   - output: OK, WRONG-OUTPUT or BUILD-FAIL
#   - verdict: PARITY (ratio <= 1.10) or GAP, with ",NOISY" when spread% > 10
#
# Exit: 0 when every output is OK, 1 on any WRONG-OUTPUT or BUILD-FAIL,
# 2 on usage errors.
#
# Ablation hook (measurement only, written by M2): bench/parity/ablate/<knob>.sh
# is sourced by this script and may set
#   ABLATE_CFLAGS   extra flags for the m31 program and runtime compile
#                   (the runtime objects are rebuilt with them)
#   ABLATE_LDFLAGS  extra flags for the m31 link (e.g. -static)
# and may define a function `ablate_emitted <out.c>` that edits the emitted C
# in place. The C twin is the reference and is never ablated.
#
# Run it through heavy (./dev parity-run does): timings are only comparable
# when nothing else heavy runs.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. ./config.sh
. ./runtime/arch.sh

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; }

rounds=5
core=$(( $(nproc) - 1 ))
label=""
knob=""
all=0
names=()
while [ $# -gt 0 ]; do
    case $1 in
        -n) rounds=${2:?-n needs a count}; shift 2 ;;
        -c) core=${2:?-c needs a core}; shift 2 ;;
        -l) label=${2:?-l needs a label}; shift 2 ;;
        --ablate) knob=${2:?--ablate needs a knob}; shift 2 ;;
        --all) all=1; shift ;;
        -h|--help) usage; exit 0 ;;
        -*) echo "run.sh: unknown option $1" >&2; usage >&2; exit 2 ;;
        *) names+=("$1"); shift ;;
    esac
done
case $rounds in ''|*[!0-9]*|0) echo "run.sh: -n wants a positive integer" >&2; exit 2 ;; esac

WL=${PARITY_WORKLOADS:-$ROOT/bench/parity/workloads}
RES=${PARITY_RESULTS:-$ROOT/bench/parity/results}
BUILD=${PARITY_BUILD:-$ROOT/tmp/parity-build}
CC=${CC:-cc}
CFLAGS=${PARITY_CFLAGS:--O2 -ffp-contract=off $(rt_place_cflags "$CC")}
M31C=${M31C:-}
if [ -z "$M31C" ]; then
    for c in "target/release/$LANG_BIN" "target/debug/$LANG_BIN"; do
        [ -x "$c" ] && { M31C=$ROOT/$c; break; }
    done
fi
[ -x "${M31C:-}" ] || { echo "run.sh: no $LANG_BIN; run ./dev build" >&2; exit 2; }

ABLATE_CFLAGS="" ABLATE_LDFLAGS=""
if [ -n "$knob" ]; then
    hook=$ROOT/bench/parity/ablate/$knob.sh
    [ -f "$hook" ] || { echo "run.sh: unknown ablation knob '$knob' (no $hook)" >&2; exit 2; }
    . "$hook"
fi
[ -n "$label" ] || label=${knob:+ablate-$knob}
[ -n "$label" ] || label=run

if [ $all = 1 ]; then
    for d in "$WL"/*/; do [ -f "$d/main.m31" ] && names+=("$(basename "$d")"); done
fi
[ ${#names[@]} -gt 0 ] || { echo "run.sh: no workloads (give names or --all)" >&2; usage >&2; exit 2; }

# Resolve every workload to a directory before building anything.
dirs=()
for n in "${names[@]}"; do
    if [ -d "$n" ]; then d=$(cd "$n" && pwd); else d=$WL/$n; fi
    for f in main.m31 main.c expected.txt; do
        [ -f "$d/$f" ] || { echo "run.sh: workload '$n': missing $d/$f" >&2; exit 2; }
    done
    dirs+=("$d")
done

mkdir -p "$BUILD" "$RES"
tag=${knob:-base}

# Runtime as separate objects, rebuilt each run (its sources may change).
rtdir=$BUILD/runtime-$tag
mkdir -p "$rtdir"
rtobjs=()
for src in runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM"; do
    o=$rtdir/$(basename "${src%.*}").o
    # shellcheck disable=SC2086
    $CC $CFLAGS $ABLATE_CFLAGS -pthread -I runtime -c "$src" -o "$o"
    rtobjs+=("$o")
done

# The timer: runs both binaries alternately under taskset, checks stdout
# every time, prints per-run lines "<side> <cpu_s> <maxrss_kb> <ok>".
timer() {
    python3 -I - "$@" <<'PY'
import os, sys
core, rounds, expected, m31, c, scratch = sys.argv[1:7]
rounds = int(rounds)
want = open(expected, 'rb').read()
def run(side, binary):
    out = os.path.join(scratch, side + '.out')
    pid = os.fork()
    if pid == 0:
        fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o644)
        nul = os.open(os.devnull, os.O_RDWR)
        os.dup2(nul, 0); os.dup2(fd, 1)
        os.execvp('taskset', ['taskset', '-c', core, binary])
    _, status, ru = os.wait4(pid, 0)
    ok = os.waitstatus_to_exitcode(status) == 0 and open(out, 'rb').read() == want
    print(side, '%.6f' % (ru.ru_utime + ru.ru_stime), ru.ru_maxrss, int(ok), flush=True)
    return ok
# Untimed check (and warm-up) first; stop early on a wrong output.
if not (run('m31', m31) & run('c', c)):
    print('check', 0); sys.exit(0)
print('check', 1)
for i in range(rounds):
    order = [('m31', m31), ('c', c)] if i % 2 == 0 else [('c', c), ('m31', m31)]
    for side, b in order:
        run(side, b)
PY
}

load1() { cut -d' ' -f1 /proc/loadavg; }

# stats <file of "side cpu rss ok" lines> <side> -> "med min iqr_pct rss_mib"
stats() {
    awk -v s="$2" '$1 == s { t[++n] = $2; if ($3 > r) r = $3 }
        END {
            if (n == 0) { print "- - 0 -"; exit }
            for (i = 1; i <= n; i++) for (j = i + 1; j <= n; j++)
                if (t[j] < t[i]) { x = t[i]; t[i] = t[j]; t[j] = x }
            med = (n % 2) ? t[(n + 1) / 2] : (t[n / 2] + t[n / 2 + 1]) / 2
            q1 = t[int((n - 1) * 0.25) + 1]; q3 = t[n - int((n - 1) * 0.25)]
            printf "%.4f %.4f %.1f %.1f\n", med, t[1], (med > 0 ? (q3 - q1) / med * 100 : 0), r / 1024
        }' "$1"
}

stamp=$(date +%Y-%m-%d)
outf=$RES/$stamp-$label.txt
[ -e "$outf" ] && outf=$RES/$stamp-$label-$(date +%H%M%S).txt
sha=$(git rev-parse HEAD)
git diff --quiet HEAD -- 2>/dev/null || sha="$sha (dirty)"
{
    echo "# m31 vs C parity -- bench/parity/run.sh"
    echo "# date: $(date -Is)"
    echo "# git: $sha"
    echo "# m31c: $M31C ($(sha256sum "$M31C" | cut -c1-12))"
    echo "# cc: $CC = $($CC --version | head -1)"
    echo "# gcc: $(gcc --version 2>/dev/null | head -1 || echo none)"
    echo "# clang: $(clang --version 2>/dev/null | head -1 || echo none)"
    echo "# flags: $CFLAGS -pthread (m31: + -I runtime, runtime as separate TU: rt.c scheduler.c $RT_REACTOR_C $RT_CTX_ASM; both -lm)"
    echo "# ablate: ${knob:-none}${knob:+ (cflags: ${ABLATE_CFLAGS:-none}; ldflags: ${ABLATE_LDFLAGS:-none})}"
    echo "# cpu: $(sed -n 's/^model name[[:space:]]*: //p' /proc/cpuinfo | head -1); pinned to core $core with taskset"
    echo "# rounds: $rounds (alternating ABBA, plus one untimed output check each)"
    echo "# load average at start: $(cut -d' ' -f1-3 /proc/loadavg)"
    echo "# time = median/min user+sys CPU seconds; ratio = m31_med/c_med; spread% = max IQR/median of both sides; rss MiB; NOISY when spread% > 10"
    printf '# %-16s %8s %8s %8s %8s %6s %7s %7s %7s %5s %-12s %s\n' \
        workload m31_med m31_min c_med c_min ratio spread% m31_rss c_rss load output verdict
} > "$outf"
cat "$outf"

fail=0
row() { printf '%-18s %8s %8s %8s %8s %6s %7s %7s %7s %5s %-12s %s\n' "$@" | tee -a "$outf"; }

for d in "${dirs[@]}"; do
    name=$(basename "$d")
    b=$BUILD/$name-$tag
    rm -rf "$b"; mkdir -p "$b"
    log=$b/build.log
    if ! {
        "$M31C" -emit-c "$d/main.m31" --out "$b/out.c" &&
        if declare -F ablate_emitted >/dev/null; then ablate_emitted "$b/out.c"; fi &&
        # shellcheck disable=SC2086
        $CC $CFLAGS $ABLATE_CFLAGS -pthread -I runtime -c "$b/out.c" -o "$b/out.o" &&
        # shellcheck disable=SC2086
        $CC $CFLAGS $ABLATE_CFLAGS -pthread -o "$b/m31.bin" "$b/out.o" "${rtobjs[@]}" -lm $ABLATE_LDFLAGS &&
        # shellcheck disable=SC2086
        $CC $CFLAGS -pthread -o "$b/c.bin" "$d/main.c" -lm
    } >"$log" 2>&1; then
        echo "run.sh: $name: build failed, see $log" >&2
        row "$name" - - - - - - - - - BUILD-FAIL -
        fail=1; continue
    fi
    l0=$(load1)
    timer "$core" "$rounds" "$d/expected.txt" "$b/m31.bin" "$b/c.bin" "$b" > "$b/times.txt"
    l1=$(load1)
    load=$(awk -v a="$l0" -v b="$l1" 'BEGIN { print (a > b) ? a : b }')
    if ! grep -q '^check 1$' "$b/times.txt" || awk '$4 == "0" { bad = 1 } END { exit !bad }' "$b/times.txt"; then
        for side in m31 c; do
            if awk -v s=$side '$1 == s && $4 == "0" { bad = 1 } END { exit !bad }' "$b/times.txt"; then
                echo "run.sh: $name: $side output differs from expected.txt (diff $b/$side.out $d/expected.txt)" >&2
            fi
        done
        row "$name" - - - - - - - - "$load" WRONG-OUTPUT -
        fail=1; continue
    fi
    sed -i '/^check /d; 1,2d' "$b/times.txt"   # drop the untimed check runs
    read -r mmed mmin mspr mrss < <(stats "$b/times.txt" m31)
    read -r cmed cmin cspr crss < <(stats "$b/times.txt" c)
    read -r ratio spread verdict < <(awk -v m="$mmed" -v c="$cmed" -v a="$mspr" -v b="$cspr" 'BEGIN {
        r = (c > 0) ? m / c : 0; s = (a > b) ? a : b
        v = (r <= 1.10) ? "PARITY" : "GAP"; if (s > 10) v = v ",NOISY"
        printf "%.3f %.1f %s\n", r, s, v }')
    row "$name" "$mmed" "$mmin" "$cmed" "$cmin" "$ratio" "$spread" "$mrss" "$crss" "$load" OK "$verdict"
done

echo "# load average at end: $(cut -d' ' -f1-3 /proc/loadavg)" | tee -a "$outf"
echo "results: $outf"
exit $fail
