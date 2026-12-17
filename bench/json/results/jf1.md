# JF1: runtime and library fast paths

Audit items 1, 2, 3 and 5a of the compiler optimisation audit
(.north-star/json/compiler_opt_audit.md), one commit each, each measured on
its own. Items 1, 2 and 3 landed. Item 5a (static functions) was measured,
made sha1 and sha256 2-5% slower, and was dropped under the owner perf rule
(any program-wide slowdown fails). JSON output is byte-identical to 145cf9b.

| stage | commit | item |
|---|---|---|
| 0 | cb450fb | before JF1 (J7 code; J14 reverted) |
| 1 | b596d39 | 1: json.m31 `string()` returns one substr when nothing is escaped; `rt_str_join` of one part returns the part (taken back in the fix round, below) |
| 2 | 0720cd0 | 2: `rt_len` (str size) inline; hoist.rs hoists a `str` read with `byte_at` out of any single-latch loop, calls or not |
| 3 | 9ea2fdc | 3: `rc_inc` and `rc_dec`'s decrement inline in rt.h; the release (`rc_release_last`) and a channel's count stay in rt.c |
| 4 | dropped | 5a: every emitted `fn_*` as `static __attribute__((unused))` |

Item 2's `str.byte_at` half was J7's (9968954). Each stage root for run.py is
that commit's m31c release build plus its runtime/
(`.scratch/json/new/jf1-N`). Stages 1-4 were built before a local name in
`string()` was renamed for the naming lint; the rename changes no emitted
code.

## JSON, per item

Made by, one stage after another under the heavy-job wrapper (idle-gated,
core 2, 7 reps, m31 only):

    run.py --scratch S --m31-root S/new/jf1-N --m31-rev REV --libs m31 --reps 7 --pin 2 --tag jf1-N --out S/results/jf1-N.json
    table.py S/results/jf1-0.json S/results/jf1-1.json S/results/jf1-2.json S/results/jf1-3.json

Host: Intel(R) Core(TM) i7-8750H CPU @ 2.20GHz, governor powersave, taskset
core 2; Linux 6.14.5-100.fc40, glibc 2.39, gcc 14.2.1. Date 2026-12-16.

Median MB/s, each stage over the one before it:

| file | op | item 1 | item 2 | item 3 | items 1-3 | 5a (dropped) |
|---|---|---:|---:|---:|---:|---:|
| twitter | parse from bytes | 1.21x | 1.14x | 1.05x | **1.45x** | 1.05x |
| canada | parse from bytes | 0.98x | 1.08x | 1.02x | **1.08x** | 1.08x |
| citm_catalog | parse from bytes | 1.14x | 1.17x | 1.06x | **1.41x** | 1.05x |
| catalog | parse from bytes | 1.22x | 1.20x | 1.04x | **1.52x** | 1.05x |
| booklist | parse from bytes | 1.25x | 1.24x | 1.04x | **1.61x** | 1.07x |
| twitter | parse + traversal | 1.17x | 1.13x | 1.09x | **1.44x** | 1.04x |
| canada | parse + traversal | 0.97x | 1.09x | 1.04x | **1.10x** | 1.07x |
| citm_catalog | parse + traversal | 1.12x | 1.13x | 1.09x | **1.38x** | 1.04x |
| catalog | parse + traversal | 1.20x | 1.17x | 1.08x | **1.51x** | 1.05x |
| booklist | parse + traversal | 1.22x | 1.21x | 1.09x | **1.61x** | 1.06x |
| twitter | stringify | 0.98x | 1.00x | 1.12x | **1.10x** | 0.98x |
| canada | stringify | 0.99x | 0.99x | 1.00x | **0.98x** | 1.06x |
| citm_catalog | stringify | 0.96x | 1.02x | 1.09x | **1.07x** | 1.02x |
| catalog | stringify | 1.00x | 1.00x | 1.12x | **1.13x** | 0.99x |
| booklist | stringify | 0.98x | 1.00x | 1.16x | **1.15x** | 0.99x |

Item 1 is most of the parse gain on string-heavy files (1.14x-1.25x):
`string()` no longer builds a List, a buffer and a join for every string.
Item 2 adds 1.08x-1.24x: `text.size()` was an out-of-line call in every
`string()`, `value()` and scanner, and the hoist now also reaches loops
that contain calls. Item 3 gives the stringify gain (1.07x-1.16x on every
file except canada) and another 1.02x-1.09x on parse.

