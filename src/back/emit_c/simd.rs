//! `simd8x16` in C: the prelude of helpers and the calls of them
//! (docs/simd-decision.md, "Lowerings"). The prelude is written only into a
//! program that uses the type, and its text never depends on the program.

use std::fmt::Write;

use super::{c_name, heapwatch, prototype, signature};
use crate::middle::ir::{Func, IrTy, Module, SimdOp, Value};

/// The helpers. A `str` or `bytes` reaches a load as its data and size, so
/// the text needs no runtime header and compiles on its own. `rt_trap` is
/// declared exactly as runtime/rt.h declares it.
///
/// Four lowerings: SSE2 on x86-64, NEON on aarch64, two 64-bit words
/// elsewhere and under `M31_SIMD_SCALAR`, and `M31_SIMD_REFERENCE`, one lane
/// at a time, the semantics written as loops. `tests/simd/equiv.sh` compares
/// each of the others with it.
pub const PRELUDE: &str = r##"/* ---- simd8x16 (docs/simd-decision.md) --------------------------------- */
#include <stdint.h>
#include <string.h>

__attribute__((cold)) _Noreturn void rt_trap(const char *msg);

#if defined(M31_SIMD_REFERENCE)
#define M31_SIMD_LANES 1
#elif defined(M31_SIMD_SCALAR)
#define M31_SIMD_WORDS 1
#elif defined(__x86_64__) && defined(__SSE2__)
#define M31_SIMD_SSE2 1
#elif defined(__aarch64__) && defined(__ARM_NEON)
#define M31_SIMD_NEON 1
#else
#define M31_SIMD_WORDS 1
#endif

#define M31_SIMD static inline __attribute__((unused))

#if defined(M31_SIMD_SSE2)
#include <emmintrin.h>
typedef __m128i m31_simd8x16;

M31_SIMD m31_simd8x16 m31_simd8x16_from(const uint8_t *p) {
    return _mm_loadu_si128((const __m128i *)(const void *)p);
}
#elif defined(M31_SIMD_NEON)
#include <arm_neon.h>
typedef uint8x16_t m31_simd8x16;

M31_SIMD m31_simd8x16 m31_simd8x16_from(const uint8_t *p) {
    return vld1q_u8(p);
}
#else
typedef struct { uint64_t w[2]; } m31_simd8x16;

M31_SIMD m31_simd8x16 m31_simd8x16_from(const uint8_t *p) {
    m31_simd8x16 r;
    memcpy(&r, p, 16);
    return r;
}
#endif

M31_SIMD m31_simd8x16 m31_simd8x16_load(const uint8_t *data, int64_t size, int64_t at) {
    if (size < 16 || at < 0 || at > size - 16) rt_trap("simd load out of range");
    return m31_simd8x16_from(data + at);
}

M31_SIMD m31_simd8x16 m31_simd8x16_load_padded(const uint8_t *data, int64_t size, int64_t at,
                                              int64_t fill) {
    if (at < 0 || at > size) rt_trap("simd load out of range");
    if (fill < 0 || fill > 255) rt_trap("simd lane value out of range 0..255");
    if (size - at >= 16) return m31_simd8x16_from(data + at);
    uint8_t tail[16];
    memset(tail, (int)fill, 16);
    memcpy(tail, data + at, (size_t)(size - at));
    return m31_simd8x16_from(tail);
}

M31_SIMD int64_t m31_simd8x16_lane(m31_simd8x16 v, int64_t index) {
    if (index < 0 || index > 15) rt_trap("simd lane index out of range 0..15");
    return ((const unsigned char *)&v)[index];
}

#if defined(M31_SIMD_LANES)

M31_SIMD m31_simd8x16 m31_simd8x16_splat(int64_t value) {
    if (value < 0 || value > 255) rt_trap("simd lane value out of range 0..255");
    uint8_t r[16];
    for (int i = 0; i < 16; i++) r[i] = (uint8_t)value;
    return m31_simd8x16_from(r);
}

#define M31_SIMD_BINARY(name, expr)                                          \
    M31_SIMD m31_simd8x16 m31_simd8x16_##name(m31_simd8x16 va, m31_simd8x16 vb) { \
        uint8_t r[16];                                                       \
        for (int i = 0; i < 16; i++) {                                       \
            unsigned a = ((const unsigned char *)&va)[i];                    \
            unsigned b = ((const unsigned char *)&vb)[i];                    \
            r[i] = (uint8_t)(expr);                                          \
        }                                                                    \
        return m31_simd8x16_from(r);                                         \
    }

