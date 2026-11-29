#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""The one check the main branch ruleset requires. NEEDS is the JSON of the
jobs it needs (in a workflow: '${{ toJSON(needs) }}'). Passes when every one
succeeded or was skipped (a docs-only pull request skips the builds), fails
when any failed or was cancelled, and names those jobs.
"""
import json
import sys

import releaselib as rl


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    bad = [f"{name}: {json.dumps(job.get('result')) if job.get('result') is None else job['result']}"
           for name, job in json.loads(argv[0]).items()
           if job.get("result") not in ("success", "skipped")]
    for line in bad:
        rl.error(line)
    if bad:
        return 1
    print("Every job succeeded or was skipped.", file=sys.stderr)


if __name__ == "__main__":
    rl.main(run, "ci-result.sh NEEDS_JSON", __doc__)
