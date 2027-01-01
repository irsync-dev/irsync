# ADR-0075: Build a release candidate from main every night, and release by promoting one

- **Status:** Accepted
- **Date:** 2026-12-30
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:packaging`, `os:macos`
- **Issues:** [#1332](https://github.com/irsync-dev/irsync/issues/1332)
- **Pull requests:** [#1333](https://github.com/irsync-dev/irsync/pull/1333), [#1345](https://github.com/irsync-dev/irsync/pull/1345), [#1351](https://github.com/irsync-dev/irsync/pull/1351), [#1365](https://github.com/irsync-dev/irsync/pull/1365), [#1369](https://github.com/irsync-dev/irsync/pull/1369), [#1441](https://github.com/irsync-dev/irsync/pull/1441), [#1445](https://github.com/irsync-dev/irsync/pull/1445), [#1451](https://github.com/irsync-dev/irsync/pull/1451)
  earlier ADRs"

## Summary

Every night a workflow makes a branch from `main`, sets it to the next real
version, and builds, tests and signs a full release there: a candidate. It
also tries the steps after the build, up to the point where something would
be published. To release, the maintainer picks a green candidate, writes the
release notes, and promotes its files. Nothing is built again. The release
notes are no longer part of the build, so writing them late costs nothing.

## Context

The nightly prerelease run (`nightly.yml` starts `prerelease.yml`) is meant
to show that a full release can be made from `main`. It does not show that:

- **It is often red for another reason.** Of the 14 nightly runs of `main`
  from 16 to 29 December 2026, 11 built every release file and 6 were
  green. Seven failed and one was cancelled. In six of the seven, GitHub
  never found a Mac for a job. The seventh was a failed Windows arm64 job.
- **It skips steps.** On `main` the Mac binaries are not signed or
  notarized ([ADR-0048](ADR-0048-sign-and-notarize-macos-builds.md)). The packages, the container image and the Homebrew
  formula are first tried after a release is published, when its files
  can't be changed any more.
- **Its files can't be released.** Between releases `main` holds a version
  such as `0.1.0-beta.12.dev` ([ADR-0047](ADR-0047-dev-version-after-each-release.md)), and the version is built into the
  binaries, the installers and the formula.
- **It repeats itself.** It also runs on `release-X.Y`, changed or not. From
  18 to 30 December it started 13 runs of the same commit of `release-0.1`,
  after that commit was released.

A release today takes a version bump with its notes in a pull request to
`main`, `release-prepare.yml`, a prerelease run, the gate, and signing. The
prerelease run is the first full try of that exact version, on the day it
should go out.

What is there already helps: the release gate builds nothing, and releases
the files of a green prerelease run of the same commit ([ADR-0045](ADR-0045-release-from-a-prerelease-run.md)).

**The release notes are in the way.** `CHANGELOG.md` is usually brought up to
date in the bump's pull request. Three things tie it to the build:

- dist puts `CHANGELOG.md` into every archive, so a change to the notes
  changes the files and their checksums.
- `crates/irsync/tests/release_version.rs` and the `changes` job of `ci.yml`
  want a section for the version in `Cargo.toml`.
- The gate has dist read the notes from the commit it releases.

Tried with dist 0.34.0: with `auto-includes = false` and `README.md` and
`LICENSE` added to `include`, `dist plan` lists the same files in each
archive as before, without `CHANGELOG.md`.

### Requirements

- Must: a green candidate can be released with the files it built, byte for
  byte.
- Must: every candidate went through the full tests of Tier 1 and 2, and its
  Mac binaries are signed and notarized.
- Must: nothing is published, tagged or attested before the maintainer picks
  a candidate.
- Must: the release notes can be written and changed after the build. No
  release goes out without them.
- Must: pull requests and forks can't reach the signing secrets.
- Must: a missing GitHub runner does not look like a broken release.
- Must: patches of an older line can still be released.
- Should: the steps after the build are tried every night, as far as they
  can be without publishing.

### Out of scope

- Publishing without the maintainer. Signing with minisign stays a step on
  their own computer.
- Trying the steps that can't be undone: the tag, crates.io, winget, and the
  pushes to the public package repositories and the Homebrew tap.
- A public channel for nightly builds.
- Tier 3. It stays by hand (`prerelease-extra.yml`, `release-extra.yml`).

## Options considered

### Option 1: A candidate branch each night, with the real version (chosen)

- **Good:** what is released was built and tested as it is. A bad night
  leaves the earlier candidates usable. Problems in the release flow show up
  the next morning, not on release day.
- **Bad:** several builds carry the same version until one is released, told
  apart only by their commit. `main`'s code is signed every night.
- **Cost to build:** several pull requests in `.github/`, `packaging/` and
  `tools/github_settings.py`; no change to irsync itself.
- **Cost to reverse:** low. The gate can still release a run of
  `release-X.Y` started by hand.

### Option 2: Build main as it is, and set the version at release time

- **Good:** no branches, and each nightly build has a name of its own.
- **Bad:** the version is in the binaries, the installers, the formula and
  the checksums. Changing it means building again, or rewriting signed
  binaries. The released files are then not the tested ones, which is the
  main rule of [ADR-0045](ADR-0045-release-from-a-prerelease-run.md).

### Option 3: One moving candidate branch

- **Good:** no old branches to delete.
- **Bad:** each night replaces the one before. If tonight's is broken,
  yesterday's good commit is on no branch, and the branch has to be
  force-pushed every night.

### Option 4: Keep today's nightly, and only fix its result

Run it on `main` only, and retry the Mac jobs.

- **Good:** small.
- **Bad:** its files still can't be released, and the release still starts
  with a build nobody has tried.

## Decision

We will build a release candidate from `main` every night on a branch of its
own, and release by promoting a green one.

### 1. The candidate branch

A workflow of its own, `candidate.yml`, replaces the `prerelease` job of
`nightly.yml`, so one can be started by hand without the fuzzing. Every night it:

1. works out the version (decision 2);
2. stops, with a note, when `main` and the version are the same as in the
   newest green candidate;
3. makes one commit on top of `main`, `Release vX.Y.Z`, with what
   `bump-version.sh` sets today: the version, both lock files, and the
   version the documentation tells people to install;
4. pushes it as `candidate-X.Y-YYYYMMDD`, such as `candidate-0.1-20261231`;
5. starts `prerelease.yml` on it.

The branches are not named `release-*`, so they need no exception from the
rules that protect `release-X.Y`. A second candidate on the same day,
started by hand, gets `-2` at the end.

A candidate branch is never changed. It is deleted after 14 days. GitHub
keeps the files of its run for 90 days, so a candidate that should wait
longer than 14 days has to be promoted, or built again.

### 2. The version

A new file, `packaging/next-release`, holds one line that says what `main` is
working towards:

- `0.1.0-beta`: the next beta. The number is one above the highest beta tag
  of the line.
- `0.1.0`: the stable release.

A beta can't be promoted to a stable release, since the version is built in.
So a small pull request changes the file to `0.1.0` when it is time, and from
then on the nights build stable candidates. After a stable release the file
names the next line, such as `0.2.0-alpha`. When it names a version that is
already released, the nightly fails and says so.

### 3. What a candidate run does

`prerelease.yml` runs as today: the tests of Tier 1 and 2, and every release
file. On `candidate-*` branches the Mac build signs and notarizes, as it does
on `release-*`. A new part then tries the rest with the files of the run:

- **Release:** `dist host` writes the manifest, with a placeholder for the
  notes, and `macos-signature.sh` checks the Mac binaries. No draft is made.
- **Packages:** build the `.deb` and `.rpm` files, make a repository from
  them signed with a throwaway key, and install from it with apt and dnf.
- **Container:** build the image and run `image.sh smoke`.
- **Homebrew:** make the final formula, point it at the local files, and
  install it, on Linux. One more job that needs a Mac would leave more nights
  without a candidate.
- **Installers:** run both against the local files.
- **crates.io:** nothing new. `tools/ci.sh check` already packs every crate
  and builds it from its packed files.

These jobs get no secrets. The real workflows run in the `release`
environment, which only opens on a `v*` tag, so the trial is a workflow of its
own, `candidate-trial.yml`. Both build with the same scripts. It also runs on
`release-X.Y`, so a patch is tried too.

A run is a candidate only when all of it is green.

### 4. When GitHub has no Mac

A workflow on `main` looks every hour for candidate runs that have ended. (The
end of the run can't start it: the run was started with a workflow's own token,
and GitHub starts nothing from the events of that token.)

- **Green:** the candidate is ready.
- **Only jobs that never got a runner are missing:** it runs those again, up
  to three times. After that the night counts as *incomplete*.
- **Anything else:** the night *failed*.

The run itself stays red on GitHub in the last two cases. The result is
written on the candidate's commit as a status, and a new script,
`.github/scripts/candidates.sh`, lists the candidates with their version,
commit, age and result.

### 5. Releasing a candidate

1. Pick one with `candidates.sh`, and try its files.
2. Write the notes (decision 6) and merge them to `main`.
3. Start `release-prepare.yml` with the candidate:

   ```sh
   gh workflow run release-prepare.yml --ref main -f candidate=candidate-0.1-20261231
   ```

   After the approval it has today, it moves `release-0.1` to the candidate's
   commit. It refuses when the candidate is not green, or when `release-0.1`
   has a commit that is neither in the candidate nor an older
   `Release v...` commit: that fix has to go to `main` first. A fix counts as
   in the candidate when the change is the same, or when one of the two commits
   names the other, as `git cherry-pick -x` writes it. Commits of `main` that
   no release holds don't count either, so an older candidate can still be
   taken after a newer one turned out bad.
4. Start the gate on `release-0.1`, as today. `promote-check.sh` also accepts
   a run of a `candidate-*` branch, when it built the very commit
   `release-0.1` is at.
5. Sign and publish with `sign-release.sh`, as today. The attestations still
   come from the gate, on `release-X.Y`, so nothing changes for people who
   check a download.
6. Move `main` to the next `.dev` version with `bump-version.sh --dev`. As
   `main` never held the released version, this pull request now also sets the
   version in the documentation.

### 6. The release notes stay out of the build

- `CHANGELOG.md` is no longer in the archives. The release page has the notes.
- The test in `release_version.rs` and the check in `ci.yml` go away. Only the
  gate checks, and it still refuses a release without notes.
- The gate reads `CHANGELOG.md` from `main`, not from the commit it
  releases. This goes for patches too: `main` has the notes of every release.
- The notes cover what was merged up to the *candidate's* commit. Notes on
  later changes stay under `## Next release`.

