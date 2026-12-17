# The performance board

What is agreed, in what order, and why. Opened **2026-09-26** after the real
programs in `apps/` gave the first honest numbers, and after the value-enum
work showed that the remaining costs are structural rather than diffuse.

Everything here is *implementation* work except where marked, so most of it
can land after the language freezes. Two items change the language and are
called out as such.

The number that started this: **SHA-1 in `apps/git` runs at roughly ten times
the time C takes.** Not because the arithmetic is slow — because every
element access is an out-of-line call and the no-LTO gate forbids inlining
it away. That single fact accounts for most of the gap on every
byte-processing workload we have.

---

## 1. Inline the accessors, and hoist the metadata

**The biggest single win, and no semantic change.**

`a[i]` is an out-of-line call today. It should be address arithmetic in the
caller. Two halves:

  - **Inline the accessor** so the call disappears. The wrapper exists for
    bounds checking and the frozen-flag check, and both survive inlining.
  - **Hoist the data pointer and the length** into locals once, ahead of a
    loop, instead of reloading them on every access.

The second half is the one that needs care: hoisting is only legal if
nothing in the loop can reallocate the buffer. After the first half, a
simple loop contains no opaque call and the compiler can see that for
itself. Loops that *do* call something opaque need the guarantee to come
from somewhere else — which is item 2.

Measured precedent: the git agent did this by hand and got **+19%** on one
loop.

## 2. `const` makes hoisting legal across opaque calls — **language change**

Recorded in `docs/const-decision.md`, second decision. A frozen value's
pointer and length cannot move, so they can be held in registers across a
call the compiler cannot see into. Two parts:

  - **`const` is required where the compiler can prove no mutation**, so the
    guarantee is present in the source rather than rediscovered — and stays
    present, because removing it breaks the build instead of quietly
    removing the optimisation.
  - **`const` gains a block form**, `const b { ... }`, so a buffer that is
    filled, read and refilled can be frozen for the read and mutable for the
    refill. This is the only way to get the guarantee without the snapshot's
    deep copy.

Note the barrier this creates for the check-hoisting pass — see that record's
"Interaction with check hoisting".

**Status (JF2): the hoisting half is built** — src/middle/hoist.rs
`frozen_across` treats a module constant, a `const` local, a `const`
parameter and an object inside an enclosing `const` block as unchanged
across any call, with a loop that enters or leaves a block as the barrier
(docs/const-decision.md, "Hoisting across calls, as implemented"). The
required-`const` gate is still not built. Three passes beside it came from
the compiler audit (compiler_opt_audit.md items B and G):
src/middle/promote.rs keeps a loop-carried scalar field in a register,
src/middle/unswitch.rs runs a copy of a loop without its frozen checks when
every checked object is mutable, and src/middle/prove.rs removes a `str`
byte read's bounds check and a `+ 1`/`- 1` overflow check that the
program's own comparisons prove. A function that only computes
(`is_digit`) no longer counts as an opaque call for any of them
(`transparent_funcs`). Numbers: "JF2 measurements" below.

## 3. Errors are an id — **language change**

Recorded in `docs/errors-decision.md` §4. One 64-bit id, no payload, static
message table, OS errno as a reserved class.

`Result<int, Error>` goes from 32 bytes to 16, which is the ABI cliff:
returned in registers instead of through memory. Measured at **36× the boxed
version** in isolation, and it is the remaining gap between the clean style
and a hand-rolled flag in zlib. It also removes an allocation from every
error path.

Freeze-level: payloads cannot be added back later without changing the size
of every `Result` in every signature.

## 4. Inline storage for `Array`

An `Array` never grows, so its elements can sit immediately after the header
in one allocation instead of behind a pointer. One allocation instead of
two, and one less indirection on every access.

`bytes` cannot do this as-is because it grows; the variant that would work
there is a small-buffer optimisation, which is a separate and larger piece
of work.

## 5. Intern `Option.None` and every payload-free variant

A variant with no payload has nothing to distinguish one instance from
another, so one static immortal instance can serve forever. Identity is not
observable, so nothing can detect the sharing.

The field-less-type machinery from the closures work already does exactly
this, so the mechanism exists. The largest beneficiary is not errors but
`None`, which is constructed constantly.

Largely subsumed by item 3 for errors specifically; kept because it applies
to every enum, not only error enums.

---

## JF2 measurements

