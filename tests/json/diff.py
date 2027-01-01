#!/usr/bin/env python3
"""Byte differential and value oracle for lib/encoding/json.m31.

Build the driver of a tree (its tests/json/jsondrv.m31) with its compiler and
runtime:

    python3 -I diff.py --build OUT --m31c ROOT/target/release/m31c --root ROOT [--simd=scalar]

  --simd=scalar builds it on the scalar vector lowering (-DM31_SIMD_SCALAR).

Compare two drivers byte for byte -- stringify(parse(x)) at indent 0/2/4 and
the error kind -- on generated documents and on files:

    python3 -I diff.py --old S/base/jsondrv --new NEW/jsondrv --seed 1 --n 5000 --files S/corpus

  prints '<N> byte diffs, <M> error diffs' and exits 1 when either is nonzero.
  Up to 0.16.0 stringify sorted an object's keys; since then it keeps their
  order. --sorted compares against such an old driver: every document it
  accepts is replaced by its own compact output, whose keys are sorted.

Check one driver against CPython's json as a value oracle:

    python3 -I diff.py --oracle python --new NEW/jsondrv --seed 1 --n 5000 --files S/corpus ...

  Every document CPython accepts must give back, at every indent, text that
  CPython reads as the same value: same types (bool, int and float apart),
  ints equal, floats equal by bit pattern, objects with the same keys in the
  same order (a repeated key has its first place and its last value). Every
  document CPython rejects must be rejected. The only accepted divergences are
  the ones json.m31 documents: an integer outside int64, nesting past 10 000
  levels and an unpaired surrogate escape are syntax errors, and an infinity
  (a float literal past the double range) parses but is `notfinite` on
  stringify. Prints '<N> value mismatches, <M> verdict mismatches'.

--doc runs the --new driver as `jsondrv --doc` (json.Doc instead of
json.Value); --old is still read as Value. A driver without json.Doc makes
it print 'json.Doc not available' and exit 2.

--files takes files and directories; a directory is walked for *.json,
skipping hidden directories and any named 'parsers' (JSONTestSuite keeps
other projects' build trees there). Documents nested deeper than 2000 levels
are written at indent 0 only: at indent 4 a 10 000-deep document is 200 MB.

Work files go to --work, or a fresh directory under $TMPDIR, removed at the
end unless --keep. Run with python3 -I; every data path is an argument.
"""

import argparse
import hashlib
import json
import json.decoder
import json.scanner
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
INT64_MIN = -(2**63)
INT64_MAX = 2**63 - 1
MAX_DEPTH = 10000
DEEP = 2000
CHUNK = 250
CHUNK_TIMEOUT = 600


# --- building ------------------------------------------------------------------

def build(out, m31c, root, simd="simd"):
    """ROOT's jsondrv.m31 -> C with `m31c`, linked against ROOT's runtime: the bench recipe."""
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    source = out + ".c"
    subprocess.run([m31c, "-emit-c", os.path.join(root, "tests", "json", "jsondrv.m31"), "--out", source], check=True)
    arch = subprocess.run(["bash", "-c", '. runtime/arch.sh && printf "%s\\n%s" "$RT_REACTOR_C" "$RT_CTX_ASM"'],
                          cwd=root, check=True, capture_output=True, text=True).stdout.split("\n")
    runtime = os.path.join(root, "runtime")
    flags = ["-DM31_SIMD_SCALAR"] if simd == "scalar" else []
    subprocess.run(["cc", "-O2", "-w"] + flags + ["-I", runtime, "-pthread", "-o", out, source,
                    os.path.join(runtime, "rt.c"), os.path.join(runtime, "scheduler.c"),
                    os.path.join(root, arch[0]), os.path.join(root, arch[1])], check=True)
    os.remove(source)
    print("built " + out)


# --- inputs ----------------------------------------------------------------------

def collect(paths):
    out = []
    for path in paths:
        if os.path.isdir(path):
            for top, dirs, files in os.walk(path):
                dirs[:] = sorted(d for d in dirs if not d.startswith(".") and d != "parsers")
                out.extend(os.path.join(top, name) for name in sorted(files) if name.endswith(".json"))
        else:
            out.append(path)
    return [os.path.abspath(path) for path in out]


def generated(work, seed, count):
    if count <= 0:
        return []
    out = os.path.join(work, "gen")
    subprocess.run([sys.executable, "-I", os.path.join(HERE, "gen.py"), "--seed", str(seed),
                    "--n", str(count), "--out", out], check=True)
    return [os.path.join(out, name) for name in sorted(os.listdir(out))]


