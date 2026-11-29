#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The checks release-prepare.yml makes before it creates or rebases the
branch release-X.Y for VERSION (without the "v": 1.3.0, 1.3.0-beta.1). Run
prepare-check.sh in a checkout of main; it needs no secret. It prints
"line=X.Y", "branch=release-X.Y" and "fixed=" (the fixed branch, or empty),
ready for $GITHUB_OUTPUT.

release-X.Y is rebased onto main only while main is on the line, before
X.Y.0, and while no release of the line is under way. So it refuses when:
- the run is not on main;
- VERSION is a patch (patches are bumped on release-X.Y itself);
- Cargo.toml and dist.toml on main do not hold VERSION;
- the tag vX.Y.0 or vVERSION exists, or VERSION can't follow the line's
  releases (release-line.sh);
- a release of the line is under way (prepare-busy.sh);
- FIXED_BRANCH is release-*, pinned/*, main, an odd name, or does not exist
  on GitHub.

Needs gh, logged in (GH_TOKEN), and GH_REPO. GITHUB_REF may be unset outside
a runner.
"""
import os
import re
import subprocess
import sys

import releaselib as rl

HERE = os.path.dirname(os.path.abspath(__file__))


def sibling(name, *args, **kw):
    """Runs the program name beside this one, with the same Python."""
    return subprocess.run([sys.executable, os.path.join(HERE, name), *args], **kw)


def run(argv):
    if len(argv) not in (1, 2):
        raise rl.Usage
    version = argv[0]
    fixed = argv[1] if len(argv) == 2 else ""

    if fixed:
        if fixed == "main" or fixed.startswith(("release-", "pinned/", "-")):
            rl.fail(f"The fixed branch can't be {fixed}. Push the rebased commits to a branch "
                    "of your own, such as fix-X.Y.")
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._/-]*", fixed):
            rl.fail(f"The fixed branch name '{fixed}' has odd characters. Use letters, digits, "
                    "'.', '_', '-' and '/'.")

    ref = os.environ.get("GITHUB_REF", "")
    if ref and ref != "refs/heads/main":
        rl.fail(f"Run this workflow on main: gh workflow run release-prepare.yml --ref main -f "
                f"version={version} (this run is on {ref}).")

    branch = rl.release_branch(version)
    line = branch.removeprefix("release-")
    tag = f"v{version}"

    m = re.fullmatch(r"[0-9]+\.[0-9]+\.([0-9]+)", version)
    if m and int(m[1]) > 0:
        rl.fail(f"{version} is a patch. A patch is bumped with a pull request to {branch}, not "
                "on main, and needs no preparing; start the gate there: gh workflow run "
                f"release-gate.yml --ref {branch} -f version={version}")

    if sibling("check-release-tag.py", "--versions", tag, stdout=subprocess.DEVNULL,
               stderr=subprocess.DEVNULL).returncode:
        main_version = rl.read_toml("Cargo.toml", "workspace", "package", "version")
        base = sibling("bump-branch.py", version, main_version, stdout=subprocess.PIPE,
                       text=True).stdout.rstrip("\n")
        if base == "main":
            rl.fail(f"main holds version {main_version}, not {version}. Bump it on main first: "
                    f".github/scripts/bump-version.sh {version}, then merge the pull request "
                    "and start this workflow again.")
        rl.fail(f"main has moved on to {main_version}, so it has left the line {line}. Bump "
                f"{version} on {branch} instead (.github/scripts/bump-version.sh {version} on "
                f"{branch}, then gh pr create --fill --base {branch}) and start the gate there: "
                f"gh workflow run release-gate.yml --ref {branch} -f version={version}")

    # A failed gh call stops the program; it must not read as "not there".
    repo = os.environ["GH_REPO"]
    tags = rl.gh_lines(f"repos/{repo}/git/matching-refs/tags/v{line}.",
                       '.[].ref | ltrimstr("refs/tags/")', paginate=True)
    for t in (f"v{line}.0", tag):
        if t in tags:
            rl.fail(f"The tag {t} exists, so {branch} is no longer rebased onto main. Bump "
                    f"{version} on {branch} with a pull request and start the gate there: gh "
                    f"workflow run release-gate.yml --ref {branch} -f version={version}")

    code = sibling("release-line.py", version, stdout=subprocess.DEVNULL).returncode
    if code:
        return code

    # A release of the line under way. A read-only token sees no drafts, so the
    # push job runs this again, with write access, right before it pushes.
    code = sibling("prepare-busy.py", line).returncode
    if code:
        return code

    if fixed:
        heads = rl.gh_lines(f"repos/{repo}/git/matching-refs/heads/{fixed}",
                            '.[].ref | ltrimstr("refs/heads/")', paginate=True)
        if fixed not in heads:
            rl.fail(f"The fixed branch {fixed} does not exist on GitHub. Push it first: git "
                    f"push origin {fixed}")

    print(f"line={line}")
    print(f"branch={branch}")
    print(f"fixed={fixed}")


if __name__ == "__main__":
    rl.main(run, "prepare-check.sh VERSION [FIXED_BRANCH]", __doc__)
