/* stdlib-math in C: libm (glibc) for every function. */
#include <math.h>
#include <stdio.h>

#define N 6000000
#define LCG_MOD 2147483647L
#define LCG_MUL 48271L

int main(void) {
    long state = 42;
    double sum = 0.0;
    for (long i = 0; i < N; i++) {
        state = state * LCG_MUL % LCG_MOD;
        double a = (double)state / (double)LCG_MOD;
        state = state * LCG_MUL % LCG_MOD;
        double b = (double)state / (double)LCG_MOD;
        double x = a * 2.8 - 1.4;
        double y = b * 10.0 - 5.0;
        double z = a * 1000.0 + 0.001;
        double p = 1.0 + b * 9.0;
        double q = a * 6.0 - 3.0;
        double t = sin(x) + cos(y) + tan(x) + exp(y) + log(z) + pow(p, q)
                 + atan2(y, x) + sqrt(z) + hypot(x, y) + cbrt(y);
        sum = sum + t;
    }
    printf("%.4f\n", sum);
    return 0;
}
