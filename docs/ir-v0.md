# IR v0 — the walking skeleton

The smallest IR that can carry a real program end to end: allocate a
refcounted value, pass it across a call boundary, drop it, print an integer.

Its job is not to be the final IR. Its job is to be **built and run before
anything is locked**, because three implementations of a paper IR all break at
integration time simultaneously, and then you are fixing one design in three
places with three different mental models of what it should have been.

Everything here is provisional except the ownership protocol in §5, which is
the part that is expensive to change later.

---

## 1. Shape

SSA with **block parameters**, not phi nodes. Same choice Cranelift makes: a
jump carries its arguments, so there is no separate phi list to keep in sync
with predecessor order, and no way to express a malformed phi.

```
func <name>(<param>: <type>, ...) -> <type> {
block0(<param>: <type>, ...):
    <value> = <op> <operands>
    ...
    <terminator>

block1(<param>: <type>, ...):
    ...
}
```

Every block ends in exactly one terminator. Every value is assigned exactly
once. Values are function-scoped (`v0`, `v1`, …); blocks are `block0`,
`block1`, …

## 2. Types

Surface types are lowercase keywords, as in Oro. They are **not** the same
thing as IR types, and keeping the two apart is deliberate.

| Surface | IR (today) | C |
|---|---|---|
| `int` | `i64` | `int64_t` |
| `float` | `f64` | `double` |
| `bool` | `i1` | `bool` |
| `str` | `ref` | `Obj *` |
| a **value enum** | `val(T)` | `T{n}v`, a struct |

**`ref` is the only managed type.** That is what makes the refcount pass
mechanical rather than clever: it inserts `rc_inc`/`rc_dec` for `ref`-typed
values and ignores everything else. No raw untyped pointer in v0 — you do not
need one yet, and adding it later is additive.

`val(T)` is the exception that keeps that sentence true rather than breaking
it. An enum whose payloads are all scalars is laid out as a tag and a union
and passed by copy: no header, no allocation, **no refcount**, so the pass
still has exactly one managed shape to look for. Which enums qualify, why
nothing a program can observe changes, and the four cases that are excluded
are in `docs/value-enums.md`. It is an optimisation: the surface language does
not know it happened.

Since JF3 there is a second managed shape, and it is an addition rather than
a reversal: a `val(T)` whose variants carry at most one `ref` each, and which
is never stored in a field, a payload or a slot (`docs/value-enums.md` §7).
The lowering emits `rc_inc`/`rc_dec` on such a value exactly where it would
emit them on a `ref`, and the C backend turns each into `rcv_inc_T<n>` /
`rcv_dec_T<n>`, a switch on the tag that retains or releases the one pointer
the live variant holds. So the pass is still mechanical: it asks one
question per value (`Lowerer::ir_managed`), and every ownership rule is the
one a `ref` follows. `docs/decisions/parity-ref-payload-enums.md` proposed
splitting the value into a tag and a `ref` instead; that would have kept one
managed shape but put a sentinel in every payload-free variant and two IR
values everywhere one is passed. The switch was the smaller change, and the
copy count (one retain per copy, as for a box) is the same.

### 2.1 What `int` promises, and what the IR may do with it

The IR is free to represent `int` as `i32`, `i64` or `i128` — narrowing where
it can prove the range fits, widening for intermediates — **on one condition:
observable behaviour must be identical.** Under that rule, width selection is
an optimisation, it needs no spec, and it can arrive at any time.

What must not vary is the surface promise. **`int` is 64-bit and traps on
overflow, on every target.** Not "whatever the hardware likes."

This distinction is worth being strict about, because the alternative is the
one mistake C is still paying for. If `int` is arch-dependent:

- the same program traps at different values on different machines, so the
  language has no single meaning and a freeze promises nothing;
- `corpus/core/*.out` becomes arch-dependent and the oracle stops being a
  fixed target;
- Go twins break, because Go's `int` is 64-bit on amd64/arm64 and 32-bit
  elsewhere — the twin would be comparing against a moving target too.

If an arch-native width is ever genuinely wanted, it should be a **separate
named type** (Rust spells it `isize`, Go spells it `int` and regrets the
collision), never a reinterpretation of `int`. Explicit `i32`/`i128` surface
types are additive and can come later; they do not change anything here.

