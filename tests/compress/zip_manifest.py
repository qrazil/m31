#!/usr/bin/env python3
"""The manifest tests/compress/t_zipentries.m31 checks, from Python's zipfile.

    python3 -I tests/compress/zip_manifest.py [--max-per-archive N] ARCHIVE...

prints one tab-separated line per stored or deflated entry:

    <archive> <data offset> <compressed size> <method> <size> <crc32> <sha256>

The data offset is past the entry's LOCAL header (30 octets, the name and the
local extra field, whose length may differ from the central directory's), so
the m31 side seeks straight to the compressed octets. The SHA-256 is of the
bytes `zipfile` read, which has already checked the CRC itself. Archives are
opened read-only and nothing is written next to them.
"""
import hashlib
import struct
import sys
import zipfile


def main():
    args = sys.argv[1:]
    limit = None
    if args[:1] == ["--max-per-archive"]:
        limit = int(args[1])
        args = args[2:]
    for path in args:
        with open(path, "rb") as raw, zipfile.ZipFile(path) as z:
            count = 0
            for info in z.infolist():
                if info.is_dir() or info.compress_type not in (0, 8):
                    continue
                if info.flag_bits & 1:
                    continue  # encrypted
                raw.seek(info.header_offset)
                head = raw.read(30)
                sig, _, _, _, _, _, _, _, _, name_len, extra_len = struct.unpack("<IHHHHHIIIHH", head)
                if sig != 0x04034B50:
                    raise SystemExit("%s: no local header at %d" % (path, info.header_offset))
                offset = info.header_offset + 30 + name_len + extra_len
                data = z.read(info)
                print("\t".join([path, str(offset), str(info.compress_size), str(info.compress_type),
                                 str(info.file_size), str(info.CRC), hashlib.sha256(data).hexdigest()]))
                count += 1
                if limit is not None and count >= limit:
                    break


if __name__ == "__main__":
    main()
