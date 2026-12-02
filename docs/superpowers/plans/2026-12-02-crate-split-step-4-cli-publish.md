# Crate split, step 4: irsync-cli and publish readiness

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Move the command line out of `crates/irsync` into `irsync-cli`, leave `crates/irsync` as the `irsync` binary and its tests, and make every workspace crate packable, with no change anyone running irsync can notice.

**Architecture:** One PR (issue #463, design step 4). It works like steps 2 and 3:
- Task 1 makes the CLI files, in place, name the crates they use instead of `crate::…`.
- Task 2 fixes every file that reaches outside its crate.
- Task 3 moves the CLI with `git mv`.
- Task 4 turns `crates/irsync` into a binary that calls `irsync_cli::main()`, with its tests, benchmark and examples naming the crates directly.
- Task 5 gives every crate what publishing needs and makes `tools/ci.sh check` pack the whole workspace.
- Task 6 updates the docs and opens the PR.

**Tech Stack:** Rust 1.96 workspace, Cargo, cargo-nextest, `tools/ci.sh` (Python, run by uv).

**Spec:** `docs/superpowers/specs/2026-12-02-crate-split-design.md`:
- the rows of `irsync` and `irsync-cli` in "The crates" and "Where today's code goes";
- "Features";
- "Tests";
- "Publishing";
- "Build, tools and docs that name `crates/irsync`".

Step 3's plan, `docs/superpowers/plans/2026-12-02-crate-split-step-3-client-daemon-sinks.md`, shows the pattern.

## Global Constraints

- A move, not a rewrite. Output, exit codes, config, protocol, metric names and labels, file layout on disk, and the binary names and packages that build them stay as they are. The `irsync` package still builds the `irsync` binary.
- **Log targets change, as in steps 2 and 3.** Moved CLI code logs under `irsync_cli::…`. What must keep working: the filters irsync sets itself, `RUST_LOG=irsync=debug`, and the literal target `irsync::wire`. Task 1 extends the existing filter test.
- No test is weakened, skipped or dropped. Every test that runs today runs after, on the same platforms.
- Each crate depends only on crates below it. `irsync-cli` uses `irsync-client`, `irsync-daemon`, `irsync-telemetry-sinks`, `irsync-engine`, `irsync-telemetry` and `irsync-platform`. Nothing but `irsync` and `irsync-multicall` uses `irsync-cli`.
- Only `irsync-platform` lists `nix`, `libc`, `windows-sys` or `winapi-util`, and no `src/` outside it names `target_os`. `crates/irsync/tests/platform_rule.rs` covers new crates by itself.
- Manifests:
  - Every crate has `version`, `rust-version`, `edition`, `license` and `repository` from the workspace, its own `description`, and `[lints] workspace = true`.
  - No crate in the workspace says `publish = false`. `fuzz/` is outside the workspace and keeps its own.
  - Every dependency on a workspace crate goes through a `[workspace.dependencies]` entry with a path and the workspace version, like `irsync-engine = { path = "crates/irsync-engine", version = "0.1.0-beta.7" }`. `.github/scripts/bump-version.py` keeps those versions in step.
- `#![deny(unsafe_code)]` on the `irsync-cli` root, with the same comment as `crates/irsync/src/lib.rs`. `crates/irsync/src/main.rs` keeps the deny too.
- Visibility: a `pub(crate)` or `pub(super)` item becomes `pub` only when another crate needs it (the compiler says which).
- Moves are `git mv`, so history follows the files.
- After any change to `Cargo.lock`, run `tools/sync-fuzz-lock.sh` and commit both lock files.
- Commit messages: a short summary line, a blank line, a plain-English reason when it is not obvious. No attribution trailers of any kind.
- Before the push: `tools/ci.sh check` and `tools/ci.sh typecheck` pass.
- The PR description says `Part of #463`; step 5 (the issue audit) closes it.

## Rulings made while planning

- **`crates/irsync` becomes a binary only.** Its `lib.rs` and `telemetry/mod.rs` go, and its tests, benchmark and examples name the crates directly (`irsync_engine::session`, `irsync_cli::cli::Args`, …), as "Tests" in the design says: `irsync` gets every library crate as a dev-dependency.
  - The alternative was to keep `lib.rs` re-exporting everything. That would publish every module a second time under `irsync::`.
  - Cost: a large mechanical rewrite of about 95 test files (Task 4), which the compiler checks.
- **`proto/` moves into `crates/irsync-proto/proto/`.** The design left this to the builder: keep a copy with a test that the two match, or move it.
  - Only `irsync-proto`'s build reads these files. The others are `pbwalk`'s and `capture.rs`'s tests, `tools/wireshark`, the book's links and `site.yml`'s path filter.
  - One copy means a protocol change edits one place.
  - Cost: `proto/` leaves the repository root, so every reader repoints.
- **The release key and the installer template get a copy inside the crate that includes them**, as the design says:
  - `crates/irsync-engine/src/release-keys.pub`;
  - `crates/irsync-cli/src/ssh/irsync-installer.sh.in`.

  A test in `crates/irsync/tests/packed_copies.rs` checks each is byte for byte the file under `packaging/`. That test lives with the integration tests, because a packed crate has no `packaging/` to compare with.
- **The minisign test fixtures move to `crates/irsync-engine/tests/fixtures/minisign/`,** next to the signature code whose unit tests read them. The integration tests in `crates/irsync` read them from there, since tests are not built from the packed crate.
- **Features:**
  - `irsync-cli` has `otel` by default, as the design says, plus `netsim` and `test-hooks`, each forwarded to every crate below that has it.
  - `irsync` depends on `irsync-cli` with `default-features = false` and forwards all three, so `--no-default-features` on `irsync` still drops OpenTelemetry.
  - `irsync-multicall` depends on `irsync-cli` with its defaults, as it depends on `irsync` today.
- **`irsync-cli`'s modules keep their names** (`cli`, `program`, `ssh`), and `lib.rs` adds `pub use program::main;`, so `irsync_cli::main()` is what the design names.
- **`irsync-netstress` depends on `irsync-engine`** (feature `netsim`) instead of `irsync`. It only reads the profile names, from `irsync_engine::net::netsim`.
- **Two open ends from earlier steps are folded in:**
  - The six `cargo doc` warnings about links to private items (three in the CLI, three in the client and daemon) lose their links. Their text stays.
  - `is_clone_dir` is reachable under one name too many. `irsync-platform` stops re-exporting `is_clone_dir` and `CLONE_DIR_PREFIX` from its `clone` modules. Callers use the crate root. The engine's `scan::is_clone_dir` stays, as the design says.

## Review Focus

1. The `irsync` binary that tests run (`CARGO_BIN_EXE_irsync`) must still be built with `test-hooks`. Tests such as `ssh_release` and `onboard_e2e` fake the release download through it. Once `crates/irsync` has no library, the feature reaches the binary only through the `irsync-cli` dev-dependency. Pinned in Task 4 (those tests, plus a `cargo tree -e features -i irsync-cli` check).
2. `cargo build -p irsync --no-default-features` must link no OpenTelemetry, now that `irsync-cli` has `otel` by default. Pinned in Task 3 (the `cargo tree` count).
3. A crate packed by `cargo package` has no `.git`. The engine's vergen build script must still build there, and the binary built from the repository must still report its commit. Pinned in Task 5 (`cargo package --workspace`) and Task 4 (`tests/build_info.rs`).
4. After `proto/` moves, `tools/wireshark/open-capture.py` and the book's links must still find the files. Pinned in Task 2 (the script's path check and a link check), and by the site build.
5. Windows: `irsync-cli` holds the `cfg(windows)` paths of `ssh/` and the progress screen. Pinned in Task 3: `irsync-cli` joins every line of `tools/typecheck-targets` that lists `irsync-engine`, x86_64 Windows included.

