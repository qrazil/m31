#!/usr/bin/env bash
# Every gate, in one place. Run after every commit.
#
# Modelled on Oro's gates, with the same rule: grep for FAILED, never for
# "ok". A gate that can only report success is not a gate.
#
#   ./gates.sh            run everything
#   ./gates.sh --quick    skip the corpus (compiler-only checks)
set -uo pipefail
cd "$(dirname "$0")"
. ./config.sh
. ./runtime/arch.sh
export RT_KERNELS

quick=0
[ "${1:-}" = "--quick" ] && quick=1

# A heap watch build keeps a ledger (docs/heap-watch-design.md) and leaves it
# behind when it traps or is killed -- which the trap corpus and the runtime
# tests do on purpose, thousands of times. Here, not in /tmp.
HEAPWATCH_DIR=$(mktemp -d)
export M31_HEAPWATCH_DIR=$HEAPWATCH_DIR
trap 'rm -rf "$HEAPWATCH_DIR"' EXIT

# For a machine that is lost in the middle of a run, as on GitHub, where the
# log so far is all there is: when a gate began, and with what memory.
at_start() {
    local free=
    [ -r /proc/meminfo ] && free=$(awk '/^MemAvailable/ { printf ", %d MB free", $2 / 1024 }' /proc/meminfo)
    printf '[%s%s] ' "$(date +%H:%M:%S)" "$free"
}

fail=0
run() {
    local name=$1
    shift
    at_start
    printf '%-28s' "$name"
    local out rc
    # Every gate has a hard time limit (GATE_LIMIT seconds, default 60 min --
    # the corpus gate takes 14 min on a macOS runner and over 25 on a loaded
    # Linux box). A gate's output is held until it ends, so without this a
    # hang is silent for as long as the CI job lets it run; macOS has no
    # timeout(1), hence runtime/tools/with_timeout.sh.
    out=$(bash runtime/tools/with_timeout.sh "${GATE_LIMIT:-3600}" "$@" 2>&1)
    rc=$?
    if [ $rc -eq 0 ]; then
        printf '\033[32mok\033[0m\n'
    else
        printf '\033[31mFAILED\033[0m\n'
        if [ $rc -eq 124 ]; then
            # Timed out: the stack sample is at the END, keep the tail too.
            echo "$out" | sed 's/^/    /' | head -25
            echo "    [...]"
            echo "$out" | sed 's/^/    /' | tail -60
        else
            echo "$out" | sed 's/^/    /' | head -25
            # A long gate's failure is rarely in its first 25 lines.
            echo "$out" | sed -n '26,$p' | grep -E 'FAIL|rror|mismatch|differ' | sed 's/^/    /' | head -25
        fi
        fail=$((fail + 1))
    fi
}

# A gate known to fail until a planned change lands. Prints XFAIL while it
# fails (not counted, never the word the rule above greps for) and XPASS once
# it passes: then turn it into a `run` line so it can never regress.
xfail() {
    local name=$1
    shift
    printf '%-28s' "$name"
    if bash runtime/tools/with_timeout.sh "${GATE_LIMIT:-3600}" "$@" >/dev/null 2>&1; then
        printf '\033[33mXPASS\033[0m (make it a hard gate)\n'
    else
        printf '\033[33mXFAIL\033[0m\n'
    fi
}

run "cargo build"              cargo build
run "cargo test"               cargo test
run "cargo clippy -D warnings" cargo clippy --all-targets -- -D warnings
run "cargo fmt --check"        cargo fmt --check

# No dependencies. Not "few" -- none. Cargo.lock should name only this crate.
run "no dependencies" bash -c '
    n=$(grep -c "^name = " Cargo.lock 2>/dev/null || echo 0)
    if [ "$n" -ne 1 ]; then
        echo "Cargo.lock names $n packages; expected 1 (m31c alone)"
        grep "^name = " Cargo.lock
        exit 1
    fi'

# No unsafe, in the compiler or in the runtime we ship.
run "no unsafe" bash -c '
    if grep -rn "unsafe" src/ 2>/dev/null | grep -v "^src/tests/" | grep -q .; then
        echo "unsafe found in src/:"
        grep -rn "unsafe" src/
        exit 1
    fi'

