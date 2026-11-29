#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Checks that TAG is a release tag: vX.Y.Z, vX.Y.Z-beta.N or vX.Y.Z-alpha.N.
Odd tag names must never reach release.yml, which puts the tag into shell
commands.

With --versions it also checks that the tag without the "v" equals the
version in Cargo.toml ([workspace.package]) and in packaging/dist/dist.toml,
both read from the current directory.

Prints "prerelease=true" or "prerelease=false", ready for $GITHUB_OUTPUT.
"""
import sys

import releaselib as rl


def run(argv):
    versions = argv[:1] == ["--versions"]
    if versions:
        argv = argv[1:]
    if len(argv) != 1:
        raise rl.Usage
    tag = argv[0]
    prerelease = rl.check_release_tag(tag)
    if versions:
        want = tag[1:]
        cargo = rl.read_toml("Cargo.toml", "workspace", "package", "version")
        dist = rl.read_toml("packaging/dist/dist.toml", "package", "version")
        bad = False
        if cargo != want:
            rl.error(f"Cargo.toml has version {cargo}, but the tag {tag} needs {want}.")
            bad = True
        if dist != want:
            rl.error(f"packaging/dist/dist.toml has version {dist}, but the tag {tag} needs {want}.")
            bad = True
        if bad:
            return 1
    print(f"prerelease={'true' if prerelease else 'false'}")


if __name__ == "__main__":
    rl.main(run, "check-release-tag.sh [--versions] TAG", __doc__)
