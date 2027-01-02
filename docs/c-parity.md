# m31 against C: where the time goes

The scoreboard of the C-parity run (branch `perf/c-parity`, cut from
v0.15.0, 01c89d8). The goal was m31/C <= 1.10x median CPU time on every
workload, except a short list of measured exceptions. This page is the
**final state (M9, regenerated after F2 landed, 2026-12-22)**: every
number in the tables below is from the branch tip (`bb54db1`), re-measured
from a clean clone and a clean build, with the M2 checkpoint (2026-12-15,
before any fix) as the "before" column. It answers where m31's extra time
comes from, what Result and Option cost, and what is left.
`scripts/parity-check.sh` guards it (M8; thresholds re-baselined on this tip
in M8T, see "Regression guard").

Headline (2026-12-22, i7-8750H, gcc 14.2.1, `-O2 -ffp-contract=off`):

- **3 of 16 workloads are at parity** (resopt_opt_int 0.65x, resopt_res16
  0.97x, resopt_res32 0.60x). **The geometric mean is 1.98x C, down from
  3.54x** (the 13 M2 workloads: 1.93x, down from 3.31x).
- **Landed:** F1 (internal linkage, `274c156`), F2 (inline RC fast path,
  `bb54db1`), F3 (stack-probe elision in probe leaves, `64d4a80` +
  `d81877b`), S1 (math built-ins and fast paths, `d09d8c4` + `eace0ef`), S2
  (text and format fast paths, `32cb124`). **Measured and not landed**
  under the owner's Q3 rule (>= 10% on >= 2 workloads): F4 (Result tag
  merge).