The cells under 1.00x for items 1 and 2 are within the rep spread (below);
item 1 changes nothing on the stringify path. Over items 1-3 only canada
stringify is under 1.00x (0.98x). Re-measured alone, stage 0 and stage 3
alternating twice, 11 reps each, it is the same speed, and canada parse is
1.14x:

| round | stage | parse from bytes | parse + traversal | stringify |
|---|---|---:|---:|---:|
| a | 0 | 31.6 (30.7-33.5) | 29.4 (28.6-31.0) | 23.2 (21.5-24.7) |
| a | 3 | 37.0 (34.4-38.6) | 34.7 (32.3-36.3) | 24.1 (23.0-24.6) |
| b | 0 | 32.5 (30.9-33.3) | 30.0 (28.7-30.9) | 23.8 (22.4-24.8) |
| b | 3 | 36.8 (35.0-37.5) | 34.6 (33.1-35.3) | 23.6 (22.4-24.5) |

### parse from bytes (m31: bytes.utf8 + json.parse), MB/s median (min-max)

| file | bytes | 0 | 1 | 2 | 3 |
|---|---:|---:|---:|---:|---:|
| twitter | 631514 | 67.9 (63.8-69.3) | 81.8 (79.1-82.1) | 93.6 (88.7-95.6) | 98.2 (95.9-99.5) |
| canada | 2251051 | 33.4 (32.0-34.4) | 32.8 (31.9-33.7) | 35.5 (35.0-36.2) | 36.2 (35.5-38.5) |
| citm_catalog | 1727204 | 87.3 (83.8-91.8) | 99.7 (97.7-103) | 117 (112-119) | 123 (122-125) |
| catalog | 140593 | 74.4 (73.3-76.2) | 91.0 (88.8-92.4) | 109 (106-110) | 113 (112-113) |
| booklist | 154174 | 74.6 (67.0-76.1) | 93.5 (92.6-96.1) | 116 (112-118) | 120 (119-123) |

### stringify from the DOM, MB/s median (min-max)

| file | bytes | 0 | 1 | 2 | 3 |
|---|---:|---:|---:|---:|---:|
| twitter | 631514 | 92.9 (86.9-94.1) | 91.1 (88.5-92.3) | 91.0 (87.3-94.8) | 102 (99.4-103) |
| canada | 2251051 | 24.0 (22.3-24.7) | 23.7 (22.7-25.1) | 23.6 (22.6-24.2) | 23.5 (23.1-25.4) |
| citm_catalog | 1727204 | 151 (147-157) | 146 (144-155) | 148 (144-152) | 162 (156-164) |
| catalog | 140593 | 270 (269-279) | 270 (265-277) | 271 (261-274) | 304 (298-309) |
| booklist | 154174 | 351 (345-359) | 346 (342-355) | 347 (340-352) | 405 (400-410) |

## neo_reader book-list stages

`bench.m31 --booklist` on the book-list body, median us (lower is better).
No stage is slower: parse 1988 -> 1155 us, stringify 450 -> 387 us.

| stage | utf8 | parse | stringify |
|---|---:|---:|---:|
| 0 | 160 | 1988 | 450 |
| 1 | 159 | 1435 | 439 |
| 2 | 164 | 1119 | 444 |
| 3 | 109 | 1155 | 387 |

## Program-wide A/B

Items 2 and 3 change every program. A local A/B script builds each program
with two stage roots (gcc -O2, the runtime linked as run.py links it),
checks that both give the same output, and runs the two interleaved on core 2.
The programs are bench/trees, bench/valenum `result` and `option`, a zlib
deflate and inflate of 1 MB (4 rounds), and bench/crypto/bench.m31 `sha1`
and `sha256` over 1 MiB. Times are wall seconds, median (min); B/A < 1
means B is faster.

Stage 0 against stage 3 (before the fix round below), 9 runs:

