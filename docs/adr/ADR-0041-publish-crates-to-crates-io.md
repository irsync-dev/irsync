# ADR-0041: Publish every crate to crates.io, by hand for now

- **Status:** Accepted; publishing by hand superseded by [ADR-0043](ADR-0043-publish-crates-from-the-resume-run.md)
- **Date:** 2026-12-12
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `irsync-engine`, `irsync-cli`, `area:packaging`, `area:client`
- **Issues:** [#626](https://github.com/irsync-dev/irsync/issues/626), [#627](https://github.com/irsync-dev/irsync/issues/627)
- **Pull requests:** none yet
- **Supersedes:** the "Out of scope" line on crates.io in [ADR-0027](ADR-0027-release-flow-and-branches.md), and the packaged-crate rule of `release_tag` in [ADR-0040](ADR-0040-version-from-esh-version.md)

## Summary

Every crate of the workspace goes to crates.io, so `cargo install irsync`
works and other projects can use the parts. The maintainer publishes by
hand for now; the release workflow takes it over later (#627). The first
crates on crates.io are those of `v0.1.0-beta.9`. A build from crates.io
counts as the release of its version and commit, so `irsync pair` can
install the release on a server of another OS or CPU.

## Context

ADR-0027 kept every crate off crates.io. Since then nothing stands in the
way: every dependency comes from crates.io (#521 removed the last git
source), the internal dependencies carry both `path` and `version`, the
SSH installer template lives inside `irsync-cli`, and
`cargo package --workspace` builds every crate from its packaged copy.

A build from a packaged crate has no `.git`. esh-version reads the
commit and the dirty flag from Cargo's `.cargo_vcs_info.json` instead, but
that file holds no commit date (ADR-0040). Such a build prints
`irsync 0.1.0 (abc123456)` where the release of the same commit prints
`irsync 0.1.0 (abc123456 2026-12-12)`.

`irsync pair` compared those texts whole: to decide that the server
already runs this build, and to check the release it downloaded before
installing it. ADR-0040 therefore made a build without a date a
development build (`release_tag` gave `None`). A development build
installs only its own files, and only on a server of the same OS and CPU:
someone who ran `cargo install irsync` on a Mac could not pair with a
Linux server.

## Decision

- **Every workspace crate is published**, the test tools and the
  placeholder `irsync-tui` included, all at the workspace version.
- **By hand for now**, in dependency order, from the commit of the
  release tag, after the GitHub release is out. The steps are in
  `book/src/contributing/releasing.md`. Automating it is #627.
- **The first publish is `v0.1.0-beta.9`**, a release cut for it, so
  crates.io starts with current code.
- **A build is its version and commit; the date is not part of it.**
  `build_info::build_id` drops the commit date from a version text.
  `pair` compares `build_id` of both sides: the installed irsync
  (`ensure_installed`) and the unpacked download (`install_remote`, where
  the remote shell does the same with `BUILD_ID_SED`).
- **`release_tag` no longer needs a date.** It still needs a known
  commit, a clean tree (`dirty == Some(false)`) and no `netsim`. A crate
  packaged from a clean tree has all three.

## Approaches considered

- **Compare version and commit** (chosen): one small helper, the same rule
  on both sides of the SSH check.
- **Keep the date in the check, and treat crates.io builds as development
  builds** (ADR-0040 as it was): `pair` would fail for any crates.io user
  whose server runs another OS or CPU, with a message that blames a
  "development build" the user never made.
- **Put the date into the package**, for example a file written before
  `cargo publish`: esh-version would have to read it, and every
  published crate would carry an extra file that can drift from the
  commit.

## Consequences

- `cargo install irsync@0.1.0-beta.9` gives a client that pairs with any
  server a release is built for. A beta needs the version named: Cargo
  never picks a pre-release on its own.
- A crate published from another commit than its release tag gives a
  build whose commit no release has; `pair` then refuses to install on
  another OS or CPU. Publishing from the tag avoids it.
- Two builds of the same commit with different dates count as one build.
  A date can only differ when one side lacks it, so nothing is lost.
- Cargo takes a crate from a registry to be unchanged as long as its
  version is. A second `cargo package` at the same version, after the
  code changed, builds on what the first one compiled and fails with
  errors that have nothing to do with the change. `tools/ci.sh check`
  therefore runs `cargo clean -p` on every workspace crate before it
  packs; a dry run by hand should do the same.
