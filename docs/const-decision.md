# `const`: the decision

`const` has two meanings, and no more:

  - **A `const` value never changes.** A `const` local, a module constant and
    an instance of a `const type` are frozen, deeply and for good. A `const`
    block freezes a value the same way and lets go at its end.
  - **A `const` parameter is a deep, read-only view.** The function changes
    nothing it reaches through the parameter, keeps none of it and returns
    none of it. `const` before a method says the same of its receiver. The
    caller does nothing.

Both are safe without trust. What the compiler can prove it does not check
at run time, and what it cannot prove it checks. There is no way to say "I
know better", and no mode that leaves a check out.

The normative rules are `docs/reference.md` §3.3a, §4.1, §4.1a, §4.2, §4.5
and §7.3. This record says how they are kept, why this way, and what they
cost.

| decided | what |
|---|---|
| 2026-09-21 | a `const` value never changes, deeply; the binding takes a frozen snapshot |
| 2026-09-22 | a constant holds no resource |
| 2026-09-26 | the second decision: `const` blocks; a parameter that never changes has to say `const` |
| 2026-10-19 | the third decision: every freeze is deep; `const` parameters, user-type constants, `const` types |
| 2026-12-17 | the fourth decision: a `const` parameter is a view, not a demand on the caller |

The last one replaced the first meaning of a `const` parameter: "What a
`const` parameter used to mean", at the end.

---

# Values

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
block ends — so it is counted and copied like a mutable one ("The deep
freeze, as implemented", below).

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
`const` local or a module constant. A user type's method on one is not
refused: a `const` value may be anybody's, so the run-time check decides.

**Run-time backstop**: every mutation entry point checks
`rt_check_mutable(o)`, a static inline in `rt.h` (a load, a test, a cold
branch): `rt_index_set`, the List mutators (`push`, `pop`, `insert`,
`remove_at`, `clear`), `reverse` and `sort`, the Map mutators (`set`,
`remove`, `clear`), the bytes mutators (`set`, `push`, `pop`, `clear`,
`extend`), the two primitives that write into a caller's buffer (`__read`,
`__listdir`), and — emitted by the compiler — every field store into an
object that already exists (a `p.f = v` statement, and a method assigning a
field of its receiver). Stores that initialise a new object (construction,
`clone`) are not checked; the object cannot be frozen yet. A field store whose
object can never be locked is not checked either: see "Which writes check".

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

## `const` is also a block

```c
while (true) {
    int n = f.read_into(b);
    if (n == 0) { break; }
    const b {
        parse(b, n);          // b is frozen here, and only here
    }
}                             // b is mutable again, and refills
```

Several values at once are separated by commas, without parentheses: `const
a, b, c { .. }`.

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

### What a block does not promise

A reference taken inside a block may see the value change after it. That is
ordinary aliasing, the language's default. The block promises that nothing
changes *inside* it, and only the flag enforces that: a reference count says
how long an object lives, never whether it may change. The optimiser has one
duty: nothing computed on "`b` cannot change" may be used after the end.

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
longer free; a block over the buffer blocks were made for --
a `bytes` -- still is.

**What the compiler gains.** `frozen_place` follows the whole chain, as
above. `refuse_const_write` already refused a change through any chain
starting at a frozen name, so the compile-time half needed no change: it
had been deeper than the runtime all along.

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
collection constant always did. A lock on one, around a call, costs one test.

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
  - It may be read out of a view and then stored or returned: nobody can
    change it.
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

# Views

```c
int total(const List<int> xs) { .. }
const int Path.length() { .. }

total(buf);                 // any argument
```

The word is worth writing for two reasons. A reader of the signature knows
that the argument comes back as it was. And the function is faster: reads
through a view are not held (no count goes up and down), and a list's
address and length are read once before a loop, across calls the compiler
cannot see into.

Two promises make that safe. The function keeps the first. The compiler
keeps the second, at the call.

## The function changes nothing through a view

The lowering refuses what it sees while it reads the function: an assignment
to the name, a store through it, a changing method of a collection
(`refuse_const_write`, src/middle/lower/consts.rs), and in a `const` method an
assignment to a field. Everything else needs to know where values go, and is
checked on the IR (`check`, src/middle/views.rs) with the walk that already
answered "may this argument be kept?" (src/middle/keeps.rs). The walk follows
every value through locals, fields, collections, lambdas and calls, over the
whole program, and for each parameter it says whether

  - the object, or something inside it, may be **changed**;
  - it may be **kept**: stored where it outlives the call;
  - it may be **returned**, or something inside it.