---

Branch: `463-cli-crate`, in the worktree `.claude/worktrees/463-split-crates`, from `main` after #474.

Paths that move to `irsync-cli`, all under `crates/irsync/src`: `cli/`, `program/`, `program.rs` and `ssh/`.

The path map Tasks 1 and 4 apply:

| Old path | New path |
|---|---|
| `build_info config data_stream delete delta file_report filter fs gc hasher identity index location net options part_file path_parts plan scan session signature tree_hash warm platform side wtf8` | `irsync_engine::…` |
| `telemetry`, except the items below | `irsync_engine::telemetry::…` |
| `telemetry::{init, http, flame, one_line, otel, otel_bridge, OtlpConfig, Telemetry, TelemetryConfig}` | `irsync_telemetry_sinks::…` |
| `client` | `irsync_client` |
| `daemon authz resolve autoexport daemon_lock daemon_addr manage` | `irsync_daemon::…` |
| `cli program ssh` | `irsync_cli::…` (Task 4 only; in Task 1 they stay `crate::…`) |

### Task 1: CLI code names the crates it uses, in place

**Files:**
- Modify: every file under `crates/irsync/src/{cli,program,ssh}` and `crates/irsync/src/program.rs`
- Modify, for the doc warnings:
  - `crates/irsync/src/cli/progress/state.rs:520`
  - `ssh/client.rs:440`
  - `ssh/onboard.rs:173`
  - `crates/irsync-client/src/connect.rs` (the link to `load_client_key`)
  - `crates/irsync-daemon/src/manage/{clients,config}.rs` (the links to `moved_grant_notes`)
