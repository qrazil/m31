#!/usr/bin/env bash
# Every check for lib/crypto/bcrypt.m31 (and, through it, lib/crypto/blowfish.m31).
#
#   bash tests/bcrypt/test.sh
#
# The oracles are never this project's own code:
#
#   - published vectors: crypt_blowfish's own test table (t_bcrypt.m31), plus
#     the edge cases bcrypt.m31 promises (72-octet cut, NUL, malformed hashes);
#   - libxcrypt, the system's crypt(3), reached from Python through ctypes
#     (oracle_bcrypt.py): seeded-random passwords and salts, costs 4 and 12,
#     $2a$, $2b$ and $2y$;
#   - speed: one cost-12 verify must take under BCRYPT_LIMIT_MS (1000).
#
# Run from the repository root, with the compiler built (`cargo build`).
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

LANGC=${LANGC:-./target/debug/m31c}
LIMIT=${BCRYPT_LIMIT_MS:-1000}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
pass=0
fail=0

note() { printf '\033[32mok\033[0m   %s\n' "$1"; pass=$((pass + 1)); }
bad()  { printf '\033[31mFAIL\033[0m %s\n' "$1"; shift; printf '%s\n' "$@" | sed 's/^/     /'; fail=$((fail + 1)); }

build() {
    local source=$1 name
    name=$(basename "$source" .m31)
    if ! "$LANGC" -emit-c "$source" --out "$WORK/$name.c" 2>"$WORK/$name.diag"; then
        bad "compile $name" "$(head -8 "$WORK/$name.diag")"
        return 1
    fi
    if ! cc -O2 -Wall -Wextra -I runtime -pthread -o "$WORK/$name" "$WORK/$name.c" \
           runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" \
           2>"$WORK/$name.cc"; then
        bad "cc $name" "$(head -8 "$WORK/$name.cc")"
        return 1
    fi
}

if out=$("$LANGC" -fmt --check tests/bcrypt/t_bcrypt.m31 tests/bcrypt/t_bcrypt_speed.m31 \
        lib/crypto/bcrypt.m31 lib/crypto/blowfish.m31 lib/crypto/bcryptpbkdf.m31 2>&1); then
    note "house style (m31c -fmt --check)"
else
    bad "house style" "$out"
fi

if build tests/bcrypt/t_bcrypt.m31; then
    got=$("$WORK/t_bcrypt" 2>&1)
    if [ "$(printf '%s\n' "$got" | tail -1 | sed 's/^pass [0-9]* //')" = "fail 0" ]; then
        note "published vectors and edge cases: $(printf '%s\n' "$got" | tail -1)"
    else
        bad "published vectors and edge cases" "$got"
    fi
fi

if python3 -I tests/bcrypt/oracle_bcrypt.py "$WORK" >"$WORK/gen.log" 2>&1; then
    if build "$WORK/t_bcrypt_oracle.m31"; then
        "$WORK/t_bcrypt_oracle" >"$WORK/oracle.got" 2>"$WORK/oracle.err"
        if cmp -s "$WORK/oracle.got" "$WORK/t_bcrypt_oracle.want"; then
            note "libxcrypt: $(wc -l <"$WORK/t_bcrypt_oracle.want") vectors match (\$2a/\$2b/\$2y, cost 4 and 12)"
        else
            bad "libxcrypt" "$(diff "$WORK/oracle.got" "$WORK/t_bcrypt_oracle.want" | head -12)" "$(cat "$WORK/oracle.err")"
        fi
    fi
else
    bad "libxcrypt oracle generator" "$(cat "$WORK/gen.log")"
fi

if build tests/bcrypt/t_bcrypt_speed.m31; then
    got=$("$WORK/t_bcrypt_speed" 2>&1)
    slowest=$(printf '%s\n' "$got" | awk '/^verify_ms/ { if ($2 > m) m = $2 } END { print m + 0 }')
    if printf '%s\n' "$got" | grep -q FAIL; then
        bad "cost-12 speed" "$got"
    elif [ "$slowest" -lt "$LIMIT" ]; then
        note "cost-12 verify: $(printf '%s\n' "$got" | awk '{ print $2 }' | paste -sd/) ms (limit $LIMIT)"
    else
        bad "cost-12 speed: slowest $slowest ms, limit $LIMIT" "$got"
    fi
fi

echo "pass $pass fail $fail"
[ "$fail" -eq 0 ]
