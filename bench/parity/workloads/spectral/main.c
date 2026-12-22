/* spectral twin: the same power method, the same loop order and the same
 * expression shapes, int64_t indices like m31's int, so the float results
 * agree bit for bit (-ffp-contract=off on both sides). m31 checks the
 * integer arithmetic in a() for overflow and every v[j] against the array's
 * bounds; C does neither. */
#include <math.h>
#include <stdint.h>
#include <stdio.h>

#define N 3000

static double a(int64_t i, int64_t j) {
    return 1.0 / (double)((i + j) * (i + j + 1) / 2 + i + 1);
}

static void times(const double *v, double *out) {
    for (int64_t i = 0; i < N; i++) {
        double sum = 0.0;
        for (int64_t j = 0; j < N; j++) sum = sum + a(i, j) * v[j];
        out[i] = sum;
    }
}

static void times_transposed(const double *v, double *out) {
    for (int64_t i = 0; i < N; i++) {
        double sum = 0.0;
        for (int64_t j = 0; j < N; j++) sum = sum + a(j, i) * v[j];
        out[i] = sum;
    }
}

static void times_ata(const double *v, double *out, double *scratch) {
    times(v, scratch);
    times_transposed(scratch, out);
}

static double u[N], v[N], scratch[N];

int main(void) {
    for (int i = 0; i < N; i++) u[i] = 1.0;
    for (int round = 0; round < 10; round++) {
        times_ata(u, v, scratch);
        times_ata(v, u, scratch);
    }
    double vbv = 0.0, vv = 0.0;
    for (int i = 0; i < N; i++) {
        vbv = vbv + u[i] * v[i];
        vv = vv + v[i] * v[i];
    }
    printf("%.9f\n", sqrt(vbv / vv));
    return 0;
}
