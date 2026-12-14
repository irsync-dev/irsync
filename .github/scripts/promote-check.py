#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The release gate's check of the prerelease run it releases
(docs/adr/ADR-0045-release-from-a-prerelease-run.md). TAG is vX.Y.Z, BRANCH
release-X.Y, SHA the commit the gate runs on (GITHUB_SHA). RUN is the id of
a prerelease.yml run; empty means the newest green prerelease.yml run of
BRANCH at SHA. Prints "run=ID", ready for $GITHUB_OUTPUT.

It stops at the first failed check:
- RUN is a number, or empty and a green run of SHA exists.
- The run is a run of .github/workflows/prerelease.yml, and it succeeded.
- It ran on BRANCH, at SHA: the release is built from the commit the gate's
  own checks (release-start-check.sh) ran on.
- SHA is still the tip of BRANCH: nothing was added since.
- The run still has every file a release is made from, none expired: the
  plan's manifest, the global files, dist's cache and one build per target
  in dist-workspace.toml. GitHub keeps them 90 days.

Needs gh, logged in (GH_TOKEN, may read the repo's actions), and GH_REPO.
Run it in a checkout of SHA, which dist-workspace.toml is read from.
"""
import json
import os
import re

import releaselib as rl

WORKFLOW = ".github/workflows/prerelease.yml"


def api(endpoint):
    out = rl.gh("api", endpoint)
    if out is None:
        rl.fail(f"Could not read {endpoint} from GitHub.")
    return json.loads(out)


def wanted_artifacts():
    """The artifacts a release is made from, by name."""
    targets = rl.read_toml("dist-workspace.toml", "dist", "targets")
    return (["artifacts-plan-dist-manifest", "artifacts-build-global", "cargo-dist-cache"]
            + [f"artifacts-build-local-{t}" for t in targets])


def run(argv):
    if len(argv) != 4:
        raise rl.Usage
    tag, branch, sha, run_id = argv
    rl.check_release_tag(tag)
    if not re.fullmatch(r"release-[0-9]+\.[0-9]+", branch):
        rl.fail(f"'{branch}' is not a release branch (release-X.Y).")
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        rl.fail(f"'{sha}' is not a full commit id.")
    repo = os.environ["GH_REPO"]
    start = f"gh workflow run prerelease.yml --ref {branch}"

    if not run_id:
        runs = api(f"repos/{repo}/actions/workflows/prerelease.yml/runs"
                   f"?branch={branch}&status=success&head_sha={sha}&per_page=1")["workflow_runs"]
        if not runs:
            rl.fail(f"No green prerelease run of {branch} at {sha}. Start one ({start}), "
                    "try its files, then start the gate again.")
        run_id = str(runs[0]["id"])
    elif not re.fullmatch(r"[0-9]+", run_id):
        rl.fail(f"'{run_id}' is not a run id. Give the number of a prerelease.yml run, "
                "as gh run list --workflow prerelease.yml shows it.")

    r = api(f"repos/{repo}/actions/runs/{run_id}")
    if r.get("path") != WORKFLOW:
        rl.fail(f"Run {run_id} is a run of {r.get('path')}, not of {WORKFLOW}.")
    if r.get("conclusion") != "success":
        rl.fail(f"Run {run_id} did not succeed (status {r.get('status')}, conclusion "
                f"{r.get('conclusion')}). Only a green prerelease run is released.")
    if r.get("head_branch") != branch:
        rl.fail(f"Run {run_id} ran on {r.get('head_branch')}, not on {branch}.")
    if r.get("head_sha") != sha:
        rl.fail(f"Run {run_id} built {r.get('head_sha')}, but the gate runs on {sha}, the tip "
                f"of {branch} when it started. Release a run of the tip: {start}.")

    tip = api(f"repos/{repo}/git/ref/heads/{branch}")["object"]["sha"]
    if tip != sha:
        rl.fail(f"{branch} moved on to {tip} since the gate started on {sha}. Start a "
                f"prerelease run of the new tip ({start}), then the gate again.")

    have = {a["name"]: a["expired"]
            for a in api(f"repos/{repo}/actions/runs/{run_id}/artifacts?per_page=100")["artifacts"]}
    expired = [n for n in wanted_artifacts() if have.get(n)]
    missing = [n for n in wanted_artifacts() if n not in have]
    if expired:
        rl.fail(f"The files of run {run_id} have expired ({', '.join(expired)}); GitHub keeps "
                f"them 90 days. Start a new prerelease run ({start}).")
    if missing:
        rl.fail(f"Run {run_id} lacks files a release is made from: {', '.join(missing)}.")

    print(f"run={run_id}")


if __name__ == "__main__":
    rl.main(run, "promote-check.sh TAG BRANCH SHA RUN", __doc__)
