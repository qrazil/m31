#!/usr/bin/env bash
# `compress.zlib` and `hash.crc32` against real zip archives (EPUB, CBZ):
# every stored and deflated entry of a sample of them, read by
# tests/compress/t_zipentries.m31 at the offsets Python's zipfile reports,
# must have the size, the CRC-32 and the SHA-256 zipfile gives it.
#
#   bash tests/compress/test_library_zip.sh [ROOT] [COUNT]
#
# ROOT (default /run/media/media/books) is searched for *.epub and *.cbz; a
# seeded sample of COUNT (default 10) is taken, half of each kind where
# there are enough. The archives are only read. Not a gate: it needs a
# library, which CI has not got.
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

ROOT=${1:-/run/media/media/books}
COUNT=${2:-10}
LANGC=${LANGC:-./target/debug/m31c}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$LANGC" -fmt --check tests/compress/t_zipentries.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/compress/t_zipentries.m31 --out "$WORK/t.c" || exit 1
cc -O2 -I runtime -pthread -o "$WORK/t" "$WORK/t.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1

python3 -I - "$ROOT" "$COUNT" >"$WORK/archives" <<'PY'
import os, random, sys, zipfile
root, count = sys.argv[1], int(sys.argv[2])
found = {".epub": [], ".cbz": []}
for d, _, files in os.walk(root):
    for f in files:
        ext = os.path.splitext(f)[1].lower()
        if ext in found:
            path = os.path.join(d, f)
            # A .cbz that is really a RAR (it happens) is not a zip test.
            if zipfile.is_zipfile(path):
                found[ext].append(path)
rng = random.Random(31)
pick = []
for ext in (".epub", ".cbz"):
    xs = sorted(found[ext])
    pick += rng.sample(xs, min(len(xs), count // 2))
for p in pick:
    print(p)
PY
mapfile -t archives <"$WORK/archives"
[ "${#archives[@]}" -gt 0 ] || { echo "FAILED: no EPUB or CBZ under $ROOT"; exit 1; }
python3 -I tests/compress/zip_manifest.py "${archives[@]}" >"$WORK/manifest" || exit 1
entries=$(wc -l <"$WORK/manifest")
deflate=$(awk -F'\t' '$4 == 8' "$WORK/manifest" | wc -l)
echo "archives: ${#archives[@]}, entries: $entries ($deflate deflate)"
"$WORK/t" "$WORK/manifest" 2>"$WORK/err"
rc=$?
cat "$WORK/err"
exit $rc