STRING_RE = re.compile(rb'"(?:[^"\\]|\\.)*"', re.S)


def depth_of(data):
    """Deepest bracket nesting outside strings (a broken document is measured anyway)."""
    deepest = level = 0
    for char in STRING_RE.sub(b"", data):
        if char in (0x5B, 0x7B):
            level += 1
            deepest = max(deepest, level)
        elif char in (0x5D, 0x7D):
            level -= 1
    return deepest


# --- running a driver ------------------------------------------------------------

def parse_records(stream):
    """{(path, indent): (kind, payload)} from jsondrv's framed output."""
    out = {}
    at = 0
    while at < len(stream):
        end = stream.index(b"\n", at)
        head = stream[at:end].decode("utf-8")
        mark, indent, kind, size, path = head.split(" ", 4)
        if mark != "==":
            raise ValueError("bad record header: " + head)
        start = end + 1
        payload = stream[start:start + int(size)]
        out[(path, int(indent))] = (kind, payload)
        at = start + int(size) + 1
    return out


def run_driver(driver, files, indents, work, label):
    """Every (file, indent) record; a chunk that dies is rerun file by file."""
    records = {}
    for begin in range(0, len(files), CHUNK):
        chunk = files[begin:begin + CHUNK]
        got = run_chunk(driver, chunk, indents, work, label)
        if got is None:
            for path in chunk:
                one = run_chunk(driver, [path], indents, work, label)
                for indent in indents:
                    records[(path, indent)] = one[(path, indent)] if one else ("crash", b"")
        else:
            records.update(got)
    return records


