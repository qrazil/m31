# Load testing the runtime

`bench/load/` is a load suite for the m31 runtime, written in m31: the
server, the load generator, the in-process scenarios, the orchestrator and
the report. It exists so that anybody who changes the scheduler, the green
threads, the reactor or the channel code can find out in five minutes whether
the change made anything worse, against the revision they started from.

```
./dev load                              quick tier, this tree (<= 5 min)
./dev load --base <merge-base>          the same, interleaved against REV
./dev load --full --base <merge-base>   every scenario (about 21 min with a base and Go)
./dev load --scenario spike,churn       by name, any tier
./dev load --full --ref go              add Go net/http as a reference side
./dev load --full --soak 30             a 30-minute soak instead of 2
```

**The rule** (docs/concurrency.md, section 10): a change to
`runtime/scheduler*`, `runtime/greenthread*`, `runtime/reactor*` or the
channel/park code in `runtime/rt.c` runs `./dev load --base <merge-base>` and
pastes the table into the commit or PR. `gates.sh` runs the quick tier on its
own when those files differ from the merge base (`GATE_LOAD`, below).

## How it works

| file | what |
|---|---|
| `bench/load/server.m31` | the server: one green thread per connection over `http.serve_connection`, plus routes that each load the runtime differently |
| `bench/load/probe.m31` | in-process scenarios: herds, fan-out, backpressure, hot spot, spawn storm, starvation, allocation storm |
| `bench/load/load.m31` | `load gen` (the generator) and `load run` (the orchestrator, verdicts, JSON and markdown) |
| `bench/load/loadkit.m31` | the latency histogram, /proc readers, `key=value` formatting |
| `bench/load/scenarios.txt` | every scenario, one line each, with its pass criteria |
| `bench/load/run.sh` | the driver: builds each side, raises `ulimit -n` for itself, calls `load run` |

**Sides.** `head` is this tree. `--base REV` exports REV with `git archive`
into `$LOAD_SCRATCH/base-<sha>` (default `tmp/load/build`, cached by commit),
builds its `m31c` there, and compiles *this tree's* `server.m31` and
`probe.m31` with it, so the base side runs the base compiler, standard
library and runtime. The suite uses only public APIs (`net`, `net.http`,
`timer`, `io`, `fs`, `proc`, channels, `spawn`, `/proc`), which is what lets
it build on any revision. `--ref go` builds httpserver's `bench/goserver` (Go
`net/http`, same 14-byte reply) in the scratch dir; it serves only `/`, so it
joins only the scenarios marked `ref=go`, and its numbers are **targets**,
never failures. One generator binary (the head build of `load.m31`) drives
every side, so a comparison is between servers and runtimes, never between
two generators.

**Rounds.** Each scenario runs `--rounds` times per side (default 3),
interleaved, with the side order alternating each round (head, base; base,
head; ...), so drift on the host lands on both sides. Every HTTP run starts a
fresh server on a free loopback port and kills it by pid afterwards. The
verdict uses the median of the rounds; the JSON keeps every round.

**Idle gate.** Before every run: no ComfyUI render (`comfy_gen`,
`gen_views` by process name), `MemAvailable` >= 3 GB, and the host's CPUs
less than 25% busy over 400 ms (`/proc/stat`). It waits up to `gate_wait`
seconds (default 300) and then runs anyway, counting the run as *ungated* in
the summary line and the JSON. `./dev load` also runs under `heavy`, so no
other heavy job shares the host.

**The generator.** `load gen` is closed-loop (each client sends its next
request when the last one is answered), open-loop (`rate=`: a fixed schedule
of send times, latency measured **from the scheduled time**, so a slow
server cannot hide its queueing by slowing the generator down: no coordinated
omission) or a herd (`mode=herd`: `n` clients released at one instant,
`rounds` times). Latencies go into a log-linear histogram (exact below
128 us, then 64 sub-buckets per power of two, about 1.5%), reported as
p50/p99/p99.9/max. Clients batch `(start, latency)` pairs to one collector
green thread, so the generator's own memory does not grow with the client
count. A first `warm_ms` (default 500) is not recorded.

**Server counters.** Around every HTTP run the orchestrator snapshots
`/proc/<pid>/task/*/{stat,status}` of the server: `srv.cpu_s`,
`srv.vcsw` / `srv.ivcsw` (voluntary / involuntary context switches),
`srv.vcsw_per_req`, `srv.busy_threads` (threads busy for at least 25% of the
run: the carriers doing work), `srv.busy_evenness` (min/max CPU over those;
1.0 is perfectly even), `srv.top_thread_util` (the busiest thread's CPU over
the run's wall time: 1.0 is one saturated core, the sign of a single-thread
bottleneck such as the reactor), `srv.top_thread_csw` (the most context
switches one thread made), `srv.active_threads`, and `srv.rss_mb` after
the run.

## Reading the results

`run.sh` prints the table and writes `results.md`, `results.json` and
`meta.txt` under `tmp/load/<date>-<time>/` (gitignored). One row per rule:

```
| scenario | metric | rule | head | base | delta | result |
| steady-64 | main.rps | >=base~10% | 61234.50 | 60871.00 | 0.6% | PASS |
| herd-chan | wake.max_ms | <=1000 | 12.30 | 11.90 |  | PASS |
| ramp | c5000.total.rps | >=go | 30512.00 | 29873.00 | -12.0% vs go | TARGET-MISSED |
```

- `>=base~T%` / `<=base~T%`: compared with the base side's median; FAIL when
  worse by more than T. A latency (`*_ms`) difference under 0.5 ms is never a
  FAIL (sub-millisecond p99s move by more than 5% between identical runs).
  Without `--base` these rows say INFO.
- `<=V`, `>=V`, `==V`: absolute bounds on the side under test (its median).
  When the base side also broke the bound in some round, the row says
  KNOWN instead of FAIL: a problem the base already has, reported every
  time, never blocking a change that did not cause it.
- `==0`: an error counter (`*.err`, `*lost`, `*.bad`, `stuck`) was nonzero
  in some round. Always a FAIL.
- `>=go` / `<=go`: TARGET-MET or TARGET-MISSED against Go; never a FAIL.

The last line is `PASS` or `FAIL` with counts (failing rows, missed targets,
KNOWN rows, rounds, ungated runs, seconds); the exit code is 0 or 1.

## Noise

Self-against-self runs set the tolerances: `--base 145cf9b` on a tree whose
runtime is 145cf9b, quick tier, 3 rounds a side, on the 12-CPU host the
suite was written on (2026-12-13). The largest median difference seen
between two identical sides, over the self runs:

| metric | worst self delta | tolerance |
|---|---:|---:|
| `steady-1` req/s, p99 | 50% (bimodal: 4k or 10k req/s) | 50% |
| `steady-64/256` req/s | 2.7% | 10% |
| `steady-64/256` p99 | 5.4% | 25% |
| `spike` burst req/s, after-burst p99 | 1.1% | 10%, 25% |
| `churn` req/s, p99 | 1.7% | 10%, 25% |
| `mixed` hot req/s, hot p99 | 4.8% | 10%, 25% |
| `herd-chan` wake p99 | 3% | 25% |
| `herd-accept` spread | 12% | 25% |
| `herd-cache` p99 | 7% | 25% |
| `herd-timer` late p99 | 2.4% (after the 1 s deadline fix) | 25% |
| `file-io` net req/s, net p99, file req/s (fsync on a shared disk) | 2.4x spread between rounds of one side | 40%, 50%, 40% |

So the owner's 5% bar is below this host's noise for every latency metric
and for some throughput ones: a 5% rule fails identical builds. Throughput
uses 10% and tails 25% (50% for a single client, whose req/s is bimodal on
which cores the two threads land), and `*_ms` differences under 0.5 ms never
fail. A change that needs a finer answer runs the scenario alone with more
rounds (`--scenario NAME --rounds 9`).

## The scenarios

The numbers are the owner's list (2026-12-13); every scenario line in
`scenarios.txt` carries its own pass criteria.

