#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Says whether a push needs CI's builds, as four lines ready for
$GITHUB_OUTPUT, like code-changed.sh: "code=false" when a pull request run
already passed on exactly what was pushed, "code=true" when not. "release" is
true whenever the push changes code (or BEFORE is not known), tested or not:
a pull request run builds the release only when the pull request touches
what it is made from (#1019), so main builds it after every change. "site" is
always false: site.yml checks the site after a push. "scripts" is always
true: when main builds, it runs the script tests on every system (#1068).

A pull request run tests the pull request merged into its base as the base
was then. When the base has not moved by the time it is merged, the commit
that lands has the same tree (the same files) as the one the run tested, and
running CI on it again repeats that run (#601). A passing pull request run
records the tree it tested as an artifact, ci-passed-TREE (the `CI result`
job in ci.yml). The push is already tested when such an artifact exists and
its run

- was a pull_request run of .github/workflows/ci.yml that succeeded,
- for the head commit of a pull request the pushed commit belongs to,

or, failing that, when a run tested an earlier commit of that pull request
and what it tested differs from SHA only in what is not code (#656): a push
to the pull request that adds only docs skips the builds (code-changed.sh,
#330) and records no tree, so the merge after a fix to a bump's release
notes would otherwise run everything again. Such a run

- was a pull_request run of ci.yml for that pull request (by its number)
  that succeeded, on one of the commits the push brings, newest first,
- recorded a tree, ci-passed-T0, that is the merge of its commit into one
  of main's last commits (git merge-tree rebuilds it, so it can be compared),
- and the diff from T0 to SHA's tree touches no code, by code-changed.sh's
  rules. That diff holds what main gained in between as well, so a run whose
  main has since gained code does not count.

and the push, from BEFORE to SHA, changes nothing the Rust caches' keys are
made of (CACHE_INPUTS): only runs on main save the caches, and a skipped run
would not.

An earlier run counts only after a merge commit: a squash or rebase merge
makes new commits, so the run's commit is not among those the push brings,
and the builds run.

BEFORE and SHA are the push's github.event.before and github.sha, and both
must be in the checkout. Anything in doubt prints "code=true": an all-zero
or unknown BEFORE, a diff git cannot make, an answer GitHub does not give.
GH_REPO names the repository; gh needs a token that may read its actions.
"""
import fnmatch
import importlib.util
import json
import os
import re
import subprocess
import sys

import releaselib as rl

# What rust-cache builds its keys from (Cargo.lock, every Cargo.toml, the
# toolchain, cargo's config) and the workflows that set the rest. fnmatch's *
# matches a / too.
CACHE_INPUTS = ["Cargo.lock", "Cargo.toml", "*/Cargo.lock", "*/Cargo.toml",
                "rust-toolchain*", "*/rust-toolchain*", ".cargo/*", "*/.cargo/*",
                ".github/workflows/*"]
WORKFLOW = ".github/workflows/ci.yml"
# How far back to look for an earlier run: the commits of the push, and the
# commits of main its pull request may have been merged into when it ran.
MAX_COMMITS = 20
MAX_BASES = 50


def load_code_changed():
    """code-changed.py, for its rules of what is code."""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "code-changed.py")
    spec = importlib.util.spec_from_file_location("code_changed", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def say(msg):
    print(f"already-tested.sh: {msg}", file=sys.stderr)


def api(endpoint):
    """The JSON GitHub answers, or None when gh fails."""
    out = rl.gh("api", endpoint)
    return None if out is None else json.loads(out)


def git(*args):
    r = subprocess.run(rl.program("git", *args), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                       text=True)
    return None if r.returncode else r.stdout.strip()


def tested(before, sha):
    """The run that already tested SHA, or None, with the reason why not."""
    if re.fullmatch(r"0+", before) or git("cat-file", "-e", f"{before}^{{commit}}") is None:
        return None, f"the commit before the push, {before}, is not known"
    paths = git("diff", "--no-renames", "--name-only", before, sha)
    if paths is None:
        return None, f"git cannot compare {before} with {sha}"
    keyed = [p for p in paths.splitlines() if any(fnmatch.fnmatchcase(p, c) for c in CACHE_INPUTS)]
    if keyed:
        return None, f"the push changes what the caches' keys are made of: {', '.join(keyed)}"
    tree = git("rev-parse", f"{sha}^{{tree}}")
    repo = os.environ["GH_REPO"]
    pulls = api(f"repos/{repo}/commits/{sha}/pulls")
    if pulls is None:
        return None, "GitHub did not say which pull request the commit belongs to"
    heads = {p["head"]["sha"] for p in pulls}
    if not heads:
        return None, "the commit belongs to no pull request"
    numbers = {p["number"] for p in pulls}
    found = api(f"repos/{repo}/actions/artifacts?name=ci-passed-{tree}&per_page=100")
    if found is None:
        return None, "GitHub did not list the artifacts"
    for artifact in found["artifacts"]:
        run_id = artifact["workflow_run"]["id"]
        if artifact["expired"] or artifact["workflow_run"]["head_sha"] not in heads:
            continue
        run = api(f"repos/{repo}/actions/runs/{run_id}")
        if (run is not None and run["event"] == "pull_request" and run["path"] == WORKFLOW
                and run["conclusion"] == "success" and run["head_sha"] in heads):
            return run, f"run {run_id} of the pull request passed on the same tree, {tree}"
    found, why = earlier(before, sha, tree, numbers)
    if found is not None:
        return found, why
    return None, f"no passing pull request run tested the tree {tree}, {why}"


def rebuilt(tested, commit, bases):
    """Whether the tree TESTED is in the checkout, or can be made as the
    merge of COMMIT into one of BASES, as a pull request run merges it."""
    if git("cat-file", "-e", f"{tested}^{{tree}}") is not None:
        return True
    for base in bases:
        out = git("merge-tree", "--write-tree", base, commit)
        if out is not None and out.splitlines()[0] == tested:
            return True
    return False


def earlier(before, sha, tree, numbers):
    """A passing run of the pull request on an earlier commit, when what it
    tested differs from TREE in nothing but what is not code (#656); or None,
    with the reason why not."""
    commits = git("rev-list", f"--max-count={MAX_COMMITS}", f"{before}..{sha}")
    bases = git("rev-list", "--first-parent", f"--max-count={MAX_BASES}", before)
    if not commits or not bases:
        return None, "and the push brings no commits to look for an earlier run on"
    repo = os.environ["GH_REPO"]
    cc = load_code_changed()
    why = "nor one on an earlier commit of the pull request"
    for commit in commits.split():
        runs = api(f"repos/{repo}/actions/workflows/{os.path.basename(WORKFLOW)}/runs"
                   f"?event=pull_request&head_sha={commit}&status=success&per_page=100")
        if runs is None:
            return None, "and GitHub did not list the runs of the pull request"
        for run in runs["workflow_runs"]:
            if not (run["event"] == "pull_request" and run["path"] == WORKFLOW
                    and run["conclusion"] == "success" and run["head_sha"] == commit
                    and any(p["number"] in numbers for p in run.get("pull_requests") or [])):
                continue
            found = api(f"repos/{repo}/actions/runs/{run['id']}/artifacts?per_page=100")
            if found is None:
                return None, "and GitHub did not list the artifacts of a run"
            for artifact in found["artifacts"]:
                name = artifact["name"]
                if artifact["expired"] or not name.startswith("ci-passed-"):
                    continue
                tested = name.removeprefix("ci-passed-")
                if not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", tested) or not rebuilt(
                        tested, commit, bases.split()):
                    why = f"and run {run['id']} tested a tree, {tested}, no merge of {commit} makes"
                    continue
                paths = git("diff", "--no-renames", "--name-only", tested, tree)
                if paths is None:
                    return None, f"and git cannot compare {tested} with {tree}"
                # Every cache input is code too.
                code = [p for p in paths.splitlines() if cc.is_code(p)]
                if code:
                    why = (f"and from what run {run['id']} tested, {tested}, the push changes"
                           f" code: {', '.join(code[:5])}")
                    continue
                return run, (f"run {run['id']} of the pull request passed on {commit}, and from"
                             f" what it tested, {tested}, the push changes no code")
    return None, why


def changes_code(before, sha):
    """Whether the push from BEFORE to SHA changes code, by code-changed.sh's
    rules; True when in doubt."""
    if re.fullmatch(r"0+", before) or git("cat-file", "-e", f"{before}^{{commit}}") is None:
        return True
    paths = git("diff", "--no-renames", "--name-only", before, sha)
    if paths is None:
        return True
    return any(load_code_changed().is_code(p) for p in paths.splitlines())


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    before, sha = argv
    found, why = tested(before, sha)
    say(f"{'skipping the builds' if found else 'running the builds'}: {why}")
    release = changes_code(before, sha)
    say(f"{'running' if release else 'skipping'} the release build")
    print(f"code={'false' if found else 'true'}\nrelease={str(release).lower()}\nsite=false\nscripts=true")


if __name__ == "__main__":
    rl.main(run, "already-tested.sh BEFORE SHA", __doc__)
