#!/usr/bin/env python3
"""Where encoding.json spends its time: sampled shares per category.

    ./dev json-profile FILE... [--op stringify|parse|both] [--seconds 3]
                               [--pin 2] [--top N] [--keep DIR]

FILE is a path, or the name of a document in $M31_JSON_SCRATCH/corpus
(twitter, canada, citm_catalog, catalog, booklist); `all` is those five.

Builds loop.m31 with this tree's target/release/m31c and runtime/ (-O2 -g),
runs it pinned under sampler.c (one sample per 1 ms of CPU time), resolves
inlined code with addr2line, and prints one markdown table per op. With about
3000 samples a share is good to +-2 points. Profile changes of a few points
by comparing throughput (./dev json-bench), not these shares.

The categories go by function name (stringify_category, parse_category). A
renamed or new function lands in the `other` row; the most common ones there
are listed under the table. When `other` passes 5 %, teach the category
functions the new names. --top N lists the N hottest functions per file with
their inline chain (libc ones with their callers). --keep DIR leaves the
binary and the .samp files in DIR.

The parse loop also frees the previous tree, which json-bench leaves out of
its parse time. x86-64 Linux with glibc, gcc or clang, and binutils only.
"""
import argparse, bisect, collections, os, platform, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
CORPUS = ["twitter", "canada", "citm_catalog", "catalog", "booklist"]
OTHER_LIMIT = 5.0


def run(argv, **kw):
    r = subprocess.run(argv, capture_output=True, text=True, **kw)
    if r.returncode:
        sys.exit("json-profile: %s failed (%d):\n%s%s" % (argv[0], r.returncode, r.stdout, r.stderr))
    return r.stdout


def build(work):
    """loop.m31 as build.sh builds a program, plus -g, and the sampler."""
    cc = os.environ.get("CC", "cc")
    loop, c_file, sampler = (os.path.join(work, n) for n in ("loop", "loop.c", "sampler.so"))
    run([os.path.join(REPO, "target", "release", "m31c"), "-emit-c",
         os.path.join(HERE, "loop.m31"), "--out", c_file])
    flags, *sources = run(["bash", "-c", '. runtime/arch.sh; printf "%s\\n" "$RT_PLACE_CFLAGS" "$RT_REACTOR_C" "$RT_CTX_ASM"'],
                          cwd=REPO).splitlines()
    run([cc, "-O2", "-g", "-no-pie", "-ffp-contract=off", "-pthread"] + flags.split()
        + ["-I", "runtime", "-o", loop, c_file, "runtime/rt.c", "runtime/scheduler.c"] + sources, cwd=REPO)
    run([cc, "-O2", "-shared", "-fPIC", "-o", sampler, os.path.join(HERE, "sampler.c")])
    return loop, sampler


def sample(loop, sampler, path, op, seconds, pin, out):
    """Run the loop for about SECONDS of CPU time; returns its median in ms."""
    argv = ["taskset", "-c", str(pin), loop, path, op]
    once = int(run(argv + ["5"]).split()[1])
    iters = max(5, int(seconds * 1e9 / once))
    text = run(argv + [str(iters)], env=dict(os.environ, SAMP_OUT=out, LD_PRELOAD=sampler))
    return int(text.split()[1]) / 1e6


# ---- samples to function names ------------------------------------------------

def inline_chains(binary, addresses):
    """{address: [innermost inlined function, ..., the real function]}"""
    addresses, chains = sorted(addresses), {}
    for i in range(0, len(addresses), 2000):
        lines = run(["addr2line", "-i", "-f", "-a", "-e", binary] + ["0x%x" % a for a in addresses[i:i + 2000]]).split("\n")
        chain, at = None, 0
        while at < len(lines):
            if lines[at].startswith("0x"):
                chain = chains[int(lines[at], 16)] = []
                at += 1
            else:  # a function line, then its file:line
                if lines[at]:
                    chain.append(lines[at])
                at += 2
    return chains


def libc_symbols(path):
    symbols = []
    for dynamic in ([], ["-D"]):
        text = subprocess.run(["nm", "--defined-only"] + dynamic + [path], capture_output=True, text=True).stdout
        for f in map(str.split, text.splitlines()):
            if len(f) == 3 and f[1] in "tTwWi":
                symbols.append((int(f[0], 16), f[2]))
    return sorted(symbols)


Frame = collections.namedtuple("Frame", "name inlined lib callers caller_inlined")
# name: the real function; inlined: it and everything inlined at the pc, as one
# string; lib: in libc; callers: real functions above it, nearest first;
# caller_inlined: the nearest three callers with what is inlined in them.


