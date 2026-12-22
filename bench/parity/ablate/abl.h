/* Ablation overrides for a tmp copy of the C that m31c emits.
 *
 * MEASUREMENT ONLY. Nothing here ships and nothing here is safe: each knob
 * removes a check or a call the language promises, so a program built with
 * one can do undefined things a real build traps on. bench/parity/ablate.sh
 * uses it to measure an UPPER BOUND on what removing one overhead could win.
 *
 * bench/parity/ablate/_lib.sh inserts `#include "abl.h"` on the line after
 * `#include "rt.h"` in the emitted out.c, so everything rt.h declares is
 * visible here, and the macros below only rename calls that the emitted code
 * makes after this point. rt.h's own static inline helpers keep calling the
 * real functions: an override that must reach into them (rt_index_set calls
 * rt_check_mutable) replaces the helper as a whole.
 *
 * One ABL_* macro per knob, set by that knob's ABLATE_CFLAGS. The runtime
 * objects are compiled with the same flags, but they never include this
 * file, so the runtime is the real one.
 */
#ifndef ABL_H
#define ABL_H

/* nostackcheck: no stack probe at all. Upper bound for F3 (leaf probe
 * elision), which can only remove the probe from some functions. */
#ifdef ABL_NOSTACKCHECK
#define rt_stack_check() ((void)0)
#endif

/* slowcall: one extra call per emitted function, next to the probe, to a
 * function gcc may neither inline nor analyse. A known slowdown, used to
 * check that the regression guard (scripts/parity-check.sh) notices one.
 * The macro is self-referential, so the inner rt_stack_check is the real
 * call and is not expanded again. */
#ifdef ABL_SLOWCALL
__attribute__((noipa)) static void abl_slowcall(void) { __asm__ volatile(""); }
#define rt_stack_check() (rt_stack_check(), abl_slowcall())
#endif

/* slowcall2: the same with two extra calls per emitted function, the known
 * slowdown of the guard's self-test (parity-check.sh --selftest). With one
 * call, stdlib_math lands only 2% over its median x 1.10 threshold; with
 * two it lands 32% over, and fib 92% (M8T, f09ce13, measured against the
 * earlier three-run lines of ce59c6e). */
#ifdef ABL_SLOWCALL2
__attribute__((noipa)) static void abl_slowcall(void) { __asm__ volatile(""); }
#define rt_stack_check() (rt_stack_check(), abl_slowcall(), abl_slowcall())
#endif

/* inline-rc: the non-atomic retain/release fast path inlined into the
 * caller, the shape F2 proposed. Since F2 landed (bb54db1) this knob
 * duplicates the static inline fast path in runtime/rt.h, and its rc_dec call
 * resolves to that rt.h inline (whose free path is rc_dec_last in rt.c). It
 * is kept so older ablation results stay reproducible. */
#ifdef ABL_INLINE_RC
static inline void abl_rc_inc(Obj *o) {
    if (o->rc == RC_IMMORTAL) return;
    o->rc++;
}
static inline void abl_rc_dec(Obj *o) {
    long rc = o->rc;
    if (rc == RC_IMMORTAL) return;
    if (((rc - 1) & RC_COUNT) != 0) { o->rc = rc - 1; return; }
    rc_dec(o);
}
#define rc_inc(o) abl_rc_inc(o)
#define rc_dec(o) abl_rc_dec(o)
#endif

/* inline-strbyte: str.byte_at as an inline accessor in the emitted TU, with
 * the same bounds test and trap text as rt.c's rt_str_byte_at, instead of an
 * out-of-line call into the runtime per byte. Upper bound for making it a
 * static inline in rt.h, as a[i] and bytes b[i] already are. */
#ifdef ABL_INLINE_STRBYTE
static inline int64_t abl_str_byte_at(Obj *o, int64_t i) {
    const Str *s = (const Str *)o;
    if (i < 0 || i >= s->len) rt_trap("byte index out of range");
    return (unsigned char)s->data[i];
}
#define rt_str_byte_at(o, i) abl_str_byte_at((o), (i))
#endif

/* nooverflow: + - * wrap instead of trapping, and / % lose the
 * INT64_MIN / -1 test (division by zero still traps). Upper bound for
 * overflow-check elimination, a language-level item (BCE/range analysis,
 * owned by the JSON plan's JF2). */
#ifdef ABL_NOOVERFLOW
static inline int64_t abl_idiv(int64_t a, int64_t b) {
    if (b == 0) rt_trap("division by zero");
    return a / b;
}
static inline int64_t abl_irem(int64_t a, int64_t b) {
    if (b == 0) rt_trap("remainder by zero");
    return a % b;
}
#define rt_iadd(a, b) rt_wrapping_add((a), (b))
#define rt_isub(a, b) rt_wrapping_sub((a), (b))
#define rt_imul(a, b) rt_wrapping_mul((a), (b))
#define rt_idiv(a, b) abl_idiv((a), (b))
#define rt_irem(a, b) abl_irem((a), (b))
#endif

