/* Runtime implementation.
 *
 * Compiled separately from emitted code and linked. Do NOT move anything that
 * can reach free() into rt.h -- rc_dec's release (rc_dec_last), a
 * channel's (rt_chan_release) -- and do NOT build with -flto: either lets the
 * C compiler see a free() whose argument is a static string literal object,
 * and it warns -- correctly, as far as it can tell -- with
 * -Wfree-nonheap-object. The RC_F_IMMORTAL guard makes that path unreachable at
 * runtime, but the compiler cannot prove it. Keeping the runtime in its own
 * translation unit is what hides the static objects from that analysis.
 * rc_inc and rc_dec's decrement are inline in rt.h: they never free.
 *
 * Measured 2026-09-18: separate TU is clean under gcc and clang at -O0 and
 * -O2 with -Wall -Wextra; -flto reintroduces the warning.
 */
#include "rt.h"
#include "rc_debug.h"

#include <errno.h>
#include <inttypes.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

/* Every operating-system call the runtime makes goes through the sys layer
 * (runtime/sys.h, docs/sys-layer.md). Its implementation is #included here
 * rather than built as a file of its own, so the runtime stays one
 * translation unit and every build line keeps naming rt.c alone -- the
 * backend is a -D flag, not a different set of files to remember. */
#include "sys.h"
#ifdef RT_SYS_RAW
#include "sys_linux.c"
#else
#include "sys_libc.c"
#endif

/* Phase 1 green-thread primitives (docs/concurrency-decision.md, "Phases"):
 * the slab stack allocator and the per-thread state table. #included for the
 * same reason the sys layer is, just above: the runtime stays one
 * translation unit, so this is exercised by gates.sh's "runtime compiles
 * clean" under every compiler and optimisation level it already checks
 * rt.c with, with no extra build line to remember.
 *
 * The context switch itself (runtime/ctx_switch_x86_64.S) is NOT pulled in
 * this way -- it is real assembly, not C, so it is a separate translation
 * unit by necessity, linked only by whatever actually calls rt_ctx_switch.
 * Nothing in rt.c does (see runtime/greenthread.h's rt_ctx_make and
 * rt_fiber_switch, both `static inline` for exactly this reason), so every
 * existing build line in this repository that links runtime/rt.c alone --
 * which is all of them -- keeps working unmodified without ever linking the
 * .s file it does not need. */
#include "greenthread.h"
#include "greenthread.c"

/* The allocator (docs/allocator.md), #included likewise. */
#include "alloc.c"

/* Phase 2/3 scheduler and reactor (docs/concurrency-decision.md). Unlike
 * greenthread.c above, scheduler.c and reactor.c are NOT #included here --
 * they stay their own translation units (see their own file headers for
 * why: scheduler.c takes the address of rt_ctx_trampoline, which only
 * ctx_switch_x86_64.S defines). Only their declarations are needed in this
 * file; every build line that links runtime/rt.c now also links
 * runtime/scheduler.c, runtime/reactor.c and runtime/ctx_switch_x86_64.S,
 * because `spawn` (rt_spawn, below) and `Chan` (rt_chan_send/recv/close,
 * "concurrency" section below) call into them unconditionally. This is the
 * one place that changes for every build line in the repository: `spawn`
 * meaning a green thread, not conditionally OS-thread-or-green-thread, is
 * the whole point (docs/concurrency-decision.md, "The decision being made
 * here, stated precisely"). */
#include "scheduler.h"
#include "reactor.h"

#if RT_HEAPWATCH
/* A statement that exists only in a heap watch build (rt.h, RT_HEAPWATCH). */
#define HW_ONLY(...) __VA_ARGS__

/* Heap watch's two hooks into the object lifecycle (runtime/heapwatch.c,
 * #included at the end of this file): the count word a new object starts
 * with, and the accounting for one about to be freed. */
static inline bool hw_countdown(size_t size);
static Obj *hw_alloc_counted(size_t size, const TypeInfo *ty);
static inline void hw_free(Obj *o);

/* What a collection's store tells heap watch: `v` is now held by the
 * collection `h` -- as an element, a key or a value -- or no longer is. The
 * same test emitted code makes before a field store (rt.h, rt_hw_store):
 * nothing to do unless trace is on or `v` must be adopted into an older
 * epoch. Releasing a value is not "no longer held": its release takes it
 * out of trace's table itself (hw_free). */
#define HW_WHERE_ELEM  0xFFFFFFF1u
#define HW_WHERE_KEY   0xFFFFFFF2u
#define HW_WHERE_VALUE 0xFFFFFFF3u
static void hw_trace_unstore(Obj *h, Obj *v, uint32_t where);
static void hw_trace_drop_holder(Obj *h);
static void hw_fresh_collection(Obj *o);

static inline void hw_hold(Obj *h, int64_t slot, uint32_t where) {
    Obj *v = (Obj *)(intptr_t)slot;
    if (v != NULL && rt_hw_store_needs(h, v)) rt_hw_store_slow(h, v, where);
}

static inline void hw_let_go(Obj *h, int64_t slot, uint32_t where) {
    if (slot != 0 && __atomic_load_n(&rt_hw_tracing, __ATOMIC_RELAXED)) {
        hw_trace_unstore(h, (Obj *)(intptr_t)slot, where);
    }
}

/* Whether a List's or an Array's elements are references: both keep `elem`
 * in the same place. */
static inline bool seq_holds_refs(const Obj *o) {
    return ((const Arr *)o)->elem != NULL;
}

static inline bool hw_tracing(void) {
    return __atomic_load_n(&rt_hw_tracing, __ATOMIC_RELAXED) != 0;
}

/* Whether a store has anything to tell heap watch at all (rt.h). */
static inline bool hw_watching(void) {
    return __atomic_load_n(&rt_hw_watch, __ATOMIC_RELAXED) != 0;
}
#else
#define HW_ONLY(...)
#endif

/* A channel is the one object several threads hold at once, so its header
 * says RC_F_IMMORTAL -- every walk, freeze, copy and uniqueness check already
 * treats it as shared and leaves its header alone -- and its real count is a
 * separate ATOMIC field of the Chan (rt_chan_new), which rt_chan_retain and
 * rt_chan_release change.
 *
 * rc_inc and rc_dec are static inline in rt.h; this file keeps only what
 * can free (rc_dec_last below, rt_chan_release) and, in a counting build,
 * the counters. */
#ifdef RT_COUNT_OPS
void rt_count_rc(bool dec) {
    if (dec) {
        RT_COUNT(rc_dec);
    } else {
        RT_COUNT(rc_inc);
    }
}
#endif

/* --- releasing a graph --------------------------------------------------
 *
 * An object whose count reaches zero is freed there and then, and so is all
 * it was the last to hold, before the decrement returns. There are two ways
 * through the graph, and the type says which (TypeInfo.ordered):
 *
 *   - directly: an object's function frees its parts by calling theirs
 *     (rt.h, rc_dec_to; rc_release_last here for what the runtime holds).
 *     This is for everything that cannot run a destructor, where nobody can
 *     see the order. After RT_FREE_DEPTH calls inside each other the next
 *     object goes to the queue, so a chain of any length is fine;
 *   - through the queue below: for a type that has a destructor or may hold
 *     one. Such an object is never inside one that is freed directly, so the
 *     order of destructors does not depend on the first way at all.
 *
 * The queue: an object's drop function releases what the object holds, so releasing a
 * chain used to cost one C stack frame per link: a 100 000-node linked list
 * segfaulted at -O0 and 200 000 at -O2, on the default 8 MiB stack
 * (docs/destructors-decision.md, "Recursion depth of release"). The depth is
 * the data's and the program chooses the data, so no stack size is the
 * answer; the pending work has to live on the heap.
 *
 * So the FIRST decrement to reach zero owns the release and runs a loop.
 * Every decrement that reaches zero underneath it finds `rc_releasing` set
 * and hands its object to the queue instead of calling back into rc_dec.
 * One frame, whatever the shape of the graph.
 *
 * A QUEUE and not a stack: an object's fields go in in the order its drop
 * function releases them, and a queue takes them out in that order. Across
 * objects the walk is breadth-first where it used to be depth-first. Nothing
 * promised depth-first; what reference §7.1 promises -- a destructor runs
 * before its own object's fields are released -- is unchanged, and so is the
 * order of two separate releases, because the first drains the queue before
 * it returns.
 *
 * Thread-local, because the counts are (reference §8.3): two threads never
 * reach one object, so they never share a queue either.
 *
 * --- and a destructor's body is top-level code -------------------------
 *
 * The queue is the STRUCTURAL walk's, and only the structural walk's: the
 * fields of an object being released, which is what could be a 10 000 000
 * link chain. It is NOT for what a destructor's own body drops.
 *
 * It used to be, because `rc_releasing` covered the whole drain, and that
 * made a destructor's body a different language from the same code at the
 * top level (docs/destructors-decision.md, "A destructor's body is ordinary
 * code"). Measured 2026-09-23, before this: a loop that opens and drops
 * 3 000 files runs fine at the top level and dies at iteration 1021 with
 * EMFILE inside a destructor, because every `File` was queued and none of
 * them closed; 3 000 000 short-lived objects peak at 1.5 MB at the top level
 * and at 212 MB inside a destructor; and an object made and dropped inside a
 * destructor body ran its own `drop` after the enclosing one returned, which
 * reference §4.4 says cannot happen.
 *
 * So `rt_drop_enter` / `rt_drop_leave` bracket the call to a user `drop`
 * body -- emitted by src/back/emit_c/mod.rs, the only place the runtime's release
 * reaches the program -- and give the body a FRESH, empty queue: inside it
 * the first decrement to reach zero owns a drain of its own and runs it
 * before the body's next statement, exactly as at the top level. The outer
 * walk's pending objects are set aside untouched and picked up again
 * afterwards, so its order and its one-frame guarantee are unchanged.
 *
 * Draining the outer queue at that point instead would have been wrong twice
 * over: it releases objects the walk has not reached yet, and it does it
 * from inside the body, which is recursion once per link again.
 */
static void arena_end(RtArena *a);
#define RC_Q_SMALL 64
static _Thread_local RtTyped  rc_q_small[RC_Q_SMALL];
static _Thread_local RtTyped *rc_q;      /* rc_q_small, or a heap buffer */
static _Thread_local size_t rc_q_cap, rc_q_head, rc_q_tail;
static _Thread_local bool rc_releasing;
/* Whether an outer drain is holding rc_q_small. A nested drain -- one
 * started inside a destructor's body -- takes a heap buffer instead, so the
 * two never share the array. Only the nesting pays the malloc. */
static _Thread_local bool rc_q_small_busy;

_Thread_local int rt_free_depth;

/* The memory of an object, from alloc.c; `spare` remembers which kind of
 * block it is (alloc.h). Neither of these, nor a function they are inlined
 * into, may park: they use the heap of the thread they run on (alloc.c,
 * "PARKING"). That is why rt_alloc and rc_free are never inlined here. */
RT_MEM_OUTLINE static void *obj_block(size_t size, unsigned kind) {
    return rt_mem_alloc(size, kind);
}

static inline Obj *obj_new(size_t size, uint32_t rc, unsigned flags, const TypeInfo *ty) {
    /* The header in one store, so the usual kind has its own. */
    unsigned kind = rt_mem_kind(size);
    Obj *o;
    if (__builtin_expect(kind == RT_SPARE_SMALL, 1)) {
        o = rt_mem_alloc(size, RT_SPARE_SMALL);
        if (o == NULL) rt_trap("out of memory");
        *o = (Obj){ .rc = rc, .flags = (uint8_t)flags, .spare = RT_SPARE_SMALL };
    } else {
        o = obj_block(size, kind);
        if (o == NULL) rt_trap("out of memory");
        *o = (Obj){ .rc = rc, .flags = (uint8_t)flags, .spare = (uint16_t)kind };
    }
    /* Only a heap watch build keeps the type. */
    HW_ONLY(o->hw = (uint64_t)(uintptr_t)ty;)
    (void)ty;
    return o;
}

static inline void obj_free(Obj *o) {
    RC_ASSERT((o->flags & RC_F_ARENA) == 0, "an object in an arena was freed on its own");
    RC_ASSERT((o->flags & RC_F_STACK) == 0, "an object in a stack frame was freed");
    rt_mem_free(o, o->spare & RC_SPARE_SOURCE);
}

RT_MEM_OUTLINE void rc_free(Obj *o) {
    HW_ONLY(hw_free(o);)
    RC_TRACK_FREE();
    RT_COUNT(free);
    obj_free(o);
}

/* Run what this object holds, then free it. A type with no reference-typed
 * fields has no drop function at all, so the common case is one predictable
 * branch, not a call. */
static void rc_release(Obj *o, const TypeInfo *ty) {
    if (__builtin_expect((o->flags & (RC_F_ARENA | RC_F_PIECE | RC_F_STACK)) != 0, 0)) {
        if ((o->flags & RC_F_STACK) != 0) {
            ty->drop(o);
            return;
        }
        /* The handle of an arena that has no references left (rt_arena_last). */
        if ((o->flags & RC_F_ARENA) != 0) {
            arena_end(rt_arena_of(o));
            return;
        }
        /* A piece gives up its source. Not a drop function for a str: every
         * one would then pay for the call. */
        if (ty == &rt_str_type) {
            rc_dec(((StrPiece *)o)->owner, ty);
        } else {
            ty->drop(o);
        }
    } else if (ty->drop != NULL) {
        ty->drop(o);
    }
    rc_free(o);
}

/* Hand `o` to the loop that is already running. */
static void rc_enqueue(Obj *o, const TypeInfo *ty) {
    if (rc_q == NULL) {
        if (rc_q_small_busy) {
            /* An outer walk has the array; this drain was started inside a
             * destructor's body. Its own buffer, freed when it drains. */
            rc_q = (RtTyped *)malloc(RC_Q_SMALL * sizeof *rc_q);
            if (rc_q == NULL) {
                rc_release(o, ty);
                return;
            }
        } else {
            rc_q = rc_q_small;
            rc_q_small_busy = true;
        }
        rc_q_cap = RC_Q_SMALL;
    }
    if (rc_q_tail == rc_q_cap && rc_q_head > 0) {
        /* Slide the live span down before growing. A chain enqueues and
         * dequeues one object at a time forever, and without this the
         * buffer would grow once per link. */
        memmove(rc_q, rc_q + rc_q_head, (rc_q_tail - rc_q_head) * sizeof *rc_q);
        rc_q_tail -= rc_q_head;
        rc_q_head = 0;
    }
    if (rc_q_tail == rc_q_cap) {
        size_t cap = rc_q_cap * 2;
        RtTyped *bigger = rc_q == rc_q_small ? (RtTyped *)malloc(cap * sizeof *rc_q)
                                             : (RtTyped *)realloc(rc_q, cap * sizeof *rc_q);
        if (bigger == NULL) {
            /* Out of memory in the middle of freeing memory. Release it here
             * instead, which recurses -- the behaviour this replaced, and
             * correct -- rather than trapping halfway through a graph. */
            rc_release(o, ty);
            return;
        }
        if (rc_q == rc_q_small) {
            memcpy(bigger, rc_q_small, sizeof rc_q_small);
            /* Off the array and onto the heap: a nested drain may have it. */
            rc_q_small_busy = false;
        }
        rc_q = bigger;
        rc_q_cap = cap;
    }
    rc_q[rc_q_tail++] = (RtTyped){ o, ty };
}

/* The last reference to a collection went while the runtime was using it.
 * Cold and out of line, like rt_frozen_trap and for the same reason. */
__attribute__((cold)) static _Noreturn void rt_busy_gone_trap(unsigned flags) {
    if ((flags & RC_F_SORTING) != 0) {
        rt_trap("the last reference to the list went while it was being sorted: "
                "`cmp` dropped the very list `sort` was called on");
    }
    rt_trap("the last reference to the map went while it was being searched: "
            "`hash` or `eq` dropped the very map being looked in");
}

/* The release, out of line so no inline caller sees the free()
 * (docs/ir-v0.md §7.1). Not counted: rc_dec already counted the call.
 *
 * rc_dec_last is the checked whole release, which -DRC_DEBUG's rc_dec calls
 * at a count of one or less: it re-reads the word, asserts the count is
 * above zero, decrements and releases at zero. rc_release_last is the zero
 * case alone, which the plain rc_dec calls once its decrement reached zero. */
void rc_dec_last(Obj *o, const TypeInfo *ty) {
    RC_ASSERT(o->rc > 0, "decrement below zero");
    /* The flags are not part of the count (rt.h): a frozen object is freed
     * like any other when its last reference goes. */
    if (--o->rc != 0) return;
    rc_release_last(o, ty);
}

#if RT_HEAPWATCH && defined(RC_DEBUG)
_Noreturn void rt_ty_trap(const TypeInfo *is, const TypeInfo *said) {
    char msg[320];
    snprintf(msg, sizeof msg, "internal: an object of type `%s` was used as a `%s`",
             is->name != NULL ? is->name : "?", said->name != NULL ? said->name : "?");
    rt_trap(msg);
}
#endif

_Noreturn void rt_count_overflow(void) {
    rt_trap("an object has more than 2147483647 references");
}

void rc_release_last(Obj *o, const TypeInfo *ty) {
    /* Letting go of the last reference to a collection the runtime is in the
     * middle of sorting or probing would free the buffer under it. The
     * callback that did it -- dropping the field the receiver was read from,
     * say -- is the same bug as changing it, and gets the same answer. */
    if (__builtin_expect((o->flags & RC_F_BUSY) != 0, 0)) rt_busy_gone_trap(o->flags);
    if (ty->ordered) {
        rc_release_queued(o, ty);
    } else if (ty->drop == NULL) {
        /* Holds nothing, or is a piece of a str, whose source is never a
         * piece itself: one step, not a chain. */
        rc_release(o, ty);
    } else if (rt_free_enter(o, ty)) {
        ty->drop(o);
        rt_free_leave(o);
    }
}

void rc_release_queued(Obj *o, const TypeInfo *ty) {
    if (rc_releasing) {
        rc_enqueue(o, ty);
        return;
    }
    /* Everything taken from the queue starts from this frame. */
    int depth = rt_free_depth;
    rt_free_depth = 0;
    rc_releasing = true;
    rc_release(o, ty);
    while (rc_q_head < rc_q_tail) {
        RtTyped next = rc_q[rc_q_head++];
        rc_release(next.o, next.ty);
    }
    rc_q_head = 0;
    rc_q_tail = 0;
    /* Give the buffer back, so a program is not left holding one a single big
     * graph needed and LeakSanitizer has nothing to report at exit, and so
     * the next drain -- or a drain nested inside a destructor's body -- finds
     * the small array free. */
    if (rc_q == rc_q_small) {
        rc_q_small_busy = false;
    } else if (rc_q != NULL) {
        free(rc_q);
    }
    rc_q = NULL;
    rc_q_cap = 0;
    rc_releasing = false;
    rt_free_depth = depth;
}

void rt_stack_drop(Obj *o, const TypeInfo *ty) {
    /* Not so marked: a variant that is static, or a place in which a function
     * had nothing to build. */
    if (o == NULL || (o->flags & RC_F_STACK) == 0 || ty->drop == NULL) return;
    /* A destructor's body has a queue of its own, so nobody is at it here. */
    RC_ASSERT(!rc_releasing, "a block ended inside a release");
    if (ty->ordered) {
        rc_release_queued(o, ty);
    } else {
        ty->drop(o);
    }
}

#ifdef RC_DEBUG
void rt_stack_dead(Obj *o, size_t size) {
    memset(o, 0xDB, size);
    o->flags = RC_F_STACK;
    o->rc = 0;
}

void rt_stack_gone_trap(void) {
    rt_trap("internal: an object built by `stack` was used after its block had ended");
}
#endif

/* A user destructor's body runs with a queue of its own: see the note above.
 * Nothing here can fail and nothing allocates -- the whole state is six
 * words, saved in the drop function's own frame. */
void rt_drop_enter(RcDrain *save) {
    save->q = rc_q;
    save->cap = rc_q_cap;
    save->head = rc_q_head;
    save->tail = rc_q_tail;
    save->releasing = rc_releasing;
    save->depth = rt_free_depth;
    rc_q = NULL;
    rc_q_cap = 0;
    rc_q_head = 0;
    rc_q_tail = 0;
    rc_releasing = false;
    rt_free_depth = 0;
}

void rt_drop_leave(RcDrain *save) {
    /* The body drained whatever it started, exactly as the top level does,
     * so there is nothing of its own left to carry. */
    RC_ASSERT(!rc_releasing && rc_q_head == rc_q_tail, "destructor body left a release pending");
    rc_q = save->q;
    rc_q_cap = save->cap;
    rc_q_head = save->head;
    rc_q_tail = save->tail;
    rc_releasing = save->releasing;
    rt_free_depth = save->depth;
}

/* --- the runtime is using this collection ------------------------------
 *
 * docs/reentrancy-decision.md; reference §3.9, §4.4a, §7.4.
 *
 * Three of a type's methods are called BY the runtime, from inside its own
 * operations: `cmp` while a list is being sorted, `hash` and `eq` while a
 * map is being probed (rt.h, TypeInfo). While one of them runs, the runtime
 * is holding state the program could invalidate under it -- the element
 * buffer a `push` reallocates, a slot index a rehash makes meaningless -- so
 * for the length of the operation the receiver is marked, and every path
 * that changes an object refuses a marked one (rt.h, rt_check_mutable).
 *
 * The mark is a bit of the flags the frozen check already loads, so
 * the common case -- no callback at all, or one that touches nothing -- pays
 * two stores per whole operation and nothing per element: measured below 1%
 * on a 1 000 000-element sort, at the noise floor.
 *
 * READING the receiver stays legal, and so does changing anything else: only
 * the collection the runtime is working on is marked, so a callback may sort
 * or fill a different list, and may read this one -- the list is a valid
 * permutation of its elements throughout the merge, and the map is whole
 * until the probe returns.
 *
 * `take` reports whether it was this call that marked the object, so a
 * nested read of the same receiver -- `m.get(k)` inside that map's own `eq`
 * -- does not clear the outer mark when it returns.
 *
 * An immortal object is never marked: it may be in read-only memory, and it
 * does not need the mark -- it reads as frozen, so sorting it already traps, and a module-constant map's keys can
 * only be ints or strs, which run no program code.
 */
static bool rc_guard_take(Obj *o, unsigned flag) {
    if ((o->flags & (RC_F_IMMORTAL | flag)) != 0) return false;
    o->flags |= (uint8_t)flag;
    return true;
}

static void rc_guard_drop(Obj *o, unsigned flag, bool took) {
    if (took) o->flags &= (uint8_t)~flag;
}

/* A `const` block's runtime half (docs/const-decision.md, "`const` is also a
 * block" and "The third decision"; rt.h has the full comment). Not the guard
 * above: that marks one object, and a block freezes everything the named
 * one reaches.
 *
 * The objects frozen are recorded in a list that is also the walk's work
 * queue: an object is marked and appended when first met, and walked when
 * the loop reaches it. The mark is the visited set -- an object already
 * frozen is never appended again, nor walked into -- so a cycle ends, and an
 * object reached twice is frozen and thawed once. */
typedef struct {
    int64_t len;
    int64_t cap;
    RtTyped objs[];
} Held;

#define RC_HELD_BITS (RC_F_FROZEN | RC_F_HELD)

static inline Obj *flat_item(const Flat *l, int64_t i);
static bool holds_any(const Obj *o, const TypeInfo *ty);
static void walk_held(Obj *o, const TypeInfo *ty, VisitFn visit, void *ctx);

static void held_visit(void *ctx, Obj *c, const TypeInfo *ty) {
    Held **hp = (Held **)ctx;
    if (c == NULL || (c->flags & RC_F_FROZEN) != 0 || ty == &rt_str_type) return;
    /* Freezing a handle would say nothing about what is in the arena. */
    if (ty->canon == &rt_arena_type) return;
    Held *h = *hp;
    if (h->len == h->cap) {
        int64_t cap = h->cap * 2;
        h = realloc(h, sizeof(Held) + (size_t)cap * sizeof(RtTyped));
        if (h == NULL) rt_trap("out of memory");
        h->cap = cap;
        *hp = h;
    }
    c->flags |= RC_HELD_BITS;
    h->objs[h->len++] = (RtTyped){ c, ty };
}

int64_t rt_freeze_enter(Obj *o, const TypeInfo *ty) {
    /* An immortal object always has RC_F_FROZEN set too. */
    if (o == NULL || (o->flags & RC_F_FROZEN) != 0 || ty == &rt_str_type) return 0;
    o->flags |= RC_HELD_BITS;
    if (!holds_any(o, ty)) return 1;
    Held *h = malloc(sizeof(Held) + 16 * sizeof(RtTyped));
    if (h == NULL) rt_trap("out of memory");
    h->len = 1;
    h->cap = 16;
    h->objs[0] = (RtTyped){ o, ty };
    for (int64_t i = 0; i < h->len; i++) {
        RtTyped cur = h->objs[i];
        if (cur.ty->canon == &rt_flat_type) {
            /* Its items are objects to whoever changes one. */
            const Flat *l = (const Flat *)cur.o;
            for (int64_t k = 0; k < l->len; k++) held_visit(&h, flat_item(l, k), l->elem);
        } else {
            walk_held(cur.o, cur.ty, held_visit, &h);
        }
    }
    if (h->len == 1) {
        free(h);
        return 1;
    }
    return (int64_t)(intptr_t)h;
}

void rt_freeze_leave(Obj *o, int64_t took) {
    if (took == 0) return;
    if (took == 1) {
        o->flags &= (uint8_t)~RC_HELD_BITS;
        return;
    }
    Held *h = (Held *)(intptr_t)took;
    for (int64_t i = 0; i < h->len; i++) h->objs[i].o->flags &= (uint8_t)~RC_HELD_BITS;
    free(h);
}

/* A piece's reference to its source, by the name heap watch's trace prints. */
static const RtField rt_str_source = { "source", offsetof(StrPiece, owner), -1 };
const TypeInfo rt_str_type = { NULL, NULL, NULL, NULL, NULL, NULL, NULL,
                                &rt_str_type, 0, 1, "str", &rt_str_source, 1, false, 0, NULL };

RT_MEM_OUTLINE Obj *rt_alloc_immortal(size_t size, const TypeInfo *ty) {
    return obj_new(size, 0, RC_F_IMMORTAL | RC_F_FROZEN, ty);
}

RT_MEM_OUTLINE Obj *rt_alloc(size_t size, const TypeInfo *ty) {
    RT_COUNT(alloc);
    /* Heap watch: this object is sampled, or epoch close is on, and it is
     * made out of line with its counting (heapwatch.c, hw_alloc_counted). */
    HW_ONLY(if (hw_countdown(size)) return hw_alloc_counted(size, ty);)
    Obj *o = obj_new(size, 1, 0, ty);
    RC_TRACK_ALLOC();
    return o;
}

/* --- pieces (rt.h, RtPieces) ---------------------------------------------- */

static RtPieces *pieces_of(Obj *o, const TypeInfo *ty) {
    return ty == &rt_bytes_type ? &((Bytes *)o)->pieces : &((Lst *)o)->pieces;
}

/* What a piece was cut from, and NULL for any other object. */
static Obj *piece_owner(const Obj *o, const TypeInfo *ty) {
    if ((o->flags & RC_F_PIECE) == 0) return NULL;
    return ty == &rt_str_type ? ((const StrPiece *)o)->owner : pieces_of((Obj *)o, ty)->owner;
}

/* Whether `o` may hold a reference. Not a question for its type alone: bytes
 * and a list of values hold none, and a piece of one holds its source. */
static bool holds_any(const Obj *o, const TypeInfo *ty) {
    return ty->walk != NULL || (o->flags & RC_F_PIECE) != 0;
}

/* Every reference `o` holds. Those in a piece's slots are its source's. */
static void walk_held(Obj *o, const TypeInfo *ty, VisitFn visit, void *ctx) {
    Obj *owner = piece_owner(o, ty);
    if (owner != NULL) {
        visit(ctx, owner, ty);
    } else if (ty->walk != NULL) {
        ty->walk(o, visit, ctx);
    }
}

/* The source of the piece `o` has one piece less. Its reference is another
 * matter, and released after this. */
static void piece_uncount(Obj *o, const TypeInfo *ty) {
    Obj *owner = pieces_of(o, ty)->owner;
    if ((owner->flags & RC_F_IMMORTAL) != 0) return;
    RtPieces *src = pieces_of(owner, ty);
    if (--src->count == 0) src->end = 0;
}

/* The whole drop function of a piece. */
static void piece_drop(Obj *o, const TypeInfo *ty) {
    piece_uncount(o, ty);
    rc_dec(pieces_of(o, ty)->owner, ty);
}

/* Before anything at or behind `from` is removed from a source, or moved to
 * the front. A piece would show other elements afterwards, or memory that is
 * no longer there. */
static inline void pieces_allow(const RtPieces *src, int64_t from) {
    if (__builtin_expect(from < src->end, 0)) {
        rt_trap("cannot remove what a piece (of slice, substr, trim or split) still refers to; "
                "clone the piece, or let it end first");
    }
}

#include "arena.c"

/* `p`, new and empty, becomes a piece of `o`: from slot or byte `off` of it on,
 * up to its element `end`. */
static Obj *piece_make(Obj *p, Obj *o, const TypeInfo *ty, int64_t off, int64_t end) {
    RtPieces *its = pieces_of(p, ty);
    Obj *owner = piece_owner(o, ty);
    if (owner == NULL) {
        owner = o;
    } else {
        int64_t before = pieces_of(o, ty)->off;
        off += before;
        end += ty == &rt_bytes_type ? before : before / (((Lst *)o)->elem == &rt_iface_type ? 2 : 1);
    }
    p->flags |= RC_F_PIECE;
    its->owner = owner;
    its->off = off;
    if ((owner->flags & RC_F_IMMORTAL) != 0) return p;
    RtPieces *src = pieces_of(owner, ty);
    src->count++;
    if (end > src->end) src->end = end;
    rc_inc(owner);
    rt_arena_hold(p, ty, owner, ty);
    HW_ONLY(if (hw_watching()) hw_hold(p, (int64_t)(intptr_t)owner, (uint32_t)((char *)&its->owner - (char *)p));)
    return p;
}

Obj *rt_concat(Obj *a, Obj *b) {
    const Str *x = (const Str *)a;
    const Str *y = (const Str *)b;

    int64_t n;
    if (__builtin_add_overflow(x->len, y->len, &n)) rt_trap("string too long");

    /* One block: header, then bytes, then a NUL so the data is also a valid
     * C string. Strings hold no references, so no drop function. */
    Str *s = (Str *)rt_alloc(sizeof(Str) + (size_t)n + 1, &rt_str_type);

    char *buf = (char *)(s + 1);
    RT_COUNT_N(text_copied, n);
    memcpy(buf, x->data, (size_t)x->len);
    memcpy(buf + x->len, y->data, (size_t)y->len);
    buf[n] = '\0';

    s->len = n;
    s->data = buf;
    return (Obj *)s;
}

bool rt_str_eq(Obj *a, Obj *b) {
    const Str *x = (const Str *)a;
    const Str *y = (const Str *)b;
    if (x == y) return true;
    if (x->len != y->len) return false;
    return memcmp(x->data, y->data, (size_t)x->len) == 0;
}

/* A str is immutable, so a copy is indistinguishable by value -- but not by
 * IDENTITY, and identity is what a thread boundary cares about. Sending a
 * string you also keep needs a second object, not a second reference. */
static Obj *str_bytes(RtPlace at, const char *src, int64_t n) {
    Str *s = (Str *)alloc_in(at, sizeof(Str) + (size_t)n + 1, &rt_str_type);
    char *buf = (char *)(s + 1);
    RT_COUNT_N(text_copied, n);
    memcpy(buf, src, (size_t)n);
    buf[n] = '\0';
    s->len = n;
    s->data = buf;
    return (Obj *)s;
}

static Obj *str_copy(RtPlace at, Obj *o) {
    const Str *x = (const Str *)o;
    return str_bytes(at, x->data, x->len);
}

Obj *rt_str_clone(Obj *o) {
    return str_copy(RT_HEAP, o);
}

/* ---- strings ----------------------------------------------------------
 *
 * A str is always valid UTF-8 (reference §3, docs/text-decision.md), and
 * every function here that makes one keeps it so. Sizes and offsets are in
 * BYTES -- O(1), and what files and sockets speak -- so `size()` is a byte
 * count and `substr` takes byte offsets, which must land on a character
 * boundary. Code points are language source, lib/__text.m31.
 *
 * Why the rest cannot break validity, so nobody has to re-derive it: concat,
 * repeat and join put whole valid strings side by side; trim and the case
 * conversions touch only ASCII bytes, and UTF-8 never uses an ASCII byte
 * inside a multi-byte character; split and find match a valid needle, which
 * begins with a non-continuation byte and ends a character, so a match can
 * only start and end on boundaries. The doors from outside -- bytes.utf8(),
 * and through it io, fs and os -- check.
 *
 * substr, split and trim copy no bytes: they give back pieces (rt.h,
 * StrPiece). A str never changes, so a piece of one cannot be told from a
 * copy except by what it keeps alive, and by who else counts the source
 * (rt_check_unique). `clone` makes the copy.
 */

/* Defined with the collections below; a string joins a List of them. */
static int64_t *slots(Obj *o);
static inline int64_t seq_len(const Obj *o);

