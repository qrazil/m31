# JSON baseline: m31 at 145cf9b against the references

Made by `bench/json/run.py --m31-rev 145cf9b --reps 7 --pin 2` (idle-gated, under
the host's heavy-job wrapper); the full numbers, every rep included, are in the
run's results JSON (scratch `results/baseline.json`, not committed). The corpus is
nativejson-benchmark's twitter, canada and citm_catalog (478d572) plus two private
neo_reader documents: catalog (a library catalog) and booklist (the GET /api/books
body). All drivers produce the same checksum on every file (`run.py --check`), and
every driver's output equals the pre-change m31 output by value (`run.py --verify`).

What it says, in short:

- m31 parses from bytes at 29-77 MB/s: 0.03-0.04x simdjson, 0.04-0.11x yyjson,
  0.05-0.06x sonic-rs, 0.14-0.22x RapidJSON and 0.19-0.34x serde_json.
- m31 stringifies at 25-380 MB/s: 0.04-0.28x yyjson; booklist is the closest,
  at 0.78x RapidJSON and 0.40x serde_json.
- The byte-at-a-time scan (`byte_loop`, about 300 MB/s) and string building
  together are 48-61% of parse time on the text-heavy files. On canada,
  number parsing (39%) and the Value nodes (16%) dominate.
- `bytes.utf8` alone is 3-8% of parse-from-bytes, at about 1 GB/s. A SIMD
  UTF-8 check would save at most that share.
- The Value-path floor (Value alloc + Map insert, everything else free) is
  184-471 MB/s. That beats serde_json::Value on every file except citm_catalog
  (0.74x) and beats RapidJSON on canada, catalog and booklist. It reaches only
  0.13-0.44x of simdjson, yyjson and sonic-rs, so the gap to those needs the
  lazy/tape `json.Doc` path (J8) as well as a faster `Value` build.
- Book-list stages: utf8 149 us, parse 2099 us, stringify 401 us.

The stage split replays parse's work as separate stages over spans an untimed
pre-pass found (see `bench.m31`). `stages_sum` falls short of `parse_total`: the
rest is the parser's own bookkeeping (Frames, Result wrapping, per-byte bounds
checks inside the real loop). `floor` is `value_alloc + map_insert`.

The host CPU frequency governor is `powersave` (not changed for the run), so
absolute numbers move with turbo; compare runs made the same way.

Host: Intel(R) Core(TM) i7-8750H CPU @ 2.20GHz, governor powersave, taskset core 2; Linux-6.14.5-100.fc40.x86_64-x86_64-with-glibc2.39.
Date 2026-12-13 01:58:28; 7 reps of ~1.0 s per (lib, file); load1 at start/each rep/end: 1.76, 1.76, 1.77, 1.64, 1.47, 1.34, 1.17, 1.23, 1.30.
Versions: m31c 0.14.2 (145cf9b) /home/nox/homelab/repo-extractions/.scratch/json/base; simdjson v5.4.1 e1aec421bdbb6c0c177ba2c7c8ebb353faa11f5b; yyjson 0.13.0 6447536015f3d600f3d65323b10976103b337ca7; rapidjson master 297637bc0a0f00dc504dbc1a47ebdaa577f8ae19; serde_json crates.io 1.0.157; sonic-rs crates.io 0.5.12; cc gcc (GCC) 14.2.1 20240912 (Red Hat 14.2.1-3); cxx g++ (GCC) 14.2.1 20240912 (Red Hat 14.2.1-3); rustc 1.97.1 (8bab26f4f 2026-07-14)
Unit: MB/s = 10^6 bytes per second of the per-process median iteration. Cells are median (min-max) over the reps.

### parse from str (m31 only: json.parse of a str)

| file | bytes | m31 |
|---|---:|---:|
| twitter | 631514 | 68.2 (66.1-69.5) |
| canada | 2251051 | 30.3 (28.2-31.4) |
| citm_catalog | 1727204 | 83.0 (81.3-84.4) |
| catalog | 140593 | 74.3 (72.0-76.9) |
| booklist | 154174 | 76.3 (73.3-77.7) |

### parse from bytes (m31: bytes.utf8 + json.parse)

