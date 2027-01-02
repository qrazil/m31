# Tools of @@NAME@@

`./dev help` lists the verbs. They need `M31_ROOT` (a checkout of qrazil/m31, or
an extracted release) and `LANGC` (the `m31c` binary, default `./m31c`).

| Verb | What it is for |
|---|---|
| `./dev build` | See at once whether the library compiles. It compiles the tests and what they import, and makes no file. |
| `./dev test` | Run every check before a commit, through `tests/test.sh`. CI runs the same script. |
| `./dev fmt` | Format the source. `--check` changes nothing and names the files that are not formatted. |
| `./dev lint` | Check names and style, and see the hints about long files and names that say nothing. |

To add a tool, put its script in `scripts/`, and add a verb in `dev`, a line in its `help` and a row here.
