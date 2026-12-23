#!/usr/bin/env bash
# `io.File.sync` and `fs.sync_directory` reach the kernel: tests/fs/t_sync.m31
# does an atomic replace (write a temporary, sync, close, rename, sync the
# directory) and the refusals, on both sys-layer backends (libc and raw
# system calls), under a system call tracer -- `strace -f -e
# trace=fsync,fdatasync` where it is installed, else gdb's `catch syscall`,
# which is the same ptrace stop. Passing needs the program's own checks and
# exactly three fsync(2) calls that returned 0: the temporary file, the
# directory, and a file opened for reading.
#
#   bash tests/fs/test_sync.sh
#
# The trace is skipped, and said so, when neither tracer is present or the
# machine is not x86-64 Linux (the gdb form reads x86-64 registers). The raw
# system call backend is Linux only, so elsewhere only libc runs.
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

LANGC=${LANGC:-./target/debug/m31c}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$LANGC" -fmt --check tests/fs/t_sync.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/fs/t_sync.m31 --out "$WORK/t.c" || exit 1

tracer=""
if command -v strace >/dev/null; then
    tracer=strace
elif command -v gdb >/dev/null && [ "$(uname -s)-$(uname -m)" = Linux-x86_64 ]; then
    tracer=gdb
fi

# The successful fsync/fdatasync calls the tracer saw, one line each.
traced() {
    local bin=$1 dir=$2
    case $tracer in
    strace)
        strace -f -e trace=fsync,fdatasync -o "$WORK/trace" "$bin" "$dir" >"$WORK/out" 2>&1
        echo $? >"$WORK/rc"
        grep -E 'f(data)?sync\(' "$WORK/trace" >"$WORK/calls"
        grep -E 'f(data)?sync\([0-9]+\) += 0$' "$WORK/trace" ;;
    gdb)
        cat >"$WORK/gdb.cmd" <<'GDB'
set pagination off
set print thread-events off
set print inferior-events off
catch syscall fsync fdatasync
commands
silent
printf "TRACE nr=%d fd=%d rax=%d\n", $orig_rax, $rdi, $rax
continue
end
run
GDB
        gdb -q -batch -x "$WORK/gdb.cmd" --args "$bin" "$dir" >"$WORK/gdbout" 2>&1
        grep -v '^TRACE' "$WORK/gdbout" | grep -E 'passed, |^FAIL' >"$WORK/out"
        grep -q '\[Inferior 1 (process [0-9]*) exited normally\]' "$WORK/gdbout"; echo $? >"$WORK/rc"
        # Each call stops twice: on entry (rax is -ENOSYS, -38) and on return.
        grep '^TRACE' "$WORK/gdbout" >"$WORK/calls"
        grep '^TRACE' "$WORK/gdbout" | grep -v 'rax=-38$' | grep 'rax=0$' ;;
    esac
}

backends=("")
[ "$(uname -s)" = Linux ] && backends+=(-DRT_SYS_RAW)

fail=0
for backend in "${backends[@]}"; do
    name=${backend:-libc}
    cc -O2 $backend -I runtime -pthread -o "$WORK/t" "$WORK/t.c" \
        runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1
    rm -rf "$WORK/d"; mkdir "$WORK/d"
    if [ -z "$tracer" ]; then
        "$WORK/t" "$WORK/d" >"$WORK/out" 2>&1 || { echo "FAILED ($name)"; cat "$WORK/out"; fail=1; }
        echo "$name: $(tail -1 "$WORK/out"); fsync not traced (no strace or gdb)"
        continue
    fi
    ok=$(traced "$WORK/t" "$WORK/d" | wc -l)
    rc=$(cat "$WORK/rc")
    if [ "$rc" != 0 ] || ! grep -q ' 0 failed$' "$WORK/out"; then
        echo "FAILED ($name): the program's own checks"; cat "$WORK/out"; fail=1
    elif [ "$ok" -ne 3 ]; then
        echo "FAILED ($name): $ok successful fsync calls traced, want 3"; cat "$WORK/calls"; fail=1
    else
        echo "$name: $(grep 'passed, ' "$WORK/out"); $tracer saw $ok successful fsync calls:"
        sed 's/^/    /' "$WORK/calls"
    fi
done
exit $fail
