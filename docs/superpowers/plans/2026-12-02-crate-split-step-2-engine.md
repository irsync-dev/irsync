# Crate split, step 2: irsync-engine

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Move the sync engine (sessions, network, planning, files, config) out of `crates/irsync` into a crate `irsync-engine`, with no change anyone running irsync can notice, apart from log target names (see Global Constraints).

**Architecture:** One PR (issue #463, design step 2). It works like step 1. First, the links that still point from engine code up to client, daemon, CLI or exporter code are cut while everything still sits in `crates/irsync`, and each cut is tested in place. Then the engine files move with `git mv`. `crates/irsync` depends on `irsync-engine` and re-exports every moved module under its old name (`pub use irsync_engine::session;`), so the client, daemon, CLI, the integration tests and the tool crates keep their paths.

**Tech Stack:** Rust 1.96 workspace, Cargo, cargo-nextest, `tools/ci.sh` (Python, run by uv).

**Spec:** `docs/superpowers/specs/2026-12-02-crate-split-design.md` (rows of `irsync-engine` in "Where today's code goes", "Links that point the wrong way", "Features", "Tests"). Step 1's plan, `docs/superpowers/plans/2026-12-02-crate-split-steps-0-1.md`, shows the pattern this one follows.

## Global Constraints

- A move, not a rewrite: output, exit codes, config, protocol, metric names and labels, file layout on disk and binary names stay as they are.
- **Log targets change; that is accepted.** Code that moves logs under `irsync_engine::…` instead of `irsync::…`, as `irsync_platform::…` and `irsync_telemetry::…` already do since step 1. A target is a module path, so keeping the old names would mean a `target:` on every log call. irsync has no users yet who depend on them (no backward compatibility needed). What must keep working: the filters irsync sets itself (`irsync=info` and the others in `program.rs`, `Targets::new().with_target("irsync", …)` in `telemetry/init.rs`), `RUST_LOG=irsync=debug` as the book shows it, and the literal target `irsync::wire`. tracing matches a target by prefix, so `irsync` covers `irsync_engine`; Task 2 pins that. Say this in the PR description.
- No test is weakened, skipped or dropped; every test that runs today runs after, on the same platforms.
- Each crate depends only on crates below it: `irsync-engine` uses `irsync-telemetry`, `irsync-platform` and the other workspace crates it already uses (`irsync-proto`, `irsync-glob`, `pbcap`), never `irsync`.
- No crate other than `irsync-platform` lists `nix`, `libc`, `windows-sys` or `winapi-util`, and no `src/` outside it names `target_os` (`crates/irsync/tests/platform_rule.rs` reads every manifest, so it covers the new crate by itself).
- The new crate: `version.workspace`, `rust-version.workspace`, `edition.workspace`, `license.workspace`, a `description`, `[lints] workspace = true`, no `publish = false`. Other crates depend on it through a `[workspace.dependencies]` entry with a path and a version, like `irsync-platform` and `irsync-telemetry` (`irsync-engine = { path = "crates/irsync-engine", version = "0.1.0-beta.7" }`; `.github/scripts/bump-version.py` keeps it in step). Its own dependencies on `irsync-proto`, `irsync-glob` and `pbcap` stay as `crates/irsync` has them today (path only); making them publishable is step 4.
- `#![deny(unsafe_code)]` on the crate root; the one `#[allow(unsafe_code)]` in `index.rs` keeps its `// SAFETY:` comment.
- Visibility: a `pub(crate)` or `pub(super)` item becomes `pub` only when code left in `crates/irsync` needs it (the compiler says which). Nothing else changes visibility.
- Re-exports: each moved module is re-exported once, under its old name. Nothing is re-exported under a second name.
- Moves are `git mv`, so history follows the files.
- After any change to `Cargo.lock`: `tools/sync-fuzz-lock.sh`, and commit both lock files.
- Commit messages: a short summary line, a blank line, a plain-English reason when it is not obvious. No attribution trailers of any kind.
- Before the push: `tools/ci.sh check` and `tools/ci.sh typecheck` pass.
- The PR's description says `Part of #463` (not `Closes`: the issue stays open until step 5).

## Rulings made while planning

- **`parts_of` and `split_path` go to a new engine module, `path_parts`,** with `Start` and the private helpers `split_path` calls. The spec offered `location` or `fs::paths`, but `fs::paths` lives in `irsync-platform` since step 1, and `location` is about parsing a sync's operands. Cost if wrong: one more `git mv` later.
- **`canonicalize_doc` and `canonicalize_without` move from `manage/mod.rs` to `manage/grants.rs`.** They call `grants::canonicalize` (daemon side), and their only callers are `manage/clients.rs` and `manage/config.rs`, both daemon side. This link was not in the spec's table. Cost if wrong: small; the compiler finds any caller left behind.
- **`benches/index.rs` stays in `crates/irsync`.** The spec sends it to the engine, but it includes `tests/common` for its whole-pull case, which spans every layer. That is the same reason the spec keeps the integration tests in `crates/irsync`. Task 4 updates the spec's sentence. Cost if wrong: the bench moves when the tests do.
- **`irsync-engine` has no default features.** `otel` is opt-in, and `crates/irsync`'s `otel` (default) turns it on. A mobile app then links no OpenTelemetry without having to know to turn a default off.
- **On the Windows lines of `tools/typecheck-targets`, `irsync-engine` is left out, like `irsync`.** CI's Windows job builds and lints it with the rest of the workspace. The comment on those lines names it.

## Review Focus

1. `irsync -vv` and `RUST_LOG=irsync=debug`: engine log lines must still appear once their target is `irsync_engine::…`. Pinned in Task 2 (filter tests with an `irsync_engine::` target).
2. `irsync --version` from a fresh build: the commit comes from the vergen `build.rs`, which moves to the engine. The binary must still report the commit, and `tools/ci.py`'s `touch` of the build script must follow it. Pinned in Task 3 (`tests/build_info.rs`, and a search for the old path).
3. `cargo build -p irsync --no-default-features`: no OpenTelemetry in the engine. With `otel` on, the client must still send its trace context in the hello. Pinned in Task 2 (`trace_context` tests) and Task 3 (`cargo tree` count, `tests/telemetry_trace.rs`).
4. `--features netsim` builds: the fault transport moves into the engine, so `crates/irsync`'s `netsim` must turn on the engine's. Pinned in Task 3 (`cargo test -p irsync --features netsim`, the netstress e2e tests).
5. Windows: the engine is only built there by CI. Its path-splitting tests for Windows paths move with `split_path` and must still run on every platform. Pinned in Task 1 (the tests move unchanged) and by CI's Windows job.

---

Branch: `463-engine-crate`, in the worktree `.claude/worktrees/463-split-crates`, from `main` after #465.

### Task 1: Cut the engine's links to code above it, in place

**Files:**
- Create: `crates/irsync/src/path_parts.rs`; `crates/irsync/tests/session_key.rs`
- Modify: `crates/irsync/src/resolve.rs` (lose `Start`, `split_path`, `drive`, `windows_start`, `first_and_rest`, `unc`, `parts_of`, `parts_for` and their tests), `crates/irsync/src/gc.rs:105,109`, `crates/irsync/src/daemon/inner.rs:203,219`, `crates/irsync/src/lib.rs`
- Modify: `crates/irsync/src/manage/mod.rs` and `manage/grants.rs` (`canonicalize_doc`, `canonicalize_without` move), `manage/clients.rs`, `manage/config.rs` (imports)
- Modify: `crates/irsync/src/cli/mod.rs:1421` (`impl SyncOptions` becomes a trait), every caller of `from_args`, `for_command`, `for_pair` (`program.rs`, `client/connect.rs`, about 30 files in `crates/irsync/tests`, `tests/common/mod.rs`, and `crates/irsync-stress` if it calls them)
- Modify: `crates/irsync/src/session/key.rs` (lose `session_key_depends_on_semantic_flags_only`), `crates/irsync/src/config/paths.rs` (lose the `daemon_lock` assertion of `no_state_place_is_refused`), `crates/irsync/src/daemon_lock.rs` (gain it), `crates/irsync/src/options.rs:2` (doc comment)

**Interfaces:**
- Produces: `crate::path_parts::{Start, split_path, parts_of}`, all `pub`. Their signatures stay as today: `split_path(path: &[u8], platform: Platform) -> (Start, Vec<&[u8]>)`, `parts_of(p: &Path) -> Vec<Vec<u8>>`.
- Produces: `pub trait FromArgs` in `crates/irsync/src/cli/mod.rs`, implemented for `SyncOptions`, with `fn from_args(args: &Args) -> SyncOptions`, `fn for_command(args: &Args) -> SyncOptions` and `fn for_pair(args: &Args, conn: &ConnArgs) -> SyncOptions` (all `-> Self` in the trait). The private helper `with` becomes a private free function in `cli/mod.rs`. Callers add `use crate::cli::FromArgs;` or `use irsync::cli::FromArgs;` and keep `SyncOptions::from_args(&args)`.

- [ ] **Step 1: `path_parts`.** Move the items listed above from `resolve.rs` into `path_parts.rs`, with their tests (`split_path` and `parts_for` cases, including the Windows ones) unchanged. `resolve.rs`, `gc.rs` and `daemon/inner.rs` use `crate::path_parts`. Run `cargo test -q -p irsync --lib -- path_parts resolve gc`. Expected: pass, with the same number of tests as before the move.

- [ ] **Step 2: `canonicalize_doc` and `canonicalize_without` into `manage/grants.rs`.** First check that their only callers are daemon-side: `rg -n 'canonicalize_(doc|without)' crates/irsync/src`. Expected: hits only in `manage/{mod,grants,clients,config}.rs`. Move them and fix the imports. Run `cargo test -q -p irsync --lib manage && cargo test -q -p irsync --test 'manage_*'`. Expected: pass.

- [ ] **Step 3: `FromArgs`.** Turn the `impl SyncOptions` block in `cli/mod.rs` into the trait above and add the imports. Run `cargo build -q --workspace --all-targets --all-features`. Expected: builds.

- [ ] **Step 4: Move the two tests that need code above the engine.**
  - `session_key_depends_on_semantic_flags_only` goes to `crates/irsync/tests/session_key.rs`, through `irsync::` paths.
  - The `daemon_lock::acquire(empty)` assertion of `config/paths.rs`'s `no_state_place_is_refused` goes to a test `acquire_refuses_no_state_place` in `daemon_lock.rs`, with the same assertion.
  - Reword the `options.rs` doc comment so it names no `crate::cli`; say the command line fills these in.
  - Run `cargo test -q -p irsync --test session_key && cargo test -q -p irsync --lib -- daemon_lock config::paths`. Expected: pass.

- [ ] **Step 5: Check that no engine file names code above it.** Run:

```sh
cd crates/irsync/src && rg -n 'crate::(cli|client|daemon|authz|resolve|autoexport|daemon_lock|daemon_addr|ssh|program)\b|crate::manage::(admin|clients|config|exports|grants)\b|crate::telemetry::(init|http|flame|otel|otel_bridge|one_line)\b' \
  session net plan.rs delta.rs hasher.rs index.rs scan.rs fs part_file.rs data_stream.rs delete.rs filter.rs signature.rs tree_hash.rs location.rs options.rs file_report.rs warm.rs gc.rs config identity.rs build_info.rs path_parts.rs manage/mod.rs manage/servers.rs manage/show.rs telemetry/sampler.rs
rg -n '\b(admin|clients|exports|grants)::' manage/mod.rs manage/servers.rs manage/show.rs
```

Expected: no output. (`telemetry::inject` and `set_parent` are Task 2's.)

- [ ] **Step 6: Commit** each cut on its own:
  - `Move path splitting out of resolve into path_parts`
  - `Move the grant canonicalizing helpers next to grants`
  - `Make SyncOptions' command-line constructors a trait of the CLI`
  - `Move the tests that need the CLI or the daemon lock out of engine code`

  Each with a line on why: the engine must not reach up into the daemon or the CLI.

### Task 2: Trace context in the engine; pin log filters

**Files:**
- Create: `crates/irsync/src/telemetry/trace_context.rs`
- Modify: `crates/irsync/src/telemetry/otel.rs` (lose `inject`, `extract`, `well_formed`, `set_parent` and the tests `trace_context_round_trips`, `malformed_context_is_ignored`), `crates/irsync/src/telemetry/mod.rs` (lose the stand-ins), `crates/irsync/src/program.rs` (tests), `crates/irsync/src/telemetry/init.rs` (tests)

**Interfaces:**
- Produces: `telemetry::trace_context`, which `telemetry/mod.rs` re-exports as `telemetry::{inject, set_parent}`.
  - `pub fn inject(span: &tracing::Span) -> (String, String)`
  - `pub fn set_parent(span: &tracing::Span, traceparent: &str, tracestate: &str)`
  - With `otel` on, the real functions. With it off, today's stand-ins: empty strings, and doing nothing. They move here from `telemetry/mod.rs`.
  - The file uses only `opentelemetry`, `opentelemetry_sdk::propagation`, `tracing-opentelemetry` and `tracing`. Task 3 moves it into the engine as it is.

- [ ] **Step 1: Split the trace context out of `otel.rs`** with its two tests, unchanged. Run `cargo test -q -p irsync --lib trace_context && cargo build -q -p irsync --no-default-features`. Expected: 2 tests pass; the build passes.

- [ ] **Step 2: Write the log filter tests.** In `program.rs`'s tests, add an `"irsync_engine::session"` arm to `filter_enables` and a test:

```rust
#[test]
fn irsync_filters_cover_the_engine_crate() {
    for spec in ["warn,irsync=info", "info,irsync=debug", "debug,irsync=trace,irsync::wire=off", "debug,irsync=trace"] {
        let level_ok = spec.contains("irsync=trace");
        assert_eq!(filter_enables(spec, "irsync_engine::session"), level_ok, "{spec}");
    }
    assert!(filter_enables("irsync=trace", "irsync_engine::session"));
}
```

In `init.rs`'s tests, add `sink_filter_covers_the_engine_crate`. It builds the `Targets` that `init.rs:134` builds, with level `DEBUG`, and asserts it enables a `DEBUG` event with target `irsync_engine::session` (`tracing::enabled!` under `with_default`, as `filter_enables` does). Also assert it does not enable target `other_crate`.

- [ ] **Step 3: Run them.** Run `cargo test -q -p irsync --lib -- irsync_filters_cover sink_filter_covers`. Expected: pass. tracing matches targets by prefix. If one fails, stop: the filters then need `irsync_engine` named beside `irsync`, and that changes output, so it goes back to the human.

- [ ] **Step 4: Commit** `Split the trace context out of the OTLP exporter` ("The engine sends and joins the trace context in the hello; the exporter sits above it.") and `Pin that irsync's log filters cover irsync_engine`.

### Task 3: The irsync-engine crate

**Files:**
- Create: `crates/irsync-engine/Cargo.toml`, `crates/irsync-engine/src/lib.rs`, `crates/irsync-engine/src/telemetry/mod.rs`
- Move (`git mv`, from `crates/irsync/src` to `crates/irsync-engine/src`, same relative path):
  - modules: `session/`, `net/`, `fs/`, `config/`
  - files: `plan.rs`, `delta.rs`, `hasher.rs`, `index.rs`, `scan.rs`, `part_file.rs`, `data_stream.rs`, `delete.rs`, `filter.rs`, `signature.rs`, `tree_hash.rs`, `location.rs`, `options.rs`, `file_report.rs`, `warm.rs`, `gc.rs`, `identity.rs`, `build_info.rs`, `path_parts.rs`
  - `manage/mod.rs`, `manage/servers.rs`, `manage/show.rs`
  - `telemetry/sampler.rs`, `telemetry/trace_context.rs`
  - `crates/irsync/build.rs` → `crates/irsync-engine/build.rs`
- Stay in `crates/irsync` until step 3 or 4: `cli/`, `client/`, `daemon/`, `daemon.rs`, `authz.rs`, `resolve.rs`, `autoexport.rs`, `daemon_lock.rs`, `daemon_addr.rs`, `ssh/`, `program/`, `program.rs`, `main.rs`, `manage/{admin,clients,config,exports,grants}.rs`, `telemetry/{init,http,flame,otel,otel_bridge,one_line}.rs`, `benches/`, `examples/`, `tests/`
- Create: a new `crates/irsync/src/manage/mod.rs`: `pub use irsync_engine::manage::*;` and `pub mod admin; pub mod clients; pub mod config; pub mod exports; pub mod grants;`. Drop those five declarations from the engine's copy.
- Modify: `crates/irsync/src/lib.rs`: `pub use irsync_engine::{build_info, config, data_stream, delete, delta, file_report, filter, fs, gc, hasher, identity, index, location, net, options, part_file, path_parts, plan, scan, session, signature, tree_hash, warm};` Keep the `platform`, `side` and `wtf8` re-exports as they are.
- Modify: `crates/irsync/src/telemetry/mod.rs`: `pub use irsync_engine::telemetry::*;` in place of `pub use irsync_telemetry::*;`, and no `sampler` declaration.
- Modify: root `Cargo.toml` (`[workspace.dependencies]`), `crates/irsync/Cargo.toml`, `tools/typecheck-targets`, `tools/ci.py:529` (`touch("crates/irsync-engine/build.rs")`), `fuzz/Cargo.toml` and `fuzz/fuzz_targets/{frame,relpath,delta}.rs` (`irsync-engine`, `irsync_engine::`), `Cargo.lock`, `fuzz/Cargo.lock`

**Interfaces:**
- Consumes: Task 1's `path_parts` and `FromArgs`; Task 2's `trace_context`.
- Produces: the crate `irsync_engine`.
  - Its modules are the moved ones above, plus `telemetry`, whose `mod.rs` is `pub use irsync_telemetry::*; pub mod sampler; mod trace_context; pub use trace_context::{inject, set_parent};`.
  - It also re-exports `pub use irsync_platform as platform;`, `pub use irsync_platform::wtf8;` and `pub use irsync_telemetry::side;`, so moved code keeps `crate::platform`, `crate::wtf8` and `crate::side`.
  - Every `irsync::X` path of today keeps working through `crates/irsync`'s re-exports.

- [ ] **Step 1: Create the crate and move the files.**
  - `Cargo.toml`:
    - description "The irsync sync engine: sessions, network, planning, files and config".
    - `[features]`: `otel = ["dep:opentelemetry", "dep:opentelemetry_sdk", "dep:tracing-opentelemetry"]`, `netsim` (today's list from `crates/irsync/Cargo.toml`), `test-hooks = []`. No `default`.
    - `[build-dependencies]` `vergen-gitcl`.
    - Dependencies: each one the moved files use, copied with its comment from `crates/irsync/Cargo.toml`.
    - Dev-dependencies: what the moved unit tests use, among them `tokio` with `test-util`, `tempfile`, and `opentelemetry_sdk` with `testing`.
  - Then remove from `crates/irsync/Cargo.toml` each dependency that no file left in `crates/irsync/src` names (check each with `rg -w`; mind the `dep:` names in features). Leave its dev-dependencies alone.
  - `crates/irsync/Cargo.toml` gains:
    - `irsync-engine = { workspace = true }`
    - `otel = [ …its own…, "irsync-engine/otel"]`
    - `netsim = [ …what is left…, "irsync-engine/netsim"]`
    - `test-hooks = ["irsync-engine/test-hooks"]`
  - `#![deny(unsafe_code)]` and the same comment as `crates/irsync/src/lib.rs` go at the top of the engine's `lib.rs`.

- [ ] **Step 2: Make it compile.** Run `cargo build -q --workspace --all-targets --all-features` and fix what it reports. The fixes allowed:
  - `pub(crate)`/`pub(super)` to `pub` for items code left in `crates/irsync` uses;
  - imports;
  - nothing else.

  A `#[cfg(test)]` item that a unit test left in `crates/irsync` needs is a defect to report, not to work around (none is expected: the two there, `full_key` and `Capture::path`, are used only by engine tests). Expected: builds with no warnings.

- [ ] **Step 3: Test both crates.** Run `cargo test -q -p irsync-engine --all-features && cargo test -q -p irsync --all-features --lib && cargo test -q -p irsync --test build_info --test telemetry_trace --test session_key`. Expected: all pass. If `build_info` reports a commit mismatch, `touch crates/irsync-engine/build.rs` and rerun (vergen does not rerun on a new HEAD in a worktree).

- [ ] **Step 4: Features.** Run:

```sh
cargo build -q -p irsync --no-default-features
cargo tree -p irsync --no-default-features -e normal | rg -c opentelemetry
cargo tree -p irsync-engine -e normal | rg -c opentelemetry
cargo test -q -p irsync --features netsim
cargo test -q -p irsync-netstress -- --include-ignored
```

Expected: builds; both counts are `0` (rg exits 1, which is fine); the tests pass.

- [ ] **Step 5: Tools, fuzz, lock files.**
  - Add `irsync-engine` to every non-Windows line of `tools/typecheck-targets`, and name it beside `irsync` in the comment about Windows.
  - Repoint the fuzz targets.
  - Then run:

    ```sh
    rg -n 'crates/irsync/build.rs' -g '!docs/superpowers/**' .
    tools/sync-fuzz-lock.sh && tools/ci.sh typecheck && cargo test -q --workspace --all-features --no-fail-fast
    ```

  - Expected: the `rg` finds nothing, and all the rest passes. The fuzz build itself runs in Task 4's full check.

- [ ] **Step 6: Commit**

```sh
git commit -am 'Move the sync engine into irsync-engine

Sessions, network, planning, files and config sit below the client,
the daemon and the CLI now. crates/irsync re-exports every moved module
under its old name, so the code above and the tests keep their paths.'
```

### Task 4: Docs, full run, PR

**Files:**
- Modify: every live doc that names a moved file under `crates/irsync/src/`: `AGENTS.md`, `book/src/contributing/{testing,netstress,netstress-internals,performance,website}.md`, `book/src/explanation/{networking,receiving-a-changed-file,transfer-algorithm}.md`, `site/tools/label_book.py`, `TODO.md`
- Modify: `crates/irsync-netstress/src/netlog.rs` test fixtures (the `irsync::session::…` and `irsync::net::…` targets in sample log lines become `irsync_engine::…`, as real logs now read; `irsync::wire` stays)
- Modify: `docs/superpowers/specs/2026-12-02-crate-split-design.md` ("The benchmark `benches/index.rs` goes to `irsync-engine`" → it stays with the tests, and why)
- Leave: `docs/superpowers/` records other than the design, `docs/NETSTRESS_DECISIONS.md` (a record), `CHANGELOG.md`

- [ ] **Step 1: Update the paths.** Run:

```sh
rg -n 'crates/irsync/src/(session|net|plan|delta|hasher|index|scan|fs|part_file|data_stream|delete|filter|signature|tree_hash|location|options|file_report|warm|gc|config|identity|build_info|path_parts|manage/(mod|servers|show)|telemetry/(sampler|trace_context))\b' \
  -g '!docs/superpowers/**' -g '!docs/NETSTRESS_DECISIONS.md' -g '!CHANGELOG.md' -g '!target' .
```

Point each hit at `crates/irsync-engine/src/…`, and keep relative links in the book working (`../../../crates/irsync-engine/…`). Then run the same command again. Expected: no output.

- [ ] **Step 2: Fixtures and the spec sentence.** Update them, then run `cargo test -q -p irsync-netstress --lib netlog`. Expected: pass.

- [ ] **Step 3: Full regression.** Run `tools/ci.sh check && tools/ci.sh typecheck`. Expected: both pass.

- [ ] **Step 4: Commit, push, open the PR.**

```sh
git commit -am 'Point the docs at irsync-engine'
```

Push and open a PR against `main`.
- Title: "Move the sync engine into irsync-engine".
- Body, with nothing else:
  - `Part of #463`;
  - the cut links (`path_parts`, the grant helpers, `FromArgs`, the two moved tests, the trace context);
  - one paragraph on log targets: they change to `irsync_engine::…`, while `irsync=…` filters and `irsync::wire` keep working, as tests pin;
  - the rulings above;
  - which runs passed locally.

## Later plans

Step 3 (`irsync-client`, `irsync-daemon`, `irsync-telemetry-sinks`), step 4 (`irsync-cli`, publish-readiness: the files that reach outside their crate, `repository` fields, `cargo package --workspace`) and step 5 (the open-issue audit) each get a plan once the step before is merged.
