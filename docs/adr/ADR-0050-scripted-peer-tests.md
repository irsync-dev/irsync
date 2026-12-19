# ADR-0050: Test each side of the transfer against a scripted peer

- **Status:** Accepted
- **Date:** 2026-12-17
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:tests`, `area:protocol`
- **Issues:** [#805](https://github.com/irsync-dev/irsync/issues/805), part of [#804](https://github.com/irsync-dev/irsync/issues/804)

## Summary

Unit tests inside `irsync-engine` run the real receiver role, and later
the real sender role, over a QUIC connection on netsim's in-memory network whose other end
is driven by the test: it sends exactly the frames and data the test
names, in the order the test names, and checks what comes back. Each
test covers one row of the state tables in the protocol reference
("States" in `book/src/reference/protocol.md`), the crossings first.

## Context

The tests run every role only against irsync's own other role, so they
see only the message orders that peer happens to produce. A coverage
run on 2026-12-17 (for #340) found the code for the protocol's
crossings never run: a chunk list arriving while a file is opening,
finishing or waiting for its verdict; a `NeedChunks` or `MayPlace`
about an older list; leftover events for a finished file; and most
protocol-error refusals. A change to the state handling, such as #806,
could break any of them and still pass every test. Bugs found while
writing the tables need such orders to be shown at all: #811 (a
mismatch about an old list), #823 (a receiver that sends frames out of
order).

What exists today:

- `engine::test_ctx()` (`session/engine.rs`, `#[cfg(test)]`) builds a
  real role context (`Ctx`) over a loopback iroh connection and keeps
  the other end. The sender's unit tests use it to call single methods
  of `SenderRole`; nothing runs a whole role against a peer.
- `engine::run_role` wires a role to its control and listing streams
  (writers, readers, heartbeats) and runs `receiver::run` or
  `sender::run`. Both are private to the `session` module.
- The wire pieces a peer needs are in the crate: the control writer and
  reader (`session/control.rs`), the listing stream
  (`session/listing_stream.rs`), and the data stream framing (one
  `DataStreamHeader`, then `DataChunk` frames, `data_stream.rs`).
- The receiver accepts data streams itself
  (`receiver/file_io.rs`, `accept_streams`) from `ctx.conn`.

## Goals

- A real role, started as `run_role` starts it, facing a peer whose
  every frame, data stream and pause the test chooses.
- Tests read like the state tables: one test per row, named after it,
  the state set up by the script, the event sent, the answer checked.
- Exact orders without sleeps: the script waits for the frame that shows
  the role is in a state before it sends the next event; where only the
  role's own task decides when it leaves a state (opening a `.part`,
  verifying, placing), a test hook holds it there until the script lets
  go.
- Fast enough for the everyday `cargo test` run.
- One connection per test. Rows that need a second connection (a
  dropped connection, a resumed session, a stored plan) stay with the
  existing resume and netsim tests (`crates/irsync/tests/resume.rs`,
  `netsim.rs`); the rig does not store or resume sessions. *(Design
  call.)*

## Non-goals

- The handshake (`Hello`, `HelloAck`) and the connection tables: the
  rig starts after them. The netsim and end-to-end tests keep covering
  those.
- A check that every table row has a test. Names and comments tie them
  together; a tool can come later.
