#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The steps of release-extra.yml that talk to GitHub, which adds the Tier 3
tarballs of a prerelease-extra run to a draft release
(docs/adr/ADR-0045-release-from-a-prerelease-run.md).

  check VERSION BRANCH SHA RUN
      Prints "tag=", "run=", "targets=" (the Tier 3 targets whose tarballs
      the run has and the draft does not, space-separated) and "skipped="
      (those the run has no tarball for), ready for $GITHUB_OUTPUT. BRANCH
      and SHA are the branch and commit release-extra.yml runs on. RUN is
      the id of a prerelease-extra.yml run; empty means the newest green
      one of BRANCH at SHA. It stops at the first failed check:
      - VERSION is a release version, and BRANCH is its release-X.Y.
      - The release vVERSION exists and is a draft: a published release is
        immutable and takes no new files.
      - The draft is at SHA: the workflow runs on the commit the release is
        made from, so the attestations it makes name that commit, as
        sign-release.sh wants.
      - RUN is a green run of .github/workflows/prerelease-extra.yml, on
        BRANCH, at SHA.
      A tarball that expired counts as missing.

  notes VERSION
      Writes the section "## Best-effort builds" into the draft's notes, for
      the Tier 3 tarballs on the draft, in place of the one written before.

Needs gh, logged in (GH_TOKEN, may read the repo's actions and write its
releases), and GH_REPO.
"""
import json
import os
import re
import sys
import tempfile

import releaselib as rl

WORKFLOW = ".github/workflows/prerelease-extra.yml"
HEADING = "## Best-effort builds"


def api(endpoint):
    out = rl.gh("api", endpoint)
    if out is None:
        rl.fail(f"Could not read {endpoint} from GitHub.")
    return json.loads(out)


def tarball(target):
    return f"irsync-{target}.tar.xz"


def draft(tag):
    """The draft's commit and the names of its files; stops unless it is a draft."""
    out = rl.gh("release", "view", tag, "--json", "isDraft,targetCommitish,assets",
                "--jq", '"\\(.isDraft) \\(.targetCommitish)", .assets[].name')
    if out is None:
        rl.fail(f"There is no release {tag}. Start the release gate first; release-extra.yml "
                "adds files to its draft.")
    first, *assets = out.split("\n")
    is_draft, commit = first.split(" ", 1)
    if is_draft != "true":
        rl.fail(f"{tag} is published. A published release is immutable and takes no new "
                "files; Tier 3 tarballs go onto the next release's draft.")
    return commit, [a for a in assets if a]


def check(version, branch, sha, run_id):
    want = rl.release_branch(version)
    tag = f"v{version}"
    if branch != want:
        rl.fail(f"Start release-extra.yml on {want}, not on {branch}: "
                f"gh workflow run release-extra.yml --ref {want} -f version={version}")
    commit, assets = draft(tag)
    if commit != sha:
        rl.fail(f"The draft {tag} is at {commit}, but {branch} is at {sha}: the branch moved on "
                "since the gate made the draft. Make the draft again from a prerelease run of the "
                "new tip, or add no Tier 3 files to this release.")
    repo = os.environ["GH_REPO"]
    start = f"gh workflow run prerelease-extra.yml --ref {branch}"

    if not run_id:
        runs = api(f"repos/{repo}/actions/workflows/prerelease-extra.yml/runs"
                   f"?branch={branch}&status=success&head_sha={sha}&per_page=1")["workflow_runs"]
        if not runs:
            rl.fail(f"No green prerelease-extra run of {branch} at {sha}. Start one ({start}), "
                    "then release-extra.yml again.")
        run_id = str(runs[0]["id"])
    elif not re.fullmatch(r"[0-9]+", run_id):
        rl.fail(f"'{run_id}' is not a run id. Give the number of a prerelease-extra.yml run.")

    r = api(f"repos/{repo}/actions/runs/{run_id}")
    if r.get("path") != WORKFLOW:
        rl.fail(f"Run {run_id} is a run of {r.get('path')}, not of {WORKFLOW}.")
    if r.get("conclusion") != "success":
        rl.fail(f"Run {run_id} did not finish green (status {r.get('status')}, conclusion "
                f"{r.get('conclusion')}).")
    if r.get("head_branch") != branch:
        rl.fail(f"Run {run_id} ran on {r.get('head_branch')}, not on {branch}.")
    if r.get("head_sha") != sha:
        rl.fail(f"Run {run_id} built {r.get('head_sha')}, but the draft {tag} is at {sha}. "
                f"Start a prerelease-extra run of it: {start}.")

    have = {a["name"] for a in
            api(f"repos/{repo}/actions/runs/{run_id}/artifacts?per_page=100")["artifacts"]
            if not a["expired"]}
    built = [t for t in rl.EXTRA_TARGETS if f"irsync-{t}" in have]
    add = [t for t in built if tarball(t) not in assets]
    skipped = [t for t in rl.EXTRA_TARGETS if t not in built]
    print(f"tag={tag}\nrun={run_id}\ntargets={' '.join(add)}\nskipped={' '.join(skipped)}")


def section(assets):
    """The notes section for the Tier 3 tarballs among ASSETS, or ""."""
    lines = [f"- `{tarball(t)}`: {name}" for t, name in rl.EXTRA_TARGETS.items()
             if tarball(t) in assets]
    if not lines:
        return ""
    return (f"{HEADING}\n\n"
            "Builds for systems irsync supports on a best-effort basis (Tier 3). They come from "
            "the same commit and the same release build as the other files, but are not tested, "
            "the installers, Homebrew and winget do not install them, and they never hold up a "
            "release. Download the tarball for your system, check it against its `.sha256` and "
            "`.minisig` like the other files, and unpack it.\n\n"
            + "\n".join(lines) + "\n")


def notes(version):
    tag = f"v{version}"
    rl.check_release_tag(tag)
    _, assets = draft(tag)
    body = rl.gh("release", "view", tag, "--json", "body", "--jq", ".body")
    if body is None:
        rl.fail(f"Could not read the notes of {tag}.")
    # Everything from our heading up to the next heading of its level goes.
    keep = re.sub(rf"(?ms)^{re.escape(HEADING)}\n.*?(?=^## |\Z)", "", body).rstrip("\n")
    new = section(assets)
    text = keep + ("\n\n" + new if new else "\n")
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as f:
        f.write(text)
    try:
        rl.must("gh", "release", "edit", tag, "--notes-file", f.name)
    finally:
        os.remove(f.name)


def run(argv):
    if argv[:1] == ["check"] and len(argv) == 5:
        return check(*argv[1:])
    if argv[:1] == ["notes"] and len(argv) == 2:
        return notes(argv[1])
    raise rl.Usage


if __name__ == "__main__":
    rl.main(run, "release-extra.sh check VERSION BRANCH SHA RUN | notes VERSION", __doc__)
