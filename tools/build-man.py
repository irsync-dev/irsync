#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Builds the man pages irsync(1), fileset(1) and irsync.toml(5) from the
book's Markdown with pandoc.

Writes OUTDIR/man1/irsync.1, OUTDIR/man1/fileset.1 and
OUTDIR/man5/irsync.toml.5, and fails on any pandoc warning. Each page is a
header from packaging/man (NAME, SEE ALSO and what else the book does not
say) around one or more book chapters; packaging/man/filter.lua turns the
chapters into man sections, and packaging/man/normalize.awk makes the result
the same from an old pandoc as from a new one.

The footer names the version in packaging/dist/dist.toml. The date is that of
the last commit, or IRSYNC_MAN_DATE=YYYY-MM-DD when set (for tests and for
builds outside a git checkout), so two builds of one commit match.
"""
import argparse
import glob
import os
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = os.path.realpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
MAN = os.path.join(ROOT, "packaging", "man")
SRC = "book/src"
MARKER = "<!-- chapters -->"

# File, section, title, header, chapters under book/src. packaging/man/filter.lua
# knows each chapter too. A change to one of these chapters or to
# packaging/man/ must run CI even when it is only Markdown: keep
# .github/scripts/code-changed.py in step.
PAGES = [
    ("irsync.1", "1", "IRSYNC", "irsync.md",
     ["reference/command-line.md", "reference/management.md", "reference/remote-addresses.md",
      "reference/files-and-state.md", "reference/limitations.md"]),
    ("fileset.1", "1", "FILESET", "fileset.md", ["fileset/reference.md"]),
    ("irsync.toml.5", "5", "IRSYNC.TOML", "irsync.toml.md", ["reference/configuration.md"]),
]


class Fail(Exception):
    pass


def read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


def man_date():
    date = os.environ.get("IRSYNC_MAN_DATE")
    if not date:
        r = subprocess.run(["git", "-C", ROOT, "log", "-1", "--format=%cs"],
                           capture_output=True, text=True)
        date = r.stdout.strip() if r.returncode == 0 else ""
        if not date:
            raise Fail("not a git checkout; set IRSYNC_MAN_DATE=YYYY-MM-DD")
    if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", date):
        raise Fail(f"bad date '{date}', want YYYY-MM-DD")
    return date


def check_directives():
    """mdbook expands {{#include}} and friends; pandoc would print them as
    they are. Check every input before writing anything."""
    inputs = sorted(glob.glob(os.path.join(glob.escape(MAN), "*.md")))
    inputs += [os.path.join(ROOT, SRC, c) for *_, chapters in PAGES for c in chapters]
    failed = False
    for path in inputs:
        for n, line in enumerate(read(path).split("\n"), 1):
            if "{{#" in line:
                print(f"build-man.sh: {os.path.relpath(path, ROOT)}:{n}:{line}", file=sys.stderr)
                failed = True
    if failed:
        raise Fail("mdbook directives ({{#...}}) are not expanded in man pages; "
                   "teach packaging/man/filter.lua to expand them")


def build(out):
    with open(os.path.join(ROOT, "packaging", "dist", "dist.toml"), "rb") as f:
        version = str(tomllib.load(f).get("package", {}).get("version", ""))
    if not version:
        raise Fail("no version found in packaging/dist/dist.toml")
    date = man_date()
    check_directives()
    with tempfile.TemporaryDirectory() as tmp:
        for name, section, title, header, chapters in PAGES:
            lines = read(os.path.join(MAN, header)).split("\n")
            if lines.count(MARKER) != 1:
                raise Fail(f"packaging/man/{header} needs one line '{MARKER}'")
            at = lines.index(MARKER)
            text = "\n".join(lines[:at]) + "\n"
            for c in chapters:
                text += f"\n<!-- chapter: {SRC}/{c} -->\n\n" + read(os.path.join(ROOT, SRC, c))
            text += "\n<!-- end of chapters -->\n\n" + "\n".join(lines[at + 1:])
            md = os.path.join(tmp, name + ".md")
            with open(md, "w", encoding="utf-8", newline="\n") as f:
                f.write(text)
            page = os.path.join(tmp, name)
            r = subprocess.run(["pandoc", "--from", "gfm", "--to", "man", "--standalone",
                                "--fail-if-warnings", "--lua-filter", os.path.join(MAN, "filter.lua"),
                                "-V", f"title={title}", "-V", f"section={section}",
                                "-V", f"footer=irsync {version}", "-V", f"date={date}",
                                "-V", "header=irsync manual", "-o", page, md])
            if r.returncode:
                sys.exit(r.returncode)
            # Old and new pandoc write fonts and code blocks differently; this
            # makes the page the same from both.
            os.makedirs(os.path.join(out, f"man{section}"), exist_ok=True)
            with open(os.path.join(out, f"man{section}", name), "wb") as f:
                r = subprocess.run(["awk", "-f", os.path.join(MAN, "normalize.awk"), page], stdout=f)
            if r.returncode:
                sys.exit(r.returncode)


def main(argv):
    p = argparse.ArgumentParser(prog="tools/build-man.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("out", metavar="OUTDIR")
    out = p.parse_args(argv).out
    try:
        build(out)
    except Fail as e:
        print(f"build-man.sh: {e}", file=sys.stderr)
        return 1
    except OSError as e:
        print(f"build-man.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
