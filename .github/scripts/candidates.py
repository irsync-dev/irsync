#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The release candidates (ADR-0075): the branches candidate-X.Y-YYYYMMDD,
each one commit on top of main, which candidate.yml makes every night.

    (nothing)           lists them, the newest first: branch, version, commit,
                        age and result
    built VERSION SHA   prints the newest candidate that is ready, when it is
                        this VERSION (without the "v") made from the commit SHA
                        of main. Prints nothing otherwise
    old                 prints the candidates older than 14 days, one per line
    judge [RUN]         looks at RUN, a prerelease.yml run of a candidate that
                        has ended, and writes the result on the candidate's
                        commit, as the status "candidate". Without RUN, does
                        so for every candidate that has no result yet, or
                        whose failed run was started again since

The results:

    ready        every job passed
    incomplete   GitHub never found a runner for a job, such as a Mac, and
                 nothing else is wrong. judge starts those jobs again, up to 3
                 times, before it says so
    failed       anything else
    running      no result yet

Needs gh, logged in (GH_TOKEN). GH_REPO names the repository; without it, gh
takes the one of the checkout. For judge the token must be able to start jobs
again (actions: write) and to write a status (statuses: write).
"""
import datetime
import json
import os
import re

import releaselib as rl

WORKFLOW = ".github/workflows/prerelease.yml"
CONTEXT = "candidate"
BRANCH_RE = re.compile(r"candidate-[0-9]+\.[0-9]+-([0-9]{8})(?:-([0-9]+))?")
KEEP_DAYS = 14
RETRIES = 3
# A commit status knows four states. These are what ours are called.
RESULTS = {"success": "ready", "error": "incomplete", "failure": "failed", "pending": "running"}
# ci.yml's job that fails because another one did.
SUMMARY_JOB = "CI result"


def repo():
    if "GH_REPO" not in os.environ:
        name = rl.gh("repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner")
        if not name:
            rl.fail("Could not tell which repository this is. Set GH_REPO.")
        os.environ["GH_REPO"] = name
    return os.environ["GH_REPO"]


def api(endpoint):
    out = rl.gh("api", f"repos/{repo()}/{endpoint}")
    if out is None:
        rl.fail(f"Could not read {endpoint} from GitHub.")
    return json.loads(out)


def day(branch):
    return datetime.datetime.strptime(BRANCH_RE.fullmatch(branch)[1], "%Y%m%d").date()


def order(branch):
    m = BRANCH_RE.fullmatch(branch)
    return m[1], int(m[2] or 1)


def branches():
    """(name, commit) of every candidate branch, the newest first."""
    lines = rl.gh_lines(f"repos/{repo()}/git/matching-refs/heads/candidate-",
                        '.[] | (.ref | ltrimstr("refs/heads/")) + " " + .object.sha', paginate=True)
    found = [tuple(line.split(" ")) for line in lines]
    return sorted((b for b in found if BRANCH_RE.fullmatch(b[0])),
                  key=lambda b: order(b[0]), reverse=True)


def status(sha):
    """The status "candidate" of a commit, {} when it has none."""
    for s in api(f"commits/{sha}/status?per_page=100")["statuses"]:
        if s["context"] == CONTEXT:
            return s
    return {}


def result(sha):
    """(result, what it says, link to the run) of a candidate's commit."""
    s = status(sha)
    return RESULTS[s.get("state", "pending")], s.get("description") or "", s.get("target_url") or ""


def made_of(sha):
    """(version, main's commit) a candidate was made from."""
    commit = api(f"commits/{sha}")
    m = re.match(r"Release v(\S+)", commit["commit"]["message"])
    return m[1] if m else "?", commit["parents"][0]["sha"]


def age(branch):
    return (datetime.datetime.now(datetime.UTC).date() - day(branch)).days