| program | A median s (min) | B median s (min) | B/A |
|---|---:|---:|---:|
| trees | 0.565 (0.553) | 0.522 (0.514) | 0.924 |
| valenum-result | 0.474 (0.472) | 0.473 (0.462) | 0.998 |
| valenum-option | 0.199 (0.189) | 0.194 (0.185) | 0.977 |
| zlib | 0.544 (0.530) | 0.539 (0.530) | 0.990 |
| sha1 | 0.457 (0.453) | 0.471 (0.457) | 1.029 |
| sha256 | 0.271 (0.270) | 0.269 (0.265) | 0.993 |

Per item, 7 runs. Item 1 touches only lib/encoding/json.m31 and one runtime
function, so it gets no A/B of its own.

Item 2 (stage 1 against stage 2):

| program | A median s (min) | B median s (min) | B/A |
|---|---:|---:|---:|
| trees | 0.580 (0.575) | 0.584 (0.566) | 1.008 |
| valenum-result | 0.498 (0.493) | 0.493 (0.493) | 0.991 |
| valenum-option | 0.210 (0.204) | 0.215 (0.210) | 1.024 |
| zlib | 0.570 (0.565) | 0.574 (0.555) | 1.008 |
| sha1 | 0.478 (0.473) | 0.478 (0.477) | 1.000 |
| sha256 | 0.281 (0.281) | 0.286 (0.280) | 1.019 |

Item 3 (stage 2 against stage 3):

| program | A median s (min) | B median s (min) | B/A |
|---|---:|---:|---:|
| trees | 0.595 (0.585) | 0.554 (0.538) | 0.931 |
| valenum-result | 0.503 (0.494) | 0.493 (0.484) | 0.981 |
| valenum-option | 0.215 (0.200) | 0.210 (0.205) | 0.976 |
| zlib | 0.574 (0.555) | 0.565 (0.554) | 0.984 |
| sha1 | 0.483 (0.472) | 0.488 (0.478) | 1.011 |
| sha256 | 0.286 (0.284) | 0.280 (0.276) | 0.980 |

Item 2's rows are within 2.4% either way, the spread of these runs; it
changes only `str` size reads and loops that read a `str` with `byte_at`.

sha1 is the one program that comes out slower over items 2-3: 1.000x and
1.011x per item, 1.029x in the 9-run pair, and 1.020x (min 1.011x) in a
separate 21-run interleaved re-run. This first write-up called that
code-placement noise. That was wrong: four independent runs agree, and
the verifier found the mechanism (next section). It is fixed in the fix
round below, where sha1 ends up 6% faster than stage 0, not slower.

## Item 5a, static functions: measured and dropped

Stage 3 against stage 4, 7 runs:

| program | A median s (min) | B median s (min) | B/A |
|---|---:|---:|---:|
| trees | 0.540 (0.534) | 0.550 (0.544) | 1.019 |
| valenum-result | 0.493 (0.487) | 0.139 (0.134) | 0.282 |
| valenum-option | 0.205 (0.200) | 0.124 (0.122) | 0.605 |
| zlib | 0.565 (0.559) | 0.560 (0.548) | 0.991 |
| sha1 | 0.493 (0.488) | 0.508 (0.502) | 1.031 |
| sha256 | 0.281 (0.280) | 0.291 (0.291) | 1.037 |

On JSON, 5a gave another 1.04x-1.08x on parse and changed stringify by
2% at most either way. The value-enum benchmarks were 1.7x and 3.6x faster.
But sha1 and sha256 were 2-5% slower, in three separate runs. To narrow it
down, each variant below was run 15 times interleaved with the others:

| variant | sha1 s | sha256 s |
|---|---:|---:|
| A: stage 3 (extern) | 0.428 | 0.250 |
| B: stage 4 (static) | 0.443 | 0.260 |
| A aligned (-falign-functions=64 -falign-loops=32 -falign-jumps=32) | 0.402 | 0.251 |
| B aligned | 0.428 | 0.255 |
| B with -fno-ipa-sra -fno-ipa-cp | 0.408 | 0.255 |

In a second session, run against A (0.488 / 0.276) and B (0.498 / 0.289):

| variant | sha1 s | sha256 s |
|---|---:|---:|
| B with `Hasher.block` extern again | 0.514 | 0.289 |
| B with `Hasher.block` noinline | 0.513 | 0.290 |

In a third session, run against A (0.499 / 0.285):

