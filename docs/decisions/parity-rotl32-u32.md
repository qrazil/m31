# Parity decision: 32-bit words (`rotr32`/`rotl32`, or a `u32` type)

**Done in phase 2 (milestone C4):** `rotr32` and `rotl32`, as designed below.
The 64-bit `rotr`/`rotl` are not built: nothing in the plan needs them.

Status when this was written: **proposed, not implemented.** Language-level, so this run (C
parity, branch `perf/c-parity`) writes it down and does not build it.
Owner: **a future run**, on the language owner's approval. Neither the JSON
plan (`/home/nox/homelab/apps/neo_reader/.north-star/json/plan_simd.json`,
J7 adds `count_ones`/`trailing_zeros`/`leading_zeros` only) nor this run
covers it. Workload: `sha256` (`bench/parity/workloads/sha256/`).

## The gap, measured

m31 has one integer type (`docs/reference.md` §9 lists "unsigned and sized
integer types" as a deliberate absence). A 32-bit word algorithm keeps each
word in an `int` and masks it: `& 0xFFFF_FFFF` after every add, and a rotate
built from two shifts, an or and a mask. The C twin uses `uint32_t`, where
the mask is free and gcc turns `(x >> n) | (x << (32 - n))` into one `ror`.

Where the time goes today (`bench/parity/results/`, i7-8750H, gcc 14.2.1,
`-O2 -ffp-contract=off`, each row: m31_med m31_min c_med c_min ratio
spread% m31_rss c_rss load):

```
2026-12-15-baseline.txt:          sha256               4.7977   4.7236   0.7987   0.7922  6.007     1.0     7.3     6.0  1.95 OK           GAP
2026-12-15-ablate-nostackcheck.txt: sha256               2.2113   2.1984   0.7988   0.7951  2.768     2.6     7.3     6.0  1.70 OK           GAP
2026-12-15-ablate-nobounds.txt:   sha256               4.2562   4.1880   0.8086   0.7912  5.264     6.1     7.2     6.1  1.63 OK           GAP
2026-12-15-ablate-nooverflow.txt: sha256               4.2447   4.1888   0.7954   0.7941  5.337     2.4     7.3     6.0  1.89 OK           GAP
```

- **The probe is most of it** (+54%, 65% of the gap): `rotr` is a function,
  and it runs 576 times per 64-byte block (4 per schedule word, 6 per round).
  576 x 16384 blocks x 151 hashes is 1.425G calls, which matches the
  1427576047 probes `2026-12-15-census-counters.txt` counted. F1 (inlining)
  and F3 (leaf probe elision) remove that, and are approved.
- **What F1 and F3 cannot remove is the word representation.** Static
  analysis of the emitted C (`bench/parity/emitstat.sh`): m31's `rotr` is
  35 instructions with 3 calls (the probe and two cold shift-range traps),
  two shift-count range checks and a spelled-out sign fill for the arithmetic
  `>>`; the program has 12 call sites of it and **0** rotate instructions.
  The C twin's object has 6 `ror` instructions and no rotate function.

To size the representation alone, the twin now has three word
representations (`-DWORD=`, `bench/parity/workloads/sha256/c_variants`),
timed in one run against the same m31 program (`ablate.sh cvariants -n 11
sha256`):

```
2026-12-15-cvariants-105529.txt: sha256.u32           4.4780   4.3614   0.7500   0.7419  5.971     2.4     7.3     6.1  1.84 OK           GAP
2026-12-15-cvariants-105529.txt: sha256.mask64        4.5623   4.4873   1.1172   1.1045  4.084     2.0     7.3     6.1  1.87 OK           GAP
2026-12-15-cvariants-105529.txt: sha256.rot64         4.6154   4.5701   0.8332   0.8227  5.539     4.5     7.3     6.1  1.87 OK           GAP
```

| C twin | words | rotate | C s | vs u32 |
|---|---|---|---:|---:|
| u32 (primary) | `uint32_t` | one `ror` | 0.7500 | 1.00x |
| mask64 | `int64_t`, masked after every add | 2 shifts + or + mask | 1.1172 | **1.49x** |
| rot64 | `int64_t`, masked after every add | native 32-bit rotate of the low word | 0.8332 | **1.11x** |

(Only the C columns are cited: the m31 side of that run was built while F2
was editing `runtime/` in the same worktree, and the header says `dirty`.)

- **mask64 is the floor for m31 as the language stands**: m31's shape with
  no probe, no overflow check, no bounds check and no shift-range check is
  still 1.49x C. So sha256 cannot reach 1.10x through F1-F4 and L1-L2, even
  in principle. In C-time units the masking is 0.37 of sha256's 5.01 gap
  (about 10%); the rest is the probe, the calls and the checks above.
- **A native 32-bit rotate alone recovers 77% of the masking cost**
  (1.1172 -> 0.8332 of 1.1172 -> 0.7500). What is left (1.11x) is the add
  masks and the 64-bit words (twice the bytes in `w[64]`).
- This agrees with the earlier ChaCha20 measurement in `docs/CRYPTO-PERF.md`
  ("Evidence for a rotate primitive"): a C prototype with `uint64_t` words
  masked to 32 bits after every operation ran at 222 MiB/s against 429 MiB/s
  with `uint32_t`, **1.9 times slower**. ChaCha20 has one rotate per add, so
  its masking share is higher than SHA-256's 1.49x.

## Proposed design

**Two `int` methods, not a type**: `x.rotr32(n)` and `x.rotl32(n)`, in
`docs/reference.md` §6.5a next to `wrapping_add`, plus the 64-bit
`x.rotr(n)`/`x.rotl(n)` for SHA-512 and hashes, which need no mask at all.

- **Semantics.** `rotr32` reads the low 32 bits of `x` (bits 32-63 are
  ignored), rotates them right by `n`, and returns the result zero-extended:
  always in `0 .. 2^32 - 1`. It never traps on the value. A count outside
  `0 .. 31` traps, consistent with a shift count outside `0 .. 63` (§6.1). `rotl32` is the mirror;
  `rotr`/`rotl` are the same on all 64 bits with a count in `0 .. 63`.
- **Lowering.** `(int64_t)rotr32((uint32_t)x, n)` with
  `(v >> n) | (v << (-n & 31))`, which gcc and clang both turn into `ror`;
  with a constant `n` the range trap folds away. The places to add it:
  `src/middle/lower/builtins.rs` (the method), `src/middle/lower/consts.rs`
  (module constants evaluate it at compile time) and `src/back/emit_c/`.
- **What it does not do.** It does not remove the masks after adds. rot64
  says that leaves about 1.11x on sha256. If sha256 is still over 1.10x
  after F1-F3 and the rotate methods, the next step is the `u32` question
  below, not more methods.

**Rejected for now: a `u32` type.** It would close the last 11% (mask64
against u32), but it is a language change in the strict sense: it removes an
item from §9, and every rule that says "`int` is the only integer type"
(literals §1.5, bit operators §6.1, the wrapping methods, `distinct`,
`Map` keys, the FFI) has to say what happens with two. The methods are
additive and keep §9 as it is.

## Semantics impact

- The methods: none on existing programs. They are new names on `int`;
  nothing that compiles today changes meaning.
- New traps: a rotate count outside its range. They go in `corpus/traps/`,
  with Go twins using `bits.RotateLeft32` for the rest.
- `u32` (rejected): changes §9, §1.5 and §6.1, and needs its own decision
  record like `docs/value-enums.md`.

## Approval needed

- **The language owner**, for adding the four methods to §6.5a (a reference
  change, even though additive). No design law changes.
- Then a run that adds them with every lowering, corpus cases and traps, and
  switches `lib/crypto` (ChaCha20, SHA-1, SHA-256 portable paths) and
  `bench/parity/workloads/sha256/main.m31` to them, quoting `run.sh -n 11`
  sha256 before and after.

Until then sha256 is an **exception, pending this decision**, in
`docs/c-parity.md`.
