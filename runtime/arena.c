/* Arenas: `Arena a = Arena();`, `Node n = a.make(Node(..));`
 *
 * Included by rt.c. docs/reference.md §7.6 says what an arena is for the
 * program; the layout and the counting are in rt.h, "arenas".
 *
 * No object in an arena moves, and nothing in it is freed on its own. When the
 * last reference from outside goes, all of it ends at once (arena_end).
 *
 * --- pointing out ---------------------------------------------------------
 *
 * An object in an arena may hold counted references to what is not in the
 * arena: a string on the heap, a file, an object of another arena. They have
 * to be released when the arena ends, and nobody should have to walk a
 * million nodes that hold none. So the first time an object receives such a
 * reference it is noted in the arena's release list. An object with a
 * destructor is noted when it is made.
 *
 * What an arena holds may never lead back to it: it would never end. The
 * types do not decide this, because every object of an arena keeps all of
 * it: `a` may hold an X of `b` while `b` holds a Y of `a`, and a box on the
 * heap may hold a node of the arena that holds the box. So it is found out
 * where it can come about, and that store traps (rt_arena_points_out):
 *
 *   - Every arena has a rank, and leads only to arenas of a lower one. A new
 *     arena is above all others. When an arena comes to hold one that is not
 *     below it, that one and all it leads to go to the bottom, in the order
 *     they have; if the holder is among them, the store would close a loop.
 *   - An object of the heap that an arena holds, directly or through others
 *     of the heap, is marked (RC_SPARE_GUEST). Only then does a store into it come
 *     here too. So an ordinary store into the heap costs one test.
 *
 * A mark stays when the arena that caused it is gone. Then there is a search
 * that finds nothing.
 *
 * Types of one loop group (src/middle/type_loops.rs) are linked only inside
 * one arena, loop or not. This is a rule of the language: one structure is in
 * one place.
 *
 * Text never needs a trap: where a piece would lead back, its bytes are
 * copied (rt.c, str_piece).
 *
 * No state of an arena is thread-local: a green thread may continue on
 * another carrier after any destructor that waits. */

#define ARENA_FIRST 1024
#define ARENA_LARGEST (256 * 1024)
#define CHUNK_HEAD sizeof(RtChunk)

#if RT_HEAPWATCH
static void hw_arena_born(RtArena *a);
static void hw_arena_gone(RtArena *a);
static void hw_arena_grows(RtArena *a);
static void hw_arena_holds(Obj *h, Obj *c);
#endif

static const TypeInfo *chan_elem(const Obj *o);

/* Chunks that ended arenas left, for the next ones: 16 of the largest size
 * and 2 of each size from 16 KB on, 4.5 MB for the whole program. glibc gives
 * blocks of these sizes back to the kernel, so an arena made over and over,
 * one per document or per request, would pay for the same pages each time. A
 * build that looks for errors or measures memory keeps none. */
#define ARENA_KEEPS (!RT_ALLOC_GLIBC && !RT_HEAPWATCH)
#define ARENA_KEPT_FROM (16 * 1024)
#define ARENA_KEPT_LARGEST 16
#define ARENA_KEPT_OTHER 2
#define ARENA_KEPT (ARENA_KEPT_LARGEST + 4 * ARENA_KEPT_OTHER)
static RtChunk *_Atomic kept_chunks[ARENA_KEPT];

/* The places for chunks of `size`: how many, and the first. */
static int kept_places(size_t size, int *first) {
    *first = 0;
    if (!ARENA_KEEPS || size > ARENA_LARGEST || size < ARENA_KEPT_FROM || (size & (size - 1)) != 0) return 0;
    if (size == ARENA_LARGEST) return ARENA_KEPT_LARGEST;
    *first = ARENA_KEPT_LARGEST + __builtin_ctzll(size / ARENA_KEPT_FROM) * ARENA_KEPT_OTHER;
    return ARENA_KEPT_OTHER;
}