| variant | sha1 s | sha256 s |
|---|---:|---:|
| B with -fno-inline-functions-called-once | 0.529 | 0.291 |

Inlining `Hasher.block` into `run_blocks` once it is called only once is
not the cause, and alignment is not the cause either. The loss goes with
gcc's IPA-SRA and IPA-CP, which internal linkage switches on for these
functions. The only way to turn them off for one program is a C compiler
flag. The owner rule settles it: 5a is not part of this milestone. The patch is kept at
`.scratch/json/agents2/build-JF1/0001-Emit-the-program-s-functions-as-static.patch`
for a later attempt, for example `static` only where it measures faster,
or the IPA flags set in the build.

## Fix round: one-part join, the inline budget, and placement

A verifier found two problems in the stages above. Both are fixed.

**One-part join.** Stage 1 made `rt_str_join` of one part return that
part, retained. The joined str then shares its count with the list
element, so `send(ch, parts.join(sep))` while `parts` is alive trapped
with "value crossing a thread boundary is still referenced elsewhere".
399ae34 takes that back; corpus/core/982 covers it (it traps at 9ea2fdc).
No string in the five corpus files decodes to a single escape, which is
the only way json.m31's `escaped_string` joins one part, so JSON does not
see this change.

**sha1 was slower, not noisy.** With `rc_inc` and `rc_dec` inline, gcc's
inline budget ran out in large functions: the stage 3 crypto bench calls
`rt_bytes_get`, `rt_index_get`, `rt_index_set` and `rt_check_mutable` out
of line in sha1 and sha256 `run_blocks`, AES, chacha20 and field25519
(none at stage 0). 44878aa makes the rt.h element and size accessors
`always_inline` (`RT_ACCESSOR`) and declares `rt_chan_retain` and
`rt_chan_release` cold. `objdump` of the fix-round crypto bench: no call
to any of those accessors from any `fn_*`, and none in
`fn_sha1digest____Hasher___run_blocks` or `___block`.

Forcing the accessors inline was not enough on its own. Variants of the
same stage-3 emitted sha1 C, linked against different runtimes, 15
interleaved runs (median s, ratio to stage 0):

| runtime | sha1 | sha256 |
|---|---:|---:|
| stage 0 C and runtime | 0.494 (1.000) | 0.296 (1.000) |
| stage 3 | 0.503 (1.019) | 0.290 (0.982) |
| stage 3 + channel calls cold | 0.518 (1.049) | 0.292 (0.985) |
| accessors always_inline | 0.534 (1.081) | 0.296 (1.001) |
| accessors always_inline + channel calls cold (landed) | 0.469 (0.948) | 0.266 (0.899) |
| as landed + `rc_release_last` cold too (separate pass) | 0.529 (1.072) | - |

`rc_release_last` is not marked cold: freeing is common, and marking it
cold measured as slow as marking nothing.

**`bytes.utf8` placement.** The book-list `utf8` stage went from 118 to
172 us with byte-identical code for `rt_bytes_utf8`: the function had
moved to 32 bytes past a 64-byte boundary (stage 3 sat at 48 bytes past,
fast). With `-falign-functions=64` it was 117 us; `-Wa,-mbranches-within-32B-boundaries`
did not help (170/173 us). The fix round aligns `rt_bytes_utf8` to 64
bytes in rt.c. Book-list stages, 9 interleaved rounds, median us:

| build | utf8 | parse | stringify |
|---|---:|---:|---:|
| stage 3 | 118 | 1241 | 413 |
| fix round, before the alignment | 177 | 1179 | 403 |
| fix round (landed) | 120 | 1175 | 408 |

### Program-wide A/B, stage 0 against the fix round (21 runs)

| program | A median s (min) | B median s (min) | B/A median | B/A min |
|---|---:|---:|---:|---:|
| trees | 0.626 (0.601) | 0.580 (0.565) | 0.927 | 0.940 |
| valenum-result | 0.529 (0.520) | 0.526 (0.518) | 0.994 | 0.996 |
| valenum-option | 0.225 (0.211) | 0.234 (0.215) | 1.041 | 1.020 |
| zlib | 0.594 (0.581) | 0.574 (0.565) | 0.967 | 0.972 |
| sha1 | 0.500 (0.498) | 0.473 (0.468) | 0.947 | 0.941 |
| sha256 | 0.296 (0.291) | 0.271 (0.264) | 0.914 | 0.908 |

