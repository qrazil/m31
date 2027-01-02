# Parity workloads: m31 against same-algorithm C

Each directory under `workloads/` is one workload: an m31 program, a C twin
that runs **the same algorithm on the same data**, and the output both must
print. The twins exist to measure what m31 itself costs. Neither side gets
a better algorithm, and the C side does not use SIMD intrinsics, other
libraries or tricks that the m31 program could not also use. Where the two
cannot do the same thing, for example because m31 has no `u32` or a
reference-payload `Option` is boxed, the difference is part of what is
measured, and the workload's paragraph below says what it is.

    workloads/<name>/main.m31      the m31 program
    workloads/<name>/main.c        the C twin
    workloads/<name>/expected.txt  what both print, byte for byte
    workloads/<name>/c_variants    optional: one line of cc flags per C build;
                                   the first line is the primary twin
    workloads/<name>/check.sh      optional: an extra check, run as
                                   check.sh <c-binary> <repo-root>

## Checking them

    heavy --mem 2G -- bench/parity/selftest.sh [--time] [workload...]

`selftest.sh` builds each m31 program with `./build.sh` (`cc -O2
-ffp-contract=off -pthread`, with the runtime as separate TUs) and each C
twin with `cc -O2 -ffp-contract=off main.c -lm`, once per `c_variants` line.
It diffs every output against `expected.txt`, runs `check.sh` where there is
one, and exits 0 only if everything matches. `--time` prints each binary's
user CPU time from one run. Binaries and outputs go to
`tmp/parity-selftest/` (override with `PARITY_SELFTEST_DIR`).

Timing is `bench/parity/run.sh`'s job: it uses pinned, alternating runs and a
median. The times below are a single `--time` run. They are only here to
show that each C twin runs for 0.3 to 2.0 s, which is long enough to time
and short enough to repeat.

## Sizes

User CPU seconds, one run each, `selftest.sh --time` under `heavy --mem 2G`
with gcc 14.2.1 on 2026-12-15. Eleven workloads were run at 6b46e31 with
load average 1.39 before and 1.80 after. fib and trees were rerun at their
final sizes at 67f8ffd plus the size change, with load average 1.82 before
and 1.79 after. "C twin" is the primary twin, the first `c_variants` line
or the plain build. The m31 column is for orientation only and is not a
parity result.

| workload | C twin (s) | m31 (s) | C variants (s) |
|---|---|---|---|
| bytescan | 0.50 | 1.55 | - |
| dyncall | 0.91 | 3.22 | - |
| fannkuch | 0.59 | 0.91 | - |
| fib | 0.52 | 1.91 | - |
| hashmap | 0.56 | 0.88 | - |
| nbody | 0.46 | 4.54 | - |
| resopt_opt_int | 1.36 | 1.60 | ALLOW_INLINE-0 1.36, ALLOW_INLINE-1 0.82 |
| resopt_opt_str | 0.49 | 5.32 | ALLOW_INLINE-0 0.49, ALLOW_INLINE-1 0.38 |
| resopt_res16 | 0.52 | 1.20 | ALLOW_INLINE-0 0.52, ALLOW_INLINE-1 0.48 |
| resopt_res32 | 0.60 | 1.98 | LAYOUT-nested32 0.60, LAYOUT-merged24 0.45, LAYOUT-flat16 0.42 |
| sha256 | 0.86 | 4.70 | - |
| spectral | 0.46 | 2.69 | - |
| trees | 0.42 | 1.30 | - |

## The workloads

Each paragraph ends with a fairness line: the result of reading `main.m31`
and `main.c` side by side. It says "same-algorithm OK" or lists every
difference found. "Representation" means a difference in how the data is
laid out. It is not a different algorithm, and it belongs to m31's cost.

**fib** measures calls. Naive doubly recursive `fib(35)`, twenty rounds,
summed. One `fib(35)` makes exactly **29860703** calls (2·fib(36) − 1), so
the whole run makes 597214060. A single `fib(35)` is about 0.01 to 0.04 s
of C, too short to time, which is why there are twenty rounds. `fib 1` (an argument on
either side) runs one round, so a counter check can expect exactly
29860703, for example with `bench/parity/counters.sh fib 1`. In C the depth is read from a `volatile`, so gcc
cannot prove `fib(35)` loop-invariant and compute it only once. m31's `fib`
is never hoisted, because its stack probe is a call into the runtime.
*Fairness: same-algorithm OK. The `volatile` only forces the rounds that m31
already does. gcc may unroll C's recursion, and that is the gap being
measured.*