- Modify, for `is_clone_dir`: `crates/irsync-platform/src/{unix,windows}/clone.rs`, `crates/irsync-engine/src/scan.rs:6`, `crates/irsync-engine/src/session/sender/mod.rs:2027`

**Interfaces:**
- Produces: CLI files whose `crate::` paths name only `crate::{cli, program, ssh}`, for Task 3.

- [ ] **Step 1: Rewrite the paths.** In the CLI files, apply the path map, written with `crate::` in place of `irsync::`, to every path except `crate::{cli, program, ssh}`. That includes `use crate::{…}` groups, which you split, and doc links. `crate::daemon_addr` becomes `irsync_daemon::daemon_addr`. Run `cargo build -q --workspace --all-targets --all-features && cargo build -q -p irsync --no-default-features`. Expected: builds, with no warnings.

- [ ] **Step 2: Check.** Run `cd crates/irsync/src && rg -o --no-filename 'crate::\w+' cli program program.rs ssh | sort -u`. Expected: only `crate::cli`, `crate::program` and `crate::ssh`. Anything else is a link this plan missed: stop and report it.

- [ ] **Step 3: Pin the log filter.** In `program.rs`'s tests, add `irsync_cli::program` to `SPLIT_TARGETS` (and give `filter_enables` its arm). Run `cargo test -q -p irsync --lib -- irsync_filters_cover`. Expected: pass.

- [ ] **Step 4: The doc warnings.** Each of the six doc comments keeps its text, with the private item's name in backticks but no link brackets. Run `for p in irsync irsync-client irsync-daemon; do cargo doc -q -p $p --no-deps; done 2>&1 | rg -c '^warning'`. Expected: `0` (rg exits 1).

- [ ] **Step 5: `is_clone_dir` under fewer names.**
  - Drop `pub use crate::{is_clone_dir, CLONE_DIR_PREFIX};` from both `clone.rs` files. Code inside them uses `crate::…`, and `unix/clone.rs`'s doc link points at `crate::CLONE_DIR_PREFIX`.
  - `scan.rs:6` becomes `pub use crate::platform::is_clone_dir;`.
  - `sender/mod.rs:2027` calls `crate::platform::is_clone_dir`.
  - Run `cargo build -q --workspace --all-targets --all-features && cargo test -q -p irsync-engine scan && cargo test -q -p irsync-platform`. Expected: pass.
  - Then run `rg -n 'clone::(is_clone_dir|CLONE_DIR_PREFIX)' crates`. Expected: no output.

