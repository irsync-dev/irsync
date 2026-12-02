# Splitting crates/irsync into crates with one job each

Date: 2026-12-02. Issue: #463. Status: design, not started.

## Intent

`crates/irsync` holds everything: the sync engine, the daemon, the
client, the command line and observability, in about 56,000 lines. The
full-screen TUI in #365 needs a clean way to start and drive the engine
as a client, and so will a mobile app later. A mobile app must be able
to link the engine without a command-line parser, OpenTelemetry or an
HTTP server. So the code moves into crates with one job each.

This is a move, not a rewrite. Behaviour, the protocol, the config file
and the command line stay exactly as they are.

## Goals

- The eight crates below, each depending only on crates under it, with
  the wrong-way links of today cut.
- `irsync` builds, behaves and tests exactly as before, on every
  platform CI covers.
- Done in a few PRs, each one passing all of `tools/ci.sh` and
  `tools/ci.sh typecheck`.

## Non-goals

- A narrow, designed public API. Each crate keeps today's `pub` items
  (see "Public items"). The API a UI uses (commands in, a state model and
  live metrics out) is designed with #365.
- Actually publishing to crates.io. This issue makes every crate
  publishable; when and how to publish is decided with the release
  process.
- The TUI itself (#365).

## Anti-goals

- A change anyone running irsync can notice: output, exit codes, config,
  protocol, file layout on disk, the binary's name or size beyond noise.
- Tests weakened or dropped to make the move easier. Every test that runs
  today runs after, on the same platforms.
- A crate that compiles only together with another one above it (a
  cycle hidden behind features).

## The crates

Top to bottom. Each uses only crates further down.

| Crate | Job | Uses |
|---|---|---|
| `irsync` | the `irsync` binary: a `main.rs` that calls `irsync_cli::main()`; home of the integration tests | cli (and, for its tests, every crate below) |
| `irsync-cli` | library: arguments, plain output, `-P`, `irsync pair`, `main()` | client, daemon, telemetry-sinks, engine, telemetry, platform |
| `irsync-tui` | the ratatui screen; an empty crate until #365 fills it | nothing yet; client from #365 on |
| `irsync-client` | start the engine as a client | engine, telemetry, platform |
| `irsync-daemon` | start the engine as a server; server-side admin | engine, telemetry, platform |
| `irsync-telemetry-sinks` | logging setup, Prometheus, OpenTelemetry, flame graphs | engine (settings types), telemetry |
| `irsync-engine` | sessions, network, planning, files, config | telemetry, platform |
| `irsync-telemetry` | recording: meters, timings, labels, process usage | platform |
| `irsync-platform` | every call into the operating system | (none of ours) |

`irsync-multicall` (today `multicall`) depends on the `irsync-cli`
library instead of `irsync`. The other
workspace crates (`irsync-proto`, `irsync-glob`, `pbcap`, ...) stay
where they are and are used by whichever new crate needs them.

`crates/irsync` stays, as the package that builds the binary `irsync`.
Its `main.rs` calls `irsync_cli::main()` and does nothing else, so the
package name, the binary, packaging and the release build keep working
as they are. *(Decided 2026-12-02.)*

## Where today's code goes

| Today (`crates/irsync/src`) | Goes to |
|---|---|
| `platform/` | `irsync-platform`, see "The platform crate" |
| `telemetry/`: `meter`, `timing`, `process`, `publish`, the phase histogram in `mod.rs`; `side.rs` | `irsync-telemetry` |
| `telemetry/sampler.rs` (reads a live iroh connection) | `irsync-engine` |
| `telemetry/`: `init`, `http`, `flame`, `otel`, `otel_bridge`, `one_line` | `irsync-telemetry-sinks` |
| `session/`, `net/`, `plan`, `delta`, `hasher`, `index`, `scan`, `fs/`, `part_file`, `data_stream`, `delete`, `filter`, `signature`, `tree_hash`, `wtf8`, `location`, `options`, `file_report`, `warm`, `gc`, `config/`, `identity`, `build_info` | `irsync-engine` |
| `manage/`: `mod.rs` (load and save the config message), `servers`, `show` | `irsync-engine`, next to `config/` |
| `client/`; the server lookup in `ssh/pair.rs` that `client/connect.rs` uses | `irsync-client` |
| `daemon/`, `daemon.rs`, `authz`, `resolve`, `autoexport`, `daemon_lock`, `daemon_addr`; `manage/`: `admin`, `clients`, `exports`, `grants`, `config` | `irsync-daemon` |
| `ssh/` (`irsync pair` and `irsync ssh-setup`: needs client and daemon), `cli/`, `program/`, `program.rs` | `irsync-cli` |
| `main.rs` | stays in `irsync` |

The rule behind the table: a file goes to the lowest crate that has
everything it needs. Server-only code goes to `irsync-daemon` even when
it could sit lower. Files not named here follow the rule.

## Links that point the wrong way today, and how each is cut

Found by listing every `crate::X` reference and checking it against the
table.

| Link | Cut |
|---|---|
| `platform/{unix,windows}/clone.rs` use `fs::paths::RelPath`, `fs::safe`, `fs::meta`, `hasher::Freshness`; `platform/windows/mod.rs` uses `wtf8` | see "The platform crate" |
| `telemetry` uses `side::Side` everywhere | `Side` moves into `irsync-telemetry`; the engine re-exports it |
| `telemetry/publish.rs` reads `net::frame::piece_pool_use()` | turned around: the engine hands the numbers to a function in `irsync-telemetry` once a second, as it does for its other meters |
| `session/engine.rs` calls `telemetry::inject` (client hello) and `telemetry::set_parent` (daemon), which use `otel.rs` with `otel` on and empty stand-ins with it off | the engine keeps its own `otel` feature with these two functions and their stand-ins, as today; the rest of `otel.rs` goes to the exporter. A build without `otel` (a mobile app) links no OpenTelemetry. *(Decided 2026-12-02.)* |
| `telemetry/init.rs`, `otel.rs` use `config::settings` | fine: they go to `irsync-telemetry-sinks`, above the engine |
| `gc.rs` uses `resolve::parts_of` | `parts_of` (a path helper) moves to the engine, `location` or `fs::paths`; `resolve` uses it from there |
| `client/mod.rs` uses `gc::gc_if_due` | fine once `gc` is in the engine |
| `client/connect.rs` uses `ssh::pair::saved_by_ssh` | that lookup moves to `irsync-client` |
| `ssh/setup.rs`, `ssh/onboard.rs` use `manage`, `authz`, `daemon_lock`, `daemon_addr` | fine: `ssh/` goes to `irsync-cli` |
| `config/paths.rs` tests use `manage::lock_config`, `daemon_lock::acquire` | those two tests move to `irsync-daemon` |
| `session/key.rs` and `client/connect.rs` tests parse a command line with `cli::Args` | see "Tests" |
| `options.rs` doc comment names `crate::cli` | reword |
| `cli/mod.rs` defines `SyncOptions::from_args(&Args)`, a method on an engine type | becomes a trait (`FromArgs`) in `irsync-cli`, implemented for `SyncOptions`; callers import the trait and keep their calls *(my call)* |
| `hasher.rs` defines `Freshness::of(&ScanItem)`; `Freshness` moves down | becomes a free function in the engine (`hasher::freshness_of`) *(my call)* |
| `clone.rs` calls `scan::is_clone_dir` | it moves down with `clone.rs` (it only checks a name prefix); the engine re-exports it |
| `telemetry/process.rs` uses `platform::FD_COUNT`, `FdCount`, `process_usage()` | fine: `irsync-telemetry` may use `irsync-platform`, the only crate below it *(my call)* |

## The platform crate

`platform/` is not at the bottom today. `clone.rs` (reflink clones for
`--paranoid`) is feature logic built on `RelPath`, `fs::safe`,
`fs::meta` and `hasher::Freshness`, while `fs/` itself calls
`platform` in about fifteen places. `RelPath` and `wtf8` are how
`platform` names paths.

Decision: `irsync-platform` takes what `platform` needs to stand alone:
`wtf8`, `fs::paths` (`RelPath` and friends) and the small value types
`clone.rs` uses (`Freshness` and the stat entry types from
`fs::meta`). `clone.rs` stays in `platform`, because it is mostly
`openat`/`FICLONE` calls; the few engine functions it calls
(`fs::safe::open_regular_*`, `fs::meta::*stat_entry_with_ctime`) move
down with it when they are themselves only system calls, or are passed in
by the caller otherwise. The engine re-exports what moved, so engine code
keeps its paths (`crate::fs::paths::RelPath` keeps working).

`tests/platform_rule.rs` keeps checking the other crates' sources for
`nix`, `libc`, `std::os::*`, `windows_sys` and `winapi_util`. Only
`irsync-platform` lists `nix` and `windows-sys` as dependencies, so
the compiler enforces most of the rule; the test still catches
`std::os::*`, which needs no dependency. It stays in `crates/irsync/tests`
and walks every crate's `src/` and `tests/` except `irsync-platform`'s
(`tests/common` stays exempt).

## Public items

Each crate keeps today's `pub` modules and items, under its own name:
`irsync::session::...` becomes `irsync_engine::session::...`. A
`pub(crate)` item (235 today) that a crate further up now needs becomes
`pub`; nothing else changes visibility. Each crate's `lib.rs` keeps the
`#![deny(unsafe_code)]` it has today, except `irsync-platform`.

Narrowing to a designed API is #365's job, starting with
`irsync-client`.

## Features

| Feature today | Goes to |
|---|---|
| `otel` (default) | `irsync-telemetry-sinks`, and `irsync-engine` for the trace context in the hello (see the table of links above); `irsync-cli` has `otel` (default) that turns both on, and the `irsync` package forwards it |
| `netsim` | `irsync-engine` (the fault transport lives in `net/`); `irsync-cli` and `irsync` forward it for the tests that need it |
| `test-hooks` | `irsync-engine` and, where the daemon or client has hooks, those crates; `irsync-cli` and `irsync` forward it |

`--no-default-features` on `irsync` must still build without
OpenTelemetry, as today.

## Tests

Unit tests in `src/` move with their code, except the ones in
`session/key.rs` and `client/connect.rs` that parse a command line with
`cli::Args`: they move to `crates/irsync/tests` *(my call)*.

The 96 integration tests in `crates/irsync/tests` and their helpers in
`tests/common` (about 1,400 lines, using `platform`, `net`,
`session`, `config`, `authz` and `manage`) move, unchanged apart
from paths, stay where they are, in `crates/irsync/tests`. The
`irsync` package gets every library crate as a dev-dependency. Reasons:

- About two dozen run the `irsync` binary (`env!("CARGO_BIN_EXE_irsync")`
  in `tests/common/bin.rs`), which Cargo offers only in the package that
  builds the binary: `irsync`.
- 20 of them, and `tests/common`, build their `SyncOptions` by parsing
  a command line with `cli::Args`, which lives in `irsync-cli`.
- Many start a daemon and a client in one process, so they need both
  crates.
- `tests/common` spans every layer; splitting it is a project of its own.

So this issue moves them as a block and keeps every one running. Tests
that use only one lower crate (the `manage_*`, `index`, `delta`,
`sub_chunk` families and similar) can move down later, when the crate's
API settles; that is a follow-up issue, not part of this one.

The benchmark `benches/index.rs` stays in `crates/irsync` with the tests, because its whole-pull case includes `tests/common`, which spans every layer.

## Publishing

Every crate in the workspace can be published: no crate says
`publish = false`, the new ones included. Today only `irsync` (it
reads files from outside its directory) and `multicall` say it.
*(Decided 2026-12-02.)*

Two names are taken on crates.io (checked 2026-12-02): `stress` and
`multicall` belong to unrelated crates. They become `irsync-stress` and
`irsync-multicall` (`crates/irsync-stress`, `crates/irsync-multicall`).
`pbcap` and `pbwalk` keep their names: they are general tools for
protobuf captures, not tied to irsync. `netstress` is free but is no general-purpose crate, so it becomes
`irsync-netstress` too. *(Decided 2026-12-02.)* Only the package names
change: the binaries are already called `irsync-stress`,
`irsync-netstress` and `irsync-multi` and keep those names, so
scripts that run them keep working. Everything that names the packages follows:
`-p stress`, `-p netstress` and the `--exclude` of both in `tools/ci.py`, `tools/tests/`,
`.config/nextest.toml`, `AGENTS.md` and the book's contributor pages.
Older specs and plans in `docs/superpowers/` are records and stay as
they are.

`cargo package` packs only the files inside a crate's directory, so what
reaches outside has to change:

| Reaches outside | Fix |
|---|---|
| `signature.rs`: `include_str!("../../../packaging/signing/release-keys.pub")` | the crate that holds `signature.rs` keeps its own copy of the key file; a test checks it is byte for byte the one in `packaging/signing/` *(my call)* |
| `ssh/installer.rs`: `include_str!(".../packaging/installer/irsync-installer.sh.in")` | the same: a copy in `irsync-cli` and a test that the two match *(my call)* |
| `irsync-proto/build.rs` reads `../../proto` | the same: the `.proto` files the build reads live inside `irsync-proto`, and `proto/` at the root is what the other tools read, checked equal by a test; or `proto/` moves into `irsync-proto` and the tools point there. Left to the builder |
| the vergen `build.rs` of `build_info` reads git | must build from a packaged crate with no `.git`, falling back to "unknown" commit; check with `cargo package` |

Every path dependency between workspace crates also gets a `version`
(the workspace version), and every crate a `description`,
`repository` and `license` (from the workspace). `tools/ci.sh check`
gains a step that runs `cargo package --workspace` (which builds every
crate from its packed files), so a file outside a crate cannot creep
back in.

## Build, tools and docs that name `crates/irsync`

Each PR updates whatever its move breaks. Known places:

- `tools/typecheck-targets` and `tools/ci.py`: the crates each platform
  checks, and the Windows exclusions (`stress`, `netstress`).
- `tools/ci.sh miri`: `miri_packages`.
- `fuzz/`: the targets depend on `irsync`; repoint them, then run
  `tools/sync-fuzz-lock.sh`.
- `build_info`: the vergen `build.rs` moves to `irsync-engine` with
  it. The test `tests/build_info.rs` checks the binary's version line, so
  the commit must still reach it.
- Packaging and the release build (`packaging/`, `dist` config,
  `.github/workflows/`): the binary's package stays `irsync`, so little
  should change; `tools/ci.sh release-build` must pass anyway.
- `netstress` and `multicall`, which depend on `irsync`; `stress`, which
  runs its binary.
- The book's contributor pages and `AGENTS.md`, which name
  `crates/irsync/...` paths (the platform module, `tests/common`,
  `tests/netsim.rs`, `rsync_compare.rs`).
- `Cargo.lock` and `fuzz/Cargo.lock` (`tools/sync-fuzz-lock.sh`).

## Order of the PRs

Each passes `tools/ci.sh` (all jobs) and `tools/ci.sh typecheck`.

0. `irsync-tui`, empty (done on this branch), and the renames of
   `stress`, `netstress` and `multicall` to `irsync-stress`,
   `irsync-netstress` and `irsync-multicall`.
1. `irsync-platform` and `irsync-telemetry`: move `platform/`, `wtf8`,
   `fs::paths` and the value types down; split `telemetry/`'s recording
   half out; `crates/irsync` depends on both and re-exports them, so the
   rest of the code keeps its paths.
2. `irsync-engine`: everything in its row of the table. `crates/irsync`
   is now the client, daemon, exporter and CLI on top.
3. `irsync-client`, `irsync-daemon` and `irsync-telemetry-sinks`.
4. `irsync-cli`: `cli/`, `program/`, `program.rs` and `ssh/` move out;
   `crates/irsync` keeps `main.rs` and the tests. Repoint `multicall`
   and the docs.

5. Audit the open issues, after the last PR is merged. On 2026-12-02, 37
   of the 70 open issues name a path or crate that moves (`crates/irsync/src/...`,
   `irsync::...`, `-p stress`, ...). For each open issue that does, add one
   comment that maps each old path or name it uses to the new one, and,
   if its status block names a branch, says that the branch must be
   rebased onto the split. A comment rather than an edit of the
   description, so the original text stays and the change is visible in
   the issue's history *(my call)*. Find them again then; the list above
   is a snapshot.

A step may be split further if its PR gets too big to review; the moves
are `git mv` so history follows.

## Issues that touch the split

- #344 (rename the `mod.rs` files to `name.rs`) moves the same files.
  Doing it after the split keeps each PR a pure move; doing it before
  makes the split's diffs a little simpler. Not part of this issue.
- #311 (keep `fileset` independent of irsync without copying code)
  may want a shared crate of its own; the new layout leaves room for it
  under `irsync-engine`. Not part of this issue.

## Left to the builder

- Exactly which functions of `fs::safe` and `fs::meta` go down with
  `clone.rs`, and which are passed in instead.
- Whether the engine re-exports moved items for good or call sites are
  updated to the new paths; either is fine, as long as nothing is
  re-exported twice under different names.
- Module layout inside each new crate, as long as the paths named here
  keep working through the moves.

## Approaches considered

Decided in #365's discussion (2026-12-01 and 02):

- **Engine crate first, then the TUI** (picked) over a seam module inside
  `crates/irsync` first or the TUI straight on the event bus: it settles
  the boundary before anything is built on it.
- **Recording and output apart** (picked): `irsync-telemetry` only
  records, `irsync-telemetry-sinks` (logging setup and every exporter)
  sits above the engine, so a mobile app links no exporters. Named
  "telemetry" rather than "metrics" because they cover logs and traces
  too, and "sinks" is the word `telemetry/init.rs` already uses.
- **Everything except the UI into one engine** (rejected in favour of the
  client/daemon split above): simpler, but the server and the client
  would stay in one crate.