static RtChunk *chunk_new(size_t size) {
    RtChunk *c = NULL;
    int first;
    int n = kept_places(size, &first);
    for (int i = first; c == NULL && i < first + n; i++) {
        if (atomic_load_explicit(&kept_chunks[i], memory_order_relaxed) != NULL) {
            c = atomic_exchange_explicit(&kept_chunks[i], NULL, memory_order_acquire);
        }
    }
    if (c == NULL) c = malloc(size);
    if (c == NULL) rt_trap("out of memory");
    c->size = size;
    return c;
}

static void chunk_free(RtChunk *c) {
    int first;
    int n = kept_places(c->size, &first);
    for (int i = first; i < first + n; i++) {
        RtChunk *none = NULL;
        if (atomic_load_explicit(&kept_chunks[i], memory_order_relaxed) == NULL
            && atomic_compare_exchange_strong_explicit(&kept_chunks[i], &none, c, memory_order_release,
                                                       memory_order_relaxed)) {
            return;
        }
    }
    free(c);
}

/* A heap watch build puts a word in front of every object and buffer, so
 * that the memory report can find them and tell what is still in use
 * (heapwatch.c, hw_arena_measure). */
#if RT_HEAPWATCH
typedef struct {
    uint32_t outside; /* references from outside to this object */
    uint32_t words;   /* its size, and the two bits below */
} RtArenaWord;
#define ARENA_WORD sizeof(RtArenaWord)

void rt_arena_outside(Obj *o, int n) {
    ((uint32_t *)(void *)o)[-2] += (uint32_t)n;
}
#define ARENA_BUFFER (UINT32_C(1) << 31)
#define ARENA_SEEN (UINT32_C(1) << 30)
#else
#define ARENA_WORD 0
#endif

/* Have the neighbours of `c` point at it. */
static void chunk_links(RtChunk *c) {
    if (c->next != NULL) c->next->prev = c;
    if (c->prev != NULL) c->prev->next = c;
}

/* `size` bytes, a multiple of 8, and how far they are from the chunk's
 * start. What does not fit into the next chunk gets one of its own, and the
 * free part of the current one stays in use. */
static void *arena_bytes(RtArena *a, size_t size, bool buffer, size_t *dist) {
    size_t need = size + ARENA_WORD;
    RtChunk *c = a->chunks;
    char *p = a->at;
    if ((size_t)(a->end - a->at) < need) {
        HW_ONLY(hw_arena_grows(a);)
        size_t next = a->chunks->size < ARENA_LARGEST ? a->chunks->size * 2 : ARENA_LARGEST;
        /* An ending arena keeps `at` == `end`: rt_arena_alloc asks nothing
         * else. Only a buffer comes here then. */
        if (need > next - CHUNK_HEAD || a->ending) {
            size_t whole;
            if (__builtin_add_overflow(need, CHUNK_HEAD, &whole)) rt_trap("out of memory");
            c = chunk_new(whole);
            c->arena = a;
            c->next = a->chunks->next;
            c->prev = a->chunks;
            chunk_links(c);
            p = (char *)(c + 1);
        } else {
            c = chunk_new(next);
            c->arena = a;
            c->next = a->chunks;
            c->prev = NULL;
            chunk_links(c);
#if RT_HEAPWATCH
            /* Where the objects of the chunk before this one end. */
            if (a->end - a->at >= (ptrdiff_t)ARENA_WORD) *(RtArenaWord *)(void *)a->at = (RtArenaWord){ 0, 0 };
#endif
            a->chunks = c;
            p = (char *)(c + 1);
            a->at = p + need;
            a->end = (char *)c + next;
        }
        a->bytes += c->size;
    } else {
        a->at += need;
    }
#if RT_HEAPWATCH
    *(RtArenaWord *)(void *)p = (RtArenaWord){ 0, (uint32_t)(size / 8) | (buffer ? ARENA_BUFFER : 0) };
    p += ARENA_WORD;
#endif
    (void)buffer;
    if (dist != NULL) *dist = (size_t)(p - (char *)c);
    return p;
}

