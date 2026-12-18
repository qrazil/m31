/* Per-call cost of libm, the twin of main.m31 (docs/c-parity.md, S1). */
#include <math.h>
#include <stdio.h>
#include <time.h>

#define CALLS 2000000L
static double unit[1024];

static long now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1000000000L + ts.tv_nsec;
}

static void report(const char *name, long started, double sum) {
    long elapsed = now() - started;
    printf("%s %.2f %.6f\n", name, (double)elapsed / (double)CALLS, sum);
}

#define LOOP(name, expr)                                    \
    do {                                                    \
        long t = now();                                     \
        double s = 0.0;                                     \
        for (long i = 0; i < CALLS; i++) s = s + (expr);    \
        if (pass == 1) report(name, t, s);                  \
    } while (0)

int main(void) {
    long state = 42;
    for (int i = 0; i < 1024; i++) {
        state = state * 48271 % 2147483647;
        unit[i] = (double)state / 2147483647.0;
    }
    for (int pass = 0; pass < 2; pass++) {
        LOOP("sqrt", sqrt(unit[i & 1023] * 1000.0 + 0.001));
        LOOP("floor", floor(unit[i & 1023] * 200.0 - 100.0));
        LOOP("round", round(unit[i & 1023] * 200.0 - 100.0));
        LOOP("exp", exp(unit[i & 1023] * 10.0 - 5.0));
        LOOP("log", log(unit[i & 1023] * 1000.0 + 0.001));
        LOOP("pow", pow(1.0 + unit[i & 1023] * 9.0, unit[(i + 7) & 1023] * 6.0 - 3.0));
        LOOP("sin", sin(unit[i & 1023] * 2.8 - 1.4));
        LOOP("cos", cos(unit[i & 1023] * 10.0 - 5.0));
        LOOP("tan", tan(unit[i & 1023] * 2.8 - 1.4));
        LOOP("hypot", hypot(unit[i & 1023] * 2.8 - 1.4, unit[(i + 7) & 1023] * 10.0 - 5.0));
        LOOP("atan2", atan2(unit[(i + 7) & 1023] * 10.0 - 5.0, unit[i & 1023] * 2.8 - 1.4));
        LOOP("cbrt", cbrt(unit[i & 1023] * 10.0 - 5.0));
    }
    return 0;
}
