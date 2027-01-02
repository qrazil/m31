/* The allocator (docs/allocator.md).
 *
 * CLASSES. A size of up to 256 bytes is rounded up to 8 bytes, which gives
 * 32 classes; class c holds blocks of 8 * c bytes. Above that, up to 32 KB,
 * there are 14 more, two for each power of two: 384, 512, 768, 1024 and so
 * on. A larger block is not in a class (LARGE BLOCKS, below).
 *
 * PAGES. Blocks live in pages, and a page holds blocks of one class: 4 KB
 * for the first 32 classes, 64 KB for the others. The page's record is its
 * first 64 bytes, so a block finds it by clearing the low bits of its
 * address, and no block needs a header. 64 is also what keeps a block of
 * 16 * k bytes aligned to 16, as malloc's are. A page is cut into blocks up
 * to 4 KB at a time, so the rest of a large one is not touched early.
 *
 * HEAPS. Each OS thread has a heap: for every class the pages that have a
 * free block, and spare pages, which are empty and may be given to any class
 * of that page size. Only its own thread touches a heap, so nothing in the
 * usual path is atomic. In practice the threads are the carriers. Any other
 * thread that allocates gets a heap the same way, on its first allocation;
 * the heap of a thread that ended goes to the next thread that needs one.
 *
 * FREEING ON ANOTHER THREAD. A page belongs to the heap that made it, for
 * good. A thread that frees a block of someone else's page pushes it on the
 * page's `returned` list, which is atomic. The push that finds the list
 * empty also puts the page on its heap's `returned` list, and that is how
 * the heap learns of it. The heap looks there when a class has no page left
 * and when its carrier is idle. Until then the block counts as used, so a page with returned blocks
 * is never empty and never reused under the thread that is returning one.
 *
 * FROM THE SYSTEM AND BACK. Memory for pages comes in blocks of 2 MB, one
 * mmap each, cut into pages from the start: a page nobody asked for yet is
 * never touched, so it costs no memory. When a heap has more than 1 MB of
 * spare pages it gives some back (mem_give_back). The addresses stay its
 * own, and it uses those pages again before it cuts new ones. Only pages
 * that no class took for a while go back (mem_tidy), so a program that frees
 * much and asks for it again at once keeps its memory. The heap looks at the
 * clock when a page becomes spare or a large block is freed, and its carrier
 * does when it has nothing to run (rt_mem_idle). A carrier that computes, or
 * waits in a C call, and frees nothing meanwhile, gives nothing back.
 *
 * LARGE BLOCKS. Above 32 KB a block is a mapping of its own, unmapped when it
 * is freed, or kept for a while (MEM_LARGE_MAX bytes at most, in the heap of
 * the thread that freed it). Its size is in the 64 bytes before it. On Linux it grows by
 * mremap, which moves the pages and copies nothing, unless a kept block fits.
 *
 * PARKING. A green thread may continue on another carrier after a park, so a
 * function that can park must not keep a heap. None does: no function here
 * calls the program, and the ones that read `mem_heap` are not inlined into
 * their callers, where a compiler may keep a thread-local's address.
 *
 * REMINDERS. A heap looks at the clock when a page becomes spare, so a thread
 * that lives in the few pages it has would keep what it does not use. The
 * scheduler's monitor calls rt_mem_remind every 5 ms. For a heap with
 * something to give back it points that thread's `mem_heap` at the heap
 * without free blocks. The thread's next allocation then takes the slow path,
 * which puts the heap back and tidies it (mem_mine). So the usual path has no
 * check, and only its own thread touches a heap.
 *
 * THREAD-LOCALS END EARLY. A system that keeps them in allocated memory
 * (macOS) may free them before it calls mem_heap_leave, and a use after that
 * gets new ones with their first values. So another thread may write
 * `mem_heap` only between the thread's own rt_mem_remind_me(true) and
 * rt_mem_remind_me(false), both called while it runs as usual. And a thread
 * that has lost its thread-locals finds its heap by the key
 * (mem_heap_join). */
#include "alloc.h"

#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#define RT_MEM_OUTLINE __attribute__((noinline))

/* ---- M31_MEMORY_RETURN_MS -------------------------------------------------- */

/* Half of it, in nanoseconds: the time between two ticks (mem_tidy). Written
 * before the program's first thread starts. */
static int64_t mem_tick_ns = INT64_C(500000000);

static void mem_return_set(uint32_t ms) {
    mem_tick_ns = (int64_t)ms * 500000;
}

/* The value the program was built with (src/back/emit_c). */
void rt_memory_return_default(uint32_t ms) {
    mem_return_set(ms);
}