/* memcpy for text that is usually a word or a separator: up to 16 bytes as two
 * loads that may overlap, without a call. Reads and writes no byte outside
 * the `n`. */
static inline void copy_text(char *to, const char *from, int64_t n) {
    if (n > 16) {
        memcpy(to, from, (size_t)n);
    } else if (n >= 8) {
        uint64_t a, b;
        memcpy(&a, from, 8);
        memcpy(&b, from + n - 8, 8);
        memcpy(to, &a, 8);
        memcpy(to + n - 8, &b, 8);
    } else if (n >= 4) {
        uint32_t a, b;
        memcpy(&a, from, 4);
        memcpy(&b, from + n - 4, 4);
        memcpy(to, &a, 4);
        memcpy(to + n - 4, &b, 4);
    } else if (n > 0) {
        char a = from[0], b = from[n / 2], c = from[n - 1];
        to[0] = a;
        to[n / 2] = b;
        to[n - 1] = c;
    }
}

/* One allocation, header and bytes together, with a NUL so the data is also
 * a valid C string. */
static Obj *str_new(const char *src, int64_t n) {
    Str *s = (Str *)rt_alloc(sizeof(Str) + (size_t)n + 1, &rt_str_type);
    char *buf = (char *)(s + 1);
    RT_COUNT_N(text_copied, n);
    copy_text(buf, src, n);
    buf[n] = '\0';
    s->len = n;
    s->data = buf;
    return (Obj *)s;
}

static Str str_empty = { RT_STATIC_HDR(0, &rt_str_type), 0, "" };

static inline Obj *text_owner(Obj *o) {
    return (o->flags & RC_F_PIECE) != 0 ? ((StrPiece *)o)->owner : o;
}

/* A string that points at `n` bytes it does not hold. */
static Obj *str_view(RtPlace at, const char *src, int64_t n) {
    Str *p = (Str *)alloc_in(at, sizeof(Str), &rt_str_type);
    p->len = n;
    p->data = src;
    return &p->hdr;
}

/* str_piece in an arena: the piece holds nothing itself, its arena holds the
 * source. Out of line, for the sake of the one on the heap. */
__attribute__((noinline)) static Obj *str_piece_in(RtPlace at, Obj *o, int64_t from, int64_t n) {
    const Str *s = (const Str *)o;
    if (n == 0) return &str_empty.hdr;
    if (!arena_hold_text(rt_arena_of(at.arena), text_owner(o))) return str_bytes(at, s->data + from, n);
    return str_view(at, s->data + from, n);
}

/* Bytes `from .. from + n` of `o`, as a piece; the caller gets a reference. */
static Obj *str_piece(RtPlace at, Obj *o, int64_t from, int64_t n) {
    if (at.arena != NULL) return str_piece_in(at, o, from, n);
    const Str *s = (const Str *)o;
    if (n == 0) return &str_empty.hdr;
    if (n == s->len) {
        rc_inc(o);
        return o;
    }
    Obj *owner = text_owner(o);
    if ((owner->flags & (RC_F_IMMORTAL | RC_F_ARENA)) != 0) {
        /* A string on the heap holds nothing of an arena, so that an arena
         * can hold any (arena.c, "pointing out"). */
        if ((owner->flags & RC_F_ARENA) != 0) return str_new(s->data + from, n);
        /* A literal's bytes are always there, so a piece of one has nothing
         * to hold, and is a string like any other. */
        return str_view(RT_HEAP, s->data + from, n);
    }
    StrPiece *p = (StrPiece *)rt_alloc(sizeof(StrPiece), &rt_str_type);
    p->str.len = n;
    p->str.data = s->data + from;
    p->str.hdr.flags = RC_F_PIECE;
    p->owner = owner;
    rc_inc(owner);
    HW_ONLY(if (hw_watching()) hw_hold(&p->str.hdr, (int64_t)(intptr_t)owner, offsetof(StrPiece, owner));)
    return &p->str.hdr;
}

/* Is byte offset `i` of `s` the start of a character (or the end)? A str is
 * valid UTF-8, so the only non-boundary is a continuation byte, 10xxxxxx. */
static bool on_boundary(const Str *s, int64_t i) {
    return i == s->len || ((unsigned char)s->data[i] & 0xC0) != 0x80;
}

/* Byte offsets, half-open, and an out-of-range one traps the way an
 * out-of-range index does: it is a bug at the call site, not a condition to
 * handle.
 *
 * An offset inside a character traps too -- Rust's rule for &s[a..b]. The
 * alternatives were worse: a result holding half a character would break
 * the one promise a str makes (it is valid UTF-8, reference §3), and
 * rounding the offset to a boundary would hand back a string of a length the
 * caller did not ask for. Offsets a program gets from the language --
 * index_of, size(), a scan for an ASCII delimiter with byte_at -- are
 * always on a boundary, so only arithmetic on a guess lands here. */
Obj *rt_str_substr(Obj *o, int64_t from, int64_t to) {
    return rt_str_substr_in(RT_HEAP, o, from, to);
}

Obj *rt_str_substr_in(RtPlace at, Obj *o, int64_t from, int64_t to) {
    const Str *s = (const Str *)o;
    if (from < 0 || to < from || to > s->len) rt_trap("substring range out of bounds");
    int64_t bad = !on_boundary(s, from) ? from : !on_boundary(s, to) ? to : -1;
    if (bad >= 0) {
        char msg[96];
        snprintf(msg, sizeof msg,
                 "substring offset %" PRId64 " is inside a character, not on a UTF-8 boundary",
                 bad);
        rt_trap(msg);
    }
    return str_piece(at, o, from, to - from);
}

/* The first `n` in `h` at or after `from`, or -1; `n` is not empty. memchr
 * finds the candidates, so text without the needle's first byte goes by many
 * bytes at a time. */
static int64_t str_search(const Str *h, const Str *n, int64_t from) {
    const char *base = h->data;
    int64_t last = h->len - n->len;
    for (int64_t i = from; i <= last; i++) {
        const char *hit = memchr(base + i, (unsigned char)n->data[0], (size_t)(last - i + 1));
        if (hit == NULL) return -1;
        i = hit - base;
        if (n->len == 1 || memcmp(hit + 1, n->data + 1, (size_t)n->len - 1) == 0) return i;
    }
    return -1;
}

/* -1 for absent; the lowering turns it into a None. An empty needle is found
 * at 0, which is what every library that answers this question says. */
int64_t rt_str_find(Obj *o, Obj *needle) {
    const Str *n = (const Str *)needle;
    return n->len == 0 ? 0 : str_search((const Str *)o, n, 0);
}

/* `s.index_of(sub, from: i)`: the first match starting at or after byte
 * offset `from`, or -1. The search starts in place -- no copy of the tail --
 * so a loop that resumes at `hit + sub.size()` stays linear in the text.
 * `from` is an offset the program computed, so it obeys rt_str_substr's
 * rules: out of range or inside a character traps. An empty needle is found
 * at `from` itself, as CPython's `"hello".find("", 5) == 5`. */
int64_t rt_str_find_from(Obj *o, Obj *needle, int64_t from) {
    const Str *h = (const Str *)o;
    const Str *n = (const Str *)needle;
    if (from < 0 || from > h->len) {
        char msg[128];
        snprintf(msg, sizeof msg,
                 "index_of(): from offset %" PRId64 " is out of bounds for a str of %" PRId64
                 " bytes",
                 from, h->len);
        rt_trap(msg);
    }
    if (!on_boundary(h, from)) {
        char msg[96];
        snprintf(msg, sizeof msg,
                 "index_of(): from offset %" PRId64 " is inside a character, not on a UTF-8 boundary",
                 from);
        rt_trap(msg);
    }
    if (n->len == 0) return from;
    return str_search(h, n, from);
}

bool rt_str_starts_with(Obj *o, Obj *p) {
    const Str *s = (const Str *)o;
    const Str *q = (const Str *)p;
    if (q->len > s->len) return false;
    return memcmp(s->data, q->data, (size_t)q->len) == 0;
}

bool rt_str_ends_with(Obj *o, Obj *p) {
    const Str *s = (const Str *)o;
    const Str *q = (const Str *)p;
    if (q->len > s->len) return false;
    return memcmp(s->data + (s->len - q->len), q->data, (size_t)q->len) == 0;
}

static bool is_space(char c) {
    return c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\f' || c == '\v';
}

Obj *rt_str_trim(Obj *o) {
    return rt_str_trim_in(RT_HEAP, o);
}

Obj *rt_str_trim_in(RtPlace at, Obj *o) {
    const Str *s = (const Str *)o;
    int64_t a = 0;
    int64_t b = s->len;
    while (a < b && is_space(s->data[a])) a++;
    while (b > a && is_space(s->data[b - 1])) b--;
    return str_piece(at, o, a, b - a);
}

/* ASCII only, deliberately: anything else needs a Unicode table this
 * language has no business carrying, and a half-done one would be worse
 * than an honest limit. */
Obj *rt_str_case(Obj *o, bool upper) {
    const Str *s = (const Str *)o;
    Obj *out = str_new(s->data, s->len);
    char *buf = (char *)(((Str *)out) + 1);
    for (int64_t i = 0; i < s->len; i++) {
        char c = buf[i];
        if (upper && c >= 'a' && c <= 'z') buf[i] = (char)(c - 32);
        if (!upper && c >= 'A' && c <= 'Z') buf[i] = (char)(c + 32);
    }
    return out;
}

Obj *rt_str_repeat(Obj *o, int64_t n) {
    const Str *s = (const Str *)o;
    if (n < 0) rt_trap("cannot repeat a string a negative number of times");
    int64_t total;
    if (__builtin_mul_overflow(s->len, n, &total)) rt_trap("string too long");
    Str *out = (Str *)rt_alloc(sizeof(Str) + (size_t)total + 1, &rt_str_type);
    char *buf = (char *)(out + 1);
    RT_COUNT_N(text_copied, total);
    /* An empty string repeated any number of times is empty. Without this
     * the overflow guard above passes -- the total really is 0 -- and the
     * loop then runs n no-op iterations, which for a large n never ends. */
    if (s->len > 0) {
        for (int64_t i = 0; i < n; i++) {
            memcpy(buf + i * s->len, s->data, (size_t)s->len);
        }
    }
    buf[total] = '\0';
    out->len = total;
    out->data = buf;
    return (Obj *)out;
}

/* Splitting on an EMPTY separator would have no answer that is not
 * arbitrary, so it traps rather than picking one. */
Obj *rt_str_split(Obj *o, Obj *sep) {
    return rt_str_split_in(RT_HEAP, o, sep);
}

Obj *rt_str_split_in(RtPlace at, Obj *o, Obj *sep) {
    const Str *s = (const Str *)o;
    const Str *d = (const Str *)sep;
    if (d->len == 0) rt_trap("cannot split on an empty separator");

    Obj *out = rt_list_new_in(at, &rt_str_type);
    int64_t start = 0;
    for (int64_t i; (i = str_search(s, d, start)) >= 0; start = i + d->len) {
        rt_list_push(out, (int64_t)(intptr_t)str_piece(at, o, start, i - start));
    }
    rt_list_push(out, (int64_t)(intptr_t)str_piece(at, o, start, s->len - start));
    return out;
}

/* Parsing answers "did it parse", so it returns a sentinel the lowering turns
 * into an Option. The WHOLE string has to be consumed and it may not be
 * empty: "12abc" is not a number, and neither is "". Surrounding whitespace
 * is not accepted either -- trim first if that is what you meant. */
bool rt_str_parse_int(Obj *o, int64_t *out) {
    const Str *s = (const Str *)o;
    if (s->len == 0) return false;

    int64_t i = 0;
    bool neg = false;
    if (s->data[0] == '-' || s->data[0] == '+') {
        neg = s->data[0] == '-';
        i = 1;
        if (s->len == 1) return false;
    }
    int64_t n = 0;
    for (; i < s->len; i++) {
        char c = s->data[i];
        if (c < '0' || c > '9') return false;
        /* Overflow is "does not fit", not a wrap and not a trap: the caller
         * asked whether this parses, and out of range is one way it does
         * not. Accumulating negatively keeps INT64_MIN reachable. */
        if (__builtin_mul_overflow(n, (int64_t)10, &n)) return false;
        if (__builtin_sub_overflow(n, (int64_t)(c - '0'), &n)) return false;
    }
    if (!neg) {
        if (n == INT64_MIN) return false;
        n = -n;
    }
    *out = n;
    return true;
}

/* `v` in decimal, ending just before `end`; where it starts. At most 20
 * bytes. By hand rather than snprintf: printing and converting ints are the
 * hottest paths there are, and the unsigned magnitude is what makes
 * INT64_MIN safe. */
static char *int_digits(char *end, int64_t v) {
    uint64_t m = v < 0 ? (uint64_t)0 - (uint64_t)v : (uint64_t)v;
    do {
        *--end = (char)('0' + m % 10);
        m /= 10;
    } while (m != 0);
    if (v < 0) *--end = '-';
    return end;
}

Obj *rt_int_to_str(int64_t n) {
    char buf[24];
    char *end = buf + sizeof buf;
    char *p = int_digits(end, n);
    return str_new(p, end - p);
}

Obj *rt_bool_to_str(bool b) {
    return b ? str_new("true", 4) : str_new("false", 5);
}

Obj *rt_str_join(Obj *parts, Obj *sep) {
    const Str *d = (const Str *)sep;
    int64_t n = seq_len(parts);
    int64_t *el = slots(parts);

    int64_t total = 0;
    for (int64_t i = 0; i < n; i++) {
        const Str *p = (const Str *)(intptr_t)el[i];
        if (__builtin_add_overflow(total, p->len, &total)) rt_trap("string too long");
    }
    if (n > 1) {
        int64_t gaps;
        if (__builtin_mul_overflow(d->len, n - 1, &gaps)) rt_trap("string too long");
        if (__builtin_add_overflow(total, gaps, &total)) rt_trap("string too long");
    }

    Str *out = (Str *)rt_alloc(sizeof(Str) + (size_t)total + 1, &rt_str_type);
    char *buf = (char *)(out + 1);
    RT_COUNT_N(text_copied, total);
    int64_t at = 0;
    for (int64_t i = 0; i < n; i++) {
        const Str *p = (const Str *)(intptr_t)el[i];
        if (i > 0 && d->len > 0) {
            copy_text(buf + at, d->data, d->len);
            at += d->len;
        }
        copy_text(buf + at, p->data, p->len);
        at += p->len;
    }
    buf[total] = '\0';
    out->len = total;
    out->data = buf;
    return (Obj *)out;
}

/* ---- standard output -------------------------------------------------- */

/* print goes to fd 1 through the sys layer, buffered here rather than by C
 * stdio, so that the raw backend really does print without the C library
 * and both backends buffer identically.
 *
 * The rules are stdio's, because they are the ones a program's output
 * ordering has always depended on:
 *
 *   - fully buffered when stdout is a pipe or a file, flushed when the
 *     buffer fills and at exit;
 *   - flushed after every line when stdout is a terminal, so an
 *     interactive program's output appears when it is printed;
 *   - flushed before anything is written to stderr and before a trap
 *     aborts, so the two streams interleave in program order.
 *
 * One print is one line, and it is appended under the lock as a whole, so
 * spawned threads printing at once interleave by line, never mid-line --
 * the guarantee glibc's locked stdio gave. 64 KiB is the default capacity
 * of a Linux pipe: a full buffer is one write that does not block on a
 * reader that is keeping up. */
#define OUT_CAP 65536
static char out_buf[OUT_CAP];
static size_t out_len;
static bool out_line_mode;
static pthread_mutex_t out_lock = PTHREAD_MUTEX_INITIALIZER;

/* All of it, across short writes and signals. Any other failure -- a closed
 * pipe, a full disk -- has nobody to report to: print returns nothing, and
 * stdio discarded the output the same way. */
static void write_all(int64_t fd, const char *p, size_t n) {
    while (n > 0) {
        int64_t r = sys_write(fd, p, (int64_t)n);
        if (r == -SYS_EINTR) continue;
        if (r <= 0) return;
        p += r;
        n -= (size_t)r;
    }
}

static void out_flush_locked(void) {
    write_all(1, out_buf, out_len);
    out_len = 0;
}

static void out_put_locked(const char *p, size_t n) {
    if (out_len + n > OUT_CAP) {
        out_flush_locked();
        /* Larger than the whole buffer: copying it through in pieces would
         * only add writes. */
        if (n > OUT_CAP) {
            write_all(1, p, n);
            return;
        }
    }
    memcpy(out_buf + out_len, p, n);
    out_len += n;
}

void rt_out_flush(void) {
    pthread_mutex_lock(&out_lock);
    out_flush_locked();
    pthread_mutex_unlock(&out_lock);
}

/* `p[0..n]` and a newline, as one line. */
void rt_out_line(const char *p, size_t n) {
    pthread_mutex_lock(&out_lock);
    out_put_locked(p, n);
    out_put_locked("\n", 1);
    if (out_line_mode) out_flush_locked();
    pthread_mutex_unlock(&out_lock);
}

/* Whether stdout is a terminal is asked once: stdio decides its buffering
 * mode at the first write and never again, and so does this. The exit
 * flush is registered here too. rc_debug.h's leak report is another atexit
 * handler, and handlers run in reverse order of registration, which is not
 * fixed between two constructors -- so that report flushes for itself
 * rather than relying on running before this one. */
__attribute__((constructor)) static void out_init(void) {
    out_line_mode = sys_isatty(1) == 1;
    atexit(rt_out_flush);
    /* Registered after the flush, so it runs BEFORE it: handlers run in
     * reverse order, and the last thing a program prints should go out to a
     * terminal that is already itself again. This is the exit path's half of
     * what rt_trap does for the abort path -- it is what covers `os.exit`,
     * which abandons every live object and so runs no destructor. */
    atexit(rt_term_restore);
}

void rt_print(int64_t v) {
    char buf[24];
    char *end = buf + sizeof buf;
    char *p = int_digits(end, v);
    rt_out_line(p, (size_t)(end - p));
}

/* rt_f2i_checked's trap (the conversion itself is inline in rt.h). */
void rt_f2i_trap(double x) {
    if (x != x) rt_trap("cannot convert NaN to int");
    rt_trap("float is out of range for int");
}

/* ---- fma: x * y + z rounded once -----------------------------------------
 *
 * rt.h's rt_ffma uses the CPU's fused multiply-add where there is one; this
 * is the rest. rt_fma_hw is the instruction, compiled for FMA whatever the
 * build's target, and only called after __builtin_cpu_supports("fma").
 *
 * rt_fma_soft is exact integer arithmetic: the 106-bit product of the two
 * significands and z's significand are aligned in 128 bits, with every bit
 * shifted out kept as a sticky bit, added, and rounded once to nearest-even,
 * subnormal and overflowing results included. When the shift drops bits the
 * larger operand is at least 2^125 and the smaller below 2^105, so the sum
 * keeps 70 bits above the sticky bit and the rounding is exact. */
#if (defined(__x86_64__) || defined(__amd64__)) && !defined(__FMA__) && \
    (defined(__GNUC__) || defined(__clang__))
__attribute__((target("fma"))) double rt_fma_hw(double x, double y, double z) {
    return __builtin_fma(x, y, z);
}
#endif

static uint64_t rt_dbits(double x) {
    uint64_t b;
    memcpy(&b, &x, sizeof b);
    return b;
}

static double rt_bitsd(uint64_t b) {
    double x;
    memcpy(&x, &b, sizeof x);
    return x;
}

/* A finite nonzero |x| as m * 2^e, m an integer below 2^53. */
static void rt_fsplit(double x, uint64_t *m, int *e) {
    uint64_t b = rt_dbits(x) & 0x7FFFFFFFFFFFFFFFull;
    int field = (int)(b >> 52);
    *m = b & 0xFFFFFFFFFFFFFull;
    if (field == 0) {
        *e = -1074;
    } else {
        *m |= 1ull << 52;
        *e = field - 1075;
    }
}

static int rt_msb128(unsigned __int128 v) {
    uint64_t hi = (uint64_t)(v >> 64);
    if (hi) return 127 - __builtin_clzll(hi);
    return 63 - __builtin_clzll((uint64_t)v);
}

double rt_fma_soft(double x, double y, double z) {
    double ax = x < 0 ? -x : x, ay = y < 0 ? -y : y, az = z < 0 ? -z : z;
    /* A NaN or infinite factor, or a zero one: x * y is exact or already
     * special, and one addition gives what a fused one would, signed zeros
     * too. */
    if (!(ax <= 1.7976931348623157e308 && ay <= 1.7976931348623157e308) || x == 0 || y == 0) {
        return x * y + z;
    }
    /* Finite factors and an infinite or NaN z: the exact product is
     * finite, so z is the answer, even where x * y alone would overflow. */
    if (!(az <= 1.7976931348623157e308)) return z;
    /* A zero z adds nothing: the answer is the product rounded once. Not
     * x * y + z, which would turn a product that rounds to -0 into +0. */
    if (z == 0) return x * y;
    int sign_p = (rt_dbits(x) ^ rt_dbits(y)) >> 63;
    int sign_z = rt_dbits(z) >> 63;
    uint64_t mx, my, mz;
    int ex, ey, ez;
    rt_fsplit(x, &mx, &ex);
    rt_fsplit(y, &my, &ey);
    rt_fsplit(z, &mz, &ez);
    /* Each operand with its top bit at 125: two bits of headroom for the
     * carry of an addition. */
    unsigned __int128 p = (unsigned __int128)mx * my;
    int ep = ex + ey;
    int shift = 125 - rt_msb128(p);
    p <<= shift;
    ep -= shift;
    unsigned __int128 q = mz;
    shift = 125 - rt_msb128(q);
    q <<= shift;
    ez -= shift;
    /* Big gets the larger exponent; small is aligned to it. */
    unsigned __int128 big = p, small = q;
    int e = ep, e_small = ez, sign_big = sign_p, sign_small = sign_z;
    if (ez > ep || (ez == ep && q > p)) {
        big = q; small = p; e = ez; e_small = ep; sign_big = sign_z; sign_small = sign_p;
    }
    int gap = e - e_small;
    if (gap >= 128) {
        small = 1; /* sticky only */
    } else if (gap > 0) {
        unsigned __int128 lost = small & (((unsigned __int128)1 << gap) - 1);
        small = (small >> gap) | (lost != 0);
    }
    unsigned __int128 r;
    int sign = sign_big;
    if (sign_big == sign_small) {
        r = big + small;
    } else {
        r = big - small;
        if (r == 0) return 0.0; /* exact cancellation is +0 in nearest */
    }
    /* r * 2^e, r < 2^127. The answer's exponent, and how many bits fit. */
    int top = rt_msb128(r);
    int exponent = top + e;
    if (exponent > 1023) return sign ? -__builtin_inf() : __builtin_inf();
    int keep = 53;
    if (exponent < -1022) keep = 53 - (-1022 - exponent);
    int drop = top + 1 - keep;
    uint64_t m;
    if (keep <= 0) {
        /* Below half the smallest subnormal unless exactly at it. */
        /* keep == 0 is [2^-1075, 2^-1074): above the halfway point it
         * rounds up to the smallest subnormal, at it to even (zero). */
        int above_half = keep == 0 && (r & ~((unsigned __int128)1 << top)) != 0;
        m = above_half ? 1 : 0;
        drop = 0;
    } else if (drop > 0) {
        unsigned __int128 rest = r & (((unsigned __int128)1 << drop) - 1);
        unsigned __int128 half = (unsigned __int128)1 << (drop - 1);
        m = (uint64_t)(r >> drop);
        if (rest > half || (rest == half && (m & 1))) m++;
    } else {
        m = (uint64_t)(r << -drop);
    }
    /* m * 2^(exponent - 52) for a normal answer, m * 2^-1074 for a
     * subnormal one; a carry out of the significand lands in the exponent
     * field, which is what it means. */
    uint64_t bits;
    if (keep == 53) {
        bits = ((uint64_t)(exponent + 1022) << 52) + m;
    } else {
        bits = m;
    }
    if ((bits >> 52) >= 0x7FF) return sign ? -__builtin_inf() : __builtin_inf();
    return rt_bitsd(bits | ((uint64_t)sign << 63));
}

void rt_print_bool(bool v) {
    if (v) {
        rt_out_line("true", 4);
    } else {
        rt_out_line("false", 5);
    }
}

void rt_print_str(Obj *o) {
    const Str *s = (const Str *)o;
    /* By length, not by NUL: the string may contain NUL bytes, and len is
     * authoritative. */
    rt_out_line(s->data, (size_t)s->len);
}

/* ---- collections ------------------------------------------------------ */

/* A slot of a collection, or of a channel's buffer, counted, released and
 * walked by the collection's element type (rt.h, Arr). A slot can be NULL:
 * an enum's NULL variant (rt.h, struct Obj), or an array a literal has not
 * filled yet (rt_array_blank). */

/* Slots one element takes. */
static inline int64_t elem_slots(const TypeInfo *elem) {
    return elem == &rt_iface_type ? 2 : 1;
}

static inline RtIface slot_iface(int64_t slot, int64_t vt) {
    return (RtIface){ (Obj *)(intptr_t)slot, (const RtVt *)(intptr_t)vt };
}

/* `vt` is the slot beside it, read only for an interface value. */
static inline void elem_inc(int64_t slot, int64_t vt, const TypeInfo *elem) {
    Obj *o = (Obj *)(intptr_t)slot;
    if (o == NULL) return;
    if (__builtin_expect(elem == &rt_chan_type, 0)) {
        rt_chan_retain(o);
    } else if (elem == &rt_iface_type) {
        rt_iface_retain(slot_iface(slot, vt));
    } else {
        rc_inc(o);
    }
}

static inline void elem_dec(int64_t slot, int64_t vt, const TypeInfo *elem) {
    Obj *o = (Obj *)(intptr_t)slot;
    if (o == NULL) return;
    if (__builtin_expect(elem == &rt_chan_type, 0)) {
        rt_chan_release(o);
    } else if (elem == &rt_iface_type) {
        rt_iface_release(slot_iface(slot, vt));
    } else {
        rc_dec(o, elem);
    }
}

static inline void elem_walk(int64_t slot, int64_t vt, const TypeInfo *elem, VisitFn visit, void *ctx) {
    Obj *o = (Obj *)(intptr_t)slot;
    if (o == NULL) return;
    visit(ctx, o, elem == &rt_iface_type ? ((const RtVt *)(intptr_t)vt)->ty : elem);
}

/* `n` elements at `d`. */
static void slots_inc(const int64_t *d, int64_t n, const TypeInfo *elem) {
    int64_t w = elem_slots(elem);
    for (int64_t i = 0; i < n; i++) elem_inc(d[i * w], d[i * w + w - 1], elem);
}

static void slots_dec(const int64_t *d, int64_t n, const TypeInfo *elem) {
    int64_t w = elem_slots(elem);
    for (int64_t i = 0; i < n; i++) elem_dec(d[i * w], d[i * w + w - 1], elem);
}

static void slots_walk(const int64_t *d, int64_t n, const TypeInfo *elem, VisitFn visit, void *ctx) {
    int64_t w = elem_slots(elem);
    for (int64_t i = 0; i < n; i++) elem_walk(d[i * w], d[i * w + w - 1], elem, visit, ctx);
}

/* These three -- and the emitted `drop_T` that releases a struct's fields --
 * release in place, walking a structure while its elements' destructors run.
 * That is the shape docs/reentrancy-decision.md forbids everywhere else, and
 * it is safe here for a reason that holds only here: a drop function runs
 * when the count has reached ZERO, so no reference to this object exists for
 * the program to reach it through. A destructor that could name it would be
 * holding one, and the count would not be zero. The one way to acquire one
 * during the walk -- storing `this` somewhere that outlives the call -- is
 * the resurrection trap (src/back/emit_c/mod.rs). A cycle would be the exception, and
 * a cycle is never released at all (reference §7.1).
 *
 * So the elements' own destructors cannot see these containers, and nothing
 * detaches. Every path that releases while the structure IS reachable --
 * rt_list_clear, rt_map_clear, rt_map_remove, rt_map_set -- does. */
static void arr_drop_refs(Obj *o) {
    Arr *a = (Arr *)o;
    slots_dec(a->data, a->len, a->elem);
}

/* Bytes for `n` elements of `per` slots each plus a `head` header, trapping rather than wrapping.
 *
 * `sizeof(T) * n` is a silent wrap on a 64-bit size_t: 2^61 elements times 8
 * bytes is 0, which allocates a 16-byte block that the caller then writes as
 * if it held 2^61 elements. rt_concat already guards its length this way;
 * these paths did not. */
static size_t slot_bytes(size_t head, int64_t n, int64_t per) {
    size_t bytes;
    if (n < 0) rt_trap("length cannot be negative");
    if (__builtin_mul_overflow((size_t)n, (size_t)per * sizeof(int64_t), &bytes))
        rt_trap("length too large");
    if (__builtin_add_overflow(bytes, head, &bytes))
        rt_trap("length too large");
    return bytes;
}

/* The bytes of a List's buffer. */
static size_t lst_bytes(const Lst *l) {
    return slot_bytes(0, l->cap, elem_slots(l->elem));
}

static void lst_drop_refs(Obj *o) {
    if (__builtin_expect((o->flags & RC_F_PIECE) != 0, 0)) {
        piece_drop(o, &rt_lst_ref_type);
        return;
    }
    Lst *l = (Lst *)o;
    slots_dec(l->data, l->len, l->elem);
    rt_buf_free(l->data, lst_bytes(l));
}

/* The source of a piece is of the same type, and goes in the same order. */
static void lst_drop_ord(Obj *o) {
    if (__builtin_expect((o->flags & RC_F_PIECE) != 0, 0)) {
        piece_drop(o, &rt_lst_ord_type);
        return;
    }
    lst_drop_refs(o);
}

static void lst_drop_vals(Obj *o) {
    if (__builtin_expect((o->flags & RC_F_PIECE) != 0, 0)) {
        piece_drop(o, &rt_lst_val_type);
        return;
    }
    rt_buf_free(((Lst *)o)->data, lst_bytes((Lst *)o));
}

/* Walks report references; they do not release them. A piece never gets to
 * the one of a list (walk_held). A channel has none of
 * these: its header reads as immortal (rt_chan_new), and the uniqueness
 * check skips immortals. */
static void arr_walk_refs(Obj *o, VisitFn visit, void *ctx) {
    Arr *a = (Arr *)o;
    slots_walk(a->data, a->len, a->elem, visit, ctx);
}

static void lst_walk_refs(Obj *o, VisitFn visit, void *ctx) {
    Lst *l = (Lst *)o;
    slots_walk(l->data, l->len, l->elem, visit, ctx);
}

/* A piece's reference to its source, as rt_str_source. */
static const RtField rt_lst_source = { "source", offsetof(Lst, pieces), -1 };
static const RtField rt_bytes_source = { "source", offsetof(Bytes, pieces), -1 };

const TypeInfo rt_arr_val_type = { NULL, NULL, NULL, NULL, NULL, NULL, NULL,
                                   &rt_arr_val_type, 0, 2, "Array", NULL, 0, false, 0, NULL };
const TypeInfo rt_arr_ref_type = { arr_drop_refs, arr_walk_refs, NULL, NULL,
                                   NULL, NULL, NULL,
                                   &rt_arr_ref_type, 0, 3, "Array", NULL, 0, false, 0, NULL };
const TypeInfo rt_lst_val_type = { lst_drop_vals, NULL, NULL, NULL,
                                   NULL, NULL, NULL,
                                   &rt_lst_val_type, 0, 4, "List", &rt_lst_source, 1, false, 0, NULL };
const TypeInfo rt_lst_ref_type = { lst_drop_refs, lst_walk_refs, NULL, NULL,
                                   NULL, NULL, NULL,
                                   &rt_lst_ref_type, 0, 5, "List", &rt_lst_source, 1, false, 0, NULL };
const TypeInfo rt_arr_ord_type = { arr_drop_refs, arr_walk_refs, NULL, NULL,
                                   NULL, NULL, NULL,
                                   &rt_arr_ref_type, 0, 3, "Array", NULL, 0, true, 0, NULL };
const TypeInfo rt_lst_ord_type = { lst_drop_ord, lst_walk_refs, NULL, NULL,
                                   NULL, NULL, NULL,
                                   &rt_lst_ref_type, 0, 5, "List", &rt_lst_source, 1, true, 0, NULL };
const TypeInfo rt_iface_type = { NULL, NULL, NULL, NULL, NULL, NULL, NULL,
                                 &rt_iface_type, 0, 0, "interface", NULL, 0, false, 0, NULL };

const RtVt rt_arr_val_vt = { &rt_arr_val_type };
const RtVt rt_arr_ref_vt = { &rt_arr_ref_type };
const RtVt rt_lst_val_vt = { &rt_lst_val_type };
const RtVt rt_lst_ref_vt = { &rt_lst_ref_type };
const RtVt rt_arr_ord_vt = { &rt_arr_ord_type };
const RtVt rt_lst_ord_vt = { &rt_lst_ord_type };
const RtVt rt_map_vt = { &rt_map_type };
const RtVt rt_insmap_vt = { &rt_insmap_type };
const RtVt rt_map_ord_vt = { &rt_map_ord_type };
const RtVt rt_insmap_ord_vt = { &rt_insmap_ord_type };
const RtVt rt_chan_vt = { &rt_chan_type };