**trees** measures allocation and refcounting. `bench/trees/trees.m31`
with 40 trees instead of 16, because 16 was 0.17 s of C. Each tree has
depth 18 and is built, counted and dropped. The C twin is
`bench/trees/trees.c` with the same 40 trees and one change: a Leaf is
`NULL`. m31 never
allocates a Leaf, because a payload-free variant is one immortal static
object, so only the 2^18 − 1 Branches per tree are allocated. The original C
mallocs the leaves too, which doubles its malloc/free calls.
*Fairness: same-algorithm OK after the NULL-leaf change. Representation: an
m31 Branch is an object header plus tag plus two pointers, where the C node
is 16 bytes. m31 frees each node when its count reaches zero, C in one
`release()` walk.*

**trees_arena** is **trees** with every tree in an arena of its own
(docs/reference.md §7.6), against the same C twin.
*Fairness: same algorithm and shape; C frees each branch, m31 the arena. That
is the question it asks: what a tree that is built, used and thrown away
together costs in each language as one would write it.*

**points** measures a `FlatList` (docs/reference.md §3.9a): a million points
side by side, built once, then each one changed and read in 200 rounds.
*Fairness: same algorithm, and the C sums are checked for overflow as m31's
are. Representation: an item has the 8-byte header of an object, so a point
is 24 bytes, where the C struct is 16. With a third word in the C struct the
two are about 5 % apart.*

**records** measures the allocator without recursion: a million flat
three-field objects pushed on a list, read once and dropped, 20 times. The C
twin mallocs each struct, keeps the pointers in an array that grows as the
list does, and frees them one by one.
*Fairness: same algorithm. Representation: an m31 object is an 8-byte header
plus the three fields, 32 bytes; C's 24-byte struct takes a 32-byte chunk of
glibc.*

**nbody** measures float arithmetic. The Benchmarks Game n-body: 5 bodies,
6000000 steps of `advance(0.01)`, with energy printed before and after to
nine places. Both sides use the same loop order and expression shapes, with
`-ffp-contract=off`, so the results agree bit for bit. The C twin uses libm
`sqrt`. m31 uses `math.sqrt`, which is correctly rounded and so gives the
same bits.
*Fairness: same algorithm, with two differences that belong to m31's cost.
(1) m31's `math.sqrt` is a software routine in `lib/math.m31` and C's
`sqrt` is one instruction (S1 makes it a built-in). (2) Representation: the
bodies are side by side in an `Array<Body>` (docs/reference.md §3.9) as in C's
array of structs, each behind the 8-byte header of an object, and a store into
one checks whether it may be changed.*

**spectral** measures floats over arrays. The Benchmarks Game spectral-norm
with N = 3000 and ten power-method rounds. `A(i, j)` is recomputed in the
inner loop over `Array<float>`. N = 1500 was 0.1 s of C, because gcc
vectorizes the inner loop at `-O2`.
*Fairness: same-algorithm OK. The same loops, and both sides compute
`A(i, j)` in int64 then convert. m31 checks `+` and `*` in `A` for overflow
and every `v[j]` against bounds. Those checks and the call to the stack
probe in the non-inlined `entry` are what stop gcc vectorizing the m31
loop. That is a cost to measure, not an unfairness. The final `sqrt` is
`math.sqrt` against libm `sqrt` and runs once.*

**fannkuch** measures array indexing and integer ops. The Benchmarks Game
fannkuch-redux, the plain sequential version, with n = 10, three rounds,
and the checksums summed. A single round is about 0.15 s of C, and n = 11
is about 11 times longer. The work is permutation generation with the
count[] odometer, then prefix flips. Both sides use `int64_t`/`int`.
*Fairness: same-algorithm OK. The same odometer, the same flip loop and the
same checksum. C writes results through pointers where m31 writes them to
an `Array<int>` out-parameter. m31 bounds-checks every index and
overflow-checks every `+` and `-`.*

