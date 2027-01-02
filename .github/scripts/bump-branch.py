#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prints the branch the version bump of a release goes to, by pull request.
VERSION is the release, MAIN_VERSION the version main holds now, both
without the "v".

- A patch X.Y.Z (Z > 0) is bumped on release-X.Y.
- So is a pre-release or X.Y.0 once main is on a later line than X.Y: main
  has left the line.
- While main is on the line X.Y, or on an older one, a pre-release or X.Y.0 is
  refused. It is made from a release candidate (ADR-0075), not from a bump.

This is the one place that rule lives. MAIN_VERSION may be the dev version
main holds between releases (ADR-0047), such as 1.3.0-beta.2.dev or
1.3.1-dev: its line is read the same way.
"""
import re

import releaselib as rl


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    version, main_version = argv
    branch = rl.release_branch(version)
    rl.check_main_version(main_version)
    x, y, z, pre = re.fullmatch(r"([0-9]+)\.([0-9]+)\.([0-9]+)(-.*)?", version).groups()
    mx, my = re.match(r"([0-9]+)\.([0-9]+)\.", main_version).groups()
    if (pre or int(z) == 0) and (int(mx), int(my)) <= (int(x), int(y)):
        rl.fail(f"{version} is made from a release candidate, not from a version bump: main "
                f"(at {main_version}) has not left the line {x}.{y}. To list the candidates: "
                ".github/scripts/candidates.sh")
    print(branch)


if __name__ == "__main__":
    rl.main(run, "bump-branch.sh VERSION MAIN_VERSION", __doc__)
