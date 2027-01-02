#!/usr/bin/env bash
# Per-call microbenchmarks: bench/parity/mathcall/, bench/parity/textcall/,
# bench/parity/maploop/ (per entry of a loop over a map).
#
#   bench/parity/callbench.sh [-n N] [-c core] <dir> [label=m31c ...]
#
# <dir> holds main.m31, and optionally main.c (a C twin printing the same
# names). Both print one line per function: `<name> <ns per call> <checksum>`.
# Each label=m31c pair builds main.m31 with that compiler (the stdlib is
# embedded in m31c, so a saved binary is a saved stdlib); with none, the one
# label is m31=target/release/m31c. The runtime is this tree's, -O2
# -ffp-contract=off, as bench/parity/run.sh builds it.
#
# Every binary runs N times (default 5), rounds alternating the order,
# pinned to one core (default: the last). Printed: the load average before
# and after, then per function the minimum ns per call of each label, the
# ratio of each later label to the first (and to c when there is a C twin),
# and whether every label printed the same checksum (SAME or DIFF).
#
# Heavy: run it through ~/mine/ai-kit/toolkit/bin/heavy --mem 2G. Builds go
# to tmp/callbench/ (git-ignored).
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"
. ./config.sh
. ./runtime/arch.sh

rounds=5 core=$(( $(nproc) - 1 ))
while [ $# -gt 0 ]; do
    case $1 in
        -n) rounds=$2; shift 2 ;;
        -c) core=$2; shift 2 ;;
        -h|--help) sed -n '2,21p' "$0"; exit 0 ;;
        *) break ;;
    esac
done
dir=${1:?usage: callbench.sh [-n N] [-c core] <dir> [label=m31c ...]}
shift
dir=$(cd "$dir" && pwd)
[ -f "$dir/main.m31" ] || { echo "callbench.sh: no $dir/main.m31" >&2; exit 2; }
sides=("$@")
[ ${#sides[@]} -gt 0 ] || sides=("m31=$ROOT/target/release/$LANG_BIN")

CC=${CC:-cc}
CFLAGS="-O2 -ffp-contract=off"
build=${CALLBENCH_BUILD:-$ROOT/tmp/callbench}/$(basename "$dir")
rm -rf "$build"; mkdir -p "$build"

rtobjs=()
for src in runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM"; do
    o=$build/$(basename "${src%.*}").o
    # shellcheck disable=SC2086
    $CC $CFLAGS -pthread -I runtime -c "$src" -o "$o"
    rtobjs+=("$o")
done

labels=() bins=()
for side in "${sides[@]}"; do
    label=${side%%=*} m31c=${side#*=}
    [ -x "$m31c" ] || { echo "callbench.sh: $label: no compiler $m31c" >&2; exit 2; }
    "$m31c" -emit-c "$dir/main.m31" --out "$build/$label.c"
    # shellcheck disable=SC2086
    $CC $CFLAGS -pthread -I runtime -o "$build/$label.bin" "$build/$label.c" "${rtobjs[@]}" -lm
    labels+=("$label") bins+=("$build/$label.bin")
done
if [ -f "$dir/main.c" ]; then
    # shellcheck disable=SC2086
    $CC $CFLAGS -o "$build/c.bin" "$dir/main.c" -lm
    labels+=(c) bins+=("$build/c.bin")
fi

load() { cut -d' ' -f1 /proc/loadavg; }
echo "# callbench $(basename "$dir") at $(git rev-parse --short HEAD), $rounds rounds, core $core"
for i in "${!labels[@]}"; do
    case ${labels[$i]} in c) ;; *) echo "# ${labels[$i]}: ${sides[$i]#*=} ($(sha256sum "${sides[$i]#*=}" | cut -c1-12))" ;; esac
done
echo "# load before: $(load)"
for r in $(seq 1 "$rounds"); do
    order=("${!labels[@]}")
    if [ $((r % 2)) = 0 ]; then
        rev=(); for ((k=${#order[@]}-1; k>=0; k--)); do rev+=("${order[$k]}"); done; order=("${rev[@]}")
    fi
    for i in "${order[@]}"; do
        taskset -c "$core" "${bins[$i]}" | sed "s/^/${labels[$i]} /" >> "$build/runs.txt"
    done
done
echo "# load after: $(load)"

python3 - "$build/runs.txt" "${labels[@]}" <<'EOF'
import sys
path, labels = sys.argv[1], sys.argv[2:]
best, sums, names = {}, {}, []
for line in open(path):
    label, name, ns, total = line.split()
    if name not in names:
        names.append(name)
    key = (label, name)
    best[key] = min(best.get(key, float("inf")), float(ns))
    sums.setdefault(name, {}).setdefault(label, set()).add(total)
m31 = [l for l in labels if l != "c"]
head = ["function"] + [l + " ns" for l in labels]
head += [l + "/" + m31[0] for l in m31[1:]] + [l + "/c" for l in m31 if "c" in labels]
head += ["checksum"]
print("| " + " | ".join(head) + " |")
print("|" + "---|" * len(head))
for name in names:
    row = [name] + ["%.2f" % best[(l, name)] if (l, name) in best else "-" for l in labels]
    for l in m31[1:]:
        row.append("%.2fx" % (best[(l, name)] / best[(m31[0], name)]))
    for l in m31:
        if "c" in labels and ("c", name) in best:
            row.append("%.2fx" % (best[(l, name)] / best[("c", name)]))
        elif "c" in labels:
            row.append("-")
    seen = set()
    for l, values in sums[name].items():
        seen |= values
    row.append("SAME" if len(seen) == 1 else "DIFF")
    print("| " + " | ".join(row) + " |")
EOF