| file | bytes | m31 | simdjson | yyjson | rapidjson | serde_json | sonic-rs |
|---|---:|---:|---:|---:|---:|---:|---:|
| twitter | 631514 | 63.2 (61.4-64.3) | 2019 (2001-2047) | 725 (717-738) | 338 (336-346) | 185 (183-189) | 1010 (1000-1024) |
| canada | 2251051 | 29.3 (27.4-30.4) | 676 (672-680) | 663 (660-673) | 177 (175-178) | 146 (145-147) | 611 (597-615) |
| citm_catalog | 1727204 | 76.6 (75.3-77.6) | 2226 (2218-2249) | 685 (679-697) | 546 (538-564) | 394 (382-397) | 1391 (1375-1402) |
| catalog | 140593 | 68.9 (67.1-71.1) | 2240 (2236-2261) | 1117 (1114-1133) | 357 (352-358) | 301 (293-304) | 1421 (1415-1422) |
| booklist | 154174 | 71.0 (68.0-72.1) | 2701 (2688-2712) | 1125 (1118-1143) | 323 (319-324) | 333 (329-333) | 1411 (1381-1451) |

### parse from bytes + checksum traversal

| file | bytes | m31 | simdjson | simdjson-od | yyjson | rapidjson | serde_json | sonic-rs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| twitter | 631514 | 58.4 (56.6-59.7) | 1576 (1553-1587) | 1668 (1651-1675) | 682 (674-695) | 324 (322-331) | 179 (178-184) | 744 (740-762) |
| canada | 2251051 | 27.6 (25.8-28.7) | 507 (498-511) | 586 (580-591) | 550 (545-559) | 164 (163-167) | 137 (136-140) | 302 (290-314) |
| citm_catalog | 1727204 | 66.8 (65.8-68.0) | 1659 (1648-1667) | 1879 (1858-1898) | 641 (637-653) | 513 (508-530) | 358 (349-362) | 927 (900-945) |
| catalog | 140593 | 63.5 (61.9-65.6) | 1777 (1773-1782) | 1960 (1918-1974) | 1037 (1035-1052) | 344 (339-345) | 292 (283-294) | 977 (971-987) |
| booklist | 154174 | 65.7 (63.0-66.4) | 2065 (2055-2074) | 2070 (2056-2123) | 1042 (1037-1060) | 313 (308-313) | 319 (315-319) | 897 (891-903) |

### stringify from the DOM

| file | bytes | m31 | simdjson | yyjson | rapidjson | serde_json | sonic-rs |
|---|---:|---:|---:|---:|---:|---:|---:|
| twitter | 631514 | 103 (98.4-105) | 811 (800-822) | 1468 (1453-1489) | 539 (536-543) | 1048 (1029-1064) | 1578 (1554-1598) |
| canada | 2251051 | 25.0 (24.0-25.8) | 365 (361-370) | 661 (634-671) | 199 (197-206) | 435 (415-455) | 539 (493-557) |
| citm_catalog | 1727204 | 165 (157-167) | 1590 (1549-1615) | 3051 (2982-3080) | 1518 (1476-1563) | 1719 (1632-1806) | 2061 (1935-2125) |
| catalog | 140593 | 294 (280-299) | 1046 (1044-1051) | 1456 (1451-1467) | 554 (552-555) | 1170 (1155-1173) | 1763 (1742-1770) |
| booklist | 154174 | 380 (376-385) | 718 (711-724) | 1341 (1329-1348) | 485 (479-487) | 955 (946-965) | 1042 (1036-1044) |

### m31 as a fraction of each reference (median MB/s ratio; >1 means m31 is faster)

