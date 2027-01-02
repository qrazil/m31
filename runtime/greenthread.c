/* Phase 1 green-thread primitives: the slab stack allocator (Part 2) and the
 * byte-per-thread state table (Part 4). See runtime/greenthread.h for the
 * declarations and the full design rationale, and
 * docs/concurrency-decision.md for the decision these implement.
 *
 * #included by rt.c, never compiled on its own -- the contract is in
 * greenthread.h, the same convention runtime/sys_libc.c and
 * runtime/sys_linux.c already use for sys.h.
 *
 * rt_ctx_entry_returned also lives here rather than in the .s file: it is
 * ordinary C (just a trap), and keeping it here means ctx_switch_x86_64.S
 * stays nothing but the two things that genuinely have to be assembly.
 */

#include <sys/mman.h>
#include <unistd.h>

/* ========================================================================
 * Stack size: RT_STACK_SIZE's fallback, overridable by LANG_STACK_SIZE --
 * see greenthread.h's own long comment on RT_STACK_SIZE for why this is a
 * fixed-per-process value, read once, and not a growth mechanism.
 * ====================================================================== */

/* scheduler.c's own `parse_env_u32`, verbatim -- `static` there, so not
 * reachable from this file; duplicated rather than shared across a header,
 * the same trade-off this project's own apps/git/FRICTION.md already names
 * for a handful of small, self-contained helpers like this one. */
static uint32_t stack_env_parse_u32(const char *name, uint32_t fallback) {
    const char *v = getenv(name);
    if (v == NULL || *v == '\0') return fallback;

    const char *p = v;
    while (*p == ' ' || *p == '\t') p++;
    bool negative = (*p == '-');

    char *end = NULL;
    errno = 0;
    unsigned long n = negative ? 0 : strtoul(v, &end, 10);
    if (negative || errno != 0 || end == v || *end != '\0' || n == 0 ||
        n > UINT32_MAX) {
        fprintf(stderr,
                "warning: %s=\"%s\" is not a valid positive integer; using "
                "the default (%u)\n",
                name, v, fallback);
        return fallback;
    }
    return (uint32_t)n;
}

static size_t g_stack_size = 0;
static pthread_once_t g_stack_size_once = PTHREAD_ONCE_INIT;

static void init_stack_size(void) {
    size_t size = stack_env_parse_u32("LANG_STACK_SIZE", (uint32_t)RT_STACK_SIZE);
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    /* Whole pages: rt_stack_free gives pages back. */
    g_stack_size = (size + page - 1) / page * page;
}

/* See greenthread.h's own declaration comment. */
size_t rt_stack_size(void) {
    pthread_once(&g_stack_size_once, init_stack_size);
    return g_stack_size;
}

/* ========================================================================
 * Part 1 (the one piece of it that is plain C) -- what happens if a green
 * thread's entry function returns.
 * ====================================================================== */

_Noreturn void rt_ctx_entry_returned(void) {
    rt_trap("a green thread's entry function returned, which Phase 1 has no "
            "scheduler to resume into (docs/concurrency-decision.md, "
            "\"Phases\")");
}

/* ========================================================================
 * Part 2 -- slab stack allocator
 * ====================================================================== */

/* One slab: a single mmap holding RT_SLAB_STACKS fixed-size stacks,
 * plus a free list of which indices within it are not currently handed out.
 *
 * The free list is a plain array used as a LIFO stack of free indices
 * (free_idx[0 .. free_top) are the free ones) rather than anything
 * intrusive written into the stack memory itself -- this is not a hot path
 * yet, so the simplest correct structure wins over anything cleverer. */
struct rt_slab {
    void *mem; /* mmap base, rt_stack_size() * RT_SLAB_STACKS bytes long */
    struct rt_slab *next;
    uint32_t free_idx[RT_SLAB_STACKS];
    uint32_t free_top; /* free_idx[0 .. free_top) are free */

    /* Diagnostic guard for the unresolved rt_stack_limit race
     * (docs/concurrency-decision.md, "Phase 3.5"): an independent invariant
     * from free_idx/free_top above, checked on every alloc/free under the
     * same g_slab_lock, so a bug in the free-list bookkeeping itself (an
     * index pushed twice, or handed out while something still holds it)
     * traps loudly here instead of silently handing the same physical stack
     * memory to two live green threads at once. Not a fix; a smoke
     * detector, same spirit as struct rt_green's claimed_by_carrier
     * (runtime/scheduler.c). */
    bool in_use[RT_SLAB_STACKS];
};

