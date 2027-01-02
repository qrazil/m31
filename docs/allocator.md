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
- **The table of a large Map grows where it is** (`rt_buf_widen`): the mapping
  gets twice as large, and `map_rehash` moves the entries inside it. The new
  half comes in one `madvise` call, because every page of it is about to be
  used and a page that is read first costs two faults.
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
- then 1 MB goes back at a time, every 5 ms on an idle carrier and at least
  that often on a busy one, so 80 MB take up to 0.4 s more.

With 0 there is no wait: a heap gives pages back as soon as it has more than
1 MB of them, and a large block is unmapped when it is freed.

Each heap gives back its own memory. It looks at the clock when a page becomes
spare or a large block is freed, and an idle carrier, which wakes every 5 ms
to look for work, does the same then (`rt_mem_idle`).

A carrier that stays busy in the few pages it has would do neither. So the
scheduler's monitor thread reminds it every 5 ms (`rt_mem_remind`), if its
heap has something to give back or blocks that other threads freed for it:

- The monitor only changes the thread's pointer `mem_heap`, to an empty heap
  that no thread owns. The next allocation finds no free block there and takes
  the slow path, or the next free finds a page of another heap. Either one puts
  the pointer back and gives back what is due (`mem_mine`).
- So an allocation or a free has no check for it, and a heap is still used by
  its own thread alone.
- Only a carrier is reminded. It asks for it when it starts and ends it before
  it returns (`rt_mem_remind_me`), under the allocator's lock. So the pointer,
  a thread-local, is written from outside only while its thread runs as usual.
  A system may free the thread-locals of a thread that ends before any
  destructor of ours runs, as macOS does.

A carrier that computes without allocating or freeing anything, or waits in a
C call that does not park, gives nothing back until it does one of these.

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
- The heap of a thread that ends goes to the next thread that needs one. A
  destructor of a pthread key hands it over. If other code of the ending
  thread allocates before that, and the thread-locals are gone already, the
  thread finds its heap by the same key.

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

"At once" is a program with `M31_MEMORY_RETURN_MS=0`, which also keeps no
large block. "Small only" has the small classes alone, leaves larger blocks to
glibc and gives nothing back.

ns per object, one allocation and one free together, through `rt_alloc` and
`rc_free` (`./dev alloc-bench`, median of 7, 2027-01-02):

| case | now | at once | glibc |
|---|---|---|---|
| 24 bytes, freed at once | 5.7 | 6.0 | 19.1 |
| 1000 bytes, freed at once | 10.2 | 9.9 | 19.1 |
| 64 KB, every page written, freed at once | 54.3 | 37809 | 71.2 |
| 1000 of 24 bytes, then freed | 6.7 | 6.8 | 25.3 |
| 1 000 000 of 24 bytes, then freed | 9.8 | 21.6 | 28.4 |
| 100 000 live of 16 to 256 bytes, one at random replaced | 74.2 | 74.3 | 80.4 |
| made on one thread, freed on another | 16.6 | 15.6 | 94.5 |

mimalloc was not installed and is not compared.

Whole programs from `bench/parity/workloads`, median user and system time of
11 rounds, in seconds, with the time memory is kept:

| program | 0 | 0.5 s | 1 s | 3 s | 10 s | small only | C twin | 1 s / C |
|---|---|---|---|---|---|---|---|---|
| records | 0.841 | 0.444 | 0.431 | 0.435 | 0.434 | 0.421 | 1.313 | 0.33 |
| trees | 0.336 | 0.214 | 0.216 | 0.217 | 0.222 | 0.222 | 0.368 | 0.59 |
| trees_arena | 0.309 | 0.184 | 0.188 | 0.189 | 0.187 | 0.207 | 0.360 | 0.52 |
| hashmap, before its table grew in place | 1.203 | 1.165 | 1.169 | 1.161 | 1.165 | 0.947 | 0.841 | 1.39 |

What separates the columns is page faults: memory that went back is faulted
in, and cleared, when it is used again. 20 MB cost about 10 ms: 20 MB in
blocks of 4000 bytes, taken, written and freed, took 11.0 ms when they had
gone back and 1.1 ms when they were kept. A program that takes and frees all
the time never waits half a second, so any time but 0 gives the same.

Ways to grow the table of `hashmap`, measured together (2027-01-02, one core,
median of 11, all with one search for `get`):

