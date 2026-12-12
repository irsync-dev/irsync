# ADR-0012: Resume from the creating endpoint, bound each outage, and never time out on honest work

- **Status:** Accepted
- **Date:** 2026-10-18
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-proto`, `area:protocol`, `area:network`
- **Issues:** [#24](https://github.com/irsync-dev/irsync/issues/24), [#223](https://github.com/irsync-dev/irsync/issues/223), [#226](https://github.com/irsync-dev/irsync/issues/226), [#253](https://github.com/irsync-dev/irsync/issues/253), [#271](https://github.com/irsync-dev/irsync/issues/271), [#281](https://github.com/irsync-dev/irsync/issues/281), [#293](https://github.com/irsync-dev/irsync/issues/293), [#423](https://github.com/irsync-dev/irsync/issues/423), [#459](https://github.com/irsync-dev/irsync/issues/459)
- **Pull requests:** none for the first rulings, which predate the project's pull requests. Later changes: [#220](https://github.com/irsync-dev/irsync/pull/220), [#227](https://github.com/irsync-dev/irsync/pull/227), [#266](https://github.com/irsync-dev/irsync/pull/266), [#279](https://github.com/irsync-dev/irsync/pull/279), [#287](https://github.com/irsync-dev/irsync/pull/287), [#303](https://github.com/irsync-dev/irsync/pull/303)
- **Supersedes:** none

This ADR is written after the fact. It gathers the rulings on resume,
reconnect and the idle watchdogs from three decision logs
(`docs/IRSYNC_DECISIONS.md`, `docs/IRSYNC_HARNESS_DECISIONS.md` and
`docs/NETSTRESS_DECISIONS.md`, which no longer exist), with the test runs
that changed them. It covers who may resume a session, how long a client
keeps redialling, what counts as activity for the idle watchdogs, why the
sender has no time limit of its own, and how large `SessionDone` may get.
Old ruling numbers are kept so that citations in code comments and commit
messages can be traced. Where the code has moved on, the text says what is
true today.

## Summary

A session may be resumed only by the endpoint that created it, and a
finished session cannot be resumed at all. The client redials for
`--reconnect` per outage, not per run. A connection is dropped as idle
only when nothing at all happens: wire traffic, local work such as hashing
and writing, and the peer's `Heartbeat` all count as activity. The sender
has no timer of its own on a slow receiver, and `SessionDone` is kept
small, because both once ended sessions that were making honest progress.

## Context

[ADR-0001](ADR-0001-sessions-that-outlive-connections.md) decided that a
sync is a session that outlives its connections
([#24](https://github.com/irsync-dev/irsync/issues/24)). That leaves a set of questions the first build had to answer,
and that test rigs kept reopening:

- Who may pick a stored session up again, and when is it gone for good?
- How long does a client keep redialling, and what stops a daemon that
  accepts and drops every connection from keeping it busy forever?
- When is a quiet connection dead, and when is the other side only busy?
  Hashing a multi-gigabyte file for `-c` moves no byte on the wire.
- Which timers may end a file or a session, and what do they cost on a
  slow but healthy link?

Three timers exist below and beside irsync's own: QUIC's idle timeout
(60 s, with keep-alives), the daemon's `idle_timeout` and the client's
idle timeout. Each added timer is one more way to give up on work that is
going fine. Most of the history below is about removing or narrowing such
timers after a test run showed them firing on honest work.

The first rulings (R11, R14 to R18, R33 to R35) came out of the final
review rounds of the first build. The decision log gave them no date.
This ADR dates them 2026-10-17, the day of the commits that put them
into the code; its own date, 2026-10-18, is the day the log that
recorded them was first committed. The later changes came from the
stress harness
([ADR-0020](ADR-0020-stress-harness.md)) and the network-fault rig
([ADR-0025](ADR-0025-network-fault-testing.md)).

### Requirements

- Must: a session can be resumed only by the endpoint that started it.
- Must: a finished session is never resumed, since that would skip files
  that changed since.
- Must: a client gives up after a bounded outage, and a daemon that
  accepts and drops connections cannot extend it.
- Must: a side that is doing local work, or receiving a large message, is
  not taken for dead.
- Must: a dead or stuck peer is still detected.
- Must: a slow but working link delivers every file, however long it
  takes.
- Should: no protocol revision for a liveness signal.

### Out of scope

- The session model itself, and what a session stores:
  [ADR-0001](ADR-0001-sessions-that-outlive-connections.md) and
  [ADR-0005](ADR-0005-session-index-and-gc.md) (which also holds the
  garbage collection of dormant sessions).
- The chunked transfer, the messages of `Hello` and the counts in
  `SessionDone`:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- Deletion and `--max-delete`:
  [ADR-0008](ADR-0008-deletion-during-transfer.md).
- Bounded queues, listing backpressure and the limits a peer may not
  exceed: [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).
- Congestion control, ACK frequency and other transport defaults:
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- The fault layer, its profiles and the sweep tooling:
  [ADR-0025](ADR-0025-network-fault-testing.md).
- What the progress display shows after a resume:
  [ADR-0004](ADR-0004-cli-output-and-progress.md).

## Options considered

Few alternatives were written down for the first rulings. Those that were
recorded are listed here, each under the decision it belongs to.

### A liveness signal for long local work (R35)

- **No application heartbeat in version one** (chosen first, 2026-10-17).
  A `Control.Heartbeat` frame was seen as a protocol change better made
  deliberately, bundled with another open point into one protocol
  revision. Until then the gap was softened by the daemon's 30 minute
  default and `idle_timeout = 0`.
  - **Good:** no change to the wire.
  - **Bad:** one side's long local work stays invisible to the other
    side's watchdog. The stress harness reproduced this on demand on
    2026-10-21.
- **A `Heartbeat` control frame** (chosen on 2026-10-21). Sent by a side
  every 500 ms in which its activity marker moved.
  - **Good:** it needed no protocol revision after all. An older peer
    decodes an unknown member of the `Control` oneof as an empty
    `Control`, which the reader has always ignored.
  - **Bad:** an idle timeout below a few seconds is unreliable by
    construction.

### The sender's wait for the receiver to take a range

- **A fixed 60 s limit** (`STOPPED_TIMEOUT`; the first behaviour).
  - **Bad:** the clock starts when the range is in QUIC's local send
    buffer, not when it is on the wire, and up to 32 ranges share the
    link in turn. A slow uplink could not meet it.
- **`--parallel 1` as a workaround.** In the experiment it passed where
  `--parallel 32` failed, but took longer (89 s against 78 s) and leaves
  the limit in place for every other setting. Recorded as an experiment,
  not as a proposal.
- **No limit** (chosen on 2026-11-07). The sender waits as long as it
  takes; the connection's own timers end the wait when the peer is dead.

### How a sender learns that data is arriving ([#271](https://github.com/irsync-dev/irsync/issues/271))

Named in the issue:

- Count a resumed file's smaller `NeedChunks` request as progress.
- Count the bytes the QUIC stream has had acknowledged.
- **Have the receiver report received bytes in its heartbeat** (chosen,
  [#279](https://github.com/irsync-dev/irsync/pull/279)).

Why the other two lost was not recorded at the time.

### A link that drops before one chunk crosses ([#281](https://github.com/irsync-dev/irsync/issues/281))

Named in the issue:

- Re-split a chunk that failed to arrive more than once into smaller
  pieces.
- Use a smaller largest chunk on a slow link.
- **Keep part of a chunk when the connection drops, and continue from
  there** (chosen, [#287](https://github.com/irsync-dev/irsync/pull/287)).

Why the other two lost was not recorded at the time.

### A heartbeat after `SessionDone` ([#226](https://github.com/irsync-dev/irsync/issues/226))

- Stop the heartbeat task before the receiver sends `SessionDone`.
  Rejected in [#227](https://github.com/irsync-dev/irsync/pull/227): a task on another thread can still be in the
  middle of sending when it is stopped, and the walk thread sends
  heartbeats too.
- **Drop every frame queued after `SessionDone`, under the queue's own
  lock** (chosen).

For all other rulings in this ADR: not recorded at the time.

## Decision

The decisions are told in time order. Each one names its old ruling
number.

### Who may resume (2026-10-17)

- **Resume is bound to the creating remote `EndpointId`** (was R14). A
  `Hello` with a foreign or unknown session id gets `BAD_SESSION`, and
  the client retries once with a fresh id. Today the daemon gives the same
  answer, `BAD_SESSION` with the text `unknown session`, for a session
  another key started, a finished one and a collected one, with no hint
  which it was. One case reads differently, and only its owner can see
  it: a session that finishes while the daemon takes it over from an
  older connection gets `BAD_SESSION` with the text `session finished`.
  The code is the same; the client's `classify` in
  `crates/irsync-engine/src/session/reconnect.rs` turns it into one
  immediate fresh attempt.
- **An incomplete stored plan falls back to a fresh listing exchange under
  the same session id**, honouring the set of files already done (was
  R15). So a session interrupted during listing still resumes its partial
  files.
- **A finished session's row is deleted on both sides at `SessionDone`**
  (was R17). Resuming a completed session would skip changed files.
  Partial files stay keyed by path, so a later run can still adopt them.
- **A connection closed as superseded is fatal to the stale client** (part
  of R18). When a second connection resumes a session an older one still
  holds, the daemon closes the older with close code 3
  (`CLOSE_SUPERSEDED` in
  `crates/irsync-engine/src/session/registry.rs`). The older client stops
  with an error, so a dead or duplicate process cannot steal the session
  back.

### How long to keep trying (2026-10-17, amended 2026-11-23 and 2026-11-24)

- **`--reconnect` bounds each outage, not the total runtime** (was R18).
  An outage was first defined as the time since the last productive
  connection. A connection the daemon accepts but that makes no progress
  does not end the outage.
- **The receiver asks again for chunks that are still missing** once a
  request's data streams have drained, at most 3 times per file per
  connection, then `WRITE_ERROR` (was R16; `MAX_REREQUESTS` in
  `crates/irsync-engine/src/session/receiver.rs`).
- **Amended 2026-11-23** ([#266](https://github.com/irsync-dev/irsync/pull/266), [#223](https://github.com/irsync-dev/irsync/issues/223)): the outage starts at the
  first dropped connection since the session last made progress, not at
  the start of the run. Before, the time a first connection spent working
  counted as outage. With `--reconnect 5m`, a push whose first connection
  worked for more than 5 minutes without finishing a file, then dropped,
  gave up without a single redial. Now the client always dials again at
  least once. This very likely also explains
  [#253](https://github.com/irsync-dev/irsync/issues/253):
  `single_file_pull_resumes_after_blackout` gave up where it should
  reconnect, in one of three FreeBSD runs. After the fix, three FreeBSD
  runs on `main` passed, and the issue was closed on 2026-11-24. Three
  passes against a failure in one run of three are good evidence, not
  proof.
- **Amended 2026-11-24** ([#279](https://github.com/irsync-dev/irsync/pull/279), [#271](https://github.com/irsync-dev/irsync/issues/271)): a sender used to count
  progress only when a whole send finished or the receiver confirmed a
  file. A push of one big file over a link that dropped more often than
  the file could finish gave up after `--reconnect` while data was
  moving. The receiver now reports the file data it took in on the
  connection in `Heartbeat.received_bytes`, and the sender counts any
  value above zero as progress. An older peer ignores the field.
- **Amended 2026-11-24** ([#287](https://github.com/irsync-dev/irsync/pull/287), [#281](https://github.com/irsync-dev/irsync/issues/281)): only whole chunks (up to
  1 MiB) used to survive a reconnect, so a link whose connections each
  carried less than one chunk could never deliver it. A chunk now travels
  in pieces of at most 64 KiB, the receiver keeps the pieces it has, and
  the sender continues from there. This raised `PROTOCOL_VERSION` from 5
  to 6 (it is 11 today). The transfer side of this change belongs to
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).

### The idle timeout is per connection, and local work is activity (2026-10-17)

- **`--timeout` is the per-connection inactivity timeout before a
  reconnect attempt** (was R33). It does not end the run. The same ruling
  applied `Parallel` from the client config, and implied `-r` (with
  `--no-r` refused until the later ruling R41).
- **Activity for both idle watchdogs includes local progress**, not only
  wire traffic (was R34): chunk writes including local copies, digest
  completion, the start and end of a finalize, and the delete pass.
- **The daemon's limit is `idle_timeout`**, 30 minutes by default; `0`
  disables it (R34; `DAEMON_IDLE_TIMEOUT` in
  `crates/irsync-engine/src/session/engine.rs`). R34 also said it is
  suspended while a session has local work in flight. Today's code has no
  such suspension. There is one activity counter, which local work bumps
  as it makes progress (every block hashed, every chunk written, each
  deletion, the end of a finalize), and `watch_idle` drops the connection
  when the counter has not moved for the whole limit. Work that is in
  flight but makes no step for that long, such as one `fsync` that takes
  longer than the limit, is not protected. With the daemon's 30 minutes
  that is far away; with a short client `--idle-timeout` it costs a
  reconnect.
- **A `.part` file locked by this session's previous connection is waited
  for, up to 60 s, instead of failing with `PART_BUSY`** (R34). The file
  is checked to be the one the path still names. Today: `BUSY_WAIT` and
  `open_locked_part` in `crates/irsync-engine/src/part_file.rs`; the
  wait itself counts as activity.
- **Process note** (R34): the review process allowed one final wave of
  fixes. One narrowly scoped follow-up fix was sent out after it all the
  same, because the fix wave itself had introduced the idle-timeout
  regression, and it hit the core use case.
- **Renamed 2026-11-26** ([#303](https://github.com/irsync-dev/irsync/pull/303), part of the review in [#293](https://github.com/irsync-dev/irsync/issues/293)):
  `--timeout SECS` became `--idle-timeout DUR`, and `idle_timeout` under
  `[defaults]` sets it for every sync. The reason given: rsync's
  `--timeout` ends a run, ours reconnects, so the rsync name promised the
  wrong thing. It is off by default (`0`), and it also bounds the wait
  for the daemon's reply to `Hello`.

### Moved files use the normal write path (2026-10-17)

Moved-file detection (`LocalCopy`) reuses the normal `PlanItem` and
`ChunkList` path, with every chunk answered locally, so there is one
write path (was R11). The cost is one extra round trip per moved file. It
is recorded here because these local copies are among the writes that
count as activity; the transfer algorithm is in
[ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).

### No heartbeat, then a heartbeat (2026-10-17, reversed 2026-10-21)

**First ruling** (was R35): no application-level heartbeat in version one.
It was kept as open point 2.1(2): one peer's long local work, such as
hashing a multi-gigabyte file on a slow disk, is invisible to the other
peer's idle watchdog. The plan was a `Control.Heartbeat` frame as part of
one protocol revision.

**What reversed it.** On 2026-10-21 the large-file row of the stress
harness's bug-hunting matrix reproduced the gap: six seeds, both
directions, five iterations of ten steps, files up to 8 GB under a 16 GB
cap, the size distribution tilted to large files, client `--timeout 10
-c`, four runs at a time on one disk.

| direction | runs | result |
| --- | --- | --- |
| pull | 6 | all passed, clean `--paranoid` check |
| push | 6 | 4 passed; 2 ended in harness exit 2 (client exit 1) |

In the two failures (seed 2, iteration 2; seed 4, iteration 4) the client
logged `session started`, then nothing for 47 and 59 seconds, then `no
activity; dropping the connection secs=10`. The harness runs with
`--reconnect 0`, so that was client exit 1. The daemon logged nothing
after `session started`; its destination tree held 7.7 GB in four files
over 100 MB (seed 2). The same seeds pulled the same iteration in 52 s and
45 s.

The reading: with `-c` the receiver hashes every existing destination
file before it can answer the listing. On a push the receiver is the
daemon, and the client's watchdog sees no data and no control message. The
client's own hashing of the source keeps its watchdog quiet for a while,
which is why the drop came at 47 s and not at 10 s. On a pull the hashing
is on the client, whose watchdog counts local work.

**Second ruling, the same day** (open point 2.1(2), done 2026-10-21):
either side sends a `Heartbeat` on the control stream every 500 ms in
which its activity marker moved. The reader already counted every frame as
activity, so it only swallows the frame. An idle side sends none, so a
dead or stuck peer still times out. It needed no protocol revision (see
Options). Timeouts below a few seconds remain unreliable by construction
(`HEARTBEAT_INTERVAL` in `crates/irsync-engine/src/session/engine.rs`).

The verification run used the same six seeds on the fixed binaries: 12 of
12 runs passed with a clean `--paranoid` check, the two failing push runs
among them, with single syncs of up to 86 s under the 10 s client timeout.

**Since then.** `Heartbeat` was field 10 of `Control` when it was added;
it is field 13 in `crates/irsync-proto/proto/irsync/v1/control.proto`
today. From 2026-10-24 it also carries what the peer cannot otherwise see:
the walk position, skipped bytes, deletion progress, and later
`received_bytes` (see above) and the totals a resumed receiver reports
([ADR-0004](ADR-0004-cli-output-and-progress.md) uses them). And since
[#227](https://github.com/irsync-dev/irsync/pull/227) ([#226](https://github.com/irsync-dev/irsync/issues/226)) the receiver sends nothing after `SessionDone`: the
control queue drops every frame queued after it. Before, a heartbeat tick
could land between `SessionDone` and the close of the stream, about once
in 6,600 runs of the capture test, and nothing read it. [#220](https://github.com/irsync-dev/irsync/pull/220) had first
taught the capture test to allow it; [#227](https://github.com/irsync-dev/irsync/pull/227) removed that allowance.

### No sender-stopped timeout (2026-11-07)

**What was seen.** The first real runs of the network-fault rig, one per
profile and direction, seed 1, started together on one Mac:

| run | wall time | result |
| --- | --- | --- |
| `4g-vehicle` pull | 919 s | passed 10 of 10, 10 outages |
| `4g-vehicle` push | 287 s | failed at iteration 3 (no `--keep-going`), 3 outages |
| `dsl-video` pull | 72 s | failed at iteration 1 |
| `dsl-video` push | 66 s | failed at iteration 1 |

Under `4g-vehicle` every iteration showed one outage: the dead zone
opened (33 and 41 s in the logs looked at), the client logged `no
activity; dropping the connection secs=10`, redialled, and resumed after
the dead zone closed. Syncs took 36 to 165 s on pull (mean about 92 s) and
79 to 112 s on push. The push failed at iteration 3 with client exit 23:
after the resume one file failed with `peer did not take the range in
time`, and its `.part` was left behind.

`dsl-video` has no dead zone, so any reconnect is a failure. The pull
synced correctly (exit 0, manifests equal) but reconnected once, about
57 s in, after 10 s without activity. Two hypotheses were noted and
neither was shown: a 10 s stall of the link, or the cross-traffic model
then in use, which dropped every irsync packet for up to about 1.2 s in
every 2 to 4 s, so that QUIC's retransmit backoff could add up to 10 s.
The push failed with exit 23 about 60 s in: six files with `peer did not
take the range in time`, three `.part` files left, no reconnect.

At that point the cause was open: irsync, the fault layer or a profile too
harsh. Three tests to tell them apart were listed (the profile with
relaxed numbers; the fault layer with no shaping; packet counts from the
fault layer) and the fault layer gained the counts. A smoke run of the
sweep on `dsl-video`, seed 1, failed 10 of 10 iterations on push (exit
23, no outages) and 9 of 10 on pull. It also showed that the same seed
fails differently from run to run: the faults run on the real clock, so a
seed fixes the draws but does not replay the run.

**The sweep that found the cause.** Seeds 1 to 10, both profiles, both
directions, 40 runs, four at a time, about 2.5 hours, after the
listing-backpressure merge
([ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md)):

| | runs that passed | iterations that passed |
| --- | --- | --- |
| `4g-vehicle` pull | 10 of 10 | 100 of 100 (99 dead zones, all resumed) |
| `dsl-video` pull | 9 of 10 | 92 of 100 |
| `4g-vehicle` push | 0 of 10 | 25 of 100 |
| `dsl-video` push | 0 of 10 | 1 of 100 |

No run exited 2 or 3, nothing crashed, there was no reconnect outside a
dead zone and no dead zone that failed to resume. The rig and the
reconnect path worked. In all 21 failing runs the first failed iteration
exited 23 with `peer did not take the range in time` on 1 to 11 files
(twice with a `hard link target failed` that follows from it). Later
iterations failed mostly from the `.part` files the first failure left.

The timing was exact. Under `dsl-video` push every failing sync took 61
to 62 s, and the files failed 60.0 s after `session started`. Under
`4g-vehicle` push they failed 60 s after the session resumed from its
dead zone. That was `STOPPED_TIMEOUT`: after writing a range and calling
`finish()`, the sender waited at most 60 s for the receiver to confirm
it.

In `dsl-video` push, seed 1, iteration 1, the client's counts showed no
queue drops and no loss. The daemon's receiver had 0 to 2 of each failed
range's chunks after 60 s (`arrived=0 promised=12`, `arrived=1
promised=4`). The session delivered 1.8 MB in about 60 s, about a quarter
of what the 1 Mbit/s uplink can carry.

Confirmed afterwards: the 60 s start when the range is in QUIC's local
send buffer, not when it is on the wire. `stopped()` resolves when the
peer's transport has acknowledged every byte, not when the receiver has
processed it. Up to 32 ranges (`DEFAULT_PARALLEL` at the time; it is 128
today) share the link in turn, so each one's clock also counts the time
the others take. In an
experiment, the same 6 MB of 256K files under `dsl-video` push, seed 101,
failed with 34 timed-out ranges at `--parallel 32` (78 s) and passed at
`--parallel 1` (89 s). After a dead zone the resumed session queues its
whole backlog at once, which explains the 4G case.

**The decision.** The sender waits for `stopped()` as long as it takes.
The limit added nothing: a peer that acknowledges anything, keep-alives
included, acknowledges this data too, and a dead peer ends the connection
(QUIC's 60 s idle timeout, the client's idle timeout), which ends the wait
with an error. The source named the fix as commit `2d7f708`; in today's
history it is `374bbfab`, "fix(send): wait for the peer's acknowledgement
without a time limit", of 2026-11-07. The wait is in `write_range`'s tail
in `crates/irsync-engine/src/data_stream.rs`, with a comment that says
why it has no limit.

**The sweep after the fix** (2026-11-08, about 3 h 15 min, BBR
throughout, before the leftover-`.part` delete fix and the `congestion`
setting):

| | runs that passed | iterations that passed | the sweep before | mean run |
| --- | --- | --- | --- | --- |
| `4g-vehicle` pull | 10 of 10 | 100 of 100 (99 dead zones, all resumed) | 100 of 100 | 832 s |
| `dsl-video` pull | 10 of 10 | 100 of 100 | 92 of 100 | 213 s |
| `4g-vehicle` push | 10 of 10 | 100 of 100 (99 dead zones, all resumed) | 25 of 100 | 1393 s |
| `dsl-video` push | 10 of 10 | 100 of 100 | 1 of 100 | 1798 s |

400 of 400 iterations passed, with no exit 2 or 3 and no crash. The
longest single sync took 505 s (`dsl-video` push, seed 6, iteration 1),
far past the old 60 s. The 8 failed `dsl-video` pull iterations of the
sweep before did not come back; they were not looked into further.

### `SessionDone` stays small, and a message still arriving is activity (2026-11-09)

**What was seen.** While ACK settings were compared
([ADR-0024](ADR-0024-performance-and-durability-defaults.md)), pushes
under `dsl-video` showed 10 s drops at the very end. A debug-level rerun
(seeds 1 and 2, `--acks gentle` and `peer-default`) reproduced 6 drops,
all alike:

1. The daemon placed every file, ran its delete pass and sent
   `SessionDone`.
2. `SessionDone` listed up to 1000 deleted paths. The test trees are
   deep, with paths of about 340 bytes, so from the second sync on the
   message was 340 to 500 KB. In the first sync it listed one path.
3. That message took 3 to 11 s to reach the client, over a link that
   should carry it in well under a second. The reading, not measured
   directly: during a push the daemon sends almost nothing, so its
   congestion window starts small, and during video bursts each round
   trip takes about 0.8 s.
4. The client's idle watchdog counted a control message only once it was
   complete. It saw 10 s of silence and dropped the connection, sometimes
   just before the message would have arrived.
5. The daemon had finished and forgotten the session, so `BAD_SESSION`
   was the right answer. The new session found nothing left to do.

Time from the daemon's last delete to the end of the session, with the
large message: immediate ACKs 4 to 8 s, `gentle` 3 to 11 s,
`peer-default` 5 to 11 s. With the small message: 0.1 to 1 s for all. So
immediate ACKs did not prevent the problem; they only kept it under 10 s.

**The decision**, in three parts (commit `770c14b2` of 2026-11-09):

- The control reader counts every read that brings bytes as activity, so
  a large message still arriving is progress (`Counted` in
  `crates/irsync-engine/src/session/control.rs`).
- The deleted and would-delete lists in `SessionDone` stop at 1000 paths
  or 64 KiB, whichever comes first (`MAX_DONE_PATHS` and
  `MAX_DONE_PATH_BYTES` in
  `crates/irsync-engine/src/session/receiver/delete.rs`).
- `SessionDone` already said how many paths it left out
  (`deleted_omitted`, `would_delete_omitted`). The pushing client now
  adds them to its count, so `--stats` and the `irsync_deleted_total`
  metric are right past the cap (`Outcome::deleted_count`). Before, a
  push with more than 1000 deletions reported 1000.

The check run, the same four runs on the fixed build: 12 of 12 syncs
passed with no reconnect, against 6 drops before. The end of a sync with
many deletions took 2 to 7 s instead of 3 to 11 s.

### A new session is stored before `HelloAck` (2026-12-12)

The daemon used to store a new session only once its role started, after
`HelloAck` and the listing stream. A daemon slow to get there (a busy
FreeBSD VM) could see the client's next connection first: the resume
found nothing, got `BAD_SESSION` and started a fresh session
([#423](https://github.com/irsync-dev/irsync/issues/423)). Now the
daemon stores the new session's empty record before it sends
`HelloAck`, so every session id a client holds can be resumed. The role
stores the record again as before; a resume still waits for the old
connection to let go of the session (the registry's claim) before it
reads the record. `resume::a_connection_lost_before_the_daemon_set_up_resumes`
holds the daemon back after `HelloAck` (`FaultInjector::pause_after_ack_once`)
until the client's next connection has asked for the session.

## Consequences

### What gets better

- A stolen or guessed session id is of no use to another key, and two
  runs of the same command cannot keep taking a session from each other.
- A long run over a bad link is bounded by its worst outage, not by its
  length.
- A side that hashes, writes, finalizes, deletes or receives a large
  message is never taken for dead, on either end.
- A slow uplink delivers every file. The only timers that can end a wait
  belong to the connection, not to a single file.

### What gets worse, or harder

- An idle timeout below a few seconds is unreliable, since heartbeats
  come every 500 ms.
- With no sender limit, a stuck transfer is detected only by the
  connection's timers: QUIC's 60 s, and the client's idle timeout if set.
- A push with many deletions shows at most 1000 paths, or 64 KiB of them;
  the rest are only counted.
- The slow start after a quiet push remains: the end of a sync with many
  deletions is still slower than the size of the message explains. The
  client no longer mistakes it for a dead peer.
- Local work counts only when it makes a step. A single blocking step
  longer than the idle timeout (one slow `fsync`, say) still looks
  idle, and the connection is dropped and redialled.

### Risks

- A peer that sends heartbeats forever without real progress keeps a
  connection open. Heartbeats alone do not end an outage: only data moved
  or a file placed does, so `--reconnect` still bounds such a peer after
  the connection drops.
- A client `--idle-timeout` shorter than the daemon's `direct_timeout`
  hides the daemon's reason behind a plain timeout
  ([#459](https://github.com/irsync-dev/irsync/issues/459), open).

### Open points

Parked at the first build (list 2.2 of the first decision log), and not
recorded as closed since:

- The activity bumps in `digest_held`, the hasher, the delete pass and
  the daemon-side wiring had no dedicated tests.
- A file whose orphaned finalize succeeded during a reconnect is sent
  again in full after the 60 s wait. Correct, but costly.
- Two concurrent sessions on one destination pay up to 60 s per
  overlapping file before `PART_BUSY`.
- `SessionKey` changed in the final fix wave, so sessions stored by
  pre-release builds did not resume. Accepted before the first release.
- Tests named as missing: `Parallel` from config, the `HelloAck`
  timeout, the daemon watchdog, and `--max-delete` across a reconnect
  (the budget may reset after a lost `SessionDone`). Today the session's
  progress record stores the deletions so far, which count against
  `--max-delete`; `crates/irsync/tests/resume.rs` has watchdog tests
  (`stalled_connection_is_dropped_after_timeout`,
  `local_progress_resets_idle_watchdog`). Whether each named gap is fully
  closed was not checked for this ADR.

Open since:

- The 8 failed `dsl-video` pull iterations of the first sweep were never
  explained.

## Impact

- **Users:** `--reconnect DUR` (24 hours by default; `0` gives up at
  once) bounds each outage. `--idle-timeout DUR` (was `--timeout SECS`
  until [#303](https://github.com/irsync-dev/irsync/pull/303)) and `[defaults] idle_timeout` drop a quiet connection
  and reconnect; off by default. `[daemon] idle_timeout` is 30 minutes;
  `"0"` disables it. A second run of the same command ends the first
  with an error. `--stats` counts every deletion, also past the cap.
- **Wire protocol:** `Heartbeat` in the `Control` oneof (added without a
  protocol revision; an older peer ignored it). `Heartbeat.received_bytes`
  (ignored by older peers). `SessionDone` lists capped at 1000 paths or
  64 KiB, with `deleted_omitted` and `would_delete_omitted`.
  `SessionDone` is the last frame on the receiver's control stream. Close
  code 3 means superseded, close code 4 idle. Chunks in pieces raised
  `PROTOCOL_VERSION` to 6 ([#287](https://github.com/irsync-dev/irsync/pull/287)).
- **Stored state:** a finished session's row is deleted on both sides.
  Partial-file records belong to the file, not the session. The project
  keeps no compatibility with state from earlier builds.
- **Security:** resume is bound to the creating `EndpointId`;
  `BAD_SESSION` gives another key no hint why. A daemon that accepts and
  drops connections cannot keep a client retrying past `--reconnect`.
- **Platforms:** none specific. The `.part` lock goes through
  `crates/irsync-platform/src/`.
- **Dependencies:** none.
- **Performance:** one small control frame per 500 ms from a busy side.
  A moved file costs one extra round trip (R11). The sender's wait can
  take minutes on a slow link, by design: the longest sync in the sweep
  took 505 s.
- **Documentation:** `book/src/explanation/sessions-and-resume.md`
  ("When the connection drops", "What the daemon checks", "Timeouts"),
  `book/src/explanation/connections.md`,
  `book/src/reference/protocol.md` ("Heartbeats"),
  `book/src/reference/command-line.md`,
  `book/src/reference/configuration.md` and
  `book/src/reference/limitations.md`.

## Implementation

All of it is in the code. Where to look:

- The reconnect loop, the outage clock and the final close codes:
  `crates/irsync-engine/src/session/reconnect.rs`.
- The watchdog (`watch_idle`), the heartbeat task and the daemon's
  default: `crates/irsync-engine/src/session/engine.rs`.
- The control reader that counts arriving bytes, and the queue that drops
  frames after `SessionDone`:
  `crates/irsync-engine/src/session/control.rs`.
- The sender's unlimited wait:
  `crates/irsync-engine/src/data_stream.rs`.
- The caps on `SessionDone`:
  `crates/irsync-engine/src/session/receiver/delete.rs` and
  `crates/irsync-engine/src/session/outcome.rs`.
- The wait for a busy `.part`: `crates/irsync-engine/src/part_file.rs`.
- The messages: `crates/irsync-proto/proto/irsync/v1/control.proto`.

No migration was needed; nothing sat behind a flag.

### How we know it works

- `crates/irsync/tests/resume.rs`:
  `foreign_client_cannot_resume_session`,
  `unknown_session_falls_back_to_fresh`,
  `incomplete_plan_resumes_with_fresh_listing`,
  `daemon_that_drops_after_ack_respects_max`,
  `short_stream_is_re_requested_and_completes`,
  `four_short_streams_give_write_error`,
  `local_progress_resets_idle_watchdog` and
  `peer_local_progress_resets_idle_watchdog`. The last one pushes with a
  daemon-side finalize of 3 s against a client timeout of 1 s; before the
  heartbeat the client reconnected twice, after it not at all.
- `crates/irsync/tests/netsim.rs`:
  `a_slow_uplink_that_needs_more_than_a_minute_still_delivers_everything`
  pushes 3 MiB over the `test-slow` profile (256 kbit/s). Before the
  timeout was removed all 12 files failed at 60 s; after it the push takes
  about 100 s and succeeds. Also
  `a_dead_zone_forces_a_reconnect_and_the_session_resumes` and
  `a_big_push_through_repeated_dead_zones_keeps_going_while_data_moves`.
- Unit tests in `crates/irsync-engine/src/session/reconnect.rs`:
  `acked_without_progress_does_not_reset_outage` and
  `a_long_first_connection_is_not_an_outage`.
- `crates/irsync/tests/delete.rs`:
  `the_deleted_count_includes_paths_left_out_of_the_list`; the caps have
  unit tests beside `capped_paths`.
- The `bigfile` row of the stress matrix
  (`book/src/contributing/bug-hunting.md`) reruns the heartbeat case.
- The netstress sweep (`book/src/contributing/netstress.md`): 400 of 400
  iterations after the timeout fix. A failure shows as exit 23 with
  `peer did not take the range in time` (a message that no longer
  exists), or as a reconnect outside a dead zone.

### When to revisit

- A sweep or a user report shows a transfer stuck with a live connection:
  that would be the case the removed sender limit was meant for.
- A reconnect outside a dead zone under a profile with no outages: some
  timer is again firing on honest work.
- iroh or its QUIC layer changes the idle timeout, keep-alives or what
  `stopped()` means.
- [#459](https://github.com/irsync-dev/irsync/issues/459) turns out to need a protocol change.

## References

- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): the session
  model this ADR fills in.
- [ADR-0005](ADR-0005-session-index-and-gc.md): where sessions are
  stored, and when dormant ones are collected.
- [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md): the
  transfer, `Hello` and `SessionDone`.
- [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md): the queue
  bounds, found by the same sweeps.
- [ADR-0020](ADR-0020-stress-harness.md): the harness whose large-file
  row reproduced the heartbeat gap.
- [ADR-0024](ADR-0024-performance-and-durability-defaults.md): the ACK
  and congestion settings compared when the `SessionDone` drops showed.
- [ADR-0025](ADR-0025-network-fault-testing.md): the fault layer, the
  profiles and the sweep.
- [#24](https://github.com/irsync-dev/irsync/issues/24): the goal. [#223](https://github.com/irsync-dev/irsync/issues/223), [#266](https://github.com/irsync-dev/irsync/pull/266): the outage clock.
  [#271](https://github.com/irsync-dev/irsync/issues/271), [#279](https://github.com/irsync-dev/irsync/pull/279): received bytes as progress. [#281](https://github.com/irsync-dev/irsync/issues/281), [#287](https://github.com/irsync-dev/irsync/pull/287):
  chunks in pieces. [#226](https://github.com/irsync-dev/irsync/issues/226), [#220](https://github.com/irsync-dev/irsync/pull/220), [#227](https://github.com/irsync-dev/irsync/pull/227): nothing after
  `SessionDone`. [#293](https://github.com/irsync-dev/irsync/issues/293), [#303](https://github.com/irsync-dev/irsync/pull/303): `--idle-timeout`.
  [#253](https://github.com/irsync-dev/irsync/issues/253): a flaky test closed after [#266](https://github.com/irsync-dev/irsync/pull/266). [#423](https://github.com/irsync-dev/irsync/issues/423): a new session stored before `HelloAck`.
  [#459](https://github.com/irsync-dev/irsync/issues/459): an open end.
- `book/src/explanation/sessions-and-resume.md`: how all of this reads
  for a user.
