# Tools

Repeatable jobs in this tree. Use these before writing anything new; a step
you run twice belongs here.

## ./dev

`./dev help` lists the verbs. Every verb runs under `flock` on
`$M31_BUILD_LOCK` (default `target/.build.lock`), the host-wide `heavy`
runner with a memory cap, and `TMPDIR=$DEV_TMPDIR` (default `target/tmp`, on
disk, ignored by git). Set `M31_BUILD_LOCK` to a shared lock when other trees
build the same outputs.

| verb | runs | notes |
|---|---|---|
| `build` | `cargo build && cargo build --release` | m31c, debug and release |
| `load` | `bench/load/run.sh` | the runtime load suite (docs/load-testing.md): quick by default, `--full`, `--scenario A,B`, `--base REV`, `--ref go`, `--rounds N`, `--soak MIN`; results in `tmp/load/<date>-<time>/` |

## Scripts

| script | what |
|---|---|
| `build.sh SRC [-o OUT] [--heapwatch]` | compile one program |
| `gates.sh [--quick]` | every gate; `GATE_LOAD=auto\|1\|0` controls the load-suite gate |
| `bench/load/run.sh` | what `./dev load` runs, without the lock and heavy wrapper |
| `bench/load/load.m31` | `load gen` (the generator) and `load run` (orchestrator and table) |

## Examples

    ./dev load                                   # quick tier, this tree
    ./dev load --base $(git merge-base HEAD master)
    ./dev load --full --base master --ref go
    ./dev load --scenario ramp-go --ref go --base 145cf9b