static Arr *arr_alloc(RtPlace at, int64_t len, const TypeInfo *elem) {
    Arr *a = (Arr *)alloc_in(at, slot_bytes(sizeof(Arr), len, elem_slots(elem)),
                             elem != NULL ? &rt_arr_ref_type : &rt_arr_val_type);
    a->elem = elem;
    a->len = len;
    return a;
}

Obj *rt_array_new(int64_t len, int64_t fill, const TypeInfo *elem) {
    return rt_array_new_in(RT_HEAP, len, fill, elem);
}

Obj *rt_array_new_in(RtPlace at, int64_t len, int64_t fill, const TypeInfo *elem) {
    if (len < 0) rt_trap("array length cannot be negative");
    /* One allocation: header plus the elements. Every slot starts at `fill`
     * -- there is no null, so there is no such thing as an unset element. */
    Arr *a = arr_alloc(at, len, elem);
    for (int64_t i = 0; i < len; i++) a->data[i] = fill;
    if (elem != NULL) slots_inc(a->data, len, elem);
    hold_slots((Obj *)a, &rt_arr_ref_type, a->data, len, elem);
    HW_ONLY(if (elem != NULL && hw_tracing()) hw_fresh_collection((Obj *)a);)
    return (Obj *)a;
}

Obj *rt_array_new2(int64_t len, RtIface fill, const TypeInfo *elem) {
    return rt_array_new_in2(RT_HEAP, len, fill, elem);
}

Obj *rt_array_new_in2(RtPlace at, int64_t len, RtIface fill, const TypeInfo *elem) {
    if (len < 0) rt_trap("array length cannot be negative");
    Arr *a = arr_alloc(at, len, elem);
    for (int64_t i = 0; i < len; i++) rt_pair_set(a->data + 2 * i, fill);
    slots_inc(a->data, len, elem);
    hold_slots((Obj *)a, &rt_arr_ref_type, a->data, len, elem);
    HW_ONLY(if (hw_tracing()) hw_fresh_collection((Obj *)a);)
    return (Obj *)a;
}

/* An array of `len` slots with nothing in them yet.
 *
 * `rt_array_new` needs a fill because there is no zero value, and it retains
 * that fill once per element. A literal has a real value for every slot and
 * is about to write them all, so a fill would be allocated and released for
 * nothing. Every slot IS written before anything can read one -- the literal
 * lowering emits one store per element -- so the gap is not observable.
 *
 * Zeroed rather than left as malloc found it: a reference slot that is
 * briefly NULL is a value the drop function can survive, and uninitialised
 * memory is not. */
Obj *rt_array_blank(int64_t len, const TypeInfo *elem) {
    return rt_array_blank_in(RT_HEAP, len, elem);
}

Obj *rt_array_blank_in(RtPlace at, int64_t len, const TypeInfo *elem) {
    if (len < 0) rt_trap("array length cannot be negative");
    Arr *a = arr_alloc(at, len, elem);
    int64_t n = len * elem_slots(elem);
    for (int64_t i = 0; i < n; i++) {
        a->data[i] = 0;
    }
    return (Obj *)a;
}

/* Write one slot of a freshly blank array, without releasing what was there:
 * nothing was. `rt_arr_set` is for an array that already holds values. */
void rt_array_put(Obj *o, int64_t i, int64_t v) {
    Arr *a = (Arr *)o;
    if (i < 0 || i >= a->len) rt_trap("index out of range");
    a->data[i] = v;
    hold_slot(o, &rt_arr_ref_type, v, 0, a->elem);
    HW_ONLY(if (hw_watching() && seq_holds_refs(o)) hw_hold(o, v, HW_WHERE_ELEM);)
}

void rt_array_put2(Obj *o, int64_t i, RtIface v) {
    Arr *a = (Arr *)o;
    if (i < 0 || i >= a->len) rt_trap("index out of range");
    rt_pair_set(a->data + 2 * i, v);
    hold_slot(o, &rt_arr_ref_type, (int64_t)(intptr_t)v.o, (int64_t)(intptr_t)v.vt, a->elem);
    HW_ONLY(if (hw_watching()) hw_hold(o, (int64_t)(intptr_t)v.o, HW_WHERE_ELEM);)
}

Obj *rt_list_new(const TypeInfo *elem) {
    return rt_list_new_in(RT_HEAP, elem);
}

Obj *rt_list_new_in(RtPlace at, const TypeInfo *elem) {
    Lst *l = (Lst *)alloc_in(at, sizeof(Lst), elem != NULL ? &rt_lst_ref_type : &rt_lst_val_type);
    l->hdr.tag = RT_TAG_LIST;
    l->elem = elem;
    l->len = 0;
    l->cap = 0;
    l->data = NULL;
    l->pieces = (RtPieces){ { 0 }, { 0 } };
    return (Obj *)l;
}

/* What serves a List and an Array alike tells them apart by the header's
 * tag (rt.h, RT_TAG_LIST). Emitted code knows which it has. */
static bool is_list(const Obj *o) {
    return o->tag == RT_TAG_LIST;
}

static int64_t *slots(Obj *o) {
    return is_list(o) ? rt_lst_slots(o) : rt_arr_slots(o);
}

/* `elem` and `len` are in the same place in both. */
static inline int64_t seq_len(const Obj *o) {
    return ((const Arr *)o)->len;
}

static inline const TypeInfo *seq_elem(const Obj *o) {
    return ((const Arr *)o)->elem;
}

/* The element accessors (rt_arr_get and its family) are in rt.h as
 * `static inline` (docs/perf-board.md item 1): included by the emitted C,
 * they are in the SAME translation unit as the caller there, so gcc/clang
 * can inline the bounds check and the dereference. */

/* Room for one more element of `per` slots. The first buffer holds eight:
 * most lists that get one element get several, and each step is a realloc. */
static inline void lst_grow(Lst *l, int64_t per) {
    if (l->len < l->cap) return;
    int64_t cap = l->cap == 0 ? 8 : l->cap * 2;
    l->data = buf_grow(&l->hdr, l->data, slot_bytes(0, l->cap, per), slot_bytes(0, cap, per));
    l->cap = cap;
}

void rt_list_room(Obj *o, int64_t n) {
    rt_check_mutable(o);
    Lst *l = (Lst *)o;
    if (n <= l->cap) return;
    if (n > INT64_MAX / 16) rt_trap("out of memory");
    l->data = buf_grow(&l->hdr, l->data, slot_bytes(0, l->cap, 1), slot_bytes(0, n, 1));
    l->cap = n;
}

/* The elements of `from` at `start` and after leave it, and go over those of
 * `o` from `place` on, which are as many. None of them is a reference. */
void rt_list_put(Obj *o, int64_t place, Obj *from, int64_t start) {
    rt_check_mutable(o);
    rt_check_mutable(from);
    Lst *l = (Lst *)o;
    Lst *f = (Lst *)from;
    int64_t n = f->len - start;
    if (start < 0 || n < 0 || place < 0 || n > l->len - place || o == from || l->elem != NULL || f->elem != NULL) {
        rt_trap("internal: list_put");
    }
    if (n == 0) return;
    pieces_allow(&f->pieces, start);
    /* Not a store a program wrote, so no piece of `o` should see it. */
    pieces_allow(&l->pieces, place);
    memcpy(l->data + place, f->data + start, (size_t)n * sizeof(int64_t));
    f->len = start;
}

void rt_list_push_ref(Obj *o, int64_t v) {
    rt_check_mutable(o);
    Lst *l = (Lst *)o;
    lst_grow(l, 1);
    l->data[l->len++] = v;
    hold_slot(o, &rt_lst_ref_type, v, 0, l->elem);
    HW_ONLY(if (hw_watching() && seq_holds_refs(o)) hw_hold(o, v, HW_WHERE_ELEM);)
}

void rt_list_push2(Obj *o, RtIface v) {
    rt_check_mutable(o);
    Lst *l = (Lst *)o;
    lst_grow(l, 2);
    rt_pair_set(l->data + 2 * l->len++, v);
    hold_slot(o, &rt_lst_ref_type, (int64_t)(intptr_t)v.o, (int64_t)(intptr_t)v.vt, l->elem);
    HW_ONLY(if (hw_watching()) hw_hold(o, (int64_t)(intptr_t)v.o, HW_WHERE_ELEM);)
}

/* A list of `n` copies of `fill`: the `[v; n]` literal in List position.
 *
 * The buffer is sized once, up front, so a negative or absurd `n` traps here
 * with the same message `rt_array_new` gives instead of pushing one element
 * at a time until the process is killed. Like `rt_array_new`, a reference
 * fill is retained once per slot. */
static Lst *lst_sized(RtPlace at, int64_t n, const TypeInfo *elem) {
    if (n < 0) rt_trap("array length cannot be negative");
    Lst *l = (Lst *)rt_list_new_in(at, elem);
    if (n == 0) return l;
    l->data = buf_new(&l->hdr, slot_bytes(0, n, elem_slots(elem)));
    l->cap = n;
    l->len = n;
    return l;
}

Obj *rt_list_repeat(int64_t n, int64_t fill, const TypeInfo *elem) {
    return rt_list_repeat_in(RT_HEAP, n, fill, elem);
}

Obj *rt_list_repeat_in(RtPlace at, int64_t n, int64_t fill, const TypeInfo *elem) {
    Lst *l = lst_sized(at, n, elem);
    for (int64_t i = 0; i < n; i++) l->data[i] = fill;
    if (elem != NULL) slots_inc(l->data, n, elem);
    hold_slots((Obj *)l, &rt_lst_ref_type, l->data, n, elem);
    HW_ONLY(if (elem != NULL && hw_tracing()) hw_fresh_collection((Obj *)l);)
    return (Obj *)l;
}

Obj *rt_list_repeat2(int64_t n, RtIface fill, const TypeInfo *elem) {
    return rt_list_repeat_in2(RT_HEAP, n, fill, elem);
}

Obj *rt_list_repeat_in2(RtPlace at, int64_t n, RtIface fill, const TypeInfo *elem) {
    Lst *l = lst_sized(at, n, elem);
    for (int64_t i = 0; i < n; i++) rt_pair_set(l->data + 2 * i, fill);
    slots_inc(l->data, n, elem);
    hold_slots((Obj *)l, &rt_lst_ref_type, l->data, n, elem);
    HW_ONLY(if (hw_tracing()) hw_fresh_collection((Obj *)l);)
    return (Obj *)l;
}

/* Shallow: the new collection holds the same elements, each retained once
 * more. Deep copying would have to know what an element's own copy means,
 * which is a question only the program can answer. */
static Obj *seq_copy(Obj *o, int64_t from, int64_t n) {
    const TypeInfo *elem = seq_elem(o);
    int64_t w = elem_slots(elem);
    Obj *out = is_list(o) ? (Obj *)lst_sized(RT_HEAP, n, elem) : (Obj *)arr_alloc(RT_HEAP, n, elem);
    if (n > 0) memcpy(slots(out), slots(o) + from * w, (size_t)(n * w) * sizeof(int64_t));
    if (elem != NULL) slots_inc(slots(out), n, elem);
    HW_ONLY(if (elem != NULL && hw_tracing()) hw_fresh_collection(out);)
    return out;
}

Obj *rt_seq_clone(Obj *o) {
    return seq_copy(o, 0, seq_len(o));
}

/* rt_seq_clone of a range: a fresh Array holding [from, to), sharing the
 * elements and retaining each.
 *
 * Half-open and bounds-checked exactly as rt_str_substr is -- that is the
 * contract this borrows, and a range the program computed wrong is a bug
 * that clamping would hide in whatever computed it. */
Obj *rt_seq_slice(Obj *o, int64_t from, int64_t to) {
    if (from < 0 || to < from || to > seq_len(o)) rt_trap("slice range out of bounds");
    return seq_copy(o, from, to - from);
}

/* What an empty piece of a List refers to. Its `data` is not NULL, so that C
 * may add a zero to it. */
static int64_t no_slots[1];
static Lst no_vals = { RT_STATIC_HDR(RT_TAG_LIST, &rt_lst_val_type), NULL, 0, 0, no_slots, { { 0 }, { 0 } } };
static Lst no_refs = { RT_STATIC_HDR(RT_TAG_LIST, &rt_lst_ref_type), NULL, 0, 0, no_slots, { { 0 }, { 0 } } };

/* The same of a List, which copies nothing: a piece (rt.h, RtPieces). */
Obj *rt_list_slice(Obj *o, int64_t from, int64_t to) {
    return rt_list_slice_in(RT_HEAP, o, from, to);
}

Obj *rt_list_slice_in(RtPlace at, Obj *o, int64_t from, int64_t to) {
    const Lst *l = (const Lst *)o;
    if (from < 0 || to < from || to > l->len) rt_trap("slice range out of bounds");
    const TypeInfo *elem = l->elem;
    Lst *p = (Lst *)rt_list_new_in(at, elem);
    p->len = to - from;
    /* Only whoever releases it says what it is, so this is the type an arena
     * that holds the piece releases the source with. */
    const TypeInfo *ty = elem == NULL     ? &rt_lst_val_type
                         : elem->ordered ? &rt_lst_ord_type
                                         : &rt_lst_ref_type;
    if (from == to) return piece_make(&p->hdr, elem == NULL ? &no_vals.hdr : &no_refs.hdr, ty, 0, 0);
    return piece_make(&p->hdr, o, ty, from * elem_slots(elem), to);
}

int64_t rt_list_pop(Obj *o) {
    rt_check_mutable(o);
    Lst *l = (Lst *)o;
    if (l->len == 0) rt_trap("pop from an empty list");
    pieces_allow(&l->pieces, l->len - 1);
    int64_t v = l->data[--l->len];
    unhold_slot(o, v, l->elem);
    HW_ONLY(if (hw_tracing() && seq_holds_refs(o)) hw_let_go(o, v, HW_WHERE_ELEM);)
    return v;
}

RtIface rt_list_pop2(Obj *o) {
    rt_check_mutable(o);
    Lst *l = (Lst *)o;
    if (l->len == 0) rt_trap("pop from an empty list");
    pieces_allow(&l->pieces, l->len - 1);
    RtIface v = rt_pair_get(l->data + 2 * --l->len);
    unhold_slot(o, (int64_t)(intptr_t)v.o, l->elem);
    HW_ONLY(if (hw_tracing()) hw_let_go(o, (int64_t)(intptr_t)v.o, HW_WHERE_ELEM);)
    return v;
}

/* `insert` and `remove_at` transfer ownership the same way push and pop do:
 * the caller hands a reference in, and gets one back out. Neither touches a
 * refcount here -- the lowering does it, so every container agrees. */

/* Open a gap for one element of `per` slots at `i`; its first slot. */
static int64_t *lst_open(Obj *o, int64_t i, int64_t per) {
    rt_check_mutable(o);
    Lst *l = (Lst *)o;
    if (i < 0 || i > l->len) rt_trap("insert index out of range");
    lst_grow(l, per);
    int64_t *at = l->data + i * per;
    memmove(at + per, at, (size_t)((l->len - i) * per) * sizeof(int64_t));
    l->len++;
    return at;
}

/* Close the gap the element at `i` leaves. */
static void lst_close(Lst *l, int64_t i, int64_t per) {
    pieces_allow(&l->pieces, i);
    int64_t *at = l->data + i * per;
    memmove(at, at + per, (size_t)((l->len - i - 1) * per) * sizeof(int64_t));
    l->len--;
}

void rt_list_insert(Obj *o, int64_t i, int64_t v) {
    *lst_open(o, i, 1) = v;
    hold_slot(o, &rt_lst_ref_type, v, 0, seq_elem(o));
    HW_ONLY(if (hw_watching() && seq_holds_refs(o)) hw_hold(o, v, HW_WHERE_ELEM);)
}

void rt_list_insert2(Obj *o, int64_t i, RtIface v) {
    rt_pair_set(lst_open(o, i, 2), v);
    hold_slot(o, &rt_lst_ref_type, (int64_t)(intptr_t)v.o, (int64_t)(intptr_t)v.vt, seq_elem(o));
    HW_ONLY(if (hw_watching()) hw_hold(o, (int64_t)(intptr_t)v.o, HW_WHERE_ELEM);)
}

int64_t rt_list_remove_at(Obj *o, int64_t i) {
    rt_check_mutable(o);
    int64_t gone = rt_lst_get(o, i);
    lst_close((Lst *)o, i, 1);
    unhold_slot(o, gone, seq_elem(o));
    HW_ONLY(if (hw_tracing() && seq_holds_refs(o)) hw_let_go(o, gone, HW_WHERE_ELEM);)
    return gone;
}

RtIface rt_list_remove_at2(Obj *o, int64_t i) {
    rt_check_mutable(o);
    RtIface gone = rt_lst_get2(o, i);
    lst_close((Lst *)o, i, 2);
    unhold_slot(o, (int64_t)(intptr_t)gone.o, seq_elem(o));
    HW_ONLY(if (hw_tracing()) hw_let_go(o, (int64_t)(intptr_t)gone.o, HW_WHERE_ELEM);)
    return gone;
}

/* Releasing is the container's job here, because after this there is nothing
 * left to hand the references to.
 *
 * The buffer is DETACHED before anything is released -- the rule for every
 * release path, docs/reentrancy-decision.md "The release paths", and the
 * same shape rt_map_clear already had. An element's destructor is program
 * code; it may reach this very list, and it must find the empty list
 * `clear` promises rather than the one being walked.
 *
 * Releasing in place did not: a destructor that removed from the list being
 * cleared took a SECOND reference to the element already being destroyed
 * and released it again -- `drop` ran twice on it, then the resurrection
 * trap under -DRC_DEBUG, and a heap-use-after-free under AddressSanitizer
 * (corpus/core/1150).
 *
 * Nothing below touches `l` after the first release, which is the other
 * half of the rule. The caller does retain the receiver across a call that
 * can release (src/middle/lower/hold.rs, `releases`), so the list cannot actually
 * go out from under this -- but the runtime does not have to know that, and
 * a `clear` that only ever reads its own locals after the first `rc_dec`
 * stays correct whichever side holds the reference.
 *
 * A list of values releases nothing, so no program code can run and there is
 * nothing to detach from: it keeps its buffer, as `bytes.clear` does, and a
 * scratch list cleared in a loop still allocates once. */
void rt_list_clear(Obj *o) {
    rt_check_mutable(o);
    Lst *l = (Lst *)o;
    pieces_allow(&l->pieces, 0);
    const TypeInfo *elem = l->elem;
    if (elem == NULL) {
        l->len = 0;
        return;
    }
    int64_t *data = l->data;
    int64_t n = l->len;
    unhold_slots(o, data, n, elem);
    size_t bytes = lst_bytes(l);
    buf_detach(o, bytes);
    bool heap = (o->flags & RC_F_ARENA) == 0;
    l->data = NULL;
    l->len = 0;
    l->cap = 0;
    HW_ONLY(if (hw_tracing()) hw_trace_drop_holder(o);)
    slots_dec(data, n, elem);
    if (heap) rt_buf_free(data, bytes);
}

/* In place, so no ownership changes: the same references, different order.
 * Works for an Array too -- only the slots move. */
void rt_seq_reverse(Obj *o) {
    rt_check_mutable(o);
    int64_t n = seq_len(o);
    int64_t *d = slots(o);
    if (elem_slots(seq_elem(o)) == 2) {
        for (int64_t i = 0, j = n - 1; i < j; i++, j--) {
            RtIface t = rt_pair_get(d + 2 * i);
            rt_pair_set(d + 2 * i, rt_pair_get(d + 2 * j));
            rt_pair_set(d + 2 * j, t);
        }
        return;
    }
    for (int64_t i = 0, j = n - 1; i < j; i++, j--) {
        int64_t t = d[i];
        d[i] = d[j];
        d[j] = t;
    }
}

/* Sorting is a STABLE merge sort: O(n log n) always, one scratch buffer, and
 * equal elements keep their order. Stability is worth promising -- sorting by
 * one key and then another is the ordinary way to get a compound order, and
 * it only works if the second sort leaves ties alone.
 *
 * Heapsort would need no buffer, but it is not stable, and an unstable sort
 * is the kind of thing that cannot be fixed after a freeze.
 *
 * The comparison is passed in rather than switched on inside, so the element
 * kinds stay in one place: the caller. `elem` is the elements' type, which
 * only rt_cmp_obj needs. */
typedef int64_t (*SortCmp)(int64_t, int64_t, const TypeInfo *elem);

static int64_t rt_cmp_int(int64_t a, int64_t b, const TypeInfo *elem) {
    (void)elem;
    if (a < b) return -1;
    return a > b ? 1 : 0;
}

static int64_t rt_cmp_str(int64_t a, int64_t b, const TypeInfo *elem) {
    (void)elem;
    const Str *x = (const Str *)(intptr_t)a;
    const Str *y = (const Str *)(intptr_t)b;
    int64_t n = x->len < y->len ? x->len : y->len;
    int c = n == 0 ? 0 : memcmp(x->data, y->data, (size_t)n);
    if (c != 0) return c < 0 ? -1 : 1;
    /* A prefix sorts before what extends it. */
    if (x->len == y->len) return 0;
    return x->len < y->len ? -1 : 1;
}

static void merge_run(int64_t *d, int64_t *tmp, int64_t lo, int64_t mid,
                      int64_t hi, SortCmp cmp, const TypeInfo *elem) {
    int64_t i = lo, j = mid, k = lo;
    while (i < mid && j < hi) {
        /* `<= 0` takes from the left on a tie, which is what makes it
         * stable. */
        tmp[k++] = cmp(d[i], d[j], elem) <= 0 ? d[i++] : d[j++];
    }
    while (i < mid) tmp[k++] = d[i++];
    while (j < hi) tmp[k++] = d[j++];
    for (int64_t x = lo; x < hi; x++) d[x] = tmp[x];
}

/* Bottom-up, so there is no recursion and no stack depth to worry about on a
 * large list. */
static void merge_sort(int64_t *d, int64_t *tmp, int64_t n, SortCmp cmp, const TypeInfo *elem) {
    for (int64_t width = 1; width < n; width *= 2) {
        for (int64_t lo = 0; lo < n; lo += 2 * width) {
            int64_t mid = lo + width;
            int64_t hi = lo + 2 * width;
            if (mid >= n) break;
            if (hi > n) hi = n;
            merge_run(d, tmp, lo, mid, hi, cmp, elem);
        }
    }
}

static void rt_sort_with(Obj *o, SortCmp cmp) {
    rt_check_mutable(o);
    int64_t n = seq_len(o);
    if (n < 2) return;

    /* `d` and `n` are read once and used until the sort finishes, so the
     * list may not change while it does. A user `cmp` runs in the middle of
     * this (rt_cmp_obj); marking the list is what makes reaching back into
     * it a trap instead of a reallocated buffer or a freed element. The
     * mark is set for every sort, not only the ones that can call back:
     * two stores, and one rule is easier to state than two. */
    bool guard = rc_guard_take(o, RC_F_SORTING);
    int64_t *d = slots(o);

    int64_t *tmp = malloc(slot_bytes(0, n, 1));
    if (tmp == NULL) rt_trap("out of memory");
    merge_sort(d, tmp, n, cmp, seq_elem(o));
    free(tmp);
    rc_guard_drop(o, RC_F_SORTING, guard);
}

void rt_sort_int(Obj *o) {
    rt_sort_with(o, rt_cmp_int);
}

void rt_sort_str(Obj *o) {
    rt_sort_with(o, rt_cmp_str);
}

/* Sorting floats needs a TOTAL order, and `<` is not one: every comparison
 * with a NaN is false, so a NaN anywhere makes the merge's decisions
 * inconsistent and the result depends on the order elements happened to be
 * in. That is a silent wrong answer, not a crash.
 *
 * So: -inf < ... < -0.0 < +0.0 < ... < +inf < NaN. Zeroes compare equal, as
 * `==` says they are, and a stable sort then leaves them in the order they
 * arrived. NaNs sort to the end, together. This is the same shape as Rust's
 * total_cmp, minus distinguishing the two signs of zero. */
static int64_t rt_cmp_float(int64_t a, int64_t b, const TypeInfo *elem) {
    (void)elem;
    double x = rt_i2f(a);
    double y = rt_i2f(b);
    bool xn = x != x;
    bool yn = y != y;
    if (xn || yn) {
        if (xn && yn) return 0;
        return xn ? 1 : -1;
    }
    if (x < y) return -1;
    return x > y ? 1 : 0;
}

void rt_sort_float(Obj *o) {
    rt_sort_with(o, rt_cmp_float);
}

/* A list of a user type, ordered by the type's own `cmp` -- the same method
 * `<` desugars to, so a sorted list and a comparison cannot disagree.
 *
 * The runtime already holds everything it needs: the list names its
 * elements' TypeInfo, which carries `cmp`. Nothing is passed in and no
 * function reference exists in the IR. The compiler refuses a list whose
 * element type is an interface, so every element has that one type. */
static int64_t rt_cmp_obj(int64_t a, int64_t b, const TypeInfo *elem) {
    /* Unreachable unless the compiler and this file disagree: `sort` on a
     * type with no `cmp` is refused where it is written. */
    if (elem == NULL || elem->cmp == NULL)
        rt_trap("internal: sorting a type that has no `cmp`");
    return elem->cmp((Obj *)(intptr_t)a, (Obj *)(intptr_t)b);
}

void rt_sort_obj(Obj *o) {
    rt_sort_with(o, rt_cmp_obj);
}

/* ---- FlatList ------------------------------------------------------------
 *
 * rt.h, struct Flat. What an item holds is released, walked and copied by the
 * functions of the item's own type, called with the address of the item. The
 * item itself is never reported to a walk: it has no count to compare. */

static inline Obj *flat_item(const Flat *l, int64_t i) {
    return (Obj *)(void *)(l->items + (size_t)i * l->step);
}

/* The bytes of a buffer for `cap` items. */
static size_t flat_bytes(const Flat *l, int64_t cap) {
    if (cap == 0) return 0;
    size_t bytes;
    if (__builtin_mul_overflow((size_t)cap, l->step, &bytes) ||
        __builtin_add_overflow(bytes, RT_FLAT_HEAD, &bytes) || bytes / 8 >= RC_STACK_LIVE) {
        rt_trap("a FlatList or an Array cannot hold more than 16 GB of structs");
    }
    return bytes;
}

/* The start of the buffer that `items` is in, as it was allocated. */
static inline char *flat_head(char *items) {
    return items == NULL ? NULL : items - RT_FLAT_HEAD;
}

/* Nobody may use these items again; a -DRC_DEBUG build finds who does. */
static void flat_gone(char *items, int64_t from, int64_t to, size_t step) {
#ifdef RC_DEBUG
    for (int64_t i = from; i < to; i++) rt_stack_dead((Obj *)(void *)(items + (size_t)i * step), step);
#else
    (void)items, (void)from, (void)to, (void)step;
#endif
}

static void flat_drop_items(char *items, int64_t n, size_t step, const TypeInfo *elem) {
    if (elem->drop == NULL) return;
    for (int64_t i = 0; i < n; i++) elem->drop((Obj *)(void *)(items + (size_t)i * step));
}

static void flat_drop(Obj *o) {
    Flat *l = (Flat *)o;
    flat_drop_items(l->items, l->len, l->step, l->elem);
    flat_gone(l->items, 0, l->len, l->step);
    if (!l->fixed) rt_buf_free(flat_head(l->items), flat_bytes(l, l->cap));
}

static void flat_walk(Obj *o, VisitFn visit, void *ctx) {
    Flat *l = (Flat *)o;
    if (l->elem->walk == NULL) return;
    for (int64_t i = 0; i < l->len; i++) l->elem->walk(flat_item(l, i), visit, ctx);
}

/* For a list in an arena, newest item first like the objects around it. */
static void flat_destroy(Obj *o) {
    Flat *l = (Flat *)o;
    if (l->elem->destroy == NULL) return;
    for (int64_t i = l->len; i > 0; i--) l->elem->destroy(flat_item(l, i - 1));
}

const TypeInfo rt_flat_type = { flat_drop, flat_walk, NULL, NULL, NULL, NULL, NULL,
                                &rt_flat_type, 0, 9, "FlatList", NULL, 0, false, 0, NULL };
const TypeInfo rt_flat_ord_type = { flat_drop, flat_walk, NULL, NULL, NULL, NULL, NULL,
                                    &rt_flat_type, 0, 9, "FlatList", NULL, 0, true, 0, flat_destroy };
const TypeInfo rt_flat_arr_type = { flat_drop, flat_walk, NULL, NULL, NULL, NULL, NULL,
                                    &rt_flat_type, 0, 3, "Array", NULL, 0, false, 0, NULL };
const TypeInfo rt_flat_arr_ord_type = { flat_drop, flat_walk, NULL, NULL, NULL, NULL, NULL,
                                        &rt_flat_type, 0, 3, "Array", NULL, 0, true, 0, flat_destroy };
const RtVt rt_flat_vt = { &rt_flat_type };
const RtVt rt_flat_ord_vt = { &rt_flat_ord_type };
const RtVt rt_flat_arr_vt = { &rt_flat_arr_type };
const RtVt rt_flat_arr_ord_vt = { &rt_flat_arr_ord_type };

Obj *rt_flat_new(const TypeInfo *elem, size_t size) {
    return rt_flat_new_in(RT_HEAP, elem, size);
}

Obj *rt_flat_new_in(RtPlace at, const TypeInfo *elem, size_t size) {
    Flat *l = (Flat *)alloc_in(at, sizeof(Flat), elem->destroy != NULL ? &rt_flat_ord_type : &rt_flat_type);
    l->elem = elem;
    l->len = 0;
    l->cap = 0;
    l->items = NULL;
    l->size = size;
    l->step = RT_FLAT_STEP(size);
    l->used = 0;
    l->fixed = false;
    l->by = NULL;
    return (Obj *)l;
}

Obj *rt_flat_array(int64_t n, const TypeInfo *elem, size_t size) {
    return rt_flat_array_in(RT_HEAP, n, elem, size);
}

Obj *rt_flat_array_in(RtPlace at, int64_t n, const TypeInfo *elem, size_t size) {
    if (n < 0) rt_trap("array length cannot be negative");
    Flat as = { .elem = elem, .cap = n, .size = size, .step = RT_FLAT_STEP(size), .fixed = true };
    size_t items = n == 0 ? RT_FLAT_HEAD : flat_bytes(&as, n);
    Flat *l = (Flat *)alloc_in(at, sizeof(Flat) + items,
                               elem->destroy != NULL ? &rt_flat_arr_ord_type : &rt_flat_arr_type);
    as.hdr = l->hdr;
    as.items = (char *)(l + 1) + RT_FLAT_HEAD;
    *l = as;
    *(Obj **)(void *)(l + 1) = &l->hdr;
    return (Obj *)l;
}

/* A buffer for `cap` items, which has the items there are. With
 * RT_FLAT_MOVES it is always another one, and the old items are gone. Not for
 * a large one in an arena: every old one would stay there. */
static void flat_resize(Flat *l, int64_t cap) {
    size_t old = flat_bytes(l, l->cap), size = flat_bytes(l, cap);
    char *p;
    if (RT_FLAT_MOVES && ((l->hdr.flags & RC_F_ARENA) == 0 || size <= 16 * 1024)) {
        p = buf_new(&l->hdr, size);
        if (l->len > 0) memcpy(p, flat_head(l->items), flat_bytes(l, l->len));
        flat_gone(l->items, 0, l->len, l->step);
        if (l->items != NULL) buf_free(&l->hdr, flat_head(l->items), old);
    } else {
        if (size == old) return;
        p = buf_grow(&l->hdr, flat_head(l->items), old, size);
    }
    *(Obj **)(void *)p = &l->hdr;
    l->items = p + RT_FLAT_HEAD;
    l->cap = cap;
}

void rt_flat_grow(Obj *o) {
    Flat *l = (Flat *)o;
    flat_resize(l, l->len < l->cap ? l->cap : l->cap == 0 ? 8 : l->cap * 2);
}

_Noreturn void rt_flat_used_trap(const Obj *o) {
    const Str *by = ((const Flat *)o)->by;
    char msg[400];
    snprintf(msg, sizeof msg, "the list changes size while %.*s refers to it", (int)by->len, by->data);
    rt_trap(msg);
}

/* Before every change of the size. */
static Flat *flat_resizable(Obj *o) {
    rt_check_mutable(o);
    if (((Flat *)o)->used != 0) rt_flat_used_trap(o);
    return (Flat *)o;
}

void rt_flat_reserve(Obj *o, int64_t n) {
    Flat *l = flat_resizable(o);
    if (n < 0) rt_trap("reserve: a length cannot be negative");
    if (n > l->cap) flat_resize(l, n);
}

static void flat_hold_visit(void *list, Obj *c, const TypeInfo *ty) {
    const Flat *l = list;
    bool ord = l->elem->destroy != NULL;
    const TypeInfo *as = l->fixed ? (ord ? &rt_flat_arr_ord_type : &rt_flat_arr_type)
                                  : (ord ? &rt_flat_ord_type : &rt_flat_type);
    rt_arena_hold(list, as, c, ty);
}

static void flat_unhold_visit(void *list, Obj *c, const TypeInfo *ty) {
    (void)ty;
    rt_arena_unhold(list, c);
}