| file | op | simdjson | simdjson-od | yyjson | rapidjson | serde_json | sonic-rs |
|---|---|---:|---:|---:|---:|---:|---:|
| twitter | parse | 0.031 | - | 0.087 | 0.187 | 0.341 | 0.063 |
| twitter | parse_traverse | 0.037 | 0.035 | 0.086 | 0.181 | 0.326 | 0.078 |
| twitter | stringify | 0.127 | - | 0.070 | 0.190 | 0.098 | 0.065 |
| canada | parse | 0.043 | - | 0.044 | 0.166 | 0.201 | 0.048 |
| canada | parse_traverse | 0.054 | 0.047 | 0.050 | 0.168 | 0.201 | 0.091 |
| canada | stringify | 0.068 | - | 0.038 | 0.126 | 0.057 | 0.046 |
| citm_catalog | parse | 0.034 | - | 0.112 | 0.140 | 0.194 | 0.055 |
| citm_catalog | parse_traverse | 0.040 | 0.036 | 0.104 | 0.130 | 0.187 | 0.072 |
| citm_catalog | stringify | 0.104 | - | 0.054 | 0.109 | 0.096 | 0.080 |
| catalog | parse | 0.031 | - | 0.062 | 0.193 | 0.229 | 0.048 |
| catalog | parse_traverse | 0.036 | 0.032 | 0.061 | 0.185 | 0.218 | 0.065 |
| catalog | stringify | 0.281 | - | 0.202 | 0.531 | 0.251 | 0.167 |
| booklist | parse | 0.026 | - | 0.063 | 0.220 | 0.213 | 0.050 |
| booklist | parse_traverse | 0.032 | 0.032 | 0.063 | 0.210 | 0.206 | 0.073 |
| booklist | stringify | 0.529 | - | 0.283 | 0.783 | 0.398 | 0.365 |

Checksums (nodes ints floatbits strbytes) per file, identical across drivers:

- twitter: 13914 7152497860071742023 4590933431344464658 367917
- canada: 167179 -3257 2269686247970567928 90
- citm_catalog: 37778 341051379245698 0 221379
- catalog: 2701 7996627914588983746 0 95156
- booklist: 3187 7781 -4602678819172646912 133970

### m31 parse cost split (median us per stage; bench.m31 --split)

| file | utf8 | parse_total | byte_loop | string_build | number_parse | value_alloc | map_insert | stages_sum | floor |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| twitter | 732 | 9136 | 2540 | 2637 | 97 | 1070 | 843 | 7329 | 1983 |
| canada | 2272 | 76353 | 7674 | 2 | 29855 | 12218 | 2 | 50245 | 12220 |
| citm_catalog | 1764 | 21126 | 6621 | 3497 | 689 | 3579 | 2394 | 17013 | 5922 |
| catalog | 137 | 1833 | 503 | 550 | 32 | 172 | 167 | 1510 | 343 |
| booklist | 155 | 1998 | 564 | 649 | 8 | 184 | 141 | 1637 | 327 |

utf8 is bytes.utf8 alone, as a share of parse from bytes: twitter 7.4%; canada 2.9%; citm_catalog 7.7%; catalog 7.0%; booklist 7.2%

### Projected Value-path floor (value_alloc + map_insert) against each reference's parse

The floor is what building m31's Value tree costs even with free scanning, strings and numbers: the most any parser that returns a json.Value can reach. Ratio = floor MB/s / reference parse-from-bytes MB/s (simdjson-od: parse + traversal).

| file | floor MB/s | simdjson | simdjson-od | yyjson | rapidjson | serde_json | sonic-rs |
|---|---:|---:|---:|---:|---:|---:|---:|
| twitter | 318 | 2019 (0.16x) | 1668 (0.19x) | 725 (0.44x) | 338 (0.94x) | 185 (1.72x) | 1010 (0.32x) |
| canada | 184 | 676 (0.27x) | 586 (0.31x) | 663 (0.28x) | 177 (1.04x) | 146 (1.27x) | 611 (0.30x) |
| citm_catalog | 292 | 2226 (0.13x) | 1879 (0.16x) | 685 (0.43x) | 546 (0.53x) | 394 (0.74x) | 1391 (0.21x) |
| catalog | 410 | 2240 (0.18x) | 1960 (0.21x) | 1117 (0.37x) | 357 (1.15x) | 301 (1.36x) | 1421 (0.29x) |
| booklist | 471 | 2701 (0.17x) | 2070 (0.23x) | 1125 (0.42x) | 323 (1.46x) | 333 (1.42x) | 1411 (0.33x) |

### Book-list stages (bench.m31 --booklist, median us)

| utf8 | parse | stringify |
|---:|---:|---:|
| 149 | 2099 | 401 |

