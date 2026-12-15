/* resopt_opt_int twin: optional int as a {bool, int64_t} struct returned by
 * value -- 16 bytes in rax:rdx, the same size and ABI as m31's value-enum
 * Option<int>. Same LCG, same 200000000 calls.
 *
 * half() is noinline by default because gcc keeps m31's half() out of line
 * (objdump of the m31 build: `call fn_main____half` in the loop), so the
 * default pair compares the same call against the same call and the
 * difference is m31's own cost per call. -DALLOW_INLINE=1 lets gcc inline
 * it, which is what plain C gets; the gap between the two variants is what
 * inlining is worth (see c_variants). */
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>

#define CALLS 200000000

#if defined(ALLOW_INLINE) && ALLOW_INLINE
#define CALL static
#else
#define CALL static __attribute__((noinline))
#endif

typedef struct { bool some; int64_t value; } OptInt;

CALL OptInt half(int64_t number) {
    if (number % 2 == 0) return (OptInt){ true, number / 2 };
    return (OptInt){ false, 0 };
}

int main(void) {
    int64_t total = 0, nones = 0, state = 1;
    for (int64_t index = 0; index < CALLS; index++) {
        state = (state * 1103515245 + 12345) & 0x7FFFFFFF;
        OptInt o = half(state >> 16);
        if (o.some) total = total + o.value;
        else nones = nones + 1;
    }
    printf("%lld\n%lld\n", (long long)total, (long long)nones);
    return 0;
}
