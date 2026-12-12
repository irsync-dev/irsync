# ADR-0038: Split crates/irsync into crates with one job each

- **Status:** Accepted
- **Date:** 2026-12-02
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync`, `irsync-engine`, `irsync-client`, `irsync-daemon`, `irsync-cli`, `irsync-tui`, `irsync-multicall`, `irsync-platform`, `irsync-proto`, `irsync-telemetry`, `irsync-telemetry-sinks`, `irsync-glob`, `area:client`, `area:daemon`, `area:protocol`, `rust`
- **Issues:** [#463](https://github.com/irsync-dev/irsync/issues/463), [#365](https://github.com/irsync-dev/irsync/issues/365), [#478](https://github.com/irsync-dev/irsync/issues/478), [#490](https://github.com/irsync-dev/irsync/issues/490), [#344](https://github.com/irsync-dev/irsync/issues/344), [#311](https://github.com/irsync-dev/irsync/issues/311), [#358](https://github.com/irsync-dev/irsync/issues/358), [#540](https://github.com/irsync-dev/irsync/issues/540), [#549](https://github.com/irsync-dev/irsync/issues/549), [#466](https://github.com/irsync-dev/irsync/issues/466), [#467](https://github.com/irsync-dev/irsync/issues/467), [#479](https://github.com/irsync-dev/irsync/issues/479)
- **Pull requests:** [#46](https://github.com/irsync-dev/irsync/pull/46), [#464](https://github.com/irsync-dev/irsync/pull/464), [#465](https://github.com/irsync-dev/irsync/pull/465), [#469](https://github.com/irsync-dev/irsync/pull/469), [#471](https://github.com/irsync-dev/irsync/pull/471), [#474](https://github.com/irsync-dev/irsync/pull/474), [#477](https://github.com/irsync-dev/irsync/pull/477), [#482](https://github.com/irsync-dev/irsync/pull/482), [#497](https://github.com/irsync-dev/irsync/pull/497), [#563](https://github.com/irsync-dev/irsync/pull/563)
- **Supersedes:** none

This ADR is written after the fact. Its source is one design
specification of 2026-12-02
(`docs/superpowers/specs/2026-12-02-crate-split-design.md`, which no
longer exists), together with issue [#463](https://github.com/irsync-dev/irsync/issues/463), the pull requests that
carried the split out, and the code as it stands. It covers the layout of
the workspace: which crates irsync is made of, what each one is for, and
which may use which. Where the code ended up different from the design,
the text says so, and says what is true today.

## Summary

`crates/irsync` held the whole program in one crate. We split it into
eight crates with one job each, stacked so that each uses only crates
below it: platform, telemetry (recording), engine, telemetry sinks,
client, daemon, command line, and the `irsync` binary on top. The main
reason: a full-screen TUI, and later a mobile app, must be able to link
the engine without a command-line parser, OpenTelemetry or an HTTP
server. The split was a move, not a rewrite: nothing a user runs changed.

## Context

On 2026-12-02, `crates/irsync` held everything: the sync engine, the
daemon, the client, the command line and observability, in about 56,000
lines. Other parts of the workspace were already crates of their own
(`irsync-proto`, `irsync-glob` since [#46](https://github.com/irsync-dev/irsync/pull/46), `pbcap`, `pbwalk`,
`fileset`, `filegen` and the stress harnesses).

The full-screen TUI planned in [#365](https://github.com/irsync-dev/irsync/issues/365) needs a clean way to start and
drive the engine as a client. A mobile app will need the same later
([#540](https://github.com/irsync-dev/irsync/issues/540) collects what the mobile apps need). The discussion of
[#365](https://github.com/irsync-dev/irsync/issues/365) on 2026-12-01 and 02 decided that the engine becomes a crate
before the TUI is built, and [#463](https://github.com/irsync-dev/irsync/issues/463) was filed as the follow-up.
[#365](https://github.com/irsync-dev/irsync/issues/365) waits for it.

What was known when the design was written:

- The user-interface side barely reached into the engine. But several
  links pointed the wrong way: lower code that used higher code. They
  were found by listing every `crate::X` reference and checking it
  against the planned layout (see "Links cut" below).
- `platform/` was not at the bottom. `clone.rs` (reflink clones for
  `--paranoid`) was feature logic built on `RelPath`, `fs::safe`,
  `fs::meta` and `hasher::Freshness`, while `fs/` itself called
  `platform` in about fifteen places. `RelPath` and `wtf8` are how
  `platform` names paths.
- `telemetry/` used `net` and `config`, so it could not sit under the
  engine as it was.
- `config/`, `identity` and `location` are used by the client, the
  daemon and `net` alike.
- `crates/irsync/tests` held 96 integration tests, with about 1,400
  lines of shared helpers in `tests/common` that span every layer.
- 235 items were `pub(crate)`.
- Only `irsync` (it read files from outside its directory) and
  `multicall` said `publish = false`.

### Requirements

- Must: the crates below, each depending only on crates under it, with
  the wrong-way links cut.
- Must: `irsync` builds, behaves and tests exactly as before, on every
  platform CI covers. No change anyone running irsync can notice:
  output, exit codes, config, protocol, file layout on disk, the
  binary's name, or its size beyond noise.
- Must: no test weakened or dropped to make the move easier. Every test
  that ran before runs after, on the same platforms.
- Must: no crate that compiles only together with one above it (a cycle
  hidden behind features).
- Must: a build without `otel` links no OpenTelemetry, and
  `--no-default-features` on `irsync` still builds without it.
- Must: done in a few pull requests, each passing all of `tools/ci.sh`
  and `tools/ci.sh typecheck`.
- Should: every crate can be published to crates.io.

### Out of scope

- A narrow, designed public API. Each crate keeps the `pub` items the
  code had. The API a user interface uses (commands in, a state model
  and live metrics out) is designed with [#365](https://github.com/irsync-dev/irsync/issues/365), starting with
  `irsync-client`.
- Actually publishing to crates.io. The split makes every crate
  publishable; when and how to publish is decided with the release
  process ([ADR-0027](ADR-0027-release-flow-and-branches.md)).
- The TUI itself ([#365](https://github.com/irsync-dev/irsync/issues/365)). What the command line prints today is in
  [ADR-0004](ADR-0004-cli-output-and-progress.md).
- The web interface ([#358](https://github.com/irsync-dev/irsync/issues/358)). [#463](https://github.com/irsync-dev/irsync/issues/463) decided that it runs in
  another process, over the admin API
  ([ADR-0037](ADR-0037-admin-service.md)), and is not a user of these
  crates.
- The rule that only the platform layer calls the operating system, and
  the Windows port: [ADR-0010](ADR-0010-windows-port-and-platform-crate.md).
  This ADR records only how the platform code became a crate.
- What telemetry records and where it goes:
  [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md).
- Renaming the `mod.rs` files ([#344](https://github.com/irsync-dev/irsync/issues/344)) and keeping `fileset`
  independent of irsync's code ([#311](https://github.com/irsync-dev/irsync/issues/311)); see "Neighbouring issues".

## Options considered

The approach was decided in the discussion of [#365](https://github.com/irsync-dev/irsync/issues/365) on 2026-12-01
and 02. The design recorded three choices. It gave no costs to build or
to reverse for the options that lost.

### Option 1: An engine crate first, then the TUI (picked)

Move the engine into a crate of its own, and build the TUI on it
afterwards.

- **Good:** it settles the boundary before anything is built on it.
- **Bad:** the TUI waits for the split.

### Option 2: A seam module inside `crates/irsync` first

Keep one crate, and give the TUI a module to talk to.

- **Good:** not recorded at the time.
- **Bad:** the boundary is not settled before the TUI is built on it.

### Option 3: The TUI straight on the event bus

Build the TUI on the engine's events as they were, with no new boundary.

- **Good:** not recorded at the time.
- **Bad:** as option 2.

### How to cut the engine: one engine crate, or client and daemon apart

- **Everything except the user interface in one engine crate**
  (rejected): simpler, but the server and the client would stay in one
  crate.
- **Client and daemon as crates above the engine** (picked).

### Telemetry: one crate, or recording and output apart

Picked: recording and output apart. `irsync-telemetry` only records.
`irsync-telemetry-sinks` (logging setup and every exporter) sits above
the engine, so a mobile app links no exporters. The names: "telemetry"
rather than "metrics", because the crates cover logs and traces too
(the title of [#463](https://github.com/irsync-dev/irsync/issues/463) still says "metrics"); "sinks" because that is
the word `telemetry/init.rs` already used. No other option was
recorded.

## Decision

We will split `crates/irsync` into crates with one job each, as a move
and not a rewrite. Behaviour, the protocol, the config file and the
command line stay exactly as they were.

### The crates

Top to bottom. Each uses only crates further down.

| Crate | Job | Uses |
| --- | --- | --- |
| `irsync` | the `irsync` binary: a `main.rs` that calls `irsync_cli::main()`; home of the integration tests | cli (and, for its tests, every crate below) |
| `irsync-cli` | library: arguments, plain output, `-P`, `irsync pair`, `main()` | client, daemon, telemetry-sinks, engine, telemetry, platform |
| `irsync-tui` | the ratatui screen; an empty crate until [#365](https://github.com/irsync-dev/irsync/issues/365) fills it | nothing yet; client from [#365](https://github.com/irsync-dev/irsync/issues/365) on |
| `irsync-client` | start the engine as a client | engine, telemetry, platform |
| `irsync-daemon` | start the engine as a server; server-side admin | engine, telemetry, platform |
| `irsync-telemetry-sinks` | logging setup, Prometheus, OpenTelemetry, flame graphs | engine (settings types), telemetry |
| `irsync-engine` | sessions, network, planning, files, config | telemetry, platform |
| `irsync-telemetry` | recording: meters, timings, labels, process usage | platform |
| `irsync-platform` | every call into the operating system | none of ours |

The other workspace crates (`irsync-proto`, `irsync-glob`, `pbcap` and
the rest) stay where they are, and whichever new crate needs them uses
them.

The table is the design's. In the manifests today, `irsync-client` and
`irsync-daemon` list only `irsync-engine` and `irsync-proto` of our
crates, and reach `platform` and `side` through the engine's
re-exports. Neither depends on the other. `irsync-telemetry-sinks`
lists only `irsync-engine`, and reaches the recording crate through
the engine's `telemetry` module. `irsync-cli` also uses
`irsync-man` and `irsync-proto`. The `irsync` package lists all seven
library crates as dependencies, so that it can pass features on to them.

The first table, in [#463](https://github.com/irsync-dev/irsync/issues/463), placed some code differently: `ssh/` and
`resolve` in the client, and all of `manage/` and `gc` in the daemon.
The design moved them by the rule in the next section.

### `crates/irsync` stays as the binary's package (decided 2026-12-02)

`crates/irsync` stays, as the package that builds the binary `irsync`.
Its `main.rs` calls `irsync_cli::main()` and does nothing else. So the
package name, the binary, packaging and the release build keep working
as they were. [#463](https://github.com/irsync-dev/irsync/issues/463) had first named `irsync-cli` as the program
itself. Since [#477](https://github.com/irsync-dev/irsync/pull/477) the package has no library any more, and its
tests name the crates directly (`irsync_engine::…`, `irsync_cli::…`).

### Where the code goes

The rule: a file goes to the lowest crate that has everything it needs.
Server-only code goes to `irsync-daemon` even when it could sit lower.
Files the table does not name follow the rule.

| Was in `crates/irsync/src` | Went to |
| --- | --- |
| `platform/` | `irsync-platform`, see "The platform crate" |
| `telemetry/`: `meter`, `timing`, `process`, `publish`, the phase histogram; `side.rs` | `irsync-telemetry` |
| `telemetry/sampler.rs` (reads a live iroh connection) | `irsync-engine` |
| `telemetry/`: `init`, `http`, `flame`, `otel`, `otel_bridge`, `one_line` | `irsync-telemetry-sinks` |
| `session/`, `net/`, `plan`, `delta`, `hasher`, `index`, `scan`, `fs/`, `part_file`, `data_stream`, `delete`, `filter`, `signature`, `tree_hash`, `wtf8`, `location`, `options`, `file_report`, `warm`, `gc`, `config/`, `identity`, `build_info` | `irsync-engine` |
| `manage/`: loading and saving the config message, `servers`, `show` | `irsync-engine`, next to `config/` |
| `client/`; the server lookup in `ssh/pair.rs` that `client/connect.rs` uses | `irsync-client` |
| `daemon/`, `daemon.rs`, `authz`, `resolve`, `autoexport`, `daemon_lock`, `daemon_addr`; `manage/`: `admin`, `clients`, `exports`, `grants`, `config` | `irsync-daemon` |
| `ssh/` (`irsync pair` and `irsync ssh-setup`: needs client and daemon), `cli/`, `program/`, `program.rs` | `irsync-cli` |
| `main.rs` | stays in `irsync` |

The table is the design's, and its engine row names `wtf8`. In the
code, `wtf8` and `fs::paths` are in `irsync-platform`
(`crates/irsync-platform/src/wtf8.rs`, `paths.rs`), as "The platform
crate" below decided; the engine re-exports both.

### Links cut

Each link that pointed the wrong way, and how it was cut. "My call"
marks a choice the author of the design made alone; the others were
decided in discussion.

| Link | Cut |
| --- | --- |
| `platform/{unix,windows}/clone.rs` use `fs::paths::RelPath`, `fs::safe`, `fs::meta`, `hasher::Freshness`; `platform/windows` uses `wtf8` | see "The platform crate" |
| `telemetry` uses `side::Side` everywhere | `Side` moves into `irsync-telemetry`; the engine re-exports it |
| `telemetry/publish.rs` reads `net::frame::piece_pool_use()` | turned around: the engine hands the numbers to `irsync-telemetry` once a second, as it does for its other meters |
| `session/engine.rs` calls `telemetry::inject` (client hello) and `telemetry::set_parent` (daemon), which use `otel.rs` with `otel` on and empty stand-ins with it off | the engine keeps its own `otel` feature with these two functions and their stand-ins; the rest of `otel.rs` goes to the sinks. A build without `otel` links no OpenTelemetry (decided 2026-12-02) |
| `telemetry/init.rs`, `otel.rs` use `config::settings` | fine: they go to `irsync-telemetry-sinks`, above the engine |
| `gc.rs` uses `resolve::parts_of` | `parts_of` (a path helper) moves to the engine; `resolve` uses it from there |
| `client` uses `gc::gc_if_due` | fine once `gc` is in the engine |
| `client/connect.rs` uses `ssh::pair::saved_by_ssh` | that lookup moves to `irsync-client` |
| `ssh/setup.rs`, `ssh/onboard.rs` use `manage`, `authz`, `daemon_lock`, `daemon_addr` | fine: `ssh/` goes to `irsync-cli` |
| `config/paths.rs` tests use `manage::lock_config`, `daemon_lock::acquire` | those tests move to `irsync-daemon` |
| `session/key.rs` and `client/connect.rs` tests parse a command line with `cli::Args` | they move to `crates/irsync/tests` (my call) |
| `options.rs` doc comment names `crate::cli` | reworded |
| `cli` defines `SyncOptions::from_args(&Args)`, a method on an engine type | becomes a trait, `FromArgs`, in `irsync-cli`, implemented for `SyncOptions`; callers import the trait and keep their calls (my call) |
| `hasher.rs` defines `Freshness::of(&ScanItem)`; `Freshness` moves down | becomes a free function in the engine, `hasher::freshness_of` (my call) |
| `clone.rs` calls `scan::is_clone_dir` | it moves down with `clone.rs` (it only checks a name prefix); the engine re-exports it |
| `telemetry/process.rs` uses `platform::FD_COUNT`, `FdCount`, `process_usage()` | fine: `irsync-telemetry` may use `irsync-platform`, the only crate below it (my call) |

What the pull requests did where the design left room, or differently:

- `parts_of` and `split_path` went to a new engine module,
  `crates/irsync-engine/src/path_parts.rs`. The design had offered
  `location` or `fs::paths`. But `fs::paths` lives in
  `irsync-platform` since step 1, and `location` is about parsing
  operands, so neither fit ([#469](https://github.com/irsync-dev/irsync/pull/469)).
- Saving the config (engine) canonicalizes grants, so
  `grants::canonicalize` moved down into the engine's `manage`, next
  to the config lock ([#469](https://github.com/irsync-dev/irsync/pull/469)). The design had not listed this link.
- The trace context was split out of the OTLP exporter into
  `crates/irsync-engine/src/telemetry/trace_context.rs` ([#469](https://github.com/irsync-dev/irsync/pull/469)).
- `Freshness` now comes from a `Stat` directly (`Freshness::of_stat`),
  and `capture_side` replaces the `From<Side>` impl, so `Side` carries
  no protocol type ([#465](https://github.com/irsync-dev/irsync/pull/465)).
- The `--paranoid` clone code is handed the way to open the source,
  instead of calling `fs::safe` ([#465](https://github.com/irsync-dev/irsync/pull/465)).
- The moved tests are `crates/irsync/tests/session_key.rs` and
  `crates/irsync/tests/client_connect.rs`; the daemon-lock test went
  into `daemon_lock.rs` ([#469](https://github.com/irsync-dev/irsync/pull/469), [#474](https://github.com/irsync-dev/irsync/pull/474)).
- `is_clone_dir` has a single public name inside `irsync-platform`,
  at the crate root ([#477](https://github.com/irsync-dev/irsync/pull/477)). The engine still re-exports it, as
  `irsync_engine::scan::is_clone_dir`.

### The platform crate

`irsync-platform` takes what `platform` needs to stand alone: `wtf8`,
`fs::paths` (`RelPath` and friends) and the small value types
`clone.rs` uses (`Freshness` and the stat entry types from
`fs::meta`). `clone.rs` stays in the platform code, because it is
mostly `openat`/`FICLONE` calls. The few engine functions it calls
move down with it when they are themselves only system calls, and are
passed in by the caller otherwise. The engine re-exports what moved
(`pub use irsync_platform as platform`, `pub use irsync_platform::wtf8`),
so engine code keeps its paths.

`crates/irsync/tests/platform_rule.rs` stays. [#463](https://github.com/irsync-dev/irsync/issues/463) had said that,
with the platform as a crate, the test "can go, or shrink to what the
compiler cannot see". The design kept it: among irsync's own crates, only
`irsync-platform` lists `nix` and `windows-sys` as dependencies, so the
compiler enforces most of the rule there, but the test still catches
`std::os::*`, which needs no dependency. It walks every crate's
`src/` and `tests/` except `irsync-platform`'s (`tests/common` stays
exempt). [#465](https://github.com/irsync-dev/irsync/pull/465) added a
second test there that reads every manifest: only `irsync-platform` may
depend on `nix`, `libc`, `windows-sys` or `winapi-util`. It also
widened the `target_os` ban to every checked crate's `src/`. Today the
test also leaves out the standalone tools (`filegen`, `fileset`,
`irsync-stress`, `irsync-netstress`), which make system calls of their
own on purpose.

### Public items

Each crate keeps the `pub` modules and items the code had, under its
own name: `irsync::session::...` became `irsync_engine::session::...`.
A `pub(crate)` item that a crate further up now needs becomes `pub`;
nothing else changes visibility. Each crate's `lib.rs` keeps
`#![deny(unsafe_code)]`, except `irsync-platform`.

