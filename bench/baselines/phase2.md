# Phase 2 baselines

Measured on 2026-12-31 on commit 6275f3d. Its compiler, library and runtime
are those of 00e12b4 (0.16.0). Host: i7-8750H, 12 CPUs, 15 GB RAM, `powersave`
governor. The owner's own programs (ComfyUI, hoard, neo_reader) were running.

**The host was slower than for the 0.16.0 release check.** The CPU was at
91 C and throttling: the throttle counter of core 2 rose by 6756 in the three
minutes of the second JSON run. Compare a milestone with these numbers by
running both revisions close together (`./dev parity-ab`), or by the ratio to
serde_json or the C twin, not by MB/s alone.

## JSON

`./dev json-bench --m31-root "$PWD" --variant simd --reps 7 --pin 2`,
median of 7. Load average during run 1: 1.2 to 1.9; during run 2: 1.1 to 1.9. Percentages are against the
0.16.0 release check (`final-simd.json`, 2026-12-23).

| parse, MB/s | twitter | canada | citm_catalog | catalog | booklist |
|---|---:|---:|---:|---:|---:|
| m31, 0.16.0 release check | 147 | 77 | 188 | 169 | 189 |
| m31, phase 2 base, run 1 | 135 (-8.6 %) | 72 (-6.2 %) | 180 (-4.1 %) | 157 (-7.3 %) | 171 (-9.9 %) |
| m31, phase 2 base, run 2 | 131 (-10.7 %) | 67 (-12.7 %) | 172 (-8.3 %) | 155 (-8.5 %) | 171 (-9.6 %) |
| serde_json, 0.16.0 release check | 178 | 141 | 373 | 289 | 320 |
| serde_json, phase 2 base, run 1 | 169 (-5.1 %) | 130 (-7.6 %) | 359 (-3.5 %) | 265 (-8.5 %) | 286 (-10.6 %) |
| serde_json, phase 2 base, run 2 | 159 (-10.5 %) | 130 (-8.0 %) | 350 (-6.1 %) | 268 (-7.5 %) | 284 (-11.3 %) |
| m31 / serde_json, 0.16.0 release check | 0.828 | 0.544 | 0.504 | 0.585 | 0.592 |
| m31 / serde_json, phase 2 base, run 1 | 0.798 | 0.552 | 0.501 | 0.593 | 0.597 |
| m31 / serde_json, phase 2 base, run 2 | 0.827 | 0.516 | 0.492 | 0.579 | 0.604 |

| stringify, MB/s | twitter | canada | citm_catalog | catalog | booklist |
|---|---:|---:|---:|---:|---:|
| m31, 0.16.0 release check | 167 | 82 | 253 | 309 | 373 |
| m31, phase 2 base, run 1 | 150 (-10.1 %) | 78 (-5.4 %) | 241 (-4.8 %) | 282 (-8.6 %) | 330 (-11.3 %) |
| m31, phase 2 base, run 2 | 150 (-10.3 %) | 76 (-7.7 %) | 231 (-8.5 %) | 280 (-9.2 %) | 333 (-10.7 %) |
| serde_json, 0.16.0 release check | 1005 | 419 | 1657 | 1132 | 930 |
| serde_json, phase 2 base, run 1 | 948 (-5.7 %) | 398 (-5.0 %) | 1553 (-6.3 %) | 1027 (-9.2 %) | 807 (-13.2 %) |
| serde_json, phase 2 base, run 2 | 894 (-11.1 %) | 381 (-9.1 %) | 1595 (-3.8 %) | 1050 (-7.2 %) | 887 (-4.6 %) |
| m31 / serde_json, 0.16.0 release check | 0.166 | 0.196 | 0.153 | 0.273 | 0.401 |
| m31 / serde_json, phase 2 base, run 1 | 0.158 | 0.195 | 0.155 | 0.275 | 0.409 |
| m31 / serde_json, phase 2 base, run 2 | 0.168 | 0.198 | 0.145 | 0.267 | 0.375 |

The aim was to be within 10 % of the release check. Run 1 misses it on
stringify for twitter and booklist, run 2 on those two and on parse for
twitter and canada. serde_json, the same binary as before, lost 4 to 13 %
too, so the host explains most of it; no A/B against the older compiler was
made. All seven drivers agree on every checksum. The full results are
`results/phase2-base-1.json` and `-2.json` in the M31_JSON_SCRATCH folder.

## JSON profile

`./dev json-profile all`, load average 1.2, share of CPU time in %.

Stringify:

| | twitter | canada | citm_catalog | catalog | booklist |
|---|---:|---:|---:|---:|---:|
| key sort | 23.8 | 0.0 | 3.7 | 6.8 | 0.5 |
| key lookup, key and value lists | 17.5 | 0.5 | 22.2 | 31.1 | 34.7 |
| allocation and free | 12.0 | 19.1 | 25.4 | 11.8 | 12.2 |
|   of it for key lists and sort | 4.3 | 0.0 | 4.6 | 5.8 | 5.8 |
| reference counting | 7.6 | 9.3 | 10.6 | 9.9 | 11.4 |
| number formatting | 2.1 | 51.6 | 11.6 | 9.2 | 1.3 |
| escape scan | 8.5 | 0.0 | 2.7 | 5.6 | 8.9 |
| output append | 14.0 | 3.5 | 9.3 | 13.7 | 17.3 |
| buffer growth (realloc) | 0.0 | 0.0 | 0.3 | 0.1 | 0.2 |
| final utf8 check and copy | 5.7 | 1.3 | 1.7 | 3.3 | 3.9 |
| stack probe | 1.6 | 3.0 | 0.8 | 0.9 | 1.0 |
| writer logic | 6.1 | 10.2 | 10.3 | 6.5 | 7.5 |
| other | 1.0 | 1.4 | 1.4 | 1.1 | 1.0 |

Parse (this loop also frees the old tree):

| | twitter | canada | citm_catalog | catalog | booklist |
|---|---:|---:|---:|---:|---:|
| allocation | 25.8 | 26.2 | 25.2 | 28.4 | 28.6 |
| freeing the old tree | 33.5 | 39.0 | 42.5 | 30.1 | 33.0 |
| map insert | 9.6 | 0.0 | 4.2 | 9.8 | 5.8 |
| reference counting | 3.4 | 2.6 | 3.1 | 3.3 | 3.7 |
| string build | 5.6 | 0.0 | 2.9 | 5.7 | 6.9 |
| numbers | 1.0 | 15.6 | 2.7 | 2.2 | 0.6 |
| structural index | 7.6 | 3.6 | 7.3 | 8.4 | 8.4 |
| list push | 3.0 | 3.0 | 2.9 | 3.1 | 3.5 |
| stack probe | 0.5 | 1.1 | 0.5 | 0.5 | 0.5 |
| value loop | 8.2 | 6.7 | 6.7 | 6.5 | 7.8 |
| other | 1.8 | 2.2 | 1.8 | 1.9 | 1.2 |

## Parity with C

m31/C, median of six `./dev parity-run -n 5 --all` runs. The thresholds in
`bench/parity/thresholds.txt` come from the same files.

| workload | median, 8c57bab | median, now | change | threshold before | threshold now |
|---|---:|---:|---:|---:|---:|
| bytescan | 2.585 | 1.457 | -43.6 % | 2.85 | 1.61 |
| dyncall | 1.731 | 1.716 | -0.9 % | 1.91 | 1.89 |
| fannkuch | 1.260 | 1.345 | +6.7 % | 1.39 | 1.48 |
| fib | 4.133 | 4.194 | +1.5 % | 4.55 | 4.62 |
| hashmap | 1.110 | 1.109 | -0.1 % | 1.23 | 1.31 |
| nbody | 1.616 | 1.609 | -0.4 % | 1.78 | 1.77 |
| resopt_opt_int | 0.710 | 0.724 | +2.0 % | 0.79 | 0.80 |
| resopt_opt_str | 8.675 | 1.053 | -87.9 % | 9.55 | 1.16 |
| resopt_res16 | 0.823 | 0.867 | +5.3 % | 0.91 | 0.96 |
| resopt_res32 | 0.679 | 0.680 | +0.1 % | 0.75 | 0.76 |
| sha256 | 2.223 | 2.124 | -4.5 % | 2.45 | 2.34 |
| spectral | 3.027 | 2.930 | -3.2 % | 3.34 | 3.25 |
| stdlib_format | 1.615 | 1.559 | -3.5 % | 1.78 | 1.72 |
| stdlib_math | 2.261 | 2.259 | -0.1 % | 2.49 | 2.49 |
| stdlib_text | 2.816 | 2.883 | +2.4 % | 3.10 | 3.18 |
| trees | 3.338 | 3.301 | -1.1 % | 3.68 | 3.77 |

Eight runs were made. Runs 3 and 4 are not used, because the load average
reached 5.3 and 5.0 during them. Their replacements, runs 7 and 8, peaked at
2.1 and 2.5; the other four at 1.3 to 1.6. With runs 3 and 4 instead of 7 and
8 the nbody threshold would be 1.96 instead of 1.77, and no other threshold
would move by more than 0.03. All eight files are in `bench/parity/results/`.

- `resopt_opt_str` was stale: 8.68 is now 1.05.
- `bytescan` was stale too: 2.59 is now 1.46.
- `fannkuch` is 6.7 % higher and `resopt_res16` 5.3 %. Both stayed below
  their old thresholds in the median; the cause was not looked for.

## Starvation

`./dev load --scenario starvation --rounds 9`, load average 2.0 at the start
and 2.9 at the end. `stall_max_ms` per round:

50.197, 50.012, 50.095, 0.467, 100.014, 50.157, 0.484, 0.454, 0.545

Median 50.0. Five of nine rounds miss the limit of 10 ms, so the scenario
FAILS on 0.16.0. Every long stall is a woken thread (`wake.max_ms`); a new
thread never waited more than 0.55 ms. The stalls are one or two 50 ms
computations long. Milestone P1 is meant to fix this.