| # | scenario | tier | what it does | protects against |
|---|---|---|---|---|
| 1 | `steady-1/16/64/256/1000` | quick (1, 64, 256), full | closed loop, keep-alive, `GET /` for 2 s | throughput or tail regressions at ordinary concurrency; `srv.vcsw_per_req` catches a wake policy that starts switching more per request |
| 2 | `open-loop` | full | 5000 req/s on a fixed schedule, 128 workers | queueing the closed loop cannot see (coordinated omission); p99.9 |
| 3 | `ramp` | full | fresh server per level: 100, 250, 500, 1000, 2500, 5000, 10000, 20000 connections; Go side | the post-c=500 dip (docs/dip-investigation.md): `dip_pct` is the largest drop between consecutive levels from 500 up; fails only on regression vs base. `--vs-go` targets: m31 >= Go req/s and p99 <= Go at each level up to 5000 |
| 4 | `spike` | quick | 16 clients, then 160 at once for 1 s, then 16 | collapse under a sudden burst; `recovery_ms` <= 1000: time from the end of the burst to the end of the last 50 ms window in which more than 1% of requests exceeded about 2x the calm p99 (at least 2 ms) |
| 5a | `herd-chan` | quick | 10000 green threads parked on one channel, woken by 10000 sends | lost wake-ups (`lost`), wake latency and spread, `active_threads` (carriers that woke). m31 has no condition variable; `close` wakes every waiter but a `recv` on a closed channel traps, so N sends are the broadcast |
| 5b | `herd-accept` | quick | 1000 clients connect and send in the same instant, 5 times | accept-queue overflow, a reactor that serialises a burst of readiness |
| 5c | `herd-timer` | quick | 10000 green threads sleeping until the same instant, 1 s out | timer expiry handled one by one too slowly, or lost: `late.max_ms` <= 250, `late_starts` == 0 (a waiter that started after the deadline would measure its spawn, not its timer) |
| 5d | `herd-cache` | quick | 500 requests for one key that costs 50 ms, 5 times | a single-flight wait that loses waiters or wakes them slowly; every reply must say the computation ran once (`herd.bad`) |
| 6 | `churn` | quick | connect, one request, close, 32 clients | accept/close cost, descriptor or green-thread leaks per connection |
| 7 | `idle-keepalive` | full | 5000 idle keep-alive connections, 16 active clients | idle connections taxing active ones (a reactor or scheduler cost per idle waiter); RSS with 5000 parked connection threads |
| 8 | `slowloris` | full | 200 silent half-requests, 200 dribbling one byte per 200 ms, 20 slow readers of 16 MiB, 16 active clients; server read/write timeout 1 s | timeouts that never fire (`silent.err`: still open; `slowread.err`: never cut), slow clients starving the active set |
| 9 | `large` | full | 1 MiB responses down, 1 MiB request bodies up | buffer growth and copy costs, write readiness handling |
| 10 | `mixed` | quick | 64 clients doing 8 hand-offs each to one actor, 12 clients running 20 ms of CPU each | the hand-off policy overloading the carrier it keeps work on, or idle carriers staying idle while work waits: `hot.p99_ms`, `cpu.rps`, `srv.busy_threads` |
| 11 | `starvation` | quick | 4 green threads that hand off and then compute for 50 ms, 60 times; 200 short tasks spawned meanwhile | a woken or new green thread kept behind a long computation: `stall_max_ms` (the worst wait of either) <= 15, which is RT_COMPUTE_HOLD_NS (10 ms, after which the monitor moves work queued behind a computation) plus the 5 ms monitor tick; `wake.p50_ms` is the typical cost of a hand-off from a thread that keeps computing |
| 12 | `fanout` | full | 64 gatherers each fan out to 16 tasks on 32 workers and gather | scatter-gather throughput and tail |
| 13 | `backpressure` | full | 16 producers of 1 KiB items, one consumer at 50 us an item, channel capacity 64 | unbounded queue growth: `rss_growth_mb` <= 32, nothing lost |
| 14 | `hotspot`, `hotspot-http` | full | 1000 green threads (or 256 HTTP clients) round-tripping with one actor | contention on one shared server thread, like neo_reader's catalog thread |
| 15 | `file-io` | full | 32 clients reading 64 KiB and writing + fsyncing 4 KiB, 32 clients on `/` | blocking syscalls stalling a carrier's queued work (the blocking-call monitor path) |
| 16 | `retry-storm` | full | 512 clients retrying 503s at once against a 32-slot admission limit for 2 s, then 16 clients | collapse under retries: goodput during the storm `ph0.rps` >= 3000 (half the 6400/s capacity), recovery after it |
| 17 | `mass-timeouts` | full | 500 clients whose requests (300 ms) all time out at 50 ms, beside 16 healthy clients | cancellation storms: abandoned handlers writing to closed sockets, the healthy set's tail |
| 18 | `alloc-storm` | full | 64 green threads allocating lists, maps, strings and bytes, three storms | leaks and allocator fragmentation: RSS after the third storm no more than 16 MB over the first |
| 19 | `spawn-storm`, `cold-start` | full | 1M short green threads, then 100k parked at once; 20 runs of an empty program | spawn throughput, queue growth (H1), stack memory per parked thread, startup cost |
| 20 | `soak`, `stress` | full | 64 clients for `--soak` minutes (default 2) sampling RSS every 10 s; 1000..16000 connections to the knee | leaks and drift (`rss_growth_mb` <= 16, `p99_drift` <= 1.5); the knee's req/s (fails only on regression) |

`ramp-quick` (100..1000 with Go) and `ramp-go` (1000..20000 with Go) run
only by name.

**Limits.** 20000 connections need 20000 descriptors in the server and the
generator each; `run.sh` raises the soft `ulimit -n` to the hard limit (no
system setting changes). The ephemeral port range (28232 ports here) caps one
generator at about 28000 concurrent connections. `heavy --mem 2G` caps the
whole run, server and generator together; a level that does not fit shows
up as errors in that level, not as a crash of the suite.

## Adding a scenario

1. If the load is a new kind of request, add a route to `server.m31` (one
   `if (path == ...)` in `App.handle`); if it needs no socket, add a
   function to `probe.m31` and a branch in its main.
2. Add one line to `scenarios.txt`: name, tiers, kind, generator or probe
   arguments, then `cmp=` (what must not regress against the base) and
   `check=` (absolute bounds). Every counter ending in `.err`, `lost`,
   `.bad` or `stuck` fails it automatically.
3. Run it alone against itself, a few times, to see its noise:
   `./dev load --scenario NAME --base HEAD --rounds 5`. Set each `@TOL` above
   what that shows, and note it here.
4. Say what it protects against in the table above.