## 3. Instructions

Sixteen.

### Constants

| Op | Signature | Notes |
|---|---|---|
| `iconst <n>` | → `i64` | |
| `bconst <b>` | → `i1` | |
| `sconst <s>` | → `ref` | string literal; **immortal**, see §5.4 |

### Arithmetic

| Op | Signature |
|---|---|
| `iadd a, b` | `(i64, i64) -> i64`, **traps on overflow** |
| `isub a, b` | `(i64, i64) -> i64`, **traps on overflow** |
| `imul a, b` | `(i64, i64) -> i64`, **traps on overflow** |
| `iand` `ior` `ixor a, b` | `(i64, i64) -> i64`, never trap |
| `ishl` `ishr a, n` | `(i64, i64) -> i64`, **trap on `n` outside 0..63**; `ishr` sign-extends, `ishl` discards what falls off |
| `wadd` `wsub` `wmul a, b` | `(i64, i64) -> i64`, wrap modulo 2^64 |
| `icmp <cond> a, b` | `(i64, i64) -> i1`, `cond ∈ {eq ne lt le gt ge}` |

**Overflow traps.** The operators never wrap. Hashes and PRNGs are defined
modulo 2^64, so the wrapping ops exist, but only behind a method whose name
says so (`a.wrapping_mul(b)`, reference §6.1): a wrap is always visible in
the source. They are emitted on `uint64_t`, where C defines the wrap.

Lowered to `__builtin_add_overflow` and friends, which are gcc 5+ and
clang 3.8+. The check is `static inline` in `rt.h` while `rt_trap` is
out-of-line and `_Noreturn`, so the compiler treats the trap edge as cold
and the hot path stays straight. Arithmetic is the hottest thing in the
language; a call per add would be indefensible.

Verified 2026-09-18: identical values and identical trap behaviour under gcc
and clang at `-O0` and `-O2`, exit status 134, no warnings.

**Checks that cannot fire** are removed by `src/middle/prove.rs`, from what
`src/middle/facts.rs` knows of each number: its range, which comparisons
hold where it is used, and how long an `Array`, a `str` and, between two
changes, a `List` or `bytes` is. The instruction then says so: `iadd.plain`
(`isub` `imul` `idiv` `irem` `ishl` `ishr` likewise, and `udiv` `urem` for two
operands that are never negative) is the plain C operator on `int64_t`, and
`rt_index_get_known_i` is `rt_index_get` with an index known to be in range
(`v`: a value known to be a byte; `m`: an object known not to be locked).
What a function is given is known too, because the program is complete:
`src/middle/world.rs` collects what every call, return and store passes on,
`src/middle/classes.rs` says which names can be one object, and
`src/middle/locks.rs` which objects can be locked while a function runs.
Nothing is ever assumed: a check stays wherever the proof is missing. A
function of the runtime counts as one that changes every length and every
field, and as one that may put anything into what it is given, until it is
named in `SAFE_CALLS` (`src/middle/hoist.rs`) or in `KEEPS_FIRST`
(`src/middle/classes.rs`). With
`M31C_KEEP_CHECKS=assert` in the environment of `m31c`, the program makes the
removed checks too, and one that fires ends it with `internal error: a
removed check was needed`. That is a bug of the compiler, and the build to
run the corpus with after a change to either file.

**Consequence for the oracle:** Go wraps here, so an overflowing program
cannot have a Go twin — the twin would print `-9223372036854775808` and be
confidently wrong about us. Overflow cases live in `corpus/traps/` with an
expected trap message instead. This is a clean split rather than a
compromise, and overflow tests are rare.

### Control flow

| Op | Signature |
|---|---|
| `jump blockN(args...)` | terminator |
| `brif c, blockN(args...), blockM(args...)` | terminator, `c: i1` |
| `ret v?` | terminator |

### Calls

| Op | Signature |
|---|---|
| `call f(args...) -> v?` | direct call; result optional |

Builtins (`print`, `concat`, …) and the built-in methods are ordinary
`call`s to runtime functions. This
keeps them out of the instruction set entirely, which is where they belong.

### Memory and refcounting

