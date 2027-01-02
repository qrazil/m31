# Tools

Repeatable jobs in this tree. Use these before writing anything new; a step
you run twice belongs here.

## ./dev

`./dev help` lists the verbs. Every heavy verb runs under `flock` on
`$M31_BUILD_LOCK` (default `target/.build.lock`), the host-wide `heavy`
runner with a memory cap (2G for builds, gates and benchmarks, 1G for
tests), and `TMPDIR=$DEV_TMPDIR` (default `target/tmp`, on disk, ignored
by git). Set `M31_BUILD_LOCK` to a shared lock when other trees build the
same outputs.

| verb | runs | notes |
|---|---|---|
| `build` | `cargo build && cargo build --release` | m31c, debug and release |
| `test` | `cargo test` | `RUST_TEST_THREADS=1`, heavy 1G |
| `gates` | `gates.sh` | grep the log for `FAILED`; XFAIL lines are expected failures |
| `gates-quick` | `gates.sh --quick` | compiler-only gates, no corpus |
| `corpus` | `bench/load/run.sh` | what `./dev load` runs, without the lock and heavy wrapper |
| `bench/load/load.m31` | `load gen` (the generator) and `load run` (orchestrator and table) |
| `scripts/run.sh` | gcc/clang x -O0/-O2, twins, refcount invariant |
| `json-suite` | `tests/json/suite.sh` | `--simd=scalar`, `--doc`, `--pin` |
| `json-diff` | `tests/json/diff.py` | `--build OUT ... [--simd=scalar]`, `--old/--new [--sorted] [--doc]`, `--oracle python` |
| `json-bench` | `bench/json/run.py --scratch $M31_JSON_SCRATCH` | `--check`, `--verify`, `--variant simd\|scalar`, `--m31-env K=V` |
| `json-ab` | `bench/json/ab.py A_ROOT B_ROOT [--files F,G] [--reps N] [--pin C]` | parse and stringify speed of two built trees, interleaved on one core; prints B/A per file, which holds on a throttling host where MB/s do not; needs `M31_JSON_SCRATCH` |
| `json-profile` | `bench/json/profile/profile.py FILE...` | sampled shares per category for stringify and parse (`--op`); FILE is a path, a document name in `$M31_JSON_SCRATCH/corpus`, or `all`; `--top N` lists the hottest functions; warns when over 5 % of the time is in functions it does not know; needs a release build; x86-64 Linux |
| `alloc-bench` | `bench/alloc/run.sh [-n ROUNDS] [-c CORE]` | ns per object, allocated and freed, with our allocator and with glibc, builds run in turn on one core (docs/allocator.md) |
| `simd-equiv` | `tests/simd/equiv.sh [--arch A]` | every simd lowering against the reference; `CASES=n` (default 1e6); missing qemu/clang/lld is skipped |
| `ab` | `bench/ab/ab.sh OUT A_ROOT B_ROOT RUNS [PROGRAM...]` | program-wide A/B; each side built as its root's build.sh builds (placement flags from its runtime/arch.sh); `XCFLAGS` adds to both; outputs compared; prints B/A medians and the scan probe's ns/byte |
| `load` | `bench/load/run.sh` | the runtime load suite (docs/load-testing.md): quick by default, `--full`, `--scenario A,B`, `--base REV`, `--ref go`, `--rounds N`, `--soak MIN`; results in `tmp/load/<date>-<time>/` |
| `g6` | `$M31_NEO_READER/tests/perf/rounds.py` | book-list rounds against Rust |
| `nr-build` | `scripts/nr-build.sh` | neo_reader at `--rev` linked against each `NAME=TREE` runtime; one emit, binaries in `target/nr-build/nr-NAME` |

## Parity (m31 vs C)

Goal: m31/C <= 1.10x median user+sys CPU per workload, measured with
alternating pinned runs; exceptions are documented in `docs/c-parity.md`.
A verb whose script does not exist yet prints `not yet` and exits 2.

