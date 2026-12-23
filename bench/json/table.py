#!/usr/bin/env python3
"""Markdown tables from a run.py results JSON.

    python3 -I bench/json/table.py results.json [more.json ...]
    python3 -I bench/json/table.py --bars results.json [--baseline baseline.json]

Throughput per op (MB/s median, min-max over the reps), m31 against each
reference, the m31 parse cost split by stage, the projected floor of the
Value path (value_alloc + map_insert) against each reference, and the
book-list stages.

Given several results files, each one's m31 numbers become a column of its
own, `m31-<variant>` (or `m31-<tag>` for a run without a variant, such as the
baseline); the reference columns, split and meta come from the last file.

--bars checks one results file against the definition-of-done bars and
prints one PASS/FAIL row per bar and file; it exits 1 when any row fails.
A scalar run (meta variant `scalar`) is held to the scalar bars, any other
run to the parse and stringify bars. --baseline (default: baseline.json next
to the results file) is the m31 run the "no slower than before" bars compare
with. The bars, in MB/s medians:

  parse      on twitter, citm_catalog, catalog, booklist: the best m31 path
             (parse_traverse, or doc_parse_traverse once json.Doc exists)
             >= 0.8x the parse_traverse of at least 3 of simdjson, yyjson,
             rapidjson, serde_json, sonic-rs; m31 parse > serde_json parse.
             canada: m31 parse >= 0.8x serde_json parse.
  stringify  on the same 4 files: >= 0.8x of at least 3 of the 5 references
             and > serde_json; the book-list stringify stage <= 200 us; on
             all 5 files >= the baseline m31 stringify.
  scalar     on all 5 files: parse >= the baseline parse, stringify >= 0.9x
             the baseline stringify.
"""
import argparse, json, os, sys

BAR_FILES = ["twitter", "citm_catalog", "catalog", "booklist"]
ALL_FILES = ["twitter", "canada", "citm_catalog", "catalog", "booklist"]
BAR_REFS = ["simdjson", "yyjson", "rapidjson", "serde_json", "sonic-rs"]
M31_PARSE_OPS = ["parse_traverse", "doc_parse_traverse"]
BOOKLIST_STRINGIFY_US = 200

OP_TITLES = [("parse_str", "parse from str (m31 only: json.parse of a str)"),
             ("parse", "parse from bytes (m31: bytes.utf8 + json.parse)"),
             ("parse_traverse", "parse from bytes + checksum traversal"),
             ("stringify", "stringify from the DOM"),
             ("doc_parse_traverse", "json.Doc: parse from bytes + checksum traversal (m31 only)")]
STAGES = ["utf8", "parse_total", "byte_loop", "string_build", "number_parse", "value_alloc", "map_insert",
          "stages_sum", "floor"]


def fmt(v):
    return "%.0f" % v if v >= 100 else ("%.1f" % v if v >= 10 else "%.2f" % v)


def cell(ent):
    if not ent:
        return "-"
    return "%s (%s-%s)" % (fmt(ent["mbps_median"]), fmt(ent["mbps_min"]), fmt(ent["mbps_max"]))