- **Largest wins:** nbody 10.16x -> 1.66x (S1's `sqrtsd`, F3, F2),
  resopt_res32 3.28x -> 0.60x (F1), sha256 6.01x -> 2.53x and spectral
  6.13x -> 2.98x (F3), stdlib_math 5.97x -> 2.35x (S1), stdlib_text 6.35x
  -> 2.94x and stdlib_format 2.71x -> 1.56x (S2), dyncall 3.23x -> 1.98x
  (F3, F2).
- **Result and Option:** a scalar payload costs nothing against C
  (0.00 allocations per operation, 0.60x to 0.97x C on the tip). Only a
  reference payload costs: boxed `Option<str>` is 8.47x C with 0.88
  allocations per operation (Exceptions, JSON plan JF3).
- **13 workloads stay over 1.10x**, each in Exceptions below with its
  measured cause; no Remaining gaps are left. What is left is outside what
  this run was approved to change: overflow, bounds and frozen checks the
  compiler cannot yet prove away (L1-L3, JSON plan JF2), the probe in
  recursive non-leaf functions (fib, sin/cos/tan), the retain around an
  interface call (dyncall), `str.byte_at` as a runtime call (C1), the
  allocation and refcount traffic of `str`-heavy and node-heavy code
  (trees, stdlib_text, stdlib_format), and boxed reference-payload enums.
- **Machine drift.** The C twins ran 7% to 27% faster on 2026-12-22 than on
  2026-12-15 (median about 11%; trees' malloc-bound twin 27%), so part of
  each "change" is the machine, not m31. trees went from 3.05x to 3.38x for
  that reason alone: before F2, v0.15.0's compiler and runtime timed
  directly against the tip's on trees were 1.2% *slower*, not faster
  (`results/2026-12-22-ab-m9-trees-tip-vs-v0150-direct.txt`), and F2 took
  another 3.8% off trees.

## How it was measured

- **Workloads.** `bench/parity/workloads/`: 16 programs, each with a C twin
  that runs the same algorithm (see `bench/parity/README.md` for each
  fairness note). M2 had 13; S1 added stdlib_math and S2 added stdlib_text
  and stdlib_format, the benchmark repo's three stdlib workloads.
- **Timing.** `bench/parity/run.sh`: m31 and C run alternately, pinned to one
  core, and stdout is checked on every run. The number is the median
  user+sys CPU time. The scoreboard run has 11 rounds; each knob has 5.
- **Static analysis.** `bench/parity/emitstat.sh` counts call sites in the
  emitted C, objdump sizes, and gcc's reasons for missed inlining.
- **Dynamic counts.** `bench/parity/counters.sh` runs a build with
  `-DRT_COUNT_OPS` and counts runtime calls.
- **Ablation.** `bench/parity/ablate.sh` and `bench/parity/ablate/` each
  remove one overhead from a tmp copy of the emitted C. The runtime, the
  compiler and the C twin are not touched. A knob's win is an **upper bound**
  on the matching fix.
- **Not available:**
  - `perf` is not installed (installing it needs `sudo dnf install perf`,
    which was not approved), so there are no cycle, instruction or
    branch-miss counts. Counters and ablation stand in for them.
  - `glibc-static` is not installed either, so the `static-link` knob fell
    back to a non-PIE build (`-fno-pie -no-pie`); every results header
    records this.
- **The final run.** A clean clone of `perf/c-parity` at `bb54db1` (F2 on
  top of M9's `11db33a`), a fresh `./dev build` (the release `m31c` hashes
  to `4f385340b7db`, the same binary as M8 and M9: F2 changed only the
  runtime, which is compiled with each program), `ablate.sh check` (every
  knob builds and prints `expected.txt` on every workload), then
  `ablate.sh sweep -l final`: the 11-round scoreboard run, every knob with 5
  rounds, cvariants and the census, each step through `heavy --mem 2G`,
  waiting for the 1-minute load average to drop below 2. Load during the
  scoreboard rows was 1.06 to 1.87 (knob rows 1.0 to 2.2); no row is NOISY
  (scoreboard spread <= 5.7%). The dynamic counts are identical to M9's on
  every workload (F2 moves no retain or release, it only inlines them);
  the emitted `.text` grew 9% to 38% on the 12 workloads that retain or
  release in their own code (nbody 5999 -> 7991 bytes), stayed the same on
  the three scalar resopt workloads, and shrank 5% on trees. M9's own
  final run (`2026-12-22-final.txt`, before F2) stays in results/; the
  later file's rows replace it.
- **Noise at M2.** One M2 baseline row (resopt_res16, 11.8% spread) was
  NOISY; it was rerun with 11 rounds (`2026-12-15-baseline-101209.txt`, 5.7%
  spread), and that row replaces it. Three surprising M2 knob results were
  rerun and reproduced: fannkuch nooverflow and nofrozen, and fib
  static-fns.

Regenerate (each step through heavy, one at a time):

    bench/parity/ablate.sh check                 # every knob builds and prints expected.txt
    bench/parity/ablate.sh sweep -l final        # scoreboard -n 11, every knob -n 5, cvariants, census
    bench/parity/report.sh > tables.md           # Scoreboard and Breakdown
    bench/parity/report.sh --resopt              # the Result and Option tables
    bench/parity/report.sh --shares              # the share table under Exceptions
    bench/parity/report.sh --fixes               # the M2 fix ranking table (always M2's files)
    bench/parity/report.sh --check               # this page holds all four verbatim
    bench/parity/verdicts.sh                     # every row over 1.10x is in Exceptions or Remaining gaps

`PARITY_LABEL=baseline bench/parity/report.sh` prints the M2 checkpoint's
tables as they were (git `1828fce` has that page).

## Scoreboard

Generated by `bench/parity/report.sh` from `bench/parity/results/2026-12-22-final-044736.txt` (a later file's row replaces
an earlier one's for the same workload). CPU time is the median user+sys
of the timed runs (m31 and C alternating, pinned to one core). PARITY means m31/C <= 1.10x;
NOISY means one side's interquartile range was over 10% of its median.
"before" is m31/C before the fixes: M2's baseline (`bench/parity/results/2026-12-15-baseline.txt` + `bench/parity/results/2026-12-15-baseline-101209.txt`), or for a
workload M2 did not have, the run before the S1 or S2 fix that added it (`bench/parity/results/2026-12-17-s1-before.txt`, `bench/parity/results/2026-12-21-s2-before.txt`). "change" is
after / before - 1: negative means m31 moved closer to C. The C twins also drift between
the two dates, so a change of a few percent is not a measured effect of the fixes.

| workload | before m31/C | from | m31 (s) | C (s) | after m31/C | change | spread | load | verdict |
|---|---:|---|---:|---:|---:|---:|---:|---:|---|
| bytescan | 2.97x | M2 | 1.3371 | 0.4523 | 2.96x | 0% | 2.0% | 1.40 | GAP |
| dyncall | 3.23x | M2 | 1.6278 | 0.8220 | 1.98x | -39% | 5.0% | 1.40 | GAP |
| fannkuch | 1.52x | M2 | 0.8575 | 0.5609 | 1.53x | +1% | 0.8% | 1.32 | GAP |
| fib | 3.62x | M2 | 1.6107 | 0.4580 | 3.52x | -3% | 2.9% | 1.33 | GAP |
| hashmap | 1.18x | M2 | 0.8631 | 0.7446 | 1.16x | -2% | 1.6% | 1.33 | GAP |
| nbody | 10.16x | M2 | 0.6804 | 0.4103 | 1.66x | -84% | 0.8% | 1.31 | GAP |
| resopt_opt_int | 1.21x | M2 | 0.7729 | 1.1826 | 0.65x | -46% | 0.6% | 1.24 | PARITY |
| resopt_opt_str | 10.15x | M2 | 3.6942 | 0.4362 | 8.47x | -17% | 1.8% | 1.16 | GAP |
| resopt_res16 | 2.02x | M2 | 0.4563 | 0.4682 | 0.97x | -52% | 2.6% | 1.07 | PARITY |
| resopt_res32 | 3.28x | M2 | 0.3008 | 0.5038 | 0.60x | -82% | 1.1% | 1.06 | PARITY |
| sha256 | 6.01x | M2 | 1.8365 | 0.7249 | 2.53x | -58% | 0.6% | 1.11 | GAP |
| spectral | 6.13x | M2 | 1.2750 | 0.4285 | 2.98x | -52% | 1.5% | 1.14 | GAP |
| stdlib_format | 2.71x | S2 | 1.5912 | 1.0177 | 1.56x | -42% | 5.7% | 1.21 | GAP |
| stdlib_math | 5.97x | S1 | 2.2303 | 0.9470 | 2.35x | -61% | 1.8% | 1.21 | GAP |
| stdlib_text | 6.35x | S2 | 3.0874 | 1.0496 | 2.94x | -54% | 2.7% | 1.18 | GAP |
| trees | 3.05x | M2 | 1.0880 | 0.3214 | 3.38x | +11% | 3.8% | 1.87 | GAP |
| **geometric mean** | **3.54x** | | | | **1.98x** | -44% | | | 3 of 16 at parity |

## Breakdown

### Static and dynamic census

Static: call sites in the emitted C, whole program including the stdlib it pulls in
(`bench/parity/emitstat.sh`, `bench/parity/results/2026-12-22-census-emitstat.tsv`). "ext calls" are calls to `fn_*` functions
with external linkage. Dynamic: calls counted at run time by the `RT_COUNT_OPS` build
(`bench/parity/counters.sh`, `bench/parity/results/2026-12-22-census-counters.txt`); `rc_live` is objects still live at exit.

| workload | probe sites | rc_inc sites | rc_dec sites | alloc sites | ext calls | .text m31/C (B) | probes run | rc_inc run | rc_dec run | allocs run | rc_live |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| bytescan | 3 | 2 | 9 | 2 | 0 | 3816 / 935 | 201 | 2 | 9 | 7 | 0 |
| dyncall | 1 | 2 | 5 | 15 | 0 | 1895 / 741 | 1 | 202.4M | 202.4M | 1030 | 0 |
| fannkuch | 2 | 0 | 5 | 1 | 0 | 1663 / 462 | 4 | 0 | 10 | 10 | 0 |
| fib | 53 | 45 | 107 | 46 | 3 | 1411 / 1255 | 597.2M | 4 | 9 | 5 | 0 |
| hashmap | 1 | 0 | 2 | 1 | 0 | 546 / 889 | 1 | 0 | 8 | 8 | 0 |
| nbody | 70 | 36 | 103 | 6 | 0 | 7991 / 1079 | 6.0M | 120.0M | 120.0M | 32 | 0 |
| resopt_opt_int | 1 | 0 | 1 | 1 | 0 | 151 / 136 | 1 | 0 | 0 | 0 | 0 |
| resopt_opt_str | 1 | 1 | 2 | 2 | 0 | 624 / 139 | 1 | 140.0M | 300.0M | 140.0M | 0 |
| resopt_res16 | 1 | 0 | 1 | 1 | 0 | 196 / 204 | 1 | 0 | 0 | 0 | 0 |
| resopt_res32 | 1 | 0 | 1 | 1 | 0 | 230 / 275 | 1 | 0 | 0 | 0 | 0 |
| sha256 | 3 | 1 | 11 | 1 | 0 | 4173 / 1997 | 2.5M | 151 | 759 | 608 | 0 |
| spectral | 71 | 28 | 96 | 3 | 0 | 6864 / 511 | 67 | 7 | 23 | 16 | 0 |
| stdlib_format | 80 | 94 | 254 | 58 | 0 | 18524 / 1135 | 12.0M | 16.0M | 38.5M | 22.5M | 0 |
| stdlib_math | 68 | 28 | 93 | 3 | 0 | 19992 / 856 | 240.3M | 3 | 8 | 5 | 0 |
| stdlib_text | 30 | 51 | 109 | 6 | 0 | 8494 / 1651 | 1.8M | 63.6M | 83.5M | 19.9M | 0 |
| trees | 3 | 1 | 7 | 3 | 6 | 1202 / 6350 | 41.9M | 21.0M | 41.9M | 10.5M | 0 |

### Ablation: share of the gap per knob (upper bounds)

Each knob removes one overhead from a tmp copy of the emitted C (`bench/parity/ablate.sh`,
`bench/parity/ablate/`); the C twin is never changed. A cell is the m31/C ratio's change,
1 - ratio_knob / ratio_base: +20% means the knob made m31 20% faster relative to C. It is an
UPPER BOUND on the matching fix, not a promise. Changes within a few percent are noise
(the runs' spread is in the files). "explained" adds the positive reductions of the ratio,
in units of C time, over the gap (ratio - 1); the knobs overlap, so it can pass 100%.
"unexplained" is what no knob accounts for. PARITY rows have no gap to explain.

Files: `bench/parity/results/2026-12-22-ablate-nostackcheck-051202.txt`, `bench/parity/results/2026-12-22-ablate-static-fns-051913.txt`, `bench/parity/results/2026-12-22-ablate-inline-rc-045435.txt`, `bench/parity/results/2026-12-22-ablate-inline-strbyte-045808.txt`, `bench/parity/results/2026-12-22-ablate-nooverflow-050837.txt`, `bench/parity/results/2026-12-22-ablate-nobounds-050138.txt`, `bench/parity/results/2026-12-22-ablate-nofrozen-050508.txt`, `bench/parity/results/2026-12-22-ablate-static-link-052247.txt`, `bench/parity/results/2026-12-22-ablate-slowcall-051528.txt`.

| workload | m31/C | nostackcheck | static-fns | inline-rc | inline-strbyte | nooverflow | nobounds | nofrozen | static-link | slowcall | explained | unexplained |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| bytescan | 2.96x | -2% | -1% | +1% | +28% | +8% | +11% | +11% | -1% | -6% | 90% | 10% |
| dyncall | 1.98x | -2% | -2% | -2% | 0% | +9% | +3% | -3% | -2% | -2% | 24% | 76% |
| fannkuch | 1.53x | -1% | +1% | +1% | -1% | -5% | +7% | +24% | +1% | -2% | 99% | 1% |
| fib | 3.52x | +59% | -16% | +2% | -2% | +17% | +1% | +1% | -1% | -38% | 113% | 0% (knobs overlap) |
| hashmap | 1.16x | 0% | 0% | 0% | 0% | 0% | 0% | 0% | 0% | 0% | 1% | 99% |
| nbody | 1.66x | -1% | +2% | -11% | +1% | -3% | +3% | +14% | 0% | 0% | 51% | 49% |
| resopt_opt_int | 0.65x | -1% | -2% | +2% | -1% | 0% | +1% | 0% | -1% | +1% | - | - |
| resopt_opt_str | 8.47x | -10% | 0% | -5% | -1% | -7% | -3% | -1% | -3% | -10% | 0% | 100% |
| resopt_res16 | 0.97x | 0% | +3% | +2% | 0% | +2% | +2% | +1% | +7% | -15% | - | - |
| resopt_res32 | 0.60x | +8% | +2% | 0% | +2% | -2% | +2% | 0% | +1% | -14% | - | - |
| sha256 | 2.53x | -9% | +1% | -1% | 0% | +10% | +13% | -10% | -1% | -10% | 40% | 60% |
| spectral | 2.98x | +10% | +1% | 0% | -1% | +47% | -4% | +10% | +1% | -4% | 105% | 0% (knobs overlap) |
| stdlib_format | 1.56x | -1% | -1% | -2% | +3% | +2% | -2% | -1% | -1% | -3% | 12% | 88% |
| stdlib_math | 2.35x | +21% | 0% | +2% | +1% | +4% | 0% | +1% | 0% | -15% | 48% | 52% |
| stdlib_text | 2.94x | +1% | 0% | +1% | 0% | 0% | 0% | +1% | +1% | -3% | 5% | 95% |
| trees | 3.38x | +6% | 0% | 0% | 0% | +2% | 0% | +3% | +1% | -3% | 18% | 82% |
| **geometric mean** | | +7% | -1% | -1% | +2% | +6% | +2% | +4% | 0% | -7% | | |

## Where the extra latency comes from, per workload

These readings combine the tip's census, counts and knobs above
(`2026-12-22-census-*`, `2026-12-22-ablate-*-HHMMSS`, the run after F2).
"+N%" is a knob's ablation win, "share" its share of the gap (table under
Exceptions). The M2 readings these replace are in git (`1828fce`), M9's
before F2 in `11db33a`; what changed is said per workload. With F2 landed
the `inline-rc` knob has nothing left to remove (its wrapper calls an
`rc_dec` that is already inline): its cells are now within noise, except
nbody's -11%, which is code layout.

- **fib (3.52x, was 3.62x).** Still 597,214,063 probe calls: F3 skips the
  probe only in *probe leaves* (functions that call no m31 function,
  cannot park and have at most 512 bytes of locals), and `fib` calls
  itself. nostackcheck wins +59% (share 82%),
  nooverflow +17% (the `-` and `+` checks). static-fns is -16%, which is
  why F1 keeps a directly self-recursive function extern (gcc's split
  `fib.part.0` tests the base case inline). Closing it needs a cheaper
  probe for recursive functions, which no approved fix covers.
- **stdlib_math (2.35x, was 5.97x before S1).** S1 made `sqrt`, `floor`,
  `round` and the rest instructions and took the allocation out of trig.
  What is left: 240.3M probe calls (sin, cos, tan and their reduction keep
  the probe; nostackcheck +21%, share 36%), and the algorithms themselves:
  per call `pow` 5.35x libm, `hypot` 4.22x, `cbrt` 3.24x, `log` 3.35x,
  `exp` 3.02x (S1 per-call table under Fix order).
- **nbody (1.66x, was 10.16x).** S1 turned `math.sqrt` into one `sqrtsd`,
  F3 took the probe count from 336M to 6.0M, and F2 made the 120M
  `rc_inc` and 120M `rc_dec` (every `bodies[i]` read retains a reference
  element) inline: 2.52x -> 1.66x, -35.3% in the M9 A/B. What is left:
  nofrozen +14% (share 36%, the field stores' `rt_check_mutable`, L3),
  nobounds +3%, and the retain itself, which only an array of value
  structs would remove (language-level, not proposed).
- **dyncall (1.98x, was 3.23x).** F3 removed all 202.4M probes (1 left),
  and F2 made the `rc_inc`/`rc_dec` pair around each of the 202.4M vtable
  calls inline: 2.77x -> 1.98x, -28.3% in the M9 A/B. What is left:
  nooverflow +9%, nobounds +3%; 76% is not explained by any knob: the
  indirect call through the vtable and the retain of the receiver around
  it, where the C twin's function pointer call carries no reference.
- **sha256 (2.53x, was 6.01x).** F3 took the probe count from 1.43G to
  2.5M (`rotr` and the other helpers are probe leaves now). Left: nobounds
  +13% and nooverflow +10%, and the u32 emulation that no knob isolates (a
  mask after every add, and a rotate built from two shifts, an or and a
  mask). The C twin with m31's masked int64 words is 1.49x the `uint32_t`
  twin (`2026-12-15-cvariants-105529.txt`; `docs/decisions/parity-rotl32-u32.md`).
  nostackcheck and nofrozen are -9% and -10% with 2.5M probes and no frozen
  check in the loop: code layout, not cost.
- **spectral (2.98x, was 6.13x).** F3 removed the probe from `entry`
  (67 probe calls left). nooverflow wins +47% (share 71%): the checked `+`
  and `*` in `entry(row, column)` stop gcc vectorizing the inner loop.
  That is L1 (JSON plan JF2).
- **stdlib_text (2.94x, was 6.35x before S2).** S2 gave `unicode.lower`
  and `upper` an ASCII pass and `split_whitespace` an inline scan, and F2
  took another 6.3% (3.16x -> 2.94x). Left: 19.9M allocations and 83.5M
  `rc_dec` per run (22 allocations a line: the pieces, a `substr` per
  word, the lowered and replaced lines), where the C twin splits in place
  and mallocs once a line. No knob wins more than +1% (95% unexplained):
  the cost is the allocation and release path itself.
- **stdlib_format (1.56x, was 2.71x before S2).** S2's `to_fixed`,
  `group_digits` and `Writer.put` paths; F2 took 1.7%. Left: 22.5M
  allocations (11 a record: every `str` is a heap object, where C formats
  into stack buffers); inline-strbyte +3%, the rest within noise (88%
  unexplained).
- **trees (3.38x, was 3.05x).** It did not get slower: before F2 the tip
  against v0.15.0's compiler and runtime, timed directly, was 1.2% faster
  (`2026-12-22-ab-m9-trees-tip-vs-v0150-direct.txt`; the same run's ratios
  3.43x tip and 3.55x v0.15.0), and F2 took another 3.8% off (3.58x ->
  3.38x). The C twin, which is malloc-bound, ran 27% faster than at M2.
  Per run: 10.5M allocations, 21.0M `rc_inc`, 41.9M `rc_dec` and 41.9M
  probes (`build` and `check` recurse); nostackcheck +6%, nofrozen +3%,
  82% unexplained. The rest is the allocation and release path
  (`rt_alloc`, the drop function and the `rc_release` queue against
  `malloc` and one `release()` walk) and a bigger node (a 16-byte object
  header plus tag and two pointers against C's 16 bytes; RSS 19.4 MiB
  against 9.8 MiB).
- **bytescan (2.96x, unchanged).** `str.byte_at` is an out-of-line call
  into rt.c for every byte (about 3.3M per round). inline-strbyte wins
  +28% (share 42%, C1, not approved); nobounds and nofrozen +11% each,
  nooverflow +8%.
- **fannkuch (1.53x, unchanged).** `rt_check_mutable` on every
  `Array<int>` store in the flip loop: nofrozen +24% (share 71%, L3),
  nobounds +7%.
- **hashmap (1.16x, unchanged).** 99% unexplained. Every map operation is
  a call into the runtime TU, and `match (m.get(k))` lowers to
  `rt_map_has` then `rt_map_get`, two probes per hit where C probes once.
  A single-probe lowering would address it; it is not in this plan.
- **resopt_opt_str (8.47x, was 10.15x).** 0.88 allocations, 0.88 `rc_inc`
  and 1.88 `rc_dec` per call; no knob wins (100% unexplained), and F2 took
  5.4%. The cost is the box. See Result and Option.
- **resopt_opt_int, resopt_res16, resopt_res32 (0.65x, 0.97x, 0.60x; were
  1.21x, 2.02x, 3.28x).** At parity. F1 lets gcc inline `take`/`half`,
  which the C twin forbids with `noinline`; F3 removed their probes.

## Result and Option

Four workloads, each with a `noinline` C twin of the same shape (see
`bench/parity/README.md`). The numbers are the tip's; the M2 numbers they
replace (before F1 and F3) are quoted in the verdict.

m31 against the primary C twin, from `bench/parity/results/2026-12-22-final-044736.txt`; allocations and refcount calls per
operation from `bench/parity/results/2026-12-22-census-counters.txt` (all of the program's calls over the loop's operations, so
setup adds a little). ns/op is the median CPU time over the operations.

| workload | ops | m31 ns/op | C ns/op | m31/C | allocs/op | rc_inc/op | rc_dec/op |
|---|---:|---:|---:|---:|---:|---:|---:|
| resopt_opt_int | 200000000 | 3.86 | 5.91 | 0.65x | 0.00 | 0.00 | 0.00 |
| resopt_res16 | 300000000 | 1.52 | 1.56 | 0.97x | 0.00 | 0.00 | 0.00 |
| resopt_res32 | 200000000 | 1.50 | 2.52 | 0.60x | 0.00 | 0.00 | 0.00 |
| resopt_opt_str | 160000000 | 23.09 | 2.73 | 8.47x | 0.88 | 0.88 | 1.88 |

C layouts and inlining, each `c_variants` line timed as its own twin against the same m31
program in one run (`bench/parity/results/2026-12-22-cvariants-052620.txt`). For resopt_res32 the nested32 -> merged24 change is
the upper bound for F4 (tag merge); flat16 needs narrower ints and is a bound only.

| variant | C ns/op | m31 ns/op (same run) | m31/C | C vs primary |
|---|---:|---:|---:|---:|
| resopt_opt_int.inline0 | 5.83 | 3.83 | 0.66x | +0.0% |
| resopt_opt_int.inline1 | 3.56 | 3.82 | 1.07x | -39.0% |
| resopt_opt_str.inline0 | 2.68 | 22.91 | 8.54x | +0.0% |
| resopt_opt_str.inline1 | 2.11 | 22.44 | 10.61x | -21.1% |
| resopt_res16.inline0 | 1.58 | 1.52 | 0.96x | +0.0% |
| resopt_res16.inline1 | 1.50 | 1.51 | 1.01x | -4.8% |
| resopt_res32.flat16 | 1.83 | 1.50 | 0.82x | -28.0% |
| resopt_res32.merged24 | 1.92 | 1.49 | 0.78x | -24.3% |
| resopt_res32.nested32 | 2.54 | 1.50 | 0.59x | +0.0% |

**Verdict.** A Result or Option with a scalar payload is a value enum. It is
returned in registers when it fits (16 bytes) and through a hidden pointer
when it does not (32 bytes), and it **never allocates**: 0.00 allocations
and 0.00 refcount calls per operation for resopt_opt_int, resopt_res16 and
resopt_res32. On the tip all three are **faster than their C twins**
(0.65x, 0.97x, 0.60x): F1 lets gcc inline `half`/`take`, which the twins
keep out of line on purpose, and F3 removed the probe. The twins that may
inline (`inline1`) bring C to 1.07x and 1.01x of m31: even then the scalar
enum is at parity. Their M2 gap (1.21x, 2.02x, 3.28x: 8.03, 3.68 and 9.85
ns/op against 6.66, 1.82 and 3.00) was all call overhead, not
representation: extern linkage (static-fns +28%, +32%, +67%), the probe
(nostackcheck +31% and +16%) and overflow checks (nooverflow +27% and +24%).

The layout is a real cost only at 32 bytes, and only when the callee stays
out of line. The C twin with m31's nested layout costs 2.54 ns/op on the
tip, the merged 24-byte layout F4 would give 1.92 (-24.3%), the narrowed
16-byte layout 1.83 (-28.0%). With F1, m31's `take` is inlined and costs
1.50 ns/op whatever the layout, which is why F4 measured -1.0% and was not
landed (see "F4, measured and not landed" under Fix order).

`Option<str>` is the expensive case. A reference payload makes the Option a
heap box: 0.88 allocations, 0.88 `rc_inc` and 1.88 `rc_dec` per call (7 of
8 calls return `Some`). That gives 23.09 ns/op against C's 2.73 (8.47x;
M2: 32.20 against 3.17, 10.15x), and no knob wins (F2, inline retain and release, took 5.4%). Closing it
needs reference-payload value enums: a two-word `{tag, pointer}` value, or
a one-word niche `Option<ref>`, with no box
(`docs/decisions/parity-ref-payload-enums.md`). That is the JSON plan's
JF3, and it is an exception here.

## Exceptions

Every workload over 1.10x on the tip is in exactly one of two tables:
**Exceptions** (this section), which nothing approved in this run closes,
and **Remaining gaps** (next), which an approved fix is still expected to
close. `bench/parity/verdicts.sh` checks that each row over 1.10x in the
`final` run has one row here with the same m31/C, an ablation share and a
status that is `permanent` or `pending`. "Share of the gap" is a knob's
(ratio_base - ratio_knob) / (ratio_base - 1) on the tip, from
`report.sh --shares` below.

| workload | m31/C | cause (measured) | share of the gap | status | what would close it | owner / approval | decision doc |
|---|---:|---|---|---|---|---|---|
| resopt_opt_str | 8.47x | boxed `Option<str>`: 0.88 allocs, 0.88 `rc_inc` and 1.88 `rc_dec` per call; 23.09 against 2.73 ns/op | no knob wins (best static-fns -1%); 100% is the box | pending phase 2 (reference-payload enums, with JF3) | reference-payload value enums, `{tag, pointer}` or a niche `Option<ref>` | owner-approved for phase 2 (2026-12-16); JSON plan JF3 | `docs/decisions/parity-ref-payload-enums.md` |
| fib | 3.52x | 597.2M probe calls (20 x `fib(35)`): F3 skips leaves only, and `fib` recurses; the `-` and `+` overflow checks | nostackcheck +82%, nooverflow +24%; static-fns -23% | pending a decision (a cheaper probe for recursive functions is in neither this plan nor phase 2) | a probe that is not a call (an inline compare against a cached limit) or a guard page; the overflow share is L1 (phase 2) | the owner | - |
| trees | 3.38x | 10.5M `rt_alloc`, 21.0M `rc_inc`, 41.9M `rc_dec` and 41.9M probes per run; the allocation and release path and a 2x node (RSS 19.4 against 9.8 MiB). Not a regression: the C twin got 27% faster since M2, the tip was 1.2% faster than v0.15.0 directly before F2, and F2 took another 3.8% off | nostackcheck +9%, nofrozen +4%; 82% unexplained | pending phase 2 (counted arena, 8-byte header, typed free) | the phase 2 arena and object header (plan answers `phase2_arena`, `phase2_header`, `phase2_freeing`) | owner-approved for phase 2 | - |
| stdlib_text | 2.94x | 19.9M allocations and 83.5M `rc_dec` per run (22 allocations a line: pieces, a `substr` per word, the lowered and replaced lines); C splits in place | no knob over +1% now that F2 has landed (it took 6.3%); 95% unexplained (the allocation path) | pending phase 2 (8-byte header, typed free) and a slices decision | a cheaper allocation and release path; `substr` without a copy (slices, perf board "Later") | phase 2 (owner-approved); slices need a decision | - |
| spectral | 2.98x | the checked `+` and `*` in `entry(row, column)` stop gcc vectorizing the inner loop | nooverflow +71%, nofrozen +15%, nostackcheck +15% (layout: 67 probes run) | pending phase 2 (L1, with JF2) | overflow-check elimination from loop range facts | owner-approved for phase 2; JSON plan JF2 | `docs/decisions/parity-bce-overflow.md` |
| bytescan | 2.96x | `str.byte_at` is an out-of-line call into rt.c for every byte, about 3.3M per round | inline-strbyte +42%, nobounds +17%, nofrozen +17%, nooverflow +13% | pending phase 2 (C1) | C1: `rt_str_byte_at` as a static inline in rt.h; the JSON plan's J7 plans the same move | owner-approved for phase 2 (2026-12-16), or J7 | - |
| sha256 | 2.53x | no 32-bit word: a mask after every add and a rotate from two shifts, an or and a mask; bounds and overflow checks | nobounds +22%, nooverflow +17%; the masked-int64 C twin is 1.49x the `uint32_t` twin | pending phase 2 (`rotr32`/`rotl32`, L1, L2) | `rotr32`/`rotl32` int methods (the rot64 twin is 1.11x u32); a `u32` type is not proposed | done in phase 2 (C4): 1.20x | `docs/decisions/parity-rotl32-u32.md` |
| stdlib_math | 2.35x | 240.3M probe calls (sin, cos, tan and their reduction call other functions, so they are not probe leaves); `pow`, `cbrt`, `hypot`, `log`, `exp` are 3x to 5.35x libm per call | nostackcheck +36%; 52% unexplained (the algorithms) | pending a decision (per-function fast paths with their own error analysis, as S1 did for exp and log) | `pow` without `log_wide`, a `cbrt` seed, a cheaper `hypot`; the probe as for fib | the owner; a future run | - |
| dyncall | 1.98x | 202.4M vtable calls, each with an `rc_inc`/`rc_dec` pair on the receiver (inline since F2, which took 28.3%; F3 removed the probes), against C's plain function-pointer call | nooverflow +17%, nobounds +7%; 76% unexplained (the indirect call and the retain around it) | pending a decision (not retaining the receiver across an interface call, or devirtualizing it, is in no plan) | borrowing the receiver for the call instead of retaining it; the overflow share is L1 (phase 2) | the owner | - |
| nbody | 1.66x | 120M `rc_inc`/`rc_dec` (every `bodies[i]` read retains a reference element; inline since F2, which took 35.3%), and `rt_check_mutable` on the field stores | nofrozen +36%, nobounds +9%; inline-rc -28% is layout (the knob now wraps an rc_dec that is already inline); 49% unexplained | pending phase 2 (L3) | frozen-check hoisting (L3); an array of value structs, which is language-level and not proposed | owner-approved for phase 2 (L3) | `docs/decisions/parity-bce-overflow.md` |
| hashmap | 1.16x | every map operation is a call into the runtime TU, and `match (m.get(k))` lowers to `rt_map_has` then `rt_map_get`, two probes per hit | no knob over +1% (nofrozen); 99% unexplained | pending phase 2 (single-probe `get`) | one lookup for `match (m.get(k))` | done in phase 2 (C4), with a table that grows in place: 0.94x | - |
| fannkuch | 1.53x | `rt_check_mutable` on every `Array<int>` store in the flip loop | nofrozen +71%, nobounds +21% | pending phase 2 (L3) | frozen-check hoisting by loop versioning, with the `const` block as a barrier | owner-approved for phase 2 | `docs/decisions/parity-bce-overflow.md` |
| stdlib_format | 1.56x | 22.5M allocations per run (11 a record: every `str` is a heap object; C formats into stack buffers) | inline-strbyte +8%, nooverflow +4%; 88% unexplained (F2 took 1.7%) | pending phase 2 (header, typed free, C1) | a cheaper allocation path; C1 | owner-approved for phase 2 | - |

Share of the gap per knob, for every workload over 1.10x: (ratio_base - ratio_knob) /
(ratio_base - 1), in units of C time, from the same files as the ablation table. 100%
would close the gap on its own; a negative share means the knob made m31 slower. Each
is an upper bound, and the knobs overlap.

| workload | m31/C | nostackcheck | static-fns | inline-rc | inline-strbyte | nooverflow | nobounds | nofrozen | static-link | largest |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| bytescan | 2.96x | -3% | -1% | +2% | +42% | +13% | +17% | +17% | -2% | inline-strbyte +42% |
| dyncall | 1.98x | -4% | -3% | -3% | 0% | +17% | +7% | -6% | -4% | nooverflow +17% |
| fannkuch | 1.53x | -2% | +2% | +2% | -2% | -13% | +21% | +71% | +3% | nofrozen +71% |
| fib | 3.52x | +82% | -23% | +3% | -2% | +24% | +2% | +2% | -1% | nostackcheck +82% |
| hashmap | 1.16x | -1% | -1% | -1% | -2% | -3% | -3% | +1% | -1% | nofrozen +1% |
| nbody | 1.66x | -2% | +4% | -28% | +1% | -7% | +9% | +36% | +1% | nofrozen +36% |
| resopt_opt_str | 8.47x | -11% | -1% | -6% | -1% | -8% | -3% | -1% | -3% | static-fns -1% |
| sha256 | 2.53x | -15% | +1% | -1% | -1% | +17% | +22% | -16% | -1% | nobounds +22% |
| spectral | 2.98x | +15% | +1% | 0% | -1% | +71% | -6% | +15% | +2% | nooverflow +71% |
| stdlib_format | 1.56x | -2% | -2% | -4% | +8% | +4% | -6% | -3% | -2% | inline-strbyte +8% |
| stdlib_math | 2.35x | +36% | -1% | +3% | +1% | +7% | 0% | +1% | 0% | nostackcheck +36% |
| stdlib_text | 2.94x | +1% | -1% | +1% | 0% | 0% | 0% | +1% | +1% | static-link +1% |
| trees | 3.38x | +9% | 0% | 0% | +1% | +3% | +1% | +4% | +1% | nostackcheck +9% |

## Remaining gaps

Workloads over 1.10x on the tip that an approved fix is still expected to
narrow. **None are left.** The two rows that were here at M9, dyncall and
nbody, were F2's. F2 landed (`bb54db1`, see "F2, landed" under Fix order)
and took them from 2.77x to 1.98x and from 2.52x to 1.66x, as the M9
re-measurement predicted (about 1.99x and 1.66x). Both are still over
1.10x, so they are under Exceptions now, with what is left of their gap.

## Regression guard

`./dev parity-check` (`scripts/parity-check.sh`, M8, tightened in M8T)
runs every workload at `-n 5` against `bench/parity/thresholds.txt` and
fails on a wrong output or a ratio over its line. A workload over its
line is rerun once (`run.sh -n 5 <those workloads>`) and counts as
REGRESSED only when it is over its line in both runs; one that clears is
printed as noise. The rerun gives up some sensitivity near a line: a
regression close to fib's noise floor can clear on the rerun. In exchange
it stops the false failures; a slowdown well past the noise repeats. The
rerun only costs time when something is over.

The lines were re-baselined on the F2 tip (m31c `4f385340b7db`) from six
`./dev parity-run -n 5 --all` runs
(`bench/parity/results/2026-12-22-m8t-rebase-{1..6}.txt`; 1-3 at
`f09ce13`, 4-6 at `94c2649`, both clean, same compiler build): each line
is max(median ratio x 1.10, worst ratio x 1.02), rounded up, so a 10%
slowdown against the C twin fails it. dyncall's line went from 3.11 to
2.24 and nbody's from 2.81 to 1.82, so undoing F2 (dyncall back to about
2.77x, nbody to about 2.52x, the M9 numbers) would fail both. Every line
is median x 1.10 (the worst-x-1.02 floor did not bind on these runs).
`thresholds.sh` refuses result files from different m31c builds and warns
on files from a dirty tree.

**Placement flags (feat/json-fast JM, 2026-12-22).** Since the merge into
feat/json-fast, `run.sh` builds both sides with the code-placement flags
of `runtime/arch.sh` (`rt_place_cflags`, `-Wa,-mbranches-within-32B-boundaries`
under gcc), as `build.sh` builds every shipped program since JF2
(docs/perf-board.md, "JF2 measurements"). Without them the merged tip
failed fannkuch (1.644 and 1.650 against 1.63) on layout alone: the same
fannkuch C built from the merged m31c ran 0.88 s unpadded and 0.70 s
padded, against 0.76-0.78 s for perf/c-parity's own C unpadded; the
emitted C differs from the pre-merge branch's only in F1's `static`, and
the merged C with `static` removed ran 0.81 s. The padding speeds up both sides, the C twins too, so the
lines were re-baselined from six padded `run.sh -n 5 --all` runs of
perf/c-parity's tip `8c57bab` (same m31c build `4f385340b7db` as the lines
above; `bench/parity/results/2026-12-22-padded-8c57bab-{1..6}.txt`). Most
lines dropped (fannkuch 1.63 -> 1.39, bytescan 3.36 -> 2.85, dyncall
2.24 -> 1.91, sha256 2.79 -> 2.45); resopt_res32 (0.61 -> 0.75), resopt_opt_int
(0.71 -> 0.79) and fib (4.07 -> 4.55) rose because their C twins gained more
than the m31 side. The merged tip `f7ea06d` passes them (load 1.5-1.8):
fannkuch 1.307, resopt_res16 0.868, resopt_opt_str 9.170, fib 4.315,
bytescan 1.423, sha256 2.122.

Why six runs and the rerun: the first M8T baseline used three runs, which
saw fib at 3.42-3.64 and set its line at 3.80. On the same build fib then
measured 3.56-3.94 in later runs and 4.30 once (spread 18%, NOISY), so the
check false-failed on the unchanged tip about one run in two. Six runs put
fib's median at 3.70 and its line at 4.07; the rerun catches the rest (in
one of the checks below spectral was 3% over in the first pass and under
on the rerun). fib is the noisiest workload on this machine: its m31 side
alone moves from 1.54 s to 2.10 s between runs, so a 10% change in fib is
near its noise floor at `-n 5`.

