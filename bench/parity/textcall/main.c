/* The C twin of textcall/main.m31: the same inputs (the same LCG draws in
 * the same order) and the same checksums, over the C the stdlib_text and
 * stdlib_format twins use: tolower and toupper per byte on a malloc'd copy,
 * strtok_r into a malloc'd array of malloc'd words, snprintf("%.3f"), the
 * hand-written grouping over snprintf("%ld"), snprintf("%ld") into a
 * malloc'd string, and fputs into a 64 KiB stdio buffer on /dev/null. Every
 * function that answers a string answers a fresh heap copy, as m31's do, and
 * frees it after the checksum. The *_utf8 rows have no C twin (C's tolower
 * is ASCII only); their draws are still made, so the inputs agree. */
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static long state = 42;
static long next(void) {
    state = state * 48271 % 2147483647;
    return state;
}

static long now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000000000L + t.tv_nsec;
}

static void report(const char *name, long started, long calls, long sum) {
    long elapsed = now_ns() - started;
    printf("%s %.2f %ld\n", name, (double)elapsed / (double)calls, sum);
}

static long checksum(const char *s, size_t n) {
    return n == 0 ? 0 : (long)n * 31 + (unsigned char)s[n - 1];
}

static char *copy_case(const char *s, int upper) {
    size_t n = strlen(s);
    char *out = malloc(n + 1);
    for (size_t i = 0; i < n; i++)
        out[i] = (char)(upper ? toupper((unsigned char)s[i]) : tolower((unsigned char)s[i]));
    out[n] = '\0';
    return out;
}

static char *group_digits(long n) {
    char digits[24], out[32];
    int len = snprintf(digits, sizeof digits, "%ld", n);
    int sign = digits[0] == '-';
    int body = len - sign, o = 0;
    if (sign) out[o++] = '-';
    for (int i = 0; i < body; i++) {
        if (i > 0 && (body - i) % 3 == 0) out[o++] = ',';
        out[o++] = digits[sign + i];
    }
    out[o] = '\0';
    return strdup(out);
}

#define LINE_CALLS 200000
#define CALLS 2000000

int main(void) {
    char vocab[1000][10];
    for (int w = 0; w < 1000; w++) {
        long size = 2 + next() % 8;
        for (long k = 0; k < size; k++) {
            long c = next() % 52;
            vocab[w][k] = (char)(c < 26 ? 97 + c : 65 + c - 26);
        }
        vocab[w][size] = '\0';
    }
    const char *seps[] = {" ", "  ", "\t", " \t "};
    static char lines[1024][256];
    for (int l = 0; l < 1024; l++) {
        long tokens = 8 + next() % 8;
        size_t len = 0;
        for (long j = 0; j < tokens; j++) {
            if (j > 0) {
                const char *sep = seps[next() % 4];
                memcpy(lines[l] + len, sep, strlen(sep));
                len += strlen(sep);
            }
            const char *word = vocab[next() % 1000];
            char number[24];
            if (next() % 5 == 0) {
                snprintf(number, sizeof number, "%ld", next() % 2000001 - 1000000);
                word = number;
            }
            memcpy(lines[l] + len, word, strlen(word));
            len += strlen(word);
            if (j % 4 == 1) next(); /* the *_utf8 line's draw */
        }
        lines[l][len] = '\0';
    }
    long powers[11] = {1};
    for (int d = 0; d < 10; d++) powers[d + 1] = powers[d] * 10;
    double floats[1024];
    long ints[1024];
    for (int index = 0; index < 1024; index++) {
        long k = index % 2 == 0 ? next() % 2000000001 - 1000000000 : next() % 2001 - 1000;
        floats[index] = (double)k / 1000.0 + 0.0002;
        long n = next() % powers[1 + next() % 10];
        if (next() % 2 == 0) n = 0 - n;
        ints[index] = n;
    }
    char int_texts[1024][24];
    for (int i = 0; i < 1024; i++) snprintf(int_texts[i], sizeof int_texts[i], "%ld", ints[i]);

    FILE *out = fopen("/dev/null", "w");
    if (out == NULL) return 1;
    setvbuf(out, NULL, _IOFBF, 65536);
    for (int pass = 0; pass < 2; pass++) {
        long started = now_ns(), sum = 0;
        for (long i = 0; i < LINE_CALLS; i++) {
            char *s = copy_case(lines[i & 1023], 0);
            sum += checksum(s, strlen(s));
            free(s);
        }
        if (pass == 1) report("lower", started, LINE_CALLS, sum);
        started = now_ns(), sum = 0;
        for (long i = 0; i < LINE_CALLS; i++) {
            char *s = copy_case(lines[i & 1023], 1);
            sum += checksum(s, strlen(s));
            free(s);
        }
        if (pass == 1) report("upper", started, LINE_CALLS, sum);
        started = now_ns(), sum = 0;
        for (long i = 0; i < LINE_CALLS; i++) {
            char line[256], *save, **words = malloc(16 * sizeof *words);
            int count = 0;
            strcpy(line, lines[i & 1023]);
            for (char *tok = strtok_r(line, " \t\n\r\f\v", &save); tok != NULL;
                 tok = strtok_r(NULL, " \t\n\r\f\v", &save))
                words[count++] = strdup(tok);
            sum += count * 7 + checksum(words[count - 1], strlen(words[count - 1]));
            for (int k = 0; k < count; k++) free(words[k]);
            free(words);
        }
        if (pass == 1) report("split_whitespace", started, LINE_CALLS, sum);
        started = now_ns(), sum = 0;
        for (long i = 0; i < CALLS; i++) {
            char buf[64];
            int n = snprintf(buf, sizeof buf, "%.3f", floats[i & 1023]);
            char *s = strdup(buf);
            sum += checksum(s, (size_t)n);
            free(s);
        }
        if (pass == 1) report("to_fixed", started, CALLS, sum);
        started = now_ns(), sum = 0;
        for (long i = 0; i < CALLS; i++) {
            char *s = group_digits(ints[i & 1023]);
            sum += checksum(s, strlen(s));
            free(s);
        }
        if (pass == 1) report("group_digits", started, CALLS, sum);
        started = now_ns(), sum = 0;
        for (long i = 0; i < CALLS; i++) {
            char buf[24];
            int n = snprintf(buf, sizeof buf, "%ld", ints[i & 1023]);
            char *s = strdup(buf);
            sum += checksum(s, (size_t)n);
            free(s);
        }
        if (pass == 1) report("int_to_str", started, CALLS, sum);
        started = now_ns(), sum = 0;
        for (long i = 0; i < CALLS; i++) {
            const char *s = int_texts[i & 1023];
            fputs(s, out);
            sum += (long)strlen(s);
        }
        if (pass == 1) report("put", started, CALLS, sum);
    }
    fclose(out);
    return 0;
}
