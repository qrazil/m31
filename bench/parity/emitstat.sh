#!/usr/bin/env bash
# Static census of the C that m31c emits for one program, per function.
#
#   bench/parity/emitstat.sh <main.m31> [--c twin.c] [--tsv]
#
# For every function the emitted C defines it reports:
#   - call sites (textual, in the emitted C) of rt_stack_check, rc_inc,
#     rc_dec, rt_alloc, rt_index*, rt_check_mutable, rt_str_*, every fn_*
#     call, and fn_ext (calls to fn_* functions with external linkage)
#   - linkage: static or extern
#   - after $CC $PARITY_CFLAGS -c: instructions and call instructions from
#     objdump -d, with gcc's clones (.part.N, .isra.N, .constprop.N, .cold)
#     folded into their function; 0 0 means gcc inlined it away
# then a summary of gcc's -fopt-info-inline-missed reasons and the total
# .text size (.text + .text.*) of the program object against the C twin's.
# The C twin is --c, else main.c or <name>.c next to the source; without one
# the comparison is skipped.
#
# --tsv prints only tab-separated (function, symbol, count) rows:
#   <fn>          <symbol>        <count>   call sites of <symbol> in <fn>
#   <fn>          @static         0|1       linkage
#   <fn>          @insns|@calls   <n>       objdump counts
#   @total        <symbol>        <n>       sum over functions
#   @inline-missed <reason>       <n>       -fopt-info-inline-missed summary
#   @text         m31|c           <bytes>   object .text size
#
# Not heavy (one -O2 compile of one file, plus the twin); uses TMPDIR.
# M31C picks the compiler (default target/release/m31c, else target/debug).
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
. "$ROOT/config.sh"

usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; }

src="" twin="" tsv=0
while [ $# -gt 0 ]; do
    case $1 in
        --tsv) tsv=1; shift ;;
        --c) twin=${2:?--c needs a file}; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        -*) echo "emitstat.sh: unknown option $1" >&2; usage >&2; exit 2 ;;
        *) [ -z "$src" ] || { usage >&2; exit 2; }; src=$1; shift ;;
    esac
done
[ -n "$src" ] && [ -f "$src" ] || { usage >&2; exit 2; }
if [ -z "$twin" ]; then
    base=${src%.*}
    for c in "$(dirname "$src")/main.c" "$base.c"; do
        [ -f "$c" ] && { twin=$c; break; }
    done
fi

CC=${CC:-cc}
CFLAGS=${PARITY_CFLAGS:--O2 -ffp-contract=off}
M31C=${M31C:-}
if [ -z "$M31C" ]; then
    for c in "target/release/$LANG_BIN" "target/debug/$LANG_BIN"; do
        [ -x "$ROOT/$c" ] && { M31C=$ROOT/$c; break; }
    done
fi
[ -x "${M31C:-}" ] || { echo "emitstat.sh: no $LANG_BIN; run ./dev build" >&2; exit 2; }

