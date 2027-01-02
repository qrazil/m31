/* The C twin of maploop/main.m31: the same tables as runtime/rt.c builds
 * (24-byte slots of key, value, and state beside the second word; the splitmix64
 * finaliser; linear probing; growth at 70 % by four below 32 slots and by two
 * from there, from 8), filled with the same keys in the same order, and plain
 * loops over the slots. The ordered table is filled from the front.
 *
 * As in m31, the walks are functions of their own, sums check for overflow,
 * and nothing is known about the table when a walk begins. There are no
 * keys_* rows. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

#define LARGE 1048576
#define LARGE_ROUNDS 20
#define SMALL_ROUNDS 10000000

typedef struct { int64_t k, v; uint64_t state : 8, vt : 56; } Slot;
typedef struct { int64_t cap, len; Slot *slots; } Map;

static uint64_t hash_int(int64_t x) {
    uint64_t z = (uint64_t)x + 0x9e3779b97f4a7c15ULL;
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ULL;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebULL;
    return z ^ (z >> 31);
}

static Slot *find(const Map *m, int64_t k) {
    int64_t mask = m->cap - 1;
    int64_t i = (int64_t)(hash_int(k) & (uint64_t)mask);
    while (m->slots[i].state && m->slots[i].k != k) i = (i + 1) & mask;
    return &m->slots[i];
}

static Slot *table(int64_t cap) {
    Slot *slots = calloc((size_t)cap, sizeof(Slot));
    if (slots == NULL) abort();
    return slots;
}

static void set(Map *m, int64_t k, int64_t v) {
    if ((m->len + 1) * 10 >= m->cap * 7) {
        Map old = *m;
        m->cap = old.cap == 0 ? 8 : old.cap < 32 ? old.cap * 4 : old.cap * 2;
        m->slots = table(m->cap);
        for (int64_t i = 0; i < old.cap; i++)
            if (old.slots[i].state) *find(m, old.slots[i].k) = old.slots[i];
        free(old.slots);
    }
    Slot *s = find(m, k);
    if (!s->state) m->len++;
    *s = (Slot){ k, v, 1, 0 };
}

static inline int64_t add(int64_t a, int64_t b) {
    int64_t sum;
    if (__builtin_add_overflow(a, b, &sum)) abort();
    return sum;
}

__attribute__((noinline)) static int64_t loop(Map *m, int64_t rounds) {
    int64_t sum = 0;
    for (int64_t round = 0; round < rounds; round++)
        for (int64_t i = 0; i < m->cap; i++)
            if (m->slots[i].state) sum = add(add(sum, m->slots[i].k), m->slots[i].v);
    return sum;
}

__attribute__((noinline)) static int64_t replace(Map *m, int64_t rounds) {
    int64_t sum = 0;
    for (int64_t round = 0; round < rounds; round++)
        for (int64_t i = 0; i < m->cap; i++)
            if (m->slots[i].state) {
                int64_t k = m->slots[i].k, v = m->slots[i].v;
                sum = add(add(sum, k), v);
                set(m, k, v ^ 1);
            }
    return sum;
}

static int64_t now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000000000LL + t.tv_nsec;
}

static void report(const char *name, const char *suffix, int64_t started, int64_t entries,
                   int64_t sum) {
    printf("%s_%s %.3f %lld\n", name, suffix, (double)(now_ns() - started) / (double)entries,
           (long long)sum);
}

static void run(const char *suffix, int64_t size, int64_t rounds) {
    Map plain = { 0, 0, NULL };
    Map ordered = { 0, 0, table(size) };
    int64_t state = 42;
    for (int64_t i = 0; i < size; i++) {
        state = state * 48271 % 2147483647;
        set(&plain, state, i);
        ordered.slots[ordered.cap++] = (Slot){ state, i, 1, 0 };
    }
    int64_t entries = plain.len * rounds;
    int64_t sum = loop(&plain, 1);
    int64_t started = now_ns();
    sum = loop(&plain, rounds);
    report("loop", suffix, started, entries, sum);
    replace(&plain, 2);
    started = now_ns();
    sum = replace(&plain, rounds);
    report("replace", suffix, started, entries, sum);
    loop(&ordered, 1);
    started = now_ns();
    sum = loop(&ordered, rounds);
    report("ordered", suffix, started, entries, sum);
    free(plain.slots);
    free(ordered.slots);
}

int main(void) {
    run("1m", LARGE, LARGE_ROUNDS);
    run("3", 3, SMALL_ROUNDS);
    return 0;
}
