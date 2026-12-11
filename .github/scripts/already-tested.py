#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Says whether a push needs CI's builds, as two lines ready for
$GITHUB_OUTPUT, like code-changed.sh: "code=false" when a pull request run
already passed on exactly what was pushed, "code=true" when not. "site" is
always false: site.yml checks the site after a push.

A pull request run tests the pull request merged into its base as the base
was then. When the base has not moved by the time it is merged, the commit
that lands has the same tree (the same files) as the one the run tested, and
running CI on it again repeats that run (#601). A passing pull request run
records the tree it tested as an artifact, ci-passed-TREE (the `CI result`
job in ci.yml). The push is already tested when such an artifact exists and
its run

- was a pull_request run of .github/workflows/ci.yml that succeeded,
- for the head commit of a pull request the pushed commit belongs to,

and the push, from BEFORE to SHA, changes nothing the Rust caches' keys are
made of (CACHE_INPUTS): only runs on main save the caches, and a skipped run
would not.

BEFORE and SHA are the push's github.event.before and github.sha, and both
must be in the checkout. Anything in doubt prints "code=true": an all-zero
or unknown BEFORE, a diff git cannot make, an answer GitHub does not give.
GH_REPO names the repository; gh needs a token that may read its actions.
"""
import fnmatch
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


def say(msg):
    print(f"already-tested.sh: {msg}", file=sys.stderr)


def api(endpoint):
    """The JSON GitHub answers, or None when gh fails."""
    out = rl.gh("api", endpoint)
    return None if out is None else json.loads(out)


def git(*args):
    r = subprocess.run(["git", *args], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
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
    return None, f"no passing pull request run tested the tree {tree}"


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    before, sha = argv
    found, why = tested(before, sha)
    say(f"{'skipping the builds' if found else 'running the builds'}: {why}")
    print(f"code={'false' if found else 'true'}\nsite=false")


if __name__ == "__main__":
    rl.main(run, "already-tested.sh BEFORE SHA", __doc__)