| Op | Signature | Notes |
|---|---|---|
| `alloc <size>` | → `ref` | refcount starts at 1 |
| `load r, <offset>` | `(ref, imm) -> i64 \| ref` | |
| `store r, <offset>, v` | `(ref, imm, val)` | |
| `rc_inc r` | `(ref)` | |
| `rc_dec r` | `(ref)` | frees at zero |

`alloc` and the construction of an enum may name an arena, `alloc type3 in v2`,
and a runtime function that builds something has a second name for it,
`rt_list_new_in`, which takes the arena as its first argument. In a program
that uses `Arena`, each store of a reference into an object that existed before
comes with `rt_arena_hold(object, value)`, and each reference taken out of one
with `rt_arena_unhold(object, value)` (src/middle/lower/arena.rs,
runtime/arena.c).

The same constructions may say `on stack`, and the runtime functions have a
third name, `rt_list_new_on`: the object is in the frame of the function, in a
place that the emitter declares for each such instruction. Its references are
not counted; `rc_inc` and `rc_dec` do nothing when they meet one. Its end is
written out, on each way out of the block: a call of its destructor,
`stack_dying v`, the release of what it holds (`rt_stack_drop(v)` where only
the runtime knows), and after all locals of the block `stack_dead v..`. Between
the two nothing but releases may use it, after the second nothing at all. That
is checked before the loop passes (src/middle/stack.rs), for every value that
may be the object or lead to it.

`stack(f(x))` is `r = rt_stack_room()`, a place in the frame with nothing in it
yet, and a call of `f$room(x, r)`. src/middle/stack_calls.rs makes that function
from `f`: the constructions that it returns say `at r`, and the runtime
functions have a fourth name, `rt_list_new_room`. A method called through an
interface gets one more dispatch slot. The end is written with `r`; where the
function may have had nothing to build, as for an `Option`, it is
`rt_stack_drop(r)`, which looks whether anything is there.

`i = rt_flat_at(list, n)` is the address of item `n` inside a `FlatList`. No
`rc_inc` or `rc_dec` names such a value; where the list could go away the list
itself is retained (src/middle/lower/flat.rs). A new item is built `on stack`,
or in a room, and `rt_flat_push(list, v)` or `rt_flat_set(list, n, v)` moves
what it holds into the list, so it has no end of its own. Before the loop passes
src/middle/flat.rs checks that no such value is kept, and puts
`m = rt_flat_use(i, "who")` and `rt_flat_done(i, m)` around each instruction
that may change the size of a list of that type while `i` is in use.

An `Array` of structs (`Rt::FlatArray`) is the same with a fixed size:
`a = rt_flat_array(n)` has room for `n` items, and `rt_flat_put(a, v)` moves one
after the other into it, `n` in all. Nothing changes its size, so there are no
marks. The items follow the array's own fields in one block of memory, or in the
frame (`rt_flat_array_on`), and `rt_flat_at` adds a constant to the address of
the array instead of reading where the items are.

## 4. Two forms of the IR

The IR is valid in two states, and the distinction matters:

- **pre-refcount** — what the frontend emits. No `rc_inc`/`rc_dec` anywhere.
- **post-refcount** — what a backend consumes. All refcount traffic explicit.

The refcount pass is the only thing that inserts these ops. **Backends never
reason about ownership** — they see explicit `rc_inc`/`rc_dec` and emit calls.
That is what keeps a second and third backend cheap, and it is why the
protocol below lives in one pass rather than being spread across emitters.

---

## 5. Ownership protocol

The part that is expensive to change. Everything else in this document is
cheap to revise.

### 5.1 Arguments are **borrowed**

The caller guarantees the argument stays alive for the duration of the call.
The callee does **not** decrement it, and does **not** need to increment it
just to use it. If the callee wants to keep the value past the call, it
performs its own `rc_inc`.

"Alive for the duration" means the caller holds a reference of its own that
no code run during the call can take away. Where the argument came from
decides whether it already has one:

  - **A local or a parameter** (or `this`): held by a frame -- this one, or
    a caller's, which is suspended for the whole call -- and no expression
    can reassign a local. Nothing is emitted.
  - **An owned temporary** (a call result, §5.2): held by the statement,
    which releases it after the call. Nothing more is emitted.
  - **A literal or a constant**: immortal (§5.4). Nothing is emitted.
  - **A value read out of a place** -- a field load (`h.p`, or a field named
    bare inside a method), an element load (`xs[i]`), or a value a built-in
    method hands back borrowed from its receiver: its only reference may be
    the place's, and the callee can reach the place (`f(h.p, h)` with `f`
    assigning `h.p`) and drop it. So the caller **holds** it: `rc_inc`
    immediately after the load, and `rc_dec` with the statement's other
    temporaries, after the call.

