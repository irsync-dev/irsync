# Protocol

The protobuf definitions in
[`crates/irsync-proto/proto/irsync/v1/`](../../../crates/irsync-proto/proto/irsync/v1)
([`common.proto`](../../../crates/irsync-proto/proto/irsync/v1/common.proto), [`control.proto`](../../../crates/irsync-proto/proto/irsync/v1/control.proto), [`data.proto`](../../../crates/irsync-proto/proto/irsync/v1/data.proto), [`admin.proto`](../../../crates/irsync-proto/proto/irsync/v1/admin.proto)) are
normative, and so is what each side stores, in
[`irsync/index/v1/session.proto`](../../../crates/irsync-proto/proto/irsync/index/v1/session.proto). This page summarises the constants, the streams and the messages;
where it disagrees with the `.proto` files, they win. The Rust types are
generated from them in the `irsync-proto` crate.
[Networking](../explanation/networking.md) explains the layers below these
messages, and walks through a real session message by message.

The protocol and the on-disk state (index, session records) change without
compatibility paths until the first release. A client that speaks another
version is refused with `VERSION_MISMATCH`.

Any change to the wire format bumps `PROTOCOL_VERSION`
([`src/lib.rs`](../../../crates/irsync-proto/src/lib.rs)), in the same change: a message or field
added, removed or renumbered, a field's type changed, an enum value added or
renumbered, or a field's meaning changed. Two peers of one version always
read each other's frames the same way. [`session.proto`](../../../crates/irsync-proto/proto/irsync/index/v1/session.proto) is not on the wire
(its package is `irsync.index.v1`, not `irsync.v1`); a change to it needs no
new version.

## Constants

| Item | Value |
| --- | --- |
| ALPN | `irsync/1` |
| `PROTOCOL_VERSION` | `14`, carried in `Hello.protocol_version` |
| Framing | A protobuf varint length (at most 4 bytes for `MAX_FRAME`), then that many bytes of one protobuf message: protobuf's standard length-delimited form |
| `MAX_FRAME` | 16 MiB. A longer length is refused before anything is allocated for it. |
| Content hash | BLAKE3, 32 bytes, for chunks and whole files |
| Chunking | FastCDC 2020, normalisation level 1; minimum 64 KiB, average 256 KiB, maximum 1 MiB |
| Chunk list part | At most 32,768 records in a `ChunkListStart` or `ChunkListMore` |
| Chunk list | At most 2^24 records. Every chunk but a file's last is at least 64 KiB; the receiver refuses a list with a shorter one. |
| List room | 2^24 records per connection, across all files |
| `NeedChunks` | At most 2^18 chunk indices and 16 entries of `held` per message; the sender treats more as a protocol error |
| `SyncRequest.filters` | At most 16,384 rules; a pattern at most 4,096 bytes; all patterns together at most 1 MiB. The daemon refuses a `Hello` with more. |
| Path in `PlanItem` and `CheckLink` | At most 64 KiB, and a valid relative path; anything else is a protocol error |
| Chunk basis | Blocks of 512 B to 4 KiB, at most 8,192 blocks; at most 32 MiB of bases held per session |
| `DataChunk` | A piece of one chunk, at most 64 KiB of data (before decompression, with `compression`); or the operations that rebuild one whole chunk |
| Heartbeat | At most one every 500 ms |
| Hello timeout | The daemon waits 10 s for `Hello` |

The chunking parameters travel in the handshake (`SyncRequest.chunk_min`,
`chunk_avg`, `chunk_max`); a client with others is refused with
`VERSION_MISMATCH`. A file's chunk list and whole-file hash are a pure function
of its bytes and these parameters.

## Connection

A client opens one QUIC connection to the daemon's `EndpointId`. Before it
accepts any stream, the daemon reads its grants afresh and looks up the
verified key of the client. A key that no grant names, or a configuration that
cannot be read, gets the connection closed with application code 1
(`unauthorized`) and no message. See
[Identity and trust](../explanation/identity-and-trust.md).

