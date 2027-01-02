# Language reference

This is the **normative** description of the language as it stands. The README
introduces; `docs/types.md`, `docs/ir-v0.md` and `docs/concurrency.md` argue.
This one only states.

Anything not written here does not exist. That is the point of writing it: the
plan is to freeze early, and you cannot freeze a surface you have not written
down. Where this document and the implementation disagree, one of them is a
bug — say which in the report.

Every rule below is backed by a corpus program. A rule with no test is a
wish, so if you add one here, add one there.

---

## 1. Lexical

### 1.1 Source

UTF-8. A source file is a sequence of items and statements; there is no
enclosing declaration and no `main`.

A diagnostic names a position as `line:col`. The line is 1-based. The column
is 1-based and counts **code points**, not bytes and not display cells: `é`
is one column, `漢` is one column, an emoji is one column. That is what an
editor is handed and what it jumps to, so it is the one number that may not
become anything else. A tab is also one column — the compiler cannot know the
reader's tab width, so it picks the only width it can echo back.

The **caret** printed under the echoed source line is a separate question,
because that line is echoed *raw* and a terminal draws it in cells rather
than code points. So the caret is padded by **display width**, by the same
rule `unicode.width` uses (`lib/text/unicode.m31`): per grapheme cluster, East
Asian Wide or Fullwidth is two cells, a combining mark is none, a cluster
carrying U+FE0F or a pair of regional indicators is two, everything else is
one. A tab is echoed as a single space and so contributes one cell as well as
one column. `漢字` is two columns and four cells; `résumé` spelled with
combining accents is eight columns and six cells; the caret lands under the
token in both.

The two rules are *not* in tension: the number counts code points, the
padding counts cells, and the compiler does not have to choose. The compiler
does not carry its own copy of the Unicode data either — `src/front/width.rs`
parses the tables out of the embedded text of `lib/text/unicode.m31`, so a
regeneration for a new Unicode version moves both at once.

### 1.2 Comments

`// to end of line` and `/* ... */`. Block comments do not nest.

**A comment longer than one line is a block comment.** Two or more
consecutive own-line `//` lines are a `m31c -lint` finding, and `m31c -lint
--fix` rewrites them to `/* ... */`, line for line. One line, a trailing
comment after code and a `// ----` divider are fine.

**Docstrings.** `///` (one line) and `/** ... */` (many), alone on their line,
document the declaration directly below: a function or method, a type, enum
or interface, a variant, a field, an interface method, a `const`, a `prim`,
a module-level variable. `////`, `/**/` and `/***` are plain comments. The
compiler records the text and otherwise ignores it. A doc comment attached
to nothing -- end of file, before a statement or an `import`, in a body,
or separated from the declaration by a blank line -- is an error, `doc
comment is not attached to a declaration`. `m31c -doc` prints the public
items with their docstrings as markdown. See `docs/docstrings-decision.md`.

### 1.3 Identifiers

A letter or `_`, then letters, digits or `_`. Case-sensitive. **A lone `_` is
not an identifier**: it is the discard, a token of its own, accepted only as a
`case` payload (§5.6). `_` as a value, a variable, a parameter or a field is
a compile error.

### 1.4 Keywords

    bool     break     bytes     case      const     continue  distinct
    else     enum      false     float     for       if        import
    in       int       interface match     pub       return    spawn
    static   str       this      true      type      void      while

`simd8x16` is a keyword as well, in preview (§3.11).

Keywords are reserved: none may be used as an identifier. `Array`, `Chan`,
`List`, `FlatList`, `Map` and `OrderedMap` are not keywords — they are predeclared type
names, and are reserved only in the sense that nothing may shadow a type name
(§4.1).

### 1.5 Literals

| | |
|---|---|
| Integer | `0`, `42`, `1_000_000`; hex `0x1F`, octal `0o17`, binary `0b101`. No sign — `-1` is unary minus applied to `1`. The rules are below. |
| Float | `1.0`, `3.14`, `2.5e3`. **Always a dot with digits on both sides** — not `1.` and not `.5`. An exponent only after the dot form: `1.0e9`, not `1e9`. A literal too large **or too small** to represent is an error: one that parses to exactly zero has lost its whole value. Arithmetic that underflows at run time is ordinary IEEE. |
| Boolean | `true`, `false` |
| String | `"..."`, with the escapes below. Any other character stands for itself, byte for byte — control characters, a BOM and combining marks included — except a raw newline, which is an error: a literal ends on its line. |
| Character | `'*'`, `'\n'`, `'é'` — **one code point, as an `int`**. `'*'` is 42 and `'é'` is 233. Exactly one character, with the escapes below. |

| Escape | Bytes |
|---|---|
| `\\` `\"` `\'` | a backslash, a quote |
| `\n` `\t` `\r` `\0` | 0A, 09, 0D, 00 |
| `\xNN` | the one byte `NN`: exactly two hex digits, either case, **00 to 7F** |
| `\u{N}` | the Unicode scalar value `N`, one to six hex digits, as its UTF-8 bytes |

Anything else after a backslash is an error, including C's `\a` `\b` `\f`
`\v` (write `\x07` and so on) and C's and Go's fixed-width `\u00e9` (write
`\u{e9}`). `\x` takes exactly two digits, where C takes as many as follow:
`"\x411"` is `A1`. `\u{}` refuses a surrogate and anything past `10FFFF`,
which have no UTF-8 form.

**A literal escapes its own quote and no other.** `\"` is a string's and
`\'` is a character's; `'"'` and `"it's"` already stand for themselves, so
`'\"'` and `"\'"` are refused the way any other unknown escape is. One
spelling per character, which is what lets the formatter keep the author's.

**Character literals.** `'x'` is the `int` for one Unicode scalar value, and
nothing more: there is no `char` type, for the reason there is no byte type
\u2014 the language has one integer type (\u00a73.1), and a code point is already an
`int` in `chars()` and `str.from_chars` (\u00a73.2a). Go draws the same line.
So `'*'` is a *spelling* for 42, the way `0o755` is a spelling for 493, and
it may be compared, added, indexed with, stored in a `bytes` and used in a
`const` exactly as any other integer literal may.

  - **Exactly one character.** `''` has no code point to be, and `'ab'` is
    text \u2014 write the `str`. C reads `'ab'` as an int whose value depends on
    the compiler.
  - **Any code point, not just ASCII.** `'\u00e9'` is 233 and `'\u4e2d'` is 20013,
    because the value is the scalar value and not a byte. A `str` holding
    `'\u00e9'` is two bytes long; the literal is one number.
  - `\x` stops at 7F here too. It is the same escape as a string's, and one
    escape must not mean a byte in one literal and a code point in the
    other; `\u{N}` reaches everything above it.

Without this, a byte test is written `s.byte_at(i) == 42` with `// '*'`
beside it \u2014 a magic number and a comment, which is the thing the rest of
this language is arranged to prevent. The four programs in `apps/` had over
a hundred of them.

**A string literal is always valid UTF-8**, as every `str` is (§3.2a). The
source is, `\u{}` produces only scalar values, and `\x` stops at 7F — a lone
byte from 80 up is not text. Raw octets are a `bytes`, such as `[233]`
(§3.10).

A `str` carries its length, so `\0` is an ordinary character:
`"a\0b".size()` is 3. Strings are not NUL-terminated.

String literals are **immortal**: their refcount never reaches zero, so they
are never freed (§7.3).

There is no `bytes` literal. A `bytes` is written with the sequence literal,
`[104, 105]`, or converted from text, `"hi".to_bytes()` (§3.10).

**Integer literals.** Decimal, or a prefix and digits in its base: `0x`
hex, `0o` octal, `0b` binary. `_` may stand anywhere after the first digit
— of the number, or of the digits after a prefix — and means nothing:
`1_000_000`, `0xFFFF_FFFF`, `0b1010_0101`. A digit outside the base, or a
letter run on the end, is an error, not a suffix.

  - **The prefix is lowercase; hex digits are either case.** `0X1F` is an
    error. One spelling per base, because `0O17` is hard to tell from
    `0017` and a formatter that keeps spellings (below) could never bring
    two files that chose differently together. The digits are the other way
    round because the constants people copy are published in both —
    RFCs in upper case, C sources in lower — and forcing one would turn
    copying a constant into transcribing it.
  - **No leading zero on a decimal.** `017` is an error that suggests `17`
    or `0o17`. C, and JavaScript outside strict mode, read it as octal 15;
    a reader who does not know that sees seventeen, and one who does
    cannot tell whether the author did. `0` alone is fine, and so is
    `0.5`: the trap is octal integers only.
  - **A decimal literal is a number; a prefixed literal is 64 bits.** A
    decimal must fit in `int`. A prefixed literal may use all 64 bits,
    which are the `int`'s bits, top bit the sign: `0x7FFF_FFFF_FFFF_FFFF` is
    the largest `int`, `0x8000_0000_0000_0000` the smallest, and
    `0xFFFF_FFFF_FFFF_FFFF` is `-1`. A base other than ten is chosen to
    write bits, and `int` is the only integer type, so there is no unsigned
    one for a mask with the top bit set to belong to. Rust and Go refuse
    such a literal because they have `u64` to send it to; Java, which has
    no unsigned `long` either, allows it, for the same reason as here.
    Without it, published constants — FNV's offset basis
    `0xcbf29ce484222325`, a float's sign bit — would have to be transcribed
    into negative decimals nobody can check against the source. More than
    64 bits is an error in any base, and a decimal too large for `int` but
    within 64 bits is refused with the hex spelling of its bits.
  - **There are no hex floats.** `0x1.8` is an error; a float is decimal.

The formatter prints every integer literal as it was written: `0o755`
stays `0o755`, `1_000` stays `1_000` and `'*'` stays `'*'`, not `493`,
`1000` and `42`.

### 1.6 Operators and punctuation

    +   -   *   /   %
    ==  !=  <   <=  >   >=
    &&  ||  !
    &   |   ^   ~   <<  >>
    =   .   ,   ;   :   ..
    (   )   {   }   [   ]   <   >

`..` has exactly one use: between the two bounds of a range in a `for`
header (§5.5). It is not an operator — there is no range value — so it may
not appear anywhere else, and the diagnostic says so.

`>>` is not a token. The two characters close two type argument lists in
`List<List<int>>`, so the lexer always produces single `>`s, and the parser
reads two of them **with nothing between** as a right shift wherever a binary
operator may stand. `a > > b` is not a shift. `<<` has no such double life —
no valid program has two `<` in a row — and is one token.

---

## 2. Program structure

A file is a sequence of five kinds of item, in any order:

  - a **type declaration** — `type`, `interface`, or `distinct`
  - a **function declaration**
  - a **method declaration**
  - a **constant declaration** — `const` at the top level (§4.5)
  - a **top-level statement**

Top-level statements run, in source order, as the program. Declarations do
not: a file that is all declarations is a program that does nothing.

**A variable declared at the top level is a local of the program, not a
global.** The top-level statements are one body, so `str root = "x";` up
there is a local of that body, and a function declared beside it cannot see
it any more than it could see a local of another function. There is no
mutable module state for it to be instead: whether to have any is an open
question with a record of its own (docs/module-state-decision.md), and
answering it means answering when such a variable is initialised and what a
second thread sees of it. What a function needs is passed in as an argument,
or declared `const` (§4.5), which is a value rather than a variable. The
compiler says this, rather than calling the name unknown.

Forward references are fine. Types, functions and constants are collected
before any body is checked, so an item may name one declared later in the
file.

**Nesting is limited to 256 levels**, counting statements, expressions and
types together: a block inside a block, an argument inside a call, a type
argument inside a type. It is the depth of the tree that counts, so a flat
`a + b + c + ...` of more than 256 terms is refused too — it is as deep as it
is long. Past the limit the compiler says so, rather than overflowing its
own stack.

## 2.1 Modules

**A file is a module**, and its name is the file's basename: `strings.m31` is
the module `strings`. There is no `mod` declaration and no module tree to
keep in agreement with the filesystem.

```c
import greet;
import count;

print(greet.shout("world"));
```

  - **`import` comes first**, before any declaration, so a reader learns a
    file's dependencies without reading the file. Importing twice, or
    importing yourself, is an error.
  - **Private by default.** A declaration is visible only inside its module
    unless marked `pub`. Reaching a name from another module means writing
    `mod.name`; unqualified, it is not in scope at all. That holds for
    everything a module declares — functions, types, methods, fields
    (§3.3) and constants (`lib.MAX`, `lib.TABLE[0]`, `lib.TABLE.size()`) —
    not only functions. An enum's variants and an interface's
    methods are the exception that is not one: they are what the enum or
    interface *is*, so they are exactly as visible as it, and `pub` on one
    is an error. A method that could not be called from
    here does not satisfy an interface here either, and neither does one
    that `print` or an operator would find by name: an interface or an
    operator is another way of calling the method, not a way around `pub`.
  - **A type from another module is `mod.Type`**, anywhere a type may be
    written: a declaration, a parameter, a type argument, a construction
    (`shapes.Point(3, 4)`, `shapes.Wrap<int>(1)`), a static method
    (`shapes.Point.origin()`) or an enum variant (`shapes.Colour.Red`).
  - **A module's name is in scope only in the file that imported it.**
    `import greet;` binds `greet` in that file and nowhere else: `greet.x`
    in a file without the import is an error naming the import to add, even
    though another file of the same program has it. So a module some other
    file pulled in — directly, or through one of *its* imports — can never
    take a name away from a file that never mentions it, and adding an
    import to one file cannot change what a name means in another. That
    holds for every spelling of a qualified name at once: a call, a
    constant, a type, a construction and a variant.
  - **A method may only be added to a type its own module declared.** Go and
    Rust both draw this line, and without it a module could reach into
    another's private type by declaring a method on it.
  - **No wildcard import and no aliasing.** A reader can always tell which
    module a name came from — which matters more here than elsewhere,
    because §4.1 already bans shadowing. Module names are unique, so two
    imports cannot collide and an alias would have nothing to resolve.
  - **Import cycles are refused**, and the diagnostic prints the whole chain.
    Self-import is the same rule, not a special case.
  - **One entry file.** The file named on the command line is the program;
    statements at the top level of any *imported* file are an error. A
    constant is a declaration, not a statement, so any module may declare
    one — a module may consist of nothing else.

A module's name has to be usable as an identifier, because it is written in
source. The entry file is exempt — it is named on the command line and never
in source, so `011-types.m31` is a fine program and a hopeless import.

**Two files whose names differ only in case are an error on every platform**,
not only where the filesystem would confuse them.

### Directories, the project root and `deps`

An import is a path from the **project root**, written with dots:
`import ui.widgets.form_button;` is `<root>/ui/widgets/form_button.m31`, and
the module is still called `form_button` — the last segment. Every segment
must be an identifier (a directory called `my-dir` cannot be imported; rename
it). The path never depends on which file wrote it, so moving a file does not
change what its imports mean. A dotted import never falls through to the
standard library.

The root is the nearest directory, at or above the entry file's, that holds a
`deps` file (the search stops at a `.git`); with none it is the entry file's
own directory, so a program laid out without one is unchanged.

`deps` is the project file, like a `Cargo.toml`, and it always has content:

```
# project name: letters, digits, - and _
name myapp
# major.minor.patch, with an optional -pre and +build suffix
version 0.1.0
# name url ref: a git checkout, pinned in deps.lock
tui https://example.org/tui.git v0.2.0
# name path dir: a directory used in place
shared path ../shared
```

(`#` starts a comment only at the beginning of a line.) `name` and `version` are required and are the header; a file without them is
an error that says which line to add, so a project with no dependencies is
still a `deps` file with two lines. A dependency line is either `name url
ref` (fetched into `.m31-deps/<name>/` and pinned in `deps.lock`;
docs/remote-imports-decision.md) or `name path dir` (a directory relative to
the `deps` file, used in place: nothing is fetched, locked or cached). A
dependency is addressed by its name as the first segment — `import tui.tuiapp;`
— and inside it the root is the dependency's own directory, so *its* imports
(`import tuibuf;`) resolve there and not in the consumer. A path dependency is
a project and must have its own `deps` header. A dependency's own `deps` is followed
too, recursively: the dependencies it lists (path ones relative to *its* root)
are available to its files, and a consumer lists only what it imports itself.
Every git dependency of the whole graph is pinned in the top project's
`deps.lock` and cached flat in its `.m31-deps/`; a dependency's own lock is not
read. A name wanted by several dependencies must mean one source (a diamond is
resolved once); two different sources, or a dependency cycle, are errors that
name the chains. A directory and a
dependency with the same name under one root are an error. `m31c -fmt [--check]
-r <dir>` formats or checks every `.m31` file under a directory, skipping
`.m31-deps`, `.git` and `target`. With `--fix` it also writes `const` before
each parameter the function never changes (§4.2), and before a method that
never changes the object it is called for. It does not mark the methods of an
interface, nor a parameter for which some call in the program would then need
a lock (§4.2). `m31c -lint` reports the same places as `missing const`; the
compiler accepts a program without them.

Module names are therefore unique across a program: two files called
`util.m31` in different directories are a collision rather than two modules,
and the diagnostic names both paths. **That is deliberate and permanent.**
There is no namespacing: a directory organises files and nothing more, and a
module name is the whole of its identity. So a name has to say what the thing
is — `form_button` or `formButton`, never a bare `button` — and a reader who
sees `form_button.render(...)` knows which module it came from without
knowing the directory layout. docs/project-layout-decision.md records why
wrapped identity was decided against.

---

## 3. Types

### 3.1 Value types

`int` is a 64-bit signed integer. `float` is an IEEE 754 double. `bool` is
`true` or `false`. None is a reference; all are copied by assignment.
`simd8x16` (§3.11) is a value type too, with rules of its own.

**There is no implicit conversion, in either direction.** `1.5 + 2` is an
error, not a widening — convert explicitly with `float(n)` or `int(x)`.
`int(x)` truncates toward zero and **traps** on a NaN or a value outside the
integer range, because the C cast is undefined there.

The two number types differ in what they do when an operation has no
in-range answer, and both are right for what they are:

| | |
|---|---|
| `int` | **traps** on overflow and on division by zero |
| `float` | follows IEEE: an infinity, or a NaN. Those are defined answers, not faults |

`%` is integer remainder and does not apply to `float`.

A NaN is not equal to itself, so `x == x` is `false` for one. Sorting needs
a total order that `<` does not give, so `sort()` places NaNs last (§3.9).
A `float` cannot be a `Map` key.

`int` is deliberately unqualified. The IR may lower it to i32 or i128 for a
target that wants that; the source spells one integer type. The bit
operators and the wrapping methods (§6.1, §6.5a) are defined on exactly 64
bits, though, so a target with a narrower `int` has to emulate them there.

### 3.2 Reference types

`str`, `bytes`, the built-in collections, and every `type` are **references**.
Assignment aliases rather than copies:

```c
type Point { int x; int y; }
Point a = Point(1, 2);
Point b = a;
b.x = 99;
print(a.x);        // 99 -- one object, two names
```

`clone(x)` is the explicit second object (§6.4).

`str` is immutable, so its aliasing is not observable except through
identity, which matters only at a thread boundary (§8.3).

### 3.2a `str`

Immutable text. **A `str` is always valid UTF-8**: every way to make one —
a literal, `bytes.utf8()`, concatenation, `split`, `substr`,
`str.from_chars` and the rest of §6.5, and every standard library function
that returns one — yields valid UTF-8 or does not return a `str`. Arbitrary
octets are a `bytes` (§3.10), and `b.utf8()` is the checked way from one to
the other. Rust makes the same promise; `docs/text-decision.md` has the
comparison with Go, Swift, Python and UTF-16, and why.