def frames(samples, binary):
    """One Frame per sample that is in the loop (not in an idle carrier,
    the monitor or the kernel's vdso)."""
    maps, stacks = [], []
    for line in open(samples):
        f = line.split()
        if f[0] == "M":
            lo, hi = f[1].split("-")
            maps.append((int(lo, 16), int(hi, 16), int(f[3], 16), f[-1]))
        else:
            stacks.append([int(x, 16) for x in f[1:]])
    exe_lo, exe_hi = next(m[:2] for m in maps if m[3] == os.path.realpath(binary))
    lib_lo, lib_hi, lib_offset, lib_path = next(m for m in maps if "libc.so" in m[3])
    symbols = libc_symbols(lib_path)
    starts = [a for a, _ in symbols]
    chains = inline_chains(binary, {a for s in stacks for a in s if exe_lo <= a < exe_hi})
    found = []
    for pc, *above in stacks:
        callers = [chains[a][-1] for a in above[:5] if a in chains]
        caller_inlined = " ".join(n for a in above[:3] if a in chains for n in chains[a])
        if pc in chains:
            name, inlined, lib = chains[pc][-1], " ".join(chains[pc]), False
        elif lib_lo <= pc < lib_hi:
            name = symbols[bisect.bisect_right(starts, pc - lib_lo + lib_offset) - 1][1]
            inlined, lib = name, True
        else:
            continue
        if any(idle in " ".join(callers) + inlined for idle in ("carrier_main", "monitor_main", "reactor")):
            continue
        found.append(Frame(name, inlined, lib, callers, caller_inlined))
    return found


# ---- categories ---------------------------------------------------------------

def has(text, *parts):
    return any(p in text for p in parts)


KEY_LISTS = "  of all rows: making and freeing the key and value lists"
STRINGIFY = ["key and value lists", "allocation and free", "reference counting",
             "number formatting", "escape scan", "output append", "buffer growth (realloc)",
             "final utf8 check and copy", "stack probe", "writer logic", "other", KEY_LISTS]


def stringify_category(f):
    near = f.callers[:2]
    allocates = (f.lib and has(f.name, "malloc", "free", "realloc", "calloc", "unlink", "consolidate", "tcache")
                 or f.name in ("rt_alloc", "rc_release_last", "rc_release", "rc_enqueue", "rt_list_new",
                               "rt_bytes_new", "str_new", "lst_drop_refs", "rc_free", "rt_buf_alloc", "buf_new",
                               "rt_buf_free", "lst_sized")
                 or f.name.startswith(("drop_T", "free_T")) or "bytes_drop" in f.name)
    if allocates:
        if "realloc" in f.name and ("bytes_reserve" in f.caller_inlined or "rt_bytes_push" in near):
            return "buffer growth (realloc)"
        return "allocation and free"
    if has(f.inlined, "rc_inc", "rc_dec"):
        return "reference counting"
    if has(f.inlined, "map_collect") or "map_collect" in near:
        return "key and value lists"
    if (has(f.inlined, "floatfmt", "is_written_whole")
            or "floatfmt" in " ".join(near) and (f.lib or f.name.startswith(("rt_bytes", "bytes_", "rt_stack")))):
        return "number formatting"
    if has(f.inlined, "next_escape", "escape_mask"):
        return "escape scan"
    if f.name == "rt_bytes_utf8" or f.lib and "rt_bytes_utf8" in near:
        return "final utf8 check and copy"
    if f.name == "rt_stack_check":
        return "stack probe"
    if (f.name.startswith(("rt_bytes", "bytes_reserve")) or f.lib and "mem" in f.name
            or has(f.inlined, "fn_json____put", "fn_json____quote")):
        return "output append"
    return "writer logic" if "fn_json____" in f.inlined or f.name.startswith("fn_") else "other"


def for_key_lists(f):
    """In every row: the lists `keys()` and `values()` make for each object. They
    are the only lists the writer drops while it runs, from the typed free
    function of their `Job`."""
    return (has(" ".join(f.callers) + f.inlined, "map_collect", "lst_drop")
            or f.name == "rc_free" and " ".join(f.callers[:1]).startswith("free_T"))


PARSE = ["allocation", "freeing the old tree", "map insert", "reference counting", "string build", "numbers",
         "structural index", "list push", "stack probe", "value loop", "other"]


