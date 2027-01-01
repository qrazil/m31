/* The allocator for small blocks (runtime/alloc.c) against a shadow table:
 * random allocations, frees and resizes, with every block's contents checked
 * against what was written into it. Two live blocks that overlap, a free
 * list entry inside a live block, or a resize that loses bytes all show as a
 * wrong byte.
 *
 *     alloc_test THREADS STEPS [SEED]
 *
 * STEPS is the total over the threads. A thread hands some of its blocks to
 * another one, which checks and frees them, so blocks come back to their
 * page from every side. The threads run in rounds and end after each: the
 * next round's threads take over the heaps the last one left. Sizes are 1 to
 * 320 bytes, so that resizes cross into glibc's sizes and back. In a heap
 * watch build the allocator's own counts must be zero at the end.
 *
 * alloc.c is included rather than linked: it needs nothing of the runtime. */
#include "../alloc.c"

#include <stdio.h>

#define SIZE_MAX_TEST 320
#define TABLE 4096
#define ROUNDS 4
#define THREADS_MAX 64

typedef struct {
    uint8_t *p;
    uint32_t n;
    uint8_t  stamp;
} Entry;

/* Blocks on their way to another thread. */
typedef struct {
    pthread_mutex_t lock;
    int             len;
    Entry           e[256];
} Box;

static Box boxes[THREADS_MAX];
static int n_threads;
static long steps_each;
static uint64_t seed0;
static long total_ops; /* blocks made, resized or freed; atomic */