__attribute__((cold)) static _Noreturn void arena_ending_trap(void) {
    rt_trap("make: this arena is ending; a destructor of one of its objects cannot build in it");
}

Obj *rt_arena_alloc_slow(RtArena *a, size_t size, const TypeInfo *ty, uint32_t group) {
    if (a->ending) arena_ending_trap();
    size_t dist;
    Obj *o = arena_bytes(a, size, false, &dist);
    *o = (Obj){ .rc = RC_ARENA_MARK | group, .flags = RC_F_ARENA, .spare = (uint16_t)(dist / 8) };
    /* Epoch close counts an arena's objects in no epoch. */
    HW_ONLY(o->hw = (uint64_t)(uintptr_t)ty | (uint64_t)RC_EPOCH_NONE << RC_EPOCH_SHIFT;)
    RT_ARENA_RETAIN(o);
    if (ty->destroy != NULL) rt_arena_note(a, o, ty);
    return o;
}

/* An object of `size` bytes where `at` says, with a count of one. */
static Obj *alloc_in(RtPlace at, size_t size, const TypeInfo *ty) {
    if (at.arena == NULL) return rt_alloc(size, ty);
    /* Its place in a frame, which has the right size (src/back/emit_c). */
    if ((at.arena->flags & RC_F_STACK) != 0) return at.arena;
    size_t whole;
    if (__builtin_add_overflow(size, 7, &whole)) rt_trap("out of memory");
    return rt_arena_alloc(at.arena, whole, ty, at.group);
}

/* --- the buffer of a collection ------------------------------------------
 *
 * A list, a map or a bytes in an arena has its buffer there too. A larger
 * buffer replaces it and the old one stays until the arena ends: the memory
 * report counts those bytes (RtArena.outgrown). Only a buffer that is larger
 * than any shared chunk, and so alone in its own, grows with it. */
static size_t buf_round(size_t size) {
    if (size > SIZE_MAX / 2) rt_trap("out of memory");
    return (size + 7) & ~(size_t)7;
}

/* A buffer `p` of `old` bytes that is alone in its chunk, with room for `size`
 * now. The chunk may move, and no object is in it. It was and stays larger
 * than any that chunk_free keeps. */
static void *arena_buf_resize(RtArena *a, void *p, size_t old, size_t size) {
    if (size <= old) return p;
    HW_ONLY(hw_arena_grows(a);)
    RtChunk *c = realloc((char *)p - ARENA_WORD - CHUNK_HEAD, CHUNK_HEAD + ARENA_WORD + size);
    if (c == NULL) rt_trap("out of memory");
    chunk_links(c);
    c->size += size - old;
    a->bytes += size - old;
    p = (char *)(c + 1) + ARENA_WORD;
    HW_ONLY(((RtArenaWord *)p)[-1].words = (uint32_t)(size / 8) | ARENA_BUFFER;)
    return p;
}

static void *buf_new(Obj *o, size_t size) {
    void *p;
    if ((o->flags & RC_F_ARENA) != 0) {
        p = arena_bytes(rt_arena_of(o), buf_round(size), true, NULL);
    } else {
        p = rt_buf_alloc(size);
        if (p == NULL) rt_trap("out of memory");
    }
    return p;
}

static void buf_free(Obj *o, void *p, size_t size) {
    if ((o->flags & RC_F_ARENA) != 0) {
        rt_arena_of(o)->outgrown += size;
    } else {
        rt_buf_free(p, size);
    }
}

/* `o`, whose buffer has `size` bytes, lets go of it before what is in it is
 * released. The heap's is freed after that, by the caller. */
static void buf_detach(Obj *o, size_t size) {
    if ((o->flags & RC_F_ARENA) != 0) rt_arena_of(o)->outgrown += size;
}

