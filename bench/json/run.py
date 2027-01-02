#!/usr/bin/env python3
"""m31 JSON throughput against the reference libraries on this host.

    python3 -I bench/json/run.py --scratch S --check          # checksums agree
    python3 -I bench/json/run.py --scratch S --verify         # outputs agree by value
    python3 -I bench/json/run.py --scratch S --out S/results/x.json [--libs all]
            [--files twitter,...] [--reps 7] [--pin 2] [--m31-root ROOT]
            [--variant simd|scalar] [--m31-env K=V]...

S is the scratch directory: corpus/ holds the documents, refs/bin/ the
reference drivers (bench/json/refs/build.sh S/refs), base/ the m31 tree at
the pre-change commit and base/jsondrv its differential driver
(tests/json/diff.py). --m31-root picks the m31 tree whose
target/release/m31c and runtime/ build its own bench/json/bench.m31 (default
S/base). Every driver speaks the protocol in refs/common.h.

--variant picks how bench.m31 is built: simd (the default build) or scalar
(cc gets -DM31_SIMD_SCALAR, as build.sh --simd=scalar). --m31-env K=V sets an
environment variable for every m31 process (for example M31_SIMD=off). Both
are recorded in meta, and table.py labels the m31 column with the variant.

A timed run refuses to start, and pauses between measurements, unless the
host is idle (see idle_reasons); --wait-idle bounds how long it waits. Each
measurement is one process doing ITERS iterations, ITERS calibrated so a
process takes about --budget seconds; a rep is one such process per
(lib, file), reps interleaved. Reported per op: MB/s (10^6 bytes/s) of the
per-process median iteration, as median / min / max over the reps.
"""
import argparse, json, os, platform, shutil, statistics, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", ".."))
FILES = ["twitter", "canada", "citm_catalog", "catalog", "booklist"]
LIBS = ["m31", "simdjson", "simdjson-od", "yyjson", "rapidjson", "serde_json", "sonic-rs"]
OPS = ["utf8", "parse_str", "parse", "traverse", "parse_traverse", "stringify", "doc_parse_traverse"]
VARIANTS = {"simd": [], "scalar": ["-DM31_SIMD_SCALAR"]}
RENDERERS = ["gen_views", "comfy_gen"]
G6_PORTS = range(5097, 5100)


# ---- the idle gate ------------------------------------------------------------

def mem_available_gib():
    for line in open("/proc/meminfo"):
        if line.startswith("MemAvailable:"):
            return int(line.split()[1]) / 1048576
    return 0.0


def listening_ports():
    ports = set()
    for name in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            for line in open(name).readlines()[1:]:
                f = line.split()
                if f[3] == "0A":
                    ports.add(int(f[1].rsplit(":", 1)[1], 16))
        except OSError:
            pass
    return ports


def renders_running():
    found = []
    for name in RENDERERS:
        r = subprocess.run(["pgrep", "-x", name], capture_output=True, text=True)
        if r.stdout.strip():
            found.append(name)
    return found


def idle_reasons(max_load, min_mem):
    """Why the host is not idle enough to time anything; empty when it is."""
    why = []
    load1 = os.getloadavg()[0]
    if load1 > max_load:
        why.append("load1 %.2f > %.2f" % (load1, max_load))
    mem = mem_available_gib()
    if mem < min_mem:
        why.append("MemAvailable %.1f GiB < %.1f" % (mem, min_mem))
    r = renders_running()
    if r:
        why.append("render running: " + ",".join(r))
    busy = sorted(p for p in listening_ports() if p in G6_PORTS)
    if busy:
        why.append("G6 test server listening on %s" % busy)
    return why


def idle_gate(a):
    deadline = time.time() + a.wait_idle
    while True:
        why = idle_reasons(a.max_load, a.min_mem)
        if not why:
            return os.getloadavg()[0]
        if time.time() >= deadline:
            sys.exit("idle gate failed: " + "; ".join(why))
        print("waiting for idle: " + "; ".join(why), file=sys.stderr, flush=True)
        time.sleep(10)


# ---- drivers ------------------------------------------------------------------

