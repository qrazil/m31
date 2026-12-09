#!/usr/bin/env bash
# `image.png` against an independent reader: Python decodes every PNG that
# tests/image/t_png.m31 writes -- gray, gray+alpha, RGB, RGBA; 1x1, odd
# widths, a 300x200 photo-like gradient and noise -- checking the signature,
# every chunk's CRC-32, IHDR, and that unfiltering the zlib stream (all five
# filter types) gives the pixels back exactly. With Pillow installed, Pillow
# must also open each file and agree.
#
#   bash tests/image/test_png.sh
#
# Run from the repository root, with the compiler built (`cargo build`).
set -uo pipefail
cd "$(dirname "$0")/../.."
. ./runtime/arch.sh

LANGC=${LANGC:-./target/debug/m31c}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

"$LANGC" -fmt --check tests/image/t_png.m31 || { echo "FAILED: fmt"; exit 1; }
"$LANGC" -emit-c tests/image/t_png.m31 --out "$WORK/t.c" || exit 1
cc -O2 -I runtime -pthread -o "$WORK/t" "$WORK/t.c" \
    runtime/rt.c runtime/scheduler.c "$RT_REACTOR_C" "$RT_CTX_ASM" || exit 1

python3 -I - "$WORK" <<'PY' || exit 1
import os, random, sys
d = sys.argv[1]
rng = random.Random(3)
def gradient(w, h, c):
    return bytes(((x * 255 // max(1, w - 1)) + (y * 3) + k * 40) % 256 for y in range(h) for x in range(w) for k in range(c))
cases = {
    "1x1x3-dot": bytes([10, 200, 30]),
    "7x5x1-gray": gradient(7, 5, 1),
    "9x4x2-grayalpha": gradient(9, 4, 2),
    "300x200x3-gradient": gradient(300, 200, 3),
    "33x17x4-rgba": gradient(33, 17, 4),
    "64x64x3-noise": bytes(rng.randrange(256) for _ in range(64 * 64 * 3)),
}
for name, data in cases.items():
    open(os.path.join(d, name + ".raw"), "wb").write(data)
PY
"$WORK/t" "$WORK" >"$WORK/out" 2>&1
if grep -q FAIL "$WORK/out" || [ "$(grep -c ' written ' "$WORK/out")" != 6 ]; then
    echo "FAILED: t_png"
    cat "$WORK/out"
    exit 1
fi
python3 -I - "$WORK" <<'PY' || exit 1
import os, struct, sys, zlib
d = sys.argv[1]
def decode(data):
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "signature"
    at, idat, header, kinds = 8, b"", None, []
    while at < len(data):
        length, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + length]
        assert struct.unpack(">I", data[at + 8 + length:at + 12 + length])[0] == zlib.crc32(kind + body), "CRC of " + kind.decode()
        kinds.append(kind)
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat += body
        at += 12 + length
    assert kinds[0] == b"IHDR" and kinds[-1] == b"IEND", "chunk order"
    width, height, depth, colour, _, _, interlace = header
    assert depth == 8 and interlace == 0
    channels = {0: 1, 4: 2, 2: 3, 6: 4}[colour]
    raw = zlib.decompress(idat)
    stride = width * channels
    out, previous, filters = bytearray(), bytearray(stride), set()
    for y in range(height):
        kind = raw[y * (stride + 1)]
        filters.add(kind)
        row = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            left = row[i - channels] if i >= channels else 0
            up, up_left = previous[i], (previous[i - channels] if i >= channels else 0)
            if kind == 1: row[i] = (row[i] + left) & 255
            elif kind == 2: row[i] = (row[i] + up) & 255
            elif kind == 3: row[i] = (row[i] + (left + up) // 2) & 255
            elif kind == 4:
                p = left + up - up_left
                pa, pb, pc = abs(p - left), abs(p - up), abs(p - up_left)
                row[i] = (row[i] + (left if pa <= pb and pa <= pc else up if pb <= pc else up_left)) & 255
        out += row
        previous = row
    return width, height, channels, bytes(out), filters
try:
    from PIL import Image
except ImportError:
    Image = None
bad = 0
used = set()
for name in sorted(os.listdir(d)):
    if not name.endswith(".raw"):
        continue
    w, h, c = (int(v) for v in name.split("-")[0].split("x"))
    pixels = open(os.path.join(d, name), "rb").read()
    png_path = os.path.join(d, name + ".png")
    width, height, channels, got, filters = decode(open(png_path, "rb").read())
    used |= filters
    ok = (width, height, channels) == (w, h, c) and got == pixels
    if Image is not None:
        im = Image.open(png_path)
        im.load()
        ok = ok and im.size == (w, h) and im.tobytes() == pixels
    print("%s %s (filters %s)" % ("ok  " if ok else "FAILED", name, sorted(filters)))
    bad += not ok
print("filter types used: %s" % sorted(used))
sys.exit(1 if bad else 0)
PY
echo "passed: 6 PNGs read back exactly (signature, CRCs, IHDR, every filter)"
