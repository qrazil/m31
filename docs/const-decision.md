# `const`: the decision

Decided **2026-09-21/22**, on the author's two directions: **`const` means
one thing everywhere — the value never changes, deeply** — and **a `const`
binding takes a frozen snapshot of its value, and is never refused** -- with
one exception added the next day: a value that owns a resource (below). No
second keyword (no `imm`). This record is how that is implemented, why this
way, and what it costs. The normative rules are `docs/reference.md` §4.1, §4.4 and §7.3.

---

## What changed

Before: `const` existed only on locals and only forbade reassignment.

```c
const List<int> a = [1, 2];
a[0] = 5;          // compiled, and changed the list
```

After: the same program is refused, and so is every way of reaching the
list through another name, at compile time where the compiler can see it and
at run time where it cannot. A module-level `const` (§4.4) follows the same
rule, and is additionally computed by the compiler and emitted as static,
immortal data.

## Constness belongs to the object, not the name

Under reference counting `=` aliases. `List<int> b = a;` is a second name
for the same list, and so is a parameter, a field, an element. A rule about
the *name* `a` — "no mutation through `a`" — says nothing about `b`, which
is exactly how `a` would be changed in practice: passed to a function that
changes its argument.

So the **object** is marked. Binding a `const` *freezes* the value: the
object and everything reachable from it get a flag, and every operation that
changes an object checks the flag. The compiler refuses the changes it can
see; the runtime traps on the rest.

## The mechanism

**The flag** is the highest non-sign bit of the refcount word
(`RC_FROZEN = LONG_MAX / 2 + 1`, `runtime/rt.h`), not a new header field:

  - the header stays two words, so no object grows;
  - `rc_inc` is unchanged, and `rc_dec`'s zero test masks the flag — one
    AND, on a path that already loads and stores the word;
  - `RC_IMMORTAL` is -1, every bit set, so an immortal object reads as
    frozen with no extra test. That makes a module constant's static data
    frozen from birth, which is the rule, and makes string literals and
    channels "frozen" too, which is harmless: a string is immutable, and a
    channel never passes through a mutation path.

The alternatives were a third header word (8 bytes on every object for one
bit), or a tag bit in the `TypeInfo` pointer (every vtable dispatch and
every `is_list` test would have to mask it).

**The snapshot** (`rt_snapshot`, `runtime/rt.c`). Every `const` binding of
a reference type other than `str` calls it after the local has taken its
+1; it takes that +1 and returns one on the value the name will hold:

| the value at the binding | result | cost |
|---|---|---|
| already frozen for good: another `const`, a module constant, a path through one | itself | none |
| reachable from nothing but itself: a literal, a fresh construction, a call's result nobody kept | itself, **frozen in place** | a walk of the graph |
| anything in it held from outside: `const T a = b;`, `[p]` while `p` names the Point | a **deep copy**, frozen; the original released and left mutable | a walk, plus a copy of every unfrozen object reached |

"Reachable from nothing but itself" is the count `rt_check_unique` already
makes at a thread boundary — the references into each object from within
the graph must equal its refcount — walking with the per-type `WalkFn`. A
`str` and anything already frozen for good are left out of the count and out
of the copy: nobody can change them, so sharing them changes nothing. A part
that only a `const` block froze is not frozen for good — it thaws when the
block ends — so it is counted and copied like a mutable one (the third
decision, below).

**Nothing is refused** -- except a value that owns a resource, below. The first version refused `const T a = b;` at
compile time ("bind `clone(b)`") and trapped on a fresh value with a shared
part. The author replaced both: a `const` names a value that will not
change, and whether that needs a copy is the runtime's business, not the
programmer's. The price is that the cost is not in the syntax — **binding a
`const` from a shared value costs a deep copy**, at that line — and the
reference says so plainly (§4.1).

**The deep copy** is a real graph copy. A `CopyFn` joins `DropFn` and
`WalkFn` in `TypeInfo`; the compiler emits one per user type (`copy_T*`,
`src/back/emit_c/mod.rs`) and the runtime copies its own collections itself. Every
copy is registered in an old→new map **before** its children are copied, so
a child already copied is shared — a diamond stays a diamond — and a cycle
closes onto the copy instead of recursing forever. The objects the copy made
are exactly the map's values, and those are what get frozen.

Two consequences, found while testing:

  - **A snapshotted cycle can never be freed.** Breaking a cycle is a
    change, and the copy is frozen; reference counting does not collect
    cycles (reference §7.1). So `const Node c = n1;` on a cyclic `n1` leaks
    the copy for the life of the program. The test for it
    (corpus/traps/768) has to report through a trap's message, because the
    leak check could never pass. This is inherent to "frozen + refcounted +
    no cycle collector", not to the implementation.
  - **The copy recurses on the C stack**, one frame pair per level of
    nesting, so a very deep chain of objects (a linked list of a few million
    nodes) could overflow it. The freeze walk is iterative; the copy could be
    made so with an explicit work list, at the cost of registering children
    before filling their parents. Left as it is until something deep enough
    appears.

