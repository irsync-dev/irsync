# ADR-0001: Sync through sessions that outlive their connections

- **Status:** Accepted
- **Date:** 2026-10-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync`, `irsync-engine`, `irsync-proto`, `area:foundational`, `area:protocol`
- **Issues:** [#24](https://github.com/irsync-dev/irsync/issues/24), [#76](https://github.com/irsync-dev/irsync/issues/76), [#211](https://github.com/irsync-dev/irsync/issues/211), [#277](https://github.com/irsync-dev/irsync/issues/277), [#433](https://github.com/irsync-dev/irsync/issues/433), [#458](https://github.com/irsync-dev/irsync/issues/458), [#548](https://github.com/irsync-dev/irsync/issues/548), [#567](https://github.com/irsync-dev/irsync/issues/567)
- **Pull requests:** none for the decision itself, which predates the project's pull requests. Later changes to what it says: [#168](https://github.com/irsync-dev/irsync/pull/168), [#172](https://github.com/irsync-dev/irsync/pull/172), [#217](https://github.com/irsync-dev/irsync/pull/217), [#273](https://github.com/irsync-dev/irsync/pull/273), [#282](https://github.com/irsync-dev/irsync/pull/282), [#291](https://github.com/irsync-dev/irsync/pull/291), [#373](https://github.com/irsync-dev/irsync/pull/373), [#376](https://github.com/irsync-dev/irsync/pull/376), [#378](https://github.com/irsync-dev/irsync/pull/378), [#436](https://github.com/irsync-dev/irsync/pull/436), [#521](https://github.com/irsync-dev/irsync/pull/521), [#562](https://github.com/irsync-dev/irsync/pull/562)
- **Supersedes:** none

This ADR is written after the fact. It records the decision that the
first design was built on, and that the rest of the project serves. Its
source is the founding part of that design, a specification of 2026-10-17
(`docs/superpowers/specs/2026-10-17-irsync-design.md`, which no longer
exists): the intent, the goals, non-goals and anti-goals, the constraints,
the roles, the session model and the outlook on version two. The other
parts of that design are in the ADRs named under "Out of scope". Where
later work changed a detail, the text says so, and says what the code does
today.

## Summary

irsync is a one-way directory sync in the mould of rsync that runs on
both ends. It treats a sync as a session: a job with a plan and a record
of progress, kept on disk on both sides. A network connection is only the
current way of moving the session forward. Connections run over iroh, so
two machines reach each other by key, through NATs and firewalls, with no
open ports. A dropped connection or a killed process pauses the session;
it never ends it.

## Context

[#24](https://github.com/irsync-dev/irsync/issues/24) states the problem:
a file copy is only as reliable as the worst moment of the connection
carrying it. Wi-Fi drops, a laptop sleeps, an address changes, and the
transfer dies. And before the first byte moves, the user has often had to
open a port, set up a VPN, or hand the data to someone else's cloud.

The case that started the project: mirroring a large photo library from a
laptop abroad onto a home server with `rsync -a` over ssh. It fails in two
ways that make each other worse:

1. **The connection is the session.** rsync runs over one TCP stream. When
   hotel Wi-Fi drops, the stream dies, and the whole run dies with it.
2. **Every restart pays for the whole scan again.** Both sides walk a
   large tree and exchange the full listing, only to find that about 5% of
   the files changed. On a slow link, the scan and the listing alone can
   take longer than the Wi-Fi stays up.

The design also named a second kind of link: a fast line, where a single
rsync stream leaves most of the capacity unused. And it said plainly that
irsync is not a photo tool. It must sync any directory, one way, over bad
links and over fast ones.

rsync solved *what to copy*. Nothing in common use solved *surviving the
trip* without asking the network for favours.

### Requirements

From [#24](https://github.com/irsync-dev/irsync/issues/24). The points
that #24 does not state (no dynamic DNS, the feel of rsync, and the speed
to aim for) are from the goals and anti-goals of the first design:

- Must: a network failure is a pause, not an error. Roaming between
  networks, a short outage and a dropped connection need no human.
- Must: running the same command again resumes an interrupted sync. It
  never starts over, and does not rescan or resend what is already done.
- Must: no open ports, no port forwarding, no VPN, no dynamic DNS. The
  data is encrypted end to end, and each side trusts only the keys it was
  given.
- Must: a finished sync is an exact copy, and the user can check that
  independently.
- Must: it feels like rsync. Same flags where the meaning is the same, the
  `host:path` shape, one way only.
- Should: fill the link when it is good, and be no slower than rsync in
  the common case.
- Should: when there is no direct path, fall back to a relay rather than
  fail.

#### Goals of the first design

The design of 2026-10-17 listed these goals for version one. Each names
the ADR that holds its detail.

- **A sync session outlives any single network connection.** Wi-Fi drops,
  the address changes, the laptop lid closes and opens again in another
  cafe: the session pauses and resumes. The user runs one command and
  never babysits it. (This ADR, and
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).)
- **No port forwarding, no SSH, no dynamic DNS.** The home side is reached
  by its iroh identity, through iroh's address lookup (DNS and pkarr, the
  mainline DHT, mDNS on a LAN) and iroh's relays for hole punching.
  ([ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md).)
- **Saturate the link.** Many files in flight at once, scanning while
  transferring, large flow-control windows, a modern congestion
  controller. The target for version one: fill a 1 Gbit/s link between two
  ordinary machines, and be no slower than rsync on anything.
  ([ADR-0024](ADR-0024-performance-and-durability-defaults.md).)
- **Never rescan what has not changed.** An index on each side caches the
  chunk hashes of files, so unchanged files are never read again, and an
  interrupted session resumes from its stored plan instead of computing
  it again. ([ADR-0005](ADR-0005-session-index-and-gc.md).)
- **Send only what changed.** Content-defined chunking with chunk hashes
  gives rsync-style delta transfer inside a file, and the same mechanism
  lets an interrupted file resume chunk by chunk.
  ([ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).)
- **Both directions, like rsync.** The remote side can be the source or
  the destination. (See "Roles" below.)
- **Full POSIX metadata in version one.** mtime, mode, uid and gid,
  symlinks, hard links, device and special files, sparse files.
  ([ADR-0007](ADR-0007-metadata-and-special-files.md).)
- **Deletions only on request**, with rsync's flag spelling.
  ([ADR-0008](ADR-0008-deletion-during-transfer.md).)
- **An rsync user feels at home.** Flags match rsync wherever the meaning
  matches. Source and destination follow the `host:path` shape.
  ([ADR-0004](ADR-0004-cli-output-and-progress.md),
  [ADR-0021](ADR-0021-command-grammar-and-operands.md).)
- **Reuse SSH keys.** The user's existing Ed25519 SSH keys identify and
  authorise both ends; nothing new to generate or hand out.
  ([ADR-0002](ADR-0002-peer-identity-and-grants.md).)
- **A client config in ssh_config style**, with several named
  destinations and pattern matching. This one did not last: all settings
  now live in one `irsync.toml`
  ([ADR-0003](ADR-0003-zero-config-single-config-file.md)).
- **Runs on Linux and macOS**, as client and as daemon. The design's
  author inferred this from a mention of APFS: the laptop is a Mac, the
  home server runs Linux.

#### Constraints

The design fixed these. They are requirements on any answer, not choices
between options; the reasons given at the time are kept.

- **Language: Rust**, on the stable toolchain. iroh is a Rust library, and
  the aim is a single static binary on both ends.
- **Networking: iroh**, with `iroh-mainline-address-lookup` for the DHT
  and `iroh-mdns-address-lookup` for discovery on a LAN. The design named
  iroh 1.3.x and said to pin to `1.x`, because iroh 1.x is semver-stable.
- **Async runtime: tokio**, which iroh requires.
- **Keys: the `ssh-key` crate** (0.6.x at the time) to read OpenSSH
  private and public keys and `authorized_keys`. Only Ed25519 keys can be
  identities, because the iroh identity *is* an Ed25519 key.
- **Chunking: the `fastcdc` crate** (5.x, its `v2020` module).
  **Hashing: `blake3`.**
- **Wire format: Protocol Buffers (proto3).** Every message on every
  stream is a protobuf message, so an irsync written in another language
  can talk to this one. The `.proto` files are in the repository and are
  the normative specification of the protocol; the Rust types are
  generated from them at build time, and `protoc` must not be needed at
  run time. File data travels as raw bytes inside length-prefixed protobuf
  frames, not as a bare byte stream, so the framing is language-neutral
  too. The protocol evolves by protobuf's rules: new fields are optional,
  field numbers are never reused, and `Hello` carries a protocol version
  for anything that an added field cannot express.
- **One executable.** Client and daemon ship in one program, `irsync`,
  with the daemon as a subcommand, as rsync does with `--daemon`.
- **The protocol is a public interface.** Nothing specific to Rust (serde
  layouts, enum discriminants, the hash of a Rust struct) may leak onto
  the wire. The chunking parameters, the hash algorithm and the FastCDC
  variant are part of the protocol, so that another implementation finds
  the same chunk boundaries and hashes.

The design was amended once on its first day, in commit `270eb0c1`
("Design: require Protocol Buffers on the wire for cross-language
implementations"). The protobuf wire format was the user's requirement.

### Out of scope

Outside the decision for good (the design's "anti-goals": things that
would make irsync a failure even if it technically worked):

- **Two-way sync, conflict resolution or any "smart" merging.** irsync is
  a mirror. One side is the truth.
- **Silently deleting or truncating anything at the destination.** No
  deletion without an explicit flag. A half-written file is never left
  under its final name.
- **Inventing a new credential or account.** No signup, no cloud account,
  no irsync-specific key the user must manage, unless they choose to.
- **Leaking the home server's IP address to a public DHT** when it does
  not have to. iroh's default of publishing relay-only addresses stands.
- **Flags that look like rsync's but mean something else.** If the
  meaning differs, the flag gets another name.
- **Being slower than rsync** in any common case, the "almost nothing
  changed" case included.

Also outside:

- Being a drop-in rsync replacement. Both ends must run irsync.

Left out of version one (the design's "non-goals"). "Version two and the
non-goals, as of December 2026" under Consequences says where each stands
today.

- Starting the remote side over SSH, as mosh does. Planned for version
  two; version one must not rule it out.
- Extended attributes, and translation between the metadata of APFS, ext4
  and ZFS. Planned for version two; the metadata record must leave room.
- An index that the daemon keeps current by watching the file system
  (inotify, FSEvents). Later.
- Transfers between two daemons, where neither end is the client that was
  invoked.
- rsync's full `--filter` rule language. Version one has `--exclude`,
  `--include`, `--exclude-from` and `--include-from` with rsync's
  pattern rules; the merge-file rule language is for later.
- Compression (`-z`). The reason given: photos do not compress; zstd can
  be added later if wanted.
- Windows. Nothing should actively prevent it, but it is neither tested
  nor supported.
- Several Gbit/s from one userspace QUIC connection.

Held by other ADRs, which carry the rest of the first design:

- Keys, grants and refusing unknown peers:
  [ADR-0002](ADR-0002-peer-identity-and-grants.md).
- Configuration: [ADR-0003](ADR-0003-zero-config-single-config-file.md).
- Flags, output and progress:
  [ADR-0004](ADR-0004-cli-output-and-progress.md).
- The index, scanning and garbage collection:
  [ADR-0005](ADR-0005-session-index-and-gc.md).
- The transfer algorithm, chunking, lazy hashes, rename detection and the
  handshake's options:
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md).
- Metadata, owners, special files and hard links:
  [ADR-0007](ADR-0007-metadata-and-special-files.md).
- Deletion: [ADR-0008](ADR-0008-deletion-during-transfer.md).
- Discovery, the DHT and relays:
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md).
- Who may resume, how long an outage may last, and the watchdogs:
  [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md).
- Transport, stream counts and congestion control:
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).

## Options considered

The design itself named no alternatives to the session model; for the
design document, the answer is "Not recorded at the time." The options
below were set down when this ADR was first written, from the problem in
#24 and from what the design's "Why" says about rsync over ssh.

### Option 1: Wrap rsync in a retry loop

Run rsync with `--partial` (or `--append-verify`) in a loop that restarts
it after each failure, over ssh as today.

- **Good:** no new tool. rsync is everywhere and well understood.
- **Bad:** every restart walks both trees and exchanges the full listing
  again: the second failure from the Context. The loop also sees nothing
  of the network, so it cannot tell a dead link from a refusal. It still
  needs an open ssh port, or a tunnel to one.
- **Cost to build:** small.
- **Cost to reverse:** none.

### Option 2: rsync through a connection that hides drops

Keep rsync, and put something under it that survives network changes: a
VPN or mesh network, or a reconnecting tunnel.

- **Good:** rsync is untouched. Short drops can be hidden from it.
- **Bad:** it needs setup outside the tool, and often an account or a
  service run by someone else, which #24 rules out. A drop longer than the
  layer can hide, a sleeping laptop or a killed process still ends the
  rsync run, with a full rescan after it.
- **Cost to build:** none in this project; the cost falls on each user.
- **Cost to reverse:** none.

### Option 3: A new tool whose session lives above the connection, over iroh

Build a sync tool in the mould of rsync, running on both ends, in which:

- the session (plan and progress) is stored on disk on both sides and has
  an id that a new connection names to pick it up;
- each side keeps an index, so unchanged files are not read again and a
  resumed session continues from its stored plan;
- files move in hashed chunks, and the receiver records which chunks it
  has verified, so an interrupted file continues where it stopped;
- connections run over iroh: QUIC, reached by Ed25519 key, with hole
  punching, relays, and multipath that moves between networks without a
  new connection;
- a separate tool, `fileset`, checks that a copy is exact.

- **Good:** meets every requirement directly, rather than by hiding
  failures. Rescans and resends are avoided by design. Reaching a machine
  by key removes ports, DNS and tunnels.
- **Bad:** a new protocol, new stored state and a new daemon to get right
  and keep secure. Both ends must run irsync. It depends on iroh and on
  relays for setting up connections.
- **Cost to build:** large: the whole project.
- **Cost to reverse:** it is the project; reversing it means dropping
  irsync.

### Option 4: Do nothing

- **Good:** no work.
- **Bad:** #24 stays true.

### Comparison

| Requirement | 1: rsync in a loop | 2: rsync over a tunnel | 3: sessions over iroh |
| --- | --- | --- | --- |
| A failure is a pause | Restarts, with a full rescan | Short drops only | Yes |
| Same command resumes | Partial files only; scans again | No | Yes, from the stored plan |
| No open ports or accounts | No (ssh port) | Needs a VPN or service | Yes |
| Exact copy, checkable | rsync's own checks | rsync's own checks | Hashes per chunk and file, plus `fileset` |
| Feels like rsync | It is rsync | It is rsync | rsync's flags where they match |

## Decision

We will build irsync as a new tool in which a sync is a session that
outlives any single connection, carried over iroh (option 3).

The two cheaper options both keep the connection as the session. A loop
around rsync makes each failure a restart rather than a pause, and pays
for a full scan each time. A tunnel hides short drops but not a sleeping
laptop or a killed process, and needs setup or a service that #24 rules
out. Only a session that lives above the connection meets the first two
requirements, and only reaching the other side by key meets the third.

### Roles: who dials, and who sends

There are four roles, on two axes:

- **client and daemon:** who dials whom. The client is the command the
  user ran. The daemon is the long-running iroh endpoint on the other
  machine.
- **sender and receiver:** who has the source tree and who has the
  destination. Either the client or the daemon can be the sender.

`irsync -a ~/Photos myserver:photos/` makes the client the sender.
`irsync -a myserver:photos/ ~/Photos` makes the daemon the sender. The
wire protocol is the same whichever side sends. Only connection setup and
authorisation know about client and daemon. The reason given: this keeps
the door open for transfers between two daemons later.

Today the two halves show in the code as the two requests a `Hello` can
carry for a sync, `push` (the client sends) and `pull` (the daemon
sends), in `crates/irsync-proto/proto/irsync/v1/common.proto`.

### The session over connections

The design called this the central mechanism.

A **session** is one sync job: the source, the destination, the daemon's
identity and the flags that change the result. It has a random 128-bit
**session id**, a **plan** (what to transfer) and **progress** (what has
arrived and been verified). A **connection** is one iroh QUIC connection.
A session uses one connection at a time, but many over its life.

- **Starting and resuming.** The client opens a connection, opens a
  two-way **control stream** and sends `Hello`: without a session id to
  start a session, with one to resume it.
- **Stored on both sides.** Both sides keep the plan and the progress in
  their state directory. The daemon keeps a dormant session for a bounded
  time, 7 days by default, and collects it after that.
- **When the connection dies** (iroh reports it closed), the client dials
  again with exponential backoff, 1 to 60 seconds with jitter, until the
  reconnect window has passed: 24 hours by default, set with
  `--reconnect`, where `0` gives up at once as rsync does. On the new
  connection it sends the same session id, and both sides carry on from
  what they stored. Nothing in flight is lost: a chunk is acknowledged
  only after it is written, and the receiver's record of received chunks
  is what drives the resume.
- **When the client process dies,** the session survives. The client
  stores it under a key made from that same tuple of source, destination,
  daemon and flags. A new run of the same command finds the dormant
  session and resumes it by itself, printing `resuming session <id8> from
  <time>`. So Ctrl-C, a crash, a reboot of the laptop or an expired
  reconnect window cost nothing but the restart itself.
- **`--no-resume`**, a flag of irsync's own, forces a fresh plan. Partial
  files are still adopted.
- **Only the starter resumes.** A resumed `Hello` must come from the same
  client `EndpointId` that started the session, or the daemon refuses it.
- **QUIC is set up to ride out short drops:** `max_idle_timeout` is 60
  seconds, against iroh's default of 30, so that a short drop does not
  tear the connection down, and `keep_alive_interval` is 5 seconds.
  iroh's multipath handles changes of path underneath. irsync sees a
  connection close only when every path has been gone for the idle
  timeout.

These calls on the session were made by the design's author, not asked
for by the user, and the design listed them so they could be checked:

- Sessions survive the death of the process, and resume by themselves,
  found by the tuple of source, destination, daemon and flags.
- Partial files are keyed by path and adopted by any session. irsync
  collects its own `.part` files after the dormant timeout.
- The 60-second idle timeout and the 7-day dormant session timeout.
- The 1 Gbit/s target is for direct paths; relays are the fallback.
- Linux and macOS, in both roles (inferred from the APFS mention).
- `prost` as the Rust implementation of protobuf, and length-prefixed
  framing of data chunks.

The same list held calls that other ADRs now carry: lazy hashes with
rsync's quick check first, and hashing new files on the sender to detect
renames, with `--no-rename-detection` to opt out
([ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md)); addressing
by module (`dest:module/path`), a TOML daemon config and XDG config
locations ([ADR-0003](ADR-0003-zero-config-single-config-file.md));
`--numeric-ids` on by default
([ADR-0007](ADR-0007-metadata-and-special-files.md)); BBR congestion
control, 32 parallel streams and a 64 MiB threshold for splitting a file
into ranges ([ADR-0024](ADR-0024-performance-and-durability-defaults.md));
FastCDC with 64 KiB, 256 KiB and 1 MiB
([ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md)); and no
one-time tokens, ever (see "Version two" below).

#### What the code does today

The model stands. These details moved, checked against the code on
2026-12-10:

- **The daemon assigns the session id**, in `HelloAck`. The id is 16
  bytes. A resume names it in the request inside `Hello`
  (`crates/irsync-engine/src/session/engine.rs`).
- **Session state lives in the index** of the root a side works on, one
  SQLite file per root under `state_dir`
  ([ADR-0005](ADR-0005-session-index-and-gc.md)), not in session files of
  its own.
- **The session key** on the client is made from what the command means:
  the daemon's `EndpointId`, both locations, and every flag that changes
  the result. `book/src/explanation/sessions-and-resume.md` lists the
  parts.
- **A partial file's record belongs to the file**, not to the session. A
  later session picks up a `.part` whose record names the same expected
  size and hash, also after `--no-resume`.
- **The reconnect window** is measured from the first dropped connection
  since the session last made progress, not from the start
  ([ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md)). The backoff is
  as designed: 1 second, doubling to 60, plus up to a quarter of jitter
  (`crates/irsync-engine/src/session/reconnect.rs`).
- **The QUIC settings are as designed:** 60 seconds and 5 seconds, in
  `crates/irsync-engine/src/net/endpoint.rs`.
- **The dormant timeout is as designed:** `dormant_session_timeout`, 7
  days. A second limit came later: one client key may leave only
  `max_dormant_sessions_per_key` dormant sessions in an export, 25 by
  default ([#217](https://github.com/irsync-dev/irsync/pull/217)).
- **Two more watchdogs** sit above QUIC's idle timeout: the daemon's
  `idle_timeout` and the client's `--idle-timeout`
  ([ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md)).

### Version two, recorded so that version one does not rule it out

The design wrote down what it expected of version two, and what each
point demanded of version one.

- **SSH spawn mode,** as mosh does: `irsync src user@host:/path` with an
  ordinary SSH host. irsync would log in over SSH and run `irsync daemon
  --ephemeral`. The client would then connect over iroh, and SSH would
  close. The ephemeral daemon would export the one requested path as a
  module, and exit when the session completes or the dormant timeout
  passes.

  The text first had the ephemeral daemon print its `EndpointId` and a
  one-time session token for the client to read over SSH. The design
  dropped the token in the same paragraph: **no one-time token is needed.**
  The client passes its own Ed25519 public key as an argument when it
  starts the ephemeral daemon, and the daemon's in-memory list of
  authorised keys holds exactly that key. Authorisation stays "reject an
  unknown `EndpointId` before any protocol message is read", the same as
  in version one. The author's ruling: no one-time tokens, ever.

  What this asked of version one: the daemon must be startable with a
  complete config given on the command line (identity, one module, one
  authorised key), and the authoriser is a small trait with a file-backed
  and an in-memory implementation.
- **Extended attributes and metadata specific to a file system:** xattrs,
  ACLs, BSD flags, translation between APFS, ext4 and ZFS. What this asked
  of version one: optional fields in the metadata record, which were
  already planned.
- **A daemon index kept current by a watcher**, to skip the walk.
- **Daemon-to-daemon transfers.**
- **Full rsync `--filter` rules, and `-z` with zstd.**

### Left to the builder

The design left these open, on one condition for the protocol: the split
between session and connection must hold. Each line says how it was
settled.

- **Crate layout:** one crate with modules, or a workspace. The design
  suggested a workspace of `irsync-proto` (wire types and chunking, no
  I/O) and `irsync` (everything else). Version one was built that way.
  In December 2026 `irsync` was split into crates with one job each
  ([ADR-0038](ADR-0038-one-job-per-crate.md)).
- **Framing:** the width of the length prefix (a varint or a fixed u32),
  the largest frame on control and data streams, and the chunk payload
  per data frame. Settled as a protobuf varint length, frames of at most
  16 MiB (`MAX_FRAME` in `crates/irsync-engine/src/net/frame.rs`), and
  data in pieces of 64 KiB (`DATA_PIECE` in
  `crates/irsync-proto/src/lib.rs`).
- **The `.proto` files:** one package `irsync.v1`, split by concern, and
  how the generated code is exposed. Settled as
  `crates/irsync-proto/proto/irsync/v1/` with `common.proto`,
  `control.proto`, `data.proto`, `session.proto` and, later,
  `admin.proto`.
- **The index schema,** how it migrates, and where it lives:
  [ADR-0005](ADR-0005-session-index-and-gc.md).
- **Sizing of the walker and hasher thread pools:**
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md).
- **The protocol's state machine and its kinds of error:**
  [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md) and
  `book/src/reference/protocol.md`.
- **Testing.** The author expected at least: in-process tests with two
  endpoints over real iroh connections; fault-injection tests that kill
  the connection mid-transfer and assert a byte-exact resume; property
  tests for chunking and delta reconstruction; and a comparison test that
  runs rsync and irsync on the same tree and compares the results,
  metadata included. See "How we know it works".
- **Progress and the terminal display:**
  [ADR-0004](ADR-0004-cli-output-and-progress.md).

## Consequences

### What gets better

- A dropped connection, a change of network or an outage shorter than
  `--reconnect` needs no human.
- A killed or crashed run costs only the restart. Done files are not sent
  again, and a partly sent file continues from its last verified chunk.
- Nothing has to be opened on either side's network, and no account is
  needed.
- Correctness can be stated as one claim (a completed `-a --delete` sync
  of a source that is not changing is an exact copy) and checked with
  `fileset`.
- Because the protocol does not care which side dialled, a push and a
  pull run the same sender and receiver code.

### What gets worse, or harder

- Both ends must run irsync. It does not talk to an rsync daemon.
- irsync owns a protocol (`crates/irsync-proto/proto/`), stored state
  (sessions, the index, `.part` files) and a daemon. Each must be kept
  correct, secure and, after 1.0, stable.
- The protocol is a public interface. No shortcut through a Rust type's
  layout is allowed, and the chunking parameters cannot change without a
  new protocol version.
- Stored sessions take disk space and need clean-up. Dormant sessions are
  dropped after `dormant_session_timeout` (7 days by default), and a
  client key may leave only `max_dormant_sessions_per_key` of them in an
  export.
- Resume must not change what the user asked for. The session key holds
  every flag that changes the result, so a different command starts a
  fresh session.
- Testing a network that fails on purpose takes its own harnesses: netsim
  on tokio's paused clock, the netstress fault binaries and the stress
  harnesses.

### Risks

- **iroh changes or goes away.** irsync depends on iroh for connecting,
  hole punching, relays and multipath. Kept down by pinning to iroh's
  stable 1.x line, keeping network code in `crates/irsync-engine/src/net/`,
  and letting a user run iroh's relay themselves
  (`book/src/how-to/direct-and-relay.md`), so that a sync need not depend
  on n0's shared relays.
- **A resumed session goes wrong silently.** That would break the
  correctness claim. Kept down by verifying every chunk and every file
  with BLAKE3, by `fileset`, and by the test loops in
  `book/src/explanation/correctness.md`.
- **Stored state is an attack surface.** A client could try to pile up
  sessions or partial files on the daemon. Kept down by the limits above
  and by the threat model in `book/src/explanation/threat-model.md`.

### Version two and the non-goals, as of December 2026

- **SSH spawn mode was not built, and the plan changed.** ssh is used
  once, by `irsync pair`, to install a lasting daemon and exchange keys;
  a sync never starts a daemon over ssh
  ([#277](https://github.com/irsync-dev/irsync/issues/277),
  [#282](https://github.com/irsync-dev/irsync/pull/282),
  [ADR-0011](ADR-0011-pairing-and-first-use-over-ssh.md)). There is no
  `--ephemeral` flag. The ruling against one-time tokens stands: pairing
  passes keys, not tokens. The `Authorizer` trait the design asked for
  exists in `crates/irsync-daemon/src/authz.rs`, with `FileAuthorizer`
  and `MemoryAuthorizer`; the in-memory one serves the tests.
- **Windows is supported**, as client and as daemon, on x86_64 and
  aarch64. The non-goal was lifted in November 2026
  ([#273](https://github.com/irsync-dev/irsync/pull/273),
  [#291](https://github.com/irsync-dev/irsync/pull/291),
  [#373](https://github.com/irsync-dev/irsync/pull/373),
  [#376](https://github.com/irsync-dev/irsync/pull/376),
  [#378](https://github.com/irsync-dev/irsync/pull/378),
  [ADR-0010](ADR-0010-windows-port-and-platform-crate.md)). FreeBSD has a
  build that is started by hand
  ([ADR-0027](ADR-0027-release-flow-and-branches.md)).
- **Extended attributes and ACLs are not copied.** irsync has no `-X`
  or `-A`: the command line rejects them as unknown options, with exit
  code 2. Both are on #24's checklist.
- **No compression.** irsync has no `-z`: the command line rejects it as
  an unknown option.
  [#567](https://github.com/irsync-dev/irsync/issues/567) holds the
  research.
- **No `--filter` rule language.** The four include and exclude flags
  are what there is.
- **No watcher-maintained index and no daemon-to-daemon transfers.**
  Neither has an issue yet.
- **A key of irsync's own is now generated when no other serves.** The
  goal said "nothing new to generate". Today the client uses the
  `id_ed25519` in irsync's config directory when there is one, else
  `~/.ssh/id_ed25519`, and generates a key in the config directory when
  neither exists, so that irsync works with no setup
  ([ADR-0002](ADR-0002-peer-identity-and-grants.md),
  [ADR-0003](ADR-0003-zero-config-single-config-file.md)). The user still
  need not manage it.
- **Other values the author chose have moved.** Owner and group names
  are mapped by default, as rsync does, and `--numeric-ids` is the
  opt-out ([ADR-0007](ADR-0007-metadata-and-special-files.md)). The
  default for `--parallel` is 128 streams, not 32, and `cubic` can be
  chosen in place of BBR
  ([ADR-0024](ADR-0024-performance-and-durability-defaults.md)). Modules
  are called exports
  ([ADR-0003](ADR-0003-zero-config-single-config-file.md)). The FastCDC
  sizes (`CHUNK_PARAMS` in `crates/irsync-proto/src/chunk.rs`) and the
  64 MiB split threshold are unchanged.
- **The pinned versions moved within the constraints.** iroh is at 1.6.
  For a time irsync took iroh from a fork and then from an upstream
  commit ([#168](https://github.com/irsync-dev/irsync/pull/168)); since
  [#521](https://github.com/irsync-dev/irsync/pull/521), which closed
  [#76](https://github.com/irsync-dev/irsync/issues/76), it takes the
  release from crates.io again. `ssh-key` is
  at 0.7 ([#172](https://github.com/irsync-dev/irsync/pull/172),
  [#211](https://github.com/irsync-dev/irsync/issues/211),
  [#562](https://github.com/irsync-dev/irsync/pull/562)). The build
  compiles the `.proto` files with `protox` and `prost-build`
  (`crates/irsync-proto/build.rs`), so `protoc` is needed neither at
  build time nor at run time.

### Open points

- **Relays.** #24 asks that a sync "fall back to a relay rather than
  fail", and the design called relays the fallback. Since
  [#433](https://github.com/irsync-dev/irsync/issues/433)
  ([#436](https://github.com/irsync-dev/irsync/pull/436)), irsync uses
  n0's shared public relays only to help the two sides connect, not to
  carry the data: a sync waits up to `direct_timeout` for a direct path
  and stops if none comes. Carrying data through a relay needs a relay of
  your own or `--relay transfer` (see
  `book/src/how-to/direct-and-relay.md`). So the requirement holds only
  when the user opts in.
  [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md) records
  that choice; whether it is the lasting answer to #24 is open.
  [#458](https://github.com/irsync-dev/irsync/issues/458) asks for a test
  of the fallback.
- **A resume can resend one chunk.**
  [#548](https://github.com/irsync-dev/irsync/issues/548): after a dropped
  connection, the next session sends the last finished chunk of a partial
  file again. The copy is still exact; the design's "nothing in flight is
  lost" is not yet fully true.
- **#24's checklist** is still open: extended attributes, ACLs, a stable
  command line and protocol (1.0), and a public torture test on every
  release.

## Impact

- **Users:** irsync takes rsync's flags where the meaning matches, and
  adds `--reconnect`, `--no-resume`, `--relay` and `--direct-timeout`.
  Both ends need irsync, and the server side needs a daemon.
- **Wire protocol:** a new one, in Protocol Buffers, so other
  implementations can read it. A session id lets a new connection pick up
  a session. `Hello` carries `protocol_version`
  (`PROTOCOL_VERSION` in `crates/irsync-proto/src/lib.rs`).
- **Stored state:** sessions, the index and `.part` files under
  `state_dir`, on both sides (`book/src/reference/files-and-state.md`).
- **Security:** each side is identified by an Ed25519 key, and the daemon
  grants access per key and export. Relays forward encrypted packets and
  cannot read them.
- **Platforms:** Linux and macOS first. Windows followed in November
  2026. Extended attributes and ACLs are still open in #24's checklist.
- **Dependencies:** iroh, tokio, BLAKE3, FastCDC, `ssh-key`, `prost` and
  a local store for the index.
- **Performance:** a rescan after a failure reads only what changed. The
  aim is to fill a 1 Gbit/s link on a direct path and be no slower than
  rsync; this ADR makes no measured claim.
  [ADR-0024](ADR-0024-performance-and-durability-defaults.md) has the
  measurements.
- **Documentation:** `book/src/explanation/sessions-and-resume.md`,
  `book/src/explanation/connections.md`,
  `book/src/explanation/networking.md` and
  `book/src/explanation/correctness.md`.

## Implementation

Built as irsync version one from the design of 2026-10-17, which was
marked approved, with its implementation plan, the same day. Later
designs refined it; the ADRs named under "Out of scope" hold them. The
session code is in `crates/irsync-engine/src/session/`, the network code
in `crates/irsync-engine/src/net/`, and the wire types in
`crates/irsync-proto/`.

### How we know it works

The test in [#24](https://github.com/irsync-dev/irsync/issues/24): two
machines behind different NATs, neither with an open port, a large sync,
and then:

1. switch one side from Wi-Fi to a phone hotspot;
2. pull the connection entirely for a few minutes;
3. suspend the laptop for an hour;
4. kill the process, then run the same command again.

`fileset` reports an exact copy, and no step needed a human except the
deliberate kill. It must pass on Linux, macOS and Windows, with all
metadata intact. Until then, each step is covered on its own, by these
tests. The design asked for four kinds; three exist as asked:

- two endpoints in one process over real iroh connections, in
  `crates/irsync/tests/`;
- connections killed mid-transfer with a byte-exact resume, on tokio's
  paused clock (`crates/irsync/tests/netsim.rs`) and with the real fault
  binaries of `irsync-netstress`
  ([ADR-0025](ADR-0025-network-fault-testing.md));
- rsync and irsync run on the same tree and compared, metadata included
  (`crates/irsync/tests/rsync_compare.rs`);
- the stress loop of `filegen`, `irsync` and `fileset`
  ([ADR-0020](ADR-0020-stress-harness.md)), and the fuzz targets
  ([ADR-0033](ADR-0033-fuzzing-and-static-analysis.md));
- no property tests as such, which the design also asked for, for
  chunking and delta reconstruction. Chunking has fixed-seed tests and a
  golden vector instead (`crates/irsync-proto/tests/chunk.rs`), and the
  `delta` fuzz target checks that a delta decodes back to the bytes it
  was made from (`fuzz/fuzz_targets/delta.rs`).

### When to revisit

- iroh stops being maintained, or changes in a way that breaks resume or
  connecting.
- A user hits a failure that resume cannot cover, so that a restart from
  scratch was the only way out.
- The relay question above is settled differently.
- Someone takes up a version-two item that leans on this model: a daemon
  started for one session, or a transfer between two daemons.

## References

- [#24](https://github.com/irsync-dev/irsync/issues/24): the problem this
  decision answers, and the test for when it is solved.
- [ADR-0012](ADR-0012-resume-reconnect-and-watchdogs.md): the rules of
  resume and reconnect that grew from this model.
- [ADR-0005](ADR-0005-session-index-and-gc.md): where a session is
  stored.
- [ADR-0006](ADR-0006-transfer-protocol-and-hello-options.md): what a
  session transfers, and how.
- [ADR-0009](ADR-0009-discovery-relays-and-isolated-networks.md): how the
  two sides find each other, and the relay choice.
- `docs/PRODUCT.md`: who irsync is for and what it claims.
- `book/src/explanation/sessions-and-resume.md`: how sessions are stored,
  found again and resumed.
- `book/src/explanation/networking.md`: what irsync uses from iroh, and
  the relay choice.
- `book/src/explanation/correctness.md`: the correctness claim and how it
  is checked.
- `book/src/reference/limitations.md`: what irsync does not do today.
- [iroh](https://www.iroh.computer/docs): the networking library.