Two units, each where it is cheap:

  - **Sizes and offsets are in bytes.** `size()`, `substr`, `index_of` and
    `byte_at` count bytes: O(1), and what files and sockets speak.
    `"é".size()` is 2. An offset **inside** a character is refused —
    `substr` traps on one — so a byte offset cannot produce broken text.
    Every offset the language hands out (`index_of`, `size()`, the position
    of an ASCII byte) is already on a boundary.
  - **Text-level work is in code points**, and a code point is an `int`.
    `s.chars()` is the list of a string's Unicode scalar values;
    `str.from_chars(xs)` builds text from them and traps on a value that is
    not a scalar value — a surrogate, a negative number, anything past
    U+10FFFF. There is no `char` type, for the reason there is no byte type:
    the language has one integer type. There *is* a character **literal**,
    `'é'`, and it is an `int` — a spelling, not a type (§1.5).

A code point is not always what a reader calls a character: `👍🏽` is two
code points, a flag is two, `👨‍👩‍👧` is five, and `é` may be one (U+00E9)
or two (`e` and U+0301). Grouping those — grapheme clusters — and
comparing the two `é`s equal — normalisation — need Unicode's tables, and
are for a `unicode` library module, not the language (`docs/text-decision.md`
§8). `==` compares bytes, and `sort` orders strings by their bytes (§3.9),
which for UTF-8 is code point order — deterministic, and not a
dictionary's.

### 3.3 Structs

```c
type Point {
    int x;
    int y = 0;      // a default makes the field optional at construction
}
```

A field with no default is **mandatory** and is passed positionally; a field
with a default is **optional** and is passed by name. This is the same rule
as for function arguments (§4.2), and it is the only rule:

```c
Point p = Point(3, 4);          // both mandatory
Point q = Point(3);             // y defaults to 0
```

Naming a mandatory field is an error, not a courtesy — one spelling per call
means a reader never sees the same construction written two ways.

Duplicate field names are an error.

**A field is private to its module unless marked `pub`** — the rule every
other declaration follows (§2.1), for the same reason: a field left public
by mistake is exported for good, while a missing `pub` is a one-word fix
(docs/modules-decision.md §2).

```c
pub type Account {
    pub str owner;
    int balance;        // only this module reads or writes it
    int moves = 0;
}

pub Account open(str owner) { return Account(owner, 0); }
```

Inside the declaring module every field is reachable, as before. From
another module a private field cannot be read, written, or named in a
construction, and the diagnostic says whose it is:

  - **Construction** from outside writes every field, so it is allowed only
    when every field it would write is one the caller could write anyway. A
    private field **without** a default refuses construction outright —
    `acct.Account("ann", 5)` — and the module must provide a function (or a
    static method) that builds one. That is the purpose: a type with an
    invariant hides the field the invariant is about, and its module's own
    functions become the only way in. A private field **with** a default
    blocks nothing while it is left out; naming it is refused.
  - **Operations the compiler provides are the type's own**, not a reach
    into it: `clone(x)` copies every field, private ones included. `print`,
    `==` and friends call the type's methods (§6.2), whose `pub` decides.
  - A `pub` field on a private type is allowed and means nothing until the
    type is exported; a value of a private type that escapes through a
    `pub` function can be passed along, but its fields can be neither read
    nor written outside.

`pub` may be written on a field, never on a parameter, a variant or an
interface method.

### 3.3a `const` types

```c
const type Money {
    str cur;
    int cents;
    List<Rate> rates;
}
```

**Every instance of a `const type` is frozen, deeply, from the moment it is
constructed**, and nothing in it ever changes: not a field, not anything a
field reaches. It is §4.1's `const`, applied to every value of the type
rather than to one name. A change is written as a new instance:

```c
Money Money.plus(int c) { return Money(cur, cents + c, rates); }
```

Its fields may be of any type, `const` or not. The construction freezes
the new instance and everything it reaches, the way a `const` binding does
(§4.1): a graph nothing else holds is frozen in place, and one with a part
held elsewhere — `Money("EUR", 100, rs)` while `rs` is still a local — is
**deep-copied and the copy frozen**, so changing `rs` afterwards does not
reach the instance. The cost is paid once, at the construction, and only
for parts that are not frozen already; every read after it is free.

  - **A change the compiler can see is an error**: a field store, an index
    store or a changing method of a collection, through any chain that
    passes through an instance — `m.cents = 1`, `m.rates[0].bp = 1`,
    `m.rates.push(r)`, and in a method of the type a bare field, `cents =
    1` or `rates.clear()`. Replacing a field that *holds* one in a mutable
    object (`h.m = Money(..)`) is not a change to the instance, and is fine.
  - **A change it cannot see traps**, as for any frozen value: a part of
    an instance handed to a function that writes it, or a method that
    changes its receiver through another method.
  - `this` is frozen in every method of the type, and so is everything
    read through it.
  - A value of a `const type` may be read out of a view (§4.2) and then
    stored or returned, since nobody can change it, and it may be passed to
    `spawn` (§5.9).
  - `clone(m)` is `m` itself: a copy could never be told from it, and a
    mutable instance of the type cannot exist.
  - **It holds no I/O** (§4.1): a `const type` with a destructor, or with a
    field that can hold a type with one, is refused; one that holds such a
    value behind an interface traps at the construction.
  - Only a struct can be `const`: not an interface, an enum or a distinct
    type.

### 3.4 Interfaces

An interface is a set of method signatures:

```c
interface HasArea {
    int area();
}
```

A listed parameter may not have a **default**. A default is a name the
caller writes (§4.2), and a call through an interface passes positions to a
vtable slot, so the name never arrives; declaring one is an error where it is
written. The type's own method may still have one, and a direct call on that
type honours it.

Satisfaction is **structural**: a type that has every listed method with a
matching signature -- the same types, and `const` (§4.2) on every parameter,
and before the method, where the interface has it -- satisfies the interface, with no declaration saying so.
Assigning such a value to an interface-typed slot is allowed; assigning one
that does not is a compile error naming the missing method.

The standard library uses this rather than declaring the relationship:
`io.Stream` is the five-method read/write protocol, and `io.File` satisfied
it before it was written — the interface was added to `io` without touching
`File` at all. `io.Buffer` satisfies it too, which is why `io.copy` and
`io.read_line_of` work the same on a file, on standard input and on bytes in
memory, and why a type declared in another program is a stream as soon as it
has the methods.

An interface value is a pair: the object, and the method table of its type
(`docs/types.md` §8). The pair is made where a value of a concrete type is
given for the interface, and dispatch goes through the table. An object
itself does not say what type it is — its header is one 8-byte word, the
reference count with a few flags and an enum's tag — so a collection of
interface values keeps two words for each element where any other keeps one.
A slot is keyed by a method's **name and its shape**, so two interfaces
declaring `m` with different signatures take different slots rather than
sharing one that each call site would cast its own way.

Two kinds of method cannot satisfy an interface, both because of how
dispatch works rather than by policy:

  - a **static** method, which has no receiver to dispatch on — its
    signature is one argument short of what the slot is cast to;
  - a method on a **distinct** type, which is erased before the IR and so has
    no method table of its own. Dispatch would always find
    the base type's method.

### 3.5 Embedding

An anonymous field, named after its type, promotes that type's fields and
methods into the outer type:

```c
type Animal { str name; }
type Dog { Animal; int legs; }

Dog d = Dog(Animal("Rex"), 4);
print(d.name);      // "Rex", promoted from Animal
```

Promotion is by synthesised forwarder methods, run to a fixpoint, so
embedding an embedder works. A real method on the outer type **shadows** a
forwarder of the same name; two embedded types offering the same name with no
outer method to break the tie is an error at the use site.

**A promoted field keeps its own visibility** (§3.3), judged on the type
that declares it: embedding another module's type promotes its `pub` fields
and none of its private ones, and a `pub` field stays public when promoted
through an embedded field that is itself private. A private field this
module cannot see does not claim its name here either, so a method of the
embedding type may give a local that name — otherwise adding a private
field to a library type would break the modules that embed it.

**Static methods are not promoted.** A static has no receiver, so there is
nothing for a forwarder to forward to: `Dog` does not gain `Animal`'s
statics by embedding one.

Embedding is composition. There is no inheritance and no method overriding
(`docs/types.md` §5).

### 3.6 Distinct types

```c
distinct int Price;
distinct int Quantity;
```

A distinct type has the **same representation** as its base and a different
identity. `Price` and `Quantity` are not interchangeable, and neither is
interchangeable with `int`.

Distinctness is erased before the IR, so it costs nothing: no allocation, no
wrapper, no indirection. A `distinct int` is an `int` in the emitted C.

Conversion is explicit and free, spelled as the base type:

```c
Price p = Price(500);
int cents = int(p);
```

Arithmetic on a distinct type stays in that type: `p + p` is a `Price`. That
is the point — a `Price` that decayed to `int` on the first addition would
protect nothing. Mixing `Price` and `Quantity`, or `Price` and `int`, is an
error; convert first.

The base may be any type, generic ones included. A distinct **collection**
is still a collection — it indexes, iterates and answers its base's
methods — and a collection literal written where one is expected builds it
directly, because a literal has no type of its own until its place gives it
one. Converting back is spelled as the base type, like `int(p)`:

```c
distinct List<int> Bag;

Bag b = [1, 2, 3];
b.push(4);
List<int> plain = List<int>(b);
```

A distinct type may declare methods of its own, and one it declares comes
before any built-in method of its base: `str Price.show()` is called as
`p.show()` although `int` has built-in methods too. Inside one, `this` is the
distinct value (§4.3).

There are no type aliases. An alias that is not distinct documents and does
not enforce, which is a comment with syntax.

### 3.7 Enums

A value that is exactly one of several shapes, each able to carry its own
data:

```c
enum Option<T> {
    None;
    Some(T);
}

enum Shape {
    Empty;
    Circle(int);
    Rect(int, int);
}
```

A payload is **positional and unnamed**. A variant is not a struct — if
there is enough in it to want field names, the payload should *be* a struct.
An enum with no variants is an error: no value of it could ever exist.

Construction writes the enum type in full:

```c
Option<int> a = Option<int>.Some(1);
Option<int> b = Option<int>.None;
Shape c = Shape.Rect(3, 4);
```

The type is written rather than inferred because a variant with no payload
has nothing to infer it from, and one rule beats a rule with an exception.

An enum is a reference type like a struct, and it owns its payload: a
reference going in is retained, and released when the enum is freed.

**A note on cost, which is not a rule.** An enum whose every payload is an
`int`, a `float`, a `bool` or another such enum is compiled to a value passed
by copy: no allocation, no refcount, nothing to free. So `Option<int>` and
`Result<int, E>` for a scalar `E` are free to return from a function called
several million times, and a codec's inner loop can report failure with the
type that says so instead of a sentinel. Nothing above changes — an enum is
still a reference type, `==` is still its `eq`, a payload still cannot be
assigned — and nothing tells you which representation a type got, because
nothing can see it. `docs/value-enums.md` has the rule and the measurements.

There is no subtyping here. `Circle` is not a type and not a subclass of
`Shape`; it is one of the shapes a `Shape` can be. The only way to get at a
payload is `match`.

### 3.7a `Option` and `Result`

Two enums the language declares for you:

```c
enum Option<T>    { None; Some(T); }
enum Result<T, E> { Ok(T); Err(E); }
```

They are built in for a hard reason rather than a convenient one: **a
built-in method cannot return a type the program defines**, because the
compiler has to know what `xs.index_of(v)` gives back. Without a blessed
`Option` that method cannot exist at all. The second reason is composition —
two libraries with their own `Result` cannot pass one through the other.

A program may not redeclare either.

Past the declaration they are ordinary enums: the same `match`, the same
exhaustiveness, no special construction syntax. `Option` has three methods,
and no more:

| | |
|---|---|
| `o.is_some()`, `o.is_none()` | the question, without a `match` |
| `o.or(v)` | the value, or `v` if there is none |

`is_none` is kept even though it is `!o.is_some()`. The single-`cmp` rule
looks like it forbids this, but it is about something else: four comparison
methods could disagree, because each is an implementation the author writes.
`is_none` is generated from `is_some` by the compiler and cannot drift.

There is no `unwrap`. Trapping on `None` is what `Map.get` used to do, and
putting it back behind a shorter name would undo the reason for the change.
Taking the value out and keeping it is what `match` is for.

`Result` has two, and no more:

| | |
|---|---|
| `r.is_ok()`, `r.is_err()` | whether it failed, without a `match` |

They are there for symmetry: `Option` can be asked its question, so
`Result` can be asked its own, and counting failures or choosing what to try
next should not take a four-line `match` that binds a payload only to
ignore it. **`?` propagates the failure; `is_ok` asks without taking
anything apart** — the Result is unchanged and can still be matched.
`is_err` is generated from `is_ok`, as `is_none` is from `is_some`.

There is no `or` on a `Result`. `None` carries nothing, so falling back
from it loses nothing; an `Err` carries the reason, and a one-call way to
throw it away is what the discarded-Result rule exists to prevent.

**A function that can fail but has nothing to return is
`Result<void, E>`.** A `void` payload is no value, so it is dropped: at
`Result<void, E>`, `Ok` is a variant that carries nothing, and it is written
exactly like every other payload-less variant — no special case:

```c
Result<void, str> check(int x) {
    if (x < 0) { return Result<void, str>.Err("negative"); }
    return Result<void, str>.Ok;
}

check(a)?;                  // a statement: there is no value to give
match (check(b)) {
    case Ok: { ... }
    case Err(str e): { ... }
}
```

The same holds for any generic enum at `void` (`Option<void>` has a `Some`
that carries nothing, and no `or`). A struct cannot be instantiated at
`void`: a field is named at every construction and every read, so it cannot
quietly vanish the way a payload does.

### 3.8 Generics

Type parameters on a type or a function:

```c
type Wrap<T> { T item; }
T unwrap<T>(Wrap<T> b) { return b.item; }
```

Generics are **monomorphised**: each instantiation becomes a separate
concrete type or function before the IR, so there is no boxing and no runtime
type argument. Unused instantiations are not emitted.

A **method on a generic type names the type's parameters on its receiver**,
and a method may have type parameters of its own, on any type:

```c
T Wrap<T>.get() { return item; }
Wrap<U> Wrap<T>.swap<U>(U v) { return Wrap<U>(v); }
T Picker.pick<T>(List<T> xs) { return xs[at]; }
```

The names on the receiver are the method's; they need not match the type
declaration's, and there must be as many. `T Wrap.get()` for a generic `Wrap`
is refused: the signature should say what `T` is without sending the reader
to the type. A method on a generic type is instantiated with each
instantiation of the type, and is checked only then, like the rest of a
generic declaration.

A generic method's own type arguments are inferred like a function's, and
that needs the receiver's type written down too: the receiver must be a
local, a parameter, a construction, or — inside a method — a receiver
field (on a generic type, when the method names the type's parameters as
its declaration does). `make().pick(xs)` is refused, with that said; bind `make()` to a
local first.

A generic function's type arguments are **inferred from its arguments**;
there is no `f<int>(x)`, because after a name that is not a type `<` would be
a comparison. Each type parameter must be reached by a mandatory parameter
whose argument has a written type: a literal, a construction, an enum variant,
or a local or parameter (whose declaration spells its type). A collection
literal contributes its first element — `first([1, 2])` against `List<T>`
binds `T` to `int` — and an empty one contributes nothing.

What the arguments leave open is inferred from **where the value goes**, if
that has a written type: a declaration, an assignment, a `return`, or a
parameter of a non-generic function it is passed to — the same places a
collection literal takes its type from. So a helper whose type parameter is
only in its return type can be called:

```c
Result<T, str> fail<T>(str why) { return Result<T, str>.Err(why); }

Result<int, str> half(int n) {
    if (n % 2 != 0) { return fail("odd"); }     // T is int, from the return type
    ...
}
```

The arguments speak first; the destination only fills in what they left.
Anywhere else — `print(nothing().is_some())`, a receiver, an operand — there
is nothing to infer from, and the compiler says so and asks for a local with
a written type. A `pub` generic function is called from another module like any other,
as `lib.first(xs)`.

There are no constraints on type parameters yet. A generic body that does
something a given argument cannot do fails when that instantiation is
checked, naming the instantiation.

### 3.9 Collections

A collection is written as a **literal**, and the type it is being written
into says which collection it is. There is no constructor form; `List<int>()`
is refused, because two spellings of one thing is one too many.

| Literal | Type it makes |
|---|---|
| `[]` | an empty `List<T>` or `Array<T>` or, in `Array` position, length 0 |
| `[a, b, c]` | a `List<T>` or an `Array<T>` of length 3 |
| `[v; n]` | `n` slots, every one of them `v` |
| `[P(..); n]` in an `Array` of structs | `n` structs, each built by an evaluation of its own |
| `[]`, `[a, b, c]` in `FlatList` position | a `FlatList<T>` of new items (§3.9a) |
| `{}` | an empty `Map<K, V>` |
| `{k: v, ...}` | a `Map<K, V>` with those entries |
| `{}`, `{k: v, ...}` in `OrderedMap` position | an `OrderedMap<K, V>`, its entries in the order written |
| `Chan<T>(cap)` | a bounded channel — not a literal, because a capacity is not contents |

```c
List<int> xs = [];              Array<int> a = [10, 20, 30];
List<int> ys = [1, 2, 3];       Array<int> z = [0; 5];
Map<str, int> m = {};           Map<str, int> n = {"a": 1, "b": 2};
OrderedMap<str, int> o = {"b": 2, "a": 1};
```

`[v; n]` evaluates `v` **once** and puts the same value in every slot. For a
reference type that means `n` slots pointing at one object, which is what
sharing already means everywhere else in the language. An `Array` of structs is
the exception, next.

**An `Array` holds its items themselves**, side by side in one piece of memory,
and its length never changes. Numbers are like that anyway. A struct is there
with its fields, as in a `FlatList` (§3.9a):

```c
type Point { int x; int y; }

Array<Point> grid = [Point(0, 0); 100];     // 100 points
grid[3].x = 7;                              // changes one of them
grid[4] = Point(1, 1);                      // new content for that place
Array<Point> two = [clone(grid[3]), Point(2, 2)];
```

So `[Point(0, 0); 100]` evaluates what stands before the `;` once for each item,
after the length, and not once for all. The rules for the items are those of a
`FlatList`: an array takes only new objects, and one that exists already,
`[p; 100]` or `grid[0] = p`, is an error that names `clone`; a reference to an
item is for using, not for keeping. Since the length is fixed there is no
change of size to look out for, neither when the program is compiled nor when
it runs. `clone` and `slice` copy the items, each as `clone` copies one, and
`sort` and `reverse` move them.

An item whose size is not the same for all of them has a slot with a reference,
as in a `List`: a text, a `bytes`, a collection, an enum. The same holds for a
`const type`, where nobody can tell, and for a type without fields. An
interface is an error that names `List`. `Array` is the fixed block of memory
that C has; `FlatList` is one that grows; `List` is the default, for objects
that are shared.

A literal has no type of its own — it takes one from where it is written.
That is the only place in the language where type information flows inwards,
and it flows exactly one level: a literal needs a declared type, a field, a
parameter or a return type above it. `[].size()` is an error, because there
is nothing above it to ask.

`Array` has no uninitialised slot: there is no null, so a length and a fill
value arrive together or the length is the number of elements written.

A **`Map` key** is an `int`, a `str`, or a user type that declares both
`int T.hash()` and `bool T.eq(T other)` (§4.4a) — and that **hashes equal
keys equally**: if `a.eq(b)` then `a.hash() == b.hash()`. There is no
`Hashable` interface to implement; declare the two methods and the type is a
key. A key type missing either is refused at the line that builds the map,
naming both if both are missing. A **module constant** map (§4.5) keyed on a
user type is refused: its table is static data, so the compiler has to hash
every key itself, and it cannot run the program's `hash`. The same holds for
an `OrderedMap`.

The contract is the program's to keep — the compiler checks that both
methods are there with the right signatures, not what they compute. A `hash`
that contradicts `eq` loses entries; a `hash` that answers the same for
every key is merely slow, and correct. The runtime mixes whatever `hash`
returns before probing, so a plain field or a small sum is a fine `hash`.

Indexing with `[]` works on `Array` and `List`, reads and writes both. An
index outside `0 .. len-1` **traps**.

Methods:

| Receiver | Method | Meaning |
|---|---|---|
| `Array`, `List`, `Map`, `str` | `size()` | element count |
| `Array`, `List` | `contains(v)` | `int`, `float`, `bool` and `str` elements only |
| `Array`, `List` | `index_of(v)` | `Option<int>` — `None` if it is not there |
| `List` | `slice(from, to)` | a piece (§3.9b) holding `from .. to`, half-open; **traps** if out of bounds |
| `Array` | `slice(from, to)` | a fresh `Array` holding `from .. to`, half-open; **traps** if out of bounds |
| `Array`, `List` | `reverse()` | in place |
| `Array`, `List` | `sort()` | in place, ascending; `int`, `float`, `str`, or a type with `cmp` |
| `List` | `push(v)` | append |
| `List` | `pop()` | remove and return the last element; traps if empty |
| `List` | `insert(i, v)` | at `i`; `i == len` appends, beyond that traps |
| `List` | `remove_at(i)` | remove and return the element at `i` |
| `List` | `clear()` | drop every element |
| `Map` | `set(k, v)` | insert or replace |
| `Map` | `get(k)` | `Option<V>` — `None` if the key is not there |
| `Map` | `contains(k)` | is the key present |
| `Map` | `remove(k)` | delete if present |
| `Map` | `clear()` | remove every entry |
| `Map` | `keys()` | a fresh `List<K>` of the keys |
| `Map` | `values()` | a fresh `List<V>` of the values |
| `OrderedMap` | all of `Map`'s | the same, but `keys()` and `values()` come in insertion order |

**One name for each question.** `size()` answers "how big" on a `str`, an
`Array`, a `List` and a `Map`; `contains()` answers "is it in there" on all
of them. There is no `len`, and no `has`. A free function for strings and a
method for everything else was two spellings of one idea.

On a `Map`, `contains` asks about a **key** — the same thing `get` and
`remove` take.

`slice` is `substr`'s contract on a collection: half-open, so `slice(i, i)`
is empty and `to - from` is the size, and a range outside `0 .. size()`
**traps** instead of clamping — a range the program computed wrong is a bug,
and a quietly shortened answer hides it in whatever computed the range. The
name differs from `substr` because a list holds no text; the shape of the
call is what has to match, and does. It answers with the kind it was called
on — an `Array`'s slice is an `Array`, and a `distinct List<int>`'s is that
distinct type, as `clone` does. An `Array`'s slice shares the elements,
retaining each, also as `clone` does; its structs are copied. A `List`'s slice
copies nothing (§3.9b). The command line without the program's own name is
`argv.slice(1, argv.size())`; before it, taking any sub-range needed a loop.

`contains` compares the way `==` does — `str` by value, `int` and `bool`
directly — and refuses a user type, which would need its own comparison.
`index_of` returns `Option<int>`. The runtime finds `-1` for absent and the
compiler turns that into a `None` before anything can see it — the sentinel
never reaches the language.

`sort` is a **stable** merge sort — equal elements keep their order — because
sorting by one key and then another is the ordinary way to get a compound
order, and that only works if the second sort leaves ties alone. Strings
order lexicographically, and a prefix sorts before what extends it. Floats
get a total order: `-inf < … < ±0.0 < … < +inf < NaN`.

A **user type sorts by its own `cmp`** (§4.4a, §6.2) — the same method `<`
uses, so a sorted list and a comparison can never disagree:

```c
type Item { int rank; str tag; }
int Item.cmp(Item o) { return rank - o.rank; }

List<Item> xs = [Item(3, "a"), Item(1, "b"), Item(3, "c")];
xs.sort();                      // 1-b, 3-a, 3-c
```

Nothing is passed to `sort`: the runtime is holding the element, and the
element carries its type. A type with no `cmp` is refused where the `sort`
is written, naming the method to declare. Two cases are refused for the same
reason: a `cmp` **inherited by embedding** (§3.5) takes the *embedded*
type — the promoted method keeps its original parameter — so the embedding
type must declare its own; and a list of an **interface** cannot be sorted,
because two elements can be different types and one's `cmp` would be handed
the other. Sorting a `List<T>` of a type whose `cmp` is private to another
module is refused too (§2.1), like every other by-name lookup.

**A collection may not be changed while the runtime is using it.** `sort()`
calls the element type's `cmp`, and a `Map` keyed on a user type calls that
type's `hash` and `eq`; for the length of one such operation the collection
it is running on is *in use*, and a change to that collection from inside
the callback is a trap (§7.4):

```
trap: the list changed while it was being sorted: `cmp` may read the list
being sorted, but not change it
```

Reading it is fine, and so is changing anything else — another list, another
map, the elements' own fields. What is refused is `push`, an index store,
`set`, `remove`, `clear`, `reverse`, a second `sort`, and letting go of the
last reference to it. The reason is that the operation holds state the
change would invalidate: the address of the element buffer, which a `push`
reallocates, and a slot index, which a rehash makes meaningless. Mutating a
collection while it is being sorted or probed is a bug in the program, so it
stops the program rather than producing a wrong answer — which is what it
used to do, silently, when it did not crash.

**Releasing an element is different, and is not a trap.** `clear`, `remove`
and a `set` that replaces all end a value's life, and a destructor (§4.4) is
program code that may reach the collection it is being released from. There
is no half-finished answer to protect here — `clear` leaves an empty
collection whichever way round the work is done — so instead of refusing the
change, **the collection is put into its final state before anything is
released**: `clear` detaches the whole buffer or table, `remove` takes the
entry out, `set` stores the new value. A destructor therefore sees a
*finished* collection, never a half-cleared one:

```c
void Entry.drop() { owner.items.remove_at(0); }   // legal
r.items.clear();          // each drop sees items empty; the removes find nothing
```

It may read it (empty, or one entry shorter), change it — a `push` from a
destructor under `clear` leaves that element in the list when `clear`
returns — change any other collection, or drop the last reference to it.
None of that traps. The order is the one the example shows: the release
happens *after* the collection is already in its final shape, which is why a
destructor that writes the same place wins. The same holds for an index
store and a field store: the new value is in the slot before the old one's
destructor runs (docs/reentrancy-decision.md, "The release paths").

`remove_at` is spelled that way because Java has both `remove(int)` and
`remove(Object)` and the overload is a standing trap. One name, and it says
which it means.

`get` returns an `Option<V>` (§3.7a). It used to trap, because with no way
to express absence the only honest choices were to trap or to make every read
go through a separate check — and an `Option` cannot be forgotten the way a
preceding `contains` can, nor does it hash the key twice.

A map is read with `for (K key, V value in m)` (§5.5), which builds nothing
and searches nothing. **The order is the table's, not insertion order**, and
it changes when the table rehashes — do not depend on it. `keys()` and
`values()` each build a new `List`, for a program that needs one: to sort the
keys, or to add entries while it goes over those that were there.

**An `OrderedMap<K, V>` is a map that keeps its order.** It has the methods,
the literal and the key types of a `Map`, and differs in one promise: a loop
over it, `keys()` and `values()` come in the order the keys were first set.

  - `set` on a key that is there replaces the value and keeps its place;
  - `remove` keeps the order of the rest, and a removed key that is set again
    comes last;
  - `clone`, a `const` and a module constant keep the order.

```c
OrderedMap<str, int> m = {"z": 1, "a": 2};
m.set("k", 3);
m.set("z", 9);          // m.keys() is ["z", "a", "k"]
```

It is a type of its own: a `Map` is not accepted where an `OrderedMap` is
wanted, nor the other way round. Use it when the order matters, or when the
map is read from front to back more than it is searched: its entries lie next
to each other in memory. Up to 8 entries it has no hash table and compares
the key with each one. `Map` is the default for everything else.

**A map in the order of its keys is `sortedmap.SortedMap<K, V>`**, from the
standard library, not a type of the language. It has the methods of a `Map`,
`first()`, `last()` and ranges, and is given the order of its keys as
`sort.by` is:

```c
import sortedmap;

sortedmap.SortedMap<str, int> ages = sortedmap.by(sortedmap.str_order);
ages.set("mia", 41);
ages.set("ben", 7);
sortedmap.Cursor<str, int> entry = ages.range("a", "m");    // "m" is not in it
while (entry.did_advance()) {                               // all() for every entry
    print(entry.key() + " " + entry.value().to_str());
}
```

The loop may replace values, and remove the entry it is at with
`entry.remove()`; another key that comes or goes traps at the next step.
`for (K key, V value in m)` is for the two built-in maps only. A copy is
`ages.copy()`: `clone` goes one level deep (§3.3), which here gives a second
name for the same entries. Because it holds an order, which is an interface, a
SortedMap cannot be a `const` local or a module constant; a `const` parameter
may be one. `lib/sortedmap.m31` has the details.

### 3.9a `FlatList`

A `List<Point>` holds references: each point is an object of its own, somewhere
on the heap. A **`FlatList<Point>` holds the points themselves**, side by side
in one piece of memory. Building a million of them is not a million
allocations, and reading them in order reads memory in order.

```c
type Point { int x; int y; }

FlatList<Point> v = [Point(1, 2)];
v.reserve(100);             // room for 100, so that no push has to grow it
v.push(Point(3, 4));        // built in the list
v[0].x = 5;                 // changes the item in place
v[1] = Point(6, 7);         // new content for the same place
Point last = v.pop();       // takes the item out: an ordinary object
for (Point p in v) { print(p.x); }
```

The methods are `push`, `pop`, `size`, `clear`, `truncate(n)`, which keeps the
first `n` items, `reserve(n)`, which makes room for `n` and never shrinks, and
`sort`, by the items' own `cmp` and stable as on a `List`. `clone(v)` copies
the list with its items, each of them as `clone` copies one.

**`List` is the default.** It is the one for items that are shared, that are
kept while the list changes, or that stand behind an interface. An item of a
`FlatList` has to be a struct with fields. An interface or an enum, whose
objects differ in size, a collection, a `const type` and a plain number are
errors that name `List`; a `List<float>` is flat already.

**A new item is a new object.** `push`, `v[i] = ..` and a literal take a
construction, a `clone(..)`, or a call of a function that builds what it returns
(the rule of `stack(f(x))`, §7.7). Given an object that exists already they are
an error that names `clone`, since the list would hold a copy of it: nothing is
copied silently. `[v; n]` is an error for the same reason. The arguments of the
construction are evaluated first, and may use and change the list.

**A reference to an item is for using, not for keeping.** `Point p = v[i]`, a
loop variable and `v[i]` itself refer into the list. Such a reference may be
read, changed through, and given to functions and methods. It cannot be

  - returned, stored in an object or a collection, put in an `Option`,
    captured by a lambda, or sent to another thread;
  - given to a function that may do one of these. All that could be called
    behind an interface counts;
  - bound by `const`, which promises that the value does not change;
  - assigned to a variable that is there already, and a variable that is
    declared with one cannot be assigned later. Remember the index instead:
    `if (v[i].x > v[best].x) { best = i; }`.

`clone(v[i])` makes an object that can do all of that. What an item holds, a
text or an object in one of its fields, is counted as everywhere and may be
kept: `str s = v[i].name`.

The reference keeps the list alive, so it stays good when `h.points` is set to
another list. It means the place: after `v.sort()` or `v[i] = ..` it shows what
is there now.

**The size of the list does not change while such a reference is in use**, from
where it is made to the last place that uses it. In one function that is an
error:

```c
Point p = v[0];
v.push(Point(1, 1));        // error: changes the size of the list `p` is in
print(p.x);
```

Without the last line it is fine. Where the change is made by a function, a
callback or a destructor, or through a second name of the list, it cannot be
seen when the program is compiled. Then the program stops at the change:

    trap: the list changes size while `p` (line 3) refers to it

An item that is given to a function counts as in use until the function
returns. Only around a call that may change the size of a list of the same type
does the program do anything for this; a loop without such a call has no cost.

An item has the header of an object, so a `Point` of two `int`s takes 24 bytes.
In an arena (§7.6) the list and its items are there; a buffer that the list has
outgrown stays until the arena ends, up to 256 KB of it, so `reserve` is worth
more there. In
`stack(..)` the list itself is in the frame, and its items and what is built
for them are on the heap.

### 3.9b Pieces of a `List` and of `bytes`

`xs.slice(from, to)` of a `List`, and `substr`, `trim` and `split` of a
`bytes`, copy nothing. What they give back is a **piece**: a small object of
the same type that refers to what it was cut from, its source. That is always
so, whatever the size; a copy is written out, `clone(piece)`.

```c
List<int> xs = [1, 2, 3, 4];
List<int> mid = xs.slice(1, 3);     // 2, 3: refers to xs
xs[1] = 20;                         // mid shows 20
xs.push(5);                         // fine, mid stays as it is
List<int> own = clone(mid);         // a list of its own
own.push(6);
```

  - **A piece is read-only.** Whatever changes a collection — an index
    assignment, `push`, `extend`, `sort`, `clear` and the rest — **traps** on a
    piece. Where the function itself shows that it changes one, it is a compile
    error. Both name `clone`. The slots are read-only, not what is in them: in
    `xs.slice(0, 2)[0].x = 1` the object is the one that `xs` has, and it may
    be changed.
  - **A change of the source shows in the piece**: a new value in a slot, and
    also `insert`, `sort` and `reverse`, which move items. Nothing traps here, so
    a slice taken to remember how the list was — an undo step, a comparison of
    before and after, a rotation in place — has to be a `clone`.
  - **The source may grow**, and it may not remove what a piece refers to.
    `pop`, `remove_at`, `truncate` and `clear` **trap** if they take anything
    away below the highest end that a piece has; what lies behind may go.
    `drop_front` moves every byte and traps while there is any piece. The
    source knows how many pieces it has and the highest end among them since
    there last was none, so it may still trap when the longest piece has gone
    and a shorter one is left. It never misses one.
  - **A piece keeps the whole source in memory**, however short it is. What is
    stored for long is better stored as `clone(piece)`.
  - **A piece of a piece** refers to the first source. **An empty piece** refers
    to nothing and stops nothing.
  - **An arena** (§7.6): a piece of something in an arena keeps the arena. In
    the brackets of `a.make(..)` the piece itself is built in the arena, and it
    counts as a piece of its source until the arena ends.
  - **A thread boundary** (§8.3): a piece crosses only together with its
    source. If anybody else still holds that, `send` traps and says to clone
    the piece.

A read buffer therefore clones what it hands out before it drops its front:

```c
bytes head = clone(buffer.substr(0, n));
buffer.drop_front(n);
```

`lib/` does that in every reader: what `read`, `read_until` and `read_all` of a
file, a pipe or a connection return is a value of its own.

A piece is a little slower to read than its source: each access outside a loop
takes one load more.

### 3.10 `bytes`

A growable, **mutable** run of octets: the buffer a read fills and a codec
works in. It is a builtin like `str` — lowercase, a type keyword, no type
argument — and a reference type like a `List`.

```c
bytes empty = [];                   // the sequence literal, typed by its place
bytes hi = [104, 105];
bytes zero = [0; 4096];
bytes text = "GET ".to_bytes();     // from text: a copy, and it cannot fail
```

**A byte is an `int` from 0 to 255.** `b[i]` reads one, `b[i] = v` writes
one, and `for (int x in b)` iterates them. There is no byte type: the
language has one integer type, and a byte is a value of it. Storing a value
outside the range **traps** rather than truncating — 256 silently becoming
0 is a wrong answer in exactly the code, checksums and codecs, least able to
notice. A constant outside the range is a compile error. An index outside
`0 .. size-1` traps, as on a `List`.

The literal is the `List` literal, and the same rule gives it a type (§3.9):
it needs a declaration, a parameter, a field or a return above it. That is
the whole construction story. There is **no `b"..."`**: a literal of a
mutable type cannot be one shared immortal object the way a string literal
is (§7.3), so it would allocate on every evaluation while looking like a
constant. Text that should become bytes says so with `to_bytes()`, and the
allocation is visible where it happens.

The representation is one byte per element — a length, a capacity and a
`uint8_t` buffer that `push` doubles — so a 4096-byte buffer is 4096 bytes.

Methods. The names are `str`'s wherever `str` asks the question, with the
same meaning over octets and **`bytes` arguments, never `str`**; crossing
between the two is always written out. On top of those, what a buffer needs
and an immutable `str` cannot have:

| | |
|---|---|
| `b.size()` | length in bytes |
| `b.push(v)` | append one byte; **traps** outside 0..255 |
| `b.pop()` | remove and return the last byte; **traps** if empty |
| `b.clear()` | size 0, keeping the buffer for reuse |
| `b.truncate(n)` | keep the first `n` bytes, keeping the buffer; already that short, nothing happens; **traps** below 0 |
| `b.drop_front(n)` | remove the first `n` bytes, moving the rest down; **traps** below 0 or above `size()` |
| `b.extend(other)` | append another `bytes` in place; `b.extend(b)` doubles `b` |
| `b.extend_str(text, from, to)` | append the octets `from .. to` of a `str`, with no `bytes` made of it first; **traps** unless `0 <= from <= to <= text.size()` |
| `b.substr(from, to)` | a piece (§3.9b), half-open; **traps** if out of bounds |
| `b.contains(sub)` | run-of-bytes search; an empty needle is found |
| `b.index_of(sub)` | `Option<int>` |
| `b.starts_with(p)`, `b.ends_with(p)` | |
| `b.split(sep)` | `List<bytes>` of pieces; keeps empty fields, **traps** on an empty separator |
| `b.trim()` | a piece without the ASCII whitespace at both ends |
| `b.to_upper()`, `b.to_lower()` | ASCII only; a byte above 127 is left alone |
| `b.repeat(n)` | |
| `b.hex()` | a `str`: lowercase, two digits a byte, no separator |
| `b.utf8()` | `Option<str>` — the text, if `b` is valid UTF-8 |
| `xs.join(sep)` | on a collection of `bytes`, the inverse of `split` |

`push`, `pop`, `clear`, `truncate`, `drop_front`, `extend`, `extend_str` and index
assignment change `b`; every
other method leaves `b` alone. `contains` and
`index_of` take a `bytes` because that is what they take on `str` — they
find a run, not an element.

**A buffer shrinks in place, from either end.** `truncate` and `drop_front`
both keep the allocation the way `clear` does, so a read loop that has
consumed a prefix says `b.drop_front(n)` instead of building a copy of the
rest and throwing the original away — an allocation and a copy per read.
They disagree about an argument past the end because the two questions do:
`truncate(n)` asks to be **at most** `n` long, which a shorter buffer already
is, and `drop_front(n)` asks for `n` bytes to be **removed**, which a shorter
buffer cannot do and which means whatever counted them has miscounted.
All of them **trap** if they would remove what a piece still refers to (§3.9b).

`==` and `!=` compare by value, as on `str`. There is no `+`: appending is
`extend`, in place, which is what a buffer is for. There is no ordering,
because `str` has none.

**Decoding is `utf8()`, not `to_str()`.** `to_str` is the name `print` and
`str(v)` find a type's text by (§6.6), so it has to be infallible; decoding
can fail, so it answers with an `Option`, the way `parse_int` does. It is
strict UTF-8: an overlong form, a surrogate, a code point past U+10FFFF or a
truncated sequence is `None`, never a replacement character — a decoder that
repairs hides the bug that produced its input. `hex()` is the other text a
`bytes` has, and it cannot fail.

So **`print(b)` and `str(b)` are refused**, naming `hex()` and `utf8()`. A
run of octets has no one text form — hex, decoded UTF-8 and an escaped
literal are all reasonable — and picking one for the program would freeze a
guess.

`clone(b)` is a copy that shares nothing: its bytes are not references, so
shallow and deep are the same. Sending a `bytes` over a channel moves it,
under the same rule and the same run-time uniqueness check as anything else
(§8.3); it holds no references, so the check is its count alone.

A `distinct bytes` is still a `bytes`, as a distinct collection is still a
collection (§3.6), and converts back with `bytes(v)`. A `bytes` cannot be a
`Map` key.

**`str` is text and `bytes` is octets** — decided, and the question this
section used to leave open (docs/text-decision.md). A `str` is always valid
UTF-8 (§3.2a); `bytes` is the only home for anything else, and `utf8()` is
the one door between them. Every source of text from outside goes through
it and answers with an error value when it says no:

| | |
|---|---|
| `io.read` | `Err(io.Error.InvalidUtf8)`; `io.read_bytes` is the file exactly |
| `io.read_line_of` | `Err(io.Error.InvalidUtf8)` — a `Result` has room to say why, where an `Option` would have to call it the end of the input |
| `fs.listdir` | an error for a name that is not UTF-8 |
| `os.arguments()` | **traps**, naming the argument and `os.arguments_bytes()`, which is every argument exactly |
| `os.env(name)` | `None`, as for an unset variable; `os.env_bytes(name)` tells the two apart |
| `os.env_map()` | leaves the variable out; `os.env_bytes(name)` still finds it |

Only `os.arguments()` traps, and it is the exception on purpose: every other
answer would put a `match` in every program that reads its command line, for
input almost no program ever meets. Rust makes the same trade -- its
`env::args()` panics and its `args_os()` is `arguments_bytes`. Everything else
here reports a value, because a file or a variable that is not UTF-8 is the
world, not a bug in the program (§6.6).

Text built from values at run time is built from code points with
`str.from_chars(xs)` (§6.5), or from octets by pushing them into a `bytes`
and decoding once with `utf8()`. A `\uXXXX` from a wire format is the first:
one code point, `str.from_chars([cp])`.

### 3.11 `simd8x16` (preview)

**Preview: the names and rules below may change before 1.0.** The decision,
the lowerings and the measurements are in `docs/simd-decision.md`.

Sixteen lanes of one octet each, lane 0 first: the vector the compiler lowers
to one SSE2 or NEON register, or to two 64-bit words where there is neither.
It is a builtin like `bytes`: lowercase, a type keyword, no type argument.
Unlike `bytes` it is a **value type**, copied by assignment like an `int`.

```c
// Bit i is set when byte at + i of text is a double quote.
int quote_bits(str text, int at) {
    const simd8x16 block = simd8x16.load(text, at);
    return block.equal(simd8x16.splat('"')).mask();
}
```

| | |
|---|---|
| `simd8x16.load(data, at)` | lanes `data[at] .. data[at + 15]` of a `str` (its UTF-8 octets) or a `bytes`; **traps** unless `0 <= at` and `at + 16 <= size` |
| `simd8x16.load_padded(data, at, fill)` | lane `i` is `data[at + i]` while that exists, else `fill`; never reads past the end; **traps** unless `0 <= at <= size` and `fill` is 0..255 |
| `simd8x16.splat(value)` | every lane `value`; **traps** outside 0..255 |
| `v.lane(index)` | lane `index` as an `int` 0..255; **traps** outside 0..15 |
| `a.equal(b)` | per lane: 255 where equal, else 0 |
| `a.less_than(b)` | per lane: 255 where `a`'s lane is below `b`'s, compared **unsigned** (0..255), else 0 |
| `a.and(b)`, `a.or(b)`, `a.xor(b)` | per lane, bitwise |
| `a.and_not(b)` | per lane `a & ~b` |
| `v.not()` | per lane `~v`, within the octet |
| `v.mask()` | an `int` 0..65535: bit `i` is the top bit of lane `i`; bits 16..63 are 0 |

**A lane is an `int` from 0 to 255**, the rule §3.10 gives a byte, and the
same trap guards it: a lane value outside the range traps rather than
truncating, and a constant outside it is a compile error. There is still no
byte type (§9).

**Methods, never operators.** `==`, `<`, `+`, `&` and the rest are refused on
a `simd8x16`, naming the method. There is no literal and no conversion to or
from any other type, in either direction. `print(v)` and `str(v)` are refused,
naming `lane()` and `mask()`, for the reason §3.10 refuses them on `bytes`.

**Locals, parameters and return values only.** A `simd8x16` may not be a
field, an element of a collection, a type argument, a module constant, a
lambda capture or a `spawn` argument; each is a compile error naming this
rule. A `const` local of one is legal and changes nothing, since there is
nothing to freeze.

`int`'s `count_ones()`, `trailing_zeros()` and `leading_zeros()` (§6.5a)
turn a `mask()` into positions.

The lowering is chosen when the emitted C is compiled: SSE2 on x86-64, NEON
on aarch64, 64-bit words on every other target and under `--simd=scalar`.
Every lowering gives the same lanes and the same `mask()`.

---

## 4. Declarations

### 4.1 Variables

Type-first, C and Java shaped:

```c
int x = 5;
const int limit = 10;
Point p = Point(1, 2);
```

The initialiser is **mandatory**. There is no declaration without a value,
because there is no zero value to give one.

**`const` means the value never changes, deeply** — on a local exactly as on
a module constant (§4.5). The name may not be reassigned, and the object it
holds, and everything reachable from it, may not be changed by anyone:

```c
const List<Point> ps = [Point(1, 2), Point(3, 4)];
ps.push(Point(5, 6));   // error: `ps` is const and cannot be changed
ps[0].x = 9;            // error: the same, through an index and a field
Point p = ps[0];
p.x = 9;                // traps: the Point was frozen with the list
```

Constness belongs to the **object**, not the name, because `=` aliases:
`List<int> b = a;` is a second name for the same list, and a rule about the
name `a` would say nothing about `b`. So a frozen object is marked, and every
way of changing an object checks the mark (§7.3).

**A `const` binds a constant snapshot of its value.** Which of two things
happens is decided at the binding, when it runs:

  - **Nothing else holds the value** — a literal, a fresh construction, a
    call's result nobody kept: it is **frozen in place**, with no copy.
  - **Something else holds any part of it** — `const List<int> a = b;`, or
    `[p]` while `p` still names the Point: it is **deep-copied and the copy
    frozen**. `b` stays as mutable as it was, and later changes to `b` do
    not reach `a`.

No `clone` is needed, and only one thing is refused (below): a value that
owns a resource. **The cost is stated at the
line: binding a `const` from a shared value costs a deep copy of it** —
time and memory proportional to the part of the graph that is not already
frozen. The copy keeps the shape: two references to one object stay two
references to one copy, and a cycle is copied as a cycle. Frozen and
immortal parts (another `const`, a module constant) and every `str` are
shared, not copied — so binding a `const` from another `const` costs
nothing. A part frozen only by a `const` block (§4.1a) is not one of them:
it thaws when the block ends, so it is copied like a mutable one, and
`const T c = b;` inside `const b { .. }` costs a deep copy of `b`. A copied cycle can never be broken — breaking it is a change — so,
as cycles are not collected (§7.1), it lives until the program ends.

The copy is left out where nobody could tell. `const Record r = records[i];`
copies nothing, and freezes nothing, if the function does with `r` only what
it could do with a `const` parameter (§4.2), and nothing that can run from
there to the end of the function writes to an object of a type `r` leads to,
or sends one to another thread. In a loop that includes the whole loop.

The rules for the name and its value:

  - **A change the compiler can see is an error**: assigning to the name,
    `a[i] = ..`, `a.f = ..`, or a method that changes a built-in collection
    (`push`, `pop`, `insert`, `remove_at`, `clear`, `set`, `remove`,
    `reverse`, `sort`, `extend`), through any chain of fields and indexes
    starting at the name.
  - **A change it cannot see traps**: the value passed to a parameter that
    is not `const` (§4.2), or held by another name, or a method that assigns
    a field of its frozen receiver. The trap is `cannot modify
    a constant`, or the one of §4.2 where a `const` block froze it.
  - **`clone(x)` is the copy that can be changed.** It is shallow, like
    every clone: a clone of a frozen `List<Point>` is a new list holding the
    same, still frozen, Points.
  - A frozen value is otherwise ordinary: it is read, passed, returned and
    stored like any other, is freed when its last reference goes, and moves
    across a thread boundary under the same rule as anything else (§8.3).
  - `int`, `float`, `bool` and `str` are immutable already, so `const` on
    them only forbids reassignment.
  - **A `const` cannot hold a value that owns a resource** (§4.4): an
    object whose type has a destructor, or anything that can hold one — an
    `io.File`, a struct with a `File` field, a `List<File>`. Copying one
    would release its resource twice; freezing one would leave it half
    usable, and its destructor would still change it. It is refused whether
    the value is shared or fresh:

    ```c
    const io.File g = f;                        // error: `io.File` owns a resource
    const Log log = Log(tags, io.open(p)?);     // error: `Log` can hold `io.File`
    ```

    The compiler refuses every binding whose type (after generics are
    instantiated) can hold one. Through an interface it cannot see the
    value, so the binding **traps** instead, before anything is frozen or
    copied: `a const cannot hold a value of type `T``. Bind such a value
    without `const`.

    The rule is general: **a constant holds no I/O.** A value that needs
    I/O is not `const`, in any of the forms — a `const` local, a `const`
    parameter (§4.2), a module constant (§4.5), a `const type` (§3.3a). A `const` block (§4.1a) is
    the one place an object that owns a resource is frozen at all, and
    using it there traps.

**Shadowing is not allowed.** A declaration whose name is already in scope is
an error telling you to rename one. A name means one thing for the whole
region a reader can see it in. Nothing shadows a type name either, nor a
builtin function (§6.6) in any module, nor a module the file imports, nor a
constant of the module (§4.5) — a parameter included, and a **field** of a
type the file declares (§4.3), promoted ones (§3.5) with it. A module the
file does *not* import is not in scope there at all (§2.1), so it is not
shadowed by anything and takes no name away.

### 4.1a `const` blocks

A local or a parameter can be frozen for a **region** instead of for good:

```c
while (true) {
    int n = f.read_into(b);
    if (n == 0) { break; }
    const b {
        parse(b, n);          // b is frozen here, and only here
    }
}                             // b is mutable again, and refills
```

Several names at once, comma-separated, no parentheses — the `{` closes the
list and there is nothing for parentheses to disambiguate:

```c
const a, b, c { .. }
```

`const NAME { .. }` freezes the object each name currently refers to and
**everything reachable from it**, the same deep freeze §4.1 describes,
**in place** — never a snapshot, so there is no copy. Leaving the block, by
any path — falling off the end, `return`, `break`, `continue`, or `?` —
thaws exactly the objects that block froze, and nothing else. Whatever was
already frozen when it began (a module constant, a `const` binding, an
enclosing `const` block) stays frozen, so a block is never a hole in
another freeze's guarantee.

The cost is a walk of the part of the graph that was not frozen yet, once
on entry and once on exit: time proportional to it, and a list of the
objects frozen, held for the block. A part already frozen is not walked
into, so a value that arrives frozen costs one test, and a value with no
references — a `bytes`, a `List<int>` — costs a flag set and cleared.

An object that owns a resource (§4.4) is frozen with the rest, for the
block: inside it, a method that changes the resource — reading a `File`
moves its position — traps like any other change. Binding a `const` from
such a value inside the block traps as it does anywhere (§4.1).

Inside the region the rules are exactly §4.1's, scoped to it: a change the
compiler can see through the name is refused at compile time, and one it
cannot see — through a parameter, say — traps at run time, with the same
message. A block that freezes a value already frozen by an enclosing block
does nothing extra, and does not end the outer freeze early:

```c
const buf {
    const buf {
        read(buf);
    }              // still frozen: the outer block still holds it
    grow(buf);     // traps
}
```

The same holds when the inner block names a different value that shares a
part with the outer one: it freezes, and afterwards thaws, only what the
outer block had not frozen already.

Only a local or a parameter may be named. A module constant is already
frozen for the life of the program, and naming one is refused: there is
nothing a block could do to it that binding it did not already do.

Parsing needs two tokens past `const`: an identifier followed by `,` or `{`
is the block form above; followed by anything else (another identifier, or
`<` for a generic type) it is the declaration (§4.1, §4.5).

### 4.2 Functions

```c
int add(int a, int b) {
    return a + b;
}
```

A parameter may have a default, which makes it optional:

```c
int scale(int v, int by = 2) { return v * by; }
```

A default — of a parameter or of a field (§3.3) — is evaluated afresh at
each call or construction that leaves it out, but it **belongs to the
declaration**: it is checked with the declaring module's names and privacy,
so a `pub` type may default a field to one of its module's private types,
and it sees no local, parameter or receiver field of whoever is calling. It
means what it meant where it was written.

**Mandatory parameters are positional. Optional ones are named.** There is
no choice about it, so one call is written exactly one way:

```c
scale(10);              // 20
scale(10, by: 3);       // 30

scale(10, 3);           // error: `by` is optional, so it is named
scale(v: 10, by: 3);    // error: `v` is mandatory, so it is positional
```

Positional arguments come before named ones. Named arguments may appear in
any order, since they carry their own name:

```c
int volume(int w, int h = 1, int depth = 1) { return w * h * depth; }
volume(5, depth: 3, h: 2);      // order among named arguments is free
```

The reason for the rule is that a reader should never have to count commas to
find which parameter a value lands in, and should never meet the same call
spelled two ways.

**A `const` parameter is a deep, read-only view.** The function reads the
argument and everything it leads to, and changes none of it:

```c
int total(const List<int> xs) { .. }

List<int> buf = [1, 2];
total(buf);                 // any argument will do
buf.push(3);                // and it can be changed again after the call
```

The caller does nothing for it. Three things are errors inside the function,
each at the line that does it:

  - **changing** the view or a part of it, through its own name, a local, a
    loop variable, a lambda, or a function or method that changes what it is
    given: `xs.push(1)`, `Item i = s.items[0]; i.n = 2;`, `bump(s.items[0])`;
  - **storing** the view or a part of it where it outlives the call: in a
    field or a collection of another object, or in a channel;
  - **returning** it or a part of it. Return a copy: `clone(s.first)`.
    `clone` is one level deep, so the clone of an object that leads to
    another mutable one still holds a part of the view.

A part whose type never changes is not meant by any of them: an `int`, a
`str`, an enum of those or a `const type` (§3.3a) read out of a view may be
kept and returned. So may a part be put into a local, or into a list or an
object the function makes itself, as long as it does not leave with it. The
function has to put it there itself, with a construction, an assignment or a
built-in method such as `push`: a function or method of the program that
stores what it is given is refused a part of a view, also when it stores it
in an object the caller made.

A channel a view leads to is not a part of it, since a channel is how threads
share: a function may send on it and receive from it. The view itself, or a
part of it that can change, cannot be sent.

A function or method that does not say `const` may still be called with a
part of a view: the compiler looks at what it does with it, and at what the
functions it calls do. Behind an interface it looks at the method of every
type the program gives to that interface.

**Nothing else changes a view either, while the function runs.** Only another
argument of the call can be a second name for a part of it, since a program
has no global variables that change and threads share nothing (§8). Where the
compiler cannot rule that out, it freezes the argument for the call, as a
`const` block does (§4.1a), and a change through the second name traps with
``cannot change an object while it is read through a `const` view``. `m31c
-emit-c FILE --verbose` lists the calls in loops that do this, by line:

```c
void add(const Box from, Box to) { to.n = to.n + from.n; }

add(a, b);                  // fine, unless `a` and `b` are one object
add(a, a);                  // traps in `add`
```

It is ruled out when nothing is changed through the other argument, when no
object of a type that is changed can be part of the view, when the other
argument was made by the caller and never given to anybody, and when the
argument is frozen already or a view of the caller's own.

  - An `int`, `float`, `bool`, `str`, or an enum whose payloads are all of
    those, is immutable or a copy already, so `const` on one of those only
    forbids assigning the name.
  - A method satisfies an interface method (§3.4), and a function or lambda a
    callback (§6.7), only if each parameter that is `const` in the interface
    is `const` in it. It may say `const` where the interface does not.
  - A function started by `spawn` (§5.9) takes its `const` arguments like the
    others: they move to the new thread. The name of a `const` block, or the
    caller's own `const` parameter, does not: both end while the thread may
    still be running.
  - A method called by the language itself (`cmp`, `eq`, `hash`) cannot have
    its arguments frozen. One that has a view and changes its other operand
    is refused.
  - A `const` parameter cannot be of a type that can hold a resource
    (§4.4): a constant holds no I/O (§4.1).
  - A field cannot be `const` (§3.3).

**`const` before a method** (§4.3) makes its receiver a view, by the same
rules: the method assigns no field and changes nothing a field leads to.

A method, or a function, that changes nothing its caller can see is also
cheaper to call: if the receiver is `const` and every parameter is `const` or
of a type that never changes, the call counts no reference to an operand read
out of a field or an element, as in `shapes[i].area()`. Any other method may
take its own object out of the list it was called through, so the call keeps
the object alive until it ends. For a call through an interface the interface
has to say `const`.

A function returning non-`void` must return on every path; falling off the
end is a compile error. A `while (true)` with no `break` out of it is a path
that never ends, so a function may finish with one and nothing after it —
and, like a statement after a `return`, a statement after one is an
unreachable-statement error. Only the literal `true` counts: there is no
constant folding, and a rule a reader can check by eye beats one that needs
the compiler's arithmetic. There are no multiple return values yet.

### 4.3 Methods

A method is a function whose name is qualified by its receiver type:

```c
int Rect.area() {
    return w * h;
}
```

Inside an instance method there is **one way to reach each part of the
receiver**:

  - a **field** by its bare name — `w`, never `this.w`;
  - a **sibling method** — an instance method of the receiver's type,
    declared or promoted by embedding (§3.5) — by its bare name, `area()`,
    never `this.area()`;
  - the **whole receiver** as `this`.

```c
enum Shape { Circle(int); Square(int); }

int Shape.area() {
    match (this) {
        case Circle(int r): { return 3 * r * r; }
        case Square(int s): { return s * s; }
    }
}

str Shape.to_str() { return "area " + str(area()); }

Counter Counter.bump() { n = n + 1; return this; }
```

A bare name or a bare call is unambiguous because nothing shadows anything
(§4.1). That includes a module: **a field of the receiver is nearer than a
module name, and a tie is refused rather than ranked.** `text.split(..)` in
a method of a type with a field `text` reads that field and calls a method
on it; it means the module `text` only in a file that imported it, and a
file that declares a type with a field `text` may not also import a module
called `text` — the field's declaration is refused, naming the field and
the import, so the same spelling never means two things in one file. The
standard library's module names are exactly the ones a struct wants
(`text`, `args`, `date`, `json`, `math`, `sort`, …), and a file that does
not import one of them may use it for a field freely.

`this.w` is refused with a diagnostic naming `w`, and `this.area()`
likewise, so the same read is never written two ways. A method the type does
not declare — a built-in one of a distinct collection's base, such as
`this.push(x)` on a `distinct List<int>` — is reached through `this`, because
it has no bare form.

A bare call inside a method that names both a sibling method and a function
in scope — this module's, the entry file's, or a builtin — is an error asking
for one to be renamed. Ranking one above the other would let a declaration
elsewhere in the module silently change what an existing call means. A
**static** method is not a sibling: it has no receiver, so it is always
called on its type, `Point.origin()`, inside a method as anywhere else.

`this` is an expression denoting the receiver. It is **borrowed**, exactly
like a parameter (§7.2): it can be matched on, passed to a function or a
method, given to a generic function (which infers its type argument from it),
compared with `==` where the type defines `eq` (§6.2), and assigned to an
interface-typed slot. Returning it is an ordinary owned return (+1). It is
not a variable: `this = x` is an error, and like any borrowed value it
cannot be moved across a thread boundary — send `clone(this)`, or, if the
type owns a resource and so cannot be cloned, move it where it was made
(§8.3).

Its type is the receiver's type. In a method on a distinct type it is the
distinct value (`int(this)` converts it to its base); in a method reached
through embedding it is the **embedded** value the forwarder called, not the
outer one.

`this` exists only inside an instance method. In a static method, a free
function or top-level code it is an error saying there is no receiver there.
It may not appear in a parameter's or a field's default either: a default is
evaluated where the call or construction is written, where `this` would be
some other method's receiver or none at all. As a keyword it can never be
declared as a name.

A method may be declared anywhere in the file, including before its type.

### 4.4 Destructors

A method named **`drop`** is the type's destructor. It runs when the
object's count reaches zero (§7.1) — at the end of the scope that held the
last reference, on a `return`, `?` or `break` that leaves it, when a variable
or element holding it is overwritten or removed — and never at any other
time:

```c
type Conn { int fd; bool open = true; }

Result<bool, Error> Conn.close() { ... }   // the early, checked way

void Conn.drop() {
    if (open) {
        ... release fd, ignoring failure ...
    }
}
```

  - It is declared `void T.drop()`: **no parameters, `void`**, not `static`,
    not `pub`, and with no type parameters of its own. Anything else named
    `drop` on a type is an error. A generic type may have one; it is
    instantiated with the type.
  - Only a **struct** may have one — not an enum, a distinct type or an
    interface — and an interface may not declare a method named `drop`.
  - **It cannot be called.** `x.drop()`, `this.drop()`, a bare `drop()`
    inside a method and `T.drop()` are all errors. Work a program may want
    to do early goes in an ordinary method, which the destructor calls too.
  - **It cannot fail.** It returns nothing, so it has no error to report; a
    failure the program must see is a `Result` from that ordinary method.
  - **It runs first, on a whole object**: every field is still alive. Then
    the fields are released, so a field's destructor runs after its
    owner's. Locals are released in reverse order of declaration.
  - **Its body is ordinary code.** A value made and let go inside a
    destructor is destroyed at the moment its count reaches zero, inside the
    body, before the destructor returns — the same rule as everywhere else,
    and the same as the same lines at the top level. A loop inside a
    destructor that opens and closes a file each time round holds one
    descriptor at a time, not one per iteration.
  - `this` is borrowed, as in any method (§4.3). Storing it anywhere that
    outlives the call **resurrects** a dead object, and traps (§7.4).
  - **It may change the collection it is being released from.** A `clear`, a
    `remove` or a replacing `set` puts the collection into its final state
    before it releases anything, so the destructor finds a finished
    collection — an empty list, a map already one entry shorter — and may
    read it, add to it, or drop the last reference to it. None of that
    traps, unlike the same act inside a `cmp` or a `hash` (§3.9). A pool
    slot handing itself back from `drop` is the case this is for.
  - It is **not promoted** by embedding (§3.5): the embedded value is a
    field, and its own destructor runs when it is released.
  - It runs on the thread that releases the last reference — for a value
    moved to another thread (§8.3), that thread.
  - **A value that owns a resource is never copied.** A type *owns a
    resource* if it has a destructor or can hold a value that does, through
    a field, an element or a variant's payload. `clone(x)` of a type with a
    destructor is an error — the copy would release the same resource
    again; `=` shares it instead. (A type that merely holds one, like a
    struct with a `File` field, may be cloned: the clone is shallow, so the
    File is shared.) And a `const` cannot hold one at all (§4.1).
  - Consequently **a destructor never runs on a frozen object**: nothing it
    could be called on is frozen. It may change its own fields, and any
    object it reaches that is not itself a constant — a `Lease` giving its
    slot back to its pool.

Not guaranteed: members of a cycle are never destroyed, so their destructors
never run (§7.1); nor do those of objects still alive when the program ends
— held by a running thread, or abandoned by `os.exit` or a trap. The top
level's own locals are released when it ends, so theirs do run.

`io.File` has one: a `File` let go without `close()` is closed then, silently
(docs/destructors-decision.md).

### 4.4a Reserved method names

Five method names have a **meaning the language gives them**. A type may
declare any of them, and gets the behaviour in the right-hand column; it may
not declare one with a different signature and mean something else by it.

| Name | Signature | What it is for |
|---|---|---|
| `drop` | `void T.drop()` | the destructor (§4.4) |
| `to_str` | `str T.to_str()` | `print(v)` and `str(v)` (§6.6) |
| `cmp` | `int T.cmp(T other)` | `<`, `<=`, `>`, `>=` (§6.2) and `sort()` (§3.9) |
| `eq` | `bool T.eq(T other)` | `==`, `!=` (§6.2) and a `Map` key (§3.9) |
| `hash` | `int T.hash()` | a `Map` key (§3.9) |

**A `cmp` or an `eq` that takes TWO parameters is a different method**, and
is allowed: `interface Less { int cmp(Point a, Point b); }` compares two
values handed to it, where the reserved one compares the receiver with one
other. Only the receiver-plus-one shape is installed in a type's method
table, so `sort()` and a `Map` key never reach the two-parameter one, and
which is which is visible in the declaration. This is the shape a comparison
callback takes (docs/closures-decision.md).

`cmp`, `eq` and `hash` are **checked where they are declared**, and a wrong
one is refused there rather than at a use:

```
`Key.hash` is a reserved method and must be declared `int Key.hash()`: this
one returns `str`. The language calls it itself -- a `Map` keyed on this
type -- so its signature is not the type's to choose; if this method means
something else, give it another name.
```

The reason is that **nothing in the program writes those calls**. `print(v)`
is visibly `v.to_str()`, so a wrong `to_str` can be refused at the `print`
that wanted it. But `sort()` and a `Map`'s probe call `cmp`, `eq` and `hash`
from the *runtime*, through pointers the compiler puts in the type's
metadata, and there is no line to hang the message on. Checking the
declaration means a type with a wrong `cmp` cannot compile at all, instead
of compiling until the first module that sorts it.

The shape rules, and what each refuses:

  - **not `static`**: all three act on a receiver.
  - **no type parameters of their own**: the call is made through one
    pointer, so nothing would infer them. (A generic *type* may declare
    them; they are instantiated with it.)
  - **`cmp` and `eq` take exactly one parameter**, not optional, of the
    receiver's own type — or of an **interface**, which is the other honest
    reading: `interface Ord { int cmp(Ord other); }` is an ordinary
    one-method interface (§3.4), and `int C.cmp(Ord)` satisfies it. That
    method means "compare me with any `Ord`", which is a different promise
    from "compare me with another `C`", so it is *not* what `sort` or a map
    key accepts. One name; the signature says which of the two it is.
  - **`hash` takes nothing**, and `cmp` and `hash` return `int`, `eq`
    returns `bool`.

`cmp`, `eq` and `hash` are the three methods **the runtime calls in the
middle of its own work**, so they carry a rule the others do not: while one
of them is running, the collection it was called on may be read but not
changed (§3.9). `to_str` and `drop` are called with nothing of the
runtime's half-finished, and carry no such rule.

They are **found by name, so they obey privacy** (§2.1), exactly as `to_str`
does: sorting another module's type needs its `cmp` to be `pub`, and using
another module's type as a map key needs both `hash` and `eq` to be `pub`.
The refusal names the method and the module it belongs to. (`drop` is the
exception, and the opposite one: it may not be `pub`, because nothing may
call it by name from anywhere.)

A method **promoted by embedding** (§3.5) keeps the embedded type's
parameter, so `Outer` embedding an `Inner` that has `cmp` does **not** get a
`cmp` of its own: the forwarder is `int Outer.cmp(Inner)`. That is checked on
the written signature and not on the machine-level one, which is identical
either way — calling it with two `Outer`s would read an `Inner`'s fields out
of an `Outer`. Declare `int Outer.cmp(Outer other)`, which wins over the
promoted one, and order by the promoted *field*.

### 4.5 Module constants

```c
pub const int MINUTE = 60 * SECOND;
const int SECOND = 1000;
const Array<str> NAMES = ["ms", "s", "min"];
const Map<str, int> KEYWORDS = {"if": 1, "else": 2};
```

`const` at the top level of a file declares a **module constant**, in any
module, the entry file included. At the top level `const` always means this;
a `const` local is written inside a block. The type is mandatory, as it is
on every other name.

**The value is computed by the compiler.** The initialiser is a *constant
expression*:

  - a literal — `int`, `float`, `bool`, `str`;
  - another module constant, of this module (`SECOND`) or another
    (`units.SECOND`, which must be `pub`), declared anywhere;
  - an operator applied to those: the arithmetic, bit, comparison and logical
    operators of §6.1 and `str` `+`, with the same types and the same rules
    as at run time — an overflow, a division by zero or a shift out of range,
    which would trap, is an error, and a float result must be finite (the
    rule a float literal follows, §1.5). `&&` and `||` short-circuit as they
    do at run time: `false && 1 / 0 == 1` is `false`, because the operand
    that would trap never runs — it must still be well typed. A string
    computed with `+` may be at most 2^20 bytes;
  - a collection literal of those, written into an `Array`, a `List`, a
    `bytes`, a `Map` or an `OrderedMap` (§3.9): `[a, b]`, `[v; n]`, `{k: v}`;
  - a construction of a user type (§3.3, §6.4) whose arguments are those:
    `Point(0, 0)`, `geo.Point(3, 4)`, `Shape(ORIGIN, [Point(1, 1)])`. A
    field left to its default takes the default, which must be a constant
    expression too, computed in the module that declared the type. The
    privacy rules of a construction hold (§3.3).

No call, field, index or method: a constant is never computed by running
the program. Constants may refer to each other in any order but
not in a circle; a cycle is an error that prints the whole chain.

**A constant's type** is `int`, `float`, `bool`, `str` or `bytes`, an
`Array`, `List`, `Map` or `OrderedMap` of those, or a user type (a `type`, generic or not)
whose fields are, nested to any depth; a type may reach itself (`type Node {
List<Node> next; }`). A map key is `int` or `str`, and a constant map may not
repeat a key. A collection holds at most 2^20 elements. Not allowed: an enum,
an interface (and so a callback), a channel, and **a type with a destructor,
at any depth — a constant holds no I/O** (§4.1).

```c
type Point { int x; int y; }
const Point ORIGIN = Point(0, 0);
const List<Point> CORNERS = [ORIGIN, Point(1, 1)];
```

**The value is static data.** A collection or user-type constant is laid
out by the compiler in the emitted program as an immortal object (§7.3), so
there is no initialisation order and no cost at run time — reading
`TABLE[i]` or `ORIGIN.x` is an ordinary load. A scalar is folded into every
use.

**It never changes**, by the rule every `const` follows (§4.1): assigning to
it, `TABLE[0] = 1`, `ORIGIN.x = 1` and `TABLE.sort()` are errors, a method
that assigns a field of its frozen receiver traps, and a change the compiler
cannot see — the table passed to a parameter — traps. `clone(TABLE)` is a
copy that can be changed (shallow: a cloned `Array<Array<int>>` holds the
same constant rows).

**Names.** A constant is private to its module unless `pub`, is reached from
another module as `mod.NAME`, and takes a name in the module's one namespace:
no function, type or other constant of the module may share it, and no local
or parameter anywhere in the module may take it (§4.1). There is no rule
about case; the standard library spells constants in `UPPER_SNAKE_CASE`,
which keeps them out of the way of locals.

---

## 5. Statements

### 5.1 Expression statement

```c
f(x);
```

**A discarded `Result` is an error**, not a warning — the language has no
warnings and should not grow the category for one thing. Handle it with
`match`, propagate it with `?`, or bind it to a name. An `Option` is exempt:
ignoring one is often reasonable, and what it reports is absence rather than
something going wrong.

### 5.2 Assignment

```c
x = 1;
p.y = 2;
xs[0] = 3;
```

The left side is a name, a field, or an index. Nothing else is assignable.

### 5.3 `if`

```c
if (cond) { ... } else if (other) { ... } else { ... }
```

The condition must be `bool` — there is no truthiness, so `if (n)` on an
`int` is an error. Braces are **mandatory**.

### 5.4 `while`

```c
while (cond) { ... }
```

### 5.5 `for ... in`

The only `for`, in three shapes: over a collection, over a map, and over a
range.

```c
for (int v in xs)                { ... }      // every element
for (str name, int age in ages)  { ... }      // every entry of a map
for (int i in 0 .. n)            { ... }      // 0, 1, .. n-1
```

**Over a collection.** Iterates an `Array`, a `List` or a `bytes` — whose
elements are `int`s (§3.10). The loop variable is a fresh binding each
iteration and is **borrowed** from the collection; it is not a copy. So a
change through it is a change of the element, and the variable itself cannot be
assigned:

```c
for (Box box in boxes) {
    box.count = 2;              // boxes[i].count is 2
    box = Box(3);               // error: write boxes[i] = Box(3) in a counting loop
}
```

Where the collection is `const` — a parameter, a local, a module constant, a
`const` block, a part of any of them — the elements are too, and the change is
refused. A loop over a piece (§3.9b) changes the objects its source has, as
`piece[i].count = 2` does. Maps follow the same rule, below.

Mutating the collection's length while iterating it is not defined and is not
checked. Do not.

**Over a map.** A loop over a `Map` or an `OrderedMap` has two variables, the
key and the value, each with its type. `_` stands for the one that is not
used:

```c
for (str name, int age in ages) { ... }   // both
for (str name, _ in ages)       { ... }   // only keys
for (_, int age in ages)        { ... }   // only values
```

An `OrderedMap` comes in the order of insertion, a `Map` in no order a program
may depend on. The loop reads the entries where they are: no list is built, no
key is searched for again, and nothing is allocated. This is the one way to
loop over a map; `for (str name in ages)` is an error that says so.

What the body may do to the map it goes over:

| in the body | |
|---|---|
| set a key that is there | allowed; the loop shows the new value if it has yet to reach the entry |
| change a field of a value | allowed, through the variable too (`box.count = 2`), unless the map is `const` |
| remove any entry | allowed; one the loop has yet to reach is skipped |
| set a new key | **traps**, at the `set` that adds it; collect the new entries in a list and add them after the loop |
| `clear()` | a compile error where it is written in the loop, a **trap** where a call leads to it |

A key that was removed in the loop is a new key. The variables keep the key
and the value they were given, whatever happens to the entry. They cannot be
assigned. The loop goes over the map its expression gave at the start, and
holds it: a new map in the variable `ages` changes nothing for the loop. All
of this is true of the map however the body reaches it, through another name
or in a function it calls, and ends when the loop is left, on any way.

**Over a range.** `a .. b` counts from `a` up to but **not including** `b`.
Both bounds are `int` and both are evaluated **once**, left then right,
before the loop — so `for (int i in 0 .. xs.size())` measures the list once,
and pushing to it inside the body does not extend the iteration. A range
where `a >= b` runs the body no times; `0 .. 0` is empty and so is `7 .. 2`.

  - **A range is loop syntax, not a value.** It has no type, cannot be
    stored in a variable, passed to a function or returned. `..` may be
    written in a `for` header and nowhere else, and the diagnostic says so.
    That keeps the feature to one line of grammar: nothing about the type
    system, the collections or `for (T x in xs)` changes, and an iterator
    protocol is not needed to explain it.
  - **Half-open, because indices are.** `0 .. xs.size()` is every index of
    `xs` and needs no `- 1`, two adjacent ranges `0 .. k` and `k .. n` cover
    `0 .. n` exactly once, and the count of `a .. b` is `b - a`. This is
    Python's `range`, Rust's `a..b` and Go's `for i := a; i < b; i++`.
  - **No step, and no counting down.** `for (int i in 0 .. n)` is one shape
    with one meaning; a step is a second rule that every reader then has to
    check for, and a loop that needs one is a `while`. Walking backwards is
    `for (int k in 0 .. n)` with `int i = n - 1 - k;`, or a `while`.
  - **The counter belongs to the loop.** It cannot be assigned, like
    every loop variable, and the loop advances it before the body runs, so
    `continue` cannot skip past it.

That last point is the reason this exists rather than a shorthand for the
`while` it replaces. Written by hand the increment is the body's **last**
statement, so every `continue` has to repeat it:

```c
int i = 0;
while (i < n) {
    if (skip(i)) {
        i = i + 1;              // repeated by hand, or the program hangs
        continue;
    }
    ...
    i = i + 1;
}
```

Forgetting that one line is not a wrong answer, it is a program that does not
terminate, and nothing catches it. All three applications in `apps/` recorded
writing exactly that loop by accident (`apps/tui` §4, `apps/git` §8,
`apps/markdown` §1.2); `apps/markdown`'s inline scanner has eleven
`continue`s, and every one of them has to advance the cursor by hand. A range
`for` cannot express the bug, because there is no increment to lose.

**There is still no three-clause `for`** (§9), and no `+=` (§6.1). Both are
diagnosed by name: `for (int i = 0; ...)` and `n += 1` are the two things
everyone arriving from C, Go, Rust or Python writes in their first hour, and
the compiler says which construct is absent and what to write instead.

### 5.6 `match`

The only way to read an enum's payload:

```c
match (s) {
    case Empty: {
        print(0);
    }
    case Circle(int r): {
        print(3 * r * r);
    }
    case Rect(int w, int h): {
        print(w * h);
    }
}
```

Bindings are **type-first**, like every other binding in the language, and
they bind the payload positionally. A binding is borrowed from the enum,
which stays alive for the whole `match`.

**A case has one position for every value its variant carries, or none.** None
is `case Tag:` — the spelling a payload-less variant already uses — and it
means what it looks like: this arm does not read the payload.

```c
match (e) {
    case Ambiguous(str prefix, int n): { return n; }
    case NotFound:                     { return 0; }
    case Io:                           { return 0; }
    ...
}
```

**A payload that is not read is written `_`**, alone — no type, no name:

```c
match (r) {
    case Ok(int count): { return count; }
    case Err(_):        { return -1; }
}

case Ambiguous(_, int n):  // the second value only
case Rect(_, _):           // both discarded; `case Rect:` says the same
```

A discard is not a binding. It introduces **no name**, so it never meets the
shadowing rule (§4.1), may appear any number of times in one arm, and leaves
nothing to read, assign or move. It takes no type because the variant already
says what the position holds — `case Err(str _)` is an error, not a longer
spelling — and so it also follows a generic enum's instantiation without
being written again. It still stands for one position: `case Ok(_, _)` on a
`Result` is the same arity error as naming two values would be. `_` is
accepted nowhere else (§1.3); in particular `int _ = f();` is refused, so a
call whose result is unwanted is still a statement of its own.

This is **not** a `default`. Every variant still needs its own case, so
adding a variant is still a compile error at every `match` that has to learn
about it, which is the entire point (below, and `docs/errors-decision.md`).
What it removes is the requirement to spell out a type in order to throw its
value away: `apps/git` had twenty bindings literally named `ignored`, each
one a payload type written out only to be discarded, and `apps/tui`'s
`Constraint` has four methods that are 28 such arms between them.

**Exhaustive**: every variant must have a case. **No fallthrough** — one case
runs. **No `default`**, so adding a variant to an enum is a compile error at
every `match` that has to learn about it, which is the entire reason to have
the compiler check this. A `default` can be added later without breaking
anything; taking one away could not.

Duplicate cases, unknown variants, and a case that binds the wrong number of
values are all errors.

### 5.7 `break`, `continue`

Innermost enclosing loop. There are no labels.

### 5.8 `return`

```c
return;         // in a void function
return expr;
```

### 5.9 `spawn`

```c
spawn worker(ch, 1);
```

Calls the named function on a new thread. `spawn` is a statement, not an
expression: there is no handle and no join. The program waits for every
spawned thread before exiting (§8.1).

The argument of a `const` parameter (§4.2) moves like any other. The name of
a `const` block, or a `const` parameter of the calling function, is refused:
the block or the call may end while the new thread still runs.

---

## 6. Expressions

### 6.1 Operators, tightest first

| Level | Operators | Associativity |
|---|---|---|
| 11 | `-x` `!x` `~x` | prefix |
| 10 | `*` `/` `%` | left |
| 9 | `+` `-` | left |
| 8 | `<<` `>>` | left |
| 7 | `&` | left |
| 6 | `^` | left |
| 5 | `\|` | left |
| 4 | `<` `<=` `>` `>=` | left |
| 3 | `==` `!=` | left |
| 2 | `&&` | left |
| 1 | `\|\|` | left |

C's precedence for the operators C and Python agree on, and **Python's for
the bitwise ones**: `|` loosest, then `^`, then `&`, then the shifts, every
one of them tighter than every comparison, and the shifts looser than `+`
and `-`. So `x & 1 == 0` is `(x & 1) == 0` — in C it is `x & (1 == 0)`, a
trap every C programmer has fallen into once — and `1 << n + 1` is
`1 << (n + 1)`, as in both. `&&` and `||` short-circuit.

