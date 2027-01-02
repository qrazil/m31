# Changelog

Versions follow the git tags of this repository. The dates are the day the
change landed on master.

## Unreleased

### Changed (memory)

- **Unused memory goes back to the system after about one second**
  (reference.md §7.8, docs/allocator.md). `M31_MEMORY_RETURN_MS` sets the time
  in milliseconds: when a program is built it becomes the program's default,
  when the program starts it wins, and 0 gives memory back at once. A
  program that stays busy gives memory back as an idle one does.
- All sizes come from the runtime's own allocator, large blocks and the chunks
  of arenas too. A heap keeps up to 16 MB of large blocks for reuse.
- **A large Map grows where it is.** Its table no longer exists twice while it
  grows, so a growing map needs about a third less memory at its peak, and
  only the new half is taken from the system. Not for a map whose keys have a
  `hash` of the program.

### Added and changed (small operations)

- **`a.rotr32(n)` and `a.rotl32(n)`** on `int` rotate the low 32 bits
  (reference.md §6.5a). A count outside 0 to 31 traps. The portable SHA-1,
  SHA-256, ChaCha20 and AES key schedule in `lib/crypto` use them.
- `m.get(k)` of a Map and an OrderedMap looks for the key once, was twice.
- `b.extend(text.to_bytes())` copies the text once and makes no `bytes`.

### Added (loops over maps)

- **`for (str name, int age in ages)`** goes over a `Map` or an `OrderedMap`
  (reference.md §5.5), with `_` for the side that is not used. It builds no
  list and searches no key again. The body may replace values and remove
  entries; a new key, or `clear()` reached through a call, traps. `keys()` and
  `values()` stay and return a `List`.

### Changed (loops)

- **The variable of a loop over a `List`, a `FlatList` or an `Array` may be
  changed through**, as in a loop over a map: `box.count = 2` and `row.push(1)`
  change the element (reference.md §5.5). The variable itself still cannot be
  assigned, and where the collection is `const` the change is an error.

### Added (sortedmap)

- **`SortedMap<K, V>` of the new module `sortedmap`** keeps its entries in the
  order of their keys (reference.md §3.9). It has the methods of a `Map`,
  `first`, `last`, `copy`, and cursors over all entries or a range from one key
  up to another. The order is passed in as for `sort.by`; `int_order` and
  `str_order` are in the module.
- `m31c -lint` accepts `contains` as the name of a yes/no function, since the
  built-in collections have it.

### Added (projects)

- **`m31c -init` also writes `./dev`**, with the verbs help, build, test, fmt,
  lint and, for an app, run; **`TOOLS.md`**, which says what each is for; and a
  "Where to look" table in the README (docs/project-layout.md). As before it
  writes nothing if one of its files exists. An app can no longer be named like
  one of its own files or folders, such as `dev` or `core`.
- **`m31c -lint` gives hints**: a file with more than 1000 lines that are not
  generated, and a file or folder named `utils`, `helpers` or `common`. They are
  counted apart and do not change the exit code.

### Changed (`const`)

- **A missing `const` is a finding of `m31c -lint`** (`missing const`), never a
  compile error; `M31C_CONST=error` is gone. `-fmt --fix` still writes it.
- Neither asks for a `const` with which some call in the program would need a
  lock, as in `draw(editor, editor.page)` where `draw` changes the page through
  the editor (const-decision.md). One that is written is left alone.
- `m31c -lint` now loads the programs the files are part of for this finding.
  Give it the whole project, tests included; what does not compile is named in
  a note and still linted for the rest.

### Changed (pieces of lists and bytes)

- **`slice` of a `List`, and `substr`, `trim` and `split` of a `bytes`, copy
  nothing** (reference.md §3.9b): they give back a read-only piece that refers
  to its source. A copy is `clone(piece)`. Changing a piece traps, and is a
  compile error where the function itself shows it. The source may grow;
  removing from it what a piece still refers to traps, and `drop_front` traps
  while there is any piece.
- A short piece keeps its whole source in memory, a change of the source shows
  in it, and it crosses to another thread only together with its source.
- What `read`, `read_until`, `read_all` and `peek` in `lib/` return is still a
  value of its own.

### Changed (stacks)

- **Every thread has 64 MiB of stack**, was 1 MiB (reference.md §7.7): address
  space, which takes memory only where it is used. The memory of a stack goes
  back to the system after its thread has ended. Where the system refuses that
  much address space a stack has 1 MiB, as before.
