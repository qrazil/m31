#!/usr/bin/env bash
# ns per entry of SortedMap, Map and std::map for 1000 and a million entries.
#
#   bash tests/sortedmap/speed.sh
#
# `set`, `get`, `remove` and the walk are per entry; `range` is the time for
# 100 entries of it, found by key, divided by 100. Run from the repository
# root, with the compiler built.
set -euo pipefail
cd "$(dirname "$0")/../.."
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
./build.sh tests/sortedmap/speed.m31 -o "$WORK/speed" >/dev/null
c++ -O2 -std=c++17 -o "$WORK/std" tests/sortedmap/speed.cpp
"$WORK/speed"
"$WORK/std"