tmp=$(mktemp -d "${TMPDIR:-/tmp}/emitstat.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

"$M31C" -emit-c "$src" --out "$tmp/out.c"
# shellcheck disable=SC2086
$CC $CFLAGS -pthread -I "$ROOT/runtime" -c "$tmp/out.c" -o "$tmp/out.o" \
    -fopt-info-inline-missed="$tmp/inline.txt"
textsize() { size -A "$1" | awk '$1 ~ /^\.text/ { s += $2 } END { print s + 0 }'; }
m31_text=$(textsize "$tmp/out.o")
c_text=""
if [ -n "$twin" ]; then
    # shellcheck disable=SC2086
    $CC $CFLAGS -pthread -c "$twin" -o "$tmp/c.o"
    c_text=$(textsize "$tmp/c.o")
fi

# objdump: per function (clones folded), "fn insns calls".
objdump -d --no-show-raw-insn "$tmp/out.o" | awk '
    /^[0-9a-f]+ <[^>]+>:$/ { f = $2; gsub(/[<>:]/, "", f); sub(/\..*/, "", f); next }
    f != "" && /^ +[0-9a-f]+:\t/ { ins[f]++; if ($0 ~ /\tcall/) cl[f]++ }
    END { for (f in ins) print f, ins[f], cl[f] + 0 }' > "$tmp/objdump.txt"

# Inline-missed reasons, normalised: node ids and numbers become N, and a
# "not inlinable: A -> B, why" line is keyed by its callee B.
sed -E 's/^.*missed: +//' "$tmp/inline.txt" | awk '
    /^not inlinable: / {
        m = $0; sub(/^not inlinable: [^ ]+ -> /, "", m)
        callee = m; sub(/\/.*/, "", callee)
        why = m; sub(/^[^,]*, /, "", why)
        print "not inlinable -> " callee ": " why; next }
    { m = $0; gsub(/[^ ]+\/[0-9]+->[^ ]+\/[0-9]+/, "A->B", m); gsub(/[0-9]+/, "N", m); print m }' |
    sort | uniq -c | sort -rn | awk '{ n = $1; sub(/^ *[0-9]+ /, ""); gsub(/\t/, " "); print $0 "\t" n }' \
    > "$tmp/inline-sum.txt"

# Census of the emitted C. A definition starts at column 0 with "...name(...) {"
# and ends at the next "}" at column 0.
awk -v objdump="$tmp/objdump.txt" -v inl="$tmp/inline-sum.txt" \
    -v mtext="$m31_text" -v ctext="$c_text" -v tsv="$tsv" '
BEGIN {
    split("5 6 6 6 8 7 6 5 6", wid, " ")
    nsym = split("rt_stack_check rc_inc rc_dec rt_alloc rt_index* rt_check_mutable rt_str_* fn_* fn_ext", syms, " ")
    while ((getline l < objdump) > 0) { split(l, a, " "); ins[a[1]] = a[2]; cl[a[1]] = a[3] }
}
function count(line, re,    n) { n = 0; while (match(line, re)) { n++; line = substr(line, RSTART + RLENGTH) } return n }
cur == "" && /^[A-Za-z_][^;=]*\(.*\) *\{$/ && $0 !~ /^(typedef|struct|union|enum) / {
    h = $0; sub(/\(.*/, "", h); n = split(h, w, /[ *]+/); cur = w[n]
    order[++nf] = cur; static[cur] = ($0 ~ /^static /)
    next
}
cur != "" && /^}/ { cur = ""; next }
cur != "" {
    l = $0; sub(/\/\*.*\*\//, "", l)
    c["rt_stack_check", cur] += count(l, "(^|[^A-Za-z0-9_])rt_stack_check(_frame)?\\(")
    c["rc_inc", cur]         += count(l, "(^|[^A-Za-z0-9_])rc_inc\\(")
    c["rc_dec", cur]         += count(l, "(^|[^A-Za-z0-9_])rc_dec\\(")
    c["rt_alloc", cur]       += count(l, "(^|[^A-Za-z0-9_])rt_alloc\\(")
    c["rt_index*", cur]      += count(l, "(^|[^A-Za-z0-9_])rt_(index|arr|lst)_[A-Za-z0-9_]*\\(")
    c["rt_check_mutable", cur] += count(l, "(^|[^A-Za-z0-9_])rt_check_mutable\\(")
    c["rt_str_*", cur]       += count(l, "(^|[^A-Za-z0-9_])rt_str_[A-Za-z0-9_]*\\(")
    while (match(l, /(^|[^A-Za-z0-9_])fn_[A-Za-z0-9_]*\(/)) {
        callee = substr(l, RSTART, RLENGTH - 1); sub(/^[^f]*/, "", callee)
        calls[cur, ++ncall[cur]] = callee
        l = substr(l, RSTART + RLENGTH)
    }
}
END {
    # fn_* and fn_ext need every definition seen first (forward calls).
    for (i = 1; i <= nf; i++) {
        f = order[i]
        for (k = 1; k <= ncall[f]; k++) {
            c["fn_*", f]++
            if (!static[calls[f, k]]) c["fn_ext", f]++
        }
    }
    if (tsv) {
        for (i = 1; i <= nf; i++) {
            f = order[i]
            for (s = 1; s <= nsym; s++) { v = c[syms[s], f] + 0; tot[syms[s]] += v; printf "%s\t%s\t%d\n", f, syms[s], v }
            printf "%s\t@static\t%d\n%s\t@insns\t%d\n%s\t@calls\t%d\n", f, static[f], f, ins[f] + 0, f, cl[f] + 0
            tins += ins[f]; tcl += cl[f]
        }
        for (s = 1; s <= nsym; s++) printf "@total\t%s\t%d\n", syms[s], tot[syms[s]]
        printf "@total\t@insns\t%d\n@total\t@calls\t%d\n", tins, tcl
        while ((getline l < inl) > 0) { split(l, a, "\t"); printf "@inline-missed\t%s\t%d\n", a[1], a[2] }
        printf "@text\tm31\t%d\n", mtext
        if (ctext != "") printf "@text\tc\t%d\n", ctext
        exit
    }
    printf "%-34s %-6s %5s %6s %6s %6s %8s %7s %6s %5s %6s %6s %6s\n", "function", "link", "stack", "rc_inc", "rc_dec", "alloc", "index*", "mutable", "str_*", "fn_*", "fn_ext", "insns", "calls"
    for (i = 1; i <= nf; i++) {
        f = order[i]
        printf "%-34s %-6s", f, static[f] ? "static" : "extern"
        for (s = 1; s <= nsym; s++) { v = c[syms[s], f] + 0; tot[syms[s]] += v; printf " %" wid[s] "d", v }
        printf " %6d %6d\n", ins[f] + 0, cl[f] + 0
        tins += ins[f]; tcl += cl[f]
    }
    printf "%-34s %-6s", "TOTAL (" nf " functions)", ""
    for (s = 1; s <= nsym; s++) printf " %" wid[s] "d", tot[syms[s]]
    printf " %6d %6d\n", tins, tcl
    print ""
    print "inline-missed reasons (gcc -fopt-info-inline-missed, count):"
    while ((getline l < inl) > 0) { split(l, a, "\t"); printf "  %5d  %s\n", a[2], a[1] }
    print ""
    if (ctext != "") printf ".text bytes: m31 %d, C twin %d (%.2fx)\n", mtext, ctext, (ctext > 0 ? mtext / ctext : 0)
    else printf ".text bytes: m31 %d (no C twin found)\n", mtext
}' "$tmp/out.c"
