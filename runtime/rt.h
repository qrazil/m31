/* Runtime interface.
 *
 * Included by emitted code. Implementations live in rt.c and are compiled as
 * a SEPARATE translation unit -- see docs/ir-v0.md §7.1. That separation is
 * load-bearing, not stylistic: it is what keeps the C compiler from seeing a
 * free() whose argument is a static string literal object.
 *
 * The exceptions are inline here on purpose: checked arithmetic, the hot
 * accessors, and the refcount fast path (rc_inc, and rc_dec's decrement).
 * Arithmetic is the hottest thing in the language and a call per add would be
 * indefensible; the separate-TU rule exists only to hide static objects from
 * free(), and nothing inline here can reach free() -- rc_dec's release is the
 * out-of-line rc_dec_last.
 */
#ifndef RT_H
#define RT_H

#include <limits.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Whether this target's runtime links assembly kernels for `prim "c"`
 * declarations (docs/ffi-decision.md). The architectures listed here are
 * exactly those whose runtime/ctx_switch_<arch>.S #includes kernel files
 * (runtime/arch.sh selects it); a target not listed gets no call at all from
 * the emitted code: an `int` kernel answers -1 ("absent"), a `void` one traps,
 * and the library, which asks first, runs its m31 code. Defined before the
 * include so a test can force the absent path with -DRT_HAVE_KERNELS=0.
 *
 * Darwin is NOT listed unless -DRT_DARWIN_KERNELS is given, to the C compiler
 * and the assembler alike (ctx_switch_<arch>.S reads the same define): the
 * Mach-O spelling of the kernels has never run on a Mac, and the first macOS
 * CI round found it broken (docs/ffi-decision.md, "macOS"). Until a CI round
 * with the opt-in is green, macOS runs the m31 code. */
#ifndef RT_HAVE_KERNELS
#if (defined(__x86_64__) || defined(__amd64__) || defined(__aarch64__)) && \
    (!defined(__APPLE__) || defined(RT_DARWIN_KERNELS))
#define RT_HAVE_KERNELS 1
#else
#define RT_HAVE_KERNELS 0
#endif
#endif

/* The header word, eight bytes at the start of every object (struct Obj):
 *
 *   bits  0..31  count   references; bit 31 is the overflow bit
 *   bits 32..39  flags   RC_F_*, below
 *   bits 40..47  tag     an enum's variant; 0 for everything else
 *   bits 48..63  spare   an arena object's distance to its chunk (RtArena,
 *                        below), in units of 8 bytes, which is never 0;
 *                        on the heap two fields, RC_SPARE_*, below
 *
 * The parts are separate fields rather than shifts of one 64-bit word. Each
 * is read and written at its own width, so no load is ever wider than the
 * store before it (which would stall on every x86 and arm core), and the
 * test and the update are one instruction each, without a 64-bit mask. The
 * bit numbers above are what a little-endian machine, which every target
 * is, sees when it loads the whole word.
 *
 * THE COUNT is 31 bits with the overflow bit directly above them. A retain
 * that sets it traps (rt_count_overflow) in every build: 2^31 references
 * are 16 GB of slots, which a program can reach, and wrapping to zero would
 * free an object that is still in use.
 *
 * Counting tests RC_F_UNCOUNTED, one mask of three flags: */
#define RC_OVERFLOW (UINT32_C(1) << 31)

/* Static data, or a channel: never counted here and never freed by a
 * release. A channel's count is a separate atomic field (rt.c, rt_chan_new).
 * Always set together with RC_F_FROZEN: a module constant may not change. */
#define RC_F_IMMORTAL 0x01u
/* The object is in an arena, which holds one count for everything in it
 * (RtArena, below). Its own `rc` field is no count: bit 31 is always set, so
 * that it never reads as 1, bit 30 is RC_ARENA_NOTED and the rest is the
 * object's loop group. */
#define RC_F_ARENA 0x02u
#define RC_ARENA_MARK (UINT32_C(1) << 31)
#define RC_ARENA_NOTED (UINT32_C(1) << 30)
#define RC_ARENA_GROUP (RC_ARENA_NOTED - 1)
/* The object is in a stack frame (`stack(..)`, docs/reference.md §7.7) or in
 * a FlatList, whose items say RC_SPARE_ITEM as well. Nobody counts its
 * references: the compiler has checked that none outlives it, and writes its
 * end out (rt_stack_drop). Its `rc` is RC_STACK_LIVE, so that it never reads
 * as 1, and 0 once its block has ended in a -DRC_DEBUG build
 * (rt_stack_dead). The other bits of an item's `rc` lead to its list
 * (rt_flat_holder). */
#define RC_F_STACK 0x04u
#define RC_STACK_LIVE (UINT32_C(1) << 31)
#define RC_F_UNCOUNTED (RC_F_IMMORTAL | RC_F_ARENA | RC_F_STACK)

/* `spare` of an object on the heap is two fields, and whoever reads one of
 * them masks the other. In an arena object the whole of it is the distance,
 * so neither mask means anything there: test RC_F_ARENA first. */
#define RC_SPARE_SOURCE 0x00ffu /* where the block is from: 0 is glibc's malloc (runtime/alloc.h) */
#define RC_SPARE_GUEST  0x8000u /* an arena holds it, directly or through others of the heap */
#define RC_SPARE_ITEM   0x4000u /* an item of a FlatList: always with RC_F_STACK (struct Flat) */

/* A carrier calls this each time it finds nothing to run (runtime/alloc.c). */
void rt_mem_idle(void);
/* The monitor calls this every 5 ms, for the carriers that are busy. */
void rt_mem_remind(void);
/* A carrier asks for that when it starts, and has to end it before it returns:
 * its thread-locals may be gone before any code that runs later. */
void rt_mem_remind_me(bool on);
/* M31_MEMORY_RETURN_MS of the build, before rt_run_program. */
void rt_memory_return_default(uint32_t ms);

/* A piece of another object: it has no data of its own, points into the
 * object's, and holds a reference to it: of a str (struct StrPiece), a bytes
 * or a List (RtPieces). It is never cleared, and nothing may be changed
 * through a piece, so it is one of RC_F_LOCKED. */
#define RC_F_PIECE 0x08u

/* A frozen object: bound to a `const`, so nothing may change it again
 * (docs/const-decision.md). A retain or release carries on counting. */
#define RC_F_FROZEN 0x10u

/* Frozen by a `const` BLOCK, and so frozen only until that block ends
 * (rt_freeze_enter below). Always set together with RC_F_FROZEN, never
 * alone. What it adds is the difference between a freeze that will be undone
 * and one that will not, which is the one thing rt_snapshot has to know --
 * it may share a part frozen for good, and must copy a part that a block
 * froze and will thaw (docs/const-decision.md, "The third decision"). */
#define RC_F_HELD 0x20u

/* The runtime is in the middle of an operation on this collection that calls
 * back into the PROGRAM -- a `cmp` while sorting it, a `hash` or an `eq`
 * while probing it -- and is holding something the operation would
 * invalidate: a pointer to the element buffer, or a slot index. Changing the
 * collection from inside that callback is refused -- it is a bug in the
 * program, so it traps (docs/reentrancy-decision.md, reference §3.9).
 *
 * Two bits and not one so the trap can name the operation without a
 * thread-local to hold the reason, which nested operations would get wrong.
 *
 * An immortal object is never marked: it may be in read-only memory, and it
 * reads as frozen, so every mutation path already refuses it. */
#define RC_F_SORTING 0x40u
#define RC_F_PROBING 0x80u
#define RC_F_BUSY    (RC_F_SORTING | RC_F_PROBING)

/* The bits every mutation path tests: frozen, held by a `const` block, being
 * sorted or probed, or a piece. rt_check_mutable traps on any of them. */
#define RC_F_LOCKED (RC_F_FROZEN | RC_F_HELD | RC_F_BUSY | RC_F_PIECE)

/* Heap watch (docs/heap-watch-design.md) is compiled in only when the
 * program AND the runtime are built with -DRT_HEAPWATCH -- `./build.sh
 * --heapwatch`, or the flag on both cc lines. Without it, which is the
 * default, nothing of it is in the binary: no hook on an allocation, a
 * release or a store, and the count word is the count and the flags as
 * before. A program built with it
 * and a runtime built without fail to link (rt_hw_program); a program built
 * without it and a runtime built with it run as if heap watch were off. */
#ifndef RT_HEAPWATCH
#define RT_HEAPWATCH 0
#endif

#if RT_HEAPWATCH
/* A heap watch build adds one word to the header, `hw`: the object's type
 * record in the low 56 bits -- the record of the SITE that made it, for a
 * user type (TypeInfo, below) -- and heap watch's own byte above it
 * (runtime/heapwatch.c):
 *
 *     63    62       61..56   55..0
 *   [NOTE][SAMPLED][EPOCH 6][const TypeInfo *]
 *
 *   NOTE     its release has something to tell heap watch: it is sampled,
 *            counted by epoch close, or named by one of trace's edges.
 *            Every other object's release tests this bit and nothing else.
 *   SAMPLED  the ledger sampled this object when it was made: its site and
 *            birth minute are in heap watch's table of samples, and its
 *            release takes them out.
 *   EPOCH    which unit of work the object is counted against, when epoch
 *            close is on (M31_HEAPWATCH=full; 0 otherwise): 62 - depth for
 *            an object of an open epoch at `depth`, so an object that
 *            outlives more epochs has a HIGHER value and a store only has
 *            to compare two numbers (rt_hw_store below); 63 for one counted
 *            against none (made outside any task); 0 for one crossing
 *            between tasks. An immortal object is counted nowhere and has
 *            none of these bits: test RC_F_IMMORTAL first.
 *
 * A type record is static data of the program or the runtime, whose address
 * has no bits above 55 on any target. */
#define RT_HW_TY_MASK ((UINT64_C(1) << 56) - 1)
#define RC_EPOCH_SHIFT 56
#define RC_EPOCH (UINT64_C(63) << RC_EPOCH_SHIFT)
#define RC_EPOCH_NONE 63
#define RC_EPOCH_TRANSIT 0
#define RC_HW_SAMPLED (UINT64_C(1) << 62)
#define RC_HW_NOTE (UINT64_C(1) << 63)
/* The TypeInfo emitted code allocates a user type with: the site's own
 * record, which differs from the type's only in its `site` and `loc`. */
#define RT_HW_TI(site, type) (&(site))
/* The one a copy of `o` is allocated with: the original's site. */
#define RT_HW_COPY_TI(o, type) (rt_hw_ty(o))
#else
#define RT_HW_TI(site, type) (&(type))
#define RT_HW_COPY_TI(o, type) (&(type))
#endif

typedef struct Obj Obj;
typedef struct TypeInfo TypeInfo;

/* Called when a refcount reaches zero, BEFORE the block is freed, to release
 * whatever references the object holds. NULL means "holds none, just free" --
 * which is the common case and worth not paying a call for. Emitted code
 * generates one of these per user type that has reference-typed fields. */
typedef void (*DropFn)(Obj *);

/* Enumerate the references an object holds, for the transitive uniqueness
 * check at a thread boundary (rt_check_unique).
 *
 * A separate function from DropFn because the two differ: drop releases and
 * is allowed to free, walk only reports. NULL means the type holds no
 * references -- a string, or a struct of ints. Emitted code generates one per
 * user type that has reference-typed fields.
 *
 * An object does not say what it is (struct Obj below), so whoever reports a
 * reference says it: `ty` is the child's own type, and for an interface
 * value that of the object in it. */
typedef void (*VisitFn)(void *ctx, Obj *child, const TypeInfo *ty);
typedef void (*WalkFn)(Obj *o, VisitFn visit, void *ctx);

/* A vtable slot. Every entry is cast to its real signature at the call site,
 * which the compiler knows statically; only the indirection is dynamic. */
typedef void (*AnyFn)(void);

/* An interface value: an object, and the method table of its type. The table
 * is the only thing that says what the object is, so it goes wherever the
 * value goes: a field, a list's slot, a channel. Emitted code makes the pair
 * where a concrete type is given for an interface.
 *
 * A program's own tables begin with an RtVt and continue with its slots, one
 * per distinct interface method name in the program, NULL where the type has
 * no such method (src/back/emit_c/types.rs). The runtime reads only `ty`.
 * Its own types have no methods, and the tables below (rt_lst_ref_vt ..) no
 * slots: they are for an interface without methods, which every type
 * satisfies. */
typedef struct {
    const TypeInfo *ty;
} RtVt;

typedef struct {
    Obj        *o;     /* never NULL in a value the program can see */
    const RtVt *vt;
} RtIface;

/* An object and its type, where the runtime keeps a list of objects. */
typedef struct {
    Obj            *o;
    const TypeInfo *ty;
} RtTyped;

/* Per-type metadata, emitted once per concrete type. */
/* Copy one object for a `const` snapshot or a `clone` (rt.c, "copying"), in
 * two steps. With `n` NULL: allocate the copy with rt_copy_alloc, give it
 * the scalars, and return it. With `n` that copy: fill each reference field
 * with rt_copy_child. The runtime does the second step for every object of a
 * graph from one loop, so neither a loop in the graph nor its depth matters.
 * Emitted code generates one per user type; the runtime copies its own
 * collections itself, so theirs is NULL. `ctx` is the runtime's. */
typedef Obj *(*CopyFn)(Obj *o, void *ctx, Obj *n);

/* The three methods the RUNTIME itself calls on a user type, found by
 * reserved name the way `drop` above already is.
 *
 * `sort` needs an ordering and a Map keyed on a user type needs a hash and
 * an equality, and in all three cases the runtime is holding the collection,
 * which names its elements' TypeInfo, so a pointer stored here is everything
 * it is missing. They live in the TypeInfo rather than at fixed indices at
 * the head of the vtable (the shape docs/closures-decision.md
 * sketched) for two reasons: a field has a real prototype, so the C compiler
 * checks the signature at every call instead of a hard-coded slot number
 * having to agree between src/middle/lower.rs and this file; and a program with no
 * interfaces at all keeps its empty vtable.
 *
 * NULL when the type declares no such method. The compiler refuses any
 * program that would need one it has not got, so a NULL reaching a call here
 * is a compiler bug -- the runtime traps rather than jumping through it. */
typedef int64_t (*CmpFn)(Obj *a, Obj *b);  /* int  T.cmp(T other)  */
typedef int64_t (*HashFn)(Obj *o);         /* int  T.hash()        */
typedef bool (*EqFn)(Obj *a, Obj *b);      /* bool T.eq(T other)   */

/* One reference field of a user type, for heap watch's trace: the name a
 * report prints for the slot at `offset` in an object (`Session.conn`).
 * An enum's payload slots of different variants share offsets, so each of
 * its entries also names the variant's tag, which the reader compares with
 * the object's own; -1 on a struct's field. */
typedef struct {
    const char *name;
    uint32_t    offset;
    int32_t     tag;
} RtField;

struct TypeInfo {
    DropFn       drop;
    WalkFn       walk;
    CopyFn       copy;
    /* The type's name as the program spells it, if the type declares a
     * destructor -- it owns a resource -- and NULL otherwise. A value that
     * owns a resource can be neither frozen nor copied, so rt_snapshot traps
     * on one, naming it; the compiler refuses the cases it can see
     * (docs/destructors-decision.md, "A resource cannot be copied"). The
     * runtime's own types never own one. */
    const char  *resource;
    /* The reserved-name methods, or NULL. See the typedefs above. */
    CmpFn        cmp;
    HashFn       hash;
    EqFn         eq;
    /* Heap watch (docs/heap-watch-design.md, "The ledger"); read only in a
     * heap watch build, and static data otherwise. In that build every
     * allocation site of a user type has a TypeInfo of its own: a copy of
     * the type's, with the same functions, plus where it was
     * made -- so an object of a user type may have a record (rt_hw_ty) that is not
     * its type's own. Nothing compares a user type's record by address
     * (the runtime's own types, which it does compare, are never copied).
     * `canon` points at the type's own record; a canonical record points at
     * itself.
     *
     * `site` is the ledger slot this record's objects are counted in, 0 on
     * a canonical record. `loc` is the index of the source line in the
     * program's table (rt_hw_program) on a site's record; on the record of
     * one of the runtime's own types it is that type's column in the table
     * of sites rt_alloc counts it in, by the line the program is at
     * (rt_hw_at). `name` is the type as the program spells it, and
     * `fields` its reference fields, for trace. */
    const struct TypeInfo *canon;
    uint32_t     site;
    uint32_t     loc;
    const char  *name;
    const RtField *fields;
    uint32_t     nfields;
    /* Releasing such an object may run a destructor, its own or one of
     * something it holds: it goes through the queue, which keeps the order
     * (rt.c, "releasing a graph"; src/middle/ordered.rs). */
    bool         ordered;
    /* The loop group of a user type (src/middle/type_loops.rs): types with
     * the same number lead back to each other. 0 for a type that does not
     * lead back to itself, and for all of the runtime's own types. */
    uint32_t     group;
    /* The destructor alone, without releasing what the object holds: an
     * arena runs all of its destructors before it releases anything. */
    DropFn       destroy;
};