**sha256** measures 32-bit word arithmetic. A plain FIPS 180-4 SHA-256,
written out in both languages, over 1 MiB of LCG bytes. Line 1 is the digest
of the input. Then the input is hashed 150 more times, with byte 0 changed
each round. `check.sh` runs the C twin with a path, so it writes the input
to `tmp/m1a/input.bin`, and checks that line 1 equals `sha256sum` of that
file.
*Fairness: same algorithm, with one documented difference. m31 has no
`u32`, so every word is an `int` kept in 0..2^32−1. Each addition is
followed by `& MASK`, and a rotate is two shifts, an or and a mask. The C
twin uses `uint32_t`, where wrap-around and rotates are free (gcc emits
`ror`). That masking is what this workload exists to measure. Everything
else matches: the same schedule array, the same round loop and the same
tail padding. m31 additionally bounds-checks the `bytes` and `Array`
accesses.*
`c_variants` times two more word representations against the same m31
program (`ablate.sh cvariants sha256`): `mask64` is m31's shape (int64
words masked after every add, a rotate built from shifts) without m31's
checks, and `rot64` is the same with a native 32-bit rotate. They size what
the missing `u32` costs on its own (`docs/decisions/parity-rotl32-u32.md`).

**bytescan** measures byte-at-a-time work on `str` and `bytes`. 1 MiB of
LCG ASCII text, then 100 rounds of: count lines and words with
`str.byte_at`, base64-encode into a preallocated `bytes`, decode into
another `bytes`, and compare the round trip.
*Fairness: same algorithm. Representation: m31's `str.byte_at` is an
out-of-line call into the runtime (`rt_str_byte_at`), and its `bytes`
indexing is inline but bounds-checked. C indexes raw pointers. m31 reads the
alphabet with `ALPHABET.byte_at(i)` where C indexes a `static const char[]`.
The round-trip compare is `bytes ==` against `memcmp`. Both decode from a
256-entry int table.*

**hashmap** measures `Map<int, int>` insert and lookup. 8 rounds. Each
round builds a fresh map of 500000 LCG keys starting from empty, then looks
up 1000000 keys: every inserted key, plus each key xor 0x5555, which is
almost always absent. The C twin is a C copy of the runtime's int map
(`runtime/rt.c`, "map"): 24-byte slots, one table, the splitmix64
finaliser, linear probing, rehash when (used+1)·10 ≥ cap·7, and doubling
from 8.
*Fairness: same table and same probe sequence. What C leaves out is m31's
own overhead, which is what is measured: every map operation is a call into
the runtime TU, and `set` checks mutability and takes the reentrancy guard.
What m31 has and C leaves out: a large table grows where it is
(docs/allocator.md), where the twin takes a new one with `calloc`.*

**dyncall** measures interface and closure dispatch. Part 1 sums `area()`
over 1024 shapes of three types held as `List<Shape>`, 100000 times, for
102400000 vtable calls. Part 2 runs a value through four capturing lambdas
taken in turn from a `List<Op>`, for 100000000 vtable calls. The C twin
hand-rolls the same shape m31 compiles to: one pointer to an object whose
header points at a function table. A lambda is a malloc'd object holding
its capture. objdump shows C keeps both loops as indirect calls, so gcc
does not devirtualize them.
*Fairness: same dispatch structure. m31 also does the following, all of it
measured cost: it bounds-checks `shapes[i]` and `ops[i & 3]`, runs a stack probe in every method and lambda, and
overflow-checks `*`, `+` and `/` in their bodies. Until 0.16.0 it also
retained and released the receiver of every call; the methods are `const`
now, which makes that unnecessary.*

**resopt_opt_int** measures `Option<int>` as a return value. `half(n)` is
`Some(n / 2)` for even n and `None` otherwise. The loop matches on it 200
million times, with n from a 31-bit LCG, so the branch is not predictable.
m31's `Option<int>` is a 16-byte value enum returned in rax:rdx with no
allocation. The C twin is a `{bool, int64_t}` struct, which has the same
size and ABI.
*Fairness: same-algorithm OK. `half()` is `noinline` in the primary C twin,
because gcc keeps m31's `half()` out of line (objdump of the m31 build
shows `call fn_main____half` in the loop), so like is compared with like.
The `-DALLOW_INLINE=1` variant shows what plain C gets when gcc inlines
it.*

