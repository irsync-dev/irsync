# Crate split, steps 0 and 1: renames, irsync-platform, irsync-telemetry

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rename three tool crates, then move the platform module and the
recording half of telemetry out of `crates/irsync` into the crates
`irsync-platform` and `irsync-telemetry`, with no change anyone running
irsync can notice.

**Architecture:** Two PRs (issue #463). PR A, on the branch that holds
the design, renames `stress`, `netstress` and `multicall`. PR B
first cuts the links that point the wrong way while the code still sits in
`crates/irsync` (each cut tested in place), then moves files with
`git mv` into the new crates. `crates/irsync` re-exports the moved
modules under their old names (`pub use irsync_platform as platform;`),
so the rest of the code and the tests keep their paths.

**Tech Stack:** Rust 1.96 workspace, Cargo, cargo-nextest, `tools/ci.sh`
(Python, run by uv).

**Spec:** `docs/superpowers/specs/2026-12-02-crate-split-design.md`

## Global Constraints

- A move, not a rewrite: output, exit codes, config, protocol, metric
  names and labels, file layout on disk and binary names stay as they are.
- No test is weakened, skipped or dropped; every test that runs today
  runs after, on the same platforms.
- Each crate depends only on crates below it: `irsync-platform` uses
  none of ours; `irsync-telemetry` uses only `irsync-platform`.
- Only `irsync-platform` lists `nix`, `windows-sys` (and `jiff`, used
  only by `platform::local_time`) as dependencies.
- Every new crate: `version.workspace`, `rust-version.workspace`,
  `edition.workspace`, `license.workspace`, a `description`,
  `[lints] workspace = true`, no `publish = false`; path dependencies
  between workspace crates carry `version.workspace = true` as well.
- `#![deny(unsafe_code)]` on every crate root except `irsync-platform`;
  every `unsafe` block keeps its `// SAFETY:` comment.
- Moves are `git mv`, so history follows the files.
- After any change to `Cargo.lock`: `tools/sync-fuzz-lock.sh` and commit
  both lock files.
- Commit messages: a short summary line, a blank line, a plain-English
  reason when it is not obvious. No attribution trailers of any kind.
- Before each push: `tools/ci.sh check` and `tools/ci.sh typecheck` pass
  (PR A also `tools/ci.sh shell-scripts`; it touches shell scripts).
- Each PR's description says `Part of #463` (not `Closes`: the issue
  stays open until step 5).

## Review Focus

1. A `--paranoid` push of a regular file with setuid/setgid/sticky bits:
   `Freshness::of_stat` must give the same `mode` the old path did
   (`mode_of_kind(kind) | mode`), or every clone is seen as "changed"
   and skipped. Pinned in Task 2.
2. A Windows build and test run of the moved platform crate (the
   `windows/` half, `dir_tests/windows.rs`): it compiles on Linux
   only through `tools/ci.sh typecheck`. Pinned in Task 3 (typecheck
   targets list `irsync-platform`) and by CI's Windows job.
3. `cargo build -p irsync --no-default-features`: the `otel` code must
   not leak into `irsync-telemetry`. Pinned in Task 5.
4. `/metrics` while a transfer runs: `irsync_piece_buffers_total` and
   `irsync_piece_buffers_freed_total` must still be published once the
   pool reading is passed in. Pinned in Task 4.
5. Scripts and docs that run `cargo … -p stress`/`-p netstress` after
   the rename: a stale one fails only when someone runs it. Pinned in
   Task 1 by a search that must come back empty.

---

## PR A: renames (design step 0)

Branch: `463-split-crates` (worktree `.claude/worktrees/463-split-crates`),
which already holds the design, this plan and the empty `irsync-tui`;
they go into `main` with this PR.

### Task 1: Rename stress, netstress and multicall

**Files:**
- Move: `crates/stress` → `crates/irsync-stress`, `crates/netstress` →
  `crates/irsync-netstress`, `crates/multicall` → `crates/irsync-multicall`