# The runtime must stay a separate translation unit and must not be built with
# LTO -- docs/ir-v0.md §7.1. Either would reintroduce -Wfree-nonheap-object.
# The retain/release FAST PATH is inline in rt.h (the immortal test and the
# count update); everything that can free -- rc_dec_last and what it calls,
# rt_chan_release -- stays out of line in rt.c, so no translation unit that
# holds a static literal object ever sees a free() it could be passed to.
run "runtime stays separate TU" bash -c '
    # Only run.sh, and only real code: this check kept matching prose about
    # itself -- first this script own source, then run.sh comment explaining
    # why LTO is off. Strip comments before looking for the flag.
    if grep -vE "^[[:space:]]*#" scripts/run.sh | grep -qE -- "-flto" 2>/dev/null; then
        echo "LTO must not be enabled: it reintroduces -Wfree-nonheap-object"
        exit 1
    fi
    # Comments stripped first: rt.h explains in prose why free is not there.
    code=$(sed -e "s:/\*.*\*/::g" -e "/\/\*/,/\*\//d" runtime/rt.h)
    if printf "%s\n" "$code" | grep -qE "\b(free|realloc)[[:space:]]*\("; then
        echo "free must stay out of line: rt.h calls free/realloc"
        exit 1
    fi
    # The free path must stay in rt.c: rc_dec_last defined there, and
    # neither it nor rc_release given a body (or an inline) in rt.h.
    if ! grep -qE "^void rc_dec_last\(Obj \*o, const TypeInfo \*ty\) \{" runtime/rt.c; then
        echo "rc_dec_last (the release path) must be defined out of line in rt.c"
        exit 1
    fi
    if grep -nE "(inline[^;]*|^[a-z].*)\b(rc_dec_last|rc_release)\([^;]*\)[[:space:]]*\{" runtime/rt.h; then
        echo "the release path (rc_dec_last/rc_release) must stay out of line in rt.c, not in rt.h"
        exit 1
    fi
    # And the reason for the rule, checked directly: a translation unit with
    # a static literal object that retains and releases it through rt.h
    # compiles without a warning under both compilers.
    w=$(mktemp -d)
    trap "rm -rf $w" EXIT
    cat > "$w/lit.c" <<"PROBE"
#include "rt.h"
static Str lit = { RT_STATIC_HDR(0, &rt_str_type), 5, "hello" };
void probe_take(Obj *o);
void probe(void) {
    rc_inc(&lit.hdr);
    probe_take(&lit.hdr);
    rc_dec(&lit.hdr, &rt_str_type);
    rc_dec(&lit.hdr, &rt_str_type);
}
PROBE
    for cc in gcc clang; do
        command -v "$cc" >/dev/null || continue
        for opt in -O0 -O2 -O3; do
            for hw in "" -DRT_HEAPWATCH; do
                out=$("$cc" "$opt" $hw -Wall -Wextra -DRC_DEBUG -I runtime -c "$w/lit.c" -o /dev/null 2>&1)
                if [ -n "$out" ]; then echo "$cc $opt $hw (static literal through rt.h):"; echo "$out"; exit 1; fi
            done
        done
    done'

# Heap watch costs nothing in a build without it (docs/heap-watch-design.md,
# "Builds"): no symbol of it in the runtime, and no call to it in a program's
# code -- not even in one that uses lib/heapwatch.m31 -- once the C is
# compiled without -DRT_HEAPWATCH. With it, both are there.
run "heap watch only if asked" bash -c '
    w=$(mktemp -d)
    trap "rm -rf $w" EXIT
    for hw in "" -DRT_HEAPWATCH; do
        cc -O2 $hw -I runtime -c runtime/rt.c -o "$w/rt.o" || exit 1
        n=$(nm "$w/rt.o" | grep -cE " [A-Za-z] _?(rt_)?hw_" || true)
        if [ -z "$hw" ] && [ "$n" -ne 0 ]; then
            echo "heap watch symbols in a runtime built without it:"
            nm "$w/rt.o" | grep -E " [A-Za-z] _?(rt_)?hw_" | head
            exit 1
        fi
        if [ -n "$hw" ] && [ "$n" -eq 0 ]; then echo "no heap watch symbols with $hw"; exit 1; fi
        src=corpus/core/1401-heapwatch-epoch-ways-out.'"$LANG_EXT"'
        ./target/debug/'"$LANG_BIN"' -emit-c "$src" --out "$w/p.c" || exit 1
        n=$(cc -E -P $hw -I runtime "$w/p.c" | grep -cE "\b(rt_)?hw_|RT_HW_" || true)
        if [ -z "$hw" ] && [ "$n" -ne 0 ]; then
            echo "heap watch in a program built without it:"
            cc -E -P -I runtime "$w/p.c" | grep -nE "\b(rt_)?hw_|RT_HW_" | head
            exit 1
        fi
        if [ -n "$hw" ] && [ "$n" -eq 0 ]; then echo "no heap watch calls with $hw"; exit 1; fi
    done'

# Emitted C must compile warning-free under both compilers. run.sh enforces
# this per-program; this checks the runtime itself -- with each sys-layer
# backend (docs/sys-layer.md), since rt.c #includes exactly one of them and
# the other would otherwise go uncompiled. The raw backend only exists for
# Linux on the three architectures it has system call tables for.
run "runtime compiles clean" bash -c '
    backends=("")
    if [ "$(uname -s)" = Linux ]; then
        case $(uname -m) in x86_64|aarch64|riscv64) backends+=(-DRT_SYS_RAW) ;; esac
    fi
    for cc in gcc clang; do
        command -v "$cc" >/dev/null || continue
        for opt in -O0 -O2; do
            for b in "${backends[@]}"; do
                # With heap watch and without it (docs/heap-watch-design.md).
                for hw in "" -DRT_HEAPWATCH; do
                    out=$("$cc" "$opt" $b $hw -Wall -Wextra -DRC_DEBUG -I runtime -c runtime/rt.c -o /dev/null 2>&1)
                    if [ -n "$out" ]; then echo "$cc $opt $b $hw:"; echo "$out"; exit 1; fi
                done
            done
        done
    done'

