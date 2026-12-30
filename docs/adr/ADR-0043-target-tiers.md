# ADR-0043: Test every target by its tier

- **Status:** Accepted
- **Date:** 2026-12-13
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:packaging`, `os:freebsd`, `os:macos`, `os:windows`
- **Issues:** [#683](https://github.com/irsync-dev/irsync/issues/683), [#692](https://github.com/irsync-dev/irsync/issues/692), [#696](https://github.com/irsync-dev/irsync/issues/696), [#718](https://github.com/irsync-dev/irsync/issues/718), [#1107](https://github.com/irsync-dev/irsync/issues/1107)
- **Pull requests:** [#689](https://github.com/irsync-dev/irsync/pull/689), [#1114](https://github.com/irsync-dev/irsync/pull/1114)
- **Supersedes:** none

## Summary

Each target irsync is built for has a tier. The tier says when its tests
run and what a failure there stops:

- **Tier 1:** tested on every pull request and every push to `main`. A
  failure blocks the merge and the release. A Mac job that GitHub never
  started, for want of a runner, blocks only the release (decision 8).
- **Tier 2:** tested in every prerelease run (nightly, or by hand) and in
  the release gate. A failure fails the prerelease run and blocks the
  release, but never a merge.
- **Tier 3:** built, not tested, in a prerelease-extra run, which starts
  by hand. A failure blocks nothing.

Every target of every tier also compiles, with clippy and warnings as
errors, on every pull request (`tools/ci.sh typecheck`), and a failure
there blocks the merge.

Targets are named by their Rust target triple: architecture, OS and,
where there is a choice, the C library.

| Target | Tier | Why | Runner |
| --- | --- | --- | --- |
| `x86_64-unknown-linux-musl` | 1 | What we ship for most Linux servers | `ubuntu-26.04` |
| `aarch64-unknown-linux-musl` | 1 | What we ship for ARM Linux servers | `ubuntu-26.04-arm` |
| `x86_64-pc-windows-msvc` | 1 | What we ship for most Windows machines | `windows-2025` |
| `aarch64-pc-windows-msvc` | 1 | What we ship for ARM Windows machines | `windows-11-arm` |
| `aarch64-apple-darwin` | 1 | What we ship for every Mac sold today | `macos-26` |
| `x86_64-unknown-linux-gnu` | 2 | Not shipped, but what contributors and `cargo install` build | `ubuntu-26.04` |
| `aarch64-unknown-linux-gnu` | 2 | Not shipped, but what `cargo install` builds on ARM Linux | `ubuntu-26.04-arm` |
| `x86_64-apple-darwin` | 3 | Intel Macs are no longer sold | `macos-26-intel` |
| `x86_64-unknown-freebsd` | 3 | Few users; GitHub has no FreeBSD runner, so it runs in a VM from a third-party action | FreeBSD VM on `ubuntu-26.04` |
| `aarch64-unknown-freebsd` | 3 | Few users; no GitHub runner can run its VM at full speed, so it is cross-built on Linux and its binary never runs | `ubuntu-26.04`, cross-built |

| Run | Started by | Tiers |
| --- | --- | --- |
| `ci.yml` | each pull request and push to `main` | Tier 1, plus `typecheck` for every tier |
| `prerelease.yml` | nightly for `main` and each `release-X.Y` branch with a commit in the last 90 days (`nightly.yml`), or by hand | Tier 1 and 2, and every release file, built by `release.yml` as a dry run |
| `prerelease-extra.yml` | by hand only | Tier 3, built only: the release build script, the x86_64 FreeBSD tarball in a VM and the arm64 one cross-built |
| Release gate | by hand | Tier 1 and 2 |

## Context

Before this decision every target CI ran blocked a merge, and the targets
were picked by runner rather than by what ships:

- Pull requests tested `x86_64-unknown-linux-gnu`, which is not shipped.
  The Linux builds that are, `x86_64-unknown-linux-musl` and
  `aarch64-unknown-linux-musl`, ran their tests only in the release gate.
  A bug that shows only on musl, where the C code of the dependencies
  (bundled SQLite, aws-lc) is built with `musl-gcc` and DNS lookup, the
  allocator and static linking all differ, was found at release time.
- Intel Macs and both FreeBSD targets were only compiled, by hand
  (`tools/ci.sh typecheck`), or tested by hand (`freebsd.yml`, x86_64).
- The runners were `-latest` labels, which GitHub moves to a new OS on
  its own schedule.

## Decision

1. **The tiers and runners above.** This table is where a target's tier
   is decided; `ci.yml`, `macos.yml`, `check.yml`, `prerelease*.yml`, `freebsd.yml`
   and `.github/scripts/tests/test_workflow_policy.py` follow it.
2. **Each runner is the newest standard GitHub runner for its OS and CPU,
   named by its version.** Moving to a new OS version is then a change of
   its own, not something GitHub does on a release day. `release-build`
   in `ci.yml` and `[dist.github-custom-runners]` in
   `dist-workspace.toml` name the same runners, so the release is built
   where it is tested. `macos-26-intel` is the last Intel image GitHub
   will offer: macOS 26 is the last macOS for Intel Macs.
3. **One check, called per target.** `check.yml` runs `tools/ci.sh check`
   for one target on one runner. `ci.yml`'s `check` job calls it for Tier
   1 (`macos.yml` for the Mac, decision 8), and for Tier 2 too when `inputs.plan` is set: in the release gate
   (`vX.Y.Z`) and in a prerelease run (`prerelease`).
4. **Tier 3 is built, not tested** (#696). `prerelease-extra.yml` runs
   the release build script (`packaging/dist/build.sh`) for
   `x86_64-apple-darwin`, and `freebsd.yml` runs
   `tools/ci.sh freebsd-build` in a FreeBSD VM. A failing Tier 3 job shows
   red, but the run passes. The first runs with tests showed why: Homebrew
   has no ready-made rsync or pandoc for Intel Macs and built them from
   source past the job's hour, and the emulated arm64 FreeBSD VM ran for
   hours. The build still shows that the target compiles and links its C
   code, and the script starts `irsync --version` once.
   One exception (amended 2026-12-30, #1304): in the FreeBSD VM,
   `freebsd-build` first runs the three tests of
   `crates/irsync-platform/src/dir_tests/fat.rs` on a FAT32 volume the
   script makes. What FreeBSD's FAT driver answers cannot be seen on any
   other system, and the tests take seconds.
5. **`typecheck` on every pull request.** `tools/ci.sh typecheck` runs
   clippy for every line of `tools/typecheck-targets`, which now lists
   the two `-linux-gnu` targets too. It needs no C compiler for the
   other platforms and runs nothing, so it takes minutes on one Linux
   runner.
6. **Prerelease runs build the release files.** `prerelease.yml` calls
   `release.yml` with the tag `dry-run`, which builds every release file
   and keeps it on the run. `.github/scripts/release-yml.sh` adds a
   `workflow_call` trigger to what dist writes. Its `host` job, the only
   one that writes, runs only for a real tag; GitHub still asks the caller
   to grant what that job asks for. Releasing from such a run is
   [#692](https://github.com/irsync-dev/irsync/issues/692), which also adds
   the Intel Mac release files and `release-extra.yml` for Tier 3.
7. **arm64 FreeBSD is cross-built on Linux** (#696; amended 2026-12-19,
   #718). GitHub has no FreeBSD runners, and none of its runners can run
   an arm64 FreeBSD VM on its own CPU: the x86_64 ones can only emulate
   arm64, and the arm64 ones have no KVM, so the VM is emulated there
   too. Emulated, the build took over two hours, and its final link was
   killed for want of memory. So this decision first left the target
   without a tier.

   Since #718 it is Tier 3 again, built another way: `tools/ci.sh
   freebsd-cross` builds it on an `ubuntu-26.04` runner in minutes, in
   `prerelease-extra.yml`. Ubuntu's clang and lld compile and link it
   against FreeBSD's own base system for arm64 (`base.txz` of the newest
   FreeBSD 14, pinned by SHA-256), with the same release build script
   and packing as `freebsd-build`, so the tarball looks like the x86_64
   one. Unlike every other target, its binary never runs: QEMU's user mode
   runs FreeBSD programs only on a BSD host. The build script checks
   instead that each binary is an arm64 FreeBSD program and that irsync
   holds its version. Nor does it build with FreeBSD's own compiler, as
   `cargo install` on FreeBSD does; `tools/ci.sh freebsd-build` on an
   arm64 FreeBSD machine still covers that.
8. **A Mac job that never started does not block a merge** (added
   2026-12-22, [#1107](https://github.com/irsync-dev/irsync/issues/1107)). GitHub is short of arm64 Macs and cancels a job
   it finds none for after about 15 minutes. That says nothing about the
   change, yet it failed `CI result`, and the job had to be run again by
   hand until a Mac was free. The run now passes with a warning. A Mac job
   that started and did not pass still fails it. A pull request run
   without its Mac job does not record its tree as tested, so the push to
   `main` runs the builds again. A prerelease run still needs the Mac, so
   nothing is released without its tests on macOS.

   GitHub fails the whole run a job is in when it finds no runner for it,
   even with `continue-on-error` (tried in [#1114](https://github.com/irsync-dev/irsync/pull/1114)). So the Mac's job is
   in a workflow of its own, `macos.yml`, and `CI result` waits for that
   run and looks up how the job ended. **Bad:** the macOS run itself still
   turns red without a Mac, `CI result` holds a Linux runner while it
   waits, and when Macs stay scarce, a break on macOS can reach `main` and
   show only in a later run or in the nightly prerelease run.

## Approaches considered

- **Every target blocks every merge, as before.** A slow or rarely used
  runner holds up every merge, and adding a target makes every merge
  slower and more fragile.
- **Tier 2 on every pull request, without blocking.** Tried first in #689:
  a red job that `CI result` counts as passed is easy to miss, and a
  pull request merged with one records its tree as tested, so the push
  to `main` skips the rerun. Running Tier 2 nightly instead shows a
  failure within a day, in a run that fails.
- **Tier 3 nightly as well.** It would spend the scarce macOS and the
  slow FreeBSD VM runs every night on targets no release waits for.
- **Rust's tier model.** Rust's Tier 2 only builds on every change and
  runs no tests; its Tier 3 may not even build. Ours keep the same three
  names but promise more: every tier builds on every change (`typecheck`),
  Tier 2 runs the full tests before every release, and Tier 3 makes its
  release build whenever asked, without tests. A reader who knows Rust's tiers should not read ours as
  theirs. Where we differ from Rust's placement, it is because we ship
  musl and not glibc: Rust has the `-linux-gnu` targets in Tier 1 and the
  `-linux-musl` ones in Tier 2, and we have it the other way round.

## Consequences

- The shipped Linux builds are tested on every pull request.
- A pull request no longer tests glibc. A break there shows in the next
  nightly prerelease run, or in a contributor's own `cargo test`.
- Every target is tested on one OS version, the runner's. Older versions
  are not tested: Windows 10 and Server 2022, macOS before 26, Ubuntu
  before 26.04 and FreeBSD after 14. "Supported" in the book means
  "should work there", not "tested there".
- `windows-2025` and `windows-11-arm` put the workspace on an NTFS
  `D:` drive, as a CI run showed in December 2026. The `windows` job
  runs the ReFS tests only if a later image has a ReFS volume with room
  ([#694](https://github.com/irsync-dev/irsync/issues/694)).
- arm64 FreeBSD is built by CI but never started. A binary that links
  but cannot start there, for want of a library or a system call, is
  found by a user.
- No test runs on an Intel Mac, and on FreeBSD only the three on a FAT32
  volume (decision 4). A bug that shows only
  there, at run time, is found by a user. The release build script does
  run `irsync --version`, so a binary that cannot start is still caught,
  except on arm64 FreeBSD.
- The FreeBSD runs depend on `vmactions/freebsd-vm` and the images it
  downloads, and can fail for reasons outside irsync. Tier 3 keeps that
  from holding anything up.
- The jobs are named by target. `CI result` is the only required check,
  so the branch ruleset is untouched.
