#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Fails when a release of the line X.Y (for example 1.3) is under way, so
release-X.Y must not move now: a draft release vX.Y.* is waiting, a branch
pinned/vX.Y.* exists, or a release gate run is queued or going.

release-prepare.yml runs it in the check job, and again in the push job right
before it pushes, because the approval in between can take hours. GitHub
shows draft releases only to a token with write access, and lists runs only
with actions: read; the push job's token has both.

Prints nothing on success. Needs gh, logged in (GH_TOKEN), and GH_REPO.
"""
import os
import re

import releaselib as rl


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    line = argv[0]
    branch = f"release-{line}"
    if not re.fullmatch(r"[0-9]+\.[0-9]+", line):
        rl.fail(f"'{line}' is not a release line such as 1.3.")
    repo = os.environ["GH_REPO"]
    prefix = f"v{line}."

    drafts = rl.gh_lines(f"repos/{repo}/releases", ".[] | select(.draft) | .tag_name",
                         paginate=True)
    draft = next((d for d in drafts if d.startswith(prefix)), None)
    if draft:
        rl.fail(f"The draft release {draft} is waiting. Publish it (.github/scripts/"
                f"sign-release.sh --publish {draft[1:]}) or delete it (gh release delete "
                f"{draft}) before {branch} moves.")

    pins = rl.gh_lines(f"repos/{repo}/git/matching-refs/heads/pinned/v{line}.",
                       '.[].ref | ltrimstr("refs/heads/")', paginate=True)
    pin = next((p for p in pins if p.startswith(f"pinned/{prefix}")), None)
    if pin:
        rl.fail(f"The branch {pin} exists: a release of the line is under way. Let it finish "
                f"(or remove the branch if its run is over) before {branch} moves.")

    statuses = rl.gh("run", "list", "--workflow", "release-gate.yml", "--limit", "100",
                     "--json", "status", "--jq", ".[].status")
    if statuses is None:
        rl.fail("Could not list the release-gate.yml runs from GitHub.")
    if {"queued", "in_progress", "waiting", "pending", "requested"} & set(statuses.split("\n")):
        rl.fail("A release gate run is going. Wait for it to finish, then start this "
                "workflow again.")


if __name__ == "__main__":
    rl.main(run, "prepare-busy.sh LINE", __doc__)