/* The value it is started with wins. */
static void mem_return_init(void) {
    const char *v = getenv("M31_MEMORY_RETURN_MS");
    if (v == NULL || *v == '\0') return;
    uint64_t n = 0;
    for (const char *p = v; *p != '\0'; p++) {
        if (*p >= '0' && *p <= '9') n = n * 10 + (uint64_t)(*p - '0');
        if (*p < '0' || *p > '9' || n > UINT32_MAX) {
            fprintf(stderr, "M31_MEMORY_RETURN_MS is \"%s\": it takes a number of milliseconds, 0 to 4294967295\n", v);
            exit(1);
        }
    }
    mem_return_set((uint32_t)n);
}

#if !RT_ALLOC_GLIBC

#define MEM_HEAD  ((size_t)64)
#define MEM_BLOCK ((size_t)2 << 20)
#define MEM_CUT   ((size_t)4096)

/* A heap with more than MAX bytes of spare pages gives back those it did not
 * use for a while. With the empty first page each class keeps, at most 1 MB
 * in all, a heap without live blocks then holds 2 MB. */
#define MEM_SPARE_MAX  ((size_t)1 << 20)
#define MEM_SPARE_KEEP ((size_t)3 << 18) /* so a heap at the limit does not go to the system for every page */
#define MEM_SLICE      ((size_t)1 << 20)

/* The freed large blocks a heap keeps, in bytes, under the same rule. With
 * 4.5 MB a large JSON text took 40% longer to parse, in page faults for the
 * chunks of its arena (docs/allocator.md). */
#define MEM_LARGE_MAX ((size_t)16 << 20)

#define MEM_SMALL_CLASSES 33 /* classes below this one have 4 KB pages */

/* A free block. Its memory was an object of some other type. */
typedef struct MemFree {
    struct MemFree *next;
} __attribute__((may_alias)) MemFree;

typedef struct MemHeap MemHeap;

typedef struct MemPage {
    MemFree        *free;
    MemHeap        *heap;          /* never changes */
    uint32_t        used;          /* blocks handed out, returned ones included */
    uint16_t        cls;
    bool            listed;        /* in its class's list: it may have a free block */
    struct MemPage *next, *prev;   /* in that list, or the spare list (next) */
    MemFree        *returned;      /* atomic: freed by other threads */
    struct MemPage *returned_next; /* in the heap's list of such pages */
    uint32_t        cut;           /* bytes cut into blocks, the record included */
} MemPage;

_Static_assert(sizeof(MemPage) <= MEM_HEAD, "a page's record fits before its blocks");

/* The pages whose memory was given back, which cannot hold a list of
 * themselves: their addresses, kept in a spare page. That page counts as
 * spare, and is used like any other once the list is empty. */
#define MEM_GONE 510
typedef struct MemGone {
    struct MemGone *next;
    size_t          n;
    MemPage        *page[MEM_GONE];
} MemGone;

_Static_assert(sizeof(MemGone) <= 4096, "the list fits in a page");

/* Where a heap's empty pages of one size come from, in this order. */
typedef struct {
    MemPage *spare;
    size_t   n, low;            /* spare pages now, and the fewest since the last tick */
    MemPage *old;               /* spare too, and next to be given back */
    MemGone *gone;
    char    *fresh, *fresh_end; /* the part of the last 2 MB not cut yet */
} MemPages;

/* `page[c]` is where class c allocates: the first page of its list. Every
 * other page of the list has a free block; the first may be used up, and it
 * may also be empty, which saves a class that goes between no block and one
 * from taking and giving up a page each time. */
struct MemHeap {
    MemPage *page[RT_MEM_CLASSES];
    MemPages small, middle;
    size_t   spare_bytes;          /* of both; atomic for the report */
    MemPage *returned;             /* atomic */
    struct MemLarge *large;        /* freed large blocks, for the next one */
    size_t   large_bytes;          /* of these; atomic for the report */
    int64_t  ticked;               /* when the last tick was, in ns */
    uint32_t tick;                 /* and its number */
    MemHeap *idle_next;            /* when its thread has ended */
    MemHeap *all_next;             /* in mem_all */
    MemHeap **at;                  /* the `mem_heap` of a thread to remind, or NULL; under mem_lock */
#if RT_HEAPWATCH
    /* For the report, which reads them on another thread: written by this
     * heap's thread alone. `live` counts what this thread allocated less
     * what it freed, whoever's page it was, so only the sum over all heaps
     * means anything. */
    int64_t  pages[RT_MEM_CLASSES];
    int64_t  live[RT_MEM_CLASSES];
#endif
};

/* A class without pages points at this page, and a thread without a heap at
 * this heap: both look used up, so the usual path has no case for them. */
static MemPage mem_no_page;
static MemHeap mem_no_heap = { .page = { [0 ... RT_MEM_CLASSES - 1] = &mem_no_page } };

/* `mem_heap` is atomic: rt_mem_remind writes mem_no_heap there. `mem_own` is
 * the heap the thread really has. */
