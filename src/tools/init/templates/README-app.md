# @@NAME@@

What it is, in a sentence. Written in [m31](https://github.com/qrazil/m31).

```
@@NAME@@            prints "hello, world"
@@NAME@@ you        prints "hello, you"
@@NAME@@ --help     the usage, generated; --version; --completions bash|zsh|fish
```

The command line is [m31's `lib/args`](https://github.com/qrazil/m31/blob/master/docs/cli-conventions.md)
(Oro's grammar: `-word` is a command, `--word` an option, `--help` is the only help; a mistyped option names
the closest one, exit 2 on a usage error).

## Build

You need `m31c` and the m31 runtime (a checkout of qrazil/m31, or an extracted
release; the release tarball has both).

```
M31_ROOT=/path/to/m31 LANGC=/path/to/m31c ./dev build      # -> ./@@NAME@@
```

## Test

```
M31_ROOT=/path/to/m31 LANGC=/path/to/m31c ./dev test
```

Checks formatting (`m31c -fmt --check --recursive .`), the naming lint (`m31c -lint .`),
the unit tests in `tests/t_*.m31` and the built program. CI runs the same script,
`tests/test.sh`, on Linux x86-64, Linux aarch64 and macOS arm64. `./dev help`
lists the other jobs.

## Where to look

| To | Look in |
|---|---|
| change what the program does | `core/@@PREFIX@@_core.m31` |
| change the command line: options, help | `@@IDENT@@.m31` |
| add a module | `core/`, or a new folder for a new topic; named `@@PREFIX@@_name.m31` |
| add a test | `tests/`, named `t_name.m31`; `tests/t_core.m31` is one |
| change what the checks do | `tests/test.sh` |
| change how the program is built | `scripts/build.sh` |
| add a tool, or find one | `dev` and `TOOLS.md` |
| add a dependency, change the version | `deps`; the program prints the version in `@@IDENT@@.m31` |
| write down a decision | `docs/design.md` |
| write down a rename that breaks callers | `RENAMES.md` |
| move CI to another m31 release | `M31_REF` in `.github/workflows/test.yml` and `.github/workflows/release.yml` |

## Layout

```
@@IDENT@@.m31          entry point
core/                  modules, named @@PREFIX@@_name
tests/                 test.sh runs everything; t_*.m31 are the unit tests
scripts/build.sh       compile and link the binary
docs/                  design notes
dev, TOOLS.md          the jobs, and what each is for
deps                   project file: name, version, dependencies
RENAMES.md             renames and moves that break callers, by release
.github/workflows/     test.yml on every push, release.yml on a v* tag
```

Module names are global to a program, so every module here is prefixed
`@@PREFIX@@_`. Folders are for finding files; `import core.@@PREFIX@@_core;`
works from any file in the project.

## Release

Add an entry to `RENAMES.md`, bump `version` in `deps`, then:

```
git tag v@@VERSION@@ && git push origin v@@VERSION@@
```

The release workflow tests on all three platforms, builds the binaries and
attaches them to a GitHub Release. A layout change that breaks callers is a
minor-version bump before 1.0.