On a view each of these is an error. The message names the line: the store,
or the call whose callee may do it. What is not known counts as all three, so
a mistake in the walk's tables refuses too much and never too little.

**Only what can change counts.** An `int`, a `str`, an enum of those and a
`const type` can be read out of a view and kept by anybody
(src/middle/reach.rs, `can_change`). A channel is how two threads share and
not a part of a value: sending on a view's channel is no change to the view,
but sending the view is keeping it.

**An object the function makes itself may hold a part of a view.** A list of
the heavy items, a clone with one field replaced: the walk follows the new
object, and refuses the function if the object leaves with the part in it.

**A callee does not have to say `const`.** The walk looks at its body. Behind
an interface it looks at the method of every type the program converts to
that interface.

## Nothing else changes a view during the call

A program has no global variable that changes, and threads share nothing that
can change. So everything a function can change, it reaches through one of its
arguments, a lambda's captures included. Only another argument of the same
call can be a second name for a part of a view.

At each call that lends an argument to a view, the compiler looks for such a
second name (`lock`, src/middle/views.rs). An argument is one unless

  - the callee changes nothing through it, a destructor that a release may
    run included; or
  - no type that is changed can be reached from the view's type, where
    "changed" is what the callee and everything it calls may write; or
  - the caller made the object itself and gave it to nobody; or
  - the view's argument cannot change anyway: a constant, a name in a `const`
    block, a view of the caller's own.

If one is left, the call is put between `rt_freeze_enter` and
`rt_freeze_leave`, the lock of a `const` block. A write through the second
name then traps with ``cannot change an object while it is read through a
`const` view``, and if there is none, the call only took longer.

**The price** is a block's: a walk of everything the argument leads to, at
every call. A call in a loop may be worth a look, so `m31c -emit-c FILE
--verbose` lists every lock in a loop with the line, the function and the
argument. Three things take a lock out: make the other argument `const`, pass
only the part the function needs, or put a `const` block around the loop, which
then walks once.

**What a lock costs the others.** A store into an object tests whether it is
locked, unless the compiler knows that it cannot be. A lock counts only for
the code that can run while it is held, and only for objects that can be part
of what it locks (src/middle/locks.rs). In m3, with `const` at every parameter
that could have it, 1222 of 6485 stores to a field keep the test; when a lock
counted for the whole program it was 5109.

**Interfaces.** A body may say `const` where its interface does not. Its
caller cannot lock for it: the method of the next type may be one that
changes the argument, as the interface allows. So dispatch reaches a function
in front of the body, `T.m$view<slot>`, and the lock is there (`front`). Where
the interface says `const`, every body has to, and the caller locks.

**Value enums.** An enum kept in registers has no header to lock. One that
needs a lock is made an object, and the program lowered again, as for every
other use a value enum cannot serve (docs/value-enums.md).

**`cmp`, `eq` and `hash`** are called by the runtime, which locks nothing. One
that has a view and changes its other operand is refused.

**`spawn`** moves its arguments, so nobody has a second name for them, and no
lock is needed. A block's name or the caller's own view cannot move.

**`const` locals.** The snapshot a `const` local takes is a deep copy when
others hold the value, which a loop over `const Record r = records[i]` paid on
every turn. `view_locals` turns it into a plain second name (`rt_view`, which
is an assignment in C) when the local could be a `const` parameter of the rest
of the function: it is not changed, kept or returned, and nothing that can run
after the binding writes to, or sends away, an object of a type it leads to.
The types decide, as they do for a lock, and the whole rest of the function
counts, since a part read out of the local may outlive it. Everything else
still takes the snapshot, as does a value that can hold a resource, on which
the snapshot traps.

**Arenas.** What a view leads to is asked of the types, so it does not matter
that the links inside an arena are not counted, and the lock walks those links
like any other. Two things are different. The last reference to any object of
an arena, a piece of text included, ends the arena and runs the destructors in
it, so in a program with arenas every change to another argument counts as one
that may run any destructor of the program. And a `const` local of a type that
may lead into an arena always takes the snapshot: a second name would keep the
whole arena from ending and from being sent.

## Which writes check

Only an object that could be locked needs the test before a field store.
`drop_checks` (src/middle/views.rs) and `drop_lock_checks`
(src/middle/prove.rs) take it out when

  - no object of its type is reached from anything the program locks or
    freezes: a `const` block, a `const` local, an inserted lock, a module
    constant, a `const type`; or
  - the function never runs while such an object is locked, except for what
    is frozen for good; or
  - the object can be neither the locked one nor inside another; or
  - the function made the object itself and gave it to nobody.