static _Thread_local MemHeap *mem_heap = &mem_no_heap;
static _Thread_local MemHeap *mem_own;
static _Thread_local bool     mem_listens; /* this thread is to be reminded */
#define MEM_HERE() __atomic_load_n(&mem_heap, __ATOMIC_RELAXED)

static pthread_mutex_t mem_lock = PTHREAD_MUTEX_INITIALIZER;
static MemHeap        *mem_all;  /* under mem_lock */
static MemHeap        *mem_idle; /* under mem_lock */
static pthread_once_t  mem_once = PTHREAD_ONCE_INIT;
static pthread_key_t   mem_key;
static bool            mem_keyed;
static size_t          mem_system_page;

/* Plain loads and stores, as heapwatch.c's hw_add. */
#define MEM_ADD(p, d) \
    __atomic_store_n((p), __atomic_load_n((p), __ATOMIC_RELAXED) + (d), __ATOMIC_RELAXED)
#if RT_HEAPWATCH
static int64_t  mem_large; /* atomic: bytes of all large blocks */
#define MEM_COUNT(p, d) MEM_ADD(p, d)
#define MEM_COUNT_LARGE(d) ((void)__atomic_fetch_add(&mem_large, (int64_t)(d), __ATOMIC_RELAXED))
#else
#define MEM_COUNT(p, d) ((void)0)
#define MEM_COUNT_LARGE(d) ((void)0)
#endif

/* ---- classes --------------------------------------------------------------- */

static inline size_t mem_page_size(unsigned c) {
    return c < MEM_SMALL_CLASSES ? 4096 : 65536;
}

static size_t mem_class_size(unsigned c) {
    if (c < MEM_SMALL_CLASSES) return (size_t)c * 8;
    unsigned k = c - MEM_SMALL_CLASSES;
    return ((size_t)RT_SMALL_MAX << (k / 2)) / 2 * (k % 2 == 0 ? 3 : 4);
}

static inline unsigned mem_small_class(size_t n) {
    return (unsigned)((n + 7) / 8);
}

/* For RT_SMALL_MAX < n <= RT_MIDDLE_MAX: 2^top < n <= 2^(top + 1). */
static inline unsigned mem_middle_class(size_t n) {
    unsigned top = 63u - (unsigned)__builtin_clzll((unsigned long long)n - 1);
    return MEM_SMALL_CLASSES + 2 * (top - 8) + (n > (size_t)3 << (top - 1));
}

/* ---- pages ---------------------------------------------------------------- */

static inline MemPages *mem_pages(MemHeap *h, unsigned c) {
    return c < MEM_SMALL_CLASSES ? &h->small : &h->middle;
}

/* Let the system have the memory from `lo` to `hi`, in whole pages of its
 * own, which may be larger than ours. */
static void mem_discard(char *lo, char *hi) {
    uintptr_t mask = mem_system_page - 1;
    uintptr_t a = ((uintptr_t)lo + mask) & ~mask, b = (uintptr_t)hi & ~mask;
    if (a >= b) return;
#ifdef __APPLE__
    (void)madvise((void *)a, b - a, MADV_FREE);
#else
    (void)madvise((void *)a, b - a, MADV_DONTNEED);
#endif
}

/* The first MEM_HEAD bytes of a large block's mapping. */
typedef struct MemLarge {
    size_t           mapped;
    struct MemLarge *next; /* when it is freed and kept */
    uint32_t         tick; /* the heap's, when it was freed */
} MemLarge;

static void mem_unmap(MemLarge *m) {
    MEM_COUNT_LARGE(-m->mapped);
    (void)munmap(m, m->mapped);
}

/* Give back old pages of `size` bytes, MEM_SLICE bytes at a time, while the
 * heap has more spare pages than MEM_SPARE_KEEP. Pages that lie together, as
 * pages emptied one after another often do, take one system call. */
static void mem_give_back(MemHeap *h, MemPages *s, size_t size) {
    char *lo = NULL, *hi = NULL;
    for (size_t n = MEM_SLICE / size; n > 0 && s->old != NULL && h->spare_bytes > MEM_SPARE_KEEP; n--) {
        MemPage *p = s->old;
        s->old = p->next;
        if (s->gone == NULL || s->gone->n == MEM_GONE) {
            MemGone *g = (MemGone *)(void *)p;
            g->next = s->gone;
            g->n = 0;
            s->gone = g;
            continue;
        }
        s->gone->page[s->gone->n++] = p;
        MEM_ADD(&h->spare_bytes, -size);
        char *at = (char *)p;
        if (at + size == lo) {
            lo = at;
        } else if (at == hi) {
            hi = at + size;
        } else {
            mem_discard(lo, hi);
            lo = at;
            hi = at + size;
        }
    }
    mem_discard(lo, hi);
}

/* The spare pages no class took since the last tick become old. The list is a
 * stack, so they are its last `low` pages. */