Close codes:

| Code | Reason | Client's response |
| --- | --- | --- |
| 0 | `done` | None. |
| 1 | `unauthorized`: the key has no grant | Final. |
| 2 | `rejected` after an `Error`, or `hello timeout` | Final. |
| 3 | `superseded`: a newer connection resumed this session | Final. |
| 4 | `idle`: the inactivity watchdog fired | Redial and resume. |

## Streams

A session uses two bidirectional streams, both opened by the client, and many
unidirectional ones.

- **The control stream** is the first bidirectional stream. It carries `Hello`
  and the `HelloReply`, then the session's control frames: the sender
  writes `SenderFrame`s and the receiver `ReceiverFrame`s, whichever of
  them is the client (see [Control messages](#control-messages)).
- **The listing stream** is the second. The client opens it right after
  `HelloAck` and starts it with a `ListingStreamHeader` naming the session.
  Each half then carries one side's listing as `ListingFrame`s: an `entry`
  (a `FileEntry`, without `dev` and `inode`, which are the lister's own) per
  path, in path order; an `error` (a `PathError`)
  wherever entries are missing (a directory that could not be read, right
  after its own entry; an entry that could not be stat'ed); one `end` (a
  `ListingEnd`, with the count of entries, an `incomplete` flag and, from
  a sender, `foreign_links`: the links of a kind irsync does not copy that
  its walk left out, such as a junction on Windows); and the
  end of the half. A side that does not list, a receiver resuming a complete plan, ends
  its half without a frame. The listing has its own stream so that a planner
  that stops taking it, while it waits for files in flight to finish, stalls
  only the listing and never the frames that finish those files.
- **Data streams** are unidirectional, from sender to receiver, one per run of
  contiguous requested chunks of one file, a run being cut at 64 MiB. Each
  starts with a `DataStreamHeader` (session id, file id, offset, length,
  index of the first chunk) and carries each chunk's bytes in `DataChunk`
  frames of at most 64 KiB, in order; a frame never runs into the next chunk.
  With `-z` (`SyncRequest.compress`) the sender compresses each frame's
  `data` on its own and sets `compression` to the algorithm, zstd; the
  64 KiB is then what it decompresses to. A piece that does not get smaller
  goes as it is, without `compression`. The receiver decompresses a piece
  into at most what is left of its chunk, and of 64 KiB, and treats a piece
  that needs more, or names an algorithm it does not know, as a protocol
  error. `ops` are never compressed.
  The offset is the first chunk's, or inside it when the receiver already
  holds that chunk's first bytes (see
  [Requests, bases and operations](#requests-bases-and-operations)). A
  sender keeps at most `--parallel` of them open, 128 by default; a daemon that
  sends always uses 128.

## Handshake

The client sends `Hello` on the control stream: `protocol_version`, its
`build` (`BuildInfo`: package version, short git commit, dirty flag), its
W3C trace context (`traceparent` and `tracestate`, empty: no trace; a
daemon that exports traces makes its `session` span a child of it), its
`platform` (`PLATFORM_FAMILY_UNIX` or `PLATFORM_FAMILY_WINDOWS`: what the
client runs on), and exactly one `request`:

| Request | Meaning |
| --- | --- |
| `push` | A `SyncRequest`: a session in which the client sends. |
| `pull` | A `SyncRequest`: a session in which the daemon sends. |
| `list_exports` | No session: the exports this key may use. |
| `probe` | No session: what `Probe.path` is on the daemon. |
| `admin` | The control stream becomes an admin session. |

The daemon answers with one `HelloReply`, which holds exactly one of
`error` (a refusal, then close code 2), `ack` (a `HelloAck`, for a push or
a pull), `exports` (an `ExportList`), `path_info` (a `PathInfo`) or
`admin_ready`. A `Hello` without a request, or without a `platform`, is
refused with `BAD_REQUEST`.

`platform` came with `PROTOCOL_VERSION` 10. Each side reads the other's to
apply the rules for a session with a Windows side, and nearly all adapting is
done by the Windows side: between two Unix sides nothing changes. A Windows side
sends no owner or group (`uid` and `gid` are 0, the names empty) and fixed
permission bits (`0644` for a file, `0755` for a directory, `0777` for a
symlink), and reports no file as sparse. To a Unix peer it sends a relative
symlink target with `/` between its components. A Unix side sends neither
owner nor group to a Windows peer. With a Windows side, both compare mtimes in steps of
100 ns. What a user sees of this is in
[Known limitations](limitations.md#between-unix-and-windows).
`Hello.protocol_version` and `HelloReply.error` keep their field numbers in
every version, so a client of another version still reads why it was
refused.

A `SyncRequest` holds:

- `session_id`: 16 bytes to resume a session, empty for a new one;
- the three chunking parameters;
- `path`, the remote `PATH` as typed, which the daemon resolves (see
  [Remote addresses](remote-addresses.md#resolution-order)); `contents_only`,
  the trailing-slash rule; and on a push of a source without a trailing slash,
  `name`, its basename;
- `single_file`: the session copies one file. `name` is then the
  source's basename on a push, and the name the file gets on the client on a
  pull; it must be one path component. The daemon treats the directory that
  holds the file as the session root, so nothing else in it is listed or
  deleted. `--delete` and its relatives are ignored. On a push the daemon
  decides the file's name on its side by rsync's rules and returns it in
  `HelloAck.single_name`, which can differ from `name` (a file named `T`);
- `preserve`, the client's preserve flags (`-l -p -t -g -o -D -H -S`), which
  the daemon honours in both directions; it refuses a push or a pull whose
  request lacks them;
- `recursive` and `dirs`: `-r` and `-d`, which both sides' listings follow;
- the include and exclude rules, compiled and in order. A sending daemon walks
  with them; a receiving daemon protects what they exclude from deletion;
- the receiver-side options, which the daemon honours only when it receives:
  the deletion mode, `--delete-excluded`, `--max-delete`, `-n`, `-u`, `-c`,
  `--inplace`, `--append` or `--append-verify`, `--partial-dir` (relative and
  inside the destination, or refused), `--no-rename-detection`
  (`no_rename_detection`), `--fsync`
  (an export's `fsync = true` flushes whatever the client sent). `-i`,
  `--ignore-errors` and `--numeric-ids` apply in both directions;
- `paranoid`: `--paranoid`. Both roles take part in the final
  re-check, which the receiver asks for with `Recheck`, so a daemon honours it
  in both directions. Only the sending side clones or hashes each file again,
  so on a push the daemon does neither;
- `bwlimit`: `--bwlimit` in bytes per second. The side that sends
  the file data paces it, so the daemon honours it only when it sends (a
  pull); on a push the client paces itself. Absent or 0 means no limit;
- `compress`: `-z`, the algorithm the side that sends the file data
  compresses it with. `Compression`'s default value is zstd, so the field
  is optional: absent means no compression. The daemon compresses when it
  sends (a pull). It refuses a request that names an algorithm it does not
  know with `BAD_REQUEST`.

A push or a pull is answered with `ack`: a `HelloAck` with the session id,
whether the session was resumed, the daemon's `BuildInfo`, the daemon's
`platform` and, on a single-file push, `single_name`. A client treats an
`ack` without a `platform` as a failed start. Each side logs the
other's build at info level once the session is up.

The `ack` also carries `socket_buffers`: the UDP receive and send buffer
sizes, in bytes, that the daemon's kernel granted a socket asking for 7 MiB
each way, probed when the daemon binds its sockets (at startup and on a
reload), and the daemon's `os` (Linux, macOS, FreeBSD or another Unix), which
says which command raises the limit there. The client warns when either size is below
7 MiB (see [Tune the kernel for long-distance links](../how-to/troubleshooting.md#tune-the-kernel-for-long-distance-links)). A daemon that did not probe
(Windows) sends none.

`list_exports` is answered with `exports`: the exports this key may use with
their paths and effective access, sorted by name. The daemon then closes the
connection.

A `probe` opens no session. The daemon resolves `Probe.path` as it would
for a pull, applies the same access checks, and answers with `path_info`,
whose `kind` is `MISSING`, `DIRECTORY` or `FILE` (anything that is not a
directory, a symlink included), then closes. A client uses it to learn
whether a pull without a trailing slash names a file.

An `admin` request turns the control stream into an admin session, defined
in [`admin.proto`](../../../crates/irsync-proto/proto/irsync/v1/admin.proto). A key without `admin` gets an `error` with
`UNAUTHORIZED` and the message `not allowed`. Otherwise the daemon answers
with `admin_ready`; the client then sends `AdminRequest` frames and the
daemon answers each with an `AdminReply`:

| Message | Direction | Meaning |
| --- | --- | --- |
| `Change` | client to daemon | One change: an export add, set, rename or remove; a grant add or remove; a client add, remove, rename or set. Held, not applied. No reply. |
| `Commit` | client to daemon | Apply the held changes, all or nothing: answered with `Ack` (one result line per change) or `Nack`. At most 100 changes; a session idle for 10 minutes is closed. |
| `StartIndex` | client to daemon | Hash an export's folder into its index, in the background. Outside the transaction: it names an export of the saved config. Needs `admin` `rw`. Answered at once with `IndexStarted`: the run, and `already_running` when the folder was being indexed already. |
| `Read` | client to daemon | `ReadView` for the exports, clients and daemon facts, `ReadConfig` for one key (empty: every key), or `ReadIndexing` for the indexing runs. Answered with `View` or `ConfigText` from the saved config, or with `Indexing` from the daemon's memory. Needs `admin` `ro` or `rw`. |
| `Nack` | daemon to client | Nothing was applied. `change` is the 1-based number of the change at fault, or 0 for the whole transaction (busy, not allowed, own `admin` right, too many changes). |

A request the daemon refuses inside the session (one it cannot read, a read
of a key that does not exist, a request too large) gets an `AdminReply`
whose `refused` holds the `Error`. So does a `StartIndex` from a client
with only `admin = "ro"` (`UNAUTHORIZED`) or for an export that does not
exist (`BAD_REQUEST`); the session then goes on.

`Indexing` lists one `IndexRun` per folder the daemon has indexed since it
started: the latest run, going or ended. Two exports that reach one folder,
one of them through a symlink, share its runs. A run carries its number
(`run`, from 1, never used twice while the daemon runs), the export's name
and folder, who started it (a client's name, or `at_start` for
`index_at_start`), when it started and ended (Unix seconds; `ended_at` is 0
while it runs), and its counts: files examined, files hashed, bytes, files
that failed. Once over, `incomplete` says the walk could not list
everything and `error` why a run failed as a whole. It never names a file
inside the export: the daemon's log does.

## Errors

An `Error` is a code and a message. It refuses a `Hello` (in
`HelloReply`), refuses an admin request (in `AdminReply`), or, as the
`error` of a `SenderFrame` or `ReceiverFrame`, ends a session that failed:
either side may send that one, with `INTERNAL`.

| Code | Sent when |
| --- | --- |
| `UNSPECIFIED` | Never sent. |
| `UNAUTHORIZED` | The key has grants, but none for an export that contains the path. The message is `no access to PATH`. |
| `READ_ONLY` | A push to an export that is `read_only` or that this key may only read. |
| `BAD_PATH` | The path has a `..` component or a NUL byte, or the session's root cannot be prepared. |
| `VERSION_MISMATCH` | Another protocol version or other chunking parameters. |
| `BAD_SESSION` | A resume of a session the daemon does not know, that is finished, or that another key started. The client starts a fresh session at once. |
| `INTERNAL` | The daemon failed, for example opening the export's index; or a session failed (in a control frame). |
| `BAD_REQUEST` | A malformed request: a `Hello` without a request or a platform, rules over the limits, an admin request that cannot be read. |

The answer for a path a key may not use is the
same whether the path lies outside every export, inside an export without a
grant, or does not exist at all, so a key cannot probe the daemon's layout.
`READ_ONLY` and a `BAD_PATH` about the root go only to a key that may use the
export.

## Control messages

| Message | Direction | Meaning |
| --- | --- | --- |
| `PlanItem` | receiver to sender | Send this file: `WHOLE` (nothing to reuse at that path), `DELTA` (the receiver holds an old version) or `APPEND` (the receiver trusts its first `append_from` bytes). |
| `ChunkListStart` | sender to receiver | The start of a file's chunk list: its total record count, the whole-file hash, the first records, and the stat the file was hashed under (`SourceStat`: size, mtime, change time, inode, mode, uid and gid, with the names of the owner and group). The receiver places the file with the size, mtime, mode, owner and group instead of the walk's. The change time and inode are for the link check (`CheckLink`). |
| `ChunkListMore` | sender to receiver | The next records of a file's chunk list. |
| `WithdrawChunkList` | sender to receiver | Drop the file's chunk list and free its room: a new list follows. |
| `ListRoom` | receiver to sender | Room for this many more chunk records, freed by lists the receiver dropped. |
| `ChunkBasis` | receiver to sender | Block signatures over a region of the receiver's old file, for one chunk. |
| `NeedChunks` | receiver to sender | The chunks of chunk list number `list` to send; empty means none. A request about a list older than the sender's latest is dropped. |
| `MayPlace` | receiver to sender | The file is verified against chunk list number `gen`; may it be placed? |
| `PlaceVerdict` | sender to receiver | The answer: `changed` if the source differs from the stat it was hashed under. The receiver places the file only when it is unchanged; otherwise it drops it and waits for the new chunk list, or for a `SourceError`. A `MayPlace` about a list older than the sender's latest is always answered `changed`. |
| `FileAck` | receiver to sender | How the file ended: `DONE`, `HASH_MISMATCH` or `WRITE_ERROR` (`UNSPECIFIED` is never sent; the sender takes it as a protocol error). `DONE` carries the bytes the receiver did not take from the sender. |
| `SourceError` | sender to receiver | The sender cannot read the file, and says why. The receiver drops it without a reply. |
| `Itemized` | receiver to sender | One rsync `-i` line, for a client that pushes with `-i` or `-v`; for a symlink, with its target. |
| `Heartbeat` | either | This side is busy; see below. |
| `ResumeTotals` | receiver to sender | A resumed session's totals from earlier connections, once, before the first request; see below. |
| `Recheck` | receiver to sender | With `--paranoid` (not on a dry run), once, in place of the first `SessionDone`: every path is planned and no file is in flight. The sender stats every file it listed again. |
| `RecheckChanged` | sender to receiver | After `Recheck`: a listed file that changed since it was listed or last hashed: its entry as it is now, path included. The receiver plans it again, under a new file id. |
| `RecheckDone` | sender to receiver | The re-check is over: the listed files that vanished, and those it could not stat. The receiver sends `SessionDone` once the re-planned files are done. |
| `CheckLink` | receiver to sender | With `-H` (not on a dry run), once every path is planned, no file is in flight and the re-check (if any) is over: one per hard link about to be made to a file sent in this session, on this connection or an earlier one. It carries the name and the stat its target was hashed under. |
| `CheckLinksEnd` | receiver to sender | The last `CheckLink` has been sent. With `-H` it is always sent, even with no links to check, before `SessionDone`. |
| `LinkChanged` | sender to receiver | A name that is no longer exactly the file its target was hashed as: its stat differs (inode, size, times, mode, owner or group), or it is gone or no longer a regular file the walk would list. The receiver does not link it. If it is still a regular file, `entry` holds it as it is now, and the receiver plans it as a file of its own, as for `RecheckChanged`. Otherwise `failed` holds the name, which fails. |
| `LinksChecked` | sender to receiver | The link check is over. The receiver makes the other links, then sends `SessionDone`. |
| `SessionDone` | receiver to sender | The session's totals (`files_placed`, `placed_size`, `bytes_received`, `created`), errors and deletions (`deleted_paths`, `would_delete_paths`, capped, with counts of the rest), and what the sender's listing held (`listed`, with the `foreign_links` it left out): a sender that resumed from the receiver's stored plan listed nothing itself and reports these counts. `warnings` holds what the receiver warned about without failing the session (special files it cannot make), once each, for the sender's user to see. |
| `Error` | either | The session failed on this side, with `INTERNAL` and why; it ends the session. |

Every message on the control stream is one frame with exactly one of these
set: a `SenderFrame` for those the sender sends, a `ReceiverFrame` for those
the receiver sends (both carry `Heartbeat` and `Error`). Each side reads only
the other role's kind, and the two kinds' field numbers do not overlap, so a
frame of the wrong kind holds no message and is a protocol error. A file costs a `PlanItem`, a `ChunkListStart` (and
`ChunkListMore`s for a long list), a `NeedChunks`, a `MayPlace`, a
`PlaceVerdict` and a `FileAck`; the room its list took comes back in a
`ListRoom`, which may cover several files.

### Chunk lists

A chunk list travels as one `ChunkListStart` and then `ChunkListMore`
frames, in order, each with at most 32,768 records; an empty file's list is
one `ChunkListStart` without records. The start carries the file id, the
total record count, the whole-file hash and the stat the file was hashed
under; each `ChunkListMore` carries the file id and the index of its first
record. A `ChunkRecord` is a length and a hash: its offset is the sum of the
lengths before it, from 0, or from `append_from` for an `APPEND` tail. The
list is complete once `total` records have come. The receiver
reassembles them and fails the file when a sequence skips or announces more
records than 2^24 or than the size allows at the minimum chunk length. The
stat (`SourceStat`) is the size, mtime, change time, inode, mode, uid and
gid, and the start also holds the names of the uid and gid on the sender.
These replace the walk's for the file, and the names are mapped to the
receiver's ids as for a listing entry (not with `--numeric-ids`). An
`APPEND` tail's list carries the whole file's stat.

Lists travel in room the receiver grants. Each connection starts with room for
2^24 records on both sides; a list's start takes its whole `total` of it,
and a sender sends a list only once it fits. The receiver gives room back with
`ListRoom` when it drops a list: the file was placed, failed or replaced. A
start that does not fit, or a grant above the starting room, is a
protocol error. A start for a file that already has a list replaces that
list; a sender that lists a file again first sends a `WithdrawChunkList`,
so the old list is dropped without waiting for room.

For an `APPEND`, the list covers only the tail from `append_from` and carries
no whole-file hash; the receiver folds the hash from the bytes it places. Every
other list carries one.

### Requests, bases and operations

`NeedChunks` names chunk indices of one chunk list, `list`, numbered as
`MayPlace.gen` is; a request for more than 2^18 comes as several, which the
sender treats as one. The sender answers only a request about the latest
list it sent, and only while no retry is under way. It drops any other,
with the bases sent before it, because its indices name another list's
chunks: a re-request for an old list's missing chunks can cross the
sender's new list on the wire. The receiver asks again once it has the
new list. A request about a list the sender never sent is a protocol
error. Before the `NeedChunks` that names a
chunk of a `DELTA` file, the receiver may send a `ChunkBasis` for it: a region
of its old file named by its offset there, cut into blocks of 512 B to 4 KiB,
and per block a 32-bit rolling sum and the first 8 bytes of the block's BLAKE3
hash. The control stream is ordered, so a basis precedes the request that uses
it. The sender keeps a basis for that one request and drops it; a chunk asked
for again comes raw. A malformed basis is ignored. A sender that holds more
than 32 MiB of bases fails the session.

`NeedChunks.held` names chunks of the request whose first bytes the
receiver already holds, with how many: the pieces an earlier connection
delivered before it dropped, at most 16 chunks per file. The sender starts
such a chunk's data there, raw, in a stream of its own whose offset is
inside the chunk. The receiver writes each piece into the `.part` as it
arrives and verifies the chunk against its hash once it is whole; a chunk
that fails is asked for again from its start. The receiver sends no basis for
a chunk it holds bytes of. In place (`--inplace`) it holds none: only
verified chunks reach the file there.

A chunk with a basis may arrive as `DataChunk.ops` instead of `data`: a list
of literals and copies (`offset`, `len` in the receiver's old file) that add up
to the chunk. The sender uses operations only when they are at least a quarter
smaller than the chunk. A copy must be a run of whole blocks of the basis the
receiver sent for that chunk: it starts on a block of the region and its length
is a multiple of the block length. The receiver refuses any other copy, and any
operations for a chunk it sent no basis for, and asks for the chunk again
without a basis. This keeps a sender from finding out what the old file holds
by asking for single bytes of it. The receiver rebuilds the chunk and verifies
it against the chunk's hash like any other. How the receiver chooses and uses bases is in
[Receiving a changed file](../explanation/receiving-a-changed-file.md#bases-and-operations).

### Heartbeats

A `Heartbeat` means "I am busy". A side sends one every 500 ms in which it made
progress: hashing, writing, finalizing, deleting, or traffic. It carries what
the other side cannot otherwise see: the directory this side's walk is in,
the bytes its planner found up to date, its deletion count (`deleted_count`),
and on the receiver the file data it took in on this connection. An idle side sends none,
so a stuck side still times out. The receiver sends none after `SessionDone`,
which is the last message on its control stream.

A receiver that resumes its stored plan sends one `ResumeTotals` before its
first request, with `listed`, the totals of the sender's listing on the
first connection, and `listed_settled`, how many of those bytes need nothing
more: files found up to date or already placed. Nothing is listed again, and
the sender shows its progress from these. A receiver that resumes a session
but lists and plans again (its stored plan was not complete) sends instead
one `ResumeTotals` with `placed_before`, the bytes of the files earlier
connections placed. Its heartbeats' `skipped_bytes` leave those files out,
so the sender counts them from this number, also when it is a new process
that never saw them acknowledged. See
[Sessions and resume](../explanation/sessions-and-resume.md#timeouts).

## Persisted state

[`session.proto`](../../../crates/irsync-proto/proto/irsync/index/v1/session.proto) (package `irsync.index.v1`) describes what each side stores in its index for a session
that may resume: the plan (`SessionPlan`, with `PlanEntry` per file) and the
progress (`SessionProgress`). These messages never go on the wire. Partial
files are stored as `PartialRanges` (of `Range`s): the verified bytes, and the
first bytes of chunks that did not finish (`held`); a `RangeSet` is the
verified bytes alone. See
[Sessions and resume](../explanation/sessions-and-resume.md).

## Cross-implementation check

[`chunk_1mib.json`](../../../crates/irsync-proto/tests/golden/chunk_1mib.json) is a golden vector: the
whole-file hash and the exact chunk boundaries (offset, length, BLAKE3 hash)
of 1 MiB from the xorshift64 generator seeded with `0x9E3779B97F4A7C15` (see
[`chunk.rs`](../../../crates/irsync-proto/tests/chunk.rs)). An independent implementation must
reproduce it exactly to interoperate, because chunk boundaries decide which
chunks a client and a daemon consider equal.
[`golden_bytes.rs`](../../../crates/irsync-proto/tests/golden_bytes.rs) pins `PROTOCOL_VERSION` and the
exact wire bytes of several messages, so a change of field number or wire
type shows, and with it a version that was not bumped.
