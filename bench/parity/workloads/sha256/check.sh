#!/usr/bin/env bash
# sha256's extra check: line 1 of the twin's output is the digest of its
# input, and sha256sum of the same bytes must agree.
#   check.sh <c-binary> <repo-root>
set -euo pipefail
bin=$1 root=$2
mkdir -p "$root/tmp/m1a"
first=$("$bin" "$root/tmp/m1a/input.bin" | head -1)
want=$(sha256sum "$root/tmp/m1a/input.bin" | cut -d' ' -f1)
echo "twin:      $first"
echo "sha256sum: $want"
[ "$first" = "$want" ]