M31_SIMD_BINARY(equal, a == b ? 255u : 0u)
M31_SIMD_BINARY(less_than, a < b ? 255u : 0u)
M31_SIMD_BINARY(and, a & b)
M31_SIMD_BINARY(or, a | b)
M31_SIMD_BINARY(xor, a ^ b)
M31_SIMD_BINARY(and_not, a & ~b)

M31_SIMD m31_simd8x16 m31_simd8x16_not(m31_simd8x16 v) {
    uint8_t r[16];
    for (int i = 0; i < 16; i++) r[i] = (uint8_t)~((const unsigned char *)&v)[i];
    return m31_simd8x16_from(r);
}

M31_SIMD int64_t m31_simd8x16_mask(m31_simd8x16 v) {
    int64_t r = 0;
    for (int i = 0; i < 16; i++) r |= (int64_t)(((const unsigned char *)&v)[i] >> 7) << i;
    return r;
}

#elif defined(M31_SIMD_SSE2)

M31_SIMD m31_simd8x16 m31_simd8x16_splat(int64_t value) {
    if (value < 0 || value > 255) rt_trap("simd lane value out of range 0..255");
    return _mm_set1_epi8((char)value);
}

M31_SIMD m31_simd8x16 m31_simd8x16_equal(m31_simd8x16 a, m31_simd8x16 b) {
    return _mm_cmpeq_epi8(a, b);
}

/* SSE2 compares signed only: flipping both top bits keeps the unsigned order. */
M31_SIMD m31_simd8x16 m31_simd8x16_less_than(m31_simd8x16 a, m31_simd8x16 b) {
    __m128i top = _mm_set1_epi8((char)0x80);
    return _mm_cmplt_epi8(_mm_xor_si128(a, top), _mm_xor_si128(b, top));
}

M31_SIMD m31_simd8x16 m31_simd8x16_and(m31_simd8x16 a, m31_simd8x16 b) {
    return _mm_and_si128(a, b);
}

M31_SIMD m31_simd8x16 m31_simd8x16_or(m31_simd8x16 a, m31_simd8x16 b) {
    return _mm_or_si128(a, b);
}

M31_SIMD m31_simd8x16 m31_simd8x16_xor(m31_simd8x16 a, m31_simd8x16 b) {
    return _mm_xor_si128(a, b);
}

/* The intrinsic negates its first operand. */
M31_SIMD m31_simd8x16 m31_simd8x16_and_not(m31_simd8x16 a, m31_simd8x16 b) {
    return _mm_andnot_si128(b, a);
}

M31_SIMD m31_simd8x16 m31_simd8x16_not(m31_simd8x16 v) {
    return _mm_xor_si128(v, _mm_set1_epi8((char)0xff));
}

M31_SIMD int64_t m31_simd8x16_mask(m31_simd8x16 v) {
    return (int64_t)_mm_movemask_epi8(v);
}

#elif defined(M31_SIMD_NEON)

M31_SIMD m31_simd8x16 m31_simd8x16_splat(int64_t value) {
    if (value < 0 || value > 255) rt_trap("simd lane value out of range 0..255");
    return vdupq_n_u8((uint8_t)value);
}

M31_SIMD m31_simd8x16 m31_simd8x16_equal(m31_simd8x16 a, m31_simd8x16 b) {
    return vceqq_u8(a, b);
}

M31_SIMD m31_simd8x16 m31_simd8x16_less_than(m31_simd8x16 a, m31_simd8x16 b) {
    return vcltq_u8(a, b);
}

M31_SIMD m31_simd8x16 m31_simd8x16_and(m31_simd8x16 a, m31_simd8x16 b) {
    return vandq_u8(a, b);
}

M31_SIMD m31_simd8x16 m31_simd8x16_or(m31_simd8x16 a, m31_simd8x16 b) {
    return vorrq_u8(a, b);
}

M31_SIMD m31_simd8x16 m31_simd8x16_xor(m31_simd8x16 a, m31_simd8x16 b) {
    return veorq_u8(a, b);
}

M31_SIMD m31_simd8x16 m31_simd8x16_and_not(m31_simd8x16 a, m31_simd8x16 b) {
    return vbicq_u8(a, b);
}

