/* The simd8x16 lowerings against the lane-at-a-time reference, on random
 * vectors (docs/simd-decision.md, "Semantics"). Freestanding, so it runs under
 * qemu-user with no cross libc. Built by equiv.sh, which writes
 * simd_prelude.h from `m31c --print-simd-prelude`: the text under test is the
 * compiler's own.
 *
 * Compiled four times. With -DSIDE=ref|native|words it is one lowering behind
 * side_<name>(); without, it is the driver that links the three. */
#include <stddef.h>
#include <stdint.h>

enum op {
    OP_SPLAT, OP_LOAD, OP_LOAD_PADDED, OP_LANE, OP_EQUAL, OP_LESS_THAN,
    OP_AND, OP_OR, OP_XOR, OP_AND_NOT, OP_NOT, OP_MASK, OP_LOOKUP,
    /* The same, on simd8x32, in the same order. */
    OP_WIDE, OP_COUNT = 2 * OP_WIDE
};

/* a, b: the operand bytes. p, q: the op's ints. out: 32 result bytes, the
 * upper half zero for a simd8x16 op. */
typedef void side_fn(int op, const uint8_t *a, const uint8_t *b, int64_t p, int64_t q,
                     uint8_t *out);

#if defined(SIDE)

#include "simd_prelude.h"

#define JOIN2(a, b) a##b
#define JOIN(a, b) JOIN2(a, b)

const char *JOIN(lowering_, SIDE)(void) {
#if defined(M31_SIMD_LANES)
    return "lanes";
#elif defined(M31_SIMD_SSE2)
    return "sse2";
#elif defined(M31_SIMD_NEON)
    return "neon";
#else
    return "words";
#endif
}

/* --level avx2: the native side's simd8x32 is the clone's. */
#if defined(AVX2_SIDE)
#define WIDE_TARGET M31_AVX2_TARGET
#define WIDE(name) m31_simd8x32_avx2_##name
typedef m31_simd8x32_avx2 wide;
#else
#define WIDE_TARGET
#define WIDE(name) m31_simd8x32_##name
typedef m31_simd8x32 wide;
#endif

WIDE_TARGET static void wide_side(int op, const uint8_t *a, const uint8_t *b, int64_t p,
                                  int64_t q, uint8_t *out) {
    wide va = WIDE(from)(a);
    wide vb = WIDE(from)(b);
    wide r = va;
    int64_t n = 0;
    int is_int = 0;
    switch (op) {
    case OP_SPLAT: r = WIDE(splat)(p); break;
    case OP_LOAD: r = WIDE(load)(a, p, q); break;
    case OP_LOAD_PADDED: r = WIDE(load_padded)(a, p, q, b[0]); break;
    case OP_LANE: n = WIDE(lane)(va, p); is_int = 1; break;
    case OP_EQUAL: r = WIDE(equal)(va, vb); break;
    case OP_LESS_THAN: r = WIDE(less_than)(va, vb); break;
    case OP_AND: r = WIDE(and)(va, vb); break;
    case OP_OR: r = WIDE(or)(va, vb); break;
    case OP_XOR: r = WIDE(xor)(va, vb); break;
    case OP_AND_NOT: r = WIDE(and_not)(va, vb); break;
    case OP_NOT: r = WIDE(not)(va); break;
    case OP_MASK: n = WIDE(mask)(va); is_int = 1; break;
    case OP_LOOKUP: r = WIDE(lookup)(va, m31_simd8x16_from(b)); break;
    }
    if (is_int) {
        memset(out, 0, 32);
        memcpy(out, &n, sizeof n);
    } else {
        memcpy(out, &r, 32);
    }
}

