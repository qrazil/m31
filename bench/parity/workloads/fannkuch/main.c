/* fannkuch twin: the Benchmarks Game fannkuch-redux, the plain sequential
 * version, int64_t everywhere like m31's int. The same permutation order
 * (the count[] odometer), the same flip loop and the same checksum, so the
 * two print the same numbers. Three rounds of n = 10 (one is ~0.15 s of C,
 * too short to time; n = 11 is ~11x longer), checksums summed. m31 checks every a[i] against its bounds and
 * every + and - for overflow; C does neither. */
#include <stdint.h>
#include <stdio.h>

#define N 10
#define ROUNDS 3

static void fannkuch(int64_t *checksum_out, int64_t *max_out) {
    int64_t perm[N], perm1[N], count[N];
    int64_t max_flips = 0, checksum = 0, perm_count = 0;
    int64_t r = N;
    for (int64_t i = 0; i < N; i++) perm1[i] = i;
    for (;;) {
        while (r != 1) {
            count[r - 1] = r;
            r = r - 1;
        }
        for (int64_t i = 0; i < N; i++) perm[i] = perm1[i];
        int64_t flips = 0;
        int64_t k = perm[0];
        while (k != 0) {
            int64_t lo = 0, hi = k;
            while (lo < hi) {
                int64_t t = perm[lo];
                perm[lo] = perm[hi];
                perm[hi] = t;
                lo = lo + 1;
                hi = hi - 1;
            }
            flips = flips + 1;
            k = perm[0];
        }
        if (flips > max_flips) max_flips = flips;
        if (perm_count % 2 == 0) checksum = checksum + flips;
        else checksum = checksum - flips;
        for (;;) {
            if (r == N) {
                *checksum_out = checksum;
                *max_out = max_flips;
                return;
            }
            int64_t perm0 = perm1[0];
            for (int64_t i = 0; i < r; i++) perm1[i] = perm1[i + 1];
            perm1[r] = perm0;
            count[r] = count[r] - 1;
            if (count[r] > 0) break;
            r = r + 1;
        }
        perm_count = perm_count + 1;
    }
}

int main(void) {
    int64_t total = 0, checksum = 0, max_flips = 0;
    for (int round = 0; round < ROUNDS; round++) {
        fannkuch(&checksum, &max_flips);
        total = total + checksum;
    }
    printf("%lld\n%lld\n", (long long)total, (long long)max_flips);
    return 0;
}
