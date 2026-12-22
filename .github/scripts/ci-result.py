#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The one check the main branch ruleset requires. NEEDS is the JSON of the
jobs it needs (in a workflow: '${{ toJSON(needs) }}'). Passes when every one
succeeded or was skipped (a docs-only pull request skips the builds), fails
when any failed or was cancelled, and names those jobs.

With --mac-may-not-start, a run also passes when GitHub had no arm64 Mac free
and never started the check job for one (#1107). It cancels such a job after
about 15 minutes. A Mac job that started and then failed, was cancelled or
timed out still fails the run. check.yml lets that job fail without failing
the run, so NEEDS cannot be trusted for the check jobs: this asks GitHub how
each of them ended. When GitHub does not answer, or the Mac's job is not
there, it fails.

Prints "tested=true" when it passes, ready for $GITHUB_OUTPUT, or
"tested=false" when the Mac never started: such a run must not count as one
that tested everything (already-tested.sh).

GH_REPO names the repository, GITHUB_RUN_ID and GITHUB_RUN_ATTEMPT the run;
gh needs a token that may read its actions.
"""
import json
import os
import sys
import time

import releaselib as rl

MAC = "aarch64-apple-darwin"
# ci.yml's job that calls check.yml for each target.
CHECK = "check"
# GitHub may list a job as unfinished for a moment after it ended.
TRIES = 4
WAIT = float(os.environ.get("CI_RESULT_WAIT", "5"))


def check_jobs():
    """{target: job} of the run's check jobs. Each is named after its target
    twice, by ci.yml and by check.yml: "TARGET / TARGET"."""
    endpoint = (f"repos/{os.environ['GH_REPO']}/actions/runs/{os.environ['GITHUB_RUN_ID']}"
                f"/attempts/{os.environ['GITHUB_RUN_ATTEMPT']}/jobs?per_page=100")
    out = rl.gh("api", endpoint)
    if out is None:
        rl.fail("GitHub did not list the jobs of this run, so how the Mac's job ended is not known.")
    found = {}
    for job in json.loads(out)["jobs"]:
        names = job["name"].split(" / ")
        if len(names) > 1 and names[-1] == names[-2]:
            found[names[-1]] = job
    return found


def never_started(job):
    return job["conclusion"] == "cancelled" and not job.get("runner_name") and not job.get("steps")


def judge_checks(result):
    """What is wrong with the check jobs, as lines, and whether the Mac's
    never started. RESULT is what NEEDS says of them all."""
    for n in range(TRIES):
        if n:
            time.sleep(WAIT)
        found = check_jobs()
        if MAC in found and all(job["conclusion"] for job in found.values()):
            break
    if MAC not in found:
        return [f"{CHECK}: this run has no job for {MAC}"], False
    unstarted = never_started(found[MAC])
    bad = [f"{target}: {job['conclusion'] or 'not finished'}" for target, job in found.items()
           if job["conclusion"] != "success" and not (target == MAC and unstarted)]
    if not bad and not unstarted and result != "success":
        bad = [f"{CHECK}: {result}"]
    return bad, unstarted


def run(argv):
    lenient = argv[:1] == ["--mac-may-not-start"]
    if lenient:
        argv = argv[1:]
    if len(argv) != 1:
        raise rl.Usage
    needs = json.loads(argv[0])
    bad, unstarted = [], False
    if lenient and CHECK in needs and needs[CHECK].get("result") != "skipped":
        bad, unstarted = judge_checks(needs.pop(CHECK).get("result"))
    bad += [f"{name}: {json.dumps(job.get('result')) if job.get('result') is None else job['result']}"
            for name, job in needs.items()
            if job.get("result") not in ("success", "skipped")]
    for line in bad:
        rl.error(line)
    if bad:
        return 1
    if unstarted:
        print(f"::warning::Not tested on macOS: GitHub had no runner free for {MAC}, so its job"
              " never started. Every other job succeeded or was skipped.", file=sys.stderr)
    else:
        print("Every job succeeded or was skipped.", file=sys.stderr)
    print(f"tested={'false' if unstarted else 'true'}")


if __name__ == "__main__":
    rl.main(run, "ci-result.sh [--mac-may-not-start] NEEDS_JSON", __doc__)
