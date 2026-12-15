/* resopt_opt_str twin: an optional string is a pointer or NULL. The strings
 * are static {length, bytes} records, as an m31 str literal is an immortal
 * object carrying its length, so size() is a load on both sides. Same LCG,
 * same 160000000 calls.
 *
 * name() is noinline by default, as gcc leaves m31's name() out of line;
 * -DALLOW_INLINE=1 lets gcc inline it (see c_variants). m31 allocates a
 * boxed Option for every Some; C allocates nothing -- that is the gap. */
#include <stdint.h>
#include <stdio.h>

#define CALLS 160000000

#if defined(ALLOW_INLINE) && ALLOW_INLINE
#define CALL static
#else
#define CALL static __attribute__((noinline))
#endif

typedef struct { int64_t len; const char *data; } Str;
#define S(lit) { sizeof(lit) - 1, lit }
static const Str NAMES[8] = { S(""), S("one"), S("two"), S("three"), S("four"), S("five"), S("six"), S("seven") };

CALL const Str *name(int64_t number) {
    int64_t slot = number % 8;
    if (slot == 0) return NULL;
    return &NAMES[slot];
}

int main(void) {
    int64_t total = 0, nones = 0, state = 1;
    for (int64_t index = 0; index < CALLS; index++) {
        state = (state * 1103515245 + 12345) & 0x7FFFFFFF;
        const Str *text = name(state >> 16);
        if (text != NULL) total = total + text->len;
        else nones = nones + 1;
    }
    printf("%lld\n%lld\n", (long long)total, (long long)nones);
    return 0;
}