- **Fewer and cheaper stack checks** (docs/concurrency-decision.md, "Who
  checks, and how"): none in a function whose calls are all known and small;
  one for a whole recursion whose depth a parameter bounds, which then also
  runs without the overflow checks that cannot fire; a compare instead of a
  call everywhere else on x86-64 and aarch64 Linux.
- A function that calls into the system or a C library asks for 64 KiB of free
  stack first, so a `LANG_STACK_SIZE` below about 128 KiB no longer runs such
  a program.
- A core dump holds the last MiB of the stack a program trapped on, and no
  other green thread's stack. With systemd-coredump a trap no longer takes
  seconds.

## 0.16.0 (2026-12-23)

JSON written wholly in m31 on a new SIMD type, enums with one reference
payload as values, the c-parity work, the neo_reader library additions and a
load suite for the runtime.

### Known limits (json)

- Against serde_json, `json.parse` runs at 0.5 to 0.8 times its throughput
  and `json.stringify` at 0.15 to 0.4 times, on the five benchmark files.
- `json.Doc` (preview) opened and read in full is slower than `json.parse`
  on four of the five files.
- Parsing and writing canada.json peaks at 11.7 times the input size.

The numbers are in bench/json/results/j10.md, j11.md and j12.md.

### Added (load suite)

- **`./dev load`** (docs/load-testing.md): steady, spike, herd, churn, mixed
  and starvation loads against the runtime, compared with a base revision or
  Go. gates.sh runs the quick tier when the scheduler, green threads, reactor
  or channel code differ from the merge base (`GATE_LOAD`).

### Added (json, preview)

- **`json.parse_doc(text)`** (reference.md §10.2): a `json.Doc`, read through a
  `json.Cursor` that makes a string, a list or a map only when asked. It
  accepts and refuses exactly what `json.parse` does.

### Changed (json in m31)

- `json.parse` is rewritten: a 64-byte structural index on `simd8x16`, then a
  value builder over it. Numbers are read once, eight digits at a time, and go
  to the Eisel-Lemire code without a substring. Values, errors and limits are
  unchanged.
- `json.stringify` is written wholly in the language: the escape scan uses
  `simd8x16`, the output is one `bytes`, and `rt_json_join` and
  `rt_json_record` are gone from the runtime. Output is unchanged. An old
  runtime does not link with the new `lib/`, or the reverse.
- Float and int text can be written straight into a `bytes`
  (lib/__floatfmt.m31), which `print`, `to_str` and `str()` of a float use too.

### Added (int and str, preview)

- **`a.unsigned_mul_high(b)`** on `int` and **`s.word_at(i)`** on `str`
  (reference.md §6.5a): the high half of a 64x64 product, and eight bytes as
  one `int`.

### Added (bytes)

- **`b.extend_str(text, from, to)`** (reference.md §3.10): append a range of a
  `str`'s octets.

### Added (simd)

- **`simd8x16`** (reference.md §3.11, preview): sixteen lanes of one octet,
  made by `load`, `load_padded` or `splat`, with `equal`, `less_than`, the
  bit operations, `lane()` and `mask()`. It lives only in locals, parameters
  and return values; storing one, applying an operator to one or printing one
  is a compile error. The helpers are emitted only into programs that use the
  type. x86-64 lowers to SSE2 and aarch64 to NEON, everything else to two
  64-bit words; `tests/simd/equiv.sh` (gate "simd equivalence") compares
  each with a lane-at-a-time reference.

### Changed (feat/json-fast JM: perf/c-parity and 0.15.0 merged in)

- **perf/c-parity (on master 0.15.0) is merged into feat/json-fast.** The
  refcount fast path both branches inlined is JF1's shape: unlikely
  immortal tests, `rc_dec` decrements in place and calls `rc_release_last`
  (rt.c) when the count reaches zero, and a channel's count goes through
  the cold `rt_chan_retain`/`rt_chan_release`. From F2 it keeps the
  `RT_COUNT_OPS` counters and `rc_dec_last`, the checked release that
  `-DRC_DEBUG` builds call at a count of one or less. The merge first kept
  F2's test (read the word once, call rt.c at a count of one); that made
  the JSON traverse walk 3-10% slower (twitter, citm_catalog, catalog).
  Against F2's test, JF1's moves the parity workloads by code placement
  only; fib, which does no refcounting, is +12% from its new address
  (bench/json/results/jm.md). gates.sh keeps both checks: no
  `free`/`realloc` in rt.h's code, and the static-literal probe under gcc
  and clang. `-ffp-contract=off` now also
  builds programs in apps/build.sh, bench/ab/ab.sh, bench/json/run.py and
  scripts/nr-build.sh, as it does in build.sh and scripts/run.sh.
- **The parity runner builds with the placement flags.** bench/parity/run.sh
  adds `rt_place_cflags` to both sides, as build.sh does; without it the
  merged tip failed fannkuch on code layout alone. bench/parity/thresholds.txt
  is re-baselined from six padded runs of perf/c-parity's tip 8c57bab
  (docs/c-parity.md, "Regression guard").

### Changed (feat/json-fast JF3: enums with one reference payload are values)

- **An enum that carries at most one reference per variant, and is never
  stored inside anything, is a value** (docs/value-enums.md §7,
  `lower::value_enums`). `Result<str, Error>`, `Result<Value, Error>` and
  `Option<Value>` are a tag and a pointer, passed and returned by copy in
  two registers, with no `rt_alloc`. The refcount is the payload's: `RcInc`
  and `RcDec` on such a value emit `rcv_inc_T<n>`/`rcv_dec_T<n>`, a switch
  on the tag. A field, another enum's payload or a container element keeps
  the type boxed, decided from the declarations; a `const` local or block,
  a lambda capture, `spawn` or moving a payload out demotes it and lowers
  again. `Module::verify` panics if one reaches a field, a payload, a
  runtime call, `EnumTake` or `EnumClone`. corpus/core/990 covers every
  way such a value is made, copied, matched and dropped, and every demotion;
  tests/wip/jf3/ is gone. On by default; `M31C_REF_VALUE_ENUMS=0` in m31c's
  environment turns the tier off for before/after numbers from one
  compiler. The emitted `rcv_*` helpers are marked unused, so a program
  that never counts one compiles without a warning.
  Measured on one m31c, tier off then on: heap allocations per parse fall
  from 60733 to 39293 on twitter, 557631 to 446489 on canada, 165311 to
  124309 on citm_catalog, 12106 to 7548 on catalog and 13065 to 8025 on
  booklist. JSON parse throughput is 1.09 to 1.15 times the old one (mean
  of 3 rounds), stringify 1.00 to 1.09, traverse 1.00 to 1.01; the parity
  programs (trees, valenum, zlib, sha1, sha256, scan) are within 0.99 to
  1.00.

### Changed (feat/json-fast JF2: loop fields in registers, const-aware hoisting, bounds checks)

- **A loop-carried field lives in a register** (src/middle/promote.rs).
  In a loop that calls nothing opaque, a scalar field the loop reads and
  writes through one object (`p.at = p.at + 1`) is loaded once before the
  loop and written back on the way out, only if the loop stored to it. A
  field the loop only reads is loaded once, whatever its type. Each
  store's frozen check stays where it was.
- **A loop runs without its frozen checks when nothing can freeze**
  (src/middle/unswitch.rs). Before such a loop, `rt_is_mutable` (new in
  rt.h) is asked once per object the loop checks; when all are mutable a
  copy of the loop without the per-store `rt_check_mutable` runs, and
  otherwise the original does, trapping where it always did
  (corpus/traps/983).
- **`const` makes hoisting legal across calls** (perf-board item 2,
  src/middle/hoist.rs `frozen_across`). An `Array`, `List` or `bytes` that
  is a module constant, a `const` local, a `const` parameter or inside an
  enclosing `const` block has its data pointer and length read once even
  in a loop that calls out; a loop that enters or leaves a `const` block
  is the barrier. `ir::Func` records its `const` parameters
  (`frozen_params`). corpus/core/985. What an object under a `const`
  block holds counts as frozen only when it is loaded inside the block: a
  `Ref` read from it before the block may since have been replaced, so the
  block never froze it (corpus/core/987; the first version hoisted it and
  read freed memory when the loop grew it). The block's region ends at
  its `rt_freeze_leave(obj, took)`, so a `Ref` loaded inside the block is
  not frozen in a loop after it (corpus/core/989).
- **A loop is guarded by a copy of its test** (src/middle/invert.rs). When
  a loop's header only computes its test, a copy of it runs first and
  skips the loop, so the mutability check, the field loads and the hoisted
  lengths the other passes put ahead of a loop run only when it does.
  zlib's `Bits.take`, called per bit and mostly looping zero times, had
  made zlib 2-3% slower without it. corpus/core/988, traps/987.
- **Programs are built with gcc's JCC-erratum padding on x86-64**
  (runtime/arch.sh `rt_place_cflags`, used by build.sh, apps/build.sh,
  scripts/run.sh, scripts/nr-build.sh and bench/json/run.py;
  `-Wa,-mbranches-within-32B-boundaries` for gcc,
  `-mbranches-within-32B-boundaries` for clang, nothing elsewhere). On
  Skylake-class cores a jump that crosses or ends on a 32-byte boundary
  leaves the uop cache, so where code happened to land swung hot loops by
  10% or more: identical C measured 1.106x slower for sha256 in JF2. With
  the padding timings follow the code, and every program measured is
  faster than without it. neo_reader's scripts/build.sh needs
  `$RT_PLACE_CFLAGS` added to its cc line to get the same (J15 pin patch).
- **`./dev ab`** (bench/ab/ab.sh): the program-wide A/B of two m31 roots,
  each side built the way its own root ships.
- **A function that only computes is not an opaque call**
  (`transparent_funcs`): `is_digit(c)` in a loop no longer stops any of
  the loop passes.
- **Proven `str` reads have no bounds check** (src/middle/prove.rs).
  `s.byte_at(i)` where the program has already checked `i < s.size()` and
  `i` cannot be negative becomes `rt_str_byte_at_raw` (new in rt.h), a
  plain load. Non-negative covers constants, lengths, bytes, checked sums
  of those, loop counters fed only by them, and an `int` field every store
  of the whole program writes such a value to. Everything not proven traps
  as before (corpus/traps/984, 985, 986). Overflow checks are left to gcc,
  which drops the scan loop's own once the field is in a register; a
  wrapping add in the IR cost sha1 11%.
- Loop headers are found by dominance (src/middle/loops.rs), not block
  order, so a preheader one pass adds is not mistaken for a second latch
  by the next.
- Against 34af09d as shipped: the whitespace scan 1.07 -> 0.72 ns/byte
  (0.90 -> 0.72 with A padded too); json.parse from str +2% to +8% on
  all five files; book-list parse stage 1157 -> 1096 us; stringify equal
  or faster except canada 23.2 -> 22.9 MB/s, within its range. Programs:
  zlib 0.88x, sha1 0.89x, sha256 0.91x, the rest 0.99-1.005x; code
  against code (both padded) every program is at 0.98-1.01x
  (docs/perf-board.md, "JF2 measurements"). json.m31 is unchanged: its
  loops need no `const` (docs/const-decision.md).

### Changed (feat/json-fast JF1: runtime and library fast paths)

- **json.parse returns an unescaped string as one substr.** `string()`
  makes no List and no join unless the string has an escape
  (`escaped_string()` takes over then). Errors and output unchanged.
  `rt_str_join` still returns a new str for one part: sharing the part
  made a joined str that is sent to another thread trap
  (corpus/core/982).
- **`str.size()` is inline** (`rt_len` in rt.h), and src/middle/hoist.rs
  hoists a `str` read with `byte_at` out of a loop even when the loop
  calls something: a `str` never changes. Array, List and bytes still need
  a loop with nothing opaque in it.
- **The refcount fast path is inline.** `rc_inc`, and `rc_dec`'s
  immortal test and decrement, are `static inline` in rt.h. What can free
  stays in rt.c: `rc_release_last` (the count reached zero) and
  `rt_chan_retain`/`rt_chan_release`. docs/ir-v0.md §7.1's rule is now
  "`free` must stay out of line", and the gates.sh check "runtime stays
  separate TU" refuses a `free`/`realloc` call in rt.h. LTO stays off.
- **The rt.h element and size accessors are `always_inline`, and
  `rt_chan_retain`/`rt_chan_release` are cold.** With the refcount fast
  path inline, gcc had stopped inlining `rt_bytes_get`, `rt_index_get`
  and `rt_check_mutable` in large functions, and sha1 was 1-3% slower.
  Now sha1 is 0.947x and sha256 0.914x of cb450fb.
- **`rt_bytes_utf8` is aligned to 64 bytes**, so where the linker puts
  it no longer decides whether `bytes.utf8` runs at 118 or 172 us on the
  book list.
- Together, against cb450fb: parse from bytes 1.10x to 1.60x faster,
  stringify up to 1.15x (canada unchanged), the book-list parse stage
  1988 -> 1175 us. trees 0.927x, zlib 0.967x, sha1 0.947x, sha256
  0.914x, valenum-result 0.994x. valenum-option measures 1.02-1.04x; its
  loop is the same machine code at a different address, and stage 3
  padded to that address is as slow (bench/json/results/jf1.md, "Fix
  round"). Emitting functions `static` (audit item 5a) was measured and
  left out: sha1 and sha256 were 2-5% slower with it.

### Added (feat/json-fast J7: scalar levers)

- **`int` bit methods**: `count_ones()`, `trailing_zeros()` and
  `leading_zeros()` over the 64-bit pattern (reference.md §6.5a). 0 gives
  64 zeros either way, nothing traps. Each is one pure IR instruction
  (`Inst::BitCount`), emitted as the C builtin with the zero case guarded.
  lib/__floatfmt.m31's software `leading_zeros` is gone; it uses the
  method. corpus/core/981.
- **`str.byte_at` is inline.** `rt_str_byte_at` moved from rt.c to a
  `static inline` in rt.h, and src/middle/hoist.rs reads a `str`'s data
  pointer and length once before a loop it already hoists `bytes` out of
  (`rt_str_data_addr`, `rt_str_byte_at_ptr`). Same trap, same message.
  The hoist also accepts the frozen check ahead of a field store
  (`rt_check_mutable`), so a scanner that keeps its position in an object
  field is hoisted too. json.parse, json.m31 unchanged: 1.13x to 1.22x
  from bytes, the byte scan 2.6x to 3.0x (bench/json/results/j7.md).

### Fixed (neo_reader R6: run queue memory)

- **Servers keep flat memory without `LANG_GLOBAL_QUEUE_CAP`.** The
  scheduler's global run queue was a ring allocated at its full capacity,
  1 Mi slots (8 MiB) in every compiled program, which became resident as it
  turned the first time: about 8 MiB of apparent growth over a server's
  first million wake-ups. The ring now starts at 256 slots and doubles, up
  to the capacity, only when a push finds it full. The capacity and its
  backpressure are unchanged. `tests/chan/test_chan_churn.sh` now runs
  without the variable (5804 KiB grew to 7980 KiB before; flat now) and
  `runtime/tests/scheduler_test.c` checks that 1000 queued spawns run once
  each, in order, across three growths.

### Fixed (feat/m31-fixes)

- **Channels are freed.** A channel used to be immortal, so a reply channel
  per request leaked about 230 bytes each (a million: 12.8 MiB of resident
  memory grew to 237 MiB). It now has an atomic count of its own and is
  freed with its last reference, releasing any values still queued in it.
  Crossing a thread boundary retains a channel instead of moving it.
  `rt_chan_new` takes a second argument, whether a slot is an object.
  corpus/core/1371, `tests/chan/test_chan_churn.sh` (flat RSS over a
  million channels, ASan+UBSan clean), and LeakSanitizer no longer
  suppresses channels.

### Added (feat/m31-fixes)

- **`json.Value` accessors**: `get(key)` (`Option<Value>`), `member(key)`
  (`Null` when missing, for chaining), `members()`, `items()`, the typed
  getters `text()`, `integer()`, `number()` (an `Int` widened too),
  `boolean()`, `array()` and `object()` -- each `None` for any other kind of
  value -- `is_null()`, and `deep_copy()`, a copy sharing nothing that may
  be sent while the original is kept (iterative, depth-bounded like
  `parse`). Replaces the private helpers neo_reader (`NR_store`) and comfy2
  (`C2_json`) each carried. corpus/modules/stdlib-json-access,
  corpus/traps/1410.

### Added (neo_reader PDF stage 2)

- **`zlib.deflate`, real DEFLATE compression**: LZ77 over a 32 KiB window
  (three-octet hash chains, at most 48 candidates, the longest match
  greedily) and, per block of 16,384 symbols, whichever is smallest of
  dynamic Huffman codes (lengths limited to 15 and 7 bits), the fixed codes
  or stored blocks. `zlib.compress` now uses it (header `78 9C`) instead of
  stored blocks; its output is still read by any inflater. Within 10% of
  Python's zlib at level 6 on text, structured and mixed data, and never
  more than 5 octets per 64 KiB larger than random input
  (`tests/compress/test_deflate.sh`, read back by Python's zlib).
- **`image.png`**: `png.encode(width, height, channels, pixels)` writes an
  8-bit gray, gray+alpha, RGB or RGBA PNG: each row takes the filter with
  the smallest sum of absolute values, one IDAT through `zlib.compress`, a
  CRC-32 on every chunk, no ancillary chunks. `tests/image/test_png.sh`
  decodes every file independently (and with Pillow when installed).
  A new group, `image` (docs/stdlib-layout-decision.md).
- **Faster on runs** (neo_reader PDF stage 3): `zlib.deflate` hashes
  only the last three positions of a match longer than 32 octets (zlib's
  max_insert_length, keeping a run at distance 1), and `png.encode` gives a row that repeats the one
  above it filter Up without trying the five. A 400 x 87,114 white RGB
  image encodes in 0.9 s instead of 8.5 s. Runs and zeros compress as
  before; still within 10% of Python's zlib at level 6.

### Added

- **`compress.zlib`**: DEFLATE (RFC 1951) and zlib (RFC 1950) decoding --
  `inflate`, `inflate_at`, `decompress`, `decompress_at`, `adler32` -- and
  the stored-block writers `deflate_stored` and `compress`. Promoted from
  gitui's `GIT_zlib.m31`, behaviour unchanged, `limit:` kept as the
  zip-bomb guard. Checked against Python's zlib (`tests/compress/test_zlib.sh`)
  and against real EPUB/CBZ entries (`tests/compress/test_library_zip.sh`).
- **`hash.crc32`**: the zip/gzip/PNG CRC-32, `sum` and the running
  `update(crc, data, start:, end:)`. `tests/hash/test_crc32.sh`.
- **`io.File.sync()`** and **`fs.sync_directory(path)`**: fsync(2) on a file,
  and on a directory so a rename is durable -- the two halves of an atomic
  replace. A new sys-layer call, `sys_fsync` (libc `fsync`; raw `fsync` 74
  on x86-64, 82 on aarch64 and riscv64), and its primitive `__fsync`.
  `tests/fs/test_sync.sh` traces the calls.
- **`net.httpfile`**: `parse_range` and `select_range` (one byte range,
  RFC 9110 §14: multi-range and malformed fields ignored, 416 past the end,
  `If-Range`), `etag`, and `serve_file`, which streams a file -- whole, as
  one range, or a 416 -- through `http.start_response` in 64 KiB pieces.
  `tests/http/test_range.sh`.
- **`crypto.bcrypt`**: `is_match(password, stored)`, `hash(password, cost)`
  and `hash_with_salt` for `$2a$`/`$2b$`/`$2y$` password hashes, OpenBSD's
  algorithm (72-octet cut, NUL refused, constant-time comparison). Checked
  against crypt_blowfish's published vectors and libxcrypt at costs 4 and 12
  (`tests/bcrypt/test.sh`); a cost-12 check takes about 0.45 s.
- **`crypto.blowfish`**: the Blowfish core (initial state, EksBlowfish key
  schedule, block encryption) that `bcrypt` and `bcryptpbkdf` now share.

### Changed (neo_reader R6: fast JSON)

- **`json.stringify` is about 4.5x faster**, with byte-identical output.
  neo_reader's book list (245 books, 154 KB) went from 2.0 ms to 0.42 ms;
  20,000 small objects from 45 ms to 16 ms; long strings with escapes 8x,
  without 12x. What it cost before: a `Job` per value, each carrying three
  freshly made empty containers; every object's keys copied, sorted and
  every value looked up again; and a byte loop in the language over every
  string. Now a scalar is written where it is met, the last object shape
  (keys in table order) is kept so a list of records sorts its keys once,
  and the pieces are joined by a new runtime builder, `rt_json_join`
  (`prim __json_join`), which quotes and escapes the marked pieces eight
  bytes at a time as it copies them. An object is tested against the last
  shape by a second builder, `rt_json_record` (`prim __json_record`), which
  walks the table once and hands back its values, so a record of a known
  shape makes no list of its keys. The escaping rules are unchanged.
  Checked against the previous build on 2,517 random documents and 321 real
  ones, indent 0, 2 and 4, `TooDeep` and `NotFinite` included.
- **Small maps rehash once on the way to a dozen entries, not twice**: a
  table below 32 slots quadruples when it grows (8 to 32) instead of
  doubling. Building a 12-field record costs about 12% less.
  `Map.keys()` and `Map.values()` size their list once.

### Compatibility and corrections (neo_reader R6 review)

- **Small maps take more memory and iterate in a new order.** With the
  quadrupling above, a map of 6 to 11 entries now has 32 slots instead of
  16: about twice the table memory, and building a 6- or 7-field record is
  about 5% slower. Its iteration order (`keys()`, `values()`, `for`)
  changes with the slot count; map order was never insertion order, so
  code must not rely on it.
- **Shadowing rule pinned (H2):** corpus/modules/1504 (a library's locals do
  not see its importer's names) and corpus/modules/1505 (a module's own
  function blocks a local of the same name in that module) pin the
  per-module shadowing rule that `compress.zlib`'s decoder relies on.
- **Correction to affd767's commit message:** it says clean builds of
  35176bf pass the deflate tests. They do not: 35176bf fails
  `tests/compress/test_deflate.sh` on runs.bin (383 octets against 107)
  and zeros.bin (916 against 221). 8b1103a fixed it by keeping runs at
  distance 1 in the long-match shortcut.

### c-parity (perf/c-parity)

The C-parity work (docs/c-parity.md). Same programs, same output; faster.

#### Added

- **`math.fma(x, y, addend)`**: `x * y + addend` rounded once, as C's `fma`, exact
  (bound 0 in tests/math/bounds.txt). Written in the language like the rest
  of `math`, and compiled to the CPU's fused multiply-add where there is
  one (below).

#### Changed

- **`math.sqrt`, `trunc`, `floor`, `ceil`, `round`, `fabs`, `copysign` and
  `fma` are CPU instructions**: the compiler replaces each body with a
  `static inline` runtime helper (`sqrtsd`, `roundsd` with SSE4.1 or an
  exact int64 round trip without it, `fsqrt`/`frint*`/`fmadd` on aarch64;
  never a libm call, so nothing new to link). The m31 bodies stay as the
  specification: tests/math/test_ulp.sh builds its driver both ways
  (`M31C_MATH_SPEC=1` keeps the m31 bodies) and requires the same bits on
  all 106,473 cases. `math.sqrt` went from 47 ns to 2.3 ns a call.
  corpus/modules/stdlib-math-builtins checks every helper bit for bit
  against the C library at signed zeros, halves, 2^52, 2^63, subnormals,
  infinities, NaN and fma's single-rounding cases, under gcc and clang at
  -O0 and -O2.
- **`math` is faster with the same bits**: powers of two and exponents come
  from the bit pattern instead of loops of halving, `log`'s series has no
  divisions, and `sin`, `cos`, `tan`, `log` and `pow` no longer allocate
  (their internal pair and triple are value enums now). Every answer of
  every function in the sweep is bit for bit what 0.15.0 gave before the
  `exp` and `log` changes below.
- **`exp` and `log` fast paths**: a 128-entry table and a short series
  each, large terms in double-double, one rounding at the end (error
  analysis in lib/math.m31, under 0.52 ulp). `exp` keeps the old
  double-double method near overflow and underflow, where its series is now
  a polynomial instead of seventeen divisions (also in `expm1`). The tables
  come from `tests/math/tables.py`, which `test_ulp.sh` checks.
  tests/math/bounds.txt is unchanged. Per call: `exp` 167 -> 25 ns, `log`
  110 -> 32 ns, `pow` 360 -> 124 ns, `sin` 59 -> 26 ns (libm: 8, 9, 23,
  12; `bench/parity/mathcall/`, docs/c-parity.md S1).
- **Text and format fast paths, same output** (docs/c-parity.md S2):
  `unicode.lower`, `upper` and `fold` map ASCII text a byte at a time
  (5.7 us -> 0.36 us on an 84-byte line) and skip the table searches for
  ASCII characters inside other text (about 2x); `x.to_fixed(places)` is
  one multiply and one shift when the scaled value fits in an `int` (670 ->
  341 ns, faster than `snprintf`); `text.split_whitespace` and
  `text.group_digits` read a `bytes` copy instead of a runtime call a
  byte, and `group_digits` builds its result in one buffer; `io.Writer.put`
  copies short text straight into its buffer (76 -> 51 ns).
  corpus/modules/stdlib-unicode-ascii and 5,040 new `to_fixed` edge cases
  in tests/text/fixed_oracle.py check them against CPython.
- **Retain and release are inline** (docs/c-parity.md F2): the fast path
  of `rc_inc` and `rc_dec` (the immortal test and the count update) is
  `static inline` in rt.h; only the last release (`rc_dec_last`: drop,
  release queue, `free`) is a call into rt.c, so no static literal is ever
  seen passed to `free()` and `-Wfree-nonheap-object` stays away. The rule
  gates.sh enforces is now "the free path is out of line" (docs/ir-v0.md
  §7.1); LTO stays off. dyncall -28% and nbody -34% m31 CPU time.
- **`float(n)` and `int(x)`** are inline in rt.h instead of calls into
  rt.c; only the out-of-range trap stays out of line.
- **Green-thread stacks**: the usable stack is `LANG_STACK_SIZE` minus
  32 KiB. The bottom 32 KiB is a guard zone the stack probe stops at, so
  that functions which skip the probe (small leaves, F3) always have room;
  a recursion traps 32 KiB earlier than before.

## 0.15.0 (2026-12-14)

The standard library round-out (docs/stdlib-roundout-decision.md): `io`,
`math` and `text` grow until a CLI tool, a data-munging script, numeric code
or a formatted report needs nothing else. Every name below was frozen in that
document before it was written.

### Added

- **`x.to_fixed(places)`**, a built-in method on `float`: exactly `places`
  digits after the point, correctly rounded from the exact binary value with
  ties to even -- CPython's `format(x, f'.{places}f')` byte for byte, so
  `2.675.to_fixed(2)` is `"2.67"` and `2.5.to_fixed(0)` is `"2"`. Never an
  exponent; no point when `places` is 0; `nan`, `inf`, `-inf`; a negative
  sign survives rounding to zero (`"-0.00"`). `places < 0` traps. Written in
  the language (`lib/__floatfmt.m31`, big-integer work on the existing limb
  helpers); on an `int` it is a compile error that says to write
  `float(n).to_fixed(places)`. Reference §6.5a.
- **`s.index_of(sub, from: i)`**: the optional named `from` (default 0)
  starts the search at byte offset `i`, in place, so a loop that resumes at
  `hit + sub.size()` stays linear. An empty `sub` is found at `i`; an offset
  out of range or inside a character traps, as `substr`'s does. Reference
  §6.5.
- **`io`**: `io.put(s)` writes text to standard output with no newline, in
  program order with `print`. `io.writer(target, capacity: 65536)` returns an
  `io.Writer`, a buffer in front of any `io.Stream`, with `w.write(b)`,
  `w.put(s)`, `w.flush()` and `w.close()`. A failed write is sticky (every
  later call returns the same `Err`), `close()` flushes and leaves the target
  open, a write after `close()` traps, and a `Writer` dropped while open
  flushes in its destructor.
- **`math`** constants `TAU`, `HALF_TAU` (pi) and `EULER` (e), the same bits
  as CPython's `math.tau`, `math.pi` and `math.e`. There is no `PI` and no
  `E`: those names do not pass the lint's naming rule, and the rule is
  unchanged.
- **`math`** float functions, each with a measured bound
  (`tests/math/bounds.txt`) and C99 Annex F special values: `sin`, `cos`,
  `tan` within 1 ulp over every finite double (Cody-Waite reduction below
  2^20, Payne-Hanek above); `asin`, `acos`, `atan` within 1 ulp; `atan2`,
  `sinh`, `cosh`, `tanh` within 2; `log2`, `log10`, `log1p`, `expm1`,
  `cbrt`, `hypot` within 1; `fmod` and `copysign` exact; `to_degrees` and
  `to_radians` bit-equal to CPython's `math.degrees` and `math.radians`.
- **`math`** integer helpers, exact: `gcd` and `lcm` (never negative, as
  Python's), `int_pow(base, exponent)` (traps on a negative exponent and on
  overflow, exactly where `base * base * ...` would), `clamp(value, low,
  high)` and `fclamp` (trap when `low > high`; `fclamp` also on a NaN bound).
- **`text.group_digits(number, sep: ",")`** puts a separator between every
  three digits of the leading digit run after an optional sign, so it serves
  `n.to_str()` and `x.to_fixed(p)` output alike: `"-1234.50"` becomes
  `"-1,234.50"`. Text with no leading digits comes back unchanged.
- **`text.unicode`**: `pad(text, columns, align, fill: " ")` and
  `wrap(text, columns)`, both counting terminal cells by `unicode.width`, and
  `enum Align { Left; Right; Center; }`, which names where the TEXT goes (as
  Python's `<`, `>`, `^`). `pad` never truncates and puts an odd `Center`
  cell on the right; `wrap` fills greedily and breaks an over-wide word at
  grapheme cluster boundaries. A negative `columns`, a `fill` that is not one
  cluster one cell wide, and `wrap` columns below 1 trap.
- **`tests/math/test_ulp.sh`**: builds `tests/math/driver.m31` with gcc and
  clang, requires both to print the same bits, and measures every `pub`
  float function of `lib/math.m31` against mpmath (200 bits, rounded once)
  on a fixed seeded sweep that includes subnormals, ±0, ±inf, NaN, 1e22,
  1e300 and 2^1023. It fails naming any function over its bound in
  `tests/math/bounds.txt`.
- **Standalone checkers**, run by hand (`gates.sh` does not call them):
  `tests/oracles/run_all.sh` re-runs every `corpus/modules/*/oracle.py`
  against its `main.out`, then the ulp harness,
  `tests/text/test_fixed_sweep.sh` (`to_fixed` against CPython) and
  `tests/io/test_seek.sh`; `tests/docs/check_docstrings.sh` checks from
  `m31c -doc` output that every public item of `io`, `math`, `text` and
  `text/*` has a docstring and is named in its module's header.
  `scripts/one.sh` runs a single corpus case through `scripts/run.sh`.
- Corpus: `stdlib-math-trig`, `stdlib-math-more`, `stdlib-math-int`,
  `stdlib-io-writer`, `stdlib-text-group`, `stdlib-unicode-layout`, four
  end-to-end programs written from `m31c -doc` output alone
  (`stdlib-e2e-wordfreq`, `-tsv`, `-geo`, `-report`), and traps for these
  caller's-bug checks: a write through an `io.Writer` after `close()`,
  `to_fixed` with negative places, `index_of` with `from:` inside a
  character or past the end, `unicode.pad` with negative columns or a fill
  that is not one narrow character, `unicode.wrap` to zero columns,
  `math.clamp` with `lo > hi`, and `math.int_pow` overflow.

### Changed

- **`./build.sh` and the `m31c -init` templates (`build.sh`, `test.sh`)
  compile with `-ffp-contract=off`**, as `scripts/run.sh` already did, so a C
  compiler cannot fuse `a * b + c` into one rounding. Float results are the
  same on targets with and without FMA, and `lib/math.m31`'s exact steps
  hold.
- **`math.log` is within 1 ulp and `math.pow` within 3** (1 for a whole
  exponent), measured. `log` measured 2 ulp and `pow` up to 199 ulp for a
  fractional exponent on a tiny or huge base (`pow(5e-324, -0.5)`); `log`
  and `exp` now work in double-double and round once at the end. Still no
  libm, no `prim` and no C anywhere in `lib/math.m31`.
- **`lib/text.m31`'s "NOT here" block** reverses two of its entries:
  `index_of_from` is now the built-in `s.index_of(sub, from:)`, and
  `center` and `wrap` are `unicode.pad(s, n, Align.Center)` and
  `unicode.wrap` -- in `unicode`, where that block already said cell
  widths belong. The other entries are unchanged.
- **`io` buffering is opt-in**: `File` stays unbuffered and has no `flush`;
  buffered writes are `io.writer(f)`, which has one. `io.Stream` stays one
  interface; `io.Writer` is a buffer in front of a `Stream`, not its write
  half.
- Docstrings: `unicode.width` now states its rules and its three known
  gaps (a skin tone after a non-emoji base, a bare U+FE0F, a lone regional
  indicator), which `pad` and `wrap` inherit; `regex.Group`, `regex.Match`,
  `math.is_nan`, `abs`, `min`, `max` and `regex.Regex` gained docstrings.
- docs/roadmap.md and docs/stdlib-decision.md describe `io`, `math` and
  `text` as they are after this release.

### Compatibility

- **New built-in methods:** `to_fixed` on `float`, and a named `from:` on
  `str.index_of`. A call `x.to_fixed(...)` on a `float` is now the
  built-in; `index_of` with any other named argument is still an error.
- **New module names** (listed under Added) are reached only qualified --
  `math.sin`, `io.put`, `unicode.Align` -- so none of them can collide with
  or shadow a name in a program, even one that declares its own `sin` or
  `pad`.
- **Float output can change in the last bit**: `math.log`, `math.exp` and
  `math.pow` now round once from double-double, so a program printing their
  results may print a different, closer neighbour than 0.14.2 did. A program
  built on an FMA target (arm64, or `-march=native`) may also print
  different float bits, because `-ffp-contract=off` stops fusion its earlier
  builds had. x86-64 without `-march` has no FMA and is unaffected by the
  flag.
- Projects generated by an earlier `m31c -init` keep their `build.sh` and
  `test.sh`; add `-ffp-contract=off` to their `cc` lines by hand to get the
  same float results as the corpus.

## 0.14.2 (2026-11-05)

### Fixed

- **macOS arm64: `m31c` aborted ("Abort trap: 6") on a program nested at the
  limit** (`corpus/core/055-nesting-at-limit.m31`), 0.14.0 and 0.14.1. The
  recursive passes overflowed the 8 MB main-thread stack before the
  `nesting too deep` check could speak. The compiler now does its work on a
  thread with a 256 MB stack (reserved, not touched until used), so the
  limit's diagnostic fires first on every host. A test compiles the at-limit
  program under `ulimit -s 512`.

## 0.14.1 (2026-11-05)

### Changed

- The `m31c -init` templates (`test.yml`, `release-app.yml`) run their macOS
  job on `macos-15`; GitHub retired `macos-14`. Projects already generated
  keep their workflow files and need the same one-word change.

### Compatibility

- Repositories that bump past 0.13.x must have no stray `///` or `/** */`
  above statements, before an `import`, inside a function body, or detached
  from a declaration by a blank line: since 0.14.0 such a doc comment is the
  error `doc comment is not attached to a declaration`. Change those to `//`
  (or `/* */`) before bumping; a `///` directly above a declaration is
  fine. Older compilers read `///` and `/**` as plain comments, so the change
  is safe to make first.

## 0.14.0 (2026-11-05)

### Added

- **Docstrings** (docs/docstrings-decision.md): `///` (one line) and
  `/** ... */` (many), alone on their line, document the declaration directly
  below -- a function or method, a type, enum or interface, an enum variant,
  a field, an interface method, a module `const`, a `prim`, a module-level
  variable. The front end records the normalised text on the AST node
  (`doc: Option<String>`); nothing after it looks at it, so the emitted C is
  the same with or without docstrings. `////`, `/**/`, `/***` and a trailing
  `///` stay plain comments. A doc comment attached to nothing -- end of
  file, before a statement or an `import`, in a body, or separated from the
  declaration by a blank line -- is an error: `doc comment is not attached to
  a declaration`. The formatter keeps docstrings byte for byte above their
  item, and a block comment's continuation lines keep their layout relative
  to the `/*` (a ` * ` gutter used to be flattened).
- **`m31c -doc <file|dir>...`** prints markdown for the public items with
  their signatures and docstrings. Private items, module-level variables and
  module-level docs are not covered.
- **The comment rule:** `m31c -lint` reports a comment longer than one line
  that is not a block comment -- two or more consecutive own-line `//` (or
  `///`) lines at one indent -- suggesting `/* ... */`, or `/** ... */` above a
  declaration. A single line, a trailing comment and a `// ----` divider are
  fine. **`m31c -lint --fix`** rewrites the runs in place, line for line (so
  no diagnostic position moves) and idempotently; a run whose text holds `*/`
  is left and reported. `gates.sh` enforces the rule on lib, tests, examples,
  runtime and bench.

### Changed

- `lib/` and the other linted trees were migrated by `--fix`: 164 files, every
  multi-line `//`/`///` run is now a block comment. Four stdlib comments
  (`lib/crypto/ecdsa.m31`, `lib/crypto/rsa.m31`, `lib/fs.m31`) had `*/` in
  their examples and were reworded by hand.
- `lib/term.m31`'s 77-line `///` module header before `import` is a plain `//`
  header: a doc comment before `import` is a detached doc comment now.
- GitHub Actions macOS jobs run on `macos-15` (GitHub retired `macos-14`).

### Compatibility

- A `///` is a plain `//` comment and a `/**` a plain block comment to every
  earlier `m31c`, so a library that adopts docstrings still builds with one.
  What 0.14.0 adds is the refusal of a doc comment that documents nothing: a
  tree that wrote `///` above statements, in bodies or before `import` must
  change those to `//` before it builds with 0.14.0.

## 0.13.0 (2026-11-04)

### Added

- **Heap watch** (docs/heap-watch-design.md): a ledger of the heap by
  allocation site, epoch close and trace, in a **heap watch build** -- the
  program and the runtime compiled with `-DRT_HEAPWATCH`, which
  `./build.sh prog.m31 --heapwatch` does. **A default build has none of it**:
  every hook is a macro that is nothing, the runtime's hooks and
  `runtime/heapwatch.c` are compiled out, and `rc_inc`, `rc_dec`,
  `rt_alloc` and the runtime's stores are the same machine code as in
  0.12.0. `M31_HEAPWATCH` picks a heap watch build's mode at start:
  `ledger` (the default), `full`, or `0`.
- **The ledger.** A heap watch build samples what it allocates -- by bytes,
  one object in every `M31_HEAPWATCH_SAMPLE` bytes (64 KiB) on average, at a
  random point each time, as tcmalloc's and heapprofd's profilers do -- and
  counts the sampled objects, weighted by how many each stands for, by site,
  a (type, source line) pair, in a file it maps, `<program>.<pid>.ledger`
  under `$M31_HEAPWATCH_DIR` (default `${TMPDIR:-/tmp}/m31-heapwatch-<uid>`).
  A counter update is a plain store into the mapping, so the ledger
  survives a crash or `kill -9` with no exit hook. Each site learns how long
  its objects normally live; once a minute a site whose oldest survivor is
  older than max(10 minutes, 10 x its own p99 lifetime) is a SUSPECT,
  written to `<program>.<pid>.suspects` when it becomes one and each time
  its survivors double in age again. `M31_HEAPWATCH_SAMPLE=1` counts every
  object exactly. Nothing is walked and nothing is freed.
- **`m31c -heapwatch <ledger|pid>`** reads a ledger, from a running
  process or a dead one, and lists suspects, sites that never freed
  anything, and what is marked as living long on purpose; a sampled
  ledger's counts are estimates, and it says so.
- **Long-lived on purpose:** `M31_AGE=Type:forever`,
  `M31_AGE=Type@file.m31:40:forever` (or a duration, `10m`), the same in a
  file named by `M31_HEAPWATCH_CONF`, and `heapwatch.forever(x)` in code
  (new module `lib/heapwatch.m31`), which returns `x`.
  `M31_HEAPWATCH_MIN`, `M31_HEAPWATCH_FACTOR` tune the threshold. A clean
  exit with nothing to report removes the files (`M31_HEAPWATCH_KEEP=1`
  keeps them); a program removes the ledgers of dead processes of its own
  name beyond the newest 8.
- **Trace -- who holds it.** For the types it is asked to watch, a heap
  watch build records reference edges as stores make and break them -- no
  heap walk -- and writes the paths that keep a suspect's old objects alive
  to `<program>.<pid>.trace`: through holders that are traced too, up to
  `--depth` levels, to a cycle (`<- cycle`), or to an object only a local
  holds. On at start with `M31_HEAPWATCH_TRACE=Conn,Session@app/session.m31:12`,
  or in a running process with `m31c -heapwatch <pid> --trace Conn`
  (`--untrace`, `--depth N`), through the ledger's control page. `--paths`
  prints the trace file.
- **Epoch close** (`M31_HEAPWATCH=full`). Every task is an epoch -- the
  program's own statements as `"main"`, each spawned thread under its
  function's name -- and `heapwatch.epoch(name, () => body)` /
  `heapwatch.epoch_of(name, () => value)` open one inside a task. Whatever an
  epoch made and still holds alive when it ends is held only by other
  objects of the same epoch: a leaked cycle, reported at once with how many
  objects and the sites of the sampled ones (every site, with
  `M31_HEAPWATCH_SAMPLE=1`), to the suspect log, the ledger's table of
  epochs and, for a traced type, the trace file with who holds them. An
  object leaves its epoch legitimately by being stored into an older object
  (it and everything younger it reaches are adopted), sent to another
  thread, or returned by `epoch_of`. **In a heap watch test build --
  `-DRC_DEBUG` too, as the corpus's `-O0` builds are -- epoch close is on,
  every object is sampled, and an epoch that closes with leaks traps**,
  naming the sites (`M31_HEAPWATCH_TRAP=1` or `0` overrides), so every
  corpus program closing clean is a gate (corpus `1401`, `1405`; traps
  `1402` to `1404`).
- **What it costs** (docs/heap-watch-design.md, "Cost"; the user guide is
  docs/heap-watch.md), against 0.12.0 on the five allocation- and
  store-bound benchmarks, median of 11 interleaved runs: the default build
  nothing -- its runtime and the C of all 306 corpus, example and benchmark
  programs are the same machine code as 0.12.0's, at `-O0` and `-O2` (612
  of 612; `bench/heapwatch/identity.sh <0.12.0 tree>` repeats the proof); a
  heap watch build +2 % to +5 % in instructions with the ledger, within
  noise in time (-3 % to +5 %), and +10 % to +23 % in instructions and +5 %
  to +23 % in time with epoch close as well. A round of further optimisation
  was measured and none of it kept (the design doc says why).

### Changed

- **The corpus runs every program both ways**: its `-O0` builds are heap
  watch test builds and its `-O2` builds default builds, which must print
  the same; a test whose point is heap watch (a `.heapwatch` file beside it)
  is a heap watch build every time. `scripts/sanitize.sh` builds every other
  program with heap watch. A gate checks that a default build has no heap
  watch code in the runtime or in a program.
- **The corpus and sanitizer runs compile the runtime once per build** and
  link it into each test, instead of compiling `rt.c` into every test binary
  four times.
- **Every allocation site of a user type has its own TypeInfo** in a heap
  watch build, a copy of the type's with a ledger slot, its source line and
  a table of its reference fields; a TypeInfo has those fields in every
  build, as static data.

## 0.12.0 (2026-10-22)

### Fixed before release

- The assembly kernel files carry a `.note.GNU-stack` section on their own (the
  CI linker warned about an executable stack), and the kernel gate prints the
  full build output on failure.
- Apple arm64: kernel labels are defined with an assembler `.macro` (Apple's
  assembler takes `;` as a comment). **macOS builds run the m31 crypto code by
  default**: `RT_HAVE_KERNELS` is 0 on Darwin unless `-DRT_DARWIN_KERNELS`, the
  kernel files are not assembled there, and an informational macOS CI step
  (`runtime/tests/darwin_kernels_test.sh`) tests the opt-in.
- `accel.features()` is 0, not "everything", on a target without kernels; the
  emitted absent-kernel branch no longer trips `-Wunused-but-set-variable`.

### Added

- **`prim "c"`: a compiler-checked call of an assembly or C-ABI function from
  library code** (docs/ffi-decision.md). `prim "c" nonblocking void
  __k_xor(out bytes dst[o .. o + n], in bytes a[o .. o + n], int n, range int o);`
  declares a callee `rt_k_xor` that takes integers and pointers. Each span
  parameter (`in`, `out`, `inout`; `bytes` or `Array<int>`; its range written
  at the parameter, over `+`, `*` and the declaration's `int` parameters) is
  turned into a pointer by compiler-emitted code after an overflow-checked
  range check against the object's size, an `out`/`inout` span's object is
  checked mutable, and `int n in A | B` restricts a scalar; a failure traps
  naming the callee and the parameter. No raw pointer exists in m31 source.
  `nonblocking` skips the blocking-FFI wrap and the spawn warning for that
  callee. A target without kernels (`RT_HAVE_KERNELS` 0) gets no call: an `int`
  callee answers -1, a `void` one traps. Still library-only and still refused
  elsewhere with the `prim` diagnostic; no new keyword. The assembly stays in
  `runtime/*.S` files `#include`d by `ctx_switch_<arch>.S`, so no build script
  changed. Test kernels in `runtime/ffitest_{x86_64,aarch64}.S`, imported as
  `ffitest` only under `M31C_FFITEST` (set by `scripts/run.sh` and
  `scripts/sanitize.sh`); corpus `core/1360`, traps `1360`-`1366`, errors
  `1367` and `1368`, and the new `runtime/tests/ffi_test.sh` gate (kernels
  natively and under qemu-aarch64, declared symbols defined on every
  architecture, the absent path, the spawn warning).

### Changed

- **Crypto acceleration: assembly kernels, no C** (docs/CRYPTO-ACCEL.md,
  docs/CRYPTO-PERF.md). AES-NI/PCLMUL and ARMv8 AES/PMULL AES and GHASH, SSE2
  and NEON ChaCha20, `mulq`/`umulh` Poly1305, SHA-NI and ARMv8 SHA-1/SHA-256,
  scalar SHA-512 and the GF(2^255-19) multiply/add/subtract, plus the m31-side
  restructuring that makes the portable path faster too (SHA-512 0.86 -> 286
  MiB/s, AES-GCM 0.59 -> about 900 MiB/s, ChaCha20-Poly1305 9.6 -> 556,
  X25519 5.7 -> 0.3 ms). The kernels are called through `prim "c"`
  declarations in `lib/crypto/`, so `runtime/crypto_glue.c` does not exist: the
  compiler emits the range checks. CPU detection is the new `crypto.accel`
  module (`cpuid` through an assembly function on x86-64, `AT_HWCAP` from
  `/proc/self/auxv` on aarch64 Linux, a static assumption on Apple silicon),
  and `M31_CRYPTO_ACCEL` (`off`, or `-aes,-sha256,-sha512,-sha1,-chacha,-poly,-fe`)
  is read in m31. `aes.Cipher.ctr_xor` and `ctr_xor_at` are now `did_ctr_xor`
  and `did_ctr_xor_at` (the naming lint wants a prefix on a function that
  returns `bool`). New tests: `tests/cryptodiff` (about a thousand edge-size
  cases against hashlib and OpenSSL, kernels on and off),
  `runtime/tests/crypto_kernels_test.py`, corpus `core/1369`. New benchmark:
  `bench/crypto`.

## 0.11.0 (2026-10-21)

### Added

- **`const` parameters.** `int total(const List<int> xs)` takes only an
  argument that is already frozen: a `const` local, a module constant, a
  name in an active `const` block, a `const` parameter of the caller, or a
  field or element of any of them. Anything else is a compile error that
  says how to freeze it for the call (`const buf { total(buf); }`). The
  check is static, so the parameter costs nothing at run time; inside the
  function the name is `const`, nothing can be changed through it, and no
  read out of it is held at any depth. `const` is part of the signature a
  method, function or lambda must match an interface by; a spawned
  function's `const` parameter needs a value frozen for good (a module
  constant or a `const` local); a `const` parameter of a type that can
  hold a resource is refused, and so is `const` on a field (reference §4.2;
  docs/const-decision.md, "`const` parameters, as implemented"; corpus
  `1322-const-parameters`, trap `1323`, errors `1324` and `1325`).
- **User-type module constants.** `const Point ORIGIN = Point(0, 0);` at
  the top level: a construction whose arguments are constant expressions is
  one itself, and the instance is laid out as static, immortal data like a
  collection constant -- nested types, collections and maps of them, a type
  that reaches itself, generic types, another module's types (`geo.Point(3,
  4)`), and field defaults, computed in the declaring module. Writes are
  refused where the compiler sees them and trap elsewhere, as for any
  constant. An enum, an interface field and a type with a destructor at any
  depth are refused (reference §4.5; docs/const-decision.md, "User-type
  module constants, as implemented"; corpus `1326`, trap `1327`, modules
  `1328`, errors `765` (now an enum field) and `1329`).
- **`const` types.** `const type Money { .. }`: every instance is frozen,
  deeply, at its construction, by the snapshot a `const` binding takes --
  frozen in place when fresh, deep-copied where a part is held elsewhere.
  Fields may be of any type. A change through any chain that passes through
  an instance, including a bare field in one of its methods, is a compile
  error, and one the compiler cannot see traps; `this` is frozen in its
  methods, reads out of an instance are not held, a value of one passes a
  `const` parameter and `spawn`, and `clone` gives the value itself. A
  `const type` that can hold a resource is refused, and one holding a
  resource behind an interface traps at construction; `const` on an
  interface, enum or distinct type is refused (reference §3.3a;
  docs/const-decision.md, "`const` types, as implemented"; corpus `1330`,
  traps `1331` and `1332`, errors `1333` and `1334`).
- **Recorded: a constant holds no I/O.** A value that owns a resource is
  refused in every permanent form of `const`; inside a `const` block,
  using one traps, as in 0.10.0, by design (docs/const-decision.md,
  "Constants hold no I/O").

## 0.10.0 (2026-10-21)

### Changed

- **A `const` block freezes everything the named value reaches.** It froze
  the named object alone, so inside `const h { .. }` a store into `h.p`
  trapped but one into `h.q.p` -- made through a parameter, where the
  compiler cannot see it -- did not. Now every object reachable from `h` is
  frozen for the block, and on the way out exactly the objects this block
  froze are thawed: anything frozen before it began (a module constant, a
  `const` binding, an enclosing block, a block in a caller) stays frozen.
  The objects a block takes are marked with a new header bit, `RC_HELD`,
  beside `RC_FROZEN`, and listed for the exit; the walk stops at anything
  already frozen, which also ends it on a cycle. It costs a walk of the part
  of the graph not frozen yet at entry and a pass over it at exit; a value
  with no references, such as a `bytes` buffer, still costs a flag set and
  cleared (docs/const-decision.md, "The deep freeze, as implemented";
  reference §4.1a).
- **A `const` binding inside a `const` block copies what the block froze.**
  `rt_snapshot` shared any part that was already frozen, including one only
  a block had frozen, so after `const b { const T c = b; }` the constant
  changed when `b` did. It now shares only parts frozen for good and copies
  the rest, so that binding costs a deep copy of `b`; one that reaches a
  value owning a resource traps, as it does outside a block.
- **Any chain read out of a frozen local or parameter is passed without a
  retain.** 0.9.1 skipped the hold for one step out of a `const` local or a
  name in an active `const` block; with the freeze deep, `h.q.p`,
  `h.ps[i].x` and promoted fields are skipped too. Reads through `this` are
  still held (`frozen_place` in src/middle/lower/hold.rs; corpus
  `1315-const-block-deep-freeze`, traps `1316` to `1321`).

## 0.9.1 (2026-10-20)

### Changed

- **A field or element of a frozen object is passed without a retain.** A
  call argument (or any other operand) read out of a place is held -- an
  `rc_inc` after the load and an `rc_dec` after the operation -- so the callee
  cannot free it by overwriting the place (docs/ir-v0.md §5.1). A place in a
  frozen object cannot be overwritten, since the store traps first, so that
  pair is now skipped for any chain of elements read out of a module constant
  (`T[i][j]`), and for one step -- a field declared on the type, or a List or
  Array element -- out of a local or parameter that an active `const` block
  names or that a `const` declaration bound (`const h { f(h.p, h); }`). Deeper
  reads (`h.q.p`, `h.ps[i]`), promoted fields and fields read through `this`
  are still held: a `const` block freezes the named object alone, and a
  snapshot can share a part only a `const` block froze
  (`frozen_place` in src/middle/lower/hold.rs; corpus
  `1313-frozen-place-argument-is-not-held`, trap
  `1314-frozen-place-argument-overwrite-traps`).

## 0.9.0 (2026-10-19)

Additive; nothing existing changes.

### Added

- `term.Reader.read_keys(timeout_ms, escape_ms)`: `read` with the escape wait
  as its own number. A held incomplete prefix (a lone ESC, half of
  `ESC [ 1 ; 5 A`) is resolved only after `escape_ms` of no further input,
  restarted by every arrival, and `timeout_ms` bounds the call: when it runs
  out first the answer is `Timeout` and the prefix stays held with its
  escape wait still running, so the next call continues it. A loop with a
  ticker passes its tick as `timeout_ms` and a fixed 25 to 50 as
  `escape_ms`: a lone Escape no longer takes 1 to one tick to resolve
  and a sequence split by a slow link no longer comes out as Escape plus characters.
  Zero and negative values are documented on the method. `read` is
  unchanged. `Reader.pending()` already existed and says whether a prefix is
  held. Tested by `runtime/tests/term_keys_wait_test.sh` (a pipe with delayed
  writes), which `gates.sh` runs.

## 0.8.1 (2026-10-19)

### Fixed

- **`if (c) { x = v; } else { x = v; }` never wrote `x`.** The join of an `if`
  decided which variables to carry as block parameters by asking whether the
  two arms disagreed, and two arms that agreed on a new value were treated as
  "unchanged", so `x` came out of the `if` with its old value. It now also
  compares with the value from before the `if`
  (`lower_if`, corpus `1306-if-same-assignment-both-arms`).
- **Assigning a parameter or a `case V(T x)` binding inside a loop or an `if`
  freed memory still in use** (use-after-free, a double free, glibc's
  `malloc(): unaligned tcache chunk detected`). Those names are borrowed, and
  the first assignment took ownership -- registered in the innermost block, so
  the new value was released when that block ended while the name lived on.
  A parameter or payload binding the body assigns is now owned from entry (one
  retain), so every assignment is an ordinary release-old, retain-new. A
  reassigned payload binding is also no longer a slot a `send` could take out
  of the enum (corpus `1307-assign-borrowed-in-nested-block`; found only by
  the sanitizer gate).

## 0.8.0 (2026-10-19)

### Added -- `SHA256SUMS` on every release

The release workflow now publishes a `SHA256SUMS` file beside the platform
tarballs, so an installer can check what it downloads. v0.7.0 has one
uploaded by hand.

### Added

- `sshclient.connect_detailed`: `connect_configured` with the failure as data
  (`ConnectFailure`: `UnknownHost(PendingHost)`, `HostKeyChanged`,
  `HostKeyRevoked`, `Other(str)`), so a program can show a confirm overlay
  instead of parsing a line. `PendingHost` carries the resolved host, port, key
  type, fingerprint and `known_hosts` path and has `record()` for after the
  person said yes. `Detail(is_silent: true)` collects `Warning:` lines instead
  of writing to standard error; `is_quiet` is passed through. Never prompts
  unless `is_interactive`, and never trusts a host key on its own: the
  host-key policy is unchanged, only reported (`docs/ssh-decision.md`,
  "Structured connection failures").
- `sshclient.resolve`: the host, port, user, identity files, `UserKnownHostsFile`
  and `StrictHostKeyChecking` a destination resolves to, after `Include`
  expansion, without connecting.
- `sshconnect.connect_reporting` and `sshconnect.resolve` under them.
  `connect_configured`, `sshconnect.connect`, `Error` and `m31ssh`, `m31scp`,
  `m31sftp` are unchanged.
- `fs.getcwd()` -> `Result<str, io.Error>`: the current directory as an
  absolute path, from a new sys-layer primitive `sys_getcwd` (`getcwd` 79 /
  17 on the raw backend, `getcwd(3)` on libc, which is the only route on
  macOS). A removed current directory is `NotFound`; a path past the
  kernel's 4096 is `Other(36)` on the raw backend.

### Fixed

- `fs.realpath` of a relative path (and `fs.realpath(".")`) no longer reads
  `/proc/self/cwd`: it works on macOS, where it was `Other(38)`, and the
  `Other(38)` fallback is gone. A removed current directory is `NotFound`
  instead of a stale name.

## 0.6.0 (unreleased)

## 0.7.0 (2026-10-18)

### Added -- streamed bodies on the server side

`lib/net/http.m31` can now serve a body larger than memory in both
directions, which a git server, a proxy or an upload endpoint needs:

- **`http.read_request_stream(stream)`** reads and checks a request head
  exactly as `read_request` does and leaves the body on the stream.
  `RequestStream.read(n)` hands it over a piece at a time, through the same
  chunked and Content-Length decoder `BodyStream` uses; there is no ceiling.
  `RequestStream.request()` is the head, `is_finished()` says the stream is at
  the next request.
- **`http.start_response(stream, req, resp, keep_alive)`** writes the head and
  returns a `BodyWriter`: `write(bytes)` sends a piece, `finish()` ends the
  body. Chunked for a 1.1 peer; a caller's own `Content-Length` is enforced in
  both directions (`Framing`, and the connection is marked not reusable);
  nothing is sent for `HEAD`, 1xx, 204 and 304; a 1.0 peer gets a body that
  ends when the connection closes. `BodyWriter.is_keep_alive()` reports the
  outcome.
- `serve` and `Handler` are unchanged and still buffer: a streaming server
  writes its own loop, because only it knows whether an unread body means
  drain or close.

### Changed -- `crypto/sha512` over plain 64-bit words

`lib/crypto/sha512.m31` kept every word as a `Word64` object of two 32-bit
halves, because `>>` used to branch on its operand's sign. `rt_ishr` is
branchless now, so the words are plain `int`s with `wrapping_add`, and
nothing is allocated per block. A 5000-round SHA-512-crypt verify drops from
about 650 ms to about 30 ms; Ed25519, SHA-384 and TLS get the same speedup.
The API is unchanged, except that `digest` now restarts the hasher, so the
next `update` begins a new message (before, a hasher was unusable after
`digest`).

### Fixed

- `BodyStream` (`fetch_stream`, `read_response_stream`) refused a declared
  `Content-Length` above `MAX_BODY`, though it promises no ceiling. It now
  accepts any length.

## 0.6.0

### Changed -- one command-line grammar for everything

Every m31 program now speaks **Oro's `args` grammar**, exactly (oro's
`docs/reference.md`, "`args` -- written in Oro"; `docs/cli-conventions.md`):
one dash is a command (`-serve`, short `-s`), two dashes are an option
(`--out PATH`, `--out=PATH`, short `--o`), anything else is data; several
commands per line; `--help` is the only help (`-h`, `help`, `--h`, a lone `--`
are refused with a message that says what to write); no clustering, no
`--no-x`, no abbreviations (suggested, never accepted).

- **`m31c`** is `m31c -emit-c SRC --out OUT`, `-emit-ir`, `-fmt [--check]
  [--recursive] PATH...`, `-lint PATH... [--allow NAME...]`, `-init [DIR]
  [--lib] [--name N] [--prefix P]`, `--version`, `--completions SHELL`; commands
  may share a line (`m31c -fmt --check lib -lint lib`). **The old spellings
  (`--emit-c`, `--emit-ir`, `fmt`, `lint`, `init` as the first word, `-o`, `-r`) still
  work for this one release and print one deprecation line on stderr each;
  pinned older scripts and CI keep working. They are deleted next release.**
  `--allow` is greedy now: give the paths first.
- **`m31ssh`, `m31scp`, `m31sftp`, `m31ssh-keygen`** drop OpenSSH's letters for
  clean names: `--port`, `--identity`, `--option`, `--config`, `--jump`,
  `--user`, `--local-forward`, `--remote-forward`, `--tty`, `--tty-force`,
  `--tty-never`, `--forward-only`, `--stdin-null`, `--recursive`, `--preserve`,
  `--batch-file`, `--quiet`; `m31ssh-keygen` is four commands, `-generate`,
  `-public`, `-fingerprint`, `-remove HOST`. The remote command of `m31ssh` is
  one operand (`m31ssh host "ls -l"`). **The OpenSSH spellings (`-p 22`, `-tt`,
  `ssh host ls -l`, `ssh-keygen -y -f k`) work for this one release, behind one
  warning, and are then deleted.**
- `install.sh`: `--release TAG`, `--prefix DIR`, `--libc LIBC`, `-uninstall`,
  `--help`, `--version` (the `VERSION`, `PREFIX`, `LIBC` variables still work;
  `--uninstall` still works and warns).
- `m31c -init` scaffolds an app on `lib/args` (`--help`, `--version`,
  `--completions`) and tests it.

### Added

- `lib/args.m31` gains, additively (no form or message of Oro's grammar
  changes): `p.version` (`--version`, answered like `--help`), `p.completions()`
  (`--completions bash|zsh|fish`, generated from the table), `integer(min:, max:)`,
  closest-name suggestions by edit distance, `p.epilog`, `p.parse_or_exit`,
  `p.fail`, `args.migrate` and `args.is_old_style` (old spellings of a released
  program for one release).
- `src/tools/cli.rs`: the same grammar for `m31c`, std only.
- `docs/cli-conventions.md` (the spec, citing Oro's reference) and
  `docs/CLI-INVENTORY.md` (the audit of every m31 app's command line).
## 0.5.1 (2026-10-16)

### Security (fixes from the independent audit of 0.5.0)

- sftp download no longer writes a corrupt file and exits 0 when a server
  returns short reads: gaps are re-read after EOF and a size mismatch fails.
- A server-supplied exit status can no longer abort the client (masked to
  8 bits). Server text is sanitised at every print site; banners are capped
  at 16 KiB and processed in linear time.
- Unsupported or security-relevant `ssh_config` options are reported; `Match`
  criteria and `RevokedHostKeys` that cannot be honoured are refused.
- `m31ssh-keygen -R` keeps `@revoked` and `@cert-authority` lines; known_hosts
  rewrites are atomic; entries of unsupported key types make a host
  unverifiable instead of unknown.
- Rekeying (server- and client-initiated), trailing bytes in the KEX reply
  refused, small-order Ed25519 keys rejected, control characters in user,
  host and key arguments refused, `-r` depth bound, a body-wide read timeout.

### Added

- `~/.ssh/config`: `Include`, `Match`, `HashKnownHosts`, `RekeyLimit`,
  `ProxyCommand`; `m31ssh-keygen -F -H -p`.
- Library: `sshclient.connect_configured` (config, agent, default keys,
  known_hosts policy) for programs that run `git-upload-pack` over ssh.

### Known limits

- No setrlimit, signal handlers, chmod/umask, flock or O_EXCL in the language:
  see `docs/m31ssh.md`.

## 0.5.0 (2026-10-15)

### Added

- **`m31ssh`** (`apps/m31ssh`), an SSH client, **unaudited**
  (`docs/m31ssh.md`):
  - shell over a pty with raw mode and the current size, resize forwarded
    within ~100 ms, `~.` / `~~` / `~?`, command execution with the remote
    exit status (255 on its own errors), large transfers both ways with real
    channel flow control, `-p -i -l -o -F -t -tt -T -n -e -q -J -L -R -N`;
  - Ed25519, ECDSA P-256 and RSA keys, plain or encrypted (bcrypt, four
    ciphers; passphrase prompt with echo off), `ssh-agent` signing for every
    type (signatures verified before use);
  - strict `known_hosts` with a trust-on-first-use prompt
    (`StrictHostKeyChecking` yes/ask/accept-new/no; a changed key is a
    refusal that names the fingerprint and never rewrites the file; the
    client asks for the host-key type the file has);
  - `~/.ssh/config` (`Host` patterns, `HostName`, `User`, `Port`,
    `IdentityFile`, `IdentitiesOnly`, `StrictHostKeyChecking`,
    `UserKnownHostsFile`, `ServerAliveInterval`/`CountMax`,
    `ConnectTimeout`, `ProxyJump`, `LocalForward`, `RemoteForward`,
    `RequestTTY`), keepalives and read timeouts;
  - `ProxyJump` chains, `-L`/`-R`/`-N` with end-to-end flow control.
- Transport: negotiation from an `Offer` (client preference order; nothing
  weaker than what is offered is ever used): `chacha20-poly1305@openssh.com`,
  `aes{256,128}-gcm@openssh.com`, `aes{256,128}-ctr` with
  `hmac-sha2-256(-etm@openssh.com)`; `curve25519-sha256`,
  `ecdh-sha2-nistp256`; host keys `ssh-ed25519`, `ecdsa-sha2-nistp256`,
  `rsa-sha2-512/256`; strict kex (Terrapin). `ssh.Wire` under the
  transport, `ssh.connect_with_offer`/`connect_over` with a `HostKeyCheck`
  callback (one connection, the decision made mid-handshake).
- **`m31scp`, `m31sftp`, `m31ssh-keygen`** (`apps/`): SFTP v3 file copy
  (pipelined, recursive, progress meter), an interactive/batch SFTP client,
  and Ed25519 key generation (plain or bcrypt/aes256-ctr), `-y`, `-l`,
  `-R`; all **unaudited**. `lib/ssh/sshsftp.m31` and `lib/ssh/sshconnect.m31`
  (the connection logic shared by all four programs).
- New modules: `lib/ssh/sshcipher.m31`, `sshagent.m31`, `sshconfig.m31`,
  `sshshell.m31`, `sshjump.m31`, `sshforward.m31`, `sshconnect.m31`, `sshsftp.m31`; `lib/crypto/rsasign.m31`
  (RSASSA-PKCS1-v1_5 signing, CRT, constant-time in the source, self-checked)
  and `lib/crypto/bcryptpbkdf.m31`. `sshkey` reads ECDSA/RSA keys and
  encrypted files (`parse_with_passphrase`, `inspect`); `sshexec` has
  `open_pty`, `shell`, `direct_tcpip`, `window_change`, `write_available`,
  manual window credit and server-open parsing; `sshauth` takes the
  signature algorithm per request (`Signer`, `start`, `try_key`);
  `sshhosts` keeps every key type (`blobs_for`, `algorithms_for`);
  `net.Conn.fileno`, `net.Listener.fileno`, `net.connect_polled` (connect with `poll(2)` and a timeout), `ssh.PollWire` and `Transport.recv_once`.
- `tests/ssh`: `test_m31ssh.sh` (150 pty-driven checks against disposable
  `sshd`s, including a corrupting proxy), `test_m31sftp.sh` (56), and oracles `oracle_sshcipher.py`, `oracle_sshkeyfiles.py`,
  `oracle_rsasign.py`, the bcrypt_pbkdf vector, plus unit tests for config,
  escape filter, message layouts, negotiation, host-key blobs, agent
  parsers and forwarding routes.

### Changed

- `ssh.KexInit`'s own proposal is no longer a single suite (the library's
  v0 rule, `docs/ssh-decision.md`): see "Transport" above. `connect_any`
  and `presented_host_key` still work as before for ed25519 host keys.
- `known_hosts` lines of `ecdsa-sha2-nistp256` and `ssh-rsa` are parsed and
  validated (a malformed one is an error, never a silent skip); other key
  types are still skipped.
- `sshauth.Signer.sign_blob` takes the algorithm; `sshkey.Error` has
  `WrongPassphrase`, `UnsupportedCipher`, `UnsupportedKdf`; `ssh.Error` has
  `BadKeyExchange`; `sshexec.Error` has `PtyRefused`.

## 0.4.6 (2026-10-15)

### Added

- Alpine Linux / musl libc, x86-64 and aarch64: every gate runs on Alpine in
  CI (`.github/workflows/alpine.yml`, `scripts/ci-alpine.sh`), and a release
  carries `m31-linux-x86_64-musl.tar.gz` and `m31-linux-aarch64-musl.tar.gz`
  next to the glibc ones, same layout. The compiler in them is a static
  executable (it runs on glibc systems too); programs are built by the
  system `cc`, so Alpine needs `gcc musl-dev linux-headers`. `install.sh`
  picks the musl asset on a musl system and falls back to the glibc asset
  for a release that has none.

## 0.4.5 (2026-10-13)

### Fixed

- A child process starts with SIGINT, SIGQUIT, SIGHUP and SIGTERM at their
  defaults, as it already did SIGPIPE, even when the program that started
  this one ignored them (a CI runner's job shell ignores SIGINT, which made
  `^C` on a pty a no-op). 0.4.4 was never tagged: its changes ship in 0.4.5.
- `term.Decoder` is linear in its input. An unfinished bracketed paste was
  searched for its end from the first byte on every feed, so a 1 MB paste in
  4 KB reads took half a second (and 16 MB would have taken minutes); it now
  looks only at the bytes that arrived since. A large feed of ordinary keys
  no longer moves the rest of the buffer once per event (300000 keys in one
  feed: 2 s down to under 0.1 s). Events are unchanged byte for byte.
  `corpus/modules/term-decoder-feeds` feeds pastes in many chunk sizes,
  splits paste markers and keys at every offset, and carries generous
  timing guards.

## 0.4.4 (2026-10-13)

### Fixed

- A child process now gets only descriptors 0, 1 and 2 even when this process
  was itself started with others open and not close-on-exec (a CI runner's, a
  shell's `exec 9<file`): the raw backend marks everything above 2
  close-on-exec before the exec (`close_range`), the libc backend closes it
  with posix_spawn's closefrom action (glibc 2.34+) or macOS's
  `POSIX_SPAWN_CLOEXEC_DEFAULT`. 0.4.3's CI caught the leak that a clean
  development shell never shows.
- `proc.start_pty` on macOS: the window size is set again once the child has
  the slave open (the kernel forgets a size set before the first open), and
  through the slave when it refuses it on the master.
- Internal: the unit tests that run `git` or change `PATH` share one lock.

## 0.4.3 (2026-10-12)

### Added

- `proc` (`lib/proc.m31`, `docs/proc-decision.md`): child processes with their
  standard streams on pipes. `proc.run(argv, input:, cwd:, env:, timeout_ms:,
  should_check:, is_quiet:)` returns a `Completed` (status, returncode, output
  and error, capped at 64 MiB each with `is_truncated`); `proc.start(argv,
  cwd:, env:)` returns a `Proc` whose `stdin`, `stdout` and `stderr` are
  `proc.Pipe`s -- ordinary `io` streams that park only the green thread
  through the reactor and hold no unbounded buffer -- with `wait()`,
  `kill(signal)` and a destructor that kills and reaps. `argv` is a list of
  strings straight to `execve`; `env` replaces the environment. Errors are the
  payload-free `proc.Error`. `os.run` is unchanged. (`proc.start`, not
  Oro's `spawn`: `spawn` is a keyword.)
- Sys layer: `sys_pipe`, `sys_proc_start_fds` (child stdio by descriptor,
  working directory, SIGPIPE and signal mask reset), `sys_kill`,
  `sys_readlink`, on both backends, with `rt_*` wrappers. A child's `$PATH`
  lookup now uses the `PATH` of the environment it is given on both backends.
- `proc.start_pty(argv, rows:, columns:, cwd:, env:)` returns a `Pty`: the
  child on a pseudo-terminal in a session of its own, `master` one readable
  and writable stream, `resize(rows, columns)`, `wait()`, `kill(signal)`.
  Sys layer: `sys_pty_open`, `sys_set_winsize`, `sys_proc_start_pty`. Tested
  against Python's `pty` module (`tty`, `stty size`, an interactive `cat`, a
  raw-mode program, `^C`, a resize) and in corpus `proc-pty`.
- `timer.monotonic_ns()`: nanoseconds on the monotonic clock.
- `fs.readlink(path)` and `fs.realpath(path)` (Python's
  `os.path.realpath(strict=True)`; relative paths need `/proc/self/cwd`).
- Tests: corpus `proc-run`, `proc-start`, `proc-many`; `tests/proc/test_proc.sh`
  (parity with Python's `subprocess`, 200 MiB through `cat` in constant
  memory, 8 MiB of stdin beside draining, the cap, timeouts, EPIPE, on both
  backends) and `tests/fs/test_realpath.sh`, both in `gates.sh` and in the
  macOS and aarch64 workflows.

### Fixed

- The reactor's epoll descriptor and its two eventfds were not close-on-exec
  and reached every child process; they are now (and the kqueue descriptor).

## 0.4.2 (2026-10-12)
### Fixed

- `http.read_request` no longer traps on a request target that is not UTF-8:
  the target decoded to the empty string and was then indexed. It is now
  refused as a `Syntax` error (status 400). Tests: the corpus entry
  `stdlib-http-invalid-utf8` and `tests/http/test_invalid_utf8.sh`, which sends
  raw invalid-UTF-8 requests from Python's `socket` to a live server.

### Added

- `io.File.seek(offset)`, `seek_by(delta)`, `seek_from_end(offset)` and
  `tell()`: reposition and query a file, accounting for the 64 KiB read-ahead
  (so `seek_by` and `tell` are relative to what `read` would hand out next).
  Tests: corpus `stdlib-io-seek`, and `tests/io/test_seek.sh`, which compares
  random operation scripts across the read buffer with Python's raw file
  object.

- `http.fetch_stream(request, timeout_ms:)` and `http.read_response_stream(stream,
  method)` return a `BodyStream`: the head is read, the body comes out of
  `read(n)` as it arrives (Content-Length, chunked or close-delimited), with
  no ceiling and no buffering. A body that stops short of its framing is an
  error. `fetch`, `get` and `read_response` are unchanged. Tests: corpus
  `stdlib-http-stream` and `tests/http/test_stream.sh`, where a Python origin
  server withholds the second half of every body until the client has read
  the first, so a buffering client deadlocks.

- ssh read timeouts: `ssh.connect` / `ssh.connect_any` and
  `sshclient.connect` / `connect_with` take `timeout_ms` (default 0, wait for
  ever), `ssh.Transport.set_read_timeout(ms)` and
  `sshclient.Session.set_read_timeout(ms)` change it later. They bound every
  wait for the server -- handshake, authentication and each channel read --
  and a wait that runs out is the new `ssh.Error.TimedOut` (before, a timeout
  was folded into `Io`). After `TimedOut` the transport must be closed. This
  adds a variant to `ssh.Error`: an exhaustive `match` over it needs a
  `case TimedOut`. Tests: `tests/ssh/test_timeout.sh`, against a real `sshd`
  and a silent Python peer, timed from the shell.

- Transitive dependencies: a dependency's own `deps` is followed, for path and
  git dependencies alike, recursively. Paths in it are relative to that
  dependency's root; a diamond is resolved once; two different sources for one
  name, and dependency cycles, are errors that name the chains. Every git
  dependency of the graph is locked in the top project's `deps.lock` and cached
  flat in its `.m31-deps/`. See `docs/project-layout-decision.md`.

### Changed

- The path-dependency graph is checked when the project is loaded, so a cycle
  or conflict is reported even if nothing imports the branch it is in.
- A one-file dependency (`import x;` resolved through `deps`) now resolves its
  own imports against that dependency's root rather than the importer's, and
  importing it from several modules no longer reports a collision.
- Generated C for existing programs is unchanged.


## 0.4.1 (2026-10-12)

Repository layout, plus the new `m31c init`; no language or standard-library
behaviour changes.

- Root scripts moved to `scripts/`: `rename.sh`, `run.sh`, `sanitize.sh` and
  `bench/run.sh` (now `scripts/bench.sh`). `build.sh`, `config.sh` and
  `gates.sh` stay at the root.
- `runtime/tests/` holds the runtime's own test suites and demos and
  `runtime/tools/with_timeout.sh` the helper; the library files and `arch.sh`
  stay in `runtime/`. The release tarball no longer contains `runtime/tests/`.
- `apps/ssh`, `apps/tls` and `crypto25519_test/` are now `tests/ssh`,
  `tests/tls` and `tests/crypto25519`; `apps/` is gone. `m31c lint` covers
  `tests/` instead.
- `docs/README.md` indexes the documentation; the stray `ts.exp` was removed.

### Added

- `m31c init [--lib] [--name N] [--prefix PFX] [dir]` creates a new project in
  the standard layout, with a passing test, CI and release workflows.
  `docs/project-layout.md` describes the layout and the rules behind it.

### Changed (source layout; no change to the language or the generated C)

- `src/` is grouped into `front/` (lexer, parser, ast, diag), `resolve/`
  (modules, deps, stdlib), `middle/` (mono, lower, hoist, width, ir), `back/`
  (emit_c) and `tools/` (fmt, lint, init).
- The largest files are split by area: `src/tests.rs` into `src/tests/`,
  `parser` into `types`, `decl`, `stmt`, `expr`; `emit_c` into `types`,
  `statics`, `func`, `inst`, `blocking`; `lower/expr` into `call`, `enums`,
  `literal`, `ops`; `mono` into `types`, `items`, `body`, `infer`. The emitted
  C of the whole corpus, lib, examples and apps is byte-identical before and
  after.
- The blocking-FFI warning's text names `src/back/emit_c/blocking.rs` instead
  of `src/emit_c.rs`.

## 0.4.0 (2026-10-10)

0.4.0 is a breaking release in two ways, both mechanical to follow: the
standard library is grouped into folders, and every public name that broke the
naming rules of `docs/naming-decision.md` was renamed. `m31c lint` is now a
gate: `lib/`, `apps/`, `examples/`, `runtime/`, `bench/` and
`crypto25519_test/` have no findings (2495 before, 1955 of them in `lib/`).

Programs that import the standard library and pin `M31_REF` to an older tag are
unaffected until they move to 0.4.0.

### Standard library folders

Imports of a grouped module now name the group: `import crypto.sha256;`. The
module is still used by its last segment alone (`sha256.hex(..)`); a grouped
module imported flat (`import sha256;`) is an error that says what to write.
`docs/stdlib-layout-decision.md` has the rule and the reasons.

| Group | Modules |
|---|---|
| `crypto` | aes aesgcm bignum chacha20poly1305 consttime ecdsa ecdsasign ed25519 field25519 hkdf hmac rsa scalar25519 sha1digest sha256 sha512 x25519 |
| `encoding` | base64 csv der hexcodec html json |
| `net` | deadlinestream http https |
| `pki` | clientcert ocsp signingkey x509 x509chain |
| `ssh` | sshauth sshclient sshexec sshhosts sshkey |
| `text` | diff regex unicode |
| `tls` | tls12 tls13record tls13schedule tlsresume tlsserver |

Not moved: `args date fs io math net os random sort term text timer tls ssh`.
Compiler: the embedded table in `src/stdlib.rs` is keyed by the dotted path and
`src/modules.rs` resolves and diagnoses group imports.

### Renamed: public module functions

Call sites change; arguments do not. Private functions renamed the same way are not listed.

| Module | Old | New |
|---|---|---|
| `ecdsa` | `verify_der` | `is_valid_der_signature` |
| `ecdsa` | `verify_raw` | `is_valid_raw_signature` |
| `ed25519` | `verify` | `is_valid_signature` |
| `field25519` | `sq` | `square` |
| `rsa` | `verify_pkcs1_v15` | `is_valid_pkcs1_v15_signature` |
| `rsa` | `verify_pss` | `is_valid_pss_signature` |
| `fs` | `exists` | `is_present` |
| `fs` | `is_dir` | `is_directory` |
| `http` | `serve_conn` | `serve_connection` |
| `os` | `args` | `arguments` |
| `os` | `args_bytes` | `arguments_bytes` |
| `x509` | `same_name` | `is_same_name` |
| `term` | `fg` | `foreground` |
| `term` | `bg` | `background` |
| `tls12` | `signed_params` | `signed_parameters` |

### Renamed: constants

| Module | Old | New |
|---|---|---|
| `ed25519` | `D` | `EDWARDS_D` |
| `sha256` | `K` | `ROUND_CONSTANTS` |
| `http` | `LF` | `LINE_FEED` |
| `http` | `CR` | `CARRIAGE_RETURN` |
| `http` | `SP` | `SPACE` |
| `der` | `TAG_OID` | `TAG_OBJECT_ID` |
| `clientcert` | `OID_*` (1 constants) | `OBJECT_ID_*` |
| `ocsp` | `OID_*` (6 constants) | `OBJECT_ID_*` |
| `signingkey` | `OID_*` (1 constants) | `OBJECT_ID_*` |
| `x509` | `OID_*` (13 constants) | `OBJECT_ID_*` |
| `x509chain` | `OID_*` (7 constants) | `OBJECT_ID_*` |
| `sshauth` | `SSH_MSG_*` (5 constants) | `SSH_MESSAGE_*` |
| `sshexec` | `SSH_MSG_*` (13 constants) | `SSH_MESSAGE_*` |
| `ssh` | `SSH_MSG_*` (10 constants) | `SSH_MESSAGE_*` |

### Renamed: fields and methods

A field or method is renamed on the type that declares it. Named arguments of
a struct constructor follow the field.

| Type | Old -> New |
|---|---|
| `args.Clause` | toks -> tokens |
| `args.Parsed` | given -> is_given |
| `args.Parser` | pos -> position |
| `csv.Scan` | at -> position |
| `der.Element` | oid -> object_id |
| `ecdsa.Point` | x -> x_coordinate, y -> y_coordinate, z -> z_coordinate |
| `ecdsa.PublicKey` | x -> x_coordinate, y -> y_coordinate |
| `ecdsa.Signature` | r -> r_component, s -> s_component |
| `ecdsasign.Point` | x -> x_coordinate, y -> y_coordinate, z -> z_coordinate |
| `ed25519.Point` | t -> t_coordinate, x -> x_coordinate, y -> y_coordinate, z -> z_coordinate |
| `fs.Stat` | is_dir -> is_directory |
| `http.Headers` | ns -> names, vs -> values |
| `http.Request` | framed -> is_framed |
| `http.Response` | framed -> is_framed |
| `io.Buffer` | at -> position, buf -> buffer, live -> is_live |
| `io.File` | at -> position, buf -> buffer, fd -> descriptor, live -> is_live, readable -> is_readable, writable -> is_writable |
| `json.Frame` | object -> is_object |
| `json.Job` | at -> position, object -> is_object |
| `json.Parser` | at -> position |
| `net.Addr` | ip -> ip_address, num -> number |
| `net.Conn` | at -> position, buf -> buffer, fd -> descriptor, live -> is_live |
| `net.Listener` | fd -> descriptor, live -> is_live |
| `os.ExitStatus` | success -> is_success |
| `regex.ClassDef` | hi -> high, lo -> low, negate -> is_negated |
| `regex.Parser` | eof -> is_at_end, pat -> pattern, pos -> position |
| `regex.Thread` | pc -> program_counter |
| `sha1digest.Hasher` | h0 -> state0, h1 -> state1, h2 -> state2, h3 -> state3, h4 -> state4 |
| `sha256.Hasher` | h0 -> state0, h1 -> state1, h2 -> state2, h3 -> state3, h4 -> state4, h5 -> state5, h6 -> state6, h7 -> state7 |
| `sha512.Hasher` | h -> state, k -> round_constants |
| `sha512.Word64` | hi -> high, lo -> low |
| `ssh.KexInit` | first_kex_packet_follows -> is_first_kex_packet_following |
| `ssh.Transport` | conn -> connection |
| `sshauth.Failure` | partial_success -> is_partial_success |
| `sshexec.Channel` | err_buf -> error_buffer, got_close -> has_received_close, got_eof -> has_received_eof, out_buf -> output_buffer, read_all_err -> read_all_error, read_err -> read_error, sent_close -> has_sent_close, sent_eof -> has_sent_eof |
| `sshexec.Request` | want_reply -> should_reply |
| `sshhosts.Entry` | revoked -> is_revoked |
| `term.Csi` | params -> parameters |
| `term.Decoder` | buf -> buffer |
| `term.Reader` | buf -> buffer, fd -> descriptor |
| `term.Session` | live -> is_live |
| `term.Size` | cols -> columns |
| `term.Step` | ev -> event |
| `term.Writer` | buf -> buffer, f -> file |
| `tls.Conn` | at_end -> is_at_end, closed -> is_closed, failed -> is_failed, fixed_clock -> is_fixed_clock, resumed -> is_resumed, stapled -> is_stapled |
| `tls.Outcome` | resumed -> is_resumed, ticketable -> is_ticketable |
| `tls.Reader` | at -> position, u8 -> octet |
| `tls.ServerChoice` | legacy -> is_legacy, psk_selected -> is_psk_selected, status_promised -> is_status_promised |
| `tls12.Suite` | uses_sha384 -> is_sha384 |
| `tls13record.Connection` | close_sent -> has_sent_close, failed -> is_failed, legacy -> is_legacy, peer_closed -> is_peer_closed, peer_finished -> is_peer_finished, read_protected -> is_read_protected, received_close_notify -> has_received_close_notify, sent_close_notify -> has_sent_close_notify, write_protected -> is_write_protected |
| `tls13schedule.Suite` | uses_sha384 -> is_sha384 |
| `tls13schedule.TrafficKeys` | iv -> initialization_vector |
| `tlsresume.SessionCache` | enabled -> is_enabled |
| `tlsserver.Config` | serves -> can_serve |
| `tlsserver.Conn` | at_end -> is_at_end, closed -> is_closed, failed -> is_failed |
| `tlsserver.Hello` | offers_tls13 -> is_tls13_offered, offers_x25519 -> is_x25519_offered |
| `tlsserver.Reader` | at -> position, u8 -> octet |
| `x509.AlgorithmIdentifier` | algorithm_oid -> algorithm_object_id |
| `x509.Certificate` | allows_server_auth -> is_server_auth_allowed, issued_by -> is_issued_by, matches_hostname -> is_valid_for_hostname, must_staple -> needs_staple, unhandled_critical -> has_unhandled_critical |

Methods renamed from an ambiguous short name, by type: `http.Headers.has` is
`has_name`, `term.Key.has` is `has_modifiers`, `tls.HelloExtensions.has` is
`has_extension` (a private type), and `args.Parsed.flag` is `is_flag_set`.

### Renamed: named arguments

A named argument is part of the call, so these change at every call that
writes them.

| Function | Old | New |
|---|---|---|
| `base64.encode` | `url:` | `is_url_safe:` |
| `base64.decode` | `url:` | `is_url_safe:` |
| `http.unquote` | `plus:` | `should_decode_plus:` |
| `x509.parse_pem` | `trust_anchors:` | `is_trust_bundle:` |
| `term.reader` | `fd:` | `descriptor:` |
| `term.size` | `fd:` | `descriptor:` |

### Renamed: positional parameters, locals

Parameters are positional, so renaming one changes no call. About 2150
parameters, locals, loop variables and `case` bindings were renamed in the
standard library, the apps, the examples and the runtime tests; unused `case`
payloads became `_`. They are not listed here.

The v0.3.3 additions follow the same rules: `sshhosts.add` takes `is_hashed`
and `ssh.presented_host_key` / `ssh.HostKey` are unchanged in name.

### Changed behaviour

- `os.arguments()` traps with `os.arguments(): argument N is not valid UTF-8;
  read os.arguments_bytes() instead` (the message names the new functions).
- `apps/tls/tls13_hex.m31` is `apps/tls/TLS13_hex.m31`, and its trap messages
  start `TLS13_hex:`.
- The kqueue reactor reports a descriptor Darwin will not watch (`/dev/null`, regular files) as `EPERM`, as epoll does, so terminal reads on a non-tty park only the green thread on macOS too.

### Gates

- `gates.sh` runs `m31c lint lib apps examples runtime bench crypto25519_test`
  after the stdlib formatting gate. `corpus/` is exempt, as the lint's own
  rules say.

### Moving a program from 0.3.x

1. Rewrite imports of the grouped modules (`import sha256;` becomes
   `import crypto.sha256;`).
2. Rename the functions, constants, fields, methods and named arguments in the
   tables above. The compiler names each one that is missing.
3. Nothing else changes: the language and the runtime are the same.