static void *buf_grow(Obj *o, void *old, size_t used, size_t size) {
    void *p;
    if (__builtin_expect((o->flags & RC_F_ARENA) != 0, 0)) {
        size_t had = buf_round(used);
        if (had > ARENA_LARGEST - CHUNK_HEAD - ARENA_WORD) {
            return arena_buf_resize(rt_arena_of(o), old, had, buf_round(size));
        }
        p = buf_new(o, size);
        if (used > 0) memcpy(p, old, used);
        buf_free(o, old, used);
    } else {
        p = rt_buf_resize(old, used, size);
        if (p == NULL) rt_trap("out of memory");
    }
    return p;
}

/* --- making an arena ----------------------------------------------------- */

static int64_t last_rank;

/* The handle is the arena's first object. Its `group` is that of the type
 * `Arena`, which leads to everything that is built with `make`. */
Obj *rt_arena_new(uint32_t group, const TypeInfo *ty) {
    RT_COUNT(alloc);
    RC_TRACK_ALLOC();
    RtChunk *c = chunk_new(ARENA_FIRST);
    RtArena *a = (RtArena *)(void *)(c + 1);
    c->arena = a;
    c->next = c->prev = NULL;
    *a = (RtArena){ .at = (char *)(a + 1), .end = (char *)c + ARENA_FIRST, .chunks = c,
                    .ty = ty, .bytes = ARENA_FIRST,
                    .rank = __atomic_add_fetch(&last_rank, 1, __ATOMIC_RELAXED) };
    a->handle = rt_arena_alloc_slow(a, sizeof(Obj), ty, group);
    HW_ONLY(hw_arena_born(a);)
    return a->handle;
}

/* --- the release list ---------------------------------------------------- */

void rt_arena_note(RtArena *a, Obj *o, const TypeInfo *ty) {
    if ((o->rc & RC_ARENA_NOTED) != 0) return;
    if (a->nnotes == a->notes_cap) {
        size_t cap = a->notes_cap == 0 ? 8 : a->notes_cap * 2;
        RtTyped *bigger = realloc(a->notes, cap * sizeof *bigger);
        if (bigger == NULL) rt_trap("out of memory");
        a->notes = bigger;
        a->notes_cap = cap;
    }
    a->notes[a->nnotes++] = (RtTyped){ o, ty };
    o->rc |= RC_ARENA_NOTED;
}

static size_t text_slot(Obj *const *t, size_t cap, const Obj *s) {
    size_t i = ((uintptr_t)s >> 3) & (cap - 1);
    while (t[i] != NULL && t[i] != s) i = (i + 1) & (cap - 1);
    return i;
}

/* Some object of the heap that an arena holds leads to an arena. Until there
 * is one, a marked object needs no second look. */
static bool guests_lead;

typedef struct {
    RtTyped  small[32];
    RtTyped *todo;
    size_t   len, cap;
    bool     leads; /* to an arena, perhaps */
} Guests;

static void chan_held(Obj *o);

static void guest_visit(void *ctx, Obj *c, const TypeInfo *ty) {
    Guests *w = ctx;
    if (c == NULL) return;
    if (ty == &rt_chan_type) {
        chan_held(c);
        return;
    }
    if ((c->flags & RC_F_IMMORTAL) != 0) return;
    if ((c->flags & RC_F_ARENA) != 0) {
        w->leads = true;
        return;
    }
    /* A piece of a str on the heap has its source there too (str_piece). */
    if (ty == &rt_str_type || !holds_any(c, ty)) return;
    if ((c->spare & RC_SPARE_GUEST) != 0) {
        w->leads |= __atomic_load_n(&guests_lead, __ATOMIC_RELAXED);
        return;
    }
    c->spare |= RC_SPARE_GUEST;
    if (w->len == w->cap) {
        size_t cap = w->cap * 2;
        RtTyped *bigger = malloc(cap * sizeof *bigger);
        if (bigger == NULL) rt_trap("out of memory");
        memcpy(bigger, w->todo, w->len * sizeof *bigger);
        if (w->todo != w->small) free(w->todo);
        w->todo = bigger;
        w->cap = cap;
    }
    w->todo[w->len++] = (RtTyped){ c, ty };
}

