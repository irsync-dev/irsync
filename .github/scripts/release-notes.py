#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Adds GitHub's generated list of changes to the notes of the release TAG,
under the heading "## What's changed". GitHub's list comes with a heading of
its own, "## What's Changed", which is dropped, so the heading shows once. If
the heading is already there, in either spelling, it does nothing, so it is
safe to run again.

For a stable tag the list starts at the newest earlier stable tag, so it
covers the betas and alphas in between too. Without that, GitHub would start
at the newest earlier tag of any kind. Pre-releases keep GitHub's default.

Needs gh, logged in (GH_TOKEN), and GH_REPO set to owner/name.
"""
import os
import sys
import tempfile

import releaselib as rl

HEADING = "## What's changed"


def is_heading(line):
    """Ours, or GitHub's "## What's Changed"."""
    return line.strip().lower() == HEADING.lower()


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    tag = argv[0]
    repo = os.environ.get("GH_REPO")
    if not repo:
        print("release-notes.sh: GH_REPO must be set", file=sys.stderr)
        return 1
    code, body = rl.run("gh", "release", "view", tag, "--json", "body", "--jq", ".body")
    if code:
        return code
    if any(is_heading(line) for line in body.split("\n")):
        print(f"The release notes already have '{HEADING}'. Nothing to do.")
        return 0

    args = ["-f", f"tag_name={tag}"]
    if rl.STABLE_RE.fullmatch(tag):
        code, tags = rl.run("gh", "api", "--paginate", f"repos/{repo}/git/matching-refs/tags/v",
                            "--jq", '.[].ref | ltrimstr("refs/tags/")')
        if code:
            return code
        # The stable tags and this one by version; take the one just before.
        stable = {t for t in tags.split("\n") if rl.STABLE_RE.fullmatch(t)} | {tag}
        ordered = sorted(stable, key=rl.version_key)
        previous = ordered[ordered.index(tag) - 1] if ordered.index(tag) else ""
        if previous:
            print(f"Listing the changes since {previous}.", flush=True)
            args += ["-f", f"previous_tag_name={previous}"]
        else:
            print(f"No earlier stable tag. Listing all changes up to {tag}.", flush=True)

    code, generated = rl.run("gh", "api", f"repos/{repo}/releases/generate-notes", *args,
                             "--jq", ".body")
    if code:
        return code
    generated = "\n".join(line for line in generated.split("\n") if not is_heading(line)).strip()
    if not generated:
        rl.fail(f"GitHub returned an empty change list for {tag}.")
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as f:
        f.write(body + ("\n\n" if body else "") + f"{HEADING}\n\n{generated}\n")
    try:
        return rl.run("gh", "release", "edit", tag, "--notes-file", f.name, capture=False)[0]
    finally:
        os.unlink(f.name)


if __name__ == "__main__":
    rl.main(run, "release-notes.sh TAG", __doc__)
