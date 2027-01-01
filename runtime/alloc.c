/* The allocator for small blocks: 1 to 256 bytes (docs/allocator.md).
 *
 * CLASSES. A size is rounded up to 8 bytes, which gives 32 classes; class c
 * holds blocks of 8 * c bytes.
 *
 * PAGES. Blocks live in pages of 4 KB, and a page holds blocks of one class.
 * The page's record is its first 64 bytes, so a block finds it by clearing
 * the low 12 bits of its address, and no block needs a header. 64 is also
 * what keeps a block of 16 * k bytes aligned to 16, as malloc's are.
 *
 * HEAPS. Each OS thread has a heap: for every class the pages that have a
 * free block, and a list of spare pages, which are empty and may be given to
 * any class. Only its own thread touches a heap, so nothing in the usual
 * path is atomic. In practice the threads are the carriers. Any other
 * thread that allocates gets a heap the same way, on its first allocation;
 * the heap of a thread that ended goes to the next thread that needs one.
 *
 * FREEING ON ANOTHER THREAD. A page belongs to the heap that made it, for
 * good. A thread that frees a block of someone else's page pushes it on the
 * page's `returned` list, which is atomic. The push that finds the list
 * empty also puts the page on its heap's `returned` list, and that is how
 * the heap learns of it. The heap looks there when a class has no free block
 * left, before it takes a new page. Until then the block counts as used, so
 * a page with returned blocks is never empty and never reused under the
 * thread that is returning one.
 *
 * FROM THE SYSTEM. Memory comes in blocks of 2 MB, one mmap each, cut into
 * pages from the start: a page nobody asked for yet is never touched, so it
 * costs no memory. Nothing is given back yet.
 *
 * PARKING. A green thread may continue on another carrier after a park, so a
 * function that can park must not keep a heap. None does: no function here
 * calls the program, and the ones that read `mem_heap` are not inlined into
 * their callers, where a compiler may keep a thread-local's address. */
#include "alloc.h"

#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>

#define RT_MEM_OUTLINE __attribute__((noinline))

#if !RT_ALLOC_GLIBC

#define MEM_PAGE  ((size_t)4096)
#define MEM_HEAD  ((size_t)64)
#define MEM_BLOCK ((size_t)2 << 20)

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
} MemPage;

_Static_assert(sizeof(MemPage) <= MEM_HEAD, "a page's record fits before its blocks");

/* `page[c]` is where class c allocates: the first page of its list. Every
 * other page of the list has a free block; the first may be used up, and it
 * may also be empty, which saves a class that goes between no block and one
 * from taking and giving up a page each time. */
struct MemHeap {
    MemPage *page[RT_MEM_CLASSES];
    MemPage *spare;
    char    *fresh, *fresh_end;    /* the part of the last 2 MB not cut yet */
    MemPage *returned;             /* atomic */
    MemHeap *idle_next;            /* when its thread has ended */
#if RT_HEAPWATCH
    /* For the report, which reads them on another thread: written by this
     * heap's thread alone. `live` counts what this thread allocated less
     * what it freed, whoever's page it was, so only the sum over all heaps
     * means anything. Class 0 of `pages` is the spare list. */
    MemHeap *all_next;
    int64_t  pages[RT_MEM_CLASSES];
    int64_t  live[RT_MEM_CLASSES];
#endif
};

/* A class without pages points at this page, and a thread without a heap at
 * this heap: both look used up, so the usual path has no case for them. */
static MemPage mem_no_page;
#define NP &mem_no_page
static MemHeap mem_no_heap = {
    .page = { NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP,
              NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP, NP },
};
#undef NP

static _Thread_local MemHeap *mem_heap = &mem_no_heap;

static pthread_mutex_t mem_lock = PTHREAD_MUTEX_INITIALIZER;
static MemHeap        *mem_idle; /* under mem_lock */
static pthread_once_t  mem_once = PTHREAD_ONCE_INIT;
static pthread_key_t   mem_key;

#if RT_HEAPWATCH
static MemHeap *mem_all; /* under mem_lock */
/* Plain loads and stores, as heapwatch.c's hw_add. */
#define MEM_COUNT(p, d) \
    __atomic_store_n((p), __atomic_load_n((p), __ATOMIC_RELAXED) + (d), __ATOMIC_RELAXED)
#else
#define MEM_COUNT(p, d) ((void)0)
#endif

/* ---- a thread's heap ----------------------------------------------------- */

