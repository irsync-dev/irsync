#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# dependencies = []
# ///
"""Builds the man pages irsync(1), fileset(1) and irsync.toml(5) from the
book's Markdown with pandoc.

Writes OUTDIR/man1/irsync.1, OUTDIR/man1/fileset.1 and
OUTDIR/man5/irsync.toml.5, and fails on any pandoc warning. With
--format book it writes the same pages as HTML pieces, OUTDIR/irsync.1.html
and so on, which tools/build-book.py puts into the offline book every
release ships; with --format text, as OUTDIR/irsync.1.txt and
so on, which the Windows build of irsync shows (crates/irsync-man/pages).
--platform windows keeps what the chapters mark as Windows-only, and drops
what they mark as Unix-only (see packaging/man/filter.lua). Each page is a
header from packaging/man (NAME, SEE ALSO and what else the book does not
say) around one or more book chapters; packaging/man/filter.lua turns the
chapters into man sections, and packaging/man/normalize.awk makes the result
the same from an old pandoc as from a new one.

The footer names the version in packaging/dist/dist.toml. The date is that of
the last commit, or IRSYNC_MAN_DATE=YYYY-MM-DD when set (for tests and for
builds outside a git checkout), so two builds of one commit match. The text
pages have neither, so they change only when the book does.

pandoc versions wrap plain text differently, so the text pages are built
with the pandoc named in crates/irsync-man/pages/pandoc-version when there
is one: on PATH, or the copy tools/dev-setup.sh puts in ~/.cargo/bin.
With --check (text only) nothing is written: the pages are built aside and
compared with those in OUTDIR. The exit status is then 0 when they match,
1 when one differs (each is named), and 3 when that pandoc is not here.
.githooks/pre-commit and the tests run it.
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
# The pandoc version the checked-in text pages were made with.
PANDOC_PIN = os.path.join(ROOT, "crates", "irsync-man", "pages", "pandoc-version")
# --check's exit status when the pinned pandoc is not here.
NO_PINNED_PANDOC = 3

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


def pandoc_version(program):
    """The version a pandoc prints, such as 3.14, or nothing."""
    try:
        out = subprocess.run([program, "--version"], capture_output=True, text=True).stdout
    except OSError:
        return ""
    words = out.split("\n", 1)[0].split()
    return words[1] if len(words) > 1 else ""


def pandoc_pin():
    """The pinned version, or nothing in a tree without the text pages."""
    try:
        return read(PANDOC_PIN).strip()
    except OSError:
        return ""


def pinned_pandoc():
    """The pandoc of the pinned version: the one on PATH, else the one
    tools/dev-setup.sh installs next to the cargo tools. None without one."""
    pin = pandoc_pin()
    if not pin:
        return None
    cargo_home = os.environ.get("CARGO_HOME") or os.path.join(os.path.expanduser("~"), ".cargo")
    name = "pandoc.exe" if os.name == "nt" else "pandoc"
    for program in ("pandoc", os.path.join(cargo_home, "bin", name)):
        if pandoc_version(program) == pin:
            return program
    return None


FORMATS = ["man", "book", "text"]
PLATFORMS = ["unix", "windows"]


def pandoc_args(fmt, name, section, title, version, date):
    """pandoc's arguments for the output format, less the input and output."""
    if fmt == "man":
        return ["--to", "man", "--standalone",
                "-V", f"title={title}", "-V", f"section={section}",
                "-V", f"footer=irsync {version}", "-V", f"date={date}",
                "-V", "header=irsync manual"]
    if fmt == "book":
        # A piece of a page, not a page: tools/build-book.py puts it into
        # the offline book's man/PAGE.html, which has the head and title.
        return ["--to", "html5", "-M", "book=true"]
    return ["--to", "plain", "--columns", "78"]


def output_path(out, fmt, name, section):
    if fmt == "man":
        return os.path.join(out, f"man{section}", name)
    return os.path.join(out, name + (".html" if fmt == "book" else ".txt"))


def build(out, fmt="man", platform="unix", pandoc="pandoc"):
    with open(os.path.join(ROOT, "packaging", "dist", "dist.toml"), "rb") as f:
        version = str(tomllib.load(f).get("package", {}).get("version", ""))
    if not version:
        raise Fail("no version found in packaging/dist/dist.toml")
    date = man_date() if fmt != "text" else ""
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
            r = subprocess.run([pandoc, "--from", "gfm", "--fail-if-warnings",
                                "--lua-filter", os.path.join(MAN, "filter.lua"),
                                "-M", f"platform={platform}",
                                *pandoc_args(fmt, name, section, title, version, date),
                                "-o", page, md])
            if r.returncode:
                sys.exit(r.returncode)
            dest = output_path(out, fmt, name, section)
            os.makedirs(os.path.dirname(dest), exist_ok=True)
            if fmt != "man":
                # Line ends as Unix writes them, on every system, so that the
                # text pages checked in compare the same everywhere.
                with open(page, encoding="utf-8") as f:
                    text = f.read()
                with open(dest, "w", encoding="utf-8", newline="\n") as f:
                    f.write(text)
                continue
            # Old and new pandoc write fonts and code blocks differently; this
            # makes the page the same from both.
            with open(dest, "wb") as f:
                r = subprocess.run(["awk", "-f", os.path.join(MAN, "normalize.awk"), page], stdout=f)
            if r.returncode:
                sys.exit(r.returncode)


def check(pages, platform):
    """Builds the text pages aside and compares them with those in pages.
    Returns the exit status: see the top of this file."""
    pandoc = pinned_pandoc()
    if pandoc is None:
        print(f"build-man.sh: the text pages can only be checked with pandoc {pandoc_pin()}, "
              "which is not here; tools/dev-setup.sh installs it", file=sys.stderr)
        return NO_PINNED_PANDOC
    stale = []
    with tempfile.TemporaryDirectory() as tmp:
        build(tmp, "text", platform, pandoc)
        for name, *_ in PAGES:
            with open(os.path.join(tmp, name + ".txt"), "rb") as f:
                want = f.read()
            try:
                with open(os.path.join(pages, name + ".txt"), "rb") as f:
                    have = f.read()
            except FileNotFoundError:
                have = None
            if have != want:
                stale.append(name + ".txt")
    for name in stale:
        print(f"build-man.sh: {os.path.join(pages, name)} is out of date with the book",
              file=sys.stderr)
    return 1 if stale else 0


def main(argv):
    p = argparse.ArgumentParser(prog="tools/build-man.sh", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--format", choices=FORMATS, default="man",
                   help="man pages (the default), HTML for the offline book, or plain text")
    p.add_argument("--platform", choices=PLATFORMS, default="unix",
                   help="the platform the pages are for (default: unix)")
    p.add_argument("--check", action="store_true",
                   help="with --format text: write nothing, compare the pages in OUTDIR "
                        "with the book (exit 1 when one differs, 3 without the pinned pandoc)")
    p.add_argument("out", metavar="OUTDIR")
    args = p.parse_args(argv)
    if args.check and args.format != "text":
        p.error("--check needs --format text")
    try:
        if args.check:
            return check(args.out, args.platform)
        pandoc = "pandoc"
        if args.format == "text":
            pandoc = pinned_pandoc() or "pandoc"
        build(args.out, args.format, args.platform, pandoc)
    except Fail as e:
        print(f"build-man.sh: {e}", file=sys.stderr)
        return 1
    except OSError as e:
        print(f"build-man.sh: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
