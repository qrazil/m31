# Parity decision: enums with a reference payload as values (`Option<str>`, `Result<str, E>`)

Status: **implemented by JF3 on feat/json-fast, with a different IR
shape** (see "What JF3 built" at the end).
Owner: **the JSON plan's JF3** ("Enums with one reference payload as
two-word values", `/home/nox/homelab/apps/neo_reader/.north-star/json/plan_simd.json`,
branch `feat/json-fast`), per the ownership split recorded in
`docs/c-parity.md`. This run does not touch it; it supplies the parity
numbers and the constraints JF3 has to meet. Workload: `resopt_opt_str`.

## The gap, measured

A value enum (`docs/value-enums.md`) needs every payload to be a scalar or
another value enum. `Option<str>` carries a reference, so it is a heap box:
`rt_alloc` on every `Some`, a refcount pair around it, `free` when it dies.

Rows (`bench/parity/results/`; columns m31_med m31_min c_med c_min ratio
spread% m31_rss c_rss load):

```
2026-12-15-baseline.txt:        resopt_opt_str       5.1521   5.0662   0.5076   0.4812 10.150     3.8     6.3     6.1  2.16 OK           GAP
2026-12-15-baseline.txt:        resopt_opt_int       1.6056   1.5743   1.3317   1.3149  1.206     2.3     6.4     6.1  1.82 OK           GAP
2026-12-15-ablate-static-fns.txt: resopt_opt_str       4.9672   4.9251   0.5172   0.5013  9.604     1.8     6.3     6.1  2.19 OK           GAP
2026-12-15-ablate-inline-rc.txt: resopt_opt_str       5.1885   5.1336   0.5299   0.5131  9.791     3.1     6.3     6.1  2.46 OK           GAP
2026-12-15-cvariants.txt:       resopt_opt_str.inline1   5.0493   4.7560   0.3658   0.3655 13.803     2.3     6.3     6.0  1.92 OK           GAP
```

From `2026-12-15-resopt.txt` (the `report.sh --resopt` table):

```
| resopt_opt_str | 160000000 | 32.20 | 3.17 | 10.15x | 0.88 | 0.88 | 1.88 |
```

- 32.20 ns per call against C's 3.17: **10.15x**. Per call, 0.88
  allocations, 0.88 `rc_inc` and 1.88 `rc_dec` (7 of 8 calls return `Some`;
  `2026-12-15-census-counters.txt`: 140000108 allocations over 160000000
  calls).
- **No ablation knob moves it**: static linkage +5%, inline RC +4%, the
  probe +1%. The knobs explain 16% of the gap (`report.sh` ablation table),
  so up to the other 84% is the box itself.
- The scalar twin of the same loop, `resopt_opt_int` (a value enum, 0.00
  allocations per call), is 1.21x, and static-fns brings it to parity
  (0.869). That is roughly where `Option<str>` would land as a value.
- An estimate, not a measurement of this workload: the JSON audit's
  micro-probe (`compiler_opt_audit.md` §0, same machine) costs malloc + free
  of a 32-byte block at 30.7 ns and an out-of-line refcount pair at 2.86 ns.
  0.88 x 30.7 is 27 ns of the 29.03 ns gap, about 93%.
- Outside this benchmark the audit estimates +8-15% on JSON parse and 2x or
  more on `member().get()` traversal (item F), which is why JF3 exists.

## Proposed design (constraints for JF3)

1. **Scope.** An enum is a *ref-value enum* when exactly one of its
   variants' payloads is one reference (`str`, `bytes`, a collection, a
   struct, a boxed enum) and every other payload qualifies for a value enum.
   `Option<T>` for any reference `T`, `Result<str, E>` and
   `Result<Value, E>` for a value enum `E`.
