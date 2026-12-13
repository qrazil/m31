# Standard library round-out for 0.15.0 — the decision

Written before any code, like `docs/stdlib-decision.md` and
`docs/text-decision.md`. It freezes the public surface that 0.15.0 adds to
`io`, `math`, `text` and `text.unicode`, so the milestones that build it
implement an API rather than invent one. The question was: **what does a
typical program — a CLI tool, a data-munging script, numeric code, a report
— still have to write for itself, or go without, when it has only these
modules?**

The method: list what Go (`math`, `strconv`, `strings`, `bufio`, `fmt`, `os`,
`io`) and Python (`math`, `str` and the format spec, `textwrap`, `io`, the
built-ins) offer for the same jobs, one row per item, and settle every row.

| Decision | Meaning |
|---|---|
| **built-in** | the language already answers it (docs/reference.md cited) |
| **exists** | a library function already answers it (file:line cited) |
| **add** | 0.15.0 adds it, with the signature given; the row cites the reference.md lines that show it is absent |
| **reject** | not added; the signature column gives the reason, or the line of `lib/text.m31:21-68` (the "NOT here" block; plan.json calls it 21-79) that already gives it |
| **deferred-needs-builtin** | worth having, but only as a built-in on a collection or `str`, which is outside this release |

Source of truth for scope: `.north-star/stdlib-round-out/plan.json`
(assumptions and the owner's answers). This document may trim that scope, not
extend it. Rows found later (milestone M9 writes the end-to-end programs from
`m31c -doc` output alone) are added here, in the table they belong to.

---

## 1. Decisions taken by the owner

Quoted from the owner's answers (plan.json, `answers`):

- **Q1, constants — B.** "lint-legal names only: TAU, HALF_TAU, EULER. NO
  lint exception, src/tools/lint.rs and docs/naming-decision.md untouched."
  There is no `PI` and no `E`, not now and not as a later lint exception
  (that exception is listed as NOT approved). The stub in §6 has neither.
- **Q2, built-ins — A.** "both built-ins x.to_fixed(places) lowered into
  lib/__floatfmt.m31 and s.index_of(sub, from: i). Approved."
- **Q3, text layout — A.** "unicode.pad(s, columns, align) and
  unicode.wrap(s, columns) in text.unicode, plus text digit grouping.
  Approved."
- **Q4, io — A.** "io.Writer (buffered, flush() -> Result, flush on close,
  ordered with print via __out_flush) plus io.put(s). Approved."
- Approved: "Q2-Q4 defaults incl. reversals of text NOT-here and io
  no-buffering stances."
- NOT approved, and binding on every milestone: editing `gates.sh` (checkers
  ship as standalone scripts under `tests/`); a `PI`/`E` lint exception;
  push, PR or merge; **any new prim, C or runtime code for math** (stop and
  report options instead); touching `feat/m31-fixes`, `feat/json-fast`,
  `m31-wt/json` or `~/homelab/claude_bridge/workspace/lang`.

### Planned edits to recorded stances

These reverse or amend text that is in the tree today. Each edit names the
new home and the release, and keeps the rest of the paragraph's reasoning.

**`lib/text.m31` NOT-here block (lines 21-68), milestone M7:**

| Item | Today | Edit |
|---|---|---|
| `index_of_from(s, needle, at)` (lines 30-38) | rejected; "the honest form is a built-in `s.index_of(sub, from: i)`" | **reversed by Q2**: rewrite to say the built-in exists since 0.15.0 (reference §6.5), keep the paragraph on why a library version would be quadratic |
| `center(s, width)`, `wrap(s, width)` (lines 55-60) | rejected: width is terminal cells, which `unicode` owns | **reversed by Q3, in the place the paragraph itself named**: say they are `unicode.pad(s, columns, Align.Center)` and `unicode.wrap(s, columns)` since 0.15.0 |
| `replace_first` (26-28), `count` (40-42), `trim_chars` (44-47), `title`/`capitalize` (49-53), `parse_int(s, base:)`/`parse_float` reason (62-68) | rejected | **unchanged**, word for word |

The `text.m31` API header (lines 4-13) gains the `group_digits` line; the
`pad_left` docstring's closing promise ("it will still be the code point
answer, next to a `unicode` one that counts cells", lines 335-337) gets the
name of that one: `unicode.pad`.

**`lib/io.m31`, milestone M8:**

| Place | Today | Edit |
|---|---|---|
| `Stream` docstring, "One interface, not `Reader` and `Writer`" (line 153) | no `Writer` type | add one sentence: `io.Writer` is not the write half of `Stream`; it is a buffer in front of any `Stream`, and `Stream` stays one interface |
| `File` docstring, "Writes are not [buffered] … there is no `flush` to forget" (lines 220-223) | unbuffered by design | **reversed by Q4 only as an opt-in**: `File` stays unbuffered and gets no `flush`; buffering is `io.writer(f)`, which has the `flush` and says so |
| API header (lines 4-32) | | new lines at the **end** of the header, and the code in a new trailing section, so no hunk overlaps `feat/m31-fixes` (which adds `File.sync` mid-file) |

