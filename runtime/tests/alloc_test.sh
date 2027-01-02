#!/usr/bin/env bash
# The allocator (runtime/alloc.c, docs/allocator.md): the
# random test of alloc_test.c, on one thread and on eight.
#
#   bash runtime/tests/alloc_test.sh [STEPS]      default 1000000 a run
#
#   - own allocator, with its counts checked at the end: each compiler at -O2,
#     and clang with UBSan;
#     These builds also check that a spike of memory goes back to the system,
#     also while the thread stays busy in one page, and that a large block
#     grows without a copy (Linux); so does a compiled program, where the
#     scheduler's monitor does the reminding;
#   - M31_MEMORY_RETURN_MS: the build's value, the environment's over it, 0,
#     and what is refused, by the runtime and by m31c;
#   - own allocator under ASan: what it may not do to memory it does not own;
#   - own allocator under TSan: blocks freed on another thread;
#   - own allocator under ASan with emulated thread-locals: they are then in
#     allocated memory, which is freed before the allocator's own destructor
#     runs when a thread ends, as on macOS;
#   - glibc (-DRT_ALLOC_GLIBC=1), the switch;
#   - a build with ASan must take glibc by itself, or ASan would not see a
#     use after free: a program that does one has to be caught.
# The sanitizers are clang's; without them those builds are skipped.
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./config.sh
LANGC=${LANGC:-./target/debug/$LANG_BIN}

STEPS=${1:-1000000}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
fail=0
bad() { echo "FAILED [$1]: $2"; fail=1; }

fuzz() { # fuzz LABEL CC FLAGS...
    local label=$1 cc=$2 out
    shift 2
    if ! "$cc" -g -Wall -Wextra -Werror "$@" -pthread runtime/tests/alloc_test.c \
            -o "$WORK/t" 2>"$WORK/err"; then
        bad "$label" "does not build: $(head -3 "$WORK/err")"
        return
    fi
    for threads in 1 8; do
        if out=$("$WORK/t" $threads "$STEPS" 2>&1); then
            echo "$label: $out"
        else
            bad "$label" "$threads threads: $(head -20 <<<"$out")"
        fi
    done
}

for cc in gcc clang; do
    command -v "$cc" >/dev/null || continue
    fuzz "$cc" "$cc" -O2 -DRT_HEAPWATCH
    want() { # want VALUE OUTPUT: the time with M31_MEMORY_RETURN_MS=VALUE in a build with 250
        out=$(M31_MEMORY_RETURN_MS=$1 "$WORK/t" setting 250 2>&1)
        [ "$out" = "$2" ] || bad "$cc" "M31_MEMORY_RETURN_MS=$1: $out"
    }
    want "" "250 ms"
    want 0 "0 ms"
    want 3000 "3000 ms"
    for v in -1 1s 1.5 4294967296; do
        want "$v" "M31_MEMORY_RETURN_MS is \"$v\": it takes a number of milliseconds, 0 to 4294967295"
    done
    if [ "$(uname -s)" = Linux ]; then
        for t in "1000 spike 1" "1000 spike 8" "0 spike 8" "1000 busy 32" "1000 busy 1000" "1000 busy 32768" "0 busy 32" "1000 grow"; do
            # shellcheck disable=SC2086
            out=$(M31_MEMORY_RETURN_MS=${t%% *} "$WORK/t" ${t#* } 2>&1) || bad "$cc" "$t: $out"
            echo "$out" | tail -1 | sed "s/^/$cc: /"
        done
    fi
    fuzz "$cc, glibc" "$cc" -O2 -DRT_ALLOC_GLIBC=1
done

has() { # whether clang can link with -fsanitize=$1
    command -v clang >/dev/null && echo 'int main(void){return 0;}' >"$WORK/p.c" &&
        clang "-fsanitize=$1" "$WORK/p.c" -o "$WORK/p" 2>/dev/null
}
if has undefined; then
    fuzz "ubsan" clang -O1 -DRT_HEAPWATCH -fsanitize=undefined -fno-sanitize-recover=all
fi
if has thread; then
    fuzz "tsan" clang -O1 -DRT_HEAPWATCH -fsanitize=thread
fi
if has address; then
    fuzz "asan" clang -O1 -DRT_ALLOC_GLIBC=0 -fsanitize=address
    if clang -femulated-tls "$WORK/p.c" -o "$WORK/p" 2>/dev/null; then
        fuzz "asan, emulated thread-locals" clang -O1 -DRT_HEAPWATCH -DRT_ALLOC_GLIBC=0 \
            -fsanitize=address -femulated-tls
    fi
    cat >"$WORK/uaf.c" <<'C'
#include "alloc.c"
int main(void) {
    volatile char *p = rt_buf_alloc(24);
    rt_buf_free((void *)p, 24);
    return p[9];
}
C
    clang -O0 -fsanitize=address -I runtime -pthread -w "$WORK/uaf.c" -o "$WORK/uaf"
    "$WORK/uaf" >"$WORK/uaf.out" 2>&1
    grep -q "heap-use-after-free" "$WORK/uaf.out" \
        || bad "asan, default" "a use after free is not reported: $(head -3 "$WORK/uaf.out")"
else
    echo "skipped: no sanitizers here"
fi

echo 'print("ok");' >"$WORK/p.$LANG_EXT"
M31_MEMORY_RETURN_MS=250 "$LANGC" -emit-c "$WORK/p.$LANG_EXT" --out "$WORK/p.c"
grep -q 'rt_memory_return_default(250u);' "$WORK/p.c" || bad "build" "250 ms is not in the program"
"$LANGC" -emit-c "$WORK/p.$LANG_EXT" --out "$WORK/p.c"
! grep -q 'rt_memory_return_default' "$WORK/p.c" || bad "build" "a time nobody asked for is in the program"
if out=$(M31_MEMORY_RETURN_MS=-1 "$LANGC" -emit-c "$WORK/p.$LANG_EXT" --out "$WORK/p.c" 2>&1); then
    bad "build" "-1 is not refused"
fi
grep -q 'M31_MEMORY_RETURN_MS is "-1"' <<<"$out" || bad "build" "-1: $out"

if [ "$(uname -s)" = Linux ]; then
    . ./runtime/arch.sh
    cat >"$WORK/busy.$LANG_EXT" <<'M31'
import io;
import timer;
type Record { int id; int amount; }
int build(int many) {
    List<Record> records = [];
    for (int i in 0 .. many) { records.push(Record(i, i)); }
    return records.size();
}
int sum = build(2000000);
int start = timer.monotonic_ns();
while (timer.monotonic_ns() - start < 2_000_000_000) { sum = sum + build(100); }
match (io.read("/proc/self/statm")) {
    case Ok(str text): { print(text); }
    case Err(io.Error e): { print(e.to_str()); }
}
M31
    "$LANGC" -emit-c "$WORK/busy.$LANG_EXT" --out "$WORK/busy.c" &&
        gcc -O2 -w -pthread -I runtime -o "$WORK/busy" "$WORK/busy.c" runtime/rt.c runtime/scheduler.c \
            "$RT_REACTOR_C" "$RT_CTX_ASM" -lm
    pages=$("$WORK/busy" | awk '{ print $2; exit }')
    mb=$((${pages:-999999} * $(getconf PAGESIZE) / 1048576))
    echo "a busy program: $mb MB two seconds after 80"
    [ "$mb" -le 16 ] || bad "busy program" "$mb MB stayed"
fi

[ $fail -eq 0 ] && echo "allocator: all checks passed"
exit $fail