# Every function in runtime/sys.h, against every backend this machine can
# build: libc and raw natively, raw with no C library linked at all, and raw
# for aarch64 and riscv64 under qemu-user when those tools are present. Both
# backends must return the same value -- the same -errno included -- for the
# same situation, which no corpus program asks directly.
run "sys layer, every backend" bash runtime/tests/sys_test.sh

# `prim "c"` (docs/ffi-decision.md): the test kernels' callee half on every
# architecture this machine can run (natively, and under qemu-user), the rule
# that every declared kernel exists in each architecture's assembly, and the
# absent-kernel path. The compiler's half is the corpus (ffi programs).
run "prim \"c\" kernels and symbols" bash runtime/tests/ffi_test.sh

# The crypto kernels (docs/CRYPTO-ACCEL.md) against independent oracles --
# `cryptography`/OpenSSL and hashlib -- called directly, and through the
# library with the kernels on, off and partly off. Skipped, and said so, when
# python3 or `cryptography` is missing.
run "crypto kernels vs OpenSSL" bash -c '
    if ! python3 -c "import cryptography" 2>/dev/null; then
        echo "skipped (no python3 cryptography)"; exit 0
    fi
    case $(uname -m) in
        x86_64|amd64) python3 runtime/tests/crypto_kernels_test.py x86_64 || exit 1 ;;
    esac
    bash tests/cryptodiff/test.sh || exit 1
    M31_CRYPTO_ACCEL=off bash tests/cryptodiff/test.sh || exit 1
    M31_CRYPTO_ACCEL=-aes,-chacha bash tests/cryptodiff/test.sh || exit 1'

# The `simd8x16` lowerings (docs/simd-decision.md): SSE2, NEON and the 64-bit
# words, each against the lane-at-a-time reference on random vectors, natively
# and under qemu-user. An architecture whose tools are missing is skipped, and
# said so.
run "simd equivalence" bash tests/simd/equiv.sh

# Phase 1 of docs/concurrency-decision.md: the x86-64 context switch, the
# slab stack allocator, the compiler-emitted probe (both sides: the runtime
# half here, and the exact text src/back/emit_c/mod.rs emits), and the per-thread
# state table. Every compiler/opt combo this file already uses elsewhere,
# plus one dedicated ASan+UBSan build -- see runtime/tests/greenthread_test.c's
# header for what is and is not reachable from a pure-C test at this phase.
run "green threads, Phase 1" bash runtime/tests/greenthread_test.sh
# The allocator (docs/allocator.md): random operations against a shadow
# table, on one thread and eight, under each sanitizer, and memory going back
# to the system after a spike.
run "allocator" bash runtime/tests/alloc_test.sh

# Phase 2 of docs/concurrency-decision.md: the scheduler itself (shared
# global queue with real backpressure, per-carrier local buffers with no
# stealing, self-service draw, the random-permutation wake mechanism), built
# standalone on Phase 1's primitives -- not wired to `spawn` yet, on
# purpose; see runtime/scheduler.h's header. Every compiler/opt combo this
# file already uses elsewhere, plus one dedicated ASan+UBSan build.
# ThreadSanitizer is NOT run here -- it cannot share a binary with ASan --
# see runtime/tests/scheduler_tsan.sh, run by hand, for that.
run "scheduler, Phase 2" bash runtime/tests/scheduler_test.sh

# Phase 3 of docs/concurrency-decision.md: epoll reactor, park/unpark (and
# the CAS state machine that closes the lost-wakeup race between a green
# thread's EAGAIN and its park call), and the blocking-FFI handoff
# (runtime/scheduler.c's additive Phase 3 surface, runtime/reactor.h) --
# built on the Phase 2 scheduler, standalone, same convention. Every
# compiler/opt combo this file already uses elsewhere, plus one dedicated
# ASan+UBSan build. ThreadSanitizer is NOT run here -- see
# runtime/tests/phase3_tsan.sh, run by hand, for that; it matters even more here
# than for Phase 2's own TSan gate (see that script's own header).
run "epoll/park-unpark/blocking-FFI, Phase 3" bash runtime/tests/phase3_test.sh

# A socket timeout parks only its green thread (docs/net-timeouts-decision.md).
# This re-creates the stall measured before that: 2 carriers, a 400 ms read
# timeout, 2 and then 16 silent clients, and one live connection that must
# not wait behind them. The reactor's own side of it (the deadline heap, the
# readiness-versus-deadline race, 1000 timers, leaks) is in the Phase 3 suite
# above.
run "socket timeouts do not stall carriers" bash runtime/tests/net_timeout_stall_test.sh

