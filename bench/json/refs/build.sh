#!/usr/bin/env bash
# Fetch (pinned) and build the reference JSON drivers outside the m31 tree.
#
#   bench/json/refs/build.sh REFS_DIR
#
# REFS_DIR gets src/{simdjson,yyjson,rapidjson} (shallow clones at the pins
# below, fetched only when missing, checked against the pin always),
# rust/{Cargo.toml,Cargo.lock,target} and bin/{simdjson,yyjson,rapidjson,
# rustjson}, plus versions.txt. Nothing is written into the m31 tree: the
# Rust package is made from rust/Cargo.toml.in in REFS_DIR, so cargo never
# finds a second package here. Run it under the host's heavy-job wrapper.
#
# Every reference is built for this CPU (-O3 -march=native, Rust
# target-cpu=native), the most favourable setting for them.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
refs=${1:?usage: build.sh REFS_DIR}
mkdir -p "$refs/src" "$refs/bin" "$refs/rust"
refs=$(cd "$refs" && pwd)

# name url ref commit
PINS="simdjson https://github.com/simdjson/simdjson.git v5.4.1 e1aec421bdbb6c0c177ba2c7c8ebb353faa11f5b
yyjson https://github.com/ibireme/yyjson.git 0.13.0 6447536015f3d600f3d65323b10976103b337ca7
rapidjson https://github.com/Tencent/rapidjson.git master 297637bc0a0f00dc504dbc1a47ebdaa577f8ae19"

: > "$refs/versions.txt"
while read -r name url ref commit; do
    dir=$refs/src/$name
    if [ ! -d "$dir/.git" ]; then
        git clone -q --depth 1 --branch "$ref" "$url" "$dir"
    fi
    got=$(git -C "$dir" rev-parse HEAD)
    if [ "$got" != "$commit" ]; then
        echo "$name: checkout is $got, pinned $commit" >&2
        exit 1
    fi
    echo "$name $ref $commit" >> "$refs/versions.txt"
done <<< "$PINS"

CXX=${CXX:-g++}
CC=${CC:-gcc}
FLAGS="-O3 -march=native -DNDEBUG"
$CXX $FLAGS -std=c++17 -I "$here" -I "$refs/src/simdjson/singleheader" \
    -o "$refs/bin/simdjson" "$here/simdjson.cpp" "$refs/src/simdjson/singleheader/simdjson.cpp"
$CC $FLAGS -std=c11 -D_POSIX_C_SOURCE=200809L -I "$here" -I "$refs/src/yyjson/src" \
    -o "$refs/bin/yyjson" "$here/yyjson.c" "$refs/src/yyjson/src/yyjson.c"
$CXX $FLAGS -std=c++17 -I "$here" -I "$refs/src/rapidjson/include" \
    -o "$refs/bin/rapidjson" "$here/rapidjson.cpp"

sed "s|@SRC@|$here/rust/src|" "$here/rust/Cargo.toml.in" > "$refs/rust/Cargo.toml"
CARGO_TARGET_DIR=$refs/rust/target RUSTFLAGS="-C target-cpu=native" \
    cargo build -q --release --manifest-path "$refs/rust/Cargo.toml"
cp "$refs/rust/target/release/rustjson" "$refs/bin/rustjson"
for crate in serde_json sonic-rs; do
    v=$(awk -v n="$crate" '$1=="name" && $3=="\""n"\"" {getline; print $3}' "$refs/rust/Cargo.lock" | tr -d '"')
    echo "$crate crates.io $v" >> "$refs/versions.txt"
done
echo "cc $($CC --version | head -1); cxx $($CXX --version | head -1); $(rustc --version)" >> "$refs/versions.txt"
cat "$refs/versions.txt"
