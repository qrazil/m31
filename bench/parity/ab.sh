#!/usr/bin/env bash
# Before/after timing of one change, isolated from the working tree.
#
#   bench/parity/ab.sh -p <patch> [-b rev] [-l name] [-k] [run.sh opts] <workload...|--all>
#
# Checks out <rev> (default HEAD) as a detached worktree in
# tmp/ab-<name>/tree, runs bench/parity/run.sh there ("before"), applies
# <patch> with git apply, runs run.sh again ("after"), and prints, per
# workload, the m31 median before and after, the change in %, both m31/C
# ratios, and rdelta%: the change in the m31/C ratio. The two sides run one
# after the other, minutes apart, and the machine's speed drifts between
# them (seen: the C twins 10% faster in the second run); the C twin runs
# interleaved with each side, so rdelta% cancels that drift and is the number
# to quote. Then (unless AB_NO_DIRECT=1) the two m31 binaries of each
# workload are timed against each other, interleaved ABBA on the pinned core
# with the same -n: no drift at all, the cleanest number of the three. All
# three results files go to THIS tree's bench/parity/results as
# <date>-ab-<name>-before.txt, -after.txt and -direct.txt.
#
# AB_DIR overrides where the worktree and logs go (default tmp/).
#
# Why a worktree: the working tree is shared with other agents, so the
# baseline must not depend on what else is uncommitted in it, and reverting
# files in place to time "before" would race with them.
#
#   -p patch   the change (git diff output), required
#   -b rev     the base revision (default HEAD)
#   -l name    label (default: the patch file name without .patch)
#   -k         keep the worktree afterwards (default: removed)
#   other options (-n, -c) go to run.sh
#
# The compiler: if the patch touches src/ or lib/ (the stdlib is embedded in
# m31c with include_str!), each side is built with cargo build --release in
# the worktree (heavy); otherwise both sides use $M31C, or this tree's
# target/release binary.
#
# Each timed step runs through ~/mine/ai-kit/toolkit/bin/heavy --mem 2G
# unless already inside heavy, and waits inside the slot for the 1-minute
# load average to drop below PARITY_MAX_LOAD (default 2), as ablate.sh does.
# Exit: 0, 1 if a run.sh run failed, 2 on usage errors.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. ./config.sh

HEAVY=${HEAVY:-$HOME/mine/ai-kit/toolkit/bin/heavy}
MAXLOAD=${PARITY_MAX_LOAD:-2}
in_heavy() { [ "${PARITY_NO_HEAVY:-0}" = 1 ] || grep -q '/run-[^/]*\.scope$' /proc/self/cgroup; }
heavy() {
    if in_heavy || [ ! -x "$HEAVY" ]; then "$@"; else "$HEAVY" --mem 2G -- env PARITY_NO_HEAVY=1 "$@"; fi
}
wait_load() {
    local i=0
    while awk -v m="$MAXLOAD" '{ exit !($1 >= m) }' /proc/loadavg; do
        [ $i -eq 0 ] && echo "ab.sh: load $(cut -d' ' -f1 /proc/loadavg) >= $MAXLOAD, waiting" >&2
        i=$((i + 1)); [ $i -gt 180 ] && { echo "ab.sh: load still high, going on" >&2; return 0; }
        sleep 10
    done
}
# Internal: one timed run inside the heavy slot.
if [ "${AB_STEP:-}" = 1 ]; then
    wait_load
    exec "$@"
fi

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; }
die() { echo "ab.sh: $*" >&2; exit 2; }

patch="" rev=HEAD name="" keep=0 ropts=() targets=()
while [ $# -gt 0 ]; do
    case $1 in
        -p) patch=${2:?-p needs a patch}; shift 2 ;;
        -b) rev=${2:?-b needs a revision}; shift 2 ;;
        -l) name=${2:?-l needs a name}; shift 2 ;;
        -k) keep=1; shift ;;
        -n|-c) ropts+=("$1" "${2:?$1 needs a value}"); shift 2 ;;
        --all) targets+=(--all); shift ;;
        -h|--help) usage; exit 0 ;;
        -*) die "unknown option $1" ;;
        *) targets+=("$1"); shift ;;
    esac
