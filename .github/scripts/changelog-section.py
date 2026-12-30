#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prints the release notes of VERSION (written without the "v": 1.3.0,
1.3.0-beta.1) from CHANGELOG.md in the current directory: the text under the
heading "## vVERSION", up to the next "## " heading.

Fails when the file or the heading is missing, when the heading is there
twice, or when nothing is written under it. dist puts this section at the top
of the GitHub Release (it reads CHANGELOG.md at the root of the repo), so a
release must not be cut without it. Only the release gate checks that, on
main's CHANGELOG.md: the notes are no part of the build, and can be written
after it (ADR-0075).
"""
import os

import releaselib as rl

FILE = "CHANGELOG.md"


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    version = argv[0]
    heading = f"## v{version}"
    if not os.path.isfile(FILE):
        rl.fail(f"There is no {FILE}. The release notes of {version} go there, "
                f"under the heading '{heading}'.")
    with open(FILE, encoding="utf-8") as f:
        lines = f.read().split("\n")
    count = lines.count(heading)
    if count == 0:
        rl.fail(f"{FILE} has no section '{heading}'. Write the release notes of {version} "
                "there (see AGENTS.md, Release notes).")
    if count > 1:
        rl.fail(f"{FILE} has the heading '{heading}' {count} times. Keep one.")
    section = []
    for line in lines[lines.index(heading) + 1:]:
        if line.startswith("## "):
            break
        section.append(line)
    text = "\n".join(section).rstrip("\n")
    if not text.strip():
        rl.fail(f"The section '{heading}' of {FILE} is empty. Write the release notes of "
                f"{version} there (see AGENTS.md, Release notes).")
    print(text)


if __name__ == "__main__":
    rl.main(run, "changelog-section.sh VERSION", __doc__)
