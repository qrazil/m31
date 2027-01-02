# Corpus numbers

What each directory is for is in the main README ("corpus/twin/" and the
paragraphs after it). This file says which number a new case gets.

A case is `<number>-<what-it-shows>.m31` with its `.err`, `.trap` or `.out`
beside it. The milestones of phase 2 are built in parallel, so each has its
own block of numbers. The block holds for `errors/`, `traps/` and every
other numbered directory (`core/`, `twin/`, `lint/`). Numbers up to 1599 were
in use or left open before phase 2; do not fill their gaps in phase 2.

| milestone | numbers | | milestone | numbers |
|---|---|---|---|---|
| H1 one-word header | 1600-1619 | | L1a loop check, off | 1920-1939 |
| H2 typed freeing | 1620-1639 | | L1b standard library and tests | 1940-1959 |
| H3 allocator, small classes | 1640-1659 | | L1c m3 | 1960-1979 |
| H4 allocator, large and middle | 1660-1679 | | L1d grove, neo_reader | 1980-1999 |
| C1 deep `const` | 1680-1699 | | L1e loop error on | 2000-2019 |
| C2 const interface calls | 1700-1719 | | J1 ordered objects | 2020-2039 |
| C3 safety facts, `-v` | 1720-1739 | | J2-J4 tree in an arena, writer, cursor | 2040-2059 |
| C4 small lowerings | 1740-1759 | | J3 writer | 2060-2079 |
| C5 stack probes | 1760-1779 | | J4 cursor | 2080-2099 |
| V1 `str` pieces | 1780-1799 | | N1 numbers | 2100-2119 |
| V2 `bytes` and list pieces | 1800-1819 | | P1 scheduler | 2120-2139 |
| S1 `stack()` in one function | 1820-1839 | | A1 maths | 2140-2159 |
| S2 `stack()` across the program | 1840-1859 | | G0 free the name `stack` | 2160-2179 |
| F1 `FlatList` | 1860-1879 | | G1 migration of lib and tools | 2180-2199 |
| F2 flat `Array` | 1880-1899 | | T1 fixes from the joint test | 2200-2239 |
| M1 `OrderedMap` | 1900-1909 | | | |
| M2 `SortedMap` | 1910-1919 | | R1 arena | 2240-2279 |
| S2 more errors | 2280-2299 | | K1 loops over maps | 2300-2319 |
| K2 changes through loop variables | 2320-2339 | | | |

A milestone that runs out takes the next free twenty from 2340 and adds a row
here in the same commit.