M31_SIMD m31_simd8x16 m31_simd8x16_not(m31_simd8x16 v) {
    return vmvnq_u8(v);
}

/* Each lane whose top bit is set keeps its weight; each half sums to a byte. */
M31_SIMD int64_t m31_simd8x16_mask(m31_simd8x16 v) {
    static const uint8_t weight[16] = {1, 2, 4, 8, 16, 32, 64, 128,
                                       1, 2, 4, 8, 16, 32, 64, 128};
    uint8x16_t bits = vandq_u8(vcltzq_s8(vreinterpretq_s8_u8(v)), vld1q_u8(weight));
    return (int64_t)vaddv_u8(vget_low_u8(bits)) | (int64_t)vaddv_u8(vget_high_u8(bits)) << 8;
}

#else /* two 64-bit words */

#define M31_SIMD_HIGH UINT64_C(0x8080808080808080)
#define M31_SIMD_LOW7 UINT64_C(0x7f7f7f7f7f7f7f7f)

M31_SIMD m31_simd8x16 m31_simd8x16_splat(int64_t value) {
    if (value < 0 || value > 255) rt_trap("simd lane value out of range 0..255");
    uint64_t w = (uint64_t)value * UINT64_C(0x0101010101010101);
    m31_simd8x16 r = {{w, w}};
    return r;
}

/* 0x80 in a lane becomes 0xff; no carry crosses a lane. */
M31_SIMD uint64_t m31_simd8x16_widen(uint64_t high) {
    return (high >> 7) * 0xff;
}

/* A lane of x is zero exactly when its top bit survives. */
M31_SIMD uint64_t m31_simd8x16_equal_word(uint64_t a, uint64_t b) {
    uint64_t x = a ^ b;
    return m31_simd8x16_widen(~(((x & M31_SIMD_LOW7) + M31_SIMD_LOW7) | x) & M31_SIMD_HIGH);
}

/* Unsigned a < b per lane: the top bits decide when they differ; else the low
 * seven, through a subtraction that cannot borrow across lanes. */
M31_SIMD uint64_t m31_simd8x16_less_word(uint64_t a, uint64_t b) {
    uint64_t differ = a ^ b;
    uint64_t low = ~((a | M31_SIMD_HIGH) - (b & M31_SIMD_LOW7));
    return m31_simd8x16_widen(((differ & b) | (~differ & low)) & M31_SIMD_HIGH);
}

#define M31_SIMD_BINARY(name, expr)                                          \
    M31_SIMD m31_simd8x16 m31_simd8x16_##name(m31_simd8x16 va, m31_simd8x16 vb) { \
        m31_simd8x16 r;                                                      \
        for (int i = 0; i < 2; i++) {                                        \
            uint64_t a = va.w[i];                                            \
            uint64_t b = vb.w[i];                                            \
            r.w[i] = (expr);                                                 \
        }                                                                    \
        return r;                                                            \
    }

M31_SIMD_BINARY(equal, m31_simd8x16_equal_word(a, b))
M31_SIMD_BINARY(less_than, m31_simd8x16_less_word(a, b))
M31_SIMD_BINARY(and, a & b)
M31_SIMD_BINARY(or, a | b)
M31_SIMD_BINARY(xor, a ^ b)
M31_SIMD_BINARY(and_not, a & ~b)

M31_SIMD m31_simd8x16 m31_simd8x16_not(m31_simd8x16 v) {
    m31_simd8x16 r = {{~v.w[0], ~v.w[1]}};
    return r;
}

M31_SIMD int64_t m31_simd8x16_mask(m31_simd8x16 v) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    int64_t r = 0;
    for (int i = 0; i < 16; i++) r |= (int64_t)(((const unsigned char *)&v)[i] >> 7) << i;
    return r;
#else
    uint64_t lo = (((v.w[0] & M31_SIMD_HIGH) >> 7) * UINT64_C(0x0102040810204080)) >> 56;
    uint64_t hi = (((v.w[1] & M31_SIMD_HIGH) >> 7) * UINT64_C(0x0102040810204080)) >> 56;
    return (int64_t)(lo | (hi << 8));
#endif
}

#endif