- [ ] **Step 6: Commit** each on its own:
  - `Name the crates the CLI uses`
  - `Pin that irsync's log filters cover irsync_cli`
  - `Drop doc links to private items`
  - `Reach is_clone_dir from the platform crate's root only`

### Task 2: Files that reach outside their crate

**Files:**
- Create: `crates/irsync-engine/src/release-keys.pub` (copy of `packaging/signing/release-keys.pub`) and `crates/irsync/src/ssh/irsync-installer.sh.in` (copy of `packaging/installer/irsync-installer.sh.in`; Task 3 moves it)
- Create: `crates/irsync/tests/packed_copies.rs`
- Modify: `crates/irsync-engine/src/signature.rs:37,152`, `crates/irsync/src/ssh/installer.rs:18`
- Move (`git mv`): `crates/irsync/tests/fixtures/minisign/` → `crates/irsync-engine/tests/fixtures/minisign/`
- Modify: `crates/irsync/tests/cli.rs:1512`, `crates/irsync/tests/common/release.rs:7,38`
- Move (`git mv`): `proto/` → `crates/irsync-proto/proto/`
- Modify:
  - `crates/irsync-proto/build.rs`
  - `crates/pbwalk/src/lib.rs:977` and `crates/pbwalk/src/schema.rs:85`
  - `crates/irsync/tests/capture.rs:32,54`
  - `tools/wireshark/open-capture.py` and `tools/wireshark/README.md`
  - `.github/workflows/site.yml:26`
  - every live doc that links into `proto/` (`rg -n '\bproto/' book docs/IRSYNC_DECISIONS.md crates --glob '!target'` finds them; leave `docs/superpowers/`, `CHANGELOG.md` and other records alone)
- Modify: `book/src/contributing/releasing.md`, where it says how to change the release keys: change the copy in `crates/irsync-engine/src/release-keys.pub` too, and `packed_copies` fails until they match.

**Interfaces:**
- Produces: `include_str!("release-keys.pub")` in `signature.rs`, and `include_str!("irsync-installer.sh.in")` in `ssh/installer.rs`.
- Produces: `packed_copies.rs` with tests `release_key_copy_matches_packaging` and `installer_copy_matches_packaging`. Each reads both files from `env!("CARGO_MANIFEST_DIR")` and asserts the bytes are equal, with a message naming the command that fixes it (`cp packaging/… crates/…`). Task 3 updates the installer copy's path.

- [ ] **Step 1: Write `packed_copies.rs`** against the copies' paths before they exist. Run `cargo test -q -p irsync --test packed_copies`. Expected: FAIL, the copies are missing.

- [ ] **Step 2: Make the copies** with `cp`, and point the two `include_str!` at them. Run `cargo test -q -p irsync --test packed_copies && cargo test -q -p irsync-engine signature`. Expected: pass.

- [ ] **Step 3: Move the minisign fixtures** and repoint their three readers. Run `cargo test -q -p irsync-engine signature && cargo test -q -p irsync --test cli --test ssh_release --test onboard_e2e`. Expected: pass.

- [ ] **Step 4: Move `proto/`.**
  - Repoint each reader in the Files list:
    - `irsync-proto/build.rs` reads `proto` under its own manifest directory;
    - `pbwalk`'s tests read `../irsync-proto/proto`.
  - In `open-capture.py`, `PROTO` must still resolve to a directory that holds `irsync/capture/v1/record.proto`.
  - Run:

```sh
cargo build -q --workspace --all-targets --all-features
cargo test -q -p irsync-proto && cargo test -q -p pbwalk && cargo test -q -p irsync --test capture
python3 -c "import runpy,os; g=runpy.run_path('tools/wireshark/open-capture.py', run_name='x'); assert os.path.isfile(os.path.join(g['PROTO'], 'irsync/capture/v1/record.proto'))"
rg -n '\.\./\.\./\.\./proto|\(\.\./\.\./proto|[^-/]proto/irsync' book docs/IRSYNC_DECISIONS.md tools crates .github -g '!target'
```

  Expected: the build and tests pass, the Python line exits 0, and `rg` prints nothing. If `open-capture.py` runs its work at import, check `PROTO` another way and say how in the report.

