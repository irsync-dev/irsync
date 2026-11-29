#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Prints "code=true" if the change from BASE to HEAD touches anything CI has
to build and test, "code=false" if it only touches Markdown files, book/ or
site/ (the site workflow checks those). The exception is what the man pages
are built from: the book chapters and packaging/man/ that tools/build-man.sh
reads and CI checks. Ready for $GITHUB_OUTPUT.

An all-zero or unknown BASE (a new branch, a shallow clone) prints
"code=true", and so does a diff git cannot make: when in doubt, test.
"""
import fnmatch
import re
import subprocess

import releaselib as rl

# The inputs of tools/build-man.sh. Keep this list and the one there together.
MAN_INPUTS = ["book/src/reference/command-line.md", "book/src/reference/management.md",
              "book/src/reference/remote-addresses.md",
              "book/src/reference/files-and-state.md", "book/src/reference/limitations.md",
              "book/src/reference/configuration.md", "book/src/fileset/reference.md",
              "packaging/man/*"]
DOCS = ["*.md", "book/*", "site/*"]


def is_code(path):
    match = lambda pats: any(fnmatch.fnmatchcase(path, p) for p in pats)
    return match(MAN_INPUTS) or not match(DOCS)


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    base, head = argv
    known = subprocess.run(["git", "cat-file", "-e", f"{base}^{{commit}}"],
                           stderr=subprocess.DEVNULL).returncode == 0
    if re.fullmatch(r"0+", base) or not known:
        print("code=true")
        return
    # --no-renames: a file moved from crates/ to docs/ is a change to both
    # paths. base...head: only what the change itself did, not newer commits
    # on main.
    diff = subprocess.run(["git", "diff", "--no-renames", "--name-only", f"{base}...{head}"],
                          stdout=subprocess.PIPE, text=True)
    if diff.returncode or any(is_code(p) for p in diff.stdout.splitlines()):
        print("code=true")
    else:
        print("code=false")


if __name__ == "__main__":
    rl.main(run, "code-changed.sh BASE HEAD", __doc__)
