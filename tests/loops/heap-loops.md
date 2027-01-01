# Our own programs that build a loop type on the heap

Found with `m31c -loops` on 2027-01-01, for milestone L1e: it turns the error
on, and each of these then needs an arena, another shape, or a place among the
error cases. The library itself builds none but `json.Value` (`library.m31`
keeps it so).

49 programs, 47 of them corpus cases: 31 in `corpus/core`, 16 in
`corpus/traps`. Programs that only have `json.Value` are not counted; milestone
J2 moves that type into an arena.

## About freeing on the heap

The loop is what they test: chains that free without recursion, the order of
destructors, a destructor that reaches its holder. In an arena the order and
the time are others, so an arena version is a new test, not this one.

- `core/` 829, 979, 980, 1006, 1150, 1151, 1152, 1153, 1154, 1620, 1621
- `traps/` 770

979, 1006 and 1621 test the release queue of `rt.c`, which L1e removes. What
stays true of 1621, deep graphs of types that are in no loop, needs a case of
its own.

## About a callback that changes what is being searched or sorted

`cmp`, `eq`, `hash` or `to_str` reaches the collection through a field of the
element. Without that link the callback cannot get at it, so most of them
either move into an arena or say that the error is now at compile time.

- `core/` 824, 828, 1000, 1002, 1903
- `traps/` 984, 985, 986, 1010, 1011, 1012, 1013, 1014, 1015, 1904

## About a leaked circle

A circle on the heap is what they need. They become error cases, and the heap
watch needs another leak, or none, to report.

- `core/` 1401
- `traps/` 768, 1402, 1403, 1404

## About arenas, with one object of the group on the heap on purpose

- `core/` 2248, 2272, 2273: `make` in front of the construction on the heap,
  or a type of its own
- `traps/` 2251 (`made on the heap`): can no longer be written; an error case

## A tree or a nested type as plain data

Nothing about the loop matters, so `make` does.

- `core/` 500, 1293, 1315, 1601, 1602, 1603, 1604, 1622, 1683, 1686, 1902
- `bench/trees/trees.m31`, `bench/parity/workloads/trees/main.m31`: an arena,
  as the plan says; `records` measures the heap from then on. Their C, Go and
  Python twins keep `malloc`, and the thresholds change.
