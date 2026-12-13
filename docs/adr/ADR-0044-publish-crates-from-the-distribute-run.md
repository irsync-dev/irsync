# ADR-0044: Publish the crates from the distribute run, with trusted publishing

- **Status:** Accepted
- **Date:** 2026-12-13
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:packaging`
- **Issues:** [#627](https://github.com/irsync-dev/irsync/issues/627)
- **Pull requests:** [#697](https://github.com/irsync-dev/irsync/pull/697)
- **Supersedes:** [ADR-0041](ADR-0041-publish-crates-to-crates-io.md), its "by hand for now"

## Summary

The second half of every release, renamed from `release-resume.yml` to
`release-distribute.yml`, publishes every workspace crate to crates.io.
It logs in with crates.io's trusted publishing, so no crates.io token is
stored anywhere. The job builds nothing, and leaves out the crates
crates.io already has, so a failed run can simply be started again.

## Context

ADR-0041 had the maintainer publish the crates by hand, from the tag's
commit, after the GitHub release was out. That ties every release to one
person's machine and a long-lived crates.io token, and crates.io can lag
behind a release or miss it.

crates.io offers two ways for CI to log in. An API token, stored as a
secret, lives until someone revokes it. Trusted publishing stores nothing:
GitHub signs an OIDC token for the run, and crates.io swaps it for a token
that lasts 30 minutes, if the run matches a publisher the crate's owners
set up (repository, workflow file, environment).
`rust-lang/crates-io-auth-action` does the swap and revokes the token when
the job ends.

crates.io matches the workflow by the run's `workflow_ref` claim
(`crates_io_trustpub`, `GitHubClaims`): the workflow the run started
with, not a workflow it calls. That file's name becomes part of 19 settings
on crates.io, so it should be a name worth keeping. "Resume" said that
something carries on, not what the workflow does.

### Requirements

- No crate reaches crates.io before the release gate has passed and the
  GitHub release is published: a version there can be yanked, never
  deleted.
- Each crate records the tag's commit, so `irsync pair` finds its release
  (ADR-0041).
- A run that stops halfway can be started again.
- No long-lived secret that can publish.

### Out of scope

- Publishing a brand-new crate's first version: trusted publishing does
  not allow it (see Consequences).
- Forbidding token publishing on crates.io: a setting per crate, for the
  owners to decide.

## Options considered

### Option 1: Trusted publishing from the distribute run

- **Good:** nothing to store, rotate or leak; each token works for one
  run, for at most 30 minutes, and only from `release-distribute.yml` in
  the `release` environment, which opens only for `v*` tags after an
  approval.
- **Bad:** set up once per crate on crates.io; a new crate's first version
  still goes out by hand; renaming the workflow breaks it.
- **Cost to build:** one called workflow, one script, tests, docs.
- **Cost to reverse:** delete the job; the crates.io settings do nothing
  on their own.

### Option 2: An API token in the `release` environment

- **Good:** works for new crates too; no setting per crate.
- **Bad:** a long-lived secret that reaches every crate, which the
  hardening plan of
  [ADR-0029](ADR-0029-repository-governance-and-hardening.md) would rather
  not add.
- **Cost to build:** the same as option 1.
- **Cost to reverse:** revoke the token.

### Option 3: Do nothing

- **Good:** nothing changes.
- **Bad:** every release waits for a maintainer's machine and token.

### Comparison

Options 1 and 2 cost the same to build. Option 1 adds a one-time setup on
crates.io and a hand step for each new crate, and in return no secret
exists that could publish a crate.

## Decision

- **Trusted publishing**, with the publisher `irsync-dev/irsync`,
  `release-distribute.yml`, environment `release`, set up once per crate
  on crates.io.
- **Rename `release-resume.yml` to `release-distribute.yml`**, and
  `resume-check` to `distribute-check`, before the name goes into the
  crates.io settings.
- **In the distribute run**, as a called workflow (`publish-crates.yml`),
  beside packages, Homebrew and winget. Its approval of `release` covers
  this job too.
- **Every release channel**: alpha, beta and stable, as ADR-0041 says. A
  stable tag marked as a pre-release gets no crates, like winget.
- **No build in the publishing job.** The gate's `tools/ci.sh check`
  packed every crate and built it from its packed files, from the same
  commit, so `cargo publish --workspace --no-verify` is enough. No build
  script runs while the job may ask for a token.
- **Safe to run again.** `crates-to-publish.py` reads the crates.io
  index and leaves out every crate whose version is already there.
- **Dry run** packs the crates still to publish and uploads nothing.

## Consequences

### What gets better

- No release depends on a maintainer's machine or token, and crates.io
  gets every release the distribute run finishes.

### What gets worse, or harder

- A new workspace crate's first version must be published by hand, from
  the release tag. That release's distribute run fails on it until then.
- Tags made before the rename hold only `release-resume.yml`: finishing
  one of those releases still means starting that name.

### Risks

- Renaming `release-distribute.yml` or moving the job out of `release`
  stops publishing until every crate's publisher on crates.io is changed.
  The workflow's comments and the book say so.
- If the 19 publishers are not set up before the next release, its
  crates.io job fails; the other jobs are not affected.

## Impact

- **Users:** none directly; crates.io gets releases on time.
- **Wire protocol:** none.
- **Stored state:** none.
- **Security:** one fewer long-lived secret than the alternative; the job
  that can get a token runs no build script.
- **Platforms:** none; the job runs on Linux.
- **Dependencies:** `rust-lang/crates-io-auth-action`, pinned by commit.
- **Performance:** none.
- **Documentation:** `book/src/contributing/releasing.md` and
  `supply-chain.md`.

## Implementation

`publish-crates.yml`, `.github/scripts/crates-to-publish.py`, the
`crates` output of `distribute-check.py`, and the rename. Tests in
`.github/scripts/tests` cover the script and the workflow rules.

### How we will know it works

The first release after the merge has every crate on crates.io at its
version, from the tag's commit, without a hand step.

### When to revisit

When crates.io lets trusted publishing create new crates, or when the
release flow moves to another CI.

## References

- [ADR-0041](ADR-0041-publish-crates-to-crates-io.md): publishing every
  crate, by hand.
- crates.io's trusted publishing: <https://crates.io/docs/trusted-publishing>