- Modify: the three `Cargo.toml` (`name`; the `[[bin]]` names
  `irsync-stress`, `irsync-netstress`, `irsync-multi` stay),
  `crates/irsync-netstress/Cargo.toml` (dependency `irsync-stress`),
  `crates/irsync-multicall/Cargo.toml` (drop `publish = false`, drop
  "not released" from `description`), every `use stress::` /
  `stress::` in `crates/irsync-netstress/src` → `irsync_stress::`
- Modify: `.config/nextest.toml:29` (`binary_id(netstress::e2e)` →
  `binary_id(irsync-netstress::e2e)`), `tools/ci.py:81` (`WINDOWS_SCOPE`
  excludes `irsync-stress` and `irsync-netstress`) and the comments at
  `tools/ci.py:16,79,108`, `tools/tests/test_ci_script.py`,
  `tools/tests/test_stress_tools.py`, the scripts in
  `crates/irsync-stress/tools/` and `crates/irsync-netstress/tools/`,
  `crates/irsync-stress/tests/e2e.rs`, `AGENTS.md`,
  `docs/IRSYNC_HARNESS_DECISIONS.md`, and `book/src/contributing/`
  (`bug-hunting.md`, `filegen-internals.md`, `netstress.md`,
  `netstress-internals.md`, `setup.md`, `stress.md`, `testing.md`)
- Leave: `docs/superpowers/specs/` and `docs/superpowers/plans/` other
  than this plan and the design (records of past work)

**Interfaces:**
- Produces: packages `irsync-stress` (lib `irsync_stress`),
  `irsync-netstress`, `irsync-multicall`; binary names unchanged.

- [ ] **Step 1: Move the folders and rename the packages**

`git mv` each folder, then set `name` in each `Cargo.toml`. Update the
path dependencies that point at the old folders.

- [ ] **Step 2: Update every reference outside the records**

Run, and edit each hit except under `docs/superpowers/`:

```sh
rg -n --hidden -g '!target' -g '!.git' -g '!Cargo.lock' \
  '(-p|--package|--exclude)\s+(stress|netstress|multicall)\b|crates/(stress|netstress|multicall)\b|binary_id\(netstress|\bstress::|\bnetstress::'
```

- [ ] **Step 3: Check that nothing stale is left**

Run the command from Step 2 with `-g '!docs/superpowers/**'`.
Expected: no output.

- [ ] **Step 4: Lock files**

Run: `cargo metadata -q >/dev/null && tools/sync-fuzz-lock.sh`
Expected: `Cargo.lock` lists `irsync-stress`, `irsync-netstress`,
`irsync-multicall` and no `stress`, `netstress` or `multicall` package.

- [ ] **Step 5: Run the renamed crates' tests and the tool tests**

Run: `cargo test -q -p irsync-stress -p irsync-multicall && cargo test -q -p irsync-netstress -- --include-ignored && python3 -m unittest discover -s tools/tests`
Expected: all pass. (`cargo build --workspace` first if `irsync-stress`
complains of missing binaries; see AGENTS.md.)

- [ ] **Step 6: Full checks**

Run: `tools/ci.sh check && tools/ci.sh shell-scripts`
Expected: both pass.

- [ ] **Step 7: Commit, push, open the PR**

```sh
git commit -am 'Rename stress, netstress and multicall to irsync-*

The plain names are taken on crates.io (stress, multicall) or name a
tool that only makes sense for irsync (netstress). The binaries keep
their names.'
```

Push, open a PR against `main` with `Part of #463`, and get it merged
before PR B branches.

---

## PR B: irsync-platform and irsync-telemetry (design step 1)

Branch: `463-platform-telemetry` (worktree
`.claude/worktrees/463-platform-telemetry`), from `main` after PR A.
All paths below are under `crates/irsync/src/` unless they say otherwise.

### Task 2: Cut platform's links to engine code, in place

**Files:**
- Modify: `hasher.rs:147-180` (`Freshness`), `platform/mod.rs`,
  `platform/unix/clone.rs`, `platform/windows/clone.rs`, `scan.rs:288-293`,
  `session/sender/mod.rs` (the one caller of `clone_file*`), the 17
  callers of `Freshness::of` / `Freshness::of_entry`
- Test: `fs/meta.rs` (unit test, next to `stat_entry_with_ctime`),
  `platform/unix/clone.rs` tests

