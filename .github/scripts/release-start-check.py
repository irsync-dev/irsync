#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The checks the release gate makes before it does anything. VERSION is
written without the "v" (1.3.0, 1.3.0-beta.1). Run it in a checkout of the
commit to release. Prints "tag=", "prerelease=" and "branch=" (release-X.Y,
the branch every release of the line X.Y is cut from), ready for
$GITHUB_OUTPUT.

It stops at the first failed check:
- The version is valid and Cargo.toml and dist.toml hold it.
- CHANGELOG.md has the release notes of the version (see
  changelog-section.sh). The gate puts main's CHANGELOG.md into the checkout
  first: the commit to release may lack its notes (ADR-0075).
- The README files and the book tell people to install this version (see
  install-versions.sh): they can't be changed once it is published.
- The run is on the right branch (see release-branch.sh).
- The tag does not exist yet.
- No stray release tags exist (see stray-tags.sh).
- The branch release-X.Y exists. release-prepare.yml creates it, for a
  pre-release or X.Y.0; this gate never creates branches.
- The version may follow the line's earlier releases (release-line.sh; a
  line that starts with a beta or stable passes with a warning).

Needs gh, logged in (GH_TOKEN), and GH_REPO. GITHUB_REF may be unset outside
a runner.
"""
import os
import re
import subprocess
import sys

import releaselib as rl

HERE = os.path.dirname(os.path.abspath(__file__))


def sibling(name, *args):
    """Runs the sibling program name with args, its stdout thrown away and its
    stderr passing through; stops with its exit if it fails, as set -e does."""
    cmd = [sys.executable, os.path.join(HERE, name), *args]
    code = subprocess.run(cmd, stdout=subprocess.DEVNULL).returncode
    if code:
        sys.exit(code)


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    version = argv[0]

    branch = rl.release_branch(version)
    tag = f"v{version}"
    code, prerelease = rl.run(sys.executable, os.path.join(HERE, "check-release-tag.py"),
                              "--versions", tag)
    if code:
        return code
    prerelease = prerelease.removeprefix("prerelease=")
    sibling("changelog-section.py", version)
    sibling("install-versions.py", "check", version)

    ref = os.environ.get("GITHUB_REF", "")
    if ref and ref != f"refs/heads/{branch}":
        rl.fail(f"Run this workflow on {branch}: gh workflow run release-gate.yml --ref {branch} "
                f"-f version={version} (this run is on {ref}).")

    # A failed gh call stops the program; it must not read as "not there".
    repo = os.environ["GH_REPO"]
    tags = rl.gh_lines(f"repos/{repo}/git/matching-refs/tags/{tag}",
                       '.[].ref | ltrimstr("refs/tags/")', paginate=True)
    if tag in tags:
        releases = rl.gh_lines(f"repos/{repo}/releases", ".[].tag_name", paginate=True)
        if tag in releases:
            rl.error(f"{tag} is already released. To finish it, run: gh workflow run "
                     f"release-distribute.yml --ref {tag} -f tag={tag}")
        else:
            rl.error(f"The tag {tag} exists but has no GitHub Release: it was pushed by hand. "
                     "This number can't be used; release the next version.")
        return 1

    sibling("stray-tags.py")

    heads = rl.gh_lines(f"repos/{repo}/git/matching-refs/heads/{branch}",
                        '.[].ref | ltrimstr("refs/heads/")', paginate=True)
    if branch not in heads:
        if re.fullmatch(r"[0-9]+\.[0-9]+\.0(-.*)?", version):
            rl.error(f"The branch {branch} does not exist. Create it from a release candidate "
                     "first: gh workflow run release-prepare.yml --ref main -f "
                     "candidate=CANDIDATE. To list them: .github/scripts/candidates.sh")
        else:
            rl.error(f"The branch {branch} does not exist. A patch needs it: release "
                     f"{branch.removeprefix('release-')}.0 first.")
        return 1

    sibling("release-line.py", version)

    print(f"tag={tag}")
    print(f"prerelease={prerelease}")
    print(f"branch={branch}")


if __name__ == "__main__":
    rl.main(run, "release-start-check.sh VERSION", __doc__)
