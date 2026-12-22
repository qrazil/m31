#!/usr/bin/env bash
# Ablation: build the m31 side of a workload with one overhead removed from a
# tmp copy of the emitted C, and time it against the untouched C twin.
# MEASUREMENT ONLY: the runtime and the compiler are never changed, and a
# knob's number is an UPPER BOUND on what the matching fix could win.
#
#   bench/parity/ablate.sh <knob> [run.sh options] <workload...|--all>
#       run.sh --ablate <knob>: results/<date>-ablate-<knob>.txt
#   bench/parity/ablate.sh --list
#       the knobs, one per line, with what each removes
#   bench/parity/ablate.sh check [knob...]
#       build every workload with each knob (default: all) and check its
#       output once against expected.txt; no timing. Exit 1 on any failure.
#   bench/parity/ablate.sh census [-l label]
#       counters.sh and emitstat.sh --tsv for every workload, into
#       results/<date>-<label>-counters.txt and -emitstat.tsv (label:
#       census). Counting builds; never timed.
#   bench/parity/ablate.sh cvariants [-n N] [workload...]
#       time each c_variants line of a workload as its own C twin against
#       the same m31 program, into results/<date>-cvariants.txt. A row is
#       named <workload>.<variant>, e.g. resopt_res32.merged24.
#   bench/parity/ablate.sh sweep [-n N] [-b N] [-l label]
#       everything M2 needs, one heavy job at a time: run.sh -n B (default
#       11) -l label (default baseline; M9 used final) --all, every knob
#       with -n N (default 5) --all, cvariants, census. Inside each heavy slot it waits for the 1-minute
#       load average to drop below PARITY_MAX_LOAD (default 2) before timing.
#
# Knobs live in bench/parity/ablate/<knob>.sh (see run.sh, "Ablation hook");
# the overrides most of them use are in bench/parity/ablate/abl.h.
# sweep runs each step through ~/mine/ai-kit/toolkit/bin/heavy --mem 2G on
# its own, unless it is already inside heavy (PARITY_NO_HEAVY=1, or a
# systemd-run scope); run the other modes through heavy (./dev ablate does).
# Results go to bench/parity/results/ (PARITY_RESULTS); builds to
# tmp/parity-build/ (PARITY_BUILD).
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. ./config.sh

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; }
die() { echo "ablate.sh: $*" >&2; exit 2; }

ADIR=$ROOT/bench/parity/ablate
WL=${PARITY_WORKLOADS:-$ROOT/bench/parity/workloads}
RES=${PARITY_RESULTS:-$ROOT/bench/parity/results}
BUILD=${PARITY_BUILD:-$ROOT/tmp/parity-build}
HEAVY=${HEAVY:-$HOME/mine/ai-kit/toolkit/bin/heavy}
MAXLOAD=${PARITY_MAX_LOAD:-2}

knobs() { for f in "$ADIR"/*.sh; do b=$(basename "$f" .sh); case $b in _*) ;; *) echo "$b" ;; esac; done; }
workloads() { for d in "$WL"/*/; do [ -f "$d/main.m31" ] && basename "$d"; done; }

# Already inside heavy (./dev ablate runs this under it; heavy puts its job
# in a systemd-run scope, run-*.scope): a nested heavy would wait on itself.
in_heavy() { [ "${PARITY_NO_HEAVY:-0}" = 1 ] || grep -q '/run-[^/]*\.scope$' /proc/self/cgroup; }
heavy() {
    if in_heavy || [ ! -x "$HEAVY" ]; then "$@"; else "$HEAVY" --mem 2G -- env PARITY_NO_HEAVY=1 "$@"; fi
}

# Wait (up to 30 min) for the 1-minute load average to drop below MAXLOAD.
wait_load() {
    local i=0
    while awk -v m="$MAXLOAD" '{ exit !($1 >= m) }' /proc/loadavg; do
        [ $i -eq 0 ] && echo "ablate.sh: load $(cut -d' ' -f1 /proc/loadavg) >= $MAXLOAD, waiting" >&2
        i=$((i + 1)); [ $i -gt 180 ] && { echo "ablate.sh: load still high, going on" >&2; return 0; }
        sleep 10
    done
}