Measured on the re-baselined tip `84f4439` (2026-12-22, load 1.2-2.1):

- `./dev parity-check`, three runs: PASS, PASS, PASS. Elapsed 3m44s,
  4m29s (spectral 3.483 > 3.37 in the first pass, 3.191 on the
  rerun) and 4m24s. fib 3.785, 3.643, 3.691 against 4.07.
- `./dev parity-check --selftest` (knob `slowcall2`, two extra `noipa`
  calls per function, at least 2 workloads must be REGRESSED in both
  runs): SELFTEST PASS. First pass fib +72%, stdlib_math +29%, sha256
  +4%; on the rerun fib +39% and stdlib_math +29% again, sha256 cleared.
  Elapsed 6m14s.
- `PARITY_ABLATE=slowcall` (one call): FAIL as it should, 4 REGRESSED in
  both runs: fib +29%, resopt_opt_str +5%, resopt_res32 +21% then +4%,
  stdlib_math +2%. Elapsed 6m04s. Only fib clears its line by a wide
  margin with one call, which is why the self-test uses two. The extra
  calls sit next to the stack probe, which F3 removed from leaf
  functions, so only call-heavy workloads move far; the others move by a
  few percent either way, depending on code layout.

Result files: `results/2026-12-22-m8t2-*.txt` (the `-confirm` files are
the reruns). Earlier M8T runs against the three-run lines are in
`results/2026-12-22-m8t-{check,check-slowcall,selftest-slowcall2,selftest-slowcall2-2}.txt`.

