# Single source of truth for which host-specific files this build links --
# two independent axes, each with its own case statement below:
#
#   $RT_CTX_ASM    which hand-written context-switch file (CPU architecture)
#   $RT_REACTOR_C  which reactor backend (OS)
#
# runtime/greenthread.h's `struct rt_ctx` and exactly one of
# runtime/ctx_switch_x86_64.S / runtime/ctx_switch_aarch64.S are one
# contract (see either .s file's own header comment; docs/
# concurrency-decision.md, "Phase 4" -- portability). runtime/reactor.h's
# contract (rt_reactor_create/rt_reactor_wait/rt_reactor_destroy) is
# implemented twice -- runtime/reactor_epoll.c (Linux: epoll_wait, eventfd)
# and runtime/reactor_kqueue.c (macOS/BSD: kevent, EVFILT_USER) -- and
# exactly one of those is ever compiled into a given build (docs/
# concurrency-decision.md, "Phase 3.5" -- the kqueue port). Neither choice
# is something a per-script `if` should decide ad hoc in a dozen different
# places. Every build/test script that used to hard-code
# "runtime/ctx_switch_x86_64.S" or "runtime/reactor.c" sources this instead
# and uses $RT_CTX_ASM / $RT_REACTOR_C, so there is exactly one place that
# knows how to map `uname -m`/`uname -s` to a filename for each axis.
#
# Not folded into config.sh on purpose: config.sh is the language's
# *identity* (name/binary/extension), rewritten wholesale by rename.sh --
# this is the *host's* architecture and OS, an orthogonal pair of axes that
# rename.sh has no business touching.
case "$(uname -m)" in
    x86_64 | amd64)
        RT_CTX_ASM=runtime/ctx_switch_x86_64.S
        ;;
    aarch64 | arm64)
        RT_CTX_ASM=runtime/ctx_switch_aarch64.S
        ;;
    *)
        echo "unsupported architecture: $(uname -m) -- this runtime has a" \
             "hand-written context switch only for x86-64 and aarch64" \
             "(docs/concurrency-decision.md, Phase 4)" >&2
        exit 1
        ;;
esac

# `spawn`/`Chan`/`net` always route through the reactor now
# (docs/concurrency-decision.md "Phase 3.5"), so this is not an opt-in: every
# single program build links one of these two files, unconditionally.
case "$(uname -s)" in
    Linux)
        RT_REACTOR_C=runtime/reactor_epoll.c
        ;;
    Darwin | FreeBSD | OpenBSD | NetBSD | DragonFly)
        RT_REACTOR_C=runtime/reactor_kqueue.c
        ;;
    *)
        echo "unsupported OS: $(uname -s) -- this runtime has a reactor" \
             "backend only for Linux (epoll) and macOS/BSD (kqueue)" \
             "(docs/concurrency-decision.md, Phase 3.5)" >&2
        exit 1
        ;;
esac

# Whether this build has the assembly kernels `prim "c"` calls
# (docs/ffi-decision.md; RT_HAVE_KERNELS in runtime/rt.h is the same fact for
# the C compiler). A corpus program with a `.needs-kernels` sidecar runs only
# when it is 1. Darwin has them only with -DRT_DARWIN_KERNELS in $RT_CFLAGS.
RT_KERNELS=1
case "$(uname -s)" in
    Darwin) case " ${RT_CFLAGS:-} " in *" -DRT_DARWIN_KERNELS "*) ;; *) RT_KERNELS=0 ;; esac ;;
esac
case " ${RT_CFLAGS:-} " in *" -DRT_HAVE_KERNELS=0 "*) RT_KERNELS=0 ;; esac

# Code placement on x86-64. A hot loop's speed there can swing by 10% or
# more with nothing changed but where its branches fall relative to a
# 32-byte boundary: Intel's JCC-erratum microcode fix (Skylake through
# Cascade Lake) turns off the uop cache for a 32-byte block that a jump ends
# in or crosses. Any change to the program or the runtime moves code, so
# without this an A/B of identical machine code can read as a 10% slowdown
# (rt_bytes_utf8 in JF1, Hasher.block in JF2; bench/json/results/jf2.md).
# Padding branches away from those boundaries keeps the timing stable, and
# measured faster on every program tried. It costs a little code size and
# nothing on other x86-64 cores. gcc hands it to the assembler; clang's
# integrated assembler takes it as a driver option.
#
# rt_place_cflags CC: the flags for CC, on one line (none on other CPUs, or
# when CC's assembler does not know them). Every script that builds a
# program adds them; $RT_PLACE_CFLAGS is the same for ${CC:-cc}.
rt_place_cflags() {
    case "$(uname -m)" in
        x86_64 | amd64) ;;
        *) return 0 ;;
    esac
    local f=-Wa,-mbranches-within-32B-boundaries
    if "$1" --version 2>/dev/null | grep -q clang; then
        f=-mbranches-within-32B-boundaries
    fi
    if "$1" "$f" -c -x assembler -o /dev/null /dev/null 2>/dev/null; then
        echo "$f"
    fi
}
RT_PLACE_CFLAGS=$(rt_place_cflags "${CC:-cc}")
