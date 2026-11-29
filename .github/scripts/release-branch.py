#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prints the branch a release is cut from: release-X.Y, for every release of
the line X.Y (alpha, beta, X.Y.0 and its patches). VERSION is written without
the "v" (1.3.0, 1.3.0-beta.1). The release gate runs on that branch.

Where the version bump goes before that is bump-branch.sh's rule. The rule
for the release branch lives in releaselib.release_branch.
"""
import releaselib as rl


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    print(rl.release_branch(argv[0]))


if __name__ == "__main__":
    rl.main(run, "release-branch.sh VERSION", __doc__)
