/* What an allocation and a free cost, through the two functions emitted code
 * calls: rt_alloc and rc_free. Linked with runtime/rt.c, built once with our
 * allocator and once with -DRT_ALLOC_GLIBC=1 (bench/alloc/run.sh).
 *
 *     alloc CASE      prints ns per object, an allocation and a free together
 *
 * Cases (sizes include the 8-byte object header):
 *   pair     24 bytes, freed at once
 *   middle   1000 bytes, freed at once
 *   large    64 KB, every 4 KB written once, freed at once
 *   batch    1000 objects of 24 bytes, then all freed in order
 *   build    1 000 000 objects of 24 bytes, then all freed in order
 *   shuffle  100 000 live objects of 16 to 256 bytes, one at random replaced
 *   remote   batches of 1000 objects made on one thread, freed on another */
#include "rt.h"

#include <pthread.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec * 1e9 + (double)t.tv_nsec;
}

static void pair(long n, size_t size) {
    for (long i = 0; i < n; i++) rc_free(rt_alloc(size, &rt_str_type));
}

static void large(long n) {
    for (long i = 0; i < n; i++) {
        Obj *o = rt_alloc(65536, &rt_str_type);
        for (size_t at = 4096; at < 65536; at += 4096) ((volatile char *)o)[at] = 1;
        rc_free(o);
    }
}

static void batch(long n, long size) {
    Obj **o = malloc((size_t)size * sizeof *o);
    for (long i = 0; i < n; i += size) {
        for (long k = 0; k < size; k++) o[k] = rt_alloc(24, &rt_str_type);
        for (long k = 0; k < size; k++) rc_free(o[k]);
    }
    free(o);
}

static void shuffle(long n) {
    enum { LIVE = 100000 };
    Obj **o = calloc(LIVE, sizeof *o);
    uint64_t s = 88172645463325252u;
    for (long i = 0; i < n; i++) {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        long k = (long)(s % LIVE);
        if (o[k] != NULL) rc_free(o[k]);
        o[k] = rt_alloc(16 + (s >> 32) % 241, &rt_str_type);
    }
    for (long k = 0; k < LIVE; k++) {
        if (o[k] != NULL) rc_free(o[k]);
    }
    free(o);
}

/* A slot between the two threads of `remote`. */
enum { REMOTE = 1000, SLOTS = 8 };
static Obj *slots[SLOTS][REMOTE];
static long made, freed;

static void *remote_free(void *arg) {
    long batches = *(long *)arg;
    for (long b = 0; b < batches; b++) {
        while (__atomic_load_n(&made, __ATOMIC_ACQUIRE) <= b) sched_yield();
        for (long k = 0; k < REMOTE; k++) rc_free(slots[b % SLOTS][k]);
        __atomic_store_n(&freed, b + 1, __ATOMIC_RELEASE);
    }
    return NULL;
}

static void remote(long n) {
    long batches = n / REMOTE;
    pthread_t t;
    if (pthread_create(&t, NULL, remote_free, &batches) != 0) abort();
    for (long b = 0; b < batches; b++) {
        while (b - __atomic_load_n(&freed, __ATOMIC_ACQUIRE) >= SLOTS) sched_yield();
        for (long k = 0; k < REMOTE; k++) slots[b % SLOTS][k] = rt_alloc(24, &rt_str_type);
        __atomic_store_n(&made, b + 1, __ATOMIC_RELEASE);
    }
    pthread_join(t, NULL);
}

int main(int argc, char **argv) {
    const char *c = argc > 1 ? argv[1] : "";
    /* The time unused memory is kept, in milliseconds. */
    if (argc > 2) rt_memory_return_default((uint32_t)atoi(argv[2]));
    long n = 20000000;
    double t = now();
    if (strcmp(c, "pair") == 0) pair(n *= 5, 24);
    else if (strcmp(c, "middle") == 0) pair(n *= 2, 1000);
    else if (strcmp(c, "large") == 0) large(n /= 100);
    else if (strcmp(c, "batch") == 0) batch(n *= 2, 1000);
    else if (strcmp(c, "build") == 0) batch(n, 1000000);
    else if (strcmp(c, "shuffle") == 0) shuffle(n);
    else if (strcmp(c, "remote") == 0) remote(n);
    else return 2;
    printf("%.2f\n", (now() - t) / (double)n);
    return 0;
}
