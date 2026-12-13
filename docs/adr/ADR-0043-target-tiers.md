# ADR-0043: Test every target by its tier, and let only Tier 1 block every merge

- **Status:** Accepted
- **Date:** 2026-12-13
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:packaging`, `os:freebsd`, `os:macos`, `os:windows`
- **Issues:** [#683](https://github.com/irsync-dev/irsync/issues/683)
- **Pull requests:** none yet
- **Supersedes:** none

## Summary

Each target irsync is built for has a tier, and the tier says what a
failure there stops:

- **Tier 1:** a failure blocks every merge and every release.
- **Tier 2:** a failure blocks a release, but not a merge. CI still runs
  it on every pull request and shows the failure.
- **Tier 3:** a failure never blocks anything, not even a release. CI runs
  it and shows the result.

Targets are named by their Rust target triple: architecture, OS and,
where there is a choice, the C library.

| Target | Tier | Why |
| --- | --- | --- |
| `x86_64-unknown-linux-musl` | 1 | What we ship for most Linux servers |
| `aarch64-unknown-linux-musl` | 1 | What we ship for ARM Linux servers |
| `x86_64-pc-windows-msvc` | 1 | What we ship for most Windows machines |
| `aarch64-apple-darwin` | 1 | What we ship for every Mac sold today |
| `x86_64-unknown-linux-gnu` | 2 | Not shipped, but what contributors and `cargo install` build |
| `aarch64-pc-windows-msvc` | 2 | Shipped, but few users and a slow, scarce runner |
| `x86_64-unknown-freebsd` | 2 | Built for servers, but only in a VM and by hand |
| `aarch64-unknown-freebsd` | 3 | Few users; its VM is simulated in software and slow |
| `x86_64-apple-darwin` | 3 | Intel Macs are no longer sold; GitHub's runner may soon be retired |

## Context

Before this decision every target CI ran blocked a merge, and the targets
were picked by runner rather than by what ships:

- Pull requests tested `x86_64-unknown-linux-gnu`, which is not shipped.
  The Linux builds that are, `x86_64-unknown-linux-musl` and
  `aarch64-unknown-linux-musl`, ran their tests only in the release gate.
  A bug that shows only on musl, where the C code of the dependencies
  (bundled SQLite, aws-lc) is built with `musl-gcc` and DNS lookup, the
  allocator and static linking all differ, was found at release time.
- `aarch64-pc-windows-msvc` ran on `windows-11-arm`, a slow and scarce
  runner, and held up every pull request as much as the main targets.
- Intel Macs and arm64 FreeBSD were only compiled, by
  `tools/ci.sh typecheck`; no test ran there.

## Decision

1. **The tiers above.** The table is the one place a target's tier is
   decided; `ci.yml` and the tests of `.github/scripts/tests` follow it.
2. **CI runs every tier on every pull request that changes code.** The
   `check`, `windows` and `release-build` jobs of
   [`ci.yml`](../../.github/workflows/ci.yml) give each matrix entry its
   `target` and `tier`, and are named `TARGET (tier N)`. The `check`
   matrix is the same on a pull request as in a release run.
3. **Blocking is `continue-on-error`.** Each of those jobs sets
   `continue-on-error: ${{ matrix.tier == 3 || (matrix.tier == 2 && !inputs.plan) }}`.
   `inputs.plan` is set only when the release gate calls CI. A failed job
   with `continue-on-error` still shows as failed in its own row, but
   `needs.<job>.result` is `success`, so `CI result` passes (checked
   with a throwaway workflow on 2026-12-13: a failing entry concluded
   `failure`, and the job that needed it saw `success`).
   `ci-result.sh` needs no change.
4. **A Tier 3 release build never stops a release.** When
   `x86_64-apple-darwin` joins the release, a failure of its build must
   leave the release, the installers and the Homebrew formula working
   without it ([#683](https://github.com/irsync-dev/irsync/issues/683)).
5. **`x86_64-unknown-freebsd` joins the release gate, as any Tier 2
   target.** Its tests run in a FreeBSD VM (`freebsd.yml`, started by
   hand until now). CI runs it on every pull request that changes code,
   where a failure does not block, and the release gate runs it and stops
   on a failure. `aarch64-unknown-freebsd` runs beside it as Tier 3.
   Until that is built
   ([#683](https://github.com/irsync-dev/irsync/issues/683)), FreeBSD is
   tested only by hand.

## Approaches considered

- **Every target blocks, as before.** Simple, but a slow or rarely used
  runner holds up every merge, and adding a target makes every merge
  slower and more fragile.
- **Only shipped targets run, the rest nightly.** A failure on Tier 2 would
  show a day later, on `main`, without naming the pull request.
- **Two tiers.** Tier 3 exists for targets we want to watch but will not
  hold a release for, such as Intel Macs, whose runners GitHub may retire.

## Consequences

- The shipped Linux builds are tested on every pull request, on two more
  Linux runners.
- A pull request can merge with a red Tier 2 or Tier 3 job. Its
  `CI result` is green, so it records its tree as tested, and the push
  to `main` skips the builds (`already-tested.sh`): the failure shows
  on the pull request, not on `main`. The release gate runs Tier 2 again
  and blocks on it.
- A Tier 2 failure that is merged must be fixed before the next release.
- The jobs' names changed, from runner to target. `CI result` is the only
  required check, so the branch ruleset is untouched.
