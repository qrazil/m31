# JSON benchmarks

m31's `encoding.json` against simdjson, yyjson, RapidJSON, serde_json and
sonic-rs on the same documents, with the same protocol in every driver.

| file | what |
|---|---|
| `bench.m31` | the m31 driver: `--bench`, `--emit`, `--split` (parse cost by stage), `--booklist` (G6 stages) |
| `refs/common.h` | the protocol and checksum the C and C++ drivers share |
| `refs/simdjson.cpp`, `refs/yyjson.c`, `refs/rapidjson.cpp` | C/C++ drivers (`--bench`, `--emit`; simdjson also `--bench-od`, On-Demand) |
| `refs/rust/src/main.rs`, `refs/rust/Cargo.toml.in` | serde_json and sonic-rs in one binary (`rustjson serde|sonic ...`) |
| `refs/build.sh REFS` | fetches the pinned sources into `REFS/src` and builds `REFS/bin/*` |
| `run.py` | builds `bench.m31`, runs everything, writes the results JSON and prints the tables |
| `table.py results.json...` | the markdown tables; several files give one `m31-<variant>` column each |
| `table.py --bars results.json` | PASS/FAIL per definition-of-done bar and file (see its docstring) |
| `profile/` | `./dev json-profile FILE`: the sampling profiler (`profile.py`, `sampler.c`) and the loop it samples (`loop.m31`) |
| `results/baseline.md` | the tables of the pre-change (145cf9b) baseline run |

## Protocol

Every driver reads the file once, then per timed iteration: parses it into
its DOM from bytes (`parse`; m31 also reports `bytes.utf8` alone as `utf8`
and `json.parse` of the decoded `str` as `parse_str`), walks the whole DOM
for the checksum (`traverse`), and stringifies the DOM compactly
(`stringify`). simdjson On-Demand has no DOM, so `simdjson-od` reports only
`parse_traverse`. A process prints its per-op median and minimum
iteration time; a rep is one process per (lib, file), and reps are
interleaved across libs and files. Tables give MB/s (10^6 bytes/s) of the
per-process median as median (min-max) over the reps.

The checksum is `nodes ints floatbits strbytes`: every value is a node (keys
are not), integers and float bit patterns are summed modulo 2^64, and
strbytes is the UTF-8 length of every string value and every key. Equal
checksums mean the drivers parsed the same values, ints and floats split by
spelling, floats to the same bits.

Fairness: every reference validates UTF-8 and is strict (RapidJSON with
`kParseFullPrecisionFlag | kParseValidateEncodingFlag`, serde_json with its
`float_roundtrip` feature, so floats are correctly rounded everywhere), and every reference
is built `-O3 -march=native` (Rust `target-cpu=native`, fat LTO), which
favours them. m31 is built the way `./build.sh` builds a program (`cc -O2`).
simdjson keeps its padded input copy and reuses its parser across
iterations, which is how it is meant to be used.

## Running

S is the scratch directory: `S/corpus/*.json`, `S/base` (m31 tree at the
pre-change commit with `target/release/m31c`, and `S/base/jsondrv` from
`tests/json/diff.py`), `S/refs`.

    flock .build.lock ~/mine/ai-kit/toolkit/bin/heavy --mem 2G -- bench/json/refs/build.sh S/refs
    python3 -I bench/json/run.py --scratch S --check     # checksums identical across drivers
    python3 -I bench/json/run.py --scratch S --verify    # outputs equal S/base/jsondrv's by value
    ~/mine/ai-kit/toolkit/bin/heavy --mem 2G -- python3 -I bench/json/run.py --scratch S \
        --m31-rev 145cf9b --reps 7 --pin 2 --out S/results/baseline.json
    python3 -I bench/json/table.py S/results/baseline.json

`./dev json-bench ARGS` runs run.py with the lock, the heavy runner and
TMPDIR set (TOOLS.md). `--variant scalar` builds bench.m31 on the scalar
vector lowering (`-DM31_SIMD_SCALAR`), `--m31-env K=V` sets an environment
variable for the m31 processes; both are recorded in the results meta.
`--bench` also reports `doc_parse_traverse` (`json.parse_doc` and the same
checksum through a cursor); `bench.m31 --doc` runs that path alone.

`--m31-root ROOT` benchmarks another m31 tree (its `target/release/m31c` and
`runtime/`). A timed run refuses to start, and waits between reps, unless the
host is idle: load1 at most `--max-load` (3.0), MemAvailable at least
`--min-mem` GiB (3), no `gen_views`/`comfy_gen` render (`pgrep -x`), and
nothing listening on 127.0.0.1:5097-5099 (the G6 HTTP rounds). It gives up
after `--wait-idle` seconds (600).

No `Cargo.toml` lives under this directory: `build.sh` makes the Rust
package from `Cargo.toml.in` inside `S/refs/rust`, so the m31 crate's
`Cargo.toml`/`Cargo.lock` are untouched.