void JOIN(side_, SIDE)(int op, const uint8_t *a, const uint8_t *b, int64_t p, int64_t q,
                       uint8_t *out) {
    if (op >= OP_WIDE) {
        wide_side(op - OP_WIDE, a, b, p, q, out);
        return;
    }
    m31_simd8x16 va = m31_simd8x16_from(a);
    m31_simd8x16 vb = m31_simd8x16_from(b);
    m31_simd8x16 r = va;
    int64_t n = 0;
    int is_int = 0;
    switch (op) {
    case OP_SPLAT: r = m31_simd8x16_splat(p); break;
    case OP_LOAD: r = m31_simd8x16_load(a, p, q); break;
    case OP_LOAD_PADDED: r = m31_simd8x16_load_padded(a, p, q, b[0]); break;
    case OP_LANE: n = m31_simd8x16_lane(va, p); is_int = 1; break;
    case OP_EQUAL: r = m31_simd8x16_equal(va, vb); break;
    case OP_LESS_THAN: r = m31_simd8x16_less_than(va, vb); break;
    case OP_AND: r = m31_simd8x16_and(va, vb); break;
    case OP_OR: r = m31_simd8x16_or(va, vb); break;
    case OP_XOR: r = m31_simd8x16_xor(va, vb); break;
    case OP_AND_NOT: r = m31_simd8x16_and_not(va, vb); break;
    case OP_NOT: r = m31_simd8x16_not(va); break;
    case OP_MASK: n = m31_simd8x16_mask(va); is_int = 1; break;
    case OP_LOOKUP: r = m31_simd8x16_lookup(va, vb); break;
    }
    memset(out, 0, 32);
    if (is_int) {
        memcpy(out, &n, sizeof n);
    } else {
        memcpy(out, &r, 16);
    }
}

#else /* the driver */

#if defined(__x86_64__)
static long sys3(long n, long a, long b, long c) {
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c)
                     : "rcx", "r11", "memory");
    return r;
}
#define SYS_WRITE 1
#define SYS_EXIT_GROUP 231
#elif defined(__aarch64__) || (defined(__riscv) && __riscv_xlen == 64)
static long sys3(long n, long a, long b, long c) {
#if defined(__aarch64__)
    register long num __asm__("x8") = n;
    register long x0 __asm__("x0") = a;
    register long x1 __asm__("x1") = b;
    register long x2 __asm__("x2") = c;
    __asm__ volatile("svc #0" : "+r"(x0) : "r"(num), "r"(x1), "r"(x2) : "memory");
#else
    register long num __asm__("a7") = n;
    register long x0 __asm__("a0") = a;
    register long x1 __asm__("a1") = b;
    register long x2 __asm__("a2") = c;
    __asm__ volatile("ecall" : "+r"(x0) : "r"(num), "r"(x1), "r"(x2) : "memory");
#endif
    return x0;
}
#define SYS_WRITE 64
#define SYS_EXIT_GROUP 94
#else
#error "equiv.c: x86-64, aarch64 and riscv64 Linux only"
#endif

/* What the prelude and the C compiler expect of a C library. */
void *memcpy(void *d, const void *s, size_t n) {
    unsigned char *to = d;
    const unsigned char *from = s;
    while (n--) *to++ = *from++;
    return d;
}

void *memset(void *d, int c, size_t n) {
    unsigned char *to = d;
    while (n--) *to++ = (unsigned char)c;
    return d;
}

static void say(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    sys3(SYS_WRITE, 1, (long)s, (long)n);
}

static void say_number(uint64_t v) {
    char text[24];
    int at = sizeof text - 1;
    text[at] = '\0';
    do {
        text[--at] = (char)('0' + v % 10);
        v /= 10;
    } while (v);
    say(text + at);
}

_Noreturn static void leave(int code) {
    sys3(SYS_EXIT_GROUP, code, 0, 0);
    for (;;) {
    }
}

_Noreturn void rt_trap(const char *msg);
_Noreturn void rt_trap(const char *msg) {
    say("unexpected trap: ");
    say(msg);
    say("\n");
    leave(2);
}

side_fn side_ref, side_native, side_words;
const char *lowering_ref(void);
const char *lowering_native(void);
const char *lowering_words(void);

static const char *const op_name[OP_WIDE] = {
    "splat", "load", "load_padded", "lane", "equal", "less_than",
    "and", "or", "xor", "and_not", "not", "mask", "lookup",
};

