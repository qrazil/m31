/* resopt_res32 twin: the same Result<int, E>, E = Truncated(int) |
 * BadCode(int, int), in one of three layouts chosen with -DLAYOUT=:
 *
 *   nested32  {tag, union{ok, {etag, union{at, {at, code}}}}} = 32 bytes.
 *             What m31 emits today: the Result's tag, then E with its own
 *             tag. Returned through a hidden pointer.
 *   merged24  {tag, union{ok, at, {at, code}}} = 24 bytes: one tag space
 *             (Ok, Err.Truncated, Err.BadCode) and the widest payload.
 *             What a nested-enum tag merge would give (F4). Still memory.
 *   flat16    {int32 tag, int32 code, int64 ok-or-at} = 16 bytes, in two
 *             registers. Only possible by narrowing BadCode's second int
 *             to 32 bits, which m31 cannot express (no narrower ints); the
 *             workload's values fit, so the output is the same. An upper
 *             bound, not a layout m31 could adopt as is.
 *
 * Default nested32, the layout m31 has. take() is always noinline: inlined,
 * the layout would never reach memory and the three would time the same. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define CALLS 200000000

#define NESTED32 1
#define MERGED24 2
#define FLAT16 3
#define CAT(a, b) a##b
#define LAYOUT_ID(x) CAT(LAYOUT_, x)
#define LAYOUT_nested32 NESTED32
#define LAYOUT_merged24 MERGED24
#define LAYOUT_flat16 FLAT16
#ifndef LAYOUT
#define LAYOUT nested32
#endif
#define L LAYOUT_ID(LAYOUT)

#if L == NESTED32
typedef struct { int64_t tag; union { int64_t at; struct { int64_t at, code; } bad; } u; } Error;
typedef struct { int64_t tag; union { int64_t ok; Error err; } u; } Result;
enum { OK = 0, ERR = 1 };
enum { TRUNCATED = 0, BAD_CODE = 1 };
#define MAKE_OK(v) ((Result){ .tag = OK, .u.ok = (v) })
#define MAKE_TRUNCATED(a) ((Result){ .tag = ERR, .u.err = { .tag = TRUNCATED, .u.at = (a) } })
#define MAKE_BAD(a, c) ((Result){ .tag = ERR, .u.err = { .tag = BAD_CODE, .u.bad = { (a), (c) } } })
#define IS_OK(r) ((r).tag == OK)
#define OK_VALUE(r) ((r).u.ok)
#define IS_TRUNCATED(r) ((r).u.err.tag == TRUNCATED)
#define TRUNC_AT(r) ((r).u.err.u.at)
#define BAD_AT(r) ((r).u.err.u.bad.at)
#define BAD_CODE_OF(r) ((r).u.err.u.bad.code)
#elif L == MERGED24
typedef struct { int64_t tag; union { int64_t ok; int64_t at; struct { int64_t at, code; } bad; } u; } Result;
enum { OK = 0, ERR_TRUNCATED = 1, ERR_BAD_CODE = 2 };
#define MAKE_OK(v) ((Result){ .tag = OK, .u.ok = (v) })
#define MAKE_TRUNCATED(a) ((Result){ .tag = ERR_TRUNCATED, .u.at = (a) })
#define MAKE_BAD(a, c) ((Result){ .tag = ERR_BAD_CODE, .u.bad = { (a), (c) } })
#define IS_OK(r) ((r).tag == OK)
#define OK_VALUE(r) ((r).u.ok)
#define IS_TRUNCATED(r) ((r).tag == ERR_TRUNCATED)
#define TRUNC_AT(r) ((r).u.at)
#define BAD_AT(r) ((r).u.bad.at)
#define BAD_CODE_OF(r) ((r).u.bad.code)
#elif L == FLAT16
typedef struct { int32_t tag; int32_t code; int64_t word; } Result;
enum { OK = 0, ERR_TRUNCATED = 1, ERR_BAD_CODE = 2 };
#define MAKE_OK(v) ((Result){ OK, 0, (v) })
#define MAKE_TRUNCATED(a) ((Result){ ERR_TRUNCATED, 0, (a) })
#define MAKE_BAD(a, c) ((Result){ ERR_BAD_CODE, (int32_t)(c), (a) })
#define IS_OK(r) ((r).tag == OK)
#define OK_VALUE(r) ((r).word)
#define IS_TRUNCATED(r) ((r).tag == ERR_TRUNCATED)
#define TRUNC_AT(r) ((r).word)
#define BAD_AT(r) ((r).word)
#define BAD_CODE_OF(r) ((int64_t)(r).code)
#else
#error "LAYOUT must be nested32, merged24 or flat16"
#endif

static __attribute__((noinline)) Result take(int64_t number) {
    int64_t low = number % 1024;
    if (low == 1023) return MAKE_TRUNCATED(number);
    if (low == 511) return MAKE_BAD(number, number >> 3);
    return MAKE_OK(number & 15);
}

int main(void) {
    int64_t total = 0, truncated = 0, bad = 0, state = 1;
    for (int64_t index = 0; index < CALLS; index++) {
        state = (state * 1103515245 + 12345) & 0x7FFFFFFF;
        Result r = take(state >> 8);
        if (IS_OK(r)) total = total + OK_VALUE(r);
        else if (IS_TRUNCATED(r)) truncated = truncated + TRUNC_AT(r);
        else bad = bad + BAD_AT(r) - BAD_CODE_OF(r);
    }
    printf("%lld\n%lld\n%lld\n", (long long)total, (long long)truncated, (long long)bad);
    return 0;
}