void rt_flat_held(Obj *o, Obj *item) {
    const TypeInfo *elem = ((Flat *)o)->elem;
    if (rt_arena_watches(o) && elem->walk != NULL) elem->walk(item, flat_hold_visit, o);
}

/* What `item` holds is about to leave the list. */
static void flat_unheld(Obj *o, Obj *item) {
    const TypeInfo *elem = ((Flat *)o)->elem;
    if ((o->flags & RC_F_ARENA) != 0 && elem->walk != NULL) elem->walk(item, flat_unhold_visit, o);
}

/* Exchange the contents of two structs of `size` bytes, not their headers. */
static void flat_swap(Obj *x, Obj *y, size_t size) {
    char *a = (char *)(x + 1), *b = (char *)(y + 1);
    for (size_t left = size - sizeof(Obj), n; left > 0; left -= n, a += n, b += n) {
        char part[64];
        n = left < sizeof part ? left : sizeof part;
        memcpy(part, a, n);
        memcpy(a, b, n);
        memcpy(b, part, n);
    }
}

void rt_flat_set(Obj *o, int64_t i, Obj *x) {
    rt_check_mutable(o);
    Flat *l = (Flat *)o;
    Obj *at = rt_flat_at(o, i, l->size);
    /* By itself, in a `const` block that names it. */
    rt_check_mutable(at);
    flat_unheld(o, at);
    /* The old content goes where the new one was, and is released from there:
     * a destructor may reach this list. */
    flat_swap(at, x, l->size);
    rt_flat_held(o, at);
    rt_stack_drop(x, l->elem);
}

Obj *rt_flat_pop(Obj *o) {
    Flat *l = flat_resizable(o);
    if (l->len == 0) rt_trap("pop from an empty list");
    Obj *at = flat_item(l, l->len - 1);
    Obj *out = rt_alloc(l->step, l->elem);
    flat_unheld(o, at);
    memcpy(out + 1, at + 1, l->step - sizeof(Obj));
    l->len--;
    flat_gone(l->items, l->len, l->len + 1, l->step);
    return out;
}

/* Detached first, as in rt_list_clear. A list whose items hold nothing keeps
 * its buffer. */
void rt_flat_clear(Obj *o) {
    Flat *l = flat_resizable(o);
    int64_t n = l->len;
    if (l->elem->drop == NULL || n == 0) {
        flat_gone(l->items, 0, n, l->step);
        l->len = 0;
        return;
    }
    for (int64_t i = 0; i < n; i++) flat_unheld(o, flat_item(l, i));
    char *items = l->items;
    size_t step = l->step, bytes = flat_bytes(l, l->cap);
    const TypeInfo *elem = l->elem;
    bool heap = (o->flags & RC_F_ARENA) == 0;
    buf_detach(o, bytes);
    l->items = NULL;
    l->len = 0;
    l->cap = 0;
    flat_drop_items(items, n, step, elem);
    flat_gone(items, 0, n, step);
    if (heap) rt_buf_free(flat_head(items), bytes);
}

/* Keep the first `n`. What goes is moved away before it is released: a
 * destructor may push to this list. */
void rt_flat_truncate(Obj *o, int64_t n) {
    Flat *l = flat_resizable(o);
    if (n < 0) rt_trap("truncate: a length cannot be negative");
    if (n >= l->len) return;
    int64_t gone = l->len - n;
    const TypeInfo *elem = l->elem;
    if (elem->drop == NULL) {
        flat_gone(l->items, n, l->len, l->step);
        l->len = n;
        return;
    }
    size_t step = l->step;
    char *tail = malloc(RT_FLAT_HEAD + (size_t)gone * step);
    if (tail == NULL) rt_trap("out of memory");
    *(Obj **)(void *)tail = o;
    tail += RT_FLAT_HEAD;
    for (int64_t i = 0; i < gone; i++) {
        Obj *from = flat_item(l, n + i), *to = (Obj *)(void *)(tail + (size_t)i * step);
        flat_unheld(o, from);
        memcpy(to, from, step);
        *to = rt_flat_hdr((size_t)i * step, elem);
    }
    flat_gone(l->items, n, l->len, step);
    l->len = n;
    flat_drop_items(tail, gone, step, elem);
    free(flat_head(tail));
}

/* By the items' own `cmp`, and stable like every sort: the addresses are
 * sorted, then the contents follow. A reference into the list goes on meaning
 * its place, whatever is there now. */
void rt_flat_sort(Obj *o) {
    rt_check_mutable(o);
    Flat *l = (Flat *)o;
    int64_t n = l->len;
    if (n < 2) return;
    for (int64_t i = 0; i < n; i++) rt_check_mutable(flat_item(l, i));
    size_t bytes = flat_bytes(l, n);
    int64_t *at = malloc(slot_bytes(0, n, 2));
    char *old = malloc(bytes);
    if (at == NULL || old == NULL) rt_trap("out of memory");
    for (int64_t i = 0; i < n; i++) at[i] = (int64_t)(intptr_t)flat_item(l, i);
    bool guard = rc_guard_take(o, RC_F_SORTING);
    merge_sort(at, at + n, n, rt_cmp_obj, l->elem);
    rc_guard_drop(o, RC_F_SORTING, guard);
    memcpy(old, l->items, bytes - RT_FLAT_HEAD);
    for (int64_t i = 0; i < n; i++) {
        const char *from = old + ((char *)(intptr_t)at[i] - l->items);
        memcpy(flat_item(l, i) + 1, from + sizeof(Obj), l->step - sizeof(Obj));
    }
    free(old);
    free(at);
}

/* In place, whole items; a reference goes on meaning its place here too. */
void rt_flat_reverse(Obj *o) {
    rt_check_mutable(o);
    Flat *l = (Flat *)o;
    for (int64_t i = 0; i < l->len; i++) rt_check_mutable(flat_item(l, i));
    for (int64_t i = 0, j = l->len - 1; i < j; i++, j--) flat_swap(flat_item(l, i), flat_item(l, j), l->size);
}

/* Copies of `count` of `old`'s items, from `from` on, into `n`, which is
 * empty. The type's own CopyFn fills the references of an item. */
static void flat_copy_items(Flat *n, const Flat *old, int64_t from, int64_t count, void *ctx) {
    if (count == 0) return;
    if (!n->fixed) flat_resize(n, count);
    memcpy(n->items, flat_item(old, from), (size_t)count * old->step);
    for (int64_t i = 0; i < count; i++) {
        Obj *item = flat_item(n, i);
        *item = rt_flat_hdr((size_t)i * n->step, n->elem);
        if (n->elem->walk != NULL) n->elem->copy(flat_item(old, from + i), ctx, item);
        n->len = i + 1;
    }
}

/* Membership, following exactly the rule `==` follows so the two cannot
 * disagree: a str by value, a float as a float, anything else by word.
 *
 * A float has to be compared AS a float, not as the word holding it. The bit
 * patterns of 0.0 and -0.0 differ while the values are equal, and two NaNs
 * can share a bit pattern while comparing unequal. Both would be wrong the
 * other way round. */
/* -1 for absent. The sentinel does not escape: the lowering turns it into a
 * None before anyone can see it, which is the whole reason index_of waited
 * for Option rather than shipping a -1 into the language. */
int64_t rt_seq_index_of(Obj *o, int64_t v, int kind) {
    int64_t n = seq_len(o);
    int64_t *d = slots(o);
    for (int64_t i = 0; i < n; i++) {
        if (kind == SEQ_STR) {
            if (rt_str_eq((Obj *)(intptr_t)d[i], (Obj *)(intptr_t)v)) return i;
        } else if (kind == SEQ_FLOAT) {
            if (rt_i2f(d[i]) == rt_i2f(v)) return i;
        } else if (d[i] == v) {
            return i;
        }
    }
    return -1;
}

bool rt_seq_contains(Obj *o, int64_t v, int kind) {
    int64_t n = seq_len(o);
    int64_t *d = slots(o);
    for (int64_t i = 0; i < n; i++) {
        if (kind == SEQ_STR) {
            if (rt_str_eq((Obj *)(intptr_t)d[i], (Obj *)(intptr_t)v)) return true;
        } else if (kind == SEQ_FLOAT) {
            if (rt_i2f(d[i]) == rt_i2f(v)) return true;
        } else if (d[i] == v) {
            return true;
        }
    }
    return false;
}

/* ---- bytes ------------------------------------------------------------
 *
 * One byte per element, in a buffer of its own so push can grow it. The
 * methods mirror str's over octets and are written the same way, pieces
 * included (rt.h, RtPieces): substr, trim and split copy nothing, and what
 * changes in the source is seen in them.
 */

static void bytes_drop(Obj *o) {
    if (__builtin_expect((o->flags & RC_F_PIECE) != 0, 0)) {
        piece_drop(o, &rt_bytes_type);
        return;
    }
    rt_buf_free(((Bytes *)o)->data, (size_t)((Bytes *)o)->cap);
}

/* No walk: a byte is not a reference, so a bytes that is no piece is a leaf
 * at a thread boundary and rt_check_unique answers it from the count alone. */
const TypeInfo rt_bytes_type = { bytes_drop, NULL, NULL, NULL, NULL, NULL, NULL,
                                  &rt_bytes_type, 0, 6, "bytes", &rt_bytes_source, 1, false, 0, NULL };

/* A value going INTO a bytes. Truncating 256 to 0 would be a silent wrong
 * answer in exactly the code -- codecs, checksums -- least able to notice. */
static uint8_t as_byte(int64_t v) {
    if (v < 0 || v > 255) rt_trap("byte value out of range 0..255");
    return (uint8_t)v;
}

/* Make room for `need` bytes in total. Doubling keeps push amortised O(1);
 * the size is a byte count, so no slot multiplication can wrap, but the
 * doubling itself is capped before it can overflow. */
static void bytes_reserve(Bytes *b, int64_t need) {
    if (need <= b->cap) return;
    int64_t cap = b->cap < 8 ? 8 : b->cap;
    while (cap < need) {
        if (cap > INT64_MAX / 2) {
            cap = need;
            break;
        }
        cap *= 2;
    }
    b->data = buf_grow(&b->hdr, b->data, (size_t)b->cap, (size_t)cap);
    b->cap = cap;
}

Obj *rt_bytes_new(int64_t cap) {
    return rt_bytes_new_in(RT_HEAP, cap);
}

Obj *rt_bytes_new_in(RtPlace at, int64_t cap) {
    if (cap < 0) rt_trap("bytes length cannot be negative");
    Bytes *b = (Bytes *)alloc_in(at, sizeof(Bytes), &rt_bytes_type);
    b->len = 0;
    b->cap = 0;
    b->data = NULL;
    b->pieces = (RtPieces){ { 0 }, { 0 } };
    /* Never a NULL buffer, even when empty: every method can then index
     * and memcmp without a special case, and C's pointer arithmetic on NULL
     * -- even `NULL + 0` -- is undefined. Eight bytes is the price. */
    bytes_reserve(b, cap > 0 ? cap : 1);
    return (Obj *)b;
}

static Obj *bytes_in(RtPlace at, const uint8_t *src, int64_t n);

/* A fresh bytes holding a copy of `n` octets. */
static Obj *bytes_of(const uint8_t *src, int64_t n) {
    return bytes_in(RT_HEAP, src, n);
}

static Obj *bytes_in(RtPlace at, const uint8_t *src, int64_t n) {
    Bytes *b = (Bytes *)rt_bytes_new_in(at, n);
    RT_COUNT_N(text_copied, n);
    if (n > 0) memcpy(b->data, src, (size_t)n);
    b->len = n;
    return (Obj *)b;
}

Obj *rt_bytes_fill(int64_t n, int64_t v) {
    return rt_bytes_fill_in(RT_HEAP, n, v);
}

Obj *rt_bytes_fill_in(RtPlace at, int64_t n, int64_t v) {
    uint8_t x = as_byte(v);
    Bytes *b = (Bytes *)rt_bytes_new_in(at, n);
    if (n > 0) memset(b->data, x, (size_t)n);
    b->len = n;
    return (Obj *)b;
}

/* rt_bytes_len, rt_bytes_get and rt_bytes_set moved to rt.h as `static
 * inline`, for the same reason as rt_index_get/rt_index_set above. */

void rt_bytes_push(Obj *o, int64_t v) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    uint8_t x = as_byte(v);
    bytes_reserve(b, b->len + 1);
    b->data[b->len++] = x;
}

int64_t rt_bytes_pop(Obj *o) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    if (b->len == 0) rt_trap("pop from empty bytes");
    pieces_allow(&b->pieces, b->len - 1);
    return b->data[--b->len];
}

/* Keeps the buffer: clearing is what a reused read buffer does between
 * reads, and giving the memory back only to ask for it again is waste. */
void rt_bytes_clear(Obj *o) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    pieces_allow(&b->pieces, 0);
    b->len = 0;
}

/* The two ways a buffer shrinks short of empty. Both keep the allocation,
 * as clear does: a read loop that has consumed a prefix says drop_front,
 * where before it had to build a copy with substr and throw the original
 * away -- an allocation and a copy per read.
 *
 * They disagree about an argument past the end because the questions do.
 * truncate(n) asks to be AT MOST n long, which a shorter buffer already is;
 * drop_front(n) asks for n bytes to be REMOVED, which a shorter buffer
 * cannot do, and whatever counted them has miscounted. */
void rt_bytes_truncate(Obj *o, int64_t n) {
    rt_check_mutable(o);
    if (n < 0) rt_trap("truncate: a length cannot be negative");
    Bytes *b = (Bytes *)o;
    if (n >= b->len) return;
    pieces_allow(&b->pieces, n);
    b->len = n;
}

void rt_bytes_drop_front(Obj *o, int64_t n) {
    rt_check_mutable(o);
    if (n < 0) rt_trap("drop_front: a count cannot be negative");
    Bytes *b = (Bytes *)o;
    if (n > b->len) {
        char msg[80];
        snprintf(msg, sizeof msg,
                 "drop_front(%" PRId64 ") on %" PRId64 " bytes", n, b->len);
        rt_trap(msg);
    }
    if (n == 0) return;
    /* Every byte moves, so any piece would show others, however long the rest
     * is: otherwise it would depend on how much a read brought. */
    pieces_allow(&b->pieces, 0);
    /* memmove and not memcpy: the source and destination overlap whenever
     * more is kept than dropped, which is the ordinary case. */
    memmove(b->data, b->data + n, (size_t)(b->len - n));
    b->len -= n;
}

/* `b.extend(b)` is legal and doubles `b`, and a piece of `b` may be added to it
 * as well. The length is read before growing
 * and the source pointer after, so a realloc that moves the buffer moves the
 * source with it. */
void rt_bytes_extend(Obj *o, Obj *more) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    int64_t n = ((Bytes *)more)->len;
    int64_t total;
    if (__builtin_add_overflow(b->len, n, &total)) rt_trap("bytes too long");
    bytes_reserve(b, total);
    if (n > 0) memmove(b->data + b->len, rt_bytes_ptr(more), (size_t)n);
    b->len = total;
}

/* `b.extend_str(text, from, to)`: the octets `from .. to` of a `str`, without
 * the copy `text.to_bytes()` would make first. */
void rt_bytes_extend_str(Obj *o, Obj *text, int64_t from, int64_t to) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    const Str *s = (const Str *)text;
    if (from < 0 || to > s->len || from > to) rt_trap("extend_str out of range");
    int64_t n = to - from;
    int64_t total;
    if (__builtin_add_overflow(b->len, n, &total)) rt_trap("bytes too long");
    bytes_reserve(b, total);
    if (n > 0) memcpy(b->data + b->len, s->data + from, (size_t)n);
    b->len = total;
}

bool rt_bytes_eq(Obj *a, Obj *b) {
    const Bytes *x = (const Bytes *)a;
    const Bytes *y = (const Bytes *)b;
    if (x == y) return true;
    if (x->len != y->len) return false;
    return memcmp(rt_bytes_ptr(a), rt_bytes_ptr(b), (size_t)x->len) == 0;
}

Obj *rt_bytes_clone(Obj *o) {
    return bytes_of(rt_bytes_ptr(o), ((const Bytes *)o)->len);
}

Obj *rt_str_to_bytes(Obj *s) {
    const Str *x = (const Str *)s;
    return bytes_of((const uint8_t *)x->data, x->len);
}

static uint8_t no_octets[1];
static Bytes no_bytes = { RT_STATIC_HDR(0, &rt_bytes_type), 0, 0, no_octets, { { 0 }, { 0 } } };

/* `n` bytes of `o` from `from` on, without a copy. */
static Obj *bytes_piece(RtPlace at, Obj *o, int64_t from, int64_t n) {
    Bytes *p = (Bytes *)alloc_in(at, sizeof(Bytes), &rt_bytes_type);
    p->len = n;
    p->cap = 0;
    p->data = NULL;
    return piece_make(&p->hdr, n == 0 ? &no_bytes.hdr : o, &rt_bytes_type, n == 0 ? 0 : from, from + n);
}

Obj *rt_bytes_substr(Obj *o, int64_t from, int64_t to) {
    return rt_bytes_substr_in(RT_HEAP, o, from, to);
}

Obj *rt_bytes_substr_in(RtPlace at, Obj *o, int64_t from, int64_t to) {
    if (from < 0 || to < from || to > ((const Bytes *)o)->len) rt_trap("substring range out of bounds");
    return bytes_piece(at, o, from, to - from);
}

/* -1 for absent, turned into a None by the lowering; an empty needle is
 * found at 0 -- str's rules exactly. */
int64_t rt_bytes_find(Obj *o, Obj *needle) {
    const Bytes *h = (const Bytes *)o;
    const Bytes *n = (const Bytes *)needle;
    if (n->len == 0) return 0;
    const uint8_t *in = rt_bytes_ptr(o), *what = rt_bytes_ptr(needle);
    for (int64_t i = 0; i + n->len <= h->len; i++) {
        if (memcmp(in + i, what, (size_t)n->len) == 0) return i;
    }
    return -1;
}

bool rt_bytes_starts_with(Obj *o, Obj *p) {
    const Bytes *b = (const Bytes *)o;
    const Bytes *q = (const Bytes *)p;
    if (q->len > b->len) return false;
    return memcmp(rt_bytes_ptr(o), rt_bytes_ptr(p), (size_t)q->len) == 0;
}

bool rt_bytes_ends_with(Obj *o, Obj *p) {
    const Bytes *b = (const Bytes *)o;
    const Bytes *q = (const Bytes *)p;
    if (q->len > b->len) return false;
    return memcmp(rt_bytes_ptr(o) + (b->len - q->len), rt_bytes_ptr(p), (size_t)q->len) == 0;
}

Obj *rt_bytes_trim(Obj *o) {
    return rt_bytes_trim_in(RT_HEAP, o);
}

Obj *rt_bytes_trim_in(RtPlace at, Obj *o) {
    const uint8_t *d = rt_bytes_ptr(o);
    int64_t lo = 0;
    int64_t hi = ((const Bytes *)o)->len;
    while (lo < hi && is_space((char)d[lo])) lo++;
    while (hi > lo && is_space((char)d[hi - 1])) hi--;
    return bytes_piece(at, o, lo, hi - lo);
}

/* ASCII only, as on str: a byte above 127 is not a letter of anything this
 * runtime can know. */
Obj *rt_bytes_case(Obj *o, bool upper) {
    Bytes *out = (Bytes *)rt_bytes_clone(o);
    for (int64_t i = 0; i < out->len; i++) {
        uint8_t c = out->data[i];
        if (upper && c >= 'a' && c <= 'z') out->data[i] = (uint8_t)(c - 32);
        if (!upper && c >= 'A' && c <= 'Z') out->data[i] = (uint8_t)(c + 32);
    }
    return (Obj *)out;
}

Obj *rt_bytes_repeat(Obj *o, int64_t n) {
    const Bytes *b = (const Bytes *)o;
    if (n < 0) rt_trap("cannot repeat bytes a negative number of times");
    int64_t total;
    if (__builtin_mul_overflow(b->len, n, &total)) rt_trap("bytes too long");
    Bytes *out = (Bytes *)rt_bytes_new(total);
    /* Empty repeated any number of times is empty, without n no-op copies. */
    if (b->len > 0) {
        const uint8_t *d = rt_bytes_ptr(o);
        for (int64_t i = 0; i < n; i++) {
            memcpy(out->data + i * b->len, d, (size_t)b->len);
        }
    }
    out->len = total;
    return (Obj *)out;
}

/* An empty separator has no answer that is not arbitrary, so it traps, as
 * on str. Each part is a piece. */
Obj *rt_bytes_split(Obj *o, Obj *sep) {
    return rt_bytes_split_in(RT_HEAP, o, sep);
}

Obj *rt_bytes_split_in(RtPlace at, Obj *o, Obj *sep) {
    int64_t len = ((const Bytes *)o)->len, n = ((const Bytes *)sep)->len;
    if (n == 0) rt_trap("cannot split on an empty separator");
    const uint8_t *d = rt_bytes_ptr(o), *what = rt_bytes_ptr(sep);

    Obj *out = rt_list_new_in(at, &rt_bytes_type);
    int64_t start = 0;
    for (int64_t i = 0; i + n <= len;) {
        if (memcmp(d + i, what, (size_t)n) == 0) {
            rt_list_push(out, (int64_t)(intptr_t)bytes_piece(at, o, start, i - start));
            i += n;
            start = i;
        } else {
            i++;
        }
    }
    rt_list_push(out, (int64_t)(intptr_t)bytes_piece(at, o, start, len - start));
    return out;
}

Obj *rt_bytes_join(Obj *parts, Obj *sep) {
    const Bytes *d = (const Bytes *)sep;
    int64_t n = seq_len(parts);
    int64_t *el = slots(parts);
    Bytes *out = (Bytes *)rt_bytes_new(0);
    for (int64_t i = 0; i < n; i++) {
        /* `sep` may be one of the parts, or the result of nothing at all;
         * extend reads it fresh each time, so either is fine. */
        if (i > 0) rt_bytes_extend((Obj *)out, (Obj *)d);
        rt_bytes_extend((Obj *)out, (Obj *)(intptr_t)el[i]);
    }
    return (Obj *)out;
}

/* Lowercase, two digits a byte, no separator: the form every checksum tool
 * prints, and one that reads back unambiguously. */
Obj *rt_bytes_hex(Obj *o) {
    static const char digits[] = "0123456789abcdef";
    const Bytes *b = (const Bytes *)o;
    int64_t n;
    if (__builtin_mul_overflow(b->len, (int64_t)2, &n)) rt_trap("string too long");
    Str *s = (Str *)rt_alloc(sizeof(Str) + (size_t)n + 1, &rt_str_type);
    char *buf = (char *)(s + 1);
    const uint8_t *d = rt_bytes_ptr(o);
    for (int64_t i = 0; i < b->len; i++) {
        buf[2 * i] = digits[d[i] >> 4];
        buf[2 * i + 1] = digits[d[i] & 15];
    }
    buf[n] = '\0';
    s->len = n;
    s->data = buf;
    return (Obj *)s;
}

/* Strict UTF-8, RFC 3629: no overlong forms, no surrogates (U+D800..DFFF),
 * nothing past U+10FFFF, no truncated sequence. Anything else is a refusal
 * rather than a U+FFFD substitution -- a decoder that repairs is a decoder
 * that hides the bug that produced the input. The second byte's range is
 * what rules out the overlong and out-of-range forms, so each lead byte
 * carries its own. */
static bool utf8_valid(const uint8_t *p, int64_t n) {
    int64_t i = 0;
    while (i < n) {
        uint8_t c = p[i];
        if (c < 0x80) {
            /* Eight ASCII octets at a time, then one at a time again. */
            uint64_t word;
            while (i + 9 <= n) {
                memcpy(&word, p + i + 1, 8);
                if (word & UINT64_C(0x8080808080808080)) break;
                i += 8;
            }
            i++;
            continue;
        }
        int64_t more;
        uint8_t lo = 0x80, hi = 0xBF;
        if (c >= 0xC2 && c <= 0xDF) {
            more = 1;
        } else if (c >= 0xE0 && c <= 0xEF) {
            more = 2;
            if (c == 0xE0) lo = 0xA0;         /* overlong below U+0800 */
            if (c == 0xED) hi = 0x9F;         /* surrogates */
        } else if (c >= 0xF0 && c <= 0xF4) {
            more = 3;
            if (c == 0xF0) lo = 0x90;         /* overlong below U+10000 */
            if (c == 0xF4) hi = 0x8F;         /* past U+10FFFF */
        } else {
            return false;                     /* 80..C1 and F5..FF never lead */
        }
        if (i + more >= n) return false;      /* truncated at the end */
        if (p[i + 1] < lo || p[i + 1] > hi) return false;
        for (int64_t k = 2; k <= more; k++) {
            if (p[i + k] < 0x80 || p[i + k] > 0xBF) return false;
        }
        i += more + 1;
    }
    return true;
}

/* Aligned to 64 so the ASCII loop of utf8_valid, inlined here, sits at the
 * same place in a cache line whatever code comes before it. At 32 bytes past
 * a 64-byte boundary it measured 45% slower on the book list (118 against
 * 172 us, same machine code; bench/json/results/jf1.md, "Fix round"), and
 * any change earlier in the program could put it there. */
__attribute__((aligned(64)))
bool rt_bytes_utf8(Obj *o, Obj **out) {
    const Bytes *b = (const Bytes *)o;
    *out = NULL;
    const uint8_t *d = rt_bytes_ptr(o);
    if (!utf8_valid(d, b->len)) return false;
    *out = str_new((const char *)d, b->len);
    return true;
}

void rt_bytes_room(Obj *o, int64_t size) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    bytes_reserve(b, size);
    b->len = b->cap;
}

/* The bytes from RT_TEXT_HEAD to `to` as a str, and `o` is empty. They are
 * text because the library wrote them: nothing looks at them again. The room
 * before them is for the header, so that a long text keeps the buffer it was
 * written into. lib/encoding/json.m31 knows the number (TEXT_START). */
#define RT_TEXT_HEAD 32
_Static_assert(sizeof(Str) <= RT_TEXT_HEAD, "a str's header fits before the text");

Obj *rt_bytes_to_text(Obj *o, int64_t to) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    if (to < RT_TEXT_HEAD || to >= b->len) rt_trap("index out of range");
    pieces_allow(&b->pieces, 0);
    int64_t n = to - RT_TEXT_HEAD;
    b->len = 0;
    /* A heap watch build counts every object where it is made. */
    if (RT_HEAPWATCH || n < 1024 || (o->flags & RC_F_ARENA) != 0) {
        return str_new((const char *)b->data + RT_TEXT_HEAD, n);
    }
    Str *s = (Str *)(void *)b->data;
    size_t size = (size_t)b->cap, less = (size_t)to + 1;
    if (size - less > less / 8) {
        void *p = rt_buf_resize(s, size, less);
        if (p != NULL) {
            s = p;
            size = less;
        }
    }
    b->data = rt_buf_alloc(8);
    if (b->data == NULL) rt_trap("out of memory");
    b->cap = 8;
    RT_COUNT(alloc);
    RC_TRACK_ALLOC();
    /* The buffer is the object's block now, so obj_free has to know its kind. */
    s->hdr = (Obj){ .rc = 1, .spare = (uint16_t)rt_mem_kind(size) };
    s->len = n;
    s->data = (char *)s + RT_TEXT_HEAD;
    ((char *)s)[to] = '\0';
    return &s->hdr;
}

/* ---- map --------------------------------------------------------------
 *
 * Open addressing with linear probing and a 70% load factor. One allocation
 * for the whole table, no per-entry node, and deletion leaves a tombstone so
 * a probe sequence is never broken.
 *
 * The layout (Map, MapSlot) is in rt.h, because a module constant's map is
 * laid out by the compiler as static data. So is the hashing: the compiler
 * places each key where map_probe below will look for it, which makes
 * hash_int, hash_key and the probe order part of that contract. Change them
 * together with src/middle/lower/consts.rs (`map_hash`), or every constant map
 * silently stops finding its keys -- corpus/core/742-const-map checks.
 *
 * A MK_OBJ key is the one kind the compiler CANNOT lay out: the hash is the
 * program's own `hash` method, which does not exist until the program runs.
 * So a module-constant map keyed on a user type is refused where it is
 * written, and `map_hash` over there stays int-and-str only.
 */

/* An OrderedMap of this many slots or fewer has no index. */
#define INSMAP_SMALL 8

/* The block behind `slots`: the slots, and an OrderedMap's index. */
static size_t map_bytes(bool ordered, int64_t cap) {
    size_t slot = sizeof(MapSlot);
    if (ordered && cap > INSMAP_SMALL) slot += 2 * sizeof(uint64_t);
    return (size_t)cap * slot;
}

/* The header's tag of an OrderedMap, for what serves it and a Map alike. */
#define MAP_TAG_ORDERED 2

static bool map_ordered(const Map *m) {
    return m->hdr.tag == MAP_TAG_ORDERED;
}

/* In place, like arr_drop_refs and lst_drop_refs and for the same reason:
 * the count is zero, so nothing the program can run reaches this map. */
static void map_drop(Obj *o) {
    Map *m = (Map *)o;
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->slots[i].state != SLOT_FULL) continue;
        if (m->key_ty != NULL) elem_dec(m->slots[i].k, 0, m->key_ty);
        if (m->val_ty != NULL) elem_dec(m->slots[i].v, m->slots[i].vt, m->val_ty);
    }
    rt_buf_free(m->slots, map_bytes(map_ordered(m), m->cap));
}

static void map_walk(Obj *o, VisitFn visit, void *ctx) {
    Map *m = (Map *)o;
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->slots[i].state != SLOT_FULL) continue;
        if (m->key_ty != NULL) elem_walk(m->slots[i].k, 0, m->key_ty, visit, ctx);
        if (m->val_ty != NULL) elem_walk(m->slots[i].v, m->slots[i].vt, m->val_ty, visit, ctx);
    }
}

const TypeInfo rt_map_type = { map_drop, map_walk, NULL, NULL, NULL, NULL, NULL,
                                &rt_map_type, 0, 7, "Map", NULL, 0, false, 0, NULL };
const TypeInfo rt_map_ord_type = { map_drop, map_walk, NULL, NULL, NULL, NULL, NULL,
                                    &rt_map_type, 0, 7, "Map", NULL, 0, true, 0, NULL };
const TypeInfo rt_insmap_type = { map_drop, map_walk, NULL, NULL, NULL, NULL, NULL,
                                &rt_insmap_type, 0, 8, "OrderedMap", NULL, 0, false, 0, NULL };
const TypeInfo rt_insmap_ord_type = { map_drop, map_walk, NULL, NULL, NULL, NULL, NULL,
                                    &rt_insmap_type, 0, 8, "OrderedMap", NULL, 0, true, 0, NULL };

static uint64_t hash_int(int64_t x) {
    /* splitmix64's finaliser: cheap and mixes the low bits, which matters
     * because linear probing is sensitive to clustering. */
    uint64_t z = (uint64_t)x + 0x9e3779b97f4a7c15ULL;
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ULL;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebULL;
    return z ^ (z >> 31);
}

/* Forced inline, with key_eq: a Map searches through one copy of each in
 * map_probe, and an OrderedMap's calls would otherwise make gcc put both out
 * of line there (hashmap 2% slower). */
RT_ACCESSOR uint64_t hash_key(const Map *m, int64_t k) {
    if (m->key == MK_OBJ) {
        /* The compiler refuses a map whose key type has no `hash`, so this
         * can only fail if the compiler and this file have gone out of step
         * -- a trap, not a jump through NULL. */
        if (m->key_ty == NULL || m->key_ty->hash == NULL)
            rt_trap("internal: a map key whose type has no `hash`");
        /* MIXED, not used raw. A hand-written `hash` is usually a field or a
         * sum of fields, so its low bits cluster, and linear probing turns
         * clustering into long probe runs. Mixing costs three multiplies and
         * makes a lazy `hash` behave; it preserves collisions exactly, so two
         * keys the program means to collide still do. */
        return hash_int(m->key_ty->hash((Obj *)(intptr_t)k));
    }
    if (m->key != MK_STR) return hash_int(k);
    const Str *s = (const Str *)(intptr_t)k;
    uint64_t h = 1469598103934665603ULL;      /* FNV-1a */
    for (int64_t i = 0; i < s->len; i++) {
        h ^= (unsigned char)s->data[i];
        h *= 1099511628211ULL;
    }
    return h;
}

RT_ACCESSOR bool key_eq(const Map *m, int64_t a, int64_t b) {
    if (m->key == MK_OBJ) {
        /* The same `eq` that `==` calls, so a map cannot disagree with the
         * operator about which keys are the same one. */
        if (m->key_ty == NULL || m->key_ty->eq == NULL)
            rt_trap("internal: a map key whose type has no `eq`");
        return m->key_ty->eq((Obj *)(intptr_t)a, (Obj *)(intptr_t)b);
    }
    if (m->key != MK_STR) return a == b;
    return rt_str_eq((Obj *)(intptr_t)a, (Obj *)(intptr_t)b);
}

static inline Obj *map_new(RtPlace at, const TypeInfo *ty, int64_t key, const TypeInfo *key_ty,
                           const TypeInfo *val_ty) {
    Map *m = (Map *)alloc_in(at, sizeof(Map), ty);
    if (ty == &rt_insmap_type) m->hdr.tag = MAP_TAG_ORDERED;
    m->slots = NULL;
    m->cap = 0;
    m->len = 0;
    m->used = 0;
    m->walks = 0;
    m->key = (uint8_t)key;
    m->key_ty = key_ty;
    m->val_ty = val_ty;
    return (Obj *)m;
}

