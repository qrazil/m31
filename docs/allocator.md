# The allocator

`runtime/alloc.c` and `alloc.h`. It serves the memory of a program's values:
counted objects, channels, and the buffers of List, Map, bytes and Chan. What
the scheduler, the reactor, heap watch or C code outside the runtime
allocates comes from glibc (the C library): `malloc` itself is not replaced.

## Design

| block size | classes | where a block lives |
|---|---|---|
| 1 to 256 bytes | 32, one for every 8 bytes | pages of 4 KB |
| 257 bytes to 32 KB | 14: 384, 512, 768, 1024 and so on | pages of 64 KB |
| larger | none | a mapping of its own |

- **A page holds blocks of one class.** Its record is its first 64 bytes, and
  a block finds it by clearing the low bits of its address, so a block has no
  header of its own. A page is cut into blocks up to 4 KB at a time.
- **One heap per OS thread**, in practice per carrier: for each class the
  pages with free blocks, and spare pages. An allocation takes the first free
  block of the class's first page; nothing in it is atomic.
- **A block freed on another thread** goes on its page's atomic `returned`
  list. The heap that owns the page takes such blocks back each time one of
  its classes uses up a page.
- **Empty pages** become spare pages, which any class of that page size may
  take. Each class keeps its first page even when it is empty.
- **Memory from the system** comes in blocks of 2 MB. Their pages are first
  touched when a class takes them. (Where transparent huge pages are set to
  `always`, the kernel may back the whole 2 MB at the first touch.)
- **Memory goes back** when a heap has more than 1 MB of spare pages: it
  gives pages back with `madvise` until 768 KB are left, and uses their
  addresses again later. With the first page each class keeps, a heap
  without live blocks holds at most 2 MB, and 4 KB for every 510 pages it
  gave back.
- **A large block** is mapped when it is made and unmapped when it is freed.
  On Linux it grows with `mremap`, which moves its pages and copies nothing.

A heap acts only when its own thread does. When other carriers free the
blocks of a carrier that sleeps, that memory stays with its heap until the
carrier runs again and uses up a page.

### Who frees what

A pointer does not show which allocator it came from, so the code that frees
has to know.

| memory | how the free knows |
|---|---|
| a counted object, a channel | the low 8 bits of `spare` in its header (`RC_SPARE_SOURCE`): 1 small, 2 middle, 3 large, 0 glibc's (`obj_new`, `obj_free` in `rt.c`); the other bits are not the allocator's |
| the buffer of a List, Map, bytes or Chan | its capacity gives the size (`rt_buf_free`, `rt_buf_resize`) |
| everything else | always glibc's `malloc` and `free` |

The size of a large block is also in the 64 bytes before it. An object in an
arena uses `spare` for something else, and is never freed on its own.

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
each sanitizer. On Linux it also checks that a heap holds no more than 2 MB
after a spike, with blocks freed on their own thread and on another, and that
doubling a large buffer does not touch its bytes. `gates.sh` runs it.

## Numbers

Measured 2027-01-01 on an i7-8750H, gcc -O2, pinned to one core, the builds
run in turn.

ns per object, one allocation and one free together, through `rt_alloc` and
`rc_free` (`./dev alloc-bench`, median of 7):

| case | own | glibc | own / glibc |
|---|---|---|---|
| 24 bytes, freed at once | 5.7 | 17.7 | 0.32 |
| 1000 bytes, freed at once | 10.4 | 16.3 | 0.64 |
| 64 KB, every page written, freed at once | 37132 | 67.8 | 547 |
| 1000 of 24 bytes, then freed | 6.6 | 23.4 | 0.28 |
| 1 000 000 of 24 bytes, then freed | 22.0 | 26.5 | 0.83 |
| 100 000 live of 16 to 256 bytes, one at random replaced | 93.8 | 77.3 | 1.21 |
| made on one thread, freed on another | 29.1 | 93.7 | 0.31 |

mimalloc was not installed and is not compared.

Whole programs from `bench/parity/workloads`, median user and system time of
11 rounds, in seconds. "Small only" is the step before, which had the small
classes, left larger blocks to glibc and gave nothing back. "Keeps" is the
allocator as it is, with the return of spare pages switched off.

| program | glibc | small only | now | keeps | C twin | now / C |
|---|---|---|---|---|---|---|
| records | 1.981 | 0.409 | 0.842 | 0.507 | 1.309 | 0.64 |
| trees | 0.685 | 0.284 | 0.432 | 0.308 | 0.359 | 1.20 |
| hashmap | 0.884 | 0.887 | 1.111 | | 0.786 | 1.41 |
| stdlib_text | 2.418 | 1.685 | 1.692 | | 1.193 | 1.42 |
| stdlib_format | 1.158 | 0.837 | 0.857 | | 1.135 | 0.76 |

### What giving memory back costs

`records` and `trees` became slower than with the small classes alone, which
was not the aim. The cause is page faults: memory that went back to the
system is faulted in, and cleared, when it is used again.

- **Spare pages.** `records` frees 40 MB between its rounds and `trees` about
  10 MB, and both then ask for it again. Returning it takes `records` from
  49 000 page faults to 196 000, and `trees` from 3 000 to 56 000.
- **Large blocks.** Each is a new mapping, where glibc soon keeps blocks of
  a size the program has freed before. `hashmap` goes from 51 000 faults to
  198 000 with its tables, and a program that often makes and drops buffers
  a little above 32 KB pays the most (the 64 KB case above).

So of the C twin's time `records` takes 0.64 when memory goes back, and 0.39
when it is kept. glibc gives memory back in the C twin too; told to keep it
(`MALLOC_TRIM_THRESHOLD_` and `MALLOC_MMAP_THRESHOLD_`), the twin takes
0.968 s, and "keeps" is 0.52 of that.

### The `records` workload was changed

Its loop first read `const Record record = records[index];`. For an object
that can change, `const` takes a snapshot, which is a copy, so m31 made two
million objects a round where the C twin made one million, and took 4.14
times the twin's time. It is now a plain local, `Record record =
records[index];`, which does what the C twin does. The numbers here are all
with the plain local; they say nothing about the cost of `const`.