i7-8750H, core 2, gcc 14.2 -O2; A is 34af09d (JF1), B is the JF2 tree, both
built by their own release m31c and runtime. Evidence and scripts:
`.scratch/json/agents2/build-JF2/`.

**The scan loop** (the audit's probe shape written in m31: a whitespace
skip that keeps its position in an object field, over 16 MiB of spaces).
Per byte: A 0.96 ns, B 0.76 ns with gcc's JCC-erratum padding
(`-Wa,-mbranches-within-32B-boundaries`). Without the padding the same
machine code measured anywhere from 0.70 to 1.10 ns depending on where the
linker put the loop, and A 1.05-1.19: on this CPU a jump that crosses or
ends on a 32-byte boundary leaves the uop cache, so placement decides.
What the passes did to the loop: the field load, store and frozen check
are gone from it (promote.rs, unswitch.rs) and so is the byte read's
bounds check (prove.rs); gcc then drops the `+ 1`'s overflow check
itself. Turning that `+ 1` into a wrapping add in the IR as well was
measured and dropped: the loop's code was identical, and sha1 lost 11%
to loop counters gcc could no longer treat as signed counters that never
overflow (1.112x with it, 1.015x without, same build otherwise).

**JSON** (bench/json/run.py, 7 reps, MB/s medians, A -> B): parse from str
twitter 107 -> 112, citm 127 -> 136, catalog 121 -> 125, booklist 131 ->
139, canada 37.4 -> 36.6 (ranges overlap; an earlier run had 37.5 -> 38.0).
Parse from bytes +3% to +6% on the same four. Stringify unchanged (canada
22.9 -> 22.5, the rest within 1%). Book-list stages (bench.m31
--booklist, median us of 15 rounds): parse 1149 -> 1090, stringify 393 ->
394, utf8 118 -> 117.

**Programs** (11 interleaved runs, B/A of medians, outputs identical):

| program | default build | with JCC padding |
|---|---:|---:|
| trees | 1.015 | 1.009 |
| valenum-result | 1.008 | 1.002 |
| valenum-option | 1.042 | 1.002 |
| zlib | 0.997 | 1.012 |
| sha1 | 0.990 | 1.000 |
| sha256 | **1.106** | 1.006 |
| scan | 0.949 | 0.835 |

sha256's default-build 1.106 is placement, not code: `Hasher.block`, where
it spends its time, is the same emitted C in A and B, and starts at 32 mod
64 in A and 16 mod 64 in B (code before it grew: `run_blocks` has
read-only field loops the passes rewrote). With the padding the two agree,
and with `-falign-functions=64` the order flips (A 0.305 s, B 0.281 s).
The same padding makes A itself faster across the board (sha1 0.49 ->
0.42 s, zlib 0.57 -> 0.51 s): a build-flag question for later, not this
pass.

## Later, with a decision attached

**Slices — `(owner, offset, len)`.** Sub-ranges without copying, which is
what every parser in `apps/` actually wants; `substr` allocates today. The
owner reference keeps the data alive, which a raw pointer could not do
safely across a reallocation. It costs one indirection per access, and that
indirection hoists away inside a `const` region — so items 1 and 2 pay for
it. Needs its own discussion before anything is built.

**Escape analysis.** The general form of item 1's second half, and what
would let a non-escaping object live on the stack outright. Wanted, large,
and deliberately after everything above — most of its benefit on our actual
workloads is available more cheaply through `const`.

---

## The Monday run — 2026-09-28

### Step 0, sequential, before anything else: split `src/middle/lower.rs`

Item 4 of `docs/readability-plan.md`, moved to the front for a practical
reason rather than a readability one: **items 2, 3 and 5 all edit
`lower.rs`, and it is 7,000 lines.** Three agents in it at once is how the
last round produced merges that were textually clean and did not compile.

The split is mechanical, the seams are already identified in that plan, and
the 17 gates are exactly the safety net that makes it safe. `consts.rs` and
`hold.rs` are already separate, so the pattern exists. Nothing else starts
until this has landed on `master`.

### Then three worktrees in parallel

| | work | mostly touches |
|---|---|---|
| **A** | item 1 (accessor inlining + hoisting), then item 4 (`Array` inline storage) | `emit_c.rs`, `runtime/` |
| **B** | item 3 (errors as an id), then item 5 (intern payload-free variants) | every `lib/*.m31`, both `apps/`, enum lowering |
| **C** | item 2 (required `const`, and the `const` block) | `lexer.rs`, `parser.rs`, `fmt.rs`, `lower/`, `reference.md`, corpus |

