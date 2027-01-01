#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Creates the branch release-LINE (for example release-1.3) at main, or
rebases it onto main, on GitHub. release-prepare.yml runs prepare-branch.sh
after prepare-check.sh, in a full clone whose origin it may push to (the
deploy key); the "Release branches" rule lets only that key past. MAIN_SHA is
the commit of main that prepare-check.sh checked: if main has moved since (the
approval in between can take hours), nothing is pushed.

- No release-X.Y yet: it is created at main.
- Otherwise its own commits (those not on main) are rebased onto main, and the
  result is pushed with a lease on the old tip: if anyone moved the branch in
  the meantime, nothing is pushed. Commits main already has are dropped by the
  rebase.
- On a conflict nothing is pushed. The error says how to rebase by hand into a
  branch of one's own and to hand that in as FIXED_BRANCH.
- With FIXED_BRANCH: it must start at main, have no merges, and hold the same
  commits as release-X.Y's own (by author and subject, in order; some may be
  left out, none added). Then it becomes release-X.Y, with the same lease, and
  the fixed branch is deleted.

With --candidate LINE SHA, release-LINE moves to SHA instead, the commit of a
release candidate (ADR-0075), with the same lease. SHA must be the tip of a
branch candidate-LINE-YYYYMMDD and one commit on top of main. release-LINE
must lose nothing by it: each of its commits has to be in the candidate,
unless it
- is an older release's own "Release v..." commit, or a merge;
- has the same change as a commit in the candidate, or one of the two names
  the other ("cherry picked from commit", as git cherry-pick -x writes it);
- is on main and in no release: an earlier candidate that was not released
  brought it, and this candidate is older.

Never pushes without a lease.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile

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


def run_candidate(line, sha):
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


def run(argv):
    if argv[:1] == ["--candidate"]:
        if len(argv) != 3:
            raise rl.Usage
        return run_candidate(*argv[1:])
    if len(argv) not in (2, 3):
        raise rl.Usage
    line, checked = argv[:2]
    fixed = argv[2] if len(argv) == 3 else ""

    if not re.fullmatch(r"[0-9]+\.[0-9]+", line):
        rl.fail(f"'{line}' is not a release line such as 1.3.")
    if not re.fullmatch(r"[0-9a-f]{40}", checked):
        rl.fail(f"'{checked}' is not a full commit SHA.")
    if fixed:
        if fixed == "main" or fixed.startswith(("release-", "pinned/", "-")):
            rl.fail(f"The fixed branch can't be {fixed}.")
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._/-]*", fixed):
            rl.fail(f"The fixed branch name '{fixed}' has odd characters.")
    branch = f"release-{line}"

    fetch()
    main = out("git", "rev-parse", "--verify", "origin/main")
    if main != checked:
        rl.fail(f"main moved since the checks ran (they saw {checked}, main is now {main}). "
                "Nothing was pushed. Start the workflow again.")

    old = tip_of(branch)
    if not old:
        if fixed:
            rl.fail(f"{branch} does not exist, so there is nothing to fix. Start the workflow "
                    "again without fixed-branch.")
        rl.must("git", "push", "--quiet", "origin", f"{main}:refs/heads/{branch}")
        print(f"created {branch} at {main}")
        return 0

    if fixed:
        new = tip_of(fixed)
        if not new:
            rl.fail(f"The fixed branch {fixed} does not exist on GitHub.")
        if subprocess.run(rl.program("git", "merge-base", "--is-ancestor", main, new)).returncode:
            rl.fail(f"{fixed} does not start at the current main ({main}). Rebase it onto "
                    "origin/main again and push it.")
        merges = out("git", "rev-list", "--merges", f"{main}..{new}")
        if merges:
            rl.fail(f"{fixed} has merge commits ({merges}). Rebase it without merges.")
        # Every commit of the fixed branch must be one of release-X.Y's own, in
        # the same order; a commit main already has may be left out.
        fixed_commits = out("git", "log", "--reverse", "--format=%an%x09%s",
                            f"{main}..{new}").splitlines()
        own = iter(out("git", "log", "--reverse", "--format=%an%x09%s",
                       f"{main}..{old}").splitlines())
        if not all(c in own for c in fixed_commits):
            rl.fail(f"{fixed} has commits that are not {branch}'s own (by author and subject, in "
                    f"order). It may only hold {branch}'s commits, rebased onto main.")
        lease_push(branch, old, new)
        rl.must("git", "push", "--quiet", "origin", "--delete", fixed)
        print(f"replaced {branch} with {fixed}: {old} -> {new}")
        return 0

    work = tempfile.mkdtemp()
    try:
        rl.must("git", "worktree", "add", "--quiet", "--detach", work, old)
        env = dict(os.environ, GIT_COMMITTER_NAME="irsync release bot",
                   GIT_COMMITTER_EMAIL="release-bot@irsync.org")
        if subprocess.run(rl.program("git", "-C", work, "-c", "core.hooksPath=/dev/null", "rebase",
                           "--quiet", main), env=env, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL).returncode:
            files = out("git", "-C", work, "diff", "--name-only", "--diff-filter=U")
            files = " ".join(files.split("\n")) if files else ""
            rl.must("git", "-C", work, "rebase", "--abort")
            rl.fail(f"Rebasing {branch} onto main ({main}) conflicts in: {files}. Nothing was "
                    "pushed. Rebase it by hand into a branch of your own, then hand that in:\n"
                    "  git fetch origin\n"
                    f"  git switch -c fix-{line} origin/{branch}\n"
                    "  git rebase origin/main      # resolve each conflict, git add, git rebase "
                    "--continue\n"
                    f"  git push origin fix-{line}\n"
                    "  gh workflow run release-prepare.yml --ref main -f version=VERSION -f "
                    f"fixed-branch=fix-{line}")
        new = out("git", "-C", work, "rev-parse", "HEAD")
        lease_push(branch, old, new)
        print(f"rebased {branch} onto {main}: {old} -> {new}")
    finally:
        subprocess.run(rl.program("git", "worktree", "remove", "--force", work),
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    rl.main(run, "prepare-branch.sh LINE MAIN_SHA [FIXED_BRANCH] | --candidate LINE SHA", __doc__)