/* Lane i is table's lane v[i], or 0 where v[i] is 16 or more. */
#if defined(M31_SIMD_NEON)
M31_SIMD m31_simd8x16 m31_simd8x16_lookup(m31_simd8x16 v, m31_simd8x16 table) {
    return vqtbl1q_u8(table, v);
}
#else
M31_SIMD m31_simd8x16 m31_simd8x16_lookup(m31_simd8x16 v, m31_simd8x16 table) {
    uint8_t r[16];
    for (int i = 0; i < 16; i++) {
        unsigned at = ((const unsigned char *)&v)[i];
        r[i] = at < 16 ? ((const unsigned char *)&table)[at] : 0;
    }
    return m31_simd8x16_from(r);
}
#endif
/* ---- end simd8x16 ----------------------------------------------------- */

"##;

/// `simd8x32`, after `PRELUDE`: as two sixteen-lane halves for the baseline
/// clone on every target, and as one AVX2 register for the x86-64 clone.
pub const PRELUDE32: &str = r##"/* ---- simd8x32 --------------------------------------------------------- */
typedef struct { m31_simd8x16 lo, hi; } m31_simd8x32;

M31_SIMD m31_simd8x32 m31_simd8x32_from(const uint8_t *p) {
    m31_simd8x32 r = {m31_simd8x16_from(p), m31_simd8x16_from(p + 16)};
    return r;
}

M31_SIMD m31_simd8x32 m31_simd8x32_load(const uint8_t *data, int64_t size, int64_t at) {
    if (size < 32 || at < 0 || at > size - 32) rt_trap("simd load out of range");
    return m31_simd8x32_from(data + at);
}

M31_SIMD m31_simd8x32 m31_simd8x32_load_padded(const uint8_t *data, int64_t size, int64_t at,
                                              int64_t fill) {
    if (at < 0 || at > size) rt_trap("simd load out of range");
    if (fill < 0 || fill > 255) rt_trap("simd lane value out of range 0..255");
    if (size - at >= 32) return m31_simd8x32_from(data + at);
    uint8_t tail[32];
    memset(tail, (int)fill, 32);
    memcpy(tail, data + at, (size_t)(size - at));
    return m31_simd8x32_from(tail);
}

M31_SIMD m31_simd8x32 m31_simd8x32_splat(int64_t value) {
    m31_simd8x16 half = m31_simd8x16_splat(value);
    m31_simd8x32 r = {half, half};
    return r;
}

M31_SIMD int64_t m31_simd8x32_lane(m31_simd8x32 v, int64_t index) {
    if (index < 0 || index > 31) rt_trap("simd lane index out of range 0..31");
    return ((const unsigned char *)&v)[index];
}

#define M31_SIMD_HALVES(name)                                                  \
    M31_SIMD m31_simd8x32 m31_simd8x32_##name(m31_simd8x32 a, m31_simd8x32 b) { \
        m31_simd8x32 r = {m31_simd8x16_##name(a.lo, b.lo),                     \
                          m31_simd8x16_##name(a.hi, b.hi)};                    \
        return r;                                                              \
    }

M31_SIMD_HALVES(equal)
M31_SIMD_HALVES(less_than)
M31_SIMD_HALVES(and)
M31_SIMD_HALVES(or)
M31_SIMD_HALVES(xor)
M31_SIMD_HALVES(and_not)

M31_SIMD m31_simd8x32 m31_simd8x32_not(m31_simd8x32 v) {
    m31_simd8x32 r = {m31_simd8x16_not(v.lo), m31_simd8x16_not(v.hi)};
    return r;
}

M31_SIMD int64_t m31_simd8x32_mask(m31_simd8x32 v) {
    return m31_simd8x16_mask(v.lo) | m31_simd8x16_mask(v.hi) << 16;
}

M31_SIMD m31_simd8x32 m31_simd8x32_lookup(m31_simd8x32 v, m31_simd8x16 table) {
    m31_simd8x32 r = {m31_simd8x16_lookup(v.lo, table), m31_simd8x16_lookup(v.hi, table)};
    return r;
}

