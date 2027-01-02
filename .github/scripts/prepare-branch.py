#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Moves the branch release-LINE (for example release-1.3) on GitHub to SHA,
the commit of a release candidate (ADR-0075), or creates it there.
release-prepare.yml runs prepare-branch.sh after prepare-check.sh, in a full
clone whose origin it may push to (the deploy key); the "Release branches"
rule lets only that key past.

SHA must be the tip of a branch candidate-LINE-YYYYMMDD and one commit on top
of main. release-LINE must lose nothing by the move: each of its commits has
to be in the candidate, unless it
- is an older release's own "Release v..." commit, or a merge;
- has the same change as a commit in the candidate, or one of the two names
  the other ("cherry picked from commit", as git cherry-pick -x writes it);
- is on main and in no release: an earlier candidate that was not released
  brought it, and this candidate is older.

It moves the branch with a lease on the old tip: if anyone moved it in the
meantime, nothing is pushed.
"""
import re
import subprocess
import sys

import releaselib as rl


def out(*cmd):
    """cmd's stdout, as $(cmd) gives it; stops with its exit if it fails, as
    set -e does."""
    code, text = rl.run(*cmd)
    if code:
        sys.exit(code)
    return text


def git_ok(*args):
    return subprocess.run(rl.program("git", *args), stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL).returncode == 0


def fetch():
    rl.must("git", "fetch", "--quiet", "--prune", "--tags", "origin",
            "+refs/heads/*:refs/remotes/origin/*")


def tip_of(branch):
    """The commit of branch on GitHub, or None when there is no such branch."""
    code, sha = rl.run("git", "rev-parse", "--verify", "--quiet", f"refs/remotes/origin/{branch}")
    return None if code else sha


def lease_push(branch, old, new):
    if subprocess.run(rl.program("git", "push", "--quiet", f"--force-with-lease=refs/heads/{branch}:{old}",
                       "origin", f"{new}:refs/heads/{branch}")).returncode:
        rl.fail(f"Could not push {branch}. If someone moved it since this run read it "
                f"({old}), start the workflow again.")


def lost(old, new):
    """The commits of old, as "ID SUBJECT", that a move to new would lose."""
    found = []
    # Without merges, and without those whose change is in new as well.
    listed = out("git", "log", "--no-merges", "--cherry-pick", "--right-only", "--format=%H %s",
                 f"{new}...{old}")
    for entry in listed.splitlines():
        sha, _, subject = entry.partition(" ")
        if rl.TAG_RE.fullmatch(subject.removeprefix("Release ")) and subject.startswith("Release "):
            continue
        picked = re.findall(r"cherry picked from commit ([0-9a-f]{40})",
                            out("git", "log", "-1", "--format=%B", sha))
        if any(git_ok("merge-base", "--is-ancestor", p, new) for p in picked):
            continue
        if out("git", "log", "-1", "--format=%H", "--fixed-strings",
               f"--grep=cherry picked from commit {sha}", f"{old}..{new}"):
            continue
        in_release = any(rl.TAG_RE.fullmatch(t)
                         for t in out("git", "tag", "--contains", sha).splitlines())
        if git_ok("merge-base", "--is-ancestor", sha, "origin/main") and not in_release:
            continue
        found.append(f"{sha[:10]} {subject}")
    return found


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    line, sha = argv
    if not re.fullmatch(r"[0-9]+\.[0-9]+", line):
        rl.fail(f"'{line}' is not a release line such as 1.3.")
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        rl.fail(f"'{sha}' is not a full commit SHA.")
    branch = f"release-{line}"
    fetch()
    # The approval since the checks can take long; a candidate may be gone.
    names = out("git", "for-each-ref", "--format=%(refname:lstrip=3) %(objectname)",
                f"refs/remotes/origin/candidate-{line}-*")
    if sha not in [n.split(" ")[1] for n in names.splitlines()]:
        rl.fail(f"No branch candidate-{line}-... is at {sha} any more. Nothing was pushed. "
                "Pick another candidate: .github/scripts/candidates.sh")
    parents = out("git", "log", "-1", "--format=%P", sha).split()
    if len(parents) != 1 or not git_ok("merge-base", "--is-ancestor", parents[0], "origin/main"):
        rl.fail(f"{sha} is not one commit on top of main, so it is no release candidate. "
                "Nothing was pushed.")
    old = tip_of(branch)
    if not old:
        rl.must("git", "push", "--quiet", "origin", f"{sha}:refs/heads/{branch}")
        print(f"created {branch} at {sha}")
        return 0
    if old == sha:
        print(f"{branch} is at {sha} already")
        return 0
    missing = lost(old, sha)
    if missing:
        rl.fail(f"{branch} has commits that the candidate lacks: {'; '.join(missing)}. Nothing "
                "was pushed. Bring each to main (git cherry-pick -x), and release a candidate "
                "made after that.")
    lease_push(branch, old, sha)
    print(f"moved {branch} to the candidate: {old} -> {sha}")
    return 0


if __name__ == "__main__":
    rl.main(run, "prepare-branch.sh LINE SHA", __doc__)