def parse_category(f):
    callers = " ".join(f.callers)
    if (f.lib and has(f.name, "free", "unlink", "consolidate")
            or f.name in ("rc_release_last", "rc_release", "rc_enqueue", "lst_drop_refs", "map_drop")
            or f.name.startswith("drop_T") or not f.lib and "rc_release_last" in f.callers[:2]):
        return "freeing the old tree"
    if "arena_end" in f.inlined or "arena_end" in callers:
        return "freeing the old tree"
    if (f.lib and has(f.name, "malloc", "realloc", "calloc") or has(f.inlined, "arena_alloc", "arena_bytes", "alloc_in")
            or f.name in ("rt_alloc", "rt_list_new", "rt_map_new", "rt_list_new_in", "rt_insmap_new_in", "buf_new")
            or f.lib and "mem" in f.name and has(" ".join(f.callers[:1]), "map_rehash", "rt_list_push")):
        return "allocation"
    if has(f.inlined, "rc_inc", "rc_dec"):
        return "reference counting"
    if (f.name in ("map_probe", "rt_map_set", "map_rehash", "hash_key", "rt_cmp_str", "rt_map_take", "insmap_find",
                   "insmap_put", "map_store", "map_table")
            or f.lib and "map_probe" in callers):
        return "map insert"
    if (f.name in ("str_new", "rt_str_substr", "rt_str_substr_in", "str_piece", "str_piece_in", "arena_hold_text",
                   "rt_bytes_utf8") or has(f.inlined, "fn_json____string", "has_escapes", "escaped")
            or f.lib and "str_new" in callers):
        return "string build"
    if has(f.inlined, "read_number", "read_digits", "floatfmt", "can_end"):
        return "numbers"
    if "did_index" in f.inlined:
        return "structural index"
    if f.name in ("rt_list_push", "rt_list_take"):
        return "list push"
    if f.name == "rt_stack_check":
        return "stack probe"
    return "value loop" if "fn_json" in f.inlined else "other"


def shares(found, op):
    """({category: %}, [(count, unplaced function), ...])"""
    category = stringify_category if op == "stringify" else parse_category
    counts, unplaced = collections.Counter(), collections.Counter()
    for f in found:
        c = category(f)
        counts[c] += 1
        if op == "stringify" and for_key_lists(f):
            counts[KEY_LISTS] += 1
        if c == "other":
            unplaced["%s < %s" % (f.name, " < ".join(f.callers[:2]))] += 1
    rows = STRINGIFY if op == "stringify" else PARSE
    return {c: 100 * counts[c] / len(found) for c in rows}, unplaced


def print_top(found, count):
    hot = collections.Counter(
        (f.name, "called from " + " < ".join(f.callers[:2]) if f.lib else f.inlined) for f in found)
    for (name, detail), n in hot.most_common(count):
        print("  %5.1f%% %s | %s" % (100 * n / len(found), name, detail))


def document(name):
    if os.path.exists(name):
        return os.path.abspath(name)
    scratch = os.environ.get("M31_JSON_SCRATCH")
    path = os.path.join(scratch or "", "corpus", name + ".json")
    if not scratch or not os.path.exists(path):
        sys.exit("json-profile: no file %s, and no such document in $M31_JSON_SCRATCH/corpus" % name)
    return path


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("files", nargs="+", metavar="FILE")
    ap.add_argument("--op", choices=["stringify", "parse", "both"], default="both")
    ap.add_argument("--seconds", type=float, default=3)
    ap.add_argument("--pin", type=int, default=2)
    ap.add_argument("--top", type=int, default=0)
    ap.add_argument("--keep", metavar="DIR")
    args = ap.parse_args()
    if platform.machine() != "x86_64" or platform.system() != "Linux":
        sys.exit("json-profile: x86-64 Linux only")
    paths = [document(n) for f in args.files for n in (CORPUS if f == "all" else [f])]
    names = [os.path.basename(p).removesuffix(".json") for p in paths]
    with tempfile.TemporaryDirectory() as temporary:
        work = os.path.realpath(args.keep or temporary)
        os.makedirs(work, exist_ok=True)
        loop, sampler = build(work)
        for op in ["stringify", "parse"] if args.op == "both" else [args.op]:
            print("%s, share of CPU time in %% (load average %.2f)\n" % (op, os.getloadavg()[0]))
            table, notes = [], []
            for name, path in zip(names, paths):
                out = os.path.join(work, "%s-%s.samp" % (name, op))
                median = sample(loop, sampler, path, op, args.seconds, args.pin, out)
                found = frames(out, loop)
                if not found:
                    sys.exit("json-profile: no samples for %s; raise --seconds" % name)
                column, unplaced = shares(found, op)
                table.append(column)
                notes.append("%s: %d samples, median %.2f ms, not placed: %s" % (
                    name, len(found), median,
                    ", ".join("%s (%d)" % u for u in unplaced.most_common(3)) or "none"))
                if column["other"] > OTHER_LIMIT:
                    notes.append("WARNING %s: %.1f %% in `other`; update %s_category in %s" % (
                        name, column["other"], op, os.path.relpath(__file__, REPO)))
                if args.top:
                    print(name)
                    print_top(found, args.top)
                    print()
            print("| | %s |\n|---|%s" % (" | ".join(names), "---:|" * len(names)))
            for row in table[0]:
                print("| %s | %s |" % (row, " | ".join("%.1f" % c[row] for c in table)))
            print("\n" + "\n".join(notes) + "\n", flush=True)


if __name__ == "__main__":
    main()
