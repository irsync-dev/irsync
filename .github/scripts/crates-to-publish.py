#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Finds the workspace crates of release TAG that crates.io does not have
yet, for publish-crates.yml. Prints two lines, ready for $GITHUB_OUTPUT:

    publish=CRATE CRATE ...    the crates to publish (empty: nothing to do)
    exclude=CRATE CRATE ...    the crates crates.io already has at TAG's version

A run that stopped halfway published some crates and not others; the next
run leaves out those already there, because crates.io refuses a version
twice.

Every workspace crate that may be published must have TAG's version, or it
stops with an error. Reads the crates with `cargo metadata` in the current
directory, and the crates.io index from CRATES_IO_INDEX (default
https://index.crates.io; a directory laid out like the index works too, for
the tests).
"""
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request

import releaselib as rl

INDEX = "https://index.crates.io"
USER_AGENT = "irsync-release (https://github.com/irsync-dev/irsync)"


def workspace_crates():
    """(name, version) of every workspace crate that may be published."""
    r = subprocess.run(rl.program("cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"),
                       stdout=subprocess.PIPE, text=True)
    if r.returncode:
        rl.fail("cargo metadata failed.")
    meta = json.loads(r.stdout)
    members = set(meta["workspace_members"])
    return sorted((p["name"], p["version"]) for p in meta["packages"]
                  if p["id"] in members and p.get("publish") != [])


def index_path(name):
    """Where the index keeps a crate: 1/a, 2/ab, 3/a/abc, ab/cd/abcd..."""
    n = name.lower()
    if len(n) <= 2:
        return f"{len(n)}/{n}"
    if len(n) == 3:
        return f"3/{n[0]}/{n}"
    return f"{n[:2]}/{n[2:4]}/{n}"


def index_entry(index, name):
    """The crate's index file as text, or None when the index has no such
    crate. Any other failure stops the program: it must not read as "not
    published", or the run would try to publish it again."""
    path = index_path(name)
    if not index.startswith(("https://", "http://")):
        try:
            with open(os.path.join(index, path)) as f:
                return f.read()
        except FileNotFoundError:
            return None
    req = urllib.request.Request(f"{index}/{path}", headers={"User-Agent": USER_AGENT})
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return resp.read().decode()
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return None
        rl.fail(f"Could not read {name} from the crates.io index: HTTP {e.code}.")
    except (urllib.error.URLError, TimeoutError) as e:
        rl.fail(f"Could not read {name} from the crates.io index: {e}.")


def published(index, name, version):
    text = index_entry(index, name)
    if text is None:
        return False
    return any(json.loads(line)["vers"] == version for line in text.splitlines() if line.strip())


def run(argv):
    if len(argv) != 1:
        raise rl.Usage
    tag = argv[0]
    rl.check_release_tag(tag)
    version = tag[1:]
    crates = workspace_crates()
    if not crates:
        rl.fail("cargo metadata lists no workspace crate to publish.")
    wrong = [f"{n} {v}" for n, v in crates if v != version]
    if wrong:
        rl.fail(f"These crates do not have the version {version} of {tag}: {', '.join(wrong)}.")
    index = os.environ.get("CRATES_IO_INDEX") or INDEX
    todo, done = [], []
    for name, _ in crates:
        (done if published(index, name, version) else todo).append(name)
    for name in done:
        print(f"crates.io already has {name} {version}.", file=sys.stderr)
    if not todo:
        print(f"crates.io has every crate of {tag}; nothing to publish.", file=sys.stderr)
    print(f"publish={' '.join(todo)}")
    print(f"exclude={' '.join(done)}")


if __name__ == "__main__":
    rl.main(run, "crates-to-publish.sh TAG", __doc__)
