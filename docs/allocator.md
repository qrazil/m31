# The allocator for small blocks

`runtime/alloc.c` and `alloc.h`. It serves blocks of up to 256 bytes: counted
objects, channels, and the buffers of List, Map, bytes and Chan. Larger
blocks come from glibc (the C library) until the next step adds them. So does
everything the scheduler, the reactor, heap watch or C code outside the
runtime allocates: `malloc` itself is not replaced.

## Design

- **32 size classes**, one for every 8 bytes.
- **Pages of 4 KB.** A page holds blocks of one class. Its record is its first
  64 bytes, and a block finds it by clearing the low 12 bits of its address,
  so a block has no header of its own.
- **One heap per OS thread**, in practice per carrier: for each class the
  pages with free blocks, and a list of spare pages. An allocation takes the
  first free block of the class's first page; nothing in it is atomic.
- **A block freed on another thread** goes on its page's atomic `returned`
  list. The heap that owns the page takes such blocks back when a class has
  no free block left, before it takes a new page.
- **Empty pages** go to the heap's spare list, and any class may take them.
  Each class keeps its first page even when it is empty.
- **Memory from the system** comes in blocks of 2 MB. Their pages are first
  touched when a class takes them. Nothing is given back yet. (Where
  transparent huge pages are set to `always`, the kernel may back the whole
  2 MB at the first touch.)

### Who frees what

A pointer does not show which allocator it came from, so the code that frees
has to know.

| memory | how the free knows |
|---|---|
| a counted object, a channel | the low 8 bits of `spare` in its header (`RC_SPARE_SOURCE`): 1 is ours, 0 is glibc's (`obj_new`, `obj_free` in `rt.c`) |
| the buffer of a List, Map, bytes or Chan | its capacity gives the size (`rt_buf_free`, `rt_buf_resize`) |
| everything else | always glibc's `malloc` and `free` |

An object in an arena uses `spare` for something else, and is never freed on
its own.

### Threads

- A green thread may continue on another carrier after a park. No function
  that reads the thread's heap parks or calls the program, and none is
  inlined into one that does, so a heap is never held across a park.
- A C call that blocks runs on its carrier and uses the carrier's heap.
- The monitor and the reactor thread allocate no objects. Any thread that
  does gets a heap with its first allocation. A thread that only frees needs
  none.
- The heap of a thread that ends goes to the next thread that needs one.

## The switch

`-DRT_ALLOC_GLIBC=1` for the runtime, or `./build.sh --alloc=glibc`, leaves
every allocation to glibc. Under AddressSanitizer that is the default: its own
`malloc` poisons freed memory, and a free list would hide a use after free.
`-DRT_ALLOC_GLIBC=0` forces our allocator there. A ThreadSanitizer build uses
our allocator.

## Unused memory

`m31c -heapwatch` prints how much of the held memory is in no live block, and
with `--all` for each size class (`docs/heap-watch.md`). The heaps count this
only in a heap watch build.

## Tests

`runtime/tests/alloc_test.sh [STEPS]` runs random allocations, frees and
resizes against a shadow table, on one thread and on eight, plain and under
each sanitizer. `gates.sh` runs it.

## Numbers

Measured 2027-01-01 on an i7-8750H, gcc -O2, pinned to one core, the builds
run in turn.

ns per object, one allocation and one free together, through `rt_alloc` and
`rc_free` (`./dev alloc-bench`, median of 7):

| case | own | glibc | own / glibc |
|---|---|---|---|
| 24 bytes, freed at once | 5.4 | 17.9 | 0.30 |
| 1000 of 24 bytes, then freed | 5.9 | 23.3 | 0.26 |
| 1 000 000 of 24 bytes, then freed | 8.5 | 25.9 | 0.33 |
| 100 000 live of 16 to 256 bytes, one at random replaced | 63.7 | 64.0 | 0.99 |
| made on one thread, freed on another | 15.4 | 90.9 | 0.17 |

The random case is cache misses with either allocator: ours reads the page's
record where glibc reads the block's neighbour. mimalloc was not installed
and is not compared.

Whole programs from `bench/parity/workloads`, median user and system time of
11 rounds, before (everything from glibc) and after:

| program | before, s | after, s | C twin, s | after / before | after / C |
|---|---|---|---|---|---|
| records | 1.922 | 0.393 | 1.267 | 0.20 | 0.31 |
| trees | 0.724 | 0.301 | 0.393 | 0.42 | 0.77 |
| stdlib_text | 2.346 | 1.709 | 1.236 | 0.73 | 1.38 |
| stdlib_format | 1.165 | 0.867 | 1.156 | 0.74 | 0.75 |
| hashmap | 0.876 | 0.875 | 0.778 | 1.00 | 1.13 |

`records` frees everything between its rounds. glibc gives that memory back
to the system and faults it in again, and our allocator keeps it, for now.
That is about 0.3 s of the C twin's time; told to keep it
(`MALLOC_TRIM_THRESHOLD_`), the twin took 0.9 to 1.1 s.