The retain goes immediately after the load, not just before the call,
because arguments are evaluated left to right: in `f(h.p, g(h))`, `g` can
replace `h.p` before `f` is entered.

The same rule covers every operand consumed after something else has run:
the receiver of a method (user, interface or built-in: `h.ps.push(g(h))`
must not push into a list `g` freed), both operands of an operator method,
the left operand of a built-in operator (`h.s + g(h)`), the operands of a
construction or collection literal, the collection of an index whose index
runs code, and the object of a field or element store whose value runs code.

A hold is skipped when it is provably unnecessary: when nothing evaluated
after the load -- no later operand, and not the operation itself -- can run
the program's own code. The runtime alone runs in between then, and the
runtime writes no field or element the program can see except by releasing
a reference; a release can run a destructor, so the built-in methods that
release (`clear` on a List; `clear`, `remove` and `set` on a Map or an
OrderedMap) count as running code in a program that declares a destructor.
The test for "can run code" is syntactic and conservative: any call,
construction or `?` can; a field, element or local read, a literal and a
built-in operator cannot. The rule and its reasoning live in
`src/middle/lower/hold.rs`.

A call is no such code when the callee changes nothing its caller can see: the
receiver, if there is one, is `const`, and each parameter is `const` or of a
type that never changes (`quiet`). Its operands are then held only if a later
operand asks for it. For a call through an interface the interface's own
signature decides, and every implementation has to keep to it.

A hold is also skipped when the place cannot be written while the operation
runs (docs/const-decision.md): the object it is read from is frozen, and a
store into a frozen object traps before anything is released, or it is a view
that nothing writes to:

  - any chain of elements read out of a module constant (`T[i]`, `G[i][j]`,
    `lib.T[i]`): a constant's whole graph is static and immortal;
  - any chain of fields and List or Array elements (`c.p`, `h.q.p`,
    `h.ps[i].x`, a promoted field) out of a local or parameter that is
    named by a `const` block active at that point, that was bound by a
    `const` declaration, or that is a `const` parameter, and out of `this`
    and its bare fields in a `const` method (views, reference §4.2:
    src/middle/views.rs); or out of a local or
    parameter whose type is a `const type`, or `this` and its bare fields
    in a method of one (every instance is frozen for good, reference
    §3.3a).

The whole chain for the second, because every freeze and every view is deep: a `const`
block freezes everything the named object reaches, and a snapshot shares
only parts frozen for good, copying any part a block froze
(docs/const-decision.md, "The deep freeze, as implemented"). A field read
through `this` or a bare field name inside a method that is not `const`, of a
type that is not, is still held: whether the receiver is frozen is not
visible there.

A call that lends an argument to a view stands between `rt_freeze_enter` and
`rt_freeze_leave` of that argument when another argument could be a second
name for a part of it (src/middle/views.rs, `lock`). A method that says
`const` where the interface does not is reached through a function named
`T.m$view<slot>`, which has that lock around its one call.

`rt_view` stands for `rt_snapshot` where a `const` local needs no copy
(`view_locals`): it takes the +1 and gives back the same object, unfrozen.

### 5.2 Returns are **owned (+1)**

The callee hands back a value the caller is responsible for eventually
`rc_dec`-ing.

### 5.3 Why this split

It is Swift's default (`guaranteed` arguments, `owned` returns) and it is the
one that minimises traffic on the common path: passing a value you already
hold, to a function that only reads it, costs **nothing**. The alternative
(+1 arguments) makes every call site retain and every callee release — correct,
symmetric, and slower on exactly the pattern that dominates real code.

The cost is that the caller must keep the value alive across the call, which
constrains where the refcount pass may place a `rc_dec`. That constraint is
easy to satisfy and easy to verify; the traffic is not easy to win back.

### 5.4 Literals are immortal

`sconst` yields an object with the `RC_F_IMMORTAL` flag in its header.
`rc_inc` and `rc_dec` both early-return on it.

