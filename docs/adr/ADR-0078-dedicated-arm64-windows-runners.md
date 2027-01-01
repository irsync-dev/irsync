# ADR-0078: Core maintainers' arm64 Windows jobs on dedicated runners too

- **Status:** Accepted. Since 2027-01-01 only the tests (`windows`) use our
  arm64 Windows runners; `release-build` is back on GitHub's. With both jobs
  on two runners, the release build waited a median of 35 minutes for one (at
  most 89), and arm64 Windows ended last in 27 of 29 runs.
- **Date:** 2026-12-31
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`
- **Issues:** [#1391](https://github.com/irsync-dev/irsync/issues/1391)
- **Pull requests:** [#1397](https://github.com/irsync-dev/irsync/pull/1397)
- **Supersedes:** none. It amends
  [ADR-0069](ADR-0069-dedicated-arm64-runners.md), which stays in force for
  everything this record does not change.

## Summary

The dedicated runners now include two arm64 Windows machines. A core
maintainer's two arm64 Windows jobs go to them, by the same rule and through
the same table of labels as before. x86_64 Windows stays on GitHub's runners
until our x86_64 machines have better disks.

## Context

ADR-0069 left Windows on GitHub's runners because there were no others, and
named Windows runners of our own as the reason to look again. There are now
two for each processor, set up outside this repository with the same gate:

- 2 Windows 11 arm64 `large`: 4 cores, 10 GB of memory, 160 GB of disk.
- 2 Windows 11 x86_64 `large`. They share their disks with the x86_64 Linux
  runners, and those disks sometimes freeze for up to 164 s
  ([#1254](https://github.com/irsync-dev/irsync/issues/1254)), which can fail
  any test with a time limit.

They run one job at a time and are not wiped between jobs. Windows and the
home folders are on `C:`, the checkout and the builds on `D:`, as the paths in
`ci.yml` expect.

On 2026-12-31 both arm64 jobs ran at once on the two arm64 runners, with an
empty build folder and 12 GB of memory each:

| Job | GitHub's runner | Ours |
|---|---:|---:|
| `windows` aarch64-pc-windows-msvc | about 17 min | 13 min |
| `release-build` aarch64-pc-windows-msvc | about 13 min | 10 min |

### Requirements

- One rule and one table, as in ADR-0069: no job names our runners in any
  other way.
- A job finds nothing of an earlier one that changes its result.
- What we ship is still built on GitHub's runners.

### Out of scope

- The x86_64 Windows jobs, `windows-scripts` included.

## Options considered

### Option 1: The two arm64 jobs

- **Good:** it moves the slowest release build and frees two of
  GitHub's slots per run.
- **Bad:** two runners serve all core maintainers' runs, so jobs can wait for
  one. GitHub's Windows runners start at once today.
- **Cost to build:** one line in the table, two expressions, the kept build
  folder on Windows, tests.
- **Cost to reverse:** drop the output and the expressions.

### Option 2: All Windows jobs

- **Good:** frees up to five slots per run.
- **Bad:** the x86_64 tests would run on the disks of #1254, for a gain of a
  few minutes.

### Option 3: Do nothing

- **Good:** nothing to change, and no waiting.
- **Bad:** our Windows runners stand idle.

## Decision

We will send the two arm64 Windows jobs of a core maintainer's run to our
runners, and leave x86_64 Windows where it is. The table in
`.github/scripts/dedicated-runners.py` gains one line:

```
windows_arm64=["self-hosted","zrh","windows-11","arm64","large"]
```

| Job | Today | Dedicated |
|---|---|---|
| `windows` aarch64-pc-windows-msvc | windows-11-arm | windows_arm64 |
| `release-build` aarch64-pc-windows-msvc | windows-11-arm | windows_arm64 |

- The `windows` job keeps its build folder with `kept-rust.sh` and does not
  use GitHub's cache there, like the other jobs that build Rust.
- `kept-rust.py` keeps the folders on the drive of the build,
  `D:\irsync-ci`. In the home folder, on `C:`, it could never keep one: a
  folder cannot be moved to another drive.
- `kept-rust.py` deletes a build folder that a job that died left. The
  `windows` job builds outside the checkout, where no checkout removes it.
- `release-build` deletes the last job's pandoc before it puts its own there.

## Consequences

### What gets better

- A core maintainer's arm64 Windows jobs take fewer of GitHub's slots and
  finish sooner once they start.

### What gets worse, or harder

- With several runs at a time, these jobs wait for one of two runners.

### Risks

- The queue costs more time than the faster jobs save. The runs' pages show
  how long a job waited; `DEDICATED_RUNNERS=off` sends new runs to GitHub's.
- Memory: the `windows` job used about 8 GB at most in the tests, of now 10 GB.
- `release-build` turns Defender's real-time scanning off (#988). On our
  runners that can last beyond the job.

## Impact

- **Users:** none.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** the same gate and the same rule as ADR-0066.
- **Platforms:** CI only: arm64 Windows.
- **Dependencies:** none.
- **Performance:** see Context.
- **Documentation:** AGENTS.md and
  `book/src/contributing/build-pipeline.md`.

## Implementation

The table, the `runs-on` expressions and the steps of `windows` and
`release-build` in `ci.yml`, and `kept-rust.py`.

### How we will know it works

- `test_release_scripts.py` checks the new line, `test_workflow_policy.py`
  the expressions and steps, and `test_kept_rust.py` the drive and the folder
  a dead job left.
- The pull request's own run uses our two runners. A second run finds the
  build folders of the first.

### When to revisit

When the x86_64 machines have disks that do not freeze (#1254), or when jobs
often wait for the two arm64 runners.

## References

- [ADR-0066](ADR-0066-dedicated-runners.md),
  [ADR-0069](ADR-0069-dedicated-arm64-runners.md)
- [#1254](https://github.com/irsync-dev/irsync/issues/1254): the disk freezes.
