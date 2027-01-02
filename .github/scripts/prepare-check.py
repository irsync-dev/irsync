#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The checks release-prepare.yml makes before it moves the branch
release-X.Y to CANDIDATE, a release candidate (ADR-0075): a branch
candidate-X.Y-YYYYMMDD. Run prepare-check.sh in a checkout of main; it needs
no secret. It prints "line=X.Y", "branch=release-X.Y", "version=VERSION" (the
candidate's) and "candidate=" (its commit), ready for $GITHUB_OUTPUT.

It refuses when:
- the run is not on main;
- CANDIDATE is no candidate, does not exist, or its result is not "ready"
  (candidates.sh);
- its version is a patch, is of another line, is released already, or can't
  follow the line's releases (release-line.sh);
- a release of the line is under way (prepare-busy.sh).

Needs gh, logged in (GH_TOKEN), and GH_REPO. GITHUB_REF may be unset outside
a runner.
"""
import os
import re
import subprocess
import sys

import candidates
import releaselib as rl

HERE = os.path.dirname(os.path.abspath(__file__))


def sibling(name, *args, **kw):
    """Runs the program name beside this one, with the same Python."""
    return subprocess.run([sys.executable, os.path.join(HERE, name), *args], **kw)


def release_tags(line):
    # A failed gh call stops the program; it must not read as "not there".
    return rl.gh_lines(f"repos/{os.environ['GH_REPO']}/git/matching-refs/tags/v{line}.",
                       '.[].ref | ltrimstr("refs/tags/")', paginate=True)


def order_and_busy(version, line):
    """The exit code of the two checks every release needs: VERSION may
    follow the line's releases, and no release of the line is under way. A
    read-only token sees no drafts, so the push job runs the second again,
    with write access, right before it pushes."""
    return (sibling("release-line.py", version, stdout=subprocess.DEVNULL).returncode
            or sibling("prepare-busy.py", line).returncode)


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    name = argv[0]
    ref = os.environ.get("GITHUB_REF", "")
    if ref and ref != "refs/heads/main":
        rl.fail(f"Run this workflow on main: gh workflow run release-prepare.yml --ref main -f "
                f"candidate={name} (this run is on {ref}).")
    if not candidates.BRANCH_RE.fullmatch(name):
        rl.fail(f"'{name}' is no release candidate (candidate-X.Y-YYYYMMDD). To list them: "
                ".github/scripts/candidates.sh")
    sha = dict(candidates.branches()).get(name)
    if not sha:
        rl.fail(f"There is no release candidate {name}. They are deleted after "
                f"{candidates.KEEP_DAYS} days. To list them: .github/scripts/candidates.sh")
    got, says, link = candidates.result(sha)
    if got != "ready":
        why = " ".join(filter(None, [says, link]))
        rl.fail(f"{name} is not ready but {got}{f' ({why})' if why else ''}. Only a ready "
                "candidate is released.")
    version = candidates.made_of(sha)[0]
    branch = rl.release_branch(version)
    line = branch.removeprefix("release-")
    if not name.startswith(f"candidate-{line}-"):
        rl.fail(f"{name} holds {version}, which is not of its line.")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.0(-.*)?", version):
        rl.fail(f"{version} is a patch. A patch is bumped with a pull request to {branch}.")
    tags = release_tags(line)
    for t in (f"v{line}.0", f"v{version}"):
        if t in tags:
            rl.fail(f"{t} is released already, so {name} ({version}) can't be. Take a candidate "
                    "with a newer version.")
    code = order_and_busy(version, line)
    if code:
        return code
    print(f"line={line}\nbranch={branch}\nversion={version}\ncandidate={sha}")


if __name__ == "__main__":
    rl.main(run, "prepare-check.sh CANDIDATE", __doc__)
