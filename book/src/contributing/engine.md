# Inside the engine

`irsync-engine` holds the sync: everything both ends do once a
connection is up, and the config both read. The client and daemon crates
start it; the command line drives them. This page goes through its
modules in the order a sync uses them. The source is in
[`crates/irsync-engine/src`](../../../crates/irsync-engine/src); each
file starts with a comment that says what it is for.

## Sessions

A sync is a session, and a session outlives its connections
([Sessions and resume](../explanation/sessions-and-resume.md)). The
`session/` folder holds it:

- [`engine.rs`](../../../crates/irsync-engine/src/session/engine.rs): the
  entry points of both ends. The client opens the control stream and says
  `Hello`; the daemon answers; then each side streams its listing.
- [`control.rs`](../../../crates/irsync-engine/src/session/control.rs):
  the control stream's reader and writer tasks, the listing producer, and
  saving the session so it can resume.
- [`sender.rs`](../../../crates/irsync-engine/src/session/sender.rs) and
  [`receiver.rs`](../../../crates/irsync-engine/src/session/receiver.rs):
  the two roles. Either end can be either role: a push makes the client the
  sender, a pull the receiver.
- [`receiver/planner.rs`](../../../crates/irsync-engine/src/session/receiver/planner.rs):
  joins the sender's listing with the receiver's own, path by path, in
  order, and decides what each path needs, as rsync's generator does.
- [`reconnect.rs`](../../../crates/irsync-engine/src/session/reconnect.rs):
  the client's loop that dials again after a drop and resumes the same
  session.
- `machine/` folders under `sender/`, `receiver/` and `reconnect/`:
  the state machines. Each is a `step` function that takes a state, one
  event and the time, and returns what to do. It reads no file, network or
  clock. [Protocol: States](../reference/protocol.md#states) has their
  tables; [ADR-0062](../../../docs/adr/ADR-0062-state-machines-as-step-functions.md)
  says why they are built that way.
- [`limits.rs`](../../../crates/irsync-engine/src/session/limits.rs) and
  [`listing_stream.rs`](../../../crates/irsync-engine/src/session/listing_stream.rs):
  the bounds on every queue, and the stream of its own that keeps a slow
  listing from stalling the control stream
  ([ADR-0013](../../../docs/adr/ADR-0013-bounded-queues-and-peer-limits.md)).
- [`family.rs`](../../../crates/irsync-engine/src/session/family.rs):
  what a session does when one side runs Unix and the other Windows. Both
  state their kind in the handshake, and every caller asks these rules
  instead of testing the platform itself.
- [`script.rs`](../../../crates/irsync-engine/src/session/script.rs): a
  real role against a peer whose every frame a test chooses
  ([ADR-0050](../../../docs/adr/ADR-0050-scripted-peer-tests.md)).

## The transfer

[The transfer algorithm](../explanation/transfer-algorithm.md) and
[Receiving a changed file](../explanation/receiving-a-changed-file.md)
explain these at work.

- [`scan.rs`](../../../crates/irsync-engine/src/scan.rs): walks a tree
  in parallel and streams its entries in path order.
- [`plan.rs`](../../../crates/irsync-engine/src/plan.rs): the decisions
  per path, as pure functions the planner calls.
- [`filter.rs`](../../../crates/irsync-engine/src/filter.rs): `--exclude`
  and `--include`, on top of `irsync-glob`.
- [`hasher.rs`](../../../crates/irsync-engine/src/hasher.rs): the quick
  check, and hashing a file unless the index already has its hash.
- [`delta.rs`](../../../crates/irsync-engine/src/delta.rs): rsync's block
  matching, run inside one chunk against the old file.
- [`data_stream.rs`](../../../crates/irsync-engine/src/data_stream.rs):
  sends the chunks a receiver asked for over parallel QUIC streams.
- [`part_file.rs`](../../../crates/irsync-engine/src/part_file.rs): writes
  verified chunks into a `.part` file and renames it over the real name
  only once the whole file's hash is right.
- [`tree_hash.rs`](../../../crates/irsync-engine/src/tree_hash.rs): that
  whole-file hash, computed from the chunks in any order, without reading
  the file back.
- [`delete.rs`](../../../crates/irsync-engine/src/delete.rs): the
  `--delete` pass, with its guards
  ([ADR-0008](../../../docs/adr/ADR-0008-deletion-during-transfer.md)).

## Files on disk

- [`fs/`](../../../crates/irsync-engine/src/fs): reading and applying
  metadata (`meta.rs`), walking a path below a root without following
  links (`safe.rs`), retrying errors that pass (`transient.rs`), and the
  folders that hold irsync's own state (`private.rs`). They sit on the
  platform crate's `Dir`; see [The platform crate](platform.md).
- [`index.rs`](../../../crates/irsync-engine/src/index.rs): the SQLite
  index each side keeps per root: file stats and hashes, the progress of
  `.part` files, and stored sessions
  ([ADR-0005](../../../docs/adr/ADR-0005-session-index-and-gc.md)).
- [`gc.rs`](../../../crates/irsync-engine/src/gc.rs): removes leftover
  `.part` files, stale rows and old sessions.
- [`warm.rs`](../../../crates/irsync-engine/src/warm.rs): fills the index
  for a destination irsync did not make, so its files can be reused.

## The network

[Networking](../explanation/networking.md) explains the layers. In the
code, `net/` holds:

- [`endpoint.rs`](../../../crates/irsync-engine/src/net/endpoint.rs): the
  iroh endpoint both ends use.
- [`frame.rs`](../../../crates/irsync-engine/src/net/frame.rs): the
  framing. Each frame is a length, then a message from `irsync-proto`.
  Nothing else goes on the wire.
- [`relay_guard.rs`](../../../crates/irsync-engine/src/net/relay_guard.rs):
  keeps a sync off n0's public relays unless the user allowed it.
- [`answer.rs`](../../../crates/irsync-engine/src/net/answer.rs): closes
  a connection only once the client has read the last answer.
- [`tap.rs`](../../../crates/irsync-engine/src/net/tap.rs): watches
  frames for the message trace and the capture file
  ([Trace and capture the protocol](protocol-debugging.md)).
- [`netsim.rs`](../../../crates/irsync-engine/src/net/netsim.rs): the
  fault-injecting network for tests, built only with the `netsim` feature
  ([ADR-0025](../../../docs/adr/ADR-0025-network-fault-testing.md)).

## Config, keys and management

- [`config/`](../../../crates/irsync-engine/src/config): reads and writes
  `irsync.toml`, keeping its comments, into the types the rest of the
  code uses ([Configuration](../reference/configuration.md)).
- [`manage/`](../../../crates/irsync-engine/src/manage.rs): the editing
  layer the management commands share: loading the file into its message,
  locking it, and saving it back. The commands themselves are in
  `irsync-daemon`'s `manage/`.
- [`identity.rs`](../../../crates/irsync-engine/src/identity.rs): an
  endpoint's key, kept in an OpenSSH key file.
- [`options.rs`](../../../crates/irsync-engine/src/options.rs) and
  [`location.rs`](../../../crates/irsync-engine/src/location.rs): what a
  sync is asked to do, and its operands, as the engine reads them. The
  command line fills them in.

## Telemetry

[`telemetry/`](../../../crates/irsync-engine/src/telemetry.rs) adds what
only the engine can see to `irsync-telemetry`'s meters: the QUIC path
sampler and the trace context a session carries in its hello. Where the
numbers go is `irsync-telemetry-sinks`' job
([Watch a transfer with telemetry](../how-to/telemetry.md)).