/* Every heap object starts with this: the header word described at
 * RC_OVERFLOW above, and nothing else. It does not say what the object is.
 * Whoever holds a reference knows: the compiler by the static type, a
 * collection by its element's TypeInfo (`elem` in Arr and Lst, `key_ty` and
 * `val_ty` in Map), an interface value by its method table. So every
 * function that may release, walk or copy an object takes its type as well.
 *
 * An enum with exactly one payload-free variant has no object for it: that
 * variant is NULL (`TypeDef::null_variant`, src/middle/ir.rs). rc_inc and
 * rc_dec do not test for it -- emitted code does, for those types and no
 * others -- but everything else here that is given a value accepts it.
 *
 * A heap watch build keeps the type in `hw`, and one that is also built with
 * -DRC_DEBUG checks it against the type each release was given
 * (RT_CHECK_TY). */
struct Obj {
    uint32_t rc;
    uint8_t  flags;
    uint8_t  tag;      /* an enum's variant; RT_TAG_LIST on a List */
    uint16_t spare;
#if RT_HEAPWATCH
    uint64_t hw;
#endif
};

/* The header of a static object, as an initialiser. */
#if RT_HEAPWATCH
#define RT_STATIC_HDR(tag, ti) { 0, RC_F_IMMORTAL | RC_F_FROZEN, (tag), 0, (uint64_t)(uintptr_t)(ti) }

/* The type record an object was allocated with. */
static inline const TypeInfo *rt_hw_ty(const Obj *o) {
    return (const TypeInfo *)(uintptr_t)(o->hw & RT_HW_TY_MASK);
}
#else
#define RT_STATIC_HDR(tag, ti) { 0, RC_F_IMMORTAL | RC_F_FROZEN, (tag), 0 }
#endif

/* The header of an object in a stack frame. */
#if RT_HEAPWATCH
#define RT_STACK_HDR(ti) ((Obj){ .rc = RC_STACK_LIVE, .flags = RC_F_STACK, .hw = (uint64_t)(uintptr_t)(ti) })
#else
#define RT_STACK_HDR(ti) ((Obj){ .rc = RC_STACK_LIVE, .flags = RC_F_STACK })
#endif

/* `o` really is a `type`: the check that emitted code and the runtime pass
 * the right record around, in a build that has both of them to compare. */
#if RT_HEAPWATCH && defined(RC_DEBUG)
__attribute__((cold)) _Noreturn void rt_ty_trap(const TypeInfo *is, const TypeInfo *said);
#define RT_CHECK_TY(o, type)                                                        \
    do {                                                                            \
        if (rt_hw_ty(o)->canon != (type)->canon) rt_ty_trap(rt_hw_ty(o), (type));   \
    } while (0)
#else
#define RT_CHECK_TY(o, type) ((void)0)
#endif

/* A destructor body runs at a count of 1 and must leave it there; the
 * emitted drop function sets and checks the count through these
 * (src/back/emit_c/types.rs). What is in a frame or in a FlatList has no
 * count, and the compiler refuses a type whose destructor keeps `this`. */
#define rt_rc_set_count(o, n)                                       \
    do {                                                            \
        if (((o)->flags & RC_F_STACK) == 0) (o)->rc = (n);          \
    } while (0)
#define rt_rc_count(o) (((o)->flags & RC_F_STACK) != 0 ? 1u : (o)->rc)

/* Strings carry no methods and need no drop. */
extern const TypeInfo rt_str_type;

/* A string is allocated as one block -- header, then bytes -- with `data`
 * pointing just past the struct. One malloc, one free, good locality. A
 * literal is static storage with RT_STATIC_HDR and `data` pointing at a C
 * string constant, so it is never freed and needs no drop.
 *
 * What `substr`, `split` and `trim` give back is a piece: `data` points into
 * another string's bytes, and the object is a StrPiece, RC_F_PIECE set.
 *
 * `data[len]` can always be read. It is a NUL in a string with bytes of its
 * own, and in a piece whatever follows it in the source, so a place that
 * wants a C string asks for one (rt.c, cstr). */
typedef struct {
    Obj         hdr;
    int64_t     len;
    const char *data;
} Str;

/* `owner` is the string the bytes belong to, never itself a piece, and the
 * piece holds one reference to it. */
typedef struct {
    Str  str;
    Obj *owner;
} StrPiece;

/* The element and size accessors below are forced inline. Each is a few
 * instructions, but once rc_inc and rc_dec became inline too, gcc's inline
 * budget ran out in large functions (sha1 and sha256 run_blocks, AES,
 * chacha20, field25519) and it called rt_bytes_get, rt_index_get and
 * rt_check_mutable out of line there. They are never worth a call, so the
 * choice is not left to the budget (bench/json/results/jf1.md, "Fix
 * round"). */
#define RT_ACCESSOR static inline __attribute__((always_inline))

/* Retain and release (docs/ir-v0.md §7.1). The fast path is inline, here:
 * the immortal test and the count update, nothing else. Everything that can
 * free -- the last reference going, the drop function, the release queue,
 * the busy trap -- is rc_release_last (or, under -DRC_DEBUG, rc_dec_last),
 * out of line in rt.c. That split is
 * load-bearing: an inline path that reaches free() lets gcc see a free of a
 * static literal object and warn -Wfree-nonheap-object (gates.sh "runtime
 * stays separate TU" checks it).
 *
 * Emitted code still says rc_inc/rc_dec and nothing else, so whether they
 * are atomic stays a choice made here, not in any backend.
 *
 * Both test RC_F_UNCOUNTED first, marked unlikely: an object that is not
 * counted here is left alone. rc_dec then decrements in place, and when the
 * count reaches zero rc_release_last releases the object. rc_inc traps when
 * its count reaches the overflow bit.
 * This is JF1's shape. perf/c-parity's F2 read the word once and called
 * rt.c at a count of one; after the merge that measured 3-10% slower on
 * the JSON traverse walk. Going back to this shape moved the parity
 * workloads by placement noise only (bench/json/results/jm.md). Under -DRC_DEBUG
 * rc_dec keeps F2's test instead and calls rc_dec_last, which asserts that
 * no decrement goes below zero.
 *
 * A channel is the one immortal object with a real count: its header says
 * RC_F_IMMORTAL and its count is a separate atomic field of the Chan. These
 * two leave it alone; whoever counts a channel calls rt_chan_retain and
 * rt_chan_release instead (rt.c, out of line: the last release frees).
 * Emitted code knows by the static type, the runtime by a collection's
 * element type.
 *
 * rc_dec is given the type of the object, for the release that may follow.
 *
 * -DRT_COUNT_OPS counts every call, the immortal early return included
 * (runtime/rc_debug.h), through one out-of-line call: the counters live in
 * rt.c, and the counted build is never timed. */
extern const TypeInfo rt_chan_type;
void rt_chan_retain(Obj *o);
void rt_chan_release(Obj *o);
/* At most one reference is left: check, decrement, release at zero (rt.c,
 * the -DRC_DEBUG path). */
void rc_dec_last(Obj *o, const TypeInfo *ty);
/* The count of `o` has just reached zero: release it (rt.c). */
void rc_release_last(Obj *o, const TypeInfo *ty);
#ifdef RT_COUNT_OPS
void rt_count_rc(bool dec);
#define RT_COUNT_RC(dec) rt_count_rc(dec)
#else
#define RT_COUNT_RC(dec) ((void)0)
#endif

/* A count reached the overflow bit. */
__attribute__((cold)) _Noreturn void rt_count_overflow(void);

/* --- arenas -------------------------------------------------------------
 *
 * runtime/arena.c, docs/reference.md §7.6. An arena is a list of chunks. An
 * object in it has the ordinary header with RC_F_ARENA set, and `spare` says
 * how far back its chunk begins, so the arena of an object is two loads away
 * and needs no alignment.
 *
 * The arena has ONE count: the references from outside to anything in it. A
 * reference a local, a heap object or another arena holds is counted like
 * any other, through rc_inc and rc_dec, which find the arena. A link between
 * two objects of the same arena is not counted: whoever stores a reference
 * into an object calls rt_arena_hold after it, which takes the count back,
 * and rt_arena_unhold before such a reference leaves the slot again.
 *
 * The program's `Arena` is an object of its own arena, the first one, so a
 * handle is counted like a reference to any other object in it. */
typedef struct RtChunk RtChunk;
typedef struct RtArena RtArena;

struct RtChunk {
    RtArena *arena;
    RtChunk *next;
    RtChunk *prev;
    size_t   size;     /* of the whole chunk */
};

struct RtArena {
    uint64_t count;    /* references from outside */
    char    *at;       /* the free part of `chunks`, the newest chunk */
    char    *end;
    RtChunk *chunks;
    Obj     *handle;
    const TypeInfo *ty; /* of the handle: rt_arena_type or rt_arena_ord_type */
    /* The release list: every object that has a destructor or has ever held
     * a reference that points out of the arena, once, oldest first. */
    RtTyped *notes;
    size_t   nnotes, notes_cap;
    /* The strings that pieces in this arena point into, each held once: a
     * table with open addressing, and the last one that was asked for. */
    Obj    **texts;
    size_t   ntexts, texts_cap;
    Obj     *last_text;
    size_t   bytes;    /* of all chunks */
    size_t   outgrown; /* of buffers that a larger one has replaced */
    bool     ending;
    /* An arena leads only to arenas of a lower rank (arena.c, "pointing out"). */
    int64_t  rank;
#if RT_HEAPWATCH
    /* What the ledger was last told (heapwatch.c, "arenas"). */
    int64_t  seen_bytes, seen_outgrown, seen_reachable;
    int64_t  measure_at;
#endif
};

/* Where a new object goes. `arena` is the handle, or NULL for the heap, and
 * `group` the object's loop group (TypeInfo.group; the compiler knows it for
 * a collection too). */
typedef struct {
    Obj     *arena;
    uint32_t group;
} RtPlace; /* or `arena` is an object's own place in a frame, its header written */
#define RT_HEAP ((RtPlace){ NULL, 0 })

extern const TypeInfo rt_arena_type, rt_arena_ord_type;
extern const RtVt rt_arena_vt, rt_arena_ord_vt;

/* Through a number: where `o` turns out to be one static object, which the
 * caller's test of the flag has ruled out, a C compiler warns about a pointer
 * to before it. */
static inline RtArena *rt_arena_of(const Obj *o) {
    return ((const RtChunk *)((uintptr_t)o - (uintptr_t)o->spare * 8))->arena;
}

Obj *rt_arena_new(uint32_t group, const TypeInfo *ty);
Obj *rt_arena_alloc_slow(RtArena *a, size_t size, const TypeInfo *ty, uint32_t group);
/* The count has reached zero. */
void rt_arena_last(RtArena *a);
/* `h`, in an arena or held by one, now holds `c`, which is not in the same
 * arena. */
void rt_arena_points_out(Obj *h, const TypeInfo *hty, Obj *c, const TypeInfo *cty);
/* Note an object with a destructor (`notes`, above). */
void rt_arena_note(RtArena *a, Obj *o, const TypeInfo *ty);

/* `size` bytes of object in the arena of `arena`, its handle; the caller has
 * a reference to it, and fills in the rest. */
static inline Obj *rt_arena_alloc(Obj *arena, size_t size, const TypeInfo *ty, uint32_t group) {
    RtArena *a = rt_arena_of(arena);
    size = (size + 7) & ~(size_t)7;
    if (RT_HEAPWATCH || __builtin_expect((size_t)(a->end - a->at) < size, 0)) {
        return rt_arena_alloc_slow(a, size, ty, group);
    }
    Obj *o = (Obj *)(void *)a->at;
    a->at += size;
    *o = (Obj){ .rc = RC_ARENA_MARK | group, .flags = RC_F_ARENA,
                .spare = (uint16_t)((size_t)((char *)o - (char *)a->chunks) / 8) };
    a->count++;
    if (ty->destroy != NULL) rt_arena_note(a, o, ty);
    return o;
}

/* The FlatList that `o`, one of its items, is in. In front of the items is
 * the address of the list, and the item says how far back that is. */
static inline Obj *rt_flat_holder(const Obj *o) {
    size_t back = (size_t)(o->rc & ~RC_STACK_LIVE) * 8;
    return *(Obj *const *)(const void *)((const char *)o - back);
}

/* Whether `o` is an item of a FlatList. An arena object uses `spare` for
 * something else. */
static inline bool rt_flat_is_item(const Obj *o) {
    return (o->flags & RC_F_STACK) != 0 && (o->spare & RC_SPARE_ITEM) != 0;
}

/* A program without an arena says so before it includes this header
 * (src/back/emit_c/mod.rs), and has none of it in its own code. */
#ifdef RT_NO_ARENA
#define RT_ARENA_RETAIN(o) ((void)0)
#define RT_ARENA_RELEASE(o) ((void)0)
#define rt_arena_hold(h, hty, c, cty) ((void)(h), (void)(hty), (void)(c), (void)(cty))
#define rt_arena_unhold(h, c) ((void)(h), (void)(c))
#else
/* A heap watch build also counts the references from outside to each object,
 * in the word in front of it (arena.c, RtArenaWord). Out of line, because gcc
 * warns about that word where it inlines this for a static object, which has
 * none and never gets here. */
#if RT_HEAPWATCH
void rt_arena_outside(Obj *o, int n);
#define RT_ARENA_OUTSIDE(o, n) rt_arena_outside(o, n)
#else
#define RT_ARENA_OUTSIDE(o, n) ((void)0)
#endif
#define RT_ARENA_RETAIN(o)                                             \
    do {                                                               \
        if (((o)->flags & RC_F_ARENA) != 0) {                          \
            rt_arena_of(o)->count++;                                   \
            RT_ARENA_OUTSIDE(o, 1);                                    \
        }                                                              \
    } while (0)
#define RT_ARENA_RELEASE(o)                                            \
    do {                                                               \
        if (((o)->flags & RC_F_ARENA) != 0) {                          \
            RtArena *arena_ = rt_arena_of(o);                          \
            RT_ARENA_OUTSIDE(o, -1);                                   \
            if (--arena_->count == 0) rt_arena_last(arena_);           \
        }                                                              \
    } while (0)

/* Whether a store into `h` concerns an arena: it is in one, or held by one. */
static inline bool rt_arena_watches(const Obj *h) {
    return ((h->flags & RC_F_ARENA) | (h->spare & RC_SPARE_GUEST)) != 0;
}

/* For an item of a FlatList, it is the list that is in an arena or not. */
extern const TypeInfo rt_flat_type;

/* A counted reference to `c` has just gone into a slot of `h`. Inside one
 * arena the count is taken back. Nothing to do for an `h` on the heap that
 * no arena holds. */
static inline void rt_arena_hold(Obj *h, const TypeInfo *hty, Obj *c, const TypeInfo *cty) {
    if (c == NULL) return;
    if (__builtin_expect(rt_flat_is_item(h), 0)) {
        h = rt_flat_holder(h);
        hty = &rt_flat_type;
    }
    if (!rt_arena_watches(h)) return;
    if ((h->flags & c->flags & RC_F_ARENA) != 0) {
        RtArena *a = rt_arena_of(h);
        if (a == rt_arena_of(c)) {
            a->count--;
            RT_ARENA_OUTSIDE(c, -1);
            return;
        }
    }
    rt_arena_points_out(h, hty, c, cty);
}

/* A reference to `c` is about to leave a slot of `h`, and whoever gets it
 * will release it: inside one arena it has to be counted for that. */
static inline void rt_arena_unhold(Obj *h, Obj *c) {
    if (c == NULL || (c->flags & RC_F_ARENA) == 0) return;
    if (__builtin_expect(rt_flat_is_item(h), 0)) h = rt_flat_holder(h);
    if ((h->flags & RC_F_ARENA) == 0) return;
    RtArena *a = rt_arena_of(h);
    if (a == rt_arena_of(c)) {
        a->count++;
        RT_ARENA_OUTSIDE(c, 1);
    }
}
#endif

#ifdef RC_DEBUG
__attribute__((cold)) _Noreturn void rt_stack_gone_trap(void);
#define RT_STACK_ALIVE(o)                                                          \
    do {                                                                           \
        if (((o)->flags & RC_F_STACK) != 0 && (o)->rc == 0) rt_stack_gone_trap();  \
    } while (0)
#else
#define RT_STACK_ALIVE(o) ((void)0)
#endif

static inline void rc_inc(Obj *o) {
    RT_COUNT_RC(false);
    if (__builtin_expect((o->flags & RC_F_UNCOUNTED) != 0, 0)) {
        RT_STACK_ALIVE(o);
        RT_ARENA_RETAIN(o);
        return;
    }
    if (__builtin_expect((++o->rc & RC_OVERFLOW) != 0, 0)) rt_count_overflow();
}

static inline void rc_dec(Obj *o, const TypeInfo *ty) {
    RT_COUNT_RC(true);
    RT_CHECK_TY(o, ty);
    if (__builtin_expect((o->flags & RC_F_UNCOUNTED) != 0, 0)) {
        RT_STACK_ALIVE(o);
        RT_ARENA_RELEASE(o);
        return;
    }
#ifdef RC_DEBUG
    if (o->rc > 1) {
        o->rc--;
        return;
    }
    rc_dec_last(o, ty);
#else
    if (__builtin_expect(--o->rc == 0, 0)) rc_release_last(o, ty);
#endif
}