static void mem_heap_leave(void *heap) {
    MemHeap *h = heap;
    mem_heap = &mem_no_heap;
    pthread_mutex_lock(&mem_lock);
    h->idle_next = mem_idle;
    mem_idle = h;
    pthread_mutex_unlock(&mem_lock);
}

static void mem_init(void) {
    /* Without a key a thread that ends keeps its heap: memory lost, no more. */
    (void)pthread_key_create(&mem_key, mem_heap_leave);
}

static MemHeap *mem_heap_join(void) {
    pthread_once(&mem_once, mem_init);
    pthread_mutex_lock(&mem_lock);
    MemHeap *h = mem_idle;
    if (h != NULL) {
        mem_idle = h->idle_next;
    } else if ((h = calloc(1, sizeof *h)) != NULL) {
        for (unsigned c = 0; c < RT_MEM_CLASSES; c++) h->page[c] = &mem_no_page;
#if RT_HEAPWATCH
        h->all_next = mem_all;
        mem_all = h;
#endif
    }
    pthread_mutex_unlock(&mem_lock);
    if (h == NULL) return NULL;
    mem_heap = h;
    (void)pthread_setspecific(mem_key, h);
    return h;
}

/* ---- pages ---------------------------------------------------------------- */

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
    MEM_COUNT(&h->pages[0], 1);
    p->next = h->spare;
    h->spare = p;
}

/* Take back what other threads freed. False when there was nothing. */
static bool mem_collect(MemHeap *h) {
    MemPage *p = __atomic_exchange_n(&h->returned, NULL, __ATOMIC_ACQUIRE);
    if (p == NULL) return false;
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
        mem_freed(h, p);
        p = next;
    }
    return true;
}

