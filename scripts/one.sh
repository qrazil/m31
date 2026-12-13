#!/usr/bin/env bash
# Run ONE corpus case with exactly scripts/run.sh's semantics.
#
#   TMPDIR=$PWD/tmp/<label> scripts/one.sh corpus/modules/<case>[/]
#   TMPDIR=$PWD/tmp/<label> scripts/one.sh corpus/core/<file>.m31
#                                          corpus/traps|errors|twin/<file>.m31
#
# A directory is a modules case (main.m31 plus main.out or main.err, and
# main.in/.args/... beside it); it may live anywhere, e.g. a scratch copy
# under tmp/. A file is a case of the category its parent directory names,
# and every sidecar with the same stem (.out .trap .err .in .args .status
# .setup .heapwatch .skip-platform .needs-kernels .twin.go) comes with it.
#
# No compile or diff logic is copied here: the case is staged into a
# scratch tree under $TMPDIR whose only corpus entry is that case, with
# every other top-level repo entry symlinked in, and run.sh itself runs
# there. So gcc/clang at -O0/-O2, -ffp-contract=off, heap watch, the
# refcount-zero check, .in/.args/.status handling and the trap and
# diagnostic checks are run.sh's own, and stay in step with it.
#
# Refuses an unset TMPDIR or one under /tmp (tmpfs on the dev host; run.sh
# calls mktemp). Exits 0 only when the case passed (or run.sh skipped it
# for the platform, which it reports).
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
. "$repo/config.sh"

die() { echo "one.sh: $*" >&2; exit 2; }

[ $# -eq 1 ] || die "usage: TMPDIR=<repo>/tmp/<label> scripts/one.sh <case dir | case file>"
case "${TMPDIR:-}" in
  "") die "TMPDIR is unset; set TMPDIR=<repo>/tmp/<label> (never /tmp)" ;;
  /tmp|/tmp/*|/var/tmp|/var/tmp/*|/dev/shm|/dev/shm/*)
      die "TMPDIR=$TMPDIR is under /tmp; use <repo>/tmp/<label> instead" ;;
esac
mkdir -p "$TMPDIR"

arg=${1%/}
[ -e "$arg" ] || die "no such case: $arg"

stage=$(mktemp -d "$TMPDIR/one.XXXXXX")
trap 'rm -rf "$stage"' EXIT

# Everything but the corpus, the scripts and throwaway dirs, by symlink.
for entry in "$repo"/* "$repo"/.[!.]*; do
  [ -e "$entry" ] || continue
  case "$(basename "$entry")" in corpus|scripts|tmp|.git) continue ;; esac
  ln -s "$entry" "$stage/$(basename "$entry")"
done
mkdir -p "$stage/scripts"
ln -s "$repo/scripts/run.sh" "$stage/scripts/run.sh"

if [ -d "$arg" ]; then
  [ -e "$arg/main.$LANG_EXT" ] || die "$arg has no main.$LANG_EXT"
  mkdir -p "$stage/corpus/modules"
  cp -R "$arg" "$stage/corpus/modules/$(basename "$arg")"
else
  case "$arg" in *."$LANG_EXT") ;; *) die "$arg is not a .$LANG_EXT file" ;; esac
  cat=$(basename "$(dirname "$arg")")
  case "$cat" in core|traps|errors|twin) ;; *) die "$arg: parent dir must be core, traps, errors or twin" ;; esac
  stem=${arg%."$LANG_EXT"}
  mkdir -p "$stage/corpus/$cat"
  for f in "$stem".*; do
    cp "$f" "$stage/corpus/$cat/"
  done
fi

log="$stage/run.log"
set +e
LANGC="$repo/target/debug/$LANG_BIN" bash "$stage/scripts/run.sh" 2>&1 | tee "$log"
rc=${PIPESTATUS[0]}
set -e
[ $rc -eq 0 ] || exit 1
# Guard against a staging slip that ran nothing: exactly one case counted.
grep -qE '^── (1 passed, 0 failed|0 passed, 0 failed, 1 skipped)' "$log" \
  || die "run.sh did not count exactly one case"