2. **Layout: tag plus one word, 16 bytes**, `{int64_t tag; union { Obj *p;
   ... } u;}`, so it returns in `rax:rdx` like `Option<int>`
   (`docs/errors-decision.md` "it is the only shape that fits in
   registers"). A `Result<str, E>` whose `E` is wider than 8 bytes goes over
   the 16-byte cliff and through memory; it is still far cheaper than an
   allocation, but F4's tag merge (this run) applies to it as well.
3. **The refcount pass keeps one managed shape.** `docs/ir-v0.md` §2:
   "`ref` is the only managed type". Lowering splits a ref-value enum into
   two IR values, the tag (`int`) and the payload (`ref`), so the pass sees
   an ordinary `ref` and inserts `rc_inc`/`rc_dec` on it as it does for a
   local. A variant without the reference stores a static immortal sentinel
   in the payload word, not NULL: `rc_inc`/`rc_dec` already return early on
   `RC_IMMORTAL` and have no null test, and must not gain one.
4. **`Option<ref>` niche, optional second step.** The sentinel *is* `None`,
   so `Option<ref>` needs no tag at all: one word. That also fits a
   collection slot (`value-enums.md` §2 (1) excludes enums because a slot is
   one `int64_t`), so `List<Option<str>>` could stop boxing. Measure first;
   it is not needed for the parity number.
5. **Exclusions stay**: satisfying an interface and crossing `spawn`
   (`value-enums.md` §2 (2), (3)) keep the boxed representation. A copy now
   retains, so `rt_check_unique` at a thread boundary would have to walk the
   payload; boxing keeps the current rule instead of arguing a new one.
6. **Gates.** `ir::Module::verify` gains the new shape (a `val` with a
   `ref` half reaching a runtime call as a whole is a compiler bug). The
   corpus refcount invariant (`__rc_live=0`), `scripts/sanitize.sh`, and
   the destructor-timing cases in `corpus/` must stay green: a box released
   the payload when the box died, a value releases it when the local dies,
   and with one owner those are the same point.

## Semantics impact

None observable, by the same argument as `docs/value-enums.md` §4: an enum's
payload cannot be assigned and there is no identity operator, so one box or
two copies cannot be told apart. The payload is a reference either way: a
copy of the enum is a second reference to the same `str`, exactly what
binding `Some(str text)` produces today. Destructor timing is the one place
to check (above). No reference change; `docs/value-enums.md` gets a section
and `docs/ir-v0.md` §2 a sentence on the split.

## Approval needed

- **JF3 itself**: owned and scheduled by the JSON plan; its notes already
  say to stop with a measured design note if the change proves too risky.
- **A design-law note** in `docs/ir-v0.md` §2 (the split keeps "`ref` is
  the only managed type" true, so it is an addition, not a reversal).
- This run asks for nothing. When JF3 lands and `feat/json-fast` rebases
  onto `perf/c-parity`, rerun `bench/parity/run.sh -n 11 resopt_opt_str`
  and move the row out of the exceptions table if it is at or under 1.10x.

Until then resopt_opt_str is an **exception, pending JF3**, in
`docs/c-parity.md`.

## What JF3 built

`docs/value-enums.md` §7 has the rule. Against the proposal above:

- **Scope (1)** is wider: any enum whose variants each carry at most one
  reference, beside scalars, so `enum Token { End; Word(str); Items(List<int>); }`
  qualifies too. It is narrower in one way: the enum must not be stored in a
  field, another enum's payload or a container, so `Option<str>` inside a
  `Result<Option<str>, E>` stays boxed (the outer `Result` is a value).
- **Layout (2)** is as proposed: tag plus union, 16 bytes when the other
  payloads fit in a word.
- **IR shape (3)** differs. The value is not split into a tag and a `ref`;
  a `val(T)` that holds a reference is the second managed shape, and
  `RcInc`/`RcDec` on it become a switch on the tag in C
  (`rcv_inc_T<n>`/`rcv_dec_T<n>`, docs/ir-v0.md §2). No sentinel, no null
  test in `rc_inc`/`rc_dec`.
- **Niche (4)** is not done.
- **Exclusions (5)** are kept and extended: `spawn`, an interface, a
  `const` local or block and a lambda capture all demote the type back to a
  box (`Lowerer::box_it`).
- **Gates (6)**: `Module::verify` panics if such a value reaches a field, a
  payload, a runtime call, `EnumTake` or `EnumClone`. The corpus (807
  cases, refcount invariant) passed with the tier on; the sanitizer run is
  left to the plan's test phase.