A clean check takes about 4 minutes; one with a rerun up to about 6. The
guard is not wired into `gates.sh`; that needs the owner's approval.

## Next

1. **Merge** `perf/c-parity` (the owner's queue: the v0.16.0 merge with
   `feat/json-fast` and the load suite). Nothing on this branch is pushed.
2. **Phase 2** (owner-approved 2026-12-16, queued after the JSON run) covers
   most Exceptions: L1-L3 (spectral, sha256, fannkuch, nbody, part of fib
   and dyncall), reference-payload enums (resopt_opt_str, with JF3),
   `rotr32`/`rotl32` (sha256), single-probe `get` (hashmap), C1 (bytescan,
   stdlib_format),
   and the arena, 8-byte header and typed free (trees, stdlib_text,
   stdlib_format). Re-run `ablate.sh sweep -l final` after each and move
   rows as they close.
3. **Owner decisions this page still asks for**, in no plan yet:
   - a cheaper probe for recursive functions (fib: nostackcheck share 82%;
     stdlib_math 36%);
   - per-function fast paths for `pow`, `cbrt` and `hypot` (3.2x to 5.4x
     libm per call);
   - slices, so `substr` does not copy (stdlib_text);
   - borrowing the receiver of an interface call instead of retaining it
     (dyncall: 76% of its gap no knob explains).