def run_chunk(driver, chunk, indents, work, label):
    listing = os.path.join(work, label + ".list")
    with open(listing, "w") as handle:
        handle.write("\n".join(chunk) + "\n")
    command = list(driver)
    for indent in indents:
        command += ["--indent", str(indent)]
    try:
        done = subprocess.run(command + ["--list", listing], capture_output=True,
                              timeout=CHUNK_TIMEOUT * max(1, len(chunk) // CHUNK))
    except subprocess.TimeoutExpired:
        return None
    if done.returncode != 0:
        return None
    records = parse_records(done.stdout)
    if any((path, indent) not in records for path in chunk for indent in indents):
        return None
    return records


def drive(driver, files, work, label):
    """Records for every file: indents 0/2/4, or 0 alone for a deep document."""
    shallow, deep = [], []
    for path in files:
        with open(path, "rb") as handle:
            (deep if depth_of(handle.read()) > DEEP else shallow).append(path)
    records = run_driver(driver, shallow, [0, 2, 4], work, label)
    records.update(run_driver(driver, deep, [0], work, label))
    return records, len(deep)


# --- byte differential --------------------------------------------------------------

def first_difference(left, right):
    for index, (a, b) in enumerate(zip(left, right)):
        if a != b:
            return index
    return min(len(left), len(right))


def compare(old, new, show):
    byte_diffs = error_diffs = 0
    shown = 0
    for key in sorted(set(old) | set(new)):
        before = old.get(key, ("missing", b""))
        after = new.get(key, ("missing", b""))
        if before == after:
            continue
        if before[0] != after[0]:
            error_diffs += 1
            what = "kind %s -> %s" % (before[0], after[0])
        else:
            byte_diffs += 1
            at = first_difference(before[1], after[1])
            what = "bytes differ at %d: old %r new %r" % (at, before[1][max(0, at - 20):at + 20],
                                                          after[1][max(0, at - 20):at + 20])
        if shown < show:
            print("DIFF %s indent %d: %s" % (key[0], key[1], what))
            shown += 1
    return byte_diffs, error_diffs


def with_sorted_keys(driver, files, work):
    """`files`, each that `driver` accepts replaced by its compact output."""
    records = run_driver(driver, files, [0], work, "sort")
    out = os.path.join(work, "sorted")
    os.makedirs(out, exist_ok=True)
    result = []
    for index, path in enumerate(files):
        kind, payload = records.get((path, 0), ("missing", b""))
        if kind == "ok":
            path = os.path.join(out, "%06d.json" % index)
            with open(path, "wb") as handle:
                handle.write(payload)
        result.append(path)
    return result


# --- python value oracle -------------------------------------------------------------

def reject_constant(name):
    raise ValueError("not JSON: " + name)


def make_decoder():
    """CPython's json with NaN/Infinity refused, and a Python-level scanner,
    whose depth is bounded by the recursion limit and not the C one."""
    decoder = json.decoder.JSONDecoder(parse_constant=reject_constant)
    deep = json.decoder.JSONDecoder(parse_constant=reject_constant)
    deep.scan_once = json.scanner.py_make_scanner(deep)
    return decoder, deep


def py_load(data, decoders):
    """('ok', value) or ('err', reason) for CPython's reading of `data`."""
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        return "err", "utf8"
    try:
        return "ok", decoders[0].decode(text)
    except RecursionError:
        pass
    except (ValueError, json.JSONDecodeError) as error:
        return "err", str(error)
    try:
        return "ok", decoders[1].decode(text)
    except (ValueError, json.JSONDecodeError, RecursionError) as error:
        return "err", str(error)


def walk(value):
    """Every value inside `value`, iteratively."""
    stack = [value]
    while stack:
        node = stack.pop()
        yield node
        if isinstance(node, list):
            stack.extend(node)
        elif isinstance(node, dict):
            stack.extend(node.values())


class Members(list):
    """An object read with every member kept, duplicates included."""


def raw_decoders():
    """Like make_decoder, but objects keep every member (`Members`), and the
    numbers are kept as their text: what json.m31 sees, before a repeated key
    drops a value."""
    def build():
        decoder = json.decoder.JSONDecoder(parse_constant=reject_constant, object_pairs_hook=Members,
                                           parse_int=lambda text: ("int", text),
                                           parse_float=lambda text: ("float", text))
        return decoder
    deep = build()
    deep.scan_once = json.scanner.py_make_scanner(deep)
    return build(), deep


def expected_errors(data, value, raw):
    """The json.m31 errors CPython's reading implies: a set of kinds.

    `syntax` is lexical -- an integer outside int64, an unpaired surrogate or
    a non-empty container deeper than 10 000 anywhere in the text, even under
    a key that is repeated later. `notfinite` is an infinity that survives
    into the value, after repeated keys have dropped theirs."""
    kinds = set()
    _, tree = py_load(data, raw)
    stack = [(tree, 1)]
    while stack:
        node, level = stack.pop()
        if isinstance(node, tuple):
            if node[0] == "int" and not INT64_MIN <= int(node[1]) <= INT64_MAX:
                kinds.add("syntax")
        elif isinstance(node, str):
            if any(0xD800 <= ord(char) <= 0xDFFF for char in node):
                kinds.add("syntax")
        elif isinstance(node, Members):
            if node and level > MAX_DEPTH:
                kinds.add("syntax")
            for key, item in node:
                stack.append((key, level))
                stack.append((item, level + 1))
        elif isinstance(node, list):
            # An empty innermost container is not a level (json.m31).
            if node and level > MAX_DEPTH:
                kinds.add("syntax")
            stack.extend((item, level + 1) for item in node)
    if "syntax" not in kinds:
        for node in walk(value):
            if isinstance(node, float) and node in (float("inf"), float("-inf")):
                kinds.add("notfinite")
    return kinds


def same(left, right):
    """Typed, iterative equality; floats by bit pattern."""
    stack = [(left, right)]
    while stack:
        a, b = stack.pop()
        if type(a) is not type(b):
            return False
        if isinstance(a, float):
            if struct.pack("<d", a) != struct.pack("<d", b):
                return False
        elif isinstance(a, list):
            if len(a) != len(b):
                return False
            stack.extend(zip(a, b))
        elif isinstance(a, dict):
            if list(a) != list(b):
                return False
            stack.extend((a[key], b[key]) for key in a)
        elif a != b:
            return False
    return True


def oracle(files, records, show):
    decoders = make_decoder()
    raw = raw_decoders()
    tally = {"accept": 0, "reject": 0, "value mismatches": 0, "verdict mismatches": 0}
    allowed = {}
    shown = [0]

    def report(path, what):
        if shown[0] < show:
            print("MISMATCH %s: %s" % (path, what))
            shown[0] += 1

    by_path = {}
    for (where, indent), (kind, payload) in records.items():
        by_path.setdefault(where, []).append((indent, kind, payload))
    for path in files:
        with open(path, "rb") as handle:
            data = handle.read()
        verdict, value = py_load(data, decoders)
        mine = sorted(by_path.get(path, []))
        if not mine:
            tally["verdict mismatches"] += 1
            report(path, "no driver record")
            continue
        kinds = {kind for _, kind, _ in mine}
        if verdict == "err":
            if kinds & {"ok", "crash", "io", "missing"}:
                tally["verdict mismatches"] += 1
                report(path, "CPython rejects (%s), json.m31 gives %s" % (value, sorted(kinds)))
            else:
                tally["reject"] += 1
            continue
        if kinds != {"ok"}:
            wanted = expected_errors(data, value, raw)
            if len(kinds) == 1 and kinds <= wanted:
                kind = kinds.pop()
                allowed[kind] = allowed.get(kind, 0) + 1
            else:
                tally["verdict mismatches"] += 1
                report(path, "CPython accepts, json.m31 gives %s (expected %s)" % (sorted(kinds), sorted(wanted)))
            continue
        bad = False
        for indent, _, payload in mine:
            back_verdict, back = py_load(payload, decoders)
            if back_verdict != "ok" or not same(value, back):
                bad = True
                report(path, "indent %d: value differs (%s)" % (indent, back if back_verdict != "ok" else "read back"))
                break
        if bad:
            tally["value mismatches"] += 1
        else:
            tally["accept"] += 1
    print("oracle: %d files, %d agree accept, %d agree reject, allowed divergences %s"
          % (len(files), tally["accept"], tally["reject"], allowed or "{}"))
    print("%d value mismatches, %d verdict mismatches" % (tally["value mismatches"], tally["verdict mismatches"]))
    return tally["value mismatches"] + tally["verdict mismatches"]


# --- main ------------------------------------------------------------------------------

def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--build", metavar="OUT", help="build jsondrv to OUT, then stop")
    parser.add_argument("--m31c", help="compiler for --build")
    parser.add_argument("--root", help="m31 tree whose runtime/ --build links")
    parser.add_argument("--old", help="baseline driver")
    parser.add_argument("--new", help="driver under test")
    parser.add_argument("--oracle", choices=["python"], help="check --new against CPython's json")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--n", type=int, default=0, help="generated documents (gen.py)")
    parser.add_argument("--files", nargs="*", default=[], help="files or directories of *.json")
    parser.add_argument("--work", help="work directory (default: fresh under $TMPDIR)")
    parser.add_argument("--keep", action="store_true", help="keep the work directory")
    parser.add_argument("--show", type=int, default=20, help="diffs to print")
    parser.add_argument("--simd", choices=["simd", "scalar"], default="simd",
                        help="vector lowering for --build")
    parser.add_argument("--sorted", action="store_true",
                        help="give both drivers the documents as --old writes them, keys sorted")
    parser.add_argument("--doc", action="store_true", help="drive --new through json.Doc")
    args = parser.parse_args()

    if args.build:
        if not args.m31c or not args.root:
            parser.error("--build needs --m31c and --root")
        build(args.build, args.m31c, args.root, args.simd)
        return 0
    if args.simd != "simd":
        parser.error("--simd applies to --build only")
    if not args.new or (not args.old and not args.oracle):
        parser.error("give --old and --new, or --oracle python and --new")
    if args.sorted and not args.old:
        parser.error("--sorted needs --old")
    new_driver = [os.path.abspath(args.new)]
    if args.doc:
        new_driver.append("--doc")
        probe = subprocess.run(new_driver, capture_output=True, text=True)
        if probe.returncode != 0:
            print("json.Doc not available" if "json.Doc not available" in probe.stderr
                  else "jsondrv --doc failed: " + probe.stderr.strip())
            return 2

    work = args.work or tempfile.mkdtemp(prefix="jsondiff-")
    os.makedirs(work, exist_ok=True)
    try:
        files = collect(args.files) + generated(work, args.seed, args.n)
        print("%d documents (%d generated, seed %d)" % (len(files), args.n, args.seed))
        if args.sorted:
            files = with_sorted_keys([os.path.abspath(args.old)], files, work)
        new, deep = drive(new_driver, files, work, "new")
        print("%d records, %d deep documents at indent 0 only" % (len(new), deep))
        failed = 0
        if args.old:
            old, _ = drive([os.path.abspath(args.old)], files, work, "old")
            byte_diffs, error_diffs = compare(old, new, args.show)
            digest = hashlib.sha256(b"".join(new[key][1] for key in sorted(new))).hexdigest()[:16]
            print("new output sha256 %s" % digest)
            print("%d byte diffs, %d error diffs" % (byte_diffs, error_diffs))
            failed += byte_diffs + error_diffs
        if args.oracle:
            # CPython's Python-level scanner recurses once per level: room for 10 001.
            sys.setrecursionlimit(200000)
            threading.stack_size(1 << 30)
            result = []
            thread = threading.Thread(target=lambda: result.append(oracle(files, new, args.show)))
            thread.start()
            thread.join()
            failed += result[0] if result else 1
        return 1 if failed else 0
    finally:
        if not args.keep and not args.work:
            shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