Obj *rt_map_new(int64_t key, const TypeInfo *key_ty, const TypeInfo *val_ty) {
    return map_new(RT_HEAP, &rt_map_type, key, key_ty, val_ty);
}

Obj *rt_map_new_in(RtPlace at, int64_t key, const TypeInfo *key_ty, const TypeInfo *val_ty) {
    return map_new(at, &rt_map_type, key, key_ty, val_ty);
}

/* Index of the slot holding `k`, or of the first free slot for it. */
static int64_t map_probe(const Map *m, int64_t k, bool *found) {
    uint64_t h = hash_key(m, k);
    int64_t mask = m->cap - 1;
    int64_t i = (int64_t)(h & (uint64_t)mask);
    int64_t first_dead = -1;
    for (;;) {
        if (m->slots[i].state == SLOT_EMPTY) {
            *found = false;
            return first_dead >= 0 ? first_dead : i;
        }
        if (m->slots[i].state == SLOT_DEAD) {
            if (first_dead < 0) first_dead = i;
        } else if (key_eq(m, m->slots[i].k, k)) {
            *found = true;
            return i;
        }
        i = (i + 1) & mask;
    }
}

/* An empty block of `size` bytes for `m` (map_bytes). */
static MapSlot *map_table(Map *m, size_t size) {
    if ((m->hdr.flags & RC_F_ARENA) != 0) return memset(buf_new(&m->hdr, size), 0, size);
    MapSlot *t = rt_buf_zeroed(size);
    if (t == NULL) rt_trap("out of memory");
    return t;
}

/* `m` has a table of `oldcap` slots in the first half of `m->slots`, and the
 * second half is empty: put every entry where map_probe looks for it.
 *
 * It starts behind an empty slot, so no run of entries is cut in two, and
 * goes around the old table once. An entry that was at `i` finds a place in
 * front of `i`, at it, or as far along in the second half: only entries from
 * in front of it can be there, and none has moved back. So no entry is put
 * where one is that has not been moved yet. */
static void map_spread(Map *m, int64_t oldcap) {
    MapSlot *s = m->slots;
    uint64_t mask = (uint64_t)m->cap - 1;
    int64_t start = 0;
    while (s[start].state != SLOT_EMPTY) start++;
    for (int64_t n = 1; n < oldcap; n++) {
        int64_t i = (start + n) & (oldcap - 1);
        if (s[i].state == SLOT_EMPTY) continue;
        MapSlot e = s[i];
        s[i] = (MapSlot){ 0 };
        if (e.state != SLOT_FULL) continue;
        uint64_t to = hash_key(m, e.k) & mask;
        while (s[to].state != SLOT_EMPTY) to = (to + 1) & mask;
        s[to] = e;
    }
}

/* Rebuild the table at `cap`, dropping tombstones.
 *
 * `cap` is not always larger. A removed slot has to stay DEAD rather than
 * EMPTY so a probe does not stop short at it, and `used` counts those --
 * which means a map that is repeatedly filled and emptied grows without
 * bound while `len()` stays 0. Measured before this: 8M set/remove pairs on
 * a map that was never larger than one entry reached 100 MB resident.
 *
 * So when the load is tombstones rather than entries, rehash at the SAME
 * capacity and sweep them instead of doubling. */
static void map_rehash(Map *m, int64_t cap) {
    MapSlot *old = m->slots;
    int64_t oldcap = m->cap;

    /* A large table grows where it is, and only its new half takes memory
     * from the system. Not with a `hash` of the program: it may look at the
     * map, which is not in order until the last entry has moved. */
    if (cap == 2 * oldcap && m->key != MK_OBJ && (m->hdr.flags & RC_F_ARENA) == 0) {
        MapSlot *wide = rt_buf_widen(old, map_bytes(false, oldcap), map_bytes(false, cap));
        if (wide != NULL) {
            m->slots = wide;
            m->cap = cap;
            m->used = m->len;
            map_spread(m, oldcap);
            return;
        }
    }

    m->slots = map_table(m, map_bytes(false, cap));
    m->cap = cap;
    m->used = m->len;

    for (int64_t i = 0; i < oldcap; i++) {
        if (old[i].state != SLOT_FULL) continue;
        bool found;
        int64_t j = map_probe(m, old[i].k, &found);
        m->slots[j] = old[i];
    }
    if (old != NULL) buf_free(&m->hdr, old, map_bytes(false, oldcap));
}

/* The capacity a table outgrowing `cap` moves to. A small table quadruples:
 * a map is most often a record of a dozen fields built one `set` at a time,
 * and doubling from 8 rehashes it twice on the way (at the 6th and the 12th
 * entry) where quadrupling rehashes it once. Past 32 it doubles, so a big
 * table is never more than twice what it needs. */
static int64_t grown(int64_t cap) {
    return cap < 32 ? cap * 4 : cap * 2;
}

/* While a loop goes over the map its entries stay where they are (rt.h,
 * rt_map_enter). */
__attribute__((cold, noinline)) static _Noreturn void map_walked_trap(const char *what) {
    char msg[160];
    snprintf(msg, sizeof msg, "%s while a loop goes over the map; do it after the loop", what);
    rt_trap(msg);
}

static const char NEW_KEY[] = "a new key is added";

/* Slot `i` takes `k` and `v`: it holds the key already (`found`), or is free.
 * The mark the caller took comes off in here, before anything is released. */
static inline void map_store(Obj *o, int64_t i, bool found, int64_t k, int64_t v, int64_t vt,
                             bool guard) {
    Map *m = (Map *)o;
    if (found) {
        /* Retain BEFORE releasing. `m.set(k, m.get(k))` hands us the value
         * the slot already holds; releasing first would free it and the
         * retain would then resurrect freed memory. Every other overwrite
         * path -- StoreField, rt_index_set -- orders it this way too. */
        int64_t old = m->slots[i].v;
        int64_t old_vt = m->slots[i].vt;
        const TypeInfo *val_ty = m->val_ty;
        if (val_ty != NULL) elem_inc(v, vt, val_ty);
        m->slots[i].v = v;
        if (vt != 0) m->slots[i].vt = (uint64_t)vt;
        unhold_slot(o, old, val_ty);
        hold_slot(o, &rt_map_type, v, vt, val_ty);
        HW_ONLY(if (val_ty != NULL) {
            hw_let_go(o, old, HW_WHERE_VALUE);
            hw_hold(o, v, HW_WHERE_VALUE);
        })
        rc_guard_drop(o, RC_F_PROBING, guard);
        /* The mark comes off before the release: the value being replaced
         * may be the last of its kind, and its destructor is program code
         * that has every right to change this map. The slot already holds
         * the new value and `val_ty` is already in hand, so nothing here
         * reads `m` again after the release (docs/reentrancy-decision.md,
         * "The release paths"). */
        if (val_ty != NULL) elem_dec(old, old_vt, val_ty);
        return;
    }
    if (m->slots[i].state == SLOT_EMPTY) m->used++;
    m->slots[i].state = SLOT_FULL;
    m->slots[i].k = k;
    m->slots[i].v = v;
    if (vt != 0) m->slots[i].vt = (uint64_t)vt;
    m->len++;
    if (m->key_ty != NULL) elem_inc(k, 0, m->key_ty);
    if (m->val_ty != NULL) elem_inc(v, vt, m->val_ty);
    hold_slot(o, &rt_map_type, k, 0, m->key_ty);
    hold_slot(o, &rt_map_type, v, vt, m->val_ty);
    HW_ONLY(if (hw_watching() && m->key_ty != NULL) hw_hold(o, k, HW_WHERE_KEY);)
    HW_ONLY(if (hw_watching() && m->val_ty != NULL) hw_hold(o, v, HW_WHERE_VALUE);)
    rc_guard_drop(o, RC_F_PROBING, guard);
}

/* Every entry point below marks the map for the length of its own probe
 * (rc_guard_take, above). `map_probe` runs the program's `hash` and `eq` and
 * then hands back a slot INDEX, which the caller reads and writes after the
 * callback has returned; a `set` or a `remove` from inside that callback
 * rehashes the table and the index means nothing any more. `map_rehash`
 * probes too, so a `set` is marked across the rehash as well as the probe.
 *
 * `get` and `has` change nothing but are marked all the same: they hold an
 * index across program code exactly as `set` does. After rt_map_find the
 * index is good until the program runs again: `get` reads the value at once. */
static inline void map_put(Obj *o, int64_t k, int64_t v, int64_t vt) {
    rt_check_mutable(o);
    bool guard = rc_guard_take(o, RC_F_PROBING);
    Map *m = (Map *)o;
    /* Rehash before probing, so a full table can never spin forever. Double
     * only when live entries are what fills it; when the load is mostly
     * tombstones, sweep them at the current capacity instead.
     *
     * Not under a loop, which no entry may move: the key has to be there
     * then, so nothing is added, and the table is below its load already. */
    if (m->cap == 0) {
        map_rehash(m, 8);
    } else if ((m->used + 1) * 10 >= m->cap * 7 && m->walks == 0) {
        map_rehash(m, (m->len + 1) * 10 >= m->cap * 4 ? grown(m->cap) : m->cap);
    }

    bool found;
    int64_t i = map_probe(m, k, &found);
    if (!found && __builtin_expect(m->walks != 0, 0)) map_walked_trap(NEW_KEY);
    map_store(o, i, found, k, v, vt, guard);
}

void rt_map_set(Obj *o, int64_t k, int64_t v) {
    map_put(o, k, v, 0);
}

void rt_map_set2(Obj *o, int64_t k, RtIface v) {
    map_put(o, k, (int64_t)(intptr_t)v.o, (int64_t)(intptr_t)v.vt);
}

/* The slot `k` is in, for rt_map_val_at, or -1. */
int64_t rt_map_find(Obj *o, int64_t k) {
    Map *m = (Map *)o;
    if (m->cap == 0) return -1;
    bool guard = rc_guard_take(o, RC_F_PROBING);
    bool found;
    int64_t i = map_probe(m, k, &found);
    rc_guard_drop(o, RC_F_PROBING, guard);
    return found ? i : -1;
}

bool rt_map_has(Obj *o, int64_t k) {
    return rt_map_find(o, k) >= 0;
}

/* Entry `i` goes. The mark comes off in here, as in map_store. */
static inline void map_cut(Obj *o, int64_t i, bool guard) {
    Map *m = (Map *)o;
    MapSlot gone = m->slots[i];
    /* Both types are read BEFORE the first release, so that nothing after it
     * reads the map again: the value's sat after the key's release, and a key
     * destructor that dropped the last reference to this map would have made
     * that a read of freed memory. It cannot today -- the caller retains the
     * receiver across a call that can release (src/middle/lower/hold.rs,
     * `releases`) -- and the runtime no longer relies on it either
     * (docs/reentrancy-decision.md, "The release paths"; corpus/core/1154). */
    const TypeInfo *key_ty = m->key_ty;
    const TypeInfo *val_ty = m->val_ty;
    m->slots[i].state = SLOT_DEAD;   /* not EMPTY: a probe must not stop here */
    m->len--;
    unhold_slot(o, gone.k, key_ty);
    unhold_slot(o, gone.v, val_ty);
    HW_ONLY(if (key_ty != NULL) hw_let_go(o, gone.k, HW_WHERE_KEY);)
    HW_ONLY(if (val_ty != NULL) hw_let_go(o, gone.v, HW_WHERE_VALUE);)
    /* The slot is gone from the table before either release runs: a
     * destructor is program code and may look at this map, which must
     * already read as one entry shorter, and may change it, which the mark
     * must no longer refuse. */
    rc_guard_drop(o, RC_F_PROBING, guard);
    if (key_ty != NULL) elem_dec(gone.k, 0, key_ty);
    if (val_ty != NULL) elem_dec(gone.v, gone.vt, val_ty);
}

void rt_map_remove(Obj *o, int64_t k) {
    rt_check_mutable(o);
    Map *m = (Map *)o;
    if (m->cap == 0) return;
    bool guard = rc_guard_take(o, RC_F_PROBING);
    bool found;
    int64_t i = map_probe(m, k, &found);
    if (!found) {
        rc_guard_drop(o, RC_F_PROBING, guard);
        return;
    }
    map_cut(o, i, guard);
}

/* Keys and values as a List, to sort or to keep. A loop reads the slots
 * themselves (rt.h, rt_map_enter).
 *
 * Insertion order is NOT preserved: the order is the table's, which changes
 * when the table rehashes. Nothing promises otherwise.
 *
 * The list holds its own reference to each element, like any container. */
static Obj *map_collect(Obj *o, bool want_keys) {
    Map *m = (Map *)o;
    const TypeInfo *elem = want_keys ? m->key_ty : m->val_ty;
    /* Sized once: the count is known, and growing a list of a dozen by
     * doubling is three allocations where one will do. */
    Lst *out = lst_sized(RT_HEAP, m->len, elem);
    int64_t *to = out->data;
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->slots[i].state != SLOT_FULL) continue;
        *to++ = want_keys ? m->slots[i].k : m->slots[i].v;
        if (elem == &rt_iface_type) *to++ = m->slots[i].vt;
    }
    if (elem != NULL) slots_inc(out->data, out->len, elem);
    HW_ONLY(if (elem != NULL && hw_tracing()) hw_fresh_collection((Obj *)out);)
    return (Obj *)out;
}

Obj *rt_map_keys(Obj *o) {
    return map_collect(o, true);
}

Obj *rt_map_values(Obj *o) {
    return map_collect(o, false);
}

static void map_clear(Obj *o) {
    rt_check_mutable(o);
    Map *m = (Map *)o;
    if (__builtin_expect(m->walks != 0, 0)) map_walked_trap("the map is cleared");
    /* The table is detached BEFORE anything is released. A value's
     * destructor is program code, it may reach this map, and it must find an
     * empty one it can fill again rather than the table being walked. */
    MapSlot *old = m->slots;
    int64_t oldcap = m->cap;
    size_t bytes = map_bytes(map_ordered(m), oldcap);
    const TypeInfo *key_ty = m->key_ty;
    const TypeInfo *val_ty = m->val_ty;
    m->slots = NULL;
    m->cap = 0;
    m->len = 0;
    m->used = 0;
    buf_detach(o, bytes);
    bool heap = (o->flags & RC_F_ARENA) == 0;
    HW_ONLY(if (hw_tracing()) hw_trace_drop_holder(o);)
    if (!heap) {
        for (int64_t i = 0; i < oldcap; i++) {
            if (old[i].state != SLOT_FULL) continue;
            unhold_slot(o, old[i].k, key_ty);
            unhold_slot(o, old[i].v, val_ty);
        }
    }
    for (int64_t i = 0; i < oldcap; i++) {
        if (old[i].state != SLOT_FULL) continue;
        if (key_ty != NULL) elem_dec(old[i].k, 0, key_ty);
        if (val_ty != NULL) elem_dec(old[i].v, old[i].vt, val_ty);
    }
    if (heap) rt_buf_free(old, bytes);
}

void rt_map_clear(Obj *o) {
    map_clear(o);
}

/* `clone(m)`: a new map with the same entries, each key and value retained
 * once more -- shallow, like rt_seq_clone. It exists so that a constant map
 * has the same way out as a constant array: `clone(TABLE)` is the mutable
 * copy. The table is copied as it stands, tombstones and all; the copy
 * sweeps them on its first rehash the way the original would have. */
static Obj *map_clone(Obj *o, const TypeInfo *ty) {
    const Map *m = (const Map *)o;
    Map *c = (Map *)map_new(RT_HEAP, ty, m->key, m->key_ty, m->val_ty);
    if (m->cap == 0) return (Obj *)c;
    size_t bytes = map_bytes(map_ordered(c), m->cap);
    c->slots = rt_buf_alloc(bytes);
    if (c->slots == NULL) rt_trap("out of memory");
    memcpy(c->slots, m->slots, bytes);
    c->cap = m->cap;
    c->len = m->len;
    c->used = m->used;
    for (int64_t i = 0; i < c->cap; i++) {
        if (c->slots[i].state != SLOT_FULL) continue;
        if (c->key_ty != NULL) elem_inc(c->slots[i].k, 0, c->key_ty);
        if (c->val_ty != NULL) elem_inc(c->slots[i].v, c->slots[i].vt, c->val_ty);
    }
    HW_ONLY(if (hw_tracing()) hw_fresh_collection((Obj *)c);)
    return (Obj *)c;
}

Obj *rt_map_clone(Obj *o) {
    return map_clone(o, &rt_map_type);
}

/* ---- OrderedMap -------------------------------------------------------
 *
 * A Map (rt.h) whose slots are filled from the front, so that walking them
 * is walking the entries in insertion order. `cap` is 0, 8 or a larger power
 * of two. Up to 8 slots a search compares the key with each entry. Above
 * that, `2 * cap` words follow the slots in the same block:
 *
 *     low half of the key's hash << 32 | the entry's position + 1
 *
 * and 0 for a free one. The hash half says where the word goes (linear
 * probing) and keeps a search from reading entries that cannot match.
 *
 * A removed entry turns SLOT_DEAD and its word stays, which is what keeps a
 * probe going past it. Every entry ever added since the last growth has one
 * word, so the index is at most half full and a probe always ends.
 *
 * A module constant is laid out by the compiler the same way
 * (src/middle/lower/consts.rs, `add_ordered_map`). */
static uint64_t *insmap_index(const Map *m) {
    return (uint64_t *)(void *)(m->slots + m->cap);
}

static void insmap_index_add(Map *m, uint32_t h, int64_t pos) {
    uint64_t *index = insmap_index(m);
    uint64_t mask = (uint64_t)m->cap * 2 - 1;
    uint64_t i = h & mask;
    while (index[i] != 0) i = (i + 1) & mask;
    index[i] = (uint64_t)h << 32 | (uint64_t)(pos + 1);
}

/* The position of `k`, or -1. `*h` is its hash if there is an index. */
static inline int64_t insmap_find(const Map *m, int64_t k, uint32_t *h) {
    if (m->cap <= INSMAP_SMALL) {
        for (int64_t i = 0; i < m->used; i++) {
            if (m->slots[i].state == SLOT_FULL && key_eq(m, m->slots[i].k, k)) return i;
        }
        return -1;
    }
    *h = (uint32_t)hash_key(m, k);
    const uint64_t *index = insmap_index(m);
    uint64_t mask = (uint64_t)m->cap * 2 - 1;
    for (uint64_t i = *h & mask; index[i] != 0; i = (i + 1) & mask) {
        if ((uint32_t)(index[i] >> 32) != *h) continue;
        int64_t at = (int64_t)(uint32_t)index[i] - 1;
        if (m->slots[at].state == SLOT_FULL && key_eq(m, m->slots[at].k, k)) return at;
    }
    return -1;
}

/* The reference to `c` that its old holder gives up is now `h`'s, which is in
 * the arena `a`. */
static inline void take_slot(RtArena *a, Obj *h, const TypeInfo *hty, Obj *c, const TypeInfo *cty) {
    if (c == NULL) return; /* a case without a payload */
    if ((c->flags & RC_F_ARENA) != 0 && rt_arena_of(c) == a) {
        a->count--;
        RT_ARENA_OUTSIDE(c, -1);
    } else {
        rt_arena_hold(h, hty, c, cty);
    }
}

/* What lib/encoding/json.m31 builds a document with: an empty list or
 * OrderedMap in an arena gets the last elements of lists on the heap, all at
 * once and with just the room they need. Nothing of the program runs in here:
 * the keys are strings. */
void rt_list_take(Obj *o, Obj *from, int64_t start) {
    Lst *l = (Lst *)o;
    Lst *f = (Lst *)from;
    int64_t n = f->len - start;
    if (l->cap > 0 || start < 0 || n < 0 || (o->flags & RC_F_ARENA) == 0) rt_trap("internal: list_take");
    if (n == 0) return;
    rt_check_mutable(from);
    pieces_allow(&f->pieces, start);
    l->data = buf_new(o, slot_bytes(0, n, 1));
    l->cap = n;
    l->len = n;
    f->len = start;
    memcpy(l->data, f->data + start, (size_t)n * sizeof(int64_t));
    HW_ONLY(for (int64_t i = 0; hw_watching() && i < n; i++) hw_let_go(from, l->data[i], HW_WHERE_ELEM);)
    RtArena *a = rt_arena_of(o);
    for (int64_t i = 0; i < n; i++) {
        take_slot(a, o, &rt_lst_ref_type, (Obj *)(intptr_t)l->data[i], l->elem);
    }
    HW_ONLY(if (hw_tracing()) hw_fresh_collection(o);)
}

void rt_map_take(Obj *o, Obj *names, int64_t start, Obj *values) {
    Map *m = (Map *)o;
    Lst *ks = (Lst *)names;
    Lst *vs = (Lst *)values;
    int64_t n = ks->len - start;
    if (m->cap > 0 || start < 0 || n < 0 || n > vs->len || m->key != MK_STR || (o->flags & RC_F_ARENA) == 0) {
        rt_trap("internal: map_take");
    }
    if (n == 0) return;
    rt_check_mutable(names);
    rt_check_mutable(values);
    pieces_allow(&ks->pieces, start);
    pieces_allow(&vs->pieces, vs->len - n);
    int64_t cap = 1;
    while (cap < n) cap *= 2;
    if (cap > INT64_C(1) << 31) rt_trap("map too large");
    m->slots = map_table(m, map_bytes(true, cap));
    m->cap = cap;
    const int64_t *k = ks->data + start;
    const int64_t *v = vs->data + (vs->len - n);
    ks->len = start;
    vs->len -= n;
    RtArena *a = rt_arena_of(o);
    for (int64_t j = 0; j < n; j++) {
        HW_ONLY(if (hw_watching()) { hw_let_go(names, k[j], HW_WHERE_ELEM); hw_let_go(values, v[j], HW_WHERE_ELEM); })
        uint32_t h = 0;
        int64_t i = insmap_find(m, k[j], &h);
        if (i >= 0) {
            /* The value that was there has to be let go of first. */
            unhold_slot(o, m->slots[i].v, m->val_ty);
            elem_dec(m->slots[i].v, 0, m->val_ty);
            rc_dec((Obj *)(intptr_t)k[j], &rt_str_type);
        } else {
            i = m->used++;
            m->len++;
            if (cap > INSMAP_SMALL) insmap_index_add(m, h, i);
            m->slots[i].state = SLOT_FULL;
            m->slots[i].k = k[j];
            take_slot(a, o, &rt_map_type, (Obj *)(intptr_t)k[j], &rt_str_type);
        }
        m->slots[i].v = v[j];
        take_slot(a, o, &rt_map_type, (Obj *)(intptr_t)v[j], m->val_ty);
    }
    HW_ONLY(if (hw_tracing()) hw_fresh_collection(o);)
}

/* Every slot is used: move the live entries to a new block, twice the size
 * or more only if they fill over half of this one. The new block is put in
 * place when it is complete, because the program's `hash` runs in here and
 * may read the map. */
static void insmap_grow(Map *m) {
    Map n = *m;
    n.cap = m->cap == 0 ? INSMAP_SMALL : m->len * 2 > m->cap ? grown(m->cap) : m->cap;
    /* A word of the index has 32 bits for a position and 32 for the hash. */
    if (n.cap > INT64_C(1) << 31) rt_trap("map too large");
    n.slots = map_table(m, map_bytes(true, n.cap));
    n.used = 0;
    for (int64_t i = 0; i < m->used; i++) {
        if (m->slots[i].state != SLOT_FULL) continue;
        if (n.cap > INSMAP_SMALL) insmap_index_add(&n, (uint32_t)hash_key(m, m->slots[i].k), n.used);
        n.slots[n.used++] = m->slots[i];
    }
    if (m->slots != NULL) buf_free(&m->hdr, m->slots, map_bytes(true, m->cap));
    m->slots = n.slots;
    m->cap = n.cap;
    m->used = n.used;
}

static inline void insmap_put(Obj *o, int64_t k, int64_t v, int64_t vt) {
    rt_check_mutable(o);
    bool guard = rc_guard_take(o, RC_F_PROBING);
    Map *m = (Map *)o;
    uint32_t h = 0;
    int64_t i = insmap_find(m, k, &h);
    bool found = i >= 0;
    if (!found) {
        if (__builtin_expect(m->walks != 0, 0)) map_walked_trap(NEW_KEY);
        if (m->used == m->cap) {
            bool hashed = m->cap > INSMAP_SMALL;
            insmap_grow(m);
            if (!hashed && m->cap > INSMAP_SMALL) h = (uint32_t)hash_key(m, k);
        }
        i = m->used;
        if (m->cap > INSMAP_SMALL) insmap_index_add(m, h, i);
    }
    map_store(o, i, found, k, v, vt, guard);
}

void rt_insmap_set(Obj *o, int64_t k, int64_t v) {
    insmap_put(o, k, v, 0);
}

void rt_insmap_set2(Obj *o, int64_t k, RtIface v) {
    insmap_put(o, k, (int64_t)(intptr_t)v.o, (int64_t)(intptr_t)v.vt);
}

int64_t rt_insmap_find(Obj *o, int64_t k) {
    bool guard = rc_guard_take(o, RC_F_PROBING);
    uint32_t h;
    int64_t i = insmap_find((const Map *)o, k, &h);
    rc_guard_drop(o, RC_F_PROBING, guard);
    return i;
}

bool rt_insmap_has(Obj *o, int64_t k) {
    return rt_insmap_find(o, k) >= 0;
}

void rt_insmap_remove(Obj *o, int64_t k) {
    rt_check_mutable(o);
    bool guard = rc_guard_take(o, RC_F_PROBING);
    uint32_t h;
    int64_t i = insmap_find((const Map *)o, k, &h);
    if (i < 0) {
        rc_guard_drop(o, RC_F_PROBING, guard);
        return;
    }
    map_cut(o, i, guard);
}

Obj *rt_insmap_new(int64_t key, const TypeInfo *key_ty, const TypeInfo *val_ty) {
    return map_new(RT_HEAP, &rt_insmap_type, key, key_ty, val_ty);
}

Obj *rt_insmap_new_in(RtPlace at, int64_t key, const TypeInfo *key_ty, const TypeInfo *val_ty) {
    return map_new(at, &rt_insmap_type, key, key_ty, val_ty);
}

void rt_insmap_clear(Obj *o) {
    map_clear(o);
}

Obj *rt_insmap_clone(Obj *o) {
    return map_clone(o, &rt_insmap_type);
}

/* ---- concurrency ------------------------------------------------------
 *
 * `spawn` always means a green thread now (docs/concurrency-decision.md,
 * "The decision being made here, stated precisely"): a conditional
 * spawn -- OS thread sometimes, green thread other times -- would have
 * reintroduced the exact "two kinds of concurrency" split this language's
 * uncoloured design exists to reject, and it would have left `Chan`/`net`
 * unable to tell which kind of caller they had, which is the other half of
 * why the choice is unconditional rather than a runtime flag.
 *
 * One process-wide scheduler, created lazily on first use by whichever
 * happens first -- `rt_run_program` (always first in practice, since it
 * runs before the program's own first statement) or, defensively, a direct
 * `rt_spawn`/`Chan` call from a hand-written C caller that does not go
 * through `rt_run_program`. `pthread_once` makes this race-free without a
 * hand-rolled double-checked lock. */
static rt_scheduler_t *g_sched = NULL;
static pthread_once_t  g_sched_once = PTHREAD_ONCE_INIT;

static void init_global_scheduler(void) {
    /* Every compiled program's queue limit is 1 Mi green threads unless an
     * operator set LANG_GLOBAL_QUEUE_CAP (scheduler.h's env contract is
     * respected). A green thread that spawns into a full queue parks
     * instead of blocking its carrier (scheduler.c, squeue_push), but a
     * carrier requeueing a woken or preempted green thread still blocks
     * its OS thread on a full queue, so a high limit keeps that out of
     * reach. It costs nothing up front: the ring starts at 256 slots and
     * grows only as deep as the queue actually gets (squeue_grow), so
     * servers do not need LANG_GLOBAL_QUEUE_CAP to keep memory flat.
     * Standalone scheduler tests call rt_sched_create directly and keep
     * its own default (64). */
    if (getenv("LANG_GLOBAL_QUEUE_CAP") == NULL) {
        setenv("LANG_GLOBAL_QUEUE_CAP", "1048576", 1);
    }
    g_sched = rt_sched_create(0); /* 0: auto-detect carrier count */
    /* The blocking-FFI handoff monitor is opt-in (scheduler.h) and is turned
     * on here, unconditionally, for every compiled program. Converting
     * net.src's sockets to non-blocking-plus-reactor (below, and
     * lib/net.src) covers the common, previously-UNBOUNDED blocking I/O
     * paths, but it is not exhaustive: regular-file I/O, `os.run`'s process
     * wait, DNS resolution (`__resolve`) and a terminal's canonical-mode
     * read are all still genuinely blocking syscalls a green thread can make
     * (unconverted -- out of this task's scope, which is `spawn`, `Chan` and
     * net.src specifically), and any one of them can now wait indefinitely
     * on a real event outside the process (another program's stdout, a
     * user's keypress). Before `spawn` meant a green thread, each such call
     * had its own OS thread and starved nobody; now several green threads
     * can share one carrier, so one stuck in any of those calls would freeze
     * every sibling queued behind it on the same carrier without this.  The
     * monitor hands a stuck carrier's queued-but-not-yet-run siblings to
     * another carrier -- it does not make the stuck call itself any faster,
     * only stops it from also stalling unrelated work. 20ms/5ms are chosen
     * to be short enough that an interactive or latency-sensitive program
     * does not visibly stall on one slow carrier, and long enough not to
     * mistake an ordinary brief syscall for a stuck one; like `fuel_size`,
     * these are a reasonable starting point rather than a hardware-tuned
     * figure. */
    rt_sched_start_blocking_monitor(g_sched, 20ull * 1000 * 1000,
                                     5ull * 1000 * 1000);
}

rt_scheduler_t *rt_global_scheduler(void) {
    pthread_once(&g_sched_once, init_global_scheduler);
    return g_sched;
}

/* The epoll reactor (runtime/reactor.h) that lib/net.src's `__wait_io`
 * parks against (rt_wait_io, in the net primitives section below). Lazily
 * created the same way as the scheduler, and bound to it: there is exactly
 * one of each per process, matching "a real deployment has exactly one
 * scheduler" (scheduler.h). */
static rt_reactor_t   *g_reactor = NULL;
static pthread_once_t  g_reactor_once = PTHREAD_ONCE_INIT;

static void init_global_reactor(void) {
    g_reactor = rt_reactor_create(rt_global_scheduler());
}

static rt_reactor_t *rt_global_reactor(void) {
    pthread_once(&g_reactor_once, init_global_reactor);
    return g_reactor;
}

/* rt_run_program's own teardown, below, needs to stop the reactor thread
 * (if one was ever started -- a program that never calls into `net` never
 * triggers init_global_reactor, and `g_reactor` stays NULL for its whole
 * life) before any scheduler memory it might still touch is freed. Reading
 * `g_reactor` here with no lock is safe only because rt_run_program is the
 * single, one-time, main-thread-only call site (its own header comment),
 * invoked strictly after every carrier OS thread has already been joined
 * (rt_sched_shutdown) -- so nothing concurrent can still be racing
 * init_global_reactor's own write to it by the time this runs. */
static void rt_global_reactor_destroy_if_created(void) {
    if (g_reactor != NULL) {
        rt_reactor_destroy(g_reactor);
        g_reactor = NULL;
    }
}

/* A FIFO queue of green-thread ids waiting to send or to receive on one
 * `Chan`. Plural matters: with OS-thread `spawn`, several threads could
 * block on `pthread_cond_wait` at once and the condvar's own wait queue
 * handled that for free. A green thread cannot block a carrier, so parking
 * it needs somewhere of our own to remember WHICH green thread(s) are
 * waiting, so the right one(s) get `rt_sched_unpark`-ed back -- not just
 * "someone, whoever the OS wakes next", which a condvar does not actually
 * promise in a useful order either.
 *
 * FIFO, not LIFO or unordered: a channel is a queue in the language's own
 * vocabulary (docs/concurrency-decision.md's accept-loop example hands
 * connections to workers through one), and waking the longest-waiting
 * green thread first is the one order that cannot starve a waiter
 * indefinitely while newer ones keep being satisfied first -- the same
 * fairness argument that makes Go's channels and POSIX's own documented
 * (if not always delivered) condvar semantics both pick FIFO. A plain
 * singly-linked list, one small malloc per park and one free per wake: this
 * is not a hot path relative to the rest of a channel operation (a lock
 * already taken, a potential context switch already paid for), so the
 * "correctness over cleverness" choice this codebase already makes for the
 * scheduler's own registry (runtime/scheduler.c) and the reactor's waiter
 * map (runtime/reactor.c) applies here too. */
typedef struct rt_chan_waiter {
    uint32_t               id;
    struct rt_chan_waiter *next;
} rt_chan_waiter_t;

typedef struct {
    rt_chan_waiter_t *head;
    rt_chan_waiter_t *tail;
} rt_chan_wqueue_t;

static void wq_push(rt_chan_wqueue_t *q, uint32_t id) {
    rt_chan_waiter_t *n = malloc(sizeof *n);
    if (n == NULL) rt_trap("out of memory: channel waiter");
    n->id = id;
    n->next = NULL;
    if (q->tail != NULL) q->tail->next = n; else q->head = n;
    q->tail = n;
}