4. **Tools this host lacks**: `perf` (cycle and instruction counts) and
   `glibc-static` (a true `-static` build for L4). Both need a system
   package install, which was not approved.
5. **The benchmark repo's `run.sh`** compiles C and m31 with `-O2` but
   without `-ffp-contract=off`, so its float results can differ from this
   suite's (which matches `build.sh`). Not changed here: this run does not
   commit there.

## Fix order

Ranked by the geometric-mean ablation win over all 13 workloads (an upper
bound per fix), from `report.sh --fixes`. Q3's rule, which the owner
approved: F2, F3 and F4 are kept only if the measured win is >= 10% on >= 2
workloads (F4: >= 10% on resopt_res32), and only if the full `./gates.sh`,
including sanitize.sh, passes. Otherwise the fix is reverted and recorded as
an exception. "Decision" applies that rule to the ablation upper bounds. The
fix itself is re-measured when it lands.

| fix | what | knob | geomean win (13) | best win | workloads >= 10% | approval | decision |
|---|---|---|---:|---|---|---|---|
| F1 | internal linkage for fn_* | static-fns | +13% | +67% resopt_res32 | resopt_res32, resopt_res16, resopt_opt_int, spectral | none (plan: no approval) | GO |
| F2 | inline RC fast path | inline-rc | +4% | +24% dyncall | dyncall, nbody | owner-approved (Q3), design-law change | GO |
| F3 | leaf stack-probe elision | nostackcheck | +22% | +65% fib | fib, sha256, spectral, resopt_opt_int, dyncall, nbody, resopt_res32 | owner-approved (Q3) | GO |
| C1 | inline str.byte_at (rt.h accessor) | inline-strbyte | +3% | +29% bytescan | bytescan | not pre-approved: new runtime change, needs the owner; JSON plan J7 plans the same move | ASK OWNER (below the Q3 bar: >= 10% on >= 2 workloads) |
| L1 | overflow-check elimination (range analysis) | nooverflow | +11% | +39% spectral | spectral, resopt_opt_int, resopt_res16, fib, sha256 | compiler pass, JSON plan JF2; docs only | EXCEPTION (docs/decisions/parity-bce-overflow.md) |
| L2 | bounds-check elimination | nobounds | +2% | +12% sha256 | sha256 | compiler pass, JSON plan JF2; docs only | EXCEPTION (docs/decisions/parity-bce-overflow.md) |
| L3 | frozen-check hoisting | nofrozen | +3% | +23% fannkuch | fannkuch | compiler pass (hoist.rs), future run; docs only | EXCEPTION (docs/decisions/parity-bce-overflow.md) |
| L4 | static linking | static-link | 0% | +3% spectral | none | build-mode; docs only | EXCEPTION (build mode) |
| F4 | Result/Option nested tag merge | C nested32 -> merged24 | n/a | +24% C-side (+7% of m31 time) resopt_res32 | resopt_res32 | owner-approved (Q3) | GO |

Language-level items that have no knob (docs only), with their measured
upper bounds:

| item | upper bound (measured) | workloads | decision |
|---|---|---|---|
| reference-payload value enums (`Option<str>`, `Result<str, E>`) | resopt_opt_str 10.15x; the knobs explain 16%, so up to the other 84% of the gap is the box (0.88 allocs/op) | resopt_opt_str | EXCEPTION, pending JF3 (`docs/decisions/parity-ref-payload-enums.md`) |
| `u32` and `rotl32`/`rotr32` | not isolated by a knob; sized by C twins in `2026-12-15-cvariants-105529.txt`: m31's masked int64 words cost 1.49x the `uint32_t` twin, a native 32-bit rotate alone brings that to 1.11x (`docs/decisions/parity-rotl32-u32.md`) | sha256 | EXCEPTION, pending the `rotr32`/`rotl32` decision |
| narrower ints (`i32` fields) | C flat16 against merged24: 2.18 against 2.28 ns/op (a further -4% after F4's -24%) | resopt_res32 | EXCEPTION, not proposed |
| array of value structs | nbody: inline-rc +11% is the refcount part; the pointer chase is not isolated | nbody | EXCEPTION, not proposed |

**Order to land.** Ranked by geometric-mean win, the order is F3 (+22%), F1
(+13%), L1 (+11%, not ours), F2 (+4%), C1 (+3%), then L3, L2 and L4. F4 is
ranked by its own measure (+24% C-side on resopt_res32). The plan's
dependencies fix the order to land:

1. F1 first: no approval is needed, and F3 edits the same `func.rs`.
2. F2 in parallel with F1: disjoint files (`runtime/rt.h`, `rt.c`,
   `gates.sh`, docs).
3. F3 after F1.
4. F4 last, measured after F1.

Each fix's commit quotes `run.sh -n 11 --all` before and after.

**Q3 conditions, evaluated:**

- **F1.** No approval needed. Upper bound +13% geometric mean, with >= 10%
  on resopt_res32, resopt_res16, resopt_opt_int and spectral. Risk: fib
  -10% and trees -5% with internal linkage (reproduced for fib). Land it only
  if those two do not regress, for example by keeping self-recursive
  functions extern. Recheck after F3.

**F1, landed.** Every `fn_*` is `static` (prototypes carry
`__attribute__((unused))` for the -Wall corpus), except a function that
calls itself directly, which keeps external linkage
(`src/back/emit_c/mod.rs`, `linkage`). C `main` is the only other external
symbol the emitted C defines; a `prim "c"` callee stays an `extern`
declaration. Nothing outside the translation unit names an `fn_*`: the
runtime reaches the program through pointers, and heap watch uses string
literals. emitstat on the 13 workloads: extern functions are `main` in
all, plus `fn_main____fib` (fib) and `fn_main____build`,
`fn_main____check` (trees).

Measured with `bench/parity/ab.sh -n 11 --all` (each side's compiler built
from the same base, runs alternate with the C twin). All-static first
(`results/2026-12-15-ab-f1-{before,after}.txt`): fib m31 +7.1%, over the
5% limit, so recursive functions stay extern. Landed version
(`results/2026-12-15-ab-f1b-{before,after}.txt`), m31/C before -> after:

| workload | before | after | ratio change |
|---|---|---|---|
| resopt_res32 | 3.282x | 1.112x | -66.1% |
| resopt_res16 | 2.025x | 1.366x | -32.5% |
| resopt_opt_int | 1.197x | 0.869x | -27.4% (PARITY) |
| spectral | 6.078x | 5.447x | -10.4% |
| resopt_opt_str | 10.181x | 9.844x | -3.3% |
| trees | 3.102x | 3.063x | -1.3% |
| fib | 3.714x | 3.688x | -0.7% |
| nbody | 9.892x | 9.828x | -0.6% |
| hashmap | 1.187x | 1.192x | +0.4% |
| sha256 | 5.996x | 6.097x | +1.7% |
| dyncall | 3.202x | 3.263x | +1.9% |
| bytescan | 2.996x | 3.056x | +2.0% |
| fannkuch | 1.522x | 1.554x | +2.1% |

No ratio regresses beyond 2.1%. The m31 medians alone drift more between
the two sequential runs (bytescan +7.4%, fannkuch +6.6%, and fib +3.8%
although the `fib` function itself did not change); the C medians drift
with them, which is why the paired ratio is the measure. Load average 1.5 to 2.8 throughout,
spread <= 6.8%, no NOISY row. Recheck the recursion exception after F3.
- **F2. GO**: dyncall +24% and nbody +11% meet ">= 10% on >= 2". The
  geometric mean is small (+4%) because most workloads move no references
  in their loop.

**F2, measured at 274c156 and held (Q3 rule).** The fix: `rc_inc` and the
fast path of `rc_dec` (immortal test, count update) `static inline` in
`rt.h`, the release path (`rc_dec_last`: busy trap, release queue, drop,
`free`) out of line in `rt.c`, and the `gates.sh` rule reworded to "the
free path is out of line". It compiled clean under gcc and clang with no
`-Wfree-nonheap-object`, the reworded gate failed when `-flto` was added or
the release path was made inline, the full `./gates.sh` passed and the
`RT_COUNT_OPS` counts were unchanged (checked on the pre-F1 base, 971dfe5). Measured on 274c156 with
`bench/parity/ab.sh -n 11 --all`
(`results/2026-12-16-ab-f2-tip-{before,after,direct}.txt`; load average
1.5 to 2.1, spread <= 4.8%, no NOISY row). Win = 1 - after/before:

| workload | m31/C before | m31/C after | ratio win | m31 direct win |
|---|---:|---:|---:|---:|
| dyncall | 3.247x | 2.477x | +23.7% | +24.7% |
| nbody | 9.792x | 8.894x | +9.2% | +9.1% |
| fannkuch | 1.561x | 1.482x | +5.1% | +4.8% |
| trees | 3.013x | 2.903x | +3.7% | +5.2% |
| hashmap | 1.200x | 1.189x | +0.9% | +0.6% |
| other 8 | | | -2.9% to +2.8% | -3.9% to +1.8% |

Only dyncall cleared 10%. nbody sat just under it, both there and in four
earlier runs on the pre-F1 base (+9.7% to +17.8%, median about +10%), so
">= 10% on >= 2 workloads" was not met, and trees and hashmap did not move
beyond the noise band. F2 was therefore **held**, with the patch kept as
`bench/parity/patches/f2-inline-rc.patch` to re-measure after F3: with the
probe gone, the refcount share of nbody's and dyncall's time grows.

**F2, landed** (`bb54db1`, the unchanged patch). Re-measured at M9 on the
tip after F3 and S1 (`results/2026-12-22-ab-m9-f2-after-f3-{before,after,direct}.txt`,
`ab.sh -n 11 --all` from a clean clone at `e1179c4`; load average 0.95 to
2.2, spread <= 5.3%, every output OK):

| workload | m31/C before | m31/C after | ratio win | m31 direct win |
|---|---:|---:|---:|---:|
| dyncall | 2.776x | 1.991x | +28.3% | +28.3% |
| nbody | 2.568x | 1.661x | +35.3% | +34.4% |
| stdlib_text | 3.148x | 2.950x | +6.3% | +6.3% |
| resopt_opt_str | | | | +5.4% |
| trees | 3.494x | 3.359x | +3.9% | +3.8% |
| fannkuch | 1.497x | 1.543x | -3.1% | -2.2% |
| other 10 | | | | -0.7% to +1.7% |

Two workloads over 10%, so it met the Q3 rule. Before the commit, on the
F2 tree: the full `./gates.sh` passed with sanitize.sh (61 minutes, load
0.6 to 1.8); the reworded gate failed on temporary copies when `-flto` was
added to scripts/run.sh, when `rc_dec_last` got an inline body in rt.h,
and when the inline `rc_dec` called `free()` itself (gcc -O2
`-Wfree-nonheap-object` on the gate's probe TU); the `RT_COUNT_OPS` counts
on trees were identical to the pre-change ones, and after the commit on
all 16 workloads (`2026-12-22-census-counters.txt`); bench/valenum/run.sh
still reports its allocation counts. The final sweep above is from
`bb54db1`: dyncall 1.98x and nbody 1.66x, as predicted, and both moved
from Remaining gaps to Exceptions. The design law is now "the free path is
out of line" (docs/ir-v0.md §7.1, README.md, gates.sh).

**F2 after the merge into feat/json-fast (JM, 2026-12-22).** feat/json-fast's
JF1 had inlined the same fast path with a different test: unlikely immortal
tests, decrement in place, call rt.c when the count reaches zero
(`rc_release_last`). F2's test reads the word once and calls `rc_dec_last` at a
count of one. The merge kept F2's test first. That made the JSON traverse walk
3-10% slower than before the merge, so `rc_dec` is JF1's again in release
builds. `-DRC_DEBUG` builds keep F2's test, because its `rc_dec_last` asserts
that no decrement goes below zero. Against F2's test, on all 16 workloads
(`results/2026-12-22-ab-jm-rc-jf1-*.txt`), fib moved +12.7% in ratio and
+12.2% direct. The other 15 moved -6.9% to +5.8% in ratio and -6.0% to +4.0%
direct, with mixed signs. An A/B of the same code in another rt.c layout had
dyncall at -3.3% and fannkuch at +1.1%. fib does no refcounting, and its machine
code is the same instructions at a different address, so that change is code
placement; aligning `rt_stack_check` alone reverses its sign. The numbers are
in bench/json/results/jm.md.
- **F3. GO**: 7 workloads >= 10%. The largest single win in the table: fib
  +65%, sha256 +54%, spectral +37%, resopt_opt_int +31%. The plan's leaf
  elision removes only part of the probe calls. nostackcheck removes every
  one, so the real F3 win is lower.
- **F4. GO on the bound**: the C-side nested32 -> merged24 delta is -23.8%
  on resopt_res32 (>= 10%). In m31 time it is about 7%, and F1's inlining of
  `take` may remove the layout from the hot path entirely. F4 keeps its
  place, but whether it is kept is decided by measuring after F1. If
  resopt_res32 does not gain >= 10%, F4 is reverted and recorded as an
  exception with that number.

**F3, landed** (`64d4a80`, fixed by `d81877b`). `src/middle/probe.rs`
marks a function a *probe leaf* when it calls no m31 function (no call, no
interface call, no spawn), cannot park, and has at most 512 bytes of C
locals; `emit_func` skips `rt_stack_check` there. The scheduler sets the
stack limit 32 KiB (`RT_STACK_GUARD`) above the stack base, so a passing
probe promises room for a leaf and the runtime helpers below it (the
usable green-thread stack is `LANG_STACK_SIZE` minus 32 KiB, in the
CHANGELOG). `d81877b` keeps the probe in every runtime callback target
(vtable entries, lambdas, destructors, TypeInfo cmp/hash/eq, spawn
targets) unless it reaches no runtime code at all, so every call cycle,
direct or through the runtime, holds a probed frame; corpus traps
981-986 pin it. Measured with `bench/parity/ab.sh -n 11 --all`
(`results/2026-12-16-ab-f3b-{before,after}.txt`): sha256 -54.5%,
resopt_res32 -50.2%, resopt_res16 -33.5%, resopt_opt_int -26.8%, spectral
-18.4%, dyncall -15.2% (the m31/C ratio), nothing worse than trees +1.2%.
fib is unchanged (-0.6%): it is recursive, so not a leaf. Full `./gates.sh`
exited 0 on `64d4a80`, and again on the tip at M9.

**C5 of phase 2 replaced it.** No call is left: a function whose whole call
tree is known and fits the guard zone does not check, `fib(n)` checks once for
all its levels, and the rest compares in place
(`docs/concurrency-decision.md`, "Who checks, and how"). Recursive functions
are static like all others. Measured with `bench/parity/run.sh -n 5`
(`results/2027-01-01-c5-{before,after}.txt`), m31/C before -> after: fib 3.574
-> 1.045, stdlib_math 2.256 -> 1.754. What is said of probe calls elsewhere in
this document, of fib and stdlib_math above all, is from before C5.

**F4, measured and not landed (Q3 rule).** The fix: a value enum whose
variant carries one value enum with a union stores one tag word for both
levels. The merged variant `k` of an `n`-variant enum stores `n + inner_tag`,
its union arm is the inner enum's union (every value enum's union is named
`T{i}u`), `EnumTag` emits `tag >= n ? k : tag` and `EnumPayload` rebuilds
the inner value as `{tag - n, u.v{k}}`. The merge happens only when it makes
the enum smaller, so the 16-byte `Result<int, E>` of resopt_res16 is left
alone. The IR is unchanged. The change touches only `src/back/emit_c/types.rs`
and `inst.rs`. With it, the emitted C for resopt_res32 passes
`_Static_assert(sizeof(Result) <= 24)` (24 bytes, down from 32) and prints
`expected.txt`. The full `./gates.sh`, including sanitize.sh and both
corpora, passed with "all gates passed" (load 1.7 at start, 2.3 at end).
The new cases `corpus/core/1520-nested-tag-merge-result` and
`1521-nested-tag-merge-layers` cover construction and nested match, `?`,
`is_ok`, `Option.or`, a struct field, a boxed enum around a merged one,
`clone`, a three-level `Option<Result<int, Error>>`, a merged first
variant, float and bool payloads, and an enum that does not merge.

Measured on 78be17f (F1 and F3 landed) with
`bench/parity/ab.sh -p bench/parity/patches/f4-tag-merge.patch -b 78be17f
-n 11 --all` (`results/2026-12-17-ab-f4-{before,after}.txt`; load average
1.6 to 3.8, every output OK, one NOISY row, bytescan):

| workload | m31 before (s) | m31 after (s) | m31 delta | m31/C before | m31/C after | ratio delta |
|---|---:|---:|---:|---:|---:|---:|
| resopt_res32 | 0.3356 | 0.3323 | -1.0% | 0.552x | 0.557x | +0.9% |
| resopt_res16 | 0.5175 | 0.5127 | -0.9% | 0.918x | 0.889x | -3.2% |
| resopt_opt_int | 0.8532 | 0.8496 | -0.4% | 0.632x | 0.635x | +0.5% |
| other 10 | | | -2.1% to +2.2% | | | -3.2% to +2.8% |

resopt_res32 gains 1.0%, well under Q3's 10%, so F4 is **not landed**. The
source change is reverted, and the patch is kept as
`bench/parity/patches/f4-tag-merge.patch` (it applies to 78be17f). The two
corpus cases stay: they pass on the shipping nested layout too, and they
guard any later layout change.

The reason is F1, as predicted above. With `take` static, gcc inlines it
into the loop (the emitted assembly for resopt_res32 has no call to
`take`), and scalar replacement keeps the tag and payload in registers.
The Result never reaches memory, so its size does not matter. m31 is
already at 0.55x of the C twin, whose `take` is `noinline` to keep the
layout in memory. The 24% C-side delta shows only for a callee that stays
out of line. No workload measures that case, and none crosses the 10% bar
with F1 in place.

**F4 exception** (no scoreboard row, because resopt_res32 is at parity):
the nested 32-byte layout stays. It costs 24% only when a function that
returns `Result<int, E>` with a two-word `E` stays out of line (C twins:
2.99 against 2.28 ns/op). In this suite that is 0% (resopt_res32 -1.0%).
Re-measure with the patch above if a real program shows such a hot,
non-inlined callee, for example `apps/git` zlib (`bench/value-enums.md`
§4).
- **S1, landed** (owner-approved, `math_builtins` and `math_fast_paths`).
  Four changes to `math`, none to the language:
  1. **Built-ins.** `sqrt`, `trunc`, `floor`, `ceil`, `round`, `fabs`,
     `copysign` and the new `fma` are exactly rounded IEEE operations. The
     lowerer replaces each of those function bodies with one call to a
     `static inline` helper in `runtime/rt.h`
     (`src/middle/lower/mathbuiltin.rs`). The helper is the instruction:
     `_mm_sqrt_sd` (sqrtsd), `roundsd` with SSE4.1 or an exact cvttsd2si
     round trip without it, `fsqrt`/`frintz`/`frintm`/`frintp`/`frinta`/
     `fmadd` on aarch64, `__builtin_fabs`/`__builtin_copysign` everywhere.
     It is never `__builtin_sqrt` or `__builtin_floor` as such, because
     gcc and clang turn those into calls to libm's `sqrt`, `floor`,
     `round` and `fma` (clang at -O0 and -O2, gcc for `round` and `fma`),
     and no m31 build links `-lm`. `fma` without the FMA extension is a
     runtime CPU check, then `vfmadd` or an exact 128-bit software fma in
     `rt.c`. The m31 bodies stay as the specification: with
     `M31C_MATH_SPEC=1` the compiler keeps them, and
     `tests/math/test_ulp.sh` requires both builds to print the same bits
     on all 106,473 cases (`fma` included: the m31 `fma` is exact integer
     arithmetic on 26-bit limbs).
  2. **Same bits, less work.** `exponent_of` and `scale2` read and build
     the exponent field instead of halving in a loop (up to 1,074 steps
     for a subnormal), `log`'s series uses the 11 reciprocals as
     constants (the same doubles `1.0 / float(n)` gave), and `float(n)`
     and `int(x)` are inline in rt.h. Every function's answer on the
     102,173 pre-S1 sweep cases is bit for bit the 0.15.0 answer.
  3. **No allocation in trig, log and pow.** `Reduced` (sin, cos, tan) and
     `Wide` (log, pow, log1p, log2, log10) were structs, one heap object
     per call. They are value enums now, returned in registers.
     `RT_COUNT_OPS` on 1M calls each of sin, cos, tan and 1M each of log
     and pow: `__rt_alloc` 4,999,625 before, 25 after (the program's own
     setup).
  4. **exp and log fast paths** (`exp_table`, `log_table`). Each is a
     128-entry table and a short series, with the large terms in
     double-double and one rounding at the end: error analysis in the
     code comments, under 0.52 ulp against the header's 1 ulp.
     `exp_wide`'s old double-double method stays for answers near
     overflow and underflow (outside -708 < x < 709). Its series, used
     there and in `expm1`, is a polynomial now instead of 17 divisions in
     a row. `pow` keeps `log_wide`, the 2^-60 double-double logarithm it
     needs, and gets the fast `exp`. The tables are generated and checked
     by `tests/math/tables.py` (mpmath, 300 bits), which `test_ulp.sh`
     runs. `bounds.txt` is unchanged except for the new `fma 0`.

  **S1 per call**, ns, minimum of 5 alternating pinned runs of
  `bench/parity/mathcall/` (m31) against its libm twin `main.c`, 2M calls
  per function over the stdlib-math argument ranges, checksums equal
  (`results/2026-12-17-mathcall-{before,after}.txt`; load average 1.5 to
  1.9). "Built-ins" is after change 1 and 2, "exp poly" after the series
  change, "after" is the tip with the exp and log tables:

  | function | before | built-ins | exp poly | after | C (libm) | after / C |
  |---|---:|---:|---:|---:|---:|---:|
  | sqrt | 47.24 | 1.95 | 2.25 | 2.25 | 1.96 | 1.15x |
  | floor | 15.97 | 3.55 | 3.58 | 3.65 | 2.63 | 1.39x |
  | round | 16.35 | 4.45 | 4.51 | 3.95 | 3.78 | 1.04x |
  | exp | 166.53 | 101.12 | 42.51 | 24.55 | 8.13 | 3.02x |
  | log | 109.82 | 44.13 | 41.77 | 31.64 | 9.44 | 3.35x |
  | pow | 360.19 | 223.68 | 135.87 | 124.27 | 23.21 | 5.35x |
  | sin | 58.67 | 24.35 | 24.59 | 26.48 | 11.81 | 2.24x |
  | cos | 72.61 | 30.31 | 30.04 | 30.05 | 13.93 | 2.16x |
  | tan | 70.55 | 37.31 | 36.54 | 36.70 | 14.35 | 2.56x |
  | hypot | 114.89 | 52.16 | 48.49 | 49.79 | 11.81 | 4.22x |
  | atan2 | 37.27 | 32.24 | 31.92 | 32.05 | 28.35 | 1.13x |
  | cbrt | 85.50 | 82.01 | 81.81 | 81.45 | 25.11 | 3.24x |

  The C compiler inlines the built-ins: the m31 binary has `sqrtsd` and no
  call to libm (`objdump -d`; before S1 it had no `sqrtsd`). What is left:
  `pow` is `log_wide` (the 2^-60 double-double log it needs) plus
  `pow_whole`'s double-double squaring; `cbrt` is six Newton steps with
  two divisions each; `hypot` is three Veltkamp products; sin, cos and tan
  keep their stack probe and the out-of-line reduction. None of those is
  in S1's scope; each would need its own fast path with its own error
  analysis.

  **Accuracy.** `test_ulp.sh` passes with `bounds.txt` unchanged (plus
  `fma 0`), gcc and clang agree, and the built-ins equal the m31 bodies.
  Max ulp is unchanged for every function; `log`'s max on the sweep went
  from 1 to 0. A separate sample of 600,000 `exp`, 600,000 `log` and
  300,000 `pow` arguments against mpmath: `exp` 596 not correctly rounded
  (767 before), max 1 ulp; `log` 135, max 1 ulp; `pow` max 2 ulp, as
  before.

  **Verified** (2026-12-21, on d09d8c4 plus the corpus case below):
  `test_ulp.sh` exits 0 (106,473 cases, gcc = clang = `M31C_MATH_SPEC=1`
  bit for bit, every function within `bounds.txt`, whose only change is
  the added `fma 0`). `corpus/modules/stdlib-math-builtins` (new) checks
  all eight helpers bit for bit against glibc at signed zeros, halves,
  0.49999999999999994, 2^52 +- 0.5, 2^63, subnormals, infinities and NaN,
  and fma's single-rounding, overflow, subnormal and invalid cases;
  run.sh builds it with gcc and clang at -O0 and -O2, and the same answers
  come from an `-msse4.1 -mfma` build (roundsd, vfmadd) and from the m31
  bodies. `rt_fma_soft` equals glibc `fma` on 3,000,000 random, cancelling
  and subnormal triples. The default build has `sqrtsd` and no libm call
  for a loop over `math.sqrt` (gcc and clang, `objdump -d`).
  `bench/parity/counters.sh` on 1M calls each of sin, cos and tan:
  `__rt_alloc` 11, 11 and 14 in all (a loop without the call: 14), so 0
  per call. Full `gates.sh` (corpus, raw syscalls, ASan+UBSan) exits 0.

  **Workloads.** `bench/parity/run.sh -n 11 stdlib_math nbody`, before
  (the pre-S1 compiler and runtime) and after
  (`results/2026-12-17-s1-{before,after}.txt`; load average 1.7 to 3.0,
  spread <= 5%, outputs OK). `stdlib_math` is the benchmark repo's
  stdlib-math workload (7.98x there), added to the parity suite:

  | workload | m31 before (s) | m31 after (s) | C (s) | m31/C before | m31/C after |
  |---|---:|---:|---:|---:|---:|
  | stdlib_math | 6.372 | 2.491 | 1.067 / 1.078 | 5.97x | 2.31x |
  | nbody | 4.162 | 1.178 | 0.441 / 0.445 | 9.44x | 2.65x |

  nbody's remaining gap is the probe and refcount work above (F2, an array
  of references), no longer `sqrt`. stdlib_math's is `pow`, `cbrt`,
  `hypot` and the trig reductions (per-call table). M9 moves both rows.