On the built-in types, `==` works on `int`, `bool`, `str` and `bytes`; `str`
and `bytes` compare **by value**. On a user type an operator is a method call (§6.2).

**Parentheses are the author's, and the formatter keeps them.** `(a && b) ||
(c && d)` is printed back with its parentheses, and so is `(a & B) != 0` and
`d ^ (bb & (c ^ d))` — even though every one of them means the same without.
The formatter still adds the parentheses precedence requires, and a group
written around a group is one group, so `((a))` comes back as `(a)`.

This is the same bargain as a literal's spelling (§1.5): the tokens carry
something the tree does not, and the formatter is the half of "one canonical
layout" that must not throw it away. Redundant parentheses round a mixed
`&&`/`||`, or round the `&` in `(x & M) != 0`, are information — the whole
argument for fixing C's `x & 1 == 0` above is that precedence a reader has to
recall is a hazard, and a formatter that deleted the author's guard would be
reintroducing it. `apps/git`'s SHA-1 rounds are written to be checked line by
line against FIPS 180-4, and the parentheses were the checking.

Arithmetic on a distinct type yields **that same distinct type**, not the
base — `Price + Price` is a `Price`. Mixing two distinct types, or a distinct
type and its base, is an error; convert explicitly (§3.6).

**Integer arithmetic traps on overflow** — `+`, `-`, `*`, `/`, `%` and
unary `-`, on every target. Division and remainder by zero trap too, as does
`INT_MIN / -1`. The operators never wrap. Hashes and PRNGs are defined modulo
2^64 and need wrapping, so it exists — as the methods `wrapping_add`,
`wrapping_sub` and `wrapping_mul` (§6.5a), whose names put every wrap in
plain sight at the place it happens.

The compiler leaves a check out where the program itself shows that it cannot
fire: an index that a comparison keeps below the length, a sum of two small
numbers. It looks at the whole program for that, so what every caller passes
counts. What a program does is the same with and without the check. `m31c
-emit-c FILE --verbose` lists the checks that are left in loops, each with its
line, the reason and what would make it unnecessary:

```text
main.m31:12: the index is checked in a loop: it could be negative; test that it is `>= 0`
```

Overflow trapping is why an overflowing program cannot have a Go twin in the
corpus: Go wraps, so the twin would be confidently wrong. Those cases live in
`corpus/traps/` instead.

#### Bit operators

`&` `|` `^` `<<` `>>` and unary `~` apply to **`int` only**. A `bool` is not
an integer — `&&`, `||` and `!=` are its operators, and the diagnostic says
so. A `float` operand is an error rather than a truncation: a float's bits are
reached through `to_bits()` (§6.5a), which says that a reinterpretation is
what is meant. Both operands must have the same type; a distinct `int` stays
distinct, as under `+`. None of them is overloadable (§6.2).

They are operations on the 64-bit two's-complement pattern, not arithmetic
on the number, so the overflow rule does not reach them:

  - `&`, `|`, `^` and `~` **never trap**. `~x` is `-x - 1` for every `x`,
    including `INT_MIN`, because nothing overflows.
  - `>>` is an **arithmetic** shift: the sign bit is copied in, as in Python,
    so `-7 >> 1` is `-4` (rounded toward negative infinity). A logical shift
    is `(x >> n) & ~(-1 << (64 - n))`.
  - `<<` **discards** the bits shifted out of the top and does not trap.
    It is a bit operation, and a shift that trapped whenever a bit fell off
    could not build a mask or rotate a hash. The cost is that **`x << n` is
    not `x * 2^n`** once bits fall off — `3 << 63` is `INT_MIN` — which is
    what `*` is for, and `*` traps.
  - **A shift count outside `0..63` traps**, negative counts included. In C
    it is undefined behaviour, and x86 masks the count to six bits, so
    `1 << 64` would quietly be `1`. A negative count is not a shift the
    other way.

The emitted C relies on nothing C leaves open: `<<` is done on `uint64_t`
(left-shifting a negative signed value is undefined), the result comes back by
bit pattern, and the sign extension of `>>` is spelled out rather than left
to the implementation.

There is no `&=`, `<<=` or any other augmented assignment, because there is
no `+=`; the bit operators do not get a spelling arithmetic lacks. Writing
one is diagnosed by name — "there is no `+=`" — rather than reported as a
surprising `=`, because §9 exists so that an absence is a decision and a
decision should reach the person who trips over it.

The case for `+=` was reopened and refused once the first four programs were
written, so the reasoning is worth having in one place. It would shorten
about 515 statements across `apps/` and `lib/` and delete none of them, and
the thing those programs actually got wrong — a `continue` that skipped a
hand-written increment, three times, in three separate programs — it does not
touch; the range `for` (§5.5) does, and removes about 120 of those statements
outright. Against that, `x += 1` and `x = x + 1` would both be legal, and
nothing here could choose between them: there are no warnings (§5.1), and
the formatter lays code out rather than rewriting it. Oro ships the complete
set and can afford to, because its linter flags the longhand and points at
the short one; without that arbiter, one operation with two spellings is the
thing this language is arranged not to have.

**Pinned, not closed, 2026-09-28: this is conditional on there being no
arbiter.** If a linter is ever built, it removes the actual objection —
"nothing here could choose between them" stops being true — and `+=`
becomes a question of whether the shortening is worth a linter rule, not
whether two spellings can coexist safely. Revisit then, not before.

**The same reasoning, and the same pin, applies to declaring more than one
variable per statement** — `int a = 1, b = 2;` against two separate
declarations. It is the identical shape: same result, same order, no
capability the comma form has that two lines lack, and nothing to push a
codebase toward one over the other. It is weaker than the case for `+=`,
not equal to it — there is no 515-statement saving to weigh against the
cost, only the cost. Two further reasons specific to this language, found
2026-09-28: the required-`const` gate (`docs/const-decision.md`) wants to
name one binding per diagnostic, and a comma list raises a question with no
good answer — does `const` in front of it bind to every name or can they
differ; and the `const` block already spends the shape `IDENT, IDENT, {`
on a different meaning, so a reader would need to look past the comma to
tell which construct they are in. Also pinned on a linter existing, for the
same reason: an arbiter removes the "nothing chooses between them"
objection, not the readability ones, so it is a smaller reopening than
`+=`'s.

There is no unsigned type. A `uint64` algorithm is written on `int` with the
bit operators and the wrapping methods — equal bits, and the one difference,
the logical right shift, is the mask above.

### 6.2 Operators on user types

An operator applied to a user type is **desugared to a method call**. Define
the method and the operator works; do not and it is a compile error naming
the method it wanted.

| Operator | Method | Signature |
|---|---|---|
| `a + b` | `add` | `T T.add(T other)` |
| `a - b` | `sub` | `T T.sub(T other)` |
| `a * b` | `mul` | `T T.mul(T other)` |
| `a / b` | `div` | `T T.div(T other)` |
| `a % b` | `rem` | `T T.rem(T other)` |
| `a == b`, `a != b` | `eq` | `bool T.eq(T other)` |
| `a < b`, `<=`, `>`, `>=` | `cmp` | `int T.cmp(T other)` |

```c
type V { int x; int y; }
V    V.add(V o) { return V(x + o.x, y + o.y); }
bool V.eq(V o)  { return x == o.x && y == o.y; }
int  V.cmp(V o) { return (x + y) - (o.x + o.y); }
```

`!=` is `eq` negated — you cannot define the two inconsistently. All four
orderings go through a **single `cmp`** returning negative, zero or positive,
rather than four methods, for the same reason: one implementation is a total
order, and four can disagree.

There is no way to define an operator that has no entry above, and no way to
change an operator's meaning on a built-in type. The bit operators are
deliberately absent: they are defined on the bits of an `int`, and a user
type that wants something like them should name it as a method.

`cmp` and `eq` are **reserved method names** (§4.4a): the language uses them
elsewhere too — `sort()` calls `cmp`, and a `Map` keyed on the type calls
`eq` — so neither may be declared with another signature, and both are
checked where they are written. `add`, `sub`, `mul`, `div` and `rem` are
not reserved: an operator call is written in the source, so a wrong one is
refused at the operator that wanted it.

### 6.3 Postfix

`a.field`, `a.method(..)`, `a[i]`, `a?`, and chains of them in any order:
`xs[0].name`, `grid[i][j]`, `m.get(k)?.size()`.

#### `?` — propagate a failure

```c
Result<int, str> quarter(int n) {
    int a = half(n)?;       // or return the Err from here
    int b = half(a)?;
    return Result<int, str>.Ok(b);
}
```

`e?` gives the payload of an `Ok` or a `Some`, and otherwise **returns** the
failure from the enclosing function. It is sugar for a `match` whose failing
arm returns unchanged.

  - It is only allowed in a function that returns an `Option` or a `Result`,
    and the two must be the same kind — `?` on an `Option` needs a function
    returning an `Option`.
  - For a `Result`, the **error types must match exactly**. There is no
    conversion mechanism, and inventing one here would be a large feature
    hiding inside a small one. Relaxing this later cannot change what an
    existing program means.
  - The success types need not match: the failure is rebuilt at the
    enclosing function's own return type.

It hides a return, which is a fair thing to dislike — but it hides *one*
specific return, always in the same place, and the signature still says the
function can fail.

`?` propagates; `r.is_ok()` and `r.is_err()` (like `o.is_some()`) only ask,
and take nothing apart (§3.7a). A caller that needs the value or the reason
uses `?` or `match`; one that needs only to know whether it failed asks.

### 6.4 Construction

```c
Point(1, 2)             // mandatory fields, positional
Point(1, 2, label: "a") // a defaulted field, named
Array<int> a = [0; 4]
List<str> l = []
Map<str, int> m = {}
Chan<int>(8)
Arena()                 // §7.6
```

### 6.5 Methods on `str`

A `str` is valid UTF-8 text (§3.2a). **Sizes and offsets are in bytes**;
**code points are `int`s**, reached through `chars()` and `from_chars`.
`"é".size()` is 2 and `"é".chars()` is `[233]`.

| | |
|---|---|
| `s.size()` | length in **bytes** |
| `s.chars()` | `List<int>`, the Unicode scalar values in order; `s.chars().size()` is the code point count |
| `s.substr(from, to)` | a piece, half-open byte range; **traps** if out of bounds, or if either offset is inside a character |
| `s.contains(sub)` | substring search; an empty needle is found |
| `s.index_of(sub)` | `Option<int>`, a byte offset — always on a character boundary |
| `s.index_of(sub, from: i)` | the same, for the first match starting at or after byte offset `i`; searched in place, so a loop resuming at `hit + sub.size()` stays linear; an empty `sub` is found at `i`; **traps** if `i` is out of range or inside a character, as `substr` does |
| `s.starts_with(p)`, `s.ends_with(p)` | |
| `s.split(sep)` | `List<str>` of pieces; keeps empty fields, **traps** on an empty separator |
| `s.trim()` | a piece, without the ASCII whitespace at both ends |
| `s.to_upper()`, `s.to_lower()` | ASCII only; any other character is left alone |
| `s.repeat(n)` | |
| `s.byte_at(i)` | one byte as an `int`, anywhere, including inside a character; **traps** out of range |
| `s.word_at(i)` | bytes `i .. i+7` as one `int`, byte `i` the lowest; **traps** unless `0 <= i` and `i + 8 <= size` (preview) |
| `s.parse_int()` | `Option<int>` — the whole string, decimal, no surrounding space |
| `s.parse_float()` | `Option<float>` |
| `s.to_str()` | itself |
| `s.to_bytes()` | a `bytes` copy of the same octets; cannot fail (§3.10) |

And static, on the type:

| | |
|---|---|
| `str.from_chars(xs)` | the text whose scalar values are the `List<int>` `xs`, as UTF-8; **traps** on a surrogate, a negative value or one past U+10FFFF |

And on a collection of `str`:

| | |
|---|---|
| `xs.join(sep)` | the inverse of `split` — the parts always rejoin |

A `str` is immutable, so none of these changes `s`.

**`substr`, `split` and `trim` do not copy.** What they give back is a piece:
a small object that refers to the string it was cut from, and to the bytes
there. The same goes for what is built on them, like `text.split_whitespace`.
A piece is a `str` in every way, and since nobody can change either, it cannot
be told from a copy, with two exceptions:

  - **it keeps the whole source in memory**, however short it is. A piece of
    a large text that is stored for long — a map's key, a setting, a cache —
    is better stored as `clone(piece)`, which has bytes of its own;
  - **it cannot cross a thread boundary while the source is in use** (§8.3),
    because the two share a reference count. That traps, and the message says
    to clone it.

A piece of a piece refers to the first source. A piece of a literal refers to
nothing that could be kept or counted.

**Offsets are bytes because that is what a UTF-8 string is**: O(1), and the
unit of every file and socket. Code point offsets would make `substr` O(n)
and a loop over `index_of` quadratic. An offset inside a character traps,
as in Rust, rather than rounding or returning an `Option`: every offset the
language gives out is on a boundary, so one that is not came from
arithmetic on a guess — a bug, like an index out of range. The one honest
computed offset, a byte budget, backs up over continuation bytes first
(`b & 192 == 128`; `corpus/core/793-truncate-on-a-boundary.m31`).

**A code point is an `int`**, as a byte is (§3.10): one integer type. `chars`
is a list rather than a loop form, so `for (int c in s.chars())` needs
nothing new. There is no `char_count()` — the count is `chars().size()`,
one spelling that shows it walks the string — and no `from_char(c)`, which
is `from_chars([c])`. An invalid scalar value traps for the reason storing
256 in a `bytes` does: it has no encoding, and it is the program's own
value. Data from outside is checked before it is built into text, as `json`
refuses an unpaired `\u` surrogate.

`to_upper`, `to_lower` and `trim` stay ASCII until the Unicode tables exist:
full case mapping, grapheme clusters and normalisation are a `unicode`
module's (docs/text-decision.md §8). `chars` and `from_chars` are written in
the language (`lib/__text.m31`); the rest of this table is the runtime.

### 6.5a Methods on numbers

| | |
|---|---|
| `v.to_str()` | on `int`, `float` and `bool` (§6.6) |
| `a.wrapping_add(b)`, `a.wrapping_sub(b)`, `a.wrapping_mul(b)` | `int`: two's-complement, modulo 2^64; never trap |
| `a.unsigned_mul_high(b)` | `int`: the high 64 bits of the 128-bit product of the two bit patterns read as unsigned; never traps (preview). The low 64 are `a.wrapping_mul(b)` |
| `a.rotr32(n)`, `a.rotl32(n)` | `int`: the low 32 bits of `a` rotated right or left by `n`, an `int`; the bits above them are ignored, and the result is in `0 .. 2^32 - 1`. **Traps** if `n` is outside `0 .. 31` |
| `f.to_bits()` | `float` → `int`: the IEEE-754 bit pattern |
| `f.to_fixed(places)` | `float` → `str` with exactly `places` digits after the point, correctly rounded from the exact binary value, ties to even: CPython's `format(f, f'.{places}f')`, so `2.675.to_fixed(2)` is `2.67`. Never an exponent; no point when `places` is 0; `nan`, `inf`, `-inf`; a negative sign survives rounding to zero. **Traps** if `places < 0`. Written in the language (`lib/__floatfmt.m31`); on an `int`, convert first: `float(n).to_fixed(2)` |
| `float.from_bits(n)` | `int` → `float`: the inverse, every pattern accepted |
| `n.count_ones()` | `int`: the number of set bits in the 64-bit pattern; `(-1).count_ones()` is 64 |
| `n.trailing_zeros()`, `n.leading_zeros()` | `int`: zero bits below the lowest set bit, and above the highest; **64 for 0**; never trap |

These are here because the language cannot write them itself — the operators
trap by design, and no arithmetic reaches a float's bits. Everything else a
number might answer is a library's job.

The wrapping methods take an argument of the receiver's type and return that
type, so a distinct `int` stays distinct, the way it does under `+`. They
exist for hashes and PRNGs:

```c
int h = 0xcbf29ce484222325;                 // FNV-1a's offset basis (§1.5)
h = (h ^ s.byte_at(i)).wrapping_mul(0x100000001b3);
```

The bit-counting methods (preview, `docs/simd-decision.md`) read the same
64-bit pattern the bit operators act on, so `INT_MIN.trailing_zeros()` is 63
and `(1 << 62).leading_zeros()` is 1. They are here for the reason the wrapping
methods are: a loop over 64 bits gives the same answer, but at the cost a
`simd8x16` `mask()` (§3.11) exists to avoid. Each is one instruction on the
targets that have one, and 0 is defined instead of undefined as in C.

`to_bits` and `from_bits` are a reinterpretation, not a conversion:
`1.0.to_bits()` is `4607182418800017408` (`0x3FF0000000000000`), `-0.0`
gives `INT_MIN` where `0.0` gives `0` — the one way to tell the two zeros
apart — and a NaN's payload survives the round trip. They exist so float
formatting and parsing can be written in the language.

The spelling follows the rule §6.6 gives for conversions. `to_bits` is a
method, like `to_str`, because the **source** is what varies and a method
dispatches on its receiver. `from_bits` is a **static method on the target**,
like the `int.parse(s)` that section anticipates, because its source is
always an `int` and it is the result type the name has to state — an
`n.to_float_bits()` on `int` would put the float's name on the int. `to_`
and `from_` make them a visible pair, the one Rust uses.

### 6.6 Built-in functions

| | |
|---|---|
| `print(x)` | `int`, `float`, `bool`, `str`, or anything with `to_str`; one argument, newline-terminated. Not `bytes` (§3.10). Text with no newline is `io.put(s)`, and buffered output an `io.Writer` (`lib/io.m31`) |
| `concat(a, b)` | joins two `str` |
| `clone(x)` | a **shallow** copy; not of a type with a destructor (§4.4) |
| `stack(x)` | builds the new object `x` on the stack, until the block ends (§7.7) |
| `int(x)`, `bool(x)`, `str(x)`, `bytes(x)` | convert a distinct value to its base |
| `send(ch, v)`, `recv(ch)`, `close(ch)` | channels (§8) |
| `trap(msg)` | stop the program with a `str` message (§7.4); a statement, never a value |

**`trap(msg)` is for a bug, never for the world.** The language traps on
the mistakes it can see — an index out of range, an overflow — and `trap`
is the same thing for the ones only the program can see: an argument
outside what a function accepts, an invariant that does not hold. A failure
a caller should handle is a `Result` (docs/errors-decision.md); nothing
catches a trap. It never returns, so it ends its block like `return` does:
a function may end in one with no return after it, and a statement after one
is unreachable. For the same reason it has no value and may only be written
as a statement.

There is no `assert(cond, msg)`: it would be a second spelling of
`if (!cond) { trap(msg); }`, and one way to write a thing beats two.

`print` selects its runtime helper from the static argument type. That is not
user-visible function overloading, which does not exist.

A **user type says how it prints by having a `to_str` method** — found by
name, the way `add`, `eq` and `cmp` already are. `str(v)` is the same call,
so the conversion family reads alike whatever it is applied to. Without one,
`print` refuses and names the method it wanted.

There is deliberately no built-in `ToStr` type. None is needed: interfaces
are structural, so a program that wants to pass "anything printable" around
declares

```c
interface ToStr { str to_str(); }
```

itself, and every type with the method satisfies it with no further
ceremony. Through such a value the call goes via the vtable rather than
directly. The same shape gives `to_int`, `to_float` and `to_bool` — all of
them dispatch on the SOURCE, which is what an interface does.

**Parsing is not this.** `"42"` to an int reads text and can fail; the source
is always `str` and it is the *target* that varies, which single dispatch
cannot express. That is a **static method** — `int.parse(s)`, `Price.parse(s)`
— and it waits on what an error's type should be.

`clone` is shallow — the copy holds the same references, each retained once
more. Deep copying would have to decide what copying each field means, which
is a question only the program can answer. (In an arena, what is linked to the
object in a loop comes along, §7.6.) `clone` works on a `str`, a
`bytes`, an `Array`, a `List` and a struct; a channel and an interface value
cannot be cloned.

**`int`, `float` and `bool` answer `to_str`** — so `v.to_str()` means the
same thing whatever `v` is, and `str(v)` is that same call. A number finally
composes into a message. Past `to_str`, only the few methods of §6.5a.

**Parsing returns an `Option`, not a `Result`.** The question a built-in parse
answers is "did it parse", which is Option-shaped; it is lossy on purpose,
since "not a number" and "out of range" are both `None`. A built-in cannot
return a library's own error type — the same constraint that made `Option`
and `Result` built in — and a library that needs the distinction builds one
on `byte_at` and declares its own error. See `docs/stdlib-decision.md`.

### 6.7 Callbacks: a function's name, and a lambda

**A callback's type is an ordinary one-method interface.** There is no
function type (§9). Three things may be written where one is expected, and
the third is what the other two abbreviate:

```c
interface Less { int cmp(Point a, Point b); }
int smallest(List<Point> ps, Less order) { .. }

smallest(ps, by_x);                              // a function's name
smallest(ps, (Point a, Point b) => a.x - b.x);   // a lambda
smallest(ps, ByAxis(true));                      // an object with fields
```

A callback is called the way any interface value is: `order.cmp(a, b)`,
never `order(a, b)`.

**A lambda is `( params ) => expr`.** Its parameter types are written, like
every other binding in the language, and its body is one expression. It has
no type of its own: the method name, the number of parameters, their types
and the return type all come from the interface it is given to, and it is
*checked* against that. Matching is exact — same types in order, `const` on
each parameter the interface has it on (§4.2), same return type, no variance — and the receiver is not a parameter, so a function of
*n* parameters matches a method of *n*.

`?` may not appear in a lambda's body: it returns from the enclosing
function, and a lambda has none a reader can act on.

**Where they may be written.** Anywhere a one-method interface is the
written type: an argument, a local declaration, an assignment, a `return`, a
field of a construction, an element of a collection literal, a channel
payload, a parameter's default. Not where the type is inferred —
information flows from the target to the callback, never back, so a callback
handed to an unconstrained type parameter or to a builtin is refused.

**Capture is inferred, and there is one mode: exactly what `=` means.** A
lambda's captures are the names from the enclosing scope its body mentions.
An `int`, `float` or `bool` is copied; a reference is aliased and retained.
There is no capture list, because there is nothing to choose.

```c
int n = 5;
List<int> xs = [];
Get g = () => n;              // the int is copied
Run r = (int v) => xs.push(v); // the list is the same list
n = 9;
print(g.of());                // 5
```

> **The binding cannot be changed. The object can.**

Inside a method, a bare field name, a bare sibling call and `this` are all
the receiver, reached without writing `this.` (§4.3). A lambda that mentions
any of them captures **the receiver**, once — so a field read inside the
lambda reads the live object, and changing that object is visible through
the lambda, as it is through any other name for it.

The captures are the fields of an unnameable type the compiler synthesises,
which is the whole of the implementation and the reason nothing else has to
be said: a capture is a field store, so **refcounting, destructors, `const`
and its deep copy, the refusal of a resource in a constant, and the
uniqueness check at a thread boundary all apply unchanged.** A lambda that
captures nothing has no fields, so it is one static immortal object: no
allocation, no refcount traffic, and free to cross a thread.

A lambda that captures a live local cannot cross a thread boundary — the
capture is reachable from two places, which is what the uniqueness check
refuses. This is why `spawn` takes a function and its arguments (§8) rather
than a callback.

**A callback stored in a field of an object it captures is a cycle, and a
cycle leaks** (§7.1). The rule is the shape, not a mechanism: there are no
weak references.

---

## 7. Memory

### 7.1 Reference counting

Every reference-typed object carries a count. There is no garbage collector
and no cycle detector: **a cycle leaks**. That is the trade — predictable,
immediate destruction at the cost of a shape the program has to avoid.

When a count reaches zero the type's destructor runs, if it declares one
(§4.4), and then the object's fields are released, each of which may reach
zero in turn. A cycle never reaches zero, so its destructors never run.

Everything the object was the last to hold is freed before the statement that
let go of it is over, and a graph of any length or depth is freed in a small,
fixed amount of stack. **The order of destructors** is this: an owner first,
then everything it held, then everything those held — breadth-first. Within
one object the destructor runs first, then the fields in declaration order.

In an arena (§7.6) the order is another one: when it ends, its destructors
run **from the newest object to the oldest**. Each still finds every object of
the arena, and everything they hold outside it, alive and whole. An object
made later may use one that was made earlier, so it goes first; owner before
owned says nothing where objects may hold each other in a circle. What the
arena held outside is released after its last destructor.

Objects from which no destructor can be reached are freed directly, one after
the other, in an order the language does not name and a program cannot see.
The others go through a queue, which is what keeps the order above: the first
count to reach zero owns the release and the rest are queued.

The queue is the **structural walk's alone**: the fields of the objects being
released, and nothing else. Code a destructor's body runs is not part of the
walk, and what it lets go of is released there and then (§4.4) — a
destructor's body gets a queue of its own, so it behaves exactly as the same
code does at the top level, and the walk outside it still costs one frame.
Two consequences a program can see: a destructor body's own temporaries do
not accumulate while the walk finishes, and a destructor it triggers runs
before the enclosing one returns.

Refcount operations are non-atomic (§8.3).

A leaked cycle is the program's bug, and heap watch is how it is found
(docs/heap-watch-design.md). In a heap watch build -- the program and the
runtime compiled with `-DRT_HEAPWATCH`, `./build.sh --heapwatch` -- objects
are sampled and counted, by allocation site, in a ledger file that
`m31c -heapwatch` reads from a running or a dead process; a site whose
objects outlive their normal lifetime is reported, and with
`M31_HEAPWATCH=full` a unit of work that ends with a cycle left behind -- a
thread, or a block run by `heapwatch.epoch` -- is reported the moment it
ends. Nothing is ever freed by it and nothing about the program's behaviour
changes; a default build has none of it.

### 7.2 Ownership protocol

  - **Arguments are borrowed.** Passing a value you already hold to a
    function costs no refcount traffic. The caller keeps every argument —
    the receiver of a method, and the operands of an operator, included —
    alive until the call returns, even when the callee overwrites the field
    or element it was read from: `f(h.p, h)` is safe when `f` assigns
    `h.p`. A local, a parameter or `this` costs nothing to pass; a value
    read out of a field or an element costs one retain and one release,
    and only when something evaluated after it could run the program's
    own code (docs/ir-v0.md §5.1).
  - **Returns are owned (+1).** The caller receives a reference and is
    responsible for it.
  - A value stored into a field, an element or a map entry is **retained**
    by the container.

The compiler inserts every retain and release. There is no manual
`retain`/`release`, and no way to write one.

### 7.3 Immortal and frozen values

A string literal is allocated once, statically, with a count that never
reaches zero. Retaining and releasing one is a no-op, so a literal in a hot
loop costs nothing. A module constant's collection or user-type instance is
the same (§4.5):
static, immortal, never freed, not counted as a leak, and in read-only
memory.

A **frozen** value is one bound to a `const` (§4.1), or an instance of a
`const type` (§3.3a). It is counted and freed
like any other object — freezing marks it, it does not pin it — but every
operation that would change it traps instead: a field store, an index store,
and every changing method of a collection or a `bytes`, whichever name or
parameter the change arrives through. An immortal value is frozen too.

Freezing is transitive, over everything the value reaches, except what is
immutable anyway (`str`) and what is already frozen. It happens in place
only when that whole graph is reachable from the value alone; otherwise the
binding freezes a deep copy (§4.1). Either way it costs time proportional
to the graph, once, at the binding. A graph containing an object that owns
a resource is neither frozen nor copied: the binding is refused, or traps
(§4.1), so no object frozen for good ever has a destructor. A `const`
block (§4.1a) freezes transitively too, for the block only; an object it
froze is reachable from the block's name until the block ends, so it is
never freed while frozen.

### 7.4 Traps

A trap prints a message to stderr and aborts. It is not catchable: there are
no exceptions. A trap is for a bug; a failure the program should handle is an
error value, `Result` or `Option` (docs/errors-decision.md).

Trapping conditions:

  - integer overflow, on any arithmetic operator including unary minus —
    not on a bit operator, and not in a `wrapping_` method
  - a shift count outside `0 .. 63`
  - division or remainder by zero, and `INT_MIN / -1`
  - an index outside `0 .. len-1`
  - a `substr` offset inside a character (§6.5)
  - `str.from_chars` given a value that is not a Unicode scalar value (§6.5)
  - `pop` on an empty list or an empty `bytes`
  - changing the size of a `FlatList` while a reference to one of its items is
    in use (§3.9a), and a negative length given to its `reserve` or `truncate`
  - changing a piece of a `List` or a `bytes`, and removing from either what a
    piece still refers to (§3.9b)
  - storing a value outside 0..255 into a `bytes` (§3.10)
  - `recv` on a channel that is closed and drained
  - a length or capacity too large to allocate
  - a uniqueness violation at a thread boundary (§8.3)
  - a destructor that leaves `this` referenced from anywhere when it
    returns — a resurrected object (§4.4)
  - changing a frozen or constant value (§7.3)
  - changing — or letting go of the last reference to — a collection while
    the runtime is sorting or probing it, from inside the `cmp`, `hash` or
    `eq` it called (§3.9)
  - binding a `const`, through an interface, to a value that owns a
    resource (§4.1)
  - `trap(msg)`, with the program's own message (§6.6)
  - in a heap watch test build (the runtime compiled with `-DRC_DEBUG` and
    `-DRT_HEAPWATCH`, as the corpus's `-O0` builds are, or any heap watch
    build with `M31_HEAPWATCH_TRAP=1`): a unit of work -- a thread, or a
    `heapwatch.epoch` -- that ends with objects it made still held only by
    one another, a leaked cycle (§7.1)

A trap inside a destructor is a trap like any other. **Releasing** a value is
not on the list above: a destructor may change, or let go of, the collection
it is being released from, because the collection is already in its final
state by the time it runs (§3.9, §4.4).

### 7.5 Types that lead back to themselves

A type **leads back to itself** when its objects can hold, directly or
through others, another object of the same type: a tree's node, a child that
knows its parent, a button whose callback uses the form it sits in. Objects
of such types can form a circle, which counting references never frees
(§7.1), or a chain of any length. A later release refuses a program that
builds one on the heap; a compile does not yet say anything about them.
`m31c -loops <source>` lists them today, and refuses nothing:

```
$ m31c -loops app.m31
Editor, App (2 types)
  loop:
    Editor.front -> Option<FrontEnd> -> FrontEnd = App  (app.m31:18)
    App.editor   -> Editor                              (app.m31:10)
  built on the heap:
    Editor  app.m31:17
    App  app.m31:17

1 loop group: 2 types, built in 2 places
```

A group is a set of types that all lead to each other. Under it stands a
shortest loop through each of its types, unless one already shown passes
through it, and every place that builds one of them. `--links` also prints
every link between the types of the group. A type nobody builds is not
listed, and a variant without a payload is never built. Only what the
program contains is seen: a generic type counts per instantiation, and a
library module counts when it is imported.

What counts as a link, from a type to another:

  - a field, an embedded type included; the payload of an enum's variant; an
    element, key or value of a collection; what a `Chan` carries; the base of
    a distinct type. A `const type` is no exception;
  - an interface leads to every type that the program uses as that interface
    somewhere (`FrontEnd = App`, with the first place that does). A type that
    only has the right methods is not linked;
  - an interface leads to a lambda written for it, and the lambda to every
    variable it captured, `this` included -- but only if some object may hold
    the lambda. One that is only called, or passed on to functions that only
    call it, is no link. When the compiler cannot tell, it counts.

An object built with `a.make(..)` (§7.6) is not on the heap and not listed: a
type of a loop is fine in an arena.

Four ways to deal with a loop:

  - build the objects in an arena, when they are built, used and thrown away
    together;

  - pass the object as a parameter, when it is only needed during a call;
  - keep the objects in a list and refer to them by position;
  - where a type wraps any value of an interface and has that interface
    itself (a stream around a stream), a type parameter in place of the
    interface: `Secure<S>` instead of a field of type `Stream`.

### 7.6 Arenas

An **arena** is for objects that are built, used and thrown away together: a
parsed document, a syntax tree, what one request needs.

```c
type Node { int value; List<Node> next; }

Arena a = Arena();
Node n = a.make(Node(1, []));
Node m = a.make(Node(2, [n]));
n.next.push(m);                 // a circle, and it is freed
```

`a.make(..)` builds in `a` **every object written in its brackets**, at any
depth: constructions, variants, literals of collections, lambdas, `clone`,
and the pieces `slice`, `substr`, `trim` and `split` give back. Two things stay what
and where they are: a variable, and what a function returns. Its argument is
such a new object; `make(x)` of a variable is an error, and
`make(clone(x))` builds a copy. The defaults of a type's fields are part of
its construction; those of a function's parameters are not.

An object in an arena is used like any other. Nothing in an arena is freed on
its own, and nothing in it moves.

**How long it lives.** A reference from outside, to any object in it or to
the `Arena` itself, keeps all of it. With the last one all of it goes at once.
References from one of its objects to another are not counted, so a circle
inside an arena is no leak. Taking an object out of a list in an arena frees no
memory; what the object holds **outside** the arena is released when the field
that holds it is set to something else, and at the latest when the arena ends.

**What its objects may refer to.** Anything inside the arena; and values on
the heap and in other arenas, as long as these do not lead back to it, because
then neither would ever be freed. A store that would bring that about traps:

  - objects whose types lead back to each other (§7.5) are linked only inside
    one arena: `made in another arena: clone it into this one`, or `made on
    the heap`. So a `List<Node>` in a `Node` is made there as well:
    `a.make([])`. A `List<Node>` on the heap may hold nodes of any arena;
  - otherwise it is allowed unless the one that is stored leads to the one it
    is stored in, through whatever heap objects and arenas. This is also
    checked when something is stored in a heap object that an arena holds,
    and when it is sent into a channel that one holds.

An object in an arena cannot hold a channel that can carry the object itself,
because what waits in the channel would keep the arena that keeps the channel.

**The end.** First every destructor runs, newest object first (§7.1), then
everything the arena held outside is released, then the memory is given back.
A destructor may still use every object. `make` in an arena that is ending
traps, and none of its objects can be handed to another thread. An arena that
ends because of this one waits until this one is done, so a chain of any
length takes no stack.

**`clone(n)`** of an object in an arena copies what is linked to it by types
that lead back to each other, as one structure, into a new arena, and shares
the rest; only the text that lives in another arena is copied too, because it
would keep that arena. `a.make(clone(n))` copies into `a`. It traps when something with a
destructor is among the copied. Of an object that is in no loop, and of a
collection, `clone` is the shallow copy of §6.6. A `const` takes a frozen
copy of an object in an arena, in an arena of its own; an `Arena` itself can
be neither cloned nor `const`.

**Text.** A piece of a string that is made in an arena points into the string
it was cut from, which the arena holds until it ends, once for all pieces. A
piece that is cut on the heap from a string in an arena is a copy, and so is
one made in an arena that may not hold the string, because it leads back.

**Threads.** An arena moves (§8.3) as a whole, with the one reference to it.

These rules are strict on purpose, as a first version: what traps today may be
allowed later, and never the other way round. The likely first step is the one
for types that lead back to each other, which traps without a real circle too.

An arena starts with 1 KB and grows by chunks that double up to 256 KB. What
an arena leaves when it ends is used again for the next one, or goes back to
the system like other unused memory (§7.8). A
collection that outgrows its buffer leaves the old one behind until the arena
ends, so a structure that lives long and is edited all the time belongs on the
heap. From 256 KB on, the buffer of a list or a `bytes` has a chunk of its own
and grows with it instead; a map always needs a second table to grow into. `m31c -heapwatch` (docs/heap-watch.md) shows how much of the arenas is
still in use.

### 7.7 `stack`

An object is on the heap unless the program says otherwise, and `stack(..)`
says so: it builds the object in the frame of the function, where it stays
until the enclosing block ends.

```c
type Point { int x; int y; }
type Line { Point a; Point b; }

Point p = stack(Point(1, 2));
Line l = stack(Line(Point(0, 0), Point(3, 4)));    // three objects
Array<int> buf = stack([0; 64]);                   // with all its elements
Point q = stack(clone(p));                         // a copy of `p`
Point m = stack(middle(l));                        // what `middle` returns
```

That is **every object written in its brackets**, at any depth, by the rule of
`a.make(..)` (§7.6): constructions, variants, literals of collections,
lambdas and `clone`. Two things stay what and where they are: a variable, and
what a function returns inside the brackets, as in `stack(Line(middle(l), p))`,
unless it is wrapped itself. The defaults of a type's fields are part of its
construction; those of a function's parameters are not.

An `Array` is in the frame with all its elements, structs too, so its length has to be
known at compile time: a literal's, or a constant expression. A `List`, a map
and a `bytes` have their fixed part there, and what grows on the heap. Text is
never built on the stack.

**`stack(f(x))`**, a call alone in the brackets, builds the object that the
function returns in the frame of the caller. The function is written as always;
the compiler makes a second version of it, only when one is used. This holds
for methods, operators and calls through an interface. What the returned object
refers to stays where the function made it. When an `Option`, a `Result` or
another enum is returned that is no object of its own but a plain value, the
object it carries is built in the frame.

The function has to return something new, on every way: a construction, or what
another such function returns. It is an error if it may return an object that
exists already, if it keeps the object as well, if it may build a second one
after the first (`best = Point(i, i)` in a loop), or if it makes it in an arena.
So is a way that builds an object with a destructor and then returns `None`.
The error names the line in the function. For an interface method that is
asked of every implementation. The length of an array and the size of a text or
of the object behind an interface are not known, so these cannot be built for a
caller, and neither can what a built-in such as `split` returns.

An object built by `stack` is used like any other. It may refer to anything:
objects on the heap, in an arena, and on the stack.

**The end.** When the block ends, in whatever way, its objects on the stack
end among its other locals, the last one first: the destructor runs, then
what the object holds is released in the order of its fields (§4.4). An object
that another one took in the same brackets ends right after that one. An
object that was replaced in a field also lives until the block ends, and only
then does its destructor run.

**Nothing may refer to it after that**, and this is checked when the program
is compiled. Such an object cannot be

  - returned, alone or in something else;
  - stored in an object that was not made by this function, or that is used
    after the block;
  - assigned to a local of an outer block;
  - stored in an object of an arena;
  - sent to another thread;
  - given to a function that may keep it, or of which that is not known. All
    that could be called behind an interface counts;
  - bound by `const` under a second name. `const Point p = stack(Point(1, 2));`
    itself is fine when nothing in it can be changed from elsewhere.

The error names the line that made the object and the line that would keep
it. `clone(..)` gives a copy that may leave, `clone(l.a)` one of an inner
object. For many objects with one end there is the arena.

The check is about what could happen: a list that held the object once counts
as holding it, even if it was taken out again.

Also refused:

  - a length that is not known at compile time, `stack([0; n])`, and text;
  - something that is not new: `stack(p)`. Write `stack(clone(p))`;
  - a channel in the brackets, and an `Arena`: both are made before, and named
    in them. Any object in an arena keeps all of it, so the arena could end
    with a block only if no reference to any of its objects, or to a piece of
    a text in it, could leave the block;
  - `stack` where it may run never or more than once in its block: the right
    side of `&&` and `||`, the argument of `or`, the condition of a `while`
    and a default value; and in a module constant, which never ends;
  - in a program with arenas, a copy of an object whose type can lead back to
    itself: `clone` copies more than the object then.

Every thread, the main one included, has a stack of 64 MiB. That is address
space: a page of it takes memory when it is first used, and gives it back
after the thread has ended. A recursion that is too deep, or an object that
does not fit, stops the program with "stack overflow". The environment
variable `LANG_STACK_SIZE` gives every stack of the program another size, in
bytes. The last 32 KiB of a stack are never the program's, and a function that
calls into the system or a C library needs 64 KiB more to be free, so less
than 128 KiB is of little use. Where the system does not let a program reserve
that much address space (`ulimit -v`, `vm.overcommit_memory=2`), a stack has
1 MiB.

### 7.8 Unused memory goes back to the system

Memory that a program freed stays with it for a while, because most programs
soon ask for as much again, and goes back to the system when it was not used
for about a second. `M31_MEMORY_RETURN_MS` changes the time, in milliseconds:

  - in the environment of `m31c -emit-c`, it is the program's default;
  - in the environment of the program, as a service file or a container sets
    it, it is the time for this run, whatever the program was built with;
  - with neither, or with an empty value, the time is 1000.

`0` gives memory back at once. It costs time each time the program grows
again. Anything but a whole number from 0 to 4294967295 is refused: `m31c`
fails, and a program stops before its first statement, with exit status 1.

The time is a guide. Memory goes back when it was not used for between half
of the time and all of it, and a large amount takes up to half a second more.
About 2 MB for each operating-system thread always stay. docs/allocator.md
has the details and what each time costs.

---

## 8. Concurrency

### 8.1 Threads

`spawn f(..)` runs `f` on a new OS thread. It is **fire-and-forget**: the
spawning scope does not wait, there is no handle, no join, no cancellation
and no thread identity. The program waits for every spawned thread before
exiting, and that is the only synchronisation there is — a channel is how a
spawned thread reports back.

This is a decision rather than an omission. A scope that joins its own
children (Loom's shape) was considered and not taken; adding one later is
additive, where removing one would not be.

These are OS threads today. Green threads are stage 3 of
`docs/concurrency-decision.md`; the surface here does not change when they
arrive.

### 8.2 Channels

```c
Chan<int> ch = Chan<int>(8);
spawn worker(ch, 1);
print(recv(ch));
```

`Chan<T>(cap)` is bounded. `send` blocks when full, `recv` blocks when empty,
`close` wakes every waiter. `recv` on a closed and drained channel traps.

A channel is **aliased, not moved** — it is how threads share. Passing one
to `spawn` or `send` gives the other side a reference of its own, and a
channel is freed when the last reference goes, from whichever thread lets go
of it last. Its count is the one **atomic** count in the language; nothing
else changes. Values still queued in a channel when it is freed are released
with it, oldest first, so their destructors run then. A thread parked in
`send` or `recv` holds a reference for the whole call, so a channel is never
freed under a waiter.

### 8.3 Moves

Refcounts are **non-atomic**, which is only sound while one thread can reach
a value at a time. So `send` and `spawn` **move** a reference: the sender
gives it up, the receiver acquires it, with no retain or release between.
Using a moved local afterwards is a compile error.

Only a value the current block **owns** may be moved: an owned temporary, a
local declared in that block, or a `case` binding (below). Refused:

  - a **parameter**, because it is borrowed and the caller still holds it;
  - a local declared in an **enclosing** block, because a loop body or one
    arm of an `if` would move the same reference twice.

Nothing else may refer to a moved value, or to anything it reaches; that is
checked when it is moved, and **traps**. A piece (§3.9b, §6.5) reaches
its source, so `send(c, line.substr(0, 5))` traps while `line` is in use and
`send(c, clone(line.substr(0, 5)))` does not. A source that is only a
temporary of the same argument is no obstacle: `send(c, next().trim())` is
fine.

The fix for all of these is `clone(x)`, which hands over a copy — *unless* the type
owns a resource (§7.1), which `clone` refuses outright. Then there is no
copy to send and no alias that helps: only the value's owner can hand it on,
so it must be moved where it is made. The diagnostic says so rather than
advising a `clone` that cannot compile.

**A `case V(T x):` binding may be moved.** It reads as borrowed — the `match`
holds the enum for the arm — but it is the arm's own name for that payload
and nothing else names it, so the move **takes the payload out of the enum**:
the slot is cleared, its `+1` goes to the receiver, and the enum's release
skips it. This is what lets a server hand a connection to a worker:

```c
match (ln.accept()) {
    case Ok(net.Conn s): { send(conns, s); }
    case Err(net.Error e): { trap("accept"); }
}
```

Two conditions. The matched expression must be a **temporary**, so the
`match` is the enum's only owner — matching a named local is refused, because
clearing a slot under that name would leave it with a hole — and the run-time
uniqueness check below is applied to the **enum**, whose graph contains the
payload. And the move must be in the arm's **own block**, for the same reason
an enclosing block's local may not be moved. The arm's body is fine however
many times the whole `match` runs: each time round it matches a fresh enum.
See `docs/concurrency-decision.md`.

Retaining instead of moving is not an alternative. Two threads on one
non-atomic counter is the defect; a retain before the handoff only makes the
race start at 2.

Aliasing the compiler cannot see is caught at run time, and the check is
**transitive**. A unique wrapper is not enough:

```c
type Wrap { str s; }
str shared = concat("ab", "cd");
spawn eat(Wrap(shared));      // each Wrap is unique -- the str is not
```

So the whole graph reachable from the moved value must be unreachable from
anywhere else. The check counts the references into each reachable object
from within the graph and requires that to equal its refcount. An object
reached twice *inside* the graph is fine — one thread still owns all of it.
An arena (§7.6) counts as one object: it moves whole, and only when nobody
else refers to anything in it.
Immortal objects are skipped, which is why a literal and a channel cost
nothing here (a channel's header reads as immortal; its real count is the
atomic one, §8.2).

It traps rather than corrupting the heap, and costs time proportional to the
graph, paid once per crossing.

**Module constants are shared, not moved.** Every thread may read one — by
name, or passed to `spawn` or `send` — because it is immortal and immutable:
no thread ever writes its count, which a retain or release leaves alone, or
its contents, which nothing may change. There is nothing to race on.

A **frozen** value is not a constant. It is immutable, but its count is an
ordinary non-atomic count, so it crosses a thread boundary under the rule
above — moved, and unique — exactly like any other value.

Mutable state at module level does not exist; see
`docs/module-state-decision.md` for why, and for what might replace it.

---

## 9. Not in the language

Stated so the absence is a decision and not an oversight:

  - exceptions and unwinding; a fault traps, and a recoverable failure is a
    `Result` (§3.7a)
  - `defer`, `finally`, finalizers — a destructor (§4.4) runs at the exact
    moment an object dies, on every path out of a scope
  - multiple returns — a `Result` or an enum carries what a second return
    value would have
  - a function *type* — no `fn` keyword, no `Fn<..>`. A callback's type is an
    ordinary one-method interface, and a function's name is a value exactly
    where such an interface is expected: `interface Less { int cmp(Point a,
    Point b); }` and then `smallest(ps, by_x)`. Calling one is a method call,
    `order.cmp(a, b)`, never `order(a, b)` (§6.7, docs/closures-decision.md)
  - a block-bodied lambda, and an inferred lambda parameter type. A lambda is
    one expression with its parameter types written (§6.7); anything longer
    is a named function, whose name is a value. Both are additive later
  - a capture list, and capture by reference — there is one capture mode and
    it is what `=` means (§6.7)
  - a bound method value — `p.area` is not a value. A method is reached
    through a receiver; a lambda `(Point p) => p.area()` is the way to write
    one down
  - inheritance, method overriding, abstract types
  - defining an operator outside the fixed set of §6.2, or changing one on a
    built-in type
  - function overloading — one name, one function
  - shadowing — see §4.1
  - **null** — every declaration initialises, and absence is `Option<T>`
  - type aliases — see §3.6
  - unsigned and sized integer types. A `simd8x16` lane (§3.11) is not one:
    it is read and written as an `int` checked against 0..255, the way a
    `bytes` element is
  - `switch`, ternary `?:`, three-clause `for`, labelled break. Counting is
    `for (int i in 0 .. n)` (§5.5); `for (int i = 0; ..)` is diagnosed by
    name rather than reported as a surprising `=`
  - **augmented assignment** — no `+=`, `-=`, `*=`, `/=`, `%=`, and
    therefore none of `&=` `|=` `^=` `<<=` `>>=` either (§6.1, which has the
    reasoning and the numbers). Writing one is diagnosed by name. **Pinned,
    not closed** — the objection is the absence of an arbiter between two
    legal spellings; if a linter is ever built, revisit
  - **more than one variable declared per statement** — `int a = 1, b = 2;`
    is refused for the same reason as `+=`, and the same pin (§6.1)
  - a range as a **value**: `a .. b` is `for` syntax and nothing else, so
    there is no range type, no iterator protocol and no step (§5.5)
  - `_` as a general-purpose discard — it is a `case` payload (§5.6) or one
    side of a loop over a map (§5.5) and nothing else. Every other binding is a name the program chose to write,
    so there is no unused one to hide; variable declarations, parameters,
    loop variables and lambda parameters all keep their names
  - variadic functions
  - constraints on type parameters
  - reflection, runtime type queries, downcasting from an interface
  - wildcard imports, import aliases, and import cycles — see §2.1
  - unsafe, raw pointers, manual allocation
  - a garbage collector, and therefore cycle collection: **a cycle leaks**

---

## 10. Grammar

EBNF. `{ x }` is zero or more, `[ x ]` optional. This is normative: a program
the grammar does not derive is not in the language, whatever the compiler
happens to accept, and a compiler that refuses a derivable program is wrong
unless a later section of this document forbids it on non-grammatical
grounds (types, privacy, shadowing).

```ebnf
program     = { import } { item } ;
import      = "import" IDENT { "." IDENT } ";" ;      (* before any item; §2.1 *)
item        = [ "pub" ] decl_item | stmt ;            (* stmt: entry file only;
                                                         never a `const` decl, §4.5 *)
decl_item   = typedecl | interface | enumdecl | distinct | func | prim
            | constdecl ;
constdecl   = "const" type IDENT "=" expr ";" ;       (* a constant expression, §4.5:
                                                         literals, constants,
                                                         operators, collection
                                                         literals, constructions *)

typedecl    = [ "const" ] "type" IDENT [ tparams ] "{" { field ";" } "}" ;
                                                      (* const: every instance
                                                         frozen, §3.3a *)
interface   = "interface" IDENT [ tparams ] "{" { sig ";" } "}" ;
enumdecl    = "enum" IDENT [ tparams ] "{" { variant ";" } "}" ;
variant     = IDENT [ "(" type { "," type } ")" ] ;
distinct    = "distinct" type IDENT ";" ;
field       = [ "pub" ] ( type IDENT [ "=" expr ] | type ) ;  (* bare type = embedded *)
sig         = [ "const" ] type IDENT "(" [ sigparams ] ")" ;
                                                      (* no defaults, §3.4; const:
                                                         a read-only receiver, §4.2 *)
sigparams   = sigparam { "," sigparam } ;
sigparam    = [ "const" ] type IDENT ;               (* const: §4.2 *)

func        = [ "static" | "const" ] type [ IDENT [ tparams ] "." ] IDENT [ tparams ]
              "(" [ params ] ")" block ;              (* static and const need a receiver;
                                                         receiver tparams: §3.8 *)
prim        = "prim" [ STRING [ "nonblocking" ] ] type IDENT "(" [ params ] ")" ";" ;
                                                      (* stdlib source only, §10.1;
                                                         with STRING ("c"), params
                                                         are nparams (docs/ffi-decision.md) *)
nparams     = nparam { "," nparam } ;
nparam      = "int" IDENT [ "in" INT { "|" INT } ]
            | "range" "int" IDENT
            | ( "in" | "out" | "inout" ) ( "bytes" | "Array" "<" "int" ">" )
              IDENT "[" bound ".." bound "]" ;
bound       = term { "+" term } ;  term = factor { "*" factor } ;
factor      = INT | IDENT | "(" bound ")" ;         (* IDENT: an int parameter *)
tparams     = "<" IDENT { "," IDENT } ">" ;
params      = param { "," param } ;
param       = [ "const" ] type IDENT [ "=" expr ] ; (* const: a read-only
                                                         view, §4.2 *)

type        = "int" | "float" | "bool" | "str" | "bytes" | "void"
            | [ IDENT "." ] IDENT [ "<" type { "," type } ">" ] ;

block       = "{" { stmt } "}" ;
stmt        = decl | assign | eval | if | while | forin | formap | forrange | match
            | constblock
            | "return" [ expr ] ";" | "break" ";" | "continue" ";"
            | "spawn" IDENT args ";" ;
constblock  = "const" IDENT { "," IDENT } block ;    (* §4.1a: freezes the
                                                         region, restores
                                                         after; two tokens of
                                                         lookahead past
                                                         `const` tell it from
                                                         `decl` below *)
match       = "match" "(" expr ")" "{" { case } "}" ;
case        = "case" IDENT [ "(" bind { "," bind } ")" ] ":" block ;
                                                      (* one bind per value
                                                         the variant carries,
                                                         or none *)
bind        = type IDENT | "_" ;                      (* `_`: discard, no type *)

decl        = [ "const" ] type IDENT "=" expr ";" ;   (* always initialised; const
                                                         binds a snapshot, §4.1 *)
assign      = lvalue "=" expr ";" ;
lvalue      = IDENT | expr "." IDENT | expr "[" expr "]" ;
eval        = expr ";" ;
if          = "if" "(" expr ")" block [ "else" ( if | block ) ] ;
while       = "while" "(" expr ")" block ;
forin       = "for" "(" type IDENT "in" expr ")" block ;
formap      = "for" "(" loopvar "," loopvar "in" expr ")" block ;
                                                      (* over a map, §5.5; at
                                                         most one is `_` *)
loopvar     = type IDENT | "_" ;
forrange    = "for" "(" "int" IDENT "in" expr ".." expr ")" block ;
                                                      (* half-open, §5.5;
                                                         `..` appears here
                                                         and nowhere else *)

expr        = unary { binop unary } ;                 (* precedence per 6.1 *)
binop       = "||" | "&&" | "==" | "!=" | "<" | "<=" | ">" | ">="
            | "|" | "^" | "&" | "<<" | ">" ">"        (* ">" ">": adjacent, §1.6 *)
            | "+" | "-" | "*" | "/" | "%" ;
unary       = [ "-" | "!" | "~" ] postfix ;
postfix     = atom { "." IDENT [ args ] | "[" expr "]" | "?" } ;
atom        = INT | FLOAT | STR | CHAR | "true" | "false"
            | IDENT [ args ]
            | type args                               (* construction *)
            | type "." IDENT [ args ]                 (* enum variant, static method,
                                                         float.from_bits, str.from_chars *)
            | "this"                                  (* instance methods only, §4.3 *)
            | seqlit | maplit | lambda
            | "(" expr ")" ;

lambda      = "(" [ sigparams ] ")" "=>" expr ;       (* §6.7; types written, one
                                                         expression, no defaults *)

seqlit      = "[" [ expr { "," expr } ] "]"           (* List, Array or bytes, §3.9 *)
            | "[" expr ";" expr "]" ;                 (* value; count *)
maplit      = "{" [ expr ":" expr { "," expr ":" expr } ] "}" ;

args        = "(" [ arg { "," arg } ] ")" ;
arg         = expr | IDENT ":" expr ;                 (* positional before named *)
```

Lexical: `INT` is decimal digits with no leading zero, or `0x`, `0o` or `0b`
(lowercase) and digits of that base, hex ones in either case; `_` may
follow any digit. A decimal fits in `int`, a prefixed one in 64 bits
(§1.5). `FLOAT` has a dot with digits on **both**
sides — `1.0`, never `1.` or `.5` — and an exponent only after that form
(`1.0e9`), so whether a literal is a float is decided by one character.
`STR` is `"`, then any bytes but `"`, `\` and a newline, or an escape —
`\\` `\"` `\n` `\t` `\r` `\0` `\x` two hex digits up to `7F`, `\u{` one to six hex
digits `}` naming a scalar value — then `"` (§1.5). `CHAR` is `'`, then
**exactly one** character other than `'`, `\` and a newline, or the same
escapes with `\'` in place of `\"`, then `'`; its value is that character's
code point, and its type is `int`, so it is an `INT` to every later rule.
`IDENT` is a letter or
`_` followed by letters, digits or `_`, and **may not begin with `__`**,
which is reserved (§10.1).

**No trailing commas**, anywhere a list is closed by a bracket. The compiler
currently accepts `[1, 2,]` and `{"a": 1,}`; that is a bug, and it is
refused rather than extended to arguments and parameters because allowing
trailing commas later is additive and forbidding them later is not.

### 10.1 The standard library's seam

`prim` and `__`-prefixed names are available only to modules the compiler
ships in `lib/`. To any other program they do not exist: `prim` is refused
and a `__` name is a reserved-name error. See `docs/stdlib-seam.md`. That
includes `prim "c"`, the library's checked call of an assembly or C-ABI
function through spans of a `bytes` or `Array<int>` (`docs/ffi-decision.md`).

### 10.2 `json.Doc` (preview)

`import encoding.json;` gives two ways to read a document. `json.parse(text)`
builds the whole `json.Value` tree. `json.parse_doc(text)` checks the text and
indexes it, and builds a string, a list or a map only when it is asked for
one, which is cheaper for a reader that wants part of a document.

The members of an object are an `OrderedMap<str, json.Value>` (§3.9): they
keep the order of the document, or the order in which a program set them, and
`json.stringify` writes them in it. A repeated key keeps its first place and
its last value.

What `json.parse` gives back is one arena (§7.6): every value, list and map of
the document, with strings that are pieces of the text. It is freed at once,
with the last reference to anything in it, so a program that keeps one string
of a document keeps the document and its text. `clone(value)`, or `clone(text)`
of the string, is a copy of its own. A program builds a value in an arena
too, and a function that builds one takes the arena as a parameter:

```c
Arena arena = Arena();
json.Value user = arena.make(json.Value.Object({"name": json.Value.Str("Ada")}));
user.members().set("age", arena.make(json.Value.Int(36)));
```

Only what was made in the same arena can be added to a value. To change a
document that `parse` gave, copy it first: `arena.make(clone(document))`.

```c
match (json.parse_doc("{\"user\": {\"name\": \"ann\", \"tags\": [1, 2]}}")) {
    case Ok(json.Doc doc): {
        match (doc.root().get("user")) {
            case Some(json.Cursor user): {
                print(user.keys().join(","));      // name,tags
            }
            case None: {
            }
        }
    }
    case Err(json.Error error): {
        print(error.to_str());
    }
}
```

`parse_doc` returns `Result<json.Doc, json.Error>` and fails on exactly the
texts `parse` fails on: everything is checked when the document is opened, so
no accessor can fail later. `doc.root()` is a `json.Cursor` on the top value.
Neither type can be constructed or changed by a program.

| on a `json.Cursor` `c` | |
|---|---|
| `c.kind()` | a `json.Kind`: `Null`, `Bool`, `Int`, `Float`, `Str`, `Array`, `Object` |
| `c.get(key)` | `Option<json.Cursor>`: the member of an object; `None` for a missing key or a non-object. A repeated key gives its last value. The keys are searched one by one |
| `c.at(index)` | `Option<json.Cursor>`: the item of an array, or the value of the object member `keys()[index]`; `None` out of range. The same cost for every index |
| `c.size()` | items or distinct members; 0 for any other value |
| `c.keys()` | `List<str>`: an object's keys, each once, in the order they first appear; empty for any other value |
| `c.text()`, `c.integer()`, `c.number()`, `c.boolean()` | as the `Value` getters: `None` for any other kind, and `number` widens an `Int` |
| `c.is_null()` | whether this is `null` |
| `c.to_value()` | the `json.Value` that `parse` would have built here |

A cursor is a small object, and one is made for every step into the document.
Built in the frame with `stack` (§7.7) they cost no allocation at all, nor does
a number, a bool or a `get`. Only `text()` and `keys()` make something: a string
that is a piece of the text, and a list of such.

```c
int sum(json.Cursor node) {
    int total = node.integer().or(0);
    for (int index in 0 .. node.size()) {
        match (stack(node.at(index))) {
            case Some(json.Cursor child): {
                total = total + sum(child);        // `child` is in this frame
            }
            case None: {
            }
        }
    }
    return total;
}

print(sum(stack(doc.root())));
```

To walk every member of an object, take `keys()` once and then `at(index)`;
calling `get` for each key is quadratic in the size of the object.