Diamond and cycle behaviour were also checked directly in the emitted C: the
snapshot of a `Pair(box, box)` has `left == right`, and the snapshot of a
two-node cycle traverses `1 2 1 2`.

**Compile-time refusal** (`Lowerer::refuse_const_write`): assignment to the
name, an index store, a field store, or a changing method of a built-in
collection or `bytes`, on any chain of fields and indexes that starts at a
`const` local or a module constant. A user type's method is not refused,
because nothing in its signature says whether it changes `this`.

**Run-time backstop**: every mutation entry point checks
`rt_check_mutable(o)`, a static inline in `rt.h` (a load, a test, a cold
branch): `rt_index_set`, the List mutators (`push`, `pop`, `insert`,
`remove_at`, `clear`), `reverse` and `sort`, the Map mutators (`set`,
`remove`, `clear`), the bytes mutators (`set`, `push`, `pop`, `clear`,
`extend`), the two primitives that write into a caller's buffer (`__read`,
`__listdir`), and — emitted by the compiler — every field store into an
object that already exists (a `p.f = v` statement, and a method assigning a
field of its receiver). Stores that initialise a new object (construction,
`clone`) are not checked; the object cannot be frozen yet.

## A value that owns a resource: refused

Added **2026-09-22**, after an adversarial review. The rule and its
reasons are in docs/destructors-decision.md, "A resource cannot be copied";
in short: **a `const` cannot hold a value that owns a resource** -- an
object whose type has a destructor, or anything that can hold one.

The snapshot above was designed for data, and a resource is not data. Its
deep copy duplicated an `io.File`, and the copy's destructor closed the
caller's descriptor (`const io.File g = f;` in a function taking `f`); a
destructor that logged `this` through a function binding a `const` copied
`this` on every call, forever; and freezing a fresh `Lease` froze the pool
its destructor gives its slot back to. Freezing a fresh resource in place
would avoid the copy but leave it half usable -- a frozen File can be
written but not read or closed, by accident of which of its methods store a
field -- and would make its destructor the one change a constant allows.

