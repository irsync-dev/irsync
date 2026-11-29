#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prints the branch the version bump of a release goes to, by pull request.
VERSION is the release, MAIN_VERSION the version main holds now, both
without the "v".

- A patch X.Y.Z (Z > 0) is bumped on release-X.Y.
- A pre-release or X.Y.0 is bumped on main, and release-prepare.yml then
  rebases release-X.Y onto main. Once main is on a later line than X.Y, main
  has left the line, and the bump goes to release-X.Y instead.

The first release of a line is bumped on main too, while main still holds the
old line's version. This is the one place that rule lives.
"""
import re

import releaselib as rl


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    version, main_version = argv
    branch = rl.release_branch(version)
    rl.check_release_tag(f"v{main_version}")
    x, y, z, pre = re.fullmatch(r"([0-9]+)\.([0-9]+)\.([0-9]+)(-.*)?", version).groups()
    mx, my = re.match(r"([0-9]+)\.([0-9]+)\.", main_version).groups()
    if not pre and int(z) > 0:
        print(branch)
    elif (int(mx), int(my)) > (int(x), int(y)):
        print(branch)
    else:
        print("main")


if __name__ == "__main__":
    rl.main(run, "bump-branch.sh VERSION MAIN_VERSION", __doc__)
