#!/usr/bin/env python3
"""Markdown tables from a run.py results JSON.

    python3 -I bench/json/table.py results.json

Throughput per op (MB/s median, min-max over the reps), m31 against each
reference, the m31 parse cost split by stage, the projected floor of the
Value path (value_alloc + map_insert) against each reference, and the
book-list stages.
"""
import json, sys

OP_TITLES = [("parse_str", "parse from str (m31 only: json.parse of a str)"),
             ("parse", "parse from bytes (m31: bytes.utf8 + json.parse)"),
             ("parse_traverse", "parse from bytes + checksum traversal"),
             ("stringify", "stringify from the DOM")]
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
    refs = [l for l in libs if l != "m31"]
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
    if "m31" in libs:
        w("### m31 as a fraction of each reference (median MB/s ratio; >1 means m31 is faster)")
        w("")
        w("| file | op | " + " | ".join(refs) + " |")
        w("|---|---|" + "---:|" * len(refs))
        for f in files:
            mine = res[f]["libs"]["m31"]
            for op in ("parse", "parse_traverse", "stringify"):
                row = []
                for r in refs:
                    theirs = res[f]["libs"][r].get(op)
                    row.append("%.3f" % (mine[op]["mbps_median"] / theirs["mbps_median"]) if theirs else "-")
                w("| %s | %s | %s |" % (f, op, " | ".join(row)))
        w("")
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
    return "\n".join(out)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: table.py results.json")
    print(render(json.load(open(sys.argv[1]))))