So the binding is refused, fresh or shared:

  - **at compile time** whenever the declared type, after monomorphisation,
    can hold a type with a destructor (`Lowerer::refuse_const_resource`,
    `resource_in` in src/middle/lower/consts.rs: a walk over fields, variant
    payloads and collection element types, stopping at interfaces and
    channels);
  - **at run time** through an interface, where the type cannot show it:
    `rt_snapshot` checks every object of the unfrozen graph -- the same walk
    it already made for the uniqueness count -- against a new `TypeInfo`
    field, `resource` (the type's name, or NULL), and traps before freezing
    or copying anything. The cost is one load and test per object walked,
    on a path that already visits each one.

This is the one place the author's "never refused" gives way, and it gives
way to the destructor's own guarantee -- a resource is released exactly
once -- which a snapshot cannot keep. `clone` is refused for a type with a
destructor for the same reason. A consequence worth stating: **no frozen
object ever has a destructor**, so the drop function's count-to-1 dance,
which also clears the frozen bit, never runs on a frozen object.

## What a frozen value can still do

Everything but change: it is read, passed, returned and stored; it is freed
when its last reference goes (the flag is not a pin, and the leak check
counts it like anything else); `clone` of it is an ordinary, unfrozen copy —
shallow, so the elements of a cloned frozen `List<Point>` are still frozen;
and it crosses a thread boundary under the ordinary move rule.

`rt_check_unique` was deliberately **not** relaxed for frozen graphs. A
frozen object is immutable, but its count is still a plain, non-atomic
count; two threads retaining and releasing one shared frozen object is the
refcount race the move rule exists to prevent. Only immortal objects — module
constants — are shared across threads, because their count is never
written.

## The one-meaning rule, applied to module constants

Because a `const List<int>` local is legal, a module-level `const List<int>`
is too, and so is `const bytes`: the first draft refused both ("a List that
cannot grow is an Array"), which would have made `const` mean different
things at different depths of the file. A user-type module constant was
refused until 2026-10-21, because the compiler could not lay one out
statically; see "User-type module constants, as implemented".

## Cost, measured

Machine: Intel i7-8750H, gcc 14.2 / clang 18.1, `-O2`, best of 7 runs.

| benchmark | with checks | without | |
|---|---|---|---|
| 100M iterations of three field stores in a method + one direct store, gcc | 0.181 s | 0.185 s | no measurable cost |
| the same, clang | 0.213 s | 0.183 s | **+16%** |
| 50M `push` + index store on a List (runtime-side checks), gcc | 0.367 s | 0.379 s (original runtime) | noise |
| the same, clang | 0.361 s | 0.351 s | +3%, near noise |

The first gcc measurement was **+70%** (0.54 s against 0.32 s). That was not
the check: gcc counted the call to the trap against the size of every
function that stores a field and **stopped inlining the method** into the
loop. Declaring `rt_frozen_trap` `__attribute__((cold))` restored the
inlining and removed the cost. Deduplicating the checks within a basic block
(one check instead of three in the method) changed nothing under clang, so
the remaining clang cost is code layout around the branch, not the number of
checks.

This is a worst case — a loop that does nothing but store fields. Any real
work in the loop dilutes it. If it matters later, in order of cost:

  1. **Hoist**: check an object once per function rather than per store. It
     is sound — an object held by a live frame can never be frozen, because
     the frame's reference would be outside the graph and the freeze would
     trap — but it needs dominance to place the check, so it waits for an
     optimisation pass.
  2. **Read-only parameter types**, so a callee that cannot change its
     argument needs no checks at all. That is the "second keyword" the author
     ruled out for now, and it would still leave the check on any `T`
     parameter.
  3. Nothing cheaper exists that keeps the guarantee through aliases.

---

# The second decision: `const` is required, and `const` is also a block

Decided **2026-09-26**, on the author's two directions: **if a value does
not change, it must say `const`** — and **`const` gains a block form, so a
value can be frozen for a while without being frozen forever.**

Both come out of the same observation. Freezing is not only a safety
property; it is the guarantee an optimiser needs. A frozen value's data
pointer and length cannot move, so they can be hoisted into registers and
held there **across calls the compiler cannot see into** — the one case
ordinary analysis has to give up on. `const` is therefore a performance
keyword as much as a safety one, and the two changes below are about making
that guarantee available where it is actually wanted.

## `const` is required where it is provable

A local, parameter or field whose value is never mutated anywhere in the
program must be declared `const`, or the program is refused.

**Why this is decidable at all.** We compile whole programs. "Does any
reachable path mutate this value?" is not a question about this file, and in
a separately-compiled language it would be unanswerable — but the compiler
has every path in front of it. So the rule can be a gate rather than a
convention, in the same spirit as the formatter gate: the compiler knows the
right answer, so it insists on it instead of leaving it to discipline.

**Why require the word when the compiler could just infer it.** Because an
inferred property is invisible when it disappears. Add one call that might
mutate the value and the hoisting silently stops, the loop gets slower, and
nothing in the diff says so. A written `const` is a contract checked at the
boundary: the same change breaks the build and names the line. The keyword
buys *stability of the optimisation*, not the optimisation itself.

**Why "provable" and not "not mutated in this function".** Our `const` is
not C's. C's `const` is a property of the name; ours freezes the object and
everything reachable from it, for everyone, forever. "This function does not
mutate it, so mark it `const`" would therefore be wrong: it says nothing
about what a callee does, or what the caller does after the value is
returned. Applying that rule mechanically would either freeze values that
must change later, or silently trigger the snapshot's deep copy and make the
program slower — the opposite of the point. The gate fires only where the
compiler has proved no mutation exists on any path.

The consequence worth stating plainly, because it will come up in review: a
`const` parameter costs nothing. It is a promise, and nothing is copied. A
`const` *local* initialised from a shared value pays for a deep copy. So
"use `const` for speed" is right for parameters and wrong as a blanket rule
for locals, and the gate's proof obligation is what keeps the two apart.

## `const` as a block

```c
while (true) {
    int n = f.read_into(b);
    if (n == 0) { break; }
    const b {
        parse(b, n);          // b is frozen here, and only here
    }
}                             // b is mutable again, and refills
```

Several values at once, comma-separated, no parentheses — the `{` closes the
list and there is nothing for brackets to disambiguate:

```c
const a, b, c { ... }
```

### Why it is needed

There was no way to say this. A buffer that is filled, read, and refilled has
two options today, and both are wrong:

  - leave it mutable, and no optimisation applies, because any call in the
    loop might reallocate it;
  - make it `const`, and it can never be refilled — and pay a deep copy at
    the binding if it is shared.

The block is the missing third thing: **`const` without the copy, for a value
that must change again later.** Inside the region the compiler has exactly
the guarantee permanent `const` gives it, so every optimisation that depends
on frozen data applies, including hoisting across opaque calls. Outside it,
the value is an ordinary mutable buffer.

### Why a block and not `lock` / `unlock`

Two statements can be unbalanced. An early `return`, a `?` propagation, a
trap, or a `break` leaves the value frozen for the rest of the program with
no diagnostic and no obvious cause. A block cannot be unbalanced, exits
correctly on every path, and hands the compiler an exact region instead of
making it reconstruct one from control flow. It is the same argument
destructors make against manual `free`, applied to freezing.

### Why it reuses `const` and adds no keyword

It is the same concept in a second position — "`b` is const in here" — so a
second word would be a second name for one idea, which is the thing this
language is trying not to do. `freeze`, `seal`, `hold`, `fix` and `pin` were
all considered. `lock` was rejected outright for a reason beyond taste: real
mutexes arrive with green threads, and a reader seeing `lock` will assume it
blocks and costs something, when this blocks nothing and costs nothing.

Parsing takes two tokens of lookahead: after `const`, an identifier followed
by `,` or `{` is the block form; an identifier followed by another identifier
is the declaration form `const TYPE NAME = ...`.

### Enforcement: static where visible, trap where not

The mechanism already exists twice and is not new work. `RC_FROZEN` is the
bit permanent `const` sets, and `RC_SORTING` / `RC_PROBING` in
`docs/reentrancy-decision.md` are already "temporarily marked, trap on
reentrant mutation" for the duration of a sort or a map probe. A `const`
block is that same pattern, exposed to the programmer:

  - the compiler refuses mutation through any alias it can see inside the
    region;
  - the runtime traps on the rest, through the flag that is already checked
    by every operation that changes an object.

A frozen window can therefore turn a working program into a trapping one at
run time. That is accepted, and it is the same bargain the rest of `const`
already makes — the alternative, refusing to compile anything that *might*
alias, is too strict to use.

### Corrected 2026-09-27: freezing has nothing to do with the reference count

The first draft of this record proposed detecting an escaped reference by
comparing `b`'s refcount on entry to the region against its count on exit,
on the theory that a higher count on exit meant something had kept a
reference past the freeze. Wrong on the facts, and worth recording why,
since the same instinct will come back.

**Reference count governs lifetime. `RC_FROZEN` governs mutability. They
are different bits of the same word for storage reasons only, and nothing
connects them.** A frozen object is collected exactly when its count reaches
zero, freeze or not — freezing does not pin anything in memory, and losing
every reference to a frozen value is ordinary collection, not an error.
Coupling an escape check to the count would have meant treating a completely
routine event — a temporary borrow inside the block that raises and then
lowers the count as part of an ordinary call — as evidence of something it
does not indicate, and it would have meant nothing at all about an escaped
*raw pointer*, which never touches the count in the first place.

**The mechanism, corrected, is only ever the flag**, exactly as it is for
permanent `const`: set `RC_FROZEN` on entry, restore whatever it was before
on exit — restore rather than unconditionally clear, so freezing a value
that arrived already-const (a module constant, say) is a no-op rather than
a temporary hole in its guarantee. (Since the freeze became deep, "restore"
means thawing exactly the objects this block froze; see "The deep freeze, as
implemented", below.) The compiler refuses the mutations it can see; the
runtime traps on the rest. No count is read anywhere in this.

**And on reflection, there is no separate hazard to detect.** The scenario
the refcount check was reaching for — some code retains a reference to `b`
during the block, `b` becomes mutable again, and that code is now surprised
by a value it once observed as frozen — is not a new failure mode. It is
ordinary mutable aliasing, which is the language's default everywhere
outside `const`: `docs/const-decision.md` opens by noting that `=` aliases
and a reference can always be surprised by a mutation made through another
name. A `const` block does not promise a borrow-checker's guarantee that an
observed-as-immutable value stays that way for as long as you hold a
reference to it — nothing in this language promises that, block or no block
— it promises only that *within the region*, no mutation happens. Once the
region ends, `b` is back to being an ordinary mutable, aliased value, which
is what it always was outside the block. Importing the borrow-checker
assumption here was the actual mistake, not the missing mechanism.

The one place this *does* still need a rule is inside the compiler, not the
program: an optimisation must not compute something under the "`b` cannot
change" assumption and then let that computation survive past the end of
the region. That is exactly the barrier described next, and it is a scoping
discipline for the optimiser, not a check on the running program.

### Interaction with check hoisting — this invalidates an earlier claim

"Cost, measured" above proposes hoisting the frozen-flag check to once per
function, and justifies it with: *an object held by a live frame can never be
frozen, because the frame's reference would be outside the graph and the
freeze would trap.* That was true when the only way to freeze was a `const`
binding, which copies rather than freezing a shared object in place.

**A `const` block freezes in place, by design** — not copying is the entire
point of it. So an object a live frame holds *can* now become frozen partway
through that frame, and the justification no longer holds as written.

The repair is small: **treat a `const` block as a barrier** and re-check
after it. Nothing else changes. A callee that freezes a value passed to it
also unfreezes before returning, so a hoisted check is still valid across an
ordinary call; only the lexically visible region needs the barrier, and it is
lexically visible by construction.

Recorded here rather than fixed silently because the hoisting pass does not
exist yet, and whoever writes it would otherwise find the old justification
and believe it.

### What the compiler relies on: everything a frozen object reaches

The caller's hold on a borrowed argument (docs/ir-v0.md §5.1) is skipped for
a place that cannot be overwritten during the call: any chain of fields and
List or Array elements — `h.p`, `h.q.p`, `h.ps[i].x`, a promoted field —
out of a local or parameter named by an active `const` block or bound by a
`const` declaration, and any element chain out of a module constant
(`frozen_place`, src/middle/lower/hold.rs). Every object on such a chain is
frozen, because every freeze is deep (the third decision, below), so no slot
on it can be written while the operation runs, and each object is kept alive
by the frozen slot it was read from.

Until the deep freeze was implemented only ONE step was trusted, and the
reason is worth keeping, because it is what the deep freeze had to fix:

  - `rt_freeze_enter` set the flag on the named object alone. Inside
    `const h { .. }`, `h.p = x` trapped but `h.q.p = x` did not.
  - `rt_snapshot` left out of its walk any object already frozen, so a
    snapshot could share a part that only a `const` block froze, and that
    part thawed when the block ended.

Both are gone; see "The deep freeze, as implemented". What is still held is
anything read through `this` or a bare field name inside a method: whether
the receiver is frozen is the caller's knowledge, and nothing at the read
shows it.

---

# The third decision: the freeze is deep, and a parameter can be `const`

Decided **2026-10-19** by the author. The deep freeze is implemented
(2026-10-20; "The deep freeze, as implemented", below), and so are `const`
parameters, user-type module constants and `const` types (2026-10-21;
"`const` parameters, as implemented", "User-type module constants, as
implemented", "`const` types, as implemented").

**The freeze is deep, everywhere.** `const` already means "the value never
changes, deeply"; the runtime is brought into line with that. A `const`
block freezes everything reachable from the named object for the life of
the block, and `rt_snapshot` no longer shares a part that a block froze and
will thaw. Once this lands, a read at any depth out of a frozen object is
safe to borrow, and `frozen_place` may follow the whole chain.

**A `const` parameter accepts only a frozen argument.** `fn f(const T x)`
is checked at every call site: the argument must be a `const` local, a
module constant, or a name inside an active `const` block. Nothing happens
at run time, so the parameter costs nothing, as the second decision
promised, and every read through `x` inside `f` skips the hold. A caller
with a mutable value writes `const x { f(x) }`. Two other meanings were
rejected:

  - a C-style promise that `f` does not write through `x`: free, but any
    alias can still change the value, so nothing can be elided;
  - freezing the argument for the length of each call: a deep walk on every
    call.

A function that changes its argument cannot take it `const`; it returns a
new value instead.

Order: the deep freeze first, since a `const` parameter's guarantee is only
as deep as the freeze behind it.

**A module constant may be a user type.** `const Point ORIGIN = Point(0,
0);` is allowed: a construction whose arguments are constant expressions is
itself one, and the compiler lays the instance out as static, immortal data
like any other module constant. The instance is frozen, deeply, for the
life of the program -- not Java's `final`, which fixes only the name.

**A type can be `const`.** `const type Money { .. }` makes every instance
frozen, deeply, from the moment it is constructed. Its fields may be of any
type, `const` or not: a field of a mutable type is frozen with the
instance, and a value that is shared elsewhere is deep-copied at
construction, as a `const` local initialised from a shared value already
is. The cost is paid once, at construction, and only for fields of mutable
types; every read after that is free at any depth. A change is written as a
new instance.

**So `const` has three forms, and they are meant to cover every use:** a
`const` name (local, module constant, or parameter), a `const` block that
freezes a value for a while, and a `const` type. In each, a `const` value is
initialised where it is declared and nothing in it -- no field, at any
depth -- ever changes; the block form alone ends, when the block does.

Order: user-type module constants after `const` parameters, then `const`
types.

## The deep freeze, as implemented

**Two kinds of frozen, one more bit.** A `const` block's freeze ends and a
snapshot's does not, and `rt_snapshot` has to tell them apart: it may share
a part frozen for good, and must not share a part that will thaw. So a block
sets a second bit beside `RC_FROZEN`, `RC_HELD` (`runtime/rt.h`, directly
below `RC_PROBING`), on every object it freezes. Every mutation path still
tests `RC_FROZEN` alone and pays nothing new; `RC_HELD` is never set without
it. Frozen for good is `RC_FROZEN` without `RC_HELD`, or `RC_IMMORTAL`
(which has every bit set, so it is tested first). The count keeps 59 bits.

**Entry.** `rt_freeze_enter` freezes the named object and walks what it
reaches with the per-type `WalkFn`, marking each object `RC_FROZEN |
RC_HELD` and appending it to a list the first time it is met. The walk does
not go into an object already frozen -- by a snapshot, a module constant or
an enclosing block -- because every freeze is deep, so whatever froze it
froze everything below it too. That makes the flag the walk's visited set:
a cycle or a diamond is met frozen the second time, and the walk ends with
no table of its own. A `str` is skipped, being immutable already.

**Exit.** The list is what the block took, and `rt_freeze_leave` thaws
exactly those objects, clearing both bits, and frees it. An object an outer
block, a snapshot or a module constant froze is not in it, so it stays
frozen: nested blocks, an inner block over a value that shares a part with
the outer one, and a callee's block meeting its caller's frozen value are
all the same case. Blocks end in the reverse of the order they began --
they are lexical, and a callee's ends before its caller's -- so a list
never names an object a later block still needs frozen. The list holds no
reference: every object in it stays reachable from the named one through
frozen slots until the block ends, and the named one is held by its local
or parameter. What `rt_freeze_enter` returns, and the compiler keeps for
the exit, is now an `int` rather than a bool: 0 when it froze nothing, 1
when it froze the named object alone (a `bytes`, a `List<int>`, a type with
no reference fields -- no list is allocated), and otherwise the list's
address.

A mark that tells one block from another, in place of the list, was
considered and dropped: there are no bits left to number blocks with, and a
walk on exit cannot tell an inner block's objects from an outer one's that
the inner graph reaches.

**The snapshot.** `rt_snapshot` now shares only what is frozen for good.
A part with `RC_HELD` is counted and walked like a mutable one, and a graph
with any such part is copied rather than frozen in place: freezing it in
place would leave the block's object frozen after the block, and sharing it
would let the block's end thaw a part of the constant. So `const T c = b;`
inside `const b { .. }` costs a deep copy of `b`, where it used to cost
nothing -- and used to be wrong.

**Resources.** A block freezes an object that owns a resource like any
other, for the block: a File read inside it traps, because a read changes
the File -- as it already did when the block named the File itself. Its
destructor cannot run while it is frozen, since the block keeps it
reachable. A snapshot inside the block of a part that owns a resource now
traps (`refuse_resource` runs over every object the walk counts, and the
walk now counts these); before, the frozen part was shared, and a resource
left the block inside a permanent constant (corpus/traps/1321).

**Cost.** A block costs a walk of the part of its graph not frozen yet, at
entry, and a pass over the same objects at exit: O(objects reached and not
already frozen), plus a list of them for the life of the block. A value
that arrives frozen costs one test, and a leaf a flag set and cleared, as
before. A block over a large mutable graph in a hot loop is therefore no
longer free; a block over the buffer the second decision was written for --
a `bytes` -- still is.

**What the compiler gains.** `frozen_place` follows the whole chain, as
above. `refuse_const_write` already refused a change through any chain
starting at a frozen name, so the compile-time half needed no change: it
had been deeper than the runtime all along.

## `const` parameters, as implemented

**Syntax.** `const` before a parameter's type: `int total(const List<int>
xs)`, in a function, a method, a static method, an interface method's
signature and a lambda. Not on a field, which is refused where it is
written: a field is frozen with its object, never on its own.

**The check** (`refuse_unfrozen_arg`, src/middle/lower/consts.rs) runs
on every argument bound to a `const` parameter -- a direct call, a
qualified one, a method, a static method, a dispatch through an interface
and a default -- and is syntactic: the argument must be a name that is
frozen for at least the call (`frozen_name`: a `const` declaration, an
active `const` block, a `const` parameter of the caller), a module
constant, or a chain of fields and List/Array elements out of one
(`frozen_place`, `immortal_place`, the same functions that decide which
reads are not held). Anything else is refused with the fix in the message:
`const buf { .. }` around the call, or a `const` local. It is skipped for a
type that is immutable or a copy already -- the scalars, `str`, a value
enum -- where `const` only forbids assigning the name.

**Why the caller's frozen names are enough.** Each lasts at least as long
as the call: a snapshot is frozen for good, a module constant is immortal,
a `const` block cannot end in the middle of a statement, and a caller's
`const` parameter was itself checked against a value that lasts as long
as the caller. So no run-time test is emitted and nothing is frozen: the
parameter costs nothing, as the second decision promised.

**Inside the callee** the parameter is bound `const` and recorded in
`const_params`: assigning it and changing through it are refused by the
existing `refuse_const_write`, and `frozen_place` takes it as a root, so
no read out of it is held, at any depth.

**Signatures.** `const` is part of a parameter where a signature must
match exactly: a method against an interface's, a function's name or a
lambda against a callback's (`same_param`, src/middle/lower/ty.rs). Both
directions matter: a body that trusts its argument frozen must not be
reachable through an interface whose callers are not checked, and a slot
that promises a frozen argument must not be filled by a body that would
accept a mutable one -- harmless, but a second meaning of one signature.
The vtable slot is unchanged: a type can match only one of `m(T)` and
`m(const T)`, so the two never compete for one.

**`spawn`.** The new thread can outlive the statement, and with it the
caller's `const` block, or the block a caller's `const` parameter came from.
So a spawned function's `const` parameter takes only a value frozen for good
-- a module constant, or a `const` local, which `spawn` moves as usual
(`refuse_unfrozen_spawn_arg`).

**Lambdas.** A lambda's captures are fields of its synthesised type, so a
`const` parameter captured by a lambda is read through the lambda's `this`
inside it, and is not a frozen root there: passing it on to another `const`
parameter from inside the lambda is refused. That is conservative, not
unsound; the value is still frozen while the call that created the lambda
runs.

**Resources.** A `const` parameter of a type that can hold one is refused
where the function is declared (`refuse_const_resource`), by the rule
below.

**Not done: the required-`const` gate.** The second decision makes `const`
mandatory on a parameter the program provably never changes. Nothing
enforces it yet, for locals or parameters: the gate needs a whole-program
mutation analysis that does not exist, and on parameters it would be a
breaking change -- every read-only collection or user-type parameter in
`lib/` and `apps/` would have to say `const`, and then every caller of it
would have to pass a frozen value, which most of them do not have. That
second half is the real question: under this decision a `const` parameter
is not a promise the callee makes, it is a demand on the caller, so the
gate as written would push `const` blocks into every call site of every
read-only function. Left open (below).

## User-type module constants, as implemented

**What is accepted.** A module constant's type may be a user struct --
generic or not, from this module or another -- whose fields are all of
types a constant may be (`check_const_struct`, src/middle/lower/consts.rs),
checked recursively and once per type, so a type that reaches itself
through a `List` is fine: a constant of it is a finite tree, written out.
The initialiser may construct one: `Point(0, 0)`, `geo.Point(3, 4)`, inside a
collection literal, as a field of another construction, or naming another
constant. Binding, the types of arguments, a type's visibility and its
fields' privacy are checked as a run-time construction checks them -- the
privacy check is the same function (`check_construct_privacy`). A field left
out takes its default, evaluated as a constant expression in the type's
module, so a private field with a default does not stop another module
building a constant of the type, exactly as at run time.

**What is refused, and why.**

  - An **enum**, as the constant or as a field of one. A boxed enum's
    payload is moved out by a `match` on a value nobody else holds, and
    what that means for an immortal object is not settled; nothing waits on
    it.
  - An **interface** field, so a callback: the value behind it would be a
    lambda's synthesised type or any type the compiler cannot lay out by
    name, and a constant's type must say what it holds.
  - A **channel**, as before.
  - A type with a **destructor**, at any depth: a constant holds no I/O
    (below), and an immortal object is never dropped, so its destructor
    could never run.

**Layout.** `StaticObj::Struct` (src/middle/ir.rs) holds the type and one
slot per field; the emitter writes it as the type's own C struct, `static
const T<n> k<i> = { { RC_IMMORTAL, &ti_T<n> }, .. }`, which is what
`Inst::Alloc` and the field stores of a construction would have left, with a
reference field pointing at another static (`(Obj *)&k<j>`, `&str<j>`). The
parts are evaluated, and so emitted, before the object that holds them. A
float field is written with 17 significant digits, which reads back as the
same bits.

**Nothing else changed.** A read is an ordinary field load. A write the
compiler can see -- `ORIGIN.x = 1`, at any depth -- is refused by the
existing `refuse_const_write`; one it cannot see, through a parameter or a
method's receiver, traps in `rt_check_mutable`, since `RC_IMMORTAL` has the
frozen bit. Retain and release are no-ops, `clone` is a mutable shallow
copy, a snapshot of one shares it, and it crosses a thread unmoved, as a
collection constant always did. A user-type constant passes a `const`
parameter's check like any other module constant.

## `const` types, as implemented

**Syntax.** `const type Money { .. }`, `pub const type ..`, generic or
not -- the decision's own spelling, since a struct is declared with
`type`. `const` before `interface`, `enum` or `distinct` is refused: an
interface has no instances of its own, a distinct type is its base's, and
an enum's payload is never assigned already; whether a boxed enum's
mutable payloads should be frozen is left until an enum needs it.

**Construction** (`lower_new`, src/middle/lower/expr/literal.rs) ends with
`rt_snapshot` on the new object, the call a `const` binding makes: a
fresh graph is frozen in place, one with a part held elsewhere is
deep-copied and the copy frozen, and a part frozen for good is shared. So
the decision's "a value shared elsewhere is deep-copied at construction" is
`rt_snapshot`'s existing rule, with nothing new in the runtime. Fields may
be of any type; the owner rejected restricting them to `const` types. A
module constant of a `const type` is static and immortal, so frozen too, and
needs nothing more.

**Writes** (`refuse_const_write`, now also `const_type_in`) are refused on
any chain of fields and indexes that passes through a value whose static
type is a `const type`, from the root to the target: a local, a parameter,
a field, an element, `this`, or a bare field name in one of its methods. An
assignment to a bare field in such a method is refused too. Where the
compiler cannot see the type, the frozen bit traps, as for every other
frozen value.

**What the compiler trusts.** Every instance is frozen for good, so:

  - `frozen_place` takes as a root a local or parameter of a `const type`,
    `this` in one of its methods, and a bare field of that receiver; no
    read out of them is held. A chain *through* an instance out of a
    mutable root is still held: the instance is frozen, but the slot that
    holds it is not, and can be overwritten during the call, freeing it.
  - A `const` parameter's check accepts an argument whose type, once
    lowered, is a `const type`, or any chain through one -- so a call's
    result passes. The check now runs after the argument is lowered, which
    is what gives it the type.
  - `spawn` accepts one as frozen for good.

**`clone`** of an instance is the instance, retained. A shallow copy would
be a mutable instance of a type whose instances are all frozen.

**Resources.** By the rule below, a `const type` with a destructor of its
own, or with a field that can hold a type with one (`resource_walk`), is
refused where it is declared (`check_const_types`). Behind an interface the
type cannot show it, and `rt_snapshot`'s existing walk traps at the
construction, before anything is frozen or copied.

**Cost.** A construction pays a snapshot: a walk of the new graph, and a
copy of any part held elsewhere that is not frozen already. Fields that are
scalars, strings or frozen values cost the walk's test and nothing more.

## Constants hold no I/O

Decided **2026-10-21** by the author: **`const` values hold no I/O; a value
that needs I/O is not `const`.** An object that owns a resource -- a file,
a socket, anything whose type has a destructor -- is refused in every
permanent form: a `const` local (already, above), a `const` parameter, a
user-type module constant and a `const` type. A `const` block is the one
place such an object is frozen at all, because the block freezes whatever
its name reaches; using the resource inside it traps, as it did in 0.10.0,
and that is intended, not a gap.

---

## Hoisting across calls, as implemented (JF2)

The hoisting this record promised (perf-board item 2) is in
src/middle/hoist.rs, `frozen_across`. A loop's `Array`, `List` or `bytes`
gets its data pointer and length read once before the loop even when the
loop calls something the pass cannot see into, if the object is frozen for
the whole loop:

  - a module constant (`KConst`): immortal and frozen. A constant is read
    where it is used, often inside the loop, so the preheader reads its
    own `KConst` of the same static;
  - a `const` local: `rt_snapshot`'s result is frozen for good;
  - a `const` parameter: frozen for at least the call. The lowering
    records them on the IR function (`ir::Func::frozen_params`);
  - an object a `const` block froze, when the loop header lies in the
    block's region: reached from its `rt_freeze_enter` without passing its
    `rt_freeze_leave`, dominated by the enter, and not reachable from the
    leave again without passing the enter (`freeze_region`);
  - whatever a `Ref` field or a `List` element of one of those holds, since
    every freeze is deep. For a constant, `const` local or parameter a load
    anywhere in the function counts. For a `const` block only a load that
    runs inside its region does: `List<int> xs = b.items; b.items = [9];
    const b { ... }` leaves `xs` unfrozen, because the freeze reached the
    new list, not the one `xs` still holds (corpus/core/987, found by the
    JF2 verifier as a use-after-free when `xs` grew inside the loop). The
    region ends at the leave whose second argument, `took`, is the
    enter's result (`rt_freeze_leave(obj, took)`): a load inside the
    block does not count in a loop after it (corpus/core/989; the first
    fix matched the first argument, never found the leave, and ran the
    region to the end of the function).

**The barrier.** A loop that itself contains an `rt_freeze_enter` or
`rt_freeze_leave` gets no `const`-block roots at all, which is the barrier
"Interaction with check hoisting" above asks for: nothing computed under
"this cannot change" survives past the end of the region, because the
whole loop sits inside it.

**The frozen check.** The check-hoisting half of the "Cost, measured"
proposal is done differently, and needs no `const`: src/middle/unswitch.rs
versions a loop that does nothing opaque, asking `rt_is_mutable` once per
checked object before it and running a copy without the per-store
`rt_check_mutable` when every object is mutable. The answer cannot change
during such a loop (no freeze, snapshot, sort or probe can run in it), and
the original loop, checks and all, runs otherwise, so a store into a frozen
object traps on the same iteration as before (corpus/traps/983).

**Not done: `const` in json.m31.** The JSON hot loops read a `str`, which
is hoisted without `const` (a `str` never changes), and keep their position
in a field, which src/middle/promote.rs keeps in a register without `const`
(docs/perf-board.md, "JF2 measurements"). The one place a `const` block could add
something, stringify's walk over the caller's document, would have to
freeze the whole tree in place first (the freeze is deep: a walk of every
node) on every call, against per-iteration metadata loads it would save.
Not attempted.

## What is open

  - A `const` enum, and an enum module constant: what `match` taking a
    payload out of a frozen or immortal enum means.
  - `static_ty` cannot see a call's result type, so `f(make().p)` into a
    `const` parameter is refused when `make` returns a `const type`, though
    the value is frozen; the whole result, `f(make())`, is accepted.
  - Whether the required-`const` gate is too noisy in practice on locals
    that are provably unmutated but only incidentally so -- and whether it
    should reach parameters at all, now that a `const` parameter demands a
    frozen argument of every caller rather than promising anything to it
    ("`const` parameters, as implemented").
  - Whether `spawn f("literal")` should be accepted the way `spawn
    f(CONSTANT)` now is: a string literal is immortal for the same reason.
    Today it is refused as borrowed; unchanged here.
  - The frozen bit assumes a two's-complement `long` of at least 32 bits.
    On a 32-bit `long` the four flags leave the count 27 bits, which a
    program would need over a hundred million references to one object to
    exhaust.