The alternative — teaching the refcount pass that literals are special — was
rejected. **`rc_dec` is emitted uniformly and the runtime decides.** One way to
do each thing: the pass never asks where a `ref` came from.

Immortal objects are never counted in `__rc_live`, because only `alloc`
increments the tracker. That keeps the invariant in `runtime/rc_debug.h`
meaningful: it counts heap objects that must be freed, and nothing else.

### 5.5 Non-atomic

v0 is single-threaded and `rc_inc`/`rc_dec` are plain increments. Making them
atomic later is a change to **two runtime functions**, not to the IR and not
to the emitter — *provided* no backend ever inlines the refcount operation by
hand. That is a rule, not a preference.

### 5.6 Moves across a thread boundary

§5.5 holds only while one thread can reach a value at a time. `send` and
`spawn` are the two places a reference can leave the thread that made it, so
they **move**: the sender's reference becomes the receiver's, with no
`rc_inc` and no `rc_dec` in between. Using the local afterwards is a compile
error.

A move may only take a value the current block **owns**:

  - an owned temporary (a call result, §5.2) — moved directly;
  - a local declared in *this* block — moved, and marked moved.

Everything else is refused at compile time. A parameter is borrowed (§5.1),
so the caller still holds it. A local from an enclosing block is refused too:
the move is a property of the *program point*, but the local outlives it, so
a loop body or one arm of an `if` would move the same reference twice. The
diagnostic points at `clone(x)` in both cases.

Retaining rather than moving is not the fix. Two threads sharing one
non-atomic counter is the defect; a `rc_inc` before the handoff only makes
the race begin at 2.

Aliasing the compiler cannot see is caught at run time by `rt_check_unique`,
and the check is **transitive**. Checking only the moved object is not
enough: a uniquely-owned wrapper can hold a reference that is shared, and
then several threads touch one non-atomic count through it.

So the check walks the graph reachable from the moved value and requires,
for every object in it, that the references into it from *within* the graph
account for its whole refcount — the mover's own reference to the root
counting as one. An object reached twice inside the graph is accepted: one
thread still owns all of it, and a conservative `rc == 1` test would refuse
it wrongly. Immortal objects — literals, and channels — are skipped and not
walked.

This needs a per-type `WalkFn` in `TypeInfo` alongside the `DropFn`: drop
releases and may free, walk only reports. It is a real check, not a debug
assertion, and costs time proportional to the graph, paid once per crossing
— against a lock and a condition variable that the crossing already pays.

Channels are exempt. A channel is *how* threads share, so it is aliased
rather than moved: crossing retains it, and its count is atomic so that the
retain cannot race (`rt_chan_new`).

---

## 6. Calling convention

| | |
|---|---|
| Arguments | positional, borrowed (§5.1) |
| Return | single value or none, owned (§5.2) |
| `ref` | `Obj *` |
| `i64` | `int64_t` |
| `i1` | `bool` |

Aggregates passed or returned **by value** were deliberately absent from v0:
backend independence genuinely leaks here, because C, Cranelift and LLVM each
classify struct passing differently, so v0 sidestepped it until the decision
was actually needed.

It was needed, and it has been made. A **value enum** — an enum whose payloads
are all scalars — is a struct passed and returned by value, so that `Result`
and `Option` can enter a hot loop without an allocation per use. The decision
is confined to the C backend: the IR says `val(T)`, and `IrTy::c_name` says
that is `T{n}v`. A later backend classifies it however its target's ABI says
to, which is the same question it already has to answer for `Obj *`.

Measured on x86-64 System V with both compilers at `-O2`: a 16-byte value
enum (`Option<int>`) is returned in `rax:rdx` with no memory traffic; 24 bytes
and up goes through a hidden pointer. `docs/value-enums.md` §3 has the table.

---

## 7. Lowering to C

### 7.1 Runtime — and why it is a separate translation unit

The runtime lives in `runtime/rt.c` + `runtime/rt.h`, compiled separately
from emitted code and linked. **This is load-bearing, not stylistic.**

Measured 2026-09-18, building the §7.3 example: with `rc_dec` as a
`static inline` in the same translation unit as the emitted code, `gcc -O2`
warns

```
'free' called on unallocated object 'str_hello' [-Wfree-nonheap-object]
```

