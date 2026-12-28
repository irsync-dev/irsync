# DRAFT: Small files over a long link: fewer round trips per file

- **Status:** Draft
- **Date:** 2026-12-24
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:perf`, `area:protocol`
- **Issues:** [#1111](https://github.com/irsync-dev/irsync/issues/1111), part of [#538](https://github.com/irsync-dev/irsync/issues/538)
- **Pull requests:** step 1: [#1181](https://github.com/irsync-dev/irsync/pull/1181); step 2: [#1193](https://github.com/irsync-dev/irsync/pull/1193); the iroh fix found on the way: [#1230](https://github.com/irsync-dev/irsync/pull/1230)
- **Supersedes:** none. Changes the per-file exchange in
  `book/src/reference/protocol.md` and needs a new protocol version.

## Summary

Over a long link, a push of many small files is limited by round trips, not
by bandwidth, CPU or disk. `/usr` (87,482 files) takes 29 s on loopback, but
144 s over a simulated 170 ms link to a one-CPU receiver, and 150–200 s to a
real server that far away (rsync: 216 s). Each file takes 3.5 round trips
from `PlanItem` to `FileAck` and holds a data stream slot for about one of
them. Loss makes it much worse: with 1% loss `/usr` is 4 times slower, while
one file of the same size is only 1.3 times slower. So loss hurts the
per-file exchange, where one lost packet on the shared control stream holds
back every file's next message.

This draft proposes, one step at a time, measured after each, and stopping
once `/usr` takes at most 1.5 times as long as one file of the same size over
the same simulated link, with and without 1% loss, and a push to the real
server is at least twice as fast as rsync:

1. **Free a data stream's slot once its data is sent**, and let the receiver
   accept more streams. No protocol change.
2. **End each data stream with the place verdict**, so the receiver doesn't
   ask with `MayPlace`: one round trip less for every file with data to
   send.
3. **Send a single-chunk new file's chunk list and data without waiting for
   `NeedChunks`**: with step 2, 3.5 round trips become 1.5 for such files.
   Files of more chunks keep `NeedChunks`, and with it all reuse.
4. **Bundle small files on shared data streams**, only if the slots are still
   the limit.
5. **Spread per-file control messages over several streams**, only if lost
   packets on the control stream still hold the push up.

Large files keep today's exchange. Rejected: a stream per file, small files'
data on the control stream, and chunk lists sent before they are asked for.

Status: steps 1 and 2 are in. On the way, a bug in iroh turned up that made
a busy receiver drop its own packets. With its fix, `/usr` to gimli takes
76 s, a third of rsync's time, and on the simulated link `/usr` takes 1.21
times as long as one file of the same size without loss and 1.33 times with
1% loss. Both targets are met, so this draft proposes to stop after step 2:
steps 3 to 5 stay described here, to be built only if a later measurement
calls for them.

## Context

### What was measured

`/usr` of an Ubuntu machine: 87,482 files, 2.48 GB, most of them small
(84,644 files, 97%, are under 64 KiB). Pushed from eowyn (32 CPUs) to a
receiver on one CPU, with 128 data streams. Measured in December 2026 for
#1111.

The rows come from different builds and days, so they show sizes, not exact
ratios; step 0 of the decision takes clean numbers from one build. The
simulated loss is a stress test: it spreads bursts of about 50 packets over
the whole push, while the real path to gimli loses packets in a few large
bursts when a new path opens
([#1167](https://github.com/irsync-dev/irsync/issues/1167)).

| Link | Time |
| --- | --- |
| Loopback, no simulated link | 29 s |
| Simulated, 170 ms round trip, 1 Gbit/s, no loss (`test-far`) | 144 s |
| Same, about 1% loss in bursts of about 50 packets | 385 s |
| Same, about 3% loss in bursts | 2,223 s |
| One file of the same size (2.48 GB), `test-far`, no loss | 42 s |
| Same file, 1% loss in bursts | 56 s |
| Real: eowyn to gimli (1 vCPU, about 170 ms round trip) | 150–200 s |
| rsync over ssh, eowyn to gimli | 216 s |

On the push to gimli:

- The path does not lose plain UDP up to 60 MB/s, even in bursts of 500
  packets. irsync's losses come in a few bursts when noq opens a new path
  with a large window, not as a steady trickle (#1167).
- gimli acknowledges promptly (about 2 ms on average). A finished data
  stream waits about one round trip for its acknowledgement.
- Both sides are mostly idle: the sender runs in 16% of samples, the
  receiver in 36%. The rest of the time both wait for the network. The disk
  waits are about 1%. Much of that wait turned out to be iroh dropping the
  daemon's own packets, not the network (see "What gimli's daemon waited
  for" under the decision).
- In the sender's log, all 128 data streams are waiting for their
  acknowledgement for most of the push.
- Each direction of the control stream stalls 150–600 ms, 5 to 10 times every
  5 seconds, and then delivers hundreds to thousands of messages at once.

### Why round trips set the time

From the receiver's side, with RTT the round-trip time:

| Time | Message |
| --- | --- |
| 0 | receiver sends `PlanItem` |
| 0.5 RTT | sender sends `ChunkListStart` |
| 1 RTT | receiver sends `NeedChunks` |
| 1.5 RTT | sender opens a data stream and sends the data |
| 2 RTT | receiver verifies, sends `MayPlace` |
| 2.5 RTT | sender sends `PlaceVerdict`; its stream's data is acknowledged about now |
| 3 RTT | receiver places the file, sends `FileAck` |
| 3.5 RTT | sender counts the file as done |

A data stream keeps its slot until its data is acknowledged, about one round
trip after it opens. With 128 slots and 170 ms that allows at most about 750
files a second, so at least 117 s for `/usr`. The measured 144 s is close.
More slots (256) help on the simulated link but not on gimli, where more
files in flight slowed the control messages instead (ADR-0024, decision 19).
Giving a slot back once its data is sent, before the acknowledgement, was
at most 10% faster on gimli, within its run-to-run noise.

Next to one file of the same size, the per-file cost shows plainly. Measured
the same night on one build: `/usr` took 141 s without loss and 571 s with
1% (3.3 and 10 times the large file's 42 s and 56 s). The large file slows
down by only 1.3 times with loss, so congestion control is not what costs:
the loss cost of `/usr` is in the per-file exchange. Runs with loss vary a
lot: `/usr` with 1% took 385 s on another run of the same build.

The limit of 4,096 files in flight is not what holds a push back: at 3.5
round trips of 170 ms it allows about 6,900 files a second.

All per-file messages share one ordered control stream. When one of its
packets is lost, everything behind it waits for the resend, at least one more
round trip. With thousands of files in flight, that stalls thousands of
files at once. That is the likely reason why 1% loss makes `/usr` 4 times
slower: the sender slowing down after each loss hits every stream alike, and
it costs one large file only 1.3 times.

## Options

### A. Send a single-chunk `WHOLE` file's data without waiting for `NeedChunks`

`WHOLE` means there is no old version at that path. The receiver can still
reuse chunks of other files: when the chunk list arrives, it looks each chunk
up in its index, copies the ones it finds, and asks with `NeedChunks` only for
the rest. Sending everything without waiting would lose that reuse.

So the sender sends without waiting only when a `WHOLE` file's chunk list
has exactly one record, which the sender knows once it has hashed the file.
The chunk list then goes at the start of the file's data stream instead of
on the control stream: one record, the whole-file hash and the stat. Such a
file then sends nothing on the control stream from sender to receiver, which
leaves less there for a lost packet to hold back (see D). Files of two or
more chunks, `DELTA` and `APPEND` keep
`NeedChunks`, and with it all of today's reuse.

Why one chunk, and not a size in bytes:

- **Reuse works on whole chunks.** For a single-chunk file, waiting can only
  find the identical content somewhere on the destination: a duplicate file.
  That is the same at 10 KiB and at 900 KiB. A file of two or more chunks can
  share part of itself with other files, so it waits.
- **The chunker sets the line.** Chunks are at least 64 KiB, about 256 KiB on
  average and at most 1 MiB, and every chunk but a file's last is at least
  64 KiB; only a file's last chunk may be shorter. So every file up to
  64 KiB is one chunk, and a larger one is one chunk only when the chunker
  finds no cut point before its end (up to 1 MiB). In `/usr`, 97% of the
  files are under 64 KiB. The most a missed reuse can cost is one chunk, at
  most 1 MiB.
- **Framing sets no line.** A `DataChunk` holds at most 64 KiB, so a larger
  file takes more of them, at about 10 to 20 bytes each. Packet and
  encryption overhead is a few percent at every size.
- **The windows allow it.** A stream may receive 8 MiB ahead, so a single
  chunk always fits. The connection's 64 MiB window limits how much unasked
  data is in flight at once, which only slows the sender.
- **On a long link a round trip is worth more than a chunk.** One round trip
  of 170 ms at 1 Gbit/s carries about 21 MB; at 50 Mbit/s and 50 ms, about
  300 KB. Risking up to 1 MiB to save a round trip is cheap on the links this
  is for.

A small file's time is almost all round trips; a large file's is mostly
sending. So the round trip saved matters most where the rule applies.

If a guard turns out to be needed, for a slow link to a destination that
already holds most files, it would be a byte cap on top of the rule: 256 KiB,
the average chunk, not 64 KiB.

Measured on eowyn in December 2026, pushing into an empty destination and
then into one that already holds the data:

| Tree | Duplicate files | Reused in one push | Reused from an earlier push |
| --- | --- | --- | --- |
| `/usr`, 87,482 files, 2.48 GB | 3,125 files, 50 MB (2%); 27 MB of it in files under 1 MiB | none | not measured |
| Photo library, 420 files, 573 MB: 60 random 6 MB photos, 30 of them stored twice, 330 thumbnails | 60 files, 189 MB (33%); 0.6 MB of it in thumbnails | none | 20 new copies (126 MB) of photos already there: 63 KB sent |

With the rule, the photo library keeps all of its reuse: each photo is
several chunks. `/usr` gives up at most the 27 MB of duplicates under 1 MiB,
about 1% of its bytes, and only once the destination already holds them.

Within one push, irsync reuses nothing today: the duplicates are in flight at
the same time as their originals, before the originals are in the index. That
is a gap of its own, outside this design:
[#1163](https://github.com/irsync-dev/irsync/issues/1163).

The rule could cover every `WHOLE` file when the receiver's index is empty, as on a
first push into an empty folder: there is nothing to reuse then. A finer
option is for the receiver to send the sender a compact summary of its chunk
hashes (a filter) at the start, so the sender sends at once only chunks the
destination surely lacks. That costs memory and bytes for a large index, and
is worth it only if the one-chunk rule proves too crude.

### B. Send the place verdict at the end of the data stream

Today the receiver verifies a file against its chunk list, then sends
`MayPlace`. The sender stats the source again and answers with
`PlaceVerdict`: `changed` if the stat differs from the one the file was
hashed under. The receiver places the file only on `unchanged`.

Instead, the sender stats the source right after it has read a data
stream's last byte, and ends every data stream with a mark that the source
is unchanged: one more `DataChunk` holding only the number of the chunk list
(`unchanged_list`), as `MayPlace` names it, so a mark for an older list is
ignored. If the stat changed, the sender sends no mark and fails the stream,
as for a chunk that no longer matches, and the file is retried as before:
the mark only ever says `unchanged`. The receiver places the file once it has
verified the data and every data stream of the file ended with the mark for
its current list.

Every stream gets the mark, not only a file that fits on one. The sender
cannot tell which streams make up the whole file: the receiver may ask for
a file's chunks in several `NeedChunks`. With a mark on every stream the
receiver decides, and a large file sent on several streams saves its round
trip too.

**The guarantee stays the same.** The receiver's hash check already proves
the bytes are the hashed content. The stat check adds that this content came
from a file that stayed the same from hashing through reading, and that is
settled once the sender has read the last byte. Today's later check only
notices a change made after the data was read; the placed file is a
consistent copy either way, and a change right after today's verdict is not
caught either. The limits of mtime precision (#1125) are the same for both.

**Why on the data stream, not the control stream:**

- Data and verdict arrive together and in order: the receiver never holds a
  verdict that came before its data, nor waits for one still behind it, and
  needs no timeout. The verdict is in the completed stream or it is not.
- Each such file sends two control messages fewer (`MayPlace` and
  `PlaceVerdict`), which leaves less on the control stream for a lost
  packet to hold back.

**Where `MayPlace` stays, as the fallback:**

- **A stream without the mark.** A stream that ended early, was reset, or
  came from a peer that does not mark.
- **`--paranoid`.** Its checks before placing hash the source again, which
  a stat at the end of a stream cannot replace.
- **Re-requests.** When a stream is reset or lost and the receiver asks again
  with `NeedChunks`, an early verdict counts only for the data of its own
  stream. Once anything is re-requested, the receiver ignores it and sends
  `MayPlace` as today. A file placed on the marks is held to the same rule
  as one placed on `PlaceVerdict`: the sender may no longer give it up.
- **A `DELTA` file whose content is already on the destination.** No data
  is sent, so no stream can carry the verdict. The sender could send it right
  after the chunk list instead; that is left open.

**The receiver's states change.** A file in Verifying may already hold its
verdict and then goes straight to Placing. The state table in
`protocol.md` changes with it.

**What it saves.** With A, a single-chunk new file takes 1.5 round trips
instead of 3.5. A `DELTA` file takes 2.5. Each file with data to send
sends two control messages fewer.

Built in [#1193](https://github.com/irsync-dev/irsync/pull/1193), protocol
version 16.

### C. Small files without a stream slot each

After A and B, a single-chunk file still opens a data stream of its own and
keeps its slot until its data is acknowledged, about one round trip. With
128 slots and 170 ms that still caps a push at about 750 such files a second.

**First: more slots, freed early.** QUIC streams cost a few bytes to open;
the limits are irsync's own. The sender holds a slot until its data is
acknowledged, and the receiver allows 256 streams open at once. So the first
step is F (a slot is freed once its data is sent) together with a higher
limit on the receiver, 1,024 for example. Alone, F was at most 10% faster on
gimli, but that was before A and B, when control round trips were the limit.

**Then, if the slots are still the limit: small files bundled on shared data
streams.** The sender puts several single-chunk files one after another on
one data stream, each followed by its verdict (B), up to 16 files or 1 MiB
for example. The stream's header names each file. Then:

- the control stream carries no file data;
- one stream per bundle, not per file, so slots stop mattering for small
  files;
- a lost packet stalls one bundle, not every file.

**Rejected: small files' data on the control stream.** It removes the stream
and its slot, but:

- In `/usr`, files under 128 KiB, roughly the small files C is about, hold
  about 500 MB, a fifth of the bytes.
  All of it would share the one ordered stream with every `PlanItem`,
  `NeedChunks` and `FileAck`, so a lost packet would hold back data and
  every file's control messages: the problem D sets out to fix.
- A stream delivers in order, so short control messages would wait behind
  the file data sent before them.
- The control stream has one stream window, 8 MiB: at 170 ms that caps small
  files at about 49 MB/s, below what a 1 Gbit/s link carries. A larger
  window puts more data behind each loss.

### D. Several control lanes, only if measurements still call for them

Per-file messages go on one of N ordered streams (lanes), so a lost packet
holds back only the files on its lane.

**What must stay in order, and how lanes keep it:**

- **Each file's own messages** (a chunk list before its continuations, a newer
  list after an older one, a verdict after its list). The lane is the file id
  modulo N, which both sides compute, so all of a file's messages share a
  lane and nothing announces it.
- **Counters** such as `ListRoom` only add, so they may go on any lane.
- **The listing, heartbeats and `Error`** stay on the first lane.
- **End-of-phase messages** (`ListingEnd`, `RecheckDone`,
  `LinksChecked`, `SessionDone`) must come after messages on every lane:
  `SessionDone` after every `FileAck`. On one stream that is free. With
  lanes, each carries how many messages its sender sent on each lane before
  it, and the reader waits until every lane has caught up. This is the main
  cost of lanes: a new rule, and new ways to get the protocol wrong.

N (8 or 16) goes in the handshake. Lanes are bidirectional streams, so the
limit of 8 such streams has to rise.

**Why measure first.** After A, B and C, little per-file traffic is left on
the control stream:

- B takes `MayPlace` and `PlaceVerdict` off it for files on one data stream.
- A sends a single-chunk new file's chunk list at the start of its data
  stream, so such a file sends nothing on the control stream from sender to
  receiver.
- From receiver to sender, `PlanItem` and `FileAck` remain. A late
  `FileAck` only delays the sender's count of files in flight, which
  matters only when the 4,096-file limit is full.

The large-file runs show that loss costs `/usr` mostly through messages
waiting behind a lost packet, which lanes help with, not through the sender
slowing down, which they do not. So lanes are likely to be needed. They
still come last: A, B and C take most per-file messages off the control
stream first, and after them the 1% loss test is run again with a count of
the control stream's stalls. Lanes are built if those stalls still take a
large share of the time.

### E. Per-file messages on a stream of the file's own

Each file gets a stream in each direction for its messages and data. This
is the most loss-proof, but costs a stream per file and its setup, which is
what A to C try to avoid for small files.

### F. Give a slot back once its data is sent

Measured: at most 10% on gimli, before A and B. Cheap. It is the first part
of C, with a higher stream limit on the receiver.

### G. Send chunk lists before they are asked for

The sender sends each file's chunk list right after its listing entry,
without waiting for `PlanItem`. That saves a round trip for every file,
those of several chunks too, and keeps all reuse: the receiver still asks for
exactly the chunks it lacks.

Rejected: the receiver decides from the listing which files are unchanged and
skips them. With G the sender has to hash every file first, unchanged ones
included. On a repeat sync, where most files have not changed, that reads the
whole tree for nothing. It may be worth a look for a first push into an empty
destination, where every file is new; that is not part of this decision.

## Decision

Proposed. The steps run in this order, each measured before the next, and
stop once the target is met. With steps 1 and 2 and the iroh fix, the target
is met (see "Step 0 again, with the iroh fix" below), so the work stops after
step 2. Steps 3 to 5 are kept below as the plan for when a later measurement
misses the target again.

**Target**, with the default of 256 data streams:

- **The design's own:** on `test-far`, with a receiver on one CPU, `/usr`
  takes at most 1.5 times as long as one file of the same size (2.48 GB),
  both without loss and with 1% loss (`test-far` and `test-far-loss`).
  At the baseline: 1.79 and 5.98 times. The large file is the yardstick because it has almost no per-file
  cost: its time is what the link, congestion control and the receiver's CPU
  allow, and it moves with them across builds and machines.
- **The real world:** `/usr` to gimli at least twice as fast as rsync, so
  under about 107 s, the middle of three runs. At the baseline: 163 s.

**Baseline** (step 0), taken on 2026-12-25 from `main` with the
`test-far-loss` profile ([#1170](https://github.com/irsync-dev/irsync/pull/1170)), with
`tools/bench-sim.sh` on eowyn and `tools/bench-link.sh` from eowyn to gimli:

| On `test-far`, receiver on one CPU, 3 runs each | Without loss | With 1% loss |
| --- | --- | --- |
| One 2.48 GB file | 48.4 s (43.1–53.4) | 90.5 s (88.4–344.2) |
| `/usr` | 86.5 s (86.2–86.7) | 541.2 s (347.2–541.6) |
| `/usr` against the file | **1.79×** | **5.98×** |
| Photo library | 11.4 s (11.4–12.2) | 12.5 s (11.9–14.4) |

| eowyn to gimli, `/usr`, 3 runs each | Median | Range |
| --- | --- | --- |
| rsync over ssh | 214.8 s | 214.5–214.9 |
| irsync | 163.2 s (0.76× rsync's time) | 151.5–173.2 |

Medians, with the range in brackets. Without loss the runs agree within a few
seconds; with loss they vary a lot, even for the one file (88 s twice, 344 s
once), so later steps take 5 runs with loss. The numbers in Context are
older, from 128 streams and other builds; these replace them for comparing
steps.

**Step 1** ([#1181](https://github.com/irsync-dev/irsync/pull/1181)), measured
on eowyn on 2026-12-25, without loss:

| On `test-far`, receiver on one CPU | Baseline | With step 1 |
| --- | --- | --- |
| One 2.48 GB file | 48.4 s | 43 s |
| `/usr` | 86.5 s | 56.5 s (49.1–56.8) |
| `/usr` against the file | 1.79× | **1.30×** |

Without loss, step 1 meets the design's target.

With loss, `test-far-loss` cannot compare steps. The one large file alone took
anywhere from 59 to 961 s, and the same seed gave 62 s once and 353 s the next
time. After a burst of losses, BBR can get stuck with a small window for
minutes
([#1167](https://github.com/irsync-dev/irsync/issues/1167)). So step 1 was
compared on `test-far-loss-even`
([#1185](https://github.com/irsync-dev/irsync/pull/1185)): the same link
losing 1% of the packets one at a time. Both builds had that profile added,
and they ran 5 rounds, taking turns:

| On `test-far-loss-even`, 5 runs each | Before step 1 | With step 1 |
| --- | --- | --- |
| One 2.48 GB file | 47.0 s (46.2–74.2) | 61.8 s (47.5–168.3) |
| `/usr` | 66.3 s (61.7–371.3) | 74.1 s (55.9–100.9) |
| Photo library | 12.1 s (11.9–13.1) | 12.4 s (12.1–13.0) |

Under even loss step 1 shows no gain: the runs vary more than the builds
differ. Even loss is steadier than bursts, but still has a rare slow run
(371 s, 168 s) of the same kind. Even before step 1, `/usr` takes only about
1.4 times as long as the file under even loss, against 6 times with bursts.
So most of what bursty loss costs `/usr` comes from congestion control
(#1167), not from the per-file exchange.

**Step 2** ([#1193](https://github.com/irsync-dev/irsync/pull/1193)), measured
on eowyn on 2026-12-26 against `main` with step 1, 5 runs each, taking turns:

| Receiver on one CPU | With step 1 | With step 2 |
| --- | --- | --- |
| `/usr`, `test-far` | 47.1 s (44.1–63.5) | 46.9 s (43.7–63.1) |
| One 2.48 GB file, `test-far` | 43.3 s (42.9–43.5) | 43.6 s (42.6–52.2) |
| `/usr` against the file, `test-far` | 1.09× | 1.08× |
| `/usr`, `test-far-loss-even` | 72.7 s (60.2–81.4) | 68.8 s (51.0–981.6) |
| One 2.48 GB file, `test-far-loss-even` | 48.9 s (47.2–65.0) | 51.4 s (48.0–61.9) |
| Photo library, `test-far` | 11.1 s | 11.1 s |

No change on the simulated link: since step 1, `/usr` there takes about as
long as one file of the same size, so per-file round trips no longer set its
time. The 981.6 s run is the trap from #1167. (`main` measured 1.09× here
against 1.30× for step 1 the day before.)

**Steps 1 and 2 to gimli**, measured on 2026-12-26, `/usr`, 3 runs each,
taking turns, the daemon on gimli swapped to the matching build before each
run:

| eowyn to gimli, `/usr` | Median | Range |
| --- | --- | --- |
| Baseline (2026-12-25) | 163.2 s | 151.5–173.2 |
| With step 1 | 139.0 s | 134.0–167.5 |
| With step 2 | 149.7 s | 146.4–160.6 |

Steps 1 and 2 together take about 15% off the baseline, about as much as
gimli varies from run to run, and step 2 shows no gain of its own. The
target, about 107 s, is not met. In a push of about 140 s gimli's daemon
uses about 72 s of CPU in both builds, so it is still idle half the time;
what it waits for is not the per-file round trips that steps 3 to 5 remove.

**What gimli's daemon waited for**, traced on 2026-12-26: iroh threw away
about one packet in eight that the daemon sent (acknowledgements and small
replies), and QUIC counted each one as lost. The network lost nothing: a UDP
probe on the same path during a push lost 0 of 100,000 packets, the NIC and
kernel counters on both hosts showed no drops, and eowyn's iroh received
over 99.5% of the bytes gimli's iroh sent, while gimli counted about 9% lost.

The cause is in iroh 1.7.0. When the socket's send returns "not ready",
iroh drops the packet instead of waiting. On a busy receiver, "not ready"
came from tokio's work limit per task (its cooperative budget), which the
connection task had used up on the packets it read, not from a full socket:
all 2,825 and 2,467 drops of two traced pushes happened with the budget
used up. The daemon's congestion window then stayed at 6–20 KB, so its
replies waited seconds in the queue. A one-CPU receiver taking in 12 MB/s
hits this all the time; eowyn, sending, dropped 2 packets in a push.

The fix runs the send outside the budget. irsync takes iroh from
irsync-dev's fork with that fix
([#1230](https://github.com/irsync-dev/irsync/pull/1230)), until iroh
fixes it upstream
([n0-computer/iroh#4809](https://github.com/n0-computer/iroh/issues/4809),
tracked in [#1257](https://github.com/irsync-dev/irsync/issues/1257)).
Measured on 2026-12-26, both builds from the same commit of `main` (steps
1 and 2 in), 3 runs each, taking turns:

| eowyn to gimli, `/usr` | Median | Range | gimli's CPU |
| --- | --- | --- | --- |
| `main` | 135.7 s | 130.3–140.2 | 71.6 s |
| With the iroh fix | **76.3 s** | 76.2–76.8 | 67.3 s |

With the fix the drops went from about 2,500 per push to 0, the packets
counted lost from about 3,000 to 5–9, and the runs agree within a second.
`/usr` to gimli now takes 0.36 times rsync's 214.8 s, so **the real-world
target (under about 107 s) is met**.

**Step 0 again, with the iroh fix**, measured on 2026-12-28 on `main` at
14d97f77 (steps 1 and 2 and the fix), the same set as the baseline. On
`test-far`, receiver on one CPU, 5 runs each:

| Profile | `/usr` | One 2.48 GB file | `/usr` against the file | At the baseline |
| --- | --- | --- | --- | --- |
| `test-far` | 51.7 s (50.7–52.9) | 42.9 s (42.3–43.7) | **1.21×** | 1.79× |
| `test-far-loss` | 164.2 s (71.5–500.5) | 123.2 s (94.0–301.4) | **1.33×** | 5.98× |
| `test-far-loss-even` | 71.9 s (58.8–94.2) | 47.0 s (44.9–48.1) | 1.53× | not taken |

The photo library took 10.9–11.8 s on every profile, as at the baseline.

| eowyn to gimli, `/usr`, 3 runs each, taking turns | Median | Range |
| --- | --- | --- |
| rsync over ssh | 221.0 s | 220.8–236.0 |
| irsync | **76.0 s** (0.34× rsync's time) | 75.5–77.7 |

Both targets are met: the design's own on `test-far` and `test-far-loss`,
and the real world's with room to spare. Bursty loss changed most: `/usr`
went from 541 s to 164 s at the median. On the one-CPU receiver of the
simulated link, part of what looked like the cost of the per-file exchange
under loss was iroh's dropped sends. The runs with bursty loss still vary
a lot, from the stuck window of #1167. Under even loss, `/usr` is where it
was on 2026-12-26 (68.8 s).

Without loss, `/usr` took 51.7 s here against 46.9 s with step 2 two days
earlier. A same-day run settles that it is a difference between days, not a
cost of the fix.

**The fix alone, same day**, measured on 2026-12-28: the same commit of
`main` built twice, once with plain iroh 1.7.0 from crates.io, taking turns
over 5 rounds, both builds with the same netsim seed in each round, so they
lost the same packets. Receiver on one CPU, medians with the range:

| On the simulated link | Without the fix | With the fix |
| --- | --- | --- |
| `/usr`, `test-far` | 53.1 s (47.1–79.7) | 52.0 s (49.6–65.8) |
| `/usr`, `test-far-loss` | **330.9 s** (69.3–1,746.9) | **76.5 s** (46.2–565.1) |
| `/usr`, `test-far-loss-even` | 67.5 s (50.0–84.0) | 65.0 s (55.4–93.4) |
| One 2.48 GB file, `test-far` | 42.4 s (41.9–50.5) | 43.4 s (41.4–53.6) |
| One 2.48 GB file, `test-far-loss` | 61.2 s (57.4–121.2) | 81.0 s (48.3–339.9) |
| One 2.48 GB file, `test-far-loss-even` | 48.8 s (47.5–93.7) | 47.9 s (38.5–50.5) |

- **No cost without loss**, nor under even loss.
- **`/usr` with bursty loss** was faster with the fix for every seed: 79
  against 1,502 s, 565 against 1,747 s, 46 against 69 s, 77 against 321 s
  and 75 against 331 s. In the slow runs without the fix the receiver also
  used more CPU, up to 91 s against 25–45 s.
- **The one large file** shows no clear difference: with bursty loss both
  builds swing between about 50 and 340 s, the stuck window of #1167.

So the drops hit the receiver hardest when it handles many small files
under bursty loss: that is where most of the "per-file cost under loss" of
Context came from.

**Steps:**

0. **A fixed baseline.** One build, one set of runs, recorded here:
   `/usr` and one file of the same size on `test-far` and `test-far-loss`,
   five runs each with loss since those vary; `/usr` to gimli, three runs
   alternating, since gimli varies by about 15%; the photo library, first
   and second push, to show reuse is kept; one large file, so large files
   do not get slower; and a push over the LAN, so short links do not get
   slower. This needs `test-far` (from #1118) with its loss setting in the
   tree. Every later step runs the same set.
1. **F with a higher stream limit on the receiver.** No protocol change, a
   few lines. It shows early whether the slots are the limit now.
2. **B: the verdict at the end of each data stream.** It helps every file
   with data to send, `DELTA` files too, and brings the new format:
   per-file messages carried on the data stream.
3. **A: single-chunk new files sent without waiting, their chunk list on
   the data stream.** It builds on B's format. With B, 3.5 round trips per
   such file become 1.5.
4. **Bundling small files (C)**, only if the slots are still the limit.
5. **Control lanes (D)**, only if the 1% loss test still shows the control
   stream's stalls taking a large share of the time.

Each step is a pull request of its own; each that changes the wire format
bumps `PROTOCOL_VERSION`.

E is not chosen: it costs too much for small files. Small files' data on the
control stream is rejected (see C), and so is G, which would hash unchanged
files for nothing.

Outside these steps: duplicates within one push
([#1163](https://github.com/irsync-dev/irsync/issues/1163)), the loss
bursts when noq opens a new path with a large window
([#1167](https://github.com/irsync-dev/irsync/issues/1167)), and going
back to upstream iroh once it has the fix for dropped sends
([#1257](https://github.com/irsync-dev/irsync/issues/1257)).

## Consequences

- A new protocol version for each step that changes the wire format. Until
  the first release there are no compatibility paths: a peer of another
  version is refused with `VERSION_MISMATCH` (see `protocol.md`).
- The receiver's file states change: data can arrive before `NeedChunks`
  would have been sent, and the verdict before `MayPlace`. The state tables
  in `protocol.md` and the receiver's planner change with them.
- Resume and crash safety must stay as they are: a file is still placed
  only after it is verified and the source is unchanged.
- **A dry run sends no data.** Today it never asks for any; with A the sender
  would send single-chunk files unasked. A is off in a dry run, which the
  sender knows from the handshake.
- **What the receiver decides after the chunk list costs bytes.** The list
  carries the source's stat. If an option makes the receiver skip a file
  after reading it, A has already sent the data. Each such decision moves
  before `PlanItem`, or that file keeps `NeedChunks`.
- **A resumed `.part`.** On resume the receiver names the bytes it holds
  (`held`). A single-chunk file sent unasked repeats them, at most 1 MiB;
  the unasked stream replaces what the `.part` held.
- **QUIC's windows bound the unasked data, not the receiver's requests.** Up
  to 4,096 files are in flight; the connection's 64 MiB window and the stream
  limit bound what is on its way. The receiver writes it straight into
  `.part` files and never holds it in memory.
- **Unasked data only where invited.** It is allowed only for a single-chunk
  `WHOLE` file the receiver planned, once per chunk list; anything else is
  a protocol error. Data for a file no longer in flight is ignored, as today.
- **Retries stay as they are.** A source that keeps changing, or a hash
  mismatch, gets one re-offer, then `SourceError`; a re-offer may again go
  unasked.
- **A slot freed early still reports errors (F).** Its stream is still awaited
  in the background, and a refusal by the receiver still fails the file.
- **Work that comes with it:** new frame kinds in the wire trace, fuzz
  targets for the new frames, netsim tests for lost streams that carry a
  verdict, and updates to `protocol.md`, `transfer-algorithm.md` and the
  per-file exchange in ADR-0024.
- The netsim profile `test-far` (from #1118) gets a loss setting, so each
  step can be measured with loss.

## Open questions

- **When steps 3 to 5 come back.** Proposed: when a push misses the target
  on `test-far`, `test-far-loss` or to gimli, or a new kind of link (a
  slower receiver, a longer round trip) shows the per-file round trips
  setting the time again. Step 3 is the first to build then.
- **Which loss profile the target uses.** `test-far-loss` is too noisy to
  compare steps (#1167), though with the iroh fix its medians meet the
  target (1.33×). Over `test-far-loss-even` `/usr` is at 1.53 times the
  file. Proposed: keep the target on `test-far` and `test-far-loss` as
  written, compare changes on `test-far-loss-even` with more runs, and
  look at the loss target again once #1167 is understood.
- **Answered by the measurements, at their step:** a byte cap of 256 KiB on
  top of A's one-chunk rule, and whether A should cover every `WHOLE` file
  when the receiver's index is empty (step 3); the receiver's stream limit
  (step 1); the bundle size (step 4); the number of lanes (step 5).
- Which options make the receiver decide about a file after its chunk list
  arrives; each must move before `PlanItem` or keep `NeedChunks` (step 3).
- Whether a `DELTA` file with no data to send should get its verdict right
  after its chunk list.
- Whether a bundle (step 4) carries one verdict per file. Proposed: yes, so
  one changed file does not fail the whole bundle.