done
[ -n "$patch" ] || { usage >&2; die "-p is required"; }
[ -f "$patch" ] || die "no such patch: $patch"
patch=$(cd "$(dirname "$patch")" && pwd)/$(basename "$patch")
[ ${#targets[@]} -gt 0 ] || die "no workloads (give names or --all)"
[ -n "$name" ] || name=$(basename "$patch" .patch)
base=$(git rev-parse --verify "$rev^{commit}") || die "bad revision $rev"

dir=${AB_DIR:-$ROOT/tmp}/ab-$name
tree=$dir/tree
[ ! -e "$tree" ] || die "$tree exists; remove it (git worktree remove --force $tree)"
mkdir -p "$dir"
git worktree add --detach "$tree" "$base" >/dev/null
cleanup() { [ $keep = 1 ] || git worktree remove --force "$tree"; }
trap cleanup EXIT
git -C "$tree" apply --check "$patch" || die "$patch does not apply to $base"

needs_build=0
grep -qE '^diff --git a/(src|lib)/' "$patch" && needs_build=1
compiler() {
    if [ $needs_build = 1 ]; then
        heavy bash -c "cd '$tree' && CARGO_TARGET_DIR='$dir/target' cargo build --release -q" >&2
        echo "$dir/target/release/$LANG_BIN"
    elif [ -n "${M31C:-}" ]; then
        echo "$M31C"
    else
        [ -x "$ROOT/target/release/$LANG_BIN" ] || die "no $ROOT/target/release/$LANG_BIN; run ./dev build or set M31C"
        echo "$ROOT/target/release/$LANG_BIN"
    fi
}

fail=0
side() {
    local s=$1 c
    c=$(compiler)
    heavy env AB_STEP=1 M31C="$c" PARITY_RESULTS="$ROOT/bench/parity/results" \
        PARITY_BUILD="$dir/build-$s" "$0" "$tree/bench/parity/run.sh" \
        "${ropts[@]}" -l "ab-$name-$s" "${targets[@]}" | tee "$dir/$s.log" || fail=1
}
side before
git -C "$tree" apply "$patch"
side after

bf=$(sed -n 's/^results: //p' "$dir/before.log")
af=$(sed -n 's/^results: //p' "$dir/after.log")
[ -f "$bf" ] && [ -f "$af" ] || die "a run left no results file (see $dir/*.log)"
echo
echo "# ab $name: $(basename "$bf") vs $(basename "$af")"
awk '
    FNR == 1 { f++ }
    /^#/ || NF < 12 { next }
    f == 1 { bm[$1] = $2; br[$1] = $6; order[++n] = $1 }
    f == 2 { am[$1] = $2; ar[$1] = $6; aflag[$1] = $11 " " $12 }
    END {
        printf "%-18s %9s %9s %8s %8s %8s %8s  %s\n", "workload", "m31_bef", "m31_aft", "delta%", "ratio_b", "ratio_a", "rdelta%", "after"
        for (i = 1; i <= n; i++) {
            w = order[i]
            if (!(w in am) || bm[w] == "-" || am[w] == "-") { printf "%-18s %9s\n", w, "n/a"; continue }
            printf "%-18s %9.4f %9.4f %+8.1f %8.3f %8.3f %+8.1f  %s\n", w, bm[w], am[w], (am[w] / bm[w] - 1) * 100, br[w], ar[w], (ar[w] / br[w] - 1) * 100, aflag[w]
        }
    }' "$bf" "$af" | tee "$dir/summary.txt"

# Direct: the before and after m31 binaries of each workload against each
# other, interleaved ABBA on one pinned core, the same way run.sh times m31
# against C. No drift between the sides, so this is the cleanest number.
[ "${AB_NO_DIRECT:-0}" = 1 ] && exit $fail
rounds=5 core=$(( $(nproc) - 1 ))
set -- "${ropts[@]}"
while [ $# -gt 0 ]; do
    case $1 in -n) rounds=$2 ;; -c) core=$2 ;; esac
    shift 2
done
pairs=()
for w in $(awk '!/^#/ && NF >= 12 && $11 == "OK" { print $1 }' "$af"); do
    b=$dir/build-before/$w-base/m31.bin a=$dir/build-after/$w-base/m31.bin
    [ -x "$b" ] && [ -x "$a" ] && pairs+=("$w" "$b" "$a")
done
[ ${#pairs[@]} -gt 0 ] || exit $fail
stamp=$(date +%Y-%m-%d)
df=$ROOT/bench/parity/results/$stamp-ab-$name-direct.txt
[ -e "$df" ] && df=$ROOT/bench/parity/results/$stamp-ab-$name-direct-$(date +%H%M%S).txt
{
    echo "# ab $name direct: before vs after m31 binaries, interleaved ABBA"
    echo "# date: $(date -Is); base: $base; patch: $(basename "$patch") ($(sha256sum "$patch" | cut -c1-12))"
    echo "# pinned to core $core with taskset; rounds: $rounds plus one untimed run each"
    echo "# load average at start: $(cut -d' ' -f1-3 /proc/loadavg)"
    echo "# time = median user+sys CPU seconds; delta% = after/before - 1; spread% = max IQR/median; NOISY when spread% > 10"
} > "$df"
cat > "$dir/direct.py" <<'PY'
import os, sys
core, rounds = sys.argv[1], int(sys.argv[2])
args = sys.argv[3:]
def run(binary):
    pid = os.fork()
    if pid == 0:
        nul = os.open(os.devnull, os.O_RDWR)
        os.dup2(nul, 0); os.dup2(nul, 1)
        os.execvp('taskset', ['taskset', '-c', core, binary])
    _, status, ru = os.wait4(pid, 0)
    if os.waitstatus_to_exitcode(status) != 0:
        sys.exit('ab.sh: %s failed' % binary)
    return ru.ru_utime + ru.ru_stime
def stats(t):
    t = sorted(t); n = len(t)
    med = t[n // 2] if n % 2 else (t[n // 2 - 1] + t[n // 2]) / 2
    q1, q3 = t[int((n - 1) * 0.25)], t[n - 1 - int((n - 1) * 0.25)]
    return med, (q3 - q1) / med * 100 if med > 0 else 0
print('%-18s %9s %9s %8s %8s %s' % ('# workload', 'before', 'after', 'delta%', 'spread%', 'load'), flush=True)
for i in range(0, len(args), 3):
    w, b, a = args[i:i + 3]
    run(b); run(a)
    tb, ta = [], []
    for r in range(rounds):
        for side in ((b, tb), (a, ta)) if r % 2 == 0 else ((a, ta), (b, tb)):
            side[1].append(run(side[0]))
    mb, sb = stats(tb); ma, sa = stats(ta)
    sp = max(sb, sa)
    print('%-18s %9.4f %9.4f %+8.1f %8.1f %s%s' % (w, mb, ma, (ma / mb - 1) * 100, sp,
          open('/proc/loadavg').read().split()[0], ' NOISY' if sp > 10 else ''), flush=True)
PY
heavy env AB_STEP=1 "$0" python3 -I "$dir/direct.py" "$core" "$rounds" "${pairs[@]}" | tee -a "$df" || fail=1
echo "# load average at end: $(cut -d' ' -f1-3 /proc/loadavg)" | tee -a "$df"
echo "direct: $df"
exit $fail
