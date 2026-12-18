# ADR-0045: Release the files a green prerelease run built, and add Tier 3 files to the draft

- **Status:** Accepted
- **Date:** 2026-12-14
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:packaging`, `os:freebsd`, `os:macos`
- **Issues:** [#692](https://github.com/irsync-dev/irsync/issues/692)
- **Pull requests:** [#722](https://github.com/irsync-dev/irsync/pull/722)
- **Supersedes:** the testing and building part of [ADR-0027](ADR-0027-release-flow-and-branches.md)'s release flow (decision 1, "only when all CI tests pass", and decision 2, the pinned branch)

## Summary

A release no longer builds anything. The release gate takes the files of a
green prerelease run of `release-X.Y`, checks that the run built the tip of
the branch at the version being released, and makes the draft release from
those files. A new hand-started run, `release-extra.yml`, copies the Tier 3
files (Intel Mac, FreeBSD) of a prerelease-extra run onto that draft before
it is signed and published, so they are signed with the rest. What is
released is then exactly what was tested and tried.

## Context

Today the release gate (`.github/workflows/release-gate.yml`) runs the full
test suite on the commit at the tip of `release-X.Y`, pins that commit on
the branch `pinned/vX.Y.Z`, and starts `release.yml` there.
`release.yml`, written by dist (`.github/scripts/release-yml.sh`), builds
every file and creates the draft release in its `host` job. The
maintainer then signs the draft offline and publishes it
(`.github/scripts/sign-release.sh`), which creates the tag and starts
`release-distribute.yml` ([ADR-0031](ADR-0031-release-gate-and-verifiable-files.md),
[ADR-0044](ADR-0044-publish-crates-from-the-distribute-run.md)).

Since [ADR-0043](ADR-0043-target-tiers.md) the same tests and the same
build also run in `prerelease.yml`: nightly for `main` and each active
`release-X.Y`, or by hand. It calls `release.yml` with the tag `dry-run`,
which builds every release file and keeps it on the run. So on release day
the gate repeats, for an hour or more, work a prerelease run of the same
commit has already done, and the files it releases are a second build, not
the ones anyone tried.

What was found out for this decision (December 2026, dist 0.34.0):

- **A dry run's files already name the real release.** dist plans without
  a tag and takes `v` plus the version in `Cargo.toml` as the tag. The
  installers and the Homebrew formula of prerelease run 49135320644 (on
  `main`, version 0.1.0-beta.9) point at
  `releases/download/v0.1.0-beta.9`. The binaries do not depend on the tag
  either: their version comes from `Cargo.toml` and the commit
  ([ADR-0040](ADR-0040-version-from-esh-version.md)).
- **`dist host` needs nothing from the run that built the files.** With
  that run's files in `target/distrib/`,
  `dist host --tag=v0.1.0-beta.9 --steps=upload --steps=release
  --output-format=json` ran offline and wrote the manifest the draft is
  made from: title, notes from `CHANGELOG.md`, and the prerelease flag. For
  GitHub, dist uploads nothing itself; the upload is the `gh release create
  --draft` step of `release.yml`'s `host` job.
- **Files of a run can be downloaded by another run**
  (`actions/download-artifact` with `run-id` and a token with
  `actions: read`). The repository keeps them 90 days, the most GitHub
  allows.
- **Published releases are immutable** (ADR-0031, decision 6; the
  repository setting is on). A draft still takes new files; a published
  release takes none, from anyone.
- **Tier 3 files are not on a release yet.** `prerelease-extra.yml`
  builds the Intel Mac and the x86_64 FreeBSD release builds, without
  tests (#696), and keeps the FreeBSD tarball (`freebsd.yml`). Nothing
  keeps an Intel Mac tarball.
- The book's "Verify a download" tells users to check attestations with
  `--signer-workflow irsync-dev/irsync/.github/workflows/release.yml`.

### Requirements

- Must: a release holds exactly the files of one green `prerelease.yml`
  run, and that run built the commit the tag will point to.
- Must: the gate refuses a run that is not green, not of `prerelease.yml`,
  not of `release-X.Y`, not of the branch's tip, not at the version being
  released, or whose files have expired, and says which check failed.
- Must: `CHANGELOG.md` has the version's section (`changelog-section.sh`),
  as today.
- Must: every file on the release has an attestation and, once signed, a
  minisign signature, as today.
- Must: Tier 3 never holds up a release.
- Must: a Tier 3 file is added only when its build passed, and only from
  a run of the same commit.
- Must: nothing on the draft is replaced or removed by adding Tier 3 files.
- Should: releasing stays one command for the usual case.

### Out of scope

- Teaching the installers, `irsync pair`, Homebrew or winget about Tier 3
  files. They stay a download from the release page.
- Adding Tier 3 files to a release after it is published. Immutable
  releases forbid it; a later fix ships with the next release.
- Changes to signing, publishing or `release-distribute.yml`.

## Options considered

### Where promotion lives

#### Option A: a job of the release gate, in place of its tests (chosen)

The gate keeps its name, its input `version` and its first checks
(`release-start-check.sh`), takes an optional input `run`, and makes the
draft itself.

- **Good:** one command, as today; the gate's concurrency with
  `release-distribute.yml` and its leftover-draft handling stay.
- **Bad:** the gate's attestations name `release-gate.yml`, a name that
  says less about building than `release.yml`.
- **Cost to build:** a rewrite of the gate's `release` job; tests in
  `test_workflow_policy.py` and `test_release_scripts.py`.
- **Cost to reverse:** put the `test` job and the `release.yml` launch
  back.

#### Option B: a workflow of its own (`release-promote.yml`)

- **Good:** a clear name; the gate could stay as a fallback that builds.
- **Bad:** two ways to release, one of which goes stale; the checks would
  be split across two workflows.

### Where the attestation is made

#### Option C: at promotion, just before the draft (chosen)

The gate attests every file it puts on the draft, as `release.yml`'s
`host` job does today (`github-attestations-phase = "host"`).

- **Good:** exactly the files of a release are attested, the installers,
  the formula and `sha256.sum` included; no attestation exists for a
  nightly build nobody releases.
- **Bad:** the attestation names the release gate as the workflow, not the
  one that built the files. It still names the commit, and the gate only
  publishes files of a run it checked.

#### Option D: in every prerelease run

- **Good:** the attestation names the workflow that built the files.
- **Bad:** every nightly run of every branch makes attestations, for files
  that are never released.

### Tier 3 files on an immutable release

#### Option E: `release-extra.yml` adds them to the draft (chosen)

- **Good:** `sign-release.sh` signs everything on the draft, so the Tier 3
  files are signed with the rest and no file is ever on a release
  unsigned; it only copies files, so it takes minutes.
- **Bad:** a Tier 3 target that is broken when the release is published
  waits for the next release.

#### Option F: a second release for Tier 3 (`vX.Y.Z-extra`)

- **Good:** files can be added at any time.
- **Bad:** a second entry per release on the releases page;
  `site/install.sh` (`--alpha` picks the newest release of any kind),
  `release-distribute.yml` and the release-line checks would have to skip
  it.

#### Option G: host Tier 3 files on dist.irsync.org

- **Good:** no immutability.
- **Bad:** a second place to host and verify release files, with its own
  signing and attestation story.

## Decision

We will release the files of a green prerelease run from the release gate,
attest them there, and add Tier 3 files to the draft with
`release-extra.yml`.

### 1. The release gate promotes a prerelease run

```sh
gh workflow run release-gate.yml --ref release-1.2 -f version=1.2.0
gh workflow run release-gate.yml --ref release-1.2 -f version=1.2.0 -f run=<run-id>
```

- **Which run.** With `run`, that run, whether started by hand or by
  `nightly.yml`. Without it, the newest green `prerelease.yml` run of
  `release-X.Y`.
- **Checks,** after `release-start-check.sh`, each stopping the gate with a
  message that names it:
  - the run is a run of `prerelease.yml` and its conclusion is `success`;
  - it ran on `release-X.Y`, and its commit is the tip of the branch now,
    so nothing was added since;
  - its commit is the gate's own commit, so the checks above ran on the
    code that is released;
  - its files have not expired.
  `release-start-check.sh` already checks the version in `Cargo.toml` and
  the `CHANGELOG.md` section on that commit.
- **The draft.** The gate deletes a leftover draft (as today), downloads the
  run's `artifacts-*` files, runs `dist host` with `--tag=vX.Y.Z` for the
  manifest, attests every file (`actions/attest`), and creates the draft
  with `gh release create --draft --target <commit>`, the same steps as
  `release.yml`'s `host` job. It installs dist from the archive and pin
  `release.yml` uses, not the copy the prerelease run cached
  (`cargo-dist-cache`): nothing checks that copy, and this job can create
  releases.
- **No test job, no pinned branch.** The prerelease run was the test.
  `pinned/vX.Y.Z` existed so that `release.yml` built the tested commit;
  with nothing built, the draft's `--target` names the commit, and
  publishing creates the tag there.
- **`release.yml` only builds.** `release-yml.sh` removes its
  `workflow_dispatch` trigger, so the only way to run it is
  `prerelease.yml`'s call with the tag `dry-run`, where its `host` job never
  runs.
- **`sign-release.sh` checks the gate's attestations:** signer workflow
  `release-gate.yml`, made from the draft's commit on `release-X.Y`, where
  it checked `release.yml` on `pinned/vX.Y.Z` before.
- **Everything else after the draft stays as it is:** signing,
  publishing, and `release-distribute.yml`.

The usual release becomes: merge the version bump, start a prerelease run
on `release-X.Y` (or wait for the nightly one), try its files, start the
gate.

### 2. Tier 3 files are built in prerelease-extra runs

Tier 3 is built, not tested (#696).

- **`x86_64-apple-darwin`:** `prerelease-extra.yml` already runs the
  release build script (`packaging/dist/build.sh`) on `macos-26-intel`.
  It now packs the result with `packaging/tarball.sh` and keeps
  `irsync-x86_64-apple-darwin.tar.xz` and its `.sha256` on the run, only
  after a passing build. It stays out of `targets` in
  `dist-workspace.toml`, so `release.yml`, the installers and the formula
  never see it; dist builds only its own targets
  (`dist plan --target=x86_64-apple-darwin` lists no archive).
- **FreeBSD on x86_64:** `freebsd.yml` already keeps a tarball and its
  `.sha256`, laid out like a dist tarball (binaries, `man/`, `doc/`).
  arm64 FreeBSD has no CI build (#696), so no release file.

### 3. `release-extra.yml` adds them to the draft

```sh
gh workflow run release-extra.yml -f version=1.2.0 [-f run=<run-id>]
```

- **Which run.** With `run`, that run; without, the newest
  `prerelease-extra.yml` run of the draft's commit.
- **Checks** (`.github/scripts/release-extra.py`): it runs on
  `release-X.Y` at the draft's commit, so its attestations name the
  same commit and branch as the gate's; a draft release vX.Y.Z exists (a
  published one is refused, with a line saying why); the run is a green
  `prerelease-extra.yml` run of that branch and commit. An expired
  tarball counts as missing.
- **Only what built.** It uploads the Tier 3 files the run has, and
  nothing that is already on the draft. The run's summary names the
  targets that are missing. Started again after a new prerelease-extra
  run, it adds what was missing.
- **Attested** in the same run, before the upload.
- **Release notes.** It writes a section "Best-effort builds" into the
  draft's notes, in place of the one it wrote before: it lists the Tier 3
  tarballs on the draft, says they are built from the same commit but not tested, are not
  installed by the installers and never hold up a release.
- **Signed with the rest:** `sign-release.sh` signs every file on the
  draft. It accepts each Tier 3 tarball with its `.sha256`, or neither,
  and checks their attestations against `release-extra.yml`. The list of
  Tier 3 targets is `EXTRA_TARGETS` in `.github/scripts/releaselib.py`.

Order for a release with Tier 3 files: gate, `release-extra.yml`,
`sign-release.sh`, `sign-release.sh --publish`. Without, skip
`release-extra.yml`.

### 4. The installers say where Tier 3 files are

The installer (`packaging/installer/irsync-installer.sh.in`) already stops
on a system it has no build for and points to the releases page. On an
Intel Mac and on FreeBSD its message says that the release page may have a
best-effort build for that system.

## Consequences

### What gets better

- The release is the build that was tested and tried, not a second one.
- A release takes minutes instead of the length of a full test run.
- Intel Mac and FreeBSD users get files from the release page, signed and
  attested like the rest.

### What gets worse, or harder

- A release needs a green prerelease run of the branch tip first. After a
  last-minute commit, the maintainer starts one and waits, as the gate
  waited for its tests before.
- Attestations of releases from now on name `release-gate.yml`, older ones
  `release.yml`. "Verify a download" has to say which.
- A Tier 3 target broken on release day misses that release.

### Risks

- **A run built from a dirty or wrong state.** The checks tie the run to
  the branch tip and the version; the prerelease run builds from a clean
  checkout. The tests pin each check.
- **Expired files.** A run older than 90 days cannot be promoted; the gate
  says so and asks for a new prerelease run.
- **dist changes how `host` works.** A dist upgrade is a change of its own
  (`release-yml.sh check`), and the gate's `dist host` step is tested on
  the next prerelease rehearsal.

## Impact

- **Users:** new release files for `x86_64-apple-darwin` and
  `x86_64-unknown-freebsd`, when they built.
  Attestations of new releases name `release-gate.yml` (or
  `release-extra.yml` for Tier 3 files) as the signer workflow.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** the gate gains `actions: read` to download another run's
  files, and `attestations: write` and `id-token: write` to attest. Nothing
  can reach the `release` environment that could not before. Minisign
  signing is unchanged, and every file is signed before publishing.
- **Platforms:** Intel Mac and FreeBSD get release files.
- **Dependencies:** none.
- **Performance:** a release takes minutes.
- **Documentation:** `book/src/contributing/releasing.md` (including
  "Testing a version on FreeBSD"), `book/src/contributing/build-pipeline.md`,
  `book/src/how-to/verify-a-download.md`,
  `book/src/contributing/supply-chain.md`, `book/src/introduction.md` (which
  platforms get release files), the comments at the top of
  `release-gate.yml`, `prerelease.yml` and `prerelease-extra.yml`.

## Implementation

1. This ADR.
2. Promotion in `release-gate.yml`, the run checks in a script of their own
   (`.github/scripts/promote-check.py`, tested like
   `release-start-check.py`), `release.yml` without `workflow_dispatch`,
   `sign-release.sh` checking the gate's attestations, and
   `pin-release.py` removed. The `Pinned release commits` ruleset
   (`tools/github_settings.py`) and the refusal of `release-prepare.yml`
   while a `pinned/` branch exists stay for now; nothing makes such a
   branch any more. Both went later, in [#741](https://github.com/irsync-dev/irsync/issues/741).
3. The Intel Mac build in `prerelease-extra.yml`, and
   `release-extra.yml`.
4. The installer message and the book.

Steps 2 and 3 can be separate pull requests; 2 is usable alone.

### How we will know it works

- `test_workflow_policy.py`: the gate has no `test` job and never starts
  `release.yml`; only `prerelease.yml` calls `release.yml`;
  `release-extra.yml` starts by hand only and never uses `--clobber`.
- `test_release_scripts.py`: each promotion check refuses with its own
  message (wrong workflow, red run, wrong branch, not the tip, expired).
- A rehearsal release (the next beta): its files' checksums equal those of
  the promoted prerelease run, `gh attestation verify` passes, and
  `sign-release.sh` signs the Tier 3 files with the rest.

### When to revisit

- GitHub lets a published immutable release take new files.
- A Tier 3 target moves to Tier 2: it then goes into `targets` and the
  installers.
- dist learns to promote runs itself.

## References

- [#692](https://github.com/irsync-dev/irsync/issues/692): the issue.
- [ADR-0027](ADR-0027-release-flow-and-branches.md): the release flow this
  changes.
- [ADR-0031](ADR-0031-release-gate-and-verifiable-files.md): attestations,
  immutable releases, minisign.
- [ADR-0043](ADR-0043-target-tiers.md): the tiers and the prerelease runs.
- [ADR-0034](ADR-0034-docs-per-release-channel.md): the site's promote, the
  model for this one.