# The same idea for the programs that exercise it from m31: timer.sleep_ms
# with 1000 sleepers and a socket read timeout beside 150 silent connections,
# each on ONE and on TWO carriers, against the corpus's own expected output.
run "parked waits on 1 and 2 carriers" bash runtime/tests/parked_waits_carriers_test.sh
run "terminal reads park only the green thread" bash runtime/tests/term_wait_test.sh
# term.Reader.read_keys: the escape wait is separate from the timeout, over a
# pipe with delayed writes (lower bounds strict, upper bounds loose).
run "term read_keys escape wait" bash runtime/tests/term_keys_wait_test.sh
# Heap watch's ledger, read back by `m31c -heapwatch`: suspects on a short
# minute clock, exact and sampled, forever marks by type, site and object,
# the ledger after `kill -9`, a clean exit leaving nothing, trace, epoch
# close in each mode, and the count word's fields.
run "object header" bash runtime/tests/header_test.sh
run "heap watch" bash runtime/tests/heapwatch_test.sh

# Child processes (docs/proc-decision.md): lib/proc.m31 over the sys layer's
# pipes and the reactor, against Python's subprocess module and coreutils,
# on both sys-layer backends -- exit codes, signals, stderr apart, env/cwd,
# 200 MiB through `cat` in constant memory, 8 MiB of stdin beside draining,
# the 64 MiB cap, timeouts, EPIPE. And fs.realpath/readlink against Python's
# os.path.realpath on a tree of links, with the monotonic clock.
run "child processes vs python3 subprocess" bash tests/proc/test_proc.sh
run "realpath, readlink, monotonic clock" bash tests/fs/test_realpath.sh
# A server's request and response bodies streamed (lib/net/http.m31's
# read_request_stream / start_response): 48 MiB echoed through a live socket
# in constant memory, checked byte for byte by Python.
run "http server streaming" bash tests/http/test_server_stream.sh
# lib/compress/zlib.m31 and lib/hash/crc32.m31 against Python's zlib: stored,
# fixed and dynamic blocks, raw and zlib streams, the output limit, the
# refusals, and both check values on every output.
run "inflate and crc32 vs python3 zlib" bash -c 'bash tests/compress/test_zlib.sh && bash tests/hash/test_crc32.sh'
# lib/compress/zlib.m31's deflate and lib/image/png.m31 read back by Python:
# every compressed input inflates to itself (zlib and raw), sizes within 10%
# of zlib level 6; every PNG's CRCs, IHDR and unfiltered pixels exact.
run "deflate and png vs python3" bash -c 'bash tests/compress/test_deflate.sh && bash tests/image/test_png.sh'
# io.File.sync and fs.sync_directory, counted from outside by a syscall
# tracer (strace, else gdb) on both sys-layer backends.
run "fsync reaches the kernel" bash tests/fs/test_sync.sh
# lib/net/httpfile.m31: Range, If-Range, and serve_file's responses read
# back through http.read_response.
run "http byte ranges and serve_file" bash tests/http/test_range.sh
# Channels are freed with their last reference (reference §8.2): a million
# made and dropped, and per-request reply channels across threads, in flat
# resident memory, then under ASan+UBSan.
run "channels are freed" bash tests/chan/test_chan_churn.sh
# OrderedMap does what Python's dict does, order included.
run "ordered map vs python3 dict" bash tests/ordered_map/test_dict.sh
# lib/sortedmap.m31 does what a sorted list does, and keeps its tree's rules.
run "sorted map vs python3 bisect" bash tests/sortedmap/test_bisect.sh
# lib/encoding/json.m31 against the vendored JSONTestSuite (test_parsing):
# every y_ accepted, every n_ rejected, i_ verdicts as pinned in
# tests/json/expected_i.txt, nothing crashing or past 2 s.
run "json conformance" bash tests/json/suite.sh
# encoding.json is pure m31 (docs/simd-decision.md): no C helper for it in
# the runtime, the library or the compiler.
run "no C json helpers" bash -c '
    ! grep -rnE "rt_json_|__json_join|__json_record" runtime lib src'