A and B are ordered within themselves because the second item in each
changes the same code path as the first.

**Merge narrowest first: A, then C, then B.** B rewrites the error type of
every standard library module and both applications, so it should rebase
onto the others rather than the other way round.

### What each agent owns before it is allowed to merge

  - all 17 gates, including `sanitize.sh` — ASan is the only thing that
    caught the borrowed-read use-after-free, and three of these items change
    how values are borrowed;
  - all three application suites (markdown 42 tests, git 6 checks, tui);
  - for A and B, a *measurement* in the commit message, not an assertion:
    SHA-1 against the C baseline for A, the zlib throughput table for B.

### Known hazards, so they are not rediscovered

  - **B breaks the build until it is finished.** Changing `Error` changes
    every signature that returns one. The agent fixes `lib/` and `apps/` in
    the same change; there is no intermediate state that compiles.
  - **C must add the check-hoisting barrier** described in
    `docs/const-decision.md`, even though the hoisting pass does not exist
    yet, or the note will be lost.
  - **A's hoisting is only legal where no opaque call intervenes.** The
    version that hoists across calls needs C's `const` guarantee, so it is a
    follow-up, not part of A.
  - The standing agent rules apply: check the worktree is a `lang` worktree
    before the first edit, `git add/commit/status/diff/log` only, never
    `pkill` or `killall` — kill by PID — and scratch files in the scratchpad
    only.

### Not on Monday

The slice decision and escape analysis both need a conversation first. The
rest of the readability pass follows the `lower.rs` split once the three
worktrees have merged, not alongside them.

---

## Phase 2, after A/B/C merge: use the mechanisms, not just have them

Landing a mechanism and adopting it in real code are different jobs, and
only one of the three does the second automatically. Worth separating so
the difference isn't lost once all three show green:

  - **A (accessors, `Array` storage) is transparent.** Every existing
    program gets the win the moment it's merged — nothing to revisit.
  - **B (errors as an id) forces adoption by construction.** Changing
    `Error`'s shape breaks every signature that returns one, so the brief
    already requires rewriting every `lib/*.m31` error type and both
    applications in the same change. Nothing left to do here afterward.
  - **C (the `const` block, and `const` on parameters) does not.** The
    language gaining the ability to write `const b { ... }` changes no
    existing program. Two follow-up passes are real work, not automatic:

    1. **Find the read-process-refill loops and wrap them.** `io.m31`'s
       read loop, `zlib.m31`'s inflate loop, `sha1.m31`'s block loop,
       `base64.m31`, anything in `apps/tui` that repeatedly reads into one
       buffer — these are exactly the shape the block was built for, and
       none of them use it until someone goes back and adds it.
    2. **Mark read-only parameters `const` across `lib/` and `apps/`.**
       This is free (a promise, not a copy, per `docs/const-decision.md`)
       and it's what makes A's hoisting cross an opaque call instead of
       stopping at one. If the required-`const` gate from item 2 lands,
       it will force this; if it doesn't land (item 2 was scoped as a
       stretch goal), this has to be a deliberate pass instead of a
       compile error nagging someone into it.

  - **Re-measure at the application level once both passes land**, not
    just the isolated numbers A/B/C report from their own worktrees.
    SHA-1 and zlib throughput in `apps/git`, and the `apps/tui` benchmark,
    are the real scoreboard — a microbenchmark showing a mechanism works
    is necessary and not sufficient.

---

## Considered and not doing

**Constant-size arrays as a stack-allocated language feature.** Escape
analysis subsumes it, and it would add a second array type to a language
trying to have one of each thing.

**Splitting objects into a stack header and a heap payload.** The header
holds the reference count; two names for one object would mean two counts
for one buffer and a double free. Making the stack part a handle to a shared
heap header reintroduces exactly the indirection it was meant to remove. The
salvageable part of the idea — caching the pointer and length in stack
locals for the duration of a function — is item 1.

**Bare `{}` mini-scopes**, for earlier drops. `{}` is already an empty map
literal, so a block at statement position is ambiguous; and a general scope
is a second way to do what a function already does. If earlier release turns
out to be needed in real code, an explicit `drop x` statement is the honest
spelling.