/* The end of an object in a stack frame: what it holds is released, in the
 * order rc_dec would have released it. Its own memory goes with the frame.
 * For a collection, a copied enum and what a function may have built in the
 * place its caller gave; what another struct holds the compiler releases
 * itself. */
void rt_stack_drop(Obj *o, const TypeInfo *ty);

/* An object in a stack frame that is not to change any more. */
static inline void rt_stack_freeze(Obj *o) {
    o->flags |= RC_F_FROZEN;
}

/* The block of an object in a frame has ended. Nothing looks at its `size`
 * bytes again; a -DRC_DEBUG build makes sure that somebody who does is found. */
#ifdef RC_DEBUG
void rt_stack_dead(Obj *o, size_t size);
#else
#define rt_stack_dead(o, size) ((void)(o), (void)(size))
#endif

/* How deep objects free each other directly before the rest goes to the
 * queue. Data decides how long a chain is, and everything here has to fit in
 * the guard below a green thread's stack (runtime/greenthread.h,
 * RT_STACK_GUARD): a release checks no stack. One level is at most a
 * collection's drop function and two helpers. */
#define RT_FREE_DEPTH 16
extern _Thread_local int rt_free_depth;

/* Give back the memory of `o`, which holds nothing any more (rt.c). */
void rc_free(Obj *o);
/* Release `o`, whose count is zero, in its turn (rt.c). */
void rc_release_queued(Obj *o, const TypeInfo *ty);

/* Around the drop function of an object that is freed directly. When the
 * first says false, the queue has taken the object. */
static inline bool rt_free_enter(Obj *o, const TypeInfo *ty) {
    if (__builtin_expect(rt_free_depth >= RT_FREE_DEPTH, 0)) {
        rc_release_queued(o, ty);
        return false;
    }
    rt_free_depth++;
    return true;
}

static inline void rt_free_leave(Obj *o) {
    rt_free_depth--;
    rc_free(o);
}

/* rc_dec for a type of the program that is not `ordered`: `release` is the
 * type's own function, called directly instead of through the TypeInfo. */
static inline void rc_dec_to(Obj *o, const TypeInfo *ty, void (*release)(Obj *)) {
    RT_COUNT_RC(true);
    RT_CHECK_TY(o, ty);
    (void)ty;
    if (__builtin_expect((o->flags & RC_F_UNCOUNTED) != 0, 0)) {
        RT_STACK_ALIVE(o);
        RT_ARENA_RELEASE(o);
        return;
    }
#ifdef RC_DEBUG
    if (o->rc == 0) rc_dec_last(o, ty); /* says what is wrong */
#endif
    if (__builtin_expect(--o->rc == 0, 0)) release(o);
}

/* The same for an interface value, which may hold a channel: every type
 * satisfies an interface without methods. A channel is never counted in its
 * header, so the test for one is behind that flag and off the usual path. */
static inline void rt_iface_retain(RtIface v) {
    if (__builtin_expect((v.o->flags & RC_F_IMMORTAL) != 0, 0) && v.vt->ty == &rt_chan_type) {
        rt_chan_retain(v.o);
        return;
    }
    rc_inc(v.o);
}

static inline void rt_iface_release(RtIface v) {
    if (__builtin_expect((v.o->flags & RC_F_IMMORTAL) != 0, 0) && v.vt->ty == &rt_chan_type) {
        rt_chan_release(v.o);
        return;
    }
    rc_dec(v.o, v.vt->ty);
}

/* The queue `rc_dec` releases a graph with, saved across a destructor's body
 * (runtime/rt.c, "a destructor's body is top-level code"). Emitted code
 * declares one beside the destructor call and passes it to the two functions
 * below; no field of it means anything outside rt.c. */
typedef struct {
    RtTyped *q;
    size_t cap;
    size_t head;
    size_t tail;
    bool   releasing;
    int    depth;
} RcDrain;

/* Around the call to a user `drop` body, and nothing else. Between them the
 * program's own code runs, and it must behave exactly as it does at the top
 * level: what it drops is released there and then, not queued until the walk
 * that is releasing this object finishes. */
void rt_drop_enter(RcDrain *save);
void rt_drop_leave(RcDrain *save);

/* A `const` binding takes a frozen snapshot of its value
 * (docs/const-decision.md). Takes the caller's +1 on `o` and returns a +1 on
 * a value equal to it, frozen for good:
 *   - already frozen for good (or immortal, or a str): `o` itself;
 *   - reachable from nothing but `o` -- a literal, a fresh construction, a
 *     call's result nobody else holds: `o`, frozen in place, no copy;
 *   - otherwise: a deep copy of `o`, frozen, and `o` released. The original
 *     stays mutable and later changes to it do not reach the snapshot.
 * Parts frozen for good, and every str, are shared rather than copied: they
 * cannot change. A part a `const` block froze (RC_F_HELD) is copied like a
 * mutable one, because it thaws when the block ends. */
Obj *rt_snapshot(Obj *o, const TypeInfo *ty);
/* The same for a new object of a `const type` made in an arena: the frozen
 * copy of everything in it that can change is in that arena too. */
Obj *rt_snapshot_in(RtPlace at, Obj *o, const TypeInfo *ty);

/* `clone(x)` of a struct or an enum in a program with arenas: a second
 * object that holds the same references, except that what leads back to its
 * type (TypeInfo.group) is copied with it. Such a copy is in an arena of its
 * own, or in the given one; any other is on the heap, or in the given one.
 * rt_clone_in also takes every other type that has a `clone`. */
Obj *rt_clone(Obj *o, const TypeInfo *ty);
Obj *rt_clone_in(RtPlace at, Obj *o, const TypeInfo *ty);

/* For emitted CopyFns only -- see CopyFn above. rt_copy_child returns a +1
 * on the child's copy (or on the child itself, where it is shared). */
Obj *rt_copy_alloc(void *ctx, Obj *o, size_t size, const TypeInfo *ty);
Obj *rt_copy_child(void *ctx, Obj *child, const TypeInfo *ty);

/* Cold as well as _Noreturn: without it gcc counted the call against the
 * size of every function that stores a field, and stopped inlining small
 * methods -- a 70% slowdown on a store-heavy loop, measured, that was the
 * lost inlining and not the check. Takes the flags and picks the
 * message from it: read through a `const` view, frozen, being sorted, being
 * probed. */
__attribute__((cold)) _Noreturn void rt_frozen_trap(unsigned flags);

/* Every path that changes an object checks this first: the runtime's own
 * collection and bytes mutators, and the compiler before every field store
 * that is not initialising a new object. It is what catches a change the
 * compiler cannot see -- a frozen value reached through a parameter, since
 * there is no read-only parameter type -- and a change made from inside a
 * `cmp`, `hash` or `eq` the runtime is in the middle of calling (RC_F_BUSY).
 *
 * One test covers both, because both are bits of the same word: the guard
 * costs the reentrancy check nothing over the frozen check that was already
 * here.
 *
 * Inline, because a field store is one instruction and a call per store
 * would dominate it; the trap itself is out of line and cold. */
RT_ACCESSOR void rt_check_mutable(Obj *o) {
    if (__builtin_expect((o->flags & RC_F_LOCKED) != 0, 0)) rt_frozen_trap(o->flags);
}

/* Whether rt_check_mutable(o) would pass, without trapping: asked once
 * before a loop that cannot change the answer, so a copy of the loop
 * without the per-store check can run (src/middle/unswitch.rs). */
RT_ACCESSOR bool rt_is_mutable(Obj *o) {
    return (o->flags & RC_F_LOCKED) == 0;
}

/* A `const` BLOCK's runtime half (docs/const-decision.md, "`const` is also a
 * block" and "The third decision"): freeze `o` and everything reachable from
 * it for a lexical region rather than for good. Every object this freezes
 * gets RC_F_FROZEN and RC_F_HELD, so rt_check_mutable traps on a change to any
 * of them, at any depth, and rt_snapshot knows not to share them.
 *
 * The walk stops at an object that is already frozen -- for good, or by an
 * enclosing block -- because whatever froze it froze everything it reaches
 * too: every freeze is deep. That also makes the flag the walk's visited
 * mark, so a cycle ends without a table of its own. The cost is a walk of
 * the part of the graph that was not frozen yet, at entry and again at exit;
 * a value that arrives frozen costs one test.
 *
 * rt_freeze_enter returns what rt_freeze_leave needs to undo exactly this
 * freeze and nothing else -- "restore, don't unconditionally clear": 0 when
 * it froze nothing (`o` arrived frozen, or is a str, which is immutable
 * anyway), 1 when it froze `o` alone (a leaf: a List<int>, a bytes, a type
 * with no reference fields), and otherwise the address of the list of the
 * objects it froze. The compiler emits one call per named value on entry to
 * the block and passes what it returned straight to rt_freeze_leave on
 * every path out -- normal fall-through, `return`, `break`, `continue`, and
 * `?` propagation -- which thaws exactly those objects and frees the list.
 * An object an outer block or a snapshot froze before this one is not in it,
 * so it stays frozen. Nothing calls this pair for a trap: nothing runs after
 * one, so nothing depends on the flag.
 *
 * The list holds no reference: every object in it is reachable from `o`
 * through objects the block froze, so none of them can be dropped before the
 * block ends, and `o` is held by the local or parameter the block names. */
int64_t rt_freeze_enter(Obj *o, const TypeInfo *ty);
void rt_freeze_leave(Obj *o, int64_t took);

/* Allocate `size` bytes of object, refcount 1, with the given drop function
 * (NULL if the type holds no references). The header is initialised; the
 * caller fills in the rest. */
Obj *rt_alloc(size_t size, const TypeInfo *ty);

/* Allocate an object that is never freed. It is NOT counted by the refcount
 * invariant, because an object that can never be released is not a leak. */
Obj *rt_alloc_immortal(size_t size, const TypeInfo *ty);

/* A `str`'s length in bytes. Inline: a scanner asks for it once per call,
 * and the call cost more than the load. */
RT_ACCESSOR int64_t rt_len(Obj *o) {
    return ((const Str *)o)->len;
}

Obj    *rt_concat(Obj *a, Obj *b);
bool    rt_str_eq(Obj *a, Obj *b);

void rt_print(int64_t v);
void rt_print_bool(bool v);
void rt_print_str(Obj *o);

/* The seam for `lib/io.m31` and `lib/fs.m31`: one sys-layer call each
 * (runtime/sys.h), returning its value or -errno unchanged. A primitive
 * returns only what the runtime can build without the compiler's help: a
 * scalar, a str, an element pushed onto a collection the caller passed in,
 * or bytes written in place inside a range of a `bytes` the caller passed
 * in, checked here. It never builds an `Option` or a `Result` -- their
 * layout and TypeInfo belong to the compiler -- so the library builds its
 * own error type from the errno, in source where the mapping can be read. */
int64_t rt_open(Obj *path, int64_t flags, int64_t mode);         /* fd */
int64_t rt_read(int64_t fd, Obj *buf, int64_t off, int64_t n);   /* bytes read, 0 at end */
/* Reads into a per-carrier scratch buffer the compiler never sees, then
 * fills `out` -- a caller-passed, normally empty `bytes` -- with exactly
 * the bytes that arrived; `out` is a collection the caller passed in, same
 * as rt_fstat's `out` below, just grown and filled in one call instead of
 * one push at a time. `out` is untouched when r <= 0 (EAGAIN/EINTR/error). */
int64_t rt_read_chunk(int64_t fd, int64_t max_n, Obj *out);      /* bytes read, 0 at end */
int64_t rt_write(int64_t fd, Obj *buf, int64_t off, int64_t n);  /* bytes written */
int64_t rt_write_str(int64_t fd, Obj *s, int64_t off, int64_t n);
int64_t rt_close(int64_t fd);
int64_t rt_seek(int64_t fd, int64_t off, int64_t whence);        /* new offset */
int64_t rt_fsync(int64_t fd);                                    /* 0 */
int64_t rt_fstat(int64_t fd, Obj *out);           /* pushes size, mode, mtime_ns */
int64_t rt_stat(Obj *path, bool follow, Obj *out);/* the same, by name */
int64_t rt_mkdir(Obj *path, int64_t mode);
int64_t rt_unlink(Obj *path);
int64_t rt_rmdir(Obj *path);
int64_t rt_rename(Obj *from, Obj *to);
int64_t rt_symlink(Obj *target, Obj *path);
int64_t rt_listdir(Obj *path, Obj *buf);          /* bytes the listing needs */
int64_t rt_readlink(Obj *path, Obj *buf);         /* bytes of the target written, or -errno */
int64_t rt_getcwd(Obj *buf);                      /* length of the current directory's path, or -errno */
/* Writes out what `print` has buffered. lib/io.m31 calls it before writing
 * to descriptor 1 or 2 itself, so the two paths to one stream land in the
 * order the program wrote them. */
void    rt_out_flush(void);

/* ---- process primitives: lib/os.m31, lib/date.m31, lib/random.m31 ------ */
/* Raw facts about the process and nothing more: the command line, one
 * environment variable, the exit status, the wall clock, the kernel's
 * randomness. Everything built on them -- Option, Result, calendars,
 * rejection sampling -- is language source. */
void    rt_args_init(int argc, char **argv);   /* called by the emitted main */
void    rt_args(Obj *out);                      /* pushes every argv[i] as bytes, argv[0] first */
int64_t rt_env(Obj *name, Obj *out);            /* 1 pushed the value as bytes, 0 unset */
void    rt_env_map(Obj *out);                   /* pushes name, value, name, value ... */
_Noreturn void rt_exit(int64_t code);           /* flushes stdout, then exit(code) */
int64_t rt_proc_start(Obj *argv);               /* pid, or -errno; argv is a List<str> */
int64_t rt_proc_wait(int64_t pid);              /* sys.h's encoded status, or -errno */
/* env_list is a List<str> of NAME=value used when has_env; cwd "" inherits;
 * a descriptor of -1 inherits (sys.h, sys_proc_start_fds). */
int64_t rt_proc_start_fds(Obj *argv, Obj *env_list, int64_t has_env, Obj *cwd,
                          int64_t stdin_fd, int64_t stdout_fd, int64_t stderr_fd);
int64_t rt_proc_start_pty(Obj *argv, Obj *env_list, int64_t has_env, Obj *cwd, Obj *slave_path);
int64_t rt_pty_open(Obj *out, Obj *path);       /* pushes the master; the slave's name into path */
int64_t rt_set_winsize(int64_t fd, int64_t rows, int64_t cols);
int64_t rt_pipe(Obj *out);                      /* pushes read end, write end; 0 or -errno */
int64_t rt_kill(int64_t pid, int64_t sig);      /* 0 or -errno */
int64_t rt_clock_monotonic(void);               /* nanoseconds, monotonic */
_Noreturn void rt_panic(Obj *msg);              /* rt_trap with a str message */
void    rt_clock(Obj *out);                     /* pushes seconds, then nanoseconds */
int64_t rt_entropy(int64_t n, Obj *out);        /* pushes n octets; 0, or errno */
/* ---- end process primitives ------------------------------------------- */

/* ---- net primitives: lib/net.m31 --------------------------------------- */
/* The socket seam, to the list docs/sys-layer.md §9 designed. One sys-layer
 * call each, its value or -errno passed through, and nothing decided here:
 * lib/net.m31 holds the address parser and printer, the retry loops,
 * SO_REUSEADDR's default and the errno mapping.
 *
 * An IP address crosses as (family, port, 16 bytes) rather than as a struct,
 * because a prim deals only in scalars, a str, and what it pushes onto or
 * writes into a collection it was handed. The 16 bytes are in WIRE order --
 * 127.0.0.1 is {127,0,0,1} -- and the port is a plain integer that the sys
 * layer byte-swaps, so nothing above this line ever calls htons.
 *
 * Reading, writing and closing a socket are missing on purpose: a socket is
 * a descriptor, so rt_read, rt_write and rt_close above already work on it. */
int64_t rt_socket(int64_t domain, int64_t type, int64_t protocol);   /* fd */
int64_t rt_listen(int64_t fd, int64_t backlog);
int64_t rt_shutdown(int64_t fd, int64_t how);
int64_t rt_bind(int64_t fd, int64_t family, int64_t port, Obj *addr);
int64_t rt_connect(int64_t fd, int64_t family, int64_t port, Obj *addr);
int64_t rt_bind_path(int64_t fd, Obj *path);      /* AF_UNIX, which takes a path */
int64_t rt_connect_path(int64_t fd, Obj *path);
int64_t rt_accept(int64_t fd, Obj *out, Obj *addr);  /* fd; pushes the peer */
int64_t rt_sockname(int64_t fd, int64_t peer, Obj *out, Obj *addr);
Obj    *rt_sockpath(int64_t fd, int64_t peer);    /* AF_UNIX path, "" if none */
int64_t rt_setsockopt(int64_t fd, int64_t opt, int64_t value);
int64_t rt_getsockopt(int64_t fd, int64_t opt);   /* the value, or -errno */
int64_t rt_poll(Obj *fds, Obj *events, Obj *revents, int64_t timeout_ms);
int64_t rt_resolve(Obj *host, int64_t port, int64_t family, Obj *out, Obj *addrs);
int64_t rt_ignore_sigpipe(void);  /* so a write to a dead peer is EPIPE, not death */
/* Parks the calling green thread until `fd` is ready for `events`
 * (runtime/reactor.h's RT_REACTOR_READ/WRITE), instead of blocking the
 * carrier on the syscall itself -- see rt.c's own comment on this function. */