static void mem_age(MemPages *s) {
    MemPage **end = &s->spare;
    for (size_t stay = s->n - s->low; stay > 0; stay--) end = &(*end)->next;
    s->old = *end;
    *end = NULL;
    s->n -= s->low;
    s->low = s->n;
}

/* Give back some of the old pages. When there are none, look whether it is
 * time for a tick, which finds what was not used since the last one. There
 * are two ticks in the time of M31_MEMORY_RETURN_MS, so memory goes back when
 * it was not used for between half of that time and all of it, and never much
 * of it in one go. With a time of 0 every spare page is old at once. */
RT_MEM_OUTLINE static void mem_tidy(MemHeap *h) {
    if (h->small.old == NULL && h->middle.old == NULL) {
        struct timespec ts;
        clock_gettime(CLOCK_MONOTONIC, &ts);
        int64_t now = (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
        if (now - h->ticked < mem_tick_ns) return;
        h->ticked = now;
        h->tick++;
        for (MemLarge **at = &h->large; *at != NULL;) {
            MemLarge *m = *at;
            if (m->tick + 1 >= h->tick) {
                at = &m->next;
                continue;
            }
            *at = m->next;
            MEM_ADD(&h->large_bytes, -m->mapped);
            mem_unmap(m);
        }
        if (mem_tick_ns == 0) {
            h->small.low = h->small.n;
            h->middle.low = h->middle.n;
        }
        mem_age(&h->small);
        mem_age(&h->middle);
    }
    mem_give_back(h, &h->middle, mem_page_size(MEM_SMALL_CLASSES));
    mem_give_back(h, &h->small, mem_page_size(0));
}

/* Asked by any thread. */
static inline bool mem_untidy(const MemHeap *h) {
    return __atomic_load_n(&h->spare_bytes, __ATOMIC_RELAXED) > MEM_SPARE_MAX ||
           __atomic_load_n(&h->large_bytes, __ATOMIC_RELAXED) != 0;
}

/* A used up page has a free block again. It goes second, so the page the
 * class allocates from stays the same. */
static void mem_list(MemHeap *h, MemPage *p) {
    MemPage *first = h->page[p->cls];
    p->listed = true;
    if (first == &mem_no_page) {
        p->next = p->prev = NULL;
        h->page[p->cls] = p;
        return;
    }
    p->prev = first;
    p->next = first->next;
    if (p->next != NULL) p->next->prev = p;
    first->next = p;
}

/* Blocks of `p` were freed, and it is either empty or not listed. */
RT_MEM_OUTLINE static void mem_freed(MemHeap *h, MemPage *p) {
    if (p->used != 0) {
        if (!p->listed) mem_list(h, p);
        return;
    }
    if (p->listed) {
        if (p == h->page[p->cls]) return;
        p->prev->next = p->next;
        if (p->next != NULL) p->next->prev = p->prev;
        p->listed = false;
    }
    MEM_COUNT(&h->pages[p->cls], -1);
    MemPages *s = mem_pages(h, p->cls);
    MEM_ADD(&h->spare_bytes, mem_page_size(p->cls));
    p->next = s->spare;
    s->spare = p;
    s->n++;
    if (mem_untidy(h)) mem_tidy(h);
}

/* Take back what other threads freed. */
static void mem_collect(MemHeap *h) {
    if (__atomic_load_n(&h->returned, __ATOMIC_RELAXED) == NULL) return;
    MemPage *p = __atomic_exchange_n(&h->returned, NULL, __ATOMIC_ACQUIRE);
    while (p != NULL) {
        /* Read first: once `returned` is empty the page may be put on the
         * heap's list again. The exchange is also a release, and the push in
         * mem_return an acquire, to keep this read before that write. */
        MemPage *next = p->returned_next;
        MemFree *list = __atomic_exchange_n(&p->returned, NULL, __ATOMIC_ACQ_REL);
        MemFree *last = list;
        uint32_t n = 1;
        for (; last->next != NULL; last = last->next) n++;
        last->next = p->free;
        p->free = list;
        p->used -= n;
        if (p->used == 0 || !p->listed) mem_freed(h, p);
        p = next;
    }
}

/* An empty page for class `c`. NULL when out of memory. */
static MemPage *mem_page(MemHeap *h, unsigned c) {
    size_t size = mem_page_size(c);
    MemPages *s = mem_pages(h, c);
    MemPage *p;
    if (s->spare != NULL) {
        p = s->spare;
        s->spare = p->next;
        if (--s->n < s->low) s->low = s->n;
        MEM_ADD(&h->spare_bytes, -size);
    } else if (s->old != NULL) {
        p = s->old;
        s->old = p->next;
        MEM_ADD(&h->spare_bytes, -size);
    } else if (s->gone != NULL && s->gone->n > 0) {
        p = s->gone->page[--s->gone->n];
    } else if (s->gone != NULL) {
        p = (MemPage *)(void *)s->gone;
        s->gone = s->gone->next;
        MEM_ADD(&h->spare_bytes, -size);
    } else {
        if (s->fresh == s->fresh_end) {
            char *m = mmap(NULL, MEM_BLOCK, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
            if (m == MAP_FAILED) return NULL;
            /* Only whole pages at multiples of their size: the ends of a
             * block that does not start at one are never touched. */
            s->fresh = m + (-(uintptr_t)m & (size - 1));
            s->fresh_end = m + MEM_BLOCK - ((uintptr_t)m & (size - 1));
        }
        p = (MemPage *)(void *)s->fresh;
        s->fresh += size;
    }
    *p = (MemPage){ .heap = h, .cls = (uint16_t)c, .cut = (uint32_t)MEM_HEAD };
    MEM_COUNT(&h->pages[c], 1);
    mem_list(h, p);
    return p;
}

/* Cut more blocks from `p`, which has no free one. False when all are. */
static bool mem_cut(MemPage *p) {
    size_t size = mem_class_size(p->cls);
    size_t rest = mem_page_size(p->cls) - p->cut;
    if (rest < size) return false; /* before the divisions, which would show */
    size_t n = size >= MEM_CUT ? 1 : (rest < MEM_CUT ? rest : MEM_CUT) / size;
    char *at = (char *)p + p->cut;
    char *last = at + (n - 1) * size;
    p->cut += (uint32_t)(n * size);
    p->free = (MemFree *)(void *)at;
    for (; at < last; at += size) ((MemFree *)(void *)at)->next = (MemFree *)(void *)(at + size);
    ((MemFree *)(void *)last)->next = NULL;
    return true;
}

/* ---- a thread's heap ----------------------------------------------------- */

static void mem_heap_leave(void *heap) {
    MemHeap *h = heap;
    __atomic_store_n(&mem_heap, &mem_no_heap, __ATOMIC_RELAXED);
    mem_own = NULL;
    mem_collect(h);
    while (h->large != NULL) {
        MemLarge *m = h->large;
        h->large = m->next;
        mem_unmap(m);
    }
    MEM_ADD(&h->large_bytes, -h->large_bytes);
    pthread_mutex_lock(&mem_lock);
    h->idle_next = mem_idle;
    mem_idle = h;
    pthread_mutex_unlock(&mem_lock);
}

static void mem_init(void) {
    mem_system_page = (size_t)sysconf(_SC_PAGESIZE);
    /* Without a key a thread that ends keeps its heap: memory lost, no more. */
    mem_keyed = pthread_key_create(&mem_key, mem_heap_leave) == 0;
}

static MemHeap *mem_heap_join(void) {
    pthread_once(&mem_once, mem_init);
    /* Set when the thread is ending and has lost its thread-locals. */
    MemHeap *h = mem_keyed ? pthread_getspecific(mem_key) : NULL;
    bool had = h != NULL;
    pthread_mutex_lock(&mem_lock);
    if (had) {
        /* It is this thread's already. */
    } else if ((h = mem_idle) != NULL) {
        mem_idle = h->idle_next;
    } else if ((h = calloc(1, sizeof *h)) != NULL) {
        for (unsigned c = 0; c < RT_MEM_CLASSES; c++) h->page[c] = &mem_no_page;
        h->all_next = mem_all;
        mem_all = h;
    }
    if (h != NULL && mem_listens) h->at = &mem_heap;
    pthread_mutex_unlock(&mem_lock);
    if (h == NULL) return NULL;
    if (mem_keyed && !had) (void)pthread_setspecific(mem_key, h);
    mem_own = h;
    __atomic_store_n(&mem_heap, h, __ATOMIC_RELAXED);
    return h;
}

/* This thread's heap, or mem_no_heap. After a reminder it is put back, and
 * gives back what it did not use for a while. */
static MemHeap *mem_mine(void) {
    MemHeap *h = MEM_HERE();
    if (h != &mem_no_heap || mem_own == NULL) return h;
    h = mem_own;
    __atomic_store_n(&mem_heap, h, __ATOMIC_RELAXED);
    mem_collect(h);
    if (mem_untidy(h)) mem_tidy(h);
    return h;
}

/* Once this has returned for `false`, no other thread writes here. */
RT_MEM_OUTLINE void rt_mem_remind_me(bool on) {
    mem_listens = on;
    if (mem_own == NULL) return;
    pthread_mutex_lock(&mem_lock);
    mem_own->at = on ? &mem_heap : NULL;
    pthread_mutex_unlock(&mem_lock);
}

void rt_mem_remind(void) {
    pthread_mutex_lock(&mem_lock);
    for (MemHeap *h = mem_all; h != NULL; h = h->all_next) {
        if (h->at == NULL) continue;
        if (!mem_untidy(h) && __atomic_load_n(&h->returned, __ATOMIC_RELAXED) == NULL) continue;
        __atomic_store_n(h->at, &mem_no_heap, __ATOMIC_RELAXED);
    }
    pthread_mutex_unlock(&mem_lock);
}

/* ---- blocks in pages ------------------------------------------------------ */

static inline void *mem_take(MemHeap *h, MemPage *p, unsigned c) {
    MemFree *b = p->free;
    p->free = b->next;
    p->used++;
    MEM_COUNT(&h->live[c], 1);
    (void)h;
    (void)c;
    return b;
}

/* The page class `c` allocates from has no free block. NULL when out of
 * memory. */
RT_MEM_OUTLINE static void *mem_take_slow(unsigned c) {
    MemHeap *h = mem_mine();
    if (h == &mem_no_heap && (h = mem_heap_join()) == NULL) return NULL;
    for (;;) {
        MemPage *p = h->page[c];
        if (p == &mem_no_page) {
            mem_collect(h);
            p = h->page[c];
        }
        if (p == &mem_no_page && (p = mem_page(h, c)) == NULL) return NULL;
        if (p->free != NULL || mem_cut(p)) return mem_take(h, p, c);
        /* Used up: it leaves the list until a block of it is freed. */
        p->listed = false;
        h->page[c] = p->next != NULL ? p->next : &mem_no_page;
        if (p->next != NULL) p->next->prev = NULL;
    }
}

static inline void *mem_alloc_class(unsigned c) {
    MemHeap *h = MEM_HERE();
    MemPage *p = h->page[c];
    if (__builtin_expect(p->free == NULL, 0)) return mem_take_slow(c);
    return mem_take(h, p, c);
}

/* Free a block of this heap's page. */
static inline void mem_free_own(MemHeap *h, MemPage *p, MemFree *b) {
    MEM_COUNT(&h->live[p->cls], -1);
    b->next = p->free;
    p->free = b;
    p->used--;
    if (__builtin_expect(!p->listed, 0) ||
        __builtin_expect(p->used == 0 && p != h->page[p->cls], 0)) {
        mem_freed(h, p);
    }
}

/* Free a block of another heap's page, or of any after a reminder. */
RT_MEM_OUTLINE static void mem_return(MemPage *p, MemFree *b) {
    MemHeap *mine = mem_mine();
    if (p->heap == mine) {
        mem_free_own(mine, p, b);
        return;
    }
#if RT_HEAPWATCH
    /* Atomic because threads without a heap share mem_no_heap. */
    __atomic_fetch_sub(&mine->live[p->cls], 1, __ATOMIC_RELAXED);
#endif
    MemFree *old = __atomic_load_n(&p->returned, __ATOMIC_RELAXED);
    do {
        b->next = old;
    } while (!__atomic_compare_exchange_n(&p->returned, &old, b, true, __ATOMIC_ACQ_REL,
                                          __ATOMIC_RELAXED));
    if (old != NULL) return; /* the page is on its heap's list already, or about to be */
    MemHeap *h = p->heap;
    MemPage *first = __atomic_load_n(&h->returned, __ATOMIC_RELAXED);
    do {
        p->returned_next = first;
    } while (!__atomic_compare_exchange_n(&h->returned, &first, p, true, __ATOMIC_RELEASE,
                                          __ATOMIC_RELAXED));
}

/* `page` is the size of the pages such a block is in. */
static inline void mem_free_in(void *block, size_t page) {
    MemFree *b = block;
    MemPage *p = (MemPage *)((uintptr_t)block & ~(uintptr_t)(page - 1));
    MemHeap *h = MEM_HERE();
    if (__builtin_expect(p->heap != h, 0)) {
        mem_return(p, b);
        return;
    }
    mem_free_own(h, p, b);
}

/* ---- large blocks ---------------------------------------------------------- */

/* A freed block for `size` bytes: no smaller, and less than twice as large.
 * NULL when there is none. */
static MemLarge *mem_large_kept(MemHeap *h, size_t size) {
    for (MemLarge **at = &h->large; *at != NULL; at = &(*at)->next) {
        MemLarge *m = *at;
        if (m->mapped < size || m->mapped / 2 >= size) continue;
        *at = m->next;
        MEM_ADD(&h->large_bytes, -m->mapped);
        return m;
    }
    return NULL;
}

RT_MEM_OUTLINE static void *mem_large_alloc(size_t n, bool zero) {
    if (n > SIZE_MAX / 2) return NULL;
    size_t size = n + MEM_HEAD;
    MemHeap *h = mem_mine();
    if (h == &mem_no_heap && (h = mem_heap_join()) == NULL) return NULL;
    MemLarge *m = mem_large_kept(h, size);
    if (m != NULL) {
        if (zero) memset((char *)m + MEM_HEAD, 0, n);
        return (char *)m + MEM_HEAD;
    }
    m = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (m == MAP_FAILED) return NULL;
    m->mapped = size;
    MEM_COUNT_LARGE(size);
    return (char *)m + MEM_HEAD;
}

RT_MEM_OUTLINE static void mem_large_free(void *block) {
    MemLarge *m = (MemLarge *)(void *)((char *)block - MEM_HEAD);
    MemHeap *h = mem_mine();
    if (h == &mem_no_heap || mem_tick_ns == 0 || m->mapped > MEM_LARGE_MAX - h->large_bytes) {
        mem_unmap(m);
        return;
    }
    m->tick = h->tick;
    m->next = h->large;
    h->large = m;
    MEM_ADD(&h->large_bytes, m->mapped);
    mem_tidy(h);
}

#ifdef __linux__
/* <sys/mman.h> has it only with _GNU_SOURCE, which is too late to define
 * here (sys_libc.c has the same). glibc and musl both export it. */
extern void *mremap(void *old, size_t old_size, size_t new_size, int flags, ...);
#define MEM_MAYMOVE 1

/* `had` is what its owner has now; the mapping may be larger. */
RT_MEM_OUTLINE static void *mem_large_resize(void *block, size_t had, size_t n) {
    if (n > SIZE_MAX / 2) return NULL;
    MemLarge *m = (MemLarge *)(void *)((char *)block - MEM_HEAD);
    size_t old = m->mapped, size = n + MEM_HEAD;
    if (size <= old && n >= had) return block;
    /* A copy into memory the program has costs less than the page faults of
     * new memory, where a kept block fits. */
    MemLarge *kept = n > had ? mem_large_kept(mem_mine(), size) : NULL;
    if (kept != NULL) {
        void *to = (char *)kept + MEM_HEAD;
        memcpy(to, block, had);
        mem_large_free(block);
        return to;
    }
    m = mremap(m, old, size, MEM_MAYMOVE);
    if (m == MAP_FAILED) return NULL;
    m->mapped = size;
    MEM_COUNT_LARGE((int64_t)size - (int64_t)old);
    return (char *)m + MEM_HEAD;
}
#endif

/* The carrier of this thread has nothing to run (scheduler.c, every 5 ms). It
 * takes back what others freed for it, and does its own ticks. */
RT_MEM_OUTLINE void rt_mem_idle(void) {
    MemHeap *h = mem_mine();
    if (h == &mem_no_heap) return;
    mem_collect(h);
    if (mem_untidy(h)) mem_tidy(h);
}

/* ---- by kind ---------------------------------------------------------------- */

/* A block of `n` bytes, which is of kind `kind`. NULL when out of memory. */
static inline void *rt_mem_alloc(size_t n, unsigned kind) {
    if (__builtin_expect(kind == RT_SPARE_SMALL, 1)) return mem_alloc_class(mem_small_class(n));
    if (kind == RT_SPARE_MIDDLE) return mem_alloc_class(mem_middle_class(n));
    return mem_large_alloc(n, false);
}

static inline void rt_mem_free(void *block, unsigned kind) {
    if (__builtin_expect(kind == RT_SPARE_SMALL, 1)) {
        mem_free_in(block, 4096);
    } else if (kind == RT_SPARE_MIDDLE) {
        mem_free_in(block, 65536);
    } else {
        mem_large_free(block);
    }
}

#if RT_HEAPWATCH
/* What every class holds now, added over the heaps. Called on any thread. A
 * block another thread returned counts as unused at once. */
static void rt_mem_use(RtMemUse use[RT_MEM_USES]) {
    int64_t pages[RT_MEM_CLASSES] = { 0 }, live[RT_MEM_CLASSES];
    uint64_t spare = 0, kept = 0;
    for (unsigned c = 0; c < RT_MEM_CLASSES; c++) {
        live[c] = __atomic_load_n(&mem_no_heap.live[c], __ATOMIC_RELAXED);
    }
    pthread_mutex_lock(&mem_lock);
    for (MemHeap *h = mem_all; h != NULL; h = h->all_next) {
        spare += __atomic_load_n(&h->spare_bytes, __ATOMIC_RELAXED);
        kept += __atomic_load_n(&h->large_bytes, __ATOMIC_RELAXED);
        for (unsigned c = 0; c < RT_MEM_CLASSES; c++) {
            pages[c] += __atomic_load_n(&h->pages[c], __ATOMIC_RELAXED);
            live[c] += __atomic_load_n(&h->live[c], __ATOMIC_RELAXED);
        }
    }
    pthread_mutex_unlock(&mem_lock);
    for (unsigned c = 1; c < RT_MEM_CLASSES; c++) {
        /* The counts move while they are added up. */
        int64_t held = pages[c] > 0 ? pages[c] * (int64_t)mem_page_size(c) : 0;
        int64_t used = live[c] > 0 ? live[c] * (int64_t)mem_class_size(c) : 0;
        use[c].held = (uint64_t)held;
        use[c].unused = (uint64_t)(held > used ? held - used : 0);
    }
    use[0] = (RtMemUse){ spare, spare };
    int64_t large = __atomic_load_n(&mem_large, __ATOMIC_RELAXED);
    use[RT_MEM_LARGE] = (RtMemUse){ large > 0 ? (uint64_t)large : 0, kept };
}
#endif

#else /* glibc for everything */

void rt_mem_idle(void) {}
void rt_mem_remind(void) {}
void rt_mem_remind_me(bool on) { (void)on; }

static inline void *rt_mem_alloc(size_t n, unsigned kind) {
    (void)kind;
    return malloc(n);
}

static inline void rt_mem_free(void *block, unsigned kind) {
    (void)kind;
    free(block);
}

#if RT_HEAPWATCH
static void rt_mem_use(RtMemUse use[RT_MEM_USES]) {
    memset(use, 0, RT_MEM_USES * sizeof *use);
}
#endif

#endif

/* ---- buffers of a known size ---------------------------------------------- */

/* `n` is at least 1, and the size a buffer is freed or resized with is the
 * one it was made with. NULL when out of memory. */
RT_MEM_OUTLINE static void *rt_buf_alloc(size_t n) {
    return rt_mem_alloc(n, rt_mem_kind(n));
}

RT_MEM_OUTLINE static void *rt_buf_zeroed(size_t n) {
    unsigned kind = rt_mem_kind(n);
    if (kind == RT_SPARE_GLIBC) return calloc(1, n);
#if !RT_ALLOC_GLIBC
    /* A new mapping is zero already. */
    if (kind == RT_SPARE_LARGE) return mem_large_alloc(n, true);
#endif
    void *p = rt_mem_alloc(n, kind);
    if (p != NULL) memset(p, 0, n);
    return p;
}

/* `p` may be NULL. */
RT_MEM_OUTLINE static void rt_buf_free(void *p, size_t n) {
    if (p != NULL) rt_mem_free(p, rt_mem_kind(n));
}

/* `p` may be NULL, with `old` 0. On failure the old buffer stays. */
static void *rt_buf_resize(void *p, size_t old, size_t n) {
    if (p == NULL) return rt_buf_alloc(n);
#if RT_ALLOC_GLIBC
    (void)old;
    return realloc(p, n);
#else
#ifdef __linux__
    if (rt_mem_kind(old) == RT_SPARE_LARGE && rt_mem_kind(n) == RT_SPARE_LARGE) {
        return mem_large_resize(p, old, n);
    }
#endif
    if (rt_mem_kind(old) == RT_SPARE_MIDDLE && rt_mem_kind(n) == RT_SPARE_MIDDLE &&
        mem_middle_class(old) == mem_middle_class(n)) {
        return p;
    }
    void *q = rt_buf_alloc(n);
    if (q == NULL) return NULL;
    memcpy(q, p, old < n ? old : n);
    rt_buf_free(p, old);
    return q;
#endif
}

#if !RT_ALLOC_GLIBC && defined __linux__
/* Get the pages of new memory that is all about to be used in one call: a
 * page that is read first costs two faults. Without it (Linux before 5.14)
 * they come one by one. */
static void mem_fault_in(char *at, size_t n) {
#ifndef MADV_POPULATE_WRITE
#define MADV_POPULATE_WRITE 23
#endif
    uintptr_t from = ((uintptr_t)at + mem_system_page - 1) & ~(mem_system_page - 1);
    uintptr_t end = (uintptr_t)at + n;
    if (from < end) (void)madvise((void *)from, end - from, MADV_POPULATE_WRITE);
}
#endif

/* Grow a large block to `n` bytes without a copy; what is behind the `old`
 * bytes its owner had is zero. NULL, and nothing has changed, for a block
 * that cannot. */
static void *rt_buf_widen(void *p, size_t old, size_t n) {
#if !RT_ALLOC_GLIBC && defined __linux__
    if (p == NULL || rt_mem_kind(old) != RT_SPARE_LARGE || n > SIZE_MAX / 2) return NULL;
    MemLarge *m = (MemLarge *)(void *)((char *)p - MEM_HEAD);
    size_t had = m->mapped, size = n + MEM_HEAD;
    if (size > had) {
        m = mremap(m, had, size, MEM_MAYMOVE);
        if (m == MAP_FAILED) return NULL;
        m->mapped = size;
        MEM_COUNT_LARGE((int64_t)size - (int64_t)had);
        mem_fault_in((char *)m + had, size - had);
    }
    /* What the system adds is zero; the mapping may have been larger than
     * its owner asked for. */
    size_t dirty = (had < size ? had : size) - MEM_HEAD;
    memset((char *)m + MEM_HEAD + old, 0, dirty - old);
    return (char *)m + MEM_HEAD;
#else
    (void)p;
    (void)old;
    (void)n;
    return NULL;
#endif
}
