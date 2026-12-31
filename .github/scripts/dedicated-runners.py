#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Says whether this run may use the dedicated runners
(docs/adr/ADR-0066-dedicated-runners.md,
docs/adr/ADR-0069-dedicated-arm64-runners.md and
docs/adr/DRAFT-1391-dedicated-arm64-windows-runners.md), as eight lines ready
for $GITHUB_OUTPUT:

    dedicated=true or dedicated=false
    large=, small=, freebsd=, arm64=, macos=, freebsd_arm64=,
    windows_arm64=
                    the runners' labels, as JSON lists for runs-on

Our Mac's label is macosx-26, not macos-26: that one is GitHub's own Mac,
and a job that asks for it could land on either.

A job takes the labels when dedicated is true, else the GitHub runner it
names itself. dedicated is true only if a core maintainer is behind all of
the run:

- the repository variable DEDICATED_RUNNERS is not "off";
- NOT_DEDICATED is empty (a prerelease run, or a call from
  prerelease-extra.yml: what we ship is built on GitHub's runners);
- the event is push, pull_request or workflow_dispatch;
- GITHUB_ACTOR and GITHUB_TRIGGERING_ACTOR are in DEDICATED_RUNNER_USERS
  (logins separated by commas or spaces, in any case);
- for a pull request, its author is in the list too, and its branch is in
  this repository (GITHUB_REPOSITORY), not in a fork.

The runners' gate kills a job when anybody behind it is not on its allow
list. This rule is stricter than the gate, so it never sends a job there
that the gate refuses, as long as DEDICATED_RUNNER_USERS names nobody the
gate does not. Anything it cannot read means GitHub's runners; it says why
on stderr and always exits 0.
"""
import argparse
import json
import os
import re
import sys

LABELS = {
    "large": ["self-hosted", "zrh", "debian-13", "amd64", "large"],
    "small": ["self-hosted", "zrh", "debian-13", "amd64", "small"],
    "freebsd": ["self-hosted", "zrh", "freebsd-14", "amd64", "large"],
    "arm64": ["self-hosted", "zrh", "debian-13", "arm64", "large"],
    "macos": ["self-hosted", "zrh", "macosx-26", "arm64", "large"],
    "freebsd_arm64": ["self-hosted", "zrh", "freebsd-14", "arm64", "large"],
    "windows_arm64": ["self-hosted", "zrh", "windows-11", "arm64", "large"],
}
EVENTS = ("push", "pull_request", "workflow_dispatch")


def why_not(env):
    """None if the run may use the dedicated runners, else the reason."""
    if env.get("DEDICATED_RUNNERS", "").strip().lower() == "off":
        return "DEDICATED_RUNNERS is off"
    if env.get("NOT_DEDICATED"):
        return "a prerelease run"
    event_name = env.get("GITHUB_EVENT_NAME", "")
    if event_name not in EVENTS:
        return f"the event {event_name!r} is not push, pull_request or workflow_dispatch"
    users = {u.lower() for u in re.split(r"[\s,]+", env.get("DEDICATED_RUNNER_USERS", "")) if u}
    for what, login in (("who started the run", env.get("GITHUB_ACTOR", "")),
                        ("who started it again", env.get("GITHUB_TRIGGERING_ACTOR", ""))):
        if login.lower() not in users:
            return f"{what} ({login}) is not a core maintainer"
    if event_name != "pull_request":
        return None
    try:
        with open(env.get("GITHUB_EVENT_PATH", ""), encoding="utf-8") as f:
            pull_request = json.load(f)["pull_request"]
        author = pull_request["user"]["login"]
        head = pull_request["head"]["repo"]["full_name"]
    except (OSError, ValueError, KeyError, TypeError) as e:
        return f"the event is unreadable ({type(e).__name__})"
    if not isinstance(author, str) or author.lower() not in users:
        return f"the author of the pull request ({author}) is not a core maintainer"
    if not isinstance(head, str) or head.lower() != env.get("GITHUB_REPOSITORY", "").lower():
        return f"the pull request comes from another repository ({head})"
    return None


def main():
    argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
    reason = why_not(os.environ)
    if reason is not None:
        print(f"dedicated runners: no ({reason})", file=sys.stderr)
    print(f"dedicated={'true' if reason is None else 'false'}")
    for name, labels in LABELS.items():
        print(f"{name}={json.dumps(labels, separators=(',', ':'))}")


if __name__ == "__main__":
    main()