int64_t rt_wait_io(int64_t fd, int64_t events);
/* The same with a deadline: 0 ready, 1 timed out after `timeout_ms`
 * (< 0: no deadline; 0: poll once), or -errno. Parks only the green thread. */
int64_t rt_wait_io_timeout(int64_t fd, int64_t events, int64_t timeout_ms);
/* ---- end net primitives ------------------------------------------------ */

/* ---- terminal primitives: lib/term.m31 --------------------------------- */
/* One sys-layer call each, the layer's value or -errno passed through. The
 * flag words are the layer's own constants (runtime/sys.h), so the numbers
 * lib/term.m31 writes mean the same thing on every target.
 *
 * Reading keys and writing escape sequences need nothing here: a terminal is
 * a descriptor, so rt_read, rt_write_str and rt_poll above already do it. */
int64_t rt_isatty(int64_t fd);                   /* 1 or 0, never fails */
int64_t rt_tcget(int64_t fd, Obj *out);          /* pushes iflag, oflag, cflag, lflag, vmin, vtime */
int64_t rt_tcset(int64_t fd, int64_t iflag, int64_t oflag, int64_t cflag, int64_t lflag,
                 int64_t vmin, int64_t vtime);
int64_t rt_winsize(int64_t fd, Obj *out);        /* pushes rows, then columns */

/* The safety net a destructor cannot be: the settings to put back if the
 * process ends without running one. rt_term_arm takes a snapshot of the
 * terminal as it is now; rt_term_disarm forgets it; rt_term_restore puts it
 * back and is called from the trap path and from the exit handler, never by
 * the program. See the section in rt.c for what this does and does not buy. */
int64_t rt_term_arm(int64_t fd);
int64_t rt_term_disarm(void);
void    rt_term_restore(void);
/* ---- end terminal primitives ------------------------------------------- */


/* Text primitives a library cannot write from inside the language.
 * rt_str_byte_at is static inline, below rt_bytes_get_at. */
bool    rt_str_parse_int(Obj *o, int64_t *out);
Obj    *rt_int_to_str(int64_t n);
Obj    *rt_bool_to_str(bool b);

/* int <-> float, both explicit in the source. Inline: lib/math.m31 converts
 * in its inner loops, and an out-of-line call for one cvtsi2sd was most of
 * the cost of `float(term)`. Only the trap stays out of line. */
static inline double rt_i2f_val(int64_t n) {
    return (double)n;
}

/* Truncates toward zero. Casting a NaN, or a value outside the integer
 * range, is UNDEFINED in C -- so it is checked here rather than left to
 * whatever the target happens to do. The bound is written as a double on
 * purpose: INT64_MAX is not representable, and comparing against it after
 * conversion would be the same undefined cast again. */
__attribute__((cold)) _Noreturn void rt_f2i_trap(double x);
static inline int64_t rt_f2i_checked(double x) {
    if (__builtin_expect(!(x >= -9223372036854775808.0 && x < 9223372036854775808.0), 0)) {
        rt_f2i_trap(x);
    }
    return (int64_t)x;
}

/* ---- float built-ins ----------------------------------------------------
 *
 * The bodies of lib/math.m31's sqrt, trunc, floor, ceil, round, fabs,
 * copysign and fma: the compiler replaces each of those functions' bodies
 * with one call to the helper below (src/middle/lower/mathbuiltin.rs).
 * Every one is an exactly rounded IEEE operation, like `/`, so the answers
 * are the same bits as the m31 code they replace, which stays in
 * lib/math.m31 as the specification.
 *
 * They are CPU instructions, not libm: a `__builtin_sqrt` or `__builtin_floor`
 * the C compiler cannot inline becomes a call to libm's `sqrt`, which no
 * build links (clang at any level, gcc for `round` and `fma`). So:
 *   - x86-64: sqrtsd through the SSE2 intrinsic (baseline on every x86-64);
 *     roundsd for trunc/floor/ceil when the target has SSE4.1, otherwise a
 *     cvttsd2si round trip, exact below 2^52; vfmadd when the target has
 *     FMA, otherwise a runtime CPU check and the exact software fma in
 *     rt.c.
 *   - aarch64: fsqrt, frintz, frintm, frintp, frinta and fmadd, one
 *     instruction each.
 *   - fabs and copysign are bit operations, which `__builtin_fabs` and
 *     `__builtin_copysign` always inline.
 *   - anything else: the __builtin_* forms, which may need -lm there.
 * Every path is exact, so all give the same bits. -ffp-contract=off does
 * not touch any of them. */
#if defined(__x86_64__) || defined(__amd64__)
#include <emmintrin.h>
#if defined(__SSE4_1__)
#include <smmintrin.h>
#endif
#if defined(__FMA__)
#include <immintrin.h>
#endif
#endif

static inline double rt_ffabs(double x) {
    return __builtin_fabs(x);
}

static inline double rt_fcopysign(double x, double sign) {
    return __builtin_copysign(x, sign);
}

static inline double rt_fsqrt(double x) {
#if defined(__x86_64__) || defined(__amd64__)
    __m128d v = _mm_set_sd(x);
    return _mm_cvtsd_f64(_mm_sqrt_sd(v, v));
#elif defined(__aarch64__)
    double r;
    __asm__("fsqrt %d0, %d1" : "=w"(r) : "w"(x));
    return r;
#else
    return __builtin_sqrt(x);
#endif
}

static inline double rt_ftrunc(double x) {
#if (defined(__x86_64__) || defined(__amd64__)) && defined(__SSE4_1__)
    __m128d v = _mm_set_sd(x);
    return _mm_cvtsd_f64(_mm_round_sd(v, v, _MM_FROUND_TO_ZERO | _MM_FROUND_NO_EXC));
#elif defined(__aarch64__)
    double r;
    __asm__("frintz %d0, %d1" : "=w"(r) : "w"(x));
    return r;
#elif defined(__x86_64__) || defined(__amd64__)
    /* At or above 2^52 every double is whole, and NaN fails the test too.
     * Below it the int64 round trip is exact; copysign keeps -0.0 for a
     * negative fraction, as C's trunc does. */
    if (!(__builtin_fabs(x) < 4503599627370496.0)) return x;
    return __builtin_copysign((double)(int64_t)x, x);
#else
    return __builtin_trunc(x);
#endif
}

static inline double rt_ffloor(double x) {
#if (defined(__x86_64__) || defined(__amd64__)) && defined(__SSE4_1__)
    __m128d v = _mm_set_sd(x);
    return _mm_cvtsd_f64(_mm_round_sd(v, v, _MM_FROUND_TO_NEG_INF | _MM_FROUND_NO_EXC));
#elif defined(__aarch64__)
    double r;
    __asm__("frintm %d0, %d1" : "=w"(r) : "w"(x));
    return r;
#elif defined(__x86_64__) || defined(__amd64__)
    double t = rt_ftrunc(x);
    return t > x ? t - 1.0 : t;
#else
    return __builtin_floor(x);
#endif
}

static inline double rt_fceil(double x) {
#if (defined(__x86_64__) || defined(__amd64__)) && defined(__SSE4_1__)
    __m128d v = _mm_set_sd(x);
    return _mm_cvtsd_f64(_mm_round_sd(v, v, _MM_FROUND_TO_POS_INF | _MM_FROUND_NO_EXC));
#elif defined(__aarch64__)
    double r;
    __asm__("frintp %d0, %d1" : "=w"(r) : "w"(x));
    return r;
#elif defined(__x86_64__) || defined(__amd64__)
    /* t < x only for a positive fraction, so the +1 never makes a zero and
     * ceil(-0.5) keeps trunc's -0.0. */
    double t = rt_ftrunc(x);
    return t < x ? t + 1.0 : t;
#else
    return __builtin_ceil(x);
#endif
}

/* Halves away from zero, C's round. x86 has no such rounding mode, so it is
 * trunc and the exact fraction x - trunc(x) (exact below 2^52, and 0 above
 * it), as lib/math.m31's own `round` does it. */
static inline double rt_fround(double x) {
#if defined(__aarch64__)
    double r;
    __asm__("frinta %d0, %d1" : "=w"(r) : "w"(x));
    return r;
#else
    double t = rt_ftrunc(x);
    double frac = x - t;
    if (frac >= 0.5) return t + 1.0;
    if (frac <= -0.5) return t - 1.0;
    return t;
#endif
}

/* x * y + z with one rounding. */
double rt_fma_soft(double x, double y, double z);
#if (defined(__x86_64__) || defined(__amd64__)) && !defined(__FMA__) && \
    (defined(__GNUC__) || defined(__clang__))
__attribute__((target("fma"))) double rt_fma_hw(double x, double y, double z);
#endif
static inline double rt_ffma(double x, double y, double z) {
#if (defined(__x86_64__) || defined(__amd64__)) && defined(__FMA__)
    return _mm_cvtsd_f64(_mm_fmadd_sd(_mm_set_sd(x), _mm_set_sd(y), _mm_set_sd(z)));
#elif defined(__aarch64__)
    double r;
    __asm__("fmadd %d0, %d1, %d2, %d3" : "=w"(r) : "w"(x), "w"(y), "w"(z));
    return r;
#elif (defined(__x86_64__) || defined(__amd64__)) && \
    (defined(__GNUC__) || defined(__clang__))
    if (__builtin_cpu_supports("fma")) return rt_fma_hw(x, y, z);
    return rt_fma_soft(x, y, z);
#else
    return rt_fma_soft(x, y, z);
#endif
}

/* A generic slot -- a collection's element, an enum's payload -- is a machine
 * word, and a double does not fit one by CONVERSION, only by bit pattern.
 * memcpy is the portable spelling of that, and both compilers turn it into a
 * register move. */
static inline int64_t rt_f2i(double x) {
    int64_t n;
    __builtin_memcpy(&n, &x, sizeof n);
    return n;
}

static inline double rt_i2f(int64_t n) {
    double x;
    __builtin_memcpy(&x, &n, sizeof x);
    return x;
}

/* ---- collections -------------------------------------------------------
 *
 * Two shapes, and the difference is layout rather than stack-versus-heap:
 *
 *   Array<T>  fixed length, elements stored INLINE right after the header.
 *             One allocation, one pointer chase, no capacity slack, and it
 *             can never reallocate. This is the fast one.
 *
 *   List<T>   growable, elements in a separate buffer that push may
 *             reallocate. Two pointer chases. This is the convenient one.
 *
 * A slot is 64 bits either way. The compiler knows the element type
 * statically, so an int rides in the slot and a reference rides as its
 * pointer -- no tagging, exactly as for channels.
 *
 * `elem` is the elements' TypeInfo, once for all of them: NULL when they are
 * values, and &rt_iface_type when they are interface values, each of which
 * has a type of its own. Only what releases, walks or copies elements reads
 * it.
 *
 * An interface value is two words (RtIface), so a collection of them keeps
 * two slots for each, the object and then its table. `len` and `cap` count
 * elements, not slots. Such a collection is reached through the functions
 * whose names end in 2; everything that only moves elements about takes
 * either kind.
 *
 * The compiler knows an Array from a List, and calls rt_arr_* or rt_lst_*.
 * What serves both, out of line, tells them apart by RT_TAG_LIST in the
 * header's tag byte.
 */
#define RT_TAG_LIST 1

/* --- pieces of a List and of bytes ---------------------------------------
 *
 * `xs.slice(a, b)`, `b.substr(a, b)`, `b.trim()` and the parts of
 * `b.split(..)` copy nothing (docs/reference.md §3.9b). Each is an object of
 * the same type with RC_F_PIECE set, a `len` of its own and no buffer: it
 * holds a reference to the object it was cut from, and how far into that
 * one's buffer it begins. Not the address: the source may grow, and then its
 * buffer moves. So reading a piece takes one load more, which
 * src/middle/hoist.rs moves out of a loop with the other two.
 *
 * `owner` is never itself a piece: a piece of a piece refers to the first
 * source. An empty piece refers to nothing (rt.c, no_vals), so it neither
 * keeps its source nor stops it from shrinking.
 *
 * The source counts its pieces, and the highest `end` that any of them
 * reached since there last was none. It may remove nothing below that (rt.c,
 * pieces_allow): `end` can say more than the pieces that are left need, never
 * less. A source that is static data has no count and needs none, because it
 * never changes. */
typedef struct {
    union {
        int64_t count;  /* of a source: its pieces */
        Obj    *owner;  /* of a piece */
    };
    union {
        int64_t end;    /* of a source: in elements */
        int64_t off;    /* of a piece: in slots or bytes */
    };
} RtPieces;

typedef struct {
    Obj             hdr;
    const TypeInfo *elem;
    int64_t         len;
    int64_t         data[];   /* inline: one allocation for header and elements */
} Arr;

typedef struct {
    Obj      hdr;
    const TypeInfo *elem;
    int64_t  len;
    int64_t  cap;
    int64_t *data;    /* separate buffer, so it can grow; a piece has none */
    RtPieces pieces;
} Lst;

/* An Array's and a List's two TypeInfos each -- elements that are values,
 * elements that are references: what emitted code passes for a value of such
 * a type. A collection of values has no `walk`, so a thread crossing or a
 * snapshot knows it for a leaf. */
extern const TypeInfo rt_arr_val_type;
extern const TypeInfo rt_arr_ref_type;
extern const TypeInfo rt_lst_val_type;
extern const TypeInfo rt_lst_ref_type;
/* The same for a collection of an `ordered` type. A collection is made as
 * one of the two above and these differ in nothing else, so what has to
 * recognise a collection compares `canon`. */
extern const TypeInfo rt_arr_ord_type, rt_lst_ord_type, rt_map_ord_type, rt_insmap_ord_type;
/* Never an object's type: the `elem` of a collection of interface values. */
extern const TypeInfo rt_iface_type;
extern const RtVt rt_arr_val_vt, rt_arr_ref_vt, rt_lst_val_vt, rt_lst_ref_vt, rt_map_vt, rt_insmap_vt, rt_chan_vt;
extern const RtVt rt_arr_ord_vt, rt_lst_ord_vt, rt_map_ord_vt, rt_insmap_ord_vt;

/* `fill` is the initial value of every element. There is no null in the
 * language, so an array cannot start with empty slots: the caller must say
 * what an unset element is. For references the fill is retained once per
 * element. */
Obj *rt_array_new(int64_t len, int64_t fill, const TypeInfo *elem);
Obj *rt_list_new(const TypeInfo *elem);
/* What `a.make(..)` calls: the same, in an arena. */
Obj *rt_array_new_in(RtPlace at, int64_t len, int64_t fill, const TypeInfo *elem);
Obj *rt_array_new_in2(RtPlace at, int64_t len, RtIface fill, const TypeInfo *elem);
Obj *rt_array_blank_in(RtPlace at, int64_t len, const TypeInfo *elem);
Obj *rt_list_new_in(RtPlace at, const TypeInfo *elem);
Obj *rt_list_repeat_in(RtPlace at, int64_t n, int64_t fill, const TypeInfo *elem);
Obj *rt_list_repeat_in2(RtPlace at, int64_t n, RtIface fill, const TypeInfo *elem);
Obj *rt_map_new_in(RtPlace at, int64_t key, const TypeInfo *key_ty, const TypeInfo *val_ty);
Obj *rt_insmap_new_in(RtPlace at, int64_t key, const TypeInfo *key_ty, const TypeInfo *val_ty);
Obj *rt_bytes_new_in(RtPlace at, int64_t cap);
Obj *rt_bytes_fill_in(RtPlace at, int64_t n, int64_t v);
Obj *rt_list_slice_in(RtPlace at, Obj *o, int64_t from, int64_t to);
Obj *rt_bytes_substr_in(RtPlace at, Obj *o, int64_t from, int64_t to);
Obj *rt_bytes_trim_in(RtPlace at, Obj *o);
Obj *rt_bytes_split_in(RtPlace at, Obj *o, Obj *sep);
Obj *rt_str_substr_in(RtPlace at, Obj *o, int64_t from, int64_t to);
Obj *rt_str_trim_in(RtPlace at, Obj *o);
Obj *rt_str_split_in(RtPlace at, Obj *o, Obj *sep);
Obj *rt_list_repeat(int64_t n, int64_t fill, const TypeInfo *elem);
Obj *rt_array_blank(int64_t len, const TypeInfo *elem);
void rt_array_put(Obj *o, int64_t i, int64_t v);
/* The same for interface values. */
Obj *rt_array_new2(int64_t len, RtIface fill, const TypeInfo *elem);
Obj *rt_list_repeat2(int64_t n, RtIface fill, const TypeInfo *elem);
void rt_array_put2(Obj *o, int64_t i, RtIface v);

/* Forward declaration: the full comment is with the checked arithmetic
 * further down, which traps the same way. Needed here, attribute and all,
 * because `a[i]` traps above that point in the file. */
