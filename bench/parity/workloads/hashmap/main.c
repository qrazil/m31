/* hashmap twin: the same keys, rounds and lookups against a C copy of the
 * m31 runtime's int map (runtime/rt.c, "map"): 24-byte slots {k, v, state}
 * in one calloc'd table, the splitmix64 finaliser as the hash, linear
 * probing, rehash before insert once (used + 1) * 10 >= cap * 7, doubling
 * from 8. Same table, same probe sequence, same growth.
 *
 * What it leaves out is m31's overhead, which is what is measured: every
 * call goes through the runtime TU (not inlinable), set checks the map is
 * mutable and takes the reentrancy guard, and `match (m.get(k))` is
 * compiled to rt_map_has then rt_map_get -- two probes for a hit, where
 * this twin's get() probes once. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define KEYS 500000
#define ROUNDS 8

enum { SLOT_EMPTY = 0, SLOT_FULL = 1 };
typedef struct { int64_t k, v; uint8_t state; } Slot;
typedef struct { Slot *slots; int64_t cap, len, used; } Map;

static uint64_t hash_int(int64_t x) {
    uint64_t z = (uint64_t)x + 0x9e3779b97f4a7c15ULL;
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ULL;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebULL;
    return z ^ (z >> 31);
}

static int64_t probe(const Map *m, int64_t k, int *found) {
    int64_t mask = m->cap - 1;
    int64_t i = (int64_t)(hash_int(k) & (uint64_t)mask);
    for (;;) {
        if (m->slots[i].state == SLOT_EMPTY) { *found = 0; return i; }
        if (m->slots[i].k == k) { *found = 1; return i; }
        i = (i + 1) & mask;
    }
}

static void rehash(Map *m, int64_t cap) {
    Slot *old = m->slots;
    int64_t oldcap = m->cap;
    m->slots = calloc((size_t)cap, sizeof(Slot));
    if (m->slots == NULL) abort();
    m->cap = cap;
    m->used = m->len;
    for (int64_t i = 0; i < oldcap; i++) {
        if (old[i].state != SLOT_FULL) continue;
        int found;
        m->slots[probe(m, old[i].k, &found)] = old[i];
    }
    free(old);
}

static void set(Map *m, int64_t k, int64_t v) {
    if (m->cap == 0) rehash(m, 8);
    else if ((m->used + 1) * 10 >= m->cap * 7) rehash(m, m->cap * 2);
    int found;
    int64_t i = probe(m, k, &found);
    if (found) { m->slots[i].v = v; return; }
    if (m->slots[i].state == SLOT_EMPTY) m->used++;
    m->slots[i].state = SLOT_FULL;
    m->slots[i].k = k;
    m->slots[i].v = v;
    m->len++;
}

static int get(const Map *m, int64_t k, int64_t *v) {
    if (m->cap == 0) return 0;
    int found;
    int64_t i = probe(m, k, &found);
    if (found) *v = m->slots[i].v;
    return found;
}

static int64_t next(int64_t state) {
    return (int64_t)((uint64_t)state * 6364136223846793005ULL + 1442695040888963407ULL);
}

int main(void) {
    int64_t hits = 0, misses = 0, sum = 0;
    for (int64_t round = 0; round < ROUNDS; round++) {
        Map m = { NULL, 0, 0, 0 };
        int64_t state = round;
        for (int64_t i = 0; i < KEYS; i++) {
            state = next(state);
            set(&m, state, i);
        }
        state = round;
        for (int64_t i = 0; i < KEYS; i++) {
            int64_t v;
            state = next(state);
            if (get(&m, state, &v)) { hits++; sum += v; } else misses++;
            if (get(&m, state ^ 0x5555, &v)) { hits++; sum += v; } else misses++;
        }
        sum = sum + m.len;
        free(m.slots);
    }
    printf("%lld\n%lld\n%lld\n", (long long)hits, (long long)misses, (long long)sum);
    return 0;
}
