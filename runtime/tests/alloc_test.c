/* The allocator (runtime/alloc.c) against a shadow table:
 * random allocations, frees and resizes, with every block's contents checked
 * against what was written into it. Two live blocks that overlap, a free
 * list entry inside a live block, or a resize that loses bytes all show as a
 * wrong byte.
 *
 *     alloc_test THREADS STEPS [SEED]
 *     alloc_test spike THREADS     memory after a spike (Linux)
 *     alloc_test busy SIZE         memory of a thread that stays in one page (Linux)
 *     alloc_test grow              a growing large block (Linux)
 *     alloc_test setting MS        M31_MEMORY_RETURN_MS over a build with MS
 *
 * STEPS is the total over the threads. A thread hands some of its blocks to
 * another one, which checks and frees them, so blocks come back to their
 * page from every side. The threads run in rounds and end after each: the
 * next round's threads take over the heaps the last one left. Most sizes are
 * small, some are of every middle class and a few are large, and resizes
 * cross from any to any. Another thread reminds them all the time, as the
 * scheduler's monitor does every 5 ms. In a heap
 * watch build the allocator's own counts must be zero at the end.
 *
 * alloc.c is included rather than linked: it needs nothing of the runtime. */
#include "../alloc.c"

#include <stdio.h>
#include <sys/resource.h>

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

/* The next byte of a block that is written and checked: every one of the
 * first and the last 300, and some between. */
static uint32_t after(uint32_t i, uint32_t n) {
    return i < 300 || i + 300 >= n ? i + 1 : i + 300 + 97 < n ? i + 97 : n - 300;
}

static void fill(const Entry *e) {
    for (uint32_t i = 0; i < e->n; i = after(i, e->n)) e->p[i] = byte_at(e->stamp, i);
}

/* The first `n` bytes of `e`, which were written as part of `e->n`. */
static void check(const Entry *e, uint32_t n) {
    for (uint32_t i = 0; i < n; i = after(i, e->n)) {
        CHECK(e->p[i] == byte_at(e->stamp, i), "byte %u of %u at %p", i, e->n, (void *)e->p);
    }
}

/* Mostly small sizes, as a program's are. */
static uint32_t pick_size(uint64_t r) {
    uint32_t max = 64;
    if ((r & 3) == 0) max = 256;
    if ((r & 31) == 1) max = (uint32_t)512 << (r >> 5) % 7;
    if ((r & 1023) == 2) max = 300000;
    return (uint32_t)((r >> 10) % max) + 1;
}

