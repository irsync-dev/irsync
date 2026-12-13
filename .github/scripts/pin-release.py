#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The release gate's pin step. It makes the branch pinned/TAG point at
GITHUB_SHA, the commit the gate's tests ran on; release.yml then runs on that
branch, so it builds exactly that commit. BRANCH is the branch the gate runs
on (main or release-X.Y).

Before pinning:
- Stop if the tag exists now: an earlier attempt published the release while
  the tests ran.
- Delete a pinned/TAG left over from an earlier attempt. The tag does not
  exist, so that attempt released nothing; the gate's step before this one
  made sure no run of it is still going.

Needs gh, logged in (GH_TOKEN), GH_REPO and GITHUB_SHA.
"""
import os
import subprocess

import releaselib as rl


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    tag, branch = argv
    repo, sha = os.environ["GH_REPO"], os.environ["GITHUB_SHA"]
    pin = f"pinned/{tag}"

    # A failed gh call stops the program; it must not read as "not there".
    tags = rl.gh_lines(f"repos/{repo}/git/matching-refs/tags/{tag}",
                       '.[].ref | ltrimstr("refs/tags/")')
    if tag in tags:
        rl.fail(f"The tag {tag} exists now: an earlier attempt published the release while the "
                "tests ran. Finish it with release-distribute.yml (see the releasing guide), and do "
                "not start the gate again.")
    heads = rl.gh_lines(f"repos/{repo}/git/matching-refs/heads/{pin}",
                        '.[].ref | ltrimstr("refs/heads/")')
    if pin in heads:
        print(f"Deleting {pin} left over from an earlier attempt.", flush=True)
        rl.must("gh", "api", "-X", "DELETE", f"repos/{repo}/git/refs/heads/{pin}")

    r = subprocess.run(["gh", "api", f"repos/{repo}/git/refs", "-f", f"ref=refs/heads/{pin}",
                        "-f", f"sha={sha}"], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                       text=True)
    if r.returncode == 0:
        return 0
    out = r.stderr.rstrip("\n")

    # GitHub refuses the gate's token ("Resource not accessible by
    # integration") when the branch has changed a workflow file since the
    # tested commit: the token may not touch workflows. Nothing has been built
    # or released, so starting the gate again on the new head is safe.
    version = tag[1:]
    if "Resource not accessible by integration" in out:
        c = subprocess.run(["gh", "api", f"repos/{repo}/compare/{sha}...{branch}",
                            "--jq", ".files[].filename"], capture_output=True, text=True)
        if c.returncode == 0:
            workflows = " ".join(p for p in c.stdout.splitlines()
                                 if p.startswith(".github/workflows/"))
            if workflows:
                rl.fail(f"GitHub refused to create {pin}: {branch} has changed workflow files "
                        f"since this gate started on {sha} ({workflows}), and the gate's token "
                        "may not do that then. Nothing was built or released. Start the gate "
                        f"again on the new {branch}: gh workflow run release-gate.yml --ref "
                        f"{branch} -f version={version}. Do not merge workflow changes into "
                        f"{branch} until the gate has started release.yml.")
    rl.fail(f"Could not create {pin} at {sha}: {out}. Nothing was built or released; start the "
            f"gate again with gh workflow run release-gate.yml --ref {branch} -f "
            f"version={version}.")


if __name__ == "__main__":
    rl.main(run, "pin-release.sh TAG BRANCH", __doc__)
