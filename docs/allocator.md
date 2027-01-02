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
  list. The heap that owns the page takes such blocks back when one of its
  classes has no page left, and when its carrier is idle.
- **Empty pages** become spare pages, which any class of that page size may
  take. Each class keeps its first page even when it is empty.
- **Memory from the system** comes in blocks of 2 MB. Their pages are first
  touched when a class takes them. (Where transparent huge pages are set to
  `always`, the kernel may back the whole 2 MB at the first touch.)
- **Memory goes back** when a heap has more than 1 MB of spare pages: pages
  that no class took for a while are given back with `madvise`, 1 MB at a
  time, and their addresses are used again later. With the first page each
  class keeps, a heap without live blocks then holds at most 2 MB, and 4 KB
  for every 510 pages it gave back.
- **A large block** is a mapping. A freed one stays in the heap of the thread
  that freed it, 16 MB of them at most, for the next block it fits, and is
  unmapped by the same rule as the spare pages. So a block above 16 MB is
  always unmapped at once. A block that grows moves into a kept one if one
  fits, which costs a copy and no page faults. If none does, it grows with
  `mremap` on Linux, which moves its pages and copies nothing.
- **The chunks of arenas** are blocks like any other. An arena that ends leaves
  its chunks in the heap: those up to 32 KB in pages, larger ones among the
  large blocks, which have room for an arena of 16 MB. The next arena
  takes them from there, and they go back by the same rule.

### When memory goes back

`M31_MEMORY_RETURN_MS` is the time in milliseconds, 1000 unless it is set. Set
where `m31c -emit-c` runs, it is written into the program as its default. Set
where the program starts, it wins. Both refuse a value that is not a whole
number from 0 to 4294967295; an empty one counts as not set.

A heap does not know when each page was last used. It has a tick twice in that
time, and at a tick it gives back what it did not use since the one before. So
with a time of T:

- nothing goes back before it was unused for T/2;
- at T it is due, with the default after 0.5 to 1 s;
- then 1 MB goes back at a time. An idle carrier does that every 5 ms, so 80
  MB take 0.4 s more. A busy one does it each time another page becomes spare.

With 0 there is no wait: a heap gives pages back as soon as it has more than
1 MB of them, and a large block is unmapped when it is freed.

Each heap gives back its own memory, so none of this needs a lock. It looks at
the clock when a page becomes spare or a large block is freed. An idle carrier
wakes every 5 ms to look for work, and does the same then (`rt_mem_idle`). A
carrier that computes for long, or waits in a C call that does not park,
gives nothing back until it frees a page or has nothing to run.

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
each sanitizer, and checks the setting. On Linux it also checks that a heap
holds no more than 2 MB after a spike, with the default time and with 0, with blocks freed on their own thread and on another, and that
doubling a large buffer does not touch its bytes. `gates.sh` runs it.

## Numbers

Measured 2027-01-01 on an i7-8750H, gcc -O2, pinned to one core, the builds
run in turn.

"At once" is the same allocator when it gives spare pages back as soon as a
heap has more than 1 MB of them and keeps no large block. "Small only" has the
small classes alone, leaves larger blocks to glibc and gives nothing back.

ns per object, one allocation and one free together, through `rt_alloc` and
`rc_free` (`./dev alloc-bench`, median of 7):

| case | now | at once | small only | glibc |
|---|---|---|---|---|
| 24 bytes, freed at once | 5.5 | 5.8 | 5.2 | 18.0 |
| 1000 bytes, freed at once | 9.2 | 8.7 | 17.3 | 16.4 |
| 64 KB, every page written, freed at once | 52.0 | 36599 | 59.8 | 61.0 |
| 1000 of 24 bytes, then freed | 6.3 | 6.2 | 5.4 | 23.4 |
| 1 000 000 of 24 bytes, then freed | 8.4 | 21.3 | 8.0 | 25.6 |
| 100 000 live of 16 to 256 bytes, one at random replaced | 72.7 | 74.6 | 71.9 | 76.9 |
| made on one thread, freed on another | 16.3 | 29.1 | 15.1 | 89.8 |

mimalloc was not installed and is not compared.

Whole programs from `bench/parity/workloads`, median user and system time of
11 rounds, in seconds:

| program | now | at once | small only | C twin | now / C |
|---|---|---|---|---|---|
| records | 0.520 | 0.827 | 0.423 | 1.349 | 0.39 |
| trees | 0.349 | 0.490 | 0.337 | 0.418 | 0.83 |
| hashmap | 1.102 | 1.104 | 0.875 | 0.766 | 1.44 |
| stdlib_text | 1.693 | 1.679 | 1.693 | 1.150 | 1.47 |

What separates the columns is page faults: memory that went back is faulted
in, and cleared, when it is used again. `hashmap` still has 193 000 where
"small only" has 50 000, because its tables are larger than the large blocks a
heap keeps. Keeping 64 MB of them instead of 4 MB took it to 0.97 s, with 78
MB of memory at the peak instead of 45.

glibc gives memory back in the C twins too. Told to keep it
(`MALLOC_TRIM_THRESHOLD_` and `MALLOC_MMAP_THRESHOLD_`), the twin of `records`
took 0.97 s.

Resident memory of a program that builds two million records, drops them, and
then sleeps (idle) or goes on building small lists (busy):

| | peak | 0.1 s after | 1 s | 1.5 s | 2 s |
|---|---|---|---|---|---|
| idle | 83 MB | 68 MB | 67 MB | 7 MB | 7 MB |
| busy | 83 MB | 68 MB | 62 MB | 7 MB | 7 MB |

### The `records` workload was changed

Its loop first read `const Record record = records[index];`. For an object
that can change, `const` then took a snapshot, a copy, so m31 made two
million objects a round where the C twin made one million, and took 4.14
times the twin's time. It is now a plain local, `Record record =
records[index];`, which does what the C twin does. The numbers here are all
with the plain local; they say nothing about the cost of `const`.