static void entry_new(Entry *e, uint64_t r) {
    e->n = pick_size(r);
    e->stamp = (uint8_t)(r >> 40);
    if ((r >> 48 & 7) == 0) {
        e->p = rt_buf_zeroed(e->n);
        for (uint32_t i = 0; i < e->n; i = after(i, e->n)) CHECK(e->p[i] == 0, "a zeroed block is not");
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
    uint32_t n = pick_size(r);
    uint8_t *wide = n > old && (r >> 40 & 1) != 0 ? rt_buf_widen(e->p, old, n) : NULL;
    if (wide != NULL) {
        for (uint32_t i = old; i < n; i++) CHECK(wide[i] == 0, "byte %u behind %u is not zero", i, old);
        e->p = wide;
    } else {
        e->p = rt_buf_resize(e->p, old, n);
    }
    CHECK(e->p != NULL, "out of memory");
    check(e, old < n ? old : n);
    e->n = n;
    fill(e);
}

static int reminding = 1; /* atomic */

static void *reminder(void *pause) {
    while (__atomic_load_n(&reminding, __ATOMIC_RELAXED)) {
        rt_mem_remind();
        usleep((useconds_t)(intptr_t)pause);
    }
    return NULL;
}

#if !RT_ALLOC_GLIBC
/* Code of a C library that runs while a thread ends, and allocates: one before
 * the allocator's own destructor and one after it. Where thread-locals are in
 * allocated memory, they are gone before both. */
static pthread_key_t early, late;

static void at_the_end(void *arg) {
    (void)arg;
    void *p = rt_buf_alloc(40);
    CHECK(p != NULL, "out of memory");
    rt_buf_free(p, 40);
}

static void make_keys(void) {
    rt_mem_remind_me(false); /* uses a thread-local, so their key is the first */
    CHECK(pthread_key_create(&early, at_the_end) == 0, "pthread_key_create");
    pthread_once(&mem_once, mem_init);
    CHECK(pthread_key_create(&late, at_the_end) == 0, "pthread_key_create");
}
#endif

static void *worker(void *arg) {
    int me = (int)(intptr_t)arg;
#if !RT_ALLOC_GLIBC
    CHECK(pthread_setspecific(early, &early) == 0 && pthread_setspecific(late, &late) == 0, "keys");
#endif
    /* Like a carrier. The others are threads the scheduler does not know. */
    if (me % 2 == 0) rt_mem_remind_me(true);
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
    if (me % 2 == 0) rt_mem_remind_me(false);
    __atomic_fetch_add(&total_ops, ops, __ATOMIC_RELAXED);
    return NULL;
}

#if defined(__linux__) && !RT_ALLOC_GLIBC
/* ---- what the system sees -------------------------------------------------- */

static long resident(void) {
    long size = 0, pages = 0;
    FILE *f = fopen("/proc/self/statm", "r");
    CHECK(f != NULL && fscanf(f, "%ld %ld", &size, &pages) == 2, "statm");
    fclose(f);
    return pages * sysconf(_SC_PAGESIZE);
}

#define SPIKE_BLOCKS 200000
static pthread_barrier_t phase;
static Entry *spikes[THREADS_MAX];
static long start_rss;

/* About 60 MB in each thread, in blocks of every class. Half the threads
 * free their own and half another's. The heap of a thread whose blocks were
 * freed for it learns of it when it next uses up a page or is idle. */
static void *spike(void *arg) {
    int me = (int)(intptr_t)arg;
    Entry *t = spikes[me];
    for (int round = 0; round < 3; round++) {
        uint64_t s = (uint64_t)(me + 1) * 7919 + (uint64_t)round;
        for (int i = 0; i < SPIKE_BLOCKS; i++) {
            uint64_t r = rnd(&s);
            t[i].n = (r & 63) != 0 ? 1 + (uint32_t)(r >> 8) % 256 : 1 + (uint32_t)(r >> 8) % 32768;
            t[i].stamp = (uint8_t)i;
            t[i].p = rt_buf_alloc(t[i].n);
            CHECK(t[i].p != NULL, "out of memory");
            fill(&t[i]);
        }
        pthread_barrier_wait(&phase);
        Entry *of = spikes[me % 4 < 2 ? me : me % 4 == 2 && me + 1 < n_threads ? me + 1
                           : me % 4 == 3 ? me - 1 : me];
        for (int i = 0; i < SPIKE_BLOCKS; i++) entry_free(&of[i]);
        pthread_barrier_wait(&phase);
        /* An idle carrier, in rounds 0 and 2, and one with some work. */
        for (int ms = 0; ms < 500 + mem_tick_ns / 500000; ms += 5) {
            if (round == 1) {
                Entry few[64];
                for (int i = 0; i < 6400; i++) {
                    Entry *e = &few[i % 64];
                    if (i >= 64) rt_buf_free(e->p, e->n);
                    e->n = 1 + (uint32_t)(rnd(&s) >> 8) % 8000;
                    e->p = rt_buf_alloc(e->n);
                    CHECK(e->p != NULL, "out of memory");
                }
                for (int i = 0; i < 64; i++) rt_buf_free(few[i].p, few[i].n);
            } else {
                rt_mem_idle();
            }
            usleep(5000);
            if (me == 0 && (ms == 100 || ms == mem_tick_ns / 500000)) {
                printf("%s, %d ms after: %ld KB a thread\n", round == 1 ? "busy" : "idle", ms,
                       (resident() - start_rss) / n_threads / 1024);
            }
        }
        pthread_barrier_wait(&phase); /* main measures */
        pthread_barrier_wait(&phase);
    }
    return NULL;
}

static int spike_main(int threads) {
    n_threads = threads;
    CHECK(n_threads >= 1 && n_threads <= THREADS_MAX, "threads");
    pthread_barrier_init(&phase, NULL, (unsigned)n_threads + 1);
    pthread_t id[THREADS_MAX];
    for (int i = 0; i < n_threads; i++) {
        spikes[i] = calloc(SPIKE_BLOCKS, sizeof(Entry));
        CHECK(spikes[i] != NULL, "out of memory");
        memset(spikes[i], 1, SPIKE_BLOCKS * sizeof(Entry));
    }
    long before = start_rss = resident();
    for (int i = 0; i < n_threads; i++) {
        CHECK(pthread_create(&id[i], NULL, spike, (void *)(intptr_t)i) == 0, "pthread_create");
    }
    for (int round = 0; round < 3; round++) {
        pthread_barrier_wait(&phase);
        long top = resident() - before;
        pthread_barrier_wait(&phase);
        pthread_barrier_wait(&phase);
        long after = resident() - before;
        printf("spike: %ld KB a thread, %ld KB a thread after\n", top / n_threads / 1024,
               after / n_threads / 1024);
        /* 128 KB for the thread itself: its stack and C library state. */
        CHECK(after <= n_threads * ((2L << 20) + (128L << 10)), "%ld bytes stayed", after);
        pthread_barrier_wait(&phase);
    }
    for (int i = 0; i < n_threads; i++) pthread_join(id[i], NULL);
    return 0;
}

static void *free_spikes(void *t) {
    for (int i = 0; i < SPIKE_BLOCKS; i++) entry_free((Entry *)t + i);
    return NULL;
}

/* After a spike, lists of 100 blocks of `size` bytes, or as many as fit in the
 * page the class keeps, are made and freed without a pause. No page becomes
 * spare and none is used up, so only the reminders can make the heap tidy.
 * Another thread frees the second spike. */
static int busy_main(size_t size) {
    Entry *t = calloc(SPIKE_BLOCKS, sizeof *t);
    CHECK(t != NULL, "out of memory");
    memset(t, 1, SPIKE_BLOCKS * sizeof *t);
    rt_mem_remind_me(true);
    pthread_t rem;
    CHECK(pthread_create(&rem, NULL, reminder, (void *)(intptr_t)5000) == 0, "pthread_create");
    int many = size <= 256 ? (int)(4032 / size) : (int)(65472 / size);
    if (many > 100) many = 100;
    void *few[100];
    for (int i = 0; i < many; i++) few[i] = rt_buf_alloc(size);
    for (int i = 0; i < many; i++) rt_buf_free(few[i], size);
    long before = resident();
    for (int round = 0; round < 2; round++) {
        uint64_t s = 7919;
        for (int i = 0; i < SPIKE_BLOCKS; i++) {
            t[i].n = (i & 63) != 0 ? 1 + (uint32_t)(rnd(&s) >> 8) % 256 : 1 + (uint32_t)(rnd(&s) >> 8) % 32768;
            t[i].p = rt_buf_alloc(t[i].n);
            CHECK(t[i].p != NULL, "out of memory");
            fill(&t[i]);
        }
        long top = resident() - before;
        if (round == 0) {
            free_spikes(t);
        } else {
            pthread_t other;
            CHECK(pthread_create(&other, NULL, free_spikes, t) == 0, "pthread_create");
            pthread_join(other, NULL);
        }
        struct timespec ts;
        clock_gettime(CLOCK_MONOTONIC, &ts);
        int64_t from = ts.tv_sec * INT64_C(1000000000) + ts.tv_nsec, now = from;
        while (now - from < 2 * mem_tick_ns + INT64_C(1000000000)) {
            for (int k = 0; k < 1000; k++) {
                for (int i = 0; i < many; i++) few[i] = rt_buf_alloc(size);
                for (int i = 0; i < many; i++) rt_buf_free(few[i], size);
            }
            clock_gettime(CLOCK_MONOTONIC, &ts);
            now = ts.tv_sec * INT64_C(1000000000) + ts.tv_nsec;
        }
        long after = resident() - before;
        printf("busy, %zu bytes: %ld KB, %ld KB after\n", size, top / 1024, after / 1024);
        CHECK(after <= (2L << 20) + (256L << 10), "%ld bytes stayed", after);
    }
    __atomic_store_n(&reminding, 0, __ATOMIC_RELAXED);
    pthread_join(rem, NULL);
    return 0;
}

static long faults(void) {
    struct rusage u;
    getrusage(RUSAGE_SELF, &u);
    return u.ru_minflt;
}

/* A buffer doubled from 40 KB to 80 MB: no doubling may touch its bytes. */
static int grow_main(void) {
    size_t n = 40000;
    uint8_t *p = rt_buf_alloc(n);
    memset(p, 42, n);
    while (n < 80000000) {
        long f = faults();
        p = rt_buf_resize(p, n, 2 * n);
        CHECK(p != NULL, "out of memory");
        f = faults() - f;
        CHECK(f <= 4, "%ld page faults to grow from %zu bytes", f, n);
        CHECK(p[0] == 42 && p[n - 1] == 42, "a byte was lost at %zu", n);
        memset(p + n, 42, n);
        n *= 2;
    }
    rt_buf_free(p, n);
    printf("grow: to %zu bytes without a copy\n", n);
    return 0;
}
#endif

int main(int argc, char **argv) {
    if (argc == 3 && strcmp(argv[1], "setting") == 0) rt_memory_return_default((uint32_t)atoi(argv[2]));
    mem_return_init();
    if (argc == 3 && strcmp(argv[1], "setting") == 0) {
        printf("%lld ms\n", (long long)(mem_tick_ns / 500000));
        return 0;
    }
#if defined(__linux__) && !RT_ALLOC_GLIBC
    if (argc == 3 && strcmp(argv[1], "spike") == 0) return spike_main(atoi(argv[2]));
    if (argc == 3 && strcmp(argv[1], "busy") == 0) return busy_main((size_t)atoi(argv[2]));
    if (argc == 2 && strcmp(argv[1], "grow") == 0) return grow_main();
#endif
    CHECK(argc >= 3, "usage: alloc_test THREADS STEPS [SEED]");
    n_threads = atoi(argv[1]);
    long steps = atol(argv[2]);
    seed0 = argc > 3 ? strtoull(argv[3], NULL, 10) : 1;
    CHECK(n_threads >= 1 && n_threads <= THREADS_MAX, "threads");
    steps_each = steps / n_threads / ROUNDS;
    for (int i = 0; i < n_threads; i++) pthread_mutex_init(&boxes[i].lock, NULL);
#if !RT_ALLOC_GLIBC
    make_keys();
#endif
    pthread_t rem;
    CHECK(pthread_create(&rem, NULL, reminder, (void *)(intptr_t)20) == 0, "pthread_create");
    for (int round = 0; round < ROUNDS; round++) {
        pthread_t id[THREADS_MAX];
        seed0++;
        for (int i = 0; i < n_threads; i++) {
            CHECK(pthread_create(&id[i], NULL, worker, (void *)(intptr_t)i) == 0, "pthread_create");
        }
        for (int i = 0; i < n_threads; i++) pthread_join(id[i], NULL);
    }
    __atomic_store_n(&reminding, 0, __ATOMIC_RELAXED);
    pthread_join(rem, NULL);
    /* What nobody collected: this thread has no heap, and only frees. */
    for (int i = 0; i < n_threads; i++) {
        while (boxes[i].len > 0) entry_free(&boxes[i].e[--boxes[i].len]);
    }
#if RT_HEAPWATCH && !RT_ALLOC_GLIBC
    RtMemUse use[RT_MEM_USES];
    rt_mem_use(use);
    uint64_t held = 0;
    for (int c = 0; c < RT_MEM_USES; c++) {
        CHECK(use[c].unused == use[c].held, "class %d: %llu of %llu bytes unused", c,
              (unsigned long long)use[c].unused, (unsigned long long)use[c].held);
        held += use[c].held;
    }
    CHECK(held > 0, "nothing was ever held");
    for (int c = 1; c < RT_MEM_CLASSES; c++) {
        int64_t live = mem_no_heap.live[c];
        for (MemHeap *h = mem_all; h != NULL; h = h->all_next) live += h->live[c];
        CHECK(live == 0, "%lld blocks of class %d live", (long long)live, c);
    }
    int heaps = 0;
    for (MemHeap *h = mem_all; h != NULL; h = h->all_next) heaps++;
    CHECK(heaps <= n_threads, "%d heaps for %d threads at a time", heaps, n_threads);
#endif
    printf("%d thread%s, %ld steps, %ld operations: ok\n", n_threads, n_threads == 1 ? "" : "s", steps,
           total_ops);
    return 0;
}