- **S2, landed** (owner-approved, `stdlib_fast_paths`). Pure m31, in
  `lib/` only: same API, same output. Two workloads join the parity suite
  for it, `stdlib_text` and `stdlib_format`, the benchmark repo's
  stdlib-text (8.13x there) and stdlib-format (2.96x) with the comments and
  short names changed for the lint (`bench/parity/README.md`). The changes:
  1. **`unicode.lower`, `upper` and `fold` on ASCII** (`ascii_case`). ASCII
     maps to ASCII in all three tables and no special or contextual rule
     has an ASCII key, so ASCII text is mapped in one pass over a `bytes`
     copy, branch-free per byte (two adds and a mask pick out the letters),
     checked every 16 bytes for a byte of 128 or more, and turned into text
     once. An ASCII code point inside other text skips both binary
     searches. Before, every line went through `chars()`, two binary
     searches a code point and `from_chars`. Branch-free matters: the
     runtime's own `s.to_lower()` branches on each letter and mispredicts on
     mixed case (435 ns against 326 ns for this loop on an 84-byte line).
  2. **`text.split_whitespace`** scans a `bytes` copy with inline loads
     instead of one `byte_at` runtime call a byte. Each word is still one
     `substr`.
  3. **`x.to_fixed(places)`** (`fixed_small` in `lib/__floatfmt.m31`): when
     `significand * 5^places * 2^shift` fits in an `int` (places <= 27, the
     product and the shifted value below 2^63), it is one multiply and one
     shift, rounded half to even on the dropped bits exactly as
     `shift_right_even` does, then `to_str`. Everything else takes the
     unchanged big-integer path. A result without a sign is no longer
     copied by `"" + digits`.
  4. **`text.group_digits`** builds the result in one `bytes` of the final
     size and turns it into text once, instead of a `substr` per group, a
     `join` and two concatenations.
  5. **`io.Writer.put`** appends text of up to 16 bytes, when `accept`
     would only append it, a byte at a time into the buffer, which costs
     less than the `to_bytes` copy (an allocation and a free). A closed or
     failed Writer, text that needs a flush and text of `capacity` bytes or
     more still go through `accept`.
  6. **`int.to_str`**: not changed. It is the runtime's `snprintf("%" PRId64)`,
     which is what the C twin calls too (1.13x per call, the difference is
     the string object); a faster digit loop would be a runtime change,
     outside S2's pure-m31 scope.

  **Same output.** `corpus/modules/stdlib-unicode-ascii` (new) checks
  `upper`, `lower` and `fold` against CPython on all 128 ASCII code points
  alone, the same inside non-ASCII text (the per-code-point shortcut), the
  bytes either side of 128, and final sigmas next to ASCII letters and
  punctuation. `tests/text/fixed_oracle.py` adds 5,040 cases on both sides
  of every `fixed_small` limit (shift around 0 and 63, the dropped bit
  count around 62 to 64, significands at the extremes and at
  `largest / 5^places`, subnormals) at places 0 to 27 to its 360,000-case
  sweep against CPython's `format`. `tests/oracles/run_all.sh`,
  `tests/docs/check_docstrings.sh`, the corpus (the stdlib-text,
  stdlib-text-group, stdlib-unicode, stdlib-io-writer and stdlib-e2e cases
  included) and full `gates.sh` pass. The workloads print `expected.txt`
  before and after.

  **Per call**, ns, minimum of 5 alternating pinned runs of
  `bench/parity/textcall/` against its C twin `main.c` (same inputs, the
  workloads' own, and the same checksums; every C function answers a fresh
  heap string, as m31's do), `bench/parity/callbench.sh -n 5`
  (`results/2026-12-21-textcall-s2.txt`; load average 2.5 to 2.0):

  | function | before | after | C | after / before | after / C |
  |---|---:|---:|---:|---:|---:|
  | unicode.lower (ASCII line) | 5684.41 | 364.91 | 242.63 (tolower) | 0.06x | 1.50x |
  | unicode.upper (ASCII line) | 6338.13 | 362.92 | 217.64 (toupper) | 0.06x | 1.67x |
  | unicode.lower (non-ASCII line) | 5972.23 | 3302.67 | - | 0.55x | - |
  | unicode.upper (non-ASCII line) | 6694.29 | 3316.88 | - | 0.50x | - |
  | text.split_whitespace | 1311.07 | 1272.24 | 713.17 (strtok_r + strdup) | 0.97x | 1.78x |
  | to_fixed(3) | 669.73 | 341.48 | 393.86 (snprintf) | 0.51x | 0.87x |
  | text.group_digits | 294.05 | 219.74 | 108.94 | 0.75x | 2.02x |
  | int.to_str | 112.64 | 110.94 | 98.14 (snprintf) | 0.98x | 1.13x |
  | io.Writer.put (1 to 11 bytes) | 75.58 | 51.18 | 25.69 (fputs) | 0.68x | 1.99x |

  **Workloads.** `bench/parity/run.sh -n 11 stdlib_text stdlib_format`,
  before (`M31C` = the compiler at eace0ef, the stdlib is embedded in it)
  and after (`results/2026-12-21-s2-{before,after}.txt`; load average 2.3
  to 3.6, spread <= 5.3%, outputs OK):

  | workload | m31 before (s) | m31 after (s) | C (s) | m31/C before | m31/C after |
  |---|---:|---:|---:|---:|---:|
  | stdlib_text | 7.5253 | 3.6049 | 1.1855 / 1.1701 | 6.35x | 3.08x |
  | stdlib_format | 3.1162 | 1.8009 | 1.1476 / 1.1314 | 2.72x | 1.59x |

  **What is left** is not in the library code. `bench/parity/counters.sh`
  on the tip: stdlib_text makes 19.9M allocations (22 a line: the line's
  pieces and `join`, a `substr` per word, the lowered and replaced lines,
  `replace`'s `split` and `join`) and 83.5M `rc_dec`; the C twin splits in
  place and mallocs once a line. stdlib_format makes 22.5M allocations (11
  a record: every `str` is a heap object; C formats into stack buffers).
  `split_whitespace` is at the floor of what m31 can say: the scan alone is
  312 ns a line (an overflow-checked `+ 1` and a bounds-checked load a
  byte, L1 and L2), and the twelve `substr` plus `push` are the rest (an
  out-of-line `rt_list_push` that grows the list from 4 to 16). `put`
  still pays two runtime calls a byte; a `bytes` method that appends a
  `str` without the copy would close it, and is an API change (docs only
  in this run). M9 records both rows in the tables above.
- **C1** (new, from this checkpoint): make `rt_str_byte_at` a static inline
  in rt.h, like `rt_bytes_get`. It wins +29% on bytescan and nothing
  elsewhere, which is below Q3's ">= 2 workloads" bar, and it is not
  pre-approved. **Owner decision.** It is listed as an exception until
  approved.
- **L1-L3** are compiler passes and **L4** is a build mode. None is
  implemented in this run (`docs/decisions/parity-bce-overflow.md`). L1 and
  L2 are the JSON plan's JF2; L3 is a future run (or JF2). L4 (static link)
  wins nothing measurable in the non-PIE fallback (0%).

**JSON ownership split** (Q2 default, recorded): this run owns F1 (static
linkage), F2 (RC fast path), F3 (stack probe), F4 (Result tag merge), S1
(math built-ins) and S2 (stdlib fast paths). The JSON run (`feat/json-fast`)
keeps J7, JF2 (BCE, constant hoisting, field scalar replacement, so L1 and
L2 here) and JF3 (reference-payload value enums), and rebases onto this
branch.

## Ablation knobs

`bench/parity/ablate.sh --list`. All of them are measurement only, applied
to a tmp copy of the emitted C through `bench/parity/ablate/abl.h`, which is
included right after `rt.h`. None of them is in the runtime or the
compiler: `git diff 01c89d8 -- runtime/ src/` shows the M1c counters and
the landed fixes (F1, F3, S1) only.

| knob | removes | stands for |
|---|---|---|
| nostackcheck | the stack check in every function that has one | F3, C5 |
| static-fns | external linkage of every `fn_*` | F1 |
| inline-rc | the out-of-line `rc_inc`/`rc_dec` fast path (zero still calls rt.c) | F2 |
| inline-strbyte | the out-of-line `str.byte_at` (same bounds check, inline) | C1 |
| nooverflow | `+ - *` traps (wrap instead); the `INT64_MIN / -1` test | L1 |
| nobounds | the index test in the inline array, list and bytes accessors | L2 |
| nofrozen | `rt_check_mutable` on field and element stores | L3 |
| static-link | `-static`; without glibc-static, a non-PIE build | L4 |
| slowcall | adds one `noipa` call per function: a known slowdown (-13% geometric mean) for the M8 regression guard's self-test | - |
| slowcall2 | adds two `noipa` calls per function: the known slowdown `parity-check.sh --selftest` uses (fib +72%, stdlib_math +29% over their M8T lines) | - |
