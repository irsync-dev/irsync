# ADR-0024: Set transport, concurrency and fsync defaults from measurements

- **Status:** Accepted
- **Date:** 2026-11-05
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-cli`, `area:perf`, `area:network`
- **Issues:** [#336](https://github.com/irsync-dev/irsync/issues/336), [#375](https://github.com/irsync-dev/irsync/issues/375), [#380](https://github.com/irsync-dev/irsync/issues/380), [#381](https://github.com/irsync-dev/irsync/issues/381), [#382](https://github.com/irsync-dev/irsync/issues/382), [#384](https://github.com/irsync-dev/irsync/issues/384), [#388](https://github.com/irsync-dev/irsync/issues/388), [#391](https://github.com/irsync-dev/irsync/issues/391), [#434](https://github.com/irsync-dev/irsync/issues/434), [#451](https://github.com/irsync-dev/irsync/issues/451), [#505](https://github.com/irsync-dev/irsync/issues/505), [#735](https://github.com/irsync-dev/irsync/issues/735), [#538](https://github.com/irsync-dev/irsync/issues/538), [#1051](https://github.com/irsync-dev/irsync/issues/1051), [#1395](https://github.com/irsync-dev/irsync/issues/1395), [#1468](https://github.com/irsync-dev/irsync/issues/1468)
- **Pull requests:** none for the decisions of 2026-11-05 to 2026-11-09, which predate the project's pull requests. Later: [#42](https://github.com/irsync-dev/irsync/pull/42), [#101](https://github.com/irsync-dev/irsync/pull/101), [#266](https://github.com/irsync-dev/irsync/pull/266), [#303](https://github.com/irsync-dev/irsync/pull/303), [#348](https://github.com/irsync-dev/irsync/pull/348), [#378](https://github.com/irsync-dev/irsync/pull/378), [#379](https://github.com/irsync-dev/irsync/pull/379), [#390](https://github.com/irsync-dev/irsync/pull/390)
- **Supersedes:** none

This ADR is written after the fact. It gathers the speed and durability
defaults of irsync, which were set one by one in November 2026, each from
a measurement. Its sources are two running decision logs
(`docs/IRSYNC_DECISIONS.md` and `docs/NETSTRESS_DECISIONS.md`) and one
design (`docs/superpowers/specs/2026-11-29-udp-buffer-warning-design.md`).
Those files no longer exist. The old numbers of the rulings are kept, so
that older citations can be traced. Where the code has changed since, the
text says what is true today.

## Summary

irsync's defaults for speed and durability were measured, not guessed. A
received file is not flushed to disk unless `--fsync` or an export's
`fsync = true` asks for it, as in rsync. A sender hashes 128 files at
once (large ones four at a time), walks with 16 threads and keeps 256 data
streams open. The transport uses BBR, with `congestion = "cubic"` as a
setting. The daemon asks its peer to acknowledge every packet at once, the
client every tenth packet (`ack_every`), both within 1 ms. When a kernel gives irsync's
UDP sockets less buffer than they ask for, the client says so, for both
machines. Several tries that measured no better,
or worse, were not merged, and are recorded here so nobody repeats them
blind.

## Context

By early November 2026 irsync worked, and the open questions were about
cost. A list of open points in the decision log (section 2.1, "open
points") collected them. Each was settled by a benchmark, and the
benchmarks found bugs on the way. The points, in the order they came up:

- **Durability of received files** (open point 2.1(5), raised
  2026-11-05). The receiver wrote each `.part` file, called `sync_all`,
  applied mode, owner and times, and then renamed it. That is one fsync
  per file. Nobody had measured its cost: the push benchmarks ran on
  tmpfs, where fsync does nothing.
- **Where the receiver places a file** (ruling R42, 2026-11-05): as a
  blocking call of its own, or folded into the last write.
- **A slow-down on the listing-backpressure branch** (open point 2.1(1),
  2026-11-07; the branch itself is in
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md)). The branch
  was 53% slower than `main` on a push of many small files, with the same
  CPU use.
- **The daemon's blocking pool** (open point 2.1(6), 2026-11-06). The
  daemon spent a fifth of its CPU handing work between threads.
- **Cold reads from a spinning disk** (open point 2.1(7), 2026-11-09).
  A first push from a hard disk was slow, and the worker counts had never
  been tuned.
- **A slow uplink in the network-fault rig** (2026-11-08). On the
  `dsl-video` profile a push used about a quarter of the uplink, with no
  drops. The rig and its profiles are in
  [ADR-0025](ADR-0025-network-fault-testing.md).
- **Frame length prefixes** (parked item in section 2.2, 2026-11-15).
- **Capped UDP buffers** ([#375](https://github.com/irsync-dev/irsync/issues/375), 2026-11-28). On a real 143 ms link a
  push took three times as long as rsync, and nothing told the user why.

### What an fsync protects

Recorded with open point 2.1(5):

- Only a power loss or a kernel crash loses data. A killed process does
  not: the page cache survives it.
- Without the fsync, such a crash within the seconds before writeback can
  leave a file at its name with the right size and mtime (the metadata is
  journaled) but zeros or stale blocks inside (delayed allocation on ext4
  and XFS). The quick check compares only size and mtime, so the next run
  passes the file: silent corruption until a `-c` run.
- A lost rename is harmless. The file is old or absent, and is sent
  again.
- Local chunk reuse checks every chunk's hash, so a corrupt file never
  spreads into other files.
- The index ran with `synchronous=NORMAL` (it still does, in
  `crates/irsync-engine/src/index.rs`), and the parent directory was not
  synced after the rename.
- On macOS `fsync` does not flush the drive's write cache; only
  `F_FULLFSYNC` does. So a per-file fsync is weaker there than on Linux.

The expected cost, before any measurement: roughly 0.1 to 1 ms per file
on NVMe and 5 to 20 ms on a spinning disk (minutes for a 33k-file push),
softened because many blocking threads sync at once, and ext4 and XFS can
merge the syncs into fewer journal commits.

### Requirements

The requirements were not written as a list at the time. These are the
ones the sources state:

- Must: a default follows a measurement. A change that measures no
  better is not merged (R42, the stream limit for large ranges, the cap
  on the blocking pool).
- Must: where rsync has a behaviour and a flag for it, irsync matches
  them (`--fsync`, off by default).
- Must: irsync never changes kernel settings for the user and never runs
  `sudo` ([#375](https://github.com/irsync-dev/irsync/issues/375)).
- Must: no warning on a machine whose buffers are fine. A false alarm
  teaches people to ignore it ([#375](https://github.com/irsync-dev/irsync/issues/375)).
- Must: the UDP buffer warning appears once per machine per run, not per
  session or per file ([#375](https://github.com/irsync-dev/irsync/issues/375)).
- Should: the user learns about a capped buffer on the machine they type
  on, for both machines ([#375](https://github.com/irsync-dev/irsync/issues/375)).

### Out of scope

- The bounded queues, budgets and stream limits themselves, and the
  listing-backpressure branch whose cost is measured here:
  [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).
- The network-fault rig, its profiles (`dsl-video`, `4g-vehicle`,
  `long-rtt`, `test-wan`) and its sweeps as tests of correctness:
  [ADR-0025](ADR-0025-network-fault-testing.md).
- The 10 s drops at the end of a push, which came from a large
  `SessionDone`, and all timeouts and watchdogs:
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- How `--fsync` travels in `Hello`:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md). The
  `export set` and `export add --fsync` commands:
  [ADR-0037](ADR-0037-admin-service.md) and
  [ADR-0021](ADR-0021-command-grammar-and-operands.md).
- Fewer opens per received file, found while chasing [#381](https://github.com/irsync-dev/irsync/issues/381):
  [ADR-0014](ADR-0014-receiver-write-containment.md).
- The index and how often session state is saved:
  [ADR-0005](ADR-0005-session-index-and-gc.md).
- The cost of the hybrid key exchange, including the 26 ms that Cubic
  added to its first flight until noq 1.7 ([#434](https://github.com/irsync-dev/irsync/issues/434)):
  [ADR-0035](ADR-0035-cryptography-and-key-exchange.md).
- The counters and spans the measurements read:
  [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md).
- The daemon's reload on SIGHUP, which the UDP buffer probe hooks into:
  [ADR-0022](ADR-0022-daemon-reload-and-no-root.md).
- fileset's own walk threads:
  [ADR-0017](ADR-0017-fileset-walk-hash-and-stores.md).

## Options considered

### Durability of received files (open point 2.1(5))

- **(A) Keep the per-file fsync.** Every file at its name has its
  content. Cost: the fsync per file.
- **(B) Drop it, as rsync does by default** (rsync 3.2.4 and newer has an
  opt-in `--fsync`). No guarantee for the last seconds of writes.
- **(C1) One `syncfs` per session before reporting success.** A
  successful session is durable. A crash in mid-session can leave
  silently corrupt files, as in (B). `syncfs` also flushes other
  processes' dirty data on that file system, and it is Linux-only.
- **(C2) Write a batch of `.part` files, sync them, then rename the
  batch.** The guarantee of (A) at one flush per batch. But placing a
  file splits into a write step and a rename step, and files appear in
  batches.
- **(D) A flag choosing among these.**

Independent of the choice, `sync_data` (`fdatasync`) was named as a
stand-in for `sync_all`: mode and times are applied after the sync, so
the extra metadata flush protects nothing, and the new size is flushed
either way.

Before the measurement the likely choice was (D) with (C1) as the
default, and (C2) only if (C1) proved insufficient. The measurement
changed that; see the Decision.

### Placing a file (R42)

- **Its own blocking call** (kept).
- **Folded into the write that completes the file**, so that one call
  adds the last chunk to the hash tree, syncs, applies metadata and
  renames. Built and measured; slower. Not merged.

### ACKs

- **The peer's default:** an ACK for every second packet, or after 25 ms.
- **Immediate:** every packet, within 1 ms (`ack_eliciting_threshold` 0,
  `max_ack_delay` 1 ms). Picked.
- **Gentle:** every second packet (threshold 1, the default) within 1 ms.
  Named on 2026-11-07 as a possible softer setting, since the stalls come
  from the delay timer; measured on 2026-11-08.
- **Release the send permit before `stopped()` resolves**, instead of
  changing ACKs. Tried; slower, because the limit of 256 streams then
  binds.

### Congestion control

- **BBR** (noq's `Bbr3`), the default from the start: the first design
  (2026-10-17) names it, and the first endpoint code (`d73ed342`,
  2026-10-17) sets it. It was the only controller until the `congestion`
  setting of 2026-11-08.
- **Cubic** as the default.
- **Tune BBR's gain.** Not possible: noq's BBR exposes no gain to tune.
- **BBR as the default and Cubic as a setting.** Picked.

### The daemon's blocking pool (open point 2.1(6))

- **tokio's default** of 512 blocking threads (kept).
- **A cap** (`max_blocking_threads`), sized from the core count plus the
  long-lived tasks per session. Caps of 64, 32, 16, 12, 8 and 4 were
  measured.

### Worker and stream counts (open point 2.1(7))

- Hash workers: 1 to 128, with and without a separate limit for large
  files.
- Walk threads: 1 to 32.
- `--parallel` (data streams): 1 to 512.
- A limit of four on ranges of at least 4 MiB being sent at once, as the
  hasher has. Measured; worse. Not built in.

### Detecting capped UDP buffers ([#375](https://github.com/irsync-dev/irsync/issues/375))

- **A. Read the kernel settings** (`/proc/sys/net/core/rmem_max` and
  `wmem_max`) and compare them with 7 MiB. Simple, but Linux only, and
  the number is copied from netwatch.
- **B. Probe with a socket of our own.** Open a UDP socket, ask for the
  size netwatch asks for, and read back what the kernel granted. That is
  exactly what irsync's real sockets get, the same way on Linux, macOS
  and FreeBSD, and it needs no knowledge of sysctl names to detect the
  cap. The maintainer picked B.

## Decision

The decisions follow in time order.

### 1. Placing a file stays its own blocking call (R42, 2026-11-05)

We keep `place` as a blocking call of its own. Folding it into the write
that completes the file was built and measured on a push of 33k small
files after gc. Futex calls fell from 823k to 683k and context switches
from about 304k to about 278k. But wall time rose from about 1041 ms to
about 1098 ms (six interleaved runs, timed to the millisecond), and the
daemon's CPU use did not change. It was not merged.

The likely cause, unconfirmed: the place work then runs behind the
file's last write, instead of overlapping other files' writes. The
window of files in flight (up to 4096) is not the limit. An off-CPU
profile of both builds would settle it before anyone tries again.

Today `place` is `FileWriter::place` in
`crates/irsync-engine/src/part_file.rs`, which `finalize` calls. It has
two halves: `verify` (size, flush if asked, hash check) and `commit`
(metadata and rename). Only `commit` is always a blocking call; see
decision 13.

### 2. Ask the peer for immediate ACKs (2026-11-07)

We ask the peer to ACK every packet within 1 ms, on both endpoints. No
queue, budget or protocol rule changes. The code is `immediate_acks` in
`crates/irsync-engine/src/net/endpoint.rs` (commit `b0ae0174`).

**What was measured first.** A push of a generated tree of 31,531 files
(316 MiB; `filegen run --seed 1 --steps 400000 --max-total-size 600M
--max-file-size 16K`) to a local daemon on tmpfs, `-a --no-resume`,
release builds, six interleaved runs per build, 32 cores, a busy machine
(load 5 to 8):

| | `main` | listing-backpressure branch |
| --- | --- | --- |
| Wall time, range | 2544 to 3877 ms | 3899 to 5334 ms |
| Wall time, median | 2973 ms | 4536 ms (+53%) |
| Daemon CPU, range | 14.0 to 14.8 s | 14.8 to 15.7 s |
| Daemon CPU, median | 14.4 s | 15.1 s (+5%) |

The ranges of the wall times barely separate. So the branch did the
same work with less parallelism. The daemon's mean time per file (first
request to DONE) went from 0.40 s to 0.66 s. Its `recv` activity
(waiting for the sender's data streams) went from 1.9 s to 4.2 s of
wall time, while `write` and `place` did not change. The sender (`send`
busy 1.3 s) was not busier.

**The stall, found 2026-11-07.** A data stream holds one of the sender's
send permits (`DEFAULT_PARALLEL`, then 32) until `stopped()` resolves,
which is when the peer has QUIC-ACKed every byte. The receiver ACKed
every second packet or after 25 ms. So when all 32 permits wait on
`stopped()` and nothing else is sent, all of them sit idle for about
25 ms. Per run, the number of `stopped()` waits of 20 ms or more tracks
the wall time: `main` had 500 to 2200, the branch 2100 to 3700. The
exposure was already on `main`. The dedicated listing stream and the
held-open stream tasks made the stalls more frequent; which of the two
was not isolated.

Ruled out as causes: the close wait, `PEER_EVENTS`, `OUT_BUDGET`,
`BASIS_BUDGET` and list room (no budget waits, no QUIC loss). Releasing
the permit before `stopped()` made the push slower, because the
256-stream limit then binds.

**The fix.** With immediate ACKs the branch's median fell from 4.4 to
4.5 s to about 2.0 s. A first comparison against `main` without the
fix (3293 ms against 2022 ms) wrongly credited the branch with removing
`main`'s own stall.

**A fair comparison, with the fix on both.** Same workload and method,
separate release builds in separate target directories (the binaries
were checked to differ), one warm-up run per build, then two batches of
ten interleaved runs each, every destination removed after its run. 32
cores, 1-minute load 3.8 at the start and 6 to 14 during (the benchmark
itself takes about five cores).

| All 20 runs | `main` with ACK fix | branch |
| --- | --- | --- |
| Wall time, median | 1973 ms | 2018 ms |
| Quartiles | 1937 to 2223 ms | 1982 to 2241 ms |
| Range | 1907 to 3257 ms | 1960 to 2364 ms |
| Median, batch 1 | 1958 ms | 2006 ms |
| Median, batch 2 | 1986 ms | 2034 ms |
| Daemon CPU, median | 13.8 s | 14.2 s |

The branch is about 45 ms (2%) slower on the median, in both batches.
That is within the run-to-run spread: the quartile ranges overlap, and
the noise floor of the median, measured during the investigation, is
about 150 ms. The daemon's CPU use is about 3% higher on the branch, in
both batches.

Left open on 2026-11-07: the effect on a real link with a long round
trip (all runs were on loopback; the gain was expected to be smaller
there), the extra ACK traffic, and the gentle setting. Decision 6
answers these.

### 3. No fsync by default; `--fsync` and an export's `fsync` (2026-11-08)

We chose (D), a flag, with (B) as the default. The receiver flushes
nothing by default, as rsync does. `--fsync` (rsync's flag, carried to a
receiving daemon as `Hello.fsync`) and an export's `fsync = true` (for
pushes into it) restore the per-file `sync_all` of (A). (C1) and (C2)
were not built. The commit is `490dc12e`.

**Measured 2026-11-07, on btrfs, not ext4 or XFS.** The 31,531-file push
of decision 2, from tmpfs to a daemon whose destination and index are on
btrfs RAID1 over two WD20EFRX disks, 8 cores. A throwaway build switched
the sync by an environment variable. Fresh destination and index every
run, four interleaved runs each, medians. "With sync after" adds a
`sync -f` of the destination after the client returns, which is what
(C1) would cost at the end of a session:

| Build | Push | With sync after |
| --- | --- | --- |
| `sync_all` per file (A) | 22.5 s | 26.5 s |
| `sync_data` per file | 20.8 s | 24.8 s |
| No sync (B) | 10.4 s | 18.6 s |

So on this disk (C1) saves about 30% of a push and (B) about 60%, and
`sync_data` is within the noise of `sync_all`. btrfs merges concurrent
fsyncs into one log commit (about 500 threads waited in
`wait_log_commit` at a time), which is why the cost per file is about
0.25 to 0.4 ms, not 5 to 20 ms.

Two of eight runs with a sync took 187 to 200 s. That was not the sync.
It was a feedback loop in how often the receiver saved a partial file's
record to the index (`PERSIST_EVERY`), fixed at the time. The log
recorded the fix as commit `f80a77e`, which today's history no longer
has. It is `db50a8cf` (2026-11-08, just after midnight), "count the
partial record's age from its first unpersisted chunk": its message
describes this loop on this workload and disk, and the log entry was
committed seconds after it. The code is now in
`crates/irsync-engine/src/part_file.rs`.

The sources record the choice and the numbers, not a sentence of
reasons for (B) over (C1). What they show: (B) saved twice as much as
(C1), it is rsync's default, and (C1) is Linux-only. Why `sync_data` was not
taken for the flag: not recorded beyond "within the noise".

**True today.** The flag is `--fsync`
(`book/src/reference/command-line.md`). The export key is `fsync`, set
with `irsync export add --fsync` or `irsync export set NAME fsync=true`
(`book/src/reference/configuration.md`; the flag came with [#303](https://github.com/irsync-dev/irsync/pull/303)). The
flush is still `sync_all`, in `crates/irsync-engine/src/part_file.rs`,
and its time is the metric `irsync_fsync_seconds`. The book states the
risk of the default in `book/src/explanation/correctness.md`.

### 4. No cap on the daemon's blocking pool; walks leave the pool (2026-11-06 to 2026-11-08)

We leave tokio's blocking pool uncapped, and we run each session's walk
and its listing loop on threads of their own.

**The profile, 2026-11-06.** On the 33k-file push to tmpfs (32 cores)
the daemon used about 12.2 s of CPU for a push of about 1 s wall, 62% of
it in the kernel. Futex was 21% of the daemon's CPU, and 80% of that was
tokio's blocking-pool threads sleeping and being woken between tasks.
With up to 4,096 files in flight and several blocking calls per file,
the pool fills to tokio's default ceiling of 512 threads (544 runtime
threads with the 32 async workers).

Where the daemon blocks (288k context switches, recorded with
`perf record -e context-switches -c 1 -g` on a build with
`-C force-frame-pointers=yes`; DWARF unwinding stops at `parking_lot`):

| Where | Share |
| --- | --- |
| Idle blocking-pool threads | 43% |
| Async workers parking | 29% |
| Lock waits (the pool's own mutex 3.7%, QUIC stream locks about 3%, the index reader pool 1.5%, malloc 1.2%) | about 20% |
| The index writer waiting for rows | 4% |
| Sleeps inside syscalls (directory locks in `rename` and `statx`) | about 3% |

**Capping the pool on tmpfs** (`max_blocking_threads` in a throwaway
build, three interleaved runs per cap):

| Cap | Wall, ms | Daemon CPU, s | Context switches |
| --- | --- | --- | --- |
| default (512) | 977 to 1033 | 11.7 to 12.5 | about 303k |
| 64 | 957 to 1006 | 11.6 to 11.7 | about 285k |
| 16 | 943 to 974 | 10.9 to 11.1 | about 242k |
| 8 | 948 to 990 | 9.0 to 9.1 | about 190k |
| 4 | 1215 to 1631 | 7.4 to 7.8 | about 182k |

The handoffs cost CPU, not wall time. A cap of 8 saves about 25% of the
daemon's CPU and 37% of the context switches at the same wall time, and
4 is too few.

No cap was set then, for three reasons. On tmpfs a blocking call takes
microseconds; on a real disk `fsync` and metadata writes take
milliseconds, and the threads in flight then buy I/O parallelism. All
concurrent sessions share the one pool. And long-lived blocking tasks
(the walk's `blocking_send`, the planner) hold a thread for a whole
session and need headroom under any cap.

**On the disk of decision 3, 2026-11-07: no cap while files are synced
one by one.** Medians of four runs with `sync_all`:

| Cap | Wall | Daemon CPU |
| --- | --- | --- |
| default | 22.5 s | 31 s |
| 64 | 229 s | 111 s |
| 16 | 373 s | 130 s |
| 8 | 520 s | 136 s |

With `sync_data` and a cap of 16: 381 s. Each blocking thread waits in
`fsync` for the next btrfs log commit, so with eight threads each commit
carries about eight files. The index feedback loop of decision 3 made it
worse; with that fixed, a cap of 8 took 334 s and a cap of 16 took
210 s, still ten times slower. Without per-file syncing a cap cost
nothing at 16 (7.8 s against 10.4 s) but varied at 8 (8.4 to 61.8 s). So
a cap became possible only together with (C1) or (B).

**Without the sync, 2026-11-08: a cap buys little, and it deadlocked the
daemon.** Six interleaved runs per cap, medians, on the 8-core machine;
every wall range was 5 to 15 s:

| Cap | Wall | Daemon CPU | Context switches |
| --- | --- | --- | --- |
| default | 6.9 s | 22.1 s | 790k |
| 64 | 7.7 s | 21.8 s | 753k |
| 32 | 8.4 s | 21.3 s | 719k |
| 16 | 7.6 s | 20.6 s | 630k |
| 12 | 8.8 s | 21.6 s | 575k |
| 8 | 8.7 s | 21.7 s | 503k |

On this machine the saving is 2 to 7% of CPU (it was 25% on the 32-core
tmpfs runs).

**The bug.** With a cap of 8, four concurrent pulls of the 31,531-file
tree hung: 1,063 files in 240 s, the daemon idle. Three finished. Every
pool thread was a session's walk (`scan::walk`) or its listing loop
(`control::spawn_listing`), each blocked on a full bounded channel for
the whole walk, while the per-file reads that would let the peer drain
those channels queued behind them. With tokio's default limit of 512
that takes 256 concurrent sessions, a number one client can open.

**The fix.** Both now run on threads of their own
(`scan::spawn_thread` in `crates/irsync-engine/src/scan.rs`, used by the
walk and by the listing loop in
`crates/irsync-engine/src/session/control.rs`; commit `d560c928`).
`crates/irsync/tests/blocking_pool.rs` pins it.

With the fix and the cap of 8, the four pulls finished in 267 to 271 s
and six pulls in 640 to 645 s, against 193 to 204 s for six pulls
uncapped: cold reads gain from many in flight.

**The ruling.** The pool stays uncapped, for that reason, and because an
export's `fsync` or a client's `--fsync` would make a capped pool ten
times slower for that session.

### 5. BBR is the default, Cubic a setting (2026-11-08)

We keep BBR as the default congestion controller and add the setting
`congestion = "cubic"`. The sending side's setting applies: the client's
for a push, the daemon's for a pull. The commit is `d0431015`.

**Why the uplink ran at a quarter of its rate.** BBR on a return path
that delays acknowledgements. The downlink cross traffic of `dsl-video`
holds up to 1280 KiB in the queue for 1 to 2 s every 2 to 4 s, so a
push's ACKs come back up to about 0.65 s late. BBR keeps no more in
flight than about twice bandwidth times minimum round trip (a few KB
here), plus an allowance for ACK aggregation that is capped at its
window. So the sender idles through each burst. The fault layer drops
nothing.

3 MiB pushes over the 1 Mbit/s uplink, in kbit/s: `dsl-video` 560;
without the cross traffic 964; without loss and jitter but with the
cross traffic 576; with Cubic 871. Cubic fills the uplink queue: about
220 queue drops a push.

BBR against Cubic, two runs each, kbit/s:

| Profile, direction | BBR | Cubic |
| --- | --- | --- |
| `dsl-video` push, 3 MiB | 498, 546 | 850, 874 |
| `dsl-video` pull, 24 MiB | 4422, 4709 | 7596, 8650 |
| `4g-vehicle` push, 8 MiB | 1273, 1240 | 1001, 1041 |
| `4g-vehicle` pull, 8 MiB | 1701, 1794 | 1088, 1283 |

Neither wins everywhere. Cubic is 1.6 to 1.8 times faster on the stable
line with cross traffic. BBR is 23 to 50% faster on the lossy 4G link.
And Cubic's full queue costs other traffic on the line about 0.5 s of
latency. With the setting, the same `dsl-video` push ran at 911 kbit/s
against 566 with the default.

**The sweep with Cubic, 2026-11-08.** After the timeout fixes of that
week what was left was speed, not correctness. A `dsl-video` push run
took about 8 times as long as a pull run (the longest, seed 6, 2234 s),
and a full default sweep took over 3 hours at `JOBS=4`. So the whole
sweep was repeated with a new rig option, `--congestion cubic`, which
writes `congestion = "cubic"` into both the daemon's and the client's
config. Same seeds, so the same networks and the same dead zones as the
BBR sweep. It took about 3 h 12 min. 40 of 40 runs and 400 of 400
iterations passed, with 99 dead zones in each `4g-vehicle` direction,
all resumed. Mean run time (10 iterations):

| | BBR | Cubic | Cubic against BBR |
| --- | --- | --- | --- |
| `dsl-video` pull | 213 s (158 to 253) | 107 s (89 to 128) | 2 times as fast |
| `dsl-video` push | 1798 s (1446 to 2234) | 1009 s (829 to 1256) | 44% less time |
| `4g-vehicle` pull | 832 s (765 to 929) | 1556 s (1294 to 1790) | 87% more time |
| `4g-vehicle` push | 1393 s (1169 to 1605) | 1768 s (1466 to 2079) | 27% more time |

The ranges do not overlap in any row. This matches the two-run
comparison at larger scale. On `4g-vehicle` pull the gap is bigger than
the 23 to 50% seen there. The longest single sync moved too: with BBR it
was a `dsl-video` push (505 s), with Cubic a `4g-vehicle` push (488 s,
seed 7, iteration 10). The wall time of the sweep hardly changed,
because the slow runs just moved from one profile to the other.

**The ruling.** BBR stays the default: a slow sync on a bad mobile link
hurts more than a slow one on a good line, and Cubic's full queue adds
latency for other traffic on the line. Users on a stable wired line who
sync a lot can set `congestion = "cubic"`.

**True today.** The sources name the client's table `[client]` and "a
host entry". Today the setting is read from `[defaults]`, from a server
entry and from `[daemon]` (`book/src/reference/configuration.md`). The
type is `Congestion` in `crates/irsync-engine/src/config/settings.rs`.
The book explains the choice for users in "Congestion control" in
`book/src/explanation/connections.md`; [#348](https://github.com/irsync-dev/irsync/pull/348) ([#336](https://github.com/irsync-dev/irsync/issues/336)) rewrote that text
without the rig's terms and uses the sweep's figures (27 to 87% longer
with Cubic on the mobile link).

A later measurement on a real link agrees with the default: on the
143 ms push of [#381](https://github.com/irsync-dev/irsync/issues/381) (2026-12-01), Cubic was no faster than BBR and
caused 4 to 6 times as many dropped packets.

### 6. Immediate ACKs stay, after a measurement on long-delay links (2026-11-08)

We keep immediate ACKs. This closes the open part of decision 2.

**Two additions to the rig** made it measurable (commit `4e1ba0d0`):

- A `long-rtt` profile: 45 ms each way (90 ms round trip), 50 Mbit/s
  down and 10 Mbit/s up, no jitter, loss or outages.
- An option `--acks <immediate|gentle|peer-default>`, which the fault
  layer takes as `acks=` in `IRSYNC_NETSIM` and applies on both sides.
  `immediate` is irsync's setting. `gentle` is every second packet
  within 1 ms. `peer-default` asks for nothing, so the peer ACKs every
  second packet or after 25 ms.

**Setup.** BBR. Many small files (up to 16K), 3 syncs per run,
`--log-level info`, `--stats`. `long-rtt`: 60000 steps, trees up to
256M, seeds 1 to 5. `dsl-video`: 20000 steps, trees up to 128M, seeds 1
to 3. The three settings of one seed and direction ran at the same time,
so they shared the machine's load. All 144 syncs passed.

Total sync time over all seeds, and the packets the client sent on pulls
(nearly all of them ACKs):

| | immediate | gentle | peer-default |
| --- | --- | --- | --- |
| `long-rtt` pull | 544 s | 507 s | 684 s |
| `long-rtt` push | 1211 s | 1216 s | 1215 s |
| `dsl-video` pull | 545 s | 559 s | 648 s |
| `dsl-video` push | 3610 s | 3756 s | 3776 s |
| client packets, `long-rtt` pull | 378,765 | 360,478 | 360,114 |
| client packets, `dsl-video` pull | 100,169 | 90,546 | 73,875 |

What it shows:

- **`long-rtt`: no difference.** In 12 of the 15 pulls all three
  settings took the same time to a tenth of a second. The totals differ
  because of three syncs where one setting stalled, a different one each
  time: `peer-default` once (193 s against 45 s), `immediate` once and
  `gentle` once (77 s against 44 s). Those stalls were a bug in noq's
  BBR; see decision 7. Pushes are held by the 10 Mbit/s uplink and are
  within 1% of each other. Immediate ACKs sent 5% more packets.
- **`dsl-video` pull: `peer-default` is slower.** It lost in 2 of 3
  seeds (343 s against 280 s, 153 s against 111 s). `immediate` and
  `gentle` were about equal, although immediate ACKs put 11% more
  packets than `gentle` and 36% more than `peer-default` on the 1 Mbit/s
  uplink.
- **`dsl-video` push: only immediate ACKs never dropped the
  connection.** `immediate` was fastest in 2 of 3 seeds. With `gentle`
  (3 syncs) and `peer-default` (5 syncs) the client logged
  `session failed error=no activity for 10 s` at the very end of the
  sync and reconnected. The daemon had already finished the session and
  answered `BadSession`, so the client started a new one, which only
  listed again and moved no files. The cause was a large final message
  (`SessionDone`), fixed on 2026-11-09, not the ACKs themselves;
  immediate ACKs only kept it under the limit. That story is in
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md). The sync
  times include the extra listing. The byte counts of those syncs are
  not usable: `--stats` covers only the last session.

The client's return traffic on pulls was 7.5 to 8% of the data bytes for
all three settings. That also holds the client's listing and requests,
so it is not a clean measure of ACK traffic.

**A limit of the rig.** The fault layer releases packets on tokio timers
of about 1 ms. At these speeds several packets arrive together and get
one ACK between them, whatever the setting. So the rig shows less extra
ACK traffic than a real link that delivers packets one at a time would.

**The ruling.** irsync keeps immediate ACKs: they cost no time on a
long-delay link and helped on the slow uplink, and their extra packets
did not slow anything down here.

**True today.** The three choices are still in the fault build:
`ack_frequency_for` in `crates/irsync-engine/src/net/endpoint.rs` and
`Acks` in `crates/irsync-engine/src/net/netsim.rs`. Since decision 11 only
the daemon asks for immediate ACKs, and the client's number is a setting,
`ack_every`.

### 7. BBR stays the default despite a stall after a quiet spell (2026-11-09)

We keep BBR for now, knowing of a bug in noq's BBR, because Cubic as the
default would cost more.

**The bug.** After a quiet spell of about 15 s with only small packets
(heartbeats, control messages), BBR takes the trickle's rate for the
link's bandwidth, and its window drops from about 1 MB to under 10 KB.
It stays there for minutes, with no loss and no congestion signal on
the link.

**Reproduced** with `long-rtt`, pull, seed 2, the three `--acks`
settings run at once (as in decision 6), iterations of 60000 steps,
256 MiB, files up to 16 KiB. With BBR about one round in three had a
sync of 394 s to over 20 min (stopped there), against about 50 s
normally. The case stalled 4 times in 12 rounds, each time with
`peer-default` (the ACK measurement had seen `immediate` and `gentle`
stall too). Stack samples showed both processes idle, so it is neither
disk nor CPU.

**Traced** with debug lines on both sides, logged every 2 s. They showed
that the daemon's sends had all handed their data to QUIC and were
waiting for acknowledgement. The client had about 30 streams open,
reading as data trickled in. No errors, retries or losses. The daemon's
path statistics then showed:

```text
13:54:29 cwnd=1007213 rtt_ms=92 cong=0 lost=0
(nothing but heartbeats for 15 s)
13:54:45 cwnd=8713    rtt_ms=95 cong=0 lost=0
13:55:03 cwnd=23184   rtt_ms=94 cong=0 lost=0
...
14:01:56 cwnd=24686   rtt_ms=95 cong=0 lost=0
```

About 20 to 30 KB a round trip is the 50 packets a second the fault
layer counted during every stall.

The sending side's debug line stays in the code as the debug-level
`sends` line (`report_sends` in
`crates/irsync-engine/src/data_stream.rs`): congestion window, round
trip, congestion events, losses, and how many sends wait for a stream,
wait for acknowledgement or move data. The client's line was dropped.
The commit is `4081f32f`.

**Cubic does not stall.** The same case with `--congestion cubic`, 8
rounds of 3 runs of 3 iterations: 72 of 72 syncs passed, the slowest
65.7 s, no stall. Iteration 3 took 57 to 66 s, against about 50 s with
BBR when BBR does not stall.

**Cause, in noq-proto 1.3.0** (1.4.0 had the same code). Two parts,
found with a test that drives noq's `Bbr3` through bulk sending, then
15 s of one packet every 500 ms, then bulk again:

1. `Connection::poll_transmit` marks a path app-limited only when it
   sent nothing (`last_packet_number.is_none() && !send_blocked`). A
   heartbeat is a packet sent, so the quiet spell is not app-limited,
   and its delivery rate counts as a bandwidth sample. Once BBR's max
   filter (two probe cycles) has dropped the earlier samples, `max_bw`
   falls to about 13 KB/s, one packet per round trip.
2. Even when told the sender is app-limited, `Bbr3::on_end_acks` clears
   its app-limited marker and does not set it again in the same call
   (an `if ... else if`), so every other heartbeat counts as a sample.
   With both cleared and re-armed, the app-limited case keeps its
   estimate, and noq's 28 BBR tests still pass.

In the simulation BBR recovers within about 6 s once bulk sending
resumes; in irsync it stayed low for minutes. Why is not known. A guess
is that irsync's traffic after the pause, many small streams each
waiting for its acknowledgements, also looks partly app-limited.

**What follows.** Cubic as the default would trade this for the losses
of decision 5 (`4g-vehicle` pulls 87% slower), so BBR stays the default
for now. The fix belongs in noq. A report with the test and the
`on_end_acks` change was drafted. Part 1 needs noq to tell "ran out of
data" from "stopped at the datagram batch limit" in `poll_transmit`.

**True today.** irsync builds against noq-proto 1.6 (`Cargo.toml`). In
the 1.6.0 source both lines read as described above. Whether the stall
still happens was not measured again, and no issue in irsync's tracker
follows the report. See "Open points".

**Also seen.** The slower syncs that were not BBR stalls (70 to 77 s
against about 50 s) were the client's delete pass. Three runs deleting
about 6900 deep paths each at the same time on one disk took 18 s, with
the network idle.

### 8. Hash 128 files at once, large ones four at a time; 16 walk threads; 128 streams (2026-11-09)

Open point 2.1(7), marked done. We set:

- `HASH_WORKERS` = 128 (`crates/irsync-engine/src/session.rs`). A file
  of at least `hasher::LARGE_FILE` (4 MiB) also takes one of
  `hasher::LARGE_WORKERS` (4) slots before its worker
  (`crates/irsync-engine/src/hasher.rs`). So long reads stay four at a
  time while small files fill the rest. Commit `060fc222`.
- `scan::WALK_THREADS` = 16 (`crates/irsync-engine/src/scan.rs`), for
  the session walk and the index warm-up, which had 4 each.
- `DEFAULT_PARALLEL` = 128, a push's default and what a daemon sends a
  pull with. The sources name it `send::DEFAULT_PARALLEL`; today it is
  in `crates/irsync-engine/src/data_stream.rs`. Commit `1f74176e`.
  Decision 19 raised it to 256.

**Setup.** A push from a source on the btrfs RAID1 pair of decision 3,
caches dropped before every run, to a daemon on tmpfs, so only the
source's reads count. Medians of three. Trees: the 31,531 files of at
most 16 KiB (321 MB); 2,048 files of 256 KiB, 512 of 1 MiB and 128 of
4 MiB (512 MiB each); and 16 files of 256 MiB. `tar cf - | cat` reads
them in 12.8, 16.3, 8.4, 5.5 and 32.7 s.

**A first push reads every file twice:** once to hash it (the client's
index has no row) and once to send it, which then mostly hits the page
cache. The hashing ran 4 files at a time, and that set the pace: 33.4 s
for the small tree, against 24.3 s for the same push with the index
filled. Walk threads and `--parallel` made no difference while hashing
was the limit.

| Hash workers | 4 | 8 | 16 | 32 | 64 | 128 |
| --- | --- | --- | --- | --- | --- | --- |
| Small tree | 33.4 s | 30.1 s | 26.1 s | 21.3 s | 19.1 s | 15.0 s |

**More is not better for large files.**

| Hash workers | 1 | 2 | 4 | 8 | 16 | 128 |
| --- | --- | --- | --- | --- | --- | --- |
| 256 MiB files | 35.8 s | 28.3 s | 26.2 s | 28.0 s | 34.3 s | 34.5 s |
| 256 KiB files | | | 9.3 s | | 7.4 s | 7.0 s |
| 1 MiB files | | | 5.5 s | | 4.1 s | 4.1 s |
| 4 MiB files | | | 4.3 s | | 4.2 s | 4.1 s |

With a few readers btrfs serves both mirrors (irsync beats `tar`). With
many long sequential reads at once the disks seek between them. Up to
1 MiB more workers help; at 4 MiB the count no longer matters.

**Before and after the hashing change.** Release builds, alternating,
three runs each, index deleted unless said:

| Tree | Before | After |
| --- | --- | --- |
| Small tree | 33.8 s | 15.1 s |
| Small tree, client CPU | 45 s | 27 s |
| Small tree, index filled | 22.8 s | 23.2 s |
| 1 MiB files | 5.4 s | 4.0 s |
| 4 MiB files | 4.3 s | 4.4 s |
| 256 MiB files | 27.1 s | 24.8 s |

The cost is memory: each worker holds a 1 MiB chunking buffer and a
chunk. Peak client RSS rose from 60 to 214 MB on the 1 MiB tree and from
271 to 399 MB on the small one. On tmpfs, where hashing is CPU-bound,
128 threads on 8 cores made the 1 MiB tree 8% slower (2.32 to 2.51 s,
five runs each); the small tree went from 6.55 to 5.81 s. The daemon
builds a hasher per session, so four sessions hashing at once fill
tokio's 512-thread blocking pool. Hash tasks never wait on each other,
so other blocking work queues behind them instead of hanging as in
decision 4.

**Walk threads and `--parallel`, from the cold disk.** Small tree:

| Walk threads, `--parallel` | Index filled, before the hashing change | Index filled, after | Index deleted, after |
| --- | --- | --- | --- |
| 4, 32 (the old defaults) | 24.3 s | 23.9 s | 15.3 s |
| 4, 128 | 20.3 s | 20.0 s | 15.5 s |
| 16, 32 | 21.5 s | 22.1 s | not run |
| 16, 128 | 15.9 s | 15.2 s | 14.9 s |

Also before the hashing change, with the index filled: `--parallel` 256
took 20.4 s and 512 took 21.5 s; 1 walk thread 27.6 s; `--parallel` 1
47.9 s. With the index deleted, hashing reads ahead of the sends, so
the counts matter less.

**`--parallel` on a long link.** A stream holds its slot until the peer
has acknowledged its last byte, so the count bounds files per round
trip, not only reads in flight. The small tree from tmpfs to tmpfs
through the netsim profile `test-wan` (100 Mbit/s each way, 80 ms round
trip, added for this):

| `--parallel` | 32 | 64 | 128 | 256 |
| --- | --- | --- | --- | --- |
| Time | 79.2 s | 40.9 s | 28.2 s | 28.7 s |

At 32 that is about 400 files a second, 32 per round trip. The bytes
alone take about 25 s at the link's rate. Client RSS was 209 MB at 32
and 218 MB at 128; client CPU 72 s at 32 and 32 s at 128.

**What 128 streams cost.** In flight the connection is bounded by its
64 MiB send and receive windows whatever the stream count, and the
receiver accepts at most 256 streams. On the disk, 16 files of 256 MiB
(four 64 MiB ranges each) took 23.4 s at 32 and 25.0 s at 128 (22.3 and
24.6 in an earlier set): 7 to 10% for files that large.

Holding ranges of at least 4 MiB to four at a time, as the hasher does,
made it worse (28.2 s at 32, 25.5 s at 128; 128 files of 4 MiB went
from 4.2 to 5.7 s) and changed nothing over `test-wan` (48.9 against
48.6 s). A send reads one chunk at a time, paced by the network, so its
reads do not thrash as the hasher's long ones do. So there is no such
limit.

**Walk threads alone: a push with nothing to send.** 200,000 files of
at most 512 bytes in 20,000 directories, filled once, then pushed again,
both trees on the hard disk, caches dropped:

| Walk threads | 1 | 4 | 8 | 16 | 32 |
| --- | --- | --- | --- | --- | --- |
| Time | 35.6 s | 26.9 s | 25.7 s | 23.9 s | 24.5 s |

Both trees on tmpfs, warm, five runs: 3.6 to 3.85 s at every count from
1 to 32. fileset saw 8 threads slower than 4 on a warm APFS SSD (the
kernel serialises metadata work); that does not show here, on Linux.

Each walk starts its own pool of 16 threads, so a daemon walking for
many sessions at once holds four times the threads it did.

**Not the cause: on-disk order.** The trees were written by `cp -a` in
directory order; irsync reads in sorted order. A copy laid out in
sorted order by rsync made `tar` faster (10.3 s) but not irsync (19 to
23 s against 16 to 26 s). The gap to `tar` is the number of reads in
flight, not their order.

**True today.** All four constants have these values. The user-facing
side is `--parallel` and the `parallel` key
(`book/src/reference/command-line.md`,
`book/src/reference/configuration.md`, and "Files in flight and
streams" in `book/src/explanation/transfer-algorithm.md`). There is no
setting for the hash workers or the walk threads.

### 9. Leave frame length prefixes as they are, for now (parked, 2026-11-15)

Parked item of section 2.2; no change was made. Frame length prefixes
are read one byte at a time, straight from the QUIC stream (`read_body`
then, `read_frame` today, in `crates/irsync-engine/src/net/frame.rs`;
the code is unchanged in this respect).

Measured on loopback, release builds: a push of 20,000 files of 1 KB
took 0.865 s (median of 8), and 0.585 s with the client's control stream
read through a 64 KiB `BufReader`, 32% faster. A no-change sync and
frames of 4 KiB and more showed no difference. The client reads about
100k small `Control` messages on that one stream, the only serial path.
The saving (about 2.8 µs per message) is far more than the read calls
cost (about 0.15 µs in a microbenchmark) and is not explained.

The fix, when it matters: hold one buffered reader for the whole life of
the control and listing streams. Not for data streams: large chunks, no
gain, 64 KiB each. Keep `Counted` under the buffer. Take care where a
stream switches readers (the daemon's `Hello`, the listing header), with
a test that no read-ahead bytes are lost. Measure over a real link
first; the network may hide most of the gain.

### 10. Warn when the kernel caps irsync's UDP buffers (2026-11-29)

We probe with a socket of our own (option B) and warn on the client,
for both machines. Issue [#375](https://github.com/irsync-dev/irsync/issues/375), pull request [#379](https://github.com/irsync-dev/irsync/pull/379).

**Why.** iroh's `netwatch` (0.20.2) asks for a 7 MiB receive and send
buffer on each UDP socket irsync uses. Linux caps a request above
`net.core.rmem_max` / `wmem_max` without an error, and Debian's default
is 208 KB. On a 143 ms link (San Jose to Europe) that made a 2.5 GB push
of 77k entries take 9m47s instead of 3m12s, with the receiver dropping
about 22,000 packets. Nothing told the user. The full table, with rsync
and `tar | nc` beside it, is under "Measured so far" in
`book/src/contributing/performance.md`.

**Goals.**

- At the start of a sync, the client prints a clear warning when its own
  kernel, or the daemon's, gave less buffer than irsync asks for.
- The warning names the machine (this client, or the server by the name
  typed) and the exact commands that fix it there.
- The daemon logs the same at startup, for its operator.
- The book explains the limit, the fix, and how to keep it after a
  reboot.

**Non-goals.**

- Changing the kernel settings for the user. irsync never runs `sudo`.
- Fixing the daemon's receive path, which still dropped about 11,000
  packets at 7 MiB. That became [#381](https://github.com/irsync-dev/irsync/issues/381).
- A setting to silence the warning. `-q` already hides warnings.

**Anti-goals.** A warning on a machine whose buffers are fine, and a
warning per session or per file.

**Design.**

- *Probe.* A function opens an IPv4 UDP socket with `socket2` (already
  in the tree), sets `SO_RCVBUF` and `SO_SNDBUF` to `REQUESTED` (7 MiB,
  the value of netwatch's `SOCKET_BUFFER_SIZE`, with a comment that pins
  it there), and reads both back. Linux reports twice what it reserved,
  so the read-back is halved there. A `set` that fails (macOS and
  FreeBSD refuse a size above `kern.ipc.maxsockbuf`) counts as capped,
  with the current size read back. Windows: no probe, no warning.
- *Client.* Probes once per run. If either size is below `REQUESTED`,
  it prints, unless `-q`, one warning on stderr in the existing
  `irsync: warning:` form.
- *Daemon.* Probes when its real sockets are bound, so the probe and
  the sockets see the same limits. It logs a warning if capped, and puts
  the result in `HelloAck` as a new field, `socket_buffers = 6`
  (receive, send, OS). The protocol was free to change: there were no
  users to stay compatible with. The client warns once per daemon per
  run.
- *Warning text.* One short paragraph per machine, in the book's style,
  with the command for that system: `sysctl -w net.core.rmem_max=...
  net.core.wmem_max=...` on Linux, `sysctl kern.ipc.maxsockbuf=...` on
  macOS and FreeBSD. The size to set is 16 MiB, which leaves room for
  the kernel's bookkeeping above 7 MiB. For the client itself the
  restart line is left out.
- *Docs.* A how-to section, "Tune the kernel for long-distance links":
  what the warning means, the commands per system, and how to keep them
  after a reboot.

Left to the builder at the time: exact names, the message layout, where
the probe lives, how tests force a capped result (CI cannot lower kernel
limits), and which book page holds the section.

**True today**, where it differs from or settles the design:

- The probe is `crates/irsync-engine/src/net/udp_buffers.rs`. The
  client calls it in `crates/irsync-client/src/lib.rs` right after it
  connects, and `crates/irsync-cli/src/cli/progress.rs` prints each
  machine's warning once.
- The daemon probes at start and again on a reload, when it binds new
  sockets (`probe_socket_buffers` in
  `crates/irsync-daemon/src/daemon.rs`).
- The field is `HelloAck.socket_buffers` in
  `crates/irsync-proto/proto/irsync/v1/common.proto`, and it raised the
  protocol version to 11.
- The design's example told the user to restart the daemon with
  `irsync pair` or `systemctl`. `irsync pair` leaves a running daemon of
  the same build alone, so it is no fix. The text now names
  `systemctl --user restart irsync` on Linux, and a restart or SIGHUP
  elsewhere. A machine's own warning says "this machine".
- Tests force a result through `IRSYNC_TEST_UDP_BUFFERS`, behind the
  `test-hooks` feature.
- `Cargo.lock` now has netwatch 0.20.3. Its `SOCKET_BUFFER_SIZE` is
  still 7 MiB, so `REQUESTED` is right. The comment that pins the number
  still names 0.20.2.
- The printed commands are `sudo sysctl -w ...` on every system, with
  the size as a number of bytes (16777216).
- The section is in `book/src/how-to/troubleshooting.md`; the field is
  described in `book/src/reference/protocol.md`.

### 11. The client asks for an ACK every tenth packet (2026-12-20)

The client now asks the daemon to ACK every tenth packet, still within
1 ms. The daemon keeps asking for every packet. This changes decisions 2
and 6 for what the client sends: a push. Issue [#384](https://github.com/irsync-dev/irsync/issues/384).

**Why.** Each ACK costs the sender CPU. In a profile of a push over a real
link, handling ACKs took 17.6% of the client's CPU. The stall of decision
2 comes from the 25 ms delay, and that stays at 1 ms.

**Measured on a real link** (2.5 GB, 77,373 entries, about 150 ms round
trip, one CPU on each machine, the builds' runs alternating). Only the
client's setting changed. Medians:

| aragorn to gimli | every packet (4 runs) | every 10th (3 runs) | every 32nd (4 runs) |
| --- | --- | --- | --- |
| Client CPU | 168.7 s | 151.1 s | 145.9 s |
| Daemon CPU (one run fewer for the first and last) | 90.0 s | 85.2 s | 84.6 s |
| Wall time | 215 s | 215 s | 219 s |
| Packets the client received | 450,000 | 225,000 | 181,000 |

In the other direction it made no difference (client CPU 62.5 s and
60.1 s, 4 runs each): that daemon took packets in large batches and
answered 1.8 million of them with about 24,000, whatever it was asked.
What the setting saves depends on how the receiving machine gets its
packets.

Every 32nd packet saved little more than every tenth, so we took the
smaller step.

**Why not the daemon too.** With the setting on both sides, the rig showed
pulls over `dsl-video` 8% slower on average over 39 seeds (95% interval:
1% faster to 18% slower; median 3% slower). That does not prove harm, and
we did not find a cause, but a pull gains nothing for #384, so it keeps
its ACKs. Pushes over `dsl-video` took the same time (8 seeds, within 3%),
and `long-rtt` showed no pattern in either direction (3 seeds).

**Small files on loopback**, the workload of decision 2, were no slower:
4475 ms against 4845 ms, medians of 10 runs on a busy machine. The
peer's default of 25 ms was no slower there either (4625 ms), so this
workload no longer shows the stall, and the test says little about it.

**Measured on a fast link:** a Mac (M4 Max) to a Linux machine on the same
network, about 930 Mbit/s by iperf3. CPU of sender / receiver, medians of 4
runs each:

| One ACK per | 8 files of 512 MiB | 2.5 GB in 37,629 files |
| --- | --- | --- |
| 1 packet | 28.8 / 77.8 s | 157 / 80.7 s |
| 10 packets | 23.0 / 44.7 s | 159 / 67.9 s |
| 32 packets | 27.6 / 44.2 s | 168 / 66.8 s |
| 64 packets | 30.6 / 46.2 s | 172 / 65.9 s |
| 1 ms, no count | 27.5 / 44.5 s | 169 / 67.6 s |

Other work on the Linux machine disturbed some of the runs. The time taken
showed no clear difference between the settings. Ten packets took most of
what there was to save; more saved the receiver almost nothing and the
sender nothing.

**A fixed number, not an adaptive one.** The 1 ms already adapts to slow
links: below about 115 Mbit/s fewer than ten full packets arrive in 1 ms, so
the timer decides, and above it the count does. The table shows nothing left
for a number that grows with the speed to save, at least up to 1 Gbit/s. noq
also takes the number once, when the connection is set up, and has no call
to change it later.

**The setting.** `ack_every`, in `[defaults]` and `[servers.NAME]`, is the
number of packets per ACK: 10 unless set, at least 1. It has no
command-line flag, like `congestion`, and the daemon has none, since pulls
keep an ACK for every packet. Not measured: links above 1 Gbit/s, and a
Linux sender at this speed. The setting is there to try them.

### 12. The size of a send batch stays as it is (2026-12-20)

The client hands the kernel only about four packets per call, although noq
allows ten. We tried two changes, in noq itself, on the link of decision 11
(aragorn to gimli, 2.5 GB, 77,373 entries), and took neither:

| | Runs | Wall time | Client CPU |
| --- | --- | --- | --- |
| As it is | 2 | 217 s | 163 s |
| BBR allows ten packets per batch, not 1 ms of data | 2 | 219 and 232 s | 159 and 166 s |
| The pacer waits until ten packets may be sent | 2 | 563 and 745 s | 214 and 233 s |
| Both | 2 | 690 and 757 s | 210 and 228 s |

A larger limit alone changed nothing: batches stayed at about the same
size. Making the pacer wait made the push about three times slower and used
more CPU. We did not look for the reason.

### 13. A small file takes two blocking calls, not four (2026-12-20)

A received file that arrives in one piece is handed to a blocking thread
twice: to be opened and written, and to be placed. Issue [#451](https://github.com/irsync-dev/irsync/issues/451). Two more
handoffs went, neither of which had to touch the disk:

- **Checking the chunk's hash.** The call that writes the piece now hashes
  it too.
- **`verify`.** It only compares two hashes, unless `--fsync` or
  `--inplace` gives it work on the disk. Then it is still a blocking call.

No disk work moved to the network threads, which had made a push 15%
slower in [#381](https://github.com/irsync-dev/irsync/issues/381). Placing stays a call of its own (decision 1).

| Medians, builds alternating | Runs each | Before | After |
| --- | --- | --- | --- |
| 30,000 small files over loopback, daemon on one CPU: thread switches | 6 | 387,000 | 268,000 |
| The same: daemon CPU | 6 | 6.2 s | 5.9 s |
| gimli to aragorn, 2.5 GB, 77,373 entries: daemon CPU | 6 | 100.5 s | 96.9 s |
| The same: push time | 6 | 196 s (193-199) | 183 s (178-208) |

The push times vary too much to call the push faster; it is not slower.

### 14. The Linux build keeps musl's allocator (2026-12-20)

The released Linux programs are static musl builds ([ADR-0027](ADR-0027-release-flow-and-branches.md)), and
musl's allocator gets every large block from the kernel and gives it back
when it is freed. noq takes one new block for every batch of packets it
receives, so a daemon paid for that all the time. In a profile of a plain
receive, about 16% of the CPU went there. Issue [#737](https://github.com/irsync-dev/irsync/issues/737).

We switched `irsync` built for musl to mimalloc, and took it out again
the same day: it saved the daemon CPU, but a pushing client then used
several times the memory. The switch had been measured with the new build
on the daemon's side only. It was never in a release.

A client on gimli (one CPU, 967 MiB of memory, no swap) pushing the
2.5 GB tree, the same source built with each allocator. A run was stopped
at 500 MiB or after the time given:

| Client build | Peak memory | Run |
| --- | --- | --- |
| musl's allocator | 164 MiB | 75 s |
| mimalloc | over 500 MiB | stopped after 11 to 12 s (2 runs) |
| mimalloc, `MIMALLOC_ALLOW_THP=0` | over 500 MiB | stopped after 10 s |
| mimalloc, `MIMALLOC_PURGE_DELAY=0` | 469 MiB | 60 s |
| mimalloc, both | 478 MiB | 60 s |

Without the limit, one push with mimalloc on both sides finished at
638 MiB, and in the next the kernel killed the client for want of memory.
One program is both client and daemon, so the daemon cannot have an
allocator of its own.

What it did for the daemon:

Receiving alone, with no files: 2 GB from gimli to aragorn (one CPU), CPU
of the whole machine per GB. From `crates/irsync/examples/stream_probe.rs`;
medians of 3, builds alternating:

| | CPU per GB |
| --- | --- |
| Plain TCP, not encrypted | 1.1 s |
| irsync's QUIC, musl's allocator | 11.6 s |
| The same, built with `opt-level = 3` | 10.9 s |
| The same, mimalloc | 9.6 s |
| Both | 9.2 s |

About a third of the QUIC cost is the kernel's work per packet. aragorn's
network card merges TCP packets, but not UDP ones. How many packets the
receiver acknowledges made no difference to it.

Full pushes of the 2.5 GB tree of 77,373 entries; medians of 4, builds
alternating:

| Daemon build | Daemon CPU | Push time | Peak memory |
| --- | --- | --- | --- |
| musl's allocator | 104.0 s | 201 s | 188 MiB |
| mimalloc | 92.9 s | 185 s | 281 MiB |
| musl's allocator, `opt-level = 3` | 97.4 s | 196 s | 196 MiB |
| mimalloc, `opt-level = 3` | 92.6 s | 181 s | 273 MiB |

- **`opt-level` stays `"s"`.** `3` saves the daemon about 6% of its CPU,
  and the program would be 49% larger (34.0 MB against 22.8 MB).
- **Smaller blocks in noq** were tried instead: 8% less CPU in the
  receive test, against 15% for mimalloc in the same round. It needs no
  new allocator, but noq would have to take the change. It is what is left
  to try.

### 15. The index is written every 500 ms, not every 10 (2026-12-20)

A push of the 2.5 GB tree made the daemon write about 730 MB more to disk
than the files hold, and its index ends at about 50 MB. Issue [#455](https://github.com/irsync-dev/irsync/issues/455).
A trace of one push (`strace`, writes by file) showed where it goes:

- **The index's WAL**, the log SQLite writes changes to first: 484 MB.
- **The database file**, copied there from the WAL in 113 checkpoints:
  194 MB.
- **Rounding**, about 150 MB: the file system stores each of the 63,372
  files in whole 4 KiB blocks. Nothing in irsync can change that.

A commit writes every page it touches in full. The writer thread gathered
entries for 10 ms, on this link a handful of files, and the hash of each
chunk lands on a random page of its index. So the same pages were written
many times over.

The writer now gathers for 500 ms (`LINGER`), or 1,024 entries as before,
and a checkpoint waits for 4,000 pages instead of SQLite's 1,000
(`CHECKPOINT_PAGES`). Pushes from gimli to aragorn, a fresh index each;
`write_bytes` of the daemon less the files in whole blocks (2,672 MB):

| Gathering | Checkpoint at | Runs | Index writes |
| --- | --- | --- | --- |
| 10 ms | 1,000 pages | 2 | 582 and 585 MB |
| 10 ms | 4,000 pages | 1 | 561 MB |
| 100 ms | 1,000 pages | 1 | 462 MB |
| 500 ms | 1,000 pages | 2 | 355 and 367 MB |
| **500 ms** | **4,000 pages** | 3 | 299, 316 and 318 MB |
| 1 s | 4,000 pages | 1 | 261 MB |
| 2 s | 4,000 pages | 1 | 230 MB |

Daemon CPU and push time did not change beyond what varies from run to
run. A flush still commits at once, so whatever waits for the index does
not wait longer.

What it costs:

- **A crash loses up to 500 ms of entries** instead of 10. The files are
  there; they are hashed again. That is why it is not 2 s.
- **A repeat of a file is found a little later.** The receiver copies a
  chunk it already has only once the index knows it. In the worst case
  tried (loopback, 4,000 files of 1,000 contents, the copies about 100 MB
  apart), that sent 444.5 MB instead of 432 to 441 MB.

### 16. The index's writer thread is woken once per batch (2026-12-20)

During a push of the 2.5 GB tree, at least a tenth of the daemon's CPU
went to threads waking each other up. Issue [#735](https://github.com/irsync-dev/irsync/issues/735). A profile of
a build with frame pointers on glibc (musl's `syscall` hides who calls
`futex`) showed four wake-ups per small file: three handoffs to the
threads that do the disk work, and one to the index's writer thread.

The writer gathers entries for 500 ms (decision 15), yet each entry
came through a channel that woke the thread, only for it to add the entry
to a batch that was not due. The queue is now a list under a lock: the
thread is woken for the first entry of a batch, a full batch, a flush and
shutdown, and sleeps through the rest.

Pushes from gimli to aragorn, a fresh index each, medians of 4 rounds in
turn:

| | Daemon CPU | Thread switches | Push time |
| --- | --- | --- | --- |
| Before | 95.5 s | 711,000 | 160 s |
| **After** | **89.1 s** | **525,000** | 156 s |

Over loopback (30,000 small files, the daemon on one CPU, 6 rounds),
thread switches fell from 281,000 to 187,000 and daemon CPU from 4.87 s
to 4.40 s.

What was looked at and left:

- **The disk handoffs** stay as they are. Joining a file's steps into one
  handoff made a push slower (decision 1, #451).
- **tokio wakes a disk thread while it still holds the lock** that thread
  needs, so on one CPU the woken thread runs, finds the lock taken and
  sleeps again. tokio 1.54's sharded queue
  (`TOKIO_UNSTABLE_SHARDED_BLOCKING_QUEUE`) wakes after unlocking. On the
  link it cut thread switches by another 7% but no CPU (89.9 s), so it is
  not used.

### 17. The client's sync runs as a task, not on the main thread (2026-12-21)

A push of the 2.5 GB tree from aragorn (one CPU) to gimli switched the
client's threads 1.4 million times, 22 per file, for about 13% of its
CPU. Issue [#384](https://github.com/irsync-dev/irsync/issues/384). A
record of where the threads blocked (`perf` on the `context-switches`
event, a glibc build with frame pointers) put a fifth of them on the
main thread: the command line ran the whole sync inside `block_on`, so
each wake-up of the sync woke the main thread, which handed the work on
to a worker. The sync is now a task of its own on the workers, and the
main thread waits for it once.

aragorn to gimli, 6 rounds in turn:

| | Client CPU, median | Thread switches | Push time, median |
| --- | --- | --- | --- |
| Before | 150.0 s | 1,383,000 | 217 s |
| **After** | **149.4 s** | **847,000** | 216 s |

Paired by round, the client used 5 to 9 s less CPU in 4 of the 6 (about
3.5%), 5 s more in one, and one round was slow throughout (331 s). The
switches fell by the same 39% in every round. The rest of the switches
are the workers and disk threads going idle and coming back, and disk
reads.

### 18. On macOS, at most two opens at once below a root (2026-12-21)

A push of 37,625 files (2.4 GB) from a Mac (M4 Max) to Linux over the
1 Gbit/s LAN took 25 s and about 67 s of the Mac's CPU, 56 s of it in
the kernel. rsync over ssh needs 4.8 s. Issue [#1051](https://github.com/irsync-dev/irsync/issues/1051).

The sender hashes up to 128 files at once and sends up to 128, each step
on a thread of tokio's blocking pool, which grew to about 400 threads.
Every file is opened nine times: three times (hash, `lstat`, send) the
root, the directory below it and the file. `sample` put `openat` far ahead
of every other system call. The kernel time grew with the opens running
at once, not with their number: a cap on the blocking pool gave 24 s of
kernel time with one thread, 30 s with four, 40 s with eight and no change
with 16 or more; opening the root once and keeping it gained little (44 to
53 s). On macOS concurrent opens wait on locks the process shares.

So the opens in `fs::safe` (a directory below a root, and a file in it)
pass a gate: at most `concurrent_opens` at once, a top-level key of
`irsync.toml`; `0` is no limit. Reads, hashing and sending stay as
parallel as before. A sync sets it from the config, the daemon at start
and on every reload.

The Mac to eowyn, data in the page cache, 5 rounds in turn:

| | Push | Kernel CPU | User CPU |
| --- | --- | --- | --- |
| No limit (before) | 25.0 s | 56.3 s | 10.6 s |
| **Two at once** | **24.1 s** | **23.0 s** | 10.4 s |

One at a time gave about 19 s of kernel time, four 27 to 34 s.

On Linux the gate gains nothing. eowyn pushing the same tree from ZFS to
its own daemon, 3 rounds: with no limit 12.4 s and 43.6 s of client CPU,
with two 14.1 s and 44.9 s, with eight 13.3 s and 44.8 s. The default is
two on macOS and no limit everywhere else.

What was looked at and left:

- **Batched UDP sends** (`sendmsg_x`, which noq-udp has and netwatch never
  turns on) changed nothing on the Mac's CPU.
- **A smaller blocking pool** saves less than the gate (30 s with four
  threads) and caps all blocking work, which risks a deadlock where one
  blocking task waits for another.
- **Fewer opens per file** would cut the work itself; the sender would have
  to keep a file open from its hash to its send.

The risk: on a slow filesystem, such as a network share where an open
waits milliseconds for the server, two at a time can make a push slower.
`concurrent_opens` is there for that; not measured.

### 19. 256 streams, not 128 (2026-12-22)

A push of a Debian `/usr` (113,299 entries, 87,482 files, 2.5 GB) from
Linux to a server with one CPU, 170 ms away, took 151 s; rsync over ssh
took 216 s. Issue [#1111](https://github.com/irsync-dev/irsync/issues/1111).
The sender's `sends` debug line showed all 128 streams waiting for the
receiver's acknowledgement. A stream holds its slot for at least a round
trip, so 128 streams carry at most about 750 files a second at 170 ms.
The `test-wan` measurement of decision 8 did not show this: at 80 ms
the bytes, not the files, set its pace.

The same tree from eowyn to a daemon on eowyn pinned to one CPU, through
the netsim profile `test-far` (1 Gbit/s each way, 170 ms round trip,
added for this), one run each:

| `--parallel` | 128 | 256 | 512 | 1024 | 2048 |
| --- | --- | --- | --- | --- | --- |
| Time | 86 s | 57 s | 56 s | 59 s | 58 s |

With no delay the push takes 43 s. Raising the receiver's limit of 256
streams at once to 2048 changed nothing above 256: there the receiver's
one CPU sets the pace. So the default is 256, what the receiver accepts.

Over the real link the server, a small virtual machine, gained nothing
(152 s at 256): it is itself the limit there, which #1111 follows.

The cost is what decision 8 measured at 128 against 32: files of
256 MiB from a spinning disk 7 to 10% slower, since more long reads run
at once. Not measured again at 256.

### 20. The Linux build uses jemalloc (2027-01-01)

Decision 14 left musl's allocator in place because mimalloc cost a
client too much memory. A profile of [#1352](https://github.com/irsync-dev/irsync/issues/1352) still found musl's allocator at
about 4% of the CPU of either side in a first copy, and about 10% of a
daemon's in a re-sync. Issue [#1395](https://github.com/irsync-dev/irsync/issues/1395) tried four others, with the client's
memory as the first check.

A client on gimli (one CPU, 967 MiB of memory, no swap) pushing the
2.5 GB `/usr` tree to a daemon on aragorn (one CPU), the same build on
both sides, a fresh index each. Peak memory is the client's largest
resident size (`VmHWM`), read every 0.2 s; a run was stopped at 500 MiB.
Decision 14's 164 MiB was taken another way and is not comparable.

| Client build | Peak memory |
| --- | --- |
| musl's allocator | 187 and 188 MiB |
| jemalloc (`tikv-jemallocator` 0.8) | 212 and 217 MiB |
| jemalloc, freed memory returned after 1 s | 209 MiB |
| jemalloc built for 64 KiB pages | 247 and 259 MiB |
| mimalloc 3.7 | over 500 MiB, stopped after 16 s |
| mimalloc 3.7, `MIMALLOC_PURGE_DELAY=0`, `MIMALLOC_ARENA_EAGER_COMMIT=0`, `MIMALLOC_ALLOW_THP=0` | 411 MiB |
| rpmalloc 0.2 | crashes at start |

snmalloc was not built: it needs a C++ compiler for musl, which the
build machines do not have.

jemalloc against musl's allocator, the same push; medians of 3 first
copies and of 5 re-syncs with nothing changed, builds alternating. CPU is
user and system time:

| | musl's allocator | jemalloc |
| --- | --- | --- |
| Daemon CPU, first copy | 91.6 s | 85.2 s |
| Client CPU, first copy | 58.8 s | 58.3 s |
| Daemon CPU, re-sync | 6.2 s | 4.5 s |
| Client CPU, re-sync | 2.8 s | 2.1 s |
| Re-sync time | 7.0 s | 5.4 s |

The first copies took 113 to 126 s with either build; that varies too
much to call them faster.

A second round on 2027-01-01 measured the final build: current `main`
against this change, the same push, medians of 3 first copies and 6
re-syncs. The client's peak was 198 and 189 MiB with musl's allocator
and 221 and 216 MiB with jemalloc.

| | musl's allocator | jemalloc |
| --- | --- | --- |
| Daemon CPU, first copy | 86.7 s | 84.8 s |
| Client CPU, first copy | 55.8 s | 57.2 s |
| Daemon CPU, re-sync | 5.6 s | 4.2 s |
| Client CPU, re-sync | 2.6 s | 2.0 s |
| Re-sync time | 6.2 s | 5.0 s |

jemalloc's numbers came out nearly the same as in the first round;
musl's first copies came out cheaper. So a daemon saves 2 to 7% of its
CPU in a first copy, and about a quarter in a re-sync. The client's
first-copy CPU differs by less than it varies.

On arm64 the gain is larger and so is the cost. A third round on
2027-01-01 ran both sides on one arm64 machine (ci-deb-a64-l-2: Debian
13, kernel 6.12 with 4 KiB pages, 2 CPUs), the daemon on one CPU and the
client on the other, over loopback, pushing the same `/usr` tree. It
compared `main` before this change, this change, and this change built
for 4 KiB pages; medians of 5 first copies and 10 re-syncs, builds
alternating. Peak memory is the client's largest resident size, from
`getrusage`.

| | musl's allocator | jemalloc, 64 KiB pages | jemalloc, 4 KiB pages |
| --- | --- | --- | --- |
| Client peak, first copy | 183 to 194 MiB | 300 to 327 MiB | 227 to 267 MiB |
| Client peak, re-sync | 59 to 61 MiB | 132 to 144 MiB | 103 to 107 MiB |
| Daemon CPU, first copy | 12.7 s | 10.8 s | 11.0 s |
| Client CPU, first copy | 13.5 s | 11.7 s | 11.9 s |
| First copy time | 18.8 s | 16.6 s | 17.1 s |
| Daemon CPU, re-sync | 0.90 s | 0.73 s | 0.73 s |
| Client CPU, re-sync | 0.67 s | 0.53 s | 0.55 s |

So on arm64 both sides save 13 to 15% of their CPU in a first copy and
about a fifth in a re-sync, and a build for 64 KiB pages costs a client
about 130 MiB more at its peak. The page size is about 80 MiB of that, and
saves no CPU.

A fourth round on 2027-01-02 ([#1468](https://github.com/irsync-dev/irsync/issues/1468)) looked for a cheaper arm64 build, on
the same machine in the same way, with a copy of its `/usr` (1.9 GB,
56,803 entries). Client peak, medians of 5 first copies and 10 re-syncs:

| Client build | First copy | Re-sync |
| --- | --- | --- |
| musl's allocator | 170 MiB | 46 MiB |
| jemalloc, 4 KiB pages | 217 MiB | 77 MiB |
| jemalloc, 16 KiB pages | 264 MiB | 87 MiB |
| jemalloc, 64 KiB pages | 295 MiB | 107 MiB |

The CPU times of the three jemalloc builds differed by less than they vary.
jemalloc's settings helped little. With 64 KiB pages, two arenas did
nothing, and two arenas with a thread cache for blocks up to 4 KiB only
(`narenas:2,tcache_max:4096`) saved about 40 MiB, which still leaves more
than the 4 KiB build takes. With 4 KiB pages, a cache for blocks up to
1 KiB only saved about 10 MiB.

The build chosen from this, jemalloc for 4 KiB pages with a check of the
page size at start, against the build before it; again medians of 5 first
copies and 10 re-syncs, builds alternating:

| | musl's allocator | jemalloc, 64 KiB pages | jemalloc, 4 KiB pages, with the check |
| --- | --- | --- | --- |
| Client peak, first copy | 162 MiB | 300 MiB | 208 MiB |
| Client peak, re-sync | 46 MiB | 106 MiB | 78 MiB |
| Daemon peak | 121 MiB | 320 MiB | 228 MiB |
| Daemon CPU, first copy | 7.3 s | 7.1 s | 7.0 s |
| Client CPU, first copy | 8.3 s | 8.0 s | 7.8 s |
| Daemon CPU, re-sync | 0.46 s | 0.39 s | 0.37 s |
| Client CPU, re-sync | 0.44 s | 0.38 s | 0.37 s |

Both sides saved less CPU in a first copy than in the third round, 4 to
5%; a re-sync still saved 16 to 20%.

It was also started on emulated arm64 machines with a 16 KiB kernel
(Debian's 6.12) and a 64 KiB one (Ubuntu's 7.0), and a push over loopback
there made an equal copy. Without the check, the 4 KiB build stops at
start on both, and the 16 KiB build on the 64 KiB kernel.

`irsync` built for musl now uses jemalloc. Other builds, and
`fileset`, keep their system's allocator.

- **Its settings stay jemalloc's own.** Returning freed memory after 1 s
  instead of 10 s saved nothing that could be measured.
- **The arm64 build is made for 4 KiB pages, and checks at start**
  (2027-01-02; before that it was made for 64 KiB). jemalloc takes the page
  size of the machine that builds it and does not work on a kernel with
  larger pages, and some arm64 kernels use 16 KiB (the Raspberry Pi 5's
  default, Asahi) or 64 KiB. So `irsync` reads the page size before its
  first allocation, and where it is larger than 4 KiB it uses musl's
  allocator: no faster there than before jemalloc, but it works. A build for
  64 KiB pages works everywhere, for about 90 MiB more at a client's peak on
  every arm64 machine; one for 16 KiB costs about 50 MiB more and still needs
  the check. The setting is in `.cargo/config.toml`, the check in
  `crates/irsync/src/allocator.rs`. x86_64 kernels use 4 KiB pages.
- **Where jemalloc is not used, its messages are turned off.** It sets
  itself up before `main` whether it is used or not, and would print
  "Unsupported system page size" at every start.
- **The arm64 build's C code is compiled with `-mno-outline-atomics`.**
  GCC there turns atomic operations into calls to helpers in libgcc,
  which need glibc's `__getauxval`. With musl those do not link, and
  jemalloc's configure script stops for want of atomics. The setting is
  in `.cargo/config.toml` too, and covers SQLite's C code as well.
- **`tools/typecheck-target.sh` hands jemalloc an empty library:** its
  configure script cannot work with the stand-in compiler, and a check
  never links.

## Consequences

### What gets better

- A push of many small files to a spinning disk takes about 60% less
  time without the per-file fsync (10.4 s against 22.5 s).
- A first push from a cold spinning disk takes less than half the time
  (33.8 s to 15.1 s for the small tree).
- On a link with an 80 ms round trip, a push of many small files is
  nearly three times as fast with 128 streams as with 32 (28.2 s against
  79.2 s).
- The 25 ms ACK stalls are gone; the same push on loopback fell from
  about 3.0 s to about 2.0 s.
- Concurrent sessions can no longer hang the daemon by filling the
  blocking pool with walks.
- A user on a steady wired line with a busy download can halve sync
  times with one setting.
- A capped UDP buffer, which cost a factor of three on a long link, is
  now named with its fix.
- A push costs the client about 10% less CPU when the daemon's machine
  takes packets in small batches (decision 11).
- The index writes about 46% less to disk during a large push
  (decision 15).
- A daemon on Linux uses 2 to 7% less CPU in a first copy on x86_64 and
  4 to 15% less on arm64, and a fifth to a quarter less in a re-sync
  (decision 20).

### What gets worse, or harder

- By default a power loss or kernel crash in the seconds after a run can
  leave a file with the right size and time but wrong content, and the
  quick check does not notice. Only `-c` does. This is rsync's default
  too, but it is weaker than what irsync did before 2026-11-08.
- With `--fsync`, a push to a spinning disk takes about twice as long.
- More memory on the sender: peak client RSS rose by about 130 to 155 MB
  with 128 hash workers.
- On a CPU-bound source (tmpfs, 8 cores) 128 hash threads made a tree of
  1 MiB files 8% slower.
- Files of 256 MiB from a spinning disk are 7 to 10% slower with 128
  streams than with 32.
- A daemon holds 16 walk threads per walking session, four times as
  many as before, and its blocking pool can grow to 512 threads. The
  handoffs between those threads cost CPU: a cap of 8 would have saved
  25% of the daemon's CPU on a 32-core machine.
- On a pull, immediate ACKs put more packets on the return path: 5% more
  on the 90 ms link, and 36% more than the peer's default on a 1 Mbit/s
  uplink.
- With BBR, a push up a line whose download is busy uses about half the
  uplink.
- A crash loses up to 500 ms of index entries, and a repeated file is
  found in the index up to 500 ms later (decision 15).
- A push of many small files makes the daemon switch threads about a
  quarter less often, for about 7% less CPU (decision 16).
- A push switches the client's threads about 40% less often, for at
  most a few percent less CPU (decision 17).
- On macOS a push of many small files costs the Mac half the CPU it did;
  on a slow network share it may be slower unless `concurrent_opens` is
  raised (decision 18).
- A client on Linux takes about 25 MiB more memory at its peak in a
  large push on x86_64, and about 45 MiB more on arm64 (decision 20).
- On an arm64 kernel with 16 or 64 KiB pages irsync uses musl's allocator,
  and saves none of that CPU (decision 20).
- jemalloc is C code built from source, with its own configure script,
  in every Linux build (decision 20).

### Risks

- **The BBR stall.** After about 15 s of only small packets a sync can
  crawl for minutes. Seen in about one round in three of one rig case.
  The sign is the debug-level `sends` line showing a congestion window
  far below the link's capacity with no losses. The way out for a user
  is `congestion = "cubic"`.
- **The fsync choice was measured on one file system.** btrfs merges
  concurrent fsyncs into one log commit. ext4 and XFS behave
  differently and are unmeasured.
- **The worker counts were measured on one machine and one pair of
  disks,** on Linux. macOS, Windows and SSDs are unmeasured ([#391](https://github.com/irsync-dev/irsync/issues/391)).
- **`REQUESTED` is a copy of a number in netwatch.** If netwatch
  changes its buffer size, the probe warns wrongly or not at all. A
  comment in the code pins the source; nothing checks it.
- **A capped pool is a trap.** Anyone who sets `max_blocking_threads`
  later must first read decision 4: with `--fsync` a cap made a push ten
  times slower.

### Open points

- **The noq BBR bug** is not fixed upstream as far as this record knows.
  A report was drafted on 2026-11-09; whether it was sent is not
  recorded. The two code patterns are still in noq-proto 1.6.0.
- **Why BBR stays low for minutes in irsync,** when the simulation
  recovers in about 6 s, is not known.
- **No parent-directory fsync after the rename,** also not with
  `--fsync`. Listed as a deferred minor item of open point 2.1(5).
- **`sync_data` instead of `sync_all`** for `--fsync`: named, measured
  as within the noise, not adopted.
- **ext4 and XFS** with and without the fsync: unmeasured.
- **Why folding `place` into the last write was slower** (R42):
  unconfirmed.
- **The CPU cost of the blocking pool's handoffs** stays. [#384](https://github.com/irsync-dev/irsync/issues/384) and
  [#538](https://github.com/irsync-dev/irsync/issues/538) hold the wider goal.
- **The buffered control-stream reader** (decision 9): parked, 32% on a
  loopback push of small files.
- **The real extra ACK traffic** on a link that delivers packets one at
  a time: the rig cannot show it.
- **The size in the warning can be too low on macOS and FreeBSD,** and
  five smaller points from the review of [#379](https://github.com/irsync-dev/irsync/pull/379): [#380](https://github.com/irsync-dev/irsync/issues/380).
- **Showing the UDP buffers and how full they are** in the live block:
  [#382](https://github.com/irsync-dev/irsync/issues/382), done in
  [ADR-0058](ADR-0058-udp-buffer-use-in-the-live-block.md).
- **Whether slow timers on macOS make BBR underrate a link:** [#505](https://github.com/irsync-dev/irsync/issues/505).

## Impact

- **Users:** `--fsync` and the export key `fsync` (default off).
  `congestion = "bbr" | "cubic"` in `[defaults]`, a server entry and
  `[daemon]`. The default of `--parallel` and `parallel` is 256 (was
  128, and 32 before that). A new warning on stderr when a kernel caps the UDP buffers;
  `-q` hides it.
- **Wire protocol:** `Hello.fsync` carries `--fsync` to a receiving
  daemon. `HelloAck.socket_buffers` carries the daemon's probe; it
  raised the protocol version to 11. Immediate ACKs use QUIC's
  ACK-frequency extension and change no irsync message.
- **Stored state:** none. The export key `fsync` is new in
  `irsync.toml`.
- **Security:** none. A client can open enough sessions to fill the
  blocking pool; since decision 4 that slows a daemon but no longer
  hangs it.
- **Platforms:** the UDP probe runs on every system but Windows. Linux,
  macOS and FreeBSD are named in the result; any other Unix is reported
  as `OtherUnix` and gets the `kern.ipc.maxsockbuf` command, which may
  not be right there. irsync is not built or tested for such a system.
  On macOS `--fsync` does not flush the drive's write
  cache. All measurements are from Linux.
- **Dependencies:** `socket2` is named directly for the probe; netwatch
  already used it. The BBR bug is in noq-proto. `tikv-jemallocator`
  (jemalloc, C code, BSD-2-Clause; the crate MIT or Apache-2.0) is in the
  musl builds only.
- **Performance:** see the tables above.
- **Documentation:** `book/src/reference/command-line.md` (`--fsync`,
  `--parallel`), `book/src/reference/configuration.md` (`fsync`,
  `congestion`, `parallel`), `book/src/explanation/connections.md`
  ("Congestion control"), `book/src/explanation/correctness.md`,
  `book/src/how-to/troubleshooting.md` ("Tune the kernel for
  long-distance links"), `book/src/reference/protocol.md` and
  `book/src/contributing/performance.md`.

## Implementation

All of it is built. The commits of 2026-11-05 to 2026-11-09 went
straight to `main`, before the project used pull requests. The decision
log named some builds by short hashes (`f80a77e`, `ffea8b1`, `ac13135`,
`d89c63e`, `e9ce098`, `8ed0392`, `88a06c9`, `8cefd29`) that today's
history no longer has; the commits named in this ADR are today's.

- Immediate ACKs: `b0ae0174` (2026-11-07). Every tenth packet from the
  client: `ack_every` in `crates/irsync-engine/src/net/endpoint.rs` and
  `crates/irsync-engine/src/config/` (2026-12-20), for [#384](https://github.com/irsync-dev/irsync/issues/384).
- `--fsync` and no flush by default: `490dc12e` (2026-11-08). The
  export flag `irsync export add --fsync`: [#303](https://github.com/irsync-dev/irsync/pull/303).
- Walk and listing on threads of their own: `d560c928` (2026-11-08).
- The `congestion` setting: `d0431015`; the rig's `--congestion`:
  `164c18b6` (2026-11-08).
- The `long-rtt` profile and `--acks`: `4e1ba0d0` (2026-11-09).
- 128 hash workers, large files four at a time: `060fc222`; 16 walk
  threads and 128 streams: `1f74176e` (2026-11-09).
- The `sends` debug line: `4081f32f` (2026-11-09).
- 256 streams and the `test-far` profile: for [#1111](https://github.com/irsync-dev/irsync/issues/1111) (2026-12-22).
- The UDP buffer warning: [#379](https://github.com/irsync-dev/irsync/pull/379) (2026-11-29), for [#375](https://github.com/irsync-dev/irsync/issues/375).
- The book's congestion text for users: [#348](https://github.com/irsync-dev/irsync/pull/348), for [#336](https://github.com/irsync-dev/irsync/issues/336).

### How we know it works

- `crates/irsync/tests/blocking_pool.rs` runs concurrent pulls on a
  runtime whose blocking pool is exactly as large as the walks would
  need, and fails if they hang. [#42](https://github.com/irsync-dev/irsync/pull/42) gave it time to finish on a busy
  disk. [#101](https://github.com/irsync-dev/irsync/pull/101) records that noq-proto 1.4.0 broke it for another reason
  (a limit on unread stream data), which is why that version was
  skipped. [#266](https://github.com/irsync-dev/irsync/pull/266) keeps tokio's paused clock still while a walk thread
  works in the in-process network tests. [#378](https://github.com/irsync-dev/irsync/pull/378) made its pulls dry runs
  on Windows.
- `crates/irsync/tests/udp_buffers_e2e.rs` runs the real binaries with a
  forced probe result; the unit tests in
  `crates/irsync-engine/src/net/udp_buffers.rs` cover the Linux halving
  and the wording; `crates/irsync-proto/tests/golden_bytes.rs` pins the
  field's bytes.
- `crates/irsync/tests/recv.rs` covers the receiver with and without
  the flush.
- The speed decisions rest on the benchmark runs recorded above, not on
  tests. Nothing in CI fails when a default gets slower.
  `tools/bench-link.sh` (see `book/src/contributing/performance.md`)
  repeats the comparison against rsync and `tar | nc` on a real link,
  and `irsync-netstress` with `--congestion` and `--acks` repeats the
  rig runs (`book/src/contributing/netstress.md`).

### When to revisit

- noq fixes the app-limited handling in its BBR, or exposes a gain to
  tune: measure the `long-rtt` pull and the `dsl-video` push again.
- A measurement on ext4 or XFS, or on NVMe, shows a different cost for
  the per-file fsync: reconsider (C1), `sync_data` and the default.
- A measurement on macOS, Windows or an SSD ([#391](https://github.com/irsync-dev/irsync/issues/391)) shows that 128
  hash workers, 16 walk threads or 256 streams hurt there.
- An off-CPU profile explains R42: reconsider the cap on the blocking
  pool, since fewer handoffs change what a cap saves. Decision 13 already
  cut them, and the cap was not measured again.
- A real link shows that immediate ACKs cost upload capacity: measure
  the gentle setting there.
- Another allocator is proposed for the musl build: measure the memory of
  the client as well as the daemon, on a machine with 1 GB.
- netwatch changes `SOCKET_BUFFER_SIZE`: update `REQUESTED`.
- Small-file pushes over a real link are held by the client's control
  stream: build the buffered reader of decision 9.

## References

- [#375](https://github.com/irsync-dev/irsync/issues/375): the capped UDP buffers, with the A/B test on the 143 ms link.
  [#379](https://github.com/irsync-dev/irsync/pull/379) carried out the warning.
- [#381](https://github.com/irsync-dev/irsync/issues/381): the drops that remained at 7 MiB. Its result: the one-CPU
  server was saturated; BBR stays the default there too.
- [#380](https://github.com/irsync-dev/irsync/issues/380) and [#382](https://github.com/irsync-dev/irsync/issues/382): follow-ups of the warning.
- [#336](https://github.com/irsync-dev/irsync/issues/336) and [#348](https://github.com/irsync-dev/irsync/pull/348): the book's text on choosing Cubic.
- [#384](https://github.com/irsync-dev/irsync/issues/384) and [#538](https://github.com/irsync-dev/irsync/issues/538): irsync's CPU use against rsync's, and the goal of
  a large push as fast as rsync.
- [#391](https://github.com/irsync-dev/irsync/issues/391): a full tuning run on Linux, macOS and Windows.
- [#434](https://github.com/irsync-dev/irsync/issues/434): Cubic delayed the first flight of a hybrid handshake, until noq 1.7.
- [#451](https://github.com/irsync-dev/irsync/issues/451): fewer disk handoffs per small file (decision 13).
- [#455](https://github.com/irsync-dev/irsync/issues/455): what the daemon writes to disk beyond the files (decision 15).
- [#505](https://github.com/irsync-dev/irsync/issues/505): slow timers and BBR on macOS.
- [#737](https://github.com/irsync-dev/irsync/issues/737): what receiving costs the daemon (decision 14).
- [#42](https://github.com/irsync-dev/irsync/pull/42), [#101](https://github.com/irsync-dev/irsync/pull/101), [#378](https://github.com/irsync-dev/irsync/pull/378): upkeep of the blocking-pool test.
  [#266](https://github.com/irsync-dev/irsync/pull/266): the paused test clock and the walk threads of decision 4.
- [#388](https://github.com/irsync-dev/irsync/issues/388) and [#390](https://github.com/irsync-dev/irsync/pull/390): `tools/bench-link.sh`, the repeatable
  comparison against rsync and `tar | nc` on a real link.
- [#303](https://github.com/irsync-dev/irsync/pull/303): `irsync export add --fsync`.
- [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md): the `SessionDone`
  fix behind the 10 s drops.
- [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md): the queues and
  the listing-backpressure branch.
- [ADR-0025](ADR-0025-network-fault-testing.md): the rig and its
  profiles.
- `book/src/explanation/connections.md`, "Congestion control": the
  choice explained for users.
- `book/src/contributing/performance.md`: how to measure, and the
  real-link numbers.
