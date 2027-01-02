#!/usr/bin/env bash
# Compare what m31c believes about stack frames with what gcc and clang do.
#
#   scripts/stack-usage.sh                    the whole corpus
#   scripts/stack-usage.sh [-v] <file.m31|modules case dir>...
#
# src/middle/probe.rs leaves the stack check out of a function when its frame
# and those of everything it calls fit in the guard zone below a green
# thread's stack. That rests on `frame_bound`, an estimate of something the C
# compiler decides. m31c writes its numbers in front of every function,
#
#     /* stack: own 312, tree 1480, asks - */
#
# and this script compiles the emitted C with -fstack-usage and compares:
#
#   -O0   every frame is at most `own`.
#   -O2   a frame also holds what was inlined into it. One that does not check
#         is at most `tree`, and so is one level of a recursion without checks
#         (src/middle/bounded.rs). One that checks is at most `own` or what the
#         guard zone has for it and the functions below it (OWN_FREE and
#         TREE_MAX in probe.rs, 16 KiB), since those may now be in its frame.
#
# It also holds the generated release functions (drop_T, destroy_T, free_T)
# to 256 bytes each at -O2: up to 16 levels of them run in the part of the
# guard zone that belongs to the runtime (runtime/rt.h, RT_FREE_DEPTH).
#
# Prints the function closest to its bound for each build; -v every function
# above 80 % of it. Exits 1 if any is above. Four C compilations for each
# program: the whole corpus is a job for CI (.github/workflows/ci.yml,
# `stack-usage`). Needs TMPDIR outside /tmp on the dev host, like one.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
. ./config.sh

export LANGC=${LANGC:-./target/debug/$LANG_BIN} M31C_FFITEST=1 VERBOSE=0
if [ "${1:-}" = -v ]; then VERBOSE=1; shift; fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
export WORK

programs=()
if [ $# -gt 0 ]; then
  for a in "$@"; do
    if [ -d "$a" ]; then a="${a%/}/main.$LANG_EXT"; fi
    [ -e "$a" ] || { echo "stack-usage.sh: no such program: $a" >&2; exit 2; }
    programs+=("$a")
  done
else
  for a in corpus/{core,twin,traps}/*."$LANG_EXT"; do programs+=("$a"); done
  for d in corpus/modules/*/; do
    [ -e "$d/main.err" ] || programs+=("${d%/}/main.$LANG_EXT")
  done
fi

# one <program>: a line "<build> <function> <bytes> <bound>" for every function
one() {
  local src=$1 name entry cc opt dir
  name=$(tr -c 'A-Za-z0-9\n' _ <<<"$src")
  dir="$WORK/$name"
  mkdir "$dir"
  if ! "$LANGC" -emit-c "$src" --out "$dir/p.c" 2>"$dir/diag"; then
    echo "ERROR $src does not compile: $(head -1 "$dir/diag")"
    return
  fi
  for entry in gcc:-O0 gcc:-O2 clang:-O0 clang:-O2; do
    cc=${entry%%:*} opt=${entry##*:}
    command -v "$cc" >/dev/null || continue
    if ! "$cc" "$opt" -ffp-contract=off -fstack-usage -I runtime -pthread \
         -c "$dir/p.c" -o "$dir/p.o" 2>"$dir/cc"; then
      echo "ERROR $src: $cc $opt: $(head -1 "$dir/cc")"
      continue
    fi
    awk -v build="$cc$opt" -v opt="$opt" -v src="$src" '
      # The bounds, from the emitted C. A large frame is under a name of its
      # own, declared and defined in the lines after the comment.
      FNR == NR {
        if ($1 == "/*" && $2 == "stack:") {
          own = $4 + 0; tree = $6; asks = $8; sub(",", "", tree)
          next
        }
        # A definition or declaration starts its line.
        if (own != "" && !/^[ \t]/ && match($0, /(frame_)?fn_[A-Za-z0-9_]+\(/)) {
          f = substr($0, RSTART, RLENGTH - 1)
          if (!(f in bound)) {
            most = own
            if (opt != "-O0") {
              if (asks == "-" && tree != "-") most = tree + 0
              else if (own < 16384) most = 16384
            }
            bound[f] = most
          }
        }
        next
      }
      {
        n = split($1, at, ":"); f = at[n]; sub(/\..*/, "", f)
        if (f in bound) print build, src, f, $2, bound[f]
        else if (opt != "-O0" && f ~ /^(drop|destroy|free)_T[0-9]+$/) print build, src, f, $2, 256
        else if (f ~ /^(frame_)?fn_/) print "ERROR " src ": no bound for " f
      }
    ' "$dir/p.c" FS='\t' "$dir"/*.su
    rm -f "$dir"/*.su
  done
  rm -rf "$dir"
}
export -f one

jobs=${JOBS:-$(nproc)}
printf '%s\0' "${programs[@]}" | xargs -0 -P "$jobs" -I{} bash -c 'one "$1" >"$WORK/out.$$"' _ {}
cat "$WORK"/out.* | awk -v verbose="$VERBOSE" -v programs="${#programs[@]}" '
  $1 == "ERROR" { print; bad++; next }
  {
    n[$1]++
    share = $4 / $5
    if (share > top[$1]) { top[$1] = share; line[$1] = $0 }
    if (share > 1) { print "ABOVE " $0; bad++ }
    else if (verbose && share > 0.8) print "close " $0
  }
  END {
    for (b in n) {
      printf "%-9s %7d functions, closest %3d%%: %s\n", b, n[b], 100 * top[b], line[b]
      all += n[b]
    }
    printf "── %d programs, %d frames, %d problems\n", programs, all, bad
    exit bad > 0 || all == 0
  }'