**resopt_res16** measures `Result<int, E>` with a payload-free `E`.
`take(n)` is `Ok(n & 15)`, or `Err(Truncated)` / `Err(BadCode)` for 1 n in
512. Each error is matched to its variant. 300000000 calls. The Result is
16 bytes, a tag and a payload, returned in two registers. The C twin is a
`{tag, payload}` struct with the error code as the payload.
*Fairness: same-algorithm OK. The same 16-byte layout and the same ABI.
`take()` is `noinline` in the primary twin for the same reason as
resopt_opt_int, and `-DALLOW_INLINE=1` is the inlined variant.*

**resopt_res32** measures `Result<int, E>` where `E` carries ints:
`Truncated(int)` or `BadCode(int, int)`. The loop is the same as
resopt_res16, with 200000000 calls, and adds up the error payloads. m31
nests the enum tags, so `E` is 24 bytes and the Result is 32. That is past
System V's 16-byte limit, so it is returned through a hidden pointer into
the caller's stack. The C twin has three layouts, selected with
`-DLAYOUT=`:
- `nested32` (primary) is what m31 emits today.
- `merged24` uses one tag space for Ok, Err.Truncated and Err.BadCode. It
  is what a nested-enum tag merge (F4) would give.
- `flat16` is the merged layout with BadCode's second int narrowed to 32
  bits, so the Result fits in registers. m31 cannot express this without
  narrower ints. It is an upper bound only. The workload's values fit in
  32 bits, so the output is unchanged.

`take()` is always `noinline` here: once inlined, the layout never reaches
memory and the three layouts time the same.
*Fairness: same-algorithm OK for `nested32`, which has m31's layout and
ABI. `merged24` and `flat16` are deliberately not m31's layout. They are
the yardsticks that F4 and the "narrower ints" item are measured against.*

**resopt_opt_str** measures `Option<str>` as a return value. `name(n)` is
`None` for one n in eight, and otherwise `Some` of one of seven constant
strings. The loop adds up the lengths, 160000000 calls. A `str` payload is
a reference, so this `Option` is not a value enum. Every `Some` is a heap
object that is allocated, retained, released and freed (`rt_alloc` in the
emitted `name()`). The C twin returns a pointer to a static
`{length, bytes}` record, or NULL.
*Fairness: same algorithm. The difference is the representation: a boxed
`Option` against a nullable pointer. That allocation per call is exactly
the cost this workload measures. `size()` is a load of the length field on
both sides. `name()` is `noinline` in the primary twin, and
`-DALLOW_INLINE=1` is the inlined variant.*

**stdlib_text** measures the text library on short ASCII lines. It is the
benchmark repo's stdlib-text workload (`workloads/stdlib-text`, read-only
there): 900,000 lines of 8 to 15 mixed-case words and signed ints, joined
by spaces and tabs. Each line is split with `text.split_whitespace`, its
ints are parsed with `text.parse_int`, and it is rejoined, lowercased with
`unicode.lower`, rewritten with `text.replace` and searched with
`index_of(from:)`. The C twin is the same loop over `strtok_r`, `strtol`,
`tolower`, a `strstr` replace and `strstr`.
*Fairness: same algorithm, different libraries, as stdlib_math. C splits in
place with no allocation per word and lowercases ASCII only; m31's
`unicode.lower` is the full Unicode mapping, with an ASCII fast path since
S2. That difference is what the workload measures.*

**stdlib_format** measures number formatting and buffered output. It is the
benchmark repo's stdlib-format workload: 2,000,000 records of
`x.to_fixed(3)`, `text.group_digits(n.to_str())` and four `io.Writer.put`
calls into a 64 KiB buffer on `/dev/null`. The C twin uses
`snprintf("%.3f")`, a hand-written grouping over `snprintf("%ld")` and
`fputs` into a 64 KiB stdio buffer.
*Fairness: same algorithm, different libraries. C formats into stack
buffers; every m31 string is a heap object.*

`bench/parity/textcall/` and `bench/parity/mathcall/` are per-call
microbenchmarks for these library workloads, not workloads: each prints
`<function> <ns per call> <checksum>`, against a C twin with the same
inputs and checksums. `bench/parity/callbench.sh` builds and times them
with one or more compilers (`label=path/to/m31c`, so a saved compiler is a
saved stdlib) and prints the minimum per function and the ratios.