/* True and `*out` set if a waiter was dequeued; false if the queue is
 * empty. Popping is the ONLY way an id ever leaves this queue -- there is
 * no separate removal path -- so every successful `rt_sched_unpark` a
 * send/recv does for a waiter corresponds to exactly one pop, which is what
 * makes the wake protocol below race-free without a condvar-style
 * "recheck, it might have been a spurious wakeup" step: the only way to be
 * woken via this queue is for the waker to have already popped this exact
 * id under this exact lock. */
static bool wq_pop(rt_chan_wqueue_t *q, uint32_t *out) {
    rt_chan_waiter_t *n = q->head;
    if (n == NULL) return false;
    q->head = n->next;
    if (q->head == NULL) q->tail = NULL;
    *out = n->id;
    free(n);
    return true;
}

/* Detach the whole queue (for `rt_chan_close`, which must wake EVERY
 * waiter, not one) and hand back its head; the caller walks and frees it
 * after unlocking, the same "collect under the lock, act after releasing
 * it" shape send/recv use below. */
static rt_chan_waiter_t *wq_drain(rt_chan_wqueue_t *q) {
    rt_chan_waiter_t *n = q->head;
    q->head = q->tail = NULL;
    return n;
}

struct Chan {
    Obj              hdr;      /* RC_F_IMMORTAL; `refs` is the count */
    int64_t          refs;     /* atomic: every thread holding it counts */
    const TypeInfo  *elem;     /* the values' type, as in an Arr (rt.h) */
    pthread_mutex_t  lock;
    int64_t         *buf;
    int64_t          cap;
    int64_t          len;
    int64_t          head;
    bool             closed;
    bool             in_arena; /* atomic: an arena may hold it */
    rt_chan_wqueue_t recv_waiters; /* parked on `recv`: channel was empty */
    rt_chan_wqueue_t send_waiters; /* parked on `send`: channel was full */
};

static const TypeInfo *chan_elem(const Obj *o) {
    return ((const Chan *)o)->elem;
}

static void chan_held(Obj *o) {
    __atomic_store_n(&((Chan *)o)->in_arena, true, __ATOMIC_RELAXED);
}

/* The last reference went: free the channel and release what is still
 * queued in it.
 *
 * No other thread can be inside a send, recv or close on it, nor parked in
 * one, because each of those calls is made through a reference its caller
 * holds for the whole call -- a local, a temporary, a field of something it
 * owns, or a parameter its own caller holds -- and that reference counts.
 * So both waiter queues are empty here and nobody can take the lock again;
 * the queues are freed anyway, defensively, and RC_DEBUG checks the claim.
 *
 * The queued values were moved in by their senders and nobody can receive
 * them now. A sent object has a count the uniqueness check proved private,
 * so it is released here, on whichever thread let the channel go -- the
 * same as an object a thread drops after `recv`. The acquire half of the
 * decrement in rt_chan_release makes every sender's writes visible first. */
RT_MEM_OUTLINE static void chan_free(Chan *c) {
    RC_ASSERT(c->recv_waiters.head == NULL && c->send_waiters.head == NULL,
              "a channel was freed with a thread still waiting on it");
    pthread_mutex_destroy(&c->lock);
    rt_chan_waiter_t *n;
    n = wq_drain(&c->recv_waiters);
    while (n != NULL) { rt_chan_waiter_t *next = n->next; free(n); n = next; }
    n = wq_drain(&c->send_waiters);
    while (n != NULL) { rt_chan_waiter_t *next = n->next; free(n); n = next; }
    int64_t *buf = c->buf;
    int64_t len = c->len, head = c->head, cap = c->cap;
    const TypeInfo *elem = c->elem;
    RC_TRACK_FREE();
    obj_free(&c->hdr);
    if (elem != NULL) {
        int64_t w = elem_slots(elem);
        for (int64_t i = 0; i < len; i++) {
            const int64_t *at = buf + (head + i) % cap * w;
            elem_dec(at[0], at[w - 1], elem);
        }
    }
    rt_buf_free(buf, slot_bytes(0, cap, elem_slots(elem)));
}

void rt_chan_retain(Obj *o) {
    RT_COUNT_RC(false);
    __atomic_add_fetch(&((Chan *)o)->refs, 1, __ATOMIC_RELAXED);
}

void rt_chan_release(Obj *o) {
    RT_COUNT_RC(true);
    Chan *c = (Chan *)o;
    int64_t left = __atomic_sub_fetch(&c->refs, 1, __ATOMIC_ACQ_REL);
    RC_ASSERT(left >= 0, "channel decrement below zero");
    if (left == 0) chan_free(c);
}

/* No drop function: rc_release never sees a channel; chan_free is its
 * release. */
const TypeInfo rt_chan_type = { NULL, NULL, NULL, NULL,
                                NULL, NULL, NULL,
                                &rt_chan_type, 0, 0, "Chan", NULL, 0, false, 0, NULL };

Chan *rt_chan_new(int64_t capacity, const TypeInfo *elem) {
    if (capacity < 1) rt_trap("channel capacity must be at least 1");
    Chan *c = (Chan *)rt_alloc_immortal(sizeof(Chan), &rt_chan_type);
    /* A channel is the one value that must be reachable from several threads
     * at once -- that is its whole job -- so it is exempt from the move rule
     * that keeps everything else single-threaded, and its count would race
     * if it were the ordinary non-atomic one. So the header keeps
     * RC_F_IMMORTAL, which every walk, copy, freeze and uniqueness check
     * already skips, and the real count is `refs`, changed atomically by
     * rt_chan_retain and rt_chan_release above. The last reference
     * frees it (chan_free). Until 0.14 a channel was never freed at all. */
    RC_TRACK_ALLOC();
    c->refs = 1;
    c->elem = elem;
    c->buf = rt_buf_alloc(slot_bytes(0, capacity, elem_slots(elem)));
    if (c->buf == NULL) rt_trap("out of memory");
    c->cap = capacity;
    c->len = 0;
    c->head = 0;
    c->closed = false;
    c->in_arena = false;
    c->recv_waiters.head = c->recv_waiters.tail = NULL;
    c->send_waiters.head = c->send_waiters.tail = NULL;
    pthread_mutex_init(&c->lock, NULL);
    return c;
}

/* send/recv below both follow the same shape: lock, loop while the channel
 * cannot satisfy this call yet, enqueue THIS green thread's own id on the
 * relevant waiter queue, unlock, park, relock, recheck. The enqueue happens
 * BEFORE the unlock, which is what closes the lost-wakeup race: the id is
 * findable by the other side (under the same lock) from the moment it is
 * queued, so a send/recv on the other end that runs in the gap between this
 * thread's unlock and its own rt_sched_park call will already find this id
 * in the queue, pop it, and call rt_sched_unpark for it -- and
 * rt_sched_unpark is documented safe to call at any point relative to the
 * matching rt_sched_park, including before it (scheduler.h's "park/unpark"
 * section). The `while`, not `if`, is still needed even though wakes are
 * targeted rather than broadcast: the lock is released between "someone
 * freed a slot" and "this thread actually runs again", during which a
 * THIRD, never-parked green thread can walk straight in and take the slot
 * first (ordinary lock contention, not a flaw in the wake protocol), so the
 * condition is rechecked and the thread re-queues itself if it lost that
 * race -- the same reason a condvar wait is always written in a loop. */

static void chan_refuse_own(const Chan *c, int64_t v, int64_t vt);

static void chan_put(Chan *c, int64_t slot, int64_t vt) {
    if (__builtin_expect(__atomic_load_n(&c->in_arena, __ATOMIC_RELAXED), 0)) chan_refuse_own(c, slot, vt);
    pthread_mutex_lock(&c->lock);
    while (c->len == c->cap && !c->closed) {
        uint32_t my_id = rt_sched_current_green_id();
        wq_push(&c->send_waiters, my_id);
        pthread_mutex_unlock(&c->lock);
        rt_sched_park(RT_GT_PARKED_CHAN);
        pthread_mutex_lock(&c->lock);
    }
    if (c->closed) {
        pthread_mutex_unlock(&c->lock);
        rt_trap("send on a closed channel");
    }
    int64_t at = (c->head + c->len) % c->cap;
    if (c->elem == &rt_iface_type) {
        c->buf[2 * at] = slot;
        c->buf[2 * at + 1] = vt;
    } else {
        c->buf[at] = slot;
    }
    c->len++;
    uint32_t wake_id;
    bool woke = wq_pop(&c->recv_waiters, &wake_id);
    pthread_mutex_unlock(&c->lock);
    if (woke) rt_sched_unpark(rt_global_scheduler(), wake_id);
}

void rt_chan_send(Chan *c, int64_t slot) {
    chan_put(c, slot, 0);
}

void rt_chan_send2(Chan *c, RtIface v) {
    chan_put(c, (int64_t)(intptr_t)v.o, (int64_t)(intptr_t)v.vt);
}

static int64_t chan_take(Chan *c, int64_t *vt) {
    pthread_mutex_lock(&c->lock);
    while (c->len == 0 && !c->closed) {
        uint32_t my_id = rt_sched_current_green_id();
        wq_push(&c->recv_waiters, my_id);
        pthread_mutex_unlock(&c->lock);
        rt_sched_park(RT_GT_PARKED_CHAN);
        pthread_mutex_lock(&c->lock);
    }
    if (c->len == 0) {
        pthread_mutex_unlock(&c->lock);
        rt_trap("receive on a closed and empty channel");
    }
    int64_t v;
    if (c->elem == &rt_iface_type) {
        v = c->buf[2 * c->head];
        *vt = c->buf[2 * c->head + 1];
    } else {
        v = c->buf[c->head];
    }
    c->head = (c->head + 1) % c->cap;
    c->len--;
    uint32_t wake_id;
    bool woke = wq_pop(&c->send_waiters, &wake_id);
    pthread_mutex_unlock(&c->lock);
    if (woke) rt_sched_unpark(rt_global_scheduler(), wake_id);
    return v;
}

int64_t rt_chan_recv(Chan *c) {
    int64_t vt;
    return chan_take(c, &vt);
}

RtIface rt_chan_recv2(Chan *c) {
    int64_t vt = 0;
    int64_t v = chan_take(c, &vt);
    return (RtIface){ (Obj *)(intptr_t)v, (const RtVt *)(intptr_t)vt };
}

void rt_chan_close(Chan *c) {
    pthread_mutex_lock(&c->lock);
    c->closed = true;
    /* Every waiter on both queues must wake -- closing flips `!c->closed` to
     * false for everyone's loop condition, regardless of how much room or
     * data there is -- so this is rt_sched_unpark called once per waiter,
     * not the single targeted wake send/recv do. Detached under the lock,
     * walked and unparked after releasing it, same shape as everywhere
     * else here. */
    rt_chan_waiter_t *recv_list = wq_drain(&c->recv_waiters);
    rt_chan_waiter_t *send_list = wq_drain(&c->send_waiters);
    pthread_mutex_unlock(&c->lock);

    rt_scheduler_t *s = rt_global_scheduler();
    while (recv_list != NULL) {
        rt_chan_waiter_t *next = recv_list->next;
        rt_sched_unpark(s, recv_list->id);
        free(recv_list);
        recv_list = next;
    }
    while (send_list != NULL) {
        rt_chan_waiter_t *next = send_list->next;
        rt_sched_unpark(s, send_list->id);
        free(send_list);
        send_list = next;
    }
}

void rt_chan_drop(Chan *c) {
    rt_chan_release((Obj *)c);
}

/* `arg`'s cast through `void *` and back is the one place this file relies
 * on the POSIX guarantee (not quite ISO C, but universal in practice --
 * `dlsym` depends on the same thing) that a function pointer round-trips
 * through `void *` unchanged; greenthread.h's rt_ctx_make already smuggles
 * `entry`/`arg` through raw registers for the identical reason, so this is
 * not a new kind of assumption for this runtime to make. */
static void rt_main_trampoline(void *argp) {
    void (*entry)(void) = (void (*)(void))(uintptr_t)argp;
    HW_ONLY(rt_hw_task_begin("main");)
    entry();
}

void rt_run_program(void (*entry)(void)) {
    mem_return_init();
    rt_scheduler_t *s = rt_global_scheduler();
    rt_sched_spawn(s, rt_main_trampoline, (void *)(uintptr_t)entry);

    /* Wait for `entry` and everything it (transitively) spawns to finish.
     * "spawned count caught up with completed count" is an exact
     * quiescence signal here, not an approximation: the moment the two are
     * equal, EVERY green thread ever spawned by this scheduler has reached
     * RT_GT_DEAD, including green thread 0 running `entry` -- and a dead
     * green thread cannot spawn, so no new spawn can appear after that
     * instant without one already having been counted (whatever spawned it
     * was itself still live, hence not yet counted as completed, hence
     * spawned > completed at that moment). So there is no race between
     * observing equality and some other thread incrementing `spawned`
     * again a moment later: equality is a stable fixed point once reached.
     *
     * This also means a program that deadlocks -- a channel recv with
     * nobody left to send, the same case that hung a `pthread_join` forever
     * under the old OS-thread `spawn` -- hangs here forever too, which is
     * the same observable behaviour as before, not a regression: this loop
     * is the direct replacement for rt_wait_all's blocking joins, and it
     * is deliberately not a busy spin -- a short sleep between checks costs
     * nothing a program running real work would notice, and this is the
     * only place in a compiled program's life that ever polls it. */
    while (rt_sched_completed(s) < rt_sched_spawned(s)) {
        struct timespec ts;
        ts.tv_sec = 0;
        ts.tv_nsec = 1000 * 1000; /* 1ms */
        nanosleep(&ts, NULL);
    }

    rt_sched_shutdown(s);
    /* Stop and join the reactor thread (if `net` ever started one) BEFORE
     * rt_sched_destroy frees anything it could still touch. The reactor
     * thread is not one of the carriers rt_sched_shutdown above already
     * joined -- it is a separate OS thread (runtime/reactor.c) that calls
     * back into THIS scheduler, via rt_sched_unpark, every time epoll_wait
     * reports a ready fd. Without this call, that thread keeps running
     * (rt_reactor_destroy was never invoked anywhere else in this runtime)
     * right through rt_sched_destroy's pthread_mutex_destroy/free calls
     * below: a real event on any still-registered fd -- plausible even this
     * late, since a peer's last FIN/RST can arrive concurrently with this
     * process's own exit -- makes reactor_loop dereference `r->sched` and
     * touch `s->registry.lock`/`s->global`/`s->carriers[...]`, all freed or
     * about to be freed out from under it: a genuine TSan-confirmed
     * data race between the main thread inside rt_sched_destroy and the
     * reactor thread inside rt_sched_unpark (docs/concurrency-decision.md,
     * "Phase 3.5"). Ordered after rt_sched_shutdown (every carrier is
     * already stopped, so nothing else can still be pushing work the
     * reactor's own wakeups would need a live carrier to drain) and before
     * rt_sched_destroy (so the reactor thread has fully exited before any
     * of the memory it reads is freed). */
    rt_global_reactor_destroy_if_created();
    rt_sched_destroy(s);
}

void rt_spawn(void (*entry)(void *), void *arg) {
    rt_sched_spawn(rt_global_scheduler(), entry, arg);
}

/* Flush stdout first so anything already printed is not lost behind the trap
 * message -- the corpus compares both streams. abort() gives a deterministic
 * exit status of 134 under gcc and clang.
 *
 * abort() skips atexit handlers, so a trapping program never prints
 * __rc_live. run.sh therefore does not require the refcount invariant on
 * corpus/traps/ programs. */
/* ---- transitive uniqueness -------------------------------------------- */

/* Checking only the moved object is not enough.
 *
 *     type Holder { str s; }
 *     str shared = concat("ab", "cd");
 *     spawn eat(Holder(shared), n);      // repeated
 *
 * Each Holder really is unique, so a shallow check passes -- and every one
 * of them points at the same Str, whose non-atomic refcount is then
 * incremented and decremented from several threads at once. Measured before
 * this: eight spawns, eight runs, eight failures, split between a refcount
 * going negative, a corrupted malloc arena and a segfault.
 *
 * So the whole graph reachable from the moved value has to be unreachable
 * from anywhere else. The test is exact rather than "every rc is 1": count
 * the references INTO each object from within the graph, treating the
 * mover's own reference to the root as one, and require that count to equal
 * the object's refcount. An object shared twice *inside* the graph is fine
 * -- one thread still owns all of it -- and is what a conservative rc == 1
 * test would wrongly refuse.
 *
 * Immortal objects are skipped and not walked: literals are never freed, and
 * a channel's header reads as immortal because it is the one thing threads
 * are meant to share -- its real count is atomic (rt_chan_new).
 *
 * Cost is proportional to the graph, paid once per value crossing a
 * boundary. A boundary crossing already costs a lock and a condition
 * variable, and a moved value cannot be sent twice. */

typedef struct {
    Obj    **keys;   /* open addressing, NULL is empty */
    int64_t *cnt;    /* references seen into keys[i] */
    RtTyped *seen;   /* the same objects, in the order they were met */
    int64_t  walked; /* how many of them have been walked */
    int64_t  seen_cap;
    int64_t  cap;    /* a power of two */
    int64_t  len;    /* of keys, and of seen */
    /* Collecting for rt_snapshot rather than a thread crossing: skip what
     * is frozen for good and every str as well as immortals. Those may be
     * shared by a const, because nobody can change them; they may NOT be
     * shared by a value crossing threads, because two threads would still
     * race on their counts. What a `const` block froze is NOT skipped: it
     * thaws when the block ends, so a snapshot has to copy it. */
    bool     freezing;
    /* Looking for arenas on the heap alone: what is in one is not walked. */
    bool     shallow;
    /* A channel the value is to go into, and whether it holds that. */
    const Obj *into;
    bool     holds_into;
    Obj     *shared; /* what reach_private found a reference to from outside */
} Reach;

static void reach_add(Reach *r, Obj *o, const TypeInfo *ty);

/* Frozen for good: immortal, or frozen by a snapshot -- not by a `const`
 * block, which sets RC_F_HELD beside RC_F_FROZEN and will clear both (rt.h). */
static inline bool rc_permanent(const Obj *o) {
    return (o->flags & (RC_F_FROZEN | RC_F_HELD)) == RC_F_FROZEN;
}

static void reach_grow(Reach *r) {
    int64_t cap = r->cap == 0 ? 64 : r->cap * 2;
    Obj **keys = calloc((size_t)cap, sizeof(Obj *));
    int64_t *cnt = calloc((size_t)cap, sizeof(int64_t));
    if (keys == NULL || cnt == NULL) rt_trap("out of memory");

    Obj **oldk = r->keys;
    int64_t *oldc = r->cnt;
    int64_t oldcap = r->cap;
    int64_t mask = cap - 1;

    for (int64_t i = 0; i < oldcap; i++) {
        if (oldk[i] == NULL) continue;
        int64_t j = (int64_t)((((uintptr_t)oldk[i]) >> 3) & (uintptr_t)mask);
        while (keys[j] != NULL) j = (j + 1) & mask;
        keys[j] = oldk[i];
        cnt[j] = oldc[i];
    }
    free(oldk);
    free(oldc);
    r->keys = keys;
    r->cnt = cnt;
    r->cap = cap;
}

/* Record one reference into `o`, and queue it for walking the first time. */
static void reach_add(Reach *r, Obj *o, const TypeInfo *ty) {
    if (o == NULL) return;
    if (o == r->into) r->holds_into = true;
    if ((o->flags & RC_F_IMMORTAL) != 0) return;
    /* An arena crosses threads whole: it is one node of the graph, with one
     * count, and its handle stands for it (arena.c, arena_walk). A snapshot
     * looks at the objects instead. */
    if ((o->flags & RC_F_ARENA) != 0 && !r->freezing) {
        RtArena *a = rt_arena_of(o);
        o = a->handle;
        ty = a->ty;
    }
    if (r->freezing && (rc_permanent(o) || ty == &rt_str_type)) return;
    if (r->cap == 0 || (r->len + 1) * 10 >= r->cap * 7) reach_grow(r);

    int64_t mask = r->cap - 1;
    int64_t i = (int64_t)((((uintptr_t)o) >> 3) & (uintptr_t)mask);
    while (r->keys[i] != NULL && r->keys[i] != o) i = (i + 1) & mask;

    if (r->keys[i] == NULL) {
        r->keys[i] = o;
        r->cnt[i] = 1;
        if (r->len == r->seen_cap) {
            int64_t cap = r->seen_cap == 0 ? 64 : r->seen_cap * 2;
            RtTyped *bigger = realloc(r->seen, (size_t)cap * sizeof(RtTyped));
            if (bigger == NULL) rt_trap("out of memory");
            r->seen = bigger;
            r->seen_cap = cap;
        }
        r->seen[r->len++] = (RtTyped){ o, ty };
    } else {
        r->cnt[i]++;
    }
}

/* The references to `o`; to any object of its arena if it is in one. */
static uint64_t ref_count(const Obj *o) {
    return (o->flags & RC_F_ARENA) != 0 ? rt_arena_of(o)->count : o->rc;
}

static void reach_visit(void *ctx, Obj *child, const TypeInfo *ty) {
    reach_add((Reach *)ctx, child, ty);
}

/* Walk everything reachable from `o` (subject to r->freezing and shallow).
 * Each object is walked exactly once, the first time it is seen, so a cycle
 * terminates. */
static void reach_all(Reach *r, Obj *o, const TypeInfo *ty) {
    reach_add(r, o, ty);
    while (r->walked < r->len) {
        RtTyped cur = r->seen[r->walked++];
        if (r->shallow && cur.ty->canon == &rt_arena_type) continue;
        walk_held(cur.o, cur.ty, reach_visit, r);
    }
}

/* Walk everything reachable from `o` (subject to r->freezing) and say
 * whether all of it is private to `o`: no object in it is referenced from
 * outside it. The count of references into each object from within the
 * graph has to equal its refcount. `r` is left filled in, for rt_freeze to
 * mark; the caller frees it. */
static bool reach_private(Reach *r, Obj *o, const TypeInfo *ty) {
    reach_all(r, o, ty);
    for (int64_t i = 0; i < r->cap; i++) {
        if (r->keys[i] == NULL) continue;
        if (ref_count(r->keys[i]) != (uint64_t)r->cnt[i]) {
            r->shared = r->keys[i];
            return false;
        }
    }
    return true;
}

static void reach_free(Reach *r) {
    free(r->keys);
    free(r->cnt);
    free(r->seen);
}

static int by_rank(const void *x, const void *y) {
    int64_t a = rt_arena_of((*(Obj *const *)x))->rank, b = rt_arena_of((*(Obj *const *)y))->rank;
    return (a > b) - (a < b);
}

/* Put every arena that `c` leads to below `a` (arena.c, "pointing out").
 * Where `a` is NULL the holder is `h`, and which arenas hold that is not
 * known: put them below all others. False if the holder is among what `c`
 * leads to. */
static bool arenas_below(RtArena *a, const Obj *h, Obj *c, const TypeInfo *ty) {
    static int64_t bottom;
    bool loop = false, low = a != NULL;
    Reach r = { .shallow = true };
    if (a != NULL) {
        /* Mostly they are below already. */
        reach_all(&r, c, ty);
        for (int64_t i = 0; i < r.len && low; i++) {
            if (r.seen[i].ty->canon == &rt_arena_type) low = rt_arena_of(r.seen[i].o)->rank < a->rank;
        }
        reach_free(&r);
        if (low) return true;
    }
    r = (Reach){ .shallow = false };
    reach_all(&r, c, ty);
    int64_t n = 0;
    for (int64_t i = 0; i < r.len; i++) {
        Obj *o = r.seen[i].o;
        if (r.seen[i].ty->canon != &rt_arena_type) {
            loop |= o == h;
        } else {
            loop |= rt_arena_of(o) == a;
            r.keys[n++] = o; /* n <= i < cap, and the table has done its work */
        }
    }
    if (!loop && n > 0) {
        qsort(r.keys, (size_t)n, sizeof *r.keys, by_rank);
        int64_t rank = __atomic_sub_fetch(&bottom, n, __ATOMIC_RELAXED);
        for (int64_t i = 0; i < n; i++) rt_arena_of(r.keys[i])->rank = rank + i;
    }
    reach_free(&r);
    return !loop;
}

/* `v` goes into `c`, which an arena holds. If `v` leads to that arena, or to
 * `c` in any other way, and nobody receives it, neither would be freed. */
static void chan_refuse_own(const Chan *c, int64_t v, int64_t vt) {
    if (v == 0 || c->elem == NULL) return;
    Reach r = { .into = &c->hdr };
    reach_all(&r, (Obj *)(intptr_t)v, c->elem == &rt_iface_type ? ((const RtVt *)(intptr_t)vt)->ty : c->elem);
    reach_free(&r);
    if (r.holds_into) {
        rt_trap("send: the value holds the channel it is sent into, through an arena: nobody could "
                "free either of them");
    }
}

/* The cold end of rt_check_unique. `piece` says that what is shared is the
 * source of a piece: then the piece may well be the program's only one, and
 * it is what it was cut from that somebody else holds. */
__attribute__((cold)) static _Noreturn void rt_shared_trap(const Obj *shared, bool piece) {
    if ((shared->flags & RC_F_ARENA) != 0) {
        rt_trap("value crossing a thread boundary is in an arena that is still referenced "
                "elsewhere: an arena moves whole; clone() the value, or drop the other "
                "references into the arena first");
    }
    if (piece) {
        rt_trap("value crossing a thread boundary is a piece of something that is still "
                "referenced elsewhere; clone the piece (slice, substr, split and trim refer "
                "to what they cut, clone(piece) is a copy of its own)");
    }
    rt_trap("value crossing a thread boundary is still referenced "
            "elsewhere; clone() it, or drop the other reference first");
}

static bool is_private(const Obj *o) {
    return (o->flags & RC_F_IMMORTAL) != 0 || ref_count(o) == 1;
}

void rt_check_unique(Obj *o, const TypeInfo *ty) {
    if (o == NULL || (o->flags & RC_F_IMMORTAL) != 0) return;

    /* The common case by far: a leaf the mover alone holds. Answer it
     * without allocating anything. The frozen flag is not part of the count
     * (rt.h): a frozen value crosses under the same rule as any other,
     * because its count is still not atomic. */
    const Obj *owner = piece_owner(o, ty);
    bool arena = (o->flags & RC_F_ARENA) != 0 || (owner != NULL && (owner->flags & RC_F_ARENA) != 0);
    if (ty->walk == NULL && !arena) {
        if (o->rc != 1) rt_shared_trap(o, false);
        if (owner != NULL && !is_private(owner)) rt_shared_trap(owner, true);
        return;
    }
    if ((o->flags & RC_F_ARENA) != 0 && rt_arena_of(o)->ending) {
        rt_trap("an object of an arena that is ending cannot cross a thread boundary");
    }

    Reach r = { .freezing = false };
    if (!reach_private(&r, o, ty)) {
        bool piece = false;
        for (int64_t i = 0; i < r.len; i++) {
            if (piece_owner(r.seen[i].o, r.seen[i].ty) == r.shared) piece = true;
        }
        rt_shared_trap(r.shared, piece);
    }
    reach_free(&r);
}

/* A `const` binding takes a frozen snapshot of its value -- the author's
 * rule, docs/const-decision.md.
 *
 * Constness has to belong to the object, not to the name: under reference
 * counting `List<int> b = a;` makes a second name for the same list, and a
 * rule about the name `a` would say nothing about `b`. So the object is
 * marked, and every mutation path checks the mark.
 *
 * Marking a value somebody else still holds would change it under their
 * feet, so the binding decides here, at run time, which of two things to do:
 *
 *   - the value's whole graph is reachable from it alone (the same count the
 *     thread-boundary check makes): freeze it in place, no copy. This is the
 *     literal, the fresh construction, the call result nobody else kept;
 *   - anything in it is held from outside: deep-copy it and freeze the copy.
 *     The original stays exactly as mutable as it was.
 *
 * Objects frozen for good -- by an earlier snapshot, or immortal -- and every
 * str are left out of both the count and the copy: nobody can change them,
 * so sharing them is harmless. An object a `const` block froze is not one of
 * them. It cannot change now, but it will once the block ends, so it is
 * counted, and a graph with one in it is copied rather than frozen in place:
 * freezing it in place would leave the block's object frozen for good after
 * the block, and sharing it would let the block's end thaw a part of the
 * snapshot (docs/const-decision.md, "The third decision"). */

/* `clone` of `x` reaches, through links inside its loop group, a value that
 * owns a resource. The compiler refuses the clone of one that is named. */
__attribute__((cold)) static _Noreturn void refuse_clone(const TypeInfo *ty) {
    char msg[320];
    snprintf(msg, sizeof msg,
             "clone: a value of type `%s` is linked to what is cloned, and it owns a resource (it has "
             "a destructor), which a copy would release a second time",
             ty->resource);
    rt_trap(msg);
}

/* --- copying -------------------------------------------------------------
 *
 * One way to copy a graph, for two uses:
 *
 *   - a `const` snapshot copies everything that is not frozen for good;
 *   - `clone(x)` in a program with arenas copies `x` and, when its type can
 *     lead back to itself, what is linked to it inside its loop group.
 *
 * Whatever is not copied is shared, and retained once more.
 *
 * An object is copied in two steps (rt.h, CopyFn): first the object with its
 * scalars, then the references in it. The second step of every object is
 * taken from a list by one loop, so a chain of any length is fine, and what
 * was copied already is found again, so a diamond stays a diamond and a loop
 * closes onto the copy. */
typedef struct {
    Obj     *old;
    Obj     *copy;
    const TypeInfo *ty;
} Copied;

typedef struct {
    Copied  *made;   /* in the order they were made */
    int64_t  len, room;
    int64_t *slot;   /* open addressing on `old`: an index in made, plus 1 */
    int64_t  cap;    /* a power of two */
    bool     clone;
    /* A clone: the loop group that is copied along, or 0. */
    uint32_t group;
    /* Where the copies go: a clone's all, a snapshot's those of objects that
     * are in an arena. A snapshot makes that arena when it needs it. */
    Obj     *arena;
    bool     own_arena;
} CopyMap;

static int64_t copymap_slot(const CopyMap *m, const Obj *o) {
    int64_t mask = m->cap - 1;
    int64_t i = (int64_t)((((uintptr_t)o) >> 3) & (uintptr_t)mask);
    while (m->slot[i] != 0 && m->made[m->slot[i] - 1].old != o) i = (i + 1) & mask;
    return i;
}

static void copymap_add(CopyMap *m, Obj *old, Obj *copy, const TypeInfo *ty) {
    if (m->len == m->room) {
        int64_t room = m->room == 0 ? 32 : m->room * 2;
        Copied *bigger = realloc(m->made, (size_t)room * sizeof *bigger);
        if (bigger == NULL) rt_trap("out of memory");
        m->made = bigger;
        m->room = room;
    }
    m->made[m->len++] = (Copied){ old, copy, ty };
    if (m->len * 10 >= m->cap * 7) {
        free(m->slot);
        m->cap = m->cap == 0 ? 64 : m->cap * 2;
        m->slot = calloc((size_t)m->cap, sizeof *m->slot);
        if (m->slot == NULL) rt_trap("out of memory");
        for (int64_t i = 0; i < m->len; i++) m->slot[copymap_slot(m, m->made[i].old)] = i + 1;
    } else {
        m->slot[copymap_slot(m, old)] = m->len;
    }
}

/* Where the copy of `o` goes. */
static RtPlace copy_place(CopyMap *m, const Obj *o, const TypeInfo *ty) {
    if (m->clone) return (RtPlace){ m->arena, m->group != 0 && ty != &rt_str_type ? m->group : ty->group };
    if ((o->flags & RC_F_ARENA) == 0) return RT_HEAP;
    if (m->arena == NULL) {
        RtArena *a = rt_arena_of(o);
        m->arena = rt_arena_new(a->handle->rc & RC_ARENA_GROUP, a->ty);
        m->own_arena = true;
    }
    return (RtPlace){ m->arena, o->rc & RC_ARENA_GROUP };
}

Obj *rt_copy_alloc(void *ctx, Obj *o, size_t size, const TypeInfo *ty) {
    return alloc_in(copy_place(ctx, o, ty), size, ty);
}

static void refuse_resource(const TypeInfo *ty);

/* The first step. An array's and a list's slots are zero until the second,
 * and a map is empty: nothing of the program runs in between. */
static Obj *copy_obj(CopyMap *m, Obj *o, const TypeInfo *ty) {
    Obj *n;
    if (ty->canon == &rt_arr_val_type || ty->canon == &rt_arr_ref_type) {
        const Arr *a = (const Arr *)o;
        n = rt_array_blank_in(copy_place(m, o, ty), a->len, a->elem);
    } else if (ty->canon == &rt_lst_val_type || ty->canon == &rt_lst_ref_type) {
        n = rt_list_new_in(copy_place(m, o, ty), ((const Lst *)o)->elem);
    } else if (ty == &rt_bytes_type) {
        n = bytes_in(copy_place(m, o, ty), rt_bytes_ptr(o), ((const Bytes *)o)->len);
    } else if (ty == &rt_str_type) {
        n = str_copy(copy_place(m, o, ty), o);
    } else if (ty->canon == &rt_map_type || ty->canon == &rt_insmap_type) {
        const Map *src = (const Map *)o;
        n = map_new(copy_place(m, o, ty), ty->canon, src->key, src->key_ty, src->val_ty);
    } else if (ty->canon == &rt_flat_type) {
        const Flat *l = (const Flat *)o;
        if (l->elem->resource != NULL) {
            if (m->clone) refuse_clone(l->elem);
            refuse_resource(l->elem);
        }
        RtPlace at = copy_place(m, o, ty);
        n = l->fixed ? rt_flat_array_in(at, l->len, l->elem, l->size) : rt_flat_new_in(at, l->elem, l->size);
    } else if (ty->copy != NULL) {
        n = ty->copy(o, m, NULL);
    } else {
        rt_trap("internal: a value of this type cannot be copied");
    }
    copymap_add(m, o, n, ty);
    return n;
}

