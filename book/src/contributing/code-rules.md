# Rules across the code

These rules hold in every crate of the `irsync` program. Most of them have
a test or a lint that enforces them; where one has, this page names it.

## Async and blocking work

irsync runs on tokio. The command line starts the runtime; the client,
the daemon and the engine are async code below it.

- **Blocking work stays off the async threads.** Reading a file, a
  directory or the index blocks, so it runs in `spawn_blocking`. The
  session has a small helper for that, `blocking`, in
  [`session/engine.rs`](../../../crates/irsync-engine/src/session/engine.rs).
- **Long-lived blocking work gets a thread of its own.** A walk and its
  listing loop wait on bounded channels for as long as the walk takes. On
  tokio's blocking pool, the walks of many sessions at once took every
  thread, the per-file calls that would have drained their channels queued
  behind them, and the daemon hung. Such work starts with `spawn_thread`
  in [`scan.rs`](../../../crates/irsync-engine/src/scan.rs) instead.
  [`blocking_pool.rs`](../../../crates/irsync/tests/blocking_pool.rs)
  runs 256 pulls at once to keep it that way.
- **Every queue has a bound.** A slow link, disk or planner makes the other
  side wait; it never makes this side buffer without limit. A peer that
  breaks a limit of the protocol fails its session with an `Error` frame.
  The bounds are in [`session/limits.rs`](../../../crates/irsync-engine/src/session/limits.rs)
  ([ADR-0013](../../../docs/adr/ADR-0013-bounded-queues-and-peer-limits.md)).
- **State machines do no I/O.** The machines of a transfer are `step`
  functions that take a state, an event and the time, and return what to
  do. They read no file, network or clock, and draw no random numbers, so
  a test can drive them row by row
  ([ADR-0062](../../../docs/adr/ADR-0062-state-machines-as-step-functions.md)).

## Errors

- **Inside the code,** errors travel as `anyhow::Error`, with context
  added where it helps the person who reads the message. A function whose
  caller has to tell its failures apart returns an error type of its own,
  made with `thiserror`, such as `ConfigError` or `ManageError`.
- **From the system,** errors are read by meaning, through the platform
  crate's `Cause`, never by error number. See
  [The platform crate](platform.md#what-is-in-it).
- **One file failing does not fail the sync.** The session reports it and
  goes on with the rest, and the command exits 23, as rsync does. A
  session fails as a whole only for what stops it: a refused key, a broken
  protocol, a connection that does not come back in time.
- **Exit codes and messages for a person** are `irsync-cli`'s job. The
  crates below it return what happened. The codes are in
  [Command line: Exit codes](../reference/command-line.md#exit-codes).

## State on disk

What irsync keeps outside the trees it syncs is listed in
[Files and state](../reference/files-and-state.md). When you add to it:

- **A file is written whole or not at all.** A received file goes into a
  `.part` file next to its name and is renamed over it only once its hash
  is right ([`part_file.rs`](../../../crates/irsync-engine/src/part_file.rs)).
  Write irsync's own files the same way: to a new file, then rename.
- **The index is the one database.** Each side keeps one SQLite index per
  root, with a transaction around every write of more than one statement.
  Whatever it caches, such as a file's hash, is checked against the file's
  stat before use, and nothing breaks when it is gone
  ([ADR-0005](../../../docs/adr/ADR-0005-session-index-and-gc.md)).
- **Leftovers are collected.** A new kind of leftover state needs a rule
  in [`gc.rs`](../../../crates/irsync-engine/src/gc.rs), or it stays on
  disk for ever.
- **Private things are private.** New keys and a new config file are
  written for their owner only, and so are the folders irsync keeps its
  state in ([`fs/private.rs`](../../../crates/irsync-engine/src/fs/private.rs)).
  irsync refuses a key or config file that others can read or write
  ([File permissions](../reference/configuration.md#file-permissions)).

## The protocol crate

Everything the two ends say to each other is a protobuf message defined in
[`crates/irsync-proto/proto/`](../../../crates/irsync-proto/proto), and
nothing else goes on the wire. The engine's
[`net/frame.rs`](../../../crates/irsync-engine/src/net/frame.rs) writes
each message after its length. The sessions stored in the index are
protobuf messages too (`irsync.index.v1`), and so is the config file
while a management command edits it.

- A change to a message on the wire bumps `PROTOCOL_VERSION` in the same
  change, unless it only adds a field an older peer can ignore.
  [Protocol](../reference/protocol.md) has the rule, and describes every
  message: update it with the `.proto` file.
- Code that needs to know what a message means goes in the engine, not in
  `irsync-proto`. The protocol crate holds the messages, and the
  content-defined chunking that both ends must do the same way.
- A daemon reads nothing from a peer before it has checked the peer's key,
  and treats every message as coming from someone who may lie
  ([Threat model](../explanation/threat-model.md)).

## Code layout

- **No new `mod.rs`.** A module `foo` lives in `foo.rs`, next to the
  `foo/` folder for its children. clippy's `mod_module_files` lint and
  [`module_file_rule.rs`](../../../crates/irsync/tests/module_file_rule.rs)
  refuse any other. The one exception is a crate's `tests/common/mod.rs`:
  a `tests/common.rs` would build as a test of its own.
- **No `setup`, `update`, `install` or `patch` in the name of a test
  file, binary or crate.** Windows takes a program with such a name for an
  installer and will not start it without admin rights, so the test run
  stops for a developer on Windows. CI's runners have admin rights and do
  not see it.
  [`program_name_rule.rs`](../../../crates/irsync/tests/program_name_rule.rs)
  refuses such a name on every system. The tests of `irsync setup` and
  `irsync update` are in `set_up_e2e.rs` and `upgrade_e2e.rs` for that
  reason.
- **Every file says what it is for** in a `//!` comment at its top.
- **No `unsafe` outside the platform crate.** Each crate's `lib.rs`
  denies it. The one exception is a single SQLite call for tests in the
  engine's `index.rs`. Every `unsafe` block has a `// SAFETY:` comment;
  clippy refuses one without.
- **No system calls outside the platform crate.** See
  [The platform crate](platform.md#the-rule).

## Tests

[Testing](testing.md) says which test fits which change. Two rules hold
for all of them:

- The tests of the program are in [`crates/irsync/tests`](../../../crates/irsync/tests),
  and name the crates they test directly (`irsync_engine::…`).
- A test starts the `irsync` binary only through `tests/common/bin.rs`,
  which points the home, config and state folders at a temporary
  directory. [`home_rule.rs`](../../../crates/irsync/tests/home_rule.rs)
  fails a test that builds its own command, so no test can touch your real
  config or keys.
