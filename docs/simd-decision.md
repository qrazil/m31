# SIMD: the decision

Decided **2026-12-13**. The owner asked for SIMD as a feature of the
language, not of C ("Defeats purpose of new language to use another with
it"), and answered the two open questions:

- **Lowering.** m31c lowers each vector operation to SSE2 or NEON (AVX2 only
  if J13 earns it) inline, inside the C it emits for each program. That is
  compiler output, the way every other construct already lowers. No
  hand-written C, `.h` or `.S` is added to `runtime/` or `lib/` for SIMD.
- **Visibility.** The type is public and documented in `docs/reference.md`
  as a **preview**: names and semantics may still change before 1.0.

This record holds the surface, the exact semantics (the scalar definition here
is the oracle every lowering is tested against), the lowerings, how a lowering
is chosen, what the spike measured, and what was rejected. The normative text
is `docs/reference.md` §3.11 and the §6.5a rows for the int bit methods.

---

## Decision

1. **One built-in value type, `simd8x16`**: sixteen lanes of one octet each.
   It is a type keyword like `str` and `bytes`, lowercase, with no type
   argument. Its name gives the lane width in bits and the lane count, so
   wider forms can follow without renaming it (see Future).
2. **Methods only.** It has no literal and no operator. A vector is made by
   `simd8x16.load`, `simd8x16.load_padded` or `simd8x16.splat`, combined with
   named methods, and leaves through `lane(i)` and `mask()`, both `int`.
3. **A value that lives only in locals, parameters and return values.** It
   cannot be a field, an element of any collection, a type argument, a
   capture, a spawn argument or a module constant. Anywhere else it is a
   compile error that names the rule.
4. **Lanes are octets, compared unsigned.** A lane read back is an `int` from
   0 to 255, the way a `bytes` element is (§3.10). There is still no byte
   type.
5. **Three int methods join §6.5a**: `count_ones()`, `trailing_zeros()` and
   `leading_zeros()`, over the 64-bit pattern. They turn a `mask()` into
   positions. Nothing else is added to `int`.
6. **Lowering by the compiler, chosen when the program's C is compiled**:
   SSE2 on x86-64, NEON on aarch64, and a portable 64-bit-word lowering
   everywhere else and under `-DM31_SIMD_SCALAR`. There is no run-time
   dispatch in v1.

## Surface

```c
// Bit i of the result is set when byte at + i of text is a double quote.
int quote_bits(str text, int at) {
    const simd8x16 block = simd8x16.load(text, at);
    return block.equal(simd8x16.splat('"')).mask();
}
```

| | |
|---|---|
| `simd8x16.load(data, at)` | lanes `data[at] .. data[at + 15]`; `data` is a `str` or a `bytes` |
| `simd8x16.load_padded(data, at, fill)` | the bytes from `at` that exist, then `fill` in the lanes past the end |
| `simd8x16.splat(value)` | every lane `value` |
| `v.lane(index)` | lane `index`, an `int` 0..255 |
| `a.equal(b)` | per lane: 255 where the lanes are equal, else 0 |
| `a.less_than(b)` | per lane: 255 where `a`'s lane is below `b`'s, **unsigned**, else 0 |
| `a.and(b)`, `a.or(b)`, `a.xor(b)` | per lane, bitwise |
| `a.and_not(b)` | per lane `a & ~b` |
| `v.not()` | per lane `~v`, within the octet |
| `v.mask()` | an `int` 0..65535: bit `i` is the top bit of lane `i` |
| `n.count_ones()`, `n.trailing_zeros()`, `n.leading_zeros()` | on `int`, over the 64-bit pattern (§6.5a) |

The static forms follow the rule §6.5a gives `float.from_bits`: the result
type is what varies, so the constructor is a static method on the target
type, like `str.from_chars`. Everything else dispatches on its receiver.

There is no `greater_than`: `b.less_than(a)` says it. Signed comparison,
`!=`, and lane-wise `<=` are each one more method on the ones above, written
in m31 when a program needs them.

The names are whole words. None of them is in the abbreviation table of
`src/tools/lint.rs`, and `and`, `or`, `not` and `xor` are method names, not
keywords (§1.4).

### `bytes.extend_str(text, from, to)` (J10)

A general builtin added so `json.stringify` can be written in m31 without a
copy per run of text: the only other ways from a `str` into a `bytes` were
`to_bytes()`, which allocates, and one `push` per octet. It is not JSON's:
any text builder wants it. No no-validate `bytes` to `str` conversion was
added; `utf8()` skips ASCII eight octets at a time instead.

## Semantics

This is the definition. Each lowering is tested against it, lane by lane, and
the test-only reference lowering (`M31_SIMD_REFERENCE`, below) is these
sentences written as C loops.

**Value.** A `simd8x16` is sixteen octets, lane 0 first. It is a value type
like `int` (§3.1): assignment copies, there is nothing to count and nothing
to free, and a `const` binding of one is legal and changes nothing. No
implicit conversion exists to or from any other type, and there is no
explicit one either. `==`, `<`, `+` and the bit operators are refused on it,
naming the methods. `print(v)` and `str(v)` are refused like `print(b)` on a
`bytes`, naming `lane()` and `mask()`. A vector has no single text form, and
choosing one would freeze a guess.

**Loads.** `load(data, at)` traps (`simd load out of range`) unless
`0 <= at` and `at + 16 <= data.size()`. The check is written so that it cannot
overflow: `size >= 16 && at <= size - 16`. `load_padded(data, at, fill)` traps
unless `0 <= at <= data.size()`. Lane `i` is `data[at + i]` when
`at + i < data.size()`, else `fill`. It never reads a byte past the end, so a
loop can take the last partial block without a second code path. A `str`
loads its UTF-8 octets, the octets `byte_at` gives. Loading never changes
`data`, so a frozen or immortal `str` or `bytes` loads like any other.

**Lane values.** `splat(value)` and the `fill` of `load_padded` trap
(`simd lane value out of range 0..255`) outside 0..255, for the reason a
`bytes` store traps there (§3.10): 256 silently becoming 0 is a wrong answer
in exactly the code least able to notice. A constant outside the range is a
compile error, as it is for a `bytes` literal.

**Lane index.** `lane(index)` traps (`simd lane index out of range 0..15`)
outside 0..15, as any index does.

**Comparisons.** `equal` and `less_than` give 255 or 0 per lane, so their
results combine with `and`, `or` and `and_not` and feed `mask()` directly.
`less_than` compares the lanes as unsigned octets, 0 to 255, because the lanes
read back as 0..255. A signed comparison would make `lane()` and `less_than`
disagree about the same value.

**Bitwise.** `and`, `or`, `xor`, `and_not` (`a & ~b`) and `not` act on each
octet. Nothing traps and nothing carries between lanes.

**mask().** Bit `i` of the result is bit 7 of lane `i`. Bits 16 to 63 are
zero, so the result is never negative. The order is fixed: lane 0 is the
lowest bit on every architecture and under every lowering. The lowerings
follow it, not the other way round.

**Bit methods on int.** `count_ones()` is the number of set bits in the 64-bit
pattern (`(-1).count_ones()` is 64). `trailing_zeros()` and `leading_zeros()`
count zero bits from the bottom and from the top. Both are 64 for 0, never
undefined, unlike C's builtins. `INT_MIN.trailing_zeros()` is 63, and
`(1 << 62).leading_zeros()` is 1. They take no argument and never trap. Like
the wrapping methods, they exist because the language cannot write them at
speed. A loop over 64 bits is correct but it is the cost a `mask()` exists to
avoid.

**Where a vector may live.** The value is local only: a local, a parameter or
a return value. This keeps a new IR type out of the refcounting, layout,
`clone`, channel and `Map` code. A vector never sits inside an object, so no
object ever needs a 16-byte aligned slot and no destructor or move rule has
to learn about it. A program that wants to keep sixteen octets stores
`mask()` or the octets themselves.

### Consistency with the language's laws

| law | how this fits |
|---|---|
| §3.1: one integer type, no implicit conversion | lanes enter and leave as `int`, checked against 0..255; there is no conversion of any kind |
| §3.10: a byte is an `int` 0..255, out of range traps | the same range, the same trap, the same "a constant outside the range is a compile error" |
| §6.2: no operator on a built-in type changes meaning, no new operator | `simd8x16` has no operators at all |
| §6.5a: a number's methods are the ones the language cannot write itself | the three bit methods; the vector ops are a type, not number methods |
| §9: no unsigned or sized integer types | no `u8` appears: the lane is a position in a vector, read and written as `int` |
| `docs/stdlib-seam.md`: `lib/` is m31, `prim` only for the operating system | no `prim`; the ops are language operations the compiler lowers, like `str.byte_at` |
| `docs/module-state-decision.md`: no mutable module state | v1 keeps no state; J13's dispatch, if kept, reuses the existing runtime word (`rt_k_cache_*`, ffi-decision.md) and adds none |
| `docs/ffi-decision.md`: the emitted C naturally contains C | the prelude is emitted C, per program, only when the program uses `simd8x16` |

## Lowerings

The compiler emits a **prelude** into the program's C, after `rt.h` and only
when the program uses `simd8x16`, so a program without one emits byte-for-byte
what it emits today. Each operation becomes a call of a `static inline`
helper named `m31_simd8x16_<method>`. A `#if` chain in the prelude selects
one lowering per build:

| macro | selected when | representation |
|---|---|---|
| `M31_SIMD_SSE2` | x86-64 with `__SSE2__` (every x86-64), and not `M31_SIMD_SCALAR` | `__m128i`, `<emmintrin.h>` |
| `M31_SIMD_NEON` | aarch64 with `__ARM_NEON` (every aarch64), and not `M31_SIMD_SCALAR` | `uint8x16_t`, `<arm_neon.h>` |
| `M31_SIMD_WORDS` | every other target, or `-DM31_SIMD_SCALAR` | a 16-octet struct, operated on as two 64-bit words |
| `M31_SIMD_LANES` | only `-DM31_SIMD_REFERENCE`: test harnesses | the same struct, one lane at a time: the semantics above, literally |

| op | SSE2 | NEON | words |
|---|---|---|---|
| `load` | check, `_mm_loadu_si128` | check, `vld1q_u8` | check, `memcpy` 16 |
| `load_padded` | full block: as `load`; tail: fill a 16-byte stack copy | same, `vld1q_u8` | same |
| `splat` | check, `_mm_set1_epi8` | check, `vdupq_n_u8` | check, `value * 0x0101..01` |
| `lane` | check, store to 16 bytes, index | check, `vst1q_u8`, index | check, index |
| `equal` | `_mm_cmpeq_epi8` | `vceqq_u8` | xor, then the exact zero-byte test `~(((x & 0x7f..) + 0x7f..) \| x) & 0x80..`, widened |
| `less_than` | xor both with `0x80`, `_mm_cmplt_epi8` | `vcltq_u8` | top bits decide when they differ; else the low seven bits through `(a \| 0x80..) - (b & 0x7f..)`, which cannot borrow across lanes |
| `and`, `or`, `xor` | `_mm_and/or/xor_si128` | `vandq/vorrq/veorq_u8` | per word |
| `and_not` | `_mm_andnot_si128(b, a)` (the intrinsic negates its **first** operand) | `vbicq_u8(a, b)` | `a & ~b` per word |
| `not` | xor with all ones | `vmvnq_u8` | `~` per word |
| `mask` | `_mm_movemask_epi8` | `cmlt #0`, and with lane weights `1, 2, .. 128` twice, `addv` per half | top bits, `>> 7`, times `0x0102040810204080`, top byte, per word (little-endian; the lane loop on big-endian) |

Rules the spike fixed:

- **`static inline __attribute__((unused))`, not `always_inline`.** The
  prelude sits in the program's `.c` file, not in a header, so clang's
  `-Wunused-function` reports every helper a program does not call. That
  failed `-Werror` on clang 18 at `-O0` and `-O2`. The attribute is
  deterministic and keeps the prelude text the same for every program. Plain
  `inline` is enough: gcc 14 and clang 18 inline every helper at `-O2`.
  `always_inline` buys nothing and is the attribute that turns a target
  mismatch into a hard error under a J13 clone.
- **Vectors pass by value through the helpers.** 128-bit vectors are in the
  base ABI of both architectures, so there is no `-Wpsabi` at `-O0`. A 256-bit
  type never crosses a function boundary outside its `target("avx2")` clone.
- **Traps stay out of line.** A check is a compare and a branch to the
  existing cold `rt_trap`. A constant `splat` folds its check away, and the
  compiler hoists the `str`/`bytes` data pointer and size out of a loop the
  way `rt_bytes_get_at` already does.
- **The portable lowering is 64-bit words, not lane loops.** Lane loops ran
  the spike's classifier at 93 to 231 MB/s, below the current Value parse.
  Words ran it at 474 to 481 MB/s with gcc and 614 to 621 with clang. The lane loops stay as the reference
  lowering, which the equivalence gate (J9) compares every other lowering
  with.
- **Unaligned loads everywhere.** `at` is any index, and `loadu` and `vld1q`
  cost the same as aligned loads on every core this targets.

`m31c --print-simd-prelude` (hidden, J8) prints the prelude so test harnesses
compile the compiler's real output, not a copy of it.

## Dispatch

**v1 has none at run time.** The lowering is chosen when the emitted C is
compiled, by the `#if` chain above. Every x86-64 CPU has SSE2 and every aarch64
CPU has NEON (Advanced SIMD is mandatory in ARMv8-A), so the default build
needs no detection and runs on every CPU the toolchains target. riscv64 and
anything else take the words lowering. The emitted C does not change between
lowerings, so emission stays byte-reproducible. `--simd=scalar` (build.sh,
suite.sh, diff.py, run.py) passes `-DM31_SIMD_SCALAR` to the C compiler. No
environment variable exists in v1.

**If J13 is kept** (AVX2, `simd8x32`, `lookup`): each function that uses the
32-lane type is emitted twice, an `avx2,bmi,bmi2,popcnt,lzcnt` target clone
and a baseline clone (32 lanes as two 16-lane halves). One selection is made
per function, at its first call, from a feature level computed in m31 by
`lib/__cpu.m31` with the existing `rt_k_cpuid` and cached in the existing
`rt_k_cache_*` word that crypto feature detection already uses. There is never
a per-op branch on a CPU feature. `M31_SIMD=off` forces the baseline clone,
read the way `M31_CRYPTO_ACCEL` is. No C is added for any of it.

## Spike verdict

The spike (`$S/spike`, throwaway, not committed) imitates the planned prelude
exactly: `prelude.c` is the text above with the four lowerings.

**Warning-free.** `prelude.c` compiles with
`-Wall -Wextra -Werror -ffp-contract=off -c` under gcc 14.2.1 and clang 18.1.8
at `-O0` and `-O2`, for the native lowering, `-DM31_SIMD_SCALAR` and
`-DM31_SIMD_REFERENCE`. It also compiles freestanding for
`aarch64-linux-gnu`, and with `-fsyntax-only` for `arm64-apple-macos` and
`riscv64-linux-gnu`. The first draft failed on clang: every unused helper was
an error under `-Wunused-function`. That failure is why the helpers carry the
`unused` attribute.

**Equivalence.** Each candidate lowering was compared with the lane-at-a-time
reference over 1e5 random vectors per operation, about half of the bytes drawn
from the edges (0, 1, 0x1f, 0x20, 0x7f, 0x80, 0x81, 0xfe, 0xff, `"`, `\`).
Every quarter of the pairs shares half its lanes, so `equal` and `less_than`
see equal lanes. The harness is freestanding clang plus `rust-lld`, the
`runtime/tests/ffi_test.sh` pattern. SSE2 and words ran natively on x86-64.
NEON and words ran under `qemu-aarch64-static -cpu max`. Every op on every
lowering, at `-O0` and `-O2`, gave **0 diffs**. A deliberate mutation
(swapped `vbicq_u8` and `vcltq_u8` operands) gave 100000 diffs on each of the
two ops, so the harness can fail.

**Speed.** Measured with `heavy --mem 1G -- taskset -c 2 ./bench <5 files>`,
MB/s, median of 7 reps (at least 40 ms each), gcc 14 `-O2`. The checksums of
every classifier agreed on every file.

The classifier is JSON stage 1 as m31 would write it. For each 64-byte block
it does four 16-lane loads, then `equal` chains for the quote, the backslash,
6 structurals and 4 whitespace bytes, and `less_than(splat(0x20))` for
controls. The results become five 64-bit masks. The AVX2 column is the same
work as a hand-written 32-lane `target("avx2")` function, as a J13 clone would
be.

| file | SSE2 classify | words classify | AVX2 classify | AVX2 / SSE2 | `str.byte_at` call loop | inline loop | inline / call |
|---|---|---|---|---|---|---|---|
| twitter | 1948 | 477 | 5213 | 2.68x | 340 | 819 | 2.41x |
| citm_catalog | 1952 | 476 | 5169 | 2.65x | 363 | 1036 | 2.86x |
| canada | 1971 | 474 | 5170 | 2.62x | 393 | 1123 | 2.86x |
| catalog | 1972 | 481 | 5622 | 2.85x | 356 | 1059 | 2.98x |
| booklist | 1980 | 477 | 5596 | 2.83x | 387 | 1051 | 2.72x |

The same with clang 18 `-O2`:

| file | SSE2 classify | words classify | AVX2 classify | AVX2 / SSE2 | `str.byte_at` call loop | inline loop | inline / call |
|---|---|---|---|---|---|---|---|
| twitter | 2503 | 614 | 7141 | 2.85x | 493 | 1069 | 2.17x |
| citm_catalog | 2510 | 621 | 7133 | 2.84x | 481 | 1344 | 2.80x |
| canada | 2507 | 621 | 7171 | 2.86x | 566 | 1960 | 3.46x |
| catalog | 2525 | 621 | 7912 | 3.13x | 480 | 1133 | 2.36x |
| booklist | 2541 | 621 | 8092 | 3.18x | 448 | 1064 | 2.37x |

The byte loop is the m31 loop `while (i < n) { if (s.byte_at(i) == 34) { .. } i = i + 1; }`
with the emitted overflow checks. "call" uses `rt_str_byte_at` as `rt.c` has
it today, in a separate translation unit. "inline" uses a `static inline`
with the data pointer and length hoisted, like `rt_bytes_get_at`, and keeps
the bounds trap.

**mask() cost**, one load and one `mask()` per 16 bytes, gcc: SSE2 about
25,900 MB/s against about 14,200 for words. That is under 1 ns per mask for
both. By instruction count (clang `-O2`, the helper alone): SSE2 is 1
instruction (`pmovmskb`). NEON is 10: `cmlt`, the weight load (`adrp`,
`ldr`), `and`, `ext`, two `addv`, two `fmov` and a `bfi`. After `equal`, clang folds the `cmlt` away.
The `shrn` narrowing is 2 instructions but gives a 64-bit nibble mask that
equals the defined `mask()` only when every lane is 0 or 255. It is not used
for `mask()`. A later `nibble_mask()` could expose it if stage 1 needs it.
NEON timing under qemu is not meaningful and was not taken. Hosted aarch64
numbers wait for CI.

**Verdict: go, with the revised lowering above** (the `unused` attribute, the
words lowering as the portable one, and the lane loops kept as the test-only
reference). Two predictions follow:

- **J7 is worth doing first.** The inline `str.byte_at` is 2.2x to 3.5x faster
  on the loop the current parser is made of, with no SIMD at all. That is the
  owner's "good speed without SIMD" lever.
- **J13 is predicted to run** (stage-1 gain 2.6x to 3.2x, well over the 1.25x
  threshold). It is **likely kept** for json.Doc, where stage 1 is a large share
  of open time. The keep or drop decision still rests on J13's end-to-end
  ">= 10% on 3 of 4 bar files" measurement. Part of the 2.6x is the
  hand-written AVX2 loop having no per-load checks, which the emitted SSE2
  loop has, so the end-to-end gain will be smaller.

## Rejected alternatives

- **Sized u8/u32 scalar types (§9).** A `u8` lane type would need a second
  integer type, conversions both ways and new overflow rules. §9 refuses
  unsigned and sized integer types on purpose, and §3.10 already settled that
  a byte is an `int` from 0 to 255. Lanes are read and written as `int`
  checked against that range, so no new scalar type is needed.
- **Operator overloading.** `a == b` producing a vector, `a & b` and `~a`
  would reuse operators whose meaning is fixed: `==` gives a `bool` (§6.2,
  and `eq` is reserved with that signature) and the bit operators apply to
  `int` only (§6.1). §9 refuses "changing an operator on a built-in type".
  Named methods are also what the stage-1 code reads best as: `equal`, `mask`.
- **Generic `Vec<T,N>`.** It needs const generics and a lane-type parameter.
  The language has neither (§3.8: no constraints, no value parameters), and
  monomorphisation would have to learn layout and alignment for a type that
  must never reach the heap. One concrete type is the minimum that does the
  job (YAGNI). Further shapes get their own names (Future).
- **Runtime C kernels.** A `rt_simd_*` or `rt_json_scan` in `runtime/rt.c` is
  exactly the C-in-m31 the owner ruled out, and a call per block would cost
  the inlining that makes a 16-byte op worth doing.
- **`prim "c"` asm per op.** An assembly kernel per operation through
  `prim "c"` (`docs/ffi-decision.md`) keeps C out but costs a real call, a
  span check and a blocking-wrap decision per 16 bytes. The ops could not
  inline or keep vectors in registers. It also makes SIMD a library, not a
  language feature, and only `lib/` may use `prim`. It stays the right tool
  for whole kernels such as AES, not for single instructions.
- **Lookup on SSE2 in v1.** A 16-entry table lookup (`pshufb`) needs SSSE3.
  Emulating it on SSE2 costs about 16 compares per op, slower than the
  compare chains JSON needs anyway. The v1 baseline must run on every x86-64,
  so `lookup` (index >= 16 gives 0) waits for J13. There it is `pshufb` in
  the AVX2 clone, `tbl` on NEON and a loop elsewhere.
- **clmul/pdep.** Carry-less multiply for the string-mask prefix-xor and
  `pdep`/`pext` are not added. Prefix-xor is six shift-xor steps on an `int`
  (`<<` discards and does not trap, reference §6.1). The odd-backslash carry
  uses `wrapping_add`. A logical shift is the documented mask. Each would be
  a narrow method with no scalar meaning a reader knows, and `pdep` is very
  slow on AMD Zen 1 and 2.
- **Per-op runtime branching.** Checking a CPU feature inside each helper
  (`if (have_avx2) .. else ..`) puts a branch and a load in every 16-byte op
  and stops the compiler from keeping vectors in registers. Selection is made
  at compile time (v1) or once per function (J13), never per op.
- **simd values in containers.** Allowing `List<simd8x16>`, fields or captures
  would need a refcounted 16-byte aligned element kind, a `clone`, channel
  move and `Map` story, and a layout change in every collection, for no use
  JSON or any known program has. Locals, parameters and returns are enough.
  The restriction can be lifted later without breaking a program (Future).

## Future

- **`simd32x4`, `simd64x2`** are reserved by name for 32- and 64-bit lanes.
  They are not built: JSON needs only octets.
- **`simd8x32` and `lookup`** were built (J13, f12cd9c) and reverted. The AVX2
  stage 1 ran, but end to end it gained at most 5% on json.Doc parse over the
  SSE2 baseline (`bench/json/results/j13.md`), short of the 10% on 3 of 4 bar
  files needed to keep a second clone of every function that uses the type, a
  CPUID dispatch and a new module. Revisit when stage 2 is cheap enough for
  stage 1 to show, or when a user needs the 32-lane type or `lookup`; that
  commit is the start. Until then the "If J13 is kept" paragraph under
  Dispatch is a design only.
- **A store** (`v.store(b, at)` into a `bytes`) waits for a user. Stringify's
  escape scan only reads.
- **Lane shifts and byte shuffles** (`shift_lanes`, `interleave`) wait for a
  use beyond JSON.
- **`nibble_mask()`** (NEON `shrn`, 64 bits for 16 lanes) if stage 1 on
  aarch64 shows `mask()` in a profile.
- **AVX-512 and RISC-V V** are later clones under the J13 dispatch rule. Until
  then riscv64 uses the words lowering.
- **Lifting the storage restriction** (fields, `List<simd8x16>`) needs a
  layout and refcount design first. It is additive.
- **Hosted aarch64 and macOS arm64 runs** wait for CI after a push. Here they
  are qemu-user (Linux) and compile-only (Darwin).
- **Leaving preview.** The surface freezes when a release says so, after JSON
  and one more user have exercised it.