/* A child's copy, or the child, with a reference for the field or slot that
 * will hold it. */
Obj *rt_copy_child(void *ctx, Obj *c, const TypeInfo *ty) {
    CopyMap *m = ctx;
    if (c == NULL) return NULL;
    /* A text in another arena would keep all of that one, and a clone is there
     * to be kept without it. */
    bool text = m->clone && m->group != 0 && ty == &rt_str_type && (c->flags & RC_F_ARENA) != 0
                && rt_arena_of(c) != rt_arena_of(m->arena);
    /* A channel reads as permanent: its one header flag is immortal. */
    bool shared = text       ? false
                  : m->clone ? m->group == 0 || !in_group(c, ty, m->group)
                           : rc_permanent(c) || ty == &rt_str_type;
    if (shared || ty == &rt_chan_type) {
        elem_inc((int64_t)(intptr_t)c, 0, ty);
        return c;
    }
    if (ty->canon == &rt_arena_type) {
        if (!m->clone) refuse_resource(ty);
        /* A clone's own arena takes the place of the one it was made in. */
        rc_inc(m->arena);
        return m->arena;
    }
    int64_t i = m->slot[copymap_slot(m, c)];
    if (i != 0) {
        rc_inc(m->made[i - 1].copy);
        return m->made[i - 1].copy;
    }
    if (m->clone && ty->resource != NULL) refuse_clone(ty);
    return copy_obj(m, c, ty);
}

/* A collection's slot, whose interface value has its table in `vt`. */
static int64_t copy_slot(CopyMap *m, int64_t slot, int64_t vt, const TypeInfo *elem) {
    if (slot == 0) return 0;
    if (elem == &rt_iface_type) elem = ((const RtVt *)(intptr_t)vt)->ty;
    return (int64_t)(intptr_t)rt_copy_child(m, (Obj *)(intptr_t)slot, elem);
}

static void copy_slots(CopyMap *m, Obj *n, const TypeInfo *nty, int64_t *dst, const int64_t *src,
                       int64_t len, const TypeInfo *elem) {
    if (elem == NULL) {
        if (len > 0) memcpy(dst, src, (size_t)len * sizeof(int64_t));
        return;
    }
    int64_t w = elem_slots(elem);
    for (int64_t i = 0; i < len; i++) {
        const int64_t *from = src + i * w;
        if (w == 2) dst[i * w + 1] = from[1];
        dst[i * w] = copy_slot(m, from[0], from[w - 1], elem);
    }
    hold_slots(n, nty, dst, len, elem);
}

/* The second step. */
static void copy_fill(CopyMap *m, Copied c) {
    const TypeInfo *ty = c.ty;
    Obj *n = c.copy;
    if (ty->canon == &rt_arr_val_type || ty->canon == &rt_arr_ref_type) {
        const Arr *a = (const Arr *)c.old;
        copy_slots(m, n, ty, ((Arr *)n)->data, a->data, a->len, a->elem);
    } else if (ty->canon == &rt_lst_val_type || ty->canon == &rt_lst_ref_type) {
        const Lst *src = (const Lst *)c.old;
        Lst *l = (Lst *)n;
        if (src->len > 0) {
            l->data = buf_new(n, slot_bytes(0, src->len, elem_slots(src->elem)));
            l->cap = src->len;
            copy_slots(m, n, ty, l->data, slots(c.old), src->len, src->elem);
            l->len = src->len;
        }
    } else if (ty->canon == &rt_flat_type) {
        const Flat *old = (const Flat *)c.old;
        flat_copy_items((Flat *)n, old, 0, old->len, m);
        return;
    } else if (ty->canon == &rt_map_type || ty->canon == &rt_insmap_type) {
        const Map *src = (const Map *)c.old;
        Map *t = (Map *)n;
        /* The table is copied SLOT FOR SLOT, not rehashed, so every key
         * copy has to land where the original sat. For a user-typed key
         * that is the "equal keys hash equally" contract doing its work: the
         * copy is field-for-field equal to the original, so its `hash`
         * answers the same and a later probe finds it here. A `hash` built
         * on anything but the key's value -- an address, a counter -- breaks
         * that contract and would lose its entries here first. */
        if (src->cap > 0) {
            size_t bytes = map_bytes(ty->canon == &rt_insmap_type, src->cap);
            size_t table = (size_t)src->cap * sizeof(MapSlot);
            t->slots = map_table(t, bytes);
            /* An OrderedMap's index: positions and hashes, equal in the copy. */
            memcpy((char *)t->slots + table, (const char *)src->slots + table, bytes - table);
            t->cap = src->cap;
            t->used = src->used;
            for (int64_t i = 0; i < src->cap; i++) {
                MapSlot s = src->slots[i];
                if (s.state == SLOT_FULL) {
                    if (src->key_ty != NULL) s.k = copy_slot(m, s.k, 0, src->key_ty);
                    if (src->val_ty != NULL) s.v = copy_slot(m, s.v, s.vt, src->val_ty);
                    hold_slot(n, ty, s.k, 0, src->key_ty);
                    hold_slot(n, ty, s.v, s.vt, src->val_ty);
                }
                t->slots[i] = s;
            }
            t->len = src->len;
        }
    } else {
        if (ty->copy != NULL) ty->copy(c.old, m, n);
        return;
    }
    HW_ONLY(if (ty->walk != NULL && hw_tracing()) hw_fresh_collection(n);)
}

/* `o` and everything that is copied with it. */
static Obj *copy_graph(CopyMap *m, Obj *o, const TypeInfo *ty) {
    Obj *n = copy_obj(m, o, ty);
    for (int64_t i = 0; i < m->len; i++) copy_fill(m, m->made[i]);
    return n;
}

static void copymap_free(CopyMap *m) {
    free(m->made);
    free(m->slot);
    /* The copies hold the arena now. */
    if (m->own_arena) rc_dec(m->arena, rt_arena_of(m->arena)->ty);
}

Obj *rt_clone_in(RtPlace at, Obj *o, const TypeInfo *ty) {
    if (o == NULL) return NULL;
    CopyMap m = { .clone = true, .arena = at.arena };
    /* An item is where its list is. */
    const Obj *in = rt_flat_is_item(o) ? rt_flat_holder(o) : o;
    if (at.arena != NULL) {
        /* What is behind an interface knows its group better than the
         * interface does. */
        m.group = ty->group != 0 ? ty->group : at.group;
    } else if (ty->group != 0 && (in->flags & RC_F_ARENA) != 0) {
        RtArena *a = rt_arena_of(in);
        m.group = ty->group;
        m.arena = rt_arena_new(a->handle->rc & RC_ARENA_GROUP, a->ty);
        m.own_arena = true;
    }
    Obj *n = copy_graph(&m, o, ty);
    copymap_free(&m);
    return n;
}

Obj *rt_clone(Obj *o, const TypeInfo *ty) {
    return rt_clone_in(RT_HEAP, o, ty);
}

/* `slice` of an Array of structs: each item is copied as `clone` copies it. */
Obj *rt_flat_slice(Obj *o, int64_t from, int64_t to) {
    const Flat *l = (const Flat *)o;
    if (from < 0 || to < from || to > l->len) rt_trap("slice range out of bounds");
    if (l->elem->resource != NULL) refuse_clone(l->elem);
    CopyMap m = { .clone = true };
    Flat *n = (Flat *)rt_flat_array(to - from, l->elem, l->size);
    flat_copy_items(n, l, from, to - from, &m);
    for (int64_t i = 0; i < m.len; i++) copy_fill(&m, m.made[i]);
    copymap_free(&m);
    return (Obj *)n;
}

/* A value that owns a resource -- its type declares a destructor -- can be
 * neither frozen nor copied (docs/destructors-decision.md):
 *
 *   - a copy would own the same resource, and whichever of the two died
 *     first would release it under the other: a File's copy closes the
 *     descriptor, and the original's later writes land in whatever file
 *     reuses the number;
 *   - a frozen one would be half usable, in a way that depends on how its
 *     type happens to be written (a File that stores its read position in a
 *     field could be written but not read or closed), and its destructor
 *     would be the one change a constant allows.
 *
 * So a const may not hold one at all, shared or fresh. The compiler refuses
 * every binding whose static type can hold one; this is the backstop for a
 * value it cannot see into -- an interface, or a collection of them. It
 * runs over the whole unfrozen graph BEFORE anything is frozen or copied,
 * so a refused binding changes nothing (it traps anyway). Frozen objects
 * are skipped by the walk and need no check: nothing frozen owns a
 * resource, by this very rule. */
static void refuse_resource(const TypeInfo *ty) {
    if (ty->resource == NULL) return;
    char msg[320];
    snprintf(msg, sizeof msg,
             "a const cannot hold a value of type `%s`: it owns a resource (it has a "
             "destructor), which a constant can neither freeze nor copy; bind it without `const`",
             ty->resource);
    rt_trap(msg);
}

/* For good; the items of a FlatList say so themselves. */
static void freeze(Obj *o, const TypeInfo *ty) {
    o->flags |= RC_F_FROZEN;
    if (ty->canon != &rt_flat_type) return;
    const Flat *l = (const Flat *)o;
    for (int64_t i = 0; i < l->len; i++) flat_item(l, i)->flags |= RC_F_FROZEN;
}

/* A frozen copy of `o`, whose reference is the caller's. */
static Obj *snapshot_copy(CopyMap *m, Obj *o, const TypeInfo *ty) {
    Obj *snap = copy_graph(m, o, ty);
    for (int64_t i = 0; i < m->len; i++) {
        refuse_resource(m->made[i].ty);
        freeze(m->made[i].copy, m->made[i].ty);
    }
    copymap_free(m);
    rc_dec(o, ty);
    return snap;
}

Obj *rt_snapshot(Obj *o, const TypeInfo *ty) {
    if (o == NULL || rc_permanent(o) || ty == &rt_str_type) return o;
    CopyMap m = { .clone = false };
    if (!holds_any(o, ty)) {
        refuse_resource(ty);
        /* A leaf a block froze takes the copy below. */
        if (o->rc == 1 && (o->flags & RC_F_LOCKED) == 0) {
            o->flags |= RC_F_FROZEN;
            return o;
        }
    } else {
        Reach r = { .freezing = true };
        bool private = reach_private(&r, o, ty);
        for (int64_t i = 0; i < r.len; i++) {
            refuse_resource(r.seen[i].ty);
            if (r.seen[i].ty->canon == &rt_flat_type) {
                const Flat *l = (const Flat *)r.seen[i].o;
                refuse_resource(l->elem);
                for (int64_t k = 0; k < l->len; k++) {
                    if ((flat_item(l, k)->flags & RC_F_HELD) != 0) private = false;
                }
            }
            /* Something a `const` block froze: copy, see above. It is
             * reachable from the block's own name, so the counts would
             * nearly always say "shared" anyway; this makes it always. */
            if ((r.seen[i].o->flags & RC_F_HELD) != 0) private = false;
            /* Nobody counts the links to an object in an arena, so nobody
             * can say that there is no other. */
            if ((r.seen[i].o->flags & RC_F_ARENA) != 0) private = false;
        }
        if (private) {
            for (int64_t i = 0; i < r.len; i++) freeze(r.seen[i].o, r.seen[i].ty);
        }
        reach_free(&r);
        if (private) return o;
    }
    /* Shared: copy, then freeze exactly the objects the copy made -- they
     * are the map's values, and nothing outside holds any of them yet. */
    return snapshot_copy(&m, o, ty);
}

Obj *rt_snapshot_in(RtPlace at, Obj *o, const TypeInfo *ty) {
    CopyMap m = { .clone = false, .arena = at.arena };
    return snapshot_copy(&m, o, ty);
}

/* One trap for every flag that forbids a change (rt.h, RC_F_LOCKED). */
_Noreturn void rt_frozen_trap(unsigned flags) {
    /* Frozen for a while, by a `const` block or by a lock the compiler put
     * around a call (src/middle/views.rs), which `m31c -emit-c --verbose`
     * lists with their lines. */
    if ((flags & RC_F_HELD) != 0) {
        rt_trap("cannot change an object while it is read through a `const` view; "
                "clone() it for a copy that can be changed");
    }
    if ((flags & RC_F_FROZEN) != 0) {
        rt_trap("cannot modify a constant; clone() it for a copy that can be changed");
    }
    if ((flags & RC_F_SORTING) != 0) {
        rt_trap("the list changed while it was being sorted: `cmp` may read the "
                "list being sorted, but not change it");
    }
    if ((flags & RC_F_BUSY) == 0) {
        rt_trap("cannot change a piece (of slice, substr, trim or split): it only refers to what "
                "it was cut from; clone() it for a copy that can be changed");
    }
    rt_trap("the map changed while it was being searched: `hash` and `eq` may "
            "read the map being searched, but not change it");
}

_Noreturn void rt_trap(const char *msg) {
    /* Before anything is printed: a trap message written to a terminal still
     * in raw mode comes out as a staircase, with no carriage return between
     * the lines. Putting the settings back first is also the only chance
     * there is -- abort() runs no atexit handler and no destructor. */
    rt_term_restore();
    rt_out_flush();
    /* One write, assembled here, so the message cannot be split by another
     * thread's output; every trap message is a short literal, and one too
     * long for the buffer is cut rather than lost. */
    char buf[512];
    size_t n = strlen(msg), at = 6;
    memcpy(buf, "trap: ", 6);
    if (n > sizeof buf - at - 1) n = sizeof buf - at - 1;
    memcpy(buf + at, msg, n);
    at += n;
    buf[at++] = '\n';
    write_all(2, buf, at);
    rt_stack_show_in_core();
    abort();
}

/* ---- the stack check (rt.h) --------------------------------------------- */

/* 0, and so no check at all, on every OS thread that runs no green thread;
 * rt_fiber_switch (runtime/greenthread.h) sets it. */
_Thread_local uintptr_t rt_stack_limit = 0;

#if !RT_STACK_CHECK_INLINE
/* A call from every place that checks, so that none keeps the address of the
 * limit (rt.h). Its own frame only makes the answer stricter. */
__attribute__((noinline)) bool rt_stack_below(size_t size) {
    char local;
    return (uintptr_t)&local - size < rt_stack_limit;
}
#endif

#ifdef RT_COUNT_OPS
void rt_count_stack_check(void) {
    RT_COUNT(stack_check);
}
#endif

_Noreturn void rt_stack_probe_slow(void) {
    rt_trap("stack overflow");
}

/* ---- blocking FFI, Phase 3 ----------------------------------------------
 *
 * See rt.h for the full contract. NULL (the default on every OS thread that
 * never calls rt_blocking_register -- i.e. every program that does not use
 * runtime/scheduler.c) makes both functions below a null check and nothing
 * else, same discipline as rt_stack_limit defaulting to 0 above. */
_Thread_local rt_blocking_rec_t *rt_blocking_rec = NULL;

void rt_blocking_register(rt_blocking_rec_t *rec) {
    rt_blocking_rec = rec;
}

/* CLOCK_MONOTONIC, never CLOCK_REALTIME: wall-clock time can jump (NTP, a
 * manual clock change), which would make "how long has this carrier been
 * blocking" briefly wrong in either direction -- including, worst case,
 * appearing to leap backwards and never crossing the monitor's timeout at
 * all. Monotonic cannot do either. */
static uint64_t rt_monotonic_ns(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}

void rt_enter_blocking(void) {
    if (rt_blocking_rec == NULL) return;
    /* Release: the monitor thread's read of this value (acquire) must see
     * every write this carrier made before entering the blocking call --
     * not load-bearing for correctness today (the monitor only reads the
     * timestamp), but cheap to get right now rather than leave a relaxed
     * atomic here for the next reader to have to re-derive why it is safe. */
    atomic_store_explicit(&rt_blocking_rec->blocking_since_ns, rt_monotonic_ns(),
                           memory_order_release);
}

void rt_exit_blocking(void) {
    if (rt_blocking_rec == NULL) return;
    atomic_store_explicit(&rt_blocking_rec->blocking_since_ns, 0,
                           memory_order_release);
}

/* ---- io primitives: lib/io.m31, lib/fs.m31 ----------------------------- */
/* Each is ONE sys-layer call with the layer's convention passed straight
 * through: a non-negative value, or -errno in Linux numbering. Nothing here
 * loops, buffers, retries on EINTR, splits lines or decides what an errno
 * means -- that is all language source in lib/io.m31 and lib/fs.m31. What
 * is left in C is only what C must do because the language cannot see it:
 *
 *   - a path becomes a C string (cstr, below). One that holds a NUL would be
 *     silently truncated there and name a different file, so it is refused as
 *     EINVAL instead. So is the empty path, which names no file anybody
 *     meant.
 *   - a buffer range is checked. A primitive that writes into a caller's
 *     `bytes` (docs/stdlib-seam.md §2, amended) does so only inside
 *     [off, off + n), and that range is checked against the buffer's size
 *     HERE, never trusted from the caller: the kernel would happily write
 *     past the end of the allocation. A range outside it is a bug in the
 *     library, so it traps. The size of a `bytes` never changes here. */

/* A str as a C string, for the length of one call. Bytes of its own end in
 * a NUL, and go as they are. A piece ends where the source goes on, so it is
 * copied, unless a NUL happens to follow it, as at the source's end. */
typedef struct {
    const char *s;
    char       *copy;
} CStr;

static CStr cstr(Obj *text) {
    const Str *t = (const Str *)text;
    if (t->data[t->len] == '\0') return (CStr){ t->data, NULL };
    char *copy = malloc((size_t)t->len + 1);
    if (copy == NULL) rt_trap("out of memory");
    memcpy(copy, t->data, (size_t)t->len);
    copy[t->len] = '\0';
    return (CStr){ copy, copy };
}

/* `call`, which uses `c`, and then the copy is done with. */
static inline int64_t cstr_end(CStr c, int64_t result) {
    free(c.copy);
    return result;
}

static bool path_ok(Obj *path) {
    Str *p = (Str *)path;
    return p->len > 0 && memchr(p->data, '\0', (size_t)p->len) == NULL;
}

static void range_ok(int64_t size, int64_t off, int64_t n, const char *who) {
    if (off < 0 || n < 0 || off > size || n > size - off) rt_trap(who);
}

int64_t rt_open(Obj *path, int64_t flags, int64_t mode) {
    if (!path_ok(path)) return -SYS_EINVAL;
    CStr p = cstr(path);
    return cstr_end(p, sys_open(p.s, flags, mode));
}

int64_t rt_read(int64_t fd, Obj *buf, int64_t off, int64_t n) {
    rt_check_mutable(buf);
    Bytes *b = (Bytes *)buf;
    range_ok(b->len, off, n, "__read: range outside the buffer");
    return sys_read(fd, b->data + off, n);
}

/* A landing spot for a read that is about to be copied out to its exact
 * size (rt_read_chunk below), kept per-carrier rather than per-connection.
 * Green threads are cooperative and only one runs per carrier at a time,
 * and nothing between the sys_read below and the memcpy that follows it
 * calls into compiled m31 code -- so none of it can cross rt_stack_check,
 * the only preemption point this runtime has (docs/concurrency-decision.md,
 * "Stacks: fixed, but not limited") -- so sharing this one buffer across
 * every connection a carrier ever serves, instead of giving each connection
 * its own CHUNK-sized buffer for its whole lifetime, is safe. */
static _Thread_local uint8_t *rt_read_scratch = NULL;
static _Thread_local int64_t rt_read_scratch_cap = 0;

/* Read up to `max_n` bytes from `fd` into the per-carrier scratch buffer,
 * then hand back only the part that was real: `out` (a caller-provided,
 * normally empty, `bytes`) ends up holding exactly the bytes read, never
 * padded to `max_n`. `out` is untouched on EAGAIN/EINTR/error (r <= 0). */
int64_t rt_read_chunk(int64_t fd, int64_t max_n, Obj *out) {
    if (max_n > rt_read_scratch_cap) {
        uint8_t *scratch = realloc(rt_read_scratch, (size_t)max_n);
        if (scratch == NULL) rt_trap("out of memory");
        rt_read_scratch = scratch;
        rt_read_scratch_cap = max_n;
    }
    int64_t r = sys_read(fd, rt_read_scratch, max_n);
    if (r <= 0) return r;
    rt_check_mutable(out);
    Bytes *b = (Bytes *)out;
    pieces_allow(&b->pieces, r);
    bytes_reserve(b, r);
    memcpy(b->data, rt_read_scratch, (size_t)r);
    b->len = r;
    return r;
}

int64_t rt_write(int64_t fd, Obj *buf, int64_t off, int64_t n) {
    Bytes *b = (Bytes *)buf;
    range_ok(b->len, off, n, "__write: range outside the buffer");
    return sys_write(fd, rt_bytes_ptr(buf) + off, n);
}

/* The same as rt_write from an immutable str, so writing text never copies
 * it into a `bytes` first. */
int64_t rt_write_str(int64_t fd, Obj *s, int64_t off, int64_t n) {
    Str *p = (Str *)s;
    range_ok(p->len, off, n, "__write_str: range outside the string");
    return sys_write(fd, p->data + off, n);
}

int64_t rt_close(int64_t fd) {
    return sys_close(fd);
}

int64_t rt_seek(int64_t fd, int64_t off, int64_t whence) {
    return sys_lseek(fd, off, whence);
}

int64_t rt_fsync(int64_t fd) {
    return sys_fsync(fd);
}

/* A prim cannot return a struct, so SysStat's three fields are pushed in
 * order -- size, mode, mtime_ns -- and the library builds its own type. */
static void push_stat(Obj *out, const SysStat *st) {
    rt_list_push(out, st->size);
    rt_list_push(out, st->mode);
    rt_list_push(out, st->mtime_ns);
}

int64_t rt_fstat(int64_t fd, Obj *out) {
    SysStat st;
    int64_t r = sys_fstat(fd, &st);
    if (r == 0) push_stat(out, &st);
    return r;
}

int64_t rt_stat(Obj *path, bool follow, Obj *out) {
    if (!path_ok(path)) return -SYS_EINVAL;
    SysStat st;
    CStr p = cstr(path);
    int64_t r = cstr_end(p, sys_stat(p.s, follow ? 1 : 0, &st));
    if (r == 0) push_stat(out, &st);
    return r;
}

int64_t rt_mkdir(Obj *path, int64_t mode) {
    if (!path_ok(path)) return -SYS_EINVAL;
    CStr p = cstr(path);
    return cstr_end(p, sys_mkdir(p.s, mode));
}

int64_t rt_unlink(Obj *path) {
    if (!path_ok(path)) return -SYS_EINVAL;
    CStr p = cstr(path);
    return cstr_end(p, sys_unlink(p.s));
}

int64_t rt_rmdir(Obj *path) {
    if (!path_ok(path)) return -SYS_EINVAL;
    CStr p = cstr(path);
    return cstr_end(p, sys_rmdir(p.s));
}

int64_t rt_rename(Obj *from, Obj *to) {
    if (!path_ok(from) || !path_ok(to)) return -SYS_EINVAL;
    CStr f = cstr(from);
    CStr t = cstr(to);
    return cstr_end(t, cstr_end(f, sys_rename(f.s, t.s)));
}

/* The target is stored as written, not resolved, so it is any str without
 * a NUL -- empty included, which the kernel then refuses itself. */
int64_t rt_symlink(Obj *target, Obj *path) {
    Str *t = (Str *)target;
    if (memchr(t->data, '\0', (size_t)t->len) != NULL || !path_ok(path)) return -SYS_EINVAL;
    CStr from = cstr(target);
    CStr to = cstr(path);
    return cstr_end(to, cstr_end(from, sys_symlink(from.s, to.s)));
}

/* Fills the whole of `buf` at most; the library grows it and asks again
 * when the answer is larger than its size (sys.h, sys_listdir). */
int64_t rt_listdir(Obj *path, Obj *buf) {
    rt_check_mutable(buf);
    if (!path_ok(path)) return -SYS_EINVAL;
    Bytes *b = (Bytes *)buf;
    CStr p = cstr(path);
    return cstr_end(p, sys_listdir(p.s, (char *)b->data, b->len));
}


/* Writes the link's target into `buf`, at most its size; the bytes written,
 * or -errno (sys.h, sys_readlink). A result equal to the size may be cut. */
int64_t rt_readlink(Obj *path, Obj *buf) {
    rt_check_mutable(buf);
    if (!path_ok(path)) return -SYS_EINVAL;
    Bytes *b = (Bytes *)buf;
    CStr p = cstr(path);
    return cstr_end(p, sys_readlink(p.s, (char *)b->data, b->len));
}

/* Writes the current directory's absolute path into `buf` (whose whole size
 * the layer may use, and which it NUL-terminates inside that size); the
 * length, or -errno: -SYS_ERANGE when `buf` is too small, and the caller asks
 * again with a larger one (sys.h, sys_getcwd). The buffer must be mutable;
 * its size is passed as the layer's capacity, so nothing is written outside it
 * and its size never changes. */
int64_t rt_getcwd(Obj *buf) {
    rt_check_mutable(buf);
    Bytes *b = (Bytes *)buf;
    return sys_getcwd((char *)b->data, b->len);
}

/* ---- process primitives: lib/os.m31, lib/date.m31, lib/random.m31 ------ */
/* Each is one OS fact, handed back as a scalar or pushed onto the caller's
 * list. None of them decides anything: whether argv[0] is included, what an
 * unset variable means, how a clock reading becomes a date, how octets
 * become a die roll -- all of that is in the library, in source. */

static int    rt_argc_saved = 0;
static char **rt_argv_saved = NULL;

void rt_args_init(int argc, char **argv) {
    rt_argc_saved = argc;
    rt_argv_saved = argv;
}

/* Octets, not text: on Unix an argument is any run of non-NUL bytes, and a
 * str must be valid UTF-8. Pushing a str here would be the one way into the
 * type that nothing checked, so the library decodes with utf8() and decides
 * what a non-UTF-8 argument means (lib/os.m31). */
void rt_args(Obj *out) {
    for (int i = 0; i < rt_argc_saved; i++) {
        const char *a = rt_argv_saved[i];
        rt_list_push(out, (int64_t)(intptr_t)bytes_of((const uint8_t *)a, (int64_t)strlen(a)));
    }
}

/* A name holding a NUL or an `=` cannot be a variable, and the C library
 * would look up a different one -- so it is simply not set. */
int64_t rt_env(Obj *name, Obj *out) {
    Str *n = (Str *)name;
    if (n->len == 0 || memchr(n->data, '\0', (size_t)n->len) != NULL ||
        memchr(n->data, '=', (size_t)n->len) != NULL) {
        return 0;
    }
    CStr c = cstr(name);
    const char *v = getenv(c.s);
    free(c.copy);
    if (v == NULL) return 0;
    /* Octets, for the reason rt_args gives: the value need not be UTF-8. */
    rt_list_push(out, (int64_t)(intptr_t)bytes_of((const uint8_t *)v, (int64_t)strlen(v)));
    return 1;
}

/* Every variable, as alternating name and value octets. `environ` is the
 * only way to enumerate them: getenv answers one name and the C standard
 * offers nothing else. An entry with no `=` is not a variable and is
 * skipped, as is one with an empty name, which matches what rt_env refuses
 * to look up. */
extern char **environ;

void rt_env_map(Obj *out) {
    for (char **e = environ; e != NULL && *e != NULL; e++) {
        const char *eq = strchr(*e, '=');
        if (eq == NULL || eq == *e) continue;
        int64_t nlen = (int64_t)(eq - *e);
        rt_list_push(out, (int64_t)(intptr_t)bytes_of((const uint8_t *)*e, nlen));
        rt_list_push(
            out, (int64_t)(intptr_t)bytes_of((const uint8_t *)(eq + 1), (int64_t)strlen(eq + 1)));
    }
}

/* exit(), not _exit(): stdio is flushed and atexit handlers run, which is
 * how the -DRC_DEBUG report still appears. The range check (0..255) is in
 * lib/os.m31, where the library can say what was wrong. */
_Noreturn void rt_exit(int64_t code) {
    rt_out_flush();
    exit((int)code);
}

/* Starts `argv` as a child process (lib/os.m31's os.run) -- not to be
 * confused with `spawn`, a green thread inside this process (rt_spawn,
 * above); sys.h's "process launch" section says why the two stay apart by
 * name.
 *
 * `argv` is built into a malloc'd, NUL-terminated char* array here rather
 * than read element by element inside the layer, for the reason rt_poll's
 * comment gives for its SysPollFd array: the layer itself may not allocate,
 * and a fixed bound would put a ceiling on how long a command line a
 * program may launch. Every element must already be a NUL-free run of
 * bytes (rt_cstr_array copies the ones no NUL follows), and threading a truncated
 * argument through to execve would run a different command than the one
 * asked for, so that is refused rather than silently cut short, the same
 * choice path_ok makes for a path.
 *
 * `environ` is read HERE, not in the layer: sys.h's comment on
 * sys_proc_start explains why the raw backend cannot reach for it itself
 * (runtime/tests/sys_test.c's freestanding link would fail), so "the child
 * inherits this process's environment" is this wrapper's decision, made by
 * passing the same `environ` os.env_map already reads (above) straight
 * through.
 *
 * `rt_out_flush()` first, for the reason rt_trap and rt_exit already call it
 * before touching a descriptor directly: `print`'s buffer is this process's
 * own memory, not yet written to fd 1, and a child that inherits fd 1
 * writes to it directly and immediately once it execs. Skipping this made
 * a child's output appear BEFORE everything this program had already
 * printed but not yet flushed -- every line out of order -- which is
 * exactly the bug docs/sys-layer.md §8 added `__out_flush` to prevent for
 * `io`, one descriptor earlier. */
static char **rt_cstr_array(Obj *list, int64_t *bad);

int64_t rt_proc_start(Obj *argv_list) {
    rt_out_flush();
    if (seq_len(argv_list) <= 0) return -SYS_EINVAL;
    int64_t bad = 0;
    char **argv = rt_cstr_array(argv_list, &bad);
    if (argv == NULL) return bad;
    int64_t r = sys_proc_start(argv, environ);
    free(argv);
    return r;
}

/* A start with the child's stdio and working directory chosen, and an
 * environment that is not this process's (lib/proc.m31). The same
 * conversions as rt_proc_start, and the same flush for the same reason.
 *
 * `env` is a List<str> of "NAME=value" entries used INSTEAD of `environ`
 * when `has_env` is nonzero (an empty list is then an empty environment);
 * building those entries -- merging, replacing, refusing a name with '=' --
 * is language source. `cwd` is "" for "inherit". A descriptor is -1 for
 * "inherit", else one of this process's own, which the child gets as its
 * 0, 1 or 2 (sys.h). */
static char **rt_cstr_array(Obj *list, int64_t *bad) {
    int64_t n = seq_len(list);
    const int64_t *elems = slots(list);
    /* One block: the pointers, then a copy of every string that needs one
     * (cstr, above). */
    size_t text = 0;
    for (int64_t i = 0; i < n; i++) {
        const Str *s = (const Str *)(intptr_t)elems[i];
        if (s->data[s->len] != '\0') text += (size_t)s->len + 1;
    }
    char **a = malloc((size_t)(n + 1) * sizeof *a + text);
    if (a == NULL) {
        *bad = -SYS_ENOMEM;
        return NULL;
    }
    char *at = (char *)(a + n + 1);
    for (int64_t i = 0; i < n; i++) {
        Str *s = (Str *)(intptr_t)elems[i];
        if (memchr(s->data, '\0', (size_t)s->len) != NULL) {
            free(a);
            *bad = -SYS_EINVAL;
            return NULL;
        }
        if (s->data[s->len] == '\0') {
            a[i] = (char *)s->data;
        } else {
            a[i] = at;
            memcpy(at, s->data, (size_t)s->len);
            at[s->len] = '\0';
            at += s->len + 1;
        }
    }
    a[n] = NULL;
    return a;
}