/* Mark `c` and what it leads to on the heap. Whether it may lead to an arena. */
static bool mark_guests(Obj *c, const TypeInfo *ty) {
    Guests w;
    w.todo = w.small;
    w.len = 0;
    w.cap = sizeof w.small / sizeof w.small[0];
    w.leads = false;
    guest_visit(&w, c, ty);
    while (w.len > 0) {
        RtTyped next = w.todo[--w.len];
        walk_held(next.o, next.ty, guest_visit, &w);
    }
    if (w.todo != w.small) free(w.todo);
    return w.leads;
}

static bool arenas_below(RtArena *a, const Obj *h, Obj *c, const TypeInfo *ty);

/* `c` is to be held by `a`, or, if that is NULL, by `h`, an object of the
 * heap that some arena holds. False if `c` leads back to it. */
static bool arena_may_hold(RtArena *a, const Obj *h, Obj *c, const TypeInfo *ty) {
    if ((c->flags & RC_F_ARENA) != 0 && a != NULL) {
        if (rt_arena_of(c)->rank < a->rank) return true;
    } else {
        if (!mark_guests(c, ty)) return true;
        __atomic_store_n(&guests_lead, true, __ATOMIC_RELAXED);
    }
    return arenas_below(a, h, c, ty);
}

/* A piece in `a` points into the bytes of `s`: the arena holds `s` once,
 * however many pieces do, until it ends. What is in the same arena lives as
 * long as the piece, and a literal for ever. False if `a` may not hold `s`. */
static bool arena_hold_text(RtArena *a, Obj *s) {
    if (s == a->last_text || (s->flags & RC_F_IMMORTAL) != 0) return true;
    if ((s->flags & RC_F_ARENA) != 0) {
        if (rt_arena_of(s) == a) return true;
        if (!arena_may_hold(a, NULL, s, &rt_str_type)) return false;
    }
    if (a->ntexts * 2 >= a->texts_cap) {
        size_t cap = a->texts_cap == 0 ? 4 : a->texts_cap * 2;
        Obj **bigger = calloc(cap, sizeof *bigger);
        if (bigger == NULL) rt_trap("out of memory");
        for (size_t i = 0; i < a->texts_cap; i++) {
            if (a->texts[i] != NULL) bigger[text_slot(bigger, cap, a->texts[i])] = a->texts[i];
        }
        free(a->texts);
        a->texts = bigger;
        a->texts_cap = cap;
    }
    size_t i = text_slot(a->texts, a->texts_cap, s);
    if (a->texts[i] == NULL) {
        rc_inc(s);
        HW_ONLY(hw_arena_holds(a->handle, s);)
        a->texts[i] = s;
        a->ntexts++;
    }
    a->last_text = s;
    return true;
}

/* Whether `c`, a `ty`, belongs to loop group `g`, which is not 0. An object
 * in an arena says so itself, and a user type's record does. A collection on
 * the heap has no group of its own: it belongs to the one of what it holds,
 * because this is asked only about what an object of the group refers to. One
 * of interface values or of other collections does not say. */
static bool in_group(const Obj *c, const TypeInfo *ty, uint32_t g) {
    if ((c->flags & RC_F_ARENA) != 0) return (c->rc & RC_ARENA_GROUP) == g;
    const TypeInfo *also = NULL;
    if (ty->canon == &rt_lst_ref_type || ty->canon == &rt_arr_ref_type) {
        ty = ((const Arr *)c)->elem;
    } else if (ty->canon == &rt_flat_type) {
        ty = ((const Flat *)c)->elem;
    } else if (ty->canon == &rt_map_type || ty->canon == &rt_insmap_type) {
        ty = ((const Map *)c)->key_ty;
        also = ((const Map *)c)->val_ty;
    } else if (ty == &rt_chan_type) {
        ty = chan_elem(c);
    }
    return (ty != NULL && ty->group == g) || (also != NULL && also->group == g);
}