**Interfaces:**
- Produces, in `platform`: `pub struct Freshness` (fields unchanged:
  `size`, `mtime`, `ctime`, `inode`, `mode`, `uid`, `gid`);
  `impl Freshness { pub fn of_stat(st: &Stat) -> Freshness }`;
  `platform::clone::is_clone_dir(name: &[u8]) -> bool`;
  `Clones::clone_file(&self, full: &Path, open: impl Fn() -> io::Result<(File, Stat)>) -> io::Result<Option<Cloned>>`
  and `Clones::clone_file_beneath(&self, base: &Path, rel: &RelPath, open: impl Fn() -> io::Result<(File, Stat)>) -> io::Result<Option<Cloned>>`
  (same on Windows, where `open` is unused).
- Produces, in the engine: `hasher::freshness_of(item: &ScanItem) -> Freshness`,
  `hasher::freshness_of_entry(e: &FileEntry, ctime: (i64, u32)) -> Freshness`;
  `hasher` keeps `pub use crate::platform::Freshness;` and `scan` keeps
  `pub use crate::platform::clone::is_clone_dir;`.

- [ ] **Step 1: Write the failing equivalence test** in `fs/meta.rs`:

```rust
#[test]
fn freshness_of_a_stat_matches_its_entry() {
    // A regular file with setuid, setgid and sticky bits, a directory,
    // and a symlink: the kind's bits must be in `mode` both ways.
    for st in [stat(Kind::File, 0o7755), stat(Kind::Dir, 0o755), stat(Kind::Symlink, 0o777)] {
        let (entry, ctime) = stat_entry_with_ctime(&st, &RelPath::root());
        assert_eq!(Freshness::of_stat(&st), crate::hasher::freshness_of_entry(&entry, ctime));
    }
}
```

`stat(kind, mode)` is a local helper filling every other `Stat` field
with distinct non-zero values (size, ino, uid, gid, mtime, ctime).

- [ ] **Step 2: Run it to see it fail**

Run: `cargo test -q -p irsync --lib freshness_of_a_stat_matches_its_entry`
Expected: compile error, no `Freshness::of_stat` / `freshness_of_entry`.

- [ ] **Step 3: Move `Freshness` into `platform/mod.rs` and add `of_stat`**

`mode` is `mode_of_kind(st.kind) | st.mode`, `inode` is `st.ino`, the
rest field for field. Turn `Freshness::of` and `Freshness::of_entry` into
the two free functions in `hasher.rs` and update their callers.

- [ ] **Step 4: Run the test**

Run: `cargo test -q -p irsync --lib freshness_of_a_stat_matches_its_entry`
Expected: PASS.

- [ ] **Step 5: Make clone.rs stand alone**

In both `clone.rs`: `freshness()` becomes `Freshness::of_stat(st)`;
`clone_file`/`clone_file_beneath` take `open` as above and no longer
name `crate::fs::safe`; `is_clone_dir` moves from `scan.rs` into
`platform/{unix,windows}/clone.rs` beside `CLONE_DIR_PREFIX` (or
`platform/mod.rs` if the prefix is shared). The caller in
`session/sender/mod.rs` passes `|| crate::fs::safe::open_regular_nofollow_stat(full)`
or `|| crate::fs::safe::open_regular_beneath_stat(base, rel)`. The test at
`platform/unix/clone.rs:1034` compares against
`Freshness::of_stat(&<an lstat through platform>)` instead of
`fs::meta::lstat_entry_with_ctime`, and passes its own opener.

- [ ] **Step 6: Check that platform names no engine module**

Run: `rg -n 'crate::(fs|hasher|scan)::' crates/irsync/src/platform`
Expected: only `crate::fs::paths` (moves with platform in Task 3); no
`fs::safe`, `fs::meta`, `hasher` or `scan`.

- [ ] **Step 7: Run the tests**

Run: `cargo test -q --workspace --all-features --no-fail-fast`
Expected: all pass (the `paranoid_clone` tests included).

- [ ] **Step 8: Commit**

```sh
git commit -am 'Let the platform module stand without engine code

Freshness comes from a Stat directly, and the clone code is handed the
way to open the source instead of calling fs::safe. This is the last
thing platform needs from the rest of irsync before it becomes a crate.'
```

