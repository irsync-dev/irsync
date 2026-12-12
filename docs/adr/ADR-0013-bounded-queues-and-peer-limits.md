# ADR-0013: Bound every queue between the peers and fail sessions that break protocol limits

- **Status:** Accepted
- **Date:** 2026-10-18
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-proto`, `area:protocol`, `area:security`, `area:perf`
- **Issues:** [#224](https://github.com/irsync-dev/irsync/issues/224), [#328](https://github.com/irsync-dev/irsync/issues/328), [#423](https://github.com/irsync-dev/irsync/issues/423), [#526](https://github.com/irsync-dev/irsync/issues/526)
- **Pull requests:** none for the decisions themselves, which predate the project's pull requests. Later changes to what they say: [#91](https://github.com/irsync-dev/irsync/pull/91), [#205](https://github.com/irsync-dev/irsync/pull/205), [#268](https://github.com/irsync-dev/irsync/pull/268), [#309](https://github.com/irsync-dev/irsync/pull/309), [#347](https://github.com/irsync-dev/irsync/pull/347), [#401](https://github.com/irsync-dev/irsync/pull/401), [#536](https://github.com/irsync-dev/irsync/pull/536)
- **Supersedes:** none

This ADR is written after the fact. It gathers one area from two kinds of
sources that no longer exist: the rulings and open points of the project's
running decision log (`docs/IRSYNC_DECISIONS.md`), and a design
specification of 2026-11-06
(`docs/superpowers/specs/2026-11-06-listing-backpressure-design.md`). It
covers how much one side of a session may make the other side hold in
memory: the first ruling that left the channels unbounded, the fixes for
open files that followed, the redesign that bounded every queue, and the
limits each side now enforces on its peer. Old numbers ("R31", "open point
2.1(1)") are kept so that older citations can be traced. Where the code has
changed since, the text says what is true today.

## Summary

In October 2026 irsync kept its channels unbounded on purpose, because a
bounded channel on the one shared control stream could deadlock (R31). On
2026-11-06 and 2026-11-07 that was redone: the listing moved to a QUIC
stream of its own, every queue fed from the network got a bound, and each
side now fails the session, with an `Error` frame, when its peer breaks a
limit of the protocol. A slow link, disk or planner makes the other side
wait. It no longer makes this side buffer.

## Context

A session has two roles, a sender and a receiver (see
[ADR-0001](ADR-0001-sessions-that-outlive-connections.md)). They talk over
one ordered control stream and many data streams (see
[ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md)). The receiver
plans files; a planned file is "in flight" until it is acknowledged. The
planner waits for a slot once `MAX_INFLIGHT` (4096) files are in flight.

In the first version every channel inside a session was a
`tokio::sync::mpsc::unbounded_channel`. The specification of 2026-11-06
listed what could grow:

| Channel | Grew when |
|---|---|
| Peer listing, on its way to the planner | The sender's listing arrived faster than the planner took it. The planner blocks on its in-flight slots, so on a fast link nearly the whole listing (one full `FileEntry` per path) queued here. |
| Local listing | The receiver's own walk outran the planner. |
| Control writer (`Out`) | The listing producer queued one frame per entry without waiting. On a slow link the whole outgoing listing queued here (the daemon in a pull). |
| Events (`Ev`) | The control reader forwarded every frame at once. Nothing enforced the in-flight window: a pulling client could send any number of `Plan` frames, and each started a digest task. |
| `--delete-before` buffer | It holds every source entry until both listings end. This is by design. |

irsync had not hit this in practice. The goal was to close the gap before
someone pointed a large or hostile tree at a daemon.

**The deadlock R31 avoided.** The listing and the frames that free planner
slots (`ChunkListPart`, `FileAck`, `SessionDone`) shared the one
ordered control stream. Bounding only the peer listing channel deadlocks:
the planner waits for a slot; the reader blocks on the full listing
channel; the `ChunkListPart` that would finish a file and free a slot sits
in the stream behind more listing entries. Bounding the writer's queue
makes the same cycle across the two peers: each main loop blocked writing,
each reader blocked delivering.

**The threat model.** It includes a hostile *authorised* peer in either
role, in particular a client that pushes to a daemon to exhaust its
memory. Who is authorised at all is the subject of
[ADR-0002](ADR-0002-peer-identity-and-grants.md).

### Requirements

From the specification of 2026-11-06:

- Must: no queue in a session grows because one side is faster than the
  other. Every queue between the network and a consumer is bounded, and a
  full queue stops reading from the network, so QUIC flow control slows the
  peer.
- Must: each side enforces the protocol's limits on what the other side can
  make it remember or spawn, and fails the session with a protocol error
  when the peer breaks one.
- Must: no deadlock, by construction, and proven by a test that throttles
  the planner.
- Must not (the "anti-goals", failure even if it technically works): a
  session that can hang. A bounded queue that can deadlock under some
  interleaving is worse than the unbounded one it replaces.
- Must not: lose throughput on the normal path. The push benchmark of about
  33,000 files must not get measurably slower.
- Must not: reject traffic an honest peer sends (re-requests, incremental
  `NeedChunks`, resumed plans) as a protocol violation.

### Out of scope

- A fixed memory ceiling that does not depend on the size of the tree.
  Per-path state stays and is accepted: the sender's `ListedFiles` map,
  the planner's `ok_dirs`, `regular_ok`, `touched` and `kept_inodes`
  sets, the delete pass's candidates, and the `--delete-before` buffer.
- Removing the `--delete-before` buffer. Shrinking what each buffered
  entry holds is welcome where it is cheap, not required. The delete passes
  themselves are in [ADR-0008](ADR-0008-deletion-during-transfer.md).
- Backward compatibility. Nothing was released at the time, so the protocol
  and stored state could change freely.
- The idle watchdog, reconnects and the limits on `SessionDone`:
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- The chunked transfer itself, and what each message carries:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- How the receiver opens files safely:
  [ADR-0014](ADR-0014-receiver-write-containment.md).
- The transport defaults, among them the immediate ACKs found while
  measuring this work:
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- Limits on the admin service's messages:
  [ADR-0037](ADR-0037-admin-service.md).

## Options considered

### Whether to bound the channels in version one (R31, October 2026)

**Option 1: Keep the control and listing channels unbounded, cap the files
in flight.** Chosen at the time.

- **Good:** no reader/writer deadlock can form. No redesign in a late wave
  of fixes.
- **Bad:** memory grows with what an authorised peer sends, and with any
  rate mismatch.
- **Cost to build:** none beyond the cap of 4096.
- **Cost to reverse:** the redesign below.

**Option 2: Bound the channels then.**

- **Good:** memory is bounded.
- **Bad:** on a shared control stream it deadlocks, as described under
  Context. Redesigning that in a late fix wave was judged riskier than
  memory growth from an *authorised* peer.

### How to pace chunk lists (specification, section 4.6)

The specification named two mechanisms and left the choice to the builder:
the receiver grants room per file, or the sender sends a file's list only
once the receiver asks. Granted room was built. Why the other lost was not
recorded at the time.

It also named, and rejected, a simpler check: compare each chunk list with
the size the listing gave. That would reject files that honestly grew
between the walk and the digest, since the sender stats the file again
when it opens it.

### Whether the receiver still sends its own listing to the sender

The sender drops the receiver's entries. It uses that listing only as a
start signal and for the scan progress it shows. Not sending it at all was
named as a possible later optimisation and left out of this work. The
listing moved to a listing stream like the sender's, and the sender drains
it in full.

### Other alternatives

Not recorded at the time.

## Decision

### 1. Unbounded channels stay in version one (R31)

*Was R31 in `IRSYNC_DECISIONS.md`.* The control and listing channels
stayed unbounded, with a cap of 4096 planned files in flight per session
(`MAX_INFLIGHT`). The reason is Option 1 above. The ruling tracked a
follow-up, which became open point 2.1(1) and is decision 4 below.

### 2. Size the in-flight window to the open-file limit (2026-10-25)

*Amendment to R31.* A file in flight holds its `.part` open (and the old
file for a `DELTA`) from its chunk list to its finalize. The sender
streams only 32 files at a time. So thousands of descriptors were held, and
a receiver under the common soft limit of 1024 failed files with
`EMFILE`.

Three changes fixed it:

- The process raises its soft `RLIMIT_NOFILE` to the hard limit at
  startup (`platform::raise_handle_limit`).
- The window is the smaller of 4096 and what the limit leaves after a
  reserve of 256 (`NOFILE_RESERVE`), at two descriptors per file
  (`planner::inflight_for_limit`).
- A fresh `.part` (nothing to adopt, nothing to clone) is created and
  locked by its first write, not when the chunk list arrives
  (`FileWriter::ensure_open`). A file that waits for the sender's stream
  holds no descriptor. The window's descriptor cost falls on resumed and
  `DELTA` files only.

*What is true now.* The count per file is three, or four with a partial
directory: the `.part`, the old file, and the directories the writer
holds (`fds_per_inflight` in
`crates/irsync-engine/src/session/receiver/planner.rs`, since
[#401](https://github.com/irsync-dev/irsync/pull/401)). The window is never less than one. Windows has no such limit
to raise; `crates/irsync-platform/src/windows/process.rs` reports a fixed
figure that allows the whole window. On macOS the raise stops at 10240
(`OPEN_MAX` in `crates/irsync-platform/src/unix/process.rs`), not at
the hard limit. The sender now keeps 128 data streams open by default,
not 32 (`DEFAULT_PARALLEL` in
`crates/irsync-engine/src/data_stream.rs`; see
[ADR-0024](ADR-0024-performance-and-durability-defaults.md)).

### 3. Wait out a momentary shortage of descriptors (2026-10-26)

*Amendment to R31.* A file open that still hits a momentary shortage
(`EMFILE`, `ENFILE`, `EAGAIN`, `ENOMEM`, `ENOBUFS`) is tried again
on a bounded schedule: six waits doubling from 15 ms, about a second in
all (`crates/irsync-engine/src/fs/transient.rs`). This applies at both
open primitives: the `.part` open and `safe::open_regular_nofollow`
(sources, old files, local copies, in both roles). Errors that will not
fix themselves fail the file at once, as before. A failed file is
otherwise retried only by a reconnect's resume or by the next run.

*What is true now.* The second primitive is named
`open_regular_nofollow_stat` (`crates/irsync-engine/src/fs/safe.rs`).
The same module now also retries, on a schedule of its own, operations
that fail on Windows because another program holds the file; that belongs
to [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).

### 4. Bound the queues and enforce the limits (2026-11-06, done 2026-11-07)

*Was open point 2.1(1) in `IRSYNC_DECISIONS.md`, designed in the
specification of 2026-11-06. R31 was amended on 2026-11-07 to say the
follow-up had landed.* No queue in a session grows because one side is
faster than the other, and each side bounds what the other can make it
remember or spawn. The principle: **anything a peer can make us remember
or spawn is capped by a protocol rule; anything else is throttled by the
bounded queues.**

**4.1 The listing has its own QUIC stream.** Each side that lists sends
listing entries, gaps (`ListingError`) and `ListingEnd`, in that order,
on a dedicated stream, off the control stream. A listing reader feeds the
planner through a bounded queue (`LISTING_QUEUE`, 1024). When the planner
stalls on its in-flight slots, the reader stops, QUIC flow control backs up
the peer's listing writer and through it the peer's walk, and the control
stream keeps being read. So `ChunkListPart`, acks and `SessionDone`
still arrive, slots still free, and the deadlock R31 avoided cannot form.
The receiver's own walk feeds the planner through a bounded queue too (a
local wait). The listing producer writes to its listing stream and never
through `Out`; its heartbeats stay on the control stream. The receiver's
last listing frames can reach the sender after `SessionDone`, since they
travel on another stream; the sender keeps reading and dropping them.

**4.2 The events queue is bounded** (`PEER_EVENTS`, 1024). Neither role's
main loop ever waits on the peer, so a full queue only stops the readers,
and a flooding peer waits in its own writer.

*What is true now.* Completions of this side's own tasks no longer share
that queue. They travel on an unbounded channel that the main loop takes
first; see the comment at `run_role` in
`crates/irsync-engine/src/session/engine.rs`.

**4.3 Per-path and per-chunk frames are paced by bytes.** `Itemized`
(with `-i` the planner sends one per directory, symlink, special file or
metadata-only change, none of which takes a slot) and `ChunkBasis` (a
mostly rewritten 100 GB file could queue 1 to 2 GB on a slow link) go
through `Out::send_paced`, which waits while `OUT_BUDGET` (4 MiB) is
queued for the writer. Only spawned tasks use it. The main loop keeps the
send that does not wait, so it never waits on the network.

**4.4 Bases go out in batches.** Before, the receiver sent every
`ChunkBasis` of a file ahead of the one `NeedChunks` that used them, and
the sender stored them all: an honest large delta cost the sender
gigabytes per file, times the files in flight. Now the receiver sends
`NeedChunks` with each batch of bases (`BASIS_BATCH`, 64), so the sender
uses and drops them. The sender fails a session that holds more than
`BASIS_BUDGET` (32 MiB). Incremental `NeedChunks` were already legal,
so the wire format did not change for this.

**4.5 Chunk lists travel in room the receiver grants.** The receiver capped
each file's list at `MAX_LIST_CHUNKS` (2^24) and failed only that file. A
hostile sender could declare huge sizes for up to 4096 files in flight,
terabytes in the worst case. Now the receiver holds chunk lists under a
session-wide budget (`LIST_BUDGET` chunk records) and grants room per
file with `ListRoom`. A file whose list does not fit waits. A list part
sent without room is a protocol error.

The budget is 2^24 records, one maximal list. At about 50 bytes a record
that is about 800 MB per session on the receiver (its assembled lists), up
to about twice that with the allowance of point (a) below, and as much
again on the sender (lists queued for its control writer and not yet
written, see (h)). A daemon's bound is that times its concurrent sessions.

**4.6 Each side enforces the rules.** A side fails the session, with an
`Error` frame, for a peer that:

- has more than `MAX_INFLIGHT` files in flight;
- plans an unknown or unlisted path, or a path twice;
- sends bases for files not in flight;
- sends list parts beyond the per-file cap or the budget;
- grants more list room than a connection starts with;
- starts more chunk lists for a file than retries allow;
- lists paths out of order;
- sends a `ListingEnd` whose count differs from the entries received, or
  none, or more than one;
- sends an undecodable frame;
- does not read its control stream.

Frames harmless in themselves (`Heartbeat`, `Itemized`, `Error`) have
no count limit. Late `ChunkListPart` frames and data streams for a file
that has just failed or been retried are tolerated, not errors. Several
`NeedChunks` per file are legal, so the cap there is on concurrent send
work, not on the count of frames. To keep an honest receiver inside the
window, it queues a file's final ack before it frees the planner slot;
before, the planner could slip a `Plan` in first.

**4.7 The deadlock invariant.** The design is free of deadlock if this
holds, and the code must keep it. It is written down where the channels
are created (`run_role`):

> A task that drains a bounded queue fed from the network never waits on
> anything that needs the peer to make progress on **the same stream**.

Concretely:

- The planner drains the listing queue. It waits on in-flight slots and on
  the `DeleteBefore` reply. The main loop releases both, and it is fed
  from the control stream, never from the listing stream.
- The main loop drains the events queue. It never awaits a bounded send
  into that queue, and never awaits the planner.
- No main loop awaits a bounded send toward the network. Only spawned
  tasks use the paced send.
- Waiting for chunk-list room never blocks the control reader or a main
  loop. Room is freed by files completing, which the control stream
  carries.
- The sender drains the receiver's listing stream in full, so the
  receiver's walk never waits on the sender's main loop.

### 5. Points settled along the way (2026-11-07)

*Were points (a) to (n) of open point 2.1(1).* Most came from the final
review of the work.

- **(a)** A receiver may briefly hold an obsolete chunk list beyond its
  counted room. The bound is about twice `LIST_BUDGET`, not once.
- **(b)** Bases parked in a file's pending request sit outside the sender's
  basis budget. They are bounded by the receiver's batches and the files
  in flight.
- **(c)** At session end the daemon waits for its control writer and then
  for the client to close, while the connection makes progress, so a slow
  client can finish reading. It gives up after 30 s of no progress
  (`CLOSE_QUIET`) or at the idle timeout, aborting the writer if it still
  runs. The wait is unbounded when the idle timeout is 0.
- **(d)** `LIST_BUDGET` (equal to `MAX_LIST_CHUNKS`) is an implicit
  protocol constant. The sender starts with that much room and the receiver
  grants against the same number, so the two must agree.
- **(e)** With a listing of the connection, a receiver plans each listed
  regular file once. A retry keeps its file id and sends no new plan; `-H`
  names after the first are linked on the receiver, never planned. So a
  `PlanItem` for a path the sender did not list as a regular file, or one
  already planned, is a protocol error. A sender resumed from the
  receiver's stored plan has no listing to check against: it checks each
  path as its walk would have admitted it, and a path gone since is an
  honest source error. There, what a hostile receiver's plans leave behind
  (a stat each, and per source error an entry in the outcome and the
  session row) grows with the plans it sends, at most `MAX_INFLIGHT` at a
  time, and the unread replies are bounded by (h).
- **(f)** The sender's list room never exceeds what the connection started
  with. The receiver frees only what the sender's lists took, so a
  `ListRoom` that would raise it higher is a protocol error.
- **(g)** A sender starts at most 1 + 2 x `MAX_RETRIES` chunk lists per
  file and connection, which is three: the first, and per retry an empty
  first part that withdraws the old list, then the new list. More is a
  protocol error, since each would make the receiver grant room again.
  Room freed by one main-loop event goes back in one `ListRoom`.
- **(h)** Every byte queued for the control writer, paced or not, counts
  against a ceiling of twice what an honest session can queue
  (`limits::out_ceiling`). At the time that was about 2.0 GB for a
  sender, nearly all of it chunk lists within the granted room, and 850 MB
  for a receiver, mostly `NeedChunks`. Past it the session fails with
  "the peer is not reading its control stream". This stops a peer that
  frees slots or room with frames of its own while never reading what we
  send. No queue bound stops that, because main loops queue replies
  without waiting. The idle timeout misses it, because the peer's own
  frames count as activity. The earlier reasoning that the queued
  `PlanItem`s are bounded by `MAX_INFLIGHT` holds only for a peer that
  reads: one that acks files it never read the plan of frees slots at
  once.
- **(i)** A file's digest task ends with the file, as its send task does.
  A retired `offer_bases` task stops before it signs another basis.
- **(j)** A listing half that ends without `ListingEnd` (nothing listed,
  or a lister that stopped short) is held back until the role ends. So a
  side that fails in mid-listing reports its `Error` first, not a cut
  listing, which the peer would take as a transport error and retry.
  Likewise an undecodable frame on either stream is a protocol error, not
  a transport error.
- **(k)** A failed session aborts its control writer after the 5 s drain;
  it does not detach it. So the backlog of (h) stops and the connection it
  held is freed. A digest's hasher permit travels with its blocking read,
  so aborting the task does not free a worker early. The sender never
  sends the root as a file, even when it is one and was listed.
- **(l)** A request for more than `NEED_PIECE` (2^18) chunks goes out as
  several `NeedChunks` of at most that many, about 1 MiB each. **Bug
  fixed 2026-11-07:** before, a file of more than about 4 million chunks
  (about 1 TB) asked in one frame above `MAX_FRAME`, which failed the
  control writer. Since each request takes every basis the sender holds
  for the file, in place each piece's bases go out just before it. They
  are signed once the earlier pieces are requested: the ordered writes
  have not reached the piece yet, and a basis region starts at its chunk.
- **(m)** The client's success path waits for its own control writer under
  the same progress bound as the daemon (30 s in which nothing moves, at
  the latest the idle timeout), then aborts it and closes. **Bug fixed
  2026-11-07:** until then a daemon that stopped reading while it stayed
  connected kept a finished session from returning.
- **(n)** The sender digests ahead of the room only as much as the room
  holds. A digest stats its file, then takes one permit per chunk record
  the file can have (`size / CHUNK_PARAMS.min + 1`, at most the room)
  before it reads the file, and its list keeps them until it goes out
  under the room (`parts::ListCredit`). Digests running and lists waiting
  for room so hold at most one room of records. With the lists sent (within
  the room) the sender holds at most two rooms of digests however many
  files are in flight, and a file that needs the whole room is digested
  alone. **Bug fixed 2026-11-07:** until then every planned file was
  digested at once and its list held until room came, which the room did
  not bound. The test `the_sender_digests_ahead_of_the_room_only_a_room`
  saw 126 records held ahead of a room of 24.

*What is true now.* The sender's ceiling in (h) is about 1.65 GB, not
2.0 GB: [#309](https://github.com/irsync-dev/irsync/pull/309) dropped `ChunkRecord.offset` from the wire, so a
record takes at most 44 bytes (`RECORD_WIRE`) where it took 55.
The receiver's is still about 850 MB. `MAX_RETRIES` is 1 and the
receiver's `MAX_REREQUESTS` is 3. The derivation, with a test that pins
both figures, is in `crates/irsync-engine/src/session/limits.rs`.

[#309](https://github.com/irsync-dev/irsync/pull/309) also renamed the frames this text names. `ChunkListPart` is now
`ChunkListStart` and `ChunkListMore`. A sender withdraws a list with
`WithdrawChunkList`, no longer with an empty first part as in (g). The
listing stream carries `ListingFrame`s; a gap is a `PathError` in
one, not a `ListingError`. And the sender now enforces (l): a
`NeedChunks` that names more than `NEED_PIECE` chunks is a protocol
error (`crates/irsync-engine/src/session/sender.rs`).

### 6. Limit the hard-link checks a sender holds waiting (2026-11-22)

[#205](https://github.com/irsync-dev/irsync/pull/205) closed a gap the threat model still listed. With `-H` the
receiver asks the sender to check each hard link before it is made
(`CheckLink`). The sender queued every ask without limit. Now, while
4 MiB of asks wait for its checker (`LINK_BACKLOG`), the sender reads
nothing more from the receiver, and the receiver's frames wait in its own
queue and on the link.

A fixed count that fails the session was considered and rejected. An
honest receiver asks about every link at once, as fast as the link carries
them. A tree with a million hard links on a slow disk can have most of
them waiting, and a cap would break that sync. This limit slows the
receiver down and fails nothing.

## Consequences

### What gets better

- A session's memory may grow with the size of the tree, at a modest cost
  per path. It no longer grows with a rate mismatch or with a peer that
  floods frames.
- A hostile authorised peer is bounded in what it can make the other side
  remember or spawn, and a peer that breaks a rule is told so in an
  `Error` frame.
- A slow link stalls the walk of the side that lists; it does not queue
  the listing.
- A receiver under a low open-file limit no longer fails files with
  `EMFILE`.

### What gets worse, or harder

- The bounds are large. Chunk lists alone may take about 800 MB per
  session on the receiver, up to twice that, and as much again on the
  sender. A daemon's bound is that times its concurrent sessions.
- `LIST_BUDGET` is a protocol constant that both sides must share, though
  no message carries it.
- Every new frame kind needs a place in the scheme: paced or not, and by
  which rule bounded. The ceiling of (h) is derived from the full list of
  frames an honest session queues, so that list must be kept current.
- The deadlock invariant is a rule that reviewers must hold in mind. A
  main loop that awaits the wrong thing brings the hang back.
- The dedicated listing stream and the held-open stream tasks made a
  stall that `main` already had more frequent (see "How we know it
  works"). The cure was a transport setting, not a change to the queues.

### Risks

- A rule that is too strict fails honest sessions. The rules were derived
  from the code, late frames for failed or retried files are tolerated,
  and the ceiling is twice the honest most.
- A deadlock under an interleaving nobody tested. The invariant, the
  throttled-planner tests and the stress harness
  ([ADR-0020](ADR-0020-stress-harness.md)) guard against it.
- The tests of this area are sensitive to timing and load. Three have
  needed work since: see [#328](https://github.com/irsync-dev/irsync/issues/328), [#423](https://github.com/irsync-dev/irsync/issues/423) and [#224](https://github.com/irsync-dev/irsync/issues/224).

### Open points

- **Parked (was parked item in section 2.2).** A hostile receiver can
  still make a sender read the export's largest files. The sender checks
  that a `Plan` names a listed path and that no more than
  `MAX_INFLIGHT` are in flight, not which ones. The digests it holds are
  bounded by the list room (point (n)), so this costs reads, not memory.
- **Deferred minor (scan).** jwalk's read-ahead is unbounded. The bounded
  channel of the scan only throttles the `lstat` and the send; jwalk 0.9
  has no knob. The engine still uses jwalk 0.9
  (`crates/irsync-engine/src/scan.rs`).
- **Deferred minor (scan).** The gap an unnameable entry leaves in a
  listing has no test, because Linux cannot create such an entry.
- With `idle_timeout = 0` the wait at a session's end has no latest
  time: a peer that keeps something moving holds the session open as long
  as it likes. The 30 s quiet time still ends a wait in which nothing
  moves.
- The book's threat model says plainly what the limits do not cover. A
  granted client can still use the daemon's CPU for hashing, its disk
  reads, its memory and the sessions it has open at once: "The limits
  above bound single messages, queues and stored sessions, not a client
  that works at being expensive"
  (`book/src/explanation/threat-model.md`).

## Impact

- **Users:** no new flags or config keys. A session with a peer that
  breaks a limit now fails with a protocol error. The process raises its
  own open-file limit at startup.
- **Wire protocol:** a second bidirectional stream carries the listings;
  listing entries, `ListingError` and `ListingEnd` left the control
  stream. `ListRoom` is new. A large request is split into several
  `NeedChunks`. The specification kept `PROTOCOL_VERSION` at 1 because
  nothing was released; it is 11 today (`crates/irsync-proto/src/lib.rs`).
  The messages are in `crates/irsync-proto/proto/irsync/v1/control.proto`,
  under the names they have today (see "What is true now" under
  decision 5).
- **Stored state:** none.
- **Security:** this is the defence against a hostile authorised peer that
  tries to exhaust the other side's memory or tasks. The parked item above
  remains.
- **Platforms:** raising `RLIMIT_NOFILE` is a Unix matter, behind
  `raise_handle_limit` in `crates/irsync-platform/src/`. Windows
  reports a fixed figure.
- **Dependencies:** none.
- **Performance:** about 2% slower on the median of the push benchmark,
  within the spread, and about 3% more daemon CPU; see below.
- **Documentation:** `book/src/reference/protocol.md` (the streams,
  `ListRoom`, the rules), `book/src/explanation/networking.md` and
  `book/src/explanation/threat-model.md`.

## Implementation

The work landed on 2026-11-06 and 2026-11-07, before the project used
pull requests, in this order: the listing on its own stream; the bounded
events queue; byte-paced frames; batched bases under a budget; granted
list room; the enforced limits; then the fixes of the final review
(points (c) and (h) to (n)). The code is in
`crates/irsync-engine/src/session/`: the constants and budgets in
`limits.rs`, the listing stream in `listing_stream.rs`, the writer and
`send_paced` in `control.rs`, the list room in `parts.rs`, the
invariant at `run_role` in `engine.rs`.

The specification left these to the builder, and the code settled them:
how the listing stream is opened and told apart from data streams (it is
the second bidirectional stream, opened by the client), the queue sizes
and byte budgets, the pacing of chunk lists, the batch size for bases, and
the exact list of rules.

### How we know it works

- `crates/irsync/tests/backpressure.rs` holds the tests: a slow planner
  slows the sender's walk and does not queue the listing, in a push and in
  a pull; floods of heartbeats and acks are throttled; itemize over a slow
  link stays within `OUT_BUDGET`; large deltas, in place too, stay
  within `BASIS_BUDGET`; chunk lists wait for room; and one test per
  enforced rule, with a crafted peer, asserts that the session fails with
  a protocol error.
- The existing suite kept passing, including the reconnect, resume,
  delete, gap and listing tests.
- **The benchmark.** Push of a generated tree of 31,531 files (316 MiB,
  `filegen run --seed 1 --steps 400000 --max-total-size 600M
  --max-file-size 16K`) to a local daemon on tmpfs, `-a --no-resume`,
  release builds, 32 cores.

  | Comparison | `main` | Branch |
  |---|---|---|
  | First, six interleaved runs each, load 5-8: wall time, median | 2973 ms (2544-3877) | 4536 ms (3899-5334), +53% |
  | Same runs: daemon CPU, median | 14.4 s | 15.1 s, +5% |
  | With immediate ACKs on both, 20 runs each: wall time, median | 1973 ms (quartiles 1937-2223) | 2018 ms (quartiles 1982-2241) |
  | Same runs: daemon CPU, median | 13.8 s | 14.2 s |

  The first result broke the anti-goal. The cause, found on 2026-11-07,
  was not a queue or a budget: a data stream holds one of the sender's 32
  send permits (128 today) until the peer has ACKed every byte, and the
  receiver ACKed every second packet or after 25 ms. The exposure was already on
  `main`; the dedicated listing stream and the held-open stream tasks
  made the stalls more frequent. Asking the peer for immediate ACKs fixed
  it, with no change to a queue, budget or rule. With that setting on
  both builds the branch is about 45 ms (2%) slower on the median, within
  the run-to-run spread (the noise floor of the median was about 150 ms).
  A first headline of "39% faster" was withdrawn: it compared the branch
  against `main` without the ACK fix. The full account of the stall and
  the ACK setting is in
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- Later work on the tests: [#91](https://github.com/irsync-dev/irsync/pull/91) shrank the two slowest tests;
  [#347](https://github.com/irsync-dev/irsync/pull/347) made the itemize test fill the budget however fast the daemon
  plans ([#328](https://github.com/irsync-dev/irsync/issues/328)); [#536](https://github.com/irsync-dev/irsync/pull/536) moved two tests onto tokio's paused clock
  ([#526](https://github.com/irsync-dev/irsync/issues/526)); [#268](https://github.com/irsync-dev/irsync/pull/268) let the capture test allow an unread end of the
  daemon's listing ([#224](https://github.com/irsync-dev/irsync/issues/224)). On FreeBSD
  `a_connection_lost_mid_listing_resumes` once started fresh: the daemon
  had not stored the session yet when the client came back; it now stores
  it before `HelloAck` ([#423](https://github.com/irsync-dev/irsync/issues/423),
  see [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md)). The
  macOS CI job leaves the whole file out; Linux CI runs it. See
  `book/src/contributing/testing.md`.

### When to revisit

- A measurement shows the chunk-list bound (about 800 MB per session and
  side) is too much for a daemon with many sessions.
- jwalk gains a way to bound its read-ahead, or the walk is replaced.
- The parked item matters in practice: a receiver that makes a sender read
  its largest files.
- A new frame kind or a new stream is added: check it against the
  invariant and the ceiling of (h).
- The receiver stops sending its own listing to the sender, the
  optimisation left out in 2026-11.

## References

- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): the session
  model and the two roles.
- [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md): the chunked
  transfer these limits apply to.
- [ADR-0008](ADR-0008-deletion-during-transfer.md): the delete passes and
  the listing gaps.
- [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md): the idle
  watchdog that a peer's own frames can hold off.
- [ADR-0014](ADR-0014-receiver-write-containment.md): the safe opens the
  retries of decision 3 wrap.
- [ADR-0024](ADR-0024-performance-and-durability-defaults.md): the
  immediate ACKs found while measuring this work.
- `book/src/reference/protocol.md`: the streams, the messages and the
  rules as they are today.
- `book/src/explanation/threat-model.md`: what the limits bound and what
  they do not.
- [#205](https://github.com/irsync-dev/irsync/pull/205): the limit on waiting hard-link checks.
- [#309](https://github.com/irsync-dev/irsync/pull/309) and [#401](https://github.com/irsync-dev/irsync/pull/401): later changes to the figures given here.
