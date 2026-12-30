# ADR-0006: Transfer by content-defined chunks, and carry the client options in the handshake

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-proto`, `irsync-engine`, `area:protocol`
- **Issues:** [#111](https://github.com/irsync-dev/irsync/issues/111), [#126](https://github.com/irsync-dev/irsync/issues/126), [#226](https://github.com/irsync-dev/irsync/issues/226), [#281](https://github.com/irsync-dev/irsync/issues/281), [#293](https://github.com/irsync-dev/irsync/issues/293),
  [#340](https://github.com/irsync-dev/irsync/issues/340), [#387](https://github.com/irsync-dev/irsync/issues/387), [#548](https://github.com/irsync-dev/irsync/issues/548), [#566](https://github.com/irsync-dev/irsync/issues/566), [#567](https://github.com/irsync-dev/irsync/issues/567)
- **Pull requests:** [#128](https://github.com/irsync-dev/irsync/pull/128), [#163](https://github.com/irsync-dev/irsync/pull/163), [#164](https://github.com/irsync-dev/irsync/pull/164), [#227](https://github.com/irsync-dev/irsync/pull/227), [#287](https://github.com/irsync-dev/irsync/pull/287),
  [#296](https://github.com/irsync-dev/irsync/pull/296), [#309](https://github.com/irsync-dev/irsync/pull/309), [#411](https://github.com/irsync-dev/irsync/pull/411); the first design and the rulings of October 2026
  predate the project's pull requests
- **Supersedes:** none

This ADR is written after the fact. It is built from the "Transfer"
section of the first design
(`docs/superpowers/specs/2026-10-17-irsync-design.md`) and from the
rulings on the handshake in the project's first decision log
(`docs/IRSYNC_DECISIONS.md`). Both files are history: they no longer
exist. The ADR covers the wire protocol of a transfer: how a file is cut,
compared and sent, and which of the client's options and the receiver's
results travel in `Hello` and `SessionDone`. Where the code has moved on
since, the text keeps the history and says what is true today.

## Summary

irsync cuts every file into content-defined chunks (FastCDC, 64 KiB to
1 MiB), hashes each chunk and the whole file with BLAKE3, and sends only
the chunks the receiver does not already hold somewhere under its root.
The chunk sizes are constants of the protocol. The daemon learns what the
client asked for from the handshake: first only the receiver-side options
a push cannot work without, and since 2026-10-29 every option that changes
what the far side does. The receiver's per-path errors come back in
`SessionDone`, so a push can exit 23.

## Context

irsync is a one-way sync over iroh whose session outlives its connections
([ADR-0001](ADR-0001-sessions-that-outlive-connections.md)). The transfer had to fit that: a slow, unreliable link, a large
photo library in which files are often moved or renamed, and a run that
may stop at any byte and go on later.

Two facts shaped the handshake:

- **The daemon is a separate process with its own options.** The user
  types flags on the client. On a push the daemon is the receiver, and
  deletion, dry run, `-u`, `-c` and the preserve flags are all things a
  receiver does. On a pull the daemon is the sender, and it walks the
  tree, so `--exclude` is its business. The daemon knows none of this
  unless the client says so.
- **The receiver knows what went wrong on its side.** A file it could not
  create, a directory it could not make: on a push only the daemon sees
  them, and the client has to exit with the right code.

The first design was "the binding authority" of the first version. The
decision log recorded what the design and the plan left open or disagreed
on, as numbered rulings (R1, R2 and so on; those told here run to R39).
The numbers match the ruling numbers used in commit messages and review notes of the time, and code comments
still use some of them (`set_sync_options` in
`crates/irsync-engine/src/session/engine.rs` names Ruling 19, R36 and
R38). This ADR keeps the old numbers so those citations can be traced.

### Requirements

- Must: both sides cut a file into the same chunks, so a chunk list
  computed once can be cached and compared.
- Must: a file that has not changed costs no read. A file whose content is
  already on the receiver, under any name, costs no transfer.
- Must: only a verified file appears under its final name.
- Must: progress on a half-received file survives a dropped connection, a
  killed process and a fresh invocation.
- Must: a push behaves like the same pull would: the same flags mean the
  same thing whichever side receives.
- Must: the client never names a directory outside the destination on the
  daemon's side.
- Must: a push exits 23 when the daemon could not create or place
  something.
- Should: one very large file does not hold up the files behind it.

### Out of scope

- The session model, session ids and what "resume" means: [ADR-0001](ADR-0001-sessions-that-outlive-connections.md) and
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- The index that caches chunk lists and partial records, and the garbage
  collection of `.part` files: [ADR-0005](ADR-0005-session-index-and-gc.md).
- What metadata is carried and how owners are mapped (`--numeric-ids`,
  the `user` and `group` names of an entry): [ADR-0007](ADR-0007-metadata-and-special-files.md).
- The deletion passes themselves, and the rule that a push with
  `--delete` and filters needed `--delete-excluded` (was R22): [ADR-0008](ADR-0008-deletion-during-transfer.md).
- Bounded queues, the listing stream of its own, chunk lists sent in
  pieces into room the receiver grants, and the limits a peer may not
  exceed: [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md).
- Where the receiver may write, and how temporary names are shortened to
  fit: [ADR-0014](ADR-0014-receiver-write-containment.md).
- Files that change while they are sent (`MayPlace`, `PlaceVerdict`,
  `--paranoid`, `Settle`): [ADR-0015](ADR-0015-source-changes-during-sync.md).
- The `platform` field of `Hello`: [ADR-0010](ADR-0010-windows-port-and-platform-crate.md). The trace context in
  `Hello`: [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md). The `admin` request: [ADR-0037](ADR-0037-admin-service.md). The remote path as
  typed, and single-file sources: [ADR-0021](ADR-0021-command-grammar-and-operands.md).
- Congestion control, window sizes, the default of `--parallel` and the
  default of fsync, as measured later: [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- rsync's full filter grammar beyond include and exclude rules and the
  `--include-from` and `--exclude-from` files. The decision log listed it
  as out of scope for the first version, and it still is.

## Options considered

### The transfer algorithm

Not recorded at the time. The first design states the algorithm and marks
several numbers as "author's call" (the 64 MiB split threshold, the window
sizes, the extra read for rename detection), but names no alternative that
was weighed against content-defined chunks. The book compares the result
with rsync's algorithm in `book/src/explanation/transfer-algorithm.md`.

One trade-off was written down. Rename detection cost one extra local read
of each new file on the sender, "mostly served from page cache". The
design accepted it, because on a slow link saving one photo pays for a lot
of local reads, and gave `--no-rename-detection` to those on a fast LAN.

### Which client options cross the wire

#### Option 1: Only what a push cannot work without (R10)

The daemon uses full archive preservation and no checksum mode, and filter
rules apply only to the sender's own walk. `Hello` carries the
receiver-side options added one by one (R19, R25, R30) and nothing else.

- **Good:** a small `Hello`; the first version ships sooner.
- **Bad:** a push and a pull with the same flags differ. A push applies
  all metadata whatever the client asked for. A pull ignores `--exclude`,
  since the daemon walks without the rules. A push with `--delete` and
  filters could delete what the client had excluded, so it had to be
  refused unless `--delete-excluded` was given (R22).
- **Cost to build:** none beyond the fields already added.
- **Cost to reverse:** recorded as "a `Hello` extension".

#### Option 2: Every option that changes what the far side does

`Hello` carries the preserve flags (R36), the compiled filter rules (R38)
and a relative `--partial-dir` (R39).

- **Good:** the daemon does what the client would do in its place, in both
  directions. R22's refusal is no longer needed.
- **Bad:** more of the client's input reaches the daemon and must be
  checked there: a path (`partial_dir`) and patterns (`filters`).
- **Cost to build:** three `Hello` fields and their handling in the
  daemon's roles.
- **Cost to reverse:** not recorded.

#### Option 3: Ignore an option the daemon cannot honour

Considered for `-u` and for `--partial-dir` on a push.

- **Bad:** silently ignoring `-u` on a push would overwrite newer files.
  A `--partial-dir` that is only warned about leaves the user believing
  the partial files are somewhere they are not. Both lost: `-u` travels
  (R30), and `--partial-dir` on a push became a refusal (R30), later
  narrowed to absolute paths (R39).

## Decision

### The transfer (first design, 2026-10-17)

We will transfer files as content-defined chunks.

**Chunking.** Files are cut with FastCDC (the 2020 variant, normalisation
level 1) with a minimum of 64 KiB, an average of 256 KiB and a maximum of
1 MiB. Each chunk is hashed with BLAKE3, and so is the whole file; one
pass computes both. The sizes are constants of the protocol: both sides
must agree, and changing them makes every cached chunk list worthless, so
they are versioned with the index schema.

Today: unchanged. The constants are `CHUNK_PARAMS` in
`crates/irsync-proto/src/chunk.rs`. The client sends them in every push
and pull (`SyncRequest.chunk_min`, `chunk_avg`, `chunk_max`), and the
daemon refuses a request whose values differ with `VERSION_MISMATCH`
("chunk params mismatch", `sync_check` in
`crates/irsync-daemon/src/daemon.rs`). The index stores them in its
`meta` table (`crates/irsync-engine/src/index.rs`).

**The decision per file**, made by the planner from the two listings:

- Destination present and the quick check equal (size and mtime; with
  `-c`, the hash): skip. No bytes are read.
- Destination present and the quick check differs: the sender chunks and
  hashes the file in one pass and caches the result in its index. If the
  whole-file hash equals the receiver's (which the receiver computes on
  demand if its index lacks it), only the metadata is updated.
  Otherwise it is a **delta**: the sender sends the new chunk list; the
  receiver answers with the chunks it lacks, after looking at the old
  file's chunk list and at its index's table from chunk hash to path and
  offset; the sender sends only those.
- Destination missing: the sender hashes the file ahead of sending it
  (a bounded lookahead, run alongside the transfer of earlier files) and
  sends the hash first. If the receiver's index knows a file with that
  whole-file hash under its root, the receiver makes a **local copy**
  instead. This catches moved and renamed files, which photo libraries
  have many of. Otherwise the file is a **whole-file transfer**: all
  chunks. `--no-rename-detection`, an irsync flag, skips the hash ahead
  for a fast LAN; the whole-file hash is then computed while streaming,
  for verification only. With `--delete` the stale copy of a moved file
  goes in the deletion pass as usual.

**Streams.** The control stream carries listings, plans, chunk
negotiations and acknowledgements. File data goes over unidirectional
data streams, one per file in flight. A file larger than 64 MiB is split
into ranges, each on its own stream, so that one huge file does not hold
up the pipeline. `--parallel N` bounds the files and ranges in flight;
the design's default was 32. The design notes that QUIC streams on one
connection share one congestion controller: parallel streams buy
pipelining, disk concurrency and freedom from head-of-line blocking, not
more bandwidth.

**Transport tuning.** BBR for congestion control, with Cubic as a choice.
A connection receive window of 64 MiB and a stream window of 8 MiB, as
"starting values, to be tuned by measurement". `--bwlimit` limits the
rate as rsync's does.

Today: the default is still BBR, with Cubic as the choice
(`congestion = "cubic"`). The code uses noq's BBR version 3
(`Bbr3Config` in `crates/irsync-engine/src/net/endpoint.rs`); the design
named quinn's BBR. The window sizes and the measurements are in
[ADR-0024](ADR-0024-performance-and-durability-defaults.md).

**The receiver's write path.** A file is written to a temporary file in
the same directory, `.irsync.<name>.part`, with no session id in the
name. Chunks are written at their offsets as they arrive, so ranges may
arrive out of order. The file is then fsynced, its whole-file BLAKE3 is
checked against the sender's, the metadata is applied, and the temporary
file is renamed over the destination. Only a verified file ever appears
under its final name.

**A partial file belongs to its path, not to a session.** The index
records, per destination path, which chunk ranges of the `.part` file
are written, with their hashes. Any session, resumed or fresh, that is
about to write that path first adopts the partial file: it hashes the
recorded ranges again, keeps those that verify, and asks the sender only
for the rest. So resume works chunk by chunk across invocations, not only
across reconnects. A `.part` file with no index record is re-chunked, its
chunks are offered as local material, and it is then overwritten.

**irsync's own leftovers.** `.part` files and their index records whose
destination is in no live or dormant session are removed after the
dormant timeout (7 days by default), by the daemon's collector and by the
client on its next run against that root. They are irsync's own marked
temporary files, not the user's data, so removing them does not break the
rule against silent deletion. `irsync gc --dry-run` lists them.
`--partial-dir` is accepted for rsync compatibility and moves the `.part`
files; there is no mode that throws partial progress away.

**Acknowledgement.** The receiver acknowledges each chunk range once it is
written to the temporary file (not after fsync), and the file once it is
renamed. The sender treats a file as done only at the file's
acknowledgement. Session progress is kept per file, plus a bitmap of
received chunks for files in flight.

### What changed in the transfer since

In time order. The code is the source of truth; the messages are in
`crates/irsync-proto/proto/irsync/v1/` and described in
`book/src/reference/protocol.md`.

- **2026-10-17, as first built.** The first control messages had
  `PlanItem` (actions `WHOLE` and `DELTA`), a chunk list, `NeedChunks`,
  `FileAck` and `SessionDone`. There was no message that acknowledges a
  chunk range, and there is none today: `FileAck` is the only
  acknowledgement of a file. Progress on a file in flight is the partial
  record in the receiver's index (`PartialRanges` in `session.proto`:
  verified byte ranges), not a bitmap.
- **2026-10-22.** A delta got finer than a chunk: for a missing chunk of a
  `DELTA` file the receiver offers block signatures of its old file
  (`ChunkBasis`), and the sender may answer with copies and literals.
  The same day brought `--inplace`, `--append` and `--append-verify`
  (action `APPEND`), and a fresh `.part` that starts as a reflink clone of
  the old file where the filesystem allows. With `--inplace` a changed
  file is written into the destination itself, so "only under a temporary
  name" holds for the default mode only.
- **2026-11-05. The local copy by whole-file hash is gone.** The planner
  looked up every new file's whole hash before it planned the next one.
  The writer's chunk lookup already finds those chunks, so the lookup, the
  `LocalCopy` decision and the index's whole-hash lookups were removed. A
  new file is always planned `WHOLE`, and a moved or copied file is found
  chunk by chunk in the index. `--no-rename-detection` now turns off what
  remains: filling a file from chunks that other local files hold. A
  changed file still reuses its own old version. The flag used to stay on
  the client, so a receiving daemon reused local files anyway; it now
  travels in the handshake (first as `Hello.no_local_reuse`, today
  `SyncRequest.no_rename_detection`). Measured at the time: a push of a
  33,000-file tree after a `gc` went from 2.0 to 2.2 s down to 1.0 to
  1.2 s, daemon CPU from 14.6 s to 13.3 s, context switches from 430,000
  to 310,000; a push over about 33,000 stale entries went from 2.4 s to
  1.1 s. The sender no longer sends a hash ahead: it digests a requested
  file and sends its chunk list, which carries the whole-file hash.
- **2026-11-06.** Listings left the control stream for a stream of their
  own ([ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md)).
- **2026-11-08.** The receiver flushes a file to disk only with `--fsync`,
  as rsync does ([ADR-0024](ADR-0024-performance-and-durability-defaults.md)).
- **2026-11-11.** The receiver asks the sender before it places a file
  (`MayPlace`, `PlaceVerdict`), so `FileAck` `DONE` comes only after the
  sender says the source is unchanged ([ADR-0015](ADR-0015-source-changes-during-sync.md)).
- **2026-11-24.** A chunk's bytes travel in pieces of at most 64 KiB, and
  a chunk goes on where a dropped connection left it (`NeedChunks.held`,
  `PartialRanges.held`). Before that only whole chunks survived a
  reconnect, so a link that dropped before one chunk crossed could never
  deliver it ([#281](https://github.com/irsync-dev/irsync/issues/281), [#287](https://github.com/irsync-dev/irsync/pull/287)).
- **Verification by chunk, with no read-back (2026-10-22, 2026-11-29).**
  The design verified the whole file after writing. Since 2026-10-22 the
  receiver checks each chunk against its hash and folds the whole-file
  hash from the verified chunks, without reading the file back
  (`crates/irsync-engine/src/part_file.rs`). A chunk that arrives whole
  (a local copy, or with `--inplace`) is checked before it is written.
  Since [#287](https://github.com/irsync-dev/irsync/pull/287) the pieces of a chunk from the sender go into the `.part` as
  they come, so that a drop can go on mid-chunk, and the chunk is checked
  once it is complete. Since 2026-11-29 that check runs on a copy of the
  pieces kept in memory; a chunk continued from an earlier connection, or
  one with no room in the 32 MiB memory budget, is read back from the
  `.part` ([#411](https://github.com/irsync-dev/irsync/pull/411)).
- **2026-12-15. One frame per role on the control stream** ([#566](https://github.com/irsync-dev/irsync/issues/566),
  protocol version 14). The single `Control` frame, one `oneof` of every
  control message, became two: the sender writes `SenderFrame`s and the
  receiver `ReceiverFrame`s, whichever of them is the client. Every control
  message but `Heartbeat` and `Error` goes one way only, so the split is by
  role and not by session phase: the phases interleave on one stream (a
  re-checked or re-linked file goes back through planning and its chunk
  list), so a split by phase would only add a wrapper, or need a stream per
  phase. The two frames' field numbers do not overlap, so a frame read as
  the other role's holds no message, which is now a protocol error (an
  empty frame used to be logged and ignored). The engine's stream plumbing
  is generic over the frame (`CtrlFrame` in
  `crates/irsync-engine/src/session/control.rs`), so a role cannot queue a
  message of the other. With it, some names and fields moved:
  `Settle`, `Replan` and `Settled` are `Recheck`, `RecheckChanged` and
  `RecheckDone` (the `--paranoid` re-check); `Unlinked` is `LinkChanged`;
  the one-off totals of a resumed session left `Heartbeat` for a
  `ResumeTotals` message of their own; and `session.proto`, which is never
  sent, moved to its own package, `irsync.index.v1`.

What is unchanged: the chunking, BLAKE3, the `.irsync.<name>.part` name,
partial files that belong to the path, adoption of a `.part` with or
without an index record (`adopt_recorded` and `adopt_unrecorded` in
`part_file.rs`; an unrecorded one is adopted by re-chunking it), the
64 MiB split (`DEFAULT_SPLIT_THRESHOLD` in
`crates/irsync-engine/src/data_stream.rs`; a data stream carries one run
of contiguous requested chunks, cut at 64 MiB), BBR with Cubic as a
choice, and the 64 MiB and 8 MiB windows
(`crates/irsync-engine/src/net/endpoint.rs`). `--parallel` now defaults
to 256 (`DEFAULT_PARALLEL`; config key `parallel`), and `irsync gc
--dry-run` exists as designed.

### No other client options cross the wire (was R10)

The first ruling on the subject: in the first version the daemon uses
full archive preservation and no checksum mode, and filters apply only to
the sender's own walk. The recorded cost of reversing it was "a `Hello`
extension", and the log kept two open points for it: daemon-side filters
(open point 2.1(3)) and the remaining client options (open point 2.1(4)).

R10 to R30 carry no date in the log. The commits that carried them out
are all from 2026-10-17.

The log marks R10 as superseded by R36 and R38: the preserve flags and
the filter rules cross, and R39 adds a relative `--partial-dir`. R30 had
already sent `-c` by then.

### `SessionDone.errors` carries the receiver's path errors (was R12)

Without it a push could not exit 23 on a partial failure. The list is
capped at 1000 entries. It was recorded as a wire-compatible addition.

Today: `SessionDone.errors` is field 3, a list of `PathError`. The cap is
`MAX_DONE_ERRORS` in `crates/irsync-engine/src/session/control.rs`:
the first 1000 errors, then one entry that counts the rest ("and N more
errors"), so the frame stays far below the frame limit. `SessionDone`
has since grown the deleted paths (capped too), counts for `--stats`, the
listing totals and warnings. It is the receiver's last frame on the
control stream: nothing follows it ([#226](https://github.com/irsync-dev/irsync/issues/226), [#227](https://github.com/irsync-dev/irsync/pull/227)). The limits on
`SessionDone` are in [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).

### Deletion and dry run reach a receiving daemon (was R19)

`Hello` got fields 10 to 14: `delete_mode`, `delete_excluded`,
`max_delete`, `dry_run` and `ignore_errors`. Deletion and dry run are
things a receiver does, so on a push the daemon has to know. They are
honoured only with a write grant on a writable export. Dry run gates
every change the receiver would make. Recorded as a wire-compatible
addition.

Today they are `SyncRequest` fields 11 to 15. The daemon honours the
receiver-side options only when it receives, and a push already needs
write access to a writable export.

### The receiver sends the itemize codes of a push (was R25)

`Hello.itemize` (then field 15) and `Control.Itemized` (then field 9).
On a push only the daemon's planner knows how each item's attributes
differ, so it sends the per-item `-i` codes back, and the client turns
`>` into `<`. Recorded as a wire-compatible addition.

Today: `SyncRequest.itemize` is field 16 and `Itemized` is field 12 of
`Control`. The client also asks for the codes on `-v`, since only the
daemon knows what a push would transfer and which links it makes.
`Itemized.link_target` (field 3) carries the target of a symlink the
daemon would make (in a dry run) or made, so the client can print
`link -> target` as rsync does (#706, #715). As in rsync, a link a real
run makes is itemized once it is there, not when it is planned. The flip is in
`on_itemized` in `crates/irsync-engine/src/session/sender.rs`. What the user sees is in
[ADR-0004](ADR-0004-cli-output-and-progress.md).

### `-u` and `-c` reach a receiving daemon; `--partial-dir` on a push is refused (was R30)

`Hello.update_only` (then 16) and `Hello.checksum` (then 17). Silently
ignoring `-u` on a push would overwrite newer files. `--partial-dir` on a
push was refused, because it names a path on the daemon's machine. R39
later let a relative one through.

Today: `SyncRequest.update_only` is field 17 and `checksum` field 18.

### `Hello.preserve` carries the client's preserve flags (was R36, 2026-10-29)

`Hello.preserve` (then field 22) carries `-l -p -t -g -o -D -H -S`. A
receiving daemon applies exactly what the client asked for, as the client
does on a pull. A sending daemon lists hard links only with `-H`. A
`Hello` without the field, from an older client, meant "everything", as
before.

Amended 2026-11-25: the daemon refuses a push or a pull without the
preserve flags, instead of preserving everything. Every client sends
them, and the protocol version already shuts out any other build
([#293](https://github.com/irsync-dev/irsync/issues/293), [#296](https://github.com/irsync-dev/irsync/pull/296)). Today it is `SyncRequest.preserve`, field 9, and
the refusal is in `sync_check`.

### `Hello.filters` carries the include and exclude rules (was R38, 2026-10-29)

`Hello.filters` (then field 23) carries the client's rules, compiled on
the client, with the `--exclude-from` and `--include-from` files read
there, in command-line order. A sending daemon walks with them, so a pull
honours `--exclude`. A receiving daemon protects what they exclude from
deletion, so a push with `--delete` no longer needs `--delete-excluded`.
This reversed R22 and closed open point 2.1(3).

Today: `SyncRequest.filters`, field 10, a list of `FilterRule` (include
or exclude, and the pattern as bytes). Two later changes came out of the
security review ([#126](https://github.com/irsync-dev/irsync/issues/126)):

- The receiver refuses a listed path that its own copy of the rules
  excludes, with an error for that path. Before, it used the rules only
  to protect files from deletion, so a sender that ignored them could
  place an excluded path ([#163](https://github.com/irsync-dev/irsync/pull/163)).
- The rules are limited: a pattern to 4,096 bytes, a session to 16,384
  rules and 1 MiB of patterns (`MAX_PATTERN`, `MAX_RULES`,
  `MAX_PATTERN_BYTES` in `crates/irsync-engine/src/filter.rs`). The
  client checks before it connects, the daemon before it compiles
  ([#164](https://github.com/irsync-dev/irsync/pull/164); see [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md)).

### `Hello.partial_dir` carries a relative `--partial-dir` (was R39, 2026-10-29)

`Hello.partial_dir` (then field 24). A receiving daemon keeps the `.part`
files of interrupted transfers under it, below the session root: a push
into `m/sub` with `.p` writes `sub/.p/`. It leaves the directory out of
its own listing, as the client does. The client refuses an absolute path,
or one with `..`, on a push, and the daemon refuses the same with
`BAD_PATH`: a client may not name a directory outside the destination on
the daemon's side.

With R36 and R38 this closed open point 2.1(4), "transmitting remaining
client options": the preserve flags, the filters and a relative
`--partial-dir` travel; an absolute `--partial-dir` stays on the client,
and a push with it is refused.

Today: `SyncRequest.partial_dir`, field 21. The client's check is
`check_options` in `crates/irsync-engine/src/session/engine.rs`; the
daemon's refusal with `BAD_PATH` is in the same file, where it serves a
session.

### What changed in the handshake since

- **Options added the same way**, each because the far side does the
  work: `inplace` and `append` (2026-10-22), `numeric_ids`, `recursive`
  and `dirs` (2026-10-29), `no_rename_detection` (2026-11-05), `fsync`
  (2026-11-08), `paranoid` (2026-11-11) and `bwlimit` (2026-11-19).
  `--bwlimit` limited a push but not a pull: the side that sends the data
  paces it, and on a pull the daemon never learned the limit. It is now
  honoured by a sending daemon and ignored by a receiving one
  ([#111](https://github.com/irsync-dev/irsync/issues/111), [#128](https://github.com/irsync-dev/irsync/pull/128)). The issue's open question, a config key that
  lets the daemon cap the rate by itself, was left out.
- **`Hello` carries one request (2026-11-25).** `Hello` now holds exactly
  one of `push`, `pull`, `list_exports`, `probe` or `admin`, and the
  daemon answers with one `HelloReply`. The sync options moved into
  `SyncRequest`, so a listing or a probe carries none; that is why the
  field numbers above differ from the rulings'. The reason was a bug: the
  client told replies apart by trying to decode each type in turn, and a
  refusal with code 0 read as an empty export list, so the user saw "no
  exports". `Error.Code` got an `UNSPECIFIED` zero that nothing sends,
  and `BAD_REQUEST`. Protocol version 8 ([#293](https://github.com/irsync-dev/irsync/issues/293), [#309](https://github.com/irsync-dev/irsync/pull/309)).
- **"Wire-compatible addition" no longer applies.** The first rulings
  added optional fields so that older peers kept working. Since
  2026-11-25 the rule is the one at the top of each proto file: any
  change to the messages bumps `PROTOCOL_VERSION`
  (`crates/irsync-proto/src/lib.rs`, 11 today), and a peer of another
  version is refused. Only `Hello.protocol_version` and
  `HelloReply.error` keep their field numbers in every version, so a
  client of another version can still read why it was refused. irsync had
  no users to keep compatible ([#296](https://github.com/irsync-dev/irsync/pull/296)).
  Since 2026-12-20 there is one exception: a new optional field that a peer
  which does not know it can safely ignore needs no new version
  ([ADR-0058](ADR-0058-udp-buffer-use-in-the-live-block.md)).

## Consequences

### What gets better

- A moved, renamed or copied file costs no transfer: its chunks are found
  in the receiver's index and copied locally.
- A touched file, with new times and the same content, costs one read on
  each side whose index row is stale, and no write.
- Resume is chunk by chunk, and since [#287](https://github.com/irsync-dev/irsync/pull/287) within a chunk, across
  reconnects, process deaths and fresh invocations.
- A push and a pull with the same flags do the same thing.
- A push reports the daemon's failures and exits 23.

### What gets worse, or harder

- The chunk sizes are frozen. Changing them needs a new protocol version
  and makes every index on every machine worthless.
- A changed or new file is read twice on the sender: once for its chunk
  list and once to send it. rsync reads a new file once.
- Each file costs four control messages and 1.5 round trips before its
  first data byte. Many files in flight hide this, but do not remove it.
- A push into an empty folder was measured to send 4 to 7% more than the
  data, where rsync sent 0.2% more. The cause is not known yet, and the
  two figures may not count the same things
  ([#387](https://github.com/irsync-dev/irsync/issues/387), open).
- Every new flag that changes what the far side does needs a field in
  `SyncRequest`, handling in the daemon's role options, and a protocol
  version bump.
- More of what the client sends must be checked by the daemon: a path and
  a list of patterns.

### Risks

- **A client names a place outside the destination.** Reduced by refusing
  an absolute `--partial-dir` or one with `..` on both sides, and by
  building the daemon's path from the checked relative path, never from
  the raw bytes.
- **A peer sends rules or errors without end.** Reduced by the limits on
  filter rules and by the cap on `SessionDone.errors`.
- **An option is added on the client and forgotten on the wire.** It would
  be silently ignored on a push or a pull, as `--bwlimit` was on a pull
  ([#111](https://github.com/irsync-dev/irsync/issues/111)). Watched by `crates/irsync/tests/push_options.rs` and
  `crates/irsync/tests/pull_options.rs`.

### Open points

- A dropped connection makes the next session send the last finished
  chunk of a partial file again ([#548](https://github.com/irsync-dev/irsync/issues/548), open).
- Compression of file data: irsync has none ([#567](https://github.com/irsync-dev/irsync/issues/567), open, research).
- The book should describe the transfer as state machines ([#340](https://github.com/irsync-dev/irsync/issues/340),
  open).
- rsync's full filter grammar stays out of scope.
- A daemon-side cap on the transfer rate, whatever the client asks for,
  was left open in [#128](https://github.com/irsync-dev/irsync/pull/128).

## Impact

- **Users:** `--no-rename-detection`, `--parallel` and `--partial-dir`
  from the design. On a push, `--delete` and its relatives, `-n`, `-u`,
  `-c`, `-i`, the preserve flags and the filters work as on a pull. A
  push with an absolute `--partial-dir`, or one with `..`, is refused. A
  push with `--delete` and filters no longer needs `--delete-excluded`.
- **Wire protocol:** `Hello`, `SyncRequest`, `Control`, `SessionDone`,
  `Itemized` and `PathError` in
  `crates/irsync-proto/proto/irsync/v1/common.proto` and `control.proto`;
  the data streams in `data.proto`. An older client and a newer daemon do
  not talk: the protocol version must match.
- **Stored state:** chunk lists and partial records live in the index
  ([ADR-0005](ADR-0005-session-index-and-gc.md)). They depend on the chunk sizes.
- **Security:** the daemon validates `partial_dir`, limits the filter
  rules, and honours receiver-side options only when it receives, which
  needs write access to a writable export.
- **Platforms:** none from these decisions. A reflink clone for a fresh
  `.part` is used where the filesystem allows; the call is in
  `crates/irsync-platform/src/`.
- **Dependencies:** `fastcdc` and `blake3`.
- **Performance:** the 2026-11-05 measurements above. The comparison with
  rsync, with numbers, is in `book/src/explanation/transfer-algorithm.md`.
- **Documentation:** `book/src/explanation/transfer-algorithm.md`,
  `book/src/explanation/receiving-a-changed-file.md` and
  `book/src/reference/protocol.md` (the "Handshake" section lists what a
  `SyncRequest` holds).

## Implementation

Done. The parts and where they live:

- Chunking and digests: `crates/irsync-proto/src/chunk.rs`.
- The messages: `crates/irsync-proto/proto/irsync/v1/`.
- The per-path decision: `crates/irsync-engine/src/plan.rs` and
  `crates/irsync-engine/src/session/receiver/planner.rs`.
- The receiver's write path and adoption:
  `crates/irsync-engine/src/part_file.rs`.
- Data streams: `crates/irsync-engine/src/data_stream.rs`.
- Putting the client's options into the request, and reading them on the
  daemon: `set_sync_options`, `check_options` and the role options in
  `crates/irsync-engine/src/session/engine.rs`; the request itself in
  `crates/irsync-engine/src/session/hello.rs`.
- The daemon's checks of a request: `crates/irsync-daemon/src/daemon.rs`.

### How we know it works

- `crates/irsync-proto/tests/chunk.rs` and `golden_bytes.rs` hold the
  chunking and the exact wire bytes to fixed values, so a changed field
  number fails there; `roundtrip.rs` encodes and decodes the messages.
- `crates/irsync/tests/daemon_auth.rs` checks that a request with other
  chunk sizes is refused.
- `crates/irsync/tests/push_options.rs`, `pull_options.rs` and
  `filters_e2e.rs` run the options through a daemon in both directions.
  For `--bwlimit` on a pull: 2 MiB at 1 MiB/s must take at least 1.5 s;
  before the fix it took 0.08 s ([#128](https://github.com/irsync-dev/irsync/pull/128)).
- `crates/irsync/tests/containment.rs` holds
  `excluded_paths_in_the_peers_listing_are_refused` ([#163](https://github.com/irsync-dev/irsync/pull/163)).
- `crates/irsync/tests/delta.rs`, `sub_chunk_delta.rs`, `recv.rs` and
  `resume.rs` cover the delta, the write path and adoption.
- `crates/irsync/tests/rsync_compare.rs` compares results with GNU rsync.
- The fuzz targets `frame` and `delta` in `fuzz/fuzz_targets/`
  ([ADR-0033](ADR-0033-fuzzing-and-static-analysis.md)), and the protocol captures ([ADR-0028](ADR-0028-protocol-capture-and-pbwalk.md)).

### When to revisit

- A measurement that shows other chunk sizes pay for rebuilding every
  index.
- Compression ([#567](https://github.com/irsync-dev/irsync/issues/567)) or the review of the messages ([#566](https://github.com/irsync-dev/irsync/issues/566)): both
  would change what this ADR describes.
- A user who needs rsync's merge files or per-directory filter rules.

## References

- [ADR-0001](ADR-0001-sessions-that-outlive-connections.md): the session this transfer runs in.
- [ADR-0005](ADR-0005-session-index-and-gc.md), [ADR-0008](ADR-0008-deletion-during-transfer.md), [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md), [ADR-0013](ADR-0013-bounded-queues-and-peer-limits.md), [ADR-0015](ADR-0015-source-changes-during-sync.md), [ADR-0024](ADR-0024-performance-and-durability-defaults.md): the
  neighbours named above.
- `book/src/explanation/transfer-algorithm.md`: the algorithm as it is
  today, set against rsync's.
- `book/src/reference/protocol.md`: every message and field.
- [#111](https://github.com/irsync-dev/irsync/issues/111) and [#128](https://github.com/irsync-dev/irsync/pull/128): `--bwlimit` on a pull.
- [#126](https://github.com/irsync-dev/irsync/issues/126), [#163](https://github.com/irsync-dev/irsync/pull/163) and [#164](https://github.com/irsync-dev/irsync/pull/164): the review that added the receiver's
  filter check and the limits on rules.
- [#281](https://github.com/irsync-dev/irsync/issues/281) and [#287](https://github.com/irsync-dev/irsync/pull/287): continuing a chunk after a drop.
- [#293](https://github.com/irsync-dev/irsync/issues/293), [#296](https://github.com/irsync-dev/irsync/pull/296) and [#309](https://github.com/irsync-dev/irsync/pull/309): no backward compatibility, one
  request per `Hello`.
- [#226](https://github.com/irsync-dev/irsync/issues/226) and [#227](https://github.com/irsync-dev/irsync/pull/227): nothing after `SessionDone`.