#define CHECK(x, ...)                                                   \
    do {                                                                \
        if (!(x)) {                                                     \
            fprintf(stderr, "alloc_test.c:%d: %s: ", __LINE__, #x);     \
            fprintf(stderr, __VA_ARGS__);                               \
            fprintf(stderr, "\n");                                      \
            abort();                                                    \
        }                                                               \
    } while (0)

static uint64_t rnd(uint64_t *s) {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    return *s;
}

static uint8_t byte_at(uint8_t stamp, uint32_t i) {
    return (uint8_t)(stamp + i * 7);
}

static void fill(const Entry *e) {
    for (uint32_t i = 0; i < e->n; i++) e->p[i] = byte_at(e->stamp, i);
}

static void check(const Entry *e, uint32_t n) {
    for (uint32_t i = 0; i < n; i++) {
        CHECK(e->p[i] == byte_at(e->stamp, i), "byte %u of %u at %p", i, e->n, (void *)e->p);
    }
}

/* Mostly small sizes, as a program's are. */
static uint32_t pick_size(uint64_t r) {
    uint32_t max = (r & 3) == 0 ? SIZE_MAX_TEST : 64;
    return (uint32_t)((r >> 8) % max) + 1;
}

static void entry_new(Entry *e, uint64_t r) {
    e->n = pick_size(r);
    e->stamp = (uint8_t)(r >> 40);
    if ((r >> 48 & 7) == 0) {
        e->p = rt_buf_zeroed(e->n);
        for (uint32_t i = 0; i < e->n; i++) CHECK(e->p[i] == 0, "a zeroed block is not");
    } else {
        e->p = rt_buf_alloc(e->n);
    }
    CHECK(e->p != NULL, "out of memory");
    uintptr_t align = e->n % 16 == 0 ? 15 : 7;
    CHECK(((uintptr_t)e->p & align) == 0, "%u bytes at %p", e->n, (void *)e->p);
    fill(e);
}

static void entry_free(Entry *e) {
    check(e, e->n);
    rt_buf_free(e->p, e->n);
    e->p = NULL;
}

static void entry_resize(Entry *e, uint64_t r) {
    uint32_t old = e->n;
    e->p = rt_buf_resize(e->p, old, pick_size(r));
    CHECK(e->p != NULL, "out of memory");
    e->n = pick_size(r);
    check(e, old < e->n ? old : e->n);
    fill(e);
}

static void *worker(void *arg) {
    int me = (int)(intptr_t)arg;
    uint64_t s = seed0 * 1000003 + (uint64_t)me * 7919 + 1;
    for (int i = 0; i < 8; i++) rnd(&s);
    Entry *t = calloc(TABLE, sizeof *t);
    CHECK(t != NULL, "out of memory");
    long ops = 0;
    for (long step = 0; step < steps_each; step++) {
        uint64_t r = rnd(&s);
        Entry *e = &t[r % TABLE];
        uint64_t what = (r >> 16) % 100;
        uint64_t r2 = rnd(&s);
        /* The table fills and empties in turn, so pages become empty and
         * go to other classes. */
        bool filling = (step >> 13 & 1) == 0;
        if (e->p == NULL) {
            if (filling || what < 20) {
                entry_new(e, r2);
                ops++;
            }
        } else if (what < 20) {
            entry_resize(e, r2);
            ops++;
        } else if (what < 40 && n_threads > 1) {
            Box *b = &boxes[((uint64_t)me + 1 + r2 % (uint64_t)(n_threads - 1)) % (uint64_t)n_threads];
            pthread_mutex_lock(&b->lock);
            if (b->len < (int)(sizeof b->e / sizeof *b->e)) {
                b->e[b->len++] = *e;
                e->p = NULL;
            }
            pthread_mutex_unlock(&b->lock);
        } else {
            entry_free(e);
            ops++;
        }
        if ((step & 63) == 0) {
            Entry got[16];
            int n = 0;
            Box *b = &boxes[me];
            pthread_mutex_lock(&b->lock);
            while (b->len > 0 && n < 16) got[n++] = b->e[--b->len];
            pthread_mutex_unlock(&b->lock);
            for (int i = 0; i < n; i++) entry_free(&got[i]);
            ops += n;
        }
    }
    for (int i = 0; i < TABLE; i++) {
        if (t[i].p != NULL) entry_free(&t[i]);
    }
    free(t);
    __atomic_fetch_add(&total_ops, ops, __ATOMIC_RELAXED);
    return NULL;
}

int main(int argc, char **argv) {
    CHECK(argc >= 3, "usage: alloc_test THREADS STEPS [SEED]");
    n_threads = atoi(argv[1]);
    long steps = atol(argv[2]);
    seed0 = argc > 3 ? strtoull(argv[3], NULL, 10) : 1;
    CHECK(n_threads >= 1 && n_threads <= THREADS_MAX, "threads");
    steps_each = steps / n_threads / ROUNDS;
    for (int i = 0; i < n_threads; i++) pthread_mutex_init(&boxes[i].lock, NULL);
    for (int round = 0; round < ROUNDS; round++) {
        pthread_t id[THREADS_MAX];
        seed0++;
        for (int i = 0; i < n_threads; i++) {
            CHECK(pthread_create(&id[i], NULL, worker, (void *)(intptr_t)i) == 0, "pthread_create");
        }
        for (int i = 0; i < n_threads; i++) pthread_join(id[i], NULL);
    }
    /* What nobody collected: this thread has no heap, and only frees. */
    for (int i = 0; i < n_threads; i++) {
        while (boxes[i].len > 0) entry_free(&boxes[i].e[--boxes[i].len]);
    }
#if RT_HEAPWATCH && !RT_ALLOC_GLIBC
    RtMemUse use[RT_MEM_CLASSES];
    rt_mem_use(use);
    uint64_t held = 0;
    for (int c = 0; c < RT_MEM_CLASSES; c++) {
        CHECK(use[c].unused == use[c].held, "class %d: %llu of %llu bytes unused", c,
              (unsigned long long)use[c].unused, (unsigned long long)use[c].held);
        held += use[c].held;
    }
    CHECK(held > 0, "nothing was ever held");
    int64_t live = mem_no_heap.live[1];
    for (MemHeap *h = mem_all; h != NULL; h = h->all_next) live += h->live[1];
    CHECK(live == 0, "%lld blocks of class 1 live", (long long)live);
    int heaps = 0;
    for (MemHeap *h = mem_all; h != NULL; h = h->all_next) heaps++;
    CHECK(heaps <= n_threads, "%d heaps for %d threads at a time", heaps, n_threads);
#endif
    printf("%d thread%s, %ld steps, %ld operations: ok\n", n_threads, n_threads == 1 ? "" : "s", steps,
           total_ops);
    return 0;
}
