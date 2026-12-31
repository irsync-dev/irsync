# ADR-0069: Core maintainers' arm64 Linux, Mac and FreeBSD jobs on dedicated runners too

- **Status:** Accepted. Amended by
  [DRAFT-1391-dedicated-arm64-windows-runners](DRAFT-1391-dedicated-arm64-windows-runners.md):
  arm64 Windows jobs move to dedicated runners too.
- **Date:** 2026-12-24
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`
- **Issues:** [#1164](https://github.com/irsync-dev/irsync/issues/1164)
- **Pull requests:** [#1165](https://github.com/irsync-dev/irsync/pull/1165)
- **Supersedes:** none. It amends
  [ADR-0066](ADR-0066-dedicated-runners.md), which stays in force for
  everything this record does not change.

## Summary

The dedicated runners of ADR-0066 now include arm64 Debian machines and
arm64 Macs and arm64 FreeBSD machines. A core maintainer's arm64 Linux
jobs and Mac job go to them, by the same rule and through the same table of
labels as the x86_64 jobs, and `freebsd.yml` started by hand builds arm64
FreeBSD natively too. Everyone else's jobs, and every prerelease run, stay
on GitHub's runners.

## Context

ADR-0066 sent only the x86_64 Linux and FreeBSD jobs to dedicated runners,
and left "Windows, macOS and every arm64 job" on GitHub's: there were no
others. It named arm64 runners as a later step, for which "the rule then
gains an output". These runners now exist, set up outside this repository
with the same gate:

- 2 Debian 13 arm64 `large`: 4 cores, 10 GB of memory, 80 GB of disk.
- 2 macOS 26 arm64 `large`: 5 cores, 14 GB of memory, 80 GB of disk.
  Homebrew belongs to the user `runner`, which has `sudo` without a
  password; rustup, rsync and Node.js come from Homebrew, in
  `/opt/homebrew/bin`. System Integrity Protection is off.
- 2 FreeBSD 14 arm64 `large`.

Like the others, they run one job at a time and are not wiped between
jobs. The Mac matters most: GitHub is often short of arm64 Macs, which is
why the Mac has a workflow of its own (`macos.yml`, #1107).

### Requirements

- One rule and one table: no job may name our runners in any other way.
  The table's names are outputs and appear in expressions, so they use
  `_`, not `-` (`freebsd_arm64`).
- Every moved job keeps the same form: our labels when `dedicated` is
  `true`, else the GitHub runner it names today.
- What we ship is still built on GitHub's runners.

### Out of scope

- The released arm64 FreeBSD tarball. `prerelease-extra.yml` still
  cross-builds it on Linux (#718) and calls `freebsd.yml` for x86_64 only,
  in GitHub's VM, as before: what we ship is built on GitHub's runners.

## Options considered

### Option 1: Two more outputs of the same rule

`dedicated-runners.py` prints `arm64`, `macos` and `freebsd_arm64` next
to `large`, `small` and `freebsd`.

- **Good:** the rule, its tests and its switch stay the same.
- **Bad:** none found.
- **Cost to build:** two lines in the table, the workflows' expressions,
  tests.
- **Cost to reverse:** drop the two outputs and the expressions.

### Option 2: Do nothing

- **Good:** nothing to change.
- **Bad:** the arm64 runners stand idle while the maintainers' pull
  requests wait for GitHub's arm64 Linux machines and Macs.

### Comparison

Option 1 is ADR-0066's own plan.

## Decision

`.github/scripts/dedicated-runners.py` gains three lines in its table:

```
arm64=["self-hosted","zrh","debian-13","arm64","large"]
macos=["self-hosted","zrh","macosx-26","arm64","large"]
freebsd_arm64=["self-hosted","zrh","freebsd-14","arm64","large"]
```

Our Mac's system label is `macosx-26`, not `macos-26`. `macos-26` is
the label of GitHub's own Mac: a runner of ours with it could take jobs
meant for GitHub's, and the other way round.

These jobs move, in addition to ADR-0066's table:

| Job | Today | Dedicated |
|---|---|---|
| `check` aarch64-unknown-linux-musl (`check.yml`) | ubuntu-26.04-arm | arm64 |
| `release-build` aarch64-unknown-linux-musl | ubuntu-26.04-arm | arm64 |
| `macos.yml`'s `check` aarch64-apple-darwin | macos-26 | macos |
| `freebsd.yml` aarch64-unknown-freebsd, started by hand | not built | freebsd_arm64 |

- `ci.yml`'s `changes` job passes `arm64` on. `macos.yml`'s own
  `changes` job runs the same rule step and passes `dedicated` and
  `macos` on. It sets no `NOT_DEDICATED`: a prerelease run has its Mac
  in `ci.yml` and never runs `macos.yml`.
- A prerelease run stays on GitHub's runners, its Mac and its
  aarch64-unknown-linux-gnu job included: there `dedicated` is
  `false`, as before.
- `freebsd.yml`'s build gains an arm64 entry only when the run goes to
  the dedicated runners. Our arm64 FreeBSD runners build it natively, at
  full speed, with the same `freebsd-vm.sh --here` step as x86_64. GitHub
  cannot offer that: its runners can only emulate an arm64 FreeBSD VM,
  which took over two hours (ADR-0043). In GitHub's VM, and so in a call
  from `prerelease-extra.yml`, the build stays x86_64 only.
- Windows stays on GitHub's runners.

## Consequences

### What gets better

- The core maintainers' arm64 jobs and their Mac no longer wait for
  GitHub's scarce runners.
- arm64 FreeBSD can be built natively, with FreeBSD's own toolchain, which
  the cross-build of the release does not cover (ADR-0043, decision 7).

### What gets worse, or harder

- `check.yml` must work on a Mac that keeps what earlier jobs left. It
  detaches the FAT32 and exFAT volumes a job that died left attached, at
  the start and at the end, as the Linux side unmounts its own. It installs
  Homebrew's rsync only when it is missing, and unpacks pandoc over an old
  copy without asking. On GitHub's Macs it does what it did before.

### Risks

- A tool the Mac's steps expect on the `PATH` (`brew`, `rustup`) is
  missing there: the job fails at once. The runners' setup must keep
  `/opt/homebrew/bin` on the runner service's `PATH`.
- The final link of irsync needs a lot of memory (fat LTO): it was killed
  in a 6 GB VM (#696). The arm64 FreeBSD runners need enough for it.
- When the dedicated runners are down, `DEDICATED_RUNNERS=off` sends new
  runs to GitHub's, as before.

## Impact

- **Users:** none.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** the same gate and the same rule as ADR-0066.
- **Platforms:** CI only: arm64 Linux, the Mac and arm64 FreeBSD.
- **Dependencies:** none.
- **Performance:** shorter waits for the core maintainers' runs.
- **Documentation:** AGENTS.md, `book/src/contributing/build-pipeline.md`
  and `book/src/contributing/setup.md`.

## Implementation

The table in `.github/scripts/dedicated-runners.py`, the `runner` and
`runs-on` expressions in `ci.yml`, `macos.yml` and `freebsd.yml`, the
build matrix of `freebsd.yml`, and the Mac's steps in `check.yml`.

### How we will know it works

- `test_release_scripts.py` checks the three new lines, and that no label
  list holds `macos-26`.
- `test_workflow_policy.py` checks the expressions, `macos.yml`'s rule
  step, the Mac's cleanup in `check.yml`, `freebsd.yml`'s two build
  lists, and `freebsd-vm.sh --here` on arm64.
- A core maintainer's first pull request after the merge runs its arm64
  and Mac jobs on our runners.

### When to revisit

When Windows runners of our own come, or when the released arm64 FreeBSD
tarball could be built on our runners instead of cross-built.

## References

- [ADR-0066](ADR-0066-dedicated-runners.md)
- [#1107](https://github.com/irsync-dev/irsync/issues/1107): why the Mac
  has a workflow of its own.
