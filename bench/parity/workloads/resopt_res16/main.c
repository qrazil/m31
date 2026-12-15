/* resopt_res16 twin: a {tag, payload} struct returned by value, 16 bytes in
 * rax:rdx like m31's Result<int, E> for a payload-free E. The payload is the
 * Ok value or the error code. Same LCG, same 300000000 calls.
 *
 * take() is noinline by default, as gcc leaves m31's take() out of line;
 * -DALLOW_INLINE=1 lets gcc inline it (see c_variants, and resopt_opt_int). */
#include <stdint.h>
#include <stdio.h>

#define CALLS 300000000

#if defined(ALLOW_INLINE) && ALLOW_INLINE
#define CALL static
#else
#define CALL static __attribute__((noinline))
#endif

enum { OK = 0, ERR = 1 };
enum { TRUNCATED = 0, BAD_CODE = 1 };
typedef struct { int64_t tag; int64_t payload; } Result;

CALL Result take(int64_t number) {
    int64_t low = number % 1024;
    if (low == 1023) return (Result){ ERR, TRUNCATED };
    if (low == 511) return (Result){ ERR, BAD_CODE };
    return (Result){ OK, number & 15 };
}

int main(void) {
    int64_t total = 0, truncated = 0, bad = 0, state = 1;
    for (int64_t index = 0; index < CALLS; index++) {
        state = (state * 1103515245 + 12345) & 0x7FFFFFFF;
        Result r = take(state >> 8);
        if (r.tag == OK) total = total + r.payload;
        else if (r.payload == TRUNCATED) truncated = truncated + 1;
        else bad = bad + 1;
    }
    printf("%lld\n%lld\n%lld\n", (long long)total, (long long)truncated, (long long)bad);
    return 0;
}
