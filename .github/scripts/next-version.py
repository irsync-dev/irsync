#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prints the version the next release candidate gets (ADR-0075), without the
"v". Run it at the root of the repo.

packaging/next-release says in one line what main works towards:

    1.3.0-beta      the next beta: its number is one above the highest beta
                    of 1.3.0 that has a tag on GitHub, or 1
    1.3.0-alpha     the same for alphas
    1.3.0           the stable release

Patches are not made from main, so nothing else is allowed. It fails when
the version can't come next on its line, such as one that is released already
(release-line.sh has the rules): then packaging/next-release has to change.

Needs gh, logged in (GH_TOKEN), and GH_REPO.
"""
import os
import re
import subprocess
import sys

import releaselib as rl

HERE = os.path.dirname(os.path.abspath(__file__))
FILE = "packaging/next-release"
LINE_RE = re.compile(r"([0-9]+\.[0-9]+\.0)(?:-(alpha|beta))?\n?")


def run(argv):
    if argv:
        raise rl.Usage
    if not os.path.isfile(FILE):
        rl.fail(f"There is no {FILE}. It says what main works towards, such as 1.3.0-beta.")
    with open(FILE, encoding="utf-8") as f:
        text = f.read()
    m = LINE_RE.fullmatch(text)
    if not m:
        rl.fail(f"{FILE} must be one line: X.Y.0-alpha, X.Y.0-beta or X.Y.0, "
                f"not {text.strip()!r}.")
    version, channel = m.groups()
    if channel:
        start = f"v{version}-{channel}."
        tags = rl.gh_lines(f"repos/{os.environ['GH_REPO']}/git/matching-refs/tags/{start}",
                           '.[].ref | ltrimstr("refs/tags/")', paginate=True)
        numbers = [int(n) for n in (t.removeprefix(start) for t in tags)
                   if re.fullmatch(r"[0-9]+", n)]
        version = f"{version}-{channel}.{max(numbers, default=0) + 1}"
    code = subprocess.run([sys.executable, os.path.join(HERE, "release-line.py"), version],
                          stdout=subprocess.DEVNULL).returncode
    if code:
        rl.error(f"{FILE} says {text.strip()}, which can't be released next. Change it in a "
                 "pull request to what main works towards now.")
        return code
    print(version)


if __name__ == "__main__":
    rl.main(run, "next-version.sh", __doc__)