because it inlines `rc_dec`, sees the argument is a static literal, and
cannot prove the `RC_F_IMMORTAL` guard makes the `free` unreachable. Marking
the slow path `noinline` does **not** help — gcc's interprocedural constprop
just clones a specialised `rc_release_slow.constprop` and warns there
instead. Moving the runtime into its own translation unit hides the static
objects from that analysis and is clean under `-O0` and `-O2` with
`-Wall -Wextra`.

**What may be inline, then, is everything that cannot free.** Since
2026-12-15 (the C-parity work, docs/c-parity.md, fix F2) `rc_inc` and the
FAST path of `rc_dec` are `static inline` in `rt.h`: the immortal test and
the count update, nothing else. When the count reaches zero the
inline `rc_dec` calls `rc_release_last`, out of line in `rt.c`, and only
that function -- and the release queue, drop functions and `free()` behind
it -- can free. Under `-DRC_DEBUG` `rc_dec` calls `rc_dec_last` instead at a
count of one or less, which asserts that no decrement goes below zero and
then releases the same way. A channel's atomic count is `rt_chan_retain`/`rt_chan_release`,
called instead of the pair where the static type is a channel, and also out
of line in `rt.c`
(`feat/json-fast` JF1 inlined the same fast path independently. The merge of
`perf/c-parity` first kept F2's shape -- read the word once, call
`rc_dec_last` at a count of one -- but that measured 3-10% slower on the
JSON traverse walk, so `rc_dec` is JF1's again: unlikely immortal tests,
decrement in place, call `rc_release_last` at zero. It keeps F2's
`RT_COUNT_OPS` counters and JF1's check that `rt.h`'s code never calls `free` or `realloc`;
bench/json/results/jm.md has the numbers). The
emitted code's TU therefore still never contains a path from a static
literal to `free()`, and the warning stays gone: gates.sh "runtime stays
separate TU" compiles a TU holding a static literal that it retains and
releases through `rt.h`, under gcc and clang at -O0/-O2/-O3, with and
without heap watch, and fails on any warning; it also fails if `rt.h`'s
code calls `free` or `realloc`, or if `rc_dec_last` or `rc_release` gets a
body in `rt.h`. The rule is no longer "rc_inc/rc_dec are out of line" but
"**the free path is out of line**".

`-flto` reintroduces the warning, so LTO is deliberately not used. If LTO
ever becomes worth having, the alternative is to **drop immortality and
heap-allocate literals once at startup**, so no static `Obj` exists at all —
it costs a little startup time and removes the special case in §5.4
entirely.

The shape now, inline fast path in `rt.h` and the release in `rt.c`:

```c
/* rt.h — included by emitted code */
typedef struct Obj { uint32_t rc; uint8_t flags, tag; uint16_t spare; } Obj;
void rc_release_last(Obj *o, const TypeInfo *ty);   /* rt.c: may free */
static inline void rc_inc(Obj *o) {
    if (__builtin_expect((o->flags & RC_F_UNCOUNTED) != 0, 0)) return;
    if (__builtin_expect((++o->rc & RC_OVERFLOW) != 0, 0)) rt_count_overflow();
}
static inline void rc_dec(Obj *o, const TypeInfo *ty) {
    if (__builtin_expect((o->flags & RC_F_UNCOUNTED) != 0, 0)) return;
    if (__builtin_expect(--o->rc == 0, 0))
        rc_release_last(o, ty);            /* last reference: out of line */
}

/* rt.c — its own translation unit */
void rc_release_last(Obj *o, const TypeInfo *ty) {
    /* busy trap, drop, RC_TRACK_FREE(), free */
}
```

An object does not say what type it is, so `rc_dec` is told: the emitter
takes it from the value's `IrTy`, which for a reference names what it refers
to (`IrTy::Ref(Rt)`), and for an interface value from the method table beside
the object (`IrTy::Iface`, made by `iface`). `Module::verify` checks that
every value has the type of the place it goes to.

For a type of the program that cannot run a destructor the emitted code says
`rc_dec_to(o, &ti_T5, free_T5)` instead: the same test and decrement, and at
zero a direct call to the type's own `free_T5`, which releases the fields and
calls `rc_free` (`rt.c`). The free path stays out of line.

