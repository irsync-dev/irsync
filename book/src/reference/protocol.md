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

The protocol and the on-disk state (index, session records) may still change
in any version. From v0.1.0 on, the protocol stays backward compatible, and a
new version migrates the state an older one left on disk. Versions before
v0.1.0 have neither compatibility paths nor migrations: a client that speaks
another version is refused with `VERSION_MISMATCH`.

Any change to the wire format bumps `PROTOCOL_VERSION`
([`src/lib.rs`](../../../crates/irsync-proto/src/lib.rs)), in the same change: a message or field
added, removed or renumbered, a field's type changed, an enum value added or
renumbered, or a field's meaning changed. The one exception is a new
optional field that a peer which does not know it can safely ignore, such as
`Heartbeat.udp`: it needs no new version, because protobuf skips unknown
fields. Apart from such fields, two peers of one version always read each
other's frames the same way. [`session.proto`](../../../crates/irsync-proto/proto/irsync/index/v1/session.proto) is not on the wire
(its package is `irsync.index.v1`, not `irsync.v1`); a change to it needs no
new version.

## Constants

| Item | Value |
| --- | --- |
| ALPN | `irsync/1` |
| `PROTOCOL_VERSION` | `16`, carried in `Hello.protocol_version` |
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
| Hello timeout | The daemon waits for `Hello` 5 s longer than a client may wait for a direct path: 15 s, or the daemon's own `direct_timeout` if longer, so 20 s by default |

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
| 0 | `path moved to a public relay`: with `relay = "connect"`, the path moved onto n0's relay mid-session (either side closes) | Redial and resume. |
| 0 | `no listing stream`: no listing stream within 10 s after `HelloAck` | Redial and resume. |
| 0 | `stream failed`: a stream of the session failed while the connection was up (either side closes) | Redial and resume. |
| 1 | `unauthorized`: the key has no grant | Final. |
| 2 | `rejected` after an `Error`, or for a bad listing stream; `hello timeout`: no `Hello` in time (20 s by default); the daemon requires post-quantum key exchange; the daemon allows syncs only over a direct path and none was found | Final, except the last after a `HelloAck` earlier in the run: then redial and resume. |
| 3 | `superseded`: a newer connection resumed this session | Final. |
| 4 | `idle`: the inactivity watchdog fired, the daemon's `idle_timeout` or the client's own `--idle-timeout` | Redial and resume. |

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
  sender keeps at most `--parallel` of them sending at once, 256 by default
  (a daemon that sends always uses 256). A stream stops counting once its data
  is sent, before the peer acknowledges it. Each side lets its peer have
  1,024 data streams open at once.

  **The mark.** After a stream's last chunk, the sender stats the source file
  again. If the stat is still the one the file was hashed under, it ends the
  stream with one more `DataChunk` that holds only `unchanged_list`: the
  number of the chunk list it sent the chunks for. If the stat changed, it
  resets the stream instead, as for a chunk that no longer matches, and the
  file is retried. This is the check `MayPlace` asks for, made once the
  range has been read. A receiver that has every chunk of a file, all of it
  from streams that ended with the mark for its current list, and has not
  asked for any chunk again, places the file without `MayPlace`. Otherwise
  it asks, as before. With `--paranoid` the sender never marks a stream,
  since its checks before placing hash the source again. A frame after the
  mark is a protocol error.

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
  the deletion mode, `--delete-excluded`, `--delete-system-files`
  (`delete_system_files`), `--max-delete`, `-n`, `-u`,
  `--modify-window` (`modify_window`), `-c`,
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
7 MiB and that machine has dropped packets for a full buffer, which `Heartbeat.udp` tells (see [Tune the kernel for long-distance links](../how-to/troubleshooting.md#tune-the-kernel-for-long-distance-links)). A daemon that did not probe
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
| `MayPlace` | receiver to sender | The file is verified against chunk list number `gen`; may it be placed? Not sent when every data stream of the file ended with the mark (see [Streams](#streams)). |
| `PlaceVerdict` | sender to receiver | The answer: `changed` if the source differs from the stat it was hashed under. The receiver places the file only when it is unchanged; otherwise it drops it and waits for the new chunk list, or for a `SourceError`. A `MayPlace` about a list older than the sender's latest is always answered `changed`. |
| `FileAck` | receiver to sender | How the file ended: `DONE` or `WRITE_ERROR`. `HASH_MISMATCH` does not end it: the whole-file hash did not match, the receiver keeps the `.part` for a new chunk list, and the sender offers the file again once, then gives up with `SourceError`; the receiver gives up at the second mismatch (`UNSPECIFIED` is never sent; the sender takes it as a protocol error). `DONE` carries the bytes the receiver did not take from the sender, and `in_place` when the receiver found the file identical and left it where it was. |
| `SourceError` | sender to receiver | The sender cannot read the file, and says why. The receiver gives the file up without a `FileAck`: it returns the list's room in `ListRoom` and keeps what it wrote in the `.part` for a later run. Once the sender has answered `PlaceVerdict` unchanged, it may no longer give the file up: a `SourceError` then is a protocol error. The same holds once the receiver places a file on its streams' marks. |
| `Itemized` | receiver to sender | One rsync `-i` line, for a client that pushes with `-i` or `-v`; for a symlink, with its target. |
| `Heartbeat` | either | This side is busy; see below. |
| `ResumeTotals` | receiver to sender | A resumed session's totals from earlier connections, once, before the first request; see below. |
| `Recheck` | receiver to sender | With `--paranoid` (not on a dry run), once, in place of the first `SessionDone`: every path is planned and no file is in flight. The sender stats every file it listed again; one that resumed from the receiver's stored plan, and so listed nothing, stats the files it sent on this connection. |
| `RecheckChanged` | sender to receiver | After `Recheck`: a listed file that changed since it was listed or last hashed: its entry as it is now, path included. The receiver plans it again, under a new file id. |
| `RecheckDone` | sender to receiver | The re-check is over: the listed files that vanished, and those it could not stat. Once the re-planned files are done, the receiver goes on: to the link check with `-H`, else to `SessionDone`. |
| `CheckLink` | receiver to sender | With `-H` (not on a dry run), once every path is planned, no file is in flight and the re-check (if any) is over: one per hard link about to be made to a file sent in this session, on this connection or an earlier one. It carries the name and the stat its target was hashed under. |
| `CheckLinksEnd` | receiver to sender | The last `CheckLink` has been sent. With `-H` it is always sent, even with no links to check, before `SessionDone`. |
| `LinkChanged` | sender to receiver | A name that is no longer exactly the file its target was hashed as: its stat differs (inode, size, times, mode, owner or group), or it is gone or no longer a regular file the walk would list. The receiver does not link it. If it is still a regular file, `entry` holds it as it is now, and the receiver plans it as a file of its own, as for `RecheckChanged`. Otherwise `failed` holds the name, which fails. |
| `LinksChecked` | sender to receiver | The link check is over. The receiver makes the other links, then sends `SessionDone`. |
| `SessionDone` | receiver to sender | The session's totals (`files_placed`, `placed_size`, `bytes_received`, `created`), errors and deletions (`deleted_paths`, `would_delete_paths`, capped, with counts of the rest), and what the sender's listing held (`listed`, with the `foreign_links` it left out): a sender that resumed from the receiver's stored plan listed nothing itself and reports these counts. `warnings` holds what the receiver warned about without failing the session (special files it cannot make), once each, for the sender's user to see. |
| `Error` | either | The session failed on this side, with `INTERNAL` and why; it ends the session. Never sent in answer to the other side's `Error`. |

Every message on the control stream is one frame with exactly one of these
set: a `SenderFrame` for those the sender sends, a `ReceiverFrame` for those
the receiver sends (both carry `Heartbeat` and `Error`). Each side reads only
the other role's kind, and the two kinds' field numbers do not overlap, so a
frame of the wrong kind holds no message and is a protocol error. A file costs a `PlanItem`, a `ChunkListStart` (and
`ChunkListMore`s for a long list), a `NeedChunks` and a `FileAck`, and a
`MayPlace` and a `PlaceVerdict` unless its data streams all ended with the
mark; the room its list took comes back in a `ListRoom`, which may cover
several files.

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
the bytes its planner found up to date, its deletion count for the session
(`deleted_count`) and for this connection alone (`deleted_here`),
and on the receiver the file data it took in on this connection and the
session's counts for the metrics (`counts`): the entries listed, the files
found up to date, the entries created and the files transferred so far,
over every connection. A daemon on
Linux or macOS adds how full its UDP receive buffer is (`udp`), for the
client's display only. An idle side sends none,
so a stuck side still times out. The receiver sends none after `SessionDone`,
which is the last message on its control stream.

A receiver that resumes its stored plan sends one `ResumeTotals` before its
first request, with `listed`, the totals of the sender's listing on the
first connection, and `listed_settled`, how many of those bytes need nothing
more: files found up to date or already placed. Nothing is listed again, and
the sender shows its progress from these. A receiver that resumes a session
but lists and plans again (its stored plan was not complete, or the run deletes with `--delete*` or is a dry run) sends instead
one `ResumeTotals` with `placed_before`, the bytes of the files earlier
connections placed. Its heartbeats' `skipped_bytes` leave those files out,
so the sender counts them from this number, also when it is a new process
that never saw them acknowledged. See
[Sessions and resume](../explanation/sessions-and-resume.md#timeouts).

## States

Each side of a transfer runs a few small state machines: one for the
connection, one for the session, and one for each file in flight. The tables
below list them one transition per row: the state a thing is in, what
arrives or finishes, what this side does, and where that leaves it. A
message is written `LikeThis`; work that finishes on this side is said in
plain words.

### The client's connection

The client runs one session across as many connections as it takes. This
machine lives on the client: it dials, says `Hello`, runs the session while
the connection holds, and when the connection drops it dials again and
resumes, until the session ends or the client gives up.

States:

- **Starting**: the client looks for a session an earlier run of the same
  command left.
- **Dialling** (`ConnState::Connecting`, or `ConnState::Reconnecting { attempt }`
  on a later try): the QUIC connection to the daemon is being set up.
- **Waiting for a direct path**: connected, but the path is n0's relay, which
  carries no sync by default (`relay = "connect"`). Nothing is sent yet.
- **Saying hello**: `Hello` is sent; the client waits for the `HelloReply`.
- **Connected** (`ConnState::Direct` or `ConnState::Relay`, by the path in
  use): the daemon sent `HelloAck`; the session runs.
- **Waiting to redial**: the connection failed under the session; the client
  waits out its backoff.
- **Done**: the session ended. The exit code is 0, 23, 24 or 25, by what
  happened to its files.
- **Failed**: the session ended without finishing. The exit code is 1 when
  every source of the command failed, 23 when others got through. A session
  the daemon acknowledged stays stored, so the next run of the same command
  resumes it.

The drawing shows the usual moves; the table below has every one.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: right
start: Starting
dial: Dialling
direct: "Waiting for a\ndirect path"
hello: Saying hello
conn: Connected
wait: Waiting to redial
done: Done {class: aqua-soft}
failed: Failed {class: danger-soft}
start -> dial
dial -> hello: connected
dial -> direct: "connected,\nrelay = connect"
direct -> hello: direct path
dial -> wait: dial fails
hello -> conn: HelloAck
hello -> dial: BAD_SESSION
hello -> wait: "no reply"
conn -> done: SessionDone
conn -> wait: "connection lost,\nidle"
wait -> dial: backoff over
direct -> failed: no direct path
hello -> failed: "refused"
conn -> failed: "Error, close\ncode 1 to 3"
wait -> failed: "--reconnect or\n--dial-retries\nused up"
```

| In state | When | It does | Next state |
| --- | --- | --- | --- |
| Starting | a stored session matches the command, and no `--no-resume` | prints `resuming session <id> from <time>` | Dialling, to resume it |
| Starting | no stored session, or `--no-resume` | nothing | Dialling, for a new session |
| Dialling | the connection is up, and the relay setting needs no wait | nothing | Saying hello |
| Dialling | the connection is up, with `relay = "connect"` or a relay of your own | nothing | Waiting for a direct path |
| Dialling | `pq_key_exchange = "require"`, and the handshake had no post-quantum key exchange | closes with code 2; says to upgrade the daemon | Failed |
| Dialling | the dial fails, a server `irsync pair` saved does not answer in 15 s, or a daemon looked for only on a relay of your own does not answer in 10 s | nothing | Waiting to redial |
| Waiting for a direct path | the path moves off n0's relay | sends `Hello` | Saying hello |
| Waiting for a direct path | no direct path in `direct_timeout`, and no `HelloAck` yet in this run | says no direct path was found | Failed |
| Waiting for a direct path | no direct path in `direct_timeout`, after a `HelloAck` earlier in this run | nothing | Waiting to redial |
| Waiting for a direct path | close code 2 `hello timeout`: the daemon stopped waiting for `Hello`, which happens only when `direct_timeout` is set longer than the daemon allows for | prints the reason | Failed |
| Saying hello | `HelloReply` with `ack`, holding a session id and a platform | opens the listing stream; keeps the session id for a resume | Connected |
| Saying hello | `HelloReply` with `error` `BAD_SESSION`, for a session it resumed | warns; forgets the session id; no wait | Dialling, for a new session |
| Saying hello | `HelloReply` with any other `error` | prints the daemon's message (for `UNAUTHORIZED`, how to grant access) | Failed |
| Saying hello | a reply it cannot read, of the wrong kind, or an `ack` without a session id or platform | error | Failed |
| Saying hello | close code 2 with the "direct path" reason, after a `HelloAck` earlier in this run | nothing | Waiting to redial |
| Saying hello | any other close code 1, 2 or 3 | prints the reason (code 1: how to grant access) | Failed |
| Saying hello | no reply in time (`--idle-timeout`, but at least `direct_timeout` and 5 s), or the stream fails | nothing | Waiting to redial |
| Connected | the path changes between direct and relay | reports `Direct` or `Relay` | Connected |
| Connected | the session ends (`SessionDone` sent or received) | lets its last frames leave; closes with code 0 `done` | Done |
| Connected | a stream fails, the daemon ends its control stream early, QUIC's 60 s idle timeout passes, or the daemon closes with code 4 `idle` or code 0 | closes with code 0 `stream failed`, unless the connection is gone | Waiting to redial |
| Connected | no activity for `--idle-timeout` | closes with code 4 `idle` | Waiting to redial |
| Connected | the path moves onto n0's relay (`relay = "connect"`) | closes with code 0 | Waiting to redial |
| Connected | close code 1, 2 or 3 (3: a newer run of the same command took the session) | prints the reason | Failed |
| Connected | `Error` from the daemon | prints its message | Failed |
| Connected | a protocol error, or a failure on this side | sends `Error` (`INTERNAL`) | Failed |
| Waiting to redial | the outage has lasted `--reconnect` (24 h by default; 0: gives up at the first loss) | error; if the daemon never answered, a hint about its id | Failed |
| Waiting to redial | the daemon never answered in this run, and the `--dial-retries` retries are used up | `gave up after N attempts`, with a hint about the id or the daemon | Failed |
| Waiting to redial | otherwise | waits 1 s, doubling up to 60 s, plus up to a quarter of jitter, never past the end of the outage | Dialling |

The outage starts at the first lost connection since the session last moved
data or placed a file. A connection that only got a `HelloAck` does not end
it.

In the code, `ClientConn::step` (in `session/reconnect/machine.rs`)
decides the rows that follow a dial or a failed attempt. Its tests go
through them one by one, and a property test runs random sequences of
events through it and through a model of this table (ADR-0062).

### A connection on the daemon

The daemon runs this machine once for each incoming connection. A push or a
pull ends in a running session; a listing, a probe or a refusal ends after
one answer.

States:

- **Handshaking**: the QUIC handshake is under way; the key is not proved yet.
- **Authorizing**: the client's key is proved; the daemon reads its grants.
- **Waiting for Hello**: the daemon waits for the control stream and `Hello`.
- **Checking the request**: the daemon checks the version and the request.
- **Waiting for a direct path**: a sync is allowed, but its path is n0's relay.
- **Finding the session**: the daemon starts a new session, or looks up the
  one the client resumes.
- **Taking over**: another connection still hosts the session; the daemon
  waits for it to stop.
- **Waiting for the listing stream**: `HelloAck` is sent.
- **Running**: the session runs on this connection.
- **Ending**: the session finished; the daemon waits for the client to close.
- **Closed**: the connection ended, and there is nothing of it to resume: a
  refusal, an answer, or a finished session, whose record is deleted.
- **Left for a resume**: the session stopped without finishing. Its record
  stays, and the client may resume it on another connection.

The drawing shows the usual moves; the table below has every one.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: down
hs: Handshaking
auth: Authorizing
wh: Waiting for Hello
chk: Checking the request
wd: "Waiting for a\ndirect path"
find: Finding the session
take: Taking over
wl: "Waiting for the\nlisting stream"
run: Running
ending: Ending
closed: Closed
resumable: "Left for a resume" {class: warn-soft}
hs -> auth: key proved
auth -> wh: has grants
wh -> chk: Hello
chk -> wd: "sync, relay\nguarded"
chk -> find: sync
wd -> find: direct path
find -> take: known session
find -> wl: "new session:\nHelloAck"
take -> wl: "older host\nstopped: HelloAck"
wl -> run: listing stream
run -> ending: SessionDone
ending -> closed: client closes
wl -> resumable: "no listing\nstream"
run -> resumable: "lost, idle,\nsuperseded, failed"
hs -> closed: fails
auth -> closed: "no grant"
wh -> closed: "no Hello\nin time"
chk -> closed: "refused, or\nanswered"
wd -> closed: no direct path
find -> closed: BAD_SESSION
take -> closed: "BAD_SESSION,\nor 30 s"
```

| In state | When | It does | Next state |
| --- | --- | --- | --- |
| Handshaking | the handshake fails | logs it at debug level | Closed |
| Handshaking | the connection came to an endpoint that a reload replaced | refuses it | Closed |
| Handshaking | the handshake succeeds | nothing | Authorizing |
| Authorizing | the configuration cannot be read, or no grant names the key | closes with code 1 `unauthorized` | Closed |
| Authorizing | `pq_key_exchange = "require"`, and the handshake had no post-quantum key exchange | closes with code 2 | Closed |
| Authorizing | the key has grants | nothing | Waiting for Hello |
| Waiting for Hello | no `Hello` in time: 5 s more than a client's wait for a direct path, 20 s by default | closes with code 2 `hello timeout` | Closed |
| Waiting for Hello | the client ends the stream or the connection first | nothing | Closed |
| Waiting for Hello | `Hello` | nothing | Checking the request |
| Checking the request | a `Hello` of another protocol version, or without a platform or a request | `HelloReply` `error` (`VERSION_MISMATCH` or `BAD_REQUEST`); closes with code 2 once the client has closed, or after 30 s | Closed |
| Checking the request | `list_exports` | `HelloReply` `exports`; closes with code 0 once the client has closed | Closed |
| Checking the request | `probe` | `path_info`, or an `error` as for a pull | Closed |
| Checking the request | `admin` | hands the stream to the admin session | (the admin session) |
| Checking the request | a `push` or `pull` it refuses: other chunking parameters, no preserve flags, an unknown compression, a path the key may not use, a read-only export, a bad path or name, a bad `--partial-dir`, too many rules, a root it cannot prepare, an index it cannot open | `HelloReply` `error` with its code; closes with code 2 | Closed |
| Checking the request | an accepted `push` or `pull`, and the daemon's relay setting keeps syncs off n0's relays | nothing | Waiting for a direct path |
| Checking the request | an accepted `push` or `pull`, otherwise | nothing | Finding the session |
| Waiting for a direct path | the path moves off n0's relay | nothing | Finding the session |
| Waiting for a direct path | no direct path in its `direct_timeout` | closes with code 2 and the "direct path" reason | Closed |
| Finding the session | no `session_id` | makes a new id and stores an empty record for it; sends `HelloAck` | Waiting for the listing stream |
| Finding the session | a `session_id` it does not know, that another key started, or for another export, path or direction | `error` `BAD_SESSION` (`unknown session`); closes with code 2 | Closed |
| Finding the session | a known `session_id` | closes the connection that hosts it, if any, with code 3 `superseded` | Taking over |
| Taking over | the older host has stopped and saved, and the record is still there | `HelloAck` with `resumed` | Waiting for the listing stream |
| Taking over | the record is gone: the session finished meanwhile | `error` `BAD_SESSION` (`session finished`); closes with code 2 | Closed |
| Taking over | the older host has not stopped after 30 s | no reply; drops the connection | Closed |
| Waiting for the listing stream | the listing stream, naming this session | logs `session started` | Running |
| Waiting for the listing stream | no listing stream within 10 s | closes with code 0 `no listing stream`, which the client redials | Left for a resume |
| Waiting for the listing stream | a listing stream naming another session, or one that fails | closes with code 2 `rejected` | Left for a resume |
| Running | the session ends (`SessionDone`) | saves the session's record | Ending |
| Running | no activity for `idle_timeout` (30 minutes by default; 0: never) | closes with code 4 `idle` | Left for a resume |
| Running | a newer connection resumes this session | (closed with code 3 by the newer one); saves progress | Left for a resume |
| Running | the path moves onto n0's relay (relay setting on) | closes with code 0 | Left for a resume |
| Running | the connection is lost, or a stream from the client fails | saves progress; closes with code 0 `stream failed`, not an `Error`, so the client redials and resumes | Left for a resume |
| Running | `Error` from the client | saves progress | Left for a resume |
| Running | a protocol error, or a failure on this side | sends `Error` (`INTERNAL`); saves progress | Left for a resume |
| Ending | the client ended its control stream, or closed the connection with code 0 `done`: either way it read `SessionDone` | deletes the session's record | Closed |
| Ending | the connection is lost, or closed another way, without either | keeps the record: a client that lost the connection before it read `SessionDone` resumes the finished session | Closed |
| Ending | nothing moves for 30 s, or the end takes longer than `idle_timeout` | stops waiting; keeps the record | Closed |

Whenever a push or a pull ends, finished or not, the daemon drops the
oldest stored sessions of that key that no connection hosts, until
`max_dormant_sessions_per_key` remain.

---

### The session on the receiver

The session machine runs once per connection, from the end of the
handshake to `SessionDone`. It lives on the receiver, which drives the
session: it plans, asks for files, and decides when the session is over.
Each file it asks for has a machine of its own; this one only counts
whether any file is still in flight or waiting to be asked for.

- **Starting**: the handshake is over; the receiver decides whether to
  list or to resume its stored plan.
- **Planning**: both walks run and the planner merges the two listings.
  Files that need data are asked for as the planner meets them.
- **Transferring**: every path is planned (the stored plan is marked
  complete), and files are still in flight or waiting.
- **Re-checking**: `--paranoid` only. `Recheck` is sent; the sender's
  answers are to come.
- **Re-checked**: `RecheckDone` is in; the files the re-check sent again
  finish.
- **Checking links**: `-H` only. The `CheckLink`s are on their way; the
  sender's answers are to come.
- **Links checked**: `LinksChecked` is in; names sent as files of their own
  finish.
- **Finishing**: nothing is in flight. The receiver makes the hard links,
  runs the last deletion pass and sets the directories' metadata.
- **Done**: `SessionDone` is sent and the stored session deleted.
- **Failed**: the session ended early on this connection. The stored
  session stays, for the next connection.

Without `--paranoid` the session skips Re-checking and Re-checked; without
`-H` (or on a dry run) it skips Checking links and Links checked.

The drawing shows the usual moves; the table below has every one. "Idle" means nothing is in flight or waiting.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: down
start: Starting
plan: Planning
xfer: Transferring
rc: "Re-checking"
rcd: "Re-checked"
cl: Checking links
cld: Links checked
fin: Finishing
done: Done {class: aqua-soft}
any: "any state\nbut Done" {style.stroke-dash: 3}
failed: Failed {class: danger-soft}
start -> xfer: "resumed,\nplan complete"
start -> plan: otherwise
plan -> xfer: "every path\nplanned"
xfer -> rc: "idle, --paranoid:\nRecheck"
xfer -> cl: "idle, -H:\nCheckLink"
xfer -> fin: idle
rc -> rcd: RecheckDone
rcd -> cl: "idle, -H:\nCheckLink"
rcd -> fin: idle
cl -> cld: LinksChecked
cld -> fin: idle
fin -> done: SessionDone
any -> failed: "protocol error,\nError, lost"
```

| In state | When | It does | Next state |
| --- | --- | --- | --- |
| Starting | Resumed, the stored plan is complete, no `--delete*`, not a dry run | Ends its listing half empty and ignores the sender's. Makes the planned directories again where missing. Sends `ResumeTotals` (`listed`, `listed_settled`), then a `PlanItem` for each file not done, within the in-flight limit. | Transferring |
| Starting | Any other start: a new session, an incomplete stored plan, `--delete*` or a dry run | On a resume, sends `ResumeTotals` (`placed_before`). Starts its walk and the planner. Files placed earlier are skipped. | Planning |
| Starting | Dry run, and the destination root does not exist | Sends an empty listing: `ListingEnd` with a count of 0. | Planning |
| Planning | The planner meets a file that needs data | Stores it in the plan. Sends `PlanItem`. | Planning |
| Planning | `--delete-during`: the planner moves on to another directory | Deletes what the merge has left behind. Refused (an error) once either listing has a gap, unless `--ignore-errors`. | Planning |
| Planning | `--delete-before`: both listings are merged | Waits for the sender's `ListingEnd`, then deletes every candidate (refused as above). Only then does the planner act on the source paths. | Planning |
| Planning | `ListingEnd`, while the planner still runs | Notes the sender's gaps and whether its listing is complete. | Planning |
| Planning | `ListingEnd` and the planner has finished, in either order | Stores the plan as complete, with its directories and errors, and writes it at once. | Transferring |
| Planning | The sender's listing breaks the rules: out of order, a count that does not match `ListingEnd`, a frame after it, or no frame at all | Protocol error. | Failed |
| Planning | The sender's listing stream ends before `ListingEnd` | Transport error. | Failed |
| Transferring, Re-checked, Links checked | A file ends (placed or failed) and others wait | Sends the next `PlanItem`s, within the in-flight limit. | Same state |
| Transferring | Nothing in flight or waiting, `--paranoid` | Sends `Recheck`. | Re-checking |
| Transferring, Re-checked | Nothing in flight or waiting, `-H`, links not checked yet | Sends a `CheckLink` for each link to a file sent in this session whose target did not fail, then `CheckLinksEnd`. | Checking links |
| Transferring, Re-checked, Links checked | Nothing in flight or waiting, and no check is still due | Nothing. | Finishing |
| Re-checking | `RecheckChanged` for a path planned as a regular file, the first for that path | Plans it again under a new file id and stores it. Its `PlanItem` follows within the in-flight limit. Names the destination keeps linked to it are linked again later. | Re-checking |
| Re-checking | `RecheckChanged` for a path not planned as a regular file, or one that failed | Ignored. | Re-checking |
| Re-checking | `RecheckChanged` a second time for one path, without a regular file's entry, or with an invalid path | Protocol error. | Failed |
| Re-checking | `RecheckDone` | Notes the files that vanished (exit code 24 unless worse) and those the sender could not stat (errors). | Re-checked |
| Checking links | `LinkChanged` with a regular file's entry, for a name being linked | Does not link the name. Marks its stored link done, plans it as a file of its own and sends its `PlanItem`. | Checking links |
| Checking links | `LinkChanged` with `failed` | The name is not linked; it fails in the link pass. | Checking links |
| Checking links | `LinkChanged` for a name not being linked, a second time for one name, for a name already sent again, or with an entry of another kind | Protocol error. | Failed |
| Checking links | `LinksChecked` | Nothing. | Links checked |
| Finishing | The passes are done | Unless a dry run: makes the hard links, but none to a failed target or to a name in `LinkChanged`. Runs the last deletion pass (`--delete-after`, and the rest of `--delete-during`), refused as above and stopped at `--max-delete`. Unless a dry run: makes links again as directory links where their target is now a directory, and sets directory metadata, deepest first. Sends a `Heartbeat` and `SessionDone`, deletes the stored session (the daemon: once the client has ended its control stream or closed cleanly), and waits up to 10 s for the sender to close. | Done |
| Any state but Done | `RecheckChanged` or `RecheckDone` outside Re-checking; `LinkChanged` or `LinksChecked` outside Checking links | Protocol error. | Failed |
| Any state but Done | `Error` from the sender | Ends the session, with no `Error` back; the client does not redial. | Failed |
| Any state but Done | A protocol error, or a bug on this side, such as the planner panicking | Sends `Error` (`INTERNAL`). A client does not redial. | Failed |
| Any state but Done | The connection is lost, the sender ends its control stream, or the inactivity watchdog fires (close code 4) | Transport error: closes the connection with code 0 `stream failed`, no `Error`. A client redials and resumes. | Failed |
| Failed | (on the way out) | Drops every open `.part` writer and saves its progress. Waits up to 10 s for file tasks; a file they placed meanwhile is recorded as done. A file waiting for its `PlaceVerdict` is not. Saves the session. | (end of the connection) |

In the code, `begin` and `RecvSession::step` (in
`session/receiver/machine/session.rs`) decide where the session stands: how
it starts, when the plan is complete, when a `--delete-before` pass runs,
and when it finishes. `EndChecks::step` (in `session/receiver/machine.rs`)
decides the rows that run once nothing is in flight: which check comes next,
and whether a `RecheckChanged`, `RecheckDone`, `LinkChanged` or
`LinksChecked` may arrive now. Their tests go through those rows one by one,
and property tests run random sequences of these events through them
(ADR-0062).

At Done the client's exit code is 25 if `--max-delete` stopped deletions,
else 23 if any path failed (a refused deletion and an incomplete listing
count), else 24 if a file vanished during the sync, else 0. A session that
fails exits 1.

### The session on the sender

The sender follows. It serves the receiver's requests and answers the
re-check and the link check when asked. It only ends at the receiver's
`SessionDone`.

- **Undecided** (`Mode::Undecided`): a resumed connection. The sender
  waits for the receiver's first word to learn whether to list.
- **Listing** (`Mode::Listing`): its walk streams the listing. It sends
  any listed regular file the receiver asks for.
- **From the plan** (`Mode::FromPlan`): the receiver resumes its
  stored plan. There is no walk; each file asked for is checked as the
  walk would have listed it.
- **Re-checking** (`Recheck::Running`): `--paranoid`. The final re-check runs
  beside the transfers.
- **Checking links** (`Links::Checking`): `-H`. The names the receiver asks about are
  checked one by one.
- **Re-checked** (`Recheck::Done`): `RecheckDone` went out.
- **Links ended** (`Links::Ended`): `CheckLinksEnd` is in; the last
  answers and `LinksChecked` go out.
- **Links checked** (`Links::Checked`): `LinksChecked` went out.
- **Done**: `SessionDone` is in.
- **Failed**: as on the receiver.

Re-checking and Checking links do not replace Listing or From the plan:
the sender keeps serving files in all of them.

The drawing shows the usual moves; the table below has every one.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: down
start: "(start)" {style.stroke-dash: 3}
und: Undecided
serve: "serving files" {
  listing: Listing
  plan: From the plan
}
rc: "Re-checking"
rcd: "Re-checked"
cl: Checking links
cle: Links ended
cld: Links checked
done: Done {class: aqua-soft}
any: "any state" {style.stroke-dash: 3}
failed: Failed {class: danger-soft}
start -> serve.listing: new session
start -> und: resumed
und -> serve.listing: "receiver lists"
und -> serve.plan: "PlanItem or a\ncheck first"
serve -> rc: "Recheck\n(--paranoid)"
rc -> rcd: "RecheckDone\nsent"
serve -> cl: "CheckLink (-H)"
rcd -> cl: "CheckLink (-H)"
cl -> cle: CheckLinksEnd
cle -> cld: "LinksChecked\nsent"
serve -> done: SessionDone
rcd -> done: SessionDone
cld -> done: SessionDone
any -> failed: "protocol error,\nError, lost"
```

| In state | When | It does | Next state |
| --- | --- | --- | --- |
| (start) | A new session | Starts its walk and streams its listing. | Listing |
| (start) | A resumed session | Holds its listing half. | Undecided |
| (start) | The source root is not a directory | Error. | Failed |
| Undecided | The receiver's first listing frame | Starts its walk. | Listing |
| Undecided | `PlanItem`, `Recheck`, `CheckLink` or `CheckLinksEnd` comes first | Ends its listing half empty, then handles the frame. | From the plan |
| Undecided | `ResumeTotals`, the first, before any `PlanItem` | Shows progress from it. Decides nothing. | Undecided |
| Listing, From the plan | `PlanItem` for a listed regular file not yet planned (From the plan: one the walk would list) | Stores it, hashes it and sends its chunk list. | Same state |
| Listing, From the plan | `PlanItem` with a file id already used, a path not listed or already planned, a path that is too long or invalid, or one file too many in flight | Protocol error. | Failed |
| Listing | `ListingEnd` that says the receiver's listing is incomplete | Records an error (exit code 23). | Listing |
| Listing, From the plan | `Recheck`, with `--paranoid`, the first | Stats every file again: those it listed or sent. Sends `RecheckChanged` for each changed regular file, then `RecheckDone` with those gone and those it could not stat. | Re-checking |
| Re-checking | `PlanItem` for a path just sent as `RecheckChanged` | Sends it, with no retry left. | Re-checking |
| Re-checking | The re-check is over | Sends `RecheckDone`. | Re-checked |
| Listing, From the plan, Re-checked | `CheckLink`, with `-H` | Checks the name: a stat equal to `want`, nothing; a regular file now, `LinkChanged` with its entry (a `PlanItem` for it is then admitted once); otherwise `LinkChanged` with `failed`. | Checking links |
| Checking links | `CheckLinksEnd` | Answers the names still waiting. | Links ended |
| Links ended | The last answer is out | Sends `LinksChecked`. | Links checked |
| Any state | `Recheck` without `--paranoid`, or a second one | Protocol error. | Failed |
| Any state | `CheckLink` or `CheckLinksEnd` without `-H`; `CheckLink` after `CheckLinksEnd`, or without a path or a stat; a second `CheckLinksEnd`; either before `RecheckDone` went out, with `--paranoid` | Protocol error. | Failed |
| Any state | `ResumeTotals` a second time, or after a `PlanItem` | Protocol error. | Failed |
| Any state | `SessionDone`, with `--paranoid` but no `Recheck` yet | Protocol error. | Failed |
| Any state | `SessionDone`, with `--paranoid`, before `RecheckDone` went out | Protocol error. | Failed |
| Any state | `SessionDone`, with `-H` but no `CheckLinksEnd` yet | Protocol error. | Failed |
| Any state | `SessionDone`, with `-H`, before `LinksChecked` went out | Protocol error. | Failed |
| Any state | `SessionDone` while a file is in flight: asked for and not yet at an end | Protocol error. | Failed |
| Any state | `SessionDone` | Takes the receiver's totals, errors and deletions; from the plan, also its `listed` counts. Waits briefly for its last data streams. Deletes the stored session. | Done |
| Any state | `Error` from the receiver | Ends the session, with no `Error` back; the client does not redial. | Failed |
| Any state | A protocol error | Sends `Error` (`INTERNAL`). | Failed |
| Any state | The connection is lost, the receiver ends its control stream, or the watchdog fires | Transport error: closes the connection with code 0 `stream failed`, no `Error`. A client redials and resumes. | Failed |
| Failed | (on the way out) | Saves the session. | (end of the connection) |

In the code, `SendSession::step` (in `session/sender/machine/session.rs`)
decides these rows: it takes each frame that moves the session and says
whether to start the walk, end the listing half empty and follow the
stored plan, handle the frame, finish, or fail. What a frame carries (a
path too long, a `CheckLink` without a stat) is checked where it is
read, and a `CheckLink` whose path is too long is refused before
anything else. The machine's tests go through the rows one by one, and a
property test runs random sequences of frames through it and through a
model of the rows (ADR-0062).

### A stored session

Each side stores the session in the index of the root it works on, so
that a later connection, or a later run, can continue it. The daemon keys
it by session id; the client also finds it by the command's key.

- **None**: nothing is stored.
- **Open**: stored; the plan is not complete. On the sender the plan is
  never complete: it holds the files asked for and those done.
- **Complete**: the receiver's plan holds every path: a resume needs no
  listing.
- **In use**: a connection runs it (on the daemon: the one connection
  that holds it).
- **Dormant**: stored, and no connection runs it.
- **Gone**: deleted. A resume of it is answered `BAD_SESSION`.

The drawing shows the usual moves; the table below has every one.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: right
none: None
use: "in use" {
  open: Open
  complete: Complete
  open -> complete: "every path\nplanned"
}
dormant: Dormant {class: warn-soft}
gone: Gone
none -> use.open: "the session\nstarts"
use -> dormant: "the connection\nfails"
dormant -> use: resumed
use -> gone: "the session\nfinished"
dormant -> gone: "BAD_SESSION, trimmed,\ncollected, --no-resume"
```

| In state | When | It does | Next state |
| --- | --- | --- | --- |
| None | Daemon: `Hello` with an empty `session_id` | Picks a random id and stores an empty record with the client's key as owner, before `HelloAck`. | Open, in use |
| None | Client: the session starts after `HelloAck` | Stores the record under the command's key. One with the same key is replaced. | Open, in use |
| Open | Receiver: `ListingEnd` is in and every path is planned | Marks the plan complete and writes it at once. | Complete |
| Open, Complete | While in use | Writes the progress at most every 2 s: files planned and done, bytes, deletions. | Same state |
| Open, Complete | Client: `SessionDone` sent (receiver) or received (sender) | Deletes the record. | Gone |
| Open, Complete | Daemon: the session ended, and the client ended its control stream or closed with code 0 `done` | Deletes the record. | Gone |
| Open, Complete | Daemon: the session ended, but the connection was lost or closed another way before the client did either | Writes the record. A resume runs the session again: it finds every file done and sends `SessionDone` once more. | Dormant |
| Open, Complete | The connection fails | Writes the record. | Dormant |
| Dormant | Client: the same command runs again, without `--no-resume` | Prints `resuming session <id> from <time>`. Sends `Hello` with the stored id. | (daemon decides) |
| Dormant | Daemon: `Hello` with its id, from the key that started it, with the same export, path, direction and options | Closes an older connection still holding it (close code 3) and waits up to 30 s for it to let go. Answers `HelloAck` with `resumed`. | In use |
| Dormant, Gone | Daemon: `Hello` with an id it does not know, one another key started, one with other options, or one finished meanwhile | Answers `BAD_SESSION`. The client starts a fresh session at once, which replaces its own record. | Gone |
| In use | Daemon: a newer connection resumes the session | Closes this connection with code 3 (`superseded`). Its client stops with an error. | In use (by the newer one) |
| Complete | Resumed, without `--delete*`, not a dry run | Neither side lists; the receiver asks for the files not done. | In use |
| Open; or Complete with `--delete*` or a dry run | Resumed | Both sides list again; files marked done are skipped. | In use |
| Dormant | Client: `--no-resume` | Ignored. The new session's record replaces it. | Gone |
| Dormant | Daemon: a session of the same key ends, and the key has more than `max_dormant_sessions_per_key` dormant in the export | Deletes the ones that went longest without progress. | Gone |
| Dormant | Garbage collection: older than `dormant_session_timeout` (daemon) or 7 days (client) | Deletes it. Partial files go on a later run. | Gone |
| Dormant | The record cannot be read | Logs a warning; the session starts over (on the daemon: `BAD_SESSION`). | Gone |

### A file on the receiver

Each regular file the receiver asks for goes through these states, from the
planner's decision until the file is placed or fails. The machine lives on the
receiver; the sender keeps its own state for the same file id.

States:

- **Planning** (the planner, or the queue of a resumed plan): the receiver compares the sender's entry with what it has.
- **Up to date** (end): nothing to fetch. The content matches, or only the metadata differed and has been applied, or an earlier connection of this session placed the file.
- **Requested** (`St::Requested`): `PlanItem` sent, or the file is waiting for a new chunk list; no chunk list yet.
- **Opening** (`St::Opening`): a complete chunk list is in. The receiver opens the `.part`, adopts earlier progress and sorts out which chunks it lacks.
- **Receiving** (`St::Receiving`): chunks come from data streams and local copies. Each is written and checked against its hash.
- **Verifying** (`St::Verifying`): every chunk is in; the receiver checks the whole-file hash.
- **Confirming** (`St::Confirming`): `MayPlace` sent. The receiver holds either the verified `.part` or the destination, which already has the content. It waits for `PlaceVerdict`.
- **Placing** (`St::Placing`): the sender has said to place the file, in `PlaceVerdict` or with the marks at the end of the file's data streams. The `.part` is renamed over the destination, or the destination gets its new metadata (settled in place). The sender may no longer give the file up.
- **Placed** (end): placed or settled in place, and `FileAck` `DONE` sent.
- **Failed** (end): this side gave up on the file. The receiver has sent `FileAck` with `WRITE_ERROR` or `HASH_MISMATCH`.
- **Given up** (end): the sender gave up on the file (`SourceError`).

Some limits count per file and per connection: 3 re-requests for chunks that did
not arrive, 2 whole-file hash mismatches, and 3 chunk lists from the sender (a
first list, a `WithdrawChunkList` and one new list). The sender re-offers a file
once per connection; a file planned again after `--paranoid`'s re-check gets no
second offer.

A file that ends Failed or Given up is not marked done in the stored
session. So when the connection drops before the session ends, the next
connection plans it again with fresh limits, like every file not done. A
connection that holds does not: the session ends, and the run exits 23.

The drawing shows the usual moves; the table below has every one, such as a file planned again after a re-check or a link check.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: down
planning: Planning
uptodate: Up to date {class: aqua-soft}
req: Requested
open: Opening
recv: Receiving
ver: Verifying
conf: Confirming
placing: Placing
placed: Placed {class: aqua-soft}
failed: Failed {class: danger-soft}
givenup: Given up {class: danger-soft}
planning -> uptodate: nothing to fetch
planning -> req: PlanItem
req -> open: "chunk list\ncomplete"
open -> recv: chunks missing
open -> ver: "every chunk\nthere"
open -> conf: "destination\nhas it"
recv -> ver: every chunk in
ver -> conf: "hash matches:\nMayPlace"
ver -> placing: "hash matches,\nstreams marked"
req <- ver: "first hash\nmismatch"
req <- conf: "PlaceVerdict\nchanged"
conf -> placing: "PlaceVerdict\nunchanged"
placing -> placed: "placed:\nFileAck DONE"
req -> givenup: "SourceError"
recv -> failed: "write error,\nchunks missing"
ver -> failed: "second\nmismatch"
placing -> failed: rename fails
```

| In state | When | It does | Next state |
| --- | --- | --- | --- |
| Planning | the content is up to date, or an earlier connection placed the file | Nothing is sent; the file counts as skipped | Up to date |
| Planning | this is a dry run, and the file would be sent | Nothing is sent or written; it is reported as a file that would be sent | Up to date |
| Planning | only the metadata differs | Applies the metadata; nothing is sent | Up to date |
| Planning | `WHOLE`, `DELTA` or `APPEND` is decided, or a resumed plan lists the file as not done, and fewer files than the limit are in flight | Sends `PlanItem`. For `DELTA` and `APPEND`, starts hashing the old file | Requested |
| Requested | the last part of a `ChunkListStart` or `ChunkListMore` arrives | Takes the size, mtime, mode and owner from the list's stat; opens the `.part` | Opening |
| Requested | a part of a chunk list is malformed: a gap, more records than announced, no stat, too many records for the size | Sends `FileAck` `WRITE_ERROR`; the list's room goes back in `ListRoom` | Failed |
| Opening | `DELTA`, and the destination already holds the content: same size and hash, unchanged since it was hashed, only one link | Sends an empty `NeedChunks`, then `MayPlace` | Confirming |
| Opening | the `.part` opens and every chunk is already there, adopted from earlier progress or a clone | Sends an empty `NeedChunks`; checks the file | Verifying |
| Opening | the `.part` opens and chunks are missing | Sends `ChunkBasis` frames and `NeedChunks` (with `held` for chunks partly written before); starts local copies | Receiving |
| Opening | another writer holds the `.part` for 60 s | Sends `FileAck` `WRITE_ERROR`, "part file busy" | Failed |
| Opening | the open fails for another reason, such as an `APPEND` whose destination is no longer the planned prefix | Sends `FileAck` `WRITE_ERROR` | Failed |
| Opening | the open ends, but a newer chunk list arrived meanwhile | Drops this writer; opens for the newer list | Opening |
| Receiving | every chunk is written and verified | Stops taking data streams for the file | Verifying |
| Receiving | every data stream and local copy has ended, chunks are still missing, and fewer than 3 re-requests were sent | Sends `NeedChunks` again for the missing chunks, with `held` | Receiving |
| Receiving | the same, after 3 re-requests | Sends `FileAck` `WRITE_ERROR`, "incomplete after retries" | Failed |
| Receiving | writing a chunk fails (not a hash check: a disk error) | Sends `FileAck` `WRITE_ERROR` | Failed |
| Receiving | a new chunk list is complete | Closes the writer and records its progress; opens for the new list | Opening |
| Verifying | the `.part` is verified, no newer list has started, and every data stream of this writer ended with the mark for the current list, with no chunk asked for again | Starts placing, without `MayPlace` | Placing |
| Verifying | the `.part` is verified, and no newer list has started, but a stream ended without the mark (or there was none, or chunks were asked for again) | Sends `MayPlace` with the list's number | Confirming |
| Verifying | the `.part` is verified, but a newer list has started | Deletes the `.part`; opens for the newer list once it is complete | Opening, or Requested |
| Verifying | the whole-file hash does not match, the first time, and no newer list has started | Sends `FileAck` `HASH_MISMATCH`; keeps the `.part` for the next list to adopt | Requested |
| Verifying | the whole-file hash does not match, but a newer list has started | Sends nothing: `FileAck` names no list, and the sender would take it as a mismatch of the newer one. Not counted; keeps the `.part` for the newer list to adopt, and opens for it once it is complete | Opening, or Requested |
| Verifying | the whole-file hash does not match a second time | Sends `FileAck` `HASH_MISMATCH`; records the error | Failed |
| Verifying | the check fails for another reason, such as `--fsync` | Sends `FileAck` `WRITE_ERROR` | Failed |
| Confirming | `PlaceVerdict`, unchanged, about the current list | Starts placing | Placing |
| Confirming | `PlaceVerdict`, changed | Deletes the verified `.part` and its progress record, or lets go of the destination; waits for a new list or a `SourceError` | Requested |
| Confirming | `PlaceVerdict`, either answer, but a newer list has started | As for changed; then opens for the newer list once it is complete | Opening, or Requested |
| Placing | the `.part` is renamed into place, or the destination is settled in place | Records the file in the index; sends `FileAck` `DONE` with the bytes not taken from the sender; returns the list's room in `ListRoom` | Placed |
| Placing | the rename or the metadata fails | Sends `FileAck` `WRITE_ERROR` | Failed |
| Opening, Verifying, Confirming, Placing | a new chunk list is complete | Keeps it, the latest only, until the current step ends; a file that gets placed drops it | unchanged |
| Requested to Placing | `WithdrawChunkList` | Drops any list still being assembled; returns its room | unchanged |
| Requested to Confirming | `SourceError` | Drops the writer and keeps the `.part` with its progress, for a later run; records the sender's reason; sends `ListRoom` with the list's room, no `FileAck` | Given up |
| Placing | `SourceError` | Sends `Error`; the session fails and is not resumed | (session ends) |
| any state, or after the end | a late event: a task result for an older list, a `PlaceVerdict` not waited for or about another list, a chunk list or data stream for a file no longer in flight | Ignored; a late list's room goes back in `ListRoom` | unchanged |
| any state | a chunk list for a file id never planned on this connection, a fourth list for one file, or a list larger than the room granted | Sends `Error`; the session fails and is not resumed | (session ends) |
| any state | the connection drops | Each writer records its progress. A verified file waiting for its verdict is dropped; its `.part` stays. Placing gets up to 10 s to finish and is then recorded as done | Planning on the next connection (same file id), or Placed |
| Placed | `RecheckChanged` (`--paranoid`) or `LinkChanged` (`-H`) names the file | Plans it again under a new file id, with no re-offer left | Planning |
| Failed, Given up | the session ends | The error goes into `SessionDone`; the client exits with 23, unless deletions stopped at `--max-delete` (25) | (end) |

In the code, `RecvFile::step` (in `session/receiver/machine/file.rs`)
decides the rows from Requested on; the planner decides those of Planning,
and the receiver checks the per-session limits on chunk lists. Its tests go
through the rows one by one, and a property test runs random sequences of
events, late ones included, through it and through a model of this table
(ADR-0062).

### A file on the sender

The sender keeps one small machine per regular file the receiver asks for, from
its `PlanItem` to its final `FileAck`, or until the sender gives up on it.
It lives on the sending side only; the receiver keeps its own.

A file gets one retry, for whatever reason: a change seen while hashing,
while sending (a chunk that no longer matches, or a changed stat when a
stream ends) or at `MayPlace`, or a whole-file hash mismatch on the
receiver. The next one makes the sender give up. A file planned again after
`RecheckChanged` (`--paranoid`) has no retry left, since it already changed
once in this run. The retry counts per connection: a later connection of
the same session starts the file with its retry back.

States:

- **Hashing**: the sender is hashing the file (or its `APPEND` tail) into a
  chunk list. Before it reads, it waits until the room the receiver has
  granted could hold the list. After a retry the file comes back here, under
  a new generation.
- **Waiting for room**: the chunk list is ready, but the receiver has not yet
  granted room for it (or for a list queued before it).
- **Listed**: the chunk list went out. The sender answers `ChunkBasis` and
  `NeedChunks` and sends the chunks asked for on data streams.
- **Checking**: the receiver asked `MayPlace`. The sender checks that the
  source is still as it was hashed: it stats it again, and with `--paranoid`
  hashes it again too.
- **Placing**: the sender answered `PlaceVerdict`, unchanged. Only the
  receiver's `FileAck` is left. A file whose streams all ended with the mark
  needs no `MayPlace`: the receiver's `FileAck` `DONE` comes while it is
  Listed.
- **Placed** (end): `FileAck` `DONE`. The file counts as sent, and the
  stored progress marks it done.
- **Failed** (end): `FileAck` `WRITE_ERROR`. The receiver could not write
  it. The error is reported, and the run exits 23.
- **Given up** (end): the sender sent `SourceError`. It could not read the
  file, or the file kept changing. The error is reported, and the run exits 23.

The drawing shows the usual moves; the table below has every one.

```d2
vars: { d2-config: { layout-engine: elk } }
direction: down
none: "(none)" {style.stroke-dash: 3}
hash: Hashing
room: Waiting for room
listed: Listed
check: Checking
placing: Placing
placed: Placed {class: aqua-soft}
failed: Failed {class: danger-soft}
givenup: Given up {class: danger-soft}
none -> hash: PlanItem
hash -> listed: list fits
hash -> room: no room yet
room -> listed: ListRoom
listed -> check: MayPlace
check -> placing: "unchanged:\nPlaceVerdict"
placing -> placed: FileAck DONE
listed -> placed: "FileAck DONE,\nstreams marked"
listed -> hash: "changed or\nHASH_MISMATCH,\nretry left"
check -> hash: "changed,\nretry left"
hash -> givenup: "unreadable,\nretry spent"
listed -> givenup: "retry spent,\nread error"
check -> givenup: "retry spent"
listed -> failed: "FileAck\nWRITE_ERROR"
```

| In state | When | It does | Next state |
| --- | --- | --- | --- |
| (none) | `PlanItem`, a regular file this side listed; or, resumed from the stored plan, one the walk would list | Starts hashing; stores the file in the plan | Hashing |
| (none) | `PlanItem` for a path `RecheckChanged` named | Starts hashing, with no retry left | Hashing |
| (none) | `PlanItem` naming the root | Sends `SourceError` | Given up |
| (none) | `PlanItem` with a file id used before, past 4,096 files in flight, a path over 64 KiB or not valid, or a path not listed as a regular file or already planned | Protocol error: sends `Error` | Session ends |
| Hashing | the hash is done, and the list fits in the room left | Sends `ChunkListStart` and any `ChunkListMore` | Listed |
| Hashing | the hash is done, but the list does not fit yet | Queues the list | Waiting for room |
| Hashing | the hash is done, but the list is longer than all the room a connection has | Sends `SourceError` | Given up |
| Hashing | the file changed while it was hashed, retry left | Hashes it again, from a fresh stat | Hashing |
| Hashing | the file changed while it was hashed, retry spent | Sends `SourceError` | Given up |
| Hashing | the hash fails otherwise: unreadable, gone, no longer a regular file | Sends `SourceError` | Given up |
| Waiting for room | `ListRoom` frees room for this list and every list queued before it | Sends the list | Listed |
| Listed | `ChunkBasis` for a chunk of the list | Keeps it for the next request; drops a malformed one | Listed |
| Listed | `NeedChunks` about the latest list, naming chunks | Sends them on data streams, each ended with the mark when the source's stat is unchanged (not with `--paranoid`); if a send is still running, sends them after it | Listed |
| Listed | `FileAck` `DONE`, once chunks of the latest list went out on marked streams | Counts the file placed, and as transferred unless `in_place` is set; stores it as done | Placed |
| Listed | `NeedChunks` about the latest list, empty (the receiver holds the content already) | Drops the bases; waits for `MayPlace` | Listed |
| Listed | a send ends and more chunks were asked for meanwhile | Sends those | Listed |
| Listed | a send finds the file changed, retry left | Sends `WithdrawChunkList`; hashes again | Hashing |
| Listed | `FileAck` `HASH_MISMATCH`, retry left | Sends `WithdrawChunkList`; hashes again | Hashing |
| Listed | a send finds the file changed, or `FileAck` `HASH_MISMATCH`, retry spent | Sends `SourceError` | Given up |
| Listed | a send fails otherwise: a read error, or the receiver stops a stream with an error | Sends `SourceError` | Given up |
| Listed | `MayPlace` about the latest list | Starts the checks | Checking |
| Checking | the source is as it was hashed (or the file was sent from a clone) | Sends `PlaceVerdict`, unchanged | Placing |
| Checking | the source changed or is gone, retry left | Sends `PlaceVerdict`, changed, then `WithdrawChunkList`; hashes again | Hashing |
| Checking | the source changed or is gone, retry spent | Sends `PlaceVerdict`, changed, then `SourceError` | Given up |
| Checking | a send finds the file changed | Stops the checks; sends `PlaceVerdict`, changed; then as in Listed | Hashing or Given up |
| Checking, Placing | a second `MayPlace` for the same list | Protocol error: sends `Error` | Session ends |
| Placing | `FileAck` `DONE` | Counts the file placed, and as transferred unless `in_place` is set; stores it as done | Placed |
| Any but Placing or an end | `FileAck` `DONE`, except in the Listed row above: the receiver places only once `PlaceVerdict` or the marks say so | Protocol error: sends `Error` | Session ends |
| Placing | a send fails | Nothing: the receiver has every chunk | Placing |
| Any but an end | `NeedChunks` about an older list, or about the latest while a retry is under way | Drops it, with the bases sent before it | Same |
| Any but an end | `MayPlace` about an older list, or about the latest while a retry is under way | Sends `PlaceVerdict`, changed; no new retry | Same |
| Any but an end | `FileAck` `WRITE_ERROR` | Reports the error | Failed |
| Any but an end | `NeedChunks` or `MayPlace` about a list never sent, `NeedChunks` past its limits, `FileAck` without a status, `ListRoom` past the starting room, bases over 32 MiB | Protocol error: sends `Error` | Session ends |
| any state | `ChunkBasis`, `NeedChunks`, `MayPlace` or `FileAck` for a file id never planned on this connection | Protocol error: sends `Error` | Session ends |
| Any but an end | the connection drops | Forgets the file and stops its work | On the next connection, a new `PlanItem` starts it again, with its retry back |
| Given up | `MayPlace` | Sends `PlaceVerdict`, changed | Given up |
| Any end | anything else about the file: `NeedChunks`, `ChunkBasis`, `FileAck`, a late hash, send or check | Ignored; bytes already sent still count | Same |

In the code, `SendFile::step` (in `session/sender/machine.rs`) decides each
move of this table: it takes what arrived or finished for the file and says
what to do next. The sender keeps a file only until it reaches an end, so a
frame about a file it no longer holds is answered as the "Any end" rows say.
The machine's tests go through the rows one by one, and a property test runs
random sequences of these events through it and through a model of the rows
(ADR-0062).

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