| | time | page faults | peak memory |
|---|---|---|---|
| a new table, 16 MB of large blocks kept | 1.050 s | 176 000 | 54 MB |
| a new table, 64 MB kept | 0.946 s | 112 000 | 78 MB |
| in place, a fault for each page | 0.886 s | 100 000 | 30 MB |
| in place, `madvise` for the new half (now) | 0.782 s | 50 000 | 30 MB |
| the same, with huge pages from 4 MB on | 0.721 s | 42 000 | 30 MB |
| C twin | 0.790 s | 194 000 | 49 MB |

Huge pages are not used: the rest is at parity without them, and they round
memory up to 2 MB.

The time matters to a program that pauses. This one draws 20 MB in blocks of
4000 bytes, frees them and sleeps, as a reader that draws one page after
another would; the time is the median for a page after the first, the memory
the mean over the run:

| pause | 0 | 0.5 s | 1 s | 3 s | 10 s | glibc |
|---|---|---|---|---|---|---|
| 0.1 s | 34.0 ms, 13 MB | 32.0 ms, 69 MB | 33.9 ms, 100 MB | 33.8 ms, 110 MB | 34.2 ms, 109 MB | 46.0 ms, 52 MB |
| 1.5 s | 36.4 ms, 9 MB | 33.7 ms, 16 MB | 33.9 ms, 22 MB | 33.4 ms, 42 MB | 14.4 ms, 65 MB | 47.3 ms, 31 MB |
| 5 s | 29.9 ms, 8 MB | 33.8 ms, 11 MB | 31.6 ms, 12 MB | 10.2 ms, 20 MB | 14.6 ms, 41 MB | 45.9 ms, 27 MB |

The same work takes 11 ms or less on a busy core; after a pause the processor
is slow at first, which is probably most of these times. The three cells of 10
to 15 ms are not an effect of the setting: an earlier run had 32 to 35 ms
there. So the times show no clear difference between 0.5 and 10 s, and the
memory does.

With a pause of 0.1 s the mean is far above 20 MB because the program moves
between carriers, and each keeps what it freed. Measured again with 1 s, it was
107 MB and at most 181 on 12 carriers, and 26 MB with `LANG_NUM_CARRIERS=1`.

One buffer of 20 MB instead of the small blocks is above the 16 MB a heap
keeps, so it always goes back.

The limit of 16 MB for large blocks is from `bench/json`, median ms per
document:

| | 4.5 MB | 16 MB | 64 MB | glibc's large blocks |
|---|---|---|---|---|
| canada, parse | 17.1 | 12.6 | 13.4 | 13.2 |
| citm_catalog, parse | 5.5 | 4.2 | 4.2 | 4.3 |
| twitter, parse | 2.0 | 2.1 | 2.1 | 2.0 |
| twitter, stringify | 0.42 | 0.43 | 0.42 | 0.41 |

Moving a growing block into a kept one is what `stringify` needs: with
`mremap` alone, twitter took 0.70 ms.

glibc gives memory back in the C twins too. Told to keep it
(`MALLOC_TRIM_THRESHOLD_` and `MALLOC_MMAP_THRESHOLD_`), the twin of `records`
took 0.97 s.

Resident memory of a program that builds two million records, drops them, and
then sleeps (idle) or goes on building lists of 5000 or of 100 records (busy),
with 1 s:

| | peak | 0.1 s after | 0.5 s | 1 s | 1.25 s | 1.5 s | 2.5 s |
|---|---|---|---|---|---|---|---|
| idle | 83 MB | 68 MB | 67 MB | 64 MB | 7 MB | 7 MB | 7 MB |
| busy, 5000 | 84 MB | 68 MB | 67 MB | 7 MB | 7 MB | 7 MB | 7 MB |
| busy, 100 | 84 MB | 68 MB | 67 MB | 65 MB | 16 MB | 7 MB | 7 MB |
| busy, 100, without the reminders | 84 MB | 68 MB | 68 MB | 68 MB | 68 MB | 68 MB | 68 MB |

Lists of 100 records fit in the page each class keeps, so no page becomes
spare, and only the monitor's reminders make that heap look at the clock.

### The `records` workload was changed

Its loop first read `const Record record = records[index];`. For an object
that can change, `const` then took a snapshot, a copy, so m31 made two
million objects a round where the C twin made one million, and took 4.14
times the twin's time. It is now a plain local, `Record record =
records[index];`, which does what the C twin does. The numbers here are all
with the plain local; they say nothing about the cost of `const`.