m31c() {
    local c
    for c in "target/release/$LANG_BIN" "target/debug/$LANG_BIN"; do
        [ -x "$c" ] && { echo "$ROOT/$c"; return; }
    done
    die "no $LANG_BIN; run ./dev build"
}

# check [knob...]: build-and-run once per knob and workload, no timing.
cmd_check() {
    . ./runtime/arch.sh
    local ks=("$@") M31C k w b fail=0
    [ ${#ks[@]} -gt 0 ] || mapfile -t ks < <(knobs)
    M31C=$(m31c)
    local CC=${CC:-cc} CFLAGS=${PARITY_CFLAGS:--O2 -ffp-contract=off}
    for k in "${ks[@]}"; do
        [ -f "$ADIR/$k.sh" ] || die "unknown knob '$k' (ablate.sh --list)"
        (
            ABLATE_CFLAGS="" ABLATE_LDFLAGS=""
            unset -f ablate_emitted
            . "$ADIR/$k.sh"
            rt=$BUILD/check-$k/runtime; mkdir -p "$rt"; objs=()
            for src in runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM"; do
                o=$rt/$(basename "${src%.*}").o
                # shellcheck disable=SC2086
                $CC $CFLAGS $ABLATE_CFLAGS -pthread -I runtime -c "$src" -o "$o"; objs+=("$o")
            done
            f=0
            for w in $(workloads); do
                b=$BUILD/check-$k/$w; mkdir -p "$b"
                if "$M31C" -emit-c "$WL/$w/main.m31" --out "$b/out.c" &&
                   { ! declare -F ablate_emitted >/dev/null || ablate_emitted "$b/out.c"; } &&
                   $CC $CFLAGS $ABLATE_CFLAGS -pthread -I runtime -c "$b/out.c" -o "$b/out.o" 2>"$b/cc.log" &&
                   $CC $CFLAGS $ABLATE_CFLAGS -pthread -o "$b/m31.bin" "$b/out.o" "${objs[@]}" -lm $ABLATE_LDFLAGS 2>>"$b/cc.log"
                then
                    if "$b/m31.bin" </dev/null >"$b/out.txt" 2>"$b/err.txt" && cmp -s "$b/out.txt" "$WL/$w/expected.txt"
                    then echo "ok    $k $w"
                    else echo "WRONG $k $w (diff $b/out.txt $WL/$w/expected.txt)"; f=1; fi
                else echo "BUILD $k $w (see $b/cc.log)"; f=1; fi
            done
            exit $f
        ) || fail=1
    done
    return $fail
}

# census [-l label]: counters and emitstat for every workload.
cmd_census() {
    local label=census
    while [ $# -gt 0 ]; do case $1 in -l) label=$2; shift 2 ;; *) die "census: unknown argument $1" ;; esac; done
    mkdir -p "$RES"
    local d; d=$(date +%Y-%m-%d)
    local cf=$RES/$d-$label-counters.txt ef=$RES/$d-$label-emitstat.tsv w line
    export TMPDIR=$BUILD/census-tmp; mkdir -p "$TMPDIR"
    {
        echo "# dynamic counts, bench/parity/counters.sh <workload> (-O2 -DRC_DEBUG -DRT_COUNT_OPS); never timed"
        echo "# date: $(date -Is)"
        echo "# git: $(git rev-parse HEAD)"
        echo "# workload rc_inc rc_dec alloc free stack_check rc_live"
    } > "$cf"
    for w in $(workloads); do
        line=$(bench/parity/counters.sh "$w" | tr '\n' ' ')
        awk -v w="$w" -v l="$line" 'BEGIN {
            n = split(l, a, " "); for (i = 1; i <= n; i++) { split(a[i], kv, "="); v[kv[1]] = kv[2] }
            printf "%-18s %s %s %s %s %s %s\n", w, v["__rt_rc_inc"], v["__rt_rc_dec"], v["__rt_alloc"], v["__rt_free"], v["__rt_stack_check"], v["__rc_live"] }' >> "$cf"
    done
    {
        echo "# static census, bench/parity/emitstat.sh --tsv, per workload: @total, @text, @inline-missed and the workload's own fn_main* rows"
        echo "# date: $(date -Is)"
        echo "# git: $(git rev-parse HEAD)"
        printf '# workload\tfunction\tsymbol\tcount\n'
    } > "$ef"
    for w in $(workloads); do
        bench/parity/emitstat.sh "$WL/$w/main.m31" --tsv | awk -F'\t' -v w="$w" -v OFS='\t' '$1 ~ /^(@|fn_main)/ { print w, $0 }' >> "$ef"
    done
    echo "results: $cf"
    echo "results: $ef"
}

# cvariants [-n N] [workload...]: each c_variants line as its own twin.
cmd_cvariants() {
    local n=5 ws=() w d v name line
    while [ $# -gt 0 ]; do case $1 in -n) n=$2; shift 2 ;; -*) die "cvariants: unknown option $1" ;; *) ws+=("$1"); shift ;; esac; done
    if [ ${#ws[@]} -eq 0 ]; then
        for w in $(workloads); do [ -f "$WL/$w/c_variants" ] && ws+=("$w"); done
    fi
    local root=$BUILD/cvariants dirs=()
    rm -rf "$root"; mkdir -p "$root"
    for w in "${ws[@]}"; do
        [ -f "$WL/$w/c_variants" ] || die "cvariants: $w has no c_variants"
        while IFS= read -r line; do
            case $line in ''|'#'*) continue ;; esac
            # "-DLAYOUT=merged24" -> merged24, "-DALLOW_INLINE=1" -> inline1
            v=${line##*=}; case $line in *ALLOW_INLINE*) v=inline$v ;; esac
            name=$w.$v; d=$root/$name; mkdir -p "$d"
            cp "$WL/$w/main.m31" "$WL/$w/expected.txt" "$d/"
            # The flags become #defines at the top of the twin, so run.sh's
            # plain `cc main.c` build gets them.
            {
                for f in $line; do
                    case $f in -D*=*) f=${f#-D}; echo "#define ${f%%=*} ${f#*=}" ;;
                               -D*) echo "#define ${f#-D} 1" ;;
                               *) die "cvariants: $w: only -D flags are supported, got $f" ;; esac
                done
                echo "#line 1 \"$WL/$w/main.c\""
                cat "$WL/$w/main.c"
            } > "$d/main.c"
            dirs+=("$d")
        done < "$WL/$w/c_variants"
    done
    bench/parity/run.sh -n "$n" -l cvariants "${dirs[@]}"
}

cmd_sweep() {
    local n=5 nb=11 label=baseline k
    while [ $# -gt 0 ]; do case $1 in -n) n=$2; shift 2 ;; -b) nb=$2; shift 2 ;; -l) label=$2; shift 2 ;; *) die "sweep: unknown argument $1" ;; esac; done
    # Each timed step waits for the load inside the heavy slot, so the wait
    # is over when the timing starts, not when the slot was first asked for.
    heavy "$0" _quiet bench/parity/run.sh -n "$nb" -l "$label" --all || true
    for k in $(knobs); do
        heavy "$0" _quiet bench/parity/run.sh -n "$n" --ablate "$k" --all || true
    done
    heavy "$0" _quiet "$0" cvariants -n "$n" || true
    heavy "$0" census
}

[ $# -gt 0 ] || { usage >&2; exit 2; }
case $1 in
    -h|--help) usage ;;
    --list)
        for k in $(knobs); do printf '%-14s %s\n' "$k" "$(sed -n '1s/^# Ablation knob [^ ]* ([^)]*)[: ]*//p' "$ADIR/$k.sh")"; done ;;
    check) shift; cmd_check "$@" ;;
    census) shift; cmd_census "$@" ;;
    cvariants) shift; cmd_cvariants "$@" ;;
    sweep) shift; cmd_sweep "$@" ;;
    _quiet) shift; wait_load; exec "$@" ;;   # internal: wait for load < MAXLOAD, then run
    -*) die "unknown option $1" ;;
    *)
        k=$1; shift
        [ -f "$ADIR/$k.sh" ] && [ "${k#_}" = "$k" ] || die "unknown knob '$k' (ablate.sh --list)"
        [ $# -gt 0 ] || die "give workloads or --all"
        exec bench/parity/run.sh --ablate "$k" "$@" ;;
esac