Pull requests may go on adding lines to `## Next release`, and nothing forces
them to. The catch-up before a release stays, but it no longer holds up a
build, and a reworded note never means a new one.

The source code at a tag then lacks the notes of its own release.

### 7. Who can sign

The `macos-signing` environment also opens for `candidate-*` branches. So who
can make such a branch decides who can sign:

- A ruleset for `candidate-*` lets nobody create, change or delete one,
  except a GitHub App of our own.
- The App may write contents in this repository only. Its key is in a new
  environment, `candidate-branch`, which opens only for runs on `main`,
  without an approval, as the nightly can't wait for one.

The deploy key of `release-prepare.yml` can't do this job. GitHub's rules
can't tell one deploy key from another, so a key the nightly may use without
approval could also move `release-X.Y`.

### 8. Patches, and lines that main has left

Nothing changes for them, apart from where the notes are. The bump goes to
`release-X.Y` in a pull request, and the maintainer starts `prerelease.yml`
there by hand. The nightly no longer runs on `release-X.Y`.
`advisories.yml`, which today checks only `main` for known security problems
in dependencies, also checks each `release-X.Y` branch with a commit in the
last 90 days. It is much cheaper than a full run.

### What this changes in earlier ADRs

- **[ADR-0027](ADR-0027-release-flow-and-branches.md)** and **[ADR-0045](ADR-0045-release-from-a-prerelease-run.md):** a release up to `X.Y.0` starts from a candidate,
  not from a bump on `main`. The gate may take a run of a candidate branch.
  Its other checks stay.