void rt_arena_points_out(Obj *h, const TypeInfo *hty, Obj *c, const TypeInfo *cty) {
    /* A channel reads as permanent: its one header flag is immortal. */
    if ((c->flags & RC_F_IMMORTAL) != 0 && cty != &rt_chan_type) return;
    if ((h->flags & RC_F_ARENA) == 0) {
        if (!arena_may_hold(NULL, h, c, cty)) {
            rt_trap("an arena holds the object on the heap that this is stored in, and this leads to "
                    "that arena, so neither would ever be freed: make both in the arena (a.make(..))");
        }
        return;
    }
    uint32_t g = h->rc & RC_ARENA_GROUP;
    bool same = g != 0 && in_group(c, cty, g);
    if ((c->flags & RC_F_ARENA) != 0) {
        if (same) rt_trap("made in another arena: clone it into this one");
        if (!arena_may_hold(rt_arena_of(h), h, c, cty)) {
            rt_trap("made in another arena, which already holds something of this one: clone it "
                    "into this one");
        }
    } else if (same) {
        if (cty == &rt_chan_type) {
            rt_trap("an object in an arena cannot hold a channel that can carry the object itself");
        }
        rt_trap("made on the heap: an object in an arena can hold it only when it is made in the "
                "same arena (a.make(..))");
    } else if (!arena_may_hold(rt_arena_of(h), h, c, cty)) {
        rt_trap("made on the heap, and it already holds something of this arena: make it in the same "
                "arena (a.make(..))");
    }
    /* The arena belongs to no epoch, so what it holds does not either. */
    HW_ONLY(hw_arena_holds(h, c);)
    rt_arena_note(rt_arena_of(h), h, hty);
}

/* `rt_arena_hold` for a slot of a collection: `vt` is the slot beside it.
 * The test is all that a store into an ordinary collection pays, so the rest
 * is out of line. */
__attribute__((noinline, cold)) static void hold_slot_slow(Obj *h, const TypeInfo *hty, int64_t slot,
                                                            int64_t vt, const TypeInfo *elem) {
    if (slot == 0 || elem == NULL) return;
    if (elem == &rt_iface_type) elem = ((const RtVt *)(intptr_t)vt)->ty;
    rt_arena_hold(h, hty, (Obj *)(intptr_t)slot, elem);
}

static inline void hold_slot(Obj *h, const TypeInfo *hty, int64_t slot, int64_t vt, const TypeInfo *elem) {
    if (__builtin_expect(rt_arena_watches(h), 0)) hold_slot_slow(h, hty, slot, vt, elem);
}

static inline void unhold_slot(Obj *h, int64_t slot, const TypeInfo *elem) {
    if (__builtin_expect((h->flags & RC_F_ARENA) == 0, 1)) return;
    if (elem != NULL) rt_arena_unhold(h, (Obj *)(intptr_t)slot);
}

/* `n` elements at `d`, all at once. */
static void hold_slots(Obj *h, const TypeInfo *hty, const int64_t *d, int64_t n, const TypeInfo *elem) {
    if (!rt_arena_watches(h) || elem == NULL) return;
    int64_t w = elem == &rt_iface_type ? 2 : 1;
    for (int64_t i = 0; i < n; i++) hold_slot(h, hty, d[i * w], d[i * w + w - 1], elem);
}

static void unhold_slots(Obj *h, const int64_t *d, int64_t n, const TypeInfo *elem) {
    if ((h->flags & RC_F_ARENA) == 0 || elem == NULL) return;
    int64_t w = elem == &rt_iface_type ? 2 : 1;
    for (int64_t i = 0; i < n; i++) unhold_slot(h, d[i * w], elem);
}

