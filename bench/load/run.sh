#!/usr/bin/env bash
# The load suite's driver (docs/load-testing.md). Builds the m31 programs for
# each side and hands over to `load run`, which is written in m31.
#
#   bench/load/run.sh [--full] [--scenario A[,B]] [--base REV] [--ref go]
#                     [--rounds N] [--soak MIN] [--out DIR]
#
#   (default)        quick tier, this tree only, <= 5 min
#   --full           every scenario
#   --scenario A,B   only these (any tier)
#   --base REV       build REV's m31c in a scratch dir and run every scenario
#                    on both, interleaved; the table compares this tree to REV
#   --head REV       test REV instead of this tree (built the same way)
#   --ref go         add httpserver's Go net/http goserver as a reference side
#                    (scenarios marked ref=go only; needs go)
#   --rounds N       rounds per side (default 3)
#   --soak MIN       length of the soak scenario (full tier; default 2)
#   --out DIR        results directory (default tmp/load/<date>-<time>)
#
# Environment: LOAD_SCRATCH (base checkouts and builds; default
# tmp/load/build), LOAD_GOSERVER_SRC (default
# ~/homelab/repo-extractions/httpserver/bench/goserver), LOAD_ARGS (extra
# key=value for `load run`, e.g. gate_busy=0.3 gate_wait=600).
# Exit: 0 all PASS, 1 any FAIL, 2 usage or build failure.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"

tier=quick only="" base="" head="" ref="" rounds=3 soak="" out=""
while [ $# -gt 0 ]; do
    case $1 in
        --full) tier=full; shift ;;
        --scenario) only=${2:?--scenario needs a name}; shift 2 ;;
        --base) base=${2:?--base needs a git revision}; shift 2 ;;
        --head) head=${2:?--head needs a git revision}; shift 2 ;;
        --ref) ref=${2:?--ref needs go}; shift 2 ;;
        --rounds) rounds=${2:?}; shift 2 ;;
        --soak) soak=${2:?}; shift 2 ;;
        --out) out=${2:?}; shift 2 ;;
        -h | --help) sed -n '2,25p' "$0"; exit 0 ;;
        *) echo "load: unknown option $1 (--help)" >&2; exit 2 ;;
    esac
done
[ -z "$ref" ] || [ "$ref" = go ] || { echo "load: --ref takes only go" >&2; exit 2; }

out=${out:-$ROOT/tmp/load/$(date +%Y%m%d-%H%M%S)}
scratch=${LOAD_SCRATCH:-$ROOT/tmp/load/build}
mkdir -p "$out/srv" "$scratch"
out=$(cd "$out" && pwd)
scratch=$(cd "$scratch" && pwd)

# 20000 connections need descriptors: raise the soft limit for this process
# tree only, up to the hard limit. Nothing system-wide changes.
hard=$(ulimit -Hn)
want=200000
if [ "$hard" != unlimited ] && [ "$hard" -lt "$want" ]; then want=$hard; fi
ulimit -n "$want" 2>/dev/null || true

# build_side NAME TREE: TREE's m31c compiles this tree's suite sources.
build_side() {
    local name=$1 tree=$2 bin=$scratch/bin/$1
    mkdir -p "$bin"
    if [ ! -x "$tree/target/debug/m31c" ] || [ "$tree" = "$ROOT" ]; then
        (cd "$tree" && cargo build -q) || { echo "load: cargo build failed in $tree" >&2; exit 2; }
    fi
    for prog in server probe load; do
        "$tree/build.sh" "$ROOT/bench/load/$prog.m31" -o "$bin/$prog" >"$bin/build-$prog.log" 2>&1 ||
            { cat "$bin/build-$prog.log" >&2; echo "load: $name: cannot build $prog.m31" >&2; exit 2; }
    done
    echo "$bin"
}

# rev_tree REV: REV exported into the scratch dir (cached by commit).
rev_tree() {
    local sha tree
    sha=$(git rev-parse --verify "$1^{commit}") || { echo "load: no such revision $1" >&2; exit 2; }
    tree=$scratch/rev-${sha:0:12}
    if [ ! -f "$tree/build.sh" ]; then
        mkdir -p "$tree"
        git archive "$sha" | tar -x -C "$tree"
    fi
    echo "$tree"
}

if [ -n "$head" ]; then
    head_bin=$(build_side head "$(rev_tree "$head")")
else
    head_bin=$(build_side head "$ROOT")
fi
sides="head:$head_bin"
if [ -n "$base" ]; then
    sides="$sides,base:$(build_side base "$(rev_tree "$base")")"
fi
if [ "$ref" = go ]; then
    command -v go >/dev/null || { echo "load: --ref go needs go on PATH" >&2; exit 2; }
    src=${LOAD_GOSERVER_SRC:-$HOME/homelab/repo-extractions/httpserver/bench/goserver}
    gdir=$scratch/goserver
    mkdir -p "$gdir"
    cp "$src/main.go" "$src/go.mod" "$gdir/"
    (cd "$gdir" && GOCACHE=$scratch/gocache GOPATH=$scratch/gopath GOFLAGS=-mod=mod go build -o goserver main.go) ||
        { echo "load: cannot build goserver" >&2; exit 2; }
    sides="$sides,go:$gdir/goserver"
fi

{
    echo "suite: $(git rev-parse --short HEAD)$(git diff --quiet HEAD -- bench/load || echo '+dirty')"
    echo "head: ${head:-this tree ($(git rev-parse --short HEAD)$(git diff --quiet HEAD -- runtime lib src || echo '+dirty'))}"
    [ -n "$base" ] && echo "base: $base ($(git rev-parse --short "$base^{commit}"))"
    echo "tier: $tier${only:+ only=$only} rounds=$rounds sides=$sides"
    echo "host: $(nproc) cpus, $(awk '/MemAvailable/{print int($2/1024)" MB available"}' /proc/meminfo), ulimit -n $(ulimit -n)"
} | tee "$out/meta.txt" >&2

args=(run "sides=$sides" "file=$ROOT/bench/load/scenarios.txt" "tier=$tier" "rounds=$rounds"
      "out=$out" "tmp=$out/srv" "self=$head_bin/load")
[ -n "$only" ] && args+=("only=$only")
[ -n "$soak" ] && args+=("soak_min=$soak")
# shellcheck disable=SC2206
[ -n "${LOAD_ARGS:-}" ] && args+=($LOAD_ARGS)
set +e
"$head_bin/load" "${args[@]}"
rc=$?
set -e
rm -rf "$out/srv"
echo "results: $out/results.md $out/results.json" >&2
exit $rc