def render(doc):
    m, res = doc["meta"], doc["results"]
    files = list(res)
    libs = list(next(iter(res.values()))["libs"])
    mine_cols = [l for l in libs if l == "m31" or l.startswith("m31-")]
    refs = [l for l in libs if l not in mine_cols]
    out = []
    w = out.append
    w("Host: %s, governor %s, taskset core %s; %s." % (m["cpu"], m["governor"], m["taskset_core"], m["os"]))
    w("Date %s; %d reps of ~%.1f s per (lib, file); load1 at start/each rep/end: %s." %
      (m["date"], m["reps"], m["budget_s"], ", ".join("%.2f" % x for x in m["load1"])))
    w("Versions: " + "; ".join([m["versions"].get("m31", "")] + m["versions"].get("refs", [])))
    w("Unit: " + m["unit"] + ". Cells are median (min-max) over the reps.")
    w("")
    for op, title in OP_TITLES:
        cols = [l for l in libs if any(op in res[f]["libs"][l] for f in files)]
        if not cols:
            continue
        w("### %s" % title)
        w("")
        w("| file | bytes | " + " | ".join(cols) + " |")
        w("|---|---:|" + "---:|" * len(cols))
        for f in files:
            w("| %s | %d | %s |" % (f, res[f]["bytes"], " | ".join(cell(res[f]["libs"][l].get(op)) for l in cols)))
        w("")
    for col in mine_cols:
        w("### %s as a fraction of each reference (median MB/s ratio; >1 means m31 is faster)" % col)
        w("")
        w("| file | op | " + " | ".join(refs) + " |")
        w("|---|---|" + "---:|" * len(refs))
        for f in files:
            mine = res[f]["libs"][col]
            for op in ("parse", "parse_traverse", "stringify"):
                row = []
                for r in refs:
                    theirs = res[f]["libs"][r].get(op)
                    row.append("%.3f" % (mine[op]["mbps_median"] / theirs["mbps_median"])
                               if theirs and op in mine else "-")
                w("| %s | %s | %s |" % (f, op, " | ".join(row)))
            if "doc_parse_traverse" in mine:
                row = []
                for r in refs:
                    theirs = res[f]["libs"][r].get("parse_traverse")
                    row.append("%.3f" % (mine["doc_parse_traverse"]["mbps_median"] / theirs["mbps_median"])
                               if theirs else "-")
                w("| %s | doc_parse_traverse | %s |" % (f, " | ".join(row)))
        w("")
    if mine_cols:
        w("Checksums (nodes ints floatbits strbytes) per file, identical across drivers:")
        w("")
        for f in files:
            sums = set(res[f]["checksum"].values())
            w("- %s: %s" % (f, " / ".join(sorted(sums)) + ("" if len(sums) == 1 else "  **MISMATCH**")))
        w("")
    split = doc.get("split") or {}
    if split:
        w("### m31 parse cost split (median us per stage; bench.m31 --split)")
        w("")
        w("| file | " + " | ".join(STAGES) + " |")
        w("|---|" + "---:|" * len(STAGES))
        for f, s in split.items():
            w("| %s | %s |" % (f, " | ".join(str(s.get(k, "-")) for k in STAGES)))
        w("")
        w("utf8 is bytes.utf8 alone, as a share of parse from bytes: " + "; ".join(
            "%s %.1f%%" % (f, 100.0 * s["utf8"] / max(1, s["utf8"] + s["parse_total"])) for f, s in split.items()))
        w("")
        w("### Projected Value-path floor (value_alloc + map_insert) against each reference's parse")
        w("")
        w("The floor is what building m31's Value tree costs even with free scanning, strings and "
          "numbers: the most any parser that returns a json.Value can reach. Ratio = floor MB/s / "
          "reference parse-from-bytes MB/s (simdjson-od: parse + traversal).")
        w("")
        w("| file | floor MB/s | " + " | ".join(refs) + " |")
        w("|---|---:|" + "---:|" * len(refs))
        for f, s in split.items():
            if f not in res or not s.get("floor"):
                continue
            floor = res[f]["bytes"] / s["floor"]
            row = []
            for r in refs:
                ent = res[f]["libs"][r].get("parse") or res[f]["libs"][r].get("parse_traverse")
                row.append("%s (%.2fx)" % (fmt(ent["mbps_median"]), floor / ent["mbps_median"]) if ent else "-")
            w("| %s | %s | %s |" % (f, fmt(floor), " | ".join(row)))
        w("")
    bl = doc.get("booklist") or {}
    if bl:
        w("### Book-list stages (bench.m31 --booklist, median us)")
        w("")
        w("| utf8 | parse | stringify |")
        w("|---:|---:|---:|")
        w("| %s | %s | %s |" % (bl.get("utf8"), bl.get("parse"), bl.get("stringify")))
        w("")
    booklists = doc.get("booklists") or {}
    if any(booklists.values()):
        w("### Book-list stages (bench.m31 --booklist, median us)")
        w("")
        w("| m31 | utf8 | parse | stringify |")
        w("|---|---:|---:|---:|")
        for col, bl in booklists.items():
            if bl:
                w("| %s | %s | %s | %s |" % (col, bl.get("utf8"), bl.get("parse"), bl.get("stringify")))
        w("")
    return "\n".join(out)


# ---- several results files ----------------------------------------------------

def label(doc, path):
    m = doc["meta"]
    return m.get("variant") or m.get("tag") or os.path.splitext(os.path.basename(path))[0]


def merge(docs):
    """One document whose m31 columns are `m31-<label>` per file, refs from the last."""
    paths = [p for p, _ in docs]
    last = docs[-1][1]
    out = {"meta": last["meta"], "results": {}, "split": last.get("split") or {}, "booklist": {}, "booklists": {}}
    cols, seen = [], set()
    for path, doc in docs:
        col = "m31-" + label(doc, path)
        while col in seen:
            col += "'"
        seen.add(col)
        cols.append(col)
        out["booklists"][col] = doc.get("booklist") or {}
    for f, ent in last["results"].items():
        libs = {}
        for col, (path, doc) in zip(cols, docs):
            if f in doc["results"] and "m31" in doc["results"][f]["libs"]:
                libs[col] = doc["results"][f]["libs"]["m31"]
            else:
                libs[col] = {}
        libs.update((l, v) for l, v in ent["libs"].items() if l != "m31")
        out["results"][f] = dict(ent, libs=libs)
    versions = dict(last["meta"].get("versions", {}))
    versions["m31"] = "; ".join("%s: %s" % (c, d["meta"].get("versions", {}).get("m31", p))
                                for c, (p, d) in zip(cols, docs))
    out["meta"] = dict(last["meta"], versions=versions)
    return out


# ---- the definition-of-done bars ----------------------------------------------