# The formatter must not change what a program means, and must reach a fixed
# point. Both are checked against every corpus program rather than asserted:
# a formatter that quietly alters a program is worse than no formatter.
# Two checks, because neither alone is enough.
#
# The emitted C is compared with its lines SORTED, not byte-for-byte. The
# formatter deliberately reorders top-level items -- it groups methods under
# their type and hoists functions above the statements that make up the
# program -- so the definitions come out in a different order while every
# definition is identical. Sorting ignores exactly that and nothing else: a
# renamed value, a dropped field or a changed type still shows up.
#
# Order-insensitivity is a real loss, so the second check buys it back where
# it can: a core program is compiled and RUN after formatting and its output
# compared to the .out the corpus already expects. That is the property the
# byte-compare was standing in for, checked directly.
run "formatter preserves meaning" bash -c '
    bad=0
    wt="$PWD/runtime/tools/with_timeout.sh"
    for f in corpus/*/*.'"$LANG_EXT"' corpus/modules/*/*.'"$LANG_EXT"' examples/*.'"$LANG_EXT"'; do
        [ -e "$f" ] || continue
        # Same convention as run.sh'"'"'s own run_one(): a test whose
        # `.skip-platform` sidecar names a different `uname -s` tests a
        # platform-specific technique with no portable equivalent, not
        # something this gate (the one that actually RUNS the compiled
        # program, unlike the idempotence/reproducibility gates around it)
        # should fail elsewhere just for lacking it.
        skip_file="${f%.'"$LANG_EXT"'}.skip-platform"
        if [ -e "$skip_file" ] && [ "$(uname -s)" != "$(cat "$skip_file")" ]; then
            continue
        fi
        # `.needs-kernels`: a test of the assembly kernels, which a build
        # without them (macOS by default, runtime/arch.sh) cannot run.
        if [ -e "${f%.'"$LANG_EXT"'}.needs-kernels" ] && [ "$RT_KERNELS" != 1 ]; then
            continue
        fi
        w=$(mktemp -d)
        # The whole directory, not just this file: a module that imports
        # another cannot be compiled without its siblings, and the module
        # name comes from the basename so it has to keep its own. For a
        # `corpus/modules` case, recursively, because a program may import
        # from a subdirectory
        # (`import ui.panel;`, docs/project-layout-decision.md) and a remote
        # import needs its `deps` manifest, `deps.lock` and whatever fixture
        # repository a corpus test commits beside it. `.m31-deps/` is left
        # out on purpose: it is the derived cache, and refetching it from the
        # copied fixture -- locally, no network -- is itself part of what this
        # gate is proving still works once formatting has moved things around.
        # `cp -R dir/. dest` rather than `cp -r dir dest/`: BSD cp (macOS) and
        # GNU cp (Linux) disagree about a trailing slash on a directory
        # source, and this form means the same on both.
        case "$f" in
            corpus/modules/*)
                cp -R "$(dirname "$f")/." "$w/" 2>/dev/null
                rm -rf "$w/.m31-deps" ;;
            *)
                cp "$(dirname "$f")"/*.'"$LANG_EXT"' "$w/" 2>/dev/null ;;
        esac
        b=$(basename "$f")
        # Both compiles target the COPY ("$w/$b"), not "$f", even though
        # formatting has not happened yet for the first one -- a remote
        # import (deps.rs) resolves relative to the entry file'"'"'s own
        # directory, so compiling "$f" first and "$w/$b" second would give
        # the two calls two DIFFERENT resolution contexts (the real corpus
        # directory, then the scratch one), not a true before/after of the
        # same file. Found for real: that asymmetry let the first compile
        # silently succeed against the original fixture while the second,
        # scratch-only compile depended on the copy of it actually working,
        # which is exactly where a macOS-only `cp -r` difference surfaced.
        if ./target/debug/'"$LANG_BIN"' -emit-c "$w/$b" --out "$w/a.c" 2>/dev/null; then
            ./target/debug/'"$LANG_BIN"' -fmt "$w/$b" 2>/dev/null
            if ! ./target/debug/'"$LANG_BIN"' -emit-c "$w/$b" --out "$w/b.c" 2>"$w/b.diag"; then
                # Surfaced rather than discarded: a remote import (deps.rs)
                # re-resolves on this second compile, over the same scratch
                # copy the first compile already cloned into -- if that ever
                # fails only here, the cause is in that second resolution,
                # not in formatting, and silently losing this message is
                # exactly what made a real macOS-only failure here
                # undiagnosable from the CI log alone.
                echo "second compile (after formatting) failed: $f"
                cat "$w/b.diag"
                bad=1
            fi
            # String literals are numbered in the order they are first met,
            # and the formatter reorders top-level items -- so the same
            # program can emit the same literals under different numbers.
            # Blank the number before comparing; which literal each USE
            # refers to is then checked by actually running the program
            # below.
            # No \b here: it is a GNU extension to sed'"'"'s -E (ERE) mode,
            # silently unsupported by macOS/BSD sed -- the substitution
            # just never matches there, found for real when a macOS CI run
            # printed raw, un-normalized str0/str3 numbers in this check'"'"'s
            # own diff output instead of the strN this was meant to blank
            # them to. str[0-9]+ alone is precise enough here: every name
            # this matches is this compiler'"'"'s own synthetic strN literal
            # variable, never a substring of some other identifier.
            # Heap watch numbers allocation sites by source line, and the
            # formatter moves lines -- and can join two into one -- so the
            # line table and the per-site records (every line marked
            # /*hwsite*/) are left out, and the site numbers in `_s<N>`
            # names and rt_hw_at calls blanked; which line each site is
            # counted against is heap watch'"'"'s own test.
            norm() { sed -E -e "/hwsite/d" -e "s/str[0-9]+/strN/g" -e "s/_s[0-9]+/_sN/g" \
                -e "s/rt_hw_at\([0-9]+\)/rt_hw_at(N)/" "$1" | sort; }
            if ! diff -q <(norm "$w/a.c") <(norm "$w/b.c") >/dev/null 2>&1; then
                echo "formatting changed the emitted C: $f"
                diff <(norm "$w/a.c") <(norm "$w/b.c") | head -6
                bad=1
            fi
            # Behaviour, not just text -- but only where an expectation exists.
            exp="${f%.'"$LANG_EXT"'}.out"
            if [ -e "$exp" ]; then
                if gcc -O0 -I runtime "$w/b.c" \
                       runtime/rt.c runtime/scheduler.c '"$RT_REACTOR_C"' '"$RT_CTX_ASM"' \
                       -lpthread -o "$w/b" 2>/dev/null; then
                    in="$PWD/${f%.'"$LANG_EXT"'}.in"
                    [ -e "$in" ] || in=/dev/null
                    # The same command line run.sh gives it, from `.args`.
                    # Not `mapfile`: see run.sh'"'"'s own matching comment --
                    # macOS /bin/bash does not have it, found for real as
                    # "mapfile: command not found" right here.
                    argv=()
                    if [ -e "${f%.'"$LANG_EXT"'}.args" ]; then
                        while IFS= LC_ALL=C read -r line || [ -n "$line" ]; do
                            argv+=("$line")
                        done <"${f%.'"$LANG_EXT"'}.args"
                    fi
                    # And the same fixture, from `.setup`, built in a fresh
                    # directory the program then runs in -- see run.sh.
                    rd=$PWD
                    setup="${f%.'"$LANG_EXT"'}.setup"
                    if [ -e "$setup" ]; then
                        rd="$w/run"
                        mkdir "$rd"
                        (cd "$rd" && bash "$OLDPWD/$setup") >/dev/null 2>&1
                    fi
                    # Run ONCE, under a hard time limit (macOS has no
                    # timeout(1)): a program that hangs here fails this gate,
                    # naming the program, instead of stalling every later
                    # gate for as long as the CI job lets it.
                    (cd "$rd" && bash "$wt" 120 "$w/b" "${argv[@]+"${argv[@]}"}" 2>&1 <"$in") >"$w/got" 2>&1
                    if ! diff -q "$w/got" "$exp" >/dev/null 2>&1; then
                        echo "formatted program prints something else: $f"
                        diff "$w/got" "$exp" | head -6
                        bad=1
                    fi
                else
                    echo "formatted program no longer compiles: $f"
                    bad=1
                fi
            fi
        fi
        rm -rf "$w"
    done
    exit $bad'