__attribute__((cold)) _Noreturn void rt_trap(const char *msg);

/* What a removed check showed. The compiler removes a check only where it has
 * proved that the check cannot fire (src/middle/prove.rs). In a program built
 * with M31C_KEEP_CHECKS=assert in the compiler's environment every removed
 * check is still made, and one that would have fired is a bug of the
 * compiler, so it ends the program under a message of its own. */
#ifdef RT_KEEP_CHECKS
#define RT_PROVEN(ok, what)                                                      \
    do {                                                                         \
        if (!(ok)) rt_trap("internal error: a removed check was needed: " what); \
    } while (0)
#else
#define RT_PROVEN(ok, what) ((void)0)
#endif

/* A store to a field of an object that nothing ever locks. */
RT_ACCESSOR void rt_check_mutable_known(Obj *o, unsigned known) {
    (void)o;
    (void)known;
    RT_PROVEN(rt_is_mutable(o), "const");
}

/* The checks of an access, without the ones that are `known` to hold. */
#define RT_KNOWN_INDEX   1u
#define RT_KNOWN_BYTE    2u
#define RT_KNOWN_MUTABLE 4u

RT_ACCESSOR void rt_index_ok(unsigned known, int64_t len, int64_t i) {
    bool ok = i >= 0 && i < len;
    if (known & RT_KNOWN_INDEX) {
        RT_PROVEN(ok, "index");
    } else if (!ok) {
        rt_trap("index out of range");
    }
}

RT_ACCESSOR void rt_byte_ok(unsigned known, int64_t v) {
    bool ok = v >= 0 && v <= 255;
    if (known & RT_KNOWN_BYTE) {
        RT_PROVEN(ok, "byte value");
    } else if (!ok) {
        rt_trap("byte value out of range 0..255");
    }
}

RT_ACCESSOR void rt_mutable_ok(unsigned known, Obj *o) {
    if (known & RT_KNOWN_MUTABLE) {
        RT_PROVEN(rt_is_mutable(o), "const");
    } else {
        rt_check_mutable(o);
    }
}

/* `a[i]` read, write, and `.size()` -- docs/perf-board.md item 1, measured in
 * apps/git/FRICTION.md §5: `static inline`, like the checked arithmetic
 * further down and for the same reason. This header is included by the
 * emitted C, so these are in the SAME translation unit as the caller, and
 * gcc/clang can inline the bounds check and the pointer arithmetic away
 * entirely -- calling out to rt.c instead, as this used to, is what the
 * no-LTO gate (file comment, top) forbids inlining. Inlining the accessor is
 * most of item 1's win by itself; hoisting the length and the pointer THEMSELVES
 * across a loop turned out to need help beyond inlining -- gcc/clang do not
 * do it on their own even then, measured (see rt_index_get's comment,
 * below) -- so src/middle/hoist.rs does it explicitly, in the IR, after lowering.
 *
 * The trap stays out of line and cold (rt_trap, below), so the path where
 * nothing traps -- the only one that runs in a tight loop -- is a handful of
 * straight-line instructions with no call in it.
 *
 * One set for an Array and one for a List: the compiler knows which it has,
 * so nothing is tested at run time.
 *
 * The data pointer is read `restrict`: an element is never stored anywhere
 * the header's own fields live, so a write through this pointer is never the
 * write that changes `len`. True, and worth saying, but NOT enough on its
 * own to make gcc/clang hoist the length and this pointer across a loop that
 * also stores into the same object: measured present at both -O2 and -O3
 * (which adds loop unswitching), gcc and clang, with `restrict` in place,
 * reduced to a header-plus-inline-array C repro with no runtime involved at
 * all. `int64_t` is `int64_t`, and that is apparently enough doubt for the
 * alias oracle even when the regions provably do not overlap.
 * src/middle/hoist.rs is what actually hoists these two across such a loop,
 * in the IR, where the object's SSA identity makes the invariance exact
 * rather than inferred -- see its file comment for the measurement (~13%, on
 * top of inlining this accessor in the first place). */
RT_ACCESSOR int64_t *rt_arr_slots(Obj *o) {
    return ((Arr *)o)->data;
}

/* The elements of a List, or of a piece of one. What changes a list has asked
 * rt_check_mutable before, so it is no piece and uses `data` itself. */
RT_ACCESSOR int64_t *rt_lst_slots(Obj *o) {
    const Lst *l = (const Lst *)o;
    if (__builtin_expect((o->flags & RC_F_PIECE) != 0, 0)) {
        return ((const Lst *)l->pieces.owner)->data + l->pieces.off;
    }
    return l->data;
}

#define RT_SEQ_ACCESSORS(kind, Seq)                                              \
    RT_ACCESSOR int64_t rt_##kind##_len(Obj *o) { return ((Seq *)o)->len; }      \
    RT_ACCESSOR int64_t rt_##kind##_data_addr(Obj *o) {                          \
        return (int64_t)(intptr_t)rt_##kind##_slots(o);                          \
    }                                                                            \
    RT_ACCESSOR int64_t rt_##kind##_get(Obj *o, int64_t i) {                     \
        if (i < 0 || i >= ((Seq *)o)->len) rt_trap("index out of range");        \
        int64_t *restrict data = rt_##kind##_slots(o);                           \
        return data[i];                                                          \
    }                                                                            \
    RT_ACCESSOR void rt_##kind##_set(Obj *o, int64_t i, int64_t v) {             \
        rt_check_mutable(o);                                                     \
        if (i < 0 || i >= ((Seq *)o)->len) rt_trap("index out of range");        \
        int64_t *restrict data = ((Seq *)o)->data;                               \
        data[i] = v;                                                             \
    }                                                                            \
    RT_ACCESSOR RtIface rt_##kind##_get2(Obj *o, int64_t i) {                    \
        if (i < 0 || i >= ((Seq *)o)->len) rt_trap("index out of range");        \
        return rt_pair_get(rt_##kind##_slots(o) + 2 * i);                        \
    }                                                                            \
    RT_ACCESSOR void rt_##kind##_set2(Obj *o, int64_t i, RtIface v) {            \
        rt_check_mutable(o);                                                     \
        if (i < 0 || i >= ((Seq *)o)->len) rt_trap("index out of range");        \
        rt_pair_set(((Seq *)o)->data + 2 * i, v);                                \
    }

/* An interface value in two slots. */
RT_ACCESSOR RtIface rt_pair_get(const int64_t *p) {
    return (RtIface){ (Obj *)(intptr_t)p[0], (const RtVt *)(intptr_t)p[1] };
}

RT_ACCESSOR void rt_pair_set(int64_t *p, RtIface v) {
    p[0] = (int64_t)(intptr_t)v.o;
    p[1] = (int64_t)(intptr_t)v.vt;
}

RT_SEQ_ACCESSORS(arr, Arr)
RT_SEQ_ACCESSORS(lst, Lst)

/* The same accesses when some of their checks are known to hold. */
#define RT_SEQ_KNOWN(kind, Seq)                                                  \
    RT_ACCESSOR int64_t rt_##kind##_get_known(Obj *o, int64_t i, unsigned known) { \
        rt_index_ok(known, ((Seq *)o)->len, i);                                  \
        int64_t *restrict data = rt_##kind##_slots(o);                           \
        return data[i];                                                          \
    }                                                                            \
    RT_ACCESSOR void rt_##kind##_set_known(Obj *o, int64_t i, int64_t v,         \
                                           unsigned known) {                     \
        rt_mutable_ok(known, o);                                                 \
        rt_index_ok(known, ((Seq *)o)->len, i);                                  \
        int64_t *restrict data = ((Seq *)o)->data;                               \
        data[i] = v;                                                             \
    }                                                                            \
    RT_ACCESSOR RtIface rt_##kind##_get2_known(Obj *o, int64_t i, unsigned known) { \
        rt_index_ok(known, ((Seq *)o)->len, i);                                  \
        return rt_pair_get(rt_##kind##_slots(o) + 2 * i);                        \
    }                                                                            \
    RT_ACCESSOR void rt_##kind##_set2_known(Obj *o, int64_t i, RtIface v,        \
                                            unsigned known) {                    \
        rt_mutable_ok(known, o);                                                 \
        rt_index_ok(known, ((Seq *)o)->len, i);                                  \
        rt_pair_set(((Seq *)o)->data + 2 * i, v);                                \
    }

RT_SEQ_KNOWN(arr, Arr)
RT_SEQ_KNOWN(lst, Lst)

/* The other half of "hoist the metadata" (src/middle/hoist.rs): a fixed pointer and
 * length, read ONCE outside a loop the pass proved safe, rather than
 * re-derived by rt_index_get/rt_index_set on every element. `ptr` is really
 * an `int64_t *`, carried as `int64_t` for the same reason a collection's own
 * slots are (docs/ir-v0.md): the IR has three scalar shapes and a raw
 * pointer is not one of them, and punning it through the shape it already
 * has for a machine word costs nothing and adds no fourth one.
 *
 * `rt_index_set_at` still takes `o`: the frozen check is NOT part of what
 * this pass hoists (a `const` block can freeze the object partway through
 * the loop, docs/const-decision.md's check-hoisting barrier), so it stays a
 * per-store check exactly as it is in rt_index_set. */
RT_ACCESSOR int64_t rt_index_get_at(int64_t ptr, int64_t len, int64_t i) {
    if (i < 0 || i >= len) rt_trap("index out of range");
    return ((int64_t *)(intptr_t)ptr)[i];
}

RT_ACCESSOR void rt_index_set_at(Obj *o, int64_t ptr, int64_t len, int64_t i, int64_t v) {
    rt_check_mutable(o);
    if (i < 0 || i >= len) rt_trap("index out of range");
    ((int64_t *)(intptr_t)ptr)[i] = v;
}

RT_ACCESSOR RtIface rt_index_get_at2(int64_t ptr, int64_t len, int64_t i) {
    if (i < 0 || i >= len) rt_trap("index out of range");
    return rt_pair_get((int64_t *)(intptr_t)ptr + 2 * i);
}

RT_ACCESSOR void rt_index_set_at2(Obj *o, int64_t ptr, int64_t len, int64_t i, RtIface v) {
    rt_check_mutable(o);
    if (i < 0 || i >= len) rt_trap("index out of range");
    rt_pair_set((int64_t *)(intptr_t)ptr + 2 * i, v);
}

void    rt_list_push2(Obj *o, RtIface v);
void    rt_list_push_ref(Obj *o, int64_t v); /* any push; rt_list_push is the usual one */
/* Inline for a list of values that are no references and have room. */
RT_ACCESSOR void rt_list_push(Obj *o, int64_t v) {
    Lst *l = (Lst *)o;
    if (l->elem == NULL && l->len < l->cap && (o->flags & RC_F_LOCKED) == 0) {
        l->data[l->len++] = v;
    } else {
        rt_list_push_ref(o, v);
    }
}
Obj    *rt_seq_clone(Obj *o);         /* shallow copy of an array or list */
Obj    *rt_seq_slice(Obj *o, int64_t from, int64_t to);  /* the same, of a range of an Array */
Obj    *rt_list_slice(Obj *o, int64_t from, int64_t to); /* a piece of a List */
Obj    *rt_str_clone(Obj *o);         /* a str copy with its own refcount */
Obj    *rt_str_substr(Obj *o, int64_t from, int64_t to);
int64_t rt_str_find(Obj *o, Obj *needle);
int64_t rt_str_find_from(Obj *o, Obj *needle, int64_t from);
bool    rt_str_starts_with(Obj *o, Obj *p);
bool    rt_str_ends_with(Obj *o, Obj *p);
Obj    *rt_str_trim(Obj *o);
Obj    *rt_str_case(Obj *o, bool upper);
Obj    *rt_str_repeat(Obj *o, int64_t n);
Obj    *rt_str_split(Obj *o, Obj *sep);
Obj    *rt_str_join(Obj *parts, Obj *sep);

/* ---- FlatList ------------------------------------------------------------
 *
 * A list that holds its items themselves, side by side (docs/reference.md
 * §3.9a). An item is a struct of the program with its ordinary header, so a
 * pointer to one is an object like any other for reading, changing and
 * calling; but nobody counts references to it (RC_F_STACK), and the compiler
 * has checked that none is kept (src/middle/flat.rs).
 *
 * The buffer begins with the address of the list, and every item says in its
 * `rc` how far back that is, in units of 8 bytes: this is how a store into an
 * item finds out whether its list is in an arena, and how the compiler's
 * marks (rt_flat_use) find the list. The address of the list never changes,
 * so the items need no change when the buffer moves.
 *
 * An Array of structs is the same with a fixed size (§3.9): `fixed`, and what
 * would be the buffer follows the struct in its own block, so an item is at a
 * known distance from the array and one allocation makes them all.
 *
 * Emitted code passes sizeof the struct along where it is used inline, so
 * that the distance of two items is a constant there. */
typedef struct {
    Obj      hdr;
    const TypeInfo *elem;
    int64_t  len;
    int64_t  cap;
    char    *items;   /* item 0, or NULL */
    size_t   size;    /* sizeof the struct */
    size_t   step;    /* the distance of two items: RT_FLAT_STEP(size) */
    uint32_t used;    /* references to items that a change of size would break */
    bool     fixed;   /* an Array: the items follow in the same block */
    const Str *by;    /* what the last of them says about it: "`p` (line 12)" */
} Flat;

/* A -DRC_DEBUG build moves the items at every push, so that an address from
 * before is found; not when it counts what a normal build would do. */
#if defined(RC_DEBUG) && !defined(RT_COUNT_OPS)
#define RT_FLAT_MOVES 1
#else
#define RT_FLAT_MOVES 0
#endif

#define RT_FLAT_HEAD sizeof(Obj *)
#define RT_FLAT_STEP(size) (((size) + 7) & ~(size_t)7)

/* `ord`: of items whose release may run a destructor (TypeInfo.ordered). */
extern const TypeInfo rt_flat_type, rt_flat_ord_type;
extern const RtVt rt_flat_vt, rt_flat_ord_vt;
/* The same for an Array of structs; their `canon` is rt_flat_type. */
extern const TypeInfo rt_flat_arr_type, rt_flat_arr_ord_type;
extern const RtVt rt_flat_arr_vt, rt_flat_arr_ord_vt;

Obj *rt_flat_new(const TypeInfo *elem, size_t size);
Obj *rt_flat_new_in(RtPlace at, const TypeInfo *elem, size_t size);
Obj *rt_flat_pop(Obj *o);
void rt_flat_clear(Obj *o);
void rt_flat_truncate(Obj *o, int64_t n);
void rt_flat_reserve(Obj *o, int64_t n);
void rt_flat_sort(Obj *o);
/* `v[i] = X`: `x`, in the caller's frame, gives up what it holds. */
void rt_flat_set(Obj *o, int64_t i, Obj *x);
/* Room for one more item; the slow part of a push. */
void rt_flat_grow(Obj *o);
/* The list is in an arena or held by one: what the new item holds counts. */
void rt_flat_held(Obj *o, Obj *item);
__attribute__((cold)) _Noreturn void rt_flat_used_trap(const Obj *o);

/* An Array with room for `n` structs and none in it yet: rt_flat_put adds
 * them, `n` in all, before the program sees it. */
Obj *rt_flat_array(int64_t n, const TypeInfo *elem, size_t size);
Obj *rt_flat_array_in(RtPlace at, int64_t n, const TypeInfo *elem, size_t size);
Obj *rt_flat_slice(Obj *o, int64_t from, int64_t to);
void rt_flat_reverse(Obj *o);

/* Around a call that may change the size of the list `item` is in, while the
 * program still uses `item`. `who` names it. What rt_flat_use returns goes
 * to rt_flat_done. */
static inline int64_t rt_flat_use(Obj *item, Obj *who) {
    Flat *l = (Flat *)rt_flat_holder(item);
    int64_t before = (int64_t)(intptr_t)l->by;
    l->used++;
    l->by = (const Str *)who;
    return before;
}

static inline void rt_flat_done(Obj *item, int64_t before) {
    Flat *l = (Flat *)rt_flat_holder(item);
    l->used--;
    l->by = (const Str *)(intptr_t)before;
}

RT_ACCESSOR int64_t rt_flat_len(Obj *o) { return ((Flat *)o)->len; }

RT_ACCESSOR Obj *rt_flat_at_known(Obj *o, int64_t i, unsigned known, size_t size) {
    Flat *l = (Flat *)o;
    rt_index_ok(known, l->len, i);
    return (Obj *)(void *)(l->items + (size_t)i * RT_FLAT_STEP(size));
}

/* The same of an Array, whose items are at a fixed distance. */
RT_ACCESSOR Obj *rt_flat_array_at_known(Obj *o, int64_t i, unsigned known, size_t size) {
    Flat *l = (Flat *)o;
    rt_index_ok(known, l->len, i);
    return (Obj *)(void *)((char *)(l + 1) + RT_FLAT_HEAD + (size_t)i * RT_FLAT_STEP(size));
}

RT_ACCESSOR Obj *rt_flat_at(Obj *o, int64_t i, size_t size) {
    return rt_flat_at_known(o, i, 0, size);
}

