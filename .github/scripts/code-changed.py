#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Says what the change from BASE to HEAD needs, as two lines ready for
$GITHUB_OUTPUT.

"code=true" if it touches anything CI has to build and test, "code=false" if
it only touches Markdown files, book/ or site/. The exception is what the man
pages are built from: the book chapters and packaging/man/ that
tools/build-man.sh reads and CI checks.

"site=true" if it touches what the site is built and checked from (SITE),
"site=false" if not. CI then runs the site's build and check (#612).

An all-zero or unknown BASE (a new branch, a shallow clone) prints "true" for
both, and so does a diff git cannot make: when in doubt, test.
"""
import fnmatch
import re
import subprocess

import releaselib as rl

# The inputs of tools/build-man.py (PAGES there). Keep the two lists together.
MAN_INPUTS = ["book/src/reference/command-line.md", "book/src/reference/management.md",
              "book/src/reference/remote-addresses.md",
              "book/src/reference/files-and-state.md", "book/src/reference/limitations.md",
              "book/src/reference/configuration.md", "book/src/fileset/reference.md",
              "packaging/man/*"]
DOCS = ["*.md", "book/*", "site/*"]
# What the site is built and checked from: the push paths of site.yml, which
# test_workflow_policy.py holds this list to. fnmatch's * matches a / too.
SITE = ["book/*", "site/*", "README.md", "Cargo.toml", "crates/*", "docs/*",
        ".githooks/*", "tools/*", ".github/workflows/site.yml"]


def matches(path, pats):
    return any(fnmatch.fnmatchcase(path, p) for p in pats)


def is_code(path):
    return matches(path, MAN_INPUTS) or not matches(path, DOCS)


def run(argv):
    if len(argv) != 2:
        raise rl.Usage
    base, head = argv
    known = subprocess.run(["git", "cat-file", "-e", f"{base}^{{commit}}"],
                           stderr=subprocess.DEVNULL).returncode == 0
    if re.fullmatch(r"0+", base) or not known:
        print("code=true\nsite=true")
        return
    # --no-renames: a file moved from crates/ to docs/ is a change to both
    # paths. base...head: only what the change itself did, not newer commits
    # on main.
    diff = subprocess.run(["git", "diff", "--no-renames", "--name-only", f"{base}...{head}"],
                          stdout=subprocess.PIPE, text=True)
    if diff.returncode:
        print("code=true\nsite=true")
        return
    paths = diff.stdout.splitlines()
    print(f"code={str(any(is_code(p) for p in paths)).lower()}")
    print(f"site={str(any(matches(p, SITE) for p in paths)).lower()}")


if __name__ == "__main__":
    rl.main(run, "code-changed.sh BASE HEAD", __doc__)