# The standard library is source like any other, and it is the source most
# likely to be forgotten: it is not in the corpus, it is not compiled on its
# own -- `math.m31` cannot be a program -- and it reaches a build through
# include_str!. Checking it is formatted is also a round-trip test, because
# the checked-in file IS the canonical output: anything the formatter drops
# or reorders in it shows up here as a diff.
run "stdlib source is formatted" ./target/debug/"$LANG_BIN" -fmt --check --recursive lib

# The naming rules (docs/naming-decision.md) are enforced, not advised: a
# name of three characters or more, snake_case, no abbreviations from the
# closed table, a `is_`/`has_`/... prefix on a bool, one lowercase word per
# stdlib module and PREFIX_name for a module that is not an entry point.
# The same gate enforces the comment rule: a comment longer than one line is
# a block comment (docs/docstrings-decision.md).
# Every source tree that ships or documents the language must be clean.
# corpus/ is exempt on purpose: its programs are compiler test inputs, many
# of them written to be wrong.
run "naming lint" env M31C_FFITEST=1 ./target/debug/"$LANG_BIN" -lint lib tests examples runtime bench

# `fmt -r <dir>` is how each repository checks its own tree: every source file
# under the directory, nested ones included, and never the derived or foreign
# ones (`.m31-deps/` is somebody else'"'"'s source, `target/` and `.git/` are not
# source at all). Proved on a scratch tree: --check names every unformatted
# file and fails, the writing form fixes exactly those, and the skipped
# directories are left alone.
run "recursive formatter" bash -c '
    w=$(mktemp -d)
    trap "rm -rf $w" EXIT
    mess="pub int  one( ){return 1;}"
    mkdir -p "$w/a/b" "$w/.m31-deps/dep" "$w/target" "$w/.git"
    for f in a/top a/b/deep .m31-deps/dep/theirs target/built .git/hook; do
        echo "$mess" > "$w/$f.'"$LANG_EXT"'"
    done
    bin=./target/debug/'"$LANG_BIN"'
    if out=$($bin -fmt --check --recursive "$w" 2>&1); then
        echo "--check -r passed on an unformatted tree"; exit 1
    fi
    for f in a/top a/b/deep; do
        echo "$out" | grep -q "$f.'"$LANG_EXT"': not formatted" \
            || { echo "--check -r did not name $f: $out"; exit 1; }
    done
    if echo "$out" | grep -qE "theirs|built|hook"; then
        echo "--check -r looked inside a skipped directory: $out"; exit 1
    fi
    $bin -fmt --recursive "$w" || { echo "fmt --recursive failed"; exit 1; }
    $bin -fmt --check --recursive "$w" || { echo "tree is not formatted after fmt --recursive"; exit 1; }
    for f in .m31-deps/dep/theirs target/built .git/hook; do
        [ "$(cat "$w/$f.'"$LANG_EXT"'")" = "$mess" ] \
            || { echo "fmt -r rewrote $f"; exit 1; }
    done'