static int64_t rt_start_common(Obj *argv_list, Obj *env_list, int64_t has_env, Obj *cwd,
                               int64_t stdin_fd, int64_t stdout_fd, int64_t stderr_fd,
                               Obj *tty) {
    rt_out_flush();
    if (seq_len(argv_list) <= 0) return -SYS_EINVAL;
    int64_t bad = 0;
    char **argv = rt_cstr_array(argv_list, &bad);
    if (argv == NULL) return bad;
    char **envp = environ;
    char **owned_env = NULL;
    if (has_env) {
        owned_env = rt_cstr_array(env_list, &bad);
        if (owned_env == NULL) {
            free(argv);
            return bad;
        }
        envp = owned_env;
    }
    Str *c = (Str *)cwd;
    const char *dir = NULL;
    int64_t r;
    if (c->len > 0 && memchr(c->data, '\0', (size_t)c->len) != NULL) {
        r = -SYS_EINVAL;
    } else {
        CStr from = cstr(cwd);
        if (c->len > 0) dir = from.s;
        if (tty != NULL) {
            Str *t = (Str *)tty;
            if (t->len == 0 || memchr(t->data, '\0', (size_t)t->len) != NULL) {
                r = -SYS_EINVAL;
            } else {
                CStr name = cstr(tty);
                r = cstr_end(name, sys_proc_start_pty(argv, envp, dir, name.s));
            }
        } else {
            r = sys_proc_start_fds(argv, envp, dir, stdin_fd, stdout_fd, stderr_fd);
        }
        free(from.copy);
    }
    free(argv);
    free(owned_env);
    return r;
}

int64_t rt_proc_start_fds(Obj *argv_list, Obj *env_list, int64_t has_env, Obj *cwd,
                          int64_t stdin_fd, int64_t stdout_fd, int64_t stderr_fd) {
    return rt_start_common(argv_list, env_list, has_env, cwd, stdin_fd, stdout_fd, stderr_fd, NULL);
}

/* The same on a pseudo-terminal's slave, named by `slave_path`. */
int64_t rt_proc_start_pty(Obj *argv_list, Obj *env_list, int64_t has_env, Obj *cwd,
                          Obj *slave_path) {
    return rt_start_common(argv_list, env_list, has_env, cwd, -1, -1, -1, slave_path);
}

/* Pushes the master descriptor; writes the slave's name, NUL-terminated,
 * into `path` (a caller-sized bytes, never grown here). 0 or -errno. */
int64_t rt_pty_open(Obj *out, Obj *path) {
    rt_check_mutable(path);
    Bytes *b = (Bytes *)path;
    int64_t master = -1;
    int64_t r = sys_pty_open(&master, (char *)b->data, b->len);
    if (r < 0) return r;
    rt_list_push(out, master);
    return 0;
}

int64_t rt_set_winsize(int64_t fd, int64_t rows, int64_t cols) {
    return sys_set_winsize(fd, rows, cols);
}

/* Pushes the read end, then the write end, of a new close-on-exec blocking
 * pipe; 0 or -errno. */
int64_t rt_pipe(Obj *out) {
    int64_t fds[2];
    int64_t r = sys_pipe(fds);
    if (r < 0) return r;
    rt_list_push(out, fds[0]);
    rt_list_push(out, fds[1]);
    return 0;
}

int64_t rt_kill(int64_t pid, int64_t sig) {
    return sys_kill(pid, sig);
}

/* The monotonic clock in nanoseconds since an arbitrary start. */
int64_t rt_clock_monotonic(void) {
    int64_t ns = sys_clock_ns(SYS_CLOCK_MONOTONIC);
    if (ns < 0) rt_trap("the monotonic clock is unavailable");
    return ns;
}

/* Waits for the process `pid` -- one this process's own rt_proc_start
 * returned -- and reports how it ended, in sys.h's own encoding (see
 * sys_proc_wait's comment there): 0..255 is an exit code, 256 and up is
 * SYS_WAIT_SIGNAL_BASE plus the signal that killed it. lib/os.m31 decodes
 * this into `ExitStatus`, a real enum a `match` can be exhaustive over,
 * rather than a bare int a caller has to remember the encoding of. */
int64_t rt_proc_wait(int64_t pid) {
    return sys_proc_wait(pid);
}

/* `trap(msg)`: a program's way to say "this is a bug" -- the same trap the
 * language itself uses for an index out of range, with the program's own
 * message. Shaped like rt_trap: flush what `print` has buffered (it used
 * fflush(stdout), which is not where print's output waits, so a program's
 * last lines were lost whenever stdout was not a terminal), then one write
 * where the message fits, so another thread's output cannot split it. A
 * message too long for that is written in pieces rather than cut: unlike
 * rt_trap's literals, it is the program's text and may be long. */
_Noreturn void rt_panic(Obj *msg) {
    /* Through the runtime's own buffer and one write, as rt_trap does:
     * `print` does not use stdio, so an fflush(stdout) flushed nothing and a
     * trap lost the program's last lines. The length is the str's own, so an
     * embedded NUL does not cut the message short. */
    Str *m = (Str *)msg;
    size_t n = m->len > 0 ? (size_t)m->len : 0;
    rt_term_restore();  /* as rt_trap does, and for the same reason */
    rt_out_flush();
    char buf[4096];
    if (n + 7 <= sizeof buf) {
        memcpy(buf, "trap: ", 6);
        memcpy(buf + 6, m->data, n);
        buf[6 + n] = '\n';
        write_all(2, buf, n + 7);
    } else {
        write_all(2, "trap: ", 6);
        write_all(2, (const char *)m->data, n);
        write_all(2, "\n", 1);
    }
    rt_stack_show_in_core();
    abort();
}

/* CLOCK_REALTIME: wall-clock time since 1970-01-01T00:00:00Z. Seconds and
 * nanoseconds come from ONE reading, so they can never straddle a tick. */
void rt_clock(Obj *out) {
    /* Through the sys layer like every other OS fact, so the raw-syscall
     * backend needs no libc for it. One reading, split here. */
    int64_t ns = sys_clock_ns(SYS_CLOCK_REALTIME);
    if (ns < 0) rt_trap("the wall clock is unavailable");
    rt_list_push(out, ns / 1000000000);
    rt_list_push(out, ns % 1000000000);
}

/* The kernel's randomness, through sys_getrandom: getrandom(2) on Linux,
 * getentropy(3) elsewhere -- no file descriptor, so it works in a chroot with
 * no /dev. Chunks of 256 octets because getentropy answers no more per call.
 * Each octet is pushed as an int in 0..255 until random moves onto bytes. */
int64_t rt_entropy(int64_t n, Obj *out) {
    unsigned char buf[256];
    while (n > 0) {
        int64_t k = n > 256 ? 256 : n;
        int64_t got = sys_getrandom(buf, k);
        /* The sys layer answers -errno in Linux numbering; the prim
         * contract is a positive errno, as io's prims return. */
        if (got < 0) return -got;
        for (int64_t i = 0; i < k; i++) rt_list_push(out, (int64_t)buf[i]);
        n -= k;
    }
    return 0;
}
/* ---- end process primitives ------------------------------------------- */


/* ---- net primitives: lib/net.m31 --------------------------------------- */
/* The socket seam, designed in docs/sys-layer.md §9 and built to that list.
 * Like the io primitives above, each one is ONE sys-layer call with the
 * layer's convention passed straight through -- a value, or -errno in Linux
 * numbering -- and none of them decides anything. The address parser and
 * printer, the retry loops, SO_REUSEADDR's default, what an errno means and
 * the whole of `Conn` and `Listener` are language source in lib/net.m31.
 *
 * There are no primitives here for reading, writing or closing a socket: a
 * socket is a descriptor, so io's `__read`, `__write` and `__close` (§8)
 * already work on one. That is most of the reason sys.h hands back
 * descriptors rather than a socket handle of its own.
 *
 * What is left in C, and why it has to be:
 *
 *   - **An address comes apart at the seam.** A prim returns a scalar or a
 *     str, or pushes onto a collection it was handed (docs/stdlib-seam.md
 *     §2), so a SysAddr cannot cross whole. Family and port are ints in and
 *     pushed out; the 16 address bytes are written in place into a `bytes`
 *     the caller owns, under §2's amendment. `addr.size() >= 16` is checked
 *     HERE and never trusted from the caller, exactly as __read's range is:
 *     a shorter buffer would be written past. It traps rather than failing,
 *     because it is a bug in the library and not a condition in the world.
 *   - **__poll builds the kernel's array.** A SysPollFd is a 32-bit fd and
 *     two 16-bit masks, which the language cannot hold and the layer may not
 *     allocate. So the array is built here from two parallel List<int>s and
 *     freed here, and the language never sees a narrow integer.
 *   - **A path becomes a C string**, refusing an empty one or one holding a
 *     NUL, for the reason path_ok gives above.
 *
 * SYS_AF_UNIX is reachable through __bind_path, __connect_path and
 * __sockpath although lib/net.m31 is TCP only. That trio is what keeps a
 * path OUT of __bind's argument list, which is the design §9 settled on, and
 * building the runtime half of the set now is what lets the module that
 * wants Unix sockets be language source alone. */

/* The 16 address bytes a caller gets back. Never trusted: the kernel writes
 * all 16 of SysAddr.addr whatever the family. */
static unsigned char *addr16(Obj *addr, const char *who) {
    rt_check_mutable(addr);
    Bytes *b = (Bytes *)addr;
    if (b->len < 16) rt_trap(who);
    return b->data;
}

/* The same, read-only: a caller only handing an address over may pass a
 * frozen `bytes`, so this one does not ask for mutability. */
static const unsigned char *addr16_in(Obj *addr, const char *who) {
    if (((const Bytes *)addr)->len < 16) rt_trap(who);
    return rt_bytes_ptr(addr);
}

/* An IP address as the layer's record. The port is a plain integer and the
 * backends do the htons (sys.h), so nothing here byte-swaps. */
static void to_sys_addr(SysAddr *a, int64_t family, int64_t port,
                        const unsigned char *bytes16) {
    memset(a, 0, sizeof *a);
    a->family = family;
    a->port = port;
    memcpy(a->addr, bytes16, 16);
}

/* And back: family and port pushed, the 16 bytes written in place. Called
 * only after a call that succeeded, so `out` grows by exactly two. */
static void from_sys_addr(const SysAddr *a, Obj *out, unsigned char *bytes16) {
    rt_list_push(out, a->family);
    rt_list_push(out, a->port);
    memcpy(bytes16, a->addr, 16);
}

/* A SysAddr naming a file system path, for the AF_UNIX pair. A path too long
 * for the layer's own field is refused here rather than truncated, because a
 * truncated path names a different socket; the backends check it against the
 * HOST's sun_path too, which is shorter on macOS. */
static int64_t to_unix_addr(SysAddr *a, Obj *path) {
    if (!path_ok(path)) return -SYS_EINVAL;
    Str *p = (Str *)path;
    if ((size_t)p->len + 1 > sizeof a->path) return -SYS_ENAMETOOLONG;
    memset(a, 0, sizeof *a);
    a->family = SYS_AF_UNIX;
    memcpy(a->path, p->data, (size_t)p->len); /* the NUL is there already */
    return 0;
}

int64_t rt_socket(int64_t domain, int64_t type, int64_t protocol) {
    return sys_socket(domain, type, protocol);
}

int64_t rt_listen(int64_t fd, int64_t backlog) {
    return sys_listen(fd, backlog);
}

int64_t rt_shutdown(int64_t fd, int64_t how) {
    return sys_shutdown(fd, how);
}

int64_t rt_bind(int64_t fd, int64_t family, int64_t port, Obj *addr) {
    SysAddr a;
    to_sys_addr(&a, family, port, addr16_in(addr, "__bind: the address needs 16 bytes"));
    return sys_bind(fd, &a);
}

int64_t rt_connect(int64_t fd, int64_t family, int64_t port, Obj *addr) {
    SysAddr a;
    to_sys_addr(&a, family, port, addr16_in(addr, "__connect: the address needs 16 bytes"));
    return sys_connect(fd, &a);
}

int64_t rt_bind_path(int64_t fd, Obj *path) {
    SysAddr a;
    int64_t r = to_unix_addr(&a, path);
    if (r < 0) return r;
    return sys_bind(fd, &a);
}

int64_t rt_connect_path(int64_t fd, Obj *path) {
    SysAddr a;
    int64_t r = to_unix_addr(&a, path);
    if (r < 0) return r;
    return sys_connect(fd, &a);
}

/* The new descriptor, and the peer's address split across `out` and `addr`.
 * Nothing is pushed when the accept fails, so the result alone tells the two
 * apart and no caller ever reads a half-filled list. */
int64_t rt_accept(int64_t fd, Obj *out, Obj *addr) {
    unsigned char *p = addr16(addr, "__accept: the address needs 16 bytes");
    SysAddr peer;
    int64_t c = sys_accept(fd, &peer);
    if (c < 0) return c;
    from_sys_addr(&peer, out, p);
    return c;
}

/* This end's address, or the far end's when `peer` is non-zero. One
 * primitive and not two, because they differ by a single kernel call and a
 * caller always knows statically which it wants -- the trade sys_stat makes
 * with its `follow`. */
int64_t rt_sockname(int64_t fd, int64_t peer, Obj *out, Obj *addr) {
    unsigned char *p = addr16(addr, "__sockname: the address needs 16 bytes");
    SysAddr a;
    int64_t r = peer != 0 ? sys_getpeername(fd, &a) : sys_getsockname(fd, &a);
    if (r < 0) return r;
    from_sys_addr(&a, out, p);
    return 0;
}

/* The AF_UNIX path, as a str, and "" for anything without one -- an unbound
 * socket, an IP socket, or a failed call. A second call rather than a fifth
 * thing __sockname could push, because a prim returns a scalar OR a str and
 * cannot do both (docs/stdlib-seam.md §2), and because charging every TCP
 * accept for a str it will not read would be the worse trade.
 *
 * It cannot report why it failed, which is the price of returning a str.
 * That is affordable precisely because a caller has already made the
 * __sockname call that would have said; this one only fetches text. */
Obj *rt_sockpath(int64_t fd, int64_t peer) {
    SysAddr a;
    int64_t r = peer != 0 ? sys_getpeername(fd, &a) : sys_getsockname(fd, &a);
    if (r < 0 || a.family != SYS_AF_UNIX) return str_new("", 0);
    /* Not strlen: `path` is the last member of SysAddr, so a kernel that
     * filled every byte would send strlen off the end of the struct. */
    size_t n = 0;
    while (n < sizeof a.path && a.path[n] != 0) n++;
    return str_new(a.path, (int64_t)n);
}

int64_t rt_setsockopt(int64_t fd, int64_t opt, int64_t value) {
    return sys_setsockopt(fd, opt, value);
}

int64_t rt_getsockopt(int64_t fd, int64_t opt) {
    return sys_getsockopt(fd, opt);
}

/* Wait until one of several descriptors is ready.
 *
 * `fds` and `events` are read and must be the same length; `revents` is
 * cleared and given one value per descriptor, because its length is the
 * answer's and not the caller's. Different lengths trap: the three lists are
 * one table written three ways, and a caller that got them out of step has a
 * bug the kernel cannot see.
 *
 * The array is malloc'd rather than taken from a fixed buffer, so that
 * nothing here puts a ceiling on how many descriptors a server may wait on.
 * The layer itself may not allocate, which is exactly why this is the
 * wrapper's job (sys.h, sys_poll). */
int64_t rt_poll(Obj *fds, Obj *events, Obj *revents, int64_t timeout_ms) {
    int64_t n = seq_len(fds);
    if (seq_len(events) != n) rt_trap("__poll: fds and events are different lengths");
    rt_list_clear(revents);
    if (n == 0) return sys_poll(NULL, 0, timeout_ms);
    if ((uint64_t)n > (uint64_t)SIZE_MAX / sizeof(SysPollFd)) return -SYS_EINVAL;
    SysPollFd *pf = malloc((size_t)n * sizeof *pf);
    if (pf == NULL) return -SYS_ENOMEM;
    const int64_t *f = slots(fds);
    const int64_t *e = slots(events);
    for (int64_t i = 0; i < n; i++) {
        /* A descriptor wider than the kernel's 32-bit field, or a mask wider
         * than its 16-bit one, would be cut down to something that names a
         * different descriptor or waits for a different event. Refused
         * whole rather than truncated. */
        if (f[i] < INT32_MIN || f[i] > INT32_MAX || e[i] < 0 || e[i] > INT16_MAX) {
            free(pf);
            return -SYS_EINVAL;
        }
        pf[i].fd = (int32_t)f[i];
        pf[i].events = (int16_t)e[i];
        pf[i].revents = 0;
    }
    int64_t r = sys_poll(pf, n, timeout_ms);
    /* Every entry's mask comes back, the zeros included: sys_poll fills them
     * all, and a caller reading the table needs each row to line up with the
     * row it wrote. */
    for (int64_t i = 0; i < n; i++) rt_list_push(revents, pf[i].revents);
    free(pf);
    return r;
}

/* Every address a name has, as far as `addrs` holds them.
 *
 * `addrs` is 16 bytes per address and its size says how many fit; the result
 * is how many the name HAS, so a caller whose buffer was too small grows it
 * and asks again, exactly as __listdir does. Family and port are pushed onto
 * `out`, two per address written.
 *
 * This is the ONE primitive whose answer depends on the backend: the raw one
 * returns -SYS_ENOSYS always, because resolving a name is getaddrinfo and
 * getaddrinfo is glibc's NSS, which dlopens libnss_* at run time
 * (runtime/sys_linux.c). lib/net.m31 treats that as an ordinary error on
 * every path that uses a name, which is the right shape anyway. */
int64_t rt_resolve(Obj *host, int64_t port, int64_t family, Obj *out, Obj *addrs) {
    if (!path_ok(host)) return -SYS_EINVAL;
    rt_check_mutable(addrs);
    Bytes *b = (Bytes *)addrs;
    int64_t cap = b->len / 16;
    if (cap < 1) rt_trap("__resolve: the address buffer needs 16 bytes per address");
    if ((uint64_t)cap > (uint64_t)SIZE_MAX / sizeof(SysAddr)) return -SYS_EINVAL;
    SysAddr *got = malloc((size_t)cap * sizeof *got);
    if (got == NULL) return -SYS_ENOMEM;
    CStr h = cstr(host);
    int64_t found = cstr_end(h, sys_resolve(h.s, port, family, got, cap));
    if (found > 0) {
        int64_t k = found < cap ? found : cap;
        for (int64_t i = 0; i < k; i++) from_sys_addr(&got[i], out, b->data + i * 16);
    }
    free(got);
    return found;
}

/* Set SIGPIPE to ignore, so that a write to a socket whose peer has gone
 * away comes back as -EPIPE instead of killing the process (sys.h).
 *
 * lib/net.m31 calls it every time it opens a socket rather than once at
 * startup: a module cannot hold the "already done" flag
 * (docs/module-state-decision.md), the disposition is per process and
 * idempotent, and one system call per socket is nothing beside the connect
 * or the accept next to it. */
int64_t rt_ignore_sigpipe(void) {
    return sys_ignore_sigpipe();
}

/* The seam lib/net.src uses to wait for a non-blocking socket instead of
 * blocking the carrier OS thread on the syscall itself (docs/
 * concurrency-decision.md's whole point for Phase 3's reactor). `events` is
 * RT_REACTOR_READ/RT_REACTOR_WRITE (runtime/reactor.h), OR'd -- lib/net.src
 * names its own constants with the same values (IO_READABLE/IO_WRITABLE)
 * rather than reusing POLL_IN/POLL_OUT, which are a different, unrelated
 * bit encoding (the kernel's poll(2) bits) that this primitive has nothing
 * to do with.
 *
 * Unlike `__poll`, this can never itself fail with a value the caller must
 * check: it parks the calling green thread (rt_reactor_wait ->
 * rt_sched_park) until `fd` is ready, and traps only for a genuine caller
 * bug (an invalid `fd`, or calling this from outside a green thread) --
 * which is exactly why lib/net.src uses it only for the UNBOUNDED wait (no
 * read/write timeout set): there is no way for it to report "gave up after
 * N ms", which is what makes it wrong for the bounded case. The bounded
 * case keeps using `__poll` with a timeout, exactly as it already did
 * (`net.Conn.fill`/`write`/`write_some`, lib/net.src) -- see that file for
 * the reasoning this split is built on.
 *
 * Always 0: there is nothing to report back; the fd is ready when this
 * returns, full stop. A prim still needs a return type, and `int` rather
 * than `void` keeps it uniform with every other primitive in this module.
 *
 * THE rt_enter_blocking/rt_exit_blocking PAIR THIS FUNCTION UNDOES AND
 * RE-ARMS INTERNALLY, AND WHY -- a real, reproducible bug found and fixed
 * while building this, serious enough to document in full:
 *
 * src/back/emit_c/mod.rs wraps EVERY `prim` call site in rt_enter_blocking()/
 * rt_exit_blocking() unconditionally (docs/concurrency-decision.md,
 * "Blocking FFI") -- `__wait_io` is a `prim` like any other, so the
 * compiler emits `rt_enter_blocking(); v = rt_wait_io(...); rt_exit_
 * blocking();` at every call site, with no way yet to mark one primitive
 * as different (the compiler's own warning about this says so). That
 * wrapping is correct for a genuine blocking syscall: it marks the calling
 * carrier as stuck, so the blocking-FFI monitor (scheduler.c) can rescue
 * the OTHER green threads queued on that same carrier by moving them to
 * another one. But the monitor's safety argument for doing that
 * (scheduler.h, "Blocking-FFI handoff") rests entirely on one invariant:
 * the carrier is PROVABLY stuck, meaning its own OS thread is not
 * concurrently touching its own local buffer at all for as long as
 * blocking_since_ns stays set. That is true for a real blocking syscall
 * (the OS thread is inside the kernel, doing nothing else) and FALSE here:
 * rt_reactor_wait parks the GREEN THREAD via rt_sched_park, which
 * immediately switches the CARRIER back to its own ordinary dispatch loop
 * -- carrier_main, drawing and dispatching from `c->local` with no lock,
 * BY DESIGN, because nothing is supposed to be touching it concurrently.
 * The carrier is genuinely free and busy with other work for the whole
 * real-world duration of the park (which can be long -- waiting on a slow
 * peer), while the compiler's own rt_enter_blocking(), made just before
 * entering this function, has already told the monitor the opposite.
 *
 * Worse: the matching rt_exit_blocking() the compiler emits AFTER this
 * call returns runs on WHICHEVER carrier the green thread happens to
 * RESUME on -- which rt_sched_park's own contract explicitly allows to be
 * a DIFFERENT carrier than the one that called rt_enter_blocking
 * (scheduler.h: "a parked thread CAN resume on a different carrier than
 * before"). So the ORIGINAL carrier's blocking_since_ns can be left set
 * FOREVER: nothing on that carrier's own thread ever clears it, because
 * the green thread that would have cleared it is not coming back there.
 * That carrier then looks permanently stuck to the monitor, which
 * repeatedly calls try_handoff on it -- concurrently mutating
 * `c->local`/`local_head`/`local_len` under `c->local_lock` WHILE that
 * carrier's own OS thread is ALSO concurrently reading and writing the
 * exact same fields with no lock in its ordinary carrier_main loop,
 * because nothing was ever supposed to be racing it there.
 *
 * That is a genuine, unsynchronized data race on a carrier's own run
 * queue -- found directly, empirically, not merely suspected: reproducible
 * well over half the time with as few as 2 carriers and ~10 concurrent
 * real socket connections, manifesting as green threads dispatched through
 * a corrupted `rt_green_t *` and promptly hitting the stack probe at a
 * laughably shallow call depth (confirmed with gdb: several carriers
 * simultaneously faulting inside `Conn.close`, 3-4 frames into a fresh
 * green thread, with rt_stack_limit and the stack pointer both looking
 * individually sane). Never reachable through `Chan`: `send`/`recv` are
 * compiler intrinsics, not `prim` calls, so they never touch
 * rt_enter_blocking/rt_exit_blocking at all, which is also why corpus/
 * core's 1303/1304 (hundreds of green threads contending on a `Chan`) never
 * hit this, while real concurrent socket I/O did.
 *
 * THE FIX, entirely local to this function, not touching scheduler.c:
 * immediately undo the compiler's own rt_enter_blocking() on entry (this
 * call is not a real blocking syscall, so the carrier should never have
 * been marked stuck for it), and re-arm it immediately before returning,
 * so the compiler's own trailing rt_exit_blocking() has a freshly-set,
 * correctly-paired, near-instantaneous window to clear -- on whichever
 * carrier this green thread actually resumes on, which is exactly where
 * that bracket belongs. rt_enter_blocking/rt_exit_blocking are plain,
 * idempotent, counter-free timestamp sets/clears (see their own
 * definitions above this function's net-primitives section) -- calling
 * them an extra, nested time each is explicitly safe by their own
 * contract, not a hack. */
int64_t rt_wait_io(int64_t fd, int64_t events) {
    /* See this function's own doc comment above for the full account of
     * why this exit/enter pair is here: it is not optional and not a
     * stylistic choice. In short: the compiler already wrapped this call
     * in rt_enter_blocking()/rt_exit_blocking() (it is a `prim`), which is
     * wrong for THIS primitive specifically -- it parks the green thread
     * rather than genuinely blocking the carrier, so the carrier must not
     * be reported stuck for the park's duration, or the blocking-FFI
     * monitor can race the carrier's own unsynchronized local-buffer
     * access (a real, reproduced bug: see the comment above). */
    rt_exit_blocking();
    rt_reactor_wait(rt_global_reactor(), (int)fd, (uint32_t)events);
    rt_enter_blocking();
    return 0;
}
/* `__wait_io` with a deadline: park the calling GREEN thread until `fd` is
 * ready for `events` (RT_REACTOR_READ/WRITE, as for rt_wait_io) or
 * `timeout_ms` milliseconds have passed. 0: ready. 1: timed out. Negative: a
 * -errno in the sys layer's numbering (a descriptor the OS will not watch --
 * closed, not a socket -- or a bad argument), which unlike rt_wait_io is
 * REPORTED rather than trapped, since a descriptor that is gone is an
 * ordinary event for a caller who asked for a bound.
 *
 * `fd` < 0 (with `events` 0) waits on nothing: a sleep of `timeout_ms` that
 * parks only the green thread, answering 1 when it ends (lib/timer.m31).
 * Sleeping for ever (`timeout_ms` < 0) on nothing is -EINVAL.
 *
 * `timeout_ms` < 0 is rt_wait_io (no deadline, 0 when ready); 0 is a poll
 * that never parks; > 0 parks, and the carrier is free to run other green
 * threads for the whole wait -- the point of this primitive, and the thing
 * `__poll` (a real ppoll on the carrier's OS thread) cannot do. The deadline
 * lives in the reactor (runtime/reactor.h, reactor_timers.h); see
 * docs/net-timeouts-decision.md.
 *
 * It undoes and re-arms the compiler's rt_enter_blocking/rt_exit_blocking
 * pair around the park for exactly the reason rt_wait_io's long comment
 * gives: it parks the green thread, it does not block the carrier. */
int64_t rt_wait_io_timeout(int64_t fd, int64_t events, int64_t timeout_ms) {
    /* fd < 0 is "no descriptor": a pure sleep (lib/timer.m31), which takes
     * no events. Anything else needs a real fd and at least one event. */
    if (fd < 0) {
        if (events != 0) return -SYS_EINVAL;
    } else if (fd > INT32_MAX || events < 1 ||
               events > (RT_REACTOR_READ | RT_REACTOR_WRITE)) {
        return -SYS_EINVAL;
    }
    rt_exit_blocking();
    int r = rt_reactor_wait_timeout(rt_global_reactor(), (int)fd,
                                    (uint32_t)events, timeout_ms);
    rt_enter_blocking();
    if (r >= 0) return r;
    switch (-r) {
    case EBADF: return -SYS_EBADF;
    case EPERM: return -SYS_EPERM;
    case ENOENT: return -SYS_ENOENT;
    case ENOMEM: return -SYS_ENOMEM;
    default: return -SYS_EINVAL;
    }
}
/* ---- end net primitives ------------------------------------------------ */


/* ---- terminal primitives: lib/term.m31 ---------------------------------
 *
 * Each of the first four is one sys-layer call with its value or -errno
 * passed straight through. What raw mode IS -- which flags to clear, what
 * VMIN and VTIME should be, what to do when the terminal is not one -- is
 * lib/term.m31, in language source, over the layer's own flag constants.
 *
 * Only six of a SysTermios's fields cross the seam, because a prim deals in
 * scalars and in what it pushes onto a collection it was handed: the four
 * flag words, and the two control characters a non-canonical read is steered
 * by. The other seventeen control characters -- the interrupt, quit, erase
 * and kill keys -- never reach the language, so rt_tcset READS the current
 * settings and patches those six into them. Without that, entering raw mode
 * would quietly set ^C, ^Z and ^H to NUL for the program that turned ISIG
 * back on later.
 *
 * sys_tcset reads first as well, for the one or two fields SysTermios itself
 * does not model (sys.h). The two reads are not the same read and neither
 * covers the other: that one keeps the line discipline and the speeds, this
 * one keeps everything the SEAM drops. Two ioctls per change of mode, which
 * happens twice in a program's life.
 *
 * `cflag` crosses as an opaque number. Nothing in lib/term.m31 looks at it;
 * it is carried out and back so that a restore puts back the control-mode
 * word it found, and so that a set does not have to invent one. */

int64_t rt_isatty(int64_t fd) {
    return sys_isatty(fd);
}

int64_t rt_tcget(int64_t fd, Obj *out) {
    SysTermios t;
    memset(&t, 0, sizeof t);
    int64_t r = sys_tcget(fd, &t);
    if (r < 0) return r;
    rt_list_push(out, t.iflag);
    rt_list_push(out, t.oflag);
    rt_list_push(out, t.cflag);
    rt_list_push(out, t.lflag);
    rt_list_push(out, t.cc[SYS_VMIN]);
    rt_list_push(out, t.cc[SYS_VTIME]);
    return 0;
}

int64_t rt_tcset(int64_t fd, int64_t iflag, int64_t oflag, int64_t cflag, int64_t lflag,
                 int64_t vmin, int64_t vtime) {
    /* A control character is one octet. The library computes these, so a
     * value outside the range is a bug in it, not in the world. */
    if (vmin < 0 || vmin > 255 || vtime < 0 || vtime > 255) {
        rt_trap("__tcset: VMIN and VTIME are single bytes");
    }
    SysTermios t;
    memset(&t, 0, sizeof t);
    int64_t r = sys_tcget(fd, &t);
    if (r < 0) return r;
    t.iflag = iflag;
    t.oflag = oflag;
    t.cflag = cflag;
    t.lflag = lflag;
    t.cc[SYS_VMIN] = (unsigned char)vmin;
    t.cc[SYS_VTIME] = (unsigned char)vtime;
    return sys_tcset(fd, &t);
}

int64_t rt_winsize(int64_t fd, Obj *out) {
    int64_t rows = 0, cols = 0;
    int64_t r = sys_winsize(fd, &rows, &cols);
    if (r < 0) return r;
    rt_list_push(out, rows);
    rt_list_push(out, cols);
    return 0;
}

/* ---- putting the terminal back when nothing else will ------------------
 *
 * `term.Session`'s destructor restores the terminal on every path the
 * language can see: the end of a scope, a `return`, a `?`, an assignment
 * over the last reference. Two paths it cannot see are the ones that matter
 * most to somebody sitting at a keyboard:
 *
 *   - a TRAP -- an index out of range, an overflow, `trap(msg)` -- which
 *     aborts and runs no destructor (reference §4.4);
 *   - `os.exit(code)`, which abandons every live object by design.
 *
 * Both would leave a terminal with no echo and no line editing, and the only
 * way out of that is to type `reset` blind. So the runtime keeps ONE
 * snapshot, taken when the session is armed, and puts it back on both paths.
 *
 * This is deliberately not a signal facility and does not need one. It is a
 * plain function called from rt_trap, rt_panic and an atexit handler -- code
 * running normally on the thread that is ending the process, free to make a
 * system call and to take a lock. A signal handler could cover more (a
 * SIGTERM or a SIGHUP from outside, a SIGSEGV) and can have none of those
 * freedoms; docs/sys-layer.md §2 says what it would take and why it is not
 * here. What is covered is what the language itself can cause, which is the
 * part a program should not be able to break.
 *
 * One snapshot, not a stack: a process has one terminal, and two sessions on
 * one descriptor is a bug in the program rather than a case to support.
 * Arming twice keeps the FIRST snapshot, which is the one that describes the
 * terminal as the program found it. */

static pthread_mutex_t term_lock = PTHREAD_MUTEX_INITIALIZER;
static int64_t term_fd = -1;
static SysTermios term_saved;

int64_t rt_term_arm(int64_t fd) {
    SysTermios t;
    memset(&t, 0, sizeof t);
    int64_t r = sys_tcget(fd, &t);
    if (r < 0) return r;
    pthread_mutex_lock(&term_lock);
    if (term_fd < 0) {
        term_fd = fd;
        term_saved = t;
    }
    pthread_mutex_unlock(&term_lock);
    return 0;
}

int64_t rt_term_disarm(void) {
    pthread_mutex_lock(&term_lock);
    term_fd = -1;
    pthread_mutex_unlock(&term_lock);
    return 0;
}

/* Idempotent, and silent about failure: every caller is already on its way
 * out and has nowhere to report to. A descriptor closed since it was armed
 * gives -EBADF, which is exactly the case where there is nothing to put
 * back. */
void rt_term_restore(void) {
    pthread_mutex_lock(&term_lock);
    int64_t fd = term_fd;
    SysTermios t = term_saved;
    term_fd = -1;
    pthread_mutex_unlock(&term_lock);
    if (fd >= 0) sys_tcset(fd, &t);
}
/* ---- end terminal primitives ------------------------------------------- */

/* Heap watch (docs/heap-watch-design.md). Last, because it reads the
 * runtime's own types and helpers defined above. */
#if RT_HEAPWATCH
#include "heapwatch.c"
#endif