def show():
    rows = []
    for branch, sha in branches():
        got, says, link = result(sha)
        days = age(branch)
        rows.append((branch, made_of(sha)[0], sha[:10],
                     "today" if days < 1 else f"{days} day{'s' * (days > 1)}",
                     " ".join(filter(None, [got + ":" * bool(says), says, link]))))
    if not rows:
        print("There are no release candidates.")
        return
    rows.insert(0, ("BRANCH", "VERSION", "COMMIT", "AGE", "RESULT"))
    widths = [max(len(r[i]) for r in rows) for i in range(4)]
    for r in rows:
        print("  ".join([*(c.ljust(w) for c, w in zip(r, widths)), r[4]]))


def built(version, main):
    for branch, sha in branches():
        if result(sha)[0] == "ready":
            if made_of(sha) == (version, main):
                print(branch)
            return


def started(job):
    """A job GitHub never found a runner for has neither."""
    return bool(job.get("runner_name") or job.get("steps"))


def names(jobs):
    return ", ".join(sorted({j["name"].split(" / ")[-1] for j in jobs}))


def post(endpoint, *fields):
    if rl.gh("api", "-X", "POST", f"repos/{repo()}/{endpoint}", *fields) is None:
        rl.fail(f"GitHub refused {endpoint}.")


def judge(run_id):
    if not re.fullmatch(r"[0-9]+", run_id):
        rl.fail(f"'{run_id}' is not a run id.")
    run = api(f"actions/runs/{run_id}")
    if run["path"] != WORKFLOW:
        rl.fail(f"Run {run_id} is a run of {run['path']}, not of {WORKFLOW}.")
    if not BRANCH_RE.fullmatch(run["head_branch"] or ""):
        rl.fail(f"Run {run_id} ran on {run['head_branch']}, which is no candidate.")
    if run["status"] != "completed":
        print(f"Run {run_id} is going again. Its end is looked at when it comes.")
        return
    state, says = "success", "every job passed"
    if run["conclusion"] != "success":
        jobs = api(f"actions/runs/{run_id}/jobs?per_page=100")["jobs"]
        bad = [j for j in jobs if j["conclusion"] not in ("success", "skipped", "neutral")]
        waited = [j for j in bad if not started(j)]
        broken = [j for j in bad if started(j) and j["name"].split(" / ")[-1] != SUMMARY_JOB]
        if waited and not broken:
            state, says = "error", f"no runner for {names(waited)}"
            tries = run["run_attempt"]
            if tries <= RETRIES:
                post(f"actions/runs/{run_id}/rerun-failed-jobs")
                state, says = "pending", f"{says}, trying again ({tries} of {RETRIES})"
        else:
            state, says = "failure", names(broken or bad) or f"the run ended as {run['conclusion']}"
    # GitHub takes 140 characters.
    says = says if len(says) <= 140 else says[:137] + "..."
    post(f"statuses/{run['head_sha']}", "-f", f"state={state}", "-f", f"context={CONTEXT}",
         "-f", f"description={says}", "-f", f"target_url={run['html_url']}")
    print(f"{run['head_branch']}: {RESULTS[state]}: {says}")


def judge_all():
    for branch, sha in branches():
        have = status(sha)
        if have.get("state") == "success":
            continue
        # The newest first.
        runs = api(f"actions/workflows/{os.path.basename(WORKFLOW)}/runs"
                   f"?branch={branch}&head_sha={sha}&per_page=1")["workflow_runs"]
        if not runs:
            print(f"{branch}: no prerelease run yet")
        elif runs[0]["status"] != "completed":
            print(f"{branch}: run {runs[0]['id']} is still going")
        # Both times are in UTC and written the same way. run_started_at is
        # the last attempt's, so a run that someone started again is due.
        elif have.get("state", "pending") == "pending" or runs[0]["run_started_at"] > have["updated_at"]:
            judge(str(runs[0]["id"]))


def main(argv):
    match argv:
        case []:
            show()
        case ["built", version, sha]:
            built(version, sha)
        case ["old"]:
            for branch, _ in branches():
                if age(branch) > KEEP_DAYS:
                    print(branch)
        case ["judge"]:
            judge_all()
        case ["judge", run_id]:
            judge(run_id)
        case _:
            raise rl.Usage


if __name__ == "__main__":
    rl.main(main, "candidates.sh [built VERSION SHA | old | judge [RUN]]", __doc__)