/* DIAGNOSTIC ONLY, not for master -- see
 * .claude/worktrees/diagnostics-fuel-dip-investigation's own commits.
 * Investigating c=10000's specifically wide run-to-run variance (3x+
 * between trials under otherwise-identical, calm conditions): rt_stack_
 * alloc holds g_slab_lock -- one GLOBAL mutex -- for its entire duration,
 * including rt_slab_new's mmap call on the ~1-in-1024 new-thread
 * event that needs a fresh slab. Every concurrent green-thread spawn,
 * across every carrier, contends for this same lock meanwhile. c=10000's
 * ramp-up needs roughly 10 such slab crossings; fewer levels need fewer,
 * more need more -- these counters measure how many happened and how long
 * each one actually held the lock, to find out whether THIS is where
 * c=10000's variance comes from. */
static _Atomic uint64_t diag_slab_allocs = 0;
static _Atomic uint64_t diag_slab_alloc_ns = 0;

static pthread_mutex_t g_slab_lock = PTHREAD_MUTEX_INITIALIZER;
/* Newest-first. A brand new slab is entirely free, so prepending it and
 * starting the next search there is what keeps allocation fast in the
 * common case; a slab that has filled up simply gets walked past. Freed
 * stacks go back to whichever slab they came from (rt_stack_t remembers),
 * never anywhere else, so an old, partly-freed slab further down the list
 * still gets reused -- just found by a slightly longer walk. Phase 1 is
 * explicit about not optimising this walk; see greenthread.h. */
static rt_slab_t *g_slabs = NULL;

/* Address space for one slab, or MAP_FAILED. Under MAP_NORESERVE it does not
 * count against what the system lets a process promise to use. */
