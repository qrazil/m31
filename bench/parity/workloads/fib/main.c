/* fib twin: the same naive recursion, twenty rounds of fib(35) by default
 * (`fib N` runs N), int64_t like m31's int. Plain `+`: fib(35) is far from
 * overflow, so m31's overflow check never fires and costs only its branch.
 *
 * `depth` is volatile so gcc cannot prove fib(35) loop-invariant and compute
 * it once: m31's fib is never hoisted (its stack probe is a call into the
 * runtime), so the twin must do the same rounds of work. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

static int64_t fib(int64_t n) {
    if (n < 2) return n;
    return fib(n - 1) + fib(n - 2);
}

int main(int argc, char **argv) {
    volatile int64_t depth = 35;
    int64_t rounds = argc > 1 ? atoll(argv[1]) : 20;
    int64_t total = 0;
    for (int64_t round = 0; round < rounds; round++) total += fib(depth);
    printf("%lld\n", (long long)total);
    return 0;
}
