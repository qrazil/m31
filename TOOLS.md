# Tools

Repeatable jobs in this tree. Use these before writing anything new; a step
you run twice belongs here.

## ./dev

`./dev help` lists the verbs. Every verb runs under `flock` on
`$M31_BUILD_LOCK` (default `target/.build.lock`), the host-wide `heavy`
runner with a memory cap (2G for builds, gates and benchmarks, 1G for
tests), and `TMPDIR=$DEV_TMPDIR` (default `target/tmp`, on disk, ignored
by git). Set `M31_BUILD_LOCK` to a shared lock when other trees build the
same outputs.

| verb | runs | notes |
|---|---|---|
| `build` | `cargo build && cargo build --release` | m31c, debug and release |
| `gates` | `gates.sh` | grep the log for `FAILED`; XFAIL lines are expected failures |
| `gates-quick` | `gates.sh --quick` | compiler-only gates, no corpus |
| `corpus` | `scripts/run.sh` | gcc/clang x -O0/-O2, twins, refcount invariant |
| `json-suite` | `tests/json/suite.sh` | `--simd=scalar`, `--doc`, `--pin` |
| `json-diff` | `tests/json/diff.py` | `--build OUT ... [--simd=scalar]`, `--old/--new [--doc]`, `--oracle python` |
| `json-bench` | `bench/json/run.py --scratch $M31_JSON_SCRATCH` | `--check`, `--verify`, `--variant simd\|scalar`, `--m31-env K=V` |
| `simd-equiv` | `tests/simd/equiv.sh` | exits 2 until the harness exists |
| `ab` | `bench/ab/ab.sh OUT A_ROOT B_ROOT RUNS [PROGRAM...]` | program-wide A/B; each side built as its root's build.sh builds (placement flags from its runtime/arch.sh); `XCFLAGS` adds to both; outputs compared; prints B/A medians and the scan probe's ns/byte |
| `g6` | `$M31_NEO_READER/tests/perf/rounds.py` | book-list rounds against Rust |
| `nr-build` | `scripts/nr-build.sh` | neo_reader at `--rev` linked against each `NAME=TREE` runtime; one emit, binaries in `target/nr-build/nr-NAME` |

## Scripts

| script | what |
|---|---|
| `build.sh SRC [-o OUT] [--heapwatch] [--simd=simd\|scalar]` | compile one program; `--simd=scalar` passes `-DM31_SIMD_SCALAR` to cc |
| `gates.sh [--quick]` | every gate; `xfail` lines print XFAIL/XPASS and are not counted |
| `tests/json/suite.sh [--simd=scalar] [--doc] [--pin]` | JSONTestSuite conformance; `--doc` exits 2 with `json.Doc not available` until `json.parse_doc` exists |
| `tests/json/diff.py` | byte differential between two `jsondrv` builds and the CPython value oracle; `--doc` drives the new driver through json.Doc (exit 2 while unavailable) |
| `tests/json/jsondrv.m31` | the differential driver; `--doc` is a stub until json.Doc lands |
| `tests/json/gen.py` | seeded JSON document generator for diff.py |
| `bench/json/run.py` | JSON throughput against simdjson/yyjson/RapidJSON/serde_json/sonic-rs; idle-gated |
| `bench/json/table.py RESULTS...` | markdown tables; several files give one `m31-<variant>` column each |
| `bench/json/table.py --bars RESULTS [--baseline B]` | PASS/FAIL per definition-of-done bar and file; exit 1 on any FAIL |
| `bench/json/bench.m31` | the m31 benchmark driver (`--bench`, `--emit`, `--split`, `--booklist`, `--doc` stub) |
| `bench/json/refs/build.sh REFS` | fetch and build the reference drivers |

## Examples

    ./dev build
    ./dev gates-quick 2>&1 | grep -c FAILED          # 0
    ./dev json-suite --simd=scalar
    M31_JSON_SCRATCH=S ./dev json-bench --check --variant scalar
    M31_JSON_SCRATCH=S ./dev json-bench --variant simd --reps 7 --pin 2 --out S/results/x.json
    python3 -I bench/json/table.py --bars S/results/x.json
    python3 -I bench/json/table.py S/results/baseline.json S/results/x.json S/results/y.json
    ./dev ab target/tmp/ab S/new/jf1-5 . 11            # A root, B root, runs
    M31_NEO_READER=~/homelab/repo-extractions/neo_reader ./dev nr-build --rev 1979e79 base=../neo-reader-libs head=.
