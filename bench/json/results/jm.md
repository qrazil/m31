# JM: the refcount fast path after merging perf/c-parity

perf/c-parity's F2 and feat/json-fast's JF1 both inlined `rc_inc` and
`rc_dec` in runtime/rt.h, with different shapes. The merge (f7ea06d) first
kept F2's:

    F2   rc = o->rc; if (rc == IMMORTAL) ...; if ((rc & RC_COUNT) > 1) { o->rc = rc - 1; return; } rc_dec_last(o);
    JF1  if (unlikely(o->rc == IMMORTAL)) ...; if (unlikely((--o->rc & RC_COUNT) == 0)) rc_release_last(o);

With F2's shape the JSON `traverse` op (bench.m31 `walk`: list push and
pop, a match that binds each payload, `keys()` and `values()`) was 4-10%
slower than before the merge (f06a0ab). The JM report left `traverse` out
of its table; the verifier found it. The tip now uses JF1's shape in release
builds. Under `-DRC_DEBUG` `rc_dec` keeps F2's test and calls `rc_dec_last`,
which asserts that no decrement goes below zero (scripts/run.sh, oracle
layer 4).

## Method

Each variant root is a detached worktree with its own `target/release/m31c`
and `runtime/`. Only the runtime differs between the variants, so they share
one m31c build of 4fe296e (the emitted C of bench.m31 is byte-identical to
the main tree's build). Each series runs the variants one after another,
three rounds:

    ./dev json-bench --libs m31 --files twitter,canada,citm_catalog,catalog --m31-root ROOT --m31-rev V --out b-V<i>.json

The defaults are 7 reps on core 2, with the idle gate on. A cell is the mean
over the three rounds of the per-run median MB/s. Ratios are against `pre`,
f06a0ab, the last feat/json-fast commit before the merge. Higher is better.

| variant | runtime |
|---|---|
| pre | f06a0ab (JF1's shape, before the merge) |
| tip | 4fe296e (F2's shape, as merged) |
| E | tip with JF1's two `__builtin_expect` immortal hints only |
| J | tip with JF1's whole shape (`rc_release_last` split out of `rc_dec_last`) |
| D | J without the immortal hints |
| trap | J's shape, with the RC_DEBUG check as a separate cold `rc_underflow_trap` |
| final | the committed runtime: J's code, with the RC_DEBUG path through `rc_dec_last` |

## Results, traverse (ratio to pre)

| series (load1) | variant | twitter | citm_catalog | catalog | canada |
|---|---|---:|---:|---:|---:|
| 1 (1.17-2.64) | tip | 0.961 | 0.919 | 0.964 | 1.041 |
| 1 | E | 0.902 | 0.932 | 0.939 | 1.075 |
| 1 | J | 0.958 | 0.969 | 0.980 | 1.050 |
| 2 (0.88-2.36) | tip | 0.963 | 0.901 | 0.965 | 1.055 |
| 2 | J | 0.979 | 0.973 | 0.989 | 1.056 |
| 2 | D | 0.981 | 0.955 | 0.987 | 1.046 |
| 4 (1.20-1.87) | J | 0.995 | 1.002 | 0.997 | 1.058 |
| 4 | trap | 0.968 | 0.966 | 0.983 | 1.055 |
| 5 (1.12-2.43) | final | 0.994 | 0.993 | 1.003 | 1.072 |

The final runtime against pre, every op (series 5):

| file | utf8 | parse_str | parse | traverse | parse_traverse | stringify |
|---|---:|---:|---:|---:|---:|---:|
| twitter | 1.002 | 1.040 | 1.040 | 0.994 | 1.036 | 1.017 |
| canada | 0.993 | 1.429 | 1.411 | 1.072 | 1.382 | 1.240 |
| citm_catalog | 0.995 | 1.094 | 1.085 | 0.993 | 1.074 | 1.018 |
| catalog | 1.001 | 1.056 | 1.050 | 1.003 | 1.045 | 1.012 |

The per-round traverse medians of pre and final overlap. twitter: pre
1269/1272/1294, final 1264/1252/1298 MB/s. citm_catalog: pre 680/655/655,
final 655/660/661. The remaining differences of -0.7% to +0.3% are within
the round-to-round spread. All runs printed the same checksums.

## What the variants show

- F2's shape was the cause. JF1's shape (J) recovers 3-7 points of
  traverse on citm_catalog and 1-3 on catalog and twitter.
- The hints alone (E) are worse than either shape. The hints only help
  together with the decrement-then-test form.
- Code placement in rt.c matters by about 3% here. `trap` runs J's code with
  one cold function moved to `.text.unlikely`, and it lost 1-4% on traverse
  against J in the same series. So the committed runtime keeps J's layout
  exactly: `rc_dec_last` stays in `.text` ahead of `rc_release_last`.
- A micro A/B of the traverse op alone confirms it is the runtime, not F1's
  `static` or F3's probe leaf. It ran 8 interleaved rounds on core 2 at
  load 1.7-2.7, with J's runtime, the tip's emitted C, and the same C with
  `walk` made non-static and its `rt_stack_check` put back. The second build
  was not faster: twitter 498 us against 483 us, catalog 96 us against
  94 us.

## Parity workloads

    ./dev parity-ab -p rc-jf1.patch -b 4fe296e -l jm-rc-jf1 -n 5 --all

`bench/parity/results/2026-12-22-ab-jm-rc-jf1-{before,after,direct}.txt` has
the full output. Before is F2's shape at 4fe296e, after is the committed
runtime. The run went from 17:41 to 17:54 at load 1.4-2.2. rdelta is the
change in the m31/C ratio; direct is the ABBA timing of the two m31
binaries against each other. Positive means slower.

| workload | rdelta% | direct% |
|---|---:|---:|
| fib | +12.7 | +12.2 |
| fannkuch | +5.8 | +2.2 |
| dyncall | +3.9 | +4.0 |
| resopt_res32 | +4.5 | +3.5 |
| stdlib_text | +2.8 | -2.6 |
| resopt_opt_str | +3.4 | -6.0 |
| stdlib_math | -5.2 | +2.0 |
| resopt_opt_int | -6.9 | +0.3 |
| other 8 | -2.5 to +1.6 | -1.5 to +2.5 |

fib is code placement, not the refcount: it does no refcounting at all.
Both sides compile the same `out.c`, and the machine code of `fib` is the
same instructions at different addresses (`fn_main____fib` at 0x4049e0
before, 0x404980 after; `rt_stack_check` at 0x40dd10, 0x40dc30). Only
`main` and the runtime, which inline `rc_dec`, changed size. The sign
flips with placement. In 15 interleaved runs of `fib 5` on core 2 (load
0.9-1.0), the plain builds took 340 ms before and 391 ms after (minimum).
With only `rt_stack_check` aligned to 64 bytes, they took 375 ms before
and 365 ms after. An earlier A/B of the `trap` layout had fib at -13.3%
rdelta and +10.9% direct in the same run (its result files were replaced
by this one). The guard for program-wide speed is `./dev parity-check`
against bench/parity/thresholds.txt; see the JM commit message for its
run on the committed tip.