Rulings made in [#474](https://github.com/irsync-dev/irsync/pull/474):

- Moved code names engine code as `irsync_engine::…`, rather than
  keeping `crate::…` through private re-exports, so the crate boundary
  is visible wherever the engine is used.
- `irsync-daemon` keeps its seven modules, so `irsync_daemon::daemon::…`
  repeats itself. Making `daemon` the crate root would give `authz`
  and the others a second name.
- `daemon_addr` is `pub` in `irsync-daemon`, because `ssh/setup.rs`
  uses it.

### Features

| Feature | Lives in |
| --- | --- |
| `otel` | `irsync-telemetry-sinks`, and `irsync-engine` for the trace context in the hello; `irsync-cli` has `otel` (default) that turns both on, and the `irsync` package forwards it |
| `netsim` | `irsync-engine` (the fault transport lives in `net/`); the client, the daemon, `irsync-cli` and `irsync` forward it |
| `test-hooks` | `irsync-engine`; the client, the daemon, `irsync-cli` and `irsync` forward it |

`irsync-engine`, `irsync-client`, `irsync-daemon` and
`irsync-telemetry-sinks` have no default features: `otel` is opt-in
there, and the sinks crate's `otel` turns on the engine's ([#469](https://github.com/irsync-dev/irsync/pull/469),
[#474](https://github.com/irsync-dev/irsync/pull/474)). Neither `irsync-client` nor `irsync-daemon` pulls in
OpenTelemetry, the Prometheus exporter, `clap` or `indicatif`.

### Tests stay in `crates/irsync/tests`

Unit tests in `src/` moved with their code, except the ones that parse
a command line (see "Links cut").

The integration tests and their helpers in `tests/common` stay in
`crates/irsync/tests`, changed only in the paths they name. The
`irsync` package has every library crate as a dev-dependency.
[#463](https://github.com/irsync-dev/irsync/issues/463) had expected the test files to be sorted into the crate whose
code they test. The design decided against that, for these reasons:

- About two dozen run the `irsync` binary
  (`env!("CARGO_BIN_EXE_irsync")` in `tests/common/bin.rs`), which
  Cargo offers only in the package that builds the binary.
- 20 of them, and `tests/common`, build their `SyncOptions` by parsing
  a command line with `cli::Args`, which lives in `irsync-cli`.
- Many start a daemon and a client in one process, so they need both
  crates.
- `tests/common` spans every layer; splitting it is a project of its
  own.

Tests that use only one lower crate (the `manage_*`, `index`, `delta`,
`sub_chunk` families and similar) can move down later, when the
crate's API settles. That is a follow-up, not part of this decision.

The benchmark `crates/irsync/benches/index.rs` stays with the tests,
because its whole-pull case includes `tests/common` ([#469](https://github.com/irsync-dev/irsync/pull/469)).

### Every crate can be published (decided 2026-12-02)

No crate in the workspace says `publish = false`, the new ones
included.

Names (decided 2026-12-02). Two names were taken on crates.io by
unrelated crates (checked 2026-12-02): `stress` and `multicall`. They
became `irsync-stress` and `irsync-multicall`. `netstress` was free,
but is no general-purpose crate, so it became `irsync-netstress` too.
`pbcap` and `pbwalk` keep their names: they are general tools for
protobuf captures, not tied to irsync. All eight new names were free on
2026-12-02 ([#463](https://github.com/irsync-dev/irsync/issues/463)). Only the package names changed: the binaries
were already called `irsync-stress`, `irsync-netstress` and
`irsync-multi`, so scripts that run them keep working ([#464](https://github.com/irsync-dev/irsync/pull/464)).

`irsync-multicall` depends on the `irsync-cli` library instead of
`irsync`.

`cargo package` packs only the files inside a crate's directory, so
whatever reached outside had to change:

| Reached outside | Fix |
| --- | --- |
| `signature.rs` included `packaging/signing/release-keys.pub` | the crate keeps its own copy, `crates/irsync-engine/src/release-keys.pub`; a test checks it is byte for byte the original (my call) |
| `ssh/installer.rs` included `packaging/installer/irsync-installer.sh.in` | the same: a copy in `crates/irsync-cli/src/ssh/` and a test (my call) |
| `irsync-proto/build.rs` read `proto/` at the repository root | left to the builder: either a checked copy inside the crate, or move `proto/` into `irsync-proto` and point the tools there. [#477](https://github.com/irsync-dev/irsync/pull/477) moved it: the files are in `crates/irsync-proto/proto/`, and there is no `proto/` at the root any more |
| the vergen `build.rs` of `build_info` reads git | it must build from a packed crate with no `.git`. `crates/irsync-engine/build.rs` leaves the variables unset outside a checkout, and the binary reports "unknown". Since [ADR-0040](ADR-0040-version-from-esh-version.md) esh-version does this: it reads the packed crate's `.cargo_vcs_info.json`, or gives the bare version |

The test for the two copies is `crates/irsync/tests/packed_copies.rs`.
The minisign test files moved into `irsync-engine` ([#477](https://github.com/irsync-dev/irsync/pull/477)).

Every path dependency between workspace crates also has a `version`
(the workspace version, in `[workspace.dependencies]` of the root
`Cargo.toml`), and every crate a `description`, `repository` and
`license`. `tools/ci.sh check` runs `cargo package` on the whole
workspace, which builds every crate from its packed files, so a file
outside a crate cannot creep back in.

### Left to the builder

The design left three points open on purpose:

- Exactly which functions of `fs::safe` and `fs::meta` go down with
  `clone.rs`, and which are passed in instead. [#465](https://github.com/irsync-dev/irsync/pull/465) passes the
  opener in.
- Whether the engine re-exports moved items for good, or call sites
  move to the new paths. Either was fine, as long as nothing is
  re-exported twice under different names. Today the engine still
  re-exports `platform`, `wtf8`, `side`, `fs::paths`,
  `scan::is_clone_dir` and, under `telemetry`, everything in
  `irsync-telemetry`. Because the engine re-exports the whole
  platform crate as `platform` and also `wtf8`, `fs::paths` and
  `scan::is_clone_dir` by themselves, each of those three has two
  paths in the engine (`irsync_engine::wtf8` and
  `irsync_engine::platform::wtf8`, and so on), and so has `side`
  (`irsync_engine::side` and `irsync_engine::telemetry::side`). The
  names are the same; only the paths differ. The short paths are the
  ones the code uses. Tidying this is part of narrowing the public
  items ([#365](https://github.com/irsync-dev/irsync/issues/365)).
- The module layout inside each new crate.

### Neighbouring issues

- [#344](https://github.com/irsync-dev/irsync/issues/344) (rename the `mod.rs` files to `name.rs`) moved the same
  files. The design noted that doing it after the split keeps each pull
  request a pure move, and doing it before makes the split's diffs a
  little simpler, and left it out. It was done after, in [#563](https://github.com/irsync-dev/irsync/pull/563).
- [#311](https://github.com/irsync-dev/irsync/issues/311) (keep `fileset` independent of irsync without copying
  code) may want a shared crate of its own; the layout leaves room for
  one under `irsync-engine`. Not part of this decision. [#311](https://github.com/irsync-dev/irsync/issues/311)'s own
  status, dated 2026-11-26, is to share the format, not the code, so
  it asks for no shared crate.

## Consequences

### What gets better

- A user interface or an app can link `irsync-client` and the engine
  alone: no `clap`, no `indicatif`, no exporters, and no OpenTelemetry
  unless it asks for `otel`.
- The layering is checked by the compiler: a lower crate cannot name a
  higher one.
- Most of the platform rule is now enforced by the manifests.
- Every crate can be packed, and CI proves it.

### What gets worse, or harder

- There are more crates to build, version and keep in step. Every
  feature has to be forwarded up the stack by hand.
- Many items that were `pub(crate)` are now `pub` with no designed
  API behind them. Narrowing is left to [#365](https://github.com/irsync-dev/irsync/issues/365).
- Code that moved logs under a new target: `irsync_engine::…`,
  `irsync_client::…`, `irsync_daemon::…`, `irsync_telemetry_sinks::…`
  and `irsync_cli::…` instead of `irsync::…`. The filters irsync sets
  itself, `RUST_LOG=irsync=debug` and the literal `irsync::wire`
  target keep working, because tracing matches a target by prefix;
  tests pin this ([#469](https://github.com/irsync-dev/irsync/pull/469), [#474](https://github.com/irsync-dev/irsync/pull/474), [#477](https://github.com/irsync-dev/irsync/pull/477)).
- The release key and the installer template exist twice. A change to
  one must be made in the other, or `packed_copies` fails;
  `book/src/contributing/releasing.md` says so.
- The integration tests still sit in one package and build every crate.
- `cargo package` builds every crate a second time, which costs CI
  time and disk (see "Bugs found").

### Risks

- A crate added later goes unchecked on some platform. This happened
  during the split (see "Bugs found") and led to [#478](https://github.com/irsync-dev/irsync/issues/478): each
  platform now checks the whole workspace.
- A file outside a crate creeps back in. The `cargo package` step
  catches it, on Linux in CI.
- The two copies drift. `packed_copies` catches it.

### Open points

- The public API of `irsync-client` is not designed ([#365](https://github.com/irsync-dev/irsync/issues/365)).
- Publishing to crates.io: not decided, and nothing is published.
- Moving single-crate integration tests down into their crates: a
  follow-up, with no issue named in the sources.
- `irsync-tui` is still empty.

## Impact

- **Users:** none intended. The log targets of moved code changed, as
  told above; filters by the `irsync` prefix keep working.
- **Wire protocol:** none. The `.proto` files moved to
  `crates/irsync-proto/proto/`; their content did not change.
- **Stored state:** none.
- **Security:** none. The release key the binary checks against is now
  a checked copy inside `irsync-engine`.
- **Platforms:** none in behaviour. Every platform call is now in the
  `irsync-platform` crate
  ([ADR-0010](ADR-0010-windows-port-and-platform-crate.md)).
- **Dependencies:** no new ones. Some moved: `opentelemetry`,
  `tracing-opentelemetry`, `rustls`, `metrics` and `prost` became
  dev-dependencies of `crates/irsync`, and `thiserror` and
  `prost-types` were dropped there ([#474](https://github.com/irsync-dev/irsync/pull/474)).
- **Performance:** none at run time. The binary's size was to stay the
  same beyond noise; no measurement is recorded.
- **Documentation:** the book's contributor pages and `AGENTS.md` name
  the new paths (`book/src/contributing/testing.md`,
  `book/src/contributing/setup.md`,
  `book/src/contributing/releasing.md`).

## Implementation

The work ran under [#463](https://github.com/irsync-dev/irsync/issues/463), which closed on 2026-12-03. The design asked
that each step pass every job of `tools/ci.sh`, and
`tools/ci.sh typecheck`. The pull requests record `tools/ci.sh check`
and `tools/ci.sh typecheck` for each step, and also `shell-scripts` in
[#464](https://github.com/irsync-dev/irsync/pull/464), `miri` in [#465](https://github.com/irsync-dev/irsync/pull/465) and `release-build` in
[#477](https://github.com/irsync-dev/irsync/pull/477). In [#477](https://github.com/irsync-dev/irsync/pull/477) a small fix commit came after those runs, and
only its focused tests ran on it. The moves were `git mv`, so history
follows the files.

| Step | What | Pull request | Merged |
| --- | --- | --- | --- |
| 0 | the design, an empty `irsync-tui`, and the renames to `irsync-stress`, `irsync-netstress` and `irsync-multicall` | [#464](https://github.com/irsync-dev/irsync/pull/464) | 2026-12-02 |
| 1 | `irsync-platform` and `irsync-telemetry`; `crates/irsync` re-exports both, so the rest keeps its paths; first `cargo package` step | [#465](https://github.com/irsync-dev/irsync/pull/465) | 2026-12-02 |
| 2 | `irsync-engine` | [#469](https://github.com/irsync-dev/irsync/pull/469) | 2026-12-02 |
| 3 | `irsync-client`, `irsync-daemon` and `irsync-telemetry-sinks` | [#474](https://github.com/irsync-dev/irsync/pull/474) | 2026-12-02 |
| 4 | `irsync-cli`; `crates/irsync` keeps `main.rs` and the tests; `proto/` moves; every crate packable | [#477](https://github.com/irsync-dev/irsync/pull/477) | 2026-12-03 |
| 5 | audit of the open issues | comments, no pull request | 2026-12-03 |

Step 5: on 2026-12-02, 37 of the 70 open issues named a path or crate
that moves (`crates/irsync/src/...`, `irsync::...`, `-p stress`). Each
such issue got one comment that maps every old path or name it uses to
the new one and, if its status block names a branch, says that the
branch must be rebased onto the split. A comment rather than an edit of
the description, so the original text stays and the change shows in the
issue's history (my call). The list was made again after the last
merge; 31 open issues got a comment ([#463](https://github.com/irsync-dev/irsync/issues/463)).

Also touched, as the design listed: `tools/typecheck-targets` and
`tools/ci.py`, the Miri list (`MIRI_PACKAGES` in `tools/ci.py`), the
fuzz targets, which now depend on `irsync-engine`, `irsync-proto` and
`irsync-glob` ([ADR-0033](ADR-0033-fuzzing-and-static-analysis.md)),
`irsync-netstress`, whose tests now depend on `irsync-engine`
([ADR-0025](ADR-0025-network-fault-testing.md)), and both lock files.

### Bugs found, and their fixes

- **A Windows build break that the typecheck missed.** [#469](https://github.com/irsync-dev/irsync/pull/469) failed
  on Windows CI: a test imported `FromArgs` for every platform, while
  only a Unix-only test used it. `tools/ci.sh typecheck` had missed it,
  because its Windows lines left out `irsync` and `irsync-engine`.
  [#471](https://github.com/irsync-dev/irsync/pull/471) added both to the x86_64 Windows line. arm64 Windows stayed
  out then, because `ring` builds its C code there by calling `clang`
  itself, which the stand-in compiler could not replace. The lasting
  fix is [#478](https://github.com/irsync-dev/irsync/issues/478), done in [#482](https://github.com/irsync-dev/irsync/pull/482): each platform checks
  `--workspace`, and its line in `tools/typecheck-targets` names only
  the crates to leave out, so a new crate is checked everywhere. That
  also added crates that were checked nowhere before: `pbcap`,
  `pbwalk`, `irsync-tui` and `irsync-multicall` on every platform,
  and `irsync-proto` on Windows. Today no line of the file leaves any
  crate out.
- **`windows-latest` ran out of disk.** After [#477](https://github.com/irsync-dev/irsync/pull/477) the job failed
  on `main` near the end of `tools/ci.sh check`, with a full disk
  (os error 112) or the linker's `LNK1140` ([#490](https://github.com/irsync-dev/irsync/issues/490)). The cause was
  `cargo package`, which builds every crate a second time from its
  packed files. [#497](https://github.com/irsync-dev/irsync/pull/497) stopped running it on Windows, and on
  GitHub's macOS runner, where it took about 8.5 minutes of a 29-minute
  job. Whether a crate packs is the same on every system, so on GitHub
  only Linux runs it; a Mac of your own still does. The Windows job now
  prints its free disk space after clippy, the tests and the doc tests;
  the first run ended with 9.9 GiB free. If it runs short again, the
  next step named is less debug information for the Windows job.
- **Flaky tests seen on the way**, filed apart: [#466](https://github.com/irsync-dev/irsync/issues/466), [#467](https://github.com/irsync-dev/irsync/issues/467)
  and [#479](https://github.com/irsync-dev/irsync/issues/479).

### How we know it works

- `tools/ci.sh check`, on every platform CI covers: the same tests as
  before the split, plus clippy with `--no-default-features` (not on
  Windows) and the `cargo package` step (Linux on GitHub).
- `tools/ci.sh typecheck`: the whole workspace on each platform in
  `tools/typecheck-targets`.
- `crates/irsync/tests/platform_rule.rs`: sources and manifests.
- `crates/irsync/tests/packed_copies.rs`: the two copies.
- `crates/irsync/tests/build_info.rs`: the commit still reaches the
  binary's version line.
- `tools/ci.sh release-build` passed after step 4 ([#477](https://github.com/irsync-dev/irsync/pull/477)).

### When to revisit

- When [#365](https://github.com/irsync-dev/irsync/issues/365) designs the API a user interface needs: narrow the
  public items, starting with `irsync-client`.
- When publishing to crates.io is decided.
- When a mobile app first links the engine ([#540](https://github.com/irsync-dev/irsync/issues/540)): check what it
  really pulls in.
- When a lower crate's API settles: move its own integration tests
  down.

## References

- [#463](https://github.com/irsync-dev/irsync/issues/463): the issue the split ran under, with the first table of
  crates and the closing status.
- [#365](https://github.com/irsync-dev/irsync/issues/365): the TUI, whose discussion decided on an engine crate
  first.
- [#478](https://github.com/irsync-dev/irsync/issues/478), [#490](https://github.com/irsync-dev/irsync/issues/490): the two follow-ups the split caused.
- [#549](https://github.com/irsync-dev/irsync/issues/549): the port of the stress harnesses to Windows, which the
  typecheck lines used to leave out.
- [ADR-0010](ADR-0010-windows-port-and-platform-crate.md): the platform
  layer and its rule.
- [ADR-0023](ADR-0023-telemetry-spans-metrics-sinks.md): telemetry and
  its sinks.
- [ADR-0004](ADR-0004-cli-output-and-progress.md): the command line's
  output, which `irsync-cli` holds.
- [ADR-0020](ADR-0020-stress-harness.md) and
  [ADR-0025](ADR-0025-network-fault-testing.md): the harnesses that
  were renamed.
- [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md): the
  release key that `irsync-engine` now holds a copy of.
- "The platform module" and "Static analysis" in
  `book/src/contributing/testing.md`; "The scripts" and the typecheck
  parts of `book/src/contributing/setup.md`.