RT_ACCESSOR Obj *rt_flat_array_at(Obj *o, int64_t i, size_t size) {
    return rt_flat_array_at_known(o, i, 0, size);
}

/* The bytes behind the `hdr` of an Array of `n` structs in a frame. */
#define RT_FLAT_ARRAY_REST(n, size) \
    (sizeof(Flat) - sizeof(Obj) + RT_FLAT_HEAD + (size_t)(n) * RT_FLAT_STEP(size))

/* Item `i` of an Array that is a module constant, as an initialiser. */
#if RT_HEAPWATCH
#define RT_STATIC_ITEM_HDR(i, size, ti)                                                    \
    { RC_STACK_LIVE | (uint32_t)(((i) * (size) + RT_FLAT_HEAD) / 8), RC_F_STACK | RC_F_FROZEN, 0, \
      RC_SPARE_ITEM, (uint64_t)(uintptr_t)(ti) }
#else
#define RT_STATIC_ITEM_HDR(i, size, ti)                                                    \
    { RC_STACK_LIVE | (uint32_t)(((i) * (size) + RT_FLAT_HEAD) / 8), RC_F_STACK | RC_F_FROZEN, 0, \
      RC_SPARE_ITEM }
#endif

/* The header of the item at `off` bytes from item 0. */
static inline Obj rt_flat_hdr(size_t off, const TypeInfo *elem) {
    (void)elem;
    Obj h = { .rc = RC_STACK_LIVE | (uint32_t)((off + RT_FLAT_HEAD) / 8), .flags = RC_F_STACK,
              .spare = RC_SPARE_ITEM };
#if RT_HEAPWATCH
    h.hw = (uint64_t)(uintptr_t)elem;
#endif
    return h;
}

/* `x` is in the caller's frame and is not used again: what it holds moves
 * into `o`, which has room. */
RT_ACCESSOR void rt_flat_put(Obj *o, Obj *x, size_t size) {
    Flat *l = (Flat *)o;
    size_t off = (size_t)l->len * RT_FLAT_STEP(size);
    Obj *at = (Obj *)(void *)(l->items + off);
    *at = rt_flat_hdr(off, l->elem);
    __builtin_memcpy(at + 1, x + 1, size - sizeof(Obj));
    l->len++;
#ifndef RT_NO_ARENA
    if (__builtin_expect(rt_arena_watches(o), 0)) rt_flat_held(o, at);
#endif
}

/* The same for a list, which may have no room left. */
RT_ACCESSOR void rt_flat_push(Obj *o, Obj *x, size_t size) {
    Flat *l = (Flat *)o;
    rt_check_mutable(o);
    if (__builtin_expect(l->used != 0, 0)) rt_flat_used_trap(o);
    if (RT_FLAT_MOVES || __builtin_expect(l->len == l->cap, 0)) rt_flat_grow(o);
    rt_flat_put(o, x, size);
}

/* ---- bytes -------------------------------------------------------------
 *
 * A mutable, growable run of octets: the buffer a read fills and a codec
 * works in. Shaped like a List -- a separate buffer that push may grow --
 * but each element is ONE byte, not a 64-bit slot, so a 4 KiB buffer is
 * 4 KiB and hands straight to read(2) or memcpy.
 *
 * A byte crosses into the language as an int from 0 to 255. Storing one
 * outside that range traps rather than truncating: 256 silently becoming 0
 * is the kind of wrong answer a codec never recovers from.
 *
 * It holds no references, so its TypeInfo has a drop (the buffer) and no
 * walk: at a thread boundary it is a leaf, unique when its count is 1. */
typedef struct {
    Obj      hdr;
    int64_t  len;
    int64_t  cap;
    uint8_t *data;    /* separate buffer, so it can grow; NULL only in a piece */
    RtPieces pieces;
} Bytes;

/* Exported for a module constant's bytes, as rt_arr_val_type is. */
extern const TypeInfo rt_bytes_type;

RT_ACCESSOR int64_t rt_index_get_at_known(int64_t ptr, int64_t len, int64_t i,
                                          unsigned known) {
    rt_index_ok(known, len, i);
    return ((int64_t *)(intptr_t)ptr)[i];
}

RT_ACCESSOR void rt_index_set_at_known(Obj *o, int64_t ptr, int64_t len, int64_t i, int64_t v,
                                       unsigned known) {
    rt_mutable_ok(known, o);
    rt_index_ok(known, len, i);
    ((int64_t *)(intptr_t)ptr)[i] = v;
}

RT_ACCESSOR RtIface rt_index_get_at2_known(int64_t ptr, int64_t len, int64_t i,
                                           unsigned known) {
    rt_index_ok(known, len, i);
    return rt_pair_get((int64_t *)(intptr_t)ptr + 2 * i);
}

RT_ACCESSOR void rt_index_set_at2_known(Obj *o, int64_t ptr, int64_t len, int64_t i, RtIface v,
                                        unsigned known) {
    rt_mutable_ok(known, o);
    rt_index_ok(known, len, i);
    rt_pair_set((int64_t *)(intptr_t)ptr + 2 * i, v);
}

Obj    *rt_bytes_new(int64_t cap);              /* empty, room for `cap` */
Obj    *rt_bytes_fill(int64_t n, int64_t v);    /* `[v; n]` */

/* Inline for the same reason as rt_index_get/rt_index_set above -- SHA-1's
 * message schedule is exactly this accessor, 480 times per 64 octets
 * hashed (apps/git/FRICTION.md §5). */
RT_ACCESSOR int64_t rt_bytes_len(Obj *o) {
    return ((Bytes *)o)->len;
}

/* As rt_lst_slots. */
RT_ACCESSOR uint8_t *rt_bytes_ptr(const Obj *o) {
    const Bytes *b = (const Bytes *)o;
    if (__builtin_expect((o->flags & RC_F_PIECE) != 0, 0)) {
        return ((const Bytes *)b->pieces.owner)->data + b->pieces.off;
    }
    return b->data;
}

RT_ACCESSOR int64_t rt_bytes_get(Obj *o, int64_t i) {
    Bytes *b = (Bytes *)o;
    int64_t n = b->len;
    if (i < 0 || i >= n) rt_trap("index out of range");
    /* `restrict`, for the reason given on rt_index_get above: `uint8_t` gets
     * the "may alias anything" exception in the standard, which is the
     * opposite of what hoisting needs -- without this, a write through
     * ANOTHER bytes' data could look, to gcc, like it might be the write
     * that changes THIS bytes' `len`. */
    uint8_t *restrict data = rt_bytes_ptr(o);
    return data[i];
}

/* The index is checked before the value, the order a reader sees them in
 * `b[i] = v`. */
RT_ACCESSOR void rt_bytes_set(Obj *o, int64_t i, int64_t v) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    int64_t n = b->len;
    if (i < 0 || i >= n) rt_trap("index out of range");
    if (v < 0 || v > 255) rt_trap("byte value out of range 0..255");
    uint8_t *restrict data = b->data;
    data[i] = (uint8_t)v;
}

/* The `bytes` half of src/middle/hoist.rs's "hoist the metadata" -- see
 * rt_arr_data_addr/rt_index_get_at/rt_index_set_at above, same idea, one
 * octet at a time instead of one word. */
RT_ACCESSOR int64_t rt_bytes_data_addr(Obj *o) {
    return (int64_t)(intptr_t)rt_bytes_ptr(o);
}

RT_ACCESSOR int64_t rt_bytes_get_at(int64_t ptr, int64_t len, int64_t i) {
    if (i < 0 || i >= len) rt_trap("index out of range");
    return ((uint8_t *)(intptr_t)ptr)[i];
}

/* One byte of a `str`, as an int. Out of range traps the way an index does:
 * it is a bug at the call site, not a condition to handle. Inline for the
 * reason rt_bytes_get is: the out-of-line call was most of a text scanner's
 * time. A `str` never changes, so src/middle/hoist.rs may read its data
 * pointer and length once before a loop and use rt_str_byte_at_ptr inside. */
RT_ACCESSOR int64_t rt_str_byte_at(Obj *o, int64_t i) {
    const Str *s = (const Str *)o;
    if (i < 0 || i >= s->len) rt_trap("byte index out of range");
    return (unsigned char)s->data[i];
}

/* `s.word_at(i)`: bytes i .. i+7 as a little-endian int. */
RT_ACCESSOR int64_t rt_str_word_at(Obj *o, int64_t i) {
    const Str *s = (const Str *)o;
    uint64_t word;
    if (i < 0 || (int64_t)s->len < 8 || i > (int64_t)s->len - 8) rt_trap("byte index out of range");
    __builtin_memcpy(&word, s->data + i, 8);
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    word = __builtin_bswap64(word);
#endif
    return (int64_t)word;
}

RT_ACCESSOR int64_t rt_str_data_addr(Obj *o) {
    return (int64_t)(intptr_t)((const Str *)o)->data;
}

RT_ACCESSOR int64_t rt_str_byte_at_ptr(int64_t ptr, int64_t len, int64_t i) {
    if (i < 0 || i >= len) rt_trap("byte index out of range");
    return ((const unsigned char *)(intptr_t)ptr)[i];
}

RT_ACCESSOR void rt_bytes_set_at(Obj *o, int64_t ptr, int64_t len, int64_t i, int64_t v) {
    rt_check_mutable(o);
    if (i < 0 || i >= len) rt_trap("index out of range");
    if (v < 0 || v > 255) rt_trap("byte value out of range 0..255");
    ((uint8_t *)(intptr_t)ptr)[i] = (uint8_t)v;
}

/* The accesses above when some of their checks are known to hold. */
RT_ACCESSOR int64_t rt_bytes_get_known(Obj *o, int64_t i, unsigned known) {
    Bytes *b = (Bytes *)o;
    rt_index_ok(known, b->len, i);
    uint8_t *restrict data = rt_bytes_ptr(o);
    return data[i];
}

RT_ACCESSOR void rt_bytes_set_known(Obj *o, int64_t i, int64_t v, unsigned known) {
    rt_mutable_ok(known, o);
    Bytes *b = (Bytes *)o;
    rt_index_ok(known, b->len, i);
    rt_byte_ok(known, v);
    uint8_t *restrict data = b->data;
    data[i] = (uint8_t)v;
}

RT_ACCESSOR int64_t rt_bytes_get_at_known(int64_t ptr, int64_t len, int64_t i, unsigned known) {
    rt_index_ok(known, len, i);
    return ((uint8_t *)(intptr_t)ptr)[i];
}

RT_ACCESSOR void rt_bytes_set_at_known(Obj *o, int64_t ptr, int64_t len, int64_t i, int64_t v,
                                       unsigned known) {
    rt_mutable_ok(known, o);
    rt_index_ok(known, len, i);
    rt_byte_ok(known, v);
    ((uint8_t *)(intptr_t)ptr)[i] = (uint8_t)v;
}

/* The index is the only check these make, so it is the one that is known. */
RT_ACCESSOR int64_t rt_str_byte_at_known(Obj *o, int64_t i, unsigned known) {
    const Str *s = (const Str *)o;
    rt_index_ok(known, s->len, i);
    return (unsigned char)s->data[i];
}

RT_ACCESSOR int64_t rt_str_byte_at_ptr_known(int64_t ptr, int64_t len, int64_t i,
                                             unsigned known) {
    rt_index_ok(known, len, i);
    return ((const unsigned char *)(intptr_t)ptr)[i];
}

void    rt_bytes_push(Obj *o, int64_t v);
int64_t rt_bytes_pop(Obj *o);
void    rt_bytes_clear(Obj *o);
void    rt_bytes_truncate(Obj *o, int64_t n);    /* keep the first `n` */
void    rt_bytes_drop_front(Obj *o, int64_t n);  /* remove the first `n` */
void    rt_bytes_extend(Obj *o, Obj *more);
void    rt_bytes_extend_str(Obj *o, Obj *text, int64_t from, int64_t to);
bool    rt_bytes_eq(Obj *a, Obj *b);
Obj    *rt_bytes_clone(Obj *o);
Obj    *rt_bytes_substr(Obj *o, int64_t from, int64_t to);
int64_t rt_bytes_find(Obj *o, Obj *needle);
bool    rt_bytes_starts_with(Obj *o, Obj *p);
bool    rt_bytes_ends_with(Obj *o, Obj *p);
Obj    *rt_bytes_trim(Obj *o);
Obj    *rt_bytes_case(Obj *o, bool upper);
Obj    *rt_bytes_repeat(Obj *o, int64_t n);
Obj    *rt_bytes_split(Obj *o, Obj *sep);
Obj    *rt_bytes_join(Obj *parts, Obj *sep);
Obj    *rt_bytes_hex(Obj *o);                    /* a str */
bool    rt_bytes_utf8(Obj *o, Obj **out);        /* a str, if valid UTF-8 */
Obj    *rt_str_to_bytes(Obj *s);

/* A hash map. Keys are `int` or `str`; the compiler restricts it, because
 * hashing a user type would need a Hashable interface that does not exist
 * yet. Open addressing with linear probing, which keeps the whole table in
 * one allocation and needs no per-entry node.
 *
 * `get` on a missing key TRAPS, the same as an out-of-range index: there is
 * no null to return, so the honest options are trap or force every read
 * through a check. `has` is there for the check. */
enum { SLOT_EMPTY = 0, SLOT_FULL = 1, SLOT_DEAD = 2 };

/* `vt` is the method table of a value that is an interface value, and 0
 * otherwise. It shares the word with `state`: a table is static data of the
 * program, whose address has no bits above 55 on any target. */
typedef struct {
    int64_t  k;
    int64_t  v;
    uint64_t state : 8;
    uint64_t vt : 56;
} MapSlot;

/* What a key is, which decides how it is hashed and compared. Three cases
 * rather than the `key_is_str` flag this used to be, because a user type is
 * a third kind and two bools would have had a fourth, meaningless state. */
typedef enum {
    MK_INT = 0, /* an int, a bool, a float's bits: hashed as a word    */
    MK_STR = 1, /* a str: hashed over its bytes, compared by value     */
    MK_OBJ = 2, /* a user type: its own `hash` and `eq` (rt.h TypeInfo)*/
} MapKey;

/* Public for the same reason as rt_arr_val_type: a module constant's map is
 * a static Map whose table the compiler has already hashed. Everything else
 * reaches a map through the functions below. */
typedef struct {
    Obj      hdr;
    MapSlot *slots;
    int64_t  cap;
    int64_t  len;      /* live entries */
    int64_t  used;     /* live + tombstones, for the load factor */
    const TypeInfo *key_ty;  /* NULL: keys that are values */
    const TypeInfo *val_ty;  /* NULL: values that are; &rt_iface_type: see Arr */
    uint8_t  key;      /* a MapKey */
    uint32_t walks;    /* the loops that go over it now (rt_map_enter) */
} Map;

extern const TypeInfo rt_map_type;

Obj    *rt_map_new(int64_t key, const TypeInfo *key_ty, const TypeInfo *val_ty);
Obj    *rt_map_clone(Obj *o);         /* shallow, like rt_seq_clone */
void    rt_map_set(Obj *o, int64_t k, int64_t v);
void    rt_map_set2(Obj *o, int64_t k, RtIface v);
int64_t rt_map_find(Obj *o, int64_t k);
bool    rt_map_has(Obj *o, int64_t k);
void    rt_map_remove(Obj *o, int64_t k);
RT_ACCESSOR int64_t rt_map_len(Obj *o) {
    return ((const Map *)o)->len;
}

Obj    *rt_map_keys(Obj *o);
Obj    *rt_map_values(Obj *o);
void    rt_map_clear(Obj *o);

/* `for (K k, V v in m)` (docs/reference.md 5.5) goes over the slots where
 * they are, so no entry may move while it runs. Removing one only marks its
 * slot, and replacing a value finds the slot by its key. A new key and
 * `clear` need the table: they look at `walks` and trap.
 *
 * The compiler leaves rt_map_enter and rt_map_leave out of a loop that can
 * change no map of the type (src/middle/map_loops.rs). A frozen map is not
 * counted: it cannot change, other threads may read it, and a module
 * constant is in memory that cannot be written. So rt_map_enter says whether
 * it counted, and rt_map_leave is given that. */
RT_ACCESSOR int64_t rt_map_enter(Obj *o) {
    if ((o->flags & RC_F_FROZEN) != 0) return 0;
    ((Map *)o)->walks++;
    return 1;
}

RT_ACCESSOR void rt_map_leave(Obj *o, int64_t took) {
    if (took != 0) ((Map *)o)->walks--;
}

/* Behind the last slot that can hold an entry. */
RT_ACCESSOR int64_t rt_map_end(Obj *o) {
    return ((const Map *)o)->cap;
}

RT_ACCESSOR int64_t rt_insmap_end(Obj *o) {
    return ((const Map *)o)->used;
}

/* The first entry at `i` or behind it; `end` if there is none. */
RT_ACCESSOR int64_t rt_map_next(Obj *o, int64_t i, int64_t end) {
    const MapSlot *s = ((const Map *)o)->slots;
    while (i < end && s[i].state != SLOT_FULL) i++;
    return i;
}

