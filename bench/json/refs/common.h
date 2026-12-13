/* Shared by the C and C++ reference drivers: the protocol run.py expects.
 *
 *   DRIVER --bench FILE ITERS   CHECK line, then RESULT op median_ns min_ns
 *   DRIVER --emit FILE          the stringify output of the parsed document
 *
 * The checksum is bench.m31's: every value is a node (keys are not), ints and
 * float bit patterns summed modulo 2^64, strbytes the UTF-8 length of every
 * string value and every key. Printed as signed 64-bit, as m31 prints int. */
#ifndef BENCH_JSON_COMMON_H
#define BENCH_JSON_COMMON_H
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef struct {
    uint64_t nodes, ints, floatbits, strbytes;
} checksum_t;

static inline int64_t now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000LL + t.tv_nsec;
}

static inline uint64_t double_bits(double d) {
    uint64_t b;
    memcpy(&b, &d, sizeof b);
    return b;
}

static char *read_file(const char *path, size_t *len) {
    FILE *f = fopen(path, "rb");
    if (!f) {
        perror(path);
        exit(2);
    }
    fseek(f, 0, SEEK_END);
    long n = ftell(f);
    fseek(f, 0, SEEK_SET);
    char *buf = (char *)malloc((size_t)n + 1);
    if (fread(buf, 1, (size_t)n, f) != (size_t)n) {
        perror(path);
        exit(2);
    }
    buf[n] = 0;
    fclose(f);
    *len = (size_t)n;
    return buf;
}

static int cmp_i64(const void *a, const void *b) {
    int64_t x = *(const int64_t *)a, y = *(const int64_t *)b;
    return (x > y) - (x < y);
}

// Median (the upper one for an even count, as bench.m31) and minimum.
static void result(const char *op, int64_t *samples, int n) {
    int64_t *s = (int64_t *)malloc(sizeof(int64_t) * (size_t)n);
    memcpy(s, samples, sizeof(int64_t) * (size_t)n);
    qsort(s, (size_t)n, sizeof(int64_t), cmp_i64);
    printf("RESULT %s %lld %lld\n", op, (long long)s[n / 2], (long long)s[0]);
    free(s);
}

static void print_check(const checksum_t *c) {
    printf("CHECK %lld %lld %lld %lld\n", (long long)(int64_t)c->nodes, (long long)(int64_t)c->ints,
           (long long)(int64_t)c->floatbits, (long long)(int64_t)c->strbytes);
}

static int usage(void) {
    fprintf(stderr, "usage: DRIVER --bench FILE ITERS | --emit FILE\n");
    return 2;
}
#endif
