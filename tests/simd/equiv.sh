#!/usr/bin/env bash
# Every simd8x16 lowering against the lane-at-a-time reference
# (docs/simd-decision.md), on random vectors: tests/simd/equiv.c.
#
#   bash tests/simd/equiv.sh [--arch x86_64|aarch64|riscv64] [--level avx2]
#
# Every run covers simd8x16 and the baseline clone's simd8x32. --level avx2
# (x86-64 only, on a CPU that has AVX2) makes the native side's simd8x32 the
# AVX2 clone's helpers; M31_SIMD=off leaves the baseline, as it does in a
# program.
#
# No --arch runs all three. The host's own architecture is built with gcc and
# clang at -O0 and -O2; another one with clang and an lld (the Rust
# toolchain's will do) at -O2 and run under qemu-user. An architecture whose
# tools are missing is skipped, and said so. x86-64 tests SSE2 and aarch64
# NEON; riscv64 has only the words lowering.
#
#   CASES=n               random cases per op (default 1000000)
#   LANGC=path            the compiler that prints the prelude
#   M31_SIMD_PRELUDE=file test this text instead (to see the harness fail)
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./config.sh

arches=(x86_64 aarch64 riscv64)
level=""
while [ $# -gt 0 ]; do
    case $1 in
        --arch)
            case ${2:-} in
                x86_64|aarch64|riscv64) arches=("$2") ;;
                *) echo "equiv.sh: unknown --arch '${2:-}'" >&2; exit 2 ;;
            esac
            shift 2 ;;
        --level)
            [ "${2:-}" = avx2 ] || { echo "equiv.sh: unknown --level '${2:-}'" >&2; exit 2; }
            level=avx2
            shift 2 ;;
        *) echo "usage: equiv.sh [--arch x86_64|aarch64|riscv64] [--level avx2]" >&2; exit 2 ;;
    esac
done
case ${M31_SIMD:-} in off|0) level="" ;; esac

LANGC=${LANGC:-./target/debug/$LANG_BIN}
CASES=${CASES:-1000000}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

if [ -n "${M31_SIMD_PRELUDE:-}" ]; then
    cp "$M31_SIMD_PRELUDE" "$WORK/simd_prelude.h" || exit 1
else
    "$LANGC" --print-simd-prelude > "$WORK/simd_prelude.h" || {
        echo "equiv.sh: $LANGC did not print the prelude" >&2
        exit 1
    }
fi
# The prelude includes <string.h>, which a cross target has no libc to give.
mkdir "$WORK/inc"
cat > "$WORK/inc/string.h" <<'HDR'
#include <stddef.h>
void *memcpy(void *, const void *, size_t);
void *memset(void *, int, size_t);
HDR

host=$(uname -m)
case $host in arm64) host=aarch64 ;; amd64) host=x86_64 ;; esac

lld=""
if command -v ld.lld >/dev/null; then
    lld=$(command -v ld.lld)
elif command -v rustc >/dev/null; then
    cand="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/gcc-ld/ld.lld"
    [ -x "$cand" ] && lld=$cand
fi

FLAGS=(-Wall -Wextra -Werror -ffreestanding -fno-stack-protector -fno-builtin
       -I "$WORK/inc" -I "$WORK" "-DCASES=$CASES")
fail=0

# build_and_run <label> <native lowering> <runner or ''> <cc> [flags...]
build_and_run() {
    local label=$1 lowering=$2 runner=$3 out
    shift 3
    local cc=("$@" "${FLAGS[@]}")
    # A link flag must not reach a compile-only step (clang: -Werror).
    local compile=()
    for f in "${cc[@]}"; do
        case $f in --ld-path=*) ;; *) compile+=("$f") ;; esac
    done
    local wide=()
    [ "$level" = avx2 ] && [ "$lowering" = sse2 ] && wide=(-DAVX2_SIDE)
    if ! { "${compile[@]}" -DSIDE=ref -DM31_SIMD_REFERENCE -c tests/simd/equiv.c -o "$WORK/ref.o" &&
           "${compile[@]}" -DSIDE=native ${wide[@]+"${wide[@]}"} -c tests/simd/equiv.c -o "$WORK/native.o" &&
           "${compile[@]}" -DSIDE=words -DM31_SIMD_SCALAR -c tests/simd/equiv.c -o "$WORK/words.o" &&
           "${cc[@]}" -nostdlib -static -o "$WORK/equiv" tests/simd/equiv.c \
               "$WORK/ref.o" "$WORK/native.o" "$WORK/words.o"; } 2>"$WORK/err"; then
        echo "$label: did not build"
        head -15 "$WORK/err"
        fail=1
        return
    fi
    # shellcheck disable=SC2086 # empty runner means no word at all
    out=$($runner "$WORK/equiv" 2>&1) || fail=1
    printf '%s: %s\n' "$label" "$out"
    # A target that silently fell back to words would compare nothing native.
    case $out in
        *"$lowering and words against lanes"*) ;;
        *) echo "$label: expected the $lowering lowering"; fail=1 ;;
    esac
}

for arch in "${arches[@]}"; do
    case $arch in
        x86_64) lowering=sse2 ;;
        aarch64) lowering=neon ;;
        riscv64) lowering=words ;;
    esac
    if [ "$(uname -s)" != Linux ]; then
        echo "$arch: skipped (freestanding harness, Linux only)"
    elif [ "$arch" = "$host" ]; then
        for cc in gcc clang; do
            command -v "$cc" >/dev/null || { echo "$arch $cc: skipped (no $cc)"; continue; }
            for opt in -O0 -O2; do
                build_and_run "$arch $cc $opt" "$lowering" "" "$cc" "$opt"
            done
        done
    else
        qemu=""
        for q in "qemu-$arch" "qemu-$arch-static"; do
            command -v "$q" >/dev/null && { qemu=$q; break; }
        done
        missing=""
        command -v clang >/dev/null || missing="$missing clang"
        [ -n "$lld" ] || missing="$missing lld"
        [ -n "$qemu" ] || missing="$missing qemu-$arch"
        if [ -n "$missing" ]; then
            echo "$arch: skipped (no$missing)"
            continue
        fi
        extra=()
        [ "$arch" = riscv64 ] && extra=(-mno-relax)
        [ "$arch" = aarch64 ] && qemu="$qemu -cpu max"
        build_and_run "$arch clang -O2" "$lowering" "$qemu" \
            clang "--target=$arch-linux-gnu" -O2 "--ld-path=$lld" ${extra[@]+"${extra[@]}"}
    fi
done
exit $fail
