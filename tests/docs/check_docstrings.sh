#!/usr/bin/env bash
# Every public item of a stdlib module has a docstring and is named in the
# module's header.
#
#   tests/docs/check_docstrings.sh                      # io, math, text, text/*
#   tests/docs/check_docstrings.sh lib/text.m31 ...     # just these files
#
# Two checks per file:
#
#   docstring  `m31c -doc` is the parser: each `## <kind> \`name\`` section it
#              prints is one pub item, and a section with nothing between its
#              signature block and the next section has no `///` or `/** */`.
#              The `- field ...` / `- variant ...` / `- method ...` list -doc
#              prints after a type's, enum's or interface's docstring,
#              continuation lines included, is not that docstring and does
#              not count. Fields, variants and interface methods are not
#              items: the owner's docstring may cover them.
#   header     the leading comments of the file, up to the first docstring or
#              line of code (the `/* ... API */` block and the blocks after
#              it), must name the item as a word. A method `T.m` is named by
#              `m`; `to_str`, which every error type has and `print` calls, is
#              named by its type.
#
# Prints `ok   <file>: N items` per file, or one `FAIL <file>: ...` line per
# missing item, and exits 1 if any file failed (2 on a usage error). Needs
# ./target/debug/m31c as built, and nothing else -- no python3 -- so it never
# skips. Writes nothing.
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./config.sh

die() { echo "check_docstrings.sh: $*" >&2; exit 2; }
compiler=./target/debug/$LANG_BIN
[ -x "$compiler" ] || die "$compiler is not built (cargo build first)"

if [ $# -eq 0 ]; then
    set -- lib/io.m31 lib/math.m31 lib/text.m31 lib/text/*.m31
fi

failed=0
for f in "$@"; do
    [ -f "$f" ] || die "no such file: $f"
    doc=$("$compiler" -doc "$f" 2>&1) || { echo "FAIL $f: m31c -doc exited non-zero"; echo "$doc" | head -5; failed=1; continue; }

    # The header: leading comment lines before the first docstring or code.
    header=$(awk '
        /^[ \t]*\/\/\// || /^[ \t]*\/\*\*/ { exit }
        /^[ \t]*$/ || /^[ \t]*\/\// || /^[ \t]*\/\*/ || /^[ \t]*\*/ { print; next }
        { exit }' "$f")

    # One line per item: "<kind> <name> <documented 0|1>".
    items=$(printf '%s\n' "$doc" | awk '
        function close_item() { if (name != "") print kind, name, documented; name = "" }
        /^## / {
            close_item()
            kind = $2; name = $3; gsub(/`/, "", name)
            documented = 0; after_sig = 0; in_sig = 0; in_list = 0; next
        }
        /^# / { close_item(); next }
        name != "" && /^```/ { if (in_sig) { in_sig = 0; after_sig = 1 } else in_sig = 1; next }
        name != "" && after_sig && /^- (field|variant|method) / { in_list = 1; next }
        name != "" && after_sig && !in_list && !/^[ \t]*$/ { documented = 1 }
        END { close_item() }')

    count=0
    file_failed=0
    while read -r kind name documented; do
        [ -n "$kind" ] || continue
        count=$((count + 1))
        if [ "$documented" != 1 ]; then
            echo "FAIL $f: $kind \`$name\` has no docstring"
            file_failed=1
        fi
        word=$name
        if [ "$kind" = method ]; then
            word=${name#*.}
            [ "$word" = to_str ] && word=${name%%.*}
        fi
        if ! printf '%s\n' "$header" | grep -qE "(^|[^A-Za-z0-9_])${word}([^A-Za-z0-9_]|\$)"; then
            echo "FAIL $f: $kind \`$name\` is not named in the module header"
            file_failed=1
        fi
    done <<<"$items"
    if [ $file_failed -eq 0 ]; then
        echo "ok   $f: $count items"
    else
        failed=1
    fi
done
exit $failed