/* `i` is what rt_map_next gave, or rt_map_find if that is not -1. */
RT_ACCESSOR const MapSlot *rt_map_slot(Obj *o, int64_t i) {
    const Map *m = (const Map *)o;
    RT_PROVEN(i >= 0 && i < m->cap && m->slots[i].state == SLOT_FULL, "map entry");
    return &m->slots[i];
}

RT_ACCESSOR int64_t rt_map_key_at(Obj *o, int64_t i) {
    return rt_map_slot(o, i)->k;
}

RT_ACCESSOR int64_t rt_map_val_at(Obj *o, int64_t i) {
    return rt_map_slot(o, i)->v;
}

RT_ACCESSOR RtIface rt_map_val_at2(Obj *o, int64_t i) {
    const MapSlot *s = rt_map_slot(o, i);
    return (RtIface){ (Obj *)(intptr_t)s->v, (const RtVt *)(intptr_t)s->vt };
}

/* An OrderedMap is a Map whose slots are used from the front, in the order
 * the keys were first set: `used` of them, of which a removed one stays
 * SLOT_DEAD until the next growth packs the rest. Above 8 slots a hash index
 * of `2 * cap` words follows them in the same block (rt.c, "OrderedMap").
 * So everything that only walks the slots -- len, keys, values, drop
 * -- is the Map's own function, and the ones here are those that search or
 * have to know the size of the block.
 *
 * In C it is an insmap, for insertion order. `ordered` in a TypeInfo and
 * `_ord` in a name are about the order in which destructors run: an
 * OrderedMap is released that way only when a key or value may run one, and
 * its type is then rt_insmap_ord_type, as for a Map. */
extern const TypeInfo rt_insmap_type;

Obj    *rt_insmap_new(int64_t key, const TypeInfo *key_ty, const TypeInfo *val_ty);
/* lib/encoding/json.m31 (rt.c). */
void    rt_list_room(Obj *l, int64_t n); /* capacity for `n` elements of one slot */
void    rt_list_put(Obj *l, int64_t place, Obj *from, int64_t start); /* no references */
void    rt_list_take(Obj *l, Obj *from, int64_t start);
void    rt_map_take(Obj *m, Obj *names, int64_t start, Obj *values);

/* What json.stringify walks a document with: the entries of a list or of an
 * OrderedMap by position, each read where it is. Where an entry was removed
 * there is a slot without one. */
RT_ACCESSOR int64_t rt_map_slots(Obj *o) {
    return ((const Map *)o)->used;
}

RT_ACCESSOR bool rt_has_slot(Obj *o, int64_t i) {
    const Map *m = (const Map *)o;
    if (i < 0 || i >= m->used) rt_trap("index out of range");
    return m->slots[i].state == SLOT_FULL;
}

RT_ACCESSOR Obj *rt_key_at(Obj *o, int64_t i) {
    if (!rt_has_slot(o, i)) rt_trap("index out of range");
    return (Obj *)(intptr_t)((const Map *)o)->slots[i].k;
}

/* Of `members` if there is no `i` in `items`, which is then empty. */
RT_ACCESSOR Obj *rt_entry_at(Obj *items, Obj *members, int64_t i) {
    const Lst *l = (const Lst *)items;
    const Map *m = (const Map *)members;
    if (i >= 0 && i < l->len) return (Obj *)(intptr_t)rt_lst_slots(items)[i];
    if (i < 0 || i >= m->used) rt_trap("index out of range");
    return (Obj *)(intptr_t)m->slots[i].v;
}

/* Text written into a `bytes` that has the room for it already
 * (lib/encoding/json.m31, lib/__floatfmt.m31). */
RT_ACCESSOR void rt_put_word(Obj *o, int64_t at, int64_t word) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    if (at < 0 || at > b->len - 8) rt_trap("index out of range");
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    word = (int64_t)__builtin_bswap64((uint64_t)word);
#endif
    __builtin_memcpy(b->data + at, &word, 8);
}

/* A block of 16 bytes may be read past the end of an object if it does not
 * reach the next page. Not in a build that reports such a read. */
#if defined(__SANITIZE_ADDRESS__) || defined(__SANITIZE_THREAD__)
#define RT_READS_PAST 0
#elif defined(__has_feature)
#if __has_feature(address_sanitizer) || __has_feature(thread_sanitizer) || __has_feature(memory_sanitizer)
#define RT_READS_PAST 0
#endif
#endif
#ifndef RT_READS_PAST
#define RT_READS_PAST 1
#endif

/* The 16 bytes from `out[at]` on become the ones of `text` from `from` on.
 * Where the text ends before that, the rest of them is anything. */
RT_ACCESSOR void rt_put_text(Obj *o, int64_t at, Obj *text, int64_t from) {
    rt_check_mutable(o);
    Bytes *b = (Bytes *)o;
    const Str *s = (const Str *)text;
    if (at < 0 || at > b->len - 16 || from < 0 || from > s->len) rt_trap("index out of range");
    const char *src = s->data + from;
    if (s->len - from >= 16 || (RT_READS_PAST && ((uintptr_t)src & 4095) <= 4096 - 16)) {
        __builtin_memcpy(b->data + at, src, 16);
    } else {
        __builtin_memcpy(b->data + at, src, (size_t)(s->len - from));
    }
}

void    rt_bytes_room(Obj *o, int64_t size); /* at least `size` long; what is new is anything */
Obj    *rt_bytes_to_text(Obj *o, int64_t to);
Obj    *rt_insmap_clone(Obj *o);
void    rt_insmap_set(Obj *o, int64_t k, int64_t v);
void    rt_insmap_set2(Obj *o, int64_t k, RtIface v);
int64_t rt_insmap_find(Obj *o, int64_t k);
bool    rt_insmap_has(Obj *o, int64_t k);
void    rt_insmap_remove(Obj *o, int64_t k);
void    rt_insmap_clear(Obj *o);
int64_t rt_list_pop(Obj *o);
void    rt_list_insert(Obj *o, int64_t i, int64_t v);
int64_t rt_list_remove_at(Obj *o, int64_t i);
RtIface rt_list_pop2(Obj *o);
void    rt_list_insert2(Obj *o, int64_t i, RtIface v);
RtIface rt_list_remove_at2(Obj *o, int64_t i);
void    rt_list_clear(Obj *o);
void    rt_seq_reverse(Obj *o);
void    rt_sort_int(Obj *o);
void    rt_sort_str(Obj *o);
void    rt_sort_float(Obj *o);
/* Order the elements by their own type's `cmp` (TypeInfo above). */
void    rt_sort_obj(Obj *o);
/* How a sequence's elements compare. A slot is one machine word whatever it
 * holds, so the caller has to say what is in it. */
enum { SEQ_WORD = 0, SEQ_STR = 1, SEQ_FLOAT = 2 };
bool    rt_seq_contains(Obj *o, int64_t v, int kind);
int64_t rt_seq_index_of(Obj *o, int64_t v, int kind);

/* ---- concurrency -------------------------------------------------------
 *
 * Green threads (docs/concurrency-decision.md, Phases 1-3 wired to `spawn`):
 * every `spawn` is a green thread on a process-wide scheduler, never an OS
 * thread -- see rt_spawn below and runtime/scheduler.h. `Chan`'s send/recv
 * park the calling green thread instead of blocking the carrier OS thread
 * (rt.c's rt_chan_send/rt_chan_recv) -- the channel surface itself did not
 * change, exactly as this section used to promise it would not.
 *
 * A slot is 64 bits. The compiler knows the element type statically, so an
 * int rides in the slot directly and a reference rides as its pointer --
 * there is no tagging and no dynamic type test.
 *
 * Values are MOVED across a channel: the sender gives up its reference and
 * the receiver acquires it, with no retain or release in between. That is
 * what keeps rc_inc/rc_dec non-atomic.
 *
 * The channel itself is shared, and is the one object with an ATOMIC count:
 * its header says RC_F_IMMORTAL and the count lives in the Chan (rt.c,
 * rt_chan_new). It is freed with its last reference, and releases what is
 * still queued in it when it is -- `elem` is the values' TypeInfo, as in an
 * Arr, and a channel of interface values keeps two slots for each. */
typedef struct Chan Chan;

Chan *rt_chan_new(int64_t capacity, const TypeInfo *elem);
void  rt_chan_send(Chan *c, int64_t slot);
int64_t rt_chan_recv(Chan *c);
void  rt_chan_send2(Chan *c, RtIface v);
RtIface rt_chan_recv2(Chan *c);
void  rt_chan_close(Chan *c);
void  rt_chan_drop(Chan *c);

/* Spawn a green thread running `entry(arg)`, on the process-wide scheduler
 * (lazily created on first use -- rt_global_scheduler() in rt.c). `spawn`
 * always means this now; there is no OS-thread spawn left (see
 * docs/concurrency-decision.md's "The decision being made here" for why a
 * conditional spawn was rejected). */
void rt_spawn(void (*entry)(void *), void *arg);

/* The whole of `main` -- source order at the top level, emitted as `$main`
 * -- also runs as a green thread (id 0 on the scheduler), not on the raw OS
 * thread, which is what lets a `Chan`/`net` call made before any `spawn`
 * park against something. Called exactly once, from generated `main()`:
 * creates the scheduler, spawns `entry` as its first green thread, waits
 * for it and everything it (transitively) spawns to finish -- including
 * spawns made after `entry` itself has returned -- then shuts the scheduler
 * down. See rt.c for why "spawned count caught up with completed count" is
 * an exact, race-free quiescence signal here and not an approximation. */
void rt_run_program(void (*entry)(void));

/* Aborts with "trap: <msg>" on stderr and exit status 134 (SIGABRT).
 * Out-of-line and _Noreturn so the checks below stay cheap. `cold` too, not
 * just _Noreturn -- docs/const-decision.md, "Cost, measured": gcc counted an
 * un-attributed trap call against the size of every function that reaches it
 * and stopped inlining the caller, a 70% slowdown that `__attribute__((cold))`
 * on rt_frozen_trap (above) fixed outright. `a[i]`'s bounds check (rt.h,
 * rt_index_get/rt_index_set/rt_bytes_get/rt_bytes_set) reaches this one on
 * every element access, so it gets the same attribute for the same reason. */
__attribute__((cold)) _Noreturn void rt_trap(const char *msg);

/* Traps unless `o` is the only reference to its object.
 *
 * A value crossing a thread boundary must be UNIQUE, or two threads end up
 * mutating one non-atomic refcount -- which is the race the whole
 * moved-not-shared design exists to prevent. The compiler refuses the cases
 * it can see; this catches the ones it cannot, such as a local that was
 * aliased earlier. Immortal objects pass: nothing ever counts them. */
void rt_check_unique(Obj *o, const TypeInfo *ty);

/* ---- the stack check ----------------------------------------------------
 *
 * docs/concurrency-decision.md, "Stacks: fixed, but not limited". A green
 * thread's stack is a fixed piece of address space with no guard page, so a
 * million of them cost ~1000 mappings instead of ~2 million. Emitted code
 * checks for itself that it stays inside; src/middle/probe.rs decides which
 * functions have to, and for how much room.
 *
 * `rt_stack_limit` is the lowest address that code may run down to on the
 * green thread this OS thread is running: the base of its stack plus the
 * guard zone (RT_STACK_GUARD, runtime/greenthread.h). A check that passes
 * promises that much room below it, and everything that does not check runs
 * in there: small functions of the program, and every runtime function, whose
 * frames and those of what it calls have to fit in 16 KiB.
 *
 * It is set for the whole life of a compiled program, whose `main` is a green
 * thread as well (rt_run_program). On any other thread it is 0, which no
 * stack pointer is below.
 *
 * THE READ MUST NOT BE C. A green thread may park in the middle of a function
 * and wake on another OS thread. C has no notion of that: a compiler computes
 * the address of a thread-local once in a function and keeps it, and clang
 * did, so that a check later in the same function (one that came with an
 * inlined callee) read the limit of the OS thread the function had left. The
 * result was a "stack overflow" a few frames into a fresh stack, in well over
 * half of all runs (docs/concurrency-decision.md has the account). So the
 * limit is read by an instruction the compiler cannot see into, through the
 * thread register, afresh every time. `volatile` keeps it from being merged
 * with another one. Where there is no such instruction here, the check is a
 * call into the runtime's own translation unit, which does the same. */
extern _Thread_local uintptr_t rt_stack_limit;

/* Called when a check fails. Traps with a clear message. */
__attribute__((cold)) _Noreturn void rt_stack_probe_slow(void);

#if defined(__x86_64__) && defined(__linux__)
#define RT_STACK_CHECK_INLINE 1

/* Whether the stack pointer, `size` bytes further down, is below the limit. */
static inline __attribute__((always_inline)) bool rt_stack_below(size_t size) {
    bool low;
    if (__builtin_constant_p(size) && size == 0) {
        __asm__ volatile("cmpq %%fs:rt_stack_limit@tpoff, %%rsp" : "=@ccb"(low));
    } else {
        uintptr_t sp;
        __asm__ volatile("movq %%rsp, %0" : "=r"(sp));
        sp -= size;
        __asm__ volatile("cmpq %%fs:rt_stack_limit@tpoff, %1" : "=@ccb"(low) : "r"(sp));
    }
    return low;
}

#elif defined(__aarch64__) && defined(__linux__)
#define RT_STACK_CHECK_INLINE 1

static inline __attribute__((always_inline)) bool rt_stack_below(size_t size) {
    uintptr_t limit, sp;
    __asm__ volatile("mrs %0, tpidr_el0\n\t"
                     "add %0, %0, #:tprel_hi12:rt_stack_limit, lsl #12\n\t"
                     "ldr %0, [%0, #:tprel_lo12_nc:rt_stack_limit]\n\t"
                     "mov %1, sp"
                     : "=&r"(limit), "=r"(sp));
    return sp - size < limit;
}

#else
#define RT_STACK_CHECK_INLINE 0
__attribute__((noinline)) bool rt_stack_below(size_t size);
#endif

#ifdef RT_COUNT_OPS
void rt_count_stack_check(void);
#else
#define rt_count_stack_check() ((void)0)
#endif

/* What a function asks on entry that needs `size` bytes besides the guard
 * zone: its frame when that is large, and room for a C library it calls. */
static inline __attribute__((always_inline)) void rt_stack_check_frame(size_t size) {
    rt_count_stack_check();
    if (__builtin_expect(rt_stack_below(size), 0)) rt_stack_probe_slow();
}

static inline __attribute__((always_inline)) void rt_stack_check(void) {
    rt_stack_check_frame(0);
}

/* Whether a function that is at most `n - base + 1` levels deep, for an `n`
 * from `lo` to `most`, may run without a check on each level of `frame` bytes
 * (src/middle/bounded.rs). */
static inline __attribute__((always_inline)) bool rt_stack_fits(int64_t n, int64_t lo, int64_t base,
                                                               int64_t most, int64_t frame) {
    if (n < lo || n > most) return false;
    int64_t levels = n > base ? n - base + 1 : 1;
    return !rt_stack_below((size_t)(levels * frame));
}

/* ---- blocking FFI, Phase 3 (docs/concurrency-decision.md, "Blocking FFI")
 *
 * `O_NONBLOCK` is a no-op on a regular file and `getaddrinfo` is synchronous
 * by specification, so any foreign (`prim`) call might block the OS thread
 * underneath it for an arbitrary time. src/back/emit_c/mod.rs wraps every such call
 * site in rt_enter_blocking()/rt_exit_blocking() -- unconditionally, the
 * same "always correct, always emitted" discipline the stack probe above
 * uses, and for the same reason: this header, and rt.c's implementation of
 * these two functions, are linked into EVERY compiled program, whether or
 * not it uses the Phase 2/3 scheduler at all, so the common case (no
 * scheduler) has to be free.
 *
 * The mechanism is the same shape as rt_stack_limit just above: a
 * thread-local the compiler-emitted call site touches with no argument to
 * pass, because src/back/emit_c/mod.rs has no way to know, at a `prim` call site,
 * which carrier (if any) is running on this OS thread. `rt_blocking_rec` is
 * NULL on every OS thread that never registered one -- which, absent a
 * scheduler, is every thread there is -- and on such a thread both
 * functions below are a null check and nothing else.
 *
 * A carrier (runtime/scheduler.c) registers one rt_blocking_rec_t per
 * carrier OS thread, once, before it ever dispatches a green thread
 * (rt_blocking_register), and a monitor thread (runtime/monitor.c) polls
 * every registered carrier's record: a nonzero `blocking_since_ns` older
 * than its timeout means that carrier is stuck in a foreign call, and its
 * local buffer of queued-but-not-yet-run green threads is hinted away to a
 * backup carrier so they are not starved by the one carrier's blocking
 * syscall. See runtime/monitor.h for the full mechanism. */
typedef struct rt_blocking_rec {
    /* 0 = not currently inside a blocking FFI call. Otherwise a
     * CLOCK_MONOTONIC nanosecond timestamp of when the current call
     * entered -- never wall-clock time, which can jump backwards and would
     * make "how long has this been blocking" unanswerable. */
    _Atomic uint64_t blocking_since_ns;
} rt_blocking_rec_t;

extern _Thread_local rt_blocking_rec_t *rt_blocking_rec;