### Task 3: The irsync-platform crate

**Files:**
- Create: `crates/irsync-platform/Cargo.toml`, `crates/irsync-platform/src/lib.rs`
- Move (`git mv`): `platform/*` → `crates/irsync-platform/src/` (`mod.rs`
  becomes `lib.rs`' body; `unix/`, `windows/`, `dir_tests.rs`,
  `dir_tests/` keep their names), `wtf8.rs` →
  `crates/irsync-platform/src/wtf8.rs`, `fs/paths.rs` →
  `crates/irsync-platform/src/paths.rs`
- Modify: `lib.rs` (`#[allow(unsafe_code)] pub mod platform;` →
  `pub use irsync_platform as platform;`; `pub mod wtf8;` →
  `pub use irsync_platform::wtf8;`), `fs/mod.rs` (`pub mod paths;` →
  `pub use irsync_platform::paths;`), `crates/irsync/Cargo.toml` (add
  `irsync-platform`; remove `nix`, `windows-sys` and `jiff` if nothing
  else names them), `crates/irsync/tests/platform_rule.rs`,
  `tools/typecheck-targets`, `tools/ci.py` (`MIRI_PACKAGES`: the line
  `irsync --lib wtf8::` becomes `irsync-platform --lib wtf8::`, and its
  comment above), `tools/tests/test_ci_script.py` if it pins that line,
  `AGENTS.md` and `book/src/contributing/testing.md` ("The platform
  module": `crates/irsync/src/platform/` → `crates/irsync-platform/src/`)

**Interfaces:**
- Consumes: Task 2's `Freshness`, `clone_file*`, `is_clone_dir`.
- Produces: crate `irsync_platform` with the old module's items at its
  root, plus `irsync_platform::paths` (`RelPath` and the rest of
  `fs/paths.rs`) and `irsync_platform::wtf8`. Inside the crate,
  `crate::platform::X` becomes `crate::X`, `crate::fs::paths` becomes
  `crate::paths`, `crate::wtf8` stays.

- [ ] **Step 1: Make the rule test expect the new crate**

In `platform_rule.rs`, walk `src/` and `tests/` of every directory in
`crates/` except `crates/irsync-platform` (keep `crates/irsync/tests/common`
and the test file itself exempt), and add:

```rust
#[test]
fn only_the_platform_crate_depends_on_a_platform_api() {
    // nix, libc, windows-sys and winapi-util in any [dependencies],
    // [dev-dependencies] or [target.*.dependencies] of a crate other
    // than irsync-platform is a failure.
}
```

reading each `crates/*/Cargo.toml` with `toml` (already a dependency).
`winapi-util` may stay in a crate that has it today if it is not ours to
change; list any such exemption by name with the reason.

- [ ] **Step 2: Run it to see the new test fail**

Run: `cargo test -q -p irsync --test platform_rule`
Expected: `only_the_platform_crate_depends_on_a_platform_api` fails
naming `crates/irsync/Cargo.toml` (`nix`, `windows-sys`).

- [ ] **Step 3: Create the crate and move the files**

`Cargo.toml`: description "The operating system calls irsync makes, for
Unix and Windows"; dependencies `anyhow`, `dirs`, `tempfile` (for
`testutil`), `tokio`, `tracing`; `nix` and `windows-sys` with exactly
today's target sections and features from `crates/irsync/Cargo.toml`,
`jiff` under `cfg(windows)` as today; dev-dependencies whatever the moved
unit tests use. No `#![deny(unsafe_code)]`.

- [ ] **Step 4: Build and run the platform tests**

Run: `cargo test -q -p irsync-platform && cargo test -q -p irsync --test platform_rule`
Expected: both pass.

- [ ] **Step 5: Typecheck every platform**

Add `irsync-platform` to every line of `tools/typecheck-targets`,
Windows lines included. Run: `tools/ci.sh typecheck`
Expected: pass on all eight targets.

- [ ] **Step 6: Everyday run, Miri and lock files**