static uint64_t state = UINT64_C(0x9e3779b97f4a7c15);

static uint64_t next(void) {
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    return state;
}

/* Half the bytes come from the edges of the ranges the ops care about. */
static uint8_t random_byte(void) {
    static const uint8_t edge[] = {0, 1, 0x1f, 0x20, 0x7f, 0x80, 0x81, 0xfe, 0xff, '"', '\\'};
    uint64_t r = next();
    if (r & 1) return edge[(r >> 8) % sizeof edge];
    return (uint8_t)(r >> 8);
}

static int differ(const uint8_t *x, const uint8_t *y) {
    for (int i = 0; i < 32; i++)
        if (x[i] != y[i]) return 1;
    return 0;
}

static int run(void) {
    /* 15 of misalignment + 15 of offset + 32 lanes + 32 of tail. */
    static uint8_t buffer[96], other[32];
    uint64_t bad_native = 0, bad_words = 0;
    for (int op = 0; op < OP_COUNT; op++) {
        int base = op % OP_WIDE, lanes = op < OP_WIDE ? 16 : 32;
        uint64_t native = 0, words = 0;
        for (long i = 0; i < CASES; i++) {
            uint8_t *a = buffer + i % 16;
            for (int k = 0; k < 80; k++) a[k] = random_byte();
            for (int k = 0; k < 32; k++) other[k] = random_byte();
            /* Lookup indices are mostly in range. */
            if (base == OP_LOOKUP && i % 2 == 0)
                for (int k = 0; k < 32; k++) a[k] &= 31;
            /* A quarter of the pairs share about half their lanes. */
            if (i % 4 == 0) {
                uint64_t shared = next();
                for (int k = 0; k < 32; k++)
                    if (shared >> k & 1) other[k] = a[k];
            }
            int64_t p = 0, q = 0;
            int64_t offset = i / (lanes + 1) % 16, tail = i % (lanes + 1);
            if (base == OP_SPLAT) p = i % 256;
            if (base == OP_LANE) p = i % lanes;
            if (base == OP_LOAD) {
                q = offset;
                p = offset + lanes + tail;
            }
            if (base == OP_LOAD_PADDED) {
                q = offset;
                p = offset + tail;
            }
            uint8_t want[32], got[32];
            side_ref(op, a, other, p, q, want);
            /* The loads, lane and splat share code with the reference, so
             * they are also checked against the definition here. */
            if (base == OP_LOAD || base == OP_LOAD_PADDED || base == OP_LANE || base == OP_SPLAT) {
                uint8_t defined[32] = {0};
                for (int k = 0; k < lanes; k++) {
                    if (base == OP_SPLAT) defined[k] = (uint8_t)p;
                    else if (base == OP_LANE) defined[k] = k == 0 ? a[p] : 0;
                    else defined[k] = q + k < p ? a[q + k] : other[0];
                }
                if (differ(defined, want)) {
                    say("reference breaks the definition: ");
                    say(op_name[base]);
                    say("\n");
                    return 1;
                }
            }
            side_native(op, a, other, p, q, got);
            native += differ(want, got);
            side_words(op, a, other, p, q, got);
            words += differ(want, got);
        }
        if (native || words) {
            say("  ");
            say(op_name[base]);
            say(lanes == 32 ? " (32): " : ": ");
            say(lowering_native());
            say(" ");
            say_number(native);
            say(", words ");
            say_number(words);
            say("\n");
        }
        bad_native += native;
        bad_words += words;
    }
    say(lowering_native());
    say(" and words against ");
    say(lowering_ref());
    say(", ");
    say_number(OP_COUNT);
    say(" ops x ");
    say_number(CASES);
    say(" cases: ");
    say_number(bad_native + bad_words);
    say(" mismatches\n");
    return bad_native || bad_words;
}

#if defined(__x86_64__)
__attribute__((force_align_arg_pointer))
#endif
void _start(void);
void _start(void) {
    leave(run());
}

#endif
