#!/usr/bin/env python3
"""encoding.json of two m31 trees against each other, runs interleaved.

    python3 -I bench/json/ab.py A_ROOT B_ROOT [--files canada,twitter] [--reps 7]
                                [--budget 0.5] [--pin 2] [--work DIR]

A root is a checkout with target/release/m31c built. Each builds its own
bench/json/bench.m31 with its own compiler, library and runtime, the way run.py
builds it, because the library's interface differs between versions; the two
checksums must agree. Every repetition runs A and B directly after each other
on one core, in alternating order, so a slow or throttled host hits both alike.
Printed per file and operation: the median MB/s of each side, and the median
over the repetitions of B's speed divided by A's. Above 1, B is faster. Files
are names in $M31_JSON_SCRATCH/corpus.
"""

import argparse
import importlib.util
import os
import statistics
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SPEC = importlib.util.spec_from_file_location("run", os.path.join(HERE, "run.py"))
run = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(run)

OPS = ("parse", "stringify")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("a_root")
    ap.add_argument("b_root")
    ap.add_argument("--files", default="twitter,canada,citm_catalog,catalog,booklist")
    ap.add_argument("--reps", type=int, default=7)
    ap.add_argument("--budget", type=float, default=0.5, help="seconds per run")
    ap.add_argument("--pin", type=int, default=2)
    ap.add_argument("--work", help="where the two builds go")
    args = ap.parse_args()
    scratch = os.environ.get("M31_JSON_SCRATCH") or sys.exit("ab.py needs M31_JSON_SCRATCH")
    load = os.getloadavg()[0]
    with tempfile.TemporaryDirectory(dir=args.work) as work:
        binaries = []
        for side, root in (("a", args.a_root), ("b", args.b_root)):
            os.mkdir(os.path.join(work, side))
            binaries.append(run.build_m31(os.path.abspath(root), os.path.join(work, side), "simd")[0])
        print("| file | op | A MB/s | B MB/s | B/A |\n|---|---|---:|---:|---:|")
        for name in args.files.split(","):
            path = os.path.join(scratch, "corpus", name + ".json")
            iterations = run.calibrate([binaries[0], "--bench"], path, args.budget, args.pin)
            found = [[], []]
            for rep in range(args.reps):
                checks = {}
                for side in ((0, 1), (1, 0))[rep % 2]:
                    checks[side], result = run.run_bench([binaries[side], "--bench"], path, iterations, args.pin)
                    found[side].append(result)
                if checks[0] != checks[1]:
                    sys.exit("%s: checksums differ: %s, %s" % (name, checks[0], checks[1]))
            size = os.path.getsize(path)
            for op in OPS:
                speed = [[run.mbps(size, result[op]) for result in side] for side in found]
                ratio = statistics.median(b / a for a, b in zip(*speed))
                print("| %s | %s | %.1f | %.1f | %.3f |"
                      % (name, op, statistics.median(speed[0]), statistics.median(speed[1]), ratio), flush=True)
    print("load average %.2f at the start, %.2f at the end" % (load, os.getloadavg()[0]))


if __name__ == "__main__":
    main()