A program without any `const` on a struct has no such test at all. A test that
stays may still leave a loop (src/middle/unswitch.rs). The tests of
collections are in the runtime, where one load answers for the lock and for
"being sorted" together, and stay.

## Signatures

`const` is a promise of the body, so a body may promise more than it is asked
to, and not less (`fits_param`, src/middle/lower/ty.rs): a method satisfies an
interface method, and a function or a lambda a callback, if it says `const`
wherever the interface does.

## Writing `const` is not left to taste

Decided by the owner on 2027-01-02: the compiler never refuses a program
because a `const` is missing. It is a finding of the linter, and CI fails on
findings, so there is one way to write a function and a change that takes the
speed away is seen. Whoever runs the compiler alone is free to leave the word
out, or to take it away again. A `const` that is written is checked as always.

`m31c -lint` reports a parameter the function never changes, as `missing
const`, and `m31c -fmt --fix` writes the word; with `--check` it only reports.
Both ask `missing` (src/middle/views.rs), which is the walk that checks a
written `const`, with one difference: an interface method that does not say
`const` may do anything to its arguments, whatever the types in this program
do, since a library does not know who will implement it.

**They are silent where the word would cost something.** At `draw(editor,
editor.page)`, where `draw` changes the page through the editor, a `const
Page page` makes the compiler lock the page for the call, and the change
traps. So a parameter is left out if one call in the program would need a lock
for it, also a call through an interface. That is not a second set of rules:
`missing` writes the marks into a copy of the program and asks the function
that places the locks (`clashes`).

Marks have an effect on each other, since a view that is handed on needs no
second lock. The search starts with every mark, takes away those that need a
lock, and asks again until none does. A mark can only take away the lock of
another, never cause one, so what is left is the largest set without a lock,
it does not depend on an order, and a second run finds nothing new.

"One call in the program" means the programs that were given: a file is asked
about in every program it was found part of, and one of them is enough to
leave a parameter out. So give the linter the whole project, with its tests:
`m31c -lint .`. A library linted alone does not show how others call it. The
rest of the linter still only parses. Where a file is part of no program that
compiles, this one finding is left out and a note on stderr says so.

It leaves alone: a parameter of a generic function, which is a view for every
type it may be used with or for none; one the body assigns; one whose type
cannot change or can hold a resource; a `prim`; a lambda; and a method a type has through an embedded one, which
nobody wrote. A method that never changes the object it is called for gets
`const` in front of its result type. It does not mark interface methods: that
promise binds code that is not written yet, so a person makes it.

## What a view costs the strict way

  - A type that can hold a resource cannot be a view, by the rule above
    ("Constants hold no I/O"), though a view freezes nothing for good.
  - Returning a part of a view is refused even if the caller only reads it.
    There is no `const` result.
  - Putting a part of a view into another object through a method is refused
    even if that object is the function's own: the method keeps it, as far as
    its caller can see.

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
  - a view: a `const` parameter or a `const` method's receiver. Nothing
    changes it during the call. The lowering records them on the IR
    function (`ir::Func::frozen_params`);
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
a block has to be for the optimiser: nothing computed under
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

  1. **Hoist**: ask once before a loop rather than per store. Done:
     "Hoisting across calls, as implemented", below.
  2. **Leave out the check where nothing can be locked.** Done: "Which writes
     check", below.

---

# What a `const` parameter used to mean

From 0.11.0 to 0.16.0 a `const` parameter accepted only an argument that was
frozen already, checked from the text of the call. It cost nothing and the
function could trust it. But it was a demand on the caller: a mutable value
needed `const x { f(x) }` around the call, a walk of the whole value, whether
or not anything else could change it. No function of the library ever used it.

Two other meanings had been rejected then, and the present one is made of
both with their objections answered:

  - *a promise that the function does not write, which still lets a second
    name change the value, so nothing can be left out* -- the second name is
    now ruled out at the call, or locked;
  - *a freeze around every call, a deep walk each time* -- only where a second
    name is possible at all.

A call that was valid then is valid now. One thing that compiled is refused: a
function that changes a part of its own `const` parameter through a call used
to trap when it ran.

# What is open

  - A `const` enum, and an enum module constant: what `match` taking a
    payload out of a frozen or immortal enum means.
  - Whether locals that never change have to say `const`. A `const` local
    may still copy, where something written later has the type of a part of
    it, so the word is not always free there.
  - Whether `spawn f("literal")` should be accepted the way `spawn
    f(CONSTANT)` is: a string literal is immortal for the same reason.
  - A `const` result, for a function that hands out a part of a view.