/* Called once by a carrier, on its own OS thread, before it dispatches any
 * green thread -- sets rt_blocking_rec for THIS thread only, exactly like
 * rt_fiber_switch sets rt_stack_limit. `rec`'s storage is owned by the
 * caller (the scheduler) and must outlive every call this carrier makes to
 * rt_enter_blocking/rt_exit_blocking, i.e. for the carrier's whole life. */
void rt_blocking_register(rt_blocking_rec_t *rec);

/* Emitted immediately before/after every `prim` call site (src/back/emit_c/mod.rs).
 * A plain, uncontended atomic store on the fast path when nobody is
 * watching (rt_blocking_rec == NULL: no-op; non-NULL: one relaxed-adjacent
 * store), so the cost of instrumenting every FFI call is negligible for a
 * program that never uses the scheduler. */
void rt_enter_blocking(void);
void rt_exit_blocking(void);

/* Checked arithmetic. int is 64-bit and overflow TRAPS -- docs/ir-v0.md §3.
 * The operators never wrap; wrapping is a separately named method
 * (`a.wrapping_add(b)`, below), so a wrap is always visible in the source.
 *
 * __builtin_*_overflow is gcc 5+ and clang 3.8+. Verified 2026-09-18:
 * identical values and identical trap behaviour under gcc and clang at -O0
 * and -O2, exit 134, no warnings. */
static inline int64_t rt_iadd(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_add_overflow(a, b, &r)) rt_trap("integer overflow in +");
    return r;
}

static inline int64_t rt_isub(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_sub_overflow(a, b, &r)) rt_trap("integer overflow in -");
    return r;
}

static inline int64_t rt_imul(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_mul_overflow(a, b, &r)) rt_trap("integer overflow in *");
    return r;
}

/* Division has two trapping cases, and the second one is the reason this is
 * not just `a / b`: INT64_MIN / -1 is undefined behaviour in C, and on x86 it
 * faults with SIGFPE rather than producing a value. Trapping deliberately
 * turns both into the same diagnosable failure. */
static inline int64_t rt_idiv(int64_t a, int64_t b) {
    if (b == 0) rt_trap("division by zero");
    if (a == INT64_MIN && b == -1) rt_trap("integer overflow in /");
    return a / b;
}

static inline int64_t rt_irem(int64_t a, int64_t b) {
    if (b == 0) rt_trap("remainder by zero");
    if (a == INT64_MIN && b == -1) rt_trap("integer overflow in %");
    return a % b;
}

/* The same where the compiler has proved that nothing can go wrong: the C
 * operator. Signed on purpose, src/middle/prove.rs says why; the unsigned
 * divisions are for two operands that are never negative. */
static inline bool rt_add_fits(int64_t a, int64_t b) {
    int64_t r;
    return !__builtin_add_overflow(a, b, &r);
}

static inline bool rt_sub_fits(int64_t a, int64_t b) {
    int64_t r;
    return !__builtin_sub_overflow(a, b, &r);
}

static inline bool rt_mul_fits(int64_t a, int64_t b) {
    int64_t r;
    return !__builtin_mul_overflow(a, b, &r);
}

static inline int64_t rt_plain_add(int64_t a, int64_t b) {
    RT_PROVEN(rt_add_fits(a, b), "overflow in +");
    return a + b;
}

static inline int64_t rt_plain_sub(int64_t a, int64_t b) {
    RT_PROVEN(rt_sub_fits(a, b), "overflow in -");
    return a - b;
}

static inline int64_t rt_plain_mul(int64_t a, int64_t b) {
    RT_PROVEN(rt_mul_fits(a, b), "overflow in *");
    return a * b;
}

static inline int64_t rt_plain_div(int64_t a, int64_t b) {
    RT_PROVEN(b != 0 && (a != INT64_MIN || b != -1), "divisor in /");
    return a / b;
}

static inline int64_t rt_plain_rem(int64_t a, int64_t b) {
    RT_PROVEN(b != 0 && (a != INT64_MIN || b != -1), "divisor in %");
    return a % b;
}

static inline int64_t rt_plain_udiv(int64_t a, int64_t b) {
    RT_PROVEN(a >= 0 && b > 0, "sign in /");
    return (int64_t)((uint64_t)a / (uint64_t)b);
}

static inline int64_t rt_plain_urem(int64_t a, int64_t b) {
    RT_PROVEN(a >= 0 && b > 0, "sign in %");
    return (int64_t)((uint64_t)a % (uint64_t)b);
}

/* Bit operations -- reference §6.1. They are operations on the 64-bit
 * pattern, not on the number, so none of them traps on "overflow"; only a
 * shift count outside 0..63 traps, because C leaves that undefined and the
 * hardware disagrees about it (x86 masks the count to 6 bits, so `1 << 64`
 * would quietly be 1). That bounds check branches on `n`, never on `a` --
 * see rt_ishr below for why that distinction is load-bearing.
 *
 * Nothing here relies on signed behaviour C leaves open. Shifting a negative
 * value left is undefined, so the shift is done on uint64_t. Converting a
 * uint64_t above INT64_MAX back to int64_t is implementation-defined, so it
 * goes back by bit pattern, the way rt_i2f does. */
static inline int64_t rt_u2i(uint64_t u) {
    int64_t n;
    __builtin_memcpy(&n, &u, sizeof n);
    return n;
}

static inline int64_t rt_iand(int64_t a, int64_t b) { return a & b; }
static inline int64_t rt_ior(int64_t a, int64_t b)  { return a | b; }
static inline int64_t rt_ixor(int64_t a, int64_t b) { return a ^ b; }

static inline int64_t rt_plain_shl(int64_t a, int64_t n) {
    RT_PROVEN(n >= 0 && n <= 63, "shift count in <<");
    return rt_u2i((uint64_t)a << n);
}

static inline int64_t rt_ishl(int64_t a, int64_t n) {
    if (n < 0 || n > 63) rt_trap("shift count out of range in <<");
    return rt_plain_shl(a, n);
}

/* Shifting a negative value right is implementation-defined in C, so the
 * sign extension has to be spelled out -- and it has to be spelled out
 * without branching on the sign of `a`. `a < 0 ? ~(~a >> n) : a >> n` (the
 * previous version of this function) is exactly such a branch: its taken
 * direction is correlated with the value being shifted, which is a real
 * timing side channel the moment this function is ever used on secret data
 * (found in review while building this project's SSH crypto -- a language
 * whose stdlib includes cryptographic primitives cannot have this in its
 * runtime).
 *
 * The fix does the shift entirely in the unsigned domain, then ORs in the
 * sign-extension bits computed arithmetically instead of selected by branch:
 *   - `ua >> n` is a logical shift -- well-defined, no sign extension.
 *   - `sign_mask` is all-ones if `a` was negative, all-zero otherwise,
 *     computed as an unsigned subtraction (wraps by definition, no UB) on
 *     the sign bit alone -- no comparison, no branch.
 *   - the top `n` bits of that mask are what a logical shift is missing;
 *     `(sign_mask << (63 - n)) << 1` computes exactly those bits without
 *     ever shifting by 64, which would itself be UB at n = 0 if written as
 *     the more obvious `sign_mask << (64 - n)`. Splitting one full-width
 *     shift into two shifts of at most 63 sidesteps that entirely.
 * The only branch left is the bounds check on `n` above, and `n` -- a shift
 * count -- is structural (fixed by the algorithm: "rotate by 6", "shift by
 * 26") in every real use, never itself secret data. */
static inline int64_t rt_plain_shr(int64_t a, int64_t n) {
    RT_PROVEN(n >= 0 && n <= 63, "shift count in >>");
    uint64_t ua;
    __builtin_memcpy(&ua, &a, sizeof ua);
    uint64_t logical   = ua >> n;
    uint64_t sign_mask = (uint64_t)0 - (ua >> 63);
    uint64_t fill      = (sign_mask << (63 - n)) << 1;
    return rt_u2i(logical | fill);
}

static inline int64_t rt_ishr(int64_t a, int64_t n) {
    if (n < 0 || n > 63) rt_trap("shift count out of range in >>");
    return rt_plain_shr(a, n);
}

/* Wrapping arithmetic, for hashes and PRNGs, which are defined modulo 2^64.
 * Unsigned arithmetic in C wraps by definition, so these are the checked
 * helpers above with the check taken out and the sign taken off. */
static inline int64_t rt_wrapping_add(int64_t a, int64_t b) {
    return rt_u2i((uint64_t)a + (uint64_t)b);
}

static inline int64_t rt_wrapping_sub(int64_t a, int64_t b) {
    return rt_u2i((uint64_t)a - (uint64_t)b);
}

static inline int64_t rt_wrapping_mul(int64_t a, int64_t b) {
    return rt_u2i((uint64_t)a * (uint64_t)b);
}

/* `a.unsigned_mul_high(b)`: the high half of the 128-bit product of the two
 * 64-bit patterns. __extension__ keeps -pedantic quiet about __int128. */
static inline int64_t rt_unsigned_mul_high(int64_t a, int64_t b) {
    __extension__ typedef unsigned __int128 rt_u128;
    return rt_u2i((uint64_t)(((rt_u128)(uint64_t)a * (uint64_t)b) >> 64));
}

/* `a.rotr32(n)` and `a.rotl32(n)`: the low 32 bits of `a`, rotated. Like the
 * shifts they branch on the count and never on `a`. gcc and clang make one
 * instruction of each. */
static inline int64_t rt_rotr32(int64_t a, int64_t n) {
    if (n < 0 || n > 31) rt_trap("rotate count out of range in rotr32");
    uint32_t v = (uint32_t)(uint64_t)a;
    return (int64_t)(uint32_t)(v >> n | v << (-(uint32_t)n & 31));
}

static inline int64_t rt_rotl32(int64_t a, int64_t n) {
    if (n < 0 || n > 31) rt_trap("rotate count out of range in rotl32");
    uint32_t v = (uint32_t)(uint64_t)a;
    return (int64_t)(uint32_t)(v << n | v >> (-(uint32_t)n & 31));
}

/* ---- heap watch ---------------------------------------------------------
 *
 * docs/heap-watch-design.md; runtime/heapwatch.c has the implementation.
 * In a heap watch build (-DRT_HEAPWATCH, RT_HEAPWATCH above) objects are
 * sampled and counted by allocation site in a ledger file the process
 * maps, which `m31c -heapwatch` reads, from a live process or a dead one;
 * epoch close and trace are there on request. What emitted code calls --
 * and in any other build, the same names as macros that are nothing: */

#if RT_HEAPWATCH

/* One source line of the program: a site's file and line. */
typedef struct {
    const char *file;
    uint32_t    line;
} RtHwLoc;

/* Called once by the emitted main, before the program's first statement:
 * the program's source lines, and its own site records (one per allocation
 * site of a user type, numbered 1, 2, ... in this order). Starts heap
 * watch in the mode M31_HEAPWATCH names: `ledger` (the default; `full` in
 * a test build), `full` with epoch close, or `0`, off. */
void rt_hw_program(const RtHwLoc *locs, uint32_t nlocs, const TypeInfo *const *slots,
                   uint32_t nslots);

/* The program is at source line `loc`: an object the runtime makes during
 * the next call -- a str for `concat`, a List for a literal -- is counted
 * against that line if it is sampled. It writes a thread-local, and a cached
 * address of one is the bug described at rt_stack_check: so on x86-64 Linux
 * it is one instruction the compiler cannot see into, addressing the
 * variable through %fs afresh every time, and elsewhere a call into the
 * runtime's own translation unit. */
extern _Thread_local uint32_t rt_hw_loc;
#if defined(__x86_64__) && defined(__linux__)
#define rt_hw_at(loc) __asm__ volatile("movl %0, %%fs:rt_hw_loc@tpoff" : : "ri"((uint32_t)(loc)) : "memory")
#else
void rt_hw_at(uint32_t loc);
#endif

/* heapwatch.forever(x): `o` lives as long as it likes on purpose, so its
 * age is not reported. It is still counted if it is sampled, still listed,
 * and still checked by epoch close and trace. */
void rt_hw_forever(Obj *o);

/* The scheduler's monitor calls this on every poll (runtime/scheduler.c):
 * the program's clock, the control page, the suspect scan. */
void rt_hw_tick(void);

/* Every reference store: `v` is about to be held by `h` -- a field of a user
 * type (`where` is its offset), or a collection's element, key or value
 * (the runtime's own stores call the same slow path). Heap watch has
 * something to do only when trace is on for anything (rt_hw_tracing), or
 * when `v` belongs to an epoch younger than `h`'s and has to be adopted
 * into it (the EPOCH field, above: larger outlives more). With the ledger
 * alone that is never, and a store pays one load and an untaken branch.
 * Emitted before every store of a reference into a field
 * (src/back/emit_c/inst.rs). */
extern uint8_t rt_hw_tracing;
/* What a store has to look at: 0 with the ledger alone, so a store pays one
 * load and an untaken branch; RT_HW_WATCH_EPOCHS with epoch close on, and
 * RT_HW_WATCH_TRACE while trace is on for anything. */
extern uint8_t rt_hw_watch;
#define RT_HW_WATCH_EPOCHS 1u
#define RT_HW_WATCH_TRACE 2u
void rt_hw_store_slow(Obj *h, Obj *v, uint32_t where);
void rt_hw_store_elem_slow(Obj *o, int64_t i, Obj *v);

static inline bool rt_hw_store_needs(const Obj *h, const Obj *v) {
    unsigned w = __atomic_load_n(&rt_hw_watch, __ATOMIC_RELAXED);
    if (__builtin_expect(w == 0, 1) || v == NULL) return false;
    /* The EPOCH fields compared in place: a larger one outlives more. An
     * immortal value never needs adopting. */
    return (w & RT_HW_WATCH_TRACE) != 0 ||
           ((v->flags & RC_F_IMMORTAL) == 0 && (h->hw & RC_EPOCH) > (v->hw & RC_EPOCH));
}

static inline void rt_hw_store(Obj *h, Obj *v, uint32_t where) {
    if (__builtin_expect(rt_hw_store_needs(h, v), 0)) rt_hw_store_slow(h, v, where);
}

/* The same for a store into an object made just before it, that nothing
 * else has seen (src/back/emit_c/func.rs): its epoch is the innermost, so
 * only trace has anything to do. */
static inline void rt_hw_store_fresh(Obj *h, Obj *v, uint32_t where) {
    if (__builtin_expect((__atomic_load_n(&rt_hw_watch, __ATOMIC_RELAXED) & RT_HW_WATCH_TRACE) != 0, 0)) {
        rt_hw_store_slow(h, v, where);
    }
}

/* The same for `o[i] = v` on a List or an Array: the slow path also takes
 * the element `v` replaces out of trace's table. */
static inline void rt_hw_store_elem(Obj *o, int64_t i, Obj *v) {
    if (__builtin_expect(rt_hw_store_needs(o, v), 0)) rt_hw_store_elem_slow(o, i, v);
}

/* Field `where` of `h` was cleared without a store (a payload taken out of
 * an enum to cross a thread boundary). */
void rt_hw_unstore(Obj *h, uint32_t where);

/* A new object already holding references no store put there -- an enum's
 * clone, a `const` snapshot's copy: trace records them. */
void rt_hw_fresh(Obj *o);

/* Epoch close (docs/heap-watch-design.md), with M31_HEAPWATCH=full. Every
 * task is an epoch, and heapwatch.epoch opens one inside a task; what an
 * epoch made and still counts when it closes is a leaked cycle, reported
 * -- and a trap in a test build (-DRC_DEBUG, or M31_HEAPWATCH_TRAP=1).
 *
 * rt_hw_send: `v` crosses to another task, after its uniqueness check; it
 * and what it reaches leave this task's books. rt_hw_receive: `v` arrived
 * (out of a channel, or as a spawned task's argument) and is counted here.
 * The other four bracket a task and a block; the scheduler and the emitted
 * trampolines call the task pair, lib/heapwatch.m31 the block pair. */
void rt_hw_send(Obj *v);
void rt_hw_receive(Obj *v);
void rt_hw_task_begin(const char *name);
void rt_hw_task_end(void);
void rt_hw_epoch_enter(Obj *name);
void rt_hw_epoch_leave(void);

/* Where the running task keeps its books: set by the scheduler around each
 * dispatch to the green thread's own three words (rt_green's `hw`), NULL on
 * any other thread. */
extern _Thread_local void *rt_hw_task_slot;

#else /* !RT_HEAPWATCH: every hook is nothing at all */

#define rt_hw_at(loc) ((void)(loc))
#define rt_hw_forever(o) ((void)(o))
#define rt_hw_store(h, v, where) ((void)(h), (void)(v))
#define rt_hw_store_fresh(h, v, where) ((void)(h), (void)(v))
#define rt_hw_store_elem(o, i, v) ((void)(o), (void)(i), (void)(v))
#define rt_hw_unstore(h, where) ((void)(h))
#define rt_hw_fresh(o) ((void)(o))
#define rt_hw_send(v) ((void)(v))
#define rt_hw_receive(v) ((void)(v))
#define rt_hw_task_begin(name) ((void)(name))
#define rt_hw_task_end() ((void)0)
#define rt_hw_epoch_enter(name) ((void)(name))
#define rt_hw_epoch_leave() ((void)0)

#endif /* RT_HEAPWATCH */

#endif /* RT_H */
