#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prints the release notes of VERSION (written without the "v": 1.3.0,
1.3.0-beta.1) from CHANGELOG.md in the current directory: the text under the
heading "## vVERSION", up to the next "## " heading. With --current the
version is the one in Cargo.toml ([workspace.package]), also read from the
current directory.

Fails when the file or the heading is missing, when the heading is there
twice, or when nothing is written under it. dist puts this section at the top
of the GitHub Release (it reads CHANGELOG.md at the root of the repo), so a
release must not be cut without it. The release gate runs this check
(release-start-check.sh), and a test does for the workspace's version
(crates/irsync/tests/release_version.rs). A pull request that only touches
Markdown skips that test, so ci.yml runs this program with --current on every
pull request. --current passes, printing nothing, while Cargo.toml holds the
dev version main has between releases (ADR-0047).
"""
import os
import sys

import releaselib as rl

FILE = "CHANGELOG.md"


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    version = argv[0]
    if version == "--current":
        version = rl.read_toml("Cargo.toml", "workspace", "package", "version")
        # Between releases main holds a dev version (ADR-0047), which is
        # never released and has no notes. A version named on the command
        # line, as the release gate does, always needs them.
        if rl.DEV_RE.fullmatch(version):
            print(f"{version} is a dev version, not a release: it needs no release notes.",
                  file=sys.stderr)
            return 0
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
    rl.main(run, "changelog-section.sh VERSION | --current", __doc__)