- **[ADR-0043](ADR-0043-target-tiers.md):** the nightly prerelease run is on the candidate branch, not on
  `main` and `release-X.Y`.
- **[ADR-0047](ADR-0047-dev-version-after-each-release.md):** `main` goes from one `.dev` version to the next, and never holds
  a released version.
- **[ADR-0048](ADR-0048-sign-and-notarize-macos-builds.md):** its rule that `main`'s nightly run can't use the signing
  secrets. The run on `main` still can't, but the candidate made from `main`
  can.

## Consequences

### What gets better

- Each morning says whether a full release can be made from `main`.
- On release day there is nothing to build or wait for.
- Problems in packages, the image and the formula show up before a release
  is published, not after.
- The notes can be written, reviewed and changed at any time before the gate.
- No more nightly runs of a release branch that did not change.

### What gets worse, or harder

- Two different builds can both say `0.1.0-beta.13`. Their commit, which
  `irsync --version` shows, tells them apart. Someone who tried a candidate
  has to install the real release over it, as `irsync update` may see the
  same version and do nothing.
- A release up to `X.Y.0` is always what `main` was on some night. A fix
  merged today needs a new candidate: tonight's, or one started by hand.
- One more GitHub App and key to look after.
- The tagged commit is not in `main`'s history: it is `main` plus one commit.

