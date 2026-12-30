#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Keeps the version that the documentation tells people to install right:
`cargo install irsync@VERSION` and `ghcr.io/irsync-dev/irsync:VERSION` in
README.md, the README.md of each crate (crates.io shows those) and the book,
except its chapters for contributors, where versions are examples.
A release takes these files along, and once it is published they can't be
changed any more.

    set VERSION         writes VERSION into every such place, and prints the
                        files it changed, one per line
    check VERSION       fails when a place names another version, or when the
                        text says that VERSION, or an older stable release, is
                        still to come ("Until v0.1.0 is out")
    check --current     the same for the version in Cargo.toml. For the dev
                        version main holds between releases (ADR-0047) that
                        is the release before it

VERSION is written without the "v". Run it at the root of the repo.
bump-version.sh runs `set`; ci.yml runs `check --current` on every pull
request, and the release gate `check VERSION` (release-start-check.sh).

The check also fails when it finds no place at all: then the documentation
names the version in a way this program does not know, and nothing keeps it
right.
"""
import glob
import re
import sys

import releaselib as rl

FILES = ["README.md", "crates/*/README.md", "book/src/**/*.md"]
NOT = "book/src/contributing/"
VERSION = r"[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta)\.[0-9]+)?"
NAMED = re.compile(r"((?<![\w./-])(?:irsync(?:-[a-z]+)*|fileset|filegen|pbwalk|pbcap)@"
                   r"|ghcr\.io/irsync-dev/irsync:)"
                   rf"({VERSION})(?![\w-]|\.\w)")
# A stable release spoken of as still to come. The words may be on two lines.
TO_COME = re.compile(r"\b(?:until|once|will\s+be)\s+(?:the\s+first\s+stable\s+release,\s+)?"
                     r"(?:irsync\s+)?v?([0-9]+\.[0-9]+\.[0-9]+)(?![\w-]|\.\w)", re.I)


def order(version):
    """A key that sorts versions as releases follow each other: alpha, beta,
    then stable."""
    core, _, pre = version.partition("-")
    channel, _, n = pre.partition(".")
    return ([int(p) for p in core.split(".")],
            {"alpha": 0, "beta": 1, "": 2}[channel], int(n or 0))


def released(version):
    """The version people can install while Cargo.toml holds `version`: the
    release before a dev version (releaselib.dev_version, the other way
    round), else the version itself."""
    if not rl.DEV_RE.fullmatch(version):
        return version
    if version.endswith(".dev"):
        return version.removesuffix(".dev")
    x, y, z = version.removesuffix("-dev").split(".")
    if z == "0":
        rl.fail(f"{version} follows no release.")
    return f"{x}.{y}.{int(z) - 1}"


def texts():
    """(path, text) of every file, with its line endings as they are."""
    found = {p.replace("\\", "/") for pattern in FILES for p in glob.glob(pattern, recursive=True)}
    for path in sorted(p for p in found if not p.startswith(NOT)):
        with open(path, encoding="utf-8", newline="") as f:
            yield path, f.read()


def set_version(version):
    for path, text in texts():
        new = NAMED.sub(lambda m: m.group(1) + version, text)
        if new != text:
            with open(path, "w", encoding="utf-8", newline="") as f:
                f.write(new)
            print(path)
    return 0


def check(version):
    found, wrong = 0, []
    for path, text in texts():
        def at(m):
            return f"{path}:{text.count(chr(10), 0, m.start()) + 1}"
        for m in NAMED.finditer(text):
            found += 1
            if m.group(2) != version:
                wrong.append(f"{at(m)}: {m.group(0)} should name {version}")
        for m in TO_COME.finditer(text):
            if order(m.group(1)) <= order(version):
                wrong.append(f"{at(m)}: \"{' '.join(m.group(0).split())}\" is wrong once "
                             f"{version} is out")
    for line in wrong:
        rl.error(line)
    if wrong:
        print(f"Set the versions with: .github/scripts/install-versions.sh set {version}. "
              "Rewrite by hand what speaks of a release still to come.", file=sys.stderr)
        return 1
    if not found:
        rl.fail("No place in the documentation names a version to install. If they are written "
                "another way now, teach .github/scripts/install-versions.py that way.")
    return 0


def run(argv):
    if len(argv) != 2 or argv[0] not in ("set", "check"):
        raise rl.Usage
    command, version = argv
    if command == "check" and version == "--current":
        version = released(rl.read_toml("Cargo.toml", "workspace", "package", "version"))
    rl.check_release_tag(f"v{version}")
    return set_version(version) if command == "set" else check(version)


if __name__ == "__main__":
    rl.main(run, "install-versions.sh set VERSION | check VERSION | check --current", __doc__)
