# Crate split, step 3: irsync-client, irsync-daemon, irsync-telemetry-sinks

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Move the client, the daemon and the telemetry sinks out of `crates/irsync` into three crates, `irsync-client`, `irsync-daemon` and `irsync-telemetry-sinks`, with no change anyone running irsync can notice, apart from log target names (see Global Constraints).

**Architecture:** One PR (issue #463, design step 3). It works like step 2. First, while everything still sits in `crates/irsync`, the files that will move are made to name only what their new crate can reach: engine code by `irsync_engine::…`, and nothing in the CLI. Each of these changes is tested in place. Then each crate is made with `git mv`, one task per crate. `crates/irsync` depends on all three and re-exports what moved under its old path (`irsync::client`, `irsync::daemon`, `irsync::authz`, `irsync::telemetry::init`, …), so the CLI, the integration tests and the tool crates keep their paths. After this step `crates/irsync` holds only the CLI (`cli/`, `program/`, `program.rs`, `ssh/`), `main.rs` and the tests, which step 4 deals with.

**Tech Stack:** Rust 1.96 workspace, Cargo, cargo-nextest, `tools/ci.sh` (Python, run by uv).

**Spec:** `docs/superpowers/specs/2026-12-02-crate-split-design.md` (the rows of `irsync-client`, `irsync-daemon` and `irsync-telemetry-sinks` in "The crates" and "Where today's code goes", "Links that point the wrong way", "Features", "Tests"). Step 2's plan, `docs/superpowers/plans/2026-12-02-crate-split-step-2-engine.md`, shows the pattern this one follows.

## Global Constraints

- A move, not a rewrite. Output, exit codes, config, protocol, metric names and labels, file layout on disk and binary names stay as they are.
- **Log targets change, as in step 2.** Moved code logs under `irsync_client::…`, `irsync_daemon::…` and `irsync_telemetry_sinks::…` instead of `irsync::…`. What must keep working:
  - the filters irsync sets itself (`irsync=info` and the others in `program.rs`, and the `Targets` in `telemetry/init.rs`);
  - `RUST_LOG=irsync=debug`;
  - the literal target `irsync::wire`.

  tracing matches a target by prefix, so `irsync` covers all three. Task 1 pins that. Say this in the PR description.
- No test is weakened, skipped or dropped; every test that runs today runs after, on the same platforms.
- Each crate depends only on crates below it:
  - `irsync-client` and `irsync-daemon` use `irsync-engine`, `irsync-telemetry`, `irsync-platform` and the other workspace crates they already use (`irsync-proto`). Neither uses the other.
  - `irsync-telemetry-sinks` uses `irsync-engine` and `irsync-telemetry`.
  - None of them uses `irsync`.
- No crate other than `irsync-platform` lists `nix`, `libc`, `windows-sys` or `winapi-util`, and no `src/` outside it names `target_os`. `crates/irsync/tests/platform_rule.rs` reads every manifest and walks every crate's `src/`, so it covers the new crates by itself.
- Each new crate's manifest:
  - `version.workspace`, `rust-version.workspace`, `edition.workspace`, `license.workspace`, a `description`, `[lints] workspace = true`, and no `publish = false`.
  - Other crates depend on it through a `[workspace.dependencies]` entry with a path and a version, like `irsync-engine` (`irsync-client = { path = "crates/irsync-client", version = "0.1.0-beta.7" }`). `.github/scripts/bump-version.py` keeps that version in step.
  - Its dependency on `irsync-proto` stays as `crates/irsync` has it today (path only). Making that publishable is step 4.
- `#![deny(unsafe_code)]` on each crate root, with the same comment as `crates/irsync/src/lib.rs`.
- Visibility: a `pub(crate)` or `pub(super)` item becomes `pub` only when code in another crate needs it (the compiler says which). Nothing else changes visibility.
- Re-exports: each moved module is re-exported once, under its old name. Nothing is re-exported under a second name.
- Moves are `git mv`, so history follows the files.
- After any change to `Cargo.lock`: run `tools/sync-fuzz-lock.sh`, and commit both lock files.
- Commit messages: a short summary line, a blank line, a plain-English reason when it is not obvious. No attribution trailers of any kind.
- Before the push: `tools/ci.sh check` and `tools/ci.sh typecheck` pass.
- The PR's description says `Part of #463` (not `Closes`: the issue stays open until step 5).

## Rulings made while planning

- **Moved code names engine code as `irsync_engine::…`, rewritten in place before the move (Task 1).** The alternative is a private `use irsync_engine::{session, net, …};` at each new crate's root, so `crate::session` keeps working. Writing the crate out shows the boundary at each use, and makes the moves in Tasks 2 to 4 pure `git mv` plus a few root paths. Cost: a larger, mechanical diff in Task 1.
- **Layout inside the crates:**
  - `irsync-client` is `client/` with `client/mod.rs` as its `lib.rs`, so `crates/irsync` re-exports it as `pub use irsync_client as client;`, like `platform`.
  - `irsync-telemetry-sinks` has the six sink files at its root, and `crates/irsync/src/telemetry/mod.rs` puts them back under `irsync::telemetry`.
  - `irsync-daemon` keeps its modules as they are (`daemon`, `authz`, `resolve`, `autoexport`, `daemon_lock`, `daemon_addr`, `manage`). If `daemon` became its root, `irsync::authz` would also be reachable as `irsync::daemon::authz`, a second name.

  Cost: `irsync_daemon::daemon::…` repeats itself. Narrowing the API is #365's job anyway.
- **`saved_by_ssh` moves from `ssh/pair.rs` into `client/connect.rs`, next to its only other caller.** `client/mod.rs` re-exports it with the rest of `connect`'s public items, and `ssh/pair.rs` calls it from there.
- **Of `client/connect.rs`'s two unit tests, only `no_state_place_is_refused_before_dialling` moves to `crates/irsync/tests`.** It parses a command line with `cli::Args`. `a_client_only_host_is_no_target` needs no CLI, so it stays with its code.
- **None of the three crates has default features**, as in the engine. `irsync-telemetry-sinks`'s `otel` turns on `irsync-engine/otel`, because `otel.rs` uses the engine's `telemetry::extract`. `crates/irsync`'s `otel` (default) turns on both.
- **`daemon_addr` becomes `pub` in `irsync-daemon`**, because `ssh/setup.rs` uses `daemon_addr::wait_for`. `crates/irsync` re-exports it as `pub(crate) use`, so its own public surface stays as it is.

## Review Focus

1. A build of the client or the daemon alone, as a mobile app would link it, must bring no OpenTelemetry, Prometheus exporter, `clap` or `indicatif`. That is the reason for the split. Pinned in Tasks 3 and 4 (`cargo tree` counts).
2. `irsync -v` and `RUST_LOG=irsync=debug` must still show the lines the client, the daemon and the sinks log, once their targets are `irsync_client::…` and the others. Pinned in Task 1 (filter tests with those targets).
3. `test-hooks` and `netsim` reach code in the client and the daemon (`client/mod.rs`, `client/connect.rs`, `daemon.rs`). If `crates/irsync` does not forward them, that code drops out, and the tests built on it stop compiling or test less. Pinned in Tasks 3 and 4 (`cargo tree -e features`, `cargo test -p irsync --features netsim`, the netstress e2e tests).
4. `cargo build -p irsync --no-default-features` must still link no OpenTelemetry once the exporter is its own crate. Pinned in Task 2.
5. Windows: `daemon_lock`, `daemon_addr` and `authz` have Windows branches, and only CI builds them on Windows. Pinned in each crate task: the crate joins every line of `tools/typecheck-targets` that lists `irsync-engine`, and `tools/ci.sh typecheck` passes.

---

Branch: `463-client-daemon`, in the worktree `.claude/worktrees/463-split-crates`, from `main` after #469. If #471 (`irsync-engine` on the x86_64 Windows line of `tools/typecheck-targets`) is merged before the push, rebase onto it first.

The files that move, by crate (all under `crates/irsync/src`):

| Crate | Files |
|---|---|
| `irsync-telemetry-sinks` | `telemetry/{init,http,flame,otel,otel_bridge,one_line}.rs` |
| `irsync-client` | `client/{mod,admin,connect,plan}.rs` |
| `irsync-daemon` | `daemon.rs`, `daemon/{admin,indexing,inner}.rs`, `authz.rs`, `resolve.rs`, `autoexport.rs`, `daemon_lock.rs`, `daemon_addr.rs`, `manage/{mod,admin,clients,config,exports,grants}.rs` |

### Task 1: Make the files that move name only what their crate can reach, in place

**Files:**
- Modify: every file in the table above
- Modify: `crates/irsync/src/ssh/pair.rs` (loses `saved_by_ssh`)
- Create: `crates/irsync/tests/client_connect.rs`
- Modify: `crates/irsync/src/program.rs` (tests)

**Interfaces:**
- Produces: `pub fn saved_by_ssh(servers: &Servers, clients: &Clients, typed: &str) -> anyhow::Result<Option<String>>` in `client/connect.rs`, with its doc comment as it is, re-exported from `client/mod.rs` (`pub use connect::{…, saved_by_ssh, …}`). `ssh/pair.rs` calls `crate::client::saved_by_ssh`.
- Produces, for Tasks 2 to 4: files whose `crate::` paths name only their own crate, as Step 4 lists.

- [ ] **Step 1: `saved_by_ssh` into `client/connect.rs`.** Move it, make it `pub`, and re-export it as above. Run `cargo test -q -p irsync --lib -- ssh::pair client`. Expected: pass.

- [ ] **Step 2: Move `no_state_place_is_refused_before_dialling`** from `client/connect.rs`'s tests to `crates/irsync/tests/client_connect.rs`.
  - Write it through `irsync::` paths: `irsync::cli::{Args, FromArgs}`, `irsync::client::connect`, `irsync::fs::private::write`, `irsync::config::paths::NoPlace`, `irsync::options::SyncOptions`.
  - Its body and assertion stay as they are.
  - Drop `use crate::cli::FromArgs;` from the tests that stay.
  - Run `cargo test -q -p irsync --test client_connect && cargo test -q -p irsync --lib client::connect`. Expected: 1 and 1 tests pass.

- [ ] **Step 3: Rewrite the paths to engine code** in every file of the table:
  - `crate::M` becomes `irsync_engine::M`, for `M` in: `build_info config data_stream delete delta file_report filter fs gc hasher identity index location net options part_file path_parts plan scan session signature tree_hash warm platform side wtf8 telemetry`. This includes `use crate::{…}` groups, which you split.
  - In the six sink files:
    - `super::` paths to the recording half (`timing`, `publish`, `set_enabled`, `set_exporting`, and any other item `irsync_engine::telemetry` holds) become `irsync_engine::telemetry::…`;
    - `super::` paths to the other five sink files stay as they are;
    - `crate::telemetry::extract` becomes `irsync_engine::telemetry::extract`.
  - In the daemon's files, `crate::manage::…`, `crate::authz`, `crate::resolve`, `crate::autoexport`, `crate::daemon_lock`, `crate::daemon_addr` and `crate::daemon` stay as they are: they will sit in the same crate.

  Doc links (`[`crate::…`]`) follow the same rules. Run `cargo build -q --workspace --all-targets --all-features && cargo build -q -p irsync --no-default-features && cargo doc -q -p irsync --no-deps`. Expected: builds, with no warnings.

- [ ] **Step 4: Check what each group names.** Run:

```sh
cd crates/irsync/src
rg -o --no-filename 'crate::\w+' client | sort -u
rg -o --no-filename 'crate::\w+' daemon.rs daemon authz.rs resolve.rs autoexport.rs daemon_lock.rs daemon_addr.rs manage | sort -u
rg -o --no-filename 'crate::\w+|super::\w+' telemetry/{init,http,flame,otel,otel_bridge,one_line}.rs | sort -u
```

Expected:
- client: only `crate::client`;
- daemon: only names from `crate::{daemon, authz, resolve, autoexport, daemon_lock, daemon_addr, manage}`;
- sinks: only `super::{init, http, flame, otel, otel_bridge, one_line}` and `super::*` in test modules.

Anything else is a link this plan missed. Stop and report it.

- [ ] **Step 5: Pin the log filters.**
  - In `program.rs`'s tests, give `filter_enables` an arm for each of the targets `irsync_client::connect`, `irsync_daemon::daemon` and `irsync_telemetry_sinks::init`, the way it has one for `irsync_engine::session`.
  - Extend `irsync_filters_cover_the_engine_crate` so each of its specs is checked against all four targets with the same expectation, and rename it `irsync_filters_cover_the_split_crates`.
  - In `telemetry/init.rs`'s tests, extend `sink_filter_covers_the_engine_crate` the same way and rename it `sink_filter_covers_the_split_crates`. It keeps its check that `other_crate` is not enabled.
  - Run `cargo test -q -p irsync --lib -- irsync_filters_cover sink_filter_covers`. Expected: pass.

- [ ] **Step 6: Commit** each change on its own:
  - `Move the ssh-destination lookup into the client`
  - `Move the connect test that parses a command line to the integration tests`
  - `Name engine code by its crate in the client, daemon and sinks`
  - `Pin that irsync's log filters cover the client, daemon and sink crates`

  Each gets a line on why: these files are about to move to crates that cannot reach the CLI, and that see the engine only by name.

### Task 2: The irsync-telemetry-sinks crate

**Files:**
- Create: `crates/irsync-telemetry-sinks/Cargo.toml`, `crates/irsync-telemetry-sinks/src/lib.rs`
- Move (`git mv`): `crates/irsync/src/telemetry/{init,http,flame,otel,otel_bridge,one_line}.rs` → `crates/irsync-telemetry-sinks/src/`
- Modify: `crates/irsync/src/telemetry/mod.rs`, `crates/irsync/Cargo.toml`, root `Cargo.toml`, `tools/typecheck-targets`, `Cargo.lock`, `fuzz/Cargo.lock`

**Interfaces:**
- Consumes: Task 1's rewritten sink files.
- Produces: the crate `irsync_telemetry_sinks`.
  - Its `lib.rs` declares the six modules (`otel` and `otel_bridge` under `#[cfg(feature = "otel")]`, as `telemetry/mod.rs` does today) and `pub use init::{init, OtlpConfig, Telemetry, TelemetryConfig};`.
  - `crates/irsync/src/telemetry/mod.rs` keeps its doc comment and becomes: `pub use irsync_engine::telemetry::*;`, `pub use irsync_telemetry_sinks::{flame, http, init, one_line};`, `#[cfg(feature = "otel")] pub use irsync_telemetry_sinks::{otel, otel_bridge};`, and `pub use irsync_telemetry_sinks::{OtlpConfig, Telemetry, TelemetryConfig};`. `irsync::telemetry::init` is then the module, and `irsync::telemetry::init::init` the function, as today. Check how `program.rs` calls it today, and keep that call working unchanged.

- [ ] **Step 1: Create the crate and move the files.**
  - Description: "Where irsync's logs, metrics and traces go: logging setup, Prometheus, OpenTelemetry and flame graphs".
  - `[features]`: `otel = [ the optional dependencies the sink files use under otel (opentelemetry, opentelemetry_sdk, opentelemetry-otlp, tracing-opentelemetry, tonic), "irsync-engine/otel" ]`. No `default`.
  - Dependencies: each one the six files use, copied with its comment from `crates/irsync/Cargo.toml`. That includes `rustls` with its features and the comment about the crypto provider.
  - Dev-dependencies: what their unit tests use.
  - In `crates/irsync/Cargo.toml`:
    - add `irsync-telemetry-sinks = { workspace = true }`;
    - `otel` becomes `["irsync-engine/otel", "irsync-telemetry-sinks/otel"]`;
    - remove each dependency that no file left in `crates/irsync/src` names. Check each with `rg -w`, and mind the `dep:` names in features. Leave its dev-dependencies alone.

- [ ] **Step 2: Make it compile.** Run `cargo build -q --workspace --all-targets --all-features` and fix what it reports. The fixes allowed:
  - `pub(crate)`/`pub(super)` to `pub` for items another crate uses;
  - imports;
  - nothing else.

  Expected: builds, with no warnings.

- [ ] **Step 3: Test.** Run:

```sh
cargo test -q -p irsync-telemetry-sinks --all-features
cargo test -q -p irsync --all-features --lib
cargo test -q -p irsync --all-features --test 'telemetry_*'
cargo build -q -p irsync --no-default-features
cargo tree -p irsync --no-default-features -e normal | rg -c opentelemetry
cargo tree -p irsync-telemetry-sinks -e normal | rg -c opentelemetry
```

Expected: the tests pass (`telemetry_otel` among them), and both counts are `0` (rg exits 1, which is fine).

- [ ] **Step 4: Tools and lock files.** Add `irsync-telemetry-sinks` to every line of `tools/typecheck-targets` that lists `irsync-engine`. Run `tools/sync-fuzz-lock.sh && tools/ci.sh typecheck`. Expected: passes.

- [ ] **Step 5: Commit**

```sh
git commit -am 'Move the telemetry sinks into irsync-telemetry-sinks

Logging setup, the Prometheus endpoint, the OTLP exporter and flame
graphs sit above the engine now, so code that links the engine alone
links none of them. crates/irsync re-exports them under irsync::telemetry.'
```

### Task 3: The irsync-client crate

**Files:**
- Create: `crates/irsync-client/Cargo.toml`
- Move (`git mv`): `crates/irsync/src/client/mod.rs` → `crates/irsync-client/src/lib.rs`, and `client/{admin,connect,plan}.rs` → `crates/irsync-client/src/`
- Modify: `crates/irsync/src/lib.rs` (`pub mod client;` becomes `pub use irsync_client as client;`), `crates/irsync/Cargo.toml`, root `Cargo.toml`, `tools/typecheck-targets`, `Cargo.lock`, `fuzz/Cargo.lock`

**Interfaces:**
- Consumes: Task 1's `saved_by_ssh` and rewritten paths.
- Produces: the crate `irsync_client`, whose root is today's `client` module. `crate::client::X` inside it becomes `crate::X`, and `super::` in `admin.rs`, `connect.rs` and `plan.rs` keeps meaning the same module. `irsync::client::…` keeps working.

- [ ] **Step 1: Create the crate and move the files.**
  - Description: "Starts the irsync engine as a client: connects to a server and runs a sync".
  - `lib.rs` starts with that description as its crate doc, then the `#![deny(unsafe_code)]` lines, then what `client/mod.rs` held.
  - `[features]`: `test-hooks = ["irsync-engine/test-hooks"]`, `netsim = ["irsync-engine/netsim"]`. No `default`.
  - Dependencies: each one the four files use, copied with its comment from `crates/irsync/Cargo.toml`.
  - Dev-dependencies: what the unit tests use.
  - If a unit test is behind `test-hooks`, add the same self dev-dependency the engine has (`irsync-client = { path = ".", features = ["test-hooks"] }`).
  - `crates/irsync`:
    - gains `irsync-client = { workspace = true }`;
    - `test-hooks` and `netsim` add `"irsync-client/test-hooks"` and `"irsync-client/netsim"`;
    - drop the dependencies no file left uses, as in Task 2.

- [ ] **Step 2: Make it compile**, with the fixes Task 2 allows. Run `cargo build -q --workspace --all-targets --all-features`. Expected: builds, with no warnings.

- [ ] **Step 3: Test.** Run:

```sh
cargo test -q -p irsync-client --all-features
cargo test -q -p irsync --all-features --lib
cargo test -q -p irsync --all-features --test client_connect --test 'sync_*' --test remote_e2e
cargo test -q -p irsync --features netsim
cargo tree -p irsync-client -e normal | rg -c 'opentelemetry|metrics-exporter-prometheus|clap|indicatif'
cargo tree -p irsync -e features --features test-hooks,netsim | rg -c 'irsync-client feature "(test-hooks|netsim)"'
```

Expected: the tests pass; the first count is `0` (rg exits 1); the second is at least `2`.

- [ ] **Step 4: Tools and lock files**, as in Task 2's Step 4, with `irsync-client`.

- [ ] **Step 5: Commit**

```sh
git commit -am 'Move the client into irsync-client

Starting the engine as a client no longer needs the command line or
the exporters, which a TUI or a mobile app can then leave out.
crates/irsync re-exports it as irsync::client.'
```

### Task 4: The irsync-daemon crate

**Files:**
- Create: `crates/irsync-daemon/Cargo.toml`, `crates/irsync-daemon/src/lib.rs`
- Move (`git mv`, same relative path under `crates/irsync-daemon/src`): `daemon.rs`, `daemon/`, `authz.rs`, `resolve.rs`, `autoexport.rs`, `daemon_lock.rs`, `daemon_addr.rs`, `manage/` (all six files, the `mod.rs` included)
- Modify: `crates/irsync/src/lib.rs`, `crates/irsync/Cargo.toml`, root `Cargo.toml`, `tools/typecheck-targets`, `Cargo.lock`, `fuzz/Cargo.lock`

**Interfaces:**
- Consumes: Task 1's rewritten paths.
- Produces: the crate `irsync_daemon`, with the modules `authz`, `autoexport`, `daemon`, `daemon_addr`, `daemon_lock`, `manage` and `resolve`, all `pub`. `manage/mod.rs` comes along as it is: `pub use irsync_engine::manage::*;` plus the five daemon-side modules.
- `crates/irsync/src/lib.rs` replaces those declarations with `pub use irsync_daemon::{authz, autoexport, daemon, daemon_lock, manage, resolve};` and `pub(crate) use irsync_daemon::daemon_addr;`. Every `irsync::…` path of today keeps working.

- [ ] **Step 1: Create the crate and move the files.**
  - Description: "Starts the irsync engine as a server: the daemon, its access rules and server-side admin".
  - `lib.rs` starts with that description as its crate doc, then the `#![deny(unsafe_code)]` lines, then the module declarations.
  - `[features]`: `test-hooks = ["irsync-engine/test-hooks"]`, `netsim = ["irsync-engine/netsim"]`. No `default`.
  - Dependencies and dev-dependencies, the self dev-dependency rule, and `crates/irsync`'s manifest changes are as in Task 3, with `irsync-daemon`.

- [ ] **Step 2: Make it compile**, with the fixes Task 2 allows. Run `cargo build -q --workspace --all-targets --all-features`. Expected: builds, with no warnings.

- [ ] **Step 3: Test.** Run:

```sh
cargo test -q -p irsync-daemon --all-features
cargo test -q -p irsync --all-features --no-fail-fast
cargo test -q -p irsync --features netsim
cargo test -q -p irsync-netstress -- --include-ignored
cargo tree -p irsync-daemon -e normal | rg -c 'opentelemetry|metrics-exporter-prometheus|clap|indicatif|irsync-client'
cargo tree -p irsync-client -e normal | rg -c 'irsync-daemon'
cargo tree -p irsync -e features --features test-hooks,netsim | rg -c 'irsync-daemon feature "(test-hooks|netsim)"'
```

Expected: the tests pass; the first two counts are `0` (rg exits 1); the third is at least `2`. If `build_info` reports a commit mismatch, run `touch crates/irsync-engine/build.rs` and run it again.

- [ ] **Step 4: Tools and lock files**, as in Task 2's Step 4, with `irsync-daemon`.

- [ ] **Step 5: Commit**

```sh
git commit -am 'Move the daemon into irsync-daemon

The server, its access rules and server-side admin sit in a crate of
their own, beside the client and below the CLI. crates/irsync
re-exports each module under its old name.'
```

### Task 5: Docs, full run, PR

**Files:**
- Modify: every live doc that names a moved file under `crates/irsync/src/`. Today that is `book/src/contributing/netstress-internals.md` and `book/src/explanation/networking.md`; Step 1 finds them again.
- Leave: `docs/superpowers/` records, `docs/NETSTRESS_DECISIONS.md` (a record), `CHANGELOG.md`

- [ ] **Step 1: Update the paths.** Run:

```sh
rg -n 'crates/irsync/src/(client|daemon|authz|resolve|autoexport|daemon_lock|daemon_addr|manage|telemetry/(init|http|flame|otel|otel_bridge|one_line))\b' \
  -g '!docs/superpowers/**' -g '!docs/NETSTRESS_DECISIONS.md' -g '!CHANGELOG.md' -g '!target' .
```

Point each hit at its new crate:
- `client/X.rs` → `crates/irsync-client/src/X.rs`, and `client/mod.rs` → `crates/irsync-client/src/lib.rs`;
- the daemon's files → `crates/irsync-daemon/src/`, same relative path;
- the sink files → `crates/irsync-telemetry-sinks/src/`.

Keep relative links in the book working. Then run the same command again. Expected: no output.

- [ ] **Step 2: Log fixtures.** Run `rg -n 'irsync::(client|daemon|authz|resolve|telemetry)' crates/irsync-netstress/src`. Change any sample log line it finds to the new target, as step 2 did for `irsync_engine::`. Then run `cargo test -q -p irsync-netstress --lib netlog`. Expected: pass.

- [ ] **Step 3: Full regression.** Run `tools/ci.sh check && tools/ci.sh typecheck`. Expected: both pass.

- [ ] **Step 4: Commit, push, open the PR.**

```sh
git commit -am 'Point the docs at the client, daemon and sink crates'
```

Push and open a PR against `main`.
- Title: "Move the client, daemon and telemetry sinks into their own crates".
- Body, with nothing else:
  - `Part of #463`;
  - what moved where, and the two cut links (`saved_by_ssh`, the moved connect test);
  - one paragraph on log targets, as in #469;
  - the rulings above, and any made while building;
  - which runs passed locally.

## Later plans

Step 4 (`irsync-cli`, publish-readiness: the files that reach outside their crate, among them the engine's signature tests reading `../irsync/tests/fixtures/minisign`, `repository` fields, `cargo package --workspace`) and step 5 (the open-issue audit) each get a plan once the step before is merged.