### Risks

- **Bad code is signed before anyone notices**, such as a dependency that was
  taken over. The Mac binaries then carry our name, and the files of a run in
  a public repository can be downloaded by anyone with a GitHub account.
  Less likely because `main` only takes pull requests that passed CI, and
  dependency updates wait 7 days. A candidate has no attestation and no
  minisign signature, so our installers refuse it.
- **Still no Mac after three tries.** That night has no candidate, but
  earlier ones remain. If it stays common, a dedicated Mac for candidates is
  the next step.
- **Apple's notary service is down.** The night fails and says why.
- **The trial and the real publishing drift apart.** They share their build
  steps, and a test in `test_workflow_policy.py` checks that they do.

## Impact

- **Users:** the archives no longer hold `CHANGELOG.md`. Nothing else.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** see "Who can sign" and the first risk.
- **Platforms:** none in the code. Mac candidates are signed and notarized
  nightly.
- **Dependencies:** none.
- **Performance:** none for irsync. CI saves the nightly runs of
  `release-X.Y`, and spends some of that on the trial jobs.
- **Documentation:** `book/src/contributing/releasing.md`,
  `build-pipeline.md`, `setup.md` and `supply-chain.md` in the same folder,
  `docs/APPLE_DEVELOPER_SETUP.md`, and "Release notes" in `AGENTS.md`.

## Implementation

Each step is a pull request that is useful by itself:

1. Take the notes out of the build (decision 6). It helps today's flow too.
2. Stop the nightly runs of `release-X.Y`, and check its advisories instead.
3. `packaging/next-release`, and the script that works out the version and
   makes the candidate's commit.
4. The App, the ruleset and the environments in `tools/github_settings.py`,
   and the setup steps in `releasing.md`. The maintainer makes the App.
5. The nightly job, signing on `candidate-*`, the retries,
   `candidates.sh`, and deleting old branches.
6. Promoting: `release-prepare.yml`, `promote-check.sh` and
   `bump-version.sh --dev`.
7. The trial of packages, container, formula and installers.

Until step 6 is merged, releases are made as today.

### How we will know it works

- Tests in `.github/scripts/tests` cover the version, each reason to refuse a
  candidate, and the three results of a night.
- The next beta is released from a candidate, with no build on release day.
- The checksums on the release are those of the candidate's run.

### When to revisit

- More than one night in five is incomplete for want of a Mac.
- Someone wants to follow nightly builds: then they need versions and a
  channel of their own.
- GitHub can name a single deploy key in a ruleset: then the App can go.

## References

- [#1332](https://github.com/irsync-dev/irsync/issues/1332): the issue.
- [ADR-0045](ADR-0045-release-from-a-prerelease-run.md): the gate that releases the files of a prerelease run.
- [ADR-0047](ADR-0047-dev-version-after-each-release.md): why `main` holds a `.dev` version between releases.
- [ADR-0048](ADR-0048-sign-and-notarize-macos-builds.md): how the Mac binaries are signed, and why only on some branches.
- [Run 52496209711](https://github.com/irsync-dev/irsync/actions/runs/52496209711):
  a night in which every file was built and the run failed for want of a Mac.
