#!/bin/sh
# The jobs of this project: `./dev help`. TOOLS.md says what each one is for.
#
#   M31_ROOT   a checkout of github.com/qrazil/m31, or an extracted release
#   LANGC      the m31c compiler binary (default ./m31c)
set -eu
here=$(pwd)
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
  build [-o OUT]  the program, as ./@@NAME@@ or OUT
  test            every check: format, lint, unit tests, the program
  fmt [--check]   format the source, or only say what is not formatted
  lint [ARGS]     check names and style
  run [ARGS]      build the program and run it with ARGS
HELP
    ;;
build) exec bash scripts/build.sh "$@" ;;
test) exec bash tests/test.sh "$@" ;;
fmt) exec "$LANGC" -fmt "$@" --recursive . ;;
lint) exec "$LANGC" -lint . "$@" ;;
run)
    bash scripts/build.sh >&2
    program=$(pwd)/@@NAME@@
    cd "$here"
    exec "$program" "$@"
    ;;
*)
    echo "./dev: no verb '$verb'; ./dev help lists them" >&2
    exit 2
    ;;
esac