/* --- the end -------------------------------------------------------------
 *
 * Destructors run newest object first, and each finds the whole arena as the
 * program left it, with everything it points to: an object can only have
 * been given what existed before it, so a newer one may use an older one's
 * file to say goodbye. Only when the last destructor is done are the
 * references that point out released, newest object first again, and only
 * then is the memory given back. Releasing each object's references right
 * after its own destructor would hand an older destructor freed objects.
 *
 * A destructor is ordinary code. It may take and drop references to
 * anything in the arena; the count then passes through zero again, which
 * means nothing any more (rt_arena_last). What it must not do is leave one
 * behind, and that is checked after each. `make` traps. */
typedef struct {
    RtArena *a;
    VisitFn  visit; /* NULL: release it */
    void    *ctx;
} Outward;

static void outward_visit(void *ctx, Obj *c, const TypeInfo *ty) {
    Outward *w = ctx;
    if (c == NULL) return;
    if ((c->flags & RC_F_ARENA) != 0 && rt_arena_of(c) == w->a) return;
    if (w->visit != NULL) {
        w->visit(w->ctx, c, ty);
    } else if (ty == &rt_chan_type) {
        rt_chan_release(c);
    } else {
        rc_dec(c, ty);
    }
}

/* Every reference that points out of the arena, newest object first. Not
 * inline: arena_end calls it after code that may have moved the green thread
 * to another carrier, and it reaches the release queue, which is in TLS. */
__attribute__((noinline)) static void arena_outward(RtArena *a, VisitFn visit, void *ctx) {
    Outward w = { a, visit, ctx };
    for (size_t i = a->nnotes; i > 0; i--) {
        RtTyped n = a->notes[i - 1];
        if (visit == NULL && (n.o->flags & RC_F_PIECE) != 0) piece_uncount(n.o, n.ty);
        walk_held(n.o, n.ty, outward_visit, &w);
    }
    for (size_t i = 0; i < a->texts_cap; i++) {
        if (a->texts[i] != NULL) outward_visit(&w, a->texts[i], &rt_str_type);
    }
}

/* The walk of a handle is the walk of its whole arena: what rt_check_unique
 * asks for. */
static void arena_walk(Obj *o, VisitFn visit, void *ctx) {
    arena_outward(rt_arena_of(o), visit, ctx);
}

/* `resource`: a constant can hold no arena. */
const TypeInfo rt_arena_type = { NULL, arena_walk, NULL, "Arena", NULL, NULL, NULL,
                                 &rt_arena_type, 0, 0, "Arena", NULL, 0, false, 0, NULL };
const TypeInfo rt_arena_ord_type = { NULL, arena_walk, NULL, "Arena", NULL, NULL, NULL,
                                     &rt_arena_type, 0, 0, "Arena", NULL, 0, true, 0, NULL };
const RtVt rt_arena_vt = { &rt_arena_type };
const RtVt rt_arena_ord_vt = { &rt_arena_ord_type };

/* Called by the release queue, so that an arena which ends because of this
 * one waits its turn instead of ending inside it. */
static void arena_end(RtArena *a) {
    a->ending = true;
    a->at = a->end;
    for (size_t i = a->nnotes; i > 0; i--) {
        RtTyped n = a->notes[i - 1];
        if (n.ty->destroy == NULL) continue;
        n.ty->destroy(n.o);
        if (a->count != 0) {
            rt_trap("object resurrected in its destructor: `drop` stored an object of its "
                    "arena somewhere that outlives it");
        }
    }
    arena_outward(a, NULL, NULL);
    HW_ONLY(hw_arena_gone(a);)
    RC_TRACK_FREE();
    RT_COUNT(free);
    free(a->notes);
    free(a->texts);
    /* The arena itself is in its first chunk, the last of the list. */
    for (RtChunk *c = a->chunks, *next; c != NULL; c = next) {
        next = c->next;
#ifdef RC_DEBUG
        memset(c, 0xDB, c->size);
#endif
        chunk_free(c);
    }
}

void rt_arena_last(RtArena *a) {
    if (a->ending) return;
    rc_release_queued(a->handle, a->ty);
}