**Docs, milestone M11:** `docs/roadmap.md:232` ("Next: `io`, then `math`,
then `text`") and `docs/stdlib-decision.md:114` (`math` as "mostly
one-liners over C") are rewritten to say what is true after 0.15.0.

---

## 2. Rules every added item follows

1. **Names pass `m31c -lint` in its default mode** (the mode `gates.sh` runs
   on `lib`): snake_case functions of three or more characters, no word from
   the abbreviation table (`src/tools/lint.rs:101-146`), SCREAMING
   constants, PascalCase types and variants. Proven on a stub (§6).
2. **int and float get distinct names**, after `abs`/`fabs` and
   `min`/`fmin` (`lib/math.m31:490-535`): `clamp`/`fclamp`. No overloading
   exists to do otherwise (reference §6.6).
3. **A caller's bug traps; the world's failure is a `Result`**
   (`docs/errors-decision.md:53`, reference §6.6 on `trap`). A negative width,
   a two-character fill, `low > high`, a negative exponent, a write after
   `close()` are bugs and trap. A failed write to a file is the world and is
   an `io.Error`.
4. **Math follows C99 Annex F, not Python's exceptions.** A domain error is
   NaN and a pole is an infinity, as the existing `sqrt(-1.0)` and
   `log(0.0)` already are (`lib/math.m31:112-118`, 260). Python raises
   `ValueError` there; oracles compute the C answer.
5. **Pure m31 in `lib/math.m31`**: no `prim`, no C, no libm
   (`docs/stdlib-seam.md` §5, line 252; `lib/math.m31:1-21`). If a bound
   below cannot be met that way, the milestone stops and reports options.
6. **One way to do a thing.** No second spelling of a built-in or of an
   existing function; a reject row names the spelling that already works.
7. **Parameters**: mandatory ones are positional, optional ones are named
   (reference.md:1391). A default may be a module's own enum variant —
   precedent `io.open(path, Mode mode = Mode.Read, …)` at `lib/io.m31:671`,
   rule at reference.md:1378-1389.
8. **No new module files**: `src/resolve/stdlib.rs`, the README's module
   count and user module names are untouched.

---

## 3. `math`

Go `math`, Python `math`. "m31 today" cites `lib/math.m31` (lm) or
docs/reference.md (ref). Every **add** is absent from the language: reference
§6.5a (lines 2276-2285) lists the only number methods (`to_str`, the three
`wrapping_*`, `to_bits`, `float.from_bits`) and says "Everything else a number
might answer is a library's job"; §6.6 (lines 2312-2319) lists the only
built-in functions, none numeric.

| go | python | m31 today | decision | signature | test dir |
|---|---|---|---|---|---|
| `math.Pi` | `math.pi` | absent (ref 2276-2285) | add (Q1=B) | `pub const float HALF_TAU = 3.141592653589793` | corpus/modules/stdlib-math-int |
| — | `math.tau` | absent (ref 2276-2285) | add | `pub const float TAU = 6.283185307179586` | corpus/modules/stdlib-math-int |
| `math.E` | `math.e` | absent (ref 2276-2285) | add (Q1=B) | `pub const float EULER = 2.718281828459045` (Euler's number e, not the Euler–Mascheroni γ; the docstring says so) | corpus/modules/stdlib-math-int |
| `math.Sin` | `math.sin` | absent (ref 2276-2285) | add | `pub float sin(float x)` | corpus/modules/stdlib-math-trig, tests/math |
| `math.Cos` | `math.cos` | absent (ref 2276-2285) | add | `pub float cos(float x)` | corpus/modules/stdlib-math-trig, tests/math |
| `math.Tan` | `math.tan` | absent (ref 2276-2285) | add | `pub float tan(float x)` | corpus/modules/stdlib-math-trig, tests/math |
| `math.Asin` | `math.asin` | absent (ref 2276-2285) | add | `pub float asin(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Acos` | `math.acos` | absent (ref 2276-2285) | add | `pub float acos(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Atan` | `math.atan` | absent (ref 2276-2285) | add | `pub float atan(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Atan2` | `math.atan2` | absent (ref 2276-2285) | add | `pub float atan2(float y, float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Sinh` | `math.sinh` | absent (ref 2276-2285) | add | `pub float sinh(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Cosh` | `math.cosh` | absent (ref 2276-2285) | add | `pub float cosh(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Tanh` | `math.tanh` | absent (ref 2276-2285) | add | `pub float tanh(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Log2` | `math.log2` | absent (ref 2276-2285) | add | `pub float log2(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Log10` | `math.log10` | absent (ref 2276-2285) | add | `pub float log10(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Log1p` | `math.log1p` | absent (ref 2276-2285) | add | `pub float log1p(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Expm1` | `math.expm1` | absent (ref 2276-2285) | add | `pub float expm1(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Cbrt` | `math.cbrt` | absent (ref 2276-2285) | add | `pub float cbrt(float x)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Hypot` | `math.hypot` (2 args) | absent (ref 2276-2285) | add | `pub float hypot(float x, float y)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Mod` | `math.fmod` | absent; `%` is int only (ref 2276-2285) | add | `pub float fmod(float x, float divisor)` | corpus/modules/stdlib-math-more, tests/math |
| `math.Copysign` | `math.copysign` | absent (ref 2276-2285) | add | `pub float copysign(float x, float sign)` | corpus/modules/stdlib-math-more, tests/math |
| — | `math.degrees` | absent (ref 2276-2285) | add | `pub float to_degrees(float radians)` | corpus/modules/stdlib-math-more |
| — | `math.radians` | absent (ref 2276-2285) | add | `pub float to_radians(float degrees)` | corpus/modules/stdlib-math-more |
| — | `math.gcd` | absent (ref 2276-2285) | add | `pub int gcd(int first, int second)` | corpus/modules/stdlib-math-int |
| — | `math.lcm` | absent (ref 2276-2285) | add | `pub int lcm(int first, int second)` | corpus/modules/stdlib-math-int |
| `min(max(v, lo), hi)` | `min(max(v, lo), hi)` | absent (ref 2276-2285) | add | `pub int clamp(int value, int low, int high)` | corpus/modules/stdlib-math-int, corpus/traps |
| same, float | same, float | absent (ref 2276-2285) | add | `pub float fclamp(float value, float low, float high)` | corpus/modules/stdlib-math-int, corpus/traps |
| — | `pow(int, int)` / `**` | absent (ref 2276-2285); `math.pow` is float only (lm:302) | add | `pub int int_pow(int base, int exponent)` | corpus/modules/stdlib-math-int, corpus/traps |
| `math.Sqrt`, `Floor`, `Ceil`, `Trunc`, `Round` | `math.sqrt`, `floor`, `ceil`, `trunc` | lm:53-112 | exists | `sqrt`, `floor`, `ceil`, `trunc`, `round` | corpus/modules/stdlib-math |
| `math.Exp`, `Log`, `Pow` | `math.exp`, `log`, `pow` | lm:205, 260, 302 | exists | `exp`, `log`, `pow` (bounds unchanged) | corpus/modules/stdlib-math, corpus/core/866-math-pow-special.m31 |
| `math.Abs`, `Min`, `Max` | `abs`, `min`, `max` | lm:490-535 | exists | `abs`/`fabs`, `min`/`fmin`, `max`/`fmax` | corpus/modules/stdlib-math |
| `math.NaN`, `Inf`, `IsNaN` | `math.nan`, `inf`, `isnan`, `isfinite` | lm:24-43 | exists | `nan()`, `inf()`, `is_nan`, `is_finite` | corpus/modules/stdlib-math |
| `math.IsInf` | `math.isinf` | | reject | `!is_finite(x) && !is_nan(x)`; a third predicate over the same two answers is a second spelling | — |
| `math.Float64bits`, `Float64frombits` | `struct.pack` | ref 2280-2281 | built-in | `f.to_bits()`, `float.from_bits(n)` | corpus/core |
| `math.Signbit` | `math.copysign(1, x) < 0` | ref 2280 | built-in | `x.to_bits() < 0` (ref 2296-2299 says this is the way to tell the zeros apart) | — |
| `math.Frexp`, `Ldexp` | `math.frexp`, `ldexp` | ref 2280-2281 | reject | `to_bits`/`from_bits` reach the exponent field directly; plan assumption | — |
| `math.Nextafter`, `math.ulp` | `math.nextafter`, `ulp` | ref 2280-2281 | reject | `float.from_bits(x.to_bits() + 1)` for positive finite x; the general case has one caller, the ulp harness, which is Python | — |
| `math.Modf` | `math.modf` | lm:53 | reject | `trunc(x)` and `x - trunc(x)`; no tuple type to return both | — |
| `math.Remainder` | `math.remainder` | | reject | IEEE remainder has no caller in a typical program; `fmod` is the one people mean | — |
| `math.Asinh`, `Acosh`, `Atanh` | `math.asinh`, `acosh`, `atanh` | | reject | plan scope: no caller among the target programs; addable later without breaking anything | — |
| `math.Erf`, `Gamma`, `Lgamma`, `J0`… | `math.erf`, `gamma`, `lgamma` | | reject | special functions: plan scope; each needs its own accuracy work | — |
| `math.Exp2`, `Pow10` | `2 ** x`, `10 ** n` | lm:302 | reject | `pow(2.0, x)`, `pow(10.0, n)`; exact for a whole exponent in range | — |
| `math.FMA` | `math.fma` | | reject | a correctly rounded fused multiply-add in pure m31 needs double-double arithmetic for one rarely used function; builds pin `-ffp-contract=off` precisely so nothing fuses | — |
| `math.Dim`, `Sincos` | — | | reject | `fmax(x - y, 0.0)`; two calls | — |
| — | `math.isclose` | | reject | the tolerance is the caller's decision; `fabs(a - b) <= tol` says which one it made | — |
| — | `math.factorial`, `comb`, `perm` | | reject | overflow an `int` at 21!; a loop over `*` traps exactly where it should | — |
| — | `math.isqrt` | lm:112 | reject | `int(sqrt(float(n)))` is exact below 2^52; above it, no caller | — |
| — | `math.fsum`, `prod`, `dist`, `statistics` | | reject | plan scope: no statistics module in this release | — |
| `math.MaxInt64`, `MinInt64`, `MaxFloat64`, `SmallestNonzeroFloat64` | `sys.maxsize`, `sys.float_info` | literals (ref §1.5) | reject | `0x7fffffffffffffff`, `float.from_bits(0x7fefffffffffffff)`, `float.from_bits(1)`; the plan's scope may be trimmed, not extended | — |
| `math/bits` | `int.bit_count`, `bit_length` | | reject | outside `math`'s float/int-helper scope; `lib/__floatfmt.m31:588` has a private `leading_zeros` | — |

### 3.1 Accuracy bounds

`ulp` is measured against mpmath at 200 bits, rounded to nearest double, by
`tests/math/test_ulp.sh` (milestone M3); the bounds file is
`tests/math/bounds.txt`. The sweep for every function covers subnormals,
`±0`, `±inf`, NaN, `1e22`, `1e300` and `2^1023`. **Not correctly rounded**
except where it says exact.

| Function | Bound | Range | Special values (C99 Annex F) |
|---|---|---|---|
| `sin`, `cos`, `tan` | ≤ 1 ulp | whole double range (Cody-Waite 3-part π/2 below 2^20, Payne-Hanek above) | `sin(±0) = ±0`, `tan(±0) = ±0`, `cos(±0) = 1`; `±inf`, NaN → NaN |
| `asin`, `acos` | ≤ 1 ulp | [-1, 1] | `asin(±0) = ±0`, `acos(1) = +0`; \|x\| > 1 or NaN → NaN |
| `atan` | ≤ 1 ulp | all | `atan(±0) = ±0`, `atan(±inf) = ±HALF_TAU/2` rounded |
| `atan2` | ≤ 2 ulp | all | Annex F quadrants: `atan2(±0, +0) = ±0`, `atan2(±0, -0) = ±π`, `atan2(±0, x<0) = ±π`, `atan2(y>0, ±0) = π/2`, `atan2(±y, +inf) = ±0`, `atan2(±y, -inf) = ±π`, `atan2(±inf, ±inf)` = `±π/4`, `±3π/4`; NaN in → NaN |
| `sinh`, `cosh`, `tanh` | ≤ 2 ulp | all | `sinh(±0) = ±0`, `tanh(±0) = ±0`, `cosh(±inf) = +inf`, `sinh(±inf) = ±inf`, `tanh(±large) = ±1` exactly, overflow → `±inf` |
| `log2`, `log10` | ≤ 1 ulp | all | `(±0) → -inf`, `x < 0 → NaN`, `+inf → +inf`; `log2(2^k) = k` exactly |
| `log1p` | ≤ 1 ulp | all | `log1p(±0) = ±0`, `log1p(-1) = -inf`, `x < -1 → NaN` |
| `expm1` | ≤ 1 ulp | all | `expm1(±0) = ±0`, `expm1(-inf) = -1`, overflow → `+inf` |
| `cbrt` | ≤ 1 ulp | all | odd: `cbrt(-x) = -cbrt(x)`; `±0`, `±inf` unchanged |
| `hypot` | ≤ 1 ulp | all, no intermediate overflow or underflow | `hypot(±inf, NaN) = +inf` (either order); `hypot(x, ±0) = \|x\|` |
| `fmod` | exact | all | sign of `x`; `fmod(x, ±0) = NaN`, `fmod(±inf, y) = NaN`, `fmod(x, ±inf) = x` for finite x, `fmod(±0, y) = ±0` |
| `copysign` | exact | all | the sign bit of `sign` is copied, NaN's included |
| `to_degrees`, `to_radians` | bit-equal to CPython | all | exactly `radians * (180.0 / HALF_TAU)` and `degrees * (HALF_TAU / 180.0)`, one multiply each — CPython's definition, so the oracle is `math.degrees`/`math.radians` |
| `exp`, `log` (existing) | ≤ 1 ulp | all | unchanged; the harness must reproduce this first (M3) |
| `pow` (existing) | ≤ 3 ulp (≤ 1 for a whole exponent) | all | unchanged; corpus/core/866-math-pow-special.m31 |
| `TAU`, `HALF_TAU`, `EULER` | exact | — | `to_bits()` equal to CPython's `math.tau`, `math.pi`, `math.e` (0x401921FB54442D18, 0x400921FB54442D18, 0x4005BF0A8B145769) |

### 3.2 Integer helpers: exact, and where they trap

| Function | Result | Traps |
|---|---|---|
| `gcd(first, second)` | non-negative; `gcd(0, 0) = 0`; `gcd(-4, 6) = 2` (Python's `math.gcd`) | when the answer is 2^63, which an `int` cannot hold: `gcd(INT_MIN, 0)`, `gcd(0, INT_MIN)`, `gcd(INT_MIN, INT_MIN)` — the language's own overflow trap |
| `lcm(first, second)` | non-negative; `lcm(0, x) = 0`; `lcm(-4, 6) = 12` (Python's `math.lcm`) | on overflow of the result (language overflow trap), including `lcm(INT_MIN, 1)` |
| `clamp(value, low, high)` | `low` if below, `high` if above, else `value` | `low > high`: `trap("math.clamp(): low is above high")` |
| `fclamp(value, low, high)` | as `clamp`; a NaN `value` comes back NaN; `-0.0`/`+0.0` compare equal and `value` is returned | `low > high`, or `low` or `high` is NaN: `trap("math.fclamp(): …")` naming which |
| `int_pow(base, exponent)` | `base` multiplied `exponent` times; `int_pow(0, 0) = 1`, `int_pow(-2, 63) = INT_MIN` | `exponent < 0`: `trap("math.int_pow(): exponent may not be negative")`; overflow: the language's integer overflow trap, exactly as `base * base * …` would |

---

## 4. `text` and `text.unicode`

Go `strings`, `strconv`, `fmt`; Python `str`, the format spec, `textwrap`.
Every **add** is absent from the language: reference §6.5 (lines
2219-2247) is every `str` method, §6.5a (2276-2281) every number method;
neither has a fixed-places float, a search from an offset, padding by width
or digit grouping. "text" cites `lib/text.m31`, "uni" `lib/text/unicode.m31`.

| go | python | m31 today | decision | signature | test dir |
|---|---|---|---|---|---|
| `strconv.FormatFloat(x, 'f', n, 64)`, `%.nf` | `f'{x:.nf}'`, `format(x, '.nf')` | absent: ref 2278 has only `to_str`, shortest round-trip | add, **built-in** (Q2=A) | `x.to_fixed(int places) -> str` on `float`, lowered into `lib/__floatfmt.m31` | corpus/core/\<next\>-float-to-fixed.m31, corpus/traps/\<next\>-to-fixed-negative-places.m31, tests/text/test_fixed_sweep.sh |
| `strings.Index(s[i:], sub) + i` | `s.find(sub, start)` | absent: ref 2225 `s.index_of(sub)` has no offset; text:30-38 asks for this exact built-in | add, **built-in** (Q2=A) | `s.index_of(str sub, from: int) -> Option<int>` (optional named `from`, default 0) | corpus/core/\<next\>-str-index-from.m31, corpus/traps/\<next\>-index-from-mid-char.m31 |
| — (x/text/message) | `f'{n:,}'`, `f'{x:,.2f}'` | absent (ref 2219-2247, 2276-2281) | add (Q3=A) | `pub str text.group_digits(str number, str sep = ",")` | corpus/modules/stdlib-text-group |
| `fmt.Sprintf("%-*s")` by cells | `f'{s:<n}'`, `f'{s:>n}'`, `f'{s:^n}'`, `str.center` | absent (ref 2219-2247): text `pad_left`/`pad_right` count code points (text:343-353); uni has only `width` (uni:511) | add (Q3=A) | `pub enum unicode.Align { Left; Right; Center; }`, `pub str unicode.pad(str text, int columns, Align align, str fill = " ")` | corpus/modules/stdlib-unicode-layout, corpus/traps |
| — | `textwrap.wrap` | absent (ref 2219-2247; text:55-60 sends it to `unicode`) | add (Q3=A) | `pub List<str> unicode.wrap(str text, int columns)` | corpus/modules/stdlib-unicode-layout, corpus/traps |
| `strings.Contains`, `Index`, `HasPrefix`, `HasSuffix`, `Split`, `Join`, `Repeat`, `TrimSpace`, `ToUpper`, `ToLower` | `in`, `find`, `startswith`, `endswith`, `split(sep)`, `join`, `*`, `strip()`, `upper`, `lower` | ref 2221-2247 | built-in | `contains`, `index_of`, `starts_with`, `ends_with`, `split`, `join`, `repeat`, `trim`, `to_upper`, `to_lower` (ASCII) | corpus/core |
| `strconv.Itoa`, `FormatInt(n, 10)`, `%v`, `%g` | `str(n)`, `repr(x)` | ref 2278 | built-in | `v.to_str()`, `str(v)` | corpus/core |
| `strconv.Atoi`, `ParseFloat` | `int(s)`, `float(s)` | ref 2232-2233; text:388 | built-in / exists | `s.parse_int()`, `s.parse_float()`; `text.parse_int(s)` with a reason | corpus/modules/stdlib-text |
| `strings.Fields` | `s.split()` | text:229 | exists | `text.split_whitespace(s)` | corpus/modules/stdlib-text |
| `strings.Lines`, `bufio.ScanLines` | `s.splitlines()` | text:193 | exists | `text.lines(s)` | corpus/modules/stdlib-text |
| `strings.Replace`, `ReplaceAll` | `s.replace(a, b, count)` | text:132 | exists | `text.replace(s, from, to, count:)` | corpus/modules/stdlib-text |
| `strings.TrimPrefix`, `TrimSuffix` | `removeprefix`, `removesuffix` | text:297-307 | exists | `text.strip_prefix`, `text.strip_suffix` | corpus/modules/stdlib-text |
| `strings.TrimLeft(s, " ")` | `lstrip()`, `rstrip()` | text:259-271 | exists | `text.trim_start`, `text.trim_end` | corpus/modules/stdlib-text |
| `%5d`, `%-5s` | `rjust`, `ljust`, `f'{s:>5}'` | text:343-353 | exists | `text.pad_left`, `text.pad_right` (code points) | corpus/modules/stdlib-text |
| `strings.EqualFold`, `unicode.ToUpper` | `casefold`, `upper` | uni:93-140 | exists | `unicode.fold`, `unicode.upper`, `unicode.lower` | corpus/modules/stdlib-unicode |
| `strings.Builder` | `''.join(parts)`, `io.StringIO` | ref 2247 | built-in | collect a `List<str>`, then `parts.join("")`, which sizes the result once (text:127-131) | — |
| `strings.LastIndex` | `s.rfind(sub)` | | deferred-needs-builtin | would be `s.last_index_of(sub)`; a library version copies or scans twice, the same objection text:30-38 makes for `index_of_from` | — |
| — | `list.extend` (building token lists) | ref 937-954 | deferred-needs-builtin | would be `List.extend(other)`; today a `for` + `push` loop | — |
| — | `list.copy()` | ref 940 | built-in | `xs.slice(0, xs.size())` | — |
| `strings.Count` | `s.count(sub)` | | reject | text:40-42 | — |
| `strings.Title` | `title`, `capitalize`, `swapcase` | | reject | text:49-53 | — |
| `strings.Trim(s, cutset)` | `strip(chars)` | | reject | text:44-47 | — |
| `strings.Replace(s, a, b, 1)` | — | | reject | text:26-28 (`replace(..., count: 1)`) | — |
| `strconv.ParseInt(s, base, 64)` | `int(s, base)` | | reject | text:62-68 | — |
| `strconv.FormatInt(n, 16)`, `%x` | `hex(n)`, `f'{n:x}'` | | reject | the radix's mirror of text:62-68: no caller among the target programs; `bytes.hex()` (ref 1123) covers octets | — |
| `strings.SplitN`, `Cut` | `split(sep, 1)`, `partition` | | reject | `i = s.index_of(sep)` then two `substr` calls; there is no tuple to return a pair, and `split` already keeps every field | — |
| `strings.ContainsAny`, `IndexAny`, `IndexByte`, `Map` | `isdigit`, `isalpha`, `isspace` | ref 2231 | reject | a byte test is one comparison on `s.byte_at(i)`; Unicode categories are `unicode`'s and have no table in this release | — |
| `fmt.Sprintf`, `Printf` | `%`, `str.format`, f-strings | ref 2314 | reject | no variadics; a report composes `to_str`, `to_fixed`, `group_digits`, `pad_left`/`pad_right` and `unicode.pad` with `+` (plan assumption) | — |
| `%e`, `strconv.FormatFloat(x, 'e', n)` | `f'{x:.ne}'` | ref 2278 | reject | `to_str` already prints a shortest round-trip with an exponent when it needs one; fixed places is the report need, and Q2 approved exactly that one | — |
| `%q`, `strconv.Quote` | `repr(s)` | | reject | quoting is a format's (JSON, CSV, shell), and each format's module does its own | — |
| `strconv.ParseBool` | — | | reject | `s == "true"`; the accepted spellings are the program's own | — |
| — | `s.zfill(n)` | text:343 | reject | `text.pad_left(digits, n, fill: "0")`; the sign is the caller's (`"-" + …`), because only it knows whether `"-"` is a sign | — |
| — | `textwrap.fill` | | reject | `unicode.wrap(s, n).join("\n")` | — |
| — | `textwrap.dedent`, `indent`, `shorten` | | reject | no caller among the target programs; `indent` is a `for` over `text.lines` | — |
| `bytes.Index(b[i:], sub)` | `b.find(sub, start)` | ref 1117 | reject | out of scope for this release: `str` gets `from:` because text:30-38 promised it; `bytes` has no such promise and no caller yet | — |

### 4.1 `x.to_fixed(places)` — semantics pinned

- **On `float` only.** `n.to_fixed(2)` on an `int` is a compile error; write
  `float(n).to_fixed(2)`.
- **Correctly rounded, ties to even, on the exact binary value.** The digits
  are those of the exact value of the double, rounded once to `places`
  decimals; a tie happens only when that exact value is halfway, and then the
  even digit wins. So `2.675.to_fixed(2) == "2.67"` (2.675 is
  2.67499999999999982236431605997495353221893310546875), `0.125.to_fixed(2)
  == "0.12"`, `0.5.to_fixed(0) == "0"`, `1.5.to_fixed(0) == "2"`,
  `2.5.to_fixed(0) == "2"`. This is exactly CPython's `format(x, f'.{n}f')`,
  which is the oracle.
- **No exponent, ever**: `1e22.to_fixed(0) == "10000000000000000000000"`,
  `5e-324.to_fixed(330)` prints all 330 places.
- **Special values spelled as Python**: NaN of any sign or payload →
  `"nan"`, `inf` → `"inf"`, `-inf` → `"-inf"`. **A negative sign survives
  rounding to zero**: `(-0.0).to_fixed(2) == "-0.00"` and
  `(-0.001).to_fixed(2) == "-0.00"`, as in Python.
- **`places < 0` traps** (`to_fixed(): places may not be negative`), a
  caller's bug like `substr` out of range. There is no upper limit; a huge
  `places` is a huge string, as in Python.
- `places == 0` prints no decimal point (`"2"`, not `"2."`).
- `__floatfmt` stays unimportable (`src/resolve/stdlib.rs:206-213`); the
  lowering follows `float_text` (`src/middle/lower/builtins.rs:1641`).

### 4.2 `s.index_of(sub, from: i)` — semantics pinned

- `Option<int>`: the byte offset of the first occurrence of `sub` that
  starts at or after `from`; `None` if there is none.
- `from` is optional and named, default 0, so `s.index_of(sub)` is the
  existing call, unchanged.
- **Linear**: no copy of the tail; a loop that finds every occurrence by
  `from: hit + sub.size()` is O(n) overall.
- **Traps** when `from < 0`, `from > s.size()`, or `from` is inside a
  character — the same rule as `substr` (ref 2223 and the offsets paragraph
  after the table). CPython returns -1 for `start > len`; an offset past the
  end here is a bug, as everywhere else in the language.
- An empty `sub` is found at `from` (CPython: `"hello".find("", 5) == 5`),
  matching `contains("")` being true.

### 4.3 `text.group_digits(number, sep:)` — semantics pinned

- Inserts `sep` every three digits, counting from the right, into the
  **leading run of ASCII digits** after an optional `-` or `+`. Everything
  from the first non-digit on (`.50`, `e+17`) is copied unchanged.
  `group_digits("1234567") == "1,234,567"`,
  `group_digits("-1234.50") == "-1,234.50"`,
  `group_digits(1234.5.to_fixed(2)) == "1,234.50"`,
  `group_digits("-9223372036854775808") == "-9,223,372,036,854,775,808"`.
  Oracle: Python `f'{n:,}'` for ints, `f'{x:,.{p}f}'` for floats.
- Takes text, not a number, so one function serves `int.to_str()` and
  `to_fixed` output; no overload is needed and none exists.
- **Total**: text with no leading digits (`"nan"`, `"-inf"`, `""`) comes back
  unchanged. `sep` may be any text (`"_"`, `" "`, `"."` for a German report);
  an empty `sep` returns the input.
- `text` stays import-free (`grep '^import' lib/text.m31` prints nothing).

### 4.4 `unicode.pad` and `unicode.wrap` — semantics pinned

- **`Align` names where the TEXT goes** — `Left` is flush left with the fill
  after it — as Python's `<`, `>`, `^` do. This is the opposite convention
  from `text.pad_left`, whose name says where the FILL goes (text:320-325);
  the docstrings of both say so, and the enum makes a call read
  `unicode.pad(name, 12, Align.Left)`, which cannot be misread.
- `align` is **mandatory and positional**: there is no direction a reader
  could assume. `fill` is optional and named, default `" "` (reference.md
  1378-1400; a str default as in `text.pad_left`, text:343). A default of an
  enum variant would also be legal (`lib/io.m31:671`); it is not used here
  by choice.
- Width is `unicode.width` (uni:511): terminal cells per grapheme cluster.
- **Never truncates**: text already `columns` wide or wider comes back
  unchanged, as `pad_left`.
- `Center` puts the odd cell on the right: `pad("ab", 5, Align.Center) ==
  " ab  "`, Python `format("ab", "^5")` (not `str.center`, which puts it on
  the left).
- **Traps**: `columns < 0` (`unicode.pad(): columns may not be negative`);
  `fill` that is not exactly one grapheme cluster of width 1 — `""`, `"ab"`,
  a CJK ideograph (which cannot reach an odd width) — traps naming the fill.
- `wrap(text, columns)`: words are the runs between the six whitespace bytes
  `str.trim` uses (text:415-421); a line is words joined by one space, filled
  greedily to at most `columns` cells; a word wider than `columns` is broken
  at grapheme-cluster boundaries into pieces of at most `columns` cells (a
  2-cell cluster is never split; with `columns == 1` it stands alone on a
  line, one cell over — the only overflow). Newlines are whitespace too:
  paragraphs are the caller's, via `text.lines`. Empty or all-space text is
  `[]`. `columns < 1` traps (Python raises `ValueError` there).
- `wrap`'s oracle for ASCII is
  `textwrap.wrap(" ".join(s.split()), width=n, break_long_words=True,
  break_on_hyphens=False)`: the join first because `textwrap` keeps runs of
  inner spaces and `wrap` collapses them. CJK and emoji rows are
  hand-verified, as `stdlib-unicode-width` is.
- Docstrings mention the known `width` gaps (skin tone on a text base, a
  bare U+FE0F, a lone regional indicator); they are not fixed here.

---

## 5. `io`

Go `os`, `io`, `bufio`, `fmt`; Python built-ins and `io`. "io" cites
`lib/io.m31`. Every **add** is absent from the language: reference §6.6
(lines 2312-2319) has `print` as the only output built-in, and it is
"newline-terminated" (line 2314).

| go | python | m31 today | decision | signature | test dir |
|---|---|---|---|---|---|
| `fmt.Print(s)`, `os.Stdout.WriteString` | `print(s, end="")`, `sys.stdout.write` | absent: `print` always adds `\n` (ref 2314) | add (Q4=A) | `pub void io.put(str text)` | corpus/modules/stdlib-io-writer |
| `bufio.NewWriter(w)`, `NewWriterSize` | `io.BufferedWriter`, `open(…, buffering=n)` | absent (ref 2312-2319): `File` is unbuffered by design (io:220-223) | add (Q4=A) | `pub type io.Writer`; `pub Writer io.writer(Stream target, int capacity = 65536)` | corpus/modules/stdlib-io-writer |
| `w.Write(b)` | `f.write(b)` | absent (ref 2312-2319; io:220-223) | add | `pub Result<int, Error> Writer.write(bytes data)` | corpus/modules/stdlib-io-writer |
| `w.WriteString(s)`, `fmt.Fprint(w, s)` | `f.write(s)` | absent (ref 2312-2319; io:220-223) | add | `pub Result<int, Error> Writer.put(str text)` | corpus/modules/stdlib-io-writer |
| `w.Flush()` | `f.flush()` | absent (ref 2312-2319; io:220-223) | add | `pub Result<bool, Error> Writer.flush()` | corpus/modules/stdlib-io-writer |
| (no `Close` on bufio) | `f.close()` | absent (ref 2312-2319; io:220-223) | add | `pub Result<bool, Error> Writer.close()`; and a private `void Writer.drop()` | corpus/modules/stdlib-io-writer, corpus/traps/\<next\>-io-writer-use-after-close.m31 |
| `os.ReadFile` | `open(p).read()` | io:1056-1074 | exists | `io.read(path)`, `io.read_bytes(path)` | corpus/modules/stdlib-io |
| `os.WriteFile` | `open(p, "w").write(s)` | io:1110-1120 | exists | `io.write`, `io.write_bytes`, `io.append` | corpus/modules/stdlib-io |
| `os.Open`, `os.Create`, `OpenFile` | `open(p, mode)` | io:671 | exists | `io.open(path, mode:, perm:)` | corpus/modules/stdlib-io-file |
| `os.Stdin`, `Stdout`, `Stderr` | `sys.stdin`… | io:707-718 | exists | `io.stdin()`, `io.stdout()`, `io.stderr()` | corpus/modules/stdlib-io-stdin |
| `fmt.Println` | `print` | ref 2314 | built-in | `print(x)` | corpus/core |
| `fmt.Fprintln(os.Stderr, …)` | `print(…, file=sys.stderr)` | io:1133 | exists | `io.eprint(s)` | corpus/modules/stdlib-io |
| `bufio.Scanner`, `ReadString('\n')` | `for line in f`, `readline`, `input()` | io:1198 | exists | `io.read_line_of(stream, limit)` | corpus/modules/stdlib-io-stdin |
| `io.ReadAll`, `f.Read` | `f.read()`, `f.read(n)` | io:252-363 | exists | `f.read_all()`, `f.read(n)`, `f.read_until(d, l)` | corpus/modules/stdlib-io-file |
| `f.Seek`, `Seek(0, io.SeekCurrent)` | `seek`, `tell` | io:463-484 | exists | `f.seek`, `f.seek_by`, `f.seek_from_end`, `f.tell` | corpus/modules/stdlib-io-seek |
| `io.Copy` | `shutil.copyfileobj` | io:1158 | exists | `io.copy(src, dst)` | corpus/modules/stdlib-io |
| `bytes.Buffer` | `io.BytesIO` | io:814-1037 | exists | `io.buffer()`, `io.buffer_of(b)` | corpus/modules/stdlib-io-buffer |
| `io.Reader`, `io.Writer` interfaces | `io.RawIOBase` | io:196 | exists | `io.Stream`, one interface (io:153-160) | corpus/modules/stdlib-io |
| `os.ReadFile` + `strings.Split(…, "\n")` | `f.readlines()` | io:1074, text:193 | reject | `text.lines(io.read(path)?)` is the one way (plan assumption; no `read_lines`) | — |
| `f.Sync()` | `os.fsync` | | reject | not on this branch: `File` writes are unbuffered, so it has nothing to flush, and durability (`File.sync`) belongs to `feat/m31-fixes`; no `File.flush` spelling is added | — |
| `io.MultiWriter`, `TeeReader`, `io.Discard`, `io.Pipe` | `contextlib.redirect_stdout` | | reject | no caller among the target programs; `io.Pipe` is `proc`'s | — |
| `bufio.Reader.ReadRune` | `f.read(1)` (text) | ref 2222 | reject | read text, then `s.chars()` | — |
| `os.Stat`, `ReadDir`, `MkdirTemp` | `os.path`, `tempfile` | | reject | `fs`'s, not `io`'s; out of this release's three modules | — |

### 5.1 `io.put` — semantics pinned

- Writes `text` to standard output with no newline. It first flushes what
  `print` has buffered (`__out_flush`), then writes `text` straight to
  descriptor 1, so `print("a"); io.put("b"); print("c")` is `a\nbc\n` in
  that order. Exactly the shape of `io.eprint` (io:1133-1136).
- `void`, like `print` and `eprint`: a failure to write to standard output
  has nobody to report to. A program that must know uses
  `io.stdout().write(…)`, which returns a `Result`.
- One `write(2)` per call. A program printing many small pieces uses a
  `Writer` over `io.stdout()`; the docstring says so. Existing prims only
  (`__out_flush`, `__write_str`); no new prim.

### 5.2 `io.Writer` — semantics pinned

- `io.writer(target, capacity:)` buffers writes to any `Stream` — a `File`,
  a `Buffer`, a `net.Conn` — in up to `capacity` bytes. `capacity < 1`
  traps. Default 65536, the size `File` reads in (`CHUNK`, io:85).
- `w.write(b)` returns `Ok(b.size())` once `b` is buffered or written. When
  `b` would overflow the buffer the buffer is flushed first; a `b` of
  `capacity` bytes or more then goes straight to the target. So 100,000
  small writes make at most `total_bytes / capacity + 2` `write(2)` calls
  (the M8 strace check).
- `w.put(s)` is `w.write(s.to_bytes())`.
- `w.flush()` hands every buffered byte to `target.write`; `Ok(true)` when it
  did. **Ordering with `print`**: when the target is standard output or
  error, `File.write` flushes `print`'s buffer first (io:410-412), so the
  bytes on descriptor 1 are in the order of the `print` calls and the
  Writer's *flushes*. Bytes still in a Writer's buffer are not yet output:
  `w.put("a"); print("b"); w.flush()` prints `b\na`. The docstring states
  this and says to flush before a `print` when the two must interleave.
- **A failed flush is sticky**, which is `Stream`'s rule (io:181-190) carried
  one level up: an unknown prefix reached the target, so the Writer's place
  is lost. The buffer is dropped, and every later `write`, `put`, `flush` and
  `close` on that Writer returns the same `Err` without touching the target.
- `w.close()` flushes and then marks the Writer closed; it returns the
  flush's result. It **does not close the target**: the Writer did not open
  it, the rule `io.copy` states (io:1141-1142), and `io.writer(io.stdout())`
  must not close descriptor 1. A second `close()` is `Ok(true)`, as
  `File.close` (io:529-532, `File.release`).
- **Use after close traps**: `write`, `put` or `flush` on a closed Writer is
  `trap("write on a closed Writer")`, as `File.write` on a closed file
  (io:404-406).
- **Flush on drop**: a Writer let go while open flushes silently in its
  destructor (reference §4.4), as a `File` closes silently. A program that
  needs to know calls `close()`. As for every destructor, nothing runs for a
  Writer still alive at `os.exit` or a trap (reference §4.4, "Not
  guaranteed"); the docstring says so.
- No new prim; the code is a new trailing section of `lib/io.m31`, and its
  API lines go at the end of the header (§1).

---

## 6. Names pass the lint

`tmp/m1/names_stub.m31` (untracked, under the ignored `tmp/`) declares every
signature in §3-§5 with a trivial body — the three constants, the 25 math
functions, `to_fixed` and `index_of` spelled as free functions (only the
names are being judged), `group_digits`, `Align`, `pad`, `wrap`, `put`,
`Writer` with its fields, `writer`, and `Writer.write`/`put`/`flush`/`close`/
`drop`. It ends in one top-level `print`, which makes it an entry point; the
module-name rule exempts entry points, and a stub is not a module.

```
$ ./target/debug/m31c -lint tmp/m1/names_stub.m31
0 finding(s) in 1 file(s); 0 file(s) did not parse
```

Q1=B means there is no `PI` or `E` to exclude: the stub has none. The
`-lint --strict` mode, which `gates.sh` does not run on `lib`, reports the
`x`/`y` parameters, as it already does for `sqrt(float x)` and
`pow(float x, float y)`.

None of the new names collides with a name already declared in
`lib/math.m31`, `lib/text.m31`, `lib/text/unicode.m31` or `lib/io.m31`
(checked by grep at M1). `io.writer` sits next to `io.write`; they differ in
kind (a constructor returning `Writer`, as `io.buffer` returns `Buffer`) and
the docstring of each names the other.

---

## 7. Checking this document

Run at M11/M12, after the code has landed. Every row is settled: the grep
from plan.json's definition of done over this file counts 0. And every
public name new since `origin/master` in the four files appears in a table
above; this prints nothing when that holds:

```sh
for f in lib/io.m31 lib/math.m31 lib/text.m31 lib/text/unicode.m31; do
  diff <(git show "origin/master:$f" | grep -E '^pub ') <(grep -E '^pub ' "$f") |
    grep '^>' | sed -E 's/^> //; s/\(.*//; s/ *[={].*//' |
    awk '{n=$NF; sub(/.*\./, "", n); print n}'
done | sort -u | while read -r name; do
  grep -qE "(^|[^A-Za-z0-9_])$name([^A-Za-z0-9_]|$)" docs/stdlib-roundout-decision.md ||
    echo "missing from the matrix: $name"
done
```