/* nobounds and nofrozen share the element accessors: rt.h's rt_index_set and
 * rt_bytes_set check both, so either knob replaces them all, and each knob
 * removes only its own check. nobounds removes the index test of every
 * inline accessor (a[i], bytes b[i], the hoisted *_at forms); it does not
 * reach str.byte_at, which is an out-of-line call into rt.c. The byte value
 * range test (0..255) is kept: it is not a bounds check.
 * nofrozen removes rt_check_mutable everywhere the emitted code calls it,
 * directly (field stores) or through an accessor. */
#if defined(ABL_NOBOUNDS) || defined(ABL_NOFROZEN)
#ifdef ABL_NOBOUNDS
#define ABL_BOUND(i, n) ((void)0)
#else
#define ABL_BOUND(i, n) do { if ((i) < 0 || (i) >= (n)) rt_trap("index out of range"); } while (0)
#endif
#ifdef ABL_NOFROZEN
#define ABL_MUT(o) ((void)(o))
#else
#define ABL_MUT(o) rt_check_mutable(o)
#endif
static inline int64_t abl_index_get(Obj *o, int64_t i) {
    bool is_list = o->ty == &rt_lst_val_type || o->ty == &rt_lst_ref_type;
    int64_t n = is_list ? ((Lst *)o)->len : ((Arr *)o)->len;
    (void)n;
    ABL_BOUND(i, n);
    int64_t *restrict data = is_list ? ((Lst *)o)->data : ((Arr *)o)->data;
    return data[i];
}
static inline void abl_index_set(Obj *o, int64_t i, int64_t v) {
    ABL_MUT(o);
    bool is_list = o->ty == &rt_lst_val_type || o->ty == &rt_lst_ref_type;
    int64_t n = is_list ? ((Lst *)o)->len : ((Arr *)o)->len;
    (void)n;
    ABL_BOUND(i, n);
    int64_t *restrict data = is_list ? ((Lst *)o)->data : ((Arr *)o)->data;
    data[i] = v;
}
static inline int64_t abl_index_get_at(int64_t ptr, int64_t len, int64_t i) {
    (void)len;
    ABL_BOUND(i, len);
    return ((int64_t *)(intptr_t)ptr)[i];
}
static inline void abl_index_set_at(Obj *o, int64_t ptr, int64_t len, int64_t i, int64_t v) {
    ABL_MUT(o);
    (void)len;
    ABL_BOUND(i, len);
    ((int64_t *)(intptr_t)ptr)[i] = v;
}
static inline int64_t abl_bytes_get(Obj *o, int64_t i) {
    Bytes *b = (Bytes *)o;
    (void)b->len;
    ABL_BOUND(i, b->len);
    uint8_t *restrict data = b->data;
    return data[i];
}
static inline void abl_bytes_set(Obj *o, int64_t i, int64_t v) {
    ABL_MUT(o);
    Bytes *b = (Bytes *)o;
    ABL_BOUND(i, b->len);
    if (v < 0 || v > 255) rt_trap("byte value out of range 0..255");
    uint8_t *restrict data = b->data;
    data[i] = (uint8_t)v;
}
static inline int64_t abl_bytes_get_at(int64_t ptr, int64_t len, int64_t i) {
    (void)len;
    ABL_BOUND(i, len);
    return ((uint8_t *)(intptr_t)ptr)[i];
}
static inline void abl_bytes_set_at(Obj *o, int64_t ptr, int64_t len, int64_t i, int64_t v) {
    ABL_MUT(o);
    (void)len;
    ABL_BOUND(i, len);
    if (v < 0 || v > 255) rt_trap("byte value out of range 0..255");
    ((uint8_t *)(intptr_t)ptr)[i] = (uint8_t)v;
}
#define rt_index_get(o, i) abl_index_get((o), (i))
#define rt_index_set(o, i, v) abl_index_set((o), (i), (v))
#define rt_index_get_at(p, n, i) abl_index_get_at((p), (n), (i))
#define rt_index_set_at(o, p, n, i, v) abl_index_set_at((o), (p), (n), (i), (v))
#define rt_bytes_get(o, i) abl_bytes_get((o), (i))
#define rt_bytes_set(o, i, v) abl_bytes_set((o), (i), (v))
#define rt_bytes_get_at(p, n, i) abl_bytes_get_at((p), (n), (i))
#define rt_bytes_set_at(o, p, n, i, v) abl_bytes_set_at((o), (p), (n), (i), (v))
#ifdef ABL_NOFROZEN
#define rt_check_mutable(o) ((void)(o))
#endif
#endif

#endif /* ABL_H */