def rate(res, f, lib, op):
    ent = res.get(f, {}).get("libs", {}).get(lib, {}).get(op)
    return ent["mbps_median"] if ent else None


def bars(doc, base):
    """(name, file, ok, detail) per bar; ok is None when the bar cannot be judged."""
    res = doc["results"]
    bres = base["results"] if base else {}
    rows = []

    def of_refs(f, mine, op, factor):
        hits, parts = 0, []
        for r in BAR_REFS:
            theirs = rate(res, f, r, op)
            if theirs is None:
                parts.append("%s -" % r)
                continue
            hits += mine >= factor * theirs
            parts.append("%s %.2fx" % (r, mine / theirs))
        return hits, ", ".join(parts)

    def vs_base(name, f, op, factor):
        mine, before = rate(res, f, "m31", op), rate(bres, f, "m31", op)
        if mine is None or before is None:
            rows.append((name, f, None, "no %s numbers" % ("baseline" if mine is not None else "m31")))
        else:
            rows.append((name, f, mine >= factor * before, "%s %s vs baseline %s (%.2fx, need %.1fx)" %
                         (op, fmt(mine), fmt(before), mine / before, factor)))

    if doc["meta"].get("variant") == "scalar":
        for f in ALL_FILES:
            vs_base("scalar parse >= baseline", f, "parse", 1.0)
            vs_base("scalar stringify >= 0.9x baseline", f, "stringify", 0.9)
        return rows
    for f in BAR_FILES:
        paths = [(rate(res, f, "m31", op), op) for op in M31_PARSE_OPS if rate(res, f, "m31", op)]
        if not paths:
            rows.append(("parse >= 0.8x of 3/5 refs", f, None, "no m31 numbers"))
        else:
            best, op = max(paths)
            hits, detail = of_refs(f, best, "parse_traverse", 0.8)
            rows.append(("parse >= 0.8x of 3/5 refs", f, hits >= 3, "m31 %s %s: %s" % (op, fmt(best), detail)))
        mine, serde = rate(res, f, "m31", "parse"), rate(res, f, "serde_json", "parse")
        rows.append(("Value parse > serde_json", f, None if not (mine and serde) else mine > serde,
                     "%s vs %s" % (fmt(mine) if mine else "-", fmt(serde) if serde else "-")))
    mine, serde = rate(res, "canada", "m31", "parse"), rate(res, "canada", "serde_json", "parse")
    rows.append(("Value parse >= 0.8x serde_json", "canada", None if not (mine and serde) else mine >= 0.8 * serde,
                 "%.2fx" % (mine / serde) if mine and serde else "no numbers"))
    for f in BAR_FILES:
        mine = rate(res, f, "m31", "stringify")
        if mine is None:
            rows.append(("stringify >= 0.8x of 3/5 refs", f, None, "no m31 numbers"))
            continue
        hits, detail = of_refs(f, mine, "stringify", 0.8)
        rows.append(("stringify >= 0.8x of 3/5 refs", f, hits >= 3, "m31 %s: %s" % (fmt(mine), detail)))
        serde = rate(res, f, "serde_json", "stringify")
        rows.append(("stringify > serde_json", f, None if serde is None else mine > serde,
                     "%s vs %s" % (fmt(mine), fmt(serde) if serde else "-")))
    us = (doc.get("booklist") or {}).get("stringify")
    rows.append(("book-list stringify <= %d us" % BOOKLIST_STRINGIFY_US, "booklist",
                 None if us is None else us <= BOOKLIST_STRINGIFY_US, "%s us" % us))
    for f in ALL_FILES:
        vs_base("stringify >= baseline", f, "stringify", 1.0)
    return rows


def render_bars(rows):
    out = ["| verdict | bar | file | numbers |", "|---|---|---|---|"]
    for name, f, ok, detail in rows:
        out.append("| %s | %s | %s | %s |" % ({True: "PASS", False: "FAIL", None: "FAIL"}[ok], name, f, detail))
    failed = sum(1 for r in rows if r[2] is not True)
    out.append("")
    out.append("bars: %d of %d PASS" % (len(rows) - failed, len(rows)))
    return "\n".join(out), failed


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("results", nargs="*", help="run.py results JSON files")
    ap.add_argument("--bars", metavar="RESULTS", help="check RESULTS against the definition-of-done bars")
    ap.add_argument("--baseline", help="baseline results for --bars (default: baseline.json beside RESULTS)")
    a = ap.parse_args()
    if a.bars:
        if a.results:
            ap.error("--bars takes one results file")
        base_path = a.baseline or os.path.join(os.path.dirname(os.path.abspath(a.bars)), "baseline.json")
        base = json.load(open(base_path)) if os.path.exists(base_path) else None
        text, failed = render_bars(bars(json.load(open(a.bars)), base))
        print(text)
        return 1 if failed else 0
    if not a.results:
        ap.error("give one or more results files, or --bars RESULTS")
    docs = [(p, json.load(open(p))) for p in a.results]
    print(render(docs[0][1] if len(docs) == 1 else merge(docs)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