run "formatter is idempotent" bash -c '
    bad=0
    for f in corpus/*/*.'"$LANG_EXT"' corpus/modules/*/*.'"$LANG_EXT"' corpus/modules/*/*/*.'"$LANG_EXT"' corpus/modules/*/*/*/*.'"$LANG_EXT"'; do
        [ -e "$f" ] || continue
        w=$(mktemp -d)
        cp "$f" "$w/t.'"$LANG_EXT"'"
        if ./target/debug/'"$LANG_BIN"' -fmt "$w/t.'"$LANG_EXT"'" 2>/dev/null; then
            cp "$w/t.'"$LANG_EXT"'" "$w/once.'"$LANG_EXT"'"
            ./target/debug/'"$LANG_BIN"' -fmt "$w/t.'"$LANG_EXT"'" 2>/dev/null
            if ! diff -q "$w/once.'"$LANG_EXT"'" "$w/t.'"$LANG_EXT"'" >/dev/null 2>&1; then
                echo "formatting twice differs from once: $f"
                bad=1
            fi
        fi
        rm -rf "$w"
    done
    exit $bad'

# The layout itself. The gates above prove the formatter harmless -- same
# meaning, a fixed point -- and neither notices a comment moved to the wrong
# side of a brace or a section divider hoisted away from its section, which
# is what it did. Each `corpus/fmt/*.m31` must format to its `.want`, written
# by hand, and the `.want` must already be formatted.
run "formatter fixtures" bash -c '
    bad=0
    for f in corpus/fmt/*.'"$LANG_EXT"'; do
        [ -e "$f" ] || continue
        want="${f%.'"$LANG_EXT"'}.want"
        w=$(mktemp -d)
        cp "$f" "$w/t.'"$LANG_EXT"'"
        cp "$want" "$w/w.'"$LANG_EXT"'"
        if ! ./target/debug/'"$LANG_BIN"' -fmt "$w/t.'"$LANG_EXT"'"; then
            bad=1
        elif ! diff -q "$want" "$w/t.'"$LANG_EXT"'" >/dev/null; then
            echo "formatted layout differs from $want:"
            diff "$want" "$w/t.'"$LANG_EXT"'" | head -10
            bad=1
        fi
        ./target/debug/'"$LANG_BIN"' -fmt --check "$w/w.'"$LANG_EXT"'" || bad=1
        rm -rf "$w"
    done
    exit $bad'

# The comment rule (docs/docstrings-decision.md): a comment longer than one
# line must be a block comment. Each `corpus/lint/*.m31` must report exactly
# its `.lint`; `lint --fix` must turn it into its `.fixed` with the SAME
# number of lines (so no line:col below it moves), the result must be
# formatted, compile, be clean of everything the fix can fix, and be a fixed
# point of `--fix`.
run "comment lint fixtures" bash -c '
    bad=0
    bin=./target/debug/'"$LANG_BIN"'
    for f in corpus/lint/*.'"$LANG_EXT"'; do
        [ -e "$f" ] || continue
        base="${f%.'"$LANG_EXT"'}"
        got=$($bin -lint "$f" 2>/dev/null)
        if [ "$got" != "$(cat "$base.lint")" ]; then
            echo "lint report differs from $base.lint:"
            echo "$got" | diff "$base.lint" - | head -10
            bad=1
        fi
        w=$(mktemp -d)
        cp "$f" "$w/t.'"$LANG_EXT"'"
        $bin -lint "$w/t.'"$LANG_EXT"'" --fix >/dev/null 2>&1
        if ! diff -q "$base.fixed" "$w/t.'"$LANG_EXT"'" >/dev/null; then
            echo "--fix differs from $base.fixed:"
            diff "$base.fixed" "$w/t.'"$LANG_EXT"'" | head -10
            bad=1
        fi
        if [ "$(wc -l < "$f")" != "$(wc -l < "$w/t.'"$LANG_EXT"'")" ]; then
            echo "--fix changed the number of lines: $f"
            bad=1
        fi
        cp "$w/t.'"$LANG_EXT"'" "$w/again.'"$LANG_EXT"'"
        $bin -lint "$w/again.'"$LANG_EXT"'" --fix >/dev/null 2>&1
        diff -q "$w/t.'"$LANG_EXT"'" "$w/again.'"$LANG_EXT"'" >/dev/null || { echo "--fix is not idempotent: $f"; bad=1; }
        $bin -fmt --check "$w/t.'"$LANG_EXT"'" || bad=1
        $bin -emit-c "$w/t.'"$LANG_EXT"'" --out "$w/t.c" || bad=1
        rm -rf "$w"
    done
    exit $bad'

# `m31c -doc`: each `corpus/doc/*.m31` must print exactly its `.md`.
run "doc fixtures" bash -c '
    bad=0
    for f in corpus/doc/*.'"$LANG_EXT"'; do
        [ -e "$f" ] || continue
        want="${f%.'"$LANG_EXT"'}.md"
        got=$(./target/debug/'"$LANG_BIN"' -doc "$f" 2>&1)
        if [ "$got" != "$(cat "$want")" ]; then
            echo "-doc output differs from $want:"
            echo "$got" | diff "$want" - | head -10
            bad=1
        fi
    done
    exit $bad'

# The same input must always produce the same C.
#
# It did not: the promoted-method list for embedding was built by iterating a
# HashMap, and Rust's randomised hasher reordered the emitted definitions
# between runs of the compiler -- twelve distinct outputs from twelve runs of
# one program. Nothing caught it, because every other check compiles the C
# rather than comparing it. A build that is not a function of its input
# cannot be cached, bisected, or reproduced from a hash.
run "emission is reproducible" bash -c '
    bad=0
    for f in corpus/*/*.'"$LANG_EXT"' corpus/modules/*/*.'"$LANG_EXT"' examples/*.'"$LANG_EXT"'; do
        [ -e "$f" ] || continue
        w=$(mktemp -d)
        ./target/debug/'"$LANG_BIN"' -emit-c "$f" --out "$w/1.c" 2>/dev/null || { rm -rf "$w"; continue; }
        for _ in 1 2 3 4 5; do
            ./target/debug/'"$LANG_BIN"' -emit-c "$f" --out "$w/n.c" 2>/dev/null
            if ! diff -q "$w/1.c" "$w/n.c" >/dev/null 2>&1; then
                echo "emitted C differs between runs of the compiler: $f"
                diff "$w/1.c" "$w/n.c" | head -6
                bad=1
                break
            fi
        done
        rm -rf "$w"
    done
    exit $bad'

if [ $quick -eq 0 ]; then
    run "corpus" bash scripts/run.sh
    # The whole corpus again with the runtime on raw system calls: same
    # programs, same expected output, no C library underneath print or io.
    # Checked here on x86-64 because that is what this runs on; the raw
    # backend's other architectures are covered by the sys-layer gate above.
    # GitHub runs it on a machine of its own (ci.yml, GATE_RAW=elsewhere).
    if [ "$(uname -s)" = Linux ] && [ "$(uname -m)" = x86_64 ] && [ "${GATE_RAW:-}" != elsewhere ]; then
        run "corpus (raw syscalls)" env RT_CFLAGS=-DRT_SYS_RAW bash scripts/run.sh
    fi
    # Every program the corpus runs, once, under AddressSanitizer and
    # UndefinedBehaviorSanitizer. The oracle compares builds with each other,
    # so a bug that makes all four wrong the same way -- a use-after-free
    # whose freed block is reused identically -- passes it. See sanitize.sh.
    run "sanitizers (ASan, UBSan)" bash scripts/sanitize.sh
fi

# The load suite's quick tier against the merge base (docs/load-testing.md,
# docs/concurrency.md section 10), when the scheduler, green threads, reactor
# or rt.c's channel/park code differ from it. GATE_LOAD=auto (default) does
# that; 1 always runs it, 0 never does. GATE_LOAD_BASE names the branch to
# take the merge base with (default master). About 5 minutes.
load_mode=${GATE_LOAD:-auto}
if [ "$load_mode" != 0 ]; then
    load_mb=$(git merge-base HEAD "${GATE_LOAD_BASE:-master}" 2>/dev/null || true)
    load_hit=0
    if [ "$load_mode" = 1 ]; then
        load_hit=1
    elif [ -n "$load_mb" ]; then
        if git diff --name-only "$load_mb" -- 'runtime/scheduler*' 'runtime/greenthread*' 'runtime/reactor*' | grep -q . ||
            git diff "$load_mb" -- runtime/rt.c | grep -E '^[-+]' | grep -qiE 'chan|park|wake'; then
            load_hit=1
        fi
    fi
    if [ $load_hit -eq 1 ] && [ -n "$load_mb" ]; then
        run "load suite vs merge base" bash bench/load/run.sh --base "$load_mb"
    fi
fi

echo
if [ $fail -eq 0 ]; then
    printf '\033[32mall gates passed\033[0m\n'
else
    printf '\033[31m%d gate(s) FAILED\033[0m\n' "$fail"
fi
exit $fail
