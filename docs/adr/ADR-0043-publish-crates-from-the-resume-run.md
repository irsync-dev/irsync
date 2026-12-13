# ADR-0043: Publish the crates from the resume run, with trusted publishing

- **Status:** Proposed
- **Date:** 2026-12-13
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:packaging`
- **Issues:** [#627](https://github.com/irsync-dev/irsync/issues/627)
- **Pull requests:** none yet
- **Supersedes:** "By hand for now" in [ADR-0041](ADR-0041-publish-crates-to-crates-io.md)

## Summary

`release-resume.yml` publishes every workspace crate to crates.io, for
every release but a stable tag marked as a pre-release. It logs in with
crates.io's trusted publishing, so no crates.io token is stored anywhere.
The job builds nothing, and leaves out the crates crates.io already has.

## Context

ADR-0041 had the maintainer publish the crates by hand, from the tag's
commit, after the GitHub release was out. That ties every release to one
person's machine and a long-lived crates.io token, and crates.io can lag
behind or miss a release.

crates.io offers two ways for CI to log in. An API token, stored as a
secret in the `release` environment, lives until someone revokes it.
Trusted publishing stores nothing: GitHub signs an OIDC token for the run,
and crates.io swaps it for a token that lasts 30 minutes, if the run
matches a publisher the crate's owners set up (repository, workflow file,
environment). `rust-lang/crates-io-auth-action` does the swap and revokes
the token when the job ends.

crates.io matches the workflow by the run's `workflow_ref` claim: the
workflow the run started with, not a workflow it calls.

## Decision

- **Trusted publishing**, with the publisher `irsync-dev/irsync`,
  `release-resume.yml`, environment `release`, set up once per crate on
  crates.io.
- **In the resume run**, as a called workflow
  (`publish-crates.yml`), beside packages, Homebrew and winget. The
  resume run starts after the release gate has passed and the GitHub
  release is published, so a failed gate never leaves crates on
  crates.io. Its approval of `release` covers this job too.
- **Every release channel**: alpha, beta and stable, as ADR-0041 says. A
  stable tag marked as a pre-release gets no crates, like winget.
- **No build in the publishing job.** The gate's `tools/ci.sh check`
  packed every crate and built it from its packed files, from the same
  commit, so `cargo publish --workspace --no-verify` is enough. No build
  script runs while the job may ask for a token.
- **Safe to run again.** `crates-to-publish.py` reads the crates.io
  index and leaves out every crate whose version is already there.
- **Dry run** packs the crates still to publish and uploads nothing.

## Approaches considered

- **Trusted publishing** (chosen): nothing to store, rotate or leak; each
  token works for one run, for at most 30 minutes.
- **An API token in the `release` environment**: works for new crates
  too, but a long-lived secret that reaches every crate, and that the
  hardening plan of [ADR-0029](ADR-0029-repository-governance-and-hardening.md)
  would rather not add.
- **A job in `release.yml` or the gate**: the crates would go out before
  the release is signed and published, and could not be taken back if
  signing failed.

## Consequences

- No release depends on a maintainer's machine or token, and crates.io
  gets every release the resume run finishes.
- Renaming `release-resume.yml` or moving the job out of `release`
  stops publishing until every crate's publisher on crates.io is changed.
  The workflow's comments and the book say so.
- A new workspace crate's first version must be published by hand, since
  trusted publishing works only for a crate crates.io already has. Its
  first release's resume run fails until then, and a run after that
  publishes the rest.
- The 19 crates need their publisher set up on crates.io before the first
  release after this change.
