# DRAFT: Fewer round trips per file, and control messages that survive loss

- **Status:** Draft
- **Date:** 2026-12-24
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:perf`, `area:protocol`
- **Issues:** [#1111](https://github.com/irsync-dev/irsync/issues/1111), part of [#538](https://github.com/irsync-dev/irsync/issues/538)
- **Pull requests:** none yet
- **Supersedes:** none. Changes the per-file exchange in
  `book/src/reference/protocol.md` and needs a new protocol version.

## Summary

Over a long link, a push of many small files is limited by round trips,
not by bandwidth, CPU or disk. Each file takes three and a half round trips
from `PlanItem` to `FileAck`, and holds a data stream slot for at least one
of them. One lost packet on the control stream also holds back every
file's next message.

This draft proposes three steps, each measured before the next:

1. **Cut the per-file exchange from 3.5 round trips to 1.5.** The sender
   sends a `WHOLE` file's data without waiting for `NeedChunks`, and
   sends its place verdict without waiting for `MayPlace`.
2. **Send the data of small files on the control stream**, so they need
   no data stream and no slot.
3. **Spread the per-file control messages over several ordered streams**,
   so a lost packet stalls only the files on its stream.

## Context

### What was measured

`/usr` of an Ubuntu machine: 87,482 files, 2.4 GB, most of them small.
Pushed from eowyn (32 CPUs) to a receiver on one CPU, with 128 data
streams. Measured in December 2026 for #1111.

| Link | Time |
| --- | --- |
| Loopback, no simulated link | 29 s |
| Simulated, 170 ms round trip, 1 Gbit/s, no loss (`test-far`) | 144 s |
| Same, about 1% loss in bursts of about 50 packets | 385 s |
| Same, about 3% loss in bursts | 2,223 s |
| Real: eowyn to gimli (1 vCPU, about 170 ms round trip) | 150–200 s |
| rsync over ssh, eowyn to gimli | 216 s |

On the push to gimli:

- The path does not lose plain UDP up to 60 MB/s, even in bursts of 500
  packets. irsync's losses come in a few bursts when noq opens a new path
  with a large window, not as a steady trickle.
- gimli acknowledges promptly (about 2 ms on average). A finished data
  stream waits about one round trip for its acknowledgement.
- Both sides are mostly idle: the sender runs in 16% of samples, the
  receiver in 36%. The rest of the time both wait for the network. The disk
  waits are about 1%.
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

All per-file messages share one ordered control stream. When one of its
packets is lost, everything behind it waits for the resend, at least one more
round trip. With thousands of files in flight, that stalls thousands of
files at once, which is why 1% loss makes the push 2.7 times slower.

## Options

### A. Send a `WHOLE` file's data without waiting for `NeedChunks`

When the receiver asks for `WHOLE`, it has nothing to reuse and will ask for
every chunk. The sender can open the data stream right after
`ChunkListStart`. Saves one round trip per new file. `DELTA` and
`APPEND` keep `NeedChunks`.

### B. Send the place verdict without waiting for `MayPlace`

The sender checks the source's stat again once it has read the last byte,
and sends `PlaceVerdict` right after the data. The receiver places the file
once it has verified the data and has the verdict. Saves one round trip per
file.

The guarantee stays the same: the file is placed only if the source did not
change from hashing to the last byte read. Today's check happens later
(when `MayPlace` arrives), which adds nothing to that guarantee. The verdict
must name its chunk list, as `MayPlace.gen` does today, so a stale one is
dropped.

### C. Small files' data on the control stream

For files below a threshold (for example 16 KiB), `ChunkListStart` carries
the data. No data stream is opened, and no slot is held. With A and B, a
small file then costs a `PlanItem`, one combined message and a `FileAck`.

The cost: more bytes on the control stream, so a lost packet there holds
back more. That makes D more important.

### D. Several control lanes

Per-file messages go on one of N ordered streams (lanes), chosen by file id,
so each file's messages stay in order. Session-wide messages (listing,
`ListRoom`, `SessionDone`, `Error`) stay on the first lane. A lost packet
then holds back about 1/N of the files. N could be 8 or 16.

### E. Per-file messages on a stream of the file's own

Each file gets a stream in each direction for its messages and data. This
is the most loss-proof, but costs a stream per file and its setup, which is
what A to C try to avoid for small files.

### F. Give a slot back once its data is sent

Measured: at most 10% on gimli. Cheap, and it can come with A, but it
doesn't fix the problem on its own.

## Decision

Proposed, step by step, measuring each on `test-far` with and without 1%
loss and on the push to gimli before the next:

1. A and B together: 3.5 round trips per file become 1.5.
2. C, if step 1 leaves the slots as the limit.
3. D, if loss still costs more than about 1.5 times the clean time.

E is not chosen: it costs too much for small files. F comes with step 1
if it measures well with it.

## Consequences

- A new protocol version: older peers keep today's exchange. Both sides
  must support both until the old version is dropped.
- The receiver's file states change: data can arrive before `NeedChunks`
  would have been sent, and the verdict before `MayPlace`. The state tables
  in `protocol.md` and the receiver's planner change with them.
- Resume and crash safety must stay as they are: a file is still placed
  only after it is verified and the source is unchanged.
- The netsim profile `test-far` (from #1118) gets a loss setting, so each
  step can be measured with loss.

## Open questions

- Where do the loss bursts on the real path to gimli come from, when noq
  opens a new path with a large window? That is a noq question, separate from
  this design.
- The right threshold for C, and the right N for D.
- Whether B needs a way for the receiver to ask again, as `MayPlace` does
  now, when a verdict is lost with a reset stream.
