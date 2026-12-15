# Parity decision: removing proven overflow, bounds and frozen checks

Status: **proposed, not implemented in this run.** These are compiler
passes, not language changes: a check is removed only where it provably
cannot fire, so every program traps where and when it trapped before.
Owners:

- **L1 overflow-check elimination and L2 bounds-check elimination: the JSON
  plan's JF2**, item (8), "remove bounds checks and overflow checks proven by
  loop range facts (Go prove-pass style)"
  (`/home/nox/homelab/apps/neo_reader/.north-star/json/plan_simd.json`,
  branch `feat/json-fast`), per the ownership split in `docs/c-parity.md`.
- **L3 frozen-check hoisting: a future run** (an extension of
  `src/middle/hoist.rs`; the JSON audit's item K). JF2's "const-aware
  hoisting" covers the data pointer and length, not this check; JF2 may take
  it, and otherwise it is open.

Workloads: spectral, resopt_opt_int, resopt_res16, fib, sha256, dyncall
(overflow); sha256, bytescan (bounds); fannkuch (frozen).

## The gap, measured

What the emitted C pays (`runtime/rt.h`): every `+ - *` is
`__builtin_*_overflow` plus a cold `rt_trap` call (`docs/reference.md` §6.1:
integer arithmetic traps on overflow); every `a[i]` tests `i` against the
length (`rt_index_get`/`rt_index_set`); every element or field store calls
`rt_check_mutable`, which tests the frozen flag in the refcount word
(`docs/const-decision.md`). The ablation knobs `nooverflow`, `nobounds` and
`nofrozen` remove each one from a tmp copy of the emitted C.

Rows (`bench/parity/results/`; columns m31_med m31_min c_med c_min ratio
spread% m31_rss c_rss load), baseline first:

```
2026-12-15-baseline.txt:          spectral             2.8861   2.8125   0.4704   0.4688  6.135     0.9     6.5     6.1  2.76 OK           GAP
2026-12-15-ablate-nooverflow.txt: spectral             1.7705   1.7126   0.4708   0.4680  3.761     0.7     6.5     6.0  1.89 OK           GAP
2026-12-15-ablate-nooverflow.txt: resopt_opt_int       1.1685   1.1478   1.3197   1.2981  0.885     0.9     6.4     6.1  2.07 OK           PARITY
2026-12-15-ablate-nooverflow.txt: resopt_res16         0.8894   0.8712   0.5774   0.5604  1.540     1.7     6.3     6.1  1.92 OK           GAP
2026-12-15-ablate-nooverflow.txt: fib                  1.5516   1.5219   0.5027   0.4983  3.087     1.7     6.4     6.0  2.72 OK           GAP
2026-12-15-ablate-nobounds.txt:   sha256               4.2562   4.1880   0.8086   0.7912  5.264     6.1     7.2     6.1  1.63 OK           GAP
2026-12-15-ablate-nobounds.txt:   bytescan             1.3251   1.3181   0.4940   0.4931  2.682     1.6    10.5     6.1  1.64 OK           GAP
2026-12-15-baseline.txt:          fannkuch             0.9306   0.9270   0.6120   0.6046  1.521     2.3     6.4     6.1  1.75 OK           GAP
2026-12-15-ablate-nofrozen-101243.txt: fannkuch             0.6786   0.6761   0.5799   0.5744  1.170     0.4     6.3     6.1  1.61 OK           GAP
2026-12-15-ablate-nooverflow-101231.txt: fannkuch             1.0542   1.0504   0.5933   0.5859  1.777     2.0     6.3     6.1  1.66 OK           GAP
```

Win (1 - ratio_knob / ratio_base) and share of the gap
(`bench/parity/report.sh` ablation table and `--shares`):

| check | knob | geomean win (13) | workloads >= 10% win | share of that gap |
|---|---|---:|---|---|
| overflow (L1) | nooverflow | +11% | spectral +39%, resopt_opt_int +27%, resopt_res16 +24%, fib +15%, sha256 +11% (and dyncall +9.9%) | spectral 46%, resopt_opt_int 156%, resopt_res16 47%, fib 20%, sha256 13%, dyncall 14% |
| bounds (L2) | nobounds | +2% | sha256 +12% (and bytescan +9.7%) | sha256 15%, bytescan 15% |
| frozen (L3) | nofrozen | +3% | fannkuch +23% (reproduced) | fannkuch 67% |

- **spectral** is the large one: the checked `+` and `*` in `entry(row,
  column)`, `(row + column) * (row + column + 1) / 2 + row + 1`, inside a
  3000 x 3000 loop. Every operand is bounded by the loop guards
  (`row < ORDER`, `column < ORDER`, `ORDER = 3000`), so a range pass can
  prove none of them overflows.
- **resopt_opt_int / resopt_res16**: the loop's LCG,
  `(state * 1103515245 + 12345) & 0x7FFF_FFFF`. `state` comes out of the
  mask, so it is in `0 .. 2^31 - 1` and the product is under 2^61: provable
  from the mask alone. Removing that check takes resopt_opt_int to parity on
  its own (0.885x).
- **fannkuch** stores into `Array<int>` in its flip loop, and every store
  calls `rt_check_mutable`. With the check gone it is 1.170x (from 1.521x).
  The `nooverflow` knob is -17% there, reproduced: a code-layout side effect
  of wrapping arithmetic (the static instruction count barely moves, 384
  against 378), not a negative cost of the checks.
- These are **upper bounds**. Some of the overflow share may disappear on
  its own once F1 (internal linkage) lets gcc inline `entry` and see the
  loop bounds, since gcc's value-range propagation does fold
  `__builtin_*_overflow` when it knows the operand ranges. Rerun
  `ablate.sh nooverflow --all` on the tip after F1 and F3 land (M9): what
  is left is the real L1 bound.

## Proposed design

One IR pass family, after lowering and after `hoist.rs`, on the SSA the IR
already is (`src/middle/hoist.rs` explains why SSA makes "the same object on
every iteration" checkable without alias analysis):

1. **Range facts (L1, L2).** Intervals for `int` values from constants,
   `& mask`, `>> n`, `% n`, loop induction variables with a dominating
   `i < n` guard, and `size()`/`len` of an object whose length the loop
   cannot change (`hoist.rs`'s own condition). An overflow check whose
   operand intervals cannot overflow becomes the plain operator; an index
   check whose index is in `0 .. len - 1` becomes the unchecked access.
   Go's prove pass and LLVM's IndVarSimplify do this; the fact language
   needs no more than intervals and one dominating guard.
2. **Loop versioning where a fact is only likely (L2, L3).** Test once
   before the loop (`n <= a.size()`, or "this array is not frozen" for L3),
   and run an unchecked copy of the loop if it holds, else the original
   checked loop. The original loop traps at exactly the iteration and
   statement it trapped at before, so no trap moves. This is how L3 is done
   without moving the frozen trap to the loop head.
3. **The `const` block is a barrier (L3).** `docs/const-decision.md`,
   "Interaction with check hoisting": a `const` block freezes in place, so a
   hoisted frozen check is valid only up to the next `const` block in the
   loop; a loop that contains one is not versioned. A callee that freezes a
   value unfreezes it before returning, so an ordinary call is not a barrier.

## Semantics impact

None. `docs/reference.md` §6.1 says the operators trap on overflow, an
out-of-range index traps and a frozen object traps on change; this keeps
every one of those traps, at the same place, and removes only tests that
cannot fail. Trap messages and evaluation order are unchanged. No reference
change and no design-law change; `docs/ir-v0.md` gets the pass listed next to
`hoist.rs`. The corpus traps directory (`corpus/traps/`) is the regression
net: every trap there must still fire with the same message.

## Approval needed

- **L1 and L2**: none beyond JF2's own (owned and scheduled by the JSON
  plan; its rules: the full gates, ASan, the corpus with zero live objects,
  before/after numbers). This run asks for nothing. When JF2 lands and
  `feat/json-fast` rebases onto `perf/c-parity`, rerun
  `bench/parity/run.sh -n 11 --all` and update the exceptions table.
- **L3**: the owner's go-ahead for a run that extends `hoist.rs`
  (no language change, so no reference approval), or JF2 taking it.

Until then spectral (overflow), fannkuch (frozen) and the overflow and
bounds shares of the other rows are **exceptions or remaining gaps,
pending these passes**, in `docs/c-parity.md`.
