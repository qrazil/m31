#!/usr/bin/env bash
# Channels are freed (reference §8.2): a million of them made, used and
# dropped -- half with a value still queued -- and 200 000 requests answered
# by a worker thread through a fresh reply channel each, in flat memory.
#
# tests/chan/t_chan_churn.m31 prints its answers, which are checked against
# the sums computed here, and its resident memory after a warm-up and at the
# end. Measured 2026-12-06 on x86-64 Linux: 5892 KiB before and after; with
# the immortal channels this replaced, 12 836 KiB grew to 242 852 KiB.
#
# It runs with the default scheduler queue (no LANG_GLOBAL_QUEUE_CAP): the
# run queue's ring grows only as deep as the queue gets, so it must not show
# up as growth either. A ring allocated at its full 1 Mi slots (8 MiB) used
# to become resident as it turned the first time: 5804 KiB grew to 7980 KiB.
#
# Then the same program under AddressSanitizer and UndefinedBehaviorSanitizer
# when clang can link one, so a channel freed while a waiter or a queued
# value still needs it is a reported use-after-free rather than a quiet one.
#
#   bash tests/chan/test_chan_churn.sh
#
# Run from the repository root, with the compiler built (`cargo build`).
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

LANGC=./target/debug/m31c
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
unset LANG_GLOBAL_QUEUE_CAP
# Allowed growth between the two readings. Freed channels give 0; a kept
# one costs about 230 bytes, so a leak of even 1% of them is over this.
LIMIT_KIB=1024

"$LANGC" -fmt --check tests/chan/t_chan_churn.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/chan/t_chan_churn.m31 --out "$WORK/c.c" || exit 1
cc -O2 -I runtime -pthread -o "$WORK/c" "$WORK/c.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1

# The same sums the program makes, worked out independently.
expected=$(python3 -I -c '
size = sum(len("v%d" % i) for i in range(0, 1000000, 2))
warm = sum(len("v%d" % i) for i in range(0, 20000, 2)) + sum(range(1, 20001))
print("warm %d\nchurned %d\nanswered %d" % (warm, size, sum(range(1, 200001))))')

check() {
    local label=$1 out=$2
    if [ "$(head -3 <<<"$out")" != "$expected" ]; then
        echo "FAILED ($label): wrong answers"
        diff <(head -3 <<<"$out") <(echo "$expected")
        return 1
    fi
}

out=$("$WORK/c") || { echo "FAILED: the program did not finish"; echo "$out"; exit 1; }
check "-O2" "$out" || exit 1
before=$(sed -n 's/^rss_before_kib //p' <<<"$out")
after=$(sed -n 's/^rss_after_kib //p' <<<"$out")
if [ "$before" = -1 ] || [ "$after" = -1 ]; then
    echo "resident memory not measured (no /proc)"
else
    echo "resident memory: $before KiB before, $after KiB after"
    if [ $((after - before)) -gt "$LIMIT_KIB" ]; then
        echo "FAILED: resident memory grew by $((after - before)) KiB (limit $LIMIT_KIB)"
        exit 1
    fi
fi

SAN="-fsanitize=address,undefined -fno-sanitize-recover=all -fno-omit-frame-pointer"
echo 'int main(void){return 0;}' >"$WORK/probe.c"
if ! clang $SAN "$WORK/probe.c" -o "$WORK/probe" 2>/dev/null; then
    echo "sanitizers skipped: clang cannot link a sanitized program here"
    exit 0
fi
clang -O1 $SAN -DRC_DEBUG -I runtime -pthread -o "$WORK/s" "$WORK/c.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1
# LeakSanitizer is not there on macOS, where asking for it aborts the
# program; __rc_live below still counts what is left.
leaks=1
[ "$(uname -s)" = Darwin ] && leaks=0
out=$(ASAN_OPTIONS=detect_leaks=$leaks "$WORK/s" 2>&1) || {
    echo "FAILED: the sanitized build"
    echo "$out" | head -40
    exit 1
}
check "ASan+UBSan" "$out" || exit 1
if ! grep -q '^__rc_live=0$' <<<"$out"; then
    echo "FAILED: objects left at exit: $(grep '^__rc_live=' <<<"$out")"
    exit 1
fi
echo "ASan+UBSan: clean, __rc_live=0"