static void *slab_map(size_t bytes) {
    void *mem = mmap(NULL, bytes, PROT_READ | PROT_WRITE,
                     MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
#ifdef __linux__
    if (mem != MAP_FAILED) {
        /* With transparent huge pages on for every mapping, the first byte a
         * thread touches would take 2 MiB. */
        madvise(mem, bytes, MADV_NOHUGEPAGE);
        /* A core dump is written through a pipe on most systems, and a pipe
         * takes every untouched byte as a zero: 2 s per GiB of stacks that
         * nobody used. rt_stack_show_in_core puts back what is of use. */
        madvise(mem, bytes, MADV_DONTDUMP);
    }
#endif
    return mem;
}

/* Called with g_slab_lock held. */
static rt_slab_t *rt_slab_new(void) {
    size_t slab_bytes = rt_stack_size() * RT_SLAB_STACKS;
    void *mem = slab_map(slab_bytes);
    if (mem == MAP_FAILED && g_slabs == NULL && getenv("LANG_STACK_SIZE") == NULL) {
        /* Before the first stack, so every one still has the same size. */
        g_stack_size = RT_STACK_SIZE_SMALL;
        slab_bytes = g_stack_size * RT_SLAB_STACKS;
        mem = slab_map(slab_bytes);
    }
    if (mem == MAP_FAILED) {
        rt_trap("out of address space for green-thread stacks; a smaller "
                "LANG_STACK_SIZE makes room for more");
    }
    rt_slab_t *slab = malloc(sizeof *slab);
    if (slab == NULL) {
        munmap(mem, slab_bytes);
        rt_trap("out of memory: could not allocate slab bookkeeping");
    }
    slab->mem = mem;
    slab->next = NULL;
    for (uint32_t i = 0; i < RT_SLAB_STACKS; i++) {
        slab->free_idx[i] = i;
        slab->in_use[i] = false;
    }
    slab->free_top = RT_SLAB_STACKS;
    return slab;
}

/* The stacks of ended threads that still have their memory, the last one on
 * top: some with each carrier, which uses them without a lock, and the rest
 * where every carrier finds them. Threads often end on another carrier than
 * the one that starts them, so a carrier's own are not enough. The functions
 * that use `warm` do not park. */
static _Thread_local rt_stack_t warm[RT_WARM_STACKS];
static _Thread_local uint32_t   warm_n = 0;

/* Under g_slab_lock. `shared_used` counts how often one was taken or put. */
static rt_stack_t shared[RT_WARM_SHARED];
static uint32_t   shared_n = 0;
static uint64_t   shared_used = 0;

/* Move up to half of what a carrier may keep from the shared ones to it. */
static void warm_fetch(void) {
    pthread_mutex_lock(&g_slab_lock);
    shared_used++;
    while (shared_n > 0 && warm_n < RT_WARM_STACKS / 2) {
        warm[warm_n++] = shared[--shared_n];
    }
    pthread_mutex_unlock(&g_slab_lock);
}

/* And from it to the shared ones, as far as those have room. */
static void warm_put(void) {
    pthread_mutex_lock(&g_slab_lock);
    shared_used++;
    while (shared_n < RT_WARM_SHARED && warm_n > RT_WARM_STACKS / 2) {
        shared[shared_n++] = warm[--warm_n];
    }
    pthread_mutex_unlock(&g_slab_lock);
}

static rt_stack_t slab_take(void) {
    pthread_mutex_lock(&g_slab_lock);

    rt_slab_t *s = g_slabs;
    while (s != NULL && s->free_top == 0) {
        s = s->next;
    }
    if (s == NULL) {
        /* Every existing slab (if any) is full -- the "exhausted slab"
         * case. Allocate another; this is what lets the allocator scale to
         * the millions-of-green-threads target instead of hitting a ceiling
         * at 1024. */
        /* DIAGNOSTIC ONLY, not for master -- see diag_slab_allocs' own
         * comment. Timed and counted here, INSIDE g_slab_lock, on purpose:
         * this is exactly the window every other concurrent rt_stack_alloc
         * call (any carrier, any green thread) is blocked waiting through. */
        struct timespec t0, t1;
        clock_gettime(CLOCK_MONOTONIC, &t0);
        s = rt_slab_new();
        clock_gettime(CLOCK_MONOTONIC, &t1);
        uint64_t ns = (uint64_t)(t1.tv_sec - t0.tv_sec) * 1000000000ull +
                      (uint64_t)(t1.tv_nsec - t0.tv_nsec);
        atomic_fetch_add_explicit(&diag_slab_allocs, 1, memory_order_relaxed);
        atomic_fetch_add_explicit(&diag_slab_alloc_ns, ns, memory_order_relaxed);
        s->next = g_slabs;
        g_slabs = s;
    }

    uint32_t idx = s->free_idx[--s->free_top];

    if (s->in_use[idx]) {
        rt_trap("rt_stack_alloc: slab slot already in use -- handed out "
                "while something else still holds it (see rt_slab's "
                "in_use comment and docs/concurrency-decision.md's "
                "Phase 3.5)");
    }
    s->in_use[idx] = true;

    pthread_mutex_unlock(&g_slab_lock);

    rt_stack_t out;
    size_t stack_size = rt_stack_size();
    out.base = (char *)s->mem + (size_t)idx * stack_size;
    out.top = (char *)out.base + stack_size;
    out.slab = s;
    out.index = idx;
    return out;
}

/* Give the memory of a stack to the system and its place to its slab. */
static void slab_give(rt_stack_t *s) {
#ifdef __linux__
    madvise(s->base, rt_stack_size(), MADV_DONTNEED);
#else
    madvise(s->base, rt_stack_size(), MADV_FREE);
#endif
    pthread_mutex_lock(&g_slab_lock);
    rt_slab_t *slab = s->slab;
    if (!slab->in_use[s->index]) {
        rt_trap("rt_stack_free: double free of a slab slot (see "
                "rt_slab's in_use comment)");
    }
    slab->in_use[s->index] = false;
    slab->free_idx[slab->free_top++] = s->index;
    pthread_mutex_unlock(&g_slab_lock);
}

__attribute__((noinline)) rt_stack_t rt_stack_alloc(void) {
    if (warm_n == 0) warm_fetch();
    rt_stack_t out = warm_n > 0 ? warm[--warm_n] : slab_take();
#if RT_TSAN_BUILD
    /* This lease's own TSan fiber identity -- see greenthread.h's "A note
     * on ThreadSanitizer" comment for why this is created per-lease (here)
     * rather than once per physical slot, and runtime/scheduler.c's
     * carrier_dispatch/rt_sched_spawn for where it is actually switched to
     * and (eventually) torn down. */
    out.tsan_fiber = __tsan_create_fiber(0);
#endif
    return out;
}

__attribute__((noinline)) void rt_stack_free(rt_stack_t *s) {
#if RT_TSAN_BUILD
    /* This is about the lease's logical identity, not the slot's physical
     * reuse, and by the time a stack is freed (runtime/scheduler.c's
     * carrier_dispatch, `finished` branch) this OS thread's current TSan
     * fiber has already been switched back to the carrier's own native fiber
     * (green_trampoline's own switch-away), so this is never the current
     * fiber of any thread here. */
    __tsan_destroy_fiber(s->tsan_fiber);
#endif
    if (warm_n == RT_WARM_STACKS) warm_put();
    if (warm_n < RT_WARM_STACKS) {
        warm[warm_n++] = *s;
    } else {
        slab_give(s);
    }
}

__attribute__((noinline)) void rt_stacks_let_go(void) {
    static _Thread_local uint64_t seen = 0;
    while (warm_n > 0) slab_give(&warm[--warm_n]);
    /* The shared ones too, once no carrier has touched them since this one
     * asked before. */
    bool more = true;
    while (more) {
        pthread_mutex_lock(&g_slab_lock);
        more = shared_n > 0 && shared_used == seen;
        rt_stack_t s;
        if (more) s = shared[--shared_n];
        seen = shared_used;
        pthread_mutex_unlock(&g_slab_lock);
        if (more) slab_give(&s);
    }
}

void rt_stack_show_in_core(void) {
#ifdef __linux__
    char here;
    if (rt_stack_limit == 0) return;
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    uintptr_t from = (uintptr_t)&here / page * page;
    uintptr_t top = rt_stack_limit - RT_STACK_GUARD + rt_stack_size();
    if (from < top) {
        size_t n = top - from;
        size_t most = (size_t)1024 * 1024;
        madvise((void *)from, n < most ? n : most, MADV_DODUMP);
    }
#endif
}

/* DIAGNOSTIC ONLY, not for master -- see diag_slab_allocs' own comment. */
uint64_t rt_diag_slab_allocs(void) {
    return atomic_load_explicit(&diag_slab_allocs, memory_order_relaxed);
}
uint64_t rt_diag_slab_alloc_ns(void) {
    return atomic_load_explicit(&diag_slab_alloc_ns, memory_order_relaxed);
}

/* ========================================================================
 * Part 4 -- byte-per-thread state table
 * ====================================================================== */

static pthread_mutex_t g_gtstate_lock = PTHREAD_MUTEX_INITIALIZER;
static uint8_t *g_gtstate = NULL;
static size_t g_gtstate_cap = 0;

/* Grow the table so index `id` is valid, if it is not already. Freshly
 * grown bytes start at RT_GT_RUNNABLE (0), matching the enum's own
 * zero-value, so a green thread id that nothing has written yet reads back
 * as runnable rather than an arbitrary byte. */
static void rt_gtstate_ensure(uint32_t id) {
    if ((size_t)id < g_gtstate_cap) {
        return;
    }
    pthread_mutex_lock(&g_gtstate_lock);
    if ((size_t)id >= g_gtstate_cap) {
        size_t new_cap = g_gtstate_cap == 0 ? 1024 : g_gtstate_cap * 2;
        while (new_cap <= (size_t)id) {
            new_cap *= 2;
        }
        uint8_t *grown = realloc(g_gtstate, new_cap);
        if (grown == NULL) {
            pthread_mutex_unlock(&g_gtstate_lock);
            rt_trap("out of memory: could not grow the green-thread state table");
        }
        memset(grown + g_gtstate_cap, RT_GT_RUNNABLE, new_cap - g_gtstate_cap);
        g_gtstate = grown;
        g_gtstate_cap = new_cap;
    }
    pthread_mutex_unlock(&g_gtstate_lock);
}

void rt_gtstate_set(uint32_t id, rt_green_state_t s) {
    rt_gtstate_ensure(id);
    g_gtstate[id] = (uint8_t)s;
}

rt_green_state_t rt_gtstate_get(uint32_t id) {
    rt_gtstate_ensure(id);
    return (rt_green_state_t)g_gtstate[id];
}