The sketch leaves out the other flags (`RC_F_FROZEN`, `RC_F_BUSY`, ...) and the
release queue; `runtime/rt.h` and `runtime/rt.c` have them.

The before/after timings of the inline fast path are in the F2 commit
and in docs/c-parity.md.

`alloc` calls `RC_TRACK_ALLOC()`; the release calls `RC_TRACK_FREE()` on the
transition to zero. Under `-DRC_DEBUG` the two must balance at exit, which is
oracle layer 4.

The general lesson, worth keeping: **the C emitter's output gets read by an
adversarial optimiser.** `run.sh` therefore builds with `-Wall -Wextra` and
treats any warning as a failure — the same instinct as Oro's
`clippy -D warnings` gate. A warning in generated code is a defect in the
emitter, and usually the early form of a UB bug.

### 7.2 Blocks

Basic blocks become labels; jumps become `goto`. Block parameters become
variables declared at function scope and assigned immediately before the jump:

```
jump block2(v5)        →     b2_p0 = v5; goto b2;
```

**Known trap:** when block parameters reference each other across a jump
(`jump block2(p1, p0)`), sequential assignment corrupts them. The general fix
is temporaries — the parallel-copy problem. v0 has no case that hits it, but
the emitter should assert rather than silently miscompile, because this is
exactly the kind of bug the `-O0` vs `-O2` differential will *not* catch.

### 7.3 Worked example

`corpus/core/002-refcount.m31`:

```
int take(str s) {
    return s.size();
}

void main() {
    str s = "hello";
    print(take(s));
}
```

Syntax is C/Java-shaped: type-first declarations, semicolons, braces. That
is parseable here without C's lexer hack because there are no raw pointer
declarators and no `typedef` — `IDENT IDENT` is an unambiguous declaration
with two tokens of lookahead, the same way Java manages it.

Post-refcount IR:

```
func take(s: ref) -> i64 {
block0(s: ref):
    v0 = call rt_len(s)       ; borrowed — no refcount traffic
    ret v0
}

func main() -> i64 {
block0:
    v0 = sconst "hello"       ; immortal
    v1 = call take(v0)        ; borrowed — no inc, no dec
    call print(v1)
    rc_dec v0                 ; end of s's scope
    v2 = iconst 0
    ret v2
}
```

Note what is *absent*: no `rc_inc` before the call, no `rc_dec` inside
`take`. That is §5.1 paying for itself on a two-line program.

Emitted C:

```c
static Str str_hello = { RT_STATIC_HDR(0, &rt_str_type), 5, "hello" };

int64_t take(Obj *s) {
    int64_t v0 = rt_len(s);
    return v0;
}

int64_t lang_main(void) {
    Obj    *v0 = &str_hello;
    int64_t v1 = take(v0);
    rt_print(v1);
    rc_dec(v0);
    return 0;
}

int main(void) { return (int)lang_main(); }
```

Run under `gcc -O0`, `gcc -O2`, `clang -O0`, `clang -O2`: all four print `5`
then `__rc_live=0`. That is the walking skeleton green, and the point at which
the IR has been tested rather than assumed.

---

## 8. Deliberately absent

Not oversights. Each is deferred because it does not change the shape of v0,
and adding it later is additive:

closures · ~~aggregates by value~~ (arrived as the value enum, §6) · dynamic
dispatch and vtables · generics (monomorphisation happens in the frontend, so
the IR never sees them) · concurrency and atomics · cycle collection and weak
refs · ~~float~~ · unsigned · arrays and indexing · modules · unwinding
(errors are values)

## 9. Open questions

1. ~~**Integer overflow**~~ — **settled 2026-09-18: `int` is 64-bit and
   arithmetic traps.** See §2.1 and §3.
2. **Where the refcount pass places `rc_dec`** — last use, or end of scope?
   Last-use frees earlier and is what you eventually want; end-of-scope is
   simpler and is what v0 does. Note that last-use placement interacts with
   §5.1: the value must outlive the call that borrows it.
3. **`load` result typing** — the table says `-> i64 | ref`, which means the
   instruction is not self-describing. Either the offset carries a type or the
   instruction splits into `load_int`/`load_ref`. Splitting is probably right.
4. **String representation** — `Obj` with an out-of-line `data` pointer is
   convenient for static literals and bad for locality. Revisit when strings
   are real.