- Fixing the bugs the tests find. A test that shows an open bug (#808 to
  #811, #819 to #821, #823) goes in with that bug's fix, not here.
- A protocol fuzzer. It is a likely next step (generated frame orders
  against the same rig), so the rig keeps sending and receiving frames
  apart from the helpers that build them, but nothing here generates
  orders.

## Anti-goals

- No change to how irsync behaves. Product code changes only in
  visibility (`pub(super)` where the rig needs it) and in test hooks
  behind `feature = "test-hooks"`.
- No test that passes or fails by timing.

## Approaches

1. **Inside the engine, as unit tests (chosen).** A test-only module in
  `irsync-engine` runs `run_role` on `test_ctx()`'s connection and drives
  the other end. Full control and no handshake; it reuses the crate's
  wire code and touches no product behaviour. It tests the role code the
  program runs, without the connection setup in front of it.
2. **Through the daemon, in `crates/irsync/tests`.** One side of a real
  sync swapped for a script. Covers the handshake too, but needs a new
  public hook to swap a side, and timing is harder to pin down behind a
  whole daemon.
3. **Roles independent of QUIC, over in-memory pipes.** Fastest and most
  exact, but a large refactor of how roles reach the connection: the
  start of #806, done without the safety net #805 is for.

Approach 1 was chosen by the maintainer. A protocol-level fuzzer is noted
as a later step on the same rig.

## Decision

### Where

- `crates/irsync-engine/src/session/script.rs`: the rig and the fake
  peers. Tests in `session/script/receiver_file.rs` and, later,
  `session/script/sender_file.rs` and `session/script/session_end.rs`,
  one file per state table. No `mod.rs` (the repository's rule).
- The module is `#[cfg(all(test, feature = "test-hooks", feature = "netsim"))]`,
  so it runs in the everyday `cargo test --workspace --all-features` and in
  `tools/ci.sh check`, and compiles away elsewhere. A bare
  `cargo test -p irsync-engine` skips it.
- `engine::run_role` and what the rig needs of `test_ctx()` become
  `pub(super)`. `test_ctx()` gains a variant that takes the role's
  options and hooks, a root to seed files into, and the network to build
  the two endpoints on.

### The rig

- Builds the context with `test_ctx`, opens the control and listing
  streams from the peer's end (the role does not care which side opened
  them), and spawns `run_role` for the role under test. The test holds
  the role's `JoinHandle` and reads its `Outcome` at the end.
- The two endpoints are built on netsim's in-memory network (the
  `Switchboard`, `WireChoice::Memory`, profile `test-wan`), not on UDP
  sockets, and the rig runs on tokio's paused clock, as `with_netsim`
  does (it works with the pinned iroh fork, see iroh#4676). Nothing then
  waits on the operating system's network, so the clock moves only from
  one timer to the next, and rows with long timers (10 s to finish
  placing, the waits at a session's end) take no real time. The walk's
  threads hold the clock as under `with_netsim`
  (`scan::clock_hold`). *(Design call.)*
- The clock still moves on while the role's disk work runs on blocking
  threads (opening, writing, hashing). That changes no file's state: the
  clock only reaches the next timer, and the role's timers that can fire
  meanwhile (heartbeats, the periodic save of progress) are not part of a
  file's states. But a bound on the paused clock could expire during such
  work, so the rig's own bounds count real time: every wait of the rig
  gives up after 5 s of real time, so a role that never answers fails the
  test instead of hanging it. *(Design call.)*
- `part_file`'s wait for a busy `.part` (60 s) is counted on the
  system clock, not tokio's; a test hook shortens it for its row.
  *(Design call.)*

### The fake sender (for the receiver's tests)

- `listing(entries)` and `end_listing()` write listing frames.
- `send(msg)` writes one `SenderFrame`.
- `recv()` returns the next `ReceiverFrame` message, skipping
  heartbeats; an `expect_msg!` macro matches one variant and returns it, or
  fails with what came instead. `quiet(d)` checks that nothing comes
  for a while.
- `chunk_list(file_id, rel)` builds a real `ChunkListStart` (and
  any `ChunkListMore`) for the source file `rel` with the crate's own chunker and hashes, so a
  test can then spoil exactly one field.
- `data(file_id, list, chunks)` opens a data stream and sends those
  chunks' bytes; variants send a chunk short (`data_short`), wrong
  bytes (`data_wrong`), or the rest of a chunk sent short
  (`data_from`).
- `files` in the test's temporary source folder give the content; the
  receiver's root is the destination.

### The fake receiver (for the sender's tests, second)

- The mirror: reads the listing, sends `PlanItem`, `NeedChunks`,
  `ChunkBasis`, `MayPlace`, `FileAck`, `SessionDone`; accepts data
  streams and decodes their chunks; `recv()` and `expect_sent!` over
  `SenderFrame`.

### Holding a role in a state

Where a state lasts only as long as the role's own work (Opening,
Verifying, Placing on the receiver; Hashing and Checking on the
sender), the rig uses a test hook that parks that work on a gate the
script opens. Existing hooks are used where they fit
(`before_identical_check`); new ones follow the same pattern in
`session/hooks.rs`.
`slow_finalize` is a delay, not a gate, so the rig does not use it; a
gate hook takes its place in these tests. Rows that need a step to fail
(a write, a rename, `--fsync`, an unreadable source) get hooks that make
that step return an error; like the gates, they are test hooks only.
*(Design call.)*

### Order of work

1. The rig, the fake sender, and the receiver's file table (`A file on
  the receiver`), crossings and stale events first.
2. The fake receiver and the sender's file table.
3. The end of a session on both sides (`--paranoid` re-check, `-H` link
  check, `SessionDone`), where the tables call for it, including the
  sender's `-H` and `--paranoid` refusals that #805 lists.

Each step is its own pull request. #805 is done after step 3 (the
maintainer kept the end of the session in #805).

### Done when

- Every row of the two file tables, and the rows of the session tables
  for the re-check and the link check, has a test, except rows that need a
  second connection (covered by the resume and netsim tests) and rows
  whose right behaviour waits on an open bug. Those rows get the issue
  number in brackets at the end of their "It does" cell in
  `protocol.md`, such as `[#811]`, in the same pull request; the test
  comes with the bug's fix. No test is marked `#[ignore]` and none
  asserts behaviour a bug issue calls wrong. *(Design call.)*
- A coverage run (`tools/ci.sh coverage`) runs the lines #805 lists,
  except those that belong to an open bug.
- The new tests add little to the everyday run (a few seconds).

## Consequences

- The crossings and the protocol-error refusals are under test, which is
  what #806's refactor needs before it starts, and what #811 and #823
  need to show their bugs.
- The tests know frame-level details, so a change to the protocol changes
  them too. That is intended: they are the protocol's tests.
- `run_role` and `test_ctx` widen to `pub(super)`, and a few test hooks
  are added.
- A fuzzer can later drive the same rig with generated orders.

## Left to the builder

- The exact helper names and the shape of the `expect_msg!` and
  `expect_sent!` macros.
- Which test hooks to add, as long as they gate work rather than delay it.
- How to split a row that behaves differently for `WHOLE`, `DELTA` and
  `APPEND` into tests.