- [ ] **Step 5: Commit** each on its own:
  - `Keep copies of the release key and installer inside their crates`
  - `Move the minisign test fixtures next to the signature code`
  - `Move proto/ into irsync-proto`

  Each gets a line on why: `cargo package` packs only what is inside a crate.

### Task 3: The irsync-cli crate

**Files:**
- Create: `crates/irsync-cli/Cargo.toml`, `crates/irsync-cli/src/lib.rs`
- Move (`git mv`): `crates/irsync/src/{cli,program,ssh}` and `program.rs` → `crates/irsync-cli/src/`, same relative paths (the installer copy moves with `ssh/`)
- Modify:
  - `crates/irsync/src/lib.rs`: `pub mod cli; pub mod program; pub mod ssh;` become `pub use irsync_cli::{cli, program, ssh};`, until Task 4 removes the file
  - `crates/irsync/src/main.rs`: `irsync_cli::main()`
  - `crates/irsync/Cargo.toml`
  - `crates/irsync-multicall/Cargo.toml` and `src/main.rs`: `irsync-cli` and `irsync_cli::main()`
  - root `Cargo.toml`
  - `tools/typecheck-targets`
  - `crates/irsync/tests/packed_copies.rs` (the installer copy's new path)
  - `Cargo.lock`, `fuzz/Cargo.lock`

**Interfaces:**
- Consumes: Task 1's rewritten files, and Task 2's installer copy.
- Produces: the crate `irsync_cli`:
  - `pub mod cli`, `pub mod program` and `pub mod ssh`, plus `pub use program::main;`;
  - features `default = ["otel"]`, plus `otel`, `netsim` and `test-hooks`, each forwarded to every crate below that has it.

- [ ] **Step 1: Create the crate and move the files.**
  - Description: "irsync's command line: arguments, output, progress, and pairing and setup over ssh".
  - Dependencies: each one the moved files use, copied with its comment from `crates/irsync/Cargo.toml`.
  - Dev-dependencies: what their unit tests use.
  - If a unit test is behind `test-hooks`, add the self dev-dependency the engine has.
  - `crates/irsync`'s manifest:
    - gains `irsync-cli = { workspace = true, default-features = false }`;
    - forwards `otel`, `netsim` and `test-hooks` to it;
    - keeps `default = ["otel"]`;
    - drops the dependencies no file left in its `src/` names. A dependency that only its tests and examples name moves to `[dev-dependencies]`.

- [ ] **Step 2: Make it compile** with the fixes steps 2 and 3 allowed: visibility, as in the Global Constraints, and imports. Run `cargo build -q --workspace --all-targets --all-features`. Expected: builds, with no warnings.

- [ ] **Step 3: Test.** Run:

```sh
cargo test -q -p irsync-cli --all-features
cargo test -q -p irsync --all-features --no-fail-fast
cargo test -q -p irsync-multicall
cargo build -q -p irsync --no-default-features
cargo tree -p irsync --no-default-features -e normal | rg -c opentelemetry
cargo tree -q -p irsync -e features --features test-hooks,netsim -i irsync-cli | rg 'irsync-cli feature'
```

Expected: the tests pass; the count is `0` (rg exits 1); the last command shows lines for both `netsim` and `test-hooks`. If `build_info` reports a commit mismatch, run `touch crates/irsync-engine/build.rs` and run it again.

- [ ] **Step 4: Tools and lock files.** Add `irsync-cli` to every line of `tools/typecheck-targets` that lists `irsync-engine`, and to the comment's list of crates left out on arm64 Windows. Run `tools/sync-fuzz-lock.sh && tools/ci.sh typecheck`. Expected: passes.

- [ ] **Step 5: Commit**

```sh
git commit -am 'Move the command line into irsync-cli

Arguments, plain output, progress and the ssh setup sit in a library of
their own now, above the client, daemon and sinks. The irsync package
builds the binary from it.'
```

### Task 4: crates/irsync is the binary and its tests

**Files:**
- Delete: `crates/irsync/src/lib.rs`, `crates/irsync/src/telemetry/mod.rs`
- Modify: `crates/irsync/src/main.rs` (`#![deny(unsafe_code)]` with its comment, and `fn main() { irsync_cli::main() }`)
- Modify: every file in `crates/irsync/tests` (including `tests/common`), `crates/irsync/benches` and `crates/irsync/examples` that names `irsync::`
- Modify: `crates/irsync/Cargo.toml` (dev-dependencies), `crates/irsync-netstress/Cargo.toml` and `src/profile.rs:89`

**Interfaces:**
- Consumes: the crates of steps 1 to 3, and Task 3's `irsync_cli`.
- Produces: `irsync` with no library target. Its `[dev-dependencies]` hold every library crate a test names:
  - `irsync-cli` with `default-features = false, features = ["test-hooks"]`;
  - `irsync-engine`, `irsync-client` and `irsync-daemon`, each with `test-hooks` where it has the feature;
  - `irsync-telemetry-sinks`, `irsync-telemetry` and `irsync-platform`.

  This replaces the self dev-dependency `irsync = { path = "." … }`, which goes away. No dev-dependency turns on `otel`, so `--no-default-features` still reaches the test builds.

- [ ] **Step 1: Rewrite the paths** with the path map: `irsync::X` becomes the new path, `use irsync::{…}` groups are split, and doc comments follow. Then delete the two files and drop the self dev-dependency. Run `cargo build -q -p irsync --all-targets --all-features && cargo build -q -p irsync --all-targets --no-default-features`. Expected: builds, with no warnings.

- [ ] **Step 2: Check.** Run `rg -n '\birsync::' crates/irsync/tests crates/irsync/benches crates/irsync/examples crates/irsync-netstress crates/irsync-stress | rg -v '"irsync::wire"|irsync::wire'`. Expected: no output. Log target strings like `"irsync::wire"` stay.

- [ ] **Step 3: netstress.** `irsync-netstress` depends on `irsync-engine = { workspace = true, features = ["netsim"] }` instead of `irsync`, and `profile.rs` uses `irsync_engine::net::netsim::ProfileName`. Run `cargo test -q -p irsync-netstress --lib`. Expected: pass.

- [ ] **Step 4: Test.** Run:

```sh
cargo test -q -p irsync --all-features --no-fail-fast
cargo test -q -p irsync --test ssh_release --test onboard_e2e --test build_info
cargo test -q -p irsync --features netsim
cargo test -q -p irsync-netstress -- --include-ignored
cargo bench -q -p irsync --no-run
cargo tree -q -p irsync -e features --features test-hooks -i irsync-cli | rg 'irsync-cli feature "test-hooks"'
```

Expected: all pass, and the last command prints a line. The second command runs without `--all-features`, as a contributor would, so it shows that `test-hooks` reaches the binary through the dev-dependency alone.

- [ ] **Step 5: Commit**

```sh
git commit -am 'Make crates/irsync the binary and its tests

The integration tests name the crates they test, so irsync has no
library of its own that re-exports everything a second time.'
```

### Task 5: Every crate can be packed

**Files:**
- Modify: root `Cargo.toml`:
  - `[workspace.package]` gains `repository = "https://github.com/irsync-dev/irsync"`;
  - `[workspace.dependencies]` gains an entry with a path and version for each of `irsync-cli`, `irsync-proto`, `irsync-glob`, `pbcap`, `pbwalk`, `fileset`, `filegen` and `irsync-stress`.
- Modify: every `crates/*/Cargo.toml`:
  - `repository.workspace = true`;
  - a `description` where there is none: `filegen`, `fileset`, `irsync`, `irsync-glob`, `irsync-netstress`, `irsync-proto`, `irsync-stress`, `pbcap`, `pbwalk`;
  - every `path = "../…"` dependency becomes `{ workspace = true, … }`, keeping its features and `optional`;
  - `crates/irsync` loses `publish = false` and the comment above it.
- Modify: `tools/ci.py:560-565` (`cargo package --locked --allow-dirty --workspace`; drop the comment that says the list grows), and `tools/tests/test_ci_script.py` if it checks that list.

- [ ] **Step 1: Descriptions.** Write each one as one plain sentence of what the crate is, from its `lib.rs` or `main.rs` doc comment. For example, `pbcap`: "Writes and reads length-delimited protobuf capture files". `irsync`: "Fast file sync over flaky networks: the irsync program" — take the wording from `README.md`'s first line if it says it better.

- [ ] **Step 2: Manifests and workspace entries.** Run:

```sh
rg -n 'path = "\.\./' crates/*/Cargo.toml
rg -L 'repository.workspace' crates/*/Cargo.toml
rg -L '^description' crates/*/Cargo.toml
rg -n 'publish' crates/*/Cargo.toml
```

Expected: no output from any of them.

- [ ] **Step 3: Pack the workspace.** Change `tools/ci.py`, then run `cargo package --locked --allow-dirty --workspace`. Expected: every crate packs and builds from its packed files, `irsync-engine` included, whose vergen build script finds no `.git` there. If a crate fails because a file reaches outside it, that is a link this plan missed: stop and report it with the file.

- [ ] **Step 4: Tests and lock files.** Run `tools/sync-fuzz-lock.sh && python3 -m unittest tools.tests.test_ci_script && cargo test -q -p irsync --test build_info`. Expected: pass. Then run `.github/scripts/bump-version.sh` in its check or dry-run mode, if it has one (see its usage), to see that it finds the new workspace entries. Otherwise run its tests (`rg -l bump-version .github/scripts/tests tools/tests`).

- [ ] **Step 5: Commit**

```sh
git commit -am 'Make every crate packable

Each crate has a description and repository, depends on the others by
path and version, and tools/ci.sh check packs the whole workspace, so a
file that reaches outside its crate fails there.'
```

### Task 6: Docs, full run, PR

**Files:**
- Modify: every live doc that names a moved path:
  - `crates/irsync/src/{cli,program,ssh,lib.rs,telemetry}`;
  - `crates/irsync/Cargo.toml` where it means the CLI's features;
  - `irsync::…` module paths in contributor docs.

  Known places are `TODO.md:331,407` and `book/src/contributing/netstress-internals.md:83`. Step 1 finds the rest.
- Leave: `docs/superpowers/` records, `docs/NETSTRESS_DECISIONS.md`, `CHANGELOG.md`

- [ ] **Step 1: Update the paths.** Run:

```sh
rg -n 'crates/irsync/src/|irsync::(cli|program|ssh|session|net|config|platform)\b' AGENTS.md TODO.md book docs site crates --glob '!target' -g '!docs/superpowers/**' -g '!docs/NETSTRESS_DECISIONS.md' -g '!CHANGELOG.md' -g '!*.rs'
```

Point each hit at its crate. Then run the command again. Expected: only lines about the log target `irsync::wire` and about log filters like `irsync=debug`.

- [ ] **Step 2: Full regression.** Run `tools/ci.sh check && tools/ci.sh typecheck && tools/ci.sh release-build`. Expected: all pass. `release-build` shows the release still builds the `irsync` binary from the `irsync` package.

- [ ] **Step 3: Commit, push, open the PR.**

```sh
git commit -am 'Point the docs at irsync-cli and the moved protos'
```

Push and open a PR against `main`.
- Title: "Move the command line into irsync-cli and make every crate packable".
- Body, with nothing else:
  - `Part of #463`;
  - what moved where;
  - that `crates/irsync` is now the binary and its tests;
  - the files that reached outside their crates and what happened to each;
  - one paragraph on log targets;
  - the rulings above, and any made while building;
  - which runs passed locally.

## Later plans

Step 5 (the open-issue audit) runs once this PR is merged. It needs no plan file: the design's step 5 says what to do.
