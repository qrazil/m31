#!/usr/bin/env bash
# bench/ab/ab.sh OUTDIR A_ROOT B_ROOT RUNS [PROGRAM...]: program-wide A/B.
#
# Each program is built twice, by each root's release m31c and runtime, the
# way that root's build.sh builds a program (cc -O2 -ffp-contract=off plus the root's
# code-placement flags from its runtime/arch.sh; none for a root older than
# rt_place_cflags). The two outputs must match (scan prints a timing, so it
# is not compared). Then RUNS interleaved timed runs on core $AB_CORE
# (default 2), and one markdown row per program: medians, mins and B/A.
#
# A root is a checkout, or a stage root holding just runtime/ and
# target/release/m31c. XCFLAGS adds cc flags to both sides, one word each.
# Run it idle and through heavy (TOOLS.md, ./dev ab).
set -euo pipefail
[ $# -ge 4 ] || { echo "usage: $0 OUTDIR A_ROOT B_ROOT RUNS [PROGRAM...]" >&2; exit 2; }
OUT=$1; A=$(cd "$2" && pwd); B=$(cd "$3" && pwd); RUNS=$4; shift 4
ONLY="${*:-}"
M=$(cd "$(dirname "$0")/../.." && pwd)
CORE=${AB_CORE:-2}
mkdir -p "$OUT"
PROGS=(
  "trees|$M/bench/trees/trees.m31|"
  "valenum-result|$M/bench/valenum/result.m31|"
  "valenum-option|$M/bench/valenum/option.m31|"
  "zlib|$M/bench/ab/zbench.m31|"
  "sha1|$M/bench/crypto/bench.m31|sha1 1048576 40"
  "sha256|$M/bench/crypto/bench.m31|sha256 1048576 20"
  "scan|$M/bench/ab/scan.m31|"
)
build() { # build ROOT NAME SRC SIDE
  local r=$1 n=$2 s=$3 side=$4
  "$r/target/release/m31c" -emit-c "$s" --out "$OUT/$n.$side.c"
  (
    cd "$r"
    RT_PLACE_CFLAGS=
    . runtime/arch.sh
    # shellcheck disable=SC2086 # flag lists, one word each
    gcc -O2 -ffp-contract=off $RT_PLACE_CFLAGS ${XCFLAGS:-} -pthread -I runtime -o "$OUT/$n.$side" "$OUT/$n.$side.c" \
      runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM"
  )
}
t() {
  local s e
  s=$(date +%s.%N); taskset -c "$CORE" "$@" >/dev/null; e=$(date +%s.%N)
  echo "$e - $s" | bc
}
printf "| program | A median s (min) | B median s (min) | B/A median | B/A min |\n|---|---:|---:|---:|---:|\n"
for p in "${PROGS[@]}"; do
  IFS='|' read -r n s a <<<"$p"
  if [ -n "$ONLY" ] && [[ " $ONLY " != *" $n "* ]]; then continue; fi
  build "$A" "$n" "$s" A; build "$B" "$n" "$s" B
  # shellcheck disable=SC2086 # program arguments, one word each
  if [ "$n" != scan ] && ! cmp -s <("$OUT/$n.A" $a | grep -v RESULT) <("$OUT/$n.B" $a | grep -v RESULT); then
    echo "OUTPUT DIFFERS: $n" >&2; exit 1
  fi
  ta=(); tb=()
  for _ in $(seq "$RUNS"); do
    # shellcheck disable=SC2086
    ta+=("$(t "$OUT/$n.A" $a)"); tb+=("$(t "$OUT/$n.B" $a)")
  done
  if [ "$n" = scan ]; then
    # The program times itself: ps/byte, best of 9, printed per run.
    sa=(); sb=()
    for _ in $(seq "$RUNS"); do
      sa+=("$(taskset -c "$CORE" "$OUT/$n.A")"); sb+=("$(taskset -c "$CORE" "$OUT/$n.B")")
    done
    python3 -I -c '
import sys, statistics as st
a=[int(x) for x in sys.argv[1].split()]; b=[int(x) for x in sys.argv[2].split()]
print("scan ns/byte: A median %.3f (min %.3f), B median %.3f (min %.3f)" % (st.median(a)/1000, min(a)/1000, st.median(b)/1000, min(b)/1000))
' "${sa[*]}" "${sb[*]}" >&2
  fi
  python3 -I -c '
import sys, statistics as st
a=[float(x) for x in sys.argv[2].split()]; b=[float(x) for x in sys.argv[3].split()]
ma, mb = st.median(a), st.median(b)
print("| %s | %.3f (%.3f) | %.3f (%.3f) | %.3f | %.3f |" % (sys.argv[1], ma, min(a), mb, min(b), mb/ma, min(b)/min(a)))
' "$n" "${ta[*]}" "${tb[*]}"
done