def build_m31(root, work, variant):
    m31c = os.path.join(root, "target", "release", "m31c")
    rt = os.path.join(root, "runtime")
    c_file = os.path.join(work, "bench.c")
    out = os.path.join(work, "bench_m31")
    r = subprocess.run([m31c, "-emit-c", os.path.join(root, "bench", "json", "bench.m31"), "--out", c_file],
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit("m31c failed:\n" + r.stdout + r.stderr)
    ctx = "ctx_switch_aarch64.S" if platform.machine() in ("aarch64", "arm64") else "ctx_switch_x86_64.S"
    # The root's own code-placement flags (runtime/arch.sh), as its build.sh adds them.
    place = subprocess.run(["bash", "-c", '. runtime/arch.sh; echo "${RT_PLACE_CFLAGS:-}"'],
                           cwd=root, capture_output=True, text=True).stdout.split()
    r = subprocess.run([os.environ.get("CC", "cc"), "-O2", "-ffp-contract=off", "-pthread"] + place + VARIANTS[variant] + ["-I", rt, "-o", out, c_file,
                        os.path.join(rt, "rt.c"), os.path.join(rt, "scheduler.c"),
                        os.path.join(rt, "reactor_epoll.c"), os.path.join(rt, ctx)],
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit("cc failed:\n" + r.stdout + r.stderr)
    ver = subprocess.run([m31c, "--version"], capture_output=True, text=True).stdout.strip()
    return out, ver


def commands(lib, bins):
    """argv prefix for --bench and for --emit (None: the lib has no output)."""
    b = bins
    return {
        "m31": ([b["m31"], "--bench"], [b["m31"], "--emit"]),
        "simdjson": ([b["simdjson"], "--bench"], [b["simdjson"], "--emit"]),
        "simdjson-od": ([b["simdjson"], "--bench-od"], None),
        "yyjson": ([b["yyjson"], "--bench"], [b["yyjson"], "--emit"]),
        "rapidjson": ([b["rapidjson"], "--bench"], [b["rapidjson"], "--emit"]),
        "serde_json": ([b["rustjson"], "serde", "--bench"], [b["rustjson"], "serde", "--emit"]),
        "sonic-rs": ([b["rustjson"], "sonic", "--bench"], [b["rustjson"], "sonic", "--emit"]),
    }[lib]


M31_ENV = {}  # --m31-env: extra environment for every m31 process


def env_for(argv):
    """The environment for a driver process: --m31-env applies to m31 only."""
    if M31_ENV and os.path.basename(argv[0]) == "bench_m31":
        return dict(os.environ, **M31_ENV)
    return None


def prefix(pin):
    p = []
    if pin is not None and shutil.which("taskset"):
        p = ["taskset", "-c", str(pin)]
    return p


def run_bench(argv, path, iters, pin):
    cmd = prefix(pin) + argv + [path, str(iters)]
    r = subprocess.run(cmd, capture_output=True, text=True, env=env_for(argv))
    if r.returncode:
        sys.exit("driver failed: %s\n%s%s" % (" ".join(cmd), r.stdout[-400:], r.stderr[-800:]))
    check, res = None, {}
    for line in r.stdout.splitlines():
        f = line.split()
        if f and f[0] == "CHECK":
            check = " ".join(f[1:])
        elif f and f[0] == "RESULT":
            res[f[1]] = int(f[2])
    return check, res


def canonical(text):
    return json.dumps(json.loads(text), sort_keys=True, ensure_ascii=False, separators=(",", ":"))


def oracle_output(jsondrv, path):
    """The compact stringify of `path` by the pre-change jsondrv, or None."""
    r = subprocess.run([jsondrv, path], capture_output=True)
    head, _, rest = r.stdout.partition(b"\n")
    f = head.decode().split(" ", 4)
    if r.returncode or len(f) < 5 or f[2] != "ok":
        return None
    return rest[:int(f[3])].decode()


# ---- modes --------------------------------------------------------------------

def do_check(a, libs, files, bins):
    bad = 0
    print("| file | " + " | ".join(libs) + " |")
    print("|---|" + "---|" * len(libs))
    for name, path in files:
        sums = {lib: run_bench(commands(lib, bins)[0], path, 1, None)[0] for lib in libs}
        same = len(set(sums.values())) == 1
        bad += not same
        print("| %s | %s |%s" % (name, " | ".join(sums[l] or "-" for l in libs), "" if same else " MISMATCH"))
    print("checksums %s" % ("agree" if not bad else "DISAGREE on %d file(s)" % bad))
    return 1 if bad else 0


def do_verify(a, libs, files, bins):
    if not os.access(a.oracle, os.X_OK):
        sys.exit("no oracle driver at %s (tests/json/diff.py builds it)" % a.oracle)
    bad = 0
    for name, path in files:
        ref = oracle_output(a.oracle, path)
        if ref is None:
            print("%-14s oracle refused the file" % name)
            bad += 1
            continue
        want = canonical(ref)
        for lib in libs:
            emit = commands(lib, bins)[1]
            if emit is None:
                continue
            r = subprocess.run(emit + [path], capture_output=True, env=env_for(emit))
            ok = r.returncode == 0 and canonical(r.stdout.decode()) == want
            bad += not ok
            print("%-14s %-12s %s" % (name, lib, "same value" if ok else "DIFFERS"))
    print("verify: %s" % ("all outputs equal the oracle by value" if not bad else "%d difference(s)" % bad))
    return 1 if bad else 0


def calibrate(argv, path, budget, pin):
    _, res = run_bench(argv, path, 3, pin)
    per = res.get("parse_traverse", 0) + res.get("stringify", 0) + res.get("utf8", 0)
    return max(5, min(5000, int(budget * 1e9 / max(per, 1))))


def mbps(size, ns):
    return size / 1e6 / (ns / 1e9)


def do_bench(a, libs, files, bins, versions):
    load_start = idle_gate(a)
    iters, samples, checks = {}, {}, {}
    for name, path in files:
        for lib in libs:
            iters[(lib, name)] = calibrate(commands(lib, bins)[0], path, a.budget, a.pin)
    loads = [load_start]
    for rep in range(a.reps):
        loads.append(idle_gate(a))
        for name, path in files:
            for lib in libs:
                check, res = run_bench(commands(lib, bins)[0], path, iters[(lib, name)], a.pin)
                checks.setdefault(name, {})[lib] = check
                for op, ns in res.items():
                    samples.setdefault(name, {}).setdefault(lib, {}).setdefault(op, []).append(ns)
        print("rep %d/%d done" % (rep + 1, a.reps), file=sys.stderr, flush=True)
    results = {}
    for name, path in files:
        size = os.path.getsize(path)
        results[name] = {"bytes": size, "checksum": checks[name], "libs": {}}
        for lib in libs:
            ent = {"iters": iters[(lib, name)]}
            for op, ns in samples[name][lib].items():
                rates = [mbps(size, x) for x in ns]
                ent[op] = {"mbps_median": statistics.median(rates), "mbps_min": min(rates),
                           "mbps_max": max(rates), "ns_median": statistics.median(ns), "ns_runs": ns}
            results[name]["libs"][lib] = ent
    split, booklist = {}, {}
    if "m31" in libs and not a.no_split:
        idle_gate(a)
        for name, path in files:
            split[name] = m31_split(bins["m31"], path, a.split_iters, a.pin)
        bl = dict(files).get("booklist")
        if bl:
            booklist = m31_booklist(bins["m31"], bl, a.split_iters, a.pin)
    loads.append(os.getloadavg()[0])
    meta = {"tag": a.tag, "variant": a.variant, "m31_env": M31_ENV, "date": time.strftime("%Y-%m-%d %H:%M:%S"), "cpu": cpu_model(),
            "governor": governor(a.pin), "taskset_core": a.pin, "os": platform.platform(),
            "reps": a.reps, "budget_s": a.budget, "load1": loads, "versions": versions,
            "idle_gate": {"max_load": a.max_load, "min_mem_gib": a.min_mem, "renders": RENDERERS,
                          "ports": [G6_PORTS.start, G6_PORTS.stop - 1]},
            "unit": "MB/s = 10^6 bytes per second of the per-process median iteration"}
    return {"meta": meta, "results": results, "split": split, "booklist": booklist}


def m31_split(binary, path, iters, pin):
    r = subprocess.run(prefix(pin) + [binary, "--split", path, str(iters)], capture_output=True, text=True,
                       env=env_for([binary]))
    if r.returncode:
        sys.exit("split failed for %s:\n%s" % (path, r.stderr[-800:]))
    out = {}
    for line in r.stdout.splitlines():
        f = line.split()
        if f[0] == "SPLIT":
            out[f[2]] = int(f[3])
        elif f[0] == "SPLITINFO":
            out["info"] = {f[i]: int(f[i + 1]) for i in range(2, len(f) - 1, 2)}
    return out


def m31_booklist(binary, path, iters, pin):
    r = subprocess.run(prefix(pin) + [binary, "--booklist", path, str(max(iters, 50))],
                       capture_output=True, text=True, env=env_for([binary]))
    if r.returncode:
        sys.exit("booklist failed:\n" + r.stderr[-800:])
    return {f[1]: int(f[2]) for f in (l.split() for l in r.stdout.splitlines()) if f[0] == "STAGE"}


def cpu_model():
    try:
        for line in open("/proc/cpuinfo"):
            if line.startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor() or "unknown"


def governor(pin):
    try:
        return open("/sys/devices/system/cpu/cpu%d/cpufreq/scaling_governor" % (pin or 0)).read().strip()
    except OSError:
        return "unknown"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--scratch", default=os.environ.get("M31_JSON_SCRATCH"),
                    help="scratch dir with corpus/, refs/bin/, base/ (or $M31_JSON_SCRATCH)")
    ap.add_argument("--m31-root", help="m31 tree to build bench.m31 with (default SCRATCH/base)")
    ap.add_argument("--m31-rev", default="", help="label for that tree's commit")
    ap.add_argument("--oracle", help="pre-change jsondrv for --verify (default SCRATCH/base/jsondrv)")
    ap.add_argument("--libs", default="all")
    ap.add_argument("--files", default=",".join(FILES))
    ap.add_argument("--reps", type=int, default=7)
    ap.add_argument("--pin", type=int, default=2, help="cpu for taskset")
    ap.add_argument("--budget", type=float, default=1.0, help="seconds per measurement process")
    ap.add_argument("--split-iters", type=int, default=30)
    ap.add_argument("--no-split", action="store_true")
    ap.add_argument("--max-load", type=float, default=3.0)
    ap.add_argument("--min-mem", type=float, default=3.0, help="GiB MemAvailable")
    ap.add_argument("--wait-idle", type=int, default=600, help="seconds to wait for the idle gate")
    ap.add_argument("--variant", choices=sorted(VARIANTS), default="simd",
                    help="how bench.m31 is built (scalar: -DM31_SIMD_SCALAR)")
    ap.add_argument("--m31-env", action="append", default=[], metavar="K=V",
                    help="environment variable for every m31 process (repeatable)")
    ap.add_argument("--tag", default="run")
    ap.add_argument("--out", help="write the results JSON here")
    ap.add_argument("--check", action="store_true", help="only compare checksums across drivers")
    ap.add_argument("--verify", action="store_true", help="only compare outputs with the oracle by value")
    a = ap.parse_args()
    if not a.scratch:
        sys.exit("--scratch (or M31_JSON_SCRATCH) is required")
    for kv in a.m31_env:
        k, eq, v = kv.partition("=")
        if not eq or not k:
            sys.exit("--m31-env wants K=V, got %r" % kv)
        M31_ENV[k] = v
    s = os.path.abspath(a.scratch)
    root = os.path.abspath(a.m31_root or os.path.join(s, "base"))
    a.oracle = a.oracle or os.path.join(s, "base", "jsondrv")
    libs = LIBS if a.libs == "all" else a.libs.split(",")
    for lib in libs:
        if lib not in LIBS:
            sys.exit("unknown lib %s (known: %s)" % (lib, ",".join(LIBS)))
    files = [(f, os.path.join(s, "corpus", f + ".json")) for f in a.files.split(",")]
    refbin = os.path.join(s, "refs", "bin")
    bins = {k: os.path.join(refbin, k) for k in ("simdjson", "yyjson", "rapidjson", "rustjson")}
    for lib in libs:
        if lib != "m31" and not os.access(commands(lib, dict(bins, m31=""))[0][0], os.X_OK):
            sys.exit("missing %s driver: run bench/json/refs/build.sh %s/refs" % (lib, s))
    tmp_parent = os.path.join(s, "tmp")
    os.makedirs(tmp_parent, exist_ok=True)
    work = tempfile.mkdtemp(prefix="jsonbench-", dir=tmp_parent)
    try:
        versions = {}
        if "m31" in libs:
            bins["m31"], ver = build_m31(root, work, a.variant)
            rev = a.m31_rev
            if not rev and os.path.exists(os.path.join(root, ".git")):
                rev = subprocess.run(["git", "-C", root, "rev-parse", "--short", "HEAD"],
                                     capture_output=True, text=True).stdout.strip()
            versions["m31"] = "%s (%s) %s, variant %s%s" % (
                ver, rev or "unknown rev", root, a.variant,
                "".join(" %s=%s" % kv for kv in sorted(M31_ENV.items())))
        try:
            versions["refs"] = open(os.path.join(s, "refs", "versions.txt")).read().strip().splitlines()
        except OSError:
            pass
        if a.check:
            return do_check(a, libs, files, bins)
        if a.verify:
            return do_verify(a, libs, files, bins)
        doc = do_bench(a, libs, files, bins, versions)
        if a.out:
            os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
            with open(a.out, "w") as f:
                json.dump(doc, f, indent=1)
        sys.path.insert(0, HERE)
        import table
        print(table.render(doc))
        return 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