Run: `tools/sync-fuzz-lock.sh && cargo test -q --workspace --all-features --no-fail-fast && tools/ci.sh miri`
Expected: all pass; Miri runs `wtf8::` from `irsync-platform`.

- [ ] **Step 7: Commit**

```sh
git commit -am 'Move the platform module into an irsync-platform crate

Only this crate may depend on nix or windows-sys now, which the
compiler enforces. RelPath and wtf8 come along, as the platform code
names paths with them.'
```

### Task 4: Cut telemetry's links to engine code, in place

**Files:**
- Modify: `side.rs` (the `From<Side> for capture::Side` impl),
  `net/tap/capture.rs:371`, `telemetry/publish.rs:205-240`,
  `telemetry/init.rs:276`, `net/frame.rs:41-53`
- Test: `telemetry/publish.rs` (unit test)

**Interfaces:**
- Produces: `telemetry::publish::PoolUse { reused: u64, new: u64, full: u64 }`
  (moved from `net/frame.rs`; `net::frame::piece_pool_use() -> telemetry::publish::PoolUse`);
  `telemetry::publish::once(side: Side, pool: fn() -> PoolUse)`,
  `telemetry::publish::spawn(side: Side, pool: fn() -> PoolUse) -> JoinHandle<()>`;
  `side::capture_side(side: Side) -> capture::Side` in the engine, in
  place of the `From` impl.

- [ ] **Step 1: Write the failing test** in `telemetry/publish.rs`:

```rust
#[test]
fn once_publishes_the_pool_it_is_given() {
    let snapshotter = /* a metrics_util DebuggingRecorder installed locally */;
    fn pool() -> PoolUse { PoolUse { reused: 7, new: 3, full: 2 } }
    metrics::with_local_recorder(&recorder, || once(Side::Client, pool));
    // irsync_piece_buffers_total{side="client",source="pool"} == 7
    // irsync_piece_buffers_total{side="client",source="new"} == 3
    // irsync_piece_buffers_freed_total{side="client"} == 2
}
```

- [ ] **Step 2: Run it to see it fail**

Run: `cargo test -q -p irsync --lib once_publishes_the_pool_it_is_given`
Expected: compile error (`once` takes one argument).

- [ ] **Step 3: Pass the pool in**

Implement the signatures above; `init.rs` calls
`publish::spawn(side, crate::net::frame::piece_pool_use)`. Replace the
`From` impl with `capture_side` and its one caller.

- [ ] **Step 4: Run the test and the telemetry tests**

Run: `cargo test -q -p irsync --lib once_publishes_the_pool_it_is_given && cargo test -q -p irsync --test telemetry_debug --test telemetry_usage`
Expected: PASS.

- [ ] **Step 5: Check the recording half names no engine module**

Run: `rg -n 'crate::(net|config|session)' crates/irsync/src/telemetry/{meter,timing,process,publish,mod}.rs crates/irsync/src/side.rs`
Expected: no output (`mod.rs`'s `otel` re-exports name only
`telemetry::otel`).

- [ ] **Step 6: Commit**

```sh
git commit -am 'Hand the piece pool reading to telemetry instead of fetching it

The publisher no longer reaches into net, so it can move below the
engine.'
```

### Task 5: The irsync-telemetry crate

**Files:**
- Create: `crates/irsync-telemetry/Cargo.toml`, `crates/irsync-telemetry/src/lib.rs`
- Move (`git mv`): `telemetry/{meter,timing,process,publish}.rs` →
  `crates/irsync-telemetry/src/`, `side.rs` →
  `crates/irsync-telemetry/src/side.rs` (without `capture_side`, which
  stays in the engine, in `net/tap/capture.rs`), and from
  `telemetry/mod.rs` everything except the `otel` items and the module
  declarations of the files that stay (`Role`, `set_enabled`,
  `enabled`, `set_exporting`, `exporting`, `labels`, `Held`, `hold`,
  `PhaseKind`, `Phase`, `phase`) → `crates/irsync-telemetry/src/lib.rs`
- Stay in `crates/irsync/src/telemetry/` until step 3:
  `init`, `http`, `flame`, `one_line`, `otel`, `otel_bridge`,
  `sampler`, the `inject`/`set_parent` items
