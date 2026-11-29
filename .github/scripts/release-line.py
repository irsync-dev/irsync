#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Checks that VERSION (without the "v": 1.3.0, 1.3.0-beta.1) may be released
next on its line X.Y, given the release tags vX.Y.* on GitHub. Every line
lives on one branch, release-X.Y, and goes through alpha.N, then beta.N, then
X.Y.0 and its patches:

- An alpha follows a lower alpha.
- A beta follows an alpha or a lower beta.
- A stable release follows an alpha, a beta or a lower stable release.
- Pre-releases are only of X.Y.0.
- A line may start with a beta or a stable release. That is allowed, with a
  ::warning:: that it is not the usual order.

Everything else is refused with an ::error:: and exit 1. Tags without a
GitHub Release (the old v0.1.0-alpha.1 and .2) count too.

Prints "line=X.Y" and "first=true|false" (no release on the line yet), ready
for $GITHUB_OUTPUT. Needs gh, logged in (GH_TOKEN), and GH_REPO.
"""
import os
import re
import sys

import releaselib as rl

PATTERN = re.compile(r"(\d+)\.(\d+)\.(\d+)(?:-(alpha|beta)\.(\d+))?")
RANK = {"alpha": 0, "beta": 1, None: 2}


def key(v):
    m = PATTERN.fullmatch(v)
    return (int(m[3]), RANK[m[4]], int(m[5] or 0))


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    version = argv[0]
    # Refuses a version with a "v" and anything that is not a release tag.
    rl.release_branch(version)

    m = re.fullmatch(r"([0-9]+)\.([0-9]+)\.([0-9]+)(-.*)?", version)
    line = f"{m[1]}.{m[2]}"
    if m[4] and m[3] != "0":
        rl.fail(f"{version} is a pre-release of a patch. Pre-releases are only of X.Y.0; "
                f"release {line}.{m[3]} directly.")

    tags = rl.gh_lines(f"repos/{os.environ['GH_REPO']}/git/matching-refs/tags/v{line}.",
                       '.[].ref | ltrimstr("refs/tags/")', paginate=True)

    mine = []
    for tag in " ".join(tags).split():
        t = PATTERN.fullmatch(tag[1:]) if tag.startswith("v") else None
        if t and f"{t[1]}.{t[2]}" == line:
            mine.append(tag[1:])

    new = key(version)
    if not mine:
        if new[1] > 0:
            print(f"::warning::{version} is the first release of line {line}. "
                  "A line usually starts with an alpha; starting with a "
                  f"{'beta' if new[1] == 1 else 'stable release'} is not the usual order.",
                  file=sys.stderr)
        print(f"line={line}\nfirst=true")
        return 0

    newest = max(mine, key=key)
    old = key(newest)
    if new <= old or new[1] < old[1]:
        rl.fail(f"{version} can't follow v{newest}, the newest release of line {line}. "
                "An alpha follows a lower alpha, a beta follows an alpha or a lower beta, "
                "and a stable release follows any lower release.")
    print(f"line={line}\nfirst=false")


if __name__ == "__main__":
    rl.main(run, "release-line.sh VERSION", __doc__)
