//! `simd8x16` in C: the prelude of helpers and the calls of them
//! (docs/simd-decision.md, "Lowerings"). The prelude is written only into a
//! program that uses the type, and its text never depends on the program.

use std::fmt::Write;

use crate::middle::ir::{IrTy, Module, SimdOp, Value};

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
/* ---- end simd8x16 ----------------------------------------------------- */

"##;

/// Whether any function holds a vector, which every operation produces or
/// takes, so a program using the type cannot miss it.
pub(super) fn emit_prelude_if_used(o: &mut String, m: &Module) {
    let used = m
        .funcs
        .iter()
        .any(|f| f.ret == Some(IrTy::Simd) || f.types.contains(&IrTy::Simd));
    if used {
        o.push_str(PRELUDE);
    }
}

pub(super) fn emit_inst(o: &mut String, dst: Value, op: SimdOp, args: &[Value]) {
    let mut c: Vec<String> = args.iter().map(Value::to_string).collect();
    if let SimdOp::Load { bytes } | SimdOp::LoadPadded { bytes } = op {
        let obj = &c[0];
        let span = if bytes {
            [
                format!("rt_bytes_ptr({obj})"),
                format!("rt_bytes_len({obj})"),
            ]
        } else {
            [
                format!("(const uint8_t *)((const Str *){obj})->data"),
                format!("rt_len({obj})"),
            ]
        };
        c.splice(0..1, span);
    }
    writeln!(
        o,
        "    {dst} = m31_simd8x16_{}({});",
        op.name(),
        c.join(", ")
    )
    .unwrap();
}
