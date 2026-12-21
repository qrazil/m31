/* stdlib_format: the benchmark repo's stdlib-format C twin, unchanged but for this line. */
/* stdlib-format in C: snprintf("%.3f") and snprintf("%ld") through stdio
 * with a 64 KiB buffer to /dev/null (or argv[1]). Thousands grouping is
 * hand-written: printf's ' flag needs a locale, which is not portable. */
#include <stdio.h>
#include <string.h>

#define RECORD_COUNT 2000000
#define LCG_MOD 2147483647L
#define LCG_MUL 48271L
#define MODULUS 1000000007L

static long state = 42;
static long next(void) {
    state = state * LCG_MUL % LCG_MOD;
    return state;
}

/* n with a comma between every three digits; returns the length. */
static int group_digits(long n, char *out) {
    char digits[24];
    int len = snprintf(digits, sizeof digits, "%ld", n);
    int sign = digits[0] == '-';
    int body = len - sign, o = 0;
    if (sign) out[o++] = '-';
    for (int i = 0; i < body; i++) {
        if (i > 0 && (body - i) % 3 == 0) out[o++] = ',';
        out[o++] = digits[sign + i];
    }
    out[o] = '\0';
    return o;
}

int main(int argc, char **argv) {
    FILE *out = fopen(argc > 1 ? argv[1] : "/dev/null", "w");
    if (out == NULL) { perror("format"); return 1; }
    setvbuf(out, NULL, _IOFBF, 65536);
    long powers[11] = {1};
    for (int d = 0; d < 10; d++) powers[d + 1] = powers[d] * 10;

    long total = 0, hash = 0;
    char fixed[64], grouped[32];
    for (long index = 0; index < RECORD_COUNT; index++) {
        long k = index % 2 == 0 ? next() % 2000000001 - 1000000000 : next() % 2001 - 1000;
        double x = (double)k / 1000.0 + 0.0002;
        long n = next() % powers[1 + next() % 10];
        if (next() % 2 == 0) n = 0 - n;
        int fixed_len = snprintf(fixed, sizeof fixed, "%.3f", x);
        int grouped_len = group_digits(n, grouped);
        fputs(fixed, out);
        fputs("\t", out);
        fputs(grouped, out);
        fputs("\n", out);
        total += fixed_len + grouped_len + 2;
        hash = (hash * 31 + fixed[fixed_len - 1] * 7 + grouped[grouped_len - 1]
                + grouped_len * 131) % MODULUS;
    }
    if (fclose(out) != 0) { perror("format"); return 1; }
    printf("%ld %ld\n", total, hash);
    return 0;
}
