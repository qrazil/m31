#!/bin/sh
# The jobs of this project: `./dev help`. TOOLS.md says what each one is for.
#
#   M31_ROOT   a checkout of github.com/qrazil/m31, or an extracted release
#   LANGC      the m31c compiler binary (default ./m31c)
set -eu
cd "$(dirname "$0")"

LANGC=${LANGC:-./m31c}
export LANGC

verb=${1:-help}
[ $# -eq 0 ] || shift

case "$verb" in
help | -h | --help)
    cat <<'HELP'
usage: M31_ROOT=/path/to/m31 LANGC=/path/to/m31c ./dev <verb> [args...]

  help            this list
  build           compile the tests and what they import; makes no file
  test            every check: format, lint, unit tests
  fmt [--check]   format the source, or only say what is not formatted
  lint [ARGS]     check names and style
HELP
    ;;
build)
    for file in tests/t_*.m31; do
        "$LANGC" -emit-c "$file" --out /dev/null
    done
    ;;
test) exec bash tests/test.sh "$@" ;;
fmt) exec "$LANGC" -fmt "$@" --recursive . ;;
lint) exec "$LANGC" -lint . "$@" ;;
*)
    echo "./dev: no verb '$verb'; ./dev help lists them" >&2
    exit 2
    ;;
esac