| verb | runs | notes |
|---|---|---|
| `parity-run` | `bench/parity/run.sh [-n N] [-c core] [--ablate knob] [--all\|workload...]` | m31 vs same-algorithm C twin, results in `bench/parity/results/`; record load average, rerun NOISY rows |
| `emitstat` | `bench/parity/emitstat.sh <main.m31> [--tsv]` | static census of emitted C: `rt_stack_check`, `rc_inc`, `rc_dec`, `rt_alloc`, external `fn_*` call sites, `.text` size; not heavy |
| `ablate` | `bench/parity/ablate.sh <knob> [run.sh opts] <workload...\|--all>`; `--list`; `check [knob...]`; `census`; `cvariants [-n N]`; `sweep [-n N] [-b N] [-l label]` | measurement-only knobs (`bench/parity/ablate/<knob>.sh`, overrides in `abl.h`) applied to tmp copies of emitted C, results `results/<date>-ablate-<knob>.txt`; `check` builds every workload with every knob and checks outputs (no timing); `census` writes counters and emitstat for every workload; `cvariants` times each `c_variants` line as its own twin; `sweep` does the `-l` label run (default baseline, -n 11) + every knob + cvariants + census, each step through heavy, waiting for load < 2 |
| `parity-report` | `bench/parity/report.sh [--resopt\|--fixes\|--shares\|--check]` | tables for `docs/c-parity.md` from the results files: the `final` run (M9) with M2's `baseline` as the before column, or `baseline` alone before a final run exists (`PARITY_LABEL` picks one; `--fixes` is always M2's); `--shares` is each knob's share of every gap (the Exceptions numbers); `--check` exits 1 unless the doc holds all four outputs verbatim; not heavy |
| `parity-verdicts` | `bench/parity/verdicts.sh [-l label] [--doc file]` | every workload over 1.10x in the newest `final` (else `baseline`) runs must have one row under Exceptions or Remaining gaps in `docs/c-parity.md` with the same m31/C, a share of the gap and a `permanent`/`pending` status; exits 1 otherwise; not heavy |
| `parity-ab` | `bench/parity/ab.sh -p <patch> [-b rev] [-l name] [-k] [-n N] [-c core] <workload...\|--all>` | before/after of one change: detached worktree of `rev` (default HEAD) in `tmp/ab-<name>` (`AB_DIR` overrides), run.sh, `git apply` the patch, run.sh again, then the two m31 binaries against each other interleaved (`AB_NO_DIRECT=1` skips); results `results/<date>-ab-<name>-{before,after,direct}.txt` plus a delta%/rdelta% table (quote rdelta%: the C twin cancels drift); rebuilds m31c per side only if the patch touches `src/` or `lib/` (the stdlib is embedded in m31c); each step through heavy, waiting for load < 2 |
| `counters` | `bench/parity/counters.sh <file.m31\|dir\|workload> [args...]` | `-O2 -DRC_DEBUG -DRT_COUNT_OPS` build; prints `__rt_rc_inc=` `__rt_rc_dec=` `__rt_alloc=` `__rt_free=` `__rt_stack_check=` `__rt_text_copied=` (bytes) `__rc_live=` (runtime/rc_debug.h); counting build, never time it |
| `parity-check` | `scripts/parity-check.sh [-n N] [-c core] [--selftest]` | regression guard: `cargo build --release`, then `run.sh -n 5 --all` into `tmp/parity-check/` (`-n N` or `PARITY_ROUNDS` for more rounds); exits 1 if any output is wrong or any m31/C ratio is above its line in `bench/parity/thresholds.txt` (max(median x 1.10, worst x 1.02) over six `-n 5` tip runs, rounded up; a workload without a line fails too), naming each `REGRESSED`/`WRONG` workload; a workload over its line is rerun once (`run.sh -n N <those>`, label `check-confirm`) and fails only if it is over again (fib drifted 3.42-3.85 on the unchanged tip against the earlier three-run line of 3.80; the six-run line is 4.07), those that clear are printed as noise; prints its own `elapsed` time (lock and heavy wait excluded); `--selftest` builds with knob `slowcall2` (two extra `noipa` calls per function; `PARITY_ABLATE` overrides) and exits 0 only if at least `PARITY_SELFTEST_MIN` (default 2: fib and stdlib_math are the only workloads it moves well past their lines) workloads are `REGRESSED` in both runs and every output is right; `PARITY_ABLATE=<knob>` alone passes `--ablate` and reports like a normal check; `PARITY_NO_BUILD=1`, `PARITY_THRESHOLDS`, `PARITY_RESULTS`, `PARITY_WORKLOADS` override; about 4m-4m45s at -n 5, plus about the rerun workloads' share when one is rerun (its own `elapsed` line); heavy 2G; not wired into gates.sh |
| `parity-thresholds` | `bench/parity/thresholds.sh [-m margin] [-f floor] <results.txt>...` | prints a complete `bench/parity/thresholds.txt`: per workload max(median m31/C ratio x margin (default 1.10), worst ratio x floor (default 1.02)) over the given run.sh results files, rounded up to two decimals, with the files, git shas and m31c hash in the header; exits 1 on rows whose output is not OK or on files from different m31c builds, warns on files from a dirty tree; re-baseline with six `./dev parity-run -n 5 -l <label> --all` runs of the clean tip (three missed fib's drift); not heavy |

## Phase 2

New corpus cases take their number from the milestone's block in
`corpus/README.md`. The numbers to compare a milestone with are in
`bench/baselines/phase2.md`.

Run the gates as `GATE_LOAD_BASE=origin/master ./dev gates-quick` (or
`gates`). The load gate compares with the merge base of `master`, and a local
`master` older than 0.16.0 cannot build the load server, so the gate fails.

## Scripts

| script | what |
|---|---|
| `build.sh SRC [-o OUT] [--heapwatch] [--simd=simd\|scalar] [--alloc=own\|glibc]` | compile one program; `--simd=scalar` passes `-DM31_SIMD_SCALAR` to cc, `--alloc=glibc` passes `-DRT_ALLOC_GLIBC=1` |
| `gates.sh [--quick]` | every gate; `GATE_LOAD=auto\|1\|0` controls the load-suite gate; `xfail` lines print XFAIL/XPASS and are not counted |
| `scripts/run.sh` | the differential corpus |
| `scripts/one.sh [--sanitize] <case>... \| @FILE` | the named corpus cases (or those FILE lists) with run.sh semantics; `--sanitize` runs scripts/sanitize.sh over the same set (`TMPDIR=$PWD/tmp/<label>`) |
| `scripts/stack-usage.sh [-v] [<case>...]` | the compiler's bound of every stack frame (src/middle/probe.rs, the comment in front of each function in the emitted C) against `-fstack-usage` of gcc and clang at -O0 and -O2; the whole corpus without arguments, which is a CI job (`stack-usage`); `-v` lists frames above 80 % of their bound; exit 1 when one is above it |
| `M31C_KEEP_CHECKS=assert` before any of these | `m31c` keeps the checks it proved unnecessary, each as an assertion about the compiler: `internal error: a removed check was needed` is a bug in src/middle/facts.rs |
| `scripts/sanitize.sh` | every corpus program under ASan+UBSan |
| `scripts/bench.sh` | bench/* vs C/Go/Python, best wall clock |
| `bench/parity/selftest.sh [--time] [workload...]` | every parity workload's m31 program and C twin (each `c_variants` line) print `expected.txt`; runs `check.sh` hooks; `--time` adds one-run user CPU; heavy 2G; see `bench/parity/README.md` |
| `bench/parity/callbench.sh [-n N] [-c core] <dir> [label=m31c ...]` | per-call microbenchmarks (`bench/parity/mathcall/`, `bench/parity/textcall/`, `bench/parity/maploop/` per entry of a loop over a map): builds `<dir>/main.m31` with each compiler (the stdlib is embedded in m31c, so a saved binary is a saved stdlib) and `main.c` when there is one, runs them alternately pinned, prints min ns per function, ratios and whether the checksums agree; heavy 2G |
| `runtime/tests/alloc_test.sh [STEPS]` | random allocate, free and resize against a shadow table for runtime/alloc.c, on 1 and 8 threads, plain and under UBSan, TSan and ASan, also with thread-locals that end early as on macOS; `M31_MEMORY_RETURN_MS`; memory after a spike and growth without a copy (Linux); 1 000 000 steps a run by default |
| `corpus/core/1801-growing-under-pieces.m31 [STEPS]` | random steps on a List and a bytes with live pieces against a model that copies; 20 000 steps in the corpus; build it with build.sh for more (1 000 000 take under a second) |
| `tests/math/test_ulp.sh` | math ulp bounds against `tests/math/bounds.txt` (never loosen); also builds with `M31C_MATH_SPEC=1` (m31 bodies instead of the float built-ins) and requires the same bits |
| `tests/math/tables.py [--check]` | prints, or checks against lib/math.m31, the exp and log tables (mpmath); test_ulp.sh runs `--check` |
| `tests/ordered_map/test_dict.sh [COUNT] [SEED]` | random operations on an OrderedMap against Python's dict, under ASan+UBSan; 400 000 by default, `SANITIZE=0` for a large count |
| `tests/ordered_map/iterate.m31` | ns per entry of reading an OrderedMap in order, against a Map through its sorted keys, for 3 to 100 000 entries; build it with build.sh |
| `tests/sortedmap/test_bisect.sh [COUNT] [SEED]` | random operations and ranges on a SortedMap against a sorted Python list, with the rules of its tree checked, under ASan+UBSan; 400 000 by default, `SANITIZE=0` for a large count |
| `tests/sortedmap/speed.sh` | ns per entry of set, get, a walk, a range and remove of a SortedMap, a Map and C++'s std::map, for 1000 and a million int and str keys; heavy 2G |
| `tests/json/suite.sh [--simd=scalar] [--doc] [--pin]` | JSONTestSuite conformance; `--doc` runs the cases through `json.parse_doc` |
| `tests/json/diff.py` | byte differential between two `jsondrv` builds (`--sorted` against one that sorts keys: 0.16.0 and older) and the CPython value and key order oracle; `--doc` drives the new driver through json.Doc |
| `tests/json/jsondrv.m31` | the differential driver; `--doc` reads through json.Doc and its cursor |
| `tests/json/gen.py` | seeded JSON document generator for diff.py |
| `bench/json/run.py` | JSON throughput against simdjson/yyjson/RapidJSON/serde_json/sonic-rs; idle-gated |
| `bench/json/table.py RESULTS...` | markdown tables; several files give one `m31-<variant>` column each |
| `bench/json/table.py --bars RESULTS [--baseline B]` | PASS/FAIL per definition-of-done bar and file; exit 1 on any FAIL |
| `bench/json/bench.m31` | the m31 benchmark driver (`--bench`, `--emit`, `--split`, `--booklist`, `--doc`) |
| `bench/json/refs/build.sh REFS` | fetch and build the reference drivers |

## Examples

    ./dev build
    ./dev test
    ./dev gates-quick 2>&1 | grep -c FAILED          # 0
    ./dev json-suite --simd=scalar
    M31_JSON_SCRATCH=S ./dev json-bench --check --variant scalar
    M31_JSON_SCRATCH=S ./dev json-bench --variant simd --reps 7 --pin 2 --out S/results/x.json
    python3 -I bench/json/table.py --bars S/results/x.json
    python3 -I bench/json/table.py S/results/baseline.json S/results/x.json S/results/y.json
    M31_JSON_SCRATCH=S ./dev json-profile twitter --op stringify --top 20
    M31_JSON_SCRATCH=S ./dev json-ab ../base . --files canada
    ./dev ab target/tmp/ab S/new/jf1-5 . 11            # A root, B root, runs
    M31_NEO_READER=~/homelab/repo-extractions/neo_reader ./dev nr-build --rev 1979e79 base=../neo-reader-libs head=.
    ./dev parity-run -n 11 --all
    ./dev emitstat bench/trees/trees.m31
    ./dev parity-check --selftest                   # exit 0: the guard bites
    ./dev load                                   # quick tier, this tree
    ./dev load --base $(git merge-base HEAD master)
    ./dev load --full --base master --ref go
    ./dev load --scenario ramp-go --ref go --base 145cf9b