#if defined(M31_SIMD_SSE2)
#include <immintrin.h>
#define M31_AVX2_TARGET __attribute__((target("avx2,bmi,bmi2,popcnt,lzcnt")))
#define M31_AVX2 static inline __attribute__((unused)) M31_AVX2_TARGET
typedef __m256i m31_simd8x32_avx2;

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_from(const uint8_t *p) {
    return _mm256_loadu_si256((const __m256i *)(const void *)p);
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_load(const uint8_t *data, int64_t size, int64_t at) {
    if (size < 32 || at < 0 || at > size - 32) rt_trap("simd load out of range");
    return m31_simd8x32_avx2_from(data + at);
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_load_padded(const uint8_t *data, int64_t size,
                                                        int64_t at, int64_t fill) {
    if (at < 0 || at > size) rt_trap("simd load out of range");
    if (fill < 0 || fill > 255) rt_trap("simd lane value out of range 0..255");
    if (size - at >= 32) return m31_simd8x32_avx2_from(data + at);
    uint8_t tail[32];
    memset(tail, (int)fill, 32);
    memcpy(tail, data + at, (size_t)(size - at));
    return m31_simd8x32_avx2_from(tail);
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_splat(int64_t value) {
    if (value < 0 || value > 255) rt_trap("simd lane value out of range 0..255");
    return _mm256_set1_epi8((char)value);
}

M31_AVX2 int64_t m31_simd8x32_avx2_lane(m31_simd8x32_avx2 v, int64_t index) {
    if (index < 0 || index > 31) rt_trap("simd lane index out of range 0..31");
    return ((const unsigned char *)&v)[index];
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_equal(m31_simd8x32_avx2 a, m31_simd8x32_avx2 b) {
    return _mm256_cmpeq_epi8(a, b);
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_less_than(m31_simd8x32_avx2 a, m31_simd8x32_avx2 b) {
    __m256i top = _mm256_set1_epi8((char)0x80);
    return _mm256_cmpgt_epi8(_mm256_xor_si256(b, top), _mm256_xor_si256(a, top));
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_and(m31_simd8x32_avx2 a, m31_simd8x32_avx2 b) {
    return _mm256_and_si256(a, b);
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_or(m31_simd8x32_avx2 a, m31_simd8x32_avx2 b) {
    return _mm256_or_si256(a, b);
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_xor(m31_simd8x32_avx2 a, m31_simd8x32_avx2 b) {
    return _mm256_xor_si256(a, b);
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_and_not(m31_simd8x32_avx2 a, m31_simd8x32_avx2 b) {
    return _mm256_andnot_si256(b, a);
}

M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_not(m31_simd8x32_avx2 v) {
    return _mm256_xor_si256(v, _mm256_set1_epi8((char)0xff));
}

M31_AVX2 int64_t m31_simd8x32_avx2_mask(m31_simd8x32_avx2 v) {
    return (int64_t)(uint32_t)_mm256_movemask_epi8(v);
}

/* pshufb gives 0 where the index's top bit is set; adding 0x70 with
 * saturation sets it for every index of 16 or more and keeps the low four
 * bits of the rest. */
M31_AVX2 m31_simd8x32_avx2 m31_simd8x32_avx2_lookup(m31_simd8x32_avx2 v, m31_simd8x16 table) {
    return _mm256_shuffle_epi8(_mm256_broadcastsi128_si256(table),
                               _mm256_adds_epu8(v, _mm256_set1_epi8(0x70)));
}
#endif
/* ---- end simd8x32 ----------------------------------------------------- */

"##;

/// The helpers `PRELUDE32` defines twice, by the suffix after the type.
const WIDE_OPS: &[&str] = &[
    "load",
    "load_padded",
    "splat",
    "lane",
    "equal",
    "less_than",
    "and",
    "or",
    "xor",
    "and_not",
    "not",
    "mask",
    "lookup",
];

fn holds(f: &Func, t: IrTy) -> bool {
    f.ret == Some(t) || f.types.contains(&t)
}

/// A function that holds a `simd8x32` is emitted twice.
pub(super) fn is_cloned(f: &Func) -> bool {
    holds(f, IrTy::Simd32)
}

/// A vector in the signature means only another cloned function can call it,
/// so it needs no dispatcher and no plain name.
pub(super) fn has_dispatcher(f: &Func) -> bool {
    f.ret != Some(IrTy::Simd32) && f.params.iter().all(|p| f.ty_of(*p) != IrTy::Simd32)
}

/// Whether any function holds a vector, which every operation produces or
/// takes, so a program using the type cannot miss it.
pub(super) fn emit_prelude_if_used(o: &mut String, m: &Module) {
    let wide = m.funcs.iter().any(is_cloned);
    if wide || m.funcs.iter().any(|f| holds(f, IrTy::Simd)) {
        o.push_str(PRELUDE);
    }
    if wide {
        o.push_str(PRELUDE32);
    }
}

/// The two clones of every function that holds a `simd8x32`, then the
/// function that picks one at its first call. Inside a clone the names of the
/// cloned functions, and for AVX2 the type and its helpers, are redirected by
/// the preprocessor, so the body is emitted like any other.
pub(super) fn emit_clones(
    o: &mut String,
    m: &Module,
    sites: &heapwatch::Sites,
    leaves: &std::collections::BTreeSet<String>,
) {
    let cloned: Vec<&Func> = m.funcs.iter().filter(|f| is_cloned(f)).collect();
    if cloned.is_empty() {
        return;
    }
    emit_clone(o, m, sites, leaves, &cloned, "__m31_base", false);
    o.push_str("#if defined(M31_SIMD_SSE2)\n");
    emit_clone(o, m, sites, leaves, &cloned, "__m31_avx2", true);
    o.push_str("#endif\n\n");
    // The level is lib/__cpu.m31's, which the loader adds; without it (a unit
    // test compiling one string) the baseline clone is the only one called.
    let level = m.funcs.iter().find(|f| f.name == LEVEL_FN);
    for f in cloned.iter().filter(|f| has_dispatcher(f)) {
        let name = c_name(&f.name);
        let args: Vec<String> = f.params.iter().map(Value::to_string).collect();
        let args = args.join(", ");
        let call = |suffix: &str| {
            if f.ret.is_some() {
                format!("return {name}{suffix}({args});")
            } else {
                format!("{{ {name}{suffix}({args}); return; }}")
            }
        };
        writeln!(o, "{} {{", signature(f)).unwrap();
        if let Some(level) = level {
            writeln!(
                o,
                "#if defined(M31_SIMD_SSE2)
    static int level;
    int found = __atomic_load_n(&level, __ATOMIC_RELAXED);
    if (found == 0) {{
        found = (int){}();
        __atomic_store_n(&level, found, __ATOMIC_RELAXED);
    }}
    if (found == 2) {}
#endif",
                c_name(&level.name),
                call("__m31_avx2")
            )
            .unwrap();
        }
        writeln!(o, "    {}\n}}\n", call("__m31_base")).unwrap();
    }
}

const LEVEL_FN: &str = "__cpu#level";

fn emit_clone(
    o: &mut String,
    m: &Module,
    sites: &heapwatch::Sites,
    leaves: &std::collections::BTreeSet<String>,
    cloned: &[&Func],
    suffix: &str,
    avx2: bool,
) {
    let mut defines: Vec<(String, String)> = cloned
        .iter()
        .map(|f| (c_name(&f.name), format!("{}{suffix}", c_name(&f.name))))
        .collect();
    if avx2 {
        let wide = "m31_simd8x32";
        defines.push((wide.to_string(), format!("{wide}_avx2")));
        for op in WIDE_OPS {
            defines.push((format!("{wide}_{op}"), format!("{wide}_avx2_{op}")));
        }
    }
    for (from, to) in &defines {
        writeln!(o, "#define {from} {to}").unwrap();
    }
    let target = if avx2 { "M31_AVX2_TARGET " } else { "" };
    for f in cloned {
        writeln!(o, "{target}{}", prototype(f)).unwrap();
    }
    for f in cloned {
        super::func::emit_one(o, m, f, sites, leaves);
        o.push('\n');
    }
    for (from, _) in &defines {
        writeln!(o, "#undef {from}").unwrap();
    }
}

pub(super) fn emit_inst(o: &mut String, dst: Value, op: SimdOp, args: &[Value], wide: bool) {
    let mut c: Vec<String> = args.iter().map(Value::to_string).collect();
    if let SimdOp::Load { bytes } | SimdOp::LoadPadded { bytes } = op {
        let ty = if bytes { "Bytes" } else { "Str" };
        let obj = format!("(const {ty} *){}", c[0]);
        c.splice(
            0..1,
            [
                format!("(const uint8_t *)(({obj})->data)"),
                format!("({obj})->len"),
            ],
        );
    }
    writeln!(
        o,
        "    {dst} = m31_simd8x{}_{}({});",
        if wide { 32 } else { 16 },
        op.name(),
        c.join(", ")
    )
    .unwrap();
}