/* A page for class `c`, which has none: a spare one, else a new one. */
static MemPage *mem_page(MemHeap *h, unsigned c) {
    MemPage *p = h->spare;
    if (p != NULL) {
        h->spare = p->next;
        MEM_COUNT(&h->pages[0], -1);
    } else {
        if (h->fresh == h->fresh_end) {
            void *m = mmap(NULL, MEM_BLOCK, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
            if (m == MAP_FAILED) return NULL;
            h->fresh = m;
            h->fresh_end = h->fresh + MEM_BLOCK;
        }
        p = (MemPage *)(void *)h->fresh;
        h->fresh += MEM_PAGE;
        p->heap = h;
    }
    MEM_COUNT(&h->pages[c], 1);
    size_t size = (size_t)c * 8;
    char *at = (char *)p + MEM_HEAD;
    char *last = at + ((MEM_PAGE - MEM_HEAD) / size - 1) * size;
    p->free = (MemFree *)(void *)at;
    for (; at < last; at += size) ((MemFree *)(void *)at)->next = (MemFree *)(void *)(at + size);
    ((MemFree *)(void *)last)->next = NULL;
    p->used = 0;
    p->cls = (uint16_t)c;
    mem_list(h, p);
    return p;
}

/* ---- blocks --------------------------------------------------------------- */

static inline void *mem_take(MemHeap *h, MemPage *p, unsigned c) {
    MemFree *b = p->free;
    p->free = b->next;
    p->used++;
    MEM_COUNT(&h->live[c], 1);
    (void)h;
    (void)c;
    return b;
}

/* The page class `c` allocates from is used up. NULL when out of memory. */
RT_MEM_OUTLINE static void *mem_take_slow(unsigned c) {
    MemHeap *h = mem_heap;
    if (h == &mem_no_heap && (h = mem_heap_join()) == NULL) return NULL;
    MemPage *p = h->page[c];
    if (p->free == NULL && p != &mem_no_page) {
        /* It leaves the list until a block of it is freed. */
        p->listed = false;
        p = p->next;
        if (p != NULL) p->prev = NULL;
        else p = &mem_no_page;
        h->page[c] = p;
    }
    if (p == &mem_no_page && mem_collect(h)) p = h->page[c];
    if (p == &mem_no_page && (p = mem_page(h, c)) == NULL) return NULL;
    return mem_take(h, p, c);
}

/* A block of `n` bytes, 1 to RT_SMALL_MAX. NULL when out of memory. */
static inline void *rt_small_alloc(size_t n) {
    unsigned c = (unsigned)((n + 7) / 8);
    MemHeap *h = mem_heap;
    MemPage *p = h->page[c];
    if (__builtin_expect(p->free == NULL, 0)) return mem_take_slow(c);
    return mem_take(h, p, c);
}

/* Free a block of another heap's page. */
RT_MEM_OUTLINE static void mem_return(MemPage *p, MemFree *b) {
#if RT_HEAPWATCH
    /* Atomic because threads without a heap share mem_no_heap. */
    __atomic_fetch_sub(&mem_heap->live[p->cls], 1, __ATOMIC_RELAXED);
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

static inline void rt_small_free(void *block) {
    MemFree *b = block;
    MemPage *p = (MemPage *)((uintptr_t)block & ~(uintptr_t)(MEM_PAGE - 1));
    MemHeap *h = mem_heap;
    if (__builtin_expect(p->heap != h, 0)) {
        mem_return(p, b);
        return;
    }
    MEM_COUNT(&h->live[p->cls], -1);
    b->next = p->free;
    p->free = b;
    p->used--;
    if (__builtin_expect(!p->listed, 0) ||
        __builtin_expect(p->used == 0 && p != h->page[p->cls], 0)) {
        mem_freed(h, p);
    }
}

#if RT_HEAPWATCH
/* What every class holds now, added over the heaps; class 0 is the spare
 * pages, all of them unused. Called on any thread. A block another thread
 * returned counts as unused at once. */
static void rt_mem_use(RtMemUse use[RT_MEM_CLASSES]) {
    int64_t pages[RT_MEM_CLASSES] = { 0 }, live[RT_MEM_CLASSES];
    for (unsigned c = 0; c < RT_MEM_CLASSES; c++) {
        live[c] = __atomic_load_n(&mem_no_heap.live[c], __ATOMIC_RELAXED);
    }
    pthread_mutex_lock(&mem_lock);
    for (MemHeap *h = mem_all; h != NULL; h = h->all_next) {
        for (unsigned c = 0; c < RT_MEM_CLASSES; c++) {
            pages[c] += __atomic_load_n(&h->pages[c], __ATOMIC_RELAXED);
            live[c] += __atomic_load_n(&h->live[c], __ATOMIC_RELAXED);
        }
    }
    pthread_mutex_unlock(&mem_lock);
    for (unsigned c = 0; c < RT_MEM_CLASSES; c++) {
        /* The counts move while they are added up. */
        int64_t held = pages[c] > 0 ? pages[c] * (int64_t)MEM_PAGE : 0;
        int64_t used = live[c] > 0 ? live[c] * (int64_t)c * 8 : 0;
        use[c].held = (uint64_t)held;
        use[c].unused = (uint64_t)(held > used ? held - used : 0);
    }
}
#endif

#else /* glibc for everything */

/* rt_is_small is never true, so neither is ever called. */
static inline void *rt_small_alloc(size_t n) { return malloc(n); }
static inline void rt_small_free(void *block) { free(block); }

#if RT_HEAPWATCH
static void rt_mem_use(RtMemUse use[RT_MEM_CLASSES]) {
    memset(use, 0, RT_MEM_CLASSES * sizeof *use);
}
#endif

#endif

/* ---- buffers of a known size ---------------------------------------------- */

/* `n` is at least 1, and the size a buffer is freed or resized with is the
 * one it was made with. NULL when out of memory. */
RT_MEM_OUTLINE static void *rt_buf_alloc(size_t n) {
    return rt_is_small(n) ? rt_small_alloc(n) : malloc(n);
}

RT_MEM_OUTLINE static void *rt_buf_zeroed(size_t n) {
    if (!rt_is_small(n)) return calloc(1, n);
    void *p = rt_small_alloc(n);
    if (p != NULL) memset(p, 0, n);
    return p;
}

/* `p` may be NULL. */
RT_MEM_OUTLINE static void rt_buf_free(void *p, size_t n) {
    if (rt_is_small(n)) {
        if (p != NULL) rt_small_free(p);
    } else {
        free(p);
    }
}

/* `p` may be NULL, with `old` 0. On failure the old buffer stays. */
static void *rt_buf_resize(void *p, size_t old, size_t n) {
    if (p == NULL) return rt_buf_alloc(n);
    if (!rt_is_small(old) && !rt_is_small(n)) return realloc(p, n);
    void *q = rt_buf_alloc(n);
    if (q == NULL) return NULL;
    memcpy(q, p, old < n ? old : n);
    rt_buf_free(p, old);
    return q;
}
