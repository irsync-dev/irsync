#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Finds stray release tags: v* tags that have no GitHub Release (draft or
published). A release gets its tag only when its draft is published
(sign-release.sh), so a v* tag without a release can only have been pushed by
hand.

Prints one stray tag per line on stdout (sorted by version) and exits 1, with
an ::error:: line on stderr. Prints nothing and exits 0 if there are none.

Needs gh, logged in (GH_TOKEN), and GH_REPO.
"""
import os

import releaselib as rl

# Tags from before releases came with the tag; they never had a Release.
ACCEPTED = {"v0.1.0-alpha.1", "v0.1.0-alpha.2"}


def run(argv):
    if argv:
        raise rl.Usage
    repo = os.environ["GH_REPO"]
    code, tags = rl.run("gh", "api", "--paginate", f"repos/{repo}/git/matching-refs/tags/v",
                        "--jq", '.[].ref | ltrimstr("refs/tags/")')
    if code:
        return code
    code, releases = rl.run("gh", "api", "--paginate", f"repos/{repo}/releases",
                            "--jq", ".[].tag_name")
    if code:
        return code
    have = set(releases.split("\n"))
    stray = [t for t in sorted(tags.split("\n"), key=rl.version_key)
             if t and t not in ACCEPTED and t not in have]
    if stray:
        print("\n".join(stray))
        rl.fail(f"Tags without a GitHub Release: {' '.join(stray)}. Release tags are created "
                "only by the release gate. A stray tag cannot be deleted or reused, so the "
                "next release must use a later version.")


if __name__ == "__main__":
    rl.main(run, "stray-tags.sh", __doc__)