An earlier 21-run pass of the same pair (before the utf8 alignment):
trees 0.940, valenum-result 0.990, valenum-option 1.004 (min 1.025), zlib
0.971, sha1 0.939, sha256 0.912. A 41-run pass of the two valenum
programs: result 1.000, option 1.025 (min 1.048).

**valenum-option is placement, shown directly.** Its hot code is the
program's own `fn___main` and `fn_option____half`; no runtime function is
called in the loop. `fn___main` is the same machine code at stage 3 and
in the fix round; only its address moves (0x403ff0 against 0x404240),
because the runtime's cold section in front of it grew. Stage 3 linked
with nothing but 592 bytes of cold padding (`pad.c`), which puts
`fn___main` at the fix round's address, is as slow as the fix round
(31 interleaved runs, ratio to stage 0 by median): stage 3 0.975,
stage 3 + padding 1.024, fix round 1.022. Built with
`-falign-functions=64`, stage 0, stage 3 and the fix round are 0.954,
0.935 and 0.949. So the 2-4% is where the linker happens to put an
unchanged loop, and any runtime change that resizes the cold section
moves it, in either direction. It is listed here for the verifier.

### JSON, stage 3 against the fix round

run.py, m31 only, 7 reps, pin 2, alternating 3, fix, 3, fix (median
MB/s of the two rounds):

| file | parse from bytes, stage 3 | fix round | stringify, stage 3 | fix round |
|---|---:|---:|---:|---:|
| twitter | 92.4 / 94.9 | 95.6 / 95.4 | 96.1 / 97.7 | 97.8 / 97.9 |
| canada | 35.9 / 35.3 | 36.0 / 36.9 | 23.5 / 22.9 | 23.1 / 23.4 |
| citm_catalog | 118 / 118 | 116 / 116 | 155 / 156 | 159 / 159 |
| catalog | 107 / 108 | 110 / 110 | 287 / 291 | 287 / 287 |
| booklist | 114 / 115 | 119 / 119 | 383 / 388 | 390 / 393 |

citm_catalog parse is 2% lower in both rounds, inside the rep ranges
(112-118 against 115-120); every other parse cell is equal or higher. A
first, non-alternating run showed citm 8% lower; that was the
`bytes.utf8` placement above, fixed since. Against stage 0's run
(results/jf1-0.json, an earlier session on a slightly faster host), the
fix round parses from bytes 1.10x (canada) to 1.60x (booklist) faster.

## Checks on 9ea2fdc

- `gates.sh --quick`: 0 FAILED. `no C json helpers` is the expected XFAIL
  until J10. The reworded "runtime stays separate TU" gate passes. It also
  fails, as it should, when a `free(` is injected into rt.h's inline
  `rc_inc`.
- `scripts/run.sh`: 762 passed, 0 failed (gcc and clang at -O0 and -O2,
  -DRC_DEBUG, zero live objects at exit).
- `scripts/sanitize.sh` (ASan, UBSan): checked 293 programs.
- `tests/json/suite.sh`: y 95/95 accepted, n 188/188 rejected, 0 crashes.
- `tests/json/diff.py` against S/base/jsondrv (145cf9b), seed 1, n 5000,
  plus the corpus: 0 byte diffs, 0 error diffs. `--oracle python`: 0 value
  mismatches, 0 verdict mismatches.

## Checks on the fix round

- `gates.sh --quick` on 44878aa: 0 FAILED; `no C json helpers` is the
  expected XFAIL until J10.
- `scripts/run.sh` on the final tree: 763 passed, 0 failed (982 added).
- `scripts/sanitize.sh`: checked 294 programs.
- `tests/json/suite.sh`: y 95/95 accepted, n 188/188 rejected, 0 crashes.
- `tests/json/diff.py` against S/base/jsondrv (145cf9b), seed 1, n 5000,
  plus the corpus: 0 byte diffs, 0 error diffs. `--oracle python`: 0 value
  mismatches, 0 verdict mismatches.
- rt.c builds without warnings with gcc and clang, -O0 and -O2, with and
  without RT_HEAPWATCH, `-DRC_DEBUG -Wall -Wextra`.
