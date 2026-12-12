# ADR-0040: Every version text comes from esh-version

- **Status:** Accepted
- **Date:** 2026-12-12
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:client`, `area:protocol`, `area:fileset`, `area:telemetry`, `area:tests`
- **Issues:** [#637](https://github.com/irsync-dev/irsync/issues/637), [#462](https://github.com/irsync-dev/irsync/issues/462)
- **Pull requests:** none yet
- **Supersedes:** none

## Summary

Every irsync program reports its version the same way, like
`cargo --version`: `0.4.0 (3acc79c0c 2026-11-05)`, with `-dirty` after
the commit when tracked files had changes. The text and its parts come
from the `esh-version` crate's `git_info!` and `git_version!` macros.
vergen and `crates/irsync-engine/build.rs` go away.

## Context

`irsync` names its commit, through vergen in `irsync-engine/build.rs` and
`build_info.rs`: `0.4.0 (ae5ebe5)` or `0.4.0 (ae5ebe5, dirty)`. The other
programs (`filegen`, `fileset`, `irsync-stress`, `irsync-netstress`,
`pbwalk`) give clap's bare `version`, which is `CARGO_PKG_VERSION` only,
so a stress run or a bug report can't tell which build of them ran.

irsync uses more than the text. `release_tag`
(`crates/irsync-cli/src/ssh/release.rs`) counts a build as a release only
when the commit is known and the tree was clean, and the protocol's
`BuildInfo` message and the "session started" traces carry version,
commit and dirty flag as separate fields.

vergen also misses a commit made in a git worktree: it watches `HEAD`,
but a commit moves the branch's ref, which lives in the main checkout's
`.git` ([#462](https://github.com/irsync-dev/irsync/issues/462)).

esh-version 0.2.2 adds `git_info!(pub mod build)`, which writes a module
of constants: `VERSION`, `LONG_VERSION` (the same text as
`git_version!()`), `COMMIT_ID`, `SHORT_COMMIT_ID`, `DIRTY` (an
`Option<bool>`: unknown is `None`, never clean) and `COMMIT_DATE`, all
from one run of git. It watches `HEAD`, the branch's ref, `packed-refs`
and the index, and reads `.cargo_vcs_info.json` in a packaged crate, so
the build of a packed crate with no `.git`
([ADR-0038](ADR-0038-one-job-per-crate.md)) still works. See esh's
ADR-002 and ADR-004.

## Decision

- **`irsync-engine`** calls `esh_version::git_info!` once, in
  `build_info.rs`. `BuildInfo::current()` is built from its constants:
  `version` from `VERSION`, `commit` from `SHORT_COMMIT_ID` (or
  "unknown"), `dirty` from `DIRTY`, and a new `date` from `COMMIT_DATE`.
  `LONG_VERSION` is `build::LONG_VERSION`, plus ` [netsim]` in a fault
  build ([ADR-0025](ADR-0025-network-fault-testing.md)). `build.rs`, the
  `vergen-gitcl` dependency and the vergen placeholder handling go.
- **`BuildInfo`'s `Display`** gives esh-version's format, so a peer's
  build prints like our own: `version (commit[-dirty][ date])`, or just
  `version` when the commit is unknown.
- **The protocol's `BuildInfo`** gets a field for the commit date. irsync
  has no users yet, so the message changes without a compatibility path.
  The "starting irsync" and "session started" traces log the date too.
- **`release_tag`** needs a known commit, `dirty == Some(false)` and a
  commit date. Until now an unknown dirty state passed; with esh-version
  it only happens when `git status` fails, and such a build should not
  count as a release. A build from a packaged crate knows its commit from
  `.cargo_vcs_info.json` but not its date, so its version text can never
  match the release binary's: it is not a release either, as under
  vergen, where its commit was unknown.
- **The other programs** set clap's `version` from
  `esh_version::git_version!()` in their own crate, so their `--version`
  shows the same text as `irsync`'s.
- **Long version, so a record says which build wrote it:** OpenTelemetry's
  `service.version` and fileset's stored `tool_version`.
- **Plain version, because it names a release:** the SSH installer
  script, the release tag, the CHANGELOG heading check and the tests built
  on them.
- Until esh-version 0.2.2 is on crates.io, the branch takes esh-version
  from git (lambdanature/esh, branch `82-git-info-module`). `cargo deny`
  refuses a git source, so the pull request waits for the release and
  switches to it first.

## Approaches considered

- **Parts from esh-version** (chosen): `git_info!` gives every part from
  the same run of git as the text, so they can't disagree.
- **Parse the `git_version!()` text** with esh-version 0.2.1: no change
  to esh, but irsync would depend on the layout of another crate's text,
  and 0.2.1 counts a failed `git status` as clean.
- **Keep vergen for the parts, esh-version for the text:** two runs of git
  that can disagree, and #462 stays.

## What changed later

- **2026-12-12:** a build from a packaged crate counts as a release again.
  The SSH install checks compare version and commit without the date, so
  `release_tag` no longer needs one
  ([ADR-0041](ADR-0041-publish-crates-to-crates-io.md)).

## Consequences

- The text changes: a 9-character commit instead of 7, the commit date,
  and `-dirty` instead of `, dirty`. The SSH install check compares the
  remote's `irsync --version` with our own, so both sides change
  together.
- Each crate that calls the macros runs git when it compiles, and Cargo
  rebuilds it after a commit or a checkout.
- A commit in a worktree now reaches the build, which should fix #462.
- `release_tag` no longer treats an unknown dirty state as a release.
- Cargo also rebuilds the crates that call the macros after `git add`,
  as esh-version watches the index; vergen only watched `HEAD`.
