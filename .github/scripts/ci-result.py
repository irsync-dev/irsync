#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The one check the main branch ruleset requires. NEEDS is the JSON of the
jobs it needs (in a workflow: '${{ toJSON(needs) }}'). Passes when every one
succeeded or was skipped (a docs-only pull request skips the builds), fails
when any failed or was cancelled, and names those jobs.

With --ask-mac, it also looks up the arm64 Mac's job, which runs in
macos.yml, unless the check job was skipped (then no build was needed). It
fails when that job ran and did not pass. GitHub is short of Macs and may
never start it; that passes, with a warning (#1107). While the job may still
start or is running, this waits: up to START_POLLS minutes for the start, and
then until the job ends. When GitHub does not answer, or macos.yml has no run
for this commit, it fails.

Prints "tested=true" when it passes, ready for $GITHUB_OUTPUT, or
"tested=false" when the Mac never started: such a run must not count as one
that tested everything (already-tested.sh).

--ask-mac needs GH_REPO, GITHUB_EVENT_NAME, HEAD_SHA (the head commit of the
pull request, or the pushed commit) and PR (the pull request's number, empty
for a push), and gh a token that may read the repository's actions.
"""
import json
import os
import sys
import time

import releaselib as rl

MAC = "aarch64-apple-darwin"
WORKFLOW = "macos.yml"
# ci.yml's job for the other targets: skipped when no build is needed.
CHECK = "check"
# Seconds between two looks. GitHub allows a repository's workflows 1000
# calls an hour together, and each look takes two.
WAIT = float(os.environ.get("CI_RESULT_WAIT", "60"))
# How many looks to give a job to start, and GitHub to answer. GitHub gives up
# on finding a Mac after 15 to 25 minutes.
START_POLLS = 30
ANSWER_POLLS = 5


def api(endpoint):
    """The JSON GitHub answers, or None when gh fails."""
    out = rl.gh("api", f"repos/{os.environ['GH_REPO']}/actions/{endpoint}")
    return None if out is None else json.loads(out)


def mac_run():
    """The newest run of macos.yml for this commit, and for this pull request
    when there is one (its run-name says which), or None."""
    found = api(f"workflows/{WORKFLOW}/runs?event={os.environ['GITHUB_EVENT_NAME']}"
                f"&head_sha={os.environ['HEAD_SHA']}&per_page=100")
    pr = os.environ.get("PR")
    runs = [r for r in (found or {"workflow_runs": []})["workflow_runs"]
            if not pr or r["display_title"] == f"macOS, #{pr}"]
    return max(runs, key=lambda r: r["id"], default=None)


def mac_job(run_id):
    """The Mac's job in that run: {} when it has none yet, None when GitHub
    does not answer. macos.yml and check.yml both name it after its target."""
    found = api(f"runs/{run_id}/jobs?per_page=100")
    if found is None:
        return None
    return next((j for j in found["jobs"] if j["name"] == f"{MAC} / {MAC}"), {})


def started(job):
    return bool(job.get("runner_name") or job.get("steps"))


def ask_mac():
    """Waits for the Mac's job. Returns what is wrong with it, or None, and
    whether it ran."""
    unanswered = waiting = 0
    while True:
        run = mac_run()
        job = None if run is None else mac_job(run["id"])
        if job is None:
            unanswered += 1
            if unanswered >= ANSWER_POLLS:
                what = f"{WORKFLOW} has no run for this commit" if run is None else "GitHub did not list its jobs"
                return f"{MAC}: not known how it ended: {what}", False
        else:
            unanswered = 0
            if job.get("conclusion") == "success":
                return None, True
            if job.get("conclusion") and started(job):
                return f"{MAC}: {job['conclusion']}, see {run['html_url']}", True
            if job.get("conclusion") or run["status"] == "completed":
                return None, False
            if not started(job):
                waiting += 1
                if waiting >= START_POLLS:
                    return None, False
            print(f"Waiting for {MAC}: {run['html_url']}", file=sys.stderr)
        time.sleep(WAIT)


def run(argv):
    ask = argv[:1] == ["--ask-mac"]
    if ask:
        argv = argv[1:]
    if len(argv) != 1:
        raise rl.Usage
    needs = json.loads(argv[0])
    bad = [f"{name}: {json.dumps(job.get('result')) if job.get('result') is None else job['result']}"
           for name, job in needs.items()
           if job.get("result") not in ("success", "skipped")]
    tested = True
    # A run that fails anyway does not wait for the Mac.
    if ask and not bad and needs.get(CHECK, {}).get("result") != "skipped":
        wrong, tested = ask_mac()
        bad = [wrong] if wrong else []
    for line in bad:
        rl.error(line)
    if bad:
        return 1
    if tested:
        print("Every job succeeded or was skipped.", file=sys.stderr)
    else:
        print(f"::warning::Not tested on macOS: the {MAC} job never started, most likely because"
              " GitHub had no Mac free. Every other job succeeded or was skipped.", file=sys.stderr)
    print(f"tested={'true' if tested else 'false'}")


if __name__ == "__main__":
    rl.main(run, "ci-result.sh [--ask-mac] NEEDS_JSON", __doc__)