- Modify: `telemetry/mod.rs` (`pub use irsync_telemetry::*;` plus the
  modules that stay), `lib.rs` (`pub mod side;` →
  `pub use irsync_telemetry::side;`), `crates/irsync/Cargo.toml`,
  `tools/typecheck-targets`

**Interfaces:**
- Consumes: Task 4's `PoolUse`, `once`, `spawn`; `irsync_platform::{FD_COUNT, FdCount, process_usage}`.
- Produces: crate `irsync_telemetry` with modules `meter`, `timing`,
  `process`, `publish`, `side` and the items above at its root.
  `crate::telemetry::X` and `crate::side::Side` keep working in
  `crates/irsync` through the re-exports.

- [ ] **Step 1: Create the crate and move the files**

`Cargo.toml`: description "Records where irsync's time and bytes go:
per-session meters, span timings and process usage"; dependencies
`irsync-platform`, `metrics`, `tokio`, `tracing`,
`tracing-subscriber` (for the timing layer); dev-dependencies
`metrics-util` and whatever the moved unit tests use. No `otel` feature
and no OpenTelemetry crate.

- [ ] **Step 2: Build and test both crates**

Run: `cargo test -q -p irsync-telemetry && cargo test -q -p irsync --lib`
Expected: both pass.

- [ ] **Step 3: Build without default features**

Run: `cargo build -q -p irsync --no-default-features && cargo tree -p irsync-telemetry -e normal | rg -c opentelemetry`
Expected: the build passes; the count is `0` (rg exits 1, which is fine).

- [ ] **Step 4: Typecheck, lock files, everyday run**

Add `irsync-telemetry` to every line of `tools/typecheck-targets`. Run:
`tools/sync-fuzz-lock.sh && tools/ci.sh typecheck && cargo test -q --workspace --all-features --no-fail-fast`
Expected: all pass.

- [ ] **Step 5: Commit**

```sh
git commit -am 'Move the recording half of telemetry into irsync-telemetry

Meters, span timings, process usage and the publisher sit below the
engine now. Logging setup and the exporters stay until they move to
irsync-telemetry-sinks.'
```

### Task 6: Package check, full run, PR

**Files:**
- Modify: `tools/ci.py` (the `check` job), `tools/tests/test_ci_script.py`

**Interfaces:**
- Produces: a `check` step that runs
  `cargo package -p irsync-platform -p irsync-telemetry -p irsync-tui -p irsync-glob -p pbcap`
  (every crate that can be packed today, built from its packed files;
  not `--no-verify`). The list grows with each later step until it is
  `--workspace`.

- [ ] **Step 1: Write the failing tool test** in `tools/tests/test_ci_script.py`:
  the `check` job's command list contains a `cargo package` call naming
  `irsync-platform` and `irsync-telemetry`, following the file's
  existing style for asserting a job's commands.

- [ ] **Step 2: Run it to see it fail**

Run: `python3 -m unittest discover -s tools/tests -k package`
Expected: FAIL.

- [ ] **Step 3: Add the step to `tools/ci.py`**

- [ ] **Step 4: Run it**

Run: `python3 -m unittest discover -s tools/tests && cargo package -q -p irsync-platform -p irsync-telemetry -p irsync-tui -p irsync-glob -p pbcap`
Expected: pass; each crate packs and builds from its packed files.

- [ ] **Step 5: Full regression**

Run: `tools/ci.sh check && tools/ci.sh typecheck`
Expected: both pass.

- [ ] **Step 6: Commit, push, open the PR**

```sh
git commit -am 'Check that the new crates pack and build on their own'
```

Push and open a PR against `main`: title "Move platform and the
recording half of telemetry into crates of their own", body `Part of
#463` and a short list of the cut links (Freshness, the clone opener,
the pool reading, capture_side).

## Later plans

Steps 2 (`irsync-engine`), 3 (`irsync-client`, `irsync-daemon`,
`irsync-telemetry-sinks`, with the engine's own `otel` feature for
`inject`/`set_parent`), 4 (`irsync-cli`, the publish-readiness work for
the files that reach outside their crate) and 5 (the open-issue audit)
get a plan each once the step before is merged.
