# ADR-0047: Move main to an unpublished version right after each release

- **Status:** Accepted
- **Date:** 2026-12-15
- **Author:** Michael Wildpaner @lambdanature
- **Areas:** `area:ci`, `area:packaging`
- **Issues:** [#769](https://github.com/irsync-dev/irsync/issues/769)
- **Pull requests:** [#772](https://github.com/irsync-dev/irsync/pull/772)

## Summary

Once a release is published, main moves to a development version that
is never published, such as `0.1.0-beta.10.dev` after
`v0.1.0-beta.10`. `bump-version.sh --dev` makes that change. The next
release's bump replaces it with the real version, as before.

## Context

Every workspace crate goes to crates.io with each release
([ADR-0044](ADR-0044-publish-crates-from-the-distribute-run.md)). Until
now, main kept the version of the last release until the next bump.

`tools/ci.sh check` packs every crate and builds each one from its
packed files. When a crate's version is already on crates.io,
`cargo package` builds the crates that depend on it against the
published copy, not the local one. So after a release, any change where
one crate adds something and another uses it fails that step, locally
and in CI. The first one to hit it was #754: it adds a config key to
`irsync-proto` that `irsync-engine` reads.

Two checks assume that main's version is the next release:

- `crates/irsync/tests/release_version.rs` wants notes in
  `CHANGELOG.md` for the version in `Cargo.toml`.
- The site's promote refuses a build that shows a version that is not
  published. The site only counts versions shaped like releases
  (`site/tools/versions.py`), so it already skips a version such as
  `0.2.0-dev`.

## Decision

1. **Right after a release is published, main moves to a dev version.**
   After a pre-release `X.Y.Z-beta.N` (or `-alpha.N`) it is
   `X.Y.Z-beta.N.dev`. After a stable `X.Y.Z` it is
   `X.Y.(Z+1)-dev`. Both are valid versions that are never released,
   so crates.io never has them. The pre-release form sorts between the
   release and the next pre-release.
2. **`bump-version.sh --dev` makes the change.** It runs on main, with
   the release's tag fetched. It sets the version in the same files as a
   release bump (`Cargo.toml`, `packaging/dist/dist.toml`, both lock
   files) and commits on a branch `dev-after-vVERSION`, for a pull
   request. It refuses when main's version is not a published release.
   `sign-release.sh --publish` prints the command at the end, and
   `releasing.md` lists it as the release's last step.
3. **The next release's bump works as before.** `bump-version.sh
   VERSION` replaces the dev version with the release's.
   `bump-branch.py` accepts a dev version on main and reads its line
   (`X.Y`) the same way.
4. **No release notes for a dev version.** `release_version.rs` asks
   for notes only when the version is a release version. The release
   gate still refuses a release without them.
5. **Only main.** `release-X.Y` keeps its last release's version.
   Changes there are rare fixes. If one of them hits the packing
   failure, the same step can be added there later.

## Consequences

- Builds from main show the dev version in `irsync --version`, so they
  are no longer mistaken for the release.
- Releasing has one more step and one more pull request after
  publishing. Until that pull request is merged, the packing failure
  can still happen.
- A workflow could open the pull request instead. A pull request opened
  with GitHub's own token does not start CI, so that needs another
  secret. Not now.

## Approaches considered

- **Bump main to the next release version, such as `0.1.0-beta.11`.**
  The CHANGELOG test would need notes for a release nobody has planned
  yet, and the site would refuse to promote until that version was
  published. Rejected.
- **Make the packing step pack under a made-up version.** It keeps the
  release process as it is, but hides a rewrite of every manifest
  inside `tools/ci.py`, and builds from main would still claim to be
  the release. Rejected.
